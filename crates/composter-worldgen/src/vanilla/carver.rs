//! Cave and canyon carvers (`WorldCarver`, `CaveWorldCarver`, `CanyonWorldCarver`) and the
//! carving mask application of `NoiseBasedChunkGenerator.generateCarvers`.

use std::collections::HashMap;
use std::sync::OnceLock;

use composter_data::blocks as block_data;
use composter_world::BlockState;
use serde_json::Value;

use super::chunk::{NoiseChunk, ProtoChunk};
use super::data::WorldgenData;
use super::random::{LegacyRandom, RandomSource, WorldgenRandom};
use super::settings::Compiled;
use super::provider::{FloatP, HeightP, IntP};
use super::surface::BiomeLookup;

// ---------------------------------------------------------------- Mth

fn sin_table() -> &'static [f32] {
    static T: OnceLock<Vec<f32>> = OnceLock::new();
    T.get_or_init(|| (0..65536).map(|i| (i as f64 / 10430.378350470453).sin() as f32).collect())
}

/// `Mth.sin(double)`.
pub(crate) fn msin(i: f64) -> f32 {
    sin_table()[((i * 10430.378350470453) as i64 & 65535) as usize]
}

/// `Mth.cos(double)`.
pub(crate) fn mcos(i: f64) -> f32 {
    sin_table()[((i * 10430.378350470453 + 16384.0) as i64 & 65535) as usize]
}

const PI_F: f32 = std::f32::consts::PI;
const TWO_PI_F: f32 = std::f32::consts::PI * 2.0;
const HALF_PI_F: f32 = std::f32::consts::FRAC_PI_2;

fn floor(v: f64) -> i32 {
    v.floor() as i32
}

// ---------------------------------------------------------------- carvers

pub struct CaveCarver {
    probability: f32,
    y: HeightP,
    count: IntP,
    thickness: FloatP,
    weird_thickness_bias: bool,
    room_vertical_radius_multiplier: FloatP,
    horizontal_radius_multiplier: FloatP,
    vertical_radius_multiplier: FloatP,
    start_vertical_radius_multiplier: FloatP,
    floor_level: FloatP,
}

pub struct CanyonCarver {
    probability: f32,
    y: HeightP,
    vertical_rotation: FloatP,
    distance_factor: FloatP,
    thickness: FloatP,
    width_smoothness: i32,
    horizontal_radius_factor: FloatP,
    vertical_radius_default_factor: f32,
    vertical_radius_center_factor: f32,
    y_scale: FloatP,
}

pub enum Carver {
    Cave(CaveCarver),
    Canyon(CanyonCarver),
}

impl Carver {
    fn parse(v: &Value) -> Carver {
        let ty = v["type"].as_str().unwrap();
        let ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
        let f = |k: &str| v[k].as_f64().unwrap() as f32;
        match ty {
            "cave" | "nether_cave" => Carver::Cave(CaveCarver {
                probability: f("probability"),
                y: HeightP::parse(&v["y"]),
                count: IntP::parse(&v["count"]),
                thickness: FloatP::parse(&v["thickness"]),
                weird_thickness_bias: v.get("weird_thickness_bias").and_then(Value::as_bool).unwrap_or(false),
                room_vertical_radius_multiplier: FloatP::parse(&v["room_vertical_radius_multiplier"]),
                horizontal_radius_multiplier: FloatP::parse(&v["horizontal_radius_multiplier"]),
                vertical_radius_multiplier: FloatP::parse(&v["vertical_radius_multiplier"]),
                start_vertical_radius_multiplier: v
                    .get("start_vertical_radius_multiplier")
                    .map(FloatP::parse)
                    .unwrap_or(FloatP::Const(1.0)),
                floor_level: FloatP::parse(&v["floor_level"]),
            }),
            "canyon" => {
                let s = &v["shape"];
                let sf = |k: &str| s[k].as_f64().unwrap() as f32;
                Carver::Canyon(CanyonCarver {
                    probability: f("probability"),
                    y: HeightP::parse(&v["y"]),
                    vertical_rotation: FloatP::parse(&v["vertical_rotation"]),
                    distance_factor: FloatP::parse(&s["distance_factor"]),
                    thickness: FloatP::parse(&s["thickness"]),
                    width_smoothness: s["width_smoothness"].as_i64().unwrap() as i32,
                    horizontal_radius_factor: FloatP::parse(&s["horizontal_radius_factor"]),
                    vertical_radius_default_factor: sf("vertical_radius_default_factor"),
                    vertical_radius_center_factor: sf("vertical_radius_center_factor"),
                    y_scale: FloatP::parse(&s["y_scale"]),
                })
            }
            other => panic!("unknown carver type {other}"),
        }
    }

    fn is_start_chunk(&self, r: &mut impl RandomSource) -> bool {
        let p = match self {
            Carver::Cave(c) => c.probability,
            Carver::Canyon(c) => c.probability,
        };
        r.next_float() <= p
    }
}

/// `CarvingMask`.
pub struct CarvingMask {
    min_y: i32,
    max_y: i32,
    height: i32,
    bits: Vec<bool>,
    any: bool,
}

impl CarvingMask {
    pub fn new(min_y: i32, max_y: i32) -> Self {
        let height = max_y - min_y + 1;
        Self { min_y, max_y, height, bits: vec![false; 256 * height as usize], any: false }
    }
    fn index(&self, x: i32, y: i32, z: i32) -> usize {
        (y - self.min_y + (z + (x << 4)) * self.height) as usize
    }
    fn carve(&mut self, x: i32, y: i32, z: i32) {
        let i = self.index(x, y, z);
        self.bits[i] = true;
        self.any = true;
    }
    pub fn is_empty(&self) -> bool {
        !self.any
    }
    /// Visits `(x, z, bottom_y, top_y)` for every run of carved blocks like `CarvingMask.visit`.
    fn visit(&self, mut f: impl FnMut(i32, i32, i32, i32)) {
        let h = self.height as usize;
        for column in 0..256usize {
            let base = column * h;
            let mut i = 0;
            while i < h {
                if self.bits[base + i] {
                    let start = i;
                    while i < h && self.bits[base + i] {
                        i += 1;
                    }
                    let end = i - 1;
                    f(
                        (column >> 4 & 15) as i32,
                        (column & 15) as i32,
                        start as i32 + self.min_y,
                        end as i32 + self.min_y,
                    );
                } else {
                    i += 1;
                }
            }
        }
    }
}

struct Ctx<'a> {
    min_y: i32,
    depth: i32,
    chunk_x: i32,
    chunk_z: i32,
    mask: &'a mut CarvingMask,
}

impl Ctx<'_> {
    #[allow(clippy::too_many_arguments)]
    fn carve_ellipsoid(
        &mut self,
        x: f64,
        y: f64,
        z: f64,
        horizontal_radius: f64,
        vertical_radius: f64,
        skip: &mut dyn FnMut(f64, f64, f64, i32) -> bool,
    ) {
        let center_x = (self.chunk_x * 16 + 8) as f64;
        let center_z = (self.chunk_z * 16 + 8) as f64;
        let max_delta = 16.0 + horizontal_radius * 2.0;
        if (x - center_x).abs() > max_delta || (z - center_z).abs() > max_delta {
            return;
        }
        let chunk_min_x = self.chunk_x * 16;
        let chunk_min_z = self.chunk_z * 16;
        let min_x_index = (floor(x - horizontal_radius) - chunk_min_x - 1).max(0);
        let max_x_index = (floor(x + horizontal_radius) - chunk_min_x).min(15);
        let min_y = (floor(y - vertical_radius) - 1).max(self.mask.min_y);
        let max_y = (floor(y + vertical_radius) + 1).min(self.mask.max_y);
        let min_z_index = (floor(z - horizontal_radius) - chunk_min_z - 1).max(0);
        let max_z_index = (floor(z + horizontal_radius) - chunk_min_z).min(15);
        for xi in min_x_index..=max_x_index {
            let world_x = chunk_min_x + xi;
            let xd = (world_x as f64 + 0.5 - x) / horizontal_radius;
            for zi in min_z_index..=max_z_index {
                let world_z = chunk_min_z + zi;
                let zd = (world_z as f64 + 0.5 - z) / horizontal_radius;
                if xd * xd + zd * zd >= 1.0 {
                    continue;
                }
                let mut wy = max_y;
                while wy > min_y {
                    let yd = (wy as f64 - 0.5 - y) / vertical_radius;
                    if !skip(xd, yd, zd, wy) {
                        self.mask.carve(xi, wy, zi);
                    }
                    wy -= 1;
                }
            }
        }
    }

    fn can_reach(&self, x: f64, z: f64, current: i32, total: i32, thickness: f32) -> bool {
        let x_mid = (self.chunk_x * 16 + 8) as f64;
        let z_mid = (self.chunk_z * 16 + 8) as f64;
        let xd = x - x_mid;
        let zd = z - z_mid;
        let remaining = (total - current) as f64;
        let rr = (thickness + 2.0f32 + 16.0f32) as f64;
        xd * xd + zd * zd - remaining * remaining <= rr * rr
    }
}

impl CaveCarver {
    fn carve(&self, c: &mut Ctx, random: &mut WorldgenRandom, source_x: i32, source_z: i32) {
        let max_distance = (4 * 2 - 1) << 4;
        let cave_count = self.count.sample(random);
        for _ in 0..cave_count {
            let x = (source_x * 16 + random.next_int_bound(16)) as f64;
            let y = self.y.sample(random, c.min_y, c.depth) as f64;
            let z = (source_z * 16 + random.next_int_bound(16)) as f64;
            let hrm = self.horizontal_radius_multiplier.sample(random) as f64;
            let vrm = self.vertical_radius_multiplier.sample(random) as f64;
            let start_vrm = self.start_vertical_radius_multiplier.sample(random) as f64;
            let floor_level = self.floor_level.sample(random) as f64;
            let mut skip = |xd: f64, yd: f64, zd: f64, _y: i32| -> bool {
                if yd <= floor_level {
                    true
                } else {
                    xd * xd + yd * yd + zd * zd >= 1.0
                }
            };
            let mut tunnels = 1;
            if random.next_int_bound(4) == 0 {
                let y_scale = self.room_vertical_radius_multiplier.sample(random) as f64;
                let thickness = 1.0f32 + random.next_float() * 6.0f32;
                // createRoom
                let horizontal_radius = 1.5 + (msin(HALF_PI_F as f64) * thickness) as f64;
                let vertical_radius = horizontal_radius * y_scale;
                c.carve_ellipsoid(x + 1.0, y, z, horizontal_radius, vertical_radius, &mut skip);
                tunnels += random.next_int_bound(4);
            }
            for _ in 0..tunnels {
                let horizontal_rotation = random.next_float() * TWO_PI_F;
                let vertical_rotation = (random.next_float() - 0.5f32) / 4.0f32;
                let thickness = self.thickness_of(random);
                let distance = max_distance - random.next_int_bound(max_distance / 4);
                let seed = random.next_long();
                self.create_tunnel(
                    c, seed, x, y, z, hrm, vrm, thickness, horizontal_rotation, vertical_rotation, 0, distance,
                    start_vrm, &mut skip,
                );
            }
        }
    }

    fn thickness_of(&self, random: &mut WorldgenRandom) -> f32 {
        let mut thickness = self.thickness.sample(random);
        if self.weird_thickness_bias && random.next_int_bound(10) == 0 {
            thickness *= random.next_float() * random.next_float() * 3.0f32 + 1.0f32;
        }
        thickness
    }

    #[allow(clippy::too_many_arguments)]
    fn create_tunnel(
        &self,
        c: &mut Ctx,
        tunnel_seed: i64,
        mut x: f64,
        mut y: f64,
        mut z: f64,
        hrm: f64,
        vrm: f64,
        thickness: f32,
        mut horizontal_rotation: f32,
        mut vertical_rotation: f32,
        step: i32,
        dist: i32,
        y_scale: f64,
        skip: &mut dyn FnMut(f64, f64, f64, i32) -> bool,
    ) {
        let mut random = LegacyRandom::new(tunnel_seed);
        let split_point = random.next_int_bound(dist / 2) + dist / 4;
        let steep = random.next_int_bound(6) == 0;
        let mut y_rota = 0.0f32;
        let mut x_rota = 0.0f32;
        let mut current = step;
        while current < dist {
            let horizontal_radius =
                1.5 + (msin(((PI_F * current as f32) / dist as f32) as f64) * thickness) as f64;
            let vertical_radius = horizontal_radius * y_scale;
            let cos_x = mcos(vertical_rotation as f64);
            x += (mcos(horizontal_rotation as f64) * cos_x) as f64;
            y += msin(vertical_rotation as f64) as f64;
            z += (msin(horizontal_rotation as f64) * cos_x) as f64;
            vertical_rotation *= if steep { 0.92f32 } else { 0.7f32 };
            vertical_rotation += x_rota * 0.1f32;
            horizontal_rotation += y_rota * 0.1f32;
            x_rota *= 0.9f32;
            y_rota *= 0.75f32;
            x_rota += (random.next_float() - random.next_float()) * random.next_float() * 2.0f32;
            y_rota += (random.next_float() - random.next_float()) * random.next_float() * 4.0f32;
            if current == split_point && thickness > 1.0 {
                let s1 = random.next_long();
                let t1 = random.next_float() * 0.5f32 + 0.5f32;
                self.create_tunnel(
                    c, s1, x, y, z, hrm, vrm, t1, horizontal_rotation - HALF_PI_F, vertical_rotation / 3.0f32,
                    current, dist, 1.0, skip,
                );
                let s2 = random.next_long();
                let t2 = random.next_float() * 0.5f32 + 0.5f32;
                self.create_tunnel(
                    c, s2, x, y, z, hrm, vrm, t2, horizontal_rotation + HALF_PI_F, vertical_rotation / 3.0f32,
                    current, dist, 1.0, skip,
                );
                return;
            }
            if random.next_int_bound(4) != 0 {
                if !c.can_reach(x, z, current, dist, thickness) {
                    return;
                }
                c.carve_ellipsoid(x, y, z, horizontal_radius * hrm, vertical_radius * vrm, skip);
            }
            current += 1;
        }
    }
}

impl CanyonCarver {
    fn carve(&self, c: &mut Ctx, random: &mut WorldgenRandom, source_x: i32, source_z: i32) {
        let max_distance = (4 * 2 - 1) * 16;
        let x = (source_x * 16 + random.next_int_bound(16)) as f64;
        let y = self.y.sample(random, c.min_y, c.depth);
        let z = (source_z * 16 + random.next_int_bound(16)) as f64;
        let horizontal_rotation = random.next_float() * TWO_PI_F;
        let vertical_rotation = self.vertical_rotation.sample(random);
        let y_scale = self.y_scale.sample(random) as f64;
        let thickness = self.thickness.sample(random);
        let distance = (max_distance as f32 * self.distance_factor.sample(random)) as i32;
        let seed = random.next_long();
        self.do_carve(c, seed, x, y as f64, z, thickness, horizontal_rotation, vertical_rotation, 0, distance, y_scale);
    }

    #[allow(clippy::too_many_arguments)]
    fn do_carve(
        &self,
        c: &mut Ctx,
        tunnel_seed: i64,
        mut x: f64,
        mut y: f64,
        mut z: f64,
        thickness: f32,
        mut horizontal_rotation: f32,
        mut vertical_rotation: f32,
        step: i32,
        distance: i32,
        y_scale: f64,
    ) {
        let mut random = LegacyRandom::new(tunnel_seed);
        // initWidthFactors
        let mut width = vec![0.0f32; c.depth as usize];
        let mut factor = 1.0f32;
        for (i, w) in width.iter_mut().enumerate() {
            if i == 0 || random.next_int_bound(self.width_smoothness) == 0 {
                factor = 1.0f32 + random.next_float() * random.next_float();
            }
            *w = factor * factor;
        }
        let mut y_rota = 0.0f32;
        let mut x_rota = 0.0f32;
        let min_y = c.min_y;
        let mut current = step;
        while current < distance {
            let mut horizontal_radius =
                1.5 + (msin(((current as f32 * PI_F) / distance as f32) as f64) * thickness) as f64;
            let mut vertical_radius = horizontal_radius * y_scale;
            horizontal_radius *= self.horizontal_radius_factor.sample(&mut random) as f64;
            // updateVerticalRadius
            {
                let vm = 1.0f32 - (0.5f32 - current as f32 / distance as f32).abs() * 2.0f32;
                let f = self.vertical_radius_default_factor + self.vertical_radius_center_factor * vm;
                let rb = random.next_float() * (1.0f32 - 0.75f32) + 0.75f32;
                vertical_radius = (f as f64 * vertical_radius) * rb as f64;
            }
            let xc = mcos(vertical_rotation as f64);
            let xs = msin(vertical_rotation as f64);
            x += (mcos(horizontal_rotation as f64) * xc) as f64;
            y += xs as f64;
            z += (msin(horizontal_rotation as f64) * xc) as f64;
            vertical_rotation *= 0.7f32;
            vertical_rotation += x_rota * 0.05f32;
            horizontal_rotation += y_rota * 0.05f32;
            x_rota *= 0.8f32;
            y_rota *= 0.5f32;
            x_rota += (random.next_float() - random.next_float()) * random.next_float() * 2.0f32;
            y_rota += (random.next_float() - random.next_float()) * random.next_float() * 4.0f32;
            if random.next_int_bound(4) != 0 {
                if !c.can_reach(x, z, current, distance, thickness) {
                    return;
                }
                let mut skip = |xd: f64, yd: f64, zd: f64, wy: i32| -> bool {
                    let y_index = wy - min_y;
                    (xd * xd + zd * zd) * width[(y_index - 1) as usize] as f64 + yd * yd / 6.0 >= 1.0
                };
                c.carve_ellipsoid(x, y, z, horizontal_radius, vertical_radius, &mut skip);
            }
            current += 1;
        }
    }
}

// ---------------------------------------------------------------- per dimension set

/// The carvers of one dimension, keyed by id, and the carver list of each biome.
pub struct CarverSet {
    carvers: HashMap<String, Carver>,
    biome_carvers: HashMap<String, Vec<String>>,
    uncarvable: Vec<u16>,
}

impl CarverSet {
    pub fn new(data: &'static WorldgenData) -> Self {
        let mut carvers = HashMap::new();
        for id in data.ids("carver") {
            carvers.insert(id.clone(), Carver::parse(data.require("carver", &id)));
        }
        let mut biome_carvers = HashMap::new();
        for id in data.ids("biome") {
            let list: Vec<String> = data
                .require("biome", &id)
                .get("carvers")
                .map(|c| match c {
                    Value::Array(a) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
                    Value::String(s) => vec![s.clone()],
                    _ => Vec::new(),
                })
                .unwrap_or_default();
            biome_carvers.insert(id, list);
        }
        let uncarvable = data
            .raw("tags/block/uncarvable")
            .and_then(|v| v["values"].as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|n| n.as_str().and_then(block_data::block_id_by_name))
                    .collect()
            })
            .unwrap_or_default();
        Self { carvers, biome_carvers, uncarvable }
    }

    fn carvers_of(&self, biome_name: &str) -> &[String] {
        self.biome_carvers.get(biome_name).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// `NoiseBasedChunkGenerator.generateCarvers`.
pub fn generate_carvers(
    compiled: &Compiled,
    set: &CarverSet,
    chunk: &mut ProtoChunk,
    nc: &mut NoiseChunk,
    biomes: &dyn BiomeLookup,
    biome_names: &dyn Fn(u16) -> String,
) {
    let s = &compiled.settings;
    let seed = compiled.state.seed;
    let protected_blocks_on_top = 7;
    let max_y = s.min_y + s.height - 1 - protected_blocks_on_top;
    let mut mask = CarvingMask::new(s.min_y + 1, max_y);
    let mut random = WorldgenRandom::new(0);
    for dx in -8..=8 {
        for dz in -8..=8 {
            let sx = chunk.x + dx;
            let sz = chunk.z + dz;
            // getBiomeGenerationSettingsForCarver: noise biome at the source chunk's min quart.
            let biome = biomes.noise_biome(sx * 4, 0, sz * 4);
            let name = biome_names(biome);
            let list = set.carvers_of(&name);
            for (index, id) in list.iter().enumerate() {
                let carver = &set.carvers[id.as_str()];
                random.set_large_feature_seed(seed.wrapping_add(index as i64), sx, sz);
                if carver.is_start_chunk(&mut random) {
                    let mut ctx = Ctx {
                        min_y: s.min_y,
                        depth: s.height,
                        chunk_x: chunk.x,
                        chunk_z: chunk.z,
                        mask: &mut mask,
                    };
                    match carver {
                        Carver::Cave(c) => c.carve(&mut ctx, &mut random, sx, sz),
                        Carver::Canyon(c) => c.carve(&mut ctx, &mut random, sx, sz),
                    }
                }
            }
        }
    }
    if mask.is_empty() {
        return;
    }
    apply_carving_mask(compiled, set, chunk, nc, &mask, biomes);
}

fn apply_carving_mask(
    compiled: &Compiled,
    set: &CarverSet,
    chunk: &mut ProtoChunk,
    nc: &mut NoiseChunk,
    mask: &CarvingMask,
    biomes: &dyn BiomeLookup,
) {
    let grass = block_data::block_id_by_name("minecraft:grass_block");
    let mycelium = block_data::block_id_by_name("minecraft:mycelium");
    let dirt = block_data::block_id_by_name("minecraft:dirt");
    let mut runs = Vec::new();
    mask.visit(|x, z, bottom, top| runs.push((x, z, bottom, top)));
    for (x, z, bottom, top) in runs {
        let world_x = chunk.x * 16 + x;
        let world_z = chunk.z * 16 + z;
        let mut has_grass = false;
        let mut y = top;
        while y >= bottom {
            let old = chunk.get(x as usize, y, z as usize);
            let block = block_data::block_id(BlockState(old as u32));
            if !block.is_some_and(|b| set.uncarvable.contains(&b)) {
                if block.is_some() && (block == grass || block == mycelium) {
                    has_grass = true;
                }
                if let Some(state) = nc.substance(world_x, y, world_z, 0.0) {
                    chunk.set(x as usize, y, z as usize, state);
                    if has_grass {
                        let below = chunk.get(x as usize, y - 1, z as usize);
                        if block_data::block_id(BlockState(below as u32)) == dirt {
                            let under_fluid = block_data::fluid(BlockState(state as u32)).is_some();
                            if let Some(top_material) = compiled.surface.top_material(
                                chunk,
                                &mut nc.ctx,
                                biomes,
                                x as usize,
                                y - 1,
                                z as usize,
                                under_fluid,
                            ) {
                                chunk.set(x as usize, y - 1, z as usize, top_material);
                            }
                        }
                    }
                }
            }
            y -= 1;
        }
    }
}

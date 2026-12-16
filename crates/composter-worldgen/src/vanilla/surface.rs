//! Material rules: surface, bedrock, deepslate and ore veins (`MaterialSystem`, `material/**`),
//! and the eroded badlands / frozen ocean extensions.

use std::sync::{Arc, OnceLock};

use composter_data::blocks as block_data;
use composter_world::BlockState;
use serde_json::Value;

use super::chunk::ProtoChunk;
use super::density::{Compiler, Df, RandomState, SamplerContext, SamplerRef, Volume};
use super::noise::NoiseStack;
use super::random::{AnyFactory, AnyRandom, LegacyRandom, RandomSource};
use super::settings::{block_state, named_state};
use super::simplex::SimplexNoise;

const UNSET_WATER: i32 = i32::MIN;
const WAY_BELOW_MIN_Y: i32 = -2032 << 4;

/// What the surface needs to know about biomes.
pub trait BiomeLookup {
    /// `BiomeManager.getBiome` at a block position.
    fn biome_at(&self, x: i32, y: i32, z: i32) -> u16;
    fn id_of(&self, name: &str) -> Option<u16>;
    /// The biome stored at quart coordinates (no zoom fuzz).
    fn noise_biome(&self, qx: i32, qy: i32, qz: i32) -> u16;
}

#[derive(Clone, Copy, Debug)]
pub enum Anchor {
    Absolute(i32),
    AboveBottom(i32),
    BelowTop(i32),
}

impl Anchor {
    pub fn parse(v: &Value) -> Anchor {
        if let Some(n) = v.get("absolute").and_then(Value::as_i64) {
            Anchor::Absolute(n as i32)
        } else if let Some(n) = v.get("above_bottom").and_then(Value::as_i64) {
            Anchor::AboveBottom(n as i32)
        } else if let Some(n) = v.get("below_top").and_then(Value::as_i64) {
            Anchor::BelowTop(n as i32)
        } else {
            panic!("bad vertical anchor {v}")
        }
    }
    pub fn resolve(self, min_y: i32, height: i32) -> i32 {
        match self {
            Anchor::Absolute(y) => y,
            Anchor::AboveBottom(o) => min_y + o,
            Anchor::BelowTop(o) => height - 1 + min_y - o,
        }
    }
}

#[derive(Debug)]
enum Cond {
    AbovePreliminarySurface,
    /// Index into `SurfaceRules::biome_sets`.
    Biome(usize),
    Hole,
    NoiseThreshold { noise: usize, min: f64, max: f64, is3d: bool },
    Not(Box<Cond>),
    Steep,
    StoneDepth { offset: i32, add_surface_depth: bool, secondary: i32, ceiling: bool },
    VerticalGradient { random: usize, true_at: Anchor, false_at: Anchor },
    Water { offset: i32, mult: i32, add_stone_depth: bool },
    YAbove { anchor: Anchor, mult: i32, add_stone_depth: bool },
}

enum Rule {
    Bandlands,
    Block(u16),
    Condition(Box<Cond>, Box<Rule>),
    OreVein(Box<OreVein>),
    Sequence(Vec<Rule>),
}

struct OreVein {
    id: usize,
    ore: u16,
    raw: u16,
    filler: u16,
    raw_chance: f32,
    density: SamplerRef,
    richness: SamplerRef,
    filler_gap: SamplerRef,
}

/// The compiled material rule of one dimension plus the noises of the `MaterialSystem`.
pub struct SurfaceRules {
    min_y: i32,
    height: i32,
    sea_level: i32,
    default_block: u16,
    rule: Rule,
    vein_count: usize,
    biome_sets: Vec<Vec<String>>,
    noises: Vec<Arc<NoiseStack>>,
    random_factories: Vec<AnyFactory>,
    preliminary: SamplerRef,
    ore_factory: AnyFactory,
    root: AnyFactory,
    clay_bands: Vec<u16>,
    clay_offset: Arc<NoiseStack>,
    surface_noise: Arc<NoiseStack>,
    surface_secondary: Arc<NoiseStack>,
    badlands_pillar: Arc<NoiseStack>,
    badlands_pillar_roof: Arc<NoiseStack>,
    badlands_surface: Arc<NoiseStack>,
    iceberg_pillar: Arc<NoiseStack>,
    iceberg_pillar_roof: Arc<NoiseStack>,
    iceberg_surface: Arc<NoiseStack>,
    snow_block: u16,
    packed_ice: u16,
    water: u16,
    default_block_id: Option<u16>,
}

struct Builder<'a, 'b> {
    state: &'a RandomState,
    compiler: &'a mut Compiler<'b>,
    biome_sets: Vec<Vec<String>>,
    noise_ids: Vec<String>,
    random_names: Vec<String>,
    veins: usize,
}

fn strip(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

impl Builder<'_, '_> {
    fn cond(&mut self, v: &Value) -> Cond {
        if let Some(s) = v.as_str() {
            let inner = self
                .state
                .data
                .get("material_condition", s)
                .unwrap_or_else(|| panic!("missing material_condition {s}"))
                .clone();
            return self.cond(&inner);
        }
        let ty = strip(v["type"].as_str().expect("condition type"));
        match ty {
            "above_preliminary_surface" => Cond::AbovePreliminarySurface,
            "biome" => {
                let names = match &v["biome_is"] {
                    Value::String(s) => vec![s.clone()],
                    Value::Array(a) => a.iter().map(|x| x.as_str().unwrap().to_string()).collect(),
                    o => panic!("bad biome_is {o}"),
                };
                for n in &names {
                    assert!(!n.starts_with('#'), "biome tags are not used by material rules");
                }
                self.biome_sets.push(names);
                Cond::Biome(self.biome_sets.len() - 1)
            }
            "hole" => Cond::Hole,
            "noise_threshold" => {
                let id = v["noise"].as_str().unwrap().to_string();
                let idx = self.noise_ids.iter().position(|n| *n == id).unwrap_or_else(|| {
                    self.noise_ids.push(id);
                    self.noise_ids.len() - 1
                });
                Cond::NoiseThreshold {
                    noise: idx,
                    min: v["min_threshold"].as_f64().unwrap(),
                    max: v["max_threshold"].as_f64().unwrap(),
                    is3d: v.get("is_3d").and_then(Value::as_bool).unwrap_or(false),
                }
            }
            "not" => Cond::Not(Box::new(self.cond(&v["invert"]))),
            "steep" => Cond::Steep,
            "stone_depth" => Cond::StoneDepth {
                offset: v["offset"].as_i64().unwrap() as i32,
                add_surface_depth: v["add_surface_depth"].as_bool().unwrap(),
                secondary: v["secondary_depth_range"].as_i64().unwrap() as i32,
                ceiling: v["surface_type"].as_str().unwrap() == "ceiling",
            },
            "vertical_gradient" => {
                let name = v["random_name"].as_str().unwrap().to_string();
                let idx = self.random_names.iter().position(|n| *n == name).unwrap_or_else(|| {
                    self.random_names.push(name);
                    self.random_names.len() - 1
                });
                Cond::VerticalGradient {
                    random: idx,
                    true_at: Anchor::parse(&v["true_at_and_below"]),
                    false_at: Anchor::parse(&v["false_at_and_above"]),
                }
            }
            "water" => Cond::Water {
                offset: v["offset"].as_i64().unwrap() as i32,
                mult: v["surface_depth_multiplier"].as_i64().unwrap() as i32,
                add_stone_depth: v["add_stone_depth"].as_bool().unwrap(),
            },
            "y_above" => Cond::YAbove {
                anchor: Anchor::parse(&v["anchor"]),
                mult: v["surface_depth_multiplier"].as_i64().unwrap() as i32,
                add_stone_depth: v["add_stone_depth"].as_bool().unwrap(),
            },
            other => panic!("unknown material condition {other}"),
        }
    }

    fn rule(&mut self, v: &Value) -> Rule {
        if let Some(s) = v.as_str() {
            let inner = self
                .state
                .data
                .get("material_rule", s)
                .unwrap_or_else(|| panic!("missing material_rule {s}"))
                .clone();
            return self.rule(&inner);
        }
        let ty = strip(v["type"].as_str().expect("rule type"));
        match ty {
            "bandlands" => Rule::Bandlands,
            "block" => Rule::Block(block_state(&v["result_state"])),
            "condition" => {
                let c = self.cond(&v["if_true"]);
                let r = self.rule(&v["then_run"]);
                Rule::Condition(Box::new(c), Box::new(r))
            }
            "sequence" => {
                let mut list: Vec<Rule> =
                    v["sequence"].as_array().unwrap().iter().map(|r| self.rule(r)).collect();
                if list.len() == 1 {
                    list.pop().unwrap()
                } else {
                    Rule::Sequence(list)
                }
            }
            "ore_vein" => {
                let id = self.veins;
                self.veins += 1;
                let mut df = |k: &str| self.compiler.sampler(&Df::parse(&v[k]));
                let density = df("density");
                let richness = df("richness");
                let filler_gap = df("filler_gap");
                Rule::OreVein(Box::new(OreVein {
                    id,
                    ore: block_state(&v["ore_block"]),
                    raw: block_state(&v["raw_ore_block"]),
                    filler: block_state(&v["filler_block"]),
                    raw_chance: v["raw_ore_chance"].as_f64().unwrap() as f32,
                    density,
                    richness,
                    filler_gap,
                }))
            }
            other => panic!("unknown material rule {other}"),
        }
    }
}

fn collect_veins<'a>(r: &'a Rule, out: &mut Vec<&'a OreVein>) {
    match r {
        Rule::OreVein(o) => out.push(o),
        Rule::Condition(_, t) => collect_veins(t, out),
        Rule::Sequence(l) => l.iter().for_each(|r| collect_veins(r, out)),
        _ => {}
    }
}

fn generate_bands(random: &mut AnyRandom) -> Vec<u16> {
    let terracotta = named_state("minecraft:terracotta");
    let orange = named_state("minecraft:orange_terracotta");
    let yellow = named_state("minecraft:yellow_terracotta");
    let brown = named_state("minecraft:brown_terracotta");
    let red = named_state("minecraft:red_terracotta");
    let white = named_state("minecraft:white_terracotta");
    let light_gray = named_state("minecraft:light_gray_terracotta");
    let mut bands = vec![terracotta; 192];
    let mut i = 0usize;
    while i < bands.len() {
        i += random.next_int_bound(5) as usize + 1;
        if i < bands.len() {
            bands[i] = orange;
        }
        i += 1;
    }
    let make = |random: &mut AnyRandom, bands: &mut Vec<u16>, base: i32, state: u16| {
        let count = random.next_int_between_inclusive(6, 15);
        for _ in 0..count {
            let width = base + random.next_int_bound(3);
            let start = random.next_int_bound(bands.len() as i32);
            let mut p = 0;
            while (start + p) < bands.len() as i32 && p < width {
                bands[(start + p) as usize] = state;
                p += 1;
            }
        }
    };
    make(random, &mut bands, 1, yellow);
    make(random, &mut bands, 2, brown);
    make(random, &mut bands, 1, red);
    let white_count = random.next_int_between_inclusive(9, 15);
    let mut i = 0;
    let mut start = 0i32;
    while i < white_count && start < bands.len() as i32 {
        bands[start as usize] = white;
        if start - 1 > 0 && random.next_boolean() {
            bands[(start - 1) as usize] = light_gray;
        }
        if start + 1 < bands.len() as i32 && random.next_boolean() {
            bands[(start + 1) as usize] = light_gray;
        }
        i += 1;
        start += random.next_int_bound(16) + 4;
    }
    bands
}

/// `Math.round(float)`.
fn java_round_f32(v: f32) -> i32 {
    (v + 0.5f32).floor() as i32
}

/// `Mth.map(double...)`.
fn map(v: f64, in_min: f64, in_max: f64, out_min: f64, out_max: f64) -> f64 {
    let t = (v - in_min) / (in_max - in_min);
    out_min + t * (out_max - out_min)
}

/// The `Biome.TemperatureModifier.FROZEN` noises.
struct FrozenNoises {
    frozen: NoiseStackSimplex,
    info: SimplexNoise,
}

struct NoiseStackSimplex(Vec<(SimplexNoise, f64, f32)>);

fn frozen_noises() -> &'static FrozenNoises {
    static N: OnceLock<FrozenNoises> = OnceLock::new();
    N.get_or_init(|| {
        let mut r = LegacyRandom::new(3456);
        let layers = vec![
            (SimplexNoise::new(&mut r, true), 1.0, 0.14285715f32),
            (SimplexNoise::new(&mut r, true), 0.5, 0.2857143f32),
            (SimplexNoise::new(&mut r, true), 0.25, 0.5714286f32),
        ];
        let mut r2 = LegacyRandom::new(2345);
        FrozenNoises {
            frozen: NoiseStackSimplex(layers),
            info: SimplexNoise::new(&mut r2, true),
        }
    })
}

/// `getTemperature` below the snow line of a frozen-modifier biome with base temperature `base`.
fn frozen_temperature(x: i32, z: i32, base: f32) -> f32 {
    let n = frozen_noises();
    let mut value = 0.0f32;
    for (s, f, a) in &n.frozen.0 {
        value += *a * s.get2(x as f64 * 0.05 * f, z as f64 * 0.05 * f);
    }
    let large = (value * 7.0f32) as f64;
    let edge = n.info.get2(x as f64 * 0.2, z as f64 * 0.2) as f64;
    let patches = large + edge;
    if patches < 0.3 {
        let small = n.info.get2(x as f64 * 0.09, z as f64 * 0.09) as f64;
        if small < 0.8 {
            return 0.2;
        }
    }
    base
}

impl SurfaceRules {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        state: &RandomState,
        compiler: &mut Compiler<'_>,
        material_rule: &str,
        min_y: i32,
        height: i32,
        sea_level: i32,
        default_block: u16,
        preliminary: SamplerRef,
    ) -> Self {
        let rule_json = state
            .data
            .get("material_rule", material_rule)
            .unwrap_or_else(|| panic!("missing material_rule {material_rule}"))
            .clone();
        let mut b = Builder {
            state,
            compiler,
            biome_sets: Vec::new(),
            noise_ids: Vec::new(),
            random_names: Vec::new(),
            veins: 0,
        };
        let rule = b.rule(&rule_json);
        let (biome_sets, noise_ids, random_names, vein_count) =
            (b.biome_sets, b.noise_ids, b.random_names, b.veins);
        let noises = noise_ids.iter().map(|n| state.noise(n)).collect();
        let random_factories = random_names.iter().map(|n| state.random_factory(n)).collect();
        let root = state.root_factory();
        let mut clay_random = root.from_hash_of("minecraft:clay_bands");
        let clay_bands = generate_bands(&mut clay_random);
        let n = |id: &str| state.noise(id);
        Self {
            min_y,
            height,
            sea_level,
            default_block,
            rule,
            vein_count,
            biome_sets,
            noises,
            random_factories,
            preliminary,
            ore_factory: state.random_factory("minecraft:ore"),
            root,
            clay_bands,
            clay_offset: n("minecraft:clay_bands_offset"),
            surface_noise: n("minecraft:surface"),
            surface_secondary: n("minecraft:surface_secondary"),
            badlands_pillar: n("minecraft:badlands_pillar"),
            badlands_pillar_roof: n("minecraft:badlands_pillar_roof"),
            badlands_surface: n("minecraft:badlands_surface"),
            iceberg_pillar: n("minecraft:iceberg_pillar"),
            iceberg_pillar_roof: n("minecraft:iceberg_pillar_roof"),
            iceberg_surface: n("minecraft:iceberg_surface"),
            snow_block: named_state("minecraft:snow_block"),
            packed_ice: named_state("minecraft:packed_ice"),
            water: named_state("minecraft:water"),
            default_block_id: block_data::block_id(BlockState(default_block as u32)),
        }
    }

    fn surface_depth(&self, x: i32, z: i32) -> i32 {
        let v = self.surface_noise.get(x as f64, 0.0, z as f64) as f64;
        let mut r = self.root.at(x, 0, z);
        (v * 2.75 + 3.0 + r.next_double() * 0.25) as i32
    }

    fn band(&self, x: i32, y: i32, z: i32) -> u16 {
        let off = java_round_f32(self.clay_offset.get(x as f64, 0.0, z as f64) * 4.0f32);
        let n = self.clay_bands.len() as i32;
        self.clay_bands[((y + off + n).rem_euclid(n)) as usize]
    }

    fn new_ctx<'a>(
        &'a self,
        narrowed: Volume,
        preliminary_vol: Volume,
        sctx: &mut SamplerContext,
        biomes: &'a dyn BiomeLookup,
    ) -> Ctx<'a> {
        let biome_ids: Vec<Vec<u16>> = self
            .biome_sets
            .iter()
            .map(|set| set.iter().filter_map(|n| biomes.id_of(n)).collect())
            .collect();
        let mut veins = Vec::new();
        collect_veins(&self.rule, &mut veins);
        let mut prefilled: Vec<(Vec<f32>, Vec<f32>)> = vec![(Vec::new(), Vec::new()); self.vein_count];
        for v in &veins {
            let mut d = vec![0.0f32; narrowed.len()];
            v.density.sample_volume(sctx, &narrowed, &mut d);
            let mut r = vec![0.0f32; narrowed.len()];
            v.richness.sample_volume(sctx, &narrowed, &mut r);
            prefilled[v.id] = (d, r);
        }
        Ctx {
            sys: self,
            biome_ids,
            biomes,
            x: 0,
            z: 0,
            y: 0,
            grad_x: 0,
            grad_z: 0,
            surface_depth: 0,
            surface_secondary: None,
            min_surface_level: None,
            water_height: UNSET_WATER,
            stone_below: 0,
            stone_above: 0,
            biome: None,
            noise2d: vec![None; self.noises.len()],
            volume: narrowed,
            prefilled,
            preliminary_vol,
            preliminary_buf: None,
        }
    }

    /// `MaterialSystem.topMaterial`: the surface material that would be placed at `(lx, y, lz)`.
    #[allow(clippy::too_many_arguments)]
    pub fn top_material(
        &self,
        chunk: &ProtoChunk,
        sctx: &mut SamplerContext,
        biomes: &dyn BiomeLookup,
        lx: usize,
        y: i32,
        lz: usize,
        under_fluid: bool,
    ) -> Option<u16> {
        let bx = chunk.x * 16 + lx as i32;
        let bz = chunk.z * 16 + lz as i32;
        let volume = Volume::new([1, 1, 1], [bx, y, bz]);
        let preliminary_vol = Volume::new([1, 1, 1], [bx, 0, bz]);
        let mut ctx = self.new_ctx(volume, preliminary_vol, sctx, biomes);
        let gx = chunk.surface_height((lx + 1).min(15), lz) - chunk.surface_height(lx.saturating_sub(1), lz);
        let gz = chunk.surface_height(lx, (lz + 1).min(15)) - chunk.surface_height(lx, lz.saturating_sub(1));
        ctx.update_xz(bx, bz, gx, gz);
        ctx.update_y(1, 1, if under_fluid { y + 1 } else { UNSET_WATER }, y);
        ctx.apply_root(sctx)
    }

    /// `MaterialSystem.buildSurface`: applies the material rule to every column of `chunk`.
    /// `sctx` must be the sampler context of the chunk's noise fill.
    pub fn build_surface(
        &self,
        chunk: &mut ProtoChunk,
        sctx: &mut SamplerContext,
        biomes: &dyn BiomeLookup,
    ) {
        let min_x = chunk.x * 16;
        let min_z = chunk.z * 16;
        let min_y = chunk.min_y;
        let max_y = chunk.min_y + chunk.height - 1;
        let max_block_y = chunk.highest_filled_block_y();
        let narrowed = Volume::new(
            [16, (max_block_y - min_y + 1).max(1), 16],
            [min_x, min_y, min_z],
        );
        let preliminary_vol = Volume::new([16, 1, 16], [min_x, 0, min_z]);
        let mut ctx = self.new_ctx(narrowed, preliminary_vol, sctx, biomes);
        let eroded = biomes.id_of("minecraft:eroded_badlands");
        let frozen = biomes.id_of("minecraft:frozen_ocean");
        let deep_frozen = biomes.id_of("minecraft:deep_frozen_ocean");
        let is_fluid = |s: u16| block_data::fluid(BlockState(s as u32)).is_some();
        let is_air = |s: u16| BlockState(s as u32).is_air();

        for x in 0..16usize {
            for z in 0..16usize {
                let bx = min_x + x as i32;
                let bz = min_z + z as i32;
                let starting_height = chunk.surface_height(x, z) + 1;
                let surface_biome = biomes.biome_at(bx, starting_height, bz);
                if Some(surface_biome) == eroded {
                    self.eroded_badlands_extension(chunk, x, z, bx, bz, starting_height);
                }
                let height = chunk.surface_height(x, z) + 1;
                let gx = chunk.surface_height((x + 1).min(15), z) - chunk.surface_height(x.saturating_sub(1), z);
                let gz = chunk.surface_height(x, (z + 1).min(15)) - chunk.surface_height(x, z.saturating_sub(1));
                ctx.update_xz(bx, bz, gx, gz);
                let mut stone_above = 0;
                let mut water_height = UNSET_WATER;
                let mut next_ceiling_stone_y = i32::MAX;
                let end_y = min_y;
                let mut y = height;
                while y >= end_y {
                    let old = chunk.get(x, y, z);
                    if is_air(old) {
                        stone_above = 0;
                        water_height = UNSET_WATER;
                    } else if is_fluid(old) {
                        if water_height == UNSET_WATER {
                            water_height = y + 1;
                        }
                    } else {
                        if next_ceiling_stone_y >= y {
                            next_ceiling_stone_y = WAY_BELOW_MIN_Y;
                            let mut look = y - 1;
                            while look >= end_y - 1 {
                                let next = chunk.get(x, look, z);
                                if is_air(next) || is_fluid(next) {
                                    next_ceiling_stone_y = look + 1;
                                    break;
                                }
                                look -= 1;
                            }
                        }
                        stone_above += 1;
                        let stone_below = y - next_ceiling_stone_y + 1;
                        ctx.update_y(stone_above, stone_below, water_height, y);
                        if y >= min_y && y <= max_y
                            && let Some(state) = ctx.apply_root(sctx) {
                                chunk.set(x, y, z, state);
                            }
                    }
                    y -= 1;
                }
                if Some(surface_biome) == frozen || Some(surface_biome) == deep_frozen {
                    let base = if Some(surface_biome) == frozen { 0.0 } else { 0.5 };
                    let min_surface = ctx.min_surface_level(sctx);
                    self.frozen_ocean_extension(chunk, x, z, bx, bz, starting_height, min_surface, base);
                }
            }
        }
    }

    fn eroded_badlands_extension(
        &self,
        chunk: &mut ProtoChunk,
        lx: usize,
        lz: usize,
        bx: i32,
        bz: i32,
        height: i32,
    ) {
        let surf = self.badlands_surface.get(bx as f64, 0.0, bz as f64) as f64;
        let pillar = self.badlands_pillar.get(bx as f64 * 0.2, 0.0, bz as f64 * 0.2);
        let pillar_buffer = (surf * 8.25).abs().min((pillar * 15.0f32) as f64);
        if pillar_buffer <= 0.0 {
            return;
        }
        let roof = self.badlands_pillar_roof.get(bx as f64 * 0.75, 0.0, bz as f64 * 0.75) as f64;
        let floor = (roof * 1.5).abs();
        let extension_top =
            64.0 + (pillar_buffer * pillar_buffer * 2.5).min((floor * 50.0).ceil() + 24.0);
        let start_y = extension_top.floor() as i32;
        if height > start_y {
            return;
        }
        let min_y = chunk.min_y;
        let mut y = start_y;
        while y >= min_y {
            let old = chunk.get(lx, y, lz);
            if block_data::block_id(BlockState(old as u32)) == self.default_block_id {
                break;
            }
            if old == self.water {
                return;
            }
            y -= 1;
        }
        let mut y = start_y;
        while y >= min_y && BlockState(chunk.get(lx, y, lz) as u32).is_air() {
            chunk.set(lx, y, lz, self.default_block);
            y -= 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn frozen_ocean_extension(
        &self,
        chunk: &mut ProtoChunk,
        lx: usize,
        lz: usize,
        bx: i32,
        bz: i32,
        height: i32,
        min_surface_level: i32,
        base_temperature: f32,
    ) {
        let surf = self.iceberg_surface.get(bx as f64, 0.0, bz as f64) as f64;
        let pillar = self.iceberg_pillar.get(bx as f64 * 1.28, 0.0, bz as f64 * 1.28);
        let iceberg = (surf * 8.25).abs().min((pillar * 15.0f32) as f64);
        if iceberg <= 1.8 {
            return;
        }
        let roof = self.iceberg_pillar_roof.get(bx as f64 * 1.17, 0.0, bz as f64 * 1.17) as f64;
        let icebergs_roof = (roof * 1.5).abs();
        let mut top = (iceberg * iceberg * 1.2).min((icebergs_roof * 40.0).ceil() + 14.0);
        // shouldMeltFrozenOceanIcebergSlightly at (x, sea level, z): never above the snow line.
        if frozen_temperature(bx, bz, base_temperature) > 0.1f32 {
            top -= 2.0;
        }
        if top <= 2.0 {
            return;
        }
        let sea = self.sea_level;
        let extension_bottom = sea as f64 - top - 7.0;
        top += sea as f64;
        let extension_top = top;
        let mut random = self.root.at(bx, 0, bz);
        let max_snow_depth = 2 + random.next_int_bound(4);
        let min_snow_height = sea + 18 + random.next_int_bound(10);
        let mut snow_depth = 0;
        let mut y = height.max(extension_top as i32 + 1);
        while y >= min_surface_level {
            let b = chunk.get(lx, y, lz);
            let hit = (BlockState(b as u32).is_air()
                && (y as f64) < (extension_top as i32) as f64
                && random.next_double() > 0.01)
                || (b == self.water
                    && (y as f64) > (extension_bottom as i32) as f64
                    && y < sea
                    && random.next_double() > 0.15);
            if hit {
                if snow_depth <= max_snow_depth && y > min_snow_height {
                    chunk.set(lx, y, lz, self.snow_block);
                    snow_depth += 1;
                } else {
                    chunk.set(lx, y, lz, self.packed_ice);
                }
            }
            y -= 1;
        }
    }
}

/// Per-chunk evaluation state (`MaterialRuleContext`).
struct Ctx<'a> {
    sys: &'a SurfaceRules,
    biome_ids: Vec<Vec<u16>>,
    biomes: &'a dyn BiomeLookup,
    x: i32,
    z: i32,
    y: i32,
    grad_x: i32,
    grad_z: i32,
    surface_depth: i32,
    surface_secondary: Option<f64>,
    min_surface_level: Option<i32>,
    water_height: i32,
    stone_below: i32,
    stone_above: i32,
    biome: Option<u16>,
    noise2d: Vec<Option<f64>>,
    volume: Volume,
    prefilled: Vec<(Vec<f32>, Vec<f32>)>,
    preliminary_vol: Volume,
    preliminary_buf: Option<Vec<f32>>,
}

impl Ctx<'_> {
    fn update_xz(&mut self, x: i32, z: i32, gx: i32, gz: i32) {
        self.x = x;
        self.z = z;
        self.grad_x = gx;
        self.grad_z = gz;
        self.surface_depth = self.sys.surface_depth(x, z);
        self.surface_secondary = None;
        self.min_surface_level = None;
        for n in self.noise2d.iter_mut() {
            *n = None;
        }
    }

    fn update_y(&mut self, above: i32, below: i32, water: i32, y: i32) {
        self.biome = None;
        self.y = y;
        self.water_height = water;
        self.stone_below = below;
        self.stone_above = above;
    }

    fn secondary(&mut self) -> f64 {
        if let Some(v) = self.surface_secondary {
            return v;
        }
        let v = self.sys.surface_secondary.get(self.x as f64, 0.0, self.z as f64) as f64;
        self.surface_secondary = Some(v);
        v
    }

    fn biome(&mut self) -> u16 {
        if let Some(b) = self.biome {
            return b;
        }
        let b = self.biomes.biome_at(self.x, self.y, self.z);
        self.biome = Some(b);
        b
    }

    fn min_surface_level(&mut self, sctx: &mut SamplerContext) -> i32 {
        if let Some(v) = self.min_surface_level {
            return v;
        }
        let level = match self.preliminary_vol.index_of_block(self.x, 0, self.z) {
            Some(idx) => {
                if self.preliminary_buf.is_none() {
                    let mut buf = vec![0.0f32; self.preliminary_vol.len()];
                    self.sys.preliminary.sample_volume(sctx, &self.preliminary_vol, &mut buf);
                    self.preliminary_buf = Some(buf);
                }
                self.preliminary_buf.as_ref().unwrap()[idx]
            }
            None => self.sys.preliminary.sample_value(sctx, self.x, 0, self.z),
        };
        let v = (level.floor() as i32).wrapping_add(self.surface_depth) - 8;
        self.min_surface_level = Some(v);
        v
    }

    fn apply_root(&mut self, sctx: &mut SamplerContext) -> Option<u16> {
        let sys = self.sys;
        self.apply(&sys.rule, sctx)
    }

    fn test(&mut self, c: &Cond, sctx: &mut SamplerContext) -> bool {
        let sys = self.sys;
        match c {
            Cond::AbovePreliminarySurface => self.y >= self.min_surface_level(sctx),
            Cond::Biome(i) => {
                let b = self.biome();
                self.biome_ids[*i].contains(&b)
            }
            Cond::Hole => self.surface_depth <= 0,
            Cond::NoiseThreshold { noise, min, max, is3d } => {
                let v = if *is3d {
                    sys.noises[*noise].get(self.x as f64, self.y as f64, self.z as f64) as f64
                } else if let Some(v) = self.noise2d[*noise] {
                    v
                } else {
                    let v = sys.noises[*noise].get(self.x as f64, 0.0, self.z as f64) as f64;
                    self.noise2d[*noise] = Some(v);
                    v
                };
                v >= *min && v <= *max
            }
            Cond::Not(inner) => !self.test(inner, sctx),
            Cond::Steep => self.grad_x <= -4 || self.grad_z >= 4,
            Cond::StoneDepth { offset, add_surface_depth, secondary, ceiling } => {
                let stone = if *ceiling { self.stone_below } else { self.stone_above };
                let sd = if *add_surface_depth { self.surface_depth } else { 0 };
                let sec = if *secondary == 0 {
                    0
                } else {
                    let s = self.secondary();
                    map(s, -1.0, 1.0, 0.0, *secondary as f64) as i32
                };
                stone <= 1 + offset + sd + sec
            }
            Cond::VerticalGradient { random, true_at, false_at } => {
                let t = true_at.resolve(sys.min_y, sys.height);
                let f = false_at.resolve(sys.min_y, sys.height);
                if self.y <= t {
                    return true;
                }
                if self.y >= f {
                    return false;
                }
                let p = map(self.y as f64, t as f64, f as f64, 1.0, 0.0);
                let mut r = sys.random_factories[*random].at(self.x, self.y, self.z);
                (r.next_float() as f64) < p
            }
            Cond::Water { offset, mult, add_stone_depth } => {
                self.water_height == UNSET_WATER
                    || self.y + if *add_stone_depth { self.stone_above } else { 0 }
                        >= self.water_height + offset + self.surface_depth * mult
            }
            Cond::YAbove { anchor, mult, add_stone_depth } => {
                self.y + if *add_stone_depth { self.stone_above } else { 0 }
                    >= anchor.resolve(sys.min_y, sys.height) + self.surface_depth * mult
            }
        }
    }

    fn apply(&mut self, r: &Rule, sctx: &mut SamplerContext) -> Option<u16> {
        match r {
            Rule::Bandlands => Some(self.sys.band(self.x, self.y, self.z)),
            Rule::Block(b) => Some(*b),
            Rule::Condition(c, then) => {
                if self.test(c, sctx) {
                    self.apply(then, sctx)
                } else {
                    None
                }
            }
            Rule::Sequence(list) => {
                for r in list {
                    if let Some(s) = self.apply(r, sctx) {
                        return Some(s);
                    }
                }
                None
            }
            Rule::OreVein(o) => self.ore_vein(o, sctx),
        }
    }

    fn ore_vein(&mut self, o: &OreVein, sctx: &mut SamplerContext) -> Option<u16> {
        let idx = self.volume.index_of_block(self.x, self.y, self.z);
        let density = match idx {
            Some(i) => self.prefilled[o.id].0[i],
            None => o.density.sample_value(sctx, self.x, self.y, self.z),
        };
        if density <= 0.0 {
            return None;
        }
        let mut random = self.sys.ore_factory.at(self.x, self.y, self.z);
        if random.next_float() > density {
            return None;
        }
        let richness = match idx {
            Some(i) => self.prefilled[o.id].1[i],
            None => o.richness.sample_value(sctx, self.x, self.y, self.z),
        };
        if random.next_float() < richness
            && o.filler_gap.sample_value(sctx, self.x, self.y, self.z) < 0.0
        {
            Some(if random.next_float() < o.raw_chance { o.raw } else { o.ore })
        } else {
            Some(o.filler)
        }
    }
}

//! Biome decoration: feature ordering (`FeatureSorter`), placement modifiers, and the
//! ore / scattered ore / disk / spring features (`ChunkGenerator.applyBiomeDecoration`).
//!
//! Only these feature types are implemented; placed features of any other type (trees,
//! vegetation, lakes, geodes, ...) take part in the ordering but place nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use composter_data::blocks as block_data;
use composter_world::BlockState;
use serde_json::Value;

use super::carver::msin;
use super::chunk::ProtoChunk;
use super::data::WorldgenData;
use super::provider::{HeightP, IntP};
use super::random::{RandomSource, Xoroshiro};
use super::settings::block_state;
use super::surface::BiomeLookup;

pub(crate) mod bu;
mod coral;
mod dripstone;
mod extra;
mod fossil;
mod freeze;
mod fungus;
mod geode;
mod growth;
mod lake;
mod misc;
mod mushroom;
mod providers;
mod room;
mod sculk;
mod survive;
pub(crate) mod tree;
mod veg;

use bu::Dir;
use providers::StateProvider;

type Pos = (i32, i32, i32);

/// Diagnostics: records every tree placement (`TreeFeature.place`) while enabled.
pub mod trace {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    pub struct TreeRecord {
        /// The chunk whose decoration placed the tree, and the decoration level (see
        /// `VanillaGenerator::decoration_writes`).
        pub chunk: (i32, i32),
        pub level: usize,
        pub origin: (i32, i32, i32),
        pub placed: bool,
        /// Trunk positions and the state written there, plus the foliage positions and states.
        pub trunks: Vec<((i32, i32, i32), u16)>,
        pub foliage: Vec<((i32, i32, i32), u16)>,
        /// Decorator writes (filled in after the decorators ran).
        pub decorations: Vec<((i32, i32, i32), u16)>,
    }

    pub static ENABLED: AtomicBool = AtomicBool::new(false);
    /// `COMPOSTER_TRACE_RANDOM=1` with a dump: every `next(bits)` of the dumped top level feature as
    /// `(bits, result)`, written next to the dump as `.rlog` (compare with the replay's `.vrlog`).
    pub static RLOGGING: AtomicBool = AtomicBool::new(false);
    pub static RLOG: Mutex<Vec<(u32, i32)>> = Mutex::new(Vec::new());
    pub static LEVEL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn describe(s: u16) -> String {
        let s = composter_world::BlockState(u32::from(s));
        let props: Vec<String> = composter_data::blocks::properties(s).map(|(k, v)| format!("{k}={v}")).collect();
        let name = composter_data::blocks::name(s).unwrap_or("minecraft:air");
        if props.is_empty() { name.to_string() } else { format!("{name}[{}]", props.join(",")) }
    }

    /// `COMPOSTER_DUMP_FEATURE=x,y,z`: the feature placed at that origin, seen as the region before the
    /// placement plus the random state, for replaying it on the official server code
    /// (`tools/featreplay`). Returns the dump header and the write index to diff from.
    pub fn dump_before(r: &super::Region, random: &super::DecoRandom, origin: (i32, i32, i32)) -> Option<(String, usize)> {
        static WANT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        let want = WANT.get_or_init(|| std::env::var("COMPOSTER_DUMP_FEATURE").ok()).as_ref()?;
        if *want != format!("{},{},{}", origin.0, origin.1, origin.2) {
            return None;
        }
        dump_region(r, random, origin)
    }

    /// `COMPOSTER_DUMP_PLACED=<placed feature id>@cx,cz`: the top level placed feature in that chunk.
    pub fn dump_placed(r: &super::Region, random: &super::DecoRandom, id: &str, origin: (i32, i32, i32)) -> Option<(String, usize)> {
        static WANT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        let want = WANT.get_or_init(|| std::env::var("COMPOSTER_DUMP_PLACED").ok()).as_ref()?;
        let (fid, chunk) = want.split_once('@')?;
        if chunk != format!("{},{}", r.cx, r.cz) || (fid != "*" && fid != id) {
            return None;
        }
        let (text, from) = dump_region(r, random, origin)?;
        if std::env::var_os("COMPOSTER_TRACE_RANDOM").is_some() {
            RLOG.lock().unwrap().clear();
            RLOGGING.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Some((format!("feature {id}
{text}"), from))
    }

    fn dump_region(r: &super::Region, random: &super::DecoRandom, origin: (i32, i32, i32)) -> Option<(String, usize)> {
        let level: usize = std::env::var("COMPOSTER_DUMP_LEVEL").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
        if LEVEL.load(std::sync::atomic::Ordering::Relaxed) != level {
            return None;
        }
        let (lo, hi) = random.halves();
        let (x0, x1) = ((r.cx - 1) * 16, (r.cx + 2) * 16 - 1);
        let (z0, z1) = ((r.cz - 1) * 16, (r.cz + 2) * 16 - 1);
        let (y0, y1) = match std::env::var("COMPOSTER_DUMP_Y").ok().map(|v| v.split(',').map(|t| t.parse::<i32>().unwrap()).collect::<Vec<_>>()) {
            Some(v) => (v[0], v[1]),
            None => (origin.1 - 24, origin.1 + 48),
        };
        let (y0, y1) = (y0.max(r.min_y), y1.min(r.min_y + r.height - 1));
        let mut palette: Vec<String> = Vec::new();
        let mut index = std::collections::HashMap::new();
        let mut data = String::new();
        for y in y0..=y1 {
            for z in z0..=z1 {
                for x in x0..=x1 {
                    let st = r.get(x, y, z);
                    let i = *index.entry(st).or_insert_with(|| {
                        palette.push(describe(st));
                        palette.len() - 1
                    });
                    data.push_str(&i.to_string());
                    data.push(' ');
                }
            }
            data.push('\n');
        }
        let mut bpal: Vec<&str> = Vec::new();
        let mut bdata = String::new();
        for y in y0..=y1 {
            for z in z0..=z1 {
                for x in x0..=x1 {
                    let n = crate::vanilla::biome::biome_name(r.biomes.biome_at(x, y, z));
                    let i = bpal.iter().position(|b| *b == n).unwrap_or_else(|| {
                        bpal.push(n);
                        bpal.len() - 1
                    });
                    bdata.push_str(&i.to_string());
                    bdata.push(' ');
                }
            }
            bdata.push('\n');
        }
        let mut out = format!(
            "rng {lo} {hi}\ngauss {}\norigin {} {} {}\nworld {} {}\nbox {x0} {y0} {z0} {x1} {y1} {z1}\npalette {}\n",
            random.gauss_cache().map_or("none".to_string(), |g| g.to_bits().to_string()), origin.0, origin.1, origin.2, r.min_y, r.height, palette.len()
        );
        for p in &palette {
            out.push_str(p);
            out.push('\n');
        }
        out.push_str("data\n");
        out.push_str(&data);
        out.push_str(&format!("biomes {}\n", bpal.len()));
        for b in &bpal {
            out.push_str(&format!("{b}\n"));
        }
        out.push_str("bdata\n");
        out.push_str(&bdata);
        for (name, hm) in [("WORLD_SURFACE_WG", super::Hm::WorldSurfaceWg), ("OCEAN_FLOOR_WG", super::Hm::OceanFloorWg)] {
            out.push_str(&format!("hm {name}\n"));
            for z in z0..=z1 {
                for x in x0..=x1 {
                    out.push_str(&format!("{} ", r.height(hm, x, z)));
                }
            }
            out.push('\n');
        }
        Some((out, r.writes.len()))
    }

    pub fn dump_after(r: &super::Region, dump: Option<(String, usize)>, placed: bool) {
        let Some((mut out, from)) = dump else { return };
        let rlog = if RLOGGING.swap(false, std::sync::atomic::Ordering::Relaxed) { Some(std::mem::take(&mut *RLOG.lock().unwrap())) } else { None };
        out.push_str(&format!("ours placed {placed}\n"));
        for ((x, y, z), _, s) in &r.writes[from..] {
            out.push_str(&format!("w {x} {y} {z} {}\n", describe(*s)));
        }
        let mut path = std::env::var("COMPOSTER_DUMP_FILE").unwrap_or_else(|_| "feature_dump.txt".into());
        if let Some(id) = out.strip_prefix("feature ").and_then(|t| t.lines().next()) {
            path = path.replace("{}", &id.replace(':', "_"));
        }
        if let Some(log) = rlog {
            let text: String = log.iter().map(|(b, v)| format!("{b} {v}\n")).collect();
            std::fs::write(format!("{path}.rlog"), text).unwrap();
        }
        std::fs::write(path, out).unwrap();
    }
    pub static TREES: Mutex<Vec<TreeRecord>> = Mutex::new(Vec::new());
}

// ---------------------------------------------------------------- random

/// `WorldgenRandom` over a Xoroshiro source (used for decoration).
/// The Marsaglia polar cache lives in the `LegacyRandomSource` half of the real object and
/// `WorldgenRandom.setSeed` never resets it, so it survives the per-feature reseeding.
pub struct DecoRandom(Xoroshiro, Option<f64>);

impl DecoRandom {
    pub fn new() -> Self {
        DecoRandom(Xoroshiro::new(0), None)
    }
    pub fn set_decoration_seed(&mut self, seed: i64, x: i32, z: i32) -> i64 {
        self.0.set_seed(seed);
        let x_scale = self.bits_long() | 1;
        let z_scale = self.bits_long() | 1;
        let result = (x as i64)
            .wrapping_mul(x_scale)
            .wrapping_add((z as i64).wrapping_mul(z_scale))
            ^ seed;
        self.0.set_seed(result);
        result
    }
    /// The pending Marsaglia polar value (diagnostics).
    pub fn gauss_cache(&self) -> Option<f64> {
        self.1
    }
    /// The raw Xoroshiro state (diagnostics).
    pub fn halves(&self) -> (i64, i64) {
        self.0.halves()
    }
    pub fn set_feature_seed(&mut self, seed: i64, index: i32, step: i32) {
        self.0.set_seed(
            seed.wrapping_add(index as i64)
                .wrapping_add(10000 * step as i64),
        );
    }
}

impl Default for DecoRandom {
    fn default() -> Self {
        Self::new()
    }
}

impl DecoRandom {
    #[inline]
    fn next(&mut self, bits: u32) -> i32 {
        let v = ((self.0.next_long() as u64) >> (64 - bits)) as i32;
        if trace::RLOGGING.load(std::sync::atomic::Ordering::Relaxed) {
            trace::RLOG.lock().unwrap().push((bits, v));
        }
        v
    }
    fn bits_long(&mut self) -> i64 {
        let hi = self.next(32) as i64;
        let lo = self.next(32) as i64;
        (hi << 32).wrapping_add(lo)
    }
}

impl RandomSource for DecoRandom {
    fn set_seed(&mut self, seed: i64) {
        self.0.set_seed(seed)
    }
    fn next_int(&mut self) -> i32 {
        self.next(32)
    }
    fn next_int_bound(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "Bound must be positive");
        if bound & (bound - 1) == 0 {
            return ((bound as i64 * self.next(31) as i64) >> 31) as i32;
        }
        loop {
            let sample = self.next(31);
            let m = sample % bound;
            if sample.wrapping_sub(m).wrapping_add(bound - 1) >= 0 {
                return m;
            }
        }
    }
    fn next_long(&mut self) -> i64 {
        self.bits_long()
    }
    fn next_boolean(&mut self) -> bool {
        self.next(1) != 0
    }
    fn next_float(&mut self) -> f32 {
        self.next(24) as f32 * 5.9604645E-8
    }
    fn next_double(&mut self) -> f64 {
        let upper = (self.next(26) as i64) << 27;
        let lower = self.next(27) as i64;
        (upper + lower) as f64 * 1.1102230246251565E-16
    }
    fn next_gaussian(&mut self) -> f64 {
        if let Some(v) = self.1.take() {
            return v;
        }
        loop {
            let a = 2.0 * self.next_double() - 1.0;
            let b = 2.0 * self.next_double() - 1.0;
            let d = a * a + b * b;
            if d < 1.0 && d != 0.0 {
                let m = (-2.0 * d.ln() / d).sqrt();
                self.1 = Some(b * m);
                return a * m;
            }
        }
    }
}

// ---------------------------------------------------------------- heightmaps

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hm {
    WorldSurface,
    OceanFloor,
    MotionBlocking,
    MotionBlockingNoLeaves,
    /// `WORLD_SURFACE_WG`: frozen at the terrain stage during the features step.
    WorldSurfaceWg,
    /// `OCEAN_FLOOR_WG`: frozen at the terrain stage during the features step.
    OceanFloorWg,
}

fn parse_hm(s: &str) -> Option<Hm> {
    Some(match s {
        "WORLD_SURFACE" => Hm::WorldSurface,
        "WORLD_SURFACE_WG" => Hm::WorldSurfaceWg,
        "OCEAN_FLOOR" => Hm::OceanFloor,
        "OCEAN_FLOOR_WG" => Hm::OceanFloorWg,
        "MOTION_BLOCKING" => Hm::MotionBlocking,
        "MOTION_BLOCKING_NO_LEAVES" => Hm::MotionBlockingNoLeaves,
        _ => return None,
    })
}

fn is_leaves(s: u16) -> bool {
    block_data::block_id(BlockState(s as u32))
        .and_then(block_data::block_name)
        .is_some_and(|n| n.ends_with("_leaves"))
}

/// The 26.3 heightmap predicate for motion blocking states: membership of the block tag
/// `blocks_motion_in_heightmap` (`blocks_motion_in_heightmap_no_leaves` when `leaves` is false).
/// It is not the collision shape: chorus plants (`forceSolidOff`) and cobwebs are not in it,
/// pressure plates and hanging signs are. Used by `OCEAN_FLOOR(_WG)` and `MOTION_BLOCKING(_NO_LEAVES)`.
pub(crate) fn heightmap_blocks_motion(s: u16, leaves: bool) -> bool {
    static TABLES: std::sync::OnceLock<[Vec<bool>; 2]> = std::sync::OnceLock::new();
    let t = TABLES.get_or_init(|| {
        let tags = Tags::new(WorldgenData::embedded());
        ["minecraft:blocks_motion_in_heightmap_no_leaves", "minecraft:blocks_motion_in_heightmap"].map(|name| {
            let set = tags.tag(name);
            let mut v = vec![false; set.iter().max().map_or(0, |m| usize::from(*m) + 1)];
            for b in set.iter() {
                v[usize::from(*b)] = true;
            }
            v
        })
    });
    let Some(id) = block_data::block_id(BlockState(u32::from(s))) else {
        return false;
    };
    t[usize::from(leaves)].get(usize::from(id)).copied().unwrap_or(false)
}

fn hm_matches(kind: Hm, s: u16) -> bool {
    let st = BlockState(s as u32);
    match kind {
        Hm::WorldSurface | Hm::WorldSurfaceWg => !st.is_air(),
        Hm::OceanFloor | Hm::OceanFloorWg => heightmap_blocks_motion(s, true),
        Hm::MotionBlocking => heightmap_blocks_motion(s, true) || block_data::fluid(st).is_some(),
        Hm::MotionBlockingNoLeaves => heightmap_blocks_motion(s, false) || block_data::fluid(st).is_some(),
    }
}

// ---------------------------------------------------------------- region

/// The writable part of a group of terrain chunks while their FEATURES
/// passes run in sequence. Move section ownership into each 3x3 Region and
/// back instead of replaying every previous write for each successive pass.
/// The original terrain cache remains immutable, including across workers.
pub(super) struct FeatureWindow {
    x0: i32,
    z0: i32,
    width: usize,
    sections: Vec<Option<Box<[u16]>>>,
    touched: Vec<[i32; 256]>,
}

impl FeatureWindow {
    pub(super) fn new(x0: i32, z0: i32, width: usize, depth: usize, height: i32) -> Self {
        Self {
            x0,
            z0,
            width,
            sections: vec![None; width * depth * (height as usize).div_ceil(16)],
            touched: vec![[i32::MIN; 256]; width * depth],
        }
    }

    pub(super) fn swap_region(&mut self, region: &mut Region) {
        let x = (region.cx - 1 - self.x0) as usize;
        let z = (region.cz - 1 - self.z0) as usize;
        let tiles = self.touched.len();
        debug_assert!(x + 3 <= self.width && (z + 3) * self.width <= tiles);
        for row in 0..3 {
            let i = (z + row) * self.width + x;
            let j = row * 3;
            self.touched[i..i + 3].swap_with_slice(&mut region.touched[j..j + 3]);
            for (window, local) in self.sections.chunks_exact_mut(tiles).zip(region.sections.as_chunks_mut::<9>().0.iter_mut()) {
                window[i..i + 3].swap_with_slice(&mut local[j..j + 3]);
            }
        }
    }
}

/// The decoration region of one chunk: its 3x3 neighbourhood of terrain chunks plus the writes
/// made so far.
pub struct Region<'a> {
    protos: Vec<&'a ProtoChunk>,
    pub cx: i32,
    pub cz: i32,
    pub min_y: i32,
    /// The build height (`level.getHeight()`): writes outside it are dropped.
    pub height: i32,
    /// The generation depth (`getGenDepth`, the noise height) height anchors resolve against.
    pub gen_height: i32,
    // A decoration region always spans 3x3 chunks. Copy a 16-high section only
    // on its first write; hot feature probes then need no hash lookup or allocation.
    sections: Vec<Option<Box<[u16]>>>,
    touched: Vec<[i32; 256]>,
    /// `(position, state seen before, state written)` in write order.
    pub writes: Vec<(Pos, u16, u16)>,
    pub biomes: &'a dyn BiomeLookup,
    /// Central chunk only; preceding structure edits override the immutable source grid.
    pub(crate) biome_edits: std::collections::BTreeMap<usize, u16>,
    /// The world seed (`WorldGenLevel.getSeed`), set by [`FeatureSet::decorate`].
    pub seed: i64,
    pub sea_level: i32,
    /// Block entity data (`id`, `x`, `y`, `z`, ...) of the structure blocks placed so far.
    pub block_entities: std::collections::BTreeMap<Pos, composter_nbt::Compound>,
    /// Entities structures created (`addFreshEntityWithPassengers`) as vanilla entity NBT.
    pub entities: Vec<composter_nbt::Compound>,
    pub(crate) command_mobs: Vec<composter_world::TemplateMob>,
    /// Pieces whose cave spider spawner this region placed (`hasPlacedSpider` turned true).
    pub placed_spiders: Vec<crate::vanilla::structure::legacy::PieceKey>,
    /// Final template Y after post-processing, keyed by the unmodified start and piece index.
    pub template_heights: Vec<(crate::vanilla::structure::legacy::PieceKey, i32)>,
    /// Final scattered features for this chunk's structure save, not shared generation stubs.
    pub(crate) scattered_pieces: Vec<(super::structure::legacy::PieceKey, super::structure::start::Piece)>,
    /// `WorldGenRegion.getRandom()` (`worldgen_region_random` at the chunk origin), created on first use.
    pub level_random: Option<crate::vanilla::random::AnyRandom>,
    /// Positions a structure piece marked for post processing (`markPosForPostprocessing`): they
    /// take their neighbour shape once the chunk is decorated (`LevelChunk.postProcessGeneration`).
    pub shape_marks: Vec<Pos>,
    /// Mushrooms set without UPDATE_KNOWN_SHAPE: recheck survival after lighting.
    pub mushroom_checks: Vec<Pos>,
    /// Leaf blocks a `LeavesBlock.updateShape` call scheduled a block tick for (kept in the chunk's
    /// tick container in vanilla and run once the chunk is loaded).
    pub leaf_ticks: Vec<Pos>,
    /// Falling blocks (`FallingBlock` / `BrushableBlock`) an `updateShape` call scheduled a block
    /// tick for while a structure template was placed; the tick runs once the chunk is loaded.
    pub fall_ticks: Vec<Pos>,
}

impl<'a> Region<'a> {
    /// Copy only the centre column of our 3x3 generation window. Include seeded
    /// neighbour writes and preceding features, but roll back the current structure
    /// for the pre-placement snapshot visible to transformers.
    pub(crate) fn structure_snapshot(&self, writes: &[composter_world::StructureWrite]) -> Vec<u16> {
        let mut states = Vec::with_capacity(self.height as usize * 256);
        for y in self.min_y..self.min_y + self.height {
            for z in 0..16 {
                for x in 0..16 {
                    states.push(self.get(self.cx * 16 + x, y, self.cz * 16 + z));
                }
            }
        }
        for write in writes {
            let (x, y, z) = write.pos;
            if (x >> 4, z >> 4) == (self.cx, self.cz) && self.in_world(y) {
                let index = ((y - self.min_y) * 16 + (z & 15)) * 16 + (x & 15);
                states[index as usize] = write.previous;
            }
        }
        states
    }

    pub fn new(protos: Vec<&'a ProtoChunk>, cx: i32, cz: i32, biomes: &'a dyn BiomeLookup) -> Self {
        let (min_y, height) = (protos[0].min_y, protos[0].height);
        Self {
            protos,
            cx,
            cz,
            min_y,
            height,
            gen_height: height,
            sections: vec![None; 9 * (height as usize).div_ceil(16)],
            touched: vec![[i32::MIN; 256]; 9],
            writes: Vec::new(),
            biomes,
            seed: 0,
            sea_level: 63,
            block_entities: Default::default(),
            biome_edits: Default::default(),
            entities: Vec::new(),
            command_mobs: Vec::new(),
            placed_spiders: Vec::new(),
            template_heights: Vec::new(),
            scattered_pieces: Vec::new(),
            level_random: None,
            shape_marks: Vec::new(),
            mushroom_checks: Vec::new(),
            leaf_ticks: Vec::new(),
            fall_ticks: Vec::new(),
        }
    }

    #[inline]
    fn chunk_index(&self, x: i32, z: i32) -> Option<usize> {
        let (dx, dz) = ((x >> 4) - self.cx, (z >> 4) - self.cz);
        if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
            return None;
        }
        Some(((dz + 1) * 3 + dx + 1) as usize)
    }

    fn proto(&self, x: i32, z: i32) -> Option<&ProtoChunk> {
        Some(self.protos[self.chunk_index(x, z)?])
    }

    #[inline]
    fn slot(&self, x: i32, y: i32, z: i32) -> Option<(usize, usize)> {
        if !self.in_world(y) {
            return None;
        }
        let chunk = self.chunk_index(x, z)?;
        let index = self.protos[chunk].index((x & 15) as usize, y, (z & 15) as usize);
        Some((chunk, index))
    }

    #[inline]
    fn read_slot(&self, chunk: usize, index: usize) -> u16 {
        match &self.sections[9 * (index / 4096) + chunk] {
            Some(section) => section[index % 4096],
            None => self.protos[chunk].blocks[index],
        }
    }

    #[inline]
    fn write_slot(&mut self, chunk: usize, index: usize, y: i32, state: u16) {
        let section = self.sections[9 * (index / 4096) + chunk].get_or_insert_with(|| {
            let start = index / 4096 * 4096;
            let blocks = &self.protos[chunk].blocks;
            Box::from(&blocks[start..(start + 4096).min(blocks.len())])
        });
        section[index % 4096] = state;
        let top = &mut self.touched[chunk][index % 256];
        *top = (*top).max(y);
    }

    pub fn in_world(&self, y: i32) -> bool {
        y >= self.min_y && y < self.min_y + self.height
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32, z: i32) -> u16 {
        self.slot(x, y, z).map_or(0, |(chunk, index)| self.read_slot(chunk, index))
    }

    pub fn is_air(&self, x: i32, y: i32, z: i32) -> bool {
        BlockState(self.get(x, y, z) as u32).is_air()
    }

    /// Whether the position is inside the world height and the region's chunks.
    pub fn loaded(&self, x: i32, y: i32, z: i32) -> bool {
        self.in_world(y) && self.proto(x, z).is_some()
    }

    /// Applies the writes of an earlier-decorated neighbour without recording them: only the ones
    /// that still match the state they were computed on are kept.
    pub fn seed(&mut self, writes: &[(Pos, u16, u16)]) {
        for &((x, y, z), old, s) in writes {
            if let Some((chunk, index)) = self.slot(x, y, z)
                && self.read_slot(chunk, index) == old
            {
                self.write_slot(chunk, index, y, s);
            }
        }
    }

    /// `ensureCanWrite` + `setBlock`.
    pub fn set(&mut self, x: i32, y: i32, z: i32, state: u16) -> bool {
        let Some((chunk, index)) = self.slot(x, y, z) else { return false };
        let old = self.read_slot(chunk, index);
        self.write_slot(chunk, index, y, state);
        self.writes.push(((x, y, z), old, state));
        true
    }

    /// `WorldGenLevel.getHeight`: the y above the highest block matching `kind`.
    pub fn height(&self, kind: Hm, x: i32, z: i32) -> i32 {
        let Some(chunk) = self.chunk_index(x, z) else {
            return self.min_y;
        };
        let p = self.protos[chunk];
        let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
        match kind {
            Hm::OceanFloorWg => return p.ocean_floor_wg[lz * 16 + lx],
            Hm::WorldSurfaceWg => return p.world_surface_wg[lz * 16 + lx],
            _ => {}
        }
        let mut top = p.surface_height(lx, lz).max(p.min_y);
        top = top.max(self.touched[chunk][lz * 16 + lx]);
        let mut y = top;
        while y >= self.min_y {
            if hm_matches(kind, self.get(x, y, z)) {
                return y + 1;
            }
            y -= 1;
        }
        self.min_y
    }

    /// `getHeight(OCEAN_FLOOR_WG)`: during the features step the worldgen heightmaps are frozen at
    /// the terrain stage (`ProtoChunk.setBlockState` only updates the final heightmaps), so writes
    /// such as structure pieces do not move it.
    pub fn ocean_floor_wg(&self, x: i32, z: i32) -> i32 {
        self.height(Hm::OceanFloorWg, x, z)
    }
}

// ---------------------------------------------------------------- tags

pub struct Tags {
    data: &'static WorldgenData,
    cache: Mutex<HashMap<String, Arc<HashSet<u16>>>>,
}

impl Tags {
    pub fn new(data: &'static WorldgenData) -> Self {
        Self {
            data,
            cache: Mutex::new(HashMap::new()),
        }
    }

    fn collect(&self, tag: &str, out: &mut HashSet<u16>, depth: usize) {
        let name = tag.strip_prefix('#').unwrap_or(tag);
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        let Some(v) = self.data.raw(&format!("tags/block/{name}")) else {
            return;
        };
        if depth > 16 {
            return;
        }
        for e in v["values"].as_array().into_iter().flatten() {
            let id = e.as_str().or_else(|| e["id"].as_str());
            let Some(id) = id else { continue };
            if id.starts_with('#') {
                self.collect(id, out, depth + 1);
            } else if let Some(b) = block_data::block_id_by_name(id) {
                out.insert(b);
            }
        }
    }

    pub fn tag(&self, tag: &str) -> Arc<HashSet<u16>> {
        let mut c = self.cache.lock().unwrap();
        if let Some(s) = c.get(tag) {
            return s.clone();
        }
        let mut set = HashSet::new();
        self.collect(tag, &mut set, 0);
        let s = Arc::new(set);
        c.insert(tag.to_string(), s.clone());
        s
    }

    fn collect_ordered(&self, tag: &str, out: &mut Vec<u16>, depth: usize) {
        let name = tag.strip_prefix('#').unwrap_or(tag);
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        let Some(v) = self.data.raw(&format!("tags/block/{name}")) else {
            return;
        };
        if depth > 16 {
            return;
        }
        for e in v["values"].as_array().into_iter().flatten() {
            let Some(id) = e.as_str().or_else(|| e["id"].as_str()) else {
                continue;
            };
            if id.starts_with('#') {
                self.collect_ordered(id, out, depth + 1);
            } else if let Some(b) = block_data::block_id_by_name(id)
                && !out.contains(&b)
            {
                out.push(b);
            }
        }
    }

    /// A `HolderSet<Block>` in its iteration order (`HolderSet.getRandomElement` picks by index).
    pub fn holder_list(&self, v: &Value) -> Option<Vec<u16>> {
        match v {
            Value::String(s) if s.starts_with('#') => {
                let mut out = Vec::new();
                self.collect_ordered(s, &mut out, 0);
                Some(out)
            }
            Value::String(s) => Some(vec![block_data::block_id_by_name(s)?]),
            Value::Array(a) => a
                .iter()
                .map(|e| block_data::block_id_by_name(e.as_str()?))
                .collect(),
            _ => None,
        }
    }

    /// A `HolderSet<Block>`: a single id, a list of ids or a `#tag`.
    pub fn holder_set(&self, v: &Value) -> Option<Arc<HashSet<u16>>> {
        match v {
            Value::String(s) if s.starts_with('#') => Some(self.tag(s)),
            Value::String(s) => Some(Arc::new(HashSet::from([block_data::block_id_by_name(s)?]))),
            Value::Array(a) => {
                let mut set = HashSet::new();
                for e in a {
                    set.insert(block_data::block_id_by_name(e.as_str()?)?);
                }
                Some(Arc::new(set))
            }
            _ => None,
        }
    }
}

fn block_of(state: u16) -> Option<u16> {
    block_data::block_id(BlockState(state as u32))
}

// ---------------------------------------------------------------- rule tests (ores)

enum RuleTest {
    AlwaysTrue,
    TagMatch(Arc<HashSet<u16>>),
    BlockMatch(u16),
    StateMatch(u16),
    RandomBlockMatch(u16, f32),
    RandomStateMatch(u16, f32),
    HeightMatch(i32, i32),
    Not(Box<RuleTest>),
    AnyOf(Vec<RuleTest>),
    AllOf(Vec<RuleTest>),
}

impl RuleTest {
    fn parse(v: &Value, tags: &Tags) -> Option<RuleTest> {
        let ty = v["predicate_type"].as_str()?;
        let ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
        let list = |k: &str| -> Option<Vec<RuleTest>> {
            v[k].as_array()?
                .iter()
                .map(|r| RuleTest::parse(r, tags))
                .collect()
        };
        Some(match ty {
            "always_true" => RuleTest::AlwaysTrue,
            "tag_match" => RuleTest::TagMatch(tags.tag(v["tag"].as_str()?)),
            "block_match" => {
                RuleTest::BlockMatch(block_data::block_id_by_name(v["block"].as_str()?)?)
            }
            "blockstate_match" => RuleTest::StateMatch(block_state(&v["block_state"])),
            "random_block_match" => RuleTest::RandomBlockMatch(
                block_data::block_id_by_name(v["block"].as_str()?)?,
                v["probability"].as_f64()? as f32,
            ),
            "random_blockstate_match" => RuleTest::RandomStateMatch(
                block_state(&v["block_state"]),
                v["probability"].as_f64()? as f32,
            ),
            "height_match" => RuleTest::HeightMatch(
                v["min_inclusive"].as_i64()? as i32,
                v["max_inclusive"].as_i64()? as i32,
            ),
            "not" => RuleTest::Not(Box::new(RuleTest::parse(&v["rule"], tags)?)),
            "any_of" => RuleTest::AnyOf(list("rules")?),
            "all_of" => RuleTest::AllOf(list("rules")?),
            _ => return None,
        })
    }

    fn test(&self, state: u16, y: i32, random: &mut DecoRandom) -> bool {
        match self {
            RuleTest::AlwaysTrue => true,
            RuleTest::TagMatch(set) => block_of(state).is_some_and(|b| set.contains(&b)),
            RuleTest::BlockMatch(b) => block_of(state) == Some(*b),
            RuleTest::StateMatch(s) => state == *s,
            RuleTest::RandomBlockMatch(b, p) => {
                block_of(state) == Some(*b) && random.next_float() < *p
            }
            RuleTest::RandomStateMatch(s, p) => state == *s && random.next_float() < *p,
            RuleTest::HeightMatch(min, max) => *min <= y && y <= *max,
            RuleTest::Not(r) => !r.test(state, y, random),
            RuleTest::AnyOf(l) => l.iter().any(|r| r.test(state, y, random)),
            RuleTest::AllOf(l) => l.iter().all(|r| r.test(state, y, random)),
        }
    }
}

// ---------------------------------------------------------------- block predicates

pub enum Pred {
    True,
    MatchingBlocks(Arc<HashSet<u16>>, Pos),
    /// `matching_fluids`: `None` is the empty fluid, `Some((kind, source))` a still or flowing fluid type.
    MatchingFluids(Vec<Option<(block_data::FluidKind, bool)>>, Pos),
    Solid(Pos),
    WouldSurvive(u16, Pos),
    HasSturdyFace(Pos, Dir),
    Replaceable(Pos),
    InsideWorldBounds(Pos),
    HeightRange((u8, i32), (u8, i32)),
    Not(Box<Pred>),
    AnyOf(Vec<Pred>),
    AllOf(Vec<Pred>),
    /// `VolumeMatchPredicate`: every position of the box (offsets `min`..=`max`) matches.
    VolumeMatch {
        min: Pos,
        max: Pos,
        inner: Box<Pred>,
    },
}

/// A `VerticalAnchor` as `(kind, offset)`: 0 absolute, 1 above bottom, 2 below top, 3 relative to the sea level.
fn parse_anchor(v: &Value) -> Option<(u8, i32)> {
    for (k, name) in [
        "absolute",
        "above_bottom",
        "below_top",
        "relative_to_sea_level",
    ]
    .iter()
    .enumerate()
    {
        if let Some(n) = v.get(name).and_then(Value::as_i64) {
            return Some((k as u8, n as i32));
        }
    }
    None
}

fn resolve_anchor(a: (u8, i32), r: &Region) -> i32 {
    match a.0 {
        0 => a.1,
        1 => r.min_y + a.1,
        2 => r.gen_height - 1 + r.min_y - a.1,
        _ => r.sea_level + a.1,
    }
}

fn offset_of(v: &Value) -> Pos {
    v.get("offset")
        .and_then(Value::as_array)
        .map(|a| {
            (
                a[0].as_i64().unwrap_or(0) as i32,
                a[1].as_i64().unwrap_or(0) as i32,
                a[2].as_i64().unwrap_or(0) as i32,
            )
        })
        .unwrap_or((0, 0, 0))
}

impl Pred {
    pub fn parse(v: &Value, tags: &Tags) -> Option<Pred> {
        let ty = v["type"].as_str()?;
        let ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
        let list = |k: &str| -> Option<Vec<Pred>> {
            v[k].as_array()?
                .iter()
                .map(|r| Pred::parse(r, tags))
                .collect()
        };
        Some(match ty {
            "true" => Pred::True,
            "matching_blocks" => Pred::MatchingBlocks(tags.holder_set(&v["blocks"])?, offset_of(v)),
            "matching_block_tag" => {
                Pred::MatchingBlocks(tags.tag(v["tag"].as_str()?), offset_of(v))
            }
            "matching_fluids" => {
                let names: Vec<&str> = match &v["fluids"] {
                    Value::String(s) => vec![s.as_str()],
                    Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                    _ => return None,
                };
                let mut kinds = Vec::new();
                for n in names {
                    match n.strip_prefix("minecraft:").unwrap_or(n) {
                        "empty" => kinds.push(None),
                        "water" => kinds.push(Some((block_data::FluidKind::Water, true))),
                        "flowing_water" => kinds.push(Some((block_data::FluidKind::Water, false))),
                        "lava" => kinds.push(Some((block_data::FluidKind::Lava, true))),
                        "flowing_lava" => kinds.push(Some((block_data::FluidKind::Lava, false))),
                        _ => return None,
                    }
                }
                Pred::MatchingFluids(kinds, offset_of(v))
            }
            "solid" => Pred::Solid(offset_of(v)),
            "would_survive" => Pred::WouldSurvive(block_state(&v["state"]), offset_of(v)),
            "has_sturdy_face" => {
                Pred::HasSturdyFace(offset_of(v), Dir::from_name(v["direction"].as_str()?)?)
            }
            "replaceable" => Pred::Replaceable(offset_of(v)),
            "inside_world_bounds" => Pred::InsideWorldBounds(offset_of(v)),
            "height_range" => Pred::HeightRange(
                parse_anchor(&v["min_inclusive"])?,
                parse_anchor(&v["max_inclusive"])?,
            ),
            "not" => Pred::Not(Box::new(Pred::parse(&v["predicate"], tags)?)),
            "any_of" => Pred::AnyOf(list("predicates")?),
            "all_of" => Pred::AllOf(list("predicates")?),
            "volume_match" => {
                let vec3 = |k: &str| -> Option<Pos> {
                    let a = v[k].as_array()?;
                    Some((
                        a.first()?.as_i64()? as i32,
                        a.get(1)?.as_i64()? as i32,
                        a.get(2)?.as_i64()? as i32,
                    ))
                };
                Pred::VolumeMatch {
                    min: vec3("min")?,
                    max: vec3("max")?,
                    inner: Box::new(Pred::parse(&v["match"], tags)?),
                }
            }
            _ => return None,
        })
    }

    pub fn test(&self, r: &Region, p: Pos) -> bool {
        match self {
            Pred::True => true,
            Pred::MatchingBlocks(set, o) => {
                block_of(r.get(p.0 + o.0, p.1 + o.1, p.2 + o.2)).is_some_and(|b| set.contains(&b))
            }
            Pred::MatchingFluids(kinds, o) => {
                let st = BlockState(r.get(p.0 + o.0, p.1 + o.1, p.2 + o.2) as u32);
                kinds.contains(&block_data::fluid(st).map(|f| (f.kind, f.is_source)))
            }
            Pred::Solid(o) => {
                block_data::is_solid(BlockState(r.get(p.0 + o.0, p.1 + o.1, p.2 + o.2) as u32))
            }
            Pred::WouldSurvive(s, o) => {
                survive::can_survive(r, *s, (p.0 + o.0, p.1 + o.1, p.2 + o.2))
            }
            Pred::HasSturdyFace(o, d) => {
                bu::face_sturdy(r.get(p.0 + o.0, p.1 + o.1, p.2 + o.2), *d)
            }
            Pred::Replaceable(o) => bu::replaceable(r.get(p.0 + o.0, p.1 + o.1, p.2 + o.2)),
            Pred::InsideWorldBounds(o) => r.in_world(p.1 + o.1),
            Pred::HeightRange(lo, hi) => {
                p.1 >= resolve_anchor(*lo, r) && p.1 <= resolve_anchor(*hi, r)
            }
            Pred::Not(x) => !x.test(r, p),
            Pred::AnyOf(l) => l.iter().any(|x| x.test(r, p)),
            Pred::AllOf(l) => l.iter().all(|x| x.test(r, p)),
            Pred::VolumeMatch { min, max, inner } => {
                for ox in min.0..=max.0 {
                    for oz in min.2..=max.2 {
                        for oy in min.1..=max.1 {
                            if !inner.test(r, (p.0 + ox, p.1 + oy, p.2 + oz)) {
                                return false;
                            }
                        }
                    }
                }
                true
            }
        }
    }
}

// ---------------------------------------------------------------- features

struct Target {
    rule: RuleTest,
    state: u16,
}

enum Feature {
    Ore {
        targets: Vec<Target>,
        size: i32,
        discard: f32,
    },
    ScatteredOre {
        targets: Vec<Target>,
        size: i32,
        discard: f32,
    },
    Disk {
        provider: StateProvider,
        target: Pred,
        radius: IntP,
        half_height: i32,
    },
    Spring {
        state: u16,
        requires_block_below: bool,
        rock_count: i32,
        hole_count: i32,
        valid: Arc<HashSet<u16>>,
    },
    /// `EndSpikeFeature` with the spikes of the world seed (the stock configuration).
    EndSpike,
    Veg(veg::VegFeature),
    Tree(Box<tree::Tree>),
    Misc(misc::MiscFeature),
    Extra(extra::Extra),
}

impl Feature {
    fn parse(v: &Value, tags: &Tags) -> Option<Feature> {
        let ty = v["type"].as_str()?;
        let ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
        match ty {
            "ore" | "scattered_ore" => {
                let targets = v["targets"]
                    .as_array()?
                    .iter()
                    .map(|t| {
                        Some(Target {
                            rule: RuleTest::parse(&t["target"], tags)?,
                            state: block_state(&t["state"]),
                        })
                    })
                    .collect::<Option<Vec<_>>>()?;
                let size = v["size"].as_i64()? as i32;
                let discard = v["discard_chance_on_air_exposure"].as_f64()? as f32;
                Some(if ty == "ore" {
                    Feature::Ore {
                        targets,
                        size,
                        discard,
                    }
                } else {
                    Feature::ScatteredOre {
                        targets,
                        size,
                        discard,
                    }
                })
            }
            "disk" => Some(Feature::Disk {
                provider: StateProvider::parse(&v["state_provider"], tags)?,
                target: Pred::parse(&v["target"], tags)?,
                radius: IntP::parse(&v["radius"]),
                half_height: v["half_height"].as_i64()? as i32,
            }),
            "spring_feature" => {
                let st = &v["state"];
                let id = st["id"].as_str()?;
                if id != "minecraft:water" && id != "minecraft:lava" {
                    return None;
                }
                // `FlowingFluid.getLegacyLevel`: a source fluid state is level 0 whatever its `falling`.
                let level = "0";
                let state = block_data::state_from_properties(id, &[("level", level)])?.0 as u16;
                Some(Feature::Spring {
                    state,
                    requires_block_below: v
                        .get("requires_block_below")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                    rock_count: v.get("rock_count").and_then(Value::as_i64).unwrap_or(4) as i32,
                    hole_count: v.get("hole_count").and_then(Value::as_i64).unwrap_or(1) as i32,
                    valid: tags.holder_set(&v["valid_blocks"])?,
                })
            }
            "end_spike" if v["spikes"].as_array().is_none_or(Vec::is_empty) => {
                Some(Feature::EndSpike)
            }
            _ => {
                if let Some(f) = veg::parse(ty, v, tags) {
                    return Some(Feature::Veg(f));
                }
                if ty == "tree" {
                    return tree::Tree::parse(v, tags).map(|t| Feature::Tree(Box::new(t)));
                }
                if let Some(m) = misc::parse(ty, v, tags) {
                    return Some(Feature::Misc(m));
                }
                extra::parse(ty, v, tags).map(Feature::Extra)
            }
        }
    }

    pub fn place(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        let dump = trace::dump_before(r, random, origin);
        let placed = self.place_inner(env, r, random, origin);
        trace::dump_after(r, dump, placed);
        placed
    }

    fn place_inner(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        match self {
            Feature::EndSpike => place_end_spikes(r, origin),
            Feature::Veg(f) => f.place(env, r, random, origin),
            Feature::Tree(t) => t.place(r, random, origin),
            Feature::Misc(m) => m.place(env, r, random, origin),
            Feature::Extra(x) => x.place(env, r, random, origin),
            Feature::Ore {
                targets,
                size,
                discard,
            } => place_ore(r, random, origin, targets, *size, *discard),
            Feature::ScatteredOre {
                targets,
                size,
                discard,
            } => place_scattered_ore(r, random, origin, targets, *size, *discard),
            Feature::Disk {
                provider,
                target,
                radius,
                half_height,
            } => place_disk(r, random, origin, provider, target, radius, *half_height),
            Feature::Spring {
                state,
                requires_block_below,
                rock_count,
                hole_count,
                valid,
            } => place_spring(
                r,
                origin,
                *state,
                *requires_block_below,
                *rock_count,
                *hole_count,
                valid,
            ),
        }
    }
}

fn adjacent_to_air(r: &Region, p: Pos) -> bool {
    [
        (1, 0, 0),
        (-1, 0, 0),
        (0, 1, 0),
        (0, -1, 0),
        (0, 0, 1),
        (0, 0, -1),
    ]
    .iter()
    .any(|d| r.is_air(p.0 + d.0, p.1 + d.1, p.2 + d.2))
}

fn can_place_ore(
    r: &Region,
    random: &mut DecoRandom,
    state: u16,
    p: Pos,
    t: &Target,
    discard: f32,
) -> bool {
    if !t.rule.test(state, p.1, random) {
        return false;
    }
    let skip_air_check = if discard <= 0.0 {
        true
    } else if discard >= 1.0 {
        false
    } else {
        random.next_float() >= discard
    };
    skip_air_check || !adjacent_to_air(r, p)
}

fn ceil_f(v: f32) -> i32 {
    v.ceil() as i32
}

fn place_ore(
    r: &mut Region,
    random: &mut DecoRandom,
    origin: Pos,
    targets: &[Target],
    size: i32,
    discard: f32,
) -> bool {
    let dir = random.next_float() * std::f32::consts::PI;
    let spread_xy = size as f32 / 8.0f32;
    let max_radius = ceil_f((size as f32 / 16.0f32 * 2.0f32 + 1.0f32) / 2.0f32);
    let sin = (dir as f64).sin();
    let cos = (dir as f64).cos();
    let x0 = origin.0 as f64 + sin * spread_xy as f64;
    let x1 = origin.0 as f64 - sin * spread_xy as f64;
    let z0 = origin.2 as f64 + cos * spread_xy as f64;
    let z1 = origin.2 as f64 - cos * spread_xy as f64;
    let y0 = (origin.1 + random.next_int_bound(3) - 2) as f64;
    let y1 = (origin.1 + random.next_int_bound(3) - 2) as f64;
    let x_start = origin.0 - ceil_f(spread_xy) - max_radius;
    let y_start = origin.1 - 2 - max_radius;
    let z_start = origin.2 - ceil_f(spread_xy) - max_radius;
    let size_xz = 2 * (ceil_f(spread_xy) + max_radius);
    let size_y = 2 * (2 + max_radius);
    for xp in x_start..=x_start + size_xz {
        for zp in z_start..=z_start + size_xz {
            if y_start <= r.ocean_floor_wg(xp, zp) {
                return do_place_ore(
                    r,
                    random,
                    targets,
                    size,
                    discard,
                    (x0, x1, z0, z1, y0, y1),
                    (x_start, y_start, z_start),
                    size_xz,
                    size_y,
                );
            }
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn do_place_ore(
    r: &mut Region,
    random: &mut DecoRandom,
    targets: &[Target],
    size: i32,
    discard: f32,
    (x0, x1, z0, z1, y0, y1): (f64, f64, f64, f64, f64, f64),
    (x_start, y_start, z_start): (i32, i32, i32),
    size_xz: i32,
    size_y: i32,
) -> bool {
    let mut placed = 0;
    let mut tested = vec![false; (size_xz * size_y * size_xz).max(0) as usize + 1024];
    let n = size as usize;
    let mut data = vec![0.0f64; n * 4];
    for i in 0..n {
        let step = i as f32 / size as f32;
        let a = step as f64;
        let xx = x0 + a * (x1 - x0);
        let yy = y0 + a * (y1 - y0);
        let zz = z0 + a * (z1 - z0);
        let ss = random.next_double() * size as f64 / 16.0;
        let rr = (((msin((std::f32::consts::PI * step) as f64) + 1.0f32) as f64 * ss) + 1.0) / 2.0;
        data[i * 4] = xx;
        data[i * 4 + 1] = yy;
        data[i * 4 + 2] = zz;
        data[i * 4 + 3] = rr;
    }
    for i1 in 0..n.saturating_sub(1) {
        if data[i1 * 4 + 3] <= 0.0 {
            continue;
        }
        for i2 in i1 + 1..n {
            if data[i2 * 4 + 3] <= 0.0 {
                continue;
            }
            let dx = data[i1 * 4] - data[i2 * 4];
            let dy = data[i1 * 4 + 1] - data[i2 * 4 + 1];
            let dz = data[i1 * 4 + 2] - data[i2 * 4 + 2];
            let dr = data[i1 * 4 + 3] - data[i2 * 4 + 3];
            if dr * dr > dx * dx + dy * dy + dz * dz {
                if dr > 0.0 {
                    data[i2 * 4 + 3] = -1.0;
                } else {
                    data[i1 * 4 + 3] = -1.0;
                }
            }
        }
    }
    for i in 0..n {
        let rad = data[i * 4 + 3];
        if rad < 0.0 {
            continue;
        }
        let (xx, yy, zz) = (data[i * 4], data[i * 4 + 1], data[i * 4 + 2]);
        let x_min = ((xx - rad).floor() as i32).max(x_start);
        let y_min = ((yy - rad).floor() as i32).max(y_start);
        let z_min = ((zz - rad).floor() as i32).max(z_start);
        let x_max = ((xx + rad).floor() as i32).max(x_min);
        let y_max = ((yy + rad).floor() as i32).max(y_min);
        let z_max = ((zz + rad).floor() as i32).max(z_min);
        for x in x_min..=x_max {
            let xd = (x as f64 + 0.5 - xx) / rad;
            if xd * xd >= 1.0 {
                continue;
            }
            for y in y_min..=y_max {
                let yd = (y as f64 + 0.5 - yy) / rad;
                if xd * xd + yd * yd >= 1.0 {
                    continue;
                }
                for z in z_min..=z_max {
                    let zd = (z as f64 + 0.5 - zz) / rad;
                    if xd * xd + yd * yd + zd * zd < 1.0 && r.in_world(y) {
                        let idx = (x - x_start
                            + (y - y_start) * size_xz
                            + (z - z_start) * size_xz * size_y)
                            as usize;
                        if idx < tested.len() && !tested[idx] {
                            tested[idx] = true;
                            // ensureCanWrite
                            let state = r.get(x, y, z);
                            if r.proto(x, z).is_none() {
                                continue;
                            }
                            for t in targets {
                                if can_place_ore(r, random, state, (x, y, z), t, discard) {
                                    r.set(x, y, z, t.state);
                                    placed += 1;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    placed > 0
}

fn place_scattered_ore(
    r: &mut Region,
    random: &mut DecoRandom,
    origin: Pos,
    targets: &[Target],
    size: i32,
    discard: f32,
) -> bool {
    let tries = random.next_int_bound(size + 1);
    for i in 0..tries {
        let d = i.min(7);
        let mut off = [0i32; 3];
        for o in off.iter_mut() {
            *o = ((random.next_float() - random.next_float()) * d as f32 + 0.5f32).floor() as i32;
        }
        let p = (origin.0 + off[0], origin.1 + off[1], origin.2 + off[2]);
        let state = r.get(p.0, p.1, p.2);
        for t in targets {
            if can_place_ore(r, random, state, p, t, discard) {
                r.set(p.0, p.1, p.2, t.state);
                break;
            }
        }
    }
    true
}

fn place_disk(
    r: &mut Region,
    random: &mut DecoRandom,
    origin: Pos,
    provider: &StateProvider,
    target: &Pred,
    radius: &IntP,
    half_height: i32,
) -> bool {
    let mut placed_any = false;
    let top = origin.1 + half_height;
    let bottom = origin.1 - half_height - 1;
    let rad = radius.sample(random);
    for z in origin.2 - rad..=origin.2 + rad {
        for x in origin.0 - rad..=origin.0 + rad {
            let (xd, zd) = (x - origin.0, z - origin.2);
            if xd * xd + zd * zd > rad * rad {
                continue;
            }
            let mut placed_above = false;
            let mut y = top;
            while y > bottom {
                if target.test(r, (x, y, z)) {
                    if let Some(state) = provider.optional(r, random, (x, y, z)) {
                        r.set(x, y, z, state);
                        placed_any = true;
                        placed_above = true;
                    }
                } else {
                    placed_above = false;
                }
                y -= 1;
            }
            let _ = placed_above;
        }
    }
    placed_any
}

fn place_spring(
    r: &mut Region,
    origin: Pos,
    state: u16,
    requires_block_below: bool,
    rock_count: i32,
    hole_count: i32,
    valid: &HashSet<u16>,
) -> bool {
    let is_valid =
        |r: &Region, x, y, z| block_of(r.get(x, y, z)).is_some_and(|b| valid.contains(&b));
    let (x, y, z) = origin;
    if !is_valid(r, x, y + 1, z) {
        return false;
    }
    if requires_block_below && !is_valid(r, x, y - 1, z) {
        return false;
    }
    let cur = r.get(x, y, z);
    if !BlockState(cur as u32).is_air() && !block_of(cur).is_some_and(|b| valid.contains(&b)) {
        return false;
    }
    let sides = [(-1, 0, 0), (1, 0, 0), (0, 0, -1), (0, 0, 1), (0, -1, 0)];
    let rocks = sides
        .iter()
        .filter(|d| is_valid(r, x + d.0, y + d.1, z + d.2))
        .count() as i32;
    let holes = sides
        .iter()
        .filter(|d| r.is_air(x + d.0, y + d.1, z + d.2))
        .count() as i32;
    if rocks == rock_count && holes == hole_count {
        r.set(x, y, z, state);
        return true;
    }
    false
}

/// `EndSpikeFeature.place`: every pillar whose centre lies in the chunk of `origin`.
fn place_end_spikes(r: &mut Region, origin: Pos) -> bool {
    let obsidian = block_data::default_state("minecraft:obsidian").map_or(0, |s| s.0 as u16);
    let bedrock = block_data::default_state("minecraft:bedrock").map_or(0, |s| s.0 as u16);
    let fire = block_data::default_state("minecraft:fire").map_or(0, |s| s.0 as u16);
    for spike in composter_world::end::end_spikes(r.seed) {
        if !spike.center_in_chunk(origin.0 >> 4, origin.2 >> 4) {
            continue;
        }
        let (cx, cz, radius, height) = (spike.center_x, spike.center_z, spike.radius, spike.height);
        for x in cx - radius..=cx + radius {
            for z in cz - radius..=cz + radius {
                for y in r.min_y..=height + 10 {
                    let (dx, dz) = (x - cx, z - cz);
                    if dx * dx + dz * dz <= radius * radius + 1 && y < height {
                        r.set(x, y, z, obsidian);
                    } else if y > 65 {
                        r.set(x, y, z, 0);
                    }
                }
            }
        }
        if spike.guarded {
            for dx in -2i32..=2 {
                for dz in -2i32..=2 {
                    for dy in 0..=3 {
                        let is_x_side = dx.abs() == 2;
                        let is_z_side = dz.abs() == 2;
                        let top = dy == 3;
                        if is_x_side || is_z_side || top {
                            let x_edge = dx == -2 || dx == 2 || top;
                            let z_edge = dz == -2 || dz == 2 || top;
                            let flag = |v: bool| if v { "true" } else { "false" };
                            let state = block_data::state_from_properties(
                                "minecraft:iron_bars",
                                &[
                                    ("north", flag(x_edge && dz != -2)),
                                    ("south", flag(x_edge && dz != 2)),
                                    ("west", flag(z_edge && dx != -2)),
                                    ("east", flag(z_edge && dx != 2)),
                                    ("waterlogged", "false"),
                                ],
                            )
                            .map_or(0, |s| s.0 as u16);
                            r.set(cx + dx, height + dy, cz + dz, state);
                        }
                    }
                }
            }
        }
        // The crystal's bedrock base and the fire in its cell (the entity is the fight's).
        r.set(cx, height, cz, bedrock);
        r.set(cx, height + 1, cz, fire);
    }
    true
}

// ---------------------------------------------------------------- placement

pub enum Modifier {
    Count(IntP),
    InSquare,
    HeightRange(HeightP),
    Biome,
    Rarity(i32),
    Heightmap(Hm),
    Offset(IntP, IntP, IntP),
    Filter(Pred),
    SurfaceWaterDepth(i32),
    RandomChance(f32),
    NoiseThresholdCount {
        level: f64,
        below: i32,
        above: i32,
    },
    NoiseBasedCount {
        ratio: i32,
        factor: f64,
        offset: f64,
    },
    CountOnEveryLayer(IntP),
    EnvironmentScan {
        dir: Dir,
        target: Pred,
        allowed: Pred,
        max_steps: i32,
    },
    SurfaceRelative {
        hm: Hm,
        min: i32,
        max: i32,
    },
    RandomlySelected(Vec<Modifier>),
    /// `FixedPlacement`: the listed positions that lie in the chunk being decorated.
    Fixed(Vec<Pos>),
    /// `CuboidPlacement`.
    Cuboid {
        xz: IntP,
        y: IntP,
        edges: bool,
        interior: bool,
    },
}

fn biome_info_noise() -> &'static super::simplex::SimplexNoise {
    static N: std::sync::OnceLock<super::simplex::SimplexNoise> = std::sync::OnceLock::new();
    N.get_or_init(|| {
        let mut r = super::random::LegacyRandom::new(2345);
        super::simplex::SimplexNoise::new(&mut r, true)
    })
}

impl Modifier {
    fn parse(v: &Value, tags: &Tags) -> Option<Modifier> {
        let ty = v["type"].as_str()?;
        let ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
        Some(match ty {
            "count" => Modifier::Count(IntP::parse(&v["count"])),
            "in_square" => Modifier::InSquare,
            "height_range" => Modifier::HeightRange(HeightP::parse(&v["height"])),
            "biome" => Modifier::Biome,
            "rarity_filter" => Modifier::Rarity(v["chance"].as_i64()? as i32),
            "heightmap" => Modifier::Heightmap(parse_hm(v["heightmap"].as_str()?)?),
            "random_offset" | "offset" => Modifier::Offset(
                IntP::parse(v.get("xz_spread").unwrap_or(&v["x"])),
                IntP::parse(v.get("y_spread").unwrap_or(&v["y"])),
                IntP::parse(v.get("xz_spread").unwrap_or(&v["z"])),
            ),
            "block_predicate_filter" => Modifier::Filter(Pred::parse(&v["predicate"], tags)?),
            "surface_water_depth_filter" => {
                Modifier::SurfaceWaterDepth(v["max_water_depth"].as_i64()? as i32)
            }
            "random_chance" => Modifier::RandomChance(v["chance"].as_f64()? as f32),
            "noise_threshold_count" => Modifier::NoiseThresholdCount {
                level: v["noise_level"].as_f64()?,
                below: v["below_noise"].as_i64()? as i32,
                above: v["above_noise"].as_i64()? as i32,
            },
            "noise_based_count" => Modifier::NoiseBasedCount {
                ratio: v["noise_to_count_ratio"].as_i64()? as i32,
                factor: v["noise_factor"].as_f64()?,
                offset: v.get("noise_offset").and_then(Value::as_f64).unwrap_or(0.0),
            },
            "count_on_every_layer" => Modifier::CountOnEveryLayer(IntP::parse(&v["count"])),
            "environment_scan" => Modifier::EnvironmentScan {
                dir: Dir::from_name(v["direction_of_search"].as_str()?)?,
                target: Pred::parse(&v["target_condition"], tags)?,
                allowed: match v.get("allowed_search_condition") {
                    Some(a) => Pred::parse(a, tags)?,
                    None => Pred::True,
                },
                max_steps: v["max_steps"].as_i64()? as i32,
            },
            "surface_relative_threshold_filter" => Modifier::SurfaceRelative {
                hm: parse_hm(v["heightmap"].as_str()?)?,
                min: v
                    .get("min_inclusive")
                    .and_then(Value::as_i64)
                    .map(|x| x as i32)
                    .unwrap_or(i32::MIN),
                max: v
                    .get("max_inclusive")
                    .and_then(Value::as_i64)
                    .map(|x| x as i32)
                    .unwrap_or(i32::MAX),
            },
            "fixed_placement" => Modifier::Fixed(
                v["positions"]
                    .as_array()?
                    .iter()
                    .map(|p| {
                        let a = p.as_array()?;
                        Some((
                            a.first()?.as_i64()? as i32,
                            a.get(1)?.as_i64()? as i32,
                            a.get(2)?.as_i64()? as i32,
                        ))
                    })
                    .collect::<Option<Vec<_>>>()?,
            ),
            "cuboid" => Modifier::Cuboid {
                xz: IntP::parse(&v["xz_size"]),
                y: IntP::parse(&v["y_size"]),
                edges: v
                    .get("include_edges")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                interior: v
                    .get("include_interior")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
            },
            "randomly_selected" => Modifier::RandomlySelected(
                v["placements"]
                    .as_array()?
                    .iter()
                    .map(|m| Modifier::parse(m, tags))
                    .collect::<Option<Vec<_>>>()?,
            ),
            _ => return None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn modify(
        &self,
        env: &Env,
        top: Option<(&str, usize)>,
        random: &mut DecoRandom,
        pos: Pos,
        region: &Region,
        out: &mut Vec<Pos>,
    ) {
        match self {
            Modifier::Count(c) => {
                for _ in 0..c.sample(random) {
                    out.push(pos);
                }
            }
            Modifier::Fixed(positions) => {
                out.extend(
                    positions
                        .iter()
                        .copied()
                        .filter(|p| p.0 >> 4 == pos.0 >> 4 && p.2 >> 4 == pos.2 >> 4),
                );
            }
            Modifier::InSquare => {
                let x = random.next_int_bound(16) + pos.0;
                let z = random.next_int_bound(16) + pos.2;
                out.push((x, pos.1, z));
            }
            Modifier::HeightRange(h) => {
                out.push((pos.0, h.sample(random, env.min_y, env.height), pos.2))
            }
            Modifier::Biome => {
                let Some((id, step)) = top else {
                    out.push(pos);
                    return;
                };
                let b = region.biomes.biome_at(pos.0, pos.1, pos.2);
                if env
                    .biome_has
                    .get(&b)
                    .is_some_and(|l| l.get(step).is_some_and(|s| s.contains(id)))
                {
                    out.push(pos);
                }
            }
            Modifier::Rarity(chance) => {
                // Diagnostics: `COMPOSTER_RARITY_ALWAYS=<placed feature id>` lets every rarity roll of that
                // feature pass, to find and replay rare features (desert wells) with COMPOSTER_DUMP_FEATURE.
                static ALWAYS: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
                let always = top.is_some_and(|t| {
                    ALWAYS.get_or_init(|| std::env::var("COMPOSTER_RARITY_ALWAYS").ok()).as_deref() == Some(t.0)
                });
                if random.next_float() < 1.0f32 / *chance as f32 || always {
                    out.push(pos);
                }
            }
            Modifier::Heightmap(kind) => {
                let h = region.height(*kind, pos.0, pos.2);
                if h > env.min_y {
                    out.push((pos.0, h, pos.2));
                }
            }
            Modifier::Offset(x, y, z) => {
                let (dx, dy, dz) = (x.sample(random), y.sample(random), z.sample(random));
                out.push((pos.0 + dx, pos.1 + dy, pos.2 + dz));
            }
            Modifier::Filter(p) => {
                if p.test(region, pos) {
                    out.push(pos);
                }
            }
            Modifier::SurfaceWaterDepth(max) => {
                let floor = region.height(Hm::OceanFloor, pos.0, pos.2);
                let surface = region.height(Hm::WorldSurface, pos.0, pos.2);
                if surface - floor <= *max {
                    out.push(pos);
                }
            }
            Modifier::RandomChance(c) => {
                if random.next_float() < *c {
                    out.push(pos);
                }
            }
            Modifier::NoiseThresholdCount {
                level,
                below,
                above,
            } => {
                let n = biome_info_noise().get2(pos.0 as f64 / 200.0, pos.2 as f64 / 200.0) as f64;
                let count = if n < *level { *below } else { *above };
                for _ in 0..count {
                    out.push(pos);
                }
            }
            Modifier::NoiseBasedCount {
                ratio,
                factor,
                offset,
            } => {
                let n =
                    biome_info_noise().get2(pos.0 as f64 / *factor, pos.2 as f64 / *factor) as f64;
                let count = ((n + *offset) * *ratio as f64).ceil() as i32;
                for _ in 0..count {
                    out.push(pos);
                }
            }
            Modifier::CountOnEveryLayer(count) => {
                let mut layer = 0;
                loop {
                    let mut found_any = false;
                    let mut i = 0;
                    while i < count.sample(random) {
                        let x = random.next_int_bound(16) + pos.0;
                        let z = random.next_int_bound(16) + pos.2;
                        let start_y = region.height(Hm::MotionBlocking, x, z);
                        let y = find_on_ground(region, x, start_y, z, layer);
                        if y != i32::MAX {
                            out.push((x, y, z));
                            found_any = true;
                        }
                        i += 1;
                    }
                    layer += 1;
                    if !found_any {
                        break;
                    }
                }
            }
            Modifier::EnvironmentScan {
                dir,
                target,
                allowed,
                max_steps,
            } => {
                let mut p = pos;
                if allowed.test(region, p) {
                    for _ in 0..*max_steps {
                        if target.test(region, p) {
                            out.push(p);
                            return;
                        }
                        p = bu::offset(p, *dir);
                        if !region.in_world(p.1) {
                            return;
                        }
                        if !allowed.test(region, p) {
                            break;
                        }
                    }
                    if target.test(region, p) {
                        out.push(p);
                    }
                }
            }
            Modifier::SurfaceRelative { hm, min, max } => {
                let surface = region.height(*hm, pos.0, pos.2) as i64;
                let (lo, hi) = (surface + *min as i64, surface + *max as i64);
                if lo <= pos.1 as i64 && pos.1 as i64 <= hi {
                    out.push(pos);
                }
            }
            Modifier::RandomlySelected(list) => {
                let i = random.next_int_bound(list.len() as i32) as usize;
                list[i].modify(env, top, random, pos, region, out);
            }
            Modifier::Cuboid {
                xz,
                y,
                edges,
                interior,
            } => {
                let height = y.sample(random);
                let width = xz.sample(random);
                let length = xz.sample(random);
                for x in 0..=width {
                    for dy in 0..=height {
                        for z in 0..=length {
                            if (*edges || x != 0 && x != width || dy != 0 && dy != height)
                                && (*edges || z != 0 && z != length || dy != 0 && dy != height)
                                && (*edges || x != 0 && x != width || z != 0 && z != length)
                                && (*interior
                                    || x == 0
                                    || x == width
                                    || dy == 0
                                    || dy == height
                                    || z == 0
                                    || z == length)
                            {
                                out.push((pos.0 + x, pos.1 + dy, pos.2 + z));
                            }
                        }
                    }
                }
            }
        }
    }
}

fn find_on_ground(r: &Region, x: i32, y_start: i32, z: i32, layer_to_place_on: i32) -> i32 {
    let empty =
        |s: u16| bu::is_air(s) || bu::is(s, "minecraft:water") || bu::is(s, "minecraft:lava");
    let mut current_layer = 0;
    let mut current = r.get(x, y_start, z);
    let mut y = y_start;
    while y > r.min_y {
        let below = r.get(x, y - 1, z);
        if !empty(below) && empty(current) && !bu::is(below, "minecraft:bedrock") {
            if current_layer == layer_to_place_on {
                return y;
            }
            current_layer += 1;
        }
        current = below;
        y -= 1;
    }
    i32::MAX
}

/// What placed features need to know about the dimension.
pub struct Env<'a> {
    pub min_y: i32,
    pub height: i32,
    pub biome_has: &'a HashMap<u16, Vec<HashSet<String>>>,
    pub seed: i64,
}

pub struct Placed {
    feature: Feature,
    pub placement: Vec<Modifier>,
}

impl Placed {
    /// `FeaturePlacer.place`: `top` is set for the biome check of top level features.
    pub fn place(
        &self,
        env: &Env,
        top: Option<(&str, usize)>,
        region: &mut Region,
        random: &mut DecoRandom,
        origin: Pos,
    ) -> bool {
        let dump = top.and_then(|(id, _)| trace::dump_placed(region, random, id, origin));
        let placed = self.place_inner(env, top, region, random, origin);
        trace::dump_after(region, dump, placed);
        if let (true, Some((id, _))) = (placed, top) {
            // `COMPOSTER_REPORT_PLACED=<placed feature id>`: the chunks where the feature was placed. A
            // chunk decorated again as a neighbour prints the same line again (`sort -u`); the
            // global decoration level is not checked because parallel generators race on it.
            static WANT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
            if WANT.get_or_init(|| std::env::var("COMPOSTER_REPORT_PLACED").ok()).as_deref() == Some(id) {
                eprintln!("PLACED {id} chunk {},{} origin {},{},{}", region.cx, region.cz, origin.0, origin.1, origin.2);
            }
        }
        placed
    }

    fn place_inner(
        &self,
        env: &Env,
        top: Option<(&str, usize)>,
        region: &mut Region,
        random: &mut DecoRandom,
        origin: Pos,
    ) -> bool {
        if self.placement.is_empty() {
            return self.feature.place(env, region, random, origin);
        }
        let mut placed_any = false;
        let mut stack: Vec<(Pos, usize)> = vec![(origin, 0)];
        while let Some((pos, mi)) = stack.pop() {
            let mut out: Vec<Pos> = Vec::new();
            self.placement[mi].modify(env, top, random, pos, region, &mut out);
            let next = mi + 1;
            if next < self.placement.len() {
                for pos in out.into_iter().rev() {
                    stack.push((pos, next));
                }
            } else {
                for pos in out {
                    placed_any |= self.feature.place(env, region, random, pos);
                }
            }
        }
        placed_any
    }
}

/// A placed feature given as an id or inline (`PlacedFeature` holder).
fn parse_placed_ref(v: &Value, tags: &Tags) -> Option<Placed> {
    let data = WorldgenData::embedded();
    match v {
        Value::String(id) => parse_placed(data, tags, id),
        Value::Object(_) => {
            let feature_json = match &v["feature"] {
                Value::String(s) => data.get("feature", s)?.clone(),
                o => o.clone(),
            };
            let feature = Feature::parse(&feature_json, tags)?;
            let placement = v["placement"]
                .as_array()?
                .iter()
                .map(|m| Modifier::parse(m, tags))
                .collect::<Option<Vec<_>>>()?;
            Some(Placed { feature, placement })
        }
        _ => None,
    }
}

// ---------------------------------------------------------------- the feature set

/// Per-dimension decoration data: the global per-step feature order and the biome feature lists.
pub struct FeatureSet {
    /// Ordered placed-feature ids per step.
    steps: Vec<Vec<String>>,
    index: Vec<HashMap<String, usize>>,
    /// Per biome id: the set of placed feature ids per step.
    biome_has: HashMap<u16, Vec<HashSet<String>>>,
    biome_lists: HashMap<u16, Vec<Vec<String>>>,
    placed: HashMap<String, Option<Placed>>,
    /// Placed features used outside the biome lists (jigsaw feature pool elements).
    extra: std::sync::Mutex<HashMap<String, Option<Arc<Placed>>>>,
    min_y: i32,
    height: i32,
}

impl FeatureSet {
    /// `biomes` is the biome source's `possibleBiomes()` in order, as `(id, name)`.
    pub fn new(
        data: &'static WorldgenData,
        biomes: &[(u16, String)],
        min_y: i32,
        height: i32,
    ) -> Self {
        let tags = Tags::new(data);
        let mut biome_lists: HashMap<u16, Vec<Vec<String>>> = HashMap::new();
        for (id, name) in biomes {
            let steps: Vec<Vec<String>> = data
                .get("biome", name)
                .and_then(|b| b.get("features"))
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|s| {
                            s.as_array()
                                .map(|l| {
                                    l.iter()
                                        .filter_map(|x| x.as_str().map(str::to_string))
                                        .collect()
                                })
                                .unwrap_or_default()
                        })
                        .collect()
                })
                .unwrap_or_default();
            biome_lists.insert(*id, steps);
        }
        // FeatureSorter.buildFeaturesPerStep
        let mut feature_index: HashMap<String, usize> = HashMap::new();
        let mut names: Vec<String> = Vec::new();
        type Node = (usize, usize);
        let mut edges: BTreeMap<Node, BTreeSet<Node>> = BTreeMap::new();
        let mut max_step = 0;
        for (id, _) in biomes {
            let steps = &biome_lists[id];
            max_step = max_step.max(steps.len());
            let mut list: Vec<Node> = Vec::new();
            for (i, step) in steps.iter().enumerate() {
                for f in step {
                    let idx = *feature_index.entry(f.clone()).or_insert_with(|| {
                        names.push(f.clone());
                        names.len() - 1
                    });
                    list.push((i, idx));
                }
            }
            for i in 0..list.len() {
                let e = edges.entry(list[i]).or_default();
                if i + 1 < list.len() {
                    e.insert(list[i + 1]);
                }
            }
        }
        let mut discovered: BTreeSet<Node> = BTreeSet::new();
        let mut visiting: BTreeSet<Node> = BTreeSet::new();
        let mut sorted: Vec<Node> = Vec::new();
        fn dfs(
            edges: &BTreeMap<(usize, usize), BTreeSet<(usize, usize)>>,
            discovered: &mut BTreeSet<(usize, usize)>,
            visiting: &mut BTreeSet<(usize, usize)>,
            out: &mut Vec<(usize, usize)>,
            cur: (usize, usize),
        ) -> bool {
            if discovered.contains(&cur) {
                return false;
            }
            if visiting.contains(&cur) {
                return true;
            }
            visiting.insert(cur);
            if let Some(next) = edges.get(&cur) {
                for n in next {
                    if dfs(edges, discovered, visiting, out, *n) {
                        return true;
                    }
                }
            }
            visiting.remove(&cur);
            discovered.insert(cur);
            out.push(cur);
            false
        }
        let keys: Vec<Node> = edges.keys().copied().collect();
        for k in keys {
            if !discovered.contains(&k) {
                let cycle = dfs(&edges, &mut discovered, &mut visiting, &mut sorted, k);
                assert!(!cycle, "feature order cycle");
            }
        }
        sorted.reverse();
        let mut steps = Vec::new();
        let mut index = Vec::new();
        for step in 0..max_step {
            let list: Vec<String> = sorted
                .iter()
                .filter(|n| n.0 == step)
                .map(|n| names[n.1].clone())
                .collect();
            index.push(
                list.iter()
                    .enumerate()
                    .map(|(i, n)| (n.clone(), i))
                    .collect(),
            );
            steps.push(list);
        }
        let mut biome_has = HashMap::new();
        for (id, steps) in &biome_lists {
            biome_has.insert(
                *id,
                steps.iter().map(|s| s.iter().cloned().collect()).collect(),
            );
        }
        // Parse the placed features.
        let mut placed = HashMap::new();
        for step in &steps {
            for id in step {
                placed
                    .entry(id.clone())
                    .or_insert_with(|| parse_placed(data, &tags, id));
            }
        }
        Self {
            steps,
            index,
            biome_has,
            biome_lists,
            placed,
            extra: std::sync::Mutex::new(HashMap::new()),
            min_y,
            height,
        }
    }

    /// `PlacedFeature.place(level, generator, random, origin)` for a placed feature id (no biome check).
    pub fn place_by_id(
        &self,
        id: &str,
        region: &mut Region,
        random: &mut DecoRandom,
        origin: Pos,
    ) -> bool {
        let key = id.strip_prefix("minecraft:").unwrap_or(id).to_string();
        let found = {
            let mut extra = self.extra.lock().unwrap();
            extra
                .entry(key.clone())
                .or_insert_with(|| {
                    let data = WorldgenData::embedded();
                    parse_placed(data, &Tags::new(data), &key).map(Arc::new)
                })
                .clone()
        };
        let Some(p) = found else { return false };
        let env = Env {
            min_y: self.min_y,
            height: self.height,
            biome_has: &self.biome_has,
            seed: region.seed,
        };
        p.place(&env, None, region, random, origin)
    }

    /// `ConfiguredFeature.place` for a configured feature id at exactly `origin` (`/place feature`):
    /// `None` when the id is unknown or not supported.
    pub fn place_configured(
        &self,
        id: &str,
        region: &mut Region,
        random: &mut DecoRandom,
        origin: Pos,
    ) -> Option<bool> {
        let data = WorldgenData::embedded();
        let key = id.strip_prefix("minecraft:").unwrap_or(id);
        let json = data.get("feature", key)?;
        let feature = Feature::parse(json, &Tags::new(data))?;
        let env = Env {
            min_y: self.min_y,
            height: self.height,
            biome_has: &self.biome_has,
            seed: region.seed,
        };
        Some(feature.place(&env, region, random, origin))
    }

    /// `applyBiomeDecoration` for the chunk of `region`; returns the writes made.
    pub fn decorate(
        &self,
        region: &mut Region,
        seed: i64,
        possible_biomes: &BTreeSet<u16>,
        structures: &mut dyn FnMut(usize, i64, &mut Region),
    ) {
        let origin = (region.cx * 16, region.min_y, region.cz * 16);
        region.seed = seed;
        let mut random = DecoRandom::new();
        let decoration_seed = random.set_decoration_seed(seed, origin.0, origin.2);
        let env = Env {
            min_y: self.min_y,
            height: self.height,
            biome_has: &self.biome_has,
            seed,
        };
        for step in 0..self.steps.len().max(11) {
            structures(step, decoration_seed, region);
            if step >= self.steps.len() {
                continue;
            }
            let mut possible: BTreeSet<usize> = BTreeSet::new();
            for b in possible_biomes {
                if let Some(lists) = self.biome_lists.get(b)
                    && step < lists.len()
                {
                    for f in &lists[step] {
                        possible.insert(self.index[step][f]);
                    }
                }
            }
            for idx in possible {
                let id = &self.steps[step][idx];
                random.set_feature_seed(decoration_seed, idx as i32, step as i32);
                if let Some(Some(p)) = self.placed.get(id) {
                    p.place(&env, Some((id.as_str(), step)), region, &mut random, origin);
                }
            }
        }
    }

    /// The generation order per step (`FeatureSorter` result), for diagnostics.
    pub fn steps(&self) -> &[Vec<String>] {
        &self.steps
    }

    /// The placed features that cannot be parsed yet, as `(id, configured feature type)`.
    pub fn unparsed(&self) -> Vec<(String, String)> {
        let data = WorldgenData::embedded();
        let mut out: Vec<(String, String)> = self
            .placed
            .iter()
            .filter(|(_, p)| p.is_none())
            .map(|(id, _)| {
                let v = data.get("placed_feature", id);
                let ty = v
                    .map(|v| match &v["feature"] {
                        Value::String(s) => data
                            .get("feature", s)
                            .and_then(|f| f["type"].as_str())
                            .unwrap_or("?")
                            .to_string(),
                        o => o["type"].as_str().unwrap_or("?").to_string(),
                    })
                    .unwrap_or_default();
                (id.clone(), ty)
            })
            .collect();
        out.sort();
        out
    }

    /// Number of placed features that can actually be placed / the total, for reporting.
    pub fn coverage(&self) -> (usize, usize) {
        let total = self.placed.len();
        let ok = self.placed.values().filter(|p| p.is_some()).count();
        (ok, total)
    }
}

fn parse_placed(data: &'static WorldgenData, tags: &Tags, id: &str) -> Option<Placed> {
    let v = data.get("placed_feature", id)?;
    let feature_json = match &v["feature"] {
        Value::String(s) => data.get("feature", s)?.clone(),
        o => o.clone(),
    };
    let feature = Feature::parse(&feature_json, tags)?;
    let placement = v["placement"]
        .as_array()?
        .iter()
        .map(|m| Modifier::parse(m, tags))
        .collect::<Option<Vec<_>>>()?;
    Some(Placed { feature, placement })
}

#[cfg(test)]
mod window_tests {
    use super::{BiomeLookup, FeatureWindow, Hm, ProtoChunk, Region, bu::st};

    struct Fixed;

    impl BiomeLookup for Fixed {
        fn biome_at(&self, _: i32, _: i32, _: i32) -> u16 { 0 }
        fn id_of(&self, _: &str) -> Option<u16> { None }
        fn noise_biome(&self, _: i32, _: i32, _: i32) -> u16 { 0 }
    }

    #[test]
    fn overlapping_passes_share_sections_but_not_cached_terrain() {
        let mut window = FeatureWindow::new(-3, -3, 6, 7, 256);
        let terrain = ProtoChunk::new(0, 0, 0, 256, 0);
        let mut first = Region::new(vec![&terrain; 9], -1, -1, &Fixed);
        window.swap_region(&mut first);
        assert!(first.set(-1, 15, 0, st("basalt")));
        assert!(first.set(-1, 16, 0, st("blackstone")));
        window.swap_region(&mut first);
        let mut second = Region::new(vec![&terrain; 9], 0, 1, &Fixed);
        window.swap_region(&mut second);
        assert_eq!(second.get(-1, 15, 0), st("basalt"));
        assert_eq!(second.get(-1, 16, 0), st("blackstone"));
        assert_eq!(second.height(Hm::WorldSurface, -1, 0), 17);
        assert_eq!(second.height(Hm::WorldSurfaceWg, -1, 0), 0);
        assert_eq!(second.get(15, 16, 0), 0);
        assert!(second.writes.is_empty());
        assert!(second.set(-1, 16, 0, 0));
        assert_eq!(second.writes[0].1, st("blackstone"));
        window.swap_region(&mut second);
        window.swap_region(&mut first);
        assert_eq!(first.height(Hm::WorldSurface, -1, 0), 16);
        assert_eq!(terrain.get(15, 15, 0), 0);
    }
}

#[cfg(test)]
mod heightmap_tests {
    use super::heightmap_blocks_motion;

    fn s(name: &str) -> u16 {
        composter_data::blocks::default_state(name).unwrap().0 as u16
    }

    /// 26.3 heightmaps test the `blocks_motion_in_heightmap` tags, not the collision shape.
    #[test]
    fn heightmap_motion_follows_the_block_tags() {
        assert!(heightmap_blocks_motion(s("minecraft:stone"), true));
        assert!(heightmap_blocks_motion(s("minecraft:sand"), false));
        // `forceSolidOff`: chorus plants never block motion in heightmaps.
        assert!(!heightmap_blocks_motion(s("minecraft:chorus_plant"), true));
        assert!(!heightmap_blocks_motion(s("minecraft:cobweb"), true));
        // No collision, yet in the tag.
        assert!(heightmap_blocks_motion(s("minecraft:oak_pressure_plate"), true));
        assert!(heightmap_blocks_motion(s("minecraft:oak_leaves"), true));
        assert!(!heightmap_blocks_motion(s("minecraft:oak_leaves"), false));
        assert!(!heightmap_blocks_motion(s("minecraft:air"), true));
    }
}

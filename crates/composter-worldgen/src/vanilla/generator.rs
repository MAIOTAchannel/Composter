//! `VanillaGenerator`: the vanilla chunk pipeline (biomes, noise terrain, surface, carvers)
//! behind the `ChunkGenerator` trait.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use composter_data::blocks as block_data;
use composter_world::{
    BlockState, Chunk, ChunkGenerator, ChunkPos, PalettedStorage, Section, SpawnColumn,
};

use super::biome::{biome_id, biome_name, biome_names, BiomeContext, BiomeId, BiomeManager, BiomeSource};
use super::carver::{generate_carvers, CarverSet};
use super::chunk::{fill_chunk, ProtoChunk};
use super::density::{Compiler, RandomState};
use super::data::WorldgenData;
use super::feature::{FeatureSet, FeatureWindow, Region};
use super::structure::start::StructureStart;
use super::structure::template;
use super::structure::StructureManager;
use super::settings::Compiled;
use super::surface::BiomeLookup;

type Grid = Arc<Vec<BiomeId>>;

/// The result of decorating one chunk: block writes and the block entities of structures.
pub struct DecoOut {
    pub(crate) biome_edits: std::collections::BTreeMap<usize, BiomeId>,
    pub writes: Vec<((i32, i32, i32), u16, u16)>,
    pub block_entities: std::collections::BTreeMap<(i32, i32, i32), composter_nbt::Compound>,
    /// Entities structures spawned while decorating (vanilla entity NBT).
    pub entities: Vec<composter_nbt::Compound>,
    /// Pieces whose spawner this decoration placed (`hasPlacedSpider`).
    pub placed_spiders: Vec<super::structure::legacy::PieceKey>,
    /// Placement-time changes to the template origins, kept separate from cached starts.
    pub template_heights: Vec<(super::structure::legacy::PieceKey, i32)>,
    pub(crate) scattered_pieces: Box<[(super::structure::legacy::PieceKey, super::structure::start::Piece)]>,
    /// Direct water/lava contacts marked by the noise aquifer in this chunk.
    aquifer_contacts: Box<[(i32, i32, i32)]>,
    /// Positions of the chunk marked for post processing by structure pieces.
    pub shape_marks: Vec<(i32, i32, i32)>,
    /// Mushroom positions marked for post-processing by ordinary feature writes.
    pub mushroom_checks: Vec<(i32, i32, i32)>,
    /// Leaves with a scheduled block tick (`LeavesBlock.updateShape`).
    pub leaf_ticks: Vec<(i32, i32, i32)>,
    /// Falling blocks with a scheduled block tick (`FallingBlock.updateShape`).
    pub fall_ticks: Vec<(i32, i32, i32)>,
}

/// The vanilla world generator of one dimension and seed.
pub struct VanillaGenerator {
    dimension: String,
    pub(crate) compiled: Compiled,
    pub(crate) source: BiomeSource,
    manager: BiomeManager,
    carvers: CarverSet,
    pub(crate) features: FeatureSet,
    terrain: Mutex<HashMap<(i32, i32), Arc<ProtoChunk>>>,
    decor: Mutex<HashMap<(i32, i32, usize), Arc<DecoOut>>>,
    grids: Mutex<HashMap<(i32, i32), Grid>>,
    points: Mutex<HashMap<(i32, i32, i32), BiomeId>>,
    pub(crate) structures: Option<StructureManager>,
    pub(crate) structure_gate: std::sync::OnceLock<super::structure::world::StructureGate>,
    pub(crate) set_starts: Mutex<HashMap<(usize, i32, i32), Option<Arc<StructureStart>>>>,
    columns: Mutex<HashMap<(i32, i32), Arc<Vec<u16>>>>,
}

impl VanillaGenerator {
    /// `dimension` is `overworld`, `the_nether` or `the_end` (with or without `minecraft:`).
    pub fn new(dimension: &str, seed: i64) -> Self {
        let dim = dimension.strip_prefix("minecraft:").unwrap_or(dimension);
        let settings_id = match dim {
            "overworld" => "minecraft:overworld",
            "the_nether" | "nether" => "minecraft:nether",
            "the_end" | "end" => "minecraft:end",
            other => panic!("unknown dimension {other}"),
        };
        let compiled = Compiled::new(settings_id, seed);
        let source = {
            let mut compiler = Compiler::new(&compiled.state);
            BiomeSource::for_dimension(&compiled.state, &mut compiler, dim)
        };
        let carvers = CarverSet::new(compiled.state.data);
        let possible: Vec<(u16, String)> = {
            let mut ids: Vec<u16> = Vec::new();
            match &source {
                BiomeSource::MultiNoise(m) => {
                    for (_, b) in &m.parameters.values {
                        if !ids.contains(b) {
                            ids.push(*b);
                        }
                    }
                }
                BiomeSource::End(e) => ids.extend([e.the_end, e.highlands, e.midlands, e.small_islands, e.barrens]),
                BiomeSource::Fixed(b) => ids.push(*b),
            }
            ids.into_iter().map(|b| (b, biome_name(b).to_string())).collect()
        };
        let features = FeatureSet::new(
            compiled.state.data,
            &possible,
            compiled.settings.min_y,
            compiled.settings.height,
        );
        let structures = if template::available() {
            let set: std::collections::HashSet<u16> = possible.iter().map(|(id, _)| *id).collect();
            Some(StructureManager::new(WorldgenData::embedded(), &set, seed))
        } else {
            None
        };
        Self {
            dimension: dim.to_string(),
            compiled,
            source,
            manager: BiomeManager::from_world_seed(seed),
            carvers,
            features,
            terrain: Mutex::new(HashMap::new()),
            decor: Mutex::new(HashMap::new()),
            grids: Mutex::new(HashMap::new()),
            points: Mutex::new(HashMap::new()),
            structures,
            structure_gate: std::sync::OnceLock::new(),
            set_starts: Mutex::new(HashMap::new()),
            columns: Mutex::new(HashMap::new()),
        }
    }

    /// `generate-structures` off: no structure starts, so none is generated or located.
    pub fn without_structures(mut self) -> Self {
        self.structures = None;
        self
    }

    pub fn dimension(&self) -> &str {
        &self.dimension
    }

    pub fn state(&self) -> &Arc<RandomState> {
        &self.compiled.state
    }

    /// The feature order per decoration step, for diagnostics.
    pub fn feature_steps(&self) -> &[Vec<String>] {
        self.features.steps()
    }

    /// The placed features that cannot be parsed yet, for reporting.
    pub fn unparsed_features(&self) -> Vec<(String, String)> {
        self.features.unparsed()
    }

    pub(crate) fn min_y(&self) -> i32 {
        self.compiled.settings.min_y
    }

    pub(crate) fn height(&self) -> i32 {
        self.compiled.settings.height
    }

    /// The dimension type height (`level.getHeight()`), which can exceed the noise height
    /// (`getGenDepth`): 256 in the nether and the end. Both start at the noise minimum.
    pub(crate) fn build_height(&self) -> i32 {
        match self.dimension.strip_prefix("minecraft:").unwrap_or(&self.dimension) {
            "the_nether" | "nether" | "the_end" | "end" => 256,
            _ => self.height(),
        }
    }

    /// The noise biomes of a whole chunk column of quart cells (cached).
    fn grid(&self, cx: i32, cz: i32) -> Grid {
        if let Some(g) = self.grids.lock().unwrap().get(&(cx, cz)) {
            return g.clone();
        }
        let mut ctx = BiomeContext::new();
        let g = Arc::new(self.source.fill_chunk(&mut ctx, cx, cz, self.min_y(), self.height()));
        let mut map = self.grids.lock().unwrap();
        if map.len() > 512 {
            map.clear();
        }
        map.insert((cx, cz), g.clone());
        g
    }

    /// The biome of one quart cell, computed without a chunk context (carver sources).
    pub(crate) fn point(&self, qx: i32, qy: i32, qz: i32) -> BiomeId {
        if let Some(b) = self.points.lock().unwrap().get(&(qx, qy, qz)) {
            return *b;
        }
        let mut ctx = BiomeContext::new();
        let b = self.source.biome_at_quart(&mut ctx, qx, qy, qz);
        let mut map = self.points.lock().unwrap();
        if map.len() > 8192 {
            map.clear();
        }
        map.insert((qx, qy, qz), b);
        b
    }

    /// Generates the block and biome data of a chunk (terrain, surface, carvers).
    pub(crate) fn lookup_for(&self, cx: i32, cz: i32) -> GridBiomes<'_> {
        let mut grids = Vec::with_capacity(9);
        for dz in -1..=1 {
            for dx in -1..=1 {
                grids.push(self.grid(cx + dx, cz + dz));
            }
        }
        GridBiomes {
            owner: self,
            cx,
            cz,
            grids,
            qy0: self.min_y() >> 2,
            qh: self.height() >> 2,
        }
    }

    /// The terrain (noise, surface and carvers, no features) of a chunk, cached.
    fn terrain(&self, cx: i32, cz: i32) -> Arc<ProtoChunk> {
        if let Some(p) = self.terrain.lock().unwrap().get(&(cx, cz)) {
            return p.clone();
        }
        let (proto, _) = self.generate_proto(cx, cz);
        let proto = Arc::new(proto);
        let mut map = self.terrain.lock().unwrap();
        if map.len() > 160 {
            map.clear();
        }
        map.insert((cx, cz), proto.clone());
        proto
    }

    /// The assumed decoration order of two chunks: the one with the smaller key was decorated first.
    pub(crate) fn order_key(cx: i32, cz: i32) -> (i32, i32) {
        match Self::order_mode() {
            1 => (cz, cx),
            2 => (-cx, -cz),
            3 => (-cz, -cx),
            4 => (cx, -cz),
            5 => (-cx, cz),
            6 => (cz, -cx),
            7 => (-cz, cx),
            8 => (cx + cz, cx),
            9 => (cx + cz, cz),
            10 => (cx.max(cz), cx),
            11 => (cx.max(cz), cz),
            12 => (cx - cz, cx),
            13 => (cz - cx, cz),
            14 => (cx - cz, cz),
            15 => (cz - cx, cx),
            _ => (cx, cz),
        }
    }

    fn order_mode() -> u32 {
        static MODE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        *MODE.get_or_init(|| std::env::var("COMPOSTER_DECOR_ORDER").ok().and_then(|v| v.parse().ok()).unwrap_or(0))
    }

    pub(crate) fn decor_levels() -> usize {
        static L: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *L.get_or_init(|| std::env::var("COMPOSTER_DECOR_LEVELS").ok().and_then(|v| v.parse().ok()).unwrap_or(2))
    }

    /// One FEATURES pass on top of already completed, ordered neighbours.
    fn decoration_pass(
        &self,
        cx: i32,
        cz: i32,
        level: usize,
        earlier: &[Arc<DecoOut>],
        mut window: Option<&mut FeatureWindow>,
    ) -> Arc<DecoOut> {
        let mut protos = Vec::with_capacity(9);
        for dz in -1..=1 {
            for dx in -1..=1 {
                protos.push(self.terrain(cx + dx, cz + dz));
            }
        }
        let lookup = self.lookup_for(cx, cz);
        // Biome columns contain long runs of the same ID. Insert only
        // transitions, without sorting thousands of repeated IDs per pass.
        let mut possible = std::collections::BTreeSet::new();
        for grid in &lookup.grids {
            for run in grid.chunk_by(|a, b| a == b) {
                possible.insert(run[0]);
            }
        }
        let refs: Vec<&ProtoChunk> = protos.iter().map(|p| p.as_ref()).collect();
        let mut region = Region::new(refs, cx, cz, &lookup);
        region.sea_level = self.compiled.settings.sea_level;
        region.gen_height = self.height();
        // `WorldGenRegion.getRandom()`: features such as `MossyCarpetBlock.placeAt` draw from it.
        region.level_random = Some(self.compiled.state.random_factory("minecraft:worldgen_region_random").at(cx * 16, 0, cz * 16));
        if let Some(w) = window.as_deref_mut() {
            w.swap_region(&mut region);
        }
        for out in earlier {
            region.seed(&out.writes);
        }
        let starts = self.starts_in_chunk(cx, cz);
        super::feature::trace::LEVEL.store(level, std::sync::atomic::Ordering::Relaxed);
        self.features.decorate(&mut region, self.compiled.state.seed, &possible, &mut |step, dseed, r| {
            self.place_structures(step, dseed, r, cx, cz, &starts);
        });
        if let Some(w) = window {
            w.swap_region(&mut region);
        }
        let aquifer_contacts = protos[4].aquifer_contacts.as_slice().into();
        Arc::new(DecoOut { aquifer_contacts, biome_edits: region.biome_edits, writes: region.writes, block_entities: region.block_entities, entities: region.entities, placed_spiders: region.placed_spiders, template_heights: region.template_heights, scattered_pieces: region.scattered_pieces.into_boxed_slice(), shape_marks: region.shape_marks, mushroom_checks: region.mushroom_checks, leaf_ticks: region.leaf_ticks, fall_ticks: region.fall_ticks })
    }

    /// A FULL chunk needs the nine surrounding FEATURES origins, each of which
    /// can read or write one chunk beyond them. Within that bounded window,
    /// schedule once in ChunkGenerationTask.scheduleLayer order (x, then z).
    /// Unlike depth-limited recursion, each later pass sees the very same writes
    /// that the final merge will apply. The window is private to the requested
    /// chunk: generation cannot depend on the order in which workers arrived.
    fn nether_feature_window(&self, cx: i32, cz: i32, level: usize) -> Vec<Arc<DecoOut>> {
        // The 4x5 origins have a one-chunk read/write halo on all sides.
        let mut window = FeatureWindow::new(cx - 3, cz - 3, 6, 7, self.build_height());
        let mut output = Vec::with_capacity(9);
        for x in cx - 2..=cx + 1 {
            for z in cz - 2..=cz + 2 {
                // The last required origin is (+1, +1); nothing later can
                // write to the requested chunk.
                if x == cx + 1 && z == cz + 2 {
                    break;
                }
                let out = self.decoration_pass(x, z, level, &[], Some(&mut window));
                if (x - cx).abs() <= 1 && (z - cz).abs() <= 1 {
                    output.push(out);
                }
            }
        }
        output
    }

    /// The block writes of the feature decoration whose origin is chunk `(cx, cz)`. Level 0 sees only
    /// the terrain; level `k` also sees the level `k - 1` writes of the neighbours decorated earlier.
    pub(crate) fn decoration_writes(&self, cx: i32, cz: i32, level: usize) -> Arc<DecoOut> {
        if let Some(w) = self.decor.lock().unwrap().get(&(cx, cz, level)) {
            return w.clone();
        }
        let mut previous = Vec::with_capacity(4);
        if level > 0 {
            let mut earlier: Vec<(i32, i32)> = (-1..=1)
                .flat_map(|dz| (-1..=1).map(move |dx| (cx + dx, cz + dz)))
                .filter(|&(x, z)| Self::order_key(x, z) < Self::order_key(cx, cz))
                .collect();
            earlier.sort_by_key(|&(x, z)| Self::order_key(x, z));
            for (x, z) in earlier {
                previous.push(self.decoration_writes(x, z, level - 1));
            }
        }
        let writes = self.decoration_pass(cx, cz, level, &previous, None);
        let mut map = self.decor.lock().unwrap();
        if map.len() > 900 {
            map.clear();
        }
        map.insert((cx, cz, level), writes.clone());
        writes
    }

    /// Terrain plus feature decoration of one chunk.
    pub fn generate_decorated(&self, cx: i32, cz: i32) -> (ProtoChunk, Vec<BiomeId>) {
        let (p, b, _, _) = self.generate_decorated_full(cx, cz);
        (p, b)
    }

    /// Like [Self::generate_decorated] plus the structure block entities and the entities structures
    /// spawned in the chunk (vanilla entity NBT).
    pub fn generate_decorated_full(
        &self,
        cx: i32,
        cz: i32,
    ) -> (ProtoChunk, Vec<BiomeId>, std::collections::BTreeMap<(i32, i32, i32), composter_nbt::Compound>, Vec<composter_nbt::Compound>) {
        self.decorate_with_chests(cx, cz, &mut Vec::new())
    }

    fn decorate_with_chests(
        &self,
        cx: i32,
        cz: i32,
        chests: &mut Vec<(composter_world::BlockPos, &'static str)>,
    ) -> (ProtoChunk, Vec<BiomeId>, std::collections::BTreeMap<(i32, i32, i32), composter_nbt::Compound>, Vec<composter_nbt::Compound>) {
        let mut proto = self.terrain(cx, cz).as_ref().clone();
        let mut order: Vec<(i32, i32)> = (-1..=1).flat_map(|dz| (-1..=1).map(move |dx| (cx + dx, cz + dz))).collect();
        order.sort_by_key(|&(x, z)| Self::order_key(x, z));
        let level = Self::decor_levels();
        let staged = matches!(self.dimension.as_str(), "nether" | "the_nether")
            && level == 2
            && Self::order_mode() == 0;
        let outs = if staged {
            self.nether_feature_window(cx, cz, level)
        } else {
            order.iter().map(|&(nx, nz)| {
                let lvl = match Self::order_key(nx, nz).cmp(&Self::order_key(cx, cz)) {
                    std::cmp::Ordering::Less => level.saturating_sub(1),
                    std::cmp::Ordering::Greater if level != 0 && matches!(self.dimension.as_str(), "nether" | "the_nether") => {
                        level.saturating_add(1)
                    }
                    _ => level,
                };
                self.decoration_writes(nx, nz, lvl)
            }).collect()
        };
        for out in &outs {
            for ((x, y, z), old, s) in out.writes.iter() {
                if (x >> 4) == cx && (z >> 4) == cz {
                    let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
                    // A staged pass saw precisely this state. Only separately
                    // approximated passes can carry stale expected states.
                    debug_assert!(!staged || proto.get(lx, *y, lz) == *old);
                    if staged || proto.get(lx, *y, lz) == *old {
                        proto.set(lx, *y, lz, *s);
                    }
                }
            }
        }
        let own = &outs[order.iter().position(|&pos| pos == (cx, cz)).unwrap()];
        if outs.iter().any(|out| !out.aquifer_contacts.is_empty()) {
            self.post_process_aquifer_contacts(&mut proto, &outs);
        }
        if !own.shape_marks.is_empty() {
            self.post_process_shapes(&mut proto, &own.shape_marks, &outs);
        }
        if matches!(self.dimension.as_str(), "overworld" | "nether" | "the_nether") {
            self.post_process_mushrooms(&mut proto, &outs);
        }
        if std::env::var_os("COMPOSTER_NO_LEAF_TICKS").is_none() {
            self.run_leaf_ticks(&mut proto, &outs);
        }
        if std::env::var_os("COMPOSTER_NO_BUBBLE_COLUMNS").is_none() {
            run_bubble_columns(&mut proto, &outs);
        }
        let fallen = if std::env::var_os("COMPOSTER_NO_FALL_TICKS").is_none() {
            self.run_fall_ticks(&mut proto, &outs)
        } else {
            Default::default()
        };
        // A neighbour's structure pieces can spawn an entity inside this chunk: each entity belongs to the chunk its position is in.
        let entities = outs
            .iter()
            .flat_map(|o| o.entities.iter())
            .filter(|e| super::structure::entities::chunk_of(e) == Some((cx, cz)))
            .cloned()
            .collect();
        // A feature of a neighbouring chunk (a dungeon's chests and spawner) can put a block entity into this
        // chunk, and this chunk's own features can put one into a neighbour: keep those that are inside.
        let mut block_entities = std::collections::BTreeMap::new();
        for (origin, o) in order.iter().zip(&outs) {
            for (&(x, y, z), nbt) in &o.block_entities {
                let target = (x >> 4, z >> 4);
                if target == (cx, cz) {
                    if !fallen.contains(&(x, y, z)) {
                        block_entities.insert((x, y, z), nbt.clone());
                    }
                } else if target == *origin
                    && let Some(table) = super::structure::placed::chest_marker(nbt)
                {
                    // Even if the neighbour never advances to FULL, its
                    // FEATURES pass ran. Keep no inventory or foreign NBT.
                    chests.push((composter_world::BlockPos::new(x, y, z), table));
                }
            }
        }
        // Never mutate the shared noise grid. In the Nether the build height exceeds
        // the noise height: expand the clamped top layer *before* applying edits,
        // so an edit at Y=127 cannot leak to every cell up to Y=255.
        let mut biomes = self.grid(cx, cz).as_ref().clone();
        if !own.biome_edits.is_empty() {
            while biomes.len() < proto.height as usize * 4 {
                biomes.extend_from_within(biomes.len() - 16..);
            }
            for (&i, &id) in &own.biome_edits {
                biomes[i] = id;
            }
        }
        (proto, biomes, block_entities, entities)
    }

    /// Replay only the scheduled vertical water/lava contacts in the same
    /// bounded 3x3 window used by FEATURES. Solidification can cross the chunk
    /// edge; never mutate a neighbour's cached terrain or request its FULL pass.
    fn post_process_aquifer_contacts(&self, proto: &mut ProtoChunk, outs: &[Arc<DecoOut>]) {
        let (cx, cz) = (proto.x, proto.z);
        let mut terrain = Vec::with_capacity(9);
        for dz in -1..=1 {
            for dx in -1..=1 {
                terrain.push(self.terrain(cx + dx, cz + dz));
            }
        }
        let lookup = self.lookup_for(cx, cz);
        let mut region = Region::new(terrain.iter().map(Arc::as_ref).collect(), cx, cz, &lookup);
        for out in outs {
            region.seed(&out.writes);
        }
        for out in outs {
            for &p in &out.aquifer_contacts {
                settle_aquifer_contact(&mut region, p);
            }
        }
        for ((x, y, z), _, state) in region.writes {
            if (x >> 4, z >> 4) == (cx, cz) {
                proto.set((x & 15) as usize, y, (z & 15) as usize, state);
            }
        }
    }

    /// Both mushroom blocks mark themselves for post-processing. During decoration
    /// there is no light yet; only after lighting does VegetationBlock.updateShape
    /// recheck MushroomBlock.canSurvive. Do not change feature placement or its RNG.
    fn post_process_mushrooms(&self, proto: &mut ProtoChunk, outs: &[Arc<DecoOut>]) {
        use super::feature::bu::{Pos, st};
        let (red, brown) = (st("minecraft:red_mushroom"), st("minecraft:brown_mushroom"));
        let here = (proto.x, proto.z);
        let top = proto.min_y + proto.height;
        let sky = (self.dimension == "overworld").then_some(top);
        let mut edge = HashMap::new();
        for &p in outs.iter().flat_map(|out| &out.mushroom_checks) {
            if (p.0 >> 4, p.2 >> 4) != here {
                continue;
            }
            let (lx, lz) = ((p.0 & 15) as usize, (p.2 & 15) as usize);
            let placed = proto.get(lx, p.1, lz);
            if placed != red && placed != brown {
                continue; // another feature replaced it
            }
            let get = |q: Pos| {
                let chunk = (q.0 >> 4, q.2 >> 4);
                let (x, z) = ((q.0 & 15) as usize, (q.2 & 15) as usize);
                if chunk == here {
                    return proto.get(x, q.1, z);
                }
                if !(proto.min_y..top).contains(&q.1) {
                    return 0;
                }
                // Rebuild each queried border column only once, not once for
                // every height checked for sky visibility. Other columns stay
                // in the shared terrain cache; no neighbouring chunk is mutated.
                let column = edge.entry((q.0, q.2)).or_insert_with(|| {
                    let terrain = self.terrain(chunk.0, chunk.1);
                    let mut states: Vec<_> = (proto.min_y..top).map(|y| terrain.get(x, y, z)).collect();
                    for &(pos, old, new) in outs.iter().flat_map(|out| &out.writes) {
                        if pos.0 == q.0 && pos.2 == q.2
                            && let Some(s) = states.get_mut((pos.1 - proto.min_y) as usize)
                            && *s == old
                        {
                            *s = new;
                        }
                    }
                    states
                });
                column[(q.1 - proto.min_y) as usize]
            };
            if !mushroom_survives(p, sky, get) {
                proto.set(lx, p.1, lz, 0);
            }
        }
    }

    /// `LevelChunk.postProcessGeneration` for the positions structure pieces marked: each takes its
    /// shape from the neighbours (`Block.updateFromNeighbourShapes`). Blocks of the neighbouring
    /// chunks are their terrain plus the decoration writes that reached them.
    fn post_process_shapes(&self, proto: &mut ProtoChunk, marks: &[(i32, i32, i32)], outs: &[Arc<DecoOut>]) {
        use composter_world::{BlockPos, Face};
        struct View<'a> {
            proto: &'a ProtoChunk,
            overlay: &'a HashMap<(i32, i32, i32), u16>,
            terrains: &'a HashMap<(i32, i32), Arc<ProtoChunk>>,
        }
        impl composter_blocks::BlockView for View<'_> {
            fn block(&self, pos: BlockPos) -> Option<BlockState> {
                let p = self.proto;
                if pos.y < p.min_y || pos.y >= p.min_y + p.height {
                    return None;
                }
                let (lx, lz) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
                let chunk = (pos.x >> 4, pos.z >> 4);
                let s = if chunk == (p.x, p.z) {
                    p.get(lx, pos.y, lz)
                } else if let Some(s) = self.overlay.get(&(pos.x, pos.y, pos.z)) {
                    *s
                } else {
                    self.terrains.get(&chunk)?.get(lx, pos.y, lz)
                };
                Some(BlockState(u32::from(s)))
            }
        }
        const ORDER: [Face; 6] = [Face::West, Face::East, Face::North, Face::South, Face::Down, Face::Up];
        let (cx, cz) = (proto.x, proto.z);
        let mut overlay: HashMap<(i32, i32, i32), u16> = HashMap::new();
        for out in outs {
            for (p, _, s) in &out.writes {
                if (p.0 >> 4, p.2 >> 4) != (cx, cz) {
                    overlay.insert(*p, *s);
                }
            }
        }
        let mut terrains: HashMap<(i32, i32), Arc<ProtoChunk>> = HashMap::new();
        for dz in -1..=1 {
            for dx in -1..=1 {
                if (dx, dz) != (0, 0) {
                    terrains.insert((cx + dx, cz + dz), self.terrain(cx + dx, cz + dz));
                }
            }
        }
        for &(x, y, z) in marks {
            let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
            for face in ORDER {
                let view = View { proto, overlay: &overlay, terrains: &terrains };
                match composter_blocks::neighbor_changed(&view, BlockPos::new(x, y, z), face) {
                    composter_blocks::NeighborUpdate::Unchanged => {}
                    composter_blocks::NeighborUpdate::Changed(s) => proto.set(lx, y, lz, s.0 as u16),
                    composter_blocks::NeighborUpdate::Break => {
                        proto.set(lx, y, lz, 0);
                        break;
                    }
                }
            }
        }
    }

    /// The block ticks `LeavesBlock.updateShape` scheduled while the chunk and its neighbours were
    /// decorated run once the chunk is loaded (`LeavesBlock.tick`: `updateDistance`, chaining to
    /// the neighbouring leaves). The result is the leaf distances a client sees.
    fn run_leaf_ticks(&self, proto: &mut ProtoChunk, outs: &[Arc<DecoOut>]) {
        let (cx, cz) = (proto.x, proto.z);
        let ticks: Vec<(i32, i32, i32)> = outs.iter().flat_map(|o| o.leaf_ticks.iter().copied()).collect();
        if ticks.is_empty() {
            return;
        }
        let mut overlay: HashMap<(i32, i32, i32), u16> = HashMap::new();
        for out in outs {
            for (p, _, s) in &out.writes {
                if (p.0 >> 4, p.2 >> 4) != (cx, cz) {
                    overlay.insert(*p, *s);
                }
            }
        }
        let mut terrains: HashMap<(i32, i32), Arc<ProtoChunk>> = HashMap::new();
        for dz in -1..=1 {
            for dx in -1..=1 {
                if (dx, dz) != (0, 0) {
                    terrains.insert((cx + dx, cz + dz), self.terrain(cx + dx, cz + dz));
                }
            }
        }
        let p: &ProtoChunk = proto;
        let get = |pos: (i32, i32, i32)| -> Option<u16> {
            if pos.1 < p.min_y || pos.1 >= p.min_y + p.height {
                return None;
            }
            let (lx, lz) = ((pos.0 & 15) as usize, (pos.2 & 15) as usize);
            let chunk = (pos.0 >> 4, pos.2 >> 4);
            if chunk == (cx, cz) {
                Some(p.get(lx, pos.1, lz))
            } else if let Some(s) = overlay.get(&pos) {
                Some(*s)
            } else {
                Some(terrains.get(&chunk)?.get(lx, pos.1, lz))
            }
        };
        let changed = super::feature::tree::settle_leaves(&get, &ticks);
        for ((x, y, z), s) in changed {
            if (x >> 4, z >> 4) == (cx, cz) {
                proto.set((x & 15) as usize, y, (z & 15) as usize, s);
            }
        }
    }

    /// The block ticks `FallingBlock.updateShape` (and `BrushableBlock.updateShape`) scheduled
    /// while structure templates were placed run once the chunk is loaded: a falling block with a
    /// free block below (`FallingBlock.isFree`) turns into a `FallingBlockEntity`
    /// (`FallingBlockEntity.fall` leaves the block's fluid, air for these blocks, and the
    /// surrounding water flows in). The entity lands on the first block below that is not free
    /// and is set there; suspicious sand and gravel do not (`disableDrop`: they break on landing
    /// and drop nothing). A block that falls updates its neighbours, so a falling block above it
    /// falls as well. Returns the positions whose block (and block entity) fell away.
    fn run_fall_ticks(&self, proto: &mut ProtoChunk, outs: &[Arc<DecoOut>]) -> std::collections::HashSet<(i32, i32, i32)> {
        use std::collections::{BTreeSet, HashSet};
        let (cx, cz) = (proto.x, proto.z);
        let mut fallen: HashSet<(i32, i32, i32)> = HashSet::new();
        let mut queue: BTreeSet<(i32, i32, i32)> = outs
            .iter()
            .flat_map(|o| o.fall_ticks.iter())
            .filter(|p| (p.0 >> 4, p.2 >> 4) == (cx, cz))
            .map(|&(x, y, z)| (y, x, z))
            .collect();
        if queue.is_empty() {
            return fallen;
        }
        let (min_y, max_y) = (proto.min_y, proto.min_y + proto.height);
        let inside = |p: (i32, i32, i32)| (p.0 >> 4, p.2 >> 4) == (cx, cz) && p.1 >= min_y && p.1 < max_y;
        let get = |proto: &ProtoChunk, p: (i32, i32, i32)| proto.get((p.0 & 15) as usize, p.1, (p.2 & 15) as usize);
        let mut emptied: BTreeSet<(i32, i32, i32)> = BTreeSet::new();
        while let Some((y, x, z)) = queue.pop_first() {
            let p = (x, y, z);
            let s = get(proto, p);
            if !super::structure::place::is_fallable(s) || y - 1 < min_y || !fall_free(get(proto, (x, y - 1, z))) {
                continue;
            }
            proto.set((x & 15) as usize, y, (z & 15) as usize, 0);
            fallen.insert(p);
            emptied.insert(p);
            let mut land = y - 1;
            while land > min_y && fall_free(get(proto, (x, land - 1, z))) {
                land -= 1;
            }
            let brushable = matches!(
                block_data::name(BlockState(u32::from(s))),
                Some("minecraft:suspicious_sand" | "minecraft:suspicious_gravel")
            );
            let mut updated = vec![p];
            if !brushable {
                proto.set((x & 15) as usize, land, (z & 15) as usize, s);
                emptied.remove(&(x, land, z));
                fallen.remove(&(x, land, z));
                updated.push((x, land, z));
            }
            // `setBlockAndUpdate` updates the shapes of the neighbours: falling blocks among them
            // schedule a tick of their own.
            for q in updated {
                for d in [(0, 1, 0), (0, -1, 0), (1, 0, 0), (-1, 0, 0), (0, 0, 1), (0, 0, -1)] {
                    let n = (q.0 + d.0, q.1 + d.1, q.2 + d.2);
                    if inside(n) && super::structure::place::is_fallable(get(proto, n)) {
                        queue.insert((n.1, n.0, n.2));
                    }
                }
            }
        }
        if !emptied.is_empty() {
            self.refill_fluids(proto, &emptied, outs);
        }
        fallen
    }

    /// The fluid that flows into the cells a falling block left (`FlowingFluid.getNewLiquid`,
    /// evaluated until nothing changes): a new source between two sources over a solid block or a
    /// source, falling fluid under a fluid, otherwise the strongest horizontal neighbour minus the
    /// drop off (1 for water, 2 for lava in the overworld; lava never makes a new source here).
    fn refill_fluids(&self, proto: &mut ProtoChunk, cells: &std::collections::BTreeSet<(i32, i32, i32)>, outs: &[Arc<DecoOut>]) {
        let (cx, cz) = (proto.x, proto.z);
        let mut overlay: HashMap<(i32, i32, i32), u16> = HashMap::new();
        for out in outs {
            for (p, _, s) in &out.writes {
                if (p.0 >> 4, p.2 >> 4) != (cx, cz) {
                    overlay.insert(*p, *s);
                }
            }
        }
        let mut terrains: HashMap<(i32, i32), Arc<ProtoChunk>> = HashMap::new();
        for &(x, _, z) in cells {
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let c = ((x + dx) >> 4, (z + dz) >> 4);
                if c != (cx, cz) {
                    terrains.entry(c).or_insert_with(|| self.terrain(c.0, c.1));
                }
            }
        }
        let (min_y, max_y) = (proto.min_y, proto.min_y + proto.height);
        let get = |proto: &ProtoChunk, p: (i32, i32, i32)| -> u16 {
            if p.1 < min_y || p.1 >= max_y {
                return 0;
            }
            let chunk = (p.0 >> 4, p.2 >> 4);
            if chunk == (cx, cz) {
                proto.get((p.0 & 15) as usize, p.1, (p.2 & 15) as usize)
            } else if let Some(s) = overlay.get(&p) {
                *s
            } else {
                terrains.get(&chunk).map_or(0, |t| t.get((p.0 & 15) as usize, p.1, (p.2 & 15) as usize))
            }
        };
        let fluid_state = |kind: block_data::FluidKind, amount: u8, falling: bool| -> u16 {
            let name = if kind == block_data::FluidKind::Water { "minecraft:water" } else { "minecraft:lava" };
            let level = if falling { 8 } else { 8 - amount };
            block_data::state_from_properties(name, &[("level", &level.to_string())]).map_or(0, |s| s.0 as u16)
        };
        // Evaluated from the empty cells up (the least fixed point). Vanilla's result also depends on
        // when each cell emptied, so some cells end up sources there where this gives flowing water.
        for _ in 0..64 {
            let mut changed = false;
            for &(x, y, z) in cells {
                let cur = get(proto, (x, y, z));
                let cur_st = BlockState(u32::from(cur));
                let refillable = block_data::is_air(cur_st)
                    || block_data::fluid(cur_st).is_some_and(|f| !f.is_source)
                        && block_data::name(cur_st).is_some_and(|n| n == "minecraft:water" || n == "minecraft:lava");
                if !refillable {
                    continue;
                }
                let mut best: Option<(block_data::FluidKind, u8)> = None;
                let mut sources = [0u8; 2];
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let Some(f) = block_data::fluid(BlockState(u32::from(get(proto, (x + dx, y, z + dz))))) else { continue };
                    let k = usize::from(f.kind == block_data::FluidKind::Lava);
                    if f.is_source {
                        sources[k] += 1;
                    }
                    if best.is_none_or(|b| b.0 == f.kind && f.amount > b.1) {
                        best = Some((f.kind, f.amount));
                    }
                }
                let below = BlockState(u32::from(get(proto, (x, y - 1, z))));
                let above = block_data::fluid(BlockState(u32::from(get(proto, (x, y + 1, z)))));
                let new = if sources[0] >= 2
                    && (block_data::is_solid(below) || block_data::fluid(below).is_some_and(|f| f.kind == block_data::FluidKind::Water && f.is_source))
                {
                    fluid_state(block_data::FluidKind::Water, 8, false)
                } else if let Some(f) = above {
                    fluid_state(f.kind, 8, true)
                } else if let Some((kind, amount)) = best {
                    let drop = if kind == block_data::FluidKind::Water { 1 } else { 2 };
                    if amount > drop { fluid_state(kind, amount - drop, false) } else { 0 }
                } else {
                    0
                };
                if new != cur {
                    proto.set((x & 15) as usize, y, (z & 15) as usize, new);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    pub(crate) fn terrain_pub(&self, cx: i32, cz: i32) -> Arc<ProtoChunk> {
        self.terrain(cx, cz)
    }

    pub(crate) fn columns_cache(&self) -> std::sync::MutexGuard<'_, HashMap<(i32, i32), Arc<Vec<u16>>>> {
        self.columns.lock().unwrap()
    }

    /// Generates the block and biome data of a chunk (terrain, surface, carvers).
    pub fn generate_proto(&self, cx: i32, cz: i32) -> (ProtoChunk, Vec<BiomeId>) {
        let lookup = self.lookup_for(cx, cz);
        let (mut chunk, mut nc) = fill_chunk(&self.compiled, cx, cz, self.beardifier(cx, cz));
        self.compiled.surface.build_surface(&mut chunk, &mut nc.ctx, &lookup);
        generate_carvers(
            &self.compiled,
            &self.carvers,
            &mut chunk,
            &mut nc,
            &lookup,
            &|id| biome_name(id).to_string(),
        );
        let own = lookup.grids[4].as_ref().clone();
        chunk.extend_height(self.build_height());
        (chunk, own)
    }

    fn assemble(&self, pos: ChunkPos, proto: &ProtoChunk, biomes: &[BiomeId]) -> Chunk {
        // Named compatibility boundary. Do not change the runtime layout until
        // the storage, simulation and client cut-over is complete.
        let rows = self
            .assemble_sections(proto, biomes, composter_world::Dimension::Overworld)
            .expect("complete generator column");
        Chunk::from_sections(pos, rows, true).expect("padded generator layout")
    }

    /// Lay out absolute terrain rows, never indexing by noise depth alone.
    /// Padding remains a supported output. A shorter window must fit the
    /// complete build range; clipping decoration or biome edits is not allowed.
    fn assemble_sections(
        &self,
        proto: &ProtoChunk,
        biomes: &[BiomeId],
        layout: composter_world::Dimension,
    ) -> Option<Vec<Section>> {
        let layout = layout.environment();
        let count = (layout.height() / 16) as usize;
        let min_y = proto.min_y;
        let height = self.build_height();
        let noise = self.height();
        if min_y != self.min_y()
            || min_y < layout.min_y()
            || min_y + height > layout.min_y() + layout.height()
            || (proto.height != noise && proto.height != height)
            || proto.blocks.len() != proto.height as usize * 256
            || (biomes.len() != noise as usize * 4 && biomes.len() != height as usize * 4)
        {
            return None;
        }
        let qh = (biomes.len() / 16) as i32;
        let qy0 = min_y >> 2;
        let mut sections = Vec::with_capacity(count);
        let mut indices = vec![0usize; 4096];
        for ws in 0..count {
            let sec_min_y = layout.min_y() + ws as i32 * 16;
            // Blocks.
            let inside = sec_min_y >= min_y && sec_min_y < min_y + proto.height;
            let mut palette: Vec<BlockState> = Vec::new();
            if inside {
                let base = ((sec_min_y - min_y) as usize) * 256;
                let slice = &proto.blocks[base..base + 4096];
                let (mut last, mut last_at) = (u16::MAX, 0usize);
                for (i, &v) in slice.iter().enumerate() {
                    if v != last {
                        last = v;
                        last_at = palette.iter().position(|p| p.0 == u32::from(v)).unwrap_or_else(|| {
                            palette.push(BlockState(u32::from(v)));
                            palette.len() - 1
                        });
                    }
                    indices[i] = last_at;
                }
            } else {
                palette.push(BlockState::AIR);
                indices.fill(0);
            }
            let blocks = PalettedStorage::from_palette_indices(palette, &indices)
                .expect("section palette is never empty");
            // Biomes: quart rows of this section, clamped into the generated range.
            let mut names: Vec<String> = Vec::new();
            let mut bidx = [0usize; 64];
            for qy in 0..4 {
                let q = ((sec_min_y >> 2) + qy - qy0).clamp(0, qh - 1) as usize;
                for qz in 0..4 {
                    for qx in 0..4 {
                        let id = biomes[(q * 4 + qz) * 4 + qx];
                        let name = biome_name(id);
                        let at = names.iter().position(|n| n == name).unwrap_or_else(|| {
                            names.push(name.to_string());
                            names.len() - 1
                        });
                        bidx[(qy as usize * 4 + qz) * 4 + qx] = at;
                    }
                }
            }
            let biome_storage = PalettedStorage::from_palette_indices(names, &bidx)
                .expect("biome palette is never empty");
            sections.push(
                Section::from_storage(blocks, biome_storage)
                    .expect("section storages have the right sizes"),
            );
        }
        Some(sections)
    }

    /// Finds a dry-land column near the origin (a simple stand-in for `NoiseSpawnFinder`).
    pub fn find_spawn(&self) -> Option<SpawnColumn> {
        let sea = self.compiled.settings.sea_level;
        for r in 0i32..=24 {
            for cz in -r..=r {
                for cx in -r..=r {
                    if cx.abs().max(cz.abs()) != r {
                        continue;
                    }
                    let (proto, _) = self.generate_proto(cx, cz);
                    for lz in (0..16).step_by(4) {
                        for lx in (0..16).step_by(4) {
                            let top = proto.ocean_floor_height(lx, lz);
                            if top < sea {
                                continue;
                            }
                            let air1 = proto.get(lx, top + 1, lz);
                            let air2 = proto.get(lx, top + 2, lz);
                            let ground = proto.get(lx, top, lz);
                            if block_data::is_air(BlockState(u32::from(air1)))
                                && block_data::is_air(BlockState(u32::from(air2)))
                                && block_data::fluid(BlockState(u32::from(ground))).is_none()
                            {
                                return Some(SpawnColumn {
                                    x: cx * 16 + lx as i32,
                                    z: cz * 16 + lz as i32,
                                    surface_y: top,
                                });
                            }
                        }
                    }
                }
            }
        }
        None
    }
}

/// `FallingBlock.isFree`: air, fire, a liquid or a replaceable block.
fn fall_free(s: u16) -> bool {
    let st = BlockState(u32::from(s));
    block_data::is_air(st)
        || block_data::is_replaceable(st)
        || matches!(
            block_data::name(st),
            Some("minecraft:water" | "minecraft:lava" | "minecraft:fire" | "minecraft:soul_fire" | "minecraft:bubble_column")
        )
}

/// LevelChunk.postProcessGeneration ticks marked fluid. A water source
/// spreading down into source lava displaces the first lava cell. Neighbour
/// notifications then harden *adjacent* source lava touching water above or
/// horizontally (LiquidBlock.shouldSpreadLiquid). Each conversion can notify
/// the next cell. This is not a general simulation of later fluid ticks.
fn settle_aquifer_contact(region: &mut Region, (x, y, z): (i32, i32, i32)) {
    use super::feature::bu::{Dir, fluid_water, offset, st};
    let lava = st("minecraft:lava");
    if region.get(x, y, z) != lava || region.get(x, y + 1, z) != st("minecraft:water") {
        return; // changed during carving, decoration, or an earlier notification
    }
    let falling = block_data::state_from_properties("minecraft:water", &[("level", "8")])
        .expect("falling water")
        .0 as u16;
    region.set(x, y, z, falling);
    let obsidian = st("minecraft:obsidian");
    let mut changed = vec![(x, y, z)];
    while let Some(p) = changed.pop() {
        for d in Dir::ALL {
            let q = offset(p, d);
            if region.get(q.0, q.1, q.2) != lava {
                continue;
            }
            if [Dir::Up, Dir::North, Dir::East, Dir::South, Dir::West]
                .into_iter()
                .any(|dir| {
                    let (a, b, c) = offset(q, dir);
                    fluid_water(region.get(a, b, c))
                })
            {
                region.set(q.0, q.1, q.2, obsidian);
                changed.push(q);
            }
        }
    }
}

/// Bubble columns of a freshly generated chunk. A magma block or soul sand set while decorating
/// marks the block above it for post-processing (`Blocks.postProcessAbove` via
/// `WorldGenRegion.setBlock`). When the chunk is loaded, `LevelChunk.postProcessGeneration`
/// updates that block's shape: a water source schedules a block tick
/// (`LiquidBlock.updateShape` / `tryScheduleBubbleBlockColumn`), and its tick runs
/// `BubbleColumnBlock.updateColumn`, which turns it and the water sources above it into a
/// bubble column (`drag_down` over magma). The client sees the columns, so they are made here.
fn run_bubble_columns(proto: &mut ProtoChunk, outs: &[Arc<DecoOut>]) {
    let (cx, cz) = (proto.x, proto.z);
    let id = |n: &str| block_data::block_id_by_name(n);
    let (magma, soul_sand, water) = (id("minecraft:magma_block"), id("minecraft:soul_sand"), id("minecraft:water"));
    let mut marked: Vec<(i32, i32, i32)> = Vec::new();
    for out in outs {
        for (p, _, s) in &out.writes {
            let b = block_data::block_id(BlockState(u32::from(*s)));
            if (p.0 >> 4, p.2 >> 4) == (cx, cz) && (b == magma || b == soul_sand) {
                marked.push((p.0, p.1 + 1, p.2));
            }
        }
    }
    marked.sort_unstable();
    marked.dedup();
    let column = |drag: bool| {
        block_data::state_from_properties("minecraft:bubble_column", &[("drag", if drag { "true" } else { "false" })])
            .map(|s| s.0 as u16)
    };
    // The property is `drag` in 26.3 (`BubbleColumnBlock.DRAG_DOWN`).
    let (Some(down), Some(up)) = (column(true), column(false)) else { return };
    // `canOccupy`: a water source block (not a waterlogged block) or a bubble column.
    let source = |s: u16| {
        let st = BlockState(u32::from(s));
        let b = block_data::block_id(st);
        (b == water && block_data::properties(st).any(|(k, v)| k == "level" && v == "0")) || s == down || s == up
    };
    for (x, y, z) in marked {
        let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
        let below = block_data::block_id(BlockState(u32::from(proto.get(lx, y - 1, lz))));
        let state = if below == magma {
            down
        } else if below == soul_sand {
            up
        } else {
            continue;
        };
        let mut yy = y;
        while yy < proto.min_y + proto.height && source(proto.get(lx, yy, lz)) {
            proto.set(lx, yy, lz, state);
            yy += 1;
        }
    }
}

/// A block emitter or direct skylight source is at most 15. Propagated
/// light loses at least one per step, so only sources within two steps
/// can reach the cutoff 13. Direct skylight itself does not decay through
/// a clear vertical column (`ChunkSkyLightSources`).
fn mushroom_survives(
    p: super::feature::bu::Pos,
    sky_top: Option<i32>,
    mut get: impl FnMut(super::feature::bu::Pos) -> u16,
) -> bool {
    use super::feature::bu::{Dir, Pos, is_tag, offset};
    let below = get(offset(p, Dir::Down));
    if is_tag(below, "minecraft:overrides_mushroom_light_requirement") {
        return true;
    }
    if !block_data::is_solid_render(BlockState(u32::from(below))) {
        return false;
    }
    // Cache the lowest direct-sky source above the highest light-dampening block.
    // No sky lookup is made in dimensions without skylight.
    let mut sky_floor = [None; 25];
    let mut source = |q: Pos| {
        let state = BlockState(u32::from(get(q)));
        let light = if let Some(top) = sky_top {
            let i = ((q.2 - p.2 + 2) * 5 + (q.0 - p.0 + 2)) as usize;
            let floor = sky_floor[i].get_or_insert_with(|| {
                (p.1 - 2..top)
                    .rev()
                    .find(|&y| block_data::light_opacity(BlockState(u32::from(get((q.0, y, q.2))))) != 0)
                    .map_or(p.1 - 2, |y| y + 1)
            });
            if q.1 >= *floor { 15 } else { block_data::light_emission(state) }
        } else {
            block_data::light_emission(state)
        };
        (light, block_data::light_opacity(state))
    };
    !Dir::ALL.into_iter().any(|dir| {
        let q = offset(p, dir);
        let (light, opacity) = source(q);
        light >= 14 || (opacity <= 1 && Dir::ALL.into_iter().any(|d| source(offset(q, d)).0 == 15))
    })
}

/// Biome access for one chunk: the 3x3 neighbourhood of noise biomes plus `BiomeManager` zoom.
pub(crate) struct GridBiomes<'a> {
    owner: &'a VanillaGenerator,
    cx: i32,
    cz: i32,
    grids: Vec<Grid>,
    qy0: i32,
    qh: i32,
}

impl GridBiomes<'_> {
    fn grid_biome(&self, qx: i32, qy: i32, qz: i32) -> BiomeId {
        let dx = (qx >> 2) - self.cx;
        let dz = (qz >> 2) - self.cz;
        if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
            return self.owner.point(qx, qy, qz);
        }
        let g = &self.grids[((dz + 1) * 3 + dx + 1) as usize];
        let q = (qy - self.qy0).clamp(0, self.qh - 1);
        g[((q * 4 + (qz & 3)) * 4 + (qx & 3)) as usize]
    }
}

impl BiomeLookup for GridBiomes<'_> {
    fn biome_at(&self, x: i32, y: i32, z: i32) -> u16 {
        self.owner.manager.get_biome(x, y, z, |qx, qy, qz| self.grid_biome(qx, qy, qz))
    }

    fn id_of(&self, name: &str) -> Option<u16> {
        biome_id(name)
    }

    fn noise_biome(&self, qx: i32, qy: i32, qz: i32) -> u16 {
        self.grid_biome(qx, qy, qz)
    }
}

impl VanillaGenerator {
    /// The nearest block whose biome is `biome`: squares of growing size around `(bx, bz)`,
    /// sampled every 32 blocks at the given height (`BiomeSource.findClosestBiome3d`, flattened).
    pub fn locate_biome_near(&self, biome: &str, bx: i32, by: i32, bz: i32, radius: i32) -> Option<(i32, i32, i32)> {
        const STEP: i32 = 32;
        let want = biome_id(biome)?;
        let heights = [by];
        let rings = radius.max(0) / STEP;
        for ring in 0..=rings {
            let mut best: Option<(i64, (i32, i32, i32))> = None;
            for dz in -ring..=ring {
                for dx in -ring..=ring {
                    if dx.abs().max(dz.abs()) != ring {
                        continue;
                    }
                    let (x, z) = (bx + dx * STEP, bz + dz * STEP);
                    for &y in &heights {
                        if self.point(x >> 2, y >> 2, z >> 2) == want {
                            let d = i64::from(x - bx).pow(2) + i64::from(z - bz).pow(2);
                            if best.is_none_or(|b| d < b.0) {
                                best = Some((d, (x, y, z)));
                            }
                        }
                    }
                }
            }
            if let Some((_, found)) = best {
                return Some(found);
            }
        }
        None
    }
}

impl ChunkGenerator for VanillaGenerator {
    fn install_structure_hooks(&self, dim: composter_world::Dimension, hooks: Arc<dyn composter_world::StructureHooks>) {
        if self.structures.is_some() && self.structure_gate.set(super::structure::world::StructureGate::new(dim, hooks)).is_ok() {
            // find_spawn can populate these caches before the plugin host is ready.
            self.set_starts.lock().unwrap().clear();
            self.terrain.lock().unwrap().clear();
            self.decor.lock().unwrap().clear();
        }
    }

    fn has_structures(&self) -> bool {
        VanillaGenerator::has_structures(self)
    }

    fn locate_structure(&self, structure: &str, x: i32, z: i32, radius: i32) -> Option<(i32, i32)> {
        VanillaGenerator::locate_structure(self, structure, x, z, radius)
    }

    fn structure_starts(&self, cx: i32, cz: i32) -> Vec<composter_world::StructureStartInfo> {
        let boxed = |bb: &super::structure::bbox::BoundingBox| [bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z];
        self.starts_in_chunk(cx, cz)
            .into_iter()
            .filter_map(|start| {
                let bounds = boxed(&start.bounding_box()?);
                let id = start.id.strip_prefix("minecraft:").unwrap_or(&start.id);
                Some(composter_world::StructureStartInfo {
                    id: format!("minecraft:{id}"),
                    bounds,
                    pieces: start.pieces.iter().map(|p| boxed(&p.bb)).collect(),
                })
            })
            .collect()
    }

    fn structures_at(&self, x: i32, y: i32, z: i32) -> Vec<String> {
        let mut found = Vec::new();
        for start in self.starts_in_chunk(x >> 4, z >> 4) {
            let inside = start.bounding_box().is_some_and(|bb| bb.contains(x, y, z))
                && start.pieces.iter().any(|piece| piece.bb.contains(x, y, z));
            if inside {
                let id = start.id.strip_prefix("minecraft:").unwrap_or(&start.id);
                let id = format!("minecraft:{id}");
                if !found.contains(&id) {
                    found.push(id);
                }
            }
        }
        found
    }

    fn locate_map_structure(
        &self,
        destination: &str,
        x: i32,
        z: i32,
        radius: i32,
        accept: &mut dyn FnMut(&str, i32, i32) -> bool,
    ) -> Option<(String, i32, i32)> {
        VanillaGenerator::locate_map_structure(self, destination, x, z, radius, accept)
    }

    fn place(
        &self,
        request: &composter_world::PlaceRequest,
        pos: (i32, i32, i32),
        seed: i64,
        world: &dyn composter_world::PlaceWorld,
    ) -> Result<composter_world::PlaceOutput, composter_world::PlaceError> {
        self.place_request(request, pos, seed, world)
    }

    fn knows_structure(&self, structure: &str) -> bool {
        self.structures.as_ref().is_some_and(|m| m.structure_index(structure).is_some())
    }

    fn structure_ids(&self) -> Vec<String> {
        super::data::WorldgenData::embedded().ids("structure")
    }

    fn knows_biome(&self, biome: &str) -> bool {
        biome_id(biome).is_some()
    }

    fn locate_biome(&self, biome: &str, x: i32, y: i32, z: i32, radius: i32) -> Option<(i32, i32, i32)> {
        self.locate_biome_near(biome, x, y, z, radius)
    }

    fn biome_name_at(&self, x: i32, y: i32, z: i32) -> Option<String> {
        Some(biome_name(self.point(x >> 2, y >> 2, z >> 2)).to_string())
    }

    fn biome_ids(&self) -> Vec<String> {
        biome_names().to_vec()
    }

    fn generate(&self, pos: ChunkPos) -> Chunk {
        let mut chests = Vec::new();
        let (proto, biomes, block_entities, entities) = self.decorate_with_chests(pos.x, pos.z, &mut chests);
        let mut chunk = self.assemble(pos, &proto, &biomes);
        chunk.generated_structure_chests = chests.into_boxed_slice();
        self.finish_generated(chunk, block_entities, entities)
    }

    fn sea_level(&self) -> i32 {
        self.compiled.settings.sea_level
    }

    fn is_flat(&self) -> bool {
        false
    }

    fn spawn_column(&self) -> Option<SpawnColumn> {
        self.find_spawn()
    }
}

impl VanillaGenerator {
    fn finish_generated(
        &self,
        mut chunk: Chunk,
        block_entities: std::collections::BTreeMap<(i32, i32, i32), composter_nbt::Compound>,
        entities: Vec<composter_nbt::Compound>,
    ) -> Chunk {
        let pos = chunk.pos;
        if self.structures.is_some() {
            let tag = self.structures_nbt(pos.x, pos.z);
            if tag.get("starts").and_then(composter_nbt::Tag::as_compound).is_some_and(|s| !s.is_empty())
                || tag.get("References").and_then(composter_nbt::Tag::as_compound).is_some_and(|s| !s.is_empty())
            {
                chunk.structures = Some(tag);
            }
        }
        chunk.generated_entities = entities;
        for ((x, y, z), nbt) in block_entities {
            {
                // Build the runtime block entity from the NBT the way a region file load does (chests keep
                // their items and loot table, trial spawners, vaults, pots, hoppers, spawners, ...), so a fresh
                // chunk behaves and is saved like a reloaded one.
                let state = chunk.get_block((x & 15) as usize, y, (z & 15) as usize);
                if let Some(mut entity) = composter_anvil::block_entity_from_nbt(state, &nbt) {
                    if let composter_world::BlockEntity::Spawner(spawner) = &mut entity
                        && nbt.get("SpawnPotentials").is_none()
                    {
                        // `BaseSpawner.setEntityId` (the placed spawner, not a load) leaves the list empty.
                        spawner.spawn_potentials.clear();
                    }
                    chunk.set_block_entity(composter_world::BlockPos::new(x, y, z), Some(entity));
                }
            }
            chunk.generated_block_entities.push(nbt);
        }
        chunk
    }
}

#[cfg(test)]
mod structure_switch_tests {
    use super::VanillaGenerator;
    use composter_world::ChunkGenerator;

    #[test]
    fn without_structures_nothing_is_located_or_started() {
        let g = VanillaGenerator::new("overworld", 5).without_structures();
        assert!(!ChunkGenerator::has_structures(&g));
        assert!(ChunkGenerator::structure_starts(&g, 0, 0).is_empty());
        assert!(ChunkGenerator::locate_structure(&g, "minecraft:village_plains", 0, 0, 50).is_none());
    }
}

#[cfg(test)]
mod fall_tests {
    use super::fall_free;
    use crate::vanilla::structure::place::is_fallable;

    fn st(name: &str) -> u16 {
        composter_data::blocks::default_state(name).unwrap().0 as u16
    }

    #[test]
    fn falling_blocks_and_the_cells_they_fall_through() {
        for b in ["minecraft:gravel", "minecraft:sand", "minecraft:suspicious_gravel", "minecraft:suspicious_sand", "minecraft:red_concrete_powder"] {
            assert!(is_fallable(st(b)), "{b}");
        }
        for b in ["minecraft:stone", "minecraft:water", "minecraft:pointed_dripstone", "minecraft:scaffolding"] {
            assert!(!is_fallable(st(b)), "{b}");
        }
        // `FallingBlock.isFree`: air, fire, liquids and replaceable blocks.
        for b in ["minecraft:air", "minecraft:cave_air", "minecraft:water", "minecraft:lava", "minecraft:seagrass", "minecraft:fire"] {
            assert!(fall_free(st(b)), "{b}");
        }
        for b in ["minecraft:gravel", "minecraft:stone", "minecraft:kelp", "minecraft:mossy_stone_bricks"] {
            assert!(!fall_free(st(b)), "{b}");
        }
    }
}

#[cfg(test)]
mod mushroom_tests {
    use super::mushroom_survives;
    use crate::vanilla::feature::bu::st;

    #[test]
    fn overworld_mushroom_checks_side_light_and_canopy_depth() {
        let survives = |roof: u16, layers: i32, opening: Option<i32>| {
            let dirt = st("dirt");
            mushroom_survives((15, 64, -1), Some(320), |(x, y, _)| {
                if y < 64 {
                    dirt
                } else if (65..65 + layers).contains(&y) && Some(x - 15) != opening {
                    roof
                } else {
                    0
                }
            })
        };
        let (stone, leaves) = (st("stone"), st("oak_leaves"));
        assert!(!survives(stone, 0, None)); // direct sky
        assert!(survives(stone, 1, None)); // solid roof
        assert!(!survives(stone, 1, Some(2))); // sideways light 13 across a chunk boundary
        assert!(survives(stone, 1, Some(3))); // sideways light 12
        assert!(!survives(leaves, 1, None)); // 15 through leaves, then air: 13
        assert!(survives(leaves, 2, None));
    }

    #[test]
    fn nether_mushroom_rechecks_support_and_block_light_after_decoration() {
        let survives = |floor, mid, source| {
            let (floor, mid, source) = (st(floor), st(mid), st(source));
            mushroom_survives((-1, 76, 0), None, |p| match p {
                (-1, 75, 0) => floor,
                (0, 76, 0) => mid,
                (0, 75, 0) => source,
                _ => 0,
            })
        };
        assert!(!survives("blackstone", "air", "lava")); // 15 - 2 = 13
        assert!(survives("basalt", "air", "torch")); // 14 - 2 = 12
        assert!(survives("basalt", "basalt", "lava"));
        assert!(!survives("basalt", "torch", "air"));
        assert!(!survives("air", "air", "air"));
        assert!(survives("crimson_nylium", "glowstone", "lava"));
    }
}

#[cfg(test)]
mod aquifer_contact_tests {
    use super::{ProtoChunk, Region, VanillaGenerator, settle_aquifer_contact};
    use crate::vanilla::feature::bu::{int_prop, st};

    #[test]
    fn falling_water_hardens_only_notified_lava_touching_water() {
        let g = VanillaGenerator::new("overworld", 42);
        let lookup = g.lookup_for(0, 0);
        let terrain = ProtoChunk::new(0, 0, 0, 16, 0);
        let mut r = Region::new(vec![&terrain; 9], 0, 0, &lookup);
        let (water, lava, obsidian) = (st("water"), st("lava"), st("obsidian"));
        // The contact at the edge notifies lava below and across the edge.
        // Its neighbour has water above, so the chain can continue one step.
        for x in 15..=19 {
            r.set(x, 5, 4, lava);
        }
        r.set(15, 6, 4, water);
        r.set(15, 4, 4, lava);
        r.set(17, 6, 4, water);
        r.set(18, 4, 4, water);
        r.set(19, 6, 4, water);
        settle_aquifer_contact(&mut r, (15, 5, 4));
        assert_eq!(int_prop(r.get(15, 5, 4), "level"), Some(8));
        assert_eq!(r.get(15, 4, 4), obsidian);
        assert_eq!(r.get(16, 5, 4), obsidian);
        assert_eq!(r.get(17, 5, 4), obsidian);
        assert_eq!(r.get(18, 5, 4), lava, "water below cannot harden lava");
        assert_eq!(r.get(19, 5, 4), lava, "no notification across the gap");
        let count = r.writes.len();
        settle_aquifer_contact(&mut r, (17, 5, 4));
        assert_eq!(r.writes.len(), count, "a stale mark cannot replace obsidian");
        r.set(19, 6, 4, st("stone"));
        settle_aquifer_contact(&mut r, (19, 5, 4));
        assert_eq!(r.get(19, 5, 4), lava, "the water source was removed");
    }
}

//! The structure side of [`VanillaGenerator`]: start lookup per structure set, placing the
//! pieces that touch a chunk, `locate`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use composter_world::{BlockState, Dimension, StructureWrite, StructureHooks, StructureSite};

use super::bbox::BoundingBox;
use super::nbt;
use super::pieces::{self, Post};
use super::start::{PieceData, StructureStart, TKind};
use crate::vanilla::biome::BiomeContext;
use crate::vanilla::data::WorldgenData;
use crate::vanilla::feature::{DecoRandom, Region, Tags};
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{RandomSource, WorldgenRandom};

type StartKey = (usize, i32, i32);
type Edit = ((i32, i32, i32), u16, u16);
struct PlacementEdits {
    blocks: Vec<Edit>,
    entities: Vec<EntityEdit>,
    additions: Vec<composter_world::TemplateMob>,
    tiles: Vec<TileEdit>,
    biomes: Vec<(usize, u16, u16)>,
}

/// The world origin of a 4x4x4 cell in the central column.
pub(super) fn quart_origin(cx: i32, cz: i32, min_y: i32, i: usize) -> (i32, i32, i32) {
    (cx * 16 + (i as i32 & 3) * 4,
     min_y + (i >> 4) as i32 * 4,
     cz * 16 + ((i >> 2) as i32 & 3) * 4)
}

fn stored_biome(region: &Region, world: Option<&dyn composter_world::PlaceWorld>, i: usize) -> u16 {
    if let Some(&id) = region.biome_edits.get(&i) {
        return id;
    }
    let (x, y, z) = quart_origin(region.cx, region.cz, region.min_y, i);
    match world {
        Some(live) => live.biome(x, y, z).and_then(crate::vanilla::biome::biome_id).unwrap_or(u16::MAX),
        None => region.biomes.noise_biome(x >> 2, y >> 2, z >> 2),
    }
}

struct TileEdit {
    pos: (i32, i32, i32),
    original: Option<composter_nbt::Compound>,
    replacement: composter_nbt::Compound,
}

fn tile_offset((x, y, z): (i32, i32, i32), chunk: (i32, i32), min_y: i32, height: i32) -> Option<usize> {
    if (x >> 4, z >> 4) != chunk || !(min_y..min_y + height).contains(&y) {
        return None;
    }
    Some((((y - min_y) * 16 + (z & 15)) * 16 + (x & 15)) as usize)
}

// Indices refer to this placement only. Two candidates with identical NBT
// must not both disappear when a transformer rejects just one of them.
struct EntityEdit {
    index: usize,
    original: composter_nbt::Compound,
    replacement: Option<composter_nbt::Compound>,
}

fn entity_edits(
    original: &[composter_nbt::Compound],
    proposed: Vec<composter_nbt::Compound>,
    rejected: &[usize],
    chunk: (i32, i32),
    min_y: i32,
    height: i32,
) -> Vec<EntityEdit> {
    use composter_nbt::Tag;
    original.iter().zip(proposed).enumerate().filter_map(|(index, (before, after))| {
        let reject = rejected.contains(&index);
        if !reject && *before == after {
            return None;
        }
        let Tag::List(pos) = before.get("Pos")? else { return None };
        let [Tag::Double(x), Tag::Double(y), Tag::Double(z)] = pos.as_slice() else { return None };
        if x.floor().div_euclid(16.0) != f64::from(chunk.0)
            || z.floor().div_euclid(16.0) != f64::from(chunk.1)
            || !(f64::from(min_y)..f64::from(min_y) + f64::from(height)).contains(y)
            || (!reject && ["id", "UUID", "Pos", "Passengers"].iter()
                .any(|field| before.get(field) != after.get(field)))
        {
            return None;
        }
        Some(EntityEdit { index, original: before.clone(), replacement: (!reject).then_some(after) })
    }).collect()
}

fn replay_entities(entities: &mut Vec<composter_nbt::Compound>, first: usize, edits: &[EntityEdit]) {
    for edit in edits.iter().rev() {
        let index = first + edit.index;
        if entities.get(index) != Some(&edit.original) {
            continue;
        }
        if let Some(updated) = &edit.replacement {
            entities[index] = updated.clone();
        } else {
            entities.remove(index);
        }
    }
}
type ChunkEdits = Arc<OnceLock<PlacementEdits>>;

/// A transient start cache may be evicted at any time. Persist vetoes for this generator
/// so adjacent chunks and /locate cannot resurrect part of a cancelled structure.
pub(crate) struct StructureGate {
    dimension: Dimension,
    hooks: Arc<dyn StructureHooks>,
    decisions: Mutex<HashMap<StartKey, Arc<OnceLock<bool>>>>,
    placements: Mutex<HashMap<(StartKey, i32, i32), ChunkEdits>>,
}

impl StructureGate {
    pub(crate) fn new(dimension: Dimension, hooks: Arc<dyn StructureHooks>) -> Self {
        Self {
            dimension,
            hooks,
            decisions: Mutex::new(HashMap::new()),
            placements: Mutex::new(HashMap::new()),
        }
    }

    /// Neighbour probes repeat decoration. Share the event across concurrent probes and
    /// replay only the plugin's edits, never the terrain or the rest of the placement.
    pub(super) fn transform(
        &self, start: &StructureStart, region: &mut Region, first: (usize, usize),
        world: Option<&dyn composter_world::PlaceWorld>,
    ) {
        let command = world.is_some();
        if start.id.is_empty() || !self.hooks.observes_generation() {
            return;
        }
        let Some(bb) = start.bounding_box() else { return };
        let key = ((start.structure, start.chunk.0, start.chunk.1), region.cx, region.cz);
        let edits: ChunkEdits = if command {
            // Repeated /place requests are independent even in the same chunk.
            Arc::default()
        } else {
            let mut placements = self.placements.lock().unwrap();
            if placements.len() >= 512 {
                placements.retain(|_, entry| Arc::strong_count(entry) > 1);
            }
            placements.entry(key).or_default().clone()
        };
        let changes = edits.get_or_init(|| {
            let mut blocks: Vec<StructureWrite> = Vec::new();
            let mut indices = HashMap::new();
            for &(pos, previous, state) in &region.writes[first.0..] {
                // Some placement helpers touch the neighbourhood. The zero-buffer
                // region is never authorized to change another chunk's writes.
                if (pos.0 >> 4, pos.2 >> 4) != (region.cx, region.cz) {
                    continue;
                }
                let index = *indices.entry(pos).or_insert_with(|| {
                    blocks.push(StructureWrite { pos, previous, state });
                    blocks.len() - 1
                });
                blocks[index].state = state;
            }
            let site = StructureSite {
                dimension: self.dimension,
                id: &start.id,
                chunk: (region.cx, region.cz),
                bounds: [bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z],
            };
            let entities = &region.entities[first.1..];
            // Dispatch over detached data, not a live region or a cache guard. Extra edits
            // are represented by indices into this chunk alone: no plugin-provided coordinates.
            let before = region.structure_snapshot(&blocks);
            let mut after = before.clone();
            let mut tile_snapshot = region.block_entities.iter().filter_map(|(&pos, nbt)| {
                let index = tile_offset(pos, site.chunk, region.min_y, region.height)?;
                Some((index, nbt.clone()))
            }).collect();
            let biome_names = crate::vanilla::biome::biome_names();
            let original: Vec<_> = (0..before.len() / 64)
                .map(|i| stored_biome(region, world, i))
                .collect();
            let mut biomes = original.clone();
            let mut additions = Vec::new();
            let snapshot = composter_world::StructureRegion {
                additions: &mut additions,
                min_y: region.min_y, states: &mut after, tiles: &mut tile_snapshot,
                biomes: &mut biomes, biome_names,
            };
            let mut proposed = entities.to_vec();
            let rejected = self.hooks.transform(site, command, &mut blocks, &mut proposed, snapshot);
            let entities = entity_edits(entities, proposed, &rejected, site.chunk, region.min_y, region.height);
            let mut blocks: Vec<_> = blocks.into_iter().enumerate().filter_map(|(i, block)| {
                let (x, y, z) = block.pos;
                let proposed = region.get(x, y, z);
                (indices.get(&block.pos) == Some(&i) && proposed != block.state
                    && u32::from(block.state) < composter_data::blocks::STATE_COUNT)
                    .then_some((block.pos, proposed, block.state))
            }).collect();
            for (index, (old, new)) in before.into_iter().zip(after).enumerate() {
                if old == new || u32::from(new) >= composter_data::blocks::STATE_COUNT {
                    continue;
                }
                let pos = (region.cx * 16 + (index & 15) as i32,
                           region.min_y + (index >> 8) as i32,
                           region.cz * 16 + ((index >> 4) & 15) as i32);
                if !indices.contains_key(&pos) {
                    blocks.push((pos, old, new));
                }
            }
            let tiles = tile_snapshot.into_iter().filter_map(|(index, replacement)| {
                if index >= region.height as usize * 256 {
                    return None;
                }
                let pos = (region.cx * 16 + (index & 15) as i32,
                           region.min_y + (index >> 8) as i32,
                           region.cz * 16 + ((index >> 4) & 15) as i32);
                let original = region.block_entities.get(&pos);
                (original != Some(&replacement)).then(|| TileEdit { pos, original: original.cloned(), replacement })
            }).collect();
            let biomes = original.into_iter().zip(biomes).enumerate().filter_map(|(i, (old, new))| {
                (old != new && usize::from(new) < biome_names.len()).then_some((i, old, new))
            }).collect();
            PlacementEdits { blocks, entities, tiles, biomes, additions }
        });
        for &(i, old, new) in &changes.biomes {
            if i < region.height as usize * 4 && stored_biome(region, world, i) == old {
                region.biome_edits.insert(i, new);
            }
        }
        replay_entities(&mut region.entities, first.1, &changes.entities);
        // Cached decisions replay only inside the original target. A command receives
        // fresh live UUIDs in the core; natural generation uses the deterministic stream.
        for mob in changes.additions.iter().take(composter_world::TemplateMob::LIMIT) {
            let at = mob.at();
            if (at.x >> 4, at.z >> 4) != (region.cx, region.cz)
                || !(region.min_y..region.min_y + region.height).contains(&at.y)
            {
                continue;
            }
            if command {
                region.command_mobs.push(mob.clone());
            } else {
                let mut raw = mob.data().clone();
                super::entities::assign_uuid(region, &mut raw);
                super::entities::add_fresh(region, raw);
            }
        }
        // Match the pre-edit tile before a material change can remove it.
        let tiles: Vec<_> = changes.tiles.iter()
            .filter(|edit| region.block_entities.get(&edit.pos) == edit.original.as_ref())
            .collect();
        for &(pos @ (x, y, z), original, replacement) in &changes.blocks {
            if region.get(x, y, z) == original && region.set(x, y, z, replacement)
                && composter_data::blocks::block_id(BlockState(original.into()))
                    != composter_data::blocks::block_id(BlockState(replacement.into()))
            {
                // Do not attach a chest, spawner etc. to the replacing material.
                region.block_entities.remove(&pos);
            }
        }
        for edit in tiles {
            let (x, y, z) = edit.pos;
            let Some(id) = edit.replacement.get_str("id") else { continue };
            let actual = composter_data::blocks::block_entity_type(BlockState(region.get(x, y, z).into()));
            if actual != Some(id) || !matches!(id, "minecraft:chest" | "minecraft:trapped_chest" | "minecraft:barrel") {
                continue;
            }
            let mut tile = edit.replacement.clone();
            tile.insert("x", x);
            tile.insert("y", y);
            tile.insert("z", z);
            region.block_entities.insert(edit.pos, tile);
        }
    }

    fn allows(&self, start: &StructureStart, bb: BoundingBox) -> bool {
        let key = (start.structure, start.chunk.0, start.chunk.1);
        let decision = {
            let mut decisions = self.decisions.lock().unwrap();
            if decisions.len() >= 16384 && decisions.len().is_multiple_of(1024) {
                decisions.retain(|_, d| Arc::strong_count(d) > 1 || d.get() != Some(&true));
            }
            decisions.entry(key).or_default().clone()
        };
        // Concurrent decoration requests share one verdict; no cache lock is held over JNI.
        *decision.get_or_init(|| self.hooks.allow_spawn(StructureSite {
            dimension: self.dimension, id: &start.id, chunk: start.chunk,
            bounds: [bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z],
        }))
    }
}

impl VanillaGenerator {
    /// The base noise column (stone / fluid / air) at `x, z`, cached.
    pub(crate) fn noise_column(&self, x: i32, z: i32) -> Arc<Vec<u16>> {
        if let Some(c) = self.columns_cache().get(&(x, z)) {
            return c.clone();
        }
        let col = Arc::new(crate::vanilla::chunk::base_column(&self.compiled, x, z));
        let mut m = self.columns_cache();
        if m.len() > 4096 {
            m.clear();
        }
        m.insert((x, z), col.clone());
        col
    }

    /// First available y of the worldgen heightmap of the generated terrain (`ProtoChunk`).
    pub(crate) fn terrain_height(&self, ocean_floor: bool, x: i32, z: i32) -> i32 {
        let p = self.terrain_pub(x >> 4, z >> 4);
        let i = ((z & 15) * 16 + (x & 15)) as usize;
        if ocean_floor { p.ocean_floor_wg[i] } else { p.world_surface_wg[i] }
    }

    fn ensure_rings(&self) {
        if let Some(m) = &self.structures {
            let mut ctx = BiomeContext::new();
            m.ensure_rings(&mut |qx, qy, qz| self.source.biome_at_quart(&mut ctx, qx, qy, qz));
        }
    }

    /// `createStructures` for one structure set at source chunk `(sx, sz)`.
    fn set_start(&self, set: usize, sx: i32, sz: i32) -> Option<Arc<StructureStart>> {
        if let Some(c) = self.set_starts.lock().unwrap().get(&(set, sx, sz)) {
            return c.clone();
        }
        let mgr = self.structures.as_ref()?;
        let s = &mgr.sets[set];
        let result = if !mgr.is_structure_chunk(set, sx, sz) {
            None
        } else if s.entries.len() == 1 {
            self.generate_start(s.entries[0].0, sx, sz)
        } else {
            let mut options: Vec<(usize, i32)> = s.entries.clone();
            let mut random = WorldgenRandom::new(0);
            random.set_large_feature_seed(mgr.seed, sx, sz);
            let mut total: i32 = options.iter().map(|o| o.1).sum();
            let mut found = None;
            while !options.is_empty() {
                let mut choice = random.next_int_bound(total);
                let mut index = 0;
                for o in &options {
                    choice -= o.1;
                    if choice < 0 {
                        break;
                    }
                    index += 1;
                }
                let selected = options[index];
                if let Some(start) = self.generate_start(selected.0, sx, sz) {
                    found = Some(start);
                    break;
                }
                options.remove(index);
                total -= selected.1;
            }
            found
        };
        let result = result.filter(|start| {
            let Some(gate) = self.structure_gate.get() else { return true };
            let Some(bb) = start.bounding_box() else { return true };
            let bb = if super::beard::Adaptation::parse(&mgr.structures[start.structure].adaptation)
                == super::beard::Adaptation::None { bb } else { bb.inflated(12) };
            gate.allows(start, bb)
        }).map(Arc::new);
        let mut m = self.set_starts.lock().unwrap();
        if m.len() > 8192 {
            m.clear();
        }
        m.insert((set, sx, sz), result.clone());
        result
    }

    /// Every start (with pieces) whose bounding box touches chunk `(cx, cz)`.
    pub fn starts_in_chunk(&self, cx: i32, cz: i32) -> Vec<Arc<StructureStart>> {
        self.referenced_starts(cx, cz, None)
    }

    /// A rotated piece can lie entirely outside the source chunk. Ownership
    /// determines which starts are saved; only intersections make references.
    fn referenced_starts(&self, cx: i32, cz: i32, mut owned: Option<&mut Vec<Arc<StructureStart>>>) -> Vec<Arc<StructureStart>> {
        let Some(mgr) = &self.structures else { return Vec::new() };
        self.ensure_rings();
        let mut out = Vec::new();
        for (set, sx, sz) in mgr.chunks_in_range(cx, cz, 8) {
            // `StructureStart.getBoundingBox` is `Structure.adjustBoundingBox(pieces)`: inflated by
            // 12 for structures with a terrain adaptation, so the chunks around them get the
            // reference (and the beardifier) too.
            let Some(st) = self.set_start(set, sx, sz) else { continue };
            if (sx, sz) == (cx, cz)
                && let Some(starts) = owned.as_deref_mut()
            {
                starts.push(st.clone());
            }
            let Some(mut bb) = st.bounding_box() else { continue };
            if super::beard::Adaptation::parse(&mgr.structures[st.structure].adaptation) != super::beard::Adaptation::None {
                bb = bb.inflated(12);
            }
            if bb.intersects_xz(cx * 16, cz * 16, cx * 16 + 15, cz * 16 + 15) {
                out.push(st);
            }
        }
        out
    }

    /// Every valid start whose source chunk lies in the window (pieces may be empty for
    /// structures whose pieces are not generated yet).
    pub fn starts_in_window(&self, x0: i32, z0: i32, x1: i32, z1: i32) -> Vec<Arc<StructureStart>> {
        let Some(mgr) = &self.structures else { return Vec::new() };
        self.ensure_rings();
        let (cx, cz) = ((x0 + x1) / 2, (z0 + z1) / 2);
        let radius = ((x1 - x0).max(z1 - z0) / 2) + 1;
        let mut out = Vec::new();
        for (set, sx, sz) in mgr.chunks_in_range(cx, cz, radius) {
            if (x0..=x1).contains(&sx) && (z0..=z1).contains(&sz)
                && let Some(st) = self.set_start(set, sx, sz)
            {
                out.push(st);
            }
        }
        out
    }

    /// The terrain adaptation density of the structures touching chunk `(cx, cz)`.
    pub(crate) fn beardifier(&self, cx: i32, cz: i32) -> Option<Arc<dyn crate::vanilla::density::BeardifierSource>> {
        let mgr = self.structures.as_ref()?;
        let starts = self.starts_in_chunk(cx, cz);
        if starts.is_empty() {
            return None;
        }
        let b = super::beard::Beardifier::for_chunk(cx, cz, &starts, &|i| super::beard::Adaptation::parse(&mgr.structures[i].adaptation))?;
        Some(Arc::new(b))
    }

    /// The Java `structures` NBT compound of a chunk.
    pub fn structures_nbt(&self, cx: i32, cz: i32) -> composter_nbt::Compound {
        let mut starts = Vec::new();
        let references = self.referenced_starts(cx, cz, Some(&mut starts));
        for start in &mut starts {
            for index in 0..start.pieces.len() {
                let piece = &start.pieces[index];
                let key = super::legacy::PieceKey { structure: start.structure, start: start.chunk, index };
                if matches!(
                    piece.ty,
                    super::buried::ID | super::scattered::DESERT_PYRAMID_ID | super::scattered::JUNGLE_TEMPLE_ID | super::scattered::SWAMP_HUT_ID
                ) {
                    let writes = self.decoration_writes(cx, cz, Self::decor_levels());
                    if let Some((_, placed)) = writes.scattered_pieces.iter().find(|(k, _)| *k == key) {
                        Arc::make_mut(start).pieces[index] = placed.clone();
                    }
                    continue;
                }
                if let PieceData::Legacy(l) = &piece.data
                    && let Some(placed) = l.placed_copy(self, key)
                {
                    Arc::make_mut(start).pieces[index].data = PieceData::Legacy(placed);
                    continue;
                }
                let PieceData::Template(t) = &piece.data else { continue };
                let first = match t.kind {
                    TKind::Igloo => {
                        // Only the bounding box moves. TPY remains the pre-placement origin.
                        let bb = piece.bb.moved(0, pieces::igloo_shift(self, t), 0);
                        Arc::make_mut(start).pieces[index].bb = bb;
                        continue;
                    }
                    TKind::OceanRuin { .. } => false,
                    TKind::Shipwreck { height_adjusted: false, .. } => true,
                    _ => continue,
                };
                let (x, z) = template_chunk(&piece.bb, first);
                let writes = self.decoration_writes(x, z, Self::decor_levels());
                let Some(&(_, y)) = writes.template_heights.iter().find(|(k, _)| *k == key) else { continue };
                // Only change the copy being saved. Terrain and /locate use the original
                // generation stub, which is shared with other chunks and worker threads.
                let piece = &mut Arc::make_mut(start).pieces[index];
                let PieceData::Template(t) = &mut piece.data else { unreachable!() };
                piece.bb = piece.bb.moved(0, y - t.pos.1, 0);
                t.pos.1 = y;
                if let TKind::Shipwreck { height_adjusted, .. } = &mut t.kind {
                    *height_adjusted = true;
                }
            }
        }
        // generate_decorated_full processes the nine sections around this
        // start. A distant throne or corridor has not been processed here.
        let clip = BoundingBox::new(
            (cx - 1) * 16, self.min_y(), (cz - 1) * 16,
            (cx + 2) * 16 - 1, self.min_y() + self.height() - 1, (cz + 2) * 16 - 1,
        );
        nbt::structures_with_references(cx, cz, &starts, &references, Some(&clip))
    }

    /// The structure step hook of the decoration loop: places the pieces of every start that
    /// touches chunk `(cx, cz)` for structures generated in `step`.
    pub(crate) fn place_structures(&self, step: usize, decoration_seed: i64, region: &mut Region, cx: i32, cz: i32, starts: &[Arc<StructureStart>]) {
        let Some(mgr) = &self.structures else { return };
        if starts.is_empty() {
            return;
        }
        let data = WorldgenData::embedded();
        let tags = Tags::new(data);
        // The per-step structure index is the position among every registered structure of the step.
        let mut index = 0;
        let mut random = DecoRandom::new();
        // `getWritableArea`: the chunk column over the whole build height.
        let chunk = BoundingBox::of_chunk(cx, cz, region.min_y, region.min_y + region.height - 1);
        for id in data.ids("structure") {
            let Some(j) = data.get("structure", &id) else { continue };
            let step_name = j["step"].as_str().unwrap_or("surface_structures");
            if super::placement::STEPS.iter().position(|s| *s == step_name) != Some(step) {
                continue;
            }
            random.set_feature_seed(decoration_seed, index, step as i32);
            index += 1;
            let Some(def) = mgr.structure_index(&id) else { continue };
            for start in reference_order(starts.iter().filter(|s| s.structure == def && !s.pieces.is_empty())) {
                let Some(first) = start.pieces.first() else { continue };
                let c = first.bb.center();
                let reference = (c.0, first.bb.min_y, c.2);
                let first_write = (region.writes.len(), region.entities.len());
                for (index, piece) in start.pieces.iter().enumerate() {
                    if !piece.bb.intersects(&chunk) {
                        continue;
                    }
                    let key = super::legacy::PieceKey { structure: def, start: start.chunk, index };
                    // A beached wreck draws its random offset only once. Reuse the first
                    // section's result in later chunks instead of splitting the hull at borders.
                    let mut shipwreck_y = None;
                    if let PieceData::Template(t) = &piece.data
                        && matches!(t.kind, TKind::Shipwreck { beached: true, height_adjusted: false })
                    {
                        let (x, z) = template_chunk(&piece.bb, true);
                        if (x, z) != (cx, cz) {
                            let first = self.decoration_writes(x, z, 0);
                            shipwreck_y = first.template_heights.iter().find(|(k, _)| *k == key).map(|&(_, y)| y);
                        }
                    }
                    let mut ctx = Post { region, tags: &tags, seed: mgr.seed, chunk, g: self, key, shipwreck_y, keep_jigsaws: false };
                    pieces::post_process(piece, &mut ctx, &mut random, reference);
                }
                if mgr.structures[def].ty == "woodland_mansion" {
                    super::mansion::after_place(region, chunk, start, region.min_y);
                } else if mgr.structures[def].ty == "desert_pyramid" {
                    super::scattered::desert_after_place(self, region, chunk, start, mgr.seed);
                }
                if let Some(gate) = self.structure_gate.get() {
                    gate.transform(start, region, first_write, None);
                }
            }
        }
    }

}

/// The order `StructureManager.startsForStructure` hands the starts of one structure to the
/// decoration step: the iteration order of the chunk's reference set, a fastutil `LongOpenHashSet`
/// filled by `ChunkGenerator.createReferences` with `ChunkPos.pack(x, z)` of the source chunks in
/// x-then-z order. All starts share one random source, so this order decides each start's draws.
fn reference_order<'s>(starts: impl Iterator<Item = &'s Arc<StructureStart>>) -> Vec<&'s Arc<StructureStart>> {
    let mut starts: Vec<_> = starts.collect();
    if starts.len() < 2 {
        return starts;
    }
    starts.sort_by_key(|s| s.chunk);
    let keys: Vec<i64> = starts.iter().map(|s| pack_chunk(s.chunk.0, s.chunk.1)).collect();
    let order = long_open_hash_set_order(&keys);
    order.into_iter().map(|k| starts[keys.iter().position(|&x| x == k).expect("key of a start")]).collect()
}

/// `ChunkPos.pack`.
fn pack_chunk(x: i32, z: i32) -> i64 {
    (i64::from(x) & 0xFFFF_FFFF) | ((i64::from(z) & 0xFFFF_FFFF) << 32)
}

/// `it.unimi.dsi.fastutil.HashCommon.mix(long)`.
fn fastutil_mix(x: i64) -> i64 {
    let h = x.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64);
    let h = h ^ ((h as u64) >> 32) as i64;
    h ^ ((h as u64) >> 16) as i64
}

/// The iteration order of a `new LongOpenHashSet()` (load factor 0.75, 32 slots, linear probing,
/// rehash on growth) after adding distinct `keys` in order: the null key (0) first, then the table
/// from the last slot down.
fn long_open_hash_set_order(keys: &[i64]) -> Vec<i64> {
    fn array_size(expected: usize) -> usize {
        ((expected as f64 / 0.75).ceil() as usize).next_power_of_two().max(2)
    }
    fn max_fill(n: usize) -> usize {
        ((n as f64 * 0.75).ceil() as usize).min(n - 1)
    }
    fn insert(table: &mut [i64], k: i64) {
        let mask = table.len() - 1;
        let mut pos = fastutil_mix(k) as usize & mask;
        while table[pos] != 0 {
            pos = (pos + 1) & mask;
        }
        table[pos] = k;
    }
    let mut table = vec![0i64; array_size(16)];
    let (mut size, mut has_null) = (0usize, false);
    for &k in keys {
        if k == 0 {
            has_null = true;
        } else {
            insert(&mut table, k);
        }
        size += 1;
        if size > max_fill(table.len()) {
            // `rehash` moves the keys from the last slot down into the new table.
            let mut next = vec![0i64; array_size(size + 1)];
            for &old in table.iter().rev().filter(|&&old| old != 0) {
                insert(&mut next, old);
            }
            table = next;
        }
    }
    let mut out = Vec::with_capacity(size);
    if has_null {
        out.push(0);
    }
    out.extend(table.iter().rev().copied().filter(|&k| k != 0));
    out
}

impl VanillaGenerator {
    /// Only consult the same Overworld decoration sections and levels as
    /// generate_decorated_full. A remote corridor has not been processed
    /// by this window; saving must not cause extra generation or callbacks.
    pub(crate) fn spider_placed_for_save(&self, key: super::legacy::PieceKey, bb: &BoundingBox) -> bool {
        let (cx, cz) = key.start;
        for z in (bb.min_z >> 4).max(cz - 1)..=(bb.max_z >> 4).min(cz + 1) {
            for x in (bb.min_x >> 4).max(cx - 1)..=(bb.max_x >> 4).min(cx + 1) {
                let level = if Self::order_key(x, z) < Self::order_key(cx, cz) {
                    Self::decor_levels().saturating_sub(1)
                } else {
                    Self::decor_levels()
                };
                if self.decoration_writes(x, z, level).placed_spiders.contains(&key) {
                    return true;
                }
            }
        }
        false
    }

    /// `hasPlacedSpider` of a mineshaft corridor as the chunks generated before `(cx, cz)` left it:
    /// true when a chunk the piece touches (`bb`) that comes earlier in the generation order placed
    /// the spawner. The earlier chunk is decorated (cached) to find out, because whether it placed it
    /// depends on the random draws of everything placed before in that chunk.
    pub(crate) fn spider_placed_before(&self, key: super::legacy::PieceKey, bb: &BoundingBox, cx: i32, cz: i32) -> bool {
        let me = Self::order_key(cx, cz);
        for pz in (bb.min_z >> 4)..=(bb.max_z >> 4) {
            for px in (bb.min_x >> 4)..=(bb.max_x >> 4) {
                if Self::order_key(px, pz) < me && self.decoration_writes(px, pz, 0).placed_spiders.contains(&key) {
                    return true;
                }
            }
        }
        false
    }

    /// `/locate structure`: `ChunkGenerator.findNearestMapStructure` for the single structure `structure`
    /// within `radius` (spacings for random-spread placements). See [`Self::locate_map_structure`].
    pub fn locate_structure(&self, structure: &str, bx: i32, bz: i32, radius: i32) -> Option<(i32, i32)> {
        let mgr = self.structures.as_ref()?;
        mgr.structure_index(structure)?;
        let id = structure.strip_prefix("minecraft:").unwrap_or(structure);
        self.locate_map_structure(id, bx, bz, radius, &mut |_, _, _| true).map(|(_, x, z)| (x, z))
    }

    /// The structure ids of a structure tag (`#minecraft:on_treasure_maps`) or the id itself.
    pub fn structures_of(&self, destination: &str) -> Vec<String> {
        fn collect(data: &WorldgenData, name: &str, out: &mut Vec<String>, depth: usize) {
            let name = name.strip_prefix("minecraft:").unwrap_or(name);
            let Some(v) = data.raw(&format!("tags/worldgen/structure/{name}")) else { return };
            if depth > 16 {
                return;
            }
            for e in v["values"].as_array().into_iter().flatten() {
                let Some(id) = e.as_str().or_else(|| e["id"].as_str()) else { continue };
                match id.strip_prefix('#') {
                    Some(inner) => collect(data, inner, out, depth + 1),
                    None => out.push(id.strip_prefix("minecraft:").unwrap_or(id).to_owned()),
                }
            }
        }
        match destination.strip_prefix('#') {
            Some(tag) => {
                let mut out = Vec::new();
                collect(WorldgenData::embedded(), tag, &mut out, 0);
                out
            }
            None => vec![destination.strip_prefix("minecraft:").unwrap_or(destination).to_owned()],
        }
    }

    /// `ChunkGenerator.findNearestMapStructure`: the nearest start of a structure of `destination`
    /// (id or `#tag`). Concentric rings are scanned in full first (the chunk of the ring whose centre
    /// is nearest that has a start). Random-spread placements follow in square rings of `radius`
    /// spacings around the chunk of `(bx, bz)`: each ring takes the first start found per placement
    /// (x outer, z inner), then the nearest of those, and the scan stops at the first ring with a hit.
    /// `accept(structure, x, z)` may refuse a start (the map's `skip_existing_chunks`).
    /// Returns the structure id and its locate position.
    pub fn locate_map_structure(
        &self,
        destination: &str,
        bx: i32,
        bz: i32,
        radius: i32,
        accept: &mut dyn FnMut(&str, i32, i32) -> bool,
    ) -> Option<(String, i32, i32)> {
        let mgr = self.structures.as_ref()?;
        let want: Vec<usize> = self
            .structures_of(destination)
            .iter()
            .filter_map(|id| mgr.structure_index(id))
            .collect();
        if want.is_empty() {
            return None;
        }
        self.ensure_rings();
        let (ccx, ccz) = (bx >> 4, bz >> 4);
        let dist2 = |x: i32, z: i32| i64::from(x - bx).pow(2) + i64::from(z - bz).pow(2);
        // `getStructureGeneratingAt`: the start of a wanted structure at this chunk, if accepted.
        let mut generating = |set: usize, sx: i32, sz: i32| -> Option<(String, i32, i32)> {
            let start = self.set_start(set, sx, sz)?;
            if !want.contains(&start.structure) {
                return None;
            }
            let off = mgr.sets[set].placement.locate_offset;
            let (px, pz) = (sx * 16 + off.0, sz * 16 + off.2);
            let id = mgr.structures[start.structure].id.strip_prefix("minecraft:").unwrap_or(&mgr.structures[start.structure].id).to_owned();
            accept(&id, px, pz).then_some((id, px, pz))
        };
        let mut nearest: Option<(i64, (String, i32, i32))> = None;
        let mut spread_sets = Vec::new();
        for (set, s) in mgr.sets.iter().enumerate() {
            if !s.entries.iter().any(|e| want.contains(&e.0)) {
                continue;
            }
            match &s.placement.kind {
                super::placement::Kind::Rings { .. } => {
                    // `getNearestGeneratedStructure(.., ConcentricRingsStructurePlacement)`: only a chunk whose
                    // centre (block 8, 8) is nearer than the best so far is examined.
                    let mut closest: Option<i64> = None;
                    let mut found = None;
                    for &(sx, sz) in mgr.ring_positions(set) {
                        let d = dist2(sx * 16 + 8, sz * 16 + 8);
                        if closest.is_none_or(|c| d < c)
                            && let Some(hit) = generating(set, sx, sz)
                        {
                            found = Some(hit);
                            closest = Some(d);
                        }
                    }
                    if let Some(hit) = found {
                        let d = dist2(hit.1, hit.2);
                        if nearest.as_ref().is_none_or(|n| d < n.0) {
                            nearest = Some((d, hit));
                        }
                    }
                }
                super::placement::Kind::Spread { spacing, .. } => spread_sets.push((set, *spacing)),
            }
        }
        for r in 0..=radius.max(0) {
            let mut found_any = false;
            for &(set, spacing) in &spread_sets {
                let mut first = None;
                'ring: for x in -r..=r {
                    for z in -r..=r {
                        if x.abs() != r && z.abs() != r {
                            continue;
                        }
                        let Some((sx, sz)) = super::placement::potential_chunk(
                            &mgr.sets[set].placement,
                            mgr.seed,
                            ccx + spacing * x,
                            ccz + spacing * z,
                        ) else {
                            continue;
                        };
                        if let Some(hit) = generating(set, sx, sz) {
                            first = Some(hit);
                            break 'ring;
                        }
                    }
                }
                if let Some(hit) = first {
                    found_any = true;
                    let d = dist2(hit.1, hit.2);
                    if nearest.as_ref().is_none_or(|n| d < n.0) {
                        nearest = Some((d, hit));
                    }
                }
            }
            if found_any {
                return nearest.map(|n| n.1);
            }
        }
        nearest.map(|n| n.1)
    }

    /// Structures located by tag / id for eye of ender etc. is built on [`Self::locate_structure`].
    pub fn has_structures(&self) -> bool {
        self.structures.is_some()
    }
}

/// Shipwrecks lock the first elevation; ocean ruins recompute it at every placement.
/// Break equal order keys by chunk coordinate to keep the dependency strictly acyclic.
fn template_chunk(bb: &BoundingBox, first: bool) -> (i32, i32) {
    let chunks = (bb.min_x >> 4..=bb.max_x >> 4)
        .flat_map(|x| (bb.min_z >> 4..=bb.max_z >> 4).map(move |z| (x, z)));
    let order = |&(x, z): &(i32, i32)| (VanillaGenerator::order_key(x, z), x, z);
    if first { chunks.min_by_key(order) } else { chunks.max_by_key(order) }.expect("nonempty piece box")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_edits_are_scoped_to_the_matching_placement_and_chunk() {
        use composter_nbt::{Compound, Tag};
        let spawn = |x, y| Compound::new()
            .with("id", "minecraft:cow")
            .with("Pos", Tag::List(vec![Tag::Double(x), Tag::Double(y), Tag::Double(32.5)]));
        let cow = spawn(-15.5, 64.0);
        let before = vec![
            cow.clone(), cow.clone(), cow.clone(), spawn(0.0, 65.0),
            spawn(-16.0, 320.0), spawn(-16.0, -64.0), cow.clone(),
        ];
        let mut after = before.clone();
        after[0].insert("CustomName", "Discard");
        after[1].insert("CustomName", "Keep");
        after[2].insert("id", "minecraft:fox");
        after[5].insert("Silent", Tag::Byte(1));
        after[6].insert("Pos", spawn(-9.0, 64.0).get("Pos").unwrap().clone());
        let edits = entity_edits(&before, after, &[0, 3, 4, 99], (-1, 2), -64, 384);
        assert_eq!(edits.len(), 3);
        for _ in 0..2 {
            let mut replay = vec![cow.clone()];
            replay.extend(before.clone());
            replay_entities(&mut replay, 1, &edits);
            assert_eq!(replay.len(), before.len());
            assert_eq!(replay[0], cow);
            assert_eq!(replay[1].get_str("CustomName"), Some("Keep"));
            assert_eq!(replay[2], cow);
            assert_eq!(replay[5].get("Silent"), Some(&Tag::Byte(1)));
            assert_eq!(replay[6], cow);
        }
        let mut changed = vec![spawn(-1.0, 61.0); before.len()];
        let original = changed.clone();
        replay_entities(&mut changed, 0, &edits);
        assert_eq!(changed, original, "do not replay on a different candidate");
    }


    /// Iteration orders printed by fastutil 8.5.18 (the official server's) for chunk keys added in
    /// x-then-z order, as `createReferences` adds them.
    #[test]
    fn reference_set_order_matches_fastutil() {
        let order = |chunks: &[(i32, i32)]| {
            let keys: Vec<i64> = chunks.iter().map(|c| pack_chunk(c.0, c.1)).collect();
            long_open_hash_set_order(&keys).into_iter().map(|k| (k as i32, (k >> 32) as i32)).collect::<Vec<_>>()
        };
        assert_eq!(order(&[(32, 29), (33, 24), (38, 28)]), [(33, 24), (38, 28), (32, 29)]);
        assert_eq!(order(&[(-1, 24), (0, 34), (1, 30), (1, 35)]), [(0, 34), (-1, 24), (1, 30), (1, 35)]);
        assert_eq!(order(&[(-3, 7), (0, 0), (5, 5)]), [(0, 0), (5, 5), (-3, 7)]);
        assert_eq!(
            order(&[(-5, -5), (-5, -4), (-4, -5), (3, 3), (3, 4), (4, 3), (4, 4), (10, -10)]),
            [(10, -10), (-5, -4), (3, 4), (-5, -5), (3, 3), (4, 3), (-4, -5), (4, 4)]
        );
    }
}

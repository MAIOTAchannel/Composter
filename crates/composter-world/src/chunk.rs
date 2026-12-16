use std::collections::BTreeMap;

use crate::section::{LIGHT_BYTES, LightArray, Section};
use crate::{BlockEntity, BlockPos, BlockState, ChunkPos, EntityRecord, Face};

/// Lowest block Y of the overworld (`dimension_type/overworld.json`: `min_y`).
pub const WORLD_MIN_Y: i32 = -64;
/// Overworld height in blocks (`height`).
pub const WORLD_HEIGHT: i32 = 384;
pub const MAX_SKY_LIGHT: u8 = 15;

const SECTION_COUNT: usize = (WORLD_HEIGHT / 16) as usize;

static DARK: LightArray = [0; LIGHT_BYTES];
static BRIGHT: LightArray = [0xFF; LIGHT_BYTES];

/// Which heightmap to read. Both are currently the same value; see [`Chunk::height`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeightmapKind {
    MotionBlocking,
    WorldSurface,
}

/// A scheduled block update in a storage snapshot. Delay is relative to the next
/// game tick, so time spent unloaded or offline does not advance a circuit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockTick {
    pub pos: BlockPos,
    pub block: &'static str,
    pub delay: i32,
    pub priority: i32,
    pub order: u64,
}

/// A native moving piston block entity at its destination. Runtime readers of the
/// chunk see the settled state, while Anvil stores the placeholder and this payload.
/// `step` is the saved previous progress (0, 1, 2 half-blocks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PistonMotion {
    pub pos: BlockPos,
    pub state: BlockState,
    pub facing: Face,
    pub extending: bool,
    pub source: bool,
    pub step: u8,
    /// Live half-step for clients displaying the active motion.
    pub current_step: u8,
    /// Piston base when known, including the owner of a branched payload.
    pub base: Option<BlockPos>,
    pub order: u64,
}

/// A 16x16 column of sections covering the overworld height range.
#[derive(Debug, Clone)]
pub struct Chunk {
    pub pos: ChunkPos,
    pub block_ticks: Vec<BlockTick>,
    pub moving_pistons: Vec<PistonMotion>,
    /// Entities stored for this chunk (the separate entity region file): the entities that are
    /// not live plus a snapshot of the live ones; the game keeps it equal to what is written.
    pub entities: Vec<EntityRecord>,
    /// The entity file of this chunk could not be read: it must not be overwritten.
    pub entities_unreadable: bool,
    min_y: i32,
    /// Bottom to top; `sections[0]` starts at [`Chunk::min_y`].
    pub sections: Vec<Section>,
    /// Height above `min_y` of the highest non-air block + 1 (0 for an empty column),
    /// indexed `z * 16 + x`.
    heights: [u16; 256],
    /// Keyed by world position; see [`Chunk::block_entity`].
    block_entities: BTreeMap<(i32, i32, i32), BlockEntity>,
    /// Set for a chunk the generator has just produced (not one read from storage); the game
    /// takes it once to run the chunk-generation animal spawn. Never stored.
    pub fresh: bool,
    /// The Java structures compound (starts / References) the generator produced, written
    /// when the chunk is saved.
    pub structures: Option<composter_nbt::Compound>,
    /// Raw block entity compounds the generator produced (structure chests with a LootTable
    /// ...); the chunk store writes them until a block entity of its own replaces them.
    pub generated_block_entities: Vec<composter_nbt::Compound>,
    /// Actual chest placements seen in adjacent FEATURES passes. Only the
    /// coordinate and a static loot table key survive; this is neither a
    /// tile of this chunk nor serialized as one.
    pub generated_structure_chests: Box<[(BlockPos, &'static str)]>,
    /// Entity compounds (vanilla entity NBT) the generator spawned (structure guardians, witches,
    /// ...). The game turns them into [`Chunk::entities`] once, right after generation.
    pub generated_entities: Vec<composter_nbt::Compound>,
}

impl Chunk {
    /// An empty (all air) overworld chunk (`-64..320`, 24 sections).
    /// Every section gets lit sky light (15 everywhere).
    pub fn new(pos: ChunkPos, biome: &str) -> Self {
        Self::new_in(pos, WORLD_MIN_Y, SECTION_COUNT, biome, true)
    }

    /// An empty (all air) chunk sized to `dimension`'s height range.
    /// Dimensions with sky light get lit sky light (15 everywhere); others start unlit (`None`).
    pub fn new_for_dimension(pos: ChunkPos, dimension: crate::Dimension, biome: &str) -> Self {
        let sections = (dimension.height() / 16) as usize;
        Self::new_in(
            pos,
            dimension.min_y(),
            sections,
            biome,
            dimension.has_skylight(),
        )
    }

    fn new_in(
        pos: ChunkPos,
        min_y: i32,
        section_count: usize,
        biome: &str,
        lit_sky: bool,
    ) -> Self {
        let sections = (0..section_count)
            .map(|_| {
                let mut s = Section::new(biome);
                if lit_sky {
                    s.sky_light = Some(Box::new(BRIGHT));
                }
                s
            })
            .collect();
        Self {
            pos,
            block_ticks: Vec::new(),
            moving_pistons: Vec::new(),
            entities: Vec::new(),
            entities_unreadable: false,
            min_y,
            sections,
            heights: [0; 256],
            block_entities: BTreeMap::new(),
            fresh: false,
            structures: None,
            generated_block_entities: Vec::new(),
            generated_structure_chests: Box::default(),
            generated_entities: Vec::new(),
        }
    }

    /// Assembles a chunk from complete sections (bottom to top), deriving the heightmap.
    /// With `compute_missing_sky_light`, sections whose `sky_light` is `None` get the
    /// per-column sky light this crate maintains (15 above the column's highest non-air
    /// block, 0 at and below it); sections that carry sky light always keep it. Returns
    /// `None` unless there are exactly as many sections as the world height needs.
    pub fn from_sections(
        pos: ChunkPos,
        sections: Vec<Section>,
        compute_missing_sky_light: bool,
    ) -> Option<Self> {
        if sections.len() != SECTION_COUNT {
            return None;
        }
        Self::from_sections_in(pos, WORLD_MIN_Y, sections, compute_missing_sky_light)
    }

    /// Assembles a chunk from complete sections (bottom to top) starting at `min_y`
    /// (must be a multiple of 16, with `1..=64` sections).
    pub fn from_sections_in(
        pos: ChunkPos,
        min_y: i32,
        sections: Vec<Section>,
        compute_missing_sky_light: bool,
    ) -> Option<Self> {
        if min_y.rem_euclid(16) != 0 || sections.is_empty() || sections.len() > 64 {
            return None;
        }
        let section_count = sections.len();
        let mut heights = [0u16; 256];
        for (col, height) in heights.iter_mut().enumerate() {
            let (x, z) = (col % 16, col / 16);
            'column: for (s, section) in sections.iter().enumerate().rev() {
                if section.is_empty() {
                    continue;
                }
                for ly in (0..16).rev() {
                    if !section.get_block(x, ly, z).is_air() {
                        *height = (s * 16 + ly) as u16 + 1;
                        break 'column;
                    }
                }
            }
        }
        let mut chunk = Self {
            pos,
            block_ticks: Vec::new(),
            moving_pistons: Vec::new(),
            entities: Vec::new(),
            entities_unreadable: false,
            min_y,
            sections,
            heights,
            block_entities: BTreeMap::new(),
            fresh: false,
            structures: None,
            generated_block_entities: Vec::new(),
            generated_structure_chests: Box::default(),
            generated_entities: Vec::new(),
        };
        for s in 0..section_count {
            if !compute_missing_sky_light || chunk.sections[s].sky_light.is_some() {
                continue;
            }
            let mut light = Box::new(DARK);
            for z in 0..16 {
                for x in 0..16 {
                    let height = usize::from(chunk.heights[z * 16 + x]);
                    for ly in 0..16 {
                        if s * 16 + ly >= height {
                            set_nibble(&mut light, Section::block_index(x, ly, z), MAX_SKY_LIGHT);
                        }
                    }
                }
            }
            chunk.sections[s].sky_light = Some(light);
        }
        Some(chunk)
    }

    pub fn min_y(&self) -> i32 {
        self.min_y
    }

    pub fn height_blocks(&self) -> i32 {
        (self.sections.len() * 16) as i32
    }

    pub(crate) fn locate(&self, x: usize, y: i32, z: usize) -> Option<(usize, usize)> {
        if x >= 16 || z >= 16 || !(self.min_y..self.min_y + self.height_blocks()).contains(&y) {
            return None;
        }
        let rel = (y - self.min_y) as usize;
        Some((rel / 16, rel % 16))
    }

    /// Block at local `x`/`z` (0..16) and world `y`. Out of range reads as air.
    pub fn get_block(&self, x: usize, y: i32, z: usize) -> BlockState {
        match self.locate(x, y, z) {
            Some((s, ly)) => self.sections[s].get_block(x, ly, z),
            None => BlockState::AIR,
        }
    }

    /// The block entity at a world position inside this chunk, if any.
    pub fn block_entity(&self, pos: BlockPos) -> Option<&BlockEntity> {
        self.block_entities.get(&(pos.x, pos.y, pos.z))
    }

    pub fn block_entity_mut(&mut self, pos: BlockPos) -> Option<&mut BlockEntity> {
        self.block_entities.get_mut(&(pos.x, pos.y, pos.z))
    }

    /// Sets or (with `None`) removes the block entity at a world position; returns the
    /// previous one. The caller keeps it consistent with the block state at that position.
    /// Positions outside this chunk are ignored.
    pub fn set_block_entity(
        &mut self,
        pos: BlockPos,
        entity: Option<BlockEntity>,
    ) -> Option<BlockEntity> {
        if pos.chunk() != self.pos {
            return None;
        }
        let key = (pos.x, pos.y, pos.z);
        match entity {
            Some(entity) => self.block_entities.insert(key, entity),
            None => self.block_entities.remove(&key),
        }
    }

    /// Every block entity of this chunk with its world position, in a stable order.
    pub fn block_entities(&self) -> impl Iterator<Item = (BlockPos, &BlockEntity)> {
        self.block_entities
            .iter()
            .map(|(&(x, y, z), entity)| (BlockPos::new(x, y, z), entity))
    }

    /// Sets a block and keeps heightmaps and sky light of the column in sync.
    /// Returns false (and does nothing) when the coordinates are outside the chunk.
    ///
    /// This uses the simple per-column sky light model. Worlds lit by the
    /// [`crate::light`] engine use [`Chunk::set_block_keep_light`] instead.
    pub fn set_block(&mut self, x: usize, y: i32, z: usize, state: BlockState) -> bool {
        let Some((old, new)) = self.set_block_heights(x, y, z, state) else {
            return false;
        };
        if new != old {
            self.relight_column(x, z, old.min(new), old.max(new));
        }
        true
    }

    /// Sets a block and keeps the heightmaps in sync but leaves every light array
    /// untouched; the [`crate::light`] engine updates light afterwards.
    /// Returns false (and does nothing) when the coordinates are outside the chunk.
    pub fn set_block_keep_light(&mut self, x: usize, y: i32, z: usize, state: BlockState) -> bool {
        self.set_block_heights(x, y, z, state).is_some()
    }

    /// Writes the block and updates the column height; returns the old and new height.
    fn set_block_heights(
        &mut self,
        x: usize,
        y: i32,
        z: usize,
        state: BlockState,
    ) -> Option<(u16, u16)> {
        let (s, ly) = self.locate(x, y, z)?;
        self.sections[s].set_block(x, ly, z, state);
        let col = z * 16 + x;
        let old = self.heights[col];
        let rel = (y - self.min_y) as u16;
        let new = if !state.is_air() && rel + 1 > old {
            rel + 1
        } else if state.is_air() && rel + 1 == old {
            self.scan_down(x, z, rel as usize)
        } else {
            old
        };
        self.heights[col] = new;
        Some((old, new))
    }

    /// Sets every block of the world-`y` layer.
    pub fn fill_layer(&mut self, y: i32, state: BlockState) {
        for z in 0..16 {
            for x in 0..16 {
                self.set_block(x, y, z, state);
            }
        }
    }

    /// Height of the column at local `x`/`z` above [`Chunk::min_y`]: the highest
    /// non-air block's relative Y + 1, or 0 for an empty column. This is also the
    /// value Java Edition puts on the wire.
    ///
    /// Approximation: `MOTION_BLOCKING` should ignore non-solid, non-fluid blocks and
    /// `WORLD_SURFACE` ignores only air; both are currently "highest non-air + 1"
    /// until block properties are available.
    pub fn height(&self, _kind: HeightmapKind, x: usize, z: usize) -> u16 {
        self.heights[z * 16 + x]
    }

    /// The whole heightmap, indexed `z * 16 + x`.
    pub fn heightmap(&self, kind: HeightmapKind) -> [u16; 256] {
        let _ = kind;
        self.heights
    }

    /// Sky light arrays for every light-carrying layer, bottom to top.
    ///
    /// Convention (same as Java Edition's light data): there are `sections.len() + 2`
    /// entries. Entry 0 is the layer below the world (all 0), entries `1..=n` are the
    /// chunk sections in order, and the last is the layer above the world (all 15,
    /// "the sky is lit"). Sections without computed light read as all 0.
    /// Per column, light is 15 strictly above the highest non-air block and 0 at or
    /// below it; there is no horizontal or diffuse propagation yet.
    pub fn sky_light_layers(&self) -> impl Iterator<Item = &LightArray> {
        std::iter::once(&DARK)
            .chain(
                self.sections
                    .iter()
                    .map(|s| s.sky_light.as_deref().unwrap_or(&DARK)),
            )
            .chain(std::iter::once(&BRIGHT))
    }

    /// Block light with the same layer convention; the outer layers are all 0 and
    /// sections without block light read as all 0.
    pub fn block_light_layers(&self) -> impl Iterator<Item = &LightArray> {
        std::iter::once(&DARK)
            .chain(
                self.sections
                    .iter()
                    .map(|s| s.block_light.as_deref().unwrap_or(&DARK)),
            )
            .chain(std::iter::once(&DARK))
    }

    /// Biome identifier at local `x`/`z` and world `y` (the 4x4x4 cell that contains it);
    /// `None` outside the world's height.
    pub fn biome_at(&self, x: usize, y: i32, z: usize) -> Option<&str> {
        let (s, ly) = self.locate(x, y, z)?;
        let i = Section::biome_index(x / 4, ly / 4, z / 4);
        Some(self.sections[s].biomes.get(i).as_str())
    }

    /// Sets the biome of the 4x4x4 cell that contains local `x`/`z` and world `y`; true when it
    /// changed.
    pub fn set_biome_at(&mut self, x: usize, y: i32, z: usize, biome: &str) -> bool {
        let Some((s, ly)) = self.locate(x, y, z) else {
            return false;
        };
        let i = Section::biome_index(x / 4, ly / 4, z / 4);
        if self.sections[s].biomes.get(i) == biome {
            return false;
        }
        self.sections[s].biomes.set(i, biome.to_owned());
        true
    }

    /// Sky light level of the block at local `x`/`z` and world `y`; the sky above the
    /// world is 15 and below it 0.
    pub fn sky_light(&self, x: usize, y: i32, z: usize) -> u8 {
        if x < 16 && z < 16 && y >= self.min_y + self.height_blocks() {
            return MAX_SKY_LIGHT;
        }
        match self.locate(x, y, z) {
            Some((s, ly)) => self.sections[s]
                .sky_light
                .as_deref()
                .map_or(0, |l| nibble(l, Section::block_index(x, ly, z))),
            None => 0,
        }
    }

    /// Block light level of the block at local `x`/`z` and world `y` (0 outside the
    /// world and in sections without block light).
    pub fn block_light(&self, x: usize, y: i32, z: usize) -> u8 {
        match self.locate(x, y, z) {
            Some((s, ly)) => self.sections[s]
                .block_light
                .as_deref()
                .map_or(0, |l| nibble(l, Section::block_index(x, ly, z))),
            None => 0,
        }
    }

    fn scan_down(&self, x: usize, z: usize, from_rel: usize) -> u16 {
        for rel in (0..from_rel).rev() {
            let (s, ly) = (rel / 16, rel % 16);
            if !self.sections[s].is_empty() && !self.sections[s].get_block(x, ly, z).is_air() {
                return rel as u16 + 1;
            }
        }
        0
    }

    /// Rewrites sky light for relative heights `lo..hi` of one column.
    fn relight_column(&mut self, x: usize, z: usize, lo: u16, hi: u16) {
        let height = self.heights[z * 16 + x];
        for rel in lo as usize..hi as usize {
            let (s, ly) = (rel / 16, rel % 16);
            let level = if rel as u16 >= height {
                MAX_SKY_LIGHT
            } else {
                0
            };
            let light = self.sections[s]
                .sky_light
                .get_or_insert_with(|| Box::new(DARK));
            set_nibble(light, Section::block_index(x, ly, z), level);
        }
    }
}



pub(crate) fn nibble(light: &LightArray, index: usize) -> u8 {
    let b = light[index / 2];
    if index.is_multiple_of(2) {
        b & 0xf
    } else {
        b >> 4
    }
}

pub(crate) fn set_nibble(light: &mut LightArray, index: usize, level: u8) {
    let b = &mut light[index / 2];
    *b = if index.is_multiple_of(2) {
        (*b & 0xf0) | level
    } else {
        (*b & 0x0f) | (level << 4)
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk() -> Chunk {
        Chunk::new(ChunkPos { x: 0, z: 0 }, "minecraft:plains")
    }

    #[test]
    fn dimensions() {
        let c = chunk();
        assert_eq!(
            (c.min_y(), c.height_blocks(), c.sections.len()),
            (-64, 384, 24)
        );
        assert_eq!(c.sky_light_layers().count(), 26);
    }

    #[test]
    fn get_set_and_bounds() {
        let mut c = chunk();
        assert!(c.set_block(3, -64, 4, BlockState::BEDROCK));
        assert!(c.set_block(15, 319, 15, BlockState::DIRT));
        assert_eq!(c.get_block(3, -64, 4), BlockState::BEDROCK);
        assert_eq!(c.get_block(15, 319, 15), BlockState::DIRT);
        assert_eq!(c.get_block(0, 0, 0), BlockState::AIR);
        assert!(!c.set_block(16, 0, 0, BlockState::DIRT));
        assert!(!c.set_block(0, -65, 0, BlockState::DIRT));
        assert!(!c.set_block(0, 320, 0, BlockState::DIRT));
        assert_eq!(c.get_block(0, 320, 0), BlockState::AIR);
        assert_eq!(c.sections[0].non_air_count(), 1);
        assert_eq!(c.sections[23].non_air_count(), 1);
    }

    #[test]
    fn heightmap_follows_edits() {
        let mut c = chunk();
        assert_eq!(c.height(HeightmapKind::MotionBlocking, 2, 5), 0);
        c.set_block(2, 5, 5, BlockState::DIRT);
        assert_eq!(c.height(HeightmapKind::WorldSurface, 2, 5), 70);
        c.set_block(2, 20, 5, BlockState::DIRT);
        assert_eq!(c.height(HeightmapKind::MotionBlocking, 2, 5), 85);
        c.set_block(2, 20, 5, BlockState::AIR);
        assert_eq!(c.heightmap(HeightmapKind::MotionBlocking)[5 * 16 + 2], 70);
        c.set_block(2, 5, 5, BlockState::CAVE_AIR);
        assert_eq!(c.height(HeightmapKind::MotionBlocking, 2, 5), 0);
        assert_eq!(c.height(HeightmapKind::MotionBlocking, 3, 5), 0);
    }

    #[test]
    fn from_sections_matches_incremental_edits() {
        let mut a = chunk();
        a.set_block(2, 5, 7, BlockState::DIRT);
        a.set_block(2, 200, 7, BlockState::DIRT);
        a.set_block(9, -64, 1, BlockState::BEDROCK);
        let mut sections = a.sections.clone();
        for s in &mut sections {
            s.sky_light = None;
        }
        let b = Chunk::from_sections(a.pos, sections, true).unwrap();
        assert_eq!(
            a.heightmap(HeightmapKind::WorldSurface),
            b.heightmap(HeightmapKind::WorldSurface)
        );
        for y in -64..320 {
            for (x, z) in [(2, 7), (9, 1), (0, 0)] {
                assert_eq!(a.sky_light(x, y, z), b.sky_light(x, y, z), "{x} {y} {z}");
            }
        }
        assert!(Chunk::from_sections(a.pos, Vec::new(), true).is_none());
    }

    #[test]
    fn sky_light_per_column() {
        let mut c = chunk();
        // Empty world is fully lit.
        assert_eq!(c.sky_light(0, -64, 0), 15);
        assert_eq!(c.sky_light(0, 319, 0), 15);
        c.set_block(1, 0, 1, BlockState::DIRT);
        assert_eq!(c.sky_light(1, 1, 1), 15);
        assert_eq!(c.sky_light(1, 0, 1), 0);
        assert_eq!(c.sky_light(1, -64, 1), 0);
        // Neighbouring column is untouched.
        assert_eq!(c.sky_light(2, 0, 1), 15);
        assert_eq!(c.sky_light(1, 0, 2), 15);
        // Removing the block lights the column again.
        c.set_block(1, 0, 1, BlockState::AIR);
        assert_eq!(c.sky_light(1, 0, 1), 15);
        assert_eq!(c.sky_light(1, -64, 1), 15);
        // Outer layers.
        let layers: Vec<_> = c.sky_light_layers().collect();
        assert!(layers[0].iter().all(|&b| b == 0));
        assert!(layers[25].iter().all(|&b| b == 0xFF));
        assert_eq!(c.sky_light(0, 320, 0), 15);
    }

    #[test]
    fn dimension_chunks_16_and_24_sections_and_out_of_range_noop() {
        let mut nether = Chunk::new_for_dimension(
            ChunkPos { x: 1, z: -2 },
            crate::Dimension::Nether,
            "minecraft:nether_wastes",
        );
        assert_eq!((nether.min_y(), nether.height_blocks(), nether.sections.len()), (0, 256, 16));
        assert_eq!(nether.sky_light_layers().count(), 18);
        assert_eq!(nether.sky_light(0, 0, 0), 0);
        assert_eq!(nether.sky_light(0, 256, 0), 15);

        assert!(nether.set_block(0, 0, 0, BlockState::BEDROCK));
        assert!(nether.set_block(15, 255, 15, BlockState::DIRT));
        assert_eq!(nether.get_block(0, 0, 0), BlockState::BEDROCK);
        assert_eq!(nether.get_block(15, 255, 15), BlockState::DIRT);
        assert_eq!(nether.height(HeightmapKind::WorldSurface, 0, 0), 1);
        assert_eq!(nether.height(HeightmapKind::WorldSurface, 15, 15), 256);

        // Out-of-range writes leave the chunk unmodified.
        assert!(!nether.set_block(0, -1, 0, BlockState::DIRT));
        assert!(!nether.set_block(0, -64, 0, BlockState::DIRT));
        assert!(!nether.set_block(0, 256, 0, BlockState::DIRT));
        assert!(!nether.set_block(16, 10, 0, BlockState::DIRT));
        assert!(!nether.set_biome_at(0, -1, 0, "minecraft:plains"));
        assert!(!nether.set_biome_at(0, 256, 0, "minecraft:plains"));
        assert_eq!(nether.get_block(0, -1, 0), BlockState::AIR);
        assert_eq!(nether.get_block(0, 256, 0), BlockState::AIR);
        assert_eq!(nether.biome_at(0, -1, 0), None);
        assert_eq!(nether.biome_at(0, 256, 0), None);
        assert_eq!(nether.sky_light(0, -1, 0), 0);
        assert_eq!(nether.block_light(0, -1, 0), 0);
        assert_eq!(nether.block_light(0, 256, 0), 0);
        assert_eq!(nether.height(HeightmapKind::WorldSurface, 0, 0), 1);

        // from_sections_in validates min_y alignment and section count.
        assert!(Chunk::from_sections_in(nether.pos, 1, nether.sections.clone(), false).is_none());
        assert!(Chunk::from_sections_in(nether.pos, 0, Vec::new(), false).is_none());
        let rebuilt = Chunk::from_sections_in(nether.pos, 0, nether.sections.clone(), false).unwrap();
        assert_eq!(rebuilt.min_y(), 0);
        assert_eq!(rebuilt.height_blocks(), 256);
        assert_eq!(rebuilt.get_block(15, 255, 15), BlockState::DIRT);
        assert_eq!(rebuilt.height(HeightmapKind::WorldSurface, 15, 15), 256);

        // Overworld 24-section chunk.
        let overworld = Chunk::new_for_dimension(
            ChunkPos { x: 0, z: 0 },
            crate::Dimension::Overworld,
            "minecraft:plains",
        );
        assert_eq!((overworld.min_y(), overworld.height_blocks(), overworld.sections.len()), (-64, 384, 24));
        assert_eq!(overworld.sky_light(0, -64, 0), 15);
    }
}

use crate::{BlockState, Chunk, ChunkPos};

/// A dry-land column suggested as the world spawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnColumn {
    pub x: i32,
    pub z: i32,
    /// Y of the topmost solid block; a player stands at `surface_y + 1`, and the two
    /// blocks above `surface_y` are air.
    pub surface_y: i32,
}

/// A structure that starts in a chunk: its id, bounding box and the boxes of its pieces ([min x, y, z, max x, y, z]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructureStartInfo {
    pub id: String,
    pub bounds: [i32; 6],
    pub pieces: Vec<[i32; 6]>,
}

/// What `/place` asks a generator to put into the world.
#[derive(Debug, Clone, PartialEq)]
pub enum PlaceRequest {
    /// A configured feature, placed at the exact position (no placement modifiers).
    Feature { id: String },
    /// `JigsawPlacement.generateJigsaw`.
    Jigsaw { pool: String, target: String, max_depth: i32, keep_jigsaws: bool },
    /// `Structure.generate` for the chunk of the position, then placed over its bounding box.
    Structure { id: String },
    /// `StructureTemplate.placeInWorld`; `rotation` and `mirror` are the vanilla enum names
    /// (`CLOCKWISE_90`, `LEFT_RIGHT`, ...).
    Template { name: String, rotation: String, mirror: String, integrity: f32, seed: i32, strict: bool },
}

/// Why a [`PlaceRequest`] was not carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceError {
    /// The generator cannot place anything (flat and platform worlds, no vanilla data).
    Unsupported,
    /// The feature, pool, structure or template does not exist.
    Unknown(String),
    /// Nothing could be placed.
    Failed,
    /// A chunk the placement needs is not loaded.
    NotLoaded,
}

/// The blocks a `/place` works on, as the live world holds them.
pub trait PlaceWorld {
    fn is_loaded(&self, cx: i32, cz: i32) -> bool;
    /// The block state id at a position, `None` outside loaded chunks.
    fn block(&self, x: i32, y: i32, z: i32) -> Option<u32>;
    /// The stored quart biome at this block position, not a climate prediction.
    fn biome(&self, _x: i32, _y: i32, _z: i32) -> Option<&str> {
        None
    }
}

/// The blocks and block entities a `/place` wants written, last write per position.
#[derive(Debug, Clone, Default)]
pub struct PlaceOutput {
    pub blocks: Vec<((i32, i32, i32), u32)>,
    pub block_entities: Vec<((i32, i32, i32), composter_nbt::Compound)>,
    /// Changed 4x4x4 cells: block-aligned origin and registry key.
    pub biomes: Vec<((i32, i32, i32), String)>,
    /// Only nested template additions, not the generator's ordinary spawn candidates.
    pub template_mobs: Vec<crate::TemplateMob>,
}

/// A structure candidate, before it participates in terrain adaptation, placement or lookup.
/// Bounds are inclusive, and chunk is the candidate's origin, not the requesting neighbour.
#[derive(Debug, Clone, Copy)]
pub struct StructureSite<'a> {
    pub dimension: crate::Dimension,
    pub id: &'a str,
    pub chunk: (i32, i32),
    pub bounds: [i32; 6],
}

/// One final write from a structure; only the proposed state may be replaced by a transformer.
#[derive(Clone, Copy, Debug)]
pub struct StructureWrite {
    pub pos: (i32, i32, i32),
    pub previous: u16,
    pub state: u16,
}

/// The central 16x16 chunk before the current placement, indexed by
/// ((y - min_y) * 16 + local_z) * 16 + local_x. The slice excludes the neighbouring
/// generation buffer. Only non-placement edits are read here; for occupied positions
/// the hook writes the final state to the corresponding StructureWrite instead.
pub struct StructureRegion<'a> {
    pub min_y: i32,
    pub states: &'a mut [u16],
    /// Quart cells in Y,Z,X order, indexed into biome_names. Unavailable or
    /// unregistered live cells use u16::MAX; never synthesize a plains biome.
    pub biomes: &'a mut [u16],
    pub biome_names: &'a [String],
    /// New validated mobs, distinct from the mutable existing candidate slice.
    pub additions: &'a mut Vec<crate::TemplateMob>,
    /// Detached tile NBT keyed by the same bounded column offset as states.
    /// An update must still match the final block's tile type.
    pub tiles: &'a mut std::collections::BTreeMap<usize, composter_nbt::Compound>,
}

/// Installed after extension boot. Never access the tick-thread API from generator callbacks.
pub trait StructureHooks: Send + Sync {
    /// A veto suppresses the entire start, including its references in neighbouring chunks.
    fn allow_spawn(&self, site: StructureSite<'_>) -> bool;

    /// Avoid materializing a placement snapshot if no listener consumes one.
    fn observes_generation(&self) -> bool {
        false
    }

    /// The chunk is the placement chunk (not the start). The bounds cover the entire structure.
    /// Return indices of entities to suppress. The mutable entity slice is a detached
    /// snapshot, not a live world; suppression takes precedence over metadata changes.
    /// Never move or replace an entity, or change its identity or passenger tree.
    fn transform(
        &self,
        _site: StructureSite<'_>,
        _command: bool,
        _blocks: &mut [StructureWrite],
        _entities: &mut [composter_nbt::Compound],
        _region: StructureRegion<'_>,
    ) -> Vec<usize> {
        Vec::new()
    }
}

/// Produces the initial content of chunks that have never been generated.
/// Implementations are shared between worker threads, so generation must be a pure function of
/// the position (and the implementation's own fixed settings).
pub trait ChunkGenerator: Send + Sync {
    fn generate(&self, pos: ChunkPos) -> Chunk;

    /// Called once per world, after startup spawn probes and before serving generation requests.
    fn install_structure_hooks(&self, _dimension: crate::Dimension, _hooks: std::sync::Arc<dyn StructureHooks>) {}

    /// Sea level as a block Y coordinate.
    fn sea_level(&self) -> i32;

    /// Whether the world is superflat (the client uses it as a rendering hint).
    fn is_flat(&self) -> bool;

    /// A deterministic dry-land column near the origin to use as the world spawn, or
    /// `None` when the generator has no opinion (the caller keeps its configured spawn).
    /// May generate chunks internally, so call it once at startup.
    fn spawn_column(&self) -> Option<SpawnColumn> {
        None
    }

    /// Whether `/locate structure` can answer for this generator.
    fn has_structures(&self) -> bool {
        false
    }

    /// `/locate structure`: the block `(x, z)` of the nearest start of `structure`
    /// (`minecraft:village_plains`) within `radius` chunks of `(x, z)`.
    fn locate_structure(&self, _structure: &str, _x: i32, _z: i32, _radius: i32) -> Option<(i32, i32)> {
        None
    }

    /// The ids (`minecraft:village_plains`) of the structures that have a piece containing the
    /// block `(x, y, z)` (`StructureManager.getStructureWithPieceAt`).
    /// The structures that start in chunk (cx, cz) with their bounding boxes ([min x, y, z, max x, y, z]).
    fn structure_starts(&self, _cx: i32, _cz: i32) -> Vec<StructureStartInfo> {
        Vec::new()
    }

    fn structures_at(&self, _x: i32, _y: i32, _z: i32) -> Vec<String> {
        Vec::new()
    }

    /// `ChunkGenerator.findNearestMapStructure`: the nearest start of any structure of
    /// `destination` (a structure id or a `#tag`) around the block `(x, z)`, searched `radius`
    /// placement spacings out. `accept(structure, x, z)` filters the candidates (the map's
    /// `skip_existing_chunks`). Returns `(structure, x, z)` of the locate position.
    fn locate_map_structure(
        &self,
        _destination: &str,
        _x: i32,
        _z: i32,
        _radius: i32,
        _accept: &mut dyn FnMut(&str, i32, i32) -> bool,
    ) -> Option<(String, i32, i32)> {
        None
    }

    /// `/place`: computes the writes of `request` at `pos` against the live `world`. `seed` drives
    /// the random choices. The default places nothing.
    fn place(
        &self,
        _request: &PlaceRequest,
        _pos: (i32, i32, i32),
        _seed: i64,
        _world: &dyn PlaceWorld,
    ) -> Result<PlaceOutput, PlaceError> {
        Err(PlaceError::Unsupported)
    }

    /// Whether `structure` is a structure this generator knows.
    fn knows_structure(&self, _structure: &str) -> bool {
        false
    }

    /// The registry id of every structure the generator can place.
    fn structure_ids(&self) -> Vec<String> {
        Vec::new()
    }

    /// Whether `biome` is a biome this generator can answer for.
    fn knows_biome(&self, _biome: &str) -> bool {
        false
    }

    /// `/locate biome`: the nearest block `(x, y, z)` whose biome is `biome`, searched in
    /// expanding squares of `radius` blocks around `(x, y, z)`.
    fn locate_biome(&self, _biome: &str, _x: i32, _y: i32, _z: i32, _radius: i32) -> Option<(i32, i32, i32)> {
        None
    }

    /// The biome (`minecraft:plains`) at a block, when the generator knows its biomes.
    fn biome_name_at(&self, _x: i32, _y: i32, _z: i32) -> Option<String> {
        None
    }

    /// Every biome id the generator can answer for.
    fn biome_ids(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Bedrock at y=-64, dirt at -63 and -62, grass at -61, biome `minecraft:plains`.
#[derive(Debug, Default, Clone, Copy)]
pub struct FlatGenerator;

impl FlatGenerator {
    pub const BIOME: &'static str = "minecraft:plains";
    pub const SURFACE_Y: i32 = -61;
}

impl ChunkGenerator for FlatGenerator {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        let mut chunk = Chunk::new(pos, Self::BIOME);
        chunk.fill_layer(-64, BlockState::BEDROCK);
        chunk.fill_layer(-63, BlockState::DIRT);
        chunk.fill_layer(-62, BlockState::DIRT);
        chunk.fill_layer(Self::SURFACE_Y, BlockState::GRASS_BLOCK);
        chunk
    }

    /// `FlatLevelSource.getSeaLevel`.
    fn sea_level(&self) -> i32 {
        -63
    }

    fn is_flat(&self) -> bool {
        true
    }
}

/// A flat floor for the dimensions that have no real generator configured (embedding code and
/// tests): bedrock at `y = 0`, `filler` up to and including `floor_y`, biome `biome`.
#[derive(Debug, Clone)]
pub struct PlatformGenerator {
    pub biome: &'static str,
    pub filler: BlockState,
    pub floor_y: i32,
}

impl PlatformGenerator {
    /// A 32 block thick floor of dirt (stand at `y = 32`).
    pub fn nether() -> Self {
        Self {
            biome: "minecraft:nether_wastes",
            filler: BlockState::DIRT,
            floor_y: 31,
        }
    }

    /// The same floor in the End's biome.
    pub fn end() -> Self {
        Self {
            biome: "minecraft:the_end",
            filler: BlockState::DIRT,
            floor_y: 31,
        }
    }
}

impl ChunkGenerator for PlatformGenerator {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        let mut chunk = Chunk::new(pos, self.biome);
        chunk.fill_layer(0, BlockState::BEDROCK);
        for y in 1..=self.floor_y {
            chunk.fill_layer(y, self.filler);
        }
        chunk
    }

    fn sea_level(&self) -> i32 {
        self.floor_y
    }

    fn is_flat(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HeightmapKind;

    #[test]
    fn flat_layers() {
        let c = FlatGenerator.generate(ChunkPos { x: 3, z: -2 });
        assert_eq!(c.pos, ChunkPos { x: 3, z: -2 });
        for (y, expected) in [
            (-65, BlockState::AIR),
            (-64, BlockState::BEDROCK),
            (-63, BlockState::DIRT),
            (-62, BlockState::DIRT),
            (-61, BlockState::GRASS_BLOCK),
            (-60, BlockState::AIR),
        ] {
            assert_eq!(c.get_block(7, y, 9), expected, "y={y}");
        }
        assert_eq!(c.height(HeightmapKind::MotionBlocking, 0, 0), 4);
        assert_eq!(c.sky_light(0, -61, 0), 0);
        assert_eq!(c.sky_light(0, -60, 0), 15);
        assert_eq!(c.sections[0].non_air_count(), 256 * 4);
        assert_eq!(c.sections[1].non_air_count(), 0);
        assert_eq!(FlatGenerator.spawn_column(), None, "no opinion by default");
        assert_eq!(FlatGenerator.sea_level(), -63);
        assert!(FlatGenerator.is_flat());
        assert!(
            c.sections
                .iter()
                .all(|s| s.biomes.palette() == ["minecraft:plains"])
        );
    }
}

//! Edition-agnostic world storage. All block states are Java Edition 26.3 global state IDs.

mod block_entity;
mod chunk;
mod decoration;
pub use decoration::Decoration;
mod dimension;
mod effect;
pub mod end;
mod entity;
pub mod gamerules;
mod generator;
mod item;
pub mod light;
mod palette;
pub mod persist;
pub mod scoreboard;
mod section;
mod storage;
mod template_mob;
pub use template_mob::TemplateMob;
mod types;

pub use block_entity::{
    ContainerMetadata, BlockMirror, BlockRotation, Jigsaw, JigsawJoint, StructureBlock, StructureMode,
    Beacon, Beehive, BlockEntity, Brushable, CreakingHeart, BrewingStand, Campfire, ChiseledBookshelf, CommandBlock, Component,
    Conduit, Crafter, DYE_NAMES, DYE_TEXT_COLORS, DecoratedPot, EndGateway, Furnace, HiveBee, Jukebox, Lectern,
    Sign, SignText, SpawnPotential, Spawner, TrialSpawner, Vault, VAULT_MAX_REWARDED_PLAYERS,
};
pub use chunk::{
    BlockTick, Chunk, HeightmapKind, MAX_SKY_LIGHT, PistonMotion, WORLD_HEIGHT, WORLD_MIN_Y,
};
pub use dimension::{Dimension, valid_level_key};
pub use effect::{EffectInstance, INFINITE_DURATION};
pub use entity::{
    ArmorStandData, EntityCommon, EntityData, EntityRecord, HangingData, HangingKind, is_hanging_id, is_special_id, is_vehicle_id,
};
pub use generator::{
    ChunkGenerator, FlatGenerator, StructureStartInfo, PlaceError, PlaceOutput, PlaceRequest, PlaceWorld, PlatformGenerator,
    SpawnColumn, StructureHooks, StructureRegion, StructureSite, StructureWrite,
};
pub use item::{Enchantment, ItemDiskComponents, ItemMeta, ItemStack, NameComponent};
pub use light::{LightEngine, LightProps, LightWorld};
pub use palette::PalettedStorage;
pub use section::{LIGHT_BYTES, LightArray, Section};
pub use storage::{ChunkStorage, NullStorage, StorageError};
pub use types::{Difficulty, Face, GameMode, Position, Rotation};

/// Chunk column coordinates (block coordinate >> 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

/// Java Edition 26.3 global block state ID (see `reports/blocks.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BlockState(pub u32);

impl BlockState {
    /// Default state of `minecraft:air`.
    pub const AIR: BlockState = BlockState(0);
    /// Default state of `minecraft:void_air`.
    pub const VOID_AIR: BlockState = BlockState(18649);
    /// Default state of `minecraft:cave_air`.
    pub const CAVE_AIR: BlockState = BlockState(18650);
    /// Default state of `minecraft:bedrock`.
    pub const BEDROCK: BlockState = BlockState(88);
    /// Default state of `minecraft:dirt`.
    pub const DIRT: BlockState = BlockState(10);
    /// Default state of `minecraft:grass_block` (`snowy=false`).
    pub const GRASS_BLOCK: BlockState = BlockState(9);

    /// True for the three air blocks, which do not count as solid content.
    pub fn is_air(self) -> bool {
        self == Self::AIR || self == Self::VOID_AIR || self == Self::CAVE_AIR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks the hard-coded IDs against the reference report; skipped without it.
    #[test]
    fn block_constants_match_reference_report() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.reference/java-26.3/reports/blocks.json");
        let Ok(text) = std::fs::read_to_string(&path) else {
            eprintln!("skipped: {} not found", path.display());
            return;
        };
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        let default_id = |name: &str| -> u32 {
            json[name]["states"]
                .as_array()
                .unwrap_or_else(|| panic!("{name} missing"))
                .iter()
                .find(|s| s["default"].as_bool() == Some(true))
                .unwrap()["id"]
                .as_u64()
                .unwrap() as u32
        };
        for (name, state) in [
            ("minecraft:air", BlockState::AIR),
            ("minecraft:void_air", BlockState::VOID_AIR),
            ("minecraft:cave_air", BlockState::CAVE_AIR),
            ("minecraft:bedrock", BlockState::BEDROCK),
            ("minecraft:dirt", BlockState::DIRT),
            ("minecraft:grass_block", BlockState::GRASS_BLOCK),
        ] {
            assert_eq!(default_id(name), state.0, "{name}");
        }
    }
}

/// Block coordinates in the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    /// The chunk column containing this block.
    pub const fn chunk(self) -> ChunkPos {
        ChunkPos {
            x: self.x >> 4,
            z: self.z >> 4,
        }
    }
}

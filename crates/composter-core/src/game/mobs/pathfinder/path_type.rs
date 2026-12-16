//! `PathType`, `PathComputationType` and the block classification of `WalkNodeEvaluator`
//! (`getPathTypeFromState`, `BlockBehaviour.isPathfindable`).

use composter_data::{blocks, tags};
use composter_world::BlockState;

/// `net.minecraft.world.level.pathfinder.PathType` (declaration order = vanilla ids).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(in crate::game) enum PathType {
    Blocked,
    Open,
    Walkable,
    WalkableDoor,
    Trapdoor,
    PowderSnow,
    OnTopOfPowderSnow,
    Fence,
    Lava,
    Water,
    WaterBorder,
    Rail,
    UnpassableRail,
    FireInNeighbor,
    Fire,
    DamagingInNeighbor,
    Damaging,
    DoorOpen,
    DoorWoodClosed,
    DoorIronClosed,
    Breach,
    Leaves,
    StickyHoney,
    Cocoa,
    DamageCautious,
    OnTopOfTrapdoor,
    BigMobsCloseToDanger,
}

impl PathType {
    pub(in crate::game) const COUNT: usize = 27;

    /// `PathType.getMalus()`: the default cost penalty (`-1` is "never").
    pub(in crate::game) const fn malus(self) -> f32 {
        match self {
            PathType::Blocked
            | PathType::PowderSnow
            | PathType::Fence
            | PathType::Lava
            | PathType::UnpassableRail
            | PathType::Damaging
            | PathType::DoorWoodClosed
            | PathType::DoorIronClosed
            | PathType::Leaves => -1.0,
            PathType::Open
            | PathType::Walkable
            | PathType::WalkableDoor
            | PathType::Trapdoor
            | PathType::OnTopOfPowderSnow
            | PathType::Rail
            | PathType::DoorOpen
            | PathType::Cocoa
            | PathType::DamageCautious
            | PathType::OnTopOfTrapdoor => 0.0,
            PathType::Water
            | PathType::WaterBorder
            | PathType::FireInNeighbor
            | PathType::DamagingInNeighbor
            | PathType::StickyHoney => 8.0,
            PathType::Fire => 16.0,
            PathType::Breach | PathType::BigMobsCloseToDanger => 4.0,
        }
    }

    pub(in crate::game) const fn index(self) -> usize {
        self as usize
    }
}

/// `PathComputationType`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum Computation {
    Land,
    Water,
    Air,
}

fn property(state: BlockState, key: &str) -> Option<&'static str> {
    blocks::properties(state)
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

fn flag(state: BlockState, key: &str) -> bool {
    property(state, key) == Some("true")
}

fn is_class(state: BlockState, names: &[&str]) -> bool {
    blocks::classes(state).any(|class| names.contains(&class))
}

fn has_tag(state: BlockState, tag: &str) -> bool {
    tags::block_has_tag(state, tag)
}

fn is_water(state: BlockState) -> bool {
    blocks::fluid(state).is_some_and(|f| f.kind == blocks::FluidKind::Water)
}

fn is_lava(state: BlockState) -> bool {
    blocks::fluid(state).is_some_and(|f| f.kind == blocks::FluidKind::Lava)
}

/// Blocks whose `isPathfindable(LAND)` is `false` regardless of their shape.
const NEVER_LAND: &[&str] = &[
    "AbstractBedBlock",
    "BedBlock",
    "AbstractCauldronBlock",
    "AbstractSkullBlock",
    "AnvilBlock",
    "AzaleaBlock",
    "BambooStalkBlock",
    "BellBlock",
    "BrewingStandBlock",
    "CactusBlock",
    "CakeBlock",
    "CampfireBlock",
    "CandleCakeBlock",
    "ChainBlock",
    "ChestBlock",
    "ChorusPlantBlock",
    "CocoaBlock",
    "ComposterBlock",
    "ConduitBlock",
    "CrossCollisionBlock",
    "IronBarsBlock",
    "FenceBlock",
    "DecoratedPotBlock",
    "DragonEggBlock",
    "DriedGhastBlock",
    "EnchantingTableBlock",
    "EnderChestBlock",
    "EndPortalFrameBlock",
    "FarmlandBlock",
    "FlowerPotBlock",
    "GrindstoneBlock",
    "HeavyCoreBlock",
    "HopperBlock",
    "LanternBlock",
    "LecternBlock",
    "MudBlock",
    "DirtPathBlock",
    "PathBlock",
    "MovingPistonBlock",
    "PistonBaseBlock",
    "PistonHeadBlock",
    "RespawnAnchorBlock",
    "RodBlock",
    "SculkSensorBlock",
    "SeaPickleBlock",
    "ShelfMushroomBlock",
    "SnifferEggBlock",
    "SoulSandBlock",
    "SpeleothemBlock",
    "StairBlock",
    "StonecutterBlock",
    "WallBlock",
];

/// `BlockBehaviour.isPathfindable` with the per-block overrides of the reference.
pub(in crate::game) fn is_pathfindable(state: BlockState, kind: Computation) -> bool {
    // `LiquidBlock` answers "not lava" for every computation type.
    if is_class(state, &["LiquidBlock"]) {
        return !is_lava(state);
    }
    if blocks::name(state) == Some("minecraft:powder_snow") {
        return true;
    }
    if is_class(state, &["DoorBlock", "FenceGateBlock", "TrapDoorBlock"]) {
        return match kind {
            Computation::Land | Computation::Air => flag(state, "open"),
            Computation::Water => {
                is_class(state, &["TrapDoorBlock"]) && flag(state, "waterlogged")
            }
        };
    }
    if is_class(state, &["CopperGolemStatueBlock", "ShelfBlock", "SlabBlock"]) {
        return kind == Computation::Water && is_water(state);
    }
    if is_class(state, &["SnowLayerBlock"]) {
        let layers = property(state, "layers")
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(1);
        return kind == Computation::Land && layers < 5;
    }
    if kind == Computation::Air
        && is_class(state, &["VegetationBlock"])
        && !blocks::blocks_motion(state)
    {
        return true;
    }
    if is_class(state, NEVER_LAND) {
        return false;
    }
    match kind {
        Computation::Land | Computation::Air => !blocks::is_solid_full_cube(state),
        Computation::Water => is_water(state),
    }
}

/// `BlockBehaviour.isBurningBlock`.
fn is_burning(state: BlockState) -> bool {
    has_tag(state, "minecraft:fire")
        || is_lava(state)
        || blocks::name(state) == Some("minecraft:magma_block")
        || (has_tag(state, "minecraft:campfires") && flag(state, "lit"))
        || blocks::name(state) == Some("minecraft:lava_cauldron")
}

/// `WalkNodeEvaluator.getPathTypeFromState` for a loaded block.
pub(in crate::game) fn path_type_of_state(state: BlockState) -> PathType {
    if blocks::is_air(state) {
        return PathType::Open;
    }
    let name = blocks::name(state).unwrap_or("");
    if has_tag(state, "minecraft:trapdoors")
        || name == "minecraft:lily_pad"
        || name == "minecraft:big_dripleaf"
    {
        return PathType::Trapdoor;
    }
    match name {
        "minecraft:powder_snow" => return PathType::PowderSnow,
        "minecraft:cactus" | "minecraft:sweet_berry_bush" => return PathType::Damaging,
        "minecraft:honey_block" => return PathType::StickyHoney,
        "minecraft:cocoa" => return PathType::Cocoa,
        _ => {}
    }
    if name == "minecraft:wither_rose" || has_tag(state, "minecraft:speleothems") {
        return PathType::DamageCautious;
    }
    if is_lava(state) {
        return PathType::Lava;
    }
    if is_burning(state) {
        return PathType::Fire;
    }
    if is_class(state, &["DoorBlock"]) {
        return if flag(state, "open") {
            PathType::DoorOpen
        } else if name == "minecraft:iron_door" {
            PathType::DoorIronClosed
        } else {
            PathType::DoorWoodClosed
        };
    }
    if is_class(state, &["BaseRailBlock"]) {
        return PathType::Rail;
    }
    if is_class(state, &["LeavesBlock"]) {
        return PathType::Leaves;
    }
    if has_tag(state, "minecraft:fences")
        || has_tag(state, "minecraft:walls")
        || (is_class(state, &["FenceGateBlock"]) && !flag(state, "open"))
    {
        return PathType::Fence;
    }
    if !is_pathfindable(state, Computation::Land) {
        return PathType::Blocked;
    }
    if is_water(state) {
        PathType::Water
    } else {
        PathType::Open
    }
}

/// `VoxelShape.max(Y)` of the collision shape; `0` when it is empty.
pub(in crate::game) fn collision_top(state: BlockState) -> f64 {
    blocks::collision_boxes(state)
        .iter()
        .map(|b| b.max_y)
        .fold(0.0, f64::max)
}

//! Which random-tick behaviour a block has, from its Java class chain (`block_class.bin`).
//!
//! The vanilla server decides `isRandomlyTicking` per block class (and per state for a few of
//! them); this table is built once per block id so that [`super::randomly_ticks`] stays cheap
//! when the chunk cache classifies palette entries.
use std::sync::OnceLock;

use composter_data::blocks;
use composter_world::BlockState;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    /// Handled by name elsewhere (crops, farmland, lava, vines, copper...) or not ticking.
    Other,
    Leaves,
    Sapling,
    Propagule,
    Mushroom,
    Ice,
    SnowLayer,
    /// Grass block and mycelium (`SpreadingSnowyBlock`).
    Spreading,
    Nylium,
    Cactus,
    SugarCane,
    BambooStalk,
    BambooSapling,
    /// Kelp, twisting/weeping vines and cave vines heads (`GrowingPlantHeadBlock`).
    GrowingHead,
    Stem,
    NetherWart,
    Cocoa,
    SweetBerry,
    ChorusFlower,
    Budding,
    TurtleEgg,
    Pitcher,
    Torchflower,
}

fn classify(block: u16) -> Kind {
    let is = |class| blocks::block_is_a(block, class);
    let name = blocks::block_name(block).unwrap_or("");
    if is("MangrovePropaguleBlock") {
        Kind::Propagule
    } else if is("SaplingBlock") {
        Kind::Sapling
    } else if is("LeavesBlock") {
        Kind::Leaves
    } else if is("MushroomBlock") {
        Kind::Mushroom
    } else if name == "minecraft:ice" {
        Kind::Ice
    } else if name == "minecraft:snow" {
        Kind::SnowLayer
    } else if is("SpreadingSnowyBlock") {
        Kind::Spreading
    } else if is("NyliumBlock") {
        Kind::Nylium
    } else if is("CactusBlock") {
        Kind::Cactus
    } else if is("SugarCaneBlock") {
        Kind::SugarCane
    } else if is("BambooStalkBlock") {
        Kind::BambooStalk
    } else if is("BambooSaplingBlock") {
        Kind::BambooSapling
    } else if is("GrowingPlantHeadBlock") {
        Kind::GrowingHead
    } else if is("StemBlock") {
        Kind::Stem
    } else if is("NetherWartBlock") {
        Kind::NetherWart
    } else if is("CocoaBlock") {
        Kind::Cocoa
    } else if is("SweetBerryBushBlock") {
        Kind::SweetBerry
    } else if is("ChorusFlowerBlock") {
        Kind::ChorusFlower
    } else if is("BuddingAmethystBlock") {
        Kind::Budding
    } else if is("TurtleEggBlock") {
        Kind::TurtleEgg
    } else if is("PitcherCropBlock") {
        Kind::Pitcher
    } else if is("TorchflowerCropBlock") {
        Kind::Torchflower
    } else {
        Kind::Other
    }
}

fn table() -> &'static [Kind] {
    static TABLE: OnceLock<Vec<Kind>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (0..=u16::MAX)
            .map_while(|id| blocks::block_name(id).map(|_| classify(id)))
            .collect()
    })
}

pub(super) fn kind_of(state: BlockState) -> Kind {
    blocks::block_id(state)
        .and_then(|id| table().get(usize::from(id)))
        .copied()
        .unwrap_or(Kind::Other)
}

/// The integer property `key` of `state`, if it has one.
pub(super) fn int_prop(state: BlockState, key: &str) -> Option<i32> {
    blocks::properties(state)
        .find(|(name, _)| *name == key)
        .and_then(|(_, value)| value.parse().ok())
}

pub(super) fn flag_prop(state: BlockState, key: &str) -> bool {
    blocks::properties(state).any(|p| p == (key, "true"))
}

/// `state` with property `key` set to `value`; `None` when the block lacks the property or value.
pub(super) fn with_prop(state: BlockState, key: &str, value: &str) -> Option<BlockState> {
    let name = blocks::name(state)?;
    let mut all: Vec<(&str, &str)> = blocks::properties(state).collect();
    all.iter_mut().find(|(k, _)| *k == key)?.1 = value;
    blocks::state_from_properties(name, &all)
}

pub(super) fn with_int(state: BlockState, key: &str, value: i32) -> Option<BlockState> {
    with_prop(state, key, &value.to_string())
}

/// `isRandomlyTicking` of a block of this kind in this state.
pub(super) fn ticks(kind: Kind, state: BlockState) -> bool {
    match kind {
        Kind::Other => false,
        Kind::Leaves => {
            int_prop(state, "distance") == Some(7) && !flag_prop(state, "persistent")
        }
        Kind::BambooStalk => int_prop(state, "stage") == Some(0),
        Kind::ChorusFlower => int_prop(state, "age").is_some_and(|age| age < 5),
        Kind::Cocoa => int_prop(state, "age").is_some_and(|age| age < 2),
        Kind::NetherWart | Kind::SweetBerry => int_prop(state, "age").is_some_and(|age| age < 3),
        Kind::GrowingHead => int_prop(state, "age").is_some_and(|age| age < 25),
        Kind::Pitcher => {
            blocks::properties(state).any(|p| p == ("half", "lower"))
                && int_prop(state, "age").is_some_and(|age| age < 4)
        }
        Kind::Torchflower => int_prop(state, "age").is_some_and(|age| age < 1),
        _ => true,
    }
}

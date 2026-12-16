//! Composters (`ComposterBlock`) and the comparator signal of blocks whose output comes from
//! their state alone.
//!
//! A compostable item (see [`super::composter_table`]) adds one layer with its percent chance
//! (the first layer of an empty composter is certain). The item is used up either way, in
//! survival. The layer that makes level 7 schedules a tick 20 ticks ahead which turns it into
//! level 8 ("ready"); an empty-handed click on level 8 drops one bone meal and resets the level.
//! The comparator reads the level.

use composter_data::{blocks, items};
use composter_world::{BlockPos, BlockState};

use super::Game;
use super::blocks::ContainerFate;
use super::composter_table::COMPOSTABLES;
use crate::session::{Face, GameMode, Hand, ItemStack};

pub(super) const COMPOSTER: &str = "minecraft:composter";

pub(super) fn level_of(state: BlockState) -> Option<u8> {
    blocks::properties(state)
        .find(|(key, _)| *key == "level")
        .and_then(|(_, value)| value.parse().ok())
}

fn with_level(state: BlockState, level: u8) -> Option<BlockState> {
    blocks::state_from_properties(blocks::name(state)?, &[("level", &level.to_string())])
}

/// Percent chance that `item` adds a layer, if it is compostable.
pub(super) fn compost_chance(item: u32) -> Option<u32> {
    let name = items::name(item)?;
    COMPOSTABLES
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, chance)| *chance)
}

/// The redstone comparator signal a block gives from its state alone.
pub(super) fn state_signal(state: BlockState) -> Option<u8> {
    let name = blocks::name(state)?;
    let number = |key: &str| {
        blocks::properties(state)
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.parse::<u8>().ok())
    };
    match name {
        COMPOSTER => number("level"),
        // `BeehiveBlock.getAnalogOutputSignal`: the honey level (a bee nest or a beehive).
        "minecraft:beehive" | "minecraft:bee_nest" => number("honey_level"),
        "minecraft:cake" => number("bites").map(|bites| (7 - bites.min(7)) * 2),
        _ if blocks::classes(state).any(|class| class == "CandleCakeBlock") => Some(14),
        "minecraft:respawn_anchor" => number("charges").map(|c| [0, 3, 7, 11, 15][usize::from(c.min(4))]),
        "minecraft:end_portal_frame" => {
            let eye = blocks::properties(state).any(|p| p == ("eye", "true"));
            Some(if eye { 15 } else { 0 })
        }
        _ => None,
    }
}

impl Game {
    /// The same layer roll is used by players and the composter's top input slot.
    pub(super) fn add_compost_layer(&mut self, pos: BlockPos, state: BlockState, level: u8, chance: u32) {
        let adds = level == 0 || self.rng.below(100) < chance;
        if adds && let Some(new) = with_level(state, level + 1) {
            self.apply_block_changes(&[(pos, new)], ContainerFate::Drop);
            if level + 1 == 7 {
                self.schedule_circuit_tick(pos, 20);
            }
        }
        let sound = if adds { "block.composter.fill_success" } else { "block.composter.fill" };
        self.block_sound(pos, sound, 1.0, 1.0, None);
    }

    /// A click on a composter. True when the click was used.
    pub(super) fn use_composter(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        state: BlockState,
        item: Option<u32>,
    ) -> bool {
        let Some(level) = level_of(state) else {
            return false;
        };
        if let Some(chance) = item.and_then(compost_chance)
            && level < 8
        {
            if level < 7 {
                self.add_compost_layer(pos, state, level, chance);
                if self.players[i].game_mode != GameMode::Creative {
                    self.consume_hand_item(i, hand);
                }
            }
            return true;
        }
        if level == 8 && hand == Hand::Main {
            self.extract_compost(pos, state);
            return true;
        }
        false
    }

    /// `ComposterBlock.extractProduce`: one bone meal and an empty composter.
    pub(super) fn extract_compost(&mut self, pos: BlockPos, state: BlockState) {
        if let Some(bone_meal) = items::id("minecraft:bone_meal") {
            self.spawn_block_drop(Face::Up.offset(pos), ItemStack::new(bone_meal, 1));
        }
        self.empty_composter(pos, state);
        self.block_sound(pos, "block.composter.empty", 1.0, 1.0, None);
    }

    pub(super) fn empty_composter(&mut self, pos: BlockPos, state: BlockState) {
        if let Some(empty) = with_level(state, 0) {
            self.apply_block_changes(&[(pos, empty)], ContainerFate::Drop);
        }
    }

    /// `ComposterBlock.tick`: level 7 becomes level 8.
    pub(super) fn tick_composter(&mut self, pos: BlockPos, state: BlockState) {
        if level_of(state) == Some(7)
            && let Some(ready) = with_level(state, 8)
        {
            self.apply_block_changes(&[(pos, ready)], ContainerFate::Drop);
            self.block_sound(pos, "block.composter.ready", 1.0, 1.0, None);
        }
    }
}

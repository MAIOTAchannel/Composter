//! Copper weathering and the axe / honeycomb interactions (`ChangeOverTimeBlock`,
//! `WeatheringCopper`, `HoneycombItem`, `AxeItem`).
//!
//! * **Oxidation**: an unwaxed copper block that is picked by the random tick may move one stage
//!   (`copper`, `exposed_`, `weathered_`, `oxidized_`) with probability `0.05688889`. Within four
//!   blocks (Manhattan distance) a less weathered copper block stops it; the chance is
//!   `((older + 1) / (older + same + 1))^2`, times 0.75 for the first stage.
//! * **Waxing**: honeycomb turns a copper block into its `waxed_` variant (and consumes one);
//!   waxed copper never weathers.
//! * **Axe**: scrapes off one stage of weathering, removes wax (and takes one durability point),
//!   or strips a log, wood or bamboo block.
//!
//! The stages are derived from the block names, so every copper family that exists in the
//! registry (blocks, cut, stairs, slabs, doors, trapdoors, bulbs, grates, chests, ...) is covered.

use composter_data::{blocks, items, tags};
use composter_world::{BlockPos, BlockState};

use super::Game;
use super::blocks::ContainerFate;
use super::inventory::enchant_level;
use crate::session::{GameMode, Hand, Slot};

/// `ChangeOverTimeBlock.SCAN_DISTANCE`.
const SCAN_DISTANCE: i32 = 4;
/// `ChangeOverTimeBlock.CHANGE_PROBABILITY`... random-tick gate (`0.05688889F`).
const TICK_CHANCE: f32 = 0.056_888_89;
const STAGES: [&str; 3] = ["exposed_", "weathered_", "oxidized_"];

/// Weathering stage (0 unaffected .. 3 oxidized) and the name without the stage.
fn split_stage(name: &str) -> Option<(u8, String)> {
    let bare = name.strip_prefix("minecraft:")?;
    for (i, stage) in STAGES.iter().enumerate() {
        if let Some(rest) = bare.strip_prefix(stage) {
            return Some((i as u8 + 1, rest.to_string()));
        }
    }
    Some((0, bare.to_string()))
}

/// The base name of a stage-0 block: `copper_block` is `copper` once staged.
fn staged_name(stage: u8, base: &str) -> String {
    let base = if stage > 0 && base == "copper_block" {
        "copper"
    } else {
        base
    };
    if stage == 0 {
        format!("minecraft:{base}")
    } else {
        format!("minecraft:{}{base}", STAGES[usize::from(stage) - 1])
    }
}

/// `(stage, base)` of a copper block that can weather or be waxed: unwaxed, in the registry.
fn copper_parts(name: &str) -> Option<(u8, String)> {
    let (stage, base) = split_stage(name)?;
    let base = if stage > 0 && base == "copper" {
        "copper_block".to_string()
    } else {
        base
    };
    ((base.contains("copper") || base == "lightning_rod") && !base.starts_with("waxed_") && blocks::default_state(name).is_some())
        .then_some((stage, base))
}

/// The state after one more (`delta = 1`) or one less (`delta = -1`) weathering stage.
fn restaged(state: BlockState, delta: i8) -> Option<BlockState> {
    let (stage, base) = copper_parts(blocks::name(state)?)?;
    let target = u8::try_from(i16::from(stage) + i16::from(delta)).ok().filter(|s| *s <= 3)?;
    let name = staged_name(target, &base);
    let props: Vec<(&str, &str)> = blocks::properties(state).collect();
    blocks::state_from_properties(&name, &props)
}

fn waxed(state: BlockState) -> Option<BlockState> {
    let name = blocks::name(state)?;
    copper_parts(name)?;
    let waxed = format!("minecraft:waxed_{}", name.strip_prefix("minecraft:")?);
    let props: Vec<(&str, &str)> = blocks::properties(state).collect();
    blocks::state_from_properties(&waxed, &props)
}

fn unwaxed(state: BlockState) -> Option<BlockState> {
    let name = blocks::name(state)?.strip_prefix("minecraft:waxed_")?;
    let name = format!("minecraft:{name}");
    let props: Vec<(&str, &str)> = blocks::properties(state).collect();
    blocks::state_from_properties(&name, &props)
}

fn stripped(state: BlockState) -> Option<BlockState> {
    let name = blocks::name(state)?.strip_prefix("minecraft:")?;
    if name.starts_with("stripped_") {
        return None;
    }
    let target = if name.ends_with("_log") || name.ends_with("_wood") || name == "bamboo_block" {
        format!("minecraft:stripped_{name}")
    } else {
        return None;
    };
    let props: Vec<(&str, &str)> = blocks::properties(state).collect();
    blocks::state_from_properties(&target, &props)
}

/// Whether the random tick may change `state` (unwaxed copper with a next stage).
pub(super) fn oxidizes(state: BlockState) -> bool {
    blocks::name(state).is_some_and(|name| {
        (name.contains("copper") || name.ends_with("lightning_rod"))
            && !name.contains("waxed_")
            && restaged(state, 1).is_some()
    })
}

/// `instanceof WeatheringCopper`: unwaxed copper that has a weathering stage (any stage).
pub(super) fn is_weathering(state: BlockState) -> bool {
    restaged(state, 1).is_some() || restaged(state, -1).is_some()
}

/// `HoneycombItem.WAX_OFF_BY_BLOCK` has the block: waxed copper.
pub(super) fn is_waxed(state: BlockState) -> bool {
    unwaxed(state).is_some()
}

/// `WeatheringCopper.getFirst`: the unweathered block with the same properties.
pub(super) fn first_stage(state: BlockState) -> Option<BlockState> {
    let mut first = state;
    while let Some(previous) = restaged(first, -1) {
        first = previous;
    }
    (first != state).then_some(first)
}

/// `WeatheringCopper.getPrevious`.
pub(super) fn previous_stage(state: BlockState) -> Option<BlockState> {
    restaged(state, -1)
}

impl Game {
    /// `ChangeOverTimeBlock.changeOverTime` for the block at `pos`.
    pub(super) fn random_tick_copper(&mut self, pos: BlockPos, state: BlockState) {
        let Some(next) = restaged(state, 1) else {
            return;
        };
        if self.rng.next_f32() >= TICK_CHANCE {
            return;
        }
        let Some((stage, _)) = blocks::name(state).and_then(copper_parts) else {
            return;
        };
        let (mut same, mut older) = (0u32, 0u32);
        for dx in -SCAN_DISTANCE..=SCAN_DISTANCE {
            for dy in -SCAN_DISTANCE..=SCAN_DISTANCE {
                for dz in -SCAN_DISTANCE..=SCAN_DISTANCE {
                    if dx.abs() + dy.abs() + dz.abs() > SCAN_DISTANCE || (dx, dy, dz) == (0, 0, 0)
                    {
                        continue;
                    }
                    let at = BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz);
                    let Some(other) = self.block_at(at) else {
                        continue;
                    };
                    let Some((other_stage, _)) = blocks::name(other).and_then(copper_parts) else {
                        continue;
                    };
                    if other_stage < stage {
                        return;
                    }
                    if other_stage == stage {
                        same += 1;
                    } else {
                        older += 1;
                    }
                }
            }
        }
        let chance = (older + 1) as f32 / (older + same + 1) as f32;
        let modifier = if stage == 0 { 0.75 } else { 1.0 };
        if self.rng.next_f32() < chance * chance * modifier {
            self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
        }
    }

    /// `HoneycombItem.useOn` and `AxeItem.useOn` on the clicked block. True when the click was
    /// used.
    pub(super) fn use_copper_tool(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        clicked: BlockState,
    ) -> bool {
        let mode = self.players[i].game_mode;
        if !matches!(mode, GameMode::Survival | GameMode::Creative) {
            return false;
        }
        let slot = self.hand_slot(i, hand);
        let Some(item) = self.players[i].inventory[slot].as_ref().map(|s| s.item) else {
            return false;
        };
        let name = items::name(item).unwrap_or("");
        let (new, sound, wears) = if name == "minecraft:honeycomb" {
            let Some(new) = waxed(clicked) else {
                return false;
            };
            (new, "item.honeycomb.wax_on", false)
        } else if tags::item_has_tag(item, "axes") {
            if let Some(new) = stripped(clicked) {
                (new, "item.axe.strip", true)
            } else if let Some(new) = unwaxed(clicked) {
                (new, "item.axe.wax_off", true)
            } else if let Some(new) = restaged(clicked, -1) {
                (new, "item.axe.scrape", true)
            } else {
                return false;
            }
        } else {
            return false;
        };
        // `HoneycombItem.useOn` and `BlockTransformer`: the trigger sees the block as it was.
        let tool = self.players[i].inventory[slot].clone();
        self.trigger_item_used_on_block(i, pos, tool);
        if self
            .apply_block_changes(&[(pos, new)], ContainerFate::Drop)
            .is_empty()
        {
            return false;
        }
        self.block_sound(pos, sound, 1.0, 1.0, None);
        if mode == GameMode::Survival {
            if wears {
                self.wear_hand_tool(i, hand);
            } else {
                self.consume_hand_item(i, hand);
            }
        }
        true
    }

    /// One durability point of the tool in `hand` (Unbreaking aware).
    pub(super) fn wear_hand_tool(&mut self, i: usize, hand: Hand) {
        let slot = self.hand_slot(i, hand);
        let Some(mut stack) = self.players[i].inventory[slot].clone() else {
            return;
        };
        let max = items::max_damage(stack.item);
        if max == 0 || stack.meta.as_ref().is_some_and(|m| m.unbreakable) {
            return;
        }
        let unbreaking = u32::from(enchant_level(&stack, "minecraft:unbreaking"));
        if self.rng.below(unbreaking + 1) != 0 {
            return;
        }
        self.trigger_item_durability(i, &stack, stack.damage + 1);
        stack.damage += 1;
        let item = stack.item;
        let broke = stack.damage >= max;
        self.players[i].put_slot(Slot::Inventory(slot as u8), (!broke).then_some(stack));
        if broke {
            self.award_item_stat(i, super::stats::StatType::Broken, item, 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(name: &str) -> BlockState {
        blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
    }

    #[test]
    fn stages_follow_the_block_names() {
        let copper = state("minecraft:copper_block");
        let exposed = restaged(copper, 1).unwrap();
        assert_eq!(blocks::name(exposed), Some("minecraft:exposed_copper"));
        let weathered = restaged(exposed, 1).unwrap();
        assert_eq!(blocks::name(weathered), Some("minecraft:weathered_copper"));
        let oxidized = restaged(weathered, 1).unwrap();
        assert_eq!(blocks::name(oxidized), Some("minecraft:oxidized_copper"));
        assert!(restaged(oxidized, 1).is_none());
        assert_eq!(restaged(oxidized, -1), Some(weathered));
        assert!(restaged(copper, -1).is_none());
        let cut = state("minecraft:cut_copper_stairs");
        assert_eq!(
            blocks::name(restaged(cut, 1).unwrap()),
            Some("minecraft:exposed_cut_copper_stairs")
        );
        assert!(restaged(state("minecraft:copper_ore"), 1).is_none());
        assert!(restaged(state("minecraft:raw_copper_block"), 1).is_none());
    }

    #[test]
    fn wax_blocks_weathering_and_comes_off_again() {
        let weathered = state("minecraft:weathered_cut_copper");
        let wax = waxed(weathered).unwrap();
        assert_eq!(blocks::name(wax), Some("minecraft:waxed_weathered_cut_copper"));
        assert!(!oxidizes(wax));
        assert!(oxidizes(weathered));
        assert_eq!(unwaxed(wax), Some(weathered));
        assert!(waxed(wax).is_none());
        let copper_wax = waxed(state("minecraft:copper_block")).unwrap();
        assert_eq!(blocks::name(copper_wax), Some("minecraft:waxed_copper_block"));
    }

    #[test]
    fn logs_strip_and_keep_their_axis() {
        let log = blocks::state_from_properties("minecraft:oak_log", &[("axis", "x")]).unwrap();
        let out = stripped(log).unwrap();
        assert_eq!(blocks::name(out), Some("minecraft:stripped_oak_log"));
        assert!(blocks::properties(out).any(|p| p == ("axis", "x")));
        assert!(stripped(out).is_none());
    }
}

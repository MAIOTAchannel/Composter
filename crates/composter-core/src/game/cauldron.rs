//! The cauldron interactions beyond buckets (`CauldronInteractions`, `LayeredCauldronBlock`,
//! `PointedDripstoneBlock.maybeTransferFluid`). Buckets, rain and snow are in
//! [`super::fluids::bucket`] and [`super::weather`].
//!
//! * A water bottle on an empty cauldron makes a water cauldron of level 1 (the bottle comes
//!   back empty); on a water cauldron below level 3 it raises the level by one.
//! * An empty glass bottle on a water cauldron takes one level and becomes a water bottle.
//! * A dyed item (`#minecraft:cauldron_can_remove_dye`: leather armour and so on) loses its
//!   `dyed_color` (the whole stack at once); a banner loses its last pattern layer and a dyed
//!   shulker box becomes a plain one, each one at a time. All three take one level.
//! * Lowering the last level leaves an empty cauldron.
//! * A stalactite with water (or lava) above its root drips into a cauldron below its tip: a
//!   random tick starts a drip that arrives `50 + fall distance` ticks later, when the cauldron
//!   (empty, or a water cauldron below level 3) takes it.

use composter_data::blocks;
use composter_data::{items, tags};
use composter_nbt::Tag;
use composter_world::{BlockPos, BlockState, ItemStack};

use super::Game;
use super::blocks::ContainerFate;
use super::fluids::property;
use super::phys::Bx;
use crate::components;
use crate::potion;
use crate::session::{GameMode, Hand, Slot};

const DYED_COLOR: &str = "minecraft:dyed_color";
const BANNER_PATTERNS: &str = "minecraft:banner_patterns";
const MAX_DRIP_SEARCH: i32 = 11;
const WATER_DRIP_CHANCE: f32 = 0.175_781_25;
const LAVA_DRIP_CHANCE: f32 = 0.058_593_75;

fn level_of(state: BlockState) -> Option<u8> {
    property(state, "level").and_then(|v| v.parse().ok())
}

pub(super) fn is_cauldron(state: BlockState) -> bool {
    matches!(
        blocks::name(state),
        Some(
            "minecraft:cauldron"
                | "minecraft:water_cauldron"
                | "minecraft:lava_cauldron"
                | "minecraft:powder_snow_cauldron"
        )
    )
}

/// A water bottle (`PotionContents.is(WATER)` on a `minecraft:potion`).
fn is_water_bottle(stack: &ItemStack) -> bool {
    items::name(stack.item) == Some("minecraft:potion")
        && potion::contents_of(stack).is_some_and(|c| c.is("water"))
}

/// A stalactite: `pointed_dripstone` pointing down.
pub(super) fn is_stalactite(state: BlockState) -> bool {
    blocks::name(state) == Some("minecraft:pointed_dripstone")
        && property(state, "vertical_direction") == Some("down")
}

fn is_tip(state: BlockState) -> bool {
    property(state, "thickness") == Some("tip")
}

impl Game {
    /// `CauldronLevelChangeEvent` (`CauldronLevelChangeEvent.ChangeReason` `reason`): the state the cauldron
    /// at `pos` really takes instead of `new` (a plugin may change the level), or `None` when a plugin
    /// vetoed the change. The caller applies it.
    pub(super) fn cauldron_change(
        &mut self,
        pos: BlockPos,
        old: BlockState,
        new: BlockState,
        reason: &'static str,
        by: Option<usize>,
    ) -> Option<BlockState> {
        let (cancelled, nums, _) = self.block_occurrence(
            "cauldron_level",
            vec![reason.to_owned(), self.player_text(by)],
            pos,
            &[f64::from(old.0), f64::from(new.0)],
            Vec::new(),
        );
        let changed = BlockState(nums[5] as u32);
        (!cancelled && changed.0 < blocks::STATE_COUNT).then_some(changed)
    }

    /// A burning entity is extinguished even when spawn protection forbids
    /// consuming a layer. Only the inside column, not the outer rim, contains fluid.
    pub(super) fn cauldron_extinguish(&mut self, bx: &Bx, player: Option<usize>) -> bool {
        for pos in super::hazards::cells(bx) {
            let Some(state) = self.block_at(pos) else {
                continue;
            };
            if !matches!(blocks::name(state), Some("minecraft:water_cauldron" | "minecraft:powder_snow_cauldron")) {
                continue;
            }
            let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
            let height = (6.0 + 3.0 * f64::from(level_of(state).unwrap_or(1))) / 16.0;
            let fill = Bx {
                min: [x + 0.125, y + 0.25, z + 0.125],
                max: [x + 0.875, y + height, z + 0.875],
            };
            if bx.intersects(&fill) {
                if !player.is_some_and(|i| self.protected_spawn(i, pos)) {
                    self.cauldron_lower(pos, state, "EXTINGUISH", player);
                }
                return true;
            }
        }
        false
    }

    /// `LayeredCauldronBlock.lowerFillLevel`: false when a plugin vetoed it.
    fn cauldron_lower(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        reason: &'static str,
        by: Option<usize>,
    ) -> bool {
        let level = level_of(state).unwrap_or(1);
        let next = if level <= 1 {
            blocks::default_state("minecraft:cauldron")
        } else {
            // Extinguishing melts the remaining powder snow into water.
            let name = if reason == "EXTINGUISH" {
                "minecraft:water_cauldron"
            } else {
                blocks::name(state).unwrap_or("minecraft:water_cauldron")
            };
            blocks::state_from_properties(name, &[("level", &(level - 1).to_string())])
        };
        let Some(next) = next else {
            return true;
        };
        let Some(next) = self.cauldron_change(pos, state, next, reason, by) else {
            return false;
        };
        self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
        true
    }

    /// `ItemUtils.createFilledResult`: one item of the held stack becomes `result`. Creative
    /// players keep the item (with `prevent_duplicates` they only get a result they lack).
    pub(super) fn filled_result(&mut self, i: usize, hand: Hand, result: ItemStack, prevent_duplicates: bool) {
        let slot = self.hand_slot(i, hand);
        let creative = self.players[i].game_mode == GameMode::Creative;
        let p = &mut self.players[i];
        if prevent_duplicates && creative {
            if !p
                .inventory
                .iter()
                .flatten()
                .any(|s| s.item == result.item && s.meta == result.meta)
            {
                super::inventory::add_to_main(p, result);
            }
            return;
        }
        let Some(mut held) = p.inventory[slot].clone() else {
            return;
        };
        if !creative {
            held.count -= 1;
        }
        if held.count == 0 {
            p.put_slot(Slot::Inventory(slot as u8), Some(result));
            return;
        }
        p.put_slot(Slot::Inventory(slot as u8), Some(held));
        self.give_or_throw(i, result);
    }

    /// The part of `CauldronBlock.useItemOn` that buckets do not cover. True when consumed.
    pub(super) fn use_cauldron_block(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        state: BlockState,
    ) -> bool {
        let held = self.players[i].inventory[self.hand_slot(i, hand)].clone();
        if !self.use_cauldron_inner(i, hand, pos, state) {
            return false;
        }
        // `CauldronInteractions`: the statistics of the interaction that happened.
        let Some(held) = held else {
            return true;
        };
        let item = items::name(held.item).unwrap_or("");
        let empty = blocks::name(state) == Some("minecraft:cauldron");
        let used = |game: &mut Game, stat: &str| {
            game.award_custom(i, stat, 1);
            game.award_item_stat(i, super::stats::StatType::Used, held.item, 1);
        };
        if tags::item_has_tag(held.item, "banners") && !empty {
            self.award_custom(i, "clean_banner", 1);
        } else if items::is_shulker_box(held.item) && !empty {
            self.award_custom(i, "clean_shulker_box", 1);
        } else if tags::item_has_tag(held.item, "cauldron_can_remove_dye") && !empty {
            self.award_custom(i, "clean_armor", 1);
        } else if empty && item.ends_with("_bucket") && item != "minecraft:bucket" {
            used(self, "fill_cauldron");
        } else {
            used(self, "use_cauldron");
        }
        true
    }

    fn use_cauldron_inner(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        state: BlockState,
    ) -> bool {
        if !is_cauldron(state) || self.players[i].sneaking {
            return false;
        }
        let Some(held) = self.players[i].inventory[self.hand_slot(i, hand)].clone() else {
            return false;
        };
        let name = blocks::name(state).unwrap_or("");
        let item = items::name(held.item).unwrap_or("");
        let bottle = |game: &mut Game, sound: &str| {
            game.block_sound(pos, sound, 1.0, 1.0, None);
        };
        match name {
            "minecraft:cauldron" if is_water_bottle(&held) => {
                let Some(next) =
                    blocks::state_from_properties("minecraft:water_cauldron", &[("level", "1")])
                else {
                    return false;
                };
                let Some(next) = self.cauldron_change(pos, state, next, "BOTTLE_EMPTY", Some(i)) else {
                    return true;
                };
                let empty = ItemStack::new(items::id("minecraft:glass_bottle").unwrap_or(0), 1);
                self.filled_result(i, hand, empty, true);
                self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
                bottle(self, "item.bottle.empty");
                true
            }
            "minecraft:water_cauldron" => {
                let level = level_of(state).unwrap_or(1);
                if item == "minecraft:glass_bottle" {
                    if !self.cauldron_lower(pos, state, "BOTTLE_FILL", Some(i)) {
                        return true;
                    }
                    if let Some(water) = potion::potion_stack("potion", "water", 1) {
                        self.filled_result(i, hand, water, true);
                    }
                    bottle(self, "item.bottle.fill");
                    return true;
                }
                if is_water_bottle(&held) {
                    if level >= 3 {
                        return false;
                    }
                    let next =
                        blocks::state_from_properties(name, &[("level", &(level + 1).to_string())]);
                    let next = match next {
                        Some(next) => self.cauldron_change(pos, state, next, "BOTTLE_EMPTY", Some(i)),
                        None => None,
                    };
                    let Some(next) = next else {
                        return true;
                    };
                    let empty = ItemStack::new(items::id("minecraft:glass_bottle").unwrap_or(0), 1);
                    self.filled_result(i, hand, empty, true);
                    self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
                    bottle(self, "item.bottle.empty");
                    return true;
                }
                if tags::item_has_tag(held.item, "cauldron_can_remove_dye") {
                    if !components::has(&held, DYED_COLOR) {
                        return false;
                    }
                    if !self.cauldron_lower(pos, state, "ARMOR_WASH", Some(i)) {
                        return true;
                    }
                    let mut washed = held.clone();
                    components::set(&mut washed, DYED_COLOR, None);
                    let slot = self.hand_slot(i, hand);
                    self.players[i].put_slot(Slot::Inventory(slot as u8), Some(washed));
                    return true;
                }
                if tags::item_has_tag(held.item, "banners") {
                    let Some(Tag::List(mut layers)) = components::get(&held, BANNER_PATTERNS)
                    else {
                        return false;
                    };
                    if layers.is_empty() {
                        return false;
                    }
                    layers.pop();
                    if !self.cauldron_lower(pos, state, "BANNER_WASH", Some(i)) {
                        return true;
                    }
                    let mut cleaned = held.clone();
                    cleaned.count = 1;
                    components::set(&mut cleaned, BANNER_PATTERNS, Some(Tag::List(layers)));
                    self.filled_result(i, hand, cleaned, false);
                    return true;
                }
                if items::is_shulker_box(held.item) && item != "minecraft:shulker_box" {
                    let Some(plain) = items::id("minecraft:shulker_box") else {
                        return false;
                    };
                    if !self.cauldron_lower(pos, state, "SHULKER_WASH", Some(i)) {
                        return true;
                    }
                    let mut cleaned = held.clone();
                    cleaned.count = 1;
                    cleaned.item = plain;
                    self.filled_result(i, hand, cleaned, false);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    /// `PointedDripstoneBlock.canDripThrough`, with the collision of a block reduced to
    /// "solid".
    fn can_drip_through(&self, pos: BlockPos) -> bool {
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        state.is_air() || (!blocks::is_solid(state) && blocks::fluid(state).is_none())
    }

    /// `findBlockVertical`: walks `dy` from `from` for fewer than [`MAX_DRIP_SEARCH`] steps and
    /// returns the first block that satisfies `target`; `path` decides whether to go on.
    fn find_vertical(
        &self,
        from: BlockPos,
        dy: i32,
        path: impl Fn(&Game, BlockPos, BlockState) -> bool,
        target: impl Fn(BlockState) -> bool,
    ) -> Option<BlockPos> {
        for step in 1..MAX_DRIP_SEARCH {
            let at = BlockPos::new(from.x, from.y + dy * step, from.z);
            let state = self.block_at(at)?;
            if target(state) {
                return Some(at);
            }
            if !path(self, at, state) {
                return None;
            }
        }
        None
    }

    /// The fluid above the root of the stalactite at `pos` (`getFluidAboveStalactite`):
    /// water or lava sources only, with the position of the source.
    fn stalactite_fluid(&self, pos: BlockPos) -> Option<(BlockPos, blocks::FluidKind)> {
        self.block_at(pos).filter(|s| is_stalactite(*s))?;
        let root = self.find_vertical(
            pos,
            1,
            |_, _, s| is_stalactite(s),
            |s| blocks::name(s) != Some("minecraft:pointed_dripstone"),
        )?;
        // The fluid sits on the other side of the block the stalactite hangs from.
        let above = BlockPos::new(root.x, root.y + 1, root.z);
        let fluid = self.fluid_at(above)?;
        (fluid.source).then_some((above, fluid.kind))
    }

    /// `PointedDripstoneBlock.randomTick` / `maybeTransferFluid`.
    pub(super) fn dripstone_random_tick(&mut self, pos: BlockPos, state: BlockState, roll: f32) {
        if !is_stalactite(state) {
            return;
        }
        let above_is_dripstone = self
            .block_at(BlockPos::new(pos.x, pos.y + 1, pos.z))
            .is_some_and(|s| blocks::name(s) == Some("minecraft:pointed_dripstone"));
        if above_is_dripstone {
            return;
        }
        let Some((_, kind)) = self.stalactite_fluid(pos) else {
            return;
        };
        let chance = match kind {
            blocks::FluidKind::Water => WATER_DRIP_CHANCE,
            blocks::FluidKind::Lava => LAVA_DRIP_CHANCE,
        };
        if roll >= chance {
            return;
        }
        let Some(tip) = (if is_tip(state) {
            Some(pos)
        } else {
            self.find_vertical(
                pos,
                -1,
                |_, _, s| is_stalactite(s),
                |s| is_stalactite(s) && is_tip(s),
            )
        }) else {
            return;
        };
        let Some(cauldron) = self.find_vertical(
            tip,
            -1,
            |game, at, _| game.can_drip_through(at),
            |s| receives_drip(s, kind),
        ) else {
            return;
        };
        let Some(state) = self.block_at(cauldron) else {
            return;
        };
        let delay = 50 + u64::try_from(tip.y - cauldron.y).unwrap_or(0);
        if let Some(name) = blocks::name(state) {
            self.chunks.schedule_tick(cauldron, name, delay);
        }
    }

    /// `AbstractCauldronBlock.tick`: the drip arrives.
    pub(super) fn cauldron_tick(&mut self, pos: BlockPos, state: BlockState) {
        let Some(tip) = self.find_vertical(
            pos,
            1,
            |game, at, _| game.can_drip_through(at),
            |s| is_stalactite(s) && is_tip(s) && property(s, "waterlogged") != Some("true"),
        ) else {
            return;
        };
        let Some((_, kind)) = self.stalactite_fluid(tip) else {
            return;
        };
        if !receives_drip(state, kind) {
            return;
        }
        let (next, sound) = match (blocks::name(state), kind) {
            (Some("minecraft:cauldron"), blocks::FluidKind::Water) => (
                blocks::state_from_properties("minecraft:water_cauldron", &[("level", "1")]),
                "block.pointed_dripstone.drip_water_into_cauldron",
            ),
            (Some("minecraft:cauldron"), blocks::FluidKind::Lava) => (
                blocks::default_state("minecraft:lava_cauldron"),
                "block.pointed_dripstone.drip_lava_into_cauldron",
            ),
            _ => (
                blocks::state_from_properties(
                    "minecraft:water_cauldron",
                    &[("level", &(level_of(state).unwrap_or(1) + 1).to_string())],
                ),
                "block.pointed_dripstone.drip_water_into_cauldron",
            ),
        };
        if let Some(next) = next
            && let Some(next) = self.cauldron_change(pos, state, next, "NATURAL_FILL", None)
        {
            self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
            self.block_sound(pos, sound, 1.0, 1.0, None);
        }
    }
}

/// `AbstractCauldronBlock.canReceiveStalactiteDrip` and `isFull`: an empty cauldron takes
/// water or lava, a water cauldron takes water until level 3.
fn receives_drip(state: BlockState, kind: blocks::FluidKind) -> bool {
    match blocks::name(state) {
        Some("minecraft:cauldron") => true,
        Some("minecraft:water_cauldron") => {
            kind == blocks::FluidKind::Water && level_of(state).is_some_and(|l| l < 3)
        }
        _ => false,
    }
}

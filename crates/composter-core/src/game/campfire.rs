//! Campfires and soul campfires (`CampfireBlock`, `CampfireBlockEntity`).
//!
//! * Food with a campfire cooking recipe goes into the first empty one of four slots (one item
//!   per click, creative keeps it); the slot remembers the recipe's cooking time.
//! * A lit campfire cooks every item one tick at a time; when the time is up the result drops
//!   (the raw item itself when it has no recipe any more). An unlit one lets the progress
//!   fall by two per tick.
//! * A shovel (`douses_campfires`) puts a lit campfire out and loses one durability point;
//!   water does too (`placeLiquid`). Flint and steel and fire charges relight it (the
//!   ignition rule of `composter-blocks`); a burning arrow too is not modelled.
//! * Living things inside a lit campfire take fire damage 1 (soul campfire 2) -- see
//!   `fire.rs`.
//! * Breaking it drops the food.

use composter_data::recipes::{CookingKind, find_cooking};
use composter_data::{blocks, items, tags};
use composter_world::{BlockEntity, BlockPos, BlockState, Campfire, ItemStack};

use super::Game;
use super::blocks::ContainerFate;
use super::fluids::{property, with_property};
use crate::session::{GameMode, Hand};

pub(super) fn is_campfire(state: BlockState) -> bool {
    blocks::name(state).is_some_and(|n| n.ends_with("campfire"))
}

pub(super) fn is_lit(state: BlockState) -> bool {
    property(state, "lit") == Some("true")
}

/// `Entity.hurt(campfire)` amount of the campfire at `state` when lit: 1, soul campfire 2.
pub(super) fn fire_damage(state: BlockState) -> Option<f32> {
    if !is_campfire(state) || !is_lit(state) {
        return None;
    }
    Some(if blocks::name(state) == Some("minecraft:soul_campfire") {
        2.0
    } else {
        1.0
    })
}

impl Game {
    fn campfire_at(&self, pos: BlockPos) -> Option<&Campfire> {
        match self.chunks.entity(pos)? {
            BlockEntity::Campfire(c) => Some(c),
            _ => None,
        }
    }

    /// `CampfireBlock.useItemOn`. True when the click is consumed.
    pub(super) fn use_campfire(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        state: BlockState,
        item: Option<u32>,
    ) -> bool {
        if !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        let Some(item) = item else {
            return false;
        };
        if let Some(recipe) = find_cooking(CookingKind::Campfire, item) {
            let free = self
                .campfire_at(pos)
                .and_then(|c| c.items.iter().position(Option::is_none));
            if let Some(slot) = free {
                // `CampfireStartEvent`: a plugin may change the cooking time.
                let (_, nums, _) = self.block_occurrence(
                    "campfire_start",
                    vec![recipe.name.to_owned()],
                    pos,
                    &[f64::from(recipe.cooking_time)],
                    vec![Some(ItemStack::new(item, 1))],
                );
                let total = nums[4].clamp(0.0, f64::from(i32::MAX)) as i32;
                if let Some(BlockEntity::Campfire(c)) = self.chunks.entity_mut(pos) {
                    c.total[slot] = total;
                    c.progress[slot] = 0;
                    c.items[slot] = Some(ItemStack::new(item, 1));
                }
                self.consume_hand_item(i, hand);
                self.award_custom(i, "interact_with_campfire", 1);
                self.chunks.tickers.insert(pos);
                self.send_block_entity(pos);
            }
            return true;
        }
        if tags::item_has_tag(item, "shovels") && is_lit(state) {
            let pitch = 2.6 + (self.rng.next_f32() - self.rng.next_f32()) * 0.8;
            self.block_sound(pos, "block.fire.extinguish", 0.5, pitch, None);
            if let Some(out) = with_property(state, "lit", "false") {
                self.apply_block_changes(&[(pos, out)], ContainerFate::Drop);
            }
            if self.players[i].game_mode == GameMode::Survival {
                self.wear_igniter_tool(i, hand);
            }
            return true;
        }
        false
    }

    /// `CampfireBlockEntity.cookTick` / `cooldownTick` for every campfire with food.
    pub(super) fn tick_campfires(&mut self) {
        let active: Vec<BlockPos> = self.chunks.tickers.iter().copied().collect();
        for pos in active {
            if self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            let Some(campfire) = self.campfire_at(pos).cloned() else {
                continue;
            };
            let Some(state) = self.block_at(pos).filter(|s| is_campfire(*s)) else {
                self.chunks.tickers.remove(&pos);
                continue;
            };
            let mut next = campfire.clone();
            let mut results = Vec::new();
            if is_lit(state) {
                for slot in 0..4 {
                    let Some(stack) = next.items[slot].clone() else {
                        continue;
                    };
                    next.progress[slot] += 1;
                    if next.progress[slot] >= next.total[slot] {
                        let recipe = find_cooking(CookingKind::Campfire, stack.item);
                        let result = recipe.map_or_else(
                            || stack.clone(),
                            |r| ItemStack::new(r.result_item, r.result_count),
                        );
                        // `BlockCookEvent`: a plugin may replace the result or keep the food on the fire
                        // (it is tried again every tick).
                        let (cancelled, _, stacks) = self.block_occurrence(
                            "block_cook",
                            vec![recipe.map(|r| r.name.to_owned()).unwrap_or_default()],
                            pos,
                            &[],
                            vec![Some(stack), Some(result)],
                        );
                        if cancelled {
                            continue;
                        }
                        if let Some(Some(result)) = stacks.get(1) {
                            results.push(result.clone());
                        }
                        next.items[slot] = None;
                    }
                }
            } else {
                for slot in 0..4 {
                    if next.progress[slot] > 0 {
                        next.progress[slot] = (next.progress[slot] - 2).clamp(0, next.total[slot]);
                    }
                }
            }
            let idle =
                next.items.iter().all(Option::is_none) && next.progress.iter().all(|p| *p == 0);
            let items_changed = next.items != campfire.items;
            if next != campfire
                && let Some(BlockEntity::Campfire(stored)) = self.chunks.entity_mut(pos)
            {
                *stored = next;
            }
            if idle {
                self.chunks.tickers.remove(&pos);
            }
            for result in results {
                self.spawn_popped_item(pos, result);
            }
            if items_changed {
                self.send_block_entity(pos);
            }
        }
    }

    /// One durability point of the tool in `hand` (Unbreaking aware).
    fn wear_igniter_tool(&mut self, i: usize, hand: Hand) {
        let slot = self.hand_slot(i, hand);
        let Some(mut stack) = self.players[i].inventory[slot].clone() else {
            return;
        };
        let max = items::max_damage(stack.item);
        if max == 0 || stack.meta.as_ref().is_some_and(|m| m.unbreakable) {
            return;
        }
        let unbreaking = u32::from(super::inventory::enchant_level(
            &stack,
            "minecraft:unbreaking",
        ));
        if self.rng.below(unbreaking + 1) != 0 {
            return;
        }
        self.trigger_item_durability(i, &stack, stack.damage + 1);
        stack.damage += 1;
        let item = stack.item;
        let broke = stack.damage >= max;
        self.players[i].put_slot(
            crate::session::Slot::Inventory(slot as u8),
            (!broke).then_some(stack),
        );
        if broke {
            self.award_item_stat(i, super::stats::StatType::Broken, item, 1);
        }
    }
}

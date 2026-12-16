//! Hunger (`FoodData`) and eating (`UseItem` / `ReleaseItem` / `PlayerItemConsume`).
//!
//! Follows vanilla Java Edition 26.3 (`FoodData`, `LivingEntity.completeUsingItem`):
//! - Exhaustion caps at `40.0`; each tick with `exhaustion > 4.0` subtracts `4.0` and drains
//!   `1.0` saturation or (when saturation is `0`) `1` food (firing `FoodLevelChange`).
//! - Natural regeneration: fast regen every 10 ticks at `food == 20 && saturation > 0`
//!   (`heal(min(sat, 6) / 6)`, `exhaustion += min(sat, 6)`); slow regen every 80 ticks at
//!   `food >= 18` (`heal(1)`, `exhaustion += 6`).
//! - Starvation (Normal difficulty): every 80 ticks at `food == 0`, deals `1.0`
//!   `DamageCause::Starvation` while `health > 1.0` (floor at 1.0 health).
//! - No hunger drain, regen or starvation in Creative or Spectator.

use composter_data::items;

use super::Game;
use super::inventory::add_to_main;
use crate::extension::{DamageCause, Event};
use crate::session::{
    GameMode, Hand, ItemStack, MAX_FOOD, OFFHAND_SLOT, Slot, ViewUpdate,
};

/// Maximum accumulated exhaustion (`FoodData.addExhaustion`: 40.0).
const MAX_EXHAUSTION: f32 = 40.0;
/// Exhaustion cost per point of saturation/food (`FoodData.tick`: 4.0).
const EXHAUSTION_STEP: f32 = 4.0;
/// Ticks between the fast saturation regeneration, the slow regeneration and the starvation steps
/// (`FoodData.tick`: 10, 80, 80; `Player.set*Rate` changes them per player).
pub(super) const DEFAULT_RATES: [u32; 3] = [10, 80, 80];
/// Maximum saturation spent on one fast-regen step (`FoodData.tick`: 6.0).
const FAST_REGEN_MAX_SAT: f32 = 6.0;
/// Exhaustion added by one slow-regen step (`FoodData.tick`: 6.0).
const SLOW_REGEN_EXHAUSTION: f32 = 6.0;

/// An item currently being eaten/drunk by a player.
#[derive(Clone)]
pub(super) struct Eating {
    pub(super) hand: Hand,
    /// Inventory slot (`0..=8` for main hand, `OFFHAND_SLOT` for off hand).
    pub(super) slot: u8,
    /// Exact stack that was in `slot` when eating started.
    pub(super) stack: ItemStack,
    /// Ticks remaining before consumption completes.
    pub(super) remaining_ticks: u16,
}

impl Game {
    /// Adds exhaustion (`FoodData.addExhaustion`), ignored in Creative/Spectator or when dead; `reason` is the Bukkit
    /// `EntityExhaustionEvent.ExhaustionReason` name. The
    /// event (only built while a plugin listens, [`crate::extension::interest::EXHAUSTION`]) may
    /// change the amount or cancel the exhaustion, like `Player.causeFoodExhaustion` does.
    pub(super) fn add_exhaustion_because(&mut self, i: usize, amount: f32, reason: &'static str) {
        if !amount.is_finite() || amount <= 0.0 {
            return;
        }
        let p = &self.players[i];
        if p.dead || p.closing || matches!(p.game_mode, GameMode::Creative | GameMode::Spectator) {
            return;
        }
        let mut amount = amount;
        if self.wants(crate::extension::interest::EXHAUSTION) {
            let uuid = p.profile.uuid.to_string();
            let mut nums = vec![f64::from(amount)];
            if self.occur("entity_exhaustion", vec![reason.to_owned(), uuid], &mut nums) {
                return;
            }
            amount = nums.first().map_or(amount, |a| *a as f32);
            if !amount.is_finite() {
                return;
            }
        }
        let p = &mut self.players[i];
        p.exhaustion = (p.exhaustion + amount).clamp(0.0, MAX_EXHAUSTION);
    }

    /// Per-tick `FoodData` step: exhaustion drain, natural regeneration, and starvation.
    pub(super) fn tick_hunger(&mut self, i: usize) {
        let p = &self.players[i];
        if !p.loaded
            || p.closing
            || p.dead
            || matches!(p.game_mode, GameMode::Creative | GameMode::Spectator)
        {
            return;
        }

        let peaceful = self.world.difficulty == composter_world::Difficulty::Peaceful;
        if peaceful {
            if self.ticks.is_multiple_of(20) {
                let max_health = self.max_health(i);
                let gain = self.regain_amount(super::effects::Target::Player(i), 1.0, "REGEN").unwrap_or(0.0);
                let p = &mut self.players[i];
                p.health = (p.health + gain).min(max_health);
                p.saturation = (p.saturation + 1.0).min(20.0);
                self.sync_health(i);
            }
            if self.ticks.is_multiple_of(10) && self.players[i].food < MAX_FOOD {
                self.change_food_with_event(i, self.players[i].food + 1, None);
                if self.players[i].closing || self.players[i].dead {
                    return;
                }
            }
        }
        // 1. Exhaustion -> saturation -> food.
        if self.players[i].exhaustion > EXHAUSTION_STEP {
            self.players[i].exhaustion -= EXHAUSTION_STEP;
            if self.players[i].saturation > 0.0 {
                self.players[i].saturation = (self.players[i].saturation - 1.0).max(0.0);
                self.sync_health(i);
            } else if !peaceful && self.players[i].food > 0 {
                let target_food = self.players[i].food - 1;
                self.change_food_with_event(i, target_food, None);
                if self.players[i].closing || self.players[i].dead {
                    return;
                }
            }
        }

        // 2. Natural regeneration and starvation (Normal difficulty).
        let (health, food, saturation) = {
            let p = &self.players[i];
            (p.health, p.food, p.saturation)
        };
        let max_health = self.max_health(i);
        let hurt = health > 0.0 && health < max_health && self.rule(composter_world::gamerules::Rule::NaturalHealthRegeneration);

        if saturation > 0.0 && hurt && food >= MAX_FOOD {
            self.players[i].food_tick_timer += 1;
            if self.players[i].food_tick_timer >= self.players[i].hunger_rates[0] {
                let spent = saturation.min(FAST_REGEN_MAX_SAT);
                let gain = self
                    .regain_amount(super::effects::Target::Player(i), spent / FAST_REGEN_MAX_SAT, "SATIATED")
                    .unwrap_or(0.0);
                let p = &mut self.players[i];
                p.health = (p.health + gain).min(max_health);
                p.food_tick_timer = 0;
                self.add_exhaustion_because(i, spent, "REGEN");
                self.sync_health(i);
            }
        } else if food >= 18 && hurt {
            self.players[i].food_tick_timer += 1;
            if self.players[i].food_tick_timer >= self.players[i].hunger_rates[1] {
                let gain = self.regain_amount(super::effects::Target::Player(i), 1.0, "SATIATED").unwrap_or(0.0);
                let p = &mut self.players[i];
                p.health = (p.health + gain).min(max_health);
                p.food_tick_timer = 0;
                self.add_exhaustion_because(i, SLOW_REGEN_EXHAUSTION, "REGEN");
                self.sync_health(i);
            }
        } else if food == 0 {
            self.players[i].food_tick_timer += 1;
            if self.players[i].food_tick_timer >= self.players[i].hunger_rates[2] {
                self.players[i].food_tick_timer = 0;
                let floor = match self.world.difficulty {
                    composter_world::Difficulty::Peaceful => f32::INFINITY,
                    composter_world::Difficulty::Easy => 10.0,
                    composter_world::Difficulty::Normal => 1.0,
                    composter_world::Difficulty::Hard => 0.0,
                };
                if self.players[i].health > floor {
                    self.damage_player(i, DamageCause::Starvation, 1.0);
                }
            }
        } else {
            self.players[i].food_tick_timer = 0;
        }
    }

    /// Fires `FoodLevelChange` and applies the resulting food (and optional saturation).
    pub(super) fn change_food_with_event(&mut self, i: usize, target_food: u8, new_saturation: Option<f32>) {
        let uuid = self.players[i].profile.uuid;
        let mut event = Event::FoodLevelChange {
            player: uuid,
            food: target_food,
            cancelled: false,
        };
        self.fire(&mut event);
        let Event::FoodLevelChange {
            food, cancelled, ..
        } = event
        else {
            return;
        };
        if cancelled {
            return;
        }
        let Some(i) = self.player_index(uuid) else {
            return;
        };
        let p = &mut self.players[i];
        if p.closing || p.dead {
            return;
        }
        let final_food = food.min(MAX_FOOD);
        p.food = final_food;
        if let Some(sat) = new_saturation {
            p.saturation = sat.clamp(0.0, f32::from(final_food));
        } else {
            p.saturation = p.saturation.min(f32::from(final_food));
        }
        self.sync_health(i);
    }

    // ---- eating ----

    fn eating_hand_slot(&self, i: usize, hand: Hand) -> u8 {
        match hand {
            Hand::Main => self.players[i].held,
            Hand::Off => OFFHAND_SLOT,
        }
    }

    /// Starts eating/drinking the item in `hand` if it is consumable and allowed.
    pub(super) fn start_eating(&mut self, i: usize, hand: Hand) {
        let p = &self.players[i];
        if !p.loaded || p.closing || p.dead || p.game_mode == GameMode::Spectator {
            return;
        }
        // LivingEntity.startUsingItem: re-clicking while using an item must
        // not reset its timer or move an active use to the other hand.
        if p.use_state().is_some() {
            return;
        }
        let slot = self.eating_hand_slot(i, hand);
        let Some(stack) = p.inventory[usize::from(slot)].clone() else {
            return;
        };
        let Some(consumable) = items::consumable(stack.item) else {
            return;
        };
        if let Some(food) = items::food(stack.item) {
            let allowed =
                p.game_mode == GameMode::Creative || p.food < MAX_FOOD || food.can_always_eat;
            if !allowed {
                return;
            }
        }
        self.players[i].eating = Some(Eating {
            hand,
            slot,
            stack,
            remaining_ticks: consumable.ticks,
        });
        if consumable.ticks == 0 {
            self.finish_eating(i);
        }
    }

    /// `ClientAction::ReleaseItem`: stops eating early.
    pub(super) fn release_item(&mut self, i: usize) {
        self.players[i].eating = None;
        self.release_using(i);
    }

    /// Bedrock requests refer to the item in use, not an arbitrary current
    /// use. A late release for another hand or slot cannot cancel a meal.
    pub(super) fn release_held_item(&mut self, i: usize, hand: Hand, slot: u8, completed_charge: bool) {
        let p = &self.players[i];
        if p.profile.edition != crate::session::Edition::Bedrock
            || self.eating_hand_slot(i, hand) != slot
        {
            return;
        }
        if !completed_charge && p.eating.as_ref().is_some_and(|e| e.hand == hand && e.slot == slot) {
            self.players[i].eating = None;
            return;
        }
        if p.using.as_ref().is_some_and(|u| {
            u.hand == hand && u.slot == slot
                && (!completed_charge || u.kind == super::ranged::UseKind::Crossbow)
        }) {
            // Actual use time and any inventory effects remain server-owned.
            self.release_using(i);
        }
    }

    /// Per-tick eating timer; cancels if the hand/slot/stack changed.
    pub(super) fn tick_eating(&mut self, i: usize) {
        let Some(eating) = self.players[i].eating.clone() else {
            return;
        };
        let p = &self.players[i];
        if p.closing
            || p.dead
            || p.game_mode == GameMode::Spectator
            || self.eating_hand_slot(i, eating.hand) != eating.slot
            || p.inventory[usize::from(eating.slot)].as_ref() != Some(&eating.stack)
        {
            self.players[i].eating = None;
            return;
        }
        self.fire_trigger(
            i,
            "using_item",
            &super::triggers::Ctx {
                item: Some(eating.stack.clone()),
                ..Default::default()
            },
        );
        if eating.remaining_ticks > 1 {
            if let Some(e) = &mut self.players[i].eating {
                e.remaining_ticks -= 1;
            }
            return;
        }
        self.finish_eating(i);
    }

    /// Completes eating: fires `PlayerItemConsume`, re-validates, consumes one item (unless
    /// Creative), returns `use_remainder`, applies food/saturation, flushes `SetSlot` and
    /// `Health`, and sends `ViewUpdate::ItemUseFinished`.
    fn finish_eating(&mut self, i: usize) {
        let Some(eating) = self.players[i].eating.take() else {
            return;
        };
        let uuid = self.players[i].profile.uuid;
        let mut event = Event::PlayerItemConsume {
            player: uuid,
            stack: eating.stack.clone(),
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(
            event,
            Event::PlayerItemConsume {
                cancelled: true,
                ..
            }
        ) {
            return;
        }

        // Re-validate after `PlayerItemConsume`.
        let Some(i) = self.player_index(uuid) else {
            return;
        };
        let p = &self.players[i];
        if p.closing
            || p.dead
            || p.game_mode == GameMode::Spectator
            || self.eating_hand_slot(i, eating.hand) != eating.slot
            || p.inventory[usize::from(eating.slot)].as_ref() != Some(&eating.stack)
        {
            return;
        }
        // `Consumable.onConsume` applies the `use_cooldown` component (chorus fruit).
        self.start_use_cooldown(i, eating.stack.item);

        let p = &self.players[i];
        let creative = p.game_mode == GameMode::Creative;
        let remainder = items::use_remainder(eating.stack.item).or_else(|| {
            (items::name(eating.stack.item) == Some("minecraft:potion"))
                .then(|| items::id("minecraft:glass_bottle"))
                .flatten()
        });
        let food = items::food(eating.stack.item);
        self.fire_trigger(
            i,
            "consume_item",
            &super::triggers::Ctx {
                item: Some(eating.stack.clone()),
                ..Default::default()
            },
        );

        if !creative {
            if eating.stack.count > 1 {
                let mut left_stack = eating.stack.clone();
                left_stack.count -= 1;
                self.players[i].put_slot(Slot::Inventory(eating.slot), Some(left_stack));
                if let Some(rem_id) = remainder {
                    let rem = ItemStack::new(rem_id, 1);
                    if add_to_main(&mut self.players[i], rem.clone()) > 0 {
                        self.throw_stack(i, rem);
                    }
                }
            } else {
                let replacement = remainder.map(|rem_id| ItemStack::new(rem_id, 1));
                self.players[i].put_slot(Slot::Inventory(eating.slot), replacement);
            }
        }
        self.flush_slots(i);
        // `Consumable.onConsume`: `DRINK` for the drinkable items, `EAT` otherwise.
        let drinks = items::consumable(eating.stack.item)
            .is_some_and(|c| c.animation == items::ConsumeAnimation::Drink);
        let at = self.players[i].position;
        self.game_event(
            if drinks {
                super::sculk::GameEvent::Drink
            } else {
                super::sculk::GameEvent::Eat
            },
            [at.x, at.y, at.z],
            super::sculk::Source::entity(uuid),
        );

        if let Some(f) = food {
            let new_food = self.players[i]
                .food
                .saturating_add(f.nutrition)
                .min(MAX_FOOD);
            let new_sat =
                (self.players[i].saturation + f.saturation).clamp(0.0, f32::from(new_food));
            self.change_food_with_event(i, new_food, Some(new_sat));
        }

        let Some(i) = self.player_index(uuid) else {
            return;
        };
        if self.players[i].closing || self.players[i].dead {
            return;
        }
        self.award_item_stat(i, super::stats::StatType::Used, eating.stack.item, 1);
        self.apply_consumed(i, &eating.stack);
        self.sync_health(i);
        self.players[i].send(ViewUpdate::ItemUseFinished {
            item: eating.stack.item,
            drinks,
        });
    }

    // ---- CoreApi helper ----

    /// `CoreApi::set_food`: clamps food to `0..=MAX_FOOD` and saturation to `0.0..=food`.
    /// Fires no events.
    pub(super) fn api_set_food(&mut self, i: usize, food: u8, saturation: f32) -> bool {
        if !saturation.is_finite() {
            return false;
        }
        let food = food.min(MAX_FOOD);
        let saturation = saturation.clamp(0.0, f32::from(food));
        let p = &mut self.players[i];
        p.food = food;
        p.saturation = saturation;
        self.sync_health(i);
        true
    }
}

//! Cakes and candles (`CakeBlock`, `CandleCakeBlock`, `CandleBlock`, `AbstractCandleBlock`).
//!
//! * A cake is eaten one bite at a time: `bites` 0 to 6, the seventh bite removes it. A bite gives
//!   2 food and 0.1 saturation modifier (`FoodData.eat(2, 0.1)`: 0.4 saturation) and only works
//!   for a hungry player or one who cannot be hurt (`Player.canEat(false)`).
//! * A candle used on an uneaten cake makes a candle cake of its colour. Eating from a candle
//!   cake leaves a cake with one bite and drops the candle.
//! * An empty hand puts out a lit candle (a candle cake only when its top half was clicked).
//! * Water puts a lit candle out (waterlogging it, a water splash potion), a burning projectile
//!   lights one that is not waterlogged. Flint and steel, fire charges and dispensers light
//!   candles through [`composter_blocks::ignition`].

use composter_data::{blocks, items, loot::LootContext, tags};
use composter_world::{BlockPos, BlockState, Face};

use super::Game;
use super::blocks::ContainerFate;
use super::fluids::{property, with_property};
use super::sculk::{GameEvent, Source, sensors::block_centre};
use crate::session::{GameMode, Hand, MAX_FOOD};

const CAKE: &str = "minecraft:cake";
/// `CakeBlock.MAX_BITES`.
const LAST_BITE: u8 = 6;

fn is_candle(state: BlockState) -> bool {
    tags::block_has_tag(state, "candles")
}

fn is_candle_cake(state: BlockState) -> bool {
    tags::block_has_tag(state, "candle_cakes")
}

/// The candle cake of a candle block (`CandleCakeBlock.byCandle`), as its default state.
fn candle_cake_of(candle: &str) -> Option<BlockState> {
    blocks::default_state(&format!("{candle}_cake"))
}

impl Game {
    /// The part of a right click on a cake or a candle block that the generic block use does
    /// not cover. True when the click was used.
    pub(super) fn use_cake_or_candle(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        state: BlockState,
        item: Option<u32>,
        cursor: [f32; 3],
    ) -> bool {
        let name = blocks::name(state).unwrap_or("");
        if name == CAKE {
            // `CakeBlock.useItemOn`: a candle on an uneaten cake.
            if let Some(item) = item
                && tags::item_has_tag(item, "candles")
                && property(state, "bites") == Some("0")
                && let Some(candle) = items::name(item)
                && let Some(cake) = candle_cake_of(candle)
            {
                self.consume_hand_item(i, hand);
                self.block_sound(pos, "block.cake.add_candle", 1.0, 1.0, None);
                self.apply_block_changes(&[(pos, cake)], ContainerFate::Drop);
                self.player_block_event(i, pos);
                self.award_item_stat(i, super::stats::StatType::Used, item, 1);
                return true;
            }
            return hand == Hand::Main && self.eat_cake(i, pos, state);
        }
        if is_candle_cake(state) {
            if item.is_some_and(|item| {
                matches!(
                    items::name(item),
                    Some("minecraft:flint_and_steel" | "minecraft:fire_charge")
                )
            }) {
                return false;
            }
            // `CandleCakeBlock.candleHit`: the click landed on the upper half.
            if item.is_none() && cursor[1] > 0.5 && property(state, "lit") == Some("true") {
                self.extinguish_candle(Some(i), pos, state);
                return true;
            }
            if hand != Hand::Main {
                return false;
            }
            // `CandleCakeBlock.useWithoutItem`: eat from the cake under the candle.
            let Some(bitten) = blocks::default_state(CAKE).and_then(|cake| with_property(cake, "bites", "0")) else {
                return false;
            };
            if !self.can_eat_cake(i) {
                return false;
            }
            self.eat_bite(i, pos, bitten);
            self.drop_loot(pos, state, &LootContext::player(None, false, 0), &[]);
            return true;
        }
        if is_candle(state)
            && item.is_none()
            && self.players[i].game_mode != GameMode::Adventure
            && property(state, "lit") == Some("true")
        {
            self.extinguish_candle(Some(i), pos, state);
            return true;
        }
        false
    }

    /// `Player.canEat(false)`: a hungry player or one who cannot be hurt.
    fn can_eat_cake(&self, i: usize) -> bool {
        let p = &self.players[i];
        p.game_mode == GameMode::Creative || p.food < MAX_FOOD
    }

    fn eat_cake(&mut self, i: usize, pos: BlockPos, state: BlockState) -> bool {
        if !self.can_eat_cake(i) {
            return false;
        }
        self.eat_bite(i, pos, state);
        true
    }

    /// `CakeBlock.eat` for a player who can eat: food, the statistic, the sound-less game event
    /// and the next stage of `state`, a cake (the last bite removes it).
    fn eat_bite(&mut self, i: usize, pos: BlockPos, state: BlockState) {
        let uuid = self.players[i].profile.uuid;
        self.award_custom(i, "eat_cake_slice", 1);
        let food = self.players[i].food.saturating_add(2).min(MAX_FOOD);
        // `FoodConstants.saturationByModifier(2, 0.1)`.
        let saturation = (self.players[i].saturation + 2.0 * 0.1 * 2.0).clamp(0.0, f32::from(food));
        self.change_food_with_event(i, food, Some(saturation));
        self.game_event(GameEvent::Eat, block_centre(pos), Source::entity(uuid));
        let bites: u8 = property(state, "bites").and_then(|v| v.parse().ok()).unwrap_or(0);
        if bites < LAST_BITE {
            if let Some(next) = with_property(state, "bites", &(bites + 1).to_string()) {
                self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
            }
        } else {
            self.apply_block_changes(&[(pos, BlockState::AIR)], ContainerFate::Drop);
            self.game_event(GameEvent::BlockDestroy, block_centre(pos), Source::entity(uuid));
        }
    }

    fn player_block_event(&mut self, i: usize, pos: BlockPos) {
        let uuid = self.players[i].profile.uuid;
        self.game_event(GameEvent::BlockChange, block_centre(pos), Source::entity(uuid));
    }

    /// `AbstractCandleBlock.extinguish`: the candle goes out with a hiss.
    pub(super) fn extinguish_candle(&mut self, player: Option<usize>, pos: BlockPos, state: BlockState) {
        let Some(out) = with_property(state, "lit", "false") else {
            return;
        };
        self.apply_block_changes(&[(pos, out)], ContainerFate::Drop);
        self.block_sound(pos, "block.candle.extinguish", 1.0, 1.0, None);
        let source = player.map_or_else(Source::none, |i| Source::entity(self.players[i].profile.uuid));
        self.game_event(GameEvent::BlockChange, block_centre(pos), source);
    }

    /// `AbstractCandleBlock.onProjectileHit`: a burning projectile lights a candle that is not
    /// waterlogged and not lit already.
    pub(super) fn burning_projectile_hit(&mut self, owner: i32, pos: BlockPos) {
        if self.entity_under_spawn_protection(owner, pos) {
            return;
        }
        let Some(state) = self.block_at(pos) else {
            return;
        };
        // CampfireBlock and TntBlock check Projectile.mayInteract, independently
        // of projectiles_can_break_blocks (which governs physical breakage).
        let campfire = super::campfire::is_campfire(state);
        let tnt = blocks::name(state) == Some("minecraft:tnt");
        if (campfire || tnt) && !self.projectile_may_interact(owner, pos) {
            return;
        }
        if tnt {
            self.ignite_tnt_block(pos, super::tnt::Prime::Projectile);
            return;
        }
        let can_light = (is_candle(state) || is_candle_cake(state) || campfire)
            && property(state, "lit") == Some("false")
            && property(state, "waterlogged") != Some("true");
        if can_light && let Some(lit) = with_property(state, "lit", "true") {
            self.apply_block_changes(&[(pos, lit)], ContainerFate::Drop);
        }
    }

    /// `AbstractThrownPotion.douseFire` for the blocks around where a water potion hit: fire
    /// is destroyed, lit candles and lit campfires go out.
    pub(super) fn splash_douse_fire(&mut self, owner: i32, hit: BlockPos, face: Face) {
        if self.entity_under_spawn_protection(owner, hit) {
            return;
        }
        let at = face.offset(hit);
        let back = match face {
            Face::Up => Face::Down,
            Face::Down => Face::Up,
            Face::North => Face::South,
            Face::South => Face::North,
            Face::West => Face::East,
            Face::East => Face::West,
        };
        let mut cells = vec![at, back.offset(at)];
        for side in [Face::North, Face::South, Face::West, Face::East] {
            cells.push(side.offset(at));
        }
        for cell in cells {
            let Some(state) = self.block_at(cell) else {
                continue;
            };
            if tags::block_has_tag(state, "fire") {
                self.apply_block_changes(&[(cell, BlockState::AIR)], ContainerFate::Drop);
            } else if (is_candle(state) || is_candle_cake(state)) && property(state, "lit") == Some("true") {
                self.extinguish_candle(None, cell, state);
            } else if super::campfire::is_campfire(state)
                && super::campfire::is_lit(state)
                && let Some(out) = with_property(state, "lit", "false")
            {
                self.block_sound(cell, "block.fire.extinguish", 1.0, 1.0, None);
                self.apply_block_changes(&[(cell, out)], ContainerFate::Drop);
            }
        }
    }
}

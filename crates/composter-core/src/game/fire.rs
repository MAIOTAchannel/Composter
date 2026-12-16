//! Fire: the `fire` block (`FireBlock`), burning entities (`Entity.remainingFireTicks`) and the
//! fire lava starts (`LavaFluid.randomTick`).
//!
//! * Placing fire (flint and steel, fire charge, dispensers, spreading) goes through the block
//!   rules of `composter-blocks` ([`composter_blocks::ignition`], [`composter_blocks::fire_state`]); every fire
//!   that appears gets its first scheduled tick from [`Game::fire_block_changed`], which
//!   `write_block` calls. The scheduled tick list is the one the chunks persist, so burning
//!   fire survives a restart.
//! * A fire tick ([`Game::tick_fire_block`]) ages the fire, lets it burn out, burns the
//!   flammable neighbours (igniting TNT) and spreads to empty cells next to flammable blocks,
//!   with the per-block odds of `FireBlock.bootStrap` ([`table`]). Rain puts fire out unless it
//!   sits on `#infiniburn_overworld` blocks (netherrack, magma blocks). Burned blocks are
//!   removed without drops (the cascade still pops what hangs on them).
//! * Entities carry fire ticks (players: `Player::fire_ticks`; mobs and items:
//!   `EntityCommon::fire`, which is also what the entity storage keeps). A burning entity takes
//!   1 damage every 20 ticks (`on_fire`), is extinguished in water and in rain, and ignites for
//!   8 seconds while it stands in a fire block (`in_fire` damage 1, 2 for soul fire).
//!   [`Game::set_on_fire`] is the entry point for ranged weapons (flame arrows) and lightning.
//!
//! Not modelled: fire resistance (there are no potion effects), fire-immune species, damage to
//! entities standing in lava, the `doFireTick` rule (fire always ticks) and the
//! `fire_spread_radius_around_player` rule.

use std::collections::HashMap;
use std::sync::OnceLock;

use composter_data::blocks::{self, FluidKind};
use composter_data::tags::block_has_tag;
use composter_world::{BlockPos, BlockState, Difficulty, Face};

use super::Game;
use super::blocks::ContainerFate;
use super::phys::Bx;
use super::rng::Rng;
use super::weather::Precipitation;
use crate::extension::{DamageCause, EntityRef, Event, IgniteCause};
use crate::session::GameMode;

mod table;

const FIRE: &str = "minecraft:fire";
const SOUL_FIRE: &str = "minecraft:soul_fire";
/// `FireBlock.MAX_AGE`.
const MAX_AGE: i32 = 15;
/// `Entity.igniteForSeconds(8)` of `BaseFireBlock.fireIgnite`.
const FIRE_IGNITE_TICKS: i32 = 8 * 20;
/// Hit points of a dropped item (`ItemEntity` health).
pub(super) const ITEM_HEALTH: f32 = 5.0;

/// The random stream of fire (its own, so fire never shifts drops and item motion).
pub(super) struct Fire {
    pub rng: Rng,
}

impl Fire {
    pub fn new(seed: i64) -> Self {
        Self {
            rng: Rng::new(seed ^ 0x0F12_E5A1_77B3_C9D5),
        }
    }
}

/// `(igniteOdds, burnOdds)` by block id.
fn odds_table() -> &'static HashMap<u16, (i32, i32)> {
    static TABLE: OnceLock<HashMap<u16, (i32, i32)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        table::FLAMMABLE
            .iter()
            .filter_map(|&(name, ignite, burn)| {
                let id = blocks::block_id_by_name(&format!("minecraft:{name}"))?;
                Some((id, (i32::from(ignite), i32::from(burn))))
            })
            .collect()
    })
}

fn waterlogged(state: BlockState) -> bool {
    blocks::properties(state).any(|p| p == ("waterlogged", "true"))
}

/// `(igniteOdds, burnOdds)` of a state (0 for waterlogged blocks).
pub(super) fn flammability(state: BlockState) -> (i32, i32) {
    let Some(id) = blocks::block_id(state) else {
        return (0, 0);
    };
    match odds_table().get(&id) {
        Some(&odds) if !waterlogged(state) => odds,
        _ => (0, 0),
    }
}

pub(super) fn can_burn(state: BlockState) -> bool {
    flammability(state).0 > 0
}

fn age_of(state: BlockState) -> i32 {
    blocks::properties(state)
        .find(|(k, _)| *k == "age")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0)
}

fn offset(pos: BlockPos, face: Face) -> BlockPos {
    face.offset(pos)
}

const ALL_FACES: [Face; 6] = [
    Face::Down,
    Face::Up,
    Face::North,
    Face::South,
    Face::West,
    Face::East,
];

/// The biomes with `gameplay/increased_fire_burnout`.
fn increased_burnout(biome: &str) -> bool {
    matches!(
        biome.strip_prefix("minecraft:").unwrap_or(biome),
        "bamboo_jungle"
            | "frozen_peaks"
            | "jagged_peaks"
            | "jungle"
            | "mangrove_swamp"
            | "mushroom_fields"
            | "snowy_slopes"
            | "swamp"
    )
}

impl Game {
    /// Called by `write_block` after a state change: new fire gets its first tick.
    pub(super) fn fire_block_changed(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        if blocks::name(new) == Some(FIRE) && blocks::name(old) != Some(FIRE) {
            self.schedule_fire_tick(pos);
        }
    }

    /// `FireBlock.getFireTickDelay`: 30 to 39 ticks.
    pub(super) fn schedule_fire_tick(&mut self, pos: BlockPos) {
        let delay = 30 + u64::from(self.fire.rng.below(10));
        self.chunks.schedule_tick(pos, FIRE, delay);
    }

    pub(super) fn block_or_air(&self, pos: BlockPos) -> BlockState {
        self.block_at(pos).unwrap_or(BlockState::AIR)
    }

    /// `ServerLevel.canSpreadFireAround`: a player within `fire_spread_radius_around_player`.
    pub(super) fn can_spread_fire_around(&self, pos: BlockPos) -> bool {
        let (x, y, z) = (
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        );
        let radius = self.rule_int(composter_world::gamerules::Rule::FireSpreadRadiusAroundPlayer);
        if radius == -1 {
            return true;
        }
        let radius = f64::from(radius);
        self.players.iter().any(|p| {
            p.here
                && !p.closing
                && p.game_mode != GameMode::Spectator
                && (p.position.x - x).powi(2)
                    + (p.position.y - y).powi(2)
                    + (p.position.z - z).powi(2)
                    < radius * radius
        })
    }

    /// `Level.isRainingAt`.
    pub(super) fn rains_at(&self, pos: BlockPos) -> bool {
        self.precipitation_at(pos) == Precipitation::Rain
    }

    /// `FireBlock.isNearRain`.
    fn near_rain(&self, pos: BlockPos) -> bool {
        self.rains_at(pos)
            || [Face::West, Face::East, Face::North, Face::South]
                .into_iter()
                .any(|f| self.rains_at(offset(pos, f)))
    }

    /// `FireBlock.isValidFireLocation`: something around burns.
    fn valid_fire_location(&self, pos: BlockPos) -> bool {
        ALL_FACES
            .into_iter()
            .any(|f| can_burn(self.block_or_air(offset(pos, f))))
    }

    fn sturdy_below(&self, pos: BlockPos) -> bool {
        composter_blocks::is_face_sturdy(self.block_or_air(offset(pos, Face::Down)), Face::Up)
    }

    /// `FireBlock.canSurvive`.
    fn fire_can_survive(&self, pos: BlockPos) -> bool {
        self.sturdy_below(pos) || self.valid_fire_location(pos)
    }

    /// `LightningBolt.spawnFire(4)` on Normal and Hard: fire at the strike and at up to four
    /// random neighbours (in a 3x3x3 cube) where the cell is air and the fire can stand.
    pub(super) fn lightning_spawn_fire(&mut self, at: BlockPos) -> i32 {
        if matches!(
            self.world.difficulty,
            Difficulty::Peaceful | Difficulty::Easy
        ) {
            return 0;
        }
        let mut set = 0;
        let mut cells = vec![at];
        for _ in 0..4 {
            let d = |r: &mut Rng| r.below(3) as i32 - 1;
            let (dx, dy, dz) = (
                d(&mut self.fire.rng),
                d(&mut self.fire.rng),
                d(&mut self.fire.rng),
            );
            cells.push(BlockPos::new(at.x + dx, at.y + dy, at.z + dz));
        }
        for pos in cells {
            if self.block_at(pos).is_some_and(|b| b.is_air())
                && self.fire_can_survive(pos)
                && let Some(fire) = composter_blocks::fire_state(self, pos)
            {
                self.set_fire_block(pos, None, IgniteCause::Lightning, fire);
                set += 1;
            }
        }
        set
    }

    /// `FireBlock.getStateWithAge`.
    fn fire_with_age(&self, pos: BlockPos, age: i32) -> Option<BlockState> {
        let state = composter_blocks::fire_state(self, pos)?;
        if blocks::name(state) != Some(FIRE) {
            return Some(state);
        }
        let age = age.to_string();
        let mut props: Vec<(&str, &str)> = blocks::properties(state).collect();
        props.retain(|(k, _)| *k != "age");
        props.push(("age", &age));
        blocks::state_from_properties(FIRE, &props)
    }

    /// Fires [`Event::BlockIgnite`]; false when a plugin vetoed the fire.
    pub(super) fn ignite_allowed(
        &mut self,
        pos: BlockPos,
        source: Option<BlockPos>,
        cause: IgniteCause,
        state: BlockState,
    ) -> bool {
        let mut event = Event::BlockIgnite {
            pos,
            source,
            cause,
            state,
            cancelled: false,
        };
        self.fire(&mut event);
        !matches!(
            event,
            Event::BlockIgnite {
                cancelled: true,
                ..
            }
        )
    }

    /// Sets fire at `pos` unless a plugin vetoes it.
    pub(super) fn set_fire_block(
        &mut self,
        pos: BlockPos,
        source: Option<BlockPos>,
        cause: IgniteCause,
        state: BlockState,
    ) {
        if self.ignite_allowed(pos, source, cause, state) {
            self.apply_block_changes(&[(pos, state)], ContainerFate::Drop);
        }
    }

    /// A fire block going out (`BlockFadeEvent`).
    fn fade_fire(&mut self, pos: BlockPos) {
        if self.block_change_allowed(
            crate::extension::BlockChangeKind::Fade,
            pos,
            BlockState::AIR,
            None,
        ) {
            self.remove_block_quietly(pos);
        }
    }

    fn remove_block_quietly(&mut self, pos: BlockPos) {
        self.apply_block_changes(&[(pos, BlockState::AIR)], ContainerFate::Drop);
    }

    /// `FireBlock.getIgniteOdds(level, pos)` of an empty cell: the best odds around it.
    fn ignite_odds_at(&self, pos: BlockPos) -> i32 {
        if !self.block_or_air(pos).is_air() {
            return 0;
        }
        ALL_FACES
            .into_iter()
            .map(|f| flammability(self.block_or_air(offset(pos, f))).0)
            .max()
            .unwrap_or(0)
    }

    /// `FireBlock.checkBurnOut`.
    fn check_burn_out(&mut self, fire_pos: BlockPos, pos: BlockPos, chance: i32, age: i32) {
        let old = self.block_or_air(pos);
        let odds = flammability(old).1;
        if (self.fire.rng.below(chance as u32) as i32) >= odds {
            return;
        }
        let mut event = Event::BlockBurn {
            pos,
            igniter: Some(fire_pos),
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(
            event,
            Event::BlockBurn {
                cancelled: true,
                ..
            }
        ) {
            return;
        }
        if (self.fire.rng.below((age + 10) as u32) as i32) < 5 && !self.rains_at(pos) {
            let new_age = (age + self.fire.rng.below(5) as i32 / 4).min(MAX_AGE);
            if let Some(fire) = self.fire_with_age(pos, new_age) {
                self.apply_block_changes(&[(pos, fire)], ContainerFate::Drop);
            }
        } else {
            self.remove_block_quietly(pos);
        }
        if blocks::name(old) == Some("minecraft:tnt") {
            self.prime_tnt(pos, super::tnt::Prime::Fire(fire_pos));
        }
    }

    /// `FireBlock.tick`: runs when the scheduled tick of a fire block is due.
    pub(super) fn tick_fire_block(&mut self, pos: BlockPos, state: BlockState) {
        self.schedule_fire_tick(pos);
        if !self.can_spread_fire_around(pos) {
            return;
        }
        if !self.fire_can_survive(pos) {
            self.fade_fire(pos);
            return;
        }
        let below = self.block_or_air(offset(pos, Face::Down));
        let infiniburn = block_has_tag(below, "infiniburn_overworld");
        let age = age_of(state);
        let raining = self.raining_here();
        if !infiniburn
            && raining
            && self.near_rain(pos)
            && self.fire.rng.next_f32() < 0.2 + age as f32 * 0.03
        {
            self.fade_fire(pos);
            return;
        }
        let new_age = MAX_AGE.min(age + self.fire.rng.below(3) as i32 / 2);
        if new_age != age
            && let Some(aged) = self.fire_with_age(pos, new_age)
            && aged != state
        {
            self.put_block(pos, aged);
        }
        if !infiniburn {
            if !self.valid_fire_location(pos) {
                if !self.sturdy_below(pos) || age > 3 {
                    self.fade_fire(pos);
                }
                return;
            }
            if age == MAX_AGE && self.fire.rng.below(4) == 0 && !can_burn(below) {
                self.fade_fire(pos);
                return;
            }
        }
        let burnout = self
            .biome_at(pos)
            .is_some_and(|biome| increased_burnout(&biome));
        let extra = if burnout { -50 } else { 0 };
        for (face, chance) in [
            (Face::East, 300),
            (Face::West, 300),
            (Face::Down, 250),
            (Face::Up, 250),
            (Face::North, 300),
            (Face::South, 300),
        ] {
            self.check_burn_out(pos, offset(pos, face), chance + extra, age);
        }
        let difficulty = match self.world.difficulty {
            Difficulty::Peaceful => 0,
            Difficulty::Easy => 1,
            Difficulty::Normal => 2,
            Difficulty::Hard => 3,
        };
        for dx in -1..=1 {
            for dz in -1..=1 {
                for dy in -1..=4 {
                    if dx == 0 && dy == 0 && dz == 0 {
                        continue;
                    }
                    let mut rate = 100;
                    if dy > 1 {
                        rate += (dy - 1) * 100;
                    }
                    let test = BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz);
                    let ignite = self.ignite_odds_at(test);
                    if ignite <= 0 {
                        continue;
                    }
                    let mut odds = (ignite + 40 + difficulty * 7) / (age + 30);
                    if burnout {
                        odds /= 2;
                    }
                    if odds > 0
                        && self.fire.rng.below(rate as u32) as i32 <= odds
                        && (!raining || !self.near_rain(test))
                    {
                        let spread_age = MAX_AGE.min(age + self.fire.rng.below(5) as i32 / 4);
                        if let Some(fire) = self.fire_with_age(test, spread_age) {
                            self.set_fire_block(test, Some(pos), IgniteCause::Spread, fire);
                        }
                    }
                }
            }
        }
    }

    /// `LavaFluid.randomTick` for the lava block at `pos`.
    pub(super) fn lava_random_tick(&mut self, pos: BlockPos) {
        if !self.can_spread_fire_around(pos) {
            return;
        }
        let passes = self.fire.rng.below(3);
        if passes > 0 {
            let mut test = pos;
            for _ in 0..passes {
                test = BlockPos::new(
                    test.x + self.fire.rng.below(3) as i32 - 1,
                    test.y + 1,
                    test.z + self.fire.rng.below(3) as i32 - 1,
                );
                let Some(state) = self.block_at(test) else {
                    return;
                };
                if state.is_air() {
                    if ALL_FACES
                        .into_iter()
                        .any(|f| can_burn(self.block_or_air(offset(test, f))))
                    {
                        if let Some(fire) = composter_blocks::fire_state(self, test) {
                            self.set_fire_block(test, Some(pos), IgniteCause::Lava, fire);
                        }
                        return;
                    }
                } else if block_has_tag(state, "blocks_lava_fire_spread") {
                    return;
                }
            }
        } else {
            for _ in 0..3 {
                let test = BlockPos::new(
                    pos.x + self.fire.rng.below(3) as i32 - 1,
                    pos.y,
                    pos.z + self.fire.rng.below(3) as i32 - 1,
                );
                let above = offset(test, Face::Up);
                let (Some(here), Some(over)) = (self.block_at(test), self.block_at(above)) else {
                    return;
                };
                if over.is_air()
                    && can_burn(here)
                    && let Some(fire) = composter_blocks::fire_state(self, test)
                {
                    self.set_fire_block(above, Some(pos), IgniteCause::Lava, fire);
                }
            }
        }
    }

    // ---- burning entities ----

    /// `Entity.igniteForTicks` by entity id (players, mobs, dropped items). False for an
    /// entity that does not burn (unknown id, dead, spectators).
    pub(super) fn set_on_fire(&mut self, entity_id: i32, ticks: i32) -> bool {
        self.set_on_fire_by(entity_id, ticks, None)
    }

    /// [`Self::set_on_fire`] lit by `combuster` (an attacker, a flaming arrow's shooter).
    /// Fires [`Event::EntityCombust`] first: a plugin may shorten, extend or veto the fire.
    pub(super) fn set_on_fire_by(
        &mut self,
        entity_id: i32,
        ticks: i32,
        combuster: Option<i32>,
    ) -> bool {
        let entity = match self
            .players
            .iter()
            .find(|p| p.entity_id == entity_id && !p.dead && !p.closing)
        {
            Some(p) => Some(EntityRef::Player(p.profile.uuid)),
            None => (self.mobs.contains_key(&entity_id) || self.items.contains_key(&entity_id))
                .then_some(EntityRef::Entity(entity_id)),
        };
        let mut ticks = ticks;
        if let Some(entity) = entity {
            let mut event = Event::EntityCombust {
                entity,
                ticks,
                combuster,
                cancelled: false,
            };
            self.fire(&mut event);
            let Event::EntityCombust {
                ticks: new_ticks,
                cancelled,
                ..
            } = event
            else {
                return false;
            };
            if cancelled {
                return false;
            }
            ticks = new_ticks;
        }
        self.ignite_entity(entity_id, ticks)
    }

    fn ignite_entity(&mut self, entity_id: i32, ticks: i32) -> bool {
        if let Some(p) = self
            .players
            .iter_mut()
            .find(|p| p.entity_id == entity_id && !p.dead && !p.closing)
        {
            if p.game_mode == GameMode::Spectator {
                return false;
            }
            p.fire_ticks = p.fire_ticks.max(ticks);
            return true;
        }
        if let Some(mob) = self.mobs.get_mut(&entity_id) {
            if !mob.alive() || mob.fire_immune() {
                return false;
            }
            mob.ai.fire_ticks = mob.ai.fire_ticks.max(ticks.max(0) as u32);
            return true;
        }
        if let Some(item) = self.items.get_mut(&entity_id) {
            item.common.fire = item.common.fire.max(ticks.min(i16::MAX as i32) as i16);
            return true;
        }
        false
    }

    /// `BaseFireBlock.fireIgnite` for the remaining fire ticks `ticks` of an entity.
    fn after_fire_ignite(ticks: i32, player: bool, rng: &mut Rng) -> i32 {
        let mut ticks = ticks;
        if ticks < 0 {
            ticks += 1;
        } else if player {
            ticks += 1 + rng.below(2) as i32;
        }
        if ticks >= 0 {
            ticks = ticks.max(FIRE_IGNITE_TICKS);
        }
        ticks
    }

    /// Whether any cell of `bx` (shrunk a little, like `checkInsideBlocks`) holds fire; the
    /// strongest fire damage found (soul fire 2, fire 1).
    fn fire_damage_in(&self, bx: &Bx) -> Option<f32> {
        let shrink = 1.0e-5;
        let lo = |a: usize| (bx.min[a] + shrink).floor() as i32;
        let hi = |a: usize| (bx.max[a] - shrink).floor() as i32;
        let mut found: Option<f32> = None;
        for y in lo(1)..=hi(1) {
            for z in lo(2)..=hi(2) {
                for x in lo(0)..=hi(0) {
                    match self.block_at(BlockPos::new(x, y, z)).and_then(blocks::name) {
                        Some(FIRE) => found = Some(found.unwrap_or(0.0).max(1.0)),
                        Some(SOUL_FIRE) => found = Some(found.unwrap_or(0.0).max(2.0)),
                        _ => {}
                    }
                }
            }
        }
        found
    }

    /// `EntityCombustByBlockEvent` for the entity `id` that a fire block in `bx` sets alight: `before` is
    /// its fire ticks, `after` what the fire would make of them. The ticks to keep.
    fn ignite_by_fire_block(&mut self, bx: &Bx, id: i32, before: i32, after: i32) -> i32 {
        if !self.wants(crate::extension::interest::COMBUST_BLOCK) {
            return after;
        }
        let shrink = 1.0e-5;
        let lo = |a: usize| (bx.min[a] + shrink).floor() as i32;
        let hi = |a: usize| (bx.max[a] - shrink).floor() as i32;
        let mut at = None;
        'search: for y in lo(1)..=hi(1) {
            for z in lo(2)..=hi(2) {
                for x in lo(0)..=hi(0) {
                    let pos = BlockPos::new(x, y, z);
                    if matches!(self.block_at(pos).and_then(blocks::name), Some(FIRE | SOUL_FIRE)) {
                        at = Some(pos);
                        break 'search;
                    }
                }
            }
        }
        let Some(pos) = at else {
            return after;
        };
        // `BaseFireBlock.entityInside` lights the entity for 8 seconds.
        match self.combust_by_block(pos, id, 8.0) {
            None => before,
            Some(seconds) if (seconds - 8.0).abs() < 1.0e-6 => after,
            Some(seconds) => before.max((seconds * 20.0).ceil() as i32),
        }
    }

    /// The strongest campfire damage in the cells `bx` overlaps (`CampfireBlock.entityInside`).
    fn campfire_damage_in(&self, bx: &Bx) -> Option<f32> {
        let shrink = 1.0e-5;
        let lo = |a: usize| (bx.min[a] + shrink).floor() as i32;
        let hi = |a: usize| (bx.max[a] - shrink).floor() as i32;
        let mut found: Option<f32> = None;
        for y in lo(1)..=hi(1) {
            for z in lo(2)..=hi(2) {
                for x in lo(0)..=hi(0) {
                    let damage = self
                        .block_at(BlockPos::new(x, y, z))
                        .and_then(super::campfire::fire_damage);
                    found = match (found, damage) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        (a, b) => a.or(b),
                    };
                }
            }
        }
        found
    }

    /// Whether water covers the lower part of `bx` (`Entity.isInWater`, simplified to the
    /// fluid height of the cells the box overlaps).
    pub(super) fn box_in_water(&self, bx: &Bx) -> bool {
        let shrink = 1.0e-3;
        let lo = |a: usize| (bx.min[a] + shrink).floor() as i32;
        let hi = |a: usize| (bx.max[a] - shrink).floor() as i32;
        for y in lo(1)..=hi(1) {
            for z in lo(2)..=hi(2) {
                for x in lo(0)..=hi(0) {
                    let pos = BlockPos::new(x, y, z);
                    let Some(fluid) = self.block_at(pos).and_then(blocks::fluid) else {
                        continue;
                    };
                    if fluid.kind != FluidKind::Water {
                        continue;
                    }
                    let covered = self
                        .block_at(offset(pos, Face::Up))
                        .and_then(blocks::fluid)
                        .is_some_and(|f| f.kind == FluidKind::Water);
                    let top = f64::from(y)
                        + if covered {
                            1.0
                        } else {
                            f64::from(fluid.amount) / 9.0
                        };
                    if top > bx.min[1] {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// `Entity.isInRain`: rain at the feet or at the top of the box.
    pub(super) fn box_in_rain(&self, bx: &Bx) -> bool {
        let cell = |y: f64| {
            BlockPos::new(
                ((bx.min[0] + bx.max[0]) / 2.0).floor() as i32,
                y.floor() as i32,
                ((bx.min[2] + bx.max[2]) / 2.0).floor() as i32,
            )
        };
        self.raining_here() && (self.rains_at(cell(bx.min[1])) || self.rains_at(cell(bx.max[1])))
    }

    /// One tick of burning for every entity: standing in fire, water and rain, the damage
    /// every 20 ticks, and the on-fire flag that observers see.
    pub(super) fn tick_entity_fire(&mut self) {
        // Players.
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if !p.here || p.closing || p.dead || p.game_mode == GameMode::Spectator {
                continue;
            }
            let bx = super::items::player_box(p);
            let (mut ticks, id) = (p.fire_ticks, p.entity_id);
            let in_water = self.box_in_water(&bx);
            let in_rain = self.box_in_rain(&bx);
            let fire_damage = self.fire_damage_in(&bx);
            let campfire = self.campfire_damage_in(&bx);
            let mut burn_damage = false;
            if in_water {
                ticks = ticks.min(0);
            }
            if let Some(damage) = fire_damage {
                let ignited = Self::after_fire_ignite(ticks, true, &mut self.fire.rng);
                ticks = self.ignite_by_fire_block(&bx, id, ticks, ignited);
                self.damage_player(i, DamageCause::Fire, damage);
            }
            if let Some(damage) = campfire {
                self.damage_player(i, DamageCause::Fire, damage);
            }
            if in_rain || (ticks > 0 && self.cauldron_extinguish(&bx, Some(i))) {
                ticks = ticks.min(0);
            }
            if ticks > 0 {
                burn_damage = ticks % 20 == 0;
                ticks -= 1;
            }
            let Some(p) = self.players.get_mut(i).filter(|p| p.entity_id == id) else {
                continue;
            };
            p.fire_ticks = ticks;
            if burn_damage {
                self.damage_player(i, DamageCause::OnFire, 1.0);
            }
            self.sync_player_fire(i);
        }
        // Mobs.
        let ids: Vec<i32> = self.mobs.keys().copied().collect();
        for id in ids {
            let Some(mob) = self.mobs.get(&id).filter(|m| m.alive()) else {
                continue;
            };
            if !self.chunks.is_loaded(mob.position.chunk()) {
                continue;
            }
            // Water, the burn tick and its damage are `tick_burning`'s; this adds fire blocks
            // and rain.
            let immune = mob.fire_immune();
            let (bx, position, mut ticks) = (
                mob.bbox(),
                mob.position,
                mob.ai.fire_ticks.min(i32::MAX as u32) as i32,
            );
            let in_rain = self.box_in_rain(&bx);
            let fire_damage = self.fire_damage_in(&bx).filter(|_| !immune);
            if let Some(damage) = fire_damage {
                let ignited = Self::after_fire_ignite(ticks, false, &mut self.fire.rng);
                ticks = self.ignite_by_fire_block(&bx, id, ticks, ignited);
                self.hurt_mob(id, position, damage);
            }
            if !immune && let Some(damage) = self.campfire_damage_in(&bx) {
                self.hurt_mob(id, position, damage);
            }
            if in_rain || (ticks > 0 && !immune && self.cauldron_extinguish(&bx, None)) {
                ticks = 0;
            }
            if let Some(mob) = self.mobs.get_mut(&id) {
                mob.ai.fire_ticks = ticks.max(0) as u32;
            }
        }
        // Dropped items.
        let ids: Vec<i32> = self.items.keys().copied().collect();
        for id in ids {
            let Some(item) = self.items.get(&id) else {
                continue;
            };
            if !self.chunks.is_loaded(item.position.chunk()) {
                continue;
            }
            let (bx, mut ticks) = (item.bbox(), i32::from(item.common.fire));
            let in_water = self.box_in_water(&bx);
            let in_rain = self.box_in_rain(&bx);
            let fire_damage = self.fire_damage_in(&bx);
            let mut damage = 0.0;
            if in_water {
                ticks = ticks.min(0);
            }
            if let Some(amount) = fire_damage {
                let ignited = Self::after_fire_ignite(ticks, false, &mut self.fire.rng);
                ticks = self.ignite_by_fire_block(&bx, id, ticks, ignited);
                damage += amount;
            }
            if in_rain || (ticks > 0 && self.cauldron_extinguish(&bx, None)) {
                ticks = ticks.min(0);
            }
            if ticks > 0 {
                if ticks % 20 == 0 {
                    damage += 1.0;
                }
                ticks -= 1;
            }
            let Some(item) = self.items.get_mut(&id) else {
                continue;
            };
            item.common.fire = ticks.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            if damage > 0.0 {
                self.damage_item(id, damage);
            }
        }
    }

    /// Hurts a dropped item; it is destroyed when its health runs out.
    pub(super) fn damage_item(&mut self, id: i32, amount: f32) -> bool {
        let Some(item) = self.items.get_mut(&id) else {
            return false;
        };
        item.health -= amount;
        if item.health <= 0.0 {
            self.announce_removal(id, "DEATH", None);
            self.items.remove(&id);
            return true;
        }
        false
    }

    /// Tells observers (and the player) when a player starts or stops burning.
    fn sync_player_fire(&mut self, i: usize) {
        let p = &mut self.players[i];
        let burning = p.fire_ticks > 0;
        if burning == p.fire_synced {
            return;
        }
        p.fire_synced = burning;
        let update = p.flags_synced.update(p.entity_id, burning);
        let id = p.entity_id;
        p.send(update.clone());
        for observer in self.players.iter_mut() {
            if observer.visible.contains(&id) {
                observer.send(update.clone());
            }
        }
    }
}

//! The dolphin (`Dolphin`): swimming with a swimming player, leading to treasure and drying out.
//!
//! * `DolphinSwimWithPlayerGoal` (priority 2, speed modifier 4.0): the nearest player within 10 blocks
//!   (`TargetingConditions.forNonCombat().range(10.0).ignoreLineOfSight()`, scaled by the player's
//!   visibility) who is swimming and not the dolphin's target. The dolphin gives the player Dolphin's
//!   Grace (100 ticks) when the goal starts, then every tick with a 1 in 6 chance while the player
//!   still swims; it swims to within 2.5 blocks and stops when the player is 16 blocks away or stops
//!   swimming. The client applies the swim speed itself from the synchronised effect.
//! * `DolphinSwimToTreasureGoal` (priority 1, not interruptable): a dolphin fed a fish (`GotFish`)
//!   looks for the nearest structure of `#minecraft:dolphin_located` (ocean ruins and shipwrecks)
//!   within 50 spacings, shows happy villager particles (entity event 38) and swims towards it
//!   (speed modifier 1.3) in hops of `DefaultRandomPos.getPosTowards` until it is within 4 blocks of
//!   the structure; when none is found, it gives up. The goal then ends with `GotFish` cleared.
//! * `tick`: a dolphin out of water and rain loses 1 of its 2400 moistness per tick and takes 1 damage
//!   per tick (dry out) once it is gone; on the ground it flops about (`+-0.2, 0.5, +-0.2`).
//! * `mobInteract`: a fish (`#minecraft:fishes`) feeds a baby (growth) or sets `GotFish`.
//!
//! * `GotFish` and `Moistness` live in the saved entity data (`common.extra`, as `addAdditionalSaveData`
//!   writes them: a byte and an int, 2400 by default) and are synchronised as `Dolphin.GOT_FISH` and
//!   `Dolphin.MOISTNESS_LEVEL`.
//! * `Mob.aiStep` pickup (`canPickUpLoot` is set at spawn): the whole stack of an item entity within
//!   `inflate(1, 0, 1)` without a pickup delay goes into the main hand while it is empty.
//! * `PlayWithItemsGoal` (priority 8, no flags): the held stack is thrown again at once (`ItemGoal.drop`:
//!   from the eye height minus 0.3, pickup delay 40, thrown by the dolphin).
//! * `MoveToItemGoal` (priority 7, `MOVE`): swims at 1.2 to the first floating item (no pickup delay)
//!   within `inflate(8)`, plays `entity.dolphin.play` when it starts and throws what it holds when it
//!   ends, with a random cooldown of up to 100 ticks.
//! * `DolphinJumpGoal` (priority 5, not interruptable): every tick a 1 in 10 chance to leap when the six
//!   steps ahead (0, 1, 4, 5, 6, 7 blocks) have water (not `#blocks_dolphin_jump`) and two air blocks
//!   above; the leap adds `0.6` of the facing and `0.7` upwards, pitches with the flight and plays
//!   `entity.dolphin.jump` when it re-enters the water.
//! * `FollowPlayerRiddenEntityGoal` (priority 8) for boats and nautilus: within 5 blocks of a moving
//!   vehicle with a player at the controls it swims behind the player (`GO_TO_ENTITY`) and then ten
//!   blocks ahead (`GO_IN_ENTITY_DIRECTION`), re-planning every 10 ticks.
//! * `AvoidEntityGoal` (priority 9) for guardians within 8 blocks, 16 blocks away at speed 1.0.
//!
//! The lower goals share the `MOVE` flag with `RandomSwimmingGoal` (priority 4, interval 10): the
//! shared swimmer wander counts as running until it reaches its point; once it is idle a 1 in 10 chance
//! per tick restarts it and otherwise the goals above (jump, items, follow, avoid) get the tick.
//!
//! Not modelled: the air supply (a dolphin never runs out: `handleAirSupply` is empty) and
//! `SmoothSwimmingMoveControl` (movement uses the shared swimmer navigation).

use composter_nbt::Tag;
use composter_world::EffectInstance;

use super::super::Game;
use super::super::phys::Bx;
use super::species::{floor_pos, is_water};
use crate::game::effects::{Target, ids};
use composter_world::BlockPos;
use crate::session::{EntityStatus, ExtraValue, GameMode, Hand, MobPose, Position, Velocity};

pub(in crate::game) const NAME: &str = "minecraft:dolphin";
/// `Dolphin.TOTAL_MOISTNESS_LEVEL`.
pub(in crate::game) const TOTAL_MOISTNESS: i32 = 2400;
/// `Dolphin.TOTAL_AIR_SUPPLY`.
#[allow(dead_code)]
pub(in crate::game) const TOTAL_AIR_SUPPLY: i32 = 4800;
/// `TargetingConditions.range` of `SWIM_WITH_PLAYER_TARGETING`.
pub(in crate::game) const SWIM_WITH_PLAYER_RANGE: f64 = 10.0;
/// The speed modifier of `DolphinSwimWithPlayerGoal`.
pub(in crate::game) const SWIM_WITH_PLAYER_SPEED: f64 = 4.0;
/// The speed modifier of `DolphinSwimToTreasureGoal`.
pub(in crate::game) const TREASURE_SPEED: f64 = 1.3;
/// The duration of the Dolphin's Grace the goal gives (`new MobEffectInstance(DOLPHINS_GRACE, 100)`).
pub(in crate::game) const GRACE_TICKS: i32 = 100;
/// `findNearestMapStructure(StructureTags.DOLPHIN_LOCATED, pos, 50, false)`.
pub(in crate::game) const TREASURE_SEARCH_RADIUS: i32 = 50;
/// `DolphinSwimToTreasureGoal.canContinueToUse`: the dolphin is there within 4 blocks.
pub(in crate::game) const TREASURE_ARRIVED_DISTANCE: f64 = 4.0;
/// `Dolphin.closeToNextPos`: a new hop is chosen once the target is within 12 blocks.
pub(in crate::game) const NEXT_HOP_DISTANCE: f64 = 12.0;
/// `DolphinSwimWithPlayerGoal.canContinueToUse`: `distanceToSqr < 256`.
const KEEP_SWIMMING_DISTANCE_SQR: f64 = 256.0;
/// `DolphinSwimWithPlayerGoal.tick`: closer than `6.25` the dolphin stops.
const STOP_DISTANCE_SQR: f64 = 6.25;
const HAPPY_EVENT: u8 = 38;

/// The goal of `FollowPlayerRiddenEntityGoal` in progress.
#[derive(Clone, Copy, Debug)]
pub(in crate::game) struct Follow {
    /// Entity id of the followed player.
    pub player: i32,
    /// `GO_IN_ENTITY_DIRECTION` (else `GO_TO_ENTITY`).
    pub ahead: bool,
    /// `timeToRecalcPath`.
    pub recalc: i32,
    /// The navigation target set at the last re-plan.
    pub goal: Option<Position>,
}

/// What a dolphin keeps while its goals run (`GotFish` and `Moistness` are saved in the entity data
/// instead, see [`super::Mob::dolphin_got_fish`]).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct DolphinState {
    /// `DolphinJumpGoal` in flight: whether it has `breached` into water yet.
    pub jump: Option<bool>,
    /// `MoveToItemGoal` is running.
    pub item_goal: bool,
    /// `MoveToItemGoal.cooldown`: the game tick before which it cannot start.
    pub item_cooldown: u64,
    pub follow: Option<Follow>,
    /// `AvoidEntityGoal`: the point it runs to.
    pub avoid: Option<Position>,
    /// `Dolphin.treasurePos` (y is 0, as the structure locate position).
    pub treasure: Option<[i32; 3]>,
    pub treasure_active: bool,
    pub stuck: bool,
    /// The navigation target of the treasure goal.
    pub nav: Option<Position>,
    /// The player of `DolphinSwimWithPlayerGoal`.
    pub player: Option<uuid::Uuid>,
}

/// The vanilla `TargetingConditions.test` range check: the range is scaled by the target's visibility
/// percentage, but is never below 2 blocks.
pub(in crate::game) fn within_targeting_range(
    range: f64,
    visibility: f64,
    distance_sqr: f64,
) -> bool {
    let visible = (range * visibility).max(2.0);
    distance_sqr <= visible * visible
}

/// `LivingEntity.getVisibilityPercent` without mob visibility components: sneaking is 0.8, an invisible
/// entity is `0.7 * armour cover` (at least 0.1 cover).
pub(in crate::game) fn visibility_percent(
    sneaking: bool,
    invisible: bool,
    armor_pieces: u32,
) -> f64 {
    let mut percent = 1.0;
    if sneaking {
        percent *= 0.8;
    }
    if invisible {
        let cover = (armor_pieces as f32 / 4.0).max(0.1);
        percent *= 0.7 * f64::from(cover);
    }
    percent.clamp(0.0, 10.0)
}

/// `BlockPos.closerToCenterThan`: the centre of `block` is nearer than `distance` to `at`.
pub(in crate::game) fn closer_to_center(block: [i32; 3], at: [f64; 3], distance: f64) -> bool {
    let d = [
        f64::from(block[0]) + 0.5 - at[0],
        f64::from(block[1]) + 0.5 - at[1],
        f64::from(block[2]) + 0.5 - at[2],
    ];
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < distance * distance
}

/// `RandomPos.generateRandomDirectionWithinRadians` for one draw: the offset `(x, y, z)` from the mob,
/// or `None` when the offset leaves the square of `horizontal` blocks. `random` are the draws
/// `(nextFloat, nextDouble, nextInt(2 * vertical + 1))`.
pub(in crate::game) fn direction_within_radians(
    horizontal: i32,
    vertical: i32,
    toward: [f64; 2],
    max_radians: f64,
    random: (f32, f64, u32),
) -> Option<[i32; 3]> {
    let center =
        super::dragon_math::atan2(toward[1], toward[0]) - f64::from(std::f32::consts::FRAC_PI_2);
    let radians = center + f64::from(2.0 * random.0 - 1.0) * max_radians;
    let dist = random.1.sqrt() * f64::from(horizontal) * std::f64::consts::SQRT_2;
    let (x, z) = (-dist * radians.sin(), dist * radians.cos());
    let limit = f64::from(horizontal);
    if x.abs() > limit || z.abs() > limit {
        return None;
    }
    let y = random.2 as i32 - vertical;
    Some([x.floor() as i32, y, z.floor() as i32])
}

/// Whether `held` is a fish (`#minecraft:fishes`).
fn is_fish(held: u32) -> bool {
    composter_data::tags::item_has_tag(held, "minecraft:fishes")
}

impl super::Mob {
    /// `Dolphin.gotFish` (`GotFish`).
    pub(in crate::game) fn dolphin_got_fish(&self) -> bool {
        matches!(self.common.extra.get("GotFish"), Some(Tag::Byte(v)) if *v != 0)
    }

    pub(in crate::game) fn set_dolphin_got_fish(&mut self, value: bool) {
        self.common.extra.insert("GotFish", Tag::Byte(u8::from(value) as i8));
    }

    /// `Dolphin.getMoistnessLevel` (`Moistness`, 2400 when it was never saved).
    pub(in crate::game) fn dolphin_moistness(&self) -> i32 {
        self.common.extra.get_i32("Moistness").unwrap_or(TOTAL_MOISTNESS)
    }

    pub(in crate::game) fn set_dolphin_moistness(&mut self, value: i32) {
        self.common.extra.insert("Moistness", value);
    }

    /// The synchronised `GOT_FISH` and `MOISTNESS_LEVEL`.
    pub(in crate::game) fn dolphin_data(&self, pose: MobPose) -> MobPose {
        pose.with_extra("Dolphin", "GOT_FISH", ExtraValue::Bool(self.dolphin_got_fish()))
            .with_extra("Dolphin", "MOISTNESS_LEVEL", ExtraValue::Int(self.dolphin_moistness()))
    }
}

impl Game {
    /// The visibility of player `i` as the dolphin's targeting sees it.
    fn player_visibility(&self, i: usize) -> f64 {
        let p = &self.players[i];
        let invisible = p.effects.iter().any(|e| e.effect == ids::INVISIBILITY);
        let armor = p.inventory[36..=39].iter().filter(|s| s.is_some()).count() as u32;
        visibility_percent(p.sneaking, invisible, armor)
    }

    /// `Level.getNearestPlayer(SWIM_WITH_PLAYER_TARGETING, dolphin)`: the nearest living, non-spectating
    /// player within the scaled range.
    fn dolphin_nearest_player(&self, at: Position) -> Option<usize> {
        let mut best: Option<(usize, f64)> = None;
        for (i, p) in self.players.iter().enumerate() {
            if !p.here || !p.loaded || p.dead || p.closing || p.game_mode == GameMode::Spectator {
                continue;
            }
            let d = super::distance_squared(at, p.position);
            if !within_targeting_range(SWIM_WITH_PLAYER_RANGE, self.player_visibility(i), d) {
                continue;
            }
            if best.is_none_or(|(_, b)| d < b) {
                best = Some((i, d));
            }
        }
        best.map(|(i, _)| i)
    }

    /// Swims towards `goal` along the water path (the `moveTo` of a goal), at `modifier` times the
    /// dolphin's swim speed.
    fn dolphin_move_to(&mut self, id: i32, goal: Position, modifier: f64) {
        let at = self
            .nav_steer(id, goal, modifier, 0, false)
            .map_or(goal, |s| s.waypoint);
        let ticks = self.ticks;
        let speed = super::wildlife::info(NAME).map_or(0.12, |w| w.drift) * modifier;
        let mob = self.mobs.get_mut(&id).expect("live mob");
        let (dx, dy, dz) = (
            at.x - mob.position.x,
            at.y + 0.3 - mob.position.y,
            at.z - mob.position.z,
        );
        let length = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0e-6);
        mob.heading = Some(dz.atan2(dx));
        mob.ai.dir_y = dy / length;
        mob.wander_until = ticks + 4;
        self.drift(id, speed, true);
    }

    /// `DefaultRandomPos.getPosTowards`: ten tries, the first acceptable block wins (the walk target
    /// value of a mob is 0, so a later one never beats it). A block must be water.
    fn dolphin_pos_towards(
        &mut self,
        id: i32,
        horizontal: i32,
        vertical: i32,
        towards: [f64; 3],
        max_radians: f64,
    ) -> Option<Position> {
        let at = self.mobs[&id].position;
        let toward = [towards[0] - at.x, towards[2] - at.z];
        for _ in 0..10 {
            let draws = self.mob_rng(id, |r| {
                (r.next_f32(), r.next_f64(), r.below(2 * vertical as u32 + 1))
            });
            let Some(d) =
                direction_within_radians(horizontal, vertical, toward, max_radians, draws)
            else {
                continue;
            };
            let block = floor_pos(
                Position {
                    x: f64::from(d[0]) + at.x,
                    y: f64::from(d[1]) + at.y,
                    z: f64::from(d[2]) + at.z,
                },
                0.0,
            );
            if self.state_at(block).is_some_and(is_water) {
                return Some(Position {
                    x: f64::from(block.x) + 0.5,
                    y: f64::from(block.y),
                    z: f64::from(block.z) + 0.5,
                });
            }
        }
        None
    }

    /// The per tick behaviour of the dolphin; true when a goal took the tick's movement.
    pub(in crate::game) fn tick_dolphin(&mut self, id: i32) -> bool {
        self.dolphin_moisture(id);
        // `PlayWithItemsGoal` has no flags and runs next to every other goal.
        self.dolphin_drop_item(id);
        let taken = if self.tick_dolphin_treasure(id) {
            true
        } else if self.tick_dolphin_swim_with_player(id) {
            self.dolphin_stop_low_goals(id);
            true
        } else {
            self.tick_dolphin_idle_goals(id)
        };
        // `Mob.aiStep` picks up after the goals ran.
        if self.mobs.contains_key(&id) {
            self.dolphin_pick_up(id);
        }
        taken
    }

    /// `Dolphin.tick`: moistness and the flop on dry land.
    fn dolphin_moisture(&mut self, id: i32) {
        let (position, bx) = {
            let m = &self.mobs[&id];
            (m.position, m.bbox())
        };
        let wet = self
            .state_at(floor_pos(position, 0.2))
            .is_some_and(is_water)
            || self.box_in_rain(&bx);
        if wet {
            self.mobs.get_mut(&id).unwrap().set_dolphin_moistness(TOTAL_MOISTNESS);
            return;
        }
        let moistness = {
            let m = self.mobs.get_mut(&id).unwrap();
            let level = m.dolphin_moistness() - 1;
            m.set_dolphin_moistness(level);
            level
        };
        if moistness <= 0 {
            self.hurt_mob(id, position, 1.0);
        }
        let Some(mob) = self.mobs.get(&id) else {
            return;
        };
        if mob.on_ground {
            let (dx, dz, yaw) = self.mob_rng(id, |r| {
                (
                    f64::from(r.next_f32() * 2.0 - 1.0) * 0.2,
                    f64::from(r.next_f32() * 2.0 - 1.0) * 0.2,
                    r.next_f32() * 360.0,
                )
            });
            let mob = self.mobs.get_mut(&id).unwrap();
            mob.velocity.x += dx;
            mob.velocity.y += 0.5;
            mob.velocity.z += dz;
            mob.rotation.yaw = yaw;
            mob.on_ground = false;
        }
    }

    /// `DolphinSwimToTreasureGoal`.
    fn tick_dolphin_treasure(&mut self, id: i32) -> bool {
        let (got_fish, active) = {
            let m = &self.mobs[&id];
            (m.dolphin_got_fish(), m.beh.fauna.dolphin.treasure_active)
        };
        if !active {
            // `canUse`: `gotFish() && getAirSupply() >= 100`; the air supply is always full.
            if !got_fish {
                return false;
            }
            self.dolphin_treasure_start(id);
        } else if !self.dolphin_treasure_continues(id) {
            // `stop`: the fish is eaten when the dolphin arrived, found nothing or got stuck.
            let arrived = {
                let m = &self.mobs[&id];
                let (s, y) = (&m.beh.fauna.dolphin, m.position);
                s.treasure.is_none()
                    || s.stuck
                    || s.treasure.is_some_and(|t| {
                        closer_to_center(
                            [t[0], y.y.floor() as i32, t[2]],
                            [y.x, y.y, y.z],
                            TREASURE_ARRIVED_DISTANCE,
                        )
                    })
            };
            let m = self.mobs.get_mut(&id).unwrap();
            if arrived {
                m.set_dolphin_got_fish(false);
            }
            m.beh.fauna.dolphin.treasure_active = false;
            m.beh.fauna.dolphin.nav = None;
            return false;
        }
        self.dolphin_treasure_tick(id);
        true
    }

    /// `canContinueToUse`.
    fn dolphin_treasure_continues(&self, id: i32) -> bool {
        let m = &self.mobs[&id];
        let s = &m.beh.fauna.dolphin;
        let Some(t) = s.treasure else {
            return false;
        };
        let p = m.position;
        !closer_to_center(
            [t[0], p.y.floor() as i32, t[2]],
            [p.x, p.y, p.z],
            TREASURE_ARRIVED_DISTANCE,
        ) && !s.stuck
    }

    /// `DolphinSwimToTreasureGoal.start`.
    fn dolphin_treasure_start(&mut self, id: i32) {
        let at = self.mobs[&id].position;
        let found = self
            .generator
            .locate_map_structure(
                "#minecraft:dolphin_located",
                at.x.floor() as i32,
                at.z.floor() as i32,
                TREASURE_SEARCH_RADIUS,
                &mut |_, _, _| true,
            )
            .map(|(_, x, z)| [x, 0, z]);
        let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin;
        s.treasure_active = true;
        s.stuck = false;
        s.nav = None;
        s.treasure = found;
        if found.is_none() {
            s.stuck = true;
        } else {
            self.mob_status(id, EntityStatus::Event(HAPPY_EVENT));
        }
    }

    /// `DolphinSwimToTreasureGoal.tick`.
    fn dolphin_treasure_tick(&mut self, id: i32) {
        let (treasure, nav, position) = {
            let m = &self.mobs[&id];
            (
                m.beh.fauna.dolphin.treasure,
                m.beh.fauna.dolphin.nav,
                m.position,
            )
        };
        let Some(t) = treasure else {
            return;
        };
        let centre = [
            f64::from(t[0]) + 0.5,
            f64::from(t[1]) + 0.5,
            f64::from(t[2]) + 0.5,
        ];
        // `closeToNextPos() || getNavigation().isDone()`.
        let close = nav.is_some_and(|n| {
            closer_to_center(
                [n.x.floor() as i32, n.y.floor() as i32, n.z.floor() as i32],
                [position.x, position.y, position.z],
                NEXT_HOP_DISTANCE,
            )
        });
        let done = nav.is_none_or(|n| super::distance_squared(position, n) < 2.25);
        if close || done {
            let mut next = self.dolphin_pos_towards(id, 16, 1, centre, std::f64::consts::FRAC_PI_8);
            if next.is_none() {
                next = self.dolphin_pos_towards(id, 8, 4, centre, std::f64::consts::FRAC_PI_2);
            }
            // The chosen block must be water; otherwise one more try with a taller range.
            if let Some(n) = next
                && !self.state_at(floor_pos(n, 0.0)).is_some_and(is_water)
            {
                next = self.dolphin_pos_towards(id, 8, 5, centre, std::f64::consts::FRAC_PI_2);
            }
            let Some(next) = next else {
                self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.stuck = true;
                return;
            };
            self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.nav = Some(next);
            if self.mob_rng(id, |r| r.below(80)) == 0 {
                self.mob_status(id, EntityStatus::Event(HAPPY_EVENT));
            }
        }
        if let Some(goal) = self.mobs[&id].beh.fauna.dolphin.nav {
            self.dolphin_move_to(id, goal, TREASURE_SPEED);
        }
    }

    /// `DolphinSwimWithPlayerGoal`.
    fn tick_dolphin_swim_with_player(&mut self, id: i32) -> bool {
        let (position, target) = {
            let m = &self.mobs[&id];
            (m.position, m.beh.fauna.target)
        };
        let current = self.mobs[&id].beh.fauna.dolphin.player;
        let running = current.and_then(|u| {
            let i = self.player_index(u)?;
            let p = &self.players[i];
            let keep = p.swimming
                && !p.closing
                && !p.dead
                && super::distance_squared(position, p.position) < KEEP_SWIMMING_DISTANCE_SQR;
            keep.then_some(i)
        });
        let i = match (current, running) {
            (Some(_), Some(i)) => i,
            (current, None) => {
                if current.is_some() {
                    // `stop`.
                    self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.player = None;
                }
                // `canUse`.
                let Some(i) = self.dolphin_nearest_player(position) else {
                    return false;
                };
                let p = &self.players[i];
                if !p.swimming || target == Some(p.profile.uuid) {
                    return false;
                }
                // `start`.
                let uuid = p.profile.uuid;
                self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.player = Some(uuid);
                self.dolphin_grant_grace(i);
                i
            }
            (None, Some(_)) => unreachable!("a running goal has a player"),
        };
        // `tick`.
        let player_at = self.players[i].position;
        if super::distance_squared(position, player_at) < STOP_DISTANCE_SQR {
            self.mobs.get_mut(&id).unwrap().heading = None;
        } else {
            self.dolphin_move_to(id, player_at, SWIM_WITH_PLAYER_SPEED);
        }
        if self.players[i].swimming && self.mob_rng(id, |r| r.below(6)) == 0 {
            self.dolphin_grant_grace(i);
        }
        true
    }

    /// `player.addEffect(new MobEffectInstance(MobEffects.DOLPHINS_GRACE, 100), dolphin)`.
    fn dolphin_grant_grace(&mut self, i: usize) {
        self.add_effect(
            Target::Player(i),
            EffectInstance {
                effect: ids::DOLPHINS_GRACE,
                amplifier: 0,
                duration: GRACE_TICKS,
                ambient: false,
                show_particles: true,
                show_icon: true,
                hidden: None,
            },
        );
    }

    /// `Dolphin.mobInteract` with a fish: a baby grows up (`ageUp`), an adult gets `GotFish`.
    /// False when the held item is no fish or a baby cannot take it.
    pub(in crate::game) fn feed_dolphin(&mut self, i: usize, target: i32, hand: Hand) -> bool {
        let Some(held) = self.players[i].inventory[self.hand_slot(i, hand)]
            .as_ref()
            .map(|s| s.item)
        else {
            return false;
        };
        if !is_fish(held) {
            return false;
        }
        let Some(mob) = self.mobs.get_mut(&target) else {
            return false;
        };
        if mob.baby_ticks > 0 {
            // `ageUp(getSpeedUpSecondsWhenFeeding(-age))`: a rounded-down number of seconds.
            mob.baby_ticks -= mob.baby_ticks / 200 * 20;
        } else {
            mob.set_dolphin_got_fish(true);
        }
        let at = mob.position;
        self.emit_sound("minecraft:entity.dolphin.eat", at, 1.0, 1.0);
        self.consume_hand_item(i, hand);
        true
    }
}

/// `Direction.fromYRot` as a horizontal step `(x, z)`: 0 south, 1 west, 2 north, 3 east.
pub(in crate::game) fn facing_step(yaw: f32) -> (i32, i32) {
    match ((f64::from(yaw) / 90.0 + 0.5).floor() as i64).rem_euclid(4) {
        0 => (0, 1),
        1 => (-1, 0),
        2 => (0, -1),
        _ => (1, 0),
    }
}

/// `DolphinJumpGoal.STEPS_TO_CHECK`.
const JUMP_STEPS: [i32; 6] = [0, 1, 4, 5, 6, 7];
/// `Dolphin.ALLOWED_ITEMS` and `MoveToItemGoal` look for items within `inflate(8)`.
const ITEM_REACH: f64 = 8.0;
/// `MoveToItemGoal`: the speed modifier of `moveTo(item, 1.2F)`.
pub(in crate::game) const ITEM_SPEED: f64 = 1.2;
/// `ItemGoal.drop`: `setPickUpDelay(40)`.
pub(in crate::game) const THROWN_PICKUP_DELAY: u32 = 40;
/// `AvoidEntityGoal(Guardian, 8.0F, 1.0, 1.0)`.
pub(in crate::game) const AVOID_DISTANCE: f64 = 8.0;
/// The distance of the flight point of `DefaultRandomPos.getPosAway(mob, 16, 7, ...)`.
const AVOID_FLEE: f64 = 16.0;
/// `FollowPlayerRiddenEntityGoal` looks for vehicles within `inflate(5.0)`.
const FOLLOW_REACH: f64 = 5.0;

impl Game {
    /// Whether the shared swimmer wander (`RandomSwimmingGoal`) is on its way to its point.
    fn dolphin_wander_running(&self, id: i32) -> bool {
        let m = &self.mobs[&id];
        let s = &m.beh.fauna.swim;
        s.goal
            .is_some_and(|g| super::distance_squared(m.position, g) >= 2.25)
            && self.ticks < s.next
    }

    fn dolphin_in_water(&self, id: i32) -> bool {
        self.state_at(floor_pos(self.mobs[&id].position, 0.2))
            .is_some_and(is_water)
    }

    /// The items of `Dolphin.ALLOWED_ITEMS` (no pickup delay, floating) whose box meets the dolphin's
    /// box inflated by `reach`, in entity id order.
    pub(in crate::game) fn dolphin_items_near(&self, id: i32, reach: [f64; 3]) -> Vec<(i32, Position)> {
        let body = self.mobs[&id].bbox().inflate(reach[0], reach[1], reach[2]);
        let mut found: Vec<(i32, Position)> = self
            .items
            .values()
            .filter(|it| {
                it.pickup_delay == 0
                    && body.intersects(&Bx::around(it.position, 0.25, 0.25))
                    && self
                        .state_at(floor_pos(it.position, 0.0))
                        .is_some_and(is_water)
            })
            .map(|it| (it.id, it.position))
            .collect();
        found.sort_by_key(|(iid, _)| *iid);
        found
    }

    /// `Mob.aiStep` with `canPickUpLoot` and `mob_griefing`, and `Dolphin.pickUpItem`: the whole stack
    /// goes into an empty main hand.
    pub(in crate::game) fn dolphin_pick_up(&mut self, id: i32) {
        let m = &self.mobs[&id];
        if !m.can_pick_up_loot
            || !m.alive()
            || m.equipment("mainhand").is_some()
            || !self.rule(composter_world::gamerules::Rule::MobGriefing)
        {
            return;
        }
        let Some(&(iid, _)) = self.dolphin_items_near(id, [1.0, 0.0, 1.0]).first() else {
            return;
        };
        let Some(item) = self.items.remove(&iid) else {
            return;
        };
        for p in &mut self.players {
            if p.visible.contains(&iid) {
                p.send(crate::session::ViewUpdate::ItemPickup {
                    item: iid,
                    collector: id,
                    count: item.stack.count,
                });
            }
        }
        self.mobs
            .get_mut(&id)
            .unwrap()
            .set_equipment_stack("mainhand", Some(&item.stack));
    }

    /// `Dolphin` `setGuaranteedDrop(MAINHAND)`: what it holds drops where it dies.
    pub(in crate::game) fn drop_dolphin_hand(&mut self, id: i32) {
        let Some(m) = self.mobs.get_mut(&id) else {
            return;
        };
        let (stack, position) = (m.equipment_stack("mainhand"), m.position);
        m.set_equipment_stack("mainhand", None);
        if let Some(stack) = stack {
            self.drop_stack(position, stack.item, i32::from(stack.count));
        }
    }

    /// `ItemGoal.dropItem`: throws the main hand stack. False when the hand is empty.
    pub(in crate::game) fn dolphin_drop_item(&mut self, id: i32) -> bool {
        let Some(stack) = self.mobs[&id].equipment_stack("mainhand") else {
            return false;
        };
        self.mobs.get_mut(&id).unwrap().set_equipment_stack("mainhand", None);
        let (position, uuid, baby, rotation) = {
            let m = &self.mobs[&id];
            (m.position, m.uuid, m.baby_ticks > 0, m.rotation)
        };
        // `ItemGoal.drop`: the eye height is 0.3 (0.09375 for a baby), the hand is 0.3 below it.
        let eye = if baby { 0.093_75 } else { 0.3 };
        let hand = Position {
            x: position.x,
            y: position.y + eye - f64::from(0.3_f32),
            z: position.z,
        };
        let (dir, pow2) = self.mob_rng(id, |r| {
            (r.next_f32() * (std::f32::consts::PI * 2.0), 0.02 * r.next_f32())
        });
        let (yaw, pitch) = (
            rotation.yaw * (std::f32::consts::PI / 180.0),
            rotation.pitch * (std::f32::consts::PI / 180.0),
        );
        let velocity = Velocity {
            x: f64::from(0.3_f32 * -yaw.sin() * pitch.cos() + dir.cos() * pow2),
            y: f64::from(0.3_f32 * pitch.sin() * 1.5),
            z: f64::from(0.3_f32 * yaw.cos() * pitch.cos() + dir.sin() * pow2),
        };
        if let Some(item) = self.spawn_item_raw(hand, stack, velocity, THROWN_PICKUP_DELAY)
            && let Some(item) = self.items.get_mut(&item)
        {
            item.thrower = Some(uuid);
        }
        true
    }

    /// `MoveToItemGoal.stop`: a held item is thrown, with a random cooldown of up to 100 ticks.
    fn dolphin_item_goal_stop(&mut self, id: i32) {
        self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.item_goal = false;
        if self.dolphin_drop_item(id) {
            let wait = u64::from(self.mob_rng(id, |r| r.below(100)));
            self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.item_cooldown = self.ticks + wait;
        }
    }

    /// Ends the goals of priority 7 to 9 when a goal above them takes the `MOVE` flag.
    fn dolphin_stop_low_goals(&mut self, id: i32) {
        if self.mobs[&id].beh.fauna.dolphin.item_goal {
            self.dolphin_item_goal_stop(id);
        }
        let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin;
        s.follow = None;
        s.avoid = None;
    }

    /// The goals below the swim with player goal (`DolphinJumpGoal`, `MoveToItemGoal`,
    /// `FollowPlayerRiddenEntityGoal`, `AvoidEntityGoal`), in the gaps of the random swimming.
    fn tick_dolphin_idle_goals(&mut self, id: i32) -> bool {
        if self.mobs[&id].beh.fauna.dolphin.jump.is_some() && self.dolphin_jump_tick(id) {
            return true;
        }
        // A hunting dolphin is busy with `MeleeAttackGoal` (priority 6).
        if self.mobs[&id].beh.fauna.target.is_some() || !self.dolphin_in_water(id) {
            self.dolphin_stop_low_goals(id);
            return false;
        }
        if self.dolphin_wander_running(id) {
            self.dolphin_stop_low_goals(id);
            return false;
        }
        // `RandomSwimmingGoal.canUse`: 1 in 10 per tick; it takes the move flag from the lower goals.
        if self.mob_rng(id, |r| r.below(10)) == 0 {
            self.dolphin_stop_low_goals(id);
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.swim;
            s.goal = None;
            return false;
        }
        if self.dolphin_jump_can_use(id) {
            self.dolphin_stop_low_goals(id);
            self.dolphin_jump_start(id);
            self.dolphin_jump_tick(id);
            return true;
        }
        if self.dolphin_move_to_item(id) {
            return true;
        }
        if self.dolphin_follow_ridden(id) {
            return true;
        }
        if self.dolphin_avoid_guardian(id) {
            return true;
        }
        self.dolphin_glide(id);
        true
    }

    /// No goal moves the dolphin: it coasts (`travelInWater`: 0.9 drag and a sink of 0.005 without a
    /// target).
    fn dolphin_glide(&mut self, id: i32) {
        let (body, v) = {
            let m = &self.mobs[&id];
            (m.bbox(), m.velocity)
        };
        let motion = [v.x * 0.9, v.y * 0.9 - 0.005, v.z * 0.9];
        self.move_with_collision(id, body, motion, false);
        self.mobs.get_mut(&id).unwrap().velocity.y /= 0.98;
    }

    /// `DolphinJumpGoal.canUse`.
    pub(in crate::game) fn dolphin_jump_can_use(&mut self, id: i32) -> bool {
        if self.mob_rng(id, |r| r.below(10)) != 0 {
            return false;
        }
        let m = &self.mobs[&id];
        let (sx, sz) = facing_step(m.rotation.yaw);
        let base = floor_pos(m.position, 0.0);
        JUMP_STEPS.iter().all(|&i| {
            let at = |dy: i32| BlockPos::new(base.x + sx * i, base.y + dy, base.z + sz * i);
            let water = self.state_at(at(0)).is_some_and(|s| {
                is_water(s) && !composter_data::tags::block_has_tag(s, "minecraft:blocks_dolphin_jump")
            });
            water
                && self.state_at(at(1)).is_some_and(|s| s.is_air())
                && self.state_at(at(2)).is_some_and(|s| s.is_air())
        })
    }

    /// `DolphinJumpGoal.start`.
    pub(in crate::game) fn dolphin_jump_start(&mut self, id: i32) {
        let m = self.mobs.get_mut(&id).unwrap();
        let (sx, sz) = facing_step(m.rotation.yaw);
        m.velocity.x += f64::from(sx) * 0.6;
        m.velocity.y += 0.7;
        m.velocity.z += f64::from(sz) * 0.6;
        m.beh.fauna.dolphin.jump = Some(false);
        m.beh.fauna.dolphin.nav = None;
        m.beh.fauna.swim.goal = None;
        m.heading = None;
    }

    /// `DolphinJumpGoal.canContinueToUse` and `tick`, then the flight itself. False when the goal ended.
    pub(in crate::game) fn dolphin_jump_tick(&mut self, id: i32) -> bool {
        let (v, pitch, on_ground) = {
            let m = &self.mobs[&id];
            (m.velocity, m.rotation.pitch, m.on_ground)
        };
        let in_water = self.state_at(floor_pos(self.mobs[&id].position, 0.0)).is_some_and(is_water);
        let slow = v.y * v.y < f64::from(0.03_f32);
        let keeps = (!slow || pitch == 0.0 || pitch.abs() >= 10.0 || !self.dolphin_in_water(id))
            && !on_ground;
        if !keeps {
            // `stop`.
            let m = self.mobs.get_mut(&id).unwrap();
            m.rotation.pitch = 0.0;
            m.beh.fauna.dolphin.jump = None;
            return false;
        }
        // `tick`: the splash when it first dips back into the water, then the pitch follows the flight.
        let breached = self.mobs[&id].beh.fauna.dolphin.jump.unwrap_or(false);
        if !breached && in_water {
            self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.jump = Some(true);
            let at = self.mobs[&id].position;
            self.emit_sound("minecraft:entity.dolphin.jump", at, 1.0, 1.0);
        }
        let m = self.mobs.get_mut(&id).unwrap();
        if slow && m.rotation.pitch != 0.0 {
            m.rotation.pitch += (0.0 - m.rotation.pitch) * 0.2;
        } else if (v.x * v.x + v.y * v.y + v.z * v.z).sqrt() > f64::from(1.0e-5_f32) {
            let horizontal = v.x.hypot(v.z);
            m.rotation.pitch = ((-v.y).atan2(horizontal) * 180.0 / std::f64::consts::PI) as f32;
        }
        // The flight: water drag in the water, gravity and air drag out of it.
        let body = self.mobs[&id].bbox();
        let wet = self.dolphin_in_water(id);
        let motion = if wet {
            [v.x * 0.9, v.y * 0.9 - 0.005, v.z * 0.9]
        } else {
            [v.x * 0.91, v.y - 0.08, v.z * 0.91]
        };
        self.move_with_collision(id, body, motion, false);
        self.mobs.get_mut(&id).unwrap().velocity.y /= 0.98;
        true
    }

    /// `MoveToItemGoal` (`canUse`, `start`, `tick`, `canContinueToUse`).
    fn dolphin_move_to_item(&mut self, id: i32) -> bool {
        let (running, cooldown) = {
            let s = &self.mobs[&id].beh.fauna.dolphin;
            (s.item_goal, s.item_cooldown)
        };
        let items = if cooldown > self.ticks {
            Vec::new()
        } else {
            self.dolphin_items_near(id, [ITEM_REACH; 3])
        };
        let Some(&(_, at)) = items.first() else {
            if running {
                self.dolphin_item_goal_stop(id);
            }
            return false;
        };
        if !running {
            let position = self.mobs[&id].position;
            self.emit_sound("minecraft:entity.dolphin.play", position, 1.0, 1.0);
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin;
            s.item_goal = true;
            s.item_cooldown = 0;
        }
        self.dolphin_move_to(id, at, ITEM_SPEED);
        true
    }

    /// The vehicles `FollowPlayerRiddenEntityGoal` looks at: boats and nautilus within 5 blocks with a
    /// player at the controls, as `(player entity id, moved horizontally)`.
    fn dolphin_ridden_vehicles(&self, id: i32) -> Vec<(i32, bool)> {
        let body = self.mobs[&id].bbox().inflate(FOLLOW_REACH, FOLLOW_REACH, FOLLOW_REACH);
        let player_at = |vehicle: i32| {
            let c = self.rides.controller(vehicle)?;
            self.players.iter().any(|p| p.entity_id == c).then_some(c)
        };
        let mut found = Vec::new();
        for (vid, v) in &self.vehicles {
            if matches!(v.kind, super::super::vehicles::Kind::Boat { .. })
                && body.intersects(&v.bbox())
                && let Some(player) = player_at(*vid)
            {
                found.push((player, v.velocity.x.hypot(v.velocity.z) > f64::from(1.0e-5_f32)));
            }
        }
        for (mid, m) in &self.mobs {
            if super::nautilus::is_nautilus(m.name)
                && body.intersects(&m.bbox())
                && let Some(player) = player_at(*mid)
            {
                found.push((player, m.velocity.x.hypot(m.velocity.z) > f64::from(1.0e-5_f32)));
            }
        }
        found
    }

    /// `FollowPlayerRiddenEntityGoal`.
    pub(in crate::game) fn dolphin_follow_ridden(&mut self, id: i32) -> bool {
        let following = self.mobs[&id].beh.fauna.dolphin.follow;
        // `canContinueToUse`: the player still rides something that moves.
        let still = |game: &Game, player: i32| game.dolphin_vehicle_moved(player);
        let follow = match following {
            Some(f) if still(self, f.player) => f,
            other => {
                if other.is_some() {
                    self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.follow = None;
                }
                // `canUse`, then `start`.
                let Some(&(player, _)) = self
                    .dolphin_ridden_vehicles(id)
                    .iter()
                    .find(|(_, moved)| *moved)
                else {
                    return false;
                };
                Follow {
                    player,
                    ahead: false,
                    recalc: 0,
                    goal: None,
                }
            }
        };
        let Some(i) = self.players.iter().position(|p| p.entity_id == follow.player) else {
            return false;
        };
        let (player_at, yaw) = (self.players[i].position, self.players[i].rotation.yaw);
        let mut follow = follow;
        follow.recalc -= 1;
        if follow.recalc <= 0 {
            follow.recalc = 10;
            let (sx, sz) = facing_step(yaw);
            let here = self.mobs[&id].position;
            let distance = super::distance_squared(here, player_at).sqrt();
            let (px, py, pz) = (
                player_at.x.floor() as i32,
                player_at.y.floor() as i32,
                player_at.z.floor() as i32,
            );
            let goal = if follow.ahead {
                if distance > 12.0 {
                    follow.recalc = 0;
                    follow.ahead = false;
                }
                (px + sx * 10, py - 1, pz + sz * 10)
            } else {
                if distance < 4.0 {
                    follow.recalc = 0;
                    follow.ahead = true;
                }
                (px - sx, py - 1, pz - sz)
            };
            follow.goal = Some(Position {
                x: f64::from(goal.0),
                y: f64::from(goal.1),
                z: f64::from(goal.2),
            });
        }
        self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.follow = Some(follow);
        if let Some(goal) = follow.goal {
            self.dolphin_move_to(id, goal, 1.0);
        }
        true
    }

    /// Whether the vehicle `player` rides moved horizontally (`hasMovedHorizontallyRecently`).
    fn dolphin_vehicle_moved(&self, player: i32) -> bool {
        let Some(vehicle) = self.rides.vehicle(player) else {
            return false;
        };
        let speed = |v: Velocity| v.x.hypot(v.z) > f64::from(1.0e-5_f32);
        self.vehicles
            .get(&vehicle)
            .map(|v| speed(v.velocity))
            .or_else(|| self.mobs.get(&vehicle).map(|m| speed(m.velocity)))
            .unwrap_or(false)
    }

    /// `AvoidEntityGoal(Guardian, 8.0F, 1.0, 1.0)`: swims 16 blocks away from the nearest guardian.
    pub(in crate::game) fn dolphin_avoid_guardian(&mut self, id: i32) -> bool {
        let at = self.mobs[&id].position;
        if let Some(goal) = self.mobs[&id].beh.fauna.dolphin.avoid {
            if super::distance_squared(at, goal) >= 2.25 {
                self.dolphin_move_to(id, goal, 1.0);
                return true;
            }
            self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.avoid = None;
            return false;
        }
        let guardian = self
            .mobs
            .values()
            .filter(|m| {
                matches!(m.name, "minecraft:guardian" | "minecraft:elder_guardian")
                    && m.alive()
                    && super::distance_squared(at, m.position) <= AVOID_DISTANCE * AVOID_DISTANCE
            })
            .min_by(|a, b| {
                super::distance_squared(at, a.position)
                    .total_cmp(&super::distance_squared(at, b.position))
            })
            .map(|m| m.position);
        let Some(from) = guardian else {
            return false;
        };
        let (dx, dz) = (at.x - from.x, at.z - from.z);
        let length = dx.hypot(dz).max(1.0e-6);
        let goal = Position {
            x: at.x + dx / length * AVOID_FLEE,
            y: at.y,
            z: at.z + dz / length * AVOID_FLEE,
        };
        if !self.state_at(floor_pos(goal, 0.0)).is_some_and(is_water) {
            return false;
        }
        self.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.avoid = Some(goal);
        self.dolphin_move_to(id, goal, 1.0);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_constants_are_the_vanilla_numbers() {
        assert_eq!(TOTAL_MOISTNESS, 2400);
        assert_eq!(TOTAL_AIR_SUPPLY, 4800);
        assert_eq!(SWIM_WITH_PLAYER_RANGE, 10.0);
        assert_eq!(SWIM_WITH_PLAYER_SPEED, 4.0);
        assert_eq!(GRACE_TICKS, 100);
        assert_eq!(TREASURE_SEARCH_RADIUS, 50);
        assert_eq!(TREASURE_SPEED, 1.3);
    }

    #[test]
    fn targeting_range_scales_with_visibility_and_never_drops_under_two_blocks() {
        assert!(within_targeting_range(10.0, 1.0, 99.0));
        assert!(!within_targeting_range(10.0, 1.0, 101.0));
        // Sneaking: 8 blocks.
        let sneaking = visibility_percent(true, false, 0);
        assert!((sneaking - 0.8).abs() < 1e-9);
        assert!(within_targeting_range(10.0, sneaking, 63.9));
        assert!(!within_targeting_range(10.0, sneaking, 64.1));
        // Invisible without armour: cover is raised to 0.1, so 0.07 * 10 = 0.7 -> 2 blocks.
        let ghost = visibility_percent(false, true, 0);
        assert!((ghost - 0.07).abs() < 1e-6);
        assert!(within_targeting_range(10.0, ghost, 3.9));
        assert!(!within_targeting_range(10.0, ghost, 4.1));
        // Two armour pieces: 0.7 * 0.5.
        assert!((visibility_percent(false, true, 2) - 0.35).abs() < 1e-6);
    }

    #[test]
    fn closer_to_center_compares_with_the_block_centre() {
        // A block at the origin has its centre at (0.5, 0.5, 0.5).
        assert!(closer_to_center([0, 0, 0], [0.5, 0.5, 4.4], 4.0));
        assert!(!closer_to_center([0, 0, 0], [0.5, 0.5, 4.6], 4.0));
    }

    #[test]
    fn the_hop_direction_stays_inside_the_square_and_leans_to_the_treasure() {
        // Straight towards +x (toward = (1, 0)): `yRadiansCenter = atan2(0, 1) - pi/2`, so the centre
        // direction is x = -dist * sin(-pi/2) = +dist.
        // nextDouble = 0.25: `sqrt(0.25) * 16 * sqrt(2)` = 11.3 blocks.
        let d = direction_within_radians(
            16,
            1,
            [100.0, 0.0],
            std::f64::consts::FRAC_PI_8,
            (0.5, 0.25, 1),
        )
        .unwrap();
        assert_eq!(d[1], 0, "nextInt(3) = 1 is no vertical offset");
        assert_eq!(d[0], 11);
        assert!((-1..=0).contains(&d[2]), "{d:?}");
        assert_eq!(
            direction_within_radians(16, 1, [100.0, 0.0], 0.0, (0.5, 0.25, 0)).unwrap()[1],
            -1
        );
        assert_eq!(
            direction_within_radians(16, 4, [100.0, 0.0], 0.0, (0.5, 0.25, 8)).unwrap()[1],
            4
        );
        // `sqrt(1) * 16 * sqrt(2)` = 22.6 leaves the square of 16 blocks: no direction this draw.
        assert_eq!(
            direction_within_radians(
                16,
                1,
                [100.0, 0.0],
                std::f64::consts::FRAC_PI_8,
                (0.5, 1.0, 1)
            ),
            None
        );
    }
}

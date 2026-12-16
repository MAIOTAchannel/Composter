//! The fox (`Fox`): sleeping by day, stalking and pouncing, the item in its mouth, sweet
//! berries, trust and defending trusted players.
//!
//! * Flags: `Sitting`, `Sleeping` and `Crouching` are saved; interested, pouncing, faceplanted
//!   and defending only live while they last. `Fox.DATA_FLAGS_ID` carries all of them
//!   (sitting 1, crouching 4, interested 8, pouncing 16, sleeping 32, faceplanted 64,
//!   defending 128); Bedrock shows sitting, stalking (crouching), interested and sleeping.
//! * `SleepGoal`: after a random wait of up to 140 ticks a fox lies down when it is bright
//!   outside, the sky above its head is covered and no living thing that would alert it (any
//!   mob but a fox that is not a tamed pet, and players that are not sneaking, trusted,
//!   creative or spectating) is within 12 x 6 x 12 blocks. It wakes up in water, in thunder
//!   and with a target. `SeekShelterGoal`: by day in the open (or in thunder) it walks to a
//!   place without sky (10 tries within 10 x 3 x 10) every 100 ticks.
//! * `StalkPreyGoal` and `FoxPounceGoal`: a chicken, rabbit or fish more than 6 blocks away
//!   is walked towards at 1.5 times the speed; within 6 blocks the fox crouches for 25 ticks
//!   (the crouch amount rising 0.2 per tick to 5) and, if the 3 cells above the line to the
//!   target are free, pounces with `+0.8 / 0.9 / 0.8` of motion. A pounce hitting within 2
//!   blocks bites; landing on snow makes the fox faceplant for 40 ticks and forget its target.
//! * `AvoidEntityGoal`: a fox runs from players (that do not sneak, are not creative or
//!   spectating and are not trusted) within 16 blocks and from untamed wolves and polar bears
//!   within 8 blocks, unless it is defending.
//! * `Trusted` (a list of uuids in the save) holds the players that bred the fox's parents (or
//!   used a spawn egg on one). A trusted player hurt by a mob is defended: the fox targets the
//!   attacker, plays the aggro sound and bites.
//! * The mouth item is the main hand. 20 % of new foxes carry something (an emerald 5 %, an egg
//!   15 %, a rabbit foot or hide 20 %, wheat, leather or a feather); an empty-mouthed fox walks
//!   to an item within 8 blocks and picks it up. Food (anything edible) is eaten 600 ticks after
//!   it was picked up while the fox has no target and stands on the ground (event 45 shows
//!   crumbs from tick 560). Death drops the mouth item.
//! * `FoxEatBerriesGoal`: a fox looks for a sweet berry bush of age 2 or 3 within 12 blocks
//!   (about every 200 to 400 ticks), waits 40 ticks next to it, sets the bush back to age 1 and
//!   takes 1 to 2 berries (3 for age 3) in its mouth if it is empty, popping the rest.
//! * Bred foxes inherit the type of either parent (`getBreedOffspring`).
//!
//! Not modelled: glow berries, the village stroll, perching looks, panic, the head roll and
//! crouch animation, hunting a baby turtle on land, and the effects of eaten food.

use composter_data::blocks;
use composter_data::items;
use composter_nbt::Tag;
use composter_world::BlockPos;
use uuid::Uuid;

use super::super::Game;
use super::pets::{uuid_from_ints, uuid_to_ints};
use super::species::{Walk, dist2, floor_pos};
use crate::session::{EntityStatus, GameMode, Position, SpeciesPose};

pub(in crate::game) const NAME: &str = "minecraft:fox";

const SITTING: u8 = 1;
const CROUCHING: u8 = 4;
const INTERESTED: u8 = 8;
const POUNCING: u8 = 16;
const SLEEPING: u8 = 32;
const FACEPLANTED: u8 = 64;
const DEFENDING: u8 = 128;
const CROUCH_TICKS: u32 = 25;

/// Transient state of a fox.
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct FoxState {
    /// The transient flags (interested, pouncing, faceplanted, defending).
    pub flags: u8,
    pub target: Option<i32>,
    pub crouch: u32,
    pub pounce_since: u64,
    pub faceplant_until: u64,
    /// `SleepGoal.countdown`; `None` before the first roll.
    pub sleep_wait: Option<i32>,
    /// Where `SeekShelterGoal` is walking, and until when.
    pub shelter: Option<([f64; 2], u64)>,
    pub shelter_wait: i32,
    pub eaten: u32,
    /// The berry bush being walked to and the ticks waited beside it.
    pub berry: Option<(BlockPos, u32)>,
    pub berry_at: u64,
    pub sit_until: u64,
}

fn persisted(key: &str) -> Option<u8> {
    Some(match key {
        "Sitting" => SITTING,
        "Crouching" => CROUCHING,
        "Sleeping" => SLEEPING,
        _ => return None,
    })
}

impl super::Mob {
    fn fox_extra(&self, key: &str) -> bool {
        matches!(self.common.extra.get(key), Some(Tag::Byte(v)) if *v != 0)
    }

    /// `Fox.DATA_FLAGS_ID`.
    pub(in crate::game) fn fox_flags(&self) -> u8 {
        let mut flags = self.beh.fauna.fox.flags;
        for key in ["Sitting", "Crouching", "Sleeping"] {
            if self.fox_extra(key) {
                flags |= persisted(key).unwrap_or(0);
            }
        }
        flags
    }

    /// Empties an equipment slot (the fox's mouth).
    pub(in crate::game) fn clear_equipment(&mut self, slot: &str) {
        if let Some(Tag::Compound(slots)) = self.common.extra.0.get_mut("equipment") {
            slots.0.remove(slot);
        }
    }

    fn fox_has(&self, flag: u8) -> bool {
        self.fox_flags() & flag != 0
    }

    fn fox_set(&mut self, flag: u8, value: bool) {
        let key = ["Sitting", "Crouching", "Sleeping"]
            .into_iter()
            .find(|k| persisted(k) == Some(flag));
        match key {
            Some(key) if value => {
                self.common.extra.insert(key, Tag::Byte(1));
            }
            Some(key) => {
                self.common.extra.0.remove(key);
            }
            None if value => self.beh.fauna.fox.flags |= flag,
            None => self.beh.fauna.fox.flags &= !flag,
        }
    }

    pub(in crate::game) fn fox_pose(&self) -> SpeciesPose {
        SpeciesPose::Flags(self.fox_flags())
    }

    pub(in crate::game) fn fox_trusted(&self) -> Vec<Uuid> {
        match self.common.extra.get("Trusted") {
            Some(Tag::List(list)) => list
                .iter()
                .filter_map(|t| uuid_from_ints(Some(t)))
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(in crate::game) fn fox_trusts(&self, uuid: Uuid) -> bool {
        self.fox_trusted().contains(&uuid)
    }

    pub(in crate::game) fn fox_trust(&mut self, uuid: Uuid) {
        let mut list = self.fox_trusted();
        if !list.contains(&uuid) {
            list.push(uuid);
        }
        self.common.extra.insert(
            "Trusted",
            Tag::List(
                list.into_iter()
                    .map(|u| Tag::IntArray(uuid_to_ints(u)))
                    .collect(),
            ),
        );
    }
}

/// Whether a thing that is not a fox alerts a sleeping fox (`FoxAlertableEntitiesSelector`).
fn alerts(m: &super::Mob) -> bool {
    m.name != NAME && m.health > 0.0 && m.owner().is_none()
}

impl Game {
    /// `Level.isBrightOutside`: day time (and no thunder) under a sky.
    pub(in crate::game) fn bright_outside(&self) -> bool {
        let t = self.world.time_of_day % 24_000;
        self.dim.has_weather() && !self.thundering_here() && !(12_542..=23_459).contains(&t)
    }

    /// `Fox.populateDefaultEquipmentSlots` and the home of the mob's own random source.
    pub(super) fn init_fox_mouth(&mut self, id: i32) {
        let (give, pick, coin) = self.mob_rng(id, |r| (r.next_f32() < 0.2, r.next_f32(), r.below(2)));
        if !give {
            return;
        }
        let item = if pick < 0.05 {
            "minecraft:emerald"
        } else if pick < 0.2 {
            "minecraft:egg"
        } else if pick < 0.4 {
            if coin == 0 {
                "minecraft:rabbit_foot"
            } else {
                "minecraft:rabbit_hide"
            }
        } else if pick < 0.6 {
            "minecraft:wheat"
        } else if pick < 0.8 {
            "minecraft:leather"
        } else {
            "minecraft:feather"
        };
        self.mobs.get_mut(&id).unwrap().set_equipment("mainhand", item);
    }

    /// `Fox.dropAllDeathLoot`: the item in the mouth.
    pub(in crate::game) fn drop_fox_mouth(&mut self, id: i32) {
        let Some(m) = self.mobs.get_mut(&id) else {
            return;
        };
        let (stack, position) = (m.equipment_stack("mainhand"), m.position);
        m.clear_equipment("mainhand");
        if let Some(stack) = stack {
            self.spawn_dropped_item(position, stack);
        }
    }

    /// `Fox.getBreedOffspring` and the breeders' trust.
    pub(in crate::game) fn fox_birth(&mut self, foal: i32, a: i32, b: i32, causes: &[Uuid]) {
        let parent = |game: &Game, id: i32| {
            game.mobs
                .get(&id)
                .and_then(|m| m.common.extra.get_str("Type").map(str::to_string))
        };
        let (ta, tb) = (parent(self, a), parent(self, b));
        let from_a = self.mob_rng(foal, |r| r.below(2) == 0);
        if let Some(kind) = if from_a { ta.or(tb) } else { tb.or(ta) } {
            self.mobs
                .get_mut(&foal)
                .unwrap()
                .common
                .extra
                .insert("Type", kind);
        }
        let m = self.mobs.get_mut(&foal).unwrap();
        for &uuid in causes {
            m.fox_trust(uuid);
        }
    }

    fn fox_stay(&mut self, id: i32) {
        self.walk(
            id,
            Walk {
                heading: None,
                speed: 0.0,
                swim_to: None,
                climber: false,
                hop: false,
            },
        );
    }

    fn fox_go(&mut self, id: i32, to: Position, pace: f64) {
        let position = self.mobs[&id].position;
        let heading = (to.z - position.z).atan2(to.x - position.x);
        let speed = f64::from(self.mobs[&id].attributes.speed) * pace;
        self.walk(
            id,
            Walk {
                heading: Some(heading),
                speed,
                swim_to: Some(to.y),
                climber: false,
                hop: false,
            },
        );
    }

    fn fox_clear_states(&mut self, id: i32) {
        let m = self.mobs.get_mut(&id).unwrap();
        for flag in [INTERESTED, CROUCHING, SITTING, SLEEPING, DEFENDING, FACEPLANTED] {
            m.fox_set(flag, false);
        }
        m.beh.fauna.fox.crouch = 0;
    }

    /// `SleepGoal.canSleep` without the countdown.
    fn fox_sleep_ok(&self, id: i32) -> bool {
        let m = &self.mobs[&id];
        let top = BlockPos::new(
            m.position.x.floor() as i32,
            (m.position.y + m.height).floor() as i32,
            m.position.z.floor() as i32,
        );
        self.bright_outside() && !self.sees_sky(top) && !self.fox_alertable(id)
    }

    /// `FoxBehaviorGoal.alertable`: something within 12 x 6 x 12 blocks that would wake it.
    fn fox_alertable(&self, id: i32) -> bool {
        let m = &self.mobs[&id];
        let near = |p: Position| {
            (p.x - m.position.x).abs() <= 12.0
                && (p.y - m.position.y).abs() <= 6.0
                && (p.z - m.position.z).abs() <= 12.0
        };
        self.mobs
            .iter()
            .any(|(&other, o)| other != id && alerts(o) && near(o.position))
            || self.players.iter().any(|p| {
                p.loaded
                    && !p.closing
                    && !matches!(p.game_mode, GameMode::Creative | GameMode::Spectator)
                    && !p.sneaking
                    && !m.fox_trusts(p.profile.uuid)
                    && near(p.position)
            })
    }

    /// The target of a fox, dropped when it is gone.
    fn fox_target(&mut self, id: i32) -> Option<i32> {
        let target = self.mobs[&id].beh.fauna.fox.target?;
        if self.mobs.get(&target).is_some_and(|t| t.health > 0.0) {
            return Some(target);
        }
        let m = self.mobs.get_mut(&id).unwrap();
        m.beh.fauna.fox.target = None;
        for flag in [CROUCHING, INTERESTED, POUNCING, DEFENDING] {
            m.fox_set(flag, false);
        }
        None
    }

    /// `DefendTrustedTargetGoal` and the prey goals.
    fn fox_pick_target(&mut self, id: i32) -> Option<i32> {
        let ticks = self.ticks;
        let m = &self.mobs[&id];
        // A trusted player hurt by a mob lately.
        for uuid in m.fox_trusted() {
            if let Some(&(attacker, at)) = self.mob_world.owner_attacker.get(&uuid)
                && ticks.saturating_sub(at) <= 100
                && let Some((&target, _)) = self.mobs.iter().find(|(_, o)| o.uuid == attacker)
                && target != id
            {
                self.world_sound("entity.fox.aggro", m.position, 1.0, 1.0);
                let m = self.mobs.get_mut(&id).unwrap();
                m.beh.fauna.fox.target = Some(target);
                m.fox_set(DEFENDING, true);
                m.fox_set(SLEEPING, false);
                return Some(target);
            }
        }
        if m.baby_ticks > 0 || self.mob_rng(id, |r| r.below(10)) != 0 {
            return None;
        }
        let prey = self
            .nearby_mobs(id, 16.0, |o| {
                matches!(
                    o.name,
                    "minecraft:chicken"
                        | "minecraft:rabbit"
                        | "minecraft:cod"
                        | "minecraft:salmon"
                        | "minecraft:tropical_fish"
                )
            })
            .into_iter()
            .next()
            .map(|(foe, _)| foe.id)?;
        let m = self.mobs.get_mut(&id).unwrap();
        m.beh.fauna.fox.target = Some(prey);
        m.fox_set(SLEEPING, false);
        Some(prey)
    }

    /// `isPathClear`: the three cells above six points on the line to the target are free.
    fn fox_path_clear(&self, id: i32, target: Position) -> bool {
        let p = self.mobs[&id].position;
        let (dx, dz) = (target.x - p.x, target.z - p.z);
        (0..6).all(|i| {
            let f = f64::from(i) / 6.0;
            (1..4).all(|j| {
                let cell = BlockPos::new(
                    (p.x + dx * f).floor() as i32,
                    (p.y + f64::from(j)).floor() as i32,
                    (p.z + dz * f).floor() as i32,
                );
                self.state_at(cell).is_none_or(|s| !blocks::is_solid(s))
            })
        })
    }

    /// One tick with a target: stalk, crouch, pounce, or fight on.
    fn fox_fight(&mut self, id: i32, target: i32) {
        let ticks = self.ticks;
        let (position, flags) = {
            let m = &self.mobs[&id];
            (m.position, m.fox_flags())
        };
        let (at, name) = {
            let t = &self.mobs[&target];
            (t.position, t.name)
        };
        let stalkable = flags & DEFENDING == 0
            && matches!(
                name,
                "minecraft:chicken"
                    | "minecraft:rabbit"
                    | "minecraft:cod"
                    | "minecraft:salmon"
                    | "minecraft:tropical_fish"
            );
        let distance = dist2(position, at);
        let damage = self.mobs[&id].attributes.damage;
        if flags & POUNCING != 0 {
            self.fox_stay(id);
            let (on_ground, since, here) = {
                let m = &self.mobs[&id];
                (m.on_ground, m.beh.fauna.fox.pounce_since, m.position)
            };
            if distance <= 4.0 {
                self.hurt_mob_by(id, target, here, damage);
                self.fox_end_pounce(id);
            } else if on_ground && ticks > since + 3 {
                let snow = self
                    .state_at(floor_pos(here, 0.0))
                    .is_some_and(|s| blocks::name(s) == Some("minecraft:snow"));
                if snow {
                    let m = self.mobs.get_mut(&id).unwrap();
                    m.fox_set(FACEPLANTED, true);
                    m.beh.fauna.fox.faceplant_until = ticks + 40;
                    m.beh.fauna.fox.target = None;
                }
                self.fox_end_pounce(id);
            } else if ticks > since + 60 {
                self.fox_end_pounce(id);
            }
            return;
        }
        if stalkable && flags & CROUCHING == 0 && flags & INTERESTED == 0 && distance > 36.0 {
            self.fox_go(id, at, 0.69);
            return;
        }
        if stalkable {
            let crouch = {
                let m = self.mobs.get_mut(&id).unwrap();
                m.fox_set(INTERESTED, true);
                m.fox_set(CROUCHING, true);
                m.beh.fauna.fox.crouch += 1;
                m.beh.fauna.fox.crouch
            };
            self.fox_stay(id);
            self.fox_face(id, at);
            if crouch >= CROUCH_TICKS {
                if self.fox_path_clear(id, at) {
                    self.fox_pounce(id, at);
                } else {
                    let m = self.mobs.get_mut(&id).unwrap();
                    m.fox_set(CROUCHING, false);
                    m.fox_set(INTERESTED, false);
                    m.beh.fauna.fox.crouch = 0;
                }
            }
            return;
        }
        // `FoxMeleeAttackGoal` and `LeapAtTargetGoal`.
        self.fox_go(id, at, 0.66);
        if (4.0..=16.0).contains(&distance)
            && self.mobs[&id].on_ground
            && self.mob_rng(id, |r| r.below(5)) == 0
        {
            let length = distance.sqrt();
            let m = self.mobs.get_mut(&id).unwrap();
            m.velocity.x += (at.x - position.x) / length * 0.4;
            m.velocity.z += (at.z - position.z) / length * 0.4;
            m.velocity.y = 0.4;
        }
        if distance <= 2.0 && ticks >= self.mobs[&id].next_attack_at {
            self.mobs.get_mut(&id).unwrap().next_attack_at = ticks + 20;
            self.hurt_mob_by(id, target, position, damage);
        }
    }

    fn fox_face(&mut self, id: i32, at: Position) {
        let m = self.mobs.get_mut(&id).unwrap();
        let heading = (at.z - m.position.z).atan2(at.x - m.position.x);
        m.rotation.yaw = heading.to_degrees() as f32 - 90.0;
    }

    fn fox_pounce(&mut self, id: i32, at: Position) {
        let ticks = self.ticks;
        let m = self.mobs.get_mut(&id).unwrap();
        let (dx, dy, dz) = (at.x - m.position.x, at.y - m.position.y, at.z - m.position.z);
        let length = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0e-6);
        m.velocity.x += dx / length * 0.8;
        m.velocity.y += 0.9;
        m.velocity.z += dz / length * 0.8;
        m.on_ground = false;
        m.fox_set(POUNCING, true);
        m.fox_set(INTERESTED, false);
        m.beh.fauna.fox.pounce_since = ticks;
    }

    fn fox_end_pounce(&mut self, id: i32) {
        let m = self.mobs.get_mut(&id).unwrap();
        for flag in [CROUCHING, INTERESTED, POUNCING] {
            m.fox_set(flag, false);
        }
        m.beh.fauna.fox.crouch = 0;
    }

    /// `AvoidEntityGoal`: away from players and from wolves and polar bears.
    fn fox_avoid(&mut self, id: i32) -> bool {
        let m = &self.mobs[&id];
        if m.fox_flags() & DEFENDING != 0 {
            return false;
        }
        let position = m.position;
        let mut from: Option<(f64, Position)> = None;
        for p in &self.players {
            if !p.loaded
                || p.closing
                || p.sneaking
                || matches!(p.game_mode, GameMode::Creative | GameMode::Spectator)
                || m.fox_trusts(p.profile.uuid)
            {
                continue;
            }
            let d = dist2(position, p.position);
            if d <= 256.0 && from.is_none_or(|(best, _)| d < best) {
                from = Some((d, p.position));
            }
        }
        for o in self.mobs.values() {
            let wolf = o.name == "minecraft:wolf" && o.owner().is_none();
            if (wolf || o.name == "minecraft:polar_bear") && o.health > 0.0 {
                let d = dist2(position, o.position);
                if d <= 64.0 && from.is_none_or(|(best, _)| d < best) {
                    from = Some((d, o.position));
                }
            }
        }
        let Some((_, away)) = from else {
            return false;
        };
        let heading = (position.z - away.z).atan2(position.x - away.x);
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.75;
        self.walk(
            id,
            Walk {
                heading: Some(heading),
                speed,
                swim_to: None,
                climber: false,
                hop: false,
            },
        );
        true
    }

    /// `SeekShelterGoal` (`FleeSunGoal`): out of the sun, or out of the thunder.
    fn fox_shelter(&mut self, id: i32) -> bool {
        let ticks = self.ticks;
        if let Some((goal, until)) = self.mobs[&id].beh.fauna.fox.shelter {
            let position = self.mobs[&id].position;
            if ticks >= until || (goal[0] - position.x).hypot(goal[1] - position.z) < 1.0 {
                self.mobs.get_mut(&id).unwrap().beh.fauna.fox.shelter = None;
                return false;
            }
            self.fox_go(
                id,
                Position {
                    x: goal[0],
                    y: position.y,
                    z: goal[1],
                },
                0.6,
            );
            return true;
        }
        let here = floor_pos(self.mobs[&id].position, 0.0);
        let exposed = self.sees_sky(here);
        let wanted = if self.thundering_here() && exposed {
            true
        } else {
            let m = self.mobs.get_mut(&id).unwrap();
            if m.beh.fauna.fox.shelter_wait > 0 {
                m.beh.fauna.fox.shelter_wait -= 1;
                false
            } else {
                m.beh.fauna.fox.shelter_wait = 100;
                self.bright_outside() && exposed
            }
        };
        if !wanted {
            return false;
        }
        for _ in 0..10 {
            let (dx, dy, dz) = self.mob_rng(id, |r| {
                (
                    r.below(21) as i32 - 10,
                    r.below(7) as i32 - 3,
                    r.below(21) as i32 - 10,
                )
            });
            let cell = BlockPos::new(here.x + dx, here.y + dy, here.z + dz);
            let air = self.state_at(cell).is_some_and(blocks::is_air);
            let floor = self
                .state_at(BlockPos::new(cell.x, cell.y - 1, cell.z))
                .is_some_and(blocks::is_solid);
            if air && floor && !self.sees_sky(cell) {
                let m = self.mobs.get_mut(&id).unwrap();
                m.beh.fauna.fox.shelter =
                    Some(([f64::from(cell.x) + 0.5, f64::from(cell.z) + 0.5], ticks + 200));
                for flag in [INTERESTED, CROUCHING, SITTING, SLEEPING, DEFENDING] {
                    m.fox_set(flag, false);
                }
                return true;
            }
        }
        false
    }

    /// `Fox.aiStep`: eating the food in its mouth.
    fn fox_eat(&mut self, id: i32) {
        let (food, target, on_ground, sleeping) = {
            let m = &mut self.mobs.get_mut(&id).unwrap();
            m.beh.fauna.fox.eaten += 1;
            let item = m.equipment("mainhand").and_then(items::id);
            (
                item.is_some_and(|i| items::food(i).is_some()),
                m.beh.fauna.fox.target,
                m.on_ground,
                m.fox_has(SLEEPING),
            )
        };
        if !food || target.is_some() || !on_ground || sleeping {
            return;
        }
        let eaten = self.mobs[&id].beh.fauna.fox.eaten;
        let position = self.mobs[&id].position;
        if eaten > 600 {
            let m = self.mobs.get_mut(&id).unwrap();
            m.clear_equipment("mainhand");
            m.beh.fauna.fox.eaten = 0;
            self.world_sound("entity.fox.eat", position, 1.0, 1.0);
        } else if eaten > 560 && self.mob_rng(id, |r| r.next_f32()) < 0.1 {
            self.world_sound("entity.fox.eat", position, 1.0, 1.0);
            self.mob_status(id, EntityStatus::Event(45));
        }
    }

    /// `FoxSearchForItemsGoal`: pick up an item within 8 blocks with an empty mouth.
    fn fox_items(&mut self, id: i32) -> bool {
        let m = &self.mobs[&id];
        if m.equipment("mainhand").is_some() || m.baby_ticks > 0 {
            return false;
        }
        let position = m.position;
        let near = self
            .items
            .values()
            .filter(|it| {
                it.pickup_delay == 0
                    && (it.position.x - position.x).abs() <= 8.0
                    && (it.position.y - position.y).abs() <= 8.0
                    && (it.position.z - position.z).abs() <= 8.0
            })
            .min_by(|a, b| dist2(position, a.position).total_cmp(&dist2(position, b.position)))
            .map(|it| it.position);
        let Some(at) = near else {
            return false;
        };
        // Searching is a goal; taking is a separate contact pass, with
        // the Mob.canPickUpLoot and mob_griefing guards.
        if m.bbox().inflate(1.0, 0.0, 1.0).intersects(&super::Bx::around(at, 0.25, 0.25)) {
            return true;
        }
        self.fox_go(id, at, 0.66);
        true
    }

    /// `Fox.pickUpItem`: one item goes in the mouth, the rest of the stack is dropped.
    pub(super) fn fox_pick_up(&mut self, id: i32, iid: i32) -> bool {
        let mob = &self.mobs[&id];
        let mut stack = self.items[&iid].stack.clone();
        let held = mob.equipment_stack("mainhand");
        if let Some(old) = &held
            && (mob.beh.fauna.fox.eaten == 0 || items::food(stack.item).is_none() || items::food(old.item).is_some())
        {
            return false;
        }
        let (position, rotation, uuid) = (mob.position, mob.rotation, mob.uuid);
        self.take_contact_item(id, iid, 1);
        if let Some(rest) = self.items.remove(&iid) {
            // Fox.dropItemStack splits the rest back at its feet, keeping all
            // components rather than reconstructing a default item.
            let velocity = self.drop_velocity();
            self.spawn_item_raw(position, rest.stack, velocity, 0);
        }
        if let Some(old) = held {
            let yaw = f64::from(rotation.yaw).to_radians();
            let pitch = f64::from(rotation.pitch).to_radians();
            let at = Position {
                x: position.x - yaw.sin() * pitch.cos(),
                y: position.y + 1.0,
                z: position.z + yaw.cos() * pitch.cos(),
            };
            let velocity = self.drop_velocity();
            if let Some(item) = self.spawn_item_raw(at, old, velocity, 40)
                && let Some(thrown) = self.items.get_mut(&item)
            {
                thrown.thrower = Some(uuid);
            }
            self.world_sound("entity.fox.spit", position, 1.0, 1.0);
        }
        stack.count = 1;
        if let Some(m) = self.mobs.get_mut(&id) {
            m.set_equipment_stack("mainhand", Some(&stack));
            m.beh.fauna.fox.eaten = 0;
        }
        true
    }

    /// `FoxEatBerriesGoal`: walk to a ripe sweet berry bush and pick it.
    fn fox_berries(&mut self, id: i32) -> bool {
        let ticks = self.ticks;
        let here = floor_pos(self.mobs[&id].position, 0.0);
        if let Some((cell, waited)) = self.mobs[&id].beh.fauna.fox.berry {
            let ripe = self
                .state_at(cell)
                .is_some_and(|s| berry_age(s).is_some_and(|a| a >= 2));
            let to = Position {
                x: f64::from(cell.x) + 0.5,
                y: f64::from(cell.y),
                z: f64::from(cell.z) + 0.5,
            };
            if !ripe {
                self.mobs.get_mut(&id).unwrap().beh.fauna.fox.berry = None;
                return false;
            }
            let position = self.mobs[&id].position;
            if dist2(position, to) > 4.0 {
                self.fox_go(id, to, 0.66);
                return true;
            }
            self.fox_stay(id);
            if waited >= 40 {
                self.fox_pick_berries(id, cell);
                self.mobs.get_mut(&id).unwrap().beh.fauna.fox.berry = None;
            } else {
                self.mobs.get_mut(&id).unwrap().beh.fauna.fox.berry = Some((cell, waited + 1));
            }
            return true;
        }
        if ticks < self.mobs[&id].beh.fauna.fox.berry_at {
            return false;
        }
        let wait = 200 + u64::from(self.mob_rng(id, |r| r.below(200)));
        self.mobs.get_mut(&id).unwrap().beh.fauna.fox.berry_at = ticks + wait;
        for dy in -1..=1 {
            for dx in -12..=12 {
                for dz in -12..=12 {
                    let cell = BlockPos::new(here.x + dx, here.y + dy, here.z + dz);
                    if self
                        .state_at(cell)
                        .is_some_and(|s| berry_age(s).is_some_and(|a| a >= 2))
                    {
                        let m = self.mobs.get_mut(&id).unwrap();
                        m.beh.fauna.fox.berry = Some((cell, 0));
                        m.fox_set(SITTING, false);
                        return false;
                    }
                }
            }
        }
        false
    }

    fn fox_pick_berries(&mut self, id: i32, cell: BlockPos) {
        let Some(state) = self.state_at(cell) else {
            return;
        };
        let Some(age) = berry_age(state) else {
            return;
        };
        if !self.rule(composter_world::gamerules::Rule::MobGriefing) {
            return;
        }
        let mut count = 1 + self.mob_rng(id, |r| r.below(2)) as i32 + i32::from(age == 3);
        if self.mobs[&id].equipment("mainhand").is_none() {
            self.mobs
                .get_mut(&id)
                .unwrap()
                .set_equipment("mainhand", "minecraft:sweet_berries");
            count -= 1;
        }
        let position = Position {
            x: f64::from(cell.x) + 0.5,
            y: f64::from(cell.y) + 0.5,
            z: f64::from(cell.z) + 0.5,
        };
        if count > 0
            && let Some(item) = items::id("minecraft:sweet_berries")
        {
            self.drop_stack(position, item, count);
        }
        self.world_sound("block.sweet_berry_bush.pick_berries", position, 1.0, 1.0);
        if let Some(next) = blocks::state_from_properties("minecraft:sweet_berry_bush", &[("age", "1")]) {
            self.set_block(cell, next);
        }
    }

    /// The per tick behaviour of a fox. True when it has used up the tick.
    pub(super) fn tick_fox(&mut self, id: i32) -> bool {
        let ticks = self.ticks;
        self.fox_eat(id);
        let position = self.mobs[&id].position;
        let in_water = self
            .state_at(floor_pos(position, 0.1))
            .is_some_and(super::species::is_water);
        let mut target = self.fox_target(id);
        if in_water || target.is_some() || self.thundering_here() {
            self.mobs.get_mut(&id).unwrap().fox_set(SLEEPING, false);
        }
        if in_water || self.mobs[&id].fox_has(SLEEPING) {
            self.mobs.get_mut(&id).unwrap().fox_set(SITTING, false);
        }
        let flags = self.mobs[&id].fox_flags();
        if flags & FACEPLANTED != 0 {
            if ticks >= self.mobs[&id].beh.fauna.fox.faceplant_until {
                self.mobs.get_mut(&id).unwrap().fox_set(FACEPLANTED, false);
            } else {
                self.fox_stay(id);
                return true;
            }
        }
        if flags & SLEEPING != 0 {
            if self.fox_sleep_ok(id) {
                self.fox_stay(id);
                return true;
            }
            let wait = self.mob_rng(id, |r| r.below(140)) as i32;
            self.fox_clear_states(id);
            self.mobs.get_mut(&id).unwrap().beh.fauna.fox.sleep_wait = Some(wait);
        }
        if target.is_none() {
            target = self.fox_pick_target(id);
        }
        if let Some(target) = target {
            self.fox_fight(id, target);
            return true;
        }
        if flags & (CROUCHING | INTERESTED) != 0 {
            let m = self.mobs.get_mut(&id).unwrap();
            m.fox_set(CROUCHING, false);
            m.fox_set(INTERESTED, false);
        }
        if self.fox_avoid(id) || self.fox_shelter(id) {
            return true;
        }
        // `SleepGoal`.
        let wait = match self.mobs[&id].beh.fauna.fox.sleep_wait {
            Some(wait) => wait,
            None => self.mob_rng(id, |r| r.below(140)) as i32,
        };
        if wait > 0 {
            self.mobs.get_mut(&id).unwrap().beh.fauna.fox.sleep_wait = Some(wait - 1);
        } else if self.fox_sleep_ok(id) {
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.fauna.fox.sleep_wait = Some(0);
            for flag in [SITTING, CROUCHING, INTERESTED] {
                m.fox_set(flag, false);
            }
            m.fox_set(SLEEPING, true);
            self.fox_stay(id);
            return true;
        } else {
            self.mobs.get_mut(&id).unwrap().beh.fauna.fox.sleep_wait = Some(0);
        }
        if self.fox_berries(id) || self.fox_items(id) {
            return true;
        }
        // `PerchAndSearchGoal`: now and then a fox sits and looks around.
        let m = &self.mobs[&id];
        if m.fox_has(SITTING) {
            if ticks < m.beh.fauna.fox.sit_until {
                self.fox_stay(id);
                return true;
            }
            self.mobs.get_mut(&id).unwrap().fox_set(SITTING, false);
        } else if self.mob_rng(id, |r| r.next_f32()) < 0.02 && !self.fox_alertable(id) {
            let looks = 2 + self.mob_rng(id, |r| r.below(3));
            let wait = 80 + self.mob_rng(id, |r| r.below(20));
            let m = self.mobs.get_mut(&id).unwrap();
            m.fox_set(SITTING, true);
            m.beh.fauna.fox.sit_until = ticks + u64::from(looks * wait);
            self.fox_stay(id);
            return true;
        }
        false
    }
}

/// The `age` of a sweet berry bush state.
fn berry_age(state: composter_world::BlockState) -> Option<u8> {
    (blocks::name(state) == Some("minecraft:sweet_berry_bush"))
        .then(|| blocks::properties(state).find(|(k, _)| *k == "age")?.1.parse().ok())
        .flatten()
}

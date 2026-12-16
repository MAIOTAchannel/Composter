//! The bee (`Bee`): nectar, pollination, hives, crop growth, anger and the sting.
//!
//! * Saved fields (vanilla names, in `common.extra`): `HasNectar`, `HasStung`,
//!   `TicksSincePollination`, `CannotEnterHiveTicks`, `CropsGrownSincePollination`,
//!   `flower_pos`, `hive_pos`, and for the anger `AngerTime` / `AngryAt`. The goals' working
//!   state is [`BeeState`]. The synced `DATA_FLAGS_ID` byte is roll 2, has stung 4, has nectar 8.
//! * `BeePollinateGoal`: with no nectar, dry weather and a `#bee_attractive` flower within 5
//!   blocks (Manhattan) it remembers the flower, hovers 0.6 blocks over it and after 400 ticks
//!   of hovering (then 20 % per tick, at most 600 ticks) has nectar. It looks for the next
//!   flower 200 ticks later.
//! * `BeeGoToKnownFlowerGoal`: after 600 ticks without nectar it flies back to the flower it
//!   remembers (2400 ticks at most).
//! * `BeeLocateHiveGoal` / `BeeGoToHiveGoal` / `BeeEnterHiveGoal`: a bee that wants to go home
//!   (it has nectar, has gone 3600 ticks without nectar, or the day timeline says bees stay in
//!   the hive: 12542 to 23460 of the day) finds a beehive or bee nest with room within 20
//!   blocks (every 200 ticks), flies there (2400 ticks at most, then it forgets the hive) and
//!   enters when within 2 blocks. Fire near the hive, a campfire below it (`isSedated` only
//!   calms) or an angry bee keeps it out.
//! * `BeeGrowCropGoal`: with nectar and a valid hive it grows `#bee_growables` crops below it
//!   (1 in 30 per tick, 10 per nectar).
//! * Anger: a hurt bee (and the bees around it) is angry at the player, flies at it (1.4 x),
//!   rolls within 2 blocks, stings (2 damage, Poison 10 s on Normal and 18 s on Hard), has
//!   stung afterwards and dies on average within 1200 ticks of stinging.
//! * A bee in water for more than 20 ticks drowns; breeding and food are in `breeding.rs`.
//!
//! Not modelled: the bee's own look control and wing roll, `BeeHurtByOtherGoal`'s line of sight
//! check, the unreachable flower cache, the hive blacklist, following a parent, the tempt goal
//! for any item but a flower, the stinger count of the victim.

use composter_data::{blocks, tags};
use composter_nbt::{Compound, Tag};
use composter_world::BlockPos;

use super::super::Game;
use super::super::fluids::{property, with_property};
use super::Mob;
use super::species::{floor_pos, is_water};
use crate::extension::DamageCause;
use crate::session::{Position, SpeciesPose};

pub(in crate::game) const NAME: &str = "minecraft:bee";

const STING_DEATH_TICKS: u32 = 1200;
const NO_NECTAR_HOME_TICKS: u32 = 3600;
const KNOWN_FLOWER_TICKS: u32 = 600;
const MAX_TRAVEL_TICKS: u32 = 2400;
const POLLINATE_MIN: u32 = 400;
const POLLINATE_MAX: u32 = 600;
const MAX_CROPS: i32 = 10;
const FLY_SPEED: f64 = 0.12;

/// The goals' working state (not saved).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct BeeState {
    pub no_nectar: u32,
    pub since_sting: u32,
    pub under_water: u32,
    pub locate_hive_cooldown: u32,
    pub locate_flower_cooldown: u32,
    pub pollinating: bool,
    pub pollinate_ticks: u32,
    pub good_ticks: u32,
    pub hover: Option<[f64; 3]>,
    pub travel_ticks: u32,
    pub rolling: bool,
    pub initialised: bool,
}

/// What [`Game::release_hive_bees`] was asked for (`BeeReleaseStatus`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum Release {
    HoneyDelivered,
    Released,
    Emergency,
}

impl Mob {
    fn bee_flag(&self, key: &str) -> bool {
        self.common.extra.get_i32(key).is_some_and(|v| v != 0)
            || matches!(self.common.extra.get(key), Some(Tag::Byte(b)) if *b != 0)
    }

    fn bee_set_flag(&mut self, key: &str, value: bool) {
        self.common.extra.insert(key, Tag::Byte(i8::from(value)));
    }

    pub(in crate::game) fn bee_has_nectar(&self) -> bool {
        self.bee_flag("HasNectar")
    }

    pub(in crate::game) fn bee_has_stung(&self) -> bool {
        self.bee_flag("HasStung")
    }

    fn pos_of(&self, key: &str) -> Option<[i32; 3]> {
        match self.common.extra.get(key) {
            Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
            _ => None,
        }
    }

    fn set_pos(&mut self, key: &str, pos: Option<[i32; 3]>) {
        match pos {
            Some(p) => {
                self.common.extra.insert(key, Tag::IntArray(p.to_vec()));
            }
            None => {
                self.common.extra.0.remove(key);
            }
        }
    }

    pub(in crate::game) fn bee_hive(&self) -> Option<[i32; 3]> {
        self.pos_of("hive_pos")
    }

    pub(in crate::game) fn bee_flower(&self) -> Option<[i32; 3]> {
        self.pos_of("flower_pos")
    }

    /// `Bee.DATA_FLAGS_ID`.
    pub(in crate::game) fn bee_pose(&self) -> SpeciesPose {
        let mut flags = 0;
        if self.beh.fauna.bee.rolling {
            flags |= 2;
        }
        if self.bee_has_stung() {
            flags |= 4;
        }
        if self.bee_has_nectar() {
            flags |= 8;
        }
        SpeciesPose::Flags(flags)
    }

    /// The anger as `AngerTime` and `AngryAt` (what `NeutralMob.addPersistentAngerSaveData` writes).
    pub(super) fn store_bee(&self, now: u64, common: &mut composter_world::EntityCommon) {
        let remaining = self.ai.provoked_until.saturating_sub(now).min(i32::MAX as u64);
        common.extra.insert("AngerTime", remaining as i32);
        match self.beh.angry_at {
            Some(uuid) if remaining > 0 => {
                let (hi, lo) = uuid.as_u64_pair();
                common.extra.insert(
                    "AngryAt",
                    Tag::IntArray(vec![(hi >> 32) as i32, hi as i32, (lo >> 32) as i32, lo as i32]),
                );
            }
            _ => {
                common.extra.0.remove("AngryAt");
            }
        }
    }
}

/// `Bee.attractsBees`: a `#bee_attractive` block that is not waterlogged (only the upper half
/// of a sunflower).
pub(in crate::game) fn attracts_bees(state: composter_world::BlockState) -> bool {
    if !tags::block_has_tag(state, "bee_attractive") || property(state, "waterlogged") == Some("true")
    {
        return false;
    }
    if blocks::name(state) == Some("minecraft:sunflower") {
        return property(state, "half") == Some("upper");
    }
    true
}

fn is_hive(state: composter_world::BlockState) -> bool {
    tags::block_has_tag(state, "beehives")
}

/// The `gameplay/bees_stay_in_hive` timeline track: true from 12542 to 23460 of the day.
pub(in crate::game) fn bees_stay_in_hive(time_of_day: u64) -> bool {
    let t = time_of_day % 24_000;
    (12_542..23_460).contains(&t)
}

fn distance_sq(a: Position, b: [f64; 3]) -> f64 {
    (a.x - b[0]).powi(2) + (a.y - b[1]).powi(2) + (a.z - b[2]).powi(2)
}

fn center(p: [i32; 3]) -> [f64; 3] {
    [f64::from(p[0]) + 0.5, f64::from(p[1]) + 0.5, f64::from(p[2]) + 0.5]
}

impl Game {
    /// `finalizeSpawn` of a bee: the delays the goals start with.
    pub(super) fn init_bee(&mut self, id: i32) {
        let flower_wait = 20 + self.mob_rng(id, |r| r.below(41));
        let state = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.bee;
        state.locate_flower_cooldown = flower_wait;
        state.initialised = true;
    }

    fn bee_hive_entity(&self, pos: [i32; 3]) -> Option<&composter_world::Beehive> {
        match self.chunks.entity(BlockPos::new(pos[0], pos[1], pos[2]))? {
            composter_world::BlockEntity::Beehive(h) => Some(h),
            _ => None,
        }
    }

    /// `Bee.getBeehiveBlockEntity`: the hive the bee remembers, if it is near and still there.
    fn bee_valid_hive(&self, id: i32) -> Option<[i32; 3]> {
        let m = &self.mobs[&id];
        let hive = m.bee_hive()?;
        if distance_sq(m.position, center(hive)) > 48.0 * 48.0 {
            return None;
        }
        let pos = BlockPos::new(hive[0], hive[1], hive[2]);
        self.block_at(pos).filter(|s| is_hive(*s))?;
        self.bee_hive_entity(hive).map(|_| hive)
    }

    /// `BeehiveBlockEntity.isFireNearby`.
    pub(in crate::game) fn hive_near_fire(&self, pos: BlockPos) -> bool {
        (-1..=1).any(|dx| {
            (-1..=1).any(|dy| {
                (-1..=1).any(|dz| {
                    self.block_at(BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz))
                        .and_then(blocks::name)
                        .is_some_and(|n| n == "minecraft:fire" || n == "minecraft:soul_fire")
                })
            })
        })
    }

    /// `CampfireBlock.isSmokeyPos`: walking down up to 5 blocks, a lit campfire calms bees; the
    /// first block whose collision shape meets the 4x4 "virtual post" over the hive's column
    /// blocks the smoke unless the campfire is right beneath it.
    pub(in crate::game) fn hive_sedated(&self, pos: BlockPos) -> bool {
        let lit = |s: composter_world::BlockState| {
            super::super::campfire::is_campfire(s) && super::super::campfire::is_lit(s)
        };
        for dy in 1..=5 {
            let at = BlockPos::new(pos.x, pos.y - dy, pos.z);
            let Some(state) = self.block_at(at) else {
                return false;
            };
            if lit(state) {
                return true;
            }
            let blocked = composter_data::blocks::collision_boxes(state)
                .iter()
                .any(|b| b.min_x < 0.625 && b.max_x > 0.375 && b.min_z < 0.625 && b.max_z > 0.375);
            if blocked {
                let below = BlockPos::new(at.x, at.y - 1, at.z);
                return self.block_at(below).is_some_and(lit);
            }
        }
        false
    }

    /// `BeehiveBlockEntity.addOccupant` for the bee `id`: stores it and removes the entity.
    fn bee_enter_hive(&mut self, id: i32, hive: [i32; 3]) -> bool {
        let pos = BlockPos::new(hive[0], hive[1], hive[2]);
        if !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        // `EntityEnterBlockEvent`: a cancelled one keeps the bee outside.
        if !self.entity_enter_block_allowed(id, pos) {
            return false;
        }
        let Some(record) = self.mobs[&id].to_record(self.ticks) else {
            return false;
        };
        let mut data = composter_anvil::entity_to_nbt(&record);
        for key in [
            "Air", "drop_chances", "equipment", "Brain", "CanPickUpLoot", "DeathTime", "fall_distance",
            "FallFlying", "Fire", "HurtTime", "LeftHanded", "Motion", "NoGravity", "OnGround",
            "PortalCooldown", "Pos", "Rotation", "sleeping_pos", "CannotEnterHiveTicks",
            "TicksSincePollination", "CropsGrownSincePollination", "hive_pos", "Passengers", "leash",
            "UUID",
        ] {
            data.0.remove(key);
        }
        let min_ticks = if self.mobs[&id].bee_has_nectar() { 2400 } else { 600 };
        let flower = self.mobs[&id].bee_flower();
        let take_flower = self.rng.below(2) == 0;
        let Some(composter_world::BlockEntity::Beehive(h)) = self.chunks.entity_mut(pos) else {
            return false;
        };
        if h.bees.len() >= 3 {
            return false;
        }
        h.bees.push(composter_world::HiveBee {
            entity: composter_world::Component(Tag::Compound(data)),
            ticks_in_hive: 0,
            min_ticks_in_hive: min_ticks,
        });
        if let Some(f) = flower
            && (h.flower_pos.is_none() || take_flower)
        {
            h.flower_pos = Some(f);
        }
        self.chunks.tickers.insert(pos);
        self.mobs.remove(&id);
        self.block_sound(pos, "block.beehive.enter", 1.0, 1.0, None);
        true
    }

    /// `BeehiveBlockEntity.releaseOccupant` for one stored bee. The new entity's id, or `None`
    /// when the bee must stay inside.
    fn release_bee(
        &mut self,
        pos: BlockPos,
        state: composter_world::BlockState,
        bee: &composter_world::HiveBee,
        flower: Option<[i32; 3]>,
        status: Release,
    ) -> Option<i32> {
        if status != Release::Emergency && bees_stay_in_hive(self.world.time_of_day) {
            return None;
        }
        let facing = property(state, "facing").unwrap_or("north");
        let (fx, fz) = match facing {
            "south" => (0, 1),
            "west" => (-1, 0),
            "east" => (1, 0),
            _ => (0, -1),
        };
        let front = BlockPos::new(pos.x + fx, pos.y, pos.z + fz);
        let blocked = self
            .block_at(front)
            .is_some_and(blocks::blocks_motion);
        if blocked && status != Release::Emergency {
            return None;
        }
        let Tag::Compound(mut data) = bee.entity.0.clone() else {
            return None;
        };
        let width = 0.7;
        let delta = if blocked { 0.0 } else { 0.55 + width / 2.0 };
        let at = Position {
            x: f64::from(pos.x) + 0.5 + delta * f64::from(fx),
            y: f64::from(pos.y) + 0.5 - 0.6 / 2.0,
            z: f64::from(pos.z) + 0.5 + delta * f64::from(fz),
        };
        let uuid = self.rng.uuid();
        let (hi, lo) = uuid.as_u64_pair();
        data.insert(
            "UUID",
            Tag::IntArray(vec![(hi >> 32) as i32, hi as i32, (lo >> 32) as i32, lo as i32]),
        );
        data.insert(
            "Pos",
            Tag::List(vec![Tag::Double(at.x), Tag::Double(at.y), Tag::Double(at.z)]),
        );
        data.insert("Motion", Tag::List(vec![Tag::Double(0.0); 3]));
        let record = composter_anvil::entity_from_nbt(&data);
        let id = self.restore_mob(record)?;
        // `Occupant.createEntity`: the age and love time pass while inside.
        let ticks = bee.ticks_in_hive.max(0) as u32;
        let remembered = flower.filter(|_| self.rng.next_f32() < 0.9);
        let lift = {
            let m = self.mobs.get_mut(&id).unwrap();
            m.set_pos("hive_pos", Some([pos.x, pos.y, pos.z]));
            m.baby_ticks = m.baby_ticks.saturating_sub(ticks);
            m.love_ticks = m.love_ticks.saturating_sub(ticks);
            if m.bee_flower().is_none()
                && let Some(f) = remembered
            {
                m.set_pos("flower_pos", Some(f));
            }
            m.beh.fauna.bee.initialised = true;
            status == Release::HoneyDelivered
        };
        if lift {
            self.mobs.get_mut(&id).unwrap().bee_set_flag("HasNectar", false);
            self.mobs
                .get_mut(&id)
                .unwrap()
                .common
                .extra
                .insert("CropsGrownSincePollination", 0);
            let level = property(state, "honey_level").and_then(|v| v.parse::<i32>().ok());
            if let Some(level) = level
                && level < 5
            {
                let mut gain = if self.rng.below(100) == 0 { 2 } else { 1 };
                if level + gain > 5 {
                    gain -= 1;
                }
                if let Some(next) = with_property(state, "honey_level", &(level + gain).to_string())
                {
                    self.apply_block_changes(
                        &[(pos, next)],
                        super::super::blocks::ContainerFate::Drop,
                    );
                }
            }
        }
        self.block_sound(pos, "block.beehive.exit", 1.0, 1.0, None);
        Some(id)
    }

    /// `BeehiveBlockEntity.emptyAllLivingFromHive`: releases every bee. With a player, the
    /// bees within 4 blocks of it become angry at it (or, next to a campfire, stay out of the
    /// hive for 400 ticks).
    pub(in crate::game) fn empty_hive(
        &mut self,
        pos: BlockPos,
        player: Option<usize>,
        status: Release,
    ) -> Vec<i32> {
        let Some(state) = self.block_at(pos) else {
            return Vec::new();
        };
        let (bees, flower) = match self.chunks.entity(pos) {
            Some(composter_world::BlockEntity::Beehive(h)) => (h.bees.clone(), h.flower_pos),
            _ => return Vec::new(),
        };
        let mut kept = Vec::new();
        let mut released = Vec::new();
        for bee in bees {
            match self.release_bee(pos, state, &bee, flower, status) {
                Some(id) => released.push(id),
                None => kept.push(bee),
            }
        }
        if let Some(composter_world::BlockEntity::Beehive(h)) = self.chunks.entity_mut(pos) {
            h.bees = kept;
        }
        if let Some(i) = player {
            let at = self.players[i].position;
            let target = self.players[i].profile.uuid;
            let sedated = self.hive_sedated(pos);
            for &id in &released {
                if distance_sq(at, [self.mobs[&id].position.x, self.mobs[&id].position.y, self.mobs[&id].position.z])
                    <= 16.0
                {
                    if sedated {
                        self.mobs.get_mut(&id).unwrap().common.extra.insert("CannotEnterHiveTicks", 400);
                    } else {
                        self.anger_bee_at(id, target);
                    }
                }
            }
        }
        released
    }

    pub(in crate::game) fn anger_bee_at(&mut self, id: i32, target: uuid::Uuid) {
        let until = self.ticks + 400 + u64::from(self.rng.below(400));
        let m = self.mobs.get_mut(&id).unwrap();
        m.ai.provoked_until = until;
        m.beh.angry_at = Some(target);
        m.beh.alerted = true;
    }

    /// `BeehiveBlock.angerNearbyBees`: the bees within 8 x 6 x 8 of the hive pick one of the
    /// players there as their target.
    pub(in crate::game) fn anger_bees_near(&mut self, pos: BlockPos) {
        let near = |p: Position| {
            (p.x - (f64::from(pos.x) + 0.5)).abs() <= 8.5
                && (p.z - (f64::from(pos.z) + 0.5)).abs() <= 8.5
                && (p.y - f64::from(pos.y)).abs() <= 6.5
        };
        let bees: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.name == NAME && m.alive() && near(m.position))
            .map(|(&id, _)| id)
            .collect();
        let players: Vec<uuid::Uuid> = self
            .players
            .iter()
            .filter(|p| p.loaded && !p.closing && near(p.position))
            .map(|p| p.profile.uuid)
            .collect();
        if bees.is_empty() || players.is_empty() {
            return;
        }
        for id in bees {
            if !self.is_angry(id) {
                let pick = players[self.rng.below(players.len() as u32) as usize];
                self.anger_bee_at(id, pick);
            }
        }
    }

    /// `BeehiveBlockEntity.serverTick` for one hive: ages the bees inside and releases the
    /// ones whose time is up.
    pub(in crate::game) fn tick_beehives(&mut self) {
        let active: Vec<BlockPos> = self.chunks.tickers.iter().copied().collect();
        for pos in active {
            let Some(composter_world::BlockEntity::Beehive(hive)) = self.chunks.entity(pos) else {
                continue;
            };
            if self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            let Some(state) = self.block_at(pos).filter(|s| is_hive(*s)) else {
                self.chunks.tickers.remove(&pos);
                continue;
            };
            if hive.bees.is_empty() {
                self.chunks.tickers.remove(&pos);
                continue;
            }
            let flower = hive.flower_pos;
            let mut due = Vec::new();
            if let Some(composter_world::BlockEntity::Beehive(h)) = self.chunks.entity_mut(pos) {
                for (index, bee) in h.bees.iter_mut().enumerate() {
                    let over = bee.ticks_in_hive > bee.min_ticks_in_hive;
                    bee.ticks_in_hive += 1;
                    if over {
                        due.push(index);
                    }
                }
            }
            // Newest index first so the removals do not shift the rest.
            for index in due.into_iter().rev() {
                let bee = match self.chunks.entity(pos) {
                    Some(composter_world::BlockEntity::Beehive(h)) => h.bees[index].clone(),
                    _ => break,
                };
                let nectar = matches!(&bee.entity.0, Tag::Compound(c) if matches!(c.get("HasNectar"), Some(Tag::Byte(b)) if *b != 0));
                let status = if nectar { Release::HoneyDelivered } else { Release::Released };
                if self.release_bee(pos, state, &bee, flower, status).is_some()
                    && let Some(composter_world::BlockEntity::Beehive(h)) = self.chunks.entity_mut(pos)
                {
                    h.bees.remove(index);
                }
            }
            if self.rng.next_f64() < 0.005
                && matches!(self.chunks.entity(pos), Some(composter_world::BlockEntity::Beehive(h)) if !h.bees.is_empty())
            {
                self.block_sound(pos, "block.beehive.work", 1.0, 1.0, None);
            }
        }
    }

    /// `Bee` AI for one tick. True when the bee used up the tick.
    pub(super) fn tick_bee(
        &mut self,
        id: i32,
        births: &mut Vec<(u32, Position, i32, i32)>,
    ) {
        self.tick_burning(id);
        let Some(m) = self.mobs.get_mut(&id) else {
            return;
        };
        if m.health <= 0.0 {
            return;
        }
        if !m.beh.fauna.bee.initialised {
            self.init_bee(id);
        }
        let ticks = self.ticks;
        let position;
        {
            let m = self.mobs.get_mut(&id).unwrap();
            if !m.flag("AgeLocked") {
                m.baby_ticks = m.baby_ticks.saturating_sub(1);
            }
            let b = &mut m.beh.fauna.bee;
            b.locate_hive_cooldown = b.locate_hive_cooldown.saturating_sub(1);
            b.locate_flower_cooldown = b.locate_flower_cooldown.saturating_sub(1);
            let stay = m.common.extra.get_i32("CannotEnterHiveTicks").unwrap_or(0);
            if stay > 0 {
                m.common.extra.insert("CannotEnterHiveTicks", stay - 1);
            }
            position = m.position;
        }
        // `customServerAiStep`: drowning, the sting countdown, the nectar timer.
        let in_water = self.state_at(floor_pos(position, 0.1)).is_some_and(is_water);
        {
            let b = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.bee;
            b.under_water = if in_water { b.under_water + 1 } else { 0 };
        }
        if self.mobs[&id].beh.fauna.bee.under_water > 20 {
            self.hurt_mob(id, position, 1.0);
        }
        if self.mobs[&id].bee_has_stung() {
            let since = {
                let b = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.bee;
                b.since_sting += 1;
                b.since_sting
            };
            if since % 5 == 0 {
                let bound = 1200u32.saturating_sub(since).clamp(1, STING_DEATH_TICKS);
                if self.mob_rng(id, |r| r.below(bound)) == 0 {
                    let health = self.mobs[&id].health;
                    self.hurt_mob(id, position, health.max(1.0));
                }
            }
        }
        if !self.mobs.contains_key(&id) {
            return;
        }
        if !self.mobs[&id].bee_has_nectar() {
            self.mobs.get_mut(&id).unwrap().beh.fauna.bee.no_nectar += 1;
        }
        // `aiStep`: the roll and the hive check.
        let angry_target = self.bee_target(id);
        let rolling = angry_target
            .is_some_and(|(_, at)| distance_sq(position, [at.x, at.y, at.z]) < 4.0)
            && !self.mobs[&id].bee_has_stung();
        self.mobs.get_mut(&id).unwrap().beh.fauna.bee.rolling = rolling;
        if (ticks + id as u64).is_multiple_of(20) && self.bee_valid_hive(id).is_none() {
            self.mobs.get_mut(&id).unwrap().set_pos("hive_pos", None);
        }
        self.update_anger(id, true);
        // Goal 0: the attack.
        if let Some((player, at)) = angry_target
            && !self.mobs[&id].bee_has_stung()
        {
            self.bee_attack(id, player, at);
            return;
        }
        // Goal 1: enter the hive.
        if let Some(hive) = self.mobs[&id].bee_hive()
            && self.bee_wants_hive(id)
            && distance_sq(self.mobs[&id].position, center(hive)) < 4.0
            && let Some(h) = self.bee_valid_hive(id)
        {
            let full = self.bee_hive_entity(h).is_some_and(|e| e.bees.len() >= 3);
            if !full && self.bee_enter_hive(id, h) {
                return;
            }
            if full {
                self.mobs.get_mut(&id).unwrap().set_pos("hive_pos", None);
            }
        }
        // Goal 2: breeding.
        if self.tick_bee_love(id, births) {
            return;
        }
        // Goal 3: a flower in a player's hand.
        if let Some(at) = self.bee_tempt(id) {
            self.bee_fly(id, at, FLY_SPEED * 1.25);
            return;
        }
        // Goal 4: pollinate.
        if self.bee_pollinate(id) {
            self.bee_grow_crop(id);
            return;
        }
        // Goal 5: locate and fly to the hive.
        if self.bee_find_hive(id) {
            return;
        }
        if self.bee_go_home(id) {
            return;
        }
        // Goal 6: back to the flower it knows.
        if self.bee_go_to_flower(id) {
            return;
        }
        // Goal 7: help the crops.
        self.bee_grow_crop(id);
        // Goal 8: wander.
        self.bee_wander(id);
    }

    fn tick_bee_love(&mut self, id: i32, births: &mut Vec<(u32, Position, i32, i32)>) -> bool {
        self.tick_wild_love(id, births)
    }

    /// The player a bee is angry at, within 16 blocks, with their position.
    fn bee_target(&self, id: i32) -> Option<(usize, Position)> {
        if !self.is_angry(id) {
            return None;
        }
        let uuid = self.mobs[&id].beh.angry_at;
        self.nearest_player(self.mobs[&id].position, 16.0, |g, p| {
            uuid.is_none_or(|u| g.players[p.index].profile.uuid == u)
        })
        .map(|(p, _)| (p.index, p.position))
    }

    fn bee_attack(&mut self, id: i32, player: usize, at: Position) {
        let target = Position { y: at.y + 0.8, ..at };
        let (position, next, damage) = {
            let m = &self.mobs[&id];
            (m.position, m.next_attack_at, m.attributes.damage)
        };
        self.bee_fly(id, target, FLY_SPEED * 1.4);
        let reach = 0.7 + 0.4;
        if self.ticks < next
            || (target.x - position.x).hypot(target.z - position.z) > reach + 0.3
            || (target.y - position.y).abs() > 1.6
        {
            return;
        }
        let uuid = {
            let m = self.mobs.get_mut(&id).unwrap();
            m.next_attack_at = self.ticks + 20;
            m.uuid
        };
        if !self.damage_player_from(
            player,
            DamageCause::Attack { attacker: uuid },
            damage.max(2.0),
            Some(position),
            false,
        ) {
            return;
        }
        let seconds = match self.difficulty_id() {
            2 => 10,
            3 => 18,
            _ => 0,
        };
        if seconds > 0 {
            self.add_player_effect(player, super::super::effects::ids::POISON, seconds * 20, 0);
        }
        let m = self.mobs.get_mut(&id).unwrap();
        m.bee_set_flag("HasStung", true);
        // `stopBeingAngry`.
        m.ai.provoked_until = 0;
        m.beh.angry_at = None;
        m.beh.alerted = false;
        self.world_sound("entity.bee.sting", position, 1.0, 1.0);
    }

    /// `Bee.wantsToEnterHive`.
    fn bee_wants_hive(&self, id: i32) -> bool {
        let m = &self.mobs[&id];
        if m.common.extra.get_i32("CannotEnterHiveTicks").unwrap_or(0) > 0
            || m.beh.fauna.bee.pollinating
            || m.bee_has_stung()
            || self.is_angry(id)
        {
            return false;
        }
        let wants = m.bee_has_nectar()
            || m.beh.fauna.bee.no_nectar > NO_NECTAR_HOME_TICKS
            || bees_stay_in_hive(self.world.time_of_day);
        wants
            && !m
                .bee_hive()
                .is_some_and(|h| self.hive_near_fire(BlockPos::new(h[0], h[1], h[2])))
    }

    /// Flies towards `goal` along the bee's navigation path (straight at it without one).
    pub(in crate::game) fn bee_fly(&mut self, id: i32, goal: Position, speed: f64) {
        let at = match self.nav_steer(id, goal, 1.0, 1, false) {
            Some(steer) => steer.waypoint,
            None => goal,
        };
        let ticks = self.ticks;
        let m = self.mobs.get_mut(&id).unwrap();
        let (dx, dy, dz) = (at.x - m.position.x, at.y - m.position.y, at.z - m.position.z);
        let length = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0e-6);
        m.heading = Some(dz.atan2(dx));
        m.ai.dir_y = dy / length;
        m.wander_until = ticks + 4;
        self.drift(id, speed, false);
    }

    /// `TemptGoal`: a player within 10 blocks holding bee food.
    fn bee_tempt(&mut self, id: i32) -> Option<Position> {
        let position = self.mobs[&id].position;
        if self.mobs[&id].baby_ticks == 0 && self.mobs[&id].love_ticks > 0 {
            return None;
        }
        self.players
            .iter()
            .filter(|p| p.loaded && !p.closing && distance_sq(position, [p.position.x, p.position.y, p.position.z]) < 100.0)
            .find(|p| {
                [usize::from(p.held), usize::from(crate::session::OFFHAND_SLOT)]
                    .iter()
                    .any(|&slot| {
                        p.inventory[slot]
                            .as_ref()
                            .is_some_and(|s| tags::item_has_tag(s.item, "bee_food"))
                    })
            })
            .filter(|p| distance_sq(position, [p.position.x, p.position.y, p.position.z]) > 6.25)
            .map(|p| Position { y: p.position.y + 1.0, ..p.position })
    }

    /// `findNearbyFlower`: the nearest `#bee_attractive` block within 5 blocks (Manhattan).
    fn bee_find_flower(&self, at: BlockPos) -> Option<[i32; 3]> {
        let mut best: Option<(i32, [i32; 3])> = None;
        for dx in -5i32..=5 {
            for dy in -5i32..=5 {
                for dz in -5i32..=5 {
                    let d = dx.abs() + dy.abs() + dz.abs();
                    if d > 5 || best.is_some_and(|(b, _)| b <= d) {
                        continue;
                    }
                    let p = BlockPos::new(at.x + dx, at.y + dy, at.z + dz);
                    if self.block_at(p).is_some_and(attracts_bees) {
                        best = Some((d, [p.x, p.y, p.z]));
                    }
                }
            }
        }
        best.map(|(_, p)| p)
    }

    /// `BeePollinateGoal`. True while the goal runs.
    fn bee_pollinate(&mut self, id: i32) -> bool {
        let raining = self.world.weather.is_raining() && self.dim.has_weather();
        let position = self.mobs[&id].position;
        if !self.mobs[&id].beh.fauna.bee.pollinating {
            let m = &self.mobs[&id];
            if m.beh.fauna.bee.locate_flower_cooldown > 0 || m.bee_has_nectar() || raining {
                return false;
            }
            let Some(flower) = self.bee_find_flower(floor_pos(position, 0.0)) else {
                let wait = 20 + self.mob_rng(id, |r| r.below(41));
                self.mobs.get_mut(&id).unwrap().beh.fauna.bee.locate_flower_cooldown = wait;
                return false;
            };
            let m = self.mobs.get_mut(&id).unwrap();
            m.set_pos("flower_pos", Some(flower));
            let b = &mut m.beh.fauna.bee;
            b.pollinating = true;
            b.pollinate_ticks = 0;
            b.good_ticks = 0;
            b.hover = None;
            b.no_nectar = 0;
        }
        let Some(flower) = self.mobs[&id].bee_flower() else {
            self.bee_stop_pollinating(id);
            return false;
        };
        // `canBeeContinueToUse`.
        let long_enough = self.mobs[&id].beh.fauna.bee.good_ticks > POLLINATE_MIN;
        if raining || (long_enough && self.mob_rng(id, |r| r.below(5)) == 0) {
            self.bee_stop_pollinating(id);
            return false;
        }
        // Not valid any more: the flower is gone.
        if !self
            .block_at(BlockPos::new(flower[0], flower[1], flower[2]))
            .is_some_and(attracts_bees)
        {
            self.mobs.get_mut(&id).unwrap().set_pos("flower_pos", None);
            self.bee_stop_pollinating(id);
            return false;
        }
        let ticks = {
            let b = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.bee;
            b.pollinate_ticks += 1;
            b.pollinate_ticks
        };
        if ticks > POLLINATE_MAX {
            let m = self.mobs.get_mut(&id).unwrap();
            m.set_pos("flower_pos", None);
            m.beh.fauna.bee.pollinating = false;
            m.beh.fauna.bee.locate_flower_cooldown = 200;
            return false;
        }
        let over = [
            f64::from(flower[0]) + 0.5,
            f64::from(flower[1]) + 0.6,
            f64::from(flower[2]) + 0.5,
        ];
        let distance = distance_sq(position, over).sqrt();
        if distance > 1.0 {
            self.mobs.get_mut(&id).unwrap().beh.fauna.bee.hover = Some(over);
            self.bee_fly(id, Position { x: over[0], y: over[1], z: over[2] }, 0.045);
            return true;
        }
        let hover = self.mobs[&id].beh.fauna.bee.hover.unwrap_or(over);
        let arrived = distance_sq(position, hover).sqrt() <= 0.1;
        let mut set_wanted = true;
        if arrived {
            if self.mob_rng(id, |r| r.below(25)) == 0 {
                let ox = (self.mob_rng(id, |r| r.next_f32()) * 2.0 - 1.0) * 0.333_333_34;
                let oz = (self.mob_rng(id, |r| r.next_f32()) * 2.0 - 1.0) * 0.333_333_34;
                self.mobs.get_mut(&id).unwrap().beh.fauna.bee.hover =
                    Some([over[0] + f64::from(ox), over[1], over[2] + f64::from(oz)]);
            } else {
                set_wanted = false;
            }
        }
        if set_wanted && let Some(h) = self.mobs[&id].beh.fauna.bee.hover {
            self.bee_fly(id, Position { x: h[0], y: h[1], z: h[2] }, 0.045);
        }
        let b = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.bee;
        b.good_ticks += 1;
        if self.mob_rng(id, |r| r.next_f32()) < 0.05 && b_sound_due(&self.mobs[&id]) {
            self.world_sound("entity.bee.pollinate", position, 1.0, 1.0);
        }
        true
    }

    fn bee_stop_pollinating(&mut self, id: i32) {
        let m = self.mobs.get_mut(&id).unwrap();
        if m.beh.fauna.bee.good_ticks > POLLINATE_MIN {
            m.bee_set_flag("HasNectar", true);
        }
        let b = &mut m.beh.fauna.bee;
        b.pollinating = false;
        b.locate_flower_cooldown = 200;
        self.stop_navigation(id);
    }

    /// `BeeLocateHiveGoal`. True when it ran (the bee waits a tick).
    fn bee_find_hive(&mut self, id: i32) -> bool {
        let m = &self.mobs[&id];
        if m.beh.fauna.bee.locate_hive_cooldown > 0 || m.bee_hive().is_some() || !self.bee_wants_hive(id) {
            return false;
        }
        let at = floor_pos(m.position, 0.0);
        self.mobs.get_mut(&id).unwrap().beh.fauna.bee.locate_hive_cooldown = 200;
        let mut best: Option<(f64, [i32; 3])> = None;
        for dx in -20i32..=20 {
            for dz in -20i32..=20 {
                for dy in -20i32..=20 {
                    let p = BlockPos::new(at.x + dx, at.y + dy, at.z + dz);
                    if !self.block_at(p).is_some_and(is_hive) {
                        continue;
                    }
                    let d = f64::from(dx * dx + dy * dy + dz * dz);
                    if d > 400.0 || best.is_some_and(|(b, _)| b <= d) {
                        continue;
                    }
                    let room = self
                        .bee_hive_entity([p.x, p.y, p.z])
                        .is_none_or(|h| h.bees.len() < 3)
                        && !self.hive_near_fire(p);
                    if room {
                        best = Some((d, [p.x, p.y, p.z]));
                    }
                }
            }
        }
        if let Some((_, hive)) = best {
            self.mobs.get_mut(&id).unwrap().set_pos("hive_pos", Some(hive));
        }
        true
    }

    /// `BeeGoToHiveGoal`. True while the bee is flying home.
    fn bee_go_home(&mut self, id: i32) -> bool {
        let Some(hive) = self.bee_valid_hive(id) else {
            return false;
        };
        let m = &self.mobs[&id];
        if !self.bee_wants_hive(id) || distance_sq(m.position, center(hive)) < 4.0 {
            self.mobs.get_mut(&id).unwrap().beh.fauna.bee.travel_ticks = 0;
            return false;
        }
        let travelled = {
            let b = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.bee;
            b.travel_ticks += 1;
            b.travel_ticks
        };
        if travelled > MAX_TRAVEL_TICKS {
            let m = self.mobs.get_mut(&id).unwrap();
            m.set_pos("hive_pos", None);
            m.beh.fauna.bee.travel_ticks = 0;
            m.beh.fauna.bee.locate_hive_cooldown = 200;
            return false;
        }
        let c = center(hive);
        self.bee_fly(id, Position { x: c[0], y: c[1], z: c[2] }, FLY_SPEED);
        true
    }

    /// `BeeGoToKnownFlowerGoal`.
    fn bee_go_to_flower(&mut self, id: i32) -> bool {
        let m = &self.mobs[&id];
        let Some(flower) = m.bee_flower() else {
            return false;
        };
        if m.bee_has_nectar()
            || m.beh.fauna.bee.pollinating
            || m.beh.fauna.bee.no_nectar <= KNOWN_FLOWER_TICKS
            || distance_sq(m.position, center(flower)) > 48.0 * 48.0
            || distance_sq(m.position, center(flower)) < 4.0
        {
            self.mobs.get_mut(&id).unwrap().beh.fauna.bee.travel_ticks = 0;
            return false;
        }
        if !self
            .block_at(BlockPos::new(flower[0], flower[1], flower[2]))
            .is_some_and(attracts_bees)
        {
            self.mobs.get_mut(&id).unwrap().set_pos("flower_pos", None);
            return false;
        }
        let travelled = {
            let b = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.bee;
            b.travel_ticks += 1;
            b.travel_ticks
        };
        if travelled > MAX_TRAVEL_TICKS {
            let m = self.mobs.get_mut(&id).unwrap();
            m.set_pos("flower_pos", None);
            m.beh.fauna.bee.travel_ticks = 0;
            return false;
        }
        let c = center(flower);
        self.bee_fly(id, Position { x: c[0], y: c[1], z: c[2] }, FLY_SPEED);
        true
    }

    /// `BeeGrowCropGoal`: a crop one or two blocks below grows a stage.
    fn bee_grow_crop(&mut self, id: i32) {
        let m = &self.mobs[&id];
        let grown = m.common.extra.get_i32("CropsGrownSincePollination").unwrap_or(0);
        let (nectar, position) = (m.bee_has_nectar(), m.position);
        if grown >= MAX_CROPS || !nectar || self.bee_valid_hive(id).is_none() {
            return;
        }
        if self.mob_rng(id, |r| r.next_f32()) < 0.3 || self.mob_rng(id, |r| r.below(30)) != 0 {
            return;
        }
        let at = floor_pos(position, 0.0);
        let mut grew = 0;
        for i in 1..=2 {
            let pos = BlockPos::new(at.x, at.y - i, at.z);
            let Some(state) = self.block_at(pos) else {
                continue;
            };
            if !tags::block_has_tag(state, "bee_growables") {
                continue;
            }
            let Some(age) = property(state, "age").and_then(|a| a.parse::<i32>().ok()) else {
                continue;
            };
            // `with_property` refuses an age past the block's maximum.
            let Some(next) = with_property(state, "age", &(age + 1).to_string()) else {
                continue;
            };
            self.apply_block_changes(&[(pos, next)], super::super::blocks::ContainerFate::Drop);
            grew += 1;
        }
        if grew > 0 {
            let m = self.mobs.get_mut(&id).unwrap();
            m.common.extra.insert("CropsGrownSincePollination", grown + grew);
        }
    }

    /// `BeeWanderGoal`: a drifting flight that bends back towards the hive when it is far.
    fn bee_wander(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        if let Some(hive) = self.bee_valid_hive(id) {
            let reduction = 24.0;
            let limit = 48.0 - reduction;
            if distance_sq(position, center(hive)) > limit * limit {
                let c = center(hive);
                self.bee_fly(id, Position { x: c[0], y: c[1], z: c[2] }, FLY_SPEED * 0.8);
                return;
            }
        }
        self.drift(id, FLY_SPEED * 0.5, false);
    }

    /// A player's use of shears or a glass bottle on a full hive, and the loot. True when the
    /// click was used up.
    pub(in crate::game) fn use_beehive(
        &mut self,
        i: usize,
        hand: crate::session::Hand,
        pos: BlockPos,
        state: composter_world::BlockState,
        item: Option<u32>,
    ) -> bool {
        let level = property(state, "honey_level").and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        let Some(item) = item else {
            return false;
        };
        if level < 5 {
            return false;
        }
        let name = composter_data::items::name(item).unwrap_or("");
        let at = self.players[i].position;
        let emptied = if name == "minecraft:shears" {
            self.drop_loot_table("harvest/beehive", Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y) + 0.5, z: f64::from(pos.z) + 0.5 });
            self.world_sound("block.beehive.shear", at, 1.0, 1.0);
            self.wear_hand_by(i, hand, 1);
            true
        } else if name == "minecraft:glass_bottle" {
            self.world_sound("item.bottle.fill", at, 1.0, 1.0);
            if let Some(honey) = composter_data::items::id("minecraft:honey_bottle") {
                self.filled_result(i, hand, composter_world::ItemStack::new(honey, 1), false);
            }
            true
        } else {
            false
        };
        if !emptied {
            return false;
        }
        self.award_item_stat(i, super::super::stats::StatType::Used, item, 1);
        if !self.hive_sedated(pos) {
            let has_bees = matches!(self.chunks.entity(pos), Some(composter_world::BlockEntity::Beehive(h)) if !h.bees.is_empty());
            if has_bees {
                self.anger_bees_near(pos);
            }
            self.reset_honey(pos, state);
            self.empty_hive(pos, Some(i), Release::Emergency);
        } else {
            self.reset_honey(pos, state);
        }
        true
    }

    /// The part of `BeehiveBlock.useItemOn` after a harvest that needs no player.
    pub(in crate::game) fn hive_emptied(&mut self, pos: BlockPos, state: composter_world::BlockState) {
        if !self.hive_sedated(pos) {
            let has_bees = matches!(self.chunks.entity(pos), Some(composter_world::BlockEntity::Beehive(h)) if !h.bees.is_empty());
            if has_bees {
                self.anger_bees_near(pos);
            }
            self.reset_honey(pos, state);
            self.empty_hive(pos, None, Release::Emergency);
        } else {
            self.reset_honey(pos, state);
        }
    }

    fn reset_honey(&mut self, pos: BlockPos, state: composter_world::BlockState) {
        if let Some(next) = with_property(state, "honey_level", "0") {
            self.apply_block_changes(&[(pos, next)], super::super::blocks::ContainerFate::Drop);
        }
    }

    /// `BeehiveBlock.playerDestroy`: breaking a hive without Silk Touch releases the bees and
    /// angers the ones nearby.
    pub(in crate::game) fn hive_broken(&mut self, pos: BlockPos, player: Option<usize>, silk: bool) {
        if silk {
            return;
        }
        self.empty_hive(pos, player, Release::Emergency);
        self.anger_bees_near(pos);
    }
}

fn b_sound_due(m: &Mob) -> bool {
    m.beh.fauna.bee.good_ticks.is_multiple_of(60)
}

/// The saved compound of a bee entity (used by tests and the dispenser).
#[allow(dead_code)]
pub(in crate::game) fn bee_compound() -> Compound {
    Compound::new().with("id", NAME)
}

/// The `bees` data component of a hive item (`Bees.CODEC`): per bee `entity_data` (the saved
/// bee with its `id`), `ticks_in_hive` and `min_ticks_in_hive`.
pub(in crate::game) fn bees_component(bees: &[composter_world::HiveBee]) -> Tag {
    Tag::List(
        bees.iter()
            .map(|bee| {
                let mut data = match &bee.entity.0 {
                    Tag::Compound(c) => c.clone(),
                    _ => Compound::new(),
                };
                if data.get_str("id").is_none() {
                    data.insert("id", NAME);
                }
                Tag::Compound(
                    Compound::new()
                        .with("entity_data", Tag::Compound(data))
                        .with("ticks_in_hive", Tag::Int(bee.ticks_in_hive))
                        .with("min_ticks_in_hive", Tag::Int(bee.min_ticks_in_hive)),
                )
            })
            .collect(),
    )
}

/// The bees of a `bees` component (at most 3, `MAX_OCCUPANTS`).
pub(in crate::game) fn bees_from_component(tag: &Tag) -> Vec<composter_world::HiveBee> {
    let Tag::List(list) = tag else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|entry| {
            let Tag::Compound(c) = entry else {
                return None;
            };
            let Some(Tag::Compound(data)) = c.get("entity_data") else {
                return None;
            };
            Some(composter_world::HiveBee {
                entity: composter_world::Component(Tag::Compound(data.clone())),
                ticks_in_hive: c.get_i32("ticks_in_hive").unwrap_or(0),
                min_ticks_in_hive: c.get_i32("min_ticks_in_hive").unwrap_or(0),
            })
        })
        .take(3)
        .collect()
}

impl Game {
    /// `BeehiveBlockEntity.applyImplicitComponents`: a hive placed from an item with the `bees`
    /// component holds those bees (and ticks them again).
    pub(in crate::game) fn hive_placed(&mut self, pos: BlockPos, stack: &crate::session::ItemStack) {
        let Some(state) = self.block_at(pos) else {
            return;
        };
        if !tags::block_has_tag(state, "beehives") {
            return;
        }
        let Some(tag) = crate::components::get(stack, "minecraft:bees") else {
            return;
        };
        let bees = bees_from_component(&tag);
        if bees.is_empty() || !self.chunks.ensure_data_entity(pos) {
            return;
        }
        if let Some(composter_world::BlockEntity::Beehive(h)) = self.chunks.entity_mut(pos) {
            h.bees = bees;
        }
        self.chunks.tickers.insert(pos);
        self.send_block_entity(pos);
    }
}

/// The copy_state / copy_components modifiers in the two 26.3 hive loot tables.
/// Keep the property as a string (BlockItemStateProperties.CODEC), not a state
/// id: the facing is selected when the hive is placed again.
pub(in crate::game) fn copy_hive_contents(
    stack: &mut crate::session::ItemStack,
    state: composter_world::BlockState,
    bees: &[composter_world::HiveBee],
) {
    if let Some(level) = property(state, "honey_level") {
        let properties = Compound::new().with("honey_level", level);
        crate::components::set(stack, "minecraft:block_state", Some(Tag::Compound(properties)));
    }
    if !bees.is_empty() {
        crate::components::set(stack, "minecraft:bees", Some(bees_component(bees)));
    }
}

pub(in crate::game) fn placed_hive_state(
    stack: &crate::session::ItemStack,
    state: composter_world::BlockState,
) -> composter_world::BlockState {
    if !is_hive(state) {
        return state;
    }
    crate::item_wire::hive_honey(stack)
        .and_then(|level| with_property(state, "honey_level", &level.to_string()))
        .unwrap_or(state)
}

impl Game {
    /// BeehiveBlock.playerWillDestroy drops a nonempty hive even when normal
    /// creative loot is suppressed. Capture the occupants before removing the
    /// actor but do not spawn anything until the block change succeeds.
    pub(in crate::game) fn creative_hive_stack(
        &self,
        pos: BlockPos,
        state: composter_world::BlockState,
    ) -> Option<crate::session::ItemStack> {
        if !is_hive(state) || !self.rule(composter_world::gamerules::Rule::BlockDrops) {
            return None;
        }
        let bees = match self.chunks.entity(pos) {
            Some(composter_world::BlockEntity::Beehive(hive)) => hive.bees.as_slice(),
            None => &[],
            _ => return None,
        };
        if bees.is_empty() && property(state, "honey_level")? == "0" {
            return None;
        }
        let mut item = crate::session::ItemStack::new(composter_data::items::id(blocks::name(state)?)?, 1);
        copy_hive_contents(&mut item, state, bees);
        Some(item)
    }

    /// The Java special case creates an ItemEntity at the integer block
    /// coordinates (not Block.popResource's randomized point). Keep normal
    /// delayed pickup and the block-drop and item-spawn event paths.
    pub(in crate::game) fn drop_creative_hive(&mut self, pos: BlockPos, stack: crate::session::ItemStack) {
        let at = Position { x: pos.x.into(), y: pos.y.into(), z: pos.z.into() };
        let velocity = crate::session::Velocity {
            x: self.rng.range(-0.1, 0.1),
            y: 0.2,
            z: self.rng.range(-0.1, 0.1),
        };
        if let Some(held) = &mut self.drop_capture {
            held.push((at, velocity, stack));
        } else {
            self.finish_popped_item(at, stack, velocity);
        }
    }
}

//! Zombie villager (curing), silverfish (waking its infested kin), endermite (a 2400 tick
//! life), guardians (the 80 tick beam; the elder's mining fatigue curse every 1200 ticks) and
//! the phantom (circle, swoop, and the insomnia based spawner).
//!
//! - **Zombie villager**: a zombie. A golden apple used on one that has weakness starts the cure
//!   (3600 to 6000 ticks; it removes the weakness and gives strength) and it becomes a
//!   villager when the timer ends. The villager species has no behaviour here yet, so that
//!   mob stands still; the conversion state is saved either way (`ConversionTime`).
//! - **Guardian**: swims to a target within 16 blocks. Sight on it for 80 ticks (60 for the
//!   elder) fires the beam: magic damage `1 (+2 on hard) (+2 elder)` and then the normal
//!   attack damage.
//! - **Phantom**: circles 20 blocks above the nearest player and every few seconds dives at
//!   them. [`MobWorld`] spawns up to `1 + difficulty` phantoms above a player who has
//!   not slept for over 72000 ticks (insomnia) at night.

use std::collections::HashMap;

use composter_data::{blocks, entities};
use composter_world::{BlockPos, BlockState, EffectInstance};
use uuid::Uuid;

use super::species::{dist2, floor_pos, is_water};
use crate::extension::DamageCause;
use crate::game::blocks::ContainerFate;
use crate::game::effects::{Target, ids};
use crate::game::{Game, MAX_HORIZONTAL};
use crate::session::{GameMode, Hand, Position};

const GUARDIAN_RANGE: f64 = 16.0;
const CURSE_INTERVAL: u32 = 1200;
const CURSE_RANGE: f64 = 50.0;
const INSOMNIA_TICKS: u32 = 72_000;
const ENDERMITE_LIFE: u32 = 2400;

/// World level state of these mobs: the phantom spawner's countdown, `Stats.TIME_SINCE_REST`
/// of every online player.
#[derive(Default)]
pub(in crate::game) struct MobWorld {
    /// Ticks until the next phantom spawn attempt.
    pub next_tick: i32,
    /// Ticks since each player last slept. A bed resets it with
    /// [`Game::reset_time_since_rest`]; the statistic is not saved.
    pub time_since_rest: HashMap<Uuid, u32>,
    /// `ServerPlayer.wardenSpawnTracker` of every online player.
    pub warden_trackers: HashMap<Uuid, composter_world::persist::WardenSpawnTrackerData>,
    /// The wandering trader spawner's countdown and chance.
    pub trader: super::trader::TraderSpawner,
    /// The raids of the overworld (`data/minecraft/raids.dat`).
    pub raids: super::raids::Raids,
    /// Ticks until the next pillager patrol attempt (`PatrolSpawner.nextTick`).
    pub patrol_next_tick: i32,
    /// `Player.lastHurtMob`: the mob each player hit last, and when.
    pub owner_target: HashMap<Uuid, (i32, u64)>,
    /// `LivingEntity.lastHurtByMob`: the mob that last hurt each player, and when.
    pub owner_attacker: HashMap<Uuid, (Uuid, u64)>,
    /// The mob that is causing the damage `hurt_mob` is applying (see `revenge.rs`).
    pub hurt_by: Option<(i32, Uuid)>,
}

impl Game {
    /// A player slept: the insomnia counter starts again.
    #[allow(dead_code)]
    pub(in crate::game) fn reset_time_since_rest(&mut self, player: Uuid) {
        self.mob_world.time_since_rest.insert(player, 0);
    }

    // ---- zombie villager ----

    pub(super) fn tick_zombie_villager(&mut self, id: i32) {
        let m = self.mobs.get_mut(&id).unwrap();
        if m.beh.conversion > 0 {
            m.beh.conversion -= 1;
            if m.beh.conversion == 0 {
                // Without a villager species to turn into, the cure waits at the last tick.
                if entities::id("minecraft:villager").is_some() {
                    self.villager_from_zombie_villager(id);
                    return;
                }
                self.mobs.get_mut(&id).unwrap().beh.conversion = 1;
            }
        }
        let position = self.mobs[&id].position;
        let target = self.nearest_player_for(id, position, 16.0, |_, _| true);
        let villager = target.is_none().then(|| self.villager_prey(id, 35.0)).flatten();
        if self.zombie_egg_goal(id, target.is_some() || villager.is_some()) {
            return;
        }
        if let Some((_, at)) = villager
        {
            // `NearestAttackableTargetGoal<AbstractVillager>`: walk up to the villager, whose
            // own tick takes the blow (`zombie_attacks`).
            let heading = (at.z - position.z).atan2(at.x - position.x);
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.55;
            self.walk(
                id,
                super::species::Walk {
                    heading: Some(heading),
                    speed,
                    swim_to: None,
                    climber: false,
                    hop: false,
                },
            );
            return;
        }
        self.chase_and_bite(id, target.map(|t| t.0), 2.0, 20, 1.0);
    }

    /// A golden apple on a weakened zombie villager (`ZombieVillager.mobInteract`).
    pub(in crate::game) fn cure_zombie_villager(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
    ) -> bool {
        let Some(m) = self
            .mobs
            .get(&target)
            .filter(|m| m.alive() && m.name == "minecraft:zombie_villager")
        else {
            return false;
        };
        if m.beh.conversion > 0 || !m.has_effect(ids::WEAKNESS) {
            return false;
        }
        self.consume_hand_item(i, hand);
        let curer = self.players[i].profile.uuid;
        self.mobs
            .get_mut(&target)
            .unwrap()
            .common
            .extra
            .insert("mcs_curer", super::super::trading::uuid_to_ints(curer));
        let ticks = 3600 + self.rng.below(2401) as i32;
        self.mobs.get_mut(&target).unwrap().beh.conversion = ticks;
        self.remove_effect(Target::Mob(target), ids::WEAKNESS);
        let amp = (self.difficulty_id() - 1).max(0) as u8;
        self.add_effect(
            Target::Mob(target),
            EffectInstance::new(ids::STRENGTH, ticks, amp),
        );
        true
    }

    // ---- silverfish and endermite ----

    pub(super) fn tick_silverfish(&mut self, id: i32) {
        let was = self.mobs[&id].beh.alerted;
        self.update_anger(id, false);
        if !was && self.mobs[&id].beh.alerted && self.mobs[&id].ai.friends_timer == 0 {
            // `SilverfishWakeUpFriendsGoal.notifyHurt`.
            self.mobs.get_mut(&id).unwrap().ai.friends_timer = 20;
        }
        if self.mobs[&id].ai.friends_timer > 0 {
            self.silverfish_call_friends(id);
        }
        let position = self.mobs[&id].position;
        let target = self.nearest_player_for(id, position, 16.0, |_, _| true);
        // `SilverfishMergeWithStoneGoal` (a goal of the lowest priority; evaluated every third tick).
        if target.is_none()
            && (self.ticks + id as u64).is_multiple_of(3)
            && self.mobs[&id].ai.route.nav.is_done()
            && self.silverfish_merges(id)
        {
            return;
        }
        self.chase_and_bite(id, target.map(|t| t.0), 1.6, 20, 1.2);
    }

    /// The silverfish block a host block turns into (`InfestedBlock.infestedStateByHost`), keeping the
    /// properties (deepslate's axis).
    pub(in crate::game) fn infested_state(host: BlockState) -> Option<BlockState> {
        let name = blocks::name(host)?;
        let infested = match name {
            "minecraft:stone"
            | "minecraft:cobblestone"
            | "minecraft:stone_bricks"
            | "minecraft:mossy_stone_bricks"
            | "minecraft:cracked_stone_bricks"
            | "minecraft:chiseled_stone_bricks"
            | "minecraft:deepslate" => format!("minecraft:infested_{}", &name["minecraft:".len()..]),
            _ => return None,
        };
        let props: Vec<_> = blocks::properties(host).collect();
        blocks::state_from_properties(&infested, &props)
    }

    /// `InfestedBlock.hostStateByInfested`.
    pub(in crate::game) fn host_state(infested: BlockState) -> Option<BlockState> {
        let host = format!("minecraft:{}", blocks::name(infested)?.strip_prefix("minecraft:infested_")?);
        let props: Vec<_> = blocks::properties(infested).collect();
        blocks::state_from_properties(&host, &props)
    }

    /// `SilverfishMergeWithStoneGoal.canUse` and `start` when mob griefing is on: one try in ten picks a
    /// random side of the silverfish; a host block there is infested and the silverfish enters it.
    pub(super) fn silverfish_merges(&mut self, id: i32) -> bool {
        if !self.rule(composter_world::gamerules::Rule::MobGriefing) || self.rng.below(10) != 0 {
            return false;
        }
        let at = self.mobs[&id].position;
        let side = [[0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]][self.rng.below(6) as usize];
        let pos = BlockPos::new(
            at.x.floor() as i32 + side[0],
            (at.y + 0.5).floor() as i32 + side[1],
            at.z.floor() as i32 + side[2],
        );
        let Some(infested) = self.state_at(pos).and_then(Self::infested_state) else {
            return false;
        };
        // Spigot: `EntityEnterBlockEvent`, then `EntityChangeBlockEvent`.
        if !self.entity_enter_block_allowed(id, pos) || !self.entity_change_block_allowed(id, pos, infested) {
            return false;
        }
        self.apply_block_changes(&[(pos, infested)], ContainerFate::Discard);
        self.mobs.remove(&id);
        true
    }

    /// `SilverfishWakeUpFriendsGoal.tick`: after 20 ticks the infested blocks within 10 blocks sideways and 5
    /// vertically break (or turn back into their host when mob griefing is off), nearest layers first;
    /// after each one the scan ends with a chance of one half.
    fn silverfish_call_friends(&mut self, id: i32) {
        let t = self.mobs[&id].ai.friends_timer.saturating_sub(1);
        self.mobs.get_mut(&id).unwrap().ai.friends_timer = t;
        if t > 0 {
            return;
        }
        let position = self.mobs[&id].position;
        let origin = BlockPos::new(
            position.x.floor() as i32,
            position.y.floor() as i32,
            position.z.floor() as i32,
        );
        let griefing = self.rule(composter_world::gamerules::Rule::MobGriefing);
        let walk = |limit: i32| {
            let mut v: i32 = 0;
            let mut out = Vec::new();
            while v.abs() <= limit {
                out.push(v);
                v = i32::from(v <= 0) - v;
            }
            out
        };
        for dy in walk(5) {
            for dx in walk(10) {
                for dz in walk(10) {
                    let pos = BlockPos::new(origin.x + dx, origin.y + dy, origin.z + dz);
                    let Some(state) = self.state_at(pos) else { continue };
                    let Some(host) = Self::host_state(state) else { continue };
                    let new = if griefing { BlockState::AIR } else { host };
                    if !self.entity_change_block_allowed(id, pos, new) {
                        continue;
                    }
                    if griefing {
                        self.destroy_block_dropping(pos);
                    } else {
                        self.apply_block_changes(&[(pos, host)], ContainerFate::Discard);
                    }
                    if self.rng.below(2) == 1 {
                        return;
                    }
                }
            }
        }
    }

    pub(super) fn tick_endermite(&mut self, id: i32) {
        let m = self.mobs.get_mut(&id).unwrap();
        if !m.persistence_required && m.beh.age >= ENDERMITE_LIFE {
            self.mobs.remove(&id);
            return;
        }
        let position = self.mobs[&id].position;
        let target = self.nearest_player_for(id, position, 16.0, |_, _| true);
        self.chase_and_bite(id, target.map(|t| t.0), 1.6, 20, 1.1);
    }

    // ---- guardians ----

    pub(super) fn tick_guardian(&mut self, id: i32, b: super::behaviors::Behavior) {
        let elder = b == super::behaviors::Behavior::ElderGuardian;
        let (position, height) = {
            let m = &self.mobs[&id];
            (m.position, m.height)
        };
        if elder {
            self.elder_curse(id);
        }
        let in_water = self
            .state_at(floor_pos(position, height * 0.5))
            .is_some_and(is_water);
        let eye = [position.x, position.y + height * 0.5, position.z];
        let target = self.nearest_player_for(id, position, GUARDIAN_RANGE, |_, _| true);
        let Some((p, _)) = target else {
            self.mobs.get_mut(&id).unwrap().beh.warmup = 0;
            self.mobs.get_mut(&id).unwrap().beh.beam_target = None;
            self.drift(id, 0.08, true);
            return;
        };
        if in_water {
            self.fly_towards(id, [p.position.x, p.position.y + 1.0, p.position.z], 0.1);
        } else {
            // Stranded on land it only flops about.
            self.drift(id, 0.08, true);
        }
        self.face(id, p.position);
        let uuid = self.players[p.index].profile.uuid;
        let los = self.clear_line(eye, [p.position.x, p.eye_y, p.position.z]);
        let duration = if elder { 60 } else { 80 };
        let m = self.mobs.get_mut(&id).unwrap();
        if m.beh.beam_target != Some(uuid) {
            m.beh.beam_target = Some(uuid);
            m.beh.warmup = 0;
        }
        if !los {
            m.beh.warmup = 0;
            return;
        }
        m.beh.warmup += 1;
        if m.beh.warmup < duration {
            return;
        }
        m.beh.warmup = 0;
        let (attacker, damage, from) = (m.uuid, m.attributes.damage, m.position);
        let beam =
            1.0 + if self.difficulty_id() == 3 { 2.0 } else { 0.0 } + if elder { 2.0 } else { 0.0 };
        self.damage_player(p.index, DamageCause::Magic, beam);
        self.damage_player_from(
            p.index,
            DamageCause::Attack { attacker },
            damage,
            Some(from),
            false,
        );
    }

    /// `ElderGuardian.customServerAiStep`: every 1200 ticks, survival players within 50 blocks
    /// get Mining Fatigue III for 5 minutes unless they already have it.
    fn elder_curse(&mut self, id: i32) {
        let (age, position) = {
            let m = &self.mobs[&id];
            (m.beh.age, m.position)
        };
        if age == 0 || age % CURSE_INTERVAL != 0 {
            return;
        }
        let cursed: Vec<usize> = self
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.here
                    && p.loaded
                    && !p.dead
                    && !p.closing
                    && matches!(p.game_mode, GameMode::Survival | GameMode::Adventure)
                    && dist2(position, p.position) < CURSE_RANGE * CURSE_RANGE
                    && !p.effects.iter().any(|e| {
                        e.effect == ids::MINING_FATIGUE && e.amplifier >= 2 && e.duration >= 1200
                    })
            })
            .map(|(i, _)| i)
            .collect();
        for i in cursed {
            self.add_player_effect(i, ids::MINING_FATIGUE, 6000, 2);
        }
    }

    // ---- phantom ----

    pub(super) fn tick_phantom(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        let target = self.nearest_player_for(id, position, 64.0, |_, _| true);
        let Some((p, _)) = target else {
            let m = &self.mobs[&id];
            let reached = m.beh.dest.is_none_or(|d| {
                dist2(
                    position,
                    Position {
                        x: d[0],
                        y: d[1],
                        z: d[2],
                    },
                ) < 4.0
            });
            if reached {
                let goal = [
                    position.x + (self.rng.next_f64() * 2.0 - 1.0) * 16.0,
                    position.y + (self.rng.next_f64() * 2.0 - 1.0) * 4.0,
                    position.z + (self.rng.next_f64() * 2.0 - 1.0) * 16.0,
                ];
                self.mobs.get_mut(&id).unwrap().beh.dest = Some(goal);
            }
            let goal = self.mobs[&id].beh.dest.unwrap();
            self.fly_towards(id, goal, 0.06);
            return;
        };
        let swoop = self.mobs[&id].beh.swoop;
        if swoop == 0 {
            // Circle 20 blocks above the player.
            let angle = f64::from(self.mobs[&id].beh.age) * 0.04;
            let goal = [
                p.position.x + angle.cos() * 10.0,
                p.position.y + 20.0,
                p.position.z + angle.sin() * 10.0,
            ];
            self.fly_towards(id, goal, 0.1);
            let m = self.mobs.get_mut(&id).unwrap();
            if m.beh.attack_time <= 0 && m.position.y > p.position.y + 5.0 {
                m.beh.swoop = 1;
            }
            return;
        }
        // `PhantomSweepAttackGoal`: cats within 16 blocks hiss and scare it off the swoop.
        if self.phantom_scared_by_cats(id) {
            let wait = 100 + self.rng.below(100) as i32;
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.swoop = 0;
            m.beh.attack_time = wait;
            return;
        }
        // Dive at the player's head, bite on arrival, then climb away.
        let goal = [p.position.x, p.position.y + 1.0, p.position.z];
        self.fly_towards(id, goal, 0.25);
        let m = self.mobs.get_mut(&id).unwrap();
        let (attacker, damage, from) = (m.uuid, m.melee_damage(), m.position);
        let near = dist2(
            from,
            Position {
                x: goal[0],
                y: goal[1],
                z: goal[2],
            },
        ) < 2.0 * 2.0;
        let overshot = from.y < p.position.y - 1.0;
        if near || overshot {
            m.beh.swoop = 0;
            m.beh.attack_time = 100 + self.rng.below(100) as i32;
        }
        if near {
            self.damage_player_from(
                p.index,
                DamageCause::Attack { attacker },
                damage,
                Some(from),
                false,
            );
        }
    }

    /// `MobWorld.tick`, run every tick: counts the insomnia statistic and, every 60 to
    /// 119 seconds at night, spawns phantoms above players who have not slept for 72000 ticks.
    pub(in crate::game) fn tick_phantom_spawner(&mut self) {
        let online: Vec<(usize, Uuid)> = self
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| p.here && p.loaded && !p.closing && !p.dead)
            .map(|(i, p)| (i, p.profile.uuid))
            .collect();
        self.mob_world
            .time_since_rest
            .retain(|uuid, _| online.iter().any(|(_, u)| u == uuid));
        for (_, uuid) in &online {
            let rest = self.mob_world.time_since_rest.entry(*uuid).or_insert(0);
            *rest = rest.saturating_add(1);
        }
        if !self.rule(composter_world::gamerules::Rule::SpawnPhantoms)
            || !self.rule(composter_world::gamerules::Rule::SpawnMonsters)
            || self.world.difficulty == composter_world::Difficulty::Peaceful
        {
            return;
        }
        self.mob_world.next_tick -= 1;
        if self.mob_world.next_tick > 0 {
            return;
        }
        self.mob_world.next_tick += (60 + self.rng.below(60) as i32) * 20;
        if self.sky_darkness() < 5 {
            return;
        }
        let Some(kind) = entities::id("minecraft:phantom") else {
            return;
        };
        let sea = self.generator.sea_level();
        for (i, uuid) in online {
            let p = &self.players[i];
            if !matches!(p.game_mode, GameMode::Survival | GameMode::Adventure) {
                continue;
            }
            let feet = BlockPos::new(
                p.position.x.floor() as i32,
                p.position.y.floor() as i32,
                p.position.z.floor() as i32,
            );
            if feet.y < sea || !self.sees_sky(feet) {
                continue;
            }
            if self.difficulty_id() as f32 <= self.rng.next_f32() * 3.0 {
                continue;
            }
            let rest = self
                .mob_world
                .time_since_rest
                .get(&uuid)
                .copied()
                .unwrap_or(0)
                .clamp(1, i32::MAX as u32 - 1);
            if self.rng.below(rest) < INSOMNIA_TICKS {
                continue;
            }
            let base = BlockPos::new(
                feet.x - 10 + self.rng.below(21) as i32,
                feet.y + 20 + self.rng.below(15) as i32,
                feet.z - 10 + self.rng.below(21) as i32,
            );
            let free = self
                .state_at(base)
                .is_some_and(|s| !blocks::is_solid(s) && blocks::fluid(s).is_none());
            if !free || base.x.abs() as f64 > MAX_HORIZONTAL {
                continue;
            }
            let count = 1 + self.rng.below(self.difficulty_id() as u32 + 1);
            for _ in 0..count {
                let at = Position {
                    x: f64::from(base.x) + 0.5,
                    y: f64::from(base.y),
                    z: f64::from(base.z) + 0.5,
                };
                self.spawn_mob(kind, at);
            }
        }
    }
}

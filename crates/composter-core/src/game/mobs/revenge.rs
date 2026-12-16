//! `HurtByTargetGoal` for attackers that are not players, and the wolf's fight.
//!
//! A mob that another mob hurts remembers it (`LivingEntity.lastHurtByMob` with its timestamp; `HurtByTargetGoal`
//! sets the target from it). The memory is `beh.fauna.revenge`, kept `REVENGE_TICKS` (the 100 ticks of
//! `LastHurtByMob` in `LivingEntity.tickEffects`/`setLastHurtByMob`) after the last hit. A mob that a goal hurts
//! on purpose goes through [`Game::hurt_mob_by`], which tells `hurt_mob` who the attacker is.
//!
//! The classes that call `setAlertOthers` also hand the memory to the others of their class within the follow range
//! horizontally and 10 blocks vertically that have no target yet (`alertOthers`), like `alert.rs` does for players.
//!
//! The users of the memory are the iron golem (`HurtByTargetGoal` at target priority 2, ahead of the nearest hostile
//! mob) and the wolf. The wolf's goals (`Wolf.registerGoals`) in target order: `OwnerHurtByTargetGoal`,
//! `OwnerHurtTargetGoal` (in `pets.rs`' owner memory), `HurtByTargetGoal` (alerting the wolves that share its owner),
//! and `NearestAttackableTargetGoal<Player>` for a player it is angry at (`NeutralMob.isAngryAt`). A wolf that has a
//! foe walks to it at 1.0 and bites for 4 every 20 ticks. A sitting tame wolf fights nobody. It never attacks its
//! owner, a creeper, a ghast, a tamed wolf of the same owner, or a tamed horse or pet.
//!
//! After those, the hunting goals of `hunting.rs` (sheep, rabbits and foxes while wild, baby turtles on land while wild,
//! skeletons) and `LeapAtTargetGoal(0.4)`. A target on the attacker's scoreboard team is refused (`isAlliedTo`).


use super::species::{Walk, dist2};
use crate::extension::DamageCause;
use crate::game::Game;

/// `LivingEntity.LAST_HURT_BY_MOB_TIMEOUT`.
pub(in crate::game) const REVENGE_TICKS: u64 = 100;
/// `Attributes.FOLLOW_RANGE` of the wolf.
const WOLF_RANGE: f64 = 16.0;

/// What a wolf fights.
enum WolfFoe {
    Mob(i32),
    Player(super::species::Prey),
}

impl Game {
    /// `hurt_mob` with `attacker` as the mob that causes the damage (`DamageSource.getEntity`).
    pub(in crate::game) fn hurt_mob_by(
        &mut self,
        attacker: i32,
        target: i32,
        source: crate::session::Position,
        raw: f32,
    ) -> bool {
        let Some(uuid) = self.mobs.get(&attacker).map(|m| m.uuid) else {
            return self.hurt_mob(target, source, raw);
        };
        let before = self.mob_world.hurt_by.replace((attacker, uuid));
        let hurt = self.hurt_mob(target, source, raw);
        self.mob_world.hurt_by = before;
        hurt
    }

    /// `hurt_mob` for damage a projectile or explosion deals: when `owner` (the projectile's owner entity id) is a mob,
    /// it is the causing entity of the damage source (`DamageSource.getEntity`) and `HurtByTargetGoal` sees it.
    pub(in crate::game) fn hurt_mob_from(
        &mut self,
        owner: i32,
        target: i32,
        source: crate::session::Position,
        raw: f32,
    ) -> bool {
        if self.mobs.contains_key(&owner) {
            self.hurt_mob_by(owner, target, source, raw)
        } else {
            self.hurt_mob(target, source, raw)
        }
    }

    /// `LivingEntity.setLastHurtByMob` and `HurtByTargetGoal.alertOthers` after a mob hurt `target`.
    pub(in crate::game) fn mob_revenge(&mut self, target: i32) {
        let Some((attacker, uuid)) = self.mob_world.hurt_by else {
            return;
        };
        if attacker == target {
            return;
        }
        let now = self.ticks;
        let (name, position, owner) = {
            let m = &self.mobs[&target];
            (m.name, m.position, m.owner())
        };
        // A tamed pet never turns on its owner's side (`TamableAnimal.canAttack` for the owner only; the
        // attacker is a mob here, so it is the pets of one owner that spare each other).
        if owner.is_some() && self.mobs.get(&attacker).is_some_and(|a| a.owner() == owner) {
            return;
        }
        self.mobs.get_mut(&target).unwrap().beh.fauna.revenge = Some((uuid, now));
        if self.mobs_allied(target, attacker) {
            return;
        }
        let Some(kin) = super::alert::kin_of_mob(&self.mobs[&target]) else {
            return;
        };
        let within = f64::from(super::pathfinder::profiles::nav_profile(name).follow_range);
        let others: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(other, m)| {
                **other != target
                    && **other != attacker
                    && m.alive()
                    && kin.contains(&m.name)
                    && super::alert::answers_alert(name, m)
                    && m.uuid != uuid
                    // `other.getTarget() == null`.
                    && !m.beh.fauna.revenge.is_some_and(|(_, at)| now.saturating_sub(at) <= REVENGE_TICKS)
                    // `TamableAnimal`: the same owner.
                    && m.owner() == owner
                    && (name != "minecraft:polar_bear" || m.baby_ticks == 0)
                    && (m.position.x - position.x).abs() <= within + 1.0
                    && (m.position.z - position.z).abs() <= within + 1.0
                    && (m.position.y - position.y).abs() <= 10.0
            })
            .map(|(&other, _)| other)
            .collect();
        for other in others {
            self.mobs.get_mut(&other).unwrap().beh.fauna.revenge = Some((uuid, now));
        }
    }

    /// The living mob that last hurt mob `id`, while the memory is fresh.
    pub(in crate::game) fn revenge_mob(&self, id: i32) -> Option<i32> {
        let (uuid, at) = self.mobs.get(&id)?.beh.fauna.revenge?;
        if self.ticks.saturating_sub(at) > REVENGE_TICKS {
            return None;
        }
        let found = self.mobs.iter().find(|(_, m)| m.uuid == uuid && m.alive()).map(|(&i, _)| i)?;
        // `TargetingConditions.forCombat`: an ally is no target.
        (!self.mobs_allied(id, found)).then_some(found)
    }

    /// `Wolf.wantsToAttack` and `TamableAnimal.canAttack` for a mob.
    fn wolf_wants_to_attack(&self, id: i32, target: i32) -> bool {
        let (Some(wolf), Some(t)) = (self.mobs.get(&id), self.mobs.get(&target)) else {
            return false;
        };
        let owner = wolf.owner();
        t.alive()
            && target != id
            && t.uuid != wolf.uuid
            && !matches!(t.name, "minecraft:creeper" | "minecraft:ghast")
            && !(owner.is_some() && t.owner() == owner)
            && !(t.tamed() && matches!(t.name, "minecraft:wolf"))
    }

    /// The foe of a wolf this tick, in the order of its target goals.
    fn wolf_foe(&mut self, id: i32) -> Option<WolfFoe> {
        let wolf = &self.mobs[&id];
        let (pos, owner) = (wolf.position, wolf.owner());
        if wolf.tamed() && wolf.sitting() {
            return None;
        }
        let near = |t: i32| {
            self.mobs.get(&t).is_some_and(|m| dist2(m.position, pos) <= WOLF_RANGE * WOLF_RANGE)
        };
        if let Some(owner) = owner {
            let now = self.ticks;
            let w = &self.mob_world;
            let by_attacker = w.owner_attacker.get(&owner).and_then(|&(uuid, at)| {
                (now.saturating_sub(at) <= 600)
                    .then(|| self.mobs.iter().find(|(_, m)| m.uuid == uuid).map(|(i, _)| *i))
                    .flatten()
            });
            let by_target =
                w.owner_target.get(&owner).and_then(|&(mob, at)| (now.saturating_sub(at) <= 600).then_some(mob));
            if let Some(t) = [by_attacker, by_target]
                .into_iter()
                .flatten()
                .find(|&t| self.wolf_wants_to_attack(id, t) && near(t))
            {
                return Some(WolfFoe::Mob(t));
            }
        }
        // `HurtByTargetGoal`.
        if let Some(t) = self.revenge_mob(id)
            && self.wolf_wants_to_attack(id, t)
            && near(t)
        {
            return Some(WolfFoe::Mob(t));
        }
        // `NearestAttackableTargetGoal<Player>(.. this::isAngryAt)`.
        self.nearest_player(pos, WOLF_RANGE, |g, p| {
            let uuid = g.players[p.index].profile.uuid;
            owner != Some(uuid) && g.angry_at_player(id, uuid)
        })
        .map(|(p, _)| WolfFoe::Player(p))
        .or_else(|| self.hunt_quarry(id).map(WolfFoe::Mob))
    }

    /// `MeleeAttackGoal(1.0, true)` of a wolf against its foe. True when the wolf spent the tick fighting.
    pub(in crate::game) fn wolf_fight(&mut self, id: i32) -> bool {
        let Some(foe) = self.wolf_foe(id) else {
            return false;
        };
        let (wolf_pos, wolf_uuid) = (self.mobs[&id].position, self.mobs[&id].uuid);
        let at = match &foe {
            WolfFoe::Mob(t) => self.mobs[t].position,
            WolfFoe::Player(p) => p.position,
        };
        // `LeapAtTargetGoal(this, 0.4F)` (priority 4) runs ahead of the melee goal.
        if self.leap_or_glide(id, at, 0.4) {
            return true;
        }
        let d2 = dist2(wolf_pos, at);
        if d2 < 2.0 * 2.0 {
            if self.ticks >= self.mobs[&id].next_attack_at {
                self.mobs.get_mut(&id).expect("exists").next_attack_at = self.ticks + 20;
                let damage = self.mobs[&id].attributes.damage.max(super::pets::TAMED_WOLF_DAMAGE);
                match foe {
                    WolfFoe::Mob(t) => {
                        self.hurt_mob_by(id, t, wolf_pos, damage);
                    }
                    WolfFoe::Player(p) => {
                        self.damage_player(p.index, DamageCause::Attack { attacker: wolf_uuid }, damage);
                    }
                }
            }
            self.walk(
                id,
                Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false },
            );
        } else {
            let heading = self.steer_heading(id, at, 1.0, true).0;
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
            self.walk(
                id,
                Walk { heading: Some(heading), speed, swim_to: Some(at.y), climber: false, hop: false },
            );
        }
        true
    }

    /// The nearest hostile mob a golem attacks, or the mob that hurt it (`HurtByTargetGoal` first).
    pub(super) fn golem_revenge(&self, id: i32) -> Option<super::behaviors::MobFoe> {
        let t = self.revenge_mob(id)?;
        let m = self.mobs.get(&t)?;
        let within = f64::from(super::pathfinder::profiles::nav_profile(self.mobs[&id].name).follow_range);
        (dist2(m.position, self.mobs[&id].position) <= within * within)
            .then_some(super::behaviors::MobFoe { id: t, position: m.position, height: m.height })
    }
}


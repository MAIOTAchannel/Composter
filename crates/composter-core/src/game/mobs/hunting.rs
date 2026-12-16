//! Target goals that pick other mobs, `LeapAtTargetGoal`, the cat's and ocelot's attack, `isAlliedTo` and the
//! killer bunny.
//!
//! * `NearestAttackableTargetGoal` / `NonTameRandomTargetGoal` (interval 10: each tick the goal looks with a
//!   `1/10` chance, within the follow range, nothing needs to be seen). `Wolf.registerGoals`: priority 5 sheep,
//!   rabbits and foxes (`PREY_SELECTOR`, only while it is not tame), 6 a baby turtle on land (not while tame),
//!   7 any skeleton. `Cat`: a rabbit and a baby turtle on land, both only while it is not tame. `Ocelot`: a chicken
//!   and a baby turtle on land. The target is kept (`fauna.target`) until it dies, leaves the follow range or stops
//!   fitting.
//! * `LeapAtTargetGoal` (`yd` 0.4 for the wolf, 0.3 for the cat and ocelot): a mob on the ground whose target is
//!   2 to 4 blocks away jumps at it with a `1/5` chance a tick (`velocity = 0.4 * direction + 0.2 * velocity`
//!   horizontally); the goal runs until the mob lands, and the melee goal cannot run meanwhile.
//! * `OcelotAttackGoal` for the cat and the ocelot: speed 1.33 within 4 blocks, 0.6 within 15, else 0.8; a bite every
//!   20 ticks within `2 * width`.
//! * `Entity.isAlliedTo`: two entities on the same scoreboard team (members are a player's name or a mob's UUID).
//!   `TargetingConditions.forCombat` refuses an allied target, `HurtByTargetGoal.alertOthers` skips an ally of the
//!   attacker.
//! * The killer bunny (`Rabbit.Variant.EVIL`, saved as `RabbitType` 99): armor 8, attack damage + 5, a
//!   `MeleeAttackGoal(1.4)`, targets by `HurtByTargetGoal` (alerting others), the nearest player and the nearest wolf
//!   (both must be seen); it avoids nothing. The translatable custom name `entity.minecraft.killer_bunny` is stored as `CustomName` (saved and sent to clients as the custom name).
//!
//! Not modelled: `Mob.canAttackType`, the visibility modifier of invisible targets.

use crate::game::Game;
use crate::game::mobs::species::{Walk, dist2, floor_pos, is_water};
use crate::session::Position;
use uuid::Uuid;

/// What a hunting goal accepts.
#[derive(Clone, Copy, PartialEq)]
enum Quarry {
    /// `Wolf.PREY_SELECTOR`: sheep, rabbit, fox.
    Prey,
    Rabbit,
    Chicken,
    /// `Turtle.BABY_ON_LAND_SELECTOR`.
    BabyTurtle,
    /// Every `AbstractSkeleton`.
    Skeleton,
}

#[derive(Clone, Copy)]
struct Goal {
    quarry: Quarry,
    /// `NonTameRandomTargetGoal`: not while the mob is tame.
    non_tame: bool,
}

const fn goal(quarry: Quarry, non_tame: bool) -> Goal {
    Goal { quarry, non_tame }
}

const WOLF_GOALS: [Goal; 3] = [
    goal(Quarry::Prey, true),
    goal(Quarry::BabyTurtle, true),
    goal(Quarry::Skeleton, false),
];
const CAT_GOALS: [Goal; 2] = [goal(Quarry::Rabbit, true), goal(Quarry::BabyTurtle, true)];
const OCELOT_GOALS: [Goal; 2] = [goal(Quarry::Chicken, false), goal(Quarry::BabyTurtle, false)];

fn goals_of(name: &str) -> &'static [Goal] {
    match name {
        "minecraft:wolf" => &WOLF_GOALS,
        "minecraft:cat" => &CAT_GOALS,
        "minecraft:ocelot" => &OCELOT_GOALS,
        _ => &[],
    }
}

/// `RabbitType` of the killer bunny.
pub(in crate::game) const EVIL_RABBIT: i32 = 99;
/// `Rabbit.EVIL_ATTACK_POWER_INCREMENT` and `EVIL_ARMOR_VALUE`.
const EVIL_ATTACK: f32 = 5.0;
const EVIL_ARMOR: f32 = 8.0;

impl super::Mob {
    /// `Rabbit.getVariant() == EVIL`.
    pub(in crate::game) fn is_killer_bunny(&self) -> bool {
        self.name == "minecraft:rabbit" && self.common.extra.get_i32("RabbitType") == Some(EVIL_RABBIT)
    }
}

impl Game {
    // ---- isAlliedTo ----

    /// The scoreboard team that has `member`.
    fn team_index_of(&self, member: &str) -> Option<usize> {
        self.world.scoreboard.teams.iter().position(|t| t.members.contains(member))
    }

    /// `Entity.isAlliedTo` between two mobs.
    pub(in crate::game) fn mobs_allied(&self, a: i32, b: i32) -> bool {
        let (Some(x), Some(y)) = (self.mobs.get(&a), self.mobs.get(&b)) else {
            return false;
        };
        a == b
            || self
                .team_index_of(&x.uuid.to_string())
                .is_some_and(|t| self.team_index_of(&y.uuid.to_string()) == Some(t))
    }

    /// `Entity.isAlliedTo` between a mob and a player (by the player's UUID).
    pub(in crate::game) fn mob_allied_to_player(&self, mob: i32, player: Uuid) -> bool {
        let (Some(m), Some(p)) = (self.mobs.get(&mob), self.players.iter().find(|p| p.profile.uuid == player)) else {
            return false;
        };
        self.team_index_of(&m.uuid.to_string())
            .is_some_and(|t| self.team_index_of(&p.profile.name) == Some(t))
    }

    // ---- hunting ----

    fn fits_quarry(&self, quarry: Quarry, m: &super::Mob) -> bool {
        match quarry {
            Quarry::Prey => matches!(m.name, "minecraft:sheep" | "minecraft:rabbit" | "minecraft:fox"),
            Quarry::Rabbit => m.name == "minecraft:rabbit",
            Quarry::Chicken => m.name == "minecraft:chicken",
            Quarry::BabyTurtle => {
                m.name == "minecraft:turtle"
                    && m.baby_ticks > 0
                    && !self.state_at(floor_pos(m.position, 0.1)).is_some_and(is_water)
            }
            Quarry::Skeleton => super::random_pos::is_skeleton_kind(m.name),
        }
    }

    /// The mob the target goals of `id` that pick mobs hold this tick (`NearestAttackableTargetGoal`).
    pub(in crate::game) fn hunt_quarry(&mut self, id: i32) -> Option<i32> {
        let me = self.mobs.get(&id)?;
        let goals = goals_of(me.name);
        if goals.is_empty() {
            return None;
        }
        let (position, tame) = (me.position, me.tamed());
        // `Attributes.FOLLOW_RANGE` of these species is the default 16.
        let range = 16.0;
        let usable: Vec<Goal> = goals.iter().copied().filter(|g| !(g.non_tame && tame)).collect();
        let valid = |game: &Game, g: &Goal, other: i32, m: &super::Mob| {
            other != id
                && m.alive()
                && game.fits_quarry(g.quarry, m)
                && dist2(position, m.position) <= range * range
                && !game.mobs_allied(id, other)
        };
        // `canContinueToUse`: the target is still a valid one.
        if let Some(uuid) = self.mob_target(id)
            && let Some((&t, m)) = self.mobs.iter().find(|(_, m)| m.uuid == uuid)
        {
            if usable.iter().any(|g| valid(self, g, t, m)) {
                return Some(t);
            }
            self.retarget(id, None, "forgot_target");
        }
        // `canUse`: each goal rolls `nextInt(10)` for itself, in the order of its priority.
        for g in &usable {
            if self.mob_rng(id, |r| r.below(10)) != 0 {
                continue;
            }
            let nearest = self
                .mobs
                .iter()
                .filter(|(other, m)| valid(self, g, **other, m))
                .map(|(&other, m)| (dist2(position, m.position), other, m.uuid))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, other, uuid)) = nearest
                && self.retarget(id, Some(uuid), "closest_entity")
            {
                return Some(other);
            }
        }
        None
    }

    // ---- LeapAtTargetGoal ----

    /// `LeapAtTargetGoal(mob, yd)`. True while the leap lasts (the mob is airborne after it), so that the melee goal
    /// does not run.
    pub(in crate::game) fn leap_at_target(&mut self, id: i32, at: Position, yd: f64) -> bool {
        if self.rides.is_ridden(id) {
            return false;
        }
        let m = &self.mobs[&id];
        if m.beh.fauna.leaping {
            if !m.on_ground {
                return true;
            }
            self.mobs.get_mut(&id).unwrap().beh.fauna.leaping = false;
        }
        let m = &self.mobs[&id];
        let d = dist2(m.position, at);
        if !m.on_ground || !(4.0..=16.0).contains(&d) || self.mob_rng(id, |r| r.below(5)) != 0 {
            return false;
        }
        let m = self.mobs.get_mut(&id).unwrap();
        let (dx, dz) = (at.x - m.position.x, at.z - m.position.z);
        let (mut vx, mut vz) = (dx, dz);
        if dx * dx + dz * dz > 1.0e-7 {
            let length = dx.hypot(dz);
            vx = dx / length * 0.4 + m.velocity.x * 0.2;
            vz = dz / length * 0.4 + m.velocity.z * 0.2;
        }
        m.velocity.x = vx;
        m.velocity.z = vz;
        // `walk` applies the gravity of the tick before it moves.
        m.velocity.y = yd + 0.08;
        m.on_ground = false;
        m.beh.fauna.leaping = true;
        true
    }

    /// The tick of a mob that is in the air after a leap: nothing steers it.
    fn glide(&mut self, id: i32) {
        self.walk(id, Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false });
    }

    /// `LeapAtTargetGoal` for a wolf; true when the wolf spent the tick in the air.
    pub(in crate::game) fn leap_or_glide(&mut self, id: i32, at: Position, yd: f64) -> bool {
        if self.leap_at_target(id, at, yd) {
            self.glide(id);
            return true;
        }
        false
    }

    // ---- cat and ocelot ----

    /// The target goals, `LeapAtTargetGoal` and `OcelotAttackGoal` of an untamed cat or an ocelot. True when the
    /// mob spent the tick on them.
    pub(in crate::game) fn feline_hunt(&mut self, id: i32) -> bool {
        let Some(t) = self.hunt_quarry(id) else {
            return false;
        };
        let (position, width, damage) = {
            let m = &self.mobs[&id];
            (m.position, m.width, m.attributes.damage)
        };
        let at = self.mobs[&t].position;
        // `LeapAtTargetGoal(this, 0.3F)`.
        if self.leap_or_glide(id, at, 0.3) {
            return true;
        }
        // `OcelotAttackGoal.tick`.
        let melee = (width * 2.0) * (width * 2.0);
        let d2 = dist2(position, at);
        let modifier = if d2 > melee && d2 < 16.0 {
            1.33
        } else if d2 < 225.0 {
            0.6
        } else {
            0.8
        };
        if d2 > melee {
            let heading = self.steer_heading(id, at, modifier, true).0;
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * modifier;
            self.walk(id, Walk { heading: Some(heading), speed, swim_to: Some(at.y), climber: false, hop: false });
        } else {
            self.glide(id);
            if self.ticks >= self.mobs[&id].next_attack_at {
                self.mobs.get_mut(&id).unwrap().next_attack_at = self.ticks + 20;
                self.hurt_mob_by(id, t, position, damage);
            }
        }
        true
    }

    // ---- killer bunny ----

    /// `Rabbit.setVariant(EVIL)`: armor 8 and attack damage 3 + 5 (idempotent).
    pub(in crate::game) fn sync_killer_bunny(&mut self, id: i32) {
        let Some(m) = self.mobs.get_mut(&id) else {
            return;
        };
        if m.is_killer_bunny() {
            m.attributes.armor = EVIL_ARMOR;
            m.attributes.damage = composter_data::entities::mob(m.kind).map_or(3.0, |a| a.damage) + EVIL_ATTACK;
            // `if (!hasCustomName()) setCustomName(Component.translatable("entity.minecraft.killer_bunny"))`.
            if m.common.extra.get("CustomName").is_none() {
                m.common.extra.insert(
                    "CustomName",
                    composter_nbt::Tag::Compound(composter_nbt::Compound::new().with("translate", "entity.minecraft.killer_bunny")),
                );
            }
        }
    }

    /// The killer bunny's goals: `HurtByTargetGoal`, the nearest player and the nearest wolf, `MeleeAttackGoal(1.4)`.
    /// True when it spent the tick.
    pub(in crate::game) fn killer_bunny_fight(&mut self, id: i32) -> bool {
        self.sync_killer_bunny(id);
        let (position, uuid) = (self.mobs[&id].position, self.mobs[&id].uuid);
        let range = 16.0;
        let seen = |g: &Game, from: Position, to: [f64; 3]| {
            g.clear_line([from.x, from.y + 0.2, from.z], to)
        };
        // Target priority 1: whoever hurt it. 2: the nearest player (must be seen). 2: the nearest wolf (must be seen).
        let revenge = self.revenge_mob(id).filter(|&t| {
            dist2(self.mobs[&t].position, position) <= range * range && !self.mobs_allied(id, t)
        });
        let foe = if let Some(t) = revenge {
            Some((self.mobs[&t].position, Some(t), None))
        } else if let Some((p, _)) = self.nearest_player(position, range, |g, p| {
            !g.mob_allied_to_player(id, g.players[p.index].profile.uuid)
                && seen(g, position, [p.position.x, p.eye_y, p.position.z])
        }) {
            Some((p.position, None, Some(p)))
        } else {
            self.nearby_mobs(id, range, |m| m.name == "minecraft:wolf")
                .into_iter()
                .find(|(f, _)| {
                    !self.mobs_allied(id, f.id)
                        && seen(self, position, [f.position.x, f.position.y + f.height * 0.85, f.position.z])
                })
                .map(|(f, _)| (f.position, Some(f.id), None))
        };
        let Some((at, mob_target, player)) = foe else {
            return false;
        };
        // `MeleeAttackGoal.getAttackReachSqr`: `(2 * width)^2 + target width` (0.6 for a player or a wolf).
        let d2 = dist2(position, at);
        let width = self.mobs[&id].width;
        let reach_sqr = (width * 2.0) * (width * 2.0) + 0.6;
        let attack = d2 <= reach_sqr && self.ticks >= self.mobs[&id].next_attack_at;
        if d2 > reach_sqr * 0.5 {
            let heading = self.steer_heading(id, at, 1.4, true).0;
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * 1.4;
            self.walk(id, Walk { heading: Some(heading), speed, swim_to: None, climber: false, hop: true });
        } else {
            self.glide(id);
        }
        if attack {
            let damage = self.mobs[&id].attributes.damage;
            self.mobs.get_mut(&id).unwrap().next_attack_at = self.ticks + 20;
            if let Some(t) = mob_target {
                self.hurt_mob_by(id, t, position, damage);
            } else if let Some(p) = player {
                self.damage_player(p.index, crate::extension::DamageCause::Attack { attacker: uuid }, damage);
            }
        }
        true
    }
}

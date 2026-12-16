//! Panic when hurt (`PanicGoal`, `AnimalPanic`, `FoxPanicGoal`, `ArmadilloAi.ArmadilloPanic`).
//!
//! A mob hurt by a panic cause (`#minecraft:panic_causes`: every attack, projectile, explosion
//! and magic, besides the environmental causes) runs to a random spot within 5 blocks (4
//! vertically) at the speed modifier of its species. A burning mob heads for water within 5
//! blocks (`lookForWater`) when there is some. The goal species pick a new spot each time the
//! path is done, as long as the last damage is at most 40 ticks old
//! (`LivingEntity.getLastDamageSource`); the brain species (`AnimalPanic`: frog, goat, armadillo)
//! run for 100 to 120 ticks and pick a spot whenever the navigation is done.
//!
//! The armadillo only panics for an environmental cause (fire, lava, cactus ...): it rolls out
//! (`rollOut`) and runs at 2.0. A polar bear cub panics for every cause, an adult only for the
//! environmental ones. A fox does not panic while it defends a trusted player.
//!
//! Horses (`MountPanicGoal`, 1.2, not while ridden), cats (1.5), wolves (1.5, environmental causes only;
//! a sitting pet stays put) and the wandering trader (0.5) use the same goal.
//!
//! Sniffer (`AnimalPanic(2.0)`, which first ends the sniffing), nautilus (1.6), tadpole (2.0) and camel (4.0, which
//! stands up first) run as brain species, the turtle (1.2, looking for water within 7 blocks even when it is not
//! burning), panda (2.0, environmental causes only), parrot (1.25, `TamableAnimalPanicGoal`), every fish (cod, salmon,
//! tropical fish, pufferfish: 1.25) and the strider (1.65) as goal species. A goal species picks its spot with
//! `DefaultRandomPos.getPos(5, 4)`, a brain species with `LandRandomPos.getPos(5, 4)` (so a nautilus or tadpole fully in
//! water rarely finds one: the land variant rejects water), both through `random_pos.rs`. Swimmers and the parrot move
//! with the drift of their wander at the speed modifier times their drift speed; the strider keeps to the lava surface.
//!
//! A tamed cat, wolf or parrot that panics teleports to its owner every tick it is 12 blocks or more away
//! (`TamableAnimalPanicGoal.tick`, `TamableAnimal.tryToTeleportToOwner` in `pets.rs`).
//!
//! The panda stops panicking while it sits (`panda.rs`). Not modelled: the environmental damage sources other than fire are not told apart (a burning mob is the only environmental
//! panic).

use super::Mob;
use super::species::{Walk, floor_pos, is_water};
use crate::game::Game;
use crate::session::Position;

/// How a species panics.
#[derive(Clone, Copy)]
struct Rule {
    speed: f64,
    /// `AnimalPanic` (brain) rather than `PanicGoal`.
    brain: bool,
    /// Only the environmental causes panic it.
    env_only: bool,
    /// How far `lookForWater` looks (5; the turtle 7, and it looks even when not burning).
    water: i32,
}

fn rule_of(m: &Mob) -> Option<Rule> {
    let r = |speed, brain, env_only| Some(Rule { speed, brain, env_only, water: 5 });
    match m.name {
        "minecraft:cow" | "minecraft:mooshroom" => r(2.0, false, false),
        "minecraft:pig" | "minecraft:sheep" => r(1.25, false, false),
        "minecraft:chicken" => r(1.4, false, false),
        "minecraft:fox" => r(2.2, false, false),
        "minecraft:rabbit" => r(2.2, false, false),
        "minecraft:llama" => r(1.2, false, false),
        "minecraft:trader_llama" => r(2.0, false, false),
        "minecraft:goat" | "minecraft:frog" => r(2.0, true, false),
        "minecraft:armadillo" => r(2.0, true, true),
        "minecraft:copper_golem" => r(1.5, true, false),
        "minecraft:happy_ghast" => r(2.0, true, false),
        "minecraft:polar_bear" => r(2.0, false, m.baby_ticks == 0),
        // `AbstractHorse.MountPanicGoal(1.2)`, `Cat` `TamableAnimalPanicGoal(1.5)`, `Wolf`
        // `TamableAnimalPanicGoal(1.5, PANIC_ENVIRONMENTAL_CAUSES)` and `WanderingTrader` `PanicGoal(0.5)`.
        n if crate::game::riding::is_horse_family(n) => r(1.2, false, false),
        "minecraft:cat" => r(1.5, false, false),
        "minecraft:wolf" => r(1.5, false, true),
        "minecraft:wandering_trader" => r(0.5, false, false),
        // `SnifferAi` (resets sniffing first), `NautilusAi`, `TadpoleAi` and `CamelAi.CamelPanic` (not while ridden).
        "minecraft:sniffer" => r(2.0, true, false),
        "minecraft:nautilus" => r(1.6, true, false),
        "minecraft:tadpole" => r(2.0, true, false),
        "minecraft:camel" => r(4.0, true, false),
        // `Turtle.TurtlePanicGoal(1.2)`, `Panda.PandaPanicGoal(2.0)`, `Parrot` `TamableAnimalPanicGoal(1.25)`,
        // `AbstractFish` `PanicGoal(1.25)` and `Strider` `PanicGoal(1.65)`.
        "minecraft:turtle" => Some(Rule { speed: 1.2, brain: false, env_only: false, water: 7 }),
        "minecraft:panda" => r(2.0, false, true),
        "minecraft:parrot" => r(1.25, false, false),
        "minecraft:cod" | "minecraft:salmon" | "minecraft:tropical_fish" | "minecraft:pufferfish" => {
            r(1.25, false, false)
        }
        "minecraft:strider" => r(1.65, false, false),
        _ => None,
    }
}

/// How many ticks after a hit the damage still counts as the last damage source.
const LAST_DAMAGE_TICKS: u64 = 40;
/// `PANIC_MIN_DURATION` and `PANIC_MAX_DURATION` of `AnimalPanic`.
const BRAIN_PANIC: (u64, u32) = (100, 21);
/// The longest a goal runs for one spot.
const GOAL_TIMEOUT: u64 = 100;

/// A panic in progress (not saved).
#[derive(Clone, Copy, Debug)]
pub(in crate::game) struct Run {
    goal: Option<[f64; 3]>,
    until: u64,
}

impl Mob {
    /// Whether the species has a panic behaviour (a plugin may start one through the hurt_by memory).
    pub(in crate::game) fn can_panic(&self) -> bool {
        rule_of(self).is_some()
    }

    /// The speed modifier of the species' panic.
    #[cfg(test)]
    pub(in crate::game) fn panic_speed(&self) -> Option<f64> {
        rule_of(self).map(|r| r.speed)
    }

    /// Whether the mob panics right now.
    #[cfg(test)]
    pub(in crate::game) fn panicking(&self) -> bool {
        self.beh.fauna.panic.is_some()
    }
}

impl Game {
    /// The panic goal of the species that have one. True when the mob spent the tick running.
    pub(super) fn tick_panic(&mut self, id: i32) -> bool {
        let now = self.ticks;
        let Some(rule) = rule_of(&self.mobs[&id]) else {
            return false;
        };
        let m = &self.mobs[&id];
        if self.rides.vehicle(id).is_some() || self.rides.is_ridden(id) {
            return false;
        }
        // `PandaPanicGoal.canContinueToUse`: a sitting panda stops the goal at once.
        if m.name == "minecraft:panda" && self.panda_sitting(id) {
            self.mobs.get_mut(&id).unwrap().beh.fauna.panic = None;
            return false;
        }
        let m = &self.mobs[&id];
        let hit = m.beh.fauna.panic_hit > 0 && now < m.beh.fauna.panic_hit + LAST_DAMAGE_TICKS;
        let burning = m.ai.fire_ticks > 0;
        let defending = m.name == "minecraft:fox" && m.fox_flags() & 128 != 0
            || m.sitting() && matches!(m.name, "minecraft:cat" | "minecraft:wolf" | "minecraft:parrot");
        let panics = ((hit && !rule.env_only) || burning) && !defending;
        let Some(run) = m.beh.fauna.panic else {
            if !panics {
                return false;
            }
            // A goal species needs a spot to start (`PanicGoal.canUse`); a brain behaviour starts at once.
            let first = if rule.brain { None } else { self.panic_goal(id, rule) };
            if !rule.brain && first.is_none() {
                return false;
            }
            let until = if rule.brain {
                now + BRAIN_PANIC.0 + u64::from(self.mob_rng(id, |r| r.below(BRAIN_PANIC.1)))
            } else {
                now + GOAL_TIMEOUT
            };
            match self.mobs[&id].name {
                "minecraft:armadillo" => self.armadillo_roll_out(id),
                // `SnifferAi.resetSniffing`, `Camel.standUpInstantly`.
                "minecraft:sniffer" => self.sniffer_stop_sniffing(id),
                "minecraft:camel" => self.camel_set_sitting(id, false),
                _ => {}
            }
            self.mobs.get_mut(&id).unwrap().beh.fauna.panic = Some(Run { goal: first, until });
            return self.tick_panic(id);
        };
        let position = m.position;
        let reached = run.goal.is_some_and(|g| (g[0] - position.x).hypot(g[2] - position.z) < 1.0);
        if now >= run.until || (!rule.brain && reached) {
            self.mobs.get_mut(&id).unwrap().beh.fauna.panic = None;
            // A goal that is done starts again next tick while the last damage is recent.
            return false;
        }
        let goal = match run.goal {
            Some(goal) if !reached => Some(goal),
            _ => {
                let goal = self.panic_goal(id, rule);
                self.mobs.get_mut(&id).unwrap().beh.fauna.panic = Some(Run { goal, ..run });
                goal
            }
        };
        let Some(goal) = goal else {
            if !rule.brain {
                self.mobs.get_mut(&id).unwrap().beh.fauna.panic = None;
            }
            return rule.brain;
        };
        let at = Position { x: goal[0], y: goal[1], z: goal[2] };
        // `TamableAnimalPanicGoal.tick`: a tamed cat, wolf or parrot 12 blocks or more from its owner teleports to it.
        if matches!(self.mobs[&id].name, "minecraft:cat" | "minecraft:wolf" | "minecraft:parrot")
            && self.owner_far_away(id).is_some()
        {
            self.try_to_teleport_to_owner(id);
        }
        let at = if self.mobs.contains_key(&id) { at } else { return true };
        self.panic_move(id, at, rule.speed);
        self.tick_burning(id);
        true
    }

    /// One tick of running to `at` at the speed modifier, the way the species moves.
    pub(super) fn panic_move(&mut self, id: i32, at: Position, modifier: f64) {
        let name = self.mobs[&id].name;
        // Swimmers and the parrot drift along their path with the speed of their wander.
        let drift = match name {
            "minecraft:cod" | "minecraft:salmon" | "minecraft:tropical_fish" | "minecraft:pufferfish" => {
                Some((0.1, true))
            }
            "minecraft:nautilus" | "minecraft:tadpole" => Some((0.06, true)),
            "minecraft:parrot" => Some((0.12, false)),
            _ => None,
        };
        if let Some((speed, swims)) = drift {
            let mut next = self.nav_steer(id, at, 1.0, 1, false).map_or(at, |s| s.waypoint);
            if swims && !self.state_at(floor_pos(next, 0.0)).is_some_and(is_water) {
                next = at;
            }
            let ticks = self.ticks;
            let m = self.mobs.get_mut(&id).unwrap();
            let (dx, dy, dz) = (next.x - m.position.x, next.y + 0.3 - m.position.y, next.z - m.position.z);
            let length = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0e-6);
            m.heading = Some(dz.atan2(dx));
            m.ai.dir_y = dy / length;
            m.wander_until = ticks + 4;
            self.drift(id, speed * modifier, swims);
            return;
        }
        let (heading, _) = self.steer_heading(id, at, modifier, true);
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * modifier;
        if name == "minecraft:strider" {
            self.strider_step(id, Some(heading), speed);
            return;
        }
        self.walk(
            id,
            Walk { heading: Some(heading), speed, swim_to: None, climber: false, hop: name == "minecraft:rabbit" },
        );
    }

    /// `PanicGoal.canUse` / `AnimalPanic.getPanicPos`: water within reach when the mob burns (the turtle always looks),
    /// else a random spot (5, 4).
    fn panic_goal(&mut self, id: i32, rule: Rule) -> Option<[f64; 3]> {
        let position = self.mobs[&id].position;
        if (self.mobs[&id].ai.fire_ticks > 0 || rule.water > 5)
            && let Some(water) = self.panic_water(position, rule.water)
        {
            return Some(water);
        }
        self.random_pos(id, 5, 4, rule.brain)
    }

    /// `lookForWater`: the first water block within 5 blocks (Manhattan) and 1 vertically, when
    /// the mob stands in a free block.
    fn panic_water(&self, position: Position, radius: i32) -> Option<[f64; 3]> {
        let here = floor_pos(position, 0.0);
        if self.state_at(here).is_some_and(composter_data::blocks::blocks_motion) {
            return None;
        }
        let mut best: Option<(i32, [f64; 3])> = None;
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                for dy in -1..=1i32 {
                    let d = dx.abs() + dz.abs() + dy.abs();
                    if d > radius || best.is_some_and(|(b, _)| b <= d) {
                        continue;
                    }
                    let pos = composter_world::BlockPos::new(here.x + dx, here.y + dy, here.z + dz);
                    if self.state_at(pos).is_some_and(is_water) {
                        best = Some((
                            d,
                            [f64::from(pos.x) + 0.5, f64::from(pos.y), f64::from(pos.z) + 0.5],
                        ));
                    }
                }
            }
        }
        best.map(|b| b.1)
    }
}

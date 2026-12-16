//! Breeding of the wild animals of `docs/parity/game/MOBS-5.md` (`Animal.mobInteract`,
//! `BreedGoal`, `Animal.spawnChildFromBreeding`).
//!
//! Feeding an adult of the species its food (the `#<species>_food` item tag) puts it in love for
//! 600 ticks (`Animal.setInLove`), feeding a baby ages it by a tenth of the time it has left. Two
//! animals of one species in love walk to each other and, when they have stood within 3 blocks
//! of each other for 60 ticks, the one with the lower entity id spawns a baby at its place and
//! both start the 6000 tick breeding cooldown. A scared armadillo cannot fall in love
//! (`Armadillo.canFallInLove`).
//!
//! The food tags, by species: fox, llama and trader llama, armadillo, camel, strider, axolotl,
//! bee, goat and sniffer. Frogs, sniffers and turtles lay eggs instead of bearing young; those
//! are in their own species files.

use composter_data::tags;
use uuid::Uuid;

use super::super::Game;
use super::species::Walk;
use super::{BREED_COOLDOWN, distance_squared};
use crate::session::{EntityStatus, Hand, Position};

const LOVE_TICKS: u32 = 600;

/// The item tag of the food a species breeds on, and `None` for the species this file does not
/// breed.
pub(in crate::game) fn food_tag(name: &str) -> Option<&'static str> {
    Some(match name {
        "minecraft:fox" => "fox_food",
        "minecraft:llama" | "minecraft:trader_llama" => "llama_food",
        "minecraft:armadillo" => "armadillo_food",
        "minecraft:camel" => "camel_food",
        "minecraft:strider" => "strider_food",
        "minecraft:axolotl" => "axolotl_food",
        "minecraft:bee" => "bee_food",
        "minecraft:goat" => "goat_food",
        "minecraft:sniffer" => "sniffer_food",
        "minecraft:frog" => "frog_food",
        "minecraft:turtle" => "turtle_food",
        "minecraft:panda" => "panda_food",
        _ => return None,
    })
}

/// Whether two species breed with each other (a llama and a trader llama do).
fn same_kind(a: &str, b: &str) -> bool {
    a == b
        || matches!(
            (a, b),
            ("minecraft:llama", "minecraft:trader_llama")
                | ("minecraft:trader_llama", "minecraft:llama")
        )
}

impl Game {
    /// A player feeds a breeding animal. True when the food was taken.
    pub(in crate::game) fn feed_wild_animal(&mut self, i: usize, target: i32, hand: Hand) -> bool {
        let cause = self.players[i].profile.uuid;
        let Some(mob) = self.mobs.get_mut(&target) else {
            return false;
        };
        if mob.baby_ticks > 0 {
            // `AgeableMob.ageUp` receives a rounded-down number of seconds.
            mob.baby_ticks -= mob.baby_ticks / 200 * 20;
        } else if mob.love_ticks == 0
            && mob.breed_cooldown == 0
            // `Turtle.canFallInLove`: not while it carries an egg.
            && !(mob.name == "minecraft:turtle" && mob.flag("has_egg"))
            && !(mob.name == "minecraft:armadillo" && mob.armadillo_scared())
        {
            // `EntityEnterLoveModeEvent`: the food is eaten either way, a cancelled event only keeps the love away.
            if let Some(ticks) = self.love_mode_ticks(target, cause, LOVE_TICKS)
                && let Some(mob) = self.mobs.get_mut(&target)
            {
                mob.love_ticks = ticks;
                mob.love_cause = Some(cause);
                self.mob_status(target, EntityStatus::InLove);
            }
        } else {
            return false;
        }
        self.consume_hand_item(i, hand);
        true
    }

    /// The love of a breeding animal. True when it spent the tick walking to its mate.
    pub(in crate::game) fn tick_wild_love(
        &mut self,
        id: i32,
        births: &mut Vec<(u32, Position, i32, i32)>,
    ) -> bool {
        let Some(mob) = self.mobs.get_mut(&id) else {
            return false;
        };
        if food_tag(mob.name).is_none() {
            return false;
        }
        if !mob.flag("AgeLocked") {
            mob.breed_cooldown = mob.breed_cooldown.saturating_sub(1);
        }
        if mob.love_ticks == 0 {
            return false;
        }
        mob.love_ticks -= 1;
        // `TurtleBreedGoal.canUse`: not while it carries an egg.
        if mob.name == "minecraft:turtle" && mob.flag("has_egg") {
            return false;
        }
        if mob.name == "minecraft:armadillo" && mob.armadillo_scared() {
            mob.love_ticks = 0;
            return false;
        }
        if self.rides.is_ridden(id) || self.rides.vehicle(id).is_some() {
            return false;
        }
        let (name, position) = (mob.name, mob.position);
        let partner = self
            .mobs
            .iter()
            .filter(|&(&other, m)| {
                other != id
                    && m.alive()
                    && m.love_ticks > 0
                    && m.baby_ticks == 0
                    && same_kind(name, m.name)
                    && distance_squared(position, m.position) < 64.0
            })
            .map(|(&other, m)| (distance_squared(position, m.position), other, m.position))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((distance, other, at)) = partner else {
            self.mobs.get_mut(&id).unwrap().breed_progress = 0;
            return false;
        };
        // `Panda.PandaBreedGoal.canUse`: no bamboo within reach makes the panda unhappy instead.
        if name == "minecraft:panda" && !self.panda_breed_ok(id) {
            self.mobs.get_mut(&id).unwrap().breed_progress = 0;
            return false;
        }
        if distance > 1.0 {
            let heading = (at.z - position.z).atan2(at.x - position.x);
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.55;
            if name == super::bee::NAME {
                let at = crate::session::Position { y: at.y + 0.3, ..at };
                self.bee_fly(id, at, 0.12);
            } else if super::wildlife::info(name).is_some_and(|w| w.motion == super::wildlife::Move::Swim)
            {
                let m = self.mobs.get_mut(&id).unwrap();
                m.heading = Some(heading);
                m.ai.dir_y = (at.y - position.y).clamp(-1.0, 1.0) * 0.3;
                m.wander_until = self.ticks + 4;
                self.drift(id, 0.08 * 2.0, true);
            } else {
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
            }
        }
        if distance < 3.0 * 3.0 && id < other {
            let mob = self.mobs.get_mut(&id).unwrap();
            mob.breed_progress += 1;
            if mob.breed_progress >= 60 {
                mob.breed_progress = 0;
                mob.love_ticks = 0;
                mob.breed_cooldown = BREED_COOLDOWN;
                let (kind, own_at) = (mob.kind, mob.position);
                let partner = self.mobs.get_mut(&other).unwrap();
                partner.love_ticks = 0;
                partner.breed_progress = 0;
                partner.breed_cooldown = BREED_COOLDOWN;
                births.push((kind, own_at, id, other));
            }
        } else if let Some(mob) = self.mobs.get_mut(&id) {
            mob.breed_progress = 0;
        }
        true
    }

    /// What differs about a newborn of the wild species: a fox's type and the players it trusts.
    pub(in crate::game) fn wild_birth(&mut self, foal: i32, a: i32, b: i32, causes: &[Uuid]) {
        if self.mobs.get(&foal).is_some_and(|m| m.name == "minecraft:fox") {
            self.fox_birth(foal, a, b, causes);
        }
        if self.mobs.get(&foal).is_some_and(|m| m.name == "minecraft:panda") {
            self.panda_birth(foal, a, b);
        }
        if self.mobs.get(&foal).is_some_and(|m| super::llama::is_llama(m.name)) {
            self.llama_birth(foal, a, b);
        }
    }

    /// Does `held` feed a breeding animal of this species.
    pub(in crate::game) fn is_wild_food(name: &str, held: u32) -> bool {
        food_tag(name).is_some_and(|tag| tags::item_has_tag(held, tag))
    }
}

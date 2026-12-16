//! The axolotl (`Axolotl`): playing dead and supporting the player who fights beside it.
//!
//! * `hurtServer`: when something hurt it in water, with a 1 in 3 chance and then either a
//!   `nextInt(3) < damage` roll or less than half of its health left, and the damage would not
//!   kill it, it plays dead for 200 ticks (`PLAY_DEAD_TICKS`). Playing dead sets
//!   `DATA_PLAYING_DEAD` (Bedrock: the playing dead flag), keeps the axolotl still and gives it
//!   Regeneration for 200 ticks.
//! * `onStopAttacking` and `applySupportingEffects`: when a player kills a thing that an
//!   axolotl hunts (the fish and squid it eats, drowned and guardians) within 16 blocks of the
//!   axolotl, and the axolotl is within 20 blocks of the player, the player gets Regeneration
//!   (adding 100 ticks to what is left, at most 2400) and loses Mining Fatigue.
//!
//! Not modelled: the axolotl's own brain (it keeps the simple hunt of `wildlife.rs`), the buckets
//! (`docs/parity/game/MOBS-5.md`).

use composter_world::EffectInstance;

use super::super::Game;
use super::species::Walk;
use crate::game::effects::{Target, ids};
use crate::session::SpeciesPose;

pub(in crate::game) const NAME: &str = "minecraft:axolotl";
const PLAY_DEAD_TICKS: u64 = 200;

/// What axolotls hunt (and so what a player killing it earns a buff for).
fn hunted(name: &str) -> bool {
    matches!(
        name,
        "minecraft:cod"
            | "minecraft:salmon"
            | "minecraft:tropical_fish"
            | "minecraft:pufferfish"
            | "minecraft:squid"
            | "minecraft:glow_squid"
            | "minecraft:drowned"
            | "minecraft:guardian"
            | "minecraft:elder_guardian"
    )
}

impl super::Mob {
    pub(in crate::game) fn axolotl_pose(&self) -> SpeciesPose {
        SpeciesPose::PlayingDead(self.beh.fauna.dead_until > 0)
    }
}

impl Game {
    /// `Axolotl.hurtServer`, before the damage is applied.
    pub(in crate::game) fn axolotl_hurt(&mut self, id: i32, damage: f32) {
        if self.mob_attacker.is_none() {
            return;
        }
        let (health, max, dead) = {
            let m = &self.mobs[&id];
            (m.health, m.attributes.health, m.beh.fauna.dead_until > 0)
        };
        let in_water = self
            .state_at(super::species::floor_pos(self.mobs[&id].position, 0.2))
            .is_some_and(super::species::is_water);
        let roll = self.mob_rng(id, |r| (r.below(3), r.below(3)));
        if roll.0 == 0
            && ((roll.1 as f32) < damage || health / max < 0.5)
            && damage < health
            && in_water
            && !dead
        {
            let until = self.ticks + PLAY_DEAD_TICKS;
            self.mobs.get_mut(&id).unwrap().beh.fauna.dead_until = until;
            self.add_effect(
                Target::Mob(id),
                EffectInstance::new(ids::REGENERATION, PLAY_DEAD_TICKS as i32, 0),
            );
        }
    }

    pub(super) fn tick_axolotl(&mut self, id: i32) -> bool {
        let until = self.mobs[&id].beh.fauna.dead_until;
        if until == 0 {
            return false;
        }
        if self.ticks >= until {
            self.mobs.get_mut(&id).unwrap().beh.fauna.dead_until = 0;
            return false;
        }
        // A dead-playing axolotl lies still.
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
        true
    }

    /// A player killed `victim` (at `at`): the axolotls close by support the player.
    pub(in crate::game) fn axolotl_support(&mut self, victim: &str, at: crate::session::Position) {
        let Some(attacker) = self.mob_attacker else {
            return;
        };
        if !hunted(victim) {
            return;
        }
        let Some(i) = self.players.iter().position(|p| p.profile.uuid == attacker) else {
            return;
        };
        let player = self.players[i].position;
        let helped = self.mobs.values().any(|m| {
            m.name == NAME
                && m.health > 0.0
                && super::distance_squared(m.position, at) <= 16.0 * 16.0
                && super::distance_squared(m.position, player) <= 20.0 * 20.0
        });
        if !helped {
            return;
        }
        let left = self
            .effects_ref(Target::Player(i))
            .and_then(|e| e.iter().find(|x| x.effect == ids::REGENERATION))
            .map(|x| x.duration);
        if left.is_none_or(|d| d <= 2399) {
            let duration = (100 + left.unwrap_or(0)).min(2400);
            self.add_effect(
                Target::Player(i),
                EffectInstance::new(ids::REGENERATION, duration, 0),
            );
        }
        self.remove_effect(Target::Player(i), ids::MINING_FATIGUE);
    }
}

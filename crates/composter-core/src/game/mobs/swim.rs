//! Navigation of swimmers and of mobs that run away (`RandomSwimmingGoal`, `AvoidEntityGoal`).
//!
//! * A fish, tadpole, axolotl, dolphin or nautilus out for a swim (`RandomSwimmingGoal` over a
//!   `WaterBoundPathNavigation`) picks every 40 to 80 ticks, or when it has arrived, a random
//!   point within 10 blocks and 7 blocks up or down, keeps it if it is in water, and swims along
//!   the path to it with the pathfinder. A glow squid and a squid keep moving freely, as in the
//!   game.
//! * A villager, an evoker or a creeper that runs away from something takes a point 16 blocks
//!   away from it (`DefaultRandomPos.getPosAway`) and steers along the path to it instead of
//!   running straight away.

use super::super::Game;
use super::species::{floor_pos, is_water};
use super::distance_squared;
use crate::session::Position;

/// Working state of a swimmer (not saved).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct SwimState {
    pub goal: Option<Position>,
    pub next: u64,
}

impl Game {
    /// The swimming of a fish and of the other water animals, along a path.
    pub(in crate::game) fn nav_swim_wander(&mut self, id: i32, speed: f64) {
        let ticks = self.ticks;
        let position = self.mobs[&id].position;
        let (goal, next) = {
            let s = &self.mobs[&id].beh.fauna.swim;
            (s.goal, s.next)
        };
        if goal.is_none_or(|g| distance_squared(position, g) < 2.25) || ticks >= next {
            let (dx, dy, dz, wait) = self.mob_rng(id, |r| {
                (r.range(-10.0, 10.0), r.range(-7.0, 7.0), r.range(-10.0, 10.0), u64::from(r.below(40)))
            });
            let pick = Position { x: position.x + dx, y: position.y + dy, z: position.z + dz };
            // The point and its four sides must be water: nothing swims out onto the shore.
            let wet = [(0.0, 0.0), (1.5, 0.0), (-1.5, 0.0), (0.0, 1.5), (0.0, -1.5)]
                .into_iter()
                .all(|(x, z)| {
                    let at = Position { x: pick.x + x, z: pick.z + z, ..pick };
                    self.state_at(floor_pos(at, 0.0)).is_some_and(is_water)
                });
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.swim;
            s.goal = wet.then_some(pick);
            s.next = ticks + 40 + wait;
        }
        if let Some(goal) = self.mobs[&id].beh.fauna.swim.goal {
            let mut at = self.nav_steer(id, goal, 1.0, 1, false).map_or(goal, |s| s.waypoint);
            if !self.state_at(floor_pos(at, 0.0)).is_some_and(is_water) {
                at = goal;
            }
            let mob = self.mobs.get_mut(&id).unwrap();
            let (dx, dy, dz) =
                (at.x - mob.position.x, at.y + 0.3 - mob.position.y, at.z - mob.position.z);
            let length = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0e-6);
            mob.heading = Some(dz.atan2(dx));
            mob.ai.dir_y = dy / length;
            mob.wander_until = ticks + 4;
        }
        self.drift(id, speed, true);
    }

    /// The heading of a mob that runs away from `from`: along the path to a point `distance`
    /// blocks away on the far side.
    pub(in crate::game) fn flee_heading(
        &mut self,
        id: i32,
        from: Position,
        distance: f64,
        speed_modifier: f64,
    ) -> f64 {
        let p = self.mobs[&id].position;
        let (dx, dz) = (p.x - from.x, p.z - from.z);
        let length = dx.hypot(dz).max(1.0e-6);
        let goal = Position { x: p.x + dx / length * distance, y: p.y, z: p.z + dz / length * distance };
        self.steer_heading(id, goal, speed_modifier, false).0
    }
}

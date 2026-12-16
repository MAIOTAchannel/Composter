//! Random goal positions and the light-based walk preference (`RandomPos`, `LandRandomPos`,
//! `DefaultRandomPos`, `Mob.getWalkTargetValue`) with the goals built on them: the monster stroll
//! (`WaterAvoidingRandomStrollGoal`), `FleeSunGoal` and `RestrictSunGoal` of the skeletons.
//!
//! * `getWalkTargetValue` differs per class: a `Monster` prefers the dark (`-(light - 0.5)`), an
//!   `Animal` prefers grass (10) or else the light, and some species always answer 0 (axolotl,
//!   nautilus, creaking, enderman, pillager). The light term is
//!   `getPathfindingCostFromLightLevels` (the curved raw brightness lerped to 1 by the ambient
//!   light of the dimension: 0, 0.1 in the nether, 0.25 in the end).
//! * `RandomPos.generateRandomPos` draws 10 candidates (`nextInt(2 * h + 1) - h` horizontally,
//!   `nextInt(2 * v + 1) - v` vertically), drops those outside the build height, unstable for the
//!   navigation (`isStableDestination`) or with a malus for their static path type, and keeps the
//!   one with the highest walk target value. The land variant first moves a candidate up out of
//!   solid blocks and rejects water.
//! * The monster stroll starts with chance 1/120 per tick while `noActionTime < 100`, 10 blocks
//!   (15 in water) and 7 up or down, and takes the default position (not the land one) with chance
//!   0.001.
//!
//! `FleeSunGoal` (priority 3 of the skeletons): without a target, in bright daylight, burning,
//! with the sky above and no helmet, it takes up to 10 random spots (20 x 6 x 20) that cannot see
//! the sky and whose walk target value is below 0, and walks there at 1.0 until the navigation is
//! done. `RestrictSunGoal` (priority 2) turns on `GroundPathNavigation.avoidSun` while it is bright
//! outside and the head slot is empty, so a path is cut at the first node under the open sky.
//!
//! Not modelled: the home restriction of `RandomPos` (no mob here keeps a home radius for these
//! goals), the `HoglinAi` repellent term, and the turtle's `goingHome`.

use composter_data::blocks;
use composter_world::BlockPos;

use super::species::{floor_pos, is_water};
use crate::game::Game;
use crate::session::Position;

/// The longest a stroll or a flight from the sun is followed (the goal ends when the path is done).
const GOAL_TICKS: u64 = 200;

/// The skeletons (`AbstractSkeleton`): the species with `RestrictSunGoal` and `FleeSunGoal`.
pub(super) fn is_skeleton_kind(name: &str) -> bool {
    matches!(
        name,
        "minecraft:skeleton"
            | "minecraft:stray"
            | "minecraft:bogged"
            | "minecraft:parched"
            | "minecraft:wither_skeleton"
    )
}

/// Whether the vanilla class extends `Animal` (its `getWalkTargetValue` likes grass).
fn is_animal(name: &str) -> bool {
    matches!(
        name,
        "minecraft:cow"
            | "minecraft:mooshroom"
            | "minecraft:pig"
            | "minecraft:sheep"
            | "minecraft:chicken"
            | "minecraft:horse"
            | "minecraft:donkey"
            | "minecraft:mule"
            | "minecraft:skeleton_horse"
            | "minecraft:zombie_horse"
            | "minecraft:camel"
            | "minecraft:camel_husk"
            | "minecraft:llama"
            | "minecraft:trader_llama"
            | "minecraft:wolf"
            | "minecraft:cat"
            | "minecraft:ocelot"
            | "minecraft:fox"
            | "minecraft:rabbit"
            | "minecraft:panda"
            | "minecraft:polar_bear"
            | "minecraft:goat"
            | "minecraft:sniffer"
            | "minecraft:armadillo"
            | "minecraft:parrot"
            | "minecraft:frog"
            | "minecraft:strider"
    )
}

/// Local state of a stroll or a flight from the sun (not saved): the goal, the tick it ends and
/// the last tick it was served (a goal that was not served for a tick has stopped).
#[derive(Clone, Copy, Debug)]
pub(in crate::game) struct Goal {
    at: [f64; 3],
    until: u64,
    last: u64,
}

impl Game {
    /// `Level.isBrightOutside`: the dimension has a day cycle and the sky is light (`skyDarken < 4`).
    pub(in crate::game) fn level_bright_outside(&self) -> bool {
        !self.dim.has_fixed_time() && self.sky_darkness() < 4
    }

    /// `LevelReader.getPathfindingCostFromLightLevels`.
    fn light_cost(&self, pos: BlockPos) -> f32 {
        let v = f32::from(self.raw_light(pos)) / 15.0;
        let curved = v / (4.0 - 3.0 * v);
        let ambient = match self.dim.environment() {
            composter_world::Dimension::Nether => 0.1,
            composter_world::Dimension::End => 0.25,
            _ => 0.0,
        };
        curved + ambient * (1.0 - curved) - 0.5
    }

    /// `Mob.getWalkTargetValue(pos)` of the class the mob is.
    pub(in crate::game) fn walk_target_value(&self, id: i32, pos: BlockPos) -> f32 {
        let Some(mob) = self.mobs.get(&id) else {
            return 0.0;
        };
        let below = self.state_at(BlockPos::new(pos.x, pos.y - 1, pos.z));
        let named = |s: Option<composter_world::BlockState>, name: &str| {
            s.and_then(blocks::name) == Some(name)
        };
        let at = self.state_at(pos);
        match mob.name {
            "minecraft:axolotl"
            | "minecraft:nautilus"
            | "minecraft:zombie_nautilus"
            | "minecraft:creaking"
            | "minecraft:enderman"
            | "minecraft:pillager" => 0.0,
            "minecraft:bee" => {
                if at.is_some_and(blocks::is_air) {
                    10.0
                } else {
                    0.0
                }
            }
            "minecraft:mooshroom" => {
                if named(below, "minecraft:mycelium") {
                    10.0
                } else {
                    self.light_cost(pos)
                }
            }
            "minecraft:turtle" => {
                if (!mob.beh.fauna.turtle.going_home && at.is_some_and(is_water))
                    || below.is_some_and(|s| composter_data::tags::block_has_tag(s, "minecraft:sand"))
                {
                    10.0
                } else {
                    self.light_cost(pos)
                }
            }
            "minecraft:hoglin" => {
                if named(below, "minecraft:crimson_nylium") {
                    10.0
                } else {
                    0.0
                }
            }
            "minecraft:silverfish" => {
                if below.and_then(Self::infested_state).is_some() {
                    10.0
                } else {
                    -self.light_cost(pos)
                }
            }
            "minecraft:guardian" | "minecraft:elder_guardian" => {
                if at.is_some_and(is_water) {
                    10.0 + self.light_cost(pos)
                } else {
                    -self.light_cost(pos)
                }
            }
            name if is_animal(name) => {
                if named(below, "minecraft:grass_block") {
                    10.0
                } else {
                    self.light_cost(pos)
                }
            }
            _ if mob.is_monster() => -self.light_cost(pos),
            _ => 0.0,
        }
    }

    /// `DefaultRandomPos.getPos` (`land` = false) or `LandRandomPos.getPos` (`land` = true): the
    /// best of 10 random candidates by walk target value, as the bottom centre of a block.
    pub(in crate::game) fn random_pos(
        &mut self,
        id: i32,
        horizontal: i32,
        vertical: i32,
        land: bool,
    ) -> Option<[f64; 3]> {
        let origin = self.mobs.get(&id)?.position;
        let draws: Vec<[i32; 3]> = self.mob_rng(id, |r| {
            (0..10)
                .map(|_| {
                    [
                        r.below(2 * horizontal as u32 + 1) as i32 - horizontal,
                        r.below(2 * vertical as u32 + 1) as i32 - vertical,
                        r.below(2 * horizontal as u32 + 1) as i32 - horizontal,
                    ]
                })
                .collect()
        });
        let candidates = draws
            .into_iter()
            .map(|d| {
                // `BlockPos.containing(direction + mob position)`.
                BlockPos::new(
                    (f64::from(d[0]) + origin.x).floor() as i32,
                    (f64::from(d[1]) + origin.y).floor() as i32,
                    (f64::from(d[2]) + origin.z).floor() as i32,
                )
            })
            .collect();
        self.best_candidate(id, candidates, land)
    }

    /// `DefaultRandomPos.getPosAway` / `LandRandomPos.getPosAway`: the best of 10 random points up to
    /// `horizontal` blocks away within a half circle (90 degrees to each side) facing away from `avoid`.
    pub(in crate::game) fn random_pos_away(
        &mut self,
        id: i32,
        horizontal: i32,
        vertical: i32,
        avoid: Position,
        land: bool,
    ) -> Option<[f64; 3]> {
        let origin = self.mobs.get(&id)?.position;
        self.random_pos_in_direction(
            id,
            horizontal,
            vertical,
            (origin.x - avoid.x, origin.z - avoid.z),
            std::f64::consts::FRAC_PI_2,
            land,
        )
    }

    /// `DefaultRandomPos.getPosTowards`: like [`Game::random_pos_away`] towards `target`, within `max_radians` of
    /// the direction.
    pub(in crate::game) fn random_pos_towards(
        &mut self,
        id: i32,
        horizontal: i32,
        vertical: i32,
        target: Position,
        max_radians: f64,
    ) -> Option<[f64; 3]> {
        let origin = self.mobs.get(&id)?.position;
        self.random_pos_in_direction(id, horizontal, vertical, (target.x - origin.x, target.z - origin.z), max_radians, false)
    }

    fn random_pos_in_direction(
        &mut self,
        id: i32,
        horizontal: i32,
        vertical: i32,
        direction: (f64, f64),
        max_radians: f64,
        land: bool,
    ) -> Option<[f64; 3]> {
        let origin = self.mobs.get(&id)?.position;
        let (mut dx, mut dz) = direction;
        let draws: Vec<Option<[f64; 3]>> = self.mob_rng(id, |r| {
            if land && dx.hypot(dz) == 0.0 {
                dx = r.next_f64() - 0.5;
                dz = r.next_f64() - 0.5;
            }
            (0..10)
                .map(|_| {
                    // `generateRandomDirectionWithinRadians` with min 0, max `horizontal`.
                    let centre = dz.atan2(dx) - std::f64::consts::FRAC_PI_2;
                    let radians = centre + f64::from(2.0 * r.next_f32() - 1.0) * max_radians;
                    let dist = r.next_f64().sqrt() * f64::from(horizontal) * std::f64::consts::SQRT_2;
                    let (xt, zt) = (-dist * radians.sin(), dist * radians.cos());
                    if xt.abs() > f64::from(horizontal) || zt.abs() > f64::from(horizontal) {
                        return None;
                    }
                    let yt = r.below(2 * vertical as u32 + 1) as i32 - vertical;
                    // `BlockPos.containing(xt, yt, zt)` first, then added to the mob position.
                    let rel = [xt.floor() as i32, yt, zt.floor() as i32];
                    Some([f64::from(rel[0]), f64::from(rel[1]), f64::from(rel[2])])
                })
                .collect()
        });
        let candidates = draws
            .into_iter()
            .flatten()
            .map(|d| {
                BlockPos::new(
                    (d[0] + origin.x).floor() as i32,
                    (d[1] + origin.y).floor() as i32,
                    (d[2] + origin.z).floor() as i32,
                )
            })
            .collect();
        self.best_candidate(id, candidates, land)
    }

    /// `RandomPos.generateRandomPos`: filters the candidates (inside the world, a stable destination for the
    /// navigation, no path malus; the land variant also leaves solid blocks upward and refuses water) and takes
    /// the one with the highest walk target value (the first on a tie).
    fn best_candidate(&self, id: i32, candidates: Vec<BlockPos>, land: bool) -> Option<[f64; 3]> {
        let mut best: Option<(f32, BlockPos)> = None;
        for mut pos in candidates {
            if pos.y < composter_world::WORLD_MIN_Y
                || pos.y >= composter_world::WORLD_MIN_Y + composter_world::WORLD_HEIGHT
                || !self.goal_pos_stable(id, pos)
            {
                continue;
            }
            if land {
                // `movePosUpOutOfSolid`, then no water and no malus.
                let max_y = composter_world::WORLD_MIN_Y + composter_world::WORLD_HEIGHT - 1;
                let solid = |g: &Game, p: BlockPos| g.state_at(p).is_some_and(blocks::is_solid);
                if solid(self, pos) {
                    pos = BlockPos::new(pos.x, pos.y + 1, pos.z);
                    while pos.y <= max_y && solid(self, pos) {
                        pos = BlockPos::new(pos.x, pos.y + 1, pos.z);
                    }
                }
                if self.state_at(pos).is_some_and(is_water) {
                    continue;
                }
            }
            if self.goal_pos_has_malus(id, pos) {
                continue;
            }
            let value = self.walk_target_value(id, pos);
            if best.is_none_or(|(b, _)| f64::from(value) > f64::from(b)) {
                best = Some((value, pos));
            }
        }
        best.map(|(_, p)| [f64::from(p.x) + 0.5, f64::from(p.y), f64::from(p.z) + 0.5])
    }

    /// `WaterAvoidingRandomStrollGoal(1.0)` of the monsters: the heading to walk this tick, or
    /// `None` while the mob stands still. Replaces the plain random wander for them.
    pub(in crate::game) fn monster_stroll_heading(&mut self, id: i32) -> Option<f64> {
        let now = self.ticks;
        if !self.mobs.get(&id)?.is_monster() {
            return self.wander_heading(id);
        }
        let running = self.mobs.get(&id)?.ai.stroll;
        if let Some(goal) = running {
            let m = &self.mobs[&id];
            let arrived = (goal.at[0] - m.position.x).hypot(goal.at[2] - m.position.z) < 1.0
                && (goal.at[1] - m.position.y).abs() < 2.0;
            let stale = now > goal.last + 1 || now >= goal.until;
            if stale || arrived || m.ai.route.nav.is_done() && now > goal.last {
                self.mobs.get_mut(&id).unwrap().ai.stroll = None;
                self.stop_navigation(id);
            } else {
                self.mobs.get_mut(&id).unwrap().ai.stroll = Some(Goal { last: now, ..goal });
                let at = Position { x: goal.at[0], y: goal.at[1], z: goal.at[2] };
                return Some(self.steer_heading_to(id, at, 1.0, 0, false).0);
            }
        }
        // `RandomStrollGoal.canUse`.
        let m = &self.mobs[&id];
        if m.no_action_time >= 100 || self.rides.is_ridden(id) {
            return None;
        }
        let (roll, plain) = self.mob_rng(id, |r| (r.below(120), r.next_f32() < 0.001));
        if roll != 0 {
            return None;
        }
        let in_water = self
            .state_at(floor_pos(self.mobs[&id].position, 0.1))
            .is_some_and(is_water);
        let goal = if in_water {
            self.random_pos(id, 15, 7, true)
                .or_else(|| self.random_pos(id, 10, 7, false))
        } else if plain {
            self.random_pos(id, 10, 7, false)
        } else {
            self.random_pos(id, 10, 7, true)
        }?;
        self.mobs.get_mut(&id).unwrap().ai.stroll =
            Some(Goal { at: goal, until: now + GOAL_TICKS, last: now });
        let at = Position { x: goal[0], y: goal[1], z: goal[2] };
        Some(self.steer_heading_to(id, at, 1.0, 0, false).0)
    }

    /// `RestrictSunGoal.canUse`: bright outside, an empty head slot and a ground navigation. The
    /// navigation then cuts its paths at the first node that sees the sky.
    pub(in crate::game) fn avoids_sun(&self, id: i32) -> bool {
        self.mobs
            .get(&id)
            .is_some_and(|m| is_skeleton_kind(m.name) && !m.has_helmet())
            && self.level_bright_outside()
    }

    /// `FleeSunGoal` for a skeleton without a target. True when the mob spent the tick running
    /// for the shade.
    pub(in crate::game) fn tick_flee_sun(&mut self, id: i32) -> bool {
        let now = self.ticks;
        let m = &self.mobs[&id];
        if let Some(goal) = m.ai.flee_sun {
            let stale = now > goal.last + 1 || now >= goal.until;
            if stale || m.ai.route.nav.is_done() && now > goal.last {
                self.mobs.get_mut(&id).unwrap().ai.flee_sun = None;
                self.stop_navigation(id);
            } else {
                self.mobs.get_mut(&id).unwrap().ai.flee_sun = Some(Goal { last: now, ..goal });
                self.run_to_shade(id, goal.at);
                return true;
            }
        }
        let m = &self.mobs[&id];
        let here = BlockPos::new(
            m.position.x.floor() as i32,
            m.position.y.floor() as i32,
            m.position.z.floor() as i32,
        );
        if m.ai.fire_ticks == 0
            || m.has_helmet()
            || !self.level_bright_outside()
            || !self.sees_sky(here)
        {
            return false;
        }
        // `getHidePos`.
        for _ in 0..10 {
            let d = self.mob_rng(id, |r| {
                [r.below(20) as i32 - 10, r.below(6) as i32 - 3, r.below(20) as i32 - 10]
            });
            let pos = BlockPos::new(here.x + d[0], here.y + d[1], here.z + d[2]);
            if !self.sees_sky(pos) && self.walk_target_value(id, pos) < 0.0 {
                let at = [f64::from(pos.x) + 0.5, f64::from(pos.y), f64::from(pos.z) + 0.5];
                self.mobs.get_mut(&id).unwrap().ai.flee_sun =
                    Some(Goal { at, until: now + GOAL_TICKS, last: now });
                self.run_to_shade(id, at);
                return true;
            }
        }
        false
    }

    fn run_to_shade(&mut self, id: i32, at: [f64; 3]) {
        let goal = Position { x: at[0], y: at[1], z: at[2] };
        let (heading, _) = self.steer_heading_to(id, goal, 1.0, 0, false);
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
        self.walk(
            id,
            super::species::Walk { heading: Some(heading), speed, swim_to: None, climber: false, hop: false },
        );
    }
}

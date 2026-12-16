//! The Game-facing side of the vanilla pathfinder port (see `pathfinder/`): steering a mob
//! towards a goal through its `PathNavigation` and `MoveControl`.
//!
//! Species code calls [`Game::nav_steer`] (or the older [`Game::chase_waypoint`]) once per tick
//! with the point it wants to reach. The call plays the part of the goal's `moveTo` (a new path
//! at most every 4 to 10 ticks, when the goal moved a block or the old path ran out), then
//! ticks the navigation (`followThePath`, stuck detection) and the move control and reports
//! where the mob should head, how, and whether it has to jump.

use composter_data::blocks;
use composter_world::{BlockPos, BlockState};

use super::Mob;
use super::pathfinder::control::{MoveControl, MoveMob, MoveOutput};
use super::pathfinder::evaluator::{EvalKind, Evaluator};
use super::pathfinder::navigation::{NavCtx, Navigation};
use super::pathfinder::path_type::PathType;
use super::pathfinder::profile::{NavKind, NavProfile, PathLevel, PathMob};
use super::pathfinder::profiles::{move_kind, nav_profile};
use super::species::floor_pos;
use crate::game::Game;
use crate::game::phys::Bx;
use crate::session::Position;

/// The saved navigation and move control of one mob.
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct Route {
    pub nav: Navigation,
    pub control: MoveControl,
    /// Where the goal was when the path was made (`MeleeAttackGoal.pathedTargetPos`).
    pathed_goal: Option<[f64; 3]>,
    /// The tick of the next allowed path computation (`ticksUntilNextPathRecalculation`).
    next_recalc: u64,
    /// `Mob.getSpeed()` as the move control last set it.
    speed: f32,
    /// A jump the move control asked for; the next [`Game::walk`] performs it.
    pub(super) jump: bool,
    /// `Mob.setPathfindingMalus` calls made by goals at run time (`FollowOwnerGoal` makes
    /// water free while it runs).
    malus: Vec<(PathType, f32)>,
}

/// What [`Game::nav_steer`] decided for one tick.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
pub(in crate::game) struct Steer {
    /// The point the move control aims at (the next path node, at ground height).
    pub waypoint: Position,
    /// Direction of travel (`atan2(dz, dx)`, radians) after the control's turn limit.
    pub heading: f64,
    /// `JumpControl.jump()` was requested.
    pub jump: bool,
    /// New body yaw and pitch from the control (degrees).
    pub yaw: f32,
    pub pitch: Option<f32>,
    /// What the control wants applied (`speed`, `zza`, `yya`, ...).
    pub output: MoveOutput,
}

/// A read-only view of the world for the pathfinder.
pub(in crate::game) struct GameLevel<'a>(pub &'a Game);

impl PathLevel for GameLevel<'_> {
    fn state(&self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        let (low, high) = self.0.chunks.y_range;
        if y >= high {
            return Some(BlockState::AIR);
        }
        if y < low {
            return None;
        }
        self.0.state_at(BlockPos::new(x, y, z))
    }

    fn collides(&self, region: &Bx) -> bool {
        let mut shapes = Vec::new();
        self.0.gather_collision(region, None, &mut shapes);
        shapes.iter().any(|shape| shape.intersects(region))
    }

    fn min_y(&self) -> i32 {
        self.0.chunks.y_range.0
    }

    fn max_y(&self) -> i32 {
        self.0.chunks.y_range.1 - 1
    }

    fn can_see_sky(&self, x: i32, y: i32, z: i32) -> bool {
        self.0.sees_sky(BlockPos::new(x, y, z))
    }

    fn clear_between(&self, from: [f64; 3], to: [f64; 3], fluids: bool) -> bool {
        if !self.0.clear_line(from, to) {
            return false;
        }
        if fluids {
            let length = ((to[0] - from[0]).powi(2)
                + (to[1] - from[1]).powi(2)
                + (to[2] - from[2]).powi(2))
            .sqrt();
            let steps = (length * 2.0).ceil().max(1.0) as i32;
            for i in 0..=steps {
                let t = f64::from(i) / f64::from(steps);
                let at = BlockPos::new(
                    (from[0] + (to[0] - from[0]) * t).floor() as i32,
                    (from[1] + (to[1] - from[1]) * t).floor() as i32,
                    (from[2] + (to[2] - from[2]) * t).floor() as i32,
                );
                if self.0.state_at(at).and_then(blocks::fluid).is_some() {
                    return false;
                }
            }
        }
        true
    }
}

/// `Attributes.FLYING_SPEED` of the flying species (the attribute table only has the walking
/// speed).
fn flying_speed(name: &str, movement_speed: f32) -> f32 {
    match name {
        "minecraft:bee" | "minecraft:wither" => 0.6,
        "minecraft:parrot" => 0.4,
        "minecraft:allay" => 0.1,
        _ => movement_speed,
    }
}

impl Game {
    /// `GoalUtils.isNotStable` (negated): the mob's navigation accepts the block as a destination.
    pub(in crate::game) fn goal_pos_stable(&self, id: i32, pos: BlockPos) -> bool {
        let Some(mob) = self.mobs.get(&id) else {
            return false;
        };
        // `TurtlePathNavigation.isStableDestination`: while it travels, only water is stable.
        if mob.beh.fauna.turtle.travel.is_some() {
            return self.state_at(pos).is_some_and(|s| composter_data::blocks::name(s) == Some("minecraft:water"));
        }
        let profile = nav_profile(mob.name);
        Navigation::is_stable_destination(&GameLevel(self), profile.kind, [pos.x, pos.y, pos.z])
    }

    /// `GoalUtils.hasMalus`: the mob's malus for the static walk path type of the block is not 0.
    pub(in crate::game) fn goal_pos_has_malus(&self, id: i32, pos: BlockPos) -> bool {
        let Some(mob) = self.mobs.get(&id) else {
            return true;
        };
        let profile = nav_profile(mob.name);
        let pm = self.path_mob(mob, &profile, false);
        let level = GameLevel(self);
        let mut eval = Evaluator::new(&level, pm, EvalKind::Walk);
        let ty = eval.path_type(pos.x, pos.y, pos.z);
        eval.mob.malus(ty) != 0.0
    }

    /// `WalkNodeEvaluator.getPathTypeStatic(mob, pos) == WALKABLE`.
    pub(in crate::game) fn goal_pos_walkable(&self, id: i32, pos: BlockPos) -> bool {
        let Some(mob) = self.mobs.get(&id) else {
            return false;
        };
        let profile = nav_profile(mob.name);
        let pm = self.path_mob(mob, &profile, false);
        let level = GameLevel(self);
        let mut eval = Evaluator::new(&level, pm, EvalKind::Walk);
        eval.path_type(pos.x, pos.y, pos.z) == PathType::Walkable
    }

    /// The pathfinding view of a mob: its size, support, maluses and navigation flags.
    fn path_mob(&self, mob: &Mob, profile: &NavProfile, targeting: bool) -> PathMob {
        let bb = mob.bbox();
        let mut pm = PathMob::new(
            [mob.position.x, mob.position.y, mob.position.z],
            bb.max[0] - bb.min[0],
            bb.max[1] - bb.min[1],
        );
        pm.on_ground = mob.on_ground;
        let feet = self.state_at(floor_pos(mob.position, 0.1));
        pm.in_water = feet.is_some_and(super::species::is_water);
        pm.in_liquid = pm.in_water
            || feet
                .and_then(blocks::fluid)
                .is_some_and(|f| f.kind == blocks::FluidKind::Lava);
        pm.max_up_step = profile.max_up_step;
        pm.max_fall_distance = self.max_fall_distance(mob, targeting);
        for &(ty, cost) in profile.maluses {
            pm.set_malus(ty, cost);
        }
        for &(ty, cost) in &mob.ai.route.malus {
            pm.set_malus(ty, cost);
        }
        // `Zombie.setCanBreakDoors` is what lets a zombie path through closed doors.
        pm.can_open_doors = if super::behaviors::is_zombie_kind(mob.name) {
            mob.ai.can_break_doors
        } else {
            profile.can_open_doors
        };
        pm.can_pass_doors = profile.can_pass_doors;
        pm.can_float = profile.can_float
            && !matches!(
                profile.kind,
                NavKind::WaterBound { .. } | NavKind::Amphibious { .. }
            );
        pm.can_walk_over_fences = profile.can_walk_over_fences;
        pm
    }

    /// `Mob.getMaxFallDistance`: 3 without a target; with one the mob risks the health it can
    /// spare above a third of its maximum (less 4 per difficulty step below hard).
    fn max_fall_distance(&self, mob: &Mob, targeting: bool) -> i32 {
        if !targeting {
            return 3;
        }
        let mut sacrifice =
            (mob.health - mob.attributes.health * 0.33) as i32 - (3 - self.difficulty_id()) * 4;
        if sacrifice < 0 {
            sacrifice = 0;
        }
        sacrifice + 3
    }

    /// The path type a body of the given size would have at the cell for the species (for
    /// callers that ask "can this mob stand there").
    pub(in crate::game) fn path_type_for(&self, name: &str, pos: [i32; 3]) -> PathType {
        let profile = nav_profile(name);
        let mut pm = PathMob::new([f64::from(pos[0]) + 0.5, f64::from(pos[1]), f64::from(pos[2]) + 0.5], 0.6, 1.95);
        for &(ty, cost) in profile.maluses {
            pm.set_malus(ty, cost);
        }
        let level = GameLevel(self);
        let mut eval = Evaluator::new(&level, pm, EvalKind::Walk);
        eval.type_of_mob(pos[0], pos[1], pos[2])
    }

    /// A cell where a land mob stands: free feet and head and a floor it can stand on.
    pub(super) fn standable(&self, x: i32, y: i32, z: i32) -> bool {
        matches!(
            self.path_type_for("minecraft:zombie", [x, y, z]),
            PathType::Walkable
                | PathType::WaterBorder
                | PathType::DamageCautious
                | PathType::Rail
                | PathType::Cocoa
        )
    }

    /// Steers the mob towards `goal`: one tick of `moveTo(goal, speed_modifier)` followed by
    /// the navigation and move control ticks. `reach` is the `reachRange` of the path (1 for a
    /// melee chase), `targeting` tells that the mob has an attack target (it then accepts longer
    /// falls). `None` when there is no path: the caller walks straight at the goal or idles.
    pub(in crate::game) fn nav_steer(
        &mut self,
        id: i32,
        goal: Position,
        speed_modifier: f64,
        reach: i32,
        targeting: bool,
    ) -> Option<Steer> {
        // `nextInt(7)` spread of the re-path delay, from a hash of the mob and tick so the
        // world's random sequence stays untouched.
        let jitter = (u64::from(id as u32).wrapping_mul(0x9E37_79B9) ^ self.ticks.wrapping_mul(0x85EB_CA6B))
            .rotate_left(13)
            % 7;
        let mob = self.mobs.get(&id)?;
        let mut profile = nav_profile(mob.name);
        // `RestrictSunGoal` -> `GroundPathNavigation.setAvoidSun`.
        profile.avoid_sun = self.avoids_sun(id);
        let pm = self.path_mob(mob, &profile, targeting);
        let movement_speed = mob.attributes.speed;
        let move_mob = MoveMob {
            position: pm.position,
            yaw: mob.rotation.yaw,
            pitch: mob.rotation.pitch,
            width: pm.width,
            max_up_step: pm.max_up_step,
            movement_speed,
            flying_speed: flying_speed(mob.name, movement_speed),
            on_ground: mob.on_ground,
            in_water: pm.in_water,
            in_liquid: pm.in_liquid,
            navigation_done: false,
        };
        let kind = move_kind(mob.name);
        let name = mob.name;
        let mut route = std::mem::take(&mut self.mobs.get_mut(&id)?.ai.route);
        let ticks = self.ticks;
        let goal_block = [
            goal.x.floor() as i32,
            goal.y.floor() as i32,
            goal.z.floor() as i32,
        ];
        let steer = {
            let level = GameLevel(self);
            let ctx = NavCtx {
                level: &level,
                mob: &pm,
                profile: &profile,
                speed: route.speed,
                game_time: ticks as i64,
                passenger: false,
            };
            let moved = route.pathed_goal.is_none_or(|g| {
                (g[0] - goal.x).powi(2) + (g[1] - goal.y).powi(2) + (g[2] - goal.z).powi(2) >= 1.0
            });
            if ticks >= route.next_recalc && (route.nav.is_done() || moved) {
                route.next_recalc = ticks + 4 + jitter;
                let started = route
                    .nav
                    .move_to_entity(&ctx, goal_block, reach, speed_modifier);
                route.pathed_goal = Some([goal.x, goal.y, goal.z]);
                if !started {
                    route.next_recalc += 15;
                }
            }
            let wanted = route.nav.tick(&ctx);
            match wanted {
                Some(wanted) => {
                    route.control.set_wanted_position(
                        wanted.pos[0],
                        wanted.pos[1],
                        wanted.pos[2],
                        wanted.speed_modifier,
                    );
                    let mut mm = move_mob;
                    mm.navigation_done = route.nav.is_done();
                    let eval_kind = Navigation::finder(&profile).kind;
                    let mut walkable = |x: i32, y: i32, z: i32| {
                        Evaluator::new(&level, pm.clone(), eval_kind).path_type(x, y, z)
                            == PathType::Walkable
                    };
                    let out = route.control.tick(kind, &mm, &level, &mut walkable);
                    route.speed = out.speed;
                    route.jump = out.jump;
                    let yaw = out.yaw.unwrap_or(mm.yaw);
                    Some(Steer {
                        waypoint: Position {
                            x: wanted.pos[0],
                            y: wanted.pos[1],
                            z: wanted.pos[2],
                        },
                        heading: f64::from(yaw + 90.0).to_radians(),
                        jump: out.jump,
                        yaw,
                        pitch: out.pitch,
                        output: out,
                    })
                }
                None => None,
            }
        };
        let _ = name;
        if steer.is_none() {
            route.jump = false;
        }
        self.mobs.get_mut(&id)?.ai.route = route;
        steer
    }

    /// A path from the mob to `goal` computed with a fresh navigation (nothing is stored): what
    /// `PathNavigation.createPath(goal, reach)` returns for the mob right now.
    #[allow(dead_code)]
    pub(in crate::game) fn plan_path(
        &self,
        id: i32,
        goal: [i32; 3],
        reach: i32,
    ) -> Option<super::pathfinder::node::Path> {
        let mob = self.mobs.get(&id)?;
        let profile = nav_profile(mob.name);
        let pm = self.path_mob(mob, &profile, true);
        let level = GameLevel(self);
        let ctx = NavCtx {
            level: &level,
            mob: &pm,
            profile: &profile,
            speed: 0.0,
            game_time: self.ticks as i64,
            passenger: false,
        };
        Navigation::default().create_path_block(&ctx, goal, reach)
    }

    /// `Mob.setPathfindingMalus` for the length of a goal: `Some(cost)` overrides the species
    /// value, `None` restores it.
    pub(in crate::game) fn set_path_malus(&mut self, id: i32, ty: PathType, cost: Option<f32>) {
        if let Some(mob) = self.mobs.get_mut(&id) {
            let list = &mut mob.ai.route.malus;
            list.retain(|(t, _)| *t != ty);
            if let Some(cost) = cost {
                list.push((ty, cost));
            }
        }
    }

    /// Cancels the mob's path (`PathNavigation.stop`).
    pub(in crate::game) fn stop_navigation(&mut self, id: i32) {
        if let Some(mob) = self.mobs.get_mut(&id) {
            mob.ai.route.nav.stop();
            mob.ai.route.control.set_wait();
            mob.ai.route.pathed_goal = None;
        }
    }

    /// The next point a chasing mob should walk to on its way to `goal`, and whether it has to
    /// jump to reach it; `None` when no path is known and the mob should walk straight at the
    /// goal. `range` is the follow range of the chase (kept for callers; the path length comes
    /// from the species profile).
    pub(super) fn chase_waypoint(
        &mut self,
        id: i32,
        goal: Position,
        range: f64,
    ) -> Option<(Position, bool)> {
        let _ = range;
        self.nav_steer(id, goal, 1.0, 1, true)
            .map(|steer| (steer.waypoint, steer.jump))
    }

    /// The point a free flier or swimmer should head for on the way to `goal`: the next node of
    /// its flying or water-bound path, or `goal` itself when its species has no such navigation
    /// (ghasts, phantoms, vexes steer without a path) or no path exists.
    pub(in crate::game) fn navigated_goal(&mut self, id: i32, goal: [f64; 3]) -> [f64; 3] {
        let Some(mob) = self.mobs.get(&id) else {
            return goal;
        };
        if !matches!(
            nav_profile(mob.name).kind,
            NavKind::Flying | NavKind::WaterBound { .. }
        ) {
            return goal;
        }
        let at = Position {
            x: goal[0],
            y: goal[1],
            z: goal[2],
        };
        match self.nav_steer(id, at, 1.0, 1, true) {
            Some(steer) => [steer.waypoint.x, steer.waypoint.y, steer.waypoint.z],
            None => goal,
        }
    }

    /// Like [`Game::nav_steer`], then turns the result into the heading and jump the ground
    /// walkers use: the direction the move control wants, or straight at the goal when no path
    /// exists.
    pub(in crate::game) fn steer_heading(
        &mut self,
        id: i32,
        goal: Position,
        speed_modifier: f64,
        targeting: bool,
    ) -> (f64, bool) {
        self.steer_heading_to(id, goal, speed_modifier, 1, targeting)
    }

    /// [`Game::steer_heading`] with an explicit `reachRange`: 0 walks onto the goal cell
    /// (`moveTo(x, y, z)`), 1 stops next to it (`moveTo(entity)`).
    pub(in crate::game) fn steer_heading_to(
        &mut self,
        id: i32,
        goal: Position,
        speed_modifier: f64,
        reach: i32,
        targeting: bool,
    ) -> (f64, bool) {
        let position = match self.mobs.get(&id) {
            Some(mob) => mob.position,
            None => return (0.0, false),
        };
        match self.nav_steer(id, goal, speed_modifier, reach, targeting) {
            // A waypoint straight above or below the mob gives no horizontal direction (the
            // game moves swimmers vertically on its own): keep heading for the goal.
            Some(steer)
                if (steer.waypoint.x - position.x).hypot(steer.waypoint.z - position.z) < 0.3
                    && (steer.waypoint.y - position.y).abs() > 0.5 =>
            {
                ((goal.z - position.z).atan2(goal.x - position.x), steer.jump)
            }
            Some(steer) => (steer.heading, steer.jump),
            None => ((goal.z - position.z).atan2(goal.x - position.x), false),
        }
    }
}

impl Mob {
    /// Forget the route (the mob lost its target).
    pub(super) fn clear_route(&mut self) {
        self.ai.route.jump = false;
        self.ai.route.nav.stop();
        self.ai.route.control.set_wait();
        self.ai.route.pathed_goal = None;
    }
}

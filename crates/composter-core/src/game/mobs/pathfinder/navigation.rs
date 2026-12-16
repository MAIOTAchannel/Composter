//! `PathNavigation` and its subclasses (`GroundPathNavigation`, `WaterBoundPathNavigation`,
//! `AmphibiousPathNavigation`, `FlyingPathNavigation`, `WallClimberNavigation`): path creation,
//! following, stuck detection and recomputation.

use composter_data::{blocks, tags};

use super::evaluator::{EvalKind, static_floor_level};
use super::finder::PathFinder;
use super::node::{Path, PathNode};
use super::path_type::PathType;
use super::profile::{NavKind, NavProfile, PathLevel, PathMob};

/// `PathNavigation.MAX_TIME_RECOMPUTE`.
const MAX_TIME_RECOMPUTE: i64 = 20;
/// `PathNavigation.STUCK_CHECK_INTERVAL`.
const STUCK_CHECK_INTERVAL: i64 = 100;
/// `PathNavigation.STUCK_THRESHOLD_DISTANCE_FACTOR`.
const STUCK_THRESHOLD_DISTANCE_FACTOR: f32 = 0.25;

/// What a navigation sees of the mob and the world during one call.
pub(in crate::game) struct NavCtx<'a> {
    pub level: &'a dyn PathLevel,
    pub mob: &'a PathMob,
    pub profile: &'a NavProfile,
    /// `Mob.getSpeed()`: the speed the move control last set (`speedModifier * MOVEMENT_SPEED`).
    pub speed: f32,
    /// `Level.getGameTime`.
    pub game_time: i64,
    pub passenger: bool,
}

/// What the navigation asks the move control for (`MoveControl.setWantedPosition`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::game) struct Wanted {
    pub pos: [f64; 3],
    pub speed_modifier: f64,
}

/// The state of one mob's navigation.
#[derive(Clone, Debug)]
pub(in crate::game) struct Navigation {
    pub path: Option<Path>,
    pub speed_modifier: f64,
    tick: i64,
    last_stuck_check: i64,
    last_stuck_check_pos: [f64; 3],
    timeout_cached_node: [i32; 3],
    timeout_timer: i64,
    last_timeout_check: i64,
    timeout_limit: f64,
    pub max_distance_to_waypoint: f32,
    has_delayed_recomputation: bool,
    time_last_recompute: i64,
    target_pos: Option<[i32; 3]>,
    reach_range: i32,
    pub max_visited_nodes_multiplier: f32,
    is_stuck: bool,
    /// `WallClimberNavigation.pathToPosition`.
    path_to_position: Option<[i32; 3]>,
    /// `GroundPathNavigation.canPathToTargetsBelowSurface`.
    pub can_path_to_targets_below_surface: bool,
}

impl Default for Navigation {
    fn default() -> Self {
        Navigation {
            path: None,
            speed_modifier: 0.0,
            tick: 0,
            last_stuck_check: 0,
            last_stuck_check_pos: [0.0; 3],
            timeout_cached_node: [0; 3],
            timeout_timer: 0,
            last_timeout_check: 0,
            timeout_limit: 0.0,
            max_distance_to_waypoint: 0.5,
            has_delayed_recomputation: false,
            time_last_recompute: 0,
            target_pos: None,
            reach_range: 0,
            max_visited_nodes_multiplier: 1.0,
            is_stuck: false,
            path_to_position: None,
            can_path_to_targets_below_surface: false,
        }
    }
}

impl Navigation {
    /// `PathNavigation.getMaxPathLength`.
    fn max_path_length(profile: &NavProfile) -> f32 {
        profile
            .follow_range
            .max(profile.required_path_length.unwrap_or(16.0))
    }

    /// The pathfinder a profile creates: `floor(FOLLOW_RANGE * 16)` visited nodes, or
    /// `floor(maxPathLength * 16)` once the species set a required path length.
    pub(in crate::game) fn finder(profile: &NavProfile) -> PathFinder {
        let eval = match profile.kind {
            NavKind::Ground | NavKind::WallClimber => EvalKind::Walk,
            NavKind::WaterBound { breaching } => EvalKind::Swim {
                allow_breaching: breaching,
            },
            NavKind::Amphibious { prefers_shallow } => EvalKind::Amphibious { prefers_shallow },
            NavKind::Flying => EvalKind::Fly,
        };
        let length = match profile.required_path_length {
            Some(_) => Self::max_path_length(profile),
            None => profile.follow_range,
        };
        let mut finder = PathFinder::new(eval, (length * 16.0).floor() as i32);
        finder.horizontal_distance = profile.horizontal_distance;
        finder
    }

    pub(in crate::game) fn is_done(&self) -> bool {
        self.path.as_ref().is_none_or(Path::is_done)
    }

    /// The node the mob is currently walking or swimming to, as a cell, while a path runs.
    pub(in crate::game) fn current_waypoint(&self) -> Option<[i32; 3]> {
        let path = self.path.as_ref().filter(|p| !p.is_done())?;
        let node = path.next_node();
        Some([node.x, node.y, node.z])
    }

    pub(in crate::game) fn is_in_progress(&self) -> bool {
        !self.is_done()
    }

    pub(in crate::game) fn is_stuck(&self) -> bool {
        self.is_stuck
    }

    pub(in crate::game) fn stop(&mut self) {
        self.path = None;
    }

    pub(in crate::game) fn target_pos(&self) -> Option<[i32; 3]> {
        self.target_pos
    }

    pub(in crate::game) fn set_speed_modifier(&mut self, speed: f64) {
        self.speed_modifier = speed;
    }

    fn can_update_path(ctx: &NavCtx) -> bool {
        match ctx.profile.kind {
            NavKind::Ground | NavKind::WallClimber => {
                ctx.mob.on_ground || ctx.mob.in_liquid || ctx.passenger
            }
            NavKind::WaterBound { breaching } => breaching || ctx.mob.in_liquid,
            NavKind::Amphibious { .. } => true,
            NavKind::Flying => {
                (ctx.profile.can_float && ctx.mob.in_liquid) || !ctx.passenger
            }
        }
    }

    /// `getSurfaceY` of the ground navigation.
    fn surface_y(ctx: &NavCtx) -> f64 {
        if ctx.mob.in_water && ctx.profile.can_float {
            let [x, mut y, z] = ctx.mob.block_pos();
            let mut steps = 0;
            while ctx
                .level
                .state(x, y, z)
                .and_then(blocks::fluid)
                .is_some_and(|f| f.kind == blocks::FluidKind::Water)
            {
                y += 1;
                steps += 1;
                if steps > 16 {
                    return f64::from(ctx.mob.block_pos()[1]);
                }
            }
            f64::from(y)
        } else {
            (ctx.mob.position[1] + 0.5).floor()
        }
    }

    /// `getTempMobPos`.
    fn temp_mob_pos(ctx: &NavCtx) -> [f64; 3] {
        let p = ctx.mob.position;
        match ctx.profile.kind {
            NavKind::Ground | NavKind::WallClimber => [p[0], Self::surface_y(ctx), p[2]],
            NavKind::WaterBound { .. } | NavKind::Amphibious { .. } => {
                [p[0], p[1] + ctx.mob.height * 0.5, p[2]]
            }
            NavKind::Flying => p,
        }
    }

    // --- path creation ------------------------------------------------------------------

    /// `PathNavigation.recomputePath`.
    pub(in crate::game) fn recompute_path(&mut self, ctx: &NavCtx) {
        if ctx.game_time - self.time_last_recompute <= MAX_TIME_RECOMPUTE
            || !Self::can_update_path(ctx)
        {
            self.has_delayed_recomputation = true;
        } else if let Some(target) = self.target_pos {
            self.path = None;
            self.path = self.create_path_block(ctx, target, self.reach_range);
            self.time_last_recompute = ctx.game_time;
            self.has_delayed_recomputation = false;
        }
    }

    /// `createPath(BlockPos, reachRange)` (ground navigations first move the goal to the
    /// surface, a wall climber also remembers it).
    pub(in crate::game) fn create_path_block(
        &mut self,
        ctx: &NavCtx,
        pos: [i32; 3],
        reach_range: i32,
    ) -> Option<Path> {
        if ctx.profile.kind == NavKind::WallClimber {
            self.path_to_position = Some(pos);
        }
        let mut pos = pos;
        if matches!(ctx.profile.kind, NavKind::Ground | NavKind::WallClimber) {
            ctx.level.state(pos[0], pos[1], pos[2])?;
            if !self.can_path_to_targets_below_surface {
                pos = Self::find_surface_position(ctx.level, pos);
            }
        }
        self.create_path_set(ctx, &[pos], 8, false, reach_range, Self::max_path_length(ctx.profile))
    }

    /// `createPath(BlockPos, reachRange, maxPathLength)`.
    pub(in crate::game) fn create_path_block_length(
        &mut self,
        ctx: &NavCtx,
        pos: [i32; 3],
        reach_range: i32,
        max_path_length: f32,
    ) -> Option<Path> {
        self.create_path_set(ctx, &[pos], 8, false, reach_range, max_path_length)
    }

    /// `createPath(Entity, reachRange)`: ground and flying navigations path to the entity's
    /// block, the others aim one block above it with a larger region.
    pub(in crate::game) fn create_path_entity(
        &mut self,
        ctx: &NavCtx,
        target: [i32; 3],
        reach_range: i32,
    ) -> Option<Path> {
        match ctx.profile.kind {
            NavKind::Ground | NavKind::WallClimber | NavKind::Flying => {
                self.create_path_block(ctx, target, reach_range)
            }
            _ => self.create_path_set(
                ctx,
                &[target],
                16,
                true,
                reach_range,
                Self::max_path_length(ctx.profile),
            ),
        }
    }

    /// `GroundPathNavigation.findSurfacePosition`.
    fn find_surface_position(level: &dyn PathLevel, pos: [i32; 3]) -> [i32; 3] {
        let state = |x: i32, y: i32, z: i32| level.state(x, y, z);
        let is_air = |x: i32, y: i32, z: i32| state(x, y, z).is_none_or(blocks::is_air);
        let [x, mut y, z] = pos;
        let mut pos = pos;
        if is_air(x, y, z) {
            let mut column = y - 1;
            while column >= level.min_y() && is_air(x, column, z) {
                column -= 1;
            }
            if column >= level.min_y() {
                return [x, column + 1, z];
            }
            column = y + 1;
            while column <= level.max_y() && is_air(x, column, z) {
                column += 1;
            }
            pos = [x, column, z];
            y = column;
        }
        if !state(x, y, z).is_some_and(blocks::is_solid) {
            return pos;
        }
        let mut column = y + 1;
        while column <= level.max_y() && state(x, column, z).is_some_and(blocks::is_solid) {
            column += 1;
        }
        [x, column, z]
    }

    fn create_path_set(
        &mut self,
        ctx: &NavCtx,
        targets: &[[i32; 3]],
        radius_offset: i32,
        above: bool,
        reach_range: i32,
        max_path_length: f32,
    ) -> Option<Path> {
        let _ = (radius_offset, above);
        if targets.is_empty() {
            return None;
        }
        if ctx.mob.position[1] < f64::from(ctx.level.min_y()) {
            return None;
        }
        if !Self::can_update_path(ctx) {
            return None;
        }
        if let Some(path) = &self.path
            && !path.is_done()
            && self.target_pos.is_some_and(|t| targets.contains(&t))
        {
            return Some(path.clone());
        }
        // `above`: the search starts one block higher for entity targets of the generic
        // navigation. The region it would clamp is not modelled; the path length limits the
        // search the same way.
        let finder = Self::finder(ctx.profile);
        let path = finder.find_path(
            ctx.level,
            ctx.mob,
            targets,
            max_path_length,
            reach_range,
            self.max_visited_nodes_multiplier,
        );
        if let Some(path) = &path {
            self.target_pos = Some(path.target());
            self.reach_range = reach_range;
            self.reset_stuck_timeout();
        }
        path
    }

    // --- moveTo ------------------------------------------------------------------------

    /// `moveTo(x, y, z, speed)`.
    pub(in crate::game) fn move_to_pos(
        &mut self,
        ctx: &NavCtx,
        pos: [i32; 3],
        reach_range: i32,
        speed: f64,
    ) -> bool {
        let path = self.create_path_block(ctx, pos, reach_range);
        self.move_to_path(ctx, path, speed)
    }

    /// `moveTo(Entity, reachRange, speed)`.
    pub(in crate::game) fn move_to_entity(
        &mut self,
        ctx: &NavCtx,
        target: [i32; 3],
        reach_range: i32,
        speed: f64,
    ) -> bool {
        if ctx.profile.kind == NavKind::WallClimber {
            // `WallClimberNavigation.moveTo(Entity, speed)`.
            let path = self.create_path_entity(ctx, target, 0);
            if path.is_some() {
                return self.move_to_path(ctx, path, speed);
            }
            self.path_to_position = Some(target);
            self.speed_modifier = speed;
            return true;
        }
        let path = self.create_path_entity(ctx, target, reach_range);
        path.is_some() && self.move_to_path(ctx, path, speed)
    }

    /// `moveTo(Path, speed)`.
    pub(in crate::game) fn move_to_path(
        &mut self,
        ctx: &NavCtx,
        new_path: Option<Path>,
        speed: f64,
    ) -> bool {
        let Some(new_path) = new_path else {
            self.path = None;
            return false;
        };
        if !self.path.as_ref().is_some_and(|p| new_path.same_as(p)) {
            self.path = Some(new_path);
        }
        if self.is_done() {
            return false;
        }
        self.trim_path(ctx);
        if self.path.as_ref().is_none_or(|p| p.node_count() == 0) {
            return false;
        }
        self.speed_modifier = speed;
        self.last_stuck_check = self.tick;
        self.last_stuck_check_pos = Self::temp_mob_pos(ctx);
        true
    }

    /// `trimPath` (`PathNavigation`: cauldrons; `GroundPathNavigation`: avoid sun).
    fn trim_path(&mut self, ctx: &NavCtx) {
        let Some(path) = self.path.as_mut() else {
            return;
        };
        for i in 0..path.node_count() {
            let node = *path.node(i);
            let next = (i + 1 < path.node_count()).then(|| *path.node(i + 1));
            let state = ctx.level.state(node.x, node.y, node.z);
            if state.is_some_and(|s| tags::block_has_tag(s, "minecraft:cauldrons")) {
                path.replace_node(i, PathNode { y: node.y + 1, ..node });
                if let Some(next) = next
                    && node.y >= next.y
                {
                    path.replace_node(
                        i + 1,
                        PathNode {
                            x: next.x,
                            y: node.y + 1,
                            z: next.z,
                            ty: node.ty,
                        },
                    );
                }
            }
        }
        if ctx.profile.avoid_sun && matches!(ctx.profile.kind, NavKind::Ground | NavKind::WallClimber)
        {
            let p = ctx.mob.position;
            if ctx
                .level
                .can_see_sky(p[0].floor() as i32, (p[1] + 0.5).floor() as i32, p[2].floor() as i32)
            {
                return;
            }
            for i in 0..path.node_count() {
                let node = *path.node(i);
                if ctx.level.can_see_sky(node.x, node.y, node.z) {
                    path.truncate_nodes(i);
                    return;
                }
            }
        }
    }

    // --- tick ---------------------------------------------------------------------------

    /// `PathNavigation.tick`: follows the path and returns what the move control should aim at.
    pub(in crate::game) fn tick(&mut self, ctx: &NavCtx) -> Option<Wanted> {
        self.tick += 1;
        if self.has_delayed_recomputation {
            self.recompute_path(ctx);
        }
        let width = ctx.mob.width;
        if self.is_done() {
            return self.wall_climber_pull(ctx);
        }
        if Self::can_update_path(ctx) {
            self.follow_the_path(ctx);
        } else if let Some(path) = self.path.as_mut()
            && !path.is_done()
        {
            let pos = path.next_entity_pos(width);
            if ctx.profile.kind == NavKind::Flying {
                let block = ctx.mob.block_pos();
                if block[0] == pos[0].floor() as i32
                    && block[1] == pos[1].floor() as i32
                    && block[2] == pos[2].floor() as i32
                {
                    path.advance();
                }
            } else {
                let mob_pos = Self::temp_mob_pos(ctx);
                if mob_pos[1] > pos[1]
                    && !ctx.mob.on_ground
                    && mob_pos[0].floor() == pos[0].floor()
                    && mob_pos[2].floor() == pos[2].floor()
                {
                    path.advance();
                }
            }
        }
        if self.is_done() {
            return None;
        }
        let path = self.path.as_ref()?;
        let target = path.next_entity_pos(width);
        let y = match ctx.profile.kind {
            NavKind::Ground | NavKind::WallClimber => Self::ground_y(ctx, target),
            _ => target[1],
        };
        Some(Wanted {
            pos: [target[0], y, target[2]],
            speed_modifier: self.speed_modifier,
        })
    }

    /// `PathNavigation.getGroundY`.
    fn ground_y(ctx: &NavCtx, target: [f64; 3]) -> f64 {
        let [x, y, z] = [
            target[0].floor() as i32,
            target[1].floor() as i32,
            target[2].floor() as i32,
        ];
        if ctx.level.state(x, y - 1, z).is_none_or(blocks::is_air) {
            target[1]
        } else {
            static_floor_level(ctx.level, x, y, z)
        }
    }

    /// `WallClimberNavigation.tick` once the path is done: walk straight at the goal.
    fn wall_climber_pull(&mut self, ctx: &NavCtx) -> Option<Wanted> {
        if ctx.profile.kind != NavKind::WallClimber {
            return None;
        }
        let goal = self.path_to_position?;
        let p = ctx.mob.position;
        let width = ctx.mob.width;
        let closer = |center: [f64; 3]| {
            // `BlockPos.closerToCenterThan(position, distance)`.
            let (dx, dy, dz) = (
                f64::from(goal[0]) + 0.5 - center[0],
                f64::from(goal[1]) + 0.5 - center[1],
                f64::from(goal[2]) + 0.5 - center[2],
            );
            dx * dx + dy * dy + dz * dz < width * width
        };
        let above_closer = p[1] > f64::from(goal[1]) && {
            let (dx, dy, dz) = (
                f64::from(goal[0]) + 0.5 - p[0],
                p[1].floor() + 0.5 - p[1],
                f64::from(goal[2]) + 0.5 - p[2],
            );
            dx * dx + dy * dy + dz * dz < width * width
        };
        if !closer(p) && !above_closer {
            Some(Wanted {
                pos: [f64::from(goal[0]), f64::from(goal[1]), f64::from(goal[2])],
                speed_modifier: self.speed_modifier,
            })
        } else {
            self.path_to_position = None;
            None
        }
    }

    fn max_vertical_distance_to_waypoint(kind: NavKind) -> f32 {
        if matches!(kind, NavKind::WaterBound { .. }) {
            0.5
        } else {
            1.0
        }
    }

    /// `PathNavigation.followThePath`.
    fn follow_the_path(&mut self, ctx: &NavCtx) {
        let mob_pos = Self::temp_mob_pos(ctx);
        let width = ctx.mob.width as f32;
        self.max_distance_to_waypoint = if width > 0.75 {
            width / 2.0
        } else {
            0.75 - width / 2.0
        };
        let Some(path) = self.path.as_ref() else {
            return;
        };
        let node = *path.next_node();
        let x_distance = (ctx.mob.position[0] - (f64::from(node.x) + 0.5)).abs();
        let y_distance = (ctx.mob.position[1] - f64::from(node.y)).abs();
        let z_distance = (ctx.mob.position[2] - (f64::from(node.z) + 0.5)).abs();
        let max = f64::from(self.max_distance_to_waypoint);
        let close = x_distance < max
            && z_distance < max
            && y_distance < f64::from(Self::max_vertical_distance_to_waypoint(ctx.profile.kind));
        if (close
            || (Self::can_cut_corner(node.ty) && self.should_target_next_node_in_direction(ctx, mob_pos)))
            && let Some(path) = self.path.as_mut()
        {
            path.advance();
        }
        self.do_stuck_detection(ctx, mob_pos);
    }

    fn should_target_next_node_in_direction(&self, ctx: &NavCtx, mob_pos: [f64; 3]) -> bool {
        let Some(path) = self.path.as_ref() else {
            return false;
        };
        if path.next_index() + 1 >= path.node_count() {
            return false;
        }
        let bottom_center = |n: &PathNode| {
            [f64::from(n.x) + 0.5, f64::from(n.y), f64::from(n.z) + 0.5]
        };
        let current = bottom_center(path.next_node());
        let dist_sqr = |a: [f64; 3], b: [f64; 3]| {
            (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
        };
        if dist_sqr(mob_pos, current) >= 4.0 {
            return false;
        }
        if Self::can_move_directly(ctx, mob_pos, path.next_entity_pos(ctx.mob.width)) {
            return true;
        }
        let next = bottom_center(path.node(path.next_index() + 1));
        let to_current = [
            current[0] - mob_pos[0],
            current[1] - mob_pos[1],
            current[2] - mob_pos[2],
        ];
        let to_next = [
            next[0] - mob_pos[0],
            next[1] - mob_pos[1],
            next[2] - mob_pos[2],
        ];
        let len = |v: [f64; 3]| v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
        let (to_current_sqr, to_next_sqr) = (len(to_current), len(to_next));
        let closer_to_next = to_next_sqr < to_current_sqr;
        let within_current = to_current_sqr < 0.5;
        if !closer_to_next && !within_current {
            return false;
        }
        let normalize = |v: [f64; 3]| {
            let l = len(v).sqrt();
            if l < 1.0e-5 {
                [0.0; 3]
            } else {
                [v[0] / l, v[1] / l, v[2] / l]
            }
        };
        let (a, b) = (normalize(to_current), normalize(to_next));
        b[0] * a[0] + b[1] * a[1] + b[2] * a[2] < 0.0
    }

    /// `canMoveDirectly` of the subclasses.
    fn can_move_directly(ctx: &NavCtx, start: [f64; 3], stop: [f64; 3]) -> bool {
        let clear = |fluids: bool| {
            let to = [stop[0], stop[1] + ctx.mob.height * 0.5, stop[2]];
            ctx.level.clear_between(start, to, fluids)
        };
        match ctx.profile.kind {
            NavKind::Ground | NavKind::WallClimber => false,
            NavKind::WaterBound { .. } => clear(false),
            NavKind::Amphibious { .. } => ctx.mob.in_liquid && clear(false),
            NavKind::Flying => clear(true),
        }
    }

    /// `canCutCorner`.
    pub(in crate::game) fn can_cut_corner(ty: PathType) -> bool {
        ty != PathType::FireInNeighbor
            && ty != PathType::DamagingInNeighbor
            && ty != PathType::WalkableDoor
    }

    /// `PathNavigation.doStuckDetection`.
    fn do_stuck_detection(&mut self, ctx: &NavCtx, mob_pos: [f64; 3]) {
        if self.tick - self.last_stuck_check > STUCK_CHECK_INTERVAL {
            let effective = if ctx.speed >= 1.0 {
                ctx.speed
            } else {
                ctx.speed * ctx.speed
            };
            let threshold = effective * STUCK_CHECK_INTERVAL as f32 * STUCK_THRESHOLD_DISTANCE_FACTOR;
            let moved = (mob_pos[0] - self.last_stuck_check_pos[0]).powi(2)
                + (mob_pos[1] - self.last_stuck_check_pos[1]).powi(2)
                + (mob_pos[2] - self.last_stuck_check_pos[2]).powi(2);
            if moved < f64::from(threshold * threshold) {
                self.is_stuck = true;
                self.stop();
            } else {
                self.is_stuck = false;
            }
            self.last_stuck_check = self.tick;
            self.last_stuck_check_pos = mob_pos;
        }
        let Some(path) = self.path.as_ref() else {
            return;
        };
        if path.is_done() {
            return;
        }
        let pos = path.next_node().pos();
        let time = ctx.game_time;
        if pos == self.timeout_cached_node {
            self.timeout_timer += time - self.last_timeout_check;
        } else {
            self.timeout_cached_node = pos;
            let target = [f64::from(pos[0]) + 0.5, f64::from(pos[1]), f64::from(pos[2]) + 0.5];
            let dist = ((mob_pos[0] - target[0]).powi(2)
                + (mob_pos[1] - target[1]).powi(2)
                + (mob_pos[2] - target[2]).powi(2))
            .sqrt();
            self.timeout_limit = if ctx.speed > 0.0 {
                dist / f64::from(ctx.speed) * 20.0
            } else {
                0.0
            };
        }
        if self.timeout_limit > 0.0 && self.timeout_timer as f64 > self.timeout_limit * 3.0 {
            self.reset_stuck_timeout();
            self.stop();
        }
        self.last_timeout_check = time;
    }

    fn reset_stuck_timeout(&mut self) {
        self.timeout_cached_node = [0; 3];
        self.timeout_timer = 0;
        self.timeout_limit = 0.0;
        self.is_stuck = false;
    }

    /// `PathNavigation.shouldRecomputePath(pos)`: whether a block change at `pos` lies on the
    /// stretch of the path still ahead.
    pub(in crate::game) fn should_recompute_path(&self, ctx: &NavCtx, pos: [i32; 3]) -> bool {
        if self.has_delayed_recomputation {
            return false;
        }
        let Some(path) = self.path.as_ref() else {
            return false;
        };
        if path.is_done() || path.node_count() == 0 {
            return false;
        }
        let Some(end) = path.end_node() else {
            return false;
        };
        let middle = [
            (f64::from(end.x) + ctx.mob.position[0]) / 2.0,
            (f64::from(end.y) + ctx.mob.position[1]) / 2.0,
            (f64::from(end.z) + ctx.mob.position[2]) / 2.0,
        ];
        let distance = (path.node_count() - path.next_index()) as f64;
        let (dx, dy, dz) = (
            f64::from(pos[0]) + 0.5 - middle[0],
            f64::from(pos[1]) + 0.5 - middle[1],
            f64::from(pos[2]) + 0.5 - middle[2],
        );
        dx * dx + dy * dy + dz * dz < distance * distance
    }

    /// `isStableDestination`.
    pub(in crate::game) fn is_stable_destination(
        level: &dyn PathLevel,
        kind: NavKind,
        pos: [i32; 3],
    ) -> bool {
        let state = |x, y, z| level.state(x, y, z);
        match kind {
            NavKind::Ground | NavKind::WallClimber => state(pos[0], pos[1] - 1, pos[2])
                .is_some_and(blocks::is_solid_full_cube),
            NavKind::Amphibious { .. } => {
                state(pos[0], pos[1] - 1, pos[2]).is_some_and(|s| !blocks::is_air(s))
            }
            NavKind::WaterBound { .. } => {
                !state(pos[0], pos[1], pos[2]).is_some_and(blocks::is_solid_full_cube)
            }
            NavKind::Flying => state(pos[0], pos[1], pos[2]).is_some_and(blocks::is_solid_full_cube),
        }
    }

    /// `PathNavigation.canNavigateGround`.
    pub(in crate::game) fn can_navigate_ground(kind: NavKind) -> bool {
        !matches!(kind, NavKind::WaterBound { .. } | NavKind::Flying)
    }
}

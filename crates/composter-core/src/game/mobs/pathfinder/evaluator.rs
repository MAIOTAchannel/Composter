//! `NodeEvaluator` and its subclasses `WalkNodeEvaluator`, `AmphibiousNodeEvaluator`,
//! `SwimNodeEvaluator` and `FlyNodeEvaluator`, in one struct that dispatches on the kind.

use std::collections::HashMap;

use composter_data::blocks;

use super::node::Node;
use super::path_type::{Computation, PathType, collision_top, is_pathfindable, path_type_of_state};
use super::profile::{PathLevel, PathMob};
use crate::game::phys::Bx;

/// `DEFAULT_MOB_JUMP_HEIGHT` of `WalkNodeEvaluator`.
const DEFAULT_MOB_JUMP_HEIGHT: f64 = 1.125;

const ALL_TYPES: [PathType; PathType::COUNT] = [
    PathType::Blocked,
    PathType::Open,
    PathType::Walkable,
    PathType::WalkableDoor,
    PathType::Trapdoor,
    PathType::PowderSnow,
    PathType::OnTopOfPowderSnow,
    PathType::Fence,
    PathType::Lava,
    PathType::Water,
    PathType::WaterBorder,
    PathType::Rail,
    PathType::UnpassableRail,
    PathType::FireInNeighbor,
    PathType::Fire,
    PathType::DamagingInNeighbor,
    PathType::Damaging,
    PathType::DoorOpen,
    PathType::DoorWoodClosed,
    PathType::DoorIronClosed,
    PathType::Breach,
    PathType::Leaves,
    PathType::StickyHoney,
    PathType::Cocoa,
    PathType::DamageCautious,
    PathType::OnTopOfTrapdoor,
    PathType::BigMobsCloseToDanger,
];

/// Which evaluator runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum EvalKind {
    Walk,
    Amphibious { prefers_shallow: bool },
    Swim { allow_breaching: bool },
    Fly,
}

/// A horizontal travel direction: `(dx, dz)`; `(0, 0)` for vertical moves.
type Step = (i32, i32);

/// `Direction.Plane.HORIZONTAL`: north, east, south, west.
const HORIZONTAL: [Step; 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];

pub(in crate::game) struct Evaluator<'a> {
    level: &'a dyn PathLevel,
    pub mob: PathMob,
    pub kind: EvalKind,
    pub nodes: Vec<Node>,
    index: HashMap<[i32; 3], usize>,
    /// `PathfindingContext.getPathTypeFromState`.
    state_types: HashMap<[i32; 3], PathType>,
    /// `getCachedPathType` / the swim and fly caches.
    cached_types: HashMap<[i32; 3], PathType>,
    collisions: HashMap<[u64; 6], bool>,
    width: i32,
    height: i32,
    depth: i32,
}

impl<'a> Evaluator<'a> {
    /// `NodeEvaluator.prepare`.
    pub(in crate::game) fn new(level: &'a dyn PathLevel, mut mob: PathMob, kind: EvalKind) -> Self {
        if matches!(kind, EvalKind::Amphibious { .. }) {
            // `AmphibiousNodeEvaluator.prepare` (the copy is dropped after the search).
            mob.set_malus(PathType::Water, 0.0);
            mob.set_malus(PathType::Walkable, 6.0);
            mob.set_malus(PathType::WaterBorder, 4.0);
        }
        let width = (mob.width as f32 + 1.0).floor() as i32;
        let height = (mob.height as f32 + 1.0).floor() as i32;
        Evaluator {
            level,
            mob,
            kind,
            nodes: Vec::new(),
            index: HashMap::new(),
            state_types: HashMap::new(),
            cached_types: HashMap::new(),
            collisions: HashMap::new(),
            width,
            height,
            depth: width,
        }
    }

    fn is_amphibious(&self) -> bool {
        matches!(self.kind, EvalKind::Amphibious { .. })
    }

    fn can_float(&self) -> bool {
        self.mob.can_float
    }

    pub(in crate::game) fn node(&mut self, x: i32, y: i32, z: i32) -> usize {
        if let Some(&at) = self.index.get(&[x, y, z]) {
            return at;
        }
        self.nodes.push(Node::new(x, y, z));
        let at = self.nodes.len() - 1;
        self.index.insert([x, y, z], at);
        at
    }

    // --- world access -------------------------------------------------------------------

    fn state(&self, x: i32, y: i32, z: i32) -> Option<composter_world::BlockState> {
        self.level.state(x, y, z)
    }

    fn state_or_air(&self, x: i32, y: i32, z: i32) -> composter_world::BlockState {
        self.state(x, y, z).unwrap_or(composter_world::BlockState::AIR)
    }

    fn is_air(&self, x: i32, y: i32, z: i32) -> bool {
        self.state(x, y, z).is_some_and(blocks::is_air)
    }

    fn has_water_fluid(&self, x: i32, y: i32, z: i32) -> bool {
        self.state(x, y, z)
            .and_then(blocks::fluid)
            .is_some_and(|f| f.kind == blocks::FluidKind::Water)
    }

    fn fluid_empty(&self, x: i32, y: i32, z: i32) -> bool {
        self.state(x, y, z).and_then(blocks::fluid).is_none()
    }

    /// `PathfindingContext.getPathTypeFromState`.
    fn type_from_state(&mut self, x: i32, y: i32, z: i32) -> PathType {
        if let Some(&ty) = self.state_types.get(&[x, y, z]) {
            return ty;
        }
        let ty = match self.state(x, y, z) {
            None => PathType::Blocked,
            Some(state) => path_type_of_state(state),
        };
        self.state_types.insert([x, y, z], ty);
        ty
    }

    /// `getFloorLevel(BlockPos)`: the top of the floor below the cell, in world y.
    fn floor_level(&self, x: i32, y: i32, z: i32) -> f64 {
        if (self.can_float() || self.is_amphibious()) && self.has_water_fluid(x, y, z) {
            return f64::from(y) + 0.5;
        }
        static_floor_level(self.level, x, y, z)
    }

    fn has_collisions(&mut self, region: &Bx) -> bool {
        let key = [
            region.min[0].to_bits(),
            region.min[1].to_bits(),
            region.min[2].to_bits(),
            region.max[0].to_bits(),
            region.max[1].to_bits(),
            region.max[2].to_bits(),
        ];
        if let Some(&hit) = self.collisions.get(&key) {
            return hit;
        }
        let hit = self.level.collides(region);
        self.collisions.insert(key, hit);
        hit
    }

    // --- path types ---------------------------------------------------------------------

    /// `WalkNodeEvaluator.getPathTypeStatic` (the walk evaluator's `getPathType`).
    fn walk_path_type(&mut self, x: i32, y: i32, z: i32) -> PathType {
        let ty = self.type_from_state(x, y, z);
        if ty == PathType::Open && y > self.level.min_y() {
            return match self.type_from_state(x, y - 1, z) {
                PathType::Open | PathType::Water | PathType::Lava | PathType::Walkable => {
                    PathType::Open
                }
                PathType::Fire => PathType::Fire,
                PathType::Damaging => PathType::Damaging,
                PathType::StickyHoney => PathType::StickyHoney,
                PathType::PowderSnow => PathType::OnTopOfPowderSnow,
                PathType::DamageCautious => PathType::DamageCautious,
                PathType::Trapdoor => PathType::OnTopOfTrapdoor,
                _ => self.check_neighbour_blocks(x, y, z, PathType::Walkable),
            };
        }
        ty
    }

    /// `WalkNodeEvaluator.checkNeighbourBlocks`.
    fn check_neighbour_blocks(&mut self, x: i32, y: i32, z: i32, ty: PathType) -> PathType {
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if dx != 0 || dz != 0 {
                        match self.type_from_state(x + dx, y + dy, z + dz) {
                            PathType::Damaging => return PathType::DamagingInNeighbor,
                            PathType::Fire | PathType::Lava => return PathType::FireInNeighbor,
                            PathType::Water => return PathType::WaterBorder,
                            PathType::DamageCautious => return PathType::DamageCautious,
                            _ => {}
                        }
                    }
                }
            }
        }
        ty
    }

    /// The evaluator's own `getPathType(context, x, y, z)`.
    pub(in crate::game) fn path_type(&mut self, x: i32, y: i32, z: i32) -> PathType {
        match self.kind {
            EvalKind::Walk => self.walk_path_type(x, y, z),
            EvalKind::Amphibious { .. } => {
                let ty = self.type_from_state(x, y, z);
                if ty == PathType::Water {
                    for (dx, dy, dz) in [
                        (0, -1, 0),
                        (0, 1, 0),
                        (0, 0, -1),
                        (0, 0, 1),
                        (-1, 0, 0),
                        (1, 0, 0),
                    ] {
                        if self.type_from_state(x + dx, y + dy, z + dz) == PathType::Blocked {
                            return PathType::WaterBorder;
                        }
                    }
                    PathType::Water
                } else {
                    self.walk_path_type(x, y, z)
                }
            }
            EvalKind::Swim { .. } => self.swim_type_of_mob(x, y, z),
            EvalKind::Fly => self.fly_path_type(x, y, z),
        }
    }

    /// `FlyNodeEvaluator.getPathType`.
    fn fly_path_type(&mut self, x: i32, y: i32, z: i32) -> PathType {
        let mut ty = self.type_from_state(x, y, z);
        if ty == PathType::Open && y > self.level.min_y() {
            let below = self.type_from_state(x, y - 1, z);
            ty = match below {
                PathType::Fire | PathType::Lava => PathType::Fire,
                PathType::Damaging => PathType::Damaging,
                PathType::Cocoa => PathType::Cocoa,
                PathType::Fence => {
                    if [x, y - 1, z] != self.mob.block_pos() {
                        PathType::Fence
                    } else {
                        ty
                    }
                }
                PathType::Walkable | PathType::Open | PathType::Water => PathType::Open,
                _ => PathType::Walkable,
            };
        }
        if ty == PathType::Walkable || ty == PathType::Open {
            ty = self.check_neighbour_blocks(x, y, z, ty);
        }
        ty
    }

    /// `SwimNodeEvaluator.getPathTypeOfMob`.
    fn swim_type_of_mob(&mut self, x: i32, y: i32, z: i32) -> PathType {
        let (mut lx, mut ly, mut lz) = (x, y, z);
        for xx in x..x + self.width {
            for yy in y..y + self.height {
                for zz in z..z + self.depth {
                    (lx, ly, lz) = (xx, yy, zz);
                    let state = self.state_or_air(xx, yy, zz);
                    let fluid_empty = blocks::fluid(state).is_none();
                    let below = self.state_or_air(xx, yy - 1, zz);
                    if fluid_empty
                        && is_pathfindable(below, Computation::Water)
                        && blocks::is_air(state)
                    {
                        return PathType::Breach;
                    }
                    if !self.has_water_fluid(xx, yy, zz) {
                        return PathType::Blocked;
                    }
                }
            }
        }
        let state = self.state_or_air(lx, ly, lz);
        if is_pathfindable(state, Computation::Water) {
            PathType::Water
        } else {
            PathType::Blocked
        }
    }

    /// `getCachedPathType`: the type for a mob standing at the cell, with the cache.
    fn cached_type(&mut self, x: i32, y: i32, z: i32) -> PathType {
        if let Some(&ty) = self.cached_types.get(&[x, y, z]) {
            return ty;
        }
        let ty = self.type_of_mob(x, y, z);
        self.cached_types.insert([x, y, z], ty);
        ty
    }

    /// `getPathTypeOfMob`.
    pub(in crate::game) fn type_of_mob(&mut self, x: i32, y: i32, z: i32) -> PathType {
        if matches!(self.kind, EvalKind::Swim { .. }) {
            return self.swim_type_of_mob(x, y, z);
        }
        let mut present = [false; PathType::COUNT];
        let mut count = 0;
        let mob_pos = self.mob.block_pos();
        for dx in 0..self.width {
            for dy in 0..self.height {
                for dz in 0..self.depth {
                    let (xx, yy, zz) = (dx + x, dy + y, dz + z);
                    let mut ty = self.path_type(xx, yy, zz);
                    let can_pass_doors = self.mob.can_pass_doors;
                    if ty == PathType::DoorWoodClosed && self.mob.can_open_doors && can_pass_doors {
                        ty = PathType::WalkableDoor;
                    }
                    if ty == PathType::DoorOpen && !can_pass_doors {
                        ty = PathType::Blocked;
                    }
                    if ty == PathType::Rail
                        && self.path_type(mob_pos[0], mob_pos[1], mob_pos[2]) != PathType::Rail
                        && self.path_type(mob_pos[0], mob_pos[1] - 1, mob_pos[2]) != PathType::Rail
                    {
                        ty = PathType::UnpassableRail;
                    }
                    if !present[ty.index()] {
                        present[ty.index()] = true;
                        count += 1;
                    }
                }
            }
        }
        if count == 1 {
            return ALL_TYPES[present.iter().position(|&p| p).unwrap_or(0)];
        }
        if present[PathType::Fence.index()] {
            return PathType::Fence;
        }
        if present[PathType::UnpassableRail.index()] {
            return PathType::UnpassableRail;
        }
        let mut highest_type = PathType::Blocked;
        let mut highest = self.mob.malus(highest_type);
        for ty in ALL_TYPES {
            if !present[ty.index()] {
                continue;
            }
            let malus = self.mob.malus(ty);
            if malus < 0.0 {
                return ty;
            }
            if malus >= highest {
                highest = malus;
                highest_type = ty;
            }
        }
        let current = self.path_type(x, y, z);
        if self.width > 1 {
            let current_cheaper = self.mob.malus(current) < highest;
            let capped = current_cheaper
                && self.mob.malus(PathType::BigMobsCloseToDanger) < highest;
            if capped {
                PathType::BigMobsCloseToDanger
            } else {
                highest_type
            }
        } else if current == PathType::Open
            && highest_type != PathType::Open
            && highest == 0.0
        {
            PathType::Open
        } else {
            highest_type
        }
    }

    // --- start and target ---------------------------------------------------------------

    /// `getStart`.
    pub(in crate::game) fn start(&mut self) -> usize {
        match self.kind {
            EvalKind::Walk => self.walk_start(),
            EvalKind::Amphibious { .. } => {
                if self.mob.in_water {
                    let bb = self.mob.bbox();
                    self.start_node(
                        bb.min[0].floor() as i32,
                        (bb.min[1] + 0.5).floor() as i32,
                        bb.min[2].floor() as i32,
                    )
                } else {
                    self.walk_start()
                }
            }
            EvalKind::Swim { .. } => {
                let bb = self.mob.bbox();
                self.node(
                    bb.min[0].floor() as i32,
                    (bb.min[1] + 0.5).floor() as i32,
                    bb.min[2].floor() as i32,
                )
            }
            EvalKind::Fly => self.fly_start(),
        }
    }

    fn start_node(&mut self, x: i32, y: i32, z: i32) -> usize {
        let node = self.node(x, y, z);
        let ty = self.cached_type(x, y, z);
        self.nodes[node].ty = ty;
        self.nodes[node].cost_malus = self.mob.malus(ty);
        node
    }

    fn can_start_at(&mut self, x: i32, y: i32, z: i32) -> bool {
        let ty = self.cached_type(x, y, z);
        if self.kind == EvalKind::Fly {
            return self.mob.malus(ty) >= 0.0;
        }
        ty != PathType::Open && self.mob.malus(ty) >= 0.0
    }

    fn walk_start(&mut self) -> usize {
        let [bx, by, bz] = self.mob.block_pos();
        let (px, py, pz) = (self.mob.position[0], self.mob.position[1], self.mob.position[2]);
        let mut start_y = by;
        if self.can_float() && self.mob.in_water {
            let mut y = start_y;
            while self.has_water_fluid(bx, y, bz) {
                y += 1;
            }
            start_y = y - 1;
        } else if self.mob.on_ground {
            start_y = (py + 0.5).floor() as i32;
        } else {
            let mut y = (py + 1.0).floor() as i32;
            while y > self.level.min_y() {
                start_y = y;
                y -= 1;
                let below = self.state_or_air(bx, y, bz);
                if !blocks::is_air(below) && !is_pathfindable(below, Computation::Land) {
                    break;
                }
            }
        }
        let _ = (px, pz);
        if !self.can_start_at(bx, start_y, bz) {
            let bb = self.mob.bbox();
            let corners = [
                (bb.min[0], bb.min[2]),
                (bb.min[0], bb.max[2]),
                (bb.max[0], bb.min[2]),
                (bb.max[0], bb.max[2]),
            ];
            for (cx, cz) in corners {
                let (cx, cz) = (cx.floor() as i32, cz.floor() as i32);
                if self.can_start_at(cx, start_y, cz) {
                    return self.start_node(cx, start_y, cz);
                }
            }
        }
        self.start_node(bx, start_y, bz)
    }

    fn fly_start(&mut self) -> usize {
        let [bx, by, bz] = self.mob.block_pos();
        let start_y = if self.can_float() && self.mob.in_water {
            let mut y = by;
            while self.has_water_fluid(bx, y, bz) {
                y += 1;
            }
            y
        } else {
            (self.mob.position[1] + 0.5).floor() as i32
        };
        if !self.can_start_at(bx, start_y, bz) {
            for (cx, cy, cz) in self.start_candidates() {
                if self.can_start_at(cx, cy, cz) {
                    return self.start_node(cx, cy, cz);
                }
            }
        }
        self.start_node(bx, start_y, bz)
    }

    /// `iteratePathfindingStartNodeCandidatePositions`. The reference draws ten random cells of
    /// the inflated box for small mobs; the first ten in scan order stand in for them.
    fn start_candidates(&self) -> Vec<(i32, i32, i32)> {
        let bb = self.mob.bbox();
        let by = self.mob.block_pos()[1];
        let size = ((bb.max[0] - bb.min[0]) + (bb.max[1] - bb.min[1]) + (bb.max[2] - bb.min[2]))
            / 3.0;
        if size >= 1.0 {
            return vec![
                (bb.min[0].floor() as i32, by, bb.min[2].floor() as i32),
                (bb.min[0].floor() as i32, by, bb.max[2].floor() as i32),
                (bb.max[0].floor() as i32, by, bb.min[2].floor() as i32),
                (bb.max[0].floor() as i32, by, bb.max[2].floor() as i32),
            ];
        }
        let pad = |lo: f64, hi: f64| (1.1f32 as f64 - (hi - lo)).max(0.0);
        let (px, py, pz) = (
            pad(bb.min[0], bb.max[0]),
            pad(bb.min[1], bb.max[1]),
            pad(bb.min[2], bb.max[2]),
        );
        let lo = [
            (bb.min[0] - px).floor() as i32,
            (bb.min[1] - py).floor() as i32,
            (bb.min[2] - pz).floor() as i32,
        ];
        let hi = [
            (bb.max[0] + px).floor() as i32,
            (bb.max[1] + py).floor() as i32,
            (bb.max[2] + pz).floor() as i32,
        ];
        let mut out = Vec::new();
        'scan: for y in lo[1]..=hi[1] {
            for z in lo[2]..=hi[2] {
                for x in lo[0]..=hi[0] {
                    out.push((x, y, z));
                    if out.len() >= 10 {
                        break 'scan;
                    }
                }
            }
        }
        out
    }

    /// `getTarget`: the target cell for a goal block (`getTargetNodeAt`).
    pub(in crate::game) fn target_cell(&self, pos: [i32; 3]) -> [i32; 3] {
        pos
    }

    // --- neighbours ---------------------------------------------------------------------

    /// `getNeighbors`: fills `out` with the accepted neighbour node indices.
    pub(in crate::game) fn neighbors(&mut self, out: &mut Vec<usize>, pos: usize) {
        out.clear();
        match self.kind {
            EvalKind::Walk => self.walk_neighbors(out, pos),
            EvalKind::Amphibious { prefers_shallow } => {
                self.walk_neighbors(out, pos);
                self.amphibious_vertical(out, pos, prefers_shallow);
            }
            EvalKind::Swim { .. } => self.swim_neighbors(out, pos),
            EvalKind::Fly => self.fly_neighbors(out, pos),
        }
    }

    fn walk_neighbors(&mut self, out: &mut Vec<usize>, pos: usize) {
        let (px, py, pz, pcost) = {
            let n = &self.nodes[pos];
            (n.x, n.y, n.z, n.cost_malus)
        };
        let above = self.cached_type(px, py + 1, pz);
        let current = self.cached_type(px, py, pz);
        let mut jump_size = 0;
        if self.mob.malus(above) >= 0.0 && current != PathType::StickyHoney {
            jump_size = self.mob.max_up_step.max(1.0).floor() as i32;
        }
        let pos_height = self.floor_level(px, py, pz);
        let mut reusable: [Option<usize>; 4] = [None; 4];
        for (i, step) in HORIZONTAL.iter().enumerate() {
            let node = self.find_accepted_node(
                px + step.0,
                py,
                pz + step.1,
                jump_size,
                pos_height,
                *step,
                current,
            );
            reusable[i] = node;
            if self.is_neighbor_valid(node, pcost) {
                out.push(node.expect("valid neighbour"));
            }
        }
        for (i, step) in HORIZONTAL.iter().enumerate() {
            let second = HORIZONTAL[(i + 1) % 4];
            if self.is_diagonal_valid(pos, reusable[i], reusable[(i + 1) % 4]) {
                let diagonal = self.find_accepted_node(
                    px + step.0 + second.0,
                    py,
                    pz + step.1 + second.1,
                    jump_size,
                    pos_height,
                    *step,
                    current,
                );
                if self.is_diagonal_valid_single(diagonal) {
                    out.push(diagonal.expect("valid diagonal"));
                }
            }
        }
    }

    fn is_neighbor_valid(&self, neighbor: Option<usize>, current_cost: f32) -> bool {
        neighbor.is_some_and(|n| {
            let n = &self.nodes[n];
            !n.closed && (n.cost_malus >= 0.0 || current_cost < 0.0)
        })
    }

    fn is_diagonal_valid(&self, pos: usize, ew: Option<usize>, ns: Option<usize>) -> bool {
        let (Some(ew), Some(ns)) = (ew, ns) else {
            return false;
        };
        let (pos, ew, ns) = (&self.nodes[pos], &self.nodes[ew], &self.nodes[ns]);
        if ns.y > pos.y || ew.y > pos.y {
            return false;
        }
        if ew.ty == PathType::WalkableDoor || ns.ty == PathType::WalkableDoor {
            return false;
        }
        if self.mob.width > 1.0 && (ew.cost_malus > 0.0 || ns.cost_malus > 0.0) {
            return false;
        }
        let between_posts =
            ns.ty == PathType::Fence && ew.ty == PathType::Fence && self.mob.width < 0.5;
        (ns.y < pos.y || ns.cost_malus >= 0.0 || between_posts)
            && (ew.y < pos.y || ew.cost_malus >= 0.0 || between_posts)
    }

    fn is_diagonal_valid_single(&self, diagonal: Option<usize>) -> bool {
        diagonal.is_some_and(|d| {
            let d = &self.nodes[d];
            !d.closed && d.ty != PathType::WalkableDoor && d.cost_malus >= 0.0
        })
    }

    fn mob_jump_height(&self) -> f64 {
        DEFAULT_MOB_JUMP_HEIGHT.max(f64::from(self.mob.max_up_step))
    }

    fn has_partial_collision(ty: PathType) -> bool {
        matches!(
            ty,
            PathType::Fence | PathType::DoorWoodClosed | PathType::DoorIronClosed
        )
    }

    fn node_update_cost(&mut self, x: i32, y: i32, z: i32, ty: PathType, cost: f32) -> usize {
        let node = self.node(x, y, z);
        let n = &mut self.nodes[node];
        n.ty = ty;
        n.cost_malus = n.cost_malus.max(cost);
        node
    }

    fn blocked_node(&mut self, x: i32, y: i32, z: i32) -> usize {
        let node = self.node(x, y, z);
        self.nodes[node].ty = PathType::Blocked;
        self.nodes[node].cost_malus = -1.0;
        node
    }

    fn closed_node(&mut self, x: i32, y: i32, z: i32, ty: PathType) -> usize {
        let node = self.node(x, y, z);
        let n = &mut self.nodes[node];
        n.closed = true;
        n.ty = ty;
        n.cost_malus = ty.malus();
        node
    }

    /// `canReachWithoutCollision`.
    fn can_reach_without_collision(&mut self, to: usize) -> bool {
        let (nx, ny, nz) = {
            let n = &self.nodes[to];
            (n.x, n.y, n.z)
        };
        let mut bb = self.mob.bbox();
        let sizes = [
            bb.max[0] - bb.min[0],
            bb.max[1] - bb.min[1],
            bb.max[2] - bb.min[2],
        ];
        let mut delta = [
            f64::from(nx) - self.mob.position[0] + sizes[0] / 2.0,
            f64::from(ny) - self.mob.position[1] + sizes[1] / 2.0,
            f64::from(nz) - self.mob.position[2] + sizes[2] / 2.0,
        ];
        let length = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
        let size = (sizes[0] + sizes[1] + sizes[2]) / 3.0;
        let steps = (length / size).ceil() as i32;
        if steps <= 0 {
            return true;
        }
        let scale = f64::from(1.0f32 / steps as f32);
        for d in &mut delta {
            *d *= scale;
        }
        for _ in 1..=steps {
            bb = bb.translate(delta);
            if self.has_collisions(&bb) {
                return false;
            }
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn find_accepted_node(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        jump_size: i32,
        node_height: f64,
        step: Step,
        current: PathType,
    ) -> Option<usize> {
        let max_y_target = self.floor_level(x, y, z);
        if max_y_target - node_height > self.mob_jump_height() {
            return None;
        }
        let path_type = self.cached_type(x, y, z);
        let cost = self.mob.malus(path_type);
        let mut best = None;
        if cost >= 0.0 {
            best = Some(self.node_update_cost(x, y, z, path_type, cost));
        }
        if Self::has_partial_collision(current)
            && let Some(b) = best
            && self.nodes[b].cost_malus >= 0.0
            && !self.can_reach_without_collision(b)
        {
            best = None;
        }
        if path_type == PathType::Walkable || (self.is_amphibious() && path_type == PathType::Water)
        {
            return best;
        }
        if best.is_none_or(|b| self.nodes[b].cost_malus < 0.0)
            && jump_size > 0
            && (path_type != PathType::Fence || self.mob.can_walk_over_fences)
            && path_type != PathType::UnpassableRail
            && path_type != PathType::Trapdoor
            && path_type != PathType::PowderSnow
        {
            best = self.try_jump_on(x, y, z, jump_size, node_height, step, current);
        } else if !self.is_amphibious() && path_type == PathType::Water && !self.can_float() {
            best = self.first_non_water_below(x, y, z, best);
        } else if path_type == PathType::Open {
            best = Some(self.first_ground_node_below(x, y, z));
        } else if Self::has_partial_collision(path_type) && best.is_none() {
            best = Some(self.closed_node(x, y, z, path_type));
        }
        best
    }

    #[allow(clippy::too_many_arguments)]
    fn try_jump_on(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        jump_size: i32,
        node_height: f64,
        step: Step,
        current: PathType,
    ) -> Option<usize> {
        let above = self.find_accepted_node(x, y + 1, z, jump_size - 1, node_height, step, current)?;
        if self.mob.width >= 1.0 {
            return Some(above);
        }
        let above_type = self.nodes[above].ty;
        if above_type != PathType::Open && above_type != PathType::Walkable {
            return Some(above);
        }
        let center_x = f64::from(x - step.0) + 0.5;
        let center_z = f64::from(z - step.1) + 0.5;
        let half = self.mob.width / 2.0;
        let (ax, ay, az) = {
            let n = &self.nodes[above];
            (n.x, n.y, n.z)
        };
        let grow = Bx {
            min: [
                center_x - half,
                static_floor_level(self.level, center_x.floor() as i32, y + 1, center_z.floor() as i32)
                    + 0.001,
                center_z - half,
            ],
            max: [
                center_x + half,
                self.mob.height + static_floor_level(self.level, ax, ay, az) - 0.002,
                center_z + half,
            ],
        };
        if self.has_collisions(&grow) {
            None
        } else {
            Some(above)
        }
    }

    fn first_non_water_below(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        mut best: Option<usize>,
    ) -> Option<usize> {
        let mut y = y - 1;
        while y > self.level.min_y() {
            let ty = self.cached_type(x, y, z);
            if ty != PathType::Water {
                return best;
            }
            let cost = self.mob.malus(ty);
            best = Some(self.node_update_cost(x, y, z, ty, cost));
            y -= 1;
        }
        best
    }

    fn first_ground_node_below(&mut self, x: i32, y: i32, z: i32) -> usize {
        let mut current_y = y - 1;
        while current_y >= self.level.min_y() {
            if y - current_y > self.mob.max_fall_distance {
                return self.blocked_node(x, current_y, z);
            }
            let ty = self.cached_type(x, current_y, z);
            let cost = self.mob.malus(ty);
            if ty != PathType::Open {
                if cost >= 0.0 {
                    return self.node_update_cost(x, current_y, z, ty, cost);
                }
                return self.blocked_node(x, current_y, z);
            }
            current_y -= 1;
        }
        self.blocked_node(x, y, z)
    }

    // --- amphibious ---------------------------------------------------------------------

    fn amphibious_vertical(&mut self, out: &mut Vec<usize>, pos: usize, prefers_shallow: bool) {
        let (px, py, pz, pcost) = {
            let n = &self.nodes[pos];
            (n.x, n.y, n.z, n.cost_malus)
        };
        let above = self.cached_type(px, py + 1, pz);
        let current = self.cached_type(px, py, pz);
        let jump_size = if self.mob.malus(above) >= 0.0 && current != PathType::StickyHoney {
            self.mob.max_up_step.max(1.0).floor() as i32
        } else {
            0
        };
        let pos_height = self.floor_level(px, py, pz);
        let up = self.find_accepted_node(
            px,
            py + 1,
            pz,
            (jump_size - 1).max(0),
            pos_height,
            (0, 0),
            current,
        );
        let down = self.find_accepted_node(px, py - 1, pz, jump_size, pos_height, (0, 0), current);
        let valid = |this: &Self, n: Option<usize>| {
            this.is_neighbor_valid(n, pcost) && n.is_some_and(|n| this.nodes[n].ty == PathType::Water)
        };
        if valid(self, up) {
            out.push(up.expect("up"));
        }
        if valid(self, down) && current != PathType::Trapdoor {
            out.push(down.expect("down"));
        }
        let sea = self.level.sea_level();
        for &n in out.iter() {
            let node = &mut self.nodes[n];
            if node.ty == PathType::Water && prefers_shallow && node.y < sea - 10 {
                node.cost_malus += 1.0;
            }
        }
    }

    // --- swimming -----------------------------------------------------------------------

    fn swim_neighbors(&mut self, out: &mut Vec<usize>, pos: usize) {
        let (px, py, pz) = {
            let n = &self.nodes[pos];
            (n.x, n.y, n.z)
        };
        // `Direction.values()`: down, up, north, south, west, east.
        let dirs: [(i32, i32, i32); 6] = [
            (0, -1, 0),
            (0, 1, 0),
            (0, 0, -1),
            (0, 0, 1),
            (-1, 0, 0),
            (1, 0, 0),
        ];
        let mut found: [Option<usize>; 6] = [None; 6];
        for (i, (dx, dy, dz)) in dirs.iter().enumerate() {
            let node = self.swim_accepted(px + dx, py + dy, pz + dz);
            found[i] = node;
            if node.is_some_and(|n| !self.nodes[n].closed) {
                out.push(node.expect("node"));
            }
        }
        // north=2, east=5, south=3, west=4 in `found`.
        let horizontal = [2usize, 5, 3, 4];
        for i in 0..4 {
            let (a, b) = (horizontal[i], horizontal[(i + 1) % 4]);
            let has = |n: Option<usize>| n.is_some_and(|n| self.nodes[n].cost_malus >= 0.0);
            if has(found[a]) && has(found[b]) {
                let (da, db) = (dirs[a], dirs[b]);
                let diagonal = self.swim_accepted(px + da.0 + db.0, py, pz + da.2 + db.2);
                if diagonal.is_some_and(|n| !self.nodes[n].closed) {
                    out.push(diagonal.expect("diagonal"));
                }
            }
        }
    }

    fn swim_accepted(&mut self, x: i32, y: i32, z: i32) -> Option<usize> {
        let ty = self.cached_type(x, y, z);
        let breaching = matches!(self.kind, EvalKind::Swim { allow_breaching: true });
        if (breaching && ty == PathType::Breach) || ty == PathType::Water {
            let cost = self.mob.malus(ty);
            if cost >= 0.0 {
                let node = self.node(x, y, z);
                let empty = self.fluid_empty(x, y, z);
                let n = &mut self.nodes[node];
                n.ty = ty;
                n.cost_malus = n.cost_malus.max(cost);
                if empty {
                    n.cost_malus += 8.0;
                }
                return Some(node);
            }
        }
        None
    }

    // --- flying -------------------------------------------------------------------------

    fn fly_accepted(&mut self, x: i32, y: i32, z: i32) -> Option<usize> {
        let ty = self.cached_type(x, y, z);
        let cost = self.mob.malus(ty);
        if cost >= 0.0 {
            let node = self.node(x, y, z);
            let n = &mut self.nodes[node];
            n.ty = ty;
            n.cost_malus = n.cost_malus.max(cost);
            if ty == PathType::Walkable {
                n.cost_malus += 1.0;
            }
            return Some(node);
        }
        None
    }

    fn fly_neighbors(&mut self, out: &mut Vec<usize>, pos: usize) {
        /// `(dx, dy, dz, required malus-free neighbours by index in this table)`.
        #[allow(clippy::type_complexity)]
        const TABLE: [((i32, i32, i32), &[usize]); 26] = [
            ((0, 0, 1), &[]),
            ((-1, 0, 0), &[]),
            ((1, 0, 0), &[]),
            ((0, 0, -1), &[]),
            ((0, 1, 0), &[]),
            ((0, -1, 0), &[]),
            ((0, 1, 1), &[0, 4]),
            ((-1, 1, 0), &[1, 4]),
            ((1, 1, 0), &[2, 4]),
            ((0, 1, -1), &[3, 4]),
            ((0, -1, 1), &[0, 5]),
            ((-1, -1, 0), &[1, 5]),
            ((1, -1, 0), &[2, 5]),
            ((0, -1, -1), &[3, 5]),
            ((1, 0, -1), &[3, 2]),
            ((1, 0, 1), &[0, 2]),
            ((-1, 0, -1), &[3, 1]),
            ((-1, 0, 1), &[0, 1]),
            ((1, 1, -1), &[14, 3, 2, 4, 9, 8]),
            ((1, 1, 1), &[15, 0, 2, 4, 6, 8]),
            ((-1, 1, -1), &[16, 3, 1, 4, 9, 7]),
            ((-1, 1, 1), &[17, 0, 1, 4, 6, 7]),
            ((1, -1, -1), &[14, 3, 2, 5, 13, 12]),
            ((1, -1, 1), &[15, 0, 2, 5, 10, 12]),
            ((-1, -1, -1), &[16, 3, 1, 5, 13, 11]),
            ((-1, -1, 1), &[17, 0, 1, 5, 10, 11]),
        ];
        let (px, py, pz) = {
            let n = &self.nodes[pos];
            (n.x, n.y, n.z)
        };
        let mut found: [Option<usize>; 26] = [None; 26];
        for (i, ((dx, dy, dz), deps)) in TABLE.iter().enumerate() {
            let node = self.fly_accepted(px + dx, py + dy, pz + dz);
            found[i] = node;
            let open = node.is_some_and(|n| !self.nodes[n].closed);
            if open
                && deps
                    .iter()
                    .all(|&d| found[d].is_some_and(|n| self.nodes[n].cost_malus >= 0.0))
            {
                out.push(node.expect("node"));
            }
        }
    }
}

/// `WalkNodeEvaluator.getFloorLevel(BlockGetter, BlockPos)`: the top of the block below.
pub(in crate::game) fn static_floor_level(level: &dyn PathLevel, x: i32, y: i32, z: i32) -> f64 {
    let top = level
        .state(x, y - 1, z)
        .map_or(0.0, collision_top);
    f64::from(y - 1) + top
}

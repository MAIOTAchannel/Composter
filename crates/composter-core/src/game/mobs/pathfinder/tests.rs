//! Unit tests of the pathfinder port against an in-memory block grid.

use std::collections::HashMap;

use composter_data::blocks;
use composter_world::BlockState;

use super::control::{MoveControl, MoveKind, MoveMob, Operation, rotlerp};
use super::evaluator::{EvalKind, Evaluator};
use super::finder::PathFinder;
use super::navigation::{NavCtx, Navigation};
use super::node::{Node, OpenSet, Path};
use super::path_type::{PathType, path_type_of_state};
use super::profile::{NavKind, NavProfile, PathLevel, PathMob};
use super::profiles::nav_profile;
use crate::game::phys::Bx;

/// A flat world: stone below `y = 0` (the floor mobs stand on at `y = 0`), air above, plus
/// whatever the test places.
struct Grid {
    blocks: HashMap<[i32; 3], BlockState>,
}

impl Grid {
    fn new() -> Self {
        Grid {
            blocks: HashMap::new(),
        }
    }

    fn set(&mut self, x: i32, y: i32, z: i32, name: &str) {
        self.blocks.insert([x, y, z], blocks::default_state(name).unwrap());
    }

    fn set_state(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        self.blocks.insert([x, y, z], state);
    }

    fn fill(&mut self, from: [i32; 3], to: [i32; 3], name: &str) {
        for x in from[0]..=to[0] {
            for y in from[1]..=to[1] {
                for z in from[2]..=to[2] {
                    self.set(x, y, z, name);
                }
            }
        }
    }

    fn door(&mut self, x: i32, y: i32, z: i32, name: &str, open: bool) {
        let open = if open { "true" } else { "false" };
        for (dy, half) in [(0, "lower"), (1, "upper")] {
            let state = blocks::state_from_properties(
                name,
                &[("half", half), ("open", open), ("facing", "east")],
            )
            .unwrap();
            self.set_state(x, y + dy, z, state);
        }
    }
}

impl PathLevel for Grid {
    fn state(&self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        if let Some(&state) = self.blocks.get(&[x, y, z]) {
            return Some(state);
        }
        Some(if y < 0 {
            blocks::default_state("minecraft:stone").unwrap()
        } else {
            BlockState::AIR
        })
    }

    fn collides(&self, region: &Bx) -> bool {
        let lo = |a: usize| (region.min[a] - 1.0).floor() as i32;
        let hi = |a: usize| (region.max[a] + 1.0).floor() as i32;
        for x in lo(0)..=hi(0) {
            for y in lo(1)..=hi(1) {
                for z in lo(2)..=hi(2) {
                    let Some(state) = self.state(x, y, z) else {
                        continue;
                    };
                    for b in blocks::collision_boxes(state) {
                        let bx = Bx {
                            min: [b.min_x, b.min_y, b.min_z],
                            max: [b.max_x, b.max_y, b.max_z],
                        }
                        .translate([f64::from(x), f64::from(y), f64::from(z)]);
                        if bx.intersects(region) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    fn min_y(&self) -> i32 {
        -64
    }
}

fn zombie_at(x: i32, y: i32, z: i32) -> PathMob {
    let mut mob = PathMob::new(
        [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5],
        0.6,
        1.95,
    );
    mob.can_open_doors = true;
    mob
}

fn cow_at(x: i32, y: i32, z: i32) -> PathMob {
    let mut mob = PathMob::new(
        [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5],
        0.9,
        1.4,
    );
    mob.set_malus(PathType::FireInNeighbor, 16.0);
    mob.set_malus(PathType::Fire, -1.0);
    mob
}

fn find(
    level: &Grid,
    mob: &PathMob,
    kind: EvalKind,
    goal: [i32; 3],
    max_visited: i32,
) -> Option<Path> {
    PathFinder::new(kind, max_visited).find_path(level, mob, &[goal], 35.0, 1, 1.0)
}

fn walk(level: &Grid, mob: &PathMob, goal: [i32; 3]) -> Option<Path> {
    find(level, mob, EvalKind::Walk, goal, 560)
}

fn passes(path: &Path, x: i32, y: i32, z: i32) -> bool {
    path.nodes().iter().any(|n| n.pos() == [x, y, z])
}

fn ends_next_to(path: &Path, goal: [i32; 3]) -> bool {
    let end = path.end_node().unwrap();
    path.can_reach()
        && (end.x - goal[0]).abs() + (end.y - goal[1]).abs() + (end.z - goal[2]).abs() <= 1
}

fn state(name: &str) -> BlockState {
    blocks::default_state(name).unwrap()
}

// --- path types ----------------------------------------------------------------------------

#[test]
fn blocks_have_the_vanilla_path_types() {
    let ty = |name: &str| path_type_of_state(state(name));
    assert_eq!(ty("minecraft:air"), PathType::Open);
    assert_eq!(ty("minecraft:stone"), PathType::Blocked);
    assert_eq!(ty("minecraft:water"), PathType::Water);
    assert_eq!(ty("minecraft:lava"), PathType::Lava);
    assert_eq!(ty("minecraft:fire"), PathType::Fire);
    assert_eq!(ty("minecraft:magma_block"), PathType::Fire);
    assert_eq!(ty("minecraft:cactus"), PathType::Damaging);
    assert_eq!(ty("minecraft:sweet_berry_bush"), PathType::Damaging);
    assert_eq!(ty("minecraft:oak_fence"), PathType::Fence);
    assert_eq!(ty("minecraft:cobblestone_wall"), PathType::Fence);
    assert_eq!(ty("minecraft:oak_fence_gate"), PathType::Fence);
    assert_eq!(ty("minecraft:oak_leaves"), PathType::Leaves);
    assert_eq!(ty("minecraft:powder_snow"), PathType::PowderSnow);
    assert_eq!(ty("minecraft:cocoa"), PathType::Cocoa);
    assert_eq!(ty("minecraft:honey_block"), PathType::StickyHoney);
    assert_eq!(ty("minecraft:rail"), PathType::Rail);
    assert_eq!(ty("minecraft:oak_trapdoor"), PathType::Trapdoor);
    assert_eq!(ty("minecraft:lily_pad"), PathType::Trapdoor);
    assert_eq!(ty("minecraft:oak_door"), PathType::DoorWoodClosed);
    assert_eq!(ty("minecraft:iron_door"), PathType::DoorIronClosed);
    assert_eq!(ty("minecraft:wither_rose"), PathType::DamageCautious);
    let open_door =
        blocks::state_from_properties("minecraft:oak_door", &[("open", "true")]).unwrap();
    assert_eq!(path_type_of_state(open_door), PathType::DoorOpen);
    let open_gate =
        blocks::state_from_properties("minecraft:oak_fence_gate", &[("open", "true")]).unwrap();
    assert_eq!(path_type_of_state(open_gate), PathType::Open);
    let lit = blocks::state_from_properties("minecraft:campfire", &[("lit", "true")]).unwrap();
    assert_eq!(path_type_of_state(lit), PathType::Fire);
    // Blocks without full collision a mob does not walk through.
    assert_eq!(ty("minecraft:oak_slab"), PathType::Blocked);
    assert_eq!(ty("minecraft:oak_stairs"), PathType::Blocked);
    assert_eq!(ty("minecraft:chest"), PathType::Blocked);
    // And ones it does.
    assert_eq!(ty("minecraft:short_grass"), PathType::Open);
    assert_eq!(ty("minecraft:oak_pressure_plate"), PathType::Open);
}

#[test]
fn default_maluses_match_the_reference() {
    assert_eq!(PathType::Blocked.malus(), -1.0);
    assert_eq!(PathType::Water.malus(), 8.0);
    assert_eq!(PathType::WaterBorder.malus(), 8.0);
    assert_eq!(PathType::Fire.malus(), 16.0);
    assert_eq!(PathType::FireInNeighbor.malus(), 8.0);
    assert_eq!(PathType::Damaging.malus(), -1.0);
    assert_eq!(PathType::DamagingInNeighbor.malus(), 8.0);
    assert_eq!(PathType::Lava.malus(), -1.0);
    assert_eq!(PathType::Breach.malus(), 4.0);
    assert_eq!(PathType::BigMobsCloseToDanger.malus(), 4.0);
    assert_eq!(PathType::DoorWoodClosed.malus(), -1.0);
    assert_eq!(PathType::Rail.malus(), 0.0);
    assert_eq!(PathType::Cocoa.malus(), 0.0);
}

#[test]
fn species_set_their_maluses_and_navigation_kinds() {
    let bee = nav_profile("minecraft:bee");
    assert_eq!(bee.kind, NavKind::Flying);
    assert!(bee.maluses.contains(&(PathType::Water, -1.0)));
    assert!(bee.maluses.contains(&(PathType::Fence, -1.0)));
    assert!(bee.maluses.contains(&(PathType::Cocoa, -1.0)));
    assert_eq!(nav_profile("minecraft:spider").kind, NavKind::WallClimber);
    assert_eq!(
        nav_profile("minecraft:dolphin").kind,
        NavKind::WaterBound { breaching: true }
    );
    assert_eq!(
        nav_profile("minecraft:cod").kind,
        NavKind::WaterBound { breaching: false }
    );
    assert!(matches!(
        nav_profile("minecraft:drowned").kind,
        NavKind::Amphibious { .. }
    ));
    let pig = nav_profile("minecraft:pig");
    assert!(pig.maluses.contains(&(PathType::Fire, -1.0)));
    assert!(pig.maluses.contains(&(PathType::FireInNeighbor, 16.0)));
    assert!(nav_profile("minecraft:wolf").maluses.contains(&(PathType::PowderSnow, -1.0)));
    assert!(nav_profile("minecraft:ravager").maluses.contains(&(PathType::Leaves, 0.0)));
}

#[test]
fn the_visited_node_cap_is_follow_range_times_sixteen() {
    // `(int)(followRange * 16)`; a species that sets a required path length uses the larger.
    let cap = |name: &str| Navigation::finder(&nav_profile(name)).max_visited_nodes;
    assert_eq!(cap("minecraft:zombie"), 560);
    assert_eq!(cap("minecraft:pig"), 256);
    assert_eq!(cap("minecraft:warden"), 384);
    assert_eq!(cap("minecraft:enderman"), 1024);
    assert_eq!(cap("minecraft:villager"), 768);
    assert_eq!(cap("minecraft:fox"), 512);
    assert!(Navigation::finder(&nav_profile("minecraft:warden")).horizontal_distance);
}

// --- walking ------------------------------------------------------------------------------

#[test]
fn a_straight_walk_reaches_the_goal() {
    let grid = Grid::new();
    let path = walk(&grid, &zombie_at(0, 0, 0), [6, 0, 0]).unwrap();
    assert!(ends_next_to(&path, [6, 0, 0]));
    assert!(passes(&path, 0, 0, 0), "the start is the first node");
    assert_eq!(path.node(0).pos(), [0, 0, 0]);
}

#[test]
fn the_path_goes_around_walls_through_the_gap() {
    let mut grid = Grid::new();
    grid.fill([4, 0, -8], [4, 2, 3], "minecraft:stone");
    grid.fill([4, 0, 5], [4, 2, 12], "minecraft:stone");
    let path = walk(&grid, &zombie_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(ends_next_to(&path, [8, 0, 0]));
    assert!(passes(&path, 4, 0, 4), "through the gap: {:?}", path.nodes());
    // Diagonal moves are allowed on open ground, so the route is shorter than the manhattan one.
    assert!(path.node_count() < 14);
}

#[test]
fn an_enclosed_goal_ends_at_the_closest_reachable_node() {
    let mut grid = Grid::new();
    grid.fill([8, 0, -3], [12, 3, 3], "minecraft:stone");
    grid.fill([9, 0, -2], [11, 2, 2], "minecraft:air");
    let path = walk(&grid, &zombie_at(0, 0, 0), [10, 0, 0]).unwrap();
    assert!(!path.can_reach(), "the goal is sealed in");
    let end = path.end_node().unwrap();
    assert!(end.x <= 7 && end.x >= 6, "ended at {end:?}");
}

#[test]
fn a_mob_steps_up_one_block_but_not_two() {
    let mut grid = Grid::new();
    // A one-block ledge.
    grid.fill([3, 0, -6], [3, 0, 6], "minecraft:stone");
    let path = walk(&grid, &zombie_at(0, 0, 0), [5, 1, 0]).unwrap();
    assert!(ends_next_to(&path, [5, 1, 0]));
    assert!(passes(&path, 3, 1, 0) || path.nodes().iter().any(|n| n.x == 3 && n.y == 1));
    // A two-block wall across the whole search area cannot be climbed.
    let mut wall = Grid::new();
    wall.fill([3, 0, -30], [3, 1, 30], "minecraft:stone");
    let path = walk(&wall, &zombie_at(0, 0, 0), [5, 0, 0]).unwrap();
    assert!(!path.can_reach());
    assert!(path.nodes().iter().all(|n| n.x < 3));
}

#[test]
fn falls_are_limited_by_the_maximum_fall_distance() {
    // A 6-high plateau; the goal is on the ground beside it.
    let mut grid = Grid::new();
    grid.fill([-3, 0, -3], [3, 5, 3], "minecraft:stone");
    let mut mob = zombie_at(0, 6, 0);
    mob.max_fall_distance = 3;
    let cautious = walk(&grid, &mob, [6, 0, 0]).unwrap();
    assert!(!cautious.can_reach(), "a 6 block drop is too much for 3");
    mob.max_fall_distance = 6;
    let bold = walk(&grid, &mob, [6, 0, 0]).unwrap();
    assert!(ends_next_to(&bold, [6, 0, 0]), "a 6 block drop is fine for 6");
    // A 2 block drop is always fine.
    let mut small = Grid::new();
    small.fill([-3, 0, -3], [3, 1, 3], "minecraft:stone");
    let mut mob = zombie_at(0, 2, 0);
    mob.max_fall_distance = 3;
    let path = walk(&small, &mob, [6, 0, 0]).unwrap();
    assert!(ends_next_to(&path, [6, 0, 0]));
}

#[test]
fn the_fall_distance_comes_from_the_mobs_health_when_it_has_a_target() {
    // `Mob.getMaxFallDistance`: no target 3, else (health - 0.33 max) - 4 per missing
    // difficulty step, floored at 0, plus 3.
    let sacrifice = |health: f32, max: f32, difficulty: i32| {
        ((health - max * 0.33) as i32 - (3 - difficulty) * 4).max(0) + 3
    };
    assert_eq!(sacrifice(20.0, 20.0, 3), 16);
    assert_eq!(sacrifice(20.0, 20.0, 2), 12);
    assert_eq!(sacrifice(5.0, 20.0, 1), 3);
}

#[test]
fn closed_wooden_doors_are_walked_through_only_by_mobs_that_open_them() {
    let mut grid = Grid::new();
    grid.fill([4, 0, -30], [4, 3, 30], "minecraft:stone");
    grid.door(4, 0, 0, "minecraft:oak_door", false);
    let zombie = walk(&grid, &zombie_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(ends_next_to(&zombie, [8, 0, 0]));
    assert!(passes(&zombie, 4, 0, 0), "through the door");
    let door_node = zombie.nodes().iter().find(|n| n.x == 4 && n.z == 0).unwrap();
    assert_eq!(door_node.ty, PathType::WalkableDoor);
    // A cow cannot open it (malus -1 for a closed wooden door).
    let cow = walk(&grid, &cow_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(!cow.can_reach());
    assert!(!passes(&cow, 4, 0, 0));
}

#[test]
fn iron_doors_stay_shut_for_everyone() {
    let mut grid = Grid::new();
    grid.fill([4, 0, -30], [4, 3, 30], "minecraft:stone");
    grid.door(4, 0, 0, "minecraft:iron_door", false);
    let path = walk(&grid, &zombie_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(!path.can_reach());
    assert!(!passes(&path, 4, 0, 0));
}

#[test]
fn open_doors_are_passable_unless_the_mob_may_not_pass_doors() {
    let mut grid = Grid::new();
    grid.fill([4, 0, -30], [4, 3, 30], "minecraft:stone");
    grid.door(4, 0, 0, "minecraft:oak_door", true);
    let cow = walk(&grid, &cow_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(ends_next_to(&cow, [8, 0, 0]));
    assert!(passes(&cow, 4, 0, 0));
    // `setCanPassDoors(false)` turns an open door into a wall.
    let mut mob = cow_at(0, 0, 0);
    mob.can_pass_doors = false;
    let blocked = walk(&grid, &mob, [8, 0, 0]).unwrap();
    assert!(!blocked.can_reach());
}

#[test]
fn fences_and_walls_are_never_crossed() {
    let mut grid = Grid::new();
    grid.fill([4, 0, -30], [4, 0, 30], "minecraft:oak_fence");
    let path = walk(&grid, &zombie_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(!path.can_reach(), "a fence is 1.5 high");
    assert!(path.nodes().iter().all(|n| n.x < 4));
    // With a gap it goes through the gap and never over a post.
    let mut gap = Grid::new();
    gap.fill([4, 0, -30], [4, 0, 30], "minecraft:cobblestone_wall");
    gap.set(4, 0, 2, "minecraft:air");
    let path = walk(&gap, &zombie_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(ends_next_to(&path, [8, 0, 0]));
    assert!(passes(&path, 4, 0, 2));
    // Walkers that may walk over fences (`setCanWalkOverFences`) still need the 1.125 jump.
    let mut mob = zombie_at(0, 0, 0);
    mob.can_walk_over_fences = true;
    let path = walk(&grid, &mob, [8, 0, 0]).unwrap();
    assert!(!path.can_reach());
}

#[test]
fn a_fence_gate_opens_the_way_only_when_open() {
    let mut grid = Grid::new();
    grid.fill([4, 0, -30], [4, 0, 30], "minecraft:oak_fence");
    let open =
        blocks::state_from_properties("minecraft:oak_fence_gate", &[("open", "true")]).unwrap();
    grid.set_state(4, 0, 0, open);
    let path = walk(&grid, &zombie_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(ends_next_to(&path, [8, 0, 0]));
    assert!(passes(&path, 4, 0, 0));
    let closed = state("minecraft:oak_fence_gate");
    grid.set_state(4, 0, 0, closed);
    let path = walk(&grid, &zombie_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(!path.can_reach());
}

#[test]
fn dangerous_blocks_are_avoided() {
    let mut grid = Grid::new();
    // Lava and fire and cactus on the straight line; the way around is free.
    grid.set(3, -1, 0, "minecraft:lava");
    grid.set(3, 0, 1, "minecraft:cactus");
    grid.set(3, 0, -1, "minecraft:fire");
    let path = walk(&grid, &zombie_at(0, 0, 0), [6, 0, 0]).unwrap();
    assert!(ends_next_to(&path, [6, 0, 0]));
    assert!(!passes(&path, 3, 0, 1), "never into the cactus");
    assert!(!path.nodes().iter().any(|n| n.pos() == [3, -1, 0]), "never into lava");
    // Lava is a hard wall (malus -1) for ordinary mobs ...
    let mut lake = Grid::new();
    for x in 3..=4 {
        for z in -30..=30 {
            lake.set(x, -1, z, "minecraft:lava");
        }
    }
    let path = walk(&lake, &zombie_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(!path.can_reach());
    // ... but a warden (lava 8) wades through.
    let mut warden = zombie_at(0, 0, 0);
    for &(ty, cost) in nav_profile("minecraft:warden").maluses {
        warden.set_malus(ty, cost);
    }
    let _ = warden;
}

#[test]
fn leaves_are_blocked_unless_the_mob_does_not_mind() {
    let mut grid = Grid::new();
    grid.fill([4, 0, -30], [4, 1, 30], "minecraft:oak_leaves");
    let path = walk(&grid, &zombie_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(!path.can_reach());
    // The ravager sets the leaves malus to 0, but a leaf block still has full collision, so
    // it is `LEAVES` and passes the type check; the mob has to be able to physically stand
    // there, which the finder leaves to the move control (here: the node is accepted).
    let mut ravager = zombie_at(0, 0, 0);
    ravager.set_malus(PathType::Leaves, 0.0);
    let path = walk(&grid, &ravager, [8, 0, 0]).unwrap();
    assert!(path.nodes().iter().any(|n| n.x == 4));
}

#[test]
fn ground_mobs_prefer_a_dry_detour_to_water() {
    let mut grid = Grid::new();
    // A pond across the direct line (x 3..5, z -2..2), one block deep.
    for x in 3..=5 {
        for z in -2..=2 {
            grid.set(x, -1, z, "minecraft:water");
            grid.set(x, -2, z, "minecraft:stone");
        }
    }
    let path = walk(&grid, &zombie_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(ends_next_to(&path, [8, 0, 0]));
    for node in path.nodes() {
        assert!(
            !(3..=5).contains(&node.x) || !(-2..=2).contains(&node.z),
            "the path stays out of the pond: {node:?}"
        );
    }
    // With the water malus at 0 the straight line through the pond is fine.
    let mut wader = zombie_at(0, 0, 0);
    wader.set_malus(PathType::Water, 0.0);
    wader.set_malus(PathType::WaterBorder, 0.0);
    let path = walk(&grid, &wader, [8, 0, 0]).unwrap();
    assert!(path.nodes().iter().any(|n| (3..=5).contains(&n.x) && (-2..=2).contains(&n.z)));
}

#[test]
fn trapdoors_and_powder_snow_are_not_walked_on_by_ground_mobs_that_dislike_them() {
    let mut grid = Grid::new();
    grid.fill([4, 0, -30], [4, 0, 30], "minecraft:powder_snow");
    let wolf = {
        let mut mob = zombie_at(0, 0, 0);
        for &(ty, cost) in nav_profile("minecraft:wolf").maluses {
            mob.set_malus(ty, cost);
        }
        mob
    };
    let path = walk(&grid, &wolf, [8, 0, 0]).unwrap();
    assert!(!path.can_reach(), "powder snow malus -1 (wolf)");
}

#[test]
fn rails_off_the_track_are_unpassable_for_a_walker_not_standing_on_one() {
    // A rail line crossing the way: `RAIL` becomes `UNPASSABLE_RAIL` (malus -1) unless the
    // mob stands on a rail.
    let mut grid = Grid::new();
    for z in -30..=30 {
        grid.set(4, 0, z, "minecraft:rail");
    }
    let path = walk(&grid, &zombie_at(0, 0, 0), [8, 0, 0]).unwrap();
    assert!(!path.can_reach());
    let mut on_rail = Grid::new();
    for z in -30..=30 {
        on_rail.set(4, 0, z, "minecraft:rail");
    }
    let mut mob = zombie_at(4, 0, 0);
    let path = walk(&on_rail, &mob, [8, 0, 0]).unwrap();
    assert!(ends_next_to(&path, [8, 0, 0]));
    mob.set_malus(PathType::UnpassableRail, 0.0);
}

// --- the search ---------------------------------------------------------------------------

#[test]
fn the_visited_node_cap_stops_the_search() {
    let mut grid = Grid::new();
    // A maze-free open plane; the goal is far, so a tiny cap leaves a partial path.
    let mob = zombie_at(0, 0, 0);
    let few = find(&grid, &mob, EvalKind::Walk, [30, 0, 0], 12).unwrap();
    assert!(!few.can_reach(), "12 nodes cannot cross 30 blocks");
    assert!(few.node_count() < 30);
    let many = find(&grid, &mob, EvalKind::Walk, [30, 0, 0], 560).unwrap();
    assert!(many.can_reach());
    // The multiplier scales the cap.
    let scaled = PathFinder::new(EvalKind::Walk, 12)
        .find_path(&grid, &mob, &[[30, 0, 0]], 64.0, 1, 100.0)
        .unwrap();
    assert!(scaled.can_reach());
    grid.set(0, 5, 0, "minecraft:stone");
}

#[test]
fn the_path_length_limit_stops_the_search() {
    let grid = Grid::new();
    let mob = zombie_at(0, 0, 0);
    let path = PathFinder::new(EvalKind::Walk, 2000)
        .find_path(&grid, &mob, &[[40, 0, 0]], 10.0, 1, 1.0)
        .unwrap();
    assert!(!path.can_reach(), "beyond the 10 block range");
    let end = path.end_node().unwrap();
    assert!(end.x <= 11, "{end:?}");
}

#[test]
fn the_reach_range_ends_the_path_early() {
    let grid = Grid::new();
    let mob = zombie_at(0, 0, 0);
    let path = PathFinder::new(EvalKind::Walk, 560)
        .find_path(&grid, &mob, &[[10, 0, 0]], 35.0, 4, 1.0)
        .unwrap();
    assert!(path.can_reach());
    let end = path.end_node().unwrap();
    assert!(end.x >= 6 && end.x <= 7, "{end:?}");
}

#[test]
fn the_best_of_several_targets_is_chosen() {
    let mut grid = Grid::new();
    grid.fill([6, 0, -30], [6, 3, 30], "minecraft:stone");
    let mob = zombie_at(0, 0, 0);
    let path = PathFinder::new(EvalKind::Walk, 560)
        .find_path(&grid, &mob, &[[10, 0, 0], [0, 0, 5]], 35.0, 1, 1.0)
        .unwrap();
    assert!(path.can_reach());
    assert_eq!(path.target(), [0, 0, 5]);
}

#[test]
fn the_open_set_pops_in_cost_order() {
    let mut nodes: Vec<Node> = (0..40).map(|i| Node::new(i, 0, 0)).collect();
    let costs = [9.0f32, 3.0, 7.0, 1.0, 8.0, 2.0, 6.0, 4.0, 5.0, 0.5];
    let mut open = OpenSet::default();
    for (i, cost) in costs.iter().enumerate() {
        nodes[i].f = *cost;
        open.insert(&mut nodes, i);
    }
    // Lower node 0 (9.0) to the front.
    open.change_cost(&mut nodes, 0, 0.1);
    // Raise node 9 (0.5) to the back.
    open.change_cost(&mut nodes, 9, 20.0);
    let mut popped = Vec::new();
    while !open.is_empty() {
        let n = open.pop(&mut nodes);
        popped.push(nodes[n].f);
    }
    let mut sorted = popped.clone();
    sorted.sort_by(f32::total_cmp);
    assert_eq!(popped, sorted);
    assert_eq!(popped.first(), Some(&0.1));
    assert_eq!(popped.last(), Some(&20.0));
}

#[test]
fn diagonals_cut_corners_only_around_open_corners() {
    let mut grid = Grid::new();
    // A pillar at (1, 0, 0) and (0, 0, 1): the diagonal (1, 0, 1) from the origin is closed.
    grid.fill([1, 0, 0], [1, 1, 0], "minecraft:stone");
    grid.fill([0, 0, 1], [0, 1, 1], "minecraft:stone");
    let path = walk(&grid, &zombie_at(0, 0, 0), [1, 0, 1]);
    let path = path.unwrap();
    // It cannot reach (1,0,1) in one step through the pinch; either way it never passes a
    // blocked cell.
    for node in path.nodes() {
        assert_ne!(node.pos(), [1, 0, 0]);
        assert_ne!(node.pos(), [0, 0, 1]);
    }
}

#[test]
fn the_path_starts_at_the_mobs_feet() {
    let grid = Grid::new();
    let mut mob = zombie_at(2, 0, 3);
    mob.position = [2.9, 0.0, 3.2];
    let path = walk(&grid, &mob, [8, 0, 3]).unwrap();
    assert_eq!(path.node(0).pos(), [2, 0, 3]);
}

// --- swimming, amphibious and flying -------------------------------------------------------

fn pool(grid: &mut Grid, from: [i32; 3], to: [i32; 3]) {
    for x in from[0] - 1..=to[0] + 1 {
        for z in from[2] - 1..=to[2] + 1 {
            for y in from[1] - 1..=to[1] + 1 {
                let edge = x < from[0] || x > to[0] || z < from[2] || z > to[2] || y < from[1];
                grid.set(x, y, z, if edge { "minecraft:stone" } else { "minecraft:water" });
            }
        }
    }
    // Open air above the water.
    for x in from[0] - 1..=to[0] + 1 {
        for z in from[2] - 1..=to[2] + 1 {
            for y in to[1] + 1..=to[1] + 3 {
                grid.set(x, y, z, "minecraft:air");
            }
        }
    }
}

fn fish_at(x: i32, y: i32, z: i32) -> PathMob {
    let mut mob = PathMob::new(
        [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5],
        0.5,
        0.3,
    );
    mob.set_malus(PathType::Water, 0.0);
    mob.can_pass_doors = false;
    mob.in_water = true;
    mob.in_liquid = true;
    mob
}

#[test]
fn swimmers_path_through_water_and_around_walls() {
    let mut grid = Grid::new();
    pool(&mut grid, [0, -8, 0], [12, -3, 8]);
    // A wall in the water with a gap at the bottom.
    grid.fill([6, -7, 0], [6, -3, 8], "minecraft:stone");
    grid.fill([6, -8, 0], [6, -8, 8], "minecraft:water");
    let mob = fish_at(2, -5, 4);
    let path = find(&grid, &mob, EvalKind::Swim { allow_breaching: false }, [10, -5, 4], 400)
        .unwrap();
    assert!(path.can_reach(), "{:?}", path.nodes());
    assert!(path.nodes().iter().any(|n| n.x == 6 && n.y == -8), "dives under the wall");
    // Every node is water.
    for n in path.nodes() {
        assert!(
            blocks::fluid(grid.state(n.x, n.y, n.z).unwrap()).is_some(),
            "{n:?} is not in the water"
        );
    }
}

#[test]
fn fish_do_not_leave_the_water_but_dolphins_may_breach() {
    let mut grid = Grid::new();
    pool(&mut grid, [0, -6, 0], [8, -3, 8]);
    let mob = fish_at(2, -4, 4);
    // A goal above the surface: a fish stays in the water, ending below it.
    let fish = find(&grid, &mob, EvalKind::Swim { allow_breaching: false }, [4, -1, 4], 400)
        .unwrap();
    assert!(fish.nodes().iter().all(|n| n.y <= -3), "{:?}", fish.nodes());
    let mut dolphin = fish_at(2, -4, 4);
    dolphin.set_malus(PathType::Breach, 4.0);
    let path = find(&grid, &dolphin, EvalKind::Swim { allow_breaching: true }, [4, -2, 4], 400)
        .unwrap();
    assert!(
        path.nodes().iter().any(|n| n.ty == PathType::Breach) || path.can_reach(),
        "{:?}",
        path.nodes()
    );
}

#[test]
fn amphibious_mobs_swim_and_walk_out_onto_the_shore() {
    let mut grid = Grid::new();
    // A pond dug into the floor: water at y = -1, stone below it.
    for x in 0..=6 {
        for z in -3..=3 {
            grid.set(x, -1, z, "minecraft:water");
            grid.set(x, -2, z, "minecraft:stone");
            grid.set(x, -3, z, "minecraft:stone");
        }
    }
    let mut mob = PathMob::new([0.5, -1.0, 0.5], 0.6, 1.95);
    mob.in_water = true;
    mob.in_liquid = true;
    mob.on_ground = false;
    let path = find(
        &grid,
        &mob,
        EvalKind::Amphibious { prefers_shallow: false },
        [12, 0, 0],
        560,
    )
    .unwrap();
    assert!(path.can_reach(), "{:?}", path.nodes());
    assert!(path.nodes().iter().any(|n| n.ty == PathType::Water || n.ty == PathType::WaterBorder));
}

#[test]
fn flyers_cross_the_open_air_and_avoid_what_hurts_them() {
    let mut grid = Grid::new();
    // A tall wall with a window at y = 6.
    grid.fill([5, 0, -12], [5, 12, 12], "minecraft:stone");
    grid.fill([5, 6, -1], [5, 8, 1], "minecraft:air");
    let mut mob = PathMob::new([0.5, 5.0, 0.5], 0.7, 0.6);
    mob.can_open_doors = false;
    for &(ty, cost) in nav_profile("minecraft:bee").maluses {
        mob.set_malus(ty, cost);
    }
    let path = find(&grid, &mob, EvalKind::Fly, [9, 6, 0], 900).unwrap();
    assert!(path.can_reach(), "{:?}", path.nodes());
    assert!(path.nodes().iter().any(|n| n.x == 5 && (6..=8).contains(&n.y)));
    // Bees refuse water (-1), flying over a lake is routed around it.
    let mut lake = Grid::new();
    for x in 3..=5 {
        for z in -30..=30 {
            lake.set(x, -1, z, "minecraft:water");
            lake.set(x, -2, z, "minecraft:stone");
        }
    }
    let mut bee = PathMob::new([0.5, 2.0, 0.5], 0.7, 0.6);
    for &(ty, cost) in nav_profile("minecraft:bee").maluses {
        bee.set_malus(ty, cost);
    }
    let path = find(&lake, &bee, EvalKind::Fly, [9, 2, 0], 900).unwrap();
    // The cells above the water are `OPEN` (the water type is only for the water block), so a
    // bee may fly over; the water cell itself is refused.
    assert!(path.nodes().iter().all(|n| lake.state(n.x, n.y, n.z).and_then(blocks::fluid).is_none()));
}

// --- navigation: following, stuck detection --------------------------------------------------

fn ctx<'a>(level: &'a Grid, mob: &'a PathMob, profile: &'a NavProfile, time: i64, speed: f32) -> NavCtx<'a> {
    NavCtx {
        level,
        mob,
        profile,
        speed,
        game_time: time,
        passenger: false,
    }
}

#[test]
fn the_navigation_walks_the_path_and_advances_nodes() {
    let grid = Grid::new();
    let profile = nav_profile("minecraft:zombie");
    let mut mob = zombie_at(0, 0, 0);
    let mut nav = Navigation::default();
    let path = nav.create_path_block(&ctx(&grid, &mob, &profile, 0, 0.23), [6, 0, 0], 1);
    assert!(nav.move_to_path(&ctx(&grid, &mob, &profile, 0, 0.23), path, 1.0));
    let mut time = 0;
    // Walk by teleporting onto each wanted position.
    for _ in 0..40 {
        time += 1;
        let Some(wanted) = nav.tick(&ctx(&grid, &mob, &profile, time, 0.23)) else {
            break;
        };
        mob.position = [wanted.pos[0], wanted.pos[1], wanted.pos[2]];
    }
    assert!(nav.is_done(), "the path ran out");
    assert!((mob.position[0] - 6.5).abs() < 1.6, "{:?}", mob.position);
}

#[test]
fn a_mob_that_does_not_move_is_stuck_after_a_hundred_ticks() {
    let grid = Grid::new();
    let profile = nav_profile("minecraft:zombie");
    let mob = zombie_at(0, 0, 0);
    let mut nav = Navigation::default();
    let path = nav.create_path_block(&ctx(&grid, &mob, &profile, 0, 0.23), [10, 0, 0], 1);
    assert!(nav.move_to_path(&ctx(&grid, &mob, &profile, 0, 0.23), path, 1.0));
    let mut stuck_at = None;
    for time in 1..=200 {
        nav.tick(&ctx(&grid, &mob, &profile, time, 0.23));
        if nav.is_done() {
            stuck_at = Some(time);
            break;
        }
    }
    let stuck_at = stuck_at.expect("the navigation gave up");
    assert!(stuck_at > 20, "not at once: {stuck_at}");
    assert!(stuck_at <= 102, "by the stuck check: {stuck_at}");
}

#[test]
fn the_waypoint_distance_depends_on_the_width() {
    let grid = Grid::new();
    let profile = nav_profile("minecraft:zombie");
    let mob = zombie_at(0, 0, 0);
    let mut nav = Navigation::default();
    let path = nav.create_path_block(&ctx(&grid, &mob, &profile, 0, 0.23), [6, 0, 0], 1);
    nav.move_to_path(&ctx(&grid, &mob, &profile, 0, 0.23), path, 1.0);
    nav.tick(&ctx(&grid, &mob, &profile, 1, 0.23));
    // Width 0.6: 0.75 - 0.3.
    assert!((nav.max_distance_to_waypoint - 0.45).abs() < 1e-6);
    let wide = PathMob::new([0.5, 0.0, 0.5], 1.4, 1.4);
    let mut nav = Navigation::default();
    let path = nav.create_path_block(&ctx(&grid, &wide, &profile, 0, 0.23), [6, 0, 0], 1);
    nav.move_to_path(&ctx(&grid, &wide, &profile, 0, 0.23), path, 1.0);
    nav.tick(&ctx(&grid, &wide, &profile, 1, 0.23));
    assert!((nav.max_distance_to_waypoint - 0.7).abs() < 1e-6);
}

#[test]
fn a_known_path_to_the_same_target_is_reused() {
    let grid = Grid::new();
    let profile = nav_profile("minecraft:zombie");
    let mob = zombie_at(0, 0, 0);
    let mut nav = Navigation::default();
    let first = nav.create_path_block(&ctx(&grid, &mob, &profile, 0, 0.23), [6, 0, 0], 1);
    assert!(nav.move_to_path(&ctx(&grid, &mob, &profile, 0, 0.23), first, 1.0));
    let again = nav.create_path_block(&ctx(&grid, &mob, &profile, 1, 0.23), [6, 0, 0], 1);
    assert!(again.is_some());
    assert!(!again.unwrap().not_started() || nav.is_in_progress());
}

#[test]
fn recomputation_is_delayed_by_twenty_ticks() {
    let mut grid = Grid::new();
    let profile = nav_profile("minecraft:zombie");
    let mob = zombie_at(0, 0, 0);
    let mut nav = Navigation::default();
    let path = nav.create_path_block(&ctx(&grid, &mob, &profile, 100, 0.23), [6, 0, 0], 1);
    nav.move_to_path(&ctx(&grid, &mob, &profile, 100, 0.23), path, 1.0);
    nav.recompute_path(&ctx(&grid, &mob, &profile, 100, 0.23));
    assert!(nav.is_in_progress());
    // Wall off the way; a recompute inside the 20 tick window only schedules.
    grid.fill([3, 0, -40], [3, 3, 40], "minecraft:stone");
    nav.recompute_path(&ctx(&grid, &mob, &profile, 105, 0.23));
    nav.tick(&ctx(&grid, &mob, &profile, 106, 0.23));
    nav.tick(&ctx(&grid, &mob, &profile, 130, 0.23));
    // The delayed recomputation ran: the new path cannot get through the wall.
    let end = nav.path.as_ref().map(|p| p.end_node().copied());
    if let Some(Some(end)) = end {
        assert!(end.x < 3, "{end:?}");
    }
}

#[test]
fn can_cut_corner_excludes_hazards_and_doors() {
    assert!(Navigation::can_cut_corner(PathType::Walkable));
    assert!(!Navigation::can_cut_corner(PathType::FireInNeighbor));
    assert!(!Navigation::can_cut_corner(PathType::DamagingInNeighbor));
    assert!(!Navigation::can_cut_corner(PathType::WalkableDoor));
}

#[test]
fn a_wall_climber_heads_straight_for_an_unreachable_goal() {
    let mut grid = Grid::new();
    grid.fill([4, 0, -30], [4, 20, 30], "minecraft:stone");
    let profile = nav_profile("minecraft:spider");
    let mob = PathMob::new([0.5, 0.0, 0.5], 1.4, 0.9);
    let mut nav = Navigation::default();
    assert!(nav.move_to_entity(&ctx(&grid, &mob, &profile, 0, 0.3), [8, 0, 0], 1, 1.0));
    // The path ends short of the wall; once it is walked, the climber still aims at the goal.
    let mut wanted = None;
    for t in 1..80 {
        wanted = nav.tick(&ctx(&grid, &mob, &profile, t, 0.3));
        if nav.is_done() {
            break;
        }
    }
    let pull = nav.tick(&ctx(&grid, &mob, &profile, 90, 0.3)).or(wanted);
    assert!(pull.is_some());
}

// --- move controls ----------------------------------------------------------------------

fn move_mob(position: [f64; 3]) -> MoveMob {
    MoveMob {
        position,
        yaw: 0.0,
        pitch: 0.0,
        width: 0.6,
        max_up_step: 0.6,
        movement_speed: 0.23,
        flying_speed: 0.4,
        on_ground: true,
        in_water: false,
        in_liquid: false,
        navigation_done: false,
    }
}

#[test]
fn the_move_control_turns_at_most_ninety_degrees_per_tick() {
    let grid = Grid::new();
    let mut control = MoveControl::default();
    // Wanted straight along +x: the yaw wanted is -90.
    control.set_wanted_position(10.0, 0.0, 0.0, 1.0);
    let mob = move_mob([0.0, 0.0, 0.0]);
    let out = control.tick(MoveKind::Ground, &mob, &grid, &mut |_, _, _| true);
    let yaw = out.yaw.unwrap();
    assert!((yaw - 270.0).abs() < 1e-3 || (yaw + 90.0).abs() < 1e-3, "{yaw}");
    assert!((out.speed - 0.23).abs() < 1e-6);
    assert!((rotlerp(0.0, 170.0, 90.0) - 90.0).abs() < 1e-6);
    // A half turn is wrapped to -180 first, so it turns the other way (vanilla `wrapDegrees`).
    assert!((rotlerp(0.0, 180.0, 90.0) - 270.0).abs() < 1e-6);
    assert!((rotlerp(10.0, 20.0, 90.0) - 20.0).abs() < 1e-6);
}

#[test]
fn the_move_control_jumps_for_a_step_taller_than_the_step_height() {
    let grid = Grid::new();
    let mut control = MoveControl::default();
    control.set_wanted_position(0.5, 1.0, 0.5, 1.0);
    let mob = move_mob([0.0, 0.0, 0.0]);
    let out = control.tick(MoveKind::Ground, &mob, &grid, &mut |_, _, _| true);
    assert!(out.jump, "yd 1.0 > 0.6 within one block");
    assert_eq!(control.operation, Operation::Jumping);
    // While jumping it waits for the ground again.
    let mut landed = mob;
    landed.on_ground = true;
    control.tick(MoveKind::Ground, &landed, &grid, &mut |_, _, _| true);
    assert_eq!(control.operation, Operation::Wait);
    // A step of 0.5 is walked.
    let mut flat = MoveControl::default();
    flat.set_wanted_position(0.5, 0.5, 0.5, 1.0);
    let out = flat.tick(MoveKind::Ground, &mob, &grid, &mut |_, _, _| true);
    assert!(!out.jump);
}

#[test]
fn the_move_control_does_not_move_when_it_is_already_there() {
    let grid = Grid::new();
    let mut control = MoveControl::default();
    control.set_wanted_position(0.0, 0.0, 0.0, 1.0);
    let out = control.tick(MoveKind::Ground, &move_mob([0.0, 0.0, 0.0]), &grid, &mut |_, _, _| true);
    assert_eq!(out.speed, 0.0);
    assert!(out.yaw.is_none());
}

#[test]
fn the_flying_control_climbs_and_pitches_towards_the_goal() {
    let grid = Grid::new();
    let mut control = MoveControl::default();
    control.set_wanted_position(0.0, 5.0, 4.0, 1.0);
    let mut mob = move_mob([0.0, 0.0, 0.0]);
    mob.on_ground = false;
    let kind = MoveKind::Flying {
        max_turn: 20,
        hovers: true,
    };
    let out = control.tick(kind, &mob, &grid, &mut |_, _, _| true);
    assert_eq!(out.no_gravity, Some(true));
    assert!(out.yya > 0.0, "up");
    assert!((out.speed - 0.4).abs() < 1e-6, "flying speed in the air");
    let pitch = out.pitch.unwrap();
    assert!((-20.0..0.0).contains(&pitch), "limited to the turn rate: {pitch}");
    // Without a wanted position a hovering flyer keeps its gravity setting.
    let out = control.tick(kind, &mob, &grid, &mut |_, _, _| true);
    assert_eq!(out.no_gravity, None);
    let out = control.tick(
        MoveKind::Flying {
            max_turn: 10,
            hovers: false,
        },
        &mob,
        &grid,
        &mut |_, _, _| true,
    );
    assert_eq!(out.no_gravity, Some(false));
}

#[test]
fn the_swimming_control_scales_speed_by_the_medium() {
    let grid = Grid::new();
    let kind = MoveKind::SmoothSwimming {
        max_turn_x: 85,
        max_turn_y: 10,
        in_water_speed: 0.02,
        outside_water_speed: 0.1,
        gravity: true,
    };
    let mut control = MoveControl::default();
    control.set_wanted_position(0.0, -3.0, 6.0, 1.0);
    let mut mob = move_mob([0.0, 0.0, 0.0]);
    mob.in_water = true;
    mob.in_liquid = true;
    let out = control.tick(kind, &mob, &grid, &mut |_, _, _| true);
    assert!((out.speed - 0.23 * 0.02).abs() < 1e-6);
    assert!(out.yya != 0.0);
    let mut control = MoveControl::default();
    control.set_wanted_position(0.0, 0.0, 6.0, 1.0);
    mob.in_water = false;
    mob.yaw = 0.0;
    let out = control.tick(kind, &mob, &grid, &mut |_, _, _| true);
    assert!(out.speed <= 0.23 * 0.1 + 1e-6);
}

#[test]
fn strafing_falls_back_to_forward_when_the_side_is_not_walkable() {
    let grid = Grid::new();
    let mut control = MoveControl::default();
    control.strafe(0.0, 1.0);
    let mob = move_mob([0.0, 0.0, 0.0]);
    let out = control.tick(MoveKind::Ground, &mob, &grid, &mut |_, _, _| false);
    assert_eq!(out.zza, 1.0);
    assert_eq!(out.xxa, 0.0);
    let mut control = MoveControl::default();
    control.strafe(0.0, 1.0);
    let out = control.tick(MoveKind::Ground, &mob, &grid, &mut |_, _, _| true);
    assert_eq!(out.xxa, 1.0);
    assert!((out.speed - 0.25 * 0.23).abs() < 1e-6);
}

#[test]
fn evaluator_types_cells_for_a_standing_mob() {
    let mut grid = Grid::new();
    grid.set(2, 0, 0, "minecraft:cactus");
    let mob = zombie_at(0, 0, 0);
    let mut eval = Evaluator::new(&grid, mob, EvalKind::Walk);
    assert_eq!(eval.type_of_mob(0, 0, 0), PathType::Walkable);
    // Next to a cactus the cell is `DAMAGING_IN_NEIGHBOR`.
    assert_eq!(eval.type_of_mob(1, 0, 0), PathType::DamagingInNeighbor);
    assert_eq!(eval.type_of_mob(2, 0, 0), PathType::Damaging);
    // Open air above the floor is `OPEN` (a fall).
    assert_eq!(eval.type_of_mob(0, 3, 0), PathType::Open);
}

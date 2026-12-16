//! Dropped items: physics, collisions, determinism, pickup, merging, expiry, fan-out, spawning.
//!
//! The player of a flat-world test stands at (0.5, -60, 0.5); items that must not be picked up
//! are spawned around (8.5, y, 8.5), the ones that must be at the player's feet around (0.5, -60,
//! 0.5). Item physics is cheap, so the long tests simply tick.

use super::*;
use crate::session::{EntitySpawn, HEAD_SLOT, ItemMeta, MAIN_INVENTORY_SLOTS, OFFHAND_SLOT};

const FLOOR: f64 = -60.0;
/// Pickup delay that never runs out within a test.
const NEVER: u32 = 1_000_000;

fn pos(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

fn vel(x: f64, y: f64, z: f64) -> Velocity {
    Velocity { x, y, z }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1.0e-9
}

fn block(name: &str) -> BlockState {
    composter_data::blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

/// A game with one loaded player (view distance 2) standing at the spawn.
fn world() -> (Game, Client) {
    let mut g = game(4, 6);
    let c = loaded(&mut g, "alice", 2);
    (g, c)
}

fn spawn(g: &mut Game, at: Position, name: &str, n: u8, v: Velocity, delay: u32) -> i32 {
    g.spawn_item_raw(at, stack(name, n), v, delay)
        .expect("item spawned")
}

/// A resting, unpickable item at the far corner.
fn far(g: &mut Game, x: f64, name: &str, n: u8) -> i32 {
    spawn(g, pos(x, FLOOR, 8.5), name, n, vel(0.0, 0.0, 0.0), NEVER)
}

fn it(g: &Game, id: i32) -> &ItemEntity {
    g.items.get(&id).expect("item exists")
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

#[test]
fn a_velocity_only_update_preserves_ground_state_for_prediction() {
    let (mut g, mut c) = world();
    let id = far(&mut g, 8.5, "minecraft:stone", 1);
    run(&mut g, 10);
    c.drain();
    // Lifting a resting item changes its ground flag: send the full move first.
    assert!(CoreApi::set_entity_velocity(&mut g, id, vel(0.0, 0.4, 0.0)));
    g.sync_entities();
    let updates = c.drain();
    assert_eq!(moves_of(&updates, id), [(pos(8.5, FLOOR, 8.5), false)]);
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::EntityVelocity {
        entity_id, prediction_ground: None, ..
    } if *entity_id == id)));
    // An extension changes an airborne item's velocity before its next physics step:
    // no spatial change or second ground transition, so only the prediction is dirty.
    let impulse = vel(0.35, 0.4, 0.0);
    assert!(CoreApi::set_entity_velocity(&mut g, id, impulse));
    g.sync_entities();
    let updates = c.drain();
    assert!(moves_of(&updates, id).is_empty());
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::EntityVelocity {
        entity_id, velocity, prediction_ground: Some(false)
    } if *entity_id == id && *velocity == impulse)));
    g.sync_entities();
    assert!(!c.drain().iter().any(|u| matches!(u, ViewUpdate::EntityVelocity { .. })));
}

fn moves_of(updates: &[ViewUpdate], id: i32) -> Vec<(Position, bool)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntityMove {
                entity_id,
                position,
                on_ground,
                ..
            } if *entity_id == id => Some((*position, *on_ground)),
            _ => None,
        })
        .collect()
}

fn pickups_of(updates: &[ViewUpdate], id: i32) -> Vec<(i32, u8)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::ItemPickup {
                item,
                collector,
                count,
            } if *item == id => Some((*collector, *count)),
            _ => None,
        })
        .collect()
}

fn item_updates(updates: &[ViewUpdate], id: i32) -> Vec<(i32, u8)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntityItem { entity_id, stack } if *entity_id == id => {
                Some((*entity_id, stack.count))
            }
            _ => None,
        })
        .collect()
}

fn spawns(updates: &[ViewUpdate]) -> Vec<EntitySpawn> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntitySpawn(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

/// `n` free-fall ticks of an item: (y, vy) after each tick (gravity, move, drag).
fn fall(y0: f64, vy0: f64, n: usize) -> Vec<(f64, f64)> {
    let (mut y, mut vy) = (y0, vy0);
    let mut out = Vec::new();
    for _ in 0..n {
        vy -= 0.04;
        y += vy;
        vy *= 0.98;
        out.push((y, vy));
    }
    out
}

fn fill_main(g: &mut Game, c: &Client, name: &str) {
    for s in 0..MAIN_INVENTORY_SLOTS {
        give(g, c, Slot::Inventory(s), some_stack(name, 64));
    }
}

fn count_of(g: &Game, c: &Client, name: &str) -> u32 {
    let id = item_id(name);
    player(g, c)
        .inventory
        .iter()
        .flatten()
        .filter(|s| s.item == id)
        .map(|s| u32::from(s.count))
        .sum()
}

// ---------------------------------------------------------------------------------------------
// physics
// ---------------------------------------------------------------------------------------------

#[test]
fn free_fall_matches_hand_computed_vanilla_values() {
    let (mut g, mut c) = world();
    let id = spawn(
        &mut g,
        pos(8.5, -40.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    // Hand computed: v1 = -0.04, y1 = -40.04, then drag 0.98: -0.0392; v2 = -0.0792,
    // y2 = -40.1192, drag: -0.077616; v3 = -0.117616, y3 = -40.236816.
    step(&mut g);
    assert!(near(it(&g, id).position.y, -40.04));
    assert!(near(it(&g, id).velocity.y, -0.0392));
    step(&mut g);
    assert!(near(it(&g, id).position.y, -40.1192));
    assert!(near(it(&g, id).velocity.y, -0.077616));
    step(&mut g);
    assert!(near(it(&g, id).position.y, -40.236816));
    assert!(!it(&g, id).on_ground);
    // The model agrees for a longer fall, and the observer receives every tick's position.
    c.drain();
    let model = fall(it(&g, id).position.y, it(&g, id).velocity.y, 10);
    let mut seen = Vec::new();
    for _ in 0..10 {
        step(&mut g);
        seen.extend(moves_of(&c.drain(), id));
    }
    assert_eq!(seen.len(), 10, "one EntityMove per tick while falling");
    for ((p, on_ground), (y, _)) in seen.iter().zip(&model) {
        assert!(near(p.y, *y));
        assert!(!on_ground);
        assert!(near(p.x, 8.5) && near(p.z, 8.5));
    }
}

#[test]
fn air_drag_slows_horizontal_velocity_by_098_per_tick() {
    let (mut g, _c) = world();
    let id = spawn(
        &mut g,
        pos(8.5, -40.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.5, 0.0, -0.25),
        NEVER,
    );
    step(&mut g);
    assert!(near(it(&g, id).position.x, 9.0));
    assert!(near(it(&g, id).position.z, 8.25));
    assert!(near(it(&g, id).velocity.x, 0.49));
    assert!(near(it(&g, id).velocity.z, -0.245));
    step(&mut g);
    assert!(near(it(&g, id).position.x, 9.49));
    assert!(near(it(&g, id).position.z, 8.005));
}

#[test]
fn an_item_lands_on_the_grass_and_rests_exactly_on_its_surface() {
    let (mut g, mut c) = world();
    let id = spawn(
        &mut g,
        pos(8.5, -58.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    let mut landed_at = None;
    for t in 1..=40 {
        step(&mut g);
        if it(&g, id).on_ground && landed_at.is_none() {
            landed_at = Some(t);
        }
        // A normal block does not bounce an item: after landing it never rises again.
        assert!(landed_at.is_none() || it(&g, id).position.y <= FLOOR + 1.0e-9);
    }
    assert!(landed_at.is_some(), "the item reaches the floor");
    assert!(
        near(it(&g, id).position.y, FLOOR),
        "{}",
        it(&g, id).position.y
    );
    let moves = moves_of(&c.drain(), id);
    let (last, on_ground) = *moves.last().expect("moves were sent while falling");
    assert!(on_ground, "the landing is the last thing observers hear");
    assert!(near(last.y, FLOOR));
}

#[test]
fn a_landed_item_stops_sending_moves_until_the_floor_goes() {
    let (mut g, mut c) = world();
    let id = spawn(
        &mut g,
        pos(8.5, -58.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    run(&mut g, 30);
    assert!(it(&g, id).on_ground);
    c.drain();
    // Many ticks, including every fourth one on which a resting item is re-examined.
    for _ in 0..200 {
        step(&mut g);
        let updates = c.drain();
        assert!(
            moves_of(&updates, id).is_empty(),
            "a resting item is silent"
        );
        assert!(
            updates
                .iter()
                .all(|u| !matches!(u, ViewUpdate::EntityVelocity { .. }))
        );
    }
    // Break the block below: the item notices within 4 ticks and falls into the hole.
    assert!(CoreApi::set_block(
        &mut g,
        BlockPos::new(8, -61, 8),
        BlockState::AIR
    ));
    c.drain();
    let mut first_move = None;
    for t in 1..=4 {
        step(&mut g);
        if !moves_of(&c.drain(), id).is_empty() && first_move.is_none() {
            first_move = Some(t);
        }
    }
    assert!(
        first_move.is_some(),
        "the item reacted to the missing floor within 4 ticks"
    );
    assert!(it(&g, id).position.y < FLOOR);
    run(&mut g, 30);
    // The next floor is the dirt below the grass.
    assert!(
        near(it(&g, id).position.y, -61.0),
        "{}",
        it(&g, id).position.y
    );
    assert!(it(&g, id).on_ground);
}

#[test]
fn ground_friction_on_grass_is_06_times_the_air_drag() {
    let (mut g, _c) = world();
    let id = spawn(
        &mut g,
        pos(8.5, FLOOR, 8.5),
        "minecraft:stone",
        1,
        vel(0.2, 0.0, 0.0),
        NEVER,
    );
    let mut x = 8.5;
    let mut v = 0.2;
    for t in 1..=6 {
        step(&mut g);
        x += v;
        v *= 0.98 * 0.6;
        assert!(near(it(&g, id).position.x, x), "tick {t}");
        assert!(near(it(&g, id).velocity.x, v), "tick {t}");
        assert!(it(&g, id).on_ground);
    }
}

#[test]
fn ice_is_more_slippery_than_grass() {
    let (mut g, _c) = world();
    for x in 7..=12 {
        assert!(CoreApi::set_block(
            &mut g,
            BlockPos::new(x, -61, 8),
            block("minecraft:packed_ice")
        ));
    }
    let on_ice = spawn(
        &mut g,
        pos(8.5, FLOOR, 8.5),
        "minecraft:stone",
        1,
        vel(0.2, 0.0, 0.0),
        NEVER,
    );
    let on_grass = spawn(
        &mut g,
        pos(8.5, FLOOR, 12.5),
        "minecraft:stone",
        1,
        vel(0.2, 0.0, 0.0),
        NEVER,
    );
    run(&mut g, 3);
    // 0.98 * 0.98 per tick on ice, 0.98 * 0.6 on grass.
    assert!(near(
        it(&g, on_ice).velocity.x,
        0.2 * (0.98f64 * 0.98).powi(3)
    ));
    assert!(near(
        it(&g, on_grass).velocity.x,
        0.2 * (0.98f64 * 0.6).powi(3)
    ));
}

#[test]
fn a_sliding_item_comes_to_rest_and_then_stays_quiet() {
    let (mut g, mut c) = world();
    let id = spawn(
        &mut g,
        pos(8.5, FLOOR, 8.5),
        "minecraft:stone",
        1,
        vel(0.2, 0.0, 0.0),
        NEVER,
    );
    run(&mut g, 300);
    let at = it(&g, id).position;
    assert!(at.x > 8.5 + 0.2 && at.x < 8.5 + 0.2 / (1.0 - 0.588) + 0.01);
    c.drain();
    for _ in 0..60 {
        step(&mut g);
        assert!(moves_of(&c.drain(), id).is_empty());
    }
    assert_eq!(it(&g, id).position, at);
}

#[test]
fn a_solid_wall_stops_an_item_and_zeroes_that_velocity() {
    let (mut g, _c) = world();
    for y in [-60, -59] {
        assert!(CoreApi::set_block(
            &mut g,
            BlockPos::new(10, y, 8),
            block("minecraft:stone")
        ));
    }
    let id = spawn(
        &mut g,
        pos(8.5, FLOOR, 8.5),
        "minecraft:stone",
        1,
        vel(1.0, 0.0, 0.0),
        NEVER,
    );
    for _ in 0..10 {
        step(&mut g);
        // The box is 0.25 wide: its east face touches the wall at x = 10.
        assert!(it(&g, id).position.x <= 9.875 + 1.0e-9);
    }
    assert!(near(it(&g, id).position.x, 9.875));
    assert!(near(it(&g, id).velocity.x, 0.0));
    assert!(near(it(&g, id).position.z, 8.5));
}

#[test]
fn a_wall_on_the_z_axis_works_the_same_way() {
    let (mut g, _c) = world();
    assert!(CoreApi::set_block(
        &mut g,
        BlockPos::new(8, -60, 6),
        block("minecraft:stone")
    ));
    let id = spawn(
        &mut g,
        pos(8.5, FLOOR, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, -1.0),
        NEVER,
    );
    run(&mut g, 10);
    assert!(near(it(&g, id).position.z, 7.0 + 0.125));
}

#[test]
fn a_ceiling_stops_an_item_thrown_upwards() {
    let (mut g, _c) = world();
    assert!(CoreApi::set_block(
        &mut g,
        BlockPos::new(8, -58, 8),
        block("minecraft:stone")
    ));
    let id = spawn(
        &mut g,
        pos(8.5, -59.5, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.5, 0.0),
        NEVER,
    );
    let mut top = f64::MIN;
    let mut hit = false;
    for _ in 0..12 {
        step(&mut g);
        let y = it(&g, id).position.y;
        top = top.max(y);
        // The top of the box (y + 0.25) never enters the stone starting at -58.
        assert!(y + 0.25 <= -58.0 + 1.0e-9);
        hit |= near(y + 0.25, -58.0) && near(it(&g, id).velocity.y, 0.0);
    }
    assert!(
        hit,
        "the item touched the ceiling and lost its upward speed"
    );
    assert!(near(top, -58.25));
}

#[test]
fn slabs_stairs_and_fences_use_their_real_collision_boxes() {
    let (mut g, _c) = world();
    let slab = |kind: &str| {
        composter_data::blocks::state_from_properties(
            "minecraft:stone_slab",
            &[("type", kind), ("waterlogged", "false")],
        )
        .expect("slab state")
    };
    // Bottom slab on the grass: the surface is half a block above the floor.
    let bottom = slab("bottom");
    assert!(CoreApi::set_block(&mut g, BlockPos::new(8, -60, 8), bottom));
    // Top slab: the lower half is free but the item cannot pass the upper half.
    let top = slab("top");
    assert!(CoreApi::set_block(&mut g, BlockPos::new(10, -60, 8), top));
    // The fence post is 1.5 blocks high.
    let fence = block("minecraft:oak_fence");
    assert!(CoreApi::set_block(&mut g, BlockPos::new(12, -60, 8), fence));
    let max_y = |s: BlockState| {
        composter_data::blocks::collision_boxes(s)
            .iter()
            .map(|b| b.max_y)
            .fold(0.0, f64::max)
    };
    assert_eq!(max_y(bottom), 0.5);
    assert_eq!(max_y(top), 1.0);
    assert_eq!(max_y(fence), 1.5);
    let on_bottom = spawn(
        &mut g,
        pos(8.5, -57.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    let on_top = spawn(
        &mut g,
        pos(10.5, -57.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    let on_fence = spawn(
        &mut g,
        pos(12.5, -57.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    run(&mut g, 40);
    assert!(near(it(&g, on_bottom).position.y, FLOOR + 0.5));
    assert!(near(it(&g, on_top).position.y, FLOOR + 1.0));
    assert!(near(it(&g, on_fence).position.y, FLOOR + 1.5));
    for id in [on_bottom, on_top, on_fence] {
        assert!(it(&g, id).on_ground);
    }
}

#[test]
fn a_stair_has_a_low_and_a_high_part() {
    let (mut g, _c) = world();
    let stairs = block("minecraft:stone_stairs");
    assert!(CoreApi::set_block(&mut g, BlockPos::new(8, -60, 8), stairs));
    assert!(CoreApi::set_block(
        &mut g,
        BlockPos::new(12, -60, 8),
        stairs
    ));
    let boxes = composter_data::blocks::collision_boxes(stairs);
    let high = boxes.iter().find(|b| b.max_y == 1.0).expect("a high part");
    let low = boxes
        .iter()
        .find(|b| b.min_y == 0.0 && b.max_y == 0.5)
        .expect("the base");
    // A point above the high part, and one above the base but outside the high part.
    let hx = 8.0 + (high.min_x + high.max_x) / 2.0;
    let hz = 8.0 + (high.min_z + high.max_z) / 2.0;
    let lz = if high.min_z > 0.0 {
        8.0 + high.min_z / 2.0
    } else {
        8.0 + (high.max_z + 1.0) / 2.0
    };
    assert!(low.min_x == 0.0 && low.max_x == 1.0);
    let on_high = spawn(
        &mut g,
        pos(hx, -57.0, hz),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    let on_low = spawn(
        &mut g,
        pos(hx + 4.0, -57.0, lz),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    run(&mut g, 40);
    assert!(near(it(&g, on_high).position.y, FLOOR + 1.0));
    assert!(near(it(&g, on_low).position.y, FLOOR + 0.5));
}

#[test]
fn an_item_inside_a_block_is_pushed_towards_free_space() {
    let (mut g, _c) = world();
    assert!(CoreApi::set_block(
        &mut g,
        BlockPos::new(8, -60, 8),
        block("minecraft:stone")
    ));
    // Right in the middle of a stone block standing on the grass: all four sides and the top
    // are free; Java checks the north face first when distances tie.
    let id = spawn(
        &mut g,
        pos(8.5, -59.8, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    step(&mut g);
    let first = it(&g, id).position;
    assert!(first.z < 8.5 - 0.09 && first.z >= 8.5 - 0.31, "{first:?}");
    assert!(near(first.x, 8.5));
    let mut out = false;
    for _ in 0..15 {
        step(&mut g);
        let p = it(&g, id).position;
        let inside = p.x + 0.125 > 8.0
            && p.x - 0.125 < 9.0
            && p.z + 0.125 > 8.0
            && p.z - 0.125 < 9.0
            && p.y + 0.25 > -60.0
            && p.y < -59.0;
        out |= !inside;
    }
    assert!(out, "the item left the block");
}

#[test]
fn an_item_in_a_block_with_only_the_top_free_is_pushed_up() {
    let (mut g, _c) = world();
    // Inside the grass block at (8, -61, 8): the neighbours are grass, the block above is air.
    let id = spawn(
        &mut g,
        pos(8.5, -60.5, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    step(&mut g);
    let rise = it(&g, id).position.y + 60.5;
    assert!((0.1..0.3).contains(&rise), "rise {rise}");
    assert!(near(it(&g, id).position.x, 8.5) && near(it(&g, id).position.z, 8.5));
    run(&mut g, 20);
    assert!(
        it(&g, id).position.y >= FLOOR - 1.0e-9,
        "ends up on top of the grass"
    );
}

#[test]
fn water_removes_gravity_and_slows_the_item() {
    let (mut g, _c) = world();
    for y in -60..=-50 {
        assert!(CoreApi::set_block(
            &mut g,
            BlockPos::new(8, y, 8),
            block("minecraft:water")
        ));
    }
    let id = spawn(
        &mut g,
        pos(8.5, -55.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.5, 0.0, 0.0),
        NEVER,
    );
    step(&mut g);
    // vx * 0.99 (water), move, drag 0.98; vy = 0.0005 (no gravity), move, drag.
    assert!(near(it(&g, id).position.x, 8.5 + 0.5 * 0.99));
    assert!(near(it(&g, id).position.y, -55.0 + 0.0005));
    assert!(near(it(&g, id).velocity.y, 0.0005 * 0.98));
    let mut last = it(&g, id).position.y;
    // It drifted out sideways after one tick; a second item floats in the middle of the pool.
    let mid = spawn(
        &mut g,
        pos(8.5, -55.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    for _ in 0..10 {
        step(&mut g);
        let y = it(&g, mid).position.y;
        assert!(y >= last - 1.0e-9 || last == it(&g, id).position.y);
        assert!(y >= -55.0);
        last = y;
    }
    assert!(it(&g, mid).position.y > -55.0, "it rises slowly");
    // Outside the water the same item falls.
    let air = spawn(
        &mut g,
        pos(8.5, -45.0, 12.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    step(&mut g);
    assert!(near(it(&g, air).position.y, -45.04));
}

#[test]
fn lava_slows_harder_than_water() {
    let (mut g, _c) = world();
    assert!(CoreApi::set_block(
        &mut g,
        BlockPos::new(8, -55, 8),
        block("minecraft:lava")
    ));
    let id = spawn(
        &mut g,
        pos(8.5, -55.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.5, 0.0, 0.0),
        NEVER,
    );
    step(&mut g);
    assert!(near(it(&g, id).position.x, 8.5 + 0.5 * 0.95));
    assert!(near(it(&g, id).position.y, -55.0 + 0.0005));
}

#[test]
fn below_the_world_an_item_is_removed_and_observers_are_told() {
    let (mut g, mut c) = world();
    // Void: `WORLD_MIN_Y - 64` = -128. Nothing collides below the world, so it just falls.
    let start = -127.95;
    let id = spawn(
        &mut g,
        pos(8.5, start, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    let model = fall(start, 0.0, 10);
    let removed_at = model
        .iter()
        .position(|(y, _)| *y < -128.0)
        .expect("falls below")
        + 1;
    assert_eq!(removed_at, 2);
    for t in 1..removed_at {
        step(&mut g);
        assert!(g.items.contains_key(&id), "still there at tick {t}");
    }
    c.drain();
    step(&mut g);
    assert!(!g.items.contains_key(&id));
    // It was never shown (it spawned and died within two ticks of one that sent the spawn);
    // an item that was visible gets a despawn.
    let visible = spawn(
        &mut g,
        pos(8.5, -127.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    step(&mut g);
    assert!(spawn_ids(&c.drain()).contains(&visible));
    let ticks_left = fall(-127.04, -0.0392, 10)
        .iter()
        .position(|(y, _)| *y < -128.0)
        .unwrap()
        + 1;
    run(&mut g, ticks_left - 1);
    assert!(g.items.contains_key(&visible));
    c.drain();
    step(&mut g);
    assert!(!g.items.contains_key(&visible));
    assert_eq!(despawned(&c.drain()), vec![visible]);
}

#[test]
fn an_unloaded_neighbour_chunk_acts_as_a_solid_wall() {
    let (mut g, _c) = world();
    let beyond = ChunkPos { x: 3, z: 0 };
    assert!(
        !g.chunks.is_loaded(beyond),
        "chunk 3 is outside the view of distance 2"
    );
    assert!(g.chunks.is_loaded(ChunkPos { x: 2, z: 0 }));
    let id = spawn(
        &mut g,
        pos(47.0, FLOOR, 8.5),
        "minecraft:stone",
        1,
        vel(1.0, 0.0, 0.0),
        NEVER,
    );
    run(&mut g, 6);
    assert!(
        near(it(&g, id).position.x, 48.0 - 0.125),
        "{}",
        it(&g, id).position.x
    );
    assert!(near(it(&g, id).velocity.x, 0.0));
    assert!(g.items.contains_key(&id));
}

// ---------------------------------------------------------------------------------------------
// determinism
// ---------------------------------------------------------------------------------------------

/// The complete state of every item entity, as text.
fn items_state(g: &Game) -> String {
    let mut out = String::new();
    for it in g.items.values() {
        out += &format!(
            "{} {} {:?} {:016x},{:016x},{:016x} {:016x},{:016x},{:016x} {} {} {} {} {}\n",
            it.id,
            it.uuid,
            it.stack,
            it.position.x.to_bits(),
            it.position.y.to_bits(),
            it.position.z.to_bits(),
            it.velocity.x.to_bits(),
            it.velocity.y.to_bits(),
            it.velocity.z.to_bits(),
            it.yaw,
            it.on_ground,
            it.ticks,
            it.age,
            it.pickup_delay
        );
    }
    out
}

fn scenario(seed: i64, ticks: usize) -> String {
    let config = CoreConfig {
        seed,
        ..config(4, 4)
    };
    let mut g = game_with(
        config,
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let c = loaded(&mut g, "alice", 2);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:cobblestone", 20),
    );
    for (i, (x, y, z)) in [(3, -55, 3), (4, -55, 3), (3, -55, 4), (-5, -58, 6)]
        .iter()
        .enumerate()
    {
        g.spawn_block_drop(
            BlockPos::new(*x, *y, *z),
            stack("minecraft:dirt", 1 + i as u8),
        );
    }
    c.send(ClientAction::DropItems {
        from: Slot::Inventory(0),
        count: 5,
    });
    run(&mut g, ticks);
    items_state(&g)
}

#[test]
fn the_same_seed_and_inputs_give_bit_identical_items() {
    let a = scenario(42, 60);
    let b = scenario(42, 60);
    assert!(!a.is_empty());
    assert_eq!(a, b);
    // Also while they are still flying.
    assert_eq!(scenario(42, 3), scenario(42, 3));
}

#[test]
fn another_seed_gives_other_offsets_and_uuids() {
    assert_ne!(scenario(42, 60), scenario(43, 60));
}

// ---------------------------------------------------------------------------------------------
// pickup
// ---------------------------------------------------------------------------------------------

type Events = Arc<Mutex<Vec<Event>>>;

/// A scripted game that records the item-related events.
fn recording() -> (Game, Events) {
    let events: Events = Arc::default();
    let sink = Arc::clone(&events);
    let (g, _log) = scripted(move |_, e| {
        if matches!(
            e,
            Event::ItemSpawn { .. } | Event::PlayerDropItem { .. } | Event::PlayerPickupItem { .. }
        ) {
            sink.lock().unwrap().push(e.clone());
        }
    });
    (g, events)
}

fn feet(g: &mut Game, name: &str, n: u8, delay: u32) -> i32 {
    spawn(g, pos(0.5, FLOOR, 0.5), name, n, vel(0.0, 0.0, 0.0), delay)
}

#[test]
fn a_block_drop_is_picked_up_exactly_when_its_delay_of_10_ends() {
    let (mut g, mut c) = world();
    let id = feet(
        &mut g,
        "minecraft:dirt",
        3,
        crate::game::items::BLOCK_DROP_DELAY,
    );
    assert_eq!(crate::game::items::BLOCK_DROP_DELAY, 10);
    for t in 1..=9 {
        step(&mut g);
        assert!(g.items.contains_key(&id), "not yet at tick {t}");
        assert_eq!(it(&g, id).pickup_delay, 10 - t);
    }
    assert_eq!(count_of(&g, &c, "minecraft:dirt"), 0);
    step(&mut g);
    assert!(!g.items.contains_key(&id));
    assert_eq!(count_of(&g, &c, "minecraft:dirt"), 3);
    assert_eq!(player(&g, &c).inventory[0], some_stack("minecraft:dirt", 3));
    let slots = set_slots(&c.drain());
    assert_eq!(
        slots,
        vec![(Slot::Inventory(0), some_stack("minecraft:dirt", 3))]
    );
}

#[test]
fn a_thrown_stack_cannot_be_taken_back_for_40_ticks_then_can() {
    let (mut g, events) = recording();
    let mut c = loaded(&mut g, "alice", 2);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    // Look straight down so that the item stays at the player's feet.
    player_mut(&mut g, &c).rotation = Rotation {
        yaw: 0.0,
        pitch: 90.0,
    };
    c.drain();
    c.send(ClientAction::DropItems {
        from: Slot::Inventory(0),
        count: 5,
    });
    step(&mut g); // the throw and the first tick of the item
    assert_eq!(g.items.len(), 1);
    let id = *g.items.keys().next().unwrap();
    assert_eq!(crate::game::items::THROW_DELAY, 40);
    assert_eq!(it(&g, id).pickup_delay, 39);
    assert_eq!(player(&g, &c).inventory[0], None);
    for t in 2..=39 {
        step(&mut g);
        assert!(g.items.contains_key(&id), "still lying at tick {t}");
    }
    assert_eq!(count_of(&g, &c, "minecraft:stone"), 0);
    step(&mut g);
    assert!(!g.items.contains_key(&id), "taken back at tick 40");
    assert_eq!(count_of(&g, &c, "minecraft:stone"), 5);
    let log = events.lock().unwrap();
    let drops = log
        .iter()
        .filter(|e| matches!(e, Event::PlayerDropItem { .. }))
        .count();
    let picks = log
        .iter()
        .filter(|e| matches!(e, Event::PlayerPickupItem { .. }))
        .count();
    assert_eq!((drops, picks), (1, 1));
    drop(log);
    assert!(pickups_of(&c.drain(), id).len() <= 1);
}

#[test]
fn full_pickup_tells_the_collector_then_despawns_once_in_order() {
    let (mut g, mut c) = world();
    let id = feet(&mut g, "minecraft:dirt", 7, 3);
    step(&mut g);
    step(&mut g);
    let early = c.drain();
    assert!(
        spawn_ids(&early).contains(&id),
        "the collector saw the item first"
    );
    assert!(pickups_of(&early, id).is_empty());
    step(&mut g);
    let updates = c.drain();
    let me = player(&g, &c).entity_id;
    assert_eq!(pickups_of(&updates, id), vec![(me, 7)]);
    assert_eq!(despawned(&updates), vec![id]);
    let at = |pred: &dyn Fn(&ViewUpdate) -> bool| updates.iter().position(pred).unwrap();
    let pickup = at(&|u| matches!(u, ViewUpdate::ItemPickup { .. }));
    let despawn = at(&|u| matches!(u, ViewUpdate::EntityDespawn(_)));
    assert!(pickup < despawn, "ItemPickup first, the despawn follows");
    assert_eq!(set_slots(&updates).len(), 1);
    // Nothing more about it afterwards.
    run(&mut g, 3);
    let later = c.drain();
    assert!(pickups_of(&later, id).is_empty() && despawned(&later).is_empty());
}

#[test]
fn everyone_who_sees_the_item_gets_the_pickup_animation() {
    let mut g = game(4, 6);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    let mut far = loaded(&mut g, "carol", 2);
    let ok = CoreApi::teleport(
        &mut g,
        far.uuid,
        pos(300.5, FLOOR, 0.5),
        Rotation {
            yaw: 0.0,
            pitch: 0.0,
        },
    );
    assert!(ok);
    settle(&mut g);
    for c in [&mut a, &mut b, &mut far] {
        c.drain();
    }
    let id = feet(&mut g, "minecraft:dirt", 2, 2);
    step(&mut g);
    step(&mut g);
    let (ua, ub, uc) = (a.drain(), b.drain(), far.drain());
    // Alice is first in the player order and takes it.
    let collector = player(&g, &a).entity_id;
    assert_eq!(pickups_of(&ua, id), vec![(collector, 2)]);
    assert_eq!(pickups_of(&ub, id), vec![(collector, 2)]);
    assert!(pickups_of(&uc, id).is_empty(), "carol does not see it");
    assert!(spawn_ids(&uc).is_empty() && despawned(&uc).is_empty());
    assert_eq!(despawned(&ua), vec![id]);
    assert_eq!(despawned(&ub), vec![id]);
    assert!(
        set_slots(&ub).is_empty(),
        "only the collector's slots change"
    );
    assert_eq!(set_slots(&ua).len(), 1);
}

#[test]
fn an_item_that_appears_and_is_picked_up_in_the_same_tick_is_never_announced() {
    let (mut g, mut c) = world();
    let id = feet(&mut g, "minecraft:dirt", 4, 1);
    step(&mut g);
    let updates = c.drain();
    assert!(!g.items.contains_key(&id));
    assert_eq!(count_of(&g, &c, "minecraft:dirt"), 4);
    // The client never saw the entity: no spawn, no pickup animation, no despawn; the items
    // still arrive in the inventory.
    assert!(spawn_ids(&updates).is_empty());
    assert!(pickups_of(&updates, id).is_empty());
    assert!(despawned(&updates).is_empty());
    assert_eq!(set_slots(&updates).len(), 1);
}

#[test]
fn a_partial_pickup_leaves_the_rest_and_observers_see_the_reduced_stack() {
    let (mut g, events) = recording();
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    // The second player is out of reach (and, being at the same spot, would also pick up:
    // make it a spectator).
    set_mode(&mut g, &b, GameMode::Spectator);
    fill_main(&mut g, &a, "minecraft:stone");
    give(
        &mut g,
        &a,
        Slot::Inventory(7),
        some_stack("minecraft:cobblestone", 60),
    );
    let id = feet(&mut g, "minecraft:cobblestone", 10, 2);
    step(&mut g);
    a.drain();
    b.drain();
    step(&mut g);
    let (ua, ub) = (a.drain(), b.drain());
    let me = player(&g, &a).entity_id;
    assert_eq!(pickups_of(&ua, id), vec![(me, 4)]);
    assert_eq!(pickups_of(&ub, id), vec![(me, 4)]);
    assert_eq!(item_updates(&ua, id), vec![(id, 6)]);
    assert_eq!(item_updates(&ub, id), vec![(id, 6)]);
    assert!(
        despawned(&ua).is_empty() && despawned(&ub).is_empty(),
        "the entity stays"
    );
    assert_eq!(it(&g, id).stack.count, 6);
    assert_eq!(
        player(&g, &a).inventory[7],
        some_stack("minecraft:cobblestone", 64)
    );
    assert_eq!(
        set_slots(&ua),
        vec![(Slot::Inventory(7), some_stack("minecraft:cobblestone", 64))]
    );
    // The event carried the part that fits.
    let picked: Vec<_> = events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            Event::PlayerPickupItem {
                stack, entity_id, ..
            } => Some((*entity_id, stack.count)),
            _ => None,
        })
        .collect();
    assert_eq!(picked, vec![(id, 4)]);
    // Later ticks neither spam events nor change anything while the inventory stays full.
    run(&mut g, 5);
    assert_eq!(events.lock().unwrap().len(), 1);
    let again = a.drain();
    assert!(pickups_of(&again, id).is_empty());
    assert_eq!(it(&g, id).stack.count, 6);
}

#[test]
fn nothing_happens_when_there_is_no_room_at_all() {
    let (mut g, events) = recording();
    let mut c = loaded(&mut g, "alice", 2);
    fill_main(&mut g, &c, "minecraft:stone");
    let id = feet(&mut g, "minecraft:dirt", 5, 0);
    let before = player(&g, &c).inventory.clone();
    c.drain();
    run(&mut g, 20);
    assert_eq!(it(&g, id).stack.count, 5);
    assert_eq!(player(&g, &c).inventory, before);
    assert!(
        events.lock().unwrap().is_empty(),
        "no PlayerPickupItem without room"
    );
    let updates = c.drain();
    assert!(pickups_of(&updates, id).is_empty());
    assert!(set_slots(&updates).is_empty());
    // Armor and the off hand are not part of the room: a free off hand does not help.
    assert_eq!(player(&g, &c).inventory[usize::from(OFFHAND_SLOT)], None);
}

#[test]
fn pickup_fills_existing_stacks_first_then_empty_slots_hotbar_first() {
    let (mut g, mut c) = world();
    give(
        &mut g,
        &c,
        Slot::Inventory(20),
        some_stack("minecraft:dirt", 60),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 1),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(1),
        some_stack("minecraft:stone", 1),
    );
    c.drain();
    // 10 dirt: 4 into the existing stack (slot 20), the remaining 6 into the first empty slot.
    feet(&mut g, "minecraft:dirt", 10, 0);
    step(&mut g);
    let inv = &player(&g, &c).inventory;
    assert_eq!(inv[20], some_stack("minecraft:dirt", 64));
    assert_eq!(inv[2], some_stack("minecraft:dirt", 6));
    assert_eq!(inv[9], None);
    let mut slots = set_slots(&c.drain());
    slots.sort_by_key(|(s, _)| format!("{s:?}"));
    assert_eq!(slots.len(), 2);
    // An existing stack is preferred over an earlier empty slot.
    give(
        &mut g,
        &c,
        Slot::Inventory(30),
        some_stack("minecraft:cobblestone", 1),
    );
    feet(&mut g, "minecraft:cobblestone", 2, 0);
    step(&mut g);
    assert_eq!(
        player(&g, &c).inventory[30],
        some_stack("minecraft:cobblestone", 3)
    );
    // Armor goes to the main inventory, never into an armor slot.
    feet(&mut g, "minecraft:diamond_helmet", 1, 0);
    step(&mut g);
    assert_eq!(player(&g, &c).inventory[usize::from(HEAD_SLOT)], None);
    assert_eq!(count_of(&g, &c, "minecraft:diamond_helmet"), 1);
}

#[test]
fn spectators_and_disconnected_players_do_not_pick_up() {
    let (mut g, c) = world();
    let id = feet(&mut g, "minecraft:dirt", 3, 0);
    set_mode(&mut g, &c, GameMode::Spectator);
    run(&mut g, 5);
    assert!(g.items.contains_key(&id));
    assert_eq!(count_of(&g, &c, "minecraft:dirt"), 0);
    set_mode(&mut g, &c, GameMode::Adventure);
    step(&mut g);
    assert!(!g.items.contains_key(&id), "adventure players do pick up");
    // A player whose connection is gone takes nothing in the tick it leaves (a spectator keeps
    // the chunk loaded so that the item survives to be looked at).
    let keeper = loaded(&mut g, "keeper", 2);
    set_mode(&mut g, &keeper, GameMode::Spectator);
    let id = feet(&mut g, "minecraft:dirt", 3, 0);
    c.send(ClientAction::Disconnected);
    step(&mut g);
    assert!(g.items.contains_key(&id));
    assert_eq!(g.players.len(), 1);
}

#[test]
fn a_cancelled_pickup_event_leaves_item_and_inventory_alone() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::PlayerPickupItem { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    let id = feet(&mut g, "minecraft:dirt", 3, 0);
    run(&mut g, 3);
    assert!(g.items.contains_key(&id));
    assert_eq!(count_of(&g, &c, "minecraft:dirt"), 0);
    let updates = c.drain();
    assert!(pickups_of(&updates, id).is_empty() && set_slots(&updates).is_empty());
}

#[test]
fn the_pickup_box_is_the_player_box_inflated_by_1_05_1() {
    let (mut g, _c) = world();
    // The player box is 0.6 x 1.8 at (0.5, -60, 0.5): x and z reach -0.8 ..= 1.8 once inflated
    // by 1, the item box is 0.25 wide. Strict overlap is needed.
    for (x, z, picked) in [
        (1.92, 0.5, true),
        (1.93, 0.5, false),
        (-0.92, 0.5, true),
        (-0.93, 0.5, false),
        (0.5, 1.92, true),
        (0.5, 1.93, false),
        (0.5, -0.92, true),
        (0.5, -0.93, false),
    ] {
        let id = spawn(
            &mut g,
            pos(x, FLOOR, z),
            "minecraft:dirt",
            1,
            vel(0.0, 0.0, 0.0),
            0,
        );
        step(&mut g);
        assert_eq!(!g.items.contains_key(&id), picked, "at ({x}, {z})");
        g.items.clear();
    }
}

#[test]
fn the_pickup_box_is_half_a_block_taller_above_the_player() {
    let (mut g, _c) = world();
    // The inflated box ends at -60 + 1.8 + 0.5 = -57.7. A falling item is taken in the first
    // tick in which the bottom of its box is below that.
    let id = spawn(
        &mut g,
        pos(0.5, -57.5, 0.5),
        "minecraft:dirt",
        1,
        vel(0.0, 0.0, 0.0),
        0,
    );
    let expected = fall(-57.5, 0.0, 20)
        .iter()
        .position(|(y, _)| *y < -57.7)
        .unwrap()
        + 1;
    assert!(
        expected > 2,
        "the test needs the item to hover outside for a while"
    );
    for t in 1..expected {
        step(&mut g);
        assert!(g.items.contains_key(&id), "tick {t}");
    }
    step(&mut g);
    assert!(!g.items.contains_key(&id));
}

// ---------------------------------------------------------------------------------------------
// merging
// ---------------------------------------------------------------------------------------------

fn resting_pair(g: &mut Game, a: ItemStack, b: ItemStack, dx: f64) -> (i32, i32) {
    let first = g
        .spawn_item_raw(pos(8.5, FLOOR, 8.5), a, vel(0.0, 0.0, 0.0), NEVER)
        .unwrap();
    let second = g
        .spawn_item_raw(pos(8.5 + dx, FLOOR, 8.5), b, vel(0.0, 0.0, 0.0), NEVER)
        .unwrap();
    (first, second)
}

fn named(name: &str, n: u8, label: &str) -> ItemStack {
    let mut s = stack(name, n);
    s.meta = Some(Arc::new(ItemMeta {
        custom_name: Some(label.into()),
        ..ItemMeta::default()
    }));
    s
}

#[test]
fn resting_equal_stacks_merge_at_tick_40_the_smaller_into_the_larger() {
    for (a, b, survivor_is_first) in [(10, 20, false), (20, 10, true), (15, 15, false)] {
        let (mut g, _c) = world();
        let (x, y) = resting_pair(
            &mut g,
            stack("minecraft:stone", a),
            stack("minecraft:stone", b),
            0.3,
        );
        run(&mut g, 39);
        assert_eq!(g.items.len(), 2, "not before tick 40 ({a}+{b})");
        step(&mut g);
        assert_eq!(g.items.len(), 1);
        let survivor = if survivor_is_first { x } else { y };
        assert_eq!(it(&g, survivor).stack.count, a + b);
    }
}

#[test]
fn items_that_change_cells_merge_every_second_tick() {
    let (mut g, _c) = world();
    let (x, _y) = resting_pair(
        &mut g,
        stack("minecraft:stone", 3),
        stack("minecraft:stone", 4),
        0.1,
    );
    // Lift both: falling from y = -50 they enter a new cell on some ticks.
    for id in [x, x + 1] {
        g.items.get_mut(&id).unwrap().position.y = -50.0;
    }
    let model = fall(-50.0, 0.0, 40);
    let mut last_cell = -50.0f64.floor();
    let mut expected = None;
    for (n, (y, _)) in model.iter().enumerate() {
        let tick = n as u32 + 1;
        let moved = y.floor() != last_cell;
        last_cell = y.floor();
        if moved && tick.is_multiple_of(2) {
            expected = Some(tick);
            break;
        }
    }
    let expected = expected.expect("a fast tick comes before tick 40");
    assert!(expected < 40);
    for t in 1..expected {
        step(&mut g);
        assert_eq!(g.items.len(), 2, "tick {t}");
    }
    step(&mut g);
    assert_eq!(g.items.len(), 1, "merged at tick {expected}");
    assert_eq!(g.items.values().next().unwrap().stack.count, 7);
}

#[test]
fn stacks_that_differ_or_overflow_do_not_merge() {
    let cases: Vec<(&str, ItemStack, ItemStack, f64)> = vec![
        (
            "other item",
            stack("minecraft:stone", 5),
            stack("minecraft:cobblestone", 5),
            0.3,
        ),
        (
            "other meta",
            named("minecraft:stone", 5, "a"),
            stack("minecraft:stone", 5),
            0.3,
        ),
        (
            "different names",
            named("minecraft:stone", 5, "a"),
            named("minecraft:stone", 5, "b"),
            0.3,
        ),
        (
            "over the maximum",
            stack("minecraft:stone", 40),
            stack("minecraft:stone", 30),
            0.3,
        ),
        (
            "a full stack",
            stack("minecraft:stone", 64),
            stack("minecraft:stone", 1),
            0.3,
        ),
        (
            "unstackable tools",
            stack("minecraft:diamond_pickaxe", 1),
            stack("minecraft:diamond_pickaxe", 1),
            0.3,
        ),
        (
            "out of range",
            stack("minecraft:stone", 5),
            stack("minecraft:stone", 5),
            0.8,
        ),
    ];
    for (what, a, b, dx) in cases {
        let (mut g, _c) = world();
        resting_pair(&mut g, a, b, dx);
        run(&mut g, 120);
        assert_eq!(g.items.len(), 2, "{what}");
    }
    // Different damage values cannot merge either (checked on a damaged copy of a stackable
    // item, which cannot be created through the API, so directly on the stack rule).
    let mut damaged = stack("minecraft:stone", 1);
    damaged.damage = 1;
    assert!(!damaged.stacks_with(&stack("minecraft:stone", 1)));
}

#[test]
fn merging_range_is_half_a_block_around_the_box() {
    // Boxes are 0.25 wide and the search area is inflated by 0.5 on x and z: centres closer
    // than 0.75 merge.
    for (dx, merged) in [(0.74, true), (0.76, false)] {
        let (mut g, _c) = world();
        resting_pair(
            &mut g,
            stack("minecraft:stone", 5),
            stack("minecraft:stone", 5),
            dx,
        );
        run(&mut g, 40);
        assert_eq!(g.items.len(), if merged { 1 } else { 2 }, "dx {dx}");
    }
}

#[test]
fn a_merge_keeps_the_younger_age_and_does_not_make_a_stack_pickable() {
    let (mut g, _c) = world();
    let (x, y) = resting_pair(
        &mut g,
        stack("minecraft:stone", 5),
        stack("minecraft:stone", 6),
        0.2,
    );
    g.items.get_mut(&x).unwrap().age = 100;
    g.items.get_mut(&y).unwrap().age = 500;
    g.items.get_mut(&y).unwrap().pickup_delay = 0;
    run(&mut g, 40);
    assert_eq!(g.items.len(), 1);
    let it = g.items.values().next().unwrap();
    assert_eq!(it.stack.count, 11);
    assert_eq!(it.age, 100 + 40, "the younger age");
    assert!(it.pickup_delay > 0, "the larger delay wins");
}

#[test]
fn a_merge_is_shown_as_a_despawn_and_a_new_stack_size() {
    let (mut g, mut c) = world();
    let (x, y) = resting_pair(
        &mut g,
        stack("minecraft:stone", 5),
        stack("minecraft:stone", 6),
        0.2,
    );
    run(&mut g, 39);
    c.drain();
    step(&mut g);
    let updates = c.drain();
    assert_eq!(despawned(&updates), vec![x]);
    assert_eq!(item_updates(&updates, y), vec![(y, 11)]);
    let despawn = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::EntityDespawn(_)))
        .unwrap();
    let change = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::EntityItem { .. }))
        .unwrap();
    assert!(despawn < change, "despawns come before state changes");
}

// ---------------------------------------------------------------------------------------------
// expiry and unloading
// ---------------------------------------------------------------------------------------------

#[test]
fn an_item_lives_6000_ticks() {
    let (mut g, mut c) = world();
    let id = far(&mut g, 8.5, "minecraft:stone", 1);
    for t in 1..6000 {
        g.tick();
        if t % 500 == 0 {
            c.drain();
        }
        assert!(g.items.contains_key(&id), "alive after {t} ticks");
    }
    c.drain();
    g.tick();
    assert!(!g.items.contains_key(&id), "gone with the 6000th tick");
    assert_eq!(despawned(&c.drain()), vec![id]);
}

#[test]
fn removing_an_item_tells_observers_and_unknown_ids_are_refused() {
    let (mut g, mut c) = world();
    let id = far(&mut g, 8.5, "minecraft:stone", 1);
    step(&mut g);
    c.drain();
    assert!(CoreApi::remove_entity(&mut g, id));
    assert!(!CoreApi::remove_entity(&mut g, id));
    assert!(!CoreApi::remove_entity(&mut g, 123_456));
    step(&mut g);
    assert_eq!(despawned(&c.drain()), vec![id]);
}

#[test]
fn items_go_when_their_chunk_unloads() {
    let (mut g, mut c) = world();
    let id = far(&mut g, 8.5, "minecraft:stone", 1);
    step(&mut g);
    let here = ChunkPos { x: 0, z: 0 };
    assert!(g.chunks.is_loaded(here));
    let away = pos(1000.5, FLOOR, 0.5);
    assert!(CoreApi::teleport(
        &mut g,
        c.uuid,
        away,
        Rotation {
            yaw: 0.0,
            pitch: 0.0
        }
    ));
    settle(&mut g);
    for _ in 0..10 {
        step(&mut g);
    }
    assert!(
        !g.chunks.is_loaded(here),
        "nobody views the old chunks any more"
    );
    assert!(!g.items.contains_key(&id), "the item left with its chunk");
    assert!(g.items.is_empty());
    assert!(despawned(&c.drain()).contains(&id));
    // And an item next to the player stays.
    let stay = spawn(
        &mut g,
        pos(1000.5, FLOOR, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    run(&mut g, 5);
    assert!(g.items.contains_key(&stay));
}

// ---------------------------------------------------------------------------------------------
// fan-out
// ---------------------------------------------------------------------------------------------

#[test]
fn the_spawn_update_carries_identity_stack_position_and_velocity() {
    let (mut g, mut c) = world();
    let stack = ItemStack {
        damage: 7,
        ..stack("minecraft:diamond_pickaxe", 1)
    };
    let id = g
        .spawn_item_raw(
            pos(8.5, -50.0, 8.5),
            stack.clone(),
            vel(0.1, 0.2, -0.3),
            NEVER,
        )
        .unwrap();
    step(&mut g);
    let updates = c.drain();
    let all = spawns(&updates);
    assert_eq!(all.len(), 1);
    let s = &all[0];
    assert_eq!(s.entity_id, id);
    assert_eq!(s.uuid, it(&g, id).uuid);
    assert_eq!(s.kind, EntityKind::Item { stack });
    // The spawn carries the state after this tick's physics step.
    assert_eq!(s.position, it(&g, id).position);
    assert_eq!(s.velocity, it(&g, id).velocity);
    assert!(near(s.velocity.x, 0.1 * 0.98) && near(s.velocity.z, -0.3 * 0.98));
    assert_eq!(s.rotation.pitch, 0.0);
    assert!((0.0..360.0).contains(&s.rotation.yaw));
    assert!(
        moves_of(&updates, id).is_empty(),
        "no redundant move beside the spawn"
    );
    // The next tick sends a move.
    step(&mut g);
    assert_eq!(moves_of(&c.drain(), id).len(), 1);
}

#[test]
fn an_item_is_visible_exactly_inside_the_observers_view_square() {
    let mut g = game(4, 6);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    // Bob stands in chunk 4: his square is chunks 2..=6, Alice's -2..=2.
    assert!(CoreApi::teleport(
        &mut g,
        b.uuid,
        pos(70.5, FLOOR, 0.5),
        Rotation {
            yaw: 0.0,
            pitch: 0.0
        }
    ));
    settle(&mut g);
    a.drain();
    b.drain();
    let in_two = spawn(
        &mut g,
        pos(40.5, FLOOR, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    let in_three = spawn(
        &mut g,
        pos(56.5, FLOOR, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    let in_zero = spawn(
        &mut g,
        pos(8.5, FLOOR, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    step(&mut g);
    let (mut sa, mut sb) = (spawn_ids(&a.drain()), spawn_ids(&b.drain()));
    sa.sort_unstable();
    sb.sort_unstable();
    let mut want_a = vec![in_two, in_zero];
    want_a.sort_unstable();
    let mut want_b = vec![in_two, in_three];
    want_b.sort_unstable();
    assert_eq!(sa, want_a);
    assert_eq!(sb, want_b);
    // Alice widens her view: the item in chunk 3 is announced once the square covers it.
    a.send(ClientAction::ViewDistance(3));
    settle(&mut g);
    let updates = a.drain();
    assert_eq!(spawn_ids(&updates), vec![in_three]);
    // Narrowing it again takes the item away.
    a.send(ClientAction::ViewDistance(2));
    settle(&mut g);
    assert_eq!(despawned(&a.drain()), vec![in_three]);
}

#[test]
fn an_item_flying_out_of_view_is_despawned_for_that_observer_only() {
    let mut g = game(4, 6);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    assert!(CoreApi::teleport(
        &mut g,
        b.uuid,
        pos(70.5, FLOOR, 0.5),
        Rotation {
            yaw: 0.0,
            pitch: 0.0
        }
    ));
    settle(&mut g);
    let id = spawn(
        &mut g,
        pos(47.0, FLOOR, 8.5),
        "minecraft:stone",
        1,
        vel(0.5, 0.0, 0.0),
        NEVER,
    );
    step(&mut g);
    a.drain();
    b.drain();
    let mut gone_for_a = None;
    for t in 1..=10 {
        step(&mut g);
        let (ua, ub) = (a.drain(), b.drain());
        assert!(despawned(&ub).is_empty(), "bob keeps seeing it");
        if despawned(&ua).contains(&id) {
            gone_for_a = Some(t);
            assert!(it(&g, id).position.x >= 48.0 - 0.125, "it left chunk 2");
        }
    }
    assert!(gone_for_a.is_some());
    // Flying back in announces it again.
    g.items.get_mut(&id).unwrap().velocity = vel(-1.0, 0.0, 0.0);
    g.items.get_mut(&id).unwrap().on_ground = false;
    let mut back = false;
    for _ in 0..10 {
        step(&mut g);
        back |= spawn_ids(&a.drain()).contains(&id);
    }
    assert!(back);
}

#[test]
fn per_observer_order_is_despawns_then_state_changes_then_spawns() {
    let (mut g, mut c) = world();
    let moving = spawn(
        &mut g,
        pos(8.5, -50.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    let doomed = far(&mut g, 10.5, "minecraft:cobblestone", 1);
    step(&mut g);
    c.drain();
    assert!(CoreApi::remove_entity(&mut g, doomed));
    let fresh = CoreApi::spawn_item(
        &mut g,
        pos(12.5, -50.0, 8.5),
        stack("minecraft:dirt", 1),
        vel(0.0, 0.0, 0.0),
    )
    .unwrap();
    step(&mut g);
    let updates = c.drain();
    let at =
        |pred: &dyn Fn(&ViewUpdate) -> bool| updates.iter().position(pred).expect("update present");
    let despawn = at(&|u| matches!(u, ViewUpdate::EntityDespawn(ids) if ids == &[doomed]));
    let state =
        at(&|u| matches!(u, ViewUpdate::EntityMove { entity_id, .. } if *entity_id == moving));
    let spawned = at(&|u| matches!(u, ViewUpdate::EntitySpawn(s) if s.entity_id == fresh));
    assert!(
        despawn < state && state < spawned,
        "{despawn} {state} {spawned}"
    );
}

#[test]
fn a_late_observer_gets_the_current_state_in_the_spawn() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let id = spawn(
        &mut g,
        pos(8.5, -50.0, 8.5),
        "minecraft:stone",
        1,
        vel(0.0, 0.0, 0.0),
        NEVER,
    );
    run(&mut g, 30);
    a.drain();
    let mut b = join(&mut g, "bob", 2);
    b.send(ClientAction::Loaded);
    settle(&mut g);
    let updates = b.drain();
    let all: Vec<_> = updates
        .iter()
        .filter(|u| {
            matches!(u, ViewUpdate::EntitySpawn(s) if s.entity_id == id)
                || matches!(u, ViewUpdate::EntityMove { entity_id, .. } if *entity_id == id)
        })
        .collect();
    assert!(
        matches!(all[0], ViewUpdate::EntitySpawn(_)),
        "a spawn comes first"
    );
    // Following the spawn and the moves reproduces the item's position.
    let mut last = match all[0] {
        ViewUpdate::EntitySpawn(s) => s.position,
        _ => unreachable!(),
    };
    for u in &all[1..] {
        if let ViewUpdate::EntityMove { position, .. } = u {
            last = *position;
        }
    }
    assert_eq!(last, it(&g, id).position);
    assert!(it(&g, id).position.y < -50.0);
}

// ---------------------------------------------------------------------------------------------
// spawning
// ---------------------------------------------------------------------------------------------

#[test]
fn block_drops_start_near_the_block_centre_with_a_small_upward_push() {
    let (mut g, events) = recording();
    let _c = loaded(&mut g, "alice", 2);
    let block_pos = BlockPos::new(8, -55, 8);
    let mut xs = Vec::new();
    for _ in 0..200 {
        g.spawn_block_drop(block_pos, stack("minecraft:dirt", 1));
    }
    for it in g.items.values() {
        // x/z: centre +- 0.25; y: centre +- 0.25 minus half the item height (0.125).
        assert!((8.25..8.75).contains(&it.position.x), "{}", it.position.x);
        assert!((8.25..8.75).contains(&it.position.z));
        assert!(
            (-55.0 + 0.125..-55.0 + 0.625).contains(&it.position.y),
            "{}",
            it.position.y
        );
        assert!((-0.1..0.1).contains(&it.velocity.x) && (-0.1..0.1).contains(&it.velocity.z));
        assert_eq!(it.velocity.y, 0.2);
        assert_eq!(it.pickup_delay, 10);
        assert!(!it.on_ground);
        xs.push(it.position.x);
    }
    let (lo, hi) = xs
        .iter()
        .fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(*x), h.max(*x)));
    assert!(
        hi - lo > 0.3,
        "the offsets are spread over the range ({lo}..{hi})"
    );
    let spawned = events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e, Event::ItemSpawn { .. }))
        .count();
    assert_eq!(spawned, 200, "one ItemSpawn per drop");
}

#[test]
fn the_item_spawn_event_can_cancel_or_move_a_block_drop() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::ItemSpawn {
            stack,
            position,
            cancelled,
        } = e
        {
            if stack.item == item_id("minecraft:stone") {
                *cancelled = true;
            } else if stack.item == item_id("minecraft:dirt") {
                *position = Position {
                    x: 20.5,
                    y: -55.0,
                    z: 20.5,
                };
            } else {
                position.x = f64::NAN; // Not usable: the original position stays.
            }
        }
    });
    let _c = loaded(&mut g, "alice", 2);
    let at = BlockPos::new(8, -55, 8);
    g.spawn_block_drop(at, stack("minecraft:stone", 1));
    assert!(g.items.is_empty());
    g.spawn_block_drop(at, stack("minecraft:dirt", 1));
    assert_eq!(
        g.items.values().next().unwrap().position,
        pos(20.5, -55.0, 20.5)
    );
    g.items.clear();
    g.spawn_block_drop(at, stack("minecraft:cobblestone", 1));
    let p = g.items.values().next().unwrap().position;
    assert!(p.x.is_finite() && (8.25..8.75).contains(&p.x));
}

#[test]
fn a_thrown_stack_leaves_the_eyes_along_the_look_direction() {
    let (mut g, _c) = world();
    let uuid = g.players[0].profile.uuid;
    let _ = uuid;
    let cases = [
        (0.0f32, 0.0f32, false),
        (90.0, 0.0, false),
        (180.0, 30.0, false),
        (-45.0, -60.0, true),
        (270.0, 89.0, true),
    ];
    for (yaw, pitch, sneak) in cases {
        let p = &mut g.players[0];
        p.rotation = Rotation { yaw, pitch };
        p.sneaking = sneak;
        let eye = if sneak { 1.27 } else { 1.62 };
        let (ry, rp) = (f64::from(yaw).to_radians(), f64::from(pitch).to_radians());
        let base = vel(
            -ry.sin() * rp.cos() * 0.3,
            -rp.sin() * 0.3 + 0.1,
            ry.cos() * rp.cos() * 0.3,
        );
        for _ in 0..50 {
            let id = g.throw_stack(0, stack("minecraft:stone", 1)).unwrap();
            let it = it(&g, id);
            assert!(near(it.position.x, 0.5) && near(it.position.z, 0.5));
            assert!(
                near(it.position.y, FLOOR + eye - 0.3),
                "{} sneak {sneak}",
                it.position.y
            );
            // Horizontal jitter of at most 0.02 per axis, vertical of less than 0.1.
            assert!(
                (it.velocity.x - base.x).abs() <= 0.02 + 1.0e-12,
                "{yaw}/{pitch}"
            );
            assert!((it.velocity.z - base.z).abs() <= 0.02 + 1.0e-12);
            assert!((it.velocity.y - base.y).abs() < 0.1);
            assert_eq!(it.pickup_delay, 40);
        }
        g.items.clear();
    }
    // Straight ahead (yaw 0 = +z) the throw is about 0.3 blocks per tick along the look
    // direction and 0.1 up.
    let p = &mut g.players[0];
    p.rotation = Rotation {
        yaw: 0.0,
        pitch: 0.0,
    };
    p.sneaking = false;
    let id = g.throw_stack(0, stack("minecraft:stone", 1)).unwrap();
    let v = it(&g, id).velocity;
    assert!((v.z - 0.3).abs() <= 0.02 && v.x.abs() <= 0.02 && (v.y - 0.1).abs() < 0.1);
}

#[test]
fn explicit_drops_fire_the_drop_event_and_a_cancel_keeps_the_items() {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let (mut g, log) = scripted(move |_, e| {
        if let Event::PlayerDropItem { cancelled, .. } = e {
            *cancelled = flag.load(Ordering::SeqCst);
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 10),
    );
    c.drain();
    c.send(ClientAction::DropItems {
        from: Slot::Inventory(0),
        count: 3,
    });
    step(&mut g);
    assert_eq!(count(&log, "drop"), 1);
    assert_eq!(count(&log, "item_spawn"), 0, "a throw is not an ItemSpawn");
    assert_eq!(g.items.len(), 1);
    assert_eq!(g.items.values().next().unwrap().stack.count, 3);
    assert_eq!(
        player(&g, &c).inventory[0],
        some_stack("minecraft:stone", 7)
    );
    cancel.store(true, Ordering::SeqCst);
    c.drain();
    c.send(ClientAction::DropItems {
        from: Slot::Inventory(0),
        count: 3,
    });
    step(&mut g);
    assert_eq!(count(&log, "drop"), 2);
    assert_eq!(g.items.len(), 1, "cancelled: nothing thrown");
    assert_eq!(
        player(&g, &c).inventory[0],
        some_stack("minecraft:stone", 7)
    );
    assert_eq!(
        set_slots(&c.drain()),
        vec![(Slot::Inventory(0), some_stack("minecraft:stone", 7))],
        "the truth is sent back"
    );
}

// ---------------------------------------------------------------------------------------------
// the extension API for items
// ---------------------------------------------------------------------------------------------

#[test]
fn spawn_item_validates_and_clamps() {
    let (mut g, _c) = world();
    let ok = |g: &mut Game, p: Position, s: ItemStack, v: Velocity| CoreApi::spawn_item(g, p, s, v);
    assert!(
        ok(
            &mut g,
            pos(f64::NAN, -55.0, 8.5),
            stack("minecraft:stone", 1),
            vel(0.0, 0.0, 0.0)
        )
        .is_none()
    );
    assert!(
        ok(
            &mut g,
            pos(8.5, f64::INFINITY, 8.5),
            stack("minecraft:stone", 1),
            vel(0.0, 0.0, 0.0)
        )
        .is_none()
    );
    assert!(
        ok(
            &mut g,
            pos(8.5, -55.0, 8.5),
            stack("minecraft:stone", 1),
            vel(f64::NAN, 0.0, 0.0)
        )
        .is_none()
    );
    assert!(
        ok(
            &mut g,
            pos(8.5, -55.0, 8.5),
            ItemStack::new(item_id("minecraft:stone"), 0),
            vel(0.0, 0.0, 0.0)
        )
        .is_none()
    );
    assert!(
        ok(
            &mut g,
            pos(8.5, -55.0, 8.5),
            ItemStack::new(item_id("minecraft:stone"), 65),
            vel(0.0, 0.0, 0.0)
        )
        .is_none()
    );
    assert!(
        ok(
            &mut g,
            pos(8.5, -55.0, 8.5),
            ItemStack::new(composter_data::items::ITEM_COUNT, 1),
            vel(0.0, 0.0, 0.0)
        )
        .is_none()
    );
    assert!(g.items.is_empty());
    let id = ok(
        &mut g,
        pos(8.5, -55.0, 8.5),
        stack("minecraft:stone", 2),
        vel(100.0, -100.0, 0.5),
    )
    .unwrap();
    let v = it(&g, id).velocity;
    assert_eq!(
        (v.x, v.y, v.z),
        (10.0, -10.0, 0.5),
        "components are clamped to +-10"
    );
    assert_eq!(it(&g, id).pickup_delay, 10);
    // The snapshot mirrors the entity.
    let snap = CoreApi::entity(&g, id).unwrap();
    assert_eq!(
        snap.kind,
        EntityKind::Item {
            stack: stack("minecraft:stone", 2)
        }
    );
    assert_eq!(snap.position, pos(8.5, -55.0, 8.5));
    assert_eq!(CoreApi::entities(&g).len(), 1);
    assert!(CoreApi::entity(&g, 99_999).is_none());
    step(&mut g);
    assert_eq!(CoreApi::entity(&g, id).unwrap().age, 1);
}

#[test]
fn an_item_spawned_in_a_chunk_nobody_views_is_gone_after_the_tick() {
    let (mut g, _c) = world();
    let id = CoreApi::spawn_item(
        &mut g,
        pos(1000.5, -55.0, 8.5),
        stack("minecraft:stone", 1),
        vel(0.0, 0.0, 0.0),
    );
    assert!(id.is_some(), "the chunk is loaded for the call");
    step(&mut g);
    step(&mut g);
    assert!(g.items.is_empty());
}

#[test]
fn entity_velocity_stack_and_position_changes_reach_the_observers() {
    let (mut g, mut c) = world();
    let id = far(&mut g, 8.5, "minecraft:stone", 1);
    step(&mut g);
    c.drain();
    assert!(CoreApi::set_entity_velocity(&mut g, id, vel(0.3, 0.4, 0.0)));
    assert!(!CoreApi::set_entity_velocity(
        &mut g,
        id,
        vel(f64::NAN, 0.0, 0.0)
    ));
    assert!(!CoreApi::set_entity_velocity(
        &mut g,
        99_999,
        vel(0.0, 0.0, 0.0)
    ));
    assert!(CoreApi::set_entity_item(
        &mut g,
        id,
        stack("minecraft:stone", 9)
    ));
    assert!(!CoreApi::set_entity_item(
        &mut g,
        id,
        ItemStack::new(item_id("minecraft:stone"), 0)
    ));
    assert!(!CoreApi::set_entity_item(
        &mut g,
        99_999,
        stack("minecraft:stone", 1)
    ));
    step(&mut g);
    let updates = c.drain();
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::EntityVelocity { entity_id, .. } if *entity_id == id))
    );
    assert_eq!(item_updates(&updates, id), vec![(id, 9)]);
    // The pushed item flies.
    assert!(it(&g, id).position.y > FLOOR);
    let target = pos(8.5, -50.0, 12.5);
    assert!(CoreApi::teleport_entity(&mut g, id, target));
    assert!(!CoreApi::teleport_entity(
        &mut g,
        id,
        pos(f64::NAN, 0.0, 0.0)
    ));
    assert!(!CoreApi::teleport_entity(&mut g, 99_999, target));
    assert_eq!(it(&g, id).position, target);
    step(&mut g);
    let moved = moves_of(&c.drain(), id);
    assert!(!moved.is_empty());
    assert!(
        near(moved[0].0.z, 12.5) && moved[0].0.y > -51.0,
        "it flew on from the new place"
    );
}

#[test]
fn breaking_a_block_fires_one_item_spawn_and_drops_at_the_block() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = loaded(&mut g, "alice", 2);
    let at = BlockPos::new(3, -61, 0);
    assert_eq!(g.block_at(at), Some(BlockState::GRASS_BLOCK));
    c.send(ClientAction::DigStart {
        pos: at,
        face: Face::Up,
    });
    run(&mut g, 41);
    c.send(ClientAction::DigFinish {
        pos: at,
        face: Face::Up,
    });
    step(&mut g);
    assert_eq!(g.block_at(at), Some(BlockState::AIR));
    assert_eq!(count(&log, "item_spawn"), 1);
    assert_eq!(g.items.len(), 1);
    let it = g.items.values().next().unwrap();
    assert_eq!(it.stack, stack("minecraft:dirt", 1));
    assert!((3.0..4.0).contains(&it.position.x) && (0.0..1.0).contains(&it.position.z));
    assert!(it.pickup_delay <= 10);
    c.drain();
}

#[test]
fn spawn_item_rejects_non_finite_velocity_and_canonicalizes_default_meta() {
    let (mut g, _c) = world();

    // Non-finite velocity is rejected before loading an unloaded chunk.
    let far = pos(100_000.5, FLOOR, 100_000.5);
    assert!(!g.chunks.is_loaded(far.chunk()));
    for bad in [
        vel(f64::NAN, 0.0, 0.0),
        vel(0.0, f64::INFINITY, 0.0),
        vel(0.0, 0.0, f64::NEG_INFINITY),
    ] {
        assert_eq!(
            CoreApi::spawn_item(&mut g, far, stack("minecraft:stone", 1), bad),
            None
        );
    }
    assert!(
        !g.chunks.is_loaded(far.chunk()),
        "non-finite velocity must be rejected before ensuring the chunk"
    );

    // Some(ItemMeta::default()) is canonicalized to None in both CoreApi::spawn_item and
    // spawn_item_raw, so it merges with a meta: None stack.
    let mut with_default_meta = stack("minecraft:stone", 2);
    with_default_meta.meta = Some(std::sync::Arc::new(ItemMeta::default()));

    let id_api = CoreApi::spawn_item(
        &mut g,
        pos(8.5, FLOOR, 8.5),
        with_default_meta.clone(),
        vel(0.0, 0.0, 0.0),
    )
    .expect("spawn_item with default meta");
    assert_eq!(it(&g, id_api).stack.meta, None);

    let id_raw = g
        .spawn_item_raw(
            pos(8.5, FLOOR, 8.5),
            with_default_meta,
            vel(0.0, 0.0, 0.0),
            NEVER,
        )
        .expect("spawn_item_raw with default meta");
    assert_eq!(it(&g, id_raw).stack.meta, None);

    let id_none = CoreApi::spawn_item(
        &mut g,
        pos(8.5, FLOOR, 8.5),
        stack("minecraft:stone", 3),
        vel(0.0, 0.0, 0.0),
    )
    .expect("spawn_item with meta: None");
    assert_eq!(it(&g, id_none).stack.meta, None);

    run(&mut g, 45);
    assert_eq!(
        g.items.len(),
        1,
        "all three stacks should merge into a single entity"
    );
    let merged = g.items.values().next().unwrap();
    assert_eq!(merged.stack, stack("minecraft:stone", 7));
}

//! Hoppers, droppers and dispensers: transfers, cooldowns, redstone, windows and storage.
//!
//! Flat world: the grass layer is y = -61, players stand at (0.5, -60, 0.5). Everything is
//! built around z = 5, away from the player.

use composter_blocks::redstone::SignalView;
use composter_data::blocks;

use super::*;
use crate::game::blocks::ContainerFate;
use crate::session::{ContainerKind, ProjectileKind};

type Stack = Option<ItemStack>;

fn at(x: i32, y: i32) -> BlockPos {
    BlockPos::new(x, y, 5)
}

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    (g, c)
}

fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap_or_else(|| panic!("unknown block {name}"))
}

/// Puts a block without any neighbour update.
fn put(g: &mut Game, pos: BlockPos, name: &str, props: &[(&str, &str)]) {
    assert!(g.set_block(pos, state(name, props)), "{pos:?} changes");
}

/// Puts a block with the neighbour cascade, then lets the circuits settle.
fn place(g: &mut Game, pos: BlockPos, name: &str, props: &[(&str, &str)]) {
    g.apply_block_changes(&[(pos, state(name, props))], ContainerFate::Drop);
}

fn hopper(g: &mut Game, pos: BlockPos, facing: &str) {
    put(g, pos, "minecraft:hopper", &[("facing", facing)]);
}

fn items_of(g: &Game, pos: BlockPos) -> Vec<Stack> {
    g.chunks.container(pos).expect("a container").0.to_vec()
}

fn count_of(g: &Game, pos: BlockPos, item: &str) -> u32 {
    items_of(g, pos)
        .into_iter()
        .flatten()
        .filter(|s| s.item == item_id(item))
        .map(|s| u32::from(s.count))
        .sum()
}

fn fill(g: &mut Game, pos: BlockPos, slot: u8, item: Stack) {
    assert!(g.chunks.ensure_container(pos));
    assert!(g.set_block_slot(pos, slot, item), "slot {slot}");
}

fn fire(g: &mut Game, pos: BlockPos) {
    let state = g.block_at(pos).unwrap();
    g.dispense_from(pos, state);
}

fn steps(g: &mut Game, n: usize) {
    for _ in 0..n {
        step(g);
    }
}

fn prop_of(g: &Game, pos: BlockPos, key: &str) -> String {
    blocks::properties(g.block_at(pos).unwrap())
        .find(|p| p.0 == key)
        .map(|p| p.1.to_string())
        .unwrap_or_default()
}

fn sounds(updates: &[ViewUpdate]) -> Vec<String> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Sound { sound, .. } => Some(sound.clone()),
            _ => None,
        })
        .collect()
}

// ---- hoppers ----

#[test]
fn composters_accept_from_above_and_release_one_meal_only_when_ready_and_space_exists() {
    let (mut g, _c) = world();
    let bin = at(3, -58);
    let above = at(3, -57);
    let below = at(3, -59);
    put(&mut g, bin, "minecraft:composter", &[("level", "6")]);
    hopper(&mut g, above, "down");
    hopper(&mut g, below, "north");
    fill(&mut g, above, 0, some_stack("minecraft:stone", 1));
    fill(&mut g, above, 1, some_stack("minecraft:cake", 2));
    for slot in 0..5 {
        fill(&mut g, below, slot, some_stack("minecraft:stone", 64));
    }
    step(&mut g);
    assert_eq!(prop_of(&g, bin, "level"), "7");
    assert_eq!(count_of(&g, above, "minecraft:cake"), 1);
    steps(&mut g, 21);
    assert_eq!(prop_of(&g, bin, "level"), "8");
    assert_eq!(count_of(&g, above, "minecraft:stone"), 1);
    assert_eq!(count_of(&g, above, "minecraft:cake"), 1);
    fill(&mut g, below, 4, None);
    step(&mut g);
    assert_eq!(count_of(&g, below, "minecraft:bone_meal"), 1);
    assert!(g.items.is_empty());
    // The upper hopper can start the next batch during the same tick.
    assert_ne!(prop_of(&g, bin, "level"), "8");
}

#[test]
fn side_facing_droppers_do_not_eject_through_a_composter() {
    let (mut g, _c) = world();
    let bin = at(3, -58);
    let dropper = at(2, -58);
    put(&mut g, bin, "minecraft:composter", &[]);
    put(&mut g, dropper, "minecraft:dropper", &[("facing", "east")]);
    fill(&mut g, dropper, 0, some_stack("minecraft:cake", 2));
    fire(&mut g, dropper);
    assert_eq!(count_of(&g, dropper, "minecraft:cake"), 2);
    assert_eq!(prop_of(&g, bin, "level"), "0");
    assert!(g.items.is_empty());
}

#[test]
fn a_hopper_moves_one_item_every_eight_ticks_in_both_directions() {
    let (mut g, _c) = world();
    put(&mut g, at(3, -57), "minecraft:chest", &[]);
    hopper(&mut g, at(3, -58), "down");
    put(&mut g, at(3, -59), "minecraft:chest", &[]);
    fill(&mut g, at(3, -57), 0, some_stack("minecraft:stone", 3));
    step(&mut g);
    // Tick 1: nothing to push, one item pulled in.
    assert_eq!(count_of(&g, at(3, -58), "minecraft:stone"), 1);
    assert_eq!(count_of(&g, at(3, -57), "minecraft:stone"), 2);
    assert_eq!(g.hopper_cooldown(at(3, -58)), Some(8));
    steps(&mut g, 7);
    // Seven ticks of cooldown later it is still waiting.
    assert_eq!(count_of(&g, at(3, -59), "minecraft:stone"), 0);
    assert_eq!(g.hopper_cooldown(at(3, -58)), Some(1));
    step(&mut g);
    // Tick 9: the first item goes down while the next one comes in.
    assert_eq!(count_of(&g, at(3, -59), "minecraft:stone"), 1);
    assert_eq!(count_of(&g, at(3, -58), "minecraft:stone"), 1);
    assert_eq!(count_of(&g, at(3, -57), "minecraft:stone"), 1);
    steps(&mut g, 16);
    assert_eq!(count_of(&g, at(3, -59), "minecraft:stone"), 3);
    assert_eq!(count_of(&g, at(3, -57), "minecraft:stone"), 0);
    assert_eq!(count_of(&g, at(3, -58), "minecraft:stone"), 0);
}

#[test]
fn a_hopper_pushes_sideways_through_the_face_it_points_at() {
    let (mut g, _c) = world();
    hopper(&mut g, at(3, -60), "east");
    put(&mut g, at(4, -60), "minecraft:chest", &[]);
    fill(&mut g, at(3, -60), 2, some_stack("minecraft:apple", 2));
    steps(&mut g, 2);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:apple"), 1);
    assert_eq!(count_of(&g, at(3, -60), "minecraft:apple"), 1);
}

#[test]
fn chest_hopper_hopper_furnace_chain_feeds_the_input_and_the_side_hopper_the_fuel() {
    let (mut g, _c) = world();
    put(&mut g, at(3, -58), "minecraft:chest", &[]);
    hopper(&mut g, at(3, -59), "down");
    hopper(&mut g, at(3, -60), "down");
    put(&mut g, at(3, -61), "minecraft:furnace", &[]);
    fill(&mut g, at(3, -58), 0, some_stack("minecraft:raw_iron", 3));
    steps(&mut g, 40);
    let furnace = g.furnace(at(3, -61)).unwrap();
    // The furnace smelts as soon as the first one arrives; no fuel yet, so all three sit in
    // the input slot.
    assert_eq!(
        furnace.items[0].as_ref().map(|s| (s.item, s.count)),
        Some((item_id("minecraft:raw_iron"), 3))
    );
    assert_eq!(count_of(&g, at(3, -58), "minecraft:raw_iron"), 0);
}

#[test]
fn a_side_hopper_feeds_only_fuel_into_a_furnace() {
    let (mut g, _c) = world();
    put(&mut g, at(8, -60), "minecraft:furnace", &[]);
    hopper(&mut g, at(7, -60), "east");
    fill(&mut g, at(7, -60), 0, some_stack("minecraft:apple", 1));
    fill(&mut g, at(7, -60), 1, some_stack("minecraft:coal", 2));
    steps(&mut g, 30);
    let furnace = g.furnace(at(8, -60)).unwrap();
    assert_eq!(
        furnace.items[1].as_ref().map(|s| (s.item, s.count)),
        Some((item_id("minecraft:coal"), 2))
    );
    assert!(furnace.items[0].is_none());
    // The apple is no fuel: it stays in the hopper.
    assert_eq!(count_of(&g, at(7, -60), "minecraft:apple"), 1);
}

#[test]
fn a_hopper_below_a_furnace_takes_the_output_but_only_buckets_from_the_fuel_slot() {
    let (mut g, _c) = world();
    put(&mut g, at(3, -60), "minecraft:furnace", &[]);
    hopper(&mut g, at(3, -61), "down");
    put(&mut g, at(3, -62), "minecraft:chest", &[]);
    fill(&mut g, at(3, -60), 2, some_stack("minecraft:iron_ingot", 2));
    fill(&mut g, at(3, -60), 1, some_stack("minecraft:coal", 1));
    steps(&mut g, 30);
    assert_eq!(count_of(&g, at(3, -62), "minecraft:iron_ingot"), 2);
    // The coal is not a bucket, so it stays in the fuel slot.
    assert_eq!(count_of(&g, at(3, -60), "minecraft:coal"), 1);
    assert_eq!(count_of(&g, at(3, -60), "minecraft:iron_ingot"), 0);

    fill(&mut g, at(3, -60), 1, some_stack("minecraft:bucket", 1));
    steps(&mut g, 10);
    assert_eq!(count_of(&g, at(3, -62), "minecraft:bucket"), 1);
}

#[test]
fn furnace_slots_accept_by_side_through_a_dropper_and_hoppers() {
    let (mut g, _c) = world();
    put(&mut g, at(3, -61), "minecraft:furnace", &[]);
    let inv = g.block_inv(at(3, -61)).unwrap();
    // From the top only the input slot; from a side only the fuel slot, and only fuel.
    let rest = g.inv_add_item(None, &inv, stack("minecraft:coal", 4), Some(Face::Up));
    assert_eq!(rest, None);
    assert_eq!(count_of(&g, at(3, -61), "minecraft:coal"), 4);
    assert_eq!(items_of(&g, at(3, -61))[0].as_ref().unwrap().count, 4);
    let rest = g.inv_add_item(None, &inv, stack("minecraft:stone", 1), Some(Face::East));
    assert_eq!(rest, Some(stack("minecraft:stone", 1)));
    let rest = g.inv_add_item(None, &inv, stack("minecraft:coal", 2), Some(Face::East));
    assert_eq!(rest, None);
    assert_eq!(items_of(&g, at(3, -61))[1].as_ref().unwrap().count, 2);
    // Nothing ever goes into the result slot.
    let rest = g.inv_add_item(None, &inv, stack("minecraft:stone", 1), None);
    assert_eq!(rest, Some(stack("minecraft:stone", 1)));
    assert!(items_of(&g, at(3, -61))[2].is_none());
}

#[test]
fn shulker_boxes_take_items_but_not_other_shulker_boxes() {
    let (mut g, _c) = world();
    put(&mut g, at(3, -60), "minecraft:shulker_box", &[]);
    hopper(&mut g, at(3, -59), "down");
    fill(
        &mut g,
        at(3, -59),
        0,
        some_stack("minecraft:shulker_box", 1),
    );
    fill(&mut g, at(3, -59), 1, some_stack("minecraft:stone", 1));
    steps(&mut g, 20);
    assert_eq!(count_of(&g, at(3, -60), "minecraft:stone"), 1);
    assert_eq!(count_of(&g, at(3, -60), "minecraft:shulker_box"), 0);
    assert_eq!(count_of(&g, at(3, -59), "minecraft:shulker_box"), 1);
}

#[test]
fn double_chests_are_one_container_for_a_hopper() {
    let (mut g, _c) = world();
    // A double chest facing north: the right half is on the east side, the left on the west.
    put(
        &mut g,
        at(3, -60),
        "minecraft:chest",
        &[("facing", "north"), ("type", "left")],
    );
    put(
        &mut g,
        at(4, -60),
        "minecraft:chest",
        &[("facing", "north"), ("type", "right")],
    );
    let inv = g.block_inv(at(3, -60)).unwrap();
    assert_eq!(g.inv_len(&inv), 54);
    // Fill the whole right half; the next item lands in the left half.
    for slot in 0..27 {
        fill(&mut g, at(4, -60), slot, some_stack("minecraft:stone", 64));
    }
    hopper(&mut g, at(3, -59), "down");
    fill(&mut g, at(3, -59), 0, some_stack("minecraft:dirt", 1));
    steps(&mut g, 3);
    assert_eq!(count_of(&g, at(3, -60), "minecraft:dirt"), 1);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:dirt"), 0);
    // A hopper under the right half sees the same container.
    hopper(&mut g, at(4, -61), "south");
    let seen = g.block_inv(at(4, -60)).unwrap();
    assert_eq!(g.inv_len(&seen), 54);
}

#[test]
fn a_full_target_stops_the_hopper_without_cooldown_churn() {
    let (mut g, _c) = world();
    hopper(&mut g, at(3, -60), "down");
    put(&mut g, at(3, -61), "minecraft:barrel", &[]);
    for slot in 0..27 {
        fill(&mut g, at(3, -61), slot, some_stack("minecraft:stone", 64));
    }
    fill(&mut g, at(3, -60), 0, some_stack("minecraft:dirt", 1));
    steps(&mut g, 20);
    assert_eq!(count_of(&g, at(3, -60), "minecraft:dirt"), 1);
    assert_eq!(g.hopper_cooldown(at(3, -60)), Some(0));
}

#[test]
fn a_powered_hopper_is_locked_until_the_power_goes() {
    let (mut g, _c) = world();
    hopper(&mut g, at(3, -60), "east");
    put(&mut g, at(4, -60), "minecraft:chest", &[]);
    fill(&mut g, at(3, -60), 0, some_stack("minecraft:stone", 2));
    place(&mut g, at(3, -60 + 1), "minecraft:redstone_block", &[]);
    steps(&mut g, 3);
    assert_eq!(prop_of(&g, at(3, -60), "enabled"), "false");
    steps(&mut g, 20);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:stone"), 0);
    place(&mut g, at(3, -59), "minecraft:air", &[]);
    steps(&mut g, 3);
    assert_eq!(prop_of(&g, at(3, -60), "enabled"), "true");
    steps(&mut g, 12);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:stone"), 2);
}

#[test]
fn a_hopper_collects_item_entities_in_the_box_above_it() {
    let (mut g, _c) = world();
    hopper(&mut g, at(3, -60), "down");
    let above = Position {
        x: 3.5,
        y: -59.0,
        z: 5.5,
    };
    let id = g
        .spawn_item_raw(above, stack("minecraft:stone", 2), Velocity::default(), 40)
        .unwrap();
    // A second item far to the side stays.
    let beside = g
        .spawn_item_raw(
            Position {
                x: 6.5,
                y: -59.0,
                z: 5.5,
            },
            stack("minecraft:stone", 1),
            Velocity::default(),
            0,
        )
        .unwrap();
    step(&mut g);
    // The pick-up delay does not matter to a hopper; one stack at a time, the whole stack.
    assert_eq!(count_of(&g, at(3, -60), "minecraft:stone"), 2);
    assert!(!g.items.contains_key(&id));
    assert!(g.items.contains_key(&beside));
}

#[test]
fn a_solid_block_above_a_hopper_stops_it_from_collecting_items() {
    let (mut g, _c) = world();
    hopper(&mut g, at(3, -60), "down");
    put(&mut g, at(3, -59), "minecraft:stone", &[]);
    let id = g
        .spawn_item_raw(
            Position {
                x: 3.5,
                y: -59.0,
                z: 5.5,
            },
            stack("minecraft:stone", 1),
            Velocity::default(),
            0,
        )
        .unwrap();
    steps(&mut g, 3);
    assert_eq!(count_of(&g, at(3, -60), "minecraft:stone"), 0);
    let _ = id;
}

#[test]
fn comparators_read_the_fill_of_a_hopper() {
    let (mut g, _c) = world();
    hopper(&mut g, at(3, -60), "down");
    assert_eq!(g.analog_output(at(3, -60)), Some(0));
    fill(&mut g, at(3, -60), 0, some_stack("minecraft:stone", 64));
    // One full slot of five: 1 + floor(14 / 5).
    assert_eq!(g.analog_output(at(3, -60)), Some(3));
    for slot in 1..5 {
        fill(&mut g, at(3, -60), slot, some_stack("minecraft:stone", 64));
    }
    assert_eq!(g.analog_output(at(3, -60)), Some(15));
}

#[test]
fn a_hopper_that_receives_from_a_hopper_keeps_both_on_the_same_eight_tick_beat() {
    let (mut g, _c) = world();
    hopper(&mut g, at(3, -59), "down");
    hopper(&mut g, at(3, -60), "down");
    put(&mut g, at(3, -61), "minecraft:chest", &[]);
    fill(&mut g, at(3, -59), 0, some_stack("minecraft:stone", 2));
    steps(&mut g, 2);
    // Tick 1: hoppers tick in placement order (`Level.tickBlockEntities`). The upper one
    // pushes one item into the empty lower one, which starts the lower one's cooldown before
    // it could pull the other. Both are then busy for eight ticks.
    assert_eq!(count_of(&g, at(3, -60), "minecraft:stone"), 1);
    assert_eq!(count_of(&g, at(3, -59), "minecraft:stone"), 1);
    assert_eq!(count_of(&g, at(3, -61), "minecraft:stone"), 0);
    steps(&mut g, 20);
    assert_eq!(count_of(&g, at(3, -61), "minecraft:stone"), 2);
}

// ---- droppers ----

fn dropper(g: &mut Game, pos: BlockPos, facing: &str) {
    put(g, pos, "minecraft:dropper", &[("facing", facing)]);
}

#[test]
fn a_dropper_fires_four_ticks_after_a_rising_edge_and_only_once_per_edge() {
    let (mut g, _c) = world();
    dropper(&mut g, at(3, -60), "east");
    put(&mut g, at(4, -60), "minecraft:chest", &[]);
    fill(&mut g, at(3, -60), 4, some_stack("minecraft:stone", 3));
    place(&mut g, at(3, -59), "minecraft:redstone_block", &[]);
    assert_eq!(prop_of(&g, at(3, -60), "triggered"), "true");
    steps(&mut g, 3);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:stone"), 0);
    steps(&mut g, 2);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:stone"), 1);
    steps(&mut g, 20);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:stone"), 1);
    assert_eq!(count_of(&g, at(3, -60), "minecraft:stone"), 2);
    // Power off and on again: one more.
    place(&mut g, at(3, -59), "minecraft:air", &[]);
    assert_eq!(prop_of(&g, at(3, -60), "triggered"), "false");
    place(&mut g, at(3, -59), "minecraft:redstone_block", &[]);
    steps(&mut g, 6);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:stone"), 2);
}

#[test]
fn a_dropper_reacts_to_power_one_block_above_it_like_a_piston() {
    let (mut g, _c) = world();
    dropper(&mut g, at(3, -60), "east");
    put(&mut g, at(4, -60), "minecraft:chest", &[]);
    fill(&mut g, at(3, -60), 0, some_stack("minecraft:stone", 1));
    // The block above the dropper's neighbour above: power at pos.above() counts.
    place(&mut g, at(3, -58), "minecraft:redstone_block", &[]);
    steps(&mut g, 6);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:stone"), 1);
}

#[test]
fn droppers_chain_into_a_chest() {
    let (mut g, _c) = world();
    dropper(&mut g, at(3, -60), "east");
    dropper(&mut g, at(4, -60), "east");
    put(&mut g, at(5, -60), "minecraft:chest", &[]);
    fill(&mut g, at(3, -60), 0, some_stack("minecraft:stone", 2));
    // Power from the side: a block above a dropper would also reach its neighbour through
    // the quasi-connectivity of the block above.
    place(
        &mut g,
        BlockPos::new(3, -60, 6),
        "minecraft:redstone_block",
        &[],
    );
    steps(&mut g, 6);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:stone"), 1);
    place(
        &mut g,
        BlockPos::new(4, -60, 6),
        "minecraft:redstone_block",
        &[],
    );
    steps(&mut g, 6);
    assert_eq!(count_of(&g, at(5, -60), "minecraft:stone"), 1);
    assert_eq!(count_of(&g, at(3, -60), "minecraft:stone"), 1);
}

#[test]
fn a_dropper_throws_the_item_out_with_the_vanilla_velocity() {
    let (mut g, _c) = world();
    dropper(&mut g, at(3, -60), "east");
    fill(&mut g, at(3, -60), 0, some_stack("minecraft:stone", 2));
    fire(&mut g, at(3, -60));
    assert_eq!(g.items.len(), 1);
    let item = g.items.values().next().unwrap();
    assert_eq!(item.stack, stack("minecraft:stone", 1));
    // Start 0.7 blocks in front of the centre, 0.15625 below it.
    assert!((item.position.x - 4.2).abs() < 1e-9, "{:?}", item.position);
    assert!(
        (item.position.y - (-59.5 - 0.15625)).abs() < 1e-9,
        "{:?}",
        item.position
    );
    assert!(
        (0.0..0.45).contains(&item.velocity.x),
        "{:?}",
        item.velocity
    );
    assert!(
        (0.0..0.45).contains(&item.velocity.y),
        "{:?}",
        item.velocity
    );
    assert_eq!(item.pickup_delay, 0);
    assert_eq!(count_of(&g, at(3, -60), "minecraft:stone"), 1);
}

#[test]
fn an_empty_dropper_clicks_and_the_slot_choice_covers_every_filled_slot() {
    let (mut g, mut c) = world();
    dropper(&mut g, at(3, -60), "east");
    put(&mut g, at(4, -60), "minecraft:chest", &[]);
    c.drain();
    place(&mut g, at(3, -59), "minecraft:redstone_block", &[]);
    steps(&mut g, 6);
    assert!(sounds(&c.drain()).contains(&"minecraft:block.dispenser.fail".to_string()));

    // Random slot: over many dispenses each of the three filled slots is chosen.
    let mut seen = std::collections::HashSet::new();
    for _ in 0..60 {
        for slot in [1u8, 4, 7] {
            fill(&mut g, at(3, -60), slot, some_stack("minecraft:stone", 1));
        }
        let state = g.block_at(at(3, -60)).unwrap();
        g.dispense_from(at(3, -60), state);
        for slot in [1u8, 4, 7] {
            if items_of(&g, at(3, -60))[usize::from(slot)].is_none() {
                seen.insert(slot);
            }
        }
        // Empty the chest so it never fills.
        for slot in 0..27 {
            fill(&mut g, at(4, -60), slot, None);
        }
        for slot in [1u8, 4, 7] {
            fill(&mut g, at(3, -60), slot, None);
        }
    }
    assert_eq!(seen.len(), 3);
}

// ---- dispensers ----

fn dispenser(g: &mut Game, pos: BlockPos, facing: &str) {
    put(g, pos, "minecraft:dispenser", &[("facing", facing)]);
}

#[test]
fn a_dispenser_launches_snowballs_and_eggs_and_plays_the_launch_sound() {
    for (item, kind) in [
        ("minecraft:snowball", ProjectileKind::Snowball),
        ("minecraft:egg", ProjectileKind::Egg),
    ] {
        let (mut g, mut c) = world();
        dispenser(&mut g, at(3, -60), "east");
        fill(&mut g, at(3, -60), 0, some_stack(item, 2));
        c.drain();
        place(&mut g, at(3, -59), "minecraft:redstone_block", &[]);
        steps(&mut g, 5);
        assert_eq!(g.projectiles.len(), 1);
        let projectile = g.projectiles.values().next().unwrap();
        assert_eq!(projectile.kind, kind);
        assert!(projectile.velocity.x > 0.8, "{:?}", projectile.velocity);
        assert_eq!(count_of(&g, at(3, -60), item), 1);
        assert!(sounds(&c.drain()).contains(&"minecraft:block.dispenser.launch".to_string()));
    }
}

#[test]
fn a_dispenser_throws_other_items_like_a_dropper_and_plays_the_dispense_sound() {
    let (mut g, mut c) = world();
    dispenser(&mut g, at(3, -60), "up");
    fill(
        &mut g,
        at(3, -60),
        0,
        some_stack("minecraft:ender_pearl", 1),
    );
    c.drain();
    fire(&mut g, at(3, -60));
    assert_eq!(g.items.len(), 1);
    assert!(g.projectiles.is_empty());
    assert!(sounds(&c.drain()).contains(&"minecraft:block.dispenser.dispense".to_string()));
    assert_eq!(count_of(&g, at(3, -60), "minecraft:ender_pearl"), 0);
}

#[test]
fn a_dispenser_applies_spawn_egg_components_before_publishing() {
    let (mut g, _c) = world();
    dispenser(&mut g, at(3, -60), "east");
    let data = composter_nbt::Compound::new().with("id", "minecraft:cow").with("Age", -91).with("Health", 4.0_f32);
    let components = composter_nbt::Compound::new().with("minecraft:entity_data", data);
    let mut stack = some_stack("minecraft:cow_spawn_egg", 2).unwrap();
    stack.meta = Some(std::sync::Arc::new(composter_world::ItemMeta {
        disk_components: Some(composter_world::ItemDiskComponents::from_nbt(components).unwrap()),
        ..Default::default()
    }));
    fill(&mut g, at(3, -60), 0, Some(stack));
    fire(&mut g, at(3, -60));
    let cow = g.mobs.values().next().unwrap();
    assert_eq!(cow.health, 4.0);
    assert!((80..=91).contains(&cow.baby_ticks));
    assert_eq!(count_of(&g, at(3, -60), "minecraft:cow_spawn_egg"), 1);
}

#[test]
fn a_dispenser_spawns_the_mob_of_a_spawn_egg() {
    let (mut g, _c) = world();
    dispenser(&mut g, at(3, -60), "east");
    fill(
        &mut g,
        at(3, -60),
        0,
        some_stack("minecraft:cow_spawn_egg", 2),
    );
    fire(&mut g, at(3, -60));
    assert_eq!(g.mobs.len(), 1);
    let mob = g.mobs.values().next().unwrap();
    assert_eq!(mob.position.x, 4.5);
    assert_eq!(mob.position.z, 5.5);
    assert_eq!(count_of(&g, at(3, -60), "minecraft:cow_spawn_egg"), 1);
}

#[test]
fn a_dispenser_lights_a_fire_with_flint_and_steel_and_wears_the_tool_down() {
    let (mut g, mut c) = world();
    dispenser(&mut g, at(3, -60), "east");
    fill(
        &mut g,
        at(3, -60),
        0,
        some_stack("minecraft:flint_and_steel", 1),
    );
    fire(&mut g, at(3, -60));
    assert_eq!(
        blocks::name(g.block_at(at(4, -60)).unwrap()),
        Some("minecraft:fire")
    );
    let left = items_of(&g, at(3, -60))[0].clone().unwrap();
    assert_eq!(left.damage, 1);
    // Fire already there: nothing to light, the fail sound plays and the tool is unharmed.
    c.drain();
    fire(&mut g, at(3, -60));
    assert!(sounds(&c.drain()).contains(&"minecraft:block.dispenser.fail".to_string()));
    assert_eq!(items_of(&g, at(3, -60))[0].as_ref().unwrap().damage, 1);
}

#[test]
fn a_dispenser_places_a_shulker_box_with_its_contents() {
    let (mut g, _c) = world();
    dispenser(&mut g, at(3, -60), "east");
    let mut inner = stack("minecraft:diamond", 5);
    inner.count = 5;
    let mut shulker = stack("minecraft:purple_shulker_box", 1);
    shulker.meta = Some(Arc::new(crate::session::ItemMeta {
        container: Some(Arc::from(vec![Some(inner.clone())])),
        ..Default::default()
    }));
    fill(&mut g, at(3, -60), 0, Some(shulker));
    fire(&mut g, at(3, -60));
    let placed = g.block_at(at(4, -60)).unwrap();
    assert_eq!(blocks::name(placed), Some("minecraft:purple_shulker_box"));
    assert_eq!(count_of(&g, at(4, -60), "minecraft:diamond"), 5);
    assert_eq!(items_of(&g, at(3, -60))[0], None);
    // Solid ground below the target: the box faces up.
    assert_eq!(prop_of(&g, at(4, -60), "facing"), "up");
}

#[test]
fn a_dispenser_dresses_the_player_in_front_of_it() {
    let (mut g, c) = world();
    // The player stands at (0.5, -60, 0.5): the block in front of the dispenser.
    dispenser(&mut g, BlockPos::new(0, -60, -1), "south");
    fill(
        &mut g,
        BlockPos::new(0, -60, -1),
        0,
        some_stack("minecraft:iron_helmet", 2),
    );
    fire(&mut g, BlockPos::new(0, -60, -1));
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(crate::session::HEAD_SLOT)),
        some_stack("minecraft:iron_helmet", 1)
    );
    assert_eq!(
        count_of(&g, BlockPos::new(0, -60, -1), "minecraft:iron_helmet"),
        1
    );
    // A second helmet has nowhere to go and is thrown out instead.
    fire(&mut g, BlockPos::new(0, -60, -1));
    assert_eq!(g.items.len(), 1);
}

// ---- windows ----

#[test]
fn hoppers_droppers_and_dispensers_open_windows_with_their_own_sizes() {
    for (name, kind, size) in [
        ("minecraft:hopper", ContainerKind::Hopper, 5),
        ("minecraft:dropper", ContainerKind::Dropper, 9),
        ("minecraft:dispenser", ContainerKind::Dispenser, 9),
    ] {
        let (mut g, mut c) = world();
        set_mode(&mut g, &c, GameMode::Survival);
        let pos = BlockPos::new(3, -60, 0);
        put(&mut g, pos, name, &[]);
        c.drain();
        c.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Face::Up,
            cursor: [0.5, 0.5, 0.5],
        });
        step(&mut g);
        let opened: Vec<_> = c
            .drain()
            .into_iter()
            .filter_map(|u| match u {
                ViewUpdate::OpenContainer {
                    kind, title, items, ..
                } => Some((kind, title, items.len())),
                _ => None,
            })
            .collect();
        assert_eq!(opened.len(), 1, "{name}");
        assert_eq!((opened[0].0, opened[0].2), (kind, size), "{name}");
        // Items move in, and slots past the end do not exist.
        give(
            &mut g,
            &c,
            Slot::Inventory(0),
            some_stack("minecraft:stone", 4),
        );
        c.send(ClientAction::MoveItems {
            from: Slot::Inventory(0),
            to: Slot::Container(size as u8 - 1),
            count: 4,
        });
        c.send(ClientAction::MoveItems {
            from: Slot::Container(size as u8 - 1),
            to: Slot::Container(size as u8),
            count: 1,
        });
        step(&mut g);
        assert_eq!(count_of(&g, pos, "minecraft:stone"), 4, "{name}");
        assert_eq!(items_of(&g, pos).len(), size);
    }
}

// ---- storage ----

#[test]
fn hoppers_droppers_and_dispensers_survive_a_restart() {
    use composter_anvil::{AnvilStateStorage, AnvilStorage};

    let dir = std::env::temp_dir().join(format!(
        "composter-hopper-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    let open = || {
        game_with(
            config(2, 4),
            Arc::new(FlatGenerator),
            Box::new(AnvilStorage::open(&dir).unwrap()),
            Box::new(AnvilStateStorage::open(&dir, &dir).unwrap()),
        )
    };
    {
        let mut g = open();
        let _c = loaded(&mut g, "alice", 2);
        hopper(&mut g, at(3, -60), "south");
        dropper(&mut g, at(4, -60), "north");
        dispenser(&mut g, at(5, -60), "up");
        fill(&mut g, at(3, -60), 1, some_stack("minecraft:stone", 7));
        fill(&mut g, at(3, -60), 4, some_stack("minecraft:apple", 2));
        g.set_hopper_cooldown(at(3, -60), 5);
        fill(&mut g, at(4, -60), 8, some_stack("minecraft:coal", 3));
        fill(&mut g, at(5, -60), 0, some_stack("minecraft:snowball", 16));
        *g.chunks.container_mut(at(3, -60)).unwrap().1 = Some("Sorter".to_string());
        g.shutdown("restart");
    }
    {
        let mut g = open();
        g.chunks.acquire(at(3, -60).chunk());
        assert!(g.chunks.ensure(at(3, -60).chunk()));
        assert_eq!(count_of(&g, at(3, -60), "minecraft:stone"), 7);
        assert_eq!(
            items_of(&g, at(3, -60))[4],
            some_stack("minecraft:apple", 2)
        );
        assert_eq!(items_of(&g, at(3, -60)).len(), 5);
        assert_eq!(g.hopper_cooldown(at(3, -60)), Some(5));
        assert_eq!(g.chunks.container(at(3, -60)).unwrap().1, Some("Sorter"));
        assert_eq!(prop_of(&g, at(3, -60), "facing"), "south");
        assert!(g.chunks.hoppers.contains_key(&at(3, -60)));
        assert_eq!(items_of(&g, at(4, -60)).len(), 9);
        assert_eq!(items_of(&g, at(4, -60))[8], some_stack("minecraft:coal", 3));
        assert_eq!(
            items_of(&g, at(5, -60))[0],
            some_stack("minecraft:snowball", 16)
        );
        g.shutdown("done");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

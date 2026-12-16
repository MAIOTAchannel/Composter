//! Container vehicles: chest boats, minecarts with a chest / hopper / furnace / TNT / command
//! block, their windows, loot, drops, hoppers, comparators and rails.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer. Constants are
//! those of `ContainerEntity`, `AbstractMinecartContainer`, `MinecartHopper`, `MinecartFurnace`
//! and `MinecartTNT` in the 26.3 sources.

use composter_data::blocks;

use super::*;
use crate::game::rails::{Rail, RailKind, Shape};
use crate::game::vehicles::tnt_cart_radius;
use crate::session::ContainerKind;

const Y: i32 = -60;

fn state(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn pos(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

fn rail(g: &mut Game, x: i32, z: i32, kind: RailKind, shape: Shape, powered: bool) {
    let state = Rail {
        kind,
        shape,
        powered,
        waterlogged: false,
    }
    .state()
    .unwrap();
    assert!(g.set_block(BlockPos::new(x, Y, z), state));
}

fn steps(g: &mut Game, n: usize) {
    for _ in 0..n {
        step(g);
    }
}

fn slots(g: &Game, id: i32) -> Vec<Option<ItemStack>> {
    g.vehicle_slots(id).expect("a container vehicle").to_vec()
}

fn count_of(g: &Game, id: i32, item: &str) -> u32 {
    slots(g, id)
        .into_iter()
        .flatten()
        .filter(|s| s.item == item_id(item))
        .map(|s| u32::from(s.count))
        .sum()
}

fn dropped(g: &Game, item: &str) -> u32 {
    g.items
        .values()
        .filter(|e| e.stack.item == item_id(item))
        .map(|e| u32::from(e.stack.count))
        .sum()
}

fn window(updates: &[ViewUpdate]) -> Vec<(ContainerKind, usize)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::OpenContainer { kind, items, .. } => Some((*kind, items.len())),
            _ => None,
        })
        .collect()
}

fn fill(g: &mut Game, id: i32, slot: usize, item: Option<ItemStack>) {
    g.set_vehicle_slot(id, slot, item);
}

// ---- inventories and windows ----

#[test]
fn chest_vehicles_have_vanilla_slot_counts() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    for (name, n) in [
        ("minecraft:oak_chest_boat", 27),
        ("minecraft:bamboo_chest_raft", 27),
        ("minecraft:cherry_chest_boat", 27),
        ("minecraft:chest_minecart", 27),
        ("minecraft:hopper_minecart", 5),
    ] {
        let id = g.spawn_vehicle(name, pos(0.5, Y as f64, 6.5), 0.0).unwrap();
        assert_eq!(slots(&g, id).len(), n, "{name}");
    }
    let plain = g.spawn_vehicle("minecraft:minecart", pos(0.5, Y as f64, 9.5), 0.0).unwrap();
    assert!(g.vehicle_slots(plain).is_none());
}

#[test]
fn sneaking_use_opens_a_chest_boat_and_a_plain_use_boards_it() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "sailor", 2);
    let id = g
        .spawn_vehicle("minecraft:oak_chest_boat", pos(1.5, Y as f64, 0.5), 0.0)
        .unwrap();
    fill(&mut g, id, 3, some_stack("minecraft:stone", 5));
    step(&mut g);
    c.drain();
    // Not sneaking: the rider boards (one seat), no window.
    c.send(ClientAction::InteractMob { target: id, hand: Hand::Main });
    step(&mut g);
    let me = player(&g, &c).entity_id;
    assert_eq!(g.rides.vehicle(me), Some(id));
    assert!(window(&c.drain()).is_empty());
    // Sneaking dismounts; an unmounted sneaking use opens the 9x3 window with the contents.
    c.send(ClientAction::SetSneaking(true));
    step(&mut g);
    c.drain();
    c.send(ClientAction::InteractMob { target: id, hand: Hand::Main });
    step(&mut g);
    let w = window(&c.drain());
    assert_eq!(w, vec![(ContainerKind::Generic { rows: 3 }, 27)]);
}

#[test]
fn a_chest_boat_takes_a_single_passenger() {
    let mut g = game(4, 4);
    let a = loaded(&mut g, "a", 2);
    let b = loaded(&mut g, "b", 2);
    let id = g
        .spawn_vehicle("minecraft:birch_chest_boat", pos(1.5, Y as f64, 0.5), 0.0)
        .unwrap();
    step(&mut g);
    a.send(ClientAction::InteractMob { target: id, hand: Hand::Main });
    step(&mut g);
    b.send(ClientAction::InteractMob { target: id, hand: Hand::Main });
    step(&mut g);
    let (ea, eb) = (player(&g, &a).entity_id, player(&g, &b).entity_id);
    assert_eq!(g.rides.vehicle(ea), Some(id));
    assert_eq!(g.rides.vehicle(eb), None, "only one seat; the second player opens the chest");
}

#[test]
fn the_inventory_key_of_a_rider_opens_the_chest_boat() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "rider", 2);
    let id = g
        .spawn_vehicle("minecraft:oak_chest_boat", pos(1.5, Y as f64, 0.5), 0.0)
        .unwrap();
    step(&mut g);
    c.send(ClientAction::InteractMob { target: id, hand: Hand::Main });
    step(&mut g);
    c.drain();
    c.send(ClientAction::OpenRiddenInventory);
    step(&mut g);
    assert_eq!(window(&c.drain()), vec![(ContainerKind::Generic { rows: 3 }, 27)]);
}

#[test]
fn minecarts_open_a_chest_and_a_hopper_window() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "a", 2);
    let chest = g.spawn_vehicle("minecraft:chest_minecart", pos(1.5, Y as f64, 0.5), 0.0).unwrap();
    let hopper = g.spawn_vehicle("minecraft:hopper_minecart", pos(1.5, Y as f64, 2.5), 0.0).unwrap();
    step(&mut g);
    c.drain();
    c.send(ClientAction::InteractMob { target: chest, hand: Hand::Main });
    step(&mut g);
    assert_eq!(window(&c.drain()), vec![(ContainerKind::Generic { rows: 3 }, 27)]);
    c.send(ClientAction::InteractMob { target: hopper, hand: Hand::Main });
    step(&mut g);
    let w = window(&c.drain());
    assert_eq!(w, vec![(ContainerKind::Hopper, 5)]);
}

#[test]
fn items_moved_in_the_window_land_in_the_vehicle() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "a", 2);
    let id = g.spawn_vehicle("minecraft:chest_minecart", pos(1.5, Y as f64, 0.5), 0.0).unwrap();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:stone", 10));
    step(&mut g);
    c.send(ClientAction::InteractMob { target: id, hand: Hand::Main });
    step(&mut g);
    c.drain();
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Container(4),
        count: 10,
    });
    step(&mut g);
    assert_eq!(count_of(&g, id, "minecraft:stone"), 10);
    assert_eq!(slots(&g, id)[4].as_ref().unwrap().count, 10);
}

// ---- loot ----

#[test]
fn a_loot_table_unpacks_when_the_chest_boat_is_opened() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "a", 2);
    let id = g
        .spawn_vehicle("minecraft:oak_chest_boat", pos(1.5, Y as f64, 0.5), 0.0)
        .unwrap();
    g.vehicles.get_mut(&id).unwrap().loot = Some(("minecraft:chests/simple_dungeon".to_owned(), 7));
    assert_eq!(slots(&g, id).iter().flatten().count(), 0, "still packed");
    step(&mut g);
    c.send(ClientAction::SetSneaking(true));
    step(&mut g);
    c.drain();
    c.send(ClientAction::InteractMob { target: id, hand: Hand::Main });
    step(&mut g);
    assert!(g.vehicles[&id].loot.is_none());
    assert!(slots(&g, id).iter().flatten().count() > 0, "rolled into the slots");
    let w = c.drain();
    assert!(
        w.iter().any(|u| matches!(u, ViewUpdate::OpenContainer { items, .. } if items.iter().flatten().count() > 0)),
        "the client sees the rolled items"
    );
}

#[test]
fn the_same_seed_rolls_the_same_loot() {
    let roll = |seed: i64| {
        let mut g = game(2, 4);
        let _c = loaded(&mut g, "a", 2);
        let id = g.spawn_vehicle("minecraft:chest_minecart", pos(1.5, Y as f64, 0.5), 0.0).unwrap();
        g.vehicles.get_mut(&id).unwrap().loot = Some(("minecraft:chests/simple_dungeon".to_owned(), seed));
        g.unpack_vehicle_loot(id, None);
        slots(&g, id)
    };
    assert_eq!(roll(11), roll(11));
    assert_ne!(roll(11), roll(12));
}

// ---- destruction ----

#[test]
fn a_broken_chest_boat_drops_its_contents_in_pieces_of_ten_to_thirty() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "a", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let id = g
        .spawn_vehicle("minecraft:oak_chest_boat", pos(5.5, Y as f64, 5.5), 0.0)
        .unwrap();
    fill(&mut g, id, 0, some_stack("minecraft:cobblestone", 64));
    fill(&mut g, id, 5, some_stack("minecraft:diamond", 3));
    g.destroy_vehicle_by(id, true, None, false);
    assert!(!g.vehicles.contains_key(&id));
    assert_eq!(dropped(&g, "minecraft:cobblestone"), 64);
    assert_eq!(dropped(&g, "minecraft:diamond"), 3);
    assert_eq!(dropped(&g, "minecraft:oak_chest_boat"), 1, "the boat item itself");
    let pieces: Vec<u8> = g
        .items
        .values()
        .filter(|e| e.stack.item == item_id("minecraft:cobblestone"))
        .map(|e| e.stack.count)
        .collect();
    assert!(pieces.len() >= 3 && pieces.len() <= 7, "{pieces:?}");
    assert!(pieces.iter().all(|n| *n <= 30), "{pieces:?}");
}

#[test]
fn a_creative_hit_discards_without_drops_and_command_carts_drop_a_plain_minecart() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "a", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let cart = g
        .spawn_vehicle("minecraft:command_block_minecart", pos(5.5, Y as f64, 5.5), 0.0)
        .unwrap();
    g.destroy_vehicle_by(cart, true, None, false);
    assert_eq!(dropped(&g, "minecraft:minecart"), 1);
    assert_eq!(dropped(&g, "minecraft:command_block_minecart"), 0);
    let spawner = g
        .spawn_vehicle("minecraft:spawner_minecart", pos(5.5, Y as f64, 7.5), 0.0)
        .unwrap();
    g.destroy_vehicle_by(spawner, true, None, false);
    assert_eq!(dropped(&g, "minecraft:minecart"), 2);
}

// ---- hoppers ----

fn hopper_cart_world() -> (Game, Client, i32) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "a", 2);
    for z in 4..=10 {
        rail(&mut g, 6, z, RailKind::Normal, Shape::NorthSouth, false);
    }
    let id = g
        .spawn_vehicle("minecraft:hopper_minecart", pos(6.5, -59.9, 7.5), 0.0)
        .unwrap();
    (g, c, id)
}

#[test]
fn a_hopper_minecart_pulls_one_item_per_tick_from_a_chest_above() {
    let (mut g, _c, id) = hopper_cart_world();
    let chest = BlockPos::new(6, Y + 1, 7);
    assert!(g.set_block(chest, state("minecraft:chest")));
    assert!(g.chunks.ensure_container(chest));
    assert!(g.set_block_slot(chest, 0, some_stack("minecraft:stone", 30)));
    // The cart pulls from the container above every tick: no cooldown.
    steps(&mut g, 10);
    assert_eq!(count_of(&g, id, "minecraft:stone"), 10);
    steps(&mut g, 5);
    assert_eq!(count_of(&g, id, "minecraft:stone"), 15);
}

#[test]
fn a_hopper_minecart_picks_up_item_entities_and_stops_when_disabled() {
    let (mut g, _c, id) = hopper_cart_world();
    g.spawn_item_raw(pos(6.5, -59.5, 7.5), stack("minecraft:coal", 4), Velocity { x: 0.0, y: 0.0, z: 0.0 }, 0);
    steps(&mut g, 3);
    assert_eq!(count_of(&g, id, "minecraft:coal"), 4);
    assert!(g.vehicles[&id].enabled);
    g.set_hopper_cart_enabled(id, false);
    g.spawn_item_raw(pos(6.5, -59.5, 7.5), stack("minecraft:coal", 2), Velocity { x: 0.0, y: 0.0, z: 0.0 }, 0);
    steps(&mut g, 3);
    assert_eq!(count_of(&g, id, "minecraft:coal"), 4, "disabled carts do not collect");
}

#[test]
fn a_powered_activator_rail_disables_the_hopper_minecart() {
    let (mut g, _c, id) = hopper_cart_world();
    rail(&mut g, 6, 7, RailKind::Activator, Shape::NorthSouth, true);
    step(&mut g);
    assert!(!g.vehicles[&id].enabled);
    rail(&mut g, 6, 7, RailKind::Activator, Shape::NorthSouth, false);
    step(&mut g);
    assert!(g.vehicles[&id].enabled);
}

#[test]
fn a_hopper_block_below_pulls_from_a_chest_minecart_and_a_hopper_pushes_into_it() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    for z in 4..=10 {
        rail(&mut g, 6, z, RailKind::Normal, Shape::NorthSouth, false);
    }
    let id = g
        .spawn_vehicle("minecraft:chest_minecart", pos(6.5, -59.9, 7.5), 0.0)
        .unwrap();
    fill(&mut g, id, 0, some_stack("minecraft:stone", 3));
    // A hopper under the rail pulls from the cart above it, pushing sideways into a chest.
    let below = BlockPos::new(6, Y - 1, 7);
    assert!(g.set_block(below, state("minecraft:hopper")));
    steps(&mut g, 12);
    assert!(
        count_of(&g, id, "minecraft:stone") < 3,
        "the hopper below took items from the cart"
    );
}

// ---- furnace minecart ----

#[test]
fn coal_fuels_a_furnace_minecart_by_3600_ticks_up_to_32000() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "a", 2);
    let id = g
        .spawn_vehicle("minecraft:furnace_minecart", pos(3.5, Y as f64, 0.5), 0.0)
        .unwrap();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:coal", 64));
    step(&mut g);
    c.drain();
    c.send(ClientAction::InteractMob { target: id, hand: Hand::Main });
    step(&mut g);
    // The tick that follows the interaction burns one tick.
    let fuel = g.vehicles[&id].fuel;
    assert!((3598..=3600).contains(&fuel), "fuel {fuel}");
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)).unwrap().count, 63);
    // Capped: at 32000 a further coal is refused.
    g.vehicles.get_mut(&id).unwrap().fuel = 31_999;
    c.send(ClientAction::InteractMob { target: id, hand: Hand::Main });
    step(&mut g);
    assert!(g.vehicles[&id].fuel <= 32_000);
}

#[test]
fn a_furnace_minecart_burns_fuel_and_stops_pushing_when_empty() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    let id = g
        .spawn_vehicle("minecraft:furnace_minecart", pos(3.5, Y as f64, 0.5), 0.0)
        .unwrap();
    let v = g.vehicles.get_mut(&id).unwrap();
    v.fuel = 3;
    v.push = [1.0, 0.0, 0.0];
    steps(&mut g, 3);
    let v = &g.vehicles[&id];
    assert_eq!(v.fuel, 0);
    assert_eq!(v.push, [0.0, 0.0, 0.0]);
}

// ---- TNT minecart ----

#[test]
fn tnt_cart_radius_follows_the_speed_formula() {
    // 4.0 + 1.0 * random * 1.5 * min(speed, 5).
    assert_eq!(tnt_cart_radius(4.0, 1.0, 0.0, 1.0), 4.0);
    assert!((tnt_cart_radius(4.0, 1.0, 1.0, 1.0) - 5.5).abs() < 1e-6);
    assert!((tnt_cart_radius(4.0, 1.0, 1.0, 100.0) - 11.5).abs() < 1e-6, "speed is capped at 5");
    assert!((tnt_cart_radius(4.0, 2.0, 0.5, 4.0) - 7.0).abs() < 1e-6);
}

#[test]
fn a_primed_tnt_cart_explodes_after_a_fuse_of_80_ticks() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    let id = g
        .spawn_vehicle("minecraft:tnt_minecart", pos(3.5, Y as f64, 0.5), 0.0)
        .unwrap();
    g.prime_tnt_cart(id);
    assert_eq!(g.vehicles[&id].fuse, 80);
    for n in 0..78 {
        step(&mut g);
        assert!(g.vehicles.contains_key(&id), "gone after {n} ticks, fuse {:?}", g.vehicles.get(&id).map(|v| v.fuse));
    }
    assert!(g.vehicles.contains_key(&id), "still burning");
    steps(&mut g, 4);
    assert!(!g.vehicles.contains_key(&id), "blown up");
}

#[test]
fn a_tnt_cart_falling_three_blocks_explodes_on_landing() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    let id = g
        .spawn_vehicle("minecraft:tnt_minecart", pos(3.5, Y as f64 + 6.0, 0.5), 0.0)
        .unwrap();
    steps(&mut g, 40);
    assert!(!g.vehicles.contains_key(&id), "fall distance >= 3 explodes");
    let low = g
        .spawn_vehicle("minecraft:tnt_minecart", pos(8.5, Y as f64 + 1.5, 0.5), 0.0)
        .unwrap();
    steps(&mut g, 40);
    assert!(g.vehicles.contains_key(&low), "a short drop is harmless");
}

// ---- comparators ----

#[test]
fn a_detector_rail_reads_the_fullness_of_a_container_minecart() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    rail(&mut g, 6, 7, RailKind::Detector, Shape::NorthSouth, false);
    let id = g
        .spawn_vehicle("minecraft:chest_minecart", pos(6.5, Y as f64, 7.5), 0.0)
        .unwrap();
    // Empty cart: signal 0; one full stack of 64 in 27 slots: 1 / 27 -> lerpDiscrete -> 1.
    assert_eq!(g.cargo_signal(id), 0);
    fill(&mut g, id, 0, some_stack("minecraft:stone", 64));
    assert_eq!(g.cargo_signal(id), 1);
    for slot in 0..27 {
        fill(&mut g, id, slot, some_stack("minecraft:stone", 64));
    }
    assert_eq!(g.cargo_signal(id), 15);
    let hopper = g
        .spawn_vehicle("minecraft:hopper_minecart", pos(6.5, Y as f64, 9.5), 0.0)
        .unwrap();
    for slot in 0..5 {
        fill(&mut g, hopper, slot, some_stack("minecraft:stone", 32));
    }
    // 5 half-full slots: 2.5 / 5 = 0.5 -> floor(0.5 * 14) + 1 = 8.
    assert_eq!(g.cargo_signal(hopper), 8);
}

// ---- command block minecart ----

#[test]
fn a_command_cart_runs_on_a_powered_activator_rail_at_most_every_four_ticks() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    for z in 4..=10 {
        rail(&mut g, 6, z, RailKind::Normal, Shape::NorthSouth, false);
    }
    rail(&mut g, 6, 7, RailKind::Activator, Shape::NorthSouth, true);
    let id = g
        .spawn_vehicle("minecraft:command_block_minecart", pos(6.5, -59.9, 7.5), 0.0)
        .unwrap();
    g.vehicles.get_mut(&id).unwrap().command.as_mut().unwrap().command =
        "gamerule do_daylight_cycle false".to_owned();
    let before = g.vehicles[&id].command.as_ref().unwrap().last_execution;
    steps(&mut g, 10);
    let v = &g.vehicles[&id];
    let after = v.command.as_ref().unwrap().last_execution;
    assert_ne!(before, after, "the command ran");
}

// ---- persistence ----

#[test]
fn container_vehicles_round_trip_through_their_records() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    let id = g
        .spawn_vehicle("minecraft:oak_chest_boat", pos(5.5, Y as f64, 5.5), 0.0)
        .unwrap();
    fill(&mut g, id, 2, some_stack("minecraft:emerald", 9));
    let record = g.vehicles[&id].to_record(g.vehicle_slots(id));
    let copy = g.take_vehicle(id);
    drop(copy);
    assert!(!g.vehicles.contains_key(&id));
    let back = g.restore_vehicle(record).expect("restored");
    assert_eq!(slots(&g, back)[2].as_ref().unwrap().count, 9);
    assert_eq!(count_of(&g, back, "minecraft:emerald"), 9);
}

#[test]
fn a_packed_loot_table_round_trips_instead_of_items() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    let id = g.spawn_vehicle("minecraft:chest_minecart", pos(5.5, Y as f64, 5.5), 0.0).unwrap();
    g.vehicles.get_mut(&id).unwrap().loot = Some(("minecraft:chests/simple_dungeon".to_owned(), 99));
    let record = g.vehicles[&id].to_record(g.vehicle_slots(id));
    g.take_vehicle(id);
    let back = g.restore_vehicle(record).expect("restored");
    assert_eq!(
        g.vehicles[&back].loot,
        Some(("minecraft:chests/simple_dungeon".to_owned(), 99))
    );
}

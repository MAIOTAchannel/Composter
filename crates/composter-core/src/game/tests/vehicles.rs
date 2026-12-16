//! Boats, minecarts, rails and the passenger framework.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use composter_data::blocks;

use super::*;
use crate::game::rails::{Rail, RailKind, Shape};
use crate::session::{RiderInput, Rotation};

const Y: i32 = -60;

fn state(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn pos(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

/// A pool of water sources one block deep, `x` in `-3..=3`, `z` in `2..=8`.
fn pool(g: &mut Game) {
    for x in -3..=3 {
        for z in 2..=8 {
            assert!(g.set_block(BlockPos::new(x, Y - 1, z), state("minecraft:water")));
        }
    }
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

fn passengers_told(updates: &[ViewUpdate]) -> Vec<(i32, Vec<i32>)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::SetPassengers {
                vehicle,
                passengers,
            } => Some((*vehicle, passengers.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_boat_item_is_set_on_the_water_in_front_of_the_player() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "sailor", 2);
    pool(&mut g);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:oak_boat", 1));
    {
        let p = player_mut(&mut g, &c);
        p.position = pos(0.5, -60.0, 0.5);
        p.rotation = Rotation {
            yaw: 0.0,
            pitch: 30.0,
        };
    }
    c.drain();
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    assert_eq!(g.vehicles.len(), 1, "a boat stands on the pool");
    let boat = g.vehicles.values().next().unwrap();
    assert_eq!(boat.name, "minecraft:oak_boat");
    assert!(boat.position.z > 1.5 && boat.position.z < 6.0, "{:?}", boat.position);
    assert!(boat.position.y < -59.9, "{:?}", boat.position);
    assert_eq!(player(&g, &c).inventory[0], None, "the item was used");
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::EntitySpawn(s) if matches!(s.kind, EntityKind::Vehicle(_))))
    );
}

#[test]
fn a_boat_floats_and_ice_makes_it_slide() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "sailor", 2);
    pool(&mut g);
    let id = g
        .spawn_vehicle("minecraft:birch_boat", pos(0.5, -60.0, 5.5), 0.0)
        .unwrap();
    for _ in 0..60 {
        step(&mut g);
    }
    let y = g.vehicles[&id].position.y;
    assert!((-61.2..-59.9).contains(&y), "afloat at the surface, not on the bed: {y}");

    // A boat on ice keeps moving, on stone it stops.
    for x in 10..=40 {
        for z in 10..=12 {
            assert!(g.set_block(BlockPos::new(x, Y - 1, z), state("minecraft:ice")));
        }
    }
    let on_ice = g
        .spawn_vehicle("minecraft:oak_boat", pos(10.5, -60.0, 11.5), 0.0)
        .unwrap();
    let on_stone = g
        .spawn_vehicle("minecraft:oak_boat", pos(10.5, -60.0, 30.5), 0.0)
        .unwrap();
    for id in [on_ice, on_stone] {
        match &mut g.vehicles.get_mut(&id).unwrap().body {
            super::super::vehicles::Body::Boat(b) => b.vel = [0.4, 0.0, 0.0],
            _ => unreachable!(),
        }
    }
    for _ in 0..20 {
        step(&mut g);
    }
    let ice = g.vehicles[&on_ice].position.x - 10.5;
    let stone = g.vehicles[&on_stone].position.x - 10.5;
    assert!(ice > stone * 2.0, "ice {ice} vs stone {stone}");
}

#[test]
fn a_player_boards_a_boat_is_told_and_sneaking_gets_off() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "rider", 2);
    let id = g
        .spawn_vehicle("minecraft:oak_boat", pos(1.5, -60.0, 0.5), 0.0)
        .unwrap();
    step(&mut g);
    c.drain();
    c.send(ClientAction::InteractMob {
        target: id,
        hand: Hand::Main,
    });
    step(&mut g);
    let me = player(&g, &c).entity_id;
    assert_eq!(g.rides.vehicle(me), Some(id));
    assert_eq!(passengers_told(&c.drain()), vec![(id, vec![me])]);
    let seat = player(&g, &c).position;
    assert!((seat.x - 1.5).abs() < 0.01 && seat.y > -60.0, "{seat:?}");

    c.send(ClientAction::SetSneaking(true));
    step(&mut g);
    assert_eq!(g.rides.vehicle(me), None);
    assert_eq!(passengers_told(&c.drain()), vec![(id, vec![])]);
    let out = player(&g, &c).position;
    let hull = g.vehicles[&id].bbox();
    assert!(
        out.x < hull.min[0] - 0.1 || out.x > hull.max[0] + 0.1 || out.z < hull.min[2] - 0.1 || out.z > hull.max[2] + 0.1,
        "dismounted beside the boat: {out:?}"
    );
}

#[test]
fn a_boat_holds_two_passengers_and_picks_up_a_bumped_mob() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "rider", 2);
    let id = g
        .spawn_vehicle("minecraft:oak_boat", pos(3.5, -60.0, 3.5), 0.0)
        .unwrap();
    let me = player(&g, &c).entity_id;
    assert!(g.mount_entity(me, id));
    let cow = g.spawn_mob(kind("minecraft:pig"), pos(3.5, -60.0, 3.5)).unwrap();
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(g.rides.riders(id), &[me, cow], "the pig climbed aboard");
    let sheep = g.spawn_mob(kind("minecraft:sheep"), pos(3.5, -60.0, 3.5)).unwrap();
    for _ in 0..3 {
        step(&mut g);
    }
    assert!(g.rides.vehicle(sheep).is_none(), "only two seats");
    assert!(!g.mount_entity(sheep, id));
}

#[test]
fn java_vehicle_moves_are_validated_against_distance_and_blocks() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "driver", 2);
    let id = g
        .spawn_vehicle("minecraft:oak_boat", pos(0.5, -60.0, 0.5), 0.0)
        .unwrap();
    let me = player(&g, &c).entity_id;
    assert!(g.mount_entity(me, id));
    step(&mut g);
    c.drain();
    let moved = |x: f64, y: f64| ClientAction::VehicleMove {
        position: pos(x, y, 0.5),
        rotation: Rotation::default(),
        on_ground: false,
    };
    c.send(moved(1.5, -60.0));
    step(&mut g);
    assert!((g.vehicles[&id].position.x - 1.5).abs() < 0.2, "{:?}", g.vehicles[&id].position);
    assert!(!c.drain().iter().any(|u| matches!(u, ViewUpdate::VehicleCorrection { .. })));

    c.send(moved(60.0, -60.0));
    step(&mut g);
    assert!(g.vehicles[&id].position.x < 5.0, "a far jump is refused");
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::VehicleCorrection { .. })));

    c.send(moved(2.5, -62.0));
    step(&mut g);
    assert!(g.vehicles[&id].position.y > -61.0, "no driving into the ground");
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::VehicleCorrection { .. })));
}

#[test]
fn a_hit_boat_breaks_after_enough_damage_and_drops_its_item() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "breaker", 2);
    let id = g
        .spawn_vehicle("minecraft:jungle_chest_boat", pos(2.5, -60.0, 0.5), 0.0)
        .unwrap();
    let me = player(&g, &c).entity_id;
    let cow = g.spawn_mob(kind("minecraft:cow"), pos(2.5, -60.0, 0.5)).unwrap();
    assert!(g.mount_entity(cow, id));
    for _ in 0..4 {
        g.hit_vehicle(0, id, 1.0);
    }
    assert!(g.vehicles.contains_key(&id), "40 damage is not enough yet");
    g.hit_vehicle(0, id, 1.0);
    assert!(!g.vehicles.contains_key(&id));
    assert_eq!(g.rides.vehicle(cow), None, "the passenger is released");
    let item = composter_data::items::id("minecraft:jungle_chest_boat").unwrap();
    assert!(g.items.values().any(|i| i.stack.item == item));
    let _ = me;
}

#[test]
fn a_cart_set_on_a_rail_rolls_on_powered_rail_and_the_detector_reports_it() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "engineer", 2);
    for z in 4..=20 {
        rail(&mut g, 6, z, RailKind::Normal, Shape::NorthSouth, false);
    }
    // Powered rails with a redstone block at the side power the first stretch.
    for z in 5..=9 {
        rail(&mut g, 6, z, RailKind::Powered, Shape::NorthSouth, true);
    }
    rail(&mut g, 6, 14, RailKind::Detector, Shape::NorthSouth, false);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:minecart", 1));
    player_mut(&mut g, &c).position = pos(5.5, -60.0, 3.5);
    c.drain();
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: BlockPos::new(6, Y, 5),
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    step(&mut g);
    assert_eq!(g.vehicles.len(), 1);
    let id = *g.vehicles.keys().next().unwrap();
    assert_eq!(player(&g, &c).inventory[0], None);
    match &mut g.vehicles.get_mut(&id).unwrap().body {
        super::super::vehicles::Body::Cart(cart) => cart.vel = [0.0, 0.0, 0.3],
        _ => unreachable!(),
    }
    let mut pressed = false;
    for _ in 0..60 {
        step(&mut g);
        let det = Rail::parse(g.block_at(BlockPos::new(6, Y, 14)).unwrap()).unwrap();
        pressed |= det.powered;
    }
    assert!(pressed, "the detector rail was powered while the cart passed");
    assert!(g.vehicles[&id].position.z > 12.0, "the cart rolled along the track");
    let det = Rail::parse(g.block_at(BlockPos::new(6, Y, 14)).unwrap()).unwrap();
    assert!(!det.powered, "and released after the cart left");
}

#[test]
fn rails_connect_into_curves_when_placed_next_to_each_other() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "engineer", 2);
    rail(&mut g, 6, 4, RailKind::Normal, Shape::NorthSouth, false);
    rail(&mut g, 7, 5, RailKind::Normal, Shape::EastWest, false);
    // Notified like a placed rail.
    g.notify_circuits(BlockPos::new(6, Y, 4));
    g.notify_circuits(BlockPos::new(7, Y, 5));
    step(&mut g);
    let shape = Rail::parse(g.block_at(BlockPos::new(6, Y, 4)).unwrap()).unwrap().shape;
    assert_eq!(shape, Shape::NorthSouth, "no curve: the neighbour is diagonal");
    rail(&mut g, 6, 5, RailKind::Normal, Shape::NorthSouth, false);
    g.notify_circuits(BlockPos::new(6, Y, 5));
    step(&mut g);
    let curve = Rail::parse(g.block_at(BlockPos::new(6, Y, 5)).unwrap()).unwrap().shape;
    assert_eq!(curve, Shape::NorthEast, "a curve joins the north rail and the east rail");
}

#[test]
fn a_tnt_cart_on_a_powered_activator_rail_explodes() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "demolition", 2);
    for z in 4..=10 {
        rail(&mut g, 6, z, RailKind::Normal, Shape::NorthSouth, false);
    }
    for z in 6..=8 {
        rail(&mut g, 6, z, RailKind::Activator, Shape::NorthSouth, true);
    }
    let id = g
        .spawn_vehicle("minecraft:tnt_minecart", pos(6.5, -59.9, 7.5), 0.0)
        .unwrap();
    for _ in 0..90 {
        step(&mut g);
    }
    assert!(!g.vehicles.contains_key(&id), "the cart blew up after its fuse");
}

#[test]
fn riders_in_nested_vehicles_survive_a_chunk_unload() {
    let storage = MemStorage::default();
    let mut g = game_with(
        CoreConfig {
            autosave_ticks: 0,
            ..config(2, 2)
        },
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(NullStateStorage),
    );
    let c = loaded(&mut g, "alice", 2);
    let boat = g
        .spawn_vehicle("minecraft:oak_boat", pos(8.5, -60.0, 8.5), 90.0)
        .unwrap();
    let pig = g.spawn_mob(kind("minecraft:pig"), pos(8.5, -60.0, 8.5)).unwrap();
    assert!(g.mount_entity(pig, boat));
    let (boat_uuid, pig_uuid) = (g.vehicles[&boat].uuid, g.mobs[&pig].uuid);
    step(&mut g);
    c.send(ClientAction::Disconnected);
    for _ in 0..40 {
        step(&mut g);
        if g.chunks.len() == 0 {
            break;
        }
    }
    assert!(g.vehicles.is_empty() && g.mobs.is_empty(), "stashed with the chunk");
    {
        let inner = storage.inner.lock().unwrap();
        let stored = &inner.chunks[&(0, 0)].entities;
        assert_eq!(stored.len(), 1, "the pig is stored inside the boat");
        assert_eq!(stored[0].common.passengers.len(), 1);
    }
    let _b = loaded(&mut g, "bob", 2);
    let boat = g.vehicles.iter().find(|(_, v)| v.uuid == boat_uuid).map(|(i, _)| *i).unwrap();
    let pig = g.mobs.iter().find(|(_, m)| m.uuid == pig_uuid).map(|(i, _)| *i).unwrap();
    assert_eq!(g.rides.vehicle(pig), Some(boat), "the pig sits in the boat again");
}

#[test]
fn rider_input_is_remembered_only_while_riding() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "pilot", 2);
    let me = player(&g, &c).entity_id;
    let keys = RiderInput {
        forward: true,
        ..Default::default()
    };
    c.send(ClientAction::RiderInput(keys));
    step(&mut g);
    assert!(!g.rides.inputs.contains_key(&me));
    let id = g
        .spawn_vehicle("minecraft:oak_boat", pos(0.5, -60.0, 0.5), 0.0)
        .unwrap();
    assert!(g.mount_entity(me, id));
    c.send(ClientAction::RiderInput(keys));
    step(&mut g);
    assert_eq!(g.rides.inputs.get(&me), Some(&keys));
}

#[test]
fn boat_strokes_are_driver_only_and_clear_on_dismount() {
    let mut g = game(3, 4);
    let a = loaded(&mut g, "pilot", 2);
    let b = loaded(&mut g, "rider", 2);
    for c in [&a, &b] {
        player_mut(&mut g, c).profile.edition = crate::session::Edition::Bedrock;
    }
    let pilot = player(&g, &a).entity_id;
    let other = player(&g, &b).entity_id;
    let id = g.spawn_vehicle("minecraft:oak_boat", pos(0.5, -60.0, 0.5), 0.0).unwrap();
    let stroke = |left, right| ClientAction::PaddleBoat { left, right };
    a.send(stroke(true, true));
    step(&mut g);
    assert!(g.rides.paddles.is_empty());
    assert!(g.mount_entity(pilot, id));
    assert!(g.mount_entity(other, id));
    b.send(stroke(true, true));
    step(&mut g);
    assert!(g.rides.paddles.is_empty());
    let before = g.vehicles[&id].position;
    a.send(stroke(true, true));
    step(&mut g);
    assert!(g.vehicles[&id].position.z > before.z);
    a.send(stroke(true, false));
    step(&mut g);
    assert!(g.vehicles[&id].rotation.yaw > 0.);
    let super::super::vehicles::Body::Boat(boat) = &g.vehicles[&id].body else { panic!() };
    assert!(boat.paddle_left && !boat.paddle_right);
    a.send(ClientAction::RiderInput(RiderInput { left: true, ..Default::default() }));
    step(&mut g);
    let super::super::vehicles::Body::Boat(boat) = &g.vehicles[&id].body else { panic!() };
    assert!(!boat.paddle_left && boat.paddle_right, "explicit keys take priority");
    assert!(g.dismount_entity(pilot));
    assert!(g.rides.paddles.is_empty());
    assert!(!g.rides.inputs.contains_key(&pilot));
    assert_eq!(g.rides.controller(id), Some(other));
    b.send(stroke(false, true));
    step(&mut g);
    assert_eq!(g.rides.paddles.get(&other), Some(&(false, true)));
    b.send(stroke(false, false));
    step(&mut g);
    assert!(g.rides.paddles.is_empty());
}

#[test]
fn a_java_observer_sees_bedrock_strokes_on_change_and_clear() {
    let mut g = game(3, 4);
    let driver = loaded(&mut g, "pilot", 2);
    player_mut(&mut g, &driver).profile.edition = crate::session::Edition::Bedrock;
    let mut observer = loaded(&mut g, "observer", 2);
    let id = g.spawn_vehicle("minecraft:oak_boat", pos(0.5, -60.0, 0.5), 0.0).unwrap();
    let me = player(&g, &driver).entity_id;
    assert!(g.mount_entity(me, id));
    step(&mut g);
    let mut strokes = || observer.drain().into_iter().filter_map(|u| match u {
        ViewUpdate::BoatPaddles { entity_id, left, right } if entity_id == id => Some((left, right)),
        _ => None,
    }).collect::<Vec<_>>();
    assert!(strokes().is_empty());
    driver.send(ClientAction::PaddleBoat { left: true, right: false });
    step(&mut g);
    assert_eq!(strokes(), [(true, false)]);
    assert_eq!(g.vehicles[&id].spawn().paddles, (true, false));
    step(&mut g);
    assert!(strokes().is_empty());
    assert!(g.dismount_entity(me));
    step(&mut g);
    assert_eq!(strokes(), [(false, false)]);
}

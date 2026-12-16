//! The hooks the Bukkit bridge uses for vehicles and the wither: the entity behind `ContainerOpen` and
//! `InventoryMoveItem`, the `vehicle_get`/`vehicle_set` string operations, plugin removal, teleport and
//! velocity of vehicles, the `BUILD_WITHER` spawn reason, the wither's invulnerability and head targets
//! and the charged wither skull.

use std::sync::{Arc, Mutex};

use composter_data::blocks;

use super::*;
use crate::extension::CoreApi;
use crate::game::rails::{Rail, RailKind, Shape};

const Y: i32 = -60;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

fn pos(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

fn steps(g: &mut Game, n: usize) {
    for _ in 0..n {
        step(g);
    }
}

fn one(v: &str) -> Option<Vec<String>> {
    Some(vec![v.to_owned()])
}

fn put(g: &mut Game, p: BlockPos, name: &str, props: &[(&str, &str)]) {
    let state = blocks::state_from_properties(name, props).unwrap_or_else(|| panic!("unknown block {name}"));
    assert!(g.set_block(p, state));
}

#[test]
fn opening_a_container_vehicle_names_the_entity() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let (mut g, _log) = scripted(move |_, event| {
        if let Event::ContainerOpen { entity, pos, .. } = event {
            sink.lock().unwrap().push((*entity, *pos));
        }
    });
    let mut c = loaded(&mut g, "a", 2);
    let chest = g.spawn_vehicle("minecraft:chest_minecart", pos(1.5, Y as f64, 0.5), 0.0).unwrap();
    let boat = g.spawn_vehicle("minecraft:oak_chest_boat", pos(4.5, Y as f64, 0.5), 0.0).unwrap();
    step(&mut g);
    c.drain();
    c.send(ClientAction::InteractMob { target: chest, hand: Hand::Main });
    step(&mut g);
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    let i = index_of(&g, &c);
    assert!(g.open_vehicle_container(i, boat));
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.first(), Some(&(Some(chest), BlockPos::new(1, Y, 0))), "{seen:?}");
    assert!(seen.iter().any(|(e, _)| *e == Some(boat)), "{seen:?}");
}

#[test]
fn a_hopper_moving_into_or_out_of_a_cart_names_the_cart() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let (mut g, _log) = scripted(move |_, event| {
        if let Event::InventoryMoveItem { source_entity, destination_entity, .. } = event {
            sink.lock().unwrap().push((*source_entity, *destination_entity));
        }
    });
    let _c = loaded(&mut g, "a", 2);
    for z in 4..=10 {
        let state = Rail { kind: RailKind::Normal, shape: Shape::NorthSouth, powered: false, waterlogged: false }
            .state()
            .unwrap();
        assert!(g.set_block(BlockPos::new(6, Y, z), state));
    }
    let cart = g.spawn_vehicle("minecraft:chest_minecart", pos(6.5, -59.9, 7.5), 0.0).unwrap();
    g.set_vehicle_slot(cart, 0, some_stack("minecraft:stone", 3));
    assert!(g.set_block(BlockPos::new(6, Y - 1, 7), blocks::default_state("minecraft:hopper").unwrap()));
    steps(&mut g, 12);
    let seen = seen.lock().unwrap().clone();
    assert!(seen.contains(&(Some(cart), None)), "the hopper below took from the cart: {seen:?}");
}

#[test]
fn vehicle_values_are_read_and_written_by_kind() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    let at = pos(2.5, Y as f64, 2.5);
    let rideable = g.spawn_vehicle("minecraft:minecart", at, 0.0).unwrap();
    let r = rideable.to_string();
    assert_eq!(g.ext_op("vehicle_get", &args(&[&r, "max_speed"])), one("0.4"));
    assert!(g.ext_op("vehicle_set", &args(&[&r, "max_speed", "0.8"])).is_some());
    assert_eq!(g.ext_op("vehicle_get", &args(&[&r, "max_speed"])), one("0.8"));
    assert_eq!(g.ext_op("vehicle_set", &args(&[&r, "max_speed", "-1"])), None);
    assert!(g.ext_op("vehicle_set", &args(&[&r, "slow_when_empty", "0"])).is_some());
    assert_eq!(g.ext_op("vehicle_get", &args(&[&r, "slow_when_empty"])), one("0"));
    assert!(g.ext_op("vehicle_set", &args(&[&r, "flying_mod", "1", "0.9", "1"])).is_some());
    assert_eq!(
        g.ext_op("vehicle_get", &args(&[&r, "flying_mod"])),
        Some(vec!["1".into(), "0.9".into(), "1".into()])
    );
    assert!(g.ext_op("vehicle_set", &args(&[&r, "damage", "12.5"])).is_some());
    assert_eq!(g.ext_op("vehicle_get", &args(&[&r, "damage"])), one("12.5"));
    // A value the kind does not have is refused.
    assert_eq!(g.ext_op("vehicle_get", &args(&[&r, "fuel"])), None);
    assert_eq!(g.ext_op("vehicle_get", &args(&[&r, "container"])), None);

    let furnace = g.spawn_vehicle("minecraft:furnace_minecart", at, 0.0).unwrap().to_string();
    assert!(g.ext_op("vehicle_set", &args(&[&furnace, "fuel", "500"])).is_some());
    assert_eq!(g.ext_op("vehicle_get", &args(&[&furnace, "fuel"])), one("500"));

    let hopper = g.spawn_vehicle("minecraft:hopper_minecart", at, 0.0).unwrap();
    let h = hopper.to_string();
    assert_eq!(g.ext_op("vehicle_get", &args(&[&h, "enabled"])), one("1"));
    assert!(g.ext_op("vehicle_set", &args(&[&h, "enabled", "0"])).is_some());
    assert!(!g.vehicles[&hopper].enabled);
    let cid = g.ext_op("vehicle_get", &args(&[&h, "container"])).unwrap();
    assert_eq!(cid.len(), 1);

    let command = g.spawn_vehicle("minecraft:command_block_minecart", at, 0.0).unwrap().to_string();
    assert!(g.ext_op("vehicle_set", &args(&[&command, "command", "say hi"])).is_some());
    assert_eq!(g.ext_op("vehicle_get", &args(&[&command, "command"])), one("say hi"));

    let spawner = g.spawn_vehicle("minecraft:spawner_minecart", at, 0.0).unwrap().to_string();
    assert!(g.ext_op("vehicle_set", &args(&[&spawner, "spawner", "count", "9"])).is_some());
    assert!(g.ext_op("vehicle_set", &args(&[&spawner, "spawner", "entity", "minecraft:zombie"])).is_some());
    let s = g.ext_op("vehicle_get", &args(&[&spawner, "spawner"])).unwrap();
    assert_eq!(s[3], "9");
    assert_eq!(s[7], "minecraft:zombie");
    assert_eq!(g.ext_op("vehicle_set", &args(&[&spawner, "spawner", "entity", "minecraft:nope"])), None);

    let boat = g.spawn_vehicle("minecraft:oak_boat", pos(2.5, Y as f64 + 4.0, 5.5), 0.0).unwrap().to_string();
    assert!(g.ext_op("vehicle_get", &args(&[&boat, "status"])).is_some());
    assert_eq!(g.ext_op("vehicle_get", &args(&[&boat, "max_speed"])), None);
    assert_eq!(g.ext_op("vehicle_get", &args(&["99999", "damage"])), None);
}

#[test]
fn a_tnt_cart_is_lit_and_blown_up_by_the_api() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    let tnt = g.spawn_vehicle("minecraft:tnt_minecart", pos(3.5, Y as f64, 3.5), 0.0).unwrap();
    let t = tnt.to_string();
    assert_eq!(g.ext_op("vehicle_get", &args(&[&t, "fuse"])), one("-1"));
    assert!(g.ext_op("vehicle_ignite", &args(&[&t])).is_some());
    assert_eq!(g.ext_op("vehicle_get", &args(&[&t, "fuse"])), one("80"));
    assert!(g.ext_op("vehicle_set", &args(&[&t, "fuse", "3"])).is_some());
    assert!(g.ext_op("vehicle_set", &args(&[&t, "tnt_factor", "2"])).is_some());
    assert_eq!(g.ext_op("vehicle_get", &args(&[&t, "tnt_factor"])), one("2"));
    assert!(g.ext_op("vehicle_explode", &args(&[&t, "0"])).is_some());
    assert!(!g.vehicles.contains_key(&tnt), "the cart is gone");
    let plain = g.spawn_vehicle("minecraft:minecart", pos(3.5, Y as f64, 3.5), 0.0).unwrap().to_string();
    assert_eq!(g.ext_op("vehicle_ignite", &args(&[&plain])), None);
}

#[test]
fn plugins_can_move_push_and_remove_a_vehicle() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    let cart = g.spawn_vehicle("minecraft:minecart", pos(3.5, Y as f64, 3.5), 0.0).unwrap();
    assert!(CoreApi::set_entity_velocity(&mut g, cart, Velocity { x: 0.3, y: 0.0, z: -0.1 }));
    assert_eq!(g.vehicles[&cart].velocity.x, 0.3);
    assert!(CoreApi::teleport_entity(&mut g, cart, pos(8.5, Y as f64, 8.5)));
    assert_eq!(g.vehicles[&cart].position.x, 8.5);
    let boat = g.spawn_vehicle("minecraft:oak_chest_boat", pos(4.5, Y as f64, 3.5), 0.0).unwrap();
    g.set_vehicle_slot(boat, 0, some_stack("minecraft:stone", 5));
    assert!(CoreApi::remove_entity(&mut g, cart));
    assert!(!g.vehicles.contains_key(&cart));
    assert!(CoreApi::remove_entity(&mut g, boat));
    assert!(!g.vehicles.contains_key(&boat));
    assert!(g.items.values().any(|i| i.stack.item == item_id("minecraft:stone")), "the contents dropped");
    assert!(!CoreApi::remove_entity(&mut g, boat));
    // Plugins may spawn vehicles by name.
    let spawned = CoreApi::spawn_mob(&mut g, "minecraft:birch_boat", pos(2.5, Y as f64, 2.5)).unwrap();
    assert!(g.vehicles.contains_key(&spawned));
}

#[test]
fn a_built_wither_reports_its_spawn_reason_and_a_cancel_keeps_the_pattern() {
    let reasons = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&reasons);
    let veto = Arc::new(Mutex::new(false));
    let veto_in = Arc::clone(&veto);
    let (mut g, _log) = scripted(move |_, event| {
        if let Event::MobSpawn { reason, cancelled, .. } = event {
            sink.lock().unwrap().push(*reason);
            *cancelled = *veto_in.lock().unwrap();
        }
    });
    let _c = loaded(&mut g, "builder", 2);
    let at_y = |x: i32, y: i32| BlockPos::new(x, y, 20);
    put(&mut g, at_y(20, -60), "minecraft:soul_sand", &[]);
    for d in -1..=1 {
        put(&mut g, at_y(20 + d, -59), "minecraft:soul_sand", &[]);
        put(&mut g, at_y(20 + d, -58), "minecraft:wither_skeleton_skull", &[]);
    }
    *veto.lock().unwrap() = true;
    assert!(!g.try_build_wither(at_y(20, -58)));
    assert!(g.mobs.is_empty());
    assert!(!g.block_at(at_y(20, -59)).unwrap().is_air(), "the T stays when the spawn is cancelled");
    *veto.lock().unwrap() = false;
    assert!(g.try_build_wither(at_y(20, -58)));
    assert_eq!(*reasons.lock().unwrap(), vec![Some("BUILD_WITHER"), Some("BUILD_WITHER")]);
    // An ordinary spawn right afterwards has no reason.
    let zombie = composter_data::entities::id("minecraft:zombie").unwrap();
    g.spawn_mob(zombie, pos(4.5, Y as f64, 4.5)).unwrap();
    assert_eq!(reasons.lock().unwrap().last(), Some(&None));
}

#[test]
fn the_wither_invulnerability_and_head_targets_are_read_and_written() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "builder", 2);
    let wither = composter_data::entities::id("minecraft:wither").unwrap();
    let id = g.spawn_mob(wither, pos(10.5, Y as f64, 10.5)).unwrap();
    let w = id.to_string();
    assert_eq!(g.ext_op("wither_get", &args(&[&w, "invul"])), one("0"));
    assert!(g.ext_op("wither_set", &args(&[&w, "invul", "100"])).is_some());
    assert_eq!(g.mobs[&id].wither.as_ref().unwrap().invul, 100);
    assert_eq!(g.ext_op("wither_get", &args(&[&w, "invul"])), one("100"));
    let player = g.players[index_of(&g, &c)].entity_id.to_string();
    assert!(g.ext_op("wither_set", &args(&[&w, "target", "1", &player])).is_some());
    assert_eq!(g.ext_op("wither_get", &args(&[&w, "target", "1"])), Some(vec![player.clone()]));
    assert_eq!(g.ext_op("wither_get", &args(&[&w, "target", "2"])), one("0"));
    assert!(g.ext_op("wither_set", &args(&[&w, "target", "1", "0"])).is_some());
    assert_eq!(g.ext_op("wither_get", &args(&[&w, "target", "1"])), one("0"));
    assert_eq!(g.ext_op("wither_set", &args(&[&w, "target", "3", &player])), None);
    assert_eq!(g.ext_op("wither_set", &args(&[&w, "target", "1", "99999"])), None);
    let zombie = composter_data::entities::id("minecraft:zombie").unwrap();
    let z = g.spawn_mob(zombie, pos(2.5, Y as f64, 2.5)).unwrap().to_string();
    assert_eq!(g.ext_op("wither_get", &args(&[&z, "invul"])), None);
}

#[test]
fn a_wither_skull_is_charged_through_the_api() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    let wither = composter_data::entities::id("minecraft:wither").unwrap();
    let id = g.spawn_mob(wither, pos(10.5, Y as f64, 10.5)).unwrap();
    let skull = g.launch_fireball(
        crate::session::ProjectileKind::WitherSkull,
        id,
        pos(10.5, Y as f64 + 2.0, 10.5),
        [0.0, 0.0, 1.0],
        0,
    );
    let s = skull.to_string();
    assert_eq!(g.ext_op("skull_get", &args(&[&s])), one("0"));
    assert!(g.ext_op("skull_set", &args(&[&s, "1"])).is_some());
    assert_eq!(g.projectiles[&skull].kind, crate::session::ProjectileKind::DangerousWitherSkull);
    assert_eq!(g.ext_op("skull_get", &args(&[&s])), one("1"));
    assert_eq!(g.ext_op("skull_get", &args(&["99999"])), None);
}

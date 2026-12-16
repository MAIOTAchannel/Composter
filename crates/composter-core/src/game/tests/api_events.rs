//! Mobs, vehicles, plants, ender chests and game rules through the extension contract.

use super::*;

fn pos3(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

fn kind_of(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

#[test]
fn mob_spawn_damage_and_death_reach_the_extension_and_can_be_vetoed() {
    let (mut g, log) = scripted(|_, event| match event {
        Event::MobSpawn {
            position,
            cancelled,
            ..
        } if position.x > 5.0 => *cancelled = true,
        Event::MobDamage { amount, .. } => *amount = 3.0,
        _ => {}
    });
    let _alice = loaded(&mut g, "alice", 2);
    let kept = g
        .spawn_mob(kind_of("minecraft:cow"), pos3(4.5, -60.0, 4.5))
        .unwrap();
    assert!(
        g.spawn_mob(kind_of("minecraft:cow"), pos3(6.5, -60.0, 4.5))
            .is_none()
    );
    assert_eq!(g.mobs.len(), 1, "the vetoed mob is gone");
    let max = g.mobs[&kept].health;
    assert!(g.hurt_mob(kept, pos3(4.5, -60.0, 4.5), 1000.0));
    assert!(
        g.mobs[&kept].health > 0.0 && g.mobs[&kept].health <= max,
        "the extension lowered the damage to 3"
    );
    assert!(g.kill_mob(kept, false));
    let seen = entries(&log);
    for label in ["mob_spawn", "mob_damage", "mob_death"] {
        assert!(seen.iter().any(|l| l == label), "{label} in {seen:?}");
    }
    assert_eq!(seen.iter().filter(|l| *l == "mob_spawn").count(), 2);
}

#[test]
fn a_vetoed_mob_damage_leaves_the_health_alone() {
    let (mut g, _log) = scripted(|_, event| {
        if let Event::MobDamage { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let _alice = loaded(&mut g, "alice", 2);
    let id = g
        .spawn_mob(kind_of("minecraft:cow"), pos3(4.5, -60.0, 4.5))
        .unwrap();
    let before = g.mobs[&id].health;
    assert!(!g.hurt_mob(id, pos3(4.5, -60.0, 4.5), 4.0));
    assert_eq!(g.mobs[&id].health, before);
}

#[test]
fn vehicle_events_fire_and_veto_mounting() {
    let mut vetoed = false;
    let (mut g, log) = scripted(move |_, event| {
        if let Event::VehicleEnter { cancelled, .. } = event
            && !std::mem::replace(&mut vetoed, true)
        {
            *cancelled = true;
        }
    });
    let _alice = loaded(&mut g, "alice", 2);
    let horse = g
        .spawn_mob(kind_of("minecraft:horse"), pos3(4.5, -60.0, 4.5))
        .unwrap();
    let pig = g
        .spawn_mob(kind_of("minecraft:pig"), pos3(5.5, -60.0, 4.5))
        .unwrap();
    assert!(!g.mount_entity(pig, horse), "the enter event was vetoed");
    assert!(g.rides.vehicle(pig).is_none());
    assert!(entries(&log).iter().any(|l| l == "vehicle_enter"));

    // The veto was for the first attempt only.
    assert!(CoreApi::mount_entity(&mut g, pig, horse));
    assert_eq!(CoreApi::vehicle_of(&g, pig), Some(horse));
    assert_eq!(CoreApi::riders_of(&g, horse), vec![pig]);
    assert!(g.dismount_entity(pig));
    assert!(entries(&log).iter().any(|l| l == "vehicle_exit"));
    assert_eq!(CoreApi::vehicle_of(&g, pig), None);
}

#[test]
fn game_rules_are_readable_and_settable_through_the_api() {
    let (mut g, _log) = scripted(|_, _| {});
    let rules = CoreApi::game_rules(&g);
    assert!(
        rules
            .iter()
            .any(|(name, _, is_bool, _)| name.contains("advance_time") && *is_bool)
    );
    assert!(CoreApi::set_game_rule(
        &mut g,
        "minecraft:advance_time",
        "false"
    ));
    let now = CoreApi::game_rules(&g);
    assert!(
        now.iter()
            .any(|(name, value, _, _)| name.contains("advance_time") && value == "false")
    );
    assert!(!CoreApi::set_game_rule(&mut g, "no_such_rule", "1"));
    assert!(!CoreApi::set_game_rule(
        &mut g,
        "minecraft:advance_time",
        "maybe"
    ));
    assert!(CoreApi::set_game_rule(
        &mut g,
        "minecraft:advance_time",
        "true"
    ));
}

#[test]
fn ender_chest_slots_are_readable_and_writable_through_the_api() {
    let (mut g, _log) = scripted(|_, _| {});
    let a = loaded(&mut g, "alice", 2);
    let uuid = a.uuid;
    let items = CoreApi::ender_items(&g, uuid).expect("online player");
    assert_eq!(items.len(), 27);
    assert!(items.iter().all(Option::is_none));
    let diamond = ItemStack::new(composter_data::items::id("minecraft:diamond").unwrap(), 5);
    assert!(CoreApi::set_ender_slot(
        &mut g,
        uuid,
        3,
        Some(diamond.clone())
    ));
    assert_eq!(CoreApi::ender_items(&g, uuid).unwrap()[3], Some(diamond));
    assert!(!CoreApi::set_ender_slot(&mut g, uuid, 27, None));
    assert!(CoreApi::set_ender_slot(&mut g, uuid, 3, None));
    assert!(CoreApi::ender_items(&g, Uuid::nil()).is_none());
}

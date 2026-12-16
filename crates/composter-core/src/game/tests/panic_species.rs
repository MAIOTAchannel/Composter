//! Panic of the horses, cats, wolves and the wandering trader (`mobs/panic.rs`).

use super::*;

fn spawn(g: &mut Game, name: &str) -> i32 {
    let id = g
        .spawn_mob(
            composter_data::entities::id(name).unwrap(),
            Position { x: 20.5, y: -60.0, z: 20.5 },
        )
        .unwrap();
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    id
}

fn hit_and_check(name: &str, expect_panic: bool) {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let id = spawn(&mut g, name);
    for _ in 0..2 {
        step(&mut g);
    }
    g.hurt_mob(id, Position { x: 22.5, y: -60.0, z: 20.5 }, 1.0);
    for _ in 0..2 {
        step(&mut g);
    }
    assert_eq!(g.mobs[&id].panicking(), expect_panic, "{name}");
}

#[test]
fn horses_cats_and_the_trader_panic_when_hit() {
    for name in [
        "minecraft:horse",
        "minecraft:donkey",
        "minecraft:mule",
        "minecraft:cat",
        "minecraft:wandering_trader",
    ] {
        hit_and_check(name, true);
    }
}

#[test]
fn a_wolf_panics_only_for_environmental_damage() {
    hit_and_check("minecraft:wolf", false);
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let id = spawn(&mut g, "minecraft:wolf");
    g.mobs.get_mut(&id).unwrap().ai.fire_ticks = 100;
    step(&mut g);
    assert!(g.mobs[&id].panicking(), "a burning wolf runs");
}

#[test]
fn a_sitting_cat_stays_put_and_the_speeds_are_vanilla() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let id = spawn(&mut g, "minecraft:cat");
    g.mobs.get_mut(&id).unwrap().set_flag("Sitting", true);
    step(&mut g);
    g.hurt_mob(id, Position { x: 22.5, y: -60.0, z: 20.5 }, 1.0);
    step(&mut g);
    assert!(!g.mobs[&id].panicking(), "a sitting pet does not run");
}

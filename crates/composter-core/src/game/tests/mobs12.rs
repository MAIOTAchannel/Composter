//! Mob AI gaps, second batch: the walk target value, `FleeSunGoal` / `RestrictSunGoal` of the skeletons, the monster
//! stroll, the panic of the sniffer, nautilus, turtle, panda, parrot, fish and strider, and `HurtByTargetGoal` alerts.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use super::*;
use crate::session::GameMode;

fn block(name: &str) -> BlockState {
    composter_data::blocks::default_state(name).unwrap()
}

fn spawn(g: &mut Game, name: &str, x: f64, y: f64, z: f64) -> i32 {
    let id = g
        .spawn_mob(composter_data::entities::id(name).unwrap(), Position { x, y, z })
        .unwrap();
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    id
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

#[test]
fn walk_target_value_follows_the_class() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    g.world.time_of_day = 6_000;
    let zombie = spawn(&mut g, "minecraft:zombie", 20.5, -60.0, 20.5);
    let enderman = spawn(&mut g, "minecraft:enderman", 22.5, -60.0, 20.5);
    let axolotl = spawn(&mut g, "minecraft:axolotl", 24.5, -60.0, 20.5);
    let pillager = spawn(&mut g, "minecraft:pillager", 26.5, -60.0, 20.5);
    let cow = spawn(&mut g, "minecraft:cow", 28.5, -60.0, 20.5);
    let open = BlockPos::new(20, -60, 20);
    // Full daylight: the curved brightness of 15 is 1, so the cost is 0.5 and a monster wants -0.5.
    assert!((g.walk_target_value(zombie, open) + 0.5).abs() < 1e-4, "{}", g.walk_target_value(zombie, open));
    for id in [enderman, axolotl, pillager] {
        assert_eq!(g.walk_target_value(id, open), 0.0);
    }
    // An animal likes grass (10) and otherwise the light (+0.5).
    let grass = g.chunks.block_at(BlockPos::new(20, -61, 20)).and_then(composter_data::blocks::name) == Some("minecraft:grass_block");
    let want = if grass { 10.0 } else { 0.5 };
    assert!((g.walk_target_value(cow, open) - want).abs() < 1e-4);
    // At night the sky light is dimmed by the darkness: a monster likes the dark more.
    g.world.time_of_day = 18_000;
    assert!(g.walk_target_value(zombie, open) > 0.3);
}

#[test]
fn restrict_sun_applies_by_day_without_a_helmet() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let skeleton = spawn(&mut g, "minecraft:skeleton", 20.5, -60.0, 20.5);
    let zombie = spawn(&mut g, "minecraft:zombie", 22.5, -60.0, 20.5);
    g.world.time_of_day = 6_000;
    assert!(g.avoids_sun(skeleton));
    assert!(!g.avoids_sun(zombie), "only the skeletons have RestrictSunGoal");
    g.mobs.get_mut(&skeleton).unwrap().equip("head", "minecraft:iron_helmet");
    assert!(!g.avoids_sun(skeleton), "a helmet shades it");
    g.mobs.get_mut(&skeleton).unwrap().clear_equipment("head");
    g.world.time_of_day = 18_000;
    assert!(!g.avoids_sun(skeleton), "not bright outside");
}

#[test]
fn a_burning_skeleton_runs_for_the_shade() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    g.world.time_of_day = 6_000;
    // A glass roof: the light passes (bright, so the walk target value is negative) but the sky is not seen.
    for x in 5..=36 {
        for z in 5..=36 {
            if (x, z) != (20, 20) {
                g.set_block(BlockPos::new(x, -57, z), block("minecraft:glass"));
            }
        }
    }
    let id = spawn(&mut g, "minecraft:skeleton", 20.5, -60.0, 20.5);
    g.mobs.get_mut(&id).unwrap().equip("mainhand", "minecraft:bow");
    g.mobs.get_mut(&id).unwrap().ai.fire_ticks = 160;
    let mut fled = false;
    for _ in 0..120 {
        step(&mut g);
        fled |= g.mobs[&id].ai.flee_sun.is_some();
    }
    assert!(fled, "FleeSunGoal picked a hiding spot");
    let m = &g.mobs[&id];
    assert!((m.position.x - 20.5).hypot(m.position.z - 20.5) > 1.0, "it left the open column: {:?}", m.position);
}

#[test]
fn a_skeleton_with_a_target_or_in_the_dark_does_not_flee() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    g.world.time_of_day = 18_000;
    let id = spawn(&mut g, "minecraft:skeleton", 20.5, -60.0, 20.5);
    g.mobs.get_mut(&id).unwrap().ai.fire_ticks = 160;
    run(&mut g, 5);
    assert!(g.mobs[&id].ai.flee_sun.is_none(), "needs bright daylight");
}

#[test]
fn monsters_stroll_to_random_positions() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    g.world.time_of_day = 18_000;
    let id = spawn(&mut g, "minecraft:skeleton", 20.5, -60.0, 20.5);
    let start = g.mobs[&id].position;
    let mut strolled = false;
    for _ in 0..1500 {
        g.mobs.get_mut(&id).unwrap().no_action_time = 0;
        step(&mut g);
        strolled |= g.mobs[&id].ai.stroll.is_some();
    }
    assert!(strolled, "the stroll goal started");
    let end = g.mobs[&id].position;
    assert!((end.x - start.x).hypot(end.z - start.z) > 1.0, "it walked: {start:?} -> {end:?}");
}

fn hit(g: &mut Game, id: i32) {
    let at = g.mobs[&id].position;
    g.hurt_mob(id, Position { x: at.x + 2.0, ..at }, 1.0);
}

fn panics_when_hit(g: &mut Game, id: i32) -> bool {
    run(g, 2);
    hit(g, id);
    run(g, 2);
    g.mobs[&id].panicking()
}

#[test]
fn ground_species_panic_when_hit() {
    for name in ["minecraft:sniffer", "minecraft:turtle", "minecraft:camel", "minecraft:strider"] {
        let mut g = game(4, 4);
        let _c = loaded(&mut g, "observer", 2);
        let id = spawn(&mut g, name, 20.5, -60.0, 20.5);
        assert!(panics_when_hit(&mut g, id), "{name}");
    }
}

#[test]
fn a_panda_panics_only_for_environmental_damage() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let id = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    assert!(!panics_when_hit(&mut g, id), "an attack does not");
    g.mobs.get_mut(&id).unwrap().ai.fire_ticks = 100;
    run(&mut g, 2);
    assert!(g.mobs[&id].panicking(), "fire does");
}

#[test]
fn fish_panic_in_the_water() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    for x in 10..=30 {
        for y in -62..=-56 {
            for z in 10..=30 {
                g.set_block(BlockPos::new(x, y, z), block("minecraft:water"));
            }
        }
    }
    for name in ["minecraft:cod", "minecraft:salmon", "minecraft:tropical_fish", "minecraft:pufferfish"] {
        let id = spawn(&mut g, name, 20.5, -59.0, 20.5);
        assert!(panics_when_hit(&mut g, id), "{name}");
        let before = g.mobs[&id].position;
        run(&mut g, 20);
        let after = g.mobs[&id].position;
        assert!(
            (after.x - before.x).hypot(after.z - before.z) + (after.y - before.y).abs() > 0.1,
            "{name} swims off"
        );
    }
}

#[test]
fn the_panic_speeds_are_vanilla() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    for (name, speed) in [
        ("minecraft:sniffer", 2.0),
        ("minecraft:nautilus", 1.6),
        ("minecraft:turtle", 1.2),
        ("minecraft:panda", 2.0),
        ("minecraft:parrot", 1.25),
        ("minecraft:cod", 1.25),
        ("minecraft:strider", 1.65),
        ("minecraft:camel", 4.0),
    ] {
        let id = spawn(&mut g, name, 20.5, -60.0, 20.5);
        assert_eq!(g.mobs[&id].panic_speed(), Some(speed), "{name}");
    }
}

#[test]
fn a_zombie_alerts_zombies_but_not_zombified_piglins() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "target", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let p = g.players[i].position;
    let zombie = spawn(&mut g, "minecraft:zombie", p.x + 10.0, p.y, p.z);
    let husk = spawn(&mut g, "minecraft:husk", p.x + 12.0, p.y, p.z);
    let piglin = spawn(&mut g, "minecraft:zombified_piglin", p.x + 11.0, p.y, p.z + 2.0);
    // More than 10 blocks above the hurt zombie: outside the alert box.
    let far = spawn(&mut g, "minecraft:zombie", p.x + 10.0, p.y + 14.0, p.z);
    let ticks = g.ticks;
    g.mob_attacker = Some(g.players[i].profile.uuid);
    g.hurt_mob(zombie, p, 1.0);
    g.mob_attacker = None;
    assert!(g.mobs[&husk].ai.provoked_until > ticks, "the husk is alerted");
    assert_eq!(g.mobs[&husk].beh.angry_at, Some(g.players[i].profile.uuid));
    assert!(g.mobs[&piglin].ai.provoked_until <= ticks, "the zombified piglin is excluded");
    assert!(g.mobs[&far].ai.provoked_until <= ticks, "out of the 10 block vertical range");
}

#[test]
fn only_a_cub_polar_bear_alerts_and_only_adults_answer() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "target", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let p = g.players[i].position;
    let adult = spawn(&mut g, "minecraft:polar_bear", p.x + 10.0, p.y, p.z);
    let other_adult = spawn(&mut g, "minecraft:polar_bear", p.x + 12.0, p.y, p.z);
    let cub = spawn(&mut g, "minecraft:polar_bear", p.x + 11.0, p.y, p.z + 2.0);
    g.mobs.get_mut(&adult).unwrap().baby_ticks = 0;
    g.mobs.get_mut(&other_adult).unwrap().baby_ticks = 0;
    g.mobs.get_mut(&cub).unwrap().baby_ticks = 1000;
    let ticks = g.ticks;
    g.mob_attacker = Some(g.players[i].profile.uuid);
    g.hurt_mob(adult, p, 1.0);
    assert!(g.mobs[&other_adult].ai.provoked_until <= ticks, "an adult does not alert");
    g.hurt_mob(cub, p, 1.0);
    g.mob_attacker = None;
    assert!(g.mobs[&other_adult].ai.provoked_until > ticks, "a hurt cub alerts the adults");
}

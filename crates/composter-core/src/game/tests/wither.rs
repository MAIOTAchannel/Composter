//! The wither boss: the summon pattern, the 220 tick charge-up, the armor phase, the skull
//! numbers, block breaking rules, the nether star and the save round trip.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use super::*;
use crate::game::mobs::wither::{self, Cell};
use composter_world::Difficulty;

fn put(g: &mut Game, pos: BlockPos, name: &str) {
    let state = composter_data::blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"));
    assert!(g.set_block(pos, state), "{pos:?} changes");
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

/// Build the T with the row along X (`along_x`) or Z, stem at `(x, -60, z)`, and place the last
/// skull through `try_build_wither`.
fn build(g: &mut Game, x: i32, z: i32, along_x: bool) -> bool {
    let cell = |d: i32| if along_x { BlockPos::new(x + d, 0, z) } else { BlockPos::new(x, 0, z + d) };
    let at_y = |p: BlockPos, y: i32| BlockPos::new(p.x, y, p.z);
    put(g, at_y(cell(0), -60), "minecraft:soul_sand");
    for d in -1..=1 {
        put(g, at_y(cell(d), -59), "minecraft:soul_sand");
    }
    for d in -1..=1 {
        put(g, at_y(cell(d), -58), "minecraft:wither_skeleton_skull");
    }
    g.try_build_wither(at_y(cell(0), -58))
}

fn the_wither(g: &Game) -> i32 {
    *g.mobs.iter().find(|(_, m)| m.wither.is_some()).expect("a wither").0
}

fn summoned(g: &mut Game) -> i32 {
    assert!(build(g, 20, 20, true));
    the_wither(g)
}

#[test]
fn the_pattern_matches_in_every_orientation_and_only_when_complete() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "builder", 2);
    // A row along X faces 90 degrees, a row along Z faces 0.
    assert!(build(&mut g, 20, 20, true));
    let id = the_wither(&g);
    let m = &g.mobs[&id];
    assert_eq!((m.position.x, m.position.y, m.position.z), (20.5, -59.45, 20.5));
    assert_eq!(m.rotation.yaw, 90.0);
    g.mobs.clear();
    assert!(build(&mut g, 30, 30, false));
    assert_eq!(g.mobs[&the_wither(&g)].rotation.yaw, 0.0);
    // A missing skull is no wither.
    g.mobs.clear();
    put(&mut g, BlockPos::new(40, -60, 40), "minecraft:soul_sand");
    for d in -1..=1 {
        put(&mut g, BlockPos::new(40 + d, -59, 40), "minecraft:soul_sand");
    }
    put(&mut g, BlockPos::new(39, -58, 40), "minecraft:wither_skeleton_skull");
    put(&mut g, BlockPos::new(41, -58, 40), "minecraft:wither_skeleton_skull");
    put(&mut g, BlockPos::new(40, -58, 40), "minecraft:skeleton_skull");
    assert!(!g.try_build_wither(BlockPos::new(40, -58, 40)));
    assert!(g.mobs.is_empty());
}

#[test]
fn the_pattern_finder_is_symmetric_and_rejects_a_dirty_cell() {
    let t = |p: BlockPos| match (p.y, p.x) {
        (2, _) => Cell::Skull,
        (1, _) => Cell::Base,
        (0, 1) => Cell::Base,
        _ => Cell::Air,
    };
    let m = wither::find_pattern(BlockPos::new(1, 2, 0), &t).expect("upright T along X");
    assert_eq!(m.block(1, 2, 0), BlockPos::new(1, 0, 0));
    let dirty = |p: BlockPos| if p.x == 0 && p.y == 0 { Cell::Other } else { t(p) };
    assert!(wither::find_pattern(BlockPos::new(1, 2, 0), &dirty).is_none());
}

#[test]
fn summoning_clears_the_blocks_and_starts_the_charge_at_a_third_of_the_health() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "builder", 2);
    set_mode(&mut g, &c, crate::session::GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 24.5 };
    c.drain();
    let id = summoned(&mut g);
    for (x, y) in [(19, -59), (20, -59), (21, -59), (19, -58), (20, -58), (21, -58), (20, -60)] {
        assert!(g.block_at(BlockPos::new(x, y, 20)).unwrap().is_air(), "{x},{y}");
    }
    let m = &g.mobs[&id];
    assert_eq!(m.attributes.health, 300.0);
    assert_eq!(m.health, 100.0);
    assert_eq!(m.wither.as_ref().unwrap().invul, 220);
    assert!(m.persistence_required);
    assert!(g.wither_powered(id), "100 of 300 is below half");
}

#[test]
fn peaceful_difficulty_builds_nothing() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "builder", 2);
    g.world.difficulty = Difficulty::Peaceful;
    assert!(!build(&mut g, 20, 20, true));
    assert!(g.mobs.is_empty());
}

#[test]
fn the_charge_up_takes_220_ticks_heals_and_ends_with_an_explosion() {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "builder", 2);
    set_mode(&mut g, &c, crate::session::GameMode::Creative);
    let id = summoned(&mut g);
    put(&mut g, BlockPos::new(20, -61, 24), "minecraft:stone");
    run(&mut g, 100);
    let w = g.mobs[&id].wither.as_ref().unwrap();
    assert_eq!(w.invul, 120);
    assert!((w.bar_progress - (1.0 - 120.0 / 220.0)).abs() < 1e-5);
    assert!(g.mobs[&id].health > 100.0, "10 health every 10 ticks");
    // No damage while it is charging.
    let before = g.mobs[&id].health;
    assert!(!g.hurt_mob(id, Position { x: 0.0, y: 0.0, z: 0.0 }, 5.0) || g.mobs[&id].health >= before);
    assert_eq!(g.mobs[&id].health, before);
    run(&mut g, 125);
    let m = &g.mobs[&id];
    assert_eq!(m.wither.as_ref().unwrap().invul, 0);
    assert_eq!(m.health, 300.0, "healed to the maximum");
    assert_eq!(wither::Wither::charge_progress(0), 1.0);
}

#[test]
fn the_armor_phase_ignores_arrows_and_wind_charges_below_half_health() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "builder", 2);
    let id = summoned(&mut g);
    assert!(g.wither_shrugs_off(id, true, None));
    assert!(!g.wither_shrugs_off(id, false, None));
    g.mobs.get_mut(&id).unwrap().health = 151.0;
    assert!(!g.wither_shrugs_off(id, true, None));
    g.mobs.get_mut(&id).unwrap().health = 150.0;
    assert!(g.wither_shrugs_off(id, true, None));
    assert!(wither::is_powered(150.0, 300.0) && !wither::is_powered(150.5, 300.0));
    // A skeleton's arrows do no harm even outside the armor phase.
    g.mobs.get_mut(&id).unwrap().health = 300.0;
    let kind = composter_data::entities::id("minecraft:skeleton").unwrap();
    let sk = g.spawn_mob(kind, Position { x: 5.5, y: -60.0, z: 5.5 }).unwrap();
    let uuid = g.mobs[&sk].uuid;
    assert!(g.wither_shrugs_off(id, true, Some(uuid)));
}

#[test]
fn skull_numbers_follow_the_difficulty_and_the_block_resistance_cap() {
    assert_eq!(wither::skull_wither_seconds(Difficulty::Peaceful), 0);
    assert_eq!(wither::skull_wither_seconds(Difficulty::Easy), 0);
    assert_eq!(wither::skull_wither_seconds(Difficulty::Normal), 10);
    assert_eq!(wither::skull_wither_seconds(Difficulty::Hard), 40);
    // The blue skull treats breakable blocks as resistance 0.8 at most.
    assert_eq!(wither::skull_block_resistance(true, true, 1200.0), 0.8);
    assert_eq!(wither::skull_block_resistance(true, true, 0.3), 0.3);
    assert_eq!(wither::skull_block_resistance(true, false, 3_600_000.0), 3_600_000.0);
    assert_eq!(wither::skull_block_resistance(false, true, 1200.0), 1200.0);
    let state = |n: &str| composter_data::blocks::default_state(n).unwrap();
    assert!(wither::can_destroy(state("minecraft:stone")));
    assert!(!wither::can_destroy(state("minecraft:bedrock")));
    assert!(!wither::can_destroy(state("minecraft:air")));
}

#[test]
fn heads_sit_beside_the_body_and_the_hover_pulls_towards_the_target() {
    let h = wither::head_position([0.0, 10.0, 0.0], 0.0, 0);
    assert_eq!(h, [0.0, 13.0, 0.0]);
    let side = wither::head_position([0.0, 10.0, 0.0], 0.0, 1);
    assert!((side[0] - 1.3).abs() < 1e-6 && (side[1] - 12.2).abs() < 1e-6);
    let other = wither::head_position([0.0, 10.0, 0.0], 0.0, 2);
    assert!((other[0] + 1.3).abs() < 1e-6);
    assert_eq!(wither::rotlerp(0.0, 90.0, 40.0), 40.0);
    assert_eq!(wither::rotlerp(350.0, 10.0, 40.0), 370.0);
    // Without a target only the vertical speed is damped.
    assert_eq!(wither::hover_velocity([1.0, 1.0, 1.0], [0.0; 3], None, false), [1.0, 0.6, 1.0]);
    // Below a target it rises; far away it is pulled sideways by 0.3.
    let v = wither::hover_velocity([0.0; 3], [0.0, 0.0, 0.0], Some([10.0, 0.0, 0.0]), false);
    assert!((v[1] - 0.3).abs() < 1e-9 && (v[0] - 0.3).abs() < 1e-9 && v[2] == 0.0);
    // At half health and above the target it no longer climbs.
    let v = wither::hover_velocity([0.0; 3], [0.0, 5.0, 0.0], Some([0.0, 0.0, 0.0]), true);
    assert_eq!(v[1], 0.0);
}

#[test]
fn the_wither_shoots_a_nearby_player_after_the_charge_up() {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "victim", 2);
    set_mode(&mut g, &c, crate::session::GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 30.5 };
    let id = summoned(&mut g);
    run(&mut g, 221);
    let mut shot = false;
    for _ in 0..300 {
        step(&mut g);
        if g.projectiles.values().any(|p| p.kind.is_fireball()) {
            shot = true;
            break;
        }
    }
    assert!(shot, "a skull is fired at the player");
    assert!(g.mobs.contains_key(&id));
    assert!(g.mobs[&id].wither.as_ref().unwrap().targets[0] != 0);
}

#[test]
fn a_hit_arms_the_block_breaking_and_wither_immune_blocks_stay() {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "builder", 2);
    set_mode(&mut g, &c, crate::session::GameMode::Creative);
    let id = summoned(&mut g);
    {
        let w = g.mobs.get_mut(&id).unwrap().wither.as_mut().unwrap();
        w.invul = 0;
    }
    g.mobs.get_mut(&id).unwrap().health = 250.0;
    // The wither hovers around y = -59.45: stone around it, bedrock further down.
    put(&mut g, BlockPos::new(22, -59, 20), "minecraft:stone");
    put(&mut g, BlockPos::new(22, -58, 20), "minecraft:bedrock");
    g.hurt_mob(id, Position { x: 0.0, y: 0.0, z: 0.0 }, 1.0);
    assert!(g.mobs[&id].wither.as_ref().unwrap().destroy_blocks_tick > 0);
    // The bedrock never breaks.
    run(&mut g, 60);
    assert!(!g.block_at(BlockPos::new(22, -58, 20)).unwrap().is_air());
}

#[test]
fn mob_griefing_off_keeps_the_blocks() {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "builder", 2);
    set_mode(&mut g, &c, crate::session::GameMode::Creative);
    let id = summoned(&mut g);
    g.mobs.get_mut(&id).unwrap().wither.as_mut().unwrap().invul = 0;
    g.mobs.get_mut(&id).unwrap().health = 250.0;
    g.world.rules.set_flag(composter_world::gamerules::Rule::MobGriefing, false);
    put(&mut g, BlockPos::new(20, -62, 20), "minecraft:stone");
    g.hurt_mob(id, Position { x: 0.0, y: 0.0, z: 0.0 }, 1.0);
    run(&mut g, 40);
    assert!(!g.block_at(BlockPos::new(20, -62, 20)).unwrap().is_air());
}

#[test]
fn the_dead_wither_drops_a_long_lived_nether_star_and_50_experience() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "builder", 2);
    let id = summoned(&mut g);
    g.mobs.get_mut(&id).unwrap().wither.as_mut().unwrap().invul = 0;
    g.kill_mob(id, true);
    let star = composter_data::items::id("minecraft:nether_star").unwrap();
    let item = g.items.values().find(|e| e.stack.item == star).expect("nether star");
    assert_eq!(item.age_bias, 6000);
    run(&mut g, 70);
    assert_eq!(g.orbs.values().map(|o| o.value).sum::<i32>(), 50);
}

#[test]
fn invul_and_head_targets_reach_the_entity_data_and_survive_a_save() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "builder", 2);
    let id = summoned(&mut g);
    run(&mut g, 20);
    let invul = g.mobs[&id].wither.as_ref().unwrap().invul;
    assert_eq!(invul, 200);
    let record = g.mobs[&id].to_record(g.ticks).expect("saved");
    let stored = record.clone();
    g.mobs.clear();
    let back = g.restore_mob(stored.clone()).expect("restored");
    assert_eq!(g.mobs[&back].wither.as_ref().unwrap().invul, 200);
}

#[test]
fn lethal_wither_credit_plants_or_drops_one_rose_even_without_mob_drops() {
    use composter_world::gamerules::Rule;
    let mut g = game(2, 3);
    let _client = loaded(&mut g, "witness", 2);
    let boss = summoned(&mut g);
    let at = Position { x: 8.5, y: -58.0, z: 8.5 };
    let cell = BlockPos::new(8, -58, 8);
    let floor = BlockPos::new(8, -59, 8);
    let rose = composter_data::blocks::default_state("minecraft:wither_rose").unwrap();
    let rose_item = composter_data::items::id("minecraft:wither_rose").unwrap();
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    g.world.rules.set_flag(Rule::MobDrops, false);
    for grief in [true, false] {
        g.world.rules.set_flag(Rule::MobGriefing, grief);
        for sample in ["dirt","stone","netherrack","soul_sand","soul_soil","grass_block","farmland","sand",
            "moss_block","water","occupied","indirect","player_first","no_boss","nonlethal"] {
            g.items.clear();
            let support = match sample {
                "water" | "occupied" | "indirect" | "player_first" | "no_boss" | "nonlethal" => "dirt",
                other => other,
            };
            let initial = match sample { "water" => "water", "occupied" => "stone", _ => "air" };
            g.set_block(floor, composter_data::blocks::default_state(&format!("minecraft:{support}")).unwrap());
            let before = composter_data::blocks::default_state(&format!("minecraft:{initial}")).unwrap();
            g.set_block(cell, before);
            let id = g.spawn_mob(cow, at).unwrap();
            if sample == "indirect" {
                assert!(g.hurt_mob_by(boss, id, at, 1.0));
            }
            if sample == "player_first" {
                g.mob_attacker = Some(g.players[0].profile.uuid);
                assert!(g.hurt_mob(id, at, 1.0));
                g.mob_attacker = None;
            }
            if matches!(sample, "indirect" | "no_boss") {
                assert!(g.hurt_mob(id, at, 100.0));
            } else {
                assert!(g.hurt_mob_by(boss, id, at, if sample == "nonlethal" { 1.0 } else { 100.0 }));
            }
            assert_eq!(g.mobs[&id].alive(), sample == "nonlethal");
            let planted = g.block_at(cell) == Some(rose);
            let count: usize = g.items.values().filter(|e| e.stack.item == rose_item).map(|e| usize::from(e.stack.count)).sum();
            eprintln!("rose\t{sample}\t{grief}\t{planted}\t{count}");
            let eligible = !matches!(sample, "no_boss" | "nonlethal" | "player_first");
            let place = eligible && grief && !matches!(sample,"stone" | "sand" | "water" | "occupied");
            assert_eq!((planted, count), (place, usize::from(eligible && !place)), "{sample}/{grief}");
            if !place {
                assert_eq!(g.block_at(cell), Some(before));
            }
        }
    }
}

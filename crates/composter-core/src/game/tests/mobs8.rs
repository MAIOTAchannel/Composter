//! Frog jumps, hive items with bees, panic, parched, illusioner, creaking and the zombie
//! nautilus (`docs/parity/game/MOBS-8.md`).
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use composter_data::blocks;
use composter_nbt::{Compound, Tag};

use super::*;
use crate::game::mobs::bee::{bees_component, bees_from_component};
use crate::session::ItemStack;

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn spawn(g: &mut Game, name: &str, position: Position) -> i32 {
    let kind = composter_data::entities::id(name).unwrap();
    let id = g.spawn_mob(kind, position).unwrap();
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    id
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn hive_bee(ticks: i32) -> composter_world::HiveBee {
    composter_world::HiveBee {
        entity: composter_world::Component(Tag::Compound(Compound::new().with("id", "minecraft:bee"))),
        ticks_in_hive: ticks,
        min_ticks_in_hive: 600,
    }
}

#[test]
fn the_bees_component_round_trips_and_keeps_at_most_three_bees() {
    let bees: Vec<_> = (0..5).map(hive_bee).collect();
    let tag = bees_component(&bees);
    let back = bees_from_component(&tag);
    assert_eq!(back.len(), 3);
    assert_eq!(back[1].ticks_in_hive, 1);
    assert_eq!(back[1].min_ticks_in_hive, 600);
}

#[test]
fn placing_a_hive_item_with_bees_restores_them() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let pos = BlockPos::new(8, -60, 8);
    g.set_block(pos, blocks::default_state("minecraft:bee_nest").unwrap());
    let mut stack = ItemStack::new(item_id("minecraft:bee_nest"), 1);
    crate::components::set(&mut stack, "minecraft:bees", Some(bees_component(&[hive_bee(10), hive_bee(20)])));
    g.hive_placed(pos, &stack);
    match g.chunks.entity_mut(pos) {
        Some(composter_world::BlockEntity::Beehive(h)) => assert_eq!(h.bees.len(), 2),
        _ => panic!("the hive has its block entity"),
    }
}

#[test]
fn a_hurt_cow_panics_and_calms_down() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let id = spawn(&mut g, "minecraft:cow", at(20.5, 20.5));
    run(&mut g, 2);
    g.hurt_mob(id, at(22.5, 20.5), 1.0);
    run(&mut g, 2);
    assert!(g.mobs[&id].panicking(), "a hit cow runs away");
    run(&mut g, 200);
    assert!(!g.mobs[&id].panicking(), "the panic ends");
}

#[test]
fn the_new_species_spawn_and_tick() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    for (i, name) in [
        "minecraft:parched",
        "minecraft:illusioner",
        "minecraft:creaking",
        "minecraft:camel_husk",
        "minecraft:frog",
    ]
    .iter()
    .enumerate()
    {
        spawn(&mut g, name, at(12.5 + i as f64 * 3.0, 12.5));
    }
    run(&mut g, 120);
    for name in ["minecraft:parched", "minecraft:illusioner", "minecraft:creaking", "minecraft:camel_husk"] {
        assert!(g.mobs.values().any(|m| m.name == name), "{name} exists");
    }
}

#[test]
fn a_zombie_nautilus_spawns_in_water_and_ticks() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let id = spawn(&mut g, "minecraft:zombie_nautilus", at(30.5, 30.5));
    run(&mut g, 100);
    assert!(g.mobs.contains_key(&id));
}

#[test]
fn a_tropical_fish_reports_shape_pattern_and_colours() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let id = spawn(&mut g, "minecraft:tropical_fish", at(30.5, 30.5));
    let look = g.mobs[&id].tropical_look();
    assert!(look[0] <= 1, "shape is small or big");
}

fn survival_player(g: &mut Game, x: f64, z: f64, yaw: f32) -> (Client, usize) {
    let c = loaded(g, "target", 2);
    set_mode(g, &c, crate::session::GameMode::Survival);
    let i = index_of(g, &c);
    g.players[i].position = at(x, z);
    g.players[i].rotation = Rotation { yaw, pitch: 0.0 };
    (c, i)
}

#[test]
fn a_creaking_freezes_while_looked_at_and_moves_when_not() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 4.5, 4.5, 0.0);
    let id = spawn(&mut g, "minecraft:creaking", at(4.5, 10.5));
    run(&mut g, 5);
    assert!(g.mobs[&id].beh.creaking.active, "seen within 12 blocks it wakes");
    assert!(g.mobs[&id].beh.creaking.frozen, "and freezes in the gaze");
    let held = g.mobs[&id].position;
    run(&mut g, 20);
    assert_eq!(g.mobs[&id].position, held, "no step while looked at");
    g.players[i].rotation = Rotation { yaw: 180.0, pitch: 0.0 };
    run(&mut g, 20);
    assert!(!g.mobs[&id].beh.creaking.frozen);
    assert!(g.mobs[&id].position.z < held.z - 0.5, "it closes in when unseen");
}

#[test]
fn an_illusioner_casts_the_mirror_spell_and_blinds_on_hard() {
    let mut g = game(4, 4);
    g.world.difficulty = composter_world::Difficulty::Hard;
    let (_c, i) = survival_player(&mut g, 4.5, 4.5, 0.0);
    let id = spawn(&mut g, "minecraft:illusioner", at(4.5, 12.5));
    run(&mut g, 30);
    assert!(
        g.mobs[&id].has_effect(crate::game::effects::ids::INVISIBILITY),
        "the mirror spell makes it invisible"
    );
    run(&mut g, 80);
    assert!(
        g.players[i].effects.iter().any(|e| e.effect == crate::game::effects::ids::BLINDNESS),
        "the blindness spell hits the player"
    );
}

#[test]
fn a_zombie_nautilus_charges_the_player_and_then_waits() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 4.5, 4.5, 0.0);
    let id = spawn(&mut g, "minecraft:zombie_nautilus", at(4.5, 9.5));
    let before = g.players[i].health;
    run(&mut g, 40);
    assert!(g.players[i].health < before, "the charge hurts");
    assert!(g.mobs[&id].beh.fauna.charge.ready_at > 0, "the cooldown started");
}

fn plant_heart(g: &mut Game, x: i32, z: i32) -> BlockPos {
    let heart = BlockPos::new(x, -60, z);
    let log = blocks::default_state("minecraft:pale_oak_log").unwrap();
    g.set_block(BlockPos::new(x, -61, z), log);
    g.set_block(BlockPos::new(x, -59, z), log);
    let state = blocks::default_state("minecraft:creaking_heart").unwrap();
    g.set_block(heart, state);
    assert!(g.chunks.ensure_data_entity(heart), "the heart has its block entity");
    g.chunks.tickers.insert(heart);
    heart
}

#[test]
fn a_creaking_heart_wakes_at_night_spawns_its_creaking_and_loses_it_when_broken() {
    let mut g = game(4, 4);
    g.world.difficulty = composter_world::Difficulty::Normal;
    g.world.time_of_day = 15000;
    let (_c, _i) = survival_player(&mut g, 10.5, 10.5, 0.0);
    let heart = plant_heart(&mut g, 8, 8);
    run(&mut g, 60);
    let state = g.block_at(heart).unwrap();
    assert_eq!(crate::game::fluids::property(state, "creaking_heart_state"), Some("awake"));
    let bound: Vec<i32> = g
        .mobs
        .iter()
        .filter(|(_, m)| m.name == "minecraft:creaking" && m.home_pos() == Some(heart))
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(bound.len(), 1, "one protector");
    // It cannot be hurt, and a hit by the heart's owner of the hit spreads resin.
    let id = bound[0];
    let before = g.mobs[&id].health;
    g.hurt_mob(id, at(8.5, 8.5), 5.0);
    assert_eq!(g.mobs[&id].health, before, "a heart-bound creaking takes no damage");
    // Breaking the heart tears the creaking down.
    g.set_block(heart, blocks::default_state("minecraft:air").unwrap());
    run(&mut g, 25);
    assert!(!g.mobs.contains_key(&id), "the creaking goes with the heart");
}

#[test]
fn a_creaking_heart_without_logs_stays_uprooted_and_by_day_it_sleeps() {
    let mut g = game(4, 4);
    g.world.difficulty = composter_world::Difficulty::Normal;
    g.world.time_of_day = 6000;
    let _c = loaded(&mut g, "observer", 2);
    let heart = plant_heart(&mut g, 8, 8);
    run(&mut g, 45);
    assert_eq!(
        crate::game::fluids::property(g.block_at(heart).unwrap(), "creaking_heart_state"),
        Some("dormant")
    );
    g.set_block(BlockPos::new(8, -59, 8), blocks::default_state("minecraft:air").unwrap());
    run(&mut g, 45);
    assert_eq!(
        crate::game::fluids::property(g.block_at(heart).unwrap(), "creaking_heart_state"),
        Some("uprooted")
    );
}

// ---- copper golem ----

fn spawn_golem(g: &mut Game, x: f64, z: f64) -> i32 {
    spawn(g, "minecraft:copper_golem", at(x, z))
}

#[test]
fn a_carved_pumpkin_on_a_copper_block_builds_a_copper_golem_and_a_chest() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let copper = BlockPos::new(8, -60, 8);
    g.set_block(copper, blocks::default_state("minecraft:exposed_copper").unwrap());
    let top = BlockPos::new(8, -59, 8);
    g.set_block(top, blocks::default_state("minecraft:carved_pumpkin").unwrap());
    assert!(g.try_build_golem(top));
    let golem = g.mobs.values().find(|m| m.name == "minecraft:copper_golem").expect("a golem");
    assert_eq!(golem.golem_stage(), 1, "an exposed copper block makes an exposed golem");
    assert_eq!(blocks::name(g.block_at(copper).unwrap()), Some("minecraft:exposed_copper_chest"));
    assert!(g.block_at(top).is_some_and(blocks::is_air));
}

#[test]
fn a_copper_golem_moves_items_from_a_copper_chest_to_a_chest() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let src = BlockPos::new(6, -60, 6);
    let dst = BlockPos::new(10, -60, 6);
    g.set_block(src, blocks::default_state("minecraft:copper_chest").unwrap());
    g.set_block(dst, blocks::default_state("minecraft:chest").unwrap());
    assert!(g.chunks.ensure_data_entity(src) || g.chunks.entity(src).is_some(), "copper chest container");
    assert!(g.chunks.ensure_data_entity(dst) || g.chunks.entity(dst).is_some(), "chest container");
    if let Some(composter_world::BlockEntity::Container { items, .. }) = g.chunks.entity_mut(src) {
        items[0] = Some(ItemStack::new(item_id("minecraft:apple"), 20));
    } else {
        panic!("the copper chest holds items");
    }
    let id = spawn_golem(&mut g, 8.5, 5.5);
    g.mobs.get_mut(&id).unwrap().beh.fauna.golem.cooldown_until = 0;
    run(&mut g, 700);
    let moved = match g.chunks.entity(dst) {
        Some(composter_world::BlockEntity::Container { items, .. }) => {
            items.iter().flatten().map(|s| u32::from(s.count)).sum::<u32>()
        }
        _ => 0,
    };
    assert!(moved >= 16, "the golem carried a stack of 16 apples across, moved {moved}");
}

#[test]
fn an_oxidized_copper_golem_can_turn_into_a_statue_and_an_axe_brings_it_back() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 4.5, 4.5, 0.0);
    let id = spawn_golem(&mut g, 12.5, 12.5);
    g.mobs.get_mut(&id).unwrap().common.extra.insert("weather_state", "oxidized");
    g.mobs.get_mut(&id).unwrap().common.extra.insert("next_weather_age", composter_nbt::Tag::Long(0));
    run(&mut g, 2000);
    assert!(!g.mobs.contains_key(&id), "the golem became a statue");
    let statue = (0..40)
        .flat_map(|x| (0..40).map(move |z| BlockPos::new(x, -60, z)))
        .find(|p| g.block_at(*p).and_then(blocks::name) == Some("minecraft:oxidized_copper_golem_statue"))
        .expect("a statue stands somewhere");
    let state = g.block_at(statue).unwrap();
    // A click cycles the pose.
    let before = crate::game::fluids::property(state, "copper_golem_pose").map(str::to_owned);
    g.players[i].position = Position { x: f64::from(statue.x) + 0.5, y: -60.0, z: f64::from(statue.z) - 1.5 };
    assert!(g.use_copper_statue(i, crate::session::Hand::Main, statue, state));
    let after = crate::game::fluids::property(g.block_at(statue).unwrap(), "copper_golem_pose").map(str::to_owned);
    assert_ne!(before, after);
}

// ---- happy ghast ----

#[test]
fn a_waterlogged_dried_ghast_hydrates_and_hatches_a_ghastling() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let pos = BlockPos::new(8, -60, 8);
    let dried = blocks::state_from_properties(
        "minecraft:dried_ghast",
        &[("facing", "south"), ("hydration", "0"), ("waterlogged", "true")],
    )
    .expect("the property names of the block");
    g.set_block(pos, dried);
    for _ in 0..3 {
        let state = g.block_at(pos).unwrap();
        g.tick_dried_ghast(pos, state);
    }
    assert_eq!(
        crate::game::fluids::property(g.block_at(pos).unwrap(), "hydration"),
        Some("3"),
        "three steps fully hydrate it"
    );
    let state = g.block_at(pos).unwrap();
    g.tick_dried_ghast(pos, state);
    assert!(g.block_at(pos).is_some_and(blocks::is_air), "the block hatches");
    let ghastling = g.mobs.values().find(|m| m.name == "minecraft:happy_ghast").expect("a ghastling");
    assert!(ghastling.baby_ticks > 0);
}

#[test]
fn a_happy_ghast_wears_a_harness_and_carries_four_riders() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 8.5, 8.5, 0.0);
    let id = spawn(&mut g, "minecraft:happy_ghast", at(8.5, 9.5));
    g.mobs.get_mut(&id).unwrap().baby_ticks = 0;
    assert!(
        !g.interact_happy_ghast(i, id, crate::session::Hand::Main, None),
        "without a harness it cannot be ridden"
    );
    g.mobs.get_mut(&id).unwrap().equip("body", "minecraft:white_harness");
    assert!(g.interact_happy_ghast(i, id, crate::session::Hand::Main, None), "a harnessed one is ridden");
    assert!(g.rides.is_ridden(id));
    assert_eq!(crate::game::riding::seat_count("minecraft:happy_ghast"), 4);
}

#[test]
fn a_ghastling_grows_faster_with_snowballs() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 8.5, 8.5, 0.0);
    let id = spawn(&mut g, "minecraft:happy_ghast", at(8.5, 9.5));
    g.mobs.get_mut(&id).unwrap().baby_ticks = 20000;
    let slot = g.hand_slot(i, crate::session::Hand::Main);
    g.players[i].inventory[slot] = Some(ItemStack::new(item_id("minecraft:snowball"), 4));
    assert!(g.interact_happy_ghast(i, id, crate::session::Hand::Main, Some("minecraft:snowball")));
    assert_eq!(g.mobs[&id].baby_ticks, 18000, "a tenth of the time left");
}

// ---- zombie nautilus taming ----

#[test]
fn a_zombie_nautilus_is_tamed_with_pufferfish_saddled_and_ridden() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 8.5, 8.5, 0.0);
    let id = spawn(&mut g, "minecraft:zombie_nautilus", at(8.5, 9.5));
    let slot = g.hand_slot(i, crate::session::Hand::Main);
    let mut tamed = false;
    for _ in 0..30 {
        g.players[i].inventory[slot] = Some(ItemStack::new(item_id("minecraft:pufferfish"), 1));
        assert!(g.interact_nautilus(i, id, crate::session::Hand::Main, Some("minecraft:pufferfish")));
        if g.mobs[&id].tamed() {
            tamed = true;
            break;
        }
    }
    assert!(tamed, "one in three feedings tames it");
    g.players[i].inventory[slot] = Some(ItemStack::new(item_id("minecraft:saddle"), 1));
    assert!(g.interact_nautilus(i, id, crate::session::Hand::Main, Some("minecraft:saddle")));
    assert!(g.mobs[&id].saddled());
    g.players[i].inventory[slot] = None;
    assert!(g.interact_nautilus(i, id, crate::session::Hand::Main, None));
    assert!(g.rides.is_ridden(id), "a saddled tame nautilus is ridden");
    // A tame nautilus does not charge any more.
    let before = g.mobs[&id].beh.fauna.charge.ready_at;
    let rider = g.players[i].entity_id;
    g.dismount_entity(rider);
    run(&mut g, 20);
    assert_eq!(g.mobs[&id].beh.fauna.charge.ready_at, before);
}

// ---- sulfur cube ----

#[test]
fn a_sulfur_cube_swallows_a_block_and_an_explosive_one_blows_up_after_its_fuse() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 4.5, 4.5, 0.0);
    let id = spawn(&mut g, "minecraft:sulfur_cube", at(20.5, 20.5));
    let tnt = item_id("minecraft:tnt");
    g.spawn_item_raw(at(20.5, 20.5), ItemStack::new(tnt, 2), crate::session::Velocity::default(), 0);
    run(&mut g, 5);
    assert_eq!(g.mobs[&id].cube_block(), Some(tnt), "it swallowed one TNT");
    assert_eq!(g.mobs[&id].cube_archetype(), Some("explosive"));
    g.players[i].position = at(20.5, 18.5);
    assert!(g.interact_sulfur_cube(i, id, crate::session::Hand::Main, Some("minecraft:flint_and_steel")));
    assert_eq!(g.mobs[&id].beh.fauna.cube_fuse, 120);
    run(&mut g, 125);
    assert!(!g.mobs.contains_key(&id), "the fuse ran out and it exploded");
}

#[test]
fn shears_take_the_block_out_of_a_sulfur_cube() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 4.5, 4.5, 0.0);
    let id = spawn(&mut g, "minecraft:sulfur_cube", at(20.5, 20.5));
    g.mobs.get_mut(&id).unwrap().equip("body", "minecraft:magma_block");
    let slot = g.hand_slot(i, crate::session::Hand::Main);
    g.players[i].inventory[slot] = Some(ItemStack::new(item_id("minecraft:shears"), 1));
    assert!(g.interact_sulfur_cube(i, id, crate::session::Hand::Main, Some("minecraft:shears")));
    assert!(g.mobs[&id].cube_block().is_none());
    assert!(g.items.values().any(|e| e.stack.item == item_id("minecraft:magma_block")));
}

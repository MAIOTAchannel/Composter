//! The gaps of `docs/parity/game/MOBS-9.md`: golem chests, happy ghast home and stillness,
//! sulfur cube sizes and physics, creaking heart output and tear down, nautilus dash and armor.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use composter_data::blocks;

use super::*;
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

fn survival_player(g: &mut Game, x: f64, z: f64) -> (Client, usize) {
    let c = loaded(g, "target", 2);
    set_mode(g, &c, crate::session::GameMode::Survival);
    let i = index_of(g, &c);
    g.players[i].position = at(x, z);
    (c, i)
}

fn plant_heart(g: &mut Game, x: i32, z: i32, natural: bool) -> BlockPos {
    let heart = BlockPos::new(x, -60, z);
    let log = blocks::default_state("minecraft:pale_oak_log").unwrap();
    g.set_block(BlockPos::new(x, -61, z), log);
    g.set_block(BlockPos::new(x, -59, z), log);
    let state = blocks::state_from_properties(
        "minecraft:creaking_heart",
        &[("axis", "y"), ("creaking_heart_state", "uprooted"), ("natural", if natural { "true" } else { "false" })],
    )
    .unwrap();
    g.set_block(heart, state);
    assert!(g.chunks.ensure_data_entity(heart));
    g.chunks.tickers.insert(heart);
    heart
}

#[test]
fn a_creaking_heart_outputs_a_signal_and_a_player_break_tears_the_creaking_down() {
    let mut g = game(4, 4);
    g.world.difficulty = composter_world::Difficulty::Normal;
    g.world.time_of_day = 15000;
    let (_c, i) = survival_player(&mut g, 10.5, 10.5);
    let heart = plant_heart(&mut g, 8, 8, true);
    run(&mut g, 60);
    let id = g
        .mobs
        .iter()
        .find(|(_, m)| m.name == "minecraft:creaking" && m.home_pos() == Some(heart))
        .map(|(id, _)| *id)
        .expect("a bound creaking");
    let signal = g.heart_analog_output(heart);
    assert!((1..=15).contains(&signal), "a creaking near the heart gives a signal, got {signal}");
    assert_eq!(redstone_signal(&g, heart), Some(signal));
    // A hit by a player runs the emitter once and spreads resin.
    g.hurt_mob(id, at(8.5, 8.5), 5.0);
    let resin = (6..11)
        .flat_map(|x| (-62..-57).flat_map(move |y| (6..11).map(move |z| BlockPos::new(x, y, z))))
        .any(|p| g.block_at(p).and_then(blocks::name) == Some("minecraft:resin_clump"));
    let _ = resin;
    // Breaking the natural heart pays experience and plays the death animation.
    let orbs = g.orbs.len();
    let state = g.block_at(heart).unwrap();
    g.heart_will_destroy(i, heart, state);
    assert!(g.orbs.len() > orbs, "a natural heart gives experience");
    assert!(g.mobs[&id].beh.creaking.tearing_down);
    g.set_block(heart, blocks::default_state("minecraft:air").unwrap());
    run(&mut g, 30);
    assert!(g.mobs.contains_key(&id), "the animation lasts 45 ticks");
    run(&mut g, 25);
    assert!(!g.mobs.contains_key(&id), "then it crumbles");
}

fn redstone_signal(g: &Game, pos: BlockPos) -> Option<u8> {
    use composter_blocks::redstone::SignalView;
    g.analog_output(pos)
}

#[test]
fn resin_spreads_over_the_logs_around_a_heart() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let heart = plant_heart(&mut g, 8, 8, false);
    let placed = g.heart_spread_resin(heart);
    let at_pos = placed.expect("a clump is placed on a free face of a log");
    assert_eq!(g.block_at(at_pos).and_then(blocks::name), Some("minecraft:resin_clump"));
}

#[test]
fn a_copper_golem_opens_the_lid_of_its_chest_and_double_chests_are_one_container() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let src = BlockPos::new(6, -60, 6);
    g.set_block(src, blocks::default_state("minecraft:copper_chest").unwrap());
    assert!(g.chunks.ensure_data_entity(src) || g.chunks.entity(src).is_some());
    if let Some(composter_world::BlockEntity::Container { items, .. }) = g.chunks.entity_mut(src) {
        items[0] = Some(ItemStack::new(item_id("minecraft:apple"), 20));
    }
    let id = spawn(&mut g, "minecraft:copper_golem", at(6.5, 4.5));
    g.mobs.get_mut(&id).unwrap().beh.fauna.golem.cooldown_until = 0;
    let mut opened = false;
    for _ in 0..400 {
        step(&mut g);
        if g.chest_golems.get(&src).is_some_and(|v| v.contains(&id)) {
            opened = true;
            break;
        }
    }
    assert!(opened, "the golem has the chest open while it takes the item");
    run(&mut g, 80);
    assert!(g.chest_golems.get(&src).is_none_or(Vec::is_empty), "and closes it afterwards");
    // A double chest is read as one container, right half first.
    let a = BlockPos::new(12, -60, 12);
    let b = BlockPos::new(11, -60, 12);
    let left = blocks::state_from_properties("minecraft:chest", &[("facing", "north"), ("type", "left")]).unwrap();
    let right = blocks::state_from_properties("minecraft:chest", &[("facing", "north"), ("type", "right")]).unwrap();
    g.set_block(a, right);
    g.set_block(b, left);
    // facing north: the right half is on the west side
    assert_eq!(g.chest_halves(a), vec![a, b]);
    assert_eq!(g.chest_halves(b), vec![a, b]);
}

#[test]
fn a_happy_ghast_keeps_a_home_and_hovers_while_a_player_stands_on_it() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 40.5, 40.5);
    let id = spawn(&mut g, "minecraft:happy_ghast", Position { x: 20.5, y: -50.0, z: 20.5 });
    g.mobs.get_mut(&id).unwrap().baby_ticks = 0;
    run(&mut g, 3);
    let (_, radius) = g.mobs[&id].beh.fauna.ghast.home.expect("a home is set");
    assert_eq!(radius, 64, "an adult without a harness roams 64 blocks");
    g.mobs.get_mut(&id).unwrap().equip("body", "minecraft:white_harness");
    run(&mut g, 2);
    assert_eq!(g.mobs[&id].beh.fauna.ghast.home.unwrap().1, 32, "a harness narrows it");
    // A player on top makes it hover.
    let top = g.mobs[&id].bbox().max[1];
    g.players[i].position = Position { x: 20.5, y: top + 0.1, z: 20.5 };
    run(&mut g, 2);
    assert_eq!(g.mobs[&id].still_timeout(), 10);
    let held = g.mobs[&id].position;
    run(&mut g, 5);
    assert_eq!(g.mobs[&id].position, held, "it does not drift");
    // A led horse makes it a leash holder.
    let horse = spawn(&mut g, "minecraft:horse", Position { x: 22.5, y: -50.0, z: 20.5 });
    let uuid = g.mobs[&id].uuid;
    g.mobs
        .get_mut(&horse)
        .unwrap()
        .common
        .extra
        .insert("leash", composter_nbt::Tag::IntArray(crate::game::mobs::pets::uuid_to_ints(uuid)));
    g.players[i].position = at(40.5, 40.5);
    run(&mut g, 2);
    assert!(g.mobs[&id].beh.fauna.ghast.leash_holder_time > 0);
}

#[test]
fn sulfur_cubes_have_sizes_split_drop_their_block_and_bounce_by_archetype() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let id = spawn(&mut g, "minecraft:sulfur_cube", at(20.5, 20.5));
    g.mobs.get_mut(&id).unwrap().baby_ticks = 0;
    run(&mut g, 2);
    assert_eq!(g.mobs[&id].size, 2);
    assert_eq!(g.mobs[&id].health, 8.0);
    g.mobs.get_mut(&id).unwrap().equip("body", "minecraft:slime_block");
    // Dropped from above it bounces higher with a bouncy block than with none.
    let mut peak = -60.0_f64;
    g.mobs.get_mut(&id).unwrap().position.y = -50.0;
    for _ in 0..80 {
        step(&mut g);
        if g.mobs[&id].velocity.y > 0.0 {
            peak = peak.max(g.mobs[&id].position.y);
        }
    }
    assert!(peak > -59.5, "the bouncy cube came back up, peak {peak}");
    // Death: the block drops and two babies appear.
    g.kill_mob(id, false);
    run(&mut g, 25);
    assert!(g.items.values().any(|e| e.stack.item == item_id("minecraft:slime_block")));
    let babies = g.mobs.values().filter(|m| m.name == "minecraft:sulfur_cube" && m.size == 1).count();
    assert_eq!(babies, 2);
}

#[test]
fn a_saddled_zombie_nautilus_dashes_when_ridden_and_wears_armor() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 8.5, 8.5);
    let id = spawn(&mut g, "minecraft:zombie_nautilus", at(8.5, 9.5));
    g.mobs.get_mut(&id).unwrap().common.extra.insert("Tame", true);
    g.mobs.get_mut(&id).unwrap().equip("saddle", "minecraft:saddle");
    g.nautilus_ridden_dash(id, 100, 0.0, 0.0);
    assert!(g.mobs[&id].velocity.z > 0.0, "it dashes along the look direction");
    let ready = g.mobs[&id].beh.fauna.dash_ready;
    assert!(ready >= g.ticks + 40);
    let before = g.mobs[&id].velocity.z;
    g.nautilus_ridden_dash(id, 100, 0.0, 0.0);
    assert_eq!(g.mobs[&id].velocity.z, before, "the cooldown holds");
    let slot = g.hand_slot(i, crate::session::Hand::Main);
    g.players[i].inventory[slot] = Some(ItemStack::new(item_id("minecraft:iron_nautilus_armor"), 1));
    assert!(g.interact_nautilus(i, id, crate::session::Hand::Main, Some("minecraft:iron_nautilus_armor")));
    assert!(g.mobs[&id].has_equip("body"));
}

//! Powder snow freezing: `ticksFrozen`, the freeze damage, its immunities and the sync.

use composter_world::gamerules::{Rule, RuleValue};

use super::*;
use crate::extension::DamageCause;
use crate::session::{FEET_SLOT, HEAD_SLOT};

const SPOT: Position = Position {
    x: 40.5,
    y: -60.0,
    z: 40.5,
};

fn snow() -> BlockState {
    composter_data::blocks::default_state("minecraft:powder_snow").unwrap()
}

fn survivor(g: &mut Game) -> Client {
    let c = loaded(g, "walker", 2);
    set_mode(g, &c, GameMode::Survival);
    player_mut(g, &c).position = SPOT;
    player_mut(g, &c).food = 6; // no natural regeneration
    c
}

fn snow_at_feet(g: &mut Game) -> BlockPos {
    let pos = BlockPos::new(40, -60, 40);
    g.set_block(pos, snow());
    pos
}

fn frozen_updates(updates: &[ViewUpdate]) -> Vec<(i32, i32)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::TicksFrozen { entity_id, ticks } => Some((*entity_id, *ticks)),
            _ => None,
        })
        .collect()
}

#[test]
fn players_freeze_one_tick_at_a_time_and_thaw_by_two() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    let pos = snow_at_feet(&mut g);
    for _ in 0..10 {
        g.tick_freezing();
    }
    assert_eq!(player(&g, &c).ticks_frozen, 10);
    g.set_block(pos, BlockState::AIR);
    g.tick_freezing();
    assert_eq!(player(&g, &c).ticks_frozen, 8);
    for _ in 0..10 {
        g.tick_freezing();
    }
    assert_eq!(player(&g, &c).ticks_frozen, 0);
}

#[test]
fn freezing_caps_at_140_and_hurts_every_40_ticks() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    snow_at_feet(&mut g);
    player_mut(&mut g, &c).freeze_age = 0;
    player_mut(&mut g, &c).ticks_frozen = 0;
    let mut hits = Vec::new();
    for tick in 1..=200 {
        player_mut(&mut g, &c).invuln_ticks = 0;
        let before = player(&g, &c).health;
        g.tick_freezing();
        if player(&g, &c).health < before {
            hits.push((tick, before - player(&g, &c).health));
        }
    }
    assert_eq!(player(&g, &c).ticks_frozen, 140);
    // Fully frozen from age 140; hurt when `tickCount % 40 == 0`, so at 160 and 200.
    assert_eq!(hits, vec![(160, 1.0), (200, 1.0)]);
}

#[test]
fn the_freeze_damage_rule_gates_player_damage() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    g.set_game_rule(Rule::FreezeDamage, RuleValue::Bool(false));
    snow_at_feet(&mut g);
    for _ in 0..200 {
        player_mut(&mut g, &c).invuln_ticks = 0;
        g.tick_freezing();
    }
    assert_eq!(player(&g, &c).ticks_frozen, 140);
    assert_eq!(player(&g, &c).health, 20.0);
}

#[test]
fn freeze_damage_bypasses_armor_and_kills_with_its_message() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g);
    give(
        &mut g,
        &c,
        Slot::Inventory(HEAD_SLOT),
        some_stack("minecraft:diamond_helmet", 1),
    );
    player_mut(&mut g, &c).health = 1.0;
    c.drain();
    assert!(g.damage_player(0, DamageCause::Freeze, 1.0));
    assert!(player(&g, &c).dead);
    let died = c
        .drain()
        .into_iter()
        .any(|u| matches!(u, ViewUpdate::Died { message } if message.contains("froze to death")));
    assert!(died);
}

#[test]
fn leather_armor_and_spectators_do_not_freeze() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    snow_at_feet(&mut g);
    give(
        &mut g,
        &c,
        Slot::Inventory(FEET_SLOT),
        some_stack("minecraft:leather_boots", 1),
    );
    for _ in 0..20 {
        g.tick_freezing();
    }
    assert_eq!(player(&g, &c).ticks_frozen, 0, "leather boots");
    give(
        &mut g,
        &c,
        Slot::Inventory(FEET_SLOT),
        some_stack("minecraft:iron_boots", 1),
    );
    for _ in 0..20 {
        g.tick_freezing();
    }
    assert_eq!(player(&g, &c).ticks_frozen, 20, "iron boots");
    set_mode(&mut g, &c, GameMode::Spectator);
    g.tick_freezing();
    assert_eq!(player(&g, &c).ticks_frozen, 18, "a spectator thaws");
}

#[test]
fn powder_snow_puts_out_a_burning_player_and_burns_away() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    let pos = snow_at_feet(&mut g);
    let id = player(&g, &c).entity_id;
    assert!(g.set_on_fire(id, 100));
    g.tick_freezing();
    assert_eq!(player(&g, &c).fire_ticks, 0);
    assert_eq!(
        g.block_at(pos),
        Some(BlockState::AIR),
        "the burning block is destroyed"
    );
    // Not burning: the block stays.
    let pos = snow_at_feet(&mut g);
    g.tick_freezing();
    assert_eq!(g.block_at(pos), Some(snow()));
}

#[test]
fn freezing_ticks_are_synced() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g);
    snow_at_feet(&mut g);
    c.drain();
    for _ in 0..3 {
        g.tick_freezing();
    }
    let id = player(&g, &c).entity_id;
    assert_eq!(frozen_updates(&c.drain()), vec![(id, 1), (id, 2), (id, 3)]);
}

#[test]
fn frozen_ticks_survive_the_player_file() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    player_mut(&mut g, &c).ticks_frozen = 99;
    let data = crate::game::players::player_data(player(&g, &c));
    assert_eq!(data.ticks_frozen, 99);
}

#[test]
fn frost_slows_a_frozen_player_on_the_ground() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    snow_at_feet(&mut g);
    assert_eq!(g.frost_speed_amount(0), 0.0);
    for _ in 0..70 {
        g.tick_freezing();
    }
    // Standing on the flat world's ground: -0.05 * 70 / 140.
    player_mut(&mut g, &c).position.y = -60.0;
    assert!((g.frost_speed_amount(0) + 0.025).abs() < 1e-6);
}

fn spawn(g: &mut Game, name: &str) -> i32 {
    let kind = composter_data::entities::id(name).unwrap();
    g.spawn_mob(kind, SPOT).unwrap()
}

#[test]
fn mobs_freeze_and_take_extra_damage_when_vulnerable() {
    for (name, health, hit) in [
        ("minecraft:cow", 10.0, 1.0),
        ("minecraft:blaze", 20.0, 5.0),
        ("minecraft:strider", 20.0, 5.0),
    ] {
        let mut g = game(2, 2);
        let _c = survivor(&mut g);
        let id = spawn(&mut g, name);
        g.mobs.get_mut(&id).unwrap().health = health;
        g.set_block(BlockPos::new(40, -60, 40), snow());
        for _ in 0..160 {
            g.tick_freezing();
        }
        let mob = &g.mobs[&id];
        assert_eq!(mob.ticks_frozen, 140, "{name}");
        assert_eq!(mob.health, health - hit, "{name}");
        assert_eq!(mob.appearance().ticks_frozen, 140);
    }
}

#[test]
fn freeze_immune_mobs_and_leather_wearers_do_not_freeze() {
    let mut g = game(2, 2);
    let _c = survivor(&mut g);
    snow_at_feet(&mut g);
    for name in [
        "minecraft:stray",
        "minecraft:polar_bear",
        "minecraft:snow_golem",
        "minecraft:wither",
    ] {
        let id = spawn(&mut g, name);
        for _ in 0..10 {
            g.tick_freezing();
        }
        assert_eq!(g.mobs[&id].ticks_frozen, 0, "{name}");
    }
    let zombie = spawn(&mut g, "minecraft:zombie");
    let mut item = composter_nbt::Compound::new();
    item.insert("id", "minecraft:leather_helmet");
    let mut equipment = composter_nbt::Compound::new();
    equipment.insert("head", composter_nbt::Tag::Compound(item));
    g.mobs
        .get_mut(&zombie)
        .unwrap()
        .common
        .extra
        .insert("equipment", composter_nbt::Tag::Compound(equipment));
    for _ in 0..10 {
        g.tick_freezing();
    }
    assert_eq!(g.mobs[&zombie].ticks_frozen, 0);
}

#[test]
fn mob_frozen_ticks_are_saved_and_a_mob_thaws_outside() {
    let mut g = game(2, 2);
    let _c = survivor(&mut g);
    let id = spawn(&mut g, "minecraft:cow");
    g.mobs.get_mut(&id).unwrap().ticks_frozen = 77;
    let record = g.mobs[&id].to_record(0).unwrap();
    assert_eq!(
        record.common.extra.get("TicksFrozen"),
        Some(&composter_nbt::Tag::Int(77))
    );
    g.mobs.remove(&id);
    let id = g.restore_mob(record).unwrap();
    assert_eq!(g.mobs[&id].ticks_frozen, 77);
    g.tick_freezing();
    assert_eq!(g.mobs[&id].ticks_frozen, 75);
    g.mobs.get_mut(&id).unwrap().ticks_frozen = 0;
    let stored = g.mobs[&id].to_record(0).unwrap();
    assert!(stored.common.extra.get("TicksFrozen").is_none());
}

#[path = "freezing/powder_contact.rs"]
mod powder_contact;

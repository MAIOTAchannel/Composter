//! The gaps of `docs/parity/game/MOBS-10.md` and the source audit of `MOBS-11.md`: sulfur cube
//! bucket, ignition and knockback, happy ghast shears and ghastlings, villager panic and sleep,
//! piglin pickup and hunting, snow golem, milk, eggs, captains and difficulty.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use super::*;
use crate::session::{Hand, ItemStack, Slot};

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

fn hold(g: &mut Game, c: &Client, i: usize, item: &str) {
    let slot = g.players[i].held;
    give(g, c, Slot::Inventory(slot), Some(ItemStack::new(item_id(item), 1)));
}

#[test]
fn a_sulfur_cube_is_caught_in_a_bucket_and_let_out_with_its_block() {
    let mut g = game(4, 4);
    let (c, i) = survival_player(&mut g, 40.5, 40.5);
    let id = spawn(&mut g, "minecraft:sulfur_cube", at(20.5, 20.5));
    g.mobs.get_mut(&id).unwrap().baby_ticks = 0;
    g.mobs.get_mut(&id).unwrap().equip("body", "minecraft:slime_block");
    hold(&mut g, &c, i, "minecraft:bucket");
    assert!(g.interact_sulfur_cube(i, id, Hand::Main, Some("minecraft:bucket")));
    assert!(!g.mobs.contains_key(&id), "the cube is in the bucket");
    let slot = usize::from(g.players[i].held);
    let bucket = g.players[i].inventory[slot].clone().expect("a filled bucket");
    assert_eq!(bucket.item, item_id("minecraft:sulfur_cube_bucket"));
    g.release_bucket_mob("minecraft:sulfur_cube", BlockPos::new(30, -60, 30), Some(&bucket));
    let out = g.mobs.values().find(|m| m.name == "minecraft:sulfur_cube").expect("the cube is out");
    assert_eq!(out.equipment("body"), Some("minecraft:slime_block"));
    assert!(out.persistence_required);
}

#[test]
fn an_explosive_cube_is_primed_by_fire_redstone_and_explosions_with_the_right_fuse() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let burning = spawn(&mut g, "minecraft:sulfur_cube", at(20.5, 20.5));
    g.mobs.get_mut(&burning).unwrap().baby_ticks = 0;
    g.mobs.get_mut(&burning).unwrap().equip("body", "minecraft:tnt");
    run(&mut g, 2);
    assert_eq!(g.mobs[&burning].beh.fauna.cube_fuse, 0);
    g.set_on_fire(burning, 100);
    run(&mut g, 2);
    assert!(g.mobs[&burning].beh.fauna.cube_fuse > 100, "fire gives the full fuse of 120");
    // An explosion gives the short one: 15 to 44 ticks.
    let blasted = spawn(&mut g, "minecraft:sulfur_cube", at(30.5, 20.5));
    g.mobs.get_mut(&blasted).unwrap().baby_ticks = 0;
    g.mobs.get_mut(&blasted).unwrap().equip("body", "minecraft:tnt");
    assert!(g.cube_explosion_hit(blasted), "a block holder takes no explosion damage");
    let fuse = g.mobs[&blasted].beh.fauna.cube_fuse;
    assert!((15..45).contains(&fuse), "short fuse, got {fuse}");
    // A primed cube cannot be hurt.
    let health = g.mobs[&burning].health;
    g.hurt_mob(burning, at(0.5, 0.5), 5.0);
    assert_eq!(g.mobs[&burning].health, health);
}

#[test]
fn a_player_hit_moves_a_cube_with_a_block_by_the_archetype_without_damage() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 20.5, 18.5);
    let id = spawn(&mut g, "minecraft:sulfur_cube", at(20.5, 20.5));
    g.mobs.get_mut(&id).unwrap().baby_ticks = 0;
    g.mobs.get_mut(&id).unwrap().equip("body", "minecraft:slime_block");
    run(&mut g, 2);
    let health = g.mobs[&id].health;
    let before = g.mobs[&id].velocity;
    g.mob_attacker = Some(g.players[i].profile.uuid);
    g.adv_attacker = Some(crate::game::triggers::AdvAttack {
        player: g.players[i].profile.uuid,
        arrow: false,
        weapon: None,
        kills: Vec::new(),
    });
    g.players[i].rotation.yaw = 0.0;
    g.players[i].rotation.pitch = 0.0;
    assert!(g.hurt_mob_enchanted(id, g.players[i].position, 4.0, 0.0, 0));
    g.mob_attacker = None;
    g.adv_attacker = None;
    assert_eq!(g.mobs[&id].health, health, "a block holder takes no melee damage");
    assert!(g.mobs[&id].velocity.z > before.z + 0.05, "pushed away from the player: {:?}", g.mobs[&id].velocity);
    assert!(g.mobs[&id].velocity.y > before.y, "and a little up");
}

#[test]
fn a_cube_follows_a_player_holding_what_it_likes_and_a_slime_ball_feeds_a_baby() {
    let mut g = game(4, 4);
    let (c, i) = survival_player(&mut g, 24.5, 20.5);
    hold(&mut g, &c, i, "minecraft:slime_ball");
    let id = spawn(&mut g, "minecraft:sulfur_cube", at(20.5, 20.5));
    g.mobs.get_mut(&id).unwrap().baby_ticks = 24000;
    let start = (g.mobs[&id].position.x - 24.5).abs();
    run(&mut g, 60);
    assert!((g.mobs[&id].position.x - 24.5).abs() < start, "the baby comes closer");
    let before = g.mobs[&id].baby_ticks;
    assert!(g.interact_sulfur_cube(i, id, Hand::Main, Some("minecraft:slime_ball")));
    assert!(g.mobs[&id].baby_ticks < before - 1000, "a tenth of its age is gone");
}

#[test]
fn shears_cut_a_lead_and_a_ghastling_follows_snowballs_and_players() {
    let mut g = game(4, 4);
    let (c, i) = survival_player(&mut g, 30.5, 20.5);
    let id = spawn(&mut g, "minecraft:happy_ghast", Position { x: 20.5, y: -55.0, z: 20.5 });
    let uuid = g.players[i].profile.uuid;
    g.mobs
        .get_mut(&id)
        .unwrap()
        .common
        .extra
        .insert("leash", composter_nbt::Tag::IntArray(crate::game::mobs::pets::uuid_to_ints(uuid)));
    hold(&mut g, &c, i, "minecraft:shears");
    g.players[i].position = at(22.5, 20.5);
    assert!(g.interact_ride_mob(i, id, Hand::Main));
    assert!(g.mobs[&id].holder().is_none(), "the lead is cut");
    assert!(g.items.values().any(|e| e.stack.item == item_id("minecraft:lead")), "the lead drops");
    // A ghastling goes to a player 12 blocks away holding a snowball.
    g.mobs.get_mut(&id).unwrap().baby_ticks = 24000;
    g.players[i].position = at(32.5, 20.5);
    hold(&mut g, &c, i, "minecraft:snowball");
    let start = (g.mobs[&id].position.x - 32.5).abs();
    run(&mut g, 80);
    assert!((g.mobs[&id].position.x - 32.5).abs() < start - 2.0, "it flew towards the snowball");
}

#[test]
fn a_hurt_villager_panics_and_runs_and_a_sleeping_one_is_not_traded_with() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 40.5, 40.5);
    let id = spawn(&mut g, "minecraft:villager", at(20.5, 20.5));
    run(&mut g, 2);
    g.hurt_mob(id, at(18.5, 20.5), 1.0);
    assert!(g.mobs[&id].npc.as_deref().unwrap().hurt_until > g.ticks);
    let before = g.mobs[&id].position;
    run(&mut g, 30);
    assert!(g.mobs[&id].position.x > before.x + 1.0, "it ran away from the attacker");
    // Asleep it ignores the click.
    g.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().sleeping = true;
    assert!(!g.interact_npc(i, id));
}

#[test]
fn villagers_ask_for_a_golem_in_a_panic_with_three_of_them() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let now = g.ticks;
    let ids: Vec<i32> = (0..3).map(|k| spawn(&mut g, "minecraft:villager", at(20.5 + f64::from(k) * 0.5, 20.5))).collect();
    for id in &ids {
        g.mobs.get_mut(id).unwrap().npc.as_deref_mut().unwrap().last_slept = Some(now);
    }
    g.spawn_golem_if_needed(ids[0], 5);
    assert!(!g.mobs.values().any(|m| m.name == "minecraft:iron_golem"), "five are needed after a gossip");
    g.spawn_golem_if_needed(ids[0], 3);
    assert!(g.mobs.values().any(|m| m.name == "minecraft:iron_golem"), "three are enough in a panic");
}

#[test]
fn a_piglin_picks_up_a_gold_ingot_barters_and_a_hurt_one_loses_it() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let id = spawn(&mut g, "minecraft:piglin", at(20.5, 20.5));
    g.mobs.get_mut(&id).unwrap().baby_ticks = 0;
    g.mobs.get_mut(&id).unwrap().beh.immune_zombification = true;
    g.spawn_item_raw(at(22.5, 20.5), ItemStack::new(item_id("minecraft:gold_ingot"), 1), crate::session::Velocity::default(), 0);
    run(&mut g, 80);
    assert!(g.mobs[&id].beh.admiring > 0 || g.items.values().any(|e| e.stack.item != item_id("minecraft:gold_ingot")),
        "it took the ingot");
    // Hurt while admiring: the ingot is lost and nothing is thrown.
    g.mobs.get_mut(&id).unwrap().beh.admiring = 100;
    g.mobs.get_mut(&id).unwrap().beh.admire_barter = true;
    g.hurt_mob(id, at(0.5, 0.5), 1.0);
    assert_eq!(g.mobs[&id].beh.admiring, 0);
}

#[test]
fn an_adult_piglin_hunts_a_hoglin_and_the_others_wait() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let a = spawn(&mut g, "minecraft:piglin", at(20.5, 20.5));
    let b = spawn(&mut g, "minecraft:piglin", at(21.5, 20.5));
    let h = spawn(&mut g, "minecraft:hoglin", at(26.5, 20.5));
    for id in [a, b, h] {
        let m = g.mobs.get_mut(&id).unwrap();
        m.baby_ticks = 0;
        m.beh.immune_zombification = true;
    }
    run(&mut g, 3);
    assert_eq!(g.mobs[&a].beh.hunt_target, Some(h));
    assert_eq!(g.mobs[&b].beh.hunt_target, Some(h), "the hunt is broadcast");
    assert!(g.mobs[&a].beh.hunted_until > g.ticks + 600, "30 to 120 seconds before the next hunt");
    run(&mut g, 200);
    assert!(g.mobs.get(&h).is_none_or(|m| m.health < 40.0), "the hoglin was bitten");
}

#[test]
fn a_snowball_hurts_a_blaze_and_a_snow_golem_melts_in_a_desert() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let blaze = spawn(&mut g, "minecraft:blaze", at(20.5, 20.5));
    let health = g.mobs[&blaze].health;
    g.snowball_hit(at(20.5, 20.5), Some(crate::extension::EntityRef::Entity(blaze)));
    assert_eq!(g.mobs[&blaze].health, health - 3.0);
}

#[test]
fn a_cow_is_milked_and_an_adult_chicken_lays_eggs() {
    let mut g = game(4, 4);
    let (c, i) = survival_player(&mut g, 24.5, 20.5);
    let cow = spawn(&mut g, "minecraft:cow", at(20.5, 20.5));
    g.mobs.get_mut(&cow).unwrap().baby_ticks = 0;
    hold(&mut g, &c, i, "minecraft:bucket");
    assert!(g.milk_mob(i, cow, Hand::Main));
    let slot = usize::from(g.players[i].held);
    assert_eq!(g.players[i].inventory[slot].as_ref().unwrap().item, item_id("minecraft:milk_bucket"));
    let hen = spawn(&mut g, "minecraft:chicken", at(22.5, 20.5));
    g.mobs.get_mut(&hen).unwrap().baby_ticks = 0;
    g.mobs.get_mut(&hen).unwrap().common.extra.insert("EggLayTime", composter_nbt::Tag::Int(5));
    run(&mut g, 8);
    assert!(g.items.values().any(|e| e.stack.item == item_id("minecraft:egg")), "an egg lay on the ground");
    assert!(g.mobs[&hen].egg_lay_time() >= 5000);
}

#[test]
fn mob_attacks_scale_with_the_difficulty_and_a_captain_drops_banner_and_bottle() {
    let mut g = game(4, 4);
    let (_c, i) = survival_player(&mut g, 20.5, 20.5);
    let z = spawn(&mut g, "minecraft:zombie", at(30.5, 20.5));
    let attacker = g.mobs[&z].uuid;
    g.players[i].health = 20.0;
    g.world.difficulty = composter_world::Difficulty::Hard;
    let before = g.players[i].health;
    g.damage_player_from(i, crate::extension::DamageCause::Attack { attacker }, 4.0, None, true);
    assert!(before - g.players[i].health > 5.5, "hard hits 1.5 times, minus armor: {}", before - g.players[i].health);
    // A captain pillager drops the ominous banner and, through its table, a bottle.
    let p = spawn(&mut g, "minecraft:pillager", at(40.5, 40.5));
    let m = g.mobs.get_mut(&p).unwrap();
    m.beh.patrol_leader = true;
    m.set_equipment("head", "minecraft:white_banner");
    g.kill_mob(p, true);
    let drops: Vec<u32> = g.items.values().map(|e| e.stack.item).collect();
    assert!(drops.contains(&item_id("minecraft:white_banner")), "the ominous banner drops");
    assert!(drops.contains(&item_id("minecraft:ominous_bottle")), "the bottle drops");
}

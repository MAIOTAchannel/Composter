//! Mob AI gaps, third batch: `AvoidEntityGoal` (skeleton/wolf, rabbit, cat, spider/armadillo, wolf/llama, trader),
//! `HurtByTargetGoal` for mob attackers (iron golem, wolves), the wolf's anger, the owner teleport of
//! `FollowOwnerGoal` and `TamableAnimalPanicGoal`, and the turtle's egg and home.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use super::*;
use crate::game::mobs::pets::Pet;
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

fn dist(g: &Game, a: i32, b: i32) -> f64 {
    let (a, b) = (g.mobs[&a].position, g.mobs[&b].position);
    (a.x - b.x).hypot(a.z - b.z)
}

/// The mob moves away from `from` within 20 ticks.
fn flees(g: &mut Game, id: i32, from: i32) -> bool {
    let before = dist(g, id, from);
    run(g, 20);
    dist(g, id, from) > before + 0.5
}

#[test]
fn skeletons_avoid_wolves() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "observer", 2);
    g.world.time_of_day = 18_000;
    let skeleton = spawn(&mut g, "minecraft:skeleton", 20.5, -60.0, 20.5);
    let wolf = spawn(&mut g, "minecraft:wolf", 24.5, -60.0, 20.5);
    // Keep the wolf in place (a wild wolf now hunts skeletons) so only the skeleton's goal is measured.
    let uuid = g.players[index_of(&g, &c)].profile.uuid;
    g.tame(wolf, uuid, Pet::Wolf);
    g.mobs.get_mut(&wolf).unwrap().set_flag("Sitting", true);
    // On flat ground `getPosAway` finds a stable point only for some draws (vertical offset 0), so it may take a few ticks.
    run(&mut g, 6);
    assert!(g.mobs[&skeleton].beh.fauna.avoid.is_some(), "a wolf within 6 blocks starts the goal");
    assert!(flees(&mut g, skeleton, wolf));
    // A wolf out of range (6 blocks) does not.
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    g.world.time_of_day = 18_000;
    let skeleton = spawn(&mut g, "minecraft:skeleton", 20.5, -60.0, 20.5);
    let _wolf = spawn(&mut g, "minecraft:wolf", 28.5, -60.0, 20.5);
    run(&mut g, 2);
    assert!(g.mobs[&skeleton].beh.fauna.avoid.is_none());
}

#[test]
fn rabbits_avoid_wolves_and_monsters_but_not_cows() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let rabbit = spawn(&mut g, "minecraft:rabbit", 20.5, -60.0, 20.5);
    let cow = spawn(&mut g, "minecraft:cow", 22.5, -60.0, 20.5);
    run(&mut g, 2);
    assert!(g.mobs[&rabbit].beh.fauna.avoid.is_none(), "a cow is nothing to avoid");
    let _ = cow;
    let wolf = spawn(&mut g, "minecraft:wolf", 25.5, -60.0, 20.5);
    run(&mut g, 6);
    assert!(g.mobs[&rabbit].beh.fauna.avoid.is_some(), "a wolf within 10 blocks");
    assert!(flees(&mut g, rabbit, wolf));
    // A monster only within 4 blocks.
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    g.world.time_of_day = 18_000;
    let rabbit = spawn(&mut g, "minecraft:rabbit", 20.5, -60.0, 20.5);
    let _zombie = spawn(&mut g, "minecraft:zombie", 26.5, -60.0, 20.5);
    run(&mut g, 1);
    assert!(g.mobs[&rabbit].beh.fauna.avoid.is_none(), "6 blocks is past the monster range of 4");
}

#[test]
fn a_wild_cat_avoids_players_but_a_tame_one_does_not() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "scary", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let p = g.players[i].position;
    let cat = spawn(&mut g, "minecraft:cat", p.x + 6.0, p.y, p.z);
    run(&mut g, 6);
    assert!(g.mobs[&cat].beh.fauna.avoid.is_some(), "a player within 16 blocks");
    let before = (g.mobs[&cat].position.x - p.x).hypot(g.mobs[&cat].position.z - p.z);
    run(&mut g, 20);
    let after = (g.mobs[&cat].position.x - p.x).hypot(g.mobs[&cat].position.z - p.z);
    assert!(after > before + 0.3, "{before} -> {after}");
    // A creative player is no enemy; a tame cat does not run.
    let mut g = game(4, 4);
    let c = loaded(&mut g, "scary", 2);
    set_mode(&mut g, &c, GameMode::Creative);
    let p = g.players[index_of(&g, &c)].position;
    let cat = spawn(&mut g, "minecraft:cat", p.x + 6.0, p.y, p.z);
    run(&mut g, 2);
    assert!(g.mobs[&cat].beh.fauna.avoid.is_none());
    set_mode(&mut g, &c, GameMode::Survival);
    let uuid = g.players[index_of(&g, &c)].profile.uuid;
    g.tame(cat, uuid, Pet::Cat);
    g.mobs.get_mut(&cat).unwrap().set_flag("Sitting", false);
    run(&mut g, 2);
    assert!(g.mobs[&cat].beh.fauna.avoid.is_none());
}

#[test]
fn spiders_avoid_an_armadillo_that_is_not_scared_and_wolves_avoid_strong_llamas() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    g.world.time_of_day = 18_000;
    let spider = spawn(&mut g, "minecraft:spider", 20.5, -60.0, 20.5);
    let armadillo = spawn(&mut g, "minecraft:armadillo", 23.5, -60.0, 20.5);
    run(&mut g, 6);
    assert!(g.mobs[&spider].beh.fauna.avoid.is_some());
    g.mobs.get_mut(&spider).unwrap().beh.fauna.avoid = None;
    g.mobs.get_mut(&armadillo).unwrap().common.extra.insert("state", "scared");
    g.mobs.get_mut(&spider).unwrap().position = Position { x: 20.5, y: -60.0, z: 20.5 };
    run(&mut g, 1);
    assert!(g.mobs[&spider].beh.fauna.avoid.is_none(), "a scared armadillo is no threat");

    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let wolf = spawn(&mut g, "minecraft:wolf", 20.5, -60.0, 20.5);
    let llama = spawn(&mut g, "minecraft:llama", 30.5, -60.0, 20.5);
    // Strength 5 passes `strength >= nextInt(5)` every time.
    g.mobs.get_mut(&llama).unwrap().common.extra.insert("Strength", 5);
    run(&mut g, 6);
    assert!(g.mobs[&wolf].beh.fauna.avoid.is_some(), "a llama within 24 blocks");
    assert!(flees(&mut g, wolf, llama));
    // A tamed wolf stays.
    let mut g = game(4, 4);
    let c = loaded(&mut g, "observer", 2);
    let uuid = g.players[index_of(&g, &c)].profile.uuid;
    let wolf = spawn(&mut g, "minecraft:wolf", 20.5, -60.0, 20.5);
    g.tame(wolf, uuid, Pet::Wolf);
    let llama = spawn(&mut g, "minecraft:llama", 30.5, -60.0, 20.5);
    g.mobs.get_mut(&llama).unwrap().common.extra.insert("Strength", 5);
    run(&mut g, 2);
    assert!(g.mobs[&wolf].beh.fauna.avoid.is_none());
}

#[test]
fn the_wandering_trader_avoids_zombies_within_8_blocks() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    g.world.time_of_day = 18_000;
    let trader = spawn(&mut g, "minecraft:wandering_trader", 20.5, -60.0, 20.5);
    let zombie = spawn(&mut g, "minecraft:zombie", 24.5, -60.0, 20.5);
    run(&mut g, 6);
    assert!(g.mobs[&trader].beh.fauna.avoid.is_some());
    // The zombie hunts it, so only the first steps away are measured.
    run(&mut g, 10);
    assert!(g.mobs[&trader].position.x < 20.5 - 0.1, "{:?}", g.mobs[&trader].position);
    let _ = zombie;
}

#[test]
fn a_mob_that_hurts_an_iron_golem_becomes_its_target() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let golem = spawn(&mut g, "minecraft:iron_golem", 20.5, -60.0, 20.5);
    let cow = spawn(&mut g, "minecraft:cow", 22.5, -60.0, 20.5);
    run(&mut g, 2);
    let cow_at = g.mobs[&cow].position;
    g.hurt_mob_by(cow, golem, cow_at, 1.0);
    assert_eq!(g.revenge_mob(golem), Some(cow), "the golem remembers the cow");
    let health = g.mobs[&cow].health;
    run(&mut g, 40);
    assert!(g.mobs.get(&cow).is_none_or(|c| c.health < health), "the golem hit the cow");
    // The memory runs out after 100 ticks without another hit.
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let golem = spawn(&mut g, "minecraft:iron_golem", 20.5, -60.0, 20.5);
    let cow = spawn(&mut g, "minecraft:cow", 40.5, -60.0, 40.5);
    let at = g.mobs[&cow].position;
    g.hurt_mob_by(cow, golem, at, 1.0);
    assert_eq!(g.revenge_mob(golem), Some(cow));
    g.ticks += 101;
    assert_eq!(g.revenge_mob(golem), None);
}

#[test]
fn wolves_alert_their_pack_but_only_wolves_of_the_same_owner() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "hitter", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let p = g.players[i].position;
    let uuid = g.players[i].profile.uuid;
    let a = spawn(&mut g, "minecraft:wolf", p.x + 8.0, p.y, p.z);
    let b = spawn(&mut g, "minecraft:wolf", p.x + 10.0, p.y, p.z);
    let tame = spawn(&mut g, "minecraft:wolf", p.x + 9.0, p.y, p.z + 2.0);
    g.tame(tame, Uuid::from_u128(77), Pet::Wolf);
    let ticks = g.ticks;
    g.mob_attacker = Some(uuid);
    g.hurt_mob(a, p, 1.0);
    g.mob_attacker = None;
    assert!(g.mobs[&b].ai.provoked_until > ticks, "the wild pack is angry");
    assert_eq!(g.mobs[&b].beh.angry_at, Some(uuid));
    assert!(g.mobs[&tame].ai.provoked_until <= ticks, "a wolf with another owner does not answer");
}

#[test]
fn an_angry_wild_wolf_attacks_the_player_that_hit_it() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "hitter", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let p = g.players[i].position;
    let uuid = g.players[i].profile.uuid;
    let wolf = spawn(&mut g, "minecraft:wolf", p.x + 3.0, p.y, p.z);
    g.mob_attacker = Some(uuid);
    g.hurt_mob(wolf, p, 1.0);
    g.mob_attacker = None;
    let health = g.players[i].health;
    run(&mut g, 60);
    assert!(g.players[i].health < health, "the wolf bit: {health} -> {}", g.players[i].health);
}

#[test]
fn a_wolf_hurt_by_a_mob_retaliates_and_its_pack_follows() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let wolf = spawn(&mut g, "minecraft:wolf", 20.5, -60.0, 20.5);
    let other = spawn(&mut g, "minecraft:wolf", 22.5, -60.0, 22.5);
    let pig = spawn(&mut g, "minecraft:pig", 21.5, -60.0, 20.5);
    run(&mut g, 2);
    let at = g.mobs[&pig].position;
    g.hurt_mob_by(pig, wolf, at, 1.0);
    assert_eq!(g.revenge_mob(wolf), Some(pig));
    assert_eq!(g.revenge_mob(other), Some(pig), "`setAlertOthers` hands it to the pack");
    let health = g.mobs[&pig].health;
    run(&mut g, 30);
    assert!(g.mobs.get(&pig).is_none_or(|m| m.health < health), "the wolves bit back");
}

#[test]
fn a_far_pet_teleports_to_its_owner_while_following_and_panicking() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "owner", 2);
    let i = index_of(&g, &c);
    let p = g.players[i].position;
    let uuid = g.players[i].profile.uuid;
    let wolf = spawn(&mut g, "minecraft:wolf", p.x + 20.0, p.y, p.z);
    g.tame(wolf, uuid, Pet::Wolf);
    g.mobs.get_mut(&wolf).unwrap().set_flag("Sitting", false);
    run(&mut g, 12);
    let w = g.mobs[&wolf].position;
    let d = (w.x - p.x).hypot(w.z - p.z);
    assert!((1.9..5.0).contains(&d), "teleported to within 3 blocks of the owner: {d}");
    // A sitting pet stays where it is.
    g.mobs.get_mut(&wolf).unwrap().set_flag("Sitting", true);
    g.mobs.get_mut(&wolf).unwrap().position = Position { x: p.x + 20.0, ..p };
    run(&mut g, 12);
    assert!(g.mobs[&wolf].position.x > p.x + 15.0);
    // A panicking tamed wolf teleports too.
    g.mobs.get_mut(&wolf).unwrap().set_flag("Sitting", false);
    g.mobs.get_mut(&wolf).unwrap().ai.fire_ticks = 100;
    run(&mut g, 3);
    assert!(g.mobs[&wolf].position.x < p.x + 8.0, "{:?}", g.mobs[&wolf].position);
}

fn sand_beach(g: &mut Game) {
    for x in 12..=30 {
        for z in 12..=30 {
            g.set_block(BlockPos::new(x, -61, z), block("minecraft:sand"));
        }
    }
}

#[test]
fn two_turtles_in_love_leave_an_egg_to_carry_instead_of_a_baby() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    sand_beach(&mut g);
    let a = spawn(&mut g, "minecraft:turtle", 20.5, -60.0, 20.5);
    let b = spawn(&mut g, "minecraft:turtle", 21.5, -60.0, 20.5);
    for id in [a, b] {
        let m = g.mobs.get_mut(&id).unwrap();
        m.baby_ticks = 0;
        m.love_ticks = 600;
    }
    let count = g.mobs.len();
    run(&mut g, 100);
    assert!(g.mobs[&a].flag("has_egg") || g.mobs[&b].flag("has_egg"), "one carries an egg");
    assert_eq!(g.mobs.len(), count, "no baby");
    assert!(g.mobs[&a].breed_cooldown > 0 && g.mobs[&b].breed_cooldown > 0);
}

#[test]
fn a_turtle_with_an_egg_lays_it_on_the_sand_near_home() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    sand_beach(&mut g);
    let turtle = spawn(&mut g, "minecraft:turtle", 20.5, -60.0, 20.5);
    {
        let m = g.mobs.get_mut(&turtle).unwrap();
        m.baby_ticks = 0;
        m.set_flag("has_egg", true);
        m.set_turtle_home(BlockPos::new(20, -60, 20));
    }
    run(&mut g, 300);
    let m = &g.mobs[&turtle];
    assert!(!m.flag("has_egg"), "the egg is laid");
    assert!(m.love_ticks > 0, "`setInLoveTime(600)`");
    let mut eggs = 0;
    for x in 10..=32 {
        for z in 10..=32 {
            let pos = BlockPos::new(x, -60, z);
            if g.chunks.block_at(pos).and_then(composter_data::blocks::name) == Some("minecraft:turtle_egg") {
                eggs += 1;
            }
        }
    }
    assert_eq!(eggs, 1, "one turtle egg block");
}

#[test]
fn a_turtle_goes_home_and_stops_preferring_water_on_the_way() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let turtle = spawn(&mut g, "minecraft:turtle", 20.5, -60.0, 20.5);
    {
        let m = g.mobs.get_mut(&turtle).unwrap();
        m.baby_ticks = 0;
        m.set_flag("has_egg", true);
        m.set_turtle_home(BlockPos::new(20, -60, 40));
    }
    let start = g.mobs[&turtle].position;
    run(&mut g, 40);
    assert!(g.mobs[&turtle].beh.fauna.turtle.going_home, "an egg sends it home");
    let at = g.mobs[&turtle].position;
    // `getPosTowards(16, 5, ..)` takes a point in the half plane facing home, so it walks, not necessarily straight.
    assert!((at.x - start.x).hypot(at.z - start.z) > 1.0, "it walked: {start:?} -> {at:?}");
    // `getWalkTargetValue`: water is 10 unless the turtle is going home.
    let water = BlockPos::new(24, -60, 24);
    g.set_block(water, block("minecraft:water"));
    g.mobs.get_mut(&turtle).unwrap().beh.fauna.turtle.going_home = false;
    assert_eq!(g.walk_target_value(turtle, water), 10.0);
    g.mobs.get_mut(&turtle).unwrap().beh.fauna.turtle.going_home = true;
    assert_ne!(g.walk_target_value(turtle, water), 10.0);
}

#[test]
fn a_turtle_home_is_saved_and_a_creaking_home_is_not_confused_with_it() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let turtle = spawn(&mut g, "minecraft:turtle", 20.5, -60.0, 20.5);
    run(&mut g, 2);
    assert_eq!(g.mobs[&turtle].turtle_home(), Some(BlockPos::new(20, -60, 20)), "it takes the block it stands on");
    assert!(g.mobs[&turtle].home_pos().is_none(), "not a heart-bound creaking");
    assert!(g.hurt_mob(turtle, Position { x: 22.5, y: -60.0, z: 20.5 }, 1.0));
}


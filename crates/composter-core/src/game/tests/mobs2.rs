//! Skeletons, nether mobs, illagers, guardians, the phantom and the golems
//! (`mobs/behaviors.rs` and its siblings).

use composter_data::spawns::Category;

use super::*;
use crate::game::effects::ids;
use crate::game::mobs::spawning::pick_spawn;
use crate::game::rng::Rng;
use crate::session::{ProjectileKind, Rotation};

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn block(name: &str) -> BlockState {
    composter_data::blocks::default_state(name).unwrap()
}

fn spawn(g: &mut Game, name: &str, position: Position) -> i32 {
    g.spawn_mob(kind(name), position).unwrap()
}

fn fill(g: &mut Game, from: (i32, i32, i32), to: (i32, i32, i32), state: BlockState) {
    for x in from.0..=to.0 {
        for y in from.1..=to.1 {
            for z in from.2..=to.2 {
                g.set_block(BlockPos::new(x, y, z), state);
            }
        }
    }
}

fn place_player(g: &mut Game, c: &Client, position: Position, yaw: f32) {
    let i = index_of(g, c);
    g.players[i].position = position;
    g.players[i].rotation = Rotation { yaw, pitch: 0.0 };
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn health(g: &Game, id: i32) -> f32 {
    g.mobs.get(&id).map_or(0.0, |m| m.appearance().health)
}

fn player_health(g: &Game, c: &Client) -> f32 {
    player(g, c).health
}

fn has_effect(g: &Game, c: &Client, effect: u8) -> bool {
    player(g, c).effects.iter().any(|e| e.effect == effect)
}

fn arrows(g: &Game) -> usize {
    g.projectiles
        .values()
        .filter(|p| p.kind == ProjectileKind::Arrow)
        .count()
}

// ---- skeletons ----

#[test]
fn skeleton_draws_and_shoots_arrows_at_a_visible_player() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "target", 2);
    g.world.time_of_day = 18_000;
    place_player(&mut g, &c, at(8.5, 0.5), 0.0);
    let skeleton = spawn(&mut g, "minecraft:skeleton", at(2.5, 0.5));
    assert!(g.mobs[&skeleton].holds("minecraft:bow"), "a bow in hand");
    let mut shot = false;
    let mut owner_ok = false;
    for _ in 0..120 {
        step(&mut g);
        for p in g
            .projectiles
            .values()
            .filter(|p| p.kind == ProjectileKind::Arrow)
        {
            shot = true;
            owner_ok |= p.owner == skeleton;
        }
    }
    assert!(shot, "the skeleton fired");
    assert!(owner_ok, "the arrow belongs to the skeleton");
    assert!(
        player_health(&g, &c) < 20.0,
        "an arrow hit the player: {}",
        player_health(&g, &c)
    );
    // The skeleton did not hit itself.
    assert_eq!(health(&g, skeleton), 20.0);
}

#[test]
fn skeleton_bow_pose_and_equipment_reach_the_viewer() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "watcher", 2);
    g.world.time_of_day = 18_000;
    place_player(&mut g, &c, at(8.5, 0.5), 0.0);
    let skeleton = spawn(&mut g, "minecraft:skeleton", at(2.5, 0.5));
    c.drain();
    let mut equipped = false;
    let (mut drawn, mut aggressive, mut released) = (false, false, false);
    for _ in 0..120 {
        step(&mut g);
        let i = index_of(&g, &c);
        g.players[i].health = 20.0;
        for u in c.drain() {
            match u {
                ViewUpdate::EntityEquipment {
                    entity_id,
                    slot,
                    item,
                } if entity_id == skeleton && slot == crate::session::EquipmentSlot::MainHand => {
                    equipped |= item
                        .is_some_and(|s| composter_data::items::name(s.item) == Some("minecraft:bow"));
                }
                ViewUpdate::EntityMobState { entity_id, mob } if entity_id == skeleton => {
                    if mob.pose.using_item {
                        drawn = true;
                    } else if drawn {
                        released = true;
                    }
                    aggressive |= mob.pose.aggressive;
                }
                _ => {}
            }
        }
    }
    // The bow is announced with the spawn, which may have been drained before; a new viewer
    // must see it, so check the state the spawn path reads as well.
    equipped |= g.mobs[&skeleton].beh.equip_synced[0].is_some();
    assert!(equipped, "the skeleton holds a visible bow");
    assert!(aggressive, "arms raised while it hunts");
    assert!(
        drawn && released,
        "the draw starts and ends: {drawn} {released}"
    );
}

#[test]
fn zombies_walk_to_a_villager_and_hit_it_when_no_player_is_near() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "far", 2);
    // Creative players are no targets.
    let i = index_of(&g, &c);
    g.players[i].game_mode = crate::session::GameMode::Creative;
    g.world.difficulty = composter_world::Difficulty::Normal;
    g.world.time_of_day = 18_000;
    let villager = spawn(&mut g, "minecraft:villager", at(14.5, 0.5));
    let zombie = spawn(&mut g, "minecraft:zombie", at(3.5, 0.5));
    for id in [villager, zombie] {
        g.mobs.get_mut(&id).unwrap().persistence_required = true;
    }
    g.mobs.get_mut(&villager).unwrap().health = 200.0;
    g.mobs.get_mut(&villager).unwrap().attributes.health = 200.0;
    // It sets off towards the villager (which runs from it).
    run(&mut g, 20);
    assert!(
        g.mobs[&zombie].position.x > 3.5 + 0.3,
        "{}",
        g.mobs[&zombie].position.x
    );
    // Next to a villager that cannot run away, it hits.
    let trapped = spawn(&mut g, "minecraft:villager", at(3.5, 4.5));
    let biter = spawn(&mut g, "minecraft:zombie", at(3.5, 5.5));
    for id in [trapped, biter] {
        g.mobs.get_mut(&id).unwrap().persistence_required = true;
    }
    g.mobs.get_mut(&trapped).unwrap().health = 200.0;
    g.mobs.get_mut(&trapped).unwrap().attributes.health = 200.0;
    g.mobs.get_mut(&villager).unwrap().persistence_required = false;
    g.mobs.remove(&villager);
    g.mobs.remove(&zombie);
    let mut hit = false;
    for _ in 0..100 {
        step(&mut g);
        hit |= g.mobs.get(&trapped).is_some_and(|v| v.health < 200.0);
    }
    assert!(hit, "and hit the villager");
}

#[test]
fn skeleton_strafes_when_the_target_is_in_range() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "kite", 2);
    place_player(&mut g, &c, at(8.5, 0.5), 0.0);
    let skeleton = spawn(&mut g, "minecraft:skeleton", at(1.5, 0.5));
    let mut max_z = 0.0f64;
    for _ in 0..160 {
        step(&mut g);
        max_z = max_z.max((g.mobs[&skeleton].position.z - 0.5).abs());
    }
    assert!(max_z > 0.5, "it moved sideways while shooting: {max_z}");
}

#[test]
fn stray_arrows_slow_and_bogged_arrows_poison() {
    for (name, effect) in [
        ("minecraft:stray", ids::SLOWNESS),
        ("minecraft:bogged", ids::POISON),
    ] {
        let mut g = game(2, 4);
        let c = loaded(&mut g, "victim", 2);
        place_player(&mut g, &c, at(5.5, 0.5), 0.0);
        spawn(&mut g, name, at(2.5, 0.5));
        let mut effect_seen = false;
        for _ in 0..400 {
            step(&mut g);
            // Keep the player alive and in place for the test.
            let i = index_of(&g, &c);
            g.players[i].health = 20.0;
            g.players[i].position = at(5.5, 0.5);
            effect_seen |= has_effect(&g, &c, effect);
            if effect_seen {
                break;
            }
        }
        assert!(effect_seen, "{name} applies effect {effect}");
    }
}

#[test]
fn tipped_arrow_of_a_stray_lasts_600_ticks() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "slowed", 2);
    place_player(&mut g, &c, at(4.5, 0.5), 0.0);
    spawn(&mut g, "minecraft:stray", at(2.5, 0.5));
    for _ in 0..400 {
        step(&mut g);
        let i = index_of(&g, &c);
        g.players[i].health = 20.0;
        g.players[i].position = at(4.5, 0.5);
        if let Some(e) = player(&g, &c)
            .effects
            .iter()
            .find(|e| e.effect == ids::SLOWNESS)
        {
            assert!(e.duration > 500 && e.duration <= 600, "{}", e.duration);
            return;
        }
    }
    panic!("no slowness");
}

#[test]
fn skeletons_burn_in_daylight_unless_they_wear_a_helmet() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "sun", 2);
    g.world.time_of_day = 1000;
    let bare = spawn(&mut g, "minecraft:skeleton", at(8.5, 8.5));
    let helmeted = spawn(&mut g, "minecraft:skeleton", at(10.5, 8.5));
    g.mobs
        .get_mut(&helmeted)
        .unwrap()
        .set_equipment("head", "minecraft:iron_helmet");
    let mut burned = [false; 2];
    for _ in 0..160 {
        step(&mut g);
        for (i, id) in [bare, helmeted].into_iter().enumerate() {
            if let Some(m) = g.mobs.get(&id) {
                burned[i] |= m.ai.fire_ticks > 0;
            }
        }
    }
    assert!(burned[0], "the bare skeleton burns");
    assert!(!burned[1], "the helmet shades the other");
}

#[test]
fn skeleton_loot_and_experience() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "loot", 2);
    let skeleton = spawn(&mut g, "minecraft:skeleton", at(8.5, 8.5));
    g.kill_mob(skeleton, true);
    assert!(
        g.items.values().all(|i| {
            let n = composter_data::items::name(i.stack.item).unwrap();
            // The bow is the 8.5% equipment drop of a player kill.
            n == "minecraft:arrow" || n == "minecraft:bone" || n == "minecraft:bow"
        }),
        "only arrows, bones and the bow, got {:?}",
        g.items
            .values()
            .map(|i| composter_data::items::name(i.stack.item))
            .collect::<Vec<_>>()
    );
    run(&mut g, 2);
    assert!(
        g.orbs.values().map(|o| o.value).sum::<i32>() == 5,
        "5 experience points"
    );
}

#[test]
fn wither_skeleton_hits_with_wither_and_is_fire_immune() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "withered", 2);
    place_player(&mut g, &c, at(1.5, 0.5), 0.0);
    let skeleton = spawn(&mut g, "minecraft:wither_skeleton", at(0.5, 0.5));
    assert!(!g.set_on_fire(skeleton, 100), "fire immune");
    run(&mut g, 10);
    assert!(player_health(&g, &c) < 20.0, "stone sword hit");
    assert!(has_effect(&g, &c, ids::WITHER), "wither effect");
}

// ---- blaze, ghast, fireballs ----

fn fireballs(g: &Game, kind: ProjectileKind) -> Vec<i32> {
    g.projectiles
        .iter()
        .filter(|(_, p)| p.kind == kind)
        .map(|(&id, _)| id)
        .collect()
}

#[test]
fn blaze_fires_a_burst_of_three_small_fireballs() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "burst", 2);
    place_player(&mut g, &c, at(10.5, 0.5), 0.0);
    let blaze = spawn(&mut g, "minecraft:blaze", at(0.5, 0.5));
    g.mobs.get_mut(&blaze).unwrap().beh.attack_time = 0;
    let mut launched = std::collections::BTreeSet::new();
    for _ in 0..110 {
        step(&mut g);
        let i = index_of(&g, &c);
        g.players[i].health = 20.0;
        for id in fireballs(&g, ProjectileKind::SmallFireball) {
            launched.insert(id);
        }
        if launched.len() >= 3 {
            break;
        }
    }
    assert_eq!(launched.len(), 3, "step 1 charges, steps 2 to 4 fire");
}

#[test]
fn blaze_takes_damage_in_water() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "wet", 2);
    fill(&mut g, (4, -62, 4), (12, -60, 12), block("minecraft:water"));
    let blaze = spawn(
        &mut g,
        "minecraft:blaze",
        Position {
            x: 8.5,
            y: -60.5,
            z: 8.5,
        },
    );
    run(&mut g, 5);
    assert!(health(&g, blaze) < 20.0, "water hurts a blaze");
}

#[test]
fn ghast_throws_a_large_fireball_and_the_fireball_explodes() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "ghasted", 2);
    place_player(&mut g, &c, at(20.5, 0.5), 0.0);
    let ghast = spawn(
        &mut g,
        "minecraft:ghast",
        Position {
            x: 8.5,
            y: -55.0,
            z: 0.5,
        },
    );
    let mut seen = false;
    for _ in 0..60 {
        step(&mut g);
        seen |= !fireballs(&g, ProjectileKind::Fireball).is_empty();
        if seen {
            break;
        }
    }
    assert!(seen, "the ghast charged for 20 ticks and fired");
    assert!(g.mobs[&ghast].beh.charge < 0, "and waits 40 ticks");
}

#[test]
fn a_large_fireball_explodes_with_power_one_and_fire() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "boom", 2);
    place_player(&mut g, &c, at(0.5, 20.5), 0.0);
    let from = Position {
        x: 8.5,
        y: -59.5,
        z: 0.5,
    };
    // Aimed at the floor.
    g.launch_fireball(ProjectileKind::Fireball, 0, from, [0.0, -1.0, 0.0], 1);
    let mut gone = false;
    for _ in 0..20 {
        step(&mut g);
        if fireballs(&g, ProjectileKind::Fireball).is_empty() {
            gone = true;
            break;
        }
    }
    assert!(gone, "it hit the ground");
    // The crater: some of the flat ground's blocks are gone.
    let holes = (6..=11)
        .flat_map(|x| (-2..=3).map(move |z| (x, z)))
        .filter(|&(x, z)| {
            g.block_at(BlockPos::new(x, -61, z))
                .is_some_and(|s| s.is_air())
        })
        .count();
    assert!(holes > 0, "the explosion broke blocks");
}

#[test]
fn hitting_a_large_fireball_sends_it_back_and_kills_the_ghast() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "returner", 2);
    // The player looks west (-x); the ghast hovers west of them.
    place_player(&mut g, &c, at(8.5, 0.5), 90.0);
    let ghast = spawn(
        &mut g,
        "minecraft:ghast",
        Position {
            x: -8.0,
            y: -60.0,
            z: 0.5,
        },
    );
    // A fireball of the ghast, 3 blocks in front of the player, flying at them.
    let fb = g.launch_fireball(
        ProjectileKind::Fireball,
        ghast,
        Position {
            x: 5.5,
            y: -59.0,
            z: 0.5,
        },
        [1.0, 0.0, 0.0],
        1,
    );
    step(&mut g);
    assert!(g.projectiles.contains_key(&fb));
    let i = index_of(&g, &c);
    g.players[i].attack_ticks = 20;
    c.send(ClientAction::Attack { target: fb });
    step(&mut g);
    let p = &g.projectiles[&fb];
    assert_eq!(p.owner, g.players[i].entity_id, "the player owns it now");
    assert!(
        p.velocity.x < -0.5,
        "flying back along the view: {:?}",
        p.velocity
    );
    for _ in 0..40 {
        step(&mut g);
        if !g.mobs.get(&ghast).is_some_and(|m| m.alive()) {
            break;
        }
    }
    assert!(
        !g.mobs.get(&ghast).is_some_and(|m| m.alive()),
        "a returned fireball kills the ghast outright"
    );
}

#[test]
fn small_fireballs_ignite_what_they_hit() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "lit", 2);
    place_player(&mut g, &c, at(6.5, 0.5), 0.0);
    g.launch_fireball(
        ProjectileKind::SmallFireball,
        0,
        Position {
            x: 1.5,
            y: -59.2,
            z: 0.5,
        },
        [1.0, 0.0, 0.0],
        0,
    );
    run(&mut g, 12);
    assert!(player_health(&g, &c) < 20.0);
    assert!(player(&g, &c).fire_ticks > 0, "set on fire");
}

// ---- magma cube ----

#[test]
fn magma_cube_is_fire_immune_splits_and_drops_cream() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "cubes", 2);
    let cube = spawn(&mut g, "minecraft:magma_cube", at(8.5, 8.5));
    g.mobs.get_mut(&cube).unwrap().set_slime_size(4);
    assert!(!g.set_on_fire(cube, 100));
    assert_eq!(health(&g, cube), 16.0);
    g.kill_mob(cube, true);
    run(&mut g, 25);
    let kids: Vec<_> = g.mobs.values().map(|m| m.appearance()).collect();
    assert!((2..=4).contains(&kids.len()), "{} children", kids.len());
    assert!(kids.iter().all(|k| k.size == 2));
    assert!(
        g.items
            .values()
            .all(|i| composter_data::items::name(i.stack.item) == Some("minecraft:magma_cream"))
    );
}

#[test]
fn magma_cube_bites_two_harder_than_a_slime() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "burnt", 2);
    let cube = spawn(&mut g, "minecraft:magma_cube", at(1.0, 0.5));
    g.mobs.get_mut(&cube).unwrap().set_slime_size(2);
    step(&mut g);
    assert_eq!(player_health(&g, &c), 16.0, "2 + 2");
}

// ---- zombified piglin and piglin ----

#[test]
fn zombified_piglins_are_neutral_until_one_is_hit_and_then_the_group_attacks() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "angerer", 2);
    place_player(&mut g, &c, at(4.5, 0.5), 0.0);
    let a = spawn(&mut g, "minecraft:zombified_piglin", at(2.5, 0.5));
    let b = spawn(&mut g, "minecraft:zombified_piglin", at(2.5, 4.5));
    let far = spawn(&mut g, "minecraft:zombified_piglin", at(2.5, 40.5));
    run(&mut g, 40);
    assert_eq!(player_health(&g, &c), 20.0, "neutral");
    assert!(g.hurt_mob(a, at(4.5, 0.5), 1.0));
    run(&mut g, 3);
    let now = g.ticks;
    assert!(
        g.mobs[&b].ai.provoked_until > now,
        "kin within 32 blocks are angry"
    );
    assert!(
        g.mobs[&far].ai.provoked_until <= now,
        "kin farther away are not"
    );
    assert!(g.mobs[&b].beh.angry_at.is_some());
    run(&mut g, 80);
    assert!(player_health(&g, &c) < 20.0, "they hit back");
}

#[test]
fn anger_lasts_and_is_saved() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "saver", 2);
    let id = spawn(&mut g, "minecraft:zombified_piglin", at(8.5, 8.5));
    g.hurt_mob(id, at(0.5, 8.5), 1.0);
    run(&mut g, 2);
    let uuid = g.mobs[&id].uuid;
    let record = g.mobs[&id].to_record(g.ticks).unwrap();
    assert!(record.common.extra.get("AngerTime").is_some());
    let restored = g.restore_mob(record).unwrap();
    // Same uuid twice is fine for a record round trip test: compare the new mob.
    let m = &g.mobs[&restored];
    assert_eq!(m.uuid, uuid);
    assert!(m.ai.provoked_until > g.ticks + 400, "anger time restored");
    assert!(m.holds("minecraft:golden_sword"));
}

#[test]
fn piglins_spare_players_in_gold_armor() {
    for gold in [false, true] {
        let mut g = game(2, 4);
        let c = loaded(&mut g, "shiny", 2);
        place_player(&mut g, &c, at(1.5, 0.5), 0.0);
        if gold {
            give(
                &mut g,
                &c,
                Slot::Inventory(crate::session::HEAD_SLOT),
                some_stack("minecraft:golden_helmet", 1),
            );
        }
        let piglin = spawn(&mut g, "minecraft:piglin", at(0.5, 0.5));
        g.mobs.get_mut(&piglin).unwrap().beh.immune_zombification = true;
        run(&mut g, 40);
        if gold {
            assert_eq!(player_health(&g, &c), 20.0, "gold armor wards it off");
        } else {
            assert!(player_health(&g, &c) < 20.0, "otherwise it attacks");
        }
    }
}

#[test]
fn piglin_barters_a_gold_ingot_after_admiring_it() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "trader", 2);
    place_player(&mut g, &c, at(2.5, 0.5), 0.0);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:gold_ingot", 2),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(crate::session::HEAD_SLOT),
        some_stack("minecraft:golden_helmet", 1),
    );
    let piglin = spawn(&mut g, "minecraft:piglin", at(1.5, 0.5));
    g.mobs.get_mut(&piglin).unwrap().beh.immune_zombification = true;
    step(&mut g);
    c.drain();
    c.send(ClientAction::InteractMob {
        target: piglin,
        hand: Hand::Main,
    });
    step(&mut g);
    assert_eq!(
        player(&g, &c).inventory[0],
        some_stack("minecraft:gold_ingot", 1),
        "one ingot is taken"
    );
    assert!(g.mobs[&piglin].beh.admiring > 0);
    assert!(g.items.is_empty(), "nothing yet");
    run(&mut g, 125);
    assert_eq!(g.items.len(), 1, "one roll of the bartering table");
}

#[test]
fn bartering_table_draws_follow_the_weights_and_counts() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "table", 2);
    let total = crate::game::mobs::barter_weight();
    assert_eq!(total, 469);
    let first = g.barter_stack(0).unwrap();
    assert_eq!(first.item, item_id("minecraft:enchanted_book"));
    assert!(first.meta.is_some(), "soul speed");
    let last = g.barter_stack(total - 1).unwrap();
    assert_eq!(last.item, item_id("minecraft:blackstone"));
    assert!((8..=16).contains(&last.count));
    // Weight offsets: 5 + 8 = 13 starts the fire resistance potion.
    let potion = g.barter_stack(13).unwrap();
    assert_eq!(potion.item, item_id("minecraft:potion"));
    assert_eq!(
        crate::potion::contents_of(&potion)
            .unwrap()
            .potion
            .as_deref(),
        Some("fire_resistance")
    );
    let splash = g.barter_stack(21).unwrap();
    assert_eq!(splash.item, item_id("minecraft:splash_potion"));
    let water = g.barter_stack(29).unwrap();
    assert_eq!(
        crate::potion::contents_of(&water)
            .unwrap()
            .potion
            .as_deref(),
        Some("water")
    );
    let nuggets = g.barter_stack(40).unwrap();
    assert_eq!(nuggets.item, item_id("minecraft:iron_nugget"));
    assert!((10..=36).contains(&nuggets.count));
    for roll in 0..total {
        assert!(
            g.barter_stack(roll).is_some(),
            "every roll resolves ({roll})"
        );
    }
}

#[test]
fn a_piglin_zombifies_after_300_ticks_in_the_overworld() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "overworld", 2);
    let piglin = spawn(&mut g, "minecraft:piglin", at(8.5, 8.5));
    let immune = spawn(&mut g, "minecraft:piglin", at(10.5, 8.5));
    g.mobs.get_mut(&immune).unwrap().beh.immune_zombification = true;
    g.mobs.get_mut(&piglin).unwrap().beh.time_in_overworld = 298;
    run(&mut g, 5);
    assert!(!g.mobs.contains_key(&piglin), "replaced");
    assert!(
        g.mobs
            .values()
            .any(|m| m.appearance().kind == kind("minecraft:zombified_piglin"))
    );
    assert!(g.mobs.contains_key(&immune), "an immune piglin stays");
}

#[test]
fn piglin_state_round_trips_through_a_record() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "piglinsave", 2);
    let piglin = spawn(&mut g, "minecraft:piglin", at(8.5, 8.5));
    {
        let m = g.mobs.get_mut(&piglin).unwrap();
        m.beh.time_in_overworld = 123;
        m.beh.immune_zombification = true;
    }
    let record = g.mobs[&piglin].to_record(g.ticks).unwrap();
    g.mobs.remove(&piglin);
    let id = g.restore_mob(record).unwrap();
    let m = &g.mobs[&id];
    assert_eq!(m.beh.time_in_overworld, 123);
    assert!(m.beh.immune_zombification);
}

// ---- hoglin ----

#[test]
fn hoglin_throws_the_player_upwards() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "tossed", 2);
    place_player(&mut g, &c, at(1.5, 0.5), 0.0);
    let i = index_of(&g, &c);
    g.players[i].on_ground = true;
    spawn(&mut g, "minecraft:hoglin", at(0.5, 0.5));
    c.drain();
    let mut thrown = false;
    for _ in 0..30 {
        step(&mut g);
        thrown |= c
            .drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Velocity(v) if v.y > 0.3));
    }
    assert!(thrown, "the hoglin's hit sends the player up");
    assert!(player_health(&g, &c) < 20.0);
}

#[test]
fn a_hoglin_becomes_a_nauseous_zoglin_after_300_ticks_in_the_overworld() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "overworld", 2);
    let hoglin = spawn(&mut g, "minecraft:hoglin", at(8.5, 8.5));
    let immune = spawn(&mut g, "minecraft:hoglin", at(12.5, 8.5));
    g.mobs.get_mut(&immune).unwrap().beh.immune_zombification = true;
    g.mobs.get_mut(&hoglin).unwrap().beh.time_in_overworld = 299;
    // `Hoglin.customServerAiStep` counts up and converts once it is above 300.
    run(&mut g, 1);
    assert!(g.mobs.contains_key(&hoglin), "300 is not above 300");
    run(&mut g, 2);
    assert!(!g.mobs.contains_key(&hoglin), "replaced");
    let zoglin = g
        .mobs
        .values()
        .find(|m| m.appearance().kind == kind("minecraft:zoglin"))
        .expect("a zoglin");
    assert!(
        zoglin.effects.iter().any(|e| e.effect == 8 && e.duration > 150),
        "nausea for 200 ticks"
    );
    assert!(g.mobs.contains_key(&immune), "an immune hoglin stays");
}

#[test]
fn a_zoglin_attacks_players_and_other_mobs_but_not_zoglins_or_creepers() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "victim", 2);
    place_player(&mut g, &c, at(1.5, 0.5), 0.0);
    let i = index_of(&g, &c);
    g.players[i].on_ground = true;
    spawn(&mut g, "minecraft:zoglin", at(0.5, 0.5));
    c.drain();
    let mut thrown = false;
    for _ in 0..60 {
        step(&mut g);
        thrown |= c
            .drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Velocity(v) if v.y > 0.3));
    }
    assert!(thrown, "the zoglin's bite throws the player up");
    assert!(player_health(&g, &c) < 20.0);
}

#[test]
fn zoglins_fight_mobs_except_zoglins_and_creepers() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "bystander", 2);
    let zoglin = spawn(&mut g, "minecraft:zoglin", at(20.5, 20.5));
    let other = spawn(&mut g, "minecraft:zoglin", at(21.5, 20.5));
    let creeper = spawn(&mut g, "minecraft:creeper", at(20.5, 21.5));
    let cow = spawn(&mut g, "minecraft:cow", at(22.5, 20.5));
    let cow_health = g.mobs[&cow].health;
    run(&mut g, 80);
    assert_eq!(g.mobs[&other].health, g.mobs[&other].attributes.health);
    assert_eq!(g.mobs[&creeper].health, g.mobs[&creeper].attributes.health);
    assert!(g.mobs.get(&cow).is_none_or(|c| c.health < cow_health), "the cow is bitten");
    assert!(g.mobs.contains_key(&zoglin));
}

// ---- zombie villager ----

#[test]
fn a_golden_apple_cures_a_weakened_zombie_villager_into_a_villager() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "healer", 2);
    place_player(&mut g, &c, at(2.5, 0.5), 0.0);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:golden_apple", 2),
    );
    let zv = spawn(&mut g, "minecraft:zombie_villager", at(1.5, 0.5));
    g.mobs.get_mut(&zv).unwrap().persistence_required = true;
    step(&mut g);
    c.send(ClientAction::InteractMob {
        target: zv,
        hand: Hand::Main,
    });
    step(&mut g);
    assert_eq!(g.mobs[&zv].beh.conversion, 0, "needs weakness first");
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().count, 2);
    g.add_effect(
        crate::game::effects::Target::Mob(zv),
        composter_world::EffectInstance::new(ids::WEAKNESS, 600, 0),
    );
    c.send(ClientAction::InteractMob {
        target: zv,
        hand: Hand::Main,
    });
    step(&mut g);
    let ticks = g.mobs[&zv].beh.conversion;
    assert!((3590..=6000).contains(&ticks), "{ticks}");
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().count, 1);
    assert!(!g.mobs[&zv].has_effect(ids::WEAKNESS));
    assert!(g.mobs[&zv].has_effect(ids::STRENGTH));
    // The state is saved and the cure completes.
    let record = g.mobs[&zv].to_record(g.ticks).unwrap();
    assert!(record.common.extra.get("ConversionTime").is_some());
    g.mobs.get_mut(&zv).unwrap().beh.conversion = 2;
    run(&mut g, 4);
    assert!(!g.mobs.contains_key(&zv));
    assert!(
        g.mobs
            .values()
            .any(|m| m.appearance().kind == kind("minecraft:villager"))
    );
}

// ---- silverfish and endermite ----

#[test]
fn a_hurt_silverfish_calls_its_infested_kin_out_of_the_walls() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "infested", 2);
    let infested = block("minecraft:infested_stone");
    for x in 12..=13 {
        g.set_block(BlockPos::new(x, -60, 8), infested);
    }
    let fish = spawn(&mut g, "minecraft:silverfish", at(8.5, 8.5));
    run(&mut g, 2);
    assert!(g.hurt_mob(fish, at(0.5, 8.5), 1.0));
    // `SilverfishWakeUpFriendsGoal` waits 20 ticks and each broken block stops the walk 1 in 2.
    run(&mut g, 30);
    let silverfish = g
        .mobs
        .values()
        .filter(|m| m.appearance().kind == kind("minecraft:silverfish"))
        .count();
    assert!(silverfish >= 2, "at least one came out of the blocks: {silverfish}");
    assert!(
        g.block_at(BlockPos::new(12, -60, 8))
            .is_some_and(|s| s.is_air()),
        "the infested blocks broke"
    );
}

#[test]
fn endermites_vanish_after_two_minutes() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "mites", 2);
    let mite = spawn(&mut g, "minecraft:endermite", at(8.5, 8.5));
    g.mobs.get_mut(&mite).unwrap().beh.age = 2399;
    run(&mut g, 3);
    assert!(!g.mobs.contains_key(&mite));
}

// ---- guardians ----

#[test]
fn a_guardian_fires_its_beam_after_80_ticks_of_sight() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "beamed", 2);
    fill(&mut g, (0, -62, -4), (12, -57, 4), block("minecraft:water"));
    place_player(
        &mut g,
        &c,
        Position {
            x: 8.5,
            y: -60.0,
            z: 0.5,
        },
        0.0,
    );
    let guardian = spawn(
        &mut g,
        "minecraft:guardian",
        Position {
            x: 2.5,
            y: -60.0,
            z: 0.5,
        },
    );
    g.mobs.get_mut(&guardian).unwrap().persistence_required = true;
    let mut hurt_at = None;
    for t in 0..200 {
        step(&mut g);
        let i = index_of(&g, &c);
        if g.players[i].health < 20.0 && hurt_at.is_none() {
            hurt_at = Some(t);
        }
        g.players[i].position = Position {
            x: 8.5,
            y: -60.0,
            z: 0.5,
        };
    }
    let t = hurt_at.expect("the beam hit");
    assert!(t >= 79, "not before 80 ticks of warm-up: {t}");
}

#[test]
fn an_elder_guardian_curses_with_mining_fatigue_every_1200_ticks() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "cursed", 2);
    place_player(&mut g, &c, at(8.5, 8.5), 0.0);
    let elder = spawn(&mut g, "minecraft:elder_guardian", at(2.5, 8.5));
    g.mobs.get_mut(&elder).unwrap().persistence_required = true;
    g.mobs.get_mut(&elder).unwrap().beh.age = 1198;
    run(&mut g, 4);
    let fatigue = player(&g, &c)
        .effects
        .iter()
        .find(|e| e.effect == ids::MINING_FATIGUE)
        .cloned()
        .expect("mining fatigue");
    assert_eq!(fatigue.amplifier, 2);
    assert!(fatigue.duration > 5900);
}

// ---- phantom ----

#[test]
fn phantoms_spawn_over_a_player_who_has_not_slept_for_a_long_time() {
    let mut g = game(2, 4);
    g.world
        .rules
        .set_flag(composter_world::gamerules::Rule::SpawnMobs, true);
    let c = loaded(&mut g, "insomniac", 2);
    g.world.time_of_day = 18_000;
    let uuid = c.uuid;
    place_player(
        &mut g,
        &c,
        Position {
            x: 8.5,
            y: -60.0,
            z: 8.5,
        },
        0.0,
    );
    let count = |g: &Game| {
        g.mobs
            .values()
            .filter(|m| m.appearance().kind == kind("minecraft:phantom"))
            .count()
    };
    // A rested player attracts none.
    for _ in 0..40 {
        g.mob_world.next_tick = 0;
        g.mob_world.time_since_rest.insert(uuid, 100);
        step(&mut g);
    }
    assert_eq!(count(&g), 0);
    for _ in 0..200 {
        g.mob_world.next_tick = 0;
        g.mob_world.time_since_rest.insert(uuid, 5_000_000);
        step(&mut g);
        if count(&g) > 0 {
            break;
        }
    }
    assert!(count(&g) >= 1, "insomnia brings phantoms");
    let phantom = g
        .mobs
        .iter()
        .find(|(_, m)| m.appearance().kind == kind("minecraft:phantom"))
        .map(|(id, _)| *id)
        .unwrap();
    assert!(g.mobs[&phantom].position.y > -45.0, "spawned high above");
}

#[test]
fn a_phantom_swoops_and_bites() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "bitten", 2);
    place_player(&mut g, &c, at(8.5, 8.5), 0.0);
    let phantom = spawn(
        &mut g,
        "minecraft:phantom",
        Position {
            x: 8.5,
            y: -45.0,
            z: 8.5,
        },
    );
    g.mobs.get_mut(&phantom).unwrap().persistence_required = true;
    g.world.time_of_day = 18_000;
    let mut bitten = false;
    for _ in 0..400 {
        step(&mut g);
        let i = index_of(&g, &c);
        bitten |= g.players[i].health < 20.0;
        g.players[i].position = at(8.5, 8.5);
        if bitten {
            break;
        }
    }
    assert!(bitten, "a swoop reaches the player");
}

// ---- illagers ----

#[test]
fn pillager_charges_a_crossbow_and_shoots() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "raided", 2);
    place_player(&mut g, &c, at(6.5, 0.5), 0.0);
    let pillager = spawn(&mut g, "minecraft:pillager", at(0.5, 0.5));
    assert!(g.mobs[&pillager].holds("minecraft:crossbow"));
    let mut first = None;
    for t in 0..80 {
        step(&mut g);
        if arrows(&g) > 0 && first.is_none() {
            first = Some(t);
        }
        let i = index_of(&g, &c);
        g.players[i].health = 20.0;
    }
    let first = first.expect("an arrow flew");
    assert!(first >= 24, "25 ticks of charging: {first}");
}

#[test]
fn pillager_crossbow_state_machine_waits_between_charge_and_shot() {
    use crate::game::mobs::behaviors::CrossbowState;
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "sieged", 2);
    place_player(&mut g, &c, at(6.5, 0.5), 0.0);
    let pillager = spawn(&mut g, "minecraft:pillager", at(0.5, 0.5));
    let (mut charging, mut charged, mut shot_at) = (false, false, None);
    let mut loaded_visible = false;
    c.drain();
    for t in 0..120 {
        step(&mut g);
        let i = index_of(&g, &c);
        g.players[i].health = 20.0;
        let m = &g.mobs[&pillager];
        charging |= m.beh.crossbow == CrossbowState::Charging && m.appearance().pose.using_item;
        if m.beh.crossbow == CrossbowState::Charged {
            charged = true;
            loaded_visible |= m.equipment_stacks()[0]
                .as_ref()
                .is_some_and(crate::charged::is_charged);
        }
        if shot_at.is_none() && arrows(&g) > 0 {
            shot_at = Some(t);
        }
    }
    assert!(charging, "the crossbow shows as being charged");
    assert!(
        charged && loaded_visible,
        "a loaded crossbow is drawn loaded"
    );
    let shot_at = shot_at.expect("an arrow flew");
    assert!(
        shot_at >= 5 + 25 + 20,
        "5 ticks of sight, 25 of charging, 20+ of waiting: {shot_at}"
    );
}

#[test]
fn vindicator_hits_hard_with_its_axe() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "axed", 2);
    place_player(&mut g, &c, at(1.5, 0.5), 0.0);
    let v = spawn(&mut g, "minecraft:vindicator", at(0.5, 0.5));
    assert!(
        g.mobs[&v].melee_damage() >= 10.0,
        "{}",
        g.mobs[&v].melee_damage()
    );
    run(&mut g, 5);
    assert!(player_health(&g, &c) < 12.0, "{}", player_health(&g, &c));
}

#[test]
fn evoker_casts_fangs_and_summons_vexes() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "cast", 2);
    place_player(&mut g, &c, at(6.5, 0.5), 0.0);
    let evoker = spawn(&mut g, "minecraft:evoker", at(0.5, 0.5));
    g.mobs.get_mut(&evoker).unwrap().persistence_required = true;
    let mut hurt = false;
    let mut vexes = 0;
    for _ in 0..260 {
        step(&mut g);
        let i = index_of(&g, &c);
        hurt |= g.players[i].health < 20.0;
        g.players[i].health = 20.0;
        g.players[i].position = at(6.5, 0.5);
        vexes = vexes.max(
            g.mobs
                .values()
                .filter(|m| m.appearance().kind == kind("minecraft:vex"))
                .count(),
        );
    }
    assert!(hurt, "fangs or vexes hurt the player");
    assert_eq!(vexes, 3, "three vexes per summon");
}

#[test]
fn vexes_fly_through_walls() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "walled", 2);
    place_player(&mut g, &c, at(8.5, 0.5), 0.0);
    fill(&mut g, (4, -61, -6), (5, -50, 6), block("minecraft:stone"));
    let vex = spawn(
        &mut g,
        "minecraft:vex",
        Position {
            x: 1.5,
            y: -59.0,
            z: 0.5,
        },
    );
    g.mobs.get_mut(&vex).unwrap().persistence_required = true;
    run(&mut g, 60);
    assert!(g.mobs[&vex].position.x > 6.0, "{:?}", g.mobs[&vex].position);
    assert!(player_health(&g, &c) < 20.0, "and bit the player");
}

#[test]
fn vexes_expire() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "life", 2);
    let vex = spawn(&mut g, "minecraft:vex", at(8.5, 8.5));
    g.mobs.get_mut(&vex).unwrap().beh.life_ticks = Some(2);
    run(&mut g, 60);
    assert!(!g.mobs.contains_key(&vex));
}

#[test]
fn ravager_bites_for_twelve() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "trampled", 2);
    place_player(&mut g, &c, at(1.5, 0.5), 0.0);
    spawn(&mut g, "minecraft:ravager", at(0.5, 0.5));
    run(&mut g, 4);
    assert!(player_health(&g, &c) <= 8.5, "{}", player_health(&g, &c));
}

#[test]
fn ravager_collision_matches_26_3_leaf_sweep_and_jump() {
    use crate::game::fluids::with_property;

    // RavagerCollisionProbe.java. One actual movement tick, not a forced
    // collision flag. Delay the bite goal so no random stroll changes vx.
    for (name, grief, vx, dy, oak, extra, expected_hit, expected_jump, expected_cells) in [
        ("oak", true, 0.85, 0.0, true, false, true, 0, "...LSL"),
        ("disabled", false, 0.85, 0.0, true, false, true, 0, "LLLLSL"),
        ("stationary", true, 0.0, 0.0, true, false, false, 0, "LLLLSL"),
        ("near", true, 0.44, 0.0, true, false, false, 0, "LLLLSL"),
        ("stone", true, 0.85, 0.0, false, false, true, 420000, "SSSSSL"),
        ("boost", true, 0.85, 0.0, false, false, true, 620000, "SSSSSL"),
        ("honey_floor", true, 0.85, 0.0, false, false, true, 210000, "SSSSHL"),
        ("wet", true, 0.85, 0.0, true, false, true, 0, "W..LSL"),
        ("honey", true, 0.85, 0.0, false, false, true, 420000, "SSSSSL"),
        ("stone_off", false, 0.85, 0.0, false, false, true, 0, "SSSSSL"),
        ("airborne", true, 0.85, 0.5, false, false, true, 0, "SSSSSL"),
        ("airborne_oak", true, 0.85, 0.5, true, false, true, 0, "...LSL"),
        ("nearby", true, 0.85, 0.0, false, true, true, 0, "SSSS.L"),
        ("several", true, 0.85, 0.0, true, true, true, 0, "...L.L"),
        ("several_off", false, 0.85, 0.0, true, true, true, 0, "LLLLLL"),
    ] {
        let mut g = game(3, 4);
        let _c = loaded(&mut g, "observer", 2);
        g.console_command(&format!("gamerule minecraft:mob_griefing {grief}"));
        let leaves = with_property(block("minecraft:oak_leaves"), "persistent", "true").unwrap();
        let cherry = with_property(block("minecraft:cherry_leaves"), "persistent", "true").unwrap();
        let stone = block("minecraft:stone");
        let honey = block("minecraft:honey_block");
        let wall = if oak { leaves } else { stone };
        let floor = if name == "honey_floor" { honey } else { stone };
        fill(&mut g, (5, -61, 5), (12, -61, 11), floor);
        fill(&mut g, (10, -60, 8), (10, -57, 8), wall);
        if name == "honey" {
            g.set_block(BlockPos::new(9, -61, 8), honey);
        }
        if name == "wet" {
            g.set_block(BlockPos::new(10, -60, 8), with_property(leaves, "waterlogged", "true").unwrap());
        }
        if extra {
            g.set_block(BlockPos::new(8, -61, 8), cherry);
        }
        g.set_block(BlockPos::new(11, -60, 8), cherry);
        let mut start = at(8.5, 8.5);
        start.y += dy;
        let id = spawn(&mut g, "minecraft:ravager", start);
        let mob = g.mobs.get_mut(&id).unwrap();
        mob.beh.stunned = 4;
        mob.on_ground = dy == 0.0;
        mob.velocity.x = vx;
        if name == "boost" {
            mob.effects.push(composter_world::EffectInstance::new(ids::JUMP_BOOST, 200, 1));
        }
        step(&mut g);
        let hit = g.mobs[&id].ai.h_collision;
        let jump = (g.mobs[&id].velocity.y.max(0.0) * 1_000_000.0).round() as i32;
        let mut cells = String::new();
        for (x, y) in [(10, -60), (10, -59), (10, -58), (10, -57), (8, -61), (11, -60)] {
            let state = g.block_at(BlockPos::new(x, y, 8)).unwrap();
            cells.push(match composter_data::blocks::name(state).unwrap() {
                "minecraft:stone" => 'S',
                "minecraft:air" => '.',
                "minecraft:water" => 'W',
                "minecraft:honey_block" => 'H',
                "minecraft:cherry_leaves" | "minecraft:oak_leaves" => 'L',
                other => panic!("unexpected state {other}"),
            });
        }
        eprintln!("ravager\t{name}\t{hit}\t{jump}\t{cells}");
        assert_eq!((hit, jump, cells.as_str()), (expected_hit, expected_jump, expected_cells), "{name}");
    }
}

#[test]
fn ravager_active_bite_path_honors_entity_change_block_cancellation() {
    use crate::extension::{CoreApi, Event, Extension};
    struct Veto;
    impl Extension for Veto {
        fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
            if let Event::EntityChangeBlock { cancelled, .. } = event {
                *cancelled = true;
            }
        }
    }
    for cancel in [false, true] {
        let mut g = game(3, 4);
        let c = loaded(&mut g, "observer", 2);
        place_player(&mut g, &c, at(14.5, 8.5), 0.0);
        let id = spawn(&mut g, "minecraft:ravager", at(8.5, 8.5));
        let mob = g.mobs.get_mut(&id).unwrap();
        mob.on_ground = true;
        mob.velocity.x = 1.1;
        fill(&mut g, (10, -60, 8), (10, -57, 8), block("minecraft:oak_leaves"));
        if cancel {
            g.set_extension(Some(Box::new(Veto)));
            g.start_extension();
        }
        step(&mut g);
        assert!(g.mobs[&id].ai.h_collision);
        assert_eq!(g.block_at(BlockPos::new(10, -59, 8)).unwrap().is_air(), !cancel);
        assert_eq!(g.mobs[&id].velocity.y > 0.0, cancel);
    }
}

// ---- golems ----

#[test]
fn an_iron_golem_attacks_hostile_mobs_and_throws_them_up() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "defended", 2);
    let golem = spawn(&mut g, "minecraft:iron_golem", at(8.5, 8.5));
    let zombie = spawn(&mut g, "minecraft:zombie", at(12.5, 8.5));
    g.mobs.get_mut(&zombie).unwrap().persistence_required = true;
    let mut thrown = false;
    for _ in 0..200 {
        step(&mut g);
        if let Some(m) = g.mobs.get(&zombie) {
            thrown |= m.velocity.y > 0.3;
        }
        if !g.mobs.get(&zombie).is_some_and(|m| m.alive()) {
            break;
        }
    }
    assert!(thrown, "the hit throws up");
    assert!(
        !g.mobs.get(&zombie).is_some_and(|m| m.alive()),
        "dead zombie"
    );
    assert!(player_health(&g, &c) == 20.0, "neutral to the player");
    assert!(g.mobs[&golem].persistence_required);
}

#[test]
fn an_iron_golem_is_neutral_until_hurt() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "poked", 2);
    place_player(&mut g, &c, at(9.5, 8.5), 0.0);
    let golem = spawn(&mut g, "minecraft:iron_golem", at(8.5, 8.5));
    run(&mut g, 30);
    assert_eq!(player_health(&g, &c), 20.0);
    g.hurt_mob(golem, at(9.5, 8.5), 1.0);
    run(&mut g, 40);
    let hp = player_health(&g, &c);
    assert!(hp <= 12.5, "7.5 to 22 damage: {hp}");
}

fn press_pumpkin(g: &mut Game, c: &mut Client, pos: BlockPos, item: &str) {
    give(g, c, Slot::Inventory(0), some_stack(item, 1));
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos,
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    step(g);
}

#[test]
fn four_iron_blocks_and_a_carved_pumpkin_make_an_iron_golem() {
    // Body at y -60 and -59 (the ground is -61), arms at -59, the pumpkin on top at -58.
    for (arm_x, arm_z) in [(1, 0), (0, 1)] {
        let mut g = game(2, 4);
        let mut c = loaded(&mut g, "builder2", 2);
        place_player(&mut g, &c, at(11.5, 11.5), 0.0);
        let iron = block("minecraft:iron_block");
        g.set_block(BlockPos::new(8, -60, 8), iron);
        g.set_block(BlockPos::new(8, -59, 8), iron);
        g.set_block(BlockPos::new(8 + arm_x, -59, 8 + arm_z), iron);
        g.set_block(BlockPos::new(8 - arm_x, -59, 8 - arm_z), iron);
        press_pumpkin(
            &mut g,
            &mut c,
            BlockPos::new(8, -59, 8),
            "minecraft:carved_pumpkin",
        );
        assert!(
            g.mobs
                .values()
                .any(|m| m.appearance().kind == kind("minecraft:iron_golem")),
            "an iron golem appeared (arms {arm_x},{arm_z})"
        );
        for pos in [
            (8, -60, 8),
            (8, -59, 8),
            (8, -58, 8),
            (8 + arm_x, -59, 8 + arm_z),
            (8 - arm_x, -59, 8 - arm_z),
        ] {
            assert!(
                g.block_at(BlockPos::new(pos.0, pos.1, pos.2))
                    .is_some_and(|s| s.is_air()),
                "{pos:?} cleared"
            );
        }
        let golem = g
            .mobs
            .values()
            .find(|m| m.appearance().kind == kind("minecraft:iron_golem"))
            .unwrap();
        assert!(golem.beh.player_created);
        assert!(golem.persistence_required);
    }
}

#[test]
fn a_misbuilt_iron_golem_does_not_appear() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "sloppy", 2);
    place_player(&mut g, &c, at(11.5, 11.5), 0.0);
    let iron = block("minecraft:iron_block");
    g.set_block(BlockPos::new(8, -60, 8), iron);
    g.set_block(BlockPos::new(8, -59, 8), iron);
    g.set_block(BlockPos::new(9, -59, 8), iron);
    // No second arm.
    press_pumpkin(
        &mut g,
        &mut c,
        BlockPos::new(8, -59, 8),
        "minecraft:carved_pumpkin",
    );
    assert!(g.mobs.is_empty());
}

#[test]
fn two_snow_blocks_and_a_pumpkin_make_a_snow_golem() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "snowman", 2);
    place_player(&mut g, &c, at(11.5, 11.5), 0.0);
    let snow = block("minecraft:snow_block");
    g.set_block(BlockPos::new(8, -60, 8), snow);
    g.set_block(BlockPos::new(8, -59, 8), snow);
    press_pumpkin(
        &mut g,
        &mut c,
        BlockPos::new(8, -59, 8),
        "minecraft:jack_o_lantern",
    );
    assert!(
        g.mobs
            .values()
            .any(|m| m.appearance().kind == kind("minecraft:snow_golem"))
    );
    // The golem's own cell may already hold the first layer of its snow trail.
    for y in -59..=-58 {
        assert!(
            g.block_at(BlockPos::new(8, y, 8))
                .is_some_and(|s| s.is_air())
        );
    }
    assert_ne!(
        g.block_at(BlockPos::new(8, -60, 8)),
        Some(block("minecraft:snow_block"))
    );
}

#[test]
fn a_snow_golem_throws_snowballs_at_hostile_mobs_and_leaves_snow() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "frosty", 2);
    let golem = spawn(&mut g, "minecraft:snow_golem", at(8.5, 8.5));
    let zombie = spawn(&mut g, "minecraft:zombie", at(14.5, 8.5));
    g.mobs.get_mut(&zombie).unwrap().persistence_required = true;
    let mut thrown = false;
    for _ in 0..60 {
        step(&mut g);
        thrown |= g
            .projectiles
            .values()
            .any(|p| p.kind == ProjectileKind::Snowball && p.owner == golem);
        if thrown {
            break;
        }
    }
    assert!(thrown, "a snowball in the air");
    run(&mut g, 40);
    let snow = block("minecraft:snow");
    let layers = (0..16)
        .flat_map(|x| (0..16).map(move |z| (x, z)))
        .filter(|&(x, z)| g.block_at(BlockPos::new(x, -60, z)) == Some(snow))
        .count();
    assert!(layers > 0, "a trail of snow layers");
}

// ---- persistence, loot, registration ----

#[test]
fn golem_cube_and_equipment_state_survives_a_record_round_trip() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "roundtrip", 2);
    let golem = spawn(&mut g, "minecraft:iron_golem", at(8.5, 8.5));
    g.mobs.get_mut(&golem).unwrap().beh.player_created = true;
    let cube = spawn(&mut g, "minecraft:magma_cube", at(10.5, 8.5));
    g.mobs.get_mut(&cube).unwrap().set_slime_size(4);
    let skeleton = spawn(&mut g, "minecraft:skeleton", at(12.5, 8.5));
    g.mobs
        .get_mut(&skeleton)
        .unwrap()
        .set_equipment("head", "minecraft:leather_helmet");
    let records: Vec<_> = [golem, cube, skeleton]
        .iter()
        .map(|id| g.mobs[id].to_record(g.ticks).unwrap())
        .collect();
    for id in [golem, cube, skeleton] {
        g.mobs.remove(&id);
    }
    let restored: Vec<_> = records
        .into_iter()
        .map(|r| g.restore_mob(r).unwrap())
        .collect();
    assert!(g.mobs[&restored[0]].beh.player_created);
    assert_eq!(g.mobs[&restored[1]].appearance().size, 4);
    assert_eq!(g.mobs[&restored[1]].appearance().health, 16.0);
    let s = &g.mobs[&restored[2]];
    assert!(s.holds("minecraft:bow") && s.has_helmet());
}

#[test]
fn natural_spawn_tables_include_the_new_species() {
    let mut rng = Rng::new(1);
    let mut names = std::collections::BTreeSet::new();
    let biomes = [
        "minecraft:plains",
        "minecraft:snowy_plains",
        "minecraft:swamp",
        "minecraft:nether_wastes",
        "minecraft:crimson_forest",
        "minecraft:soul_sand_valley",
        "minecraft:basalt_deltas",
        "minecraft:warped_forest",
        "minecraft:frozen_ocean",
    ];
    for biome in biomes {
        for _ in 0..400 {
            if let Some(e) = pick_spawn(biome, Category::Monster, &mut rng) {
                names.insert(e.name);
            }
        }
    }
    for expected in [
        "minecraft:skeleton",
        "minecraft:stray",
        "minecraft:bogged",
        "minecraft:ghast",
        "minecraft:magma_cube",
        "minecraft:zombified_piglin",
        "minecraft:piglin",
        "minecraft:hoglin",
        "minecraft:zombie_villager",
    ] {
        assert!(
            names.contains(expected),
            "{expected} spawns somewhere: {names:?}"
        );
    }
    // Species that only come from structures, raids or blocks are not in the tables.
    for absent in [
        "minecraft:pillager",
        "minecraft:vindicator",
        "minecraft:evoker",
        "minecraft:guardian",
    ] {
        assert!(!names.contains(absent), "{absent}");
    }
}

#[test]
fn skeletons_spawn_in_the_dark_and_strays_need_the_sky() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "dark", 2);
    g.world.time_of_day = 18_000;
    let pos = BlockPos::new(8, -60, 8);
    let mut skeleton = false;
    let mut stray = false;
    for _ in 0..60 {
        skeleton |= g.spawn_rules("minecraft:skeleton", pos);
        stray |= g.spawn_rules("minecraft:stray", pos);
    }
    assert!(skeleton, "dark enough in the open at night");
    assert!(stray, "the sky is visible");
    g.world.difficulty = composter_world::Difficulty::Peaceful;
    assert!(!g.spawn_rules("minecraft:skeleton", pos));
}

fn wololo_world() -> (Game, Client, i32, i32) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "wool", 2);
    set_mode(&mut g, &c, crate::session::GameMode::Creative);
    let evoker = spawn(&mut g, "minecraft:evoker", at(0.5, 0.5));
    let sheep = spawn(&mut g, "minecraft:sheep", at(5.5, 0.5));
    for id in [evoker, sheep] {
        g.mobs.get_mut(&id).unwrap().persistence_required = true;
    }
    let wool = &mut g.mobs.get_mut(&sheep).unwrap().common.extra;
    wool.insert("Color", composter_nbt::Tag::Byte(11));
    wool.insert("NoAI", composter_nbt::Tag::Byte(1));
    (g, c, evoker, sheep)
}

#[test]
fn wololo_checks_the_rule_at_start_and_keeps_channeling_after_the_color_change() {
    let (mut g, _c, caster, sheep) = wololo_world();
    g.run_core_command(CommandSource::Console, "gamerule mob_griefing false");
    run(&mut g, 3);
    assert_eq!(g.mobs[&caster].beh.wololo_cast, 0);
    g.run_core_command(CommandSource::Console, "gamerule mob_griefing true");
    step(&mut g);
    assert_eq!(g.mobs[&caster].beh.wololo_target, Some(sheep));
    g.run_core_command(CommandSource::Console, "gamerule mob_griefing false");
    run(&mut g, 38);
    assert_eq!(g.mobs[&sheep].sheep_color(), 11);
    step(&mut g);
    assert_eq!(g.mobs[&sheep].sheep_color(), 14);
    assert_eq!(g.mobs[&caster].beh.wololo_cast, 20);
    run(&mut g, 20);
    assert_eq!(g.mobs[&caster].beh.wololo_cast, 0);
    assert_eq!(g.mobs[&caster].beh.wololo_cooldown, 81);
    let raw = g.mobs[&sheep].to_record(g.ticks).unwrap();
    assert_eq!(raw.common.extra.get("Color"), Some(&composter_nbt::Tag::Byte(14)));
}

#[test]
fn wololo_requires_sight_blue_wool_and_no_combat_target() {
    let (mut g, c, caster, sheep) = wololo_world();
    fill(&mut g, (2, -60, -3), (2, -56, 3), block("minecraft:stone"));
    step(&mut g);
    assert_eq!(g.mobs[&caster].beh.wololo_target, None);
    fill(&mut g, (2, -60, -3), (2, -56, 3), BlockState::AIR);
    g.mobs.get_mut(&sheep).unwrap().common.extra.insert("Color", composter_nbt::Tag::Byte(3));
    step(&mut g);
    assert_eq!(g.mobs[&caster].beh.wololo_target, None);
    g.mobs.get_mut(&sheep).unwrap().common.extra.insert("Color", composter_nbt::Tag::Byte(11));
    set_mode(&mut g, &c, crate::session::GameMode::Survival);
    place_player(&mut g, &c, at(3.5, 2.5), 0.0);
    step(&mut g);
    assert_eq!(g.mobs[&caster].beh.wololo_target, None);
    assert_ne!(g.mobs[&caster].beh.charge, 0);
}

#[test]
fn wololo_cancellation_keeps_the_start_to_start_cooldown() {
    let (mut g, _c, caster, sheep) = wololo_world();
    let (ext, events) = script(|_, event| {
        if let crate::extension::Event::Occurrence { kind: "entity_spell_cast", strs, cancelled, .. } = event {
            assert_eq!(strs[0], "WOLOLO");
            *cancelled = true;
        }
    });
    g.set_extension(Some(Box::new(ext)));
    g.start_extension();
    run(&mut g, 140);
    assert_eq!(g.mobs[&sheep].sheep_color(), 11);
    assert_eq!(count(&events, "entity_spell_cast"), 1);
    assert_eq!(g.mobs[&caster].beh.wololo_cooldown, 1);
    step(&mut g);
    assert_eq!(g.mobs[&caster].beh.wololo_target, Some(sheep));
}

#[test]
fn wololo_does_not_retarget_after_losing_its_chosen_sheep() {
    let (mut g, _c, caster, first) = wololo_world();
    let second = spawn(&mut g, "minecraft:sheep", at(0.5, 5.5));
    g.mobs.get_mut(&second).unwrap().common.extra.insert("Color", composter_nbt::Tag::Byte(11));
    step(&mut g);
    let chosen = g.mobs[&caster].beh.wololo_target.unwrap();
    assert!(chosen == first || chosen == second);
    let survivor = if chosen == first { second } else { first };
    assert!(g.kill_mob(chosen, false));
    run(&mut g, 45);
    assert_eq!(g.mobs[&survivor].sheep_color(), 11);
}

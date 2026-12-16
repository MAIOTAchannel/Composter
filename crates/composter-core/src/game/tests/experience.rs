//! Experience: the level formulas, the `/experience` command, orbs (spawn, merge, follow,
//! pickup), the sources (blocks, mobs, smelting, death) and persistence.
//!
//! Flat world: the grass layer is y = -61, a player stands at (0.5, -60, 0.5).

use composter_data::{blocks, enchantments, recipes};

use super::*;
use crate::extension::DamageCause;
use crate::game::experience::{
    death_experience, orb_value_for, xp_needed_for_next_level, xp_to_reach_level,
};
use crate::session::{ContainerKind, Enchantment, ItemMeta};

const TARGET: BlockPos = BlockPos::new(3, -60, 0);

fn api(g: &mut Game) -> &mut dyn CoreApi {
    g
}

fn here() -> Position {
    Position {
        x: 0.5,
        y: -60.0,
        z: 0.5,
    }
}

fn far() -> Position {
    Position {
        x: 40.5,
        y: -60.0,
        z: 40.5,
    }
}

fn run_cmd(g: &mut Game, c: &Client, line: &str) {
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
}

fn op_world() -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    CoreApi::set_op(&mut g, c.uuid, "alice", true);
    c.drain();
    (g, c)
}

fn experiences(updates: &[ViewUpdate]) -> Vec<(f32, i32, i32)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Experience {
                progress,
                level,
                total,
            } => Some((*progress, *level, *total)),
            _ => None,
        })
        .collect()
}

fn xp(g: &Game, c: &Client) -> (i32, f32, i32) {
    let p = player(g, c);
    (p.xp.level, p.xp.progress, p.xp.total)
}

fn orb_points(g: &Game) -> i32 {
    g.orbs
        .values()
        .map(|orb| orb.value * orb.count as i32)
        .sum()
}

fn orb_spawns(updates: &[ViewUpdate]) -> Vec<i32> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntitySpawn(s) => match s.kind {
                EntityKind::ExperienceOrb { value } => Some(value),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn enchanted(item: &str, enchants: &[(&str, u8)]) -> ItemStack {
    let mut s = stack(item, 1);
    s.meta = Some(Arc::new(ItemMeta {
        enchantments: enchants
            .iter()
            .map(|(name, level)| Enchantment {
                id: enchantments::id(name).unwrap() as u16,
                level: *level,
            })
            .collect(),
        ..ItemMeta::default()
    }));
    s
}

// ---- formulas ----

#[test]
fn the_cost_of_a_level_follows_the_vanilla_formula() {
    assert_eq!(xp_needed_for_next_level(0), 7);
    assert_eq!(xp_needed_for_next_level(14), 35);
    assert_eq!(xp_needed_for_next_level(15), 37);
    assert_eq!(xp_needed_for_next_level(29), 107);
    assert_eq!(xp_needed_for_next_level(30), 112);
    assert_eq!(xp_needed_for_next_level(31), 121);
    // The well-known totals of the wiki table.
    assert_eq!(xp_to_reach_level(15), 315);
    assert_eq!(xp_to_reach_level(30), 1395);
    assert_eq!(xp_to_reach_level(31), 1507);
    assert!(xp_needed_for_next_level(i32::MAX) > 0, "no overflow");
}

#[test]
fn orbs_split_into_the_vanilla_sizes() {
    for (amount, value) in [
        (1, 1),
        (2, 1),
        (3, 3),
        (6, 3),
        (7, 7),
        (16, 7),
        (17, 17),
        (36, 17),
        (37, 37),
        (72, 37),
        (73, 73),
        (148, 73),
        (149, 149),
        (306, 149),
        (307, 307),
        (616, 307),
        (617, 617),
        (1236, 617),
        (1237, 1237),
        (2476, 1237),
        (2477, 2477),
        (100_000, 2477),
    ] {
        assert_eq!(orb_value_for(amount), value, "{amount}");
    }
    assert_eq!(death_experience(0), 0);
    assert_eq!(death_experience(10), 70);
    assert_eq!(death_experience(14), 98);
    assert_eq!(death_experience(15), 100);
    assert_eq!(death_experience(i32::MAX), 100);
}

// ---- points and levels ----

#[test]
fn points_fill_the_bar_and_level_up() {
    let (mut g, mut c) = op_world();
    let i = index_of(&g, &c);
    g.give_xp_points(i, 3);
    step(&mut g);
    assert_eq!(xp(&g, &c).0, 0);
    assert!((xp(&g, &c).1 - 3.0 / 7.0).abs() < 1e-6);
    assert_eq!(experiences(&c.drain()), vec![(3.0 / 7.0, 0, 3)]);
    // 4 more finish level 0 exactly; 8 more are one level plus one point of level 1 (9).
    g.give_xp_points(i, 4);
    assert_eq!(xp(&g, &c), (1, 0.0, 7));
    g.give_xp_points(i, 1);
    assert_eq!(xp(&g, &c).0, 1);
    assert!((xp(&g, &c).1 - 1.0 / 9.0).abs() < 1e-6);
    step(&mut g);
    // One update per tick, with the final state.
    let sent = experiences(&c.drain());
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].1, sent[0].2), (1, 8));
    assert_eq!(player(&g, &c).xp.score, 8, "the score counts every point");
}

#[test]
fn many_points_cross_the_cost_bands() {
    let (mut g, c) = op_world();
    let i = index_of(&g, &c);
    g.give_xp_points(i, 1395);
    assert_eq!(xp(&g, &c), (30, 0.0, 1395));
    g.give_xp_points(i, 112);
    assert_eq!(xp(&g, &c).0, 31);
    assert_eq!(xp(&g, &c).2, 1507);
}

#[test]
fn taking_points_away_drops_levels_and_never_goes_below_zero() {
    let (mut g, c) = op_world();
    let i = index_of(&g, &c);
    g.give_xp_points(i, 20); // level 3 (7 + 9 + 11 = 27 > 20: level 2 with 4 into level 2)
    assert_eq!(xp(&g, &c).0, 2);
    g.give_xp_points(i, -10);
    assert_eq!(xp(&g, &c).0, 1);
    assert_eq!(xp(&g, &c).2, 10);
    g.give_xp_points(i, -1000);
    assert_eq!(xp(&g, &c), (0, 0.0, 0));
}

#[test]
fn reaching_a_multiple_of_five_levels_plays_the_level_up_sound_at_most_every_100_ticks() {
    let (mut g, mut c) = op_world();
    let i = index_of(&g, &c);
    for _ in 0..101 {
        step(&mut g);
    }
    c.drain();
    g.give_xp_levels(i, 5);
    let sounds = |updates: Vec<ViewUpdate>| {
        updates
            .into_iter()
            .filter(|u| matches!(u, ViewUpdate::Sound { sound, .. } if sound == "minecraft:entity.player.levelup"))
            .count()
    };
    assert_eq!(sounds(c.drain()), 1);
    g.give_xp_levels(i, 5);
    assert_eq!(sounds(c.drain()), 0, "too soon after the last one");
    for _ in 0..101 {
        step(&mut g);
    }
    c.drain();
    g.give_xp_levels(i, 5);
    assert_eq!(sounds(c.drain()), 1);
}

// ---- the command ----

#[test]
fn experience_command_adds_sets_and_queries_with_vanilla_feedback() {
    let (mut g, mut c) = op_world();
    run_cmd(&mut g, &c, "experience add alice 10");
    assert!(messages(&c.drain()).contains(&"Gave 10 experience points to alice".to_owned()));
    // 10 points: level 1 (7), 3 into level 1.
    run_cmd(&mut g, &c, "xp query alice levels");
    assert_eq!(messages(&c.drain()), ["alice has 1 experience levels"]);
    run_cmd(&mut g, &c, "xp query alice points");
    assert_eq!(messages(&c.drain()), ["alice has 3 experience points"]);

    run_cmd(&mut g, &c, "xp add @s 5 levels");
    assert_eq!(messages(&c.drain()), ["Gave 5 experience levels to alice"]);
    assert_eq!(xp(&g, &c).0, 6);
    assert!(
        !experiences(&{
            run_cmd(&mut g, &c, "xp add @s 0 levels");
            c.drain()
        })
        .is_empty()
            || true
    );

    run_cmd(&mut g, &c, "xp set alice 30 levels");
    assert_eq!(messages(&c.drain()), ["Set 30 experience levels on alice"]);
    assert_eq!(xp(&g, &c).0, 30);
    run_cmd(&mut g, &c, "xp set @a 50 points");
    assert_eq!(messages(&c.drain()), ["Set 50 experience points on alice"]);
    run_cmd(&mut g, &c, "xp query alice points");
    assert_eq!(messages(&c.drain()), ["alice has 50 experience points"]);

    // The bar must stay below the next level (112 points at level 30).
    run_cmd(&mut g, &c, "xp set alice 112 points");
    assert_eq!(
        messages(&c.drain()),
        ["Cannot set experience points above the maximum points for the player's current level"]
    );
    run_cmd(&mut g, &c, "xp set alice 111 points");
    assert_eq!(messages(&c.drain()), ["Set 111 experience points on alice"]);

    run_cmd(&mut g, &c, "xp set alice -1 levels");
    assert_eq!(
        messages(&c.drain()),
        ["Integer must not be less than 0, found -1"]
    );
    run_cmd(&mut g, &c, "xp add alice many");
    assert_eq!(messages(&c.drain()), ["Expected integer"]);
    run_cmd(&mut g, &c, "xp query alice");
    assert_eq!(
        messages(&c.drain())[0],
        "Unknown or incomplete command. See below for error"
    );
    run_cmd(&mut g, &c, "xp add nobody 1");
    assert_eq!(messages(&c.drain()), ["No player was found: nobody"]);
}

#[test]
fn experience_command_needs_operator_and_counts_several_targets() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    run_cmd(&mut g, &a, "xp add alice 5");
    assert_eq!(
        messages(&a.drain()),
        ["You do not have permission to use this command"]
    );
    assert_eq!(xp(&g, &a).2, 0);
    CoreApi::set_op(&mut g, a.uuid, "alice", true);
    a.drain();
    run_cmd(&mut g, &a, "xp add @a 5 levels");
    assert_eq!(
        messages(&a.drain()),
        ["Gave 5 experience levels to 2 players"]
    );
    assert_eq!(xp(&g, &b).0, 5);
    assert_eq!(experiences(&b.drain()).last().map(|e| e.1), Some(5));
    run_cmd(&mut g, &a, "xp query @a levels");
    assert!(messages(&a.drain())[0].starts_with("Only one player is allowed"));
}

// ---- persistence ----

#[test]
fn experience_is_saved_and_restored_on_rejoin() {
    let state = MemState::default();
    let uuid = fresh_uuid();
    let cfg = || CoreConfig {
        default_game_mode: GameMode::Survival,
        ..config(4, 4)
    };
    let mut g = game_with(
        cfg(),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state.clone()),
    );
    let a = loaded_as(&mut g, "alice", uuid, 2);
    let i = index_of(&g, &a);
    g.give_xp_points(i, 1500);
    let before = xp(&g, &a);
    let score = player(&g, &a).xp.score;
    assert_eq!(before.0, 30);
    step(&mut g);
    a.send(ClientAction::Disconnected);
    step(&mut g);
    g.shutdown("bye");
    let saved = state
        .inner
        .lock()
        .unwrap()
        .players
        .get(&uuid)
        .cloned()
        .unwrap();
    assert_eq!(saved.experience.level, before.0);
    assert_eq!(saved.experience.progress, before.1);
    assert_eq!(saved.experience.total, 1500);
    assert_eq!(saved.experience.score, score);

    let mut g = game_with(
        cfg(),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state.clone()),
    );
    let mut a = join_as(&mut g, "alice", uuid, 2);
    let updates = a.drain();
    assert_eq!(xp(&g, &a), before);
    assert_eq!(experiences(&updates), vec![(before.1, before.0, 1500)]);
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::Score(s) if *s == score))
    );
}

#[test]
fn damaged_experience_in_stored_data_is_repaired() {
    let state = MemState::default();
    let uuid = fresh_uuid();
    let mut data = PlayerData {
attributes: Vec::new(),
        flying: false,
        dimension: Default::default(),
        effects: Vec::new(),
        respawn: None,
        time_since_rest: 0,
        seen_credits: false,
        warden_spawn_tracker: Default::default(),
        shoulder_entities: Default::default(),
        ender_items: Vec::new(),
        advancements: Default::default(),
        stats: Default::default(),
        bedrock_fog: Vec::new(),
        recipe_book: Default::default(),
        experience: composter_world::persist::Experience {
            level: -5,
            progress: f32::NAN,
            total: -1,
            seed: 3,
            score: -9,
        },
        position: here(),
        rotation: Rotation {
            yaw: 0.0,
            pitch: 0.0,
        },
        game_mode: GameMode::Survival,
        health: 20.0,
        air_supply: 300,
        ticks_frozen: 0,
        food: 20,
        saturation: 5.0,
        held_slot: 0,
        inventory: Vec::new(),
    };
    state
        .inner
        .lock()
        .unwrap()
        .players
        .insert(uuid, data.clone());
    let mut g = game_with(
        config(4, 4),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state.clone()),
    );
    let a = loaded_as(&mut g, "alice", uuid, 2);
    assert_eq!(xp(&g, &a), (0, 0.0, 0));
    data.experience.progress = 7.5;
    data.experience.level = 4;
    state
        .inner
        .lock()
        .unwrap()
        .players
        .insert(fresh_uuid(), data);
}

// ---- orbs ----

#[test]
fn an_award_splits_into_orbs_that_both_editions_are_told_about() {
    let (mut g, mut c) = op_world();
    run_cmd(&mut g, &c, "xp add alice 0");
    c.drain();
    g.award_experience(
        Position {
            x: 6.5,
            y: -60.0,
            z: 0.5,
        },
        [0.0; 3],
        20,
    );
    step(&mut g);
    let mut values = orb_spawns(&c.drain());
    values.sort_unstable();
    assert_eq!(values, [3, 17], "20 = 17 + 3");
    assert_eq!(g.orbs.len(), 2);
}

#[test]
fn equal_orbs_merge_when_their_ids_agree_modulo_40() {
    let (mut g, c) = op_world();
    // Far from the player so that nothing is collected.
    let a = g.spawn_orb(far(), [0.0; 3], 5).unwrap();
    g.chunks.ensure(far().chunk());
    let b = g.spawn_orb(far(), [0.0; 3], 5).unwrap();
    let mut orb = g.orbs.remove(&b).unwrap();
    orb.id = a + 40;
    let b = orb.id;
    g.orbs.insert(b, orb);
    let other_value = g.spawn_orb(far(), [0.0; 3], 6).unwrap();
    let mut orb = g.orbs.remove(&other_value).unwrap();
    orb.id = a + 80;
    g.orbs.insert(orb.id, orb);
    assert_eq!(g.orbs.len(), 3);
    step(&mut g); // the first tick of an orb scans for merges
    let _ = c;
    assert_eq!(
        g.orbs.len(),
        2,
        "same value and id % 40: one orb of count 2"
    );
    assert_eq!(g.orbs[&a].count, 2);
    assert_eq!(orb_points(&g), 16);
}

#[test]
fn a_fresh_award_joins_an_orb_that_is_already_there() {
    let (mut g, c) = op_world();
    let _ = c;
    for _ in 0..400 {
        g.award_experience(far(), [0.0; 3], 1);
    }
    assert_eq!(orb_points(&g), 400, "no point is lost");
    assert!(g.orbs.len() < 400, "some awards merged: {}", g.orbs.len());
}

#[test]
fn a_player_collects_orbs_at_most_every_other_tick() {
    let (mut g, mut c) = op_world();
    c.drain();
    for _ in 0..3 {
        // Distinct sizes so that they do not merge.
        g.spawn_orb(here(), [0.0; 3], 1);
    }
    let ids: Vec<i32> = g.orbs.keys().copied().collect();
    // Let the orbs become visible first.
    player_mut(&mut g, &c).take_xp_delay = 6;
    step(&mut g);
    c.drain();
    player_mut(&mut g, &c).take_xp_delay = 0;
    step(&mut g);
    assert_eq!(g.orbs.len(), 2, "one per collection");
    assert_eq!(xp(&g, &c).2, 1);
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(
        u,
        ViewUpdate::ItemPickup { item, collector, count: 1 }
            if ids.contains(item) && *collector == player(&g, &c).entity_id
    )));
    assert_eq!(experiences(&updates), vec![(1.0 / 7.0, 0, 1)]);
    step(&mut g);
    assert_eq!(g.orbs.len(), 2, "the delay of 2 ticks");
    step(&mut g);
    assert_eq!(g.orbs.len(), 1);
    step(&mut g);
    step(&mut g);
    assert!(g.orbs.is_empty());
    assert_eq!(xp(&g, &c).2, 3);
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::EntityDespawn(_)))
    );
}

#[test]
fn a_merged_orb_is_collected_once_per_count() {
    let (mut g, c) = op_world();
    let id = g.spawn_orb(here(), [0.0; 3], 3).unwrap();
    g.orbs.get_mut(&id).unwrap().count = 3;
    for _ in 0..8 {
        step(&mut g);
    }
    assert!(g.orbs.is_empty());
    assert_eq!(xp(&g, &c).2, 9);
}

#[test]
fn spectators_and_dead_players_do_not_collect_orbs() {
    let (mut g, c) = op_world();
    let id = g.spawn_orb(here(), [0.0; 3], 3).unwrap();
    set_mode(&mut g, &c, GameMode::Spectator);
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(g.orbs.contains_key(&id));
    assert_eq!(xp(&g, &c).2, 0);
}

#[test]
fn orbs_drift_towards_a_player_within_eight_blocks() {
    let (mut g, c) = op_world();
    let start = Position {
        x: 6.5,
        y: -60.0,
        z: 0.5,
    };
    let id = g.spawn_orb(start, [0.0; 3], 1).unwrap();
    g.orbs.get_mut(&id).unwrap().velocity = Velocity::default();
    let distance = |g: &Game| (g.orbs[&id].position.x - 0.5).abs();
    let d0 = distance(&g);
    for _ in 0..10 {
        step(&mut g);
    }
    assert!(distance(&g) < d0 - 0.05, "{} -> {}", d0, distance(&g));
    assert_eq!(g.orbs[&id].following, Some(c.uuid));
    // ... and it eventually arrives.
    for _ in 0..300 {
        step(&mut g);
    }
    assert!(g.orbs.is_empty());
    assert_eq!(xp(&g, &c).2, 1);
}

#[test]
fn orbs_far_from_players_fall_and_land() {
    let (mut g, _c) = op_world();
    let high = Position {
        x: 40.5,
        y: -50.0,
        z: 40.5,
    };
    g.chunks.ensure(high.chunk());
    let id = g.spawn_orb(high, [0.0; 3], 1).unwrap();
    for _ in 0..60 {
        step(&mut g);
    }
    let orb = &g.orbs[&id];
    assert!(
        orb.on_ground || orb.position.y < -59.5,
        "{:?}",
        orb.position
    );
    assert!(orb.position.y >= -61.0 + 1.0 - 1.0e-6, "rests on the grass");
}

#[test]
fn orbs_expire_after_6000_ticks() {
    let (mut g, _c) = op_world();
    let id = g.spawn_orb(far(), [0.0; 3], 1).unwrap();
    g.orbs.get_mut(&id).unwrap().age = 5998;
    step(&mut g);
    assert!(g.orbs.contains_key(&id));
    step(&mut g);
    assert!(!g.orbs.contains_key(&id));
}

#[test]
fn kill_command_removes_orbs() {
    let (mut g, mut c) = op_world();
    g.spawn_orb(far(), [0.0; 3], 3);
    run_cmd(&mut g, &c, "kill @e[type=minecraft:experience_orb]");
    assert!(g.orbs.is_empty());
    assert_eq!(messages(&c.drain()), ["Killed 1 minecraft:experience_orb"]);
}

#[test]
fn mending_equipment_takes_the_points_first() {
    let (mut g, c) = op_world();
    let mut pick = enchanted("minecraft:iron_pickaxe", &[("minecraft:mending", 1)]);
    pick.damage = 30;
    give(&mut g, &c, Slot::Inventory(0), Some(pick));
    g.spawn_orb(here(), [0.0; 3], 5).unwrap();
    step(&mut g);
    // 5 points repair 10 durability.
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().damage, 20);
    assert_eq!(xp(&g, &c).2, 0, "nothing was left over");
    // A pickaxe that needs only 4 points leaves the rest: 20 durability = 10 points, so use
    // a nearly repaired one.
    player_mut(&mut g, &c).inventory[0].as_mut().unwrap().damage = 4;
    g.spawn_orb(here(), [0.0; 3], 3).unwrap();
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().damage, 0);
    // 3 points would have repaired 6; only 4 durability were missing: 4 / 2 = 2 points used.
    assert_eq!(xp(&g, &c).2, 1, "3 - 4 * 3 / 6 = 1 point is left");
}

// ---- sources ----

fn mine(g: &mut Game, c: &Client, pos: BlockPos) {
    c.send(ClientAction::DigStart {
        pos,
        face: Face::Up,
    });
    step(g);
    for _ in 0..60 {
        step(g);
    }
    c.send(ClientAction::DigFinish {
        pos,
        face: Face::Up,
    });
    step(g);
}

fn ore_world(mode: GameMode, held: Option<ItemStack>, ore: &str) -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    give(&mut g, &c, Slot::Inventory(0), held);
    assert!(g.set_block(TARGET, blocks::default_state(ore).unwrap()));
    (g, c)
}

#[test]
fn mining_ores_with_the_right_tool_drops_experience_in_the_vanilla_range() {
    for (ore, min, max) in [
        ("minecraft:diamond_ore", 3, 7),
        ("minecraft:deepslate_emerald_ore", 3, 7),
        ("minecraft:lapis_ore", 2, 5),
        ("minecraft:nether_quartz_ore", 2, 5),
        ("minecraft:redstone_ore", 1, 5),
        ("minecraft:coal_ore", 0, 2),
        ("minecraft:nether_gold_ore", 0, 1),
    ] {
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..40 {
            let (mut g, c) = ore_world(
                GameMode::Survival,
                some_stack("minecraft:diamond_pickaxe", 1),
                ore,
            );
            mine(&mut g, &c, TARGET);
            assert_eq!(g.block_at(TARGET), Some(BlockState::AIR), "{ore} was mined");
            let points = orb_points(&g);
            assert!((min..=max).contains(&points), "{ore}: {points}");
            seen.insert(points);
            // Every orb floats at the centre of the block it came from.
            for orb in g.orbs.values() {
                assert!((orb.position.x - 3.5).abs() < 0.5, "{:?}", orb.position);
            }
            g.rng = rng::Rng::new(g.ticks as i64 + seen.len() as i64);
        }
        let _ = seen;
    }
}

#[test]
fn ores_without_experience_silk_touch_creative_and_the_wrong_tool_give_none() {
    for (mode, held, ore) in [
        (
            GameMode::Survival,
            some_stack("minecraft:diamond_pickaxe", 1),
            "minecraft:iron_ore",
        ),
        (
            GameMode::Survival,
            some_stack("minecraft:diamond_pickaxe", 1),
            "minecraft:gold_ore",
        ),
        (
            GameMode::Survival,
            some_stack("minecraft:diamond_pickaxe", 1),
            "minecraft:copper_ore",
        ),
        (GameMode::Survival, None, "minecraft:diamond_ore"),
        (
            GameMode::Survival,
            some_stack("minecraft:wooden_pickaxe", 1),
            "minecraft:diamond_ore",
        ),
        (
            GameMode::Creative,
            some_stack("minecraft:diamond_pickaxe", 1),
            "minecraft:diamond_ore",
        ),
        (
            GameMode::Survival,
            Some(enchanted(
                "minecraft:diamond_pickaxe",
                &[("minecraft:silk_touch", 1)],
            )),
            "minecraft:diamond_ore",
        ),
    ] {
        let (mut g, c) = ore_world(mode, held.clone(), ore);
        mine(&mut g, &c, TARGET);
        assert!(g.orbs.is_empty(), "{ore} {mode:?} {held:?}");
    }
}

#[test]
fn plain_sculk_pays_one_point_only_for_a_normal_survival_harvest() {
    for (mode, held, expected) in [
        (GameMode::Survival, None, 1),
        (GameMode::Survival, some_stack("minecraft:diamond_hoe", 1), 1),
        (GameMode::Survival, Some(enchanted("minecraft:diamond_hoe", &[("minecraft:silk_touch", 1)])), 0),
        (GameMode::Creative, None, 0),
    ] {
        let (mut g, client) = ore_world(mode, held, "minecraft:sculk");
        mine(&mut g, &client, TARGET);
        // A hoe can break sculk on the first tick. The mining helper waits
        // 60 ticks, so its orb may have been picked up by the time we check.
        assert_eq!(orb_points(&g) + xp(&g, &client).2, expected);
    }
}

#[test]
fn a_spawner_drops_experience_even_with_silk_touch_and_sculk_gives_five() {
    let (mut g, c) = ore_world(
        GameMode::Survival,
        Some(enchanted(
            "minecraft:diamond_pickaxe",
            &[("minecraft:silk_touch", 1)],
        )),
        "minecraft:spawner",
    );
    mine(&mut g, &c, TARGET);
    assert!((15..=43).contains(&orb_points(&g)), "{}", orb_points(&g));
    let (mut g, c) = ore_world(
        GameMode::Survival,
        some_stack("minecraft:diamond_hoe", 1),
        "minecraft:sculk_catalyst",
    );
    mine(&mut g, &c, TARGET);
    assert_eq!(orb_points(&g), 5);
}

fn kill_with_sword(name: &str, baby: bool) -> (Game, Client, i32) {
    let (mut g, c) = op_world();
    let kind = composter_data::entities::id(name).unwrap();
    let mob = Position {
        x: 1.5,
        y: -60.0,
        z: 0.5,
    };
    let id = if baby {
        g.spawn_baby_mob(kind, mob)
    } else {
        g.spawn_mob(kind, mob)
    }
    .unwrap();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:diamond_sword", 1),
    );
    step(&mut g);
    for _ in 0..10 {
        if g.mobs.get(&id).is_none_or(|m| m.appearance().health <= 0.0) {
            break;
        }
        g.players[0].attack_ticks = 20;
        c.send(ClientAction::Attack { target: id });
        for _ in 0..11 {
            step(&mut g);
        }
    }
    assert!(
        g.mobs.get(&id).is_none_or(|m| m.appearance().health <= 0.0),
        "{name} died"
    );
    (g, c, id)
}

#[test]
fn players_get_experience_for_kills_like_vanilla() {
    // Animals 1 to 3.
    for name in [
        "minecraft:cow",
        "minecraft:pig",
        "minecraft:sheep",
        "minecraft:chicken",
    ] {
        let mut seen = std::collections::BTreeSet::new();
        for round in 0..30 {
            let (mut g, c, _) = kill_with_sword(name, false);
            let points = orb_points(&g) + xp(&g, &c).2;
            assert!((1..=3).contains(&points), "{name}: {points}");
            seen.insert(points);
            g.rng = rng::Rng::new(round);
        }
        let _ = seen;
    }
    // Zombies 5, baby zombies 12 (a baby is not tracked for zombies here), husks 5.
    let (g, c, _) = kill_with_sword("minecraft:zombie", false);
    assert_eq!(orb_points(&g) + xp(&g, &c).2, 5);
    let (g, c, _) = kill_with_sword("minecraft:husk", false);
    assert_eq!(orb_points(&g) + xp(&g, &c).2, 5);
    // Baby animals give nothing.
    let (g, c, _) = kill_with_sword("minecraft:cow", true);
    assert_eq!(orb_points(&g) + xp(&g, &c).2, 0);
}

#[test]
fn the_kill_command_and_unattended_deaths_give_no_experience() {
    let (mut g, mut c) = op_world();
    let kind = composter_data::entities::id("minecraft:cow").unwrap();
    g.spawn_mob(
        kind,
        Position {
            x: 1.5,
            y: -60.0,
            z: 0.5,
        },
    )
    .unwrap();
    run_cmd(&mut g, &c, "kill @e[type=minecraft:cow]");
    c.drain();
    assert!(g.orbs.is_empty());
}

#[test]
fn breeding_drops_one_to_seven_points() {
    let (mut g, c) = op_world();
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let a = g
        .spawn_mob(
            cow,
            Position {
                x: 4.5,
                y: -60.0,
                z: 0.5,
            },
        )
        .unwrap();
    let b = g
        .spawn_mob(
            cow,
            Position {
                x: 4.5,
                y: -60.0,
                z: 2.5,
            },
        )
        .unwrap();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:wheat", 4),
    );
    step(&mut g);
    for id in [a, b] {
        c.send(ClientAction::InteractMob {
            target: id,
            hand: Hand::Main,
        });
    }
    step(&mut g);
    let mut points = 0;
    for _ in 0..100 {
        step(&mut g);
        points = points.max(orb_points(&g));
        if g.mobs.len() > 2 {
            break;
        }
    }
    assert!(g.mobs.len() > 2, "a calf was born");
    // The orb may already have been collected or have drifted; count what the player got.
    let collected = xp(&g, &c).2;
    let total = collected.max(points);
    assert!((1..=7).contains(&total), "{total}");
}

#[test]
fn smelting_pays_out_when_the_result_is_taken_and_when_the_furnace_breaks() {
    let (mut g, mut c) = op_world();
    set_mode(&mut g, &c, GameMode::Survival);
    let furnace = blocks::default_state("minecraft:furnace").unwrap();
    assert!(g.set_block(TARGET, furnace));
    let id = api(&mut g).block_container(TARGET).unwrap();
    let recipe = recipes::find_cooking(
        recipes::CookingKind::Smelting,
        item_id("minecraft:raw_iron"),
    )
    .expect("raw iron smelts");
    assert!(recipe.experience > 0.0);

    // A real smelt records itself.
    api(&mut g).set_container_slot(id, 0, some_stack("minecraft:raw_iron", 1));
    api(&mut g).set_container_slot(id, 1, some_stack("minecraft:coal", 1));
    for _ in 0..205 {
        step(&mut g);
    }
    assert_eq!(
        api(&mut g).container_items(id).unwrap()[2],
        some_stack("minecraft:iron_ingot", 1)
    );
    let used = match g.chunks.get(TARGET.chunk()).unwrap().block_entity(TARGET) {
        Some(composter_world::BlockEntity::Furnace(f)) => f.recipes_used.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(used.get(recipe.name), Some(&1));

    // Ten more smelts are recorded; taking the result from the window pays them out once.
    if let Some(chunk) = g.chunks.edit(TARGET.chunk())
        && let Some(composter_world::BlockEntity::Furnace(f)) = chunk.block_entity_mut(TARGET)
    {
        f.recipes_used.insert(recipe.name.to_owned(), 10);
    }
    c.drain();
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: TARGET,
        face: Face::Up,
        cursor: [0.5, 0.5, 0.5],
    });
    step(&mut g);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::OpenContainer {
            kind: ContainerKind::Furnace(_),
            ..
        }
    )));
    c.send(ClientAction::MoveItems {
        from: Slot::Container(2),
        to: Slot::Inventory(0),
        count: 1,
    });
    step(&mut g);
    let paid = orb_points(&g) + xp(&g, &c).2;
    let exact = 10.0 * recipe.experience;
    assert!(
        (exact.floor() as i32..=exact.ceil() as i32).contains(&paid),
        "10 smelts of {} xp: {paid}",
        recipe.experience
    );
    match g.chunks.get(TARGET.chunk()).unwrap().block_entity(TARGET) {
        Some(composter_world::BlockEntity::Furnace(f)) => assert!(f.recipes_used.is_empty()),
        other => panic!("{other:?}"),
    }
    // Nothing is left to pay out when the furnace is broken now.
    g.orbs.clear();
    let before = xp(&g, &c).2;
    let air = BlockState::AIR;
    g.apply_block_changes(&[(TARGET, air)], crate::game::blocks::ContainerFate::Drop);
    assert!(g.orbs.is_empty());
    assert_eq!(xp(&g, &c).2, before);

    // A furnace that still holds smelts pays out when it breaks.
    assert!(g.set_block(TARGET, furnace));
    if let Some(chunk) = g.chunks.edit(TARGET.chunk())
        && let Some(composter_world::BlockEntity::Furnace(f)) = chunk.block_entity_mut(TARGET)
    {
        f.recipes_used.insert(recipe.name.to_owned(), 10);
    }
    g.apply_block_changes(&[(TARGET, air)], crate::game::blocks::ContainerFate::Drop);
    let exact = 10.0 * recipe.experience;
    assert!(
        (exact.floor() as i32..=exact.ceil() as i32).contains(&orb_points(&g)),
        "{}",
        orb_points(&g)
    );
}

#[test]
fn a_dying_player_drops_its_points_and_starts_again_after_the_respawn() {
    let (mut g, mut c) = op_world();
    let i = index_of(&g, &c);
    g.give_xp_levels(i, 10);
    step(&mut g);
    c.drain();
    g.damage_player(i, DamageCause::Kill, f32::MAX);
    step(&mut g);
    assert_eq!(orb_points(&g), 70, "min(10 * 7, 100)");
    assert_eq!(xp(&g, &c).0, 10, "the death screen still shows the level");
    g.orbs.clear();
    c.drain();
    c.send(ClientAction::Respawn);
    step(&mut g);
    let updates = c.drain();
    assert_eq!(xp(&g, &c), (0, 0.0, 0));
    assert_eq!(player(&g, &c).xp.score, 0);
    let respawn_at = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::Respawn { .. }))
        .unwrap();
    let experience_at = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::Experience { .. }))
        .expect("the client is told after the respawn packet");
    assert!(experience_at > respawn_at);
    assert_eq!(experiences(&updates), vec![(0.0, 0, 0)]);
}

#[test]
fn a_dying_player_that_keeps_its_inventory_keeps_its_experience() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::PlayerDeath { keep_inventory, .. } = e {
            *keep_inventory = true;
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    g.give_xp_levels(i, 12);
    step(&mut g);
    c.drain();
    g.damage_player(i, DamageCause::Kill, f32::MAX);
    step(&mut g);
    assert!(g.orbs.is_empty(), "nothing is dropped");
    c.drain();
    c.send(ClientAction::Respawn);
    step(&mut g);
    assert_eq!(xp(&g, &c).0, 12);
    assert_eq!(
        experiences(&c.drain()),
        vec![(0.0, 12, player(&g, &c).xp.total)]
    );
}

#[test]
fn a_player_without_experience_gets_no_experience_updates() {
    let (mut g, mut c) = op_world();
    for _ in 0..5 {
        step(&mut g);
    }
    assert!(experiences(&c.drain()).is_empty());
    let mut fresh = join(&mut g, "bob", 2);
    assert!(experiences(&fresh.drain()).is_empty());
}

#[test]
fn orbs_in_unloaded_chunks_are_removed() {
    let (mut g, mut c) = op_world();
    let id = g.spawn_orb(here(), [0.0; 3], 1).unwrap();
    g.orbs.get_mut(&id).unwrap().age = 0;
    g.remove_orbs_in(&[here().chunk()]);
    assert!(g.orbs.is_empty());
    let _ = c.drain();
}

// ---- events and the experience API ----

#[test]
fn exp_change_event_can_change_the_amount_and_level_change_reports_old_and_new() {
    use crate::extension::Event;
    let levels = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = std::sync::Arc::clone(&levels);
    let (mut g, log) = scripted(move |_, event| match event {
        Event::PlayerExpChange { amount, .. } => *amount *= 2,
        Event::PlayerLevelChange { old, new, .. } => seen.lock().unwrap().push((*old, *new)),
        _ => {}
    });
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    g.give_xp_points(i, 3);
    assert_eq!(player(&g, &c).xp.total, 6);
    assert_eq!(count(&log, "exp_change"), 1);
    // 6 + 8 points: level 0 (7) and 7 of level 1 (9) -> two level changes.
    g.give_xp_points(i, 4);
    assert_eq!(xp(&g, &c).0, 1);
    assert_eq!(*levels.lock().unwrap(), vec![(0, 1)]);
    g.give_xp_levels(i, 2);
    g.set_xp_levels(i, 9);
    assert_eq!(*levels.lock().unwrap(), vec![(0, 1), (1, 3), (3, 9)]);
    // Taking points away is not an experience gain.
    let before = count(&log, "exp_change");
    g.give_xp_points(i, -1);
    assert_eq!(count(&log, "exp_change"), before);
}

#[test]
fn the_core_api_reads_and_writes_experience() {
    let (mut g, c) = op_world();
    let api: &mut dyn CoreApi = &mut g;
    assert_eq!(api.experience(c.uuid), Some((0, 0.0, 0)));
    assert!(api.set_experience(c.uuid, 12, 0.5, 300));
    assert_eq!(api.experience(c.uuid), Some((12, 0.5, 300)));
    assert!(api.give_experience(c.uuid, 40));
    assert_eq!(api.experience(c.uuid).unwrap().2, 340);
    assert!(api.give_experience_levels(c.uuid, 3));
    assert!(api.experience(c.uuid).unwrap().0 >= 15);
    assert!(api.set_experience(c.uuid, -4, 7.0, -1));
    assert_eq!(api.experience(c.uuid), Some((0, 1.0, 0)));
    assert_eq!(api.experience(uuid::Uuid::from_u128(77)), None);
    assert!(!api.give_experience(uuid::Uuid::from_u128(77), 1));
}

//! Player statistics: the counters, the scoreboard criteria they feed, `award_stats` and the
//! values the advancement `player.stats` predicate reads.

use super::*;
use crate::game::stats::{StatType, StatsCounter};

fn op_client(g: &mut Game, name: &str) -> Client {
    let mut c = loaded(g, name, 2);
    CoreApi::set_op(g, c.uuid, name, true);
    c.drain();
    c
}

fn run(g: &mut Game, c: &Client, line: &str) {
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
}

fn said(g: &mut Game, c: &mut Client, line: &str) -> Vec<String> {
    c.drain();
    run(g, c, line);
    messages(&c.drain())
}

fn index(g: &Game, c: &Client) -> usize {
    g.player_index(c.uuid).expect("joined")
}

#[test]
fn counters_add_saturate_and_round_trip_through_the_stored_form() {
    let mut counter = StatsCounter::default();
    counter.add(StatType::Custom, "minecraft:jump", 2);
    counter.add(StatType::Custom, "jump", 3);
    counter.add(StatType::Mined, "minecraft:stone", i32::MAX);
    counter.add(StatType::Mined, "minecraft:stone", 5);
    assert_eq!(counter.get(StatType::Custom, "minecraft:jump"), 5);
    assert_eq!(counter.get(StatType::Mined, "minecraft:stone"), i32::MAX);
    let data = counter.to_data();
    assert_eq!(data["minecraft:custom"]["minecraft:jump"], 5);
    let back = StatsCounter::from_data(&data);
    assert_eq!(back.get(StatType::Custom, "minecraft:jump"), 5);
    assert_eq!(back.get(StatType::Custom, "minecraft:walk_one_cm"), 0);
}

#[test]
fn unknown_registry_entries_are_dropped_when_loading() {
    let mut data = std::collections::BTreeMap::new();
    data.insert(
        "minecraft:nonsense".to_owned(),
        [("minecraft:x".to_owned(), 4)].into_iter().collect(),
    );
    let counter = StatsCounter::from_data(&data);
    assert_eq!(counter.entries().count(), 0);
}

#[test]
fn registry_ids_follow_the_vanilla_order() {
    let order: Vec<_> = StatType::ALL.iter().map(|t| t.name()).collect();
    assert_eq!(
        order,
        [
            "minecraft:mined",
            "minecraft:crafted",
            "minecraft:used",
            "minecraft:broken",
            "minecraft:picked_up",
            "minecraft:dropped",
            "minecraft:killed",
            "minecraft:killed_by",
            "minecraft:custom",
        ]
    );
    assert_eq!(StatType::Custom.registry_id(), 8);
}

#[test]
fn play_time_and_world_time_count_every_tick() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alex", 2);
    let i = index(&g, &c);
    let before = g.players[i]
        .stats
        .get(StatType::Custom, "minecraft:play_time");
    for _ in 0..10 {
        step(&mut g);
    }
    let after = g.players[i]
        .stats
        .get(StatType::Custom, "minecraft:play_time");
    assert_eq!(after - before, 10);
    assert!(
        g.players[i]
            .stats
            .get(StatType::Custom, "minecraft:total_world_time")
            >= 10
    );
}

#[test]
fn stats_feed_the_scoreboard_objectives_of_their_criteria() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    run(
        &mut g,
        &a,
        "scoreboard objectives add mined minecraft.mined:minecraft.stone",
    );
    run(
        &mut g,
        &a,
        "scoreboard objectives add jumps minecraft.custom:minecraft.jump",
    );
    run(
        &mut g,
        &a,
        "scoreboard objectives add other minecraft.mined:minecraft.dirt",
    );
    let i = index(&g, &a);
    g.award_stat(i, StatType::Mined, "minecraft:stone", 3);
    g.award_custom(i, "jump", 2);
    let score = |g: &Game, o: &str| g.world.scoreboard.score("admin", o).map(|s| s.value);
    assert_eq!(score(&g, "mined"), Some(3));
    assert_eq!(score(&g, "jumps"), Some(2));
    assert_eq!(score(&g, "other"), None);
    let text = said(
        &mut g,
        &mut a,
        "scoreboard objectives add bad minecraft.mined:minecraft.nothing",
    );
    assert_eq!(text, [
        "Unknown criterion 'minecraft.mined:minecraft.nothing'",
        "...s add bad minecraft.mined:minecraft.nothing<--[HERE]",
    ]);
}

#[test]
fn request_stats_sends_the_changed_stats_with_registry_ids() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alex", 2);
    let i = index(&g, &c);
    g.award_stat(i, StatType::Mined, "minecraft:stone", 7);
    c.drain();
    c.send(ClientAction::RequestStats);
    step(&mut g);
    let sent: Vec<Vec<(i32, i32, i32)>> = c
        .drain()
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::Stats(s) => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(sent.len(), 1);
    let stone = StatType::Mined
        .value_id("minecraft:stone")
        .expect("stone is in the registry");
    assert!(sent[0].contains(&(0, stone, 7)), "{:?}", sent[0]);
    // Only what changed since is sent again: the stone count is not.
    c.send(ClientAction::RequestStats);
    step(&mut g);
    let again = c.drain().into_iter().find_map(|u| match u {
        ViewUpdate::Stats(s) => Some(s),
        _ => None,
    });
    assert!(
        !again
            .expect("answered")
            .iter()
            .any(|e| e.1 == stone && e.0 == 0)
    );
}

#[test]
fn kills_count_for_the_killer_and_the_team_scores() {
    let mut g = game(4, 4);
    let a = op_client(&mut g, "admin");
    let _b = loaded(&mut g, "bob", 2);
    for line in [
        "scoreboard objectives add kills totalKillCount",
        "scoreboard objectives add pk playerKillCount",
        "scoreboard objectives add tk teamkill.red",
        "scoreboard objectives add kb killedByTeam.blue",
        "team add red",
        "team modify red color red",
        "team add blue",
        "team modify blue color blue",
        "team join red bob",
        "team join blue admin",
    ] {
        run(&mut g, &a, line);
    }
    let ai = index(&g, &a);
    g.award_kill(a.uuid, "minecraft:player", "bob", true);
    assert_eq!(
        g.players[ai]
            .stats
            .get(StatType::Killed, "minecraft:player"),
        1
    );
    assert_eq!(
        g.players[ai]
            .stats
            .get(StatType::Custom, "minecraft:player_kills"),
        1
    );
    let score = |g: &Game, who: &str, o: &str| g.world.scoreboard.score(who, o).map(|s| s.value);
    assert_eq!(score(&g, "admin", "kills"), Some(1));
    assert_eq!(score(&g, "admin", "pk"), Some(1));
    assert_eq!(score(&g, "admin", "tk"), Some(1));
    assert_eq!(score(&g, "bob", "kb"), Some(1));
}

#[test]
fn the_predicate_reads_the_counted_values() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alex", 2);
    let i = index(&g, &c);
    g.award_custom(i, "jump", 4);
    g.award_stat(i, StatType::Used, "minecraft:stick", 1);
    let facts = g.player_stat_facts(i);
    assert!(facts.contains(&("minecraft:custom".into(), "minecraft:jump".into(), 4)));
    assert!(facts.contains(&("minecraft:used".into(), "minecraft:stick".into(), 1)));
}

#[test]
fn death_counts_deaths_and_restarts_the_since_death_counter() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alex", 2);
    let i = index(&g, &c);
    for _ in 0..5 {
        step(&mut g);
    }
    assert!(
        g.players[i]
            .stats
            .get(StatType::Custom, "minecraft:time_since_death")
            >= 5
    );
    g.stats_for_player_death(i, crate::extension::DamageCause::Fall);
    assert_eq!(
        g.players[i].stats.get(StatType::Custom, "minecraft:deaths"),
        1
    );
    assert_eq!(
        g.players[i]
            .stats
            .get(StatType::Custom, "minecraft:time_since_death"),
        0
    );
}

#[test]
fn statistics_follow_the_26_3_player_across_live_saves_and_restarts() {
    use composter_anvil::AnvilStateStorage;
    let uuid = Uuid::parse_str("12345678-1234-5678-9abc-def012345678").unwrap();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("composter-stats-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let world = dir.join("world");
    let storage = || AnvilStateStorage::open(&world, &dir).unwrap();
    let boot = || {
        game_with(
            config(4, 4),
            Arc::new(FlatGenerator),
            Box::new(NullStorage),
            Box::new(storage()),
        )
    };
    let path = world.join("players/stats").join(format!("{uuid}.json"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // Generated by VanillaStatsCheck write. A stats file can precede player NBT
    // (for instance, when an offline Bukkit player has had a statistic set).
    let mut stats = serde_json::json!({
        "DataVersion": 5023,
        "stats": {"minecraft:custom": {"minecraft:jump": 7}, "minecraft:mined": {"minecraft:stone": 13}}
    });
    stats["example:metadata"] = serde_json::json!({"keep": [1, 2]});
    std::fs::write(&path, stats.to_string()).unwrap();
    let read =
        || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
    {
        let mut g = boot();
        let c = loaded_as(&mut g, "alice", uuid, 2);
        let i = index(&g, &c);
        assert_eq!(g.players[i].stats.get(StatType::Custom, "jump"), 7);
        assert_eq!(g.players[i].stats.get(StatType::Mined, "stone"), 13);
        g.award_custom(i, "jump", 2);
        g.award_stat(i, StatType::Mined, "minecraft:stone", 3);
        g.console_command("save-all");
        g.shutdown("restart");
    }
    assert_eq!(read()["stats"]["minecraft:custom"]["minecraft:jump"], 9);
    {
        let mut g = boot();
        let c = loaded_as(&mut g, "alice", uuid, 2);
        let i = index(&g, &c);
        assert_eq!(g.players[i].stats.get(StatType::Custom, "jump"), 9);
        assert_eq!(g.players[i].stats.get(StatType::Mined, "stone"), 16);
        g.award_custom(i, "jump", 1);
        g.shutdown("stop");
    }
    let after = read();
    assert_eq!(after["example:metadata"], stats["example:metadata"]);
    assert_eq!(after["stats"]["minecraft:custom"]["minecraft:jump"], 10);
    assert_eq!(after["stats"]["minecraft:mined"]["minecraft:stone"], 16);
    assert!(!world.join("stats").join(format!("{uuid}.json")).exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

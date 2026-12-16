//! `/gamerule`, the rule registry's persistence hook and the rules' effect on the systems.

use composter_world::gamerules::{Rule, RuleValue};

use super::*;
use crate::extension::DamageCause;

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

fn messages(updates: &[ViewUpdate]) -> Vec<String> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::SystemMessage(m) => Some(m.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn gamerule_command_queries_sets_and_syncs() {
    let mut g = game(4, 4);
    let mut admin = op_client(&mut g, "admin");
    let mut guest = loaded(&mut g, "guest", 2);
    guest.drain();
    admin.drain();

    run(&mut g, &admin, "gamerule keep_inventory");
    assert_eq!(
        messages(&admin.drain()),
        ["Game rule keep_inventory is currently set to false"]
    );
    run(&mut g, &admin, "gamerule minecraft:keep_inventory true");
    let seen = admin.drain();
    assert_eq!(
        messages(&seen),
        ["Game rule keep_inventory is now set to true"]
    );
    assert!(seen.iter().any(|u| matches!(
        u,
        ViewUpdate::GameRule {
            rule: Rule::KeepInventory,
            value: RuleValue::Bool(true)
        }
    )));
    assert!(g.rule(Rule::KeepInventory));
    // The other operators and non-operators: only operators read the admin broadcast.
    assert!(messages(&guest.drain()).is_empty());

    run(&mut g, &admin, "gamerule keep_inventory true");
    assert_eq!(
        messages(&admin.drain()),
        ["Game rule keep_inventory is already set to true"]
    );
    run(&mut g, &admin, "gamerule random_tick_speed -1");
    assert_eq!(
        messages(&admin.drain()),
        ["Integer must not be less than 0, found -1"]
    );
    run(&mut g, &admin, "gamerule random_tick_speed 7");
    assert_eq!(g.rule_int(Rule::RandomTickSpeed), 7);
    admin.drain();
    run(&mut g, &admin, "gamerule nonsense");
    assert_eq!(
        messages(&admin.drain()),
        ["Incorrect argument for command", "gamerule nonsense<--[HERE]"]
    );
    run(&mut g, &guest, "gamerule pvp false");
    assert!(g.rule(Rule::Pvp), "a non-operator cannot change rules");
}

#[test]
fn send_command_feedback_silences_the_issuer() {
    let mut g = game(4, 4);
    let mut admin = op_client(&mut g, "admin");
    run(&mut g, &admin, "gamerule send_command_feedback false");
    admin.drain();
    run(&mut g, &admin, "gamerule pvp false");
    assert!(messages(&admin.drain()).is_empty());
    assert!(!g.rule(Rule::Pvp));
}

#[test]
fn rules_are_saved_and_restored_with_the_world() {
    let state = MemState::default();
    let make = |state: &MemState| {
        game_with(
            config(4, 4),
            Arc::new(FlatGenerator),
            Box::new(NullStorage),
            Box::new(state.clone()),
        )
    };
    let mut g = make(&state);
    let admin = op_client(&mut g, "admin");
    run(&mut g, &admin, "gamerule advance_weather false");
    run(&mut g, &admin, "gamerule advance_time false");
    run(&mut g, &admin, "gamerule respawn_radius 3");
    CoreApi::save_all(&mut g);
    g.shutdown("bye");
    let saved = state.inner.lock().unwrap().world.clone().unwrap();
    assert!(!saved.clock.paused);
    let rules = saved.game_rules.unwrap();
    assert!(!rules.flag(Rule::AdvanceWeather));
    assert_eq!(rules.int(Rule::RespawnRadius), 3);

    let mut g2 = make(&state);
    assert!(!g2.rule(Rule::AdvanceWeather));
    assert_eq!(g2.rule_int(Rule::RespawnRadius), 3);
    assert!(g2.network_clock().paused);
    let time = g2.world.time_of_day;
    assert!(g2.set_game_rule(Rule::AdvanceTime, RuleValue::Bool(true)));
    step(&mut g2);
    assert_eq!(g2.world.time_of_day, time + 1);
}

#[test]
fn gamerule_execute_store_uses_the_vanilla_result() {
    let mut g = game(4, 4);
    let admin = op_client(&mut g, "admin");
    run(&mut g, &admin, "scoreboard objectives add result dummy");
    for (rule, expected) in [
        ("random_tick_speed 7", 7),
        ("random_tick_speed", 7),
        ("keep_inventory", 0),
    ] {
        run(
            &mut g,
            &admin,
            &format!("execute store result score admin result run gamerule {rule}"),
        );
        assert_eq!(
            g.world.scoreboard.score("admin", "result").map(|s| s.value),
            Some(expected)
        );
    }
    run(
        &mut g,
        &admin,
        "execute store success score admin result run gamerule keep_inventory",
    );
    assert_eq!(
        g.world.scoreboard.score("admin", "result").map(|s| s.value),
        Some(1)
    );
}

#[test]
fn bedrock_operator_can_use_a_bedrock_gamerule_name() {
    let mut g = game(4, 4);
    let admin = op_client(&mut g, "admin");
    run(&mut g, &admin, "gamerule keepinventory true");
    assert!(!g.rule(Rule::KeepInventory));
    player_mut(&mut g, &admin).profile.edition = Edition::Bedrock;
    run(&mut g, &admin, "gamerule keepinventory true");
    assert!(g.rule(Rule::KeepInventory));
}
#[test]
fn join_info_carries_the_rules_and_clients_hear_changes() {
    let mut g = game(4, 4);
    g.set_game_rule(Rule::ReducedDebugInfo, RuleValue::Bool(true));
    let mut c = join(&mut g, "alice", 2);
    let updates = c.drain();
    let Some(ViewUpdate::Join(join)) = updates.first() else {
        panic!("no Join");
    };
    assert!(join.rules.flag(Rule::ReducedDebugInfo));
    c.send(ClientAction::Loaded);
    settle(&mut g);
    c.drain();
    g.set_game_rule(Rule::ImmediateRespawn, RuleValue::Bool(true));
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::GameRule {
            rule: Rule::ImmediateRespawn,
            value: RuleValue::Bool(true)
        }
    )));
}

#[test]
fn rule_values_are_sent_to_operators_only() {
    let mut g = game(4, 4);
    let mut admin = op_client(&mut g, "admin");
    let mut guest = loaded(&mut g, "guest", 2);
    guest.drain();
    admin.send(ClientAction::RequestGameRuleValues);
    guest.send(ClientAction::RequestGameRuleValues);
    step(&mut g);
    assert!(
        admin
            .drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::GameRuleValues(_)))
    );
    assert!(
        !guest
            .drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::GameRuleValues(_)))
    );
}

#[test]
fn advance_time_off_freezes_the_clock_and_the_clients_see_it() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    c.drain();
    let before = g.world.time_of_day;
    g.set_game_rule(Rule::AdvanceTime, RuleValue::Bool(false));
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(u,
        ViewUpdate::Time { clock, .. } if clock.paused)));
    step(&mut g);
    step(&mut g);
    assert_eq!(g.world.time_of_day, before);
    assert!(g.world.age > 0, "the game time still runs");
    g.set_game_rule(Rule::AdvanceTime, RuleValue::Bool(true));
    step(&mut g);
    assert_eq!(g.world.time_of_day, before + 1);
}

#[test]
fn advance_weather_off_stops_the_counters() {
    let mut g = game(2, 2);
    g.set_weather(0, 5, true, false);
    g.set_game_rule(Rule::AdvanceWeather, RuleValue::Bool(false));
    for _ in 0..3 {
        g.advance_weather();
    }
    assert_eq!(g.world.weather.state.rain_time, 5);
    g.set_game_rule(Rule::AdvanceWeather, RuleValue::Bool(true));
    g.advance_weather();
    assert_eq!(g.world.weather.state.rain_time, 4);
}

#[test]
fn damage_rules_cancel_the_matching_damage() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    for (rule, cause) in [
        (Rule::FallDamage, DamageCause::Fall),
        (Rule::DrowningDamage, DamageCause::Drowning),
        (Rule::FireDamage, DamageCause::OnFire),
        (Rule::FireDamage, DamageCause::Lava),
        (
            Rule::Pvp,
            DamageCause::Attack {
                attacker: Uuid::nil(),
            },
        ),
    ] {
        g.set_game_rule(rule, RuleValue::Bool(false));
        player_mut(&mut g, &c).invuln_ticks = 0;
        assert!(!g.damage_player(i, cause, 2.0), "{rule:?}");
        g.set_game_rule(rule, RuleValue::Bool(true));
        player_mut(&mut g, &c).invuln_ticks = 0;
        assert!(g.damage_player(i, cause, 2.0), "{rule:?}");
        player_mut(&mut g, &c).health = 20.0;
    }
}

#[test]
fn keep_inventory_keeps_items_and_death_messages_can_be_hidden() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    CoreApi::set_slot(
        &mut g,
        c.uuid,
        Slot::Inventory(0),
        some_stack("minecraft:diamond", 5),
    );
    step(&mut g);
    g.set_game_rule(Rule::KeepInventory, RuleValue::Bool(true));
    g.set_game_rule(Rule::ShowDeathMessages, RuleValue::Bool(false));
    c.drain();
    let i = index_of(&g, &c);
    g.damage_player(i, DamageCause::Kill, f32::MAX);
    step(&mut g);
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:diamond", 5)
    );
    let updates = c.drain();
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::Died { message } if message.is_empty()))
    );
    assert!(messages(&updates).is_empty());
}

#[test]
fn natural_regeneration_off_stops_healing() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    g.set_game_rule(Rule::NaturalHealthRegeneration, RuleValue::Bool(false));
    let i = index_of(&g, &c);
    g.players[i].health = 10.0;
    g.players[i].food = 20;
    g.players[i].saturation = 5.0;
    for _ in 0..200 {
        g.tick_hunger(i);
    }
    assert_eq!(g.players[i].health, 10.0);
    g.set_game_rule(Rule::NaturalHealthRegeneration, RuleValue::Bool(true));
    for _ in 0..200 {
        g.tick_hunger(i);
    }
    assert!(g.players[i].health > 10.0);
}

#[test]
fn fire_spread_radius_rule_selects_who_keeps_fire_ticking() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let here = player(&g, &c).position;
    let near = BlockPos::new(here.x as i32 + 20, here.y as i32, here.z as i32);
    assert!(g.can_spread_fire_around(near));
    g.set_game_rule(Rule::FireSpreadRadiusAroundPlayer, RuleValue::Int(0));
    assert!(!g.can_spread_fire_around(near));
    g.set_game_rule(Rule::FireSpreadRadiusAroundPlayer, RuleValue::Int(10));
    assert!(!g.can_spread_fire_around(near));
    g.set_game_rule(Rule::FireSpreadRadiusAroundPlayer, RuleValue::Int(-1));
    assert!(g.can_spread_fire_around(BlockPos::new(100_000, 0, 0)));
}

#[test]
fn mob_spawning_rules_follow_the_config_default_and_the_rule() {
    let mut g = game(2, 2);
    assert!(!g.rule(Rule::SpawnMobs), "the core config default is off");
    g.set_game_rule(Rule::SpawnMobs, RuleValue::Bool(true));
    assert!(g.rule(Rule::SpawnMobs));
}

fn die(g: &mut Game, c: &Client) {
    assert!(CoreApi::set_health(g, c.uuid, 0.0));
    step(g);
    assert!(player(g, c).dead);
}

fn at(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

#[test]
fn entity_drops_off_makes_a_broken_boat_drop_nothing() {
    for drops in [true, false] {
        let mut g = game(2, 4);
        let _c = loaded(&mut g, "breaker", 2);
        g.set_game_rule(Rule::EntityDrops, RuleValue::Bool(drops));
        let id = g
            .spawn_vehicle("minecraft:oak_boat", at(2.5, -60.0, 0.5), 0.0)
            .unwrap();
        for _ in 0..5 {
            g.hit_vehicle(0, id, 1.0);
        }
        assert!(!g.vehicles.contains_key(&id));
        assert_eq!(g.items.is_empty(), !drops);
    }
}

#[test]
fn respawn_radius_scatters_players_without_a_bed_around_the_world_spawn() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "wanderer", 2);
    let spawn = g.world.spawn;
    die(&mut g, &c);
    c.send(ClientAction::Respawn);
    step(&mut g);
    assert_eq!(player(&g, &c).position, spawn, "radius 0: on the spawn");

    g.set_game_rule(Rule::RespawnRadius, RuleValue::Int(6));
    let mut moved = false;
    for _ in 0..6 {
        die(&mut g, &c);
        c.send(ClientAction::Respawn);
        step(&mut g);
        let found = player(&g, &c).position;
        assert!((found.x - spawn.x).abs() <= 6.0 && (found.z - spawn.z).abs() <= 6.0);
        moved |= found != spawn;
    }
    assert!(moved, "the respawn spot is fuzzed");
}

#[test]
fn ender_pearls_vanish_with_a_dead_owner_unless_the_rule_is_off() {
    for vanish in [true, false] {
        let mut g = game(4, 4);
        let c = loaded(&mut g, "pearler", 2);
        g.set_game_rule(Rule::EnderPearlsVanishOnDeath, RuleValue::Bool(vanish));
        give(
            &mut g,
            &c,
            Slot::Inventory(0),
            some_stack("minecraft:ender_pearl", 1),
        );
        c.send(ClientAction::UseItem { hand: Hand::Main });
        step(&mut g);
        assert_eq!(g.projectiles.len(), 1);
        die(&mut g, &c);
        step(&mut g);
        assert_eq!(g.projectiles.is_empty(), vanish);
    }
}

#[test]
fn max_entity_cramming_hurts_crowded_mobs() {
    for (limit, hurt) in [(3, true), (24, false), (0, false)] {
        let mut g = game(2, 4);
        let _c = loaded(&mut g, "keeper", 2);
        g.set_game_rule(Rule::MaxEntityCramming, RuleValue::Int(limit));
        let cow = composter_data::entities::id("minecraft:cow").unwrap();
        let ids: Vec<i32> = (0..6)
            .map(|_| g.spawn_mob(cow, at(8.5, -60.0, 8.5)).unwrap())
            .collect();
        for _ in 0..12 {
            g.tick_cramming();
        }
        let damaged = ids
            .iter()
            .any(|id| g.mobs.get(id).is_none_or(|m| m.health < 10.0));
        assert_eq!(damaged, hurt, "limit {limit}");
    }
}

#[test]
fn crammed_players_take_damage() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "victim", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    g.set_game_rule(Rule::MaxEntityCramming, RuleValue::Int(2));
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let here = player(&g, &c).position;
    for _ in 0..4 {
        g.spawn_mob(cow, here).unwrap();
    }
    for _ in 0..40 {
        g.tick_cramming();
        g.players[0].invuln_ticks = 0;
        for m in g.mobs.values_mut() {
            m.health = 100.0;
        }
    }
    assert!(player(&g, &c).health < 20.0);
}

#[test]
fn dead_players_are_forgiven_by_neutral_mobs_unless_the_rule_is_off() {
    for forgive in [true, false] {
        let mut g = game(2, 4);
        let c = loaded(&mut g, "victim", 2);
        g.set_game_rule(Rule::ForgiveDeadPlayers, RuleValue::Bool(forgive));
        let here = player(&g, &c).position;
        let piglin = composter_data::entities::id("minecraft:zombified_piglin").unwrap();
        let id = g
            .spawn_mob(piglin, at(here.x + 3.0, here.y, here.z + 3.0))
            .unwrap();
        g.hurt_mob(id, here, 1.0);
        for _ in 0..3 {
            step(&mut g);
        }
        assert!(g.is_angry(id));
        die(&mut g, &c);
        assert_eq!(g.is_angry(id), !forgive);
    }
}

#[test]
fn universal_anger_makes_angry_mobs_hostile_to_every_player() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "bystander", 2);
    let here = player(&g, &c).position;
    let piglin = composter_data::entities::id("minecraft:zombified_piglin").unwrap();
    let id = g.spawn_mob(piglin, here).unwrap();
    g.hurt_mob(id, here, 1.0);
    g.mobs.get_mut(&id).unwrap().beh.angry_at = Some(fresh_uuid());
    g.mobs.get_mut(&id).unwrap().beh.alerted = true;
    assert!(g.is_angry(id));
    assert!(!g.angry_at_player(id, c.uuid), "angry at somebody else");
    g.set_game_rule(Rule::UniversalAnger, RuleValue::Bool(true));
    assert!(g.angry_at_player(id, c.uuid));
}

#[test]
fn global_sound_events_reach_every_player_from_two_blocks_away() {
    let mut g = game(4, 4);
    let mut near = loaded(&mut g, "near", 2);
    let mut far = loaded(&mut g, "far", 2);
    player_mut(&mut g, &far).position = at(300.5, -60.0, 0.5);
    player_mut(&mut g, &near).position = at(0.5, -60.0, 0.5);
    near.drain();
    far.drain();
    let event = at(100.5, -60.0, 0.5);
    let sounds = |updates: Vec<ViewUpdate>| -> Vec<Position> {
        updates
            .into_iter()
            .filter_map(|u| match u {
                ViewUpdate::Sound { position, .. } => Some(position),
                _ => None,
            })
            .collect()
    };
    g.set_game_rule(Rule::GlobalSoundEvents, RuleValue::Bool(false));
    assert!(!g.global_sound("minecraft:block.end_portal.spawn", event, 1.0));
    assert!(sounds(near.drain()).is_empty());
    g.set_game_rule(Rule::GlobalSoundEvents, RuleValue::Bool(true));
    assert!(g.global_sound("minecraft:block.end_portal.spawn", event, 1.0));
    let (a, b) = (sounds(near.drain()), sounds(far.drain()));
    let here = player(&g, &near).position;
    assert_eq!(a.len(), 1);
    assert!((a[0].x - here.x - 2.0).abs() < 1.0e-9, "towards the event");
    let there = player(&g, &far).position;
    assert_eq!(b.len(), 1);
    assert!(
        (b[0].x - there.x + 2.0).abs() < 1.0e-9,
        "back towards the event"
    );
}

#[test]
fn player_movement_check_off_accepts_jumps_the_speed_limit_would_refuse() {
    for check in [true, false] {
        let mut g = game(2, 4);
        let c = loaded(&mut g, "runner", 2);
        g.set_game_rule(Rule::PlayerMovementCheck, RuleValue::Bool(check));
        let start = player(&g, &c).position;
        let target = at(start.x + 40.0, start.y, start.z);
        c.send(ClientAction::Move {
            position: Some(target),
            rotation: None,
            on_ground: true,
        });
        step(&mut g);
        let now = player(&g, &c).position;
        assert_eq!(now == target, !check, "check {check}");
    }
}

#[test]
fn the_sleeping_percentage_and_respawn_radius_rules_seed_from_the_config() {
    let g = game_with(
        CoreConfig {
            players_sleeping_percentage: 50,
            spawn_radius: 4,
            ..config(2, 2)
        },
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    assert_eq!(g.rule_int(Rule::PlayersSleepingPercentage), 50);
    assert_eq!(g.rule_int(Rule::RespawnRadius), 4);
}

#[test]
fn the_wandering_trader_countdown_and_chance_are_saved_with_the_world() {
    let state = MemState::default();
    let make = |state: &MemState| {
        game_with(
            config(4, 4),
            Arc::new(FlatGenerator),
            Box::new(NullStorage),
            Box::new(state.clone()),
        )
    };
    let mut g = make(&state);
    g.mob_world.trader.spawn_delay = 12_345;
    g.mob_world.trader.spawn_chance = 50;
    CoreApi::save_all(&mut g);
    g.shutdown("bye");
    let saved = state.inner.lock().unwrap().world.clone().unwrap();
    assert_eq!(saved.wandering_trader, Some((12_345, 50)));
    let g2 = make(&state);
    assert_eq!(g2.mob_world.trader.spawn_delay, 12_345);
    assert_eq!(g2.mob_world.trader.spawn_chance, 50);
}

#[test]
fn game_rule_packet_requires_operator_and_ignores_invalid_values() {
    let mut g = game(4, 4);
    let admin = op_client(&mut g, "admin");
    let guest = loaded(&mut g, "guest", 2);
    guest.send(ClientAction::SetGameRules(vec![("minecraft:keep_inventory".into(), "true".into())]));
    step(&mut g);
    assert_eq!(g.world.rules.get(Rule::KeepInventory), RuleValue::Bool(false));
    admin.send(ClientAction::SetGameRules(vec![("minecraft:keep_inventory".into(), "true".into()), ("minecraft:keep_inventory".into(), "invalid".into())]));
    step(&mut g);
    assert_eq!(g.world.rules.get(Rule::KeepInventory), RuleValue::Bool(true));
}

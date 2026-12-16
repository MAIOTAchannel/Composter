//! The dedicated server settings that act on the game (`game/server_settings.rs`).

use composter_world::Difficulty;

use super::*;
use crate::ServerResourcePack;
use crate::session::ResourcePackStatus;

fn game_cfg(change: impl FnOnce(&mut CoreConfig)) -> Game {
    let mut cfg = config(4, 4);
    change(&mut cfg);
    game_with(
        cfg,
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    )
}

fn join_flag(c: &mut Client) -> (bool, Difficulty) {
    c.drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Join(info) => Some((info.hardcore, info.difficulty)),
            _ => None,
        })
        .expect("a join update")
}

#[test]
fn hardcore_is_announced_forces_hard_and_respawns_into_spectator() {
    let mut g = game_cfg(|c| c.hardcore = true);
    let mut c = join(&mut g, "alice", 2);
    step(&mut g);
    assert_eq!(join_flag(&mut c), (true, Difficulty::Hard));
    c.send(ClientAction::Loaded);
    step(&mut g);
    let i = index_of(&g, &c);
    assert!(g.api_set_health(i, 0.0));
    step(&mut g);
    c.send(ClientAction::Respawn);
    step(&mut g);
    assert_eq!(player(&g, &c).game_mode, GameMode::Spectator);
    assert!(!g.rule(composter_world::gamerules::Rule::SpectatorsGenerateChunks));
}

#[test]
fn a_normal_server_respawns_in_the_same_mode() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    assert!(g.api_set_health(i, 0.0));
    step(&mut g);
    c.send(ClientAction::Respawn);
    step(&mut g);
    assert_eq!(player(&g, &c).game_mode, GameMode::Survival);
}

#[test]
fn the_difficulty_setting_is_applied_at_start() {
    let g = game_cfg(|c| c.difficulty = Some(Difficulty::Peaceful));
    assert_eq!(g.world.difficulty, Difficulty::Peaceful);
    let g = game_cfg(|c| {
        c.difficulty = Some(Difficulty::Peaceful);
        c.hardcore = true;
    });
    assert_eq!(g.world.difficulty, Difficulty::Hard);
}

#[test]
fn idle_players_are_kicked_after_the_timeout_and_activity_resets_it() {
    let mut g = game_cfg(|c| c.player_idle_timeout = 1);
    let mut c = loaded(&mut g, "alice", 2);
    c.drain();
    for _ in 0..1000 {
        step(&mut g);
    }
    // Activity (a swing) restarts the minute.
    c.send(ClientAction::SwingArm);
    step(&mut g);
    for _ in 0..1000 {
        step(&mut g);
    }
    assert!(disconnects(&c.drain()).is_empty());
    for _ in 0..300 {
        step(&mut g);
    }
    assert_eq!(disconnects(&c.drain()), ["You have been idle for too long!"]);
}

#[test]
fn a_zero_timeout_never_kicks() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    c.drain();
    for _ in 0..1500 {
        step(&mut g);
    }
    assert!(disconnects(&c.drain()).is_empty());
}

fn hover(g: &mut Game, c: &Client, ticks: usize) {
    player_mut(g, c).position = Position { x: 0.5, y: 100.0, z: 0.5 };
    for _ in 0..ticks {
        // The connection closes once the player is kicked.
        let _ = c.actions.try_send(ClientAction::Move {
            position: Some(Position { x: 0.5, y: 100.0, z: 0.5 }),
            rotation: None,
            on_ground: false,
        });
        step(g);
    }
}

#[test]
fn hovering_in_survival_gets_the_player_kicked_unless_flight_is_allowed() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    c.drain();
    hover(&mut g, &c, 90);
    assert_eq!(disconnects(&c.drain()), ["Flying is not enabled on this server"]);

    let mut g = game_cfg(|c| c.allow_flight = true);
    let mut c = loaded(&mut g, "alice", 2);
    c.drain();
    hover(&mut g, &c, 90);
    assert!(disconnects(&c.drain()).is_empty());

    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Creative);
    c.drain();
    hover(&mut g, &c, 90);
    assert!(disconnects(&c.drain()).is_empty());
}

#[test]
fn standing_on_the_ground_is_not_floating() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    c.drain();
    for _ in 0..120 {
        c.mv(0.5);
        step(&mut g);
    }
    assert!(disconnects(&c.drain()).is_empty());
}

#[test]
fn the_server_stops_ticking_after_it_was_empty_for_the_configured_time() {
    let mut g = game_cfg(|c| c.pause_when_empty_seconds = 1);
    for _ in 0..19 {
        step(&mut g);
    }
    let before = g.ticks;
    for _ in 0..40 {
        step(&mut g);
    }
    assert!(g.ticks <= before + 2, "paused: {} -> {}", before, g.ticks);
    // Somebody joins: it runs again.
    let _c = loaded(&mut g, "alice", 2);
    let resumed = g.ticks;
    for _ in 0..5 {
        step(&mut g);
    }
    assert!(g.ticks > resumed + 2);
}

#[test]
fn joining_while_paused_completes_pending_join_through_tick() {
    let mut g = game_cfg(|c| c.pause_when_empty_seconds = 1);
    for _ in 0..40 {
        step(&mut g);
    }
    let paused_ticks = g.ticks;
    for _ in 0..5 {
        step(&mut g);
    }
    assert_eq!(g.ticks, paused_ticks, "server should stay paused while empty");

    let uuid = fresh_uuid();
    let (reply, mut rx) = oneshot::channel();
    g.join(JoinRequest {
        address: None,
        profile: profile("alice", uuid),
        view_distance: 2,
        reply,
    });
    let connection = rx.try_recv().expect("reply").expect("join accepted");
    assert_eq!(g.pending_joins.len(), 1);
    assert!(g.players.is_empty());

    let mut c = Client {
        uuid,
        actions: connection.actions,
        updates: connection.updates,
    };
    settle(&mut g);

    assert!(g.pending_joins.is_empty());
    assert_eq!(g.players.len(), 1);
    assert!(g.ticks > paused_ticks);
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::Join(_))));
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::ChunkLoad(_))));
}

#[test]
fn abandoned_pending_join_while_paused_is_cleaned_up_and_re_pauses() {
    let mut g = game_cfg(|c| c.pause_when_empty_seconds = 1);
    for _ in 0..40 {
        step(&mut g);
    }

    let bob_id = fresh_uuid();
    let (reply, mut rx) = oneshot::channel();
    g.join(JoinRequest {
        address: None,
        profile: profile("bob", bob_id),
        view_distance: 2,
        reply,
    });
    let connection = rx.try_recv().expect("reply").expect("join accepted");
    drop(connection);

    settle(&mut g);
    assert!(g.pending_joins.is_empty());
    assert!(g.players.is_empty());

    for _ in 0..40 {
        step(&mut g);
    }
    let before = g.ticks;
    for _ in 0..10 {
        step(&mut g);
    }
    assert_eq!(g.ticks, before, "server should re-pause after abandoned join");

    let (reply2, mut rx2) = oneshot::channel();
    g.join(JoinRequest {
        address: None,
        profile: profile("bob", bob_id),
        view_distance: 2,
        reply: reply2,
    });
    let _connection2 = rx2.try_recv().expect("reply").expect("rejoin accepted");
    settle(&mut g);
    assert_eq!(g.players.len(), 1);
}

#[test]
fn without_the_setting_the_empty_server_keeps_ticking() {
    let mut g = game(4, 4);
    for _ in 0..100 {
        step(&mut g);
    }
    assert!(g.ticks >= 100);
}

fn said_all(c: &mut Client) -> Vec<String> {
    c.drain()
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::SystemMessage(m) => Some(m),
            _ => None,
        })
        .collect()
}

#[test]
fn enforce_whitelist_decides_whether_turning_the_whitelist_on_kicks_unlisted_players() {
    for enforce in [false, true] {
        let mut g = game_cfg(|c| c.enforce_whitelist = enforce);
        let mut admin = loaded(&mut g, "admin", 2);
        CoreApi::set_op(&mut g, admin.uuid, "admin", true);
        let mut guest = loaded(&mut g, "guest", 2);
        admin.drain();
        guest.drain();
        player_mut(&mut g, &admin).spam = 0;
        admin.send(ClientAction::Command("whitelist on".into()));
        step(&mut g);
        assert!(said_all(&mut admin).contains(&"Whitelist is now turned on".to_string()));
        assert_eq!(
            disconnects(&guest.drain()),
            if enforce { vec!["You are not white-listed on this server!"] } else { Vec::<&str>::new() },
            "enforce {enforce}"
        );
        // Operators are never refused.
        assert!(disconnects(&admin.drain()).is_empty());
    }
}

#[test]
fn the_whitelist_can_start_on() {
    let g = game_cfg(|c| c.white_list = true);
    assert!(g.not_whitelisted(uuid::Uuid::from_u128(9), "stranger"));
    let g = game(4, 4);
    assert!(!g.not_whitelisted(uuid::Uuid::from_u128(9), "stranger"));
}

fn pack(required: bool) -> ServerResourcePack {
    ServerResourcePack {
        id: uuid::Uuid::from_u128(77),
        url: "https://example.invalid/pack.zip".into(),
        hash: "0123456789abcdef0123456789abcdef01234567".into(),
        required,
        prompt: Some("Please".into()),
    }
}

#[test]
fn the_server_resource_pack_is_pushed_on_join_and_declining_a_required_one_kicks() {
    let mut g = game_cfg(|c| c.resource_pack = Some(pack(true)));
    let mut c = join(&mut g, "alice", 2);
    step(&mut g);
    let pushed = c.drain().into_iter().any(|u| {
        matches!(&u, ViewUpdate::ResourcePack { id, required: true, url, .. }
            if *id == uuid::Uuid::from_u128(77) && url.ends_with("pack.zip"))
    });
    assert!(pushed);
    c.send(ClientAction::ResourcePackStatus {
        pack: uuid::Uuid::from_u128(77),
        status: ResourcePackStatus::Accepted,
    });
    step(&mut g);
    assert!(disconnects(&c.drain()).is_empty());
    c.send(ClientAction::ResourcePackStatus {
        pack: uuid::Uuid::from_u128(77),
        status: ResourcePackStatus::Declined,
    });
    step(&mut g);
    assert_eq!(disconnects(&c.drain()), ["Server requires a custom resource pack"]);
}

#[test]
fn declining_an_optional_pack_is_fine_and_no_pack_pushes_nothing() {
    let mut g = game_cfg(|c| c.resource_pack = Some(pack(false)));
    let mut c = join(&mut g, "alice", 2);
    step(&mut g);
    c.send(ClientAction::ResourcePackStatus {
        pack: uuid::Uuid::from_u128(77),
        status: ResourcePackStatus::Declined,
    });
    step(&mut g);
    assert!(disconnects(&c.drain()).is_empty());
    let mut g = game(4, 4);
    let mut c = join(&mut g, "bob", 2);
    step(&mut g);
    assert!(!c.drain().iter().any(|u| matches!(u, ViewUpdate::ResourcePack { .. })));
}

// ---- permission levels, broadcasts, spam, packs, chained updates ----

fn say_cmd(g: &mut Game, c: &mut Client, line: &str) -> Vec<String> {
    player_mut(g, c).spam = 0;
    player_mut(g, c).command_spam = 0;
    c.drain();
    c.send(ClientAction::Command(line.to_string()));
    step(g);
    said_all(c)
}

#[test]
fn op_permission_level_limits_what_an_operator_may_run() {
    let mut g = game_cfg(|c| c.op_permission_level = 2);
    let mut admin = loaded(&mut g, "admin", 2);
    CoreApi::set_op(&mut g, admin.uuid, "admin", true);
    admin.drain();
    assert!(!say_cmd(&mut g, &mut admin, "stop").is_empty(), "stop needs level 4");
    assert!(!g.shutdown_requested);
    let said = say_cmd(&mut g, &mut admin, "time set day");
    assert!(said.iter().all(|m| !m.contains("permission")), "{said:?}");
    let names: Vec<String> = g.commands_for(true).into_iter().map(|c| c.name).collect();
    assert!(names.contains(&"time".to_string()) && !names.contains(&"stop".to_string()));
    let mut g = game(4, 4);
    let names: Vec<String> = g.commands_for(true).into_iter().map(|c| c.name).collect();
    assert!(names.contains(&"stop".to_string()));
    let _ = &mut g;
}

#[test]
fn the_permission_level_is_sent_to_the_client() {
    let mut g = game_cfg(|c| c.op_permission_level = 3);
    let mut admin = loaded(&mut g, "admin", 2);
    admin.drain();
    CoreApi::set_op(&mut g, admin.uuid, "admin", true);
    step(&mut g);
    assert!(admin.drain().iter().any(|u| matches!(u, ViewUpdate::PermissionLevel(3))));
}

#[test]
fn function_permission_level_caps_function_lines() {
    let g = game_cfg(|c| c.function_permission_level = 3);
    assert!(g.check_function_line("ban alice").is_ok(), "ban is level 3");
    assert!(g.check_function_line("stop").is_err(), "stop is level 4");
    let g = game(4, 4);
    assert!(g.check_function_line("ban alice").is_err(), "the default level is 2");
    assert!(g.check_function_line("time set day").is_ok());
}

#[test]
fn console_and_rcon_feedback_reaches_operators_only_when_broadcast() {
    for (console, rcon) in [(true, true), (false, false), (true, false)] {
        let mut g = game_cfg(|c| {
            c.broadcast_console_to_ops = console;
            c.broadcast_rcon_to_ops = rcon;
        });
        let mut admin = loaded(&mut g, "admin", 2);
        CoreApi::set_op(&mut g, admin.uuid, "admin", true);
        step(&mut g);
        admin.drain();
        g.run_core_command(CommandSource::Console, "bossbar add test:one One");
        assert_eq!(said_all(&mut admin).iter().any(|m| m.starts_with("[Server:")), console);
        g.rcon_command("bossbar add test:two Two");
        assert_eq!(said_all(&mut admin).iter().any(|m| m.starts_with("[Server:")), rcon);
    }
}

#[test]
fn chat_spam_kicks_past_the_threshold_but_not_operators() {
    let mut g = game_cfg(|c| c.chat_spam_threshold_seconds = 1);
    let mut c = loaded(&mut g, "alice", 2);
    c.drain();
    for _ in 0..3 {
        c.send(ClientAction::Chat("hi".into()));
    }
    step(&mut g);
    assert_eq!(disconnects(&c.drain()), ["Kicked for spamming"]);
    let mut g = game_cfg(|c| c.chat_spam_threshold_seconds = 1);
    let mut c = loaded(&mut g, "bob", 2);
    CoreApi::set_op(&mut g, c.uuid, "bob", true);
    c.drain();
    for _ in 0..3 {
        c.send(ClientAction::Chat("hi".into()));
    }
    step(&mut g);
    assert!(disconnects(&c.drain()).is_empty());
    // 0 turns the throttle off.
    let mut g = game_cfg(|c| c.chat_spam_threshold_seconds = 0);
    let mut c = loaded(&mut g, "carol", 2);
    c.drain();
    for _ in 0..30 {
        c.send(ClientAction::Chat("hi".into()));
    }
    step(&mut g);
    assert!(disconnects(&c.drain()).is_empty());
}

#[test]
fn command_spam_has_its_own_threshold() {
    let mut g = game_cfg(|c| {
        c.command_spam_threshold_seconds = 1;
        c.chat_spam_threshold_seconds = 100;
    });
    let mut c = loaded(&mut g, "alice", 2);
    c.drain();
    for _ in 0..3 {
        c.send(ClientAction::Chat("hi".into()));
        c.send(ClientAction::Command("list".into()));
    }
    step(&mut g);
    assert_eq!(disconnects(&c.drain()), ["Kicked for spamming"]);
    let mut g = game_cfg(|c| {
        c.command_spam_threshold_seconds = 100;
        c.chat_spam_threshold_seconds = 1;
    });
    let mut c = loaded(&mut g, "bob", 2);
    c.drain();
    for _ in 0..3 {
        c.send(ClientAction::Command("list".into()));
    }
    step(&mut g);
    assert!(disconnects(&c.drain()).is_empty(), "commands do not count against the chat threshold");
}

#[test]
fn initial_packs_become_the_selection_of_a_new_world() {
    let g = game_cfg(|c| {
        c.initial_enabled_packs = vec!["vanilla".into(), "file/extra".into()];
        c.initial_disabled_packs = vec!["file/old".into()];
    });
    let mut g = g;
    g.restore_initial_datapacks();
    let selection = g.funcs.selection.clone().expect("a selection");
    assert_eq!(selection.enabled, ["vanilla", "file/extra"]);
    assert_eq!(selection.disabled, ["file/old"]);
}

#[test]
fn a_cascade_past_the_chained_update_limit_skips_the_rest() {
    let mut g = game_cfg(|c| c.max_chained_neighbor_updates = 3);
    for x in 0..10 {
        g.queue_circuit_for_test(BlockPos::new(x, -60, 0));
    }
    g.settle_circuits();
    assert_eq!(g.queued_circuits_for_test(), 0, "the rest was dropped");
    let mut g = game_cfg(|c| c.max_chained_neighbor_updates = -1);
    for x in 0..10 {
        g.queue_circuit_for_test(BlockPos::new(x, -60, 0));
    }
    g.settle_circuits();
    assert_eq!(g.queued_circuits_for_test(), 0, "everything was processed");
}

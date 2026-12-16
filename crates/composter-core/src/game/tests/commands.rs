//! Tests for built-in core commands, permissions, `ViewUpdate::Commands`,
//! case-insensitive duplicate login rejection, and bounded chunk application per tick.

use std::sync::atomic::AtomicUsize;

use super::*;
use crate::extension::DamageCause;
use crate::session::{CommandInfo, OFFHAND_SLOT};

fn run_cmd(g: &mut Game, c: &Client, line: &str) {
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
}

fn command_names(updates: &[ViewUpdate]) -> Option<Vec<String>> {
    updates.iter().rev().find_map(|u| match u {
        ViewUpdate::Commands(list) => Some(list.iter().map(|c| c.name.clone()).collect()),
        _ => None,
    })
}

fn make_op(g: &mut Game, c: &mut Client) {
    let name = player(g, c).profile.name.clone();
    CoreApi::set_op(g, c.uuid, &name, true);
    c.drain();
}

#[test]
fn assisted_camera_requires_a_live_bedrock_grant_and_follows_the_selector() {
    use crate::session::BedrockFeedback as Feedback;
    let mut g = game(4, 4);
    let mut admin = loaded(&mut g, "Admin", 2);
    let mut guest = loaded(&mut g, "Guest", 2);
    let mut java = loaded(&mut g, "Java", 2);
    for client in [&admin, &guest] {
        player_mut(&mut g, client).profile.edition = Edition::Bedrock;
    }
    let camera = "camera @a set mcs:assisted_first_person";
    let selected = |events: Vec<ViewUpdate>| {
        events.iter().any(|e| matches!(e, ViewUpdate::BedrockFeedback(Feedback::AssistCamera(true))))
    };
    make_op(&mut g, &mut admin);
    make_op(&mut g, &mut java);
    let offered = |g: &Game, client: &Client| {
        g.commands_for_player(player(g, client))
            .iter()
            .filter(|cmd| matches!(cmd.name.as_str(), "camera" | "aimassist"))
            .count()
    };
    assert_eq!(offered(&g, &java), 0);
    assert_eq!(offered(&g, &guest), 0);
    assert_eq!(offered(&g, &admin), 2);
    let previous_level = g.config.op_permission_level;
    g.config.op_permission_level = 1;
    assert_eq!(offered(&g, &admin), 0);
    run_cmd(&mut g, &admin, "aimassist Guest set 30 35 8 angle");
    assert!(!player(&g, &guest).bedrock_assist_granted);
    g.config.op_permission_level = previous_level;
    run_cmd(&mut g, &admin, camera);
    assert!(!selected(guest.drain()));
    run_cmd(&mut g, &admin, "aimassist Guest set 30 35 8 angle");
    assert!(player(&g, &guest).bedrock_assist_granted);
    run_cmd(&mut g, &guest, camera);
    assert!(!selected(guest.drain()), "a grant does not make its recipient an operator");
    run_cmd(&mut g, &admin, "camera Guest set unknown:preset");
    assert!(!selected(guest.drain()));
    run_cmd(&mut g, &admin, camera);
    assert!(selected(guest.drain()));
    assert!(!selected(admin.drain()));
    assert!(!selected(java.drain()));
    player_mut(&mut g, &guest).camera = Some(9);
    g.console_command(camera);
    assert!(!selected(guest.drain()), "do not replace a spectator attachment");
    player_mut(&mut g, &guest).camera = None;
    g.console_command("aimassist @a clear");
    g.console_command(camera);
    assert!(!selected(guest.drain()));
    assert!(!player(&g, &guest).bedrock_assist_granted);
}

#[test]
fn recipe_command_changes_only_selected_players_and_saved_discoveries() {
    let mut g = game(4, 4);
    let mut admin = loaded(&mut g, "Admin", 2);
    let mut guest = loaded(&mut g, "Guest", 2);
    admin.drain();
    guest.drain();
    run_cmd(&mut g, &guest, "recipe give @s minecraft:stick");
    // The crafting table recipe is known from the start (`recipes/decorations/crafting_table`
    // completes on the first tick); the command of a non-operator changes nothing.
    let start = std::collections::BTreeSet::from(["minecraft:crafting_table".to_owned()]);
    assert_eq!(player(&g, &guest).recipe_book.known, start);

    make_op(&mut g, &mut admin);
    run_cmd(&mut g, &admin, "recipe give Guest stick");
    let granted = guest.drain();
    assert!(granted.iter().any(|update| matches!(update,
        ViewUpdate::RecipeBookAdd { recipes, initial: false }
            if recipes == &[("minecraft:stick".to_owned(), true)])));
    assert_eq!(player(&g, &admin).recipe_book.known, start);
    let saved = super::super::players::player_data(player(&g, &guest));
    assert!(saved.recipe_book.known.contains("minecraft:stick"));
    assert!(saved.recipe_book.highlighted.contains("minecraft:stick"));

    guest.send(ClientAction::RecipeBookSeen("minecraft:stick".to_owned()));
    step(&mut g);
    assert_eq!(player(&g, &guest).recipe_book.highlighted, start);
    run_cmd(&mut g, &admin, "recipe give Guest stick");
    assert!(
        !guest
            .drain()
            .iter()
            .any(|v| matches!(v, ViewUpdate::RecipeBookAdd { .. }))
    );
    run_cmd(&mut g, &admin, "recipe take @a *");
    assert!(guest.drain().iter().any(|v| matches!(v,
        ViewUpdate::RecipeBookRemove(names)
            if names.contains(&"minecraft:stick".to_owned()))));
    assert!(player(&g, &guest).recipe_book.known.is_empty());
    run_cmd(&mut g, &admin, "recipe give @a *");
    let total = composter_data::recipe_book::catalog().recipes.len();
    assert_eq!(player(&g, &admin).recipe_book.known.len(), total);
    assert_eq!(player(&g, &guest).recipe_book.known.len(), total);
}

#[test]
fn scoped_clock_rotation_difficulty_and_nested_execute_reach_players() {
    let mut g = game(4, 4);
    let mut admin = loaded(&mut g, "admin", 2);
    make_op(&mut g, &mut admin);
    g.console_command("time of minecraft:overworld pause");
    g.console_command("execute run execute run time set 2s");
    step(&mut g);
    assert_eq!(g.world.time_of_day, 40);
    g.console_command("time rate 0.5");
    g.console_command("time resume");
    step(&mut g);
    assert_eq!((g.world.time_of_day, g.world.clock.partial_tick), (40, 0.5));
    step(&mut g);
    assert_eq!(g.world.time_of_day, 41);
    g.console_command("difficulty hard");
    g.console_command("setworldspawn 1 70 3 90 -30");
    let updates = admin.drain();
    assert!(
        updates
            .iter()
            .any(|v| matches!(v, ViewUpdate::Difficulty(composter_world::Difficulty::Hard)))
    );
    assert!(updates.iter().any(|v| matches!(v,
        ViewUpdate::SpawnPosition { dimension: composter_world::Dimension::Overworld, pos, rotation }
            if *pos == BlockPos::new(1, 70, 3) && rotation.yaw == 90. && rotation.pitch == -30.
    )));
    assert_eq!(
        g.world.spawn_rotation,
        Rotation {
            yaw: 90.,
            pitch: -30.
        }
    );
}

#[test]
fn command_block_edits_obey_properties_filters_and_failed_edits_are_atomic() {
    let mut g = game(4, 4);
    let _admin = loaded(&mut g, "admin", 2);
    let pos = BlockPos::new(1, 66, 1);
    let north =
        composter_data::blocks::state_from_properties("minecraft:oak_log", &[("axis", "x")]).unwrap();
    g.console_command("fill 1 66 1 3 68 3 minecraft:oak_log[axis=x]");
    assert_eq!(g.block_at(pos), Some(north));
    let center = BlockPos::new(2, 67, 2);
    g.console_command("fill 1 66 1 3 68 3 stone hollow");
    assert_eq!(g.block_at(center), Some(composter_world::BlockState::AIR));
    g.console_command("setblock 2 67 2 minecraft:oak_log[axis=x] keep");
    g.console_command("fill 1 66 1 3 68 3 dirt replace oak_log[axis=z]");
    assert_eq!(g.block_at(center), Some(north));
    g.console_command("fill 1 66 1 3 68 3 dirt replace oak_log[axis=x]");
    assert_eq!(
        composter_data::blocks::name(g.block_at(center).unwrap()),
        Some("minecraft:dirt")
    );
    g.console_command("fill 2 67 2 300 90 300 air");
    assert_eq!(
        composter_data::blocks::name(g.block_at(center).unwrap()),
        Some("minecraft:dirt")
    );
}

#[test]
fn give_preserves_named_components_and_rejects_an_invalid_stack() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "admin", 2);
    make_op(&mut g, &mut c);
    run_cmd(
        &mut g,
        &c,
        r#"give @s diamond_sword[custom_name='My Blade',damage=7,lore=["line, one"],enchantments={'minecraft:sharpness':2},unbreakable={}] 1"#,
    );
    let stack = slot_of(&g, &c, Slot::Inventory(0)).unwrap();
    let meta = stack.meta.unwrap();
    assert_eq!(stack.damage, 7);
    assert_eq!(meta.custom_name.as_deref(), Some("My Blade"));
    assert_eq!(meta.lore, ["line, one"]);
    assert!(meta.unbreakable);
    assert_eq!(meta.enchantments[0].level, 2);
    run_cmd(&mut g, &c, "give @s stone[damage=20]");
    assert!(slot_of(&g, &c, Slot::Inventory(1)).is_none());
}

#[test]
fn summoned_entities_can_be_picked_and_killed_by_type() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "admin", 2);
    make_op(&mut g, &mut c);
    set_mode(&mut g, &c, GameMode::Creative);
    run_cmd(&mut g, &c, "summon minecraft:pig ~2 ~ ~");
    let (&id, mob) = g.mobs.iter().next().expect("living pig spawned");
    assert_eq!(
        composter_data::entities::name(mob.appearance().kind),
        Some("minecraft:pig")
    );
    c.send(ClientAction::PickEntity(id));
    step(&mut g);
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:pig_spawn_egg", 1)
    );
    run_cmd(&mut g, &c, "kill @e[type=minecraft:pig]");
    assert_eq!(g.mobs[&id].appearance().health, 0.);
}

#[test]
fn clearing_tag_counts_without_mutation_and_honours_a_per_player_limit() {
    let mut g = game(4, 4);
    let mut admin = loaded(&mut g, "admin", 2);
    let other = loaded(&mut g, "other", 2);
    make_op(&mut g, &mut admin);
    run_cmd(&mut g, &admin, "give @a oak_log 7");
    admin.drain();
    run_cmd(&mut g, &admin, "clear @a #minecraft:logs 0");
    assert_eq!(messages(&admin.drain()), vec!["Found 14 matching item(s) on 2 players"]);
    run_cmd(&mut g, &admin, "clear @a #logs 3");
    for c in [&admin, &other] {
        assert_eq!(
            slot_of(&g, c, Slot::Inventory(0)),
            some_stack("minecraft:oak_log", 4)
        );
    }
}

#[test]
fn server_checks_game_mode_shortcuts_and_pick_block_against_player_state() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "player", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    c.send(ClientAction::RequestGameMode(GameMode::Creative));
    step(&mut g);
    assert_eq!(player(&g, &c).game_mode, GameMode::Survival);
    make_op(&mut g, &mut c);
    let origin = player(&g, &c).position;
    let pos = BlockPos::new(
        origin.x.floor() as i32 + 2,
        origin.y.floor() as i32,
        origin.z.floor() as i32,
    );
    CoreApi::set_block(
        &mut g,
        pos,
        composter_data::blocks::default_state("minecraft:stone").unwrap(),
    );
    c.send(ClientAction::PickBlock(pos));
    step(&mut g);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), None);
    c.send(ClientAction::RequestGameMode(GameMode::Creative));
    step(&mut g);
    assert_eq!(player(&g, &c).game_mode, GameMode::Creative);
    c.send(ClientAction::PickBlock(pos));
    step(&mut g);
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 1)
    );
}

#[test]
fn non_op_permissions_and_commands_list() {
    let mut g = game(4, 4);
    let mut alice = join(&mut g, "alice", 2);
    let init = alice.drain();
    let names = command_names(&init).expect("initial Commands update");
    for allowed in ["help", "list", "me", "msg", "tell", "w"] {
        assert!(names.contains(&allowed.to_string()), "missing {allowed}");
    }
    for op_only in [
        "clear",
        "deop",
        "gamemode",
        "give",
        "kick",
        "kill",
        "op",
        "save-all",
        "say",
        "seed",
        "setworldspawn",
        "stop",
        "teleport",
        "time",
        "tp",
    ] {
        assert!(
            !names.contains(&op_only.to_string()),
            "unexpected {op_only}"
        );
    }
    // Sorted and deduplicated.
    let mut sorted = names.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(names, sorted);

    alice.send(ClientAction::Loaded);
    settle(&mut g);
    alice.drain();

    // Attempting op-only commands yields permission error, NOT "Unknown command".
    for cmd in [
        "stop",
        "save-all",
        "say hi",
        "seed",
        "gamemode creative",
        "tp 0 0 0",
        "teleport 0 0 0",
        "give alice stone 1",
        "clear",
        "time query day",
        "kill",
        "kick alice",
        "op alice",
        "deop alice",
        "setworldspawn",
    ] {
        // Send at most one command per second. The independent spam threshold
        // is tested in server_settings; this exercises every permission check.
        for _ in 0..20 {
            step(&mut g);
        }
        run_cmd(&mut g, &alice, cmd);
        let msgs = messages(&alice.drain());
        assert_eq!(
            msgs,
            vec!["You do not have permission to use this command"],
            "command `{cmd}`"
        );
        assert!(!g.shutdown_requested());
    }

    // Granting op via CoreApi::set_op re-sends ViewUpdate::Commands with all core commands.
    CoreApi::set_op(&mut g, alice.uuid, "alice", true);
    let updates = alice.drain();
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::Op(true))));
    let op_names = command_names(&updates).expect("Commands resent on set_op(true)");
    assert!(op_names.contains(&"stop".to_string()));
    assert!(op_names.contains(&"gamemode".to_string()));
    assert!(op_names.contains(&"setworldspawn".to_string()));

    // Revoking op re-sends ViewUpdate::Commands without op-only commands.
    CoreApi::set_op(&mut g, alice.uuid, "alice", false);
    let updates = alice.drain();
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::Op(false))));
    let non_op_names = command_names(&updates).expect("Commands resent on set_op(false)");
    assert!(!non_op_names.contains(&"stop".to_string()));
    assert!(non_op_names.contains(&"list".to_string()));
}

#[test]
fn extension_commands_merge_deduplicate_and_sort_per_player() {
    let mut g = game(4, 4);
    let mut op_client = loaded(&mut g, "admin", 2);
    let mut plain = loaded(&mut g, "bob", 2);
    make_op(&mut g, &mut op_client);
    plain.drain();

    CoreApi::set_commands(
        &mut g,
        vec![
            CommandInfo {
                name: "zebra".into(),
                description: "z".into(),
                is_extension: true,
                requires_permission: false,
            },
            CommandInfo {
                name: "list".into(),
                description: "custom list".into(),
                is_extension: true,
                requires_permission: false,
            },
            CommandInfo {
                name: "alpha".into(),
                description: "a".into(),
                is_extension: true,
                requires_permission: false,
            },
        ],
    );

    let op_list = op_client
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Commands(c) => Some(c),
            _ => None,
        })
        .unwrap();
    let plain_list = plain
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Commands(c) => Some(c),
            _ => None,
        })
        .unwrap();

    // Extension override of `list` replaces core description without duplicating.
    assert_eq!(plain_list.iter().filter(|c| c.name == "list").count(), 1);
    assert_eq!(
        plain_list
            .iter()
            .find(|c| c.name == "list")
            .unwrap()
            .description,
        "custom list"
    );
    assert!(plain_list.iter().any(|c| c.name == "alpha"));
    assert!(plain_list.iter().any(|c| c.name == "zebra"));
    assert!(!plain_list.iter().any(|c| c.name == "stop"));
    assert!(op_list.iter().any(|c| c.name == "stop"));
    assert!(op_list.iter().any(|c| c.name == "alpha"));
}

#[test]
fn list_say_me_msg_tell_w_and_help() {
    let mut g = game(10, 4);
    let mut alice = loaded(&mut g, "Alice", 2);
    let mut bob = loaded(&mut g, "Bob", 2);
    alice.drain();

    // list (non-op)
    run_cmd(&mut g, &alice, "list");
    assert_eq!(
        messages(&alice.drain()),
        vec!["There are 2 of a max of 10 players online: Alice, Bob"]
    );

    // me (non-op)
    run_cmd(&mut g, &alice, "me waves hello");
    assert_eq!(messages(&alice.drain()), vec!["* Alice waves hello"]);
    assert_eq!(messages(&bob.drain()), vec!["* Alice waves hello"]);
    // me with empty body
    run_cmd(&mut g, &alice, "me   ");
    assert_eq!(messages(&alice.drain()), vec!["Unknown or incomplete command. See below for error", "me<--[HERE]"]);

    // me from console
    g.console_command("me announces maintenance");
    assert_eq!(
        messages(&alice.drain()),
        vec!["* Server announces maintenance"]
    );
    assert_eq!(
        messages(&bob.drain()),
        vec!["* Server announces maintenance"]
    );

    // msg / tell / w (case-insensitive name)
    run_cmd(&mut g, &alice, "msg bob secret message");
    assert_eq!(
        messages(&alice.drain()),
        vec!["You whisper to Bob: secret message"]
    );
    assert_eq!(
        messages(&bob.drain()),
        vec!["Alice whispers to you: secret message"]
    );

    run_cmd(&mut g, &bob, "tell ALICE hi back");
    assert_eq!(
        messages(&bob.drain()),
        vec!["You whisper to Alice: hi back"]
    );
    assert_eq!(
        messages(&alice.drain()),
        vec!["Bob whispers to you: hi back"]
    );

    run_cmd(&mut g, &alice, "w @s note to self");
    assert_eq!(
        messages(&alice.drain()),
        vec![
            "Alice whispers to you: note to self",
            "You whisper to Alice: note to self",
        ]
    );
    assert!(messages(&bob.drain()).is_empty());

    // say (op & console)
    make_op(&mut g, &mut alice);
    run_cmd(&mut g, &alice, "say hello everyone");
    assert_eq!(messages(&alice.drain()), vec!["[Alice] hello everyone"]);
    assert_eq!(messages(&bob.drain()), vec!["[Alice] hello everyone"]);
    g.console_command("say server notice");
    assert_eq!(messages(&alice.drain()), vec!["[Server] server notice"]);
    assert_eq!(messages(&bob.drain()), vec!["[Server] server notice"]);

    // help (non-op vs op)
    run_cmd(&mut g, &bob, "help");
    let bob_help = messages(&bob.drain());
    assert!(bob_help.iter().any(|s| s == "/list [uuids]"), "{bob_help:?}");
    assert!(!bob_help.iter().any(|s| s.starts_with("/stop")));

    run_cmd(&mut g, &bob, "help stop");
    assert_eq!(messages(&bob.drain()), vec!["Unknown command or insufficient permissions"]);

    run_cmd(&mut g, &alice, "help gamemode");
    let gm_help = messages(&alice.drain());
    assert_eq!(gm_help.len(), 1);
    assert!(gm_help[0].starts_with("/gamemode "));

    run_cmd(&mut g, &alice, "help nonexistent");
    assert_eq!(
        messages(&alice.drain()),
        vec!["Unknown command or insufficient permissions"]
    );
}

#[test]
fn seed_time_and_setworldspawn_persist() {
    let state = MemState::default();
    let storage = MemStorage::default();
    let mut cfg = config(4, 4);
    cfg.seed = 123456789;
    let mut g = game_with(
        cfg,
        Arc::new(FlatGenerator),
        Box::new(storage),
        Box::new(state.clone()),
    );
    let mut op = loaded(&mut g, "admin", 2);
    make_op(&mut g, &mut op);

    // seed
    run_cmd(&mut g, &op, "seed");
    assert_eq!(messages(&op.drain()), vec!["Seed: [123456789]"]);

    // time set named + numeric + add + query
    run_cmd(&mut g, &op, "time set day");
    assert_eq!(g.world.time_of_day, 1001); // 1000 set during actions, +1 in advance_time
    assert_eq!(
        messages(&op.drain()),
        vec!["Set minecraft:overworld to time marker minecraft:day"]
    );

    run_cmd(&mut g, &op, "time set noon");
    assert_eq!(
        messages(&op.drain()),
        vec!["Set minecraft:overworld to time marker minecraft:noon"]
    );

    run_cmd(&mut g, &op, "time set night");
    assert_eq!(
        messages(&op.drain()),
        vec!["Set minecraft:overworld to time marker minecraft:night"]
    );

    run_cmd(&mut g, &op, "time set midnight");
    assert_eq!(
        messages(&op.drain()),
        vec!["Set minecraft:overworld to time marker minecraft:midnight"]
    );

    g.console_command("time set 25000");
    assert_eq!(g.world.time_of_day, 25000);
    g.console_command("time add 500");
    assert_eq!(g.world.time_of_day, 25500);

    run_cmd(&mut g, &op, "time query daytime");
    assert_eq!(messages(&op.drain()), vec![
        "Can't find element 'minecraft:daytime' of type 'minecraft:timeline'",
        "...ry daytime<--[HERE]",
    ]);
    player_mut(&mut g, &op).profile.edition = Edition::Bedrock;
    run_cmd(&mut g, &op, "time query daytime");
    assert_eq!(messages(&op.drain()), vec!["The time is 1501"]);
    player_mut(&mut g, &op).profile.edition = Edition::Java;
    run_cmd(&mut g, &op, "time query minecraft:day repetition");
    assert_eq!(messages(&op.drain()), vec!["Timeline minecraft:day has passed 1 repetition(s)"]);
    run_cmd(&mut g, &op, "time query gametime");
    let gt = messages(&op.drain());
    assert!(gt[0].starts_with("The game time is "));

    // Invalid time arguments
    run_cmd(&mut g, &op, "time set -5");
    assert_eq!(messages(&op.drain()), vec!["Invalid time value: -5"]);
    run_cmd(&mut g, &op, "time bogus");
    assert_eq!(
        messages(&op.drain()),
        vec!["Incorrect argument for command", "time bogus<--[HERE]"]
    );

    // setworldspawn with coords + relative + no args
    run_cmd(&mut g, &op, "setworldspawn 10 64 -20");
    assert_eq!(
        messages(&op.drain()),
        vec!["Set the world spawn point to 10, 64, -20 [0.0, 0.0] in minecraft:overworld"]
    );
    assert_eq!(
        g.world.spawn,
        Position {
            x: 10.5,
            y: 64.0,
            z: -19.5
        }
    );
    // Flush the I/O thread so the queued SaveWorld completes before we inspect MemState.
    g.chunks.save_all_blocking();
    assert_eq!(
        state.inner.lock().unwrap().world.as_ref().unwrap().spawn,
        g.world.spawn
    );

    // setworldspawn with relative coords
    run_cmd(&mut g, &op, "setworldspawn ~1 ~2 ~-3");
    let p = player(&g, &op).position;
    let ex = p.x.floor() as i32 + 1;
    let ey = p.y.floor() as i32 + 2;
    let ez = p.z.floor() as i32 - 3;
    assert_eq!(
        messages(&op.drain()),
        vec![format!("Set the world spawn point to {ex}, {ey}, {ez} [0.0, 0.0] in minecraft:overworld")]
    );

    // setworldspawn with no args uses player's block pos
    run_cmd(&mut g, &op, "setworldspawn");
    let ex = p.x.floor() as i32;
    let ey = p.y.floor() as i32;
    let ez = p.z.floor() as i32;
    assert_eq!(
        messages(&op.drain()),
        vec![format!("Set the world spawn point to {ex}, {ey}, {ez} [0.0, 0.0] in minecraft:overworld")]
    );

    // console cannot omit args or use ~
    let before = g.world.spawn;
    g.console_command("setworldspawn");
    g.console_command("setworldspawn ~ ~ ~");
    assert_eq!(g.world.spawn, before);
}

#[test]
fn gamemode_fires_event_respects_cancel_and_revalidates() {
    let cancel = Arc::new(AtomicBool::new(false));
    let kick_in_event = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(AtomicUsize::new(0));
    let (c_flag, k_flag, s_cnt) = (
        Arc::clone(&cancel),
        Arc::clone(&kick_in_event),
        Arc::clone(&seen),
    );

    let (mut g, _log) = scripted(move |api, e| {
        if let Event::PlayerGameMode {
            player, cancelled, ..
        } = e
        {
            s_cnt.fetch_add(1, Ordering::Relaxed);
            if c_flag.load(Ordering::Relaxed) {
                *cancelled = true;
            }
            if k_flag.load(Ordering::Relaxed) {
                api.kick(*player, "gone during event");
            }
        }
    });

    let mut op = loaded(&mut g, "admin", 2);
    let mut bob = loaded(&mut g, "bob", 2);
    make_op(&mut g, &mut op);

    // Normal mode change by name and numeric alias
    run_cmd(&mut g, &op, "gamemode creative");
    assert_eq!(player(&g, &op).game_mode, GameMode::Creative);
    assert_eq!(seen.load(Ordering::Relaxed), 1);
    assert_eq!(
        messages(&op.drain()),
        vec!["Set own game mode to Creative Mode"]
    );

    run_cmd(&mut g, &op, "gamemode spectator BOB");
    assert_eq!(player(&g, &bob).game_mode, GameMode::Spectator);
    assert_eq!(seen.load(Ordering::Relaxed), 2);
    assert_eq!(
        messages(&op.drain()),
        vec!["Set bob's game mode to Spectator Mode"]
    );
    assert_eq!(
        messages(&bob.drain()),
        vec!["Your game mode has been updated to Spectator Mode"]
    );

    // Cancelled by extension: mode does not change
    cancel.store(true, Ordering::Relaxed);
    run_cmd(&mut g, &op, "gamemode survival bob");
    assert_eq!(player(&g, &bob).game_mode, GameMode::Spectator);
    assert_eq!(
        messages(&op.drain()),
        vec!["Game mode change was cancelled"]
    );
    cancel.store(false, Ordering::Relaxed);

    // Target kicked during event: re-validation prevents applying mode to closing player
    kick_in_event.store(true, Ordering::Relaxed);
    run_cmd(&mut g, &op, "gamemode adventure bob");
    assert!(g.player_index(bob.uuid).is_none());
    assert_eq!(
        messages(&op.drain()),
        vec!["No player was found", "bob left the game"]
    );
}

#[test]
fn tp_and_teleport_coords_relative_and_selectors() {
    let mut g = game(4, 4);
    let mut alice = loaded(&mut g, "alice", 2);
    let mut bob = loaded(&mut g, "bob", 2);
    make_op(&mut g, &mut alice);

    // Absolute coords
    run_cmd(&mut g, &alice, "tp 100.5 -55.0 -40.25");
    assert_eq!(
        player(&g, &alice).position,
        Position {
            x: 100.5,
            y: -55.0,
            z: -40.25
        }
    );
    assert!(!teleports(&alice.drain()).is_empty());

    // Relative coords
    run_cmd(&mut g, &alice, "teleport ~-0.5 ~5 ~0.25");
    assert_eq!(
        player(&g, &alice).position,
        Position {
            x: 100.0,
            y: -50.0,
            z: -40.0
        }
    );
    alice.drain();

    // tp <who> <target>
    run_cmd(&mut g, &alice, "tp bob alice");
    assert_eq!(player(&g, &bob).position, player(&g, &alice).position);
    assert!(!teleports(&bob.drain()).is_empty());
    assert_eq!(messages(&alice.drain()), vec!["Teleported bob to alice"]);

    // tp <who> <x> <y> <z> with @a
    g.console_command("tp @a 5 10 15");
    assert_eq!(
        player(&g, &alice).position,
        Position {
            x: 5.5,
            y: 10.0,
            z: 15.5
        }
    );
    assert_eq!(player(&g, &bob).position, player(&g, &alice).position);
    alice.drain();
    bob.drain();

    // @p from player selects nearest (self at distance 0)
    run_cmd(&mut g, &alice, "tp @p 1 2 3");
    assert_eq!(
        player(&g, &alice).position,
        Position {
            x: 1.5,
            y: 2.0,
            z: 3.5
        }
    );
    assert_eq!(
        player(&g, &bob).position,
        Position {
            x: 5.5,
            y: 10.0,
            z: 15.5
        }
    );
    alice.drain();

    // Invalid coords (NaN, inf) rejected
    run_cmd(&mut g, &alice, "tp NaN 0 0");
    assert_eq!(messages(&alice.drain()), vec!["Invalid coordinate: NaN"]);
    run_cmd(&mut g, &alice, "tp inf 0 0");
    assert_eq!(messages(&alice.drain()), vec!["Invalid coordinate: inf"]);

    // Multi-player destination rejected
    run_cmd(&mut g, &alice, "tp alice @a");
    assert_eq!(
        messages(&alice.drain())[0],
        "Incorrect argument for command"
    );

    // Console cannot use @s, @p, or relative ~
    let before = player(&g, &alice).position;
    g.console_command("tp @s 0 0 0");
    g.console_command("tp @p 0 0 0");
    g.console_command("tp alice ~ ~ ~");
    assert_eq!(player(&g, &alice).position, before);
}

#[test]
fn give_and_clear_items_and_overflow() {
    let mut g = game(4, 4);
    let mut op = loaded(&mut g, "admin", 2);
    make_op(&mut g, &mut op);

    // Give without namespace and with namespace
    run_cmd(&mut g, &op, "give admin stone 10");
    assert_eq!(
        slot_of(&g, &op, Slot::Inventory(0)),
        some_stack("minecraft:stone", 10)
    );
    assert_eq!(
        messages(&op.drain()),
        vec!["Gave 10 [Stone] to admin"]
    );

    run_cmd(&mut g, &op, "give @s minecraft:dirt");
    assert_eq!(
        slot_of(&g, &op, Slot::Inventory(1)),
        some_stack("minecraft:dirt", 1)
    );
    op.drain();

    // Reject unknown item, air, 0, negative, absurd count
    for (cmd, substr) in [
        ("give admin nonexistent_widget 1", "Unknown item"),
        ("give admin minecraft:air 1", "Unknown item"),
        ("give admin stone 0", "must not be less than 1"),
        ("give admin stone -5", "must not be less than 1"),
        ("give admin stone 999999", "Can't give more than 6400 of"),
        ("give admin diamond_sword 101", "Can't give more than 100 of"),
    ] {
        run_cmd(&mut g, &op, cmd);
        let msgs = messages(&op.drain());
        assert_eq!(msgs.len(), 1, "{cmd}");
        assert!(msgs[0].contains(substr), "{cmd}: got {:?}", msgs[0]);
    }

    // Overflow drops onto ground
    let full_main = 36 * 64;
    run_cmd(
        &mut g,
        &op,
        &format!("give admin cobblestone {}", full_main + 5),
    );
    assert!(!g.items.is_empty(), "overflow dropped as item entities");
    g.items.clear(); // prevent immediate re-pickup after /clear
    op.drain();

    // Put items in offhand, cursor, and craft grid, then clear
    give(
        &mut g,
        &op,
        Slot::Inventory(OFFHAND_SLOT),
        some_stack("minecraft:torch", 3),
    );
    give(&mut g, &op, Slot::Cursor, some_stack("minecraft:stick", 2));
    give(
        &mut g,
        &op,
        Slot::Craft(0),
        some_stack("minecraft:oak_planks", 4),
    );
    op.drain();

    run_cmd(&mut g, &op, "clear");
    let clear_msgs = messages(&op.drain());
    assert!(clear_msgs[0].starts_with("Removed "));
    for s in 0..INVENTORY_SLOTS {
        assert_eq!(slot_of(&g, &op, Slot::Inventory(s)), None);
    }
    assert_eq!(slot_of(&g, &op, Slot::Cursor), None);
    assert_eq!(slot_of(&g, &op, Slot::Craft(0)), None);

    // Clearing again reports no items
    run_cmd(&mut g, &op, "clear");
    assert_eq!(
        messages(&op.drain()),
        vec!["No items were found on player admin"]
    );
}

#[test]
fn kill_kick_op_deop_save_all_and_stop() {
    let state = MemState::default();
    let storage = MemStorage::default();
    let mut g = game_with(
        config(4, 4),
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(state.clone()),
    );
    let kill_cause_seen = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&kill_cause_seen);
    let (s, _log) = script(move |_, e| {
        if let Event::PlayerDamage {
            cause: DamageCause::Kill,
            ..
        } = e
        {
            flag.store(true, Ordering::Relaxed);
        }
    });
    g.set_extension(Some(Box::new(s)));
    g.start_extension();

    let mut alice = loaded(&mut g, "alice", 2);
    let mut bob = loaded(&mut g, "bob", 2);

    // op via console
    g.console_command("op ALICE");
    assert!(player(&g, &alice).op);
    let alice_updates = alice.drain();
    assert!(
        alice_updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::Op(true)))
    );
    assert!(
        command_names(&alice_updates)
            .unwrap()
            .contains(&"stop".to_string())
    );

    // op again reports nothing changed
    run_cmd(&mut g, &alice, "op alice");
    assert_eq!(
        messages(&alice.drain()),
        vec!["Nothing changed. The player is already an operator"]
    );

    // kill bob
    run_cmd(&mut g, &alice, "kill bob");
    assert!(kill_cause_seen.load(Ordering::Relaxed));
    assert!(player(&g, &bob).dead);
    assert_eq!(messages(&alice.drain()), vec!["bob died", "Killed bob"]);
    bob.drain();

    // kick bob with custom reason
    run_cmd(&mut g, &alice, "kick bob breaking the rules");
    assert!(g.player_index(bob.uuid).is_none());
    assert_eq!(disconnects(&bob.drain()), vec!["breaking the rules"]);
    assert_eq!(
        messages(&alice.drain()),
        vec!["Kicked bob: breaking the rules", "bob left the game"]
    );

    // save-all saves dirty chunk + player + world + ops
    assert!(CoreApi::set_block(
        &mut g,
        BlockPos::new(0, -61, 0),
        BlockState::BEDROCK
    ));
    let flushes_before = storage.inner.lock().unwrap().flushes;
    let ops_saves_before = state.inner.lock().unwrap().ops_saves;
    let world_saves_before = state.inner.lock().unwrap().world_saves;
    run_cmd(&mut g, &alice, "save-all");
    assert_eq!(messages(&alice.drain()), vec![
        "Saving the game (this may take a moment!)",
        "Saved the game",
    ]);
    assert!(storage.inner.lock().unwrap().flushes > flushes_before);
    assert!(state.inner.lock().unwrap().ops_saves > ops_saves_before);
    assert!(state.inner.lock().unwrap().world_saves > world_saves_before);

    // deop self via op command
    run_cmd(&mut g, &alice, "deop alice");
    assert!(!player(&g, &alice).op);
    let updates = alice.drain();
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::Op(false))));
    assert!(
        !command_names(&updates)
            .unwrap()
            .contains(&"stop".to_string())
    );

    // stop as op sets shutdown_requested
    make_op(&mut g, &mut alice);
    assert!(!g.shutdown_requested());
    run_cmd(&mut g, &alice, "stop");
    assert!(g.shutdown_requested());
    assert_eq!(messages(&alice.drain()), vec!["Stopping the server"]);
}

#[test]
fn command_parser_is_total_and_never_panics() {
    let mut g = game(4, 4);
    let mut op = loaded(&mut g, "admin", 2);
    let mut plain = loaded(&mut g, "bob", 2);
    make_op(&mut g, &mut op);

    let weird_inputs = [
        "",
        "   \t\r\n  ",
        "/",
        "///",
        "   /   ",
        "\0",
        "tp \0 \0 \0",
        "tp NaN -NaN inf -inf",
        "tp ~NaN ~inf ~-inf",
        "tp 1e308 1e308 1e308",
        "tp ~1e308 ~1e308 ~1e308",
        "tp -1e309 0 0",
        "setworldspawn 99999999999999999999999 0 0",
        "setworldspawn ~2147483647 ~2147483647 ~2147483647",
        "setworldspawn -2147483648 -2147483648 -2147483648",
        "give admin stone 9999999999999999999999999999999",
        "give admin stone -9999999999999999999999999999999",
        "give admin stone 0",
        "give admin :::: 1",
        "give admin minecraft: 1",
        "time set 18446744073709551616",
        "time add 18446744073709551615",
        "time set -1",
        "time query",
        "gamemode",
        "gamemode 99999999999999999999",
        "gamemode creative @s extra",
        "clear @a extra",
        "kill @p extra",
        "op",
        "deop",
        "op a b",
        "msg",
        "msg bob",
        "tell @z hi",
        "w @s",
        "help a b c",
        "kick",
        "say",
        "me",
        "日本語コマンド 引数 🦀🔥",
        "say こんにちは\u{200b}世界\u{3000}テスト",
        "tp \u{00a0}1\u{2003}2\u{3000}3",
        &"a".repeat(300),
        &format!("say {}", "x".repeat(5000)),
    ];

    for input in weird_inputs {
        g.console_command(input);
        g.run_core_command(CommandSource::Console, input);
        g.run_core_command(CommandSource::Player(op.uuid), input);
        g.run_core_command(CommandSource::Player(plain.uuid), input);
        op.drain();
        plain.drain();
    }
}

#[test]
fn duplicate_name_ignoring_ascii_case_is_rejected_before_player_login() {
    let login_events = Arc::new(AtomicUsize::new(0));
    let cnt = Arc::clone(&login_events);
    let (mut g, _log) = scripted(move |_, e| {
        if matches!(e, Event::PlayerLogin { .. }) {
            cnt.fetch_add(1, Ordering::Relaxed);
        }
    });

    // 1. First player joins as Java "Alice"
    let _alice = loaded(&mut g, "Alice", 2);
    assert_eq!(login_events.load(Ordering::Relaxed), 1);

    // 2. Second login with different UUID, Bedrock edition, name "aLiCe" -> DuplicateLogin before PlayerLogin
    let (reply, mut rx) = oneshot::channel();
    g.join(JoinRequest {
        address: None,
        profile: PlayerProfile {
            uuid: fresh_uuid(),
            name: "aLiCe".into(),
            edition: Edition::Bedrock,
            properties: vec![],
            skin: None,
            bedrock_skin: None,
            skin_parts: crate::session::ALL_SKIN_PARTS,
        },
        view_distance: 2,
        reply,
    });
    assert_eq!(
        rx.try_recv().unwrap().err(),
        Some(JoinError::DuplicateLogin)
    );
    assert_eq!(
        login_events.load(Ordering::Relaxed),
        1,
        "PlayerLogin must not fire for duplicate name"
    );

    // 3. Duplicate against a pending join (before finish_join completes)
    let state = MemState::default();
    let gate = state.gate.clone();
    let mut g2 = game_with(
        config(4, 4),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state),
    );
    let login_events2 = Arc::new(AtomicUsize::new(0));
    let cnt2 = Arc::clone(&login_events2);
    let (s2, _) = script(move |_, e| {
        if matches!(e, Event::PlayerLogin { .. }) {
            cnt2.fetch_add(1, Ordering::Relaxed);
        }
    });
    g2.set_extension(Some(Box::new(s2)));
    g2.start_extension();

    gate.close();
    let (r1, mut rx1) = oneshot::channel();
    g2.join(JoinRequest {
        address: None,
        profile: profile("Charlie", fresh_uuid()),
        view_distance: 2,
        reply: r1,
    });
    let _conn1 = rx1.try_recv().unwrap().expect("first join pending");
    assert_eq!(g2.pending_joins.len(), 1);
    assert_eq!(login_events2.load(Ordering::Relaxed), 1);

    let (r2, mut rx2) = oneshot::channel();
    g2.join(JoinRequest {
        address: None,
        profile: PlayerProfile {
            uuid: fresh_uuid(),
            name: "CHARLIE".into(),
            edition: Edition::Bedrock,
            properties: vec![],
            skin: None,
            bedrock_skin: None,
            skin_parts: crate::session::ALL_SKIN_PARTS,
        },
        view_distance: 2,
        reply: r2,
    });
    assert_eq!(
        rx2.try_recv().unwrap().err(),
        Some(JoinError::DuplicateLogin)
    );
    assert_eq!(
        login_events2.load(Ordering::Relaxed),
        1,
        "PlayerLogin must not fire for pending-join duplicate name"
    );
    gate.open();
    assert!(g2.chunks.wait_idle());
}

#[test]
fn chunk_application_is_bounded_per_tick_and_priority_bypasses_cap() {
    let mut g = strict_game(4, 8);
    let mut c = join(&mut g, "alice", 8);
    c.send(ClientAction::Loaded);
    // Player requested MAX_OUTSTANDING_CHUNKS (32) > MAX_CHUNK_APPLIES_PER_TICK (24).
    assert!(g.chunks.wait_idle());
    // Tick once: at most MAX_CHUNK_APPLIES_PER_TICK chunks are inserted & sent.
    g.tick();
    let first_tick_loads = chunk_loads(&c.drain());
    assert!(
        !first_tick_loads.is_empty() && first_tick_loads.len() <= MAX_CHUNK_APPLIES_PER_TICK,
        "expected 1..={MAX_CHUNK_APPLIES_PER_TICK} loads on first tick, got {}",
        first_tick_loads.len()
    );

    // Wait for pipeline again so ready_chunks has more normal chunks queued, then issue a
    // priority extension load far away: it must complete immediately without waiting for ticks.
    assert!(g.chunks.wait_idle());
    let far = BlockPos::new(1600, -61, 1600);
    assert!(!g.chunks.is_loaded(far.chunk()));
    let state = CoreApi::block(&mut g, far);
    assert_ne!(state, BlockState::AIR);
    assert!(
        g.chunks.is_loaded(far.chunk()),
        "priority load bypassed the per-tick apply cap"
    );

    // View still converges cleanly to the full 17x17 = 289 square.
    settle(&mut g);
    assert_eq!(player(&g, &c).sent_chunks.len(), 289);
}

#[test]
fn summon_sets_the_offers_of_a_villager() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "admin", 2);
    make_op(&mut g, &mut c);
    c.drain();
    run_cmd(
        &mut g,
        &c,
        "summon minecraft:villager ~2 ~ ~ {Offers:{Recipes:[{buy:{id:\"minecraft:emerald\",count:1},sell:{id:\"minecraft:bread\",count:6},maxUses:12,xp:1,priceMultiplier:0.05f}]}}",
    );
    let (&id, _) = g.mobs.iter().next().expect("villager spawned");
    let offers = g.npc_of(id).and_then(|n| n.offers.clone()).expect("offers");
    assert_eq!(offers.len(), 1, "{:?}", messages(&c.drain()));
    assert_eq!(offers[0].max_uses, 12);
    assert_eq!(offers[0].result.count, 6);
}

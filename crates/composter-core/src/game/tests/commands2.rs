//! `/execute`, `/scoreboard`, `/team`, selectors, `/tellraw`, `/title`, `/bossbar` and the
//! smaller commands.

use super::*;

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

fn said(g: &mut Game, c: &mut Client, line: &str) -> Vec<String> {
    c.drain();
    run(g, c, line);
    messages(&c.drain())
}

#[test]
fn scoreboard_objectives_and_players_follow_vanilla_texts() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "scoreboard objectives list"),
        ["There are no objectives"]
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard objectives add kills dummy"),
        ["Created new objective [kills§r]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard objectives add kills dummy"),
        ["An objective already exists by that name"]
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard objectives add x nonsense"),
        ["Unknown criterion 'nonsense'", "...ves add x nonsense<--[HERE]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard players set Steve kills 5"),
        ["Set [kills§r] for Steve to 5"]
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard players add Steve kills 3"),
        ["Added 3 to [kills§r] for Steve (now 8)"]
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard players remove Steve kills 10"),
        ["Removed 10 from [kills§r] for Steve (now -2)"]
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard players get Steve kills"),
        ["Steve has -2 [kills§r]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard players get Alex kills"),
        ["Can't get value of kills for Alex; none is set"]
    );
    said(&mut g, &mut a, "scoreboard objectives add other dummy");
    said(&mut g, &mut a, "scoreboard players set Alex other 7");
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "scoreboard players operation Steve kills += Alex other"
        ),
        ["Set [kills§r] for Steve to 5"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "scoreboard players operation Steve kills /= Alex other"
        ),
        ["Set [kills§r] for Steve to 0"]
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard players reset Steve"),
        ["Reset all scores for Steve"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "scoreboard players operation Alex other /= Alex zero"
        ),
        ["Unknown scoreboard objective 'zero'"]
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard objectives remove kills"),
        ["Removed objective [kills§r]"]
    );
}

#[test]
fn sidebar_and_scores_reach_the_clients_as_a_snapshot() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    said(
        &mut g,
        &mut a,
        "scoreboard objectives add kills dummy \"Kills\"",
    );
    said(&mut g, &mut a, "scoreboard players set admin kills 4");
    a.drain();
    run(&mut g, &a, "scoreboard objectives setdisplay sidebar kills");
    let seen = a.drain();
    assert_eq!(
        messages(&seen),
        ["Set display slot sidebar to show objective Kills"]
    );
    let board = seen
        .iter()
        .rev()
        .find_map(|u| match u {
            ViewUpdate::Scoreboard(b) => Some(b.clone()),
            _ => None,
        })
        .expect("a scoreboard snapshot");
    assert_eq!(
        board.display.get("sidebar").map(String::as_str),
        Some("kills")
    );
    assert_eq!(board.score("admin", "kills").map(|s| s.value), Some(4));

    // A player joining later gets the board.
    let mut late = join(&mut g, "late", 2);
    settle(&mut g);
    assert!(
        late.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Scoreboard(_)))
    );
}

#[test]
fn criteria_objectives_follow_the_player() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    said(&mut g, &mut a, "scoreboard objectives add hp health");
    said(
        &mut g,
        &mut a,
        "scoreboard objectives add deaths deathCount",
    );
    step(&mut g);
    assert_eq!(
        g.world.scoreboard.score("admin", "hp").map(|s| s.value),
        Some(20)
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard players set admin hp 3"),
        ["The objective 'hp' is read-only"]
    );
    run(&mut g, &a, "kill");
    assert_eq!(
        g.world.scoreboard.score("admin", "deaths").map(|s| s.value),
        Some(1)
    );
}

#[test]
fn teams_hold_members_and_settings() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(said(&mut g, &mut a, "team add red"), ["Created team [red]"]);
    assert_eq!(
        said(&mut g, &mut a, "team add red"),
        ["A team already exists by that name"]
    );
    assert_eq!(
        said(&mut g, &mut a, "team join red admin"),
        ["Added admin to team [red]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "team modify red color red"),
        ["Updated the color for team [red] to red"]
    );
    said(&mut g, &mut a, "team modify red prefix \"[R] \"");
    assert_eq!(g.world.scoreboard.team("red").unwrap().prefix, "[R] ");
    assert_eq!(
        said(&mut g, &mut a, "team modify red friendlyFire false"),
        ["Disabled friendly fire for team [red]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "team modify red friendlyFire false"),
        ["Nothing changed. Friendly fire is already disabled for that team"]
    );
    assert_eq!(
        said(&mut g, &mut a, "team list red"),
        ["Team [red] has 1 member(s): admin"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "execute if entity @a[team=red] run say in team"
        ),
        ["[admin] in team"]
    );
    assert_eq!(
        said(&mut g, &mut a, "team leave admin"),
        ["Removed admin from any team"]
    );
    assert_eq!(
        said(&mut g, &mut a, "team remove red"),
        ["Removed team [red]"]
    );
}

#[test]
fn selectors_filter_by_arguments() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let mut b = loaded(&mut g, "bob", 2);
    b.drain();
    a.drain();
    run(&mut g, &a, "tag bob add friend");
    run(&mut g, &a, "scoreboard objectives add pts dummy");
    run(&mut g, &a, "scoreboard players set bob pts 12");
    for (selector, expected) in [
        ("@a", 2),
        ("@a[tag=friend]", 1),
        ("@a[tag=!friend]", 1),
        ("@a[name=bob]", 1),
        ("@a[name=!bob]", 1),
        ("@a[scores={pts=10..}]", 1),
        ("@a[scores={pts=..5}]", 0),
        ("@a[limit=1]", 1),
        ("@a[gamemode=creative]", 0),
        ("@e[type=minecraft:player]", 2),
        ("@e[type=!minecraft:player]", 0),
        ("@a[distance=..100]", 2),
        ("@r", 1),
        ("@p", 1),
    ] {
        let found = g
            .select(CommandSource::Player(a.uuid), selector, false)
            .map_or(0, |v| v.len());
        assert_eq!(found, expected, "{selector}");
    }
    assert_eq!(
        g.select(CommandSource::Player(a.uuid), "@a[nonsense=1]", false)
            .unwrap_err(),
        "Unknown option 'nonsense'"
    );
    assert_eq!(
        g.select(CommandSource::Player(a.uuid), "@x", false)
            .unwrap_err(),
        "Unknown selector type '@x'"
    );
    assert_eq!(
        g.select(CommandSource::Player(a.uuid), "@a[tag=nobody]", true)
            .unwrap_err(),
        "No player was found"
    );
}

#[test]
fn execute_chains_modifiers_conditions_and_store() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let mut b = loaded(&mut g, "bob", 2);
    b.drain();
    run(&mut g, &a, "scoreboard objectives add n dummy");
    run(&mut g, &a, "scoreboard players set admin n 3");
    assert_eq!(
        said(&mut g, &mut a, "execute as @a run say hi"),
        ["[admin] hi", "[bob] hi"]
    );
    // `as` changes who `@s` is; `at` the position.
    a.drain();
    run(
        &mut g,
        &a,
        "execute as bob run scoreboard players set @s n 9",
    );
    assert_eq!(
        g.world.scoreboard.score("bob", "n").map(|s| s.value),
        Some(9)
    );
    run(
        &mut g,
        &a,
        "execute store result score admin n if entity @a",
    );
    assert_eq!(
        g.world.scoreboard.score("admin", "n").map(|s| s.value),
        Some(2)
    );
    run(
        &mut g,
        &a,
        "execute store success score admin n if entity @a[name=nobody]",
    );
    assert_eq!(
        g.world.scoreboard.score("admin", "n").map(|s| s.value),
        Some(0)
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "execute if score bob n matches 5.. run say big"
        ),
        ["[admin] big"]
    );
    assert!(
        said(
            &mut g,
            &mut a,
            "execute unless score bob n matches 5.. run say big"
        )
        .is_empty()
    );
    assert_eq!(
        said(&mut g, &mut a, "execute if entity @a[name=admin]"),
        ["Test passed. Count: 1"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "execute if dimension minecraft:overworld run say ow"
        ),
        ["[admin] ow"]
    );
    assert!(
        said(
            &mut g,
            &mut a,
            "execute if dimension the_nether run say nether"
        )
        .is_empty()
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "execute positioned 0 70 0 align xyz run setblock ~ ~ ~ minecraft:stone"
        ),
        ["Changed the block at 0, 70, 0"]
    );
    assert_eq!(
        g.block_at(composter_world::BlockPos::new(0, 70, 0)).map(|s| s.0),
        Some(
            composter_data::blocks::state_from_properties("minecraft:stone", &[])
                .unwrap()
                .0
        )
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "execute if block 0 70 0 minecraft:stone run say stone"
        ),
        ["[admin] stone"]
    );
    assert_eq!(
        said(&mut g, &mut a, "execute bogus"),
        ["Incorrect argument for command", "execute bogus<--[HERE]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "execute as @a"),
        [
            "Unknown or incomplete command. See below for error",
            "...cute as @a<--[HERE]"
        ]
    );
    // Operators only.
    let mut guest = loaded(&mut g, "guest", 2);
    guest.drain();
    run(&mut g, &guest, "execute as @a run say x");
    assert_eq!(
        messages(&guest.drain()),
        ["You do not have permission to use this command"]
    );
}

#[test]
fn execute_run_keeps_the_original_operator_rights() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let mut guest = loaded(&mut g, "guest", 2);
    guest.drain();
    a.drain();
    // The guest is not an operator, and running as the guest does not make the command theirs.
    run(&mut g, &a, "execute as guest run gamemode creative @s");
    assert!(g.players[g.player_index(guest.uuid).unwrap()].game_mode == GameMode::Creative);
}

#[test]
fn execute_in_uses_the_destination_border_and_scales_relative_coordinates() {
    use composter_world::Dimension;

    let mut g = game(4, 4);
    let mut admin = op_client(&mut g, "admin");
    run(
        &mut g,
        &admin,
        "execute positioned 80.0 64 -40.0 in the_nether run worldborder center ~ ~",
    );

    let nether = g.border_of(Dimension::Nether);
    assert_eq!((nether.center_x, nether.center_z), (10.0, -5.0));
    let overworld = g.border_of(Dimension::Overworld);
    assert_eq!((overworld.center_x, overworld.center_z), (0.0, 0.0));
    assert_eq!(player_mut(&mut g, &admin).dim, Dimension::Overworld);

    assert_eq!(
        said(&mut g, &mut admin, "worldborder center 20 30"),
        ["Set the world border center to 20.00, 30.00"],
    );
    let overworld = g.border_of(Dimension::Overworld);
    assert_eq!((overworld.center_x, overworld.center_z), (20.0, 30.0));
}

#[test]
fn tellraw_and_title_render_components() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(
            &mut g,
            &mut a,
            r#"tellraw @a {"text":"Hello ","color":"red","extra":[{"text":"there","bold":true}]}"#
        ),
        ["§r§cHello §r§c§lthere§r§c§r"]
    );
    assert_eq!(said(&mut g, &mut a, "tellraw @a \"plain\""), ["plain"]);
    assert_eq!(
        said(&mut g, &mut a, "tellraw @a {oops"),
        ["Invalid chat component: Expected ':' after the key"]
    );
    a.drain();
    run(&mut g, &a, "title @a title \"Big\"");
    let seen = a.drain();
    assert!(seen.iter().any(|u| matches!(u,
        ViewUpdate::Title { title, fade_in: 10, stay: 70, fade_out: 20, .. } if title == "Big")));
    run(&mut g, &a, "title @a times 1 2 3");
    run(&mut g, &a, "title @a subtitle \"Sub\"");
    run(&mut g, &a, "title @a title \"T\"");
    let seen = a.drain();
    assert!(seen.iter().any(|u| matches!(u,
        ViewUpdate::Title { title, subtitle, fade_in: 1, stay: 2, fade_out: 3 } if title == "T" && subtitle == "Sub")));
    run(&mut g, &a, "title @a actionbar \"bar\"");
    assert!(
        a.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::ActionBar(t) if t == "bar"))
    );
    run(&mut g, &a, "title @a clear");
    assert!(
        a.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::TitleClear { reset: false }))
    );
}

#[test]
fn bossbars_are_created_changed_and_shown() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "bossbar add test \"Test bar\""),
        ["Created custom bossbar [Test bar]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "bossbar add minecraft:test x"),
        ["A bossbar already exists with the ID 'minecraft:test'"]
    );
    a.drain();
    run(&mut g, &a, "bossbar set test players @a");
    let seen = a.drain();
    assert_eq!(
        messages(&seen),
        ["Custom bossbar [Test bar] now has 1 player(s): admin"]
    );
    assert!(seen.iter().any(|u| matches!(
        u,
        ViewUpdate::BossBar {
            update: crate::session::BossBarUpdate::Add { .. },
            ..
        }
    )));
    assert_eq!(
        said(&mut g, &mut a, "bossbar set test value 40"),
        ["Custom bossbar [Test bar] has changed value to 40"]
    );
    assert_eq!(
        said(&mut g, &mut a, "bossbar get test value"),
        ["Custom bossbar [Test bar] has a value of 40"]
    );
    assert_eq!(
        said(&mut g, &mut a, "bossbar set test color purple"),
        ["Custom bossbar [Test bar] has changed color"]
    );
    assert_eq!(
        said(&mut g, &mut a, "bossbar list"),
        ["There are 1 custom bossbar(s) active: [Test bar]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "bossbar remove test"),
        ["Removed custom bossbar [Test bar]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "bossbar get test max"),
        ["No bossbar exists with the ID 'minecraft:test'"]
    );
}

#[test]
fn scoreboard_teams_and_bars_are_saved_with_the_world() {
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
    let mut a = op_client(&mut g, "admin");
    said(&mut g, &mut a, "scoreboard objectives add kills dummy");
    said(&mut g, &mut a, "scoreboard players set admin kills 6");
    said(&mut g, &mut a, "team add red");
    said(&mut g, &mut a, "bossbar add b hi");
    CoreApi::save_all(&mut g);
    g.shutdown("bye");
    let saved = state.inner.lock().unwrap().world.clone().unwrap();
    assert_eq!(
        saved
            .scoreboard
            .as_ref()
            .unwrap()
            .score("admin", "kills")
            .map(|s| s.value),
        Some(6)
    );
    assert_eq!(saved.bossbars.as_ref().unwrap().len(), 1);
    let g2 = make(&state);
    assert_eq!(
        g2.world.scoreboard.team("red").map(|t| t.name.as_str()),
        Some("red")
    );
    assert_eq!(g2.cmd.bossbars.len(), 1);
}

#[test]
fn small_commands_answer_like_vanilla() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "defaultgamemode creative"),
        ["The default game mode is now Creative Mode"]
    );
    assert_eq!(
        said(&mut g, &mut a, "tag admin add t1"),
        ["Added tag 't1' to admin"]
    );
    assert_eq!(
        said(&mut g, &mut a, "tag admin add t1"),
        ["Target either already has the tag or has too many tags"]
    );
    assert_eq!(
        said(&mut g, &mut a, "tag admin list"),
        ["admin has 1 tag(s): t1"]
    );
    assert_eq!(
        said(&mut g, &mut a, "tag admin remove t1"),
        ["Removed tag 't1' from admin"]
    );
    assert_eq!(
        said(&mut g, &mut a, "tag admin list"),
        ["There are no tags on the 0 entities"]
    );
    let roll = said(&mut g, &mut a, "random value 5..6");
    assert!(
        roll == ["Randomly generated value: 5"] || roll == ["Randomly generated value: 6"],
        "{roll:?}"
    );
    assert_eq!(
        said(&mut g, &mut a, "random value 9..2"),
        ["The range of the random value must be at least 1"]
    );
    assert_eq!(
        said(&mut g, &mut a, "save-off"),
        ["Automatic saving is now disabled"]
    );
    assert_eq!(
        said(&mut g, &mut a, "save-off"),
        ["Saving is already turned off"]
    );
    assert_eq!(
        said(&mut g, &mut a, "save-on"),
        ["Automatic saving is now enabled"]
    );
    assert_eq!(
        said(&mut g, &mut a, "setidletimeout 10"),
        ["The player idle timeout is now 10 minute(s)"]
    );
    assert_eq!(said(&mut g, &mut a, "banlist"), ["There are no bans"]);
    assert_eq!(
        said(&mut g, &mut a, "whitelist list"),
        ["There are no whitelisted players"]
    );
    assert_eq!(
        said(&mut g, &mut a, "whitelist on"),
        ["Whitelist is now turned on"]
    );
    assert_eq!(
        said(&mut g, &mut a, "whitelist on"),
        ["Whitelist is already turned on"]
    );
    assert_eq!(
        said(&mut g, &mut a, "whitelist off"),
        ["Whitelist is now turned off"]
    );
}

#[test]
fn a_banned_player_cannot_join_and_a_pardon_lets_them_back() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "ban troll rude"),
        ["Banned troll: rude"]
    );
    assert_eq!(
        said(&mut g, &mut a, "ban troll"),
        ["Nothing changed. The player is already banned"]
    );
    assert!(
        g.login_refusal(uuid::Uuid::from_u128(5), "Troll")
            .unwrap()
            .contains("Reason: rude")
    );
    assert_eq!(said(&mut g, &mut a, "pardon troll"), ["Unbanned troll"]);
    assert!(g.login_refusal(uuid::Uuid::from_u128(5), "troll").is_none());
    assert_eq!(
        said(&mut g, &mut a, "ban-ip 10.0.0.1 spam"),
        ["Banned IP 10.0.0.1: spam"]
    );
    assert_eq!(
        said(&mut g, &mut a, "pardon-ip 10.0.0.1"),
        ["Unbanned IP 10.0.0.1"]
    );
    said(&mut g, &mut a, "whitelist on");
    assert!(
        g.login_refusal(uuid::Uuid::from_u128(6), "stranger")
            .is_some()
    );
    said(&mut g, &mut a, "whitelist add stranger");
    assert!(
        g.login_refusal(uuid::Uuid::from_u128(6), "stranger")
            .is_none()
    );
}

#[test]
fn clone_copies_and_moves_blocks() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    run(&mut g, &a, "setblock 0 70 0 minecraft:stone");
    run(&mut g, &a, "setblock 1 70 0 minecraft:dirt");
    assert_eq!(
        said(&mut g, &mut a, "clone 0 70 0 1 70 0 0 72 0"),
        ["Successfully cloned 2 block(s)"]
    );
    assert!(
        g.block_at(composter_world::BlockPos::new(1, 72, 0))
            .is_some_and(|s| !s.is_air())
    );
    assert_eq!(
        said(&mut g, &mut a, "clone 0 70 0 1 70 0 1 70 0"),
        ["Source and destination can't overlap"]
    );
    assert_eq!(
        said(&mut g, &mut a, "clone 0 70 0 1 70 0 0 74 0 replace move"),
        ["Successfully cloned 2 block(s)"]
    );
    assert!(
        g.block_at(composter_world::BlockPos::new(0, 70, 0))
            .unwrap()
            .is_air()
    );
    assert_eq!(
        said(&mut g, &mut a, "clone 5 80 5 5 80 5 5 82 5 masked"),
        ["No blocks were cloned"]
    );
}

#[test]
fn playsound_shares_a_seed_and_moves_distant_audio_two_blocks() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let mut b = loaded(&mut g, "listener", 2);
    let here = player_mut(&mut g, &a).position;
    player_mut(&mut g, &b).position = Position { z: here.z + 2.0, ..here };
    let hear = |client: &mut Client| client.drain().into_iter().find_map(|u| match u {
        ViewUpdate::Sound { sound, source, position, volume, pitch, seed }
            if sound == "minecraft:probe" => Some((source, position, volume, pitch, seed)),
        _ => None,
    });
    run(&mut g, &a, "playsound probe hostile @a ~100 ~ ~ 1 0.75 0.25");
    let (category, at, volume, pitch, seed) = hear(&mut a).unwrap();
    assert_eq!((category, volume, pitch), (5, 0.25, 0.75));
    assert_eq!((at.x, at.y, at.z), (here.x + 2.0, here.y, here.z));
    assert_eq!(hear(&mut b).unwrap().4, seed);
    run(&mut g, &a, "playsound probe block @a ~16 ~ ~ 1 1 0");
    let (category, at, volume, _, next_seed) = hear(&mut a).unwrap();
    assert_eq!((category, at.x, volume), (4, here.x + 16.0, 1.0));
    assert_ne!(next_seed, seed);
    run(&mut g, &a, "playsound probe block @a ~17 ~ ~ 1 1 0");
    assert!(hear(&mut a).is_none());
    run(&mut g, &a, "playsound probe block @a ~ ~ ~ 1 1 1.01");
    assert!(hear(&mut a).is_none());
    run(&mut g, &a, "execute in minecraft:the_nether run playsound probe block @a ~ ~ ~ 1 1 1");
    assert!(hear(&mut a).is_none());
}

#[test]
fn playsound_and_stopsound_reach_players() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    run(
        &mut g,
        &a,
        "playsound minecraft:entity.pig.ambient master @a ~ ~ ~ 1 1",
    );
    assert!(a.drain().iter().any(
        |u| matches!(u, ViewUpdate::Sound { sound, .. } if sound == "minecraft:entity.pig.ambient")
    ));
    assert_eq!(
        said(&mut g, &mut a, "playsound minecraft:x master nobody"),
        ["No player was found"]
    );
    run(&mut g, &a, "stopsound @a");
    assert!(a.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::StopSound {
            source: None,
            sound: None
        }
    )));
}

#[test]
fn damage_hurts_players_and_kill_takes_selectors() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let mut b = loaded(&mut g, "bob", 2);
    b.drain();
    assert_eq!(
        said(&mut g, &mut a, "damage bob 4 minecraft:generic"),
        ["Applied 4.0 damage to bob"]
    );
    assert_eq!(player(&g, &b).health, 16.0);
    assert!(said(&mut g, &mut a, "kill @a[name=bob]").contains(&"Killed bob".to_owned()));
    assert!(player(&g, &b).dead);
}

#[test]
fn trigger_locking_reports_direct_errors_and_preserves_the_failed_fork_result() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    run(&mut g, &a, "scoreboard objectives add mark trigger");
    run(&mut g, &a, "scoreboard objectives add ok dummy");
    assert_eq!(said(&mut g, &mut a, "trigger ok"), ["You can only trigger objectives that are 'trigger' type"]);
    assert_eq!(said(&mut g, &mut a, "trigger mark"), ["You cannot trigger this objective yet"]);
    run(&mut g, &a, "scoreboard players enable admin mark");
    run(&mut g, &a, "trigger mark set -5");
    assert!(said(&mut g, &mut a, "execute as @s store success score admin ok run trigger mark").is_empty());
    assert_eq!(g.world.scoreboard.score("admin", "ok").unwrap().value, 0);
    let score = g.world.scoreboard.score("admin", "mark").unwrap();
    assert_eq!(score.value, -5);
    assert!(score.locked);
    assert_eq!(said(&mut g, &mut a, "trigger mark"), ["You cannot trigger this objective yet"]);
}

#[test]
fn ban_ip_by_online_name_counts_and_removes_only_matching_peers() {
    let mut g = game(6, 4);
    let mut a = op_client(&mut g, "admin");
    let mut first = loaded(&mut g, "Guest", 2);
    let mut second = loaded(&mut g, "Friend", 2);
    let other = loaded(&mut g, "Other", 2);
    player_mut(&mut g, &first).address = "192.0.2.41".parse().ok();
    player_mut(&mut g, &second).address = "192.0.2.41".parse().ok();
    player_mut(&mut g, &other).address = "192.0.2.42".parse().ok();
    g.console_command("scoreboard objectives add hits dummy");
    let text = said(&mut g, &mut a, "execute store result score Group hits run ban-ip guest");
    assert!(text.iter().any(|s| s == "Banned IP 192.0.2.41: Banned by an operator."), "{text:?}");
    assert!(text.iter().any(|s| s == "This ban affects 2 player(s): Guest, Friend"), "{text:?}");
    for c in [&mut first, &mut second] {
        assert!(c.drain().iter().any(|v| matches!(v,
            ViewUpdate::Disconnect { reason } if reason == "You have been IP banned from this server"
        )));
    }
    assert!(g.player_index(other.uuid).is_some());
    assert!(g.player_index(a.uuid).is_some());
    assert!(said(&mut g, &mut a, "scoreboard players get Group hits")[0].contains("has 2"));
    assert_eq!(said(&mut g, &mut a, "ban-ip admin"), ["Invalid IP address or unknown player"]);
    assert_eq!(said(&mut g, &mut a, "pardon-ip 192.0.2.41"), ["Unbanned IP 192.0.2.41"]);
    assert!(g.cmd.banned_ips.is_empty());
}

#[test]
fn detailed_help_uses_the_visible_tree_and_counts_lines_not_words() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(said(&mut g, &mut a, "help time set"), ["/time set <time>", "/time set <timemarker>"]);
    assert_eq!(said(&mut g, &mut a, "help setblock"), ["/setblock <pos> <block> [destroy|keep|replace|strict]"]);
    assert_eq!(said(&mut g, &mut a, "help return"), ["/return <value>", "/return fail", "/return run ..."]);
    run(&mut g, &a, "scoreboard objectives add lines dummy");
    run(&mut g, &a, "execute store result score admin lines run help weather");
    assert_eq!(g.world.scoreboard.score("admin", "lines").unwrap().value, 3);
    run(&mut g, &a, "execute store result score admin lines run help seed");
    assert_eq!(g.world.scoreboard.score("admin", "lines").unwrap().value, 0);
    run(&mut g, &a, "execute store success score admin lines run help seed");
    assert_eq!(g.world.scoreboard.score("admin", "lines").unwrap().value, 1);
    run(&mut g, &a, "execute store success score admin lines run help not_a_root");
    assert_eq!(g.world.scoreboard.score("admin", "lines").unwrap().value, 0);
}

#[test]
fn kick_resolves_filtered_players_collects_feedback_and_returns_only_kicked_count() {
    let mut g = game(6, 4);
    let mut a = op_client(&mut g, "admin");
    let mut first = loaded(&mut g, "Guest", 2);
    let mut second = loaded(&mut g, "Friend", 2);
    run(&mut g, &a, "scoreboard objectives add hits dummy");
    let text = said(&mut g, &mut a, "execute store result score Group hits run kick @a[name=!admin] maintenance");
    for (c, name) in [(&mut first, "Guest"), (&mut second, "Friend")] {
        assert!(text.contains(&format!("Kicked {name}: maintenance")), "{text:?}");
        assert!(c.drain().iter().any(|v| matches!(v,
            ViewUpdate::Disconnect { reason } if reason == "maintenance"
        )));
    }
    assert!(g.player_index(a.uuid).is_some());
    assert_eq!(g.world.scoreboard.score("Group", "hits").unwrap().value, 2);
    assert_eq!(said(&mut g, &mut a, "kick @a[name=!admin]"), ["No player was found"]);
}

#[test]
fn bans_use_the_default_reason_and_pardon_resolves_selected_profiles() {
    let mut g = game(6, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(said(&mut g, &mut a, "ban MissingAudit"), ["Banned MissingAudit: Banned by an operator."]);
    assert_eq!(g.cmd.banned[0].reason, "Banned by an operator.");
    assert_eq!(said(&mut g, &mut a, "pardon missingaudit"), ["Unbanned MissingAudit"]);
    assert_eq!(said(&mut g, &mut a, "pardon @a"), ["Nothing changed. The player isn't banned"]);
    assert_eq!(said(&mut g, &mut a, "pardon @a[name=missing]"), ["No player was found"]);
}

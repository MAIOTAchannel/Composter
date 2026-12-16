//! Exercise the real binary with a fresh private flat world and no client connections.
use composter_anvil::{AnvilStateStorage, AnvilStorage};
use composter_world::{BlockState, ChunkPos, ChunkStorage, Difficulty};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn run(root: &Path, settings: &str, edit: &str) -> Difficulty {
    run_seed(root, settings, edit, "42", 42)
}

fn run_seed(root: &Path, settings: &str, edit: &str, seed: &str, expected: i64) -> Difficulty {
    run_preset(root, settings, edit, seed, expected, "flat")
}

fn run_preset(
    root: &Path,
    settings: &str,
    edit: &str,
    seed: &str,
    expected: i64,
    preset: &str,
) -> Difficulty {
    fs::write(
        root.join("server.toml"),
        format!(
            r#"{settings}
bind = "127.0.0.1:0"
online_mode = true
view_distance = 2
simulation_distance = 2
[bedrock]
enabled = false
[plugins]
enabled = false
[world]
generator = "{preset}"
seed = {seed}
"#
        ),
    )
    .unwrap();
    let path = root.join("startup.log");
    let log = fs::File::create(&path).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_composter-server"))
        .current_dir(root)
        .env("RUST_LOG", "info")
        .stdin(Stdio::piped())
        .stderr(log.try_clone().unwrap())
        .stdout(log)
        .spawn()
        .unwrap();
    let start = Instant::now();
    let mut input = child.stdin.take();
    loop {
        let logs = fs::read_to_string(&path).unwrap();
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success() && input.is_none(), "{logs}");
            break;
        }
        if start.elapsed() > Duration::from_secs(45) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("server timeout: {logs}");
        }
        if logs.contains("server is up")
            && let Some(mut console) = input.take()
        {
            writeln!(console, "{edit}\nsave-all\nstop").unwrap();
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let state = AnvilStateStorage::open(root.join("world"), root).unwrap();
    let world = state.read_world_data().unwrap().unwrap();
    assert_eq!(world.seed, expected);
    world.difficulty
}

#[test]
fn easy_for_fresh_world_explicit_override_then_preserve_existing_world() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    assert_eq!(
        run(
            root,
            "",
            "forceload add 0 0\nsetblock 1 112 3 minecraft:bedrock"
        ),
        Difficulty::Easy
    );
    let block = || {
        AnvilStorage::open(root.join("world"))
            .unwrap()
            .load(ChunkPos { x: 0, z: 0 })
            .unwrap()
            .unwrap()
            .get_block(1, 112, 3)
    };
    assert_eq!(block(), BlockState::BEDROCK);
    assert_eq!(
        run(
            root,
            "difficulty = \"hard\"",
            "setblock 1 112 3 minecraft:dirt"
        ),
        Difficulty::Hard
    );
    assert_eq!(block(), BlockState::DIRT);
    assert_eq!(run(root, "", "difficulty"), Difficulty::Hard);
    assert_eq!(block(), BlockState::DIRT);
}

#[test]
fn numeric_difficulty_applies_to_new_and_existing_worlds() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    assert_eq!(run(root, "difficulty = -1", "difficulty"), Difficulty::Hard);
    assert_eq!(
        run(root, "difficulty = \"6\"", "difficulty"),
        Difficulty::Normal
    );
    assert_eq!(run(root, "", "difficulty"), Difficulty::Normal);
}

#[test]
fn hardcore_takes_precedence_over_explicit_difficulty() {
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(
        run(
            temp.path(),
            "hardcore = true\ndifficulty = \"easy\"",
            "difficulty"
        ),
        Difficulty::Hard
    );
}

#[test]
fn execute_block_edits_survive_restart_only_in_the_target_dimension() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    run(
        root,
        "",
        "forceload add 0 0
execute in minecraft:the_nether run forceload add 0 0
execute in minecraft:the_end run forceload add 0 0
execute in minecraft:the_nether positioned 1 255 3 run setblock ~ ~ ~ minecraft:bedrock
execute in minecraft:the_end run fill 1 100 3 2 100 3 minecraft:dirt
execute in minecraft:the_nether run setblock 1 256 3 minecraft:bedrock
setblock 2 100 3 minecraft:bedrock",
    );
    let check = || {
        let load = |name| {
            AnvilStorage::open_dimension(root.join("world"), name)
                .unwrap()
                .load(ChunkPos { x: 0, z: 0 })
                .unwrap()
                .unwrap_or_else(|| panic!("missing chunk in {name}"))
        };
        let overworld = load("minecraft:overworld");
        let nether = load("minecraft:the_nether");
        let end = load("minecraft:the_end");
        assert_eq!(nether.get_block(1, 255, 3), BlockState::BEDROCK);
        assert_eq!(overworld.get_block(1, 255, 3), BlockState::AIR);
        assert_eq!(overworld.get_block(1, 256, 3), BlockState::AIR);
        assert_eq!(end.get_block(1, 100, 3), BlockState::DIRT);
        assert_eq!(end.get_block(2, 100, 3), BlockState::DIRT);
        assert_eq!(overworld.get_block(1, 100, 3), BlockState::AIR);
        assert_eq!(overworld.get_block(2, 100, 3), BlockState::BEDROCK);
        assert_eq!(nether.get_block(2, 100, 3), BlockState::AIR);
    };
    check();
    run(root, "", "forceload query");
    check();
}

#[test]
fn namespaced_level_type_selects_then_preserves_flat_terrain() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    run_preset(
        root,
        r#"generator_settings = '{"biome":"desert","layers":[{"block":"sandstone","height":1}]}'"#,
        "forceload add 0 0\nsetblock 1 110 3 minecraft:bedrock",
        "42",
        42,
        "Minecraft:FlAt",
    );
    run_preset(
        root,
        "",
        "forceload add 512 0\nsetblock 513 110 3 minecraft:bedrock",
        "9",
        42,
        "minecraft:normal",
    );
    let mut storage = AnvilStorage::open(root.join("world")).unwrap();
    let sandstone = composter_data::blocks::default_state("minecraft:sandstone").unwrap();
    for x in [0, 32] {
        let chunk = storage.load(ChunkPos { x, z: 0 }).unwrap().unwrap();
        assert_eq!(chunk.biome_at(0, -64, 0), Some("minecraft:desert"));
        assert_eq!(chunk.get_block(1, -64, 3), sandstone);
        assert_eq!(chunk.get_block(1, -63, 3), BlockState::AIR);
    }
}

#[test]
fn string_seed_initializes_a_world_but_never_reseeds_it() {
    let temp = tempfile::tempdir().unwrap();
    // 26.3 WorldOptions.parseSeed("Glacier").
    let seed = 1_772_835_215;
    run_seed(temp.path(), "", "seed", "' Glacier '", seed);
    run_seed(temp.path(), "", "seed", "'+007'", seed);
}

#[test]
fn flat_layers_and_creation_options_survive_config_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let world = root.join("world");
    let initial = r#"game_mode = "creative"
generate_structures = false
generator_settings = '{"biome":"desert","layers":[{"block":"bedrock","height":1},{"block":"minecraft:sandstone","height":4}]}'"#;
    run(
        root,
        initial,
        "forceload add 0 0\nsetblock 1 110 2 minecraft:bedrock",
    );
    let generation = AnvilStateStorage::open(&world, root)
        .unwrap()
        .read_generation()
        .unwrap()
        .unwrap();
    assert!(!generation.generate_structures);
    let flat = generation.flat.unwrap();
    assert_eq!(flat.biome, "minecraft:desert");
    assert_eq!(
        flat.layers,
        [
            ("minecraft:bedrock".into(), 1),
            ("minecraft:sandstone".into(), 4)
        ]
    );
    let file = world.join("data/minecraft/world_gen_settings.dat");
    let first = fs::read(&file).unwrap();

    // A fresh chunk in the reopened world must use the persisted layers, not the
    // normal preset from the second run. The saved file must be preserved verbatim.
    run_preset(
        root,
        "",
        "forceload add 512 0\nsetblock 513 110 2 minecraft:dirt",
        "99",
        42,
        "normal",
    );
    assert_eq!(fs::read(&file).unwrap(), first);
    let mut storage = AnvilStorage::open(&world).unwrap();
    let sandstone = composter_data::blocks::default_state("minecraft:sandstone").unwrap();
    for x in [0, 32] {
        let chunk = storage.load(ChunkPos { x, z: 0 }).unwrap().unwrap();
        assert_eq!(chunk.biome_at(0, -60, 0), Some("minecraft:desert"));
        assert_eq!(chunk.get_block(0, -64, 0), BlockState::BEDROCK);
        assert_eq!(chunk.get_block(0, -60, 0), sandstone);
        assert_eq!(chunk.get_block(0, -59, 0), BlockState::AIR);
        assert_eq!(
            chunk.get_block(1, 110, 2),
            if x == 0 {
                BlockState::BEDROCK
            } else {
                BlockState::DIRT
            }
        );
    }
}

#[test]
fn defaultgamemode_is_saved_but_next_boot_uses_the_dedicated_setting() {
    use composter_world::GameMode;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let state = AnvilStateStorage::open(root.join("world"), root).unwrap();
    let mode = || state.read_level_game_mode().unwrap().unwrap();
    let settings = r#"game_mode = "survival""#;
    run(root, settings, "defaultgamemode creative");
    assert_eq!(mode(), GameMode::Creative);
    let config = fs::read_to_string(root.join("server.toml")).unwrap();
    assert!(config.starts_with(settings));

    // The dedicated server re-applies its properties on every boot. No command
    // rewrites the properties; an existing level must not pin the previous mode.
    run(root, settings, "seed");
    assert_eq!(mode(), GameMode::Survival);
    run(root, settings, "defaultgamemode spectator");
    assert_eq!(mode(), GameMode::Spectator);
    run(root, r#"game_mode = "adventure""#, "seed");
    assert_eq!(mode(), GameMode::Adventure);
}

#[test]
fn numeric_game_mode_applies_at_creation_and_at_restart() {
    use composter_world::GameMode;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let state = AnvilStateStorage::open(root.join("world"), root).unwrap();
    for (input, expected) in [
        ("1", GameMode::Creative),
        ("\"3\"", GameMode::Spectator),
        ("-1", GameMode::Survival),
    ] {
        run(root, &format!("game_mode = {input}"), "seed");
        assert_eq!(state.read_level_game_mode().unwrap(), Some(expected));
    }
}

#[test]
fn generate_structures_persisted_flag_takes_precedence_on_reopen() {
    for (initial, reopen, expected) in [(true, false, true), (false, true, false)] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let world = root.join("world");
        run(root, &format!("generate_structures = {initial}"), "seed");
        let saved = AnvilStateStorage::open(&world, root)
            .unwrap()
            .read_generation()
            .unwrap()
            .unwrap();
        assert_eq!(saved.generate_structures, expected);

        run(root, &format!("generate_structures = {reopen}"), "seed");
        let after = AnvilStateStorage::open(&world, root)
            .unwrap()
            .read_generation()
            .unwrap()
            .unwrap();
        assert_eq!(after.generate_structures, expected);
    }
}

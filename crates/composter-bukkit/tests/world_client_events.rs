//! A real plugin JVM on the native core: the world and client-report events (`TimeSkipEvent`, `ChunkPopulateEvent`,
//! `LootGenerateEvent`, `GenericGameEvent`, `PlayerChangedMainHandEvent`, `PlayerInputEvent`, the channel
//! registration, the recipe book reports, `PlayerVelocityEvent`, `PlayerExpCooldownChangeEvent`, hide/show,
//! `VehicleUpdateEvent`) reach a plugin, and what the plugin does with them changes the game.

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::session::{
    ClientAction, Edition, Face, JoinRequest, PlayerConnection, PlayerProfile, ViewUpdate,
};
use composter_core::{CoreConfig, Server};
use composter_world::BlockPos;
use support::{LogCapture, repo_root};
use uuid::Uuid;

fn wait_for(logs: &LogCapture, server: &composter_core::ServerHandle, needle: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline
        && !server.is_finished()
        && logs.count_containing(needle) == 0
        && logs.count_containing("FAILED") == 0
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    logs.count_containing(needle) > 0
}

/// Runs `/wcprobe <step>` and waits for its report line.
fn step(logs: &LogCapture, server: &composter_core::ServerHandle, step: &str, report: &str) -> bool {
    assert!(server.console_command(format!("wcprobe {step}")));
    let ok = wait_for(logs, server, report);
    assert!(ok, "wcprobe {step}: {:#?}", logs.snapshot());
    ok
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// The velocities the client was told about since the last call.
fn velocities(connection: &mut PlayerConnection) -> Vec<f64> {
    let mut out = Vec::new();
    while let Ok(update) = connection.updates.try_recv() {
        if let ViewUpdate::Velocity(v) = update {
            out.push(v.y);
        }
    }
    out
}

#[test]
fn plugins_see_and_change_the_world_and_client_reports_on_the_native_core() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("world-client-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit world and client events: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit world and client events: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    let logs = LogCapture::install();
    let server = Server::builder(CoreConfig::default())
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    let (reply, rx) = tokio::sync::oneshot::channel();
    server.join(JoinRequest {
        address: None,
        profile: PlayerProfile {
            uuid: Uuid::from_u128(88),
            name: "walker".into(),
            edition: Edition::Java,
            properties: vec![],
            skin: None,
            bedrock_skin: None,
            skin_parts: composter_core::session::ALL_SKIN_PARTS,
        },
        view_distance: 2,
        reply,
    });
    let mut connection = rx.blocking_recv().unwrap().unwrap();
    connection.actions.blocking_send(ClientAction::Loaded).unwrap();

    // The hot listeners exist from the next tick on (the bridge reports what it listens to each tick).
    assert!(step(&logs, &server, "register", "wcprobe registered"));
    pause(400);
    let _ = velocities(&mut connection);

    // What the client reports about itself.
    for action in [
        ClientAction::MainHand { left: true },
        ClientAction::PlayerInput(0b0110_0001),
        ClientAction::PluginMessage {
            channel: "minecraft:register".into(),
            data: b"mcs:probe".to_vec(),
        },
        ClientAction::PluginMessage {
            channel: "minecraft:unregister".into(),
            data: b"mcs:probe".to_vec(),
        },
        ClientAction::RecipeBookClick {
            recipe: "mcstestplugin:probe".into(),
            shift: true,
        },
        ClientAction::RecipeBookSettings {
            book: 0,
            open: true,
            filtering: false,
        },
    ] {
        connection.actions.blocking_send(action).unwrap();
    }
    pause(300);
    // The unregister came after the register, so the channel set is empty again; the register event saw it.
    step(&logs, &server, "client-check", "wcprobe client verified");

    // `/time add` is shortened by the plugin, a cancelled one does nothing.
    step(&logs, &server, "time-mark", "wcprobe time-mark done");
    assert!(server.console_command("time add 100".to_owned()));
    pause(200);
    assert!(step(&logs, &server, "time-cancel", "wcprobe time-cancel done"));
    assert!(server.console_command("time add 500".to_owned()));
    pause(200);
    step(&logs, &server, "time-check", "wcprobe time verified");

    // A velocity sent to the player: doubled by the plugin, a sideways one refused.
    assert!(step(&logs, &server, "velocity", "wcprobe velocity sent"));
    pause(300);
    step(&logs, &server, "velocity-check", "wcprobe velocity verified");
    let told = velocities(&mut connection);
    assert_eq!(told, vec![2.0], "only the changed upward velocity reached the client: {told:?}");

    // A new chunk: ChunkPopulateEvent before ChunkLoadEvent.
    step(&logs, &server, "chunk", "wcprobe chunk verified");

    // A loot table filled into a chest by the plugin: LootGenerateEvent (isPlugin) lets it replace the loot.
    step(&logs, &server, "loot-setup", "wcprobe loot-setup done");
    step(&logs, &server, "loot-fill", "wcprobe loot-fill done");
    step(&logs, &server, "loot-check", "wcprobe loot verified");
    // A game event of a dug block (BLOCK_DESTROY by the player).
    step(&logs, &server, "dig-setup", "wcprobe dig-setup done");
    let dirt = BlockPos::new(3, -60, 0);
    connection
        .actions
        .blocking_send(ClientAction::DigStart { pos: dirt, face: Face::Up })
        .unwrap();
    pause(1200);
    connection
        .actions
        .blocking_send(ClientAction::DigFinish { pos: dirt, face: Face::Up })
        .unwrap();
    pause(300);
    step(&logs, &server, "dig-check", "wcprobe game-event verified");

    step(&logs, &server, "hide", "wcprobe hide verified");

    // An experience orb collected by the player.
    step(&logs, &server, "coal-setup", "wcprobe coal-setup done");
    let ore = BlockPos::new(5, -60, 0);
    connection
        .actions
        .blocking_send(ClientAction::DigStart { pos: ore, face: Face::Up })
        .unwrap();
    pause(3500);
    connection
        .actions
        .blocking_send(ClientAction::DigFinish { pos: ore, face: Face::Up })
        .unwrap();
    pause(2500);
    step(&logs, &server, "exp-check", "wcprobe exp verified");
    step(&logs, &server, "exp-plugin", "wcprobe exp-plugin verified");

    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
}

//! A real plugin JVM on the native core: a player brushes suspicious sand (`BlockBrushEvent`) and a zombie
//! that may break doors batters one down on Hard difficulty (`EntityBreakDoorEvent`).

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::session::{ClientAction, Edition, Face, Hand, JoinRequest, PlayerProfile};
use composter_core::{CoreConfig, Server};
use composter_world::BlockPos;
use support::{LogCapture, repo_root};
use uuid::Uuid;

fn wait_for(logs: &LogCapture, server: &composter_core::ServerHandle, needle: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline
        && !server.is_finished()
        && logs.count_containing(needle) == 0
        && logs.count_containing("FAILED") == 0
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    logs.count_containing(needle) > 0
}

#[test]
fn brushing_and_door_breaking_reach_a_plugin_from_the_native_core() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("behaviour-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit behaviours: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit behaviours: plugin jar is not built");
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
            uuid: Uuid::from_u128(78),
            name: "brusher".into(),
            edition: Edition::Java,
            properties: vec![],
            skin: None,
            bedrock_skin: None,
            skin_parts: composter_core::session::ALL_SKIN_PARTS,
        },
        view_distance: 4,
        reply,
    });
    let connection = rx.blocking_recv().unwrap().unwrap();
    connection.actions.blocking_send(ClientAction::Loaded).unwrap();

    // The listeners exist from the next tick on (the bridge reports what it listens to each tick).
    assert!(server.console_command("behaviours register".to_owned()));
    assert!(wait_for(&logs, &server, "behaviours registered"), "{:#?}", logs.snapshot());
    std::thread::sleep(Duration::from_millis(250));

    // Suspicious sand under the player, a brush in hand, looking down: ten strokes 10 ticks apart.
    assert!(server.console_command("behaviours brush-setup".to_owned()));
    assert!(wait_for(&logs, &server, "behaviours brush-setup done"), "{:#?}", logs.snapshot());
    std::thread::sleep(Duration::from_millis(250));
    connection
        .actions
        .blocking_send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: BlockPos::new(6, -61, 6),
            face: Face::Up,
            cursor: [0.5, 1.0, 0.5],
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(7000));
    assert!(server.console_command("behaviours brush-check".to_owned()));
    let brush = wait_for(&logs, &server, "behaviours brush verified");

    // A zombie that may break doors, a wooden door in a wall and the player on the far side.
    assert!(server.console_command("behaviours door-setup".to_owned()));
    assert!(wait_for(&logs, &server, "behaviours door-setup done"), "{:#?}", logs.snapshot());
    std::thread::sleep(Duration::from_millis(20_000));
    assert!(server.console_command("behaviours door-check".to_owned()));
    let door = wait_for(&logs, &server, "behaviours door verified");

    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert!(brush, "{:#?}", logs.snapshot());
    assert!(door, "{:#?}", logs.snapshot());
}

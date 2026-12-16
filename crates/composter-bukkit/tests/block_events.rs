//! A real plugin JVM on the native core: the hot block events (`BlockPistonExtendEvent`,
//! `BlockRedstoneEvent`, `BlockPhysicsEvent`, `BlockDropItemEvent`, `BlockBreakEvent` experience)
//! reach a plugin only while it listens, and what the plugin does with them changes the world.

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

#[test]
fn plugins_veto_pistons_lamps_and_block_drops_on_the_native_core() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("block-events-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit block events: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit block events: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    let logs = LogCapture::install();
    let server = Server::builder(CoreConfig::default())
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    // A survival player to break blocks (the plugin's drop and experience events are about players).
    let (reply, rx) = tokio::sync::oneshot::channel();
    server.join(JoinRequest {
        address: None,
        profile: PlayerProfile {
            uuid: Uuid::from_u128(77),
            name: "digger".into(),
            edition: Edition::Java,
            properties: vec![],
            skin: None,
            bedrock_skin: None,
            skin_parts: composter_core::session::ALL_SKIN_PARTS,
        },
        view_distance: 2,
        reply,
    });
    let connection = rx.blocking_recv().unwrap().unwrap();
    connection.actions.blocking_send(ClientAction::Loaded).unwrap();

    // The listeners exist from the next tick on (the bridge reports what it listens to each tick).
    assert!(server.console_command("blockevents register".to_owned()));
    assert!(wait_for(&logs, &server, "blockevents registered"), "{:#?}", logs.snapshot());
    std::thread::sleep(Duration::from_millis(250));

    assert!(server.console_command("blockevents piston".to_owned()));
    let piston = wait_for(&logs, &server, "blockevents piston verified");
    // A lever next to a lamp; the player pulls it. The plugin vetoes the lamp's current once.
    let lever = BlockPos::new(2, -60, 2);
    let pull = || {
        connection
            .actions
            .blocking_send(ClientAction::UseItemOn {
                hand: Hand::Main,
                pos: lever,
                face: Face::Up,
                cursor: [0.5, 0.5, 0.5],
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(250));
    };
    assert!(server.console_command("blockevents lamp-setup".to_owned()));
    assert!(wait_for(&logs, &server, "blockevents lamp-setup done"), "{:#?}", logs.snapshot());
    pull();
    assert!(server.console_command("blockevents lamp-dark".to_owned()));
    let dark = wait_for(&logs, &server, "blockevents lamp dark verified");
    pull();
    assert!(server.console_command("blockevents lamp-veto off".to_owned()));
    pull();
    assert!(server.console_command("blockevents lamp-lit".to_owned()));
    let lamp = dark && wait_for(&logs, &server, "blockevents lamp lit verified");

    // The player digs two dirt blocks and a coal ore by hand (about 0.75 s each for the dirt).
    assert!(server.console_command("blockevents break-setup".to_owned()));
    assert!(wait_for(&logs, &server, "blockevents break-setup done"), "{:#?}", logs.snapshot());
    assert!(lamp, "{:#?}", logs.snapshot());
    for x in [3, 4, 5] {
        let pos = BlockPos::new(x, -60, 0);
        connection
            .actions
            .blocking_send(ClientAction::DigStart { pos, face: Face::Up })
            .unwrap();
        std::thread::sleep(Duration::from_millis(if x == 5 { 3500 } else { 1200 }));
        connection
            .actions
            .blocking_send(ClientAction::DigFinish { pos, face: Face::Up })
            .unwrap();
        std::thread::sleep(Duration::from_millis(150));
    }
    assert!(server.console_command("blockevents break-check".to_owned()));
    let drops = wait_for(&logs, &server, "blockevents drops verified");
    assert!(server.console_command("blockevents counts".to_owned()));
    let counts = wait_for(&logs, &server, "blockevents counts verified");

    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert!(piston, "{:#?}", logs.snapshot());
    assert!(lamp, "{:#?}", logs.snapshot());
    assert!(drops, "{:#?}", logs.snapshot());
    assert!(counts, "{:#?}", logs.snapshot());
}

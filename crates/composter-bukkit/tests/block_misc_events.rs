//! A real plugin JVM on the native core: the block and station events of `BlockMiscEvents`
//! (`TNTPrimeEvent`, `SpongeAbsorbEvent`, `FluidLevelChangeEvent`, `HopperInventorySearchEvent`,
//! `FurnaceStartSmeltEvent`) reach a plugin, and what the
//! plugin does with them changes the world.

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
fn plugins_veto_tnt_sponges_and_redirect_hoppers_on_the_native_core() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("block-misc-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit block misc events: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit block misc events: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    let logs = LogCapture::install();
    let server = Server::builder(CoreConfig::default())
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    // A player keeps the chunks around the spawn loaded and ticking.
    let (reply, rx) = tokio::sync::oneshot::channel();
    server.join(JoinRequest {
        address: None,
        profile: PlayerProfile {
            uuid: Uuid::from_u128(78),
            name: "watcher".into(),
            edition: Edition::Java,
            properties: vec![],
            skin: None,
            bedrock_skin: None,
            skin_parts: composter_core::session::ALL_SKIN_PARTS,
        },
        view_distance: 3,
        reply,
    });
    let connection = rx.blocking_recv().unwrap().unwrap();
    connection.actions.blocking_send(ClientAction::Loaded).unwrap();

    assert!(server.console_command("blockmisc register".to_owned()));
    assert!(wait_for(&logs, &server, "blockmisc registered"), "{:#?}", logs.snapshot());
    // The listeners count from the next tick on (the bridge reports what it listens to each tick).
    std::thread::sleep(Duration::from_millis(250));

    // A lever next to TNT; the player pulls it (events for what the core does while a plugin runs are not
    // delivered, so the trigger comes from a player and from the core's own ticks).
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
    assert!(server.console_command("blockmisc tnt".to_owned()));
    assert!(wait_for(&logs, &server, "blockmisc tnt-setup done"), "{:#?}", logs.snapshot());
    pull();
    for (step, needle) in [
        ("tnt-check", "blockmisc tnt verified"),
        ("sponge", "blockmisc sponge vetoed verified"),
        ("sponge2", "blockmisc sponge absorbed verified"),
        ("fluid", "blockmisc fluid verified"),
        ("hopper", "blockmisc hopper verified"),
        ("furnace", "blockmisc furnace verified"),
    ] {
        assert!(server.console_command(format!("blockmisc {step}")));
        assert!(wait_for(&logs, &server, needle), "{step}: {:#?}", logs.snapshot());
    }

    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert_eq!(logs.count_containing("blockmisc FAILED"), 0, "{:#?}", logs.snapshot());
    drop(connection);
}

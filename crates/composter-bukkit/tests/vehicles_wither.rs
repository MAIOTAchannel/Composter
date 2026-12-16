//! A real plugin JVM on the native core: container vehicles are `InventoryHolder`s (the player's open reports the
//! entity, a hopper block moving out of a chest minecart reports it as the source), a hopper minecart can be
//! switched off and on through the API, and a wither built by the player reports `SpawnReason.BUILD_WITHER` and
//! explodes after its charge through the bridged explosion events.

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
fn vehicle_inventories_hopper_carts_and_a_built_wither_work_through_bukkit() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("vehicles-wither-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit vehicles and wither: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit vehicles and wither: plugin jar is not built");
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
            uuid: Uuid::from_u128(0x7e41),
            name: "watcher".into(),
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
    std::thread::sleep(Duration::from_millis(1500));

    let run = |command: &str, done: &str| {
        assert!(server.console_command(command.to_owned()));
        assert!(wait_for(&logs, &server, done), "{command}: {:#?}", logs.snapshot());
    };
    run("vehprobe register", "vehprobe registered");
    std::thread::sleep(Duration::from_millis(250));

    // A chest minecart: the player opens it and the plugin sees the entity as the holder.
    run("vehprobe chest", "vehprobe chest id=");
    let id: i32 = logs
        .snapshot()
        .iter()
        .find_map(|l| l.text.split("vehprobe chest id=").nth(1))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .expect("the chest minecart id");
    std::thread::sleep(Duration::from_millis(250));
    connection
        .actions
        .blocking_send(ClientAction::InteractMob { target: id, hand: Hand::Main })
        .unwrap();
    std::thread::sleep(Duration::from_millis(400));
    run("vehprobe chest-check", "vehprobe chest verified");

    // A hopper block under a chest minecart pulls the items out; the source holder is the cart.
    run("vehprobe move", "vehprobe move-setup done");
    std::thread::sleep(Duration::from_millis(1500));
    run("vehprobe move-check", "vehprobe move verified");

    // A hopper minecart switched off leaves an item alone and collects it once it is switched on again.
    run("vehprobe hopper", "vehprobe hopper verified");

    // The player completes the wither pattern by placing the last skull.
    run("vehprobe wither-setup", "vehprobe wither-setup done");
    std::thread::sleep(Duration::from_millis(300));
    connection
        .actions
        .blocking_send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: BlockPos::new(20, -59, 20),
            face: Face::Up,
            cursor: [0.5, 1.0, 0.5],
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    run("vehprobe wither-check", "vehprobe wither verified");
    run("vehprobe wither-explode", "vehprobe wither-explode armed");
    std::thread::sleep(Duration::from_millis(1000));
    run("vehprobe wither-explode-check", "vehprobe wither-explode verified");

    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
}

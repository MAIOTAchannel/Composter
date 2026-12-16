//! Reproducible 10-workload representative plugin compatibility test harness.
//!
//! Exercises 10 NMS-free plugin patterns end-to-end through JNI and the native core:
//! 1. Permissions / Vault-style ServicesManager registration & provider lookup
//! 2. Essentials-style homes/warps, chat formatting & teleport
//! 3. WorldEdit-style bulk region block/BlockData edits & structure clipboard
//! 4. WorldGuard-style region protection & event cancellation
//! 5. Scheduler sync/async/delayed/repeating tasks
//! 6. Custom inventory GUI menus & click cancellation
//! 7. PersistentDataContainer & ItemMeta persistence across saves
//! 8. Scoreboard & BossBar live updates
//! 9. Chunk & structure generation listeners
//! 10. Plugin config reload & enable/disable lifecycle
//!
//! Optional external plugin JARs: set `COMPOSTER_EXTERNAL_PLUGINS_DIR` to a local directory
//! containing operator-supplied `.jar` plugins to also verify they load and disable cleanly.

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::session::{
    ClientAction, Edition, Face, Hand, JoinRequest, PlayerConnection, PlayerProfile, Slot,
};
use composter_core::{CoreConfig, Server};
use composter_world::BlockPos;
use support::{LogCapture, repo_root};
use uuid::Uuid;

fn wait_for(logs: &LogCapture, server: &composter_core::ServerHandle, needle: &str, count: usize) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline
        && !server.is_finished()
        && logs.count_containing(needle) < count
        && logs.count_containing("AssertionError") == 0
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    logs.count_containing(needle) >= count
}

fn connect(server: &composter_core::ServerHandle, name: &str, id: u128) -> PlayerConnection {
    let (reply, rx) = tokio::sync::oneshot::channel();
    server.join(JoinRequest {
        address: None,
        profile: PlayerProfile {
            uuid: Uuid::from_u128(id),
            name: name.into(),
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
    connection
}

fn copy_external_plugins(plugins_dir: &std::path::Path) -> usize {
    let Some(dir) = std::env::var_os("COMPOSTER_EXTERNAL_PLUGINS_DIR") else {
        return 0;
    };
    let dir = PathBuf::from(dir);
    if !dir.is_dir() {
        eprintln!("COMPOSTER_EXTERNAL_PLUGINS_DIR={} is not a directory; skipping", dir.display());
        return 0;
    }
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("jar")
            && let Some(name) = path.file_name()
        {
            std::fs::copy(&path, plugins_dir.join(name)).unwrap();
            count += 1;
        }
    }
    count
}

#[test]
fn representative_plugin_workloads_pass_end_to_end() {
    let root = repo_root();
    let tools_dir = std::env::var_os("COMPOSTER_TOOLS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".tools"));
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("compat-harness-plugins-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&plugins);
    std::fs::create_dir_all(&plugins).unwrap();

    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        tools_dir.join("jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED compat_harness: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED compat_harness: plugin jar is not built");
        return;
    }
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();
    let external_count = copy_external_plugins(&plugins);
    if external_count > 0 {
        eprintln!("Loaded {external_count} external plugin JAR(s) from COMPOSTER_EXTERNAL_PLUGINS_DIR");
    }

    let logs = LogCapture::install();
    let server = Server::builder(CoreConfig::default())
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();

    assert!(
        wait_for(&logs, &server, "COMPAT_HARNESS_ENABLED", 1),
        "plugin did not enable: {:#?}",
        logs.snapshot()
    );

    let player = connect(&server, "CompatUser", 0xC0A7_0001);
    // Give the server a tick to register the player in Bukkit.
    std::thread::sleep(Duration::from_millis(100));

    // 1. Permissions / Vault-style services
    assert!(server.console_command("compatharness services".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_STEP_SERVICES_OK", 1),
        "services step failed: {:#?}",
        logs.snapshot()
    );

    // 2. Essentials-style chat + homes + teleport
    assert!(server.console_command("compatharness essentials_on".to_owned()));
    std::thread::sleep(Duration::from_millis(50));
    player
        .actions
        .blocking_send(ClientAction::Chat("hello compat".to_owned()))
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(server.console_command("compatharness essentials".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_STEP_ESSENTIALS_OK", 1),
        "essentials step failed: {:#?}",
        logs.snapshot()
    );

    // 3. WorldEdit-style bulk edits & structure clipboard
    assert!(server.console_command("compatharness worldedit".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_STEP_WORLDEDIT_OK", 1),
        "worldedit step failed: {:#?}",
        logs.snapshot()
    );

    // 4. WorldGuard-style region protection & cancellation
    assert!(server.console_command("gamemode creative CompatUser".to_owned()));
    assert!(server.console_command("tp CompatUser 22.5 65 22.5".to_owned()));
    assert!(server.console_command("setblock 22 64 22 minecraft:stone".to_owned()));
    assert!(server.console_command("setblock 23 63 22 minecraft:stone".to_owned()));
    assert!(server.console_command("setblock 23 64 22 minecraft:air".to_owned()));
    assert!(server.console_command("give CompatUser minecraft:stone 4".to_owned()));
    assert!(server.console_command("compatharness worldguard_on".to_owned()));
    std::thread::sleep(Duration::from_millis(150));
    let protected_target = BlockPos::new(22, 64, 22);
    player
        .actions
        .blocking_send(ClientAction::DigStart {
            pos: protected_target,
            face: Face::Up,
        })
        .unwrap();
    player
        .actions
        .blocking_send(ClientAction::DigFinish {
            pos: protected_target,
            face: Face::Up,
        })
        .unwrap();
    player
        .actions
        .blocking_send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: BlockPos::new(23, 63, 22),
            face: Face::Up,
            cursor: [0.5, 1.0, 0.5],
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(150));
    assert!(server.console_command("compatharness worldguard_verify".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_STEP_WORLDGUARD_OK", 1),
        "worldguard step failed: {:#?}",
        logs.snapshot()
    );

    // 5. Scheduler sync/async/delayed/repeating tasks
    assert!(server.console_command("compatharness scheduler".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_STEP_SCHEDULER_OK", 1),
        "scheduler step failed: {:#?}",
        logs.snapshot()
    );

    // 6. Custom inventory GUI menus & click cancellation
    assert!(server.console_command("compatharness gui_open".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_GUI_OPENED", 1),
        "gui open failed: {:#?}",
        logs.snapshot()
    );
    player
        .actions
        .blocking_send(ClientAction::MoveItems {
            from: Slot::Container(4),
            to: Slot::Cursor,
            count: 1,
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(server.console_command("compatharness gui_verify".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_STEP_GUI_OK", 1),
        "gui step failed: {:#?}",
        logs.snapshot()
    );

    // 7. PersistentDataContainer & ItemMeta persistence across saves
    assert!(server.console_command("compatharness pdc_write".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_PDC_WRITTEN", 1),
        "pdc write failed: {:#?}",
        logs.snapshot()
    );
    assert!(server.console_command("save-all".to_owned()));
    std::thread::sleep(Duration::from_millis(100));
    assert!(server.console_command("compatharness pdc_verify".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_STEP_PDC_OK", 1),
        "pdc verify failed: {:#?}",
        logs.snapshot()
    );

    // 8. Scoreboard & BossBar live updates
    assert!(server.console_command("compatharness scoreboard".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_STEP_SCOREBOARD_OK", 1),
        "scoreboard step failed: {:#?}",
        logs.snapshot()
    );

    // 9. Chunk & structure generation listeners
    assert!(server.console_command("compatharness chunks".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_STEP_CHUNKS_OK", 1),
        "chunks step failed: {:#?}",
        logs.snapshot()
    );

    // 10. Plugin config reload & enable/disable lifecycle
    assert!(server.console_command("compatharness config".to_owned()));
    assert!(
        wait_for(&logs, &server, "COMPAT_STEP_CONFIG_OK", 1),
        "config step failed: {:#?}",
        logs.snapshot()
    );

    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert!(
        logs.count_containing("COMPAT_HARNESS_DISABLED") >= 1,
        "plugin onDisable did not log COMPAT_HARNESS_DISABLED: {:#?}",
        logs.snapshot()
    );
}

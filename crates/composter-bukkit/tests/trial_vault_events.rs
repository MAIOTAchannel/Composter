//! A real plugin JVM on the native core: `TrialSpawnerSpawnEvent`, `BlockDispenseLootEvent` and
//! `VaultDisplayItemEvent` reach a plugin, the `TrialSpawner` and `Vault` block states answer, and what the
//! plugin does with the events changes the world (a vetoed spawn, replaced vault loot).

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
fn plugins_veto_trial_spawns_and_replace_vault_loot_on_the_native_core() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("trial-vault-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit trial vault events: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit trial vault events: plugin jar is not built");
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
            uuid: Uuid::from_u128(79),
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

    assert!(server.console_command("trialvault register".to_owned()));
    assert!(wait_for(&logs, &server, "trialvault registered"), "{:#?}", logs.snapshot());
    std::thread::sleep(Duration::from_millis(250));
    assert!(server.console_command("gamerule spawn_mobs true".to_owned()));
    assert!(server.console_command("trialvault setup".to_owned()));
    assert!(wait_for(&logs, &server, "trialvault setup done"), "{:#?}", logs.snapshot());

    let use_on = |pos: BlockPos| {
        connection
            .actions
            .blocking_send(ClientAction::UseItemOn {
                hand: Hand::Main,
                pos,
                face: Face::Up,
                cursor: [0.5, 0.5, 0.5],
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(250));
    };
    // A zombie egg on the trial spawner configures both of its configs; the player nearby starts the fight.
    assert!(server.console_command("give watcher zombie_spawn_egg".to_owned()));
    std::thread::sleep(Duration::from_millis(250));
    use_on(BlockPos::new(3, -60, 0));
    assert!(server.console_command("trialvault spawn".to_owned()));
    assert!(wait_for(&logs, &server, "trialvault spawn verified"), "{:#?}", logs.snapshot());

    // The vault opens with its key; the plugin replaces the loot with three diamonds.
    assert!(server.console_command("give watcher trial_key".to_owned()));
    std::thread::sleep(Duration::from_millis(250));
    use_on(BlockPos::new(3, -60, 2));
    assert!(server.console_command("trialvault vault".to_owned()));
    assert!(wait_for(&logs, &server, "trialvault vault verified"), "{:#?}", logs.snapshot());

    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert_eq!(logs.count_containing("trialvault FAILED"), 0, "{:#?}", logs.snapshot());
    drop(connection);
}

//! A real plugin JVM on the native core: a plugin cancels `PlayerAdvancementCriterionGrantEvent`, which keeps
//! `/advancement grant` and `AdvancementProgress.awardCriteria` from recording the criterion; allowing it completes
//! the advancement and fires `PlayerAdvancementDoneEvent`.

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::session::{ClientAction, Edition, JoinRequest, PlayerProfile};
use composter_core::{CoreConfig, Server};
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
fn cancelling_a_criterion_grant_blocks_the_advancement_for_commands_and_the_api() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("advancement-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit advancement criterion: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit advancement criterion: plugin jar is not built");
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
            uuid: Uuid::from_u128(0xad7a),
            name: "advancer".into(),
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

    // Let the player finish joining (the Bukkit player and the advancement tree exist) before the probe looks them up.
    std::thread::sleep(Duration::from_millis(1500));
    // The listeners exist from the next tick on (the bridge reports what it listens to each tick).
    assert!(server.console_command("advprobe register".to_owned()));
    assert!(wait_for(&logs, &server, "advprobe registered"), "{:#?}", logs.snapshot());
    std::thread::sleep(Duration::from_millis(250));

    // The core fires the event for the command; the plugin cancels it.
    assert!(server.console_command("advancement grant advancer only minecraft:story/root".to_owned()));
    std::thread::sleep(Duration::from_millis(250));
    assert!(server.console_command("advprobe check-cancelled".to_owned()));
    let cancelled = wait_for(&logs, &server, "advprobe cancelled verified");

    assert!(server.console_command("advprobe allow".to_owned()));
    assert!(wait_for(&logs, &server, "advprobe allowed"), "{:#?}", logs.snapshot());
    assert!(server.console_command("advancement grant advancer only minecraft:story/root".to_owned()));
    std::thread::sleep(Duration::from_millis(250));
    assert!(server.console_command("advprobe check-granted".to_owned()));
    let granted = wait_for(&logs, &server, "advprobe granted verified");

    // The same completion through the API alone: the bridge fires the criterion and the done event itself.
    assert!(server.console_command("advprobe api-grant".to_owned()));
    let api = wait_for(&logs, &server, "advprobe api verified");

    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert!(cancelled, "{:#?}", logs.snapshot());
    assert!(granted, "{:#?}", logs.snapshot());
    assert!(api, "{:#?}", logs.snapshot());
}

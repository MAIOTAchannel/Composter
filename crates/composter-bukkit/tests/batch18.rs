//! A real plugin JVM on the native core: sign states written through `Sign.update`, particles, health, experience,
//! inventory and resource pack sends reach the player's client, and `World.setPVP` flips the core's `pvp` rule.

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::session::{ClientAction, Edition, JoinRequest, PlayerProfile, ViewUpdate};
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
fn signs_particles_and_client_resends_go_through_the_core() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("batch18-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit batch 18: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit batch 18: plugin jar is not built");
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
            uuid: Uuid::from_u128(0xb18),
            name: "painter".into(),
            edition: Edition::Java,
            properties: vec![],
            skin: None,
            bedrock_skin: None,
            skin_parts: composter_core::session::ALL_SKIN_PARTS,
        },
        view_distance: 4,
        reply,
    });
    let mut connection = rx.blocking_recv().unwrap().unwrap();
    connection.actions.blocking_send(ClientAction::Loaded).unwrap();
    std::thread::sleep(Duration::from_millis(1500));

    assert!(server.console_command("batch18".to_owned()));
    let ok = wait_for(&logs, &server, "batch18 verified");
    std::thread::sleep(Duration::from_millis(300));
    let mut seen = Vec::new();
    while let Ok(update) = connection.updates.try_recv() {
        seen.push(update);
    }

    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert!(ok, "{:#?}", logs.snapshot());
    for (key, category, expected_seed) in [
        ("minecraft:probe_player", 5, -0x100000002_i64),
        ("minecraft:probe_world", 4, 0x100000003_i64),
    ] {
        assert!(seen.iter().any(|u| matches!(u, ViewUpdate::Sound { sound, source, seed, .. }
            if sound == key && *source == category && *seed == expected_seed)), "missing {key}");
    }
    assert!(seen.iter().any(|u| matches!(u, ViewUpdate::StopSound { source: Some(source), sound: Some(sound) }
        if source == "block" && sound == "minecraft:probe_world")));
    let particles: Vec<_> = seen
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Particle { name, count, .. } => Some((*name, *count)),
            _ => None,
        })
        .collect();
    assert!(particles.contains(&("flame", 8)), "{particles:?}");
    assert!(particles.contains(&("dust", 3)) && particles.contains(&("block", 3)), "{particles:?}");
    assert!(seen.iter().any(|u| matches!(u, ViewUpdate::Health { health, food: 6, .. } if (*health - 4.0).abs() < 1e-3)));
    assert!(seen.iter().any(|u| matches!(u, ViewUpdate::Experience { level: 7, .. })));
    assert!(seen.iter().any(|u| matches!(u, ViewUpdate::ResourcePack { url, .. } if url == "https://example.org/pack.zip")));
    assert!(seen.iter().any(|u| matches!(u, ViewUpdate::BlockEntity { .. })), "the sign was shown again");
}

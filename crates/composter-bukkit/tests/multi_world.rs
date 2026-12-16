//! A real plugin JVM creating, using and unloading worlds on the native core
//! (`Server.createWorld` / `unloadWorld` / `getWorlds`).

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::{CoreConfig, Server};
use support::{LogCapture, repo_root};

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
fn plugins_create_and_unload_worlds_on_the_native_core() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("multi-world-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit multi-world: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit multi-world: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    let logs = LogCapture::install();
    let server = Server::builder(CoreConfig::default())
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    assert!(server.console_command("multiworld automatic-events".to_owned()));
    let automatic = wait_for(&logs, &server, "automatic chunk events verified");
    assert!(server.console_command("multiworld weather-events".to_owned()));
    let weather = wait_for(&logs, &server, "world weather verified");
    assert!(server.console_command("multiworld disable-test".to_owned()));
    let verified = wait_for(&logs, &server, "multiworld verified");
    // The native command sees the created world under its level key, with its own time (its clock
    // was stopped by its own game rule). Use the Java 26.3 clock query: "daytime"
    // is a legacy Bedrock alias, not a registered Java timeline.
    assert!(
        server.console_command("execute in minecraft:mw_flat run time query time".to_owned())
    );
    let native = verified && wait_for(&logs, &server, "Clock minecraft:overworld is at 1000 tick(s)");
    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert!(weather, "{:#?}", logs.snapshot());
    assert!(automatic, "{:#?}", logs.snapshot());
    assert!(logs.count_containing("ticket cleanup verified") > 0, "{:#?}", logs.snapshot());
    assert!(verified, "{:#?}", logs.snapshot());
    assert!(native, "{:#?}", logs.snapshot());
}

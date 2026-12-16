//! An actual plugin JVM using item meta, dropped items, block queries and server data on the native core.

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::{CoreConfig, Server};
use support::{LogCapture, repo_root};

#[test]
fn bukkit_item_block_and_server_data_reach_the_core() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("server-state-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit server state: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit server state: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    let logs = LogCapture::install();
    let server = Server::builder(CoreConfig::default())
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    assert!(server.console_command("serverstate".to_owned()));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline
        && !server.is_finished()
        && logs.count_containing("serverstate verified") == 0
        && logs.count_containing("AssertionError") == 0
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert_eq!(
        logs.count_containing("serverstate verified"),
        1,
        "{:#?}",
        logs.snapshot()
    );
}

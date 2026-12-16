//! An actual plugin JVM using structures, data packs and plugin advancements on the native core.

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::{CoreConfig, Server};
use support::{LogCapture, repo_root};

#[test]
fn bukkit_structures_data_packs_and_unsafe_data_reach_the_core() {
    let root = repo_root();
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("structures-api-{}", std::process::id()));
    let plugins = base.join("plugins");
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit structures: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit structures: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    let core = CoreConfig {
        datapack_dir: Some(base.join("world/datapacks")),
        ..CoreConfig::default()
    };
    let logs = LogCapture::install();
    let server = Server::builder(core)
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    assert!(server.console_command("structuresapi".to_owned()));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline
        && !server.is_finished()
        && logs.count_containing("structuresapi verified") == 0
        && logs.count_containing("structuresapi FAILED") == 0
        && logs.count_containing("AssertionError") == 0
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert_eq!(
        logs.count_containing("structuresapi verified"),
        1,
        "{:#?}",
        logs.snapshot()
    );
    // The plugin advancement went through the world's bukkit pack and is gone again.
    let pack = base.join("world/datapacks/bukkit");
    assert!(pack.join("pack.mcmeta").is_file());
    let mut left = Vec::new();
    let mut dirs = vec![pack.join("data")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                left.push(path);
            }
        }
    }
    assert!(left.is_empty(), "{left:?}");
}
//! An actual plugin JVM operating on the native server's world, including the save path.

mod support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::{CoreConfig, Server};
use composter_world::persist::{OpEntry, PlayerData, StateStorage, WorldData};
use composter_world::{Difficulty, Position, Rotation, StorageError};
use support::{LogCapture, repo_root};
use uuid::Uuid;

struct RecordedWorld(Arc<Mutex<Vec<WorldData>>>);

impl StateStorage for RecordedWorld {
    fn load_player(&mut self, _: Uuid) -> Result<Option<PlayerData>, StorageError> {
        Ok(None)
    }

    fn save_player(&mut self, _: Uuid, _: &PlayerData) -> Result<(), StorageError> {
        Ok(())
    }

    fn load_world(&mut self) -> Result<Option<WorldData>, StorageError> {
        Ok(None)
    }

    fn save_world(&mut self, data: &WorldData) -> Result<(), StorageError> {
        self.0.lock().unwrap().push(data.clone());
        Ok(())
    }

    fn load_ops(&mut self) -> Result<Vec<OpEntry>, StorageError> {
        Ok(Vec::new())
    }

    fn save_ops(&mut self, _: &[OpEntry]) -> Result<(), StorageError> {
        Ok(())
    }
}

#[test]
fn bukkit_world_state_reaches_native_world_and_save() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("world-state-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit world state: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit world state: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    let logs = LogCapture::install();
    let saves = Arc::new(Mutex::new(Vec::new()));
    let server = Server::builder(CoreConfig::default())
        .state_storage(Box::new(RecordedWorld(Arc::clone(&saves))))
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    assert!(server.console_command("worldstate".to_owned()));
    // This is the native command, so its result also witnesses the plugin's mutation.
    assert!(server.console_command("difficulty".to_owned()));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline
        && !server.is_finished()
        && (logs.count_containing("worldstate verified") == 0
            || logs.count_containing("The difficulty is Hard") == 0)
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert_eq!(
        logs.count_containing("worldstate verified"),
        1,
        "{:#?}",
        logs.snapshot()
    );
    assert_eq!(
        logs.count_containing("The difficulty is Hard"),
        1,
        "{:#?}",
        logs.snapshot()
    );

    let saves = saves.lock().unwrap();
    let from_plugin_save = saves.iter().find(|world| world.time_of_day == 321).unwrap();
    assert_eq!(from_plugin_save.difficulty, Difficulty::Hard);
    assert_eq!(
        from_plugin_save.spawn,
        Position {
            x: -7.5,
            y: 83.0,
            z: 19.5
        }
    );
    assert_eq!(
        from_plugin_save.spawn_rotation,
        Rotation {
            yaw: 125.0,
            pitch: -35.0
        }
    );
}

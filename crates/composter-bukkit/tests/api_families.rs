//! A real plugin JVM on the native core: the API added for game rules, spawning, ray casts and
//! riding, and the mob events the core now reports (spawn, damage, death).

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::{CoreConfig, Server};
use support::{LogCapture, repo_root};

fn wait_for(
    logs: &LogCapture,
    server: &composter_core::ServerHandle,
    needle: &str,
    count: usize,
) -> bool {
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

#[test]
fn bukkit_api_families_reach_the_native_core() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("api-families-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit API families: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit API families: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    let logs = LogCapture::install();
    let server = Server::builder(CoreConfig::default())
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    assert!(server.console_command("apifamilies".to_owned()));
    let verified = wait_for(&logs, &server, "apifamilies verified", 1);

    // What a plugin spawns itself reports CUSTOM; the core's own spawns report DEFAULT.
    let mut core_events = Vec::new();
    if verified {
        // Queued together so the cow is still loaded (no player keeps its chunk) when it is hit.
        assert!(server.console_command("summon minecraft:cow 8 100 8".to_owned()));
        assert!(server.console_command("damage @e[type=minecraft:cow,limit=1] 2".to_owned()));
        assert!(server.console_command("kill @e[type=minecraft:cow]".to_owned()));
        core_events.push(wait_for(&logs, &server, "APIEVENT spawn cow DEFAULT", 1));
        core_events.push(wait_for(
            &logs,
            &server,
            "APIEVENT damage cow CUSTOM by=none",
            1,
        ));
        core_events.push(wait_for(&logs, &server, "APIEVENT death cow", 1));
    }
    // World mechanics: a falling block lands (EntityChangeBlockEvent), concrete powder turns solid in
    // water (BlockFormEvent).
    let mut mechanics = Vec::new();
    if verified {
        for command in [
            "forceload add 40 40",
            "setblock 40 -60 40 minecraft:water",
            "setblock 40 -50 40 minecraft:red_concrete_powder",
            "setblock 41 -50 40 minecraft:sand",
        ] {
            assert!(server.console_command(command.to_owned()));
        }
        mechanics.push(wait_for(&logs, &server, "APIEVENT entity_change_block falling_block", 1));
        mechanics.push(wait_for(&logs, &server, "APIEVENT block_form RED_CONCRETE", 1));
    }
    // The core's own save command reaches plugins as WorldSaveEvent, once per dimension.
    let saved = verified && {
        assert!(server.console_command("save-all".to_owned()));
        wait_for(&logs, &server, "APIEVENT world_save", 3)
    };
    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert!(saved, "core saves fire WorldSaveEvent: {:#?}", logs.snapshot());
    assert!(verified, "{:#?}", logs.snapshot());
    assert_eq!(
        logs.count_containing("APIEVENT block_data registry facts verified"),
        1,
        "block data read from native world snapshots: {:#?}",
        logs.snapshot()
    );
    assert!(
        logs.count_containing("APIEVENT spawn cow CUSTOM") >= 1,
        "World.spawn fires CreatureSpawnEvent: {:#?}",
        logs.snapshot()
    );
    assert!(
        logs.count_containing("APIEVENT vehicle_enter horse pig") >= 1
            && logs.count_containing("APIEVENT vehicle_exit horse pig") >= 1,
        "riding fires the vehicle events: {:#?}",
        logs.snapshot()
    );
    assert!(
        logs.count_containing("APIEVENT entity_teleport cow") >= 2
            && logs.count_containing("APIEVENT broadcast api extras to=1") >= 1,
        "EntityTeleportEvent and BroadcastMessageEvent fire for API calls: {:#?}",
        logs.snapshot()
    );
    assert_eq!(
        mechanics,
        vec![true, true],
        "falling block and concrete powder events: {:#?}",
        logs.snapshot()
    );
    assert_eq!(
        core_events,
        vec![true, true, true],
        "mob spawn, damage and death events: {:#?}",
        logs.snapshot()
    );
}

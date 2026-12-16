//! A real plugin edits placed flags and heads. Check native updates and fresh disk reads independently.

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::session::{ClientAction, Edition, JoinRequest, PlayerProfile, ViewUpdate};
use composter_core::{CoreConfig, Server};
use composter_world::{BlockPos, BlockEntity, ChunkPos, ChunkStorage};
use composter_nbt::{Compound, Tag};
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
fn placed_decorations_reach_client_updates_and_anvil() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("decoration-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit decoration state: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit decoration state: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    // Keep real Anvil I/O confined to a new test directory.
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).canonicalize().unwrap();
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let world = tmp.join(format!("decoration-state-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&world).unwrap();
    let logs = LogCapture::install();
    let server = Server::builder(CoreConfig::default())
        .storage(Box::new(composter_anvil::AnvilStorage::open(&world).unwrap()))
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    let (reply, rx) = tokio::sync::oneshot::channel();
    server.join(JoinRequest {
        address: None,
        profile: PlayerProfile {
            uuid: Uuid::from_u128(0xdeca),
            name: "viewer".into(),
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

    assert!(server.console_command("decorationprobe".to_owned()));
    let ok = wait_for(&logs, &server, "decorationprobe verified");
    let banner = BlockPos::new(3, -60, 3);
    let skull = BlockPos::new(5, -60, 3);
    let mut flag_update = None;
    let mut head_update = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while ok && Instant::now() < deadline {
        while let Ok(update) = connection.updates.try_recv() {
            if let ViewUpdate::BlockEntity { pos, entity, .. } = update
                && let BlockEntity::Decoration(data) = &*entity
            {
                if pos == banner {
                    flag_update = Some(data.client_fields());
                } else if pos == skull {
                    head_update = Some(data.client_fields());
                }
            }
        }
        if flag_update.is_some() && head_update.is_some() { break; }
        std::thread::sleep(Duration::from_millis(20));
    }
    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert!(ok, "{:#?}", logs.snapshot());

    let chunk = composter_anvil::AnvilStorage::open(&world).unwrap()
        .load(ChunkPos { x: 0, z: 0 }).unwrap().expect("saved chunk");
    assert_eq!(world.canonicalize().unwrap().parent(), Some(tmp.as_path()));
    std::fs::remove_dir_all(&world).unwrap();

    let layer = |pattern: &str, color: &str| Tag::Compound(Compound::new().with("pattern", pattern).with("color", color));
    let flag = Compound::new().with("patterns", Tag::List(vec![
        layer("minecraft:stripe_bottom", "red"), layer("minecraft:creeper", "black"),
    ]));
    let head = Compound::new()
        .with("profile", Tag::Compound(Compound::new()
            .with("name", "TileProbe")
            .with("id", Tag::IntArray(vec![0x10203040, 0x50607080, 0x90a0b0c0u32 as i32, 0xd0e0f001u32 as i32]))
            .with("texture", "minecraft:entity/player/wide/steve")
            .with("model", "wide")))
        .with("note_block_sound", "probe:note_block.custom");
    assert_eq!(flag_update.as_ref(), Some(&flag), "banner update");
    assert_eq!(head_update.as_ref(), Some(&head), "head update");
    for (pos, id, expected, value) in [
        (banner, "minecraft:banner", flag, Tag::Int(37)),
        (skull, "minecraft:skull", head, Tag::string("head-value")),
    ] {
        let Some(BlockEntity::Decoration(data)) = chunk.block_entity(pos) else { panic!("missing {id}") };
        assert_eq!(data.id(), id);
        let pdc = Compound::new().with("probe:decoration", value);
        assert_eq!(data.fields(), expected.with("PublicBukkitValues", Tag::Compound(pdc)), "{id} persisted");
    }
    let rotated = chunk.get_block(5, -60, 3);
    assert!(composter_data::blocks::properties(rotated).any(|p| p == ("rotation", "9")));
    assert_eq!(composter_data::blocks::name(chunk.get_block(7, -60, 3)), Some("minecraft:stone"));
    assert!(chunk.block_entity(BlockPos::new(7, -60, 3)).is_none());
}

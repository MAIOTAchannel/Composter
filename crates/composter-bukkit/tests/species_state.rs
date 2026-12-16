//! A real plugin JVM on the native core: the typed entity interfaces read and write the species state of the core's
//! mobs (`Ageable`, `Animals`, `Tameable`, `Sittable`, `Wolf`, `Creeper`, `Goat`, `Allay`, `Steerable`, `Villager`, `AbstractCubeMob`).

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::session::{ClientAction, Edition, EntityKind, JoinRequest, PlayerProfile, ViewUpdate};
use composter_core::{CoreConfig, Server};
use composter_world::{ChunkPos, ChunkStorage};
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
fn species_state_of_typed_entities_goes_through_the_core() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("species-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit species state: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit species state: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    // Keep real Anvil I/O confined to a new test directory.
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).canonicalize().unwrap();
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let world = tmp.join(format!("species-goat-{}-{nonce}", std::process::id()));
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
            uuid: Uuid::from_u128(0x5bec),
            name: "breeder".into(),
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

    assert!(server.console_command("specprobe".to_owned()));
    let ok = wait_for(&logs, &server, "specprobe verified");
    // The JVM put its typed spawn-egg result into the player's hand. Consume
    // it through ordinary game input and verify both sync and Anvil below.
    if ok {
        connection.actions.blocking_send(ClientAction::UseItemOn {
            hand: composter_core::session::Hand::Off,
            pos: composter_world::BlockPos::new(3, -61, 1),
            face: composter_core::session::Face::Up,
            cursor: [0.5, 1.0, 0.5],
        }).unwrap();
        connection.actions.blocking_send(ClientAction::UseItemOn {
            hand: composter_core::session::Hand::Main,
            pos: composter_world::BlockPos::new(2, -61, 2),
            face: composter_core::session::Face::Up,
            cursor: [0.5, 1.0, 0.5],
        }).unwrap();
    }
    // Match the plugin's goat by UUID, not just by species. Read the state actually
    // sent to the attached player, independently of Bukkit's getter results.
    let goat = logs.snapshot().iter().find_map(|line| {
        let (_, tail) = line.text.split_once("specprobe goat ")?;
        Uuid::parse_str(tail.get(..36)?).ok()
    });
    let mut visible = None;
    let mut tracked = None;
    let mut offspring = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while ok && goat.is_some() && (visible != Some((true, true, false)) || offspring.is_none())
        && Instant::now() < deadline
    {
        while let Ok(update) = connection.updates.try_recv() {
            match update {
                ViewUpdate::EntitySpawn(spawn) if Some(spawn.uuid) == goat => {
                    if let EntityKind::Mob(mob) = spawn.kind {
                        tracked = Some(spawn.entity_id);
                        visible = mob.pose.goat;
                    }
                }
                ViewUpdate::EntitySpawn(spawn) => {
                    if let EntityKind::Mob(mob) = spawn.kind
                        && mob.baby && mob.health == 5.0
                        && mob.custom_name == Some(composter_nbt::Tag::String("Pip".into()))
                    {
                        offspring = Some(spawn.uuid);
                    }
                }
                ViewUpdate::EntityMobState { entity_id, mob } if Some(entity_id) == tracked => {
                    visible = mob.pose.goat;
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert!(ok && goat.is_some(), "{:#?}", logs.snapshot());
    assert_eq!(visible, Some((true, true, false)), "screaming, left and right horn in the player view");
    let chunk = composter_anvil::AnvilStorage::open(&world).unwrap()
        .load(ChunkPos { x: 0, z: 0 }).unwrap().expect("saved spawn chunk");
    assert_eq!(world.canonicalize().unwrap().parent(), Some(tmp.as_path()));
    std::fs::remove_dir_all(&world).unwrap();
    let Some(composter_world::BlockEntity::Container { items, custom_name, .. }) =
        chunk.block_entity(composter_world::BlockPos::new(3, -60, 1))
    else {
        panic!("the off-hand shulker box should have been placed and saved");
    };
    assert_eq!(custom_name.as_deref(), Some("market"));
    assert_eq!(items.iter().flatten().count(), 1);
    let apple = items[26].as_ref().unwrap();
    assert_eq!(composter_data::items::name(apple.item), Some("minecraft:apple"));
    assert_eq!(apple.count, 3);
    assert_eq!(apple.meta.as_ref().unwrap().custom_name.as_deref(), Some("orchard"));
    let offspring = offspring.expect("the player's typed egg should spawn a named baby in view");
    let pig = chunk.entities.iter().find(|e| e.uuid == offspring).expect("saved egg offspring");
    assert_eq!(pig.id, "minecraft:pig");
    assert_eq!(pig.common.custom_name(), Some(composter_nbt::Tag::String("Pip".into())));
    assert_eq!(pig.common.extra.get("AgeLocked"), Some(&composter_nbt::Tag::Byte(1)));
    assert!(matches!(pig.data, composter_world::EntityData::Mob { health: 5.0, age: Some(-121), .. }));
    let villager = logs.snapshot().iter().find_map(|line| {
        let (_, tail) = line.text.split_once("specprobe villager ")?;
        Uuid::parse_str(tail.get(..36)?).ok()
    }).expect("JVM logged the villager UUID");
    let cloud = logs.snapshot().iter().find_map(|line| {
        let (_, tail) = line.text.split_once("specprobe cloud ")?;
        Uuid::parse_str(tail.get(..36)?).ok()
    }).expect("JVM logged the cloud UUID");
    let area = chunk.entities.iter().find(|record| record.uuid == cloud).expect("saved cloud");
    assert_eq!(area.id, "minecraft:area_effect_cloud");
    assert!(matches!(area.data, composter_world::EntityData::Special));
    let extra = &area.common.extra;
    assert_eq!(extra.get_i32("WaitTime"), Some(1200));
    assert_eq!(extra.get_i32("DurationOnUse"), Some(-11));
    assert_eq!(extra.get_i32("ReapplicationDelay"), Some(37));
    assert_eq!(extra.get("RadiusOnUse"), Some(&composter_nbt::Tag::Float(-0.25)));
    let particle = extra.get("custom_particle").and_then(composter_nbt::Tag::as_compound).unwrap();
    assert_eq!(particle.get_str("type"), Some("minecraft:dust"));
    assert_eq!(particle.get_i32("color"), Some(0x778899));
    assert_eq!(particle.get("scale"), Some(&composter_nbt::Tag::Float(1.5)));
    let contents = extra.get("potion_contents").and_then(composter_nbt::Tag::as_compound).unwrap();
    assert_eq!(contents.get_str("potion"), Some("minecraft:poison"));
    assert_eq!(contents.get_i32("custom_color"), Some(0x102030));
    let Some(composter_nbt::Tag::List(custom)) = contents.get("custom_effects") else { panic!("custom effects") };
    assert_eq!(custom[0].as_compound().unwrap().get_i32("duration"), Some(95));
    let owner = villager.as_bytes().as_chunks::<4>().0.iter().map(|&b| i32::from_be_bytes(b)).collect();
    assert_eq!(extra.get("Owner"), Some(&composter_nbt::Tag::IntArray(owner)));
    assert_eq!(chunk.entities.iter().filter(|r| r.id == "minecraft:area_effect_cloud").count(), 1);
    let npc = chunk.entities.iter().find(|record| record.uuid == villager).expect("saved villager");
    assert_eq!(npc.id, "minecraft:villager");
    let offers = npc.common.extra.get("Offers").and_then(composter_nbt::Tag::as_compound).expect("offers");
    let Some(composter_nbt::Tag::List(recipes)) = offers.get("Recipes") else { panic!("saved recipes") };
    assert_eq!(recipes.len(), 2);
    let trade = recipes[1].as_compound().unwrap();
    for (k, v) in [("maxUses", 11), ("uses", 2), ("xp", 7), ("specialPrice", -1), ("demand", 4)] {
        assert_eq!(trade.get_i32(k), Some(v), "{k}");
    }
    assert_eq!(trade.get("priceMultiplier"), Some(&composter_nbt::Tag::Float(0.25)));
    assert_eq!(trade.get("rewardExp"), Some(&composter_nbt::Tag::Byte(0)));
    for (k, name, count) in [("buy", "minecraft:emerald", 2), ("buyB", "minecraft:paper", 5), ("sell", "minecraft:apple", 3)] {
        let stack = trade.get(k).unwrap().as_compound().unwrap();
        assert_eq!(stack.get_str("id"), Some(name));
        assert_eq!(stack.get_i32("count"), Some(count));
    }
    assert_eq!(npc.common.extra.get("mcs_gossip_decay_time"), Some(&composter_nbt::Tag::Long(54321)));
    let Some(composter_nbt::Tag::List(gossip)) = npc.common.extra.get("Gossips") else {
        panic!("real villager gossip missing");
    };
    assert_eq!(gossip.len(), 2);
    for kind in ["major_positive", "trading"] {
        assert!(gossip.iter().filter_map(composter_nbt::Tag::as_compound).any(|entry| {
            entry.get_str("Type") == Some(kind) && entry.get_i32("Value") == Some(20)
                && entry.get("Target") == Some(&composter_nbt::Tag::IntArray(vec![0, 0, 0, 0x5bec]))
        }), "missing reputation {kind}");
    }
    let allay = logs.snapshot().iter().find_map(|line| {
        let (_, tail) = line.text.split_once("specprobe allay ")?;
        Uuid::parse_str(tail.get(..36)?).ok()
    }).expect("JVM logged the parent UUID");
    let parent = chunk.entities.iter().find(|record| record.uuid == allay).expect("saved allay");
    assert_eq!(parent.id, "minecraft:allay");
    for carrier in [parent, npc] {
        let Some(composter_nbt::Tag::List(inventory)) = carrier.common.extra.get("Inventory") else {
            panic!("saved inventory: {}", carrier.id);
        };
        assert_eq!(inventory.len(), 1);
        let item = inventory[0].as_compound().unwrap();
        assert_eq!(item.get_str("id"), Some("minecraft:paper"));
        assert_eq!(item.get_i32("count"), Some(5));
        assert!(item.get("Slot").is_none(), "InventoryCarrier is not a chest");
    }
    assert_eq!(parent.common.extra.get("DuplicationCooldown"), Some(&composter_nbt::Tag::Long(-4_294_967_303)));
    assert_eq!(chunk.entities.iter().filter(|record| record.id == "minecraft:allay").count(), 2,
        "the cancelled duplicate was not saved");
    let saved = chunk.entities.iter().find(|record| Some(record.uuid) == goat).expect("saved probe goat");
    assert_eq!(saved.id, "minecraft:goat");
    for (key, value) in [("IsScreamingGoat", 1), ("HasLeftHorn", 1), ("HasRightHorn", 0)] {
        assert_eq!(saved.common.extra.get(key), Some(&composter_nbt::Tag::Byte(value)));
    }
    for key in ["bukkit:Screaming", "bukkit:LeftHorn", "bukkit:RightHorn"] {
        assert!(saved.common.extra.get(key).is_none(), "unexpected proxy-only data {key}");
    }
}

//! Exercise hook installation, worker JNI and the plugin's cancellation result together.
mod support;

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::{CoreConfig, Server};
use composter_world::{
    Chunk, ChunkGenerator, ChunkPos, Dimension, FlatGenerator, StructureHooks, StructureSite,
};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use support::{LogCapture, repo_root};

struct Probe(mpsc::Sender<Arc<dyn StructureHooks>>, std::sync::OnceLock<Arc<dyn StructureHooks>>);

/// Record what the command actually commits, not just what JNI returned.
struct Saved(mpsc::Sender<Chunk>);

impl composter_world::ChunkStorage for Saved {
    fn load(&mut self, pos: ChunkPos) -> Result<Option<Chunk>, composter_world::StorageError> {
        if pos.x != 0 || pos.z != 0 {
            return Ok(None);
        }
        let mut chunk = FlatGenerator.generate(pos);
        chunk.entities.push(composter_world::EntityRecord {
            id: "minecraft:armor_stand".into(),
            uuid: uuid::Uuid::from_u128(123),
            position: [4.5, -60.0, 4.5],
            motion: [0.; 3],
            rotation: [0.; 2],
            on_ground: true,
            common: Default::default(),
            data: composter_world::EntityData::ArmorStand(Box::new(composter_world::ArmorStandData {
                equipment: Default::default(),
                health: 20.,
                invisible: false,
                small: false,
                show_arms: false,
                no_base_plate: false,
                marker: false,
                disabled_slots: 0,
                pose: [[0.; 3]; 6],
            })),
        });
        Ok(Some(chunk))
    }
    fn save(&mut self, chunk: &Chunk) -> Result<(), composter_world::StorageError> {
        if chunk.block_entity(composter_world::BlockPos::new(2, 70, 2)).is_some() {
            self.0.send(chunk.clone()).unwrap();
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<(), composter_world::StorageError> {
        Ok(())
    }
}

impl ChunkGenerator for Probe {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        FlatGenerator.generate(pos)
    }
    fn is_flat(&self) -> bool {
        true
    }
    fn sea_level(&self) -> i32 {
        FlatGenerator.sea_level()
    }
    fn install_structure_hooks(&self, dim: Dimension, hooks: Arc<dyn StructureHooks>) {
        if dim == Dimension::Overworld {
            self.1.get_or_init(|| hooks.clone());
            self.0.send(hooks).unwrap();
        }
    }
    fn place(
        &self, _: &composter_world::PlaceRequest, pos: (i32, i32, i32), _: i64, _: &dyn composter_world::PlaceWorld,
    ) -> Result<composter_world::PlaceOutput, composter_world::PlaceError> {
        use composter_nbt::{Compound, Tag};
        assert_eq!(pos, (2, 70, 2));
        let site = StructureSite {
            dimension: Dimension::Overworld, id: "minecraft:village_plains",
            chunk: (0, 0), bounds: [2, 70, 2, 6, 70, 2],
        };
        let write = |x, id| composter_world::StructureWrite {
            pos: (x, 70, 2), previous: 0, state: composter_data::blocks::default_state(id).unwrap().0 as u16,
        };
        let mut blocks = [
            write(2, "minecraft:barrel"),
            write(4, "minecraft:chest"),
            write(5, "minecraft:barrel"),
            write(6, "minecraft:cobblestone"),
        ];
        let slot = Compound::new().with("id", "minecraft:book").with("count", 3i32).with("Slot", Tag::Byte(4));
        let untouched = Compound::new().with("id", "minecraft:paper").with("count", 2i32).with("Slot", Tag::Byte(9))
            .with("components", Compound::new().with("minecraft:custom_name",
                Compound::new().with("text", "Ledger").with("color", "green")));
        let tile = Compound::new().with("id", "minecraft:barrel").with("CustomName", "Generated")
            .with("PublicBukkitValues", Compound::new().with("probe:level", 8i32))
            .with("Items", Tag::List(vec![Tag::Compound(slot), Tag::Compound(untouched)]));
        let chest = tile.clone().with("id", "minecraft:chest").with("CustomName", "Single");
        let offset = (70 + 64) * 256 + 2 * 16 + 2;
        let pending = Compound::new().with("id", "minecraft:barrel").with("CustomName", "Pending")
            .with("LootTable", "minecraft:chests/simple_dungeon").with("LootTableSeed", 71i64);
        let mut tiles = std::collections::BTreeMap::from([(offset, tile), (offset + 2, chest), (offset + 3, pending)]);
        let mut additions = Vec::new();
        let region = composter_world::StructureRegion {
            additions: &mut additions,
            min_y: -64, states: &mut vec![0; 384 * 256], tiles: &mut tiles,
            biomes: &mut vec![0; 384 * 4], biome_names: &["minecraft:plains".into()],
        };
        self.1.get().unwrap().transform(site, true, &mut blocks, &mut [], region);
        Ok(composter_world::PlaceOutput {
            blocks: blocks.iter().map(|b| (b.pos, u32::from(b.state))).collect(),
            block_entities: vec![(pos, tiles.remove(&offset).unwrap()),
                ((4, 70, 2), tiles.remove(&(offset + 2)).unwrap()),
                ((5, 70, 2), tiles.remove(&(offset + 3)).unwrap())],
            template_mobs: additions,
            ..Default::default()
        })
    }
}

#[test]
fn a_real_plugin_can_veto_a_start_from_a_generation_worker() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("structure-events-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit structure events: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit structure events: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    let logs = LogCapture::install();
    let (tx, rx) = mpsc::channel();
    let (saved, snapshots) = mpsc::channel();
    let server = Server::builder(CoreConfig::default())
        .storage(Box::new(Saved(saved)))
        .generator(Arc::new(Probe(tx, Default::default())))
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    let hooks = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("generator hook");
    let site = StructureSite {
        dimension: Dimension::Overworld,
        id: "minecraft:village_plains",
        chunk: (-1, 2),
        bounds: [-16, 60, 32, 19, 68, 48],
    };
    assert!(hooks.allow_spawn(site));
    assert!(server.console_command("connprobe on".to_owned()));
    let deadline = Instant::now() + Duration::from_secs(20);
    while logs.count_containing("conn probe on") == 0 {
        assert!(Instant::now() < deadline, "{:?}", logs.snapshot());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!hooks.allow_spawn(site), "{:?}", logs.snapshot());
    assert!(hooks.allow_spawn(StructureSite {
        chunk: (0, 2),
        ..site
    }));
    assert_eq!(
        logs.count_containing(
            "conn structure minecraft:village_plains async=true primary=false chunk=-1,2"
        ),
        1
    );
    assert!(hooks.observes_generation());
    let state = |name| composter_data::blocks::default_state(name).unwrap().0 as u16;
    let mut blocks = [
        composter_world::StructureWrite {
            pos: (-15, 62, 32),
            previous: 0,
            state: state("minecraft:stone"),
        },
        composter_world::StructureWrite {
            pos: (-14, 62, 32),
            previous: 0,
            state: state("minecraft:dirt"),
        },
        composter_world::StructureWrite {
            pos: (-11, 62, 32),
            previous: 0,
            state: state("minecraft:barrel"),
        },
    ];
    use composter_nbt::{Compound, Tag};
    let entity = |id: &str| Compound::new()
        .with("id", Tag::string(id))
        .with("Pos", Tag::List(vec![Tag::Double(-14.5), Tag::Double(63.0), Tag::Double(32.5)]));
    let mut entities = [
        entity("minecraft:villager"),
        entity("minecraft:cow")
            .with("UUID", Tag::IntArray(vec![1, 2, 3, 4]))
            .with("Health", Tag::Float(10.0)),
    ];
    let original = entities.clone();
    let mut states = vec![0; 384 * 256];
    let offset = (62 + 64) * 256 + 4;
    states[offset] = state("minecraft:barrel");
    states[offset + 2] = state("minecraft:barrel");
    let tile = Compound::new().with("id", "minecraft:barrel").with("CustomName", "Library")
        .with("Items", Tag::List(vec![Tag::Compound(Compound::new().with("id", "minecraft:book")
            .with("count", 3i32).with("Slot", Tag::Byte(4)))]));
    let mut tiles = std::collections::BTreeMap::from([
        (offset, tile.clone()),
        (offset + 1, tile.clone().with("CustomName", "Generated")),
        (offset + 2, tile.clone().with("CustomName", "ReplaceMe")),
    ]);
    let mut cells = vec![1; states.len() / 64];
    let mut additions = Vec::new();
    let region = composter_world::StructureRegion {
        additions: &mut additions,
        min_y: -64, states: &mut states, tiles: &mut tiles,
        biomes: &mut cells, biome_names: &["minecraft:desert".into(), "minecraft:plains".into()],
    };
    assert_eq!(hooks.transform(site, false, &mut blocks, &mut entities, region), vec![0]);
    assert_eq!(additions.len(), 2, "{:?}", logs.snapshot());
    let bird = additions[1].data();
    assert_eq!(bird.get_str("id"), Some("minecraft:chicken"));
    assert_eq!(bird.get("Age"), Some(&Tag::Int(-12000)));
    assert_eq!(bird.get_str("CustomName"), Some("Meadow"));
    assert_eq!(bird.get("NoAI"), Some(&Tag::Byte(1)));
    let mob = additions[0].data();
    assert_eq!(mob.get_str("id"), Some("minecraft:cow"));
    assert_eq!(mob.get_str("variant"), Some("minecraft:warm"));
    assert_eq!(mob.get_str("CustomName"), Some("Garden"));
    assert_eq!(mob.get_i32("Age"), Some(-24000));
    assert_eq!(mob.get("Health"), Some(&Tag::Float(6.5)));
    assert_eq!(mob.get("NoAI"), Some(&Tag::Byte(1)));
    assert_eq!(mob.get("Pos"), Some(&Tag::List(vec![Tag::Double(-10.75), Tag::Double(63.0), Tag::Double(32.25)])));
    assert!(mob.get("UUID").is_none());
    assert_eq!(cells[((62 + 64) / 4) * 16], 0, "{:?}", logs.snapshot());
    assert_eq!(cells.iter().filter(|&&id| id == 0).count(), 1);
    assert_eq!(logs.count_containing("conn replaced generation container rejected"), 1);
    assert_eq!(states[offset + 2], state("minecraft:stone"));
    let expected_tile = tile.with("CustomName", "Books").with("LootTableSeed", Tag::Long(92))
        .with("lock", Compound::new().with("components", Compound::new().with("minecraft:custom_name", "Archive")))
        .with("Items", Tag::List(vec![Tag::Compound(Compound::new().with("id", "minecraft:book")
            .with("count", 5i32).with("Slot", Tag::Byte(4)))]))
        .with("x", -12i32).with("y", 62i32).with("z", 32i32);
    assert_eq!(tiles[&offset], expected_tile, "{:?}", logs.snapshot());
    assert_eq!(tiles[&(offset + 1)].get_str("CustomName"), Some("Treasure"));
    assert_eq!(entities[0], original[0]);
    let expected = original[1].clone()
        .with("Age", -900i32)
        .with("Health", 5.5f32)
        .with("CustomName", Tag::string("Pasture"))
        .with("CustomNameVisible", Tag::Byte(1))
        .with("NoAI", Tag::Byte(1))
        .with("PersistenceRequired", Tag::Byte(1))
        .with("Tags", Tag::List(vec![Tag::string("generated")]));
    assert_eq!(entities[1], expected, "{:?}", logs.snapshot());
    assert_eq!(states[(62 + 64) * 256], state("minecraft:emerald_block"));
    let rotated = composter_data::blocks::state_from_properties("minecraft:spruce_log", &[("axis", "z")]).unwrap();
    assert_eq!(states[(62 + 64) * 256 + 3], rotated.0 as u16);
    assert_eq!(
        blocks[0].state,
        state("minecraft:gold_block"),
        "{:?}",
        logs.snapshot()
    );
    assert_eq!(blocks[1].state, state("minecraft:dirt"));
    assert_eq!(
        logs.count_containing("conn generate WORLD_GENERATION async=true primary=false"),
        1
    );
    assert!(server.console_command("forceload add 2 2".to_owned()));
    let deadline = Instant::now() + Duration::from_secs(5);
    while logs.count_containing("conn stand equipped") == 0 {
        assert!(Instant::now() < deadline, "{:?}", logs.snapshot());
        assert!(server.console_command("connprobe stand".to_owned()));
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(server.console_command("place structure minecraft:village_plains 2 70 2".to_owned()));
    assert!(server.console_command("save-all".to_owned()));
    let chunk = snapshots.recv_timeout(Duration::from_secs(15)).unwrap_or_else(|e| panic!("{e:?}: {:?}", logs.snapshot()));
    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
    assert_eq!(logs.count_containing("conn generation inventories committed"), 1, "{:?}", logs.snapshot());
    check_anvil_inventories(&chunk);
    let records = &chunk.entities;
    let stand = records.iter().find(|e| e.uuid.as_u128() == 123).expect("saved stand");
    let composter_world::EntityData::ArmorStand(data) = &stand.data else { panic!("wrong record") };
    let item = |i: usize| data.equipment[i].as_ref().map(|s| (composter_data::items::name(s.item).unwrap(), s.count));
    assert_eq!(item(0), None);
    assert_eq!(item(1), Some(("minecraft:book", 3)));
    assert_eq!(item(2), Some(("minecraft:diamond_boots", 1)));
    assert_eq!(item(5), Some(("minecraft:iron_helmet", 1)));
    let cows: Vec<_> = records.iter().filter(|e| e.id == "minecraft:cow").collect();
    assert_eq!(cows.len(), 1, "{records:?}");
    assert!(!records.iter().any(|e| e.id == "minecraft:pig"));
    let bird = records.iter().find(|e| e.id == "minecraft:chicken").expect("region spawn");
    assert_eq!(bird.common.extra.get_str("CustomName"), Some("Meadow"));
    assert_eq!(bird.common.extra.get("NoAI"), Some(&Tag::Byte(1)));
    let cow = cows[0];
    let composter_world::EntityData::Mob { health, age, .. } = &cow.data else { panic!("cow record") };
    assert_eq!(*health, 6.5);
    assert!(age.is_some_and(|age| (-24000..0).contains(&age)), "baby at save: {age:?}");
    assert_eq!(cow.common.extra.get_str("CustomName"), Some("Garden"));
    assert_eq!(cow.common.extra.get_str("variant"), Some("minecraft:warm"));
    assert_eq!(cow.common.extra.get("NoAI"), Some(&Tag::Byte(1)));
    assert_ne!(cow.uuid.as_u128(), 0);
    // Both inventories, including the custom name and PDC, were checked after Anvil reload.
    assert_eq!(logs.count_containing("conn generate COMMAND async=false primary=true"), 1);
    assert!(hooks.allow_spawn(site), "detached after shutdown");
    assert!(!hooks.observes_generation());
}

/// Persist the exact chunk passed to the storage hook for /save-all, close the
/// storage and load a second time. Only this test's fresh target directory is used.
fn check_anvil_inventories(chunk: &Chunk) {
    use composter_nbt::Tag;
    use composter_world::{BlockEntity, BlockPos, ChunkStorage};
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).canonicalize().unwrap();
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = root.join(format!("generation-tiles-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    {
        let mut disk = composter_anvil::AnvilStorage::open(&dir).unwrap();
        disk.save(chunk).unwrap();
        disk.flush().unwrap();
    }
    let loaded = composter_anvil::AnvilStorage::open(&dir).unwrap().load(chunk.pos).unwrap().unwrap();
    assert_eq!(dir.canonicalize().unwrap().parent(), Some(root.as_path()));
    std::fs::remove_dir_all(&dir).unwrap();
    let mut birds = loaded.entities.iter().filter(|e| e.id == "minecraft:chicken");
    let bird = birds.next().expect("region spawn after Anvil reload");
    assert!(birds.next().is_none());
    let saved = composter_anvil::entity_to_nbt(bird);
    assert!(matches!(saved.get("Age"), Some(Tag::Int(-12000..=-11900))), "{saved:?}");
    assert_eq!(bird.common.extra.get_str("CustomName"), Some("Meadow"));
    assert_eq!(bird.common.extra.get("NoAI"), Some(&Tag::Byte(1)));
    let pending = BlockPos::new(5, 70, 2);
    let Some(BlockEntity::Container { items, loot_table, .. }) = loaded.block_entity(pending) else {
        panic!("missing pending loot container");
    };
    assert!(items.iter().all(Option::is_none));
    assert_eq!(loot_table.as_ref(), Some(&("minecraft:chests/simple_dungeon".to_string(), 0x1_0000_0002)));
    assert_eq!(loaded.block_entity(pending), chunk.block_entity(pending));
    for x in [2, 4] {
        let pos = BlockPos::new(x, 70, 2);
        let saved = loaded.block_entity(pos).expect("generated container");
        assert_eq!(Some(saved), chunk.block_entity(pos));
        let BlockEntity::Container { items, custom_name, metadata, loot_table } = saved else { panic!() };
        assert!(loot_table.is_none());
        let tags = metadata.tags();
        let lock = tags.get("lock").and_then(Tag::as_compound).expect("saved lock");
        if x == 2 {
            assert!(lock.get("items").is_none(), "a named key is not restricted to a material");
            assert_eq!(lock.get("components").unwrap().as_compound().unwrap()
                .get_str("minecraft:custom_name"), Some("Ledger key"));
        } else {
            let actual = composter_anvil::container_key(items[0].as_ref().unwrap()).unwrap();
            assert_eq!(lock, &actual, "a generated item key must match the live key predicate");
            assert_eq!(lock.get_str("items"), Some("minecraft:diamond"));
            assert!(lock.get("count").is_none());
        }
        let pdc = tags.get("PublicBukkitValues").and_then(Tag::as_compound).expect("saved PDC");
        assert_eq!(pdc.get_i32("probe:level"), Some(8));
        let name = |slot: usize| {
            let item = items[slot].as_ref().unwrap();
            (composter_data::items::name(item.item).unwrap(), item.count)
        };
        assert_eq!(name(9), ("minecraft:paper", 2));
        let raw = composter_anvil::item_stack_to_nbt(items[9].as_ref().unwrap()).unwrap();
        let styled = raw.get("components").unwrap().as_compound().unwrap()
            .get("minecraft:custom_name").unwrap().as_compound().unwrap();
        assert_eq!(styled.get_str("color"), Some("green"));
        assert_eq!(styled.get_str("text"), Some("Ledger"));
        if x == 2 {
            assert_eq!(custom_name.as_deref(), Some("Treasure"));
            assert_eq!(pdc.get_str("mcstest:source"), Some("command"));
            assert_eq!(name(4), ("minecraft:book", 5));
            assert_eq!(name(26), ("minecraft:apple", 2));
        } else {
            assert_eq!(custom_name.as_deref(), Some("Single"));
            assert!(items[4].is_none());
            assert_eq!(name(0), ("minecraft:diamond", 2));
            let meta = items[0].as_ref().unwrap().meta.as_ref().unwrap();
            assert_eq!(meta.custom_name.as_deref(), Some("Gem"));
        }
    }
}

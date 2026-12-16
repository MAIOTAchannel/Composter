//! Writes a sample world with `composter-anvil` for `cargo xtask check-anvil` (vanilla's own codecs
//! parse the result). Does nothing unless `COMPOSTER_ANVIL_EXPORT_DIR` names the output folder:
//!
//! ```text
//! COMPOSTER_ANVIL_EXPORT_DIR=<dir> cargo test -p composter-anvil --test export_for_vanilla_check
//! cargo xtask check-anvil chunk <dir>/world/dimensions/minecraft/overworld/region/r.0.0.mca 0 0
//! cargo xtask check-anvil entities <dir>/world/dimensions/minecraft/overworld/entities/r.0.0.mca 0 0
//! cargo xtask check-anvil player <dir>/world/players/data/<uuid>.dat
//! cargo xtask check-anvil level <dir>/world
//! cargo xtask check-anvil ops <dir>/server/ops.json
//! ```

mod common;

use std::sync::Arc;

use composter_anvil::{AnvilStateStorage, AnvilStorage};
use composter_nbt::{Compound, Tag};
use composter_world::persist::{OpEntry, PlayerData, StateStorage, WorldData};
use composter_world::{
    BlockEntity, BlockPos, ChunkStorage, Enchantment, GameMode, ItemDiskComponents, ItemMeta,
    ItemStack, Position, Rotation,
};
use uuid::Uuid;

fn item(name: &str) -> u32 {
    composter_data::items::id(name).unwrap()
}

fn fancy() -> ItemStack {
    ItemStack {
        item: item("minecraft:diamond_sword"),
        count: 1,
        damage: 12,
        meta: Some(Arc::new(ItemMeta {
            custom_name_component: None,
            custom_name: Some("Excalibur".into()),
            lore: vec!["first".into(), "second".into()],
            enchantments: vec![
                Enchantment {
                    id: composter_data::enchantments::id("minecraft:sharpness").unwrap() as u16,
                    level: 5,
                },
                Enchantment {
                    id: composter_data::enchantments::id("minecraft:mending").unwrap() as u16,
                    level: 1,
                },
            ],
            stored_enchantments: Vec::new(),
            repair_cost: 0,
            unbreakable: true,
            container: None,
            disk_components: Some(
                ItemDiskComponents::from_nbt(
                    Compound::new()
                        .with(
                            "minecraft:custom_name",
                            Compound::new()
                                .with("text", "Excalibur")
                                .with("color", "red"),
                        )
                        .with(
                            "minecraft:custom_data",
                            Compound::new().with("label", "disk-retained"),
                        )
                        .with("!minecraft:repair_cost", Compound::new()),
                )
                .unwrap(),
            ),
        })),
    }
}

fn stack(id: &str, count: i32) -> Compound {
    Compound::new().with("id", id).with("count", count)
}

fn texts(lines: [&str; 4]) -> Tag {
    Tag::List(lines.iter().map(|l| Tag::string(format!("\"{l}\""))).collect())
}

fn list(items: Vec<Compound>) -> Tag {
    Tag::List(items.into_iter().map(Tag::Compound).collect())
}

/// Block entities of the kinds vanilla worlds hold, read back through
/// [`composter_anvil::block_entity_from_nbt`] exactly as a chunk load does and then saved.
fn add_block_entities(chunk: &mut composter_world::Chunk) {
    let side = |lines| {
        Compound::new()
            .with("messages", texts(lines))
            .with("color", "blue")
            .with("has_glowing_text", true)
    };
    let items = |slots: &[(i8, &str, i32)]| {
        list(
            slots
                .iter()
                .map(|(slot, id, n)| stack(id, *n).with("Slot", *slot))
                .collect(),
        )
    };
    let entries: Vec<(&str, &str, Compound)> = vec![
        (
            "minecraft:oak_sign",
            "minecraft:sign",
            Compound::new()
                .with("front_text", side(["a", "b", "c", "d"]))
                .with("back_text", side(["", "", "", ""]))
                .with("is_waxed", true),
        ),
        (
            "minecraft:red_banner",
            "minecraft:banner",
            Compound::new()
                .with("CustomName", "\"Flag\"")
                .with(
                    "patterns",
                    list(vec![
                        Compound::new().with("pattern", "minecraft:creeper").with("color", "white"),
                        Compound::new().with("pattern", "minecraft:border").with("color", "black"),
                    ]),
                ),
        ),
        (
            "minecraft:spawner",
            "minecraft:mob_spawner",
            Compound::new()
                .with(
                    "SpawnData",
                    Compound::new().with("entity", Compound::new().with("id", "minecraft:zombie")),
                )
                .with("SpawnCount", 4i16)
                .with("MaxNearbyEntities", 6i16)
                .with("RequiredPlayerRange", 16i16)
                .with("Delay", 20i16)
                .with("MinSpawnDelay", 100i16)
                .with("MaxSpawnDelay", 400i16)
                .with("SpawnRange", 3i16),
        ),
        (
            "minecraft:beehive",
            "minecraft:beehive",
            Compound::new().with(
                "bees",
                list(vec![
                    Compound::new()
                        .with("entity_data", Compound::new().with("id", "minecraft:bee"))
                        .with("ticks_in_hive", 10i32)
                        .with("min_ticks_in_hive", 100i32),
                ]),
            ),
        ),
        (
            "minecraft:lectern",
            "minecraft:lectern",
            Compound::new().with("Page", 1i32).with(
                "Book",
                stack("minecraft:written_book", 1).with(
                    "components",
                    Compound::new().with(
                        "minecraft:written_book_content",
                        Compound::new()
                            .with("title", Compound::new().with("raw", "Title"))
                            .with("author", "Author")
                            .with(
                                "pages",
                                list(vec![Compound::new().with("raw", "\"page one\"")]),
                            ),
                    ),
                ),
            ),
        ),
        (
            "minecraft:furnace",
            "minecraft:furnace",
            Compound::new()
                .with("BurnTime", 100i16)
                .with("CookTime", 50i16)
                .with("CookTimeTotal", 200i16)
                .with("Items", items(&[(0, "minecraft:iron_ore", 5), (1, "minecraft:coal", 2)])),
        ),
        (
            "minecraft:brewing_stand",
            "minecraft:brewing_stand",
            Compound::new()
                .with("BrewTime", 200i16)
                .with("Fuel", 10i8)
                .with("Items", items(&[(3, "minecraft:nether_wart", 2), (4, "minecraft:blaze_powder", 1)])),
        ),
        (
            "minecraft:jukebox",
            "minecraft:jukebox",
            Compound::new()
                .with("RecordItem", stack("minecraft:music_disc_cat", 1))
                .with("IsPlaying", false)
                .with("RecordStartTick", 0i64)
                .with("TickCount", 0i64),
        ),
        (
            "minecraft:decorated_pot",
            "minecraft:decorated_pot",
            Compound::new().with("item", stack("minecraft:emerald", 3)),
        ),
        (
            "minecraft:cyan_shulker_box",
            "minecraft:shulker_box",
            Compound::new()
                .with("CustomName", "\"SB\"")
                .with("Items", items(&[(5, "minecraft:golden_apple", 2)])),
        ),
        (
            "minecraft:hopper",
            "minecraft:hopper",
            Compound::new()
                .with("TransferCooldown", 5i32)
                .with("Items", items(&[(2, "minecraft:dirt", 7)])),
        ),
    ];
    for (n, (block, id, extra)) in entries.into_iter().enumerate() {
        let (x, z) = (1 + n as i32, 7);
        let state = composter_data::blocks::default_state(block).unwrap();
        assert!(chunk.set_block(x as usize, 200, z as usize, state));
        let nbt = extra
            .with("id", id)
            .with("x", x)
            .with("y", 200i32)
            .with("z", z);
        match composter_anvil::block_entity_from_nbt(state, &nbt) {
            Some(entity) => {
                chunk.set_block_entity(BlockPos::new(x, 200, z), Some(entity));
            }
            // Kinds the game does not model (banners ...) are stored as raw compounds, as the
            // generator does for structure contents.
            None => chunk.generated_block_entities.push(nbt),
        }
    }
}

/// A generator-style `structures` compound plus loot chests and mobs the way vanilla stores them.
fn add_structures_and_entities(chunk: &mut composter_world::Chunk) {
    chunk.structures = Some(
        Compound::new()
            .with(
                "starts",
                Compound::new().with(
                    "minecraft:village",
                    Compound::new().with("id", "minecraft:village").with("ChunkX", 0i32).with("ChunkZ", 0i32).with("references", 0i32).with("children", Tag::List(Vec::new())),
                ),
            )
            .with("References", Compound::new().with("minecraft:village", Tag::LongArray(vec![0]))),
    );
    let pos = |x: f64, z: f64| Tag::List(vec![Tag::Double(x), Tag::Double(201.0), Tag::Double(z)]);
    let uuid = |n: i32| Tag::IntArray(vec![0, 0, 0, n]);
    let mob = |id: &str, n: i32, x: f64, z: f64| {
        Compound::new()
            .with("id", id)
            .with("Pos", pos(x, z))
            .with("UUID", uuid(n))
            .with("Motion", Tag::List(vec![Tag::Double(0.0); 3]))
            .with("Rotation", Tag::List(vec![Tag::Float(0.0); 2]))
            .with("Health", 20.0f32)
            .with("NoAI", true)
            .with("PersistenceRequired", true)
    };
    let mut zombie = mob("minecraft:zombie", 1, 3.5, 3.5);
    zombie.insert("CustomName", "\"Zed\"");
    zombie.insert("Tags", Tag::List(vec![Tag::string("t1")]));
    zombie.insert(
        "equipment",
        Compound::new().with("head", stack("minecraft:iron_helmet", 1)).with("mainhand", stack("minecraft:iron_sword", 1)),
    );
    let mut villager = mob("minecraft:villager", 2, 5.5, 3.5);
    villager.insert(
        "VillagerData",
        Compound::new().with("type", "minecraft:plains").with("profession", "minecraft:librarian").with("level", 3i32),
    );
    villager.insert(
        "Offers",
        Compound::new().with(
            "Recipes",
            list(vec![
                Compound::new()
                    .with("buy", stack("minecraft:emerald", 5))
                    .with("sell", stack("minecraft:bread", 3))
                    .with("uses", 1i32)
                    .with("maxUses", 12i32)
                    .with("xp", 5i32)
                    .with("rewardExp", true)
                    .with("priceMultiplier", 0.05f32)
                    .with("demand", 2i32)
                    .with("specialPrice", -1i32),
            ]),
        ),
    );
    let mut horse = mob("minecraft:horse", 3, 7.5, 3.5);
    horse.insert("Tame", true);
    horse.insert("Variant", 258i32);
    horse.insert("Owner", uuid(9));
    horse.insert("equipment", Compound::new().with("saddle", stack("minecraft:saddle", 1)));
    let mut cart = Compound::new()
        .with("id", "minecraft:minecart")
        .with("Pos", pos(9.5, 3.5))
        .with("UUID", uuid(4))
        .with("Motion", Tag::List(vec![Tag::Double(0.0); 3]))
        .with("Rotation", Tag::List(vec![Tag::Float(0.0); 2]));
    cart.insert("Passengers", list(vec![mob("minecraft:sheep", 5, 9.5, 3.5)]));
    let boat = Compound::new()
        .with("id", "minecraft:oak_chest_boat")
        .with("Pos", pos(12.5, 3.5))
        .with("UUID", uuid(6))
        .with("Motion", Tag::List(vec![Tag::Double(0.0); 3]))
        .with("Rotation", Tag::List(vec![Tag::Float(0.0); 2]))
        .with("Items", list(vec![stack("minecraft:oak_log", 10).with("Slot", 0i8)]));
    let frame = Compound::new()
        .with("id", "minecraft:item_frame")
        .with("Pos", Tag::List(vec![Tag::Double(1.5), Tag::Double(202.5), Tag::Double(10.96875)]))
        .with("UUID", uuid(7))
        .with("block_pos", Tag::IntArray(vec![1, 202, 10]))
        .with("Facing", 3i8)
        .with("Item", stack("minecraft:diamond", 1))
        .with("ItemRotation", 3i8)
        .with("Invisible", true);
    let stand = Compound::new()
        .with("id", "minecraft:armor_stand")
        .with("Pos", pos(14.5, 10.5))
        .with("UUID", uuid(8))
        .with("ShowArms", true)
        .with("Small", true)
        .with(
            "equipment",
            Compound::new().with("head", stack("minecraft:diamond_helmet", 1)).with("mainhand", stack("minecraft:stick", 1)),
        )
        .with("Pose", Compound::new().with("Head", Tag::List(vec![Tag::Float(10.0), Tag::Float(20.0), Tag::Float(30.0)])));
    let painting = Compound::new()
        .with("id", "minecraft:painting")
        .with("Pos", Tag::List(vec![Tag::Double(5.5), Tag::Double(202.5), Tag::Double(10.96875)]))
        .with("UUID", uuid(10))
        .with("block_pos", Tag::IntArray(vec![5, 202, 10]))
        .with("Facing", 3i8)
        .with("variant", "minecraft:kebab");
    let item = Compound::new()
        .with("id", "minecraft:item")
        .with("Pos", pos(11.5, 11.5))
        .with("UUID", uuid(11))
        .with("Item", stack("minecraft:diamond_pickaxe", 1))
        .with("Age", 100i16)
        .with("PickupDelay", 20i16);
    for raw in [zombie, villager, horse, cart, boat, frame, stand, painting, item] {
        chunk.entities.push(composter_anvil::entity_from_nbt(&raw));
    }
}

#[test]
fn exports_files_for_the_vanilla_checker() {
    let Some(dir) = std::env::var_os("COMPOSTER_ANVIL_EXPORT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let world = dir.join("world");
    let _ = std::fs::remove_dir_all(&dir);

    // A chunk with varied blocks and three containers.
    let mut chunk = common::rich_chunk(common::at(0, 0));
    let mut put =
        |name: &str, x: usize, z: usize, items: Vec<(usize, ItemStack)>, label: Option<&str>| {
            let state = composter_data::blocks::default_state(name).unwrap();
            assert!(chunk.set_block(x, 200, z, state));
            let mut slots = vec![None; 27];
            for (i, s) in items {
                slots[i] = Some(s);
            }
            chunk.set_block_entity(
                BlockPos::new(x as i32, 200, z as i32),
                Some(BlockEntity::Container {
                    items: slots,
                    custom_name: label.map(str::to_string),
                    loot_table: None,
                    metadata: Default::default(),
                }),
            );
        };
    put(
        "minecraft:chest",
        1,
        1,
        vec![
            (0, fancy()),
            (13, ItemStack::new(item("minecraft:cobblestone"), 64)),
            (26, ItemStack::new(item("minecraft:apple"), 3)),
        ],
        Some("Treasure"),
    );
    put("minecraft:trapped_chest", 3, 1, vec![(5, fancy())], None);
    put(
        "minecraft:barrel",
        5,
        1,
        vec![(1, ItemStack::new(item("minecraft:stick"), 9))],
        Some("Box"),
    );
    add_block_entities(&mut chunk);
    add_structures_and_entities(&mut chunk);
    let mut storage = AnvilStorage::open(&world).unwrap();
    storage.save(&chunk).unwrap();
    storage.flush().unwrap();
    let mut chunk = storage.load(common::at(0, 0)).unwrap().unwrap();
    let at = BlockPos::new(1, 200, 1);
    let Some(BlockEntity::Container {
        mut items,
        custom_name,
        ..
    }) = chunk.block_entity(at).cloned()
    else {
        panic!("chest")
    };
    let mut moved = items[0].take().unwrap();
    moved.damage += 1;
    items[3] = Some(moved);
    chunk.set_block_entity(
        at,
        Some(BlockEntity::Container {
            items,
            custom_name,
            loot_table: None,
            metadata: Default::default(),
        }),
    );
    storage.save(&chunk).unwrap();
    storage.flush().unwrap();

    // Player, world, operators.
    let uuid = Uuid::parse_str("12345678-1234-5678-9abc-def012345678").unwrap();
    let mut state = AnvilStateStorage::open(&world, dir.join("server")).unwrap();
    state
        .save_player(
            uuid,
            &PlayerData {
                attributes: Vec::new(),
                dimension: Default::default(),
                effects: Vec::new(),
                respawn: None,
                time_since_rest: 0,
                seen_credits: false,
                warden_spawn_tracker: Default::default(),
                shoulder_entities: Default::default(),
                ender_items: Vec::new(),
                advancements: Default::default(),
                stats: Default::default(),
                experience: Default::default(),
                bedrock_fog: Vec::new(),
                recipe_book: composter_world::persist::RecipeBook {
                    furnace_tabs: [None; 3],
                    settings: Default::default(),
                    known: [
                        "minecraft:stick".to_owned(),
                        "minecraft:oak_planks".to_owned(),
                    ]
                    .into(),
                    highlighted: ["minecraft:stick".to_owned()].into(),
                },
                position: Position {
                    x: 1.5,
                    y: 80.0,
                    z: -2.5,
                },
                rotation: Rotation {
                    yaw: 90.0,
                    pitch: 10.0,
                },
                game_mode: GameMode::Adventure,
                flying: false,
                health: 17.0,
                air_supply: 300,
                ticks_frozen: 0,
                food: 12,
                saturation: 1.5,
                held_slot: 3,
                inventory: vec![
                    (0, fancy()),
                    (3, ItemStack::new(item("minecraft:bread"), 20)),
                    (35, ItemStack::new(item("minecraft:torch"), 64)),
                    (36, ItemStack::new(item("minecraft:iron_boots"), 1)),
                    (39, ItemStack::new(item("minecraft:iron_helmet"), 1)),
                    (40, ItemStack::new(item("minecraft:shield"), 1)),
                ],
            },
        )
        .unwrap();
    let mut player = state.load_player(uuid).unwrap().unwrap();
    let moved = player
        .inventory
        .iter_mut()
        .find(|(slot, _)| *slot == 0)
        .unwrap();
    moved.0 = 7;
    moved.1.damage += 1;
    state.save_player(uuid, &player).unwrap();
    state
        .save_world(&WorldData {
            seed: -8_123_456_789_012_345_678,
            spawn: Position {
                x: 16.0,
                y: 65.0,
                z: -48.0,
            },
            world_age: 123_456,
            next_tick_order: 0,
            time_of_day: 7_890_123,
            clock: Default::default(),
            spawn_dimension: "minecraft:overworld".into(),
            spawn_rotation: Default::default(),
            difficulty: Default::default(),
            difficulty_locked: false,
            hardcore: None,
            weather: Default::default(),
            end_fight: Default::default(),
            game_rules: Default::default(),
            scoreboard: Default::default(),
            bossbars: Default::default(),
            maps: Vec::new(),
            map_last_id: None,
            wandering_trader: None,
            raids: None,
            scheduled_events: None,
            datapacks: None,
        })
        .unwrap();
    state
        .save_ops(&[OpEntry {
            uuid,
            name: "Alice".into(),
        }])
        .unwrap();
}

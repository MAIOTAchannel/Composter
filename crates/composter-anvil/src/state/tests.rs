use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use composter_nbt::{Compound, Tag};
use composter_world::persist::{OpEntry, PlayerData, StateStorage, WorldData};
use composter_world::{Enchantment, GameMode, ItemMeta, ItemStack, Position, Rotation, StorageError};
use uuid::Uuid;

use super::*;
use crate::atomic_file::Step;

mod map_files;
mod preservation;

struct Dirs {
    root: PathBuf,
}

impl Dirs {
    fn new(tag: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "composter-state-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    fn storage(&self) -> AnvilStateStorage {
        AnvilStateStorage::open(self.root.join("world"), self.root.join("server")).unwrap()
    }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn item(name: &str) -> u32 {
    composter_data::items::id(name).unwrap()
}

fn uuid() -> Uuid {
    Uuid::parse_str("12345678-1234-5678-9abc-def012345678").unwrap()
}

fn sample_player() -> PlayerData {
    let sword = ItemStack {
        item: item("minecraft:diamond_sword"),
        count: 1,
        damage: 9,
        meta: Some(std::sync::Arc::new(ItemMeta {
            custom_name_component: None,
            custom_name: Some("Blade".into()),
            lore: vec!["l1".into()],
            enchantments: vec![Enchantment {
                id: composter_data::enchantments::id("minecraft:sharpness").unwrap() as u16,
                level: 4,
            }],
            stored_enchantments: Vec::new(),
            repair_cost: 0,
            unbreakable: true,
            container: None,
            disk_components: None,
        })),
    };
    PlayerData {
        attributes: vec![composter_world::persist::AttributeRecord {
            id: "minecraft:attack_damage".to_owned(),
            base: 4.0,
            modifiers: vec![
                ("test:flat".to_owned(), 2.0, 0),
                ("test:total".to_owned(), 0.5, 2),
            ],
        }],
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
        experience: composter_world::persist::Experience {
            level: 12,
            progress: 0.25,
            total: 160,
            seed: -77,
            score: 160,
        },
        bedrock_fog: vec![("minecraft:fog_bamboo_jungle".into(), "forest".into()),
                          ("custom:night".into(), "forest".into())],
        recipe_book: composter_world::persist::RecipeBook {
            furnace_tabs: [Some((3, 1)), None, Some((5, 2))],
            settings: [(true, false), (false, true), (false, false), (true, true)],
            known: [
                "minecraft:stick".to_owned(),
                "minecraft:oak_planks".to_owned(),
            ]
            .into(),
            highlighted: ["minecraft:stick".to_owned()].into(),
        },
        position: Position {
            x: 12.5,
            y: 70.0,
            z: -300.25,
        },
        rotation: Rotation {
            yaw: -135.5,
            pitch: 33.0,
        },
        game_mode: GameMode::Creative,
        flying: true,
        health: 14.5,
        air_supply: -3,
        ticks_frozen: 0,
        food: 17,
        saturation: 2.5,
        held_slot: 4,
        inventory: vec![
            (0, sword),
            (8, ItemStack::new(item("minecraft:apple"), 12)),
            (20, ItemStack::new(item("minecraft:cobblestone"), 64)),
            (36, ItemStack::new(item("minecraft:iron_boots"), 1)),
            (37, ItemStack::new(item("minecraft:iron_leggings"), 1)),
            (38, ItemStack::new(item("minecraft:iron_chestplate"), 1)),
            (39, ItemStack::new(item("minecraft:iron_helmet"), 1)),
            (40, ItemStack::new(item("minecraft:shield"), 1)),
        ],
    }
}

fn read_root(path: &Path) -> Compound {
    read_nbt_file(path).unwrap().unwrap()
}

#[test]
fn player_round_trips_every_field() {
    let d = Dirs::new("player");
    let mut s = d.storage();
    assert_eq!(s.load_player(uuid()).unwrap(), None);
    let data = sample_player();
    s.save_player(uuid(), &data).unwrap();
    assert_eq!(s.load_player(uuid()).unwrap(), Some(data));
    let file = d
        .root
        .join("world/players/data/12345678-1234-5678-9abc-def012345678.dat");
    assert!(file.is_file());
}

#[test]
fn player_file_has_the_26_3_layout() {
    let d = Dirs::new("layout");
    let mut s = d.storage();
    s.save_player(uuid(), &sample_player()).unwrap();
    let root = read_root(&s.player_file(uuid()));
    assert_eq!(root.get_i32("DataVersion"), Some(DATA_VERSION));
    assert_eq!(root.get("playerGameType"), Some(&Tag::Int(1)));
    assert_eq!(root.get("foodLevel"), Some(&Tag::Int(17)));
    assert_eq!(root.get("foodSaturationLevel"), Some(&Tag::Float(2.5)));
    assert_eq!(root.get("Health"), Some(&Tag::Float(14.5)));
    assert_eq!(root.get("Air"), Some(&Tag::Short(-3)));
    assert_eq!(root.get("SelectedItemSlot"), Some(&Tag::Int(4)));
    assert_eq!(
        root.get("Pos"),
        Some(&Tag::List(vec![
            Tag::Double(12.5),
            Tag::Double(70.0),
            Tag::Double(-300.25)
        ]))
    );
    assert_eq!(
        root.get("Rotation"),
        Some(&Tag::List(vec![Tag::Float(-135.5), Tag::Float(33.0)]))
    );
    // Main slots in `Inventory`, armor and off hand in `equipment`.
    let Some(Tag::List(inv)) = root.get("Inventory") else {
        panic!()
    };
    assert_eq!(inv.len(), 3);
    let Some(Tag::Compound(eq)) = root.get("equipment") else {
        panic!()
    };
    for key in ["feet", "legs", "chest", "head", "offhand"] {
        assert!(eq.get(key).is_some(), "{key}");
    }
    assert_eq!(
        eq.get("feet")
            .and_then(Tag::as_compound)
            .unwrap()
            .get_str("id"),
        Some("minecraft:iron_boots")
    );
    assert_eq!(
        root.get("UUID"),
        Some(&Tag::IntArray(vec![
            0x12345678,
            0x12345678,
            0x9abcdef0u32 as i32,
            0x12345678
        ]))
    );
    assert_eq!(root.get_str("Dimension"), Some("minecraft:overworld"));
}

#[test]
fn saving_a_player_keeps_unmodelled_keys() {
    let d = Dirs::new("merge");
    let mut s = d.storage();
    s.save_player(uuid(), &sample_player()).unwrap();
    let path = s.player_file(uuid());
    let mut root = read_root(&path);
    root.insert("XpLevel", 30i32);
    root.insert("Dimension", "minecraft:the_nether");
    root.insert(
        "abilities",
        Compound::new()
            .with("flying", true)
            .with("flySpeed", 0.07f32),
    );
    root.insert("equipment", {
        let Some(Tag::Compound(eq)) = root.get("equipment") else {
            panic!()
        };
        let mut eq = eq.clone();
        eq.insert(
            "saddle",
            Compound::new()
                .with("id", "minecraft:saddle")
                .with("count", 1i32),
        );
        eq
    });
    // A stack with a component this crate does not model.
    {
        let Some(Tag::List(inv)) = root.get("Inventory") else {
            panic!()
        };
        let mut inv = inv.clone();
        if let Some(Tag::Compound(c)) = inv.iter_mut().find(|t| {
            t.as_compound()
                .is_some_and(|c| c.get_str("id") == Some("minecraft:apple"))
        }) {
            c.insert(
                "components",
                Compound::new().with("minecraft:custom_data", Compound::new().with("k", 7i32)),
            );
        }
        root.insert("Inventory", Tag::List(inv));
    }
    fs::write(&path, encode_gz(&root).unwrap()).unwrap();

    let mut data = s.load_player(uuid()).unwrap().unwrap();
    assert!(data.flying);
    data.flying = false;
    data.health = 3.0;
    data.inventory.retain(|(slot, _)| *slot != 20);
    s.save_player(uuid(), &data).unwrap();
    let after = read_root(&path);
    assert_eq!(after.get("XpLevel"), Some(&Tag::Int(30)));
    assert_eq!(after.get_str("Dimension"), Some("minecraft:the_nether"));
    let abilities = after.get("abilities").and_then(Tag::as_compound).unwrap();
    assert_eq!(abilities.get("flying"), Some(&Tag::Byte(0)));
    assert_eq!(abilities.get("flySpeed"), Some(&Tag::Float(0.07)));
    assert_eq!(after.get("Health"), Some(&Tag::Float(3.0)));
    let Some(Tag::Compound(eq)) = after.get("equipment") else {
        panic!()
    };
    assert!(
        eq.get("saddle").is_some(),
        "unmodelled equipment slot survives"
    );
    // The unchanged apple keeps its custom_data component, the removed stack is gone.
    let Some(Tag::List(inv)) = after.get("Inventory") else {
        panic!()
    };
    assert_eq!(inv.len(), 2);
    let apple = inv
        .iter()
        .filter_map(Tag::as_compound)
        .find(|c| c.get_str("id") == Some("minecraft:apple"))
        .unwrap();
    assert!(apple.get("components").is_some());
    // The previous file is kept as .dat_old.
    assert!(path.with_extension("dat_old").is_file());
}

#[test]
fn a_corrupt_player_file_is_an_error_and_stays_untouched() {
    let d = Dirs::new("corrupt");
    let mut s = d.storage();
    let path = s.player_file(uuid());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    for bytes in [
        b"not gzip at all".to_vec(),
        vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3],
        encode_gz(&Compound::new().with("Pos", "bad")).unwrap(),
        {
            let mut good = encode_gz(&Compound::new().with("DataVersion", DATA_VERSION)).unwrap();
            good.truncate(good.len() - 4);
            good
        },
    ] {
        fs::write(&path, &bytes).unwrap();
        assert!(s.load_player(uuid()).is_err());
        assert!(s.save_player(uuid(), &sample_player()).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes, "file must stay untouched");
        assert!(!path.with_extension("dat_old").exists());
    }
}

#[test]
fn other_data_versions_are_refused_and_untouched() {
    let d = Dirs::new("version");
    let mut s = d.storage();
    s.save_player(uuid(), &sample_player()).unwrap();
    let path = s.player_file(uuid());
    for version in [DATA_VERSION + 1, DATA_VERSION - 1, 5016] {
        let mut root = read_root(&path);
        root.insert("DataVersion", version);
        let bytes = encode_gz(&root).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert!(matches!(
            s.load_player(uuid()),
            Err(StorageError::Unsupported { .. })
        ));
        assert!(s.save_player(uuid(), &sample_player()).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn bad_items_in_a_player_file_are_skipped_not_fatal() {
    let d = Dirs::new("baditems");
    let mut s = d.storage();
    s.save_player(uuid(), &sample_player()).unwrap();
    let path = s.player_file(uuid());
    let mut root = read_root(&path);
    let bad = |slot: i8, id: &str, count: i32| {
        Tag::Compound(
            Compound::new()
                .with("Slot", slot)
                .with("id", id)
                .with("count", count),
        )
    };
    root.insert(
        "Inventory",
        Tag::List(vec![
            bad(1, "minecraft:stick", 5),
            bad(-3, "minecraft:stick", 5),
            bad(40, "minecraft:stick", 5),
            bad(2, "minecraft:ghost", 5),
            bad(3, "minecraft:stick", 100_000),
            Tag::Compound(Compound::new().with("Slot", 9i8).with("count", 3i32)),
        ]),
    );
    root.insert(
        "equipment",
        Compound::new()
            .with(
                "head",
                Compound::new()
                    .with("id", "minecraft:nope")
                    .with("count", 1i32),
            )
            .with(
                "feet",
                Compound::new()
                    .with("id", "minecraft:iron_boots")
                    .with("count", 1i32),
            ),
    );
    fs::write(&path, encode_gz(&root).unwrap()).unwrap();
    let data = s.load_player(uuid()).unwrap().unwrap();
    let slots: Vec<u8> = data.inventory.iter().map(|(s, _)| *s).collect();
    assert_eq!(slots, vec![1, 36]);
}

#[test]
fn hostile_player_values_do_not_panic() {
    let d = Dirs::new("hostile");
    let mut s = d.storage();
    let path = s.player_file(uuid());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let root = Compound::new()
        .with("DataVersion", DATA_VERSION)
        .with(
            "Pos",
            Tag::List(vec![
                Tag::Double(1e300),
                Tag::Double(f64::NAN),
                Tag::Double(0.0),
            ]),
        )
        .with("Health", f32::NAN)
        .with("foodLevel", i32::MIN)
        .with("SelectedItemSlot", i32::MAX)
        .with("playerGameType", 99i32);
    fs::write(&path, encode_gz(&root).unwrap()).unwrap();
    assert!(s.load_player(uuid()).is_err(), "NaN position is rejected");
    let root = root.with(
        "Pos",
        Tag::List(vec![
            Tag::Double(1e300),
            Tag::Double(-1e300),
            Tag::Double(0.0),
        ]),
    );
    fs::write(&path, encode_gz(&root).unwrap()).unwrap();
    let data = s.load_player(uuid()).unwrap().unwrap();
    assert!(data.position.x <= MAX_COORD_XZ && data.position.y >= -MAX_COORD_Y);
    assert_eq!(data.health, 20.0);
    assert_eq!(data.air_supply, MAX_AIR_SUPPLY, "old saves have full air");
    assert_eq!(data.food, 0);
    assert_eq!(data.held_slot, 0);
    assert_eq!(data.game_mode, GameMode::Survival);
}

#[test]
fn stored_air_accepts_integer_nbt_and_stays_in_the_gameplay_range() {
    let mut player = Compound::new();
    encode_player(&mut player, uuid(), &sample_player());
    for (value, expected) in [
        (Tag::Int(-8), -8),
        (Tag::Long(i64::MIN), MIN_AIR_SUPPLY),
        (Tag::Long(i64::MAX), MAX_AIR_SUPPLY),
        (Tag::Float(f32::NAN), MAX_AIR_SUPPLY),
    ] {
        player.insert("Air", value);
        assert_eq!(decode_player(&player).unwrap().air_supply, expected);
    }
}

#[test]
fn deeply_nested_player_nbt_is_an_error_not_a_crash() {
    let d = Dirs::new("deep");
    let mut s = d.storage();
    let path = s.player_file(uuid());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    // 10_000 nested compounds, written by hand (the writer would recurse too).
    let mut raw = vec![10u8, 0, 0];
    for _ in 0..10_000 {
        raw.extend_from_slice(&[10, 0, 1, b'a']);
    }
    raw.extend(std::iter::repeat_n(0u8, 10_001));
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    io::Write::write_all(&mut gz, &raw).unwrap();
    fs::write(&path, gz.finish().unwrap()).unwrap();
    assert!(s.load_player(uuid()).is_err());
}

#[test]
fn a_failed_player_write_leaves_the_old_file() {
    let d = Dirs::new("atomic");
    let mut s = d.storage();
    s.save_player(uuid(), &sample_player()).unwrap();
    let path = s.player_file(uuid());
    let before = fs::read(&path).unwrap();
    let mut changed = sample_player();
    changed.health = 1.0;
    for step in [
        Step::CreateTemp,
        Step::WriteTemp,
        Step::SyncTemp,
        Step::Backup,
        Step::Rename,
    ] {
        s.set_failure_hook(Box::new(move |at| {
            if at == step {
                Err(io::Error::other("injected"))
            } else {
                Ok(())
            }
        }));
        assert!(s.save_player(uuid(), &changed).is_err(), "{step:?}");
        assert_eq!(fs::read(&path).unwrap(), before, "{step:?}");
        let strays: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(strays.is_empty(), "{step:?}: temp file left behind");
    }
    s.set_failure_hook(Box::new(|_| Ok(())));
    s.save_player(uuid(), &changed).unwrap();
    assert_eq!(s.load_player(uuid()).unwrap().unwrap().health, 1.0);
}

// ---- world -----------------------------------------------------------------------------

fn sample_world() -> WorldData {
    WorldData {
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
        hardcore: Some(false),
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
        datapacks: Some(composter_world::persist::DataPackSelection {
            enabled: vec!["vanilla".to_owned()],
            disabled: Vec::new(),
        }),
    }
}

#[test]
fn world_clock_difficulty_and_spawn_angles_survive_a_reopen() {
    let d = Dirs::new("command-world");
    let mut data = sample_world();
    data.spawn_rotation = composter_world::Rotation {
        yaw: 175.,
        pitch: -28.,
    };
    data.difficulty = composter_world::Difficulty::Hard;
    data.clock = composter_world::persist::ClockSettings {
        paused: true,
        rate: 0.5,
        partial_tick: 0.25,
    };
    d.storage().save_world(&data).unwrap();
    assert_eq!(d.storage().load_world().unwrap().unwrap(), data);
}

#[test]
fn dragon_fight_state_round_trips_in_its_saved_data_file() {
    let d = Dirs::new("end-fight");
    let mut data = sample_world();
    assert_eq!(data.end_fight, None);
    d.storage().save_world(&data).unwrap();
    assert!(
        !d.root
            .join("world/data/minecraft/ender_dragon_fight.dat")
            .exists()
    );
    assert_eq!(d.storage().load_world().unwrap().unwrap().end_fight, None);
    let fight = composter_world::persist::EndFightData {
        needs_state_scanning: false,
        dragon_killed: true,
        previously_killed: true,
        respawn_stage: Some("summoning_pillars".to_string()),
        respawn_time: 77,
        dragon_uuid: Some(uuid::Uuid::from_u128(
            0x1234_5678_9abc_def0_1122_3344_5566_7788,
        )),
        exit_portal_location: Some([0, 63, 0]),
        gateways: vec![3, 9, 1],
        respawn_crystals: vec![uuid::Uuid::from_u128(5), uuid::Uuid::from_u128(6)],
    };
    data.end_fight = Some(fight.clone());
    d.storage().save_world(&data).unwrap();
    assert_eq!(
        d.storage().load_world().unwrap().unwrap().end_fight,
        Some(fight)
    );
    let file = read_root(&d.root.join("world/data/minecraft/ender_dragon_fight.dat"));
    let saved = file.get("data").and_then(Tag::as_compound).unwrap();
    assert_eq!(saved.get_str("respawn_stage"), Some("summoning_pillars"));
    assert_eq!(
        saved.get("exit_portal_location"),
        Some(&Tag::IntArray(vec![0, 63, 0]))
    );
    assert!(matches!(saved.get("gateways"), Some(Tag::List(g)) if g.len() == 3));
}

#[test]
fn game_rules_round_trip_in_the_saved_data_file() {
    use composter_world::gamerules::{GameRules, Rule};
    let d = Dirs::new("game-rules");
    let mut data = sample_world();
    d.storage().save_world(&data).unwrap();
    assert!(!d.root.join("world/data/minecraft/game_rules.dat").exists());
    assert_eq!(d.storage().load_world().unwrap().unwrap().game_rules, None);
    let mut rules = GameRules::default();
    rules.set_flag(Rule::KeepInventory, true);
    rules.set_flag(Rule::AdvanceTime, false);
    rules.set_int(Rule::RandomTickSpeed, 12);
    rules.set_int(Rule::FireSpreadRadiusAroundPlayer, -1);
    data.game_rules = Some(rules.clone());
    d.storage().save_world(&data).unwrap();
    assert_eq!(
        d.storage().load_world().unwrap().unwrap().game_rules,
        Some(rules)
    );
    let file = read_root(&d.root.join("world/data/minecraft/game_rules.dat"));
    let saved = file.get("data").and_then(Tag::as_compound).unwrap();
    assert_eq!(saved.get("minecraft:keep_inventory"), Some(&Tag::Byte(1)));
    assert_eq!(saved.get("minecraft:advance_time"), Some(&Tag::Byte(0)));
    assert_eq!(
        saved.get("minecraft:random_tick_speed"),
        Some(&Tag::Int(12))
    );
    assert_eq!(
        saved.get_i32("minecraft:fire_spread_radius_around_player"),
        Some(-1)
    );
}

#[test]
fn scoreboard_and_boss_bars_round_trip_in_their_saved_data_files() {
    use composter_world::scoreboard::{
        Collision, CustomBar, Objective, RenderType, Scoreboard, Team, Visibility,
    };
    let d = Dirs::new("scoreboard");
    let mut data = sample_world();
    d.storage().save_world(&data).unwrap();
    // An empty scoreboard writes nothing.
    data.scoreboard = Some(Scoreboard::default());
    data.bossbars = Some(Vec::new());
    d.storage().save_world(&data).unwrap();
    assert!(!d.root.join("world/data/minecraft/scoreboard.dat").exists());

    let mut board = Scoreboard::default();
    board.objectives.push(Objective {
        name: "kills".into(),
        display_name: "§aKills".into(),
        criteria: "playerKillCount".into(),
        render: RenderType::Hearts,
        auto_update: true,
    });
    board.set_score("Steve", "kills", -3);
    board.display.insert("sidebar".into(), "kills".into());
    let mut team = Team::new("red");
    team.color = Some("red");
    team.prefix = "[R] ".into();
    team.friendly_fire = false;
    team.name_tag_visibility = Visibility::HideForOtherTeams;
    team.collision = Collision::PushOwnTeam;
    team.members.insert("Steve".into());
    board.teams.push(team);
    data.scoreboard = Some(board.clone());
    let mut bar = CustomBar::new("minecraft:boss", "Boss");
    bar.value = 40;
    bar.color = "purple".into();
    bar.players.push(uuid::Uuid::from_u128(9));
    data.bossbars = Some(vec![bar.clone()]);
    d.storage().save_world(&data).unwrap();
    let loaded = d.storage().load_world().unwrap().unwrap();
    assert_eq!(loaded.scoreboard, Some(board));
    assert_eq!(loaded.bossbars, Some(vec![bar]));
    let file = read_root(&d.root.join("world/data/minecraft/scoreboard.dat"));
    let saved = file.get("data").and_then(Tag::as_compound).unwrap();
    assert!(matches!(saved.get("Objectives"), Some(Tag::List(l)) if l.len() == 1));
    assert!(matches!(saved.get("PlayerScores"), Some(Tag::List(l)) if l.len() == 1));
}

#[test]
fn ban_and_whitelist_files_round_trip() {
    use composter_world::persist::{AccessEntry, AccessList, StateStorage};
    let d = Dirs::new("access");
    let mut s = d.storage();
    assert!(s.load_access(AccessList::Banned).unwrap().is_empty());
    let entry = AccessEntry {
        uuid: Some(uuid::Uuid::from_u128(1)),
        name: Some("troll".into()),
        created: "2026-01-01 00:00:00 +0000".into(),
        source: "Server".into(),
        expires: "forever".into(),
        reason: "rude".into(),
        ..AccessEntry::default()
    };
    s.save_access(AccessList::Banned, std::slice::from_ref(&entry))
        .unwrap();
    assert_eq!(s.load_access(AccessList::Banned).unwrap(), [entry]);
    let ip = AccessEntry {
        ip: Some("10.0.0.1".into()),
        expires: "forever".into(),
        ..AccessEntry::default()
    };
    s.save_access(AccessList::BannedIps, std::slice::from_ref(&ip))
        .unwrap();
    assert_eq!(s.load_access(AccessList::BannedIps).unwrap(), [ip]);
}

#[test]
fn weather_upgrades_only_on_explicit_save_preserving_unknown_tags() {
    let d = Dirs::new("weather-upgrade");
    let mut db = d.storage();
    let mut world = sample_world();
    db.save_world(&world).unwrap();
    let path = db.weather_file();
    let mut old = saved_data(None, |data| {
        encode_weather(
            data,
            &WeatherState {
                clear_weather_time: 0,
                rain_time: 14_000,
                thunder_time: 9_000,
                raining: true,
                thundering: false,
            },
        );
        data.insert("example:inside", 22);
    });
    old.insert("example:outside", 55);
    for version in 5016..=5022 {
        old.insert("DataVersion", version);
        db.write(&path, None, &old).unwrap();
        let original = fs::read(&path).unwrap();
        world = db.load_world().unwrap().unwrap();
        assert_eq!(world.weather.rain_time, 14_000);
        assert!(world.weather.raining && !world.weather.thundering);
        assert_eq!(fs::read(&path).unwrap(), original);
        world.weather.thundering = true;
        db.save_world(&world).unwrap();
        let updated = read_root(&path);
        assert_eq!(updated.get_i32("DataVersion"), Some(DATA_VERSION));
        assert_eq!(updated.get_i32("example:outside"), Some(55));
        let data = updated.get("data").and_then(Tag::as_compound).unwrap();
        assert_eq!(data.get_i32("example:inside"), Some(22));
        assert!(d.storage().load_world().unwrap().unwrap().weather.thundering);
    }
}

#[test]
fn bad_weather_file_does_not_become_default_weather_on_save() {
    let d = Dirs::new("bad-weather");
    let mut db = d.storage();
    let world = sample_world();
    db.save_world(&world).unwrap();
    let file = db.weather_file();
    let mut fields = Compound::new();
    encode_weather(&mut fields, &world.weather);
    let level = fs::read(db.level_file()).unwrap();
    let mut reject = |version: i32, data: Tag| {
        let root = Compound::new().with("DataVersion", version).with("data", data);
        db.write(&file, None, &root).unwrap();
        let original = fs::read(&file).unwrap();
        assert!(db.save_world(&world).is_err());
        assert_eq!(fs::read(&file).unwrap(), original);
        assert_eq!(fs::read(db.level_file()).unwrap(), level);
        assert!(db.load_world().is_err());
    };
    for version in [DATA_VERSION, 5016] {
        reject(version, Tag::Int(0));
        for key in fields.0.keys() {
            let mut data = fields.clone();
            data.0.remove(key);
            reject(version, Tag::Compound(data.clone()));
            data.insert(key.clone(), "wrong type");
            reject(version, Tag::Compound(data));
        }
    }
    reject(5015, Tag::Compound(fields.clone()));
    reject(5024, Tag::Compound(fields.clone()));
    reject(5022, Tag::Compound(fields.with("raining", 3i8)));
}

#[test]
fn weather_round_trips_in_the_saved_data_file_and_falls_back_to_level_dat() {
    let d = Dirs::new("weather");
    let mut data = sample_world();
    data.weather = composter_world::persist::WeatherState {
        clear_weather_time: 0,
        rain_time: 15_000,
        thunder_time: 4_321,
        raining: true,
        thundering: true,
    };
    d.storage().save_world(&data).unwrap();
    assert_eq!(d.storage().load_world().unwrap().unwrap(), data);
    let file = read_root(&d.root.join("world/data/minecraft/weather.dat"));
    let saved = file.get("data").and_then(Tag::as_compound).unwrap();
    assert_eq!(saved.get_i32("rain_time"), Some(15_000));
    assert_eq!(saved.get_i32("thunder_time"), Some(4_321));
    assert_eq!(saved.get_i32("clear_weather_time"), Some(0));

    // A world from before the saved-data move keeps the counters in level.dat.
    std::fs::remove_file(d.root.join("world/data/minecraft/weather.dat")).unwrap();
    let mut level = read_root(&d.root.join("world/level.dat"));
    let Some(Tag::Compound(inner)) = level.0.get_mut("Data") else {
        panic!()
    };
    inner.insert("rainTime", 77);
    inner.insert("clearWeatherTime", 5);
    inner.insert("raining", true);
    std::fs::write(d.root.join("world/level.dat"), encode_gz(&level).unwrap()).unwrap();
    let legacy = d.storage().load_world().unwrap().unwrap().weather;
    assert_eq!((legacy.rain_time, legacy.clear_weather_time), (77, 5));
    assert!(legacy.raining && !legacy.thundering);
}

#[test]
fn flat_structure_sets_keep_omitted_empty_single_and_ordered_names_distinct() {
    for (ids, expected) in [
        (None, None),
        (Some(vec![]), Some(Tag::List(vec![]))),
        (
            Some(vec!["minecraft:villages".into()]),
            Some(Tag::String("minecraft:villages".into())),
        ),
        (
            Some(vec!["minecraft:strongholds".into(), "minecraft:villages".into()]),
            Some(Tag::List(vec![
                Tag::String("minecraft:strongholds".into()),
                Tag::String("minecraft:villages".into()),
            ])),
        ),
    ] {
        let d = Dirs::new("flat-structures");
        let mut storage = d.storage();
        storage.set_creation_options(
            GameMode::Survival,
            WorldGeneration {
                generate_structures: true,
                flat: Some(FlatPreset {
                    biome: "minecraft:plains".into(),
                    layers: vec![("minecraft:stone".into(), 1)],
                }),
            },
        );
        storage.set_flat_structure_overrides(ids);
        storage.save_world(&sample_world()).unwrap();
        let file = storage.seed_file();
        let before = fs::read(&file).unwrap();
        let root = read_nbt_file(&file).unwrap().unwrap();
        let mut settings = &root;
        for key in ["data", "dimensions", "minecraft:overworld", "generator", "settings"] {
            settings = settings.get(key).and_then(Tag::as_compound).unwrap();
        }
        assert_eq!(settings.get("structure_overrides"), expected.as_ref());
        let mut reopened = d.storage();
        reopened.set_flat_structure_overrides(Some(vec!["minecraft:mineshafts".into()]));
        reopened.save_world(&sample_world()).unwrap();
        assert_eq!(fs::read(file).unwrap(), before);
    }
}

#[test]
fn invalid_saved_flat_heights_do_not_fall_back_to_new_terrain() {
    let d = Dirs::new("bad-generation");
    let storage = d.storage();
    for height in [-1, 384, i32::MAX] {
        let invalid = WorldGeneration {
            generate_structures: true,
            flat: Some(FlatPreset {
                biome: "minecraft:plains".into(),
                layers: vec![("minecraft:bedrock".into(), 1), ("minecraft:dirt".into(), height)],
            }),
        };
        let root = Compound::new()
            .with("DataVersion", DATA_VERSION)
            .with("data", Compound::new().with("dimensions", invalid.dimensions(None)));
        let file = storage.seed_file();
        storage.write(&file, None, &root).unwrap();
        let before = fs::read(&file).unwrap();
        assert!(storage.read_generation().is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
    }
}

#[test]
fn active_default_mode_only_updates_level_not_saved_players() {
    let d = Dirs::new("world-mode");
    let mut storage = d.storage();
    let player = sample_player();
    storage.save_player(uuid(), &player).unwrap();
    let path = storage.player_file(uuid());
    let before = fs::read(&path).unwrap();
    assert_eq!(storage.read_level_game_mode().unwrap(), None);
    for mode in [
        GameMode::Creative,
        GameMode::Adventure,
        GameMode::Spectator,
        GameMode::Survival,
    ] {
        storage
            .save_world_with_mode(&sample_world(), Some(mode))
            .unwrap();
        assert_eq!(d.storage().read_level_game_mode().unwrap(), Some(mode));
        storage.save_world(&sample_world()).unwrap();
        assert_eq!(d.storage().read_level_game_mode().unwrap(), Some(mode));
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    assert_eq!(storage.load_player(uuid()).unwrap(), Some(player));
}

#[test]
fn creation_settings_only_apply_to_new_worlds() {
    let d = Dirs::new("world-creation");
    let mut storage = d.storage();
    let generation = WorldGeneration {
        generate_structures: false,
        flat: Some(FlatPreset {
            biome: "minecraft:desert".into(),
            layers: vec![("minecraft:bedrock".into(), 1), ("minecraft:sandstone".into(), 4)],
        }),
    };
    assert!(storage.read_generation().unwrap().is_none());
    storage.set_creation_options(GameMode::Creative, generation.clone());
    storage.save_world(&sample_world()).unwrap();
    let seed = d.root.join("world/data/minecraft/world_gen_settings.dat");
    let before = fs::read(&seed).unwrap();
    let mut reopened = d.storage();
    assert_eq!(reopened.read_generation().unwrap(), Some(generation));
    reopened.set_creation_options(GameMode::Adventure, WorldGeneration::default());
    reopened.save_world(&sample_world()).unwrap();
    assert_eq!(before, fs::read(&seed).unwrap());
    let level = read_root(&d.root.join("world/level.dat"));
    let data = level.get("Data").and_then(Tag::as_compound).unwrap();
    assert_eq!(data.get_i32("GameType"), Some(1));
}

#[test]
fn world_data_round_trips_and_creates_a_valid_layout() {
    let d = Dirs::new("world");
    let mut s = d.storage();
    assert_eq!(s.load_world().unwrap(), None);
    s.save_world(&sample_world()).unwrap();
    assert_eq!(s.load_world().unwrap(), Some(sample_world()));
    assert_eq!(s.read_world_data().unwrap(), Some(sample_world()));

    let level = read_root(&d.root.join("world/level.dat"));
    let Some(Tag::Compound(data)) = level.get("Data") else {
        panic!()
    };
    assert_eq!(data.get_i32("DataVersion"), Some(DATA_VERSION));
    assert_eq!(data.get("version"), Some(&Tag::Int(19133)));
    assert_eq!(data.get("Time"), Some(&Tag::Long(123_456)));
    let spawn = data.get("spawn").and_then(Tag::as_compound).unwrap();
    assert_eq!(spawn.get("pos"), Some(&Tag::IntArray(vec![16, 65, -48])));
    assert_eq!(spawn.get_str("dimension"), Some("minecraft:overworld"));
    assert!(
        data.get("DayTime").is_none(),
        "DayTime moved to world_clocks.dat"
    );
    assert!(
        data.get("WorldGenSettings").is_none(),
        "seed moved to world_gen_settings.dat"
    );
    let seed = read_root(&d.root.join("world/data/minecraft/world_gen_settings.dat"));
    assert_eq!(
        seed.get("data")
            .and_then(Tag::as_compound)
            .unwrap()
            .get("seed"),
        Some(&Tag::Long(sample_world().seed))
    );
    let clocks = read_root(&d.root.join("world/data/minecraft/world_clocks.dat"));
    let clock = clocks
        .get("data")
        .and_then(Tag::as_compound)
        .and_then(|c| c.get("minecraft:overworld"))
        .and_then(Tag::as_compound)
        .unwrap();
    assert_eq!(clock.get("total_ticks"), Some(&Tag::Long(7_890_123)));
}

#[test]
fn saving_the_world_keeps_unmodelled_keys_and_makes_a_backup() {
    let d = Dirs::new("worldmerge");
    let mut s = d.storage();
    s.save_world(&sample_world()).unwrap();
    // A vanilla-ish file with extra content in all three files.
    let level_path = d.root.join("world/level.dat");
    let mut level = read_root(&level_path);
    let Some(Tag::Compound(data)) = level.get("Data") else {
        panic!()
    };
    let mut data = data.clone();
    data.insert("LevelName", "My World");
    data.insert("GameType", 1i32);
    data.insert("WasModded", true);
    data.insert("version_history", Tag::List(vec![Tag::Int(4000)]));
    let mut spawn = data
        .get("spawn")
        .and_then(Tag::as_compound)
        .unwrap()
        .clone();
    spawn.insert("yaw", 90.0f32);
    data.insert("spawn", spawn);
    level.insert("Data", data);
    level.insert("OtherRoot", 1i32);
    fs::write(&level_path, encode_gz(&level).unwrap()).unwrap();
    let seed_path = d.root.join("world/data/minecraft/world_gen_settings.dat");
    let mut seed = read_root(&seed_path);
    let mut inner = seed.get("data").and_then(Tag::as_compound).unwrap().clone();
    inner.insert("generate_structures", false);
    inner.insert(
        "dimensions",
        Compound::new().with("minecraft:the_end", Compound::new()),
    );
    seed.insert("data", inner);
    fs::write(&seed_path, encode_gz(&seed).unwrap()).unwrap();
    let clock_path = d.root.join("world/data/minecraft/world_clocks.dat");
    let mut clocks = read_root(&clock_path);
    let mut inner = clocks
        .get("data")
        .and_then(Tag::as_compound)
        .unwrap()
        .clone();
    let mut overworld = inner
        .get("minecraft:overworld")
        .and_then(Tag::as_compound)
        .unwrap()
        .clone();
    overworld.insert("rate", 2.0f32);
    inner.insert("minecraft:overworld", overworld);
    inner.insert("minecraft:other", Compound::new().with("total_ticks", 5i64));
    clocks.insert("data", inner);
    fs::write(&clock_path, encode_gz(&clocks).unwrap()).unwrap();

    let mut world = s.load_world().unwrap().unwrap();
    assert_eq!(world.clock.rate, 2.0);
    world.world_age += 100;
    world.time_of_day += 100;
    world.seed = 42;
    s.save_world(&world).unwrap();

    let level = read_root(&level_path);
    assert_eq!(level.get("OtherRoot"), Some(&Tag::Int(1)));
    let data = level.get("Data").and_then(Tag::as_compound).unwrap();
    assert_eq!(data.get_str("LevelName"), Some("My World"));
    assert_eq!(data.get("GameType"), Some(&Tag::Int(1)));
    assert_eq!(data.get("WasModded"), Some(&Tag::Byte(1)));
    assert_eq!(
        data.get("version_history"),
        Some(&Tag::List(vec![Tag::Int(4000), Tag::Int(DATA_VERSION)]))
    );
    assert_eq!(
        data.get("spawn")
            .and_then(Tag::as_compound)
            .unwrap()
            .get("yaw"),
        Some(&Tag::Float(90.0))
    );
    assert_eq!(data.get("Time"), Some(&Tag::Long(123_556)));
    let seed = read_root(&seed_path);
    let inner = seed.get("data").and_then(Tag::as_compound).unwrap();
    assert_eq!(inner.get("seed"), Some(&Tag::Long(42)));
    assert_eq!(inner.get("generate_structures"), Some(&Tag::Byte(0)));
    assert!(
        inner
            .get("dimensions")
            .and_then(Tag::as_compound)
            .unwrap()
            .get("minecraft:the_end")
            .is_some()
    );
    let clocks = read_root(&clock_path);
    let inner = clocks.get("data").and_then(Tag::as_compound).unwrap();
    assert!(inner.get("minecraft:other").is_some());
    let overworld = inner
        .get("minecraft:overworld")
        .and_then(Tag::as_compound)
        .unwrap();
    assert_eq!(overworld.get("rate"), Some(&Tag::Float(2.0)));
    assert_eq!(overworld.get("total_ticks"), Some(&Tag::Long(7_890_223)));
    assert!(d.root.join("world/level.dat_old").is_file());
}

#[test]
fn world_loading_edge_cases() {
    let d = Dirs::new("worldedge");
    let mut s = d.storage();
    // Seed file without level.dat: the seed must not be lost.
    let seed_path = d.root.join("world/data/minecraft/world_gen_settings.dat");
    fs::create_dir_all(seed_path.parent().unwrap()).unwrap();
    let seed = saved_data(None, |d| {
        d.insert("seed", 77i64);
    });
    fs::write(&seed_path, encode_gz(&seed).unwrap()).unwrap();
    let w = s.load_world().unwrap().unwrap();
    assert_eq!(w.seed, 77);
    assert_eq!(w.world_age, 0);
    // level.dat without a seed file is an error (never a silent new seed).
    fs::remove_file(&seed_path).unwrap();
    let level = {
        let mut root = Compound::new();
        encode_level(&mut root, &sample_world(), "w", GameMode::Survival, None);
        root
    };
    fs::write(d.root.join("world/level.dat"), encode_gz(&level).unwrap()).unwrap();
    assert!(s.load_world().is_err());
    // A corrupt level.dat is an error and is not overwritten.
    fs::write(d.root.join("world/level.dat"), b"garbage").unwrap();
    assert!(s.save_world(&sample_world()).is_err());
    assert_eq!(
        fs::read(d.root.join("world/level.dat")).unwrap(),
        b"garbage"
    );
}

#[test]
fn failed_world_write_keeps_the_old_level_dat() {
    let d = Dirs::new("worldatomic");
    let mut s = d.storage();
    s.save_world(&sample_world()).unwrap();
    let level_path = d.root.join("world/level.dat");
    let before = fs::read(&level_path).unwrap();
    let mut w = sample_world();
    w.world_age += 1;
    s.set_failure_hook(Box::new(|at| {
        if at == Step::Rename {
            Err(io::Error::other("injected"))
        } else {
            Ok(())
        }
    }));
    assert!(s.save_world(&w).is_err());
    assert_eq!(fs::read(&level_path).unwrap(), before);
}

// ---- ops -------------------------------------------------------------------------------

#[test]
fn ops_round_trip_with_vanilla_format_and_default_level() {
    let d = Dirs::new("ops");
    let mut s = d.storage();
    assert_eq!(s.load_ops().unwrap(), vec![]);
    let ops = vec![
        OpEntry {
            uuid: uuid(),
            name: "Alice".into(),
        },
        OpEntry {
            uuid: Uuid::from_u128(5),
            name: "Bob".into(),
        },
    ];
    s.save_ops(&ops).unwrap();
    assert_eq!(s.load_ops().unwrap(), ops);
    let text = fs::read_to_string(d.root.join("server/ops.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json[0]["uuid"], "12345678-1234-5678-9abc-def012345678");
    assert_eq!(json[0]["name"], "Alice");
    assert_eq!(json[0]["level"], 4);
    assert_eq!(json[0]["bypassesPlayerLimit"], false);
}

#[test]
fn saving_ops_keeps_unknown_fields_and_levels() {
    let d = Dirs::new("opsmerge");
    let mut s = d.storage();
    fs::create_dir_all(d.root.join("server")).unwrap();
    fs::write(
        d.root.join("server/ops.json"),
        r#"[
  {"uuid":"12345678-1234-5678-9abc-def012345678","name":"OldName","level":2,"bypassesPlayerLimit":true,"note":"keep me"},
  {"uuid":"00000000-0000-0000-0000-000000000005","name":"Gone","level":4,"bypassesPlayerLimit":false},
  {"name":"no uuid"}
]"#,
    )
    .unwrap();
    assert_eq!(s.load_ops().unwrap().len(), 2);
    s.save_ops(&[
        OpEntry {
            uuid: uuid(),
            name: "NewName".into(),
        },
        OpEntry {
            uuid: Uuid::from_u128(9),
            name: "Carol".into(),
        },
    ])
    .unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(d.root.join("server/ops.json")).unwrap()).unwrap();
    let arr = json.as_array().unwrap();
    assert_eq!(
        arr.len(),
        3,
        "Bob removed, the malformed entry is left alone"
    );
    assert_eq!(arr[0]["name"], "NewName");
    assert_eq!(arr[0]["level"], 2);
    assert_eq!(arr[0]["bypassesPlayerLimit"], true);
    assert_eq!(arr[0]["note"], "keep me");
    assert_eq!(arr[1]["name"], "Carol");
    assert_eq!(arr[1]["level"], 4);
    assert_eq!(arr[2]["name"], "no uuid");
}

#[test]
fn corrupt_ops_json_is_an_error_and_untouched() {
    let d = Dirs::new("opsbad");
    let mut s = d.storage();
    fs::create_dir_all(d.root.join("server")).unwrap();
    let path = d.root.join("server/ops.json");
    for text in ["{not json", "{\"a\":1}", "[1,2"] {
        fs::write(&path, text).unwrap();
        assert!(s.load_ops().is_err());
        assert!(s.save_ops(&[]).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    fs::write(&path, "").unwrap();
    assert_eq!(s.load_ops().unwrap(), vec![]);
}

// ---- files written by vanilla's own codecs (`cargo xtask check-anvil write`) ----------------

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/vanilla")
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn a_player_file_written_by_vanilla_reads_correctly() {
    let d = Dirs::new("vanilla-player");
    let s = d.storage();
    let target = s.player_file(uuid());
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::copy(fixture_dir().join("vanilla_player.dat"), &target).unwrap();
    let mut s = s;
    let p = s.load_player(uuid()).unwrap().unwrap();
    assert_eq!(
        p.position,
        Position {
            x: 10.5,
            y: 64.0,
            z: -20.25
        }
    );
    assert_eq!(
        p.rotation,
        Rotation {
            yaw: 45.5,
            pitch: -10.0
        }
    );
    assert_eq!(p.game_mode, GameMode::Creative);
    assert_eq!(
        (p.health, p.food, p.saturation, p.held_slot),
        (13.5, 15, 3.5, 2)
    );
    let slots: Vec<u8> = p.inventory.iter().map(|(s, _)| *s).collect();
    assert_eq!(slots, [0, 8, 35, 36, 37, 38, 39, 40]);
    let name = |slot: u8| {
        let (_, stack) = p.inventory.iter().find(|(s, _)| *s == slot).unwrap();
        composter_data::items::name(stack.item).unwrap()
    };
    assert_eq!(name(0), "minecraft:diamond_sword");
    assert_eq!(name(8), "minecraft:cobblestone");
    assert_eq!(name(36), "minecraft:iron_boots");
    assert_eq!(name(37), "minecraft:iron_leggings");
    assert_eq!(name(38), "minecraft:iron_chestplate");
    assert_eq!(name(39), "minecraft:diamond_pickaxe");
    assert_eq!(name(40), "minecraft:shield");
    // Saving it back keeps what vanilla wrote (also the stack with the custom_data component).
    s.save_player(uuid(), &p).unwrap();
    assert_eq!(s.load_player(uuid()).unwrap().unwrap(), p);
    let saved = read_root(&target);
    let original = read_nbt_file(&fixture_dir().join("vanilla_player.dat"))
        .unwrap()
        .unwrap();
    assert_eq!(saved.get("Inventory"), original.get("Inventory"));
    assert_eq!(saved.get("equipment"), original.get("equipment"));
    assert_eq!(saved.get("UUID"), original.get("UUID"));
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn world_files_written_by_vanilla_read_correctly() {
    let d = Dirs::new("vanilla-world");
    let world = d.root.join("world");
    let src = fixture_dir().join("vanilla_world");
    for rel in [
        "level.dat",
        "data/minecraft/world_gen_settings.dat",
        "data/minecraft/world_clocks.dat",
    ] {
        let to = world.join(rel);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(src.join(rel), &to).unwrap();
    }
    let mut s = d.storage();
    let w = s.load_world().unwrap().unwrap();
    assert_eq!(
        w,
        WorldData {
            seed: -8_123_456_789_012_345_678,
            spawn: Position {
                x: 16.0,
                y: 65.0,
                z: -48.0
            },
            world_age: 123_456,
            next_tick_order: 0,
            time_of_day: 7_890_123,
            clock: composter_world::persist::ClockSettings {
                partial_tick: 0.25,
                ..Default::default()
            },
            spawn_dimension: "minecraft:overworld".into(),
            spawn_rotation: composter_world::Rotation {
                yaw: 90.,
                pitch: 0.
            },
            difficulty: Default::default(),
            difficulty_locked: false,
            hardcore: Some(false),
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
        }
    );
    // Saving merges into vanilla's files: its other keys and the partial clock tick survive.
    let mut w = w;
    w.world_age += 1;
    s.save_world(&w).unwrap();
    let level = read_root(&world.join("level.dat"));
    let data = level.get("Data").and_then(Tag::as_compound).unwrap();
    let original = read_nbt_file(&src.join("level.dat")).unwrap().unwrap();
    let original = original.get("Data").and_then(Tag::as_compound).unwrap();
    for key in [
        "LevelName",
        "difficulty_settings",
        "DataPacks",
        "enabled_features",
        "ServerBrands",
        "initialized",
        "allowCommands",
    ] {
        assert_eq!(data.get(key), original.get(key), "{key}");
    }
    assert_eq!(
        data.get("spawn")
            .and_then(Tag::as_compound)
            .unwrap()
            .get("yaw"),
        Some(&Tag::Float(90.0))
    );
    let clocks = read_root(&world.join("data/minecraft/world_clocks.dat"));
    let clock = clocks
        .get("data")
        .and_then(Tag::as_compound)
        .and_then(|c| c.get("minecraft:overworld"))
        .and_then(Tag::as_compound)
        .unwrap();
    assert_eq!(clock.get("partial_tick"), Some(&Tag::Float(0.25)));
    // The seed file was unchanged and is therefore not rewritten.
    assert_eq!(
        fs::read(world.join("data/minecraft/world_gen_settings.dat")).unwrap(),
        fs::read(src.join("data/minecraft/world_gen_settings.dat")).unwrap()
    );
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn an_ops_file_written_by_vanilla_reads_correctly() {
    let d = Dirs::new("vanilla-ops");
    let mut s = d.storage();
    fs::create_dir_all(d.root.join("server")).unwrap();
    fs::copy(
        fixture_dir().join("vanilla_ops.json"),
        d.root.join("server/ops.json"),
    )
    .unwrap();
    let ops = s.load_ops().unwrap();
    assert_eq!(ops.len(), 2);
    assert_eq!(ops[0].name, "Bob");
    assert_eq!(ops[1].name, "Alice");
    // Vanilla's own levels (1 for Bob, with bypassesPlayerLimit) are kept across a save.
    s.save_ops(&ops).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(d.root.join("server/ops.json")).unwrap()).unwrap();
    assert_eq!(json[0]["level"], 1);
    assert_eq!(json[0]["bypassesPlayerLimit"], true);
}

#[test]
fn the_players_dimension_is_stored_and_read_back() {
    let d = Dirs::new("player-dimension");
    let mut s = d.storage();
    for dimension in [
        composter_world::Dimension::Overworld,
        composter_world::Dimension::Nether,
        composter_world::Dimension::End,
    ] {
        let mut data = sample_player();
        data.dimension = dimension;
        s.save_player(uuid(), &data).unwrap();
        assert_eq!(s.load_player(uuid()).unwrap().unwrap().dimension, dimension);
    }
}
#[test]
fn the_respawn_point_and_rest_counter_round_trip() {
    let d = Dirs::new("player-respawn");
    let mut s = d.storage();
    let mut data = sample_player();
    data.respawn = Some(composter_world::persist::RespawnData {
        dimension: composter_world::Dimension::Nether,
        pos: composter_world::BlockPos::new(-12, 70, 345),
        yaw: 90.0,
        pitch: 0.0,
        forced: true,
    });
    data.time_since_rest = 54_321;
    data.seen_credits = true;
    s.save_player(uuid(), &data).unwrap();
    let back = s.load_player(uuid()).unwrap().unwrap();
    assert_eq!(back.respawn, data.respawn);
    assert_eq!(back.time_since_rest, 54_321);
    assert!(back.seen_credits);
    // Clearing it removes the compound again.
    data.respawn = None;
    s.save_player(uuid(), &data).unwrap();
    assert_eq!(s.load_player(uuid()).unwrap().unwrap().respawn, None);
}

#[test]
fn advancement_progress_round_trips_through_the_vanilla_json_file() {
    let d = Dirs::new("player-advancements");
    let mut s = d.storage();
    let mut data = sample_player();
    data.advancements.insert(
        "story/mine_stone".to_owned(),
        composter_world::persist::AdvancementProgress {
            criteria: [(
                "get_stone".to_owned(),
                "2026-01-02 03:04:05 +0000".to_owned(),
            )]
            .into(),
            done: true,
        },
    );
    s.save_player(uuid(), &data).unwrap();
    let text = std::fs::read_to_string(s.advancement_file(uuid())).unwrap();
    assert!(text.contains("\"minecraft:story/mine_stone\"") && text.contains("\"DataVersion\""));
    let back = s.load_player(uuid()).unwrap().unwrap();
    assert_eq!(back.advancements, data.advancements);
}

#[test]
fn statistics_round_trip_through_the_vanilla_json_file() {
    let d = Dirs::new("player-stats");
    let mut s = d.storage();
    let mut data = sample_player();
    data.stats
        .entry("minecraft:custom".to_owned())
        .or_default()
        .insert("minecraft:jump".to_owned(), 3);
    data.stats
        .entry("minecraft:mined".to_owned())
        .or_default()
        .insert("minecraft:stone".to_owned(), 12);
    s.save_player(uuid(), &data).unwrap();
    let text = std::fs::read_to_string(s.stats_file(uuid())).unwrap();
    assert!(
        text.contains("\"minecraft:jump\": 3") || text.contains("\"minecraft:jump\":3"),
        "{text}"
    );
    assert!(text.contains("\"DataVersion\""));
    let back = s.load_player(uuid()).unwrap().unwrap();
    assert_eq!(back.stats, data.stats);
}

#[test]
fn the_ender_chest_round_trips_as_ender_items() {
    let d = Dirs::new("player-ender");
    let mut s = d.storage();
    let mut data = sample_player();
    let stack = composter_world::ItemStack::new(composter_data::items::id("minecraft:diamond").unwrap(), 12);
    data.ender_items = vec![(0, stack.clone()), (26, stack.clone())];
    s.save_player(uuid(), &data).unwrap();
    let back = s.load_player(uuid()).unwrap().unwrap();
    assert_eq!(back.ender_items, data.ender_items);
    // Emptying the chest empties the list.
    data.ender_items.clear();
    s.save_player(uuid(), &data).unwrap();
    assert!(
        s.load_player(uuid())
            .unwrap()
            .unwrap()
            .ender_items
            .is_empty()
    );
}

#[test]
fn shoulder_parrots_round_trip_as_shoulder_entity_left_and_right() {
    let d = Dirs::new("player-shoulder");
    let mut s = d.storage();
    let mut data = sample_player();
    let mut parrot = Compound::new();
    parrot.insert("id", "minecraft:parrot");
    parrot.insert("Variant", 2);
    parrot.insert("Tame", true);
    let record = crate::entity_from_nbt(&parrot);
    assert_eq!(record.id, "minecraft:parrot");
    data.shoulder_entities = [None, Some(record.clone())];
    s.save_player(uuid(), &data).unwrap();
    let back = s.load_player(uuid()).unwrap().unwrap();
    assert!(back.shoulder_entities[0].is_none());
    let right = back.shoulder_entities[1].as_ref().expect("right shoulder");
    assert_eq!(right.id, "minecraft:parrot");
    assert_eq!(
        right.common.extra.get("Variant"),
        record.common.extra.get("Variant")
    );
    // Emptying the shoulder removes the tag.
    data.shoulder_entities = Default::default();
    s.save_player(uuid(), &data).unwrap();
    let back = s.load_player(uuid()).unwrap().unwrap();
    assert!(back.shoulder_entities.iter().all(Option::is_none));
}

#[test]
fn old_border_upgrades_only_on_write_and_keeps_unknown_tags() {
    use composter_world::{Dimension::Nether, persist::BorderData};
    let d = Dirs::new("old-border");
    let mut db = d.storage();
    let path = db.border_file(Nether);
    let border = BorderData {
        center_x: 12.5,
        center_z: -7.0,
        size: 200.0,
        lerp_time: 40,
        lerp_target: 50.0,
        ..BorderData::default()
    };
    let mut root = saved_data(None, |data| {
        encode_border(data, &border);
        data.insert("example:inside", 19);
    });
    root.insert("example:outside", 23);
    for version in 5016..=5022 {
        root.insert("DataVersion", version);
        db.write(&path, None, &root).unwrap();
        let before = fs::read(&path).unwrap();
        assert_eq!(db.load_border(Nether).unwrap(), Some(border));
        assert_eq!(fs::read(&path).unwrap(), before);
        let changed = BorderData { warning_blocks: 31, ..border };
        db.save_border(Nether, &changed).unwrap();
        assert_eq!(d.storage().load_border(Nether).unwrap(), Some(changed));
        let result = read_nbt_file(&path).unwrap().unwrap();
        assert_eq!(result.get_i32("DataVersion"), Some(DATA_VERSION));
        assert_eq!(result.get_i32("example:outside"), Some(23));
        let data = result.get("data").and_then(Tag::as_compound).unwrap();
        assert_eq!(data.get_i32("example:inside"), Some(19));
    }
}

#[test]
fn corrupt_border_is_rechecked_before_overwrite() {
    use composter_world::{Dimension::End, persist::BorderData};
    let d = Dirs::new("bad-border");
    let mut db = d.storage();
    let path = db.border_file(End);
    let border = BorderData::default();
    let mut data = Compound::new();
    encode_border(&mut data, &border);
    let mut protect = |version: i32, payload: Tag| {
        let root = Compound::new().with("DataVersion", version).with("data", payload);
        db.write(&path, None, &root).unwrap();
        let before = fs::read(&path).unwrap();
        // Save can be called even if a valid border was loaded earlier.
        assert!(db.save_border(End, &border).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(db.load_border(End).is_err());
    };
    for version in [5016, DATA_VERSION] {
        protect(version, Tag::Int(4));
        for key in data.0.keys() {
            let mut bad = data.clone();
            bad.0.remove(key);
            protect(version, Tag::Compound(bad.clone()));
            bad.insert(key.clone(), "malformed");
            protect(version, Tag::Compound(bad));
        }
        protect(version, Tag::Compound(data.clone().with("center_x", f64::NAN)));
    }
    protect(5015, Tag::Compound(data.clone()));
    protect(5024, Tag::Compound(data.clone()));
    protect(5022, Tag::Compound(data.clone().with("size", 0.5)));
    protect(5022, Tag::Compound(data.with("warning_time", -1i32)));
}

#[test]
fn the_world_border_round_trips_per_dimension() {
    let d = Dirs::new("border");
    let mut s = d.storage();
    for dim in composter_world::Dimension::ALL {
        assert_eq!(s.load_border(dim).unwrap(), None);
    }
    let mut data = composter_world::persist::BorderData {
        center_x: 12.5,
        center_z: -7.0,
        damage_per_block: 1.5,
        safe_zone: 2.0,
        warning_blocks: 9,
        warning_time: 100,
        size: 200.0,
        lerp_time: 40,
        lerp_target: 50.0,
    };
    s.save_border(composter_world::Dimension::Nether, &data).unwrap();
    assert_eq!(
        s.load_border(composter_world::Dimension::Nether).unwrap(),
        Some(data)
    );
    assert_eq!(
        s.load_border(composter_world::Dimension::Overworld).unwrap(),
        None
    );
    data.size = 80.0;
    data.lerp_time = 0;
    s.save_border(composter_world::Dimension::Nether, &data).unwrap();
    assert_eq!(
        s.load_border(composter_world::Dimension::Nether)
            .unwrap()
            .unwrap()
            .size,
        80.0
    );
    let file = d
        .root
        .join("world/dimensions/minecraft/the_nether/data/minecraft/world_border.dat");
    assert!(file.is_file(), "{file:?}");
}

#[test]
fn raids_round_trip_in_their_saved_data_file() {
    use composter_world::persist::{RaidRecord, RaidsData};
    let d = Dirs::new("raids");
    let mut data = sample_world();
    d.storage().save_world(&data).unwrap();
    assert!(!d.root.join("world/data/minecraft/raids.dat").exists());
    assert_eq!(d.storage().load_world().unwrap().unwrap().raids, None);
    data.raids = Some(RaidsData {
        next_id: 3,
        tick: 1200,
        raids: vec![(
            2,
            RaidRecord {
                started: true,
                active: true,
                ticks_active: 4321,
                raid_omen_level: 2,
                groups_spawned: 3,
                cooldown_ticks: 150,
                post_raid_ticks: 0,
                total_health: 123.5,
                group_count: 5,
                status: "ongoing".into(),
                center: [-40, 70, 128],
                heroes: vec![Uuid::from_u128(7)],
            },
        )],
    });
    d.storage().save_world(&data).unwrap();
    assert!(d.root.join("world/data/minecraft/raids.dat").exists());
    assert_eq!(d.storage().load_world().unwrap().unwrap(), data);
}

#[test]
fn wandering_trader_state_round_trips_in_its_saved_data_file() {
    let d = Dirs::new("wandering-trader");
    let mut data = sample_world();
    d.storage().save_world(&data).unwrap();
    assert!(
        !d.root
            .join("world/data/minecraft/wandering_trader.dat")
            .exists()
    );
    assert_eq!(
        d.storage().load_world().unwrap().unwrap().wandering_trader,
        None
    );
    data.wandering_trader = Some((13_200, 50));
    d.storage().save_world(&data).unwrap();
    assert!(
        d.root
            .join("world/data/minecraft/wandering_trader.dat")
            .exists()
    );
    assert_eq!(d.storage().load_world().unwrap().unwrap(), data);
}

#[test]
fn forced_tickets_same_schema_upgrade_only_on_save() {
    use composter_world::{ChunkPos, ChunkStorage};
    let dirs = Dirs::new("forced-upgrade");
    let mut db = crate::AnvilStorage::open(&dirs.root).unwrap();
    let file = db.tickets.clone();
    let a = ChunkPos { x: -8, z: 6 };
    let b = ChunkPos { x: 7, z: -5 };
    db.save_forced_chunks(&[a]).unwrap();
    let (root, rows) = ticket_rows(&file).unwrap();
    let mut root = root.unwrap();
    root.insert("example:unknown", "kept");
    for version in 5016..=5022 {
        root.insert("DataVersion", version);
        let original = encode_gz(&root).unwrap();
        fs::write(&file, &original).unwrap();
        assert_eq!(db.forced_chunks().unwrap(), [a]);
        assert_eq!(fs::read(&file).unwrap(), original);
        db.save_forced_chunks(&[b]).unwrap();
        let mut reopened = crate::AnvilStorage::open(&dirs.root).unwrap();
        assert_eq!(reopened.forced_chunks().unwrap(), [b]);
        let saved = ticket_rows(&file).unwrap().0.unwrap();
        assert_eq!(saved.get("DataVersion"), Some(&Tag::Int(DATA_VERSION)));
        assert_eq!(saved.get("example:unknown"), root.get("example:unknown"));
    }
    let mut empty = saved_data(None, |_| {});
    empty.insert("DataVersion", 5016i32);
    fs::write(&file, encode_gz(&empty).unwrap()).unwrap();
    assert!(db.forced_chunks().unwrap().is_empty());
    db.save_forced_chunks(&[a]).unwrap();
    assert_eq!(db.forced_chunks().unwrap(), [a]);

    let mut reject = |version: i32, rows: Vec<Tag>| {
        let mut bad = saved_data(None, |data| {
            data.insert("tickets", Tag::List(rows));
        });
        bad.insert("DataVersion", version);
        let original = encode_gz(&bad).unwrap();
        fs::write(&file, &original).unwrap();
        assert!(db.forced_chunks().is_err());
        assert!(db.save_forced_chunks(&[b]).is_err());
        assert_eq!(fs::read(&file).unwrap(), original);
    };
    reject(5015, rows.clone());
    reject(5024, rows.clone());
    reject(5016, vec![rows[0].clone(), rows[0].clone()]);
    let Tag::Compound(c) = &rows[0] else { panic!() };
    for (key, value) in [
        ("level", Tag::Int(30)),
        ("extra", Tag::Int(1)),
        ("chunk_pos", Tag::IntArray(vec![7])),
        ("chunk_pos", Tag::IntArray(vec![-1_875_001, 0])),
        ("type", Tag::String("minecraft:portal".into())),
    ] {
        let mut bad = c.clone();
        bad.insert(key, value);
        reject(5022, vec![Tag::Compound(bad)]);
    }
}

#[test]
fn forced_tickets_roundtrip_and_preserve_other_tickets() {
    use composter_world::{ChunkPos, ChunkStorage};
    let dirs = Dirs::new("forced");
    let mut storage = crate::AnvilStorage::open(&dirs.root).unwrap();
    let file = storage.tickets.clone();
    let mut foreign = Compound::new();
    foreign.insert("type", "minecraft:portal");
    foreign.insert("ticks_left", 22i32);
    let foreign = Tag::Compound(foreign);
    let root = saved_data(None, |d| {
        d.insert("tickets", Tag::List(vec![foreign.clone()]));
        d.insert("extra", 42i32);
    });
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, encode_gz(&root).unwrap()).unwrap();
    let pos = ChunkPos { x: -77, z: 123 };
    storage.save_forced_chunks(&[pos, pos]).unwrap();
    let mut reopened = crate::AnvilStorage::open(&dirs.root).unwrap();
    assert_eq!(reopened.forced_chunks().unwrap(), [pos]);
    let (_, rows) = ticket_rows(&file).unwrap();
    let Tag::Compound(c) = &rows[1] else { panic!() };
    assert_eq!(c.get("level"), Some(&Tag::Int(31)));
    reopened.save_forced_chunks(&[]).unwrap();
    let (root, rows) = ticket_rows(&file).unwrap();
    assert_eq!(rows, [foreign]);
    let Some(Tag::Compound(data)) = root.unwrap().get("data").cloned() else {
        panic!()
    };
    assert_eq!(data.get("extra"), Some(&Tag::Int(42)));
    fs::write(&file, b"invalid").unwrap();
    assert!(reopened.save_forced_chunks(&[pos]).is_err());
    assert_eq!(fs::read(file).unwrap(), b"invalid");
}

#[test]
fn scheduled_events_round_trip_in_their_saved_data_file() {
    use composter_world::persist::ScheduledEvent;
    let d = Dirs::new("scheduled-events");
    let mut data = sample_world();
    d.storage().save_world(&data).unwrap();
    assert!(!d.root.join("world/data/minecraft/scheduled_events.dat").exists());
    data.scheduled_events = Some(vec![
        ScheduledEvent {
            trigger_time: 123_500,
            id: "demo:go".into(),
            tag: false,
            callback_id: "demo:go".into(),
        },
        ScheduledEvent {
            trigger_time: 5_000_000_000,
            id: "#demo:all".into(),
            tag: true,
            callback_id: "demo:all".into(),
        },
    ]);
    d.storage().save_world(&data).unwrap();
    assert!(d.root.join("world/data/minecraft/scheduled_events.dat").is_file());
    assert_eq!(d.storage().load_world().unwrap().unwrap(), data);
    // Cleared events leave an empty list behind, which reads back as no events.
    data.scheduled_events = Some(Vec::new());
    d.storage().save_world(&data).unwrap();
    assert_eq!(d.storage().load_world().unwrap().unwrap().scheduled_events, Some(Vec::new()));
}

#[test]
fn the_data_pack_selection_is_saved_in_level_dat_and_foreign_packs_stay() {
    use composter_world::persist::DataPackSelection;
    let d = Dirs::new("datapack-selection");
    let mut data = sample_world();
    data.datapacks = Some(DataPackSelection {
        enabled: vec!["vanilla".into(), "file/a".into()],
        disabled: vec!["file/b".into()],
    });
    let mut s = d.storage();
    s.save_world(&data).unwrap();
    assert_eq!(d.storage().load_world().unwrap().unwrap().datapacks, data.datapacks);
    // Another program (or vanilla) listed built-in feature packs that this server does not manage.
    let path = d.root.join("world/level.dat");
    let mut level = read_nbt_file(&path).unwrap().unwrap();
    let Some(Tag::Compound(inner)) = level.0.get_mut("Data") else { panic!() };
    let Some(Tag::Compound(packs)) = inner.0.get_mut("DataPacks") else { panic!() };
    let Some(Tag::List(enabled)) = packs.0.get_mut("Enabled") else { panic!() };
    enabled.insert(1, Tag::string("bundle"));
    let Some(Tag::List(disabled)) = packs.0.get_mut("Disabled") else { panic!() };
    disabled.push(Tag::string("trade_rebalance"));
    s.write(&path, None, &level).unwrap();
    data.datapacks = Some(DataPackSelection {
        enabled: vec!["vanilla".into(), "file/c".into(), "file/a".into()],
        disabled: Vec::new(),
    });
    d.storage().save_world(&data).unwrap();
    let again = read_nbt_file(&path).unwrap().unwrap();
    let packs = again.get("Data").and_then(Tag::as_compound).unwrap().get("DataPacks").and_then(Tag::as_compound).unwrap();
    let names = |key: &str| -> Vec<String> {
        match packs.get(key) {
            Some(Tag::List(l)) => l.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect(),
            _ => panic!(),
        }
    };
    assert_eq!(names("Enabled"), ["vanilla", "bundle", "file/c", "file/a"]);
    assert_eq!(names("Disabled"), ["trade_rebalance"]);
}

#[test]
fn hardcore_round_trips_in_level_dat() {
    let d = Dirs::new("hardcore");
    let mut data = sample_world();
    data.hardcore = Some(true);
    d.storage().save_world(&data).unwrap();
    assert_eq!(d.storage().load_world().unwrap().unwrap().hardcore, Some(true));
    // None leaves the existing saved setting untouched, not equivalent to Some(false).
    data.hardcore = None;
    d.storage().save_world(&data).unwrap();
    assert_eq!(d.storage().load_world().unwrap().unwrap().hardcore, Some(true));
    data.hardcore = Some(false);
    d.storage().save_world(&data).unwrap();
    assert_eq!(d.storage().load_world().unwrap().unwrap().hardcore, Some(false));
}

#[test]
fn statistics_upgrade_legacy_once_prefer_canonical_and_keep_unknown_fields() {
    let d = Dirs::new("legacy-stats");
    let mut storage = d.storage();
    let legacy = storage
        .world_dir
        .join("stats")
        .join(format!("{}.json", uuid()));
    let canonical = storage
        .world_dir
        .join("players/stats")
        .join(format!("{}.json", uuid()));
    let original = serde_json::json!({
        "stats": {
            "minecraft:custom": {"minecraft:jump": 7, "mod:future": 90},
            "mod:quests": {"mod:finished": 3}
        },
        "vendor:metadata": {"branch": ["a","b"]}
    });
    storage.save_player(uuid(), &sample_player()).unwrap();
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, original.to_string()).unwrap();
    assert_eq!(storage.stats_file(uuid()), canonical);
    let mut data = storage.load_player(uuid()).unwrap().unwrap();
    assert_eq!(data.stats["minecraft:custom"]["minecraft:jump"], 7);
    // The live core cannot consume unregistered counters. They are still
    // somebody else's data and must not be removed from the file.
    data.stats.clear();
    data.stats
        .entry("minecraft:custom".into())
        .or_default()
        .insert("minecraft:jump".into(), 10);
    storage.save_player(uuid(), &data).unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&fs::read(&canonical).unwrap()).unwrap();
    assert_eq!(parsed["stats"]["minecraft:custom"]["mod:future"], 90);
    assert_eq!(
        parsed["stats"]["mod:quests"],
        original["stats"]["mod:quests"]
    );
    assert_eq!(parsed["vendor:metadata"], original["vendor:metadata"]);
    assert_eq!(parsed["DataVersion"], DATA_VERSION);
    assert_eq!(fs::read_to_string(&legacy).unwrap(), original.to_string());
    assert_eq!(
        d.storage().load_player(uuid()).unwrap().unwrap().stats["minecraft:custom"]["minecraft:jump"],
        10
    );
    data.stats
        .get_mut("minecraft:custom")
        .unwrap()
        .insert("minecraft:jump".into(), 0);
    storage.save_player(uuid(), &data).unwrap();
    assert_eq!(
        d.storage().load_player(uuid()).unwrap().unwrap().stats["minecraft:custom"]["minecraft:jump"],
        0
    );
}

#[test]
fn corrupted_statistics_neither_fall_back_nor_reset_player_data() {
    let d = Dirs::new("broken-stats");
    let mut storage = d.storage();
    let legacy = storage
        .world_dir
        .join("stats")
        .join(format!("{}.json", uuid()));
    let official = storage.stats_file(uuid());
    storage.save_player(uuid(), &sample_player()).unwrap();
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::create_dir_all(official.parent().unwrap()).unwrap();
    fs::write(
        &legacy,
        r#"{"stats":{"minecraft:custom":{"minecraft:jump":999}}}"#,
    )
    .unwrap();
    for bad in [
        "{",
        "[]",
        r#"{"stats":null}"#,
        r#"{"stats":{"minecraft:custom":[]}}"#,
        r#"{"stats":{"minecraft:custom":{"minecraft:jump":1.5}}}"#,
        r#"{"stats":{},"DataVersion":5024}"#,
        r#"{"stats":{},"DataVersion":5000}"#,
        r#"{"stats":{},"DataVersion":5015}"#,
        r#"{"stats":{},"DataVersion":"5016"}"#,
        r#"{"stats":{},"DataVersion":5016.2}"#,
        r#"{"stats":{"minecraft:custom":{"minecraft:jump":"7"}},"DataVersion":5016}"#,
    ] {
        fs::write(&official, bad).unwrap();
        let mut player = storage.load_player(uuid()).unwrap().unwrap();
        assert_eq!(player.inventory, sample_player().inventory);
        assert!(player.stats.is_empty());
        player
            .stats
            .entry("minecraft:custom".into())
            .or_default()
            .insert("minecraft:jump".into(), 2);
        assert!(storage.save_player(uuid(), &player).is_err());
        assert_eq!(fs::read_to_string(&official).unwrap(), bad);
    }
    fs::remove_file(&official).unwrap();
    fs::write(&legacy, "{").unwrap();
    assert!(storage.save_player(uuid(), &sample_player()).is_err());
    assert!(!official.exists());
    assert_eq!(fs::read_to_string(legacy).unwrap(), "{");
}

#[test]
fn legacy_advancements_migrate_without_prefixing_custom_ids_or_resurrecting_revoked_progress() {
    let d = Dirs::new("legacy-advancements");
    let mut storage = d.storage();
    let legacy = storage
        .world_dir
        .join("advancements")
        .join(format!("{}.json", uuid()));
    let official = storage
        .world_dir
        .join("players/advancements")
        .join(format!("{}.json", uuid()));
    let original = serde_json::json!({
        "DataVersion":5023,
        "example:empty":{"done":false,"item":8},
        "minecraft:example:task":{"done":true,"criteria":{"test":"2026-12-14 04:50:18 +0900"},"extra":{"a":23}},
        "minecraft:story/root":{"done":true,"criteria":{"crafting_table":"2026-01-01 12:34:56 +0000"}}
    });
    storage.save_player(uuid(), &sample_player()).unwrap();
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, original.to_string()).unwrap();
    let mut player = storage.load_player(uuid()).unwrap().unwrap();
    assert!(player.advancements["example:task"].done);
    player.advancements.remove("story/root");
    storage.save_player(uuid(), &player).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&official).unwrap()).unwrap();
    assert_eq!(saved["example:task"], original["minecraft:example:task"]);
    assert_eq!(saved["example:empty"], original["example:empty"]);
    assert!(saved.get("minecraft:example:task").is_none());
    assert!(saved.get("minecraft:story/root").is_none());
    assert_eq!(fs::read_to_string(&legacy).unwrap(), original.to_string());
    assert_eq!(
        d.storage()
            .load_player(uuid())
            .unwrap()
            .unwrap()
            .advancements,
        player.advancements
    );
    player.advancements.clear();
    storage.save_player(uuid(), &player).unwrap();
    assert!(
        d.storage()
            .load_player(uuid())
            .unwrap()
            .unwrap()
            .advancements
            .is_empty()
    );
}

#[test]
fn invalid_progress_never_falls_back_or_overwrites_an_older_file() {
    let d = Dirs::new("bad-advancement");
    let mut storage = d.storage();
    let legacy = storage
        .world_dir
        .join("advancements")
        .join(format!("{}.json", uuid()));
    let official = storage.advancement_file(uuid());
    storage.save_player(uuid(), &sample_player()).unwrap();
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::create_dir_all(official.parent().unwrap()).unwrap();
    fs::write(&legacy,r#"{"minecraft:story/root":{"done":true,"criteria":{"crafting_table":"2026-12-13 12:23:34 +0000"}}}"#).unwrap();
    for bad in [
        "{",
        "null",
        "[]",
        r#"{"DataVersion":5024}"#,
        r#"{"DataVersion":5000}"#,
        r#"{"DataVersion":5015}"#,
        r#"{"DataVersion":"5022"}"#,
        r#"{"DataVersion":5022.5}"#,
        r#"{"example:x":{"criteria":{"test":"broken"}},"DataVersion":5022}"#,
        r#"{"example:x":{"criteria":[]}}"#,
        r#"{"example:x":{"criteria":{"x":"2026-02-29 12:00:00 +0000"}}}"#,
        r#"{"example:x":{"criteria":{"x":"garbage"}}}"#,
        r#"{"example:x":{"criteria":{},"done":"true"}}"#,
        r#"{"example:x":{"criteria":{}},"minecraft:example:x":{"criteria":{}}}"#,
    ] {
        fs::write(&official, bad).unwrap();
        let mut player = storage.load_player(uuid()).unwrap().unwrap();
        assert_eq!(player.inventory, sample_player().inventory);
        assert!(player.advancements.is_empty());
        player
            .stats
            .entry("minecraft:custom".into())
            .or_default()
            .insert("minecraft:jump".into(), 3);
        assert!(storage.save_player(uuid(), &player).is_err());
        assert_eq!(fs::read_to_string(&official).unwrap(), bad);
        assert_eq!(
            storage.load_player(uuid()).unwrap().unwrap().stats["minecraft:custom"]["minecraft:jump"],
            3
        );
    }
    fs::remove_file(&official).unwrap();
    fs::write(&legacy, "{").unwrap();
    assert!(storage.save_player(uuid(), &sample_player()).is_err());
    assert!(!official.exists());
    assert_eq!(fs::read_to_string(&legacy).unwrap(), "{");
}

#[test]
fn spawn_protection_dimension_roundtrips_and_missing_keys_default_to_overworld() {
    let d = Dirs::new("spawn-dimension");
    let mut data = sample_world();
    for key in ["minecraft:the_nether", "minecraft:the_end", "other:saved_level", "minecraft:overworld"] {
        data.spawn_dimension = key.to_string();
        d.storage().save_world(&data).unwrap();
        let loaded = d.storage().load_world().unwrap().unwrap();
        assert_eq!(loaded.spawn_dimension, key);
    }
    let path = d.root.join("world/level.dat");
    let mut root = read_root(&path);
    let mut level = root.get("Data").and_then(Tag::as_compound).unwrap().clone();
    let mut spawn = level.get("spawn").and_then(Tag::as_compound).unwrap().clone();
    spawn.0.remove("dimension");
    level.insert("spawn", spawn);
    root.insert("Data", level);
    fs::write(path, encode_gz(&root).unwrap()).unwrap();
    assert_eq!(d.storage().load_world().unwrap().unwrap(), data);
}

#[test]
fn only_the_verified_sidecar_versions_upgrade_on_save() {
    let d = Dirs::new("sidecar-versions");
    let mut storage = d.storage();
    let stats = storage.stats_file(uuid());
    let progress = storage.advancement_file(uuid());
    fs::create_dir_all(stats.parent().unwrap()).unwrap();
    fs::create_dir_all(progress.parent().unwrap()).unwrap();
    storage.save_player(uuid(), &sample_player()).unwrap();
    for version in 5016..=5022 {
        let mut counters = serde_json::json!({
            "DataVersion":version,
            "stats":{"minecraft:custom":{"minecraft:jump":7},"example:quests":{"example:completed":3}},
            "example:metadata":{"keep":[1,2]}
        });
        let mut records = serde_json::json!({
            "DataVersion":version,
            "minecraft:story/root":{"criteria":{"crafting_table":"2026-12-14 04:50:18 +0900"},"done":true},
            "example:story/start":{"criteria":{"example_step":"2026-12-14 04:50:18 +0900"},
                "done":true,"example:metadata":{"keep":[1,2]}}
        });
        fs::write(&stats, counters.to_string()).unwrap();
        fs::write(&progress, records.to_string()).unwrap();
        let mut data = storage.load_player(uuid()).unwrap().unwrap();
        assert_eq!(fs::read_to_string(&stats).unwrap(), counters.to_string());
        assert_eq!(fs::read_to_string(&progress).unwrap(), records.to_string());
        assert_eq!(data.stats["minecraft:custom"]["minecraft:jump"], 7);
        assert!(data.advancements["story/root"].done);
        data.stats
            .get_mut("minecraft:custom")
            .unwrap()
            .insert("minecraft:jump".into(), 8);
        data.advancements.remove("story/root");
        storage.save_player(uuid(), &data).unwrap();
        counters["DataVersion"] = DATA_VERSION.into();
        counters["stats"]["minecraft:custom"]["minecraft:jump"] = 8.into();
        records["DataVersion"] = DATA_VERSION.into();
        records
            .as_object_mut()
            .unwrap()
            .remove("minecraft:story/root");
        let read =
            |p: &Path| serde_json::from_slice::<serde_json::Value>(&fs::read(p).unwrap()).unwrap();
        assert_eq!(read(&stats), counters);
        assert_eq!(read(&progress), records);
        let after = d.storage().load_player(uuid()).unwrap().unwrap();
        assert_eq!(after.stats, data.stats);
        assert_eq!(after.advancements, data.advancements);
    }
}

#[test]
fn a_failed_sidecar_upgrade_preserves_the_original_documents() {
    let d = Dirs::new("sidecar-migration-failure");
    let mut storage = d.storage();
    let stats = storage.stats_file(uuid());
    let progress = storage.advancement_file(uuid());
    fs::create_dir_all(stats.parent().unwrap()).unwrap();
    fs::create_dir_all(progress.parent().unwrap()).unwrap();
    let counters = r#"{"DataVersion":5016,"stats":{"minecraft:custom":{"minecraft:jump":7}}}"#;
    let records = r#"{"DataVersion":5022,"example:empty":{"done":false}}"#;
    fs::write(&stats, counters).unwrap();
    fs::write(&progress, records).unwrap();
    storage.set_failure_hook(Box::new(|at| {
        if at == Step::Rename {
            Err(io::Error::other("injected"))
        } else {
            Ok(())
        }
    }));
    let player = sample_player();
    assert!(storage.write_stats(uuid(), &player.stats).is_err());
    assert!(
        storage
            .write_advancements(uuid(), &player.advancements)
            .is_err()
    );
    assert_eq!(fs::read_to_string(&stats).unwrap(), counters);
    assert_eq!(fs::read_to_string(&progress).unwrap(), records);
}

#[test]
fn auxiliary_saved_data_migrates_5016_to_5022_keeps_unknown_keys_and_protects_corrupt() {
    use composter_world::scoreboard::{CustomBar, Objective, RenderType, Scoreboard};
    let d = Dirs::new("aux-legacy-protect");
    let mut s = d.storage();
    let mut world = sample_world();
    world.game_rules = Some(composter_world::gamerules::GameRules::default());
    let mut board = Scoreboard::default();
    board.objectives.push(Objective {
        name: "kills".into(),
        display_name: "Kills".into(),
        criteria: "dummy".into(),
        render: RenderType::Integer,
        auto_update: false,
    });
    world.scoreboard = Some(board);
    world.bossbars = Some(vec![CustomBar::new("example:bar", "Boss")]);
    s.save_world(&world).unwrap();

    let data_dir = d.root.join("world").join("data").join("minecraft");
    let aux_files = [
        "world_clocks.dat",
        "weather.dat",
        "scoreboard.dat",
        "custom_boss_events.dat",
        "game_rules.dat",
    ];
    for name in aux_files {
        let path = data_dir.join(name);
        let mut root = read_root(&path);
        root.insert("DataVersion", 5016i32);
        if let Some(Tag::Compound(inner)) = root.0.get_mut("data") {
            if name == "custom_boss_events.dat" {
                if let Some(Tag::Compound(bar)) = inner.0.get_mut("example:bar") {
                    bar.insert("mcs_unknown_marker", "keep_me");
                }
            } else {
                inner.insert("mcs_unknown_marker", "keep_me");
            }
        }
        fs::write(&path, encode_gz(&root).unwrap()).unwrap();
    }

    // Load succeeds without modifying files on disk, then explicit save upgrades to DATA_VERSION
    // while retaining unknown keys.
    let loaded = s.load_world().unwrap().unwrap();
    assert_eq!(loaded.time_of_day, world.time_of_day);
    for name in aux_files {
        let root = read_root(&data_dir.join(name));
        assert_eq!(root.get_i32("DataVersion"), Some(5016), "{name} unchanged on load");
    }
    s.save_world(&loaded).unwrap();
    for name in aux_files {
        let root = read_root(&data_dir.join(name));
        assert_eq!(root.get_i32("DataVersion"), Some(DATA_VERSION), "{name} upgraded on save");
        let inner = root.get("data").and_then(Tag::as_compound).unwrap();
        let kept = if name == "custom_boss_events.dat" {
            inner
                .get("example:bar")
                .and_then(Tag::as_compound)
                .and_then(|b| b.get_str("mcs_unknown_marker"))
        } else {
            inner.get_str("mcs_unknown_marker")
        };
        assert_eq!(kept, Some("keep_me"), "{name} keeps unknown key");
    }

    // Unsupported version (5015) and malformed `data` tag are rejected without overwriting.
    for name in aux_files {
        let path = data_dir.join(name);
        let orig = fs::read(&path).unwrap();

        let bad_ver = Compound::new()
            .with("DataVersion", 5015i32)
            .with("data", Compound::new());
        let bad_ver_bytes = encode_gz(&bad_ver).unwrap();
        fs::write(&path, &bad_ver_bytes).unwrap();
        assert!(s.load_world().is_err(), "{name} v5015 must fail load");
        assert!(s.save_world(&world).is_err(), "{name} v5015 must fail save");
        assert_eq!(fs::read(&path).unwrap(), bad_ver_bytes, "{name} v5015 preserved");

        let bad_data = Compound::new()
            .with("DataVersion", DATA_VERSION)
            .with("data", "not_a_compound");
        let bad_data_bytes = encode_gz(&bad_data).unwrap();
        fs::write(&path, &bad_data_bytes).unwrap();
        assert!(s.load_world().is_err(), "{name} malformed data must fail load");
        assert!(s.save_world(&world).is_err(), "{name} malformed data must fail save");
        assert_eq!(fs::read(&path).unwrap(), bad_data_bytes, "{name} malformed data preserved");

        fs::write(&path, &orig).unwrap();
    }
}

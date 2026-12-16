//! End-to-end tests: a real JVM, the real bridge, a real plugin jar, a recording `MockCore`.
//!
//! A JVM can be created only once per process, so everything that needs one runs as ordered
//! scenarios inside the single test `lifecycle`, on that test's thread (which plays the tick
//! thread). The test skips with a message when Java, the bridge or the test plugin are not
//! built, so `cargo test --workspace` stays green on a machine without them.

mod support;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::extension::{
    CommandSource, CoreApi, DamageCause, EntitySnapshot, Event, Extension, InteractAction,
    InventoryOp,
};
use composter_core::session::{
    ContainerKind, Edition, Enchantment, EntityKind, Face, GameMode, Hand, ItemMeta, ItemStack,
    PlayerProfile, Position, Rotation, Slot, Velocity,
};
use composter_world::{BlockPos, BlockState};
use support::{LogCapture, MockCore, player, repo_root};
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(30);
const ALICE: u128 = 1;
const BOB: u128 = 2;

/// What the `on_jvm_exit` callback of the fixture does (see the `exit_hook` scenario).
static EXIT_CALLS: AtomicUsize = AtomicUsize::new(0);
static EXIT_STALLS: AtomicBool = AtomicBool::new(false);

fn config(plugins_dir: PathBuf) -> BukkitConfig {
    let root = repo_root();
    BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins_dir,
    )
}

fn test_plugin_jar() -> PathBuf {
    repo_root().join("bridge/test-plugin/target/composter-test-plugin.jar")
}

/// Default state IDs of blocks by name, read from the committed resource.
fn block_id(name: &str) -> u32 {
    let table =
        std::fs::read_to_string(repo_root().join("bridge/src/main/resources/composter-blocks.tsv"))
            .unwrap();
    table
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (f[0] == name).then(|| f[3].parse().unwrap())
        })
        .next()
        .unwrap_or_else(|| panic!("no block {name}"))
}

struct Fixture {
    ext: BukkitExtension,
    core: MockCore,
    logs: LogCapture,
}

impl Fixture {
    fn event(&mut self, mut event: Event) -> Event {
        self.ext.on_event(&mut self.core, &mut event);
        event
    }

    fn tick(&mut self) {
        self.core.tick += 1;
        self.ext.on_tick(&mut self.core);
    }

    fn command(&mut self, source: CommandSource, line: &str) -> bool {
        match self.event(Event::Command {
            source,
            line: line.to_owned(),
            handled: false,
        }) {
            Event::Command { handled, .. } => handled,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn last_message(&self) -> String {
        self.core
            .messages
            .last()
            .map(|m| m.1.clone())
            .unwrap_or_default()
    }
}

type Scenario = fn(&mut Fixture);

#[test]
fn lifecycle() {
    let root = repo_root();
    let cfg = config(PathBuf::new());
    if let Err(error) = cfg.validate() {
        eprintln!("SKIPPED lifecycle: {error}");
        return;
    }
    if !test_plugin_jar().is_file() {
        eprintln!(
            "SKIPPED lifecycle: test plugin not built ({})",
            test_plugin_jar().display()
        );
        return;
    }
    let _ = root;

    let logs = LogCapture::install();
    let plugins =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("plugins-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&plugins);
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(test_plugin_jar(), plugins.join("composter-test-plugin.jar")).unwrap();

    // The embedded JVM resolves Bukkit server data against the process directory.
    std::env::set_current_dir(&plugins).unwrap();
    let mut host_config = config(plugins);
    // The bridge's exit hook waits at most this long for the host (default: 15 s).
    host_config
        .extra_jvm_args
        .push("-Dmcs.exit.wait.ms=500".into());
    host_config.on_jvm_exit = Some(Arc::new(|| {
        EXIT_CALLS.fetch_add(1, Ordering::SeqCst);
        if EXIT_STALLS.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(3));
        }
    }));
    let mut fx = Fixture {
        ext: BukkitExtension::new(host_config),
        core: MockCore::default(),
        logs,
    };
    fx.ext.on_start(&mut fx.core);
    assert!(
        fx.ext.is_running(),
        "host did not start; logs: {:#?}",
        fx.logs.snapshot()
    );

    let scenarios: &[(&str, Scenario)] = &[
        ("plugin enabled", plugin_enabled),
        ("commands synced on boot", commands_synced),
        ("login", login),
        ("join", join),
        ("chat", chat),
        ("chat format and recipients", chat_format_and_recipients),
        ("throwing handler", throwing_handler),
        ("move", movement),
        ("toggles and interact", toggles_and_interact),
        ("block break", block_break),
        ("block place", block_place),
        ("items and entities", items_and_entities),
        ("health damage death respawn", health_damage_death_respawn),
        ("food held slot and gamemode", food_held_gamemode),
        ("inventory and containers", inventory_and_containers),
        ("enchant event", enchant_event),
        ("gameplay events", gameplay_events),
        ("occurrences", occurrences),
        ("inventory drag", inventory_drag),
        (
            "bridge exception preserves outputs",
            bridge_exception_preserves_outputs,
        ),
        ("commands", commands),
        ("object identity", identity),
        ("registry constants", registry_constants),
        ("scheduler", scheduler),
        ("timer periods", periods),
        ("async task", async_task),
        ("thread-safe api off the primary thread", async_api),
        ("async scheduler starvation", async_starvation),
        ("jvm exit hook", exit_hook),
        ("core panic in an event", panic_in_event),
        ("core panic in a scheduler task", panic_in_task),
        ("quit", quit),
        ("shutdown", shutdown),
    ];
    let mut failures = Vec::new();
    for (name, scenario) in scenarios {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scenario(&mut fx)));
        match result {
            Ok(()) => eprintln!("scenario ok: {name}"),
            Err(panic) => {
                let text = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_default();
                failures.push(format!("{name}: {text}"));
            }
        }
    }
    if !failures.is_empty() {
        for line in fx.logs.snapshot() {
            eprintln!("[{}] {}", line.level, line.text);
        }
    }
    assert!(
        failures.is_empty(),
        "failed scenarios:\n{}",
        failures.join("\n")
    );
}

fn plugin_enabled(fx: &mut Fixture) {
    assert!(
        fx.logs
            .count_containing("TestPlugin enabled; greeting=Hello from config,")
            == 1,
        "enable log missing (config.yml not read?): {:#?}",
        fx.logs.snapshot()
    );
    assert!(fx.logs.count_containing("ServerLoadEvent STARTUP") == 1);
    assert!(fx.logs.count_containing("Enabling McsTestPlugin v1.0") >= 1);
}

fn commands_synced(fx: &mut Fixture) {
    assert!(
        fx.core.commands.iter().any(|c| c.name == "hello"),
        "expected plugin commands synced via setCommands, got {:?}",
        fx.core.commands
    );
}

fn login(fx: &mut Fixture) {
    let profile = PlayerProfile {
        uuid: Uuid::from_u128(ALICE),
        name: "Alice".to_owned(),
        edition: Edition::Java,
        properties: Vec::new(),
        skin: None,
        bedrock_skin: None,
        skin_parts: composter_core::session::ALL_SKIN_PARTS,
    };
    let Event::PlayerLogin { refuse, .. } = fx.event(Event::PlayerLogin {
        profile: profile.clone(),
        refuse: None,
    }) else {
        unreachable!()
    };
    assert_eq!(refuse, None);

    let Event::PlayerLogin { refuse, .. } = fx.event(Event::PlayerLogin {
        profile,
        refuse: Some("Maintenance".to_owned()),
    }) else {
        unreachable!()
    };
    assert_eq!(refuse.as_deref(), Some("Maintenance"));
}

fn toggles_and_interact(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    fx.event(Event::PlayerToggleSneak {
        player: alice,
        sneaking: true,
    });
    fx.event(Event::PlayerToggleSprint {
        player: alice,
        sprinting: true,
    });
    for (action, hand, pos, face) in [
        (
            InteractAction::LeftClickBlock,
            Hand::Main,
            Some(BlockPos { x: 1, y: 64, z: 2 }),
            Some(Face::Up),
        ),
        (
            InteractAction::RightClickBlock,
            Hand::Off,
            Some(BlockPos { x: 1, y: 64, z: 2 }),
            Some(Face::North),
        ),
        (InteractAction::LeftClickAir, Hand::Main, None, None),
        (InteractAction::RightClickAir, Hand::Off, None, None),
    ] {
        let Event::PlayerInteract { cancelled, .. } = fx.event(Event::PlayerInteract {
            player: alice,
            action,
            hand,
            pos,
            face,
            cancelled: false,
        }) else {
            unreachable!()
        };
        assert!(!cancelled);
    }
}

fn items_and_entities(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    let rich_stack = ItemStack {
        item: 1, // stone
        count: 3,
        damage: 0,
        meta: Some(Arc::new(ItemMeta {
            custom_name_component: None,
            custom_name: Some("§bMagic Stone".to_owned()),
            lore: vec!["First line".to_owned(), "Second line".to_owned()],
            enchantments: vec![Enchantment { id: 0, level: 2 }],
            stored_enchantments: Vec::new(),
            repair_cost: 0,
            unbreakable: true,
            container: None,
            disk_components: None,
        })),
    };

    let Event::ItemSpawn { cancelled, .. } = fx.event(Event::ItemSpawn {
        stack: rich_stack.clone(),
        position: Position {
            x: 1.0,
            y: 65.0,
            z: 2.0,
        },
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert!(!cancelled);

    let Event::PlayerDropItem { cancelled, .. } = fx.event(Event::PlayerDropItem {
        player: alice,
        stack: rich_stack.clone(),
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert!(!cancelled);

    // Put a real dropped item entity in MockCore so pickupItem reads entityState/entityUuid/entityStack.
    let entity_id = 777;
    fx.core.entities.push(EntitySnapshot {
        entity_id,
        uuid: Uuid::from_u128(7777),
        kind: EntityKind::Item {
            stack: ItemStack::new(1, 5),
        },
        position: Position {
            x: 1.0,
            y: 64.0,
            z: 2.0,
        },
        velocity: Velocity::default(),
        age: 10,
    });
    let Event::PlayerPickupItem { cancelled, .. } = fx.event(Event::PlayerPickupItem {
        player: alice,
        entity_id,
        stack: ItemStack::new(1, 2),
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert!(!cancelled);
    fx.core.entities.retain(|e| e.entity_id != entity_id);

    let Event::PlayerItemConsume { cancelled, .. } = fx.event(Event::PlayerItemConsume {
        player: alice,
        stack: rich_stack,
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert!(!cancelled);
}

fn health_damage_death_respawn(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    let bob = Uuid::from_u128(BOB);
    fx.core.players.push(player(BOB, "Bob"));

    for cause in [
        DamageCause::Fall,
        DamageCause::Void,
        DamageCause::Starvation,
        DamageCause::Drowning,
        DamageCause::Attack { attacker: bob },
        DamageCause::Kill,
        DamageCause::Custom,
    ] {
        let Event::PlayerDamage {
            amount, cancelled, ..
        } = fx.event(Event::PlayerDamage {
            player: alice,
            cause,
            amount: 4.5,
            cancelled: false,
        })
        else {
            unreachable!()
        };
        assert!(!cancelled);
        assert!((amount - 4.5).abs() < 1e-4, "amount was {amount}");
    }

    for keep_in in [false, true] {
        let Event::PlayerDeath {
            message,
            keep_inventory,
            ..
        } = fx.event(Event::PlayerDeath {
            player: alice,
            message: Some("Alice fell".to_owned()),
            keep_inventory: keep_in,
        })
        else {
            unreachable!()
        };
        assert_eq!(message.as_deref(), Some("Alice fell"));
        assert_eq!(keep_inventory, keep_in);
    }

    let spawn = Position {
        x: 10.5,
        y: 72.0,
        z: -4.5,
    };
    let Event::PlayerRespawn {
        position,
        dimension,
        ..
    } = fx.event(Event::PlayerRespawn {
        player: alice,
        position: spawn,
        dimension: composter_world::Dimension::Nether,
        bed_spawn: true,
        anchor_spawn: false,
    })
    else {
        unreachable!()
    };
    assert_eq!(position, spawn);
    assert_eq!(dimension, composter_world::Dimension::Nether);

    fx.core.players.retain(|p| p.profile.uuid != bob);
}

fn food_held_gamemode(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    let Event::FoodLevelChange {
        food, cancelled, ..
    } = fx.event(Event::FoodLevelChange {
        player: alice,
        food: 14,
        cancelled: false,
    })
    else {
        unreachable!()
    };
    assert!(!cancelled);
    assert_eq!(food, 14);

    let Event::PlayerHeldSlot { cancelled, .. } = fx.event(Event::PlayerHeldSlot {
        player: alice,
        from: 0,
        to: 3,
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert!(!cancelled);

    for mode in [
        GameMode::Survival,
        GameMode::Creative,
        GameMode::Adventure,
        GameMode::Spectator,
    ] {
        let Event::PlayerGameMode { cancelled, .. } = fx.event(Event::PlayerGameMode {
            player: alice,
            game_mode: mode,
            cancelled: false,
        }) else {
            unreachable!()
        };
        assert!(!cancelled);
    }
}

/// The world mechanic events cross the JNI boundary with their stacks, lists of stacks and numbers
/// intact (no plugin changes anything here, so every output must equal its input).
fn gameplay_events(fx: &mut Fixture) {
    use composter_core::extension::{BlockChangeKind, EntityRef};
    let alice = Uuid::from_u128(ALICE);
    let state = |name: &str| composter_data::blocks::default_state(name).expect("block");
    let hopper = BlockPos { x: 9, y: 64, z: 9 };
    let chest = BlockPos { x: 9, y: 65, z: 9 };
    fx.core.blocks.insert(hopper, state("minecraft:hopper"));
    fx.core.blocks.insert(chest, state("minecraft:chest"));
    fx.core.add_block_container(hopper, 1, "Hopper");
    fx.core.add_block_container(chest, 3, "Chest");
    let stick = ItemStack::new(composter_data::items::id("minecraft:stick").unwrap(), 1);

    let Event::BlockChange { cancelled, state: new_state, .. } = fx.event(Event::BlockChange {
        kind: BlockChangeKind::Spread,
        pos: BlockPos { x: 1, y: 64, z: 1 },
        state: state("minecraft:stone"),
        source: Some(BlockPos { x: 2, y: 64, z: 1 }),
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert!(!cancelled);
    assert_eq!(new_state, state("minecraft:stone"));

    let Event::EntityCombust { ticks, cancelled, .. } = fx.event(Event::EntityCombust {
        entity: EntityRef::Player(alice),
        ticks: 80,
        combuster: None,
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert_eq!((ticks, cancelled), (80, false));

    let Event::InventoryMoveItem { item, cancelled, .. } = fx.event(Event::InventoryMoveItem {
        source: chest,
        destination: hopper,
        initiator: hopper,
        item: stick.clone(),
        source_entity: None,
        destination_entity: None,
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert_eq!((item, cancelled), (stick.clone(), false));

    let Event::BlockDispense { item, cancelled, .. } = fx.event(Event::BlockDispense {
        pos: BlockPos { x: 3, y: 64, z: 3 },
        item: stick.clone(),
        facing: Face::North,
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert_eq!((item, cancelled), (stick.clone(), false));

    let Event::FurnaceSmelt { result, cancelled, .. } = fx.event(Event::FurnaceSmelt {
        pos: BlockPos { x: 3, y: 64, z: 3 },
        source: stick.clone(),
        result: ItemStack::new(2, 2),
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert_eq!((result, cancelled), (ItemStack::new(2, 2), false));

    let Event::FurnaceBurn { burn_ticks, cancelled, .. } = fx.event(Event::FurnaceBurn {
        pos: BlockPos { x: 3, y: 64, z: 3 },
        fuel: stick.clone(),
        burn_ticks: 1600,
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert_eq!((burn_ticks, cancelled), (1600, false));

    let Event::PlayerItemDamage { damage, cancelled, .. } = fx.event(Event::PlayerItemDamage {
        player: alice,
        item: stick.clone(),
        damage: 3,
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert_eq!((damage, cancelled), (3, false));

    // A list of stacks both ways: the grid is read, the result comes back.
    let Event::PrepareItemCraft { result, .. } = fx.event(Event::PrepareItemCraft {
        player: alice,
        grid: vec![Some(stick.clone()), None, None, Some(ItemStack::new(2, 4))],
        result: Some(ItemStack::new(3, 4)),
    }) else {
        unreachable!()
    };
    assert_eq!(result, Some(ItemStack::new(3, 4)));
}

/// `Event::Occurrence` through the real JVM: the bridge builds the Bukkit event, runs the listeners and
/// returns the (here unchanged) values; a kind it does not know is left alone.
fn occurrences(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    let occur = |fx: &mut Fixture, kind: &'static str, strs: Vec<String>, nums: Vec<f64>, stacks| {
        let Event::Occurrence { nums, stacks, cancelled, .. } = fx.event(Event::Occurrence {
            kind,
            strs,
            nums,
            stacks,
            cancelled: false,
        }) else {
            unreachable!()
        };
        (nums, stacks, cancelled)
    };
    let id = alice.to_string();
    let (nums, _, cancelled) = occur(
        fx,
        "stat_increment",
        vec![id.clone(), "minecraft:custom".into(), "minecraft:jump".into()],
        vec![4.0, 5.0],
        Vec::new(),
    );
    assert_eq!((nums, cancelled), (vec![4.0, 5.0], false));
    let (nums, _, cancelled) = occur(
        fx,
        "stat_increment",
        vec![id.clone(), "minecraft:mined".into(), "minecraft:stone".into()],
        vec![0.0, 1.0],
        Vec::new(),
    );
    assert_eq!((nums, cancelled), (vec![0.0, 1.0], false));
    let (nums, _, cancelled) = occur(fx, "air_change", vec![id.clone()], vec![250.0], Vec::new());
    assert_eq!((nums, cancelled), (vec![250.0], false));
    let (nums, _, cancelled) = occur(fx, "toggle_glide", vec![id.clone()], vec![1.0], Vec::new());
    assert_eq!((nums, cancelled), (vec![1.0], false));
    // The sixth round: swimming, furnace extraction and a berry harvest (the stacks come back).
    let (nums, _, cancelled) = occur(fx, "toggle_swim", vec![id.clone()], vec![1.0], Vec::new());
    assert_eq!((nums, cancelled), (vec![1.0], false));
    let (nums, _, _) = occur(
        fx,
        "furnace_extract",
        vec![id.clone(), "minecraft:iron_ingot".into()],
        vec![1.0, 2.0, 3.0, 4.0, 5.0],
        Vec::new(),
    );
    assert_eq!(nums, vec![1.0, 2.0, 3.0, 4.0, 5.0]);
    let berries = Some(ItemStack::new(composter_data::items::id("minecraft:sweet_berries").unwrap(), 2));
    let (_, stacks, cancelled) = occur(
        fx,
        "player_harvest_block",
        vec![id.clone()],
        vec![1.0, 2.0, 3.0, 0.0],
        vec![berries.clone()],
    );
    assert_eq!((stacks, cancelled), (vec![berries], false));
    let (_, _, cancelled) = occur(
        fx,
        "riptide",
        vec![id, "minecraft:trident".into()],
        vec![3.0],
        Vec::new(),
    );
    assert!(!cancelled);
    let stack = |name: &str, n: u8| Some(ItemStack::new(composter_data::items::id(name).unwrap(), n));
    let stacks = vec![stack("minecraft:emerald", 1), stack("minecraft:wheat", 20), None];
    let (nums, back, cancelled) = occur(
        fx,
        "villager_replenish_trade",
        Vec::new(),
        vec![7.0, 16.0, 1.0, 2.0, 0.05, 0.0, 999_999.0, 0.0],
        stacks.clone(),
    );
    // No such villager: the bridge builds nothing and leaves the occurrence alone.
    assert_eq!((nums.len(), cancelled), (8, false));
    assert_eq!(back, stacks);
}

/// A drag (quick craft) reaches the real plugin JVM as one `InventoryDragEvent`: its type, raw slots and cursor are
/// right, a veto cancels it and a replaced cursor comes back.
fn inventory_drag(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    let stack = |name: &str, n: u8| Some(ItemStack::new(composter_data::items::id(name).unwrap(), n));
    let drag = |fx: &mut Fixture, mode: f64, item: &str| {
        // Drag type, slot count, then (kind, index) of each slot: the inventory slots 10 and 11.
        let stacks = vec![stack(item, 10), stack(item, 4), stack(item, 3), stack(item, 3)];
        let Event::Occurrence { stacks, cancelled, .. } = fx.event(Event::Occurrence {
            kind: "inventory_drag",
            strs: vec![alice.to_string()],
            nums: vec![mode, 2.0, 1.0, 10.0, 1.0, 11.0],
            stacks,
            cancelled: false,
        }) else {
            unreachable!()
        };
        (stacks, cancelled)
    };
    let (stacks, cancelled) = drag(fx, 0.0, "minecraft:iron_ingot");
    assert!(!cancelled);
    assert_eq!(stacks[1], stack("minecraft:iron_ingot", 4), "an untouched cursor comes back");
    assert!(fx.logs.count_containing("DRAG EVEN slots=[10, 11] old=10 cursor=4") >= 1, "{:#?}", fx.logs.snapshot());
    let (_, cancelled) = drag(fx, 1.0, "minecraft:gold_ingot");
    assert!(cancelled, "the plugin denied the drag");
    assert!(fx.logs.count_containing("DRAG SINGLE slots=[10, 11] old=10 cursor=4") >= 1);
    let (stacks, cancelled) = drag(fx, 0.0, "minecraft:copper_ingot");
    assert!(!cancelled);
    assert_eq!(stacks[1], stack("minecraft:emerald", 3), "the plugin replaced the cursor");
}

fn enchant_event(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    let pos = BlockPos { x: 4, y: 64, z: 5 };
    let cid = fx.core.add_block_container(pos, 1, "Enchanting");
    fx.core.open_containers.insert(alice, cid);
    let item = ItemStack::new(1, 1);
    assert!(fx.core.set_container_slot(cid, 0, Some(item.clone())));
    let option = composter_core::session::EnchantOption { cost: 10, enchantment: 0, level: 1 };
    fx.core.enchanting.insert(cid, (123, [option; 3]));
    let Event::PrepareItemEnchant { offers, cancelled, .. } = fx.event(Event::PrepareItemEnchant {
        player: alice, pos, seed: 123, item: item.clone(), bookshelves: 15,
        offers: [option; 3], cancelled: true,
    }) else { unreachable!() };
    assert!(!cancelled);
    assert_eq!(offers[0].cost, 23);
    assert_eq!(offers[0].level, 3);
    let Event::EnchantItem { enchantments, offer_cost, cancelled, .. } = fx.event(Event::EnchantItem {
        player: alice, pos, item, button: 0, hint: 0, hint_level: 1,
        level_cost: 1, offer_cost: 5,
        enchantments: vec![Enchantment { id: 0, level: 1 }], cancelled: false,
    }) else { unreachable!() };
    assert!(!cancelled);
    assert_eq!(offer_cost, 37);
    assert_eq!(fx.core.enchanting[&cid].1[0].cost, 19);
    assert_eq!(enchantments, vec![Enchantment { id: 0, level: 2 }]);
    let Event::PrepareAnvil { result, cost, repair_count, maximum_cost, .. } = fx.event(Event::PrepareAnvil {
        player: alice, first: Some(ItemStack::new(1, 1)), second: None,
        rename: Some("JNI-test".into()), result: None, cost: 1, repair_count: 0, maximum_cost: 40,
    }) else { unreachable!() };
    assert_eq!(result, Some(ItemStack::new(1, 1)));
    assert_eq!(cost, 9);
    assert_eq!(repair_count, 2);
    assert_eq!(maximum_cost, 50);
    let Event::PrepareAnvil { cost, .. } = fx.event(Event::PrepareAnvil {
        player: alice, first: Some(ItemStack::new(1, 1)), second: None,
        rename: Some("JNI-negative".into()), result: Some(ItemStack::new(1, 1)),
        cost: 1, repair_count: 0, maximum_cost: 40,
    }) else { unreachable!() };
    assert_eq!(cost, -1);
    fx.core.enchanting.remove(&cid);
    fx.core.anvils.insert(cid, (Some("Live".into()), 1, 0, 40));
    let _ = fx.event(Event::EnchantItem {
        player: alice, pos: BlockPos { x: 6, ..pos }, item: ItemStack::new(1, 1), button: 0,
        hint: 0, hint_level: 1, level_cost: 1, offer_cost: 5,
        enchantments: vec![Enchantment { id: 0, level: 1 }], cancelled: false,
    });
    assert_eq!(fx.core.anvils[&cid], (Some("Live".into()), 11, 3, 60));
    fx.core.open_containers.remove(&alice);
}

fn inventory_and_containers(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    let chest_pos = BlockPos { x: 5, y: 64, z: 5 };
    fx.core
        .blocks
        .insert(chest_pos, BlockState(block_id("chest")));
    let cid = fx.core.add_block_container(chest_pos, 3, "Chest");
    fx.core.open_containers.insert(alice, cid);
    fx.core
        .inventories
        .entry(alice)
        .or_insert_with(|| vec![None; 41])[0] = Some(ItemStack::new(1, 16));

    // Open generic block container
    let Event::ContainerOpen { cancelled, .. } = fx.event(Event::ContainerOpen {
        player: alice,
        kind: ContainerKind::Generic { rows: 3 },
        pos: chest_pos,
        entity: None,
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert!(!cancelled);

    // Exercise all 5 InventoryOp variants
    for op in [
        InventoryOp::Move {
            from: Slot::Inventory(0),
            to: Slot::Cursor,
            count: 8,
        },
        InventoryOp::Swap {
            a: Slot::Inventory(0),
            b: Slot::Inventory(40),
        },
        InventoryOp::Drop {
            from: Slot::Inventory(0),
            count: 1,
        },
        InventoryOp::Craft {
            times: 1,
            to: Some(Slot::Cursor),
            result: ItemStack::new(1, 4),
        },
        InventoryOp::CreativeSet {
            slot: Slot::Inventory(1),
            item: Some(ItemStack::new(1, 64)),
        },
        InventoryOp::CreativeSet {
            slot: Slot::Inventory(1),
            item: None,
        },
    ] {
        let Event::InventoryAction { cancelled, .. } = fx.event(Event::InventoryAction {
            player: alice,
            op,
            cancelled: false,
        }) else {
            unreachable!()
        };
        assert!(!cancelled);
    }

    // Close generic container
    fx.event(Event::ContainerClose {
        player: alice,
        container: Some(cid),
    });
    fx.core.open_containers.remove(&alice);

    // Open and close crafting table
    let table_pos = BlockPos { x: 6, y: 64, z: 5 };
    let Event::ContainerOpen { cancelled, .. } = fx.event(Event::ContainerOpen {
        player: alice,
        kind: ContainerKind::CraftingTable,
        pos: table_pos,
        entity: None,
        cancelled: false,
    }) else {
        unreachable!()
    };
    assert!(!cancelled);
    fx.event(Event::ContainerClose {
        player: alice,
        container: None,
    });
    assert_eq!(
        fx.logs.count_containing("Error while dispatching"),
        0,
        "unexpected bridge dispatch errors: {:#?}",
        fx.logs.snapshot()
    );
}

fn join(fx: &mut Fixture) {
    fx.core.players.push(player(ALICE, "Alice"));
    let event = fx.event(Event::PlayerJoin {
        player: Uuid::from_u128(ALICE),
        message: Some("Alice joined the game".into()),
    });
    let Event::PlayerJoin { message, .. } = event else {
        unreachable!()
    };
    assert_eq!(message.as_deref(), Some("\u{a7}eAlice joined (test)"));
}

fn say(fx: &mut Fixture, who: u128, text: &str) -> (String, bool) {
    match fx.event(Event::PlayerChat {
        player: Uuid::from_u128(who),
        message: text.to_owned(),
        cancelled: false,
    }) {
        Event::PlayerChat {
            message, cancelled, ..
        } => (message, cancelled),
        other => panic!("unexpected {other:?}"),
    }
}

/// The lines sent to players since the last `clear`, sorted (recipient order is unspecified).
fn delivered(fx: &Fixture) -> Vec<(Uuid, String)> {
    let mut lines = fx.core.messages.clone();
    lines.sort();
    lines
}

fn chat(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    fx.core.messages.clear();
    // The bridge delivers the line itself and reports the event as cancelled, so the core does
    // not broadcast it a second time; the default line is the core's own `<name> message`.
    let (message, cancelled) = say(fx, ALICE, "hello world");
    assert_eq!((message.as_str(), cancelled), ("[T] hello world", true));
    assert_eq!(
        delivered(fx),
        [(alice, "<Alice> [T] hello world".to_owned())]
    );
    assert!(fx.logs.count_containing("<Alice> [T] hello world") >= 1);
    // A plugin-cancelled message is delivered to nobody.
    fx.core.messages.clear();
    let (_, cancelled) = say(fx, ALICE, "this is blocked text");
    assert!(cancelled);
    assert!(fx.core.messages.is_empty());
}

fn chat_format_and_recipients(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    let bob = Uuid::from_u128(BOB);
    fx.core.players.push(player(BOB, "Bob"));
    fx.core.messages.clear();
    // Default: everybody online gets the same line.
    say(fx, ALICE, "hi");
    let line = "<Alice> [T] hi".to_owned();
    assert_eq!(delivered(fx), [(alice, line.clone()), (bob, line)]);
    // A plugin that calls `setFormat`.
    fx.core.messages.clear();
    let (message, cancelled) = say(fx, ALICE, "fmt");
    assert_eq!((message.as_str(), cancelled), ("fmt", true));
    let line = "[F] Alice said: fmt".to_owned();
    assert_eq!(delivered(fx), [(alice, line.clone()), (bob, line.clone())]);
    assert!(
        fx.logs.count_containing(&line) >= 1,
        "logged to the console"
    );
    // A plugin that removes a recipient.
    fx.core.messages.clear();
    say(fx, ALICE, "hide");
    assert_eq!(delivered(fx), [(alice, "<Alice> hide".to_owned())]);
    fx.core.players.retain(|p| p.profile.uuid != bob);
}

fn throwing_handler(fx: &mut Fixture) {
    let before = fx.logs.count_containing("boom: handler failure");
    fx.core.messages.clear();
    let (message, cancelled) = say(fx, ALICE, "explode");
    // The handler died before touching the event; Bukkit goes on with the event as it was, so
    // the original text is delivered (by the bridge, hence "cancelled" towards the core).
    assert_eq!((message.as_str(), cancelled), ("explode", true));
    assert_eq!(
        delivered(fx),
        [(Uuid::from_u128(ALICE), "<Alice> explode".to_owned())]
    );
    assert!(
        fx.logs.count_containing("boom: handler failure") > before,
        "exception was not logged"
    );
    assert!(
        fx.logs
            .count_containing("Could not pass event AsyncPlayerChatEvent to McsTestPlugin v1.0")
            >= 1
    );
    // The server carries on.
    let (message, _) = say(fx, ALICE, "still alive");
    assert_eq!(message, "[T] still alive");
}

fn bridge_exception_preserves_outputs(fx: &mut Fixture) {
    let before = fx.logs.count_containing("Error while dispatching");
    let unknown = Uuid::from_u128(0xdead_beef);
    let Event::BlockBreak {
        drop_items,
        cancelled,
        ..
    } = fx.event(Event::BlockBreak {
        player: unknown,
        pos: BlockPos::new(0, 64, 0),
        state: BlockState(block_id("stone")),
        drop_items: true,
        exp: 0,
        cancelled: false,
    })
    else {
        unreachable!()
    };
    assert!(!cancelled);
    assert!(
        drop_items,
        "drop_items must be preserved on bridge exception"
    );

    let Event::PlayerDeath {
        message,
        keep_inventory,
        ..
    } = fx.event(Event::PlayerDeath {
        player: unknown,
        message: Some("fell".to_owned()),
        keep_inventory: true,
    })
    else {
        unreachable!()
    };
    assert_eq!(message.as_deref(), Some("fell"));
    assert!(
        keep_inventory,
        "keep_inventory must be preserved on bridge exception"
    );
    assert_eq!(
        fx.logs.count_containing("Error while dispatching"),
        before + 2
    );
}

fn movement(fx: &mut Fixture) {
    let id = Uuid::from_u128(ALICE);
    let from = (
        Position {
            x: 1.0,
            y: 64.0,
            z: 2.0,
        },
        Rotation {
            yaw: 90.0,
            pitch: 10.0,
        },
    );
    let mv = |fx: &mut Fixture, x: f64, z: f64| {
        let to = (
            Position { x, y: 64.0, z },
            Rotation {
                yaw: 45.0,
                pitch: 5.0,
            },
        );
        fx.event(Event::PlayerMove {
            player: id,
            from,
            to,
            cancelled: false,
        })
    };
    let Event::PlayerMove { to, cancelled, .. } = mv(fx, 150.0, 2.0) else {
        unreachable!()
    };
    assert!(
        cancelled,
        "move into the forbidden region must be cancelled"
    );
    assert_eq!(to.0.x, 150.0);

    let Event::PlayerMove { to, cancelled, .. } = mv(fx, 5.0, -200.0) else {
        unreachable!()
    };
    assert!(!cancelled);
    assert_eq!(
        to.0,
        Position {
            x: 0.5,
            y: 65.0,
            z: 0.5
        }
    );
    assert_eq!(
        to.1,
        Rotation {
            yaw: 45.0,
            pitch: 5.0
        }
    );

    let Event::PlayerMove { to, cancelled, .. } = mv(fx, 5.0, 6.0) else {
        unreachable!()
    };
    assert!(!cancelled);
    assert_eq!(
        to.0,
        Position {
            x: 5.0,
            y: 64.0,
            z: 6.0
        }
    );
}

fn block_break(fx: &mut Fixture) {
    let id = Uuid::from_u128(ALICE);
    let pos = BlockPos { x: 1, y: 0, z: 1 };
    let brk = |fx: &mut Fixture, state: BlockState, drop_items: bool| {
        let Event::BlockBreak {
            cancelled,
            drop_items,
            ..
        } = fx.event(Event::BlockBreak {
            player: id,
            pos,
            state,
            drop_items,
            exp: 0,
            cancelled: false,
        })
        else {
            unreachable!()
        };
        (cancelled, drop_items)
    };
    assert!(
        brk(fx, BlockState(block_id("bedrock")), true).0,
        "bedrock must be unbreakable"
    );
    assert_eq!(brk(fx, BlockState(block_id("stone")), true), (false, true));
    assert_eq!(
        brk(fx, BlockState(block_id("stone")), false),
        (false, false)
    );
}

fn block_place(fx: &mut Fixture) {
    let id = Uuid::from_u128(ALICE);
    let pos = BlockPos { x: 2, y: 70, z: 2 };
    let place = |fx: &mut Fixture, name: &str| {
        let initial = BlockState(block_id(name));
        let Event::BlockPlace {
            state, cancelled, ..
        } = fx.event(Event::BlockPlace {
            player: id,
            pos,
            state: initial,
            replaced: BlockState::AIR,
            hand: Hand::Main,
            others: Vec::new(),
            cancelled: false,
        })
        else {
            unreachable!()
        };
        assert_eq!(state, initial);
        cancelled
    };
    assert!(
        place(fx, "tnt"),
        "TNT placement must be cancelled (block reports its new type)"
    );
    assert!(!place(fx, "dirt"));
}

fn commands(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    let permitted = |fx: &Fixture, label: &str| {
        fx.core.allowed_commands[&alice]
            .iter()
            .any(|name| name == label)
    };
    let complete = |fx: &mut Fixture, line: &str| {
        let Event::CommandSuggestions { suggestions, .. } = fx.event(Event::CommandSuggestions {
            player: alice,
            line: line.to_owned(),
            suggestions: Vec::new(),
        }) else {
            unreachable!()
        };
        suggestions
    };
    assert!(permitted(fx, "hello"));
    assert!(permitted(fx, "greet"));
    assert_eq!(complete(fx, "greet Ali"), ["Alice"]);
    assert!(!permitted(fx, "adminhello"));
    assert!(complete(fx, "adminhello ").is_empty());
    fx.core.set_op(alice, "Alice", true);
    fx.tick();
    assert!(permitted(fx, "adminhello"));
    assert_eq!(complete(fx, "adminhello "), ["admin-result"]);
    fx.core.set_op(alice, "Alice", false);
    fx.tick();
    assert!(!permitted(fx, "adminhello"));
    assert!(fx.command(CommandSource::Console, "adminhello true"));
    // A permission attachment must refresh the next tick, between the periodic scans.
    if (fx.core.tick + 1).is_multiple_of(20) {
        fx.core.tick += 1;
    }
    fx.tick();
    assert!(permitted(fx, "adminhello"));
    assert!(fx.command(CommandSource::Console, "adminhello false"));
    if (fx.core.tick + 1).is_multiple_of(20) {
        fx.core.tick += 1;
    }
    fx.tick();
    assert!(!permitted(fx, "adminhello"));

    // Player: reply goes to the core as a message to that player.
    assert!(fx.command(CommandSource::Player(alice), "hello"));
    assert_eq!(fx.last_message(), "Hello from config, Alice");
    // Console: reply goes to the server log.
    assert!(fx.command(CommandSource::Console, "hello"));
    assert!(fx.logs.count_containing("Hello from config, CONSOLE") >= 1);
    // Unknown command: not handled.
    assert!(!fx.command(CommandSource::Player(alice), "definitely-not-a-command"));
    assert!(!fx.command(CommandSource::Console, "definitely-not-a-command"));
    // Block change + teleport through the API.
    assert!(fx.command(CommandSource::Player(alice), "setstone 3 70 4"));
    assert_eq!(
        fx.core.set_blocks.last(),
        Some(&(
            BlockPos { x: 3, y: 70, z: 4 },
            BlockState(block_id("stone"))
        ))
    );
    let (who, pos, _) = *fx.core.teleports.last().expect("teleport recorded");
    assert_eq!(
        (who, pos),
        (
            alice,
            Position {
                x: 3.5,
                y: 71.0,
                z: 4.5
            }
        )
    );
    // Console variant of a player-only command.
    assert!(fx.command(CommandSource::Console, "setstone 0 0 0"));
    assert!(fx.logs.count_containing("players only") >= 1);
    // A wrong argument count prints usage but the command exists.
    assert!(fx.command(CommandSource::Player(alice), "setstone 1"));
}

fn identity(fx: &mut Fixture) {
    assert!(fx.command(CommandSource::Player(Uuid::from_u128(ALICE)), "identity"));
    assert_eq!(fx.last_message(), "identity ok");
}

fn registry_constants(fx: &mut Fixture) {
    assert!(fx.command(CommandSource::Player(Uuid::from_u128(ALICE)), "registry"));
    assert_eq!(
        fx.last_message(),
        "registry minecraft:entity.arrow.hit minecraft:plains minecraft:max_health minecraft:stone minecraft:player RED"
    );
}

fn scheduler(fx: &mut Fixture) {
    let before = fx
        .core
        .broadcasts
        .iter()
        .filter(|b| b.starts_with("[test] repeat"))
        .count();
    for _ in 0..6 {
        fx.tick();
    }
    let repeats: Vec<&String> = fx
        .core
        .broadcasts
        .iter()
        .filter(|b| b.starts_with("[test] repeat"))
        .collect();
    assert_eq!(
        repeats.len() - before,
        3,
        "a task with period 2 runs 3 times in 6 ticks: {repeats:?}"
    );
    assert!(fx.command(CommandSource::Player(Uuid::from_u128(ALICE)), "status"));
    assert!(
        fx.last_message()
            .contains(&format!("repeats={}", before + 3)),
        "{}",
        fx.last_message()
    );
    assert!(fx.last_message().contains("players=1"));
}

fn periods(fx: &mut Fixture) {
    let alice = CommandSource::Player(Uuid::from_u128(ALICE));
    // CraftBukkit: runTaskTimer with period 0 repeats every tick, a negative period runs once.
    assert!(fx.command(alice, "periods start"));
    for _ in 0..5 {
        fx.tick();
    }
    assert!(fx.command(alice, "periods"));
    assert_eq!(fx.last_message(), "periods zero=5 negative=1");
    assert!(fx.command(alice, "periods stop"));
    for _ in 0..2 {
        fx.tick();
    }
    assert!(fx.command(alice, "periods"));
    assert_eq!(fx.last_message(), "periods zero=5 negative=1");
}

fn async_task(fx: &mut Fixture) {
    let needle = "ASYNC core access refused on worker: IllegalStateException";
    assert!(
        fx.logs.wait_for(needle, WAIT),
        "async task did not report a refused core access: {:#?}",
        fx.logs.snapshot()
    );
    assert_eq!(fx.logs.count_containing("unexpectedly worked"), 0);
}

fn async_api(fx: &mut Fixture) {
    let alice = Uuid::from_u128(ALICE);
    fx.core.messages.clear();
    assert!(fx.command(CommandSource::Player(alice), "asyncapi"));
    assert!(
        fx.logs.wait_for("ASYNC api ok", WAIT),
        "async task did not finish: {:#?}",
        fx.logs.snapshot()
    );
    let line = fx
        .logs
        .snapshot()
        .into_iter()
        .find(|l| l.text.contains("ASYNC api ok"))
        .unwrap()
        .text;
    assert!(
        line.contains(
            "primary=false online=1 same=true isOnline=true name=Alice uuid=true broadcastRefused=true"
        ),
        "{line}"
    );
    // Messages sent off the primary thread are queued, not delivered immediately ...
    assert!(fx.core.messages.is_empty());
    assert_eq!(fx.logs.count_containing("ASYNC console message"), 0);
    // ... and reach the core on the next tick.
    fx.tick();
    assert_eq!(fx.core.messages, [(alice, "async hello".to_owned())]);
    assert_eq!(fx.logs.count_containing("ASYNC console message"), 1);
}

fn async_starvation(fx: &mut Fixture) {
    assert!(fx.command(CommandSource::Console, "starve"));
    // Six blockers occupy six threads; the probe, queued behind them, must still run.
    let ran = fx
        .logs
        .wait_for("STARVE probe ran", Duration::from_secs(10));
    let blockers = fx.logs.count_containing("STARVE blocker");
    assert!(fx.command(CommandSource::Console, "starve-release"));
    assert!(ran, "an async task starved behind long-running ones");
    assert!(blockers >= 1);
    let probe = fx
        .logs
        .snapshot()
        .into_iter()
        .find(|l| l.text.contains("STARVE probe ran"))
        .unwrap()
        .text;
    assert!(probe.contains("on Craft Scheduler Thread - "), "{probe}");
}

fn exit_hook(fx: &mut Fixture) {
    let alice = CommandSource::Player(Uuid::from_u128(ALICE));
    let elapsed_ms = |fx: &Fixture, nth: usize| -> u64 {
        assert!(
            wait_for_count(fx, "EXITHOOK returned after", nth),
            "hook did not return: {:#?}",
            fx.logs.snapshot()
        );
        let line = fx
            .logs
            .snapshot()
            .into_iter()
            .filter(|l| l.text.contains("EXITHOOK returned after"))
            .nth(nth - 1)
            .unwrap()
            .text;
        let tail = line.split("returned after ").nth(1).unwrap();
        tail.split(' ').next().unwrap().parse().unwrap()
    };
    // A host that finishes quickly: the callback ran once and the hook returned promptly.
    assert!(fx.command(alice, "exithook"));
    let fast = elapsed_ms(fx, 1);
    assert_eq!(EXIT_CALLS.load(Ordering::SeqCst), 1);
    assert!(fast < 400, "hook took {fast} ms");
    // A host that does not finish: the hook gives up after the bound (500 ms here), not 3 s.
    EXIT_STALLS.store(true, Ordering::SeqCst);
    assert!(fx.command(alice, "exithook"));
    let slow = elapsed_ms(fx, 2);
    EXIT_STALLS.store(false, Ordering::SeqCst);
    assert_eq!(EXIT_CALLS.load(Ordering::SeqCst), 2);
    assert!((450..2500).contains(&slow), "hook took {slow} ms");
}

fn wait_for_count(fx: &Fixture, needle: &str, count: usize) -> bool {
    let deadline = std::time::Instant::now() + WAIT;
    while fx.logs.count_containing(needle) < count {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_default()
}

fn panic_in_event(fx: &mut Fixture) {
    fx.core.players.push(player(BOB, "Bob"));
    // The plugin's handler catches Throwable around the failing core call.
    let outcome = catch_unwind(AssertUnwindSafe(|| say(fx, BOB, "panic-event")));
    let payload = outcome.expect_err("the core's panic must surface at the extension call");
    assert_eq!(panic_text(payload.as_ref()), "mock core panic");
    // Java did see (and swallow) an error, and every later core call in that call was refused.
    assert_eq!(
        fx.logs
            .count_containing("PANIC swallowed in event: HostPanic"),
        1
    );
    assert_eq!(
        fx.logs
            .count_containing("PANIC event: follow-up refused with HostPanic"),
        1
    );
    assert_eq!(
        fx.logs
            .count_containing("PANIC event: follow-up call worked"),
        0
    );
    // The poison does not leak into the next call (a real core would have disabled us by now).
    let (message, _) = say(fx, ALICE, "after the panic");
    assert_eq!(message, "[T] after the panic");
    fx.core
        .players
        .retain(|p| p.profile.uuid != Uuid::from_u128(BOB));
}

fn panic_in_task(fx: &mut Fixture) {
    fx.core.players.push(player(BOB, "Bob"));
    // The event only schedules a sync task; the panic happens on the next tick.
    say(fx, BOB, "panic-task");
    let outcome = catch_unwind(AssertUnwindSafe(|| fx.tick()));
    let payload = outcome.expect_err("the core's panic must surface at on_tick");
    assert_eq!(panic_text(payload.as_ref()), "mock core panic");
    assert_eq!(
        fx.logs
            .count_containing("PANIC swallowed in task: HostPanic"),
        1
    );
    assert_eq!(
        fx.logs
            .count_containing("PANIC task: follow-up refused with HostPanic"),
        1
    );
    fx.tick(); // clean again
    fx.core
        .players
        .retain(|p| p.profile.uuid != Uuid::from_u128(BOB));
}

fn quit(fx: &mut Fixture) {
    let Event::PlayerQuit { message, .. } = fx.event(Event::PlayerQuit {
        player: Uuid::from_u128(ALICE),
        message: Some("Alice left the game".into()),
    }) else {
        unreachable!()
    };
    assert_eq!(message.as_deref(), Some("Alice left (test)"));
}

fn shutdown(fx: &mut Fixture) {
    assert_eq!(fx.logs.count_containing("TestPlugin disabled"), 0);
    fx.ext.on_shutdown(&mut fx.core);
    assert_eq!(fx.logs.count_containing("TestPlugin disabled"), 1);
    // After shutdown the bridge no longer schedules anything.
    let broadcasts = fx.core.broadcasts.len();
    for _ in 0..4 {
        fx.tick();
    }
    assert_eq!(fx.core.broadcasts.len(), broadcasts);
}

// -- tests that never start a JVM ---------------------------------------------------------------

#[test]
fn missing_java_disables_the_host_without_panicking() {
    let mut cfg = config(PathBuf::from("does-not-matter"));
    cfg.java_home = PathBuf::from("definitely/not/a/jdk");
    assert!(matches!(
        cfg.validate(),
        Err(composter_bukkit::BukkitError::JavaMissing(_))
    ));
    let mut ext = BukkitExtension::new(cfg);
    let mut core = MockCore::default();
    ext.on_start(&mut core);
    assert!(!ext.is_running());
    // Everything else is a no-op.
    ext.on_tick(&mut core);
    let mut event = Event::PlayerChat {
        player: Uuid::from_u128(1),
        message: "x".into(),
        cancelled: false,
    };
    ext.on_event(&mut core, &mut event);
    ext.on_shutdown(&mut core);
    assert!(core.broadcasts.is_empty());
}

#[test]
fn missing_bridge_jar_is_reported() {
    let mut cfg = config(PathBuf::from("x"));
    cfg.bridge_jar = PathBuf::from("no/such/composter-bridge.jar");
    let java_present = cfg.jvm_library().is_file();
    match cfg.validate() {
        Err(composter_bukkit::BukkitError::BridgeJarMissing(_)) => assert!(java_present),
        Err(composter_bukkit::BukkitError::JavaMissing(_)) => assert!(!java_present),
        other => panic!("unexpected {other:?}"),
    }
}

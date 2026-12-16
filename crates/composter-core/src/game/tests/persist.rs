//! Players, world data and operators across sessions and restarts.

use std::time::Duration;

use composter_world::persist::{MAX_AIR_SUPPLY, MIN_AIR_SUPPLY};

use super::*;
use crate::session::{Enchantment, ItemMeta, JoinInfo, MAX_FOOD, MAX_HEALTH};

fn pconfig(mode: GameMode, autosave_ticks: u32) -> CoreConfig {
    CoreConfig {
        default_game_mode: mode,
        autosave_ticks,
        ..config(4, 4)
    }
}

fn pgame(state: &MemState, mode: GameMode, autosave_ticks: u32) -> Game {
    game_with(
        pconfig(mode, autosave_ticks),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state.clone()),
    )
}

fn join_info(updates: &[ViewUpdate]) -> JoinInfo {
    match updates.first() {
        Some(ViewUpdate::Join(info)) => info.clone(),
        other => panic!("first update is not Join: {other:?}"),
    }
}

fn health(updates: &[ViewUpdate]) -> (f32, u8, f32) {
    updates
        .iter()
        .find_map(|u| match u {
            ViewUpdate::Health {
                health,
                food,
                saturation,
            } => Some((*health, *food, *saturation)),
            _ => None,
        })
        .expect("health sent")
}

fn held(updates: &[ViewUpdate]) -> u8 {
    updates
        .iter()
        .find_map(|u| match u {
            ViewUpdate::HeldSlot(s) => Some(*s),
            _ => None,
        })
        .expect("held slot sent")
}

fn stored(state: &MemState, uuid: Uuid) -> Option<PlayerData> {
    state.inner.lock().unwrap().players.get(&uuid).cloned()
}

fn saves_of(state: &MemState, uuid: Uuid) -> usize {
    state
        .inner
        .lock()
        .unwrap()
        .player_saves
        .iter()
        .filter(|u| **u == uuid)
        .count()
}

/// Waits until every state job queued so far (player, world and operator saves, which
/// report nothing back) is done: the I/O thread works state jobs in order, so the answer of
/// a later state job proves it.
fn sync_state(g: &mut Game) {
    g.chunks.expect_result();
    g.chunks.io.load_ops();
    assert!(g.chunks.wait_idle());
    g.apply_results();
}

fn pos(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

/// A stack with damage, a name, lore and an enchantment.
fn fancy_sword() -> ItemStack {
    let mut s = stack("minecraft:diamond_sword", 1);
    s.damage = 17;
    s.meta = Some(Arc::new(ItemMeta {
        custom_name_component: None,
        custom_name: Some("Biter".into()),
        lore: vec!["old".into()],
        enchantments: vec![Enchantment {
            id: composter_data::enchantments::id("minecraft:sharpness").unwrap() as u16,
            level: 3,
        }],
        stored_enchantments: Vec::new(),
        repair_cost: 0,
        unbreakable: false,
        container: None,
        disk_components: None,
    }));
    s
}

/// What every one of the 41 slots holds in the round-trip tests.
fn full_inventory() -> Vec<ItemStack> {
    (0..INVENTORY_SLOTS)
        .map(|slot| match slot {
            1 => fancy_sword(),
            36 => stack("minecraft:iron_boots", 1),
            37 => stack("minecraft:iron_leggings", 1),
            38 => stack("minecraft:iron_chestplate", 1),
            39 => stack("minecraft:iron_helmet", 1),
            40 => stack("minecraft:shield", 1),
            n => stack("minecraft:stone", n + 1),
        })
        .collect()
}

/// Gives the player a full inventory and a distinctive state.
fn customise(g: &mut Game, c: &Client) {
    c.send(ClientAction::Move {
        position: Some(pos(5.5, -60.0, 3.5)),
        rotation: Some(Rotation {
            yaw: 90.0,
            pitch: 10.0,
        }),
        on_ground: true,
    });
    c.send(ClientAction::SetHeldSlot(4));
    step(g);
    for (slot, item) in full_inventory().into_iter().enumerate() {
        give(g, c, Slot::Inventory(slot as u8), Some(item));
    }
    let p = player_mut(g, c);
    p.game_mode = GameMode::Creative;
    p.health = 13.5;
    p.food = 7;
    p.saturation = 2.5;
}

fn assert_customised(data: &PlayerData) {
    assert_eq!(data.position, pos(5.5, -60.0, 3.5));
    assert_eq!(
        data.rotation,
        Rotation {
            yaw: 90.0,
            pitch: 10.0
        }
    );
    assert_eq!(data.game_mode, GameMode::Creative);
    assert_eq!((data.health, data.food, data.saturation), (13.5, 7, 2.5));
    assert_eq!(data.held_slot, 4);
    let mut inventory = data.inventory.clone();
    inventory.sort_by_key(|(slot, _)| *slot);
    let expected: Vec<(u8, ItemStack)> = full_inventory()
        .into_iter()
        .enumerate()
        .map(|(slot, item)| (slot as u8, item))
        .collect();
    assert_eq!(inventory, expected);
}

/// Checks what a rejoining customised player is told.
fn assert_restored(updates: &[ViewUpdate]) {
    let info = join_info(updates);
    assert_eq!(info.position, pos(5.5, -60.0, 3.5));
    assert_eq!(
        info.rotation,
        Rotation {
            yaw: 90.0,
            pitch: 10.0
        }
    );
    assert_eq!(info.game_mode, GameMode::Creative);
    assert_eq!(health(updates), (13.5, 7, 2.5));
    assert_eq!(held(updates), 4);
    let mut slots = set_slots(updates);
    slots.sort_by_key(|(slot, _)| match slot {
        Slot::Inventory(n) => *n,
        _ => u8::MAX,
    });
    let expected: Vec<(Slot, Option<ItemStack>)> = full_inventory()
        .into_iter()
        .enumerate()
        .map(|(slot, item)| (Slot::Inventory(slot as u8), Some(item)))
        .collect();
    assert_eq!(slots, expected);
}

// ---- round trip ----

#[test]
fn a_player_is_saved_at_quit_and_restored_at_the_next_join() {
    let state = MemState::default();
    let mut g = pgame(&state, GameMode::Survival, 0);
    let uuid = fresh_uuid();
    let a = loaded_as(&mut g, "alice", uuid, 2);
    customise(&mut g, &a);
    a.send(ClientAction::Disconnected);
    step(&mut g);
    sync_state(&mut g);
    assert_eq!(saves_of(&state, uuid), 1);
    assert_customised(&stored(&state, uuid).unwrap());

    let mut b = join_as(&mut g, "alice", uuid, 2);
    assert_restored(&b.drain());
    assert_eq!(slot_of(&g, &b, Slot::Inventory(1)), Some(fancy_sword()));
}

#[test]
fn creative_flight_is_saved_and_included_on_rejoin() {
    let state = MemState::default();
    let mut g = pgame(&state, GameMode::Creative, 0);
    let uuid = fresh_uuid();
    let a = loaded_as(&mut g, "alice", uuid, 2);
    a.send(ClientAction::SetFlying(true));
    step(&mut g);
    a.send(ClientAction::Disconnected);
    step(&mut g);
    sync_state(&mut g);
    assert!(stored(&state, uuid).unwrap().flying);
    let mut b = join_as(&mut g, "alice", uuid, 2);
    assert!(join_info(&b.drain()).flying);
    assert!(player(&g, &b).flying);
}

#[test]
fn a_player_rejoining_underwater_keeps_the_same_remaining_air() {
    let state = MemState::default();
    let mut g = pgame(&state, GameMode::Survival, 0);
    let uuid = fresh_uuid();
    let mut a = loaded_as(&mut g, "alice", uuid, 2);
    assert!(CoreApi::set_block(
        &mut g,
        BlockPos::new(0, -59, 0),
        composter_data::blocks::default_state("minecraft:water").unwrap(),
    ));
    for _ in 0..(MAX_AIR_SUPPLY - MIN_AIR_SUPPLY) {
        step(&mut g);
        a.drain();
    }
    assert_eq!(player(&g, &a).air_supply, MIN_AIR_SUPPLY);
    a.send(ClientAction::Disconnected);
    step(&mut g);
    sync_state(&mut g);
    assert_eq!(stored(&state, uuid).unwrap().air_supply, MIN_AIR_SUPPLY);

    let mut b = join_as(&mut g, "alice", uuid, 2);
    assert!(b.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::AirSupply {
            ticks: MIN_AIR_SUPPLY,
            max_ticks: MAX_AIR_SUPPLY
        }
    )));
    assert_eq!(player(&g, &b).air_supply, MIN_AIR_SUPPLY);
    b.send(ClientAction::Loaded);
    step(&mut g);
    assert_eq!(player(&g, &b).health, MAX_HEALTH - 2.0);
    assert_eq!(player(&g, &b).air_supply, 0);
}

#[test]
fn a_player_is_saved_by_the_autosave_while_online() {
    let state = MemState::default();
    let mut g = pgame(&state, GameMode::Survival, 0);
    let uuid = fresh_uuid();
    let a = loaded_as(&mut g, "alice", uuid, 2);
    customise(&mut g, &a);
    assert_eq!(saves_of(&state, uuid), 0);
    g.config.autosave_ticks = 3;
    for _ in 0..3 {
        step(&mut g);
    }
    assert!(g.chunks.wait_idle());
    assert!(saves_of(&state, uuid) >= 1);
    assert_customised(&stored(&state, uuid).unwrap());
    drop(a);
}

#[test]
fn a_player_is_saved_at_shutdown_and_restored_after_a_restart() {
    let state = MemState::default();
    let uuid = fresh_uuid();
    {
        let mut g = pgame(&state, GameMode::Survival, 0);
        let a = loaded_as(&mut g, "alice", uuid, 2);
        customise(&mut g, &a);
        g.shutdown("bye");
        assert_eq!(
            saves_of(&state, uuid),
            1,
            "written before shutdown returned"
        );
    }
    assert_customised(&stored(&state, uuid).unwrap());
    let mut g = pgame(&state, GameMode::Survival, 0);
    let mut b = join_as(&mut g, "alice", uuid, 2);
    assert_restored(&b.drain());
}

#[test]
fn a_new_player_starts_at_the_world_spawn_with_the_default_game_mode() {
    let state = MemState::default();
    let mut g = pgame(&state, GameMode::Adventure, 0);
    let mut a = join(&mut g, "newbie", 2);
    let updates = a.drain();
    let info = join_info(&updates);
    assert_eq!(info.position, pos(0.5, -60.0, 0.5));
    assert_eq!(info.game_mode, GameMode::Adventure);
    assert_eq!(health(&updates), (MAX_HEALTH, MAX_FOOD, 5.0));
    assert_eq!(held(&updates), 0);
    assert!(set_slots(&updates).is_empty(), "nothing in the inventory");
}

#[test]
fn defaultgamemode_changes_new_joins_without_resetting_existing_players() {
    let state = MemState::default();
    let mut g = pgame(&state, GameMode::Survival, 0);
    let uuid = fresh_uuid();
    let alice = loaded_as(&mut g, "alice", uuid, 2);
    customise(&mut g, &alice);
    g.console_command("defaultgamemode adventure");
    assert_eq!((g.cmd.success, g.cmd.result), (true, 0));
    assert_eq!(player(&g, &alice).game_mode, GameMode::Creative);
    alice.send(ClientAction::Disconnected);
    step(&mut g);
    sync_state(&mut g);
    assert_customised(&stored(&state, uuid).unwrap());

    let mut fresh = join(&mut g, "fresh", 2);
    let info = join_info(&fresh.drain());
    assert_eq!(info.game_mode, GameMode::Adventure);
    assert_eq!(info.default_game_mode, GameMode::Adventure);
    let mut returning = join_as(&mut g, "alice", uuid, 2);
    let updates = returning.drain();
    assert_restored(&updates);
    assert_eq!(join_info(&updates).default_game_mode, GameMode::Adventure);
}

#[test]
fn defaultgamemode_enforces_only_real_changes_and_updates_clients() {
    let state = MemState::default();
    let mut g = pgame(&state, GameMode::Survival, 0);
    g.config.force_game_mode = true;
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    let mut c = loaded(&mut g, "carol", 2);
    player_mut(&mut g, &c).game_mode = GameMode::Spectator;
    for bad in ["1", "CREATIVE", "creative extra", ""] {
        g.console_command(&format!("defaultgamemode {bad}"));
        assert!(!g.cmd.success);
        assert_eq!(g.config.default_game_mode, GameMode::Survival);
    }

    g.console_command("defaultgamemode spectator");
    assert_eq!((g.cmd.success, g.cmd.result), (true, 2));
    for client in [&mut a, &mut b] {
        assert_eq!(player(&g, client).game_mode, GameMode::Spectator);
        assert!(
            client
                .drain()
                .iter()
                .any(|u| { matches!(u, ViewUpdate::GameMode(GameMode::Spectator, true)) })
        );
    }
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::GameMode(..)))
    );
    g.console_command("defaultgamemode spectator");
    assert_eq!((g.cmd.success, g.cmd.result), (true, 0));
    g.console_command("defaultgamemode adventure");
    assert_eq!((g.cmd.success, g.cmd.result), (true, 3));
    assert!(!player(&g, &a).flying);
    a.send(ClientAction::Disconnected);
    step(&mut g);
    sync_state(&mut g);
    assert_eq!(
        stored(&state, a.uuid).unwrap().game_mode,
        GameMode::Adventure
    );
}

#[test]
fn defaultgamemode_anvil_restart_reapplies_config_but_preserves_individual_modes() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("composter-default-mode-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let storage = || composter_anvil::AnvilStateStorage::open(dir.join("world"), &dir).unwrap();
    let boot = |mode, force| {
        let mut config = pconfig(mode, 0);
        config.force_game_mode = force;
        game_with(
            config,
            Arc::new(FlatGenerator),
            Box::new(NullStorage),
            Box::new(storage()),
        )
    };
    let uuid = fresh_uuid();
    {
        let mut g = boot(GameMode::Survival, false);
        g.console_command("defaultgamemode creative");
        let alice = loaded_as(&mut g, "alice", uuid, 2);
        assert_eq!(player(&g, &alice).game_mode, GameMode::Creative);
        give(
            &mut g,
            &alice,
            Slot::Inventory(1),
            some_stack("minecraft:diamond", 7),
        );
        g.shutdown("restart");
    }
    assert_eq!(
        storage().read_level_game_mode().unwrap(),
        Some(GameMode::Creative)
    );
    {
        let mut g = boot(GameMode::Survival, false);
        let mut fresh = join(&mut g, "fresh", 2);
        assert_eq!(join_info(&fresh.drain()).game_mode, GameMode::Survival);
        let mut alice = join_as(&mut g, "alice", uuid, 2);
        let info = join_info(&alice.drain());
        assert_eq!(
            (info.default_game_mode, info.game_mode),
            (GameMode::Survival, GameMode::Creative)
        );
        g.shutdown("restart");
    }
    assert_eq!(
        storage().read_level_game_mode().unwrap(),
        Some(GameMode::Survival)
    );
    {
        let mut g = boot(GameMode::Adventure, true);
        let mut alice = join_as(&mut g, "alice", uuid, 2);
        assert_eq!(join_info(&alice.drain()).game_mode, GameMode::Adventure);
        g.shutdown("stop");
    }
    let saved = storage().load_player(uuid).unwrap().unwrap();
    assert_eq!(saved.game_mode, GameMode::Adventure);
    assert!(
        saved
            .inventory
            .contains(&(1, stack("minecraft:diamond", 7)))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn defaultgamemode_respects_extension_cancellation_and_removal() {
    let veto = fresh_uuid();
    let kicked = fresh_uuid();
    let (mut g, _log) = scripted(move |api, event| {
        if let Event::PlayerGameMode {
            player, cancelled, ..
        } = event
        {
            if *player == veto {
                *cancelled = true;
            } else if *player == kicked {
                api.kick(*player, "gone during event");
            }
        }
    });
    g.config.force_game_mode = true;
    g.config.default_game_mode = GameMode::Survival;
    let alice = loaded_as(&mut g, "alice", veto, 2);
    let _bob = loaded_as(&mut g, "bob", kicked, 2);
    let carol = loaded(&mut g, "carol", 2);
    g.console_command("defaultgamemode creative");
    assert_eq!((g.cmd.success, g.cmd.result), (true, 1));
    assert_eq!(player(&g, &alice).game_mode, GameMode::Survival);
    assert_eq!(player(&g, &carol).game_mode, GameMode::Creative);
}

#[test]
fn force_game_mode_overrides_saved_mode_only_when_enabled() {
    let state = MemState::default();
    let uuid = fresh_uuid();
    let mut g = pgame(&state, GameMode::Creative, 0);
    let a = loaded_as(&mut g, "alice", uuid, 2);
    a.send(ClientAction::Disconnected);
    step(&mut g);
    sync_state(&mut g);
    g.config.default_game_mode = GameMode::Survival;
    let mut b = join_as(&mut g, "alice", uuid, 2);
    assert_eq!(join_info(&b.drain()).game_mode, GameMode::Creative);
    b.send(ClientAction::Disconnected);
    step(&mut g);
    sync_state(&mut g);
    g.config.force_game_mode = true;
    let mut c = join_as(&mut g, "alice", uuid, 2);
    assert_eq!(join_info(&c.drain()).game_mode, GameMode::Survival);
}

#[test]
fn garbage_in_stored_player_data_is_dropped() {
    let state = MemState::default();
    let uuid = fresh_uuid();
    let mut zero = stack("minecraft:stone", 1);
    zero.count = 0;
    let mut too_many = stack("minecraft:stone", 1);
    too_many.count = 65;
    let mut broken_sword = stack("minecraft:diamond_sword", 1);
    broken_sword.damage = u16::MAX;
    let mut damaged_stone = stack("minecraft:stone", 1);
    damaged_stone.damage = 3;
    let unknown = ItemStack::new(u32::MAX, 1);
    state.inner.lock().unwrap().players.insert(
        uuid,
        PlayerData {
            attributes: Vec::new(),
            stats: Default::default(),
            flying: false,
            dimension: Default::default(),
            effects: Vec::new(),
            respawn: None,
            time_since_rest: 0,
            seen_credits: false,
            warden_spawn_tracker: Default::default(),
            shoulder_entities: Default::default(),
            ender_items: Vec::new(),
            advancements: Default::default(),
            bedrock_fog: Vec::new(),
            recipe_book: Default::default(),
            experience: Default::default(),
            position: pos(f64::NAN, -60.0, 0.5),
            rotation: Rotation {
                yaw: f32::NAN,
                pitch: 0.0,
            },
            game_mode: GameMode::Survival,
            health: f32::NAN,
            air_supply: i16::MIN,
            ticks_frozen: 0,
            food: 200,
            saturation: f32::INFINITY,
            held_slot: 9,
            inventory: vec![
                (41, stack("minecraft:stone", 1)),
                (255, stack("minecraft:stone", 1)),
                (0, zero),
                (1, too_many),
                (2, broken_sword),
                (3, unknown),
                (5, damaged_stone),
                (4, stack("minecraft:dirt", 2)),
                (4, stack("minecraft:stone", 9)),
                (40, stack("minecraft:shield", 1)),
            ],
        },
    );
    let mut g = pgame(&state, GameMode::Survival, 0);
    let mut a = join_as(&mut g, "alice", uuid, 2);
    let updates = a.drain();
    let info = join_info(&updates);
    assert_eq!(info.position, pos(0.5, -60.0, 0.5), "NaN position: spawn");
    assert_eq!(
        info.rotation,
        Rotation {
            yaw: 0.0,
            pitch: 0.0
        }
    );
    assert_eq!(held(&updates), 0, "held slot 9 dropped");
    let (h, food, saturation) = health(&updates);
    assert_eq!(h, MAX_HEALTH);
    assert!(food <= MAX_FOOD);
    assert!(saturation.is_finite() && saturation <= f32::from(MAX_FOOD));
    let p = player(&g, &a);
    assert_eq!(p.air_supply, MIN_AIR_SUPPLY);
    let held_items: Vec<(usize, ItemStack)> = p
        .inventory
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.clone().map(|s| (i, s)))
        .collect();
    assert_eq!(
        held_items,
        vec![
            (4, stack("minecraft:dirt", 2)),
            (40, stack("minecraft:shield", 1))
        ],
        "only valid stacks in valid slots, the first one for a slot"
    );
    assert!(p.position.x.is_finite());
}

// ---- unreadable data is not written back ----

#[test]
fn an_unreadable_player_starts_fresh_and_is_never_saved_this_session() {
    let state = MemState::default();
    let uuid = fresh_uuid();
    let original = PlayerData {
        attributes: Vec::new(),
        stats: Default::default(),
        flying: false,
        dimension: Default::default(),
        effects: Vec::new(),
        respawn: None,
        time_since_rest: 0,
        seen_credits: false,
        warden_spawn_tracker: Default::default(),
        shoulder_entities: Default::default(),
        ender_items: Vec::new(),
        advancements: Default::default(),
        bedrock_fog: Vec::new(),
        recipe_book: Default::default(),
        experience: Default::default(),
        position: pos(100.5, -60.0, 0.5),
        rotation: Rotation {
            yaw: 0.0,
            pitch: 0.0,
        },
        game_mode: GameMode::Creative,
        health: 3.0,
        air_supply: MAX_AIR_SUPPLY,
        ticks_frozen: 0,
        food: 3,
        saturation: 0.0,
        held_slot: 2,
        inventory: vec![(0, stack("minecraft:stone", 5))],
    };
    {
        let mut inner = state.inner.lock().unwrap();
        inner.players.insert(uuid, original.clone());
        inner.fail_player_load.insert(uuid);
    }
    let mut g = pgame(&state, GameMode::Survival, 2);
    let control = fresh_uuid();
    let mut a = loaded_as(&mut g, "alice", uuid, 2);
    assert_eq!(player(&g, &a).position, pos(0.5, -60.0, 0.5), "fresh");
    let b = loaded_as(&mut g, "bob", control, 2);
    player_mut(&mut g, &b).position = pos(3.5, -60.0, 0.5);
    assert!(player(&g, &a).inventory.iter().all(Option::is_none));
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:dirt", 1),
    );
    for _ in 0..4 {
        step(&mut g); // autosaves
    }
    CoreApi::save_all(&mut g);
    a.send(ClientAction::Disconnected);
    step(&mut g);
    // Rejoining in the same session: still unreadable, still not saved.
    a = loaded_as(&mut g, "alice", uuid, 2);
    g.shutdown("bye");
    drop(a.drain());
    assert_eq!(saves_of(&state, uuid), 0, "never written back");
    assert_eq!(
        stored(&state, uuid),
        Some(original),
        "the stored data is untouched"
    );
    assert!(saves_of(&state, control) >= 1, "other players are saved");
}

#[test]
fn unreadable_world_data_is_not_written_back_and_the_configuration_is_used() {
    let state = MemState::default();
    let stored_world = WorldData {
        seed: 777,
        spawn: pos(50.5, -60.0, 0.5),
        world_age: 10,
        next_tick_order: 0,
        time_of_day: 10,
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
    };
    {
        let mut inner = state.inner.lock().unwrap();
        inner.world = Some(stored_world.clone());
        inner.fail_world_load = true;
    }
    let mut g = pgame(&state, GameMode::Survival, 2);
    let mut a = join(&mut g, "alice", 2);
    let info = join_info(&a.drain());
    assert_eq!(info.seed, 0, "the configured seed");
    assert_eq!(info.spawn, (0, -60, 0));
    assert_eq!(CoreApi::world_seed(&g), 0);
    for _ in 0..4 {
        step(&mut g);
    }
    CoreApi::save_all(&mut g);
    g.shutdown("bye");
    let inner = state.inner.lock().unwrap();
    assert_eq!(inner.world_saves, 0);
    assert_eq!(inner.world, Some(stored_world));
}

#[test]
fn an_unreadable_operator_list_keeps_changes_in_memory_only() {
    let state = MemState::default();
    let listed = fresh_uuid();
    {
        let mut inner = state.inner.lock().unwrap();
        inner.ops = vec![OpEntry {
            uuid: listed,
            name: "old".into(),
        }];
        inner.fail_ops_load = true;
    }
    let mut g = pgame(&state, GameMode::Survival, 0);
    let mut a = join_as(&mut g, "old", listed, 2);
    assert!(!join_info(&a.drain()).op, "nobody is an operator");
    let other = fresh_uuid();
    CoreApi::set_op(&mut g, other, "new", true);
    assert!(CoreApi::is_op(&g, other), "the change works in memory");
    CoreApi::set_op(&mut g, listed, "old", true);
    assert!(a.drain().iter().any(|u| matches!(u, ViewUpdate::Op(true))));
    g.shutdown("bye");
    let inner = state.inner.lock().unwrap();
    assert_eq!(inner.ops_saves, 0);
    assert_eq!(
        inner.ops,
        vec![OpEntry {
            uuid: listed,
            name: "old".into()
        }]
    );
}

// ---- quitting ----

#[test]
fn a_player_who_rejoins_at_once_gets_exactly_what_was_just_saved() {
    let state = MemState::default();
    let uuid = fresh_uuid();
    // Older data, which must not come back.
    state.inner.lock().unwrap().players.insert(
        uuid,
        PlayerData {
            attributes: Vec::new(),
            stats: Default::default(),
            flying: false,
            dimension: Default::default(),
            effects: Vec::new(),
            respawn: None,
            time_since_rest: 0,
            seen_credits: false,
            warden_spawn_tracker: Default::default(),
            shoulder_entities: Default::default(),
            ender_items: Vec::new(),
            advancements: Default::default(),
            bedrock_fog: Vec::new(),
            recipe_book: Default::default(),
            experience: Default::default(),
            position: pos(100.5, -60.0, 0.5),
            rotation: Rotation {
                yaw: 0.0,
                pitch: 0.0,
            },
            game_mode: GameMode::Survival,
            health: 20.0,
            air_supply: MAX_AIR_SUPPLY,
            ticks_frozen: 0,
            food: 20,
            saturation: 5.0,
            held_slot: 0,
            inventory: vec![(0, stack("minecraft:dirt", 1))],
        },
    );
    let mut g = pgame(&state, GameMode::Survival, 0);
    let a = loaded_as(&mut g, "alice", uuid, 2);
    assert_eq!(player(&g, &a).position, pos(100.5, -60.0, 0.5));
    let a_moved = pos(96.5, -60.0, 0.5);
    a.send(ClientAction::Move {
        position: Some(a_moved),
        rotation: None,
        on_ground: true,
    });
    step(&mut g);
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 10),
    );

    state.gate.close();
    a.send(ClientAction::Disconnected);
    g.tick(); // the save is queued and held at the gate
    assert!(g.players.is_empty());
    let (reply, mut rx) = oneshot::channel();
    g.join(JoinRequest {
        address: None,
        profile: profile("alice", uuid),
        view_distance: 2,
        reply,
    });
    let mut connection = rx.try_recv().unwrap().expect("accepted");
    state.gate.open();
    assert!(g.chunks.wait_idle());
    g.apply_results();
    let mut updates = Vec::new();
    while let Ok(u) = connection.updates.try_recv() {
        updates.push(u);
    }
    assert_eq!(join_info(&updates).position, a_moved);
    assert_eq!(
        set_slots(&updates),
        vec![(Slot::Inventory(0), some_stack("minecraft:stone", 10))]
    );
    assert_eq!(saves_of(&state, uuid), 1);
}

#[test]
fn cursor_and_crafting_grid_are_returned_to_the_inventory_before_the_quit_save() {
    let state = MemState::default();
    let mut g = pgame(&state, GameMode::Survival, 0);
    let uuid = fresh_uuid();
    let a = loaded_as(&mut g, "alice", uuid, 2);
    give(&mut g, &a, Slot::Cursor, some_stack("minecraft:stone", 5));
    give(&mut g, &a, Slot::Craft(0), some_stack("minecraft:dirt", 3));
    give(&mut g, &a, Slot::Craft(3), some_stack("minecraft:stick", 2));
    a.send(ClientAction::Disconnected);
    step(&mut g);
    sync_state(&mut g);
    let data = stored(&state, uuid).unwrap();
    let mut items: Vec<(u32, u8)> = data
        .inventory
        .iter()
        .map(|(_, s)| (s.item, s.count))
        .collect();
    items.sort_unstable();
    let mut expected = vec![
        (item_id("minecraft:stone"), 5),
        (item_id("minecraft:dirt"), 3),
        (item_id("minecraft:stick"), 2),
    ];
    expected.sort_unstable();
    assert_eq!(items, expected);
    assert!(
        data.inventory.iter().all(|(slot, _)| *slot < 36),
        "into the main inventory"
    );
    assert!(g.items.is_empty(), "nothing thrown");
}

#[test]
fn a_cursor_stack_that_does_not_fit_is_dropped_not_lost_or_duplicated() {
    let state = MemState::default();
    let mut g = pgame(&state, GameMode::Survival, 0);
    let uuid = fresh_uuid();
    let a = loaded_as(&mut g, "alice", uuid, 2);
    // Somebody else keeps the chunk loaded, so the dropped stack stays (items are removed
    // with their chunk; see the known gaps in `game.rs`).
    let _b = loaded(&mut g, "bob", 2);
    for slot in 0..36 {
        give(
            &mut g,
            &a,
            Slot::Inventory(slot),
            some_stack("minecraft:stick", 64),
        );
    }
    give(&mut g, &a, Slot::Cursor, some_stack("minecraft:stone", 5));
    a.send(ClientAction::Disconnected);
    step(&mut g);
    sync_state(&mut g);
    let data = stored(&state, uuid).unwrap();
    assert_eq!(data.inventory.len(), 36);
    assert!(
        data.inventory
            .iter()
            .all(|(_, s)| *s == stack("minecraft:stick", 64))
    );
    let dropped: Vec<ItemStack> = g.items.values().map(|i| i.stack.clone()).collect();
    assert_eq!(dropped, vec![stack("minecraft:stone", 5)]);
}

// ---- world data ----

#[test]
fn stored_world_data_overrides_the_configuration() {
    let state = MemState::default();
    state.inner.lock().unwrap().world = Some(WorldData {
        seed: 4242,
        spawn: pos(40.5, -60.0, 8.5),
        world_age: 1000,
        next_tick_order: 0,
        time_of_day: 2000,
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
    });
    let mut g = pgame(&state, GameMode::Survival, 0);
    assert_eq!(CoreApi::world_seed(&g), 4242);
    assert_eq!(CoreApi::world_spawn(&g), pos(40.5, -60.0, 8.5));
    assert_eq!(CoreApi::time(&g), (1000, 2000));
    let mut a = join(&mut g, "alice", 2);
    let updates = a.drain();
    let info = join_info(&updates);
    assert_eq!(info.seed, 4242);
    assert_eq!(info.spawn, (40, -60, 8));
    assert_eq!(
        info.position,
        pos(40.5, -60.0, 8.5),
        "a new player starts there"
    );
    assert!(updates.iter().any(|u| matches!(
        u,
        ViewUpdate::Time {
            world_age: 1000,
            time_of_day: 2000,
            ..
        }
    )));
}

#[test]
fn world_data_is_saved_at_autosave_save_all_and_shutdown_and_time_keeps_counting() {
    let state = MemState::default();
    state.inner.lock().unwrap().world = Some(WorldData {
        seed: 4242,
        spawn: pos(0.5, -60.0, 0.5),
        world_age: 1000,
        next_tick_order: 0,
        time_of_day: 2000,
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
    });
    {
        let mut g = pgame(&state, GameMode::Survival, 0);
        g.config.autosave_ticks = 4;
        for _ in 0..4 {
            step(&mut g);
        }
        assert!(g.chunks.wait_idle());
        assert_eq!(state.inner.lock().unwrap().world_saves, 1, "autosave");
        let world = state.inner.lock().unwrap().world.clone().unwrap();
        assert_eq!(world.world_age, 1004);
        assert_eq!(world.time_of_day, 2004);
        assert_eq!(world.seed, 4242);
        g.config.autosave_ticks = 0;
        step(&mut g);
        CoreApi::save_all(&mut g);
        assert_eq!(state.inner.lock().unwrap().world_saves, 2, "save_all");
        assert_eq!(
            state
                .inner
                .lock()
                .unwrap()
                .world
                .as_ref()
                .unwrap()
                .world_age,
            1005
        );
        CoreApi::set_world_spawn(&mut g, pos(7.5, -60.0, 7.5));
        step(&mut g);
        g.shutdown("bye");
        assert_eq!(state.inner.lock().unwrap().world_saves, 3, "shutdown");
    }
    let world = state.inner.lock().unwrap().world.clone().unwrap();
    assert_eq!(world.world_age, 1006);
    assert_eq!(world.spawn, pos(7.5, -60.0, 7.5));
    let mut g = pgame(&state, GameMode::Survival, 0);
    assert_eq!(
        CoreApi::time(&g),
        (1006, 2006),
        "time continues after a restart"
    );
    step(&mut g);
    assert_eq!(CoreApi::time(&g), (1007, 2007));
}

// ---- operators ----

#[test]
fn operators_are_loaded_shown_at_join_and_persisted_on_change() {
    let state = MemState::default();
    let listed = fresh_uuid();
    state.inner.lock().unwrap().ops = vec![OpEntry {
        uuid: listed,
        name: "boss".into(),
    }];
    let other = fresh_uuid();
    let offline = fresh_uuid();
    {
        let mut g = pgame(&state, GameMode::Survival, 0);
        let mut boss = join_as(&mut g, "boss", listed, 2);
        let mut b = join_as(&mut g, "bob", other, 2);
        assert!(join_info(&boss.drain()).op);
        assert!(!join_info(&b.drain()).op);
        assert!(CoreApi::is_op(&g, listed));
        assert!(!CoreApi::is_op(&g, other));

        CoreApi::set_op(&mut g, other, "bob", true);
        sync_state(&mut g);
        assert_eq!(state.inner.lock().unwrap().ops_saves, 1);
        assert!(b.drain().iter().any(|u| matches!(u, ViewUpdate::Op(true))));
        assert!(player(&g, &b).op);
        CoreApi::set_op(&mut g, other, "bob", true);
        sync_state(&mut g);
        assert_eq!(
            state.inner.lock().unwrap().ops_saves,
            1,
            "no change, no save"
        );
        assert!(b.drain().is_empty());

        CoreApi::set_op(&mut g, offline, "carol", true);
        sync_state(&mut g);
        assert_eq!(
            state.inner.lock().unwrap().ops_saves,
            2,
            "offline players too"
        );
        CoreApi::set_op(&mut g, listed, "boss", false);
        sync_state(&mut g);
        assert_eq!(state.inner.lock().unwrap().ops_saves, 3);
        assert!(
            boss.drain()
                .iter()
                .any(|u| matches!(u, ViewUpdate::Op(false)))
        );
        assert!(!CoreApi::is_op(&g, listed));
        sync_state(&mut g);
    }
    let mut ops: Vec<Uuid> = state
        .inner
        .lock()
        .unwrap()
        .ops
        .iter()
        .map(|o| o.uuid)
        .collect();
    ops.sort_unstable();
    let mut expected = vec![other, offline];
    expected.sort_unstable();
    assert_eq!(ops, expected);
    let g = pgame(&state, GameMode::Survival, 0);
    assert!(CoreApi::is_op(&g, offline));
    assert!(!CoreApi::is_op(&g, listed));
}

// ---- dropping the game ----

/// Runs `f` on another thread and fails if it does not finish in time.
fn finishes_in_time(f: impl FnOnce() + Send + 'static) {
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        f();
        let _ = tx.send(());
    });
    assert!(
        rx.recv_timeout(Duration::from_secs(30)).is_ok(),
        "did not finish in time"
    );
    handle.join().unwrap();
}

#[test]
fn dropping_the_game_while_jobs_are_queued_does_not_hang_and_finishes_queued_saves() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let mut g = game_with(
        pconfig(GameMode::Creative, 0),
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(state.clone()),
    );
    let a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(BlockPos::new(3, -61, 0), BlockState::AIR));
    // Many loads queued, and the write of the edited chunk behind them.
    a.walk_to(0.5, 800.5);
    g.tick();
    let (reply, _rx) = oneshot::channel();
    g.join(JoinRequest {
        address: None,
        profile: profile("late", fresh_uuid()),
        view_distance: 4,
        reply,
    });
    assert!(g.chunks.outstanding_jobs() > 1);
    finishes_in_time(move || drop(g));
    assert_eq!(
        storage.block(BlockPos::new(3, -61, 0)),
        Some(BlockState::AIR),
        "the queued write was finished"
    );
}

#[test]
fn scheduled_functions_are_saved_and_come_back_with_the_world() {
    use composter_world::persist::ScheduledEvent;
    let state = MemState::default();
    let event = |time: i64, id: &str, tag: bool| ScheduledEvent {
        trigger_time: time,
        id: id.to_owned(),
        tag,
        callback_id: id.trim_start_matches('#').to_owned(),
    };
    {
        let mut g = pgame(&state, GameMode::Survival, 0);
        g.funcs.insert("demo:go", "say go").unwrap();
        let saves_before = state.inner.lock().unwrap().world_saves;
        g.cmd_schedule(CommandSource::Console, "function demo:go 100");
        g.cmd_schedule(CommandSource::Console, "function demo:go 50 append");
        // Nothing is written until the level is saved (autosave, `save-all`, shutdown).
        assert_eq!(state.inner.lock().unwrap().world_saves, saves_before);
        g.save_world_data();
        assert_eq!(g.funcs.scheduled.len(), 2, "{:?}", g.funcs.scheduled);
        wait_for_world_saves(&state, saves_before + 1);
        let saved = state.inner.lock().unwrap().world.clone().unwrap().scheduled_events.unwrap();
        let now = g.world.age as i64;
        assert_eq!(saved, vec![event(now + 50, "demo:go", false), event(now + 100, "demo:go", false)]);
        g.cmd_schedule(CommandSource::Console, "clear demo:go");
        g.save_world_data();
        wait_for_world_saves(&state, saves_before + 2);
        let saved = state.inner.lock().unwrap().world.clone().unwrap().scheduled_events.unwrap();
        assert!(saved.is_empty(), "clearing is saved");
    }
    let mut stored = state.inner.lock().unwrap().world.clone().unwrap();
    stored.scheduled_events = Some(vec![event(1_000_000, "demo:go", false), event(1_000_005, "#demo:all", true)]);
    state.inner.lock().unwrap().world = Some(stored);
    let g = pgame(&state, GameMode::Survival, 0);
    let keys: Vec<(&str, u64, &str)> = g
        .funcs
        .scheduled
        .iter()
        .map(|s| (s.key.as_str(), s.due, s.callback.as_str()))
        .collect();
    assert_eq!(keys, [("demo:go", 1_000_000, "demo:go"), ("#demo:all", 1_000_005, "#demo:all")]);
}

/// The world is written on the I/O thread: waits until `count` saves have landed.
fn wait_for_world_saves(state: &MemState, count: usize) {
    for _ in 0..200 {
        if state.inner.lock().unwrap().world_saves >= count {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the world was not saved {count} times");
}

#[test]
fn the_data_pack_selection_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("composter-pack-selection-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for name in ["alpha", "beta", "gamma"] {
        std::fs::create_dir_all(dir.join(name).join("data")).unwrap();
        std::fs::write(dir.join(name).join("pack.mcmeta"), "{\"pack\":{\"description\":\"d\"}}").unwrap();
    }
    let open = |state: &MemState| {
        let mut cfg = pconfig(GameMode::Survival, 0);
        cfg.datapack_dir = Some(dir.clone());
        game_with(cfg, Arc::new(FlatGenerator), Box::new(NullStorage), Box::new(state.clone()))
    };
    let state = MemState::default();
    {
        let mut g = open(&state);
        // A new pack is loaded by default; disabling and moving survive the restart.
        g.cmd_datapack(CommandSource::Console, "disable \"file/beta\"");
        g.cmd_datapack(CommandSource::Console, "disable \"file/gamma\"");
        g.cmd_datapack(CommandSource::Console, "enable \"file/gamma\" first");
        let saves = state.inner.lock().unwrap().world_saves;
        g.save_world_data();
        wait_for_world_saves(&state, saves + 1);
    }
    let saved = state.inner.lock().unwrap().world.clone().unwrap().datapacks.unwrap();
    assert_eq!(saved.enabled, ["vanilla", "file/gamma", "file/alpha"]);
    assert_eq!(saved.disabled, ["file/beta"]);
    let g = open(&state);
    let order: Vec<(&str, bool)> = g.funcs.packs.iter().map(|p| (p.id.as_str(), p.enabled)).collect();
    assert_eq!(
        order,
        [("vanilla", true), ("file/gamma", true), ("file/alpha", true), ("file/beta", false)]
    );
    // A pack added while the server was down is not in the selection, so it is loaded.
    drop(g);
    std::fs::create_dir_all(dir.join("delta")).unwrap();
    std::fs::write(dir.join("delta/pack.mcmeta"), "{\"pack\":{\"description\":\"d\"}}").unwrap();
    let g = open(&state);
    let on: Vec<&str> = g.funcs.packs.iter().filter(|p| p.enabled).map(|p| p.id.as_str()).collect();
    assert_eq!(on, ["vanilla", "file/gamma", "file/alpha", "file/delta"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stored_hardcore_overrides_the_setting_and_is_saved() {
    let state = MemState::default();
    state.inner.lock().unwrap().world = Some(WorldData {
        seed: 1,
        spawn: pos(0.5, -60.0, 0.5),
        world_age: 0,
        next_tick_order: 0,
        time_of_day: 0,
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
        datapacks: None,
    });
    let mut cfg = config(4, 4);
    cfg.hardcore = true;
    let g = game_with(
        cfg,
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state.clone()),
    );
    assert!(!g.hardcore, "the level's own value wins over the configuration");
}

#[test]
fn spawn_protection_dimension_survives_a_restart() {
    let state = MemState::default();
    {
        let mut g = pgame(&state, GameMode::Creative, 0);
        g.console_command("execute in minecraft:the_nether run setworldspawn 24 32 24");
        sync_state(&mut g);
    }
    let mut g = pgame(&state, GameMode::Creative, 0);
    assert_eq!(g.world.spawn_dimension, "minecraft:the_nether");
    assert_eq!(g.world.spawn, pos(24.5, 32.0, 24.5));
    g.console_command("setworldspawn 0 64 0");
    sync_state(&mut g);
    assert_eq!(state.inner.lock().unwrap().world.as_ref().unwrap().spawn_dimension, "minecraft:overworld");
}

#[test]
fn configured_spawn_dimension_does_not_override_a_saved_player() {
    let state = MemState::default();
    let uuid = fresh_uuid();
    let old = pos(6.5, -60.0, 7.5);
    {
        let mut g = pgame(&state, GameMode::Survival, 0);
        let c = loaded_as(&mut g, "returning", uuid, 2);
        player_mut(&mut g, &c).position = old;
        c.send(ClientAction::Disconnected);
        step(&mut g);
        g.console_command("execute in minecraft:the_nether run setworldspawn 8 32 -4 90 -20");
        sync_state(&mut g);
    }
    let mut g = pgame(&state, GameMode::Survival, 0);
    let mut c = join_as(&mut g, "returning", uuid, 2);
    let info = join_info(&c.drain());
    assert_eq!(info.dimension, "minecraft:overworld");
    assert_eq!(info.position, old);
    assert_eq!(info.spawn_dimension, composter_world::Dimension::Nether);
    assert_eq!(info.spawn, (8, 32, -4));
    let mut guest = join(&mut g, "fresh", 2);
    let first = join_info(&guest.drain());
    assert_eq!(first.dimension, "minecraft:the_nether");
    assert_eq!(first.position, pos(8.5, 32.0, -3.5));
    assert_eq!(first.spawn_dimension, info.spawn_dimension);
    assert_eq!(first.spawn_rotation, info.spawn_rotation);
}

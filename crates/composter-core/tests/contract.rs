//! Drives the core only through the public session contract, like a frontend would.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use composter_core::extension::{CoreApi, Event, Extension};
use composter_core::persist::{OpEntry, PlayerData, StateStorage, WorldData};
use composter_core::session::*;
use composter_core::{CoreConfig, Server, ServerHandle};
use composter_world::{ChunkPos, FlatGenerator};
use tokio::sync::oneshot;
use uuid::Uuid;

fn fresh_uuid() -> Uuid {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    Uuid::from_u128(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) as u128)
}

const TIMEOUT: Duration = Duration::from_secs(20);

struct Client {
    uuid: Uuid,
    actions: tokio::sync::mpsc::Sender<ClientAction>,
    updates: tokio::sync::mpsc::Receiver<ViewUpdate>,
}

fn start(max_players: u32, max_view_distance: u8) -> ServerHandle {
    let config = CoreConfig {
        max_players,
        max_view_distance,
        ..CoreConfig::default()
    };
    Server::spawn(config, Arc::new(FlatGenerator))
}

fn profile(name: &str, uuid: Uuid) -> PlayerProfile {
    PlayerProfile {
        uuid,
        name: name.to_string(),
        edition: Edition::Java,
        properties: vec![],
        skin: None,
        bedrock_skin: None,
        skin_parts: composter_core::session::ALL_SKIN_PARTS,
    }
}

fn try_join_as(
    server: &ServerHandle,
    name: &str,
    uuid: Uuid,
    view_distance: u8,
) -> Result<Client, JoinError> {
    let (reply, mut rx) = oneshot::channel();
    server.join(JoinRequest {
        address: None,
        profile: profile(name, uuid),
        view_distance,
        reply,
    });
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match rx.try_recv() {
            Ok(result) => {
                return result.map(|c| Client {
                    uuid,
                    actions: c.actions,
                    updates: c.updates,
                });
            }
            Err(oneshot::error::TryRecvError::Empty) => {
                assert!(Instant::now() < deadline, "join reply timed out");
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) => panic!("reply channel closed: {e}"),
        }
    }
}

fn join(server: &ServerHandle, name: &str, view_distance: u8) -> Client {
    try_join_as(server, name, fresh_uuid(), view_distance).expect("join accepted")
}

impl Client {
    /// The next update, leaving out the periodic `Time` (it comes every second and would make
    /// every strict sequence below racy). `next_raw` keeps it.
    fn next(&mut self) -> ViewUpdate {
        loop {
            match self.next_raw() {
                ViewUpdate::Time { .. } => {}
                other => return other,
            }
        }
    }

    fn next_raw(&mut self) -> ViewUpdate {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match self.updates.try_recv() {
                Ok(update) => return update,
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                    assert!(Instant::now() < deadline, "timed out waiting for an update");
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("update channel closed: {e}"),
            }
        }
    }

    /// Reads updates until `pred` yields a value; returns it with the skipped updates.
    fn until<T>(&mut self, mut pred: impl FnMut(&ViewUpdate) -> Option<T>) -> (T, Vec<ViewUpdate>) {
        let mut skipped = Vec::new();
        loop {
            let update = self.next();
            match pred(&update) {
                Some(v) => return (v, skipped),
                None => skipped.push(update),
            }
        }
    }

    fn until_message(&mut self, text: &str) -> Vec<ViewUpdate> {
        self.until(|u| matches!(u, ViewUpdate::SystemMessage(m) if m == text).then_some(()))
            .1
    }

    fn send(&self, action: ClientAction) {
        self.actions.try_send(action).unwrap();
    }

    fn move_to(&self, x: f64) {
        self.send(ClientAction::Move {
            position: Some(Position {
                x,
                y: -60.0,
                z: 0.5,
            }),
            rotation: None,
            on_ground: true,
        });
    }
}

/// Walks from the spawn to x = 16.5 in steps of 4 blocks.
fn walk_to_16(c: &Client) {
    for x in [4.5, 8.5, 12.5, 16.5] {
        c.move_to(x);
    }
}

fn wait_for_count(server: &ServerHandle, expected: u32) {
    let deadline = Instant::now() + TIMEOUT;
    while server.player_count() != expected {
        assert!(
            Instant::now() < deadline,
            "player count never reached {expected}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn dist2(p: ChunkPos, c: ChunkPos) -> i32 {
    (p.x - c.x).pow(2) + (p.z - c.z).pow(2)
}

#[test]
fn join_sequence_and_nearest_first_chunks() {
    let server = start(5, 8);
    let mut c = join(&server, "alice", 3);
    match c.next_raw() {
        ViewUpdate::Join(info) => {
            assert_eq!(info.view_distance, 3);
            assert_eq!(info.max_players, 5);
            assert_eq!(info.dimension, "minecraft:overworld");
            assert_eq!(info.position, CoreConfig::default().spawn);
        }
        other => panic!("first update must be Join, got {other:?}"),
    }
    // The initial state follows as ordinary updates (nothing is stored: no SetSlot).
    assert!(matches!(c.next_raw(), ViewUpdate::Commands(_)));
    assert!(matches!(c.next_raw(), ViewUpdate::Time { .. }));
    assert!(matches!(
        c.next_raw(),
        ViewUpdate::Health { health, food, .. } if health == MAX_HEALTH && food == MAX_FOOD
    ));
    assert!(matches!(c.next_raw(), ViewUpdate::HeldSlot(0)));
    // The world border of the dimension.
    assert!(matches!(c.next_raw(), ViewUpdate::Border(_)));
    match c.next() {
        ViewUpdate::PlayerListAdd(entries) => {
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].profile.name, "alice");
        }
        other => panic!("expected PlayerListAdd, got {other:?}"),
    }
    assert!(matches!(
        c.next(),
        ViewUpdate::EntitySkinParts { parts: 0x7f, .. }
    ));
    // The tick manager state and the recipe book settings precede the recipes.
    assert!(matches!(
        c.next(),
        ViewUpdate::TickingState { frozen: false, .. }
    ));
    assert!(matches!(c.next(), ViewUpdate::TickingStep(0)));
    assert!(matches!(c.next(), ViewUpdate::RecipeBookSettings(_)));
    assert!(
        matches!(c.next(), ViewUpdate::RecipeBookAdd { initial: true, recipes } if recipes.is_empty())
    );
    assert!(matches!(
        c.next(),
        ViewUpdate::CenterChunk(ChunkPos { x: 0, z: 0 })
    ));
    // The view is acquired asynchronously, so the join message may arrive in between.
    let mut loaded = Vec::new();
    let mut joined_message = false;
    while loaded.len() < 49 {
        match c.next() {
            ViewUpdate::ChunkLoad(chunk) => loaded.push(chunk.pos),
            ViewUpdate::SystemMessage(m) => {
                assert_eq!(m, "alice joined the game");
                joined_message = true;
            }
            // The crafting table recipe is unlocked on the first tick.
            ViewUpdate::RecipeBookAdd { .. } => {}
            other => panic!("expected ChunkLoad, got {other:?}"),
        }
    }
    let center = ChunkPos { x: 0, z: 0 };
    assert_eq!(loaded[0], center);
    assert!(
        loaded
            .windows(2)
            .all(|w| dist2(w[0], center) <= dist2(w[1], center))
    );
    let unique: std::collections::HashSet<_> = loaded.iter().collect();
    assert_eq!(unique.len(), 49);
    assert!(loaded.iter().all(|p| p.x.abs() <= 3 && p.z.abs() <= 3));
    if !joined_message {
        assert_eq!(c.next().clone_message(), "alice joined the game");
    }
    assert_eq!(server.player_count(), 1);
    assert_eq!(server.max_players(), 5);
}

/// The kind of an update, for order assertions (never formats a chunk).
fn kind(u: &ViewUpdate) -> &'static str {
    match u {
        ViewUpdate::Join(_) => "Join",
        ViewUpdate::Commands(_) => "Commands",
        ViewUpdate::Time { .. } => "Time",
        ViewUpdate::Difficulty(_) => "Difficulty",
        ViewUpdate::SpawnPosition { .. } => "SpawnPosition",
        ViewUpdate::Health { .. } => "Health",
        ViewUpdate::HeldSlot(_) => "HeldSlot",
        ViewUpdate::Border(_) => "Border",
        ViewUpdate::SetSlot { .. } => "SetSlot",
        ViewUpdate::PlayerListAdd(_) => "PlayerListAdd",
        ViewUpdate::EntitySkinParts { .. } => "EntitySkinParts",
        ViewUpdate::RecipeBookAdd { initial: true, .. } => "InitialRecipeBook",
        ViewUpdate::CenterChunk(_) => "CenterChunk",
        ViewUpdate::ChunkLoad(_) => "ChunkLoad",
        ViewUpdate::SystemMessage(_) => "SystemMessage",
        ViewUpdate::TickingState { .. } => "TickingState",
        ViewUpdate::TickingStep(_) => "TickingStep",
        ViewUpdate::RecipeBookSettings(_) => "RecipeBookSettings",
        _ => "other",
    }
}

#[test]
fn a_join_delivers_join_commands_time_health_and_held_slot_in_order_before_the_first_chunk() {
    let server = start(5, 4);
    let mut c = join(&server, "alice", 2);
    let mut before_chunks = Vec::new();
    loop {
        let u = c.next_raw();
        if matches!(u, ViewUpdate::ChunkLoad(_)) {
            break;
        }
        before_chunks.push(kind(&u));
    }
    // The player list and local skin layers are announced before chunk tracking starts.
    assert!(
        before_chunks.starts_with(&[
            "Join",
            "Commands",
            "Time",
            "Health",
            "HeldSlot",
            "Border",
            "PlayerListAdd",
            "EntitySkinParts",
            "TickingState",
            "TickingStep",
            "RecipeBookSettings",
            "InitialRecipeBook",
        ]),
        "got {before_chunks:?}"
    );
    assert!(
        before_chunks[12..]
            .iter()
            .all(|k| matches!(*k, "CenterChunk" | "SystemMessage" | "other")),
        "got {before_chunks:?}"
    );
    assert!(before_chunks.contains(&"CenterChunk"));
}

#[test]
fn time_keeps_arriving_every_second() {
    let server = start(5, 2);
    let mut c = join(&server, "alice", 2);
    let mut ages = Vec::new();
    let mut days = Vec::new();
    while ages.len() < 3 {
        if let ViewUpdate::Time {
            world_age,
            time_of_day,
            ..
        } = c.next_raw()
        {
            ages.push(world_age);
            days.push(time_of_day);
        }
    }
    for w in ages.windows(2) {
        assert!(w[1] > w[0], "the world age advances: {ages:?}");
        assert!(w[1] - w[0] <= 20, "at least every 20 ticks: {ages:?}");
    }
    assert!(days.windows(2).all(|w| w[1] >= w[0]), "{days:?}");
}

trait CloneMessage {
    fn clone_message(self) -> String;
}
impl CloneMessage for ViewUpdate {
    fn clone_message(self) -> String {
        match self {
            ViewUpdate::SystemMessage(m) => m,
            other => panic!("expected SystemMessage, got {other:?}"),
        }
    }
}

#[test]
fn view_distance_is_clamped() {
    let server = start(5, 4);
    let mut c = join(&server, "alice", 32);
    let ViewUpdate::Join(info) = c.next() else {
        panic!()
    };
    assert_eq!(info.view_distance, 4);
    let mut low = join(&server, "bob", 0);
    let ViewUpdate::Join(info) = low.next() else {
        panic!()
    };
    assert_eq!(info.view_distance, 2);
}

/// Reads until the join message and `n` chunk loads arrived (their order is not fixed).
fn until_joined_and_loaded(c: &mut Client, name: &str, n: usize) {
    let message = format!("{name} joined the game");
    let (mut loads, mut joined) = (0, false);
    while loads < n || !joined {
        match c.next() {
            ViewUpdate::ChunkLoad(_) => loads += 1,
            ViewUpdate::SystemMessage(m) if m == message => joined = true,
            // The rest of the initial state, the list entry and the view centre.
            _ => {}
        }
    }
}

#[test]
fn crossing_a_chunk_border_loads_and_unloads() {
    let server = start(5, 8);
    let mut c = join(&server, "alice", 2);
    until_joined_and_loaded(&mut c, "alice", 25);

    // Movement before `Loaded` is ignored, so this must not produce a CenterChunk.
    c.move_to(100.5);
    c.send(ClientAction::Loaded);
    // Steps of a walking speed; the speed check measures from the start of the tick.
    walk_to_16(&c);
    let ViewUpdate::CenterChunk(center) = c.next() else {
        panic!("expected CenterChunk")
    };
    assert_eq!(center, ChunkPos { x: 1, z: 0 });
    let mut unloaded = Vec::new();
    let mut loaded = Vec::new();
    for _ in 0..5 {
        let ViewUpdate::ChunkUnload(pos) = c.next() else {
            panic!("expected ChunkUnload")
        };
        unloaded.push(pos);
    }
    for _ in 0..5 {
        let ViewUpdate::ChunkLoad(chunk) = c.next() else {
            panic!("expected ChunkLoad")
        };
        loaded.push(chunk.pos);
    }
    assert!(unloaded.iter().all(|p| p.x == -2 && p.z.abs() <= 2));
    assert!(loaded.iter().all(|p| p.x == 3 && p.z.abs() <= 2));
    assert_eq!(loaded[0], ChunkPos { x: 3, z: 0 });

    // Moving inside the same chunk sends nothing: the next update is the chat echo.
    c.move_to(17.5);
    c.send(ClientAction::Chat("hi".into()));
    assert_eq!(c.next().clone_message(), "<alice> hi");
}

#[test]
fn non_finite_movement_is_ignored() {
    let server = start(5, 8);
    let mut c = join(&server, "alice", 2);
    c.until_message("alice joined the game");
    c.send(ClientAction::Loaded);
    c.send(ClientAction::Move {
        position: Some(Position {
            x: f64::NAN,
            y: 0.0,
            z: 0.0,
        }),
        rotation: None,
        on_ground: true,
    });
    c.send(ClientAction::Move {
        position: None,
        rotation: Some(Rotation {
            yaw: f32::INFINITY,
            pitch: 0.0,
        }),
        on_ground: true,
    });
    walk_to_16(&c);
    let (center, _) = c.until(|u| match u {
        ViewUpdate::CenterChunk(p) => Some(*p),
        _ => None,
    });
    assert_eq!(center, ChunkPos { x: 1, z: 0 });
}

#[test]
fn view_distance_action_reevaluates() {
    let server = start(5, 8);
    let mut c = join(&server, "alice", 2);
    let skipped = c.until_message("alice joined the game");
    let early = skipped
        .iter()
        .filter(|u| matches!(u, ViewUpdate::ChunkLoad(_)))
        .count();
    c.send(ClientAction::ViewDistance(4));
    // Chunks arrive a few per tick: 81 loads in all (the first 25 from the join), and the
    // view distance update precedes the loads that follow from it.
    let mut loads = early;
    let mut announced = false;
    while loads < 81 {
        match c.next() {
            ViewUpdate::ChunkLoad(_) => loads += 1,
            ViewUpdate::ViewDistance(4) => announced = true,
            ViewUpdate::RecipeBookAdd { .. } => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(announced);
    c.send(ClientAction::ViewDistance(2));
    assert!(matches!(c.next(), ViewUpdate::ViewDistance(2)));
    for _ in 0..56 {
        assert!(matches!(c.next(), ViewUpdate::ChunkUnload(_)));
    }
}

#[test]
fn duplicate_login_and_server_full_are_rejected() {
    let server = start(2, 4);
    let uuid = fresh_uuid();
    let a = try_join_as(&server, "alice", uuid, 2).unwrap();
    assert_eq!(
        try_join_as(&server, "alice2", uuid, 2).err(),
        Some(JoinError::DuplicateLogin)
    );
    let _b = join(&server, "bob", 2);
    assert_eq!(
        try_join_as(&server, "carol", fresh_uuid(), 2).err(),
        Some(JoinError::ServerFull)
    );
    // The join reply comes before the player data is read; the count follows once both
    // players are in the world (a pending join already takes its slot, as carol saw).
    wait_for_count(&server, 2);
    drop(a);
}

#[test]
fn second_player_updates_both_lists() {
    let server = start(5, 4);
    let mut a = join(&server, "alice", 2);
    a.until_message("alice joined the game");
    let mut b = join(&server, "bob", 2);

    let (entries, _) = b.until(|u| match u {
        ViewUpdate::PlayerListAdd(e) => Some(e.clone()),
        _ => None,
    });
    let names: Vec<_> = entries.iter().map(|e| e.profile.name.as_str()).collect();
    assert_eq!(names, ["alice", "bob"]);

    let (entries, _) = a.until(|u| match u {
        ViewUpdate::PlayerListAdd(e) => Some(e.clone()),
        _ => None,
    });
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].profile.uuid, b.uuid);
    a.until_message("bob joined the game");
    b.until_message("bob joined the game");
}

#[test]
fn chat_reaches_everyone() {
    let server = start(5, 4);
    let mut a = join(&server, "alice", 2);
    let mut b = join(&server, "bob", 2);
    a.until_message("bob joined the game");
    b.until_message("bob joined the game");
    a.send(ClientAction::Chat("hello".into()));
    a.until_message("<alice> hello");
    b.until_message("<alice> hello");
}

#[test]
fn disconnect_removes_the_player() {
    let server = start(5, 4);
    let mut a = join(&server, "alice", 2);
    let b = join(&server, "bob", 2);
    a.until_message("bob joined the game");
    let bob = b.uuid;
    b.send(ClientAction::Disconnected);
    let (removed, _) = a.until(|u| match u {
        ViewUpdate::PlayerListRemove(ids) => Some(ids.clone()),
        _ => None,
    });
    assert_eq!(removed, vec![bob]);
    assert_eq!(a.next().clone_message(), "bob left the game");
    wait_for_count(&server, 1);
}

#[test]
fn dropped_channels_count_as_disconnect() {
    let server = start(5, 4);
    let mut a = join(&server, "alice", 2);
    let b = join(&server, "bob", 2);
    let c = join(&server, "carol", 2);
    a.until_message("carol joined the game");

    // Dropping the action sender is a disconnect.
    drop(b);
    a.until_message("bob left the game");
    wait_for_count(&server, 2);

    // A closed update channel is noticed on the next send.
    let Client {
        actions, updates, ..
    } = c;
    drop(updates);
    a.send(ClientAction::Chat("anyone?".into()));
    a.until_message("carol left the game");
    wait_for_count(&server, 1);
    drop(actions);
}

#[test]
fn shutdown_disconnects_everyone_and_ends_the_thread() {
    let server = start(5, 4);
    let mut a = join(&server, "alice", 2);
    a.until_message("alice joined the game");
    server.shutdown();
    let (reason, _) = a.until(|u| match u {
        ViewUpdate::Disconnect { reason } => Some(reason.clone()),
        _ => None,
    });
    assert!(!reason.is_empty());
    server.wait();
    assert!(server.is_finished());
    assert_eq!(server.player_count(), 0);
    assert_eq!(
        try_join_as(&server, "late", fresh_uuid(), 2).err(),
        Some(JoinError::ShuttingDown)
    );
}

#[test]
fn players_see_each_other_move_swing_and_leave() {
    let server = start(5, 4);
    let mut a = join(&server, "alice", 2);
    let mut b = join(&server, "bob", 2);
    a.send(ClientAction::Loaded);
    b.send(ClientAction::Loaded);

    // The profile is announced before the entity, for both players.
    let (bob_entity, skipped) = a.until(|u| match u {
        ViewUpdate::EntitySpawn(s) => Some(s.clone()),
        _ => None,
    });
    assert!(skipped.iter().any(
        |u| matches!(u, ViewUpdate::PlayerListAdd(e) if e.iter().any(|e| e.profile.uuid == b.uuid))
    ));
    assert_eq!(bob_entity.kind, EntityKind::Player);
    assert_eq!(bob_entity.uuid, b.uuid);
    let (alice_entity, skipped) = b.until(|u| match u {
        ViewUpdate::EntitySpawn(s) => Some(s.clone()),
        _ => None,
    });
    assert!(skipped.iter().any(
        |u| matches!(u, ViewUpdate::PlayerListAdd(e) if e.iter().any(|e| e.profile.uuid == a.uuid))
    ));
    assert_eq!(alice_entity.kind, EntityKind::Player);
    assert_eq!(alice_entity.uuid, a.uuid);
    assert_ne!(alice_entity.entity_id, bob_entity.entity_id);

    b.move_to(3.5);
    let (moved, _) = a.until(|u| match u {
        ViewUpdate::EntityMove {
            entity_id,
            position,
            ..
        } => Some((*entity_id, *position)),
        _ => None,
    });
    assert_eq!(moved.0, bob_entity.entity_id);
    assert_eq!(moved.1.x, 3.5);

    b.send(ClientAction::SwingArm);
    let (swinger, _) = a.until(|u| match u {
        ViewUpdate::EntitySwing { entity_id, .. } => Some(*entity_id),
        _ => None,
    });
    assert_eq!(swinger, bob_entity.entity_id);

    drop(b);
    let (gone, _) = a.until(|u| match u {
        ViewUpdate::EntityDespawn(ids) => Some(ids.clone()),
        _ => None,
    });
    assert_eq!(gone, vec![bob_entity.entity_id]);
}

/// A storage that outlives the server using it, to act as the disk across a restart.
#[derive(Clone, Default)]
struct SharedStorage(
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<(i32, i32), composter_world::Chunk>>>,
);

impl composter_world::ChunkStorage for SharedStorage {
    fn load(&mut self, pos: ChunkPos) -> Result<Option<composter_world::Chunk>, composter_world::StorageError> {
        Ok(self.0.lock().unwrap().get(&(pos.x, pos.z)).cloned())
    }

    fn save(&mut self, chunk: &composter_world::Chunk) -> Result<(), composter_world::StorageError> {
        self.0
            .lock()
            .unwrap()
            .insert((chunk.pos.x, chunk.pos.z), chunk.clone());
        Ok(())
    }

    fn flush(&mut self) -> Result<(), composter_world::StorageError> {
        Ok(())
    }
}

fn creative(max_view_distance: u8) -> CoreConfig {
    CoreConfig {
        default_game_mode: GameMode::Creative,
        max_view_distance,
        ..CoreConfig::default()
    }
}

#[test]
fn placed_blocks_survive_a_server_restart() {
    let storage = SharedStorage::default();
    let stone = composter_data::items::id("minecraft:stone").unwrap();
    let stone_state = composter_data::items::block_state(stone).unwrap();
    let target = composter_world::BlockPos::new(3, -60, 0);

    let server = Server::spawn_with_storage(
        creative(3),
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
    );
    let mut a = join(&server, "alice", 3);
    // The chunk must be there before the placement is attempted.
    a.until(|u| match u {
        ViewUpdate::ChunkLoad(c) if c.pos == (ChunkPos { x: 0, z: 0 }) => Some(()),
        _ => None,
    });
    a.send(ClientAction::Loaded);
    a.send(ClientAction::CreativeSetSlot {
        slot: Slot::Inventory(0),
        item: Some(ItemStack::new(stone, 1)),
    });
    a.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: composter_world::BlockPos::new(3, -61, 0),
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    let (change, _) = a.until(|u| match u {
        ViewUpdate::BlockChange { pos, state } => Some((*pos, *state)),
        _ => None,
    });
    assert_eq!(change, (target, stone_state));
    server.shutdown();
    server.wait();
    drop(a);
    assert!(
        storage.0.lock().unwrap().contains_key(&(0, 0)),
        "the edited chunk was written at shutdown"
    );

    let server =
        Server::spawn_with_storage(creative(3), Arc::new(FlatGenerator), Box::new(storage));
    let mut b = join(&server, "bob", 3);
    let (chunk, _) = b.until(|u| match u {
        ViewUpdate::ChunkLoad(c) if c.pos == (ChunkPos { x: 0, z: 0 }) => Some(c.clone()),
        _ => None,
    });
    assert_eq!(chunk.get_block(3, -60, 0), stone_state);
    server.shutdown();
    server.wait();
}

/// Player, world and operator data that outlives the server using it (the disk).
#[derive(Default)]
struct StateInner {
    players: HashMap<Uuid, PlayerData>,
    world: Option<WorldData>,
    ops: Vec<OpEntry>,
    player_saves: usize,
    world_saves: usize,
}

#[derive(Clone, Default)]
struct SharedState(Arc<Mutex<StateInner>>);

impl StateStorage for SharedState {
    fn load_player(&mut self, uuid: Uuid) -> Result<Option<PlayerData>, composter_world::StorageError> {
        Ok(self.0.lock().unwrap().players.get(&uuid).cloned())
    }

    fn save_player(
        &mut self,
        uuid: Uuid,
        data: &PlayerData,
    ) -> Result<(), composter_world::StorageError> {
        let mut inner = self.0.lock().unwrap();
        inner.player_saves += 1;
        inner.players.insert(uuid, data.clone());
        Ok(())
    }

    fn load_world(&mut self) -> Result<Option<WorldData>, composter_world::StorageError> {
        Ok(self.0.lock().unwrap().world.clone())
    }

    fn save_world(&mut self, data: &WorldData) -> Result<(), composter_world::StorageError> {
        let mut inner = self.0.lock().unwrap();
        inner.world_saves += 1;
        inner.world = Some(data.clone());
        Ok(())
    }

    fn load_ops(&mut self) -> Result<Vec<OpEntry>, composter_world::StorageError> {
        Ok(self.0.lock().unwrap().ops.clone())
    }

    fn save_ops(&mut self, ops: &[OpEntry]) -> Result<(), composter_world::StorageError> {
        self.0.lock().unwrap().ops = ops.to_vec();
        Ok(())
    }
}

fn persistent(state: &SharedState, storage: &SharedStorage) -> ServerHandle {
    Server::builder(creative(3))
        .state_storage(Box::new(state.clone()))
        .storage(Box::new(storage.clone()))
        .spawn()
}

/// The updates before the first chunk of a fresh join.
fn preface(c: &mut Client) -> Vec<ViewUpdate> {
    let mut out = Vec::new();
    loop {
        let u = c.next_raw();
        if matches!(u, ViewUpdate::ChunkLoad(_)) {
            return out;
        }
        out.push(u);
    }
}

/// Plays one session: collects stone, walks, selects a slot; returns after the core confirmed
/// that it handled all of it.
fn play(c: &mut Client, stone: u32) {
    c.send(ClientAction::Loaded);
    c.send(ClientAction::CreativeSetSlot {
        slot: Slot::Inventory(3),
        item: Some(ItemStack::new(stone, 7)),
    });
    c.send(ClientAction::SetHeldSlot(3));
    c.move_to(6.5);
    c.send(ClientAction::Sync(77));
    c.until(|u| matches!(u, ViewUpdate::Synced(77)).then_some(()));
}

/// Asserts that a fresh join of the stored player gets what `play` left behind.
fn assert_restored(updates: &[ViewUpdate], stone: u32) {
    let ViewUpdate::Join(info) = &updates[0] else {
        panic!("first update must be Join")
    };
    assert_eq!(
        info.position,
        Position {
            x: 6.5,
            y: -60.0,
            z: 0.5
        }
    );
    assert!(
        updates.iter().any(|u| matches!(u, ViewUpdate::HeldSlot(3))),
        "the held slot is restored"
    );
    let slots: Vec<_> = updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::SetSlot { slot, item } => Some((*slot, item.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        slots,
        vec![(Slot::Inventory(3), Some(ItemStack::new(stone, 7)))]
    );
}

#[test]
fn a_players_inventory_and_position_survive_quit_and_rejoin() {
    let stone = composter_data::items::id("minecraft:stone").unwrap();
    let (state, storage) = (SharedState::default(), SharedStorage::default());
    let server = persistent(&state, &storage);
    let uuid = fresh_uuid();

    let mut a = try_join_as(&server, "alice", uuid, 2).unwrap();
    // Nothing stored yet: a fresh player.
    assert!(
        !preface(&mut a)
            .iter()
            .any(|u| matches!(u, ViewUpdate::SetSlot { .. }))
    );
    play(&mut a, stone);
    a.send(ClientAction::Disconnected);
    wait_for_count(&server, 0);
    // The count drops when the write is queued; the I/O thread performs it a moment later.
    let deadline = Instant::now() + TIMEOUT;
    while !state.0.lock().unwrap().players.contains_key(&uuid) {
        assert!(Instant::now() < deadline, "the quit's write never happened");
        std::thread::sleep(Duration::from_millis(1));
    }

    // At once, on the same server: the quit's write is what the rejoin reads.
    let mut b = try_join_as(&server, "alice", uuid, 2).unwrap();
    assert_restored(&preface(&mut b), stone);
    server.shutdown();
    server.wait();
}

#[test]
fn a_players_inventory_and_position_survive_a_server_restart_and_shutdown_saves_them() {
    let stone = composter_data::items::id("minecraft:stone").unwrap();
    let (state, storage) = (SharedState::default(), SharedStorage::default());
    let server = persistent(&state, &storage);
    let uuid = fresh_uuid();

    let mut a = try_join_as(&server, "alice", uuid, 2).unwrap();
    play(&mut a, stone);
    // The player is still online (and no autosave is due) when the server is stopped.
    assert_eq!(server.player_count(), 1);
    server.shutdown();
    let (reason, _) = a.until(|u| match u {
        ViewUpdate::Disconnect { reason } => Some(reason.clone()),
        _ => None,
    });
    assert!(!reason.is_empty());
    server.wait();
    {
        let inner = state.0.lock().unwrap();
        assert!(inner.players.contains_key(&uuid), "saved at shutdown");
        assert!(inner.world.is_some(), "the world data is saved at shutdown");
        assert!(inner.player_saves >= 1 && inner.world_saves >= 1);
    }

    let server = persistent(&state, &storage);
    let mut b = try_join_as(&server, "alice", uuid, 2).unwrap();
    assert_restored(&preface(&mut b), stone);
    server.shutdown();
    server.wait();
}

#[test]
fn the_world_clock_survives_a_restart() {
    let (state, storage) = (SharedState::default(), SharedStorage::default());
    let server = persistent(&state, &storage);
    let mut a = join(&server, "alice", 2);
    // Let the world run for a while: the second `Time` is at least ~20 ticks after the first.
    let mut ages = Vec::new();
    while ages.len() < 2 {
        if let ViewUpdate::Time { world_age, .. } = a.next_raw() {
            ages.push(world_age);
        }
    }
    let seen = ages[1];
    assert!(seen > ages[0]);
    server.shutdown();
    server.wait();

    let server = persistent(&state, &storage);
    let mut b = join(&server, "bob", 2);
    let first = loop {
        if let ViewUpdate::Time { world_age, .. } = b.next_raw() {
            break world_age;
        }
    };
    assert!(
        first >= seen,
        "the world age went back from {seen} to {first}"
    );
    server.shutdown();
    server.wait();
}

/// Turns away one name at login.
struct Gatekeeper;

impl Extension for Gatekeeper {
    fn on_event(&mut self, _api: &mut dyn CoreApi, event: &mut Event) {
        if let Event::PlayerLogin { profile, refuse } = event
            && profile.name == "mallory"
        {
            *refuse = Some("go away".to_string());
        }
    }
}

#[test]
fn an_extension_can_refuse_a_login_and_the_refused_one_takes_no_slot() {
    let config = CoreConfig {
        max_players: 1,
        ..CoreConfig::default()
    };
    let server = Server::builder(config)
        .extension(Box::new(Gatekeeper))
        .spawn();
    assert_eq!(
        try_join_as(&server, "mallory", fresh_uuid(), 2).err(),
        Some(JoinError::Refused("go away".to_string()))
    );
    assert_eq!(server.player_count(), 0);
    // The only slot is still free.
    let mut alice = join(&server, "alice", 2);
    assert!(matches!(alice.next(), ViewUpdate::Join(_)));
    server.shutdown();
    server.wait();
}

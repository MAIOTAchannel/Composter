//! Tests of the game core, driven tick by tick without a tick thread.
//!
//! The harness here is shared by every test module: a fake frontend ([`Client`]) holding the
//! two channel ends of a [`PlayerConnection`], in-memory storages with injectable failures
//! ([`MemStorage`], [`MemState`]), and a recording extension ([`Script`]).
//!
//! The chunk pipeline is asynchronous, so tests drive it with [`step`] (wait until every
//! request in flight is answered, then run one tick: results are applied at the start of the
//! tick, exactly as in production) and [`settle`] (steps until every player's view is complete
//! and nothing is outstanding).

pub(super) use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
pub(super) use std::sync::{Arc, Condvar, Mutex};

pub(super) use composter_world::persist::{
    NullStateStorage, OpEntry, PlayerData, StateStorage, WorldData,
};
pub(super) use composter_world::{
    BlockPos, BlockState, Chunk, ChunkGenerator, ChunkPos, ChunkStorage, FlatGenerator,
    NullStorage, StorageError,
};
pub(super) use tokio::sync::mpsc::error::TryRecvError;
pub(super) use tokio::sync::mpsc::{Receiver, Sender};
pub(super) use tokio::sync::oneshot;
pub(super) use uuid::Uuid;

pub(super) use super::*;
pub(super) use crate::extension::{CommandSource, CoreApi, Event, Extension};
pub(super) use crate::session::{
    Edition, EntityKind, Face, Hand, JoinError, JoinRequest, PlayerProfile, Slot, Velocity,
};

mod advancement_triggers;
mod advancements;
mod allay;
mod api_events;
mod attributes;
mod beds_respawn;
mod bell;
mod block_items;
mod block_misc;
mod blocks;
mod bukkit12;
mod bukkit14;
mod bukkit6;
mod bukkit7;
mod bukkit8;
mod bukkit9;
mod campfire;
mod cats;
mod circuit_persistence;
mod combat;
mod command_blocks;
mod structure_blocks;
mod commands;
mod commands2;
mod commands3;
mod commands4;
mod candles;
mod trample;
mod composter;
mod connection_events;
mod containers;
mod copper;
mod core_events;
mod crafter;
mod dimensions;
mod effects;
mod enchant_effects;
mod enchanting;
mod end_fight;
mod ender;
mod ender_eye;
mod entity_life;
mod entity_storage;
mod experience;
mod explore_maps;
mod extension;
mod falling;
mod fire_explosions;
mod fireworks;
mod fishing;
mod fluids;
mod freezing;
mod functions;
mod gameplay_events;
mod entity_contact;
mod gamerules;
mod glide;
mod goat;
mod hanging;
mod hazards;
mod health;
mod hoppers;
mod hunger;
mod interactions;
mod inventory;
mod items;
mod jukebox;
mod light;
mod loot_functions;
mod mining;
mod misc_gaps;
mod mobs;
mod mobs2;
mod mobs5;
mod mobs6;
mod mobs7;
mod noteblock;
mod packet_requests;
mod parrot;
mod persist;
mod place;
mod place_command;
mod projectile_breaks;
mod projectiles;
mod raids;
mod ranged;
mod robustness;
mod sculk;
mod server_misc_events;
mod session;
mod signs;
mod spawners;
mod spawning;
mod stands;
mod stations;
mod stats;
mod storage;
mod structures;
mod taming;
mod target_block;
mod tick_oracle;
mod entity_oracle;
mod mob_physics;
mod entity_fixes;
mod totem;
mod trial_vault;
mod vehicles;
mod bukkit_vehicles;
mod vehicle_containers;
mod village_life;
mod villagers;
mod weather;
mod wildlife;
mod windcharge;
mod world_client_events;
mod worlds;
mod server_settings;

/// The fake frontend of one player.
pub(super) struct Client {
    pub(super) uuid: Uuid,
    pub(super) actions: Sender<ClientAction>,
    pub(super) updates: Receiver<ViewUpdate>,
}

impl Client {
    pub(super) fn send(&self, action: ClientAction) {
        self.actions.try_send(action).unwrap();
    }

    pub(super) fn mv(&self, x: f64) {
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

    /// Walks in steps below the speed limit.
    pub(super) fn walk_to(&self, from: f64, to: f64) {
        let mut x = from;
        while x < to {
            x = (x + 8.0).min(to);
            self.mv(x);
        }
    }

    pub(super) fn drain(&mut self) -> Vec<ViewUpdate> {
        let mut out = Vec::new();
        while let Ok(u) = self.updates.try_recv() {
            out.push(u);
        }
        out
    }
}

pub(super) fn config(max_players: u32, max_view_distance: u8) -> CoreConfig {
    CoreConfig {
        max_players,
        max_view_distance,
        worker_threads: 2,
        // Tests that care about autosave set it themselves.
        autosave_ticks: 0,
        ..CoreConfig::default()
    }
}

pub(super) fn shared(max_players: u32) -> Arc<Shared> {
    Arc::new(Shared {
        player_count: AtomicU32::new(0),
        preload: tokio::sync::watch::channel(None).0,
        max_players,
        finished: AtomicBool::new(false),
        panicked: AtomicBool::new(false),
    })
}

/// A flat-world game without persistence.
pub(super) fn game(max_players: u32, max_view_distance: u8) -> Game {
    game_with(
        config(max_players, max_view_distance),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    )
}

pub(super) fn game_with(
    config: CoreConfig,
    generator: Arc<dyn ChunkGenerator>,
    storage: Box<dyn ChunkStorage>,
    state: Box<dyn StateStorage>,
) -> Game {
    let max_players = config.max_players;
    let mut game = Game::new(config, generator, storage, state, shared(max_players));
    // Most tests are about something else: whole views requested at once, free walking within
    // a tick. `strict_game` keeps the real limits.
    game.chunk_load_cap = usize::MAX;
    game.chunks.apply_cap = usize::MAX;
    game.per_packet_moves = true;
    game
}

/// A game with the real movement and chunk-request limits.
pub(super) fn strict_game(max_players: u32, max_view_distance: u8) -> Game {
    let mut g = game(max_players, max_view_distance);
    g.chunk_load_cap = MAX_OUTSTANDING_CHUNKS;
    g.chunks.apply_cap = MAX_CHUNK_APPLIES_PER_TICK;
    g.per_packet_moves = false;
    g
}

/// Waits for every chunk/player request in flight, then runs one tick.
pub(super) fn step(g: &mut Game) {
    for dim in g.world_dims() {
        g.enter(dim);
        assert!(g.chunks.wait_idle(), "the storage threads answered in time");
    }
    g.enter(composter_world::Dimension::Overworld);
    g.tick();
}

/// Whether any player still has chunks to acquire or any result is outstanding.
fn busy(g: &Game) -> bool {
    g.chunks.outstanding_jobs() > 0
        || g.slots
            .iter()
            .flatten()
            .any(|s| s.chunks.outstanding_jobs() > 0)
        || !g.pending_joins.is_empty()
        || g.players
            .iter()
            .any(|p| !p.closing && (p.view_dirty || !p.pending_chunks.is_empty()))
}

/// Steps (at least once) until every view is complete and nothing is outstanding. Returns the
/// number of ticks run.
pub(super) fn settle(g: &mut Game) -> usize {
    let mut ticks = 0;
    loop {
        step(g);
        ticks += 1;
        if !busy(g) || ticks >= 400 {
            break;
        }
    }
    assert!(!busy(g), "the world settles");
    ticks
}

pub(super) fn profile(name: &str, uuid: Uuid) -> PlayerProfile {
    PlayerProfile {
        uuid,
        name: name.to_string(),
        edition: Edition::Java,
        properties: vec![],
        skin: None,
        bedrock_skin: None,
        skin_parts: crate::session::ALL_SKIN_PARTS,
    }
}

pub(super) fn fresh_uuid() -> Uuid {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    // Keep generated test UUIDs in a dedicated high range so they never collide with
    // small literal `Uuid::from_u128(...)` sentinels used across the test suite.
    const BASE: u128 = 0x7e57_0000_0000_0000_0000_0000_0000_0000;
    Uuid::from_u128(BASE | u128::from(NEXT.fetch_add(1, Ordering::Relaxed)))
}

/// Asks to join and runs the second phase of the join (the player data is read) without
/// ticking: the player is online afterwards, its view not yet filled.
pub(super) fn try_join_as(
    g: &mut Game,
    name: &str,
    uuid: Uuid,
    view_distance: u8,
) -> Result<Client, JoinError> {
    let (reply, mut rx) = oneshot::channel();
    g.join(JoinRequest {
        address: None,
        profile: profile(name, uuid),
        view_distance,
        reply,
    });
    let connection = rx.try_recv().expect("reply")?;
    assert!(g.chunks.wait_idle());
    g.apply_results();
    Ok(Client {
        uuid,
        actions: connection.actions,
        updates: connection.updates,
    })
}

pub(super) fn join_as(g: &mut Game, name: &str, uuid: Uuid, view_distance: u8) -> Client {
    try_join_as(g, name, uuid, view_distance).expect("join accepted")
}

pub(super) fn join(g: &mut Game, name: &str, view_distance: u8) -> Client {
    join_as(g, name, fresh_uuid(), view_distance)
}

/// Joined, loaded, view complete, queue drained.
pub(super) fn loaded(g: &mut Game, name: &str, view_distance: u8) -> Client {
    loaded_as(g, name, fresh_uuid(), view_distance)
}

pub(super) fn loaded_as(g: &mut Game, name: &str, uuid: Uuid, view_distance: u8) -> Client {
    let mut c = join_as(g, name, uuid, view_distance);
    c.send(ClientAction::Loaded);
    settle(g);
    c.drain();
    c
}

pub(super) fn is_message(u: &ViewUpdate, text: &str) -> bool {
    matches!(u, ViewUpdate::SystemMessage(m) if m == text)
}

pub(super) fn index_of(g: &Game, c: &Client) -> usize {
    g.players
        .iter()
        .position(|p| p.profile.uuid == c.uuid)
        .expect("player online")
}

pub(super) fn player<'a>(g: &'a Game, c: &Client) -> &'a Player {
    &g.players[index_of(g, c)]
}

pub(super) fn player_mut<'a>(g: &'a mut Game, c: &Client) -> &'a mut Player {
    let i = index_of(g, c);
    &mut g.players[i]
}

// ---- reading what a client received ----

pub(super) fn messages(updates: &[ViewUpdate]) -> Vec<String> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::SystemMessage(m) => Some(m.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn teleports(updates: &[ViewUpdate]) -> Vec<Position> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Teleport { position, .. } => Some(*position),
            _ => None,
        })
        .collect()
}

pub(super) fn disconnects(updates: &[ViewUpdate]) -> Vec<String> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Disconnect { reason } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn block_changes(updates: &[ViewUpdate]) -> Vec<(BlockPos, BlockState)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::BlockChange { pos, state } => Some((*pos, *state)),
            _ => None,
        })
        .collect()
}

pub(super) fn set_slots(updates: &[ViewUpdate]) -> Vec<(Slot, Option<ItemStack>)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::SetSlot { slot, item } => Some((*slot, item.clone())),
            _ => None,
        })
        .collect()
}

pub(super) fn spawn_ids(updates: &[ViewUpdate]) -> Vec<i32> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntitySpawn(s) => Some(s.entity_id),
            _ => None,
        })
        .collect()
}

pub(super) fn despawned(updates: &[ViewUpdate]) -> Vec<i32> {
    updates
        .iter()
        .flat_map(|u| match u {
            ViewUpdate::EntityDespawn(ids) => ids.clone(),
            _ => Vec::new(),
        })
        .collect()
}

pub(super) fn chunk_loads(updates: &[ViewUpdate]) -> Vec<ChunkPos> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::ChunkLoad(c) => Some(c.pos),
            _ => None,
        })
        .collect()
}

pub(super) fn chunk_unloads(updates: &[ViewUpdate]) -> Vec<ChunkPos> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::ChunkUnload(p) => Some(*p),
            _ => None,
        })
        .collect()
}

pub(super) fn light_updates(updates: &[ViewUpdate]) -> Vec<ChunkPos> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::LightUpdate(c) => Some(c.pos),
            _ => None,
        })
        .collect()
}

// ---- items ----

pub(super) fn item_id(name: &str) -> u32 {
    composter_data::items::id(name).unwrap_or_else(|| panic!("unknown item {name}"))
}

pub(super) fn stack(name: &str, count: u8) -> ItemStack {
    ItemStack::new(item_id(name), count)
}

pub(super) fn some_stack(name: &str, count: u8) -> Option<ItemStack> {
    Some(stack(name, count))
}

/// Puts a stack into a player's slot, bypassing every rule, and sends it to the client.
pub(super) fn give(g: &mut Game, c: &Client, slot: Slot, item: Option<ItemStack>) {
    let i = index_of(g, c);
    g.players[i].put_slot(slot, item);
    g.flush_slots(i);
}

pub(super) fn slot_of(g: &Game, c: &Client, slot: Slot) -> Option<ItemStack> {
    player(g, c).slot_content(slot).expect("slot exists")
}

pub(super) fn set_mode(g: &mut Game, c: &Client, mode: GameMode) {
    let i = index_of(g, c);
    g.players[i].game_mode = mode;
}

// ---- storages ----

/// Blocks storage calls while closed, to hold the I/O thread in a known state.
#[derive(Clone, Default)]
pub(super) struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    pub(super) fn close(&self) {
        *self.0.0.lock().unwrap() = true;
    }

    pub(super) fn open(&self) {
        *self.0.0.lock().unwrap() = false;
        self.0.1.notify_all();
    }

    fn pass(&self) {
        let mut closed = self.0.0.lock().unwrap();
        while *closed {
            closed = self.0.1.wait(closed).unwrap();
        }
    }
}

#[derive(Default)]
pub(super) struct MemInner {
    forced: Vec<ChunkPos>,
    pub(super) fail_ticket_save: bool,
    pub(super) chunks: std::collections::HashMap<(i32, i32), Chunk>,
    /// Loading these fails with a corruption error.
    pub(super) fail_load: std::collections::HashSet<(i32, i32)>,
    /// The next this-many saves fail (transient error), whatever the chunk.
    pub(super) fail_saves: u32,
    /// Saving these chunks is refused as unsupported.
    pub(super) unsupported_save: std::collections::HashSet<(i32, i32)>,
    /// Every successful save, in order.
    pub(super) saves: Vec<(i32, i32)>,
    /// Every load, in order (successful or not).
    pub(super) loads: Vec<(i32, i32)>,
    pub(super) flushes: usize,
    pub(super) panic_on_save: bool,
}

/// In-memory chunk storage whose contents survive the game that used it.
#[derive(Clone, Default)]
pub(super) struct MemStorage {
    pub(super) inner: Arc<Mutex<MemInner>>,
    pub(super) gate: Gate,
}

impl MemStorage {
    pub(super) fn block(&self, pos: BlockPos) -> Option<BlockState> {
        let inner = self.inner.lock().unwrap();
        let chunk = inner.chunks.get(&(pos.chunk().x, pos.chunk().z))?;
        Some(chunk.get_block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize))
    }

    pub(super) fn save_count(&self) -> usize {
        self.inner.lock().unwrap().saves.len()
    }

    pub(super) fn saved(&self, x: i32, z: i32) -> usize {
        self.inner
            .lock()
            .unwrap()
            .saves
            .iter()
            .filter(|s| **s == (x, z))
            .count()
    }
}

impl ChunkStorage for MemStorage {
    fn forced_chunks(&mut self) -> Result<Vec<ChunkPos>, StorageError> {
        Ok(self.inner.lock().unwrap().forced.clone())
    }

    fn save_forced_chunks(&mut self, positions: &[ChunkPos]) -> Result<(), StorageError> {
        let mut inner = self.inner.lock().unwrap();
        if std::mem::take(&mut inner.fail_ticket_save) {
            return Err(StorageError::corrupt(None, "injected ticket write failure"));
        }
        inner.forced = positions.to_vec();
        Ok(())
    }

    fn load(&mut self, pos: ChunkPos) -> Result<Option<Chunk>, StorageError> {
        self.gate.pass();
        let mut inner = self.inner.lock().unwrap();
        inner.loads.push((pos.x, pos.z));
        if inner.fail_load.contains(&(pos.x, pos.z)) {
            return Err(StorageError::corrupt(Some(pos), "test"));
        }
        Ok(inner.chunks.get(&(pos.x, pos.z)).cloned())
    }

    fn save(&mut self, chunk: &Chunk) -> Result<(), StorageError> {
        self.gate.pass();
        let mut inner = self.inner.lock().unwrap();
        assert!(!inner.panic_on_save, "injected storage panic");
        let key = (chunk.pos.x, chunk.pos.z);
        if inner.unsupported_save.contains(&key) {
            return Err(StorageError::unsupported(Some(chunk.pos), "test"));
        }
        if inner.fail_saves > 0 {
            inner.fail_saves -= 1;
            return Err(StorageError::corrupt(Some(chunk.pos), "save refused"));
        }
        inner.saves.push(key);
        inner.chunks.insert(key, chunk.clone());
        Ok(())
    }

    fn flush(&mut self) -> Result<(), StorageError> {
        self.gate.pass();
        self.inner.lock().unwrap().flushes += 1;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct MemStateInner {
    pub(super) players: std::collections::HashMap<Uuid, PlayerData>,
    pub(super) world: Option<WorldData>,
    pub(super) ops: Vec<OpEntry>,
    pub(super) fail_player_load: std::collections::HashSet<Uuid>,
    pub(super) fail_world_load: bool,
    pub(super) fail_ops_load: bool,
    pub(super) player_saves: Vec<Uuid>,
    pub(super) world_saves: usize,
    pub(super) ops_saves: usize,
    pub(super) borders:
        std::collections::HashMap<composter_world::Dimension, composter_world::persist::BorderData>,
}

/// In-memory player/world/operator storage whose contents survive the game that used it.
#[derive(Clone, Default)]
pub(super) struct MemState {
    pub(super) inner: Arc<Mutex<MemStateInner>>,
    pub(super) gate: Gate,
}

impl StateStorage for MemState {
    fn load_player(&mut self, uuid: Uuid) -> Result<Option<PlayerData>, StorageError> {
        self.gate.pass();
        let inner = self.inner.lock().unwrap();
        if inner.fail_player_load.contains(&uuid) {
            return Err(StorageError::corrupt(None, "player file"));
        }
        Ok(inner.players.get(&uuid).cloned())
    }

    fn save_player(&mut self, uuid: Uuid, data: &PlayerData) -> Result<(), StorageError> {
        self.gate.pass();
        let mut inner = self.inner.lock().unwrap();
        inner.player_saves.push(uuid);
        inner.players.insert(uuid, data.clone());
        Ok(())
    }

    fn load_world(&mut self) -> Result<Option<WorldData>, StorageError> {
        let inner = self.inner.lock().unwrap();
        if inner.fail_world_load {
            return Err(StorageError::corrupt(None, "world file"));
        }
        Ok(inner.world.clone())
    }

    fn save_world(&mut self, data: &WorldData) -> Result<(), StorageError> {
        let mut inner = self.inner.lock().unwrap();
        inner.world_saves += 1;
        inner.world = Some(data.clone());
        Ok(())
    }

    fn load_ops(&mut self) -> Result<Vec<OpEntry>, StorageError> {
        let inner = self.inner.lock().unwrap();
        if inner.fail_ops_load {
            return Err(StorageError::corrupt(None, "ops file"));
        }
        Ok(inner.ops.clone())
    }

    fn save_ops(&mut self, ops: &[OpEntry]) -> Result<(), StorageError> {
        let mut inner = self.inner.lock().unwrap();
        inner.ops_saves += 1;
        inner.ops = ops.to_vec();
        Ok(())
    }

    fn load_border(
        &mut self,
        dim: composter_world::Dimension,
    ) -> Result<Option<composter_world::persist::BorderData>, StorageError> {
        Ok(self.inner.lock().unwrap().borders.get(&dim).copied())
    }

    fn save_border(
        &mut self,
        dim: composter_world::Dimension,
        data: &composter_world::persist::BorderData,
    ) -> Result<(), StorageError> {
        self.inner.lock().unwrap().borders.insert(dim, *data);
        Ok(())
    }
}

// ---- a recording extension ----

pub(super) type Log = Arc<Mutex<Vec<String>>>;
pub(super) type Handler = Box<dyn FnMut(&mut dyn CoreApi, &mut Event) + Send>;

/// An extension that logs every call and lets the test react to events.
pub(super) struct Script {
    pub(super) log: Log,
    pub(super) handler: Handler,
}

/// A short label of an event for the log.
pub(super) fn label(event: &Event) -> String {
    match event {
        Event::PlayerLogin { .. } => "login".into(),
        Event::PlayerPreLogin { .. } => "pre_login".into(),
        Event::PlayerCommandSend { .. } => "command_send".into(),
        Event::TabComplete { .. } => "tab_complete".into(),
        Event::PlayerJoin { .. } => "join".into(),
        Event::PlayerQuit { .. } => "quit".into(),
        Event::PlayerChat { .. } => "chat".into(),
        Event::PlayerMove { .. } => "move".into(),
        Event::PlayerToggleSneak { sneaking, .. } => format!("sneak:{sneaking}"),
        Event::PlayerToggleSprint { sprinting, .. } => format!("sprint:{sprinting}"),
        Event::PluginMessage { channel, .. } => format!("plugin:{channel}"),
        Event::FormResponse { form_id, .. } => format!("form:{form_id}"),
        Event::PlayerInteract { action, .. } => format!("interact:{action:?}"),
        Event::BlockBreak { .. } => "break".into(),
        Event::BlockPlace { .. } => "place".into(),
        Event::Command { line, .. } => format!("command:{line}"),
        Event::CommandSuggestions { .. } => "command_suggestions".into(),
        Event::ItemSpawn { .. } => "item_spawn".into(),
        Event::ItemDespawn { .. } => "item_despawn".into(),
        Event::PlayerDropItem { .. } => "drop".into(),
        Event::PlayerPickupItem { .. } => "pickup".into(),
        Event::PlayerDamage { .. } => "damage".into(),
        Event::PlayerDeath { .. } => "death".into(),
        Event::PlayerRespawn { .. } => "respawn".into(),
        Event::PlayerBedEnter { .. } => "bed_enter".into(),
        Event::PlayerFish { state, .. } => format!("fish:{state:?}"),
        Event::PlayerBedLeave { .. } => "bed_leave".into(),
        Event::PlayerSpawnChange { cause, .. } => format!("spawn_change:{cause:?}"),
        Event::PlayerPortal { .. } => "portal".into(),
        Event::PlayerChangedWorld { .. } => "changed_world".into(),
        Event::FoodLevelChange { .. } => "food".into(),
        Event::PlayerItemConsume { .. } => "consume".into(),
        Event::PlayerHeldSlot { .. } => "held".into(),
        Event::PlayerGameMode { .. } => "game_mode".into(),
        Event::InventoryAction { .. } => "inventory".into(),
        Event::ContainerOpen { .. } => "container_open".into(),
        Event::ContainerClose { .. } => "container_close".into(),
        Event::PrepareItemEnchant { .. } => "prepare_enchant".into(),
        Event::EnchantItem { .. } => "enchant".into(),
        Event::PrepareAnvil { .. } => "prepare_anvil".into(),
        Event::PlayerExpChange { .. } => "exp_change".into(),
        Event::PlayerLevelChange { .. } => "level_change".into(),
        Event::Explosion { .. } => "explosion".into(),
        Event::WeatherChange { .. } => "weather_change".into(),
        Event::ThunderChange { .. } => "thunder_change".into(),
        Event::LightningStrike { .. } => "lightning_strike".into(),
        Event::BlockBurn { .. } => "block_burn".into(),
        Event::BlockIgnite { .. } => "block_ignite".into(),
        Event::BlockFromTo { .. } => "block_from_to".into(),
        Event::EffectChange { .. } => "effect_change".into(),
        Event::EntityResurrect { .. } => "resurrect".into(),
        Event::MobSpawn { .. } => "mob_spawn".into(),
        Event::MobDamage { .. } => "mob_damage".into(),
        Event::MobDeath { .. } => "mob_death".into(),
        Event::VehicleEnter { .. } => "vehicle_enter".into(),
        Event::VehicleExit { .. } => "vehicle_exit".into(),
        Event::HangingBreak { .. } => "hanging_break".into(),
        Event::BlockGrow { .. } => "block_grow".into(),
        Event::PlayerTeleport { .. } => "player_teleport".into(),
        Event::PlayerKick { .. } => "player_kick".into(),
        Event::WorldSave { .. } => "world_save".into(),
        Event::PlayerBucket { .. } => "player_bucket".into(),
        Event::AdvancementDone { .. } => "advancement_done".into(),
        Event::AdvancementCriterionGrant { .. } => "advancement_criterion_grant".into(),
        Event::RecipeDiscover { .. } => "recipe_discover".into(),
        Event::Raid { kind, .. } => format!("raid:{kind:?}"),
        Event::SpawnerSpawn { .. } => "spawner_spawn".into(),
        Event::BlockChange { kind, .. } => format!("block_change:{kind:?}"),
        Event::EntityChangeBlock { .. } => "entity_change_block".into(),
        Event::EntityCombust { .. } => "entity_combust".into(),
        Event::InventoryMoveItem { .. } => "inventory_move_item".into(),
        Event::InventoryPickupItem { .. } => "inventory_pickup_item".into(),
        Event::BlockDispense { .. } => "block_dispense".into(),
        Event::FurnaceBurn { .. } => "furnace_burn".into(),
        Event::FurnaceSmelt { .. } => "furnace_smelt".into(),
        Event::Brew { .. } => "brew".into(),
        Event::ProjectileLaunch { .. } => "projectile_launch".into(),
        Event::ProjectileHit { .. } => "projectile_hit".into(),
        Event::PlayerItemDamage { .. } => "item_damage".into(),
        Event::PlayerItemBreak { .. } => "item_break".into(),
        Event::EntityBreed { .. } => "entity_breed".into(),
        Event::EntityTame { .. } => "entity_tame".into(),
        Event::PrepareItemCraft { .. } => "prepare_item_craft".into(),
        Event::Occurrence { kind, .. } => (*kind).into(),
    }
}

impl Extension for Script {
    fn on_start(&mut self, _: &mut dyn CoreApi) {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("?");
        self.log.lock().unwrap().push(format!("start@{name}"));
    }
    fn on_tick(&mut self, _: &mut dyn CoreApi) {
        self.log.lock().unwrap().push("tick".into());
    }
    fn on_event(&mut self, api: &mut dyn CoreApi, event: &mut Event) {
        // Every login unlocks the starting advancement and its recipes: noise for the tests that
        // compare whole logs (core_events.rs records these two itself).
        let what = label(event);
        if what != "advancement_done" && what != "advancement_criterion_grant" && what != "recipe_discover" {
            self.log.lock().unwrap().push(what);
        }
        (self.handler)(api, event);
    }
    fn on_shutdown(&mut self, api: &mut dyn CoreApi) {
        // Players are still connected and listed.
        let players = api.online_players().len();
        self.log.lock().unwrap().push(format!("shutdown:{players}"));
    }
}

pub(super) fn script(
    handler: impl FnMut(&mut dyn CoreApi, &mut Event) + Send + 'static,
) -> (Script, Log) {
    let log = Log::default();
    let script = Script {
        log: Arc::clone(&log),
        handler: Box::new(handler),
    };
    (script, log)
}

/// A flat game with a scripted extension (already started).
pub(super) fn scripted(
    handler: impl FnMut(&mut dyn CoreApi, &mut Event) + Send + 'static,
) -> (Game, Log) {
    let (script, log) = script(handler);
    let mut g = game(4, 4);
    g.set_extension(Some(Box::new(script)));
    g.start_extension();
    (g, log)
}

pub(super) fn entries(log: &Log) -> Vec<String> {
    log.lock().unwrap().clone()
}

pub(super) fn count(log: &Log, what: &str) -> usize {
    entries(log).iter().filter(|e| *e == what).count()
}

mod wither;
mod missing_behaviours;
mod mob_player_events;
mod mobs10;
mod mobs11;
mod mobs8;
mod locator_bar;
mod dolphin;
mod panic_species;
mod mobs12;
mod mobs13;
mod mobs14;
mod mobs15;
mod entity_data;
mod specials;
mod entity_names;
mod name_tags;

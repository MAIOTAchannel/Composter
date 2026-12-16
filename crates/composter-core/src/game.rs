//! The game state and its tick.
//!
//! Module map (everything runs on the tick thread; see [`pipeline`] for the other threads):
//!
//! | module | what |
//! |---|---|
//! | [`players`] | join (two phases: the player data is read off-thread), quit, persistence of players |
//! | [`view`] | which chunks a player has, requests and sends them |
//! | [`chunks`] | the chunk cache: viewers, light, write-behind, eviction |
//! | [`pipeline`] | the I/O thread and the generation/lighting workers |
//! | [`movement`] | validation of client movement, teleports |
//! | [`entities`] | tracking of every entity for every observer, fan-out of state |
//! | [`items`] | dropped items: physics, pickup, merging, spawning |
//! | [`experience`] | the player's experience, experience orbs, and what awards experience (blocks, mobs, smelting, death) |
//! | [`inventory`] | slots (including the open container's), the inventory actions, crafting (2 x 2 and 3 x 3), equipment |
//! | [`containers`] | chest-like block containers, window-only containers, windows (open, close, validity), the crafting-table window |
//! | [`blocks`] | block changes through `composter-blocks`: the `BlockWorld` over the chunk cache, neighbour cascades, popped drops, containers kept consistent with their blocks |
//! | [`mining`] | breaking blocks, drops, tool wear, sneaking and sprinting |
//! | [`place`] | using a hand on a block: interactions (doors, chests, crafting tables) and placement with vanilla rules |
//! | [`health`] | health, damage pipeline, armor reduction, fall/void damage, death and respawn |
//! | [`combat`] | melee attacks, cooldown scaling, reach, knockback, weapon durability |
//! | [`hunger`] | `FoodData` (exhaustion, natural regeneration, starvation) and eating |
//! | [`chat`] | player chat and command entry |
//! | [`commands`] | built-in commands, target selectors, permissions, command list |
//! | [`world`] | block access, time, world data, operators, light fan-out |
//! | [`ext`] | calling the extension safely and the [`crate::extension::CoreApi`] implementation |
//!
//! Invariants: only the tick thread mutates the game; sends never block; events fire only at
//! safe points (no `&mut` into game state is held across [`Game::fire`]; the extension is taken
//! out of the game while it runs, so a re-entrant call cannot fire events); a panic of the tick
//! loop is followed by [`Game::emergency_save`].
//!
//! # Known gaps
//!
//! * Dropped items and experience orbs are not persisted: they are removed when their chunk
//!   unloads and lost on restart.
//! * The cursor and crafting-grid stacks of an online player are not part of an autosave (they
//!   are returned to the inventory when the player leaves or closes the window).
//! * Block behaviour is what `composter-blocks` models (partial redstone, fluids in `fluids`, falling blocks, double
//!   chests, sign text; see its crate docs). Using non-block items on blocks (flint and
//!   steel, ...) does nothing; blocks that consume the click without an implemented interaction
//!   (furnaces, beds, ...) just consume it.
//! * A broken container block drops its contents and its normal loot, but the dropped block
//!   item does not keep the container's custom name; barrels do not switch their `open`
//!   property (the lid update and sound are sent instead); copper chests use chest sounds.
//! * Block containers' ids die with their chunk: a window on a block container whose chunk is
//!   unloaded closes (only possible for windows the extension opened, which are not limited to
//!   the player's reach).
//! * Food exhaustion is kept in memory only (`PlayerData` has no exhaustion field); armor does
//!   not lose durability on damage; dead state is persisted via `health == 0.0`.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use composter_world::persist::{OpEntry, StateStorage};
use composter_world::{BlockPos, ChunkGenerator, ChunkPos, ChunkStorage, Dimension};
use tokio::sync::mpsc::error::{TryRecvError, TrySendError};
use tokio::sync::mpsc::{Receiver, Sender};
use uuid::Uuid;

use crate::config::CoreConfig;
use crate::extension::{Event, Extension};
use crate::server::Shared;
use crate::session::{
    ClientAction, GameMode, Hand, INVENTORY_SLOTS, ItemStack, PlayerListEntry, PlayerProfile,
    Position, Rotation, TABLE_CRAFT_SLOTS, ViewUpdate,
};

mod advancements;
mod anvil;
mod api12;
mod api18;
mod decorations;
mod api6;
mod api9;
mod armor_stand;
mod arrow_bodies;
mod arrows;
pub(crate) use arrows::stack_from_nbt;
mod attributes;
mod beacon;
mod beds;
mod bell;
mod block_misc;
mod blocks;
mod books;
mod bookshelf;
mod boots;
pub(crate) mod brewing;
mod brushing;
mod campfire;
mod candles;
pub(crate) mod cartography;
mod cauldron;
mod chat;
mod chunks;
mod client_events;
mod combat;
mod command_blocks;
mod structure_blocks;
mod commands;
mod composter;
mod composter_table;
mod conduit;
mod containers;
mod cooldowns;
mod copper;
mod crafter;
mod cramming;
mod entity_contact;
mod crystals;
mod specials;
mod cushion;
mod datapack_info;
mod daylight;
mod destroyed;
mod dimension;
mod dispensers;
mod dripleaf;
mod effect_triggers;
mod eyeblossom;
mod effects;
mod enchant_effects;
mod enchanting;
mod end_fight;
mod ender;
mod ender_eye;
mod entities;
mod entity_events;
mod entity_data;
mod entity_names;
mod entity_storage;
mod experience;
mod explosion;
mod ext;
mod block_info;
mod falling;
mod fire;
mod fireworks;
mod fishing;
mod fluids;
mod forms;
mod freezing;
mod functions;
mod furnaces;
mod gateways;
mod glide;
pub(crate) mod grindstone;
mod hanging;
mod harvest;
mod hazards;
mod health;
mod hoppers;
mod hunger;
mod inventory;
mod items;
mod jukebox;
mod jukebox_songs;
mod lectern;
mod lightning_rod;
mod locator_bar;
pub(crate) mod loom;
mod loot_items;
mod maps;
mod merchant;
mod mining;
mod mob_events;
mod mobs;
mod movement;
mod noteblock;
mod phys;
mod pipeline;
mod piston;
mod place;
mod players;
mod plugin_messages;
mod portals;
pub(crate) mod pot;
mod potions;
mod predicates;
mod projectiles;
mod protocol_requests;
mod rails;
mod random_ticks;
mod ranged;
mod recipe_book;
mod redstone;
mod respawn;
mod riding;
mod rng;
mod sculk;
mod shulker;
mod signs;
pub(crate) mod smithing;
mod spawners;
mod stat_events;
mod stations;
pub(crate) mod stats;
pub(crate) mod stonecutter;
mod structures;
mod target_block;
#[cfg(test)]
mod tests;
mod tnt;
mod server_settings;
mod trample;
mod totem;
mod trading;
mod trial_spawner;
mod triggers;
mod tripwire;
mod vault;
mod vehicles;
mod view;
mod weather;
mod windcharge;
mod world;
mod world_border;
mod worlds;

use chunks::ChunkCache;
use experience::XpOrb;
use items::ItemEntity;
use mobs::Mob;
use projectiles::Projectile;
use rng::Rng;
use world::WorldState;

/// Smallest view distance the core will serve.
const MIN_VIEW_DISTANCE: u8 = 2;
/// Actions handled per player per tick; the rest stay queued for the next tick.
const MAX_ACTIONS_PER_TICK: usize = 256;
/// Squared distance one movement packet may put between the player and its position at the
/// start of the tick (`ServerGamePacketListenerImpl.handlePlayerPositionChange`: `movedDist -
/// expectedDist > 100 * deltaPackets`; the expected velocity is not tracked, so it is 0 here).
const MAX_MOVE_DISTANCE_SQUARED: f64 = 100.0;
/// The same allowance while gliding (`isFallFlying ? 300.0F : 100.0F`).
const MAX_ELYTRA_MOVE_DISTANCE_SQUARED: f64 = 300.0;
/// Vanilla scales the allowance with the number of movement packets of the tick (to tolerate
/// packets arriving in a burst after a stall) but only up to 5; from the 6th packet of a tick
/// the factor falls back to 1 (`deltaPackets > 5` => 1).
const MAX_BURST_MOVE_PACKETS: u32 = 5;
/// Chunks one player may have requested and not yet received at any time. The rest is
/// requested as results arrive, nearest first. Unloads are not limited.
const MAX_OUTSTANDING_CHUNKS: usize = 32;
/// Maximum non-priority chunk results inserted and stitched into the cache per tick.
/// Priority loads requested by the extension (`ChunkCache::ensure`) bypass this cap.
const MAX_CHUNK_APPLIES_PER_TICK: usize = 24;
/// Coordinate limits from `ServerGamePacketListenerImpl.clampHorizontal/clampVertical`.
const MAX_HORIZONTAL: f64 = 3.0E7;
const MAX_VERTICAL: f64 = 2.0E7;
/// Chat and command spam throttle like vanilla's: +20 per message, -1 per tick; the kick comes
/// past `chat-spam-threshold-seconds` / `command-spam-threshold-seconds` times 20.
const CHAT_SPAM_COST: u32 = 20;
/// Block actions (dig start/finish, use item on) handled per player per tick; the rest are
/// dropped and the client is resynchronised. A creative client breaks at most one block per tick
/// and places a few per second, so this leaves a wide margin for lag bursts.
const MAX_BLOCK_ACTIONS_PER_TICK: u32 = 16;
/// Items a player may throw per tick (creative drops are otherwise unlimited out of thin air).
const MAX_DROPS_PER_TICK: u32 = 8;
/// Longest command line accepted, in characters (vanilla's chat packet limit).
const MAX_COMMAND_CHARS: usize = 256;
/// Longest chat message accepted, in characters (the protocol limit).
const MAX_CHAT_CHARS: usize = 256;
/// `ViewUpdate::Time` is sent at least this often.
const TIME_INTERVAL: u64 = 20;

/// What observers are told about an entity.
#[derive(Clone, Copy, PartialEq)]
struct EntityState {
    position: Position,
    rotation: Rotation,
    on_ground: bool,
}

/// A block being dug by a survival player.
#[derive(Clone, Copy)]
struct Dig {
    pos: BlockPos,
    face: crate::session::Face,
    start_tick: u64,
    /// The crack stage last shown to observers.
    stage: Option<u8>,
}

/// Index of an equipment slot in [`Player::equip_synced`].
const EQUIPMENT_SLOTS: usize = 6;

struct Player {
    profile: PlayerProfile,
    /// Network entity ID of this player.
    entity_id: i32,
    game_mode: GameMode,
    flying: bool,
    position: Position,
    rotation: Rotation,
    on_ground: bool,
    supporting_block: Option<BlockPos>,
    /// Bedrock tracks actual structure pieces at the player's feet, not just start chunks.
    structure_view: Option<players::StructureView>,
    /// The state observers last received (via spawn or move) for this player.
    synced: EntityState,
    /// Entities (players and items) currently shown to this player.
    visible: HashSet<i32>,
    /// Entities the plugin API hid from this player (`Player.hideEntity`): never spawned for them.
    hidden: HashSet<i32>,
    /// A swing was already fanned out this tick; further ones are dropped (spam guard).
    swung_this_tick: bool,
    loaded: bool,
    /// `respawn`: the bed, anchor or forced point the player returns to after dying.
    respawn: Option<composter_world::persist::RespawnData>,
    /// The bed the player lies in, if any (see [`beds`]).
    sleeping: Option<beds::Sleeping>,
    /// The dimension the player is in.
    dim: Dimension,
    /// Whether `dim` is the dimension the game currently has swapped in (see [`dimension`]); the
    /// view fields of a player who is not here are parked in `parked`.
    here: bool,
    parked: dimension::ParkedView,
    /// Ticks spent inside a nether portal (`portal_time`) and the ticks before the player may use
    /// a portal again.
    portal_time: i32,
    portal_cooldown: i32,
    /// Effective (clamped) view distance.
    view_distance: u8,
    center: Option<ChunkPos>,
    /// Chunks the client has (viewer registered, `ChunkLoad` sent).
    sent_chunks: HashSet<ChunkPos>,
    /// Chunks requested for the client, nearest first, not sent yet (viewer registered).
    pending_chunks: VecDeque<ChunkPos>,
    /// The view is not complete or the centre or the view distance changed; it is re-evaluated
    /// at the end of this player's turn in the tick.
    view_dirty: bool,
    /// Chat spam score; see [`CHAT_SPAM_LIMIT`].
    spam: u32,
    /// Command spam score (`command-spam-threshold-seconds`).
    command_spam: u32,
    /// `0..=8` hotbar, `9..=35` storage, `36..=39` armor (feet, legs, chest, head), `40` off hand.
    inventory: [Option<ItemStack>; INVENTORY_SLOTS as usize],
    recipe_book: composter_world::persist::RecipeBook,
    bedrock_fog: Vec<(String, String)>,
    bedrock_input_locks: u32,
    /// Session-only: an operator supplied a complete assist definition for this player.
    bedrock_assist_granted: bool,
    /// Advancement progress by id without the default namespace (`players/advancements/<uuid>.json`).
    advancements: std::collections::BTreeMap<String, composter_world::persist::AdvancementProgress>,
    /// What the Java client of this player knows of the advancements.
    adv_sync: advancements::Sync,
    /// The statistics (`players/stats/<uuid>.json`).
    stats: stats::StatsCounter,
    /// Where the player was one tick ago while a passenger (the riding statistics).
    ride_prev: Option<Position>,
    /// The ender chest (`EnderItems`), 27 slots; while its window is open the window's
    /// container holds the live copy (see [`ender`]).
    ender: Vec<Option<ItemStack>>,
    /// The window-only container of the open ender chest and the chest block it was opened with.
    ender_window: Option<(crate::extension::ContainerId, composter_world::BlockPos)>,
    cursor: Option<ItemStack>,
    /// The crafting grid, row-major: the first 4 cells are the 2 x 2 grid of the player's own
    /// inventory; all 9 are the 3 x 3 grid while a crafting table is open. Cells outside the
    /// grid in use are always empty.
    craft: [Option<ItemStack>; TABLE_CRAFT_SLOTS as usize],
    craft_result: Option<ItemStack>,
    /// Slots changed since their `SetSlot` was sent; see `inventory::slot_bit`.
    slot_dirty: u64,
    /// The open window, if any.
    window: Option<containers::Window>,
    /// Incremented on each generic window open, even for the same block.
    storage_revision: u64,
    /// Slots of the open generic container changed since their `SetSlot` was sent (bit n:
    /// `Slot::Container(n)`).
    container_dirty: u64,
    /// Selected hotbar slot.
    held: u8,
    health: f32,
    food: u8,
    saturation: f32,
    /// Food exhaustion (`0.0..=40.0`); in-memory only (`PlayerData` has no field).
    exhaustion: f32,
    /// Tick counter for natural regeneration and starvation (`FoodData.tickTimer`).
    food_tick_timer: u32,
    /// True from death until `ClientAction::Respawn` (persisted via `health == 0.0`).
    dead: bool,
    /// `ServerPlayer.wonGame`: the player left the End through the exit portal and waits for
    /// the client to finish the credits (or to ask for the respawn).
    won_game: bool,
    /// `ServerPlayer.seenCredits`: the credits were shown once (saved as `seenCredits`).
    seen_credits: bool,
    /// `(health, food, saturation)` last sent via `ViewUpdate::Health`.
    health_synced: (f32, u8, f32),
    air_supply: i16,
    /// Level, progress and total points (see [`experience`]).
    xp: composter_world::persist::Experience,
    /// The experience changed since `ViewUpdate::Experience` was last sent.
    xp_dirty: bool,
    /// The score last sent via `ViewUpdate::Score`.
    score_synced: i32,
    /// Ticks until the next experience orb can be collected (`takeXpDelay`).
    take_xp_delay: u8,
    /// While set, velocity updates are held in held_velocity until the end of the tick, where a
    /// PlayerVelocityEvent decides about each (the extension asked for interest::VELOCITY).
    hold_velocity: bool,
    velocity_sent_this_tick: bool,
    held_velocity: Vec<crate::session::Velocity>,
    /// The client's main hand is the left one (client information main_hand).
    left_handed: bool,
    /// Game tick of the last level-up sound.
    last_level_up: i64,
    /// The player died keeping its inventory: it also keeps its experience.
    keep_xp: bool,
    /// Damage invulnerability countdown (`LivingEntity.damageCooldownTime`).
    invuln_ticks: u8,
    /// Highest damage taken during the current invulnerability window.
    last_hurt: f32,
    /// `CombatTracker`: (in combat, taking damage, last damage tick, combat start tick).
    combat: health::Combat,
    /// Accumulated fall distance in blocks.
    fall_distance: f64,
    /// Ticks since the last melee attack or main-hand item change.
    attack_ticks: u32,
    /// Item currently being eaten/drunk.
    eating: Option<hunger::Eating>,
    /// Bow, crossbow, trident or shield in use.
    using: Option<ranged::Using>,
    /// The use state (`hand`, shield raised) observers last received.
    use_synced: Option<(Hand, bool)>,
    /// Riptide spin attack ticks left (`LivingEntity.autoSpinAttackTicks`).
    spin_ticks: u8,
    /// Where the spinning player was one tick ago (the swept box of the touch check).
    spin_prev: Position,
    /// The trident of the spin attack (its enchantments add damage).
    spin_weapon: Option<ItemStack>,
    /// Whether observers were last told the player spins.
    spin_synced: bool,
    /// Tick until which an axe keeps the shield down.
    shield_disabled_until: u64,
    /// The block the boots' location effects last ran in, and the boots they ran for
    /// `(item, depth strider, soul speed, frost walker)`.
    boot_cell: Option<BlockPos>,
    boot_sig: (Option<u32>, u8, u8, u8),
    /// Whether Soul Speed currently applies its modifiers.
    soul_active: bool,
    /// What the client knows about the boots' attribute modifiers.
    boot_sync: boots::BootSync,
    /// Ticks between the natural regeneration steps while saturated and while only well fed, and between
    /// the starvation steps (`Player.set*Rate`; vanilla 10, 80, 80).
    hunger_rates: [u32; 3],
    /// Attribute base values and modifiers set through the API or commands.
    attrs: attributes::PlayerAttrs,
    sneaking: bool,
    sprinting: bool,
    /// Swim pose (`Entity.isSwimming`): sprinting in water.
    swimming: bool,
    /// Forms sent and not yet answered.
    pending_forms: std::collections::BTreeSet<u32>,
    /// Tick from which the player may emote again.
    emote_ready: u64,
    /// The brand the client announced (`minecraft:brand`).
    client_brand: Option<String>,
    /// The plugin channels the client registered (`minecraft:register`).
    plugin_channels: std::collections::BTreeSet<String>,
    /// Gliding with an elytra (`Entity.SHARED_FLAG_FALL_FLYING`).
    gliding: bool,
    /// The invisible flag a plugin set (`Player.setInvisible`), besides the effect.
    api_invisible: bool,
    /// The entity whose view a spectating player sees (Player.setSpectatorTarget), by network id.
    camera: Option<i32>,
    /// The address the client connected from, when the frontend reported it (Player.getAddress, IP bans).
    address: Option<std::net::IpAddr>,
    /// The movement keys the client holds (`player_input`), whether or not it rides.
    input: crate::session::RiderInput,
    /// Ticks spent gliding (`LivingEntity.fallFlyTicks`).
    glide_ticks: u32,
    /// The mob effects the player has, in the order they were added (`active_effects`).
    effects: Vec<composter_world::EffectInstance>,
    /// Absorption hearts (`Player.getAbsorptionAmount`); in-memory only.
    absorption: f32,
    /// `(max health, absorption)` last sent via `ViewUpdate::HealthExtras`.
    extras_synced: (f32, f32),
    /// The player's last public metadata snapshot (also used for late observers).
    flags_synced: entities::ObserverFlags,
    /// `Entity.DATA_TICKS_FROZEN`: powder snow freezing (see `freezing.rs`).
    ticks_frozen: i32,
    /// The frozen ticks last sent to the player and its observers.
    frozen_synced: i32,
    /// The parrots on the shoulders (`ShoulderEntityLeft` / `ShoulderEntityRight`).
    shoulders: mobs::parrot::Shoulders,
    /// `Entity.tickCount` as far as the freeze damage interval needs it.
    freeze_age: u32,
    /// `Entity.remainingFireTicks` (negative: ticks of fire immunity left after leaving a fire).
    fire_ticks: i32,
    /// Whether observers (and the player) were told that the player burns.
    fire_synced: bool,
    /// A border only this player sees (Player.setWorldBorder); None shows the dimension's.
    border_view: Option<crate::session::BorderUpdate>,
    equip_synced: [Option<ItemStack>; EQUIPMENT_SLOTS],
    dig: Option<Dig>,
    /// Block actions handled this tick; see [`MAX_BLOCK_ACTIONS_PER_TICK`].
    block_actions: u32,
    /// Items thrown this tick; see [`MAX_DROPS_PER_TICK`].
    drops_this_tick: u32,
    /// Item cooldowns: item id -> the tick the cooldown ends (`ItemCooldowns`).
    cooldowns: BTreeMap<u32, u64>,
    /// The entity id of this player's fishing bobber (`Player.fishing`).
    fishing: Option<i32>,
    suggestion_requests: u32,
    /// A teleport-back was already sent this tick; further rejected moves stay silent.
    corrected_this_tick: bool,
    /// Keep explicit server teleport destinations exact for the tick that sends them.
    last_teleport_tick: Option<u64>,
    /// The game tick of the player's last action (`ServerPlayer.lastActionTime`), for
    /// `player-idle-timeout`.
    last_action_tick: u64,
    /// `ServerGamePacketListenerImpl.clientIsFloating` and `aboveGroundTickCount`: the last
    /// move left the player hanging in the air, and for how many ticks in a row.
    client_floating: bool,
    floating_ticks: i32,
    /// The controlled vehicle moved without anything below it this tick (`clientVehicleIsFloating`).
    vehicle_floating: bool,
    vehicle_floating_ticks: i32,
    /// `getMaximumFlyingTicks` of that vehicle.
    vehicle_floating_limit: i32,
    /// Position at the start of this tick (or after the last server-side move): movement
    /// packets are measured from here, not from the previous packet.
    move_origin: Position,
    known_movement: [f64; 3],
    received_movement_this_client_tick: bool,
    /// Movement packets handled this tick; see [`MAX_BURST_MOVE_PACKETS`].
    move_packets: u32,
    /// Barriers ([`ClientAction::Sync`]) received this tick; answered at the end of the tick,
    /// after the coalesced light updates the actions of the tick caused.
    pending_syncs: Vec<ViewUpdate>,
    op: bool,
    permitted_extension_commands: std::collections::HashSet<String>,
    /// The client language (`en_us`) as of its last client information.
    locale: String,
    receive_player_chat: bool,
    display_name: Option<String>,
    /// False when the stored data could not be read: nothing is written back this session.
    persist: bool,
    actions: Receiver<ClientAction>,
    updates: Sender<ViewUpdate>,
    /// Set when the connection is gone (or the player was kicked); the player is removed at
    /// the end of the tick.
    closing: bool,
}

impl Player {
    /// Never blocks. A closed queue or a full one (the client is not keeping up) removes the player.
    fn send(&mut self, update: ViewUpdate) {
        if self.closing {
            return;
        }
        if let ViewUpdate::Velocity(velocity) = update {
            self.velocity_sent_this_tick = true;
            if self.hold_velocity {
                self.held_velocity.push(velocity);
                return;
            }
        }
        match self.updates.try_send(update) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                tracing::warn!(name = %self.profile.name, "update queue full, removing player");
                self.closing = true;
            }
            Err(TrySendError::Closed(_)) => self.closing = true,
        }
    }

    /// Counts one chat-like action against the spam throttle. False: the player was kicked.
    /// An operator is never throttled; a threshold of 0 or less turns the throttle off.
    fn charge_spam(&mut self, command: bool, threshold_seconds: i32) -> bool {
        let score = if command { &mut self.command_spam } else { &mut self.spam };
        *score += CHAT_SPAM_COST;
        let limit = i64::from(threshold_seconds) * 20;
        if limit > 0 && i64::from(*score) > limit && !self.op {
            tracing::info!(name = %self.profile.name, command, "kicked for spamming");
            self.kick("Kicked for spamming");
            return false;
        }
        true
    }

    fn kick(&mut self, reason: &str) {
        self.send(ViewUpdate::Disconnect {
            reason: reason.to_string(),
        });
        self.closing = true;
    }

    fn state(&self) -> EntityState {
        EntityState {
            position: self.position,
            rotation: self.rotation,
            on_ground: self.on_ground,
        }
    }

    /// The hand of the item in use and whether a shield is up, as observers see it.
    fn use_state(&self) -> Option<(Hand, bool)> {
        self.using
            .as_ref()
            .map(ranged::Using::display)
            .or_else(|| self.eating.as_ref().map(|meal| (meal.hand, false)))
    }

    fn list_entry(&self) -> PlayerListEntry {
        PlayerListEntry {
            entity_id: self.entity_id,
            profile: self.profile.clone(),
            game_mode: self.game_mode,
            display_name: self.display_name.clone(),
        }
    }

    /// Spectators have no body and touch nothing.
    fn solid_body(&self) -> bool {
        self.here && self.game_mode != GameMode::Spectator
    }
}

pub(crate) struct Game {
    /// The dimension whose world state (`chunks`, `items`, `mobs`, ...) is in the fields below;
    /// the others wait in `slots` (see [`dimension`]).
    dim: Dimension,
    /// Indexed by [`Dimension::index`]; created worlds add entries.
    slots: Vec<Option<Box<dimension::WorldSlot>>>,
    /// The world border of every dimension (see [`world_border`]) and whether its file may be
    /// written (it was readable at startup).
    borders: Vec<world_border::Border>,
    border_persist: Vec<bool>,
    /// Worlds created at runtime (see [`worlds`]).
    worlds: worlds::Worlds,
    /// `(players, sleeping players)` of the overworld as last announced (`SleepStatus`).
    sleep_counts: (u32, u32),
    /// Block changes that may light or break a portal, with the dimension they happened in.
    portal_queue: Vec<(Dimension, composter_world::BlockPos)>,
    /// Entities (by id) that may not use a portal before the given tick.
    portal_cooldowns: HashMap<i32, u64>,
    /// The context an `/execute` chain gives the command it runs.
    exec: Option<commands::selector::Exec>,
    /// In-memory and persisted command state (tags, boss bars, ban lists, ...).
    cmd: commands::selector::CommandState,
    /// Ticks without any player (`pause-when-empty-seconds`).
    empty_ticks: u32,
    /// `difficulty_settings.hardcore`: the stored level value, else `hardcore` of the configuration.
    hardcore: bool,
    /// `StructureTemplateManager`'s in-memory repository: the templates structure blocks saved or loaded.
    structure_templates: std::collections::HashMap<String, Vec<u8>>,
    /// The locator bar connections (see [`locator_bar`]).
    locator: locator_bar::LocatorBar,
    /// Data pack functions, tags, packs and the `/schedule` queue.
    funcs: functions::Functions,
    config: CoreConfig,
    generator: Arc<dyn ChunkGenerator>,
    chunks: ChunkCache,
    players: Vec<Player>,
    /// Joins whose player data is being read.
    pending_joins: Vec<players::PendingJoin>,
    /// Dropped items, by entity id (a sorted map: iteration order is part of the physics).
    items: BTreeMap<i32, ItemEntity>,
    /// While a player's block break runs for a `BlockDropItemEvent` listener: the drops held back
    /// (position, velocity, stack) until the event has decided what spawns.
    drop_capture: Option<Vec<(Position, crate::session::Velocity, ItemStack)>>,
    /// Experience orbs, by entity id.
    orbs: BTreeMap<i32, XpOrb>,
    projectiles: BTreeMap<i32, Projectile>,
    /// The entity id of the projectile being ticked (for [`Event::ProjectileHit`]).
    ticking_projectile: i32,
    mobs: BTreeMap<i32, Mob>,
    /// Swinging bells and their resonation (`BellBlockEntity`), by position.
    bells: BTreeMap<(usize, i32, i32, i32), bell::Swing>,
    /// Arrows stuck in a player (`LivingEntity.DATA_ARROW_COUNT_ID`) and the ticks until the next one falls out.
    player_arrows: BTreeMap<i32, (i32, i32)>,
    /// Brain memories a plugin stored (LivingEntity.setMemory), by entity id then memory key; the value text is the bridge's encoding.
    api_memories: HashMap<i32, BTreeMap<String, String>>,
    /// Phantom spawner, insomnia statistic and pending evoker fangs.
    mob_world: mobs::MobWorld,
    /// Primed TNT, by entity id.
    tnts: BTreeMap<i32, tnt::PrimedTnt>,
    /// End crystals, by entity id.
    crystals: BTreeMap<i32, crystals::Crystal>,
    /// Displays, interactions, markers, evoker fangs, leash knots and ominous item spawners.
    specials: BTreeMap<i32, specials::Special>,
    /// Item frames, glow item frames and paintings, by entity id.
    hangings: BTreeMap<i32, hanging::Hanging>,
    /// Every map of the world (maps are not bound to a dimension's entities).
    maps: maps::Maps,
    /// Falling blocks (sand, gravel, anvils, ...), by entity id.
    falling: BTreeMap<i32, falling::FallingBlock>,
    /// Boats and minecarts, by entity id.
    vehicles: BTreeMap<i32, vehicles::Vehicle>,
    /// Who rides what (ids are unique across dimensions).
    rides: riding::Rides,
    /// The runtime state of the creaking hearts (CreakingHeartBlockEntity).
    hearts: HashMap<BlockPos, mobs::creaking_heart::Heart>,
    /// The loot a trial spawner drops while ominous, rolled once per spawner (`dispensing`).
    trial_dispensing: HashMap<BlockPos, Vec<(i32, crate::session::ItemStack)>>,
    /// The `OminousItemSpawner` timers of the trial spawners.
    /// The copper golems that have a chest half open (lid), by block.
    chest_golems: HashMap<BlockPos, Vec<i32>>,
    /// Detector rails pressed by a cart, with the tick it was last seen.
    rail_pressed: BTreeMap<BlockPos, u64>,
    rail_dirty: Vec<BlockPos>,
    /// The dragon fight of the End (state is global, ticked while the End is active).
    end_fight: end_fight::EndFight,
    fire: fire::Fire,
    /// Merchants plugins created (Bukkit.createMerchant), under negative ids; see merchant.rs.
    virtual_merchants: std::collections::HashMap<i32, mobs::villager::Npc>,
    next_virtual_merchant: i32,
    /// The horizontal position of every living thing the last tick (hazards).
    hazard_prev: hazards::Previous,
    lightning: BTreeMap<i32, weather::Lightning>,
    /// Lingering potion clouds.
    clouds: Vec<potions::Cloud>,
    /// The custom name last announced for every entity that is not a mob or an armor stand (`entity_names.rs`).
    name_synced: HashMap<i32, (Option<composter_nbt::Tag>, bool, u64)>,
    /// Every container id in use (block containers and window-only ones).
    containers: containers::Containers,
    redstone: redstone::Circuits,
    fluids: fluids::Fluids,
    random_ticks: random_ticks::RandomTicks,
    next_entity_id: i32,
    /// Last form id handed out.
    next_form_id: u32,
    shared: Arc<Shared>,
    /// Ticks since start; drives the autosave.
    ticks: u64,
    world: WorldState,
    ops: Vec<OpEntry>,
    /// The operator list could not be read: changes are not written back this session.
    ops_persist: bool,
    /// The output of the remote console (RCON) command being run: console lines are collected here.
    rcon_capture: Option<String>,
    /// The commands the extension offers; merged with the core's own per player.
    extension_commands: Vec<crate::session::CommandInfo>,
    rng: Rng,
    /// `None` while no extension is configured, while one of its calls is running (that is
    /// what prevents re-entrant events) and after it panicked.
    extension: Option<Box<dyn Extension>>,
    /// True while an extension call runs (the extension is then taken out of `extension`).
    in_extension: bool,
    /// The Bukkit spawn reason the next mob spawn reports (`MobSpawn.reason`), set around one spawn.
    spawn_reason: Option<&'static str>,
    /// Players whose command list changed during an extension call; sent once it returns.
    command_resends: Vec<Uuid>,
    /// The player whose hit is being applied to a mob (reported by `Event::MobDamage`).
    mob_attacker: Option<Uuid>,
    /// The mob damage being dealt bypasses armour (`#bypasses_armor`, such as a fall).
    mob_bypass_armor: bool,
    /// The world is being ticked and the actions of the players are not being applied: what is
    /// launched now first moves in the next tick (see [`Game::birth_tick`]).
    simulating: bool,
    /// The player whose attack is being applied to a mob, for the damage and kill triggers.
    adv_attacker: Option<triggers::AdvAttack>,
    /// A blue wither skull is exploding: its blast caps the resistance of the blocks it can destroy.
    blue_skull_blast: bool,
    /// Set when a block use was refused and the client was corrected: no `item_used_on_block`.
    use_rejected: bool,
    /// Set when the block consumed the click without the held item (`useWithoutItem`):
    /// `default_block_use`.
    default_block_use: bool,
    /// The entity type behind the explosion that is being applied (`explosionCausedBy`).
    explosion_cause: Option<&'static str>,
    /// Set when a right click on a mob did something (`InteractionResult.consumesAction`).
    interact_ok: bool,
    shutdown_requested: bool,
    /// Chunks a player may have requested at once ([`MAX_OUTSTANDING_CHUNKS`]).
    chunk_load_cap: usize,
    /// Test hook: the tick with this number panics.
    #[cfg(test)]
    pub(crate) panic_at_tick: Option<u64>,
    /// Test hook: measure movement from the previous packet (the old per-packet rule), so tests
    /// about other things can walk far within one tick.
    #[cfg(test)]
    pub(crate) per_packet_moves: bool,
    /// Test hook: every trigger type `fire_trigger` was called with.
    #[cfg(test)]
    pub(crate) fired_triggers: Vec<String>,
}

impl Game {
    #[cfg(test)]
    pub fn new(
        config: CoreConfig,
        generator: Arc<dyn ChunkGenerator>,
        storage: Box<dyn ChunkStorage>,
        state: Box<dyn StateStorage>,
        shared: Arc<Shared>,
    ) -> Self {
        Self::with_dimensions(config, generator, storage, state, shared, Vec::new())
    }

    pub fn with_dimensions(
        config: CoreConfig,
        generator: Arc<dyn ChunkGenerator>,
        storage: Box<dyn ChunkStorage>,
        state: Box<dyn StateStorage>,
        shared: Arc<Shared>,
        backends: Vec<crate::server::DimensionBackend>,
    ) -> Self {
        let chunks = ChunkCache::new(
            Arc::clone(&generator),
            storage,
            state,
            config.worker_threads.max(1),
        );
        let fire_seed = config.seed;
        let mut game = Self {
            dim: Dimension::Overworld,
            slots: vec![None, None, None],
            borders: vec![Default::default(), Default::default(), Default::default()],
            border_persist: vec![true; 3],
            worlds: Default::default(),
            sleep_counts: (0, 0),
            portal_queue: Vec::new(),
            portal_cooldowns: HashMap::new(),
            exec: None,
            cmd: Default::default(),
            empty_ticks: 0,
            hardcore: config.hardcore,
            structure_templates: Default::default(),
            locator: Default::default(),
            funcs: Default::default(),
            world: WorldState::from_config(&config),
            rng: Rng::new(config.seed),
            config,
            generator,
            chunks,
            players: Vec::new(),
            pending_joins: Vec::new(),
            items: BTreeMap::new(),
            drop_capture: None,
            orbs: BTreeMap::new(),
            projectiles: BTreeMap::new(),
            ticking_projectile: 0,
            mobs: BTreeMap::new(),
            bells: BTreeMap::new(),
            player_arrows: BTreeMap::new(),
            api_memories: HashMap::new(),
            mob_world: mobs::MobWorld::default(),
            tnts: BTreeMap::new(),
            crystals: BTreeMap::new(),
            specials: BTreeMap::new(),
            hangings: BTreeMap::new(),
            maps: maps::Maps::default(),
            falling: BTreeMap::new(),
            vehicles: BTreeMap::new(),
            rides: Default::default(),
            hearts: Default::default(),
            trial_dispensing: Default::default(),
            chest_golems: Default::default(),
            rail_pressed: BTreeMap::new(),
            rail_dirty: Vec::new(),
            end_fight: end_fight::EndFight::default(),
            fire: fire::Fire::new(fire_seed),
            virtual_merchants: std::collections::HashMap::new(),
            next_virtual_merchant: -1,
            hazard_prev: hazards::Previous::new(),
            lightning: BTreeMap::new(),
            clouds: Vec::new(),
            name_synced: HashMap::new(),
            containers: containers::Containers::default(),
            redstone: redstone::Circuits::default(),
            fluids: fluids::Fluids::default(),
            random_ticks: random_ticks::RandomTicks::new(0),
            next_entity_id: 1,
            next_form_id: 0,
            shared,
            ticks: 0,
            ops: Vec::new(),
            ops_persist: true,
            rcon_capture: None,
            extension_commands: Vec::new(),
            extension: None,
            in_extension: false,
            spawn_reason: None,
            command_resends: Vec::new(),
            mob_attacker: None,
            mob_bypass_armor: false,
            simulating: false,
            adv_attacker: None,
            blue_skull_blast: false,
            use_rejected: false,
            default_block_use: false,
            explosion_cause: None,
            interact_ok: false,
            shutdown_requested: false,
            chunk_load_cap: MAX_OUTSTANDING_CHUNKS,
            #[cfg(test)]
            panic_at_tick: None,
            #[cfg(test)]
            per_packet_moves: false,
            #[cfg(test)]
            fired_triggers: Vec::new(),
        };
        // The overworld IO worker also reads the initial world and player data.
        // Its first forced chunk can block that work, so publish the wait before
        // entering the synchronous startup barrier (not just after dimensions).
        if game.preloading_tickets() {
            game.shared.preload.send_replace(Some(true));
        }
        game.load_startup_state();
        game.apply_server_settings();
        for border in &mut game.borders {
            border.absolute_max_size = game.config.max_world_size.clamp(1, world_border::ABSOLUTE_MAX_SIZE);
        }
        game.random_ticks = random_ticks::RandomTicks::new(game.world.seed);
        game.install_dimensions(backends);
        game.shared.preload.send_replace(Some(game.preloading_tickets()));
        let datapacks = game.config.datapack_dir.clone();
        game.funcs.set_dir(datapacks);
        game.reload_datapacks();
        game
    }

    pub fn mark_finished(&self) {
        self.shared.finished.store(true, Ordering::Release);
    }

    pub fn tick(&mut self) {
        if self.server_paused() {
            return;
        }
        #[cfg(test)]
        if self.panic_at_tick == Some(self.ticks) {
            panic!("injected tick panic");
        }
        for dim in self.world_dims() {
            self.enter(dim);
            self.chunks.tick = self.ticks;
            self.apply_results();
            self.restore_entities();
        }
        let preloading = *self.shared.preload.borrow() == Some(true);
        if preloading && !self.preloading_tickets() {
            self.shared.preload.send_replace(Some(false));
        }
        self.simulating = true;
        self.enter(Dimension::Overworld);
        self.hold_velocities();
        self.tick_extension();
        self.tick_functions();
        for i in 0..self.players.len() {
            let dim = self.players[i].dim;
            self.enter(dim);
            let p = &mut self.players[i];
            p.spam = p.spam.saturating_sub(1);
            p.command_spam = p.command_spam.saturating_sub(1);
            p.corrected_this_tick = false;
            p.swung_this_tick = false;
            p.block_actions = 0;
            p.drops_this_tick = 0;
            p.suggestion_requests = 0;
            p.move_origin = p.position;
            p.move_packets = 0;
            p.invuln_ticks = p.invuln_ticks.saturating_sub(1);
            p.attack_ticks = p.attack_ticks.saturating_add(1);
            self.tick_idle_and_floating(i);
            if self.ticks.is_multiple_of(20) {
                self.combat_recheck(i);
            }
            self.simulating = false;
            self.drain_actions(i);
            self.simulating = true;
            self.check_window(i);
            self.flush_slots(i);
            self.tick_dig(i);
            self.tick_eating(i);
            self.tick_using(i);
            self.tick_spin_attack(i);
            self.tick_player_effects(i);
            self.tick_boots(i);
            self.tick_gliding(i);
            self.tick_health(i);
            self.tick_player_lava(i);
            self.tick_sleeping(i);
            self.tick_border_damage(i);
            self.tick_hunger(i);
            self.tick_maps(i);
            self.tick_structure_feature(i);
            self.tick_triggers(i);
            self.tick_stats(i);
            self.update_view_if_dirty(i);
        }
        // Input uses the last completed world's time; scheduled block ticks run after
        // advancing it. Work they schedule is relative to this new time.
        let world_runs = self.world_runs_this_tick();
        for dim in self.world_dims() {
            self.enter(dim);
            self.chunks.tick = self.ticks + 1;
            if !world_runs {
                continue;
            }
            self.tick_world_border();
            self.tick_circuits();
            self.tick_random_blocks();
            // `ServerLevel.runBlockEvents` follows the scheduled and random ticks.
            self.run_piston_events();
            self.run_spawner_events();
            self.tick_items();
            self.tick_experience_orbs();
            self.tick_projectiles();
            self.tick_spawning();
            if dim == Dimension::Overworld {
                self.tick_raids();
            }
            self.tick_mobs();
            self.tick_bells();
            self.tick_arrow_bodies();
            self.tick_vehicles();
            self.tick_cramming();
            self.tick_entity_contact();
            self.confine_to_border();
            self.tick_rides();
            self.tick_crystals();
            self.tick_specials();
            self.tick_hangings();
            self.tick_frame_maps();
            if dim == Dimension::End {
                self.tick_end_fight();
            }
            self.tick_gateways();
            self.tick_mob_effects();
            self.tick_clouds();
            self.tick_tnt();
            self.tick_falling_blocks();
            self.tick_entity_fire();
            self.tick_block_hazards();
            self.tick_freezing();
            self.tick_swimming();
            self.tick_shoulders();
            if dim.has_weather() {
                self.tick_thunder();
            }
            self.tick_lightning();
            self.tick_pistons();
            self.tick_pressure_plates();
            self.tick_tripwires();
        self.tick_dripleaves();
            self.tick_furnaces();
            self.tick_jukeboxes();
            self.tick_campfires();
            self.tick_beehives();
            self.tick_creaking_hearts();
            self.tick_crafters();
            self.tick_beacons();
            self.tick_conduits();
            self.tick_spawners();
            self.tick_trial_spawners();
            self.tick_vaults();
            self.tick_brewing_stands();
            self.tick_hoppers();
            // Block entity changes update their comparators at once in vanilla
            // (`updateNeighbourForOutputSignal`), so they schedule on this game tick.
            self.settle_circuits();
            self.flush_piston_snapshots();
            self.tick_portals();
            if dim == Dimension::Overworld {
                self.advance_weather();
                self.tick_sleep_skip();
                self.advance_time();
            } else if dim.is_custom() {
                self.tick_custom_level();
            }
            self.tick_daylight_detectors();
            self.tick_sculk();
            self.flush_light_updates();
        }
        for i in 0..self.players.len() {
            let dim = self.players[i].dim;
            self.enter(dim);
            self.flush_slots(i);
            self.flush_advancements(i);
            self.sync_experience(i);
        }
        self.flush_velocities();
        self.reap();
        self.update_criteria();
        self.flush_board();
        for dim in self.world_dims() {
            self.enter(dim);
            self.announce_chunk_changes();
            self.stash_entities();
            self.sync_entities();
            self.sync_rides();
            self.tick_locator_bar();
        }
        self.answer_syncs();
        self.finish_sprint_tick();
        self.ticks += 1;
        self.simulating = false;
        for dim in self.world_dims() {
            self.enter(dim);
            self.chunks.tick = self.ticks;
            self.sweep_chunks();
        }
        self.enter(Dimension::Overworld);
        let interval = u64::from(self.config.autosave_ticks);
        if interval > 0 && self.ticks.is_multiple_of(interval) && !self.cmd.save_off {
            self.autosave();
        }
    }

    /// Disconnects everyone and saves the world. The tick thread ends right after.
    ///
    /// Order: `on_shutdown` (every player is still online), then the players are saved,
    /// disconnected and removed without `PlayerQuit` events (like a Bukkit server, which
    /// disables its plugins first), then the final save of the world data and the chunks, which
    /// waits until everything is written and flushed.
    pub fn shutdown(&mut self, reason: &str) {
        self.shutdown_extension();
        for i in 0..self.players.len() {
            let dim = self.players[i].dim;
            self.enter(dim);
            self.stop_sleeping(i, false);
            self.return_transient_items(i);
            self.flush_slots(i);
            self.award_custom(i, "leave_game", 1);
            self.save_player(i);
        }
        for p in &mut self.players {
            p.send(ViewUpdate::Disconnect {
                reason: reason.to_string(),
            });
        }
        self.players.clear();
        self.pending_joins.clear();
        self.publish_count();
        self.enter(Dimension::Overworld);
        self.save_world_data();
        self.save_custom_levels();
        for dim in self.world_dims() {
            self.enter(dim);
            self.snapshot_entities();
            self.chunks.save_all_blocking();
        }
        self.enter(Dimension::Overworld);
    }

    /// Last resort after a panic of the tick loop: writes the changed chunks, the players and
    /// the world data and flushes the storage. The game state may be inconsistent, so the
    /// caller guards this against a second panic. Players are not notified.
    pub(crate) fn emergency_save(&mut self) {
        for i in 0..self.players.len() {
            self.save_player(i);
        }
        self.enter(Dimension::Overworld);
        self.save_world_data();
        self.save_custom_levels();
        for dim in self.world_dims() {
            self.enter(dim);
            self.snapshot_entities();
            self.chunks.save_all_blocking();
        }
        self.enter(Dimension::Overworld);
    }

    /// Saves changed chunks, players and world data without waiting for the storage.
    fn autosave(&mut self) {
        self.fire_world_save();
        for i in 0..self.players.len() {
            self.save_player(i);
        }
        self.enter(Dimension::Overworld);
        self.save_world_data();
        self.save_custom_levels();
        for dim in self.world_dims() {
            self.enter(dim);
            self.snapshot_entities();
            self.chunks.save_dirty();
        }
        self.enter(Dimension::Overworld);
    }

    /// Answers the tick's barriers once every update the earlier actions caused is queued.
    fn answer_syncs(&mut self) {
        for p in &mut self.players {
            for update in std::mem::take(&mut p.pending_syncs) {
                p.send(update);
            }
        }
    }

    fn drain_actions(&mut self, i: usize) {
        // A frontend drops its senders when its client is gone, before it closes the
        // connection. The rest of the queue (at most its capacity) is handled now, so the
        // departure takes effect this tick instead of after the per-tick budget worked through
        // a backlog.
        let budget = if self.players[i].actions.is_closed() {
            usize::MAX
        } else {
            MAX_ACTIONS_PER_TICK
        };
        for _ in 0..budget {
            if self.players[i].closing {
                return;
            }
            match self.players[i].actions.try_recv() {
                Ok(ClientAction::Disconnected) => {
                    self.players[i].closing = true;
                    return;
                }
                Ok(action) => {
                    self.handle_action(i, action);
                    self.flush_slots(i);
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.players[i].closing = true;
                    return;
                }
            }
        }
    }

    fn handle_action(&mut self, i: usize, action: ClientAction) {
        if self.players[i].dead
            && !matches!(
                action,
                ClientAction::Loaded
                    | ClientAction::Chat(_)
                    | ClientAction::VerifiedChat(..)
                    | ClientAction::CommandSuggestions { .. }
                    | ClientAction::ViewDistance(_)
                    | ClientAction::SignedSkin(_)
                    | ClientAction::BedrockSkin { .. }
                    | ClientAction::SetSkinParts(_)
                    | ClientAction::ReceivePlayerChat(_)
                    | ClientAction::Locale(_)
                    | ClientAction::MainHand { .. }
                    | ClientAction::Respawn
                    | ClientAction::Sync(_)
                    | ClientAction::CraftRecipe { .. }
                    | ClientAction::Disconnected
            )
        {
            return;
        }
        if counts_as_activity(&action) {
            self.players[i].last_action_tick = self.ticks;
        }
        match action {
            ClientAction::Loaded => self.players[i].loaded = true,
            ClientAction::ClientTickEnd => {
                let p = &mut self.players[i];
                if !p.received_movement_this_client_tick {
                    p.known_movement = [0.0; 3];
                }
                p.received_movement_this_client_tick = false;
            }
            ClientAction::SetFlying(requested) => {
                let p = &self.players[i];
                let flying =
                    requested && matches!(p.game_mode, GameMode::Creative | GameMode::Spectator);
                if p.flying != flying && self.listening() {
                    let uuid = p.profile.uuid.to_string();
                    if self.occur(
                        "toggle_flight",
                        vec![uuid],
                        &mut vec![f64::from(u8::from(flying))],
                    ) {
                        // PlayerToggleFlightEvent cancelled: put the client's flight state back.
                        let p = &mut self.players[i];
                        let was = p.flying;
                        p.send(ViewUpdate::Flying(was));
                        return;
                    }
                }
                let p = &mut self.players[i];
                if p.flying != flying {
                    p.flying = flying;
                    p.boot_cell = None;
                    p.send(ViewUpdate::Flying(flying));
                }
                if flying {
                    p.fall_distance = 0.0;
                }
            }
            ClientAction::Move {
                position,
                rotation,
                on_ground,
            } => self.handle_move(i, position, rotation, on_ground),
            ClientAction::PredictedMove { tick, position, rotation, on_ground } => {
                self.handle_movement(i, Some(position), rotation, on_ground, Some(tick));
            }
            ClientAction::VehicleMove {
                position, rotation, ..
            } => self.vehicle_move(i, position, rotation),
            ClientAction::RiderInput(input) => self.rider_input(i, input),
            ClientAction::PaddleBoat { left, right } => self.paddle_boat(i, left, right),
            ClientAction::RidingJump { strength } => self.riding_jump(i, strength),
            ClientAction::OpenRiddenInventory => self.open_ridden_inventory(i),
            ClientAction::SetSneaking(on) => self.set_sneaking(i, on),
            ClientAction::SetSprinting(on) => self.set_sprinting(i, on),
            ClientAction::SetGliding(on) => self.set_gliding(i, on),
            ClientAction::FormResponse { id, response } => self.form_response(i, id, response),
            ClientAction::Emote { emote, ticks } => self.emote(i, emote, ticks),
            ClientAction::PluginMessage { channel, data } => self.plugin_message(i, channel, data),
            ClientAction::CookieResponse { key, data } => self.cookie_response(i, key, data),
            ClientAction::SwingArm => self.swing(i),
            ClientAction::Chat(text) => self.chat(i, text, None),
            ClientAction::VerifiedChat(text, proof) => self.chat(i, text, Some(proof)),
            ClientAction::Command(line) => self.command(i, &line),
            ClientAction::CommandSuggestions { id, input } => {
                self.command_suggestions(i, id, &input);
            }
            ClientAction::ViewDistance(requested) => {
                let view_distance = self.effective_view_distance(requested);
                let p = &mut self.players[i];
                if p.view_distance != view_distance {
                    p.view_distance = view_distance;
                    p.send(ViewUpdate::ViewDistance(view_distance));
                    p.view_dirty = true;
                }
            }
            ClientAction::SignedSkin(property) => self.set_signed_skin(i, property),
            ClientAction::BedrockSkin { native, pixels } => {
                self.update_bedrock_skin(i, native, pixels)
            }
            ClientAction::SetSkinParts(parts) => self.set_skin_parts(i, parts),
            ClientAction::ReceivePlayerChat(allow) => self.players[i].receive_player_chat = allow,
            ClientAction::InitialLocale(locale) => self.players[i].locale = locale,
            ClientAction::Locale(locale) => self.locale_update(i, locale),
            ClientAction::InitialMainHand { left } => self.initial_main_hand(i, left),
            ClientAction::MainHand { left } => self.main_hand_update(i, left),
            ClientAction::PlayerInput(flags) => self.client_input(i, flags),
            ClientAction::CustomClick { id, payload } => self.custom_click(i, id, payload.as_ref()),
            ClientAction::RecipeBookClick { recipe, shift } => {
                self.recipe_book_click(i, recipe.clone(), shift);
                self.place_book_recipe(i, recipe, shift);
            }
            ClientAction::FurnaceOptions { book, left_tab, filtering, layout } => {
                if (1..=3).contains(&book) && left_tab <= 5 && layout <= 2 {
                    self.players[i].recipe_book.furnace_tabs[usize::from(book - 1)] = Some((left_tab, layout));
                    self.recipe_book_settings(i, book, layout == 2, filtering);
                }
            }
            ClientAction::RecipeBookSettings {
                book,
                open,
                filtering,
            } => {
                self.recipe_book_settings(i, book, open, filtering);
            }
            ClientAction::ResourcePackStatus { pack, status } => {
                self.resource_pack_status(i, pack, status);
            }
            ClientAction::DigStart { pos, face } => self.dig_start(i, pos, face),
            ClientAction::DigDirection { pos, face } => {
                if let Some(dig) = &mut self.players[i].dig
                    && dig.pos == pos
                {
                    dig.face = face;
                }
            }
            ClientAction::DigCancel { pos } => self.dig_cancel(i, pos),
            ClientAction::DigFinish { pos, face } => self.dig_finish(i, pos, face),
            ClientAction::UseItemOn {
                hand,
                pos,
                face,
                cursor,
            } => self.use_item_on(i, hand, pos, face, cursor),
            ClientAction::UseItem { hand } => self.use_item(i, hand, None),
            ClientAction::UseItemWithRotation { hand, rotation } => {
                self.use_item(i, hand, Some(rotation))
            }
            ClientAction::ReleaseItem => self.release_item(i),
            ClientAction::ReleaseHeldItem { hand, slot, completed_charge } => {
                self.release_held_item(i, hand, slot, completed_charge);
            }
            ClientAction::Attack { target } => self.attack(i, target),
            ClientAction::InteractMob { target, hand } => self.interact_mob(i, target, hand, None),
            ClientAction::InteractMobAt {
                target,
                hand,
                location,
            } => self.interact_mob(i, target, hand, Some(location)),
            ClientAction::RequestGameMode(mode) => self.request_game_mode(i, mode),
            ClientAction::RequestOwnDefaultGameMode => {
                self.request_game_mode(i, self.config.default_game_mode);
            }
            ClientAction::PickEntity(id) => self.pick_entity(i, id),
            ClientAction::RequestDifficulty(difficulty) => self.request_difficulty(i, difficulty),
            ClientAction::LockDifficulty(locked) => self.request_difficulty_lock(i, locked),
            ClientAction::QueryBlockTag {
                transaction_id,
                pos,
            } => {
                self.query_block_tag(i, transaction_id, pos);
            }
            ClientAction::QueryEntityTag {
                transaction_id,
                entity_id,
            } => {
                self.query_entity_tag(i, transaction_id, entity_id);
            }
            ClientAction::SetCommandMinecart {
                entity_id,
                command,
                track_output,
            } => self.set_minecart_command(i, entity_id, command, track_output),
            ClientAction::SpectatorAction(entity_id) => self.spectator_action(i, entity_id),
            ClientAction::PickBlock(pos) => self.pick_block(i, pos),
            ClientAction::SpectatePlayer(uuid) => {
                if self.players[i].game_mode == GameMode::Spectator
                    && let Some(j) = self.player_index(uuid)
                    && !self.players[j].closing
                {
                    let (dim, pos, rot) = (
                        self.players[j].dim,
                        self.players[j].position,
                        self.players[j].rotation,
                    );
                    self.teleport_evented(
                        i,
                        dim,
                        pos,
                        rot,
                        crate::extension::TeleportCause::Spectate,
                    );
                }
            }
            ClientAction::SetHeldSlot(slot) => self.client_set_held_slot(i, slot),
            ClientAction::CreativeSetSlot { slot, item } => self.creative_set_slot(i, slot, item),
            ClientAction::CreativeDrop(stack) => self.creative_drop(i, stack),
            ClientAction::MoveItems { from, to, count } => self.move_items(i, from, to, count),
            ClientAction::BundleMove(request) => self.bundle_moves(i, std::slice::from_ref(&*request)),
            ClientAction::BundleMoves(requests) => self.bundle_moves(i, &requests),
            ClientAction::DragItems {
                mode,
                placements,
                cursor,
            } => self.drag_items(i, mode, placements, cursor),
            ClientAction::SwapItems { a, b } => self.swap_items(i, a, b),
            ClientAction::DropItems { from, count } => self.drop_items(i, from, count),
            ClientAction::Craft { times, to } => self.craft(i, times, to),
            ClientAction::CraftRecipe {
                request_id,
                request,
            } => {
                let accepted = self.craft_recipe(i, &request);
                self.players[i]
                    .pending_syncs
                    .push(ViewUpdate::CraftRecipeResult {
                        request_id,
                        accepted,
                    });
            }
            ClientAction::MenuButton(button) => self.station_button(i, button),
            ClientAction::StonecutterPreview { station, input, index } => {
                self.preview_stonecutter(i, station, input, index);
            }
            ClientAction::RenameItem(text) => self.anvil_rename(i, &text),
            ClientAction::SelectTrade(index) => self.merchant_select(i, index),
            ClientAction::SetStructureBlock(edit) => self.set_structure_block(i, *edit),
            ClientAction::ReadStructure { pos, name, operation } => {
                self.read_structure(i, pos, name, operation);
            }
            ClientAction::SetJigsawBlock(edit) => self.set_jigsaw_block(i, *edit),
            ClientAction::JigsawGenerate { pos, levels, keep_jigsaws } => {
                self.jigsaw_generate(i, pos, levels, keep_jigsaws)
            }
            ClientAction::SetCommandBlock {
                pos,
                command,
                mode,
                track_output,
                conditional,
                automatic,
            } => {
                let mode = match mode {
                    0 => command_blocks::Mode::Sequence,
                    1 => command_blocks::Mode::Auto,
                    _ => command_blocks::Mode::Redstone,
                };
                self.set_command_block(
                    i,
                    pos,
                    &command,
                    mode,
                    track_output,
                    conditional,
                    automatic,
                );
            }
            ClientAction::UpdateSign { pos, front, lines } => {
                self.update_sign(i, pos, front, lines);
            }
            ClientAction::CrafterSlotState { slot, enabled } => {
                self.crafter_slot_state(i, slot, enabled)
            }
            ClientAction::SetBeacon { primary, secondary } => {
                self.set_beacon(i, primary, secondary)
            }
            ClientAction::EditBook { slot, pages, title } => self.edit_book(i, slot, pages, title),
            ClientAction::LecternUpdate { pos, page, take } => {
                self.lectern_update(i, pos, page, take)
            }
            ClientAction::CloseContainer => self.client_close_window(i),
            ClientAction::RecipeBookSeen(name) => {
                self.players[i].recipe_book.highlighted.remove(&name);
            }
            ClientAction::AdvancementTab(tab) => self.select_advancement_tab(i, &tab),
            ClientAction::MapInfoRequest(id) => self.map_info_request(i, id),
            ClientAction::RefreshLockedMap { original, copy } => self.map_copy_request(i, original, copy),
            ClientAction::Respawn if self.players[i].won_game && !self.players[i].dead => {
                self.finish_win_game(i)
            }
            ClientAction::Respawn => self.respawn(i),
            ClientAction::StopSleeping => self.stop_sleeping(i, true),
            ClientAction::RequestStats => self.send_stats(i),
            ClientAction::SetGameRules(entries) => {
                if self.players[i].op {
                    for (key, text) in entries {
                        if let Some(rule) = composter_world::gamerules::Rule::from_name(&key)
                            && let Ok(value) = rule.parse(&text)
                        {
                            self.set_game_rule(rule, value);
                        }
                    }
                }
            }
            ClientAction::RequestGameRuleValues => {
                if self.players[i].op {
                    let rules = self.world.rules.clone();
                    self.players[i].send(ViewUpdate::GameRuleValues(rules));
                }
            }
            ClientAction::Sync(token) => self.players[i]
                .pending_syncs
                .push(ViewUpdate::Synced(token)),
            ClientAction::Disconnected => unreachable!("handled in drain_actions"),
        }
    }

    fn swing(&mut self, i: usize) {
        let mut event = Event::PlayerInteract {
            player: self.players[i].profile.uuid,
            action: crate::extension::InteractAction::LeftClickAir,
            hand: crate::session::Hand::Main,
            pos: None,
            face: None,
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(
            event,
            Event::PlayerInteract {
                cancelled: true,
                ..
            }
        ) {
            return;
        }
        if self.listening() && !self.players[i].swung_this_tick {
            // PlayerAnimationEvent (ARM_SWING): cancelling keeps the swing from being shown to others.
            let uuid = self.players[i].profile.uuid.to_string();
            if self.occur("player_animation", vec![uuid], &mut Vec::new()) {
                return;
            }
        }
        let p = &mut self.players[i];
        if p.swung_this_tick || p.closing {
            return;
        }
        p.swung_this_tick = true;
        let entity_id = p.entity_id;
        for observer in &mut self.players {
            if observer.visible.contains(&entity_id) {
                observer.send(ViewUpdate::EntitySwing {
                    entity_id,
                    hand: crate::session::Hand::Main,
                });
            }
        }
    }

    fn broadcast(&mut self, update: ViewUpdate) {
        for p in &mut self.players {
            p.send(update.clone());
        }
    }

    fn effective_view_distance(&self, requested: u8) -> u8 {
        requested.clamp(
            MIN_VIEW_DISTANCE,
            self.config.max_view_distance.max(MIN_VIEW_DISTANCE),
        )
    }

    fn publish_count(&self) {
        self.shared
            .player_count
            .store(self.players.len() as u32, Ordering::Relaxed);
    }

    fn alloc_entity_id(&mut self) -> i32 {
        loop {
            let id = self.next_entity_id;
            self.next_entity_id = self.next_entity_id.wrapping_add(1).max(1);
            if !self.entity_id_in_use(id) {
                return id;
            }
        }
    }

    fn player_index(&self, uuid: Uuid) -> Option<usize> {
        self.players.iter().position(|p| p.profile.uuid == uuid)
    }
}

/// Whether a client action resets the idle timer (`ServerPlayer.resetLastActionTime`): the
/// passive ones (tick boundaries, settings, answers, a repeated position) do not.
fn counts_as_activity(action: &ClientAction) -> bool {
    !matches!(
        action,
        ClientAction::Loaded
            | ClientAction::ClientTickEnd
            | ClientAction::Move { .. }
            | ClientAction::PredictedMove { .. }
            | ClientAction::ViewDistance(_)
            | ClientAction::SignedSkin(_)
            | ClientAction::BedrockSkin { .. }
            | ClientAction::SetSkinParts(_)
            | ClientAction::ReceivePlayerChat(_)
            | ClientAction::Sync(_)
            | ClientAction::ResourcePackStatus { .. }
            | ClientAction::Disconnected
    )
}

fn clamp_position(p: Position) -> Position {
    Position {
        x: p.x.clamp(-MAX_HORIZONTAL, MAX_HORIZONTAL),
        y: p.y.clamp(-MAX_VERTICAL, MAX_VERTICAL),
        z: p.z.clamp(-MAX_HORIZONTAL, MAX_HORIZONTAL),
    }
}

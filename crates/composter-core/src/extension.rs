//! Contract between the game core and in-process extensions (the Bukkit plugin host).
//!
//! An [`Extension`] lives on the tick thread. The core calls it at well-defined
//! points and hands it a [`CoreApi`] for the duration of each call. The extension
//! may call back into the core through that handle, including from inside an
//! event (a plugin reacting to a block break may set other blocks).
//!
//! Rules:
//! - All calls happen on the tick thread. An extension must never keep the
//!   `CoreApi` reference past the call that provided it.
//! - The core fires an event only when its own state is consistent, and applies
//!   the action afterwards, honouring `cancelled` and any changed fields. After an event
//!   returns, the core re-validates whatever the extension could have changed in the meantime
//!   (the player may be gone, the slot may hold something else) before it applies the action.
//! - While an extension call is running, changes it makes through `CoreApi` do
//!   not fire further events (no recursion into the extension).
//! - A panic inside any extension call is caught at the call boundary, logged, and the
//!   extension is disabled for the rest of the server's life (it receives no further calls).
//! - Everything here is edition-agnostic and uses the Java Edition data model,
//!   like the rest of the core.

use composter_world::persist::WeatherState;
use composter_world::{BlockPos, BlockState, Difficulty, Dimension};
use uuid::Uuid;

use crate::session::{
    CommandInfo, ContainerKind, EntityKind, Face, GameMode, Hand, ItemStack, PlayerProfile,
    Position, Rotation, Sidebar, Slot, Velocity, ViewUpdate,
};

/// An in-process extension driven by the tick thread.
///
/// The value is created on another thread and moved to the tick thread, where
/// [`Extension::on_start`] runs first; thread-bound resources (such as a JVM)
/// must be created there, not in the constructor.
pub trait Extension: Send {
    /// Called once on the tick thread before the first tick.
    fn on_start(&mut self, api: &mut dyn CoreApi) {
        let _ = api;
    }

    /// Called once per tick, before player actions of that tick are applied.
    fn on_tick(&mut self, api: &mut dyn CoreApi) {
        let _ = api;
    }

    /// Called for each event. The extension may change the event's mutable
    /// fields; the core reads them back when the call returns.
    fn on_event(&mut self, api: &mut dyn CoreApi, event: &mut Event) {
        let _ = (api, event);
    }

    /// Called once on the tick thread after the last tick. Every player is still online
    /// ([`CoreApi::online_players`] lists them all and messages reach them), so per-player
    /// data can be saved here. Afterwards the core disconnects and removes the players
    /// **without** firing [`Event::PlayerQuit`], then saves the world and flushes the storage.
    fn on_shutdown(&mut self, api: &mut dyn CoreApi) {
        let _ = api;
    }

    /// Callbacks for the connection threads (login and server list), which must not wait for the
    /// tick thread. Read once when the extension is handed to the [`crate::ServerBuilder`].
    fn connection_hooks(&self) -> Option<std::sync::Arc<dyn ConnectionHooks>> {
        None
    }

    /// Optional callbacks for worker-side structure generation, installed after `on_start`.
    fn structure_hooks(&self) -> Option<std::sync::Arc<dyn composter_world::StructureHooks>> {
        None
    }

    /// Which of the hot events ([`interest`]) the extension wants to see right now. The core asks
    /// before it builds anything for them (a block update, a redstone change, a piston stroke, a
    /// block's drops), so an extension without a listener costs nothing but this call. The default
    /// is everything.
    fn interest(&self) -> u32 {
        interest::ALL
    }
}

/// A login that is about to be queued for the tick thread (see [`ConnectionHooks::async_pre_login`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginAttempt {
    pub name: String,
    pub uuid: Uuid,
    pub address: Option<std::net::IpAddr>,
    pub edition: crate::session::Edition,
}

/// How a login ends before the join (`AsyncPlayerPreLoginEvent.Result`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreLoginResult {
    #[default]
    Allowed,
    KickFull,
    KickBanned,
    KickWhitelist,
    KickOther,
}

/// The verdict of the pre-login events. Anything but [`PreLoginResult::Allowed`] refuses the login
/// with `message` (the disconnect text).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PreLoginDecision {
    pub result: PreLoginResult,
    pub message: String,
}

/// A Java server list request (`ServerListPingEvent`). The hook may change everything except
/// `address` and `hostname`.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerListPing {
    /// The address of the client that asks.
    pub address: std::net::IpAddr,
    /// The host name the client used to connect (the handshake's server address).
    pub hostname: String,
    /// The message of the day (legacy `\u{a7}` colour codes allowed).
    pub motd: String,
    pub max_players: i32,
    /// The online count shown to the client.
    pub online_players: i32,
    /// The players listed in the hover sample, shown at most [`ServerListPing::SAMPLE_LIMIT`].
    pub players: Vec<(Uuid, String)>,
}

impl ServerListPing {
    /// The vanilla sample size (`ServerStatus.Players` lists at most 12 names).
    pub const SAMPLE_LIMIT: usize = 12;
}

/// Extension callbacks that run on connection threads, not on the tick thread, and therefore
/// cannot reach [`CoreApi`]. They may block (a plugin may query a database).
pub trait ConnectionHooks: Send + Sync {
    /// Runs before the join is queued (CraftBukkit's `AsyncPlayerPreLoginEvent`, off the main
    /// thread). The decision is carried to the tick thread, where [`Event::PlayerPreLogin`] lets
    /// the legacy event adjust it; anything but `Allowed` then refuses the login.
    fn async_pre_login(&self, attempt: &LoginAttempt) -> PreLoginDecision {
        let _ = attempt;
        PreLoginDecision::default()
    }

    /// Runs on a status request of a Java client.
    fn server_list_ping(&self, ping: &mut ServerListPing) {
        let _ = ping;
    }
}

/// Bits of [`Extension::interest`]: the events that fire so often (or whose preparation costs so much)
/// that the core only produces them while the extension asks for them.
pub mod interest {
    /// `BlockPhysicsEvent`: every neighbour update of a block ([`super::Event::Occurrence`] `block_physics`).
    pub const PHYSICS: u32 = 1;
    /// `BlockRedstoneEvent` (`block_redstone`).
    pub const REDSTONE: u32 = 2;
    /// `BlockPistonExtendEvent` / `BlockPistonRetractEvent` (`piston`).
    pub const PISTON: u32 = 4;
    /// `BlockDropItemEvent` (`block_drop_items`): the drops of a block a player broke are held back for it.
    pub const DROP_ITEMS: u32 = 8;
    /// `BlockBreakEvent` listeners that may change the experience (`Event::BlockBreak::exp`).
    pub const BREAK: u32 = 16;
    /// `GenericGameEvent` (`game_event`): every game event of the level (steps, block changes, ...).
    pub const GAME_EVENT: u32 = 32;
    /// `VehicleUpdateEvent` (`vehicle_update`): every tick of every vehicle.
    pub const VEHICLE_UPDATE: u32 = 64;
    /// `PlayerVelocityEvent` (`player_velocity`): the velocity updates of a player are held until the end of the tick.
    pub const VELOCITY: u32 = 128;
    /// `FluidLevelChangeEvent` (`fluid_level`): a flowing fluid changes its level or dries up.
    pub const FLUID_LEVEL: u32 = 256;
    /// `MoistureChangeEvent` (`moisture_change`): a random tick changes the moisture of farmland.
    pub const MOISTURE: u32 = 512;
    /// `HopperInventorySearchEvent` (`hopper_search`): a hopper looks for the container above or in front of it.
    pub const HOPPER_SEARCH: u32 = 1024;
    /// `EntityExhaustionEvent` (`entity_exhaustion`): every exhaustion a player gains (movement adds some each tick).
    pub const EXHAUSTION: u32 = 2048;
    /// `EntityInteractEvent` (`entity_interact`): every tick a non-player entity stands on a pressure plate.
    pub const ENTITY_INTERACT: u32 = 4096;
    /// `EntityKnockbackEvent` / `EntityKnockbackByEntityEvent` (`entity_knockback`).
    pub const KNOCKBACK: u32 = 8192;
    /// `EntityCombustByBlockEvent` (`entity_combust_by_block`): every tick an entity stands in a fire block.
    pub const COMBUST_BLOCK: u32 = 16384;
    /// `BlockReceiveGameEvent` (`block_receive_game_event`): a sculk sensor, calibrated sensor, shrieker or
    /// catalyst in range of a game event.
    pub const BLOCK_RECEIVE_GAME_EVENT: u32 = 65536;
    pub const ALL: u32 = PHYSICS
        | REDSTONE
        | PISTON
        | DROP_ITEMS
        | BREAK
        | GAME_EVENT
        | VEHICLE_UPDATE
        | VELOCITY
        | FLUID_LEVEL
        | MOISTURE
        | HOPPER_SEARCH
        | EXHAUSTION
        | ENTITY_INTERACT
        | KNOCKBACK
        | COMBUST_BLOCK
        | BLOCK_RECEIVE_GAME_EVENT;
}

/// Who issued a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandSource {
    Console,
    Player(Uuid),
}

/// Why a player takes damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DamageCause {
    Fall,
    /// Fell out of the world.
    Void,
    Starvation,
    /// Ran out of air underwater.
    Drowning,
    /// Damage on arriving at an ender pearl's destination.
    EnderPearl,
    /// Standing in lava (4 damage; the burning that goes with it is not modelled).
    Lava,
    /// A melee attack by another player.
    Attack {
        attacker: Uuid,
    },
    /// Hit by an arrow or trident; `shooter` is the owning player, if any.
    Projectile {
        shooter: Option<Uuid>,
    },
    /// Magic damage: harming and poison effects, harming potions.
    Magic,
    /// The wither effect.
    Wither,
    /// The `kill` command.
    Kill,
    /// Requested by the extension ([`CoreApi::damage`]).
    Custom,
    /// `minecraft:generic` (`/damage` without a type): bypasses armour but, unlike
    /// [`DamageCause::Custom`], not the invulnerability time.
    Generic,
    /// Standing in a fire block (`in_fire`, `soul_fire` is `in_fire` too).
    Fire,
    /// Burning (`on_fire`, once a second while the entity is on fire).
    OnFire,
    /// An explosion (`explosion`, `player_explosion`).
    Explosion,
    /// A lightning bolt (`lightning_bolt`).
    Lightning,
    /// Outside the world border (`outside_border`).
    Border,
    /// A falling anvil or other falling block (`falling_block`, `falling_anvil`).
    FallingBlock,
    /// Too many entities in one place (`cramming`, `max_entity_cramming`).
    Cramming,
    /// Powder snow freezing (`freeze`, `freeze_damage` rule, bypasses armor).
    Freeze,
    /// A warden's sonic boom (`sonic_boom`, bypasses armor).
    SonicBoom {
        attacker: Uuid,
    },
    /// Touching a cactus (`cactus`, 1 damage; Bukkit `CONTACT`).
    Cactus,
    /// Moving through a sweet berry bush (`sweet_berry_bush`, 1 damage; Bukkit `CONTACT`).
    SweetBerryBush,
    /// Standing on a magma block (`hot_floor`, 1 damage, a fire damage type; Bukkit `HOT_FLOOR`).
    HotFloor,
    /// Landing on a pointed dripstone stalagmite (`stalagmite`, fall damage doubled, bypasses armor).
    Stalagmite,
    /// A falling pointed dripstone stalactite (`falling_stalactite`; Bukkit `FALLING_BLOCK`).
    FallingStalactite,
}

/// Why a respawn point changed (`PlayerSpawnChangeEvent.Cause`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnChangeCause {
    Bed,
    RespawnAnchor,
    Command,
    /// The extension set it ([`CoreApi::set_respawn_point`]).
    Plugin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractAction {
    LeftClickBlock,
    RightClickBlock,
    LeftClickAir,
    RightClickAir,
}

/// What a [`Event::PlayerFish`] reports (`PlayerFishEvent.State`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FishState {
    /// The player casts the line; cancelling keeps the bobber from appearing.
    Fishing,
    /// A fish bites (the bobber is pulled down).
    Bite,
    /// Reeled in on a bite: one event per caught stack; cancelling drops that stack and its
    /// experience.
    CaughtFish,
    /// Reeled in while hooked to an entity; cancelling does not pull it.
    CaughtEntity,
    /// Reeled in while the bobber lies on the ground.
    InGround,
    /// Reeled in over water without a bite.
    FailedAttempt,
    /// Reeled in while the bobber is in the air.
    ReelIn,
}

/// Why a player was moved (`PlayerTeleportEvent.TeleportCause`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeleportCause {
    /// A command (`/tp`, `/teleport`, `/spreadplayers`, `/rotate`).
    Command,
    EnderPearl,
    EndGateway,
    /// A spectator jumped to another player.
    Spectate,
    /// The extension asked for it ([`CoreApi::teleport`]).
    Plugin,
}

/// Why a player may or may not lie down (`PlayerBedEnterEvent.BedEnterResult`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BedEnterResult {
    Ok,
    /// The dimension does not allow sleeping (the bed would explode); never reported by the core,
    /// which handles that case before the event.
    NotPossibleHere,
    /// Not at night or in a thunderstorm.
    NotPossibleNow,
    TooFarAway,
    /// Monsters are nearby.
    NotSafe,
    /// The bed is occupied or obstructed.
    OtherProblem,
}

/// What a raid event reports (`org.bukkit.event.raid`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaidKind {
    /// A player with Raid Omen enters a village and a new raid is about to start
    /// (`RaidTriggerEvent`; cancellable).
    Trigger,
    /// A wave of raiders has just spawned (`RaidSpawnWaveEvent`).
    SpawnWave,
    /// The raid ended in victory or defeat (`RaidFinishEvent`; `players` are the heroes).
    Finish,
    /// The raid was removed (`RaidStopEvent`).
    Stop,
}

/// Why a raid was stopped (`RaidStopEvent.Reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaidStopReason {
    Peace,
    Timeout,
    Finished,
    /// No place to spawn the next wave could be found.
    Unspawnable,
    NotInVillage,
    /// The `raids` game rule was turned off.
    RuleDisabled,
}

/// A copy of a raid's state.
#[derive(Debug, Clone, PartialEq)]
pub struct RaidInfo {
    pub id: i32,
    pub center: BlockPos,
    pub omen_level: i32,
    /// `0` ongoing, `1` victory, `2` loss, `3` stopped.
    pub status: u8,
    pub spawned_groups: i32,
    pub total_groups: i32,
    pub ticks_active: i64,
    pub started: bool,
    pub total_health: f32,
    pub heroes: Vec<Uuid>,
    /// Entity ids of the raiders that belong to the raid.
    pub raiders: Vec<i32>,
}

/// One inventory operation a player asked for (see the matching `ClientAction`s).
#[derive(Debug, Clone, PartialEq)]
pub enum InventoryOp {
    Move {
        from: Slot,
        to: Slot,
        count: u8,
    },
    Swap {
        a: Slot,
        b: Slot,
    },
    Drop {
        from: Slot,
        count: u8,
    },
    /// `result` is one crafted stack (the recipe's output for a single craft).
    Craft {
        times: u8,
        to: Option<Slot>,
        result: ItemStack,
    },
    CreativeSet {
        slot: Slot,
        item: Option<ItemStack>,
    },
}

/// Something that is about to happen (or, for join/quit, is happening). Events with a
/// `cancelled` field do not happen when the extension sets it; the core then sends the client
/// the true state of whatever it predicted.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A client is about to enter the world (it is not online yet). Setting `refuse` turns the
    /// login down with that message ([`crate::session::JoinError::Refused`]). Fired only for a
    /// login the core would otherwise accept: a full server and a duplicate login are answered
    /// before this event.
    PlayerLogin {
        profile: PlayerProfile,
        refuse: Option<String>,
    },
    /// A login passed the async pre-login hook ([`ConnectionHooks::async_pre_login`]) and now
    /// reaches the tick thread, before every other check (CraftBukkit's legacy `PlayerPreLoginEvent`,
    /// fired only where plugins listen). `decision` carries the hook's verdict; the extension may
    /// change it. Anything but `Allowed` refuses the login with the message.
    PlayerPreLogin {
        name: String,
        uuid: Uuid,
        address: Option<std::net::IpAddr>,
        decision: PreLoginDecision,
    },
    /// The command tree is about to be sent to the player (`PlayerCommandSendEvent`). `commands` are
    /// the command names (labels) the player would see; the extension removes the ones to hide.
    PlayerCommandSend {
        player: Uuid,
        commands: Vec<String>,
    },
    /// The player asked for completions of `buffer` (as typed, with the leading slash if any); the
    /// core's `completions` are offered (`TabCompleteEvent`). The extension may replace them.
    /// Cancelling sends the player no answer at all.
    TabComplete {
        player: Uuid,
        buffer: String,
        completions: Vec<String>,
        cancelled: bool,
    },
    /// The player has been added to the world. `message` is the join message
    /// broadcast to everyone; `None` suppresses it.
    PlayerJoin {
        player: Uuid,
        message: Option<String>,
    },
    /// The player is about to be removed (still present in [`CoreApi::player`]). Not fired
    /// at server shutdown; see [`Extension::on_shutdown`].
    PlayerQuit {
        player: Uuid,
        message: Option<String>,
    },
    /// A chat message is about to be broadcast.
    PlayerChat {
        player: Uuid,
        message: String,
        cancelled: bool,
    },
    /// The player is about to move. Cancelling keeps the player at `from`;
    /// changing `to` moves the player there instead.
    PlayerMove {
        player: Uuid,
        from: (Position, Rotation),
        to: (Position, Rotation),
        cancelled: bool,
    },
    PlayerToggleSneak {
        player: Uuid,
        sneaking: bool,
    },
    PlayerToggleSprint {
        player: Uuid,
        sprinting: bool,
    },
    /// A Bedrock player answered a form sent with [`CoreApi::send_form`]; `response` is the
    /// JSON the client produced, `None` when the player closed the form.
    FormResponse {
        player: Uuid,
        form_id: u32,
        response: Option<String>,
    },
    /// A custom payload from the client on a channel other than the protocol's own
    /// (`minecraft:brand`, `minecraft:register`, `minecraft:unregister`), the transport of
    /// plugin messages.
    PluginMessage {
        player: Uuid,
        channel: String,
        data: Vec<u8>,
    },
    /// The player clicked with a hand, before the click has any effect. Fired for a dig start
    /// (`LeftClickBlock`), an arm swing without target (`LeftClickAir`), a use on a block
    /// (`RightClickBlock`) and a use without target (`RightClickAir`). Cancelling suppresses
    /// the effect (no break start, no block interaction or placement, no eating).
    PlayerInteract {
        player: Uuid,
        action: InteractAction,
        hand: Hand,
        pos: Option<BlockPos>,
        face: Option<Face>,
        cancelled: bool,
    },
    /// A player is about to break the block at `pos`, currently `state`. With `drop_items`
    /// false the block breaks without dropping anything. Drops and tool wear are computed from
    /// the item the player holds when the event returns (the extension may swap or repair it).
    BlockBreak {
        player: Uuid,
        pos: BlockPos,
        state: BlockState,
        drop_items: bool,
        /// The experience the block pays (`BlockBreakEvent.getExpToDrop`), which the extension may
        /// change. Rolled before the event only while a `BlockBreakEvent` listener exists
        /// ([`interest::BREAK`]); otherwise 0 here and the core rolls it as it always did.
        exp: i32,
        cancelled: bool,
    },
    /// A player is about to place `state` at `pos`, replacing `replaced`. The extension may
    /// change `state`.
    BlockPlace {
        player: Uuid,
        pos: BlockPos,
        state: BlockState,
        replaced: BlockState,
        hand: Hand,
        /// The other blocks the placement puts down (the head of a bed, the top of a door or a tall
        /// plant): position, new state and the state it replaces. Not empty means a
        /// `BlockMultiPlaceEvent`.
        others: Vec<(BlockPos, BlockState, BlockState)>,
        cancelled: bool,
    },
    /// A command line without the leading slash. The extension sets `handled`
    /// when it recognised the command; otherwise the core tries its own commands and then
    /// reports the command as unknown.
    Command {
        source: CommandSource,
        line: String,
        handled: bool,
    },
    /// Completion of a known extension command by a player. The line excludes the slash.
    /// The extension must enforce current permissions before writing suggestions.
    CommandSuggestions {
        player: Uuid,
        line: String,
        suggestions: Vec<String>,
    },
    /// An item entity is about to appear in the world (a block drop, a death drop; a stack
    /// thrown by a player fires [`Event::PlayerDropItem`] instead).
    ItemSpawn {
        stack: ItemStack,
        position: Position,
        cancelled: bool,
    },
    /// A dropped item reached the end of its life (6000 ticks) and is about to despawn; it is
    /// still present in [`CoreApi::entity`]. Cancelling restarts its age.
    ItemDespawn {
        entity_id: i32,
        stack: ItemStack,
        position: Position,
        cancelled: bool,
    },
    /// A player is about to throw `stack` into the world. Cancelling keeps the items where
    /// they were.
    PlayerDropItem {
        player: Uuid,
        stack: ItemStack,
        cancelled: bool,
    },
    /// A player is about to pick up `stack` (the part of the item entity that fits).
    PlayerPickupItem {
        player: Uuid,
        entity_id: i32,
        stack: ItemStack,
        cancelled: bool,
    },
    /// A player is about to take `amount` damage (already reduced by armor). The extension
    /// may change `amount`.
    PlayerDamage {
        player: Uuid,
        cause: DamageCause,
        amount: f32,
        cancelled: bool,
    },
    /// A player's health reached 0. `message` is broadcast (`None` suppresses it). With
    /// `keep_inventory` the items stay in the inventory instead of dropping.
    PlayerDeath {
        player: Uuid,
        message: Option<String>,
        keep_inventory: bool,
    },
    /// A dead player is about to respawn at `position` in `dimension`; the extension may change
    /// both. `bed_spawn` / `anchor_spawn`: the position comes from the player's bed or respawn
    /// anchor (not the world spawn).
    PlayerRespawn {
        player: Uuid,
        position: Position,
        dimension: Dimension,
        bed_spawn: bool,
        anchor_spawn: bool,
    },
    /// A player is about to lie down in the bed whose head is at `bed` (every condition is met).
    /// Cancelling keeps the player standing.
    PlayerBedEnter {
        player: Uuid,
        bed: BlockPos,
        /// What the vanilla conditions say; the extension may allow a failed bed or deny a
        /// good one through `allow`.
        result: BedEnterResult,
        /// `Some(true)` forces the player into the bed, `Some(false)` keeps them out; `None`
        /// leaves it to `result`.
        allow: Option<bool>,
        cancelled: bool,
    },
    /// A player got up from the bed whose head is at `bed`.
    /// A fishing rod was used (`PlayerFishEvent`). `hook` is the bobber's entity id (`0` before
    /// it exists); `caught` is the stack of [`FishState::CaughtFish`] or the hooked entity id
    /// of [`FishState::CaughtEntity`]; `exp` is the experience of a caught stack and may be
    /// changed.
    PlayerFish {
        player: Uuid,
        state: FishState,
        hook: i32,
        caught: Option<ItemStack>,
        entity: Option<i32>,
        exp: i32,
        cancelled: bool,
    },
    PlayerBedLeave {
        player: Uuid,
        bed: BlockPos,
    },
    /// A player's respawn point is about to change to `location` (`None`: it is forgotten).
    /// Cancelling keeps the old one.
    PlayerSpawnChange {
        player: Uuid,
        location: Option<(Dimension, BlockPos)>,
        cause: SpawnChangeCause,
        cancelled: bool,
    },
    /// A player is about to use a portal to `to` in `to_dimension`; the extension may cancel
    /// the trip or change the destination position.
    PlayerPortal {
        player: Uuid,
        from_dimension: Dimension,
        to_dimension: Dimension,
        from: Position,
        to: Position,
        cancelled: bool,
    },
    /// A player arrived in another dimension (after the move).
    PlayerChangedWorld {
        player: Uuid,
        from_dimension: Dimension,
    },
    /// A player's food level is about to become `food`; the extension may change it.
    FoodLevelChange {
        player: Uuid,
        food: u8,
        cancelled: bool,
    },
    /// A player finished eating `stack` (one item of it is about to be consumed).
    PlayerItemConsume {
        player: Uuid,
        stack: ItemStack,
        cancelled: bool,
    },
    /// A player is about to select another hotbar slot.
    PlayerHeldSlot {
        player: Uuid,
        from: u8,
        to: u8,
        cancelled: bool,
    },
    /// A player's game mode is about to change by one of the core's own commands. Not fired
    /// for [`CoreApi::set_game_mode`] (changes made through `CoreApi` never fire events).
    PlayerGameMode {
        player: Uuid,
        game_mode: GameMode,
        cancelled: bool,
    },
    /// A player is about to perform an inventory operation; all slots are still unchanged.
    InventoryAction {
        player: Uuid,
        op: InventoryOp,
        cancelled: bool,
    },
    /// A container window is about to open for a player because it used a block (a chest, a
    /// crafting table). Not fired for [`CoreApi::open_container`].
    ContainerOpen {
        player: Uuid,
        kind: ContainerKind,
        /// The block of the container, or the block a container vehicle stands in.
        pos: BlockPos,
        /// The entity whose inventory opens (a chest boat, a chest or hopper minecart); `pos` is then
        /// only where it stands.
        entity: Option<i32>,
        cancelled: bool,
    },
    /// The enchanting table window of a player shows the offers for `item`. An extension may
    /// change `offers` (or cancel to show none). Non-enchantable items start cancelled;
    /// an extension can clear the cancellation and supply its own offers.
    PrepareItemEnchant {
        player: Uuid,
        pos: BlockPos,
        seed: i32,
        item: ItemStack,
        bookshelves: u32,
        offers: [crate::session::EnchantOption; 3],
        cancelled: bool,
    },
    /// A player is about to enchant `item` with offer `button` (`0..3`) of its table, paying
    /// `level_cost` levels (and as many lapis lazuli). An extension may change `enchantments`
    /// and `offer_cost`, the minimum player level required after the event.
    EnchantItem {
        player: Uuid,
        pos: BlockPos,
        item: ItemStack,
        button: u8,
        hint: i32,
        hint_level: i32,
        level_cost: i32,
        offer_cost: i32,
        enchantments: Vec<crate::session::Enchantment>,
        cancelled: bool,
    },
    /// An anvil window recomputed its result. An extension may change `result` and `cost`.
    PrepareAnvil {
        player: Uuid,
        first: Option<ItemStack>,
        second: Option<ItemStack>,
        rename: Option<String>,
        result: Option<ItemStack>,
        cost: i32,
        repair_count: u8,
        maximum_cost: i32,
    },
    /// A player is about to gain `amount` experience points (from an orb, a command-free
    /// source such as a furnace). An extension may change `amount`.
    PlayerExpChange {
        player: Uuid,
        amount: i32,
    },
    /// A player's level changed from `old` to `new`.
    PlayerLevelChange {
        player: Uuid,
        old: i32,
        new: i32,
    },
    /// A player's window was closed (by the client, the core or the extension). `container` is
    /// the container that was open, if it was a generic one.
    ContainerClose {
        player: Uuid,
        container: Option<ContainerId>,
    },
    /// An explosion is about to happen. Fired before it hurts anything. `entity` is the mob
    /// (a creeper) that explodes; `entity_source` says that some entity caused it (primed TNT, a
    /// fireball, a crystal); with neither it is a block explosion (a bed, a respawn anchor).
    /// `blocks` are the blocks it would destroy; the extension may remove entries.
    /// `cancelled` stops the explosion altogether; `blocks_cancelled` keeps the blocks
    /// (entities are still hurt).
    Explosion {
        entity: Option<i32>,
        entity_source: bool,
        center: Position,
        radius: f32,
        fire: bool,
        blocks: Vec<BlockPos>,
        cancelled: bool,
        blocks_cancelled: bool,
    },
    /// The rain is about to start or stop (`raining` is the new state). Cancelling keeps the
    /// old weather.
    WeatherChange {
        dimension: Dimension,
        raining: bool,
        cancelled: bool,
    },
    /// The thunder is about to start or stop (`thundering` is the new state).
    ThunderChange {
        dimension: Dimension,
        thundering: bool,
        cancelled: bool,
    },
    /// A lightning bolt is about to strike at `position` (a natural thunderstorm strike).
    LightningStrike {
        dimension: Dimension,
        position: Position,
        cancelled: bool,
    },
    /// Fire is about to burn the block at `pos` away; `igniter` is the fire block.
    BlockBurn {
        pos: BlockPos,
        igniter: Option<BlockPos>,
        cancelled: bool,
    },
    /// Fire is about to appear at `pos` (`state`); `source` is the block that causes it.
    BlockIgnite {
        pos: BlockPos,
        source: Option<BlockPos>,
        cause: IgniteCause,
        state: BlockState,
        cancelled: bool,
    },
    /// A fluid is about to flow from `from` into `to` (the block `face` of `from`).
    BlockFromTo {
        from: BlockPos,
        to: BlockPos,
        face: Face,
        cancelled: bool,
    },
    /// A mob effect is about to be added to (or removed from) a living entity. `amplifier`
    /// and `duration` may be changed for an addition. `removed` is true for a removal.
    /// A living entity is about to be saved from death by a totem of undying (or another
    /// `death_protection` item). Cancelling lets it die (`EntityResurrectEvent`).
    EntityResurrect {
        entity: EntityRef,
        cancelled: bool,
    },
    EffectChange {
        entity: EntityRef,
        effect: u8,
        amplifier: u8,
        duration: i32,
        removed: bool,
        cancelled: bool,
    },
    /// A mob has just been added to the world (a spawn command, an egg, a plugin). Cancelling
    /// removes it again.
    MobSpawn {
        entity_id: i32,
        position: Position,
        /// Why it was added when that is not the plain default: the Bukkit `SpawnReason` name
        /// (`BUILD_WITHER`).
        reason: Option<&'static str>,
        cancelled: bool,
    },
    /// A mob is about to take `amount` raw damage (before armor). `attacker` is the player who
    /// hit it. The extension may change `amount`; cancelling keeps the mob unhurt.
    MobDamage {
        entity_id: i32,
        amount: f32,
        attacker: Option<Uuid>,
        cancelled: bool,
    },
    /// A mob has just died; `by_player` is true when a player's kill pays out experience.
    MobDeath {
        entity_id: i32,
        position: Position,
        by_player: bool,
    },
    /// `rider` is about to mount `vehicle`. Cancelling keeps them apart.
    VehicleEnter {
        rider: i32,
        vehicle: i32,
        cancelled: bool,
    },
    /// `rider` is about to leave `vehicle`. Cancelling keeps the rider seated.
    VehicleExit {
        rider: i32,
        vehicle: i32,
        cancelled: bool,
    },
    /// A hanging entity (frame, painting) is about to be broken by a player or the world.
    HangingBreak {
        entity_id: i32,
        pos: BlockPos,
        cancelled: bool,
    },
    /// A plant is about to grow to `state` at `pos` (a random tick). Cancelling keeps it.
    BlockGrow {
        pos: BlockPos,
        state: BlockState,
        cancelled: bool,
    },
    /// A player is about to be moved by the server (a command, an ender pearl, an end gateway).
    /// The extension may change `to` or cancel. Not fired for a portal ([`Event::PlayerPortal`]).
    PlayerTeleport {
        player: Uuid,
        cause: TeleportCause,
        from_dimension: Dimension,
        to_dimension: Dimension,
        from: Position,
        to: Position,
        cancelled: bool,
    },
    /// The core is about to disconnect a player (`/kick`, `/ban`, whitelist enforcement).
    /// The extension may change `reason`; cancelling keeps the player online.
    PlayerKick {
        player: Uuid,
        reason: String,
        cancelled: bool,
    },
    /// The chunks and data of `dimension` are about to be written (autosave, `/save-all`).
    WorldSave {
        dimension: Dimension,
    },
    /// A player is about to empty (`fill` false) or fill (`fill` true) a bucket on the block at
    /// `pos` (`face` of it). `bucket` is the item in hand, `result` what it becomes; the
    /// extension may change `result` or cancel.
    PlayerBucket {
        player: Uuid,
        fill: bool,
        pos: BlockPos,
        face: Face,
        bucket: ItemStack,
        result: ItemStack,
        cancelled: bool,
    },
    /// A player completed the advancement `id` (`minecraft:story/mine_stone`); its rewards are
    /// granted right after.
    AdvancementDone {
        player: Uuid,
        id: String,
    },
    /// A player is about to obtain `criterion` of the advancement `id` (`minecraft:story/root`;
    /// trigger, `/advancement grant`). Cancelling leaves it unawarded, so neither
    /// [`Event::AdvancementDone`] nor the rewards follow. Not fired for a criterion already held.
    AdvancementCriterionGrant {
        player: Uuid,
        id: String,
        criterion: String,
        cancelled: bool,
    },
    /// A player is about to unlock the recipe `recipe` (`minecraft:name`). Cancelling keeps it
    /// locked.
    RecipeDiscover {
        player: Uuid,
        recipe: String,
        cancelled: bool,
    },
    /// A raid event. `players` is the player who triggers ([`RaidKind::Trigger`]) or the heroes
    /// ([`RaidKind::Finish`]); `wave` lists the raiders of the new wave and `leader` its patrol
    /// leader ([`RaidKind::SpawnWave`]); `reason` is set for [`RaidKind::Stop`].
    Raid {
        kind: RaidKind,
        raid: RaidInfo,
        players: Vec<Uuid>,
        wave: Vec<i32>,
        leader: Option<i32>,
        reason: Option<RaidStopReason>,
        cancelled: bool,
    },
    /// A monster spawner at `spawner` has just spawned the mob `entity_id`. Cancelling removes it.
    SpawnerSpawn {
        entity_id: i32,
        spawner: BlockPos,
        cancelled: bool,
    },
    /// A block is about to change without a player (`BlockFormEvent`, `BlockSpreadEvent`,
    /// `BlockFadeEvent`); `state` is the new state at `pos` and `source` the block it comes
    /// from (the spreading grass, the fire that goes out). Cancelling keeps the old block.
    BlockChange {
        kind: BlockChangeKind,
        pos: BlockPos,
        state: BlockState,
        source: Option<BlockPos>,
        cancelled: bool,
    },
    /// An entity (not a player) is about to change the block at `pos` into `state`
    /// (`EntityChangeBlockEvent`): a landing falling block, a trampled farmland, a sheep
    /// eating grass. Cancelling keeps the old block.
    EntityChangeBlock {
        entity_id: i32,
        pos: BlockPos,
        state: BlockState,
        cancelled: bool,
    },
    /// An entity is about to be set on fire for `ticks` (`EntityCombustEvent`). The extension
    /// may change `ticks` or cancel. `combuster` is the entity that lit it (`EntityCombustByEntityEvent`).
    EntityCombust {
        entity: EntityRef,
        ticks: i32,
        combuster: Option<i32>,
        cancelled: bool,
    },
    /// A hopper or dropper is about to move `item` out of the container at `source` into the one
    /// at `destination` (`InventoryMoveItemEvent`). `initiator` is the hopper or dropper.
    /// The extension may change `item` (the moved amount stays one) or cancel.
    InventoryMoveItem {
        source: BlockPos,
        destination: BlockPos,
        initiator: BlockPos,
        item: ItemStack,
        /// The container entity (a chest boat or container minecart) behind `source` / `destination`, whose
        /// position is then the block it stands in.
        source_entity: Option<i32>,
        destination_entity: Option<i32>,
        cancelled: bool,
    },
    /// A hopper is about to pick up the item entity `item_entity` (`InventoryPickupItemEvent`).
    InventoryPickupItem {
        hopper: BlockPos,
        item_entity: i32,
        /// The hopper minecart that collects it (`hopper` is then the block it stands in).
        hopper_entity: Option<i32>,
        cancelled: bool,
    },
    /// A dispenser or dropper at `pos` is about to dispense `item` (one item) towards `facing`
    /// (`BlockDispenseEvent`). The extension may replace the item (the block then dispenses
    /// the replacement and keeps its own item) or cancel (nothing happens, no sound).
    BlockDispense {
        pos: BlockPos,
        item: ItemStack,
        facing: Face,
        cancelled: bool,
    },
    /// A furnace is about to consume `fuel` (`FurnaceBurnEvent`); `burn_ticks` may be changed.
    /// Cancelling leaves the fuel untouched and the furnace off.
    FurnaceBurn {
        pos: BlockPos,
        fuel: ItemStack,
        burn_ticks: u32,
        cancelled: bool,
    },
    /// A furnace is about to finish smelting `source` into `result` (`FurnaceSmeltEvent`). The
    /// extension may replace the result or cancel (the progress is lost).
    FurnaceSmelt {
        pos: BlockPos,
        source: ItemStack,
        result: ItemStack,
        cancelled: bool,
    },
    /// A brewing stand is about to finish a brew (`BrewEvent`); `results` are the three bottle
    /// slots after the brew (may be replaced). Cancelling keeps the ingredient and the bottles.
    Brew {
        pos: BlockPos,
        ingredient: ItemStack,
        fuel: u32,
        results: [Option<ItemStack>; 3],
        cancelled: bool,
    },
    /// A projectile entity has just been launched (`ProjectileLaunchEvent`). Cancelling removes
    /// it again. `shooter` is the entity that shot it.
    ProjectileLaunch {
        entity_id: i32,
        shooter: Option<EntityRef>,
        cancelled: bool,
    },
    /// A projectile hits an entity or a block (`ProjectileHitEvent`). Cancelling lets an arrow
    /// fly on through the entity (blocks are not cancellable).
    ProjectileHit {
        entity_id: i32,
        hit_entity: Option<EntityRef>,
        hit_block: Option<(BlockPos, Face)>,
        cancelled: bool,
    },
    /// A player's item is about to lose `damage` durability (`PlayerItemDamageEvent`).
    /// The extension may change the damage or cancel.
    PlayerItemDamage {
        player: Uuid,
        item: ItemStack,
        damage: i32,
        cancelled: bool,
    },
    /// A player's item has just broken (`PlayerItemBreakEvent`).
    PlayerItemBreak {
        player: Uuid,
        item: ItemStack,
    },
    /// Two animals `mother` and `father` (entity ids) have produced the baby `child`, which is
    /// not shown yet (`EntityBreedEvent`); `breeder` is the player who fed them. The extension
    /// may change `experience` (the orbs dropped) or cancel (the baby is removed, no experience).
    EntityBreed {
        mother: i32,
        father: i32,
        child: i32,
        breeder: Option<Uuid>,
        experience: i32,
        cancelled: bool,
    },
    /// The crafting grid of a player changed and now yields `result` (`PrepareItemCraftEvent`).
    /// `grid` is the 2x2 or 3x3 grid, row by row. A plugin that sets the result to `None`
    /// blocks the craft; a different result is not supported (the recipe result stays).
    PrepareItemCraft {
        player: Uuid,
        grid: Vec<Option<ItemStack>>,
        result: Option<ItemStack>,
    },
    /// `owner` is about to tame the animal `entity_id` (`EntityTameEvent`). Cancelling keeps it wild.
    EntityTame {
        entity_id: i32,
        owner: Uuid,
        cancelled: bool,
    },
    /// A gameplay occurrence the bridge turns into a Bukkit event. `kind` names it, `strs` and `nums`
    /// carry its fields (the layout per kind is documented by the bridge's `MoreEvents`). The extension
    /// may rewrite `nums` and cancel where the Bukkit event is cancellable.
    Occurrence {
        kind: &'static str,
        strs: Vec<String>,
        nums: Vec<f64>,
        /// Item stacks that go with the occurrence (the extension may replace them).
        stacks: Vec<Option<ItemStack>>,
        cancelled: bool,
    },
}

/// What happens to a block in [`Event::BlockChange`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockChangeKind {
    /// A block forms (snow, ice, obsidian, concrete): `BlockFormEvent`.
    Form,
    /// A block spreads from `source` (grass, mycelium, vines, sculk): `BlockSpreadEvent`.
    Spread,
    /// A block fades away (melting snow or ice, a dying coral, burnt-out fire): `BlockFadeEvent`.
    Fade,
}

/// Why fire appears (`BlockIgniteEvent.IgniteCause`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgniteCause {
    Spread,
    Lava,
    Lightning,
    Explosion,
}

/// A living entity: a player, or any other entity by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityRef {
    Player(Uuid),
    Entity(i32),
}

/// A non-player entity of any kind.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldEntity {
    pub entity_id: i32,
    pub uuid: Uuid,
    /// The entity type key, for example `minecraft:zombie`.
    pub type_name: String,
    pub position: Position,
    pub velocity: Velocity,
    /// `(health, max health)` of a living entity.
    pub health: Option<(f32, f32)>,
    /// Ticks since the entity was created.
    pub age: u32,
}

/// Player state beyond [`PlayerSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerStatus {
    /// Remaining fire ticks (negative: fire immunity left); 0 when not burning.
    pub fire_ticks: i32,
    pub fall_distance: f64,
    /// Remaining air in ticks.
    pub air: i32,
    pub exhaustion: f32,
    pub absorption: f32,
    pub max_health: f32,
    /// Ticks of damage invulnerability left.
    pub invulnerable_ticks: u8,
}

/// One settable part of [`PlayerStatus`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StatusChange {
    FireTicks(i32),
    FallDistance(f64),
    Air(i32),
    Exhaustion(f32),
    Absorption(f32),
    /// Sets the sneaking pose without firing a toggle event (the client's next toggle wins).
    Sneaking(bool),
    Sprinting(bool),
}

/// A mob effect on a living entity (`MobEffectInstance`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectInfo {
    /// `minecraft:mob_effect` protocol id.
    pub effect: u8,
    pub amplifier: u8,
    /// Remaining ticks; negative for an infinite effect.
    pub duration: i32,
    pub ambient: bool,
    pub particles: bool,
    pub icon: bool,
}

/// A copy of the world border of one dimension.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BorderInfo {
    pub center_x: f64,
    pub center_z: f64,
    /// The size right now (it changes every tick while the border moves).
    pub size: f64,
    /// Where a moving border ends and in how many ticks (`lerp_ticks == 0`: it does not move).
    pub lerp_target: f64,
    pub lerp_ticks: i64,
    pub damage_per_block: f64,
    pub damage_buffer: f64,
    pub warning_blocks: i32,
    pub warning_ticks: i32,
}

impl Default for BorderInfo {
    /// The vanilla border: as large as the world can be.
    fn default() -> Self {
        Self {
            center_x: 0.0,
            center_z: 0.0,
            size: f64::from(5.999_997E7_f32),
            lerp_target: f64::from(5.999_997E7_f32),
            lerp_ticks: 0,
            damage_per_block: 0.2,
            damage_buffer: 5.0,
            warning_blocks: 5,
            warning_ticks: 300,
        }
    }
}

/// A copy of one player's state at the time of the call.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSnapshot {
    pub profile: PlayerProfile,
    pub entity_id: i32,
    pub position: Position,
    pub rotation: Rotation,
    pub on_ground: bool,
    pub game_mode: GameMode,
    pub health: f32,
    pub food: u8,
    pub saturation: f32,
    /// Dead and not respawned yet.
    pub dead: bool,
    pub sneaking: bool,
    pub sprinting: bool,
    /// Selected hotbar slot.
    pub held_slot: u8,
    pub op: bool,
}

/// A copy of one non-player entity's state at the time of the call.
#[derive(Debug, Clone, PartialEq)]
pub struct EntitySnapshot {
    pub entity_id: i32,
    pub uuid: Uuid,
    pub kind: EntityKind,
    pub position: Position,
    pub velocity: Velocity,
    /// Ticks since the entity was created.
    pub age: u32,
}

/// The settable part of a dropped item entity that [`EntitySnapshot`] does not carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemState {
    /// Ticks until a player may pick the item up (0 = now).
    pub pickup_delay: u32,
    /// Ticks since the entity was created (`EntitySnapshot::age`).
    pub ticks: u32,
    /// Ticks towards despawning (a merge can lower it); the item despawns at 6000 unless
    /// [`ItemState::unlimited_lifetime`] is set.
    pub age: u32,
    pub unlimited_lifetime: bool,
    /// Whether gravity pulls the item down.
    pub gravity: bool,
    /// When set, only this player may pick the item up.
    pub owner: Option<Uuid>,
    /// The player who threw the item.
    pub thrower: Option<Uuid>,
    /// Resting on a block. Read only: [`CoreApi::set_item_state`] ignores it.
    pub on_ground: bool,
}

/// Static settings of the running server that extensions may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerSettings {
    /// Largest view distance a player gets, in chunks.
    pub max_view_distance: u8,
    pub simulation_distance: u8,
    pub default_game_mode: GameMode,
}

/// Identifies a generic container: a chest-like block's inventory, or a window-only container
/// an extension created. Ids are never reused during one run of the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ContainerId(pub u64);

/// Category and playback seed for a positional sound supplied by an extension.
#[derive(Debug, Clone, Copy, Default)]
pub struct SoundOptions {
    pub source: i32,
    pub seed: i64,
}

/// What an extension may ask of the core. Methods that name a player return
/// `false` (or `None`) when that player is not online; methods that name an entity or a
/// container likewise when it does not exist.
///
/// A player is online from [`Event::PlayerJoin`] until [`Event::PlayerQuit`] has been
/// delivered. That includes a player who was kicked or lost the connection earlier in the
/// tick and is only removed at its end: [`CoreApi::player`] and [`CoreApi::online_players`]
/// still list it and the other methods accept it. What cannot reach a disconnected player
/// (a message, a teleport, a second kick) is silently dropped but still reported as `true`.
///
/// Changes made through this trait take effect immediately, are shown to the clients
/// concerned, and fire no events.
pub trait CoreApi {
    // ---- server ----
    fn max_players(&self) -> u32;
    /// Number of ticks since the server started.
    fn current_tick(&self) -> u64;
    /// Asks the server to shut down after the current tick.
    fn request_shutdown(&mut self);
    /// Saves changed chunks, players and world data now.
    fn save_all(&mut self);
    /// Writes a line of output for the server console (the answer to a console command).
    /// The default logs it at info level with the target `console`.
    fn console_message(&mut self, text: &str) {
        tracing::info!(target: "console", "{text}");
    }
    /// The commands of the extension that clients may offer for completion; replaces the
    /// earlier list. The core adds its own commands and tells every online player.
    fn set_commands(&mut self, commands: Vec<CommandInfo>);
    /// Supplies the set of permission-checked command labels for one player.
    fn set_command_permissions(&mut self, player: Uuid, allowed: Vec<String>) {
        let _ = (player, allowed);
    }
    fn is_op(&self, player: Uuid) -> bool;
    /// Sends a custom payload (plugin message) to a Java client. The client must have
    /// registered `channel` through `minecraft:register`. Returns false when it did not, when
    /// the player is unknown, or when the payload is too large (32767 bytes).
    fn send_plugin_message(&mut self, _player: Uuid, _channel: &str, _data: &[u8]) -> bool {
        false
    }
    /// Shows a form (the JSON of Bedrock's custom form UI) to a Bedrock player. Returns the form
    /// id that [`Event::FormResponse`] reports, or `None` for a Java or unknown player.
    fn send_form(&mut self, _player: Uuid, _json: &str) -> Option<u32> {
        None
    }
    /// Shows a toast to a Bedrock player. Returns false for a Java or unknown player.
    fn send_toast(&mut self, _player: Uuid, _title: &str, _content: &str) -> bool {
        false
    }
    /// One Bedrock viewer only. Returns false for an unknown or invisible mob,
    /// a mismatched species, or a non-Bedrock viewer. Reapply after a new spawn.
    /// No client request can issue this operation.
    fn override_mob_display(
        &mut self,
        _player: Uuid,
        _entity_id: i32,
        _change: crate::session::MobDisplayOverride,
    ) -> bool {
        false
    }
    /// The client brand the player sent (`minecraft:brand`), for example `vanilla`.
    fn client_brand(&self, _player: Uuid) -> Option<String> {
        None
    }
    /// Also works for players who are not online; persisted.
    fn set_op(&mut self, player: Uuid, name: &str, op: bool);

    // ---- world ----
    /// Dimension key of the (single) world, for example `minecraft:overworld`.
    fn world_name(&self) -> String;
    fn world_seed(&self) -> i64;
    /// World spawn position.
    fn world_spawn(&self) -> Position;
    fn set_world_spawn(&mut self, position: Position);
    fn world_spawn_rotation(&self) -> Rotation;
    fn set_world_spawn_with_rotation(&mut self, position: Position, rotation: Rotation) -> bool;
    fn difficulty(&self) -> Difficulty;
    fn set_difficulty(&mut self, difficulty: Difficulty);
    /// `(world_age, time_of_day)`, see `ViewUpdate::Time`.
    fn time(&self) -> (u64, u64);
    fn set_time_of_day(&mut self, time_of_day: u64);
    /// The weather cycle counters and flags (Bukkit `World#hasStorm` and friends).
    fn weather(&self) -> WeatherState;
    /// Replaces them. The viewers are told as the rain and thunder levels fade.
    fn set_weather_state(&mut self, weather: WeatherState);
    /// Block state at `pos`, loading or generating the chunk if necessary.
    /// Positions outside the world's height are air.
    fn block(&mut self, pos: BlockPos) -> BlockState;
    /// Sets the block and shows the change to every player viewing that chunk. Returns `true`
    /// exactly when the position is inside the world's height and `state` is a valid block
    /// state id (below `composter_data::blocks::STATE_COUNT`); the block is then in that state
    /// afterwards, also when it already was. Returns `false` and changes nothing otherwise.
    /// A container at `pos` is removed (its items are lost) unless the new block is the same
    /// kind of container.
    fn set_block(&mut self, pos: BlockPos, state: BlockState) -> bool;
    /// Y of the highest block that is not air in the column, loading or generating the chunk
    /// if necessary; `None` for an empty column.
    fn highest_block_y(&mut self, x: i32, z: i32) -> Option<i32>;
    /// Plays a sound for every player near `position` (see `ViewUpdate::Sound`).
    fn play_sound(&mut self, position: Position, sound: &str, volume: f32, pitch: f32);

    /// With no recipient this uses the ordinary world sound range.
    fn play_sound_with_options(
        &mut self,
        recipient: Option<Uuid>,
        position: Position,
        sound: &str,
        volume: f32,
        pitch: f32,
        _options: SoundOptions,
    ) -> bool {
        if let Some(player) = recipient {
            self.play_sound_to(player, position, sound, volume, pitch)
        } else {
            self.play_sound(position, sound, volume, pitch);
            true
        }
    }
    /// `(block light, sky light)` at `pos`, each 0..=15, loading or generating the chunk if
    /// necessary. Outside the world's height the sky is 15 above and 0 below.
    fn light_at(&mut self, pos: BlockPos) -> (u8, u8) {
        let _ = pos;
        (0, 0)
    }
    /// Biome identifier at `pos` (for example `minecraft:plains`); `None` outside the world.
    fn biome_at(&mut self, pos: BlockPos) -> Option<String> {
        let _ = pos;
        None
    }
    /// Redstone power the block next to `pos` in direction `face` delivers to `pos`
    /// (`Level.getSignal`), 0..=15.
    fn power_from(&mut self, pos: BlockPos, face: Face) -> u8 {
        let _ = (pos, face);
        0
    }
    /// What the loot table of the block at `pos` yields when it is broken with `tool` (`None`:
    /// bare hand; silk touch and fortune count), without changing anything and without
    /// regard to whether the tool is the right one. Empty for air and for blocks without a
    /// loot table.
    fn block_drops(&mut self, pos: BlockPos, tool: Option<&ItemStack>) -> Vec<ItemStack> {
        let _ = (pos, tool);
        Vec::new()
    }
    /// Breaks the block at `pos` like a player would (the other half of a door, popped
    /// neighbours, a container's items) and drops its loot (`drop_loot` false drops nothing):
    /// with `tool` `None` always, otherwise only when it is the right tool for the block.
    /// Fires no events. `false` when the position holds air
    /// or the block cannot be changed.
    fn break_block_naturally(
        &mut self,
        pos: BlockPos,
        tool: Option<&ItemStack>,
        drop_loot: bool,
    ) -> bool {
        let _ = (pos, tool, drop_loot);
        false
    }
    /// Sets the game mode players get when they join (not the mode of players already online).
    fn set_default_game_mode(&mut self, game_mode: GameMode) {
        let _ = game_mode;
    }
    /// The static server settings.
    fn server_settings(&self) -> ServerSettings {
        ServerSettings {
            max_view_distance: 10,
            simulation_distance: 10,
            default_game_mode: GameMode::Survival,
        }
    }

    // ---- entities ----
    /// Every entity that is not a player.
    fn entities(&self) -> Vec<EntitySnapshot>;
    fn entity(&self, entity_id: i32) -> Option<EntitySnapshot>;
    /// Creates an item entity; returns its entity id. `None` if `stack` is not a valid stack.
    fn spawn_item(
        &mut self,
        position: Position,
        stack: ItemStack,
        velocity: Velocity,
    ) -> Option<i32>;
    fn remove_entity(&mut self, entity_id: i32) -> bool;
    fn teleport_entity(&mut self, entity_id: i32, position: Position) -> bool;
    fn set_entity_velocity(&mut self, entity_id: i32, velocity: Velocity) -> bool;
    /// Replaces the stack of an item entity.
    fn set_entity_item(&mut self, entity_id: i32, stack: ItemStack) -> bool;
    /// Pickup delay, lifetime and the other settable fields of an item entity; `None` for an
    /// entity that is not an item or does not exist.
    fn item_state(&self, entity_id: i32) -> Option<ItemState> {
        let _ = entity_id;
        None
    }
    /// Replaces the fields of [`ItemState`] of an item entity (`ticks` and `age` are set as given).
    fn set_item_state(&mut self, entity_id: i32, state: ItemState) -> bool {
        let _ = (entity_id, state);
        false
    }

    // ---- players ----
    fn online_players(&self) -> Vec<PlayerSnapshot>;
    fn player(&self, uuid: Uuid) -> Option<PlayerSnapshot>;
    fn send_message(&mut self, player: Uuid, text: &str) -> bool;
    fn broadcast_message(&mut self, text: &str);
    fn send_action_bar(&mut self, player: Uuid, text: &str) -> bool;
    /// Times in ticks.
    fn send_title(
        &mut self,
        player: Uuid,
        title: &str,
        subtitle: &str,
        fade_in: u32,
        stay: u32,
        fade_out: u32,
    ) -> bool;
    /// Plays a sound for this player only.
    fn play_sound_to(
        &mut self,
        player: Uuid,
        position: Position,
        sound: &str,
        volume: f32,
        pitch: f32,
    ) -> bool;
    fn kick(&mut self, player: Uuid, reason: &str) -> bool;
    fn teleport(&mut self, player: Uuid, position: Position, rotation: Rotation) -> bool;
    /// The dimension the player is in.
    fn player_dimension(&self, _player: Uuid) -> Option<Dimension> {
        None
    }
    /// Moves the player to `position` of `dimension` (a normal teleport when it is already
    /// there). The client changes dimension without the portal rules. A core that only has
    /// the overworld teleports within it and refuses the other dimensions.
    fn teleport_dimension(
        &mut self,
        player: Uuid,
        dimension: Dimension,
        position: Position,
        rotation: Rotation,
    ) -> bool {
        dimension == Dimension::Overworld && self.teleport(player, position, rotation)
    }
    /// [`CoreApi::block`] in another dimension.
    fn block_in(&mut self, dimension: Dimension, pos: BlockPos) -> BlockState {
        let _ = dimension;
        self.block(pos)
    }
    /// [`CoreApi::set_block`] in another dimension.
    fn set_block_in(&mut self, dimension: Dimension, pos: BlockPos, state: BlockState) -> bool {
        let _ = dimension;
        self.set_block(pos, state)
    }
    /// Makes `dimension` the one the world calls ([`CoreApi::highest_block_y`],
    /// [`CoreApi::entities`], [`CoreApi::spawn_item`], the world spawn, the time...) work on and
    /// returns the one that was active before, so the caller can switch back. A core that only
    /// has the overworld returns `None` and changes nothing.
    fn enter_dimension(&mut self, dimension: Dimension) -> Option<Dimension> {
        let _ = dimension;
        None
    }
    /// `Server.createWorld`: opens or creates the world of `spec` (an already loaded one of the
    /// same key is returned). Fails when the core cannot create worlds.
    fn create_world(&mut self, spec: crate::worlds::WorldSpec) -> Result<Dimension, String> {
        let _ = spec;
        Err("this core cannot create worlds".to_owned())
    }
    /// `Server.unloadWorld`: false for the vanilla dimensions, unknown worlds and worlds with
    /// players in them.
    fn unload_world(&mut self, dimension: Dimension, save: bool) -> bool {
        let _ = (dimension, save);
        false
    }
    /// The loaded worlds: the three vanilla dimensions, then the created ones.
    fn worlds(&self) -> Vec<crate::worlds::WorldInfo> {
        Vec::new()
    }
    /// The player's respawn point: dimension, block, and whether it was forced (`/spawnpoint`).
    fn respawn_point(&self, player: Uuid) -> Option<(Dimension, BlockPos, bool)> {
        let _ = player;
        None
    }
    /// Sets (or with `None` forgets) the player's respawn point; fires
    /// [`Event::PlayerSpawnChange`]. `false` when the player is offline or an extension
    /// cancelled it.
    fn set_respawn_point(
        &mut self,
        player: Uuid,
        point: Option<(Dimension, BlockPos)>,
        forced: bool,
    ) -> bool {
        let _ = (player, point, forced);
        false
    }
    /// The world border of `dimension`.
    fn world_border(&self, dimension: Dimension) -> BorderInfo {
        let _ = dimension;
        BorderInfo::default()
    }
    /// Moves the border of `dimension` to `size` blocks over `ticks` (0: at once). `false` for a
    /// size outside `1..=59999968`.
    fn set_world_border_size(&mut self, dimension: Dimension, size: f64, ticks: i64) -> bool {
        let _ = (dimension, size, ticks);
        false
    }
    fn set_world_border_center(&mut self, dimension: Dimension, x: f64, z: f64) -> bool {
        let _ = (dimension, x, z);
        false
    }
    /// Damage per block outside the border and the damage buffer in blocks (both `>= 0`).
    fn set_world_border_damage(
        &mut self,
        dimension: Dimension,
        per_block: f64,
        buffer: f64,
    ) -> bool {
        let _ = (dimension, per_block, buffer);
        false
    }
    /// Warning distance in blocks and time in ticks (both `>= 0`).
    fn set_world_border_warning(&mut self, dimension: Dimension, blocks: i32, ticks: i32) -> bool {
        let _ = (dimension, blocks, ticks);
        false
    }
    /// Pushes the player (knockback). Blocks per tick.
    fn set_velocity(&mut self, player: Uuid, velocity: Velocity) -> bool;
    fn set_game_mode(&mut self, player: Uuid, game_mode: GameMode) -> bool;
    /// Sets the health (clamped to `0.0..=MAX_HEALTH`); 0 kills the player.
    fn set_health(&mut self, player: Uuid, health: f32) -> bool;
    /// Damages the player as [`DamageCause::Custom`], ignoring armor and invulnerability time.
    fn damage(&mut self, player: Uuid, amount: f32) -> bool;
    fn set_food(&mut self, player: Uuid, food: u8, saturation: f32) -> bool;
    /// The player's experience: `(level, bar progress in 0..1, total points)`.
    fn experience(&self, player: Uuid) -> Option<(i32, f32, i32)>;
    /// Sets level, bar progress and total points. Fires [`Event::PlayerLevelChange`] when the
    /// level changes.
    fn set_experience(&mut self, player: Uuid, level: i32, progress: f32, total: i32) -> bool;
    /// `Player.giveExp`: gives (or takes) points through [`Event::PlayerExpChange`].
    fn give_experience(&mut self, player: Uuid, amount: i32) -> bool;
    /// `Player.giveExpLevels`.
    fn give_experience_levels(&mut self, player: Uuid, amount: i32) -> bool;
    /// Name shown in the player list instead of the profile name (`None` resets it).
    fn set_player_list_name(&mut self, player: Uuid, name: Option<&str>) -> bool;
    fn set_player_list_header_footer(&mut self, player: Uuid, header: &str, footer: &str) -> bool;
    /// The sidebar this player sees (`None` hides it).
    fn set_sidebar(&mut self, player: Uuid, sidebar: Option<Sidebar>) -> bool;

    // ---- inventories ----
    /// All `INVENTORY_SLOTS` slots of the player's inventory.
    fn inventory(&self, player: Uuid) -> Option<Vec<Option<ItemStack>>>;
    /// The content of any of the player's slots (cursor, inventory, crafting grid, open
    /// container). `None` also for a slot that does not exist right now.
    fn slot(&self, player: Uuid, slot: Slot) -> Option<Option<ItemStack>>;
    /// Sets one of the player's slots. Returns `false` when the slot does not exist right now,
    /// is [`Slot::CraftResult`], or `item` is not a valid stack (unknown item, count 0 or above
    /// the item's maximum stack size).
    fn set_slot(&mut self, player: Uuid, slot: Slot, item: Option<ItemStack>) -> bool;
    /// Adds the stack to the main inventory (merging with existing stacks first, then empty
    /// slots, hotbar first). Returns how many items did not fit; `None` if the player is not
    /// online or the stack is invalid.
    fn give_item(&mut self, player: Uuid, stack: ItemStack) -> Option<u8>;
    fn set_held_slot(&mut self, player: Uuid, slot: u8) -> bool;

    // ---- containers ----
    /// Creates a window-only container of `rows` x 9 slots (`rows` in `1..=6`).
    fn create_container(&mut self, rows: u8, title: &str) -> Option<ContainerId>;
    /// Removes a window-only container, closing it for every viewer. Its items are discarded.
    /// `false` for block containers.
    fn remove_container(&mut self, container: ContainerId) -> bool;
    /// The container of the chest-like block at `pos`, loading or generating the chunk if
    /// necessary. The id stays valid while the block exists and its chunk is loaded.
    fn block_container(&mut self, pos: BlockPos) -> Option<ContainerId>;
    fn container_items(&self, container: ContainerId) -> Option<Vec<Option<ItemStack>>>;
    /// The 27 slots of the player's ender chest (the live copy while its window is open);
    /// `None` when the player is not online.
    fn ender_items(&self, player: Uuid) -> Option<Vec<Option<ItemStack>>> {
        let _ = player;
        None
    }
    /// Sets one slot of the player's ender chest; false for an offline player, a bad slot or
    /// an invalid stack.
    fn set_ender_slot(&mut self, player: Uuid, slot: u8, item: Option<ItemStack>) -> bool {
        let _ = (player, slot, item);
        false
    }
    /// The entity `rider` sits on, by entity id (players included).
    fn vehicle_of(&self, rider: i32) -> Option<i32> {
        let _ = rider;
        None
    }
    /// The entities sitting on `vehicle`, in seat order.
    fn riders_of(&self, vehicle: i32) -> Vec<i32> {
        let _ = vehicle;
        Vec::new()
    }
    /// `Entity.startRiding`; false when the vehicle is full or a party does not exist. Fires
    /// no event (the caller is the extension).
    fn mount_entity(&mut self, rider: i32, vehicle: i32) -> bool {
        let _ = (rider, vehicle);
        false
    }
    /// Takes `rider` off its vehicle; false when it rides nothing.
    fn dismount_entity(&mut self, rider: i32) -> bool {
        let _ = rider;
        false
    }
    /// Every game rule as `(name, serialized value, is boolean, serialized default)`.
    fn game_rules(&self) -> Vec<(String, String, bool, String)> {
        Vec::new()
    }
    /// Sets a game rule from its serialized text; false for an unknown rule or a bad value.
    fn set_game_rule(&mut self, name: &str, value: &str) -> bool {
        let _ = (name, value);
        false
    }
    fn set_container_slot(
        &mut self,
        container: ContainerId,
        slot: u8,
        item: Option<ItemStack>,
    ) -> bool;
    /// Players who have the container open.
    fn container_viewers(&self, container: ContainerId) -> Vec<Uuid>;
    /// Opens the container for the player (closing any window it had open).
    fn open_container(&mut self, player: Uuid, container: ContainerId) -> bool;
    /// Opens a crafting-table window that is not tied to a block.
    fn open_crafting_table(&mut self, player: Uuid) -> bool;
    /// Closes the player's window, if any (cursor and crafting-grid items go back to the
    /// inventory or drop). Fires no event.
    fn close_container(&mut self, player: Uuid) -> bool;
    /// The generic container the player has open, if any.
    fn open_container_of(&self, player: Uuid) -> Option<ContainerId>;
    /// The seed and current offers of an open enchanting table, if this is one.
    fn enchantment_offers(&self, _container: ContainerId) -> Option<(i32, [crate::session::EnchantOption; 3])> { None }
    /// Updates an open enchanting table and notifies its viewers.
    fn set_enchantment_offers(&mut self, _container: ContainerId, _offers: [crate::session::EnchantOption; 3]) -> bool { false }
    /// Current anvil rename text, cost, material count, and maximum cost.
    fn anvil_state(&self, _container: ContainerId) -> Option<(Option<String>, i32, u8, i32)> { None }
    fn set_anvil_state(&mut self, _container: ContainerId, _cost: i32, _count: u8, _maximum: i32) -> bool { false }

    // ---- entities of every kind, player status, effects ----
    /// Every entity that is not a player, mobs and projectiles included.
    fn world_entities(&self) -> Vec<WorldEntity> {
        Vec::new()
    }
    /// Creates a mob of the given entity type key at `position`; returns its entity id. `None`
    /// for an unknown or unspawnable type or an unloaded chunk.
    fn spawn_mob(&mut self, type_name: &str, position: Position) -> Option<i32> {
        let _ = (type_name, position);
        None
    }
    /// Hurts a mob by `amount` as [`DamageCause::Custom`]; `false` when it does not exist.
    fn damage_mob(&mut self, entity_id: i32, amount: f32) -> bool {
        let _ = (entity_id, amount);
        false
    }
    /// The value of the attribute (`max_health`, `movement_speed`, `attack_damage`, `armor`) of a
    /// mob, as its AI and combat use it; `None` for an unknown mob or an attribute it does not model.
    fn mob_attribute(&self, entity_id: i32, attribute: &str) -> Option<f64> {
        let _ = (entity_id, attribute);
        None
    }
    /// Sets that value (a max health also caps the health); `false` when the mob or attribute is
    /// unknown or the value is out of range.
    fn set_mob_attribute(&mut self, entity_id: i32, attribute: &str, value: f64) -> bool {
        let _ = (entity_id, attribute, value);
        false
    }
    /// The effective value of a player attribute (base, modifiers and the mob effects) as the core uses it;
    /// `None` for an unknown player or an attribute players do not have.
    fn player_attribute(&self, uuid: Uuid, attribute: &str) -> Option<f64> {
        let _ = (uuid, attribute);
        None
    }
    /// Places the configured world generation feature `feature` (`minecraft:oak`, ...) at `pos` in the current
    /// dimension through the generator's placement, as `/place feature` does; `false` when the feature is
    /// unknown, the area is not loaded or nothing changed.
    fn place_feature(&mut self, pos: BlockPos, feature: &str, seed: i64) -> bool {
        let _ = (pos, feature, seed);
        false
    }
    /// Operations of the sixth API round that share one string protocol (mob targets, sheep and
    /// golem state, spawner settings, raid changes ...); `None` for an unknown operation or a
    /// failure, an empty list for plain success.
    fn ext_op(&mut self, op: &str, args: &[String]) -> Option<Vec<String>> {
        let _ = (op, args);
        None
    }
    /// [Self::ext_op] with item stacks (merchant offers and the like); None for an unknown operation.
    fn ext_op_items(&mut self, op: &str, args: &[String], items: Vec<Option<ItemStack>>) -> Option<Vec<String>> {
        let _ = (op, args, items);
        None
    }
    /// [Self::ext_op_items] for the operations that answer with item stacks as well as lines (loot rolls,
    /// enchanted items, explorer maps); None for an unknown operation.
    fn ext_op_stacks(&mut self, op: &str, args: &[String], items: Vec<Option<ItemStack>>) -> Option<(Vec<String>, Vec<Option<ItemStack>>)> {
        let _ = (op, args, items);
        None
    }
    /// The ticks between the saturated regeneration, the unsaturated regeneration and the starvation steps
    /// of a player (vanilla 10, 80, 80); `None` for an unknown player.
    fn player_hunger_rates(&self, uuid: Uuid) -> Option<[u32; 3]> {
        let _ = uuid;
        None
    }
    /// Sets one of those rates (`which` 0, 1 or 2); `false` for an unknown player, a bad `which` or `ticks == 0`.
    fn set_player_hunger_rate(&mut self, uuid: Uuid, which: u8, ticks: u32) -> bool {
        let _ = (uuid, which, ticks);
        false
    }
    /// The count of a statistic of an online player: `kind` is the stat type (`custom`, `mined`, `crafted`,
    /// `used`, `broken`, `picked_up`, `dropped`, `killed`, `killed_by`), `key` the stat in its registry.
    /// `None` for an unknown player or stat.
    fn player_statistic(&self, uuid: Uuid, kind: &str, key: &str) -> Option<i32> {
        let _ = (uuid, kind, key);
        None
    }
    /// Sets that count (`>= 0`); the scoreboard objectives that follow the stat and the client's statistics
    /// screen follow. `false` for an unknown player or stat.
    fn set_player_statistic(&mut self, uuid: Uuid, kind: &str, key: &str, value: i32) -> bool {
        let _ = (uuid, kind, key, value);
        false
    }
    /// The base value of a player attribute.
    fn player_attribute_base(&self, uuid: Uuid, attribute: &str) -> Option<f64> {
        let _ = (uuid, attribute);
        None
    }
    /// Sets the base value (clamped to the attribute's range) and tells the client.
    fn set_player_attribute_base(&mut self, uuid: Uuid, attribute: &str, value: f64) -> bool {
        let _ = (uuid, attribute, value);
        false
    }
    /// The modifiers set on a player attribute: `(id, amount, operation)` with operation 0 add value,
    /// 1 add multiplied base, 2 add multiplied total.
    fn player_attribute_modifiers(&self, uuid: Uuid, attribute: &str) -> Vec<(String, f64, u8)> {
        let _ = (uuid, attribute);
        Vec::new()
    }
    /// Adds a modifier; `false` for an unknown player or attribute, a bad operation or a duplicate id.
    fn add_player_attribute_modifier(
        &mut self,
        uuid: Uuid,
        attribute: &str,
        id: &str,
        amount: f64,
        operation: u8,
    ) -> bool {
        let _ = (uuid, attribute, id, amount, operation);
        false
    }
    /// Removes the modifier with that id; `false` when there is none.
    fn remove_player_attribute_modifier(&mut self, uuid: Uuid, attribute: &str, id: &str) -> bool {
        let _ = (uuid, attribute, id);
        false
    }
    /// Sets the biome of the 4x4x4 cell holding `pos` in the current dimension and sends the
    /// chunk again to the players who have it. `false` for an unknown biome or unloaded chunk.
    fn set_biome(&mut self, pos: BlockPos, biome: &str) -> bool {
        let _ = (pos, biome);
        false
    }
    /// Creates a falling block of `state` at exactly `position`; returns its entity id.
    fn spawn_falling_block(&mut self, position: Position, state: BlockState) -> Option<i32> {
        let _ = (position, state);
        None
    }
    /// Shoots an arrow (`spectral` for a spectral arrow) without a shooter from `position` along
    /// `direction` with `speed` and `spread` (vanilla uncertainty); returns its entity id.
    fn spawn_arrow(
        &mut self,
        position: Position,
        direction: [f64; 3],
        speed: f32,
        spread: f32,
        spectral: bool,
    ) -> Option<i32> {
        let _ = (position, direction, speed, spread, spectral);
        None
    }
    /// Creates a lightning bolt (damage, fire) at `position`; returns its entity id.
    fn strike_lightning(&mut self, position: Position) -> Option<i32> {
        let _ = position;
        None
    }
    /// Runs an explosion of `power` at `position`; `break_blocks` destroys blocks (with decay).
    /// Fires no events.
    fn create_explosion(
        &mut self,
        position: Position,
        power: f32,
        fire: bool,
        break_blocks: bool,
    ) -> bool {
        let _ = (position, power, fire, break_blocks);
        false
    }
    /// Fire, fall distance, air and the other player state.
    fn player_status(&self, player: Uuid) -> Option<PlayerStatus> {
        let _ = player;
        None
    }
    fn set_player_status(&mut self, player: Uuid, change: StatusChange) -> bool {
        let _ = (player, change);
        false
    }
    /// The mob effects of a player or of another living entity.
    fn effects(&self, entity: EntityRef) -> Option<Vec<EffectInfo>> {
        let _ = entity;
        None
    }
    /// Adds an effect (merging like vanilla); `true` when the entity's effects changed.
    fn add_effect(&mut self, entity: EntityRef, effect: EffectInfo) -> bool {
        let _ = (entity, effect);
        false
    }
    fn remove_effect(&mut self, entity: EntityRef, effect: u8) -> bool {
        let _ = (entity, effect);
        false
    }
    /// Shows `player` another block state at `pos` (it is not stored; the next real change or
    /// chunk resend overwrites it).
    fn send_block_change(&mut self, player: Uuid, pos: BlockPos, state: BlockState) -> bool {
        let _ = (player, pos, state);
        false
    }
    /// Chunk coordinates of every loaded chunk of the current dimension.
    fn loaded_chunks(&self) -> Vec<(i32, i32)> {
        Vec::new()
    }
    /// Sends one view update (a transfer, a boss bar change, the sign editor, a block crack
    /// overlay, an equipment change ...) to this player's client only. False when the player is
    /// not online.
    fn send_view(&mut self, player: Uuid, update: ViewUpdate) -> bool {
        let _ = (player, update);
        false
    }
    /// Sends one view update about the entity `entity_id` to every player that currently sees
    /// it, and to the entity itself when it is a player (a swing, a hurt or death animation).
    /// False when no such entity exists.
    fn broadcast_entity_view(&mut self, entity_id: i32, update: ViewUpdate) -> bool {
        let _ = (entity_id, update);
        false
    }
    /// The vanilla recipes (`minecraft:name`) the player has unlocked, sorted; `None` when the
    /// player is not online.
    fn recipe_book(&self, player: Uuid) -> Option<Vec<String>> {
        let _ = player;
        None
    }
    /// Unlocks (`unlock`) or removes the named vanilla recipes; names the core does not know are
    /// ignored. Returns how many recipes changed, `None` when the player is not online.
    fn unlock_recipes(&mut self, player: Uuid, names: &[String], unlock: bool) -> Option<usize> {
        let _ = (player, names, unlock);
        None
    }
    /// Every advancement of the data pack (`minecraft:story/mine_stone`), sorted.
    fn advancement_ids(&self) -> Vec<String> {
        Vec::new()
    }
    /// The definition of one advancement (the id may omit the namespace); `None` when unknown.
    fn advancement_info(&self, id: &str) -> Option<AdvancementInfo> {
        let _ = id;
        None
    }
    /// The criteria the player has obtained of the advancement, with the time (epoch
    /// milliseconds); `None` when the player is offline or the advancement unknown.
    fn advancement_progress(&self, player: Uuid, id: &str) -> Option<Vec<(String, i64)>> {
        let _ = (player, id);
        None
    }
    /// Obtains (`award`) or takes back one criterion; completing an advancement grants its
    /// rewards and fires [`Event::AdvancementDone`] only when the extension is not running (it
    /// is, here, so no event fires). `None` when the player is offline or the advancement or the
    /// criterion is unknown, else whether anything changed.
    fn change_criterion(&mut self, player: Uuid, id: &str, criterion: &str, award: bool) -> Option<bool> {
        let _ = (player, id, criterion, award);
        None
    }
}

/// The definition of an advancement.
#[derive(Debug, Clone, PartialEq)]
pub struct AdvancementInfo {
    pub parent: Option<String>,
    pub criteria: Vec<String>,
    /// Groups of criteria of which one each must be obtained.
    pub requirements: Vec<Vec<String>>,
    pub display: Option<AdvancementDisplayInfo>,
}

/// The display part of an advancement.
#[derive(Debug, Clone, PartialEq)]
pub struct AdvancementDisplayInfo {
    pub title: String,
    pub description: String,
    /// `task`, `goal` or `challenge`.
    pub frame: String,
    pub icon: String,
    pub hidden: bool,
    pub show_toast: bool,
    pub announce_to_chat: bool,
    pub x: f32,
    pub y: f32,
}

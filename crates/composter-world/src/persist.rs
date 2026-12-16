//! Contract between the game core and the storage of everything that is not a chunk:
//! per-player data, world data (time, spawn, seed) and the operator list.
//!
//! The core calls the storage from the tick thread (or from a worker it owns); an
//! implementation must be quick or do its own buffering. Errors are logged by the core and
//! never stop the server: a player whose data cannot be read starts fresh, **but then that
//! player's data is not written back** during this session (the unreadable file may still be
//! recoverable), mirroring the rule for unreadable chunks.

use std::collections::BTreeSet;

use uuid::Uuid;

use crate::{GameMode, ItemStack, Position, Rotation, StorageError};

/// Full air supply in ticks (`Entity.getMaxAirSupply`).
pub const MAX_AIR_SUPPLY: i16 = 300;
/// Lowest air supply between ticks. Reaching -20 triggers a drowning hit and resets it to 0.
pub const MIN_AIR_SUPPLY: i16 = -19;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecipeBook {
    pub known: BTreeSet<String>,
    pub highlighted: BTreeSet<String>,
    /// (open, filtering) of the crafting, furnace, blast furnace and smoker books (RecipeBookSettings).
    pub settings: [(bool, bool); 4],
    /// Bedrock-only (left tab, layout) in furnace, blast furnace, smoker order.
    /// The corresponding filter flag is shared with settings[1..=3].
    pub furnace_tabs: [Option<(u8, u8)>; 3],
}

/// Records keyed by path for vanilla or by full id for other namespaces.
pub type AdvancementRecords = std::collections::BTreeMap<String, AdvancementProgress>;

/// One advancement's saved progress (`players/advancements/<uuid>.json`): the criteria obtained with the
/// time they were granted (`yyyy-MM-dd HH:mm:ss Z`) and whether the requirements are met.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdvancementProgress {
    pub criteria: std::collections::BTreeMap<String, String>,
    pub done: bool,
}

/// A player's experience (`Player.experienceLevel`, `experienceProgress`, `totalExperience`,
/// the enchantment seed and the score). Stored as `XpLevel`, `XpP`, `XpTotal`, `XpSeed`, `Score`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Experience {
    pub level: i32,
    /// Progress to the next level, `0.0..1.0`.
    pub progress: f32,
    /// Total points collected, shown by the `experience` scoreboard criterion.
    pub total: i32,
    pub seed: i32,
    pub score: i32,
}

/// What is kept for a player between sessions.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerData {
    /// The dimension the player was in (`Dimension` of the player file).
    pub dimension: crate::Dimension,
    pub position: Position,
    pub rotation: Rotation,
    pub game_mode: GameMode,
    /// Whether flight is active (`abilities.flying` in the player file).
    pub flying: bool,
    pub health: f32,
    /// Remaining air in ticks, which can be negative during drowning.
    pub air_supply: i16,
    /// `Entity.TicksFrozen` (powder snow freezing), `0` when not freezing.
    pub ticks_frozen: i32,
    pub food: u8,
    pub saturation: f32,
    /// Selected hotbar slot.
    pub held_slot: u8,
    /// Non-empty inventory slots as `(slot, stack)`, slot numbers as in
    /// the game core (`0..=8` hotbar, `9..=35` storage, `36..=39` armor: feet, legs, chest,
    /// head, `40` off hand).
    pub inventory: Vec<(u8, ItemStack)>,
    pub recipe_book: RecipeBook,
    /// Bedrock /fog command layers, bottom first: (identifier, user-provided key).
    pub bedrock_fog: Vec<(String, String)>,
    pub experience: Experience,
    /// `active_effects`: the mob effects the player has.
    pub effects: Vec<crate::EffectInstance>,
    /// `respawn` (`ServerPlayer.RespawnConfig`): the bed or respawn anchor (or forced point)
    /// the player returns to after dying.
    pub respawn: Option<RespawnData>,
    /// `Stats.TIME_SINCE_REST` in ticks (the insomnia counter that decides phantom spawns),
    /// stored as `mcs:time_since_rest`.
    pub time_since_rest: u32,
    /// `seenCredits`: the player has watched the end credits (leaving the End the first time
    /// rolls them).
    pub seen_credits: bool,
    /// `EnderItems`: the non-empty slots of the ender chest as `(slot, stack)`, `0..=26`.
    pub ender_items: Vec<(u8, ItemStack)>,
    /// Advancement progress by id without the default namespace; kept in `players/advancements/<uuid>.json`.
    pub advancements: AdvancementRecords,
    /// Statistics by stat type id (`minecraft:mined`), then stat id, as kept in `players/stats/<uuid>.json`.
    pub stats: Statistics,
    /// `warden_spawn_tracker`: the warning level the player's shrieker visits have built up.
    pub warden_spawn_tracker: WardenSpawnTrackerData,
    /// `ShoulderEntityLeft` / `ShoulderEntityRight`: the parrots sitting on the player's shoulders.
    pub shoulder_entities: [Option<crate::EntityRecord>; 2],
    /// `attributes`: the attributes whose base or modifiers differ from the defaults.
    pub attributes: Vec<AttributeRecord>,
}

/// One entry of the player file's `attributes` list: `id`, `base` and the `modifiers` as
/// `(id, amount, operation)` with the operation 0 `add_value`, 1 `add_multiplied_base`,
/// 2 `add_multiplied_total`.
#[derive(Debug, Clone, PartialEq)]
pub struct AttributeRecord {
    pub id: String,
    pub base: f64,
    pub modifiers: Vec<(String, f64, u8)>,
}

/// `WardenSpawnTracker`: `ticks_since_last_warning`, `warning_level` (0 to 4) and `cooldown_ticks`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WardenSpawnTrackerData {
    pub ticks_since_last_warning: i32,
    pub warning_level: i32,
    pub cooldown_ticks: i32,
}

/// A stored respawn point (`respawn` compound: `dimension`, `pos`, `yaw`, `pitch`, `forced`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RespawnData {
    pub dimension: crate::Dimension,
    pub pos: crate::BlockPos,
    pub yaw: f32,
    pub pitch: f32,
    pub forced: bool,
}

/// The world border of one dimension (`data/minecraft/world_border.dat`, `WorldBorder.Settings`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BorderData {
    pub center_x: f64,
    pub center_z: f64,
    pub damage_per_block: f64,
    pub safe_zone: f64,
    pub warning_blocks: i32,
    /// Warning time in ticks.
    pub warning_time: i32,
    pub size: f64,
    /// Ticks the current size change still takes.
    pub lerp_time: i64,
    pub lerp_target: f64,
}

impl Default for BorderData {
    /// `WorldBorder.Settings.DEFAULT`.
    fn default() -> Self {
        Self {
            center_x: 0.0,
            center_z: 0.0,
            damage_per_block: 0.2,
            safe_zone: 5.0,
            warning_blocks: 5,
            warning_time: 300,
            size: f64::from(5.999_997E7_f32),
            lerp_time: 0,
            lerp_target: 0.0,
        }
    }
}

/// Settings for the overworld clock, shared with its disk and network representations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockSettings {
    pub paused: bool,
    pub rate: f32,
    pub partial_tick: f32,
}

impl Default for ClockSettings {
    fn default() -> Self {
        Self {
            paused: false,
            rate: 1.0,
            partial_tick: 0.0,
        }
    }
}

/// World-wide data.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldData {
    pub seed: i64,
    pub spawn: Position,
    pub world_age: u64,
    /// Next FIFO sequence for scheduled block ticks, including ticks in unloaded chunks.
    pub next_tick_order: u64,
    pub time_of_day: u64,
    pub clock: ClockSettings,
    /// Raw level key from Data.spawn.dimension. Preserve keys for unregistered worlds.
    pub spawn_dimension: String,
    pub spawn_rotation: Rotation,
    pub difficulty: crate::Difficulty,
    /// `difficulty_settings.locked`: the options screen cannot change the difficulty.
    pub difficulty_locked: bool,
    /// `difficulty_settings.hardcore`: fixed when the world is created. `None` when the level data has
    /// no such entry (the configured value then applies and is saved).
    pub hardcore: Option<bool>,
    pub weather: WeatherState,
    /// `data/minecraft/ender_dragon_fight.dat`; `None` before the first fight state exists.
    pub end_fight: Option<EndFightData>,
    /// `data/minecraft/game_rules.dat`.
    /// `None` when the file does not exist yet (the configured defaults apply).
    pub game_rules: Option<crate::gamerules::GameRules>,
    /// `data/minecraft/scoreboard.dat`.
    pub scoreboard: Option<crate::scoreboard::Scoreboard>,
    /// `data/minecraft/custom_boss_events.dat`.
    pub bossbars: Option<Vec<crate::scoreboard::CustomBar>>,
    /// `data/minecraft/maps/<id>.dat`: on load every map of the world; on save the maps that
    /// changed since the last save.
    pub maps: Vec<(i32, MapRecord)>,
    /// `data/minecraft/maps/last_id.dat` (`MapIndex`): the highest map id handed out; `None`
    /// when no map was ever created.
    pub map_last_id: Option<i32>,
    /// `data/minecraft/wandering_trader.dat` (`WanderingTraderData`): the spawner's
    /// `(spawn_delay, spawn_chance)`; `None` when the file does not exist yet.
    pub wandering_trader: Option<(i32, i32)>,
    /// `data/minecraft/raids.dat` (`Raids`); `None` when the file does not exist yet.
    pub raids: Option<RaidsData>,
    /// `data/minecraft/scheduled_events.dat` (`TimerQueue`): the `/schedule`d function calls,
    /// by time and order made; `None` when the file does not exist yet.
    pub scheduled_events: Option<Vec<ScheduledEvent>>,
    /// `level.dat` `Data.DataPacks`: which data packs are on, in load order, and which were
    /// switched off. `None` when the file lists no selection yet.
    pub datapacks: Option<DataPackSelection>,
}

/// `WorldDataConfiguration`'s pack selection (`DataPacks.Enabled` / `DataPacks.Disabled`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataPackSelection {
    /// Pack ids (`vanilla`, `file/<name>`) in load order.
    pub enabled: Vec<String>,
    /// Packs that exist but were disabled, so a restart does not enable them again.
    pub disabled: Vec<String>,
}

/// One entry of `scheduled_events.dat` (`TimerQueue.Event.Packed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledEvent {
    /// The game time the event is due (`trigger_time`).
    pub trigger_time: i64,
    /// The event id `/schedule clear` matches (`minecraft:name`, or `#minecraft:name` for a tag).
    pub id: String,
    /// The callback is a function tag (`minecraft:function_tag`), not a function (`minecraft:function`).
    pub tag: bool,
    /// The callback's `id`: the function or the tag.
    pub callback_id: String,
}

/// The saved form of one map (`MapItemSavedData.CODEC`).
#[derive(Debug, Clone, PartialEq)]
pub struct MapRecord {
    /// Dimension key such as `minecraft:overworld`.
    pub dimension: String,
    pub x_center: i32,
    pub z_center: i32,
    /// `0..=4`.
    pub scale: i8,
    /// 128 x 128 packed colours (`MapColor.getPackedId`), row by row.
    pub colors: Vec<u8>,
    pub tracking_position: bool,
    pub unlimited_tracking: bool,
    pub locked: bool,
    /// `banners`: kept verbatim.
    pub banners: Vec<composter_nbt::Tag>,
    /// `frames`: the item frames that show this map.
    pub frames: Vec<MapFrameRecord>,
}

/// One entry of a map's `frames` list (`MapFrame`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapFrameRecord {
    pub pos: [i32; 3],
    pub rotation: i32,
    pub entity_id: i32,
}

/// The saved part of the Ender Dragon fight (`EnderDragonFight.CODEC`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndFightData {
    pub needs_state_scanning: bool,
    pub dragon_killed: bool,
    pub previously_killed: bool,
    /// `DragonRespawnStage` name (`start`, `preparing_to_summon_pillars`, ...).
    pub respawn_stage: Option<String>,
    pub respawn_time: i32,
    pub dragon_uuid: Option<Uuid>,
    pub exit_portal_location: Option<[i32; 3]>,
    /// The gateway indices that have not been opened yet, in order of use (last first).
    pub gateways: Vec<i32>,
    pub respawn_crystals: Vec<Uuid>,
}

impl Default for EndFightData {
    /// `EnderDragonFight.createDefault`.
    fn default() -> Self {
        Self {
            needs_state_scanning: true,
            dragon_killed: false,
            previously_killed: false,
            respawn_stage: None,
            respawn_time: 0,
            dragon_uuid: None,
            exit_portal_location: None,
            gateways: Vec::new(),
            respawn_crystals: Vec::new(),
        }
    }
}

/// The weather cycle counters (vanilla `WeatherData`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WeatherState {
    pub clear_weather_time: i32,
    pub rain_time: i32,
    pub thunder_time: i32,
    pub raining: bool,
    pub thundering: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpEntry {
    pub uuid: Uuid,
    pub name: String,
}

/// The JSON lists next to `ops.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessList {
    /// `banned-players.json`
    Banned,
    /// `banned-ips.json`
    BannedIps,
    /// `whitelist.json`
    Allowed,
}

/// One entry of an [`AccessList`] (`uuid` and `name` for players, `ip` for addresses).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccessEntry {
    pub uuid: Option<Uuid>,
    pub name: Option<String>,
    pub ip: Option<String>,
    pub created: String,
    pub source: String,
    pub expires: String,
    pub reason: String,
}

/// Namespaced stat type, then stat id and count.
pub type Statistics = std::collections::BTreeMap<String, std::collections::BTreeMap<String, i32>>;

pub trait StateStorage: Send {
    /// Offline plugins or vanilla may already have written stats before player NBT exists.
    fn standalone_statistics(&self, _uuid: Uuid) -> Statistics {
        Statistics::new()
    }

    /// Reads a ban or whitelist file; a store without one has no entries.
    fn load_access(&mut self, _list: AccessList) -> Result<Vec<AccessEntry>, StorageError> {
        Ok(Vec::new())
    }
    fn save_access(
        &mut self,
        _list: AccessList,
        _entries: &[AccessEntry],
    ) -> Result<(), StorageError> {
        Ok(())
    }
    fn load_player(&mut self, uuid: Uuid) -> Result<Option<PlayerData>, StorageError>;
    fn save_player(&mut self, uuid: Uuid, data: &PlayerData) -> Result<(), StorageError>;
    fn load_world(&mut self) -> Result<Option<WorldData>, StorageError>;
    fn save_world(&mut self, data: &WorldData) -> Result<(), StorageError>;
    /// Primary level save. Capture the current /defaultgamemode with this snapshot;
    /// None preserves the existing GameType for tools and independently created worlds.
    /// Stores without a level.dat may ignore the extra metadata.
    fn save_world_with_mode(
        &mut self,
        data: &WorldData,
        _mode: Option<GameMode>,
    ) -> Result<(), StorageError> {
        self.save_world(data)
    }
    /// An advancement file may precede the first player NBT save.
    fn standalone_advancements(&self, _uuid: Uuid) -> AdvancementRecords {
        AdvancementRecords::new()
    }
    fn load_ops(&mut self) -> Result<Vec<OpEntry>, StorageError>;
    fn save_ops(&mut self, ops: &[OpEntry]) -> Result<(), StorageError>;
    /// The world border of one dimension; `None` when none was saved.
    fn load_border(&mut self, _dim: crate::Dimension) -> Result<Option<BorderData>, StorageError> {
        Ok(None)
    }
    fn save_border(
        &mut self,
        _dim: crate::Dimension,
        _data: &BorderData,
    ) -> Result<(), StorageError> {
        Ok(())
    }
}

/// Keeps nothing: every player starts fresh and nothing is written.
pub struct NullStateStorage;

impl StateStorage for NullStateStorage {
    fn load_player(&mut self, _uuid: Uuid) -> Result<Option<PlayerData>, StorageError> {
        Ok(None)
    }
    fn save_player(&mut self, _uuid: Uuid, _data: &PlayerData) -> Result<(), StorageError> {
        Ok(())
    }
    fn load_world(&mut self) -> Result<Option<WorldData>, StorageError> {
        Ok(None)
    }
    fn save_world(&mut self, _data: &WorldData) -> Result<(), StorageError> {
        Ok(())
    }
    fn load_ops(&mut self) -> Result<Vec<OpEntry>, StorageError> {
        Ok(Vec::new())
    }
    fn save_ops(&mut self, _ops: &[OpEntry]) -> Result<(), StorageError> {
        Ok(())
    }
}

/// `data/minecraft/raids.dat` (`Raids.CODEC`): the active raids by id and the id counter.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RaidsData {
    pub next_id: i32,
    pub tick: i32,
    pub raids: Vec<(i32, RaidRecord)>,
}

/// One raid as saved (`Raid.MAP_CODEC`). `status` is `ongoing`, `victory`, `loss` or `stopped`.
#[derive(Debug, Clone, PartialEq)]
pub struct RaidRecord {
    pub started: bool,
    pub active: bool,
    pub ticks_active: i64,
    pub raid_omen_level: i32,
    pub groups_spawned: i32,
    pub cooldown_ticks: i32,
    pub post_raid_ticks: i32,
    pub total_health: f32,
    pub group_count: i32,
    pub status: String,
    pub center: [i32; 3],
    pub heroes: Vec<Uuid>,
}

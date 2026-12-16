//! Trial spawners (`TrialSpawnerBlock`, `TrialSpawnerBlockEntity`, `TrialSpawner`,
//! `TrialSpawnerState`, `TrialSpawnerStateData`, `TrialSpawnerConfig`).
//!
//! The block carries `trial_spawner_state` (the state machine below) and `ominous`. The block
//! entity holds the fight: the detected players, the mobs it spawned, the cooldown, the next spawn
//! and the configs, which are either identifiers of the `trial_spawner` registry (embedded from the
//! data pack) or inline compounds.
//!
//! * `inactive`: waits until the next spawn data names an entity (a spawn egg or a config with spawn
//!   potentials), then `waiting_for_players`.
//! * `waiting_for_players`: with `spawner_blocks_work` and mob spawning on (not peaceful) it scans
//!   for players every 20 ticks (staggered by the block position): within `required_player_range`
//!   (14), no creative or spectator players, in line of sight. A player with Bad Omen is turned
//!   into Trial Omen (18000 ticks per level) and the spawner becomes ominous; one with Trial Omen
//!   makes it ominous.
//! * `active`: spawns a mob once `next_mob_spawns_at` has come and fewer than
//!   `simultaneous_mobs + added * (players - 1)` live, up to `total_mobs + added * (players - 1)`
//!   (rounded down); an ominous spawner also drops items from `items_to_drop_when_ominous` above
//!   players and mobs every 160 ticks. When all spawned and dead: cooldown starts.
//! * `waiting_for_reward_ejection` (40 ticks), `ejecting_reward` (a loot table roll every 30 ticks
//!   for every detected player), `cooldown` (`target_cooldown_length`, 36000 by default; new
//!   players restart the fight, the end clears the ominous state).
//!
//! Level events 3011 to 3021 and the sounds make the client draw its particles. Not modelled: projectile
//! items of the `OminousItemSpawner` entity (see `specials.rs`) drop as items, `finalizeSpawn` and the spawn obstruction check of mobs; the
//! line of sight uses collision shapes where vanilla uses visual shapes.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use composter_data::entities;
use composter_nbt::{Compound, Tag};
use composter_world::gamerules::Rule;
use composter_world::{BlockEntity, BlockPos, BlockState, Difficulty, TrialSpawner};
use serde_json::Value;
use uuid::Uuid;

use super::effects::{Target, ids};
use super::fluids::{property, with_property};
use super::phys::ray_box;
use super::Game;
use composter_data::items::EquipSlot;

use crate::session::{GameMode, ItemStack, Position, Velocity};

pub(super) const TRIAL_SPAWNER: &str = "minecraft:trial_spawner";

/// `BlockPos.containing`.
trait Containing {
    fn block(&self) -> BlockPos;
}

impl Containing for Position {
    fn block(&self) -> BlockPos {
        BlockPos::new(self.x.floor() as i32, self.y.floor() as i32, self.z.floor() as i32)
    }
}

/// `TrialSpawner.DETECT_PLAYER_SPAWN_BUFFER`.
const DETECT_PLAYER_SPAWN_BUFFER: i64 = 40;
/// `TrialSpawner.MAX_MOB_TRACKING_DISTANCE`, squared.
const MAX_MOB_TRACKING_DISTANCE_SQR: i64 = 47 * 47;
/// `TrialSpawnerStateData.DELAY_BETWEEN_PLAYER_SCANS`.
const DELAY_BETWEEN_PLAYER_SCANS: i64 = 20;
/// `TrialSpawnerStateData.TRIAL_OMEN_PER_BAD_OMEN_LEVEL`.
const TRIAL_OMEN_PER_BAD_OMEN_LEVEL: i32 = 18000;
/// `TrialSpawnerState.DELAY_BEFORE_EJECT_AFTER_KILLING_LAST_MOB`.
const DELAY_BEFORE_EJECT: i64 = 40;
/// `TrialSpawnerState.TIME_BETWEEN_EACH_EJECTION` (`Mth.floor(30.0F)`).
const TIME_BETWEEN_EACH_EJECTION: i64 = 30;
/// `TrialSpawnerConfig.ticksBetweenItemSpawners`.
const TICKS_BETWEEN_ITEM_SPAWNERS: i64 = 160;

const DEFAULT_KEY_TABLE: &str = "minecraft:spawners/trial_chamber/key";
const DEFAULT_CONSUMABLES_TABLE: &str = "minecraft:spawners/trial_chamber/consumables";
const DEFAULT_OMINOUS_ITEMS_TABLE: &str =
    "minecraft:spawners/trial_chamber/items_to_drop_when_ominous";

/// `TrialSpawnerState`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TrialState {
    Inactive,
    WaitingForPlayers,
    Active,
    WaitingForRewardEjection,
    EjectingReward,
    Cooldown,
}

impl TrialState {
    pub(super) const ALL: [TrialState; 6] = [
        TrialState::Inactive,
        TrialState::WaitingForPlayers,
        TrialState::Active,
        TrialState::WaitingForRewardEjection,
        TrialState::EjectingReward,
        TrialState::Cooldown,
    ];

    /// `getSerializedName`, the value of `trial_spawner_state`.
    pub(super) fn name(self) -> &'static str {
        match self {
            TrialState::Inactive => "inactive",
            TrialState::WaitingForPlayers => "waiting_for_players",
            TrialState::Active => "active",
            TrialState::WaitingForRewardEjection => "waiting_for_reward_ejection",
            TrialState::EjectingReward => "ejecting_reward",
            TrialState::Cooldown => "cooldown",
        }
    }

    pub(super) fn from_name(name: &str) -> Option<TrialState> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }

    /// `TrialSpawnerState.lightLevel` (the block's luminance, from the block state).
    #[cfg(test)]
    pub(super) fn light_level(self) -> u8 {
        match self {
            TrialState::Inactive | TrialState::Cooldown => 0,
            TrialState::WaitingForPlayers => 4,
            _ => 8,
        }
    }
}

/// A `TrialSpawnerConfig`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Config {
    pub spawn_range: i32,
    pub total_mobs: f32,
    pub simultaneous_mobs: f32,
    pub total_mobs_added_per_player: f32,
    pub simultaneous_mobs_added_per_player: f32,
    pub ticks_between_spawn: i64,
    /// `spawn_potentials`: weight and `SpawnData` (`entity`, `custom_spawn_rules`, `equipment`).
    pub spawn_potentials: Vec<(i32, Compound)>,
    /// `loot_tables_to_eject`.
    pub loot_tables_to_eject: Vec<(i32, String)>,
    pub items_to_drop_when_ominous: String,
}

impl Default for Config {
    /// `TrialSpawnerConfig.DEFAULT`.
    fn default() -> Self {
        Self {
            spawn_range: 4,
            total_mobs: 6.0,
            simultaneous_mobs: 2.0,
            total_mobs_added_per_player: 2.0,
            simultaneous_mobs_added_per_player: 1.0,
            ticks_between_spawn: 40,
            spawn_potentials: Vec::new(),
            loot_tables_to_eject: vec![
                (1, DEFAULT_CONSUMABLES_TABLE.to_owned()),
                (1, DEFAULT_KEY_TABLE.to_owned()),
            ],
            items_to_drop_when_ominous: DEFAULT_OMINOUS_ITEMS_TABLE.to_owned(),
        }
    }
}

fn json_f32(value: Option<&Value>, default: f32) -> f32 {
    value
        .and_then(Value::as_f64)
        .filter(|v| *v >= 0.0)
        .map_or(default, |v| v as f32)
}

/// A key as a loot table identifier with its namespace.
fn namespaced(id: &str) -> String {
    if id.contains(':') { id.to_owned() } else { format!("minecraft:{id}") }
}

impl Config {
    /// `TrialSpawnerConfig.DIRECT_CODEC`.
    pub(super) fn from_json(value: &Value) -> Config {
        let d = Config::default();
        let mut config = Config {
            spawn_range: value
                .get("spawn_range")
                .and_then(Value::as_i64)
                .filter(|v| (1..=128).contains(v))
                .map_or(d.spawn_range, |v| v as i32),
            total_mobs: json_f32(value.get("total_mobs"), d.total_mobs),
            simultaneous_mobs: json_f32(value.get("simultaneous_mobs"), d.simultaneous_mobs),
            total_mobs_added_per_player: json_f32(
                value.get("total_mobs_added_per_player"),
                d.total_mobs_added_per_player,
            ),
            simultaneous_mobs_added_per_player: json_f32(
                value.get("simultaneous_mobs_added_per_player"),
                d.simultaneous_mobs_added_per_player,
            ),
            ticks_between_spawn: value
                .get("ticks_between_spawn")
                .and_then(Value::as_i64)
                .filter(|v| *v >= 0)
                .map_or(d.ticks_between_spawn, |v| v.min(i64::from(i32::MAX))),
            spawn_potentials: Vec::new(),
            loot_tables_to_eject: d.loot_tables_to_eject,
            items_to_drop_when_ominous: value
                .get("items_to_drop_when_ominous")
                .and_then(Value::as_str)
                .map_or(d.items_to_drop_when_ominous, namespaced),
        };
        if let Some(Value::Array(list)) = value.get("spawn_potentials") {
            for entry in list {
                let weight = entry.get("weight").and_then(Value::as_i64).unwrap_or(1);
                if let Some(Tag::Compound(data)) = entry
                    .get("data")
                    .map(super::loot_items::json_to_tag)
                    .filter(|t| matches!(t, Tag::Compound(_)))
                    && weight > 0
                {
                    config.spawn_potentials.push((weight.min(i64::from(i32::MAX)) as i32, data));
                }
            }
        }
        if let Some(Value::Array(list)) = value.get("loot_tables_to_eject") {
            config.loot_tables_to_eject = list
                .iter()
                .filter_map(|entry| {
                    let weight = entry.get("weight").and_then(Value::as_i64).unwrap_or(1);
                    let table = entry.get("data").and_then(Value::as_str)?;
                    (weight > 0).then(|| (weight.min(i64::from(i32::MAX)) as i32, namespaced(table)))
                })
                .collect();
        }
        config
    }

    /// The config as a full inline compound (what a block entity stores in `normal_config` / `ominous_config`).
    pub(super) fn to_tag(&self) -> Compound {
        let weighted = |weight: i32, data: Tag| Tag::Compound(Compound::new().with("weight", Tag::Int(weight)).with("data", data));
        Compound::new()
            .with("spawn_range", Tag::Int(self.spawn_range))
            .with("total_mobs", Tag::Float(self.total_mobs))
            .with("simultaneous_mobs", Tag::Float(self.simultaneous_mobs))
            .with("total_mobs_added_per_player", Tag::Float(self.total_mobs_added_per_player))
            .with("simultaneous_mobs_added_per_player", Tag::Float(self.simultaneous_mobs_added_per_player))
            .with("ticks_between_spawn", Tag::Int(self.ticks_between_spawn.clamp(0, i64::from(i32::MAX)) as i32))
            .with(
                "spawn_potentials",
                Tag::List(self.spawn_potentials.iter().map(|(w, d)| weighted(*w, Tag::Compound(d.clone()))).collect()),
            )
            .with(
                "loot_tables_to_eject",
                Tag::List(self.loot_tables_to_eject.iter().map(|(w, t)| weighted(*w, Tag::String(t.clone()))).collect()),
            )
            .with("items_to_drop_when_ominous", Tag::String(self.items_to_drop_when_ominous.clone()))
    }

    /// `calculateTargetTotalMobs`.
    pub(super) fn target_total_mobs(&self, additional_players: i32) -> i32 {
        (self.total_mobs + self.total_mobs_added_per_player * additional_players as f32).floor()
            as i32
    }

    /// `calculateTargetSimultaneousMobs`.
    pub(super) fn target_simultaneous_mobs(&self, additional_players: i32) -> i32 {
        (self.simultaneous_mobs + self.simultaneous_mobs_added_per_player * additional_players as f32)
            .floor() as i32
    }
}

/// The registry entries, parsed once.
fn registry_config(id: &str) -> Option<Arc<Config>> {
    static CONFIGS: OnceLock<std::sync::Mutex<HashMap<String, Option<Arc<Config>>>>> = OnceLock::new();
    let mut map = CONFIGS.get_or_init(Default::default).lock().ok()?;
    map.entry(id.to_owned())
        .or_insert_with(|| composter_data::datapack::trial_spawner_config(id).map(|v| Arc::new(Config::from_json(v))))
        .clone()
}

/// The config a `normal_config` / `ominous_config` tag stands for: an identifier of the registry,
/// an inline config, or (absent or unknown) `TrialSpawnerConfig.DEFAULT`.
pub(super) fn resolve_config(tag: Option<&Tag>) -> Arc<Config> {
    match tag {
        Some(Tag::String(id)) => registry_config(id).unwrap_or_default(),
        Some(tag @ Tag::Compound(_)) => Arc::new(Config::from_json(&super::loot_items::tag_to_json(tag))),
        _ => Arc::default(),
    }
}

pub(super) fn uuid_of(target: [i32; 4]) -> Uuid {
    let [a, b, c, d] = target.map(|v| u128::from(v as u32));
    Uuid::from_u128(a << 96 | b << 64 | c << 32 | d)
}

pub(super) fn uuid_array(uuid: Uuid) -> [i32; 4] {
    let n = uuid.as_u128();
    [(n >> 96) as u32 as i32, (n >> 64) as u32 as i32, (n >> 32) as u32 as i32, n as u32 as i32]
}

/// `BlockPos.asLong`.
fn as_long(pos: BlockPos) -> i64 {
    ((i64::from(pos.x) & 0x3FF_FFFF) << 38) | ((i64::from(pos.z) & 0x3FF_FFFF) << 12) | (i64::from(pos.y) & 0xFFF)
}

fn centre(pos: BlockPos) -> [f64; 3] {
    [f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5]
}

/// The id of an entity tag with its namespace (`SpawnData` normalises it).
fn entity_id(entity: &Compound) -> Option<String> {
    entity.get_str("id").filter(|id| !id.is_empty()).map(namespaced)
}

fn spawn_data_entity(data: &Compound) -> Compound {
    match data.get("entity") {
        Some(Tag::Compound(entity)) => entity.clone(),
        _ => Compound::new(),
    }
}

/// `new SpawnData()`.
fn empty_spawn_data() -> Compound {
    Compound::new().with("entity", Tag::Compound(Compound::new()))
}

/// What a state tick has to remember for the end: the block entity update the clients need.
struct Run {
    pos: BlockPos,
    now: i64,
    updated: bool,
}

/// A mob equipment slot name of an item (`Mob.equip`: the `equippable` slot, else the main hand).
fn equipment_slot_name(item: u32) -> &'static str {
    match composter_data::items::equipment_slot(item) {
        Some(EquipSlot::Head) => "head",
        Some(EquipSlot::Chest) => "chest",
        Some(EquipSlot::Legs) => "legs",
        Some(EquipSlot::Feet) => "feet",
        Some(EquipSlot::Offhand) => "offhand",
        Some(EquipSlot::Body) => "body",
        Some(EquipSlot::Saddle) => "saddle",
        _ => "mainhand",
    }
}

impl Game {
    pub(super) fn trial_at(&self, pos: BlockPos) -> Option<&TrialSpawner> {
        match self.chunks.entity(pos)? {
            BlockEntity::TrialSpawner(spawner) => Some(spawner),
            _ => None,
        }
    }

    pub(super) fn trial_mut(&mut self, pos: BlockPos) -> Option<&mut TrialSpawner> {
        match self.chunks.entity_mut(pos)? {
            BlockEntity::TrialSpawner(spawner) => Some(spawner),
            _ => None,
        }
    }

    /// `trial_spawner_state` and `ominous` of the block at `pos`.
    pub(super) fn trial_block(&self, pos: BlockPos) -> Option<(BlockState, TrialState, bool)> {
        let state = self.block_at(pos).filter(|s| composter_data::blocks::name(*s) == Some(TRIAL_SPAWNER))?;
        let kind = property(state, "trial_spawner_state")
            .and_then(TrialState::from_name)
            .unwrap_or(TrialState::Inactive);
        Some((state, kind, property(state, "ominous") == Some("true")))
    }

    fn set_trial_block(&mut self, pos: BlockPos, kind: Option<TrialState>, ominous: Option<bool>) {
        let Some((mut state, _, _)) = self.trial_block(pos) else {
            return;
        };
        if let Some(kind) = kind
            && let Some(next) = with_property(state, "trial_spawner_state", kind.name())
        {
            state = next;
        }
        if let Some(ominous) = ominous
            && let Some(next) = with_property(state, "ominous", if ominous { "true" } else { "false" })
        {
            state = next;
        }
        self.put_block(pos, state);
        // `getUpdatePacket`: the clients learn the spawn data with every state change.
        self.send_block_entity(pos);
    }

    /// `TrialSpawner.activeConfig` of the spawner at `pos`.
    pub(super) fn trial_config(&self, pos: BlockPos, ominous: bool) -> Arc<Config> {
        match self.trial_at(pos) {
            Some(s) => resolve_config(if ominous { s.ominous_config.as_ref() } else { s.normal_config.as_ref() }),
            None => Arc::default(),
        }
    }

    /// `TrialSpawner.canSpawnInLevel`.
    fn trial_can_spawn(&self) -> bool {
        self.rule(Rule::SpawnerBlocksWork)
            && self.world.difficulty != Difficulty::Peaceful
            && self.rule(Rule::SpawnMobs)
    }

    /// Every loaded trial spawner (`TrialSpawnerBlock.getTicker`).
    pub(super) fn tick_trial_spawners(&mut self) {
        let spawners: Vec<BlockPos> = self
            .chunks
            .tickers
            .iter()
            .copied()
            .filter(|pos| self.trial_at(*pos).is_some())
            .collect();
        for pos in spawners {
            if self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            if self.trial_block(pos).is_none() {
                self.chunks.tickers.remove(&pos);
                continue;
            }
            self.trial_tick(pos);
        }
    }

    /// `TrialSpawner.tickServer`.
    fn trial_tick(&mut self, pos: BlockPos) {
        let Some((_, state, ominous)) = self.trial_block(pos) else {
            return;
        };
        let Some(mut data) = self.trial_at(pos).cloned() else {
            return;
        };
        let mut run = Run { pos, now: self.world.age as i64, updated: false };
        let config = self.trial_config(pos, ominous);
        let before = data.current_mobs.len();
        data.current_mobs.retain(|id| !self.trial_mob_untracked(pos, *id));
        if data.current_mobs.len() != before {
            data.next_mob_spawns_at = run.now + config.ticks_between_spawn;
        }
        let next = self.trial_state_tick(&mut run, state, &mut data, &config);
        if let Some(stored) = self.trial_mut(pos) {
            *stored = data;
        }
        if next != state {
            self.set_trial_block(pos, Some(next), None);
        } else if run.updated {
            self.send_block_entity(pos);
        }
    }

    /// `shouldMobBeUntracked`.
    fn trial_mob_untracked(&self, pos: BlockPos, id: [i32; 4]) -> bool {
        let uuid = uuid_of(id);
        let Some(mob) = self.mobs.values().find(|m| m.uuid == uuid) else {
            return true;
        };
        let at = mob.position.block();
        let (dx, dy, dz) = (
            i64::from(at.x) - i64::from(pos.x),
            i64::from(at.y) - i64::from(pos.y),
            i64::from(at.z) - i64::from(pos.z),
        );
        !mob.alive() || dx * dx + dy * dy + dz * dz > MAX_MOB_TRACKING_DISTANCE_SQR
    }

    /// `TrialSpawnerStateData.getOrCreateNextSpawnData`.
    fn trial_next_spawn_data(&mut self, run: &mut Run, data: &mut TrialSpawner, config: &Config) -> Compound {
        if let Some(existing) = &data.spawn_data {
            return existing.clone();
        }
        let selected = if config.spawn_potentials.is_empty() {
            None
        } else {
            self.pick_weighted(&config.spawn_potentials)
        };
        let chosen = selected.unwrap_or_else(empty_spawn_data);
        data.spawn_data = Some(chosen.clone());
        run.updated = true;
        chosen
    }

    /// `WeightedList.getRandom` (one `nextInt(totalWeight)`).
    fn pick_weighted<T: Clone>(&mut self, entries: &[(i32, T)]) -> Option<T> {
        let total: i64 = entries.iter().map(|(w, _)| i64::from((*w).max(0))).sum();
        if total <= 0 {
            return None;
        }
        let mut roll = i64::from(self.rng.below(total.min(i64::from(u32::MAX)) as u32));
        for (weight, value) in entries {
            roll -= i64::from((*weight).max(0));
            if roll < 0 {
                return Some(value.clone());
            }
        }
        None
    }

    /// `TrialSpawnerStateData.hasMobToSpawn`.
    fn trial_has_mob_to_spawn(&mut self, run: &mut Run, data: &mut TrialSpawner, config: &Config) -> bool {
        let next = self.trial_next_spawn_data(run, data, config);
        entity_id(&spawn_data_entity(&next)).is_some() || !config.spawn_potentials.is_empty()
    }

    /// `TrialSpawnerState.tickAndGetNext`.
    fn trial_state_tick(
        &mut self,
        run: &mut Run,
        state: TrialState,
        data: &mut TrialSpawner,
        config: &Config,
    ) -> TrialState {
        let (pos, now) = (run.pos, run.now);
        match state {
            TrialState::Inactive => {
                // `getOrCreateDisplayEntity` for the waiting state: the next spawn names an entity.
                let next = self.trial_next_spawn_data(run, data, config);
                let loads = entity_id(&spawn_data_entity(&next))
                    .is_some_and(|id| entities::id(&id).is_some());
                if loads { TrialState::WaitingForPlayers } else { state }
            }
            TrialState::WaitingForPlayers => {
                if !self.trial_can_spawn() {
                    data.reset_statistics();
                    state
                } else if !self.trial_has_mob_to_spawn(run, data, config) {
                    TrialState::Inactive
                } else {
                    self.trial_detect_players(run, state, data);
                    if data.detected_players.is_empty() { state } else { TrialState::Active }
                }
            }
            TrialState::Active => {
                if !self.trial_can_spawn() {
                    data.reset_statistics();
                    TrialState::WaitingForPlayers
                } else if !self.trial_has_mob_to_spawn(run, data, config) {
                    TrialState::Inactive
                } else {
                    let additional = data.detected_players.len().saturating_sub(1) as i32;
                    self.trial_detect_players(run, state, data);
                    if self.trial_block(pos).is_some_and(|(_, _, ominous)| ominous) {
                        self.trial_ominous_item_spawner(run, data, config);
                    }
                    if data.total_mobs_spawned >= config.target_total_mobs(additional) {
                        if data.current_mobs.is_empty() {
                            data.cooldown_ends_at = now + i64::from(data.target_cooldown_length);
                            data.total_mobs_spawned = 0;
                            data.next_mob_spawns_at = 0;
                            return TrialState::WaitingForRewardEjection;
                        }
                    } else if now >= data.next_mob_spawns_at
                        && (data.current_mobs.len() as i32) < config.target_simultaneous_mobs(additional)
                        && let Some(uuid) = self.trial_spawn_mob(run, data, config)
                    {
                        data.current_mobs.push(uuid_array(uuid));
                        data.total_mobs_spawned += 1;
                        data.next_mob_spawns_at = now + config.ticks_between_spawn;
                        if let Some(entry) = self.pick_weighted(&config.spawn_potentials) {
                            data.spawn_data = Some(entry);
                            run.updated = true;
                        }
                    }
                    state
                }
            }
            TrialState::WaitingForRewardEjection => {
                let started = data.cooldown_ends_at - i64::from(data.target_cooldown_length);
                if now >= started + DELAY_BEFORE_EJECT {
                    self.block_sound(pos, "block.trial_spawner.open_shutter", 1.0, 1.0, None);
                    TrialState::EjectingReward
                } else {
                    state
                }
            }
            TrialState::EjectingReward => {
                let started = data.cooldown_ends_at - i64::from(data.target_cooldown_length);
                if (now - started) % TIME_BETWEEN_EACH_EJECTION != 0 {
                    state
                } else if data.detected_players.is_empty() {
                    self.block_sound(pos, "block.trial_spawner.close_shutter", 1.0, 1.0, None);
                    data.ejecting_loot_table = None;
                    TrialState::Cooldown
                } else {
                    if data.ejecting_loot_table.is_none() {
                        data.ejecting_loot_table = self.pick_weighted(&config.loot_tables_to_eject);
                    }
                    if let Some(table) = data.ejecting_loot_table.clone() {
                        self.trial_eject_reward(pos, &table);
                    }
                    data.detected_players.remove(0);
                    state
                }
            }
            TrialState::Cooldown => {
                self.trial_detect_players(run, state, data);
                if !data.detected_players.is_empty() {
                    data.total_mobs_spawned = 0;
                    data.next_mob_spawns_at = 0;
                    TrialState::Active
                } else if now >= data.cooldown_ends_at {
                    // `removeOminous`, then `reset`.
                    self.set_trial_block(pos, None, Some(false));
                    data.reset();
                    TrialState::WaitingForPlayers
                } else {
                    state
                }
            }
        }
    }

    /// The players `PlayerDetector.NO_CREATIVE_PLAYERS` finds: within `range` blocks (compared on
    /// block coordinates), not creative or spectating, optionally in line of sight.
    pub(super) fn trial_detect(&self, pos: BlockPos, range: i32, line_of_sight: bool) -> Vec<usize> {
        let limit = f64::from(range) * f64::from(range);
        let target = centre(pos);
        self.players
            .iter()
            .enumerate()
            .filter(|(_, p)| p.here && !p.closing)
            .filter(|(_, p)| !matches!(p.game_mode, GameMode::Creative | GameMode::Spectator))
            .filter(|(_, p)| {
                let at = p.position.block();
                let (dx, dy, dz) = (
                    f64::from(at.x) - f64::from(pos.x),
                    f64::from(at.y) - f64::from(pos.y),
                    f64::from(at.z) - f64::from(pos.z),
                );
                dx * dx + dy * dy + dz * dz < limit
            })
            .filter(|(_, p)| {
                !line_of_sight
                    || self.in_line_of_sight(
                        target,
                        [p.position.x, p.position.y + super::mining::eye_height(p.sneaking), p.position.z],
                        pos,
                    )
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// `TrialSpawner.inLineOfSight`: the ray from `from` to the centre of the spawner block first
    /// meets the spawner block itself, or nothing.
    pub(super) fn in_line_of_sight(&self, centre: [f64; 3], from: [f64; 3], spawner: BlockPos) -> bool {
        let movement = [centre[0] - from[0], centre[1] - from[1], centre[2] - from[2]];
        let region = super::phys::Bx {
            min: [from[0].min(centre[0]), from[1].min(centre[1]), from[2].min(centre[2])],
            max: [from[0].max(centre[0]), from[1].max(centre[1]), from[2].max(centre[2])],
        };
        let mut nearest: Option<(f64, BlockPos)> = None;
        self.visit_collision(&region, None, |at, shape| {
            if let Some(t) = ray_box(from, movement, &shape)
                && nearest.is_none_or(|(best, _)| t < best)
            {
                nearest = Some((t, at));
            }
        });
        nearest.is_none_or(|(_, at)| at == spawner)
    }

    /// `TrialSpawnerStateData.tryDetectPlayers`.
    fn trial_detect_players(&mut self, run: &mut Run, state: TrialState, data: &mut TrialSpawner) {
        let (pos, now) = (run.pos, run.now);
        if as_long(pos).wrapping_add(now) % DELAY_BETWEEN_PLAYER_SCANS != 0 {
            return;
        }
        let ominous = self.trial_block(pos).is_some_and(|(_, _, ominous)| ominous);
        if state == TrialState::Cooldown && ominous {
            return;
        }
        let sighted = self.trial_detect(pos, data.required_player_range, true);
        let mut became_ominous = false;
        if !ominous && !sighted.is_empty() {
            // `findPlayerWithOminousEffect`: a Trial Omen player at once, else the last Bad Omen one.
            let mut bad_omen = None;
            let mut found: Option<(usize, bool)> = None;
            for &i in &sighted {
                let effects = &self.players[i].effects;
                if effects.iter().any(|e| e.effect == ids::TRIAL_OMEN) {
                    found = Some((i, true));
                    break;
                }
                if effects.iter().any(|e| e.effect == ids::BAD_OMEN) {
                    bad_omen = Some(i);
                }
            }
            if found.is_none() {
                found = bad_omen.map(|i| (i, false));
            }
            if let Some((i, is_trial)) = found {
                if !is_trial {
                    self.transform_bad_omen_into_trial_omen(i);
                }
                let p = &self.players[i];
                let eye = BlockPos::new(
                    p.position.x.floor() as i32,
                    (p.position.y + super::mining::eye_height(p.sneaking)).floor() as i32,
                    p.position.z.floor() as i32,
                );
                self.send_level_event(3020, eye, 0);
                self.trial_apply_ominous(run, data);
                became_ominous = true;
            }
        }
        if state != TrialState::Cooldown || became_ominous {
            let searching_first = data.detected_players.is_empty();
            let found = if searching_first {
                sighted
            } else {
                self.trial_detect(pos, data.required_player_range, false)
            };
            let before = data.detected_players.len();
            for i in found {
                let id = uuid_array(self.players[i].profile.uuid);
                if !data.detected_players.contains(&id) {
                    data.detected_players.push(id);
                }
            }
            if data.detected_players.len() != before {
                data.next_mob_spawns_at = data.next_mob_spawns_at.max(now + DETECT_PLAYER_SPAWN_BUFFER);
                if !became_ominous {
                    let ominous = self.trial_block(pos).is_some_and(|(_, _, ominous)| ominous);
                    let event = if ominous { 3019 } else { 3013 };
                    self.send_level_event(event, pos, data.detected_players.len() as i32);
                }
            }
        }
    }

    /// `transformBadOmenIntoTrialOmen`.
    fn transform_bad_omen_into_trial_omen(&mut self, i: usize) {
        let Some(amplifier) = self.players[i]
            .effects
            .iter()
            .find(|e| e.effect == ids::BAD_OMEN)
            .map(|e| e.amplifier)
        else {
            return;
        };
        let duration = TRIAL_OMEN_PER_BAD_OMEN_LEVEL.saturating_mul(i32::from(amplifier) + 1);
        self.remove_effect(Target::Player(i), ids::BAD_OMEN);
        self.add_effect(Target::Player(i), composter_world::EffectInstance::new(ids::TRIAL_OMEN, duration, 0));
    }

    /// `TrialSpawner.applyOminous` with `TrialSpawnerStateData.resetAfterBecomingOminous`.
    fn trial_apply_ominous(&mut self, run: &mut Run, data: &mut TrialSpawner) {
        let (pos, now) = (run.pos, run.now);
        self.set_trial_block(pos, None, Some(true));
        self.send_level_event(3020, pos, 1);
        let ominous_config = resolve_config(data.ominous_config.as_ref());
        for id in std::mem::take(&mut data.current_mobs) {
            let uuid = uuid_of(id);
            if let Some(mob_id) = self.mobs.iter().find(|(_, m)| m.uuid == uuid).map(|(k, _)| *k) {
                if let Some(mob) = self.mobs.get(&mob_id) {
                    let at = mob.position.block();
                    self.send_level_event(3012, at, 0);
                }
                self.mobs.remove(&mob_id);
            }
        }
        if !ominous_config.spawn_potentials.is_empty() {
            data.spawn_data = None;
        }
        data.total_mobs_spawned = 0;
        data.next_mob_spawns_at = now + ominous_config.ticks_between_spawn;
        run.updated = true;
        data.cooldown_ends_at = now + TICKS_BETWEEN_ITEM_SPAWNERS;
    }

    /// `TrialSpawner.spawnMob`: the uuid of the mob it put into the world.
    fn trial_spawn_mob(&mut self, run: &mut Run, data: &mut TrialSpawner, config: &Config) -> Option<Uuid> {
        let pos = run.pos;
        let next = self.trial_next_spawn_data(run, data, config);
        let entity = spawn_data_entity(&next);
        let name = entity_id(&entity)?;
        let kind = entities::id(&name).filter(|&k| entities::mob(k).is_some())?;
        let position = match entity.get("Pos") {
            Some(Tag::List(list)) => match list.as_slice() {
                [Tag::Double(x), Tag::Double(y), Tag::Double(z)] => Position { x: *x, y: *y, z: *z },
                _ => return None,
            },
            _ => {
                let range = f64::from(config.spawn_range);
                let x = f64::from(pos.x) + (self.rng.next_f64() - self.rng.next_f64()) * range + 0.5;
                let y = f64::from(pos.y + self.rng.below(3) as i32 - 1);
                let z = f64::from(pos.z) + (self.rng.next_f64() - self.rng.next_f64()) * range + 0.5;
                Position { x, y, z }
            }
        };
        if !self.spawn_unobstructed(kind, position) {
            return None;
        }
        if !self.in_line_of_sight(centre(pos), [position.x, position.y, position.z], pos) {
            return None;
        }
        let at = position.block();
        // `SpawnPlacements.checkSpawnRules` with the trial spawner reason ignores light and floor.
        if self.world.difficulty == Difficulty::Peaceful
            && super::mobs::species::category_of(&name) == Some(composter_data::spawns::Category::Monster)
        {
            return None;
        }
        if let Some(Tag::Compound(rules)) = next.get("custom_spawn_rules") {
            let (sky, block) = self.light_levels(at)?;
            if !super::spawners::in_range(rules, "block_light_limit", block)
                || !super::spawners::in_range(rules, "sky_light_limit", sky)
            {
                return None;
            }
        }
        let id = self.spawn_mob(kind, position)?;
        let yaw = self.rng.next_f32() * 360.0;
        let mob_uuid = {
            let mob = self.mobs.get_mut(&id)?;
            mob.rotation.yaw = yaw;
            mob.rotation.pitch = 0.0;
            // `Mob.setPersistenceRequired`.
            mob.persistence_required = true;
            if matches!(entity.get("IsBaby"), Some(Tag::Byte(1) | Tag::Int(1)))
                && mob.name().ends_with("zombie")
            {
                mob.make_baby_zombie();
            }
            if mob.name() == "minecraft:slime"
                && let Some(size) = entity.get_i32("Size")
            {
                mob.set_slime_size((size + 1).clamp(1, 127) as u8);
            }
            mob.uuid
        };
        if let Some(Tag::Compound(equipment)) = next.get("equipment")
            && let Some(table) = equipment.get_str("loot_table")
        {
            self.equip_from_spawn_table(id, table, equipment.get("slot_drop_chances"));
        }
        let mut nums = self.block_nums(pos);
        nums.push(f64::from(id));
        if self.occur("trial_spawner_spawn", vec![mob_uuid.to_string()], &mut nums) {
            // `TrialSpawnerSpawnEvent` cancelled: nothing spawned, nothing counted.
            self.mobs.remove(&id);
            return None;
        }
        let flame = i32::from(self.trial_block(pos).is_some_and(|(_, _, ominous)| ominous));
        self.send_level_event(3011, pos, flame);
        self.send_level_event(3012, at, flame);
        Some(mob_uuid)
    }

    /// `Mob.equip(EquipmentTable)`: the rolled items go into the slots they belong to.
    pub(super) fn equip_from_spawn_table(&mut self, mob: i32, table: &str, chances: Option<&Tag>) {
        let id = table.strip_prefix("minecraft:").unwrap_or(table);
        let rolled = {
            let mut world = super::loot_items::ChunkWorld::new(&self.chunks, &mut self.maps, &*self.generator, self.dim);
            composter_data::loot_json::roll_table(id, &Default::default(), &mut world, &mut self.rng)
        };
        let Some(mob) = self.mobs.get_mut(&mob) else { return };
        let mut filled = Vec::new();
        for mut stack in rolled.into_iter().flatten().filter_map(|s| super::loot_items::new_item(&s)) {
            let slot = equipment_slot_name(stack.item);
            if filled.contains(&slot) {
                continue;
            }
            filled.push(slot);
            if !matches!(slot, "mainhand" | "offhand") {
                stack.count = 1;
            }
            mob.set_equipment_stack(slot, Some(&stack));
            mob.configure_drop_chance(slot, chances);
        }
    }

    /// The rolls of a loot table with no parameters (`LootContextParamSets.EMPTY`).
    fn roll_plain_loot(&mut self, table: &str, seed: Option<i64>) -> Vec<ItemStack> {
        let id = table.strip_prefix("minecraft:").unwrap_or(table);
        let mut world = super::loot_items::ChunkWorld::new(&self.chunks, &mut self.maps, &*self.generator, self.dim);
        let ctx = composter_data::loot_json::JsonContext::default();
        let rolled = match seed {
            Some(seed) => {
                let mut rng = super::enchanting::JavaRandom::new(seed);
                composter_data::loot_json::roll_table(id, &ctx, &mut world, &mut rng)
            }
            None => composter_data::loot_json::roll_table(id, &ctx, &mut world, &mut self.rng),
        };
        rolled
            .unwrap_or_default()
            .iter()
            .filter_map(super::loot_items::new_item)
            .collect()
    }

    /// `DefaultDispenseItemBehavior.spawnItem(level, item, 2, UP, bottomCenter + 1.2 up)`.
    pub(super) fn spawn_reward_item(&mut self, pos: BlockPos, item: ItemStack) {
        const SPREAD: f64 = 0.0172275 * 2.0;
        let position = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + 1.2 - 0.125,
            z: f64::from(pos.z) + 0.5,
        };
        let pow = self.rng.next_f64() * 0.1 + 0.2;
        let velocity = Velocity {
            x: self.triangle(0.0 * pow, SPREAD),
            y: self.triangle(0.2, SPREAD),
            z: self.triangle(0.0 * pow, SPREAD),
        };
        self.spawn_item_raw(position, item, velocity, 0);
    }

    /// `TrialSpawner.ejectReward`.
    fn trial_eject_reward(&mut self, pos: BlockPos, table: &str) {
        let mut loot = self.roll_plain_loot(table, None);
        if loot.is_empty() {
            return;
        }
        // `BlockDispenseLootEvent`: a plugin may change the list or cancel the ejection.
        let mut stacks: Vec<Option<ItemStack>> = loot.into_iter().map(Some).collect();
        let mut nums = self.block_nums(pos);
        if self.occur_stacks("dispense_loot", vec![String::new()], &mut nums, &mut stacks) {
            return;
        }
        loot = stacks.into_iter().flatten().collect();
        for item in loot {
            self.spawn_reward_item(pos, item);
        }
        self.send_level_event(3014, pos, 0);
    }

    /// `TrialSpawnerState.spawnOminousOminousItemSpawner`.
    fn trial_ominous_item_spawner(&mut self, run: &mut Run, data: &mut TrialSpawner, config: &Config) {
        let (pos, now) = (run.pos, run.now);
        let item = self.trial_dispensing_item(pos, config);
        let Some(item) = item else {
            return;
        };
        if now < data.cooldown_ends_at {
            return;
        }
        let Some(at) = self.trial_item_spawner_position(pos, data) else {
            return;
        };
        let spawn_after = 60 + i64::from(self.rng.below(61));
        let stack = composter_anvil::item_stack_to_nbt(&item).unwrap_or_default();
        let entity = composter_nbt::Compound::new()
            .with("item", composter_nbt::Tag::Compound(stack))
            .with("spawn_item_after_ticks", composter_nbt::Tag::Long(spawn_after));
        let Some(_) = self.spawn_special(
            crate::session::SpecialKind::OminousItemSpawner,
            at,
            composter_world::Rotation::default(),
            entity,
        ) else {
            return;
        };
        let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0;
        let block = at.block();
        self.block_sound(block, "block.trial_spawner.spawn_item_begin", 1.0, pitch, None);
        data.cooldown_ends_at = now + TICKS_BETWEEN_ITEM_SPAWNERS;
    }

    /// `getDispensingItems(...).getRandom(random)`: the rolled loot of the spawner, cached with the
    /// positional seed of `lowResolutionPosition`; each stack weighs its count.
    fn trial_dispensing_item(&mut self, pos: BlockPos, config: &Config) -> Option<ItemStack> {
        if !self.trial_dispensing.contains_key(&pos) {
            let low = BlockPos::new(
                (pos.x as f32 / 30.0).floor() as i32,
                (pos.y as f32 / 20.0).floor() as i32,
                (pos.z as f32 / 30.0).floor() as i32,
            );
            let seed = self.world.seed.wrapping_add(as_long(low));
            let loot = self.roll_plain_loot(&config.items_to_drop_when_ominous, Some(seed));
            let list: Vec<(i32, ItemStack)> = loot
                .into_iter()
                .map(|s| (i32::from(s.count), ItemStack { count: 1, ..s }))
                .collect();
            self.trial_dispensing.insert(pos, list);
        }
        let list = self.trial_dispensing.get(&pos)?.clone();
        // The random is consumed for any list, like `WeightedList.getRandom`.
        self.pick_weighted(&list)
    }

    /// `calculatePositionToSpawnSpawner`.
    fn trial_item_spawner_position(&mut self, pos: BlockPos, data: &TrialSpawner) -> Option<Position> {
        let range = f64::from(data.required_player_range);
        let target = centre(pos);
        let players: Vec<usize> = data
            .detected_players
            .iter()
            .filter_map(|id| {
                let uuid = uuid_of(*id);
                self.players.iter().position(|p| p.profile.uuid == uuid)
            })
            .filter(|i| {
                let p = &self.players[*i];
                p.here
                    && !p.dead
                    && !matches!(p.game_mode, GameMode::Creative | GameMode::Spectator)
                    && super::mobs::distance_squared(p.position, Position { x: target[0], y: target[1], z: target[2] })
                        <= range * range
            })
            .collect();
        if players.is_empty() {
            return None;
        }
        // `selectEntityToSpawnItemAbove`.
        let mobs: Vec<Position> = if self.rng.next_u64() & (1 << 32) != 0 {
            data.current_mobs
                .iter()
                .filter_map(|id| {
                    let uuid = uuid_of(*id);
                    self.mobs.values().find(|m| m.uuid == uuid)
                })
                .filter(|m| {
                    m.alive()
                        && super::mobs::distance_squared(m.position, Position { x: target[0], y: target[1], z: target[2] })
                            <= range * range
                })
                .map(|m| Position { x: m.position.x, y: m.position.y, z: m.position.z })
                .collect()
        } else {
            players.iter().map(|i| self.players[*i].position).collect()
        };
        let (entity, height) = match mobs.len() {
            0 => return None,
            1 => (mobs[0], 1.8),
            n => (mobs[self.rng.below(n as u32) as usize], 1.8),
        };
        // `calculatePositionAbove`: a random height above the entity, up to the first block.
        let up = height + 2.0 + f64::from(self.rng.below(4));
        let from = [entity.x, entity.y, entity.z];
        let to = [entity.x, entity.y + up, entity.z];
        let region = super::phys::Bx {
            min: [from[0], from[1], from[2]],
            max: [to[0], to[1], to[2]],
        };
        let movement = [0.0, up, 0.0];
        let mut nearest: Option<(f64, BlockPos)> = None;
        self.visit_collision(&region, None, |at, shape| {
            if let Some(t) = ray_box(from, movement, &shape)
                && nearest.is_none_or(|(best, _)| t < best)
            {
                nearest = Some((t, at));
            }
        });
        let hit = nearest.map_or_else(
            || BlockPos::new(to[0].floor() as i32, to[1].floor() as i32, to[2].floor() as i32),
            |(_, at)| at,
        );
        let down = Position {
            x: f64::from(hit.x) + 0.5,
            y: f64::from(hit.y) + 0.5 - 1.0,
            z: f64::from(hit.z) + 0.5,
        };
        let below = down.block();
        let solid = self.block_at(below).is_some_and(|s| !composter_data::blocks::collision_boxes(s).is_empty());
        (!solid).then_some(down)
    }

    /// `TrialSpawnerBlockEntity.setEntityId`: the spawn egg's entity replaces the spawn potentials
    /// of both configs; the fight state is reset.
    pub(super) fn trial_override_entity(&mut self, pos: BlockPos, id: &str) -> bool {
        let Some(spawner) = self.trial_at(pos) else {
            return false;
        };
        let normal = resolve_config_value(spawner.normal_config.as_ref());
        let ominous = resolve_config_value(spawner.ominous_config.as_ref());
        let with = |mut value: Value| {
            let data = serde_json::json!([{ "data": { "entity": { "id": id } }, "weight": 1 }]);
            if let Value::Object(map) = &mut value {
                map.insert("spawn_potentials".to_owned(), data);
            }
            super::loot_items::json_to_tag(&value)
        };
        let (normal, ominous) = (with(normal), with(ominous));
        if let Some(spawner) = self.trial_mut(pos) {
            spawner.reset();
            spawner.normal_config = Some(normal);
            spawner.ominous_config = Some(ominous);
        }
        self.trial_dispensing.remove(&pos);
        self.set_trial_block(pos, Some(TrialState::Inactive), None);
        true
    }
}

/// The JSON of a stored config (a registry entry's JSON, an inline compound's, or `{}`).
fn resolve_config_value(tag: Option<&Tag>) -> Value {
    match tag {
        Some(Tag::String(id)) => composter_data::datapack::trial_spawner_config(id).cloned().unwrap_or_else(|| Value::Object(Default::default())),
        Some(tag @ Tag::Compound(_)) => super::loot_items::tag_to_json(tag),
        _ => Value::Object(Default::default()),
    }
}

fn arg_pos(a: &[String]) -> Option<BlockPos> {
    Some(BlockPos::new(a.first()?.parse().ok()?, a.get(1)?.parse().ok()?, a.get(2)?.parse().ok()?))
}

/// The operations behind the Bukkit `TrialSpawner` and `Vault` block states (`CraftTrialSpawner`,
/// `CraftVault`); every one starts with the block position.
impl Game {
    pub(super) fn trial_vault_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        let pos = arg_pos(a)?;
        self.chunks.ensure(pos.chunk());
        let value = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
        match op {
            // -> [cooldown length, required player range, ominous 0/1, state name]
            "trial_get" => {
                let (_, state, ominous) = self.trial_block(pos)?;
                let data = self.trial_at(pos)?;
                Some(vec![
                    data.target_cooldown_length.to_string(),
                    data.required_player_range.to_string(),
                    u8::from(ominous).to_string(),
                    state.name().to_owned(),
                ])
            }
            // key (cooldown, range, ominous), value
            "trial_set" => {
                self.trial_at(pos)?;
                let n: i64 = value(4).parse().unwrap_or(0);
                match value(3) {
                    "cooldown" => self.trial_mut(pos)?.target_cooldown_length = n.clamp(0, i64::from(i32::MAX)) as i32,
                    "range" => self.trial_mut(pos)?.required_player_range = n.clamp(1, 128) as i32,
                    "ominous" => {
                        let (_, _, now) = self.trial_block(pos)?;
                        if (n != 0) != now {
                            if n != 0 {
                                let mut data = self.trial_at(pos)?.clone();
                                let mut run = Run { pos, now: self.world.age as i64, updated: false };
                                self.trial_apply_ominous(&mut run, &mut data);
                                *self.trial_mut(pos)? = data;
                                self.send_block_entity(pos);
                            } else {
                                self.set_trial_block(pos, None, Some(false));
                                self.send_level_event(3020, pos, 0);
                            }
                        }
                    }
                    _ => return None,
                }
                Some(Vec::new())
            }
            // ominous 0/1 -> [hex network NBT of {v: the full config}]: `TrialSpawnerConfiguration` of the spawner
            "trial_config" => {
                let ominous = value(3) == "1";
                self.trial_at(pos)?;
                let config = self.trial_config(pos, ominous);
                let mut bytes = Vec::new();
                composter_nbt::write_network(&Tag::Compound(Compound::new().with("v", Tag::Compound(config.to_tag()))), &mut bytes).ok()?;
                Some(vec![super::structures::hex(&bytes)])
            }
            // ominous 0/1, hex network NBT of {v: config}: the configuration becomes the stored inline config
            "trial_config_set" => {
                let ominous = value(3) == "1";
                self.trial_at(pos)?;
                let bytes = super::structures::unhex(value(4))?;
                let mut input = bytes.as_slice();
                let Tag::Compound(mut root) = composter_nbt::read_network(&mut input, composter_nbt::Limits::default()).ok()? else {
                    return None;
                };
                let Tag::Compound(config) = root.0.remove("v")? else { return None };
                // Normalised the way the data pack codec reads it, so a bad value is clamped like a data pack's.
                let parsed = Config::from_json(&super::loot_items::tag_to_json(&Tag::Compound(config)));
                let spawner = self.trial_mut(pos)?;
                let tag = Some(Tag::Compound(parsed.to_tag()));
                if ominous {
                    spawner.ominous_config = tag;
                } else {
                    spawner.normal_config = tag;
                }
                self.send_block_entity(pos);
                Some(Vec::new())
            }
            // -> "p:uuid" for a tracked player, "e:uuid" for a tracked mob
            "trial_tracked" => {
                let data = self.trial_at(pos)?;
                let mut out: Vec<String> = data.detected_players.iter().map(|id| format!("p:{}", uuid_of(*id))).collect();
                out.extend(data.current_mobs.iter().map(|id| format!("e:{}", uuid_of(*id))));
                Some(out)
            }
            // "p" or "e", uuid, 1 to track and 0 to stop
            "trial_track" => {
                let id = uuid_array(value(4).parse().ok()?);
                let on = value(5) == "1";
                self.trial_at(pos)?;
                let data = self.trial_mut(pos)?;
                let list = if value(3) == "p" { &mut data.detected_players } else { &mut data.current_mobs };
                list.retain(|v| *v != id);
                if on {
                    list.push(id);
                }
                Some(Vec::new())
            }
            // -> [activation range, deactivation range, loot table, display loot table or ""]
            "vault_get" => {
                let v = self.vault_at(pos)?;
                Some(vec![
                    v.activation_range.to_string(),
                    v.deactivation_range.to_string(),
                    v.loot_table.clone(),
                    v.display_loot_table.clone().unwrap_or_default(),
                ])
            }
            // key (activation, deactivation, loot, display), value
            "vault_set" => {
                let v = self.vault_mut(pos)?;
                match value(3) {
                    "activation" => v.activation_range = value(4).parse().ok()?,
                    "deactivation" => v.deactivation_range = value(4).parse().ok()?,
                    "loot" => v.loot_table = value(4).to_owned(),
                    "display" => v.display_loot_table = (!value(4).is_empty()).then(|| value(4).to_owned()),
                    _ => return None,
                }
                self.send_block_entity(pos);
                Some(Vec::new())
            }
            "vault_rewarded" => Some(self.vault_rewarded(pos).iter().map(Uuid::to_string).collect()),
            _ => None,
        }
    }
}

//! [`AnvilStateStorage`]: player data, world data and the operator list in the vanilla
//! Java Edition 26.3 file formats.
//!
//! ## Files (all verified against the decompiled 26.3 server)
//! | what | file | source |
//! | --- | --- | --- |
//! | player | `<world>/players/data/<uuid>.dat` (gzip NBT, previous file kept as `<uuid>.dat_old`) | `PlayerDataStorage`, `LevelResource.PLAYER_DATA_DIR` |
//! | world age, spawn | `<world>/level.dat`, compound `Data`: `Time`, `spawn` | `PrimaryLevelData.setTagData`, `LevelData.RespawnData` |
//! | seed | `<world>/data/minecraft/world_gen_settings.dat`: `data.seed` | `WorldGenSettings.TYPE`, `WorldOptions.CODEC` |
//! | day time | `<world>/data/minecraft/world_clocks.dat`: `data["minecraft:overworld"].total_ticks` | `ServerClockManager.TYPE`, `PackedClockStates`, `ClockState`, `DayTimeToClockFix` |
//! | world border | `<world>/dimensions/minecraft/<dimension>/data/minecraft/world_border.dat` (one per dimension) | `WorldBorder.TYPE`, `WorldBorder.Settings`, `LevelDatToSavedDataFileFix` |
//! | operators | `<server dir>/ops.json` | `ServerOpList`, `ServerOpListEntry`, `StoredUserList` |
//!
//! **What differs from older versions:** the seed (`WorldGenSettings`) and the day time
//! (`DayTime`) are no longer inside `level.dat`; vanilla moved them (and the game rules,
//! weather, world border, ...) to saved-data files below `<world>/data/minecraft/`
//! (`LevelDatToSavedDataFileFix`), and the spawn is a `spawn` compound
//! (`{dimension, pos: [I; x, y, z], yaw, pitch}`) instead of `SpawnX/Y/Z`. Players are not in
//! `level.dat` either, and the equipment of a player (armor, off hand) is stored in the
//! `equipment` compound (`{feet, legs, chest, head, offhand}`, each a plain item stack), not in
//! the `Inventory` list, which holds only the 36 main slots.
//!
//! ## Rules
//! * Every write merges into the NBT already on disk, so keys this crate does not model survive.
//! * Every write is an atomic replace ([`crate::atomic_file`]); player data and `level.dat`
//!   keep the previous file as `*.dat_old` like vanilla.
//! * Player and level NBT must be version 5023. Independent statistics and advancement JSON,
//!   plain map pages and the map index also accept versions 5016..5022 (identical DFU schema).
//!   Legacy unversioned MCS statistics and advancement JSON are supported. Migrate other
//!   versions with a vanilla 26.3 server first.
//! * Item components that gameplay does not model remain attached to their stacks across saves
//!   (see [`crate::item_nbt`]).

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use composter_nbt::{Compound, Limits, Tag, read_named, write_named};
use composter_world::persist::{
    Experience, MAX_AIR_SUPPLY, MIN_AIR_SUPPLY, OpEntry, PlayerData, RecipeBook, StateStorage,
    WeatherState, WorldData,
};
use composter_world::{GameMode, ItemStack, Position, Rotation, StorageError};
use uuid::Uuid;

use crate::atomic_file;
use crate::chunk_nbt::DATA_VERSION;
use crate::item_nbt::{self, Decoded, LoadReport};

/// Shared by the two JSON sidecars only, never by NBT. The last schema registered
/// by the 26.3 DataFixer is 5016. VanillaSidecarVersions.java checks every step
/// through 5023 against both DFU types. Pin the target so that future updates
/// cannot silently extend this exception. No read changes a file on disk.
fn compatible_sidecar_version(version: &serde_json::Value) -> bool {
    match version.as_i64() {
        Some(v) if v == i64::from(DATA_VERSION) => true,
        Some(5016..=5022) => DATA_VERSION == 5023,
        _ => false,
    }
}

/// Decompressed size above which a player or world file is rejected.
const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
/// Size above which `ops.json` is rejected.
const MAX_OPS_BYTES: u64 = 16 * 1024 * 1024;
/// Level of an operator added without a level (`op-permission-level`, `PermissionLevel.OWNERS`).
const DEFAULT_OP_LEVEL: i64 = 4;
/// `level.dat` `version` for the anvil storage format (`LevelStorageSource`).
const LEVEL_FORMAT_VERSION: i32 = 19133;
const OVERWORLD_CLOCK: &str = "minecraft:overworld";
const MAX_COORD_XZ: f64 = 3.000_051_2e7;
const MAX_COORD_Y: f64 = 2.0e7;
/// Equipment slots stored in the `equipment` compound: name and the core's inventory slot.
const EQUIPMENT: [(&str, u8); 5] = [
    ("feet", 36),
    ("legs", 37),
    ("chest", 38),
    ("head", 39),
    ("offhand", 40),
];

mod advancement_files;
mod generation;
mod map_files;
mod statistics;
pub use generation::{FlatPreset, WorldGeneration};

type Hook = Box<dyn Fn(atomic_file::Step) -> io::Result<()> + Send>;

/// State storage over a world folder and the server folder.
///
/// Wiring (`composter-server`): open it once, read the seed with
/// [`AnvilStateStorage::read_world_data`] *before* building the generator, then hand the
/// storage to the core as `Box<dyn StateStorage>`:
///
/// ```ignore
/// let state = AnvilStateStorage::open(&world_dir, &server_dir)?;
/// let seed = state.read_world_data()?.map_or(configured_seed, |w| w.seed);
/// // build the generator with `seed`, then give `Box::new(state)` to the core
/// ```
pub struct AnvilStateStorage {
    world_dir: PathBuf,
    server_dir: PathBuf,
    hook: Option<Hook>,
    initial_game_mode: GameMode,
    initial_generation: WorldGeneration,
    initial_flat_structures: Option<Vec<String>>,
}

impl AnvilStateStorage {
    /// Opens the storage; creates the world folder when missing. Nothing else is read or
    /// written until a method is called.
    pub fn open(
        world_dir: impl AsRef<Path>,
        server_dir: impl AsRef<Path>,
    ) -> Result<Self, StorageError> {
        let world_dir = world_dir.as_ref().to_path_buf();
        fs::create_dir_all(&world_dir)
            .map_err(|e| StorageError::io(format!("creating {}", world_dir.display()), e))?;
        Ok(Self {
            world_dir,
            server_dir: server_dir.as_ref().to_path_buf(),
            hook: None,
            initial_game_mode: GameMode::Survival,
            initial_generation: WorldGeneration::default(),
            initial_flat_structures: Some(Vec::new()),
        })
    }

    pub fn world_dir(&self) -> &Path {
        &self.world_dir
    }

    pub fn server_dir(&self) -> &Path {
        &self.server_dir
    }

    /// `<world>/players/data/<uuid>.dat`.
    pub fn player_file(&self, uuid: Uuid) -> PathBuf {
        self.world_dir
            .join("players")
            .join("data")
            .join(format!("{uuid}.dat"))
    }

    /// Stored GameType, not the effective mode after a dedicated server restarts:
    /// 26.3 DedicatedServer.initServer sets the latter from its properties.
    pub fn read_level_game_mode(&self) -> Result<Option<GameMode>, StorageError> {
        let Some(root) = read_nbt_file(&self.level_file())? else {
            return Ok(None);
        };
        Ok(level_data(&root)?
            .get("GameType")
            .and_then(item_nbt::int_of)
            .map(game_mode_of))
    }

    /// Reads the persisted [`WorldData`] without needing `&mut` access, so the server can
    /// learn the seed before it builds the generator. Same result as
    /// [`StateStorage::load_world`].
    pub fn read_world_data(&self) -> Result<Option<WorldData>, StorageError> {
        let level = read_nbt_file(&self.level_file())?;
        let seed_file = read_nbt_file(&self.seed_file())?;
        let clocks = read_nbt_file(&self.clock_file())?;
        if level.is_none() && seed_file.is_none() {
            return Ok(None);
        }
        let seed = match &seed_file {
            Some(root) => {
                check_version(root, "world_gen_settings.dat")?;
                match root
                    .get("data")
                    .and_then(Tag::as_compound)
                    .and_then(|d| d.get("seed"))
                    .and_then(item_nbt::int_of)
                {
                    Some(seed) => seed,
                    None => return Err(corrupt("world_gen_settings.dat has no `data.seed`")),
                }
            }
            None => {
                return Err(corrupt(
                    "level.dat exists but data/minecraft/world_gen_settings.dat (the seed) \
                     is missing",
                ));
            }
        };
        let (mut world_age, mut spawn) = (
            0u64,
            Position {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        );
        let mut spawn_dimension = "minecraft:overworld".to_owned();
        let mut spawn_rotation = Rotation::default();
        let mut difficulty = composter_world::Difficulty::default();
        let mut difficulty_locked = false;
        let mut hardcore = None;
        let mut next_tick_order = 0;
        if let Some(root) = &level {
            let data = level_data(root)?;
            if let Some(Tag::Long(order)) = data.get("mcs:next_tick_order") {
                next_tick_order = *order as u64;
            }
            world_age = data
                .get("Time")
                .and_then(item_nbt::int_of)
                .map_or(0, |t| t.max(0) as u64);
            if let Some(name) = data
                .get("difficulty_settings")
                .and_then(Tag::as_compound)
                .and_then(|c| c.get("difficulty"))
                .and_then(Tag::as_str)
            {
                difficulty = composter_world::Difficulty::parse(name).unwrap_or_default();
            }
            difficulty_locked = data
                .get("difficulty_settings")
                .and_then(Tag::as_compound)
                .and_then(|c| c.get("locked"))
                .is_some_and(|t| matches!(t, Tag::Byte(b) if *b != 0));
            hardcore = data
                .get("difficulty_settings")
                .and_then(Tag::as_compound)
                .and_then(|c| c.get("hardcore"))
                .and_then(|t| match t {
                    Tag::Byte(b) => Some(*b != 0),
                    _ => None,
                });
            if let Some(point) = data.get("spawn").and_then(Tag::as_compound) {
                if let Some(key) = point.get_str("dimension") {
                    spawn_dimension = key.to_owned();
                }
                let angle = |key| {
                    point
                        .get(key)
                        .and_then(number)
                        .map(|v| v as f32)
                        .filter(|v| v.is_finite())
                        .unwrap_or(0.0)
                };
                spawn_rotation = Rotation {
                    yaw: angle("yaw"),
                    pitch: angle("pitch"),
                };
            }
            if let Some(Tag::IntArray(p)) = data
                .get("spawn")
                .and_then(Tag::as_compound)
                .and_then(|s| s.get("pos"))
                && let [x, y, z] = p[..]
            {
                spawn = Position {
                    x: f64::from(x),
                    y: f64::from(y),
                    z: f64::from(z),
                };
            }
        }
        let weather = decode_weather(self.read_weather_file()?, level.as_ref());
        // `DayTimeToClockFix`: a missing clock means the day time equals the game time.
        let mut time_of_day = world_age;
        let mut clock = composter_world::persist::ClockSettings::default();
        if let Some(root) = &clocks {
            check_same_schema_saved_data(root, "world_clocks.dat")?;
            if let Some(state) = root
                .get("data")
                .and_then(Tag::as_compound)
                .and_then(|d| d.get(OVERWORLD_CLOCK))
                .and_then(Tag::as_compound)
            {
                if let Some(t) = state.get("total_ticks").and_then(item_nbt::int_of) {
                    time_of_day = t.max(0) as u64;
                }
                clock.paused = state
                    .get("paused")
                    .and_then(item_nbt::int_of)
                    .is_some_and(|v| v != 0);
                if let Some(Tag::Float(rate)) = state.get("rate")
                    && rate.is_finite()
                    && *rate > 0.0
                {
                    clock.rate = *rate;
                }
                if let Some(Tag::Float(partial)) = state.get("partial_tick")
                    && (0.0..1.0).contains(partial)
                {
                    clock.partial_tick = *partial;
                }
            }
        }
        let mut map_last_id = self
            .read_map_index()?
            .as_ref()
            .and_then(|root| root.get("data"))
            .and_then(Tag::as_compound)
            .and_then(crate::map_nbt::decode_last_id);
        let maps = self.read_maps(&mut map_last_id)?;
        Ok(Some(WorldData {
            seed,
            spawn,
            world_age,
            next_tick_order,
            time_of_day,
            clock,
            spawn_dimension,
            spawn_rotation,
            difficulty,
            difficulty_locked,
            hardcore,
            weather,
            end_fight: decode_end_fight(self.read_end_fight_file()?),
            game_rules: decode_game_rules(self.read_game_rules_file()?),
            scoreboard: decode_scoreboard(self.read_scoreboard_file()?),
            bossbars: decode_bossbars(self.read_data_file("custom_boss_events.dat")?),
            maps,
            wandering_trader: decode_wandering_trader(self.read_data_file("wandering_trader.dat")?),
            raids: raids::decode_raids(self.read_data_file("raids.dat")?),
            scheduled_events: decode_scheduled_events(self.read_data_file("scheduled_events.dat")?),
            datapacks: level.as_ref().and_then(decode_datapacks),
            map_last_id,
        }))
    }

    fn maps_dir(&self) -> PathBuf {
        self.world_dir.join("data").join("minecraft").join("maps")
    }

    /// Reserve the ids of skipped pages even if last_id.dat is absent or stale.
    fn read_maps(
        &self,
        last_id: &mut Option<i32>,
    ) -> Result<Vec<(i32, composter_world::persist::MapRecord)>, StorageError> {
        let mut maps = Vec::new();
        let entries = match fs::read_dir(self.maps_dir()) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(maps),
            Err(e) => return Err(StorageError::io("listing the maps", e)),
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(id) = path
                .file_stem()
                .and_then(|n| n.to_str())
                .and_then(|n| n.parse::<i32>().ok())
                .filter(|id| *id >= 0)
            else {
                continue;
            };
            if path.extension().and_then(|e| e.to_str()) != Some("dat") {
                continue;
            }
            let Some(root) = read_nbt_file(&path)? else {
                continue;
            };
            if let Some(record) = map_files::page(&root)? {
                maps.push((id, record));
            } else {
                *last_id = (*last_id).max(Some(id));
            }
        }
        maps.sort_by_key(|(id, _)| *id);
        Ok(maps)
    }

    fn game_rules_file(&self) -> PathBuf {
        self.world_dir
            .join("data")
            .join("minecraft")
            .join("game_rules.dat")
    }

    fn read_game_rules_file(&self) -> Result<Option<Compound>, StorageError> {
        let root = read_nbt_file(&self.game_rules_file())?;
        if let Some(root) = &root {
            check_same_schema_saved_data(root, "game_rules.dat")?;
        }
        Ok(root)
    }

    fn read_data_file(&self, name: &str) -> Result<Option<Compound>, StorageError> {
        let root = read_nbt_file(&self.world_dir.join("data").join("minecraft").join(name))?;
        if let Some(root) = &root {
            if name == "custom_boss_events.dat" {
                check_same_schema_saved_data(root, name)?;
            } else {
                check_version(root, name)?;
            }
        }
        Ok(root)
    }

    fn scoreboard_file(&self) -> PathBuf {
        self.world_dir
            .join("data")
            .join("minecraft")
            .join(scoreboard_file_name())
    }

    fn read_scoreboard_file(&self) -> Result<Option<Compound>, StorageError> {
        let root = read_nbt_file(&self.scoreboard_file())?;
        if let Some(root) = &root {
            check_same_schema_saved_data(root, "scoreboard.dat")?;
        }
        Ok(root)
    }

    fn end_fight_file(&self) -> PathBuf {
        self.world_dir
            .join("data")
            .join("minecraft")
            .join("ender_dragon_fight.dat")
    }

    fn read_end_fight_file(&self) -> Result<Option<Compound>, StorageError> {
        let root = read_nbt_file(&self.end_fight_file())?;
        if let Some(root) = &root {
            check_version(root, "ender_dragon_fight.dat")?;
        }
        Ok(root)
    }

    fn weather_file(&self) -> PathBuf {
        self.world_dir
            .join("data")
            .join("minecraft")
            .join("weather.dat")
    }

    fn read_weather_file(&self) -> Result<Option<Compound>, StorageError> {
        let root = read_nbt_file(&self.weather_file())?;
        if let Some(root) = &root {
            // WeatherData.CODEC requires all five values. Validate on both
            // load and save so a broken file never becomes default weather.
            // VanillaWeatherVersions.java exercises this exact schema window.
            let older = DATA_VERSION == 5023
                && matches!(root.get("DataVersion"), Some(Tag::Int(5016..=5022)));
            if !older {
                check_version(root, "weather.dat")?;
            }
            let data = root
                .get("data")
                .and_then(Tag::as_compound)
                .ok_or_else(|| corrupt("weather.dat: missing data"))?;
            for key in ["rain_time", "thunder_time", "clear_weather_time"] {
                let value = data.get(key);
                if value.and_then(item_nbt::int_of).and_then(|i| i32::try_from(i).ok()).is_none()
                    || (older && !matches!(value, Some(Tag::Int(_))))
                {
                    return Err(corrupt(format!("weather.dat: invalid {key}")));
                }
            }
            for key in ["raining", "thundering"] {
                let value = data.get(key);
                if value.and_then(item_nbt::int_of).is_none()
                    || (older && !matches!(value, Some(Tag::Byte(0 | 1))))
                {
                    return Err(corrupt(format!("weather.dat: invalid {key}")));
                }
            }
        }
        Ok(root)
    }

    fn border_file(&self, dim: composter_world::Dimension) -> PathBuf {
        self.world_dir
            .join("dimensions")
            .join("minecraft")
            .join(dim.short_name())
            .join("data")
            .join("minecraft")
            .join("world_border.dat")
    }

    fn level_file(&self) -> PathBuf {
        self.world_dir.join("level.dat")
    }

    fn seed_file(&self) -> PathBuf {
        self.world_dir
            .join("data")
            .join("minecraft")
            .join("world_gen_settings.dat")
    }

    fn clock_file(&self) -> PathBuf {
        self.world_dir
            .join("data")
            .join("minecraft")
            .join("world_clocks.dat")
    }

    fn ops_file(&self) -> PathBuf {
        self.server_dir.join("ops.json")
    }

    fn access_file(&self, list: composter_world::persist::AccessList) -> PathBuf {
        use composter_world::persist::AccessList;
        self.server_dir.join(match list {
            AccessList::Banned => "banned-players.json",
            AccessList::BannedIps => "banned-ips.json",
            AccessList::Allowed => "whitelist.json",
        })
    }

    /// Test hook: fails atomic replacements at a chosen step.
    #[cfg(test)]
    pub(crate) fn set_failure_hook(&mut self, hook: Hook) {
        self.hook = Some(hook);
    }

    fn write(
        &self,
        target: &Path,
        backup: Option<&Path>,
        root: &Compound,
    ) -> Result<(), StorageError> {
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir)
                .map_err(|e| StorageError::io(format!("creating {}", dir.display()), e))?;
        }
        let bytes = encode_gz(root)?;
        let result = match &self.hook {
            Some(hook) => atomic_file::replace_with(target, backup, &bytes, hook.as_ref()),
            None => atomic_file::replace(target, backup, &bytes),
        };
        result.map_err(|e| StorageError::io(format!("writing {}", target.display()), e))
    }
}

fn corrupt(detail: impl Into<String>) -> StorageError {
    StorageError::corrupt(None, detail)
}

fn encode_gz(root: &Compound) -> Result<Vec<u8>, StorageError> {
    let mut raw = Vec::new();
    write_named("", &Tag::Compound(root.clone()), &mut raw)
        .map_err(|e| corrupt(format!("cannot encode NBT: {e}")))?;
    if raw.len() > MAX_FILE_BYTES {
        return Err(corrupt(format!("NBT exceeds {MAX_FILE_BYTES} bytes")));
    }
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    io::Write::write_all(&mut gz, &raw).map_err(|e| StorageError::io("compressing NBT", e))?;
    gz.finish()
        .map_err(|e| StorageError::io("compressing NBT", e))
}

/// Reads a gzip NBT file; `Ok(None)` when it does not exist.
pub(crate) fn read_nbt_file(path: &Path) -> Result<Option<Compound>, StorageError> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(StorageError::io(format!("opening {}", path.display()), e)),
    };
    let name = path.display();
    let mut raw = Vec::new();
    // Plain NBT is accepted too (`SavedDataStorage` does), detected by the gzip magic.
    let mut head = io::BufReader::new(file);
    let mut magic = [0u8; 2];
    let n = read_up_to(&mut head, &mut magic)
        .map_err(|e| StorageError::io(format!("reading {name}"), e))?;
    let chained = io::Cursor::new(magic[..n].to_vec()).chain(head);
    let limit = MAX_FILE_BYTES as u64 + 1;
    if n == 2 && magic == [0x1f, 0x8b] {
        GzDecoder::new(chained)
            .take(limit)
            .read_to_end(&mut raw)
            .map_err(|e| corrupt(format!("{name}: invalid gzip data: {e}")))?;
    } else {
        chained
            .take(limit)
            .read_to_end(&mut raw)
            .map_err(|e| StorageError::io(format!("reading {name}"), e))?;
    }
    if raw.len() > MAX_FILE_BYTES {
        return Err(corrupt(format!(
            "{name}: larger than {MAX_FILE_BYTES} bytes"
        )));
    }
    let mut input = &raw[..];
    let limits = Limits {
        max_bytes: MAX_FILE_BYTES,
        ..Limits::default()
    };
    match read_named(&mut input, limits) {
        Ok((_, Tag::Compound(c))) => Ok(Some(c)),
        Ok(_) => Err(corrupt(format!("{name}: root tag is not a compound"))),
        Err(e) => Err(corrupt(format!("{name}: invalid NBT: {e}"))),
    }
}

fn read_up_to(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Requires `DataVersion` to be `DATA_VERSION` or within `5016..=5022` (proven DFU-identical
/// in Java 26.3 `DataFixers.java`, where `v5016` is the final schema fixer) and validates that
/// `data` is a `Compound` so malformed files are preserved instead of overwritten.
fn check_same_schema_saved_data(root: &Compound, what: &str) -> Result<(), StorageError> {
    let older =
        DATA_VERSION == 5023 && matches!(root.get("DataVersion"), Some(Tag::Int(5016..=5022)));
    if !older {
        check_version(root, what)?;
    }
    if root.get("data").and_then(Tag::as_compound).is_none() {
        return Err(corrupt(format!("{what}: missing or invalid data compound")));
    }
    Ok(())
}

/// Requires `DataVersion` to be exactly the supported one.
fn check_version(root: &Compound, what: &str) -> Result<(), StorageError> {
    match root.get("DataVersion").and_then(item_nbt::int_of) {
        Some(v) if v == i64::from(DATA_VERSION) => Ok(()),
        Some(v) => Err(StorageError::unsupported(
            None,
            format!(
                "{what} has data version {v}, this server handles only {DATA_VERSION}; open the \
                 world once with a vanilla server of that version to convert it"
            ),
        )),
        None => Err(StorageError::unsupported(
            None,
            format!("{what} has no DataVersion"),
        )),
    }
}

fn level_data(root: &Compound) -> Result<&Compound, StorageError> {
    let Some(Tag::Compound(data)) = root.get("Data") else {
        return Err(corrupt("level.dat has no `Data` compound"));
    };
    check_version(data, "level.dat")?;
    Ok(data)
}

fn number(tag: &Tag) -> Option<f64> {
    match tag {
        Tag::Byte(v) => Some(f64::from(*v)),
        Tag::Short(v) => Some(f64::from(*v)),
        Tag::Int(v) => Some(f64::from(*v)),
        Tag::Long(v) => Some(*v as f64),
        Tag::Float(v) => Some(f64::from(*v)),
        Tag::Double(v) => Some(*v),
        _ => None,
    }
}

fn numbers<const N: usize>(tag: Option<&Tag>) -> Option<[f64; N]> {
    let Some(Tag::List(list)) = tag else {
        return None;
    };
    if list.len() != N {
        return None;
    }
    let mut out = [0.0; N];
    for (o, t) in out.iter_mut().zip(list) {
        *o = number(t)?;
    }
    Some(out)
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

// ---------------------------------------------------------------------------------------------
// Players
// ---------------------------------------------------------------------------------------------

fn game_mode_of(id: i64) -> GameMode {
    match id {
        1 => GameMode::Creative,
        2 => GameMode::Adventure,
        3 => GameMode::Spectator,
        _ => GameMode::Survival,
    }
}

fn game_mode_id(mode: GameMode) -> i32 {
    match mode {
        GameMode::Survival => 0,
        GameMode::Creative => 1,
        GameMode::Adventure => 2,
        GameMode::Spectator => 3,
    }
}

fn finite_or(v: f64, default: f64) -> f64 {
    if v.is_finite() { v } else { default }
}

pub(crate) fn decode_player(root: &Compound) -> Result<PlayerData, StorageError> {
    check_version(root, "player file")?;
    let Some([x, y, z]) = numbers::<3>(root.get("Pos")) else {
        return Err(corrupt("player file has no valid `Pos`"));
    };
    if !(x.is_finite() && y.is_finite() && z.is_finite()) {
        return Err(corrupt("player file has a non-finite position"));
    }
    let position = Position {
        x: x.clamp(-MAX_COORD_XZ, MAX_COORD_XZ),
        y: y.clamp(-MAX_COORD_Y, MAX_COORD_Y),
        z: z.clamp(-MAX_COORD_XZ, MAX_COORD_XZ),
    };
    let [yaw, pitch] = numbers::<2>(root.get("Rotation")).unwrap_or([0.0, 0.0]);
    let rotation = Rotation {
        yaw: finite_or(yaw, 0.0) as f32,
        pitch: finite_or(pitch, 0.0).clamp(-90.0, 90.0) as f32,
    };
    let game_mode = game_mode_of(
        root.get("playerGameType")
            .and_then(item_nbt::int_of)
            .unwrap_or(0),
    );
    let health = root
        .get("Health")
        .and_then(number)
        .filter(|h| h.is_finite())
        .map_or(20.0, |h| h.max(0.0)) as f32;
    let air_supply = root
        .get("Air")
        .and_then(item_nbt::int_of)
        .map_or(MAX_AIR_SUPPLY, |air| {
            air.clamp(i64::from(MIN_AIR_SUPPLY), i64::from(MAX_AIR_SUPPLY)) as i16
        });
    let ticks_frozen = root
        .get("TicksFrozen")
        .and_then(item_nbt::int_of)
        .map_or(0, |t| t.clamp(0, i64::from(i32::MAX)) as i32);
    let food = root
        .get("foodLevel")
        .and_then(item_nbt::int_of)
        .map_or(20, |f| f.clamp(0, 20)) as u8;
    let saturation = root
        .get("foodSaturationLevel")
        .and_then(number)
        .filter(|s| s.is_finite())
        .map_or(5.0, |s| s.clamp(0.0, 20.0)) as f32;
    let held_slot = root
        .get("SelectedItemSlot")
        .and_then(item_nbt::int_of)
        .filter(|s| (0..9).contains(s))
        .map_or(0, |s| s as u8);

    let mut report = LoadReport::default();
    let mut inventory: Vec<(u8, ItemStack)> =
        item_nbt::decode_slot_list(root.get("Inventory"), 36, &mut report)
            .into_iter()
            .map(|(slot, stack)| (slot as u8, stack))
            .collect();
    if let Some(Tag::Compound(equipment)) = root.get("equipment") {
        for (name, slot) in EQUIPMENT {
            let Some(tag) = equipment.get(name) else {
                continue;
            };
            match item_nbt::decode_stack(tag) {
                Ok(Decoded::Stack(stack)) => inventory.push((slot, stack)),
                Ok(Decoded::Empty) => {}
                Err(why) => report.skip(format!("equipment `{name}`: {why}")),
            }
        }
    }
    inventory.sort_by_key(|(slot, _)| *slot);
    report.warn("player file");
    Ok(PlayerData {
        dimension: root
            .get("Dimension")
            .and_then(|t| t.as_str())
            .and_then(composter_world::Dimension::from_key_or_reserve)
            .unwrap_or_default(),
        position,
        rotation,
        game_mode,
        flying: root
            .get("abilities")
            .and_then(Tag::as_compound)
            .and_then(|c| c.get("flying"))
            .and_then(item_nbt::int_of)
            .is_some_and(|value| value != 0),
        health,
        air_supply,
        ticks_frozen,
        food,
        saturation,
        held_slot,
        inventory,
        recipe_book: decode_recipe_book(root),
        bedrock_fog: match root.get("mcs:bedrock_fog") {
            Some(Tag::List(layers)) => layers.iter().take(16).filter_map(|layer| {
                let layer = layer.as_compound()?;
                let id = layer.get("id")?.as_str()?;
                let key = layer.get("key")?.as_str()?;
                (!id.is_empty() && id.len() <= 256 && !key.is_empty() && key.len() <= 256)
                    .then(|| (id.to_owned(), key.to_owned()))
            }).collect(),
            _ => Vec::new(),
        },
        experience: decode_experience(root),
        effects: composter_data::alchemy::effects_from_nbt(root.get("active_effects")),
        respawn: decode_respawn(root.get("respawn")),
        time_since_rest: root
            .get("mcs:time_since_rest")
            .and_then(item_nbt::int_of)
            .map_or(0, |v| v.clamp(0, i64::from(i32::MAX)) as u32),
        seen_credits: root
            .get("seenCredits")
            .and_then(item_nbt::int_of)
            .is_some_and(|v| v != 0),
        ender_items: item_nbt::decode_slot_list(root.get("EnderItems"), 27, &mut report)
            .into_iter()
            .map(|(slot, stack)| (slot as u8, stack))
            .collect(),
        advancements: Default::default(),
        stats: Default::default(),
        warden_spawn_tracker: decode_warden_tracker(root.get("warden_spawn_tracker")),
        attributes: decode_attributes(root.get("attributes")),
        shoulder_entities: ["ShoulderEntityLeft", "ShoulderEntityRight"].map(|key| {
            root.get(key)
                .and_then(Tag::as_compound)
                .filter(|c| !c.is_empty())
                .map(crate::entity_nbt::entity_from_nbt)
                .filter(|e| !e.id.is_empty())
        }),
    })
}

/// `ServerPlayer.RespawnConfig` (`respawn`): `dimension`, `pos` (int array), `yaw`, `pitch`
/// and `forced`. An entry that is not understood is dropped (the player respawns at the world
/// spawn, which is what vanilla does for a point it cannot decode).
/// `warden_spawn_tracker` (`WardenSpawnTracker.CODEC`); every field defaults to 0.
fn decode_attributes(tag: Option<&Tag>) -> Vec<composter_world::persist::AttributeRecord> {
    let Some(Tag::List(list)) = tag else {
        return Vec::new();
    };
    let number = |tag: Option<&Tag>| match tag {
        Some(Tag::Double(v)) => Some(*v),
        Some(Tag::Float(v)) => Some(f64::from(*v)),
        Some(Tag::Int(v)) => Some(f64::from(*v)),
        _ => None,
    };
    list.iter()
        .filter_map(Tag::as_compound)
        .filter_map(|c| {
            let id = c.get("id")?.as_str()?.to_owned();
            let base = number(c.get("base"))?;
            let modifiers = match c.get("modifiers") {
                Some(Tag::List(mods)) => mods
                    .iter()
                    .filter_map(Tag::as_compound)
                    .filter_map(|m| {
                        let op = match m.get("operation")?.as_str()? {
                            "add_value" => 0,
                            "add_multiplied_base" => 1,
                            "add_multiplied_total" => 2,
                            _ => return None,
                        };
                        Some((
                            m.get("id")?.as_str()?.to_owned(),
                            number(m.get("amount"))?,
                            op,
                        ))
                    })
                    .collect(),
                _ => Vec::new(),
            };
            Some(composter_world::persist::AttributeRecord {
                id,
                base,
                modifiers,
            })
        })
        .collect()
}

fn decode_warden_tracker(tag: Option<&Tag>) -> composter_world::persist::WardenSpawnTrackerData {
    let Some(c) = tag.and_then(Tag::as_compound) else {
        return Default::default();
    };
    let field = |key: &str| {
        c.get(key)
            .and_then(item_nbt::int_of)
            .map_or(0, |v| v.clamp(0, i64::from(i32::MAX)) as i32)
    };
    composter_world::persist::WardenSpawnTrackerData {
        ticks_since_last_warning: field("ticks_since_last_warning"),
        warning_level: field("warning_level").min(4),
        cooldown_ticks: field("cooldown_ticks"),
    }
}

fn decode_respawn(tag: Option<&Tag>) -> Option<composter_world::persist::RespawnData> {
    let c = tag?.as_compound()?;
    let dimension = composter_world::Dimension::from_key_or_reserve(c.get("dimension")?.as_str()?)?;
    let Some(Tag::IntArray(p)) = c.get("pos") else {
        return None;
    };
    let [x, y, z] = p[..] else {
        return None;
    };
    let angle = |key: &str| {
        c.get(key)
            .and_then(number)
            .filter(|v| v.is_finite())
            .unwrap_or(0.0) as f32
    };
    Some(composter_world::persist::RespawnData {
        dimension,
        pos: composter_world::BlockPos::new(x, y, z),
        yaw: angle("yaw").clamp(-180.0, 180.0),
        pitch: angle("pitch").clamp(-90.0, 90.0),
        forced: c
            .get("forced")
            .and_then(item_nbt::int_of)
            .is_some_and(|v| v != 0),
    })
}

fn encode_respawn(root: &mut Compound, respawn: Option<&composter_world::persist::RespawnData>) {
    match respawn {
        None => {
            root.0.remove("respawn");
        }
        Some(r) => {
            let mut c = match root.get("respawn") {
                Some(Tag::Compound(c)) => c.clone(),
                _ => Compound::new(),
            };
            c.insert("dimension", r.dimension.key());
            c.insert("pos", Tag::IntArray(vec![r.pos.x, r.pos.y, r.pos.z]));
            c.insert("yaw", r.yaw);
            c.insert("pitch", r.pitch);
            if r.forced {
                c.insert("forced", true);
            } else {
                c.0.remove("forced");
            }
            root.insert("respawn", c);
        }
    }
}

fn decode_experience(root: &Compound) -> Experience {
    let int = |key: &str| {
        root.get(key)
            .and_then(item_nbt::int_of)
            .map_or(0, |v| v.clamp(0, i64::from(i32::MAX)) as i32)
    };
    Experience {
        level: int("XpLevel"),
        progress: root
            .get("XpP")
            .and_then(number)
            .filter(|p| p.is_finite())
            .map_or(0.0, |p| p.clamp(0.0, 1.0)) as f32,
        total: int("XpTotal"),
        seed: root
            .get("XpSeed")
            .and_then(item_nbt::int_of)
            .map_or(0, |v| v as i32),
        score: int("Score"),
    }
}

fn decode_recipe_book(root: &Compound) -> RecipeBook {
    let Some(Tag::Compound(book)) = root.get("recipeBook") else {
        return RecipeBook::default();
    };
    let names = |field| match book.get(field) {
        Some(Tag::List(list)) => list
            .iter()
            .filter_map(Tag::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Default::default(),
    };
    let flag = |field: &str| matches!(book.get(field), Some(Tag::Byte(b)) if *b != 0);
    let mut settings = [(false, false); 4];
    for (setting, (open, filtering)) in settings.iter_mut().zip(RECIPE_BOOK_FLAGS) {
        *setting = (flag(open), flag(filtering));
    }
    let mut furnace_tabs = [None; 3];
    if let Some(Tag::IntArray(values)) = book.get("mcs:bedrock_furnace_tabs") {
        for (target, pair) in furnace_tabs.iter_mut().zip(values.as_chunks::<2>().0.iter()) {
            if (0..=5).contains(&pair[0]) && (0..=2).contains(&pair[1]) {
                *target = Some((pair[0] as u8, pair[1] as u8));
            }
        }
    }
    RecipeBook {
        furnace_tabs,
        known: names("recipes"),
        highlighted: names("toBeDisplayed"),
        settings,
    }
}

/// The RecipeBookSettings fields of the crafting, furnace, blast furnace and smoker books.
const RECIPE_BOOK_FLAGS: [(&str, &str); 4] = [
    ("isGuiOpen", "isFilteringCraftable"),
    ("isFurnaceGuiOpen", "isFurnaceFilteringCraftable"),
    (
        "isBlastingFurnaceGuiOpen",
        "isBlastingFurnaceFilteringCraftable",
    ),
    ("isSmokerGuiOpen", "isSmokerFilteringCraftable"),
];

fn encode_recipe_book(root: &mut Compound, data: &RecipeBook) {
    if root.get("recipeBook").is_none() && *data == RecipeBook::default() {
        return;
    }
    let mut book = match root.0.remove("recipeBook") {
        Some(Tag::Compound(book)) => book,
        _ => Compound::new(),
    };
    let list = |names: &std::collections::BTreeSet<String>| {
        Tag::List(names.iter().cloned().map(Tag::String).collect())
    };
    book.insert("recipes", list(&data.known));
    book.insert("toBeDisplayed", list(&data.highlighted));
    for ((open, filtering), (open_field, filtering_field)) in
        data.settings.iter().zip(RECIPE_BOOK_FLAGS)
    {
        book.insert(open_field, Tag::bool(*open));
        book.insert(filtering_field, Tag::bool(*filtering));
    }
    if data.furnace_tabs.iter().any(Option::is_some) {
        let tabs = data.furnace_tabs.iter().flat_map(|choice| match choice {
            Some((tab, layout)) => [i32::from(*tab), i32::from(*layout)],
            None => [-1, -1],
        }).collect();
        book.insert("mcs:bedrock_furnace_tabs", Tag::IntArray(tabs));
    } else {
        book.0.remove("mcs:bedrock_furnace_tabs");
    }
    root.insert("recipeBook", book);
}

fn doubles(values: [f64; 3]) -> Tag {
    Tag::List(values.iter().map(|v| Tag::Double(*v)).collect())
}

/// Merges `data` into `root` (an existing player file or an empty compound).
pub(crate) fn encode_player(root: &mut Compound, uuid: Uuid, data: &PlayerData) {
    encode_recipe_book(root, &data.recipe_book);
    if data.bedrock_fog.is_empty() {
        root.0.remove("mcs:bedrock_fog");
    } else {
        let layers = data.bedrock_fog.iter().take(16).map(|(id, key)| {
            Tag::Compound(Compound::new()
                .with("id", Tag::String(id.clone()))
                .with("key", Tag::String(key.clone())))
        }).collect();
        root.insert("mcs:bedrock_fog", Tag::List(layers));
    }
    root.insert("DataVersion", DATA_VERSION);
    root.insert(
        "Pos",
        doubles([data.position.x, data.position.y, data.position.z]),
    );
    root.insert(
        "Rotation",
        Tag::List(vec![
            Tag::Float(data.rotation.yaw),
            Tag::Float(data.rotation.pitch),
        ]),
    );
    root.insert("playerGameType", game_mode_id(data.game_mode));
    let mut abilities = root
        .get("abilities")
        .and_then(Tag::as_compound)
        .cloned()
        .unwrap_or_default();
    abilities.insert("flying", data.flying);
    root.insert("abilities", abilities);
    root.insert("Health", data.health);
    root.insert(
        "Air",
        Tag::Short(data.air_supply.clamp(MIN_AIR_SUPPLY, MAX_AIR_SUPPLY)),
    );
    if data.ticks_frozen > 0 {
        root.insert("TicksFrozen", data.ticks_frozen);
    } else {
        root.0.remove("TicksFrozen");
    }
    root.insert("XpLevel", data.experience.level.max(0));
    root.insert("XpP", data.experience.progress.clamp(0.0, 1.0));
    root.insert("XpTotal", data.experience.total.max(0));
    root.insert("XpSeed", data.experience.seed);
    root.insert("Score", data.experience.score.max(0));
    root.insert("foodLevel", i32::from(data.food));
    root.insert("foodSaturationLevel", data.saturation);
    root.insert("SelectedItemSlot", i32::from(data.held_slot.min(8)));
    encode_respawn(root, data.respawn.as_ref());
    if data.warden_spawn_tracker == Default::default() {
        root.0.remove("warden_spawn_tracker");
    } else {
        let t = data.warden_spawn_tracker;
        let mut tracker = Compound::new();
        tracker.insert(
            "ticks_since_last_warning",
            t.ticks_since_last_warning.max(0),
        );
        tracker.insert("warning_level", t.warning_level.clamp(0, 4));
        tracker.insert("cooldown_ticks", t.cooldown_ticks.max(0));
        root.insert("warden_spawn_tracker", Tag::Compound(tracker));
    }
    if data.attributes.is_empty() {
        root.0.remove("attributes");
    } else {
        let list = data
            .attributes
            .iter()
            .map(|a| {
                let mut c = Compound::new();
                c.insert("id", a.id.as_str());
                c.insert("base", a.base);
                if !a.modifiers.is_empty() {
                    let mods = a
                        .modifiers
                        .iter()
                        .map(|(id, amount, op)| {
                            let mut m = Compound::new();
                            m.insert("id", id.as_str());
                            m.insert("amount", *amount);
                            m.insert(
                                "operation",
                                match op {
                                    1 => "add_multiplied_base",
                                    2 => "add_multiplied_total",
                                    _ => "add_value",
                                },
                            );
                            Tag::Compound(m)
                        })
                        .collect();
                    c.insert("modifiers", Tag::List(mods));
                }
                Tag::Compound(c)
            })
            .collect();
        root.insert("attributes", Tag::List(list));
    }
    for (key, shoulder) in ["ShoulderEntityLeft", "ShoulderEntityRight"]
        .into_iter()
        .zip(&data.shoulder_entities)
    {
        match shoulder {
            Some(entity) => {
                root.insert(key, Tag::Compound(crate::entity_nbt::entity_to_nbt(entity)));
            }
            None => {
                root.0.remove(key);
            }
        }
    }
    if data.seen_credits {
        root.insert("seenCredits", Tag::Byte(1));
    } else {
        root.0.remove("seenCredits");
    }
    if data.time_since_rest == 0 {
        root.0.remove("mcs:time_since_rest");
    } else {
        root.insert(
            "mcs:time_since_rest",
            i32::try_from(data.time_since_rest).unwrap_or(i32::MAX),
        );
    }
    if data.effects.is_empty() {
        root.0.remove("active_effects");
    } else {
        root.insert(
            "active_effects",
            composter_data::alchemy::effects_to_nbt(&data.effects),
        );
    }

    // Defaults for the keys a vanilla player file always has, only for new files.
    if root.get("Motion").is_none() {
        root.insert("Motion", doubles([0.0; 3]));
    }
    root.insert("Dimension", data.dimension.key());
    if root.get("UUID").is_none() {
        let n = uuid.as_u128();
        root.insert(
            "UUID",
            Tag::IntArray(vec![
                (n >> 96) as i32,
                (n >> 64) as i32,
                (n >> 32) as i32,
                n as i32,
            ]),
        );
    }
    if root.get("OnGround").is_none() {
        root.insert("OnGround", false);
    }
    if root.get("Fire").is_none() {
        root.insert("Fire", 0i16);
    }
    if root.get("fall_distance").is_none() {
        root.insert("fall_distance", 0.0f64);
    }

    // Inventory: slots 0..=35 in `Inventory`, 36..=40 in `equipment`. Entries of one slot
    // after the first are ignored.
    let mut main: Vec<(usize, &ItemStack)> = Vec::new();
    let mut worn: Vec<(&str, &ItemStack)> = Vec::new();
    let mut seen = [false; 41];
    for (slot, stack) in &data.inventory {
        let slot = usize::from(*slot);
        if slot > 40 || std::mem::replace(&mut seen[slot], true) {
            continue;
        }
        if slot < 36 {
            main.push((slot, stack));
        } else if let Some((name, _)) = EQUIPMENT.iter().find(|(_, s)| usize::from(*s) == slot) {
            worn.push((name, stack));
        }
    }
    let previous_main = item_nbt::previous_by_slot(root.get("Inventory"));
    let inventory =
        item_nbt::encode_slot_list_keeping(root.get("Inventory"), 36, &main, &previous_main);
    let previous_equipment = match root.get("equipment") {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    let mut equipment = previous_equipment.clone();
    for (name, _) in EQUIPMENT {
        equipment.0.remove(name);
    }
    for (name, stack) in worn {
        let previous = previous_equipment.get(name).and_then(Tag::as_compound);
        if let Some(c) = item_nbt::encode_stack(stack, previous) {
            equipment.insert(name, c);
        }
    }
    // An equipment entry that cannot be modelled (modded item, malformed stack) is kept
    // as it is unless a stack now occupies that slot.
    for (name, _) in EQUIPMENT {
        if equipment.get(name).is_none()
            && let Some(old) = previous_equipment.get(name)
            && item_nbt::decode_stack(old).is_err()
        {
            equipment.insert(name, old.clone());
        }
    }
    root.insert("Inventory", inventory);
    let mut ender: Vec<(usize, &ItemStack)> = Vec::new();
    let mut ender_seen = [false; 27];
    for (slot, stack) in &data.ender_items {
        let slot = usize::from(*slot);
        if slot < 27 && !std::mem::replace(&mut ender_seen[slot], true) {
            ender.push((slot, stack));
        }
    }
    if ender.is_empty() && root.get("EnderItems").is_none() {
        // Nothing to write; vanilla keeps an empty list, so do the same.
    }
    let previous_ender = item_nbt::previous_by_slot(root.get("EnderItems"));
    let ender_list =
        item_nbt::encode_slot_list_keeping(root.get("EnderItems"), 27, &ender, &previous_ender);
    root.insert("EnderItems", ender_list);
    if equipment.is_empty() {
        root.0.remove("equipment");
    } else {
        root.insert("equipment", equipment);
    }
}

// ---------------------------------------------------------------------------------------------
// World
// ---------------------------------------------------------------------------------------------

fn block_coord(v: f64) -> i32 {
    v.floor().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

fn minimal_level_data(name: &str, mode: GameMode) -> Compound {
    Compound::new()
        .with("version", LEVEL_FORMAT_VERSION)
        .with("LevelName", name)
        .with("GameType", game_mode_id(mode))
        .with("allowCommands", false)
        .with("initialized", true)
        .with("WasModded", false)
        .with("ServerBrands", Tag::List(vec![Tag::string("mcs")]))
        .with(
            "difficulty_settings",
            Compound::new()
                .with("difficulty", "normal")
                .with("hardcore", false)
                .with("locked", false),
        )
        .with(
            "DataPacks",
            Compound::new()
                .with("Enabled", Tag::List(vec![Tag::string("vanilla")]))
                .with("Disabled", Tag::List(Vec::new())),
        )
        .with(
            "enabled_features",
            Tag::List(vec![Tag::string("minecraft:vanilla")]),
        )
}

/// `dimensions` of `worldgen/world_preset/normal.json`: noise generators for the overworld,
/// the nether and the end. `WorldDimensions` throws when there is no overworld entry.
fn default_dimensions() -> Compound {
    let noise = |dimension_type: &str, biome_source: Compound, settings: &str| {
        Compound::new().with("type", dimension_type).with(
            "generator",
            Compound::new()
                .with("type", "minecraft:noise")
                .with("biome_source", biome_source)
                .with("settings", settings),
        )
    };
    let multi_noise = |preset: &str| {
        Compound::new()
            .with("type", "minecraft:multi_noise")
            .with("preset", preset)
    };
    Compound::new()
        .with(
            "minecraft:overworld",
            noise(
                "minecraft:overworld",
                multi_noise("minecraft:overworld"),
                "minecraft:overworld",
            ),
        )
        .with(
            "minecraft:the_nether",
            noise(
                "minecraft:the_nether",
                multi_noise("minecraft:nether"),
                "minecraft:nether",
            ),
        )
        .with(
            "minecraft:the_end",
            noise(
                "minecraft:the_end",
                Compound::new().with("type", "minecraft:the_end"),
                "minecraft:end",
            ),
        )
}

/// Merges the modelled level data into `root` (the whole `level.dat` root).
/// `Data.DataPacks` of `level.dat`.
fn decode_datapacks(level: &Compound) -> Option<composter_world::persist::DataPackSelection> {
    let packs = level.get("Data")?.as_compound()?.get("DataPacks")?.as_compound()?;
    let names = |key: &str| -> Vec<String> {
        match packs.get(key) {
            Some(Tag::List(list)) => list.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect(),
            _ => Vec::new(),
        }
    };
    Some(composter_world::persist::DataPackSelection {
        enabled: names("Enabled"),
        disabled: names("Disabled"),
    })
}

/// Writes the pack selection into `DataPacks`. Pack ids this server does not manage (the built-in
/// feature packs such as `bundle`) stay where the file had them.
fn encode_datapacks(d: &mut Compound, selection: &composter_world::persist::DataPackSelection, managed: impl Fn(&str) -> bool) {
    let old = d.get("DataPacks").and_then(Tag::as_compound).cloned().unwrap_or_default();
    let previous = |key: &str| -> Vec<String> {
        match old.get(key) {
            Some(Tag::List(list)) => list.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect(),
            _ => Vec::new(),
        }
    };
    let mut enabled = selection.enabled.clone();
    for (index, id) in previous("Enabled").into_iter().enumerate() {
        if !managed(&id) && !enabled.contains(&id) {
            enabled.insert(index.min(enabled.len()), id);
        }
    }
    let mut disabled = selection.disabled.clone();
    for id in previous("Disabled") {
        if !managed(&id) && !disabled.contains(&id) && !enabled.contains(&id) {
            disabled.push(id);
        }
    }
    let names = |list: Vec<String>| Tag::List(list.into_iter().map(Tag::string).collect());
    let mut packs = old;
    packs.insert("Enabled", names(enabled));
    packs.insert("Disabled", names(disabled));
    d.insert("DataPacks", packs);
}

fn encode_level(
    root: &mut Compound,
    data: &WorldData,
    world_name: &str,
    initial_mode: GameMode,
    active_mode: Option<GameMode>,
) {
    let mut d = match root.get("Data") {
        Some(Tag::Compound(c)) => c.clone(),
        _ => minimal_level_data(world_name, initial_mode),
    };
    if let Some(mode) = active_mode {
        d.insert("GameType", game_mode_id(mode));
    }
    let mut settings = d
        .get("difficulty_settings")
        .and_then(Tag::as_compound)
        .cloned()
        .unwrap_or_default();
    settings.insert("difficulty", data.difficulty.name());
    settings.insert("locked", Tag::bool(data.difficulty_locked));
    if let Some(hardcore) = data.hardcore {
        settings.insert("hardcore", Tag::bool(hardcore));
    }
    d.insert("difficulty_settings", settings);
    d.insert("DataVersion", DATA_VERSION);
    if let Some(selection) = &data.datapacks {
        // MCS manages the built-in pack and the folders and archives of `datapacks/`.
        encode_datapacks(&mut d, selection, |id| id == "vanilla" || id.starts_with("file/"));
    }
    d.insert("Time", data.world_age.min(i64::MAX as u64) as i64);
    d.insert("mcs:next_tick_order", data.next_tick_order as i64);
    d.insert("LastPlayed", now_millis());
    d.insert(
        "Version",
        Compound::new()
            .with("Name", "26.3")
            .with("Id", DATA_VERSION)
            .with("Snapshot", false)
            .with("Series", "main"),
    );
    let mut history: Vec<Tag> = match d.get("version_history") {
        Some(Tag::List(l)) => l.clone(),
        _ => Vec::new(),
    };
    if !matches!(history.last(), Some(Tag::Int(v)) if *v == DATA_VERSION) {
        history.push(Tag::Int(DATA_VERSION));
    }
    d.insert("version_history", Tag::List(history));
    let mut spawn = match d.get("spawn") {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    spawn.insert(
        "pos",
        Tag::IntArray(vec![
            block_coord(data.spawn.x),
            block_coord(data.spawn.y),
            block_coord(data.spawn.z),
        ]),
    );
    spawn.insert("dimension", data.spawn_dimension.as_str());
    spawn.insert("yaw", data.spawn_rotation.yaw);
    spawn.insert("pitch", data.spawn_rotation.pitch);
    d.insert("spawn", spawn);
    root.insert("Data", d);
}

/// `WeatherData` (`data/minecraft/weather.dat`). A world that still keeps the weather in
/// `level.dat` (`clearWeatherTime`, `rainTime`, `thunderTime`, `raining`, `thundering`, the
/// layout before 26.x) is read from there until the first save writes the new file.
fn decode_weather(file: Option<Compound>, level: Option<&Compound>) -> WeatherState {
    let (source, names) = match (&file, level) {
        (Some(root), _) => (
            root.get("data").and_then(Tag::as_compound),
            [
                "clear_weather_time",
                "rain_time",
                "thunder_time",
                "raining",
                "thundering",
            ],
        ),
        (None, Some(root)) => (
            root.get("Data").and_then(Tag::as_compound),
            [
                "clearWeatherTime",
                "rainTime",
                "thunderTime",
                "raining",
                "thundering",
            ],
        ),
        (None, None) => (None, [""; 5]),
    };
    let Some(source) = source else {
        return WeatherState::default();
    };
    let int = |key: &str| {
        source.get(key).and_then(item_nbt::int_of).map_or(0, |v| {
            v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        })
    };
    let flag = |key: &str| {
        source
            .get(key)
            .and_then(item_nbt::int_of)
            .is_some_and(|v| v != 0)
    };
    WeatherState {
        clear_weather_time: int(names[0]),
        rain_time: int(names[1]),
        thunder_time: int(names[2]),
        raining: flag(names[3]),
        thundering: flag(names[4]),
    }
}

fn encode_weather(data: &mut Compound, weather: &WeatherState) {
    data.insert("clear_weather_time", weather.clear_weather_time);
    data.insert("rain_time", weather.rain_time);
    data.insert("thunder_time", weather.thunder_time);
    data.insert("raining", weather.raining);
    data.insert("thundering", weather.thundering);
}

/// `GameRuleMap` (`data/minecraft/game_rules.dat`): `minecraft:<rule>` -> byte/int. Unknown
/// names and mistyped or out-of-range values keep the default.
fn decode_game_rules(file: Option<Compound>) -> Option<composter_world::gamerules::GameRules> {
    use composter_world::gamerules::{GameRules, Rule, RuleValue};
    let mut rules = GameRules::default();
    let data = file.as_ref()?.get("data").and_then(Tag::as_compound)?;
    for rule in Rule::ALL {
        let Some(tag) = data.get(&format!("minecraft:{}", rule.name())) else {
            continue;
        };
        let value = match (tag, rule.is_bool()) {
            (Tag::Byte(b), true) => RuleValue::Bool(*b != 0),
            (Tag::Int(i), false) => RuleValue::Int(*i),
            _ => continue,
        };
        rules.set(*rule, value);
    }
    Some(rules)
}

fn encode_game_rules(data: &mut Compound, rules: &composter_world::gamerules::GameRules) {
    use composter_world::gamerules::RuleValue;
    for (rule, value) in rules.iter() {
        let key = format!("minecraft:{}", rule.name());
        match value {
            RuleValue::Bool(b) => data.insert(key, b),
            RuleValue::Int(i) => data.insert(key, i),
        };
    }
}

fn scoreboard_file_name() -> &'static str {
    "scoreboard.dat"
}

/// `ScoreboardSaveData` (`data/minecraft/scoreboard.dat`).
fn decode_scoreboard(file: Option<Compound>) -> Option<composter_world::scoreboard::Scoreboard> {
    use composter_world::scoreboard::{
        COLORS, Collision, Objective, RenderType, Score, Scoreboard, Team, Visibility,
    };
    let data = file.as_ref()?.get("data").and_then(Tag::as_compound)?;
    let text = |c: &Compound, key: &str| c.get(key).and_then(Tag::as_str).map(str::to_owned);
    let flag = |c: &Compound, key: &str, default: bool| match c.get(key) {
        Some(Tag::Byte(b)) => *b != 0,
        _ => default,
    };
    let list = |key: &str| match data.get(key) {
        Some(Tag::List(l)) => l.clone(),
        _ => Vec::new(),
    };
    let mut board = Scoreboard::default();
    for tag in list("Objectives") {
        let Some(c) = tag.as_compound() else { continue };
        let Some(name) = text(c, "Name") else {
            continue;
        };
        board.objectives.push(Objective {
            display_name: c
                .get("DisplayName")
                .map(item_nbt::flatten_text)
                .unwrap_or_else(|| name.clone()),
            criteria: text(c, "CriteriaName").unwrap_or_else(|| "dummy".into()),
            render: text(c, "RenderType")
                .and_then(|r| RenderType::parse(&r))
                .unwrap_or_default(),
            auto_update: flag(c, "display_auto_update", false),
            name,
        });
    }
    for tag in list("PlayerScores") {
        let Some(c) = tag.as_compound() else { continue };
        let (Some(holder), Some(objective)) = (text(c, "Name"), text(c, "Objective")) else {
            continue;
        };
        let value = match c.get("Score") {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        };
        board.scores.entry(holder).or_default().insert(
            objective,
            Score {
                value,
                locked: flag(c, "Locked", false),
            },
        );
    }
    if let Some(slots) = data.get("DisplaySlots").and_then(Tag::as_compound) {
        for slot in composter_world::scoreboard::DISPLAY_SLOTS {
            if let Some(objective) = text(slots, slot) {
                board.display.insert((*slot).to_owned(), objective);
            }
        }
    }
    for tag in list("Teams") {
        let Some(c) = tag.as_compound() else { continue };
        let Some(name) = text(c, "Name") else {
            continue;
        };
        let mut team = Team::new(&name);
        team.display_name = c
            .get("DisplayName")
            .map(item_nbt::flatten_text)
            .unwrap_or(name);
        team.color = text(c, "TeamColor")
            .and_then(|n| COLORS.iter().find(|(c, _)| *c == n).map(|(c, _)| *c));
        team.friendly_fire = flag(c, "AllowFriendlyFire", true);
        team.see_friendly_invisibles = flag(c, "SeeFriendlyInvisibles", true);
        team.prefix = c
            .get("MemberNamePrefix")
            .map(item_nbt::flatten_text)
            .unwrap_or_default();
        team.suffix = c
            .get("MemberNameSuffix")
            .map(item_nbt::flatten_text)
            .unwrap_or_default();
        team.name_tag_visibility = text(c, "NameTagVisibility")
            .and_then(|v| Visibility::parse(&v))
            .unwrap_or_default();
        team.death_message_visibility = text(c, "DeathMessageVisibility")
            .and_then(|v| Visibility::parse(&v))
            .unwrap_or_default();
        team.collision = text(c, "CollisionRule")
            .and_then(|v| Collision::parse(&v))
            .unwrap_or_default();
        if let Some(Tag::List(players)) = c.get("Players") {
            team.members = players
                .iter()
                .filter_map(|p| p.as_str().map(str::to_owned))
                .collect();
        }
        board.teams.push(team);
    }
    Some(board)
}

fn scoreboard_entries<'a>(data: &'a Compound, key: &str) -> impl Iterator<Item = &'a Compound> {
    let items = match data.get(key) {
        Some(Tag::List(items)) => items.as_slice(),
        _ => &[],
    };
    items.iter().filter_map(Tag::as_compound)
}

/// Keep the original component when the core's plain-text representation has not changed.
fn update_saved_component(data: &mut Compound, key: &str, text: &str) {
    if !data
        .get(key)
        .is_some_and(|tag| item_nbt::flatten_text(tag) == text)
    {
        data.insert(key, text);
    }
}

fn encode_scoreboard(data: &mut Compound, board: &composter_world::scoreboard::Scoreboard) {
    use std::collections::HashMap;

    let previous_objectives: HashMap<_, _> = scoreboard_entries(data, "Objectives")
        .filter_map(|entry| Some((entry.get_str("Name")?, entry)))
        .collect();
    let objectives = board
        .objectives
        .iter()
        .map(|o| {
            let mut c = previous_objectives
                .get(o.name.as_str())
                .map(|entry| (*entry).clone())
                .unwrap_or_default();
            update_saved_component(&mut c, "DisplayName", &o.display_name);
            Tag::Compound(
                c.with("Name", o.name.as_str())
                    .with("CriteriaName", o.criteria.as_str())
                    .with("RenderType", o.render.name())
                    .with("display_auto_update", o.auto_update),
            )
        })
        .collect();
    let previous_scores: HashMap<_, _> = scoreboard_entries(data, "PlayerScores")
        .filter_map(|entry| Some(((entry.get_str("Name")?, entry.get_str("Objective")?), entry)))
        .collect();
    let mut scores = Vec::new();
    for (holder, per) in &board.scores {
        for (objective, score) in per {
            let c = previous_scores
                .get(&(holder.as_str(), objective.as_str()))
                .map(|entry| (*entry).clone())
                .unwrap_or_default()
                .with("Name", holder.as_str())
                .with("Objective", objective.as_str())
                .with("Score", score.value)
                .with("Locked", score.locked);
            scores.push(Tag::Compound(c));
        }
    }
    let mut slots = Compound::new();
    for (slot, objective) in &board.display {
        slots.insert(slot.as_str(), objective.as_str());
    }
    let previous_teams: HashMap<_, _> = scoreboard_entries(data, "Teams")
        .filter_map(|entry| Some((entry.get_str("Name")?, entry)))
        .collect();
    let teams = board
        .teams
        .iter()
        .map(|t| {
            let mut c = previous_teams
                .get(t.name.as_str())
                .map(|entry| (*entry).clone())
                .unwrap_or_default();
            update_saved_component(&mut c, "DisplayName", &t.display_name);
            update_saved_component(&mut c, "MemberNamePrefix", &t.prefix);
            update_saved_component(&mut c, "MemberNameSuffix", &t.suffix);
            let mut c = c
                .with("Name", t.name.as_str())
                .with("AllowFriendlyFire", t.friendly_fire)
                .with("SeeFriendlyInvisibles", t.see_friendly_invisibles)
                .with("NameTagVisibility", t.name_tag_visibility.name())
                .with("DeathMessageVisibility", t.death_message_visibility.name())
                .with("CollisionRule", t.collision.name())
                .with(
                    "Players",
                    Tag::List(t.members.iter().map(Tag::string).collect()),
                );
            if let Some(color) = t.color {
                c.insert("TeamColor", color);
            } else {
                c.0.remove("TeamColor");
            }
            Tag::Compound(c)
        })
        .collect();
    data.insert("Objectives", Tag::List(objectives));
    data.insert("PlayerScores", Tag::List(scores));
    data.insert("DisplaySlots", slots);
    data.insert("Teams", Tag::List(teams));
}

/// `WanderingTraderData` (`data/minecraft/wandering_trader.dat`): `spawn_delay` and
/// `spawn_chance`. A missing or non-int field keeps its default (24000 and 25).
fn decode_wandering_trader(file: Option<Compound>) -> Option<(i32, i32)> {
    let data = file.as_ref()?.get("data").and_then(Tag::as_compound)?;
    let int = |key: &str, default: i32| match data.get(key) {
        Some(Tag::Int(v)) => *v,
        _ => default,
    };
    Some((int("spawn_delay", 24_000), int("spawn_chance", 25)))
}

/// `TimerQueue` (`data/minecraft/scheduled_events.dat`): `events`, each `trigger_time`, `id` and a
/// `callback` of `type` `minecraft:function` or `minecraft:function_tag` with the target `id`.
/// An entry that is missing a part or names another callback is dropped, like the codec does.
fn decode_scheduled_events(file: Option<Compound>) -> Option<Vec<composter_world::persist::ScheduledEvent>> {
    use composter_world::persist::ScheduledEvent;
    let data = file.as_ref()?.get("data").and_then(Tag::as_compound)?;
    let Some(Tag::List(list)) = data.get("events") else {
        return Some(Vec::new());
    };
    let mut events = Vec::new();
    for tag in list {
        let Some(event) = tag.as_compound() else { continue };
        let Some(Tag::Long(trigger_time)) = event.get("trigger_time") else {
            continue;
        };
        let Some(id) = event.get("id").and_then(Tag::as_str) else {
            continue;
        };
        let Some(callback) = event.get("callback").and_then(Tag::as_compound) else {
            continue;
        };
        let Some(callback_id) = callback.get("id").and_then(Tag::as_str) else {
            continue;
        };
        let tag = match callback.get("type").and_then(Tag::as_str) {
            Some("minecraft:function" | "function") => false,
            Some("minecraft:function_tag" | "function_tag") => true,
            _ => continue,
        };
        events.push(ScheduledEvent {
            trigger_time: *trigger_time,
            id: id.to_owned(),
            tag,
            callback_id: callback_id.to_owned(),
        });
    }
    Some(events)
}

fn encode_scheduled_events(data: &mut Compound, events: &[composter_world::persist::ScheduledEvent]) {
    let list = events
        .iter()
        .map(|event| {
            let mut callback = Compound::new();
            callback.insert(
                "type",
                if event.tag { "minecraft:function_tag" } else { "minecraft:function" },
            );
            callback.insert("id", event.callback_id.as_str());
            let mut entry = Compound::new();
            entry.insert("trigger_time", event.trigger_time);
            entry.insert("id", event.id.as_str());
            entry.insert("callback", callback);
            Tag::Compound(entry)
        })
        .collect();
    data.insert("events", Tag::List(list));
}

/// `CustomBossEvents` (`data/minecraft/custom_boss_events.dat`): id -> bar.
fn decode_bossbars(file: Option<Compound>) -> Option<Vec<composter_world::scoreboard::CustomBar>> {
    use composter_world::scoreboard::CustomBar;
    let data = file.as_ref()?.get("data").and_then(Tag::as_compound)?;
    let mut bars = Vec::new();
    for (id, tag) in data.0.iter() {
        let Some(c) = tag.as_compound() else { continue };
        let text = |k: &str| c.get(k).and_then(Tag::as_str).map(str::to_owned);
        let int = |k: &str, d: i32| match c.get(k) {
            Some(Tag::Int(v)) => *v,
            _ => d,
        };
        let flag = |k: &str, d: bool| match c.get(k) {
            Some(Tag::Byte(b)) => *b != 0,
            _ => d,
        };
        let name = c
            .get("Name")
            .map(item_nbt::flatten_text)
            .unwrap_or_else(|| id.to_string());
        let mut bar = CustomBar::new(id, &name);
        bar.color = text("Color").unwrap_or_else(|| "white".into());
        bar.overlay = text("Overlay").unwrap_or_else(|| "progress".into());
        bar.value = int("Value", 0);
        bar.max = int("Max", 100);
        bar.visible = flag("Visible", false);
        bar.darken_screen = flag("DarkenScreen", false);
        bar.play_music = flag("PlayBossMusic", false);
        bar.create_fog = flag("CreateWorldFog", false);
        if let Some(Tag::List(players)) = c.get("Players") {
            bar.players = players.iter().filter_map(uuid_from_tag).collect();
        }
        bars.push(bar);
    }
    Some(bars)
}

fn encode_bossbars(data: &mut Compound, bars: &[composter_world::scoreboard::CustomBar]) {
    let previous = std::mem::take(&mut data.0);
    for b in bars {
        let mut c = previous
            .get(b.id.as_str())
            .and_then(Tag::as_compound)
            .cloned()
            .unwrap_or_default();
        update_saved_component(&mut c, "Name", &b.name);
        let c = c
            .with("Color", b.color.as_str())
            .with("Overlay", b.overlay.as_str())
            .with("Value", b.value)
            .with("Max", b.max)
            .with("Visible", b.visible)
            .with("DarkenScreen", b.darken_screen)
            .with("PlayBossMusic", b.play_music)
            .with("CreateWorldFog", b.create_fog)
            .with(
                "Players",
                Tag::List(b.players.iter().map(|u| uuid_to_tag(*u)).collect()),
            );
        data.insert(b.id.as_str(), c);
    }
}

fn uuid_to_tag(uuid: Uuid) -> Tag {
    let n = uuid.as_u128();
    Tag::IntArray(vec![
        (n >> 96) as u32 as i32,
        (n >> 64) as u32 as i32,
        (n >> 32) as u32 as i32,
        n as u32 as i32,
    ])
}

fn uuid_from_tag(tag: &Tag) -> Option<Uuid> {
    let Tag::IntArray(a) = tag else {
        return None;
    };
    let [a, b, c, d] = a.as_slice() else {
        return None;
    };
    Some(Uuid::from_u128(
        (u128::from(*a as u32) << 96)
            | (u128::from(*b as u32) << 64)
            | (u128::from(*c as u32) << 32)
            | u128::from(*d as u32),
    ))
}

/// `EnderDragonFight.CODEC` (`data/minecraft/ender_dragon_fight.dat`); `None` when the file
/// does not exist yet.
fn decode_end_fight(file: Option<Compound>) -> Option<composter_world::persist::EndFightData> {
    let root = file?;
    let data = root.get("data").and_then(Tag::as_compound)?;
    let flag = |key: &str, default: bool| {
        data.get(key)
            .and_then(item_nbt::int_of)
            .map_or(default, |v| v != 0)
    };
    let position = |key: &str| match data.get(key) {
        Some(Tag::IntArray(a)) if a.len() == 3 => Some([a[0], a[1], a[2]]),
        _ => None,
    };
    let gateways = match data.get("gateways") {
        Some(Tag::List(list)) => list
            .iter()
            .filter_map(|t| item_nbt::int_of(t).map(|v| v as i32))
            .collect(),
        Some(Tag::IntArray(a)) => a.clone(),
        _ => Vec::new(),
    };
    let respawn_crystals = match data.get("respawn_crystals") {
        Some(Tag::List(list)) => list.iter().filter_map(uuid_from_tag).collect(),
        _ => Vec::new(),
    };
    Some(composter_world::persist::EndFightData {
        needs_state_scanning: flag("needs_state_scanning", true),
        dragon_killed: flag("dragon_killed", false),
        previously_killed: flag("previously_killed", false),
        respawn_stage: data.get_str("respawn_stage").map(str::to_string),
        respawn_time: data.get_i32("respawn_time").unwrap_or(0),
        dragon_uuid: data.get("dragon_uuid").and_then(uuid_from_tag),
        exit_portal_location: position("exit_portal_location"),
        gateways,
        respawn_crystals,
    })
}

fn encode_end_fight(data: &mut Compound, fight: &composter_world::persist::EndFightData) {
    data.insert("needs_state_scanning", fight.needs_state_scanning);
    data.insert("dragon_killed", fight.dragon_killed);
    data.insert("previously_killed", fight.previously_killed);
    match &fight.respawn_stage {
        Some(stage) => {
            data.insert("respawn_stage", stage.as_str());
        }
        None => {
            data.0.remove("respawn_stage");
        }
    }
    data.insert("respawn_time", fight.respawn_time);
    match fight.dragon_uuid {
        Some(uuid) => {
            data.insert("dragon_uuid", uuid_to_tag(uuid));
        }
        None => {
            data.0.remove("dragon_uuid");
        }
    }
    match fight.exit_portal_location {
        Some([x, y, z]) => {
            data.insert("exit_portal_location", Tag::IntArray(vec![x, y, z]));
        }
        None => {
            data.0.remove("exit_portal_location");
        }
    }
    data.insert(
        "gateways",
        Tag::List(fight.gateways.iter().map(|g| Tag::Int(*g)).collect()),
    );
    data.insert(
        "respawn_crystals",
        Tag::List(
            fight
                .respawn_crystals
                .iter()
                .map(|u| uuid_to_tag(*u))
                .collect(),
        ),
    );
}

/// Validate the whole saved-data envelope again immediately before a save.
/// The 26.3 codec requires all nine settings; a malformed file must not turn
/// into defaults that silently replace the original on the next command.
fn checked_border(root: &Compound) -> Result<composter_world::persist::BorderData, StorageError> {
    let older =
        DATA_VERSION == 5023 && matches!(root.get("DataVersion"), Some(Tag::Int(5016..=5022)));
    if !older {
        check_version(root, "world_border.dat")?;
    }
    let data = root
        .get("data")
        .and_then(Tag::as_compound)
        .ok_or_else(|| corrupt("world_border.dat: missing data"))?;
    for key in ["center_x", "center_z", "size", "damage_per_block", "safe_zone", "lerp_target"] {
        if !data.get(key).and_then(number).is_some_and(f64::is_finite) {
            return Err(corrupt(format!("world_border.dat: invalid {key}")));
        }
    }
    for key in ["warning_time", "warning_blocks", "lerp_time"] {
        if data.get(key).and_then(item_nbt::int_of).is_none() {
            return Err(corrupt(format!("world_border.dat: invalid {key}")));
        }
    }
    let border = decode_border(data);
    if older {
        // VanillaBorderVersions.java checks each version and both the static
        // and interpolating cases. Never upgrade a lossy or noncanonical value.
        let mut canonical = Compound::new();
        encode_border(&mut canonical, &border);
        if canonical.0.iter().any(|(key, v)| data.get(key) != Some(v))
            || !(border.lerp_time == 0 && border.lerp_target == 0.0
                || (1.0..=composter_world::persist::BorderData::default().size)
                    .contains(&border.lerp_target))
        {
            return Err(StorageError::unsupported(None, "noncanonical old world border"));
        }
    }
    Ok(border)
}

/// `WorldBorder.Settings` (`dimensions/minecraft/<dimension>/data/minecraft/world_border.dat`):
/// the border moved out of `level.dat` into one saved-data file per dimension
/// (`LevelDatToSavedDataFileFix.extractWorldBorderToFiles`).
fn decode_border(d: &Compound) -> composter_world::persist::BorderData {
    let base = composter_world::persist::BorderData::default();
    let float = |key: &str, default: f64| {
        d.get(key)
            .and_then(number)
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    };
    let int = |key: &str, default: i64| d.get(key).and_then(item_nbt::int_of).unwrap_or(default);
    // `WorldBorder.MAX_CENTER_COORDINATE`.
    const CENTER_LIMIT: f64 = 2.999_998_4E7;
    composter_world::persist::BorderData {
        center_x: float("center_x", base.center_x).clamp(-CENTER_LIMIT, CENTER_LIMIT),
        center_z: float("center_z", base.center_z).clamp(-CENTER_LIMIT, CENTER_LIMIT),
        damage_per_block: float("damage_per_block", base.damage_per_block).max(0.0),
        safe_zone: float("safe_zone", base.safe_zone).max(0.0),
        warning_blocks: int("warning_blocks", i64::from(base.warning_blocks))
            .clamp(0, i64::from(i32::MAX)) as i32,
        warning_time: int("warning_time", i64::from(base.warning_time))
            .clamp(0, i64::from(i32::MAX)) as i32,
        size: float("size", base.size).clamp(1.0, base.size),
        lerp_time: int("lerp_time", 0).max(0),
        lerp_target: float("lerp_target", 0.0),
    }
}

fn encode_border(d: &mut Compound, b: &composter_world::persist::BorderData) {
    d.insert("center_x", b.center_x);
    d.insert("center_z", b.center_z);
    d.insert("damage_per_block", b.damage_per_block);
    d.insert("safe_zone", b.safe_zone);
    d.insert("warning_blocks", b.warning_blocks);
    d.insert("warning_time", b.warning_time);
    d.insert("size", b.size);
    d.insert("lerp_time", b.lerp_time);
    d.insert("lerp_target", b.lerp_target);
}

fn ticket_rows(path: &Path) -> Result<(Option<Compound>, Vec<Tag>), StorageError> {
    let Some(root) = read_nbt_file(path)? else {
        return Ok((None, vec![]));
    };
    // VanillaForcedVersions.java checks the 26.3 DFU schema and TicketStorage
    // codec. Only canonical, non-duplicated forced tickets can cross this
    // window; other ticket types might carry version-dependent payloads.
    let older =
        DATA_VERSION == 5023 && matches!(root.get("DataVersion"), Some(Tag::Int(5016..=5022)));
    if !older {
        check_version(&root, "chunk_tickets.dat")?;
    }
    let Some(Tag::Compound(data)) = root.get("data") else {
        return Err(corrupt("chunk_tickets.dat: missing data"));
    };
    let rows = match data.get("tickets") {
        None => vec![],
        Some(Tag::List(rows)) => rows.clone(),
        _ => return Err(corrupt("chunk_tickets.dat: invalid tickets")),
    };
    if older {
        let mut seen = std::collections::BTreeSet::new();
        for row in &rows {
            let Some(pos) = forced_position(row)? else {
                return Err(StorageError::unsupported(None, "old non-forced ticket"));
            };
            let Tag::Compound(c) = row else {
                return Err(corrupt("invalid old ticket"));
            };
            if c.len() != 3
                || !matches!(c.get("type"), Some(Tag::String(t)) if t == "minecraft:forced")
                || c.get("level") != Some(&Tag::Int(31))
                || !seen.insert((pos.x, pos.z))
            {
                return Err(StorageError::unsupported(
                    None,
                    "noncanonical old forced ticket",
                ));
            }
        }
    }
    Ok((Some(root), rows))
}

fn forced_position(row: &Tag) -> Result<Option<composter_world::ChunkPos>, StorageError> {
    let Tag::Compound(c) = row else {
        return Err(corrupt("invalid chunk ticket"));
    };
    if !matches!(c.get("type"), Some(Tag::String(t)) if t == "minecraft:forced" || t == "forced") {
        return Ok(None);
    }
    let Some(Tag::IntArray(pair)) = c.get("chunk_pos") else {
        return Err(corrupt("forced ticket without chunk_pos"));
    };
    let &[x, z] = pair.as_slice() else {
        return Err(corrupt("invalid forced chunk coordinates"));
    };
    if !(-1_875_000..1_875_000).contains(&x) || !(-1_875_000..1_875_000).contains(&z) {
        return Err(corrupt("forced chunk outside world bounds"));
    }
    Ok(Some(composter_world::ChunkPos { x, z }))
}

pub(crate) fn read_forced(path: &Path) -> Result<Vec<composter_world::ChunkPos>, StorageError> {
    let (_, rows) = ticket_rows(path)?;
    rows.iter()
        .filter_map(|row| forced_position(row).transpose())
        .collect()
}

pub(crate) fn write_forced(
    path: &Path,
    positions: &[composter_world::ChunkPos],
) -> Result<(), StorageError> {
    let (root, rows) = ticket_rows(path)?;
    let mut remaining: std::collections::BTreeSet<_> =
        positions.iter().map(|p| (p.x, p.z)).collect();
    let mut tickets = Vec::new();
    for row in rows {
        if let Some(pos) = forced_position(&row)?
            && !remaining.remove(&(pos.x, pos.z))
        {
            continue;
        }
        tickets.push(row);
    }
    for (x, z) in remaining {
        let mut c = Compound::new();
        c.insert("chunk_pos", Tag::IntArray(vec![x, z]));
        c.insert("type", "minecraft:forced");
        c.insert("level", 31i32);
        tickets.push(Tag::Compound(c));
    }
    let root = saved_data(root, |data| {
        data.insert("tickets", Tag::List(tickets));
    });
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)
            .map_err(|e| StorageError::io("creating chunk ticket directory", e))?;
    }
    atomic_file::replace(path, None, &encode_gz(&root)?)
        .map_err(|e| StorageError::io(format!("writing {}", path.display()), e))
}

/// `{data: {...}, DataVersion}` saved-data file with `update` applied to `data`.
fn saved_data(existing: Option<Compound>, update: impl FnOnce(&mut Compound)) -> Compound {
    let mut root = existing.unwrap_or_default();
    let mut data = match root.get("data") {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    update(&mut data);
    root.insert("data", data);
    root.insert("DataVersion", DATA_VERSION);
    root
}

// ---------------------------------------------------------------------------------------------
// Operators
// ---------------------------------------------------------------------------------------------

fn parse_uuid(entry: &serde_json::Value) -> Option<Uuid> {
    Uuid::parse_str(entry.get("uuid")?.as_str()?).ok()
}

fn read_ops_json(path: &Path) -> Result<Option<Vec<serde_json::Value>>, StorageError> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(StorageError::io(format!("reading {}", path.display()), e)),
    };
    if meta.len() > MAX_OPS_BYTES {
        return Err(corrupt("ops.json is unreasonably large"));
    }
    let text = fs::read_to_string(path)
        .map_err(|e| StorageError::io(format!("reading {}", path.display()), e))?;
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        // Gson reads an empty file as `null`; vanilla treats that as an empty list.
        return Ok(Some(Vec::new()));
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Array(entries)) => Ok(Some(entries)),
        Ok(serde_json::Value::Null) => Ok(Some(Vec::new())),
        Ok(_) => Err(corrupt("ops.json is not a JSON array")),
        Err(e) => Err(corrupt(format!("ops.json is not valid JSON: {e}"))),
    }
}

impl StateStorage for AnvilStateStorage {
    fn standalone_statistics(&self, uuid: Uuid) -> composter_world::persist::Statistics {
        self.read_stats(uuid)
    }

    fn load_player(&mut self, uuid: Uuid) -> Result<Option<PlayerData>, StorageError> {
        match read_nbt_file(&self.player_file(uuid))? {
            None => Ok(None),
            Some(root) => decode_player(&root).map(|mut data| {
                data.advancements = self.read_advancements(uuid);
                data.stats = self.read_stats(uuid);
                Some(data)
            }),
        }
    }

    fn save_player(&mut self, uuid: Uuid, data: &PlayerData) -> Result<(), StorageError> {
        let path = self.player_file(uuid);
        let mut root = match read_nbt_file(&path)? {
            Some(root) => {
                check_version(&root, "player file")?;
                root
            }
            None => Compound::new(),
        };
        encode_player(&mut root, uuid, data);
        let backup = path.with_extension("dat_old");
        self.write(&path, Some(&backup), &root)?;
        // Independent sidecars: invalid progress must not suppress a stats update.
        let progress = self.write_advancements(uuid, &data.advancements);
        progress.and(self.write_stats(uuid, &data.stats))
    }

    fn load_world(&mut self) -> Result<Option<WorldData>, StorageError> {
        self.read_world_data()
    }

    fn save_world(&mut self, data: &WorldData) -> Result<(), StorageError> {
        self.save_world_with_mode(data, None)
    }

    fn save_world_with_mode(
        &mut self,
        data: &WorldData,
        active_mode: Option<GameMode>,
    ) -> Result<(), StorageError> {
        // Existing files are parsed first: an unreadable one must not be overwritten.
        let level = read_nbt_file(&self.level_file())?;
        if let Some(root) = &level {
            level_data(root)?;
        }
        let seed_file = read_nbt_file(&self.seed_file())?;
        if let Some(root) = &seed_file {
            check_version(root, "world_gen_settings.dat")?;
        }
        let clocks = read_nbt_file(&self.clock_file())?;
        if let Some(root) = &clocks {
            check_same_schema_saved_data(root, "world_clocks.dat")?;
        }
        let weather_file = self.read_weather_file()?;
        // Validate a changed index before replacing any pages in this save.
        let map_index = if data.map_last_id.is_some() {
            self.read_map_index()?
        } else {
            None
        };

        // `WorldGenSettings` (`WorldOptions.CODEC`); a new file gets the dimensions of the
        // configured world preset (vanilla refuses a `dimensions` map without an overworld).
        let seed = data.seed;
        let new_seed = saved_data(seed_file.clone(), |d| {
            d.insert("seed", seed);
            if d.get("generate_structures").is_none() {
                d.insert("generate_structures", self.initial_generation.generate_structures);
            }
            if d.get("bonus_chest").is_none() {
                d.insert("bonus_chest", false);
            }
            if d.get("dimensions").is_none() {
                d.insert(
                    "dimensions",
                    self.initial_generation.dimensions(self.initial_flat_structures.as_deref()),
                );
            }
        });
        if seed_file.as_ref() != Some(&new_seed) {
            self.write(&self.seed_file(), None, &new_seed)?;
        }

        let ticks = data.time_of_day.min(i64::MAX as u64) as i64;
        let new_clocks = saved_data(clocks.clone(), |d| {
            let mut clock = match d.get(OVERWORLD_CLOCK) {
                Some(Tag::Compound(c)) => c.clone(),
                _ => Compound::new(),
            };
            clock.insert("total_ticks", ticks);
            clock.insert("paused", data.clock.paused);
            clock.insert("partial_tick", data.clock.partial_tick);
            clock.insert("rate", data.clock.rate);
            d.insert(OVERWORLD_CLOCK, clock);
        });
        if clocks.as_ref() != Some(&new_clocks) {
            self.write(&self.clock_file(), None, &new_clocks)?;
        }

        let new_weather = saved_data(weather_file.clone(), |d| encode_weather(d, &data.weather));
        if weather_file.as_ref() != Some(&new_weather) {
            self.write(&self.weather_file(), None, &new_weather)?;
        }

        if let Some(rules) = &data.game_rules {
            let rules_file = self.read_game_rules_file()?;
            let new_rules = saved_data(rules_file.clone(), |d| encode_game_rules(d, rules));
            if rules_file.as_ref() != Some(&new_rules) {
                self.write(&self.game_rules_file(), None, &new_rules)?;
            }
        }

        if let Some(board) = &data.scoreboard {
            let existing = self.read_scoreboard_file()?;
            // An untouched, empty scoreboard does not create the file.
            if existing.is_some() || !board.is_empty() {
                let new_board = saved_data(existing.clone(), |d| encode_scoreboard(d, board));
                if existing.as_ref() != Some(&new_board) {
                    self.write(&self.scoreboard_file(), None, &new_board)?;
                }
            }
        }

        if let Some(bars) = &data.bossbars {
            let existing = self.read_data_file("custom_boss_events.dat")?;
            if existing.is_some() || !bars.is_empty() {
                let new_bars = saved_data(existing.clone(), |d| encode_bossbars(d, bars));
                if existing.as_ref() != Some(&new_bars) {
                    let path = self
                        .world_dir
                        .join("data")
                        .join("minecraft")
                        .join("custom_boss_events.dat");
                    self.write(&path, None, &new_bars)?;
                }
            }
        }

        for (id, record) in &data.maps {
            let path = self.maps_dir().join(format!("{id}.dat"));
            let existing = read_nbt_file(&path)?;
            if let Some(root) = &existing
                && map_files::page(root)?.is_none()
            {
                return Err(corrupt(format!("cannot replace unreadable map {id}")));
            }
            let new = saved_data(existing.clone(), |d| crate::map_nbt::encode_map(d, record));
            if existing.as_ref() != Some(&new) {
                self.write(&path, None, &new)?;
            }
        }
        if let Some(last) = data.map_last_id {
            let path = self.maps_dir().join("last_id.dat");
            let existing = map_index;
            let new = saved_data(existing.clone(), |d| {
                d.insert("map", last);
            });
            if existing.as_ref() != Some(&new) {
                self.write(&path, None, &new)?;
            }
        }

        if let Some((delay, chance)) = data.wandering_trader {
            let existing = self.read_data_file("wandering_trader.dat")?;
            let new = saved_data(existing.clone(), |d| {
                d.insert("spawn_delay", delay);
                d.insert("spawn_chance", chance);
            });
            if existing.as_ref() != Some(&new) {
                let path = self
                    .world_dir
                    .join("data")
                    .join("minecraft")
                    .join("wandering_trader.dat");
                self.write(&path, None, &new)?;
            }
        }

        if let Some(events) = &data.scheduled_events {
            let existing = self.read_data_file("scheduled_events.dat")?;
            // No events and no file: nothing to write.
            if existing.is_some() || !events.is_empty() {
                let new = saved_data(existing.clone(), |d| encode_scheduled_events(d, events));
                if existing.as_ref() != Some(&new) {
                    let path = self
                        .world_dir
                        .join("data")
                        .join("minecraft")
                        .join("scheduled_events.dat");
                    self.write(&path, None, &new)?;
                }
            }
        }

        if let Some(raids) = &data.raids {
            let existing = self.read_data_file("raids.dat")?;
            let new = saved_data(existing.clone(), |d| raids::encode_raids(d, raids));
            if existing.as_ref() != Some(&new) {
                let path = self
                    .world_dir
                    .join("data")
                    .join("minecraft")
                    .join("raids.dat");
                self.write(&path, None, &new)?;
            }
        }

        if let Some(fight) = &data.end_fight {
            let existing = self.read_end_fight_file()?;
            let new_fight = saved_data(existing.clone(), |d| encode_end_fight(d, fight));
            if existing.as_ref() != Some(&new_fight) {
                self.write(&self.end_fight_file(), None, &new_fight)?;
            }
        }

        let mut root = level.unwrap_or_default();
        let world_name = self
            .world_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("world")
            .to_string();
        encode_level(&mut root, data, &world_name, self.initial_game_mode, active_mode);
        let backup = self.world_dir.join("level.dat_old");
        self.write(&self.level_file(), Some(&backup), &root)
    }

    fn load_border(
        &mut self,
        dim: composter_world::Dimension,
    ) -> Result<Option<composter_world::persist::BorderData>, StorageError> {
        let Some(root) = read_nbt_file(&self.border_file(dim))? else {
            return Ok(None);
        };
        checked_border(&root).map(Some)
    }

    fn save_border(
        &mut self,
        dim: composter_world::Dimension,
        data: &composter_world::persist::BorderData,
    ) -> Result<(), StorageError> {
        let path = self.border_file(dim);
        let existing = read_nbt_file(&path)?;
        if let Some(root) = &existing {
            checked_border(root)?;
        }
        let new = saved_data(existing.clone(), |d| encode_border(d, data));
        if existing.as_ref() == Some(&new) {
            return Ok(());
        }
        self.write(&path, None, &new)
    }

    fn load_access(
        &mut self,
        list: composter_world::persist::AccessList,
    ) -> Result<Vec<composter_world::persist::AccessEntry>, StorageError> {
        use composter_world::persist::AccessEntry;
        let Some(values) = read_ops_json(&self.access_file(list))? else {
            return Ok(Vec::new());
        };
        let text =
            |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_owned);
        Ok(values
            .iter()
            .map(|v| AccessEntry {
                uuid: parse_uuid(v),
                name: text(v, "name"),
                ip: text(v, "ip"),
                created: text(v, "created").unwrap_or_default(),
                source: text(v, "source").unwrap_or_default(),
                expires: text(v, "expires").unwrap_or_else(|| "forever".into()),
                reason: text(v, "reason").unwrap_or_default(),
            })
            .collect())
    }

    fn save_access(
        &mut self,
        list: composter_world::persist::AccessList,
        entries: &[composter_world::persist::AccessEntry],
    ) -> Result<(), StorageError> {
        use composter_world::persist::AccessList;
        let values: Vec<serde_json::Value> = entries
            .iter()
            .map(|e| {
                let mut o = serde_json::Map::new();
                if let Some(u) = e.uuid {
                    o.insert("uuid".into(), u.to_string().into());
                }
                if let Some(n) = &e.name {
                    o.insert("name".into(), n.clone().into());
                }
                if let Some(ip) = &e.ip {
                    o.insert("ip".into(), ip.clone().into());
                }
                if list != AccessList::Allowed {
                    o.insert("created".into(), e.created.clone().into());
                    o.insert("source".into(), e.source.clone().into());
                    o.insert("expires".into(), e.expires.clone().into());
                    o.insert("reason".into(), e.reason.clone().into());
                }
                serde_json::Value::Object(o)
            })
            .collect();
        let path = self.access_file(list);
        let mut text = serde_json::to_string_pretty(&serde_json::Value::Array(values))
            .map_err(|e| corrupt(format!("cannot encode {}: {e}", path.display())))?;
        text.push('\n');
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .map_err(|e| StorageError::io(format!("creating {}", dir.display()), e))?;
        }
        atomic_file::replace(&path, None, text.as_bytes())
            .map_err(|e| StorageError::io(format!("writing {}", path.display()), e))
    }

    fn standalone_advancements(&self, uuid: Uuid) -> composter_world::persist::AdvancementRecords {
        self.read_advancements(uuid)
    }

    fn load_ops(&mut self) -> Result<Vec<OpEntry>, StorageError> {
        let Some(entries) = read_ops_json(&self.ops_file())? else {
            return Ok(Vec::new());
        };
        let mut ops = Vec::new();
        let mut skipped = 0usize;
        for entry in &entries {
            match (
                parse_uuid(entry),
                entry.get("name").and_then(|n| n.as_str()),
            ) {
                (Some(uuid), Some(name)) => ops.push(OpEntry {
                    uuid,
                    name: name.to_string(),
                }),
                _ => skipped += 1,
            }
        }
        if skipped > 0 {
            tracing::warn!("ops.json: ignored {skipped} entr(ies) without a valid uuid and name");
        }
        Ok(ops)
    }

    fn save_ops(&mut self, ops: &[OpEntry]) -> Result<(), StorageError> {
        let path = self.ops_file();
        let existing = read_ops_json(&path)?.unwrap_or_default();
        let mut by_uuid: std::collections::HashMap<Uuid, serde_json::Value> =
            std::collections::HashMap::new();
        let mut out: Vec<serde_json::Value> = Vec::new();
        for entry in existing {
            match parse_uuid(&entry) {
                Some(uuid) if entry.get("name").is_some_and(|n| n.is_string()) => {
                    by_uuid.insert(uuid, entry);
                }
                // Not an operator entry vanilla understands; leave it alone.
                _ => out.push(entry),
            }
        }
        let mut written = std::collections::HashSet::new();
        let mut list: Vec<serde_json::Value> = Vec::new();
        for op in ops {
            if !written.insert(op.uuid) {
                continue;
            }
            let value = match by_uuid.remove(&op.uuid) {
                Some(mut existing) => {
                    if let Some(obj) = existing.as_object_mut() {
                        obj.insert("name".into(), op.name.clone().into());
                    }
                    existing
                }
                None => serde_json::json!({
                    "uuid": op.uuid.to_string(),
                    "name": op.name,
                    "level": DEFAULT_OP_LEVEL,
                    "bypassesPlayerLimit": false,
                }),
            };
            list.push(value);
        }
        list.extend(out);
        let mut text = serde_json::to_string_pretty(&serde_json::Value::Array(list))
            .map_err(|e| corrupt(format!("cannot encode ops.json: {e}")))?;
        text.push('\n');
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .map_err(|e| StorageError::io(format!("creating {}", dir.display()), e))?;
        }
        let result = match &self.hook {
            Some(hook) => atomic_file::replace_with(&path, None, text.as_bytes(), hook.as_ref()),
            None => atomic_file::replace(&path, None, text.as_bytes()),
        };
        result.map_err(|e| StorageError::io(format!("writing {}", path.display()), e))
    }
}

mod raids;

#[cfg(test)]
mod tests;

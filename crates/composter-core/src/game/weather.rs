//! Weather: the rain/thunder cycle, the `/weather` command, clients' weather state and
//! lightning bolts (`ServerLevel.advanceWeatherCycle`, `tickThunder`, `WeatherCommand`,
//! `LightningBolt` of Java 26.3).
//!
//! The overworld is the only world, so every counter lives in [`Weather`]. The counters stand
//! still while the `advance_weather` game rule is off; the rain and thunder levels still approach
//! the state.
//! Lightning sets fires on Normal and Hard, hurts and ignites what it hits and charges
//! creepers (see `tick_lightning`); rods redirect strikes (`lightning_rod.rs`); there are no
//! skeleton traps.

use std::collections::BTreeSet;

use composter_world::persist::WeatherState;
use composter_world::{BlockPos, ChunkPos, HeightmapKind, Position, Section, WORLD_MIN_Y};
use uuid::Uuid;

use super::Game;
use super::blocks::ContainerFate;
use super::phys::Bx;
use super::rng::Rng;
use crate::extension::{CommandSource, DamageCause};
use crate::session::{GameMode, ViewUpdate};

/// `ServerLevel.RAIN_DELAY`, `RAIN_DURATION`, `THUNDER_DELAY`, `THUNDER_DURATION` (inclusive).
const RAIN_DELAY: (u32, u32) = (12_000, 180_000);
const RAIN_DURATION: (u32, u32) = (12_000, 24_000);
const THUNDER_DELAY: (u32, u32) = (12_000, 180_000);
const THUNDER_DURATION: (u32, u32) = (3_600, 15_600);
/// Per chunk and tick, a thunderstorm strikes with probability 1 / this.
const LIGHTNING_ODDS: u32 = 100_000;
/// `Level.isRaining`: the smoothed rain level above this counts as rain. Vanilla compares
/// the float level with this double, so a level of `0.2F` (slightly above) is still rain.
const RAINING_LEVEL: f64 = 0.2;
/// `Level.isThundering` (a double too: `0.9F` is below it).
const THUNDERING_LEVEL: f64 = 0.9;

pub(super) struct Weather {
    pub state: WeatherState,
    pub rain_level: f32,
    pub thunder_level: f32,
    /// `oRainLevel` / `oThunderLevel`: the levels of the tick before.
    pub o_rain_level: f32,
    pub o_thunder_level: f32,
    /// `(raining, rain level, thunder level)` last broadcast.
    sent: (bool, f32, f32),
    /// Its own stream, so that weather never shifts the drops and motion of the shared one.
    pub rng: Rng,
}

impl Weather {
    /// `ServerLevel.prepareWeather`: a stored storm starts at full strength.
    pub fn new(state: WeatherState, seed: i64) -> Self {
        let rain_level = if state.raining { 1.0 } else { 0.0 };
        let thunder_level = if state.raining && state.thundering {
            1.0
        } else {
            0.0
        };
        Self {
            state,
            rain_level,
            thunder_level,
            o_rain_level: rain_level,
            o_thunder_level: thunder_level,
            sent: (f64::from(rain_level) > RAINING_LEVEL, rain_level, thunder_level),
            rng: Rng::new(seed ^ 0x5EA7_4E12_90C3_DA11),
        }
    }

    /// `Level.getRainLevel(1.0F)`: `Mth.lerp` from the old level (in floats, as vanilla rounds).
    pub fn rain(&self) -> f32 {
        self.o_rain_level + (self.rain_level - self.o_rain_level)
    }

    /// `Level.getThunderLevel(1.0F)`: the thunder level scaled by the rain level.
    pub fn thunder(&self) -> f32 {
        (self.o_thunder_level + (self.thunder_level - self.o_thunder_level)) * self.rain()
    }

    pub fn is_raining(&self) -> bool {
        f64::from(self.rain()) > RAINING_LEVEL
    }

    pub fn is_thundering(&self) -> bool {
        f64::from(self.thunder()) > THUNDERING_LEVEL
    }

    fn view(&self) -> ViewUpdate {
        ViewUpdate::Weather {
            raining: self.is_raining(),
            rain_level: self.rain_level,
            thunder_level: self.thunder_level,
        }
    }
}

/// A bolt on its way out (`LightningBolt.tick`: two ticks of life, then one to three flashes).
pub(super) struct Lightning {
    pub uuid: Uuid,
    pub position: Position,
    life: i32,
    flashes: u32,
    /// Fire blocks the bolt set (`LightningBolt.blocksSetOnFire`).
    fires: i32,
    /// The player whose channeling trident called it (`LightningBolt.setCause`).
    cause: Option<Uuid>,
}

/// `UniformInt.sample`.
fn sample(rng: &mut Rng, (low, high): (u32, u32)) -> i32 {
    (low + rng.below(high - low + 1)) as i32
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Precipitation {
    None,
    Rain,
    Snow,
}

/// What falls from the sky in a biome while it rains (`has_precipitation` and the base
/// temperature below 0.15 of the 26.3 biome definitions).
pub(super) fn precipitation(biome: &str) -> Precipitation {
    match biome.strip_prefix("minecraft:").unwrap_or(biome) {
        "badlands" | "eroded_badlands" | "wooded_badlands" | "desert" | "savanna"
        | "savanna_plateau" | "windswept_savanna" | "basalt_deltas" | "crimson_forest"
        | "nether_wastes" | "soul_sand_valley" | "warped_forest" | "the_end"
        | "small_end_islands" | "end_barrens" | "end_highlands" | "end_midlands" | "the_void" => {
            Precipitation::None
        }
        "frozen_ocean" | "deep_frozen_ocean" | "frozen_peaks" | "frozen_river" | "grove"
        | "ice_spikes" | "jagged_peaks" | "snowy_beach" | "snowy_plains" | "snowy_slopes"
        | "snowy_taiga" => Precipitation::Snow,
        _ => Precipitation::Rain,
    }
}

/// `TimeArgument.time(1)`: a float followed by `d`, `s`, `t` or nothing.
fn parse_duration(input: &str) -> Result<i32, String> {
    let split = input
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(input.len());
    let (number, unit) = input.split_at(split);
    let Ok(value) = number.parse::<f32>() else {
        return Err("Expected float".into());
    };
    let factor = match unit {
        "d" => 24_000.0,
        "s" => 20.0,
        "t" | "" => 1.0,
        _ => return Err("Invalid unit".into()),
    };
    let ticks = (f64::from(value * factor) + 0.5).floor() as i32;
    if ticks < 1 {
        return Err(format!("Tick count must be at least 1, but found {ticks}"));
    }
    Ok(ticks)
}

pub(super) fn suggest(args: &[&str]) -> Vec<String> {
    match args {
        [] => ["clear", "rain", "thunder"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

impl Game {
    // ---- the cycle ----

    /// `ServerLevel.advanceWeatherCycle`; runs once per tick before the time advances.
    pub(super) fn advance_weather(&mut self) {
        let before = self.world.weather.state;
        self.advance_weather_counters();
        let proposed = self.world.weather.state;
        self.world.weather.state = before;
        self.apply_weather(proposed);
        self.step_weather_levels();
    }

    /// Listeners observe the prior weather while deciding each transition. A veto also
    /// keeps that flag's previous duration, without rolling back the other flag.
    fn apply_weather(&mut self, mut next: WeatherState) {
        let before = self.world.weather.state;
        if next.raining != before.raining {
            let mut event = crate::extension::Event::WeatherChange {
                dimension: self.dim,
                raining: next.raining,
                cancelled: false,
            };
            self.fire(&mut event);
            if matches!(event, crate::extension::Event::WeatherChange { cancelled: true, .. }) {
                next.raining = before.raining;
                next.rain_time = before.rain_time;
            }
        }
        self.world.weather.state.raining = next.raining;
        self.world.weather.state.rain_time = next.rain_time;
        if next.thundering != before.thundering {
            let mut event = crate::extension::Event::ThunderChange {
                dimension: self.dim,
                thundering: next.thundering,
                cancelled: false,
            };
            self.fire(&mut event);
            if matches!(event, crate::extension::Event::ThunderChange { cancelled: true, .. }) {
                next.thundering = before.thundering;
                next.thunder_time = before.thunder_time;
            }
        }
        self.world.weather.state.thundering = next.thundering;
        self.world.weather.state.thunder_time = next.thunder_time;
        self.world.weather.state.clear_weather_time = next.clear_weather_time;
    }

    fn advance_weather_counters(&mut self) {
        if !self.rule(composter_world::gamerules::Rule::AdvanceWeather) {
            return;
        }
        let w = &mut self.world.weather;
        let rng = &mut w.rng;
        let state = &mut w.state;
        if state.clear_weather_time > 0 {
            state.clear_weather_time -= 1;
            state.thunder_time = if state.thundering { 0 } else { 1 };
            state.rain_time = if state.raining { 0 } else { 1 };
            state.thundering = false;
            state.raining = false;
        } else {
            if state.thunder_time > 0 {
                state.thunder_time -= 1;
                if state.thunder_time == 0 {
                    state.thundering = !state.thundering;
                }
            } else if state.thundering {
                state.thunder_time = sample(rng, THUNDER_DURATION);
            } else {
                state.thunder_time = sample(rng, THUNDER_DELAY);
            }
            if state.rain_time > 0 {
                state.rain_time -= 1;
                if state.rain_time == 0 {
                    state.raining = !state.raining;
                }
            } else if state.raining {
                state.rain_time = sample(rng, RAIN_DURATION);
            } else {
                state.rain_time = sample(rng, RAIN_DELAY);
            }
        }
    }

    fn step_weather_levels(&mut self) {
        let w = &mut self.world.weather;
        let (raining, thundering) = (w.state.raining, w.state.thundering);
        let step = |level: f32, up: bool| (level + if up { 0.01 } else { -0.01 }).clamp(0.0, 1.0);
        w.o_thunder_level = w.thunder_level;
        w.thunder_level = step(w.thunder_level, thundering);
        w.o_rain_level = w.rain_level;
        w.rain_level = step(w.rain_level, raining);
        let now = (w.is_raining(), w.rain_level, w.thunder_level);
        if now != w.sent {
            w.sent = now;
            let update = w.view();
            // Only the overworld has weather; other dimensions' players are told when they
            // arrive (`change_dimension`). A created world has a weather of its own.
            let here: Vec<bool> = self
                .players
                .iter()
                .map(|p| self.in_active_level(p.dim))
                .collect();
            for (p, here) in self.players.iter_mut().zip(here) {
                if here && p.dim.has_weather() {
                    p.send(update.clone());
                }
            }
        }
    }

    /// `MinecraftServer.setWeatherParameters` (which also gives the thunder the rain's time).
    pub(super) fn set_weather(
        &mut self,
        clear_time: i32,
        rain_time: i32,
        raining: bool,
        thundering: bool,
    ) {
        self.apply_weather(WeatherState {
            clear_weather_time: clear_time,
            rain_time,
            thunder_time: rain_time,
            raining,
            thundering,
        });
    }

    /// What a joining player is told (`PlayerList.sendLevelInfo`): nothing unless it rains.
    pub(super) fn weather_for_join(&self) -> Option<ViewUpdate> {
        (self.dim.has_weather() && self.world.weather.is_raining())
            .then(|| self.world.weather.view())
    }

    /// Rain falls here (only the overworld has weather).
    pub(super) fn raining_here(&self) -> bool {
        self.dim.has_weather() && self.world.weather.is_raining()
    }

    /// Thunder rumbles here.
    pub(super) fn thundering_here(&self) -> bool {
        self.dim.has_weather() && self.world.weather.is_thundering()
    }

    // ---- /weather ----

    pub(super) fn cmd_weather(&mut self, source: CommandSource, rest: &str) {
        let args: Vec<_> = rest.split_whitespace().collect();
        let (kind, duration) = match args.as_slice() {
            [kind @ ("clear" | "rain" | "thunder")] => (*kind, None),
            [kind @ ("clear" | "rain" | "thunder"), duration] => match parse_duration(duration) {
                Ok(ticks) => (*kind, Some(ticks)),
                Err(message) => {
                    self.reply(source, message);
                    return;
                }
            },
            _ => {
                self.reply(source, "Usage: /weather <clear|rain|thunder> [duration]");
                return;
            }
        };
        let (range, message) = match kind {
            "clear" => (RAIN_DELAY, "Set the weather to clear"),
            "rain" => (RAIN_DURATION, "Set the weather to rain"),
            _ => (THUNDER_DURATION, "Set the weather to rain & thunder"),
        };
        let ticks = duration.unwrap_or_else(|| sample(&mut self.world.weather.rng, range));
        match kind {
            "clear" => self.set_weather(ticks, 0, false, false),
            "rain" => self.set_weather(0, ticks, true, false),
            _ => self.set_weather(0, ticks, true, true),
        }
        self.save_world_data();
        self.reply(source, message);
    }

    // ---- lightning ----

    /// `ServerLevel.tickThunder` and the rain part of `tickChunk` over every loaded chunk near
    /// a player.
    pub(super) fn tick_thunder(&mut self) {
        // Ice forms in cold biomes whether or not it rains; everything else needs the rain.
        let thundering = self.world.weather.is_raining() && self.world.weather.is_thundering();
        let radius = i32::from(self.config.simulation_distance.min(31));
        let mut chunks = BTreeSet::new();
        for p in self.players.iter().filter(|p| !p.closing) {
            let c = p.position.chunk();
            for x in c.x - radius..=c.x + radius {
                for z in c.z - radius..=c.z + radius {
                    chunks.insert((x, z));
                }
            }
        }
        for (x, z) in chunks {
            let pos = ChunkPos { x, z };
            if self.chunks.get(pos).is_none() {
                continue;
            }
            if thundering && self.world.weather.rng.below(LIGHTNING_ODDS) == 0 {
                self.strike_in_chunk(pos);
            }
            for _ in 0..self.rule_int(composter_world::gamerules::Rule::RandomTickSpeed) {
                if self.world.weather.rng.below(48) == 0 {
                    self.precipitate_in_chunk(pos);
                }
            }
        }
    }

    /// `ServerLevel.tickPrecipitation`: still water under open sky freezes in cold biomes, rain
    /// in a snowy biome piles up snow layers (up to `max_snow_accumulation_height`), and a
    /// cauldron collects rain or snow (`CauldronBlock` and `LayeredCauldronBlock`).
    pub(super) fn precipitate_in_chunk(&mut self, chunk: ChunkPos) {
        let bits = self.world.weather.rng.next_u64();
        let x = chunk.x * 16 + (bits & 15) as i32;
        let z = chunk.z * 16 + ((bits >> 8) & 15) as i32;
        let Some(mut top) = self.column_top(x, z) else {
            return;
        };
        // Snow of one or two layers has no solid collision, so the motion-blocking top of the
        // column is that snow itself (`getHeightmapPos`): it can still grow.
        if self
            .block_at(BlockPos::new(x, top - 1, z))
            .is_some_and(|s| {
                composter_data::blocks::name(s) == Some("minecraft:snow")
                    && composter_data::blocks::properties(s)
                        .find(|(k, _)| *k == "layers")
                        .and_then(|(_, v)| v.parse::<u8>().ok())
                        .is_some_and(|n| n <= 2)
            })
        {
            top -= 1;
        }
        let top_pos = BlockPos::new(x, top, z);
        let below = BlockPos::new(x, top - 1, z);
        let kind = match self.biome_at(top_pos).map(|b| precipitation(&b)) {
            Some(kind) => kind,
            None => return,
        };
        if kind == Precipitation::Snow {
            self.freeze_water(below);
        }
        if !self.world.weather.is_raining() {
            return;
        }
        if kind == Precipitation::Snow {
            self.pile_snow(top_pos);
        }
        let kind = match kind {
            Precipitation::None => return,
            kind => kind,
        };
        let Some(state) = self.block_at(below) else {
            return;
        };
        let Some(name) = composter_data::blocks::name(state) else {
            return;
        };
        let wanted = match (name, kind) {
            ("minecraft:cauldron", Precipitation::Rain) => "minecraft:water_cauldron",
            ("minecraft:cauldron", _) => "minecraft:powder_snow_cauldron",
            ("minecraft:water_cauldron", Precipitation::Rain)
            | ("minecraft:powder_snow_cauldron", Precipitation::Snow) => name,
            _ => return,
        };
        // `shouldHandlePrecipitation` is rolled before the cauldron looks at its own state.
        let chance = if kind == Precipitation::Rain {
            0.05
        } else {
            0.1
        };
        if self.world.weather.rng.next_f32() >= chance {
            return;
        }
        let level = composter_data::blocks::properties(state)
            .find(|(key, _)| *key == "level")
            .and_then(|(_, v)| v.parse::<u8>().ok());
        let next = match level {
            None => 1,
            Some(3) => return,
            Some(n) => n + 1,
        };
        if let Some(filled) =
            composter_data::blocks::state_from_properties(wanted, &[("level", &next.to_string())])
            && let Some(filled) = self.cauldron_change(below, state, filled, "NATURAL_FILL", None)
        {
            self.apply_block_changes(&[(below, filled)], ContainerFate::Discard);
        }
    }

    /// Block light at `pos` (0 where nothing is loaded).
    fn block_light_at(&self, pos: BlockPos) -> u8 {
        self.chunks.get(pos.chunk()).map_or(0, |chunk| {
            chunk.block_light((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
        })
    }

    /// `Biome.shouldFreeze` for a cold biome: a water block (not a lone one surrounded by water
    /// on four sides) in light below 10 becomes ice.
    fn freeze_water(&mut self, pos: BlockPos) {
        let Some(state) = self.block_at(pos) else {
            return;
        };
        if composter_data::blocks::name(state) != Some("minecraft:water")
            || self.block_light_at(pos) >= 10
        {
            return;
        }
        let is_water = |game: &Game, p: BlockPos| {
            game.block_at(p)
                .is_some_and(|s| composter_data::blocks::fluid_type_name(s) == Some("minecraft:water"))
        };
        let surrounded = [(-1, 0), (1, 0), (0, -1), (0, 1)]
            .into_iter()
            .all(|(dx, dz)| is_water(self, BlockPos::new(pos.x + dx, pos.y, pos.z + dz)));
        if surrounded {
            return;
        }
        if let Some(ice) = composter_data::blocks::default_state("minecraft:ice") {
            self.apply_block_changes(&[(pos, ice)], ContainerFate::Discard);
        }
    }

    /// `Biome.shouldSnow` and the layer growth of `tickPrecipitation`: air or snow at `pos`
    /// gets one more layer while the block light is below 10 and snow can stand there.
    fn pile_snow(&mut self, pos: BlockPos) {
        let max_height = self.rule_int(composter_world::gamerules::Rule::MaxSnowAccumulationHeight);
        if max_height <= 0 || self.block_light_at(pos) >= 10 {
            return;
        }
        let Some(state) = self.block_at(pos) else {
            return;
        };
        let layers = |n: u8| {
            composter_data::blocks::state_from_properties("minecraft:snow", &[("layers", &n.to_string())])
        };
        let next = if composter_data::blocks::name(state) == Some("minecraft:snow") {
            let current = composter_data::blocks::properties(state)
                .find(|(key, _)| *key == "layers")
                .and_then(|(_, v)| v.parse::<i32>().ok())
                .unwrap_or(1);
            if current >= max_height.min(8) {
                return;
            }
            layers(current as u8 + 1)
        } else if composter_data::blocks::is_air(state) {
            layers(1)
        } else {
            return;
        };
        let Some(next) = next else {
            return;
        };
        if composter_blocks::can_survive(&*self, pos, layers(1).unwrap_or(next)) {
            self.apply_block_changes(&[(pos, next)], ContainerFate::Discard);
        }
    }

    /// The top of the column at `(x, z)`: the y of the first block above the highest one
    /// (`Heightmap.Types.MOTION_BLOCKING` position), if the chunk is loaded.
    pub(super) fn column_top(&self, x: i32, z: i32) -> Option<i32> {
        let chunk = self.chunks.get(BlockPos::new(x, 0, z).chunk())?;
        let height = chunk.height(
            HeightmapKind::MotionBlocking,
            (x & 15) as usize,
            (z & 15) as usize,
        );
        Some(chunk.min_y() + i32::from(height))
    }

    pub(super) fn biome_at(&self, pos: BlockPos) -> Option<String> {
        let chunk = self.chunks.get(pos.chunk())?;
        let section = chunk
            .sections
            .get(usize::try_from((pos.y - chunk.min_y()).div_euclid(16)).ok()?)?;
        let index = Section::biome_index(
            (pos.x & 15) as usize / 4,
            (pos.y - chunk.min_y()).rem_euclid(16) as usize / 4,
            (pos.z & 15) as usize / 4,
        );
        Some(section.biomes.get(index).clone())
    }

    /// `Level.precipitationAt`: what falls on `pos` right now.
    pub(super) fn precipitation_at(&self, pos: BlockPos) -> Precipitation {
        if !self.world.weather.is_raining()
            || self.column_top(pos.x, pos.z).is_none_or(|top| pos.y < top)
        {
            return Precipitation::None;
        }
        self.biome_at(pos)
            .map_or(Precipitation::None, |biome| precipitation(&biome))
    }

    /// One strike attempt of `ServerLevel.tickThunder` in `chunk`: the target is a random
    /// column's surface, or a living entity standing under open sky within three blocks of it.
    pub(super) fn strike_in_chunk(&mut self, chunk: ChunkPos) {
        let bits = self.world.weather.rng.next_u64();
        let x = chunk.x * 16 + (bits & 15) as i32;
        let z = chunk.z * 16 + ((bits >> 8) & 15) as i32;
        let Some(top) = self.column_top(x, z) else {
            return;
        };
        let mut exposed: Vec<BlockPos> = Vec::new();
        let candidates = self
            .players
            .iter()
            .filter(|p| !p.closing && !p.dead)
            .map(|p| p.position)
            .chain(self.mobs.values().map(|m| m.position));
        for p in candidates {
            let at = BlockPos::new(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32);
            if (x - 3..x + 4).contains(&at.x)
                && (z - 3..z + 4).contains(&at.z)
                && at.y >= top - 3
                && self.column_top(at.x, at.z).is_some_and(|t| at.y >= t)
            {
                exposed.push(at);
            }
        }
        let rod = self.find_lightning_rod(BlockPos::new(x, top.max(WORLD_MIN_Y), z));
        let target = if let Some(rod) = rod {
            rod
        } else if exposed.is_empty() {
            BlockPos::new(x, top.max(WORLD_MIN_Y), z)
        } else {
            exposed[self.world.weather.rng.below(exposed.len() as u32) as usize]
        };
        if self.precipitation_at(target) == Precipitation::Rain {
            let position = Position {
                x: f64::from(target.x) + 0.5,
                y: f64::from(target.y),
                z: f64::from(target.z) + 0.5,
            };
            let mut event = crate::extension::Event::LightningStrike {
                dimension: self.dim,
                position,
                cancelled: false,
            };
            self.fire(&mut event);
            if matches!(
                event,
                crate::extension::Event::LightningStrike {
                    cancelled: true,
                    ..
                }
            ) {
                return;
            }
            self.spawn_lightning(position);
        }
    }

    pub(super) fn spawn_lightning(&mut self, position: Position) -> i32 {
        self.spawn_lightning_by(position, None)
    }

    /// A bolt called down by `cause` (a channeling trident).
    pub(super) fn spawn_lightning_by(&mut self, position: Position, cause: Option<Uuid>) -> i32 {
        let id = self.alloc_entity_id();
        let uuid = self.world.weather.rng.uuid();
        let flashes = self.world.weather.rng.below(3) + 1;
        self.lightning.insert(
            id,
            Lightning {
                uuid,
                position,
                life: 2,
                flashes,
                fires: 0,
                cause,
            },
        );
        if !self.entity_spawn_allowed(id) {
            self.lightning.remove(&id);
        }
        id
    }

    /// `Entity.thunderHit` for everything in the bolt's box (3 blocks around, 9 above): 5
    /// damage and burning; a creeper becomes charged. (A pig turns into a zombified
    /// piglin, see `Game::thunder_hit_pig`.)
    fn lightning_hit_entities(&mut self, bolt: i32, at: Position, cause: Option<Uuid>) {
        let area = Bx {
            min: [at.x - 3.0, at.y - 3.0, at.z - 3.0],
            max: [at.x + 3.0, at.y + 9.0, at.z + 3.0],
        };
        let overlaps = |b: &Bx| (0..3).all(|k| b.min[k] < area.max[k] && b.max[k] > area.min[k]);
        let players: Vec<usize> = self
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.loaded
                    && !p.dead
                    && !p.closing
                    && p.game_mode != GameMode::Spectator
                    && overlaps(&super::items::player_box(p))
            })
            .map(|(i, _)| i)
            .collect();
        // `CriteriaTriggers.CHANNELED_LIGHTNING`: the entities of this tick, as they were hit.
        let victims_mobs: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.alive() && overlaps(&m.bbox()))
            .map(|(&id, _)| id)
            .collect();
        let victims: Vec<super::predicates::EntityFacts> = if cause.is_some() {
            players
                .iter()
                .map(|&i| self.player_facts(i))
                .chain(victims_mobs.iter().filter_map(|&id| self.mob_facts(id)))
                .collect()
        } else {
            Vec::new()
        };
        for i in players {
            let id = self.players[i].entity_id;
            self.set_on_fire(id, 160);
            self.damage_player(i, DamageCause::Lightning, 5.0);
        }
        let mobs: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.alive() && overlaps(&m.bbox()))
            .map(|(&id, _)| id)
            .collect();
        for id in mobs {
            if self.thunder_hit_npc(id) || self.thunder_hit_pig(id, bolt) {
                continue;
            }
            self.charge_creeper(id, Some(bolt));
            self.set_on_fire(id, 160);
            self.hurt_mob(id, at, 5.0);
        }
        let items: Vec<i32> = self
            .items
            .iter()
            .filter(|(_, i)| overlaps(&i.bbox()))
            .map(|(&id, _)| id)
            .collect();
        for id in items {
            self.set_on_fire(id, 160);
            self.damage_item(id, 5.0);
        }
        if let Some(cause) = cause
            && let Some(player) = self.players.iter().position(|p| p.profile.uuid == cause)
        {
            self.fire_trigger(
                player,
                "channeled_lightning",
                &super::triggers::Ctx {
                    entities: victims.into_iter().map(|v| ("victim", v)).collect(),
                    ..Default::default()
                },
            );
        }
    }

    /// `LightningBolt.tick`, reduced to its lifetime.
    pub(super) fn tick_lightning(&mut self) {
        let ids: Vec<i32> = self.lightning.keys().copied().collect();
        for id in ids {
            let Some(bolt) = self.lightning.get_mut(&id) else {
                continue;
            };
            let (first, position, cause) = (bolt.life == 2, bolt.position, bolt.cause);
            bolt.life -= 1;
            let live = bolt.life >= 0;
            if first {
                let set = self.lightning_spawn_fire(BlockPos::new(
                    position.x.floor() as i32,
                    position.y.floor() as i32,
                    position.z.floor() as i32,
                ));
                if let Some(bolt) = self.lightning.get_mut(&id) {
                    bolt.fires += set;
                }
                self.lightning_hits_blocks(position);
            }
            if live {
                self.lightning_hit_entities(id, position, cause);
            }
            let Some(bolt) = self.lightning.get_mut(&id) else {
                continue;
            };
            if bolt.life < 0 {
                if bolt.flashes == 0 {
                    let fires = bolt.fires;
                    self.lightning.remove(&id);
                    self.trigger_lightning_strike(position, fires);
                } else if bolt.life < -(self.world.weather.rng.below(10) as i32) {
                    bolt.flashes -= 1;
                    bolt.life = 1;
                }
            }
        }
    }
}

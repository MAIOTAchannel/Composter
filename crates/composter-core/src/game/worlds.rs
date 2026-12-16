//! Worlds created at runtime (see [`crate::worlds`]).
//!
//! A created world is one more dimension of the game: a [`super::dimension::WorldSlot`] that
//! [`Game::enter`] swaps in like the Nether's, under [`Dimension::Custom`]. What makes it a
//! level of its own is its [`Level`]: the part of [`WorldState`] that the vanilla Nether and End
//! share with the overworld (`DerivedLevelData`) but a created world keeps for itself (its own
//! `level.dat`, like a CraftBukkit world): seed, spawn, time, weather, difficulty and game rules.
//! While the world is active its level is in `self.world` and the main level waits in its
//! place ([`Game::swap_custom_level`]); the world age (`self.world.age`) stays the server's one,
//! so that timestamps kept across dimensions (cooldowns, ...) stay comparable.
//!
//! The vanilla dimensions are untouched by all this: with no created world the game behaves
//! exactly as before.

use std::collections::BTreeMap;

use composter_world::gamerules::GameRules;
use composter_world::persist::{ClockSettings, StateStorage, WorldData};
use composter_world::{ChunkGenerator, ChunkPos, Difficulty, Dimension, Rotation};

use super::Game;
use super::weather::Weather;
use super::world::WorldState;
use crate::session::{Position, ViewUpdate};
use crate::worlds::{MemoryWorldFactory, WorldFactory, WorldInfo, WorldSpec};

/// The level data a created world keeps for itself.
pub(super) struct Level {
    seed: i64,
    spawn: Position,
    spawn_dimension: String,
    spawn_rotation: Rotation,
    time_of_day: u64,
    clock: ClockSettings,
    difficulty: Difficulty,
    weather: Weather,
    rules: GameRules,
}

fn swap_level(w: &mut WorldState, l: &mut Level) {
    std::mem::swap(&mut w.seed, &mut l.seed);
    std::mem::swap(&mut w.spawn, &mut l.spawn);
    std::mem::swap(&mut w.spawn_dimension, &mut l.spawn_dimension);
    std::mem::swap(&mut w.spawn_rotation, &mut l.spawn_rotation);
    std::mem::swap(&mut w.time_of_day, &mut l.time_of_day);
    std::mem::swap(&mut w.clock, &mut l.clock);
    std::mem::swap(&mut w.difficulty, &mut l.difficulty);
    std::mem::swap(&mut w.weather, &mut l.weather);
    std::mem::swap(&mut w.rules, &mut l.rules);
}

/// A loaded created world.
pub(super) struct CustomWorld {
    pub spec: WorldSpec,
    /// The world's level while it is not active; the main level while it is.
    level: Level,
    state: Box<dyn StateStorage>,
    /// The stored data could not be read: nothing is written back this session.
    persist: bool,
}

/// The created worlds of the game and the factory that opens them.
pub(super) struct Worlds {
    pub factory: Box<dyn WorldFactory>,
    pub structure_hooks: Option<std::sync::Arc<dyn composter_world::StructureHooks>>,
    pub loaded: BTreeMap<Dimension, CustomWorld>,
}

impl Default for Worlds {
    fn default() -> Self {
        Self {
            factory: Box::new(MemoryWorldFactory),
            structure_hooks: None,
            loaded: BTreeMap::new(),
        }
    }
}

/// `ServerLevel.setInitialSpawn` in short: the generator's spawn column, else the first place
/// to stand at `(0, 0)` from the top of the logical height down, else `(0.5, 64, 0.5)`.
fn initial_spawn(generator: &dyn ChunkGenerator, environment: Dimension) -> Position {
    if environment == Dimension::Overworld
        && let Some(col) = generator.spawn_column()
    {
        return Position {
            x: f64::from(col.x) + 0.5,
            y: f64::from(col.surface_y + 1),
            z: f64::from(col.z) + 0.5,
        };
    }
    let chunk = generator.generate(ChunkPos { x: 0, z: 0 });
    let min = environment.min_y();
    let top = min + environment.logical_height() - 1;
    let air = |y: i32| chunk.get_block(0, y, 0).is_air();
    for y in (min + 1..top - 1).rev() {
        if !air(y - 1) && air(y) && air(y + 1) {
            return Position {
                x: 0.5,
                y: f64::from(y),
                z: 0.5,
            };
        }
    }
    Position {
        x: 0.5,
        y: 64.0,
        z: 0.5,
    }
}

impl Game {
    /// Sets the factory that opens created worlds ([`crate::ServerBuilder::world_factory`]).
    pub(crate) fn set_world_factory(&mut self, factory: Box<dyn WorldFactory>) {
        self.worlds.factory = factory;
    }

    /// Every dimension that has a world: the vanilla ones, then the created ones.
    pub(super) fn world_dims(&self) -> Vec<Dimension> {
        let mut out = Dimension::ALL.to_vec();
        out.extend(self.worlds.loaded.keys().copied());
        out
    }

    /// Swaps the level of `dim` with `self.world` when `dim` is a loaded created world (see the
    /// module documentation); does nothing for the vanilla dimensions.
    pub(super) fn swap_custom_level(&mut self, dim: Dimension) {
        if let Some(w) = self.worlds.loaded.get_mut(&dim) {
            swap_level(&mut self.world, &mut w.level);
        }
    }

    /// Whether a player in `dim` lives in the level that is active now: the created world
    /// itself, or for the main level every dimension that is not a created world. Time and
    /// weather updates go to these players.
    pub(super) fn in_active_level(&self, dim: Dimension) -> bool {
        if self.dim.is_custom() {
            dim == self.dim
        } else {
            !dim.is_custom()
        }
    }

    /// `ServerLevel.tickTime` of a created world: its own clock, the server's age.
    pub(super) fn tick_custom_level(&mut self) {
        self.advance_weather();
        self.advance_level_clock();
    }

    /// `CraftServer.createWorld`: opens (or creates) the world of `spec`; an already loaded
    /// world of the same key is returned as is.
    pub(crate) fn create_world(&mut self, spec: WorldSpec) -> Result<Dimension, String> {
        if spec.name.is_empty() || spec.environment.is_custom() {
            return Err(format!("invalid world `{}`", spec.name));
        }
        if let Some(d) = Dimension::from_key(&spec.key)
            && (Dimension::ALL.contains(&d) || self.worlds.loaded.contains_key(&d))
        {
            return Ok(d);
        }
        if self
            .worlds
            .loaded
            .values()
            .any(|w| w.spec.name.eq_ignore_ascii_case(&spec.name))
        {
            return Err(format!("a world named `{}` is already loaded", spec.name));
        }
        if !composter_world::valid_level_key(&spec.key) {
            return Err(format!("invalid world key `{}`", spec.key));
        }
        let backend = self.worlds.factory.open(&spec)?;
        let dim = Dimension::register(&spec.key, spec.environment)
            .ok_or_else(|| format!("cannot register world key `{}`", spec.key))?;
        let mut state = backend.state;
        let defaults = WorldState::from_config(&self.config);
        let level = match &backend.data {
            Some(data) => Level {
                seed: data.seed,
                spawn: if data.spawn.x.is_finite()
                    && data.spawn.y.is_finite()
                    && data.spawn.z.is_finite()
                {
                    data.spawn
                } else {
                    initial_spawn(backend.generator.as_ref(), spec.environment)
                },
                spawn_dimension: data.spawn_dimension.clone(),
                spawn_rotation: data.spawn_rotation,
                time_of_day: data.time_of_day,
                clock: data.clock,
                difficulty: data.difficulty,
                weather: Weather::new(data.weather, data.seed),
                rules: data.game_rules.clone().unwrap_or(defaults.rules),
            },
            None => Level {
                seed: spec.seed,
                spawn: initial_spawn(backend.generator.as_ref(), spec.environment),
                spawn_dimension: dim.key().to_owned(),
                spawn_rotation: Rotation::default(),
                time_of_day: 0,
                clock: ClockSettings::default(),
                // A new world takes the server's difficulty (`server.properties`).
                difficulty: self.main_level_difficulty(),
                weather: Weather::new(Default::default(), spec.seed),
                rules: defaults.rules,
            },
        };
        let border = state.load_border(spec.environment);
        let workers = (self.config.worker_threads / 2).max(1);
        if let Some(hooks) = &self.worlds.structure_hooks {
            backend.generator.install_structure_hooks(dim, hooks.clone());
        }
        let slot = self.new_slot(dim, backend.generator, backend.storage, workers);
        let i = dim.index();
        if self.slots.len() <= i {
            self.slots.resize_with(i + 1, || None);
            self.borders.resize_with(i + 1, Default::default);
            self.border_persist.resize(i + 1, true);
        }
        self.slots[i] = Some(slot);
        self.borders[i] = Default::default();
        self.border_persist[i] = true;
        match border {
            Ok(Some(data)) => {
                self.borders[i] = super::world_border::Border::from_data(&data, self.world.age)
            }
            Ok(None) => {}
            Err(error) => {
                tracing::error!(%error, world = %spec.name, "cannot read the world border");
                self.border_persist[i] = false;
            }
        }
        self.borders[i].absolute_max_size = self.config.max_world_size.clamp(1, super::world_border::ABSOLUTE_MAX_SIZE);
        tracing::info!(world = %spec.name, key = %spec.key, environment = ?spec.environment, seed = level.seed, "world loaded");
        let spawn_chunk = level.spawn.chunk();
        self.worlds.loaded.insert(
            dim,
            CustomWorld {
                spec,
                level,
                state,
                persist: true,
            },
        );
        // `MinecraftServer.prepareLevels` (CraftBukkit runs it for a created world): the chunks
        // around the spawn are there when `createWorld` returns.
        let active = self.dim;
        self.enter(dim);
        for dx in -1..=1 {
            for dz in -1..=1 {
                self.chunks.ensure(ChunkPos {
                    x: spawn_chunk.x + dx,
                    z: spawn_chunk.z + dz,
                });
            }
        }
        self.enter(active);
        Ok(dim)
    }

    /// The difficulty of the main level, whichever level is active.
    fn main_level_difficulty(&self) -> Difficulty {
        match self.worlds.loaded.get(&self.dim) {
            Some(w) => w.level.difficulty,
            None => self.world.difficulty,
        }
    }

    /// `CraftServer.unloadWorld`: refused for the vanilla dimensions, for a world that is not
    /// loaded and while players are in it. With `save` the chunks, entities and level data are
    /// written first; without, changes since the last save are lost.
    pub(crate) fn unload_world(&mut self, dim: Dimension, save: bool) -> bool {
        if !self.worlds.loaded.contains_key(&dim) || self.players.iter().any(|p| p.dim == dim) {
            return false;
        }
        let active = if self.dim == dim {
            Dimension::Overworld
        } else {
            self.dim
        };
        self.enter(dim);
        if save {
            self.snapshot_entities();
            self.chunks.save_all_blocking();
        }
        self.enter(Dimension::Overworld);
        if save {
            self.save_custom_level(dim);
        }
        let i = dim.index();
        self.slots[i] = None;
        self.borders[i] = Default::default();
        self.portal_queue.retain(|(d, _)| *d != dim);
        self.worlds.loaded.remove(&dim);
        dim.mark_unloaded();
        self.enter(active);
        tracing::info!(key = dim.key(), save, "world unloaded");
        true
    }

    /// Writes the level data and border of a created world. Expects the main level to be
    /// active (the world's own level then waits in its entry).
    fn save_custom_level(&mut self, dim: Dimension) {
        debug_assert!(!self.dim.is_custom());
        let age = self.world.age;
        let i = dim.index();
        let border = (self.border_persist[i] && self.borders[i].dirty).then(|| {
            self.borders[i].dirty = false;
            self.borders[i].data()
        });
        let Some(w) = self.worlds.loaded.get_mut(&dim) else {
            return;
        };
        if let Some(data) = border
            && let Err(error) = w.state.save_border(w.spec.environment, &data)
        {
            tracing::error!(%error, world = %w.spec.name, "cannot save the world border");
        }
        if !w.persist {
            return;
        }
        let l = &w.level;
        let data = WorldData {
            seed: l.seed,
            spawn: l.spawn,
            world_age: age,
            next_tick_order: 0,
            time_of_day: l.time_of_day,
            clock: l.clock,
            spawn_dimension: l.spawn_dimension.clone(),
            spawn_rotation: l.spawn_rotation,
            difficulty: l.difficulty,
            difficulty_locked: false,
            hardcore: None,
            weather: l.weather.state,
            end_fight: None,
            game_rules: Some(l.rules.clone()),
            scoreboard: None,
            bossbars: None,
            maps: Vec::new(),
            map_last_id: None,
            wandering_trader: None,
            raids: None,
            scheduled_events: None,
            datapacks: None,
        };
        if let Err(error) = w.state.save_world(&data) {
            tracing::error!(%error, world = %w.spec.name, "cannot save the world data");
        }
    }

    /// Saves the level data of every created world (autosave, `/save-all`, shutdown).
    pub(super) fn save_custom_levels(&mut self) {
        let active = self.dim;
        self.enter(Dimension::Overworld);
        let dims: Vec<Dimension> = self.worlds.loaded.keys().copied().collect();
        for dim in dims {
            self.save_custom_level(dim);
        }
        self.enter(active);
    }

    /// The loaded worlds: the vanilla dimensions under their level key (the overworld under
    /// `main_name`), then the created ones.
    pub(crate) fn world_infos(&self, main_name: &str) -> Vec<WorldInfo> {
        let main_seed = match self.worlds.loaded.get(&self.dim) {
            Some(w) => w.level.seed,
            None => self.world.seed,
        };
        let mut out: Vec<WorldInfo> = Dimension::ALL
            .into_iter()
            .map(|d| WorldInfo {
                dimension: d,
                name: if d == Dimension::Overworld {
                    main_name.to_owned()
                } else {
                    d.key().to_owned()
                },
                environment: d,
                seed: main_seed,
            })
            .collect();
        for (dim, w) in &self.worlds.loaded {
            out.push(WorldInfo {
                dimension: *dim,
                name: w.spec.name.clone(),
                environment: w.spec.environment,
                seed: if *dim == self.dim {
                    self.world.seed
                } else {
                    w.level.seed
                },
            });
        }
        out
    }

    /// Sends the time of the active level to its players.
    pub(super) fn send_level_time(&mut self, update: ViewUpdate) {
        let dims: Vec<bool> = self
            .players
            .iter()
            .map(|p| self.in_active_level(p.dim))
            .collect();
        for (p, here) in self.players.iter_mut().zip(dims) {
            if here {
                p.send(update.clone());
            }
        }
    }
}

/// The world operations of `CoreApi::ext_op` (the Bukkit bridge's `createWorld`, `unloadWorld`
/// and world list). Arguments and results are strings.
impl Game {
    pub(super) fn world_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        let text = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
        match op {
            // name, key ("" = minecraft:<lowercase name>), environment 0/1/2, seed, world type,
            // structures 0/1 -> [index] or ["-1", error]
            "world_create" => {
                let environment = text(2)
                    .parse::<usize>()
                    .ok()
                    .filter(|i| *i < 3)
                    .map(|i| Dimension::ALL[i])?;
                let mut spec = WorldSpec::named(text(0), environment, text(3).parse().unwrap_or(0));
                if !text(1).is_empty() {
                    spec.key = text(1).to_owned();
                }
                spec.kind = crate::worlds::WorldKind::from_bukkit(text(4)).unwrap_or_default();
                spec.generate_structures = text(5) != "0";
                Some(match self.create_world(spec) {
                    Ok(d) => vec![d.index().to_string()],
                    Err(e) => vec!["-1".to_owned(), e],
                })
            }
            // index, save 0/1 -> [] on success
            "world_unload" => {
                let d = Dimension::from_index(text(0).parse().ok()?)?;
                self.unload_world(d, text(1) == "1").then(Vec::new)
            }
            // -> one line per world: index, key, environment index, name, seed (tab separated)
            "world_list" => {
                let main = crate::extension::CoreApi::world_name(self);
                Some(
                    self.world_infos(&main)
                        .into_iter()
                        .map(|w| {
                            format!(
                                "{}\t{}\t{}\t{}\t{}",
                                w.dimension.index(),
                                w.dimension.key(),
                                w.environment.index(),
                                w.name,
                                w.seed
                            )
                        })
                        .collect(),
                )
            }
            _ => None,
        }
    }
}

//! Worlds created at runtime (Bukkit `Server.createWorld`).
//!
//! The core does not know where worlds live on disk nor how to build a vanilla generator: the
//! embedding server hands it a [`WorldFactory`] ([`crate::ServerBuilder::world_factory`]) that
//! opens the storage of a world from a [`WorldSpec`]. Without one, created worlds use a flat
//! (or platform) generator and keep nothing.
//!
//! A created world is a level of its own, like a CraftBukkit world: its own folder with
//! `level.dat`, its own seed, spawn, time, weather, difficulty, game rules and world border.
//! Its dimension type is the one of its environment (see [`composter_world::Dimension::Custom`]).

use std::sync::Arc;

use composter_world::persist::{NullStateStorage, StateStorage, WorldData};
use composter_world::{
    ChunkGenerator, ChunkStorage, Dimension, FlatGenerator, NullStorage, PlatformGenerator,
};

/// Bukkit `WorldType`: which generator a created world uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorldKind {
    #[default]
    Normal,
    Flat,
    LargeBiomes,
    Amplified,
}

impl WorldKind {
    /// `WorldType.getName()` (`DEFAULT`, `FLAT`, `LARGEBIOMES`, `AMPLIFIED`).
    pub fn from_bukkit(name: &str) -> Option<WorldKind> {
        Some(match name.to_ascii_uppercase().as_str() {
            "DEFAULT" | "NORMAL" => WorldKind::Normal,
            "FLAT" => WorldKind::Flat,
            "LARGEBIOMES" | "LARGE_BIOMES" => WorldKind::LargeBiomes,
            "AMPLIFIED" => WorldKind::Amplified,
            _ => return None,
        })
    }
}

/// What to create (`WorldCreator`).
#[derive(Debug, Clone, PartialEq)]
pub struct WorldSpec {
    /// The Bukkit world name; also the folder name under the world container.
    pub name: String,
    /// Level key, `minecraft:<lowercase name>` unless the creator gave a key.
    pub key: String,
    /// One of the vanilla dimensions: the dimension type of the world.
    pub environment: Dimension,
    /// Used when the world has no `level.dat` yet; an existing world keeps its seed.
    pub seed: i64,
    pub kind: WorldKind,
    pub generate_structures: bool,
}

impl WorldSpec {
    /// A spec with CraftBukkit's defaults for `name` (`new WorldCreator(name)`).
    pub fn named(name: &str, environment: Dimension, seed: i64) -> WorldSpec {
        WorldSpec {
            name: name.to_owned(),
            key: format!("minecraft:{}", name.to_ascii_lowercase()),
            environment,
            seed,
            kind: WorldKind::Normal,
            generate_structures: true,
        }
    }
}

/// The opened storage of a created world.
pub struct WorldBackend {
    pub generator: Arc<dyn ChunkGenerator>,
    pub storage: Box<dyn ChunkStorage>,
    /// Holds `level.dat` and the world's saved data (border, game rules, ...). Only
    /// `load_world`/`save_world`/`load_border`/`save_border` are used, with the
    /// environment's dimension for the border.
    pub state: Box<dyn StateStorage>,
    /// The stored level data, `None` for a new world.
    pub data: Option<WorldData>,
}

/// Opens created worlds. Runs on the tick thread (`createWorld` is synchronous in Bukkit too).
pub trait WorldFactory: Send {
    fn open(&mut self, spec: &WorldSpec) -> Result<WorldBackend, String>;
}

/// The factory used when the server sets none: no disk, a flat overworld or the platform of
/// the Nether / the End.
pub struct MemoryWorldFactory;

impl WorldFactory for MemoryWorldFactory {
    fn open(&mut self, spec: &WorldSpec) -> Result<WorldBackend, String> {
        Ok(WorldBackend {
            generator: default_generator(spec.environment),
            storage: Box::new(NullStorage),
            state: Box::new(NullStateStorage),
            data: None,
        })
    }
}

/// The generator of an environment when no vanilla generator is available.
pub fn default_generator(environment: Dimension) -> Arc<dyn ChunkGenerator> {
    match environment.environment() {
        Dimension::Nether => Arc::new(PlatformGenerator::nether()),
        Dimension::End => Arc::new(PlatformGenerator::end()),
        _ => Arc::new(FlatGenerator),
    }
}

/// A loaded world as the API reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldInfo {
    pub dimension: Dimension,
    /// The Bukkit name (for the vanilla dimensions: the level key).
    pub name: String,
    pub environment: Dimension,
    pub seed: i64,
}

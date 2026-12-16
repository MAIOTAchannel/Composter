//! Opens the worlds plugins create (`Server.createWorld`) on disk.
//!
//! Like CraftBukkit, a created world is a folder `<container>/<name>` next to the main world
//! (the container is the main world's parent folder): a vanilla world folder of its own with
//! `level.dat`, and its chunks in the folder of its environment's dimension
//! (`dimensions/minecraft/overworld|the_nether|the_end/`), so the folder also opens as a plain
//! vanilla world.

use std::path::PathBuf;
use std::sync::Arc;

use composter_anvil::{AnvilStateStorage, AnvilStorage};
use composter_core::persist::StateStorage;
use composter_core::worlds::{WorldBackend, WorldFactory, WorldKind, WorldSpec, default_generator};
use composter_world::{ChunkGenerator, Dimension, FlatGenerator};
use composter_worldgen::vanilla::generator::VanillaGenerator;

pub struct AnvilWorldFactory {
    pub container: PathBuf,
    /// The server generates vanilla terrain (`worldgen.generator = normal`); otherwise worlds
    /// of kind normal are flat too.
    pub vanilla: bool,
    /// `generate-structures`.
    pub structures: bool,
}

/// Whether `name` can be a folder name under the container (no separators, no `..`).
fn valid_folder(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.len() <= 255
        && !name.chars().any(|c| {
            matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
        })
}

impl WorldFactory for AnvilWorldFactory {
    fn open(&mut self, spec: &WorldSpec) -> Result<WorldBackend, String> {
        if !valid_folder(&spec.name) {
            return Err(format!("invalid world name `{}`", spec.name));
        }
        let dir = self.container.join(&spec.name);
        let mut state = AnvilStateStorage::open(&dir, &self.container)
            .map_err(|e| format!("cannot open {}: {e}", dir.display()))?;
        let data = state
            .load_world()
            .map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        let seed = data.as_ref().map_or(spec.seed, |d| d.seed);
        let env = spec.environment;
        let storage = AnvilStorage::open_dimension(&dir, env.key())
            .map_err(|e| format!("cannot open {}: {e}", dir.display()))?;
        let generator: Arc<dyn ChunkGenerator> = match (spec.kind, env) {
            (WorldKind::Flat, Dimension::Overworld) => Arc::new(FlatGenerator),
            (WorldKind::Flat, _) => default_generator(env),
            // Large biomes and amplified need noise settings the generator does not offer yet.
            _ if self.vanilla && self.structures => Arc::new(VanillaGenerator::new(env.key(), seed)),
            _ if self.vanilla => Arc::new(VanillaGenerator::new(env.key(), seed).without_structures()),
            _ => default_generator(env),
        };
        Ok(WorldBackend {
            generator,
            storage: Box::new(storage),
            state: Box::new(state),
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_stay_inside_the_container() {
        assert!(valid_folder("world_skyblock"));
        assert!(!valid_folder("../evil"));
        assert!(!valid_folder("a/b"));
        assert!(!valid_folder(".."));
    }

    #[test]
    fn a_created_world_is_a_vanilla_world_folder() {
        let dir = std::env::temp_dir().join(format!("composter-worlds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut f = AnvilWorldFactory {
            container: dir.clone(),
            vanilla: false,
            structures: true,
        };
        let spec = WorldSpec::named("caves", Dimension::Nether, 7);
        let mut backend = f.open(&spec).unwrap();
        assert!(backend.data.is_none());
        let data = composter_core::persist::WorldData {
            seed: 7,
            spawn: composter_world::Position {
                x: 0.5,
                y: 70.0,
                z: 0.5,
            },
            world_age: 5,
            next_tick_order: 0,
            time_of_day: 1000,
            clock: Default::default(),
            spawn_dimension: "minecraft:overworld".into(),
            spawn_rotation: Default::default(),
            difficulty: Default::default(),
            difficulty_locked: false,
            hardcore: None,
            weather: Default::default(),
            end_fight: None,
            game_rules: None,
            scoreboard: None,
            bossbars: None,
            maps: Vec::new(),
            map_last_id: None,
            wandering_trader: None,
            raids: None,
            scheduled_events: None,
            datapacks: None,
        };
        backend.state.save_world(&data).unwrap();
        assert!(dir.join("caves").join("level.dat").is_file());
        assert!(
            dir.join("caves/dimensions/minecraft/the_nether/region")
                .is_dir()
        );
        let again = f
            .open(&WorldSpec::named("caves", Dimension::Nether, 99))
            .unwrap();
        assert_eq!(again.data.unwrap().seed, 7);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

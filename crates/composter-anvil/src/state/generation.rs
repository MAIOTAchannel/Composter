//! Creation-time options from 26.3 WorldGenSettings, not mutable level fields.
//! Keep the full NBT in the original file. This projection is for creating a
//! world or restoring the layers used by the server's supported flat generator.
use super::{AnvilStateStorage, check_version, corrupt, default_dimensions, read_nbt_file};
use composter_nbt::{Compound, Tag};
use composter_world::{GameMode, StorageError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlatPreset {
    pub biome: String,
    /// Registry names and heights, bottom first.
    pub layers: Vec<(String, i32)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldGeneration {
    pub generate_structures: bool,
    pub flat: Option<FlatPreset>,
}

impl Default for WorldGeneration {
    fn default() -> Self {
        Self {
            generate_structures: true,
            flat: None,
        }
    }
}

impl WorldGeneration {
    pub(super) fn dimensions(&self, overrides: Option<&[String]>) -> Compound {
        let mut dimensions = default_dimensions();
        if let Some(flat) = &self.flat {
            let layers = flat
                .layers
                .iter()
                .map(|(name, height)| {
                    Tag::Compound(
                        Compound::new()
                            .with("block", name.as_str())
                            .with("height", *height),
                    )
                })
                .collect();
            let mut settings = Compound::new()
                .with("biome", flat.biome.as_str())
                .with("layers", Tag::List(layers))
                .with("features", false)
                .with("lakes", false);
            if let Some(ids) = overrides {
                // Registry holder sets encode single direct entries as strings.
                let value = match ids {
                    [id] => Tag::String(id.clone()),
                    _ => Tag::List(ids.iter().cloned().map(Tag::String).collect()),
                };
                settings.insert("structure_overrides", value);
            }
            let generator = Compound::new()
                .with("type", "minecraft:flat")
                .with("settings", settings);
            dimensions.insert(
                "minecraft:overworld",
                Compound::new()
                    .with("type", "minecraft:overworld")
                    .with("generator", generator),
            );
        }
        dimensions
    }
}

impl AnvilStateStorage {
    /// Initial settings only. Never substitute a new config for an existing
    /// world's generator (which may contain fields not implemented by MCS).
    pub fn set_creation_options(&mut self, mode: GameMode, generation: WorldGeneration) {
        self.initial_game_mode = mode;
        self.initial_generation = generation;
        self.initial_flat_structures = Some(Vec::new());
    }

    /// Set the validated structure-set IDs for a new flat world's Java metadata
    /// after set_creation_options. None leaves the set unrestricted; Some([]) is
    /// empty. Existing dimensions are never regenerated from these defaults.
    pub fn set_flat_structure_overrides(&mut self, ids: Option<Vec<String>>) {
        self.initial_flat_structures = ids;
    }

    pub fn read_generation(&self) -> Result<Option<WorldGeneration>, StorageError> {
        let Some(root) = read_nbt_file(&self.seed_file())? else {
            return Ok(None);
        };
        check_version(&root, "world_gen_settings.dat")?;
        let data = root
            .get("data")
            .and_then(Tag::as_compound)
            .ok_or_else(|| corrupt("missing world generation data"))?;
        let generate_structures = match data.get("generate_structures") {
            None => true,
            Some(Tag::Byte(b)) => *b != 0,
            Some(_) => return Err(corrupt("invalid generate_structures flag")),
        };
        let mut result = WorldGeneration {
            generate_structures,
            flat: None,
        };
        let Some(generator) = data
            .get("dimensions")
            .and_then(Tag::as_compound)
            .and_then(|d| d.get("minecraft:overworld"))
            .and_then(Tag::as_compound)
            .and_then(|d| d.get("generator"))
            .and_then(Tag::as_compound)
            .filter(|g| matches!(g.get_str("type"), Some("minecraft:flat" | "flat")))
        else {
            return Ok(Some(result));
        };
        let settings = generator
            .get("settings")
            .and_then(Tag::as_compound)
            .ok_or_else(|| corrupt("flat generator is missing its settings"))?;
        let biome = match settings.get("biome") {
            None => "minecraft:plains",
            Some(Tag::String(name)) => name.as_str(),
            Some(_) => return Err(corrupt("flat generator needs a named biome")),
        };
        let Some(Tag::List(entries)) = settings.get("layers") else {
            return Err(corrupt("flat generator is missing its layers"));
        };
        let mut layers = Vec::new();
        let mut remaining = 384;
        for layer in entries {
            let layer = layer
                .as_compound()
                .ok_or_else(|| corrupt("invalid flat layer"))?;
            let height = layer
                .get_i32("height")
                .filter(|h| (0..=remaining).contains(h))
                .ok_or_else(|| corrupt("invalid flat layer height"))?;
            remaining -= height;
            let name = layer
                .get_str("block")
                .ok_or_else(|| corrupt("missing flat layer block"))?;
            layers.push((name.to_owned(), height));
        }
        result.flat = Some(FlatPreset {
            biome: biome.to_owned(),
            layers,
        });
        Ok(Some(result))
    }
}

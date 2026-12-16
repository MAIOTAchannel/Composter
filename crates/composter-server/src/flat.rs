//! `generator-settings` for the flat world: the layers and biome of the preset JSON
//! (`FlatLevelGeneratorSettings`). `{}` (and an empty string) is the default preset: bedrock,
//! two dirt, grass, in `minecraft:plains`.

use anyhow::{Result, bail};
use composter_anvil::FlatPreset;
use composter_world::{BlockState, Chunk, ChunkGenerator, ChunkPos, FlatGenerator};
use composter_worldgen::vanilla::biome::{biome_id, biome_name};
use composter_worldgen::vanilla::data::WorldgenData;

/// The lowest block of the overworld.
const MIN_Y: i32 = -64;
const HEIGHT: i32 = 384;

/// A flat world with layers read from `generator-settings`.
#[derive(Debug, Clone)]
pub struct LayeredFlat {
    biome: String,
    /// Layers from the bottom up: block and thickness.
    layers: Vec<(BlockState, i32)>,
    // Creation-only metadata for the Java codec. Not a population pass.
    structure_overrides: Option<Vec<String>>,
    #[allow(dead_code)]
    features: bool,
    #[allow(dead_code)]
    lakes: bool,
}

impl LayeredFlat {
    /// Parses the preset. `Ok(None)` for the default preset, which `FlatGenerator` already is.
    pub fn parse(json: &str) -> Result<Option<Self>> {
        let json = json.trim();
        if json.is_empty() {
            return Ok(None);
        }
        let value: serde_json::Value = serde_json::from_str(json)
            .map_err(|e| anyhow::anyhow!("generator_settings is not valid JSON: {e}"))?;
        let Some(object) = value.as_object() else {
            bail!("generator_settings must be a JSON object");
        };
        let biome = match object.get("biome") {
            Some(value) => value
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("generator_settings: expected a biome name"))?,
            None => FlatGenerator::BIOME,
        }
        .to_owned();
        let Some(layers) = object.get("layers") else {
            return Ok(None);
        };
        let Some(layers) = layers.as_array() else {
            bail!("generator_settings: layers must be a list");
        };
        let mut preset = FlatPreset {
            biome,
            layers: Vec::new(),
        };
        for layer in layers {
            let block = layer
                .get("block")
                .and_then(|b| b.as_str())
                .unwrap_or_default();
            let height = match layer.get("height") {
                None => 1,
                Some(value) => value
                    .as_i64()
                    .and_then(|h| i32::try_from(h).ok())
                    .ok_or_else(|| anyhow::anyhow!("generator_settings: invalid layer height"))?,
            };
            preset.layers.push((block.to_owned(), height));
        }
        let mut flat = Self::from_preset(preset)?;
        if let Some(value) = object.get("structure_overrides") {
            let ids = match value {
                serde_json::Value::Array(ids) => ids.as_slice(),
                serde_json::Value::String(_) => std::slice::from_ref(value),
                _ => bail!("generator_settings: structure_overrides needs a name or list"),
            };
            let mut names = Vec::with_capacity(ids.len());
            for id in ids {
                let Some(name) = id.as_str() else {
                    bail!("generator_settings: expected a structure-set name");
                };
                if WorldgenData::embedded().get("structure_set", name).is_none() {
                    bail!("generator_settings: unsupported structure set {name}");
                }
                let path = name.strip_prefix("minecraft:").unwrap_or(name);
                names.push(format!("minecraft:{path}"));
            }
            flat.structure_overrides = Some(names);
        }
        if let Some(value) = object.get("features") {
            flat.features = value
                .as_bool()
                .ok_or_else(|| anyhow::anyhow!("generator_settings: features must be a boolean"))?;
        }
        if let Some(value) = object.get("lakes") {
            flat.lakes = value
                .as_bool()
                .ok_or_else(|| anyhow::anyhow!("generator_settings: lakes must be a boolean"))?;
        }
        Ok(Some(flat))
    }

    #[cfg(test)]
    pub fn features(&self) -> bool {
        self.features
    }

    #[cfg(test)]
    pub fn lakes(&self) -> bool {
        self.lakes
    }

    /// Stock flat restricts the structure sets. A custom preset without the
    /// field must omit the key; explicitly specifying [] disables all sets.
    pub fn creation_structure_overrides(flat: Option<&Self>) -> Option<Vec<String>> {
        match flat {
            Some(flat) => flat.structure_overrides.clone(),
            None => Some(vec![
                "minecraft:strongholds".to_owned(),
                "minecraft:villages".to_owned(),
            ]),
        }
    }

    /// Use the same registry validation for creation and for reopened worlds.
    pub fn from_preset(preset: FlatPreset) -> Result<Self> {
        let Some(id) = biome_id(&preset.biome) else {
            bail!("generator_settings: unknown biome {}", preset.biome);
        };
        let biome = biome_name(id).to_owned();
        let mut layers = Vec::new();
        let mut remaining = HEIGHT;
        for (name, height) in preset.layers {
            let name = if name.contains(':') {
                name
            } else {
                format!("minecraft:{name}")
            };
            let Some(state) = composter_data::blocks::default_state(&name) else {
                bail!("generator_settings: unknown block {name}");
            };
            if !(0..=remaining).contains(&height) {
                bail!("generator_settings: layer outside the world height");
            }
            remaining -= height;
            // Zero-height entries place nothing but are part of the saved preset.
            layers.push((state, height));
        }
        Ok(Self {
            biome,
            layers,
            structure_overrides: None,
            features: false,
            lakes: false,
        })
    }

    /// The actual palette used by this generator, not the original JSON.
    pub fn preset(flat: Option<&Self>) -> FlatPreset {
        match flat {
            Some(flat) => FlatPreset {
                biome: flat.biome.clone(),
                layers: flat
                    .layers
                    .iter()
                    .map(|&(state, height)| {
                        let name = composter_data::blocks::name(state).expect("validated flat block");
                        (name.to_owned(), height)
                    })
                    .collect(),
            },
            None => FlatPreset {
                biome: FlatGenerator::BIOME.to_owned(),
                layers: vec![
                    ("minecraft:bedrock".into(), 1),
                    ("minecraft:dirt".into(), 2),
                    ("minecraft:grass_block".into(), 1),
                ],
            },
        }
    }

    /// Y of the first free block above the top layer: where a player stands.
    pub fn surface_y(&self) -> i32 {
        MIN_Y + self.layers.iter().map(|(_, h)| h).sum::<i32>()
    }
}

impl ChunkGenerator for LayeredFlat {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        let mut chunk = Chunk::new(pos, &self.biome);
        let mut y = MIN_Y;
        for (state, height) in &self.layers {
            for _ in 0..*height {
                if !state.is_air() {
                    chunk.fill_layer(y, *state);
                }
                y += 1;
            }
        }
        chunk
    }

    fn sea_level(&self) -> i32 {
        -63
    }

    fn is_flat(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_preset_is_the_stock_flat_world() {
        assert!(LayeredFlat::parse("{}").unwrap().is_none());
        assert!(LayeredFlat::parse("").unwrap().is_none());
        let restored = LayeredFlat::from_preset(LayeredFlat::preset(None)).unwrap();
        let pos = ChunkPos { x: -2, z: 0 };
        let stock = FlatGenerator.generate(pos);
        let saved = restored.generate(pos);
        assert_eq!(restored.surface_y(), FlatGenerator::SURFACE_Y + 1);
        for y in MIN_Y..MIN_Y + HEIGHT {
            assert_eq!(stock.get_block(0, y, 0), saved.get_block(0, y, 0));
            assert_eq!(stock.biome_at(0, y, 0), saved.biome_at(0, y, 0));
        }
    }

    #[test]
    fn layers_are_stacked_from_the_bottom() {
        let flat = LayeredFlat::parse(
            r#"{"biome":"minecraft:desert","layers":[{"block":"minecraft:bedrock","height":1},{"block":"stone","height":3},{"block":"minecraft:sand","height":2}]}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(flat.surface_y(), MIN_Y + 6);
        let chunk = flat.generate(ChunkPos { x: 0, z: 0 });
        assert_eq!(chunk.get_block(0, MIN_Y, 0), BlockState::BEDROCK);
        let stone = composter_data::blocks::default_state("minecraft:stone").unwrap();
        assert_eq!(chunk.get_block(3, MIN_Y + 2, 9), stone);
        let sand = composter_data::blocks::default_state("minecraft:sand").unwrap();
        assert_eq!(chunk.get_block(3, MIN_Y + 5, 9), sand);
        assert!(chunk.get_block(3, MIN_Y + 6, 9).is_air());
    }

    #[test]
    fn a_zero_height_layer_survives_metadata_but_places_nothing() {
        let flat = LayeredFlat::parse(
            r#"{"layers":[{"block":"coal_block","height":0},{"block":"sandstone","height":1}]}"#,
        )
        .unwrap()
        .unwrap();
        let preset = LayeredFlat::preset(Some(&flat));
        assert_eq!(preset.layers[0], ("minecraft:coal_block".into(), 0));
        assert_eq!(flat.surface_y(), MIN_Y + 1);
        let chunk = flat.generate(ChunkPos { x: 0, z: 0 });
        let sandstone = composter_data::blocks::default_state("minecraft:sandstone").unwrap();
        assert_eq!(chunk.get_block(0, MIN_Y, 0), sandstone);
        assert!(chunk.get_block(0, MIN_Y + 1, 0).is_air());
    }

    #[test]
    fn flat_structure_overrides_are_resolved_before_writing_new_worlds() {
        let ids = |json: &str| {
            let flat = LayeredFlat::parse(json).unwrap();
            LayeredFlat::creation_structure_overrides(flat.as_ref())
        };
        assert_eq!(
            ids("{}").unwrap(),
            ["minecraft:strongholds", "minecraft:villages"]
        );
        assert_eq!(ids(r#"{"layers":[]}"#), None);
        assert_eq!(ids(r#"{"layers":[],"structure_overrides":[]}"#), Some(vec![]));
        assert_eq!(
            ids(r#"{"layers":[],"structure_overrides":"villages"}"#).unwrap(),
            ["minecraft:villages"]
        );
        assert_eq!(
            ids(r#"{"layers":[],"structure_overrides":["minecraft:villages","strongholds"]}"#)
                .unwrap(),
            ["minecraft:villages", "minecraft:strongholds"]
        );
        for invalid in ["null", "42", "[1]", r#""bogus""#, r#""other:villages""#] {
            let json = format!(r#"{{"layers":[],"structure_overrides":{invalid}}}"#);
            assert!(LayeredFlat::parse(&json).is_err());
        }
    }

    #[test]
    fn bad_presets_are_refused() {
        assert!(LayeredFlat::parse("[1]").is_err());
        assert!(LayeredFlat::parse(r#"{"biome":"bogus","layers":[]}"#).is_err());
        assert!(
            LayeredFlat::parse(
                r#"{"layers":[{"block":"stone","height":2},{"block":"dirt","height":2147483647}]}"#
            )
            .is_err()
        );
        assert!(LayeredFlat::parse(r#"{"layers":[{"block":"stone","height":1.5}]}"#).is_err());
        assert!(LayeredFlat::parse("{nope").is_err());
        assert!(
            LayeredFlat::parse(r#"{"layers":[{"block":"minecraft:nothing","height":1}]}"#).is_err()
        );
        assert!(
            LayeredFlat::parse(r#"{"layers":[{"block":"minecraft:stone","height":1000}]}"#)
                .is_err()
        );
    }

    #[test]
    fn features_and_lakes_flags_are_validated() {
        let flat = LayeredFlat::parse(
            r#"{"layers":[{"block":"stone","height":1}],"features":true,"lakes":true}"#,
        )
        .unwrap()
        .unwrap();
        assert!(flat.features());
        assert!(flat.lakes());

        let defaults = LayeredFlat::parse(r#"{"layers":[{"block":"stone","height":1}]}"#)
            .unwrap()
            .unwrap();
        assert!(!defaults.features());
        assert!(!defaults.lakes());

        assert!(LayeredFlat::parse(r#"{"layers":[],"features":"yes"}"#).is_err());
        assert!(LayeredFlat::parse(r#"{"layers":[],"lakes":1}"#).is_err());
    }
}

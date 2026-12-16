//! `NoiseGeneratorSettings` loading and compilation (`noise_settings/*.json`).

use std::sync::Arc;

use composter_data::blocks::{default_state, state_from_properties};
use serde_json::Value;

use super::aquifer::{AquiferBlocks, AquiferSamplers, FluidPicker};
use super::density::{Compiler, Df, RandomState, SamplerRef};
use super::surface::SurfaceRules;

/// Parses a block state from `"minecraft:stone"` or `{"Name": ..., "Properties": {...}}`.
pub fn block_state(v: &Value) -> u16 {
    match v {
        Value::String(s) => default_state(s)
            .unwrap_or_else(|| panic!("unknown block {s}"))
            .0 as u16,
        Value::Object(o) => {
            let name = o.get("Name").or_else(|| o.get("id")).and_then(Value::as_str).expect("block state Name");
            let props: Vec<(String, String)> = o
                .get("Properties").or_else(|| o.get("properties"))
                .and_then(Value::as_object)
                .map(|p| {
                    p.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let refs: Vec<(&str, &str)> = props.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            state_from_properties(name, &refs)
                .unwrap_or_else(|| panic!("unknown block state {name} {props:?}"))
                .0 as u16
        }
        other => panic!("bad block state {other}"),
    }
}

pub fn named_state(name: &str) -> u16 {
    default_state(name)
        .unwrap_or_else(|| panic!("unknown block {name}"))
        .0 as u16
}

/// Samplers of the climate parameters, the inputs of the biome source.
pub struct ClimateSamplers {
    pub temperature: SamplerRef,
    pub vegetation: SamplerRef,
    pub continents: SamplerRef,
    pub erosion: SamplerRef,
    pub depth: SamplerRef,
    pub ridges: SamplerRef,
}

pub struct Settings {
    pub id: String,
    pub min_y: i32,
    pub height: i32,
    pub sea_level: i32,
    pub default_block: u16,
    pub default_fluid: u16,
    pub legacy_random: bool,
    pub material_rule: String,
    pub air: u16,
    pub water: u16,
    pub lava: u16,
    pub json: Value,
}

/// Compiled noise settings of one dimension and seed.
pub struct Compiled {
    pub settings: Settings,
    pub state: Arc<RandomState>,
    pub final_density: SamplerRef,
    pub chunk_surface_level: SamplerRef,
    pub aquifer: Option<AquiferSamplers>,
    pub picker: FluidPicker,
    pub aquifer_blocks: AquiferBlocks,
    pub climate: ClimateSamplers,
    pub surface: SurfaceRules,
}

impl Compiled {
    /// `id` is a `noise_settings` entry such as `minecraft:overworld`.
    pub fn new(id: &str, seed: i64) -> Self {
        let state = Arc::new(RandomState::new(seed, false));
        let json = state.data.require("noise_settings", id).clone();
        let legacy = json["legacy_random_source"].as_bool().unwrap_or(false);
        let state = if legacy { Arc::new(RandomState::new(seed, true)) } else { state };
        let air = named_state("minecraft:air");
        let water = named_state("minecraft:water");
        let lava = named_state("minecraft:lava");
        let settings = Settings {
            id: id.to_string(),
            min_y: json["noise"]["min_y"].as_i64().unwrap() as i32,
            height: json["noise"]["height"].as_i64().unwrap() as i32,
            sea_level: json["sea_level"].as_i64().unwrap() as i32,
            default_block: block_state(&json["default_block"]),
            default_fluid: block_state(&json["default_fluid"]),
            legacy_random: legacy,
            material_rule: json["material_rule"].as_str().unwrap_or("").to_string(),
            air,
            water,
            lava,
            json: json.clone(),
        };
        let mut c = Compiler::new(&state);
        let router = &json["noise_router"];
        let mut comp = |k: &str| c.sampler(&Df::parse(&router[k]));
        let climate = ClimateSamplers {
            temperature: comp("temperature"),
            vegetation: comp("vegetation"),
            continents: comp("continents"),
            erosion: comp("erosion"),
            depth: comp("depth"),
            ridges: comp("ridges"),
        };
        let final_density = comp("final_density");
        let chunk_surface_level = comp("chunk_surface_level");
        let aquifer = json.get("aquifers").map(|a| {
            let mut get = |k: &str| c.sampler(&Df::parse(&a[k]));
            AquiferSamplers {
                barrier: get("barrier"),
                floodedness: get("fluid_level_floodedness"),
                spread: get("fluid_level_spread"),
                lava: get("lava"),
                exclusion: get("exclusion"),
                surface_level: get("surface_level"),
            }
        });
        let surface = SurfaceRules::new(
            &state,
            &mut c,
            &settings.material_rule,
            settings.min_y,
            settings.height,
            settings.sea_level,
            settings.default_block,
            chunk_surface_level.clone(),
        );
        let picker = FluidPicker::new(settings.sea_level, settings.default_fluid, lava);
        Compiled {
            settings,
            state,
            final_density,
            chunk_surface_level,
            aquifer,
            picker,
            aquifer_blocks: AquiferBlocks { air, water, lava },
            climate,
            surface,
        }
    }
}

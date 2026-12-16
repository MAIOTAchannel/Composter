//! `SnowAndFreezeFeature` (`freeze_top_layer`) and the `Biome` temperature queries it needs
//! (`getHeightAdjustedTemperature`, `shouldFreeze`, `shouldSnow`).

use std::sync::OnceLock;

use super::bu::*;
use super::survive::can_survive;
use super::{Hm, Pos, Region};
use crate::vanilla::data::WorldgenData;
use crate::vanilla::random::LegacyRandom;
use crate::vanilla::simplex::SimplexNoise;

#[derive(Clone, Copy)]
pub struct Climate {
    temperature: f32,
    precipitation: bool,
    frozen: bool,
}

pub fn climate(biome: u16) -> Climate {
    static C: OnceLock<Vec<Climate>> = OnceLock::new();
    let all = C.get_or_init(|| {
        crate::vanilla::biome::biome_names()
            .iter()
            .map(|n| {
                let v = WorldgenData::embedded().get("biome", n).cloned().unwrap_or_default();
                Climate {
                    temperature: v["temperature"].as_f64().unwrap_or(0.5) as f32,
                    precipitation: v["has_precipitation"].as_bool().unwrap_or(true),
                    frozen: v["temperature_modifier"].as_str() == Some("frozen"),
                }
            })
            .collect()
    });
    all[biome as usize]
}

fn temperature_noise() -> &'static SimplexNoise {
    static N: OnceLock<SimplexNoise> = OnceLock::new();
    N.get_or_init(|| SimplexNoise::new(&mut LegacyRandom::new(1234), true))
}

fn biome_info_noise() -> &'static SimplexNoise {
    static N: OnceLock<SimplexNoise> = OnceLock::new();
    N.get_or_init(|| SimplexNoise::new(&mut LegacyRandom::new(2345), true))
}

fn frozen_noise() -> &'static [SimplexNoise; 3] {
    static N: OnceLock<[SimplexNoise; 3]> = OnceLock::new();
    N.get_or_init(|| {
        let mut random = LegacyRandom::new(3456);
        let a = SimplexNoise::new(&mut random, true);
        let b = SimplexNoise::new(&mut random, true);
        let c = SimplexNoise::new(&mut random, true);
        [a, b, c]
    })
}

/// `Biome.getHeightAdjustedTemperature`.
fn temperature(c: Climate, x: i32, y: i32, z: i32, sea_level: i32) -> f32 {
    let mut adjusted = c.temperature;
    if c.frozen {
        let n = frozen_noise();
        let (px, pz) = (x as f64 * 0.05, z as f64 * 0.05);
        let mut v = 0.0f32;
        v += 0.14285715f32 * n[0].get2(px * 1.0, pz * 1.0);
        v += 0.2857143f32 * n[1].get2(px * 0.5, pz * 0.5);
        v += 0.5714286f32 * n[2].get2(px * 0.25, pz * 0.25);
        let large = (v * 7.0f32) as f64;
        let edge = biome_info_noise().get2(x as f64 * 0.2, z as f64 * 0.2) as f64;
        let ice_patches = large + edge;
        if ice_patches < 0.3 {
            let small = biome_info_noise().get2(x as f64 * 0.09, z as f64 * 0.09) as f64;
            if small < 0.8 {
                adjusted = 0.2f32;
            }
        }
    }
    let snow_level = sea_level + 17;
    if y > snow_level {
        let v = temperature_noise().get2((x as f32 / 8.0f32) as f64, (z as f32 / 8.0f32) as f64) * 8.0f32;
        return adjusted - (v + y as f32 - snow_level as f32) * 0.05f32 / 40.0f32;
    }
    adjusted
}

fn warm_enough_to_rain(c: Climate, p: Pos, sea_level: i32) -> bool {
    temperature(c, p.0, p.1, p.2, sea_level) >= 0.15f32
}

pub fn place_freeze_top_layer(r: &mut Region, origin: Pos) -> bool {
    let sea = r.sea_level;
    for dx in 0..16 {
        for dz in 0..16 {
            let (x, z) = (origin.0 + dx, origin.2 + dz);
            let y = r.height(Hm::MotionBlocking, x, z);
            let top = (x, y, z);
            let below = (x, y - 1, z);
            let c = climate(r.biomes.biome_at(x, y, z));
            // shouldFreeze(level, below, false)
            if !warm_enough_to_rain(c, below, sea) && r.in_world(below.1) && is(r.get(below.0, below.1, below.2), "minecraft:water") {
                r.set(below.0, below.1, below.2, st("ice"));
            }
            // shouldSnow(level, top)
            if c.precipitation && !warm_enough_to_rain(c, top, sea) && r.in_world(top.1) {
                let s = r.get(top.0, top.1, top.2);
                if (is_air(s) || is(s, "minecraft:snow")) && can_survive(r, st("snow"), top) {
                    r.set(top.0, top.1, top.2, st("snow"));
                    let bs = r.get(below.0, below.1, below.2);
                    if has_prop(bs, "snowy") {
                        r.set(below.0, below.1, below.2, with_bool(bs, "snowy", true));
                    }
                }
            }
        }
    }
    true
}

//! Java biome name to Bedrock biome id (generated from GeyserMC's `biomes.json`).

use std::collections::HashMap;
use std::sync::OnceLock;

static BIOMES: &str = include_str!("../data/biomes.txt");

fn table() -> &'static HashMap<&'static str, u32> {
    static TABLE: OnceLock<HashMap<&'static str, u32>> = OnceLock::new();
    TABLE.get_or_init(|| {
        BIOMES
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let (name, id) = l.split_once('\t')?;
                Some((name, id.trim().parse().ok()?))
            })
            .collect()
    })
}

/// Bedrock biome id for a Java biome such as `minecraft:plains`.
pub fn java_biome_to_bedrock(name: &str) -> Option<u32> {
    table().get(name).copied()
}

/// All `(java name, bedrock id)` pairs, in no particular order.
pub fn all() -> impl Iterator<Item = (&'static str, u32)> {
    table().iter().map(|(k, v)| (*k, *v))
}

/// Bedrock id of the plains biome, a safe default.
pub const PLAINS: u32 = 1;

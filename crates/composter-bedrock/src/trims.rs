//! The armor trim patterns and materials sent to every client on join (`TrimData`).
//!
//! Pattern and material ids, item names and the material formatting codes are the vanilla
//! Bedrock values (dragonfly's `sendArmourTrimData` lists the same set).

use composter_bedrock_protocol::packets::{TrimData, TrimMaterial, TrimPattern};

/// Armor trim smithing templates, in the order vanilla announces them.
const PATTERNS: &[&str] = &[
    "sentry",
    "vex",
    "wild",
    "coast",
    "dune",
    "wayfinder",
    "raiser",
    "shaper",
    "host",
    "ward",
    "silence",
    "tide",
    "snout",
    "rib",
    "eye",
    "spire",
    "flow",
    "bolt",
];

/// Material id, formatting code and ingredient item.
const MATERIALS: &[(&str, &str, &str)] = &[
    ("quartz", "\u{a7}h", "minecraft:quartz"),
    ("iron", "\u{a7}i", "minecraft:iron_ingot"),
    ("netherite", "\u{a7}j", "minecraft:netherite_ingot"),
    ("redstone", "\u{a7}m", "minecraft:redstone"),
    ("copper", "\u{a7}n", "minecraft:copper_ingot"),
    ("gold", "\u{a7}p", "minecraft:gold_ingot"),
    ("emerald", "\u{a7}q", "minecraft:emerald"),
    ("diamond", "\u{a7}s", "minecraft:diamond"),
    ("lapis", "\u{a7}t", "minecraft:lapis_lazuli"),
    ("amethyst", "\u{a7}u", "minecraft:amethyst_shard"),
    ("resin", "\u{a7}v", "minecraft:resin_brick"),
];

pub(crate) fn trim_data() -> TrimData {
    TrimData {
        patterns: PATTERNS
            .iter()
            .map(|id| TrimPattern {
                item_name: format!("minecraft:{id}_armor_trim_smithing_template"),
                pattern_id: (*id).to_owned(),
            })
            .collect(),
        materials: MATERIALS
            .iter()
            .map(|(id, color, item)| TrimMaterial {
                material_id: (*id).to_owned(),
                color: (*color).to_owned(),
                item_name: (*item).to_owned(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_and_material_is_listed_once() {
        let data = trim_data();
        assert_eq!(data.patterns.len(), 18);
        assert_eq!(data.materials.len(), 11);
        let mut ids: Vec<_> = data.patterns.iter().map(|p| &p.pattern_id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 18);
        assert!(
            data.patterns
                .iter()
                .any(|p| p.item_name == "minecraft:wayfinder_armor_trim_smithing_template")
        );
    }
}

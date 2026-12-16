//! Features ported for whole-world block parity (see `docs/parity/world/WORLDGEN.md`).

use composter_world::{ChunkGenerator, ChunkPos};
use composter_worldgen::vanilla::generator::VanillaGenerator;

/// None of the ported feature types is left unparsed.
#[test]
fn whole_world_parity_features_parse() {
    let ow = VanillaGenerator::new("overworld", 1).unparsed_features();
    let nether = VanillaGenerator::new("the_nether", 1).unparsed_features();
    for (id, ty) in ow.iter().chain(nether.iter()) {
        assert!(
            !matches!(ty.as_str(), "minecraft:freeze_top_layer"
                    | "minecraft:huge_fungus"
                    | "minecraft:fallen_tree"
                    | "minecraft:coral_tree"
                    | "minecraft:coral_claw"
                    | "minecraft:single_block_pillar"
                    | "minecraft:template"
                    | "minecraft:fossil"
                    | "minecraft:block_pile"),
            "{id} ({ty}) should be implemented"
        );
    }
}

/// Snow layers are generated in cold biomes (`freeze_top_layer`): seed 20260101 has snowy plains
/// near block (224, 32).
#[test]
fn cold_biome_gets_snow_layer() {
    let g = VanillaGenerator::new("overworld", 20260101);
    let mut snow = 0;
    for cz in 0..3 {
        for cx in 12..15 {
            let c = g.generate(ChunkPos { x: cx, z: cz });
            for y in 40..140 {
                for x in 0..16 {
                    for z in 0..16 {
                        if composter_data::blocks::name(c.get_block(x, y, z)) == Some("minecraft:snow") {
                            snow += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(snow > 100, "expected snow layers in a snowy biome, found {snow}");
}

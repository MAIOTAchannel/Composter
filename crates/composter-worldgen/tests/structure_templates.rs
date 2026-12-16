use composter_data::blocks;
use composter_nbt::{Compound, Tag, write_named};
use composter_world::BlockState;
use composter_worldgen::vanilla::chunk::ProtoChunk;
use composter_worldgen::vanilla::data::WorldgenData;
use composter_worldgen::vanilla::feature::{Hm, Region, Tags};
use composter_worldgen::vanilla::generator::VanillaGenerator;
use composter_worldgen::vanilla::random::LegacyRandom;
use composter_worldgen::vanilla::structure::BoundingBox;
use composter_worldgen::vanilla::structure::place::{Liquid, PlaceSettings, place_template};
use composter_worldgen::vanilla::structure::template::{Mirror, Rotation, TBlock, Template};
use composter_worldgen::vanilla::surface::BiomeLookup;

fn template(id_key: &str, properties_key: &str) -> Template {
    let mut fence = Compound::new();
    fence.insert(id_key, "minecraft:oak_fence");
    let mut wood = Compound::new();
    wood.insert(id_key, "minecraft:oak_log");
    let mut properties = Compound::new();
    properties.insert("axis", "x");
    wood.insert(properties_key, Tag::Compound(properties));

    let block = |x: i32, state: i32| {
        let mut block = Compound::new();
        block.insert("pos", vec![Tag::Int(x), Tag::Int(0), Tag::Int(0)]);
        block.insert("state", state);
        Tag::Compound(block)
    };
    let mut root = Compound::new();
    root.insert("size", vec![Tag::Int(2), Tag::Int(1), Tag::Int(1)]);
    root.insert("palette", vec![Tag::Compound(fence), Tag::Compound(wood)]);
    root.insert("blocks", vec![block(0, 0), block(1, 1)]);
    let mut encoded = Vec::new();
    write_named("", &Tag::Compound(root), &mut encoded).unwrap();
    Template::parse(&encoded).unwrap()
}

struct UnusedBiomes;

impl BiomeLookup for UnusedBiomes {
    fn biome_at(&self, _: i32, _: i32, _: i32) -> u16 {
        unreachable!()
    }

    fn id_of(&self, _: &str) -> Option<u16> {
        unreachable!()
    }

    fn noise_biome(&self, _: i32, _: i32, _: i32) -> u16 {
        unreachable!()
    }
}

#[test]
fn both_palette_formats_place_block_ids_and_properties() {
    let chunk = ProtoChunk::new(0, 0, 0, 16, 0);
    let tags = Tags::new(WorldgenData::embedded());
    let log = blocks::state_from_properties("minecraft:oak_log", &[("axis", "x")]).unwrap();
    let default_fence = blocks::default_state("minecraft:oak_fence").unwrap();

    for (id_key, properties_key) in [("id", "properties"), ("Name", "Properties")] {
        let template = template(id_key, properties_key);
        for known_shape in [false, true] {
            let mut region = Region::new(vec![&chunk; 9], 0, 0, &UnusedBiomes);
            let settings = PlaceSettings {
                rotation: Rotation::None,
                mirror: Mirror::None,
                pivot: (0, 0, 0),
                processors: &[],
                clip: BoundingBox::of_chunk(0, 0, 0, 15),
                liquid: Liquid::IgnoreWaterlogging,
                known_shape,
            };
            assert!(place_template(
                &mut region,
                &tags,
                7,
                &template,
                (5, 5, 5),
                (5, 5, 5),
                &settings,
                &mut LegacyRandom::new(7),
            ));
            assert_eq!(BlockState(region.get(6, 5, 5).into()), log);
            let fence = BlockState(region.get(5, 5, 5).into());
            assert_eq!(blocks::name(fence), Some("minecraft:oak_fence"));
            assert_eq!(
                blocks::properties(fence).find(|(key, _)| *key == "east"),
                Some(("east", if known_shape { "false" } else { "true" })),
            );
            if known_shape {
                assert_eq!(fence, default_fence);
            }
        }
    }
}

#[test]
fn unconfigured_templates_do_not_create_jigsaw_starts() {
    let generator = VanillaGenerator::new("overworld", 42);
    let starts = generator.starts_in_window(41, -19, 41, -19);
    assert!(
        starts
            .iter()
            .all(|start| start.id != "minecraft:village_plains")
    );
}

#[test]
fn region_sections_are_private_and_replay_only_matching_writes() {
    // The top section is deliberately partial. All nine references point at the
    // same terrain; copying a section in one chunk must not change any other.
    let chunk = ProtoChunk::new(-1, 0, -16, 19, 0);
    let mut region = Region::new(vec![&chunk; 9], -1, 0, &UnusedBiomes);
    let stone = blocks::default_state("minecraft:stone").unwrap().0 as u16;
    let basalt = blocks::default_state("minecraft:basalt").unwrap().0 as u16;
    let at = (-1, 2, 15);
    region.seed(&[(at, 0, stone), (at, 0, basalt), ((0, 3, 0), 0, basalt)]);
    assert!(region.writes.is_empty());
    assert_eq!(region.get(-1, 2, 15), stone);
    assert_eq!(region.height(Hm::WorldSurface, -1, 15), 3);
    assert_eq!(region.height(Hm::WorldSurfaceWg, -1, 15), -16);
    assert_eq!(region.get(15, 2, 15), 0);
    assert!(region.set(-1, 2, 15, 0));
    assert!(region.set(-1, -1, 15, basalt));
    assert_eq!(region.height(Hm::WorldSurface, -1, 15), 0);
    assert_eq!(region.writes, [(at, stone, 0), ((-1, -1, 15), 0, basalt)]);
    assert!(!region.set(16, 0, 15, stone));
    assert!(!region.set(-1, -17, 15, stone));
    assert!(chunk.blocks.iter().all(|&s| s == 0));
}

fn place_row(region: &mut Region, liquid: Liquid, row: &[(i32, u16)]) {
    let template = Template {
        size: (16, 1, 1),
        palettes: vec![
            row.iter()
                .map(|&(x, state)| TBlock {
                    pos: (x, 0, 0),
                    state,
                    nbt: None,
                })
                .collect(),
        ],
        jigsaws: vec![vec![]],
        entities: vec![],
    };
    let settings = PlaceSettings {
        rotation: Rotation::None,
        mirror: Mirror::None,
        pivot: (0, 0, 0),
        processors: &[],
        clip: BoundingBox::of_chunk(0, 0, 0, 15),
        liquid,
        known_shape: true,
    };
    assert!(place_template(
        region,
        &Tags::new(WorldgenData::embedded()),
        7,
        &template,
        (0, 5, 5),
        (0, 5, 5),
        &settings,
        &mut LegacyRandom::new(7),
    ));
}

fn state(name: &str, props: &[(&str, &str)]) -> u16 {
    blocks::state_from_properties(name, props).unwrap().0 as u16
}

#[test]
fn template_waterlogging_uses_displaced_source_not_block_id() {
    let terrain = ProtoChunk::new(0, 0, 0, 16, 0);
    let mut r = Region::new(vec![&terrain; 9], 0, 0, &UnusedBiomes);
    let stair = |wet| {
        state(
            "minecraft:stone_brick_stairs",
            &[("waterlogged", wet), ("facing", "west"), ("half", "top")],
        )
    };
    let dry = stair("false");
    let wet = stair("true");
    let slab = state("minecraft:stone_slab", &[("type", "double")]);
    let water = state("minecraft:water", &[]);
    r.set(
        2,
        5,
        5,
        state("minecraft:oak_slab", &[("waterlogged", "true")]),
    );
    r.set(5, 5, 5, state("minecraft:water", &[("level", "4")]));
    r.set(8, 5, 5, water);
    r.set(11, 5, 5, water);
    place_row(
        &mut r,
        Liquid::ApplyWaterlogging,
        &[(2, dry), (5, dry), (8, slab)],
    );
    assert_eq!(r.get(2, 5, 5), wet);
    assert_eq!(r.get(5, 5, 5), dry);
    assert_eq!(r.get(8, 5, 5), slab);
    place_row(&mut r, Liquid::IgnoreWaterlogging, &[(11, dry), (14, wet)]);
    assert_eq!(r.get(11, 5, 5), dry);
    assert_eq!(r.get(14, 5, 5), wet);
}

#[test]
fn template_waterlogging_propagates_without_using_authored_or_lower_sources() {
    let terrain = ProtoChunk::new(0, 0, 0, 16, 0);
    let mut r = Region::new(vec![&terrain; 9], 0, 0, &UnusedBiomes);
    let dry = state("minecraft:stone_slab", &[]);
    let wet = state("minecraft:stone_slab", &[("waterlogged", "true")]);
    let water = state("minecraft:water", &[]);
    r.set(5, 5, 5, water);
    r.set(8, 4, 5, water);
    r.set(12, 6, 5, state("minecraft:lava", &[]));
    r.set(12, 5, 4, water);
    place_row(
        &mut r,
        Liquid::ApplyWaterlogging,
        &[(2, dry), (3, dry), (4, dry), (8, dry), (9, wet), (12, dry)],
    );
    for x in 2..=4 {
        assert_eq!(r.get(x, 5, 5), wet, "propagation to x={x}");
    }
    assert_eq!(r.get(8, 5, 5), dry);
    assert_eq!(r.get(12, 5, 5), dry, "up precedes north");
    // The palette's own wet slab becomes an ordinary source for the next layer.
    place_row(&mut r, Liquid::ApplyWaterlogging, &[(8, dry)]);
    assert_eq!(r.get(8, 5, 5), wet);
}

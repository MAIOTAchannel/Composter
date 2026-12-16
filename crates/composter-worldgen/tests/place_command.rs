//! `/place` against the vanilla generator: features, templates, jigsaws and structures computed
//! from a snapshot of a world that is not being generated.

use composter_world::{BlockState, ChunkGenerator, PlaceError, PlaceRequest, PlaceWorld};
use composter_worldgen::vanilla::generator::VanillaGenerator;
use composter_worldgen::vanilla::settings::named_state;
use composter_worldgen::vanilla::structure::template;

/// Grass up to y = 63 and air above, inside the chunks `-r..=r` around the origin.
struct Meadow {
    radius: i32,
    unloaded: Vec<(i32, i32)>,
}

impl PlaceWorld for Meadow {
    fn is_loaded(&self, cx: i32, cz: i32) -> bool {
        cx.abs() <= self.radius && cz.abs() <= self.radius && !self.unloaded.contains(&(cx, cz))
    }

    fn block(&self, _x: i32, y: i32, _z: i32) -> Option<u32> {
        Some(match y {
            ..=-64 => named_state("minecraft:bedrock"),
            -63..=62 => named_state("minecraft:dirt"),
            63 => named_state("minecraft:grass_block"),
            _ => 0,
        }
        .into())
    }
}

fn meadow(radius: i32) -> Meadow {
    Meadow { radius, unloaded: Vec::new() }
}

fn generator() -> Option<VanillaGenerator> {
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return None;
    }
    Some(VanillaGenerator::new("overworld", 1234567890123))
}

fn solid_count(out: &composter_world::PlaceOutput) -> usize {
    out.blocks.iter().filter(|(_, s)| !BlockState(*s).is_air()).count()
}

#[test]
fn a_feature_is_placed_at_the_exact_position() {
    let g = VanillaGenerator::new("overworld", 1234567890123);
    let request = PlaceRequest::Feature { id: "minecraft:oak".into() };
    let out = g.place(&request, (8, 64, 8), 7, &meadow(1)).expect("an oak grows on grass");
    let logs = u32::from(named_state("minecraft:oak_log"));
    assert!(out.blocks.contains(&((8, 64, 8), logs)), "the trunk stands on the position");
    assert!(out.blocks.iter().any(|(_, s)| *s != logs && *s != 0), "leaves around the trunk");
    // No placement modifiers: nothing outside the tree's own footprint.
    assert!(out.blocks.iter().all(|((x, _, z), _)| (x - 8).abs() <= 8 && (z - 8).abs() <= 8));
}

#[test]
fn a_feature_needs_its_neighbourhood_and_a_known_id() {
    let g = VanillaGenerator::new("overworld", 1234567890123);
    let request = PlaceRequest::Feature { id: "minecraft:oak".into() };
    let mut world = meadow(1);
    world.unloaded.push((1, 1));
    assert_eq!(g.place(&request, (8, 64, 8), 7, &world).unwrap_err(), PlaceError::NotLoaded);
    let unknown = PlaceRequest::Feature { id: "minecraft:no_such_feature".into() };
    assert_eq!(
        g.place(&unknown, (8, 64, 8), 7, &meadow(1)).unwrap_err(),
        PlaceError::Unknown("minecraft:no_such_feature".into())
    );
}

#[test]
fn a_template_is_placed_rotated_and_over_loaded_chunks_only() {
    let Some(g) = generator() else { return };
    let request = |rotation: &str| PlaceRequest::Template {
        name: "minecraft:igloo/top".into(),
        rotation: rotation.into(),
        mirror: "NONE".into(),
        integrity: 1.0,
        seed: 0,
        strict: false,
    };
    let plain = g.place(&request("NONE"), (2, 64, 2), 1, &meadow(1)).expect("the igloo top");
    assert!(solid_count(&plain) > 20);
    let turned = g.place(&request("CLOCKWISE_90"), (2, 64, 2), 1, &meadow(1)).expect("rotated");
    assert_ne!(plain.blocks, turned.blocks);
    // Crossing into a chunk that is not loaded fails the whole placement.
    let mut world = meadow(1);
    world.unloaded.push((1, 0));
    let near_edge = g.place(&request("NONE"), (14, 64, 2), 1, &world);
    assert_eq!(near_edge.unwrap_err(), PlaceError::NotLoaded);
    let missing = PlaceRequest::Template {
        name: "minecraft:no_such_template".into(),
        rotation: "NONE".into(),
        mirror: "NONE".into(),
        integrity: 1.0,
        seed: 0,
        strict: false,
    };
    assert!(matches!(g.place(&missing, (2, 64, 2), 1, &meadow(1)), Err(PlaceError::Unknown(_))));
}

#[test]
fn integrity_rots_a_template() {
    let Some(g) = generator() else { return };
    let request = |integrity: f32| PlaceRequest::Template {
        name: "minecraft:igloo/top".into(),
        rotation: "NONE".into(),
        mirror: "NONE".into(),
        integrity,
        seed: 5,
        strict: false,
    };
    let whole = g.place(&request(1.0), (2, 64, 2), 1, &meadow(1)).unwrap();
    let rotten = g.place(&request(0.3), (2, 64, 2), 1, &meadow(1)).unwrap();
    assert!(solid_count(&rotten) < solid_count(&whole));
    // The seed makes it repeatable.
    let again = g.place(&request(0.3), (2, 64, 2), 99, &meadow(1)).unwrap();
    assert_eq!(rotten.blocks, again.blocks);
}

#[test]
fn a_jigsaw_grows_from_its_start_pool() {
    let Some(g) = generator() else { return };
    let request = PlaceRequest::Jigsaw {
        pool: "minecraft:village/plains/town_centers".into(),
        target: "minecraft:bottom".into(),
        max_depth: 3,
        keep_jigsaws: false,
        };
    let out = g.place(&request, (8, 64, 8), 3, &meadow(8)).expect("a village centre");
    assert!(solid_count(&out) > 100);
    let unknown = PlaceRequest::Jigsaw { pool: "minecraft:no_such_pool".into(), target: "minecraft:bottom".into(), max_depth: 3, keep_jigsaws: false };
    assert!(matches!(g.place(&unknown, (8, 64, 8), 3, &meadow(8)), Err(PlaceError::Unknown(_))));
    let no_target = PlaceRequest::Jigsaw {
        pool: "minecraft:village/plains/town_centers".into(),
        target: "minecraft:no_such_jigsaw".into(),
        max_depth: 3,
        keep_jigsaws: false,
    };
    assert_eq!(g.place(&no_target, (8, 64, 8), 3, &meadow(8)).unwrap_err(), PlaceError::Failed);
}

#[test]
fn a_structure_is_generated_for_the_chunk_and_placed() {
    let Some(g) = generator() else { return };
    let (x, z) = g.locate_structure("minecraft:village_plains", 0, 0, 100).expect("a plains village");
    let (cx, cz) = (x >> 4, z >> 4);
    // Shift the world so the village's chunk sits at the origin of the stub.
    struct Shifted(Meadow, i32, i32);
    impl PlaceWorld for Shifted {
        fn is_loaded(&self, cx: i32, cz: i32) -> bool {
            self.0.is_loaded(cx - self.1, cz - self.2)
        }
        fn block(&self, x: i32, y: i32, z: i32) -> Option<u32> {
            self.0.block(x, y, z)
        }
    }
    let world = Shifted(meadow(9), cx, cz);
    let request = PlaceRequest::Structure { id: "minecraft:village_plains".into() };
    let out = g.place(&request, (x, 64, z), 11, &world).expect("the village");
    assert!(solid_count(&out) > 500);
    let none = PlaceRequest::Structure { id: "minecraft:no_such_structure".into() };
    assert!(matches!(g.place(&none, (x, 64, z), 11, &world), Err(PlaceError::Unknown(_))));
    // A chunk the structure reaches into must be loaded.
    let tiny = Shifted(meadow(0), cx, cz);
    assert_eq!(g.place(&request, (x, 64, z), 11, &tiny).unwrap_err(), PlaceError::NotLoaded);
}

#[test]
fn keep_jigsaws_leaves_the_jigsaw_blocks() {
    let Some(g) = generator() else { return };
    let jigsaw = composter_data::blocks::block_id_by_name("minecraft:jigsaw");
    let count = |keep| {
        let request = PlaceRequest::Jigsaw {
            pool: "minecraft:village/plains/town_centers".into(),
            target: "minecraft:bottom".into(),
            max_depth: 3,
            keep_jigsaws: keep,
        };
        let out = g.place(&request, (8, 64, 8), 3, &meadow(8)).expect("a village centre");
        out.blocks
            .iter()
            .filter(|(_, s)| composter_data::blocks::block_id(composter_world::BlockState(*s)) == jigsaw)
            .count()
    };
    assert_eq!(count(false), 0);
    assert!(count(true) > 0);
}

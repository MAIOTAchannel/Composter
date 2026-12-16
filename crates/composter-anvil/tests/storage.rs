mod common;

use common::*;
use composter_anvil::{AnvilStorage, LightMode};
use composter_world::{BlockState, Chunk, ChunkStorage, StorageError};

fn open(world: &TempWorld) -> AnvilStorage {
    AnvilStorage::open(&world.0).unwrap()
}

#[test]
fn folder_layout_is_the_26_3_dimension_layout() {
    let world = TempWorld::new("layout");
    let mut s = open(&world);
    assert_eq!(s.region_dir(), world.region_dir());
    s.save(&simple_chunk(at(-1, 33), 1)).unwrap();
    s.flush().unwrap();
    assert!(
        world
            .0
            .join("dimensions/minecraft/overworld/region/r.-1.1.mca")
            .is_file()
    );
    let nether = AnvilStorage::open_dimension(&world.0, "minecraft:the_nether").unwrap();
    assert_eq!(
        nether.region_dir(),
        world.0.join("dimensions/minecraft/the_nether/region")
    );
    for bad in ["../x", "minecraft:../x", "minecraft", "a:b//c", "A:b", "a:"] {
        assert!(
            AnvilStorage::open_dimension(&world.0, bad).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn rich_chunk_round_trips_in_both_light_modes() {
    for mode in [LightMode::Recompute, LightMode::Persist] {
        let world = TempWorld::new("rich");
        let mut s = open(&world);
        s.set_light_mode(mode);
        let original = rich_chunk(at(5, -7));
        assert!(
            original.sections[0].blocks.palette().len() > 256,
            "test chunk must exceed 256 palette entries"
        );
        s.save(&original).unwrap();
        let loaded = s.load(at(5, -7)).unwrap().unwrap();
        assert_same_content(&original, &loaded, mode == LightMode::Persist);
        // Recompute mode rebuilds the standard per-column sky light.
        let sky = |c: &Chunk| c.sky_light_layers().map(|l| l.to_vec()).collect::<Vec<_>>();
        let mut fresh = original.clone();
        for sec in &mut fresh.sections {
            sec.block_light = None;
        }
        if mode == LightMode::Recompute {
            assert_eq!(sky(&loaded), sky(&fresh));
            assert!(loaded.sections[5].block_light.is_none());
        }
    }
}

#[test]
fn persisted_light_survives_unusual_values() {
    let world = TempWorld::new("light");
    let mut s = open(&world);
    s.set_light_mode(LightMode::Persist);
    let mut c = rich_chunk(at(0, 0));
    // A section whose sky light is fully dark and one without any computed light.
    c.sections[3].sky_light = Some(Box::new([0; 2048]));
    c.sections[4].sky_light = None;
    s.save(&c).unwrap();
    let loaded = s.load(at(0, 0)).unwrap().unwrap();
    assert!(
        loaded.sections[3]
            .sky_light
            .as_deref()
            .unwrap()
            .iter()
            .all(|&b| b == 0)
    );
    assert!(loaded.sections[4].sky_light.is_none());
    assert_same_content(&c, &loaded, true);
}

#[test]
fn survives_reopen() {
    let world = TempWorld::new("reopen");
    let chunk = rich_chunk(at(2, 3));
    {
        let mut s = open(&world);
        s.save(&chunk).unwrap();
        s.save(&simple_chunk(at(0, 0), 4)).unwrap();
        s.flush().unwrap();
    }
    let mut s = open(&world);
    assert_same_content(&chunk, &s.load(at(2, 3)).unwrap().unwrap(), false);
    assert!(s.load(at(0, 0)).unwrap().is_some());
    assert!(s.load(at(1, 1)).unwrap().is_none());
    // An absent region file is not created by a load.
    assert!(s.load(at(500, 500)).unwrap().is_none());
    assert!(!world.region_file(15, 15).exists());
}

#[test]
fn overwrite_growing_and_shrinking() {
    let world = TempWorld::new("resize");
    let mut s = open(&world);
    let small = simple_chunk(at(1, 1), 3);
    let big = rich_chunk(at(1, 1));
    let neighbour = rich_chunk(at(2, 1));
    s.save(&neighbour).unwrap();
    for round in 0..4 {
        s.save(&small).unwrap();
        assert_same_content(&small, &s.load(at(1, 1)).unwrap().unwrap(), false);
        s.save(&big).unwrap();
        assert_same_content(&big, &s.load(at(1, 1)).unwrap().unwrap(), false);
        // The neighbour is never disturbed.
        assert_same_content(&neighbour, &s.load(at(2, 1)).unwrap().unwrap(), false);
        let _ = round;
    }
    s.flush().unwrap();
    // Repeated rewrites reuse freed sectors instead of growing the file without bound.
    let len = file_len(&world.region_file(0, 0));
    for _ in 0..20 {
        s.save(&small).unwrap();
        s.save(&big).unwrap();
    }
    assert!(file_len(&world.region_file(0, 0)) <= len + 8 * 4096);
    drop(s);
    let mut s = open(&world);
    assert_same_content(&big, &s.load(at(1, 1)).unwrap().unwrap(), false);
}

#[test]
fn many_chunks_across_regions_including_negative_coordinates() {
    let world = TempWorld::new("many");
    let mut s = open(&world);
    let mut positions = Vec::new();
    for x in (-40..40).step_by(7) {
        for z in (-70..40).step_by(11) {
            positions.push(at(x, z));
        }
    }
    positions.push(at(-1, -1));
    positions.push(at(31, 31));
    positions.push(at(32, 32));
    positions.push(at(-32, -33));
    for (i, p) in positions.iter().enumerate() {
        s.save(&simple_chunk(*p, i as i32)).unwrap();
    }
    s.flush().unwrap();
    drop(s);
    let mut s = open(&world);
    let mut regions = std::collections::BTreeSet::new();
    for (i, p) in positions.iter().enumerate() {
        regions.insert((p.x >> 5, p.z >> 5));
        let loaded = s
            .load(*p)
            .unwrap()
            .unwrap_or_else(|| panic!("{p:?} missing"));
        assert_same_content(&simple_chunk(*p, i as i32), &loaded, false);
    }
    assert!(regions.len() >= 6, "{} regions", regions.len());
    for (rx, rz) in regions {
        assert!(world.region_file(rx, rz).is_file());
    }
    // More regions than the open-file cache holds.
    let mut s = open(&world);
    for i in 0..100 {
        s.save(&simple_chunk(at(i * 32, 0), i)).unwrap();
    }
    for i in 0..100 {
        assert!(s.load(at(i * 32, 0)).unwrap().is_some());
    }
}

#[test]
fn unknown_block_ids_do_not_break_saving() {
    let world = TempWorld::new("unknown");
    let mut s = open(&world);
    let mut c = Chunk::new(at(0, 0), "minecraft:plains");
    c.set_block(0, 0, 0, BlockState(4_000_000));
    c.set_block(1, 0, 0, BlockState::DIRT);
    s.save(&c).unwrap();
    let loaded = s.load(at(0, 0)).unwrap().unwrap();
    assert_eq!(loaded.get_block(0, 0, 0), BlockState::AIR);
    assert_eq!(loaded.get_block(1, 0, 0), BlockState::DIRT);
}

#[test]
fn load_error_type_is_storage_error() {
    // Documentation of the contract: errors are values, loads of other chunks go on.
    let world = TempWorld::new("contract");
    let mut s = open(&world);
    s.save(&simple_chunk(at(0, 0), 1)).unwrap();
    let r: Result<_, StorageError> = s.load(at(0, 0));
    assert!(r.is_ok());
}

/// Simulates a crash after the new chunk data was written but before the location
/// entry was switched (and after, as the control): the old chunk must be intact.
#[test]
fn old_chunk_survives_until_the_header_is_switched() {
    let world = TempWorld::new("crash");
    let (old, new) = (rich_chunk(at(1, 0)), simple_chunk(at(1, 0), 9));
    let other = rich_chunk(at(2, 0));
    let path = world.region_file(0, 0);
    {
        let mut s = open(&world);
        s.save(&old).unwrap();
        s.save(&other).unwrap();
        s.flush().unwrap();
    }
    let before = std::fs::read(&path).unwrap();
    {
        let mut s = open(&world);
        s.save(&new).unwrap();
        s.flush().unwrap();
    }
    let after = std::fs::read(&path).unwrap();
    assert!(after.len() >= before.len());

    // Everything the new save wrote except the header: location entry and timestamp of
    // slot 1 are still the old ones.
    let mut crashed = after.clone();
    for (range_start, len) in [(4usize, 4usize), (4096 + 4, 4)] {
        crashed[range_start..range_start + len]
            .copy_from_slice(&before[range_start..range_start + len]);
    }
    std::fs::write(&path, &crashed).unwrap();
    let mut s = open(&world);
    assert_same_content(&old, &s.load(at(1, 0)).unwrap().unwrap(), false);
    assert_same_content(&other, &s.load(at(2, 0)).unwrap().unwrap(), false);
    // The recovered storage keeps working and does not clobber the surviving data.
    s.save(&simple_chunk(at(3, 0), 1)).unwrap();
    assert_same_content(&old, &s.load(at(1, 0)).unwrap().unwrap(), false);
    drop(s);

    // Control: with the header switched the new chunk is visible.
    std::fs::write(&path, &after).unwrap();
    let mut s = open(&world);
    assert_same_content(&new, &s.load(at(1, 0)).unwrap().unwrap(), false);
}

#[test]
fn dimensions_keep_their_chunks_in_separate_region_folders() {
    let world = TempWorld::new("dimensions");
    let mut overworld = open(&world);
    let mut nether = AnvilStorage::open_dimension(&world.0, "minecraft:the_nether").unwrap();
    let mut end = AnvilStorage::open_dimension(&world.0, "minecraft:the_end").unwrap();
    overworld.save(&simple_chunk(at(2, 3), 1)).unwrap();
    nether.save(&simple_chunk(at(2, 3), 2)).unwrap();
    overworld.flush().unwrap();
    nether.flush().unwrap();
    end.flush().unwrap();
    assert!(world.0.join("dimensions/minecraft/overworld/region/r.0.0.mca").is_file());
    assert!(world.0.join("dimensions/minecraft/the_nether/region/r.0.0.mca").is_file());
    // The same chunk position holds different content in each dimension; the end has none.
    let a = overworld.load(at(2, 3)).unwrap().unwrap();
    let b = nether.load(at(2, 3)).unwrap().unwrap();
    assert_ne!(
        a.get_block(2, 100, 3),
        b.get_block(2, 100, 3),
        "the nether chunk is not the overworld chunk"
    );
    assert!(end.load(at(2, 3)).unwrap().is_none());
    // A fresh storage of the nether finds its own chunk again.
    drop(nether);
    let nether = AnvilStorage::open_dimension(&world.0, "minecraft:the_nether").unwrap();
    let mut nether = nether;
    assert!(nether.load(at(2, 3)).unwrap().is_some());
}

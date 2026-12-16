//! Smoke/regression tests for the assembled vanilla generator (no reference world needed).

use composter_world::{ChunkGenerator, ChunkPos};
use composter_worldgen::vanilla::generator::VanillaGenerator;

#[test]
fn overworld_chunk_is_deterministic_and_layered() {
    let g = VanillaGenerator::new("overworld", 1234567890123);
    let a = g.generate(ChunkPos { x: 3, z: -2 });
    let b = g.generate(ChunkPos { x: 3, z: -2 });
    let mut solid = 0;
    let mut air = 0;
    for y in -64..320 {
        for x in 0..16 {
            for z in 0..16 {
                let s = a.get_block(x, y, z);
                assert_eq!(s, b.get_block(x, y, z));
                if s.is_air() {
                    air += 1;
                } else {
                    solid += 1;
                }
            }
        }
    }
    assert!(solid > 20_000 && air > 20_000, "solid {solid} air {air}");
    assert!(!a.get_block(0, -64, 0).is_air(), "bedrock floor expected");
}

#[test]
fn nether_and_end_generate() {
    for dim in ["the_nether", "the_end"] {
        let g = VanillaGenerator::new(dim, 42);
        let c = g.generate(ChunkPos { x: 0, z: 0 });
        let mut solid = 0;
        for y in 0..256 {
            for x in 0..16 {
                for z in 0..16 {
                    if !c.get_block(x, y, z).is_air() {
                        solid += 1;
                    }
                }
            }
        }
        assert!(solid > 0, "{dim} produced an empty chunk");
    }
}

/// `EndSpikeFeature`: obsidian pillars with the heights and radii of the seed, a bedrock base
/// under the crystal and fire above it, iron bars around the guarded two.
#[test]
fn end_spikes_are_generated_at_the_vanilla_positions() {
    let seed = 4_242_i64;
    let generator = VanillaGenerator::new("the_end", seed);
    let spikes = composter_world::end::end_spikes(seed);
    let block = |chunk: &composter_world::Chunk, x: i32, y: i32, z: i32| {
        composter_data::blocks::name(chunk.get_block((x & 15) as usize, y, (z & 15) as usize))
            .unwrap_or("?")
            .to_string()
    };
    let mut guarded_seen = 0;
    for spike in &spikes {
        let chunk = generator.generate(ChunkPos {
            x: spike.center_x >> 4,
            z: spike.center_z >> 4,
        });
        assert_eq!(
            block(&chunk, spike.center_x, spike.height - 1, spike.center_z),
            "minecraft:obsidian"
        );
        assert_eq!(
            block(&chunk, spike.center_x, spike.height, spike.center_z),
            "minecraft:bedrock"
        );
        assert_eq!(
            block(&chunk, spike.center_x, spike.height + 1, spike.center_z),
            "minecraft:fire"
        );
        assert_eq!(
            block(&chunk, spike.center_x, spike.height + 6, spike.center_z),
            "minecraft:air"
        );
        if spike.guarded {
            guarded_seen += 1;
            assert_eq!(
                block(&chunk, spike.center_x + 2, spike.height + 3, spike.center_z),
                "minecraft:iron_bars"
            );
        }
    }
    assert_eq!(guarded_seen, 2);
}

#[test]
fn the_end_platform_is_generated_by_its_fixed_placement_feature() {
    // `minecraft:end_platform` is placed at (100, 49, 0): a 5x5 obsidian floor at y = 48, air above.
    let g = VanillaGenerator::new("the_end", 42);
    let chunk = g.generate(ChunkPos { x: 6, z: 0 });
    let obsidian = composter_data::blocks::default_state("minecraft:obsidian").unwrap();
    for z in 0..=2usize {
        for x in 2..=6usize {
            assert_eq!(chunk.get_block(x, 48, z), obsidian);
            for y in 49..52 {
                assert!(chunk.get_block(x, y, z).is_air());
            }
        }
    }
}

#[test]
fn map_structures_resolve_tags_and_skip_refused_starts() {
    if !composter_worldgen::vanilla::structure::template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    let g = VanillaGenerator::new("overworld", 1234567890123);
    assert_eq!(g.structures_of("#minecraft:on_treasure_maps"), ["buried_treasure"]);
    assert_eq!(g.structures_of("minecraft:mansion"), ["mansion"]);
    assert!(g.structures_of("#minecraft:not_a_tag").is_empty());
    let (id, x, z) = g
        .locate_map_structure("#minecraft:on_plains_village_maps", 0, 0, 100, &mut |_, _, _| true)
        .expect("a plains village within 100 spacings");
    assert_eq!(id, "village_plains");
    // Refusing the first hit (a claimed structure) finds another start.
    let (id2, x2, z2) = g
        .locate_map_structure("#minecraft:on_plains_village_maps", 0, 0, 100, &mut |_, sx, sz| (sx, sz) != (x, z))
        .expect("a second village");
    // Every candidate refused: nothing is found.
    assert!(g.locate_map_structure("#minecraft:on_plains_village_maps", 0, 0, 3, &mut |_, _, _| false).is_none());
    assert_eq!(id2, "village_plains");
    assert_ne!((x, z), (x2, z2));
}

#[test]
fn later_nether_neighbours_see_the_completed_centre_decoration() {
    // 26.3: two fresh tick-frozen runs, forceload -288 48 through -241 95.
    // These three entire chunks were identical in the two saves. A stale
    // predecessor loses the basalt/blackstone crossing their southern borders.
    let g = VanillaGenerator::new("the_nether", 1234567890123);
    for (x, y, z, name) in [
        (-276, 119, 77, "minecraft:basalt"),
        (-283, 120, 62, "minecraft:blackstone"),
        (-277, 80, 95, "minecraft:basalt"),
    ] {
        let c = g.generate(ChunkPos { x: x >> 4, z: z >> 4 });
        let state = c.get_block((x & 15) as usize, y, (z & 15) as usize);
        assert_eq!(composter_data::blocks::name(state), Some(name), "{x},{y},{z}");
    }
}

#[test]
fn nether_mushrooms_above_bright_lava_are_removed_after_placement() {
    // 26.3 places five red mushrooms here, then post-processes two away:
    // the lava diagonally below them supplies block light 13 via an air cell.
    let g = VanillaGenerator::new("the_nether", 1234567890123);
    let chunk = g.generate(ChunkPos { x: -18, z: 5 });
    let name = |x: i32, y, z: i32| {
        composter_data::blocks::name(chunk.get_block((x & 15) as usize, y, (z & 15) as usize))
    };
    for (x, z) in [(-284, 85), (-278, 90)] {
        assert_eq!(name(x, 76, z), Some("minecraft:air"));
    }
    for (x, y, z) in [(-285, 77, 87), (-287, 76, 88), (-278, 76, 91)] {
        assert_eq!(name(x, y, z), Some("minecraft:red_mushroom"));
    }
}

#[test]
fn nether_feature_window_is_independent_of_request_order() {
    // Stable positions in two independently saved 26.3 Nether references
    // per seed (with structures enabled). The neighbours must see the same
    // basalt/blackstone passes, even if that neighbouring chunk was requested
    // first on another worker.
    if !composter_worldgen::vanilla::structure::template::configure_dev_default() {
        return;
    }
    for (seed, x, y, z, expected) in [
        (1234567890123, -272, 64, 76, "minecraft:blackstone"),
        (20260101, 943, 12, -32, "minecraft:netherrack"),
        (8675309, 992, 3, -406, "minecraft:netherrack"),
    ] {
        let g = VanillaGenerator::new("minecraft:the_nether", seed);
        let pos = ChunkPos { x: x >> 4, z: z >> 4 };
        let first = g.generate(pos);
        let state = first.get_block((x & 15) as usize, y, (z & 15) as usize);
        assert_eq!(composter_data::blocks::name(state), Some(expected), "{seed} {x},{y},{z}");
        let (again, adjacent) = std::thread::scope(|scope| {
            let adjacent = scope.spawn(|| g.generate(ChunkPos { x: pos.x - 1, z: pos.z }));
            (g.generate(pos), adjacent.join().unwrap())
        });
        assert_eq!(adjacent.pos.x, pos.x - 1);
        for y in 0..256 {
            for z in 0..16 {
                for x in 0..16 {
                    assert_eq!(first.get_block(x, y, z), again.get_block(x, y, z));
                }
            }
        }
    }
}

#[test]
fn overworld_mushrooms_recheck_skylight_without_losing_podzol_override() {
    // Java 26.3 saves. At the western
    // edge of (44, -14), light can arrive even under part of the canopy.
    for (seed, x, y, z, below, expected) in [
        (20260101, 1043, 63, 1016, "minecraft:grass_block", "minecraft:air"),
        (8675309, 704, 68, -210, "minecraft:grass_block", "minecraft:air"),
        (8675309, 718, 69, -221, "minecraft:podzol", "minecraft:brown_mushroom"),
        // FallenTreeFeature uses flag 19. The decoration survives under full
        // skylight on this fallen jungle trunk even without a special substrate.
        (1234567890123, 109, 71, -487, "minecraft:jungle_log", "minecraft:red_mushroom"),
    ] {
        let g = VanillaGenerator::new("overworld", seed);
        let c = g.generate(ChunkPos { x: x >> 4, z: z >> 4 });
        let name = |y| composter_data::blocks::name(c.get_block((x & 15) as usize, y, (z & 15) as usize));
        assert_eq!(name(y - 1), Some(below), "{seed} {x},{y},{z}");
        assert_eq!(name(y), Some(expected), "{seed} {x},{y},{z}");
    }
}

#[test]
fn scheduled_aquifer_water_displaces_lava_and_notifies_neighbours_across_chunks() {
    use composter_data::blocks::{default_state, state_from_properties};
    let falling = state_from_properties("minecraft:water", &[("level", "8")]).unwrap();
    let hardened = default_state("minecraft:obsidian").unwrap();
    // Both 26.3 captures for each seed agree, including the falling water
    // (which the standard worldgen comparison can otherwise skip).
    for (seed, origin, remote) in [
        (777, (-1188, 1601), (-1184, 1605)),
        (12845, (516, 1018), (528, 1024)),
    ] {
        let g = VanillaGenerator::new("overworld", seed);
        // Request the far side first; its result must not rely on loading the
        // chunk where the initial water tick occurred.
        for ((x, z), expected) in [(remote, hardened), (origin, falling)] {
            let chunk = g.generate(ChunkPos {
                x: x >> 4,
                z: z >> 4,
            });
            assert_eq!(
                chunk.get_block((x & 15) as usize, -55, (z & 15) as usize),
                expected,
                "seed={seed} x={x} z={z}"
            );
        }
    }
}

#[test]
fn generation_order_reversal_and_two_thread_determinism() {
    let _ = composter_worldgen::vanilla::structure::template::configure_dev_default();
    for (dim, y0, y1, coords) in [
        ("overworld", -64, 320, vec![ChunkPos { x: -1, z: -1 }, ChunkPos { x: 0, z: -1 }, ChunkPos { x: -1, z: 0 }, ChunkPos { x: 0, z: 0 }]),
        ("the_nether", 0, 256, vec![ChunkPos { x: -18, z: 4 }, ChunkPos { x: -17, z: 4 }]),
        ("the_end", 0, 256, vec![ChunkPos { x: 0, z: 0 }, ChunkPos { x: 1, z: 0 }]),
    ] {
        let g_fwd = VanillaGenerator::new(dim, 20260101);
        let fwd: Vec<_> = coords.iter().map(|&p| g_fwd.generate(p)).collect();

        let g_rev = VanillaGenerator::new(dim, 20260101);
        let mut rev: Vec<_> = coords.iter().rev().map(|&p| g_rev.generate(p)).collect();
        rev.reverse();

        let g_par = VanillaGenerator::new(dim, 20260101);
        let (left, right) = coords.split_at(coords.len() / 2);
        let par = std::thread::scope(|s| {
            let h1 = s.spawn(|| left.iter().map(|&p| g_par.generate(p)).collect::<Vec<_>>());
            let h2 = s.spawn(|| right.iter().map(|&p| g_par.generate(p)).collect::<Vec<_>>());
            let mut v = h1.join().unwrap();
            v.extend(h2.join().unwrap());
            v
        });

        for i in 0..coords.len() {
            for y in y0..y1 {
                for z in 0..16 {
                    for x in 0..16 {
                        let b = fwd[i].get_block(x, y, z);
                        assert_eq!(b, rev[i].get_block(x, y, z), "{dim} rev mismatch at {:?} ({x},{y},{z})", coords[i]);
                        assert_eq!(b, par[i].get_block(x, y, z), "{dim} par mismatch at {:?} ({x},{y},{z})", coords[i]);
                    }
                }
            }
        }
    }
}

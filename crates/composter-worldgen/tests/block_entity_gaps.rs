//! Block entities of features and structures that were missing or shifted against the official 26.3
//! server (seed 20260101, `forceload`): dungeon chests (a feature of a neighbouring chunk puts them into
//! the chunk), the suspicious gravel of cold ocean ruins (`capped` processor: positions and loot table seeds)
//! and the `BiomeType` of an ocean ruin piece. The expected values are the official server's, read from its
//! region files (`structcmp` / `dungeoncmp` report them identical). Skipped when the vanilla jar for the
//! templates is not available.

use composter_nbt::{Compound, Tag};
use composter_world::{BlockEntity, BlockPos, Chunk, ChunkGenerator, ChunkPos};
use composter_worldgen::vanilla::generator::VanillaGenerator;
use composter_worldgen::vanilla::structure::template;

const SEED: i64 = 20260101;

fn generator() -> Option<VanillaGenerator> {
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return None;
    }
    Some(VanillaGenerator::new("overworld", SEED))
}

fn chunk_at(g: &VanillaGenerator, x: i32, z: i32) -> Chunk {
    g.generate(ChunkPos {
        x: x >> 4,
        z: z >> 4,
    })
}

#[test]
fn dungeon_chests_have_the_loot_table_and_seed_of_the_official_server() {
    let Some(g) = generator() else { return };
    // Chests of `minecraft:chests/simple_dungeon` with the `LootTableSeed` drawn in
    // `RandomizableContainer.setBlockEntityLootTable` order. These dungeons lie across a chunk border:
    // the chest belongs to the chunk that holds the block, not to the chunk whose features placed it
    // (they used to be missing).
    for ((x, y, z), seed) in [
        ((-66, -35, -514), -5744250200261415596i64),
        ((30, -28, -623), 4832019985308151116),
        ((31, -40, -561), 7526687843551626872),
    ] {
        let chunk = chunk_at(&g, x, z);
        let Some(BlockEntity::Container { loot_table, .. }) =
            chunk.block_entity(BlockPos::new(x, y, z))
        else {
            panic!("no dungeon chest at {x} {y} {z}");
        };
        assert_eq!(
            loot_table.as_ref().map(|(t, s)| (t.as_str(), *s)),
            Some(("minecraft:chests/simple_dungeon", seed)),
            "{x} {y} {z}"
        );
        let block = chunk.get_block((x & 15) as usize, y, (z & 15) as usize);
        assert_eq!(
            composter_data::blocks::name(block),
            Some("minecraft:chest"),
            "{x} {y} {z}"
        );
    }
}

#[test]
fn ocean_ruin_suspicious_gravel_sits_where_the_official_server_put_it() {
    let Some(g) = generator() else { return };
    // The cold ruin at chunk (-33, 43): the `capped` processor picks at most 5 blocks per piece with
    // `RandomSource.createThreadLocalInstance(seed).forkPositional().at(piece position)` (the legacy LCG, not
    // Xoroshiro), shuffles the processed blocks and replaces the gravel it finds.
    let expected = [
        ((-556, 37, 665), -7419035645655311782i64),
        ((-554, 37, 663), 1562546977500348262),
        ((-551, 37, 665), -5689769541243629420),
        ((-552, 35, 698), -8438048502727941624),
        ((-551, 35, 696), 6833992162356678947),
        ((-543, 16, 685), -5989967141302322201),
    ];
    for ((x, y, z), seed) in expected {
        let chunk = chunk_at(&g, x, z);
        let Some(BlockEntity::Brushable(b)) = chunk.block_entity(BlockPos::new(x, y, z)) else {
            panic!("no suspicious gravel at {x} {y} {z}");
        };
        assert_eq!(
            b.loot_table.as_ref().map(|(t, s)| (t.as_str(), *s)),
            Some(("minecraft:archaeology/ocean_ruin_cold", seed)),
            "{x} {y} {z}"
        );
    }
}

fn children<'a>(structures: &'a Compound, id: &str) -> &'a [Tag] {
    let start = structures.get("starts").unwrap().as_compound().unwrap()
        .get(id).unwrap().as_compound().unwrap();
    let Some(Tag::List(pieces)) = start.get("Children") else { panic!("no children for {id}") };
    pieces
}

#[test]
fn scattered_starts_save_the_post_placement_box_and_success_flags() {
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    // Complete starts sampled twice from independent 26.3 saves, seed 291.
    let g = VanillaGenerator::new("overworld", 291);
    let cases: [(&str, [i32; 6], i32, &[&str]); 3] = [
        ("minecraft:desert_pyramid", [2112, 62, 3696, 2132, 76, 3716], 63,
            &["hasPlacedChest0", "hasPlacedChest1", "hasPlacedChest2", "hasPlacedChest3"]),
        ("minecraft:jungle_pyramid", [80, 95, 320, 91, 104, 334], 95,
            &["placedMainChest", "placedHiddenChest", "placedTrap1", "placedTrap2"]),
        ("minecraft:swamp_hut", [544, 63, 528, 550, 69, 536], 63, &["Witch", "Cat"]),
    ];
    // Run the southeast pyramid section first: it contains no treasure chests.
    g.generate(ChunkPos { x: 133, z: 232 });
    for (id, bb, hpos, flags) in cases {
        let pos = ChunkPos { x: bb[0] >> 4, z: bb[2] >> 4 };
        let before = g.structures_nbt(pos.x, pos.z);
        let chunk = g.generate(pos);
        let tag = chunk.structures.as_ref().unwrap();
        assert_eq!(&before, tag);
        let [piece] = children(tag, id) else { panic!("expected one piece for {id}") };
        let c = piece.as_compound().unwrap();
        assert_eq!(c.get("BB"), Some(&Tag::IntArray(bb.to_vec())), "{id}");
        assert_eq!(c.get_i32("HPos"), Some(hpos), "{id}");
        for flag in flags {
            assert_eq!(c.get(flag), Some(&Tag::bool(true)), "{id} {flag}");
        }
        let starts = g.starts_in_chunk(pos.x, pos.z);
        let start = starts.iter().find(|s| s.id == id && s.chunk == (pos.x, pos.z)).unwrap();
        assert_eq!(start.pieces[0].bb.min_y, 64, "generation stub changed");
    }
}

#[test]
fn ocean_ruin_pieces_save_the_biome_type_and_final_height() {
    let Some(g) = generator() else { return };
    let starts = g.starts_in_window(-33, 43, -33, 43);
    let start = starts
        .iter()
        .find(|s| s.id == "minecraft:ocean_ruin_cold")
        .expect("the cold ruin");
    assert_eq!(start.pieces.len(), 15);
    let tag = g.structures_nbt(-33, 43);
    // Post-processing moves every section, including pieces in neighbouring chunks.
    let pieces = children(&tag, "minecraft:ocean_ruin_cold");
    assert_eq!(pieces.len(), 15);
    for (i, piece) in pieces.iter().enumerate() {
        let c = piece.as_compound().unwrap();
        assert_eq!(c.get_str("BiomeType"), Some("COLD"));
        assert_eq!(c.get_i32("TPY"), Some([16, 35, 39, 36, 37][i / 3]));
    }
    assert_eq!(
        pieces[0].as_compound().unwrap().get("BB"),
        Some(&Tag::IntArray(vec![-543, 16, 673, -528, 31, 688]))
    );
    // Saving must not shift the cached stub a second time.
    assert_eq!(g.structures_nbt(-33, 43), tag);
}

#[test]
fn shipwreck_sections_reuse_the_first_adjusted_height() {
    let Some(g) = generator() else { return };
    // Official 26.3, tick freeze, forceload add 288 1600 303 1631.
    // Generate the second half first: a second offset roll used to put it two blocks down.
    let stern = chunk_at(&g, 292, 1616);
    assert_eq!(block_name(&stern, 292, 58, 1616), "minecraft:water[level=0]");
    assert_eq!(block_name(&stern, 292, 59, 1616), "minecraft:birch_planks[]");
    assert!(matches!(stern.block_entity(BlockPos::new(293, 61, 1618)), Some(BlockEntity::Container { .. })));
    for (x, z, id, y, bounds) in [
        (18, 100, "minecraft:shipwreck_beached", 59, [288, 59, 1600, 296, 67, 1627]),
        (5, 28, "minecraft:shipwreck", 50, [80, 50, 451, 88, 58, 478]),
    ] {
        let tag = g.structures_nbt(x, z);
        let c = children(&tag, id)[0].as_compound().unwrap();
        assert_eq!(c.get_str("id"), Some("minecraft:shipwreck"));
        assert_eq!(c.get("height_adjusted"), Some(&Tag::Byte(1)));
        assert_eq!(c.get_i32("TPY"), Some(y));
        assert_eq!(c.get("BB"), Some(&Tag::IntArray(bounds.to_vec())));
    }
}

#[test]
fn ocean_ruin_drowned_use_the_region_random_and_keep_their_passengers() {
    let Some(g) = generator() else { return };
    // 26.3: freeze ticks before forceloading -560 656 through -513 703.
    let chunk = chunk_at(&g, -539, 679);
    let mut riders = Vec::new();
    let mut swimmers = Vec::new();
    for e in &chunk.generated_entities {
        let record = composter_anvil::entity_from_nbt(e);
        match record.id.as_str() {
            "minecraft:zombie_nautilus" => {
                assert_eq!(record.common.extra.get_str("variant"), Some("minecraft:temperate"));
                let [passenger] = record.common.passengers.as_slice() else { panic!("expected one rider") };
                assert_eq!(passenger.id, "minecraft:drowned");
                assert_eq!(passenger.position, record.position);
                let equipment = passenger.common.extra.get("equipment").unwrap().as_compound().unwrap();
                let held = equipment.get("mainhand").unwrap().as_compound().unwrap();
                assert_eq!(held.get_str("id"), Some("minecraft:trident"));
                riders.push(record.position);
            }
            "minecraft:drowned" => swimmers.push(record.position),
            _ => continue,
        }
        assert_eq!(e.get("PersistenceRequired"), Some(&Tag::Byte(1)));
    }
    riders.sort_by(|a, b| a[2].total_cmp(&b[2]));
    swimmers.sort_by(|a, b| a[2].total_cmp(&b[2]));
    assert_eq!(riders, [[-539.5, 17.0, 679.5], [-531.5, 17.0, 683.5]]);
    assert_eq!(swimmers, [[-537.5, 17.0, 680.5], [-536.5, 17.0, 681.5], [-536.5, 17.0, 682.5]]);
}

fn block_name(chunk: &Chunk, x: i32, y: i32, z: i32) -> String {
    let s = chunk.get_block((x & 15) as usize, y, (z & 15) as usize);
    let props: Vec<String> = composter_data::blocks::properties(s).map(|(k, v)| format!("{k}={v}")).collect();
    format!("{}[{}]", composter_data::blocks::name(s).unwrap_or("?"), props.join(","))
}

#[test]
fn floating_ocean_ruin_suspicious_gravel_falls_and_breaks() {
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    // Seed 8675309, the cold ruin started at chunk (41, 44): these suspicious gravel blocks of the
    // ruin's templates rest on water. Every block a template places gets `updateShape`, which for a
    // `BrushableBlock` schedules a tick; when the chunk is loaded the tick turns the block into a
    // falling block entity with `disableDrop`, which breaks on landing. The official server has
    // water and no block entity there.
    let g = VanillaGenerator::new("overworld", 8675309);
    for (x, y, z) in [(677, 39, 694), (676, 38, 693), (676, 36, 713)] {
        let chunk = chunk_at(&g, x, z);
        assert!(chunk.block_entity(BlockPos::new(x, y, z)).is_none(), "{x} {y} {z}");
        assert_eq!(block_name(&chunk, x, y, z), "minecraft:water[level=0]", "{x} {y} {z}");
    }
}

#[test]
fn floating_ocean_ruin_gravel_lands_on_the_first_block_below() {
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    // Seed 777, the cold ruin cluster around chunk (-73, 105): gravel of a ruin floor over a water
    // pocket falls (`FallingBlock.tick`), lands on the gravel below and the water flows into the cells
    // it left. The values are the official server's.
    let g = VanillaGenerator::new("overworld", 777);
    for ((x, y, z), expected) in [
        ((-1164, 43, 1685), "minecraft:gravel[]"),
        ((-1163, 43, 1686), "minecraft:gravel[]"),
        ((-1165, 47, 1691), "minecraft:gravel[]"),
        ((-1164, 48, 1685), "minecraft:water[level=8]"),
        ((-1163, 48, 1691), "minecraft:water[level=2]"),
        ((-1161, 48, 1683), "minecraft:water[level=1]"),
    ] {
        let chunk = chunk_at(&g, x, z);
        assert_eq!(block_name(&chunk, x, y, z), expected, "{x} {y} {z}");
    }
}

#[test]
fn cold_ruin_stairs_retain_water_across_layers_and_next_to_ice() {
    use composter_data::blocks::{FluidKind, fluid, name};
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    // Both official 26.3 saves for each seed agree here. The last case
    // displaces packed ice and requires filling from a neighbouring source.
    for (seed, x, y, z) in [
        (99, 1602, 52, 1784),
        (777, -1161, 53, 1665),
        (20261213, -1280, 54, 1337),
    ] {
        let g = VanillaGenerator::new("overworld", seed);
        let chunk = chunk_at(&g, x, z);
        let state = chunk.get_block((x & 15) as usize, y, (z & 15) as usize);
        assert_eq!(name(state), Some("minecraft:stone_brick_stairs"));
        assert!(
            fluid(state).is_some_and(|f| f.kind == FluidKind::Water && f.is_source),
            "seed={seed} at {x} {y} {z}"
        );
    }
}

#[test]
fn reloaded_jigsaw_restores_template_box_without_mutating_fresh_layout() {
    use composter_worldgen::vanilla::structure::{jigsaw, nbt};
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    let g = VanillaGenerator::new("overworld", 5912);
    let id = "minecraft:pillager_outpost";
    let fresh = g.generate(ChunkPos { x: 77, z: -32 }).structures.unwrap();
    let mut disk = fresh.clone();
    let bb = |tag: &Compound| children(tag, id)[1].as_compound().unwrap().get("BB").unwrap().clone();
    // Official 26.3: direct generation and after loading the serialized start.
    assert_eq!(bb(&fresh), Tag::IntArray(vec![1232, 69, -511, 1263, 74, -496]));
    assert_eq!(jigsaw::restore_loaded_bounds(&mut disk), 3);
    assert_eq!(bb(&disk), Tag::IntArray(vec![1232, 69, -511, 1263, 72, -496]));
    assert_eq!(jigsaw::restore_loaded_bounds(&mut disk), 0);
    let info = nbt::loaded_starts(77, -32, |x, z| ((x, z) == (77, -32)).then_some(&disk)).unwrap();
    let outpost = info.iter().find(|s| s.id == id).unwrap();
    assert_eq!(outpost.pieces[1][4], 72);
    assert_eq!(g.structures_nbt(77, -32), fresh);

    // The persisted pool element may be foreign even when the start id
    // resembles a vanilla village or outpost. Do not read it as a path.
    let mut foreign = fresh.clone();
    let Tag::Compound(starts) = foreign.0.get_mut("starts").unwrap() else { panic!() };
    let Tag::Compound(start) = starts.0.get_mut(id).unwrap() else { panic!() };
    let Tag::List(pieces) = start.0.get_mut("Children").unwrap() else { panic!() };
    let Tag::Compound(piece) = &mut pieces[1] else { panic!() };
    let Tag::Compound(element) = piece.0.get_mut("pool_element").unwrap() else { panic!() };
    element.insert("location", "custom:other_template");
    assert_eq!(jigsaw::restore_loaded_bounds(&mut foreign), 2);
    assert_eq!(bb(&foreign), bb(&fresh));
}

#[test]
fn loaded_starts_follow_signed_references_and_reject_incomplete_data() {
    use composter_worldgen::vanilla::structure::nbt;
    let id = "minecraft:ruined_portal";
    let owner = (-17_i32, -40_i32);
    let packed = i64::from(owner.0 as u32) | (i64::from(owner.1 as u32) << 32);
    let target = Compound::new().with("References", Compound::new().with(id, Tag::LongArray(vec![packed])));
    let child = Compound::new().with("BB", Tag::IntArray(vec![-256, 40, -639, -241, 55, -624]));
    let start = Compound::new().with("id", id).with("ChunkX", owner.0).with("ChunkZ", owner.1)
        .with("Children", Tag::List(vec![Tag::Compound(child)]));
    let source = Compound::new().with("starts", Compound::new().with(id, start));
    assert!(nbt::loaded_starts(-16, -40, |x, _| (x == -16).then_some(&target)).is_none());
    let loaded = nbt::loaded_starts(-16, -40, |x, z| match (x, z) {
        (-16, -40) => Some(&target),
        (-17, -40) => Some(&source),
        _ => None,
    }).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].bounds, [-256, 40, -639, -241, 55, -624]);
    assert!(nbt::loaded_starts(0, 0, |_, _| Some(&target)).is_none());
}

#[test]
fn end_city_saves_short_template_names() {
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    // 26.3 seed 8675309: folder is used to load, not saved in the piece.
    let g = VanillaGenerator::new("the_end", 8675309);
    let generated = g.generate(ChunkPos { x: 0, z: 65 });
    let tag = generated.structures.as_ref().unwrap();
    let pieces = children(tag, "minecraft:end_city");
    assert_eq!(pieces.len(), 11);
    let piece = |i: usize| pieces[i].as_compound().unwrap();
    assert_eq!(piece(0).get_str("Template"), Some("base_floor"));
    assert_eq!(piece(10).get_str("Template"), Some("fat_tower_top"));
    assert_eq!(&g.structures_nbt(0, 65), tag);
}

#[test]
fn igloo_boxes_follow_the_entrance_height_without_moving_saved_template_origins() {
    let Some(g) = generator() else { return };
    for (x, z, expected_len, expected_box, tpy) in [
        (52, -11, 1, [830, 62, -174, 837, 66, -168], 90),
        (53, 3, 9, [848, 51, 46, 854, 56, 54], 63),
    ] {
        let initial = g.structures_nbt(x, z);
        let chunk = g.generate(ChunkPos { x, z });
        let tag = chunk.structures.as_ref().unwrap();
        assert_eq!(&initial, tag);
        let pieces = children(tag, "minecraft:igloo");
        assert_eq!(pieces.len(), expected_len);
        let first = pieces[0].as_compound().unwrap();
        assert_eq!(first.get("BB"), Some(&Tag::IntArray(expected_box.to_vec())));
        assert_eq!(first.get_i32("TPY"), Some(tpy));
        let top = pieces.last().unwrap().as_compound().unwrap();
        assert_eq!(top.get_i32("TPY"), Some(90));
    }
}

#[test]
fn rotated_portals_preserve_off_chunk_starts_without_inventing_self_references() {
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    // Both 26.3 saves list the start in the source and its reference in
    // the neighbouring section, even when the rotated box misses the source.
    let g = VanillaGenerator::new("overworld", 5912);
    for (x, z, nx, nz, id, expected_box) in [
        (-17, -40, -16, -40, "minecraft:ruined_portal", [-256, 40, -639, -241, 55, -624]),
        (144, 5, 144, 4, "minecraft:ruined_portal_desert", [2306, 68, 69, 2312, 77, 78]),
    ] {
        let start = g.generate(ChunkPos { x, z }).structures.unwrap();
        let piece = children(&start, id)[0].as_compound().unwrap();
        assert_eq!(piece.get("BB"), Some(&Tag::IntArray(expected_box.to_vec())));
        assert!(start.get("References").unwrap().as_compound().unwrap().get(id).is_none());
        let target = g.generate(ChunkPos { x: nx, z: nz }).structures.unwrap();
        let refs = target.get("References").unwrap().as_compound().unwrap();
        let owner = i64::from(x as u32) | (i64::from(z as u32) << 32);
        assert_eq!(refs.get(id), Some(&Tag::LongArray(vec![owner])));
        assert!(target.get("starts").unwrap().as_compound().unwrap().get(id).is_none());
    }
}

#[test]
fn buried_treasure_saves_the_chest_position_and_keeps_the_layout_reusable() {
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    for (seed, x, y, z) in [(7249, -39, 59, 121), (5912, 457, 62, 297), (8675309, 185, 61, 169)] {
        let g = VanillaGenerator::new("overworld", seed);
        let (cx, cz) = (x >> 4, z >> 4);
        let tag = g.generate(ChunkPos { x: cx, z: cz }).structures.unwrap();
        let id = "minecraft:buried_treasure";
        let piece = children(&tag, id)[0].as_compound().unwrap();
        assert_eq!(piece.get("BB"), Some(&Tag::IntArray(vec![x, y, z, x, y, z])));
        let starts = g.starts_in_window(cx, cz, cx, cz);
        assert_eq!(starts.iter().find(|s| s.id == id).unwrap().pieces[0].bb.min_y, 90);
    }
}

#[test]
fn fortress_saves_processed_spawner_but_not_remote_chests() {
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    let g = VanillaGenerator::new("the_nether", 7249);
    let start = g.generate(ChunkPos { x: -10, z: -21 }).structures.unwrap();
    let pieces = children(&start, "minecraft:fortress");
    assert_eq!(pieces[5].as_compound().unwrap().get("Mob"), Some(&Tag::bool(true)));
    for i in [19, 79] {
        assert_eq!(pieces[i].as_compound().unwrap().get("Chest"), Some(&Tag::bool(true)));
    }

    // A later first-save snapshot can see these two FULL chunks but has no
    // evidence for the other remote corridors. Their flags must stay pending.
    let throne = g.generate(ChunkPos { x: -8, z: -20 });
    let turn = g.generate(ChunkPos { x: -7, z: -22 });
    let saved = composter_worldgen::vanilla::structure::placed::complete_generated(&start, |x, z| {
        match (x, z) {
            (-8, -20) => Some(&throne.generated_block_entities),
            (-7, -22) => Some(&turn.generated_block_entities),
            _ => None,
        }
    }).unwrap();
    let updated = children(&saved, "minecraft:fortress");
    assert_eq!(updated[13].as_compound().unwrap().get("Mob"), Some(&Tag::bool(true)));
    assert_eq!(updated[58].as_compound().unwrap().get("Chest"), Some(&Tag::bool(false)));
    for i in [19, 79, 128, 132] {
        assert_eq!(updated[i].as_compound().unwrap().get("Chest"), Some(&Tag::bool(true)));
    }
    // In the official partial window the upper-right corner reached FULL.
    // Its two neighbouring corridors ran FEATURES (initialize_light on disk).
    // Neither chest is a block entity of the corner's own column.
    let corner = g.generate(ChunkPos { x: -7, z: -24 });
    for (pos, table) in &corner.generated_structure_chests {
        assert_ne!(pos.chunk(), corner.pos);
        assert_eq!(*table, "minecraft:chests/nether_bridge");
    }
    assert!(corner.generated_block_entities.iter().all(|tile| {
        (tile.get_i32("x").unwrap() >> 4, tile.get_i32("z").unwrap() >> 4) == (-7, -24)
    }));
    let full = composter_worldgen::vanilla::structure::placed::complete_resident(&saved, |x, z| {
        ((x, z) == (-7, -24)).then_some(&corner)
    }).unwrap();
    let completed = children(&full, "minecraft:fortress");
    for i in [128, 132] {
        assert_eq!(completed[i].as_compound().unwrap().get("Chest"), Some(&Tag::bool(false)));
    }
    for i in [19, 79] {
        assert_eq!(completed[i].as_compound().unwrap().get("Chest"), Some(&Tag::bool(true)));
    }
    assert_eq!(g.structures_nbt(-10, -21), start, "the generator cache is immutable");
}

#[test]
fn mineshaft_uses_actual_spider_placement_in_the_local_window() {
    let Some(g) = generator() else { return };
    let start = g.generate(ChunkPos { x: -59, z: -30 }).structures.unwrap();
    let pieces = children(&start, "minecraft:mineshaft");
    assert_eq!(pieces[38].as_compound().unwrap().get("hps"), Some(&Tag::bool(true)));
    assert_eq!(&g.structures_nbt(-59, -30), &start);
}

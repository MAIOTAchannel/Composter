//! Trial chambers (`minecraft:trial_chambers`, a jigsaw structure with pool aliases, dimension padding,
//! `ignore_waterlogging` and `encapsulate` terrain adaptation). The expected values were measured
//! against an official 26.3 server (seed 20260101, `forceload`): the piece list of each start is
//! identical NBT, the block entities below are identical after decoding, and so are the locate results.
//! Skipped when the vanilla jar for the templates is not available.

use composter_world::{BlockEntity, BlockPos, Chunk, ChunkGenerator, ChunkPos, ChunkStorage};
use composter_worldgen::vanilla::generator::VanillaGenerator;
use composter_worldgen::vanilla::structure::jigsaw::ElementKind;
use composter_worldgen::vanilla::structure::start::PieceData;
use composter_worldgen::vanilla::structure::template;

const SEED: i64 = 20260101;
const ID: &str = "minecraft:trial_chambers";

fn generator() -> Option<VanillaGenerator> {
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return None;
    }
    Some(VanillaGenerator::new("overworld", SEED))
}

fn chunk_of(g: &VanillaGenerator, x: i32, z: i32) -> Chunk {
    g.generate(ChunkPos { x, z })
}

fn at(chunk: &Chunk, x: i32, y: i32, z: i32) -> Option<&BlockEntity> {
    chunk.block_entity(BlockPos::new(x, y, z))
}

#[test]
fn trial_chamber_starts_have_the_piece_counts_of_the_official_server() {
    let Some(g) = generator() else { return };
    // (start chunk, pieces): the official server's piece lists for these starts are identical.
    for (chunk, pieces) in [((1, -31), 294), ((45, 4), 313), ((-31, 40), 330)] {
        let starts = g.starts_in_window(chunk.0, chunk.1, chunk.0, chunk.1);
        let start = starts.iter().find(|s| s.id == ID && s.chunk == chunk).unwrap_or_else(|| panic!("no start at {chunk:?}"));
        assert_eq!(start.pieces.len(), pieces, "{chunk:?}");
        // `start_height` is uniform -40..-20 and the pieces stay inside max_distance_from_center (116)
        // and the dimension padding (10): -64 + 10 ..= 319 - 10.
        let first = &start.pieces[0];
        assert!((-40..=-20).contains(&first.bb.min_y), "{:?}", first.bb);
        for p in &start.pieces {
            assert!(p.bb.min_y >= -54 && p.bb.max_y <= 309, "{:?}", p.bb);
            assert!((p.bb.min_x - (chunk.0 * 16 + 8)).abs() <= 116 + 64, "{:?}", p.bb);
        }
    }
}

#[test]
fn the_start_pool_aliases_are_resolved_into_concrete_spawner_pools() {
    let Some(g) = generator() else { return };
    let starts = g.starts_in_window(1, -31, 1, -31);
    let start = starts.iter().find(|s| s.id == ID).expect("the start");
    let locations: Vec<String> = start
        .pieces
        .iter()
        .filter_map(|p| match &p.data {
            PieceData::Jigsaw(j) => match &j.element.kind {
                ElementKind::Single { location, .. } => Some(location.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert!(locations.iter().any(|l| l.contains("trial_chambers/spawner/")), "no spawner pieces in {locations:?}");
    assert!(locations.iter().all(|l| !l.contains("/contents/")), "an alias pool was placed as itself");
}

#[test]
fn generated_chambers_carry_their_block_entities_with_the_official_values() {
    let Some(g) = generator() else { return };
    let chunk = chunk_of(&g, -2, -31);
    // A vault with the ominous key and reward table.
    let Some(BlockEntity::Vault(vault)) = at(&chunk, -29, -30, -487) else { panic!("no vault: {:?}", at(&chunk, -29, -30, -487)) };
    assert_eq!(vault.loot_table, "minecraft:chests/trial_chambers/reward_ominous");
    let key = composter_data::items::id("minecraft:ominous_trial_key").expect("item");
    assert_eq!(vault.key_item.as_ref().map(|k| (k.item, k.count)), Some((key, 1)));
    // A dispenser with a water bucket in the middle slot (the template's items are kept).
    let Some(BlockEntity::Container { items, .. }) = at(&chunk, -17, -32, -487) else { panic!("no dispenser") };
    let bucket = composter_data::items::id("minecraft:water_bucket").expect("item");
    assert_eq!(items[4].as_ref().map(|s| s.item), Some(bucket));
    assert_eq!(items.iter().flatten().count(), 1);
    // The chunk's NBT list keeps the vault for the region file.
    assert!(chunk.generated_block_entities.iter().any(|e| e.get_str("id") == Some("minecraft:vault")));

    // A trial spawner names its configs by registry id; `spawn_data` stays empty until it first runs.
    let chunk = chunk_of(&g, -2, -32);
    let Some(BlockEntity::TrialSpawner(spawner)) = at(&chunk, -28, -32, -498) else { panic!("no trial spawner") };
    assert_eq!(spawner.normal_config.as_ref().and_then(|t| t.as_str()), Some("minecraft:trial_chamber/ranged/poison_skeleton/normal"));
    assert_eq!(spawner.ominous_config.as_ref().and_then(|t| t.as_str()), Some("minecraft:trial_chamber/ranged/poison_skeleton/ominous"));
    assert_eq!(spawner.target_cooldown_length, 36000);
    assert_eq!(spawner.required_player_range, 14);
}

#[test]
fn loot_chests_and_pots_get_the_official_loot_table_seeds() {
    let Some(g) = generator() else { return };
    let chunk = chunk_of(&g, 1, -31);
    // The seed of each chest is drawn from the chunk's structure random in placement order: the
    // official server's `LootTableSeed` (so a pot or crafter earlier in the order is counted too).
    let expected = [
        ((22, -45, -489), "minecraft:chests/trial_chambers/supply", 2671205788971601456i64),
        ((20, -37, -485), "minecraft:chests/trial_chambers/corridor", 3726404136242651045),
        ((23, -37, -489), "minecraft:chests/trial_chambers/corridor", -5802231250967716145),
        ((17, -35, -491), "minecraft:chests/trial_chambers/corridor", -5061466422299858574),
        ((28, -30, -489), "minecraft:chests/trial_chambers/corridor", 4068206703507094682),
    ];
    for ((x, y, z), table, seed) in expected {
        let Some(BlockEntity::Container { loot_table, .. }) = at(&chunk, x, y, z) else { panic!("no chest at {x} {y} {z}") };
        assert_eq!(loot_table.as_ref().map(|(t, s)| (t.as_str(), *s)), Some((table, seed)), "{x} {y} {z}");
    }
    // A decorated pot waits for its loot table (kept as generated), with a drawn seed.
    let pot = chunk.generated_block_entities.iter().find(|e| e.get_str("id") == Some("minecraft:decorated_pot")).expect("a pot");
    assert!(pot.get_str("LootTable").is_some_and(|t| t.starts_with("minecraft:pots/trial_chambers/")));
    assert!(pot.get("LootTableSeed").is_some());
}

#[test]
fn trial_spawners_vaults_and_pots_survive_a_save_and_reload() {
    let Some(g) = generator() else { return };
    let dir = std::env::temp_dir().join(format!("composter-trial-chambers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut storage = composter_anvil::AnvilStorage::open(&dir).unwrap();
    let before: Vec<Chunk> = [(-2, -31), (-2, -32), (1, -31)].iter().map(|&(x, z)| chunk_of(&g, x, z)).collect();
    for c in &before {
        storage.save(c).unwrap();
    }
    storage.flush().unwrap();
    drop(storage);
    let mut storage = composter_anvil::AnvilStorage::open(&dir).unwrap();
    for c in &before {
        let loaded = storage.load(c.pos).unwrap().expect("saved chunk");
        let kinds = |chunk: &Chunk| {
            let mut v: Vec<(i32, i32, i32, String)> = chunk
                .block_entities()
                .filter(|(_, e)| matches!(e, BlockEntity::TrialSpawner(_) | BlockEntity::Vault(_) | BlockEntity::Opaque))
                .map(|(p, e)| (p.x, p.y, p.z, format!("{:?}", e).split(['(', ' ']).next().unwrap().to_string()))
                .collect();
            v.sort();
            v
        };
        assert_eq!(kinds(&loaded), kinds(c), "{:?}", c.pos);
    }
    let any_spawner = before.iter().any(|c| c.block_entities().any(|(_, e)| matches!(e, BlockEntity::TrialSpawner(_))));
    assert!(any_spawner);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn locate_structure_follows_the_ring_search_of_the_official_server() {
    let Some(g) = generator() else { return };
    // Each answer is the official server's `/locate structure minecraft:trial_chambers` from that origin.
    // From (0, 0) a nearer start exists at (-256, 176), but it lies in the same ring as (208, 272), which
    // is found first (x outer, z inner), so the official answer is not the closest start.
    for (origin, want) in [((0, 0), (208, 272)), ((800, -500), (848, -432)), ((-2000, 1500), (-1888, 1200)), ((3000, 3000), (2720, 2880))] {
        assert_eq!(g.locate_structure(ID, origin.0, origin.1, 100), Some(want), "{origin:?}");
    }
}

//! Biome sources against values printed by the official 26.3 server code
//! (`MultiNoiseBiomeSource` / `TheEndBiomeSource` resolvers, `BiomeManager.getBiome` and
//! `createResolverForChunk` in chunk fill order), see `tests/fixtures/vanilla_biomes.txt`:
//!
//! - `q <dim> <seed> qx qy qz biome`: quart lookups, in file order per (dim, seed);
//! - `b <dim> <seed> x y z biome`: block lookups through `BiomeManager`;
//! - `chunk <dim> <seed> cx cz biome...`: every quart cell of a chunk in fill order
//!   (section, x, y, z), names without the `minecraft:` prefix.

use std::collections::BTreeMap;

use composter_worldgen::vanilla::biome::{
    BiomeContext, BiomeManager, BiomeSource, LastLeaf, Parameter, ParameterList, ParameterPoint,
    Preset, TargetPoint, biome_id, biome_name, obfuscate_seed,
};
use composter_worldgen::vanilla::density::{Compiler, RandomState};

fn dimension_height(dim: &str) -> (i32, i32) {
    match dim {
        "overworld" => (-64, 384),
        _ => (0, 128),
    }
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn biomes_match_vanilla() {
    let mut groups: BTreeMap<(String, String, i64), Vec<Vec<&str>>> = BTreeMap::new();
    let fixtures = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/vanilla_biomes.txt")).expect("supply the local reference fixture");
    for line in fixtures.lines().filter(|l| !l.trim().is_empty()) {
        let t: Vec<&str> = line.split_whitespace().collect();
        let key = (t[0].to_string(), t[1].to_string(), t[2].parse().unwrap());
        groups.entry(key).or_default().push(t[3..].to_vec());
    }
    let mut checked = 0;
    for ((mode, dim, seed), rows) in &groups {
        let state = RandomState::new(*seed, false);
        let mut compiler = Compiler::new(&state);
        let source = BiomeSource::for_dimension(&state, &mut compiler, dim);
        let manager = BiomeManager::from_world_seed(*seed);
        let mut ctx = BiomeContext::new();
        for row in rows {
            let n: Vec<i32> = row
                .iter()
                .take(if mode == "chunk" { 2 } else { 3 })
                .map(|s| s.parse().unwrap())
                .collect();
            match mode.as_str() {
                "q" => {
                    let got = source.biome_at_quart(&mut ctx, n[0], n[1], n[2]);
                    assert_eq!(biome_name(got), row[3], "{dim} seed {seed} quart {n:?}");
                    checked += 1;
                }
                "b" => {
                    let got = manager.get_biome(n[0], n[1], n[2], |x, y, z| {
                        source.biome_at_quart(&mut ctx, x, y, z)
                    });
                    assert_eq!(biome_name(got), row[3], "{dim} seed {seed} block {n:?}");
                    checked += 1;
                }
                "chunk" => {
                    let (min_y, height) = dimension_height(dim);
                    let cells = source.fill_chunk(&mut ctx, n[0], n[1], min_y, height);
                    let qh = height >> 2;
                    let mut expected = row[2..].iter();
                    for sy in (0..qh).step_by(4) {
                        for x in 0..4 {
                            for y in sy..sy + 4 {
                                for z in 0..4 {
                                    let got = cells[((y * 4 + z) * 4 + x) as usize];
                                    let want = format!("minecraft:{}", expected.next().unwrap());
                                    assert_eq!(
                                        biome_name(got),
                                        want,
                                        "{dim} seed {seed} chunk {n:?} cell {x} {y} {z}"
                                    );
                                    checked += 1;
                                }
                            }
                        }
                    }
                    assert!(expected.next().is_none());
                }
                other => panic!("unknown fixture mode {other}"),
            }
        }
    }
    assert!(checked > 4000, "only {checked} cells checked");
}

#[test]
fn obfuscated_seed_matches_vanilla() {
    assert_eq!(obfuscate_seed(1234567890123), 5318346877068299412);
    assert_eq!(obfuscate_seed(-42), 4495038493438587922);
}

#[test]
fn presets_have_vanilla_sizes() {
    assert_eq!(Preset::Overworld.parameters().values.len(), 7594);
    assert_eq!(Preset::Nether.parameters().values.len(), 5);
    let first = &Preset::Overworld.parameters().values[0];
    assert_eq!(biome_name(first.1), "minecraft:mushroom_fields");
    assert_eq!(first.0.continentalness, Parameter { min: -12000, max: -10500 });
}

/// A small xorshift for reproducible targets.
fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn rtree_search_finds_the_closest_entry() {
    let list = Preset::Overworld.parameters();
    let mut last = LastLeaf::default();
    let mut rng = 0x9e3779b97f4a7c15u64;
    for _ in 0..20000 {
        let mut v = [0i64; 6];
        for x in &mut v {
            *x = (next(&mut rng) % 25000) as i64 - 12500;
        }
        let target = TargetPoint {
            temperature: v[0],
            humidity: v[1],
            continentalness: v[2],
            erosion: v[3],
            depth: v[4],
            weirdness: v[5],
        };
        let found = list.find_value(&target, &mut last);
        let best = list.find_value_brute_force(&target);
        let fitness = |b| {
            list.values
                .iter()
                .filter(|(_, id)| *id == b)
                .map(|(p, _)| p.fitness(&target))
                .min()
                .unwrap()
        };
        assert_eq!(fitness(found), fitness(best), "{target:?}");
    }
}

#[test]
fn ties_keep_the_previous_result() {
    let point = |t: f32| ParameterPoint {
        temperature: Parameter::span(t, t + 0.5),
        humidity: Parameter::point(0.0),
        continentalness: Parameter::point(0.0),
        erosion: Parameter::point(0.0),
        depth: Parameter::point(0.0),
        weirdness: Parameter::point(0.0),
        offset: 0,
    };
    let a = biome_id("plains").unwrap();
    let b = biome_id("desert").unwrap();
    let list = ParameterList::new(vec![(point(-0.5), a), (point(0.0), b)]);
    let at = |t: i64| TargetPoint {
        temperature: t,
        ..TargetPoint::default()
    };
    let mut last = LastLeaf::default();
    // Exactly on the shared boundary both entries are at distance 0: the result depends on
    // what was found before.
    assert_eq!(list.find_value(&at(-1000), &mut last), a);
    assert_eq!(list.find_value(&at(0), &mut last), a);
    assert_eq!(list.find_value(&at(1000), &mut last), b);
    assert_eq!(list.find_value(&at(0), &mut last), b);
}

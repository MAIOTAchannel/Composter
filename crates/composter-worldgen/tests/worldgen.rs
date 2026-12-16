use std::collections::{BTreeMap, BTreeSet, HashMap};

use composter_data::blocks::{self, STATE_COUNT};
use composter_world::{BlockState, Chunk, ChunkGenerator, ChunkPos, HeightmapKind, WORLD_MIN_Y};
use composter_worldgen::{Biome, NoiseGenerator, SEA_LEVEL, SharedGenerator};

const SEED: i64 = 20_261_209;

/// Centres (in chunks) of mixed regions the block-level tests look at.
const REGIONS: [(i32, i32); 5] = [(0, 0), (40, 40), (-60, 25), (100, -80), (-130, -120)];

/// Nearest chunk to the origin whose centre and four corners (3 chunks out) all
/// satisfy `pred`, so a 7x7 region around it is entirely that kind of terrain.
fn find_region(g: &NoiseGenerator, pred: impl Fn(Biome) -> bool) -> (i32, i32) {
    for r in 0..300i32 {
        for cz in -r..=r {
            for cx in -r..=r {
                if cx.abs().max(cz.abs()) != r {
                    continue;
                }
                let ok = [(0, 0), (3, 3), (-3, 3), (3, -3), (-3, -3)]
                    .iter()
                    .all(|&(dx, dz)| pred(g.biome_at((cx + dx) * 16 + 8, (cz + dz) * 16 + 8)));
                if ok {
                    return (cx, cz);
                }
            }
        }
    }
    panic!("no matching region");
}

/// Regions with trees (forest, birch forest, taiga), desert and snow, plus the mixed ones.
fn tree_regions(g: &NoiseGenerator) -> Vec<(i32, i32)> {
    vec![
        find_region(g, |b| b == Biome::Forest),
        find_region(g, |b| b == Biome::BirchForest),
        find_region(g, |b| b == Biome::Taiga),
        find_region(g, |b| b == Biome::SnowyTaiga),
    ]
}

struct World {
    chunks: HashMap<ChunkPos, Chunk>,
}

impl World {
    fn generate(g: &NoiseGenerator, cx: i32, cz: i32, radius: i32) -> Self {
        let mut chunks = HashMap::new();
        for z in cz - radius..=cz + radius {
            for x in cx - radius..=cx + radius {
                let pos = ChunkPos { x, z };
                chunks.insert(pos, g.generate_chunk(pos));
            }
        }
        Self { chunks }
    }

    fn block(&self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        let c = self.chunks.get(&ChunkPos {
            x: x >> 4,
            z: z >> 4,
        })?;
        Some(c.get_block((x & 15) as usize, y, (z & 15) as usize))
    }

    /// Block positions strictly inside the generated area (one chunk of margin).
    fn interior(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        let xs: BTreeSet<i32> = self.chunks.keys().map(|p| p.x).collect();
        let zs: BTreeSet<i32> = self.chunks.keys().map(|p| p.z).collect();
        let (x0, x1) = (*xs.first().unwrap() + 1, *xs.last().unwrap() - 1);
        let (z0, z1) = (*zs.first().unwrap() + 1, *zs.last().unwrap() - 1);
        (z0 * 16..(z1 + 1) * 16).flat_map(move |z| (x0 * 16..(x1 + 1) * 16).map(move |x| (x, z)))
    }
}

fn name(s: BlockState) -> &'static str {
    blocks::name(s).unwrap_or("?")
}

/// Everything observable about a chunk, for equality checks.
fn fingerprint(c: &Chunk) -> Vec<u64> {
    let mut out = Vec::new();
    for s in &c.sections {
        out.extend(s.blocks.iter().map(|b| u64::from(b.0)));
        out.extend(
            s.biomes
                .iter()
                .map(|b| b.len() as u64 * 31 + u64::from(b.as_bytes()[11])),
        );
        out.push(u64::from(s.non_air_count()));
    }
    out.extend(
        c.heightmap(HeightmapKind::WorldSurface)
            .iter()
            .map(|&h| u64::from(h)),
    );
    for l in c.sky_light_layers() {
        out.extend(l.iter().map(|&b| u64::from(b)));
    }
    out
}

#[test]
fn generator_is_send_sync() {
    fn check<T: Send + Sync>() {}
    check::<NoiseGenerator>();
    check::<SharedGenerator>();
}

#[test]
fn deterministic_in_any_order_and_across_instances() {
    let a = NoiseGenerator::new(SEED);
    let b = NoiseGenerator::new(SEED);
    let positions: Vec<ChunkPos> = (-3..3)
        .flat_map(|z| (-3..3).map(move |x| ChunkPos { x: x + 7, z: z - 2 }))
        .collect();
    let forward: Vec<Vec<u64>> = positions
        .iter()
        .map(|&p| fingerprint(&a.generate_chunk(p)))
        .collect();
    let mut backward: Vec<(usize, Vec<u64>)> = positions
        .iter()
        .enumerate()
        .rev()
        .map(|(i, &p)| (i, fingerprint(&b.generate_chunk(p))))
        .collect();
    backward.sort_by_key(|(i, _)| *i);
    for (i, (_, fp)) in backward.iter().enumerate() {
        assert_eq!(&forward[i], fp, "chunk {:?}", positions[i]);
    }
    // Regenerating on the same instance is identical, too.
    assert_eq!(forward[5], fingerprint(&a.generate_chunk(positions[5])));
}

#[test]
fn different_seeds_differ() {
    let a = NoiseGenerator::new(1);
    let b = NoiseGenerator::new(2);
    let differing = (-4..4)
        .filter(|&x| {
            let p = ChunkPos { x: x * 5, z: 3 };
            fingerprint(&a.generate_chunk(p)) != fingerprint(&b.generate_chunk(p))
        })
        .count();
    assert!(differing >= 7, "{differing}");
}

#[test]
fn generation_from_several_threads_matches() {
    let g = std::sync::Arc::new(NoiseGenerator::new(SEED));
    let positions: Vec<ChunkPos> = (0..16)
        .map(|i| ChunkPos {
            x: i * 3 - 20,
            z: i - 8,
        })
        .collect();
    let expected: Vec<Vec<u64>> = positions
        .iter()
        .map(|&p| fingerprint(&g.generate_chunk(p)))
        .collect();
    let handles: Vec<_> = (0..4)
        .map(|t| {
            let g = g.clone();
            let positions = positions.clone();
            std::thread::spawn(move || {
                let mut out = Vec::new();
                for (i, &p) in positions.iter().enumerate().skip(t).step_by(4) {
                    out.push((i, fingerprint(&g.generate_chunk(p))));
                }
                out
            })
        })
        .collect();
    for h in handles {
        for (i, fp) in h.join().unwrap() {
            assert_eq!(expected[i], fp);
        }
    }
}

#[test]
fn terrain_height_is_continuous_across_every_border() {
    let g = NoiseGenerator::new(SEED);
    let mut worst = 0;
    for &(cx, cz) in &REGIONS {
        for z in cz * 16..(cz + 8) * 16 {
            for x in cx * 16..(cx + 8) * 16 {
                let h = g.terrain_height(x, z);
                worst = worst
                    .max((h - g.terrain_height(x + 1, z)).abs())
                    .max((h - g.terrain_height(x, z + 1)).abs());
            }
        }
    }
    assert!(
        worst <= 8,
        "steepest step between neighbouring columns: {worst}"
    );
}

fn is_natural_ground(n: &str) -> bool {
    matches!(
        n,
        "minecraft:grass_block"
            | "minecraft:dirt"
            | "minecraft:podzol"
            | "minecraft:sand"
            | "minecraft:sandstone"
            | "minecraft:gravel"
            | "minecraft:clay"
            | "minecraft:stone"
            | "minecraft:snow_block"
            | "minecraft:packed_ice"
            | "minecraft:deepslate"
            | "minecraft:andesite"
            | "minecraft:granite"
            | "minecraft:diorite"
            | "minecraft:tuff"
    ) || n.ends_with("_ore")
}

#[test]
fn block_columns_match_the_terrain_function_on_both_sides_of_borders() {
    let g = NoiseGenerator::new(SEED);
    let mut checked = 0;
    for &(cx, cz) in &REGIONS {
        let w = World::generate(&g, cx, cz, 2);
        for z in (cz - 2) * 16..(cz + 3) * 16 {
            for x in (cx - 2) * 16..(cx + 3) * 16 {
                let h = g.terrain_height(x, z);
                let at = name(w.block(x, h, z).unwrap());
                if at == "minecraft:air" {
                    // Cave mouth on dry land: the surface is open there.
                    assert!(h >= 67, "{x} {z}: open surface at {h}");
                    continue;
                }
                assert!(is_natural_ground(at), "{x},{h},{z}: {at}");
                checked += 1;
            }
        }
    }
    assert!(checked > 10_000);
}

#[test]
fn bedrock_floor_and_valid_ids() {
    let g = NoiseGenerator::new(SEED);
    let valid_biomes: BTreeSet<&str> = Biome::ALL.iter().map(|b| b.name()).collect();
    let registry = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.reference/java-26.3/data/minecraft/worldgen/biome");
    for &(cx, cz) in &REGIONS {
        let w = World::generate(&g, cx, cz, 1);
        for (pos, c) in &w.chunks {
            assert_eq!(c.pos, *pos);
            assert_eq!(c.sections.len(), 24);
            let mut upper_bedrock = 0;
            for z in 0..16 {
                for x in 0..16 {
                    assert_eq!(c.get_block(x, WORLD_MIN_Y, z), BlockState::BEDROCK);
                    for y in -63..-59 {
                        upper_bedrock += usize::from(c.get_block(x, y, z) == BlockState::BEDROCK);
                    }
                    for y in -59..-50 {
                        assert_ne!(c.get_block(x, y, z), BlockState::BEDROCK);
                    }
                }
            }
            assert!(
                upper_bedrock > 100 && upper_bedrock < 600,
                "{upper_bedrock}"
            );
            for s in &c.sections {
                for b in s.blocks.palette() {
                    assert!(b.0 < STATE_COUNT, "invalid state {}", b.0);
                }
                for b in s.biomes.palette() {
                    assert!(valid_biomes.contains(b.as_str()), "{b}");
                    if registry.is_dir() {
                        let file = b.trim_start_matches("minecraft:");
                        assert!(registry.join(format!("{file}.json")).exists(), "{b}");
                    }
                }
            }
        }
    }
}

#[test]
fn sections_heightmaps_and_light_match_the_blocks() {
    let g = NoiseGenerator::new(SEED);
    for &(cx, cz) in &REGIONS {
        let c = g.generate_chunk(ChunkPos { x: cx, z: cz });
        for (s, section) in c.sections.iter().enumerate() {
            let non_air = section.blocks.iter().filter(|b| !b.is_air()).count();
            assert_eq!(usize::from(section.non_air_count()), non_air, "section {s}");
        }
        for z in 0..16 {
            for x in 0..16 {
                let mut top = -1i32;
                for y in (WORLD_MIN_Y..320).rev() {
                    if !c.get_block(x, y, z).is_air() {
                        top = y - WORLD_MIN_Y;
                        break;
                    }
                }
                let expected = (top + 1) as u16;
                assert_eq!(c.height(HeightmapKind::WorldSurface, x, z), expected);
                assert_eq!(c.height(HeightmapKind::MotionBlocking, x, z), expected);
                for y in WORLD_MIN_Y..320 {
                    let want = if y - WORLD_MIN_Y >= i32::from(expected) {
                        15
                    } else {
                        0
                    };
                    assert_eq!(c.sky_light(x, y, z), want, "{x} {y} {z}");
                }
            }
        }
    }
}

#[test]
fn water_is_static_and_supported() {
    let g = NoiseGenerator::new(SEED);
    let (mut water, mut lava, mut sand) = (0u32, 0u32, 0u32);
    for &(cx, cz) in &REGIONS {
        let w = World::generate(&g, cx, cz, 3);
        for (x, z) in w.interior() {
            let top = i32::from(
                w.chunks[&ChunkPos {
                    x: x >> 4,
                    z: z >> 4,
                }]
                    .height(
                        HeightmapKind::WorldSurface,
                        (x & 15) as usize,
                        (z & 15) as usize,
                    ),
            ) + WORLD_MIN_Y;
            for y in WORLD_MIN_Y..top.min(300) {
                let b = w.block(x, y, z).unwrap();
                let n = name(b);
                let is_water = n == "minecraft:water";
                let is_lava = n == "minecraft:lava";
                if is_water || is_lava {
                    if is_water {
                        water += 1;
                        assert!(y < SEA_LEVEL, "water above sea level at {x},{y},{z}");
                    } else {
                        lava += 1;
                    }
                    let below = w.block(x, y - 1, z).unwrap();
                    assert!(!below.is_air(), "{n} over air at {x},{y},{z}");
                    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                        let side = w.block(x + dx, y, z + dz).unwrap();
                        assert!(!side.is_air(), "{n} beside air at {x},{y},{z}");
                    }
                }
                if n == "minecraft:sand" || n == "minecraft:gravel" {
                    sand += 1;
                    assert!(
                        !w.block(x, y - 1, z).unwrap().is_air(),
                        "{n} floats at {x},{y},{z}"
                    );
                }
            }
        }
    }
    assert!(water > 20_000, "{water}");
    assert!(lava > 0, "{lava}");
    assert!(sand > 1000, "{sand}");
}

/// Whether a log can be reached from the leaf at (x, y, z) in at most `limit` steps
/// that only pass through leaves.
fn log_within(w: &World, x: i32, y: i32, z: i32, limit: u32) -> bool {
    let mut seen = BTreeSet::new();
    let mut frontier = vec![(x, y, z)];
    seen.insert((x, y, z));
    for _ in 0..limit {
        let mut next = Vec::new();
        for (px, py, pz) in frontier {
            for (dx, dy, dz) in [
                (1, 0, 0),
                (-1, 0, 0),
                (0, 1, 0),
                (0, -1, 0),
                (0, 0, 1),
                (0, 0, -1),
            ] {
                let p = (px + dx, py + dy, pz + dz);
                let Some(b) = w.block(p.0, p.1, p.2) else {
                    continue;
                };
                let n = name(b);
                if n.ends_with("_log") {
                    return true;
                }
                if n.ends_with("_leaves") && seen.insert(p) {
                    next.push(p);
                }
            }
        }
        frontier = next;
    }
    false
}

#[test]
fn trees_are_complete_across_borders_in_either_order() {
    let g = NoiseGenerator::new(SEED);
    let mut cross_border = 0;
    let mut leaves_seen = 0;
    for (cx, cz) in tree_regions(&g) {
        let w = World::generate(&g, cx, cz, 3);
        // The same chunks from a fresh generator in the opposite order are identical.
        let other = NoiseGenerator::new(SEED);
        let mut order: Vec<ChunkPos> = w.chunks.keys().copied().collect();
        order.sort_by_key(|p| (-p.z, -p.x));
        for pos in order {
            assert_eq!(
                fingerprint(&w.chunks[&pos]),
                fingerprint(&other.generate_chunk(pos))
            );
        }
        for (x, z) in w.interior() {
            for y in 60..140 {
                let b = w.block(x, y, z).unwrap();
                let n = name(b);
                if !n.ends_with("_leaves") {
                    continue;
                }
                leaves_seen += 1;
                let props: BTreeMap<_, _> = blocks::properties(b).collect();
                assert_eq!(props["persistent"], "false");
                let distance: u8 = props["distance"].parse().unwrap();
                assert!((1..=6).contains(&distance), "{distance}");
                // Vanilla keeps a leaf only if a log is within 6 steps through leaves.
                assert!(
                    log_within(&w, x, y, z, 6),
                    "leaf at {x},{y},{z} is cut off from every log"
                );
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let nb = w.block(x + dx, y, z + dz).unwrap();
                    if name(nb).ends_with("_log") {
                        let (a, b2) = (
                            ChunkPos {
                                x: x >> 4,
                                z: z >> 4,
                            },
                            ChunkPos {
                                x: (x + dx) >> 4,
                                z: (z + dz) >> 4,
                            },
                        );
                        cross_border += usize::from(a != b2);
                    }
                }
            }
        }
    }
    assert!(leaves_seen > 3000, "{leaves_seen}");
    assert!(
        cross_border > 0,
        "no trunk/leaf pair straddled a chunk border"
    );
}

#[test]
fn logs_stand_upright_on_ground_and_plants_have_ground() {
    let g = NoiseGenerator::new(SEED);
    let mut logs = 0;
    let mut cacti = 0;
    let mut cane = 0;
    let mut regions = tree_regions(&g);
    regions.push(find_region(&g, |b| b == Biome::Desert));
    regions.push(find_region(&g, |b| b == Biome::Plains));
    regions.extend(REGIONS);
    for (cx, cz) in regions {
        let w = World::generate(&g, cx, cz, 2);
        for (x, z) in w.interior() {
            for y in 55..140 {
                let b = w.block(x, y, z).unwrap();
                let n = name(b);
                let below = w.block(x, y - 1, z).unwrap();
                match n {
                    "minecraft:oak_log" | "minecraft:birch_log" | "minecraft:spruce_log" => {
                        logs += 1;
                        let axis = blocks::properties(b).find(|p| p.0 == "axis").unwrap().1;
                        assert_eq!(axis, "y");
                        let bn = name(below);
                        assert!(
                            bn == n || bn == "minecraft:grass_block" || bn == "minecraft:podzol",
                            "{bn}"
                        );
                    }
                    "minecraft:short_grass"
                    | "minecraft:fern"
                    | "minecraft:dandelion"
                    | "minecraft:poppy"
                    | "minecraft:azure_bluet"
                    | "minecraft:oxeye_daisy"
                    | "minecraft:cornflower" => {
                        let bn = name(below);
                        assert!(
                            bn == "minecraft:grass_block" || bn == "minecraft:podzol",
                            "{n} on {bn}"
                        );
                    }
                    "minecraft:dead_bush" => assert_eq!(name(below), "minecraft:sand"),
                    "minecraft:cactus" => {
                        cacti += 1;
                        let bn = name(below);
                        assert!(bn == "minecraft:sand" || bn == "minecraft:cactus", "{bn}");
                        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                            let s = w.block(x + dx, y, z + dz).unwrap();
                            assert!(
                                s.is_air() || name(s) == "minecraft:dead_bush",
                                "cactus beside {}",
                                name(s)
                            );
                        }
                    }
                    "minecraft:sugar_cane" => {
                        cane += 1;
                        let bn = name(below);
                        assert!(
                            matches!(
                                bn,
                                "minecraft:sugar_cane"
                                    | "minecraft:grass_block"
                                    | "minecraft:sand"
                                    | "minecraft:dirt"
                            ),
                            "{bn}"
                        );
                        if bn != "minecraft:sugar_cane" {
                            let wet = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(dx, dz)| {
                                name(w.block(x + dx, y - 1, z + dz).unwrap()) == "minecraft:water"
                            });
                            assert!(wet, "sugar cane without water at {x},{y},{z}");
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    assert!(logs > 100, "{logs}");
    assert!(cacti + cane > 0, "cacti {cacti}, cane {cane}");
}

#[test]
fn spawn_is_dry_land_with_room() {
    for seed in [SEED, 1, -7, 99_999] {
        let g = NoiseGenerator::new(seed);
        let s = g.find_spawn().expect("spawn found");
        assert_eq!(Some(s), g.find_spawn());
        assert_eq!(Some(s), ChunkGenerator::spawn_column(&g));
        assert!(s.x.abs() <= 1024 && s.z.abs() <= 1024);
        let c = g.generate_chunk(ChunkPos {
            x: s.x >> 4,
            z: s.z >> 4,
        });
        let (lx, lz) = ((s.x & 15) as usize, (s.z & 15) as usize);
        let ground = name(c.get_block(lx, s.surface_y, lz));
        assert!(
            [
                "minecraft:grass_block",
                "minecraft:sand",
                "minecraft:dirt",
                "minecraft:stone",
                "minecraft:gravel",
                "minecraft:podzol",
                "minecraft:snow",
                "minecraft:snow_block",
                "minecraft:sandstone"
            ]
            .contains(&ground),
            "{ground}"
        );
        assert!(s.surface_y >= SEA_LEVEL);
        assert!(c.get_block(lx, s.surface_y + 1, lz).is_air());
        assert!(c.get_block(lx, s.surface_y + 2, lz).is_air());
        assert!(!g.biome_at(s.x, s.z).is_ocean());
    }
}

#[test]
fn trait_surface() {
    let g = NoiseGenerator::new(SEED);
    assert_eq!(g.sea_level(), 63);
    assert!(!g.is_flat());
    let p = ChunkPos { x: 2, z: -9 };
    assert_eq!(
        fingerprint(&g.generate(p)),
        fingerprint(&NoiseGenerator::new(SEED).generate_chunk(p))
    );
    let shared = SharedGenerator::new(SEED);
    assert_eq!(
        fingerprint(&shared.generate(p)),
        fingerprint(&g.generate(p))
    );
}

#[test]
fn world_has_land_ocean_biomes_and_ores() {
    let g = NoiseGenerator::new(SEED);
    // Terrain-level statistics over a large area.
    let (mut land, mut sea) = (0, 0);
    let mut biomes: BTreeSet<&str> = BTreeSet::new();
    for z in (-1500..1500).step_by(24) {
        for x in (-1500..1500).step_by(24) {
            if g.terrain_height(x, z) >= SEA_LEVEL {
                land += 1;
            } else {
                sea += 1;
            }
            biomes.insert(g.biome_at(x, z).name());
        }
    }
    assert!(land > 1000 && sea > 1000, "land {land} sea {sea}");
    for b in [
        "minecraft:plains",
        "minecraft:forest",
        "minecraft:desert",
        "minecraft:taiga",
        "minecraft:ocean",
        "minecraft:beach",
        "minecraft:river",
        "minecraft:stony_peaks",
        "minecraft:frozen_peaks",
    ] {
        assert!(biomes.contains(b), "missing {b}; have {biomes:?}");
    }
    assert!(biomes.len() >= 12, "{biomes:?}");

    // Ore statistics: (lowest, highest) Y per ore over several regions.
    let mut ore_y: BTreeMap<&str, (i32, i32)> = BTreeMap::new();
    let mut cave_air = 0u32;
    let mut peaks: Vec<(i32, i32)> = Vec::new();
    for cz in (-96..96).step_by(8) {
        for cx in (-96..96).step_by(8) {
            if matches!(
                g.biome_at(cx * 16 + 8, cz * 16 + 8),
                Biome::StonyPeaks | Biome::FrozenPeaks
            ) {
                peaks.push((cx, cz));
            }
        }
    }
    assert!(!peaks.is_empty());
    let mut scan = |c: &Chunk| {
        for z in 0..16 {
            for x in 0..16 {
                let top = i32::from(c.height(HeightmapKind::WorldSurface, x, z)) + WORLD_MIN_Y;
                for y in WORLD_MIN_Y..top.min(130) {
                    let b = c.get_block(x, y, z);
                    let n = name(b);
                    if b.is_air() {
                        cave_air += 1;
                    } else if let Some(base) = n.strip_suffix("_ore") {
                        let deep = base.starts_with("minecraft:deepslate_");
                        let key: &'static str = Box::leak(base.to_string().into_boxed_str());
                        let e = ore_y.entry(key).or_insert((i32::MAX, i32::MIN));
                        e.0 = e.0.min(y);
                        e.1 = e.1.max(y);
                        assert!(!deep || y < 8, "{n} at y={y}");
                        assert!(deep || y >= 0, "{n} at y={y}");
                    }
                }
            }
        }
    };
    for cz in -6..6 {
        for cx in -6..6 {
            scan(&g.generate_chunk(ChunkPos { x: cx, z: cz }));
        }
    }
    for &(cx, cz) in &peaks {
        for dz in 0..3 {
            for dx in 0..3 {
                scan(&g.generate_chunk(ChunkPos {
                    x: cx + dx,
                    z: cz + dz,
                }));
            }
        }
    }
    assert!(cave_air > 5000, "{cave_air}");
    let limits: [(&str, i32, i32); 9] = [
        ("coal", 0, 256),
        ("iron", -64, 72),
        ("copper", -16, 112),
        ("gold", -64, 32),
        ("redstone", -64, 32),
        ("lapis", -32, 32),
        ("diamond", -64, 16),
        ("emerald", -16, 300),
        ("coal", 0, 256),
    ];
    for (ore, lo, hi) in limits {
        let mut found = (i32::MAX, i32::MIN);
        for (k, v) in &ore_y {
            if k.trim_start_matches("minecraft:deepslate_")
                .trim_start_matches("minecraft:")
                == ore
            {
                found = (found.0.min(v.0), found.1.max(v.1));
            }
        }
        assert!(found.0 <= found.1, "{ore} never generated: {ore_y:?}");
        assert!(
            found.0 >= lo - 6 && found.1 <= hi + 6,
            "{ore}: {found:?} outside {lo}..{hi}"
        );
    }
}

#[test]
fn cold_biomes_have_snow_and_ice() {
    let g = NoiseGenerator::new(SEED);
    let mut snow_layer = false;
    let mut snowy_grass = false;
    let mut ice = false;
    let mut desert_sand = false;
    for cz in (-120..120).step_by(3) {
        for cx in (-120..120).step_by(3) {
            let (x, z) = (cx * 16 + 8, cz * 16 + 8);
            let biome = g.biome_at(x, z);
            let wanted = matches!(
                biome,
                Biome::SnowyPlains | Biome::SnowyTaiga | Biome::FrozenOcean | Biome::Desert
            );
            if !wanted || (snow_layer && snowy_grass && ice && desert_sand) {
                continue;
            }
            let c = g.generate_chunk(ChunkPos { x: cx, z: cz });
            for lz in 0..16 {
                for lx in 0..16 {
                    let top =
                        i32::from(c.height(HeightmapKind::WorldSurface, lx, lz)) + WORLD_MIN_Y - 1;
                    match name(c.get_block(lx, top, lz)) {
                        "minecraft:snow" => {
                            snow_layer = true;
                            snowy_grass |= name(c.get_block(lx, top - 1, lz))
                                == "minecraft:grass_block"
                                && blocks::properties(c.get_block(lx, top - 1, lz))
                                    .any(|p| p == ("snowy", "true"));
                        }
                        "minecraft:ice" => ice = true,
                        "minecraft:sand" if biome == Biome::Desert => {
                            desert_sand = name(c.get_block(lx, top - 5, lz))
                                == "minecraft:sandstone"
                                || desert_sand
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    assert!(
        snow_layer && snowy_grass && ice && desert_sand,
        "{snow_layer} {snowy_grass} {ice} {desert_sand}"
    );
}

/// Prints timing; run with `cargo test -p composter-worldgen --release -- --ignored --nocapture perf`.
#[test]
#[ignore]
fn perf() {
    let g = NoiseGenerator::new(SEED);
    let mut times = Vec::new();
    for z in -10..10 {
        for x in -10..10 {
            let t = std::time::Instant::now();
            std::hint::black_box(g.generate_chunk(ChunkPos { x: x * 7, z: z * 7 }));
            times.push(t.elapsed());
        }
    }
    times.sort();
    let avg = times.iter().sum::<std::time::Duration>() / times.len() as u32;
    println!(
        "chunks {} avg {:?} median {:?} p99 {:?} worst {:?}",
        times.len(),
        avg,
        times[times.len() / 2],
        times[times.len() * 99 / 100],
        times[times.len() - 1]
    );
}

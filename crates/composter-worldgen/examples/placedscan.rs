//! `placedscan <seed> <min_cx> <min_cz> <max_cx> <max_cz>`: decorates the chunks (no reference world
//! needed). With `COMPOSTER_REPORT_PLACED=<placed feature id>` the chunks where that top level feature
//! was placed are printed on standard error (`PLACED ...`). `SCAN_BIOMES=desert,badlands` decorates
//! only chunks where one of those biomes (name without `minecraft:`) is sampled at y 64 on a 4-block
//! grid, which makes scanning for rare biome features (desert wells) over large windows cheap.
use composter_worldgen::vanilla::biome::{BiomeContext, BiomeSource, biome_name};
use composter_worldgen::vanilla::density::{Compiler, RandomState};
use composter_worldgen::vanilla::generator::VanillaGenerator;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[0].parse().unwrap();
    let v: Vec<i32> = a[1..5].iter().map(|x| x.parse().unwrap()).collect();
    let mut chunks: Vec<(i32, i32)> = (v[1]..=v[3]).flat_map(|z| (v[0]..=v[2]).map(move |x| (x, z))).collect();
    if let Ok(want) = std::env::var("SCAN_BIOMES") {
        let want: Vec<String> = want.split(',').map(|w| format!("minecraft:{w}")).collect();
        let state = RandomState::new(seed, false);
        let mut c = Compiler::new(&state);
        let source = BiomeSource::for_dimension(&state, &mut c, "overworld");
        let mut ctx = BiomeContext::new();
        chunks.retain(|&(cx, cz)| {
            (0..4).any(|qx| {
                (0..4).any(|qz| {
                    let id = source.biome_at_quart(&mut ctx, cx * 4 + qx, 16, cz * 4 + qz);
                    want.iter().any(|w| w == biome_name(id))
                })
            })
        });
        eprintln!("SCAN {} chunks", chunks.len());
    }
    // Template features (desert wells, sulfur springs, fossils) fail without the structure templates.
    composter_worldgen::vanilla::structure::template::configure_dev_default();
    let generator = VanillaGenerator::new("overworld", seed);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&(cx, cz)) = chunks.get(i) else { break };
                let _ = generator.generate_decorated_full(cx, cz);
            });
        }
    });
}

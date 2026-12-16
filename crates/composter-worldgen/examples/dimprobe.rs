//! `dimprobe <dimension> <seed> <cx> <cz>`: prints a coarse block histogram of one chunk.
use std::collections::BTreeMap;
use std::time::Instant;

use composter_world::{ChunkGenerator, ChunkPos};
use composter_worldgen::vanilla::generator::VanillaGenerator;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[1].parse().unwrap();
    let (cx, cz): (i32, i32) = (a[2].parse().unwrap(), a[3].parse().unwrap());
    let t = Instant::now();
    let generator = VanillaGenerator::new(&a[0], seed);
    println!("setup {:?}", t.elapsed());
    let t = Instant::now();
    let chunk = generator.generate(ChunkPos { x: cx, z: cz });
    println!("chunk {:?}", t.elapsed());
    let mut hist: BTreeMap<&str, u32> = BTreeMap::new();
    for y in -64..320 {
        for z in 0..16 {
            for x in 0..16 {
                let b = chunk.get_block(x, y, z);
                let name = composter_data::blocks::block_id(b)
                    .and_then(composter_data::blocks::block_name)
                    .unwrap_or("?");
                *hist.entry(name).or_default() += 1;
            }
        }
    }
    let mut v: Vec<_> = hist.into_iter().collect();
    v.sort_by_key(|b| std::cmp::Reverse(b.1));
    for (n, c) in v.iter().take(12) {
        println!("{c:>8} {n}");
    }
    println!("biome {:?}", chunk.biome_at(8, 70, 8));
    let t = Instant::now();
    println!("spawn {:?} in {:?}", generator.spawn_column(), t.elapsed());
}

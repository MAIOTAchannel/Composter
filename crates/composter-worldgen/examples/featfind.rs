//! `featfind <seed> <dimension> <cx0,cz0,cx1,cz1> <block-suffix,...>`: generates the chunk window and
//! prints every chunk that holds a block whose name ends with one of the suffixes, with the counts.
//! Used to pick reference-world areas for rare features (desert wells, fossils, coral, ...).
//! Env: `STEP=n` generates every n-th chunk only; `THREADS=n`.
use std::sync::Mutex;

use composter_world::{ChunkGenerator, ChunkPos};
use composter_worldgen::vanilla::generator::VanillaGenerator;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[0].parse().unwrap();
    let dim = a[1].clone();
    let w: Vec<i32> = a[2].split(',').map(|x| x.parse().unwrap()).collect();
    let suffixes: Vec<String> = a[3].split(',').map(str::to_string).collect();
    let step: usize = std::env::var("STEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let threads: usize = std::env::var("THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(12);
    composter_worldgen::vanilla::structure::template::configure_dev_default();
    let generator = VanillaGenerator::new(&dim, seed);
    let (y0, y1) = if dim == "overworld" {
        (-64, 320)
    } else {
        (0, 256)
    };
    let mut tasks = Vec::new();
    for cz in (w[1]..=w[3]).step_by(step) {
        for cx in (w[0]..=w[2]).step_by(step) {
            tasks.push((cx, cz));
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: Mutex<Vec<(i32, i32, Vec<u32>)>> = Mutex::new(Vec::new());
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if i >= tasks.len() {
                        break;
                    }
                    let (cx, cz) = tasks[i];
                    let chunk = generator.generate(ChunkPos { x: cx, z: cz });
                    let mut counts = vec![0u32; suffixes.len()];
                    for y in y0..y1 {
                        for z in 0..16usize {
                            for x in 0..16usize {
                                let n =
                                    composter_data::blocks::name(chunk.get_block(x, y, z)).unwrap_or("?");
                                for (k, s) in suffixes.iter().enumerate() {
                                    if n.ends_with(s.as_str()) {
                                        counts[k] += 1;
                                    }
                                }
                            }
                        }
                    }
                    if counts.iter().any(|c| *c > 0) {
                        out.lock().unwrap().push((cx, cz, counts));
                    }
                }
            });
        }
    });
    let mut v = out.into_inner().unwrap();
    v.sort();
    for (cx, cz, c) in v {
        println!("chunk {cx} {cz}: {c:?}");
    }
}

//! `cargo run --release --example biome_probe -- <mode> <seed> <dim>` with points on stdin:
//! prints biomes in the same format as the Java reference probe.
//!
//! Modes: `q` (quart `x y z`, also prints the quantised climate), `b` (block `x y z` through
//! `BiomeManager`), `chunk` (`cx cz`, the quart cells in vanilla fill order), `dump` (the
//! overworld parameter list).
use std::io::{BufRead, Write};

use composter_worldgen::vanilla::biome::{
    BiomeContext, BiomeManager, BiomeSource, Preset, biome_name, obfuscate_seed,
};
use composter_worldgen::vanilla::density::{Compiler, RandomState};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mode = a[0].as_str();
    let seed: i64 = a[1].parse().unwrap();
    let dim = a[2].as_str();
    let out = std::io::stdout();
    let mut out = std::io::BufWriter::new(out.lock());
    if mode == "dump" {
        for (p, b) in &Preset::Overworld.parameters().values {
            let s = p.parameter_space();
            write!(out, "{}", biome_name(*b)).unwrap();
            for q in &s[..6] {
                write!(out, " {} {}", q.min, q.max).unwrap();
            }
            writeln!(out, " {}", p.offset).unwrap();
        }
        return;
    }
    let state = RandomState::new(seed, false);
    let mut c = Compiler::new(&state);
    let source = BiomeSource::for_dimension(&state, &mut c, dim);
    let (min_y, height) = match dim {
        "overworld" => (-64, 384),
        "nether" => (0, 128),
        _ => (0, 128),
    };
    let mut ctx = BiomeContext::new();
    let manager = BiomeManager::from_world_seed(seed);
    if mode == "b" {
        writeln!(out, "zoomseed {}", obfuscate_seed(seed)).unwrap();
    }
    let start = std::time::Instant::now();
    let mut count = 0usize;
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let t: Vec<i32> = line.split_whitespace().map(|s| s.parse().unwrap()).collect();
        match mode {
            "chunk" if t.len() >= 2 => {
                let cells = source.fill_chunk(&mut ctx, t[0], t[1], min_y, height);
                count += cells.len();
                write!(out, "{} {}", t[0], t[1]).unwrap();
                let qh = height >> 2;
                for sy in (0..qh).step_by(4) {
                    for x in 0..4 {
                        for y in sy..sy + 4 {
                            for z in 0..4 {
                                let id = cells[((y * 4 + z) * 4 + x) as usize];
                                write!(out, " {}", &biome_name(id)[10..]).unwrap();
                            }
                        }
                    }
                }
                writeln!(out).unwrap();
            }
            "b" if t.len() >= 3 => {
                let id = manager.get_biome(t[0], t[1], t[2], |x, y, z| {
                    source.biome_at_quart(&mut ctx, x, y, z)
                });
                count += 1;
                writeln!(out, "{} {} {} {}", t[0], t[1], t[2], biome_name(id)).unwrap();
            }
            "q" | "qc" if t.len() >= 3 => {
                let mut extra = String::new();
                if let BiomeSource::MultiNoise(m) = &source {
                    let tp = m.climate.sample(&mut ctx.sampler, t[0], t[1], t[2]);
                    extra = format!(
                        " {} {} {} {} {} {}",
                        tp.temperature, tp.humidity, tp.continentalness, tp.erosion, tp.depth, tp.weirdness
                    );
                }
                let id = source.biome_at_quart(&mut ctx, t[0], t[1], t[2]);
                count += 1;
                writeln!(out, "{} {} {} {}{extra}", t[0], t[1], t[2], biome_name(id)).unwrap();
            }
            _ => {}
        }
    }
    out.flush().unwrap();
    eprintln!(
        "{count} lookups in {:?} ({:.2} us each)",
        start.elapsed(),
        start.elapsed().as_secs_f64() * 1e6 / count.max(1) as f64
    );
}

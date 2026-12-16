//! `cargo run --release --example biome_world_compare -- <region dir> <seed> [dimension]`:
//! compares the biomes saved in a vanilla world's region files (`sections[].biomes`) with
//! [`BiomeSource::fill_chunk`] and reports the match rate per quart cell and the speed.
use std::collections::BTreeMap;
use std::io::Read;

use composter_nbt::{Limits, Tag};
use composter_worldgen::vanilla::biome::{BiomeContext, BiomeSource, biome_name};
use composter_worldgen::vanilla::density::{Compiler, RandomState};

fn chunks_of_region(path: &std::path::Path) -> Vec<Tag> {
    let data = std::fs::read(path).unwrap();
    let mut out = Vec::new();
    for i in 0..1024 {
        let loc = u32::from_be_bytes(data[i * 4..i * 4 + 4].try_into().unwrap());
        if loc == 0 {
            continue;
        }
        let off = (loc >> 8) as usize * 4096;
        let len = u32::from_be_bytes(data[off..off + 4].try_into().unwrap()) as usize;
        let kind = data[off + 4];
        let body = &data[off + 5..off + 4 + len];
        let mut raw = Vec::new();
        match kind {
            1 => flate2::read::GzDecoder::new(body).read_to_end(&mut raw).unwrap(),
            2 => flate2::read::ZlibDecoder::new(body).read_to_end(&mut raw).unwrap(),
            3 => {
                raw.extend_from_slice(body);
                raw.len()
            }
            k => panic!("unsupported chunk compression {k}"),
        };
        let limits = Limits {
            max_depth: 512,
            max_bytes: usize::MAX,
        };
        let (_, tag) = composter_nbt::read_named(&mut raw.as_slice(), limits).unwrap();
        out.push(tag);
    }
    out
}

/// The 64 biome names of a section, indexed `(y * 4 + z) * 4 + x`.
fn section_biomes(biomes: &composter_nbt::Compound) -> Vec<String> {
    let Some(Tag::List(palette)) = biomes.get("palette") else {
        panic!("biomes without palette")
    };
    let palette: Vec<&str> = palette.iter().map(|t| t.as_str().unwrap()).collect();
    if palette.len() == 1 {
        return vec![palette[0].to_string(); 64];
    }
    let Some(Tag::LongArray(data)) = biomes.get("data") else {
        panic!("biomes without data")
    };
    let bits = usize::BITS - (palette.len() - 1).leading_zeros();
    let per_long = 64 / bits as usize;
    (0..64)
        .map(|i| {
            let word = data[i / per_long] as u64;
            let v = (word >> ((i % per_long) as u32 * bits)) & ((1u64 << bits) - 1);
            palette[v as usize].to_string()
        })
        .collect()
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::Path::new(&a[0]);
    let seed: i64 = a[1].parse().unwrap();
    let dim = a.get(2).map(String::as_str).unwrap_or("overworld");
    let state = RandomState::new(seed, false);
    let mut compiler = Compiler::new(&state);
    let source = BiomeSource::for_dimension(&state, &mut compiler, dim);
    let mut ctx = BiomeContext::new();
    let (mut total, mut matched, mut chunks) = (0usize, 0usize, 0usize);
    let mut mismatches: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut elapsed = std::time::Duration::ZERO;
    let mut columns = 0usize;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "mca") {
            continue;
        }
        for chunk in chunks_of_region(&path) {
            let c = chunk.as_compound().unwrap();
            // Biomes exist from the `biomes` status on.
            let status = c.get_str("Status").unwrap_or("");
            let status = status.strip_prefix("minecraft:").unwrap_or(status);
            if matches!(status, "empty" | "structure_starts" | "structure_references") {
                continue;
            }
            let (cx, cz) = (c.get_i32("xPos").unwrap(), c.get_i32("zPos").unwrap());
            let Some(Tag::List(sections)) = c.get("sections") else {
                continue;
            };
            let mut saved: BTreeMap<i32, Vec<String>> = BTreeMap::new();
            for s in sections {
                let s = s.as_compound().unwrap();
                let y = match s.get("Y") {
                    Some(Tag::Byte(y)) => *y as i32,
                    _ => continue,
                };
                if let Some(Tag::Compound(b)) = s.get("biomes") {
                    saved.insert(y, section_biomes(b));
                }
            }
            let (Some(&min_s), Some(&max_s)) = (saved.keys().next(), saved.keys().last()) else {
                continue;
            };
            let min_y = min_s * 16;
            let height = (max_s - min_s + 1) * 16;
            let start = std::time::Instant::now();
            let cells = source.fill_chunk(&mut ctx, cx, cz, min_y, height);
            elapsed += start.elapsed();
            columns += 16;
            chunks += 1;
            for (sy, names) in &saved {
                let base = ((sy - min_s) * 64) as usize;
                for (i, want) in names.iter().enumerate() {
                    let got = biome_name(cells[base + i]);
                    total += 1;
                    if got == want {
                        matched += 1;
                    } else {
                        *mismatches.entry((want.clone(), got.to_string())).or_default() += 1;
                    }
                }
            }
        }
    }
    println!(
        "{chunks} chunks, {matched}/{total} quart cells match ({:.4}%)",
        matched as f64 * 100.0 / total.max(1) as f64
    );
    for ((want, got), n) in mismatches.iter().take(20) {
        println!("  saved {want} generated {got}: {n}");
    }
    println!(
        "fill_chunk: {:.1} us per chunk, {:.2} us per quart column",
        elapsed.as_secs_f64() * 1e6 / chunks.max(1) as f64,
        elapsed.as_secs_f64() * 1e6 / columns.max(1) as f64
    );
}

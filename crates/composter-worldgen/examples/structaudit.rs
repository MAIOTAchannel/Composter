//! Strict two-save, all-ID structure comparison for Java 26.3.
//!
//! `structaudit <world-a> <world-b> <seed> <dimension> <x0,z0,x1,z1> [...]`
//! Bounds are inclusive chunk coordinates. Use independent, stopped official
//! saves of the same seed, dimension, loading sequence and settings. This reads
//! inline zlib region records only. It never writes or opens either world for play.
//! stdout is TSV (one row per start in the union); stderr reports coverage.
//! Exit 0: all observed start tags exact, 1: differences, 2: no evidence or bad inputs.
//! No rows for an ID is NOT a pass for that ID. This is a structure-start check,
//! not a test of block entities, reference lists or terrain.
use std::collections::{BTreeSet, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::ExitCode;

use flate2::read::ZlibDecoder;
use composter_nbt::{Compound, Limits, Tag};
use composter_world::{ChunkGenerator, ChunkPos};
use composter_worldgen::vanilla::{generator::VanillaGenerator, structure::template};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn official(region: &Path, x: i32, z: i32) -> Result<Compound> {
    let mut file = File::open(region.join(format!("r.{}.{}.mca", x >> 5, z >> 5)))?;
    let slot = (x & 31) + (z & 31) * 32;
    file.seek(SeekFrom::Start(slot as u64 * 4))?;
    let mut bytes = [0; 4];
    file.read_exact(&mut bytes)?;
    let entry = u32::from_be_bytes(bytes);
    let sectors = entry & 255;
    if entry >> 8 < 2 || sectors == 0 {
        return Err("missing region entry".into());
    }
    file.seek(SeekFrom::Start(u64::from(entry >> 8) * 4096))?;
    file.read_exact(&mut bytes)?;
    let length = u32::from_be_bytes(bytes);
    if length < 2 || length > sectors * 4096 - 4 {
        return Err("invalid region length".into());
    }
    let mut compression = [0];
    file.read_exact(&mut compression)?;
    if compression != [2] {
        return Err("expected inline zlib data".into());
    }
    let decoder = ZlibDecoder::new(file.take(u64::from(length - 1)));
    let limits = Limits {
        max_depth: 512,
        max_bytes: 32 << 20,
    };
    let mut data = Vec::new();
    decoder
        .take(limits.max_bytes as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > limits.max_bytes {
        return Err("chunk exceeds size limit".into());
    }
    let (_, root) = composter_nbt::read_named(&mut data.as_slice(), limits)?;
    let root = root.as_compound().ok_or("missing root")?;
    if root.get_str("Status") != Some("minecraft:full")
        || root.get_i32("xPos") != Some(x)
        || root.get_i32("zPos") != Some(z)
    {
        return Err("not a full chunk at requested position".into());
    }
    let starts = root
        .get("structures")
        .and_then(Tag::as_compound)
        .and_then(|s| s.get("starts"))
        .and_then(Tag::as_compound)
        .ok_or("missing structures.starts")?;
    Ok(starts.clone())
}

fn children(start: Option<&Tag>) -> Result<&[Tag]> {
    let Some(tag) = start else {
        return Ok(&[]);
    };
    match tag.as_compound().and_then(|s| s.get("Children")) {
        Some(Tag::List(list)) => Ok(list),
        _ => Err("invalid start.Children".into()),
    }
}

fn run() -> Result<bool> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [a, b, seed, dim, windows @ ..] = args.as_slice() else {
        return Err("expected world-a world-b seed dimension bounds...".into());
    };
    if windows.is_empty() || !matches!(dim.as_str(), "overworld" | "the_nether" | "the_end") {
        return Err("missing bounds or invalid dimension".into());
    }
    let seed = seed.parse::<i64>()?;
    let folder = |world: &str| {
        Path::new(world)
            .join("dimensions/minecraft")
            .join(dim)
            .join("region")
            .canonicalize()
    };
    let (a, b) = (folder(a)?, folder(b)?);
    if a == b {
        return Err("two independent reference worlds are required".into());
    }
    if !template::configure_dev_default() {
        return Err("official template resources unavailable".into());
    }
    let g = VanillaGenerator::new(dim, seed);
    let mut seen = HashSet::new();
    let mut total = 0;
    let mut exact = 0;
    println!(
        "seed\tdim\tx\tz\tid\tin_a\tin_b\tin_ours\ta_eq_b\ta_eq_ours\tb_eq_ours\tpieces_a\tpieces_b\tpieces_ours\texact_pieces_a\texact_pieces_b"
    );
    for window in windows {
        let coords = window
            .split(',')
            .map(str::parse::<i32>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let &[x0, z0, x1, z1] = coords.as_slice() else {
            return Err("expected x0,z0,x1,z1".into());
        };
        if x0 > x1 || z0 > z1 || coords.iter().any(|v| v.unsigned_abs() > 1_875_000) {
            return Err("invalid bounds".into());
        }
        for x in x0..=x1 {
            for z in z0..=z1 {
                if !seen.insert((x, z)) {
                    continue;
                }
                let read = |dir: &Path| {
                    official(dir, x, z).map_err(|e| format!("{} ({x},{z}): {e}", dir.display()))
                };
                let (left, right) = (read(&a)?, read(&b)?);
                let chunk = g.generate(ChunkPos { x, z });
                let empty = Compound::new();
                let own = match chunk.structures.as_ref() {
                    None => &empty,
                    Some(tag) => tag
                        .get("starts")
                        .and_then(Tag::as_compound)
                        .ok_or("generated structures without starts")?,
                };
                let ids: BTreeSet<_> = left
                    .0
                    .keys()
                    .chain(right.0.keys())
                    .chain(own.0.keys())
                    .collect();
                for id in ids {
                    let (s, t, u) = (left.get(id), right.get(id), own.get(id));
                    let (p, q, r) = (children(s)?, children(t)?, children(u)?);
                    let matches =
                        |pieces: &[Tag]| pieces.iter().zip(r).filter(|(a, b)| a == b).count();
                    let fields = [
                        s.is_some(),
                        t.is_some(),
                        u.is_some(),
                        s == t,
                        s == u,
                        t == u,
                    ]
                    .map(|v| if v { "1" } else { "0" })
                    .join("\t");
                    println!(
                        "{seed}\t{dim}\t{x}\t{z}\t{id}\t{fields}\t{}\t{}\t{}\t{}\t{}",
                        p.len(),
                        q.len(),
                        r.len(),
                        matches(p),
                        matches(q)
                    );
                    total += 1;
                    if s == t && t == u {
                        exact += 1;
                    }
                }
            }
        }
    }
    eprintln!(
        "covered {} chunks; exact starts {exact}/{total}",
        seen.len()
    );
    if total == 0 {
        return Err("no starts observed in the selected windows".into());
    }
    Ok(exact == total)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

//! Round trip of a world written by the official server through `composter-anvil`:
//!
//! ```text
//! cargo run --release -p composter-anvil --example anvil_roundtrip -- <official world> <output world> [report.tsv]
//! ```
//!
//! The official world is copied to the output folder, every chunk (blocks, block entities,
//! entities, poi) is loaded and saved again in place with `AnvilStorage`, and the player files
//! and world data go through `AnvilStateStorage`. Afterwards the NBT of every file in the output
//! is compared with the original; differences are counted per normalised NBT path (list indexes
//! replaced by `[]`) and written to the report. The output world can be handed back to the
//! official server (`docs/parity/world/check_anvil_roundtrip.py` does so).
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use composter_anvil::{AnvilStateStorage, AnvilStorage};
use composter_nbt::{Compound, Limits, Tag, read_named};
use composter_world::persist::StateStorage;
use composter_world::{ChunkPos, ChunkStorage};

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let name = entry.file_name();
        if name == "session.lock" {
            continue;
        }
        let (src, dst) = (entry.path(), to.join(&name));
        if src.is_dir() {
            copy_tree(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

/// The chunks stored in one region file: `(chunk x, chunk z, nbt bytes)`.
fn region_chunks(path: &Path) -> Vec<(i32, i32, Vec<u8>)> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let mut parts = name.trim_start_matches("r.").trim_end_matches(".mca").split('.');
    let rx: i32 = parts.next().unwrap().parse().unwrap();
    let rz: i32 = parts.next().unwrap().parse().unwrap();
    let data = std::fs::read(path).unwrap();
    let mut out = Vec::new();
    if data.len() < 8192 {
        return out;
    }
    for i in 0..1024usize {
        let loc = u32::from_be_bytes(data[i * 4..i * 4 + 4].try_into().unwrap());
        if loc == 0 {
            continue;
        }
        let at = (loc >> 8) as usize * 4096;
        let len = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let kind = data[at + 4];
        let body = &data[at + 5..at + 4 + len];
        let mut raw = Vec::new();
        match kind {
            1 => drop(flate2::read::GzDecoder::new(body).read_to_end(&mut raw).unwrap()),
            2 => drop(flate2::read::ZlibDecoder::new(body).read_to_end(&mut raw).unwrap()),
            3 => raw = body.to_vec(),
            other => {
                eprintln!("{name}: chunk {i}: unsupported compression {other}, skipped");
                continue;
            }
        }
        out.push((rx * 32 + (i % 32) as i32, rz * 32 + (i / 32) as i32, raw));
    }
    out
}

fn parse(raw: &[u8]) -> Compound {
    let mut cur = raw;
    let limits = Limits {
        max_depth: 512,
        max_bytes: 1 << 30,
    };
    match read_named(&mut cur, limits).unwrap().1 {
        Tag::Compound(c) => c,
        _ => panic!("root is not a compound"),
    }
}

fn read_dat(path: &Path) -> Option<Compound> {
    let raw = std::fs::read(path).ok()?;
    let mut plain = Vec::new();
    flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut plain).ok()?;
    Some(parse(&plain))
}

/// Identity of a list element that vanilla orders differently from us.
fn keyed_one(path: &str, tag: &Tag) -> Option<String> {
    let c = tag.as_compound()?;
    match path.rsplit('/').next()? {
        "block_entities" => Some(format!("{},{},{}", c.get_i32("x")?, c.get_i32("y")?, c.get_i32("z")?)),
        "Entities" | "Passengers" => match c.get("UUID")? {
            Tag::IntArray(u) => Some(format!("{u:?}")),
            _ => None,
        },
        "Records" => match c.get("pos")? {
            Tag::IntArray(p) => Some(format!("{p:?}")),
            _ => None,
        },
        "sections" => match c.get("Y")? {
            Tag::Byte(y) => Some(y.to_string()),
            _ => None,
        },
        _ => None,
    }
}

fn keyed(path: &str, list: &[Tag]) -> Option<()> {
    (!list.is_empty() && list.iter().all(|t| keyed_one(path, t).is_some())).then_some(())
}

fn describe(tag: &Tag) -> String {
    let mut text = format!("{tag:?}");
    if text.len() > 90 {
        text.truncate(90);
        text.push_str("...");
    }
    text
}

#[derive(Default)]
struct Report {
    /// (area, normalised path, kind) -> (count, first example)
    rows: BTreeMap<(String, String, &'static str), (u64, String)>,
    files: u64,
    identical: u64,
}

impl Report {
    fn add(&mut self, area: &str, path: &str, kind: &'static str, example: String) {
        let normal = path
            .split('/')
            .map(|s| if s.starts_with('[') { "[]" } else { s })
            .collect::<Vec<_>>()
            .join("/");
        let row = self
            .rows
            .entry((area.to_string(), normal, kind))
            .or_insert((0, example));
        row.0 += 1;
    }

    fn diff(&mut self, area: &str, path: &str, a: &Tag, b: &Tag) {
        if a == b {
            return;
        }
        match (a, b) {
            (Tag::Compound(x), Tag::Compound(y)) => {
                for (k, v) in &x.0 {
                    let child = format!("{path}/{k}");
                    match y.0.get(k) {
                        Some(w) => self.diff(area, &child, v, w),
                        None => self.add(area, &child, "removed", describe(v)),
                    }
                }
                for (k, w) in &y.0 {
                    if !x.0.contains_key(k) {
                        self.add(area, &format!("{path}/{k}"), "added", describe(w));
                    }
                }
            }
            (Tag::List(x), Tag::List(y)) if keyed(path, x).is_some() || keyed(path, y).is_some() => {
                let key = |l: &[Tag]| -> BTreeMap<String, Tag> {
                    l.iter()
                        .map(|t| (keyed_one(path, t).unwrap_or_else(|| format!("{t:?}")), t.clone()))
                        .collect()
                };
                let (kx, ky) = (key(x), key(y));
                for (k, v) in &kx {
                    match ky.get(k) {
                        Some(w) => self.diff(area, &format!("{path}/[{k}]"), v, w),
                        None => {
                            // A section that only carries light (vanilla keeps one above and
                            // below the height of the dimension) is derived data.
                            let light_only = path == "/sections"
                                && matches!(v, Tag::Compound(c)
                                    if c.0.keys().all(|k| matches!(k.as_str(), "Y" | "SkyLight" | "BlockLight")));
                            let at = if light_only { format!("{path}/[]/light-only") } else { format!("{path}/[]") };
                            self.add(area, &at, "element-removed", describe(v))
                        }
                    }
                }
                for (k, w) in &ky {
                    if !kx.contains_key(k) {
                        self.add(area, &format!("{path}/[]"), "element-added", describe(w));
                    }
                }
            }
            (Tag::List(x), Tag::List(y)) if x.len() == y.len() => {
                for (i, (v, w)) in x.iter().zip(y).enumerate() {
                    self.diff(area, &format!("{path}/[{i}]"), v, w);
                }
            }
            (Tag::List(x), Tag::List(y)) => {
                self.add(area, path, "list-length", format!("{} -> {}", x.len(), y.len()))
            }
            _ => self.add(area, path, "changed", format!("{} -> {}", describe(a), describe(b))),
        }
    }

    fn compare(&mut self, area: &str, a: &Compound, b: &Compound) {
        self.files += 1;
        let before = self.rows.values().map(|r| r.0).sum::<u64>();
        self.diff(area, "", &Tag::Compound(a.clone()), &Tag::Compound(b.clone()));
        if before == self.rows.values().map(|r| r.0).sum::<u64>() {
            self.identical += 1;
        }
    }
}

/// Why a difference exists. `data` is the only class that means information was changed or lost.
fn class(area: &str, path: &str, kind: &str) -> &'static str {
    if path.contains("/Heightmaps/")
        || path.contains("/BlockLight")
        || path.contains("/SkyLight")
        || path.ends_with("/light-only")
        || path == "/isLightOn"
        || path == "/LastUpdate"
        || path == "/Data/LastPlayed"
    {
        "derived"
    } else if path == "/yPos" || path.starts_with("/sections/[]") {
        "height-and-padding"
    } else if area == "level.dat" && path.contains("mcs:") {
        "composter-extension"
    } else if area.starts_with("data/") && kind == "added" {
        "default-fill"
    } else {
        "data"
    }
}

fn region_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    files.retain(|p| p.extension().is_some_and(|e| e == "mca"));
    files.sort();
    files
}

fn dimensions(world: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(namespaces) = std::fs::read_dir(world.join("dimensions")) else {
        return out;
    };
    for ns in namespaces.flatten() {
        for dim in std::fs::read_dir(ns.path()).unwrap().flatten() {
            let key = format!(
                "{}:{}",
                ns.file_name().to_string_lossy(),
                dim.file_name().to_string_lossy()
            );
            out.push((key, dim.path()));
        }
    }
    out.sort();
    out
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let src = PathBuf::from(args.next().expect("official world"));
    let dst = PathBuf::from(args.next().expect("output world"));
    let report_path = args.next().map(PathBuf::from);
    if dst.exists() {
        std::fs::remove_dir_all(&dst).unwrap();
    }
    copy_tree(&src, &dst);
    let mut report = Report::default();
    let (mut loaded, mut skipped, mut failed) = (0u64, 0u64, 0u64);

    for (key, dir) in dimensions(&src) {
        let mut storage = AnvilStorage::open_dimension(&dst, &key).unwrap();
        let mut ok = Vec::new();
        for file in region_files(&dir.join("region")) {
            for (x, z, _) in region_chunks(&file) {
                let pos = ChunkPos { x, z };
                match storage.load(pos) {
                    Ok(Some(chunk)) => {
                        storage.save(&chunk).unwrap();
                        ok.push(pos);
                        loaded += 1;
                    }
                    Ok(None) => skipped += 1,
                    Err(e) => {
                        failed += 1;
                        eprintln!("{key} {x},{z}: {e}");
                    }
                }
            }
        }
        storage.flush().unwrap();
        drop(storage);
        // Entity files whose chunk was loaded were rewritten, the rest are compared as is.
        for (kind, sub) in [("region", "region"), ("entities", "entities"), ("poi", "poi")] {
            for file in region_files(&dir.join(sub)) {
                let after = dst
                    .join(file.strip_prefix(&src).unwrap());
                let before_chunks = region_chunks(&file);
                let after_chunks: BTreeMap<_, _> = region_chunks(&after)
                    .into_iter()
                    .map(|(x, z, raw)| ((x, z), raw))
                    .collect();
                for (x, z, raw) in before_chunks {
                    let area = format!("{key}/{kind}");
                    match after_chunks.get(&(x, z)) {
                        Some(new) => report.compare(&area, &parse(&raw), &parse(new)),
                        None => {
                            report.files += 1;
                            report.add(&area, "", "chunk-lost", format!("{x},{z}"));
                        }
                    }
                }
            }
        }
    }

    // World data, players and the shared data files.
    let server = dst.join("server-state");
    let mut state = AnvilStateStorage::open(&dst, &server).unwrap();
    if let Some(world) = state.load_world().unwrap() {
        state.save_world(&world).unwrap();
    } else {
        eprintln!("load_world returned nothing");
    }
    if let Ok(players) = std::fs::read_dir(dst.join("players/data")) {
        for p in players.flatten() {
            let name = p.file_name().to_string_lossy().into_owned();
            if let Some(uuid) = name.strip_suffix(".dat").and_then(|u| u.parse().ok()) {
                match state.load_player(uuid) {
                    Ok(Some(data)) => state.save_player(uuid, &data).unwrap(),
                    // Storage errors can include the UUID-bearing source path.
                    Ok(None) => eprintln!("player data missing"),
                    Err(_) => eprintln!("player data could not be read"),
                }
            }
        }
    }
    drop(state);
    let _ = std::fs::remove_dir_all(&server);
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        for e in std::fs::read_dir(src.join(&rel)).into_iter().flatten().flatten() {
            let rel = rel.join(e.file_name());
            if e.path().is_dir() {
                stack.push(rel);
            } else if rel.extension().is_some_and(|x| x == "dat")
                && rel.file_name().is_some_and(|n| n != "level.dat_old")
            {
                let area = if rel.starts_with("players") {
                    "players".to_string()
                } else if rel.file_name().is_some_and(|n| n == "level.dat") {
                    "level.dat".to_string()
                } else {
                    format!("data/{}", rel.file_name().unwrap().to_string_lossy())
                };
                match (read_dat(&src.join(&rel)), read_dat(&dst.join(&rel))) {
                    (Some(a), Some(b)) => report.compare(&area, &a, &b),
                    (Some(_), None) => report.add(&area, "", "file-lost", rel.display().to_string()),
                    _ => {}
                }
            }
        }
    }

    let total: u64 = report.rows.values().map(|r| r.0).sum();
    println!(
        "chunks loaded {loaded}, not loaded {skipped}, failed {failed}; nbt files compared {} \
         (identical {}); differences {total} in {} distinct paths",
        report.files,
        report.identical,
        report.rows.len()
    );
    let mut text = String::from("class\tarea\tpath\tkind\tcount\texample\n");
    let mut by_class: BTreeMap<&str, u64> = BTreeMap::new();
    for ((area, path, kind), (count, example)) in &report.rows {
        let class = class(area, path, kind);
        *by_class.entry(class).or_default() += count;
        text.push_str(&format!("{class}\t{area}\t{path}\t{kind}\t{count}\t{}\n", example.replace('\t', " ")));
    }
    println!("differences by class: {by_class:?}");
    match report_path {
        Some(p) => std::fs::write(p, text).unwrap(),
        None => print!("{text}"),
    }
}

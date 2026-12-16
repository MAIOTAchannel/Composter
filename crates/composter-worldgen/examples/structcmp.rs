//! `structcmp <world_dir> <seed> <cx0,cz0,cx1,cz1> [structure id]`: compares the structure starts
//! (piece lists) and the block entities our generator makes with those of a world made by the
//! official server. Env `VERBOSE=1` prints every difference.
use std::collections::BTreeMap;

use composter_anvil::AnvilStorage;
use composter_world::{ChunkGenerator, ChunkPos, ChunkStorage};
use composter_worldgen::vanilla::generator::VanillaGenerator;
use composter_worldgen::vanilla::structure::template;

fn children(tag: &composter_nbt::Compound, id: &str) -> Option<Vec<String>> {
    let start = tag.get("starts")?.as_compound()?.get(id)?.as_compound()?;
    let list = match start.get("Children")? {
        composter_nbt::Tag::List(l) => l,
        _ => return None,
    };
    Some(list.iter().map(|c| format!("{c:?}")).collect())
}

/// The `structures` compound of a chunk of the official world, read straight from its region file.
fn raw_structures(world: &str, dim: &str, cx: i32, cz: i32) -> Option<composter_nbt::Compound> {
    use std::io::Read;
    let path = format!("{world}/dimensions/minecraft/{dim}/region/r.{}.{}.mca", cx >> 5, cz >> 5);
    let data = std::fs::read(path).ok()?;
    let slot = ((cx & 31) + (cz & 31) * 32) as usize * 4;
    let entry = u32::from_be_bytes(data.get(slot..slot + 4)?.try_into().ok()?);
    if entry == 0 {
        return None;
    }
    let off = (entry >> 8) as usize * 4096;
    let len = u32::from_be_bytes(data[off..off + 4].try_into().ok()?) as usize;
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(&data[off + 5..off + 4 + len]).read_to_end(&mut raw).ok()?;
    let (_, root) = composter_nbt::read_named(&mut raw.as_slice(), composter_nbt::Limits { max_depth: 512, max_bytes: 1 << 28 }).ok()?;
    root.as_compound()?.get("structures")?.as_compound().cloned()
}

/// Drops the fields the official server fills in while it ticks a loaded chunk (a trial spawner's
/// `spawn_data`, a vault's `state_updating_resumes_at`); they are not part of generation.
fn normalise(s: &str) -> String {
    let mut s = s.to_string();
    if s.starts_with("TrialSpawner")
        && let (Some(a), Some(b)) = (s.find(", spawn_data:"), s.find(", ejecting_loot_table"))
    {
        s.replace_range(a..b, "");
    }
    if s.starts_with("Vault")
        && let Some(a) = s.find("state_updating_resumes_at: ")
    {
        let b = s[a..].find(',').unwrap() + a;
        s.replace_range(a..b, "state_updating_resumes_at: _");
    }
    s
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[1].parse().unwrap();
    let v: Vec<i32> = a[2].split(',').map(|x| x.parse().unwrap()).collect();
    let id = a.get(3).cloned().unwrap_or_else(|| "minecraft:trial_chambers".into());
    let verbose = std::env::var("VERBOSE").is_ok();
    template::configure_dev_default();
    let dim = std::env::var("DIM").unwrap_or_else(|_| "overworld".into());
    let g = VanillaGenerator::new(&dim, seed);
    let mut storage = if dim == "overworld" {
        AnvilStorage::open(&a[0]).unwrap()
    } else {
        AnvilStorage::open_dimension(&a[0], &format!("minecraft:{dim}")).unwrap()
    };
    let (mut starts, mut same_starts, mut pieces_ref, mut pieces_same) = (0, 0, 0usize, 0usize);
    let (mut be_ref, mut be_ours, mut be_same) = (0usize, 0usize, 0usize);
    let mut by_kind: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut extra: BTreeMap<String, usize> = BTreeMap::new();
    for cx in v[0]..=v[2] {
        for cz in v[1]..=v[3] {
            let pos = ChunkPos { x: cx, z: cz };
            let Ok(Some(theirs)) = storage.load(pos) else { continue };
            let ours = g.generate(pos);
            if let Some(t) = raw_structures(&a[0], &dim, cx, cz).as_ref().and_then(|s| children(s, &id)) {
                starts += 1;
                let o = ours.structures.as_ref().and_then(|s| children(s, &id)).unwrap_or_default();
                pieces_ref += t.len();
                let n = t.iter().zip(&o).filter(|(x, y)| x == y).count();
                pieces_same += n;
                if t == o {
                    same_starts += 1;
                } else if verbose {
                    println!("start {cx},{cz}: ref {} pieces, ours {}, same prefix-aligned {n}", t.len(), o.len());
                    if std::env::var("PIECES").is_ok() {
                        let short = |s: &str| {
                            let grab = |k: &str| s.find(k).map(|i| s[i + k.len()..].split([')', ',']).next().unwrap_or("").to_string()).unwrap_or_default();
                            format!("{} {},{},{}", grab("\"Template\": String(\"").trim_end_matches('"'), grab("\"TPX\": Int("), grab("\"TPY\": Int("), grab("\"TPZ\": Int("))
                        };
                        for (x, y) in t.iter().zip(&o) {
                            println!("  piece ref {}   ours {}", short(x), short(y));
                        }
                    }
                    for (i, (x, y)) in t.iter().zip(&o).enumerate() {
                        if x != y {
                            println!("  first diff at {i}\n   ref  {x}\n   ours {y}");
                            break;
                        }
                    }
                }
            }
            let tb: BTreeMap<_, _> = theirs.block_entities().map(|(p, e)| ((p.x, p.y, p.z), normalise(&format!("{e:?}")))).collect();
            let ob: BTreeMap<_, _> = ours.block_entities().map(|(p, e)| ((p.x, p.y, p.z), normalise(&format!("{e:?}")))).collect();
            for (p, e) in &tb {
                let kind = e.split(['(', ' ', '{']).next().unwrap().to_string();
                let k = by_kind.entry(kind).or_default();
                k.0 += 1;
                be_ref += 1;
                if ob.get(p) == Some(e) {
                    k.2 += 1;
                    be_same += 1;
                } else if verbose {
                    println!("block entity {p:?}\n  ref  {e}\n  ours {:?}", ob.get(p));
                }
            }
            for (p, e) in &ob {
                if !tb.contains_key(p) {
                    let kind = e.split(['(', ' ', '{']).next().unwrap().to_string();
                    *extra.entry(kind).or_default() += 1;
                    if verbose {
                        println!("block entity only in ours {p:?}\n  ours {}", &e[..e.len().min(160)]);
                    }
                }
            }
            be_ours += ob.len();
        }
    }
    println!("starts of {id}: ref {starts}, identical piece lists {same_starts}; pieces ref {pieces_ref}, identical {pieces_same}");
    println!("block entities in memory: ref {be_ref}, ours {be_ours}, identical {be_same}");
    for (k, (r, _, s)) in by_kind {
        println!("  {k}: ref {r} same {s}");
    }
    for (k, n) in extra {
        println!("  {k}: {n} only in ours");
    }
}

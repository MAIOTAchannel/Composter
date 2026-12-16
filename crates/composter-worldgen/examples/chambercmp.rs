//! `chambercmp <world_dir> <seed> <structure id> <cx0,cz0,cx1,cz1>...`: block parity restricted to
//! the chunks that touch a piece of `structure` (all Y), and to the blocks inside its piece boxes.
//! The first number counts every block of those chunks, the second only blocks inside a piece box.
use std::collections::BTreeSet;

use composter_anvil::AnvilStorage;
use composter_world::{BlockState, ChunkGenerator, ChunkPos, ChunkStorage};
use composter_worldgen::vanilla::generator::VanillaGenerator;
use composter_worldgen::vanilla::structure::template;

fn air(s: BlockState) -> bool {
    matches!(composter_data::blocks::name(s), Some("minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"))
}

fn flowing(s: BlockState) -> bool {
    matches!(composter_data::blocks::name(s), Some("minecraft:water" | "minecraft:lava"))
        && composter_data::blocks::properties(s).any(|(k, v)| k == "level" && v != "0")
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[1].parse().unwrap();
    let id = &a[2];
    template::configure_dev_default();
    let dim = std::env::var("DIM").unwrap_or_else(|_| "overworld".into());
    let g = VanillaGenerator::new(&dim, seed);
    let mut storage = if dim == "overworld" {
        AnvilStorage::open(&a[0]).unwrap()
    } else {
        AnvilStorage::open_dimension(&a[0], &format!("minecraft:{dim}")).unwrap()
    };
    let (y0, y1) = if dim == "overworld" { (-64, 320) } else { (0, 256) };
    let (mut chunks, mut ch_ok, mut ch_total, mut ch_union, mut ch_union_ok) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let (mut bx_total, mut bx_ok, mut bx_union, mut bx_union_ok, mut perfect) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut pairs: std::collections::HashMap<(String, String), u64> = Default::default();
    let mut worst: Vec<(u64, i32, i32)> = Vec::new();
    for area in &a[3..] {
        let v: Vec<i32> = area.split(',').map(|x| x.parse().unwrap()).collect();
        let mut done = BTreeSet::new();
        for s in g.starts_in_window(v[0] - 12, v[1] - 12, v[2] + 12, v[3] + 12) {
            if &s.id != id {
                continue;
            }
            for p in &s.pieces {
                for cx in (p.bb.min_x >> 4)..=(p.bb.max_x >> 4) {
                    for cz in (p.bb.min_z >> 4)..=(p.bb.max_z >> 4) {
                        if (v[0]..=v[2]).contains(&cx) && (v[1]..=v[3]).contains(&cz) {
                            done.insert((cx, cz));
                        }
                    }
                }
            }
            let boxes: Vec<_> = s.pieces.iter().map(|p| p.bb).collect();
            let _ = boxes;
        }
        for (cx, cz) in done {
            let pos = ChunkPos { x: cx, z: cz };
            let Ok(Some(theirs)) = storage.load(pos) else { continue };
            let ours = g.generate(pos);
            let boxes: Vec<_> = g.starts_in_window(cx - 12, cz - 12, cx + 12, cz + 12).into_iter().filter(|s| &s.id == id).flat_map(|s| s.pieces.iter().map(|p| p.bb).collect::<Vec<_>>()).collect();
            let mut mism = 0u64;
            chunks += 1;
            for x in 0..16usize {
                for z in 0..16usize {
                    for y in y0..y1 {
                        let (t, o) = (theirs.get_block(x, y, z), ours.get_block(x, y, z));
                        if flowing(t) {
                            continue;
                        }
                        let (wx, wz) = (cx * 16 + x as i32, cz * 16 + z as i32);
                        let inside = boxes.iter().any(|b| b.contains(wx, y, wz));
                        let same = t == o;
                        ch_total += 1;
                        ch_ok += same as u64;
                        let nonair = !(air(t) && air(o));
                        ch_union += nonair as u64;
                        ch_union_ok += (nonair && same) as u64;
                        if inside {
                            bx_total += 1;
                            bx_ok += same as u64;
                            bx_union += nonair as u64;
                            bx_union_ok += (nonair && same) as u64;
                        }
                        mism += !same as u64;
                        if inside && !same {
                            let n = |b: BlockState| composter_data::blocks::name(b).unwrap_or("?").to_string();
                            *pairs.entry((n(t), n(o))).or_default() += 1;
                        }
                    }
                }
            }
            perfect += (mism == 0) as u64;
            worst.push((mism, cx, cz));
        }
    }
    let pct = |a: u64, b: u64| if b == 0 { 100.0 } else { a as f64 * 100.0 / b as f64 };
    println!("{id}: {chunks} chunks touching a piece ({perfect} with no mismatch)");
    println!("  all blocks of those chunks: {ch_ok}/{ch_total} = {:.4}%  (non-air union {ch_union_ok}/{ch_union} = {:.4}%)", pct(ch_ok, ch_total), pct(ch_union_ok, ch_union));
    println!("  blocks inside piece boxes:  {bx_ok}/{bx_total} = {:.4}%  (non-air union {bx_union_ok}/{bx_union} = {:.4}%)", pct(bx_ok, bx_total), pct(bx_union_ok, bx_union));
    let mut pv: Vec<_> = pairs.into_iter().collect();
    pv.sort_by_key(|a| std::cmp::Reverse(a.1));
    for ((r, o), n) in pv.iter().take(12) {
        println!("  inside-box mismatch {n:5}  ref {r}  ours {o}");
    }
    worst.sort_by(|a, b| b.cmp(a));
    println!("  worst chunks: {:?}", &worst[..worst.len().min(5)]);
}

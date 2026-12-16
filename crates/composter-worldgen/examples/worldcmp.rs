//! `worldcmp <worldA> <worldB> <dimension> <min_cx> <min_cz> <max_cx> <max_cz>`: block differences
//! between two worlds made by the official server (how reproducible vanilla generation is).
//! `KINDS=a,b` adds per-name (suffix) totals.
use std::collections::HashMap;

use composter_anvil::AnvilStorage;
use composter_world::{ChunkPos, ChunkStorage};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dim = format!("minecraft:{}", a[2]);
    let (mut sa, mut sb) = (AnvilStorage::open_dimension(&a[0], &dim).unwrap(), AnvilStorage::open_dimension(&a[1], &dim).unwrap());
    let r: Vec<i32> = a[3..7].iter().map(|v| v.parse().unwrap()).collect();
    let kinds: Vec<String> = std::env::var("KINDS").map(|v| v.split(',').map(str::to_string).collect()).unwrap_or_default();
    let (mut total, mut diff, mut chunks, mut missing) = (0u64, 0u64, 0u64, 0u64);
    let mut kind: Vec<(u64, u64, u64)> = vec![(0, 0, 0); kinds.len()];
    let mut pairs: HashMap<(String, String), u64> = HashMap::new();
    for cz in r[1]..=r[3] {
        for cx in r[0]..=r[2] {
            let pos = ChunkPos { x: cx, z: cz };
            let (Ok(Some(x)), Ok(Some(y))) = (sa.load(pos), sb.load(pos)) else {
                missing += 1;
                continue;
            };
            chunks += 1;
            for yy in -64..320 {
                for z in 0..16 {
                    for xx in 0..16 {
                        let (p, q) = (x.get_block(xx, yy, z), y.get_block(xx, yy, z));
                        total += 1;
                        let (pn, qn) = (composter_data::blocks::name(p).unwrap_or("?"), composter_data::blocks::name(q).unwrap_or("?"));
                        for (i, k) in kinds.iter().enumerate() {
                            let (ia, ib) = (pn.ends_with(k.as_str()), qn.ends_with(k.as_str()));
                            kind[i].0 += u64::from(ia);
                            kind[i].1 += u64::from(ib);
                            kind[i].2 += u64::from(ia && p == q);
                        }
                        if p != q {
                            diff += 1;
                            *pairs.entry((pn.to_string(), qn.to_string())).or_default() += 1;
                        }
                    }
                }
            }
        }
    }
    println!("chunks {chunks} missing {missing} blocks {total} different {diff} = {:.4}%", 100.0 * diff as f64 / total.max(1) as f64);
    for (i, k) in kinds.iter().enumerate() {
        println!("KINDSUM {k}: A {} B {} same {}", kind[i].0, kind[i].1, kind[i].2);
    }
    let mut v: Vec<_> = pairs.into_iter().collect();
    v.sort_by_key(|e| std::cmp::Reverse(e.1));
    for ((p, q), n) in v.into_iter().take(12) {
        println!("{n:8} A {p} B {q}");
    }
}



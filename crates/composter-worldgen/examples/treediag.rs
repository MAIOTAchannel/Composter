//! `treediag <world_dir> <seed> <cx> <cz>`: lists the trees the decoration of chunk `(cx, cz)`
//! places, in placement order, and how many of their trunk / foliage blocks the reference world
//! (made by the official server) has in the same state. The first tree that does not match points
//! at the first divergence of the feature random sequence. `ALL=1` lists the trees of the
//! neighbouring chunks' decoration too.
use std::collections::HashMap;

use composter_anvil::AnvilStorage;
use composter_world::{BlockState, ChunkGenerator, ChunkPos, ChunkStorage};
use composter_worldgen::vanilla::feature::trace;
use composter_worldgen::vanilla::generator::VanillaGenerator;

fn name(s: BlockState) -> &'static str {
    composter_data::blocks::name(s).unwrap_or("?")
}

fn describe(s: BlockState) -> String {
    let props: Vec<String> = composter_data::blocks::properties(s).map(|(k, v)| format!("{k}={v}")).collect();
    format!("{}[{}]", name(s), props.join(","))
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (world, seed) = (a[0].clone(), a[1].parse::<i64>().unwrap());
    let (cx, cz) = (a[2].parse::<i32>().unwrap(), a[3].parse::<i32>().unwrap());
    composter_worldgen::vanilla::structure::template::configure_dev_default();
    // `DIM=the_nether|the_end` for the other dimensions (dumps and COL).
    let dim = std::env::var("DIM").unwrap_or_else(|_| "overworld".into());
    let generator = VanillaGenerator::new(&dim, seed);
    let mut storage = if dim == "overworld" {
        AnvilStorage::open(&world).unwrap()
    } else {
        AnvilStorage::open_dimension(&world, &format!("minecraft:{dim}")).unwrap()
    };
    let mut chunks = HashMap::new();
    let mut get = |p: (i32, i32, i32)| -> BlockState {
        let key = (p.0 >> 4, p.2 >> 4);
        let c = chunks
            .entry(key)
            .or_insert_with(|| storage.load(ChunkPos { x: key.0, z: key.1 }).ok().flatten());
        match c {
            Some(c) => c.get_block((p.0 & 15) as usize, p.1, (p.2 & 15) as usize),
            None => BlockState(0),
        }
    };
    let all = std::env::var("ALL").is_ok();
    if let Ok(c) = std::env::var("COL") {
        // COL=x,z,y0,y1: the reference column and ours.
        let v: Vec<i32> = c.split(',').map(|t| t.parse().unwrap()).collect();
        let ours = generator.generate(ChunkPos { x: v[0] >> 4, z: v[1] >> 4 });
        for y in (v[2]..=v[3]).rev() {
            let o = ours.get_block((v[0] & 15) as usize, y, (v[1] & 15) as usize);
            println!("{y}: ref {} ours {}", describe(get((v[0], y, v[1]))), describe(o));
        }
        return;
    }
    if let Ok(w) = std::env::var("SCAN") {
        // SCAN=r: per chunk in the (2r+1)^2 window, the index of the first tree of its own final
        // decoration that differs from the reference, out of the number of trees it placed.
        let r: i32 = w.parse().unwrap();
        let level: usize = std::env::var("COMPOSTER_DECOR_LEVELS").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
        for z in cz - r..=cz + r {
            for x in cx - r..=cx + r {
                let generator = VanillaGenerator::new(&dim, seed);
                trace::TREES.lock().unwrap().clear();
                trace::ENABLED.store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = generator.generate(ChunkPos { x, z });
                trace::ENABLED.store(false, std::sync::atomic::Ordering::SeqCst);
                let recs = trace::TREES.lock().unwrap();
                let group: Vec<_> = recs.iter().filter(|t| t.placed && t.chunk == (x, z) && t.level == level).collect();
                let bad = group.iter().position(|t| {
                    !t.trunks.iter().all(|(p, s)| get(*p).0 == u32::from(*s))
                        || !t.foliage.iter().all(|(p, s)| name(get(*p)) == name(BlockState(u32::from(*s))))
                });
                println!("chunk {x},{z}: placed {} first differing {:?} origin {:?}", group.len(), bad, bad.map(|b| group[b].origin));
            }
        }
        return;
    }
    trace::ENABLED.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = generator.generate(ChunkPos { x: cx, z: cz });
    trace::ENABLED.store(false, std::sync::atomic::Ordering::SeqCst);
    let recs = trace::TREES.lock().unwrap();
    for (i, t) in recs.iter().enumerate() {
        let level: usize = std::env::var("COMPOSTER_DECOR_LEVELS").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
        if !all && (t.chunk != (cx, cz) || t.level != level) {
            continue;
        }
        let tm = t.trunks.iter().filter(|(p, s)| get(*p).0 == u32::from(*s)).count();
        // Leaves: compare the block id only (the distance can differ from later neighbours).
        let fm = t
            .foliage
            .iter()
            .filter(|(p, s)| name(get(*p)) == name(BlockState(u32::from(*s))))
            .count();
        let kind = t.trunks.first().map(|(_, s)| name(BlockState(u32::from(*s)))).unwrap_or("-");
        let top = t.trunks.iter().map(|(p, _)| p.1).max().unwrap_or(0);
        println!(
            "#{i} chunk {:?} L{} origin {:?} placed {} {kind} top {top} trunk {tm}/{} foliage {fm}/{}{}",
            t.chunk,
            t.level,
            t.origin,
            t.placed,
            t.trunks.len(),
            t.foliage.len(),
            if tm == t.trunks.len() && fm == t.foliage.len() { "" } else { "  <-- differs" }
        );
        if std::env::var("DETAIL").is_ok_and(|v| v == i.to_string()) {
            for (p, s) in &t.trunks {
                println!("  trunk {:?} ours {} ref {}", p, name(BlockState(u32::from(*s))), name(get(*p)));
            }
            for (p, s) in &t.decorations {
                let r = get(*p);
                println!("  deco {:?} ours {} ref {}{}", p, describe(BlockState(u32::from(*s))), describe(r), if r.0 == u32::from(*s) { "" } else { "  <--" });
            }
            for (p, s) in &t.foliage {
                let r = get(*p);
                if name(r) != name(BlockState(u32::from(*s))) {
                    println!("  leaf {:?} ours {} ref {}", p, name(BlockState(u32::from(*s))), name(r));
                }
            }
        }
    }
}

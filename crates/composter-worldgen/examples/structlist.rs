//! `structlist <seed> <min_cx> <min_cz> <max_cx> <max_cz> [dimension]`: lists the structure
//! starts the generator finds whose source chunk lies in the window (`id cx cz pieces`).
use std::time::Instant;

use composter_worldgen::vanilla::generator::VanillaGenerator;
use composter_worldgen::vanilla::structure::template;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[0].parse().unwrap();
    let v: Vec<i32> = a[1..5].iter().map(|x| x.parse().unwrap()).collect();
    let dim = a.get(5).map(String::as_str).unwrap_or("overworld");
    if !template::configure_dev_default() {
        eprintln!("no templates available");
    }
    let t = Instant::now();
    let g = VanillaGenerator::new(dim, seed);
    let mut seen = std::collections::BTreeSet::new();
    for s in g.starts_in_window(v[0], v[1], v[2], v[3]) {
        seen.insert((s.id.clone(), s.chunk.0, s.chunk.1, s.pieces.len()));
    }
    for (id, x, z, p) in &seen {
        println!("{id} {x} {z} {p}");
    }
    if let Ok(want) = std::env::var("PIECES") {
        use composter_worldgen::vanilla::structure::jigsaw::ElementKind;
        use composter_worldgen::vanilla::structure::start::PieceData;
        for s in g.starts_in_window(v[0], v[1], v[2], v[3]) {
            if s.id != want {
                continue;
            }
            println!("START {} {} {}", s.id, s.chunk.0, s.chunk.1);
            for p in &s.pieces {
                let loc = match &p.data {
                    PieceData::Jigsaw(j) => match &j.element.kind {
                        ElementKind::Single { location, .. } => location.clone(),
                        _ => "?".into(),
                    },
                    _ => p.ty.into(),
                };
                println!("P {} {} {} {} {} {} {}", p.bb.min_x, p.bb.min_y, p.bb.min_z, p.bb.max_x, p.bb.max_y, p.bb.max_z, loc);
            }
        }
    }
    if std::env::var("GEN").is_ok() {
        use composter_world::ChunkGenerator;
        for s in g.starts_in_window(v[0], v[1], v[2], v[3]) {
            let Some(bb) = s.bounding_box() else { continue };
            println!("{} bb {:?}", s.id, bb);
            for cz in (bb.min_z >> 4)..=(bb.max_z >> 4) {
                for cx in (bb.min_x >> 4)..=(bb.max_x >> 4) {
                    let c = g.generate(composter_world::ChunkPos { x: cx, z: cz });
                    let mut n = 0;
                    for y in -64..320 { for z in 0..16 { for x in 0..16 {
                        let b = c.get_block(x, y, z);
                        if matches!(composter_data::blocks::name(b), Some("minecraft:obsidian" | "minecraft:crying_obsidian" | "minecraft:netherrack")) { n += 1; }
                    } } }
                    println!("  chunk {cx} {cz}: obsidian/netherrack {n}");
                }
            }
        }
    }
    eprintln!("{} starts in {:?}", seen.len(), t.elapsed());
}

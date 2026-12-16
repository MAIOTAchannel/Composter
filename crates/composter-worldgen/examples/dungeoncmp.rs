//! `dungeoncmp <world_dir> <seed> <cx0,cz0,cx1,cz1>`: compares the dungeon (`monster_room`) block entities
//! (spawners and `chests/simple_dungeon` chests with their `LootTableSeed`) our generator makes with those of a
//! world made by the official server, chunk by chunk. Env `VERBOSE=1` prints every difference.
use composter_anvil::AnvilStorage;
use composter_world::{ChunkGenerator, ChunkPos, ChunkStorage};
use composter_worldgen::vanilla::generator::VanillaGenerator;
use composter_worldgen::vanilla::structure::template;

fn dungeon_entities(c: &composter_world::Chunk) -> std::collections::BTreeMap<(i32, i32, i32), String> {
    c.block_entities()
        .map(|(p, e)| ((p.x, p.y, p.z), format!("{e:?}")))
        .filter(|(_, s)| s.contains("simple_dungeon") || s.starts_with("Spawner"))
        .collect()
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[1].parse().unwrap();
    let v: Vec<i32> = a[2].split(',').map(|x| x.parse().unwrap()).collect();
    let verbose = std::env::var("VERBOSE").is_ok();
    template::configure_dev_default();
    let g = VanillaGenerator::new("overworld", seed);
    let mut storage = AnvilStorage::open(&a[0]).unwrap();
    let (mut chunks, mut r_chest, mut o_chest, mut s_chest) = (0, 0, 0, 0);
    let (mut r_spawn, mut o_spawn, mut s_spawn) = (0, 0, 0);
    for cx in v[0]..=v[2] {
        for cz in v[1]..=v[3] {
            let pos = ChunkPos { x: cx, z: cz };
            let Ok(Some(theirs)) = storage.load(pos) else {
                continue;
            };
            chunks += 1;
            let ours = g.generate(pos);
            let (t, o) = (dungeon_entities(&theirs), dungeon_entities(&ours));
            for (p, e) in &t {
                let chest = !e.starts_with("Spawner");
                if chest {
                    r_chest += 1;
                } else {
                    r_spawn += 1;
                }
                if o.get(p) == Some(e) {
                    if chest {
                        s_chest += 1;
                    } else {
                        s_spawn += 1;
                    }
                } else if verbose {
                    println!(
                        "ref only/different {p:?}\n  ref  {e}\n  ours {:?}",
                        o.get(p)
                    );
                }
            }
            for (p, e) in &o {
                if e.starts_with("Spawner") {
                    o_spawn += 1;
                } else {
                    o_chest += 1;
                }
                if !t.contains_key(p) && verbose {
                    println!("ours only {p:?}\n  ours {e}");
                }
            }
        }
    }
    println!(
        "chunks {chunks}: dungeon chests ref {r_chest} ours {o_chest} identical {s_chest}; spawners ref {r_spawn} ours {o_spawn} identical {s_spawn}"
    );
}

//! `colmap <world_dir> <seed> <min_x> <min_z> <max_x> <max_z> <name-substring>`: prints, for every column in the
//! block window, the topmost y of a block whose name contains the substring in the reference world (left map)
//! and in the generated chunk (right map). `.` = none; a letter encodes (y - base) for compact comparison.
use std::collections::HashMap;

use composter_anvil::AnvilStorage;
use composter_world::{ChunkGenerator, ChunkPos, ChunkStorage};
use composter_worldgen::vanilla::generator::VanillaGenerator;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[1].parse().unwrap();
    let v: Vec<i32> = a[2..6].iter().map(|x| x.parse().unwrap()).collect();
    let pat = a[6].as_str();
    let mut storage = AnvilStorage::open(&a[0]).unwrap();
    composter_worldgen::vanilla::structure::template::configure_dev_default();
    let g = VanillaGenerator::new("overworld", seed);
    let mut cache: HashMap<(i32, i32), (composter_world::Chunk, composter_world::Chunk)> = HashMap::new();
    let mut top = |x: i32, z: i32, which: usize| -> Option<i32> {
        let key = (x >> 4, z >> 4);
        let e = cache.entry(key).or_insert_with(|| {
            let p = ChunkPos { x: key.0, z: key.1 };
            (storage.load(p).unwrap().unwrap(), g.generate(p))
        });
        let c = if which == 0 { &e.0 } else { &e.1 };
        for y in (-64..320).rev() {
            let s = c.get_block((x & 15) as usize, y, (z & 15) as usize);
            if composter_data::blocks::name(s).is_some_and(|n| n.contains(pat)) {
                return Some(y);
            }
        }
        None
    };
    for z in v[1]..=v[3] {
        let (mut l, mut r) = (String::new(), String::new());
        for x in v[0]..=v[2] {
            let f = |t: Option<i32>| t.map_or('.', |y| char::from(b'A' + ((y - 40).clamp(0, 50) as u8)));
            l.push(f(top(x, z, 0)));
            r.push(f(top(x, z, 1)));
        }
        println!("{z:5} {l}   {r}");
    }
}

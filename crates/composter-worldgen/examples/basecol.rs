//! `basecol <seed> x z [x z ...]`: prints base terrain columns like the Java `Probe2`.
use composter_worldgen::vanilla::chunk::base_column;
use composter_worldgen::vanilla::settings::Compiled;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[0].parse().unwrap();
    let c = Compiled::new("minecraft:overworld", seed);
    let air = c.settings.air;
    let (water, lava, def) = (c.settings.water, c.settings.lava, c.settings.default_block);
    for t in a[1..].chunks(2) {
        let (x, z): (i32, i32) = (t[0].parse().unwrap(), t[1].parse().unwrap());
        let col = base_column(&c, x, z);
        let s: String = col
            .iter()
            .map(|&b| {
                if b == air {
                    'A'
                } else if b == def {
                    'S'
                } else if b == water {
                    'W'
                } else if b == lava {
                    'L'
                } else {
                    '?'
                }
            })
            .collect();
        println!("COL {x} {z} {s}");
    }
}

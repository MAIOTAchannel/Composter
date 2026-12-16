//! `locatecmp <seed> <structure> <x,z>...`: the position `/locate structure` reports from each origin.
use composter_worldgen::vanilla::generator::VanillaGenerator;
use composter_worldgen::vanilla::structure::template;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[0].parse().unwrap();
    template::configure_dev_default();
    let dim = std::env::var("DIM").unwrap_or_else(|_| "overworld".into());
    let g = VanillaGenerator::new(&dim, seed);
    for o in &a[2..] {
        let (x, z) = o.split_once(',').unwrap();
        let (x, z): (i32, i32) = (x.parse().unwrap(), z.parse().unwrap());
        match g.locate_structure(&a[1], x, z, 100) {
            Some((px, pz)) => {
                let d = (f64::from(px - x).powi(2) + f64::from(pz - z).powi(2)).sqrt().floor() as i32;
                println!("{x},{z}: The nearest {} is at [{px}, ~, {pz}] ({d} blocks away)", a[1]);
            }
            None => println!("{x},{z}: none"),
        }
    }
}

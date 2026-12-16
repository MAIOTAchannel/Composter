//! `noiseprobe <seed> <noise id> x y z [x y z ...]`: values of a named noise at block positions.
use composter_worldgen::vanilla::density::RandomState;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let state = RandomState::new(a[0].parse().unwrap(), false);
    let noise = state.noise(&a[1]);
    for c in a[2..].chunks(3) {
        let p: Vec<f64> = c.iter().map(|v| v.parse().unwrap()).collect();
        println!("{},{},{} {}", c[0], c[1], c[2], noise.get(p[0], p[1], p[2]));
    }
}

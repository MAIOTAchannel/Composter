//! `cargo run --example probe -- <seed> <function> x y z [x y z ...]`: prints density
//! function values in the same format as the Java reference probe.
use composter_worldgen::vanilla::density::{Compiler, Df, RandomState, SamplerContext};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[0].parse().unwrap();
    let which = &a[1];
    let state = RandomState::new(seed, false);
    let mut c = Compiler::new(&state);
    let router = state.data.require("noise_settings", "overworld")["noise_router"].clone();
    let df = match which.as_str() {
        "temperature" | "vegetation" | "continents" | "erosion" | "depth" | "ridges" => {
            Df::parse(&router[which.as_str()])
        }
        "final" => Df::parse(&router["final_density"]),
        "surface" => Df::parse(&router["chunk_surface_level"]),
        other => Df::Ref(other.to_string()),
    };
    let s = c.sampler(&df);
    let mut ctx = SamplerContext::new(false);
    for t in a[2..].chunks(3) {
        let (x, y, z): (i32, i32, i32) = (
            t[0].parse().unwrap(),
            t[1].parse().unwrap(),
            t[2].parse().unwrap(),
        );
        let v = s.sample_value(&mut ctx, x, y, z);
        println!("{which} {x} {y} {z} {v} {:x}", v.to_bits());
    }
}

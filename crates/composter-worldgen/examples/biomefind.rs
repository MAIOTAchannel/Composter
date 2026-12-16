//! `biomefind <seed> <radius_blocks> <step_blocks> <y> biome1,biome2,..`: prints, for each wanted
//! biome (name without `minecraft:`), the closest sampled block position to the origin (spiral by
//! distance) at height `y`, plus the size of the connected sampled patch around it. Used to pick
//! reference-world areas.
use std::collections::HashMap;

use composter_worldgen::vanilla::biome::{BiomeContext, BiomeSource, biome_name};
use composter_worldgen::vanilla::density::{Compiler, RandomState};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: i64 = a[0].parse().unwrap();
    let radius: i32 = a[1].parse().unwrap();
    let step: i32 = a[2].parse().unwrap();
    let y: i32 = a[3].parse().unwrap();
    let want: Vec<&str> = a[4].split(',').collect();
    let dim = a.get(5).map(String::as_str).unwrap_or("overworld");
    let state = RandomState::new(seed, false);
    let mut c = Compiler::new(&state);
    let source = BiomeSource::for_dimension(&state, &mut c, dim);
    let mut ctx = BiomeContext::new();
    let n = (radius / step) as i32;
    let mut grid: HashMap<(i32, i32), String> = HashMap::new();
    for gz in -n..=n {
        for gx in -n..=n {
            let id = source.biome_at_quart(&mut ctx, (gx * step) >> 2, y >> 2, (gz * step) >> 2);
            grid.insert((gx, gz), biome_name(id)[10..].to_string());
        }
    }
    for w in want {
        let mut best: Option<(i64, i32, i32)> = None;
        for (&(gx, gz), b) in &grid {
            if b == w {
                let d = (gx as i64).pow(2) + (gz as i64).pow(2);
                if best.is_none_or(|x| d < x.0) {
                    best = Some((d, gx, gz));
                }
            }
        }
        match best {
            None => println!("{w}: none"),
            Some((_, gx, gz)) => {
                // Largest square (in grid cells) fully of this biome centred near the best cell.
                let mut r = 0;
                while (-r - 1..=r + 1).all(|dz| {
                    (-r - 1..=r + 1).all(|dx| grid.get(&(gx + dx, gz + dz)).map(String::as_str) == Some(w))
                }) {
                    r += 1;
                }
                println!("{w}: x={} z={} halfsize_blocks={}", gx * step, gz * step, r * step);
            }
        }
    }
}

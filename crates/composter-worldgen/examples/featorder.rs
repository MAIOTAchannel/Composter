//! `featorder <dimension>`: prints the feature order per decoration step.
use composter_worldgen::vanilla::generator::VanillaGenerator;

fn main() {
    let dim = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "overworld".into());
    let g = VanillaGenerator::new(&dim, 1);
    for (step, list) in g.feature_steps().iter().enumerate() {
        println!("step {step}: {}", list.join(" "));
    }
}

//! Bit-exact checks of the density function interpreter against values produced by the
//! official 26.3 server code (`RandomState.sampleBlockValueUncached`), seed 1234567890123.

use composter_worldgen::vanilla::density::{Compiler, Df, RandomState, SamplerContext};

const SEED: i64 = 1234567890123;

fn sample(f: &str, pts: &[(i32, i32, i32)]) -> Vec<u32> {
    let state = RandomState::new(SEED, false);
    let mut c = Compiler::new(&state);
    let router = &state.data.require("noise_settings", "overworld")["noise_router"];
    let s = c.sampler(&Df::parse(&router[f]));
    let mut ctx = SamplerContext::new(false);
    pts.iter()
        .map(|&(x, y, z)| s.sample_value(&mut ctx, x, y, z).to_bits())
        .collect()
}

#[test]
fn continents_match_vanilla() {
    let got = sample("continents", &[(0, 64, 0), (100, 64, 100), (-500, 64, 300)]);
    assert_eq!(got, vec![0x3e6ade06, 0x3e4d2e82, 0xbd371642]);
}

#[test]
fn final_density_matches_vanilla() {
    let pts = [
        (0, 64, 0),
        (100, 64, 100),
        (-500, 64, 300),
        (33, -20, -71),
        (1234, 100, -999),
        (-3000, 10, 4500),
        (17, 200, 17),
        (-64, -64, -64),
        (5, 319, 5),
    ];
    let got = sample("final_density", &pts);
    assert_eq!(
        got,
        vec![
            0xbe28cc5d, 0x3e91296e, 0xbdffe630, 0x3d959cac, 0xbbfc470d, 0x3db5a5ac, 0xbeeaaaab,
            0x3d19872a, 0xbcccc1e0
        ]
    );
}

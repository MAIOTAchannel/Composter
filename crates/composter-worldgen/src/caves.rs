//! Cheese and spaghetti caves from coarse 3D noise grids, interpolated per block.
//! Caves stay `Column::cave_top` below the surface so they never breach water, sand
//! or the sea floor, except at the deliberate cave mouths on dry land.

use crate::NoiseGenerator;
use crate::buf::{Buf, id};
use crate::noise::Fbm;
use crate::terrain::Column;

pub(crate) struct CaveNoise {
    cheese: Fbm,
    spag_a: Fbm,
    spag_b: Fbm,
}

const CAVE_MIN_Y: i32 = -59;
/// Cave air at or below this Y becomes lava (vanilla's lava lakes).
const LAVA_TOP: i32 = -55;

impl CaveNoise {
    pub(crate) fn new(seed: u64) -> Self {
        Self {
            cheese: Fbm::new(seed, 21, 2),
            spag_a: Fbm::new(seed, 22, 2),
            spag_b: Fbm::new(seed, 23, 2),
        }
    }

    fn eval(&self, x: i32, y: i32, z: i32) -> [f32; 3] {
        let (x, y, z) = (f64::from(x), f64::from(y), f64::from(z));
        [
            self.cheese.get3(x / 40.0, y / 24.0, z / 40.0) as f32,
            self.spag_a.get3(x / 30.0, y / 22.0, z / 30.0) as f32,
            self.spag_b.get3(x / 30.0, y / 22.0, z / 30.0) as f32,
        ]
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl NoiseGenerator {
    pub(crate) fn carve_caves(&self, buf: &mut Buf, cols: &[Column]) {
        let top = cols.iter().map(|c| c.cave_top).max().unwrap_or(i32::MIN);
        if top < CAVE_MIN_Y {
            return;
        }
        let top = top.min(300);
        let layers = ((top - CAVE_MIN_Y) / 4 + 2) as usize;
        // fields[(gz * 5 + gx) * layers + j]
        let mut fields = vec![[0f32; 3]; 25 * layers];
        for gz in 0..5 {
            for gx in 0..5 {
                for j in 0..layers {
                    fields[(gz * 5 + gx) * layers + j] = self.caves.eval(
                        buf.x0 + gx as i32 * 4,
                        CAVE_MIN_Y + j as i32 * 4,
                        buf.z0 + gz as i32 * 4,
                    );
                }
            }
        }
        let b = &self.blocks;
        let (bedrock, water, lava) = (id(b.bedrock), id(b.water), id(b.lava));
        let mut col_fields = vec![[0f32; 3]; layers];
        for lz in 0..16usize {
            for lx in 0..16usize {
                let col = &cols[lz * 16 + lx];
                if col.cave_top < CAVE_MIN_Y {
                    continue;
                }
                let (gx, fx) = (lx / 4, (lx % 4) as f32 / 4.0);
                let (gz, fz) = (lz / 4, (lz % 4) as f32 / 4.0);
                for (j, out) in col_fields.iter_mut().enumerate() {
                    let at = |dx: usize, dz: usize| fields[((gz + dz) * 5 + gx + dx) * layers + j];
                    let (p00, p10, p01, p11) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
                    for (k, o) in out.iter_mut().enumerate() {
                        *o = lerp(lerp(p00[k], p10[k], fx), lerp(p01[k], p11[k], fx), fz);
                    }
                }
                let width = if col.entrance { 0.12 } else { 0.07 };
                for y in CAVE_MIN_Y..=col.cave_top.min(319) {
                    let j = ((y - CAVE_MIN_Y) / 4) as usize;
                    let fy = ((y - CAVE_MIN_Y) % 4) as f32 / 4.0;
                    let (f0, f1) = (col_fields[j], col_fields[j + 1]);
                    let cheese = lerp(f0[0], f1[0], fy);
                    let a = lerp(f0[1], f1[1], fy);
                    let c = lerp(f0[2], f1[2], fy);
                    let cheese_hit = y < 52 && cheese < -0.6 - 0.05 * (y.max(0) as f32 / 52.0);
                    let spaghetti_hit = a.abs() < width && c.abs() < width;
                    if !(cheese_hit || spaghetti_hit) {
                        continue;
                    }
                    let i = Buf::idx(lx, y, lz);
                    let cur = buf.data[i];
                    if cur == 0 || cur == bedrock || cur == water || cur == lava {
                        continue;
                    }
                    buf.data[i] = if y <= LAVA_TOP { lava } else { 0 };
                }
            }
        }
    }
}

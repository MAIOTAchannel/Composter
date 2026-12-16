//! Ore veins and stone blobs. Veins are seeded per (chunk, kind, attempt) and a chunk
//! also replays the veins rooted in its eight neighbours (in absolute chunk order), so
//! a vein crossing a border is complete and independent of generation order.

use composter_world::BlockState;

use crate::NoiseGenerator;
use crate::blocks::{Blocks, OrePair};
use crate::buf::{Buf, id};
use crate::noise::{Rng, hash};
use crate::terrain::{Biome, Column};

#[derive(Clone, Copy)]
enum Dist {
    Uniform(i32, i32),
    Triangle(i32, i32),
}

impl Dist {
    fn pick(self, rng: &mut Rng) -> i32 {
        match self {
            Dist::Uniform(lo, hi) => rng.range(lo, hi),
            Dist::Triangle(lo, hi) => {
                let span = hi - lo;
                lo + (rng.range(0, span) + rng.range(0, span)) / 2
            }
        }
    }
}

/// What a vein turns into.
#[derive(Clone, Copy)]
enum Target {
    /// Ore replacing stone and deepslate with the matching variant.
    Ore(fn(&Blocks) -> &OrePair),
    /// Plain block replacing stone only.
    InStone(fn(&Blocks) -> BlockState),
    /// Plain block replacing deepslate only.
    InDeepslate(fn(&Blocks) -> BlockState),
}

struct VeinSpec {
    target: Target,
    size: i32,
    count: u32,
    chance: f64,
    dist: Dist,
}

const fn spec(target: Target, size: i32, count: u32, chance: f64, dist: Dist) -> VeinSpec {
    VeinSpec {
        target,
        size,
        count,
        chance,
        dist,
    }
}

fn specs() -> Vec<VeinSpec> {
    use Dist::{Triangle, Uniform};
    use Target::{InDeepslate, InStone, Ore};
    vec![
        spec(InStone(|b| b.dirt), 33, 7, 1.0, Uniform(0, 160)),
        spec(InStone(|b| b.granite), 33, 2, 0.7, Uniform(0, 70)),
        spec(InStone(|b| b.diorite), 33, 2, 0.7, Uniform(0, 70)),
        spec(InStone(|b| b.andesite), 33, 2, 0.7, Uniform(0, 70)),
        spec(InDeepslate(|b| b.tuff), 33, 2, 1.0, Uniform(-64, 0)),
        spec(Ore(|b| &b.coal), 17, 20, 1.0, Uniform(0, 192)),
        spec(Ore(|b| &b.coal), 17, 30, 1.0, Uniform(136, 256)),
        spec(Ore(|b| &b.iron), 9, 10, 1.0, Triangle(-24, 56)),
        spec(Ore(|b| &b.iron), 4, 10, 1.0, Uniform(-64, 72)),
        spec(Ore(|b| &b.copper), 10, 16, 1.0, Triangle(-16, 112)),
        spec(Ore(|b| &b.gold), 9, 4, 1.0, Triangle(-64, 32)),
        spec(Ore(|b| &b.gold), 9, 1, 0.5, Uniform(-64, -48)),
        spec(Ore(|b| &b.redstone), 8, 4, 1.0, Uniform(-64, 15)),
        spec(Ore(|b| &b.redstone), 8, 8, 1.0, Triangle(-96, 32)),
        spec(Ore(|b| &b.lapis), 7, 2, 1.0, Triangle(-32, 32)),
        spec(Ore(|b| &b.diamond), 4, 7, 1.0, Triangle(-144, 16)),
        spec(Ore(|b| &b.diamond), 12, 1, 0.12, Triangle(-144, 16)),
    ]
}

/// Largest distance of a vein block from its origin, horizontally and vertically.
fn reach(size: i32) -> i32 {
    let s = f64::from(size);
    (s / 8.0 + (s / 8.0 + 1.0) / 2.0).ceil() as i32 + 2
}

/// Vanilla-style vein: a chain of spheres along a short line. `visit` gets each block.
fn vein_blocks(
    rng: &mut Rng,
    ox: i32,
    oy: i32,
    oz: i32,
    size: i32,
    mut visit: impl FnMut(i32, i32, i32),
) {
    let s = f64::from(size);
    let angle = rng.f64() * std::f64::consts::PI;
    let (sin, cos) = angle.sin_cos();
    let (x1, x2) = (f64::from(ox) + sin * s / 8.0, f64::from(ox) - sin * s / 8.0);
    let (z1, z2) = (f64::from(oz) + cos * s / 8.0, f64::from(oz) - cos * s / 8.0);
    let y1 = f64::from(oy + rng.range(0, 2) - 2);
    let y2 = f64::from(oy + rng.range(0, 2) - 2);
    for i in 0..size {
        let t = f64::from(i) / s;
        let (cx, cy, cz) = (x1 + (x2 - x1) * t, y1 + (y2 - y1) * t, z1 + (z2 - z1) * t);
        let r0 = rng.f64() * s / 16.0;
        let radius = (((t * std::f64::consts::PI).sin() + 1.0) * r0 + 1.0) / 2.0;
        let (bx0, bx1) = ((cx - radius).floor() as i32, (cx + radius).floor() as i32);
        let (by0, by1) = ((cy - radius).floor() as i32, (cy + radius).floor() as i32);
        let (bz0, bz1) = ((cz - radius).floor() as i32, (cz + radius).floor() as i32);
        for bx in bx0..=bx1 {
            let dx = (f64::from(bx) + 0.5 - cx) / radius;
            if dx * dx >= 1.0 {
                continue;
            }
            for by in by0..=by1 {
                let dy = (f64::from(by) + 0.5 - cy) / radius;
                if dx * dx + dy * dy >= 1.0 {
                    continue;
                }
                for bz in bz0..=bz1 {
                    let dz = (f64::from(bz) + 0.5 - cz) / radius;
                    if dx * dx + dy * dy + dz * dz < 1.0 {
                        visit(bx, by, bz);
                    }
                }
            }
        }
    }
}

impl NoiseGenerator {
    pub(crate) fn place_ores(&self, cx: i32, cz: i32, buf: &mut Buf, cols: &[Column]) {
        let b = &self.blocks;
        let (stone, deepslate) = (id(b.stone), id(b.deepslate));
        let specs = specs();
        for ncz in cz - 1..=cz + 1 {
            for ncx in cx - 1..=cx + 1 {
                for (k, sp) in specs.iter().enumerate() {
                    let r = reach(sp.size);
                    for attempt in 0..sp.count {
                        let mut rng = Rng::new(hash(
                            self.seed as u64,
                            i64::from(ncx),
                            i64::from(ncz),
                            100 + k as i64,
                            i64::from(attempt),
                        ));
                        let ox = ncx * 16 + rng.below(16) as i32;
                        let oz = ncz * 16 + rng.below(16) as i32;
                        let oy = sp.dist.pick(&mut rng);
                        if sp.chance < 1.0 && rng.f64() >= sp.chance {
                            continue;
                        }
                        if !(-64..320).contains(&oy)
                            || ox + r < buf.x0
                            || ox - r > buf.x0 + 15
                            || oz + r < buf.z0
                            || oz - r > buf.z0 + 15
                        {
                            continue;
                        }
                        vein_blocks(&mut rng, ox, oy, oz, sp.size, |x, y, z| {
                            let Some(i) = buf.locate(x, y, z) else { return };
                            let cur = buf.data[i];
                            let new = match sp.target {
                                Target::Ore(f) if cur == stone => f(b).stone,
                                Target::Ore(f) if cur == deepslate => f(b).deepslate,
                                Target::InStone(f) if cur == stone => f(b),
                                Target::InDeepslate(f) if cur == deepslate => f(b),
                                _ => return,
                            };
                            buf.data[i] = id(new);
                        });
                    }
                }
            }
        }
        // Emerald: single blocks, only inside this chunk and only under mountains.
        for attempt in 0..12 {
            let mut rng = Rng::new(hash(
                self.seed as u64,
                i64::from(cx),
                i64::from(cz),
                99,
                attempt,
            ));
            let (lx, lz) = (rng.below(16) as usize, rng.below(16) as usize);
            let col = &cols[lz * 16 + lx];
            if !matches!(col.biome, Biome::StonyPeaks | Biome::FrozenPeaks) {
                continue;
            }
            let hi = col.h - 8;
            if hi < -16 {
                continue;
            }
            let y = rng.range(-16, hi);
            let i = Buf::idx(lx, y, lz);
            if buf.data[i] == stone {
                buf.data[i] = id(b.emerald.stone);
            } else if buf.data[i] == deepslate {
                buf.data[i] = id(b.emerald.deepslate);
            }
        }
    }
}

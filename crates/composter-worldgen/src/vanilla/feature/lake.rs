//! `LakeFeature` (lava pools).

use serde_json::Value;

use super::bu::*;
use super::providers::StateProvider;
use super::{DecoRandom, Pos, Pred, Region, Tags};
use crate::vanilla::random::RandomSource;

pub struct Lake {
    fluid: StateProvider,
    barrier: StateProvider,
    can_place_feature: Pred,
    can_replace_with_air_or_fluid: Pred,
    can_replace_with_barrier: Pred,
}

fn liquid(s: u16) -> bool {
    matches!(
        name(s),
        "minecraft:water" | "minecraft:lava" | "minecraft:bubble_column"
    )
}

impl Lake {
    pub fn parse(v: &Value, tags: &Tags) -> Option<Lake> {
        Some(Lake {
            fluid: StateProvider::parse(&v["fluid"], tags)?,
            barrier: StateProvider::parse(&v["barrier"], tags)?,
            can_place_feature: Pred::parse(&v["can_place_feature"], tags)?,
            can_replace_with_air_or_fluid: Pred::parse(&v["can_replace_with_air_or_fluid"], tags)?,
            can_replace_with_barrier: Pred::parse(&v["can_replace_with_barrier"], tags)?,
        })
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        if origin.1 <= r.min_y + 4 {
            return false;
        }
        let origin = (origin.0 - 8, origin.1 - 4, origin.2 - 8);
        let mut grid = [false; 2048];
        let spots = random.next_int_bound(4) + 4;
        for _ in 0..spots {
            let xr = random.next_double() * 6.0 + 3.0;
            let yr = random.next_double() * 4.0 + 2.0;
            let zr = random.next_double() * 6.0 + 3.0;
            let xp = random.next_double() * (16.0 - xr - 2.0) + 1.0 + xr / 2.0;
            let yp = random.next_double() * (8.0 - yr - 4.0) + 2.0 + yr / 2.0;
            let zp = random.next_double() * (16.0 - zr - 2.0) + 1.0 + zr / 2.0;
            for xx in 1..15usize {
                for zz in 1..15usize {
                    for yy in 1..7usize {
                        let xd = (xx as f64 - xp) / (xr / 2.0);
                        let yd = (yy as f64 - yp) / (yr / 2.0);
                        let zd = (zz as f64 - zp) / (zr / 2.0);
                        if xd * xd + yd * yd + zd * zd < 1.0 {
                            grid[(xx * 16 + zz) * 8 + yy] = true;
                        }
                    }
                }
            }
        }
        let fluid = self.fluid.state(r, random, origin);
        let edge = |xx: usize, zz: usize, yy: usize| -> bool {
            !grid[(xx * 16 + zz) * 8 + yy]
                && (xx < 15 && grid[((xx + 1) * 16 + zz) * 8 + yy]
                    || xx > 0 && grid[((xx - 1) * 16 + zz) * 8 + yy]
                    || zz < 15 && grid[(xx * 16 + zz + 1) * 8 + yy]
                    || zz > 0 && grid[(xx * 16 + (zz - 1)) * 8 + yy]
                    || yy < 7 && grid[(xx * 16 + zz) * 8 + yy + 1]
                    || yy > 0 && grid[(xx * 16 + zz) * 8 + (yy - 1)])
        };
        let at = |xx: usize, zz: usize, yy: usize| {
            (
                origin.0 + xx as i32,
                origin.1 + yy as i32,
                origin.2 + zz as i32,
            )
        };
        for xx in 0..16usize {
            for zz in 0..16usize {
                for yy in 0..8usize {
                    if edge(xx, zz, yy) {
                        let p = at(xx, zz, yy);
                        let s = r.get(p.0, p.1, p.2);
                        if yy >= 4 && liquid(s) {
                            return false;
                        }
                        if yy < 4 && !solid(s) && s != fluid {
                            return false;
                        }
                        if !self.can_place_feature.test(r, p) {
                            return false;
                        }
                    }
                }
            }
        }
        let cave_air = st("cave_air");
        for xx in 0..16usize {
            for zz in 0..16usize {
                for yy in 0..8usize {
                    if grid[(xx * 16 + zz) * 8 + yy] {
                        let p = at(xx, zz, yy);
                        if self.can_replace_with_air_or_fluid.test(r, p) {
                            r.set(p.0, p.1, p.2, if yy >= 4 { cave_air } else { fluid });
                        }
                    }
                }
            }
        }
        let barrier = self.barrier.state(r, random, origin);
        if !is_air(barrier) {
            for xx in 0..16usize {
                for zz in 0..16usize {
                    for yy in 0..8usize {
                        if edge(xx, zz, yy) && (yy < 4 || random.next_int_bound(2) != 0) {
                            let p = at(xx, zz, yy);
                            if solid(r.get(p.0, p.1, p.2))
                                && self.can_replace_with_barrier.test(r, p)
                            {
                                r.set(p.0, p.1, p.2, barrier);
                            }
                        }
                    }
                }
            }
        }
        true
    }
}

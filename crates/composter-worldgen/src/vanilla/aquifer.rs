//! Noise based aquifers (`Aquifer.NoiseBasedAquifer`): per-chunk fluid pockets, lava
//! below y=-54 and the barrier noise that separates them.

use std::collections::HashMap;

use super::density::{SamplerContext, SamplerRef, Volume};
use super::random::{AnyFactory, RandomSource};


/// `DimensionType.WAY_BELOW_MIN_Y`.
pub const fn way_below_min_y() -> i32 {
    -2032 << 4
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FluidStatus {
    pub level: i32,
    pub fluid: u16,
}

impl FluidStatus {
    pub fn at(&self, y: i32, air: u16) -> u16 {
        if y < self.level { self.fluid } else { air }
    }
}

/// Block states the aquifer distinguishes.
#[derive(Clone, Copy, Debug)]
pub struct AquiferBlocks {
    pub air: u16,
    pub water: u16,
    pub lava: u16,
}

pub struct FluidPicker {
    pub lava: FluidStatus,
    pub sea: FluidStatus,
    min_level: i32,
}

impl FluidPicker {
    pub fn new(sea_level: i32, default_fluid: u16, lava: u16) -> Self {
        Self {
            lava: FluidStatus {
                level: -54,
                fluid: lava,
            },
            sea: FluidStatus {
                level: sea_level,
                fluid: default_fluid,
            },
            min_level: (-54).min(sea_level),
        }
    }
    pub fn compute(&self, _x: i32, y: i32, _z: i32) -> FluidStatus {
        if y < self.min_level { self.lava } else { self.sea }
    }
}

pub struct AquiferSamplers {
    pub barrier: SamplerRef,
    pub floodedness: SamplerRef,
    pub spread: SamplerRef,
    pub lava: SamplerRef,
    pub exclusion: SamplerRef,
    pub surface_level: SamplerRef,
}

const SURFACE_OFFSETS: [(i32, i32); 13] = [
    (0, 0),
    (-2, -1),
    (-1, -1),
    (0, -1),
    (1, -1),
    (-3, 0),
    (-2, 0),
    (-1, 0),
    (1, 0),
    (-2, 1),
    (-1, 1),
    (0, 1),
    (1, 1),
];

fn similarity(d1: i32, d2: i32) -> f64 {
    1.0 - (d2 - d1) as f64 / 25.0
}

fn grid_x(b: i32) -> i32 {
    b >> 4
}
fn grid_y(b: i32) -> i32 {
    b.div_euclid(12)
}
fn from_grid_x(g: i32, off: i32) -> i32 {
    (g << 4) + off
}
fn from_grid_y(g: i32, off: i32) -> i32 {
    g * 12 + off
}

pub struct Aquifer<'a> {
    s: &'a AquiferSamplers,
    picker: &'a FluidPicker,
    blocks: AquiferBlocks,
    random: AnyFactory,
    cache: Vec<Option<FluidStatus>>,
    locations: Vec<Option<(i32, i32, i32)>>,
    surface_cache: HashMap<(i32, i32), i32>,
    skip_above_y: i32,
    min_grid: [i32; 3],
    grid_size_x: i32,
    grid_size_z: i32,
    pub schedule_fluid_update: bool,
    flowing_similarity: f64,
}

impl<'a> Aquifer<'a> {
    pub fn new(
        ctx: &mut SamplerContext,
        s: &'a AquiferSamplers,
        picker: &'a FluidPicker,
        blocks: AquiferBlocks,
        random: AnyFactory,
        volume: &Volume,
    ) -> Self {
        let min_gx = grid_x(volume.min[0] - 5);
        let max_gx = grid_x(volume.max_block(0) - 5) + 1;
        let min_gy = grid_y(volume.min[1] + 1) - 1;
        let max_gy = grid_y(volume.max_block(1) + 1) + 1;
        let min_gz = grid_x(volume.min[2] - 5);
        let max_gz = grid_x(volume.max_block(2) - 5) + 1;
        let size_x = max_gx - min_gx + 1;
        let size_y = max_gy - min_gy + 1;
        let size_z = max_gz - min_gz + 1;
        let total = (size_x * size_y * size_z) as usize;
        let mut a = Aquifer {
            s,
            picker,
            blocks,
            random,
            cache: vec![None; total],
            locations: vec![None; total],
            surface_cache: HashMap::new(),
            skip_above_y: 0,
            min_grid: [min_gx, min_gy, min_gz],
            grid_size_x: size_x,
            grid_size_z: size_z,
            schedule_fluid_update: false,
            flowing_similarity: similarity(10 * 10, 12 * 12),
        };
        let max_surface = a.max_surface_level(
            ctx,
            from_grid_x(min_gx, 0),
            from_grid_x(min_gz, 0),
            from_grid_x(max_gx, 9),
            from_grid_x(max_gz, 9),
        );
        let max_adjusted = max_surface + 8;
        let skip_grid_y = grid_y(max_adjusted + 12) + 1;
        a.skip_above_y = from_grid_y(skip_grid_y, 11) - 1;
        a
    }

    fn surface_level(&mut self, ctx: &mut SamplerContext, bx: i32, bz: i32) -> i32 {
        let qx = (bx >> 2) << 2;
        let qz = (bz >> 2) << 2;
        if let Some(v) = self.surface_cache.get(&(qx, qz)) {
            return *v;
        }
        let v = self.s.surface_level.sample_value(ctx, qx, 0, qz).floor() as i32;
        self.surface_cache.insert((qx, qz), v);
        v
    }

    fn max_surface_level(
        &mut self,
        ctx: &mut SamplerContext,
        min_bx: i32,
        min_bz: i32,
        max_bx: i32,
        max_bz: i32,
    ) -> i32 {
        let min_qx = min_bx >> 2;
        let max_qx = max_bx >> 2;
        let min_qz = min_bz >> 2;
        let max_qz = max_bz >> 2;
        let vol = Volume {
            size: [max_qx - min_qx + 1, 1, max_qz - min_qz + 1],
            min: [min_qx << 2, 0, min_qz << 2],
            step: [4, 1, 4],
        };
        let mut buf = vec![0.0f32; vol.len()];
        self.s.surface_level.sample_volume(ctx, &vol, &mut buf);
        let mut max_y = i32::MIN;
        for z in 0..vol.size[2] {
            for x in 0..vol.size[0] {
                let v = buf[vol.index(x, 0, z)].floor() as i32;
                self.surface_cache.insert((vol.block(0, x), vol.block(2, z)), v);
                max_y = max_y.max(v);
            }
        }
        max_y
    }

    fn index(&self, gx: i32, gy: i32, gz: i32) -> usize {
        let x = gx - self.min_grid[0];
        let y = gy - self.min_grid[1];
        let z = gz - self.min_grid[2];
        ((y * self.grid_size_z + z) * self.grid_size_x + x) as usize
    }

    /// `computeSubstance`: `None` means "use the default block".
    pub fn compute_substance(
        &mut self,
        ctx: &mut SamplerContext,
        bx: i32,
        by: i32,
        bz: i32,
        density: f64,
    ) -> Option<u16> {
        let air = self.blocks.air;
        if density > 0.0 {
            self.schedule_fluid_update = false;
            return None;
        }
        let global = self.picker.compute(bx, by, bz);
        if by > self.skip_above_y {
            self.schedule_fluid_update = false;
            return Some(global.at(by, air));
        }
        if global.at(by, air) == self.blocks.lava {
            self.schedule_fluid_update = false;
            return Some(self.blocks.lava);
        }
        let xa = grid_x(bx - 5);
        let ya = grid_y(by + 1);
        let za = grid_x(bz - 5);
        let mut d = [i32::MAX; 4];
        let mut idx = [0usize; 4];
        for x1 in 0..=1 {
            for y1 in -1..=1 {
                for z1 in 0..=1 {
                    let (gx, gy, gz) = (xa + x1, ya + y1, za + z1);
                    let index = self.index(gx, gy, gz);
                    let loc = match self.locations[index] {
                        Some(l) => l,
                        None => {
                            let mut r = self.random.at(gx, gy, gz);
                            let lx = from_grid_x(gx, r.next_int_bound(10));
                            let ly = from_grid_y(gy, r.next_int_bound(9));
                            let lz = from_grid_x(gz, r.next_int_bound(10));
                            self.locations[index] = Some((lx, ly, lz));
                            (lx, ly, lz)
                        }
                    };
                    let (dx, dy, dz) = (loc.0 - bx, loc.1 - by, loc.2 - bz);
                    let nd = dx * dx + dy * dy + dz * dz;
                    if d[0] >= nd {
                        d = [nd, d[0], d[1], d[2]];
                        idx = [index, idx[0], idx[1], idx[2]];
                    } else if d[1] >= nd {
                        d = [d[0], nd, d[1], d[2]];
                        idx = [idx[0], index, idx[1], idx[2]];
                    } else if d[2] >= nd {
                        d = [d[0], d[1], nd, d[2]];
                        idx = [idx[0], idx[1], index, idx[2]];
                    } else if d[3] >= nd {
                        d[3] = nd;
                        idx[3] = index;
                    }
                }
            }
        }
        let s1 = self.status(ctx, idx[0]);
        let sim12 = similarity(d[0], d[1]);
        let fluid = s1.at(by, air);
        if sim12 <= 0.0 {
            if sim12 >= self.flowing_similarity {
                let s2 = self.status(ctx, idx[1]);
                self.schedule_fluid_update = s1 != s2;
            } else {
                self.schedule_fluid_update = false;
            }
            return Some(fluid);
        }
        if fluid == self.blocks.water {
            let below = self.picker.compute(bx, by - 1, bz);
            if below.at(by - 1, air) == self.blocks.lava {
                self.schedule_fluid_update = true;
                return Some(fluid);
            }
        }
        let mut barrier_noise = f64::NAN;
        let s2 = self.status(ctx, idx[1]);
        let b12 = sim12 * self.pressure(ctx, bx, by, bz, &mut barrier_noise, s1, s2);
        if density + b12 > 0.0 {
            self.schedule_fluid_update = false;
            return None;
        }
        let s3 = self.status(ctx, idx[2]);
        let sim13 = similarity(d[0], d[2]);
        if sim13 > 0.0 {
            let b13 = sim12 * sim13 * self.pressure(ctx, bx, by, bz, &mut barrier_noise, s1, s3);
            if density + b13 > 0.0 {
                self.schedule_fluid_update = false;
                return None;
            }
        }
        let sim23 = similarity(d[1], d[2]);
        if sim23 > 0.0 {
            let b23 = sim12 * sim23 * self.pressure(ctx, bx, by, bz, &mut barrier_noise, s2, s3);
            if density + b23 > 0.0 {
                self.schedule_fluid_update = false;
                return None;
            }
        }
        let may12 = s1 != s2;
        let may23 = sim23 >= self.flowing_similarity && s2 != s3;
        let may13 = sim13 >= self.flowing_similarity && s1 != s3;
        if !may12 && !may23 && !may13 {
            let s4 = self.status(ctx, idx[3]);
            self.schedule_fluid_update = sim13 >= self.flowing_similarity
                && similarity(d[0], d[3]) >= self.flowing_similarity
                && s1 != s4;
        } else {
            self.schedule_fluid_update = true;
        }
        Some(fluid)
    }

    #[allow(clippy::too_many_arguments)]
    fn pressure(
        &mut self,
        ctx: &mut SamplerContext,
        bx: i32,
        by: i32,
        bz: i32,
        barrier: &mut f64,
        c1: FluidStatus,
        c2: FluidStatus,
    ) -> f64 {
        let air = self.blocks.air;
        let t1 = c1.at(by, air);
        let t2 = c2.at(by, air);
        let (lava, water) = (self.blocks.lava, self.blocks.water);
        if (t1 == lava && t2 == water) || (t1 == water && t2 == lava) {
            return 2.0;
        }
        let diff = (c1.level - c2.level).abs();
        if diff == 0 {
            return 0.0;
        }
        let avg = 0.5 * (c1.level + c2.level) as f64;
        let above = by as f64 + 0.5 - avg;
        let base = diff as f64 / 2.0;
        let edge = base - above.abs();
        let gradient = if above > 0.0 {
            let center = 0.0 + edge;
            if center > 0.0 { center / 1.5 } else { center / 2.5 }
        } else {
            let center = 3.0 + edge;
            if center > 0.0 { center / 3.0 } else { center / 10.0 }
        };
        let noise = if !(gradient < -2.0) && !(gradient > 2.0) {
            if barrier.is_nan() {
                *barrier = self.s.barrier.sample_value(ctx, bx, by, bz) as f64;
            }
            *barrier
        } else {
            0.0
        };
        2.0 * (noise + gradient)
    }

    fn status(&mut self, ctx: &mut SamplerContext, index: usize) -> FluidStatus {
        if let Some(s) = self.cache[index] {
            return s;
        }
        let (x, y, z) = self.locations[index].expect("aquifer location computed before use");
        let s = self.compute_fluid(ctx, x, y, z);
        self.cache[index] = Some(s);
        s
    }

    fn compute_fluid(&mut self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> FluidStatus {
        let air = self.blocks.air;
        let global = self.picker.compute(x, y, z);
        let mut lowest = i32::MAX;
        let top_of_cell = y + 12;
        let bottom_of_cell = y - 12;
        let mut center_under_global = false;
        for (ox, oz) in SURFACE_OFFSETS {
            let sx = x + (ox << 4);
            let sz = z + (oz << 4);
            let surface = self.surface_level(ctx, sx, sz);
            let adjusted = surface + 8;
            let start = ox == 0 && oz == 0;
            if start && bottom_of_cell > adjusted {
                return global;
            }
            let pokes = top_of_cell > adjusted;
            if pokes || start {
                let at_surface = self.picker.compute(sx, adjusted, sz);
                if at_surface.at(adjusted, air) != air {
                    if start {
                        center_under_global = true;
                    }
                    if pokes {
                        return at_surface;
                    }
                }
            }
            lowest = lowest.min(surface);
        }
        let level = self.compute_surface_level(ctx, x, y, z, global, lowest, center_under_global);
        FluidStatus {
            level,
            fluid: self.compute_fluid_type(ctx, x, y, z, global, level),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_surface_level(
        &mut self,
        ctx: &mut SamplerContext,
        x: i32,
        y: i32,
        z: i32,
        global: FluidStatus,
        lowest: i32,
        center_under_global: bool,
    ) -> i32 {
        let (partially, fully);
        if self.s.exclusion.sample_value(ctx, x, y, z) as f64 > 0.0 {
            partially = -1.0;
            fully = -1.0;
        } else {
            let distance_below = (lowest + 8) - y;
            let factor = if center_under_global {
                clamped_map(distance_below as f64, 0.0, 64.0, 1.0, 0.0)
            } else {
                0.0
            };
            let noise = (self.s.floodedness.sample_value(ctx, x, y, z) as f64).clamp(-1.0, 1.0);
            let fully_thr = map(factor, 1.0, 0.0, -0.3, 0.8);
            let partial_thr = map(factor, 1.0, 0.0, -0.8, 0.4);
            partially = noise - partial_thr;
            fully = noise - fully_thr;
        }
        if fully > 0.0 {
            global.level
        } else if partially > 0.0 {
            self.randomized_level(ctx, x, y, z, lowest)
        } else {
            way_below_min_y()
        }
    }

    fn randomized_level(&mut self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32, lowest: i32) -> i32 {
        let cx = x.div_euclid(16);
        let cy = y.div_euclid(40);
        let cz = z.div_euclid(16);
        let middle = cy * 40 + 20;
        let spread = self.s.spread.sample_value(ctx, cx, cy, cz) as f64 * (10.0f32 as f64);
        let quantized = ((spread / 3.0).floor() as i32) * 3;
        lowest.min(middle + quantized)
    }

    fn compute_fluid_type(
        &mut self,
        ctx: &mut SamplerContext,
        x: i32,
        y: i32,
        z: i32,
        global: FluidStatus,
        level: i32,
    ) -> u16 {
        let mut fluid = global.fluid;
        if level <= -10 && level != way_below_min_y() && global.fluid != self.blocks.lava {
            let cx = x.div_euclid(64);
            let cy = y.div_euclid(40);
            let cz = z.div_euclid(64);
            let lava = self.s.lava.sample_value(ctx, cx, cy, cz) as f64;
            if lava.abs() > 0.3 {
                fluid = self.blocks.lava;
            }
        }
        fluid
    }
}

fn inverse_lerp(v: f64, min: f64, max: f64) -> f64 {
    (v - min) / (max - min)
}
fn lerp(a: f64, p0: f64, p1: f64) -> f64 {
    p0 + a * (p1 - p0)
}
fn clamped_lerp(f: f64, min: f64, max: f64) -> f64 {
    if f < 0.0 {
        min
    } else if f > 1.0 {
        max
    } else {
        lerp(f, min, max)
    }
}
fn clamped_map(v: f64, a: f64, b: f64, c: f64, d: f64) -> f64 {
    clamped_lerp(inverse_lerp(v, a, b), c, d)
}
fn map(v: f64, a: f64, b: f64, c: f64, d: f64) -> f64 {
    lerp(inverse_lerp(v, a, b), c, d)
}

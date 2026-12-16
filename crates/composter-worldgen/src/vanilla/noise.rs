//! Gradient noise as implemented by Java Edition 26.3: single precision Perlin noise,
//! the "smeared" variant used by the old blended terrain noise, noise stacks and
//! `NormalNoise`. Arithmetic is `f32` wherever the Java source uses `float`.

use super::random::{AnyFactory, AnyRandom, RandomSource};

const GRADIENT: [(i32, i32, i32); 16] = [
    (1, 1, 0),
    (-1, 1, 0),
    (1, -1, 0),
    (-1, -1, 0),
    (1, 0, 1),
    (-1, 0, 1),
    (1, 0, -1),
    (-1, 0, -1),
    (0, 1, 1),
    (0, -1, 1),
    (0, 1, -1),
    (0, -1, -1),
    (1, 1, 0),
    (0, -1, 1),
    (-1, 1, 0),
    (0, -1, -1),
];

const HALF_ROUND_OFF: f64 = 16777215.999999998; // Math.nextDown(1.6777216E7)

#[inline]
pub fn wrap(x: f64) -> f64 {
    if (-HALF_ROUND_OFF..HALF_ROUND_OFF).contains(&x) {
        x
    } else {
        x - (x / 3.3554432E7 + 0.5).floor() * 3.3554432E7
    }
}

#[inline]
pub fn smoothstep(x: f32) -> f32 {
    x * x * x * (x * (x * 6.0 - 15.0) + 10.0)
}

#[inline]
pub fn lerp(a: f32, p0: f32, p1: f32) -> f32 {
    p0 + a * (p1 - p0)
}

#[inline]
pub fn lerp2(a1: f32, a2: f32, x00: f32, x10: f32, x01: f32, x11: f32) -> f32 {
    lerp(a2, lerp(a1, x00, x10), lerp(a1, x01, x11))
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub fn lerp3(
    a1: f32,
    a2: f32,
    a3: f32,
    x000: f32,
    x100: f32,
    x010: f32,
    x110: f32,
    x001: f32,
    x101: f32,
    x011: f32,
    x111: f32,
) -> f32 {
    lerp(
        a3,
        lerp2(a1, a2, x000, x100, x010, x110),
        lerp2(a1, a2, x001, x101, x011, x111),
    )
}

#[inline]
fn floor_i(x: f64) -> i32 {
    x.floor() as i32
}

/// `PerlinNoise` (and the base of `SmearedPerlinNoise`).
#[derive(Clone, Debug)]
pub struct Perlin {
    perms: [u8; 256],
    ox: f64,
    oy: f64,
    oz: f64,
}

impl Perlin {
    pub fn new(random: &mut impl RandomSource) -> Self {
        let ox = random.next_double() * 256.0;
        let oy = random.next_double() * 256.0;
        let oz = random.next_double() * 256.0;
        let mut perms = [0u8; 256];
        for (i, p) in perms.iter_mut().enumerate() {
            *p = i as u8;
        }
        for i in 0..256usize {
            let offset = random.next_int_bound(256 - i as i32) as usize;
            perms.swap(i, offset + i);
        }
        Self { perms, ox, oy, oz }
    }

    #[inline]
    fn permute(&self, x: i32) -> i32 {
        self.perms[(x & 0xFF) as usize] as i32
    }

    #[inline]
    fn grad(&self, x: i32) -> (i32, i32, i32) {
        GRADIENT[(self.permute(x) & 15) as usize]
    }

    /// `PerlinNoise.get(x, y, z)`; `volume_style` selects the evaluation order used by
    /// `addToVolume` (the y gradient term is added last), which differs from the point
    /// path in the last float bit.
    pub fn get(&self, x: f64, y: f64, z: f64, volume_style: bool) -> f32 {
        let x = wrap(x) + self.ox;
        let y = wrap(y) + self.oy;
        let z = wrap(z) + self.oz;
        let fx = floor_i(x);
        let fy = floor_i(y);
        let fz = floor_i(z);
        let rx = (x - fx as f64) as f32;
        let ry = (y - fy as f64) as f32;
        let rz = (z - fz as f64) as f32;
        self.sample(fx, fy, fz, rx, ry, rz, ry, volume_style)
    }

    #[allow(clippy::too_many_arguments)]
    fn sample(
        &self,
        x: i32,
        y: i32,
        z: i32,
        rx: f32,
        ry: f32,
        rz: f32,
        original_ry: f32,
        volume_style: bool,
    ) -> f32 {
        let x0 = self.permute(x);
        let x1 = self.permute(x + 1);
        let xy00 = self.permute(x0 + y);
        let xy01 = self.permute(x0 + y + 1);
        let xy10 = self.permute(x1 + y);
        let xy11 = self.permute(x1 + y + 1);
        let g000 = self.grad(xy00 + z);
        let g100 = self.grad(xy10 + z);
        let g010 = self.grad(xy01 + z);
        let g110 = self.grad(xy11 + z);
        let g001 = self.grad(xy00 + z + 1);
        let g101 = self.grad(xy10 + z + 1);
        let g011 = self.grad(xy01 + z + 1);
        let g111 = self.grad(xy11 + z + 1);
        let (d000, d100, d010, d110, d001, d101, d011, d111);
        if volume_style {
            let xz = |g: (i32, i32, i32), x: f32, z: f32| g.0 as f32 * x + g.2 as f32 * z;
            d000 = xz(g000, rx, rz) + g000.1 as f32 * ry;
            d100 = xz(g100, rx - 1.0, rz) + g100.1 as f32 * ry;
            d010 = xz(g010, rx, rz) + g010.1 as f32 * (ry - 1.0);
            d110 = xz(g110, rx - 1.0, rz) + g110.1 as f32 * (ry - 1.0);
            d001 = xz(g001, rx, rz - 1.0) + g001.1 as f32 * ry;
            d101 = xz(g101, rx - 1.0, rz - 1.0) + g101.1 as f32 * ry;
            d011 = xz(g011, rx, rz - 1.0) + g011.1 as f32 * (ry - 1.0);
            d111 = xz(g111, rx - 1.0, rz - 1.0) + g111.1 as f32 * (ry - 1.0);
        } else {
            let dot = |g: (i32, i32, i32), x: f32, y: f32, z: f32| {
                g.0 as f32 * x + g.1 as f32 * y + g.2 as f32 * z
            };
            d000 = dot(g000, rx, ry, rz);
            d100 = dot(g100, rx - 1.0, ry, rz);
            d010 = dot(g010, rx, ry - 1.0, rz);
            d110 = dot(g110, rx - 1.0, ry - 1.0, rz);
            d001 = dot(g001, rx, ry, rz - 1.0);
            d101 = dot(g101, rx - 1.0, ry, rz - 1.0);
            d011 = dot(g011, rx, ry - 1.0, rz - 1.0);
            d111 = dot(g111, rx - 1.0, ry - 1.0, rz - 1.0);
        }
        lerp3(
            smoothstep(rx),
            smoothstep(original_ry),
            smoothstep(rz),
            d000,
            d100,
            d010,
            d110,
            d001,
            d101,
            d011,
            d111,
        )
    }

    /// `SmearedPerlinNoise.get`.
    pub fn get_smeared(&self, fudge_y_scale: f64, ux: f64, uy: f64, uz: f64, volume_style: bool) -> f32 {
        let x = wrap(ux) + self.ox;
        let y = wrap(uy) + self.oy;
        let z = wrap(uz) + self.oz;
        let fx = floor_i(x);
        let fy = floor_i(y);
        let fz = floor_i(z);
        let rx = (x - fx as f64) as f32;
        let rel_y = y - fy as f64;
        let rz = (z - fz as f64) as f32;
        let fudge_limit = if uy >= 0.0 && uy < rel_y { uy } else { rel_y };
        let fudge = ((fudge_limit / fudge_y_scale + 1.0E-7f32 as f64).floor() as i32) as f64
            * fudge_y_scale;
        let fudged = (rel_y - fudge) as f32;
        self.sample(fx, fy, fz, rx, fudged, rz, rel_y as f32, volume_style)
    }
}

/// One octave of a [`NoiseStack`].
#[derive(Clone, Debug)]
pub enum Octave {
    Perlin(Perlin),
    /// Smeared Perlin with its `fudgeYScale`.
    Smeared(Perlin, f64),
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub octave: Octave,
    pub frequency: f64,
    pub amplitude: f32,
}

/// `NoiseStack`: a weighted sum of octaves.
#[derive(Clone, Debug, Default)]
pub struct NoiseStack {
    pub layers: Vec<Layer>,
}

impl NoiseStack {
    /// `NoiseStack.get(x, y, z)` (point path).
    pub fn get(&self, x: f64, y: f64, z: f64) -> f32 {
        let mut value = 0.0f32;
        for l in &self.layers {
            let f = l.frequency;
            let v = match &l.octave {
                Octave::Perlin(p) => p.get(x * f, y * f, z * f, false),
                Octave::Smeared(p, s) => p.get_smeared(*s, x * f, y * f, z * f, false),
            };
            value += l.amplitude * v;
        }
        value
    }

    /// The value `addToVolume` writes for block `(bx, by, bz)` of a volume.
    pub fn get_volume(
        &self,
        bx: i32,
        by: i32,
        bz: i32,
        xz_scale: f64,
        y_scale: f64,
        outer_amp: f32,
    ) -> f32 {
        let mut value = 0.0f32;
        for l in &self.layers {
            let xz = xz_scale * l.frequency;
            let ys = y_scale * l.frequency;
            let x = bx as f64 * xz;
            let y = by as f64 * ys;
            let z = bz as f64 * xz;
            let amp = outer_amp * l.amplitude;
            let v = match &l.octave {
                Octave::Perlin(p) => p.get(x, y, z, true),
                Octave::Smeared(p, s) => p.get_smeared(*s, x, y, z, true),
            };
            value += amp * v;
        }
        value
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Normalization {
    Disabled,
    Enabled,
    Legacy,
}

/// `NormalNoise.Parameters`.
#[derive(Clone, Debug)]
pub struct NoiseParams {
    pub base_amplitude: f64,
    pub base_octave: i32,
    pub octave_count: usize,
    pub normalize: Normalization,
    pub amplitude_modifiers: Vec<f64>,
}

const STD_DEV: f64 = 0.2702247831245211;
const INPUT_FACTOR: f64 = 1.0181268882175227;

struct OctaveInfo {
    index: i32,
    frequency: f64,
    amplitude: f64,
}

fn modifier(mods: &[f64], i: usize) -> f64 {
    if mods.is_empty() { 1.0 } else { mods[i] }
}

fn build_octaves(
    base_octave: i32,
    base_amplitude: f64,
    count: usize,
    normalize: bool,
    mods: &[f64],
) -> Vec<OctaveInfo> {
    let mut frequency = 2.0f64.powi(base_octave);
    let mut amplitude = base_amplitude;
    if normalize {
        amplitude *= 0.5f64.powi(-(count as i32 - 1)) / (0.5f64.powi(-(count as i32)) - 1.0);
    }
    let mut out = Vec::new();
    for i in 0..count {
        let m = modifier(mods, i);
        if m != 0.0 {
            out.push(OctaveInfo {
                index: base_octave + i as i32,
                frequency,
                amplitude: amplitude * m,
            });
        }
        frequency *= 2.0;
        amplitude *= 0.5;
    }
    out
}

fn normalization_factor(target_amplitude: f64, octaves: &[OctaveInfo]) -> f64 {
    let mut variance = 0.0;
    for o in octaves {
        let d = STD_DEV * o.amplitude.abs();
        variance += d * d;
    }
    let input_dev = variance.sqrt();
    if input_dev == 0.0 {
        return 0.0;
    }
    let input_sum_dev = input_dev * 2.0f64.sqrt();
    let target_dev = target_amplitude * 0.3333333333333333;
    target_dev / input_sum_dev
}

fn parity_normalization_factor(base_amplitude: f64, count: usize, mods: &[f64]) -> f64 {
    let mut min_o = i32::MAX;
    let mut max_o = i32::MIN;
    for i in 0..count {
        if modifier(mods, i) != 0.0 {
            min_o = min_o.min(i as i32);
            max_o = max_o.max(i as i32);
        }
    }
    let span = max_o - min_o;
    let expected = 0.1 * (1.0 + 1.0 / (span + 1) as f64);
    base_amplitude * 0.5 * 0.3333333333333333 / expected
}

/// `NormalNoise`: parameters plus the derived normalisation.
#[derive(Clone, Debug)]
pub struct NormalNoise {
    octaves: Vec<(i32, f64, f64)>,
    normalization: f64,
}

impl NormalNoise {
    pub fn new(p: &NoiseParams) -> Self {
        let octaves = build_octaves(
            p.base_octave,
            p.base_amplitude,
            p.octave_count,
            p.normalize != Normalization::Disabled,
            &p.amplitude_modifiers,
        );
        let mut target: f64 = octaves.iter().map(|o| o.amplitude.abs()).sum();
        let mut factor = normalization_factor(target, &octaves);
        if p.normalize == Normalization::Legacy && factor != 0.0 {
            let parity =
                parity_normalization_factor(p.base_amplitude, p.octave_count, &p.amplitude_modifiers);
            target *= parity / factor;
            factor = parity;
        }
        let _ = target;
        Self {
            octaves: octaves
                .into_iter()
                .map(|o| (o.index, o.frequency, o.amplitude))
                .collect(),
            normalization: factor,
        }
    }

    /// `NormalNoise.create(random)`.
    pub fn create(&self, random: &mut AnyRandom) -> NoiseStack {
        let first: AnyFactory = random.fork_positional();
        let second: AnyFactory = random.fork_positional();
        let mut stack = NoiseStack::default();
        for &(index, frequency, amplitude) in &self.octaves {
            let seed = format!("octave_{index}");
            let a = Perlin::new(&mut first.from_hash_of(&seed));
            let b = Perlin::new(&mut second.from_hash_of(&seed));
            let value_factor = (self.normalization * amplitude) as f32;
            stack.layers.push(Layer {
                octave: Octave::Perlin(a),
                frequency,
                amplitude: value_factor,
            });
            stack.layers.push(Layer {
                octave: Octave::Perlin(b),
                frequency: frequency * INPUT_FACTOR,
                amplitude: value_factor,
            });
        }
        stack
    }

    /// `createForLegacyNetherBiome`: builds the stack from a plain legacy random.
    pub fn create_legacy_nether(&self, p: &NoiseParams, random: &mut impl RandomSource) -> NoiseStack {
        let mods: Vec<f64> = if p.amplitude_modifiers.is_empty() {
            vec![1.0; p.octave_count]
        } else {
            p.amplitude_modifiers.clone()
        };
        let first = legacy_fbm(random, p.base_octave, &mods);
        let second = legacy_fbm(random, p.base_octave, &mods);
        let value_factor = (self.normalization * p.base_amplitude) as f32;
        let mut stack = NoiseStack::default();
        for l in first.layers {
            stack.layers.push(Layer {
                octave: l.octave,
                frequency: l.frequency,
                amplitude: l.amplitude * value_factor,
            });
        }
        for l in second.layers {
            stack.layers.push(Layer {
                octave: l.octave,
                frequency: l.frequency * INPUT_FACTOR,
                amplitude: l.amplitude * value_factor,
            });
        }
        stack
    }
}

fn legacy_fbm(random: &mut impl RandomSource, first_octave: i32, amps: &[f64]) -> NoiseStack {
    let octaves = amps.len();
    let zero = (-first_octave) as isize;
    let mut levels: Vec<Option<Perlin>> = (0..octaves).map(|_| None).collect();
    let zero_octave = Perlin::new(random);
    if zero >= 0 && (zero as usize) < octaves && amps[zero as usize] != 0.0 {
        levels[zero as usize] = Some(zero_octave);
    }
    let mut i = zero - 1;
    while i >= 0 {
        if (i as usize) < octaves {
            if amps[i as usize] != 0.0 {
                levels[i as usize] = Some(Perlin::new(random));
            } else {
                random.consume_count(262);
            }
        } else {
            random.consume_count(262);
        }
        i -= 1;
    }
    let mut factor = 2.0f64.powi(-(zero as i32));
    let mut value_factor = 2.0f64.powi(octaves as i32 - 1) / (2.0f64.powi(octaves as i32) - 1.0);
    let mut stack = NoiseStack::default();
    for (i, level) in levels.into_iter().enumerate() {
        if let Some(p) = level {
            stack.layers.push(Layer {
                octave: Octave::Perlin(p),
                frequency: factor,
                amplitude: (value_factor * amps[i]) as f32,
            });
        }
        factor *= 2.0;
        value_factor /= 2.0;
    }
    stack
}

/// `BlendedNoise.createFbm`.
pub fn blended_fbm(
    random: &mut impl RandomSource,
    first_octave: i32,
    smear_scale_y: f64,
    mut value_factor: f64,
) -> NoiseStack {
    let octaves = -first_octave + 1;
    let mut factor = 1.0f64;
    value_factor /= 2.0f64.powi(octaves) - 1.0;
    let mut stack = NoiseStack::default();
    for _ in (0..octaves).rev() {
        let p = Perlin::new(random);
        stack.layers.push(Layer {
            octave: Octave::Smeared(p, smear_scale_y * factor),
            frequency: factor,
            amplitude: value_factor as f32,
        });
        factor /= 2.0;
        value_factor *= 2.0;
    }
    stack
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vanilla::random::Xoroshiro;

    #[test]
    fn perlin_is_deterministic_and_bounded() {
        let mut r = Xoroshiro::new(12345);
        let p = Perlin::new(&mut r);
        let a = p.get(10.3, 4.2, -7.7, false);
        let b = p.get(10.3, 4.2, -7.7, true);
        assert!((a - b).abs() < 1e-5);
        assert!(a.abs() <= 1.2);
    }
}

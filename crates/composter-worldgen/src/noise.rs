//! Deterministic hashing, PRNG and gradient noise. Everything here is a pure function
//! of the seed, so generation is reproducible on every platform.

/// SplitMix64 step: also used as a strong 64-bit mixer.
pub(crate) fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Hash of a seed and up to four integers.
pub(crate) fn hash(seed: u64, a: i64, b: i64, c: i64, d: i64) -> u64 {
    let mut h = mix64(seed ^ 0xA076_1D64_78BD_642F);
    for v in [a, b, c, d] {
        h = mix64(h ^ (v as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    }
    h
}

/// Hash mapped to `[0, 1)`.
pub(crate) fn unit(h: u64) -> f64 {
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// Small sequential PRNG (SplitMix64).
#[derive(Clone)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    pub(crate) fn f64(&mut self) -> f64 {
        unit(self.next_u64())
    }

    /// Uniform in `0..n` (`n > 0`).
    pub(crate) fn below(&mut self, n: u32) -> u32 {
        (((self.next_u64() >> 32) * u64::from(n)) >> 32) as u32
    }

    /// Uniform in `lo..=hi`.
    pub(crate) fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + self.below((hi - lo + 1) as u32) as i32
    }
}

fn fade(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// One octave of gradient (Perlin) noise with its own shuffled permutation table.
#[derive(Clone)]
pub(crate) struct Perlin {
    perm: [u8; 512],
    off: [f64; 3],
}

const GRAD3: [[f64; 3]; 12] = [
    [1.0, 1.0, 0.0],
    [-1.0, 1.0, 0.0],
    [1.0, -1.0, 0.0],
    [-1.0, -1.0, 0.0],
    [1.0, 0.0, 1.0],
    [-1.0, 0.0, 1.0],
    [1.0, 0.0, -1.0],
    [-1.0, 0.0, -1.0],
    [0.0, 1.0, 1.0],
    [0.0, -1.0, 1.0],
    [0.0, 1.0, -1.0],
    [0.0, -1.0, -1.0],
];

impl Perlin {
    fn new(rng: &mut Rng) -> Self {
        let mut p: [u8; 256] = std::array::from_fn(|i| i as u8);
        for i in (1..256).rev() {
            let j = rng.below(i as u32 + 1) as usize;
            p.swap(i, j);
        }
        let perm = std::array::from_fn(|i| p[i & 255]);
        let off = [rng.f64() * 256.0, rng.f64() * 256.0, rng.f64() * 256.0];
        Self { perm, off }
    }

    fn p(&self, i: i32) -> usize {
        usize::from(self.perm[(i & 255) as usize])
    }

    /// 2D noise in roughly `[-1, 1]`.
    pub(crate) fn noise2(&self, x: f64, z: f64) -> f64 {
        let (x, z) = (x + self.off[0], z + self.off[2]);
        let (xf, zf) = (x.floor(), z.floor());
        let (xi, zi) = (xf as i32, zf as i32);
        let (fx, fz) = (x - xf, z - zf);
        let grad = |h: usize, dx: f64, dz: f64| -> f64 {
            match h & 7 {
                0 => dx + dz,
                1 => -dx + dz,
                2 => dx - dz,
                3 => -dx - dz,
                4 => dx * 1.414,
                5 => -dx * 1.414,
                6 => dz * 1.414,
                _ => -dz * 1.414,
            }
        };
        let h = |ix: i32, iz: i32| self.p(self.p(ix) as i32 + iz);
        let n00 = grad(h(xi, zi), fx, fz);
        let n10 = grad(h(xi + 1, zi), fx - 1.0, fz);
        let n01 = grad(h(xi, zi + 1), fx, fz - 1.0);
        let n11 = grad(h(xi + 1, zi + 1), fx - 1.0, fz - 1.0);
        let (u, v) = (fade(fx), fade(fz));
        lerp(lerp(n00, n10, u), lerp(n01, n11, u), v) * 0.7
    }

    /// 3D noise in roughly `[-1, 1]`.
    pub(crate) fn noise3(&self, x: f64, y: f64, z: f64) -> f64 {
        let (x, y, z) = (x + self.off[0], y + self.off[1], z + self.off[2]);
        let (xf, yf, zf) = (x.floor(), y.floor(), z.floor());
        let (xi, yi, zi) = (xf as i32, yf as i32, zf as i32);
        let (fx, fy, fz) = (x - xf, y - yf, z - zf);
        let corner = |dx: i32, dy: i32, dz: i32| -> f64 {
            let h = self.p(self.p(self.p(xi + dx) as i32 + yi + dy) as i32 + zi + dz);
            let g = GRAD3[h % 12];
            g[0] * (fx - f64::from(dx)) + g[1] * (fy - f64::from(dy)) + g[2] * (fz - f64::from(dz))
        };
        let (u, v, w) = (fade(fx), fade(fy), fade(fz));
        let x00 = lerp(corner(0, 0, 0), corner(1, 0, 0), u);
        let x10 = lerp(corner(0, 1, 0), corner(1, 1, 0), u);
        let x01 = lerp(corner(0, 0, 1), corner(1, 0, 1), u);
        let x11 = lerp(corner(0, 1, 1), corner(1, 1, 1), u);
        lerp(lerp(x00, x10, v), lerp(x01, x11, v), w) * 0.9
    }
}

/// Fractal noise: a stack of independent octaves, normalised to about `[-1, 1]`.
#[derive(Clone)]
pub(crate) struct Fbm {
    octaves: Vec<Perlin>,
    /// Per-octave rotation (cos, sin) that hides the lattice axes.
    rot: Vec<(f64, f64)>,
    norm: f64,
}

impl Fbm {
    pub(crate) fn new(seed: u64, salt: u64, octaves: usize) -> Self {
        let mut rng = Rng::new(mix64(seed ^ salt.wrapping_mul(0xD6E8_FEB8_6659_FD93)));
        let mut total = 0.0;
        let mut amp = 1.0;
        for _ in 0..octaves {
            total += amp;
            amp *= 0.5;
        }
        let octs: Vec<Perlin> = (0..octaves).map(|_| Perlin::new(&mut rng)).collect();
        let rot = (0..octaves)
            .map(|_| {
                let a = rng.f64() * std::f64::consts::TAU;
                (a.cos(), a.sin())
            })
            .collect();
        Self {
            octaves: octs,
            rot,
            norm: 1.0 / total,
        }
    }

    /// Normalised 2D fractal noise at (`x`, `z`) in noise space (callers scale).
    pub(crate) fn get2(&self, x: f64, z: f64) -> f64 {
        let mut sum = 0.0;
        let (mut f, mut a) = (1.0, 1.0);
        for (o, &(c, s)) in self.octaves.iter().zip(&self.rot) {
            sum += a * o.noise2((x * c - z * s) * f, (x * s + z * c) * f);
            f *= 2.0;
            a *= 0.5;
        }
        (sum * self.norm * 1.9).clamp(-1.0, 1.0)
    }

    /// Normalised 3D fractal noise.
    pub(crate) fn get3(&self, x: f64, y: f64, z: f64) -> f64 {
        let mut sum = 0.0;
        let (mut f, mut a) = (1.0, 1.0);
        for (o, &(c, s)) in self.octaves.iter().zip(&self.rot) {
            sum += a * o.noise3((x * c - z * s) * f, y * f, (x * s + z * c) * f);
            f *= 2.0;
            a *= 0.5;
        }
        (sum * self.norm * 1.6).clamp(-1.0, 1.0)
    }
}

pub(crate) fn smoothstep(lo: f64, hi: f64, v: f64) -> f64 {
    let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_deterministic_and_bounded() {
        let a = Fbm::new(7, 1, 4);
        let b = Fbm::new(7, 1, 4);
        let c = Fbm::new(8, 1, 4);
        let mut differs = false;
        let (mut min, mut max) = (f64::MAX, f64::MIN);
        for i in 0..2000 {
            let (x, z) = (f64::from(i) * 0.137, f64::from(i % 97) * 0.311);
            assert_eq!(a.get2(x, z), b.get2(x, z));
            assert_eq!(a.get3(x, 3.0, z), b.get3(x, 3.0, z));
            differs |= a.get2(x, z) != c.get2(x, z);
            min = min.min(a.get2(x, z));
            max = max.max(a.get2(x, z));
        }
        assert!(differs);
        assert!(min < -0.2 && max > 0.2, "{min} {max}");
    }

    #[test]
    fn noise_is_continuous() {
        let a = Fbm::new(3, 2, 3);
        for i in 0..500 {
            let x = f64::from(i) * 0.31;
            assert!((a.get2(x, 1.0) - a.get2(x + 0.001, 1.0)).abs() < 0.01);
            assert!((a.get3(x, 2.0, 1.0) - a.get3(x, 2.0 + 0.001, 1.0)).abs() < 0.01);
        }
    }
}

//! Vanilla random sources: Xoroshiro128++ and the legacy Java LCG, positional factories,
//! seed mixing (`RandomSupport`) and `WorldgenRandom` seeding helpers.

pub const GOLDEN_RATIO_64: i64 = -7046029254386353131;
pub const SILVER_RATIO_64: i64 = 7640891576956012809;

/// Stafford variant 13 mixer.
pub fn mix_stafford13(mut z: i64) -> i64 {
    z = (z ^ ((z as u64) >> 30) as i64).wrapping_mul(-4658895280553007687);
    z = (z ^ ((z as u64) >> 27) as i64).wrapping_mul(-7723592293110705685);
    z ^ ((z as u64) >> 31) as i64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seed128 {
    pub lo: i64,
    pub hi: i64,
}

impl Seed128 {
    pub fn xor(self, lo: i64, hi: i64) -> Seed128 {
        Seed128 {
            lo: self.lo ^ lo,
            hi: self.hi ^ hi,
        }
    }
    pub fn mixed(self) -> Seed128 {
        Seed128 {
            lo: mix_stafford13(self.lo),
            hi: mix_stafford13(self.hi),
        }
    }
}

pub fn upgrade_seed_to_128bit_unmixed(legacy: i64) -> Seed128 {
    let lo = legacy ^ SILVER_RATIO_64;
    Seed128 {
        lo,
        hi: lo.wrapping_add(GOLDEN_RATIO_64),
    }
}

pub fn upgrade_seed_to_128bit(legacy: i64) -> Seed128 {
    upgrade_seed_to_128bit_unmixed(legacy).mixed()
}

/// MD5 of the UTF-8 string, split into two big-endian longs.
pub fn seed_from_hash_of(input: &str) -> Seed128 {
    let d = md5(input.as_bytes());
    let lo = i64::from_be_bytes(d[0..8].try_into().unwrap());
    let hi = i64::from_be_bytes(d[8..16].try_into().unwrap());
    Seed128 { lo, hi }
}

/// Minimal MD5 (RFC 1321); only used for hashing short resource names.
pub fn md5(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32)
        .collect();
    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    for chunk in msg.chunks(64) {
        let m: Vec<u32> = chunk
            .chunks(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (mut f, g);
            match i / 16 {
                0 => {
                    f = (b & c) | (!b & d);
                    g = i;
                }
                1 => {
                    f = (d & b) | (!d & c);
                    g = (5 * i + 1) % 16;
                }
                2 => {
                    f = b ^ c ^ d;
                    g = (3 * i + 5) % 16;
                }
                _ => {
                    f = c ^ (b | !d);
                    g = (7 * i) % 16;
                }
            }
            f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

/// `Mth.getSeed(x, y, z)`.
pub fn mth_get_seed(x: i32, y: i32, z: i32) -> i64 {
    let mut seed =
        (x.wrapping_mul(3129871) as i64) ^ (z as i64).wrapping_mul(116129781) ^ (y as i64);
    seed = seed
        .wrapping_mul(seed)
        .wrapping_mul(42317861)
        .wrapping_add(seed.wrapping_mul(11));
    seed >> 16
}

/// Java's `String.hashCode` (UTF-16 code units).
pub fn java_string_hash(s: &str) -> i32 {
    let mut h: i32 = 0;
    for u in s.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(u as i32);
    }
    h
}

const FLOAT_UNIT: f32 = 5.9604645E-8;
const DOUBLE_UNIT: f64 = 1.1102230246251565E-16;

/// The subset of `net.minecraft.util.RandomSource` used by world generation.
pub trait RandomSource {
    fn set_seed(&mut self, seed: i64);
    fn next_int(&mut self) -> i32;
    fn next_int_bound(&mut self, bound: i32) -> i32;
    fn next_long(&mut self) -> i64;
    fn next_boolean(&mut self) -> bool;
    fn next_float(&mut self) -> f32;
    fn next_double(&mut self) -> f64;
    fn next_gaussian(&mut self) -> f64;
    fn consume_count(&mut self, n: i32) {
        for _ in 0..n {
            self.next_int();
        }
    }
    fn next_int_between_inclusive(&mut self, min: i32, max: i32) -> i32 {
        self.next_int_bound(max - min + 1) + min
    }
    fn next_int_range(&mut self, origin: i32, bound: i32) -> i32 {
        origin + self.next_int_bound(bound - origin)
    }
    fn triangle(&mut self, mean: f64, spread: f64) -> f64 {
        let a = self.next_double();
        let b = self.next_double();
        mean + spread * (a - b)
    }
}

#[derive(Clone, Debug, Default)]
struct Gaussian {
    next: f64,
    have: bool,
}

fn marsaglia<R: RandomSource + ?Sized>(rng: &mut R, state: &mut Gaussian) -> f64 {
    if state.have {
        state.have = false;
        return state.next;
    }
    let (mut x, mut y, mut r);
    loop {
        x = 2.0 * rng.next_double() - 1.0;
        y = 2.0 * rng.next_double() - 1.0;
        r = x * x + y * y;
        if !(r >= 1.0 || r == 0.0) {
            break;
        }
    }
    let m = (-2.0 * r.ln() / r).sqrt();
    state.next = y * m;
    state.have = true;
    x * m
}

// ---------------------------------------------------------------- Xoroshiro

#[derive(Clone, Debug)]
pub struct Xoroshiro {
    lo: i64,
    hi: i64,
    gauss: Gaussian,
}

impl Xoroshiro {
    pub fn new(seed: i64) -> Self {
        Self::from_seed128(upgrade_seed_to_128bit(seed))
    }
    pub fn from_seed128(s: Seed128) -> Self {
        Self::from_halves(s.lo, s.hi)
    }
    pub fn from_halves(lo: i64, hi: i64) -> Self {
        let (lo, hi) = if (lo | hi) == 0 {
            (GOLDEN_RATIO_64, SILVER_RATIO_64)
        } else {
            (lo, hi)
        };
        Self {
            lo,
            hi,
            gauss: Gaussian::default(),
        }
    }
    /// The raw generator state `(lo, hi)` (diagnostics).
    pub fn halves(&self) -> (i64, i64) {
        (self.lo, self.hi)
    }
    #[inline]
    fn step(&mut self) -> i64 {
        let s0 = self.lo;
        let mut s1 = self.hi;
        let result = s0.wrapping_add(s1).rotate_left(17).wrapping_add(s0);
        s1 ^= s0;
        self.lo = s0.rotate_left(49) ^ s1 ^ (s1 << 21);
        self.hi = s1.rotate_left(28);
        result
    }
    fn next_bits(&mut self, bits: u32) -> i64 {
        ((self.step() as u64) >> (64 - bits)) as i64
    }
    pub fn fork(&mut self) -> Xoroshiro {
        let lo = self.step();
        let hi = self.step();
        Xoroshiro::from_halves(lo, hi)
    }
    pub fn fork_positional(&mut self) -> XoroshiroFactory {
        let lo = self.step();
        let hi = self.step();
        XoroshiroFactory { lo, hi }
    }
}

impl RandomSource for Xoroshiro {
    fn set_seed(&mut self, seed: i64) {
        *self = Xoroshiro::new(seed);
    }
    fn next_int(&mut self) -> i32 {
        self.step() as i32
    }
    fn next_int_bound(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "Bound must be positive");
        let bound_u = bound as u32 as u64;
        let mut bits = self.next_int() as u32 as u64;
        let mut mult = bits * bound_u;
        let mut frac = mult & 0xFFFF_FFFF;
        if frac < bound_u {
            let threshold = ((!(bound as u32)).wrapping_add(1) % (bound as u32)) as u64;
            while frac < threshold {
                bits = self.next_int() as u32 as u64;
                mult = bits * bound_u;
                frac = mult & 0xFFFF_FFFF;
            }
        }
        (mult >> 32) as i32
    }
    fn next_long(&mut self) -> i64 {
        self.step()
    }
    fn next_boolean(&mut self) -> bool {
        self.step() & 1 != 0
    }
    fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 * FLOAT_UNIT
    }
    fn next_double(&mut self) -> f64 {
        self.next_bits(53) as f64 * DOUBLE_UNIT
    }
    fn next_gaussian(&mut self) -> f64 {
        let mut g = std::mem::take(&mut self.gauss);
        let v = marsaglia(self, &mut g);
        self.gauss = g;
        v
    }
    fn consume_count(&mut self, n: i32) {
        for _ in 0..n {
            self.step();
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct XoroshiroFactory {
    pub lo: i64,
    pub hi: i64,
}

impl XoroshiroFactory {
    pub fn at(&self, x: i32, y: i32, z: i32) -> Xoroshiro {
        Xoroshiro::from_halves(mth_get_seed(x, y, z) ^ self.lo, self.hi)
    }
    pub fn from_hash_of(&self, name: &str) -> Xoroshiro {
        Xoroshiro::from_seed128(seed_from_hash_of(name).xor(self.lo, self.hi))
    }
    pub fn from_seed(&self, seed: i64) -> Xoroshiro {
        Xoroshiro::from_halves(seed ^ self.lo, seed ^ self.hi)
    }
}

// ------------------------------------------------------------------- Legacy

#[derive(Clone, Debug)]
pub struct LegacyRandom {
    seed: i64,
    gauss: Gaussian,
}

const MASK48: i64 = (1 << 48) - 1;

impl LegacyRandom {
    pub fn new(seed: i64) -> Self {
        Self {
            seed: (seed ^ 25214903917) & MASK48,
            gauss: Gaussian::default(),
        }
    }
    #[inline]
    pub fn next(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(25214903917).wrapping_add(11) & MASK48;
        (self.seed >> (48 - bits)) as i32
    }
    pub fn fork_positional(&mut self) -> LegacyFactory {
        LegacyFactory {
            seed: self.next_long(),
        }
    }
}

impl RandomSource for LegacyRandom {
    fn set_seed(&mut self, seed: i64) {
        self.seed = (seed ^ 25214903917) & MASK48;
        self.gauss = Gaussian::default();
    }
    fn next_int(&mut self) -> i32 {
        self.next(32)
    }
    fn next_int_bound(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "Bound must be positive");
        if bound & (bound - 1) == 0 {
            return ((bound as i64).wrapping_mul(self.next(31) as i64) >> 31) as i32;
        }
        loop {
            let sample = self.next(31);
            let modulo = sample % bound;
            if sample.wrapping_sub(modulo).wrapping_add(bound - 1) >= 0 {
                return modulo;
            }
        }
    }
    fn next_long(&mut self) -> i64 {
        let upper = self.next(32) as i64;
        let lower = self.next(32) as i64;
        (upper << 32).wrapping_add(lower)
    }
    fn next_boolean(&mut self) -> bool {
        self.next(1) != 0
    }
    fn next_float(&mut self) -> f32 {
        self.next(24) as f32 * FLOAT_UNIT
    }
    fn next_double(&mut self) -> f64 {
        let upper = self.next(26) as i64;
        let lower = self.next(27) as i64;
        (((upper << 27) + lower) as f64) * DOUBLE_UNIT
    }
    fn next_gaussian(&mut self) -> f64 {
        let mut g = std::mem::take(&mut self.gauss);
        let v = marsaglia(self, &mut g);
        self.gauss = g;
        v
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LegacyFactory {
    pub seed: i64,
}

impl LegacyFactory {
    pub fn at(&self, x: i32, y: i32, z: i32) -> LegacyRandom {
        LegacyRandom::new(mth_get_seed(x, y, z) ^ self.seed)
    }
    pub fn from_hash_of(&self, name: &str) -> LegacyRandom {
        LegacyRandom::new(java_string_hash(name) as i64 ^ self.seed)
    }
    pub fn from_seed(&self, seed: i64) -> LegacyRandom {
        LegacyRandom::new(seed)
    }
}

// ---------------------------------------------------------------- Worldgen

/// `WorldgenRandom` over a legacy LCG (the algorithm used for decoration, carvers and
/// structure placement). Provides the vanilla seeding helpers.
#[derive(Clone, Debug)]
pub struct WorldgenRandom(pub LegacyRandom);

impl WorldgenRandom {
    pub fn new(seed: i64) -> Self {
        WorldgenRandom(LegacyRandom::new(seed))
    }
    pub fn set_decoration_seed(&mut self, seed: i64, chunk_x: i32, chunk_z: i32) -> i64 {
        self.set_seed(seed);
        let x_scale = self.next_long() | 1;
        let z_scale = self.next_long() | 1;
        let result =
            (chunk_x as i64).wrapping_mul(x_scale).wrapping_add((chunk_z as i64).wrapping_mul(z_scale)) ^ seed;
        self.set_seed(result);
        result
    }
    pub fn set_feature_seed(&mut self, seed: i64, index: i32, step: i32) {
        self.set_seed(seed.wrapping_add(index as i64).wrapping_add(10000 * step as i64));
    }
    pub fn set_large_feature_seed(&mut self, seed: i64, chunk_x: i32, chunk_z: i32) {
        self.set_seed(seed);
        let x_scale = self.next_long();
        let z_scale = self.next_long();
        let result = (chunk_x as i64).wrapping_mul(x_scale) ^ (chunk_z as i64).wrapping_mul(z_scale) ^ seed;
        self.set_seed(result);
    }
    pub fn set_large_feature_with_salt(&mut self, seed: i64, x: i32, z: i32, salt: i32) {
        let result = (x as i64)
            .wrapping_mul(341873128712)
            .wrapping_add((z as i64).wrapping_mul(132897987541))
            .wrapping_add(seed)
            .wrapping_add(salt as i64);
        self.set_seed(result);
    }
}

impl RandomSource for WorldgenRandom {
    fn set_seed(&mut self, seed: i64) {
        self.0.set_seed(seed)
    }
    fn next_int(&mut self) -> i32 {
        self.0.next_int()
    }
    fn next_int_bound(&mut self, b: i32) -> i32 {
        self.0.next_int_bound(b)
    }
    fn next_long(&mut self) -> i64 {
        self.0.next_long()
    }
    fn next_boolean(&mut self) -> bool {
        self.0.next_boolean()
    }
    fn next_float(&mut self) -> f32 {
        self.0.next_float()
    }
    fn next_double(&mut self) -> f64 {
        self.0.next_double()
    }
    fn next_gaussian(&mut self) -> f64 {
        self.0.next_gaussian()
    }
}

/// Either random algorithm behind one type (`WorldgenRandom.Algorithm`).
#[derive(Clone, Debug)]
pub enum AnyRandom {
    Xoroshiro(Xoroshiro),
    Legacy(LegacyRandom),
}

#[derive(Clone, Copy, Debug)]
pub enum AnyFactory {
    Xoroshiro(XoroshiroFactory),
    Legacy(LegacyFactory),
}

impl AnyRandom {
    pub fn new(legacy: bool, seed: i64) -> Self {
        if legacy {
            AnyRandom::Legacy(LegacyRandom::new(seed))
        } else {
            AnyRandom::Xoroshiro(Xoroshiro::new(seed))
        }
    }
    pub fn fork_positional(&mut self) -> AnyFactory {
        match self {
            AnyRandom::Xoroshiro(r) => AnyFactory::Xoroshiro(r.fork_positional()),
            AnyRandom::Legacy(r) => AnyFactory::Legacy(r.fork_positional()),
        }
    }
}

macro_rules! delegate {
    ($self:ident, $r:ident => $e:expr) => {
        match $self {
            AnyRandom::Xoroshiro($r) => $e,
            AnyRandom::Legacy($r) => $e,
        }
    };
}

impl RandomSource for AnyRandom {
    fn set_seed(&mut self, seed: i64) {
        delegate!(self, r => r.set_seed(seed))
    }
    fn next_int(&mut self) -> i32 {
        delegate!(self, r => r.next_int())
    }
    fn next_int_bound(&mut self, b: i32) -> i32 {
        delegate!(self, r => r.next_int_bound(b))
    }
    fn next_long(&mut self) -> i64 {
        delegate!(self, r => r.next_long())
    }
    fn next_boolean(&mut self) -> bool {
        delegate!(self, r => r.next_boolean())
    }
    fn next_float(&mut self) -> f32 {
        delegate!(self, r => r.next_float())
    }
    fn next_double(&mut self) -> f64 {
        delegate!(self, r => r.next_double())
    }
    fn next_gaussian(&mut self) -> f64 {
        delegate!(self, r => r.next_gaussian())
    }
    fn consume_count(&mut self, n: i32) {
        delegate!(self, r => r.consume_count(n))
    }
}

impl AnyFactory {
    pub fn at(&self, x: i32, y: i32, z: i32) -> AnyRandom {
        match self {
            AnyFactory::Xoroshiro(f) => AnyRandom::Xoroshiro(f.at(x, y, z)),
            AnyFactory::Legacy(f) => AnyRandom::Legacy(f.at(x, y, z)),
        }
    }
    pub fn from_hash_of(&self, name: &str) -> AnyRandom {
        match self {
            AnyFactory::Xoroshiro(f) => AnyRandom::Xoroshiro(f.from_hash_of(name)),
            AnyFactory::Legacy(f) => AnyRandom::Legacy(f.from_hash_of(name)),
        }
    }
    pub fn from_seed(&self, seed: i64) -> AnyRandom {
        match self {
            AnyFactory::Xoroshiro(f) => AnyRandom::Xoroshiro(f.from_seed(seed)),
            AnyFactory::Legacy(f) => AnyRandom::Legacy(f.from_seed(seed)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_known_vectors() {
        let hex = |d: [u8; 16]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex(md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn legacy_matches_java_util_random() {
        // new java.util.Random(0): nextInt() == -1155484576, then -723955400
        let mut r = LegacyRandom::new(0);
        assert_eq!(r.next_int(), -1155484576);
        assert_eq!(r.next_int(), -723955400);
        let mut r = LegacyRandom::new(42);
        assert_eq!(r.next_int_bound(100), 30);
        assert_eq!(r.next_int_bound(100), 63);
    }

    #[test]
    fn stafford_mix() {
        assert_eq!(mix_stafford13(0), 0);
    }
}

//! Fixed facts of the End dragon fight that do not depend on the game loop: the Java `Random`
//! used by the fight code, the ten obsidian spikes of a seed (`EndSpikeFeature`) and the ring of
//! gateway positions (`EnderDragonFight`).

use std::f64::consts::PI;

/// `java.util.Random` / `SingleThreadedRandomSource`.
#[derive(Debug, Clone)]
pub struct JavaRandom {
    seed: i64,
}

const MULTIPLIER: i64 = 0x5_DEEC_E66D;
const MASK: i64 = (1 << 48) - 1;

impl JavaRandom {
    pub fn new(seed: i64) -> Self {
        Self {
            seed: (seed ^ MULTIPLIER) & MASK,
        }
    }

    fn next(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(MULTIPLIER).wrapping_add(11) & MASK;
        (self.seed >> (48 - bits)) as i32
    }

    pub fn next_int(&mut self) -> i32 {
        self.next(32)
    }

    /// `nextInt(bound)`; `bound` must be positive.
    pub fn next_int_bound(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "bound must be positive");
        if bound & (bound - 1) == 0 {
            return ((i64::from(bound) * i64::from(self.next(31))) >> 31) as i32;
        }
        loop {
            let sample = self.next(31);
            let m = sample % bound;
            if sample.wrapping_sub(m).wrapping_add(bound - 1) >= 0 {
                return m;
            }
        }
    }

    pub fn next_long(&mut self) -> i64 {
        (i64::from(self.next(32)) << 32).wrapping_add(i64::from(self.next(32)))
    }

    pub fn next_boolean(&mut self) -> bool {
        self.next(1) != 0
    }

    pub fn next_float(&mut self) -> f32 {
        self.next(24) as f32 * 5.960_464_5E-8
    }

    pub fn next_double(&mut self) -> f64 {
        let upper = i64::from(self.next(26)) << 27;
        let lower = i64::from(self.next(27));
        (upper + lower) as f64 * 1.110_223_024_625_156_5E-16
    }

    /// `nextGaussian` (Marsaglia polar method, like `RandomSource`).
    pub fn next_gaussian(&mut self) -> f64 {
        loop {
            let a = 2.0 * self.next_double() - 1.0;
            let b = 2.0 * self.next_double() - 1.0;
            let d = a * a + b * b;
            if d < 1.0 && d != 0.0 {
                return a * (-2.0 * d.ln() / d).sqrt();
            }
        }
    }
}

/// One obsidian pillar of the main island.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndSpike {
    pub center_x: i32,
    pub center_z: i32,
    pub radius: i32,
    pub height: i32,
    /// Surrounded by an iron bars cage.
    pub guarded: bool,
}

impl EndSpike {
    /// `isCenterWithinChunk`: `chunk_x` / `chunk_z` are chunk coordinates.
    pub fn center_in_chunk(&self, chunk_x: i32, chunk_z: i32) -> bool {
        self.center_x >> 4 == chunk_x && self.center_z >> 4 == chunk_z
    }

    /// `getTopBoundingBox` as `(min, max)` corners with the world's vertical limits.
    pub fn top_bounds(&self) -> ([f64; 3], [f64; 3]) {
        let r = f64::from(self.radius);
        (
            [
                f64::from(self.center_x) - r,
                -64.0,
                f64::from(self.center_z) - r,
            ],
            [
                f64::from(self.center_x) + r,
                320.0,
                f64::from(self.center_z) + r,
            ],
        )
    }
}

/// `Util.shuffle` / `toShuffledList` over a list.
fn shuffle<T>(list: &mut [T], random: &mut JavaRandom) {
    for i in (2..=list.len()).rev() {
        let swap_to = random.next_int_bound(i as i32) as usize;
        list.swap(swap_to, i - 1);
    }
}

/// `EndSpikeFeature.getSpikesForLevel`: the pillars of the world with this seed.
pub fn end_spikes(world_seed: i64) -> Vec<EndSpike> {
    let key = JavaRandom::new(world_seed).next_long() & 65535;
    let mut sizes: Vec<i32> = (0..10).collect();
    shuffle(&mut sizes, &mut JavaRandom::new(key));
    (0..10)
        .map(|i| {
            let angle = 2.0 * (-PI + (PI / 10.0) * f64::from(i));
            let size = sizes[i as usize];
            EndSpike {
                center_x: (42.0 * angle.cos()).floor() as i32,
                center_z: (42.0 * angle.sin()).floor() as i32,
                radius: 2 + size / 3,
                height: 76 + size * 3,
                guarded: size == 1 || size == 2,
            }
        })
        .collect()
}

/// Number of gateways around the island.
pub const GATEWAY_COUNT: i32 = 20;

/// Position of gateway number `index` (`EnderDragonFight.spawnNewGateway`).
pub fn gateway_position(index: i32) -> [i32; 3] {
    let angle = 2.0 * (-PI + (PI / 20.0) * f64::from(index));
    [
        (96.0 * angle.cos()).floor() as i32,
        75,
        (96.0 * angle.sin()).floor() as i32,
    ]
}

/// The shuffled gateway order of a fresh fight (`Util.shuffle` of `0..20`).
pub fn shuffled_gateways(world_seed: i64) -> Vec<i32> {
    let mut list: Vec<i32> = (0..GATEWAY_COUNT).collect();
    shuffle(&mut list, &mut JavaRandom::new(world_seed));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_random_matches_the_reference_sequence() {
        // `new Random(42).nextInt()` is -1170105035, the next one 234785527;
        // `new Random(0).nextLong()` is -4962768465676381896.
        let mut r = JavaRandom::new(42);
        assert_eq!(r.next_int(), -1_170_105_035);
        assert_eq!(r.next_int(), 234_785_527);
        assert_eq!(JavaRandom::new(0).next_long(), -4_962_768_465_676_381_896);
    }

    #[test]
    fn spikes_form_a_ring_of_ten_with_a_permutation_of_sizes() {
        let spikes = end_spikes(1234);
        assert_eq!(spikes.len(), 10);
        let mut heights: Vec<i32> = spikes.iter().map(|s| s.height).collect();
        heights.sort_unstable();
        assert_eq!(heights, vec![76, 79, 82, 85, 88, 91, 94, 97, 100, 103]);
        // The first spike sits at angle -2 pi: (42, 0).
        assert_eq!(spikes[0].center_x, 42);
        assert_eq!(spikes[0].center_z, 0);
        assert_eq!(spikes.iter().filter(|s| s.guarded).count(), 2);
        assert_eq!(end_spikes(1234), spikes);
    }

    #[test]
    fn spike_radius_and_height_follow_the_size() {
        for spike in end_spikes(77) {
            let size = (spike.height - 76) / 3;
            assert_eq!(spike.radius, 2 + size / 3);
            assert_eq!(spike.guarded, size == 1 || size == 2);
        }
    }

    #[test]
    fn gateways_are_a_shuffled_ring_at_radius_96() {
        let order = shuffled_gateways(5);
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>());
        assert_eq!(gateway_position(0), [96, 75, 0]);
        for i in 0..20 {
            let p = gateway_position(i);
            assert_eq!(p[1], 75);
            let d = f64::from(p[0]).hypot(f64::from(p[2]));
            assert!((95.0..=97.5).contains(&d), "{p:?}");
        }
    }
}

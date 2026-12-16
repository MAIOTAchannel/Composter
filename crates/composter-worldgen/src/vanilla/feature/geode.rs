//! `GeodeFeature` (amethyst geodes).

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use serde_json::Value;

use super::bu::*;
use super::dripstone::int_bounds;
use super::providers::StateProvider;
use super::{DecoRandom, Pos, Region, Tags};
use crate::vanilla::noise::{NoiseParams, NoiseStack, NormalNoise, Normalization};
use crate::vanilla::provider::IntP;
use crate::vanilla::random::{AnyRandom, RandomSource};
use crate::vanilla::settings::block_state;

pub struct Geode {
    filling: StateProvider,
    inner_layer: StateProvider,
    alternate_inner_layer: StateProvider,
    middle_layer: StateProvider,
    outer_layer: StateProvider,
    inner_placements: Vec<u16>,
    cannot_replace: Arc<HashSet<u16>>,
    invalid_blocks: Arc<HashSet<u16>>,
    layers: [f64; 4],
    crack_chance: f64,
    base_crack_size: f64,
    crack_point_offset: i32,
    use_potential_placements_chance: f64,
    use_alternate_layer0_chance: f64,
    placements_require_layer0_alternate: bool,
    outer_wall_distance: IntP,
    distribution_points: IntP,
    point_offset: IntP,
    min_gen_offset: i32,
    max_gen_offset: i32,
    noise_multiplier: f64,
    invalid_blocks_threshold: i32,
}

fn f(v: &Value, key: &str, default: f64) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(default)
}

fn int_or(v: &Value, key: &str, default: IntP) -> IntP {
    v.get(key).map(IntP::parse).unwrap_or(default)
}

/// `NormalNoise.createParity(-4, 1.0)`.
fn parity_noise() -> NormalNoise {
    // computeParityBaseAmplitude for a single octave of amplitude 1.
    let std_dev = 0.2702247831245211f64;
    let normalization = (1.0 / 3.0) / (std_dev * 2.0f64.sqrt());
    let old = 0.5 * 0.3333333333333333 / (0.1 * 2.0);
    NormalNoise::new(&NoiseParams {
        base_amplitude: old / normalization,
        base_octave: -4,
        octave_count: 1,
        normalize: Normalization::Enabled,
        amplitude_modifiers: Vec::new(),
    })
}

impl Geode {
    pub fn parse(v: &Value, tags: &Tags) -> Option<Geode> {
        let b = &v["blocks"];
        let l = v.get("layers").cloned().unwrap_or(Value::Null);
        let c = v.get("crack").cloned().unwrap_or(Value::Null);
        let mut inner_placements = Vec::new();
        for s in b["inner_placements"].as_array()? {
            inner_placements.push(block_state(s));
        }
        Some(Geode {
            filling: StateProvider::parse(&b["filling_provider"], tags)?,
            inner_layer: StateProvider::parse(&b["inner_layer_provider"], tags)?,
            alternate_inner_layer: StateProvider::parse(
                &b["alternate_inner_layer_provider"],
                tags,
            )?,
            middle_layer: StateProvider::parse(&b["middle_layer_provider"], tags)?,
            outer_layer: StateProvider::parse(&b["outer_layer_provider"], tags)?,
            inner_placements,
            cannot_replace: tags.holder_set(&b["cannot_replace"])?,
            invalid_blocks: tags.holder_set(&b["invalid_blocks"])?,
            layers: [
                f(&l, "filling", 1.7),
                f(&l, "inner_layer", 2.2),
                f(&l, "middle_layer", 3.2),
                f(&l, "outer_layer", 4.2),
            ],
            crack_chance: f(&c, "generate_crack_chance", 1.0),
            base_crack_size: f(&c, "base_crack_size", 2.0),
            crack_point_offset: c
                .get("crack_point_offset")
                .and_then(Value::as_i64)
                .unwrap_or(2) as i32,
            use_potential_placements_chance: f(v, "use_potential_placements_chance", 0.35),
            use_alternate_layer0_chance: f(v, "use_alternate_layer0_chance", 0.0),
            placements_require_layer0_alternate: v
                .get("placements_require_layer0_alternate")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            outer_wall_distance: int_or(v, "outer_wall_distance", IntP::Uniform(4, 5)),
            distribution_points: int_or(v, "distribution_points", IntP::Uniform(3, 4)),
            point_offset: int_or(v, "point_offset", IntP::Uniform(1, 2)),
            min_gen_offset: v
                .get("min_gen_offset")
                .and_then(Value::as_i64)
                .unwrap_or(-16) as i32,
            max_gen_offset: v
                .get("max_gen_offset")
                .and_then(Value::as_i64)
                .unwrap_or(16) as i32,
            noise_multiplier: f(v, "noise_multiplier", 0.05),
            invalid_blocks_threshold: v["invalid_blocks_threshold"].as_i64()? as i32,
        })
    }

    fn safe_set(&self, r: &mut Region, p: Pos, state: u16) {
        if !self.cannot_replace.contains(&block(r.get(p.0, p.1, p.2))) {
            r.set(p.0, p.1, p.2, state);
        }
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        static NN: OnceLock<NormalNoise> = OnceLock::new();
        let num_points = self.distribution_points.sample(random);
        let mut legacy = AnyRandom::new(true, r.seed);
        let noise: NoiseStack = NN.get_or_init(parity_noise).create(&mut legacy);
        let outer_max = int_bounds(&self.outer_wall_distance).1;
        let crack_size_adjustment = num_points as f64 / outer_max as f64;
        let inner_air = 1.0 / self.layers[0].sqrt();
        let innermost_block_layer = 1.0 / (self.layers[1] + crack_size_adjustment).sqrt();
        let inner_crust = 1.0 / (self.layers[2] + crack_size_adjustment).sqrt();
        let outer_crust = 1.0 / (self.layers[3] + crack_size_adjustment).sqrt();
        let crack_size = 1.0
            / (self.base_crack_size
                + random.next_double() / 2.0
                + if num_points > 3 {
                    crack_size_adjustment
                } else {
                    0.0
                })
            .sqrt();
        let should_crack = (random.next_float() as f64) < self.crack_chance;
        let mut invalid = 0;
        let mut points: Vec<(Pos, i32)> = Vec::new();
        for _ in 0..num_points {
            let x = self.outer_wall_distance.sample(random);
            let y = self.outer_wall_distance.sample(random);
            let z = self.outer_wall_distance.sample(random);
            let pos = (origin.0 + x, origin.1 + y, origin.2 + z);
            let s = r.get(pos.0, pos.1, pos.2);
            if is_air(s) || self.invalid_blocks.contains(&block(s)) {
                invalid += 1;
                if invalid > self.invalid_blocks_threshold {
                    return false;
                }
            }
            points.push((pos, self.point_offset.sample(random)));
        }
        let mut crack_points: Vec<Pos> = Vec::new();
        if should_crack {
            let offset_index = random.next_int_bound(4);
            let o = num_points * 2 + 1;
            let add = |cp: &mut Vec<Pos>, dx: i32, dz: i32| {
                for dy in [7, 5, 1] {
                    cp.push((origin.0 + dx, origin.1 + dy, origin.2 + dz));
                }
            };
            match offset_index {
                0 => add(&mut crack_points, o, 0),
                1 => add(&mut crack_points, 0, o),
                2 => add(&mut crack_points, o, o),
                _ => add(&mut crack_points, 0, 0),
            }
        }
        let mut potential: Vec<Pos> = Vec::new();
        let (lo, hi) = (self.min_gen_offset, self.max_gen_offset);
        for dz in lo..=hi {
            for dy in lo..=hi {
                for dx in lo..=hi {
                    let p = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
                    let noise_offset = noise.get(p.0 as f64, p.1 as f64, p.2 as f64) as f64
                        * self.noise_multiplier;
                    let mut dist_shell = 0.0f64;
                    for (pt, off) in &points {
                        dist_shell += inv_sqrt(dist_sqr(p, *pt) + *off as f64) + noise_offset;
                    }
                    if dist_shell < outer_crust {
                        continue;
                    }
                    if dist_shell >= inner_air {
                        let s = self.filling.state(r, random, p);
                        self.safe_set(r, p, s);
                    } else {
                        let mut dist_crack = 0.0f64;
                        for cp in &crack_points {
                            dist_crack +=
                                inv_sqrt(dist_sqr(p, *cp) + self.crack_point_offset as f64)
                                    + noise_offset;
                        }
                        if should_crack && dist_crack >= crack_size {
                            self.safe_set(r, p, st("air"));
                        } else if dist_shell >= innermost_block_layer {
                            let alt =
                                (random.next_float() as f64) < self.use_alternate_layer0_chance;
                            let s = if alt {
                                self.alternate_inner_layer.state(r, random, p)
                            } else {
                                self.inner_layer.state(r, random, p)
                            };
                            self.safe_set(r, p, s);
                            if (!self.placements_require_layer0_alternate || alt)
                                && (random.next_float() as f64)
                                    < self.use_potential_placements_chance
                            {
                                potential.push(p);
                            }
                        } else if dist_shell >= inner_crust {
                            let s = self.middle_layer.state(r, random, p);
                            self.safe_set(r, p, s);
                        } else if dist_shell >= outer_crust {
                            let s = self.outer_layer.state(r, random, p);
                            self.safe_set(r, p, s);
                        }
                    }
                }
            }
        }
        for crystal in potential {
            let mut state = self.inner_placements
                [random.next_int_bound(self.inner_placements.len() as i32) as usize];
            for d in Dir::ALL {
                if has_prop(state, "facing") {
                    state = with(state, "facing", d.name());
                }
                let pp = offset(crystal, d);
                let place_state = r.get(pp.0, pp.1, pp.2);
                if has_prop(state, "waterlogged") {
                    state = with_bool(state, "waterlogged", water_source(place_state));
                }
                if is_air(place_state)
                    || (is(place_state, "minecraft:water")
                        && int_prop(place_state, "level") == Some(0))
                {
                    self.safe_set(r, pp, state);
                    break;
                }
            }
        }
        true
    }
}

fn dist_sqr(a: Pos, b: Pos) -> f64 {
    let (dx, dy, dz) = ((a.0 - b.0) as f64, (a.1 - b.1) as f64, (a.2 - b.2) as f64);
    dx * dx + dy * dy + dz * dz
}

fn inv_sqrt(x: f64) -> f64 {
    1.0 / x.sqrt()
}

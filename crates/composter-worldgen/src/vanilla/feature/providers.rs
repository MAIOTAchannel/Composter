//! Block state providers (`BlockStateProvider`).

use serde_json::Value;

use super::super::data::WorldgenData;
use super::super::noise::{NoiseParams, NoiseStack, NormalNoise, Normalization};
use super::super::provider::IntP;
use super::super::random::{AnyRandom, RandomSource};
use super::super::settings::block_state;
use super::bu::*;
use super::{DecoRandom, Pred, Region, Tags};

pub struct NoiseCfg {
    noise: NoiseStack,
    scale: f32,
}

impl NoiseCfg {
    fn parse(v: &Value, noise_key: &str, scale_key: &str) -> Option<NoiseCfg> {
        let seed = v["seed"].as_i64()?;
        let n = &v[noise_key];
        let params = NoiseParams {
            base_amplitude: n
                .get("base_amplitude")
                .and_then(Value::as_f64)
                .unwrap_or(1.0),
            base_octave: n["base_octave"].as_i64()? as i32,
            octave_count: n.get("octave_count").and_then(Value::as_u64).unwrap_or(1) as usize,
            normalize: Normalization::Enabled,
            amplitude_modifiers: Vec::new(),
        };
        let mut r = AnyRandom::new(true, seed);
        let noise = NormalNoise::new(&params).create(&mut r);
        Some(NoiseCfg {
            noise,
            scale: v[scale_key].as_f64()? as f32,
        })
    }

    fn value(&self, p: Pos, scale: f64) -> f32 {
        self.noise
            .get(p.0 as f64 * scale, p.1 as f64 * scale, p.2 as f64 * scale)
    }
}

pub enum StateProvider {
    Simple(u16),
    Weighted {
        entries: Vec<(u16, i32)>,
        total: i32,
    },
    Noise {
        cfg: NoiseCfg,
        states: Vec<u16>,
    },
    DualNoise {
        cfg: NoiseCfg,
        slow: NoiseCfg,
        variety: (i32, i32),
        states: Vec<u16>,
    },
    NoiseThreshold {
        cfg: NoiseCfg,
        threshold: f32,
        high_chance: f32,
        default: u16,
        low: Vec<u16>,
        high: Vec<u16>,
    },
    RandomizedInt {
        source: Box<StateProvider>,
        property: &'static str,
        values: IntP,
    },
    Rotated {
        state: Box<StateProvider>,
        direction: Option<Dir>,
    },
    RuleBased {
        rules: Vec<(Pred, StateProvider)>,
        fallback: Option<Box<StateProvider>>,
    },
    /// `RandomBlockProvider`: the default state of a random block of the set (in set order).
    RandomBlock(Vec<u16>),
}

fn states_list(v: &Value) -> Option<Vec<u16>> {
    v.as_array()?.iter().map(|s| Some(block_state(s))).collect()
}

fn pick_state(states: &[u16], noise: f32) -> u16 {
    let placement = ((1.0f32 + noise) / 2.0f32).clamp(0.0, 0.9999f32);
    states[(placement * states.len() as f32) as usize]
}

impl StateProvider {
    pub fn parse(v: &Value, tags: &Tags) -> Option<StateProvider> {
        if let Some(id) = v.as_str() {
            let data = WorldgenData::embedded();
            if let Some(named) = data.get("block_state_provider", id) {
                return StateProvider::parse(named, tags);
            }
            return Some(StateProvider::Simple(block_state(v)));
        }
        if let Some(ty) = v.get("type").and_then(Value::as_str) {
            let ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
            return match ty {
                "simple_state_provider" | "simple" => {
                    Some(StateProvider::Simple(block_state(&v["state"])))
                }
                "weighted_state_provider" | "weighted" => {
                    let list = v.get("entries").or_else(|| v.get("weighted_list"))?;
                    let mut entries = Vec::new();
                    for e in list.as_array()? {
                        entries.push((block_state(&e["data"]), e["weight"].as_i64()? as i32));
                    }
                    let total = entries.iter().map(|e| e.1).sum();
                    Some(StateProvider::Weighted { entries, total })
                }
                "noise_provider" | "noise" => Some(StateProvider::Noise {
                    cfg: NoiseCfg::parse(v, "noise", "scale")?,
                    states: states_list(&v["states"])?,
                }),
                "dual_noise_provider" | "dual_noise" => {
                    let var = v["variety"].as_array()?;
                    Some(StateProvider::DualNoise {
                        cfg: NoiseCfg::parse(v, "noise", "scale")?,
                        slow: NoiseCfg::parse(v, "slow_noise", "slow_scale")?,
                        variety: (var[0].as_i64()? as i32, var[1].as_i64()? as i32),
                        states: states_list(&v["states"])?,
                    })
                }
                "noise_threshold_provider" | "noise_threshold" => {
                    Some(StateProvider::NoiseThreshold {
                        cfg: NoiseCfg::parse(v, "noise", "scale")?,
                        threshold: v["threshold"].as_f64()? as f32,
                        high_chance: v["high_chance"].as_f64()? as f32,
                        default: block_state(&v["default_state"]),
                        low: states_list(&v["low_states"])?,
                        high: states_list(&v["high_states"])?,
                    })
                }
                "randomized_int_state_provider" | "randomized_int" => {
                    Some(StateProvider::RandomizedInt {
                        source: Box::new(StateProvider::parse(&v["source"], tags)?),
                        property: Box::leak(v["property"].as_str()?.to_string().into_boxed_str()),
                        values: IntP::parse(&v["values"]),
                    })
                }
                "rotated_block_provider" | "rotated_block" | "rotated" => {
                    Some(StateProvider::Rotated {
                        state: Box::new(StateProvider::parse(&v["state"], tags)?),
                        direction: v
                            .get("direction")
                            .and_then(Value::as_str)
                            .and_then(Dir::from_name),
                    })
                }
                "random_block" => {
                    let blocks = tags.holder_list(&v["blocks"])?;
                    let states = blocks
                        .iter()
                        .filter_map(|b| composter_data::blocks::block_default_state(*b))
                        .map(|s| s.0 as u16)
                        .collect();
                    Some(StateProvider::RandomBlock(states))
                }
                "rule_based_state_provider" | "rule_based" => {
                    let rules = v["rules"]
                        .as_array()?
                        .iter()
                        .map(|r| {
                            Some((
                                Pred::parse(&r["if_true"], tags)?,
                                StateProvider::parse(&r["then"], tags)?,
                            ))
                        })
                        .collect::<Option<Vec<_>>>()?;
                    let fallback = match v.get("fallback") {
                        Some(f) => Some(Box::new(StateProvider::parse(f, tags)?)),
                        None => None,
                    };
                    Some(StateProvider::RuleBased { rules, fallback })
                }
                _ => None,
            };
        }
        // `{"id": ..., "properties": ...}` is a simple state provider.
        Some(StateProvider::Simple(block_state(v)))
    }

    /// `getOptionalState`.
    pub fn optional(&self, r: &Region, random: &mut DecoRandom, p: Pos) -> Option<u16> {
        match self {
            StateProvider::RuleBased { rules, fallback } => {
                for (pred, then) in rules {
                    if pred.test(r, p)
                        && let Some(s) = then.optional(r, random, p)
                    {
                        return Some(s);
                    }
                }
                fallback.as_ref().and_then(|f| f.optional(r, random, p))
            }
            StateProvider::RandomBlock(states) => {
                if states.is_empty() {
                    None
                } else {
                    Some(states[random.next_int_bound(states.len() as i32) as usize])
                }
            }
            other => Some(other.state(r, random, p)),
        }
    }

    /// `getState`.
    pub fn state(&self, r: &Region, random: &mut DecoRandom, p: Pos) -> u16 {
        match self {
            StateProvider::Simple(s) => *s,
            StateProvider::Weighted { entries, total } => {
                let mut sel = random.next_int_bound(*total);
                for (s, w) in entries {
                    sel -= w;
                    if sel < 0 {
                        return *s;
                    }
                }
                entries.last().map(|e| e.0).unwrap_or(0)
            }
            StateProvider::Noise { cfg, states } => {
                pick_state(states, cfg.value(p, cfg.scale as f64))
            }
            StateProvider::DualNoise {
                cfg,
                slow,
                variety,
                states,
            } => {
                let slow_value = |q: Pos| slow.value(q, slow.scale as f64);
                let var_noise = slow_value(p) as f64;
                let lo = variety.0 as f64;
                let hi = (variety.1 + 1) as f64;
                let t = ((var_noise - -1.0) / 2.0).clamp(0.0, 1.0);
                let local_variety = (lo + (hi - lo) * t) as i32;
                let mut possible = Vec::with_capacity(local_variety.max(0) as usize);
                for i in 0..local_variety {
                    let q = (
                        p.0.wrapping_add(i.wrapping_mul(54545)),
                        p.1,
                        p.2.wrapping_add(i.wrapping_mul(34234)),
                    );
                    possible.push(pick_state(states, slow_value(q)));
                }
                pick_state(&possible, cfg.value(p, cfg.scale as f64))
            }
            StateProvider::NoiseThreshold {
                cfg,
                threshold,
                high_chance,
                default,
                low,
                high,
            } => {
                let local = cfg.value(p, cfg.scale as f64) as f64;
                if local < *threshold as f64 {
                    low[random.next_int_bound(low.len() as i32) as usize]
                } else if random.next_float() < *high_chance {
                    high[random.next_int_bound(high.len() as i32) as usize]
                } else {
                    *default
                }
            }
            StateProvider::RandomizedInt {
                source,
                property,
                values,
            } => {
                let s = source.state(r, random, p);
                if !has_prop(s, property) {
                    return s;
                }
                let v = values.sample(random);
                with_int(s, property, v)
            }
            StateProvider::Rotated { state, direction } => {
                let d = direction.unwrap_or_else(|| Dir::random(random));
                let mut s = state.state(r, random, p);
                if has_prop(s, "axis") {
                    s = with(s, "axis", ["x", "y", "z"][d.axis_max().0 as usize]);
                }
                if has_prop(s, "facing") {
                    s = with(s, "facing", d.name());
                }
                if d != Dir::Up && d != Dir::Down && has_prop(s, "facing") {
                    s = with(s, "facing", d.name());
                }
                s
            }
            StateProvider::RuleBased { .. } | StateProvider::RandomBlock(_) => self
                .optional(r, random, p)
                .unwrap_or_else(|| r.get(p.0, p.1, p.2)),
        }
    }
}

//! Value providers (`FloatProvider`, `IntProvider`, `HeightProvider`).

use serde_json::Value;

use super::random::RandomSource;
use super::surface::Anchor;

fn short(ty: &str) -> &str {
    ty.strip_prefix("minecraft:").unwrap_or(ty)
}

#[derive(Clone, Debug)]
pub enum FloatP {
    Const(f32),
    Uniform(f32, f32),
    Trapezoid { min: f32, max: f32, plateau: f32 },
}

impl FloatP {
    pub fn parse(v: &Value) -> FloatP {
        if let Some(n) = v.as_f64() {
            return FloatP::Const(n as f32);
        }
        let ty = short(v["type"].as_str().unwrap_or(""));
        let f = |k: &str| v[k].as_f64().unwrap() as f32;
        match ty {
            "constant" => FloatP::Const(f("value")),
            "uniform" => FloatP::Uniform(f("min_inclusive"), f("max_exclusive")),
            "trapezoid" => FloatP::Trapezoid { min: f("min"), max: f("max"), plateau: f("plateau") },
            other => panic!("unsupported float provider {other}"),
        }
    }

    pub fn sample(&self, r: &mut impl RandomSource) -> f32 {
        match *self {
            FloatP::Const(v) => v,
            FloatP::Uniform(min, max) => r.next_float() * (max - min) + min,
            FloatP::Trapezoid { min, max, plateau } => {
                let range = max - min;
                let plateau_start = (range - plateau) / 2.0;
                let plateau_end = range - plateau_start;
                min + r.next_float() * plateau_end + r.next_float() * plateau_start
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum IntP {
    Const(i32),
    Uniform(i32, i32),
    BiasedToBottom(i32, i32),
    VeryBiasedToBottom(i32, i32),
    Clamped { source: Box<IntP>, min: i32, max: i32 },
    Weighted(Vec<(IntP, i32)>),
    Trapezoid { min: i32, max: i32, plateau: i32 },
    ClampedNormal { mean: f32, deviation: f32, min: i32, max: i32 },
}

impl IntP {
    pub fn parse(v: &Value) -> IntP {
        if let Some(n) = v.as_i64() {
            return IntP::Const(n as i32);
        }
        let ty = short(v["type"].as_str().unwrap_or(""));
        let i = |k: &str| v[k].as_i64().unwrap() as i32;
        match ty {
            "constant" => IntP::Const(i("value")),
            "uniform" => IntP::Uniform(i("min_inclusive"), i("max_inclusive")),
            "biased_to_bottom" => IntP::BiasedToBottom(i("min_inclusive"), i("max_inclusive")),
            "very_biased_to_bottom" => IntP::VeryBiasedToBottom(i("min_inclusive"), i("max_inclusive")),
            "clamped" => IntP::Clamped {
                source: Box::new(IntP::parse(&v["source"])),
                min: i("min_inclusive"),
                max: i("max_inclusive"),
            },
            "weighted_list" => IntP::Weighted(
                v["distribution"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|e| (IntP::parse(&e["data"]), e["weight"].as_i64().unwrap() as i32))
                    .collect(),
            ),
            "trapezoid" => IntP::Trapezoid { min: i("min"), max: i("max"), plateau: i("plateau") },
            "clamped_normal" => IntP::ClampedNormal {
                mean: v["mean"].as_f64().unwrap() as f32,
                deviation: v["deviation"].as_f64().unwrap() as f32,
                min: i("min_inclusive"),
                max: i("max_inclusive"),
            },
            other => panic!("unsupported int provider {other}"),
        }
    }

    pub fn sample(&self, r: &mut impl RandomSource) -> i32 {
        match self {
            IntP::Const(v) => *v,
            IntP::Uniform(min, max) => r.next_int_bound(max - min + 1) + min,
            IntP::BiasedToBottom(min, max) => {
                let a = r.next_int_bound(max - min + 1) + 1;
                min + r.next_int_bound(a)
            }
            IntP::VeryBiasedToBottom(min, max) => {
                let a = r.next_int_bound(max - min + 1) + 1;
                let b = r.next_int_bound(a) + 1;
                min + r.next_int_bound(b)
            }
            IntP::Clamped { source, min, max } => source.sample(r).clamp(*min, *max),
            IntP::ClampedNormal { mean, deviation, min, max } => {
                // Mth.normal: mean + (float) nextGaussian() * deviation
                let n = *mean + (r.next_gaussian() as f32) * *deviation;
                (n as i32).clamp(*min, *max)
            }
            IntP::Weighted(list) => {
                let total: i32 = list.iter().map(|(_, w)| *w).sum();
                let mut sel = r.next_int_bound(total);
                for (p, w) in list {
                    if sel < *w {
                        return p.sample(r);
                    }
                    sel -= w;
                }
                unreachable!()
            }
            IntP::Trapezoid { min, max, plateau } => {
                if *plateau == 0 && *max == -*min {
                    return r.next_int_bound(max + 1) - r.next_int_bound(max + 1);
                }
                let range = max - min;
                if *plateau == range {
                    return r.next_int_bound(max - min + 1) + min;
                }
                let plateau_start = (range - plateau) / 2;
                let plateau_end = range - plateau_start;
                min + r.next_int_bound(plateau_end + 1) + r.next_int_bound(plateau_start + 1)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum HeightP {
    Uniform { min: Anchor, max: Anchor },
    Trapezoid { min: Anchor, max: Anchor, plateau: i32 },
    BiasedToBottom { min: Anchor, max: Anchor, inner: i32 },
    VeryBiasedToBottom { min: Anchor, max: Anchor, inner: i32 },
    Constant(Anchor),
}

fn next_int_range(r: &mut impl RandomSource, min: i32, max: i32) -> i32 {
    if min >= max {
        min
    } else {
        r.next_int_bound(max - min + 1) + min
    }
}

impl HeightP {
    pub fn parse(v: &Value) -> HeightP {
        let ty = short(v["type"].as_str().unwrap_or(""));
        if ty.is_empty() {
            return HeightP::Constant(Anchor::parse(v));
        }
        let a = |k: &str| Anchor::parse(&v[k]);
        let inner = v.get("inner").and_then(Value::as_i64).unwrap_or(1) as i32;
        match ty {
            "constant" => HeightP::Constant(a("value")),
            "uniform" => HeightP::Uniform { min: a("min_inclusive"), max: a("max_inclusive") },
            "trapezoid" => HeightP::Trapezoid {
                min: a("min_inclusive"),
                max: a("max_inclusive"),
                plateau: v.get("plateau").and_then(Value::as_i64).unwrap_or(0) as i32,
            },
            "biased_to_bottom" => HeightP::BiasedToBottom { min: a("min_inclusive"), max: a("max_inclusive"), inner },
            "very_biased_to_bottom" => {
                HeightP::VeryBiasedToBottom { min: a("min_inclusive"), max: a("max_inclusive"), inner }
            }
            other => panic!("unsupported height provider {other}"),
        }
    }

    pub fn sample(&self, r: &mut impl RandomSource, min_y: i32, depth: i32) -> i32 {
        match self {
            HeightP::Constant(a) => a.resolve(min_y, depth),
            HeightP::Uniform { min, max } => {
                let (min, max) = (min.resolve(min_y, depth), max.resolve(min_y, depth));
                if min > max {
                    min
                } else {
                    r.next_int_bound(max - min + 1) + min
                }
            }
            HeightP::Trapezoid { min, max, plateau } => {
                let (min, max) = (min.resolve(min_y, depth), max.resolve(min_y, depth));
                if min > max {
                    return min;
                }
                let range = max - min;
                if *plateau >= range {
                    return r.next_int_bound(max - min + 1) + min;
                }
                let plateau_start = (range - plateau) / 2;
                let plateau_end = range - plateau_start;
                min + (r.next_int_bound(plateau_end + 1)) + (r.next_int_bound(plateau_start + 1))
            }
            HeightP::BiasedToBottom { min, max, inner } => {
                let (min, max) = (min.resolve(min_y, depth), max.resolve(min_y, depth));
                if max - min - inner < 0 {
                    return min;
                }
                let limit = r.next_int_bound(max - min - inner + 1);
                r.next_int_bound(limit + inner) + min
            }
            HeightP::VeryBiasedToBottom { min, max, inner } => {
                let (min, max) = (min.resolve(min_y, depth), max.resolve(min_y, depth));
                if max - min - inner < 0 {
                    return min;
                }
                let upper = next_int_range(r, min + inner, max);
                let biased = next_int_range(r, min, upper - 1);
                next_int_range(r, min, biased - 1 + inner)
            }
        }
    }
}

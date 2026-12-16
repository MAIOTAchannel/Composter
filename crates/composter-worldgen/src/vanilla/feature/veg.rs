//! Vegetation features: simple blocks, selectors, block columns, patches and piles.

use composter_data::blocks as bd;
use serde_json::Value;

use super::bu::*;
use super::providers::StateProvider;
use super::survive::can_survive;
use super::{parse_placed_ref, DecoRandom, Env, Feature, Placed, Pred, Region, Tags};
use crate::vanilla::provider::IntP;
use crate::vanilla::random::RandomSource;

pub enum VegFeature {
    SimpleBlock { provider: StateProvider },
    RandomSelector { features: Vec<(f32, Placed)>, default: Box<Placed> },
    SimpleRandomSelector(Vec<Placed>),
    WeightedRandomSelector { features: Vec<(Placed, i32)>, total: i32 },
    RandomBooleanSelector(Box<Placed>, Box<Placed>),
    Sequence(Vec<Placed>),
    Overlay(Vec<Placed>),
    BlockColumn { layers: Vec<(IntP, StateProvider)>, dir: Dir, allowed: Pred, prioritize_tip: bool },
    NoOp,
    /// A nested feature this port cannot place yet: it fails like a feature whose placement failed.
    Unimplemented,
}

fn lenient(v: &Value, tags: &Tags) -> Option<Placed> {
    Some(parse_placed_ref(v, tags).unwrap_or_else(|| {
        if std::env::var_os("COMPOSTER_TRACE_UNIMPL").is_some() {
            let data = super::super::data::WorldgenData::embedded();
            let ty = match v {
                Value::String(id) => data.get("placed_feature", id).map(|p| match &p["feature"] {
                    Value::String(f) => data.get("feature", f).map(|f| f["type"].to_string()).unwrap_or_default(),
                    o => o["type"].to_string(),
                }),
                o => Some(match &o["feature"] {
                    Value::String(f) => data.get("feature", f).map(|f| f["type"].to_string()).unwrap_or_default(),
                    x => x["type"].to_string(),
                }),
            };
            eprintln!("UNIMPL nested {ty:?} {}", v.to_string().chars().take(80).collect::<String>());
        }
        Placed { feature: Feature::Veg(VegFeature::Unimplemented), placement: Vec::new() }
    }))
}

pub fn parse(ty: &str, v: &Value, tags: &Tags) -> Option<VegFeature> {
    Some(match ty {
        "simple_block" => VegFeature::SimpleBlock { provider: StateProvider::parse(&v["to_place"], tags)? },
        "random_selector" => {
            let features = v["features"]
                .as_array()?
                .iter()
                .map(|f| Some((f["chance"].as_f64()? as f32, lenient(&f["feature"], tags)?)))
                .collect::<Option<Vec<_>>>()?;
            VegFeature::RandomSelector { features, default: Box::new(lenient(&v["default"], tags)?) }
        }
        "simple_random_selector" => VegFeature::SimpleRandomSelector(
            v["features"].as_array()?.iter().map(|f| lenient(f, tags)).collect::<Option<Vec<_>>>()?,
        ),
        "weighted_random_selector" => {
            let features = v["features"]
                .as_array()?
                .iter()
                .map(|f| Some((lenient(&f["data"], tags)?, f["weight"].as_i64()? as i32)))
                .collect::<Option<Vec<_>>>()?;
            let total = features.iter().map(|f| f.1).sum();
            VegFeature::WeightedRandomSelector { features, total }
        }
        "random_boolean_selector" => VegFeature::RandomBooleanSelector(
            Box::new(lenient(&v["feature_true"], tags)?),
            Box::new(lenient(&v["feature_false"], tags)?),
        ),
        "overlay" => VegFeature::Overlay(
            v["features"].as_array()?.iter().map(|f| lenient(f, tags)).collect::<Option<Vec<_>>>()?,
        ),
        "sequence" => VegFeature::Sequence(
            v["features"].as_array()?.iter().map(|f| lenient(f, tags)).collect::<Option<Vec<_>>>()?,
        ),
        "block_column" => {
            let layers = v["layers"]
                .as_array()?
                .iter()
                .map(|l| Some((IntP::parse(&l["height"]), StateProvider::parse(&l["provider"], tags)?)))
                .collect::<Option<Vec<_>>>()?;
            VegFeature::BlockColumn {
                layers,
                dir: Dir::from_name(v["direction"].as_str()?)?,
                allowed: Pred::parse(&v["allowed_placement"], tags)?,
                prioritize_tip: v["prioritize_tip"].as_bool()?,
            }
        }
        "no_op" => VegFeature::NoOp,
        _ => return None,
    })
}

fn is_double_plant(s: S) -> bool {
    bd::block_is_a(block(s), "DoublePlantBlock")
}

/// `DoublePlantBlock.placeAt`.
pub fn place_double_plant(r: &mut Region, state: S, p: Pos) {
    let wl = |r: &Region, q: Pos, s: S| {
        if has_prop(s, "waterlogged") {
            with_bool(s, "waterlogged", fluid_water(r.get(q.0, q.1, q.2)))
        } else {
            s
        }
    };
    let lower = wl(r, p, with(state, "half", "lower"));
    r.set(p.0, p.1, p.2, lower);
    let q = (p.0, p.1 + 1, p.2);
    let upper = wl(r, q, with(state, "half", "upper"));
    r.set(q.0, q.1, q.2, upper);
}

impl VegFeature {
    pub fn place(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        match self {
            VegFeature::NoOp => true,
            VegFeature::Unimplemented => false,
            VegFeature::SimpleBlock { provider } => {
                let Some(state) = provider.optional(r, random, origin) else { return false };
                if !can_survive(r, state, origin) {
                    return false;
                }
                if is_double_plant(state) {
                    let above = r.get(origin.0, origin.1 + 1, origin.2);
                    if !is_air(above) {
                        let same_fluid = bd::fluid(composter_world::BlockState(state as u32)) == bd::fluid(composter_world::BlockState(above as u32));
                        if !same_fluid || !replaceable(above) {
                            return false;
                        }
                    }
                    place_double_plant(r, state, origin);
                } else if name(state) == "minecraft:pale_moss_carpet" {
                    super::growth::place_mossy_carpet(r, origin);
                } else if r.set(origin.0, origin.1, origin.2, state)
                    && matches!(name(state), "minecraft:red_mushroom" | "minecraft:brown_mushroom")
                {
                    // SimpleBlockFeature sets flag 2. WorldGenRegion therefore
                    // honours postProcessSelf. Tree decorators use flag 19
                    // (known shape) and must not be marked merely for writing
                    // the same block, e.g. a red mushroom on a fallen trunk.
                    r.mushroom_checks.push(origin);
                }
                true
            }
            VegFeature::RandomSelector { features, default } => {
                for (chance, f) in features {
                    if random.next_float() < *chance {
                        return f.place(env, None, r, random, origin);
                    }
                }
                default.place(env, None, r, random, origin)
            }
            VegFeature::SimpleRandomSelector(list) => {
                let i = random.next_int_bound(list.len() as i32) as usize;
                list[i].place(env, None, r, random, origin)
            }
            VegFeature::WeightedRandomSelector { features, total } => {
                let mut sel = random.next_int_bound(*total);
                for (f, w) in features {
                    sel -= w;
                    if sel < 0 {
                        return f.place(env, None, r, random, origin);
                    }
                }
                false
            }
            VegFeature::RandomBooleanSelector(t, f) => {
                if random.next_boolean() {
                    t.place(env, None, r, random, origin)
                } else {
                    f.place(env, None, r, random, origin)
                }
            }
            VegFeature::Overlay(list) => {
                let mut any = false;
                for f in list {
                    any |= f.place(env, None, r, random, origin);
                }
                any
            }
            VegFeature::Sequence(list) => {
                for f in list {
                    if !f.place(env, None, r, random, origin) {
                        return false;
                    }
                }
                true
            }
            VegFeature::BlockColumn { layers, dir, allowed, prioritize_tip } => {
                let mut heights: Vec<i32> = layers.iter().map(|(h, _)| h.sample(random)).collect();
                let total: i32 = heights.iter().sum();
                if total == 0 {
                    return false;
                }
                let mut next = offset(origin, *dir);
                for y in 0..total {
                    if !allowed.test(r, next) {
                        truncate(&mut heights, total, y, *prioritize_tip);
                        break;
                    }
                    next = offset(next, *dir);
                }
                let mut place = origin;
                for (i, (_, prov)) in layers.iter().enumerate() {
                    for _ in 0..heights[i] {
                        let s = prov.state(r, random, place);
                        r.set(place.0, place.1, place.2, s);
                        place = offset(place, *dir);
                    }
                }
                true
            }
        }
    }
}

fn truncate(heights: &mut [i32], total: i32, new_height: i32, prioritize_tip: bool) {
    let mut remove = total - new_height;
    let n = heights.len() as i32;
    let (dir, start, end) = if prioritize_tip { (1, 0, n) } else { (-1, n - 1, -1) };
    let mut i = start;
    while i != end && remove > 0 {
        let this = heights[i as usize];
        let take = this.min(remove);
        remove -= take;
        heights[i as usize] -= take;
        i += dir;
    }
}

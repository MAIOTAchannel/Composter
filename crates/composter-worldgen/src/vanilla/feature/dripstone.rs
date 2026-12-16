//! `LargeDripstoneFeature` (large stalactites / stalagmites, with the optional wind lean).

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::Value;

use super::bu::*;
use super::{DecoRandom, Hm, Pos, Region, Tags};
use crate::vanilla::carver::{mcos, msin};
use crate::vanilla::provider::{FloatP, IntP};
use crate::vanilla::random::RandomSource;

pub struct LargeDripstone {
    replaceable: Arc<HashSet<u16>>,
    base_stone: Arc<HashSet<u16>>,
    search_range: i32,
    radius_min: i32,
    radius_max: i32,
    height_scale: FloatP,
    max_radius_to_height: f32,
    stalactite_bluntness: FloatP,
    stalagmite_bluntness: FloatP,
    wind_speed: FloatP,
    min_radius_for_wind: i32,
    min_bluntness_for_wind: f32,
}

/// `IntProvider.minInclusive()` / `maxInclusive()`.
pub(super) fn int_bounds(p: &IntP) -> (i32, i32) {
    match p {
        IntP::Const(v) => (*v, *v),
        IntP::Uniform(a, b) | IntP::BiasedToBottom(a, b) | IntP::VeryBiasedToBottom(a, b) => {
            (*a, *b)
        }
        IntP::Clamped { source, min, max } => {
            let (lo, hi) = int_bounds(source);
            ((*min).max(lo), (*max).min(hi))
        }
        IntP::Trapezoid { min, max, .. } => (*min, *max),
        IntP::ClampedNormal { min, max, .. } => (*min, *max),
        IntP::Weighted(list) => list
            .iter()
            .map(|(p, _)| int_bounds(p))
            .fold((i32::MAX, i32::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1))),
    }
}

fn empty_or_water(s: u16) -> bool {
    is_air(s) || is(s, "minecraft:water")
}

fn empty_or_water_or_lava(s: u16) -> bool {
    empty_or_water(s) || is(s, "minecraft:lava")
}

/// `SpeleothemUtils.getSpeleothemHeight`.
fn speleothem_height(radius_at: f64, radius: f64, scale: f64, bluntness: f64) -> f64 {
    let radius_at = radius_at.max(bluntness);
    let d = radius_at / radius * 0.384;
    let e = 0.75 * d.powf(1.3333333333333333);
    let f = d.powf(0.6666666666666666);
    let g = 0.3333333333333333 * d.ln();
    let h = (scale * (e - f - g)).max(0.0);
    h / 0.384 * radius
}

/// `LargeDripstoneFeature.WindOffsetter`.
struct Wind {
    origin_y: i32,
    speed: Option<(f64, f64)>,
    max_offset: i32,
}

impl Wind {
    fn none() -> Wind {
        Wind {
            origin_y: 0,
            speed: None,
            max_offset: 0,
        }
    }

    fn new(origin_y: i32, random: &mut DecoRandom, wind: &FloatP, max_offset: i32) -> Wind {
        let speed = wind.sample(random);
        // Mth.randomBetween(random, 0, PI)
        let angle = random.next_float() * std::f32::consts::PI;
        let (x, z) = (
            f64::from(mcos(f64::from(angle)) * speed),
            f64::from(msin(f64::from(angle)) * speed),
        );
        Wind {
            origin_y,
            speed: Some((x, z)),
            max_offset,
        }
    }

    fn offset(&self, p: Pos) -> Pos {
        let Some((sx, sz)) = self.speed else { return p };
        let dy = f64::from(self.origin_y - p.1);
        let dx = ((sx * dy).floor() as i32).clamp(-self.max_offset, self.max_offset);
        let dz = ((sz * dy).floor() as i32).clamp(-self.max_offset, self.max_offset);
        (p.0 + dx, p.1, p.2 + dz)
    }
}

struct Stone {
    root: Pos,
    pointing_up: bool,
    radius: i32,
    bluntness: f64,
    scale: f64,
}

impl Stone {
    fn height_at_radius(&self, r: f32) -> i32 {
        speleothem_height(
            f64::from(r),
            f64::from(self.radius),
            self.scale,
            self.bluntness,
        ) as i32
    }

    fn suitable_for_wind(&self, min_radius: i32, min_bluntness: f32) -> bool {
        self.radius >= min_radius && self.bluntness >= f64::from(min_bluntness)
    }

    fn circle_mostly_embedded(r: &Region, pos: Pos, radius: i32) -> bool {
        if empty_or_water_or_lava(r.get(pos.0, pos.1, pos.2)) {
            return false;
        }
        let step = 6.0f32 / radius as f32;
        let mut angle = 0.0f32;
        while angle < 6.2831855f32 {
            let i = (mcos(f64::from(angle)) * radius as f32) as i32;
            let j = (msin(f64::from(angle)) * radius as f32) as i32;
            if empty_or_water_or_lava(r.get(pos.0 + i, pos.1, pos.2 + j)) {
                return false;
            }
            angle += step;
        }
        true
    }

    fn move_back_until_base_is_inside_stone(&mut self, r: &Region, wind: &Wind) -> bool {
        while self.radius > 1 {
            let mut pos = self.root;
            let steps = 10.min(self.height_at_radius(0.0));
            for _ in 0..steps {
                if is(r.get(pos.0, pos.1, pos.2), "minecraft:lava") {
                    return false;
                }
                if Self::circle_mostly_embedded(r, wind.offset(pos), self.radius) {
                    self.root = pos;
                    return true;
                }
                pos.1 += if self.pointing_up { -1 } else { 1 };
            }
            self.radius /= 2;
        }
        false
    }

    fn place_blocks(
        &self,
        r: &mut Region,
        random: &mut DecoRandom,
        wind: &Wind,
        base_stone: &HashSet<u16>,
    ) {
        let dripstone = st("dripstone_block");
        for dx in -self.radius..=self.radius {
            for dz in -self.radius..=self.radius {
                let dist = ((dx * dx + dz * dz) as f32).sqrt();
                if dist > self.radius as f32 {
                    continue;
                }
                let mut height = self.height_at_radius(dist);
                if height <= 0 {
                    continue;
                }
                if f64::from(random.next_float()) < 0.2 {
                    height = (height as f32 * (random.next_float() * (1.0 - 0.8) + 0.8)) as i32;
                }
                let mut pos = (self.root.0 + dx, self.root.1, self.root.2 + dz);
                let mut placed = false;
                let max_y = if self.pointing_up {
                    r.height(Hm::WorldSurface, pos.0, pos.2)
                } else {
                    i32::MAX
                };
                for _ in 0..height {
                    if pos.1 >= max_y {
                        break;
                    }
                    let p = wind.offset(pos);
                    let s = r.get(p.0, p.1, p.2);
                    if empty_or_water_or_lava(s) {
                        placed = true;
                        r.set(p.0, p.1, p.2, dripstone);
                    } else if placed && base_stone.contains(&block(s)) {
                        break;
                    }
                    pos.1 += if self.pointing_up { 1 } else { -1 };
                }
            }
        }
    }
}

impl LargeDripstone {
    pub fn parse(v: &Value, tags: &Tags) -> Option<LargeDripstone> {
        let (radius_min, radius_max) = int_bounds(&IntP::parse(&v["column_radius"]));
        Some(LargeDripstone {
            replaceable: tags.holder_set(&v["replaceable_blocks"])?,
            base_stone: tags.tag("minecraft:base_stone_overworld"),
            search_range: v
                .get("floor_to_ceiling_search_range")
                .and_then(Value::as_i64)
                .unwrap_or(30) as i32,
            radius_min,
            radius_max,
            height_scale: FloatP::parse(&v["height_scale"]),
            max_radius_to_height: v["max_column_radius_to_cave_height_ratio"].as_f64()? as f32,
            stalactite_bluntness: FloatP::parse(&v["stalactite_bluntness"]),
            stalagmite_bluntness: FloatP::parse(&v["stalagmite_bluntness"]),
            wind_speed: FloatP::parse(&v["wind_speed"]),
            min_radius_for_wind: v["min_radius_for_wind"].as_i64()? as i32,
            min_bluntness_for_wind: v["min_bluntness_for_wind"].as_f64()? as f32,
        })
    }

    fn base_or_lava(&self, s: u16) -> bool {
        let b = block(s);
        b == block(st("dripstone_block"))
            || self.replaceable.contains(&b)
            || is(s, "minecraft:lava")
    }

    /// `Column.scan` (floor and ceiling of the cave around `origin`).
    fn scan(&self, r: &Region, origin: Pos) -> Option<(i32, i32)> {
        if !empty_or_water(r.get(origin.0, origin.1, origin.2)) {
            return None;
        }
        let scan_dir = |step: i32| -> Option<i32> {
            let mut y = origin.1;
            let mut i = 1;
            while i < self.search_range && empty_or_water(r.get(origin.0, y, origin.2)) {
                y += step;
                i += 1;
            }
            self.base_or_lava(r.get(origin.0, y, origin.2)).then_some(y)
        };
        let ceiling = scan_dir(1)?;
        let floor = scan_dir(-1)?;
        Some((floor, ceiling))
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        if !empty_or_water(r.get(origin.0, origin.1, origin.2)) {
            return false;
        }
        let Some((floor, ceiling)) = self.scan(r, origin) else {
            return false;
        };
        let height = ceiling - floor - 1;
        if height < 4 {
            return false;
        }
        let ratio_radius = (height as f32 * self.max_radius_to_height) as i32;
        let max_radius = ratio_radius.clamp(self.radius_min, self.radius_max);
        let radius = random.next_int_bound(max_radius - self.radius_min + 1) + self.radius_min;
        let make = |root: Pos, up: bool, bluntness: &FloatP, random: &mut DecoRandom| {
            let b = f64::from(bluntness.sample(random));
            let s = f64::from(self.height_scale.sample(random));
            Stone {
                root,
                pointing_up: up,
                radius,
                bluntness: b,
                scale: s,
            }
        };
        let mut stalactite = make(
            (origin.0, ceiling - 1, origin.2),
            false,
            &self.stalactite_bluntness,
            random,
        );
        let mut stalagmite = make(
            (origin.0, floor + 1, origin.2),
            true,
            &self.stalagmite_bluntness,
            random,
        );
        let wind = if stalactite
            .suitable_for_wind(self.min_radius_for_wind, self.min_bluntness_for_wind)
            && stalagmite.suitable_for_wind(self.min_radius_for_wind, self.min_bluntness_for_wind)
        {
            Wind::new(origin.1, random, &self.wind_speed, 16 - radius)
        } else {
            Wind::none()
        };
        let place_top = stalactite.move_back_until_base_is_inside_stone(r, &wind);
        let place_bottom = stalagmite.move_back_until_base_is_inside_stone(r, &wind);
        if place_top {
            stalactite.place_blocks(r, random, &wind, &self.base_stone);
        }
        if place_bottom {
            stalagmite.place_blocks(r, random, &wind, &self.base_stone);
        }
        true
    }
}

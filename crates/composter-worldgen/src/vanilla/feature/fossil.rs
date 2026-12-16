//! `template` (desert well, sulfur springs) and `fossil` features: structure templates placed by
//! a feature, with the feature's own random as the `StructurePlaceSettings` random.

use std::sync::OnceLock;

use serde_json::Value;

use super::bu::*;
use super::{DecoRandom, Env, Region, Tags};
use crate::vanilla::data::WorldgenData;
use crate::vanilla::random::RandomSource;
use crate::vanilla::structure::bbox::BoundingBox;
use crate::vanilla::structure::place::{self, Liquid, PlaceSettings, Proc};
use crate::vanilla::structure::template::{self, Mirror, Rotation};

fn tags() -> &'static Tags {
    static T: OnceLock<Tags> = OnceLock::new();
    T.get_or_init(|| Tags::new(WorldgenData::embedded()))
}

/// A processor list reference: a `processor_list` id or an inline `{"processors": [...]}`.
fn processors(v: &Value, tags: &Tags) -> Vec<Proc> {
    match v {
        Value::String(name) => place::processor_list(name),
        Value::Object(o) => o
            .get("processors")
            .map(|p| processors(p, tags))
            .unwrap_or_default(),
        Value::Array(a) => a
            .iter()
            .filter_map(|p| place::parse_processor(p, tags))
            .collect(),
        _ => Vec::new(),
    }
}

pub struct TemplateFeature {
    /// `(template id, weight, rotations)`.
    templates: Vec<(String, i32, Vec<Rotation>)>,
    total: i32,
    processors: Vec<Proc>,
}

impl TemplateFeature {
    pub fn parse(v: &Value, tags: &Tags) -> Option<TemplateFeature> {
        let mut templates = Vec::new();
        for e in v["templates"].as_array()? {
            let rotations = match e["data"].get("rotations").and_then(Value::as_array) {
                Some(a) => a
                    .iter()
                    .filter_map(Value::as_str)
                    .map(Rotation::from_name)
                    .collect(),
                None => Rotation::ALL.to_vec(),
            };
            templates.push((
                e["data"]["id"].as_str()?.to_string(),
                e["weight"].as_i64()? as i32,
                rotations,
            ));
        }
        let total = templates.iter().map(|t| t.1).sum();
        Some(TemplateFeature {
            templates,
            total,
            processors: v
                .get("processors")
                .map(|p| processors(p, tags))
                .unwrap_or_default(),
        })
    }

    /// `TemplateFeature.place`.
    pub fn place(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        let mut sel = random.next_int_bound(self.total);
        let mut entry = &self.templates[0];
        for t in &self.templates {
            sel -= t.1;
            if sel < 0 {
                entry = t;
                break;
            }
        }
        let rotation = entry.2[random.next_int_bound(entry.2.len() as i32) as usize];
        let Some(tpl) = template::template(&entry.0) else {
            return false;
        };
        // `getRotatedOffset`: the rotated negative axis direction scaled by half the template size.
        let rotate = |d: Dir| match rotation {
            Rotation::None => d,
            Rotation::Cw90 => d.clockwise(),
            Rotation::Cw180 => d.opposite(),
            Rotation::Ccw90 => d.counter_clockwise(),
        };
        let ox = rotate(Dir::West).step();
        let oz = rotate(Dir::North).step();
        let (hx, hz) = (tpl.size.0 / 2, tpl.size.2 / 2);
        let pos = (
            origin.0 + ox.0 * hx + oz.0 * hz,
            origin.1,
            origin.2 + ox.2 * hx + oz.2 * hz,
        );
        let settings = PlaceSettings {
            rotation,
            mirror: Mirror::None,
            pivot: (0, 0, 0),
            processors: &self.processors,
            clip: BoundingBox::new(i32::MIN, i32::MIN, i32::MIN, i32::MAX, i32::MAX, i32::MAX),
            liquid: Liquid::ApplyWaterlogging,
            known_shape: false,
        };
        place::place_template_with(r, tags(), env.seed, &tpl, pos, pos, &settings, random, true)
    }
}

pub struct Fossil {
    fossils: Vec<String>,
    overlays: Vec<String>,
    fossil_processors: Vec<Proc>,
    overlay_processors: Vec<Proc>,
    max_empty_corners: i32,
}

impl Fossil {
    pub fn parse(v: &Value, tags: &Tags) -> Option<Fossil> {
        let list = |k: &str| -> Option<Vec<String>> {
            v[k].as_array()?
                .iter()
                .map(|s| Some(s.as_str()?.to_string()))
                .collect()
        };
        let (fossils, overlays) = (list("fossil_structures")?, list("overlay_structures")?);
        if fossils.is_empty() || fossils.len() != overlays.len() {
            return None;
        }
        Some(Fossil {
            fossils,
            overlays,
            fossil_processors: processors(&v["fossil_processors"], tags),
            overlay_processors: processors(&v["overlay_processors"], tags),
            max_empty_corners: v["max_empty_corners_allowed"].as_i64()? as i32,
        })
    }

    /// `FossilFeature.place`.
    pub fn place(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        let rotation = Rotation::ALL[random.next_int_bound(4) as usize];
        let index = random.next_int_bound(self.fossils.len() as i32) as usize;
        let (Some(base), Some(overlay)) = (
            template::template(&self.fossils[index]),
            template::template(&self.overlays[index]),
        ) else {
            return false;
        };
        let (cx, cz) = (origin.0 >> 4, origin.2 >> 4);
        let max_y = r.min_y + r.height - 1;
        let clip = BoundingBox::new(
            cx * 16 - 16,
            r.min_y,
            cz * 16 - 16,
            cx * 16 + 15 + 16,
            max_y,
            cz * 16 + 15 + 16,
        );
        let (sx, sz) = match rotation {
            Rotation::Cw90 | Rotation::Ccw90 => (base.size.2, base.size.0),
            _ => (base.size.0, base.size.2),
        };
        let low = (origin.0 - sx / 2, origin.1, origin.2 - sz / 2);
        let mut lowest = origin.1;
        for xs in 0..sx {
            for zs in 0..sz {
                lowest = lowest.min(r.height(super::Hm::OceanFloorWg, low.0 + xs, low.2 + zs));
            }
        }
        let target_y = (lowest - 15 - random.next_int_bound(10)).max(r.min_y + 10);
        let target = template::zero_position_with_transform(
            (low.0, target_y, low.2),
            Mirror::None,
            rotation,
            base.size.0,
            base.size.2,
        );
        let bb = base.bounding_box(target, rotation, (0, 0, 0), Mirror::None);
        let mut empty = 0;
        for x in [bb.min_x, bb.max_x] {
            for y in [bb.min_y, bb.max_y] {
                for z in [bb.min_z, bb.max_z] {
                    let s = r.get(x, y, z);
                    if is_air(s) || is(s, "minecraft:lava") || is(s, "minecraft:water") {
                        empty += 1;
                    }
                }
            }
        }
        if empty > self.max_empty_corners {
            return false;
        }
        let tags = tags();
        let settings = PlaceSettings {
            rotation,
            mirror: Mirror::None,
            pivot: (0, 0, 0),
            processors: &self.fossil_processors,
            clip,
            liquid: Liquid::ApplyWaterlogging,
            known_shape: false,
        };
        place::place_template_with(
            r, tags, env.seed, &base, target, target, &settings, random, true,
        );
        let settings = PlaceSettings {
            processors: &self.overlay_processors,
            ..settings
        };
        place::place_template_with(
            r, tags, env.seed, &overlay, target, target, &settings, random, true,
        );
        true
    }
}

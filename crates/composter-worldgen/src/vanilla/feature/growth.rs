//! `VinesFeature` and `MultifaceGrowthFeature` (glow lichen), including the
//! `MultifaceSpreader` they use.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::Value;

use super::bu::*;
use super::{DecoRandom, Pos, Region, Tags};
use crate::vanilla::random::RandomSource;

/// `Util.shuffle`.
fn shuffle<T>(list: &mut [T], random: &mut DecoRandom) {
    let mut i = list.len();
    while i > 1 {
        let swap_to = random.next_int_bound(i as i32) as usize;
        list.swap(i - 1, swap_to);
        i -= 1;
    }
}

/// `MultifaceBlock.canAttachTo(level, direction, neighbourPos, neighbourState)`.
fn can_attach_to(r: &Region, dir: Dir, neighbour: Pos) -> bool {
    can_attach_multiface(r.get(neighbour.0, neighbour.1, neighbour.2), dir.opposite())
}

pub fn place_vines(r: &mut Region, origin: Pos) -> bool {
    if !is_air(r.get(origin.0, origin.1, origin.2)) {
        return false;
    }
    for d in Dir::ALL {
        if d != Dir::Down && can_attach_to(r, d, offset(origin, d)) {
            let s = with(st("minecraft:vine"), d.name(), "true");
            r.set(origin.0, origin.1, origin.2, s);
            return true;
        }
    }
    false
}

pub struct Multiface {
    block: &'static str,
    search_range: i32,
    floor: bool,
    ceiling: bool,
    wall: bool,
    chance_of_spreading: f32,
    can_be_placed_on: Arc<HashSet<u16>>,
}

fn has_face(s: u16, d: Dir) -> bool {
    prop(s, d.name()) == Some("true")
}

fn air_or_water(s: u16) -> bool {
    is_air(s) || is(s, "minecraft:water")
}

impl Multiface {
    pub fn parse(v: &Value, tags: &Tags) -> Option<Multiface> {
        let b = v["block"].as_str()?;
        if b != "minecraft:glow_lichen" && b != "minecraft:sculk_vein" {
            return None;
        }
        let flag = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
        Some(Multiface {
            block: if b == "minecraft:sculk_vein" { "minecraft:sculk_vein" } else { "minecraft:glow_lichen" },
            search_range: v.get("search_range").and_then(Value::as_i64).unwrap_or(10) as i32,
            floor: flag("can_place_on_floor"),
            ceiling: flag("can_place_on_ceiling"),
            wall: flag("can_place_on_wall"),
            chance_of_spreading: v
                .get("chance_of_spreading")
                .and_then(Value::as_f64)
                .unwrap_or(0.5) as f32,
            can_be_placed_on: tags.holder_set(&v["can_be_placed_on"])?,
        })
    }

    fn valid_directions(&self) -> Vec<Dir> {
        let mut v = Vec::new();
        if self.ceiling {
            v.push(Dir::Up);
        }
        if self.floor {
            v.push(Dir::Down);
        }
        if self.wall {
            v.extend(Dir::HORIZONTAL);
        }
        v
    }

    /// `MultifaceBlock.isValidStateForPlacement`.
    fn valid_for_placement(&self, r: &Region, old: u16, pos: Pos, d: Dir) -> bool {
        if !(is(old, self.block) && has_face(old, d)) {
            return can_attach_to(r, d, offset(pos, d));
        }
        false
    }

    /// `MultifaceBlock.getStateForPlacement`.
    fn state_for_placement(&self, r: &Region, old: u16, pos: Pos, d: Dir) -> Option<u16> {
        if !self.valid_for_placement(r, old, pos, d) {
            return None;
        }
        let new = if is(old, self.block) {
            old
        } else if water_source(old) {
            with_bool(st(self.block), "waterlogged", true)
        } else {
            st(self.block)
        };
        Some(with_bool(new, d.name(), true))
    }

    /// `DefaultSpreaderConfig.canSpreadInto`.
    fn can_spread_into(&self, r: &Region, to: (Pos, Dir)) -> bool {
        let existing = r.get(to.0.0, to.0.1, to.0.2);
        let replaceable = is_air(existing)
            || is(existing, self.block)
            || (is(existing, "minecraft:water") && water_source(existing));
        replaceable && self.valid_for_placement(r, existing, to.0, to.1)
    }

    /// `MultifaceSpreader.spreadFromFaceTowardRandomDirection` (postProcess is irrelevant here).
    fn spread_from_face(
        &self,
        r: &mut Region,
        state: u16,
        pos: Pos,
        from: Dir,
        random: &mut DecoRandom,
    ) {
        let mut dirs = Dir::ALL;
        shuffle(&mut dirs, random);
        for spread in dirs {
            if spread.axis_max().0 == from.axis_max().0 {
                continue;
            }
            if !(has_face(state, from) && !has_face(state, spread)) {
                continue;
            }
            let candidates = [
                (pos, spread),
                (offset(pos, spread), from),
                (offset(offset(pos, spread), from), spread.opposite()),
            ];
            let Some(target) = candidates.into_iter().find(|c| self.can_spread_into(r, *c)) else {
                continue;
            };
            let old = r.get(target.0.0, target.0.1, target.0.2);
            if let Some(ns) = self.state_for_placement(r, old, target.0, target.1)
                && r.set(target.0.0, target.0.1, target.0.2, ns)
            {
                return;
            }
        }
    }

    fn place_growth_if_possible(
        &self,
        r: &mut Region,
        pos: Pos,
        old: u16,
        random: &mut DecoRandom,
        dirs: &[Dir],
    ) -> bool {
        for &d in dirs {
            let n = offset(pos, d);
            if self.can_be_placed_on.contains(&block(r.get(n.0, n.1, n.2))) {
                let Some(new) = self.state_for_placement(r, old, pos, d) else {
                    return false;
                };
                r.set(pos.0, pos.1, pos.2, new);
                if random.next_float() < self.chance_of_spreading {
                    if self.block == "minecraft:sculk_vein" {
                        super::sculk::spread_from_face_toward_random_direction(r, new, pos, d, random);
                    } else {
                        self.spread_from_face(r, new, pos, d, random);
                    }
                }
                return true;
            }
        }
        false
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        if !air_or_water(r.get(origin.0, origin.1, origin.2)) {
            return false;
        }
        let mut dirs = self.valid_directions();
        shuffle(&mut dirs, random);
        let old = r.get(origin.0, origin.1, origin.2);
        if self.place_growth_if_possible(r, origin, old, random, &dirs) {
            return true;
        }
        for &search in &dirs {
            let mut placement: Vec<Dir> = self
                .valid_directions()
                .into_iter()
                .filter(|d| *d != search.opposite())
                .collect();
            shuffle(&mut placement, random);
            for _ in 0..self.search_range {
                let pos = offset(origin, search);
                let state = r.get(pos.0, pos.1, pos.2);
                if !air_or_water(state) && !is(state, self.block) {
                    break;
                }
                if self.place_growth_if_possible(r, pos, state, random, &placement) {
                    return true;
                }
            }
        }
        false
    }
}

// ---------------------------------------------------------------- pale moss carpet

const WALL_SIDES: [Dir; 4] = [Dir::North, Dir::East, Dir::South, Dir::West];

/// `MossyCarpetBlock.getUpdatedState`.
fn mossy_updated_state(r: &Region, mut state: u16, pos: Pos, mut create_sides: bool) -> u16 {
    let carpet = "minecraft:pale_moss_carpet";
    let base = prop(state, "bottom") == Some("true");
    create_sides |= base;
    let mut above: Option<u16> = None;
    let mut below: Option<u16> = None;
    for d in WALL_SIDES {
        let key = d.name();
        let mut side = if can_attach_to(r, d, offset(pos, d)) {
            if create_sides { "low" } else { prop(state, key).unwrap_or("none") }
        } else {
            "none"
        };
        if side == "low" {
            let a = *above.get_or_insert_with(|| r.get(pos.0, pos.1 + 1, pos.2));
            if is(a, carpet) && prop(a, key) != Some("none") && prop(a, "bottom") != Some("true") {
                side = "tall";
            }
            if !base {
                let b = *below.get_or_insert_with(|| r.get(pos.0, pos.1 - 1, pos.2));
                if is(b, carpet) && prop(b, key) == Some("none") {
                    side = "none";
                }
            }
        }
        state = with(state, key, side);
    }
    state
}

fn mossy_has_faces(s: u16) -> bool {
    prop(s, "bottom") == Some("true") || WALL_SIDES.iter().any(|d| prop(s, d.name()) != Some("none"))
}

/// `MossyCarpetBlock.placeAt` with the `WorldGenRegion` random (`SimpleBlockFeature`).
pub fn place_mossy_carpet(r: &mut Region, pos: Pos) {
    let carpet = st("minecraft:pale_moss_carpet");
    let adjusted = mossy_updated_state(r, carpet, pos, true);
    r.set(pos.0, pos.1, pos.2, adjusted);
    // createTopperWithSideChance(level, pos, random::nextBoolean)
    let above_pos = (pos.0, pos.1 + 1, pos.2);
    let prev = r.get(above_pos.0, above_pos.1, above_pos.2);
    let carpet_above = is(prev, "minecraft:pale_moss_carpet");
    let topper = if (!carpet_above || prop(prev, "bottom") != Some("true")) && (carpet_above || replaceable(prev)) {
        let mut a = mossy_updated_state(r, with(carpet, "bottom", "false"), above_pos, true);
        for d in WALL_SIDES {
            if prop(a, d.name()) != Some("none") {
                let keep = r.level_random.as_mut().expect("region random").next_boolean();
                if !keep {
                    a = with(a, d.name(), "none");
                }
            }
        }
        (mossy_has_faces(a) && a != prev).then_some(a)
    } else {
        None
    };
    if let Some(t) = topper {
        r.set(above_pos.0, above_pos.1, above_pos.2, t);
        let bottom = mossy_updated_state(r, adjusted, pos, true);
        r.set(pos.0, pos.1, pos.2, bottom);
    }
}

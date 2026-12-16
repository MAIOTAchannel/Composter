//! `SculkPatchFeature`, `SculkSpreader` (world generation variant), `SculkBlock` / `SculkVeinBlock`
//! behaviour and the sculk vein `MultifaceSpreader`.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use serde_json::Value;

use super::bu::*;
use super::{DecoRandom, Pos, Region};
use crate::vanilla::random::RandomSource;

fn shuffle<T>(list: &mut [T], random: &mut DecoRandom) {
    let mut i = list.len();
    while i > 1 {
        let swap_to = random.next_int_bound(i as i32) as usize;
        list.swap(i - 1, swap_to);
        i -= 1;
    }
}

fn at(r: &Region, p: Pos) -> u16 {
    r.get(p.0, p.1, p.2)
}

fn has_face(s: u16, d: Dir) -> bool {
    prop(s, d.name()) == Some("true")
}

fn is_vein(s: u16) -> bool {
    is(s, "minecraft:sculk_vein")
}

fn dist_manhattan(a: Pos, b: Pos) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs() + (a.2 - b.2).abs()
}

fn dist_sqr(a: Pos, b: Pos) -> i64 {
    let (dx, dy, dz) = ((a.0 - b.0) as i64, (a.1 - b.1) as i64, (a.2 - b.2) as i64);
    dx * dx + dy * dy + dz * dz
}

fn replaceable_world_gen() -> &'static Arc<HashSet<u16>> {
    static T: OnceLock<Arc<HashSet<u16>>> = OnceLock::new();
    T.get_or_init(|| tag("minecraft:sculk_replaceable_world_gen"))
}

fn replaceable_normal() -> &'static Arc<HashSet<u16>> {
    static T: OnceLock<Arc<HashSet<u16>>> = OnceLock::new();
    T.get_or_init(|| tag("minecraft:sculk_replaceable"))
}

// ---------------------------------------------------------------- the vein spreader

#[derive(Clone, Copy)]
enum SpreadType {
    SamePosition,
    SamePlane,
    WrapAround,
}

const SPREAD_ORDER: [SpreadType; 3] = [SpreadType::SamePosition, SpreadType::SamePlane, SpreadType::WrapAround];

fn spread_pos(t: SpreadType, pos: Pos, spread_dir: Dir, from: Dir) -> (Pos, Dir) {
    match t {
        SpreadType::SamePosition => (pos, spread_dir),
        SpreadType::SamePlane => (offset(pos, spread_dir), from),
        SpreadType::WrapAround => (offset(offset(pos, spread_dir), from), spread_dir.opposite()),
    }
}

/// `MultifaceBlock.isValidStateForPlacement` for the sculk vein.
fn valid_for_placement(r: &Region, old: u16, pos: Pos, d: Dir) -> bool {
    if is_vein(old) && has_face(old, d) {
        return false;
    }
    let n = offset(pos, d);
    can_attach_multiface(at(r, n), d.opposite())
}

/// `MultifaceBlock.getStateForPlacement`.
pub fn state_for_placement(r: &Region, old: u16, pos: Pos, d: Dir) -> Option<u16> {
    if !valid_for_placement(r, old, pos, d) {
        return None;
    }
    let new = if is_vein(old) {
        old
    } else if water_source(old) {
        with_bool(st("minecraft:sculk_vein"), "waterlogged", true)
    } else {
        st("minecraft:sculk_vein")
    };
    Some(with_bool(new, d.name(), true))
}

/// `SculkVeinSpreaderConfig.stateCanBeReplaced` + `canSpreadInto`.
fn can_spread_into(r: &Region, source: Pos, to: (Pos, Dir)) -> bool {
    let (pos, face) = to;
    let existing = at(r, pos);
    let against = at(r, offset(pos, face));
    if is(against, "minecraft:sculk") || is(against, "minecraft:sculk_catalyst") || is(against, "minecraft:moving_piston") {
        return false;
    }
    if dist_manhattan(source, pos) == 2 {
        let n = offset(source, face.opposite());
        if face_sturdy(at(r, n), face) {
            return false;
        }
    }
    if has_fluid(existing) && !fluid_water(existing) {
        return false;
    }
    if is_tag(existing, "minecraft:fire") {
        return false;
    }
    let ok = replaceable(existing) || is_air(existing) || is_vein(existing) || (is(existing, "minecraft:water") && water_source(existing));
    ok && valid_for_placement(r, existing, pos, face)
}

fn spread_from_face_toward_direction(r: &mut Region, state: u16, pos: Pos, from: Dir, spread: Dir, order: &[SpreadType]) -> bool {
    if spread.axis_max().0 == from.axis_max().0 {
        return false;
    }
    if !(!is_vein(state) || (has_face(state, from) && !has_face(state, spread))) {
        return false;
    }
    for &t in order {
        let sp = spread_pos(t, pos, spread, from);
        if can_spread_into(r, pos, sp) {
            let old = at(r, sp.0);
            return match state_for_placement(r, old, sp.0, sp.1) {
                Some(ns) => r.set(sp.0.0, sp.0.1, sp.0.2, ns),
                None => false,
            };
        }
    }
    false
}

/// `MultifaceSpreader.spreadAll` of the sculk vein: the number of blocks placed.
fn spread_all(r: &mut Region, state: u16, pos: Pos) -> i64 {
    spread_all_with(r, state, pos, &SPREAD_ORDER)
}

/// `spreadAll` with an explicit spread order (`sameSpaceSpreader` only uses `SAME_POSITION`).
fn spread_all_with(r: &mut Region, state: u16, pos: Pos, order: &[SpreadType]) -> i64 {
    let mut total = 0;
    for face in Dir::ALL {
        if !(!is_vein(state) || has_face(state, face)) {
            continue;
        }
        for spread in Dir::ALL {
            if spread_from_face_toward_direction(r, state, pos, face, spread, order) {
                total += 1;
            }
        }
    }
    total
}

/// `spreadFromFaceTowardRandomDirection` (used by the `sculk_vein` growth feature).
pub fn spread_from_face_toward_random_direction(r: &mut Region, state: u16, pos: Pos, from: Dir, random: &mut DecoRandom) {
    let mut dirs = Dir::ALL;
    shuffle(&mut dirs, random);
    for d in dirs {
        if spread_from_face_toward_direction(r, state, pos, from, d, &SPREAD_ORDER) {
            return;
        }
    }
}

// ---------------------------------------------------------------- sculk behaviour

#[derive(Clone, Copy, PartialEq)]
enum Behaviour {
    Sculk,
    Vein,
    Default,
}

fn behaviour(s: u16) -> Behaviour {
    if is(s, "minecraft:sculk") {
        Behaviour::Sculk
    } else if is_vein(s) {
        Behaviour::Vein
    } else {
        Behaviour::Default
    }
}

fn is_sculk_behaviour(s: u16) -> bool {
    behaviour(s) != Behaviour::Default
}

struct Cursor {
    pos: Pos,
    charge: i32,
    update_delay: i32,
    decay_delay: i32,
    /// `ChargeCursor.facings`: `None` until the cursor moves onto a sculk block, then
    /// `MultifaceBlock.availableFaces` of that block (in `Direction` order).
    facings: Option<Vec<Dir>>,
}

/// `SculkVeinBlock.regrow`.
fn regrow(r: &mut Region, pos: Pos, existing: u16, faces: &[Dir]) -> bool {
    let mut new = st("minecraft:sculk_vein");
    let mut any = false;
    for &f in faces {
        if can_attach_multiface(at(r, offset(pos, f)), f.opposite()) {
            new = with_bool(new, f.name(), true);
            any = true;
        }
    }
    if !any {
        return false;
    }
    if has_fluid(existing) {
        new = with_bool(new, "waterlogged", true);
    }
    r.set(pos.0, pos.1, pos.2, new);
    true
}

/// `SculkBehaviour.attemptSpreadVein` (the `DEFAULT` override and the interface default).
fn attempt_spread_vein(r: &mut Region, b: Behaviour, state: u16, pos: Pos, facings: &Option<Vec<Dir>>) -> bool {
    if b == Behaviour::Default {
        match facings {
            None => return spread_all_with(r, at(r, pos), pos, &[SpreadType::SamePosition]) > 0,
            Some(f) if !f.is_empty() => {
                return (is_air(state) || water_source(state)) && regrow(r, pos, state, f);
            }
            Some(_) => {}
        }
    }
    spread_all(r, state, pos) > 0
}

struct Spreader {
    growth_spawn_cost: i32,
    no_growth_radius: i32,
    charge_decay_rate: i32,
    additional_decay_rate: i32,
    cursors: Vec<Cursor>,
}

fn vein_on_discharged(r: &mut Region, mut state: u16, pos: Pos) {
    if !is_vein(state) {
        return;
    }
    for d in Dir::ALL {
        if has_face(state, d) && is(at(r, offset(pos, d)), "minecraft:sculk") {
            state = with_bool(state, d.name(), false);
        }
    }
    if !Dir::ALL.iter().any(|d| has_face(state, *d)) {
        state = if has_fluid(at(r, pos)) { st("minecraft:water") } else { st("minecraft:air") };
    }
    r.set(pos.0, pos.1, pos.2, state);
}

fn on_discharged(r: &mut Region, b: Behaviour, state: u16, pos: Pos) {
    if b == Behaviour::Vein {
        vein_on_discharged(r, state, pos);
    }
}

fn can_place_growth(r: &Region, pos: Pos) -> bool {
    let above = at(r, (pos.0, pos.1 + 1, pos.2));
    if !(is_air(above) || (is(above, "minecraft:water") && fluid_water(above))) {
        return false;
    }
    let mut count = 0;
    for y in pos.1..=pos.1 + 2 {
        for z in pos.2 - 4..=pos.2 + 4 {
            for x in pos.0 - 4..=pos.0 + 4 {
                let s = at(r, (x, y, z));
                if is(s, "minecraft:sculk_sensor") || is(s, "minecraft:sculk_shrieker") {
                    count += 1;
                    if count > 2 {
                        return false;
                    }
                }
            }
        }
    }
    true
}

fn decay_penalty(sp: &Spreader, pos: Pos, origin: Pos, charge: i32) -> i32 {
    let no_growth = sp.no_growth_radius;
    let d = (dist_sqr(pos, origin) as f64).sqrt() as f32 - no_growth as f32;
    let outer = d * d;
    let max_reach = (24 - no_growth) * (24 - no_growth);
    let factor = (outer / max_reach as f32).min(1.0f32);
    1.max((charge as f32 * factor * 0.5f32) as i32)
}

impl Spreader {
    fn use_charge(&self, r: &mut Region, b: Behaviour, cursor: &Cursor, origin: Pos, random: &mut DecoRandom, spread_veins: bool) -> i32 {
        match b {
            Behaviour::Default => {
                if cursor.decay_delay > 0 { cursor.charge } else { 0 }
            }
            Behaviour::Sculk => {
                let charge = cursor.charge;
                if charge != 0 && random.next_int_bound(self.charge_decay_rate) == 0 {
                    let pos = cursor.pos;
                    let close = dist_sqr(pos, origin) < (self.no_growth_radius as i64) * (self.no_growth_radius as i64);
                    if !close && can_place_growth(r, pos) {
                        let cost = self.growth_spawn_cost;
                        if random.next_int_bound(cost) < charge {
                            let gp = (pos.0, pos.1 + 1, pos.2);
                            let mut s = if random.next_int_bound(11) == 0 {
                                with_bool(st("minecraft:sculk_shrieker"), "can_summon", true)
                            } else {
                                st("minecraft:sculk_sensor")
                            };
                            if has_prop(s, "waterlogged") && has_fluid(at(r, gp)) {
                                s = with_bool(s, "waterlogged", true);
                            }
                            r.set(gp.0, gp.1, gp.2, s);
                        }
                        0.max(charge - cost)
                    } else if random.next_int_bound(self.additional_decay_rate) != 0 {
                        charge
                    } else {
                        charge - if close { 1 } else { decay_penalty(self, pos, origin, charge) }
                    }
                } else {
                    charge
                }
            }
            Behaviour::Vein => {
                if spread_veins && self.attempt_place_sculk(r, cursor.pos, random) {
                    cursor.charge - 1
                } else if random.next_int_bound(self.charge_decay_rate) == 0 {
                    (cursor.charge as f32 * 0.5f32).floor() as i32
                } else {
                    cursor.charge
                }
            }
        }
    }

    fn attempt_place_sculk(&self, r: &mut Region, pos: Pos, random: &mut DecoRandom) -> bool {
        let state = at(r, pos);
        let mut dirs = Dir::ALL;
        shuffle(&mut dirs, random);
        for support in dirs {
            if !has_face(state, support) {
                continue;
            }
            let sp = offset(pos, support);
            if replaceable_world_gen().contains(&block(at(r, sp))) {
                let sculk = st("minecraft:sculk");
                r.set(sp.0, sp.1, sp.2, sculk);
                spread_all(r, sculk, sp);
                let skip = support.opposite();
                for d in Dir::ALL {
                    if d != skip {
                        let vp = offset(sp, d);
                        let s = at(r, vp);
                        if is_vein(s) {
                            vein_on_discharged(r, s, vp);
                        }
                    }
                }
                return true;
            }
        }
        false
    }

    fn update_cursors(&mut self, r: &mut Region, origin: Pos, random: &mut DecoRandom, spread_veins: bool) {
        if self.cursors.is_empty() {
            return;
        }
        let cursors = std::mem::take(&mut self.cursors);
        let mut processed = Vec::new();
        for mut c in cursors {
            if (c.pos.0 - origin.0).abs().max((c.pos.1 - origin.1).abs()).max((c.pos.2 - origin.2).abs()) > 1024 {
                continue;
            }
            self.update(&mut c, r, origin, random, spread_veins);
            if c.charge > 0 {
                processed.push(c);
            }
        }
        self.cursors = processed;
    }

    fn update(&self, c: &mut Cursor, r: &mut Region, origin: Pos, random: &mut DecoRandom, spread_veins: bool) {
        if c.charge <= 0 {
            return;
        }
        if c.update_delay > 0 {
            c.update_delay -= 1;
            return;
        }
        let mut state = at(r, c.pos);
        let mut b = behaviour(state);
        if spread_veins && attempt_spread_vein(r, b, state, c.pos, &c.facings) && b != Behaviour::Sculk {
            state = at(r, c.pos);
            b = behaviour(state);
        }
        c.charge = self.use_charge(r, b, c, origin, random, spread_veins);
        if c.charge <= 0 {
            on_discharged(r, b, state, c.pos);
            return;
        }
        match valid_movement_pos(r, c.pos, random, origin) {
            Some(t) => {
                on_discharged(r, b, state, c.pos);
                c.pos = t;
                let now = at(r, t);
                if is_sculk_behaviour(now) {
                    c.facings = Some(Dir::ALL.into_iter().filter(|d| has_face(now, *d)).collect());
                }
            }
            None => {
                on_discharged(r, b, state, c.pos);
                c.charge = 0;
                return;
            }
        }
        c.decay_delay = match b {
            Behaviour::Default => 0.max(c.decay_delay - 1),
            _ => 1,
        };
        c.update_delay = 1;
    }
}

fn non_corner_offsets() -> &'static Vec<Pos> {
    static T: OnceLock<Vec<Pos>> = OnceLock::new();
    T.get_or_init(|| {
        let mut v = Vec::new();
        for z in -1..=1 {
            for y in -1..=1 {
                for x in -1..=1 {
                    if (x == 0 || y == 0 || z == 0) && (x, y, z) != (0, 0, 0) {
                        v.push((x, y, z));
                    }
                }
            }
        }
        v
    })
}

fn has_substrate_access(r: &Region, state: u16, pos: Pos) -> bool {
    if !is_vein(state) {
        return false;
    }
    Dir::ALL.iter().any(|d| has_face(state, *d) && replaceable_normal().contains(&block(at(r, offset(pos, *d)))))
}

fn unobstructed(r: &Region, from: Pos, d: Dir) -> bool {
    !face_sturdy(at(r, offset(from, d)), d.opposite())
}

fn movement_unobstructed(r: &Region, from: Pos, to: Pos) -> bool {
    if dist_manhattan(from, to) == 1 {
        return true;
    }
    let (dx, dy, dz) = (to.0 - from.0, to.1 - from.1, to.2 - from.2);
    let dir_x = if dx < 0 { Dir::West } else { Dir::East };
    let dir_y = if dy < 0 { Dir::Down } else { Dir::Up };
    let dir_z = if dz < 0 { Dir::North } else { Dir::South };
    if dx == 0 {
        unobstructed(r, from, dir_y) || unobstructed(r, from, dir_z)
    } else if dy == 0 {
        unobstructed(r, from, dir_x) || unobstructed(r, from, dir_z)
    } else {
        unobstructed(r, from, dir_x) || unobstructed(r, from, dir_y)
    }
}

fn valid_movement_pos(r: &Region, pos: Pos, random: &mut DecoRandom, origin: Pos) -> Option<Pos> {
    let mut offsets = non_corner_offsets().clone();
    shuffle(&mut offsets, random);
    let mut result = pos;
    for o in offsets {
        let n = (pos.0 + o.0, pos.1 + o.1, pos.2 + o.2);
        let d2 = (origin.0 - n.0).pow(2) + (origin.2 - n.2).pow(2);
        if d2 <= 144 {
            let t = at(r, n);
            if is_sculk_behaviour(t) && movement_unobstructed(r, pos, n) {
                result = n;
                if has_substrate_access(r, t, n) {
                    break;
                }
            }
        }
    }
    if result == pos { None } else { Some(result) }
}

// ---------------------------------------------------------------- the feature

pub struct SculkPatch {
    charge_count: i32,
    amount_per_charge: i32,
    spread_attempts: i32,
    growth_rounds: i32,
    spread_rounds: i32,
}

impl SculkPatch {
    pub fn parse(v: &Value) -> Option<SculkPatch> {
        let i = |k: &str| v[k].as_i64().map(|x| x as i32);
        Some(SculkPatch {
            charge_count: i("charge_count")?,
            amount_per_charge: i("amount_per_charge")?,
            spread_attempts: i("spread_attempts")?,
            growth_rounds: i("growth_rounds")?,
            spread_rounds: i("spread_rounds")?,
        })
    }

    fn can_spread_from(r: &Region, origin: Pos) -> bool {
        let start = at(r, origin);
        if is_sculk_behaviour(start) {
            return true;
        }
        if !is_air(start) && (!is(start, "minecraft:water") || !water_source(start)) {
            return false;
        }
        Dir::ALL.iter().any(|d| {
            let n = offset(origin, *d);
            composter_data::blocks::is_solid_full_cube(composter_world::BlockState(at(r, n) as u32))
        })
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        if !Self::can_spread_from(r, origin) {
            return false;
        }
        let mut sp = Spreader { growth_spawn_cost: 50, no_growth_radius: 1, charge_decay_rate: 5, additional_decay_rate: 10, cursors: Vec::new() };
        let total = self.spread_rounds + self.growth_rounds;
        for round in 0..total {
            for _ in 0..self.charge_count {
                let mut charge = self.amount_per_charge;
                while charge > 0 {
                    let cur = charge.min(1000);
                    if sp.cursors.len() < 32 {
                        sp.cursors.push(Cursor { pos: origin, charge: cur, update_delay: 0, decay_delay: 1, facings: None });
                    }
                    charge -= cur;
                }
            }
            let spread_veins = round < self.spread_rounds;
            for _ in 0..self.spread_attempts {
                sp.update_cursors(r, origin, random, spread_veins);
            }
            sp.cursors.clear();
        }
        true
    }
}

//! Smaller placed features: underwater magma, block blobs (forest rocks), bamboo, blue ice,
//! ice spikes, chorus plants, end islands, end gateways, icebergs, vegetation patches and root
//! systems.

use std::collections::HashSet;
use std::sync::Arc;

use composter_nbt::{Compound, Tag};
use serde_json::Value;

use super::bu::*;
use super::providers::StateProvider;
use super::tree::JSet;
use super::{DecoRandom, Env, Hm, Placed, Pos, Pred, Region, Tags};
use crate::vanilla::provider::IntP;
use crate::vanilla::random::RandomSource;
use crate::vanilla::settings::block_state;

pub enum Extra {
    UnderwaterMagma { floor_search_range: i32, radius: i32, probability: f32 },
    BlockBlob { state: u16, can_place_on: Pred },
    Bamboo { probability: f32 },
    BlueIce,
    Spike { state: u16, can_place_on: Pred, can_replace: Pred },
    ChorusPlant,
    EndIsland,
    EndGateway { exit: Option<Pos>, exact: bool },
    Iceberg { state: u16 },
    VegetationPatch(Box<VegetationPatch>),
    RootSystem(Box<RootSystem>),
}

pub fn parse(ty: &str, v: &Value, tags: &Tags) -> Option<Extra> {
    Some(match ty {
        "underwater_magma" => Extra::UnderwaterMagma {
            floor_search_range: v["floor_search_range"].as_i64()? as i32,
            radius: v["placement_radius_around_floor"].as_i64()? as i32,
            probability: v["placement_probability_per_valid_position"].as_f64()? as f32,
        },
        "block_blob" => Extra::BlockBlob { state: block_state(&v["state"]), can_place_on: Pred::parse(&v["can_place_on"], tags)? },
        "bamboo" => Extra::Bamboo { probability: v["probability"].as_f64()? as f32 },
        "blue_ice" => Extra::BlueIce,
        "spike" => Extra::Spike {
            state: block_state(&v["state"]),
            can_place_on: Pred::parse(&v["can_place_on"], tags)?,
            can_replace: Pred::parse(&v["can_replace"], tags)?,
        },
        "chorus_plant" => Extra::ChorusPlant,
        "end_island" => Extra::EndIsland,
        "end_gateway" => Extra::EndGateway {
            exit: v.get("exit").and_then(Value::as_array).map(|a| {
                (a[0].as_i64().unwrap_or(0) as i32, a[1].as_i64().unwrap_or(0) as i32, a[2].as_i64().unwrap_or(0) as i32)
            }),
            exact: v.get("exact").and_then(Value::as_bool).unwrap_or(false),
        },
        "iceberg" => Extra::Iceberg { state: block_state(&v["state"]) },
        "vegetation_patch" => Extra::VegetationPatch(Box::new(VegetationPatch::parse(v, tags, false)?)),
        "waterlogged_vegetation_patch" => Extra::VegetationPatch(Box::new(VegetationPatch::parse(v, tags, true)?)),
        "root_system" => Extra::RootSystem(Box::new(RootSystem::parse(v, tags)?)),
        _ => return None,
    })
}

impl Extra {
    pub fn place(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        match self {
            Extra::UnderwaterMagma { floor_search_range, radius, probability } => {
                place_underwater_magma(r, random, origin, *floor_search_range, *radius, *probability)
            }
            Extra::BlockBlob { state, can_place_on } => place_block_blob(r, random, origin, *state, can_place_on),
            Extra::Bamboo { probability } => place_bamboo(r, random, origin, *probability),
            Extra::BlueIce => place_blue_ice(r, random, origin),
            Extra::Spike { state, can_place_on, can_replace } => place_spike(r, random, origin, *state, can_place_on, can_replace),
            Extra::ChorusPlant => {
                if is_air(r.get(origin.0, origin.1, origin.2)) && is_tag(r.get(origin.0, origin.1 - 1, origin.2), "minecraft:supports_chorus_plant") {
                    generate_chorus_plant(r, origin, random, 8);
                    true
                } else {
                    false
                }
            }
            Extra::EndIsland => place_end_island(r, random, origin),
            Extra::EndGateway { exit, exact } => place_end_gateway(r, origin, *exit, *exact),
            Extra::Iceberg { state } => place_iceberg(r, random, origin, *state),
            Extra::VegetationPatch(f) => f.place(env, r, random, origin),
            Extra::RootSystem(f) => f.place(env, r, random, origin),
        }
    }
}

// ---------------------------------------------------------------- helpers

fn at(p: Pos, dx: i32, dy: i32, dz: i32) -> Pos {
    (p.0 + dx, p.1 + dy, p.2 + dz)
}

fn get(r: &Region, p: Pos) -> u16 {
    r.get(p.0, p.1, p.2)
}

fn put(r: &mut Region, p: Pos, s: u16) {
    r.set(p.0, p.1, p.2, s);
}

fn mth_ceil_f(v: f32) -> i32 {
    let i = v as i32;
    if v > i as f32 { i + 1 } else { i }
}

fn mth_floor_f(v: f32) -> i32 {
    let i = v as i32;
    if v < i as f32 { i - 1 } else { i }
}

/// `Column.scan` floor only (`insideColumn` = water, `validEdge` = not water).
fn water_floor(r: &Region, origin: Pos, range: i32) -> Option<i32> {
    if !is(get(r, origin), "minecraft:water") {
        return None;
    }
    let mut y = origin.1;
    let mut i = 1;
    while i < range && is(r.get(origin.0, y, origin.2), "minecraft:water") {
        y -= 1;
        i += 1;
    }
    if !is(r.get(origin.0, y, origin.2), "minecraft:water") { Some(y) } else { None }
}

// ---------------------------------------------------------------- underwater magma

fn place_underwater_magma(r: &mut Region, random: &mut DecoRandom, origin: Pos, range: i32, radius: i32, probability: f32) -> bool {
    let Some(floor_y) = water_floor(r, origin, range) else { return false };
    let floor = (origin.0, floor_y, origin.2);
    let magma = st("magma_block");
    let mut any = false;
    for z in floor.2 - radius..=floor.2 + radius {
        for y in floor.1 - radius..=floor.1 + radius {
            for x in floor.0 - radius..=floor.0 + radius {
                if !(random.next_float() < probability) {
                    continue;
                }
                let p = (x, y, z);
                let s = get(r, p);
                let visible = |r: &Region, q: Pos, covered: Dir| {
                    let s = get(r, q);
                    let _ = covered;
                    !composter_data::blocks::is_solid_full_cube(composter_world::BlockState(s as u32))
                };
                let valid = if !(is(s, "minecraft:water") || is_air(s)) && !visible(r, at(p, 0, -1, 0), Dir::Up) {
                    Dir::HORIZONTAL.iter().all(|d| !visible(r, offset(p, *d), d.opposite()))
                } else {
                    false
                };
                if valid {
                    put(r, p, magma);
                    any = true;
                }
            }
        }
    }
    any
}

// ---------------------------------------------------------------- block blob

fn place_block_blob(r: &mut Region, random: &mut DecoRandom, origin: Pos, state: u16, can_place_on: &Pred) -> bool {
    let mut origin = origin;
    while origin.1 > r.min_y + 3 && !can_place_on.test(r, at(origin, 0, -1, 0)) {
        origin.1 -= 1;
    }
    if origin.1 <= r.min_y + 3 {
        return false;
    }
    for _ in 0..3 {
        let xr = random.next_int_bound(2);
        let yr = random.next_int_bound(2);
        let zr = random.next_int_bound(2);
        let tr = (xr + yr + zr) as f32 * 0.333f32 + 0.5f32;
        for z in origin.2 - zr..=origin.2 + zr {
            for y in origin.1 - yr..=origin.1 + yr {
                for x in origin.0 - xr..=origin.0 + xr {
                    let d = ((x - origin.0).pow(2) + (y - origin.1).pow(2) + (z - origin.2).pow(2)) as f64;
                    if d <= (tr * tr) as f64 {
                        put(r, (x, y, z), state);
                    }
                }
            }
        }
        let dx = -1 + random.next_int_bound(2);
        let dy = -random.next_int_bound(2);
        let dz = -1 + random.next_int_bound(2);
        origin = at(origin, dx, dy, dz);
    }
    true
}

// ---------------------------------------------------------------- bamboo

fn place_bamboo(r: &mut Region, random: &mut DecoRandom, origin: Pos, probability: f32) -> bool {
    let mut placed = 0;
    let mut bamboo_pos = origin;
    if is_air(get(r, bamboo_pos)) {
        let below = get(r, at(bamboo_pos, 0, -1, 0));
        if is_tag(below, "minecraft:supports_bamboo") {
            let trunk = with(with(with(st("bamboo"), "age", "1"), "leaves", "none"), "stage", "0");
            let final_large = with(with(trunk, "leaves", "large"), "stage", "1");
            let top_large = with(trunk, "leaves", "large");
            let top_small = with(trunk, "leaves", "small");
            let height = random.next_int_bound(12) + 5;
            if random.next_float() < probability {
                let rad = random.next_int_bound(4) + 1;
                for xx in origin.0 - rad..=origin.0 + rad {
                    for zz in origin.2 - rad..=origin.2 + rad {
                        let (xd, zd) = (xx - origin.0, zz - origin.2);
                        if xd * xd + zd * zd <= rad * rad {
                            let p = (xx, r.height(Hm::WorldSurface, xx, zz) - 1, zz);
                            if is_tag(get(r, p), "minecraft:beneath_bamboo_podzol_replaceable") {
                                put(r, p, st("podzol"));
                            }
                        }
                    }
                }
            }
            let mut i = 0;
            while i < height && is_air(get(r, bamboo_pos)) {
                put(r, bamboo_pos, trunk);
                bamboo_pos.1 += 1;
                i += 1;
            }
            if bamboo_pos.1 - origin.1 >= 3 {
                put(r, bamboo_pos, final_large);
                bamboo_pos.1 -= 1;
                put(r, bamboo_pos, top_large);
                bamboo_pos.1 -= 1;
                put(r, bamboo_pos, top_small);
            }
        }
        placed += 1;
    }
    placed > 0
}

// ---------------------------------------------------------------- blue ice

fn place_blue_ice(r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
    if origin.1 > r.sea_level - 1 {
        return false;
    }
    if !is(get(r, origin), "minecraft:water") && !is(get(r, at(origin, 0, -1, 0)), "minecraft:water") {
        return false;
    }
    let found = Dir::ALL.iter().any(|d| *d != Dir::Down && is(get(r, offset(origin, *d)), "minecraft:packed_ice"));
    if !found {
        return false;
    }
    let blue = st("blue_ice");
    put(r, origin, blue);
    for _ in 0..200 {
        let y_off = random.next_int_bound(5) - random.next_int_bound(6);
        let mut xz = 3;
        if y_off < 2 {
            xz += y_off / 2;
        }
        if xz >= 1 {
            let dx = random.next_int_bound(xz) - random.next_int_bound(xz);
            let dz = random.next_int_bound(xz) - random.next_int_bound(xz);
            let p = at(origin, dx, y_off, dz);
            let s = get(r, p);
            if is_air(s)
                || is(s, "minecraft:water")
                || is(s, "minecraft:packed_ice")
                || is(s, "minecraft:ice")
            {
                for d in Dir::ALL {
                    if is(get(r, offset(p, d)), "minecraft:blue_ice") {
                        put(r, p, blue);
                        break;
                    }
                }
            }
        }
    }
    true
}

// ---------------------------------------------------------------- ice spikes

fn place_spike(r: &mut Region, random: &mut DecoRandom, origin: Pos, state: u16, can_place_on: &Pred, can_replace: &Pred) -> bool {
    let mut origin = origin;
    while is_air(get(r, origin)) && origin.1 > r.min_y + 2 {
        origin.1 -= 1;
    }
    if !can_place_on.test(r, origin) {
        return false;
    }
    origin.1 += random.next_int_bound(4);
    let height = random.next_int_bound(4) + 7;
    let width = height / 4 + random.next_int_bound(2);
    if width > 1 && random.next_int_bound(60) == 0 {
        origin.1 += 10 + random.next_int_bound(30);
    }
    for y_off in 0..height {
        let scale = (1.0f32 - y_off as f32 / height as f32) * width as f32;
        let new_width = mth_ceil_f(scale);
        for xo in -new_width..=new_width {
            let dx = xo.abs() as f32 - 0.25f32;
            for zo in -new_width..=new_width {
                let dz = zo.abs() as f32 - 0.25f32;
                if ((xo == 0 && zo == 0) || !(dx * dx + dz * dz > scale * scale))
                    && ((xo != -new_width && xo != new_width && zo != -new_width && zo != new_width) || !(random.next_float() > 0.75f32))
                {
                    let pos = at(origin, xo, y_off, zo);
                    let s = get(r, pos);
                    if is_air(s) || can_replace.test(r, pos) {
                        put(r, pos, state);
                    }
                    if y_off != 0 && new_width > 1 {
                        let neg = at(origin, xo, -y_off, zo);
                        let s = get(r, neg);
                        if is_air(s) || can_replace.test(r, neg) {
                            put(r, neg, state);
                        }
                    }
                }
            }
        }
    }
    let pillar = (width - 1).clamp(0, 1);
    for xo in -pillar..=pillar {
        for zo in -pillar..=pillar {
            let mut cursor = at(origin, xo, -1, zo);
            let mut run = 50;
            if xo.abs() == 1 && zo.abs() == 1 {
                run = random.next_int_bound(5);
            }
            while cursor.1 > 50 {
                let s = get(r, cursor);
                if !is_air(s) && !can_replace.test(r, cursor) && s != state {
                    break;
                }
                put(r, cursor, state);
                cursor.1 -= 1;
                run -= 1;
                if run <= 0 {
                    cursor.1 -= random.next_int_bound(5) + 1;
                    run = random.next_int_bound(5);
                }
            }
        }
    }
    true
}

// ---------------------------------------------------------------- chorus plant

fn chorus_state(r: &Region, p: Pos) -> u16 {
    let plant = st("chorus_plant");
    let is_c = |s: u16| is(s, "minecraft:chorus_plant") || is(s, "minecraft:chorus_flower");
    let down = get(r, at(p, 0, -1, 0));
    let mut s = plant;
    s = with_bool(s, "down", is_c(down) || is_tag(down, "minecraft:supports_chorus_plant"));
    s = with_bool(s, "up", is_c(get(r, at(p, 0, 1, 0))));
    s = with_bool(s, "north", is_c(get(r, at(p, 0, 0, -1))));
    s = with_bool(s, "east", is_c(get(r, at(p, 1, 0, 0))));
    s = with_bool(s, "south", is_c(get(r, at(p, 0, 0, 1))));
    with_bool(s, "west", is_c(get(r, at(p, -1, 0, 0))))
}

fn all_neighbors_empty(r: &Region, p: Pos, ignore: Option<Dir>) -> bool {
    Dir::HORIZONTAL.iter().all(|d| Some(*d) == ignore || is_air(get(r, offset(p, *d))))
}

fn generate_chorus_plant(r: &mut Region, target: Pos, random: &mut DecoRandom, max_spread: i32) {
    let s = chorus_state(r, target);
    put(r, target, s);
    grow_chorus(r, target, random, target, max_spread, 0);
}

fn grow_chorus(r: &mut Region, current: Pos, random: &mut DecoRandom, start: Pos, max_spread: i32, depth: i32) {
    let mut height = random.next_int_bound(4) + 1;
    if depth == 0 {
        height += 1;
    }
    for i in 0..height {
        let target = at(current, 0, i + 1, 0);
        if !all_neighbors_empty(r, target, None) {
            return;
        }
        let s = chorus_state(r, target);
        put(r, target, s);
        let below = at(target, 0, -1, 0);
        let s = chorus_state(r, below);
        put(r, below, s);
    }
    let mut placed_stem = false;
    if depth < 4 {
        let mut stems = random.next_int_bound(4);
        if depth == 0 {
            stems += 1;
        }
        for _ in 0..stems {
            let d = Dir::random_horizontal(random);
            let target = offset(at(current, 0, height, 0), d);
            if (target.0 - start.0).abs() < max_spread
                && (target.2 - start.2).abs() < max_spread
                && is_air(get(r, target))
                && is_air(get(r, at(target, 0, -1, 0)))
                && all_neighbors_empty(r, target, Some(d.opposite()))
            {
                placed_stem = true;
                let s = chorus_state(r, target);
                put(r, target, s);
                let back = offset(target, d.opposite());
                let s = chorus_state(r, back);
                put(r, back, s);
                grow_chorus(r, target, random, start, max_spread, depth + 1);
            }
        }
    }
    if !placed_stem {
        put(r, at(current, 0, height, 0), with(st("chorus_flower"), "age", "5"));
    }
}

// ---------------------------------------------------------------- end island / gateway

fn place_end_island(r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
    let mut size = random.next_int_bound(3) as f32 + 4.0f32;
    let stone = st("end_stone");
    let mut y = 0;
    while size > 0.5f32 {
        for x in mth_floor_f(-size)..=mth_ceil_f(size) {
            for z in mth_floor_f(-size)..=mth_ceil_f(size) {
                if (x * x + z * z) as f32 <= (size + 1.0f32) * (size + 1.0f32) {
                    put(r, at(origin, x, y, z), stone);
                }
            }
        }
        size -= random.next_int_bound(2) as f32 + 0.5f32;
        y -= 1;
    }
    true
}

#[allow(clippy::if_same_then_else)] // mirrors the vanilla branch structure
fn place_end_gateway(r: &mut Region, origin: Pos, exit: Option<Pos>, exact: bool) -> bool {
    let (gateway, bedrock, air) = (st("end_gateway"), st("bedrock"), st("air"));
    for z in origin.2 - 1..=origin.2 + 1 {
        for y in origin.1 - 2..=origin.1 + 2 {
            for x in origin.0 - 1..=origin.0 + 1 {
                let (sx, sy, sz) = (x == origin.0, y == origin.1, z == origin.2);
                let end = (y - origin.1).abs() == 2;
                let p = (x, y, z);
                if sx && sy && sz {
                    put(r, p, gateway);
                    if let Some(e) = exit {
                        let mut c = Compound::new();
                        c.insert("id", Tag::string("minecraft:end_gateway"));
                        c.insert("x", p.0);
                        c.insert("y", p.1);
                        c.insert("z", p.2);
                        c.insert("exit_portal", Tag::List(vec![Tag::Int(e.0), Tag::Int(e.1), Tag::Int(e.2)]));
                        c.insert("ExactTeleport", exact);
                        r.block_entities.insert(p, c);
                    }
                } else if sy {
                    put(r, p, air);
                } else if end && sx && sz {
                    put(r, p, bedrock);
                } else if (sx || sz) && !end {
                    put(r, p, bedrock);
                } else {
                    put(r, p, air);
                }
            }
        }
    }
    true
}

// ---------------------------------------------------------------- iceberg

fn is_iceberg_state(s: u16) -> bool {
    is(s, "minecraft:packed_ice") || is(s, "minecraft:snow_block") || is(s, "minecraft:blue_ice")
}

fn signed_distance_circle(xo: i32, zo: i32, origin: (i32, i32), radius: i32, random: &mut DecoRandom) -> f64 {
    let off = 10.0f32 * random.next_float().clamp(0.2f32, 0.8f32) / radius as f32;
    off as f64 + ((xo - origin.0) as f64).powi(2) + ((zo - origin.1) as f64).powi(2) - (radius as f64).powi(2)
}

fn signed_distance_ellipse(xo: i32, zo: i32, origin: (i32, i32), a: i32, c: i32, angle: f64) -> f64 {
    let (dx, dz) = ((xo - origin.0) as f64, (zo - origin.1) as f64);
    ((dx * angle.cos() - dz * angle.sin()) / a as f64).powi(2) + ((dx * angle.sin() + dz * angle.cos()) / c as f64).powi(2)
        - 1.0
}

fn radius_round(random: &mut DecoRandom, y_off: i32, height: i32, width: i32) -> i32 {
    let k = 3.5f32 - random.next_float();
    let mut scale = (1.0f32 - (y_off as f64).powi(2) as f32 / (height as f32 * k)) * width as f32;
    if height > 15 + random.next_int_bound(5) {
        let temp = if y_off < 3 + random.next_int_bound(6) { y_off / 2 } else { y_off };
        scale = (1.0f32 - temp as f32 / (height as f32 * k * 0.4f32)) * width as f32;
    }
    mth_ceil_f(scale / 2.0f32)
}

fn radius_ellipse(y_off: i32, height: i32, width: i32) -> i32 {
    let scale = (1.0f32 - (y_off as f64).powi(2) as f32 / (height as f32 * 1.0f32)) * width as f32;
    mth_ceil_f(scale / 2.0f32)
}

fn radius_steep(random: &mut DecoRandom, y_off: i32, height: i32, width: i32) -> i32 {
    let k = 1.0f32 + random.next_float() / 2.0f32;
    let scale = (1.0f32 - y_off as f32 / (height as f32 * k)) * width as f32;
    mth_ceil_f(scale / 2.0f32)
}

#[allow(clippy::too_many_arguments)]
fn set_iceberg_block(
    r: &mut Region,
    pos: Pos,
    random: &mut DecoRandom,
    h_diff: i32,
    height: i32,
    is_ellipse: bool,
    snow_on_top: bool,
    main: u16,
) {
    let s = get(r, pos);
    if is_air(s) || is(s, "minecraft:snow_block") || is(s, "minecraft:ice") || is(s, "minecraft:water") {
        let randomness = !is_ellipse || random.next_double() > 0.05;
        let divisor = if is_ellipse { 3 } else { 2 };
        if snow_on_top
            && !is(s, "minecraft:water")
            && h_diff as f64 <= random.next_int_bound((height / divisor).max(1)) as f64 + height as f64 * 0.6f32 as f64
            && randomness
        {
            put(r, pos, st("snow_block"));
        } else {
            put(r, pos, main);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn generate_iceberg_block(
    r: &mut Region,
    random: &mut DecoRandom,
    origin: Pos,
    height: i32,
    xo: i32,
    y_off: i32,
    zo: i32,
    radius: i32,
    a: i32,
    is_ellipse: bool,
    ellipse_c: i32,
    angle: f64,
    snow_on_top: bool,
    main: u16,
) {
    let signed = if is_ellipse {
        let mut c = ellipse_c;
        if y_off > 0 && height - y_off <= 3 {
            c -= 4 - (height - y_off);
        }
        signed_distance_ellipse(xo, zo, (0, 0), a, c, angle)
    } else {
        signed_distance_circle(xo, zo, (0, 0), radius, random)
    };
    if signed < 0.0 {
        let pos = at(origin, xo, y_off, zo);
        let compare = if is_ellipse { -0.5 } else { (-6 - random.next_int_bound(3)) as f64 };
        if signed > compare && random.next_double() > 0.9 {
            return;
        }
        set_iceberg_block(r, pos, random, height - y_off, height, is_ellipse, snow_on_top, main);
    }
}

#[allow(clippy::too_many_arguments)]
fn iceberg_carve(
    r: &mut Region,
    radius: i32,
    y_off: i32,
    global: Pos,
    under_water: bool,
    angle: f64,
    local: (i32, i32),
    ellipse_a: i32,
    ellipse_c: i32,
) {
    let a = radius + 1 + ellipse_a / 3;
    let c = (radius - 3).min(3) + ellipse_c / 2 - 1;
    for xo in -a..a {
        for zo in -a..a {
            if signed_distance_ellipse(xo, zo, local, a, c, angle) < 0.0 {
                let pos = at(global, xo, y_off, zo);
                let s = get(r, pos);
                if is_iceberg_state(s) || is(s, "minecraft:snow_block") {
                    if under_water {
                        put(r, pos, st("water"));
                    } else {
                        put(r, pos, st("air"));
                        let above = at(pos, 0, 1, 0);
                        if is(get(r, above), "minecraft:snow") {
                            put(r, above, st("air"));
                        }
                    }
                }
            }
        }
    }
}

fn place_iceberg(r: &mut Region, random: &mut DecoRandom, origin: Pos, state: u16) -> bool {
    let origin = (origin.0, r.sea_level, origin.2);
    let snow_on_top = random.next_double() > 0.7;
    let angle = random.next_double() * 2.0 * std::f64::consts::PI;
    let ellipse_a = 11 - random.next_int_bound(5);
    let ellipse_c = 3 + random.next_int_bound(3);
    let is_ellipse = random.next_double() > 0.7;
    let mut over = if is_ellipse { random.next_int_bound(6) + 6 } else { random.next_int_bound(15) + 3 };
    if !is_ellipse && random.next_double() > 0.9 {
        over += random.next_int_bound(19) + 7;
    }
    let under = (over + random.next_int_bound(11)).min(18);
    let width = {
        let a = random.next_int_bound(7);
        let b = random.next_int_bound(5);
        (over + a - b).min(11)
    };
    let a = if is_ellipse { ellipse_a } else { 11 };
    for xo in -a..a {
        for zo in -a..a {
            for y_off in 0..over {
                let radius = if is_ellipse { radius_ellipse(y_off, over, width) } else { radius_round(random, y_off, over, width) };
                if is_ellipse || xo < radius {
                    generate_iceberg_block(r, random, origin, over, xo, y_off, zo, radius, a, is_ellipse, ellipse_c, angle, snow_on_top, state);
                }
            }
        }
    }
    // smooth
    let sa = if is_ellipse { ellipse_a } else { width / 2 };
    for x in -sa..=sa {
        for z in -sa..=sa {
            for y_off in 0..=over {
                let pos = at(origin, x, y_off, z);
                let s = get(r, pos);
                if is_iceberg_state(s) || is(s, "minecraft:snow") {
                    if is_air(get(r, at(pos, 0, -1, 0))) {
                        put(r, pos, st("air"));
                        put(r, at(pos, 0, 1, 0), st("air"));
                    } else if is_iceberg_state(s) {
                        let sides = [(-1, 0), (1, 0), (0, -1), (0, 1)];
                        let counter = sides.iter().filter(|(dx, dz)| !is_iceberg_state(get(r, at(pos, *dx, 0, *dz)))).count();
                        if counter >= 3 {
                            put(r, pos, st("air"));
                        }
                    }
                }
            }
        }
    }
    for xo in -a..a {
        for zo in -a..a {
            let mut y_off = -1;
            while y_off > -under {
                let new_a = if is_ellipse {
                    mth_ceil_f(a as f32 * (1.0f32 - (y_off as f64).powi(2) as f32 / (under as f32 * 8.0f32)))
                } else {
                    a
                };
                let radius = radius_steep(random, -y_off, under, width);
                if xo < radius {
                    generate_iceberg_block(r, random, origin, under, xo, y_off, zo, radius, new_a, is_ellipse, ellipse_c, angle, snow_on_top, state);
                }
                y_off -= 1;
            }
        }
    }
    let do_cut_out = if is_ellipse { random.next_double() > 0.1 } else { random.next_double() > 0.7 };
    if do_cut_out {
        // generateCutOut
        let sign_x = if random.next_boolean() { -1 } else { 1 };
        let sign_z = if random.next_boolean() { -1 } else { 1 };
        let mut x_off = random.next_int_bound((width / 2 - 2).max(1));
        if random.next_boolean() {
            x_off = width / 2 + 1 - random.next_int_bound((width - width / 2 - 1).max(1));
        }
        let mut z_off = random.next_int_bound((width / 2 - 2).max(1));
        if random.next_boolean() {
            z_off = width / 2 + 1 - random.next_int_bound((width - width / 2 - 1).max(1));
        }
        if is_ellipse {
            z_off = random.next_int_bound((ellipse_a - 5).max(1));
            x_off = z_off;
        }
        let local = (sign_x * x_off, sign_z * z_off);
        let cut_angle = if is_ellipse { angle + std::f64::consts::FRAC_PI_2 } else { random.next_double() * 2.0 * std::f64::consts::PI };
        for y_off in 0..over - 3 {
            let radius = radius_round(random, y_off, over, width);
            iceberg_carve(r, radius, y_off, origin, false, cut_angle, local, ellipse_a, ellipse_c);
        }
        let mut y_off = -1;
        while y_off > -over + random.next_int_bound(5) {
            let radius = radius_steep(random, -y_off, over, width);
            iceberg_carve(r, radius, y_off, origin, true, cut_angle, local, ellipse_a, ellipse_c);
            y_off -= 1;
        }
    }
    true
}

// ---------------------------------------------------------------- vegetation patch

pub struct VegetationPatch {
    replaceable: Arc<HashSet<u16>>,
    ground: StateProvider,
    vegetation: Placed,
    /// Direction of the surface (`CaveSurface.getDirection`): down for the floor, up for the ceiling.
    surface: Dir,
    depth: IntP,
    extra_bottom_block_chance: f32,
    vertical_range: i32,
    vegetation_chance: f32,
    xz_radius: IntP,
    extra_edge_column_chance: f32,
    waterlogged: bool,
}

impl VegetationPatch {
    pub fn parse(v: &Value, tags: &Tags, waterlogged: bool) -> Option<VegetationPatch> {
        Some(VegetationPatch {
            replaceable: tags.holder_set(&v["replaceable"])?,
            ground: StateProvider::parse(&v["ground_state"], tags)?,
            vegetation: super::parse_placed_ref(&v["vegetation_feature"], tags)?,
            surface: match v["surface"].as_str()? {
                "floor" => Dir::Down,
                "ceiling" => Dir::Up,
                _ => return None,
            },
            depth: IntP::parse(&v["depth"]),
            extra_bottom_block_chance: v["extra_bottom_block_chance"].as_f64()? as f32,
            vertical_range: v["vertical_range"].as_i64()? as i32,
            vegetation_chance: v["vegetation_chance"].as_f64()? as f32,
            xz_radius: IntP::parse(&v["xz_radius"]),
            extra_edge_column_chance: v["extra_edge_column_chance"].as_f64()? as f32,
            waterlogged,
        })
    }

    pub fn place(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        let x_radius = self.xz_radius.sample(random) + 1;
        let z_radius = self.xz_radius.sample(random) + 1;
        let mut surface = self.place_ground_patch(r, random, origin, x_radius, z_radius);
        if self.waterlogged {
            let mut water = JSet::default();
            let all = surface.ordered();
            for p in all {
                let exposed = [Dir::North, Dir::East, Dir::South, Dir::West, Dir::Down].iter().any(|d| {
                    let q = offset(p, *d);
                    !face_sturdy(get(r, q), d.opposite())
                });
                if !exposed {
                    water.add(p);
                }
            }
            for p in water.ordered() {
                put(r, p, st("water"));
            }
            surface = water;
        }
        for p in surface.ordered() {
            if self.vegetation_chance > 0.0 && random.next_float() < self.vegetation_chance {
                self.place_vegetation(env, r, random, p);
            }
        }
        !surface.is_empty()
    }

    fn place_vegetation(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, pos: Pos) -> bool {
        if self.waterlogged {
            // WaterloggedVegetationPatchFeature.placeVegetation(placementPos = pos) -> super(placementPos.below())
            let placement = pos;
            let below = at(placement, 0, -1, 0);
            if self.vegetation.place(env, None, r, random, offset(below, self.surface.opposite())) {
                let placed = get(r, placement);
                if has_prop(placed, "waterlogged") && prop(placed, "waterlogged") != Some("true") {
                    put(r, placement, with_bool(placed, "waterlogged", true));
                }
                return true;
            }
            false
        } else {
            self.vegetation.place(env, None, r, random, offset(pos, self.surface.opposite()))
        }
    }

    fn place_ground_patch(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos, x_radius: i32, z_radius: i32) -> JSet {
        let inwards = self.surface;
        let outwards = inwards.opposite();
        let mut surface = JSet::default();
        for dx in -x_radius..=x_radius {
            let is_x_edge = dx == -x_radius || dx == x_radius;
            for dz in -z_radius..=z_radius {
                let is_z_edge = dz == -z_radius || dz == z_radius;
                let is_edge = is_x_edge || is_z_edge;
                let is_corner = is_x_edge && is_z_edge;
                let edge_not_corner = is_edge && !is_corner;
                if !is_corner
                    && (!edge_not_corner
                        || (self.extra_edge_column_chance != 0.0 && !(random.next_float() > self.extra_edge_column_chance)))
                {
                    let mut pos = at(origin, dx, 0, dz);
                    let mut offset_n = 0;
                    while is_air(get(r, pos)) && offset_n < self.vertical_range {
                        pos = offset(pos, inwards);
                        offset_n += 1;
                    }
                    let mut n2 = 0;
                    while !is_air(get(r, pos)) && n2 < self.vertical_range {
                        pos = offset(pos, outwards);
                        n2 += 1;
                    }
                    let below = offset(pos, self.surface);
                    let below_state = get(r, below);
                    if is_air(get(r, pos)) && face_sturdy(below_state, self.surface.opposite()) {
                        let depth = self.depth.sample(random)
                            + if self.extra_bottom_block_chance > 0.0 && random.next_float() < self.extra_bottom_block_chance {
                                1
                            } else {
                                0
                            };
                        let ground_pos = below;
                        if self.place_ground(r, random, below, depth) {
                            surface.add(ground_pos);
                        }
                    }
                }
            }
        }
        surface
    }

    fn place_ground(&self, r: &mut Region, random: &mut DecoRandom, below: Pos, depth: i32) -> bool {
        let mut p = below;
        for i in 0..depth {
            let to_place = self.ground.state(r, random, p);
            let below_state = get(r, p);
            if block(to_place) != block(below_state) {
                if !self.replaceable.contains(&block(below_state)) {
                    return i != 0;
                }
                put(r, p, to_place);
                p = offset(p, self.surface);
            }
        }
        true
    }
}

// ---------------------------------------------------------------- root system

pub struct RootSystem {
    tree: Placed,
    required_vertical_space_for_tree: i32,
    level_test_distance: i32,
    max_level_deviation: i32,
    root_radius: i32,
    root_replaceable: Arc<HashSet<u16>>,
    root_state: StateProvider,
    root_placement_attempts: i32,
    root_column_max_height: i32,
    hanging_root_radius: i32,
    hanging_roots_vertical_span: i32,
    hanging_root_state: StateProvider,
    hanging_root_placement_attempts: i32,
    allowed_vertical_water_for_tree: i32,
    allowed_tree_position: Pred,
}

impl RootSystem {
    fn parse(v: &Value, tags: &Tags) -> Option<RootSystem> {
        let i = |k: &str| v[k].as_i64().map(|x| x as i32);
        Some(RootSystem {
            tree: super::parse_placed_ref(&v["feature"], tags)?,
            required_vertical_space_for_tree: i("required_vertical_space_for_tree")?,
            level_test_distance: i("level_test_distance")?,
            max_level_deviation: i("max_level_deviation")?,
            root_radius: i("root_radius")?,
            root_replaceable: tags.holder_set(&v["root_replaceable"])?,
            root_state: StateProvider::parse(&v["root_state_provider"], tags)?,
            root_placement_attempts: i("root_placement_attempts")?,
            root_column_max_height: i("root_column_max_height")?,
            hanging_root_radius: i("hanging_root_radius")?,
            hanging_roots_vertical_span: i("hanging_roots_vertical_span")?,
            hanging_root_state: StateProvider::parse(&v["hanging_root_state_provider"], tags)?,
            hanging_root_placement_attempts: i("hanging_root_placement_attempts")?,
            allowed_vertical_water_for_tree: i("allowed_vertical_water_for_tree")?,
            allowed_tree_position: Pred::parse(&v["allowed_tree_position"], tags)?,
        })
    }

    fn place(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        if !is_air(get(r, origin)) {
            return false;
        }
        if self.place_dirt_and_tree(env, r, random, origin) {
            self.place_roots(r, random, origin);
        }
        true
    }

    fn space_for_tree(&self, r: &Region, pos: Pos) -> bool {
        for i in 1..=self.required_vertical_space_for_tree {
            let s = get(r, at(pos, 0, i, 0));
            let allowed = is_air(s) || (i < self.allowed_vertical_water_for_tree && fluid_water(s));
            if !allowed {
                return false;
            }
        }
        if self.level_test_distance > 0 {
            // Direction.from2DDataValue(i): south, west, north, east.
            for d in [Dir::South, Dir::West, Dir::North, Dir::East] {
                let s = d.step();
                let corner = at(pos, s.0 * self.level_test_distance, 0, s.2 * self.level_test_distance);
                let below = get(r, at(corner, 0, -self.max_level_deviation, 0));
                let above = get(r, at(corner, 0, self.max_level_deviation, 0));
                if is_air(below) || !is_air(above) {
                    return false;
                }
            }
        }
        true
    }

    fn place_dirt_and_tree(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, pos: Pos) -> bool {
        let mut working = pos;
        for y in 0..self.root_column_max_height {
            working.1 += 1;
            if r.height(Hm::WorldSurface, working.0, working.2) < working.1 {
                return false;
            }
            if self.allowed_tree_position.test(r, working) && self.space_for_tree(r, working) {
                let below = at(working, 0, -1, 0);
                let bs = get(r, below);
                if fluid_lava(bs) || !solid(bs) {
                    return false;
                }
                if self.tree.place(env, None, r, random, working) {
                    self.place_dirt(pos, pos.1 + y, r, random);
                    return true;
                }
            }
        }
        false
    }

    fn place_dirt(&self, origin: Pos, target_height: i32, r: &mut Region, random: &mut DecoRandom) {
        for y in origin.1..target_height {
            self.place_rooted_dirt(r, random, origin.0, origin.2, y);
        }
    }

    fn place_rooted_dirt(&self, r: &mut Region, random: &mut DecoRandom, ox: i32, oz: i32, y: i32) {
        let mut working = (ox, y, oz);
        for _ in 0..self.root_placement_attempts {
            let dx = random.next_int_bound(self.root_radius) - random.next_int_bound(self.root_radius);
            let dz = random.next_int_bound(self.root_radius) - random.next_int_bound(self.root_radius);
            working = at(working, dx, 0, dz);
            if self.root_replaceable.contains(&block(get(r, working))) {
                let s = self.root_state.state(r, random, working);
                put(r, working, s);
            }
            working.0 = ox;
            working.2 = oz;
        }
    }

    fn place_roots(&self, r: &mut Region, random: &mut DecoRandom, pos: Pos) {
        for _ in 0..self.hanging_root_placement_attempts {
            let dx = random.next_int_bound(self.hanging_root_radius) - random.next_int_bound(self.hanging_root_radius);
            let dy = random.next_int_bound(self.hanging_roots_vertical_span) - random.next_int_bound(self.hanging_roots_vertical_span);
            let dz = random.next_int_bound(self.hanging_root_radius) - random.next_int_bound(self.hanging_root_radius);
            let working = at(pos, dx, dy, dz);
            if is_air(get(r, working)) {
                let target = self.hanging_root_state.state(r, random, working);
                let above = at(working, 0, 1, 0);
                // HangingRootsBlock.canSurvive: the block above has a sturdy bottom face.
                if face_sturdy(get(r, above), Dir::Down) && face_sturdy(get(r, above), Dir::Down) {
                    put(r, working, target);
                }
            }
        }
    }
}

// Silence "unused" for helper used only by some configurations.
#[allow(dead_code)]
fn _unused(_: &Env) {}

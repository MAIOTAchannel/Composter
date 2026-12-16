//! Miscellaneous features (blobs, deltas, column clusters, neighbour spreads, ...).

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::Value;

use super::bu::*;
use super::providers::StateProvider;
use super::{DecoRandom, Env, Pos, Pred, Region, Tags};
use crate::vanilla::provider::IntP;
use crate::vanilla::random::RandomSource;
use crate::vanilla::settings::block_state;

pub enum MiscFeature {
    EndSpike,
    EndPlatform,
    LargeDripstone(Box<super::dripstone::LargeDripstone>),
    Geode(Box<super::geode::Geode>),
    Vines,
    MonsterRoom(super::room::MonsterRoom),
    Lake(Box<super::lake::Lake>),
    Multiface(Box<super::growth::Multiface>),
    HugeFungus(Box<super::fungus::HugeFungus>),
    FreezeTopLayer,
    SculkPatch(super::sculk::SculkPatch),
    HugeMushroom(Box<super::mushroom::HugeMushroom>),
    CoralTree(Box<super::coral::CoralTree>),
    CoralClaw(Box<super::coral::CoralClaw>),
    SingleBlockPillar(Box<super::coral::SingleBlockPillar>),
    ProjectedPatchySquare(Box<super::coral::ProjectedPatchySquare>),
    BlockPile(Box<super::coral::BlockPile>),
    Template(Box<super::fossil::TemplateFeature>),
    Fossil(Box<super::fossil::Fossil>),
    FallenTree(Box<super::tree::FallenTree>),
    Speleothem(Speleothem),
    SpeleothemCluster(Box<SpeleothemCluster>),
    ReplaceBlobs {
        target: u16,
        state: u16,
        radius: IntP,
    },
    SteppedColumnCluster {
        block: StateProvider,
        continue_through: Pred,
        can_replace: Pred,
        cannot_place_on: Arc<HashSet<u16>>,
        cluster_reach: IntP,
        column_count: IntP,
        column_reach: IntP,
        height: IntP,
    },
    Delta {
        contents: u16,
        rim: u16,
        size: IntP,
        rim_size: IntP,
        cannot_replace: Vec<u16>,
    },
    RandomNeighborSpread {
        block: StateProvider,
        accepted: Arc<HashSet<u16>>,
        can_replace: Pred,
        attempts: IntP,
        xz_offset: IntP,
        y_offset: IntP,
    },
}

pub fn parse(ty: &str, v: &Value, tags: &Tags) -> Option<MiscFeature> {
    Some(match ty {
        "end_spike" if v["spikes"].as_array().is_some_and(|a| a.is_empty()) => {
            MiscFeature::EndSpike
        }
        "end_platform" => MiscFeature::EndPlatform,
        "vines" => MiscFeature::Vines,
        "lake" => MiscFeature::Lake(Box::new(super::lake::Lake::parse(v, tags)?)),
        "monster_room" => MiscFeature::MonsterRoom(super::room::MonsterRoom::parse(tags)),
        "freeze_top_layer" if std::env::var_os("COMPOSTER_BASELINE").is_none() => {
            MiscFeature::FreezeTopLayer
        }
        "fallen_tree" => {
            MiscFeature::FallenTree(Box::new(super::tree::FallenTree::parse(v, tags)?))
        }
        "huge_red_mushroom" => MiscFeature::HugeMushroom(Box::new(
            super::mushroom::HugeMushroom::parse(true, v, tags)?,
        )),
        "huge_brown_mushroom" => MiscFeature::HugeMushroom(Box::new(
            super::mushroom::HugeMushroom::parse(false, v, tags)?,
        )),
        "sculk_patch" if std::env::var_os("COMPOSTER_NO_SCULK_PATCH").is_none() => {
            MiscFeature::SculkPatch(super::sculk::SculkPatch::parse(v)?)
        }
        "huge_fungus" if std::env::var_os("COMPOSTER_BASELINE").is_none() => {
            MiscFeature::HugeFungus(Box::new(super::fungus::HugeFungus::parse(v, tags)?))
        }
        "coral_tree" => MiscFeature::CoralTree(Box::new(super::coral::CoralTree::parse(v, tags)?)),
        "coral_claw" => MiscFeature::CoralClaw(Box::new(super::coral::CoralClaw::parse(v, tags)?)),
        "single_block_pillar" => MiscFeature::SingleBlockPillar(Box::new(
            super::coral::SingleBlockPillar::parse(v, tags)?,
        )),
        "projected_random_patchy_square" => MiscFeature::ProjectedPatchySquare(Box::new(
            super::coral::ProjectedPatchySquare::parse(v, tags)?,
        )),
        "block_pile" => MiscFeature::BlockPile(Box::new(super::coral::BlockPile::parse(v, tags)?)),
        "template" => {
            MiscFeature::Template(Box::new(super::fossil::TemplateFeature::parse(v, tags)?))
        }
        "fossil" => MiscFeature::Fossil(Box::new(super::fossil::Fossil::parse(v, tags)?)),
        "multiface_growth" => {
            MiscFeature::Multiface(Box::new(super::growth::Multiface::parse(v, tags)?))
        }
        "geode" => MiscFeature::Geode(Box::new(super::geode::Geode::parse(v, tags)?)),
        "large_dripstone" => {
            MiscFeature::LargeDripstone(Box::new(super::dripstone::LargeDripstone::parse(v, tags)?))
        }
        "speleothem" => MiscFeature::Speleothem(Speleothem::parse(v, tags)?),
        "speleothem_cluster" => {
            MiscFeature::SpeleothemCluster(Box::new(SpeleothemCluster::parse(v, tags)?))
        }
        "netherrack_replace_blobs" => MiscFeature::ReplaceBlobs {
            target: block_state(&v["target"]),
            state: block_state(&v["state"]),
            radius: IntP::parse(&v["radius"]),
        },
        "stepped_column_cluster" => MiscFeature::SteppedColumnCluster {
            block: StateProvider::parse(&v["block"], tags)?,
            continue_through: Pred::parse(&v["continue_through"], tags)?,
            can_replace: Pred::parse(&v["can_replace"], tags)?,
            cannot_place_on: tags.holder_set(&v["cannot_place_on"])?,
            cluster_reach: IntP::parse(&v["cluster_reach"]),
            column_count: IntP::parse(&v["column_count"]),
            column_reach: IntP::parse(&v["column_reach"]),
            height: IntP::parse(&v["height"]),
        },
        "delta_feature" => {
            let names = [
                "minecraft:bedrock",
                "minecraft:nether_bricks",
                "minecraft:nether_brick_fence",
                "minecraft:nether_brick_stairs",
                "minecraft:nether_wart",
                "minecraft:chest",
                "minecraft:spawner",
            ];
            MiscFeature::Delta {
                contents: block_state(&v["contents"]),
                rim: block_state(&v["rim"]),
                size: IntP::parse(&v["size"]),
                rim_size: IntP::parse(&v["rim_size"]),
                cannot_replace: names
                    .iter()
                    .filter_map(|n| composter_data::blocks::block_id_by_name(n))
                    .collect(),
            }
        }
        "random_neighbor_spread" => MiscFeature::RandomNeighborSpread {
            block: StateProvider::parse(&v["block"], tags)?,
            accepted: tags.holder_set(&v["accepted_neighbors"])?,
            can_replace: Pred::parse(&v["can_replace"], tags)?,
            attempts: IntP::parse(&v["attempts"]),
            xz_offset: IntP::parse(&v["xz_offset"]),
            y_offset: IntP::parse(&v["y_offset"]),
        },
        _ => return None,
    })
}

/// `BlockPos.withinBoxByManhattanDistance` up to the feature's cutoff.
/// Walk the shell directly: neither blobs nor deltas consume the outer box
/// corners. Preserve positive z before its mirror for stateful placements.
fn visit_manhattan(o: Pos, rx: i32, ry: i32, rz: i32, mut visit: impl FnMut(Pos)) {
    for depth in 0..=rx.max(ry).max(rz) {
        let mx = rx.min(depth);
        for x in -mx..=mx {
            let my = ry.min(depth - x.abs());
            for y in -my..=my {
                let z = depth - x.abs() - y.abs();
                if z <= rz {
                    visit((o.0 + x, o.1 + y, o.2 + z));
                    if z != 0 {
                        visit((o.0 + x, o.1 + y, o.2 - z));
                    }
                }
            }
        }
    }
}

fn dist_manhattan(a: Pos, b: Pos) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs() + (a.2 - b.2).abs()
}

impl MiscFeature {
    pub fn place(&self, env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        match self {
            MiscFeature::EndSpike => place_end_spikes(env, r, random, origin),
            MiscFeature::LargeDripstone(f) => f.place(r, random, origin),
            MiscFeature::Geode(f) => f.place(r, random, origin),
            MiscFeature::Vines => super::growth::place_vines(r, origin),
            MiscFeature::Lake(f) => f.place(r, random, origin),
            MiscFeature::MonsterRoom(f) => f.place(r, random, origin),
            MiscFeature::Multiface(f) => f.place(r, random, origin),
            MiscFeature::FallenTree(f) => f.place(r, random, origin),
            MiscFeature::HugeMushroom(f) => f.place(r, random, origin),
            MiscFeature::CoralTree(f) => f.place(env, r, random, origin),
            MiscFeature::CoralClaw(f) => f.place(env, r, random, origin),
            MiscFeature::SingleBlockPillar(f) => f.place(env, r, random, origin),
            MiscFeature::ProjectedPatchySquare(f) => f.place(r, random, origin),
            MiscFeature::BlockPile(f) => f.place(r, random, origin),
            MiscFeature::Template(f) => f.place(env, r, random, origin),
            MiscFeature::Fossil(f) => f.place(env, r, random, origin),
            MiscFeature::SculkPatch(f) => f.place(r, random, origin),
            MiscFeature::HugeFungus(f) => f.place(r, random, origin),
            MiscFeature::FreezeTopLayer => super::freeze::place_freeze_top_layer(r, origin),
            MiscFeature::EndPlatform => {
                // `EndPlatformFeature.createEndPlatform`: a 5x5 obsidian floor with three layers of air.
                let obsidian = block_state(&Value::String("minecraft:obsidian".into()));
                let air = block_state(&Value::String("minecraft:air".into()));
                for dz in -2..=2 {
                    for dx in -2..=2 {
                        for dy in -1..3 {
                            let state = if dy == -1 { obsidian } else { air };
                            let (x, y, z) = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
                            if block(r.get(x, y, z)) != block(state) {
                                r.set(x, y, z, state);
                            }
                        }
                    }
                }
                true
            }
            MiscFeature::Speleothem(f) => f.place(r, random, origin),
            MiscFeature::SpeleothemCluster(f) => f.place(r, random, origin),
            MiscFeature::ReplaceBlobs {
                target,
                state,
                radius,
            } => {
                let target_block = block(*target);
                // findTarget
                let max_y = r.min_y + r.height - 1;
                let mut cy = origin.1.clamp(r.min_y + 1, max_y);
                let center = loop {
                    if cy <= r.min_y + 1 {
                        return false;
                    }
                    if block(r.get(origin.0, cy, origin.2)) == target_block {
                        break (origin.0, cy, origin.2);
                    }
                    cy -= 1;
                };
                let rx = radius.sample(random);
                let ry = radius.sample(random);
                let rz = radius.sample(random);
                let mut any = false;
                visit_manhattan(center, rx, ry, rz, |p| {
                    if block(r.get(p.0, p.1, p.2)) == target_block {
                        r.set(p.0, p.1, p.2, *state);
                        any = true;
                    }
                });
                any
            }
            MiscFeature::SteppedColumnCluster {
                block: provider,
                continue_through,
                can_replace,
                cannot_place_on,
                cluster_reach,
                column_count,
                column_reach,
                height,
            } => {
                let can_place_at = |r: &Region, p: Pos| -> bool {
                    if !can_replace.test(r, p) {
                        return false;
                    }
                    let below = r.get(p.0, p.1 - 1, p.2);
                    !is_air(below) && !cannot_place_on.contains(&block(below))
                };
                if !can_place_at(r, origin) {
                    return false;
                }
                let column_height = height.sample(random);
                let reach = column_height.min(cluster_reach.sample(random));
                let count = column_count.sample(random);
                let span = 2 * reach + 1;
                let mut placed = false;
                for _ in 0..count {
                    let x = origin.0 - reach + random.next_int_bound(span);
                    let y = origin.1 + random.next_int_bound(1);
                    let z = origin.2 - reach + random.next_int_bound(span);
                    let pos = (x, y, z);
                    let blocks_y = column_height - dist_manhattan(pos, origin);
                    if blocks_y < 0 {
                        continue;
                    }
                    let col_reach = column_reach.sample(random);
                    // placeColumn
                    for zz in pos.2 - col_reach..=pos.2 + col_reach {
                        for yy in pos.1..=pos.1 {
                            for xx in pos.0 - col_reach..=pos.0 + col_reach {
                                let p = (xx, yy, zz);
                                let step_limit = dist_manhattan(p, pos);
                                let column_pos = if can_replace.test(r, p) {
                                    // findSurface
                                    let (mut c, mut limit) = (p, step_limit);
                                    let mut found = None;
                                    while c.1 > r.min_y + 1 && limit > 0 {
                                        limit -= 1;
                                        if can_place_at(r, c) {
                                            found = Some(c);
                                            break;
                                        }
                                        c.1 -= 1;
                                    }
                                    found
                                } else {
                                    // findAir
                                    let (mut c, mut limit) = (p, step_limit);
                                    let mut found = None;
                                    while c.1 < r.min_y + r.height && limit > 0 {
                                        limit -= 1;
                                        let s = r.get(c.0, c.1, c.2);
                                        if cannot_place_on.contains(&block(s)) {
                                            break;
                                        }
                                        if is_air(s) {
                                            found = Some(c);
                                            break;
                                        }
                                        c.1 += 1;
                                    }
                                    found
                                };
                                if let Some(start) = column_pos {
                                    let mut blocks = blocks_y - step_limit / 2;
                                    let mut cursor = start;
                                    while blocks >= 0 {
                                        if can_replace.test(r, cursor) {
                                            let s = provider.state(r, random, cursor);
                                            r.set(cursor.0, cursor.1, cursor.2, s);
                                            cursor.1 += 1;
                                            placed = true;
                                        } else {
                                            if !continue_through.test(r, cursor) {
                                                break;
                                            }
                                            cursor.1 += 1;
                                        }
                                        blocks -= 1;
                                    }
                                }
                            }
                        }
                    }
                }
                placed
            }
            MiscFeature::Delta {
                contents,
                rim,
                size,
                rim_size,
                cannot_replace,
            } => {
                let mut any = false;
                let spawn_rim = random.next_double() < 0.9;
                let rim_x = if spawn_rim {
                    rim_size.sample(random)
                } else {
                    0
                };
                let rim_z = if spawn_rim {
                    rim_size.sample(random)
                } else {
                    0
                };
                let has_rim = spawn_rim && rim_x != 0 && rim_z != 0;
                let rx = size.sample(random);
                let rz = size.sample(random);
                let contents_block = block(*contents);
                let is_clear = |r: &Region, p: Pos| -> bool {
                    let s = r.get(p.0, p.1, p.2);
                    if block(s) == contents_block || cannot_replace.contains(&block(s)) {
                        return false;
                    }
                    for d in Dir::ALL {
                        let q = offset(p, d);
                        let air = is_air(r.get(q.0, q.1, q.2));
                        if (air && d != Dir::Up) || (!air && d == Dir::Up) {
                            return false;
                        }
                    }
                    true
                };
                visit_manhattan(origin, rx, 0, rz, |p| {
                    if is_clear(r, p) {
                        if has_rim {
                            any = true;
                            r.set(p.0, p.1, p.2, *rim);
                        }
                        let q = (p.0 + rim_x, p.1, p.2 + rim_z);
                        if is_clear(r, q) {
                            any = true;
                            r.set(q.0, q.1, q.2, *contents);
                        }
                    }
                });
                any
            }
            MiscFeature::RandomNeighborSpread {
                block: provider,
                accepted,
                can_replace,
                attempts,
                xz_offset,
                y_offset,
            } => {
                let s = provider.state(r, random, origin);
                r.set(origin.0, origin.1, origin.2, s);
                let n = attempts.sample(random);
                for _ in 0..n {
                    let dx = xz_offset.sample(random);
                    let dy = y_offset.sample(random);
                    let dz = xz_offset.sample(random);
                    let p = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
                    if can_replace.test(r, p) {
                        let mut neighbours = 0;
                        for d in Dir::ALL {
                            let q = offset(p, d);
                            if accepted.contains(&block(r.get(q.0, q.1, q.2))) {
                                neighbours += 1;
                            }
                            if neighbours > 1 {
                                break;
                            }
                        }
                        if neighbours == 1 {
                            let s = provider.state(r, random, p);
                            r.set(p.0, p.1, p.2, s);
                        }
                    }
                }
                true
            }
        }
    }
}

// ---------------------------------------------------------------- speleothems (dripstone)

pub struct SpeleothemBlocks {
    base: u16,
    pointed: u16,
    replaceable: Arc<HashSet<u16>>,
}

impl SpeleothemBlocks {
    fn parse(v: &Value, tags: &Tags) -> Option<SpeleothemBlocks> {
        Some(SpeleothemBlocks {
            base: block_state(&v["base_block"]),
            pointed: block_state(&v["pointed_block"]),
            replaceable: tags.holder_set(&v["replaceable_blocks"])?,
        })
    }

    fn is_base(&self, s: u16) -> bool {
        block(s) == block(self.base) || self.replaceable.contains(&block(s))
    }

    fn place_base_if_possible(&self, r: &mut Region, p: Pos) -> bool {
        if self.replaceable.contains(&block(r.get(p.0, p.1, p.2))) {
            r.set(p.0, p.1, p.2, self.base);
            true
        } else {
            false
        }
    }

    /// `SpeleothemUtils.growSpeleothem`.
    fn grow(&self, r: &mut Region, start: Pos, tip: Dir, height: i32, merged_tip: bool) {
        let below = offset(start, tip.opposite());
        if !self.is_base(r.get(below.0, below.1, below.2)) {
            return;
        }
        let dir_name = if tip == Dir::Up { "up" } else { "down" };
        let mut pos = start;
        let mut put = |r: &mut Region, thickness: &'static str| {
            let mut s = with(
                with(self.pointed, "vertical_direction", dir_name),
                "thickness",
                thickness,
            );
            if has_prop(s, "waterlogged") {
                s = with_bool(s, "waterlogged", fluid_water(r.get(pos.0, pos.1, pos.2)));
            }
            r.set(pos.0, pos.1, pos.2, s);
            pos = offset(pos, tip);
        };
        if height >= 3 {
            put(r, "base");
            for _ in 0..height - 3 {
                put(r, "middle");
            }
        }
        if height >= 2 {
            put(r, "frustum");
        }
        if height >= 1 {
            put(r, if merged_tip { "tip_merge" } else { "tip" });
        }
    }
}

fn empty_or_water(s: u16) -> bool {
    is_air(s) || is(s, "minecraft:water")
}

fn clamped_map(v: f64, in_min: f64, in_max: f64, out_min: f64, out_max: f64) -> f64 {
    let t = (v - in_min) / (in_max - in_min);
    if t < 0.0 {
        out_min
    } else if t > 1.0 {
        out_max
    } else {
        out_min + t * (out_max - out_min)
    }
}

fn clamped_normal(random: &mut DecoRandom, mean: f32, deviation: f32, min: f32, max: f32) -> f32 {
    let n = mean + (random.next_gaussian() as f32) * deviation;
    n.clamp(min, max)
}

pub struct Speleothem {
    blocks: SpeleothemBlocks,
    taller: f32,
    directional: f32,
    radius2: f32,
    radius3: f32,
}

impl Speleothem {
    pub fn parse(v: &Value, tags: &Tags) -> Option<Speleothem> {
        let f = |k: &str, d: f64| v.get(k).and_then(Value::as_f64).unwrap_or(d) as f32;
        Some(Speleothem {
            blocks: SpeleothemBlocks::parse(v, tags)?,
            taller: f("chance_of_taller_generation", 0.2),
            directional: f("chance_of_directional_spread", 0.7),
            radius2: f("chance_of_spread_radius2", 0.5),
            radius3: f("chance_of_spread_radius3", 0.5),
        })
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        let b = &self.blocks;
        let above = offset(origin, Dir::Up);
        let below = offset(origin, Dir::Down);
        let can_above = b.is_base(r.get(above.0, above.1, above.2));
        let can_below = b.is_base(r.get(below.0, below.1, below.2));
        let tip = if can_above && can_below {
            if random.next_boolean() {
                Dir::Down
            } else {
                Dir::Up
            }
        } else if can_above {
            Dir::Down
        } else if can_below {
            Dir::Up
        } else {
            return false;
        };
        let root = offset(origin, tip.opposite());
        // createPatchOfBaseBlocks
        b.place_base_if_possible(r, root);
        for d in Dir::HORIZONTAL {
            if !(random.next_float() > self.directional) {
                let p1 = offset(root, d);
                b.place_base_if_possible(r, p1);
                if !(random.next_float() > self.radius2) {
                    let p2 = offset(p1, Dir::random(random));
                    b.place_base_if_possible(r, p2);
                    if !(random.next_float() > self.radius3) {
                        let p3 = offset(p2, Dir::random(random));
                        b.place_base_if_possible(r, p3);
                    }
                }
            }
        }
        let front = offset(origin, tip);
        let height = if random.next_float() < self.taller
            && empty_or_water(r.get(front.0, front.1, front.2))
        {
            2
        } else {
            1
        };
        b.grow(r, origin, tip, height, false);
        true
    }
}

pub struct SpeleothemCluster {
    blocks: SpeleothemBlocks,
    search_range: i32,
    height: IntP,
    radius: IntP,
    max_diff: i32,
    height_deviation: i32,
    thickness: IntP,
    density: (f32, f32),
    /// `Err(constant)` for a constant float provider, `Ok((mean, deviation, min, max))` for clamped_normal.
    wetness: Result<(f32, f32, f32, f32), f32>,
    chance_at_max: f32,
    max_edge: i32,
    max_center: i32,
}

impl SpeleothemCluster {
    pub fn parse(v: &Value, tags: &Tags) -> Option<SpeleothemCluster> {
        let wet = &v["wetness"];
        let g = |k: &str| wet[k].as_f64().map(|x| x as f32);
        let den = &v["density"];
        Some(SpeleothemCluster {
            blocks: SpeleothemBlocks::parse(v, tags)?,
            search_range: v["floor_to_ceiling_search_range"].as_i64()? as i32,
            height: IntP::parse(&v["height"]),
            radius: IntP::parse(&v["radius"]),
            max_diff: v["max_stalagmite_stalactite_height_diff"].as_i64()? as i32,
            height_deviation: v["height_deviation"].as_i64()? as i32,
            thickness: IntP::parse(&v["speleothem_block_layer_thickness"]),
            density: (
                den["min_inclusive"].as_f64()? as f32,
                den["max_exclusive"].as_f64()? as f32,
            ),
            wetness: if wet.is_object() {
                Ok((g("mean")?, g("deviation")?, g("min")?, g("max")?))
            } else {
                Err(wet.as_f64()? as f32)
            },
            chance_at_max: v["chance_of_speleothem_at_max_distance_from_center"].as_f64()? as f32,
            max_edge: v["max_distance_from_edge_affecting_chance_of_speleothem"].as_i64()? as i32,
            max_center: v["max_distance_from_center_affecting_height_bias"].as_i64()? as i32,
        })
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        if !empty_or_water(r.get(origin.0, origin.1, origin.2)) {
            return false;
        }
        let height = self.height.sample(random);
        let wetness = match self.wetness {
            Ok((mean, dev, wmin, wmax)) => clamped_normal(random, mean, dev, wmin, wmax),
            Err(c) => c,
        };
        // UniformFloat.sample: next_float * (max - min) + min
        let density = random.next_float() * (self.density.1 - self.density.0) + self.density.0;
        let xr = self.radius.sample(random);
        let zr = self.radius.sample(random);
        for dx in -xr..=xr {
            for dz in -zr..=zr {
                let dist_edge = (xr - dx.abs()).min(zr - dz.abs());
                let chance = clamped_map(
                    dist_edge as f64,
                    0.0,
                    self.max_edge as f64,
                    self.chance_at_max as f64,
                    1.0,
                );
                let pos = (origin.0 + dx, origin.1, origin.2 + dz);
                self.place_column(r, random, pos, dx, dz, wetness, chance, height, density);
            }
        }
        true
    }

    fn speleothem_height(
        &self,
        random: &mut DecoRandom,
        dx: i32,
        dz: i32,
        density: f32,
        max_height: i32,
    ) -> i32 {
        if random.next_float() > density {
            return 0;
        }
        let dist = dx.abs() + dz.abs();
        let mean = clamped_map(
            dist as f64,
            0.0,
            self.max_center as f64,
            max_height as f64 / 2.0,
            0.0,
        ) as f32;
        clamped_normal(
            random,
            mean,
            self.height_deviation as f32,
            0.0,
            max_height as f32,
        ) as i32
    }

    #[allow(clippy::too_many_arguments)]
    fn place_column(
        &self,
        r: &mut Region,
        random: &mut DecoRandom,
        pos: Pos,
        dx: i32,
        dz: i32,
        chance_of_water: f32,
        chance: f64,
        cluster_height: i32,
        density: f32,
    ) {
        let at = |y: i32| (pos.0, y, pos.2);
        // Column.scan
        if !empty_or_water(r.get(pos.0, pos.1, pos.2)) {
            return;
        }
        let scan = |r: &Region, dir: i32| -> Option<i32> {
            let mut y = pos.1;
            let mut i = 1;
            while i < self.search_range && empty_or_water(r.get(pos.0, y, pos.2)) {
                y += dir;
                i += 1;
            }
            let s = r.get(pos.0, y, pos.2);
            if !empty_or_water(s) { Some(y) } else { None }
        };
        let ceiling = scan(r, 1);
        let base_floor = scan(r, -1);
        if ceiling.is_none() && base_floor.is_none() {
            return;
        }
        let want_pool = random.next_float() < chance_of_water;
        let mut floor = base_floor;
        let mut column_height = match (base_floor, ceiling) {
            (Some(f), Some(c)) => Some(c - f - 1),
            _ => None,
        };
        if want_pool
            && let Some(fy) = base_floor
            && self.can_place_pool(r, at(fy))
        {
            floor = Some(fy - 1);
            column_height = ceiling.map(|c| c - (fy - 1) - 1);
            r.set(
                pos.0,
                fy,
                pos.2,
                block_state(&Value::String("minecraft:water".into())),
            );
        }
        let want_stalactite = random.next_double() < chance;
        let stalactite_height;
        if let Some(cy) = ceiling
            && want_stalactite
            && !is(r.get(pos.0, cy, pos.2), "minecraft:lava")
        {
            let t = self.thickness.sample(random);
            self.replace_with_base(r, at(cy), t, Dir::Up);
            let max_h = match floor {
                Some(f) => cluster_height.min(cy - f),
                None => cluster_height,
            };
            stalactite_height = self.speleothem_height(random, dx, dz, density, max_h);
        } else {
            stalactite_height = 0;
        }
        let want_stalagmite = random.next_double() < chance;
        let stalagmite_height;
        if let Some(fy) = floor
            && want_stalagmite
            && !is(r.get(pos.0, fy, pos.2), "minecraft:lava")
        {
            let t = self.thickness.sample(random);
            self.replace_with_base(r, at(fy), t, Dir::Down);
            if ceiling.is_some() {
                let lo = -self.max_diff;
                let hi = self.max_diff;
                stalagmite_height =
                    (stalactite_height + random.next_int_bound(hi - lo + 1) + lo).max(0);
            } else {
                stalagmite_height = self.speleothem_height(random, dx, dz, density, cluster_height);
            }
        } else {
            stalagmite_height = 0;
        }
        let (actual_tite, actual_mite);
        if let (Some(cy), Some(fy)) = (ceiling, floor)
            && cy - stalactite_height <= fy + stalagmite_height
        {
            let lowest_bottom = (cy - stalactite_height).max(fy + 1);
            let highest_top = (fy + stalagmite_height).min(cy - 1);
            let bottom = random.next_int_bound(highest_top + 1 - lowest_bottom + 1) + lowest_bottom;
            actual_tite = cy - bottom;
            actual_mite = bottom - 1 - fy;
        } else {
            actual_tite = stalactite_height;
            actual_mite = stalagmite_height;
        }
        let merge_tips = random.next_boolean()
            && actual_tite > 0
            && actual_mite > 0
            && column_height.is_some_and(|h| actual_tite + actual_mite == h);
        if let Some(cy) = ceiling {
            self.blocks
                .grow(r, at(cy - 1), Dir::Down, actual_tite, merge_tips);
        }
        if let Some(fy) = floor {
            self.blocks
                .grow(r, at(fy + 1), Dir::Up, actual_mite, merge_tips);
        }
    }

    fn can_place_pool(&self, r: &Region, p: Pos) -> bool {
        let s = r.get(p.0, p.1, p.2);
        if is(s, "minecraft:water")
            || block(s) == block(self.blocks.base)
            || block(s) == block(self.blocks.pointed)
        {
            return false;
        }
        let above = r.get(p.0, p.1 + 1, p.2);
        if fluid_water(above) {
            return false;
        }
        let adjacent = |q: Pos| {
            let s = r.get(q.0, q.1, q.2);
            is_tag(s, "minecraft:base_stone_overworld") || fluid_water(s)
        };
        for d in Dir::HORIZONTAL {
            if !adjacent(offset(p, d)) {
                return false;
            }
        }
        adjacent(offset(p, Dir::Down))
    }

    fn replace_with_base(&self, r: &mut Region, first: Pos, max_count: i32, dir: Dir) {
        let mut p = first;
        for _ in 0..max_count {
            if !self.blocks.place_base_if_possible(r, p) {
                return;
            }
            p = offset(p, dir);
        }
    }
}

// ---------------------------------------------------------------- the end spikes

struct EndSpike {
    cx: i32,
    cz: i32,
    radius: i32,
    height: i32,
    guarded: bool,
}

/// `EndSpikeFeature.getSpikesForLevel`.
fn end_spikes(seed: i64) -> Vec<EndSpike> {
    use crate::vanilla::random::LegacyRandom;
    let key = LegacyRandom::new(seed).next_long() & 65535;
    let mut random = LegacyRandom::new(key);
    let mut sizes: Vec<i32> = (0..10).collect();
    for i in (2..=10usize).rev() {
        let swap_to = random.next_int_bound(i as i32) as usize;
        sizes.swap(swap_to, i - 1);
    }
    (0..10)
        .map(|i| {
            let a = 2.0 * (-std::f64::consts::PI + (std::f64::consts::PI / 10.0) * i as f64);
            let size = sizes[i];
            EndSpike {
                cx: (42.0 * a.cos()).floor() as i32,
                cz: (42.0 * a.sin()).floor() as i32,
                radius: 2 + size / 3,
                height: 76 + size * 3,
                guarded: size == 1 || size == 2,
            }
        })
        .collect()
}

fn place_end_spikes(env: &Env, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
    let obsidian = block_state(&Value::String("minecraft:obsidian".into()));
    let air = block_state(&Value::String("minecraft:air".into()));
    let bedrock = block_state(&Value::String("minecraft:bedrock".into()));
    let fire = block_state(&Value::String("minecraft:fire".into()));
    let bars = block_state(&Value::String("minecraft:iron_bars".into()));
    for spike in end_spikes(env.seed) {
        if (origin.0 >> 4) != (spike.cx >> 4) || (origin.2 >> 4) != (spike.cz >> 4) {
            continue;
        }
        let radius = spike.radius;
        for z in spike.cz - radius..=spike.cz + radius {
            for y in r.min_y..=spike.height + 10 {
                for x in spike.cx - radius..=spike.cx + radius {
                    let (dx, dz) = (x - spike.cx, z - spike.cz);
                    if dx * dx + dz * dz <= radius * radius + 1 && y < spike.height {
                        r.set(x, y, z, obsidian);
                    } else if y > 65 {
                        r.set(x, y, z, air);
                    }
                }
            }
        }
        if spike.guarded {
            for dx in -2i32..=2 {
                for dz in -2i32..=2 {
                    for dy in 0..=3 {
                        let (x_side, z_side, top) = (dx.abs() == 2, dz.abs() == 2, dy == 3);
                        if x_side || z_side || top {
                            let x_edge = dx == -2 || dx == 2 || top;
                            let z_edge = dz == -2 || dz == 2 || top;
                            let b = |v: bool| if v { "true" } else { "false" };
                            let s = with(
                                with(
                                    with(
                                        with(bars, "north", b(x_edge && dz != -2)),
                                        "south",
                                        b(x_edge && dz != 2),
                                    ),
                                    "west",
                                    b(z_edge && dx != -2),
                                ),
                                "east",
                                b(z_edge && dx != 2),
                            );
                            r.set(spike.cx + dx, spike.height + dy, spike.cz + dz, s);
                        }
                    }
                }
            }
        }
        // The end crystal entity is not generated; its rotation still consumes a random float.
        random.next_float();
        r.set(spike.cx, spike.height, spike.cz, bedrock);
        r.set(spike.cx, spike.height + 1, spike.cz, fire);
    }
    true
}

#[cfg(test)]
mod shell_tests {
    #[test]
    fn blob_and_delta_shells_preserve_order_and_cutoff() {
        for (rx, ry, rz) in [(0i32, 0i32, 0i32), (4, 0, 6), (2, 3, 1), (3, 2, 5)] {
            let mut want = Vec::new();
            for x in -rx..=rx {
                for y in -ry..=ry {
                    for z in -rz..=rz {
                        if x.abs() + y.abs() + z.abs() <= rx.max(ry).max(rz) {
                            want.push((x, y, z));
                        }
                    }
                }
            }
            want.sort_by_key(|&(x, y, z)| (x.abs() + y.abs() + z.abs(), x, y, -z));
            let mut got = Vec::new();
            super::visit_manhattan((10, -8, 12), rx, ry, rz, |(x, y, z)| got.push((x - 10, y + 8, z - 12)));
            assert_eq!(got, want);
        }
    }
}

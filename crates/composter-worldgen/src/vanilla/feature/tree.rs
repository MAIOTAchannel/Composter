//! `TreeFeature`: trunk, foliage and root placers, tree decorators and the leaf distance update.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;

use super::bu::*;
use super::providers::StateProvider;
use super::{DecoRandom, Hm, Pos, Region, Tags};
use crate::vanilla::provider::IntP;
use crate::vanilla::random::RandomSource;

/// Parses an `IntProvider` where a bare `{min_inclusive, max_inclusive}` means uniform.
fn ip(v: &Value) -> IntP {
    if v.is_object() && v.get("type").is_none() && v.get("min_inclusive").is_some() {
        return IntP::Uniform(v["min_inclusive"].as_i64().unwrap_or(0) as i32, v["max_inclusive"].as_i64().unwrap_or(0) as i32);
    }
    IntP::parse(v)
}

fn mul(p: Pos, d: Dir, n: i32) -> Pos {
    let s = d.step();
    (p.0 + s.0 * n, p.1 + s.1 * n, p.2 + s.2 * n)
}

fn up(p: Pos, n: i32) -> Pos {
    (p.0, p.1 + n, p.2)
}

fn dist_manhattan(a: Pos, b: Pos) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs() + (a.2 - b.2).abs()
}

// ---------------------------------------------------------------- Java HashSet<BlockPos> order

/// A `HashSet<BlockPos>` whose iteration order matches Java's.
#[derive(Default)]
pub struct JSet {
    items: Vec<Pos>,
    set: HashSet<Pos>,
}

fn block_pos_hash(p: Pos) -> i32 {
    p.1.wrapping_add(p.2.wrapping_mul(31)).wrapping_mul(31).wrapping_add(p.0)
}

impl JSet {
    pub fn add(&mut self, p: Pos) {
        if self.set.insert(p) {
            self.items.push(p);
        }
    }

    pub fn contains(&self, p: &Pos) -> bool {
        self.set.contains(p)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Iteration order of the Java `HashSet`.
    pub fn ordered(&self) -> Vec<Pos> {
        let mut n = 16usize;
        while self.items.len() * 4 > n * 3 {
            n *= 2;
        }
        let mut v: Vec<(usize, usize, Pos)> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let h = block_pos_hash(*p) as u32;
                let spread = h ^ (h >> 16);
                ((spread as usize) & (n - 1), i, *p)
            })
            .collect();
        v.sort_by_key(|e| (e.0, e.1));
        v.into_iter().map(|e| e.2).collect()
    }
}

/// A `java.util.HashSet<BlockPos>` with removal: elements live in power-of-two buckets in
/// insertion order, the table doubles past 3/4 load and never shrinks.
pub struct JHashSet {
    table: Vec<Vec<Pos>>,
    size: usize,
}

impl Default for JHashSet {
    fn default() -> Self {
        JHashSet { table: vec![Vec::new(); 16], size: 0 }
    }
}

impl JHashSet {
    fn bucket(p: Pos, n: usize) -> usize {
        let h = block_pos_hash(p) as u32;
        ((h ^ (h >> 16)) as usize) & (n - 1)
    }

    pub fn add(&mut self, p: Pos) -> bool {
        let b = Self::bucket(p, self.table.len());
        if self.table[b].contains(&p) {
            return false;
        }
        self.table[b].push(p);
        self.size += 1;
        if self.size > self.table.len() * 3 / 4 {
            let n = self.table.len() * 2;
            let mut table = vec![Vec::new(); n];
            for bucket in &self.table {
                for &q in bucket {
                    table[Self::bucket(q, n)].push(q);
                }
            }
            self.table = table;
        }
        true
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// `iterator().next()` followed by `iterator.remove()`.
    pub fn pop_first(&mut self) -> Pos {
        let b = self.table.iter().position(|v| !v.is_empty()).expect("non-empty set");
        self.size -= 1;
        self.table[b].remove(0)
    }
}

/// `ObjectArrayList(set)` followed by a stable sort by y.
fn sorted_by_y(set: &JSet) -> Vec<Pos> {
    let mut v = set.ordered();
    v.sort_by_key(|p| p.1);
    v
}

// ---------------------------------------------------------------- shared helpers

fn valid_tree_pos(r: &Region, p: Pos) -> bool {
    let s = r.get(p.0, p.1, p.2);
    is_air(s) || is_tag(s, "minecraft:replaceable_by_trees")
}

fn is_air_or_leaves(r: &Region, p: Pos) -> bool {
    let s = r.get(p.0, p.1, p.2);
    is_air(s) || is_tag(s, "minecraft:leaves")
}

fn is_vine(r: &Region, p: Pos) -> bool {
    is(r.get(p.0, p.1, p.2), "minecraft:vine")
}

#[derive(Clone, Copy)]
struct Attach {
    pos: Pos,
    radius_offset: i32,
    height_offset: i32,
    size_x: i32,
    size_z: i32,
}

impl Attach {
    fn new(pos: Pos, radius_offset: i32, double_trunk: bool) -> Attach {
        let s = if double_trunk { 2 } else { 1 };
        Attach { pos, radius_offset, height_offset: 0, size_x: s, size_z: s }
    }

    fn double_trunk(&self) -> bool {
        self.size_x == 2 && self.size_z == 2
    }
}

#[derive(Default)]
struct Sets {
    roots: JSet,
    trunks: JSet,
    foliage: JSet,
    decorations: JSet,
}

// ---------------------------------------------------------------- feature size

enum Size {
    Two { limit: i32, lower: i32, upper: i32, min_clipped: Option<i32> },
    Three { limit: i32, upper_limit: i32, lower: i32, middle: i32, upper: i32, min_clipped: Option<i32> },
}

impl Size {
    fn parse(v: &Value) -> Option<Size> {
        let ty = v["type"].as_str()?;
        let g = |k: &str, d: i64| v.get(k).and_then(Value::as_i64).unwrap_or(d) as i32;
        let min_clipped = v.get("min_clipped_height").and_then(Value::as_i64).map(|x| x as i32);
        Some(match ty.strip_prefix("minecraft:").unwrap_or(ty) {
            "two_layers_feature_size" => Size::Two { limit: g("limit", 1), lower: g("lower_size", 0), upper: g("upper_size", 1), min_clipped },
            "three_layers_feature_size" => Size::Three {
                limit: g("limit", 1),
                upper_limit: g("upper_limit", 1),
                lower: g("lower_size", 0),
                middle: g("middle_size", 1),
                upper: g("upper_size", 1),
                min_clipped,
            },
            _ => return None,
        })
    }

    fn at_height(&self, tree_height: i32, y: i32) -> i32 {
        match self {
            Size::Two { limit, lower, upper, .. } => {
                if y < *limit {
                    *lower
                } else {
                    *upper
                }
            }
            Size::Three { limit, upper_limit, lower, middle, upper, .. } => {
                if y < *limit {
                    *lower
                } else if y >= tree_height - *upper_limit {
                    *upper
                } else {
                    *middle
                }
            }
        }
    }

    fn min_clipped(&self) -> Option<i32> {
        match self {
            Size::Two { min_clipped, .. } | Size::Three { min_clipped, .. } => *min_clipped,
        }
    }
}

// ---------------------------------------------------------------- trunk placers

enum TrunkKind {
    Straight,
    Forking,
    Giant,
    MegaJungle,
    DarkOak,
    Fancy,
    Bending { min_height_for_leaves: i32, bend_length: IntP },
    UpwardsBranching { extra_branch_steps: IntP, branch_prob: f32, extra_branch_length: IntP, can_grow_through: Arc<HashSet<u16>> },
    Cherry { branch_count: IntP, horizontal_length: IntP, start_lo: i32, start_hi: i32, end_offset: IntP },
    Poplar { above_branches: IntP, branch_amount: IntP },
}

struct Trunk {
    base_height: i32,
    rand_a: i32,
    rand_b: i32,
    kind: TrunkKind,
}

impl Trunk {
    fn parse(v: &Value, tags: &Tags) -> Option<Trunk> {
        let ty = v["type"].as_str()?;
        let ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
        let kind = match ty {
            "straight_trunk_placer" => TrunkKind::Straight,
            "forking_trunk_placer" => TrunkKind::Forking,
            "giant_trunk_placer" => TrunkKind::Giant,
            "mega_jungle_trunk_placer" => TrunkKind::MegaJungle,
            "dark_oak_trunk_placer" => TrunkKind::DarkOak,
            "fancy_trunk_placer" => TrunkKind::Fancy,
            "bending_trunk_placer" => TrunkKind::Bending {
                min_height_for_leaves: v.get("min_height_for_leaves").and_then(Value::as_i64).unwrap_or(1) as i32,
                bend_length: ip(&v["bend_length"]),
            },
            "upwards_branching_trunk_placer" => TrunkKind::UpwardsBranching {
                extra_branch_steps: ip(&v["extra_branch_steps"]),
                branch_prob: v["place_branch_per_log_probability"].as_f64()? as f32,
                extra_branch_length: ip(&v["extra_branch_length"]),
                can_grow_through: tags.holder_set(&v["can_grow_through"])?,
            },
            "cherry_trunk_placer" => {
                let s = &v["branch_start_offset_from_top"];
                TrunkKind::Cherry {
                    branch_count: ip(&v["branch_count"]),
                    horizontal_length: ip(&v["branch_horizontal_length"]),
                    start_lo: s["min_inclusive"].as_i64()? as i32,
                    start_hi: s["max_inclusive"].as_i64()? as i32,
                    end_offset: ip(&v["branch_end_offset_from_top"]),
                }
            }
            "poplar_trunk_placer" => TrunkKind::Poplar {
                above_branches: ip(&v["trunk_height_above_branches"]),
                branch_amount: ip(&v["branch_amount"]),
            },
            _ => return None,
        };
        Some(Trunk {
            base_height: v["base_height"].as_i64()? as i32,
            rand_a: v["height_rand_a"].as_i64()? as i32,
            rand_b: v["height_rand_b"].as_i64()? as i32,
            kind,
        })
    }

    fn tree_height(&self, random: &mut DecoRandom) -> i32 {
        self.base_height + random.next_int_bound(self.rand_a + 1) + random.next_int_bound(self.rand_b + 1)
    }

    fn valid_tree_pos(&self, r: &Region, p: Pos) -> bool {
        valid_tree_pos(r, p)
            || match &self.kind {
                TrunkKind::UpwardsBranching { can_grow_through, .. } => {
                    can_grow_through.contains(&block(r.get(p.0, p.1, p.2)))
                }
                _ => false,
            }
    }

    fn is_free(&self, r: &Region, p: Pos) -> bool {
        self.valid_tree_pos(r, p) || is_tag(r.get(p.0, p.1, p.2), "minecraft:logs")
    }
}


fn set_block(r: &mut Region, p: Pos, s: S) {
    r.set(p.0, p.1, p.2, s);
}

fn place_below_trunk(tree: &Tree, r: &mut Region, sets: &mut Sets, random: &mut DecoRandom, p: Pos) {
    if let Some(s) = tree.below_trunk.optional(r, random, p) {
        sets.trunks.add(p);
        set_block(r, p, s);
    }
}

fn axis_name(d: Dir) -> &'static str {
    ["x", "y", "z"][d.axis_max().0 as usize]
}

/// `placeLog(level, setter, random, pos, tree, modifier)` with an optional axis override.
fn place_log(
    tree: &Tree,
    trunk: &Trunk,
    r: &mut Region,
    sets: &mut Sets,
    random: &mut DecoRandom,
    p: Pos,
    axis: Option<&'static str>,
) -> bool {
    if trunk.valid_tree_pos(r, p) {
        let mut s = tree.trunk_provider.state(r, random, p);
        if let Some(a) = axis {
            s = with(s, "axis", a);
        }
        sets.trunks.add(p);
        set_block(r, p, s);
        true
    } else {
        false
    }
}

fn place_log_if_free(tree: &Tree, trunk: &Trunk, r: &mut Region, sets: &mut Sets, random: &mut DecoRandom, p: Pos) {
    if trunk.is_free(r, p) {
        place_log(tree, trunk, r, sets, random, p, None);
    }
}

impl Trunk {
    fn place(
        &self,
        tree: &Tree,
        r: &mut Region,
        sets: &mut Sets,
        random: &mut DecoRandom,
        height: i32,
        origin: Pos,
    ) -> Vec<Attach> {
        match &self.kind {
            TrunkKind::Straight => {
                place_below_trunk(tree, r, sets, random, up(origin, -1));
                for y in 0..height {
                    place_log(tree, self, r, sets, random, up(origin, y), None);
                }
                vec![Attach::new(up(origin, height), 0, false)]
            }
            TrunkKind::Giant | TrunkKind::MegaJungle => {
                let below = up(origin, -1);
                place_below_trunk(tree, r, sets, random, below);
                place_below_trunk(tree, r, sets, random, (below.0 + 1, below.1, below.2));
                place_below_trunk(tree, r, sets, random, (below.0, below.1, below.2 + 1));
                place_below_trunk(tree, r, sets, random, (below.0 + 1, below.1, below.2 + 1));
                for hh in 0..height {
                    place_log_if_free(tree, self, r, sets, random, (origin.0, origin.1 + hh, origin.2));
                    if hh < height - 1 {
                        place_log_if_free(tree, self, r, sets, random, (origin.0 + 1, origin.1 + hh, origin.2));
                        place_log_if_free(tree, self, r, sets, random, (origin.0 + 1, origin.1 + hh, origin.2 + 1));
                        place_log_if_free(tree, self, r, sets, random, (origin.0, origin.1 + hh, origin.2 + 1));
                    }
                }
                let mut attachments = vec![Attach::new(up(origin, height), 0, true)];
                if matches!(self.kind, TrunkKind::MegaJungle) {
                    let mut branch_height = height - 2 - random.next_int_bound(4);
                    while branch_height > height / 2 {
                        let angle = random.next_float() * (std::f32::consts::PI * 2.0);
                        let (mut bx, mut bz) = (0, 0);
                        for b in 0..5 {
                            bx = (1.5f32 + mth_cos(angle) * b as f32) as i32;
                            bz = (1.5f32 + mth_sin(angle) * b as f32) as i32;
                            let pos = (origin.0 + bx, origin.1 + branch_height - 3 + b / 2, origin.2 + bz);
                            place_log(tree, self, r, sets, random, pos, None);
                        }
                        attachments.push(Attach::new((origin.0 + bx, origin.1 + branch_height, origin.2 + bz), -2, false));
                        branch_height -= 2 + random.next_int_bound(4);
                    }
                }
                attachments
            }
            TrunkKind::Forking => {
                place_below_trunk(tree, r, sets, random, up(origin, -1));
                let mut attachments = Vec::new();
                let lean = Dir::random_horizontal(random);
                let lean_height = height - random.next_int_bound(4) - 1;
                let mut lean_steps = 3 - random.next_int_bound(3);
                let (mut tx, mut tz) = (origin.0, origin.2);
                let mut ey: Option<i32> = None;
                for yo in 0..height {
                    let yy = origin.1 + yo;
                    if yo >= lean_height && lean_steps > 0 {
                        let st = lean.step();
                        tx += st.0;
                        tz += st.2;
                        lean_steps -= 1;
                    }
                    if place_log(tree, self, r, sets, random, (tx, yy, tz), None) {
                        ey = Some(yy + 1);
                    }
                }
                if let Some(ey) = ey {
                    attachments.push(Attach::new((tx, ey, tz), 1, false));
                }
                tx = origin.0;
                tz = origin.2;
                let branch_dir = Dir::random_horizontal(random);
                if branch_dir != lean {
                    let branch_pos = lean_height - random.next_int_bound(2) - 1;
                    let mut branch_steps = 1 + random.next_int_bound(3);
                    ey = None;
                    let mut yo = branch_pos;
                    while yo < height && branch_steps > 0 {
                        if yo >= 1 {
                            let yy = origin.1 + yo;
                            let st = branch_dir.step();
                            tx += st.0;
                            tz += st.2;
                            if place_log(tree, self, r, sets, random, (tx, yy, tz), None) {
                                ey = Some(yy + 1);
                            }
                        }
                        yo += 1;
                        branch_steps -= 1;
                    }
                    if let Some(ey) = ey {
                        attachments.push(Attach::new((tx, ey, tz), 0, false));
                    }
                }
                attachments
            }
            TrunkKind::DarkOak => {
                let mut attachments = Vec::new();
                let below = up(origin, -1);
                place_below_trunk(tree, r, sets, random, below);
                place_below_trunk(tree, r, sets, random, (below.0 + 1, below.1, below.2));
                place_below_trunk(tree, r, sets, random, (below.0, below.1, below.2 + 1));
                place_below_trunk(tree, r, sets, random, (below.0 + 1, below.1, below.2 + 1));
                let lean = Dir::random_horizontal(random);
                let lean_height = height - random.next_int_bound(4);
                let mut lean_steps = 2 - random.next_int_bound(3);
                let (x, y, z) = origin;
                let (mut tx, mut tz) = (x, z);
                let ey = y + height - 1;
                for dy in 0..height {
                    if dy >= lean_height && lean_steps > 0 {
                        let st = lean.step();
                        tx += st.0;
                        tz += st.2;
                        lean_steps -= 1;
                    }
                    let yy = y + dy;
                    let p = (tx, yy, tz);
                    if is_air_or_leaves(r, p) {
                        place_log(tree, self, r, sets, random, p, None);
                        place_log(tree, self, r, sets, random, (tx + 1, yy, tz), None);
                        place_log(tree, self, r, sets, random, (tx, yy, tz + 1), None);
                        place_log(tree, self, r, sets, random, (tx + 1, yy, tz + 1), None);
                    }
                }
                attachments.push(Attach::new((tx, ey, tz), 0, true));
                for ox in -1..=2 {
                    for oz in -1..=2 {
                        if (!(0..=1).contains(&ox) || !(0..=1).contains(&oz)) && random.next_int_bound(3) <= 0 {
                            let length = random.next_int_bound(3) + 2;
                            for by in 0..length {
                                place_log(tree, self, r, sets, random, (x + ox, ey - by - 1, z + oz), None);
                            }
                            attachments.push(Attach::new((x + ox, ey, z + oz), 0, false));
                        }
                    }
                }
                attachments
            }
            TrunkKind::Fancy => self.place_fancy(tree, r, sets, random, height, origin),
            TrunkKind::Bending { min_height_for_leaves, bend_length } => {
                let dir = Dir::random_horizontal(random);
                let log_height = height - 1;
                let mut pos = origin;
                place_below_trunk(tree, r, sets, random, up(pos, -1));
                let mut points = Vec::new();
                for i in 0..=log_height {
                    if i + 1 >= log_height + random.next_int_bound(2) {
                        pos = offset(pos, dir);
                    }
                    if valid_tree_pos(r, pos) {
                        place_log(tree, self, r, sets, random, pos, None);
                    }
                    if i >= *min_height_for_leaves {
                        points.push(Attach::new(pos, 0, false));
                    }
                    pos = up(pos, 1);
                }
                let dir_length = bend_length.sample(random);
                for _ in 0..=dir_length {
                    if valid_tree_pos(r, pos) {
                        place_log(tree, self, r, sets, random, pos, None);
                    }
                    points.push(Attach::new(pos, 0, false));
                    pos = offset(pos, dir);
                }
                points
            }
            TrunkKind::UpwardsBranching { extra_branch_steps, branch_prob, extra_branch_length, .. } => {
                let mut attachments = Vec::new();
                let mut log_pos;
                for height_pos in 0..height {
                    let current_height = origin.1 + height_pos;
                    log_pos = (origin.0, current_height, origin.2);
                    if place_log(tree, self, r, sets, random, log_pos, None)
                        && height_pos < height - 1
                        && random.next_float() < *branch_prob
                    {
                        let branch_dir = Dir::random_horizontal(random);
                        let branch_len = extra_branch_length.sample(random);
                        let branch_pos = (branch_len - extra_branch_length.sample(random) - 1).max(0);
                        let branch_steps = extra_branch_steps.sample(random);
                        // placeBranch
                        let mut height_along = current_height + branch_pos;
                        let (mut lx, mut lz) = (log_pos.0, log_pos.2);
                        let mut idx = branch_pos;
                        let mut steps = branch_steps;
                        while idx < height && steps > 0 {
                            if idx >= 1 {
                                let placement_height = current_height + idx;
                                let st = branch_dir.step();
                                lx += st.0;
                                lz += st.2;
                                height_along = placement_height;
                                let p = (lx, placement_height, lz);
                                if place_log(tree, self, r, sets, random, p, None) {
                                    height_along += 1;
                                }
                                attachments.push(Attach::new(p, 0, false));
                            }
                            idx += 1;
                            steps -= 1;
                        }
                        if height_along - current_height > 1 {
                            let foliage_pos = (lx, height_along, lz);
                            attachments.push(Attach::new(foliage_pos, 0, false));
                            attachments.push(Attach::new(up(foliage_pos, -2), 0, false));
                        }
                    }
                    if height_pos == height - 1 {
                        attachments.push(Attach::new((origin.0, current_height + 1, origin.2), 0, false));
                    }
                }
                attachments
            }
            TrunkKind::Cherry { branch_count, horizontal_length, start_lo, start_hi, end_offset } => {
                place_below_trunk(tree, r, sets, random, up(origin, -1));
                let uni = |random: &mut DecoRandom, lo: i32, hi: i32| random.next_int_bound(hi - lo + 1) + lo;
                let first = (height - 1 + uni(random, *start_lo, *start_hi)).max(0);
                let mut second = (height - 1 + uni(random, *start_lo, *start_hi - 1)).max(0);
                if second >= first {
                    second += 1;
                }
                let count = branch_count.sample(random);
                let has_middle = count == 3;
                let has_both = count >= 2;
                let trunk_height = if has_middle {
                    height
                } else if has_both {
                    first.max(second) + 1
                } else {
                    first + 1
                };
                for y in 0..trunk_height {
                    place_log(tree, self, r, sets, random, up(origin, y), None);
                }
                let mut attachments = Vec::new();
                if has_middle {
                    attachments.push(Attach::new(up(origin, trunk_height), 0, false));
                }
                let tree_dir = Dir::random_horizontal(random);
                let axis = axis_name(tree_dir);
                attachments.push(self.cherry_branch(
                    tree, r, sets, random, height, origin, axis, tree_dir, first, first < trunk_height - 1,
                    horizontal_length, end_offset,
                ));
                if has_both {
                    attachments.push(self.cherry_branch(
                        tree, r, sets, random, height, origin, axis, tree_dir.opposite(), second, second < trunk_height - 1,
                        horizontal_length, end_offset,
                    ));
                }
                attachments
            }
            TrunkKind::Poplar { above_branches, branch_amount } => {
                place_below_trunk(tree, r, sets, random, up(origin, -1));
                let up_to_branches = height - above_branches.sample(random);
                for y in 0..height {
                    place_log(tree, self, r, sets, random, up(origin, y), None);
                    // Direction.allShuffled filtered to horizontal
                    let mut dirs: Vec<Dir> = Dir::ALL.to_vec();
                    shuffle(&mut dirs, random);
                    dirs.retain(|d| !matches!(d, Dir::Up | Dir::Down));
                    if up_to_branches - 1 == y {
                        let branches = branch_amount.sample(random);
                        for d in dirs.iter().take(branches as usize) {
                            place_log(tree, self, r, sets, random, mul(up(origin, y), *d, 1), Some(axis_name(*d)));
                        }
                    }
                }
                vec![Attach::new(up(origin, up_to_branches), 0, false)]
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cherry_branch(
        &self,
        tree: &Tree,
        r: &mut Region,
        sets: &mut Sets,
        random: &mut DecoRandom,
        height: i32,
        origin: Pos,
        axis: &'static str,
        dir: Dir,
        offset_from_origin: i32,
        middle_continues: bool,
        horizontal_length: &IntP,
        end_offset: &IntP,
    ) -> Attach {
        let mut log_pos = up(origin, offset_from_origin);
        let end_off = height - 1 + end_offset.sample(random);
        let extend_away = middle_continues || end_off < offset_from_origin;
        let distance_to_trunk = horizontal_length.sample(random) + if extend_away { 1 } else { 0 };
        let branch_end = up(mul(origin, dir, distance_to_trunk), end_off);
        let steps_h = if extend_away { 2 } else { 1 };
        for _ in 0..steps_h {
            log_pos = offset(log_pos, dir);
            place_log(tree, self, r, sets, random, log_pos, Some(axis));
        }
        let vertical = if branch_end.1 > log_pos.1 { Dir::Up } else { Dir::Down };
        loop {
            let distance = dist_manhattan(log_pos, branch_end);
            if distance == 0 {
                return Attach::new(up(branch_end, 1), 0, false);
            }
            let chance = (branch_end.1 - log_pos.1).abs() as f32 / distance as f32;
            let grow_vertically = random.next_float() < chance;
            log_pos = offset(log_pos, if grow_vertically { vertical } else { dir });
            place_log(tree, self, r, sets, random, log_pos, if grow_vertically { None } else { Some(axis) });
        }
    }

    fn place_fancy(
        &self,
        tree: &Tree,
        r: &mut Region,
        sets: &mut Sets,
        random: &mut DecoRandom,
        tree_height: i32,
        origin: Pos,
    ) -> Vec<Attach> {
        let height = tree_height + 2;
        let trunk_height = (height as f64 * 0.618).floor() as i32;
        place_below_trunk(tree, r, sets, random, up(origin, -1));
        let clusters_per_y = 1.min((1.382 + (1.0 * height as f64 / 13.0).powi(2)).floor() as i32);
        let trunk_top = origin.1 + trunk_height;
        let mut relative_y = height - 5;
        // (attachment, branch base y)
        let mut coords: Vec<(Attach, i32)> = vec![(Attach::new(up(origin, relative_y), 0, false), trunk_top)];
        while relative_y >= 0 {
            let shape = tree_shape(height, relative_y);
            if shape >= 0.0 {
                for _ in 0..clusters_per_y {
                    let radius = 1.0 * shape as f64 * (random.next_float() as f64 + 0.328);
                    let angle = (random.next_float() * 2.0f32) as f64 * std::f64::consts::PI;
                    let x = radius * angle.sin() + 0.5;
                    let z = radius * angle.cos() + 0.5;
                    let check_start = (origin.0 + x.floor() as i32, origin.1 + relative_y - 1, origin.2 + z.floor() as i32);
                    let check_end = up(check_start, 5);
                    if self.make_limb(tree, r, sets, random, check_start, check_end, false) {
                        let dx = origin.0 - check_start.0;
                        let dz = origin.2 - check_start.2;
                        let branch_height = check_start.1 as f64 - ((dx * dx + dz * dz) as f64).sqrt() * 0.381;
                        let branch_top = if branch_height > trunk_top as f64 { trunk_top } else { branch_height as i32 };
                        let base = (origin.0, branch_top, origin.2);
                        if self.make_limb(tree, r, sets, random, base, check_start, false) {
                            coords.push((Attach::new(check_start, 0, false), base.1));
                        }
                    }
                }
            }
            relative_y -= 1;
        }
        self.make_limb(tree, r, sets, random, origin, up(origin, trunk_height), true);
        // makeBranches
        for (attach, branch_base) in &coords {
            let base = (origin.0, *branch_base, origin.2);
            if base != attach.pos && trim_branches(height, *branch_base - origin.1) {
                self.make_limb(tree, r, sets, random, base, attach.pos, true);
            }
        }
        let mut out = Vec::new();
        for (attach, branch_base) in &coords {
            if trim_branches(height, *branch_base - origin.1) {
                out.push(*attach);
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn make_limb(
        &self,
        tree: &Tree,
        r: &mut Region,
        sets: &mut Sets,
        random: &mut DecoRandom,
        start: Pos,
        end: Pos,
        do_place: bool,
    ) -> bool {
        if !do_place && start == end {
            return true;
        }
        let delta = (end.0 - start.0, end.1 - start.1, end.2 - start.2);
        let steps = delta.0.abs().max(delta.1.abs()).max(delta.2.abs());
        let dx = delta.0 as f32 / steps as f32;
        let dy = delta.1 as f32 / steps as f32;
        let dz = delta.2 as f32 / steps as f32;
        for i in 0..=steps {
            let p = (
                start.0 + (0.5f32 + i as f32 * dx).floor() as i32,
                start.1 + (0.5f32 + i as f32 * dy).floor() as i32,
                start.2 + (0.5f32 + i as f32 * dz).floor() as i32,
            );
            if do_place {
                let xd = (p.0 - start.0).abs();
                let zd = (p.2 - start.2).abs();
                let maxd = xd.max(zd);
                let axis = if maxd > 0 {
                    if xd == maxd {
                        "x"
                    } else {
                        "z"
                    }
                } else {
                    "y"
                };
                place_log(tree, self, r, sets, random, p, Some(axis));
            } else if !self.is_free(r, p) {
                return false;
            }
        }
        true
    }
}

fn trim_branches(height: i32, local_y: i32) -> bool {
    local_y as f64 >= height as f64 * 0.2
}

fn tree_shape(height: i32, y: i32) -> f32 {
    if (y as f32) < height as f32 * 0.3f32 {
        return -1.0;
    }
    let radius = height as f32 / 2.0f32;
    let adjacent = radius - y as f32;
    let mut distance = (radius * radius - adjacent * adjacent).sqrt();
    if adjacent == 0.0 {
        distance = radius;
    } else if adjacent.abs() >= radius {
        return 0.0;
    }
    distance * 0.5f32
}

fn mth_sin(a: f32) -> f32 {
    crate::vanilla::carver::msin(a as f64)
}

fn mth_cos(a: f32) -> f32 {
    crate::vanilla::carver::msin(a as f64 + std::f64::consts::FRAC_PI_2)
}

fn shuffle<T>(list: &mut [T], random: &mut DecoRandom) {
    let size = list.len();
    let mut i = size;
    while i > 1 {
        let swap_to = random.next_int_bound(i as i32) as usize;
        list.swap(i - 1, swap_to);
        i -= 1;
    }
}

// ---------------------------------------------------------------- foliage placers

enum FoliageKind {
    Blob { height: i32 },
    Bush { height: i32 },
    Fancy { height: i32 },
    Spruce { trunk_height: IntP },
    Pine { height: IntP },
    Acacia,
    MegaPine { crown_height: IntP },
    MegaJungle { height: i32 },
    DarkOak,
    RandomSpread { foliage_height: IntP, attempts: i32 },
    Cherry { height: IntP, wide_hole: f32, corner_hole: f32, hanging: f32, hanging_ext: f32 },
    Poplar { height: IntP, side_hole: f32 },
}

struct Foliage {
    radius: IntP,
    offset: IntP,
    kind: FoliageKind,
}

impl Foliage {
    fn parse(v: &Value) -> Option<Foliage> {
        let ty = v["type"].as_str()?;
        let ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
        let h = |k: &str| v.get(k).and_then(Value::as_i64).map(|x| x as i32);
        let f = |k: &str| v.get(k).and_then(Value::as_f64).map(|x| x as f32);
        let kind = match ty {
            "blob_foliage_placer" => FoliageKind::Blob { height: h("height")? },
            "bush_foliage_placer" => FoliageKind::Bush { height: h("height")? },
            "fancy_foliage_placer" => FoliageKind::Fancy { height: h("height")? },
            "spruce_foliage_placer" => FoliageKind::Spruce { trunk_height: ip(&v["trunk_height"]) },
            "pine_foliage_placer" => FoliageKind::Pine { height: ip(&v["height"]) },
            "acacia_foliage_placer" => FoliageKind::Acacia,
            "mega_pine_foliage_placer" => FoliageKind::MegaPine { crown_height: ip(&v["crown_height"]) },
            "jungle_foliage_placer" => FoliageKind::MegaJungle { height: h("height")? },
            "dark_oak_foliage_placer" => FoliageKind::DarkOak,
            "random_spread_foliage_placer" => FoliageKind::RandomSpread {
                foliage_height: ip(&v["foliage_height"]),
                attempts: h("leaf_placement_attempts")?,
            },
            "cherry_foliage_placer" => FoliageKind::Cherry {
                height: ip(&v["height"]),
                wide_hole: f("wide_bottom_layer_hole_chance")?,
                corner_hole: f("corner_hole_chance")?,
                hanging: f("hanging_leaves_chance")?,
                hanging_ext: f("hanging_leaves_extension_chance")?,
            },
            "poplar_foliage_placer" => FoliageKind::Poplar { height: ip(&v["height"]), side_hole: f("side_hole_chance")? },
            _ => return None,
        };
        Some(Foliage { radius: ip(&v["radius"]), offset: ip(&v["offset"]), kind })
    }

    fn foliage_height(&self, random: &mut DecoRandom, tree_height: i32) -> i32 {
        match &self.kind {
            FoliageKind::Blob { height } | FoliageKind::Bush { height } | FoliageKind::Fancy { height } => *height,
            FoliageKind::MegaJungle { height } => *height,
            FoliageKind::Spruce { trunk_height } => 4.max(tree_height - trunk_height.sample(random)),
            FoliageKind::Pine { height } => height.sample(random),
            FoliageKind::Acacia => 0,
            FoliageKind::MegaPine { crown_height } => crown_height.sample(random),
            FoliageKind::DarkOak => 4,
            FoliageKind::RandomSpread { foliage_height, .. } => foliage_height.sample(random),
            FoliageKind::Cherry { height, .. } | FoliageKind::Poplar { height, .. } => height.sample(random),
        }
    }

    fn foliage_radius(&self, random: &mut DecoRandom, trunk_height: i32) -> i32 {
        let base = self.radius.sample(random);
        if let FoliageKind::Pine { .. } = self.kind {
            return base + random.next_int_bound((trunk_height + 1).max(1));
        }
        base
    }

    fn should_skip(&self, random: &mut DecoRandom, dx: i32, y: i32, dz: i32, cr: i32, double: bool) -> bool {
        match &self.kind {
            FoliageKind::Blob { .. } => dx == cr && dz == cr && (random.next_int_bound(2) == 0 || y == 0),
            FoliageKind::Bush { .. } => dx == cr && dz == cr && random.next_int_bound(2) == 0,
            FoliageKind::Fancy { .. } => {
                let a = dx as f32 + 0.5f32;
                let b = dz as f32 + 0.5f32;
                a * a + b * b > (cr * cr) as f32
            }
            FoliageKind::Spruce { .. } | FoliageKind::Pine { .. } => dx == cr && dz == cr && cr > 0,
            FoliageKind::Acacia => {
                if y == 0 {
                    (dx > 1 || dz > 1) && dx != 0 && dz != 0
                } else {
                    dx == cr && dz == cr && cr > 0
                }
            }
            FoliageKind::MegaPine { .. } | FoliageKind::MegaJungle { .. } => dx + dz >= 7 || dx * dx + dz * dz > cr * cr,
            FoliageKind::DarkOak => {
                if y == -1 && !double {
                    dx == cr && dz == cr
                } else if y == 1 {
                    dx + dz > cr * 2 - 2
                } else {
                    false
                }
            }
            FoliageKind::RandomSpread { .. } => false,
            FoliageKind::Cherry { wide_hole, corner_hole, .. } => {
                if y == -1 && (dx == cr || dz == cr) && random.next_float() < *wide_hole {
                    return true;
                }
                let corner = dx == cr && dz == cr;
                let wide = cr > 2;
                if wide {
                    corner || (dx + dz > cr * 2 - 2 && random.next_float() < *corner_hole)
                } else {
                    corner && random.next_float() < *corner_hole
                }
            }
            FoliageKind::Poplar { .. } => false,
        }
    }

    fn should_skip_signed(&self, random: &mut DecoRandom, dx: i32, y: i32, dz: i32, cr: i32, double: bool) -> bool {
        if let FoliageKind::DarkOak = self.kind
            && y == 0
            && double
            && (dx == -cr || dx >= cr)
            && (dz == -cr || dz >= cr)
        {
            return true;
        }
        let (min_dx, min_dz) = if double {
            (dx.abs().min((dx - 1).abs()), dz.abs().min((dz - 1).abs()))
        } else {
            (dx.abs(), dz.abs())
        };
        self.should_skip(random, min_dx, y, min_dz, cr, double)
    }

    #[allow(clippy::too_many_arguments)]
    fn place_leaves_row(
        &self,
        tree: &Tree,
        r: &mut Region,
        sets: &mut Sets,
        random: &mut DecoRandom,
        origin: Pos,
        cr: i32,
        y: i32,
        double: bool,
    ) {
        let off = if double { 1 } else { 0 };
        for dx in -cr..=cr + off {
            for dz in -cr..=cr + off {
                if !self.should_skip_signed(random, dx, y, dz, cr, double) {
                    try_place_leaf(tree, r, sets, random, (origin.0 + dx, origin.1 + y, origin.2 + dz));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn place_leaves_row_hanging(
        &self,
        tree: &Tree,
        r: &mut Region,
        sets: &mut Sets,
        random: &mut DecoRandom,
        origin: Pos,
        cr: i32,
        y: i32,
        double: bool,
        hang: f32,
        hang_ext: f32,
    ) {
        self.place_leaves_row(tree, r, sets, random, origin, cr, y, double);
        let off = if double { 1 } else { 0 };
        let log_pos = up(origin, -1);
        for along_edge in Dir::HORIZONTAL {
            let to_edge = along_edge.clockwise();
            let positive = to_edge.axis_max().1;
            let offset_to_edge = if positive { cr + off } else { cr };
            let mut pos = (origin.0, origin.1 + y - 1, origin.2);
            pos = mul(pos, to_edge, offset_to_edge);
            pos = mul(pos, along_edge, -cr);
            let mut along = -cr;
            while along < cr + off {
                let leaves_above = sets.foliage.contains(&up(pos, 1));
                if leaves_above && try_place_extension(tree, r, sets, random, hang, log_pos, pos) {
                    let below = up(pos, -1);
                    try_place_extension(tree, r, sets, random, hang_ext, log_pos, below);
                }
                along += 1;
                pos = offset(pos, along_edge);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn create(
        &self,
        tree: &Tree,
        r: &mut Region,
        sets: &mut Sets,
        random: &mut DecoRandom,
        att: &Attach,
        foliage_height: i32,
        leaf_radius: i32,
    ) {
        let offset_v = self.offset.sample(random);
        let double = att.double_trunk();
        let fh = foliage_height + att.height_offset;
        match &self.kind {
            FoliageKind::Blob { .. } | FoliageKind::Fancy { .. } => {
                if let FoliageKind::Fancy { .. } = self.kind {
                    let mut yo = offset_v;
                    while yo >= offset_v - foliage_height {
                        let cr = leaf_radius + if yo != offset_v && yo != offset_v - foliage_height { 1 } else { 0 };
                        self.place_leaves_row(tree, r, sets, random, att.pos, cr, yo, double);
                        yo -= 1;
                    }
                } else {
                    let mut yo = offset_v;
                    while yo >= offset_v - fh {
                        let cr = (leaf_radius + att.radius_offset - 1 - yo / 2).max(0);
                        self.place_leaves_row(tree, r, sets, random, att.pos, cr, yo, double);
                        yo -= 1;
                    }
                }
            }
            FoliageKind::Bush { .. } => {
                let mut yo = offset_v;
                while yo >= offset_v - fh {
                    let cr = leaf_radius + att.radius_offset - 1 - yo;
                    self.place_leaves_row(tree, r, sets, random, att.pos, cr, yo, double);
                    yo -= 1;
                }
            }
            FoliageKind::Spruce { .. } => {
                let mut cr = random.next_int_bound(2);
                let mut max_radius = 1;
                let mut min_radius = 0;
                let mut yo = offset_v;
                while yo >= -fh {
                    self.place_leaves_row(tree, r, sets, random, att.pos, cr, yo, double);
                    if cr >= max_radius {
                        cr = min_radius;
                        min_radius = 1;
                        max_radius = (max_radius + 1).min(leaf_radius + att.radius_offset);
                    } else {
                        cr += 1;
                    }
                    yo -= 1;
                }
            }
            FoliageKind::Pine { .. } => {
                let mut cr = 0;
                let mut yo = offset_v;
                while yo >= offset_v - fh {
                    self.place_leaves_row(tree, r, sets, random, att.pos, cr, yo, double);
                    if cr >= 1 && yo == offset_v - fh + 1 {
                        cr -= 1;
                    } else if cr < leaf_radius + att.radius_offset {
                        cr += 1;
                    }
                    yo -= 1;
                }
            }
            FoliageKind::Acacia => {
                let pos = up(att.pos, offset_v);
                self.place_leaves_row(tree, r, sets, random, pos, leaf_radius + att.radius_offset, -1 - fh, double);
                self.place_leaves_row(tree, r, sets, random, pos, leaf_radius - 1, -fh, double);
                self.place_leaves_row(tree, r, sets, random, pos, leaf_radius + att.radius_offset - 1, 0, double);
            }
            FoliageKind::MegaPine { .. } => {
                let fpos = att.pos;
                let mut prev = 0;
                let mut yy = fpos.1 - fh + offset_v;
                while yy <= fpos.1 + offset_v {
                    let yo = fpos.1 - yy;
                    let smooth = leaf_radius + att.radius_offset + ((yo as f32 / fh as f32 * 3.5f32).floor() as i32);
                    let jagged = if yo > 0 && smooth == prev && (yy & 1) == 0 { smooth + 1 } else { smooth };
                    self.place_leaves_row(tree, r, sets, random, (fpos.0, yy, fpos.2), jagged, 0, double);
                    prev = smooth;
                    yy += 1;
                }
            }
            FoliageKind::MegaJungle { .. } => {
                let leaf_height = (if double { foliage_height } else { 1 + random.next_int_bound(2) }) + att.height_offset;
                let mut yo = offset_v;
                while yo >= offset_v - leaf_height {
                    let cr = leaf_radius + att.radius_offset + 1 - yo;
                    self.place_leaves_row(tree, r, sets, random, att.pos, cr, yo, double);
                    yo -= 1;
                }
            }
            FoliageKind::DarkOak => {
                let pos = up(att.pos, offset_v);
                if double {
                    self.place_leaves_row(tree, r, sets, random, pos, leaf_radius + 2, -1, double);
                    self.place_leaves_row(tree, r, sets, random, pos, leaf_radius + 3, 0, double);
                    self.place_leaves_row(tree, r, sets, random, pos, leaf_radius + 2, 1, double);
                    if random.next_boolean() {
                        self.place_leaves_row(tree, r, sets, random, pos, leaf_radius, 2, double);
                    }
                } else {
                    self.place_leaves_row(tree, r, sets, random, pos, leaf_radius + 2, -1, double);
                    self.place_leaves_row(tree, r, sets, random, pos, leaf_radius + 1, 0, double);
                }
            }
            FoliageKind::RandomSpread { attempts, .. } => {
                let origin = att.pos;
                let fh = match &self.kind {
                    FoliageKind::RandomSpread { .. } => foliage_height,
                    _ => 0,
                };
                for _ in 0..*attempts {
                    let dx = random.next_int_bound(leaf_radius) - random.next_int_bound(leaf_radius);
                    let dy = random.next_int_bound(fh) - random.next_int_bound(fh);
                    let dz = random.next_int_bound(leaf_radius) - random.next_int_bound(leaf_radius);
                    try_place_leaf(tree, r, sets, random, (origin.0 + dx, origin.1 + dy, origin.2 + dz));
                }
            }
            FoliageKind::Cherry { hanging, hanging_ext, .. } => {
                let pos = up(att.pos, offset_v);
                let cr = leaf_radius + att.radius_offset - 1;
                self.place_leaves_row(tree, r, sets, random, pos, cr - 2, fh - 3, double);
                self.place_leaves_row(tree, r, sets, random, pos, cr - 1, fh - 4, double);
                let mut y = fh - 5;
                while y >= 0 {
                    self.place_leaves_row(tree, r, sets, random, pos, cr, y, double);
                    y -= 1;
                }
                self.place_leaves_row_hanging(tree, r, sets, random, pos, cr, -1, double, *hanging, *hanging_ext);
                self.place_leaves_row_hanging(tree, r, sets, random, pos, cr - 1, -2, double, *hanging, *hanging_ext);
            }
            FoliageKind::Poplar { side_hole, .. } => {
                let pos = up(att.pos, offset_v);
                let cr = leaf_radius + att.radius_offset - 1;
                let flip = random.next_boolean();
                let h = fh;
                let row = |this: &Foliage, r: &mut Region, sets: &mut Sets, random: &mut DecoRandom, cr: i32, y: i32| {
                    this.poplar_row(tree, r, sets, random, pos, cr, y, double, h, flip, *side_hole);
                };
                row(self, r, sets, random, cr - 2, h - 1);
                row(self, r, sets, random, cr - 1, h - 2);
                row(self, r, sets, random, cr - 1, h - 3);
                let mut y = h - 4;
                while y >= 1 {
                    row(self, r, sets, random, cr, y);
                    y -= 1;
                }
                self.poplar_replace_with_log(tree, r, sets, random, pos, cr, h - 4, double, h, flip);
                row(self, r, sets, random, cr - 1, 0);
                row(self, r, sets, random, (cr - 2).clamp(1, 2), -1);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn poplar_row(
        &self,
        tree: &Tree,
        r: &mut Region,
        sets: &mut Sets,
        random: &mut DecoRandom,
        origin: Pos,
        cr: i32,
        y: i32,
        double: bool,
        fh: i32,
        flip: bool,
        side_hole: f32,
    ) {
        let off = if double { 1 } else { 0 };
        for dx in -cr..=cr + off {
            for dz in -cr..=cr + off {
                let partial = fh - 1 == y || fh - 2 == y;
                let cut = poplar_corner_cut(dx, dz, cr, partial, flip);
                let (adx, adz) = (dx.abs(), dz.abs());
                let edge = adx == cr || adz == cr;
                let skip = if partial && edge {
                    true
                } else {
                    let extra = if random.next_float() <= side_hole { 1 } else { 0 };
                    !(adx + adz <= cr * 2 - (cut + extra))
                };
                if !skip {
                    try_place_leaf(tree, r, sets, random, (origin.0 + dx, origin.1 + y, origin.2 + dz));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn poplar_replace_with_log(
        &self,
        tree: &Tree,
        r: &mut Region,
        sets: &mut Sets,
        random: &mut DecoRandom,
        origin: Pos,
        cr: i32,
        y: i32,
        double: bool,
        fh: i32,
        flip: bool,
    ) {
        let off = if double { 1 } else { 0 };
        for dx in -cr..=cr + off {
            for dz in -cr..=cr + off {
                let (adz, adx) = (dz.abs(), dx.abs());
                let partial = fh - 1 == y || fh - 2 == y;
                let cut = poplar_corner_cut(dx, dz, cr, partial, flip);
                if adx + adz <= cr * 2 - (cut + 2) && ((adz == 0 && cr - adx >= 4) || (adx == 0 && cr - adz >= 4)) {
                    let pos = (origin.0 + dx, origin.1 + y, origin.2 + dz);
                    // tryPlaceLog: replaces a leaf block of the foliage state by a sideways log.
                    let foliage_state = tree.foliage.state(r, random, pos);
                    if r.get(pos.0, pos.1, pos.2) == foliage_state {
                        let axis = if adz == 0 { "x" } else { "z" };
                        let s = with(tree.trunk_provider.state(r, random, pos), "axis", axis);
                        sets.foliage.add(pos);
                        set_block(r, pos, s);
                    }
                }
            }
        }
    }
}

fn poplar_corner_cut(dx: i32, dz: i32, cr: i32, partial: bool, flip: bool) -> i32 {
    let small = if flip {
        (dx > 0 && dz > 0) || (dz < 0 && dx < 0)
    } else {
        (dx > 0 && dz < 0) || (dz > 0 && dx < 0)
    };
    if small {
        cr - 1
    } else if partial {
        cr + 1
    } else {
        cr
    }
}

fn try_place_leaf(tree: &Tree, r: &mut Region, sets: &mut Sets, random: &mut DecoRandom, p: Pos) -> bool {
    let here = r.get(p.0, p.1, p.2);
    let persistent = prop(here, "persistent") == Some("true");
    if !persistent && valid_tree_pos(r, p) {
        let mut s = tree.foliage.state(r, random, p);
        if has_prop(s, "waterlogged") {
            s = with_bool(s, "waterlogged", water_source(here));
        }
        sets.foliage.add(p);
        set_block(r, p, s);
        true
    } else {
        false
    }
}

fn try_place_extension(
    tree: &Tree,
    r: &mut Region,
    sets: &mut Sets,
    random: &mut DecoRandom,
    chance: f32,
    log_pos: Pos,
    pos: Pos,
) -> bool {
    if dist_manhattan(pos, log_pos) >= 7 {
        return false;
    }
    if random.next_float() > chance {
        return false;
    }
    try_place_leaf(tree, r, sets, random, pos)
}

// ---------------------------------------------------------------- roots

struct MangroveRoots {
    can_grow_through: Arc<HashSet<u16>>,
    muddy_roots_in: Arc<HashSet<u16>>,
    muddy_provider: StateProvider,
    max_width: i32,
    max_length: i32,
    skew: f32,
}

struct Root {
    trunk_offset_y: IntP,
    provider: StateProvider,
    above: Option<(StateProvider, f32)>,
    mangrove: MangroveRoots,
}

impl Root {
    fn parse(v: &Value, tags: &Tags) -> Option<Root> {
        let m = &v["mangrove_root_placement"];
        Some(Root {
            trunk_offset_y: ip(&v["trunk_offset_y"]),
            provider: StateProvider::parse(&v["root_provider"], tags)?,
            above: match v.get("above_root_placement") {
                Some(a) => Some((
                    StateProvider::parse(&a["above_root_provider"], tags)?,
                    a["above_root_placement_chance"].as_f64()? as f32,
                )),
                None => None,
            },
            mangrove: MangroveRoots {
                can_grow_through: tags.holder_set(&m["can_grow_through"])?,
                muddy_roots_in: tags.holder_set(&m["muddy_roots_in"])?,
                muddy_provider: StateProvider::parse(&m["muddy_roots_provider"], tags)?,
                max_width: m["max_root_width"].as_i64()? as i32,
                max_length: m["max_root_length"].as_i64()? as i32,
                skew: m["random_skew_chance"].as_f64()? as f32,
            },
        })
    }

    fn can_place_root(&self, r: &Region, p: Pos) -> bool {
        valid_tree_pos(r, p) || self.mangrove.can_grow_through.contains(&block(r.get(p.0, p.1, p.2)))
    }

    #[allow(clippy::if_same_then_else)]
    fn potential(&self, pos: Pos, prev_dir: Dir, random: &mut DecoRandom, root_origin: Pos) -> Vec<Pos> {
        let below = up(pos, -1);
        let next_to = offset(pos, prev_dir);
        let width = dist_manhattan(pos, root_origin);
        let max_w = self.mangrove.max_width;
        let skew = self.mangrove.skew;
        if width > max_w - 3 && width <= max_w {
            if random.next_float() < skew {
                vec![below, up(next_to, -1)]
            } else {
                vec![below]
            }
        } else if width > max_w {
            vec![below]
        } else if random.next_float() < skew {
            vec![below]
        } else if random.next_boolean() {
            vec![next_to]
        } else {
            vec![below]
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn simulate(
        &self,
        r: &Region,
        random: &mut DecoRandom,
        root_pos: Pos,
        dir: Dir,
        root_origin: Pos,
        out: &mut Vec<Pos>,
        layer: i32,
    ) -> bool {
        let max_len = self.mangrove.max_length;
        if layer != max_len && out.len() as i32 <= max_len {
            for pos in self.potential(root_pos, dir, random, root_origin) {
                if self.can_place_root(r, pos) {
                    out.push(pos);
                    if !self.simulate(r, random, pos, dir, root_origin, out, layer + 1) {
                        return false;
                    }
                }
            }
            true
        } else {
            false
        }
    }

    fn waterlog(&self, r: &Region, p: Pos, s: S) -> S {
        if has_prop(s, "waterlogged") {
            with_bool(s, "waterlogged", fluid_water(r.get(p.0, p.1, p.2)))
        } else {
            s
        }
    }

    fn place_root(&self, r: &mut Region, sets: &mut Sets, random: &mut DecoRandom, p: Pos) {
        let here = r.get(p.0, p.1, p.2);
        if self.mangrove.muddy_roots_in.contains(&block(here)) {
            let s = self.mangrove.muddy_provider.state(r, random, p);
            let s = self.waterlog(r, p, s);
            sets.roots.add(p);
            set_block(r, p, s);
            return;
        }
        if self.can_place_root(r, p) {
            let s = self.provider.state(r, random, p);
            let s = self.waterlog(r, p, s);
            sets.roots.add(p);
            set_block(r, p, s);
            if let Some((prov, chance)) = &self.above {
                let above = up(p, 1);
                if random.next_float() < *chance && is_air(r.get(above.0, above.1, above.2)) {
                    let s = prov.state(r, random, above);
                    let s = self.waterlog(r, above, s);
                    sets.roots.add(above);
                    set_block(r, above, s);
                }
            }
        }
    }

    fn place_roots(&self, r: &mut Region, sets: &mut Sets, random: &mut DecoRandom, origin: Pos, trunk_origin: Pos) -> bool {
        let mut roots: Vec<Pos> = Vec::new();
        let mut column = origin;
        while column.1 < trunk_origin.1 {
            if !self.can_place_root(r, column) {
                return false;
            }
            column = up(column, 1);
        }
        roots.push(up(trunk_origin, -1));
        for dir in Dir::HORIZONTAL {
            let pos = offset(trunk_origin, dir);
            let mut in_dir = Vec::new();
            if !self.simulate(r, random, pos, dir, trunk_origin, &mut in_dir, 0) {
                return false;
            }
            roots.extend(in_dir);
            roots.push(offset(trunk_origin, dir));
        }
        for p in roots {
            self.place_root(r, sets, random, p);
        }
        true
    }
}

// ---------------------------------------------------------------- decorators

enum Decorator {
    Beehive(f32),
    LeaveVine(f32),
    TrunkVine,
    AlterGround(StateProvider),
    AttachedToLeaves { probability: f32, excl_xz: i32, excl_y: i32, provider: StateProvider, required_empty: i32, directions: Vec<Dir> },
    AttachedToLogs { probability: f32, provider: StateProvider, directions: Vec<Dir> },
    PlaceOnGround { tries: i32, radius: i32, height: i32, provider: StateProvider },
    Cocoa(f32),
    ShelfMushroom(f32),
    CreakingHeart(f32),
    PaleMoss { leaves: f32, trunk: f32, ground: f32 },
}

impl Decorator {
    fn parse(v: &Value, tags: &Tags) -> Option<Decorator> {
        let ty = v["type"].as_str()?;
        let ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
        let f = |k: &str| v.get(k).and_then(Value::as_f64).map(|x| x as f32);
        let i = |k: &str, d: i64| v.get(k).and_then(Value::as_i64).unwrap_or(d) as i32;
        let dirs = |k: &str| -> Option<Vec<Dir>> {
            v[k].as_array()?.iter().map(|d| d.as_str().and_then(Dir::from_name)).collect()
        };
        Some(match ty {
            "beehive" => Decorator::Beehive(f("probability")?),
            "leave_vine" => Decorator::LeaveVine(f("probability")?),
            "trunk_vine" => Decorator::TrunkVine,
            "alter_ground" => Decorator::AlterGround(StateProvider::parse(&v["provider"], tags)?),
            "attached_to_leaves" => Decorator::AttachedToLeaves {
                probability: f("probability")?,
                excl_xz: i("exclusion_radius_xz", 0),
                excl_y: i("exclusion_radius_y", 0),
                provider: StateProvider::parse(&v["block_provider"], tags)?,
                required_empty: i("required_empty_blocks", 0),
                directions: dirs("directions")?,
            },
            "attached_to_logs" => Decorator::AttachedToLogs {
                probability: f("probability")?,
                provider: StateProvider::parse(&v["block_provider"], tags)?,
                directions: dirs("directions")?,
            },
            "place_on_ground" => Decorator::PlaceOnGround {
                tries: i("tries", 128),
                radius: i("radius", 2),
                height: i("height", 1),
                provider: StateProvider::parse(&v["block_state_provider"], tags)?,
            },
            "cocoa" => Decorator::Cocoa(f("probability")?),
            "shelf_mushroom" => Decorator::ShelfMushroom(f("probability")?),
            "creaking_heart" => Decorator::CreakingHeart(f("probability")?),
            "pale_moss" => Decorator::PaleMoss {
                leaves: f("leaves_probability")?,
                trunk: f("trunk_probability")?,
                ground: f("ground_probability")?,
            },
            _ => return None,
        })
    }
}

struct DecoCtx<'a> {
    logs: Vec<Pos>,
    leaves: Vec<Pos>,
    roots: Vec<Pos>,
    decorations: &'a mut JSet,
}

impl DecoCtx<'_> {
    fn set(&mut self, r: &mut Region, p: Pos, s: S) {
        self.decorations.add(p);
        set_block(r, p, s);
    }

    fn lowest_trunk_or_root(&self) -> Vec<Pos> {
        if self.roots.is_empty() {
            self.logs.clone()
        } else if !self.logs.is_empty() && self.roots[0].1 == self.logs[0].1 {
            let mut v = self.logs.clone();
            v.extend(self.roots.iter().copied());
            v
        } else {
            self.roots.clone()
        }
    }
}

fn is_air_at(r: &Region, p: Pos) -> bool {
    is_air(r.get(p.0, p.1, p.2))
}

fn place_vine(ctx: &mut DecoCtx, r: &mut Region, p: Pos, face: &'static str) {
    let s = with(st("minecraft:vine"), face, "true");
    ctx.set(r, p, s);
}

fn add_hanging_vine(ctx: &mut DecoCtx, r: &mut Region, pos: Pos, face: &'static str) {
    place_vine(ctx, r, pos, face);
    let mut max = 4;
    let mut q = up(pos, -1);
    while is_air_at(r, q) && max > 0 {
        place_vine(ctx, r, q, face);
        q = up(q, -1);
        max -= 1;
    }
}

impl Decorator {
    fn place(&self, ctx: &mut DecoCtx, r: &mut Region, random: &mut DecoRandom) {
        match self {
            Decorator::Beehive(prob) => {
                if ctx.logs.is_empty() || random.next_float() >= *prob {
                    return;
                }
                let first_log_y = ctx.logs[0].1;
                let last_log_y = ctx.logs[ctx.logs.len() - 1].1;
                let hive_y = if !ctx.leaves.is_empty() {
                    (ctx.leaves[0].1 - 1).max(first_log_y + 1)
                } else {
                    (first_log_y + 1 + random.next_int_bound(3)).min(last_log_y)
                };
                // SPAWN_DIRECTIONS: horizontal directions except north (the opposite of south).
                let spawn = [Dir::East, Dir::South, Dir::West];
                let mut placements: Vec<Pos> = Vec::new();
                for p in ctx.logs.iter().filter(|p| p.1 == hive_y) {
                    for d in spawn {
                        placements.push(offset(*p, d));
                    }
                }
                if placements.is_empty() {
                    return;
                }
                shuffle(&mut placements, random);
                let facing = Dir::South;
                if let Some(pos) = placements
                    .iter()
                    .find(|p| is_air_at(r, **p) && is_air_at(r, offset(**p, facing)))
                    .copied()
                {
                    let s = with(st("minecraft:bee_nest"), "facing", "south");
                    ctx.set(r, pos, s);
                    // The bees stored in the block entity consume random numbers.
                    // (`Occupant.create`: a bee with `min_ticks_in_hive` 600).
                    let bees = 2 + random.next_int_bound(2);
                    let mut stored = Vec::new();
                    for _ in 0..bees {
                        let ticks = random.next_int_bound(599);
                        let mut bee = composter_nbt::Compound::new();
                        bee.insert("id", "minecraft:bee");
                        let mut occupant = composter_nbt::Compound::new();
                        occupant.insert("entity_data", composter_nbt::Tag::Compound(bee));
                        occupant.insert("ticks_in_hive", ticks);
                        occupant.insert("min_ticks_in_hive", 600);
                        stored.push(composter_nbt::Tag::Compound(occupant));
                    }
                    let mut hive = composter_nbt::Compound::new();
                    hive.insert("id", "minecraft:beehive");
                    hive.insert("x", pos.0);
                    hive.insert("y", pos.1);
                    hive.insert("z", pos.2);
                    hive.insert("bees", composter_nbt::Tag::List(stored));
                    r.block_entities.insert(pos, hive);
                }
            }
            Decorator::LeaveVine(prob) => {
                let leaves = ctx.leaves.clone();
                for pos in leaves {
                    if random.next_float() < *prob {
                        let w = (pos.0 - 1, pos.1, pos.2);
                        if is_air_at(r, w) {
                            add_hanging_vine(ctx, r, w, "east");
                        }
                    }
                    if random.next_float() < *prob {
                        let e = (pos.0 + 1, pos.1, pos.2);
                        if is_air_at(r, e) {
                            add_hanging_vine(ctx, r, e, "west");
                        }
                    }
                    if random.next_float() < *prob {
                        let n = (pos.0, pos.1, pos.2 - 1);
                        if is_air_at(r, n) {
                            add_hanging_vine(ctx, r, n, "south");
                        }
                    }
                    if random.next_float() < *prob {
                        let s = (pos.0, pos.1, pos.2 + 1);
                        if is_air_at(r, s) {
                            add_hanging_vine(ctx, r, s, "north");
                        }
                    }
                }
            }
            Decorator::TrunkVine => {
                let logs = ctx.logs.clone();
                for pos in logs {
                    if random.next_int_bound(3) > 0 {
                        let w = (pos.0 - 1, pos.1, pos.2);
                        if is_air_at(r, w) {
                            place_vine(ctx, r, w, "east");
                        }
                    }
                    if random.next_int_bound(3) > 0 {
                        let e = (pos.0 + 1, pos.1, pos.2);
                        if is_air_at(r, e) {
                            place_vine(ctx, r, e, "west");
                        }
                    }
                    if random.next_int_bound(3) > 0 {
                        let n = (pos.0, pos.1, pos.2 - 1);
                        if is_air_at(r, n) {
                            place_vine(ctx, r, n, "south");
                        }
                    }
                    if random.next_int_bound(3) > 0 {
                        let s = (pos.0, pos.1, pos.2 + 1);
                        if is_air_at(r, s) {
                            place_vine(ctx, r, s, "north");
                        }
                    }
                }
            }
            Decorator::AlterGround(provider) => {
                let positions = ctx.lowest_trunk_or_root();
                if positions.is_empty() {
                    return;
                }
                let min_y = positions[0].1;
                for pos in positions.iter().filter(|p| p.1 == min_y) {
                    let circle = |ctx: &mut DecoCtx, r: &mut Region, random: &mut DecoRandom, c: Pos| {
                        for xx in -2i32..=2 {
                            for zz in -2i32..=2 {
                                if xx.abs() != 2 || zz.abs() != 2 {
                                    place_block_at(ctx, r, random, provider, (c.0 + xx, c.1, c.2 + zz));
                                }
                            }
                        }
                    };
                    circle(ctx, r, random, (pos.0 - 1, pos.1, pos.2 - 1));
                    circle(ctx, r, random, (pos.0 + 2, pos.1, pos.2 - 1));
                    circle(ctx, r, random, (pos.0 - 1, pos.1, pos.2 + 2));
                    circle(ctx, r, random, (pos.0 + 2, pos.1, pos.2 + 2));
                    for _ in 0..5 {
                        let placement = random.next_int_bound(64);
                        let xx = placement % 8;
                        let zz = placement / 8;
                        if xx == 0 || xx == 7 || zz == 0 || zz == 7 {
                            circle(ctx, r, random, (pos.0 - 3 + xx, pos.1, pos.2 - 3 + zz));
                        }
                    }
                }
            }
            Decorator::AttachedToLeaves { probability, excl_xz, excl_y, provider, required_empty, directions } => {
                let mut blacklist: HashSet<Pos> = HashSet::new();
                let mut leaves = ctx.leaves.clone();
                shuffle(&mut leaves, random);
                for leaf in leaves {
                    let dir = directions[random.next_int_bound(directions.len() as i32) as usize];
                    let placement = offset(leaf, dir);
                    if !blacklist.contains(&placement)
                        && random.next_float() < *probability
                        && (1..=*required_empty).all(|i| is_air_at(r, mul(leaf, dir, i)))
                    {
                        for x in placement.0 - excl_xz..=placement.0 + excl_xz {
                            for y in placement.1 - excl_y..=placement.1 + excl_y {
                                for z in placement.2 - excl_xz..=placement.2 + excl_xz {
                                    blacklist.insert((x, y, z));
                                }
                            }
                        }
                        let s = provider.state(r, random, placement);
                        ctx.set(r, placement, s);
                    }
                }
            }
            Decorator::AttachedToLogs { probability, provider, directions } => {
                let mut logs = ctx.logs.clone();
                shuffle(&mut logs, random);
                for log in logs {
                    let dir = directions[random.next_int_bound(directions.len() as i32) as usize];
                    let placement = offset(log, dir);
                    if random.next_float() <= *probability && is_air_at(r, placement) {
                        let s = provider.state(r, random, placement);
                        ctx.set(r, placement, s);
                    }
                }
            }
            Decorator::PlaceOnGround { tries, radius, height, provider } => {
                let positions = ctx.lowest_trunk_or_root();
                if positions.is_empty() {
                    return;
                }
                let min_y = positions[0].1;
                let (mut min_x, mut max_x, mut min_z, mut max_z) =
                    (positions[0].0, positions[0].0, positions[0].2, positions[0].2);
                for p in &positions {
                    if p.1 == min_y {
                        min_x = min_x.min(p.0);
                        max_x = max_x.max(p.0);
                        min_z = min_z.min(p.2);
                        max_z = max_z.max(p.2);
                    }
                }
                let (bx0, bx1) = (min_x - radius, max_x + radius);
                let (by0, by1) = (min_y - height, min_y + height);
                let (bz0, bz1) = (min_z - radius, max_z + radius);
                for _ in 0..*tries {
                    let x = random.next_int_between_inclusive(bx0, bx1);
                    let y = random.next_int_between_inclusive(by0, by1);
                    let z = random.next_int_between_inclusive(bz0, bz1);
                    let pos = (x, y, z);
                    let above = up(pos, 1);
                    let a = r.get(above.0, above.1, above.2);
                    let here = r.get(pos.0, pos.1, pos.2);
                    if (is_air(a) || is(a, "minecraft:vine"))
                        && composter_data::blocks::is_solid_render(composter_world::BlockState(here as u32))
                        && r.height(Hm::MotionBlockingNoLeaves, x, z) <= above.1
                    {
                        let s = provider.state(r, random, above);
                        ctx.set(r, above, s);
                    }
                }
            }
            Decorator::Cocoa(prob) => {
                if random.next_float() >= *prob || ctx.logs.is_empty() {
                    return;
                }
                let tree_y = ctx.logs[0].1;
                let logs = ctx.logs.clone();
                for pos in logs.into_iter().filter(|p| p.1 - tree_y <= 2) {
                    for dir in Dir::HORIZONTAL {
                        if random.next_float() <= 0.25f32 {
                            let opp = dir.opposite().step();
                            let cocoa = (pos.0 + opp.0, pos.1, pos.2 + opp.2);
                            if is_air_at(r, cocoa) {
                                let age = random.next_int_bound(3);
                                let s = with_int(with(st("minecraft:cocoa"), "facing", dir.name()), "age", age);
                                ctx.set(r, cocoa, s);
                            }
                        }
                    }
                }
            }
            Decorator::ShelfMushroom(prob) => {
                if random.next_float() >= *prob || ctx.logs.is_empty() {
                    return;
                }
                let first = ctx.logs[0];
                let last = ctx.logs[ctx.logs.len() - 1];
                let logs = ctx.logs.clone();
                if first.1 == last.1 {
                    let dirs: [Dir; 2] =
                        if first.0 != last.0 { [Dir::North, Dir::South] } else { [Dir::East, Dir::West] };
                    for log in logs {
                        for facing in dirs {
                            if !(random.next_float() > 0.25f32) {
                                let pos = (log.0 + facing.step().0, log.1, log.2 + facing.step().2);
                                if shelf_replaceable(r, pos)
                                    && !adjacent_shelf(r, pos)
                                    && !adjacent_shelf(r, log)
                                {
                                    place_shelf(ctx, r, random, pos, facing);
                                }
                            }
                        }
                    }
                } else {
                    let first_dir = Dir::random_horizontal(random);
                    let dirs = [first_dir, first_dir.clockwise()];
                    let base_y = logs[0].1;
                    for log in logs {
                        let dy = log.1 - base_y;
                        if (1..=4).contains(&dy) {
                            for facing in dirs {
                                if !(random.next_float() > 0.25f32) {
                                    let pos = (log.0 + facing.step().0, log.1, log.2 + facing.step().2);
                                    if shelf_replaceable(r, pos) && !is(r.get(pos.0, pos.1 - 1, pos.2), "minecraft:shelf_mushroom") {
                                        place_shelf(ctx, r, random, pos, facing);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Decorator::CreakingHeart(prob) => {
                if ctx.logs.is_empty() || random.next_float() >= *prob {
                    return;
                }
                let mut places = ctx.logs.clone();
                shuffle(&mut places, random);
                let found = places.into_iter().find(|p| {
                    Dir::ALL.iter().all(|d| is_tag(r.get(offset(*p, *d).0, offset(*p, *d).1, offset(*p, *d).2), "minecraft:logs"))
                });
                if let Some(p) = found {
                    let s = with(with(st("minecraft:creaking_heart"), "creaking_heart_state", "dormant"), "natural", "true");
                    ctx.set(r, p, s);
                }
            }
            Decorator::PaleMoss { leaves, trunk, ground } => {
                let mut logs = ctx.logs.clone();
                shuffle(&mut logs, random);
                if logs.is_empty() {
                    return;
                }
                let mut origin = logs[0];
                for l in &logs {
                    if l.1 < origin.1 {
                        origin = *l;
                    }
                }
                if random.next_float() < *ground {
                    pale_moss_patch(r, random, up(origin, 1));
                }
                for pos in ctx.logs.clone() {
                    if random.next_float() < *trunk {
                        let down = up(pos, -1);
                        if is_air_at(r, down) {
                            add_moss_hanger(ctx, r, random, down);
                        }
                    }
                }
                for pos in ctx.leaves.clone() {
                    if random.next_float() < *leaves {
                        let down = up(pos, -1);
                        if is_air_at(r, down) {
                            add_moss_hanger(ctx, r, random, down);
                        }
                    }
                }
            }
        }
    }
}

fn shelf_replaceable(r: &Region, p: Pos) -> bool {
    let s = r.get(p.0, p.1, p.2);
    if !replaceable(s) {
        return false;
    }
    // isWaterOrWaterNearby
    let water = |q: Pos| is(r.get(q.0, q.1, q.2), "minecraft:water");
    !(water(p) || water((p.0 + 1, p.1, p.2)) || water((p.0 - 1, p.1, p.2)) || water((p.0, p.1, p.2 - 1)) || water((p.0, p.1, p.2 + 1)))
}

fn adjacent_shelf(r: &Region, p: Pos) -> bool {
    Dir::HORIZONTAL.iter().any(|d| {
        let q = offset(p, *d);
        is(r.get(q.0, q.1, q.2), "minecraft:shelf_mushroom")
    })
}

fn place_shelf(ctx: &mut DecoCtx, r: &mut Region, random: &mut DecoRandom, p: Pos, facing: Dir) {
    let age = random.next_int_bound(2);
    let s = with_int(with(st("minecraft:shelf_mushroom"), "facing", facing.name()), "age", age);
    ctx.set(r, p, s);
}

fn place_block_at(ctx: &mut DecoCtx, r: &mut Region, random: &mut DecoRandom, provider: &StateProvider, pos: Pos) {
    let mut dy = 2;
    while dy >= -3 {
        let cursor = up(pos, dy);
        if let Some(s) = provider.optional(r, random, cursor) {
            ctx.set(r, cursor, s);
            break;
        }
        if !is_air_at(r, cursor) && dy < 0 {
            break;
        }
        dy -= 1;
    }
}

// ---------------------------------------------------------------- the tree

pub struct Tree {
    trunk_provider: StateProvider,
    foliage: StateProvider,
    below_trunk: StateProvider,
    trunk: Trunk,
    foliage_placer: Foliage,
    root: Option<Root>,
    size: Size,
    decorators: Vec<Decorator>,
    ignore_vines: bool,
}

impl Tree {
    pub fn parse(v: &Value, tags: &Tags) -> Option<Tree> {
        Some(Tree {
            trunk_provider: StateProvider::parse(&v["trunk_provider"], tags)?,
            foliage: StateProvider::parse(&v["foliage_provider"], tags)?,
            below_trunk: StateProvider::parse(&v["below_trunk_provider"], tags)?,
            trunk: Trunk::parse(&v["trunk_placer"], tags)?,
            foliage_placer: Foliage::parse(&v["foliage_placer"])?,
            root: match v.get("root_placer") {
                Some(r) => Some(Root::parse(r, tags)?),
                None => None,
            },
            size: Size::parse(&v["minimum_size"])?,
            decorators: v["decorators"].as_array()?.iter().map(|d| Decorator::parse(d, tags)).collect::<Option<Vec<_>>>()?,
            ignore_vines: v.get("ignore_vines").and_then(Value::as_bool).unwrap_or(false),
        })
    }

    fn max_free_height(&self, r: &Region, max_tree_height: i32, tree_pos: Pos) -> i32 {
        for y in 0..=max_tree_height + 1 {
            let rad = self.size.at_height(max_tree_height, y);
            for x in -rad..=rad {
                for z in -rad..=rad {
                    let p = (tree_pos.0 + x, tree_pos.1 + y, tree_pos.2 + z);
                    if !self.trunk.is_free(r, p) || (!self.ignore_vines && is_vine(r, p)) {
                        return y - 2;
                    }
                }
            }
        }
        max_tree_height
    }

    fn do_place(&self, r: &mut Region, sets: &mut Sets, random: &mut DecoRandom, origin: Pos) -> bool {
        let tree_height = self.trunk.tree_height(random);
        let foliage_height = self.foliage_placer.foliage_height(random, tree_height);
        let trunk_height = tree_height - foliage_height;
        let leaf_radius = self.foliage_placer.foliage_radius(random, trunk_height);
        let trunk_origin = match &self.root {
            Some(root) => up(origin, root.trunk_offset_y.sample(random)),
            None => origin,
        };
        let min_y = origin.1.min(trunk_origin.1);
        let max_y = origin.1.max(trunk_origin.1) + tree_height + 1;
        if min_y > r.min_y && max_y <= r.min_y + r.height {
            let clipped = self.max_free_height(r, tree_height, trunk_origin);
            let ok = clipped >= tree_height || self.size.min_clipped().is_some_and(|m| clipped >= m);
            if !ok {
                return false;
            }
            if let Some(root) = &self.root
                && !root.place_roots(r, sets, random, origin, trunk_origin)
            {
                return false;
            }
            let attachments = self.trunk.place(self, r, sets, random, clipped, trunk_origin);
            for att in &attachments {
                self.foliage_placer.create(self, r, sets, random, att, foliage_height, leaf_radius);
            }
            true
        } else {
            false
        }
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        let mut sets = Sets::default();
        let result = self.do_place(r, &mut sets, random, origin);
        if super::trace::ENABLED.load(std::sync::atomic::Ordering::Relaxed) {
            let rec = super::trace::TreeRecord {
                chunk: (r.cx, r.cz),
                level: super::trace::LEVEL.load(std::sync::atomic::Ordering::Relaxed),
                origin,
                placed: result,
                trunks: sets.trunks.items.iter().map(|p| (*p, r.get(p.0, p.1, p.2))).collect(),
                foliage: sets.foliage.items.iter().map(|p| (*p, r.get(p.0, p.1, p.2))).collect(),
                decorations: Vec::new(),
            };
            super::trace::TREES.lock().unwrap().push(rec);
        }
        if !(result && (!sets.trunks.is_empty() || !sets.foliage.is_empty())) {
            return false;
        }
        if !self.decorators.is_empty() {
            let mut ctx = DecoCtx {
                logs: sorted_by_y(&sets.trunks),
                leaves: sorted_by_y(&sets.foliage),
                roots: sorted_by_y(&sets.roots),
                decorations: &mut sets.decorations,
            };
            for d in &self.decorators {
                d.place(&mut ctx, r, random);
            }
        }
        if super::trace::ENABLED.load(std::sync::atomic::Ordering::Relaxed)
            && let Some(rec) = super::trace::TREES.lock().unwrap().last_mut()
        {
            rec.decorations = sets.decorations.items.iter().map(|p| (*p, r.get(p.0, p.1, p.2))).collect();
        }
        // BoundingBox.encapsulatingPositions
        let mut all: Vec<Pos> = Vec::new();
        for set in [&sets.roots, &sets.trunks, &sets.foliage, &sets.decorations] {
            all.extend(set.items.iter().copied());
        }
        if all.is_empty() {
            return false;
        }
        let min = all.iter().fold((i32::MAX, i32::MAX, i32::MAX), |a, p| (a.0.min(p.0), a.1.min(p.1), a.2.min(p.2)));
        let max = all.iter().fold((i32::MIN, i32::MIN, i32::MIN), |a, p| (a.0.max(p.0), a.1.max(p.1), a.2.max(p.2)));
        let shape = update_leaves(r, min, max, &sets);
        update_shape_at_edge(r, min, max, &shape);
        true
    }
}

/// `StructureTemplate.updateShapeAtEdge(level, 3, shape, min)`: every face of the voxel shape
/// `updateLeaves` filled updates the shape of the block on both sides of it (vines losing their
/// support, plants losing their soil, grass turning snowy ...), in `forAllFaces` order.
fn update_shape_at_edge(r: &mut Region, min: Pos, max: Pos, shape: &[bool]) {
    struct View<'a, 'b>(&'a Region<'b>);
    impl composter_blocks::BlockView for View<'_, '_> {
        fn block(&self, p: composter_world::BlockPos) -> Option<composter_world::BlockState> {
            self.0.loaded(p.x, p.y, p.z).then(|| composter_world::BlockState(u32::from(self.0.get(p.x, p.y, p.z))))
        }
    }
    let size = [max.0 - min.0 + 1, max.1 - min.1 + 1, max.2 - min.2 + 1];
    let full = |c: [i32; 3]| shape[((c[0] * size[1] + c[1]) * size[2] + c[2]) as usize];
    let face_of = |d: Dir| match d {
        Dir::Down => composter_world::Face::Down,
        Dir::Up => composter_world::Face::Up,
        Dir::North => composter_world::Face::North,
        Dir::South => composter_world::Face::South,
        Dir::West => composter_world::Face::West,
        Dir::East => composter_world::Face::East,
    };
    // (a, b, c) axes of the three `forAllAxisFaces` passes: x/y/z, z/x/y, y/z/x.
    for (aa, ba, ca) in [(0usize, 1usize, 2usize), (2, 0, 1), (1, 2, 0)] {
        let (neg, pos) = match ca {
            0 => (Dir::West, Dir::East),
            1 => (Dir::Down, Dir::Up),
            _ => (Dir::North, Dir::South),
        };
        for a in 0..size[aa] {
            for b in 0..size[ba] {
                let mut last = false;
                for c in 0..=size[ca] {
                    let mut at = [0; 3];
                    at[aa] = a;
                    at[ba] = b;
                    at[ca] = c;
                    let now = c != size[ca] && full(at);
                    let face = if !last && now {
                        Some((neg, at))
                    } else if last && !now {
                        at[ca] = c - 1;
                        Some((pos, at))
                    } else {
                        None
                    };
                    last = now;
                    let Some((d, at)) = face else { continue };
                    let p = (min.0 + at[0], min.1 + at[1], min.2 + at[2]);
                    let n = offset(p, d);
                    let bp = |q: Pos| composter_world::BlockPos::new(q.0, q.1, q.2);
                    let apply = |r: &mut Region, q: Pos, from: Dir| {
                        note_leaf_shape_update(r, q, offset(q, from));
                        let update = composter_blocks::neighbor_changed(&View(r), bp(q), face_of(from));
                        match update {
                            composter_blocks::NeighborUpdate::Unchanged => {}
                            composter_blocks::NeighborUpdate::Changed(s) => {
                                r.set(q.0, q.1, q.2, s.0 as u16);
                            }
                            composter_blocks::NeighborUpdate::Break => {
                                r.set(q.0, q.1, q.2, 0);
                            }
                        }
                    };
                    apply(r, p, d);
                    apply(r, n, d.opposite());
                }
            }
        }
    }
}

/// `LeavesBlock.getDistanceAt`.
fn leaf_distance_at(s: u16) -> i32 {
    if is_tag(s, "minecraft:logs") {
        0
    } else if super::is_leaves(s) {
        int_prop(s, "distance").unwrap_or(7)
    } else {
        7
    }
}

/// Whether `LeavesBlock.updateShape(state, neighbour)` schedules a block tick.
fn leaf_update_shape_ticks(leaf: u16, neighbour: u16) -> bool {
    let d = leaf_distance_at(neighbour) + 1;
    d != 1 || int_prop(leaf, "distance") != Some(d)
}

/// Records a scheduled leaf tick if `updateShape` on the block at `q` (a neighbour change at `from`)
/// would schedule one.
pub(crate) fn note_leaf_shape_update(r: &mut Region, q: Pos, from: Pos) {
    if !r.loaded(q.0, q.1, q.2) {
        return;
    }
    let s = r.get(q.0, q.1, q.2);
    if super::is_leaves(s) && leaf_update_shape_ticks(s, r.get(from.0, from.1, from.2)) {
        r.leaf_ticks.push(q);
    }
}

/// Runs the scheduled leaf ticks to completion: `LeavesBlock.tick` sets the distance from the
/// neighbours (`updateDistance`) and, when it changed, every neighbouring leaf schedules its own
/// tick. `get` is the block lookup; the changed blocks are returned.
pub(crate) fn settle_leaves(get: &dyn Fn(Pos) -> Option<u16>, ticks: &[Pos]) -> HashMap<Pos, u16> {
    let mut over: HashMap<Pos, u16> = HashMap::new();
    let mut queue: std::collections::VecDeque<Pos> = ticks.iter().copied().collect();
    let mut queued: HashSet<Pos> = queue.iter().copied().collect();
    let mut budget = 4_000_000usize;
    while let Some(p) = queue.pop_front() {
        queued.remove(&p);
        budget -= 1;
        if budget == 0 {
            break;
        }
        let cur = |q: Pos| over.get(&q).copied().or_else(|| get(q));
        let Some(s) = cur(p) else { continue };
        if !super::is_leaves(s) {
            continue;
        }
        let mut d = 7;
        for dir in Dir::ALL {
            let n = cur(offset(p, dir)).map_or(7, leaf_distance_at);
            d = d.min(n + 1);
            if d == 1 {
                break;
            }
        }
        let ns = with_int(s, "distance", d);
        if ns == s {
            continue;
        }
        over.insert(p, ns);
        for dir in [Dir::West, Dir::East, Dir::North, Dir::South, Dir::Down, Dir::Up] {
            let q = offset(p, dir);
            let Some(sq) = over.get(&q).copied().or_else(|| get(q)) else { continue };
            if super::is_leaves(sq) && leaf_update_shape_ticks(sq, ns) && queued.insert(q) {
                queue.push_back(q);
            }
        }
    }
    over
}

/// `TreeFeature.updateLeaves`: sets the `distance` property of the leaves around the logs and
/// returns the filled voxel shape (x-major, then y, then z).
fn update_leaves(r: &mut Region, min: Pos, max: Pos, sets: &Sets) -> Vec<bool> {
    let inside = |p: Pos| p.0 >= min.0 && p.0 <= max.0 && p.1 >= min.1 && p.1 <= max.1 && p.2 >= min.2 && p.2 <= max.2;
    let (sx, sy, sz) = ((max.0 - min.0 + 1) as usize, (max.1 - min.1 + 1) as usize, (max.2 - min.2 + 1) as usize);
    let mut shape = vec![false; sx * sy * sz];
    let idx = |p: Pos| (((p.0 - min.0) as usize * sy + (p.1 - min.1) as usize) * sz) + (p.2 - min.2) as usize;
    // Java `HashSet`s: `iterator().next()` takes the first element in bucket order, which
    // decides which leaves are reached first and so their final distance.
    let mut to_check: Vec<JHashSet> = (0..7).map(|_| JHashSet::default()).collect();
    for p in sets.decorations.items.iter().chain(sets.roots.items.iter()) {
        if inside(*p) {
            shape[idx(*p)] = true;
        }
    }
    for p in sets.trunks.ordered() {
        to_check[0].add(p);
    }
    let mut smallest = 0usize;
    loop {
        while smallest >= 7 || !to_check[smallest].is_empty() {
            if smallest >= 7 {
                return shape;
            }
            let pos = to_check[smallest].pop_first();
            if inside(pos) {
                if smallest != 0 {
                    let s = r.get(pos.0, pos.1, pos.2);
                    let ns = with_int(s, "distance", smallest as i32);
                    r.set(pos.0, pos.1, pos.2, ns);
                }
                shape[idx(pos)] = true;
                for d in Dir::ALL {
                    let n = offset(pos, d);
                    if inside(n) && !shape[idx(n)] {
                        let cur = r.get(n.0, n.1, n.2);
                        let dist = if is_tag(cur, "minecraft:logs") {
                            Some(0)
                        } else {
                            int_prop(cur, "distance")
                        };
                        if let Some(dist) = dist {
                            let nd = dist.min(smallest as i32 + 1);
                            if nd < 7 {
                                let nd = nd as usize;
                                to_check[nd].add(n);
                                smallest = smallest.min(nd);
                            }
                        }
                    }
                }
            }
        }
        smallest += 1;
    }
}

// Silence an unused import when the tree caches are not needed.
#[allow(dead_code)]
type _Unused = HashMap<(), ()>;

fn add_moss_hanger(ctx: &mut DecoCtx, r: &mut Region, random: &mut DecoRandom, mut pos: Pos) {
    while is_air_at(r, up(pos, -1)) && !(random.next_float() < 0.5) {
        ctx.set(r, pos, with(st("minecraft:pale_hanging_moss"), "tip", "false"));
        pos = up(pos, -1);
    }
    ctx.set(r, pos, with(st("minecraft:pale_hanging_moss"), "tip", "true"));
}

/// Places the `pale_moss_patch` configured feature (`PaleMossDecorator`).
fn pale_moss_patch(r: &mut Region, random: &mut DecoRandom, origin: Pos) {
    use std::sync::OnceLock;
    static PATCH: OnceLock<Option<super::extra::VegetationPatch>> = OnceLock::new();
    let patch = PATCH.get_or_init(|| {
        let data = crate::vanilla::data::WorldgenData::embedded();
        let tags = Tags::new(data);
        super::extra::VegetationPatch::parse(data.get("feature", "pale_moss_patch")?, &tags, false)
    });
    if let Some(p) = patch {
        let biome_has = HashMap::new();
        let env = super::Env { min_y: r.min_y, height: r.height, biome_has: &biome_has, seed: r.seed };
        p.place(&env, r, random, origin);
    }
}

// ---------------------------------------------------------------- fallen trees

pub struct FallenTree {
    trunk: StateProvider,
    log_length: IntP,
    stump_decorators: Vec<Decorator>,
    log_decorators: Vec<Decorator>,
}

impl FallenTree {
    pub fn parse(v: &Value, tags: &Tags) -> Option<FallenTree> {
        let decos = |k: &str| v[k].as_array()?.iter().map(|d| Decorator::parse(d, tags)).collect::<Option<Vec<_>>>();
        Some(FallenTree {
            trunk: StateProvider::parse(&v["trunk_provider"], tags)?,
            log_length: ip(&v["log_length"]),
            stump_decorators: decos("stump_decorators")?,
            log_decorators: decos("log_decorators")?,
        })
    }

    fn over_solid_ground(r: &Region, p: Pos) -> bool {
        face_sturdy(r.get(p.0, p.1 - 1, p.2), Dir::Up)
    }

    fn may_place_on(r: &Region, p: Pos) -> bool {
        valid_tree_pos(r, p) && Self::over_solid_ground(r, p)
    }

    fn decorate(&self, decorators: &[Decorator], r: &mut Region, random: &mut DecoRandom, logs: &JSet) {
        if decorators.is_empty() {
            return;
        }
        let mut decorations = JSet::default();
        let mut ctx = DecoCtx { logs: sorted_by_y(logs), leaves: Vec::new(), roots: Vec::new(), decorations: &mut decorations };
        for d in decorators {
            d.place(&mut ctx, r, random);
        }
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        // placeStump
        let s = self.trunk.state(r, random, origin);
        set_block(r, origin, s);
        let mut stump = JSet::default();
        stump.add(origin);
        self.decorate(&self.stump_decorators, r, random, &stump);
        let direction = Dir::random_horizontal(random);
        let log_length = self.log_length.sample(random) - 2;
        let mut start = mul(origin, direction, 2 + random.next_int_bound(2));
        // setGroundHeightForFallenLogStartPos
        start = up(start, 1);
        for _ in 0..6 {
            if Self::may_place_on(r, start) {
                break;
            }
            start = up(start, -1);
        }
        // canPlaceEntireFallenLog
        let mut gap = 0;
        let mut p = start;
        for _ in 0..log_length {
            if !valid_tree_pos(r, p) {
                return true;
            }
            if !Self::over_solid_ground(r, p) {
                gap += 1;
                if gap > 2 {
                    return true;
                }
            } else {
                gap = 0;
            }
            p = offset(p, direction);
        }
        // placeFallenLog
        let mut log = JSet::default();
        let mut p = start;
        for _ in 0..log_length {
            let s = with(self.trunk.state(r, random, p), "axis", axis_name(direction));
            set_block(r, p, s);
            log.add(p);
            p = offset(p, direction);
        }
        self.decorate(&self.log_decorators, r, random, &log);
        true
    }
}

#[cfg(test)]
mod leaf_tick_tests {
    use super::*;

    /// `LeavesBlock.tick` chains: a leaf next to a log gets distance 1, its neighbours follow.
    #[test]
    fn scheduled_leaf_ticks_settle_distances() {
        let log = st("minecraft:oak_log");
        let leaf = |d: i32| with_int(st("minecraft:oak_leaves"), "distance", d);
        let mut world: HashMap<Pos, u16> = HashMap::new();
        world.insert((0, 0, 0), log);
        world.insert((1, 0, 0), leaf(5));
        world.insert((2, 0, 0), leaf(6));
        world.insert((3, 0, 0), leaf(7));
        let get = |p: Pos| world.get(&p).copied().or(Some(0));
        let changed = settle_leaves(&get, &[(1, 0, 0)]);
        assert_eq!(changed.get(&(1, 0, 0)), Some(&leaf(1)));
        assert_eq!(changed.get(&(2, 0, 0)), Some(&leaf(2)));
        assert_eq!(changed.get(&(3, 0, 0)), Some(&leaf(3)));
    }

    /// Leaves that already have the right distance are left alone (no tick is scheduled by a
    /// neighbour that agrees with them).
    #[test]
    fn correct_leaf_does_not_reschedule() {
        let leaf = |d: i32| with_int(st("minecraft:oak_leaves"), "distance", d);
        assert!(!leaf_update_shape_ticks(leaf(1), st("minecraft:oak_log")));
        assert!(leaf_update_shape_ticks(leaf(2), st("minecraft:oak_log")));
        assert!(leaf_update_shape_ticks(leaf(2), leaf(1)));
    }
}

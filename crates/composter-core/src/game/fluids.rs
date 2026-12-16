//! Water and lava (`FlowingFluid`, `WaterFluid`, `LavaFluid`, `LiquidBlock`).
//!
//! Fluids are block states (`water` / `lava` with `level`, plus `waterlogged` blocks, kelp,
//! seagrass and bubble columns, whose fluid is a water source). Each change next to a fluid
//! (or of a fluid) schedules a fluid tick: 5 ticks for water, 30 for lava (overworld). The
//! ticks are the scheduled ticks of the chunk cache, named by fluid type (`minecraft:water`,
//! `minecraft:flowing_water`, ...), and are stored in the chunk's `fluid_ticks`.
//!
//! A tick of a flowing fluid recomputes its level from its neighbours (`getNewLiquid`:
//! drop-off 1 for water, 2 for lava; falling when fluid of the same kind is above; a new
//! source with two source neighbours over a solid block or a source, when the
//! `water_source_conversion` / `lava_source_conversion` game rule allows) and spreads
//! down first, then sideways towards the cheapest direction (`getSpread`, a slope search of 4
//! blocks for water, 2 for lava). Fluids only enter blocks of `#washed_away_by_fluids` and
//! containers (waterloggable blocks); water destroys what it enters with its drops, lava
//! without drops.
//!
//! Lava next to water becomes obsidian (source) or cobblestone, lava flowing down onto water
//! becomes stone, and lava over soul soil next to blue ice becomes basalt (`LiquidBlock`).
//! Buckets, cauldrons and the dispenser are in `bucket`. Sponges absorb water.
//!
//! The nether is supported: lava flows every 10 ticks and 7 blocks far there, and water cannot be
//! placed (a bucket empties, the water evaporates), see `Dimension::is_ultrawarm`.
//!
//! Bubble columns grow over soul sand and magma blocks (`bubble`) and push items and mobs.
//!
//! Not modelled: lava's random fire spreading, and burning (lava only hurts).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::OnceLock;

use composter_data::blocks::{self, FluidKind};
use composter_data::loot::LootContext;
use composter_data::tags;
use composter_world::{BlockPos, BlockState, Face};
use uuid::Uuid;

use super::Game;
use super::blocks::ContainerFate;
use super::phys::Bx;
use crate::extension::DamageCause;
use crate::session::GameMode;

mod bubble;
mod bucket;

const HORIZONTAL: [Face; 4] = [Face::North, Face::East, Face::South, Face::West];
const ALL: [Face; 6] = [
    Face::Down,
    Face::Up,
    Face::North,
    Face::South,
    Face::West,
    Face::East,
];
/// `LavaFluid.MIN_LEVEL_CUTOFF`: lava lower than this is replaced by water.
const LAVA_MIN_LEVEL_CUTOFF: f32 = 0.444_444_45;

#[derive(Default)]
pub(super) struct Fluids {
    /// The tick of each player's last bucket action, so one click is not applied twice.
    bucket_tick: HashMap<Uuid, u64>,
    depth: u8,
}

pub(super) fn is_fluid_tick(name: &str) -> bool {
    matches!(
        name,
        "minecraft:water" | "minecraft:flowing_water" | "minecraft:lava" | "minecraft:flowing_lava"
    )
}

/// The fluid of a block state (`FluidState`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Fl {
    pub kind: FluidKind,
    /// `1..=8`; 8 for sources and falling fluid.
    pub amount: u8,
    pub falling: bool,
    pub source: bool,
}

impl Fl {
    pub fn source(kind: FluidKind) -> Fl {
        Fl {
            kind,
            amount: 8,
            falling: false,
            source: true,
        }
    }

    fn flowing(kind: FluidKind, amount: u8, falling: bool) -> Fl {
        Fl {
            kind,
            amount,
            falling,
            source: false,
        }
    }

    /// `FluidState.getOwnHeight`.
    fn own_height(self) -> f32 {
        f32::from(self.amount) / 9.0
    }

    /// The `level` of the `water` / `lava` block holding it (`getLegacyLevel`).
    fn legacy_level(self) -> usize {
        if self.source {
            0
        } else {
            usize::from(8 - self.amount.min(8)) + if self.falling { 8 } else { 0 }
        }
    }

    fn type_name(self) -> &'static str {
        match (self.kind, self.source) {
            (FluidKind::Water, true) => "minecraft:water",
            (FluidKind::Water, false) => "minecraft:flowing_water",
            (FluidKind::Lava, true) => "minecraft:lava",
            (FluidKind::Lava, false) => "minecraft:flowing_lava",
        }
    }

    pub fn tick_delay(self, warm: bool) -> u64 {
        tick_delay(self.kind, warm)
    }
}

pub(super) fn tick_delay(kind: FluidKind, warm: bool) -> u64 {
    match kind {
        FluidKind::Water => 5,
        FluidKind::Lava if warm => 10,
        FluidKind::Lava => 30,
    }
}

fn slope_find_distance(kind: FluidKind, warm: bool) -> i32 {
    match kind {
        FluidKind::Water => 4,
        FluidKind::Lava if warm => 4,
        FluidKind::Lava => 2,
    }
}

fn drop_off(kind: FluidKind, warm: bool) -> i32 {
    match kind {
        FluidKind::Water => 1,
        FluidKind::Lava if warm => 1,
        FluidKind::Lava => 2,
    }
}

pub(super) fn fluid_of(state: BlockState) -> Option<Fl> {
    let f = blocks::fluid(state)?;
    Some(Fl {
        kind: f.kind,
        amount: f.amount,
        falling: !f.is_source && f.amount >= 8,
        source: f.is_source,
    })
}

struct Ids {
    water: u16,
    lava: u16,
    levels: [[BlockState; 16]; 2],
    barrier: BlockState,
    sponge: u16,
}

fn ids() -> &'static Ids {
    static IDS: OnceLock<Ids> = OnceLock::new();
    IDS.get_or_init(|| {
        let levels = |name: &str| {
            std::array::from_fn(|level| {
                blocks::state_from_properties(name, &[("level", &level.to_string())])
                    .expect("liquid level state")
            })
        };
        Ids {
            water: blocks::block_id_by_name("minecraft:water").unwrap(),
            lava: blocks::block_id_by_name("minecraft:lava").unwrap(),
            levels: [levels("minecraft:water"), levels("minecraft:lava")],
            barrier: blocks::default_state("minecraft:bedrock").unwrap(),
            sponge: blocks::block_id_by_name("minecraft:sponge").unwrap(),
        }
    })
}

/// The `water` / `lava` block of a fluid.
pub(super) fn liquid_block(fl: Fl) -> BlockState {
    let row = usize::from(fl.kind == FluidKind::Lava);
    ids().levels[row][fl.legacy_level()]
}

/// A `water` or `lava` block (as opposed to a waterlogged block or a plant in water).
pub(super) fn is_liquid_block(state: BlockState) -> bool {
    blocks::block_id(state).is_some_and(|id| id == ids().water || id == ids().lava)
}

/// Whether the block state holds lava (a lava block or lava in a cauldron-free state); for
/// fire spread and other systems that ask "is lava here".
#[allow(dead_code)]
pub(super) fn is_lava(state: BlockState) -> bool {
    fluid_of(state).is_some_and(|f| f.kind == FluidKind::Lava)
}

pub(super) fn property(state: BlockState, key: &str) -> Option<&'static str> {
    blocks::properties(state).find_map(|(k, v)| (k == key).then_some(v))
}

pub(super) fn with_property(state: BlockState, key: &str, value: &str) -> Option<BlockState> {
    let name = blocks::name(state)?;
    let props: Vec<(&str, &str)> = blocks::properties(state)
        .map(|(k, v)| if k == key { (k, value) } else { (k, v) })
        .collect();
    blocks::state_from_properties(name, &props)
}

/// `Some(accepts)` for a `LiquidBlockContainer`: whether `canPlaceLiquid` takes the fluid.
pub(super) fn container_accepts(state: BlockState, kind: FluidKind) -> Option<bool> {
    let name = blocks::name(state)?;
    if matches!(
        name,
        "minecraft:kelp"
            | "minecraft:kelp_plant"
            | "minecraft:seagrass"
            | "minecraft:tall_seagrass"
    ) {
        return Some(false);
    }
    property(state, "waterlogged")?;
    Some(
        kind == FluidKind::Water
            && property(state, "type") != Some("double")
            && (property(state, "lit") != Some("true") || name.ends_with("campfire") || name.ends_with("candle")),
    )
}

fn can_hold_any(state: BlockState) -> bool {
    container_accepts(state, FluidKind::Water).is_some()
        || tags::block_has_tag(state, "minecraft:washed_away_by_fluids")
}

fn can_hold_specific(state: BlockState, kind: FluidKind) -> bool {
    container_accepts(state, kind).unwrap_or(true)
}

fn is_full_cube(boxes: &[blocks::Aabb]) -> bool {
    matches!(boxes, [b] if b.min_x <= 0.0 && b.min_y <= 0.0 && b.min_z <= 0.0
        && b.max_x >= 1.0 && b.max_y >= 1.0 && b.max_z >= 1.0)
}

/// The rectangles of the shape's boxes reaching the face on `side` (`0` min, `1` max) of
/// `axis`, projected on the other two axes.
fn face_rects(boxes: &[blocks::Aabb], axis: usize, max_side: bool) -> Vec<[f64; 4]> {
    const EPS: f64 = 1.0e-7;
    let mut rects = Vec::new();
    for b in boxes {
        let (lo, hi) = [(b.min_x, b.max_x), (b.min_y, b.max_y), (b.min_z, b.max_z)][axis];
        let reaches = if max_side {
            hi >= 1.0 - EPS && lo < 1.0 - EPS
        } else {
            lo <= EPS && hi > EPS
        };
        if reaches {
            let other = |a: usize| [(b.min_x, b.max_x), (b.min_y, b.max_y), (b.min_z, b.max_z)][a];
            let (a1, a2) = match axis {
                0 => (1, 2),
                1 => (0, 2),
                _ => (0, 1),
            };
            rects.push([other(a1).0, other(a1).1, other(a2).0, other(a2).1]);
        }
    }
    rects
}

fn covers_unit_square(rects: &[[f64; 4]]) -> bool {
    const EPS: f64 = 1.0e-7;
    let mut xs = vec![0.0, 1.0];
    let mut ys = vec![0.0, 1.0];
    for r in rects {
        xs.extend([r[0].clamp(0.0, 1.0), r[1].clamp(0.0, 1.0)]);
        ys.extend([r[2].clamp(0.0, 1.0), r[3].clamp(0.0, 1.0)]);
    }
    xs.sort_by(f64::total_cmp);
    ys.sort_by(f64::total_cmp);
    xs.windows(2).all(|x| {
        x[1] - x[0] < EPS
            || ys.windows(2).all(|y| {
                y[1] - y[0] < EPS || {
                    let (cx, cy) = ((x[0] + x[1]) / 2.0, (y[0] + y[1]) / 2.0);
                    rects
                        .iter()
                        .any(|r| r[0] <= cx && cx <= r[1] && r[2] <= cy && cy <= r[3])
                }
            })
    })
}

fn axis_of(face: Face) -> (usize, bool) {
    match face {
        Face::West => (0, false),
        Face::East => (0, true),
        Face::Down => (1, false),
        Face::Up => (1, true),
        Face::North => (2, false),
        Face::South => (2, true),
    }
}

/// Whether the two faces facing each other (`source` on its `direction` side, `target` on the
/// opposite) together close the whole square: `Shapes.mergedFaceOccludes`.
fn faces_occlude(source: &[blocks::Aabb], target: &[blocks::Aabb], direction: Face) -> bool {
    let (axis, positive) = axis_of(direction);
    let mut rects = face_rects(source, axis, positive);
    rects.extend(face_rects(target, axis, !positive));
    covers_unit_square(&rects)
}

/// `FlowingFluid.canPassThroughWall`.
fn can_pass_through_wall(direction: Face, source: BlockState, target: BlockState) -> bool {
    let (t, s) = (
        blocks::collision_boxes(target),
        blocks::collision_boxes(source),
    );
    if is_full_cube(t) || is_full_cube(s) {
        return false;
    }
    if s.is_empty() && t.is_empty() {
        return true;
    }
    !faces_occlude(s, t, direction)
}

fn is_source_of(state: BlockState, kind: FluidKind) -> bool {
    fluid_of(state).is_some_and(|f| f.source && f.kind == kind)
}

/// `FlowingFluid.canMaybePassThrough`.
fn can_maybe_pass(kind: FluidKind, source: BlockState, dir: Face, test: BlockState) -> bool {
    !is_source_of(test, kind) && can_hold_any(test) && can_pass_through_wall(dir, source, test)
}

fn opposite(face: Face) -> Face {
    match face {
        Face::Down => Face::Up,
        Face::Up => Face::Down,
        Face::North => Face::South,
        Face::South => Face::North,
        Face::West => Face::East,
        Face::East => Face::West,
    }
}

fn ordinal(face: Face) -> usize {
    ALL.iter().position(|f| *f == face).unwrap_or(0)
}

/// Per-search cache (`FlowingFluid.SpreadContext`).
struct Spread {
    states: HashMap<BlockPos, BlockState>,
    holes: HashMap<BlockPos, bool>,
}

impl Game {
    fn st(&self, pos: BlockPos) -> BlockState {
        self.block_at(pos).unwrap_or_else(|| ids().barrier)
    }

    /// The fluid of the block at `pos`, if loaded and any.
    pub(super) fn fluid_at(&self, pos: BlockPos) -> Option<Fl> {
        self.block_at(pos).and_then(fluid_of)
    }

    /// `FlowingFluid.getHeight`: full when fluid of the same kind is above.
    pub(super) fn fluid_height(&self, pos: BlockPos, fl: Fl) -> f32 {
        let above = self.fluid_at(BlockPos::new(pos.x, pos.y + 1, pos.z));
        if above.is_some_and(|a| a.kind == fl.kind) {
            1.0
        } else {
            fl.own_height()
        }
    }

    fn is_hole(&self, kind: FluidKind, pos: BlockPos, state: BlockState, ctx: &mut Spread) -> bool {
        if let Some(&hole) = ctx.holes.get(&pos) {
            return hole;
        }
        let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
        let below_state = self.st(below);
        let hole = self.is_water_hole(kind, state, below_state);
        ctx.holes.insert(pos, hole);
        hole
    }

    fn is_water_hole(&self, kind: FluidKind, top: BlockState, bottom: BlockState) -> bool {
        can_pass_through_wall(Face::Down, top, bottom)
            && (fluid_of(bottom).is_some_and(|f| f.kind == kind)
                || (can_hold_any(bottom) && can_hold_specific(bottom, kind)))
    }

    /// `FlowingFluid.getNewLiquid`: what the cell at `pos` becomes (`None`: empty).
    pub(super) fn new_liquid(
        &self,
        kind: FluidKind,
        pos: BlockPos,
        state: BlockState,
    ) -> Option<Fl> {
        let mut highest = 0;
        let mut sources = 0;
        for dir in HORIZONTAL {
            let at = dir.offset(pos);
            let neighbour = self.st(at);
            if let Some(f) = fluid_of(neighbour)
                && f.kind == kind
                && can_pass_through_wall(dir, state, neighbour)
            {
                if f.source {
                    sources += 1;
                }
                highest = highest.max(i32::from(f.amount));
            }
        }
        let converts = match kind {
            FluidKind::Water => self.rule(composter_world::gamerules::Rule::WaterSourceConversion),
            FluidKind::Lava => self.rule(composter_world::gamerules::Rule::LavaSourceConversion),
        };
        if sources >= 2 && converts {
            let below = self.st(BlockPos::new(pos.x, pos.y - 1, pos.z));
            if blocks::is_solid(below) || is_source_of(below, kind) {
                return Some(Fl::source(kind));
            }
        }
        let above_pos = BlockPos::new(pos.x, pos.y + 1, pos.z);
        let above = self.st(above_pos);
        if fluid_of(above).is_some_and(|f| f.kind == kind)
            && can_pass_through_wall(Face::Up, state, above)
        {
            return Some(Fl::flowing(kind, 8, true));
        }
        let amount = highest - drop_off(kind, self.dim.is_ultrawarm());
        (amount > 0).then(|| Fl::flowing(kind, amount as u8, false))
    }

    fn slope_distance(
        &self,
        kind: FluidKind,
        pos: BlockPos,
        pass: i32,
        from: Face,
        state: BlockState,
        ctx: &mut Spread,
    ) -> i32 {
        let mut lowest = 1000;
        for dir in HORIZONTAL {
            if dir == from {
                continue;
            }
            let test_pos = dir.offset(pos);
            let test = *ctx
                .states
                .entry(test_pos)
                .or_insert_with(|| self.st(test_pos));
            if can_maybe_pass(kind, state, dir, test) && can_hold_specific(test, kind) {
                if self.is_hole(kind, test_pos, test, ctx) {
                    return pass;
                }
                if pass < slope_find_distance(kind, self.dim.is_ultrawarm()) {
                    let v = self.slope_distance(kind, test_pos, pass + 1, opposite(dir), test, ctx);
                    lowest = lowest.min(v);
                }
            }
        }
        lowest
    }

    /// `Fluid.canBeReplacedWith` of the fluid at `pos` (`None`: empty fluid).
    fn can_be_replaced_with(
        &self,
        current: Option<Fl>,
        pos: BlockPos,
        other: FluidKind,
        dir: Face,
    ) -> bool {
        match current {
            None => true,
            Some(f) => match f.kind {
                FluidKind::Water => dir == Face::Down && other != FluidKind::Water,
                FluidKind::Lava => {
                    self.fluid_height(pos, f) >= LAVA_MIN_LEVEL_CUTOFF && other == FluidKind::Water
                }
            },
        }
    }

    /// `FlowingFluid.getSpread`.
    fn spread_directions(
        &self,
        kind: FluidKind,
        pos: BlockPos,
        state: BlockState,
    ) -> Vec<(Face, Fl)> {
        let mut lowest = 1000;
        let mut result: Vec<(Face, Fl)> = Vec::new();
        let mut ctx = Spread {
            states: HashMap::new(),
            holes: HashMap::new(),
        };
        for dir in HORIZONTAL {
            let test_pos = dir.offset(pos);
            let test = self.st(test_pos);
            if !can_maybe_pass(kind, state, dir, test) {
                continue;
            }
            let Some(new) = self.new_liquid(kind, test_pos, test) else {
                continue;
            };
            if !can_hold_specific(test, new.kind) {
                continue;
            }
            ctx.states.insert(test_pos, test);
            let distance = if self.is_hole(kind, test_pos, test, &mut ctx) {
                0
            } else {
                self.slope_distance(kind, test_pos, 1, opposite(dir), test, &mut ctx)
            };
            if distance < lowest {
                result.clear();
            }
            if distance <= lowest {
                if self.can_be_replaced_with(fluid_of(test), test_pos, new.kind, dir) {
                    result.push((dir, new));
                }
                lowest = distance;
            }
        }
        result.sort_by_key(|(dir, _)| ordinal(*dir));
        result
    }

    fn source_neighbours(&self, kind: FluidKind, pos: BlockPos) -> usize {
        HORIZONTAL
            .iter()
            .filter(|dir| is_source_of(self.st(dir.offset(pos)), kind))
            .count()
    }

    /// `FlowingFluid.spread`.
    fn spread_fluid(&mut self, pos: BlockPos, state: BlockState, fl: Fl) {
        let below_pos = BlockPos::new(pos.x, pos.y - 1, pos.z);
        let below = self.st(below_pos);
        if can_maybe_pass(fl.kind, state, Face::Down, below)
            && let Some(new_below) = self.new_liquid(fl.kind, below_pos, below)
            && self.can_be_replaced_with(fluid_of(below), below_pos, new_below.kind, Face::Down)
            && can_hold_specific(below, new_below.kind)
        {
            self.spread_to(below_pos, below, Face::Down, new_below);
            if self.source_neighbours(fl.kind, pos) >= 3 {
                self.spread_to_sides(pos, state, fl);
            }
            return;
        }
        if fl.source || !self.is_water_hole(fl.kind, state, below) {
            self.spread_to_sides(pos, state, fl);
        }
    }

    fn spread_to_sides(&mut self, pos: BlockPos, state: BlockState, fl: Fl) {
        let neighbour = if fl.falling {
            7
        } else {
            i32::from(fl.amount) - drop_off(fl.kind, self.dim.is_ultrawarm())
        };
        if neighbour <= 0 {
            return;
        }
        for (dir, new) in self.spread_directions(fl.kind, pos, state) {
            let at = dir.offset(pos);
            let current = self.st(at);
            self.spread_to(at, current, dir, new);
        }
    }

    /// `FlowingFluid.spreadTo` (with `LavaFluid`'s override).
    fn spread_to(&mut self, pos: BlockPos, state: BlockState, dir: Face, target: Fl) {
        let mut event = crate::extension::Event::BlockFromTo {
            from: opposite(dir).offset(pos),
            to: pos,
            face: dir,
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(
            event,
            crate::extension::Event::BlockFromTo {
                cancelled: true,
                ..
            }
        ) {
            return;
        }
        if dir == Face::Down
            && target.kind == FluidKind::Lava
            && fluid_of(state).is_some_and(|f| f.kind == FluidKind::Water)
        {
            if is_liquid_block(state) {
                self.set_fluid_block(pos, blocks::default_state("minecraft:stone").unwrap());
            }
            self.fizz(pos);
            return;
        }
        if container_accepts(state, FluidKind::Water).is_some() {
            if target.kind == FluidKind::Water && target.source {
                self.place_liquid(pos, state);
            }
            return;
        }
        if !state.is_air() {
            self.before_destroying(pos, state, target.kind);
        }
        self.set_fluid_block(pos, liquid_block(target));
    }

    /// `SimpleWaterloggedBlock.placeLiquid`: waterlogs a block, or does nothing.
    pub(super) fn place_liquid(&mut self, pos: BlockPos, state: BlockState) -> bool {
        if container_accepts(state, FluidKind::Water) != Some(true)
            || property(state, "waterlogged") != Some("false")
        {
            return false;
        }
        let Some(mut wet) = with_property(state, "waterlogged", "true") else {
            return false;
        };
        // `CampfireBlock.placeLiquid`: water puts a lit campfire out.
        if blocks::name(state).is_some_and(|n| n.ends_with("campfire"))
            && property(state, "lit") == Some("true")
        {
            wet = with_property(wet, "lit", "false").unwrap_or(wet);
            self.block_sound(pos, "entity.generic.extinguish_fire", 1.0, 1.0, None);
        }
        // `CandleBlock.placeLiquid`: water puts a lit candle out.
        let candle_out = tags::block_has_tag(state, "candles") && property(state, "lit") == Some("true");
        if candle_out {
            wet = with_property(wet, "lit", "false").unwrap_or(wet);
        }
        self.set_fluid_block(pos, wet);
        if candle_out {
            self.block_sound(pos, "block.candle.extinguish", 1.0, 1.0, None);
        }
        self.schedule_fluid_tick(pos, Fl::source(FluidKind::Water));
        true
    }

    fn before_destroying(&mut self, pos: BlockPos, state: BlockState, kind: FluidKind) {
        match kind {
            FluidKind::Water => {
                self.drop_loot(pos, state, &LootContext::player(None, false, 0), &[]);
            }
            FluidKind::Lava => self.fizz(pos),
        }
    }

    pub(super) fn fizz(&mut self, pos: BlockPos) {
        let pitch = 2.6 + (self.rng.next_f32() - self.rng.next_f32()) * 0.8;
        self.block_sound(pos, "block.lava.extinguish", 0.5, pitch, None);
    }

    pub(super) fn set_fluid_block(&mut self, pos: BlockPos, state: BlockState) {
        self.apply_block_changes_queued(&[(pos, state)], ContainerFate::Drop);
    }

    /// Schedules the tick of the fluid at `pos` unless one is pending.
    pub(super) fn schedule_fluid_tick(&mut self, pos: BlockPos, fl: Fl) {
        self.schedule_fluid_tick_in(pos, fl, fl.tick_delay(self.dim.is_ultrawarm()), false);
    }

    fn schedule_fluid_tick_in(&mut self, pos: BlockPos, fl: Fl, delay: u64, replace: bool) {
        let name = fl.type_name();
        match self.chunks.pending_tick(pos) {
            Some(pending) if pending == name && !replace => return,
            Some(pending) if is_fluid_tick(pending) => self.chunks.cancel_tick(pos),
            Some(_) => return,
            None => {}
        }
        self.chunks.schedule_tick(pos, name, delay);
    }

    /// `FluidLevelChangeEvent`: the state a flowing fluid at `pos` takes instead of `new`, or `None`
    /// when a plugin vetoed the change. Only built while a plugin listens (`interest::FLUID_LEVEL`).
    fn fluid_level_change(&mut self, pos: BlockPos, new: BlockState) -> Option<BlockState> {
        if !self.wants(crate::extension::interest::FLUID_LEVEL) {
            return Some(new);
        }
        let mut nums = self.block_nums(pos);
        nums.push(f64::from(new.0));
        if self.occur("fluid_level", Vec::new(), &mut nums) {
            return None;
        }
        let changed = BlockState(nums[4] as u32);
        Some(if changed.0 < blocks::STATE_COUNT { changed } else { new })
    }

    /// Runs a due fluid tick (`FlowingFluid.tick`).
    pub(super) fn run_fluid_tick(&mut self, pos: BlockPos, name: &str) {
        let Some(state) = self.block_at(pos) else {
            return;
        };
        if blocks::fluid_type_name(state) != Some(name) {
            return;
        }
        let Some(mut fl) = fluid_of(state) else {
            return;
        };
        let mut state = state;
        if !fl.source {
            let new = self.new_liquid(fl.kind, pos, state);
            let mut delay = tick_delay(fl.kind, self.dim.is_ultrawarm());
            if fl.kind == FluidKind::Lava
                && let Some(new) = new
                && !fl.falling
                && !new.falling
                && self.fluid_height(pos, new) > self.fluid_height(pos, fl)
                && self.rng.below(4) != 0
            {
                delay *= 4;
            }
            match new {
                None => {
                    let Some(air) = self.fluid_level_change(pos, BlockState::AIR) else {
                        return;
                    };
                    self.set_fluid_block(pos, air);
                    return;
                }
                Some(new) if new != fl => {
                    let Some(changed) = self.fluid_level_change(pos, liquid_block(new)) else {
                        return;
                    };
                    state = changed;
                    self.set_fluid_block(pos, state);
                    let Some(now) = fluid_of(state) else {
                        return;
                    };
                    fl = now;
                    self.schedule_fluid_tick_in(pos, fl, delay, true);
                }
                Some(_) => {}
            }
        }
        self.spread_fluid(pos, state, fl);
    }

    /// Called for every block write: schedules the fluid ticks `LiquidBlock.onPlace`,
    /// `neighborChanged` and waterlogged `updateShape` would, converts lava touching water,
    /// and lets sponges absorb.
    pub(super) fn fluid_block_changed(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        if self.fluids.depth >= 6 {
            return;
        }
        self.fluids.depth += 1;
        self.bubble_columns_changed(pos, old, new);
        self.fluids.depth -= 1;
        let neighbours = ALL.map(|f| f.offset(pos));
        let sponge = |s: BlockState| blocks::block_id(s) == Some(ids().sponge);
        let relevant = fluid_of(old).is_some()
            || fluid_of(new).is_some()
            || sponge(new)
            || neighbours.iter().any(|n| {
                self.block_at(*n)
                    .is_some_and(|s| fluid_of(s).is_some() || sponge(s))
            });
        if !relevant {
            return;
        }
        self.fluids.depth += 1;
        let placed = fluid_of(new).is_some()
            && (blocks::block_id(old) != blocks::block_id(new) || fluid_of(old).is_none());
        for target in std::iter::once(pos).chain(neighbours) {
            if target == pos && !placed {
                continue;
            }
            let Some(state) = self.block_at(target) else {
                continue;
            };
            let Some(fl) = fluid_of(state) else {
                continue;
            };
            if fl.kind == FluidKind::Lava
                && is_liquid_block(state)
                && self.lava_reaction(target, fl)
            {
                continue;
            }
            self.schedule_fluid_tick(target, fl);
        }
        if sponge(new) && blocks::block_id(old) != blocks::block_id(new) {
            self.try_absorb_water(pos);
        }
        for n in neighbours {
            if self.block_at(n).is_some_and(sponge) {
                self.try_absorb_water(n);
            }
        }
        self.fluids.depth -= 1;
    }

    /// `LiquidBlock.shouldSpreadLiquid` for lava: true if the lava turned into a block.
    fn lava_reaction(&mut self, pos: BlockPos, fl: Fl) -> bool {
        let below = self.block_at(BlockPos::new(pos.x, pos.y - 1, pos.z));
        let over_soul_soil = below.and_then(blocks::name) == Some("minecraft:soul_soil");
        for face in [Face::Up, Face::South, Face::North, Face::West, Face::East] {
            let n = face.offset(pos);
            let water = self.fluid_at(n).is_some_and(|f| f.kind == FluidKind::Water);
            let result = if water {
                Some(if fl.source {
                    "minecraft:obsidian"
                } else {
                    "minecraft:cobblestone"
                })
            } else if over_soul_soil
                && self.block_at(n).and_then(blocks::name) == Some("minecraft:blue_ice")
            {
                Some("minecraft:basalt")
            } else {
                None
            };
            if let Some(name) = result {
                let state = blocks::default_state(name).unwrap();
                if !self.block_change_allowed(
                    crate::extension::BlockChangeKind::Form,
                    pos,
                    state,
                    Some(n),
                ) {
                    return false;
                }
                self.set_fluid_block(pos, state);
                self.fizz(pos);
                return true;
            }
        }
        false
    }

    /// What absorbing the water at `pos` leaves there, or `None` when a sponge cannot take it
    /// (`SpongeBlock.removeWaterBreadthFirstSearch`).
    fn sponge_leaves(&self, state: BlockState) -> Option<BlockState> {
        if is_liquid_block(state) || blocks::name(state) == Some("minecraft:bubble_column") {
            return Some(BlockState::AIR);
        }
        if property(state, "waterlogged") == Some("true") {
            return with_property(state, "waterlogged", "false");
        }
        matches!(
            blocks::name(state),
            Some(
                "minecraft:kelp"
                    | "minecraft:kelp_plant"
                    | "minecraft:seagrass"
                    | "minecraft:tall_seagrass"
            )
        )
        .then_some(BlockState::AIR)
    }

    /// `SpongeBlock.tryAbsorbWater`: a breadth-first search over up to 65 cells within 6
    /// steps finds the water to remove; a plugin sees the list first (`SpongeAbsorbEvent`) and
    /// may veto the absorption or drop cells from it. A sponge that absorbed any becomes wet.
    fn try_absorb_water(&mut self, start: BlockPos) {
        let mut queue = VecDeque::from([(start, 0)]);
        let mut seen = HashSet::from([start]);
        let mut count = 0;
        let mut found: Vec<(BlockPos, BlockState)> = Vec::new();
        while let Some((pos, depth)) = queue.pop_front() {
            if pos != start {
                let Some(state) = self.block_at(pos) else {
                    continue;
                };
                if !self
                    .fluid_at(pos)
                    .is_some_and(|f| f.kind == FluidKind::Water)
                {
                    continue;
                }
                let Some(leaves) = self.sponge_leaves(state) else {
                    continue;
                };
                found.push((pos, leaves));
            }
            count += 1;
            if count >= 65 {
                break;
            }
            if depth < 6 {
                for face in ALL {
                    let n = face.offset(pos);
                    if seen.insert(n) {
                        queue.push_back((n, depth + 1));
                    }
                }
            }
        }
        if !found.is_empty() && self.listening() {
            let mut nums = self.block_nums(start);
            nums.push(found.len() as f64);
            for (pos, leaves) in &found {
                nums.extend([
                    f64::from(pos.x),
                    f64::from(pos.y),
                    f64::from(pos.z),
                    f64::from(leaves.0),
                ]);
            }
            if self.occur("sponge_absorb", Vec::new(), &mut nums) {
                return;
            }
            let kept = nums.get(4).map_or(0, |n| *n as usize);
            let kept: HashSet<BlockPos> = (0..kept)
                .filter_map(|i| {
                    let at = nums.get(5 + 4 * i..8 + 4 * i)?;
                    Some(BlockPos::new(at[0] as i32, at[1] as i32, at[2] as i32))
                })
                .collect();
            found.retain(|(pos, _)| kept.contains(pos));
        }
        for (pos, _) in &found {
            let Some(state) = self.block_at(*pos) else {
                continue;
            };
            if self.pickup_block(*pos, state).is_some() {
                // Taken out as if by a bucket.
            } else if is_liquid_block(state) {
                self.set_fluid_block(*pos, BlockState::AIR);
            } else {
                self.drop_loot(*pos, state, &LootContext::player(None, false, 0), &[]);
                self.set_fluid_block(*pos, BlockState::AIR);
            }
        }
        if count > 1
            && let Some(wet) = blocks::default_state("minecraft:wet_sponge")
        {
            self.put_block(start, wet);
            self.block_sound(start, "block.sponge.absorb", 1.0, 1.0, None);
        }
    }

    /// The block that stays where `old` is removed: water for a waterlogged block.
    pub(super) fn after_removal(&self, old: BlockState) -> BlockState {
        match fluid_of(old) {
            Some(f) if !is_liquid_block(old) && f.source && f.kind == FluidKind::Water => {
                liquid_block(f)
            }
            _ => BlockState::AIR,
        }
    }

    // ---- entities ----

    /// `Entity.updateFluidHeightAndDoFluidPushing` for one kind: the depth of the fluid in
    /// the box (0 when not inside) and the flow that pushes an entity there.
    pub(super) fn fluid_push(&self, bx: &Bx, kind: FluidKind, player: bool) -> (f64, [f64; 2]) {
        let b = bx.inflate(-0.001, -0.001, -0.001);
        let range = |a: usize| (b.min[a].floor() as i32, b.max[a].ceil() as i32);
        let (x0, x1) = range(0);
        let (y0, y1) = range(1);
        let (z0, z1) = range(2);
        let mut depth = 0.0_f64;
        let mut total = [0.0_f64; 2];
        let mut count = 0;
        for x in x0..x1 {
            for y in y0..y1 {
                for z in z0..z1 {
                    let pos = BlockPos::new(x, y, z);
                    let Some(fl) = self.fluid_at(pos).filter(|f| f.kind == kind) else {
                        continue;
                    };
                    let top = f64::from(y) + f64::from(self.fluid_height(pos, fl));
                    if top < b.min[1] {
                        continue;
                    }
                    depth = depth.max(top - b.min[1]);
                    let mut flow = self.fluid_flow(pos, fl);
                    if depth < 0.4 {
                        flow = [flow[0] * depth, flow[1] * depth];
                    }
                    total[0] += flow[0];
                    total[1] += flow[1];
                    count += 1;
                }
            }
        }
        let length = total[0].hypot(total[1]);
        if length <= 0.0 || count == 0 {
            return (depth, [0.0, 0.0]);
        }
        let mut flow = [total[0] / f64::from(count), total[1] / f64::from(count)];
        if !player {
            let l = flow[0].hypot(flow[1]);
            if l > 0.0 {
                flow = [flow[0] / l, flow[1] / l];
            }
        }
        (depth, flow)
    }

    /// The push per tick of that flow (`0.014` water, `0.0023333` lava) on a velocity.
    pub(super) fn apply_fluid_push(kind: FluidKind, flow: [f64; 2], velocity: &mut [f64; 3]) {
        let scale = match kind {
            FluidKind::Water => 0.014,
            FluidKind::Lava => 0.002_333_333_333_333_333_5,
        };
        let mut push = [flow[0] * scale, flow[1] * scale];
        let len = push[0].hypot(push[1]);
        if velocity[0].abs() < 0.003 && velocity[2].abs() < 0.003 && len > 0.0 && len < 0.0045 {
            push = [push[0] / len * 0.0045, push[1] / len * 0.0045];
        }
        velocity[0] += push[0];
        velocity[2] += push[1];
    }

    /// `FlowingFluid.getFlow` (x and z; the vertical part only shapes the horizontal one).
    pub(super) fn fluid_flow(&self, pos: BlockPos, fl: Fl) -> [f64; 2] {
        let affects = |f: Option<Fl>| f.is_none_or(|f| f.kind == fl.kind);
        let mut flow = [0.0_f64; 2];
        for dir in HORIZONTAL {
            let at = dir.offset(pos);
            let neighbour = self.fluid_at(at);
            if !affects(neighbour) {
                continue;
            }
            let mut height = neighbour.map_or(0.0, Fl::own_height);
            let mut distance = 0.0_f32;
            if height == 0.0 {
                let blocked = self
                    .block_at(at)
                    .is_some_and(|s| tags::block_has_tag(s, "minecraft:blocks_fluid_flow"));
                if !blocked {
                    let below = self.fluid_at(BlockPos::new(at.x, at.y - 1, at.z));
                    if affects(below) {
                        height = below.map_or(0.0, Fl::own_height);
                        if height > 0.0 {
                            distance = fl.own_height() - (height - 0.888_888_9);
                        }
                    }
                }
            } else if height > 0.0 {
                distance = fl.own_height() - height;
            }
            if distance != 0.0 {
                let (dx, dz) = match dir {
                    Face::East => (1.0, 0.0),
                    Face::West => (-1.0, 0.0),
                    Face::South => (0.0, 1.0),
                    _ => (0.0, -1.0),
                };
                flow[0] += dx * f64::from(distance);
                flow[1] += dz * f64::from(distance);
            }
        }
        let normalize = |v: [f64; 3]| {
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if l < 1.0e-5 {
                [0.0; 3]
            } else {
                [v[0] / l, v[1] / l, v[2] / l]
            }
        };
        let mut v = [flow[0], 0.0, flow[1]];
        if fl.falling {
            for dir in HORIZONTAL {
                let at = dir.offset(pos);
                if self.is_solid_face(fl.kind, at, dir)
                    || self.is_solid_face(fl.kind, BlockPos::new(at.x, at.y + 1, at.z), dir)
                {
                    let n = normalize(v);
                    v = [n[0], n[1] - 6.0, n[2]];
                    break;
                }
            }
        }
        let v = normalize(v);
        [v[0], v[2]]
    }

    fn is_solid_face(&self, kind: FluidKind, pos: BlockPos, dir: Face) -> bool {
        let Some(state) = self.block_at(pos) else {
            return true;
        };
        if fluid_of(state).is_some_and(|f| f.kind == kind) {
            return false;
        }
        if dir == Face::Up {
            return true;
        }
        if matches!(
            blocks::name(state),
            Some("minecraft:ice" | "minecraft:frosted_ice")
        ) {
            return false;
        }
        let (axis, positive) = axis_of(dir);
        covers_unit_square(&face_rects(blocks::collision_boxes(state), axis, positive))
    }

    /// `LavaFluid.entityInside` for player `i`, in its own tick (`ServerPlayer.doTick`: the
    /// block effects of `aiStep` come before `FoodData.tick`): 15 seconds of fire, then
    /// `lavaHurt` (4 damage) once the invulnerability window allows it.
    pub(super) fn tick_player_lava(&mut self, i: usize) {
        let p = &self.players[i];
        if !p.here
            || !p.loaded
            || p.closing
            || p.dead
            || !matches!(p.game_mode, GameMode::Survival | GameMode::Adventure)
        {
            return;
        }
        let bx = super::items::player_box(p);
        if self.fluid_push(&bx, FluidKind::Lava, true).0 > 0.0 {
            let id = p.entity_id;
            self.set_on_fire(id, 300);
            if self.players[i].invuln_ticks <= 10 {
                self.damage_player(i, DamageCause::Lava, 4.0);
            }
        }
    }
}

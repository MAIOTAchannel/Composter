//! Jigsaw assembly (villages, outposts, bastions, ancient cities, trail ruins, trial chambers):
//! template pools, pool elements, `JigsawPlacement` and the placement of the assembled pieces.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use composter_data::blocks as bd;
use composter_world::BlockState;
use serde_json::Value;

use super::bbox::BoundingBox;
use super::pieces::Post;
use super::place::{self, Liquid, PlaceSettings, Proc};
use super::start::{Heights, Piece, PieceData, StructureStart};
use super::template::{self, Mirror, Pos, Rotation};
use crate::vanilla::data::WorldgenData;
use crate::vanilla::feature::{DecoRandom, Tags};
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{LegacyRandom, RandomSource, WorldgenRandom};
use crate::vanilla::settings::named_state;

mod restored;
pub use restored::restore_loaded_bounds;

const EMPTY_ID: &str = "minecraft:empty";

// ------------------------------------------------------------------ directions

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Dir {
    fn parse(s: &str) -> Dir {
        match s {
            "down" => Dir::Down,
            "up" => Dir::Up,
            "north" => Dir::North,
            "south" => Dir::South,
            "west" => Dir::West,
            _ => Dir::East,
        }
    }

    pub fn opposite(self) -> Dir {
        match self {
            Dir::Down => Dir::Up,
            Dir::Up => Dir::Down,
            Dir::North => Dir::South,
            Dir::South => Dir::North,
            Dir::West => Dir::East,
            Dir::East => Dir::West,
        }
    }

    pub fn step(self) -> Pos {
        match self {
            Dir::Down => (0, -1, 0),
            Dir::Up => (0, 1, 0),
            Dir::North => (0, 0, -1),
            Dir::South => (0, 0, 1),
            Dir::West => (-1, 0, 0),
            Dir::East => (1, 0, 0),
        }
    }
}

fn offset(p: Pos, d: Dir) -> Pos {
    let s = d.step();
    (p.0 + s.0, p.1 + s.1, p.2 + s.2)
}

/// `JigsawBlock.ORIENTATION` of a state: `(front, top)`.
fn orientation(state: u16) -> (Dir, Dir) {
    let o = bd::properties(BlockState(u32::from(state))).find(|(k, _)| *k == "orientation").map_or("north_up", |(_, v)| v);
    let (a, b) = o.split_once('_').unwrap_or(("north", "up"));
    (Dir::parse(a), Dir::parse(b))
}

// ------------------------------------------------------------------ projection and elements

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Projection {
    Rigid,
    TerrainMatching,
}

impl Projection {
    fn parse(v: &Value) -> Projection {
        if v.as_str() == Some("terrain_matching") { Projection::TerrainMatching } else { Projection::Rigid }
    }

    pub fn name(self) -> &'static str {
        match self {
            Projection::Rigid => "rigid",
            Projection::TerrainMatching => "terrain_matching",
        }
    }
}

#[derive(Debug)]
pub enum ElementKind {
    Empty,
    Single { location: String, legacy: bool, procs: Vec<Proc>, liquid: Option<Liquid> },
    List(Vec<Arc<Element>>),
    Feature(String),
}

#[derive(Debug)]
pub struct Element {
    pub kind: ElementKind,
    pub projection: Projection,
    /// The element as it appears in the pool JSON (for the piece NBT).
    pub json: Value,
}

fn procs_from_value(v: &Value, tags: &Tags) -> Vec<Proc> {
    match v {
        Value::String(name) => place::processor_list(name),
        Value::Object(o) => o.get("processors").map(|p| procs_from_value(p, tags)).unwrap_or_default(),
        Value::Array(a) => a.iter().filter_map(|p| place::parse_processor(p, tags)).collect(),
        _ => Vec::new(),
    }
}

fn parse_liquid(v: &Value) -> Option<Liquid> {
    match v.as_str()? {
        "ignore_waterlogging" => Some(Liquid::IgnoreWaterlogging),
        "apply_waterlogging" => Some(Liquid::ApplyWaterlogging),
        _ => None,
    }
}

fn parse_element(v: &Value, projection_override: Option<Projection>, tags: &Tags) -> Element {
    let ty = v["element_type"].as_str().unwrap_or("").strip_prefix("minecraft:").unwrap_or("");
    let projection = projection_override.unwrap_or_else(|| Projection::parse(&v["projection"]));
    let kind = match ty {
        "single_pool_element" | "legacy_single_pool_element" => ElementKind::Single {
            location: v["location"].as_str().unwrap_or("").to_string(),
            legacy: ty == "legacy_single_pool_element",
            procs: procs_from_value(&v["processors"], tags),
            liquid: v.get("override_liquid_settings").and_then(parse_liquid),
        },
        "list_pool_element" => ElementKind::List(
            v["elements"]
                .as_array()
                .map(|a| a.iter().map(|e| Arc::new(parse_element(e, Some(projection), tags))).collect())
                .unwrap_or_default(),
        ),
        "feature_pool_element" => ElementKind::Feature(v["feature"].as_str().unwrap_or("").to_string()),
        _ => ElementKind::Empty,
    };
    Element { kind, projection, json: v.clone() }
}

/// One jigsaw block of an element, in world (or element-local) coordinates.
#[derive(Debug, Clone)]
pub struct Jigsaw {
    pub pos: Pos,
    pub state: u16,
    pub front: Dir,
    pub top: Dir,
    pub rollable: bool,
    /// `None` for the jigsaw of a feature element.
    pub name: Option<String>,
    pub pool: String,
    pub target: String,
    pub placement_priority: i32,
    pub selection_priority: i32,
}

/// `JigsawBlock.canAttach`.
fn can_attach(source: &Jigsaw, target: &Jigsaw) -> bool {
    source.front == target.front.opposite()
        && (source.rollable || source.top == target.top)
        && target.name.as_ref().is_none_or(|n| *n == source.target)
}

fn shuffle<T>(list: &mut [T], random: &mut dyn RandomSource) {
    let mut i = list.len();
    while i > 1 {
        let j = random.next_int_bound(i as i32) as usize;
        list.swap(i - 1, j);
        i -= 1;
    }
}

impl Element {
    pub fn is_empty(&self) -> bool {
        matches!(self.kind, ElementKind::Empty)
    }

    fn template(&self) -> Option<Arc<template::Template>> {
        match &self.kind {
            ElementKind::Single { location, .. } => template::template(location),
            _ => None,
        }
    }

    fn bounding_box(&self, position: Pos, rotation: Rotation) -> Option<BoundingBox> {
        match &self.kind {
            ElementKind::Single { .. } => {
                let template = self.template()?;
                Some(template.bounding_box(position, rotation, (0, 0, 0), Mirror::None))
            }
            ElementKind::List(elements) => {
                let mut elements = elements.iter().filter(|element| !element.is_empty());
                let first = elements.next()?.bounding_box(position, rotation)?;
                elements.try_fold(first, |bounds, element| {
                    Some(bounds.encapsulate(&element.bounding_box(position, rotation)?))
                })
            }
            ElementKind::Feature(_) => Some(BoundingBox::from_corners(position, position)),
            ElementKind::Empty => None,
        }
    }

    /// `getShuffledJigsawBlocks`.
    pub fn shuffled_jigsaws(&self, position: Pos, rotation: Rotation, random: &mut dyn RandomSource) -> Vec<Jigsaw> {
        match &self.kind {
            ElementKind::Single { .. } => {
                let Some(t) = self.template() else { return Vec::new() };
                let mut out: Vec<Jigsaw> = t
                    .jigsaws_at(position)
                    .iter()
                    .map(|j| {
                        let rel = template::transform(j.pos, Mirror::None, rotation, (0, 0, 0));
                        let state = template::rotate_state(j.state, rotation);
                        let (front, top) = orientation(state);
                        Jigsaw {
                            pos: (rel.0 + position.0, rel.1 + position.1, rel.2 + position.2),
                            state,
                            front,
                            top,
                            rollable: j.rollable,
                            name: Some(j.name.clone()),
                            pool: j.pool.clone(),
                            target: j.target.clone(),
                            placement_priority: j.placement_priority,
                            selection_priority: j.selection_priority,
                        }
                    })
                    .collect();
                shuffle(&mut out, random);
                out.sort_by_key(|a| std::cmp::Reverse(a.selection_priority));
                out
            }
            ElementKind::List(elements) => elements.first().map_or_else(Vec::new, |e| e.shuffled_jigsaws(position, rotation, random)),
            ElementKind::Feature(_) => {
                let state = bd::state_from_properties("minecraft:jigsaw", &[("orientation", "down_south")]).map_or(0, |s| s.0 as u16);
                vec![Jigsaw {
                    pos: position,
                    state,
                    front: Dir::Down,
                    top: Dir::South,
                    rollable: true,
                    name: None,
                    pool: EMPTY_ID.to_string(),
                    target: EMPTY_ID.to_string(),
                    placement_priority: 0,
                    selection_priority: 0,
                }]
            }
            ElementKind::Empty => Vec::new(),
        }
    }
}

// ------------------------------------------------------------------ pools

#[derive(Debug)]
pub struct Pool {
    pub fallback: String,
    /// The templates repeated by weight (`StructureTemplatePool.templates`).
    pub templates: Vec<Arc<Element>>,
    max_size: OnceLock<i32>,
}

impl Pool {
    pub fn size(&self) -> usize {
        self.templates.len()
    }

    pub fn random_template(&self, random: &mut dyn RandomSource) -> Option<Arc<Element>> {
        if self.templates.is_empty() { None } else { Some(self.templates[random.next_int_bound(self.templates.len() as i32) as usize].clone()) }
    }

    pub fn shuffled_templates(&self, random: &mut dyn RandomSource) -> Vec<Arc<Element>> {
        let mut v = self.templates.clone();
        shuffle(&mut v, random);
        v
    }

    pub fn max_size(&self) -> i32 {
        *self.max_size.get_or_init(|| {
            self.templates.iter().filter_map(|e| e.bounding_box((0, 0, 0), Rotation::None)).map(|bounds| bounds.y_span()).max().unwrap_or(0)
        })
    }
}

static POOLS: OnceLock<Mutex<HashMap<String, Option<Arc<Pool>>>>> = OnceLock::new();

/// A template pool by id (`minecraft:village/plains/houses`); `minecraft:empty` is the empty pool.
pub fn pool(name: &str) -> Option<Arc<Pool>> {
    let key = name.strip_prefix("minecraft:").unwrap_or(name).to_string();
    let cache = POOLS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(p) = cache.lock().unwrap().get(&key) {
        return p.clone();
    }
    let data = WorldgenData::embedded();
    let loaded = if key == "empty" {
        Some(Arc::new(Pool { fallback: EMPTY_ID.to_string(), templates: Vec::new(), max_size: OnceLock::new() }))
    } else {
        data.get("template_pool", &key).map(|v| {
            let tags = Tags::new(data);
            let mut templates = Vec::new();
            for e in v["elements"].as_array().into_iter().flatten() {
                let el = Arc::new(parse_element(&e["element"], None, &tags));
                for _ in 0..e["weight"].as_i64().unwrap_or(1) {
                    templates.push(el.clone());
                }
            }
            Arc::new(Pool {
                fallback: v["fallback"].as_str().unwrap_or(EMPTY_ID).to_string(),
                templates,
                max_size: OnceLock::new(),
            })
        })
    };
    cache.lock().unwrap().insert(key, loaded.clone());
    loaded
}

// ------------------------------------------------------------------ aliases

/// `PoolAliasLookup`.
#[derive(Default)]
pub struct AliasLookup(HashMap<String, String>);

impl AliasLookup {
    pub fn lookup<'a>(&'a self, key: &'a str) -> &'a str {
        self.0.get(key).map_or(key, String::as_str)
    }

    pub(crate) fn create(bindings: &[Value], pos: Pos, seed: i64) -> AliasLookup {
        if bindings.is_empty() {
            return AliasLookup::default();
        }
        let mut random = LegacyRandom::new(seed).fork_positional().at(pos.0, pos.1, pos.2);
        let mut map = HashMap::new();
        for b in bindings {
            resolve_binding(b, &mut random, &mut map);
        }
        AliasLookup(map)
    }
}

fn weighted_pick<'a>(list: &'a [Value], random: &mut dyn RandomSource) -> Option<&'a Value> {
    let total: i32 = list.iter().map(|e| e["weight"].as_i64().unwrap_or(1) as i32).sum();
    if total <= 0 {
        return None;
    }
    let mut r = random.next_int_bound(total);
    for e in list {
        r -= e["weight"].as_i64().unwrap_or(1) as i32;
        if r < 0 {
            return Some(&e["data"]);
        }
    }
    None
}

fn norm(s: &str) -> String {
    template::normalize_id(s)
}

fn resolve_binding(b: &Value, random: &mut dyn RandomSource, out: &mut HashMap<String, String>) {
    match b["type"].as_str().unwrap_or("").strip_prefix("minecraft:").unwrap_or("") {
        "direct" => {
            out.insert(norm(b["alias"].as_str().unwrap_or("")), norm(b["target"].as_str().unwrap_or("")));
        }
        "random" => {
            if let Some(list) = b["targets"].as_array()
                && let Some(t) = weighted_pick(list, random).and_then(Value::as_str)
            {
                out.insert(norm(b["alias"].as_str().unwrap_or("")), norm(t));
            }
        }
        "random_group" => {
            if let Some(list) = b["groups"].as_array()
                && let Some(group) = weighted_pick(list, random).and_then(Value::as_array)
            {
                for inner in group {
                    resolve_binding(inner, random, out);
                }
            }
        }
        _ => {}
    }
}

// ------------------------------------------------------------------ pieces

#[derive(Debug, Clone)]
pub struct Junction {
    pub source_x: i32,
    pub source_ground_y: i32,
    pub source_z: i32,
    pub delta_y: i32,
    pub dest_projection: Projection,
}

#[derive(Debug, Clone)]
pub struct JigsawPiece {
    pub element: Arc<Element>,
    pub position: Pos,
    pub ground_level_delta: i32,
    pub rotation: Rotation,
    pub liquid: Liquid,
    pub junctions: Vec<Junction>,
}

// ------------------------------------------------------------------ the free-space shape

/// The not yet occupied part of the structure area: a box minus the carved boxes.
#[derive(Debug)]
struct Free {
    /// Half open `[lo, hi)`.
    lo: [i32; 3],
    hi: [i32; 3],
    carved: Vec<BoundingBox>,
}

impl Free {
    fn of_box(bb: &BoundingBox) -> Free {
        Free { lo: [bb.min_x, bb.min_y, bb.min_z], hi: [bb.max_x + 1, bb.max_y + 1, bb.max_z + 1], carved: Vec::new() }
    }

    /// `!joinIsNotEmpty(free, create(AABB.of(bb).deflate(0.25)), ONLY_SECOND)`.
    fn fits(&self, bb: &BoundingBox) -> bool {
        bb.min_x >= self.lo[0]
            && bb.min_y >= self.lo[1]
            && bb.min_z >= self.lo[2]
            && bb.max_x < self.hi[0]
            && bb.max_y < self.hi[1]
            && bb.max_z < self.hi[2]
            && !self.carved.iter().any(|c| c.intersects(bb))
    }
}

type FreeRef = Rc<RefCell<Free>>;

struct PieceState {
    piece: usize,
    free: FreeRef,
    depth: i32,
}

/// `SequencedPriorityIterator`.
#[derive(Default)]
struct Sequenced {
    queues: BTreeMap<i32, VecDeque<PieceState>>,
}

impl Sequenced {
    fn add(&mut self, s: PieceState, priority: i32) {
        self.queues.entry(priority).or_default().push_back(s);
    }

    fn next(&mut self) -> Option<PieceState> {
        let key = *self.queues.iter().rev().find(|(_, q)| !q.is_empty())?.0;
        self.queues.get_mut(&key)?.pop_front()
    }
}

struct Placer<'a> {
    g: &'a VanillaGenerator,
    random: &'a mut WorldgenRandom,
    max_depth: i32,
    expansion_hack: bool,
    liquid: Liquid,
    aliases: &'a AliasLookup,
    pieces: Vec<JigsawPiece>,
    boxes: Vec<BoundingBox>,
    placing: Sequenced,
}

fn rotations_shuffled(random: &mut dyn RandomSource) -> Vec<Rotation> {
    let mut v = Rotation::ALL.to_vec();
    shuffle(&mut v, random);
    v
}

impl Placer<'_> {
    fn first_free(&self, x: i32, z: i32) -> i32 {
        self.g.base_height(x, z, Heights::WorldSurfaceWg)
    }

    fn try_placing_children(&mut self, source: usize, context_free: FreeRef, depth: i32) {
        let src = self.pieces[source].clone();
        let src_bb = self.boxes[source];
        let src_rigid = src.element.projection == Projection::Rigid;
        let src_box_y = src_bb.min_y;
        let mut source_free: Option<FreeRef> = None;
        let jigsaws = src.element.shuffled_jigsaws(src.position, src.rotation, self.random);
        'sources: for sj in jigsaws {
            let target_jigsaw_pos = offset(sj.pos, sj.front);
            let sj_local_y = sj.pos.1 - src_box_y;
            let mut sj_base_height = i32::MIN;
            let pool_name = self.aliases.lookup(&sj.pool).to_string();
            let Some(target_pool) = pool(&pool_name) else { continue };
            if target_pool.size() == 0 && pool_name != EMPTY_ID {
                continue;
            }
            let Some(fallback) = pool(&target_pool.fallback) else { continue };
            if fallback.size() == 0 && target_pool.fallback != EMPTY_ID {
                continue;
            }
            let inside = src_bb.contains(target_jigsaw_pos.0, target_jigsaw_pos.1, target_jigsaw_pos.2);
            let children_free = if inside {
                source_free.get_or_insert_with(|| Rc::new(RefCell::new(Free::of_box(&src_bb)))).clone()
            } else {
                context_free.clone()
            };
            let mut targets: Vec<Arc<Element>> = Vec::new();
            if depth != self.max_depth {
                targets.extend(target_pool.shuffled_templates(self.random));
            }
            targets.extend(fallback.shuffled_templates(self.random));
            for te in targets {
                if te.is_empty() {
                    break;
                }
                for trot in rotations_shuffled(self.random) {
                    let Some(hack_box) = te.bounding_box((0, 0, 0), trot) else { continue };
                    let tjs = te.shuffled_jigsaws((0, 0, 0), trot, self.random);
                    let expand_to = if self.expansion_hack && hack_box.y_span() <= 16 {
                        tjs.iter()
                            .map(|tj| {
                                let f = offset(tj.pos, tj.front);
                                if !hack_box.contains(f.0, f.1, f.2) {
                                    return 0;
                                }
                                let child_name = self.aliases.lookup(&tj.pool);
                                let child = pool(child_name);
                                let child_size = child.as_ref().map_or(0, |p| p.max_size());
                                let fb_size = child.as_ref().and_then(|p| pool(&p.fallback)).map_or(0, |p| p.max_size());
                                child_size.max(fb_size)
                            })
                            .max()
                            .unwrap_or(0)
                    } else {
                        0
                    };
                    for tj in &tjs {
                        if !can_attach(&sj, tj) {
                            continue;
                        }
                        let raw_target_box_pos = (target_jigsaw_pos.0 - tj.pos.0, target_jigsaw_pos.1 - tj.pos.1, target_jigsaw_pos.2 - tj.pos.2);
                        let raw_bb = hack_box.moved(raw_target_box_pos.0, raw_target_box_pos.1, raw_target_box_pos.2);
                        let raw_target_y = raw_bb.min_y;
                        let target_rigid = te.projection == Projection::Rigid;
                        let tj_local_y = tj.pos.1;
                        let delta_y = sj_local_y - tj_local_y + sj.front.step().1;
                        let target_box_y = if src_rigid && target_rigid {
                            src_box_y + delta_y
                        } else {
                            if sj_base_height == i32::MIN {
                                sj_base_height = self.first_free(sj.pos.0, sj.pos.2);
                            }
                            sj_base_height - tj_local_y
                        };
                        let y_offset = target_box_y - raw_target_y;
                        let mut target_bb = raw_bb.moved(0, y_offset, 0);
                        let target_box_pos = (raw_target_box_pos.0, raw_target_box_pos.1 + y_offset, raw_target_box_pos.2);
                        if expand_to > 0 {
                            let new_size = (expand_to + 1).max(target_bb.max_y - target_bb.min_y);
                            target_bb = target_bb.encapsulate_pos(target_bb.min_x, target_bb.min_y + new_size, target_bb.min_z);
                        }
                        if !children_free.borrow().fits(&target_bb) {
                            continue;
                        }
                        children_free.borrow_mut().carved.push(target_bb);
                        let src_gld = src.ground_level_delta;
                        let target_gld = if target_rigid { src_gld - delta_y } else { 1 };
                        let junction_y = if src_rigid {
                            src_box_y + sj_local_y
                        } else if target_rigid {
                            target_box_y + tj_local_y
                        } else {
                            if sj_base_height == i32::MIN {
                                sj_base_height = self.first_free(sj.pos.0, sj.pos.2);
                            }
                            sj_base_height + delta_y / 2
                        };
                        self.pieces[source].junctions.push(Junction {
                            source_x: target_jigsaw_pos.0,
                            source_ground_y: junction_y - sj_local_y + src_gld,
                            source_z: target_jigsaw_pos.2,
                            delta_y,
                            dest_projection: te.projection,
                        });
                        let target_piece = JigsawPiece {
                            element: te.clone(),
                            position: target_box_pos,
                            ground_level_delta: target_gld,
                            rotation: trot,
                            liquid: self.liquid,
                            junctions: vec![Junction {
                                source_x: sj.pos.0,
                                source_ground_y: junction_y - tj_local_y + target_gld,
                                source_z: sj.pos.2,
                                delta_y: -delta_y,
                                dest_projection: src.element.projection,
                            }],
                        };
                        self.pieces.push(target_piece);
                        self.boxes.push(target_bb);
                        if depth < self.max_depth {
                            let idx = self.pieces.len() - 1;
                            self.placing.add(PieceState { piece: idx, free: children_free.clone(), depth: depth + 1 }, sj.placement_priority);
                        }
                        continue 'sources;
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ start

fn anchor(v: &Value, min_y: i32, height: i32) -> i32 {
    if let Some(n) = v["absolute"].as_i64() {
        n as i32
    } else if let Some(n) = v["above_bottom"].as_i64() {
        min_y + n as i32
    } else if let Some(n) = v["below_top"].as_i64() {
        min_y + height - 1 - n as i32
    } else {
        0
    }
}

/// `HeightProvider.sample`.
fn sample_height(v: &Value, random: &mut dyn RandomSource, min_y: i32, height: i32) -> i32 {
    match v["type"].as_str().map(|t| t.strip_prefix("minecraft:").unwrap_or(t)) {
        Some("uniform") => {
            let (lo, hi) = (anchor(&v["min_inclusive"], min_y, height), anchor(&v["max_inclusive"], min_y, height));
            if lo > hi { lo } else { random.next_int_bound(hi - lo + 1) + lo }
        }
        Some("constant") => anchor(&v["value"], min_y, height),
        _ => anchor(v, min_y, height),
    }
}

fn parse_max_distance(v: &Value) -> (i32, i32) {
    match v {
        Value::Number(n) => {
            let h = n.as_i64().unwrap_or(80) as i32;
            (h, h)
        }
        o => (o["horizontal"].as_i64().unwrap_or(80) as i32, o["vertical"].as_i64().map_or(4064, |x| x as i32)),
    }
}

fn parse_padding(v: Option<&Value>) -> (i32, i32) {
    match v {
        Some(Value::Number(n)) => {
            let p = n.as_i64().unwrap_or(0) as i32;
            (p, p)
        }
        Some(o @ Value::Object(_)) => (o["bottom"].as_i64().unwrap_or(0) as i32, o["top"].as_i64().unwrap_or(0) as i32),
        _ => (0, 0),
    }
}

/// `DimensionPadding`: the start piece must keep `bottom` blocks above the dimension floor and `top`
/// below its ceiling (`JigsawPlacement.addPieces`, `!dimensionPadding.isValid(...)`).
fn violates_padding(bb: &BoundingBox, min_y: i32, max_y: i32, bottom: i32, top: i32) -> bool {
    (bottom != 0 || top != 0) && (bb.min_y < min_y + bottom || bb.max_y > max_y - top)
}

/// `JigsawStructure.findGenerationPoint` + `JigsawPlacement.addPieces` + the biome check.
pub fn jigsaw_start(g: &VanillaGenerator, def_index: usize, cx: i32, cz: i32, random: &mut WorldgenRandom) -> Option<StructureStart> {
    let mgr = g.structures.as_ref()?;
    let def = &mgr.structures[def_index];
    let j = &def.json;
    let s = &g.compiled.settings;
    let (min_y, height) = (s.min_y, s.height);
    let max_y = min_y + height - 1;
    let start_height = sample_height(&j["start_height"], random, min_y, height);
    let position = (cx * 16, start_height, cz * 16);
    let aliases = AliasLookup::create(j["pool_aliases"].as_array().map_or(&[], Vec::as_slice), position, g.compiled.state.seed);
    let max_depth = j["size"].as_i64().unwrap_or(0) as i32;
    let project = j["project_start_to_heightmap"].as_str();
    let (h_dist, v_dist) = parse_max_distance(&j["max_distance_from_center"]);
    let (pad_bottom, pad_top) = parse_padding(j.get("dimension_padding"));
    let liquid = j.get("liquid_settings").and_then(parse_liquid).unwrap_or(Liquid::ApplyWaterlogging);

    let center_rotation = Rotation::ALL[random.next_int_bound(4) as usize];
    let start_pool_name = aliases.lookup(&template::normalize_id(j["start_pool"].as_str().unwrap_or(EMPTY_ID))).to_string();
    let center_pool = pool(&start_pool_name)?;
    let center_element = center_pool.random_template(random)?;
    if center_element.is_empty() {
        return None;
    }
    let anchored = match j.get("start_jigsaw_name").and_then(Value::as_str) {
        Some(target) => {
            let target = template::normalize_id(target);
            let found = center_element.shuffled_jigsaws(position, center_rotation, random).into_iter().find(|jg| jg.name.as_deref() == Some(target.as_str()));
            found?.pos
        }
        None => position,
    };
    let local = (anchored.0 - position.0, anchored.1 - position.1, anchored.2 - position.2);
    let adjusted = (position.0 - local.0, position.1 - local.1, position.2 - local.2);
    let mut center = JigsawPiece {
        element: center_element.clone(),
        position: adjusted,
        ground_level_delta: 1,
        rotation: center_rotation,
        liquid,
        junctions: Vec::new(),
    };
    let mut center_bb = center_element.bounding_box(adjusted, center_rotation)?;
    let box_ = center_bb;
    let center_x = (box_.max_x + box_.min_x) / 2;
    let center_z = (box_.max_z + box_.min_z) / 2;
    let bottom_y = match project {
        None => adjusted.1,
        Some(hm) => {
            let qx = center_x >> 2;
            let qz = center_z >> 2;
            if !(min_y >> 2..=max_y >> 2).any(|qy| def.biomes.contains(&g.point(qx, qy, qz))) {
                return None;
            }
            let kind = if hm.starts_with("OCEAN_FLOOR") { Heights::OceanFloorWg } else { Heights::WorldSurfaceWg };
            position.1 + g.base_height(center_x, center_z, kind)
        }
    };
    let old_absolute_ground_y = box_.min_y + center.ground_level_delta;
    let dy = bottom_y - old_absolute_ground_y;
    center.position.1 += dy;
    center_bb = center_bb.moved(0, dy, 0);
    if violates_padding(&center_bb, min_y, max_y, pad_bottom, pad_top) {
        return None;
    }
    let center_y = bottom_y + local.1;
    let stub = (center_x, center_y, center_z);
    if !g.biome_ok(def, stub.0, stub.1, stub.2) {
        return None;
    }

    let mut pieces = vec![center];
    let mut boxes = vec![center_bb];
    if max_depth > 0 {
        let free = Rc::new(RefCell::new(Free {
            lo: [center_x - h_dist, (center_y - v_dist).max(min_y + pad_bottom), center_z - h_dist],
            hi: [center_x + h_dist + 1, (center_y + v_dist + 1).min(max_y + 1 - pad_top), center_z + h_dist + 1],
            carved: vec![center_bb],
        }));
        let mut placer = Placer {
            g,
            random,
            max_depth,
            expansion_hack: j["use_expansion_hack"].as_bool().unwrap_or(false),
            liquid,
            aliases: &aliases,
            pieces,
            boxes,
            placing: Sequenced::default(),
        };
        placer.try_placing_children(0, free, 0);
        while let Some(state) = placer.placing.next() {
            placer.try_placing_children(state.piece, state.free, state.depth);
        }
        pieces = placer.pieces;
        boxes = placer.boxes;
    }
    let out: Vec<Piece> = pieces
        .into_iter()
        .zip(boxes)
        .map(|(p, bb)| Piece { ty: "minecraft:jigsaw", bb, depth: 0, data: PieceData::Jigsaw(p) })
        .collect();
    Some(StructureStart { structure: def_index, id: def.id.clone(), chunk: (cx, cz), pos: stub, pieces: out })
}

/// `JigsawPlacement.generateJigsaw` (`/place jigsaw`): the pieces grown from `pool` at `position`,
/// starting at the jigsaw named `target`, with no heightmap projection, biome check or aliases.
pub fn command_start(
    g: &VanillaGenerator,
    pool_name: &str,
    target: &str,
    max_depth: i32,
    position: Pos,
    random: &mut WorldgenRandom,
) -> Option<StructureStart> {
    let s = &g.compiled.settings;
    let (min_y, height) = (s.min_y, s.height);
    let max_y = min_y + height - 1;
    let liquid = Liquid::ApplyWaterlogging;
    let aliases = AliasLookup::default();
    let center_rotation = Rotation::ALL[random.next_int_bound(4) as usize];
    let center_pool = pool(&template::normalize_id(pool_name))?;
    let center_element = center_pool.random_template(random)?;
    if center_element.is_empty() {
        return None;
    }
    let target = template::normalize_id(target);
    let anchored = center_element
        .shuffled_jigsaws(position, center_rotation, random)
        .into_iter()
        .find(|jg| jg.name.as_deref() == Some(target.as_str()))?
        .pos;
    let local = (anchored.0 - position.0, anchored.1 - position.1, anchored.2 - position.2);
    let adjusted = (position.0 - local.0, position.1 - local.1, position.2 - local.2);
    let mut center = JigsawPiece {
        element: center_element.clone(),
        position: adjusted,
        ground_level_delta: 1,
        rotation: center_rotation,
        liquid,
        junctions: Vec::new(),
    };
    let mut center_bb = center_element.bounding_box(adjusted, center_rotation)?;
    let center_x = (center_bb.max_x + center_bb.min_x) / 2;
    let center_z = (center_bb.max_z + center_bb.min_z) / 2;
    let bottom_y = adjusted.1;
    let dy = bottom_y - (center_bb.min_y + center.ground_level_delta);
    center.position.1 += dy;
    center_bb = center_bb.moved(0, dy, 0);
    let center_y = bottom_y + local.1;
    let mut pieces = vec![center];
    let mut boxes = vec![center_bb];
    if max_depth > 0 {
        let free = Rc::new(RefCell::new(Free {
            lo: [center_x - 128, (center_y - 128).max(min_y), center_z - 128],
            hi: [center_x + 129, (center_y + 129).min(max_y + 1), center_z + 129],
            carved: vec![center_bb],
        }));
        let mut placer = Placer {
            g,
            random,
            max_depth,
            expansion_hack: false,
            liquid,
            aliases: &aliases,
            pieces,
            boxes,
            placing: Sequenced::default(),
        };
        placer.try_placing_children(0, free, 0);
        while let Some(state) = placer.placing.next() {
            placer.try_placing_children(state.piece, state.free, state.depth);
        }
        pieces = placer.pieces;
        boxes = placer.boxes;
    }
    let out: Vec<Piece> = pieces
        .into_iter()
        .zip(boxes)
        .map(|(p, bb)| Piece { ty: "minecraft:jigsaw", bb, depth: 0, data: PieceData::Jigsaw(p) })
        .collect();
    Some(StructureStart { structure: usize::MAX, id: String::new(), chunk: (position.0 >> 4, position.2 >> 4), pos: (center_x, center_y, center_z), pieces: out })
}

// ------------------------------------------------------------------ placing

/// `PoolElementStructurePiece.place` into the decoration region (writes only inside `ctx.chunk`).
pub fn place_piece(piece: &JigsawPiece, ctx: &mut Post, random: &mut DecoRandom, reference: Pos) {
    place_element(&piece.element, piece, ctx, random, reference);
}

fn place_element(el: &Element, piece: &JigsawPiece, ctx: &mut Post, random: &mut DecoRandom, reference: Pos) -> bool {
    match &el.kind {
        ElementKind::Empty => true,
        ElementKind::List(elements) => {
            for e in elements {
                if !place_element(e, piece, ctx, random, reference) {
                    return false;
                }
            }
            true
        }
        ElementKind::Feature(id) => ctx.g.features.place_by_id(id, ctx.region, random, piece.position),
        ElementKind::Single { location, legacy, procs, liquid } => {
            let Some(tpl) = template::template(location) else { return false };
            let sb = bd::block_id_by_name("minecraft:structure_block").unwrap_or(0);
            let air = bd::block_id_by_name("minecraft:air").unwrap_or(0);
            let mut list: Vec<Proc> = Vec::new();
            if !*legacy {
                list.push(Proc::BlockIgnore(vec![sb]));
            }
            if !ctx.keep_jigsaws {
                list.push(Proc::JigsawReplace);
            }
            list.extend(procs.iter().cloned());
            if el.projection == Projection::TerrainMatching {
                list.push(Proc::Gravity { ocean_floor: false, wg: true, offset: -1 });
            }
            if *legacy {
                list.push(Proc::BlockIgnore(vec![air, sb]));
            }
            let settings = PlaceSettings {
                rotation: piece.rotation,
                mirror: Mirror::None,
                pivot: (0, 0, 0),
                processors: &list,
                clip: ctx.chunk,
                liquid: liquid.unwrap_or(piece.liquid),
                known_shape: true,
            };
            place::place_template(ctx.region, ctx.tags, ctx.seed, &tpl, piece.position, reference, &settings, random)
        }
    }
}

// ------------------------------------------------------------------ NBT

fn json_to_nbt(v: &Value) -> composter_nbt::Tag {
    use composter_nbt::{Compound, Tag};
    match v {
        Value::Null => Tag::string(""),
        Value::Bool(b) => Tag::bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Tag::Int(i as i32),
            None => Tag::Float(n.as_f64().unwrap_or(0.0) as f32),
        },
        Value::String(s) => Tag::string(s.clone()),
        Value::Array(a) => Tag::List(a.iter().map(json_to_nbt).collect()),
        Value::Object(o) => {
            let mut c = Compound::new();
            for (k, x) in o {
                c.insert(k.clone(), json_to_nbt(x));
            }
            Tag::Compound(c)
        }
    }
}

/// The piece compound (`PoolElementStructurePiece.addAdditionalSaveData`).
pub fn piece_nbt(p: &JigsawPiece, c: &mut composter_nbt::Compound) {
    use composter_nbt::{Compound, Tag};
    c.insert("PosX", p.position.0);
    c.insert("PosY", p.position.1);
    c.insert("PosZ", p.position.2);
    c.insert("ground_level_delta", p.ground_level_delta);
    c.insert("pool_element", json_to_nbt(&p.element.json));
    c.insert("rotation", Tag::string(p.rotation.name()));
    c.insert(
        "junctions",
        Tag::List(
            p.junctions
                .iter()
                .map(|j| {
                    Tag::Compound(
                        Compound::new()
                            .with("source_x", j.source_x)
                            .with("source_ground_y", j.source_ground_y)
                            .with("source_z", j.source_z)
                            .with("delta_y", j.delta_y)
                            .with("dest_proj", Tag::string(j.dest_projection.name())),
                    )
                })
                .collect(),
        ),
    );
    if p.liquid != Liquid::ApplyWaterlogging {
        c.insert("liquid_settings", Tag::string("ignore_waterlogging"));
    }
}

#[allow(dead_code)]
fn unused() -> u16 {
    named_state("minecraft:air")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The `pool_aliases` of `minecraft:trial_chambers` (26.3).
    fn trial_chamber_aliases() -> Vec<Value> {
        let direct = |alias: &str, target: &str| {
            json!({"type": "minecraft:direct", "alias": format!("minecraft:trial_chambers/spawner/contents/{alias}"),
                   "target": format!("minecraft:trial_chambers/spawner/{target}")})
        };
        let group = |name: &str| json!({"weight": 1, "data": [direct("ranged", &format!("ranged/{name}")), direct("slow_ranged", &format!("slow_ranged/{name}"))]});
        let random = |alias: &str, targets: &[&str]| {
            json!({"type": "minecraft:random", "alias": format!("minecraft:trial_chambers/spawner/contents/{alias}"),
                   "targets": targets.iter().map(|t| json!({"weight": 1, "data": format!("minecraft:trial_chambers/spawner/{alias}/{t}")})).collect::<Vec<_>>()})
        };
        vec![
            json!({"type": "minecraft:random_group", "groups": [group("skeleton"), group("stray"), group("poison_skeleton")]}),
            random("melee", &["zombie", "husk", "spider"]),
            random("small_melee", &["slime", "cave_spider", "silverfish", "baby_zombie"]),
        ]
    }

    fn resolved(seed: i64, pos: Pos) -> Vec<String> {
        let lookup = AliasLookup::create(&trial_chamber_aliases(), pos, seed);
        ["ranged", "slow_ranged", "melee", "small_melee"]
            .iter()
            .map(|a| lookup.lookup(&format!("minecraft:trial_chambers/spawner/contents/{a}")).to_string())
            .collect()
    }

    #[test]
    fn pool_aliases_are_a_pure_function_of_seed_and_position() {
        assert_eq!(resolved(20260101, (16, -30, -496)), resolved(20260101, (16, -30, -496)));
        // Every alias is bound to a concrete pool, none stays as itself.
        for target in resolved(7, (0, -40, 0)) {
            assert!(!target.contains("/contents/"), "{target}");
        }
    }

    #[test]
    fn pool_aliases_vary_with_position_and_keep_a_random_group_together() {
        let mut ranged = std::collections::BTreeSet::new();
        let mut melee = std::collections::BTreeSet::new();
        for i in 0..64 {
            let r = resolved(1234, (i * 16, -30, i * 7));
            // `random_group` binds both aliases of the picked group: the same mob in both pools.
            assert_eq!(r[0].rsplit('/').next(), r[1].rsplit('/').next(), "{r:?}");
            ranged.insert(r[0].clone());
            melee.insert(r[2].clone());
        }
        assert_eq!(ranged.len(), 3, "{ranged:?}");
        assert_eq!(melee.len(), 3, "{melee:?}");
        assert_ne!(resolved(1, (0, -30, 0)), resolved(2, (0, -30, 0)), "the seed takes part in the draw");
    }

    #[test]
    fn a_structure_without_aliases_resolves_every_pool_to_itself() {
        let lookup = AliasLookup::create(&[], (0, 0, 0), 1);
        assert_eq!(lookup.lookup("minecraft:village/plains/town_centers"), "minecraft:village/plains/town_centers");
    }

    #[test]
    fn a_direct_alias_replaces_the_pool_it_names() {
        let bindings = vec![json!({"type": "minecraft:direct", "alias": "minecraft:a/start", "target": "minecraft:b/other"})];
        let lookup = AliasLookup::create(&bindings, (1, 2, 3), 9);
        assert_eq!(lookup.lookup("minecraft:a/start"), "minecraft:b/other");
        assert_eq!(lookup.lookup("minecraft:a/unrelated"), "minecraft:a/unrelated");
    }

    #[test]
    fn dimension_padding_accepts_a_number_or_bottom_and_top() {
        assert_eq!(parse_padding(Some(&json!(10))), (10, 10));
        assert_eq!(parse_padding(Some(&json!({"bottom": 3, "top": 5}))), (3, 5));
        assert_eq!(parse_padding(Some(&json!({"top": 5}))), (0, 5));
        assert_eq!(parse_padding(None), (0, 0));
    }

    #[test]
    fn dimension_padding_rejects_a_start_piece_too_close_to_the_limits() {
        let bb = |lo, hi| BoundingBox::new(0, lo, 0, 10, hi, 10);
        // Overworld: -64..=319 with the trial chambers' padding of 10.
        assert!(!violates_padding(&bb(-54, 100), -64, 319, 10, 10));
        assert!(violates_padding(&bb(-55, 100), -64, 319, 10, 10), "one block into the bottom padding");
        assert!(!violates_padding(&bb(0, 309), -64, 319, 10, 10));
        assert!(violates_padding(&bb(0, 310), -64, 319, 10, 10), "one block into the top padding");
        assert!(!violates_padding(&bb(-64, 319), -64, 319, 0, 0), "no padding never rejects");
    }

    #[test]
    fn liquid_settings_are_parsed_by_name() {
        assert_eq!(parse_liquid(&json!("ignore_waterlogging")), Some(Liquid::IgnoreWaterlogging));
        assert_eq!(parse_liquid(&json!("apply_waterlogging")), Some(Liquid::ApplyWaterlogging));
        assert_eq!(parse_liquid(&json!("other")), None);
    }
}

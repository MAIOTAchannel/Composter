//! Biome sources of Java Edition 26.3: the multi-noise climate search (`Climate`,
//! `MultiNoiseBiomeSource`) with its R-tree, the End biome source (`TheEndBiomeSource`) and
//! the block-resolution zoom of `BiomeManager`.
//!
//! Biomes are identified by a [`BiomeId`]: an index into [`biome_names`], the sorted ids of
//! the embedded `worldgen/biome` registry.
//!
//! The parameter lists of the `overworld` and `nether` presets are not part of the data
//! pack (it only names the preset); they come from the data generator's `biome_parameters`
//! reports, packed by `cargo xtask gen-worldgen` into `data/biome_parameters.bin`.

use std::io::Read;
use std::sync::{Arc, OnceLock};

use serde_json::Value;

use super::density::{Compiler, Df, RandomState, Sampler, SamplerContext, SamplerRef, Volume};
use super::noise::{NoiseStack, NormalNoise};
use super::random::LegacyRandom;

// ----------------------------------------------------------------- Biome ids

/// Index into [`biome_names`].
pub type BiomeId = u16;

/// Sorted ids (`minecraft:plains`, ...) of every biome in the embedded registry.
pub fn biome_names() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| super::data::WorldgenData::embedded().ids("biome"))
}

/// The id of a biome (`minecraft:` prefix optional).
pub fn biome_id(name: &str) -> Option<BiomeId> {
    let full;
    let name = if name.contains(':') {
        name
    } else {
        full = format!("minecraft:{name}");
        &full
    };
    biome_names()
        .binary_search_by(|n| n.as_str().cmp(name))
        .ok()
        .map(|i| i as BiomeId)
}

pub fn biome_name(id: BiomeId) -> &'static str {
    &biome_names()[id as usize]
}

fn require_biome(name: &str) -> BiomeId {
    biome_id(name).unwrap_or_else(|| panic!("unknown biome {name}"))
}

// ------------------------------------------------------------------ Climate

/// `Climate.quantizeCoord`: `(long)(coord * 10000.0F)` (truncating, saturating, NaN -> 0).
#[inline]
pub fn quantize_coord(coord: f32) -> i64 {
    (coord * 10000.0f32) as i64
}

/// `Climate.unquantizeCoord`.
#[inline]
pub fn unquantize_coord(coord: i64) -> f32 {
    coord as f32 / 10000.0f32
}

/// A quantised closed interval of one climate axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parameter {
    pub min: i64,
    pub max: i64,
}

impl Parameter {
    pub fn point(v: f32) -> Self {
        Self::span(v, v)
    }

    pub fn span(min: f32, max: f32) -> Self {
        assert!(min <= max, "min > max: {min} {max}");
        Self {
            min: quantize_coord(min),
            max: quantize_coord(max),
        }
    }

    /// Distance from `target` to the interval (0 inside).
    #[inline]
    pub fn distance(&self, target: i64) -> i64 {
        let above = target - self.max;
        let below = self.min - target;
        if above > 0 { above } else { below.max(0) }
    }

    fn union(&self, other: &Parameter) -> Parameter {
        Parameter {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    /// `(min + max) / 2` with Java's truncating long division.
    #[inline]
    fn center(&self) -> i64 {
        (self.min + self.max) / 2
    }
}

/// The parameters of one biome entry: six intervals and a quantised offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParameterPoint {
    pub temperature: Parameter,
    pub humidity: Parameter,
    pub continentalness: Parameter,
    pub erosion: Parameter,
    pub depth: Parameter,
    pub weirdness: Parameter,
    pub offset: i64,
}

impl ParameterPoint {
    /// The 7-dimensional box used by the R-tree (the offset as a degenerate interval).
    pub fn parameter_space(&self) -> [Parameter; 7] {
        [
            self.temperature,
            self.humidity,
            self.continentalness,
            self.erosion,
            self.depth,
            self.weirdness,
            Parameter {
                min: self.offset,
                max: self.offset,
            },
        ]
    }

    pub fn fitness(&self, target: &TargetPoint) -> i64 {
        distance_sq(&self.parameter_space(), &target.to_parameter_array())
    }
}

/// A sampled, quantised climate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TargetPoint {
    pub temperature: i64,
    pub humidity: i64,
    pub continentalness: i64,
    pub erosion: i64,
    pub depth: i64,
    pub weirdness: i64,
}

impl TargetPoint {
    /// `Climate.target`.
    pub fn from_values(
        temperature: f32,
        humidity: f32,
        continentalness: f32,
        erosion: f32,
        depth: f32,
        weirdness: f32,
    ) -> Self {
        Self {
            temperature: quantize_coord(temperature),
            humidity: quantize_coord(humidity),
            continentalness: quantize_coord(continentalness),
            erosion: quantize_coord(erosion),
            depth: quantize_coord(depth),
            weirdness: quantize_coord(weirdness),
        }
    }

    pub fn to_parameter_array(&self) -> [i64; 7] {
        [
            self.temperature,
            self.humidity,
            self.continentalness,
            self.erosion,
            self.depth,
            self.weirdness,
            0,
        ]
    }
}

#[inline]
fn distance_sq(space: &[Parameter; 7], target: &[i64; 7]) -> i64 {
    let mut d = 0i64;
    for i in 0..7 {
        let a = space[i].distance(target[i]);
        d += a * a;
    }
    d
}

// ------------------------------------------------------------------- R-tree

const NO_LEAF: u32 = u32::MAX;

/// Per-caller state of a lookup: the last leaf found (`Climate.RTree.lastResult`, a
/// thread local in vanilla). It seeds the next search, so among equally distant entries
/// the previous result wins: lookups only reproduce vanilla exactly when issued in the
/// same order.
#[derive(Clone, Copy, Debug)]
pub struct LastLeaf(u32);

impl Default for LastLeaf {
    fn default() -> Self {
        LastLeaf(NO_LEAF)
    }
}

#[derive(Clone)]
struct Node {
    space: [Parameter; 7],
    /// Leaf: index into the value list. Sub tree: `children[start..start + len]`.
    leaf: Option<u32>,
    start: u32,
    len: u32,
}

/// `Climate.RTree`, built exactly like vanilla (the tree shape decides which of several
/// equally distant entries is returned).
#[derive(Clone)]
pub struct RTree {
    nodes: Vec<Node>,
    children: Vec<u32>,
    root: u32,
}

/// Build-time node: its box and either a leaf value index or child build nodes.
struct BuildNode {
    space: [Parameter; 7],
    leaf: Option<u32>,
    children: Vec<BuildNode>,
}

impl BuildNode {
    fn subtree(children: Vec<BuildNode>) -> BuildNode {
        assert!(!children.is_empty(), "SubTree needs at least one child");
        let mut space = children[0].space;
        for c in &children[1..] {
            for (s, p) in space.iter_mut().zip(&c.space) {
                *s = p.union(s);
            }
        }
        BuildNode {
            space,
            leaf: None,
            children,
        }
    }
}

fn lexicographic_key(n: &BuildNode, dimension: usize, absolute: bool) -> [i64; 7] {
    let mut key = [0i64; 7];
    for (d, k) in key.iter_mut().enumerate() {
        let c = n.space[(dimension + d) % 7].center();
        *k = if absolute { c.abs() } else { c };
    }
    key
}

fn sort_nodes(nodes: &mut [BuildNode], dimension: usize, absolute: bool) {
    // Java's `List.sort` is a stable merge sort, as is `sort_by_cached_key`.
    nodes.sort_by_cached_key(|n| lexicographic_key(n, dimension, absolute));
}

/// `(int) Math.pow(cpn, Math.floor(Math.log(n - 0.01) / Math.log(cpn)))`.
fn expected_children(n: usize, children_per_node: usize) -> usize {
    let cpn = children_per_node as f64;
    cpn.powi(((n as f64 - 0.01).ln() / cpn.ln()).floor() as i32) as usize
}

fn bucketize(nodes: Vec<BuildNode>, children_per_node: usize) -> Vec<BuildNode> {
    let expected = expected_children(nodes.len(), children_per_node);
    let mut buckets = Vec::new();
    let mut current = Vec::new();
    for n in nodes {
        current.push(n);
        if current.len() >= expected {
            buckets.push(BuildNode::subtree(std::mem::take(&mut current)));
        }
    }
    if !current.is_empty() {
        buckets.push(BuildNode::subtree(current));
    }
    buckets
}

fn cost(space: &[Parameter; 7]) -> i64 {
    space.iter().map(|p| (p.max - p.min).abs()).sum()
}

/// `RTree.build`.
fn build(mut children: Vec<BuildNode>, children_per_node: usize) -> BuildNode {
    assert!(!children.is_empty(), "Need at least one child to build a node");
    if children.len() == 1 {
        return children.pop().unwrap();
    }
    if children.len() <= children_per_node {
        children.sort_by_cached_key(|n| n.space.iter().map(|p| p.center().abs()).sum::<i64>());
        return BuildNode::subtree(children);
    }
    // Find the dimension whose bucketing has the smallest total extent. The list is sorted
    // in place for every dimension in turn, as in vanilla (it matters for full ties).
    let mut min_cost = i64::MAX;
    let mut min_dimension = 0;
    for d in 0..7 {
        sort_nodes(&mut children, d, false);
        let total = bucket_costs(&children, children_per_node);
        if min_cost > total {
            min_cost = total;
            min_dimension = d;
        }
    }
    // Vanilla keeps the buckets of the winning iteration. Each key compares all seven
    // centres, so only nodes tied in every centre compare equal, and those keep their input
    // order under every (stable) sort: re-sorting by the winning dimension restores the
    // list exactly as it was in that iteration.
    if min_dimension != 6 {
        sort_nodes(&mut children, min_dimension, false);
    }
    let mut buckets = bucketize(children, children_per_node);
    sort_nodes(&mut buckets, min_dimension, true);
    let built = buckets
        .into_iter()
        .map(|b| build(b.children, children_per_node))
        .collect();
    BuildNode::subtree(built)
}

/// Total cost of bucketizing `nodes` (as `bucketize` + `cost`, without allocating).
fn bucket_costs(nodes: &[BuildNode], children_per_node: usize) -> i64 {
    let expected = expected_children(nodes.len(), children_per_node);
    nodes
        .chunks(expected.max(1))
        .map(|chunk| {
            let mut space = chunk[0].space;
            for c in &chunk[1..] {
                for (s, p) in space.iter_mut().zip(&c.space) {
                    *s = p.union(s);
                }
            }
            cost(&space)
        })
        .sum()
}

impl RTree {
    pub const CHILDREN_PER_NODE: usize = 19;

    pub fn new(points: &[ParameterPoint], children_per_node: usize) -> Self {
        assert!(!points.is_empty(), "Need at least one value to build the search tree.");
        let leaves = points
            .iter()
            .enumerate()
            .map(|(i, p)| BuildNode {
                space: p.parameter_space(),
                leaf: Some(i as u32),
                children: Vec::new(),
            })
            .collect();
        let root = build(leaves, children_per_node);
        let mut tree = RTree {
            nodes: Vec::new(),
            children: Vec::new(),
            root: 0,
        };
        tree.root = tree.flatten(root);
        tree
    }

    fn flatten(&mut self, n: BuildNode) -> u32 {
        let id = self.nodes.len() as u32;
        self.nodes.push(Node {
            space: n.space,
            leaf: n.leaf,
            start: 0,
            len: 0,
        });
        let ids: Vec<u32> = n.children.into_iter().map(|c| self.flatten(c)).collect();
        let start = self.children.len() as u32;
        self.children.extend_from_slice(&ids);
        let node = &mut self.nodes[id as usize];
        node.start = start;
        node.len = ids.len() as u32;
        id
    }

    /// Index (into the value list) of the closest entry, `RTree.search`.
    pub fn search(&self, target: &TargetPoint, last: &mut LastLeaf) -> usize {
        let t = target.to_parameter_array();
        let leaf = self.search_node(self.root, &t, last.0);
        last.0 = leaf;
        self.nodes[leaf as usize].leaf.unwrap() as usize
    }

    fn search_node(&self, node: u32, target: &[i64; 7], candidate: u32) -> u32 {
        let n = &self.nodes[node as usize];
        if n.leaf.is_some() {
            return node;
        }
        let mut min_distance = if candidate == NO_LEAF {
            i64::MAX
        } else {
            distance_sq(&self.nodes[candidate as usize].space, target)
        };
        let mut closest = candidate;
        for &child in &self.children[n.start as usize..(n.start + n.len) as usize] {
            let child_distance = distance_sq(&self.nodes[child as usize].space, target);
            if min_distance > child_distance {
                let leaf = self.search_node(child, target, closest);
                let leaf_distance = if leaf == child {
                    child_distance
                } else {
                    distance_sq(&self.nodes[leaf as usize].space, target)
                };
                if min_distance > leaf_distance {
                    min_distance = leaf_distance;
                    closest = leaf;
                }
            }
        }
        closest
    }
}

/// `Climate.ParameterList`: entries plus their search tree.
#[derive(Clone)]
pub struct ParameterList<T> {
    pub values: Vec<(ParameterPoint, T)>,
    tree: RTree,
}

impl<T: Copy> ParameterList<T> {
    pub fn new(values: Vec<(ParameterPoint, T)>) -> Self {
        Self::with_children_per_node(values, RTree::CHILDREN_PER_NODE)
    }

    pub fn with_children_per_node(values: Vec<(ParameterPoint, T)>, children_per_node: usize) -> Self {
        let points: Vec<ParameterPoint> = values.iter().map(|v| v.0).collect();
        let tree = RTree::new(&points, children_per_node);
        Self { values, tree }
    }

    /// `findValue` (R-tree search seeded by `last`).
    pub fn find_value(&self, target: &TargetPoint, last: &mut LastLeaf) -> T {
        self.values[self.tree.search(target, last)].1
    }

    /// `findValueBruteForce`: the first entry with the smallest fitness.
    pub fn find_value_brute_force(&self, target: &TargetPoint) -> T {
        let mut best = &self.values[0];
        let mut best_fitness = best.0.fitness(target);
        for v in &self.values[1..] {
            let f = v.0.fitness(target);
            if f < best_fitness {
                best_fitness = f;
                best = v;
            }
        }
        best.1
    }
}

// ------------------------------------------------------------------ Presets

static PACKED_PARAMETERS: &[u8] = include_bytes!("../../data/biome_parameters.bin");

/// The built-in `multi_noise_biome_source_parameter_list` presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Preset {
    Overworld,
    Nether,
}

impl Preset {
    pub fn name(self) -> &'static str {
        match self {
            Preset::Overworld => "overworld",
            Preset::Nether => "nether",
        }
    }

    pub fn from_name(name: &str) -> Option<Preset> {
        match name.strip_prefix("minecraft:").unwrap_or(name) {
            "overworld" => Some(Preset::Overworld),
            "nether" => Some(Preset::Nether),
            _ => None,
        }
    }

    /// The noise settings this preset is used with by the vanilla dimension.
    pub fn noise_settings(self) -> &'static str {
        self.name()
    }

    /// The preset's parameter list (built once).
    pub fn parameters(self) -> &'static ParameterList<BiomeId> {
        static LISTS: OnceLock<Vec<(String, ParameterList<BiomeId>)>> = OnceLock::new();
        let lists = LISTS.get_or_init(|| {
            unpack_parameters()
                .into_iter()
                .map(|(name, values)| (name, ParameterList::new(values)))
                .collect()
        });
        &lists
            .iter()
            .find(|(n, _)| n == self.name())
            .unwrap_or_else(|| panic!("biome_parameters.bin lacks preset {}", self.name()))
            .1
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> &[u8] {
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        a
    }
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take(2).try_into().unwrap())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn i32(&mut self) -> i32 {
        i32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn str(&mut self) -> String {
        let n = self.u8() as usize;
        String::from_utf8(self.take(n).to_vec()).expect("utf-8 name")
    }
}

fn unpack_parameters() -> Vec<(String, Vec<(ParameterPoint, BiomeId)>)> {
    let mut raw = Vec::new();
    flate2::read::DeflateDecoder::new(PACKED_PARAMETERS)
        .read_to_end(&mut raw)
        .expect("biome_parameters.bin is valid deflate");
    let mut r = Reader(&raw);
    assert_eq!(r.take(6), b"MCSBP1", "biome_parameters.bin magic");
    let presets = r.u8();
    (0..presets)
        .map(|_| {
            let name = r.str();
            let biomes: Vec<BiomeId> = (0..r.u16()).map(|_| require_biome(&r.str())).collect();
            let count = r.u32();
            let values = (0..count)
                .map(|_| {
                    let biome = biomes[r.u16() as usize];
                    let mut p = [Parameter { min: 0, max: 0 }; 6];
                    for q in &mut p {
                        q.min = r.i32() as i64;
                        q.max = r.i32() as i64;
                    }
                    let point = ParameterPoint {
                        temperature: p[0],
                        humidity: p[1],
                        continentalness: p[2],
                        erosion: p[3],
                        depth: p[4],
                        weirdness: p[5],
                        offset: r.i32() as i64,
                    };
                    (point, biome)
                })
                .collect();
            (name, values)
        })
        .collect()
}

// ---------------------------------------------------------- Climate sampler

/// `Climate.Sampler`: the six climate functions of a noise router.
#[derive(Clone)]
pub struct ClimateSampler {
    pub temperature: SamplerRef,
    pub humidity: SamplerRef,
    pub continentalness: SamplerRef,
    pub erosion: SamplerRef,
    pub depth: SamplerRef,
    pub weirdness: SamplerRef,
}

/// A `noise` function over `nether/temperature` or `nether/vegetation`: vanilla seeds these
/// two with a legacy random of `seed` / `seed + 1` (`createForLegacyNetherBiome`).
///
/// The density engine special-cases the pre-26.3 ids (`temperature_nether`, ...), so the
/// climate sampler builds these itself.
struct LegacyNetherNoise {
    stack: NoiseStack,
    xz_scale: f64,
    y_scale: f64,
}

impl LegacyNetherNoise {
    fn for_function(state: &RandomState, f: &Value) -> Option<LegacyNetherNoise> {
        if f.get("type")?.as_str()? != "minecraft:noise" {
            return None;
        }
        let id = f.get("noise")?.as_str()?;
        let offset = match id.strip_prefix("minecraft:").unwrap_or(id) {
            "nether/temperature" => 0,
            "nether/vegetation" => 1,
            _ => return None,
        };
        let params = state.noise_params(id);
        let mut random = LegacyRandom::new(state.seed.wrapping_add(offset));
        Some(LegacyNetherNoise {
            stack: NormalNoise::new(&params).create_legacy_nether(&params, &mut random),
            xz_scale: f.get("xz_scale")?.as_f64()?,
            y_scale: f.get("y_scale")?.as_f64()?,
        })
    }
}

impl Sampler for LegacyNetherNoise {
    fn sample_volume(&self, _: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        let mut i = 0;
        for z in 0..vol.size[2] {
            let bz = vol.block(2, z);
            for x in 0..vol.size[0] {
                let bx = vol.block(0, x);
                for y in 0..vol.size[1] {
                    out[i] = self
                        .stack
                        .get_volume(bx, vol.block(1, y), bz, self.xz_scale, self.y_scale, 1.0);
                    i += 1;
                }
            }
        }
    }

    fn sample_value(&self, _: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        self.stack.get(
            x as f64 * self.xz_scale,
            y as f64 * self.y_scale,
            z as f64 * self.xz_scale,
        )
    }
}

impl ClimateSampler {
    /// Compiles the climate functions of `noise_router` (a noise settings' `noise_router`).
    pub fn new(compiler: &mut Compiler, noise_router: &Value) -> Self {
        let state = compiler.state;
        let mut get = |k: &str| -> SamplerRef {
            let f = &noise_router[k];
            match LegacyNetherNoise::for_function(state, f) {
                Some(n) => Arc::new(n),
                None => compiler.sampler(&Df::parse(f)),
            }
        };
        Self {
            temperature: get("temperature"),
            humidity: get("vegetation"),
            continentalness: get("continents"),
            erosion: get("erosion"),
            depth: get("depth"),
            weirdness: get("ridges"),
        }
    }

    /// Compiles the climate functions of the named noise settings (`overworld`, ...).
    pub fn for_noise_settings(compiler: &mut Compiler, noise_settings: &str) -> Self {
        let data = compiler.state.data;
        Self::new(compiler, &data.require("noise_settings", noise_settings)["noise_router"])
    }

    /// `Climate.Sampler.sample`: samples at the quart's minimum block corner.
    pub fn sample(&self, ctx: &mut SamplerContext, qx: i32, qy: i32, qz: i32) -> TargetPoint {
        let (x, y, z) = (qx << 2, qy << 2, qz << 2);
        TargetPoint::from_values(
            self.temperature.sample_value(ctx, x, y, z),
            self.humidity.sample_value(ctx, x, y, z),
            self.continentalness.sample_value(ctx, x, y, z),
            self.erosion.sample_value(ctx, x, y, z),
            self.depth.sample_value(ctx, x, y, z),
            self.weirdness.sample_value(ctx, x, y, z),
        )
    }

    /// Samples a quart-aligned box at once (as `createResolverForChunk`), in
    /// [`Volume::index`] order (`y + (x + z * size_x) * size_y`).
    pub fn sample_box(
        &self,
        ctx: &mut SamplerContext,
        min_quart: [i32; 3],
        size: [i32; 3],
        out: &mut Vec<TargetPoint>,
    ) {
        let vol = Volume {
            size,
            min: [min_quart[0] << 2, min_quart[1] << 2, min_quart[2] << 2],
            step: [4, 4, 4],
        };
        let n = vol.len();
        let mut bufs = vec![0.0f32; n * 6];
        let samplers = [
            &self.temperature,
            &self.humidity,
            &self.continentalness,
            &self.erosion,
            &self.depth,
            &self.weirdness,
        ];
        for (s, buf) in samplers.iter().zip(bufs.chunks_mut(n)) {
            s.sample_volume(ctx, &vol, buf);
        }
        out.clear();
        out.extend((0..n).map(|i| {
            TargetPoint::from_values(
                bufs[i],
                bufs[n + i],
                bufs[2 * n + i],
                bufs[3 * n + i],
                bufs[4 * n + i],
                bufs[5 * n + i],
            )
        }));
    }
}

/// Mutable per-caller state for biome lookups: density caches plus the R-tree's last leaf.
pub struct BiomeContext {
    pub sampler: SamplerContext,
    pub last_leaf: LastLeaf,
    targets: Vec<TargetPoint>,
}

impl Default for BiomeContext {
    fn default() -> Self {
        Self::new()
    }
}

impl BiomeContext {
    /// A context with density caches enabled (as `createCachingResolver` / chunk filling).
    pub fn new() -> Self {
        Self::with_sampler(SamplerContext::new(true))
    }

    pub fn with_sampler(sampler: SamplerContext) -> Self {
        Self {
            sampler,
            last_leaf: LastLeaf::default(),
            targets: Vec::new(),
        }
    }
}

// ------------------------------------------------------------ Biome sources

/// `MultiNoiseBiomeSource` with a preset parameter list.
#[derive(Clone)]
pub struct MultiNoiseBiome {
    pub climate: ClimateSampler,
    pub parameters: &'static ParameterList<BiomeId>,
}

impl MultiNoiseBiome {
    /// The preset with the climate of its vanilla noise settings (`overworld` / `nether`).
    pub fn new(state: &RandomState, compiler: &mut Compiler, preset: Preset) -> Self {
        let router = &state.data.require("noise_settings", preset.noise_settings())["noise_router"];
        Self::with_router(compiler, preset, router)
    }

    /// The preset with the climate functions of another noise router (large biomes, ...).
    pub fn with_router(compiler: &mut Compiler, preset: Preset, noise_router: &Value) -> Self {
        Self {
            climate: ClimateSampler::new(compiler, noise_router),
            parameters: preset.parameters(),
        }
    }

    /// `getNoiseBiome(target)`.
    pub fn biome_for(&self, target: &TargetPoint, last: &mut LastLeaf) -> BiomeId {
        self.parameters.find_value(target, last)
    }

    /// The biome of a quart cell (`createResolver(..).getNoiseBiome(qx, qy, qz)`).
    pub fn biome_at_quart(&self, ctx: &mut BiomeContext, qx: i32, qy: i32, qz: i32) -> BiomeId {
        let t = self.climate.sample(&mut ctx.sampler, qx, qy, qz);
        self.parameters.find_value(&t, &mut ctx.last_leaf)
    }

    /// The biomes of one chunk column of quart cells, as `ChunkGenerator.createBiomes`:
    /// the climate is sampled as one volume and cells are looked up in the vanilla fill
    /// order (section by section, then x, y, z). The result is indexed
    /// `(qy * 4 + qz) * 4 + qx` with `qy` counted from `min_y >> 2` (per section, this is the
    /// biome palette container order).
    pub fn fill_chunk(
        &self,
        ctx: &mut BiomeContext,
        chunk_x: i32,
        chunk_z: i32,
        min_y: i32,
        height: i32,
    ) -> Vec<BiomeId> {
        let (qx0, qy0, qz0) = (chunk_x << 2, min_y >> 2, chunk_z << 2);
        let qh = height >> 2;
        let mut targets = std::mem::take(&mut ctx.targets);
        self.climate
            .sample_box(&mut ctx.sampler, [qx0, qy0, qz0], [4, qh, 4], &mut targets);
        let mut out = vec![0 as BiomeId; (16 * qh) as usize];
        for sy in (0..qh).step_by(4) {
            for x in 0..4 {
                for y in sy..(sy + 4).min(qh) {
                    for z in 0..4 {
                        let t = &targets[(y + (x + z * 4) * qh) as usize];
                        out[((y * 4 + z) * 4 + x) as usize] =
                            self.parameters.find_value(t, &mut ctx.last_leaf);
                    }
                }
            }
        }
        ctx.targets = targets;
        out
    }
}

/// The `end/islands` density function (the `end` router's erosion): the main island
/// `(clamp(100 - |(x, 0, z)|, -100, 80) - 8) / 128` (sliced at `y = 0`) or the outer
/// islands, whichever is higher.
///
/// Evaluated here because the density engine has no `distance_to_point`; the outer islands
/// come from the engine's `end_outer_islands`.
struct EndIslands {
    outer: SamplerRef,
}

impl Sampler for EndIslands {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        let mut i = 0;
        for z in 0..vol.size[2] {
            let bz = vol.block(2, z);
            for x in 0..vol.size[0] {
                let bx = vol.block(0, x);
                for y in 0..vol.size[1] {
                    out[i] = self.sample_value(ctx, bx, vol.block(1, y), bz);
                    i += 1;
                }
            }
        }
    }

    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, _y: i32, z: i32) -> f32 {
        // `DistanceMetric.EUCLIDEAN.compute(px - x, py - y, pz - z)` with the point at the
        // origin and `y` sliced to 0: `Mth.sqrt` of a float sum of squares.
        let (dx, dy, dz) = (0i32.wrapping_sub(x) as f32, 0.0f32, 0i32.wrapping_sub(z) as f32);
        let distance = ((dx * dx + dy * dy + dz * dz) as f64).sqrt() as f32;
        let v = 100.0f32 - distance;
        let clamped = if v < -100.0 { -100.0 } else { v.min(80.0) };
        let main = (clamped - 8.0) * 0.0078125;
        let outer = self.outer.sample_value(ctx, x, 0, z);
        // `Math.max(float, float)` (no NaN can occur here).
        if main >= outer { main } else { outer }
    }
}

/// `TheEndBiomeSource`: the main island inside 64 chunks, else picked from the end islands
/// height at the chunk centre.
#[derive(Clone)]
pub struct EndBiome {
    pub erosion: SamplerRef,
    pub the_end: BiomeId,
    pub highlands: BiomeId,
    pub midlands: BiomeId,
    pub small_islands: BiomeId,
    pub barrens: BiomeId,
}

impl EndBiome {
    /// The vanilla End: the `end` noise settings' erosion is `end/islands`.
    pub fn new(compiler: &mut Compiler) -> Self {
        let outer = compiler.sampler(&Df::parse(&serde_json::json!({
            "type": "minecraft:end_outer_islands"
        })));
        Self::with_erosion(Arc::new(EndIslands { outer }))
    }

    /// An End source over another erosion function.
    pub fn with_erosion(erosion: SamplerRef) -> Self {
        Self {
            erosion,
            the_end: require_biome("minecraft:the_end"),
            highlands: require_biome("minecraft:end_highlands"),
            midlands: require_biome("minecraft:end_midlands"),
            small_islands: require_biome("minecraft:small_end_islands"),
            barrens: require_biome("minecraft:end_barrens"),
        }
    }

    pub fn biome_at_quart(&self, ctx: &mut BiomeContext, qx: i32, qy: i32, qz: i32) -> BiomeId {
        let (bx, by, bz) = (qx << 2, qy << 2, qz << 2);
        let (cx, cz) = ((bx >> 4) as i64, (bz >> 4) as i64);
        if cx * cx + cz * cz <= 4096 {
            return self.the_end;
        }
        let wx = ((bx >> 4) * 2 + 1) * 8;
        let wz = ((bz >> 4) * 2 + 1) * 8;
        let h = self.erosion.sample_value(&mut ctx.sampler, wx, by, wz) as f64;
        if h > 0.25 {
            self.highlands
        } else if h >= -0.0625 {
            self.midlands
        } else if h < -0.21875 {
            self.small_islands
        } else {
            self.barrens
        }
    }
}

/// Any vanilla biome source.
#[derive(Clone)]
pub enum BiomeSource {
    MultiNoise(MultiNoiseBiome),
    End(EndBiome),
    Fixed(BiomeId),
}

impl BiomeSource {
    /// The source of a vanilla dimension: `overworld`, `the_nether` or `the_end`.
    pub fn for_dimension(state: &RandomState, compiler: &mut Compiler, dimension: &str) -> Self {
        match dimension.strip_prefix("minecraft:").unwrap_or(dimension) {
            "overworld" => BiomeSource::MultiNoise(MultiNoiseBiome::new(state, compiler, Preset::Overworld)),
            "the_nether" | "nether" => BiomeSource::MultiNoise(MultiNoiseBiome::new(state, compiler, Preset::Nether)),
            "the_end" | "end" => BiomeSource::End(EndBiome::new(compiler)),
            other => panic!("unknown dimension {other}"),
        }
    }

    pub fn biome_at_quart(&self, ctx: &mut BiomeContext, qx: i32, qy: i32, qz: i32) -> BiomeId {
        match self {
            BiomeSource::MultiNoise(m) => m.biome_at_quart(ctx, qx, qy, qz),
            BiomeSource::End(e) => e.biome_at_quart(ctx, qx, qy, qz),
            BiomeSource::Fixed(b) => *b,
        }
    }

    /// One chunk column of quart cells (see [`MultiNoiseBiome::fill_chunk`] for the layout).
    pub fn fill_chunk(
        &self,
        ctx: &mut BiomeContext,
        chunk_x: i32,
        chunk_z: i32,
        min_y: i32,
        height: i32,
    ) -> Vec<BiomeId> {
        if let BiomeSource::MultiNoise(m) = self {
            return m.fill_chunk(ctx, chunk_x, chunk_z, min_y, height);
        }
        let (qx0, qy0, qz0) = (chunk_x << 2, min_y >> 2, chunk_z << 2);
        let qh = height >> 2;
        let mut out = vec![0 as BiomeId; (16 * qh) as usize];
        for sy in (0..qh).step_by(4) {
            for x in 0..4 {
                for y in sy..(sy + 4).min(qh) {
                    for z in 0..4 {
                        out[((y * 4 + z) * 4 + x) as usize] =
                            self.biome_at_quart(ctx, qx0 + x, qy0 + y, qz0 + z);
                    }
                }
            }
        }
        out
    }
}

/// Convenience: a shareable biome source plus its compiled state.
pub type SharedBiomeSource = Arc<BiomeSource>;

// ------------------------------------------------------------- BiomeManager

/// `BiomeManager.obfuscateSeed`: the first 8 bytes (little endian) of the SHA-256 of the
/// seed's little-endian bytes.
pub fn obfuscate_seed(seed: i64) -> i64 {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(seed.to_le_bytes());
    i64::from_le_bytes(digest[..8].try_into().unwrap())
}

/// `LinearCongruentialGenerator.next`.
#[inline]
fn lcg_next(rval: i64, c: i64) -> i64 {
    rval.wrapping_mul(
        rval.wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407),
    )
    .wrapping_add(c)
}

#[inline]
fn fiddle(rval: i64) -> f64 {
    let uniform = (rval >> 24).rem_euclid(1024) as f64 / 1024.0;
    (uniform - 0.5) * 0.9
}

fn fiddled_distance(seed: i64, x: i32, y: i32, z: i32, dx: f64, dy: f64, dz: f64) -> f64 {
    let (x, y, z) = (x as i64, y as i64, z as i64);
    let mut r = seed;
    for c in [x, y, z, x, y, z] {
        r = lcg_next(r, c);
    }
    let fx = fiddle(r);
    r = lcg_next(r, seed);
    let fy = fiddle(r);
    r = lcg_next(r, seed);
    let fz = fiddle(r);
    let sq = |v: f64| v * v;
    sq(dz + fz) + sq(dy + fy) + sq(dx + fx)
}

/// `BiomeManager`: block-resolution biome access over quart-resolution noise biomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BiomeManager {
    pub zoom_seed: i64,
}

impl BiomeManager {
    /// `zoom_seed` is the obfuscated seed ([`obfuscate_seed`], also sent to clients).
    pub fn new(zoom_seed: i64) -> Self {
        Self { zoom_seed }
    }

    pub fn from_world_seed(seed: i64) -> Self {
        Self::new(obfuscate_seed(seed))
    }

    /// The quart cell whose biome `getBiome(x, y, z)` returns.
    pub fn zoomed_quart(&self, x: i32, y: i32, z: i32) -> (i32, i32, i32) {
        let (ax, ay, az) = (x - 2, y - 2, z - 2);
        let (px, py, pz) = (ax >> 2, ay >> 2, az >> 2);
        let fx = (ax & 3) as f64 / 4.0;
        let fy = (ay & 3) as f64 / 4.0;
        let fz = (az & 3) as f64 / 4.0;
        let mut min_i = 0;
        let mut min_d = f64::INFINITY;
        for i in 0..8 {
            let (xe, ye, ze) = (i & 4 == 0, i & 2 == 0, i & 1 == 0);
            let d = fiddled_distance(
                self.zoom_seed,
                if xe { px } else { px + 1 },
                if ye { py } else { py + 1 },
                if ze { pz } else { pz + 1 },
                if xe { fx } else { fx - 1.0 },
                if ye { fy } else { fy - 1.0 },
                if ze { fz } else { fz - 1.0 },
            );
            if min_d > d {
                min_i = i;
                min_d = d;
            }
        }
        (
            if min_i & 4 == 0 { px } else { px + 1 },
            if min_i & 2 == 0 { py } else { py + 1 },
            if min_i & 1 == 0 { pz } else { pz + 1 },
        )
    }

    /// `getBiome(x, y, z)`; `noise_biome` resolves quart cells.
    pub fn get_biome<T>(&self, x: i32, y: i32, z: i32, noise_biome: impl FnOnce(i32, i32, i32) -> T) -> T {
        let (qx, qy, qz) = self.zoomed_quart(x, y, z);
        noise_biome(qx, qy, qz)
    }
}

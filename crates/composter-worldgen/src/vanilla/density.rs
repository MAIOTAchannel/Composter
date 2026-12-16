//! Data driven density function interpreter following Java Edition 26.3's
//! `densityfunction` package: JSON -> [`Df`] tree -> optimisation (reference inlining,
//! cache deduplication, axis slicing) -> [`Sampler`] objects that evaluate whole
//! [`Volume`]s (or single points) in `f32`.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::data::WorldgenData;
use super::noise::{NoiseStack, lerp as flerp, lerp3};
use super::random::{AnyFactory, AnyRandom, LegacyRandom};

pub const AXIS_X: u8 = 1;
pub const AXIS_Y: u8 = 2;
pub const AXIS_Z: u8 = 4;

// ----------------------------------------------------------------- Volume

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Volume {
    pub size: [i32; 3],
    pub min: [i32; 3],
    pub step: [i32; 3],
}

impl Volume {
    pub fn new(size: [i32; 3], min: [i32; 3]) -> Self {
        Self {
            size,
            min,
            step: [1, 1, 1],
        }
    }
    #[inline]
    pub fn index(&self, x: i32, y: i32, z: i32) -> usize {
        (y + (x + z * self.size[0]) * self.size[1]) as usize
    }
    #[inline]
    pub fn block(&self, axis: usize, i: i32) -> i32 {
        self.min[axis] + i * self.step[axis]
    }
    pub fn max_block(&self, axis: usize) -> i32 {
        self.min[axis] + self.size[axis] * self.step[axis] - 1
    }
    pub fn len(&self) -> usize {
        (self.size[0] * self.size[1] * self.size[2]) as usize
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn index_of_block(&self, bx: i32, by: i32, bz: i32) -> Option<usize> {
        let r = [bx - self.min[0], by - self.min[1], bz - self.min[2]];
        let mut idx = [0i32; 3];
        for a in 0..3 {
            if r[a] < 0 || r[a] >= self.size[a] * self.step[a] || r[a].rem_euclid(self.step[a]) != 0
            {
                return None;
            }
            idx[a] = r[a].div_euclid(self.step[a]);
        }
        Some(self.index(idx[0], idx[1], idx[2]))
    }
}

// ----------------------------------------------------------------- Context

struct CacheCell {
    volume: Option<Volume>,
    buffer: Vec<f32>,
    key: Option<(i32, i32, i32)>,
    value: f32,
}

/// Provider of the `beardifier` density (structure terrain adaptation).
pub trait BeardifierSource: Send + Sync {
    fn density(&self, x: i32, y: i32, z: i32) -> f32;
}

pub struct SamplerContext {
    caches: bool,
    cells: Vec<CacheCell>,
    pub beardifier: Option<Arc<dyn BeardifierSource>>,
}

impl SamplerContext {
    pub fn new(caches: bool) -> Self {
        Self {
            caches,
            cells: Vec::new(),
            beardifier: None,
        }
    }

    fn cell(&mut self, id: usize) -> Option<&mut CacheCell> {
        if !self.caches {
            return None;
        }
        while self.cells.len() <= id {
            self.cells.push(CacheCell {
                volume: None,
                buffer: Vec::new(),
                key: None,
                value: f32::NAN,
            });
        }
        Some(&mut self.cells[id])
    }
}

pub trait Sampler: Send + Sync {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]);
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32;
}

pub type SamplerRef = Arc<dyn Sampler>;

fn sample_volume_naive(s: &dyn Sampler, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
    let mut i = 0;
    for z in 0..vol.size[2] {
        let bz = vol.block(2, z);
        for x in 0..vol.size[0] {
            let bx = vol.block(0, x);
            for y in 0..vol.size[1] {
                out[i] = s.sample_value(ctx, bx, vol.block(1, y), bz);
                i += 1;
            }
        }
    }
}

// --------------------------------------------------------------------- AST

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Un {
    Abs,
    Square,
    Cube,
    Sqrt,
    HalfNegative,
    QuarterNegative,
    Reciprocal,
    Negate,
    Squeeze,
    Log,
    Sign,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Min,
    Max,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Round {
    Floor,
    Round,
    Ceil,
    Truncate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tiling {
    Clamp,
    Repeat,
    Mirrored,
}

#[derive(Clone, Debug)]
pub enum Sp {
    Const(f32),
    Multi {
        coord: Box<Df>,
        locations: Vec<f32>,
        values: Vec<Sp>,
        derivatives: Vec<f32>,
    },
}

#[derive(Clone)]
pub struct Prepared(pub usize, pub u8, pub SamplerRef);
impl fmt::Debug for Prepared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Prepared({})", self.0)
    }
}

#[derive(Clone, Debug)]
pub enum Df {
    Const(f32),
    Ref(String),
    Noise {
        noise: String,
        xz: f64,
        y: f64,
        shift: Box<[Df; 3]>,
    },
    ShiftA(String),
    ShiftB(String),
    Shift(String),
    Unary(Un, Box<Df>),
    Round(Round, Box<Df>, Box<Df>),
    Binary(Bin, Box<Df>, Box<Df>),
    Pow(Box<Df>, Box<Df>),
    Spline(Sp),
    Lerp(Box<Df>, Box<Df>, Box<Df>),
    Clamp(Box<Df>, f32, f32),
    RangeChoice(Box<Df>, f32, f32, Box<Df>, Box<Df>),
    IntervalSelect(Box<Df>, Vec<f32>, Vec<Df>),
    Cache(Box<Df>),
    BlendDensity(Box<Df>),
    Interpolated(Box<Df>, i32, i32),
    Slice(u8, i32, Box<Df>),
    FindTopSurface {
        density: Box<Df>,
        upper: Box<Df>,
        lower: i32,
        cell: i32,
    },
    OldBlendedNoise {
        xz_scale: f64,
        y_scale: f64,
        xz_factor: f64,
        y_factor: f64,
        smear: f64,
    },
    Gradient {
        axis: u8,
        tiling: Tiling,
        from: i32,
        to: i32,
        from_value: f32,
        to_value: f32,
    },
    EndIslands,
    DistanceToPoint {
        point: [i32; 3],
        /// 0 euclidean, 1 euclidean squared, 2 manhattan, 3 chebyshev.
        metric: u8,
    },
    BlendAlpha,
    BlendOffset,
    Beardifier,
    Prepared(Prepared),
}

fn num_f32(v: &Value, what: &str) -> f32 {
    v.as_f64()
        .unwrap_or_else(|| panic!("{what}: expected number, got {v}")) as f32
}

fn field<'a>(o: &'a Value, k: &str) -> &'a Value {
    o.get(k)
        .unwrap_or_else(|| panic!("missing field {k} in {o}"))
}

fn axis_of(s: &str) -> u8 {
    match s {
        "x" => AXIS_X,
        "y" => AXIS_Y,
        "z" => AXIS_Z,
        other => panic!("bad axis {other}"),
    }
}

impl Sp {
    pub fn parse(v: &Value) -> Sp {
        if let Some(n) = v.as_f64() {
            return Sp::Const(n as f32);
        }
        let coord = Box::new(Df::parse(field(v, "coordinate")));
        let points = field(v, "points").as_array().expect("spline points");
        let mut locations = Vec::new();
        let mut values = Vec::new();
        let mut derivatives = Vec::new();
        for p in points {
            locations.push(num_f32(field(p, "location"), "location"));
            derivatives.push(num_f32(field(p, "derivative"), "derivative"));
            values.push(Sp::parse(field(p, "value")));
        }
        Sp::Multi {
            coord,
            locations,
            values,
            derivatives,
        }
    }

    fn map_children(self, f: &mut dyn FnMut(Df) -> Df) -> Sp {
        match self {
            Sp::Const(_) => self,
            Sp::Multi {
                coord,
                locations,
                values,
                derivatives,
            } => Sp::Multi {
                coord: Box::new(f(*coord)),
                locations,
                values: values.into_iter().map(|v| v.map_children(f)).collect(),
                derivatives,
            },
        }
    }

    fn axes(&self) -> u8 {
        match self {
            Sp::Const(_) => 0,
            Sp::Multi { coord, values, .. } => {
                coord.axes() | values.iter().fold(0, |a, v| a | v.axes())
            }
        }
    }
}

impl Df {
    pub fn zero() -> Df {
        Df::Const(0.0)
    }

    pub fn is_zero(&self) -> bool {
        matches!(self, Df::Const(c) if *c == 0.0 && !c.is_sign_negative())
    }

    pub fn parse(v: &Value) -> Df {
        match v {
            Value::Number(n) => Df::Const(n.as_f64().unwrap() as f32),
            Value::String(s) => Df::Ref(s.clone()),
            Value::Object(_) => Df::parse_obj(v),
            other => panic!("bad density function {other}"),
        }
    }

    fn parse_obj(v: &Value) -> Df {
        let ty = field(v, "type").as_str().expect("type");
        let ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
        let sub = |k: &str| Box::new(Df::parse(field(v, k)));
        let f32f = |k: &str| num_f32(field(v, k), k);
        let f64f = |k: &str| field(v, k).as_f64().unwrap();
        let strf = |k: &str| field(v, k).as_str().unwrap().to_string();
        let int = |k: &str| field(v, k).as_i64().unwrap() as i32;
        match ty {
            "constant" => Df::Const(f32f("argument")),
            "blend_alpha" => Df::BlendAlpha,
            "blend_offset" => Df::BlendOffset,
            "beardifier" => Df::Beardifier,
            "noise" => {
                let opt = |k: &str| v.get(k).map(Df::parse).unwrap_or_else(Df::zero);
                Df::Noise {
                    noise: strf("noise"),
                    xz: f64f("xz_scale"),
                    y: f64f("y_scale"),
                    shift: Box::new([opt("shift_x"), opt("shift_y"), opt("shift_z")]),
                }
            }
            "shift_a" => Df::ShiftA(strf("noise")),
            "shift_b" => Df::ShiftB(strf("noise")),
            "shift" => Df::Shift(strf("noise")),
            "end_outer_islands" => Df::EndIslands,
            "abs" => Df::Unary(Un::Abs, sub("input")),
            "square" => Df::Unary(Un::Square, sub("input")),
            "cube" => Df::Unary(Un::Cube, sub("input")),
            "sqrt" => Df::Unary(Un::Sqrt, sub("input")),
            "half_negative" => Df::Unary(Un::HalfNegative, sub("input")),
            "quarter_negative" => Df::Unary(Un::QuarterNegative, sub("input")),
            "reciprocal" => Df::Unary(Un::Reciprocal, sub("input")),
            "negate" => Df::Unary(Un::Negate, sub("input")),
            "squeeze" => Df::Unary(Un::Squeeze, sub("input")),
            "log" => Df::Unary(Un::Log, sub("input")),
            "sign" => Df::Unary(Un::Sign, sub("input")),
            "floor" | "round" | "ceil" | "truncate" => {
                let rt = match ty {
                    "floor" => Round::Floor,
                    "round" => Round::Round,
                    "ceil" => Round::Ceil,
                    _ => Round::Truncate,
                };
                let multiple = v
                    .get("multiple")
                    .map(Df::parse)
                    .unwrap_or(Df::Const(1.0));
                Df::Round(rt, sub("input"), Box::new(multiple))
            }
            "add" => Df::Binary(Bin::Add, sub("left"), sub("right")),
            "sub" => Df::Binary(Bin::Sub, sub("left"), sub("right")),
            "mul" => Df::Binary(Bin::Mul, sub("left"), sub("right")),
            "div" => Df::Binary(Bin::Div, sub("left"), sub("right")),
            "min" => Df::Binary(Bin::Min, sub("left"), sub("right")),
            "max" => Df::Binary(Bin::Max, sub("left"), sub("right")),
            "pow" => Df::Pow(sub("base"), sub("exponent")),
            "spline" => Df::Spline(Sp::parse(field(v, "spline"))),
            "lerp" => Df::Lerp(sub("alpha"), sub("first"), sub("second")),
            "clamp" => Df::Clamp(sub("input"), f32f("min"), f32f("max")),
            "range_choice" => Df::RangeChoice(
                sub("input"),
                f32f("min_inclusive"),
                f32f("max_exclusive"),
                sub("when_in_range"),
                sub("when_out_of_range"),
            ),
            "interval_select" => {
                let thresholds = field(v, "thresholds")
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| num_f32(t, "threshold"))
                    .collect();
                let functions = field(v, "functions")
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(Df::parse)
                    .collect();
                Df::IntervalSelect(sub("input"), thresholds, functions)
            }
            "cache" => Df::Cache(sub("input")),
            "blend_density" => Df::BlendDensity(sub("input")),
            "interpolated" => Df::Interpolated(sub("input"), int("cell_size_xz"), int("cell_size_y")),
            "slice" => Df::Slice(
                axis_of(field(v, "axis").as_str().unwrap()),
                int("coordinate"),
                sub("input"),
            ),
            "find_top_surface" => Df::FindTopSurface {
                density: sub("density"),
                upper: sub("upper_bound"),
                lower: int("lower_bound"),
                cell: int("cell_height"),
            },
            "old_blended_noise" => Df::OldBlendedNoise {
                xz_scale: f64f("xz_scale"),
                y_scale: f64f("y_scale"),
                xz_factor: f64f("xz_factor"),
                y_factor: f64f("y_factor"),
                smear: f64f("smear_scale_multiplier"),
            },
            "gradient" => Df::Gradient {
                axis: axis_of(field(v, "axis").as_str().unwrap()),
                tiling: match v.get("tiling").and_then(Value::as_str) {
                    None | Some("clamp_to_edge") => Tiling::Clamp,
                    Some("repeat") => Tiling::Repeat,
                    Some("mirrored_repeat") => Tiling::Mirrored,
                    Some(o) => panic!("bad tiling {o}"),
                },
                from: int("from_coordinate"),
                to: int("to_coordinate"),
                from_value: f32f("from_value"),
                to_value: f32f("to_value"),
            },
            "distance_to_point" => {
                let p = field(v, "point").as_array().expect("point");
                Df::DistanceToPoint {
                    point: [
                        p[0].as_i64().unwrap() as i32,
                        p[1].as_i64().unwrap() as i32,
                        p[2].as_i64().unwrap() as i32,
                    ],
                    metric: match field(v, "metric").as_str().unwrap() {
                        "euclidean" => 0,
                        "euclidean_squared" => 1,
                        "manhattan" => 2,
                        "chebyshev" => 3,
                        o => panic!("bad metric {o}"),
                    },
                }
            }
            other => panic!("unsupported density function type {other}"),
        }
    }

    /// `domainAxes()`. References must already be inlined.
    pub fn axes(&self) -> u8 {
        match self {
            Df::Const(_) => 0,
            Df::Ref(r) => panic!("axes of unresolved reference {r}"),
            Df::Noise { xz, y, shift, .. } => {
                let mut a = 7u8;
                if *y == 0.0 {
                    a &= !AXIS_Y;
                }
                if *xz == 0.0 {
                    a &= !(AXIS_X | AXIS_Z);
                }
                a | shift[0].axes() | shift[1].axes() | shift[2].axes()
            }
            Df::ShiftA(_) | Df::ShiftB(_) => 5,
            Df::Shift(_) => 7,
            Df::Unary(_, i) | Df::Clamp(i, _, _) | Df::Cache(i) | Df::BlendDensity(i) => i.axes(),
            Df::Interpolated(i, _, _) => i.axes(),
            Df::Round(_, a, b) | Df::Binary(_, a, b) | Df::Pow(a, b) => a.axes() | b.axes(),
            Df::Spline(s) => s.axes(),
            Df::Lerp(a, b, c) => a.axes() | b.axes() | c.axes(),
            Df::RangeChoice(i, _, _, a, b) => i.axes() | a.axes() | b.axes(),
            Df::IntervalSelect(i, _, fs) => fs.iter().fold(i.axes(), |a, f| a | f.axes()),
            Df::Slice(axis, _, i) => i.axes() & !*axis,
            Df::FindTopSurface { density, upper, .. } => (density.axes() | upper.axes()) & !AXIS_Y,
            Df::OldBlendedNoise { .. } => 7,
            Df::Gradient { axis, .. } => *axis,
            Df::EndIslands => 5,
            Df::DistanceToPoint { .. } => 7,
            Df::BlendAlpha | Df::BlendOffset => 5,
            Df::Beardifier => 7,
            Df::Prepared(p) => p.1,
        }
    }

    /// `rewriteChildren`: applies `f` to every direct child function.
    pub fn map_children(self, f: &mut dyn FnMut(Df) -> Df) -> Df {
        let mut b = |x: Box<Df>| Box::new(f(*x));
        match self {
            Df::Noise {
                noise,
                xz,
                y,
                shift,
            } => {
                let [a, b2, c] = *shift;
                Df::Noise {
                    noise,
                    xz,
                    y,
                    shift: Box::new([f(a), f(b2), f(c)]),
                }
            }
            Df::Unary(t, i) => Df::Unary(t, b(i)),
            Df::Round(t, i, m) => {
                let i = b(i);
                Df::Round(t, i, b(m))
            }
            Df::Binary(t, l, r) => {
                let l = b(l);
                Df::Binary(t, l, b(r))
            }
            Df::Pow(l, r) => {
                let l = b(l);
                Df::Pow(l, b(r))
            }
            Df::Spline(s) => Df::Spline(s.map_children(f)),
            Df::Lerp(a, x, y) => {
                let a = b(a);
                let x = b(x);
                Df::Lerp(a, x, b(y))
            }
            Df::Clamp(i, lo, hi) => Df::Clamp(b(i), lo, hi),
            Df::RangeChoice(i, lo, hi, a, c) => {
                let i = b(i);
                let a = b(a);
                Df::RangeChoice(i, lo, hi, a, b(c))
            }
            Df::IntervalSelect(i, t, fs) => {
                let i = b(i);
                Df::IntervalSelect(i, t, fs.into_iter().map(&mut *f).collect())
            }
            Df::Cache(i) => Df::Cache(b(i)),
            Df::BlendDensity(i) => Df::BlendDensity(b(i)),
            Df::Interpolated(i, x, y) => Df::Interpolated(b(i), x, y),
            Df::Slice(a, c, i) => Df::Slice(a, c, b(i)),
            Df::FindTopSurface {
                density,
                upper,
                lower,
                cell,
            } => {
                let density = b(density);
                Df::FindTopSurface {
                    density,
                    upper: b(upper),
                    lower,
                    cell,
                }
            }
            other => other,
        }
    }
}

// ------------------------------------------------------------ Random state

/// Compile context: seeded noise instances (`RandomState`).
pub struct RandomState {
    pub seed: i64,
    pub legacy: bool,
    pub data: &'static WorldgenData,
    factory: AnyFactory,
    noises: Mutex<HashMap<String, Arc<NoiseStack>>>,
    positional: Mutex<HashMap<String, AnyFactory>>,
}

impl RandomState {
    pub fn new(seed: i64, legacy: bool) -> Self {
        let factory = AnyRandom::new(legacy, seed).fork_positional();
        Self {
            seed,
            legacy,
            data: WorldgenData::embedded(),
            factory,
            noises: Mutex::new(HashMap::new()),
            positional: Mutex::new(HashMap::new()),
        }
    }

    pub fn root_factory(&self) -> AnyFactory {
        self.factory
    }

    pub fn noise_params(&self, id: &str) -> super::noise::NoiseParams {
        use super::noise::{NoiseParams, Normalization};
        let v = self.data.require("noise", id);
        let normalize = match v.get("normalize") {
            None => Normalization::Enabled,
            Some(Value::Bool(true)) => Normalization::Enabled,
            Some(Value::Bool(false)) => Normalization::Disabled,
            Some(Value::String(s)) if s == "legacy" => Normalization::Legacy,
            Some(o) => panic!("bad normalize {o}"),
        };
        NoiseParams {
            base_amplitude: v.get("base_amplitude").and_then(Value::as_f64).unwrap_or(1.0),
            base_octave: field(v, "base_octave").as_i64().unwrap() as i32,
            octave_count: v.get("octave_count").and_then(Value::as_u64).unwrap_or(1) as usize,
            normalize,
            amplitude_modifiers: v
                .get("amplitude_modifiers")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(|x| x.as_f64().unwrap()).collect())
                .unwrap_or_default(),
        }
    }

    /// `createNoiseSampler`.
    pub fn noise(&self, id: &str) -> Arc<NoiseStack> {
        let id = if id.contains(':') {
            id.to_string()
        } else {
            format!("minecraft:{id}")
        };
        if let Some(n) = self.noises.lock().unwrap().get(&id) {
            return n.clone();
        }
        let params = self.noise_params(&id);
        let normal = super::noise::NormalNoise::new(&params);
        let stack = if id == "minecraft:temperature_nether" || id == "minecraft:vegetation_nether" {
            let off = if id == "minecraft:temperature_nether" { 0 } else { 1 };
            let mut r = LegacyRandom::new(self.seed.wrapping_add(off));
            normal.create_legacy_nether(&params, &mut r)
        } else {
            let mut r = self.factory.from_hash_of(&id);
            normal.create(&mut r)
        };
        let arc = Arc::new(stack);
        self.noises.lock().unwrap().insert(id, arc.clone());
        arc
    }

    /// `getOrCreateRandomFactory(name)`.
    pub fn random_factory(&self, name: &str) -> AnyFactory {
        let name = if name.contains(':') {
            name.to_string()
        } else {
            format!("minecraft:{name}")
        };
        let mut map = self.positional.lock().unwrap();
        *map.entry(name.clone()).or_insert_with(|| {
            let mut r = self.factory.from_hash_of(&name);
            r.fork_positional()
        })
    }

    /// `CompileContext.createRandom` for the blended terrain noise.
    pub fn create_random(&self, name: &str) -> AnyRandom {
        if self.legacy && name == "minecraft:terrain" {
            return AnyRandom::Legacy(LegacyRandom::new(self.seed));
        }
        self.factory.from_hash_of(name)
    }
}

// ---------------------------------------------------------------- Compiler

pub struct Compiler<'a> {
    pub state: &'a RandomState,
    samplers: Mutex<HashMap<String, SamplerRef>>,
    prepared: HashMap<String, Prepared>,
    next_cache_id: usize,
}

impl<'a> Compiler<'a> {
    pub fn new(state: &'a RandomState) -> Self {
        Self {
            state,
            samplers: Mutex::new(HashMap::new()),
            prepared: HashMap::new(),
            next_cache_id: 0,
        }
    }

    /// Optimises and compiles a function, memoised by its textual form.
    pub fn sampler(&mut self, f: &Df) -> SamplerRef {
        let key = format!("{f:?}");
        if let Some(s) = self.samplers.lock().unwrap().get(&key) {
            return s.clone();
        }
        let optimised = self.optimise(f.clone());
        let s = self.compile(&optimised);
        self.samplers.lock().unwrap().insert(key, s.clone());
        s
    }

    /// Resolves a reference or id to a density function.
    pub fn named(&self, id: &str) -> Df {
        Df::parse(self.state.data.require("density_function", id))
    }

    fn optimise(&mut self, f: Df) -> Df {
        let a = self.inline_and_cache(f);
        slice_rewrite(a, 7)
    }

    fn inline_and_cache(&mut self, f: Df) -> Df {
        let f = match f {
            Df::Ref(id) => self.named(&id),
            other => other,
        };
        // `INLINE_REFERENCE` is a single step in Java, but a named function may itself be a
        // plain reference; resolve chains.
        let f = match f {
            Df::Ref(id) => return self.inline_and_cache(Df::Ref(id)),
            other => other,
        };
        if let Df::Cache(input) = f {
            return Df::Prepared(self.reuse_or_prepare(*input));
        }
        f.map_children(&mut |c| self.inline_and_cache(c))
    }

    fn reuse_or_prepare(&mut self, input: Df) -> Prepared {
        let key = format!("{input:?}");
        if let Some(p) = self.prepared.get(&key) {
            return p.clone();
        }
        let id = self.next_cache_id;
        self.next_cache_id += 1;
        let optimised = self.optimise(input);
        let axes = optimised.axes();
        let inner = self.compile(&optimised);
        let p = Prepared(id, axes, Arc::new(CachingSampler { id, input: inner }));
        self.prepared.insert(key, p.clone());
        p
    }

    fn compile_all(&mut self, v: &[Df]) -> Vec<SamplerRef> {
        v.iter().map(|d| self.compile(d)).collect()
    }

    fn compile(&mut self, f: &Df) -> SamplerRef {
        match f {
            Df::Const(c) => Arc::new(ConstSampler(*c)),
            Df::Ref(r) => panic!("unresolved reference {r}"),
            Df::Prepared(p) => p.2.clone(),
            Df::Cache(_) => panic!("cache must be prepared first"),
            Df::Noise {
                noise,
                xz,
                y,
                shift,
            } => {
                let stack = self.state.noise(noise);
                if shift.iter().all(Df::is_zero) {
                    return Arc::new(NoiseSampler {
                        stack,
                        xz: *xz,
                        y: *y,
                        amp: 1.0,
                    });
                }
                let sx = self.compile(&shift[0]);
                let sz = self.compile(&shift[2]);
                let sy = if shift[1].is_zero() {
                    None
                } else {
                    Some(self.compile(&shift[1]))
                };
                Arc::new(ShiftedNoiseSampler {
                    sx,
                    sy,
                    sz,
                    stack,
                    xz: *xz,
                    y: *y,
                })
            }
            Df::ShiftA(n) => {
                let stack = self.state.noise(n);
                Arc::new(ConstMul(
                    Arc::new(NoiseSampler {
                        stack,
                        xz: 0.25,
                        y: 0.0,
                        amp: 1.0,
                    }),
                    4.0,
                ))
            }
            Df::Shift(n) => {
                let stack = self.state.noise(n);
                Arc::new(ConstMul(
                    Arc::new(NoiseSampler {
                        stack,
                        xz: 0.25,
                        y: 0.25,
                        amp: 1.0,
                    }),
                    4.0,
                ))
            }
            Df::ShiftB(n) => Arc::new(ShiftBSampler {
                stack: self.state.noise(n),
            }),
            Df::Unary(t, i) => Arc::new(UnarySampler {
                op: *t,
                input: self.compile(i),
            }),
            Df::Round(t, i, m) => Arc::new(RoundSampler {
                ty: *t,
                input: self.compile(i),
                multiple: self.compile(m),
            }),
            Df::Binary(t, l, r) => Arc::new(BinarySampler {
                op: *t,
                left: self.compile(l),
                right: self.compile(r),
            }),
            Df::Pow(b, e) => Arc::new(PowSampler {
                base: self.compile(b),
                exp: self.compile(e),
            }),
            Df::Spline(sp) => {
                let mut coords: Vec<(String, SamplerRef)> = Vec::new();
                let tree = self.compile_spline(sp, &mut coords);
                Arc::new(SplineSampler {
                    tree,
                    coords: coords.into_iter().map(|c| c.1).collect(),
                })
            }
            Df::Lerp(a, x, y) => Arc::new(LerpSampler {
                alpha: self.compile(a),
                first: self.compile(x),
                second: self.compile(y),
            }),
            Df::Clamp(i, lo, hi) => Arc::new(ClampSampler {
                input: self.compile(i),
                min: *lo,
                max: *hi,
            }),
            Df::RangeChoice(i, lo, hi, a, b) => Arc::new(RangeChoiceSampler {
                input: self.compile(i),
                min: *lo,
                max: *hi,
                inside: self.compile(a),
                outside: self.compile(b),
            }),
            Df::IntervalSelect(i, t, fs) => Arc::new(IntervalSelectSampler {
                input: self.compile(i),
                thresholds: t.clone(),
                samplers: self.compile_all(fs),
            }),
            Df::BlendDensity(i) => self.compile(i),
            Df::Interpolated(i, cxz, cy) => Arc::new(InterpolatedSampler {
                input: self.compile(i),
                cxz: *cxz,
                cy: *cy,
                cxz_inv: 1.0 / *cxz as f32,
                cy_inv: 1.0 / *cy as f32,
            }),
            Df::Slice(axis, coord, input) => {
                if let Df::Slice(inner_axis, inner_coord, inner_input) = &**input {
                    let xz = (*axis == AXIS_X && *inner_axis == AXIS_Z)
                        || (*axis == AXIS_Z && *inner_axis == AXIS_X);
                    if xz {
                        let (x, z) = if *axis == AXIS_X {
                            (*coord, *inner_coord)
                        } else {
                            (*inner_coord, *coord)
                        };
                        return Arc::new(SliceSampler {
                            input: self.compile(inner_input),
                            kind: SliceKind::Xz(x, z),
                        });
                    }
                }
                let kind = match *axis {
                    AXIS_X => SliceKind::X(*coord),
                    AXIS_Y => SliceKind::Y(*coord),
                    _ => SliceKind::Z(*coord),
                };
                Arc::new(SliceSampler {
                    input: self.compile(input),
                    kind,
                })
            }
            Df::FindTopSurface {
                density,
                upper,
                lower,
                cell,
            } => {
                let s = FindTopSampler {
                    density: self.compile(density),
                    upper: self.compile(upper),
                    lower: *lower,
                    cell: *cell,
                };
                Arc::new(SliceSampler {
                    input: Arc::new(s),
                    kind: SliceKind::Y(0),
                })
            }
            Df::OldBlendedNoise {
                xz_scale,
                y_scale,
                xz_factor,
                y_factor,
                smear,
            } => {
                let mut random = self.state.create_random("minecraft:terrain");
                let xz_mul = 684.412 * xz_scale;
                let y_mul = 684.412 * y_scale;
                let limit_smear = y_mul * smear;
                let main_smear = limit_smear / y_factor;
                let limit_factor = 0.99998474f32 as f64;
                let min = super::noise::blended_fbm(&mut random, -15, limit_smear, limit_factor);
                let max = super::noise::blended_fbm(&mut random, -15, limit_smear, limit_factor);
                let main = super::noise::blended_fbm(&mut random, -7, main_smear, 12.75);
                let mk = |stack, xz, y| -> SamplerRef {
                    Arc::new(NoiseSampler {
                        stack: Arc::new(stack),
                        xz,
                        y,
                        amp: 1.0,
                    })
                };
                let min_s = mk(min, xz_mul, y_mul);
                let max_s = mk(max, xz_mul, y_mul);
                let main_s = mk(main, xz_mul / xz_factor, y_mul / y_factor);
                let choice: SamplerRef = Arc::new(ClampSampler {
                    input: Arc::new(BinarySampler {
                        op: Bin::Add,
                        left: main_s,
                        right: Arc::new(ConstSampler(0.5)),
                    }),
                    min: 0.0,
                    max: 1.0,
                });
                Arc::new(LerpSampler {
                    alpha: choice,
                    first: min_s,
                    second: max_s,
                })
            }
            Df::Gradient {
                axis,
                tiling,
                from,
                to,
                from_value,
                to_value,
            } => Arc::new(GradientSampler {
                axis: *axis,
                tiling: *tiling,
                from: *from,
                range: to - from,
                min: (*from).min(*to),
                max: (*from).max(*to),
                from_value: *from_value,
                factor: (to_value - from_value) / (to - from) as f32,
            }),
            Df::DistanceToPoint { point, metric } => Arc::new(DistanceSampler {
                point: *point,
                metric: *metric,
            }),
            Df::EndIslands => {
                let mut random = LegacyRandom::new(self.state.seed);
                super::random::RandomSource::consume_count(&mut random, 17292);
                let simplex = super::simplex::SimplexNoise::new(&mut random, true);
                Arc::new(EndIslandSampler { simplex })
            }
            Df::BlendAlpha => Arc::new(ConstSampler(1.0)),
            Df::BlendOffset => Arc::new(ConstSampler(0.0)),
            Df::Beardifier => Arc::new(BeardifierSampler),
        }
    }

    fn compile_spline(&mut self, sp: &Sp, coords: &mut Vec<(String, SamplerRef)>) -> SplineTree {
        match sp {
            Sp::Const(c) => SplineTree::Const(*c),
            Sp::Multi {
                coord,
                locations,
                values,
                derivatives,
            } => {
                let key = format!("{coord:?}");
                let index = match coords.iter().position(|c| c.0 == key) {
                    Some(i) => i,
                    None => {
                        let s = self.compile(coord);
                        coords.push((key, s));
                        coords.len() - 1
                    }
                };
                let values = values
                    .iter()
                    .map(|v| self.compile_spline(v, coords))
                    .collect();
                SplineTree::Multi {
                    coord: index,
                    locations: locations.clone(),
                    values,
                    derivatives: derivatives.clone(),
                }
            }
        }
    }
}

fn slice_rewrite(f: Df, parent: u8) -> Df {
    if matches!(f, Df::Const(_) | Df::Gradient { .. }) {
        return f;
    }
    let d = f.axes();
    if parent == d {
        return f.map_children(&mut |c| slice_rewrite(c, d));
    }
    let new = f.map_children(&mut |c| slice_rewrite(c, d));
    remove_axes(new, parent & !d)
}

fn remove_axes(mut f: Df, axes: u8) -> Df {
    let mut existing = 0u8;
    let mut cur = &f;
    while let Df::Slice(a, _, i) = cur {
        existing |= *a;
        cur = i;
    }
    let filtered = axes & !existing;
    if filtered & AXIS_X != 0 {
        f = Df::Slice(AXIS_X, 0, Box::new(f));
    }
    if filtered & AXIS_Z != 0 {
        f = Df::Slice(AXIS_Z, 0, Box::new(f));
    }
    if filtered & AXIS_Y != 0 {
        f = Df::Slice(AXIS_Y, 0, Box::new(f));
    }
    f
}

// ---------------------------------------------------------------- Samplers

struct ConstSampler(f32);
impl Sampler for ConstSampler {
    fn sample_volume(&self, _: &mut SamplerContext, _: &Volume, out: &mut [f32]) {
        out.fill(self.0);
    }
    fn sample_value(&self, _: &mut SamplerContext, _: i32, _: i32, _: i32) -> f32 {
        self.0
    }
}

struct BeardifierSampler;
impl Sampler for BeardifierSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        sample_volume_naive(self, ctx, vol, out);
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        match &ctx.beardifier {
            Some(b) => b.density(x, y, z),
            None => 0.0,
        }
    }
}

struct CachingSampler {
    id: usize,
    input: SamplerRef,
}
impl Sampler for CachingSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        let Some(cell) = ctx.cell(self.id) else {
            return self.input.sample_volume(ctx, vol, out);
        };
        if cell.volume.as_ref() != Some(vol) {
            // Take the buffer out so the input can use the context freely.
            let mut buf = std::mem::take(&mut cell.buffer);
            buf.clear();
            buf.resize(vol.len(), 0.0);
            self.input.sample_volume(ctx, vol, &mut buf);
            let cell = ctx.cell(self.id).unwrap();
            cell.volume = Some(*vol);
            cell.buffer = buf;
        }
        let cell = ctx.cell(self.id).unwrap();
        out.copy_from_slice(&cell.buffer);
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let Some(cell) = ctx.cell(self.id) else {
            return self.input.sample_value(ctx, x, y, z);
        };
        if cell.key == Some((x, y, z)) && !cell.value.is_nan() {
            return cell.value;
        }
        if let Some(vol) = &cell.volume
            && let Some(i) = vol.index_of_block(x, y, z)
        {
            return cell.buffer[i];
        }
        let v = self.input.sample_value(ctx, x, y, z);
        let cell = ctx.cell(self.id).unwrap();
        cell.key = Some((x, y, z));
        cell.value = v;
        v
    }
}

struct NoiseSampler {
    stack: Arc<NoiseStack>,
    xz: f64,
    y: f64,
    amp: f32,
}
impl Sampler for NoiseSampler {
    fn sample_volume(&self, _: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        let mut i = 0;
        for z in 0..vol.size[2] {
            let bz = vol.block(2, z);
            for x in 0..vol.size[0] {
                let bx = vol.block(0, x);
                for y in 0..vol.size[1] {
                    out[i] = self.stack.get_volume(bx, vol.block(1, y), bz, self.xz, self.y, self.amp);
                    i += 1;
                }
            }
        }
    }
    fn sample_value(&self, _: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        self.stack
            .get(x as f64 * self.xz, y as f64 * self.y, z as f64 * self.xz)
    }
}

struct ShiftedNoiseSampler {
    sx: SamplerRef,
    sy: Option<SamplerRef>,
    sz: SamplerRef,
    stack: Arc<NoiseStack>,
    xz: f64,
    y: f64,
}
impl Sampler for ShiftedNoiseSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        let n = vol.len();
        self.sx.sample_volume(ctx, vol, out);
        let mut sz = vec![0.0f32; n];
        self.sz.sample_volume(ctx, vol, &mut sz);
        let sy = self.sy.as_ref().map(|s| {
            let mut b = vec![0.0f32; n];
            s.sample_volume(ctx, vol, &mut b);
            b
        });
        let mut i = 0;
        for z in 0..vol.size[2] {
            let base_z = vol.block(2, z) as f64 * self.xz;
            for x in 0..vol.size[0] {
                let base_x = vol.block(0, x) as f64 * self.xz;
                for y in 0..vol.size[1] {
                    let nx = base_x + out[i] as f64;
                    let mut ny = vol.block(1, y) as f64 * self.y;
                    if let Some(sy) = &sy {
                        ny += sy[i] as f64;
                    }
                    let nz = base_z + sz[i] as f64;
                    out[i] = self.stack.get(nx, ny, nz);
                    i += 1;
                }
            }
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let nx = x as f64 * self.xz + self.sx.sample_value(ctx, x, y, z) as f64;
        let mut ny = y as f64 * self.y;
        if let Some(sy) = &self.sy {
            ny += sy.sample_value(ctx, x, y, z) as f64;
        }
        let nz = z as f64 * self.xz + self.sz.sample_value(ctx, x, y, z) as f64;
        self.stack.get(nx, ny, nz)
    }
}

struct ShiftBSampler {
    stack: Arc<NoiseStack>,
}
impl Sampler for ShiftBSampler {
    fn sample_volume(&self, _: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        for z in 0..vol.size[2] {
            let bz = vol.block(2, z);
            for x in 0..vol.size[0] {
                let bx = vol.block(0, x);
                let v = self.stack.get_volume(bz, bx, 0, 0.25, 0.25, 4.0);
                let start = vol.index(x, 0, z);
                out[start..start + vol.size[1] as usize].fill(v);
            }
        }
    }
    fn sample_value(&self, _: &mut SamplerContext, x: i32, _y: i32, z: i32) -> f32 {
        self.stack.get(z as f64 * 0.25, x as f64 * 0.25, 0.0) * 4.0
    }
}

struct ConstMul(SamplerRef, f32);
impl Sampler for ConstMul {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        self.0.sample_volume(ctx, vol, out);
        for v in out.iter_mut() {
            *v *= self.1;
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        self.0.sample_value(ctx, x, y, z) * self.1
    }
}

struct UnarySampler {
    op: Un,
    input: SamplerRef,
}
fn unary(op: Un, v: f32) -> f32 {
    match op {
        Un::Abs => v.abs(),
        Un::Square => v * v,
        Un::Cube => v * v * v,
        Un::Sqrt => (v as f64).sqrt() as f32,
        Un::HalfNegative => {
            if v > 0.0 {
                v
            } else {
                v * 0.5
            }
        }
        Un::QuarterNegative => {
            if v > 0.0 {
                v
            } else {
                v * 0.25
            }
        }
        Un::Reciprocal => 1.0 / v,
        Un::Negate => -v,
        Un::Squeeze => {
            let c = if v < -1.0 {
                -1.0
            } else if 1.0 < v {
                1.0
            } else {
                v
            };
            c / 2.0 - c * c * c / 24.0
        }
        Un::Log => (v as f64).ln() as f32,
        Un::Sign => {
            if v > 0.0 {
                1.0
            } else if v < 0.0 {
                -1.0
            } else {
                v
            }
        }
    }
}
impl Sampler for UnarySampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        self.input.sample_volume(ctx, vol, out);
        for v in out.iter_mut() {
            *v = unary(self.op, *v);
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        unary(self.op, self.input.sample_value(ctx, x, y, z))
    }
}

struct RoundSampler {
    ty: Round,
    input: SamplerRef,
    multiple: SamplerRef,
}
impl RoundSampler {
    fn round_int(&self, v: f32) -> f32 {
        match self.ty {
            Round::Floor => v.floor(),
            Round::Round => (v + 0.5).floor(),
            Round::Ceil => v.ceil(),
            Round::Truncate => {
                if v > 0.0 {
                    v.floor()
                } else {
                    v.ceil()
                }
            }
        }
    }
    fn apply(&self, input: f32, multiple: f32) -> f32 {
        if multiple == 0.0 {
            input
        } else {
            self.round_int(input / multiple) * multiple
        }
    }
}
impl Sampler for RoundSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        self.input.sample_volume(ctx, vol, out);
        let mut m = vec![0.0f32; out.len()];
        self.multiple.sample_volume(ctx, vol, &mut m);
        for (o, m) in out.iter_mut().zip(m) {
            *o = self.apply(*o, m);
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let i = self.input.sample_value(ctx, x, y, z);
        let m = self.multiple.sample_value(ctx, x, y, z);
        self.apply(i, m)
    }
}

struct BinarySampler {
    op: Bin,
    left: SamplerRef,
    right: SamplerRef,
}
#[inline]
fn java_max(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() {
        f32::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() { b } else { a }
    } else if a > b {
        a
    } else {
        b
    }
}
#[inline]
fn java_min(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() {
        f32::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() { a } else { b }
    } else if a < b {
        a
    } else {
        b
    }
}
impl Sampler for BinarySampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        self.left.sample_volume(ctx, vol, out);
        let mut r = vec![0.0f32; out.len()];
        self.right.sample_volume(ctx, vol, &mut r);
        for (o, r) in out.iter_mut().zip(r) {
            let l = *o;
            *o = match self.op {
                Bin::Add => l + r,
                Bin::Sub => l - r,
                Bin::Mul => l * r,
                Bin::Div => l / r,
                Bin::Min => java_min(l, r),
                Bin::Max => java_max(l, r),
            };
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let l = self.left.sample_value(ctx, x, y, z);
        match self.op {
            Bin::Add => l + self.right.sample_value(ctx, x, y, z),
            Bin::Sub => l - self.right.sample_value(ctx, x, y, z),
            Bin::Mul => {
                if l == 0.0 {
                    0.0
                } else {
                    l * self.right.sample_value(ctx, x, y, z)
                }
            }
            Bin::Div => {
                if l == 0.0 {
                    0.0
                } else {
                    l / self.right.sample_value(ctx, x, y, z)
                }
            }
            Bin::Min => java_min(l, self.right.sample_value(ctx, x, y, z)),
            Bin::Max => java_max(l, self.right.sample_value(ctx, x, y, z)),
        }
    }
}

struct PowSampler {
    base: SamplerRef,
    exp: SamplerRef,
}
impl Sampler for PowSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        self.base.sample_volume(ctx, vol, out);
        let mut e = vec![0.0f32; out.len()];
        self.exp.sample_volume(ctx, vol, &mut e);
        for (o, e) in out.iter_mut().zip(e) {
            *o = (*o as f64).powf(e as f64) as f32;
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let b = self.base.sample_value(ctx, x, y, z);
        let e = self.exp.sample_value(ctx, x, y, z);
        (b as f64).powf(e as f64) as f32
    }
}

enum SplineTree {
    Const(f32),
    Multi {
        coord: usize,
        locations: Vec<f32>,
        values: Vec<SplineTree>,
        derivatives: Vec<f32>,
    },
}

impl SplineTree {
    fn sample(&self, input: &mut dyn FnMut(usize) -> f32) -> f32 {
        match self {
            SplineTree::Const(c) => *c,
            SplineTree::Multi {
                coord,
                locations,
                values,
                derivatives,
            } => {
                let x = input(*coord);
                // Mth.binarySearch(0, n, i -> x < locations[i]) - 1
                let (mut lo, mut hi) = (0usize, locations.len());
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    if x < locations[mid] {
                        hi = mid;
                    } else {
                        lo = mid + 1;
                    }
                }
                let start = lo as isize - 1;
                let last = locations.len() - 1;
                let extend = |value: f32, idx: usize| {
                    let d = derivatives[idx];
                    if d == 0.0 {
                        value
                    } else {
                        value + d * (x - locations[idx])
                    }
                };
                if start < 0 {
                    return extend(values[0].sample(input), 0);
                }
                let start = start as usize;
                if start == last {
                    return extend(values[last].sample(input), last);
                }
                let x1 = locations[start];
                let x2 = locations[start + 1];
                let t = (x - x1) / (x2 - x1);
                let d1 = derivatives[start];
                let d2 = derivatives[start + 1];
                let y1 = values[start].sample(input);
                let y2 = values[start + 1].sample(input);
                let a = d1 * (x2 - x1) - (y2 - y1);
                let b = -d2 * (x2 - x1) + (y2 - y1);
                flerp(t, y1, y2) + t * (1.0 - t) * flerp(t, a, b)
            }
        }
    }
}

struct SplineSampler {
    tree: SplineTree,
    coords: Vec<SamplerRef>,
}
impl Sampler for SplineSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        let n = self.coords.len();
        let mut buffers: Vec<Option<Vec<f32>>> = (0..n).map(|_| None).collect();
        for (i, o) in out.iter_mut().enumerate() {
            let tree = &self.tree;
            let coords = &self.coords;
            let buffers = &mut buffers;
            let ctx = &mut *ctx;
            let mut input = |c: usize| -> f32 {
                if buffers[c].is_none() {
                    let mut b = vec![0.0f32; vol.len()];
                    coords[c].sample_volume(ctx, vol, &mut b);
                    buffers[c] = Some(b);
                }
                buffers[c].as_ref().unwrap()[i]
            };
            *o = tree.sample(&mut input);
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let mut cached = vec![f32::NAN; self.coords.len()];
        let coords = &self.coords;
        let mut input = |c: usize| -> f32 {
            if !cached[c].is_nan() {
                return cached[c];
            }
            let v = coords[c].sample_value(ctx, x, y, z);
            cached[c] = v;
            v
        };
        self.tree.sample(&mut input)
    }
}

struct LerpSampler {
    alpha: SamplerRef,
    first: SamplerRef,
    second: SamplerRef,
}
impl Sampler for LerpSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        self.alpha.sample_volume(ctx, vol, out);
        let mut a = vec![0.0f32; out.len()];
        self.first.sample_volume(ctx, vol, &mut a);
        let mut b = vec![0.0f32; out.len()];
        self.second.sample_volume(ctx, vol, &mut b);
        for i in 0..out.len() {
            let alpha = out[i];
            out[i] = if alpha == 0.0 {
                a[i]
            } else if alpha == 1.0 {
                b[i]
            } else {
                flerp(alpha, a[i], b[i])
            };
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let alpha = self.alpha.sample_value(ctx, x, y, z);
        if alpha == 0.0 {
            self.first.sample_value(ctx, x, y, z)
        } else if alpha == 1.0 {
            self.second.sample_value(ctx, x, y, z)
        } else {
            let a = self.first.sample_value(ctx, x, y, z);
            let b = self.second.sample_value(ctx, x, y, z);
            flerp(alpha, a, b)
        }
    }
}

struct ClampSampler {
    input: SamplerRef,
    min: f32,
    max: f32,
}
#[inline]
fn mth_clamp(v: f32, min: f32, max: f32) -> f32 {
    if v < min { min } else { java_min(v, max) }
}
impl Sampler for ClampSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        self.input.sample_volume(ctx, vol, out);
        for v in out.iter_mut() {
            *v = mth_clamp(*v, self.min, self.max);
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        mth_clamp(self.input.sample_value(ctx, x, y, z), self.min, self.max)
    }
}

struct RangeChoiceSampler {
    input: SamplerRef,
    min: f32,
    max: f32,
    inside: SamplerRef,
    outside: SamplerRef,
}
impl Sampler for RangeChoiceSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        self.input.sample_volume(ctx, vol, out);
        let mut a = vec![0.0f32; out.len()];
        self.inside.sample_volume(ctx, vol, &mut a);
        let mut b = vec![0.0f32; out.len()];
        self.outside.sample_volume(ctx, vol, &mut b);
        for i in 0..out.len() {
            let v = out[i];
            out[i] = if v >= self.min && v < self.max { a[i] } else { b[i] };
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let v = self.input.sample_value(ctx, x, y, z);
        if v >= self.min && v < self.max {
            self.inside.sample_value(ctx, x, y, z)
        } else {
            self.outside.sample_value(ctx, x, y, z)
        }
    }
}

struct IntervalSelectSampler {
    input: SamplerRef,
    thresholds: Vec<f32>,
    samplers: Vec<SamplerRef>,
}
impl IntervalSelectSampler {
    fn select(&self, v: f32) -> usize {
        for (i, t) in self.thresholds.iter().enumerate() {
            if v < *t {
                return i;
            }
        }
        self.samplers.len() - 1
    }
}
impl Sampler for IntervalSelectSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        self.input.sample_volume(ctx, vol, out);
        let bufs: Vec<Vec<f32>> = self
            .samplers
            .iter()
            .map(|s| {
                let mut b = vec![0.0f32; out.len()];
                s.sample_volume(ctx, vol, &mut b);
                b
            })
            .collect();
        for i in 0..out.len() {
            out[i] = bufs[self.select(out[i])][i];
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let v = self.input.sample_value(ctx, x, y, z);
        self.samplers[self.select(v)].sample_value(ctx, x, y, z)
    }
}

struct DistanceSampler {
    point: [i32; 3],
    metric: u8,
}
impl Sampler for DistanceSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        sample_volume_naive(self, ctx, vol, out)
    }
    fn sample_value(&self, _: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let dx = (self.point[0] - x) as f32;
        let dy = (self.point[1] - y) as f32;
        let dz = (self.point[2] - z) as f32;
        match self.metric {
            0 => (dx * dx + dy * dy + dz * dz).sqrt(),
            1 => dx * dx + dy * dy + dz * dz,
            2 => dx.abs() + dy.abs() + dz.abs(),
            _ => dx.abs().max(dy.abs()).max(dz.abs()),
        }
    }
}

struct GradientSampler {
    axis: u8,
    tiling: Tiling,
    from: i32,
    range: i32,
    min: i32,
    max: i32,
    from_value: f32,
    factor: f32,
}
impl GradientSampler {
    fn compute(&self, c: i32) -> f32 {
        match self.tiling {
            Tiling::Clamp => {
                let rel = c.clamp(self.min, self.max) - self.from;
                self.from_value + rel as f32 * self.factor
            }
            Tiling::Repeat => {
                let rel = c - self.from;
                self.from_value + rel.rem_euclid(self.range) as f32 * self.factor
            }
            Tiling::Mirrored => {
                let rel = c - self.from;
                let tile = rel.div_euclid(self.range);
                let local = rel - tile * self.range;
                if tile & 1 == 0 {
                    self.from_value + local as f32 * self.factor
                } else {
                    self.from_value + (self.range - local) as f32 * self.factor
                }
            }
        }
    }
}
impl Sampler for GradientSampler {
    fn sample_volume(&self, _: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        let (sx, sy, sz) = (vol.size[0], vol.size[1], vol.size[2]);
        match self.axis {
            AXIS_X => {
                for x in 0..sx {
                    let v = self.compute(vol.block(0, x));
                    for z in 0..sz {
                        let s = vol.index(x, 0, z);
                        out[s..s + sy as usize].fill(v);
                    }
                }
            }
            AXIS_Y => {
                for y in 0..sy {
                    let v = self.compute(vol.block(1, y));
                    for z in 0..sz {
                        for x in 0..sx {
                            out[vol.index(x, y, z)] = v;
                        }
                    }
                }
            }
            _ => {
                for z in 0..sz {
                    let v = self.compute(vol.block(2, z));
                    let s = vol.index(0, 0, z);
                    out[s..s + (sx * sy) as usize].fill(v);
                }
            }
        }
    }
    fn sample_value(&self, _: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        self.compute(match self.axis {
            AXIS_X => x,
            AXIS_Y => y,
            _ => z,
        })
    }
}

enum SliceKind {
    X(i32),
    Y(i32),
    Z(i32),
    Xz(i32, i32),
}
struct SliceSampler {
    input: SamplerRef,
    kind: SliceKind,
}
impl Sampler for SliceSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        let [sx, sy, sz] = vol.size;
        match self.kind {
            SliceKind::X(cx) => {
                if sx == 1 && vol.min[0] == cx {
                    return self.input.sample_volume(ctx, vol, out);
                }
                let iv = Volume {
                    size: [1, sy, sz],
                    min: [cx, vol.min[1], vol.min[2]],
                    step: vol.step,
                };
                let mut b = vec![0.0f32; iv.len()];
                self.input.sample_volume(ctx, &iv, &mut b);
                let mut idx = 0;
                for z in 0..sz {
                    for _x in 0..sx {
                        for y in 0..sy {
                            out[idx] = b[iv.index(0, y, z)];
                            idx += 1;
                        }
                    }
                }
            }
            SliceKind::Z(cz) => {
                if sz == 1 && vol.min[2] == cz {
                    return self.input.sample_volume(ctx, vol, out);
                }
                let iv = Volume {
                    size: [sx, sy, 1],
                    min: [vol.min[0], vol.min[1], cz],
                    step: vol.step,
                };
                let mut b = vec![0.0f32; iv.len()];
                self.input.sample_volume(ctx, &iv, &mut b);
                let mut idx = 0;
                for _z in 0..sz {
                    for x in 0..sx {
                        for y in 0..sy {
                            out[idx] = b[iv.index(x, y, 0)];
                            idx += 1;
                        }
                    }
                }
            }
            SliceKind::Y(cy) => {
                if sy == 1 && vol.min[1] == cy {
                    return self.input.sample_volume(ctx, vol, out);
                }
                let iv = Volume {
                    size: [sx, 1, sz],
                    min: [vol.min[0], cy, vol.min[2]],
                    step: vol.step,
                };
                let mut b = vec![0.0f32; iv.len()];
                self.input.sample_volume(ctx, &iv, &mut b);
                for z in 0..sz {
                    for x in 0..sx {
                        let v = b[iv.index(x, 0, z)];
                        let s = vol.index(x, 0, z);
                        out[s..s + sy as usize].fill(v);
                    }
                }
            }
            SliceKind::Xz(cx, cz) => {
                if sx == 1 && sz == 1 && vol.min[0] == cx && vol.min[2] == cz {
                    return self.input.sample_volume(ctx, vol, out);
                }
                let iv = Volume {
                    size: [1, sy, 1],
                    min: [cx, vol.min[1], cz],
                    step: vol.step,
                };
                let mut b = vec![0.0f32; iv.len()];
                self.input.sample_volume(ctx, &iv, &mut b);
                for y in 0..sy {
                    let v = b[iv.index(0, y, 0)];
                    let mut idx = vol.index(0, y, 0);
                    for _z in 0..sz {
                        for _x in 0..sx {
                            out[idx] = v;
                            idx += sy as usize;
                        }
                    }
                }
            }
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        match self.kind {
            SliceKind::X(cx) => self.input.sample_value(ctx, cx, y, z),
            SliceKind::Y(cy) => self.input.sample_value(ctx, x, cy, z),
            SliceKind::Z(cz) => self.input.sample_value(ctx, x, y, cz),
            SliceKind::Xz(cx, cz) => self.input.sample_value(ctx, cx, y, cz),
        }
    }
}

struct FindTopSampler {
    density: SamplerRef,
    upper: SamplerRef,
    lower: i32,
    cell: i32,
}
impl FindTopSampler {
    fn find(&self, ctx: &mut SamplerContext, x: i32, z: i32, upper: f32) -> i32 {
        let top = (upper / self.cell as f32).floor() as i32 * self.cell;
        if top <= self.lower {
            return self.lower;
        }
        let mut probe = top;
        while probe >= self.lower {
            if self.density.sample_value(ctx, x, probe, z) > 0.0 {
                return probe;
            }
            probe -= self.cell;
        }
        self.lower
    }
}
impl Sampler for FindTopSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        assert_eq!(vol.size[1], 1, "find_top_surface needs sizeY=1");
        self.upper.sample_volume(ctx, vol, out);
        let mut i = 0;
        for z in 0..vol.size[2] {
            let bz = vol.block(2, z);
            for x in 0..vol.size[0] {
                let bx = vol.block(0, x);
                out[i] = self.find(ctx, bx, bz, out[i]) as f32;
                i += 1;
            }
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let upper = self.upper.sample_value(ctx, x, y, z);
        self.find(ctx, x, z, upper) as f32
    }
}

struct EndIslandSampler {
    simplex: super::simplex::SimplexNoise,
}
impl EndIslandSampler {
    fn height_value(&self, section_x: i32, section_z: i32) -> f32 {
        let chunk_x = section_x / 2;
        let chunk_z = section_z / 2;
        let sub_x = section_x % 2;
        let sub_z = section_z % 2;
        let mut doffs = -100.0f32;
        for xo in -12i32..=12 {
            for zo in -12i32..=12 {
                let tx = (chunk_x + xo) as i64;
                let tz = (chunk_z + zo) as i64;
                if tx * tx + tz * tz > 4096 && self.simplex.get2(tx as f64, tz as f64) < -0.9 {
                    let size = ((tx as f32).abs() * 3439.0 + (tz as f32).abs() * 147.0) % 13.0 + 9.0;
                    let xd = (sub_x - xo * 2) as f32;
                    let zd = (sub_z - zo * 2) as f32;
                    let mut nd = 100.0 - (((xd * xd + zd * zd) as f64).sqrt() as f32) * size;
                    nd = mth_clamp(nd, -100.0, 80.0);
                    doffs = java_max(doffs, nd);
                }
            }
        }
        doffs
    }
}
impl Sampler for EndIslandSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        for z in 0..vol.size[2] {
            let bz = vol.block(2, z);
            for x in 0..vol.size[0] {
                let bx = vol.block(0, x);
                let v = self.sample_value(ctx, bx, 0, bz);
                let s = vol.index(x, 0, z);
                out[s..s + vol.size[1] as usize].fill(v);
            }
        }
    }
    fn sample_value(&self, _: &mut SamplerContext, x: i32, _y: i32, z: i32) -> f32 {
        (self.height_value(x / 8, z / 8) - 8.0) / 128.0
    }
}

struct InterpolatedSampler {
    input: SamplerRef,
    cxz: i32,
    cy: i32,
    cxz_inv: f32,
    cy_inv: f32,
}
impl InterpolatedSampler {
    fn sample_with_block_step(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        let (cxz, cy) = (self.cxz, self.cy);
        let min_cell = [
            vol.min[0].div_euclid(cxz),
            vol.min[1].div_euclid(cy),
            vol.min[2].div_euclid(cxz),
        ];
        let max_cell = [
            vol.max_block(0).div_euclid(cxz),
            vol.max_block(1).div_euclid(cy),
            vol.max_block(2).div_euclid(cxz),
        ];
        let count = [
            max_cell[0] - min_cell[0] + 1,
            max_cell[1] - min_cell[1] + 1,
            max_cell[2] - min_cell[2] + 1,
        ];
        let cell_vol = Volume {
            size: [
                if vol.max_block(0).rem_euclid(cxz) == 0 { count[0] } else { count[0] + 1 },
                if vol.max_block(1).rem_euclid(cy) == 0 { count[1] } else { count[1] + 1 },
                if vol.max_block(2).rem_euclid(cxz) == 0 { count[2] } else { count[2] + 1 },
            ],
            min: [min_cell[0] * cxz, min_cell[1] * cy, min_cell[2] * cxz],
            step: [cxz, cy, cxz],
        };
        let mut cells = vec![0.0f32; cell_vol.len()];
        self.input.sample_volume(ctx, &cell_vol, &mut cells);
        for cz in 0..count[2] {
            let nz = (cz + 1).min(cell_vol.size[2] - 1);
            for cx in 0..count[0] {
                let nx = (cx + 1).min(cell_vol.size[0] - 1);
                for cyi in 0..count[1] {
                    let ny = (cyi + 1).min(cell_vol.size[1] - 1);
                    let v000 = cells[cell_vol.index(cx, cyi, cz)];
                    let v100 = cells[cell_vol.index(nx, cyi, cz)];
                    let v001 = cells[cell_vol.index(cx, cyi, nz)];
                    let v101 = cells[cell_vol.index(nx, cyi, nz)];
                    let v010 = cells[cell_vol.index(cx, ny, cz)];
                    let v110 = cells[cell_vol.index(nx, ny, cz)];
                    let v011 = cells[cell_vol.index(cx, ny, nz)];
                    let v111 = cells[cell_vol.index(nx, ny, nz)];
                    self.fill_cell(
                        out, vol, &cell_vol, cx, cyi, cz, v000, v100, v010, v110, v001, v101, v011,
                        v111,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_cell(
        &self,
        out: &mut [f32],
        ov: &Volume,
        cv: &Volume,
        cx: i32,
        cy: i32,
        cz: i32,
        v000: f32,
        v100: f32,
        v010: f32,
        v110: f32,
        v001: f32,
        v101: f32,
        v011: f32,
        v111: f32,
    ) {
        let ox = cv.block(0, cx) - ov.min[0];
        let oy = cv.block(1, cy) - ov.min[1];
        let oz = cv.block(2, cz) - ov.min[2];
        let x0 = 0.max(-ox);
        let y0 = 0.max(-oy);
        let z0 = 0.max(-oz);
        let x1 = self.cxz.min(ov.size[0] - ox) - 1;
        let y1 = self.cy.min(ov.size[1] - oy) - 1;
        let z1 = self.cxz.min(ov.size[2] - oz) - 1;
        for z in z0..=z1 {
            let out_z = oz + z;
            let alpha_z = z as f32 * self.cxz_inv;
            let v00 = flerp(alpha_z, v000, v001);
            let v01 = flerp(alpha_z, v010, v011);
            let v10 = flerp(alpha_z, v100, v101);
            let v11 = flerp(alpha_z, v110, v111);
            for x in x0..=x1 {
                let out_x = ox + x;
                let alpha_x = x as f32 * self.cxz_inv;
                let v_0 = flerp(alpha_x, v00, v10);
                let v_1 = flerp(alpha_x, v01, v11);
                let step = (v_1 - v_0) * self.cy_inv;
                let mut value = v_0 + step * y0 as f32;
                let mut idx = ov.index(out_x, oy + y0, out_z);
                for _y in y0..=y1 {
                    out[idx] = value;
                    idx += 1;
                    value += step;
                }
            }
        }
    }
}
impl Sampler for InterpolatedSampler {
    fn sample_volume(&self, ctx: &mut SamplerContext, vol: &Volume, out: &mut [f32]) {
        let aligned = (vol.step[0] == self.cxz || vol.size[0] == 1)
            && (vol.step[1] == self.cy || vol.size[1] == 1)
            && (vol.step[2] == self.cxz || vol.size[2] == 1)
            && vol.min[0].rem_euclid(self.cxz) == 0
            && vol.min[1].rem_euclid(self.cy) == 0
            && vol.min[2].rem_euclid(self.cxz) == 0;
        if aligned {
            self.input.sample_volume(ctx, vol, out);
        } else if vol.step == [1, 1, 1] {
            self.sample_with_block_step(ctx, vol, out);
        } else {
            let bv = Volume {
                size: [
                    vol.size[0] * vol.step[0],
                    vol.size[1] * vol.step[1],
                    vol.size[2] * vol.step[2],
                ],
                min: vol.min,
                step: [1, 1, 1],
            };
            let mut b = vec![0.0f32; bv.len()];
            self.sample_with_block_step(ctx, &bv, &mut b);
            for z in 0..vol.size[2] {
                for x in 0..vol.size[0] {
                    for y in 0..vol.size[1] {
                        out[vol.index(x, y, z)] =
                            b[bv.index(x * vol.step[0], y * vol.step[1], z * vol.step[2])];
                    }
                }
            }
        }
    }
    fn sample_value(&self, ctx: &mut SamplerContext, x: i32, y: i32, z: i32) -> f32 {
        let xi = x.rem_euclid(self.cxz);
        let yi = y.rem_euclid(self.cy);
        let zi = z.rem_euclid(self.cxz);
        if xi == 0 && yi == 0 && zi == 0 {
            return self.input.sample_value(ctx, x, y, z);
        }
        let v = Volume {
            size: [2, 2, 2],
            min: [x - xi, y - yi, z - zi],
            step: [self.cxz, self.cy, self.cxz],
        };
        let mut b = [0.0f32; 8];
        self.input.sample_volume(ctx, &v, &mut b);
        lerp3(
            xi as f32 / self.cxz as f32,
            yi as f32 / self.cy as f32,
            zi as f32 / self.cxz as f32,
            b[v.index(0, 0, 0)],
            b[v.index(1, 0, 0)],
            b[v.index(0, 1, 0)],
            b[v.index(1, 1, 0)],
            b[v.index(0, 0, 1)],
            b[v.index(1, 0, 1)],
            b[v.index(0, 1, 1)],
            b[v.index(1, 1, 1)],
        )
    }
}

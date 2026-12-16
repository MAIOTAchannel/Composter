//! Structure templates (`.nbt`): parsing, rotation / mirror transforms and block state transforms.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use composter_nbt::{Compound, Limits, Tag, read_named};
use composter_world::BlockState;
use crate::vanilla::random::RandomSource;

use super::bbox::BoundingBox;
use super::jar::{DEV_JAR_PATH, TemplateSource};

static SOURCE: OnceLock<Option<TemplateSource>> = OnceLock::new();
static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<Template>>>>> = OnceLock::new();

/// Configures where templates are read from (a vanilla `server.jar`, any jar / zip with
/// `data/minecraft/structure/`, or an extracted directory). The first call wins. Returns
/// whether templates are available.
pub fn configure(path: &Path) -> bool {
    let src = SOURCE.get_or_init(|| TemplateSource::open(path));
    src.is_some()
}

/// Tries the common development locations when nothing was configured (tests, tools).
pub fn configure_dev_default() -> bool {
    if let Ok(p) = std::env::var("COMPOSTER_VANILLA_JAR")
        && configure(Path::new(&p))
    {
        return true;
    }
    let p = Path::new(DEV_JAR_PATH);
    p.is_file() && configure(p)
}

pub fn available() -> bool {
    matches!(SOURCE.get(), Some(Some(_)))
}

/// The raw (decompressed, named-root NBT) bytes of the template `name` from the configured source.
pub fn raw(name: &str) -> Option<Vec<u8>> {
    SOURCE.get()?.as_ref()?.read_template(name)
}

/// The template `name` (`igloo/top`, `minecraft:` prefix optional), cached.
pub fn template(name: &str) -> Option<Arc<Template>> {
    let source = SOURCE.get()?.as_ref()?;
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(t) = cache.lock().unwrap().get(name) {
        return t.clone();
    }
    let loaded = source
        .read_template(name)
        .and_then(|raw| Template::parse(&raw))
        .map(Arc::new);
    cache.lock().unwrap().insert(name.to_string(), loaded.clone());
    loaded
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    None,
    Cw90,
    Cw180,
    Ccw90,
}

impl Rotation {
    pub const ALL: [Rotation; 4] = [Rotation::None, Rotation::Cw90, Rotation::Cw180, Rotation::Ccw90];

    pub fn name(self) -> &'static str {
        match self {
            Rotation::None => "NONE",
            Rotation::Cw90 => "CLOCKWISE_90",
            Rotation::Cw180 => "CLOCKWISE_180",
            Rotation::Ccw90 => "COUNTERCLOCKWISE_90",
        }
    }

    pub fn steps(self) -> i32 {
        match self {
            Rotation::None => 0,
            Rotation::Cw90 => 1,
            Rotation::Cw180 => 2,
            Rotation::Ccw90 => 3,
        }
    }

    pub fn from_steps(n: i32) -> Rotation {
        Self::ALL[n.rem_euclid(4) as usize]
    }

    pub fn plus(self, other: Rotation) -> Rotation {
        Self::from_steps(self.steps() + other.steps())
    }

    pub fn from_name(s: &str) -> Rotation {
        Self::ALL.into_iter().find(|r| r.name() == s).unwrap_or(Rotation::None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mirror {
    None,
    LeftRight,
    FrontBack,
}

impl Mirror {
    pub fn name(self) -> &'static str {
        match self {
            Mirror::None => "NONE",
            Mirror::LeftRight => "LEFT_RIGHT",
            Mirror::FrontBack => "FRONT_BACK",
        }
    }

    pub fn from_name(s: &str) -> Mirror {
        match s {
            "LEFT_RIGHT" => Mirror::LeftRight,
            "FRONT_BACK" => Mirror::FrontBack,
            _ => Mirror::None,
        }
    }
}

pub type Pos = (i32, i32, i32);

#[derive(Debug, Clone)]
pub struct TBlock {
    pub pos: Pos,
    pub state: u16,
    pub nbt: Option<Compound>,
}

#[derive(Debug, Clone)]
pub struct TEntity {
    pub pos: (f64, f64, f64),
    pub block_pos: Pos,
    pub nbt: Compound,
}

/// A jigsaw block of a template (`JigsawBlockInfo`, before rotation).
#[derive(Debug, Clone)]
pub struct RawJigsaw {
    pub pos: Pos,
    pub state: u16,
    pub rollable: bool,
    pub name: String,
    pub pool: String,
    pub target: String,
    pub placement_priority: i32,
    pub selection_priority: i32,
}

#[derive(Debug)]
pub struct Template {
    pub size: Pos,
    /// Palettes in the vanilla order (full blocks, other blocks, block entities; each by y, x, z).
    pub palettes: Vec<Vec<TBlock>>,
    /// The jigsaw blocks of every palette, in palette order.
    pub jigsaws: Vec<Vec<RawJigsaw>>,
    pub entities: Vec<TEntity>,
}

/// `Identifier.parse`: a missing namespace means `minecraft`.
pub fn normalize_id(s: &str) -> String {
    if s.contains(':') { s.to_string() } else { format!("minecraft:{s}") }
}

fn front_is_horizontal(state: u16) -> bool {
    composter_data::blocks::properties(BlockState(u32::from(state)))
        .find(|(k, _)| *k == "orientation")
        .is_some_and(|(_, v)| !(v.starts_with("up_") || v.starts_with("down_")))
}

fn raw_jigsaw(b: &TBlock) -> RawJigsaw {
    let nbt = b.nbt.as_ref();
    let text = |k: &str| nbt.and_then(|n| n.get_str(k)).map_or_else(|| "minecraft:empty".to_string(), normalize_id);
    let rollable = match nbt.and_then(|n| n.get_str("joint")) {
        Some(j) => j == "rollable",
        None => !front_is_horizontal(b.state),
    };
    RawJigsaw {
        pos: b.pos,
        state: b.state,
        rollable,
        name: text("name"),
        pool: text("pool"),
        target: text("target"),
        placement_priority: nbt.and_then(|n| n.get_i32("placement_priority")).unwrap_or(0),
        selection_priority: nbt.and_then(|n| n.get_i32("selection_priority")).unwrap_or(0),
    }
}

fn list_i32(c: &Compound, key: &str) -> Vec<i32> {
    match c.get(key) {
        Some(Tag::List(l)) => l
            .iter()
            .map(|t| match t {
                Tag::Int(i) => *i,
                Tag::Short(i) => i32::from(*i),
                Tag::Byte(i) => i32::from(*i),
                _ => 0,
            })
            .collect(),
        Some(Tag::IntArray(v)) => v.clone(),
        _ => Vec::new(),
    }
}

fn list_f64(c: &Compound, key: &str) -> Vec<f64> {
    match c.get(key) {
        Some(Tag::List(l)) => l
            .iter()
            .map(|t| match t {
                Tag::Double(d) => *d,
                Tag::Float(f) => f64::from(*f),
                _ => 0.0,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn comps<'a>(c: &'a Compound, key: &str) -> Vec<&'a Compound> {
    match c.get(key) {
        Some(Tag::List(l)) => l.iter().filter_map(Tag::as_compound).collect(),
        _ => Vec::new(),
    }
}

/// Block state from a current or legacy palette entry. Unknown blocks become air.
pub fn read_state(entry: &Compound) -> u16 {
    // 26.x templates use `id` / `properties`; older ones `Name` / `Properties`.
    let name = entry.get_str("id").or_else(|| entry.get_str("Name")).unwrap_or("minecraft:air");
    let mut props: Vec<(String, String)> = Vec::new();
    if let Some(p) = entry.get("properties").and_then(Tag::as_compound)
        .or_else(|| entry.get("Properties").and_then(Tag::as_compound))
    {
        for (k, v) in &p.0 {
            if let Some(s) = v.as_str() {
                props.push((k.clone(), s.to_string()));
            }
        }
    }
    let refs: Vec<(&str, &str)> = props.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    composter_data::blocks::state_from_properties(name, &refs)
        .or_else(|| composter_data::blocks::default_state(name))
        .map_or(0, |s| s.0 as u16)
}

impl Template {
    pub fn parse(raw: &[u8]) -> Option<Template> {
        let mut input = raw;
        let (_, tag) = read_named(&mut input, Limits { max_bytes: 64 << 20, ..Limits::default() }).ok()?;
        let Tag::Compound(root) = tag else { return None };
        let size = list_i32(&root, "size");
        if size.len() < 3 {
            return None;
        }
        let blocks = comps(&root, "blocks");
        let palette_lists: Vec<Vec<&Compound>> = match root.get("palettes") {
            Some(Tag::List(l)) => l
                .iter()
                .map(|p| match p {
                    Tag::List(items) => items.iter().filter_map(Tag::as_compound).collect(),
                    _ => Vec::new(),
                })
                .collect(),
            _ => vec![comps(&root, "palette")],
        };
        let mut palettes = Vec::new();
        for pal in palette_lists {
            let states: Vec<u16> = pal.iter().map(|e| read_state(e)).collect();
            let mut full = Vec::new();
            let mut nbt_blocks = Vec::new();
            let mut other = Vec::new();
            for b in &blocks {
                let p = list_i32(b, "pos");
                if p.len() < 3 {
                    continue;
                }
                let idx = b.get_i32("state").unwrap_or(0) as usize;
                let state = states.get(idx).copied().unwrap_or(0);
                let nbt = match b.get("nbt") {
                    Some(Tag::Compound(c)) => Some(c.clone()),
                    _ => None,
                };
                let info = TBlock { pos: (p[0], p[1], p[2]), state, nbt };
                if info.nbt.is_some() {
                    nbt_blocks.push(info);
                } else if composter_data::blocks::is_solid_full_cube(BlockState(u32::from(state))) {
                    full.push(info);
                } else {
                    other.push(info);
                }
            }
            let key = |b: &TBlock| (b.pos.1, b.pos.0, b.pos.2);
            full.sort_by_key(key);
            other.sort_by_key(key);
            nbt_blocks.sort_by_key(key);
            full.extend(other);
            full.extend(nbt_blocks);
            palettes.push(full);
        }
        let entities = comps(&root, "entities")
            .into_iter()
            .filter_map(|e| {
                let p = list_f64(e, "pos");
                let bp = list_i32(e, "blockPos");
                let Some(Tag::Compound(nbt)) = e.get("nbt") else { return None };
                (p.len() >= 3 && bp.len() >= 3).then(|| TEntity {
                    pos: (p[0], p[1], p[2]),
                    block_pos: (bp[0], bp[1], bp[2]),
                    nbt: nbt.clone(),
                })
            })
            .collect();
        let jigsaw_block = composter_data::blocks::block_id_by_name("minecraft:jigsaw");
        let jigsaws = palettes
            .iter()
            .map(|p| {
                p.iter()
                    .filter(|b| b.nbt.is_some() && composter_data::blocks::block_id(BlockState(u32::from(b.state))) == jigsaw_block)
                    .map(raw_jigsaw)
                    .collect()
            })
            .collect();
        Some(Template { size: (size[0], size[1], size[2]), palettes, jigsaws, entities })
    }

    /// `getBoundingBox(position, rotation, pivot, mirror)`.
    pub fn bounding_box(&self, position: Pos, rotation: Rotation, pivot: Pos, mirror: Mirror) -> BoundingBox {
        let delta = (self.size.0 - 1, self.size.1 - 1, self.size.2 - 1);
        let c1 = transform((0, 0, 0), mirror, rotation, pivot);
        let c2 = transform(delta, mirror, rotation, pivot);
        BoundingBox::from_corners(c1, c2).moved(position.0, position.1, position.2)
    }

    /// The palette chosen for `position` (`getRandomPalette`: seeded by the position).
    pub fn palette_for(&self, position: Pos) -> &[TBlock] {
        &self.palettes[self.palette_index(position)]
    }

    pub fn palette_index(&self, position: Pos) -> usize {
        if self.palettes.len() <= 1 {
            return 0;
        }
        let mut r = super::super::random::LegacyRandom::new(super::super::random::mth_get_seed(position.0, position.1, position.2));
        r.next_int_bound(self.palettes.len() as i32) as usize
    }

    /// `getJigsaws(position, rotation)`: the jigsaw blocks in the palette chosen for `position`.
    pub fn jigsaws_at(&self, position: Pos) -> &[RawJigsaw] {
        if self.palettes.is_empty() {
            return &[];
        }
        &self.jigsaws[self.palette_index(position)]
    }
}

/// `StructureTemplate.transform(BlockPos, mirror, rotation, pivot)`.
pub fn transform(pos: Pos, mirror: Mirror, rotation: Rotation, pivot: Pos) -> Pos {
    let (mut x, y, mut z) = pos;
    let mut mirrored = true;
    match mirror {
        Mirror::LeftRight => z = -z,
        Mirror::FrontBack => x = -x,
        Mirror::None => mirrored = false,
    }
    let (px, pz) = (pivot.0, pivot.2);
    match rotation {
        Rotation::Ccw90 => (px - pz + z, y, px + pz - x),
        Rotation::Cw90 => (px + pz - z, y, pz - px + x),
        Rotation::Cw180 => (px + px - x, y, pz + pz - z),
        Rotation::None => {
            if mirrored {
                (x, y, z)
            } else {
                pos
            }
        }
    }
}

/// `StructureTemplate.transform(Vec3, ...)`: the same transform for an entity position (the block
/// transform of its cell plus the offset inside it).
pub fn transform_vec(pos: (f64, f64, f64), mirror: Mirror, rotation: Rotation, pivot: Pos) -> (f64, f64, f64) {
    let (mut x, y, mut z) = pos;
    let mut mirrored = true;
    match mirror {
        Mirror::LeftRight => z = 1.0 - z,
        Mirror::FrontBack => x = 1.0 - x,
        Mirror::None => mirrored = false,
    }
    let (px, pz) = (f64::from(pivot.0), f64::from(pivot.2));
    match rotation {
        Rotation::Ccw90 => (px - pz + z, y, px + pz + 1.0 - x),
        Rotation::Cw90 => (px + pz + 1.0 - z, y, pz - px + x),
        Rotation::Cw180 => (px + px + 1.0 - x, y, pz + pz + 1.0 - z),
        Rotation::None => {
            if mirrored {
                (x, y, z)
            } else {
                pos
            }
        }
    }
}

/// `getZeroPositionWithTransform`.
pub fn zero_position_with_transform(zero: Pos, mirror: Mirror, rotation: Rotation, size_x: i32, size_z: i32) -> Pos {
    let (sx, sz) = (size_x - 1, size_z - 1);
    let mdx = if mirror == Mirror::FrontBack { sx } else { 0 };
    let mdz = if mirror == Mirror::LeftRight { sz } else { 0 };
    let (dx, dz) = match rotation {
        Rotation::Ccw90 => (mdz, sx - mdx),
        Rotation::Cw90 => (sz - mdz, mdx),
        Rotation::Cw180 => (sx - mdx, sz - mdz),
        Rotation::None => (mdx, mdz),
    };
    (zero.0 + dx, zero.1, zero.2 + dz)
}

// ------------------------------------------------------------------ block state transforms

const HORIZONTAL: [&str; 4] = ["north", "east", "south", "west"];

fn rot_dir(d: &str, steps: i32) -> String {
    match HORIZONTAL.iter().position(|h| *h == d) {
        Some(i) => HORIZONTAL[(i as i32 + steps).rem_euclid(4) as usize].to_string(),
        None => d.to_string(),
    }
}

fn mirror_dir(d: &str, mirror: Mirror) -> String {
    match (mirror, d) {
        (Mirror::FrontBack, "east") => "west".into(),
        (Mirror::FrontBack, "west") => "east".into(),
        (Mirror::LeftRight, "north") => "south".into(),
        (Mirror::LeftRight, "south") => "north".into(),
        _ => d.to_string(),
    }
}

fn rot_rail_shape(s: &str, steps: i32) -> String {
    // Rotate the compass words inside the shape name.
    let mut out = s.to_string();
    if steps == 0 {
        return out;
    }
    let words = ["north", "east", "south", "west"];
    let mut parts: Vec<String> = out.split('_').map(str::to_string).collect();
    for p in parts.iter_mut() {
        if words.contains(&p.as_str()) {
            *p = rot_dir(p, steps);
        }
    }
    out = parts.join("_");
    // `east_west` / `north_south` normal form
    match out.as_str() {
        "west_east" => "east_west".into(),
        "south_north" => "north_south".into(),
        "west_north" => "north_west".into(),
        "east_north" => "north_east".into(),
        "west_south" => "south_west".into(),
        "east_south" => "south_east".into(),
        _ => out,
    }
}

fn is_rail_shape(s: &str) -> bool {
    matches!(
        s,
        "north_south" | "east_west" | "ascending_east" | "ascending_west" | "ascending_north" | "ascending_south" | "south_east" | "south_west" | "north_west" | "north_east"
    )
}

/// `BlockState.rotate(rotation)` on the generic property set.
pub fn rotate_state(state: u16, rotation: Rotation) -> u16 {
    if rotation == Rotation::None {
        return state;
    }
    let st = BlockState(u32::from(state));
    let Some(name) = composter_data::blocks::name(st) else { return state };
    let steps = rotation.steps();
    let props: Vec<(&str, &str)> = composter_data::blocks::properties(st).collect();
    let get = |k: &str| props.iter().find(|(a, _)| *a == k).map(|(_, v)| v.to_string());
    let mut out: Vec<(String, String)> = Vec::new();
    let mut changed = false;
    for (k, v) in &props {
        let nv = match *k {
            "facing" => rot_dir(v, steps),
            "axis" => {
                if steps % 2 == 1 {
                    match *v {
                        "x" => "z".into(),
                        "z" => "x".into(),
                        o => o.to_string(),
                    }
                } else {
                    v.to_string()
                }
            }
            "rotation" => {
                let r: i32 = v.parse().unwrap_or(0);
                ((r + steps * 4).rem_euclid(16)).to_string()
            }
            "orientation" => {
                // `<front>_<top>`
                let mut it = v.splitn(2, '_');
                let (a, b) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
                format!("{}_{}", rot_dir(a, steps), rot_dir(b, steps))
            }
            "shape" if is_rail_shape(v) => rot_rail_shape(v, steps),
            "north" | "east" | "south" | "west" => {
                let src = rot_dir(k, -steps);
                get(&src).unwrap_or_else(|| v.to_string())
            }
            _ => v.to_string(),
        };
        if nv != *v {
            changed = true;
        }
        out.push((k.to_string(), nv));
    }
    if !changed {
        return state;
    }
    let refs: Vec<(&str, &str)> = out.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    composter_data::blocks::state_from_properties(name, &refs).map_or(state, |s| s.0 as u16)
}

/// `BlockState.mirror(mirror)`.
pub fn mirror_state(state: u16, mirror: Mirror) -> u16 {
    if mirror == Mirror::None {
        return state;
    }
    let st = BlockState(u32::from(state));
    let Some(name) = composter_data::blocks::name(st) else { return state };
    let props: Vec<(&str, &str)> = composter_data::blocks::properties(st).collect();
    let get = |k: &str| props.iter().find(|(a, _)| *a == k).map(|(_, v)| v.to_string());
    let has_facing = get("facing").is_some_and(|f| HORIZONTAL.contains(&f.as_str()));
    let mut out: Vec<(String, String)> = Vec::new();
    let mut changed = false;
    for (k, v) in &props {
        let nv = match *k {
            "facing" => mirror_dir(v, mirror),
            "rotation" => {
                let r: i32 = v.parse().unwrap_or(0);
                match mirror {
                    Mirror::FrontBack => (16 - r).rem_euclid(16).to_string(),
                    _ => (8 - r).rem_euclid(16).to_string(),
                }
            }
            "orientation" => {
                let mut it = v.splitn(2, '_');
                let (a, b) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
                format!("{}_{}", mirror_dir(a, mirror), mirror_dir(b, mirror))
            }
            "north" | "east" | "south" | "west" => {
                let src = mirror_dir(k, mirror);
                get(&src).unwrap_or_else(|| v.to_string())
            }
            "shape" if v.contains("inner_") || v.contains("outer_") || *v == "straight" => {
                // stairs: mirroring swaps the left / right corner kind depending on the facing axis
                let facing = get("facing").unwrap_or_default();
                let swap = match mirror {
                    Mirror::LeftRight => matches!(facing.as_str(), "north" | "south"),
                    Mirror::FrontBack => matches!(facing.as_str(), "east" | "west"),
                    Mirror::None => false,
                };
                // Only stairs have `half` too.
                if swap {
                    v.replace("left", "TMP").replace("right", "left").replace("TMP", "right")
                } else {
                    v.to_string()
                }
            }
            "shape" if is_rail_shape(v) => mirror_rail(v, mirror),
            "hinge" => {
                let flip = !has_facing || match mirror {
                    Mirror::LeftRight => true,
                    Mirror::FrontBack => true,
                    Mirror::None => false,
                };
                if flip {
                    match *v {
                        "left" => "right".into(),
                        "right" => "left".into(),
                        o => o.to_string(),
                    }
                } else {
                    v.to_string()
                }
            }
            "type" if get("waterlogged").is_some() && matches!(*v, "left" | "right") => match *v {
                "left" => "right".into(),
                _ => "left".into(),
            },
            _ => v.to_string(),
        };
        if nv != *v {
            changed = true;
        }
        out.push((k.to_string(), nv));
    }
    if !changed {
        return state;
    }
    let refs: Vec<(&str, &str)> = out.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    composter_data::blocks::state_from_properties(name, &refs).map_or(state, |s| s.0 as u16)
}

fn mirror_rail(v: &str, mirror: Mirror) -> String {
    let mut parts: Vec<String> = v.split('_').map(|p| mirror_dir(p, mirror)).collect();
    let s = parts.join("_");
    parts.clear();
    match s.as_str() {
        "west_east" => "east_west".into(),
        "south_north" => "north_south".into(),
        "west_north" => "north_west".into(),
        "east_north" => "north_east".into(),
        "west_south" => "south_west".into(),
        "east_south" => "south_east".into(),
        _ => s,
    }
}

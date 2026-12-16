//! Block state helpers for the feature code: names, properties (with a cache), tags and shape
//! queries on plain `u16` state ids.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use composter_data::blocks as bd;
use composter_world::BlockState;

use super::super::data::WorldgenData;
use super::super::random::RandomSource;
use super::Tags;

pub type S = u16;
pub type Pos = (i32, i32, i32);

fn gtags() -> &'static Tags {
    static T: OnceLock<Tags> = OnceLock::new();
    T.get_or_init(|| Tags::new(WorldgenData::embedded()))
}

/// Default state of the block called `name` (with or without namespace).
pub fn st(name: &str) -> S {
    let full;
    let n = if name.contains(':') {
        name
    } else {
        full = format!("minecraft:{name}");
        &full
    };
    bd::default_state(n).unwrap_or_else(|| panic!("unknown block {n}")).0 as S
}

pub fn name(s: S) -> &'static str {
    bd::name(BlockState(s as u32)).unwrap_or("minecraft:air")
}

pub fn block(s: S) -> u16 {
    bd::block_id(BlockState(s as u32)).unwrap_or(0)
}

pub fn is_air(s: S) -> bool {
    BlockState(s as u32).is_air()
}

/// Block tag set (`minecraft:leaves` or `#minecraft:leaves`).
#[allow(dead_code)]
pub fn tag(name: &str) -> Arc<HashSet<u16>> {
    gtags().tag(name)
}

type WithKey = (S, &'static str, &'static str);

thread_local! {
    static TAGCACHE: RefCell<HashMap<&'static str, Arc<HashSet<u16>>>> = RefCell::new(HashMap::new());
    static WITH: RefCell<HashMap<WithKey, S>> = RefCell::new(HashMap::new());
}

pub fn is_tag(s: S, name: &'static str) -> bool {
    let set = TAGCACHE.with(|c| c.borrow_mut().entry(name).or_insert_with(|| gtags().tag(name)).clone());
    set.contains(&block(s))
}

pub fn is(s: S, block_name: &str) -> bool {
    name(s) == block_name
}

pub fn prop(s: S, key: &str) -> Option<&'static str> {
    bd::properties(BlockState(s as u32)).find(|(k, _)| *k == key).map(|(_, v)| v)
}

pub fn has_prop(s: S, key: &str) -> bool {
    prop(s, key).is_some()
}

/// `state.setValue(key, value)`; unchanged when the property or value does not exist.
pub fn with(s: S, key: &'static str, val: &'static str) -> S {
    if let Some(r) = WITH.with(|c| c.borrow().get(&(s, key, val)).copied()) {
        return r;
    }
    let mut props: Vec<(&str, &str)> = bd::properties(BlockState(s as u32)).collect();
    let mut found = false;
    for p in props.iter_mut() {
        if p.0 == key {
            p.1 = val;
            found = true;
        }
    }
    let r = if found {
        bd::state_from_properties(name(s), &props).map(|b| b.0 as S).unwrap_or(s)
    } else {
        s
    };
    WITH.with(|c| c.borrow_mut().insert((s, key, val), r));
    r
}

const NUMS: [&str; 32] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19",
    "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31",
];

/// `setValue` with an integer value.
pub fn with_int(s: S, key: &'static str, v: i32) -> S {
    with(s, key, NUMS[v.clamp(0, 31) as usize])
}

pub fn with_bool(s: S, key: &'static str, v: bool) -> S {
    with(s, key, if v { "true" } else { "false" })
}

pub fn int_prop(s: S, key: &str) -> Option<i32> {
    prop(s, key).and_then(|v| v.parse().ok())
}

pub fn fluid_water(s: S) -> bool {
    bd::fluid(BlockState(s as u32)).is_some_and(|f| f.kind == bd::FluidKind::Water)
}

pub fn fluid_lava(s: S) -> bool {
    bd::fluid(BlockState(s as u32)).is_some_and(|f| f.kind == bd::FluidKind::Lava)
}

pub fn has_fluid(s: S) -> bool {
    bd::fluid(BlockState(s as u32)).is_some()
}

/// Source water (still water block or waterlogged block).
pub fn water_source(s: S) -> bool {
    bd::fluid(BlockState(s as u32)).is_some_and(|f| f.kind == bd::FluidKind::Water && f.is_source)
}

pub fn replaceable(s: S) -> bool {
    bd::is_replaceable(BlockState(s as u32))
}

pub fn solid(s: S) -> bool {
    bd::is_solid(BlockState(s as u32))
}

#[allow(dead_code)]
pub fn blocks_motion(s: S) -> bool {
    bd::blocks_motion(BlockState(s as u32))
}

/// `BlockState.isFaceSturdy(level, pos, direction)` from the collision boxes.
pub fn face_sturdy(s: S, dir: Dir) -> bool {
    let n = name(s);
    if n.ends_with("_leaves") {
        return false;
    }
    // `getBlockSupportShape` overrides: mud and soul sand support as full blocks, snow layers by
    // their visual height (full at 8 layers) rather than the lower collision box.
    if n == "minecraft:mud" || n == "minecraft:soul_sand" {
        return true;
    }
    if n == "minecraft:snow" && prop(s, "layers") == Some("8") {
        return true;
    }
    collision_face_full(s, dir)
}

/// `MultifaceBlock.canAttachTo`: the support shape or the collision shape covers the face. Leaves
/// have an empty support shape but a full collision box, so vines and lichen attach to them.
pub fn can_attach_multiface(s: S, dir: Dir) -> bool {
    face_sturdy(s, dir) || collision_face_full(s, dir)
}

/// `Block.isFaceFull(getCollisionShape(), direction)`.
pub fn collision_face_full(s: S, dir: Dir) -> bool {
    let boxes = bd::collision_boxes(BlockState(s as u32));
    if boxes.is_empty() {
        return false;
    }
    let eps = 1e-6;
    let (axis, at_max) = dir.axis_max();
    let mut cover = [[false; 16]; 16];
    for b in boxes {
        let (lo, hi) = match axis {
            0 => (b.min_x, b.max_x),
            1 => (b.min_y, b.max_y),
            _ => (b.min_z, b.max_z),
        };
        let touches = if at_max { hi >= 1.0 - eps } else { lo <= eps };
        if !touches {
            continue;
        }
        let (a0, a1, b0, b1) = match axis {
            0 => (b.min_y, b.max_y, b.min_z, b.max_z),
            1 => (b.min_x, b.max_x, b.min_z, b.max_z),
            _ => (b.min_x, b.max_x, b.min_y, b.max_y),
        };
        let (i0, i1) = ((a0 * 16.0 + 0.5).floor() as i32, (a1 * 16.0 - 0.5).ceil() as i32);
        let (j0, j1) = ((b0 * 16.0 + 0.5).floor() as i32, (b1 * 16.0 - 0.5).ceil() as i32);
        for row in cover.iter_mut().take(i1.min(16).max(0) as usize).skip(i0.max(0) as usize) {
            for cell in row.iter_mut().take(j1.min(16).max(0) as usize).skip(j0.max(0) as usize) {
                *cell = true;
            }
        }
    }
    cover.iter().all(|r| r.iter().all(|c| *c))
}

/// `Block.canSupportCenter(level, pos, dir)`: the collision boxes touching the `dir` face cover
/// its 2x2 pixel center (`SupportType.CENTER`); fence gates (`#unstable_bottom_center`) never
/// support from below.
pub fn center_sturdy(s: S, dir: Dir) -> bool {
    let n = name(s);
    if dir == Dir::Down && n.ends_with("_fence_gate") {
        return false;
    }
    let eps = 1e-6;
    let (axis, at_max) = dir.axis_max();
    let (lo, hi) = (7.0 / 16.0, 9.0 / 16.0);
    bd::collision_boxes(BlockState(s as u32)).iter().any(|b| {
        let (f0, f1, a0, a1, b0, b1) = match axis {
            0 => (b.min_x, b.max_x, b.min_y, b.max_y, b.min_z, b.max_z),
            1 => (b.min_y, b.max_y, b.min_x, b.max_x, b.min_z, b.max_z),
            _ => (b.min_z, b.max_z, b.min_x, b.max_x, b.min_y, b.max_y),
        };
        let touches = if at_max { f1 >= 1.0 - eps } else { f0 <= eps };
        touches && a0 <= lo + eps && a1 >= hi - eps && b0 <= lo + eps && b1 >= hi - eps
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Dir {
    pub const ALL: [Dir; 6] = [Dir::Down, Dir::Up, Dir::North, Dir::South, Dir::West, Dir::East];
    pub const HORIZONTAL: [Dir; 4] = [Dir::North, Dir::East, Dir::South, Dir::West];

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

    pub fn name(self) -> &'static str {
        match self {
            Dir::Down => "down",
            Dir::Up => "up",
            Dir::North => "north",
            Dir::South => "south",
            Dir::West => "west",
            Dir::East => "east",
        }
    }

    pub fn from_name(s: &str) -> Option<Dir> {
        Some(match s {
            "down" => Dir::Down,
            "up" => Dir::Up,
            "north" => Dir::North,
            "south" => Dir::South,
            "west" => Dir::West,
            "east" => Dir::East,
            _ => return None,
        })
    }

    /// `(axis, positive)`: axis 0 = x, 1 = y, 2 = z.
    pub fn axis_max(self) -> (u8, bool) {
        match self {
            Dir::Down => (1, false),
            Dir::Up => (1, true),
            Dir::North => (2, false),
            Dir::South => (2, true),
            Dir::West => (0, false),
            Dir::East => (0, true),
        }
    }

    pub fn clockwise(self) -> Dir {
        match self {
            Dir::North => Dir::East,
            Dir::East => Dir::South,
            Dir::South => Dir::West,
            Dir::West => Dir::North,
            o => o,
        }
    }

    pub fn counter_clockwise(self) -> Dir {
        match self {
            Dir::North => Dir::West,
            Dir::West => Dir::South,
            Dir::South => Dir::East,
            Dir::East => Dir::North,
            o => o,
        }
    }

    /// `Direction.getRandom(random)`.
    pub fn random(r: &mut impl RandomSource) -> Dir {
        Dir::ALL[r.next_int_bound(6) as usize]
    }

    /// `Direction.Plane.HORIZONTAL.getRandomDirection`.
    pub fn random_horizontal(r: &mut impl RandomSource) -> Dir {
        Dir::HORIZONTAL[r.next_int_bound(4) as usize]
    }
}

pub fn offset(p: Pos, d: Dir) -> Pos {
    let s = d.step();
    (p.0 + s.0, p.1 + s.1, p.2 + s.2)
}

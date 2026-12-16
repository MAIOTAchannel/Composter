//! Small helpers over faces, block states and the player's look direction.

use composter_data::blocks;
use composter_world::{BlockPos, BlockState, Face, Rotation};

use crate::BlockView;

pub(crate) const HORIZONTAL: [Face; 4] = [Face::North, Face::East, Face::South, Face::West];

pub(crate) fn opposite(f: Face) -> Face {
    match f {
        Face::Down => Face::Up,
        Face::Up => Face::Down,
        Face::North => Face::South,
        Face::South => Face::North,
        Face::West => Face::East,
        Face::East => Face::West,
    }
}

pub(crate) fn is_horizontal(f: Face) -> bool {
    !matches!(f, Face::Up | Face::Down)
}

/// 0 = x, 1 = y, 2 = z.
pub(crate) fn axis_index(f: Face) -> u8 {
    match f {
        Face::West | Face::East => 0,
        Face::Down | Face::Up => 1,
        Face::North | Face::South => 2,
    }
}

pub(crate) fn axis_name(f: Face) -> &'static str {
    ["x", "y", "z"][usize::from(axis_index(f))]
}

/// Clockwise when seen from above.
pub(crate) fn clockwise(f: Face) -> Face {
    match f {
        Face::North => Face::East,
        Face::East => Face::South,
        Face::South => Face::West,
        Face::West => Face::North,
        other => other,
    }
}

pub(crate) fn counter_clockwise(f: Face) -> Face {
    match f {
        Face::North => Face::West,
        Face::West => Face::South,
        Face::South => Face::East,
        Face::East => Face::North,
        other => other,
    }
}

pub(crate) fn face_name(f: Face) -> &'static str {
    match f {
        Face::Down => "down",
        Face::Up => "up",
        Face::North => "north",
        Face::South => "south",
        Face::West => "west",
        Face::East => "east",
    }
}

pub(crate) fn face_from_name(s: &str) -> Option<Face> {
    Some(match s {
        "down" => Face::Down,
        "up" => Face::Up,
        "north" => Face::North,
        "south" => Face::South,
        "west" => Face::West,
        "east" => Face::East,
        _ => return None,
    })
}

pub(crate) const ALL_FACES: [Face; 6] = [
    Face::Down,
    Face::Up,
    Face::North,
    Face::South,
    Face::West,
    Face::East,
];

pub(crate) fn step(f: Face) -> (i32, i32, i32) {
    let o = f.offset(BlockPos::new(0, 0, 0));
    (o.x, o.y, o.z)
}

pub(crate) fn offset(pos: BlockPos, f: Face) -> BlockPos {
    f.offset(pos)
}

/// Vanilla `Mth.sin` (table lookup, so the exact values at the axes match).
fn mth_sin(x: f32) -> f32 {
    const SCALE: f64 = 10430.378350470453;
    let i = ((f64::from(x) * SCALE) as i64 & 65535) as f64;
    (i / SCALE).sin() as f32
}

fn mth_cos(x: f32) -> f32 {
    const SCALE: f64 = 10430.378350470453;
    let i = ((f64::from(x) * SCALE + 16384.0) as i64 & 65535) as f64;
    (i / SCALE).sin() as f32
}

/// `Direction.fromYRot`: the horizontal direction the player faces.
pub(crate) fn horizontal_direction(rot: Rotation) -> Face {
    face_from_yaw(f64::from(rot.yaw))
}

pub(crate) fn face_from_yaw(yaw: f64) -> Face {
    match ((yaw / 90.0 + 0.5).floor() as i64) & 3 {
        0 => Face::South,
        1 => Face::West,
        2 => Face::North,
        _ => Face::East,
    }
}

/// `Direction.orderedByNearest`: all six directions, the one the player looks at most
/// directly first.
pub(crate) fn ordered_by_nearest(rot: Rotation) -> [Face; 6] {
    let k = std::f32::consts::PI / 180.0;
    let pitch = rot.pitch * k;
    let yaw = -rot.yaw * k;
    let (ps, pc) = (mth_sin(pitch), mth_cos(pitch));
    let (ys, yc) = (mth_sin(yaw), mth_cos(yaw));
    let x_pos = ys > 0.0;
    let y_pos = ps < 0.0;
    let z_pos = yc > 0.0;
    let x_yaw = if x_pos { ys } else { -ys };
    let y_mag = if y_pos { -ps } else { ps };
    let z_yaw = if z_pos { yc } else { -yc };
    let x_mag = x_yaw * pc;
    let z_mag = z_yaw * pc;
    let ax = if x_pos { Face::East } else { Face::West };
    let ay = if y_pos { Face::Up } else { Face::Down };
    let az = if z_pos { Face::South } else { Face::North };
    let (a, b, c) = if x_yaw > z_yaw {
        if y_mag > x_mag {
            (ay, ax, az)
        } else if z_mag > y_mag {
            (ax, az, ay)
        } else {
            (ax, ay, az)
        }
    } else if y_mag > z_mag {
        (ay, az, ax)
    } else if x_mag > y_mag {
        (az, ax, ay)
    } else {
        (az, ay, ax)
    };
    [a, b, c, opposite(c), opposite(b), opposite(a)]
}

/// `RotationSegment.convertToSegment(degrees)`: sixteen steps around the circle.
pub(crate) fn rotation_segment(degrees: f32) -> i32 {
    ((degrees * 16.0 / 360.0 + 0.5).floor() as i32) & 15
}

// ---- block states ----

pub(crate) fn prop(s: BlockState, key: &str) -> Option<&'static str> {
    blocks::properties(s)
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

pub(crate) fn has_prop(s: BlockState, key: &str) -> bool {
    blocks::properties(s).any(|(k, _)| k == key)
}

pub(crate) fn flag(s: BlockState, key: &str) -> bool {
    prop(s, key) == Some("true")
}

pub(crate) fn int_prop(s: BlockState, key: &str) -> Option<i32> {
    prop(s, key)?.parse().ok()
}

pub(crate) fn face_prop(s: BlockState, key: &str) -> Option<Face> {
    face_from_name(prop(s, key)?)
}

/// `s` with the given properties changed; unchanged when the block lacks one of them.
pub(crate) fn with(s: BlockState, changes: &[(&str, &str)]) -> BlockState {
    let Some(name) = blocks::name(s) else {
        return s;
    };
    let mut all: Vec<(&str, &str)> = blocks::properties(s).collect();
    for (k, v) in changes {
        match all.iter_mut().find(|(key, _)| key == k) {
            Some(entry) => entry.1 = v,
            None => return s,
        }
    }
    blocks::state_from_properties(name, &all).unwrap_or(s)
}

pub(crate) fn with_bool(s: BlockState, key: &str, v: bool) -> BlockState {
    with(s, &[(key, if v { "true" } else { "false" })])
}

pub(crate) fn with_face(s: BlockState, key: &str, f: Face) -> BlockState {
    with(s, &[(key, face_name(f))])
}

pub(crate) fn block_of(s: BlockState) -> Option<u16> {
    blocks::block_id(s)
}

pub(crate) fn same_block(a: BlockState, b: BlockState) -> bool {
    block_of(a).is_some() && block_of(a) == block_of(b)
}

pub(crate) fn name(s: BlockState) -> &'static str {
    blocks::name(s).unwrap_or("")
}

/// Java class test (`instanceof`), e.g. `is_a(s, "StairBlock")`.
pub(crate) fn is_a(s: BlockState, class: &str) -> bool {
    block_of(s).is_some_and(|b| blocks::block_is_a(b, class))
}

pub(crate) fn has_tag(s: BlockState, tag: &str) -> bool {
    composter_data::tags::block_has_tag(s, tag)
}

pub(crate) fn is_water_source(s: BlockState) -> bool {
    blocks::fluid(s).is_some_and(|f| f.kind == blocks::FluidKind::Water && f.is_source)
}

/// The state at `pos`, air where nothing is loaded.
pub(crate) fn get(view: &dyn BlockView, pos: BlockPos) -> BlockState {
    view.block(pos).unwrap_or(BlockState::AIR)
}

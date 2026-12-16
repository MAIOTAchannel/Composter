//! Connection shapes (fences, walls, panes, stairs, gates, snowy grass) and the
//! per-neighbour state update (`updateShape`).

use composter_world::{BlockPos, BlockState, Face};

use crate::BlockView;
use crate::support::{
    Mask, Support, attachment_full, bell_attachment_direction, can_survive, collision_face_mask,
    connection_exception, sturdy, survival_depends_on, vine_supports,
};
use crate::util::{
    ALL_FACES, HORIZONTAL, axis_index, clockwise, counter_clockwise, face_name, face_prop, flag,
    get, has_prop, has_tag, is_a, is_horizontal, name, offset, opposite, prop, same_block, with, with_bool,
    with_face,
};

fn gate_connects(n: BlockState, toward_neighbour_face: Face) -> bool {
    is_a(n, "FenceGateBlock")
        && face_prop(n, "facing")
            .is_some_and(|f| axis_index(f) == axis_index(clockwise(toward_neighbour_face)))
}

/// Does `s` (a fence, pane/bars or wall at `pos`) connect towards `dir`?
fn side_connects(view: &dyn BlockView, pos: BlockPos, s: BlockState, dir: Face) -> bool {
    let n = get(view, offset(pos, dir));
    let face = opposite(dir);
    let solid = sturdy(n, face, Support::Full);
    let plain = !connection_exception(n) && solid;
    if is_a(s, "FenceBlock") {
        let same_fence =
            has_tag(n, "fences") && has_tag(n, "wooden_fences") == has_tag(s, "wooden_fences");
        plain || same_fence || gate_connects(n, face)
    } else if is_a(s, "WallBlock") {
        has_tag(n, "walls") || plain || is_a(n, "IronBarsBlock") || gate_connects(n, face)
    } else {
        plain || is_a(n, "IronBarsBlock") || has_tag(n, "walls")
    }
}

fn bool_str(b: bool) -> &'static str {
    if b { "true" } else { "false" }
}

fn mask_pixels(x: std::ops::Range<usize>, z: std::ops::Range<usize>) -> Mask {
    let mut m = [0u16; 16];
    for r in z {
        for c in x.clone() {
            m[r] |= 1 << c;
        }
    }
    m
}

fn covered(above: &Mask, test: &Mask) -> bool {
    above.iter().zip(test).all(|(a, t)| a & t == *t)
}

fn wall_arm_test(dir: Face) -> Mask {
    match dir {
        Face::North => mask_pixels(7..9, 0..9),
        Face::South => mask_pixels(7..9, 7..16),
        Face::West => mask_pixels(0..9, 7..9),
        _ => mask_pixels(7..16, 7..9),
    }
}

fn wall_side_value(connects: bool, above: &Mask, dir: Face) -> &'static str {
    if !connects {
        "none"
    } else if covered(above, &wall_arm_test(dir)) {
        "tall"
    } else {
        "low"
    }
}

/// `WallBlock.updateShape(level, state, topPos, topNeighbour, n, e, s, w)`.
fn wall_shape(s: BlockState, top: BlockState, conn: [bool; 4]) -> BlockState {
    let above = collision_face_mask(top, Face::Down);
    let mut sides = [""; 4];
    for (i, d) in HORIZONTAL.iter().enumerate() {
        sides[i] = wall_side_value(conn[i], &above, *d);
    }
    let post = wall_post(top, &above, &sides);
    with(
        s,
        &[
            ("north", sides[0]),
            ("east", sides[1]),
            ("south", sides[2]),
            ("west", sides[3]),
            ("up", bool_str(post)),
        ],
    )
}

fn wall_post(top: BlockState, above: &Mask, sides: &[&str; 4]) -> bool {
    if is_a(top, "WallBlock") && flag(top, "up") {
        return true;
    }
    let none = sides.map(|v| v == "none");
    let (n, e, s, w) = (none[0], none[1], none[2], none[3]);
    if (n && s && w && e) || n != s || w != e {
        return true;
    }
    let tall = |v: &str| v == "tall";
    if (tall(sides[0]) && tall(sides[2])) || (tall(sides[1]) && tall(sides[3])) {
        return false;
    }
    has_tag(top, "wall_post_override") || covered(above, &mask_pixels(7..9, 7..9))
}

fn wall_connections(view: &dyn BlockView, pos: BlockPos, s: BlockState) -> [bool; 4] {
    HORIZONTAL.map(|d| side_connects(view, pos, s, d))
}

/// State of a fence, pane, bars or wall freshly placed at `pos` (all four sides).
pub(crate) fn connected_state(view: &dyn BlockView, pos: BlockPos, s: BlockState) -> BlockState {
    if is_a(s, "WallBlock") {
        let top = get(view, offset(pos, Face::Up));
        return wall_shape(s, top, wall_connections(view, pos, s));
    }
    let c = wall_connections(view, pos, s);
    with(
        s,
        &[
            ("north", bool_str(c[0])),
            ("east", bool_str(c[1])),
            ("south", bool_str(c[2])),
            ("west", bool_str(c[3])),
        ],
    )
}

fn wall_connected_now(s: BlockState, dir: Face) -> bool {
    prop(s, face_name(dir)).is_some_and(|v| v != "none")
}

// ---- stairs ----

fn is_stairs(s: BlockState) -> bool {
    is_a(s, "StairBlock")
}

fn can_take_shape(view: &dyn BlockView, pos: BlockPos, s: BlockState, neighbour: Face) -> bool {
    let n = get(view, offset(pos, neighbour));
    !is_stairs(n)
        || face_prop(n, "facing") != face_prop(s, "facing")
        || prop(n, "half") != prop(s, "half")
}

/// `StairBlock.getStairsShape`.
pub(crate) fn stairs_shape(view: &dyn BlockView, pos: BlockPos, s: BlockState) -> &'static str {
    let Some(facing) = face_prop(s, "facing") else {
        return "straight";
    };
    let half = prop(s, "half");
    let behind = get(view, offset(pos, facing));
    if is_stairs(behind)
        && prop(behind, "half") == half
        && let Some(bf) = face_prop(behind, "facing")
        && axis_index(bf) != axis_index(facing)
        && can_take_shape(view, pos, s, opposite(bf))
    {
        return if bf == counter_clockwise(facing) {
            "outer_left"
        } else {
            "outer_right"
        };
    }
    let front = get(view, offset(pos, opposite(facing)));
    if is_stairs(front)
        && prop(front, "half") == half
        && let Some(ff) = face_prop(front, "facing")
        && axis_index(ff) != axis_index(facing)
        && can_take_shape(view, pos, s, ff)
    {
        return if ff == counter_clockwise(facing) {
            "inner_left"
        } else {
            "inner_right"
        };
    }
    "straight"
}

// ---- misc ----

pub(crate) fn snowy_for(above: BlockState) -> bool {
    has_tag(above, "snow")
}

pub(crate) fn note_block_instrument(
    view: &dyn BlockView,
    pos: BlockPos,
    s: BlockState,
) -> BlockState {
    let above = crate::placement_facts::note_instrument(get(view, offset(pos, Face::Up)));
    let below = crate::placement_facts::note_instrument(get(view, offset(pos, Face::Down)));
    let is_head = |instrument| {
        matches!(
            instrument,
            "zombie"
                | "skeleton"
                | "creeper"
                | "dragon"
                | "wither_skeleton"
                | "piglin"
                | "custom_head"
        )
    };
    let instrument = if is_head(above) {
        above
    } else if is_head(below) {
        "harp"
    } else {
        below
    };
    with(s, &[("instrument", instrument)])
}

fn is_wallish_state(view: &dyn BlockView, pos: BlockPos) -> bool {
    has_tag(get(view, pos), "walls")
}

/// `in_wall` of a gate freshly placed at `pos` facing `facing` (placement uses the
/// player's direction, not yet the state's).
pub(crate) fn placed_gate_in_wall(view: &dyn BlockView, pos: BlockPos, facing: Face) -> bool {
    let (a, b) = if axis_index(facing) == 2 {
        (Face::West, Face::East)
    } else {
        (Face::North, Face::South)
    };
    is_wallish_state(view, offset(pos, a)) || is_wallish_state(view, offset(pos, b))
}

/// The state block `pos` (currently `s`) takes after its neighbour in direction `from`
/// changed, or `None` when it cannot survive and pops off.
/// `TripWireBlock.shouldConnectTo`: a hook facing the string, or more string.
pub(crate) fn tripwire_connects(neighbour: BlockState, direction: Face) -> bool {
    if name(neighbour) == "minecraft:tripwire_hook" {
        face_prop(neighbour, "facing") == Some(opposite(direction))
    } else {
        name(neighbour) == "minecraft:tripwire"
    }
}

pub(crate) fn update_shape(
    view: &dyn BlockView,
    pos: BlockPos,
    s: BlockState,
    from: Face,
) -> Option<BlockState> {
    let n = get(view, offset(pos, from));
    if is_a(s, "TripWireBlock") {
        return Some(if is_horizontal(from) {
            with_bool(s, face_name(from), tripwire_connects(n, from))
        } else {
            s
        });
    }
    if name(s) == "minecraft:fire" {
        return crate::interact::fire_shape(view, pos, s);
    }
    if name(s) == "minecraft:soul_fire" {
        let below = get(view, offset(pos, Face::Down));
        return has_tag(below, "soul_fire_base_blocks").then_some(s);
    }
    if is_a(s, "MultifaceBlock") {
        let next = if flag(s, face_name(from)) && !attachment_full(view, pos, from) {
            with_bool(s, face_name(from), false)
        } else {
            s
        };
        return ALL_FACES
            .iter()
            .any(|&dir| flag(next, face_name(dir)))
            .then_some(next);
    }
    if is_a(s, "VineBlock") && from != Face::Down {
        let mut next = s;
        for f in ALL_FACES {
            if flag(s, face_name(f)) && !vine_supports(view, pos, s, f) {
                next = with_bool(next, face_name(f), false);
            }
        }
        return ALL_FACES
            .iter()
            .any(|&dir| flag(next, face_name(dir)))
            .then_some(next);
    }
    if is_a(s, "BellBlock") {
        let direction = bell_attachment_direction(s);
        if let Some(facing) = face_prop(s, "facing")
            && axis_index(from) == axis_index(facing)
        {
            let attachment = prop(s, "attachment");
            if attachment == Some("double_wall") && !sturdy(n, from, Support::Full) {
                return Some(with_face(
                    with(s, &[("attachment", "single_wall")]),
                    "facing",
                    opposite(from),
                ));
            }
            if attachment == Some("single_wall")
                && direction == Some(opposite(from))
                && sturdy(n, facing, Support::Full)
            {
                return Some(with(s, &[("attachment", "double_wall")]));
            }
        }
    }
    // Double blocks: the other half must still be there.
    if is_a(s, "DoorBlock") || is_a(s, "DoublePlantBlock") {
        let lower = prop(s, "half") == Some("lower");
        if axis_index(from) == 1 && lower == (from == Face::Up) {
            let partner_ok = if is_a(s, "DoorBlock") {
                is_a(n, "DoorBlock") && prop(n, "half") != prop(s, "half")
            } else {
                same_block(n, s) && prop(n, "half") != prop(s, "half")
            };
            if !partner_ok {
                return None;
            }
            // A door copies the state of its other half (so that both open together).
            return Some(if is_a(s, "DoorBlock") {
                with(n, &[("half", prop(s, "half").unwrap_or("lower"))])
            } else {
                s
            });
        }
        if lower && from == Face::Down && !can_survive(view, pos, s) {
            return None;
        }
        return Some(s);
    }
    if is_a(s, "BedBlock") || is_a(s, "AbstractBedBlock") {
        let (Some(part), Some(facing)) = (prop(s, "part"), face_prop(s, "facing")) else {
            return Some(s);
        };
        let toward = if part == "foot" {
            facing
        } else {
            opposite(facing)
        };
        if from == toward {
            return if same_block(n, s) && prop(n, "part") != Some(part) {
                Some(with(
                    s,
                    &[("occupied", prop(n, "occupied").unwrap_or("false"))],
                ))
            } else {
                None
            };
        }
        return Some(s);
    }
    if is_a(s, "MossyCarpetBlock") {
        return crate::bonemeal::moss_carpet_shape(view, pos, s);
    }
    // A dripstone that loses its base is not removed here: it schedules a tick and breaks or falls
    // (SpeleothemBlock.updateShape).
    if survival_depends_on(s, from) && !is_a(s, "SpeleothemBlock") && !can_survive(view, pos, s) {
        return None;
    }
    if is_a(s, "ChorusPlantBlock") {
        return Some(crate::place::chorus_shape(view, pos, s));
    }
    if is_a(s, "NoteBlock") && matches!(from, Face::Up | Face::Down) {
        return Some(note_block_instrument(view, pos, s));
    }
    if is_a(s, "ScaffoldingBlock") {
        return Some(crate::place::scaffolding_shape(view, pos, s));
    }
    if is_a(s, "HangingMossBlock") && from == Face::Down {
        return Some(with_bool(s, "tip", !same_block(s, n)));
    }
    if is_a(s, "BigDripleafBlock") && from == Face::Up && same_block(s, n) {
        let stem = composter_data::blocks::default_state("minecraft:big_dripleaf_stem")?;
        let stem = with_face(stem, "facing", face_prop(s, "facing")?);
        return Some(with_bool(stem, "waterlogged", flag(s, "waterlogged")));
    }
    if is_a(s, "SpeleothemBlock") && matches!(from, Face::Up | Face::Down) {
        return Some(crate::place::speleothem_shape(
            view,
            pos,
            s,
            prop(s, "thickness") == Some("tip_merge"),
        ));
    }
    let horizontal = axis_index(from) != 1;
    let mut out = s;
    if is_a(s, "FenceBlock") || (is_a(s, "IronBarsBlock") && !is_a(s, "WallBlock")) {
        if horizontal {
            let c = side_connects(view, pos, s, from);
            out = with(s, &[(face_name(from), bool_str(c))]);
        }
    } else if is_a(s, "WallBlock") {
        out = match from {
            Face::Down => s,
            Face::Up => {
                let c = HORIZONTAL.map(|d| wall_connected_now(s, d));
                wall_shape(s, n, c)
            }
            _ => {
                let mut c = HORIZONTAL.map(|d| wall_connected_now(s, d));
                let i = HORIZONTAL.iter().position(|d| *d == from).unwrap_or(0);
                c[i] = side_connects(view, pos, s, from);
                let top = get(view, offset(pos, Face::Up));
                wall_shape(s, top, c)
            }
        };
    } else if is_a(s, "StairBlock") {
        if horizontal {
            out = with(s, &[("shape", stairs_shape(view, pos, s))]);
        }
    } else if has_prop(s, "snowy") && is_a(s, "SnowyBlock") {
        if from == Face::Up {
            out = with_bool(s, "snowy", snowy_for(n));
        }
    } else if is_a(s, "FenceGateBlock")
        && let Some(facing) = face_prop(s, "facing")
        && axis_index(clockwise(facing)) == axis_index(from)
    {
        let in_wall =
            has_tag(n, "walls") || has_tag(get(view, offset(pos, opposite(from))), "walls");
        out = with_bool(s, "in_wall", in_wall);
    }
    Some(out)
}

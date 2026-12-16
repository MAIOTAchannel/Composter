//! Bone meal on blocks with a `BonemealableBlock` rule of their own in this crate: glow lichen
//! (`MultifaceSpreader`) and pale moss carpet (`MossyCarpetBlock`). Derived from vanilla 26.3
//! `GlowLichenBlock`, `MultifaceSpreader`, `MultifaceBlock` and `MossyCarpetBlock`.

use composter_data::blocks;
use composter_world::{BlockPos, BlockState, Face};

use crate::BlockView;
use crate::support::{attachment_full, can_survive};
use crate::util::{
    ALL_FACES, HORIZONTAL, axis_index, face_name, flag, get, is_a, is_water_source, name, offset,
    opposite, prop, same_block, with, with_bool,
};

const PALE_MOSS_CARPET: &str = "minecraft:pale_moss_carpet";

/// Source of `RandomSource.nextInt(bound)`.
pub type NextInt<'a> = &'a mut dyn FnMut(u32) -> u32;

/// The changes bone meal makes at `pos` (`BonemealableBlock.performBonemeal`), or `None` when
/// the block there is not a valid target (`isValidBonemealTarget`), so nothing is used up.
pub(crate) fn bonemeal(
    view: &dyn BlockView,
    pos: BlockPos,
    random: NextInt,
) -> Option<Vec<(BlockPos, BlockState)>> {
    let state = view.block(pos)?;
    if is_a(state, "GlowLichenBlock") {
        if !ALL_FACES
            .iter()
            .any(|&face| spread_toward_any(view, state, pos, opposite(face)))
        {
            return None;
        }
        return Some(spread_from_random_face(view, state, pos, random));
    }
    if name(state) == PALE_MOSS_CARPET {
        if !flag(state, "bottom") {
            return None;
        }
        let topper = moss_topper(view, pos, &mut || true);
        return (!topper.is_air()).then(|| vec![(offset(pos, Face::Up), topper)]);
    }
    None
}

// ---- multiface spreading ----

#[derive(Clone, Copy)]
struct SpreadPos {
    pos: BlockPos,
    face: Face,
}

/// `SpreadType.getSpreadPos` for the three default types, in order.
fn spread_candidates(pos: BlockPos, spread: Face, from: Face) -> [SpreadPos; 3] {
    [
        SpreadPos { pos, face: spread },
        SpreadPos {
            pos: offset(pos, spread),
            face: from,
        },
        SpreadPos {
            pos: offset(offset(pos, spread), from),
            face: opposite(spread),
        },
    ]
}

/// `DefaultSpreaderConfig.canSpreadInto` for `block` (the spreading block's own state).
fn can_spread_into(view: &dyn BlockView, block: BlockState, target: SpreadPos) -> bool {
    let existing = get(view, target.pos);
    let replaceable = existing.is_air()
        || same_block(existing, block)
        || (name(existing) == "minecraft:water" && is_water_source(existing));
    replaceable && valid_for_placement(view, block, existing, target)
}

/// `MultifaceBlock.isValidStateForPlacement`.
fn valid_for_placement(
    view: &dyn BlockView,
    block: BlockState,
    old: BlockState,
    target: SpreadPos,
) -> bool {
    (!same_block(old, block) || !flag(old, face_name(target.face)))
        && attachment_full(view, target.pos, target.face)
}

/// `MultifaceSpreader.getSpreadFromFaceTowardDirection`.
fn spread_target(
    view: &dyn BlockView,
    state: BlockState,
    pos: BlockPos,
    from: Face,
    toward: Face,
) -> Option<SpreadPos> {
    if axis_index(toward) == axis_index(from) {
        return None;
    }
    if !(flag(state, face_name(from)) && !flag(state, face_name(toward))) {
        return None;
    }
    spread_candidates(pos, toward, from)
        .into_iter()
        .find(|&candidate| can_spread_into(view, state, candidate))
}

fn spread_toward_any(view: &dyn BlockView, state: BlockState, pos: BlockPos, from: Face) -> bool {
    ALL_FACES
        .iter()
        .any(|&toward| spread_target(view, state, pos, from, toward).is_some())
}

/// `Direction.allShuffled`: `Util.shuffle` over the direction order of vanilla.
fn shuffled(random: NextInt) -> [Face; 6] {
    let mut faces = ALL_FACES;
    for i in (2..=faces.len()).rev() {
        let swap_to = random(i as u32) as usize;
        faces.swap(i - 1, swap_to);
    }
    faces
}

/// `MultifaceBlock.getStateForPlacement(oldState, level, pos, direction)` for `block`.
fn multiface_state(
    view: &dyn BlockView,
    block: BlockState,
    target: SpreadPos,
) -> Option<BlockState> {
    let old = get(view, target.pos);
    if !valid_for_placement(view, block, old, target) {
        return None;
    }
    let base = if same_block(old, block) {
        old
    } else if is_water_source(old) {
        with_bool(default_of(block), "waterlogged", true)
    } else {
        default_of(block)
    };
    Some(with_bool(base, face_name(target.face), true))
}

fn default_of(block: BlockState) -> BlockState {
    blocks::default_state(name(block)).unwrap_or(block)
}

/// `spreadFromRandomFaceTowardRandomDirection`.
fn spread_from_random_face(
    view: &dyn BlockView,
    state: BlockState,
    pos: BlockPos,
    random: NextInt,
) -> Vec<(BlockPos, BlockState)> {
    for from in shuffled(random) {
        if !flag(state, face_name(from)) {
            continue;
        }
        for toward in shuffled(random) {
            let Some(target) = spread_target(view, state, pos, from, toward) else {
                continue;
            };
            if let Some(placed) = multiface_state(view, state, target) {
                return vec![(target.pos, placed)];
            }
        }
    }
    Vec::new()
}

// ---- pale moss carpet ----

fn has_faces(state: BlockState) -> bool {
    flag(state, "bottom")
        || HORIZONTAL
            .iter()
            .any(|&d| prop(state, face_name(d)) != Some("none"))
}

/// `MossyCarpetBlock.getUpdatedState`: the sides of `state` at `pos`.
pub(crate) fn moss_carpet_sides(
    view: &dyn BlockView,
    pos: BlockPos,
    mut state: BlockState,
    create_sides: bool,
) -> BlockState {
    let create_sides = create_sides || flag(state, "bottom");
    for dir in HORIZONTAL {
        let key = face_name(dir);
        let mut side = if attachment_full(view, pos, dir) {
            if create_sides {
                "low"
            } else {
                prop(state, key).unwrap_or("none")
            }
        } else {
            "none"
        };
        if side == "low" {
            let above = get(view, offset(pos, Face::Up));
            if name(above) == PALE_MOSS_CARPET
                && prop(above, key) != Some("none")
                && !flag(above, "bottom")
            {
                side = "tall";
            }
            if !flag(state, "bottom") {
                let below = get(view, offset(pos, Face::Down));
                if name(below) == PALE_MOSS_CARPET && prop(below, key) == Some("none") {
                    side = "none";
                }
            }
        }
        state = with(state, &[(key, side)]);
    }
    state
}

/// `MossyCarpetBlock.updateShape` for the neighbour update of `state` at `pos`.
pub(crate) fn moss_carpet_shape(
    view: &dyn BlockView,
    pos: BlockPos,
    state: BlockState,
) -> Option<BlockState> {
    if !can_survive(view, pos, state) {
        return None;
    }
    let updated = moss_carpet_sides(view, pos, state, false);
    has_faces(updated).then_some(updated)
}

/// `MossyCarpetBlock.createTopperWithSideChance`; air when no topper can be placed.
pub(crate) fn moss_topper(
    view: &dyn BlockView,
    pos: BlockPos,
    side_survives: &mut dyn FnMut() -> bool,
) -> BlockState {
    let above_pos = offset(pos, Face::Up);
    let previous = get(view, above_pos);
    let is_carpet = name(previous) == PALE_MOSS_CARPET;
    if !((!is_carpet || !flag(previous, "bottom"))
        && (is_carpet || blocks::is_replaceable(previous)))
    {
        return BlockState::AIR;
    }
    let Some(carpet) = blocks::default_state(PALE_MOSS_CARPET) else {
        return BlockState::AIR;
    };
    let mut topper = moss_carpet_sides(view, above_pos, with_bool(carpet, "bottom", false), true);
    for dir in HORIZONTAL {
        let key = face_name(dir);
        if prop(topper, key) != Some("none") && !side_survives() {
            topper = with(topper, &[(key, "none")]);
        }
    }
    if has_faces(topper) && topper != previous {
        topper
    } else {
        BlockState::AIR
    }
}

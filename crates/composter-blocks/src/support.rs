//! Face coverage of block shapes ("sturdy" faces) and the `canSurvive` rules.

use composter_data::blocks;
use composter_world::{BlockPos, BlockState, Face};

use crate::BlockView;
use crate::util::{
    ALL_FACES, HORIZONTAL, face_name, face_prop, flag, get, has_tag, int_prop, is_a, name, offset,
    opposite, prop, same_block,
};

/// Which part of a face must be covered to count as support (vanilla `SupportType`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Support {
    Full,
    /// The 2x2 pixel centre.
    Center,
    /// Everything except the 12x12 pixel centre.
    Rigid,
}

/// 16x16 pixels of a face; `rows[r]` bit `c` is the pixel at (c, r). For up/down faces
/// the pixel is (x, z), for north/south (x, y), for west/east (z, y).
pub(crate) type Mask = [u16; 16];

pub(crate) const FULL: Mask = [0xFFFF; 16];

const EPS: f64 = 1e-6;

fn covers(lo: f64, hi: f64, i: usize) -> bool {
    let c = (i as f64 + 0.5) / 16.0;
    lo <= c && c <= hi
}

/// The cross-section of the block's support shape at its `face`.
pub(crate) fn face_mask(s: BlockState, face: Face) -> Mask {
    if is_a(s, "LeavesBlock") || (is_a(s, "FenceGateBlock") && flag(s, "open")) {
        return [0; 16];
    }
    if is_a(s, "MudBlock") || is_a(s, "SoulSandBlock") || is_a(s, "ShulkerBoxBlock") {
        return FULL;
    }
    let snow_box;
    let boxes: &[blocks::Aabb] = if is_a(s, "SnowLayerBlock") {
        let h = f64::from(int_prop(s, "layers").unwrap_or(1)) * 2.0 / 16.0;
        snow_box = [blocks::Aabb {
            min_x: 0.0,
            min_y: 0.0,
            min_z: 0.0,
            max_x: 1.0,
            max_y: h,
            max_z: 1.0,
        }];
        &snow_box
    } else {
        blocks::collision_boxes(s)
    };
    let mut mask = [0u16; 16];
    for b in boxes {
        // Does the box contain the slice just inside the face?
        let (touches, a_lo, a_hi, b_lo, b_hi) = match face {
            Face::Down => (
                b.min_y <= EPS && b.max_y > EPS,
                b.min_x,
                b.max_x,
                b.min_z,
                b.max_z,
            ),
            Face::Up => (
                b.max_y >= 1.0 - EPS && b.min_y < 1.0,
                b.min_x,
                b.max_x,
                b.min_z,
                b.max_z,
            ),
            Face::North => (
                b.min_z <= EPS && b.max_z > EPS,
                b.min_x,
                b.max_x,
                b.min_y,
                b.max_y,
            ),
            Face::South => (
                b.max_z >= 1.0 - EPS && b.min_z < 1.0,
                b.min_x,
                b.max_x,
                b.min_y,
                b.max_y,
            ),
            Face::West => (
                b.min_x <= EPS && b.max_x > EPS,
                b.min_z,
                b.max_z,
                b.min_y,
                b.max_y,
            ),
            Face::East => (
                b.max_x >= 1.0 - EPS && b.min_x < 1.0,
                b.min_z,
                b.max_z,
                b.min_y,
                b.max_y,
            ),
        };
        if !touches {
            continue;
        }
        for (r, row) in mask.iter_mut().enumerate() {
            if !covers(b_lo, b_hi, r) {
                continue;
            }
            for c in 0..16 {
                if covers(a_lo, a_hi, c) {
                    *row |= 1 << c;
                }
            }
        }
    }
    mask
}

fn need(kind: Support) -> Mask {
    match kind {
        Support::Full => FULL,
        Support::Center => {
            let mut m = [0u16; 16];
            m[7] = 0b1_1000_0000;
            m[8] = 0b1_1000_0000;
            m
        }
        Support::Rigid => {
            let mut m = [0u16; 16];
            for (r, row) in m.iter_mut().enumerate() {
                *row = if !(2..14).contains(&r) {
                    0xFFFF
                } else {
                    0b1100_0000_0000_0011
                };
            }
            m
        }
    }
}

pub(crate) fn mask_covers(have: &Mask, need: &Mask) -> bool {
    have.iter().zip(need).all(|(h, n)| h & n == *n)
}

/// `BlockState.isFaceSturdy(level, pos, face, type)`.
pub(crate) fn sturdy(s: BlockState, face: Face, kind: Support) -> bool {
    if s.is_air() {
        return false;
    }
    if kind == Support::Full && blocks::is_solid_full_cube(s) && !is_a(s, "LeavesBlock") {
        return true;
    }
    mask_covers(&face_mask(s, face), &need(kind))
}

/// `Block.canSupportCenter`.
fn can_support_center(s: BlockState, face: Face) -> bool {
    if face == Face::Down && has_tag(s, "unstable_bottom_center") {
        return false;
    }
    sturdy(s, face, Support::Center)
}

/// `Block.isExceptionForConnection`.
pub(crate) fn connection_exception(s: BlockState) -> bool {
    is_a(s, "LeavesBlock")
        || matches!(
            name(s),
            "minecraft:barrier"
                | "minecraft:carved_pumpkin"
                | "minecraft:jack_o_lantern"
                | "minecraft:melon"
                | "minecraft:pumpkin"
        )
        || has_tag(s, "shulker_boxes")
}

/// Support offered by the block at `pos` towards `face` of that block.
fn neighbour_sturdy(view: &dyn BlockView, pos: BlockPos, face: Face) -> bool {
    sturdy(get(view, pos), face, Support::Full)
}

pub(crate) fn attachment_full(view: &dyn BlockView, pos: BlockPos, direction: Face) -> bool {
    let support = get(view, offset(pos, direction));
    let face = opposite(direction);
    sturdy(support, face, Support::Full) || collision_face_mask(support, face) == FULL
}

pub(crate) fn vine_supports(
    view: &dyn BlockView,
    pos: BlockPos,
    vine: BlockState,
    direction: Face,
) -> bool {
    direction != Face::Down
        && (attachment_full(view, pos, direction)
            || (direction != Face::Up && {
                let above = get(view, offset(pos, Face::Up));
                same_block(above, vine) && flag(above, face_name(direction))
            }))
}

pub(crate) fn bell_attachment_direction(s: BlockState) -> Option<Face> {
    match prop(s, "attachment")? {
        "floor" => Some(Face::Down),
        "ceiling" => Some(Face::Up),
        _ => face_prop(s, "facing"),
    }
}

/// The block (as a state) a plant of `s` stands on is acceptable (`mayPlaceOn`).
fn may_place_on(view: &dyn BlockView, below_pos: BlockPos, s: BlockState) -> bool {
    let below = get(view, below_pos);
    let n = name(s);
    let tag_for = |tag: &str| has_tag(below, tag);
    let above_fluid_empty = || blocks::fluid(get(view, offset(below_pos, Face::Up))).is_none();
    let is_water = |p: BlockPos| {
        blocks::fluid(get(view, p)).is_some_and(|f| f.kind == blocks::FluidKind::Water)
    };
    if is_a(s, "AzaleaBlock") {
        tag_for("supports_azalea")
    } else if is_a(s, "CropBlock") || is_a(s, "PitcherCropBlock") {
        tag_for("supports_crops")
    } else if is_a(s, "DryVegetationBlock") {
        tag_for("supports_dry_vegetation")
    } else if is_a(s, "LilyPadBlock") {
        (is_water(below_pos) || tag_for("supports_lily_pad")) && above_fluid_empty()
    } else if is_a(s, "NetherFungusBlock") || is_a(s, "NetherRootsBlock") {
        let tag = format!("supports_{}", n.trim_start_matches("minecraft:"));
        has_tag(below, &tag)
    } else if is_a(s, "NetherSproutsBlock") {
        tag_for("supports_nether_sprouts")
    } else if is_a(s, "NetherWartBlock") {
        tag_for("supports_nether_wart")
    } else if is_a(s, "MangrovePropaguleBlock") {
        tag_for("supports_mangrove_propagule")
    } else if is_a(s, "SeaPickleBlock") {
        face_mask(below, Face::Up).iter().any(|r| *r != 0) || sturdy(below, Face::Up, Support::Full)
    } else if is_a(s, "SeagrassBlock") || is_a(s, "TallSeagrassBlock") {
        sturdy(below, Face::Up, Support::Full) && !tag_for("cannot_support_seagrass")
    } else if is_a(s, "StemBlock") || is_a(s, "AttachedStemBlock") {
        name(below) == "minecraft:farmland"
    } else if is_a(s, "WitherRoseBlock") {
        tag_for("supports_wither_rose")
    } else if is_a(s, "CactusFlowerBlock") {
        tag_for("support_override_cactus_flower") || sturdy(below, Face::Up, Support::Center)
    } else if is_a(s, "SmallDripleafBlock") {
        tag_for("supports_small_dripleaf")
            || (blocks::fluid(get(view, offset(below_pos, Face::Up)))
                .is_some_and(|f| f.kind == blocks::FluidKind::Water && f.is_source)
                && tag_for("supports_vegetation"))
    } else if is_a(s, "MushroomBlock") {
        tag_for("overrides_mushroom_light_requirement")
            || (view.raw_brightness(offset(below_pos, Face::Up)) < 13
                && blocks::is_solid_full_cube(below))
    } else {
        tag_for("supports_vegetation")
    }
}

/// True when the direction `from` matters for the survival of `s`; vanilla only re-checks
/// support when the neighbour in that direction changes.
pub(crate) fn survival_depends_on(s: BlockState, from: Face) -> bool {
    if is_a(s, "WallTorchBlock")
        || is_a(s, "RedstoneWallTorchBlock")
        || is_a(s, "WallSignBlock")
        || is_a(s, "WallBannerBlock")
        || is_a(s, "BaseCoralWallFanBlock")
        || is_a(s, "AmethystClusterBlock")
        || is_a(s, "LadderBlock")
        || is_a(s, "CocoaBlock")
        || is_a(s, "TripWireHookBlock")
    {
        let facing = face_prop(s, "facing");
        return match facing {
            Some(f) if is_a(s, "CocoaBlock") => f == from,
            Some(f) if is_a(s, "AmethystClusterBlock") => opposite(f) == from,
            Some(f) => opposite(f) == from,
            None => true,
        };
    }
    if is_a(s, "FaceAttachedHorizontalDirectionalBlock") {
        return attached_direction(s).is_some_and(|d| d == from);
    }
    if is_a(s, "ShelfMushroomBlock") {
        return face_prop(s, "facing").is_some_and(|f| opposite(f) == from);
    }
    if is_a(s, "HangingRootsBlock") || is_a(s, "HangingMossBlock") {
        return from == Face::Up;
    }
    if is_a(s, "GrowingPlantBlock") {
        let downward = matches!(
            name(s),
            "minecraft:cave_vines"
                | "minecraft:cave_vines_plant"
                | "minecraft:weeping_vines"
                | "minecraft:weeping_vines_plant"
        );
        return from == if downward { Face::Up } else { Face::Down };
    }
    if is_a(s, "BigDripleafBlock") {
        return from == Face::Down;
    }
    if is_a(s, "BellBlock") {
        return prop(s, "attachment") != Some("double_wall")
            && bell_attachment_direction(s) == Some(from);
    }
    if is_a(s, "SpeleothemBlock") {
        return face_prop(s, "vertical_direction").is_some_and(|f| opposite(f) == from);
    }
    true
}

/// Direction of the block a lever/button/grindstone is attached to.
pub(crate) fn attached_direction(s: BlockState) -> Option<Face> {
    Some(match prop(s, "face")? {
        "ceiling" => Face::Up,
        "floor" => Face::Down,
        _ => opposite(face_prop(s, "facing")?),
    })
}

/// `BlockState.canSurvive(level, pos)` for the state `s` standing at `pos`.
pub(crate) fn can_survive(view: &dyn BlockView, pos: BlockPos, s: BlockState) -> bool {
    let at = |f: Face| offset(pos, f);
    let state_at = |f: Face| get(view, at(f));
    let below = state_at(Face::Down);

    if is_a(s, "BellBlock") {
        return bell_attachment_direction(s).is_some_and(|direction| {
            if direction == Face::Up {
                can_support_center(state_at(direction), Face::Down)
            } else {
                sturdy(state_at(direction), opposite(direction), Support::Full)
            }
        });
    }
    if is_a(s, "ShelfMushroomBlock") {
        return wall_support(view, pos, s);
    }
    if is_a(s, "SpeleothemBlock") {
        return face_prop(s, "vertical_direction").is_some_and(|tip| {
            let base = state_at(opposite(tip));
            sturdy(base, tip, Support::Full)
                || (same_block(base, s) && face_prop(base, "vertical_direction") == Some(tip))
        });
    }
    if is_a(s, "BigDripleafBlock") || is_a(s, "BigDripleafStemBlock") {
        let base = is_a(below, "BigDripleafStemBlock") || has_tag(below, "supports_big_dripleaf");
        return if is_a(s, "BigDripleafBlock") {
            base || same_block(below, s)
        } else {
            let above = state_at(Face::Up);
            base && (same_block(above, s) || is_a(above, "BigDripleafBlock"))
        };
    }
    if is_a(s, "FrogspawnBlock") {
        return (blocks::fluid(below).is_some_and(|f| f.kind == blocks::FluidKind::Water)
            || has_tag(below, "supports_frogspawn"))
            && blocks::fluid(get(view, pos)).is_none();
    }
    if is_a(s, "HangingRootsBlock") {
        return sturdy(state_at(Face::Up), Face::Down, Support::Full);
    }
    if is_a(s, "HangingMossBlock") {
        return same_block(state_at(Face::Up), s) || attachment_full(view, pos, Face::Up);
    }
    if is_a(s, "MultifaceBlock") {
        return ALL_FACES.iter().any(|&f| flag(s, face_name(f)))
            && ALL_FACES
                .iter()
                .all(|&f| !flag(s, face_name(f)) || attachment_full(view, pos, f));
    }
    if is_a(s, "VineBlock") {
        return ALL_FACES
            .iter()
            .any(|&f| flag(s, face_name(f)) && vine_supports(view, pos, s, f));
    }
    if is_a(s, "GrowingPlantBlock") {
        let (other, dir) = match name(s) {
            "minecraft:kelp" => ("minecraft:kelp_plant", Face::Down),
            "minecraft:kelp_plant" => ("minecraft:kelp", Face::Down),
            "minecraft:weeping_vines" => ("minecraft:weeping_vines_plant", Face::Up),
            "minecraft:weeping_vines_plant" => ("minecraft:weeping_vines", Face::Up),
            "minecraft:twisting_vines" => ("minecraft:twisting_vines_plant", Face::Down),
            "minecraft:twisting_vines_plant" => ("minecraft:twisting_vines", Face::Down),
            "minecraft:cave_vines" => ("minecraft:cave_vines_plant", Face::Up),
            "minecraft:cave_vines_plant" => ("minecraft:cave_vines", Face::Up),
            _ => return true,
        };
        let base = state_at(dir);
        return !(matches!(name(s), "minecraft:kelp" | "minecraft:kelp_plant")
            && has_tag(base, "cannot_support_kelp"))
            && (same_block(base, s)
                || name(base) == other
                || sturdy(base, opposite(dir), Support::Full));
    }
    if is_a(s, "ChorusFlowerBlock") {
        if name(below) == "minecraft:chorus_plant" || has_tag(below, "supports_chorus_flower") {
            return true;
        }
        let sides = HORIZONTAL.map(state_at);
        return below.is_air()
            && sides
                .iter()
                .filter(|&&n| name(n) == "minecraft:chorus_plant")
                .count()
                == 1
            && sides
                .iter()
                .all(|&n| n.is_air() || name(n) == "minecraft:chorus_plant");
    }
    if is_a(s, "ChorusPlantBlock") {
        let supports =
            |n| name(n) == "minecraft:chorus_plant" || has_tag(n, "supports_chorus_plant");
        let blocked = !below.is_air() && !state_at(Face::Up).is_air();
        for f in HORIZONTAL {
            if same_block(state_at(f), s) {
                if blocked {
                    return false;
                }
                if supports(get(view, offset(at(f), Face::Down))) {
                    return true;
                }
            }
        }
        return supports(below);
    }

    if is_a(s, "DoorBlock") {
        return if prop(s, "half") == Some("lower") {
            sturdy(below, Face::Up, Support::Full)
        } else {
            same_block(below, s)
        };
    }
    if is_a(s, "DoublePlantBlock") {
        if prop(s, "half") == Some("upper") {
            return same_block(below, s) && prop(below, "half") == Some("lower");
        }
        if is_a(s, "TallSeagrassBlock") {
            let water = blocks::fluid(get(view, pos))
                .is_some_and(|f| f.kind == blocks::FluidKind::Water && f.is_source);
            return water && may_place_on(view, at(Face::Down), s);
        }
        return may_place_on(view, at(Face::Down), s);
    }
    if is_a(s, "WallTorchBlock") || is_a(s, "RedstoneWallTorchBlock") {
        return wall_support(view, pos, s);
    }
    if is_a(s, "BaseTorchBlock") {
        return can_support_center(below, Face::Up);
    }
    if is_a(s, "WallSignBlock") || is_a(s, "WallBannerBlock") {
        let behind = face_prop(s, "facing").map_or(BlockState::AIR, |f| state_at(opposite(f)));
        return blocks::is_solid(behind);
    }
    if is_a(s, "StandingSignBlock") || is_a(s, "BannerBlock") {
        return blocks::is_solid(below);
    }
    if is_a(s, "CeilingHangingSignBlock") {
        return sturdy(state_at(Face::Up), Face::Down, Support::Center);
    }
    if is_a(s, "FaceAttachedHorizontalDirectionalBlock") {
        return match attached_direction(s) {
            Some(d) => neighbour_sturdy(view, at(d), opposite(d)),
            None => true,
        };
    }
    if is_a(s, "LadderBlock") {
        return face_prop(s, "facing").is_some_and(|f| {
            let n = state_at(opposite(f));
            !connection_exception(n) && sturdy(n, f, Support::Full)
        });
    }
    if is_a(s, "AmethystClusterBlock") || is_a(s, "BaseCoralWallFanBlock") {
        return wall_support(view, pos, s);
    }
    if is_a(s, "BaseCoralPlantTypeBlock") {
        return sturdy(below, Face::Up, Support::Full);
    }
    if is_a(s, "TripWireHookBlock") {
        return wall_support(view, pos, s);
    }
    if is_a(s, "LanternBlock") {
        let hanging = flag(s, "hanging");
        let (dir, support_face) = if hanging {
            (Face::Up, Face::Down)
        } else {
            (Face::Down, Face::Up)
        };
        return can_support_center(state_at(dir), support_face);
    }
    if is_a(s, "CandleBlock") {
        return can_support_center(below, Face::Up);
    }
    if is_a(s, "CandleCakeBlock") || is_a(s, "CakeBlock") {
        return blocks::is_solid(below);
    }
    if is_a(s, "BasePressurePlateBlock") {
        return sturdy(below, Face::Up, Support::Rigid) || can_support_center(below, Face::Up);
    }
    if is_a(s, "BaseRailBlock") || is_a(s, "DiodeBlock") {
        return sturdy(below, Face::Up, Support::Rigid);
    }
    if is_a(s, "RedStoneWireBlock") || is_a(s, "RedstoneWireBlock") {
        return sturdy(below, Face::Up, Support::Full) || name(below) == "minecraft:hopper";
    }
    if is_a(s, "CarpetBlock") {
        return !below.is_air();
    }
    if is_a(s, "MossyCarpetBlock") {
        return if flag(s, "bottom") {
            !below.is_air()
        } else {
            same_block(below, s) && flag(below, "bottom")
        };
    }
    if is_a(s, "SnowLayerBlock") {
        if has_tag(below, "cannot_support_snow_layer") {
            return false;
        }
        return has_tag(below, "support_override_snow_layer")
            || mask_covers(&collision_face_mask(below, Face::Up), &FULL)
            || (same_block(below, s) && int_prop(below, "layers") == Some(8));
    }
    if is_a(s, "SugarCaneBlock") {
        if same_block(below, s) {
            return true;
        }
        if has_tag(below, "supports_sugar_cane") {
            let below_pos = at(Face::Down);
            return HORIZONTAL.iter().any(|d| {
                let p = offset(below_pos, *d);
                let n = get(view, p);
                blocks::fluid(n).is_some_and(|f| f.kind == blocks::FluidKind::Water)
                    || has_tag(n, "supports_sugar_cane_adjacently")
            });
        }
        return false;
    }
    if is_a(s, "CactusBlock") {
        for d in HORIZONTAL {
            let n = state_at(d);
            if blocks::is_solid(n)
                || blocks::fluid(n).is_some_and(|f| f.kind == blocks::FluidKind::Lava)
            {
                return false;
            }
        }
        return (same_block(below, s) || has_tag(below, "supports_cactus"))
            && blocks::fluid(state_at(Face::Up)).is_none();
    }
    if is_a(s, "CocoaBlock") {
        return face_prop(s, "facing").is_some_and(|f| has_tag(state_at(f), "supports_cocoa"));
    }
    if is_a(s, "BambooStalkBlock") || is_a(s, "BambooSaplingBlock") {
        return has_tag(below, "supports_bamboo");
    }
    if is_a(s, "LeafLitterBlock") {
        return sturdy(below, Face::Up, Support::Full);
    }
    if is_a(s, "SporeBlossomBlock") {
        return can_support_center(state_at(Face::Up), Face::Down);
    }
    if is_a(s, "MangrovePropaguleBlock") && flag(s, "hanging") {
        return has_tag(state_at(Face::Up), "supports_hanging_mangrove_propagule");
    }
    if is_a(s, "VegetationBlock") {
        return may_place_on(view, at(Face::Down), s);
    }
    true
}

/// Collision-based face mask (snow layers use their collision shape here).
pub(crate) fn collision_face_mask(s: BlockState, face: Face) -> Mask {
    if is_a(s, "SnowLayerBlock") || is_a(s, "LeavesBlock") {
        // The collision shape of these differs from the support shape; leaves collide as a
        // full cube, snow layers one layer less than their height.
        if is_a(s, "LeavesBlock") {
            return FULL;
        }
        let layers = int_prop(s, "layers").unwrap_or(1);
        return if face == Face::Up && layers < 8 {
            [0; 16]
        } else {
            FULL
        };
    }
    face_mask(s, face)
}

/// A block attached to the face of the neighbour behind it (`facing` points away from it).
fn wall_support(view: &dyn BlockView, pos: BlockPos, s: BlockState) -> bool {
    match face_prop(s, "facing") {
        Some(f) => neighbour_sturdy(view, offset(pos, opposite(f)), f),
        None => true,
    }
}

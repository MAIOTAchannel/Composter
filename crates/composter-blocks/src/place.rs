//! Placement: which state a block item takes when used on a block face.

use composter_data::{blocks, items};
use composter_world::{BlockPos, BlockState, Face, Rotation};

use crate::shape::{connected_state, placed_gate_in_wall, snowy_for, stairs_shape};
use crate::support::{Support, attachment_full, can_survive, sturdy, vine_supports};
use crate::util::{
    ALL_FACES, HORIZONTAL, axis_name, clockwise, counter_clockwise, face_name, face_prop, flag,
    get, has_prop, has_tag, horizontal_direction, int_prop, is_a, is_water_source, name, offset,
    opposite, ordered_by_nearest, prop, rotation_segment, same_block, with, with_bool, with_face,
};
use crate::{BlockView, UseContext};

/// Everything vanilla's `BlockPlaceContext` knows.
pub(crate) struct Place<'a> {
    pub view: &'a dyn BlockView,
    /// The block position the new block goes to.
    pub pos: BlockPos,
    pub clicked: BlockPos,
    pub face: Face,
    /// Absolute click location.
    pub click: [f64; 3],
    pub rot: Rotation,
    pub sneaking: bool,
    pub replacing_clicked: bool,
}

impl Place<'_> {
    fn horizontal(&self) -> Face {
        horizontal_direction(self.rot)
    }

    /// `getNearestLookingDirections`.
    fn nearest_dirs(&self) -> [Face; 6] {
        let mut dirs = ordered_by_nearest(self.rot);
        if !self.replacing_clicked {
            let want = opposite(self.face);
            if let Some(i) = dirs.iter().position(|d| *d == want) {
                dirs.copy_within(0..i, 1);
                dirs[0] = want;
            }
        }
        dirs
    }

    fn nearest(&self) -> Face {
        ordered_by_nearest(self.rot)[0]
    }

    fn at(&self, pos: BlockPos) -> BlockState {
        get(self.view, pos)
    }

    /// Height of the click inside the target block (`getClickLocation().y - pos.getY()`).
    fn click_y(&self) -> f64 {
        self.click[1] - f64::from(self.pos.y)
    }

    fn water(&self) -> bool {
        is_water_source(self.at(self.pos))
    }

    /// Upper half position is free for a double block (`canBeReplaced` of the block above).
    fn room_above(&self) -> bool {
        let above = offset(self.pos, Face::Up);
        self.view
            .block(above)
            .is_some_and(|s| can_be_replaced(self, s, self.item_block_hint()))
    }

    fn item_block_hint(&self) -> Option<u16> {
        None
    }
}

/// Is `state` (at the clicked position, when `p.replacing_clicked`) replaced by the block
/// item placing block `item_block` (`BlockState.canBeReplaced(context)`)?
pub(crate) fn can_be_replaced(p: &Place, state: BlockState, item_block: Option<u16>) -> bool {
    let same_item = item_block.is_some() && item_block == crate::util::block_of(state);
    if is_a(state, "MultifaceBlock") || (same_item && is_a(state, "VineBlock")) {
        return !same_item
            || ALL_FACES
                .iter()
                .any(|f| prop(state, face_name(*f)) == Some("false"));
    }
    if same_item && is_a(state, "ScaffoldingBlock") {
        return true;
    }
    if is_a(state, "SlabBlock") {
        let ty = prop(state, "type");
        if ty == Some("double") || !same_item {
            return false;
        }
        if p.replacing_clicked {
            let above = p.click[1] - f64::from(p.clicked.y) > 0.5;
            let horizontal = !matches!(p.face, Face::Up | Face::Down);
            return if ty == Some("bottom") {
                p.face == Face::Up || (above && horizontal)
            } else {
                p.face == Face::Down || (!above && horizontal)
            };
        }
        return true;
    }
    if is_a(state, "SnowLayerBlock") {
        let layers = int_prop(state, "layers").unwrap_or(1);
        if !same_item || layers >= 8 {
            return layers == 1;
        }
        return if p.replacing_clicked {
            p.face == Face::Up
        } else {
            true
        };
    }
    let stackable =
        |key: &str| same_item && !p.sneaking && int_prop(state, key).is_some_and(|n| n < 4);
    if (is_a(state, "CandleBlock") && stackable("candles"))
        || (is_a(state, "SeaPickleBlock") && stackable("pickles"))
        || (is_a(state, "TurtleEggBlock") && stackable("eggs"))
    {
        return true;
    }
    blocks::is_replaceable(state)
}

/// The block changes that placing item `item` on the clicked face makes, or `None`.
pub(crate) fn place_item(
    view: &dyn BlockView,
    item: u32,
    ctx: &UseContext,
) -> Option<Vec<(BlockPos, BlockState)>> {
    let info = items::block_item(item)?;
    let default = default_of(info.block)?;
    if is_a(default, "FrogspawnBlock") {
        // PlaceOnWaterBlockItem uses the ray hit from UseItem instead.
        return None;
    }
    let clicked_state = view.block(ctx.clicked)?;
    let click = [
        f64::from(ctx.clicked.x) + f64::from(ctx.cursor[0]),
        f64::from(ctx.clicked.y) + f64::from(ctx.cursor[1]),
        f64::from(ctx.clicked.z) + f64::from(ctx.cursor[2]),
    ];
    let mut p = Place {
        view,
        pos: ctx.clicked,
        clicked: ctx.clicked,
        face: ctx.face,
        click,
        rot: ctx.player_rotation,
        sneaking: ctx.sneaking,
        replacing_clicked: true,
    };
    let replacing = can_be_replaced(&p, clicked_state, Some(info.block));
    p.replacing_clicked = replacing;
    if !replacing {
        p.pos = ctx.face.offset(ctx.clicked);
        let target = view.block(p.pos)?;
        if !can_be_replaced(&p, target, Some(info.block)) {
            return None;
        }
    }
    if is_a(default, "ScaffoldingBlock") {
        if same_block(p.at(p.pos), default) {
            let direction = if p.sneaking {
                p.face
            } else if p.face == Face::Up {
                p.horizontal()
            } else {
                Face::Up
            };
            let mut pos = p.pos;
            let mut steps = 0;
            loop {
                pos = offset(pos, direction);
                let state = p.view.block(pos)?;
                if !same_block(state, default) {
                    if !can_be_replaced(&p, state, Some(info.block)) {
                        return None;
                    }
                    p.pos = pos;
                    break;
                }
                if crate::util::is_horizontal(direction) {
                    steps += 1;
                    if steps == 7 {
                        return None;
                    }
                }
            }
        }
        if scaffolding_distance(view, p.pos) == 7 {
            return None;
        }
    }
    let state = if let (Some(wall), Some(attach)) = (info.wall_block, info.attachment) {
        standing_and_wall(&p, info.block, wall, attach)?
    } else {
        let s = state_for(&p, info.block)?;
        if !can_survive(view, p.pos, s) {
            return None;
        }
        s
    };
    Some(finish(&p, state))
}

fn finish(p: &Place, state: BlockState) -> Vec<(BlockPos, BlockState)> {
    let mut out = vec![(p.pos, state)];
    let above = offset(p.pos, Face::Up);
    if is_a(state, "DoorBlock") || is_a(state, "DoublePlantBlock") {
        let mut upper = with(state, &[("half", "upper")]);
        if has_prop(upper, "waterlogged") {
            upper = with_bool(upper, "waterlogged", is_water_source(p.at(above)));
        }
        out.push((above, upper));
    } else if (is_a(state, "BedBlock") || is_a(state, "AbstractBedBlock"))
        && has_prop(state, "part")
        && let Some(f) = face_prop(state, "facing")
    {
        out.push((offset(p.pos, f), with(state, &[("part", "head")])));
    }
    out
}

fn default_of(block: u16) -> Option<BlockState> {
    blocks::block_default_state(block)
}

/// `StandingAndWallBlockItem.getPlacementState`.
fn standing_and_wall(p: &Place, standing: u16, wall: u16, attach: Face) -> Option<BlockState> {
    let wall_state = default_of(wall).and_then(|d| state_for_state(p, d));
    for dir in p.nearest_dirs() {
        if dir == opposite(attach) {
            continue;
        }
        let candidate = if dir == attach {
            default_of(standing).and_then(|d| state_for_state(p, d))
        } else {
            wall_state
        };
        if let Some(c) = candidate
            && can_survive(p.view, p.pos, c)
        {
            return Some(c);
        }
    }
    None
}

fn state_for(p: &Place, block: u16) -> Option<BlockState> {
    state_for_state(p, default_of(block)?)
}

/// First direction (in looking order) for which `make` yields a state that survives.
fn first_surviving(
    p: &Place,
    mut make: impl FnMut(Face) -> Option<BlockState>,
) -> Option<BlockState> {
    p.nearest_dirs()
        .into_iter()
        .filter_map(&mut make)
        .find(|s| can_survive(p.view, p.pos, *s))
}

/// Replicates the block class' `getStateForPlacement` for default state `d`.
fn state_for_state(p: &Place, d: BlockState) -> Option<BlockState> {
    let h = p.horizontal();
    let water = p.water();
    let mut s = class_state(p, d, h)?;
    if is_a(d, "BaseCoralPlantTypeBlock") || is_a(d, "ConduitBlock") || is_a(d, "SeaPickleBlock") {
        s = with_bool(s, "waterlogged", water);
    } else if has_prop(s, "waterlogged")
        && !flag(s, "waterlogged")
        && water
        && !(is_a(d, "SlabBlock") && prop(s, "type") == Some("double"))
    {
        s = with_bool(s, "waterlogged", true);
    }
    Some(s)
}

fn class_state(p: &Place, d: BlockState, h: Face) -> Option<BlockState> {
    let view = p.view;
    let replaced = p.at(p.pos);
    if blocks::name(d) == Some("minecraft:redstone_wire") {
        return Some(crate::redstone::placed_wire(view, p.pos, d));
    }
    if is_a(d, "NoteBlock") {
        return Some(crate::shape::note_block_instrument(view, p.pos, d));
    }
    if is_a(d, "TripWireBlock") {
        // `TripWireBlock.getStateForPlacement`: the four connections from the neighbours.
        let mut s = d;
        for dir in crate::util::HORIZONTAL {
            s = with_bool(
                s,
                face_name(dir),
                crate::shape::tripwire_connects(get(view, offset(p.pos, dir)), dir),
            );
        }
        return Some(s);
    }
    if is_a(d, "BellBlock") {
        let horizontal = crate::util::is_horizontal(p.face);
        let facing = if horizontal { opposite(p.face) } else { h };
        let attachment = match p.face {
            Face::Up => "floor",
            Face::Down => "ceiling",
            _ if attachment_full(view, p.pos, p.face)
                && attachment_full(view, p.pos, opposite(p.face)) =>
            {
                "double_wall"
            }
            _ => "single_wall",
        };
        let mut state = with(
            with_face(d, "facing", facing),
            &[("attachment", attachment)],
        );
        if horizontal && !can_survive(view, p.pos, state) {
            let attachment = if attachment_full(view, p.pos, Face::Down) {
                "floor"
            } else {
                "ceiling"
            };
            state = with(state, &[("attachment", attachment)]);
        }
        return Some(state);
    }
    if is_a(d, "MossyCarpetBlock") {
        return Some(crate::bonemeal::moss_carpet_sides(view, p.pos, d, true));
    }
    if is_a(d, "MultifaceBlock") || is_a(d, "VineBlock") {
        let vine = is_a(d, "VineBlock");
        let old = if same_block(replaced, d) { replaced } else { d };
        return p
            .nearest_dirs()
            .into_iter()
            .find(|&dir| {
                prop(old, face_name(dir)) == Some("false")
                    && if vine {
                        vine_supports(view, p.pos, old, dir)
                    } else {
                        attachment_full(view, p.pos, dir)
                    }
            })
            .map(|dir| with_bool(old, face_name(dir), true))
            .or_else(|| (vine && same_block(replaced, d)).then_some(old));
    }
    if is_a(d, "ShelfMushroomBlock") {
        return first_surviving(p, |dir| {
            crate::util::is_horizontal(dir).then(|| with_face(d, "facing", opposite(dir)))
        });
    }
    if is_a(d, "SpeleothemBlock") {
        let tip = if p.rot.pitch < 0.0 {
            Face::Down
        } else {
            Face::Up
        };
        return [tip, opposite(tip)]
            .into_iter()
            .map(|dir| with_face(d, "vertical_direction", dir))
            .find(|s| can_survive(view, p.pos, *s))
            .map(|s| speleothem_shape(view, p.pos, s, !p.sneaking));
    }
    if is_a(d, "ScaffoldingBlock") {
        return Some(scaffolding_shape(view, p.pos, d));
    }
    if is_a(d, "CreakingHeartBlock") {
        return Some(with(d, &[("axis", axis_name(p.face))]));
    }
    if is_a(d, "PathBlock") || is_a(d, "FarmlandBlock") {
        let above = p.at(offset(p.pos, Face::Up));
        let retains = if is_a(d, "PathBlock") {
            is_a(above, "FenceGateBlock")
        } else {
            has_tag(above, "maintains_farmland")
        };
        return if blocks::is_solid(above) && !retains {
            blocks::default_state("minecraft:dirt")
        } else {
            Some(d)
        };
    }
    if is_a(d, "SeagrassBlock") || is_a(d, "KelpBlock") {
        return p.water().then_some(d);
    }
    if is_a(d, "ChorusPlantBlock") {
        return Some(chorus_shape(view, p.pos, d));
    }
    if is_a(d, "BigDripleafBlock") {
        let below = p.at(offset(p.pos, Face::Down));
        let facing = if is_a(below, "BigDripleafBlock") || is_a(below, "BigDripleafStemBlock") {
            face_prop(below, "facing").unwrap_or(opposite(h))
        } else {
            opposite(h)
        };
        return Some(with_face(d, "facing", facing));
    }
    if is_a(d, "HangingMossBlock") {
        let below = p.at(offset(p.pos, Face::Down));
        return Some(with_bool(d, "tip", !same_block(below, d)));
    }
    if is_a(d, "SlabBlock") {
        if same_block(replaced, d) {
            return Some(with(
                replaced,
                &[("type", "double"), ("waterlogged", "false")],
            ));
        }
        let top = p.face == Face::Down || (p.face != Face::Up && p.click_y() > 0.5);
        return Some(with(d, &[("type", if top { "top" } else { "bottom" })]));
    }
    if is_a(d, "StairBlock") {
        let top = p.face == Face::Down || (p.face != Face::Up && p.click_y() > 0.5);
        let s = with(
            d,
            &[
                ("facing", face_name(h)),
                ("half", if top { "top" } else { "bottom" }),
            ],
        );
        return Some(with(s, &[("shape", stairs_shape(view, p.pos, s))]));
    }
    if is_a(d, "DoorBlock") {
        if !p.room_above() {
            return None;
        }
        let hinge = door_hinge(p, h);
        return Some(with(
            d,
            &[
                ("facing", face_name(h)),
                ("hinge", hinge),
                ("half", "lower"),
                ("open", "false"),
                ("powered", "false"),
            ],
        ));
    }
    if is_a(d, "DoublePlantBlock") {
        if !p.room_above() {
            return None;
        }
        if is_a(d, "TallSeagrassBlock") {
            let above = p.at(offset(p.pos, Face::Up));
            let ok = blocks::fluid(above)
                .is_some_and(|f| f.kind == blocks::FluidKind::Water && f.is_source);
            if !ok {
                return None;
            }
        }
        return Some(d);
    }
    if is_a(d, "BedBlock") || is_a(d, "AbstractBedBlock") {
        let other = offset(p.pos, h);
        let state = view.block(other)?;
        return can_be_replaced(p, state, None).then(|| with_face(d, "facing", h));
    }
    if is_a(d, "TrapDoorBlock") {
        let horizontal_face = !matches!(p.face, Face::Up | Face::Down);
        let (facing, half) = if !p.replacing_clicked && horizontal_face {
            (p.face, if p.click_y() > 0.5 { "top" } else { "bottom" })
        } else {
            (
                opposite(h),
                if p.face == Face::Up { "bottom" } else { "top" },
            )
        };
        return Some(with(d, &[("facing", face_name(facing)), ("half", half)]));
    }
    if is_a(d, "FenceGateBlock") {
        let in_wall = placed_gate_in_wall(view, p.pos, h);
        return Some(with(
            d,
            &[
                ("facing", face_name(h)),
                ("in_wall", if in_wall { "true" } else { "false" }),
            ],
        ));
    }
    if is_a(d, "FenceBlock") || is_a(d, "IronBarsBlock") || is_a(d, "WallBlock") {
        return Some(connected_state(view, p.pos, d));
    }
    if is_a(d, "SnowLayerBlock") {
        return Some(if same_block(replaced, d) {
            let n = int_prop(replaced, "layers").unwrap_or(1);
            with(replaced, &[("layers", &(n + 1).min(8).to_string())])
        } else {
            d
        });
    }
    for (class, key, max) in [
        ("CandleBlock", "candles", 4),
        ("SeaPickleBlock", "pickles", 4),
        ("TurtleEggBlock", "eggs", 4),
    ] {
        if is_a(d, class) && same_block(replaced, d) {
            let n = int_prop(replaced, key).unwrap_or(1);
            return Some(with(replaced, &[(key, &(n + 1).min(max).to_string())]));
        }
    }
    if is_a(d, "LeavesBlock") {
        let s = with(d, &[("persistent", "true")]);
        return Some(with(s, &[("distance", &leaf_distance(p).to_string())]));
    }
    if is_a(d, "SnowyBlock") {
        return Some(with_bool(
            d,
            "snowy",
            snowy_for(p.at(offset(p.pos, Face::Up))),
        ));
    }
    if is_a(d, "HugeMushroomBlock") {
        let mut s = d;
        for f in crate::util::ALL_FACES {
            let same = same_block(p.at(offset(p.pos, f)), d);
            s = with_bool(s, face_name(f), !same);
        }
        return Some(s);
    }
    if is_a(d, "RotatedPillarBlock") || is_a(d, "InfestedRotatedPillarBlock") {
        return Some(with(d, &[("axis", axis_name(p.face))]));
    }
    if is_a(d, "StandingSignBlock") || is_a(d, "BannerBlock") {
        return Some(with(
            d,
            &[("rotation", &rotation_segment(p.rot.yaw + 180.0).to_string())],
        ));
    }
    if is_a(d, "SkullBlock") {
        return Some(with(
            d,
            &[("rotation", &rotation_segment(p.rot.yaw).to_string())],
        ));
    }
    if is_a(d, "CeilingHangingSignBlock") {
        let above = p.at(offset(p.pos, Face::Up));
        let attached = !sturdy(above, Face::Down, Support::Full) || p.sneaking;
        let dir = crate::util::face_from_yaw(f64::from(p.rot.yaw));
        let rotation = if attached {
            rotation_segment(p.rot.yaw + 180.0)
        } else {
            rotation_segment(face_to_degrees(opposite(dir)))
        };
        return Some(with(
            d,
            &[
                ("attached", if attached { "true" } else { "false" }),
                ("rotation", &rotation.to_string()),
            ],
        ));
    }
    if is_a(d, "WallHangingSignBlock") {
        return first_surviving(p, |dir| {
            (crate::util::is_horizontal(dir)
                && crate::util::axis_index(dir) != crate::util::axis_index(p.face))
            .then(|| with_face(d, "facing", opposite(dir)))
        })
        .filter(|s| wall_hanging_ok(p, *s));
    }
    if is_a(d, "WallSkullBlock") {
        for dir in p.nearest_dirs() {
            if crate::util::is_horizontal(dir)
                && !can_be_replaced(p, p.at(offset(p.pos, dir)), None)
            {
                return Some(with_face(d, "facing", opposite(dir)));
            }
        }
        return None;
    }
    if is_a(d, "WallTorchBlock")
        || is_a(d, "RedstoneWallTorchBlock")
        || is_a(d, "WallSignBlock")
        || is_a(d, "WallBannerBlock")
        || is_a(d, "BaseCoralWallFanBlock")
        || is_a(d, "TripWireHookBlock")
    {
        return first_surviving(p, |dir| {
            crate::util::is_horizontal(dir).then(|| with_face(d, "facing", opposite(dir)))
        });
    }
    if is_a(d, "CocoaBlock") {
        return first_surviving(p, |dir| {
            crate::util::is_horizontal(dir).then(|| with_face(d, "facing", dir))
        });
    }
    if is_a(d, "LadderBlock") {
        if !p.replacing_clicked {
            let behind = p.at(offset(p.pos, opposite(p.face)));
            if same_block(behind, d) && face_prop(behind, "facing") == Some(p.face) {
                return None;
            }
        }
        return first_surviving(p, |dir| {
            crate::util::is_horizontal(dir).then(|| with_face(d, "facing", opposite(dir)))
        });
    }
    if is_a(d, "FaceAttachedHorizontalDirectionalBlock") {
        return first_surviving(p, |dir| {
            Some(match dir {
                Face::Up => with(d, &[("face", "ceiling"), ("facing", face_name(h))]),
                Face::Down => with(d, &[("face", "floor"), ("facing", face_name(h))]),
                _ => with(d, &[("face", "wall"), ("facing", face_name(opposite(dir)))]),
            })
        });
    }
    if is_a(d, "LanternBlock") {
        return first_surviving(p, |dir| {
            matches!(dir, Face::Up | Face::Down).then(|| with_bool(d, "hanging", dir == Face::Up))
        });
    }
    if is_a(d, "HopperBlock") {
        let f = opposite(p.face);
        return Some(with_face(
            d,
            "facing",
            if matches!(f, Face::Up | Face::Down) {
                Face::Down
            } else {
                f
            },
        ));
    }
    if is_a(d, "EndRodBlock") {
        let behind = p.at(offset(p.pos, opposite(p.face)));
        let facing = if same_block(behind, d) && face_prop(behind, "facing") == Some(p.face) {
            opposite(p.face)
        } else {
            p.face
        };
        return Some(with_face(d, "facing", facing));
    }
    if is_a(d, "AmethystClusterBlock") {
        return Some(with_face(d, "facing", p.face));
    }
    if is_a(d, "ShulkerBoxBlock") || is_a(d, "LightningRodBlock") {
        return Some(with_face(d, "facing", p.face));
    }
    if is_a(d, "AnvilBlock") {
        return Some(with_face(d, "facing", clockwise(h)));
    }
    if is_a(d, "ObserverBlock") {
        return Some(with_face(d, "facing", p.nearest()));
    }
    if is_a(d, "BarrelBlock")
        || is_a(d, "DispenserBlock")
        || is_a(d, "CommandBlock")
        || is_a(d, "PistonBaseBlock")
    {
        return Some(with_face(d, "facing", opposite(p.nearest())));
    }
    if is_a(d, "BaseRailBlock") {
        let ew = matches!(h, Face::East | Face::West);
        return Some(with(
            d,
            &[("shape", if ew { "east_west" } else { "north_south" })],
        ));
    }
    if is_a(d, "CrafterBlock") {
        let front = opposite(p.nearest());
        let top = match front {
            Face::Down => opposite(h),
            Face::Up => h,
            _ => Face::Up,
        };
        let value = format!("{}_{}", face_name(front), face_name(top));
        return Some(with(d, &[("orientation", &value)]));
    }
    if is_a(d, "ChestBlock") {
        return Some(with(
            d,
            &[("facing", face_name(opposite(h))), ("type", "single")],
        ));
    }
    for class in [
        "AbstractFurnaceBlock",
        "GlazedTerracottaBlock",
        "CarvedPumpkinBlock",
        "LoomBlock",
        "StonecutterBlock",
        "BeehiveBlock",
        "EnderChestBlock",
        "ChiseledBookShelfBlock",
        "ShelfBlock",
        "CopperGolemStatueBlock",
        "VaultBlock",
        "EndPortalFrameBlock",
        "DiodeBlock",
        "LecternBlock",
    ] {
        if is_a(d, class) {
            return Some(with_face(d, "facing", opposite(h)));
        }
    }
    for class in [
        "CampfireBlock",
        "DecoratedPotBlock",
        "CalibratedSculkSensorBlock",
    ] {
        if is_a(d, class) {
            return Some(with_face(d, "facing", h));
        }
    }
    Some(d)
}

pub(crate) fn scaffolding_distance(view: &dyn BlockView, pos: BlockPos) -> i32 {
    let below = get(view, offset(pos, Face::Down));
    let base = if name(below) == "minecraft:scaffolding" {
        int_prop(below, "distance").unwrap_or(7)
    } else if sturdy(below, Face::Up, Support::Full) {
        return 0;
    } else {
        7
    };
    HORIZONTAL
        .iter()
        .filter_map(|&direction| {
            let side = get(view, offset(pos, direction));
            (name(side) == "minecraft:scaffolding")
                .then(|| int_prop(side, "distance").unwrap_or(7) + 1)
        })
        .fold(base, i32::min)
}

pub(crate) fn scaffolding_shape(view: &dyn BlockView, pos: BlockPos, s: BlockState) -> BlockState {
    let distance = scaffolding_distance(view, pos);
    let bottom = distance > 0 && !same_block(get(view, offset(pos, Face::Down)), s);
    with_bool(
        with(s, &[("distance", &distance.to_string())]),
        "bottom",
        bottom,
    )
}

pub(crate) fn chorus_shape(view: &dyn BlockView, pos: BlockPos, mut s: BlockState) -> BlockState {
    for f in ALL_FACES {
        let other = get(view, offset(pos, f));
        let connected = matches!(
            name(other),
            "minecraft:chorus_plant" | "minecraft:chorus_flower"
        ) || (f == Face::Down && has_tag(other, "supports_chorus_plant"));
        s = with_bool(s, face_name(f), connected);
    }
    s
}

pub(crate) fn speleothem_shape(
    view: &dyn BlockView,
    pos: BlockPos,
    s: BlockState,
    merge: bool,
) -> BlockState {
    let Some(tip) = face_prop(s, "vertical_direction") else {
        return s;
    };
    let before = get(view, offset(pos, tip));
    let behind = get(view, offset(pos, opposite(tip)));
    let points = |state, dir| {
        has_tag(state, "speleothems") && face_prop(state, "vertical_direction") == Some(dir)
    };
    let thickness = if same_block(before, s) && points(before, opposite(tip)) {
        if merge || prop(before, "thickness") == Some("tip_merge") {
            "tip_merge"
        } else {
            "tip"
        }
    } else if !points(before, tip) {
        "tip"
    } else if matches!(prop(before, "thickness"), Some("tip" | "tip_merge")) {
        "frustum"
    } else if points(behind, tip) {
        "middle"
    } else {
        "base"
    };
    with(s, &[("thickness", thickness)])
}

fn face_to_degrees(f: Face) -> f32 {
    match f {
        Face::South => 0.0,
        Face::West => 90.0,
        Face::North => 180.0,
        Face::East => 270.0,
        _ => 0.0,
    }
}

fn wall_hanging_ok(p: &Place, s: BlockState) -> bool {
    let Some(f) = face_prop(s, "facing") else {
        return false;
    };
    let (cw, ccw) = (clockwise(f), counter_clockwise(f));
    let side_ok = |dir: Face| {
        let n = p.at(offset(p.pos, dir));
        sturdy(n, opposite(dir), Support::Full)
    };
    side_ok(cw) || side_ok(ccw)
}

/// `LeavesBlock.updateDistance` for a freshly placed leaf block.
fn leaf_distance(p: &Place) -> i32 {
    let mut distance = 7;
    for f in crate::util::ALL_FACES {
        let n = p.at(offset(p.pos, f));
        let d = if crate::util::has_tag(n, "prevents_nearby_leaf_decay") {
            0
        } else {
            int_prop(n, "distance").unwrap_or(7)
        };
        distance = distance.min(d + 1);
    }
    distance
}

/// `DoorBlock.getHinge`.
fn door_hinge(p: &Place, h: Face) -> &'static str {
    let above = |pos: BlockPos| offset(pos, Face::Up);
    let left_dir = counter_clockwise(h);
    let right_dir = clockwise(h);
    let left = offset(p.pos, left_dir);
    let right = offset(p.pos, right_dir);
    let full = |pos: BlockPos| blocks::is_solid_full_cube(p.at(pos));
    let balance = (if full(left) { -1 } else { 0 })
        + (if full(above(left)) { -1 } else { 0 })
        + (if full(right) { 1 } else { 0 })
        + (if full(above(right)) { 1 } else { 0 });
    let is_lower_door = |pos: BlockPos| {
        let s = p.at(pos);
        is_a(s, "DoorBlock") && prop(s, "half") == Some("lower")
    };
    let door_left = is_lower_door(left);
    let door_right = is_lower_door(right);
    if (!door_left || door_right) && balance <= 0 {
        if (!door_right || door_left) && balance >= 0 {
            let (sx, sz) = {
                let (x, _, z) = crate::util::step(h);
                (x, z)
            };
            let cx = p.click[0] - f64::from(p.pos.x);
            let cz = p.click[2] - f64::from(p.pos.z);
            if (sx >= 0 || cz >= 0.5)
                && (sx <= 0 || cz <= 0.5)
                && (sz >= 0 || cx <= 0.5)
                && (sz <= 0 || cx >= 0.5)
            {
                "left"
            } else {
                "right"
            }
        } else {
            "left"
        }
    } else {
        "right"
    }
}

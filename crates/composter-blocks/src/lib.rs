//! Block behaviour rules of vanilla Java Edition 26.3, as pure functions over a read-only
//! world view: which state a block item takes when placed, how neighbours reshape and
//! support a block, what using a block does, and which extra blocks go with a removal.
//!
//! Behaviour is selected by the Java class chain of each block (`composter_data::blocks::classes`),
//! so every block of a class gets the rule, not only the ones listed in the tests. The
//! rules are derived from the decompiled vanilla server; the deviations are listed on the
//! functions concerned.
//!
//! Typical use by the game core:
//! - "use item on block": [`is_interactive`] / [`interaction`] when the player is not
//!   sneaking with an item, otherwise [`placement`]; apply the returned changes with
//!   [`apply_changes`] (which also runs the neighbour updates).
//! - "block broken": [`on_removed`] gives the changes for the other half; apply both with
//!   [`apply_changes`].
//! - neighbour cascades: [`apply_changes`] calls [`neighbor_changed`] for the six
//!   neighbours of every changed block, up to a bound ([`CASCADE_LIMIT`] is a good default).

use std::collections::VecDeque;

use composter_world::{BlockPos, BlockState, Face, Position, Rotation};

mod bonemeal;
mod interact;
pub mod piston;
mod place;
mod placement_facts;
pub mod redstone;
mod shape;
mod support;
mod util;

#[cfg(test)]
mod tests;

/// Read-only view of the blocks around a position. `None`: not loaded / outside the world.
pub trait BlockView {
    fn block(&self, pos: BlockPos) -> Option<BlockState>;

    /// The greater of block light and skylight, before subtracting outdoor darkness.
    fn raw_brightness(&self, _pos: BlockPos) -> u8 {
        0
    }
}

/// A hand used on a block face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UseContext {
    pub clicked: BlockPos,
    pub face: Face,
    /// Click position inside the clicked block, each `0.0..=1.0`.
    pub cursor: [f32; 3],
    pub player_feet: Position,
    pub player_rotation: Rotation,
    pub sneaking: bool,
}

/// What using an empty hand (or any item, when not sneaking) on a block does.
#[derive(Debug, Clone, PartialEq)]
pub enum Interaction {
    /// State changes and a Java sound event name.
    Changes {
        changes: Vec<(BlockPos, BlockState)>,
        sound: Option<&'static str>,
    },
    /// The block is a chest-like container (chest, trapped chest, copper chest, barrel).
    OpenContainer,
    OpenCraftingTable,
    /// Enchanting table, anvil (any damage state) and grindstone screens.
    OpenEnchantingTable,
    OpenAnvil,
    OpenGrindstone,
    /// Stonecutter, loom, cartography table and smithing table screens.
    OpenStonecutter,
    OpenLoom,
    OpenCartographyTable,
    OpenSmithingTable,
    /// The click is consumed but nothing happens (a chest with a solid block above it).
    Nothing,
}

/// Result of [`neighbor_changed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeighborUpdate {
    Unchanged,
    /// The block takes this state (connections, shape, ...).
    Changed(BlockState),
    /// The block lost its support: it pops off (with drops).
    Break,
}

/// Recommended bound for the number of neighbour updates of one change.
pub const CASCADE_LIMIT: usize = 512;

/// Where and in which state the block item `item` would be placed: all block changes to
/// apply (the block itself first; second halves of doors, beds and tall plants; a slab
/// becoming double ...). `None`: the item is not a block item, or the placement is not
/// possible (clicked position missing, target not replaceable, no support). The caller
/// still has to check for entities in the way, using the collision boxes of the changes.
///
/// The caller supplies the initial power of doors, trapdoors and gates via
/// [`redstone::initialize_openable`]. Double chest placement and joining neighbouring rails
/// are not implemented here.
pub fn placement(
    view: &dyn BlockView,
    item: u32,
    ctx: &UseContext,
) -> Option<Vec<(BlockPos, BlockState)>> {
    place::place_item(view, item, ctx)
}

/// What an empty hand does on the block at `pos`: doors (both halves), trapdoors, fence
/// gates and levers toggle; buttons press; chests, barrels and crafting tables open.
/// Iron doors and trapdoors pass the click on.
pub fn interaction(view: &dyn BlockView, pos: BlockPos, ctx: &UseContext) -> Option<Interaction> {
    interact::interaction(view, pos, ctx)
}

/// True when the click on this block is consumed by vanilla (screen, toggle, bed ...), so
/// a held block item must not be placed. Broader than [`interaction`], which implements
/// only some of these.
pub fn is_interactive(state: BlockState) -> bool {
    interact::is_interactive(state)
}

/// The item obtained by removing a plant from a filled flower pot.
pub fn flower_pot_contents(state: BlockState) -> Option<u32> {
    interact::flower_pot_contents(state)
}

/// The filled flower pot block produced by planting a held item.
pub fn potted_plant(item: u32) -> Option<BlockState> {
    interact::potted_plant(item)
}

/// Item selected by ordinary pick-block. Block-entity component copies are handled separately.
pub fn pick_item(state: composter_world::BlockState) -> Option<u32> {
    use composter_data::{blocks, items};
    let name = blocks::name(state)?.strip_prefix("minecraft:")?;
    let replacement = match name {
        "frosted_ice" | "end_gateway" | "end_portal" | "nether_portal" => return None,
        "bamboo_sapling" => "bamboo",
        "candle_cake" => "cake",
        "big_dripleaf_stem" => "big_dripleaf",
        "cave_vines" | "cave_vines_plant" => "glow_berries",
        "melon_stem" | "attached_melon_stem" => "melon_seeds",
        "pumpkin_stem" | "attached_pumpkin_stem" => "pumpkin_seeds",
        "sweet_berry_bush" => "sweet_berries",
        "tall_seagrass" => "seagrass",
        "torchflower_crop" => "torchflower_seeds",
        "pitcher_crop" => "pitcher_pod",
        "wheat" => "wheat_seeds",
        "beetroots" => "beetroot_seeds",
        "carrots" => "carrot",
        "potatoes" => "potato",
        "weeping_vines_plant" => "weeping_vines",
        "twisting_vines_plant" => "twisting_vines",
        "kelp_plant" => "kelp",
        "potted_azalea_bush" => "azalea",
        "potted_flowering_azalea_bush" => "flowering_azalea",
        _ if name.ends_with("_candle_cake") => "cake",
        _ if name.starts_with("potted_") => &name[7..],
        _ => return blocks::item(state),
    };
    items::id(&format!("minecraft:{replacement}"))
}

/// The next pose in the copper golem statue's cycle.
pub fn next_statue_pose(state: BlockState) -> Option<BlockState> {
    interact::next_statue_pose(state)
}

/// Block state produced when a fire-starting item is used on the target.
pub fn ignition(view: &dyn BlockView, ctx: &UseContext) -> Option<(BlockPos, BlockState)> {
    interact::ignition(view, ctx)
}

/// `BlockState.isFaceSturdy(.., face, SupportType.FULL)`: whether the block fully supports
/// whatever stands against that face.
pub fn is_face_sturdy(state: BlockState, face: Face) -> bool {
    support::sturdy(state, face, support::Support::Full)
}

/// `VineBlock.isAcceptableNeighbour` / `MultifaceBlock.canAttachTo`: the block at `pos` offers
/// a full support or collision face against a multiface block attached from `direction`.
pub fn multiface_neighbour_acceptable(
    view: &dyn BlockView,
    pos: BlockPos,
    direction: Face,
) -> bool {
    support::attachment_full(
        view,
        util::offset(pos, util::opposite(direction)),
        direction,
    )
}

/// `BlockState.canSurvive(level, pos)` for `state` placed at `pos` (what a falling snow layer,
/// a carpet or a torch needs from the block beside or below it).
pub fn can_survive(view: &dyn BlockView, pos: BlockPos, state: BlockState) -> bool {
    support::can_survive(view, pos, state)
}

/// `BaseFireBlock.getState`: the fire (or soul fire) state placed at `pos`, whether or not
/// it can survive there (`FireBlock.canSurvive` decides that afterwards). `None` for an
/// unloaded position.
pub fn fire_state(view: &dyn BlockView, pos: BlockPos) -> Option<BlockState> {
    interact::fire_state(view, pos)
}

/// What bone meal does to the block at `pos` (glow lichen spreads to one more face, pale moss
/// carpet grows its topper): the block changes, or `None` when the block is not a valid target
/// and the bone meal is not used up. `random` answers `RandomSource.nextInt(bound)`.
pub fn bonemeal(
    view: &dyn BlockView,
    pos: BlockPos,
    random: &mut dyn FnMut(u32) -> u32,
) -> Option<Vec<(BlockPos, BlockState)>> {
    bonemeal::bonemeal(view, pos, random)
}

/// `MossyCarpetBlock.createTopperWithSideChance` (the topper `setPlacedBy` puts above a placed
/// pale moss carpet): each side the topper would have survives when `side_survives` answers
/// true. Air when no topper is placed.
pub fn moss_carpet_topper(
    view: &dyn BlockView,
    pos: BlockPos,
    side_survives: &mut dyn FnMut() -> bool,
) -> BlockState {
    bonemeal::moss_topper(view, pos, side_survives)
}

/// Called for the block at `pos` whose neighbour in direction `from` just changed.
pub fn neighbor_changed(view: &dyn BlockView, pos: BlockPos, from: Face) -> NeighborUpdate {
    let Some(state) = view.block(pos) else {
        return NeighborUpdate::Unchanged;
    };
    if state.is_air() || view.block(from.offset(pos)).is_none() {
        return NeighborUpdate::Unchanged;
    }
    match shape::update_shape(view, pos, state, from) {
        None => NeighborUpdate::Break,
        Some(new) if new == state => NeighborUpdate::Unchanged,
        Some(new) => NeighborUpdate::Changed(new),
    }
}

/// `Block.updateFromNeighbourShapes`: `state` (not yet in the world) at `pos` after one shape
/// update from each neighbour, in `Block.UPDATE_SHAPE_ORDER`. Air when the block could not stay.
pub fn update_from_neighbour_shapes(
    view: &dyn BlockView,
    pos: BlockPos,
    state: BlockState,
) -> BlockState {
    let mut next = state;
    for from in [
        Face::West,
        Face::East,
        Face::North,
        Face::South,
        Face::Down,
        Face::Up,
    ] {
        if view.block(from.offset(pos)).is_none() {
            continue;
        }
        match shape::update_shape(view, pos, next, from) {
            Some(s) => next = s,
            None => return BlockState::AIR,
        }
    }
    next
}

/// Extra block changes when the block at `pos` (whose state was `old`) is broken or
/// replaced: the other half of a door, bed or tall plant disappears without a second drop.
pub fn on_removed(
    view: &dyn BlockView,
    pos: BlockPos,
    old: BlockState,
) -> Vec<(BlockPos, BlockState)> {
    interact::on_removed(view, pos, old)
}

/// A world that [`apply_changes`] can modify.
pub trait BlockWorld: BlockView {
    fn set_block(&mut self, pos: BlockPos, state: BlockState);
}

/// One block change made by [`apply_changes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    pub pos: BlockPos,
    pub old: BlockState,
    pub new: BlockState,
    /// The block was popped off by a neighbour update: it should drop its items.
    pub popped: bool,
}

/// Applies `changes` and then cascades neighbour updates (breaking unsupported blocks,
/// reconnecting fences, walls, stairs ...), performing at most `limit` neighbour updates.
/// Returns every change made, in order, so the caller can send block updates and spawn
/// drops for the `popped` ones. Positions that are not loaded are skipped.
pub fn apply_changes(
    world: &mut dyn BlockWorld,
    changes: &[(BlockPos, BlockState)],
    limit: usize,
) -> Vec<Applied> {
    let mut applied = Vec::new();
    let mut queue: VecDeque<BlockPos> = VecDeque::new();
    let set = |world: &mut dyn BlockWorld,
               queue: &mut VecDeque<BlockPos>,
               applied: &mut Vec<Applied>,
               pos: BlockPos,
               new: BlockState,
               popped: bool| {
        let Some(old) = world.block(pos) else {
            return;
        };
        if old == new {
            return;
        }
        world.set_block(pos, new);
        applied.push(Applied {
            pos,
            old,
            new,
            popped,
        });
        queue.push_back(pos);
    };
    for (pos, state) in changes {
        set(world, &mut queue, &mut applied, *pos, *state, false);
    }
    let mut updates = 0;
    while let Some(changed) = queue.pop_front() {
        for face in util::ALL_FACES {
            if updates >= limit {
                return applied;
            }
            let target = face.offset(changed);
            updates += 1;
            // The neighbour sees the change in the opposite direction.
            match neighbor_changed(world, target, util::opposite(face)) {
                NeighborUpdate::Unchanged => {}
                NeighborUpdate::Changed(new) => {
                    set(world, &mut queue, &mut applied, target, new, false);
                }
                NeighborUpdate::Break => {
                    let Some(old) = world.block(target) else {
                        continue;
                    };
                    let extra = on_removed(world, target, old);
                    set(
                        world,
                        &mut queue,
                        &mut applied,
                        target,
                        BlockState::AIR,
                        true,
                    );
                    for (p, s) in extra {
                        set(world, &mut queue, &mut applied, p, s, false);
                    }
                }
            }
        }
    }
    applied
}

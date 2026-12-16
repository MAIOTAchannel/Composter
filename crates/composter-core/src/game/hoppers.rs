//! Hoppers and the container transfer rules they share with droppers
//! (`HopperBlockEntity`, `WorldlyContainer`, `ChestBlock.getContainer`).
//!
//! A hopper ticks every game tick: its cooldown counts down, and when it is off cooldown and
//! enabled (not powered) it first pushes one item into the container it faces, then pulls one
//! item from the container above it or collects item entities in the box above it. Any
//! transfer starts an 8-tick cooldown. Containers are addressed through an [`Inv`]: one block
//! entity, or the two halves of a double chest (the right half first). Furnaces expose
//! different slots per side, shulker boxes refuse shulker boxes.
//!
//! Not modelled: container entities (hopper minecarts, chest minecarts), the immediate pickup
//! of item entities that fall into the hopper between its ticks (`entityInside`), and the
//! other container blocks without a transfer implementation.

use composter_data::{blocks, items, tags};
use composter_world::{BlockEntity, BlockPos, BlockState, Face};

use super::Game;
use super::chunks::container_kind;
use super::composter::{COMPOSTER, compost_chance, level_of};
use super::furnaces::furnace_kind;
use super::phys::Bx;
use crate::extension::Event;
use crate::session::ItemStack;

/// Game ticks between two transfers of a hopper (`HopperBlockEntity.MOVE_ITEM_SPEED`).
pub(super) const MOVE_ITEM_SPEED: i32 = 8;

const HOPPER: &str = "minecraft:hopper";

/// A container made of one block entity, or of the two halves of a double chest.
#[derive(Clone, Debug)]
pub(super) struct Inv {
    /// The block entity type of the (first) block.
    pub(super) kind: &'static str,
    /// One position, or two for a double chest: slots `0..27` of the first, then the second.
    /// Empty for a container entity.
    parts: Vec<BlockPos>,
    /// A chest boat or a container minecart: its window container holds the slots.
    pub(super) entity: Option<i32>,
}

/// The `kind` of the [`Inv`] of a container entity.
pub(super) const VEHICLE: &str = "minecraft:vehicle";

impl Inv {
    /// The container of a chest boat or container minecart.
    pub(super) fn of_vehicle(id: i32) -> Inv {
        Inv {
            kind: VEHICLE,
            parts: Vec::new(),
            entity: Some(id),
        }
    }
}

pub(super) fn prop(state: BlockState, key: &str) -> Option<&'static str> {
    blocks::properties(state).find(|p| p.0 == key).map(|p| p.1)
}

pub(super) fn opposite(face: Face) -> Face {
    match face {
        Face::Down => Face::Up,
        Face::Up => Face::Down,
        Face::North => Face::South,
        Face::South => Face::North,
        Face::West => Face::East,
        Face::East => Face::West,
    }
}

pub(super) fn clockwise(face: Face) -> Face {
    match face {
        Face::North => Face::East,
        Face::East => Face::South,
        Face::South => Face::West,
        Face::West => Face::North,
        other => other,
    }
}

/// The slots reachable through `face` of a container (`getSlotsForFace`).
pub(super) fn slots_for_face(kind: &str, size: usize, face: Face) -> Vec<usize> {
    if kind == "minecraft:brewing_stand" {
        return match face {
            Face::Up => vec![3],
            Face::Down => vec![0, 1, 2, 3],
            _ => vec![0, 1, 2, 4],
        };
    }
    if furnace_kind(kind).is_some() {
        return match face {
            Face::Down => vec![2, 1],
            Face::Up => vec![0],
            _ => vec![1],
        };
    }
    (0..size).collect()
}

pub(super) fn max_stack(stack: &ItemStack) -> u8 {
    items::max_stack_size(stack.item).max(1)
}

fn is_bucket(stack: &ItemStack) -> bool {
    items::name(stack.item) == Some("minecraft:bucket")
}

impl Game {
    // ---- containers as seen by hoppers ----

    /// The container of the block at `pos`: a chest, barrel, shulker box, furnace, hopper,
    /// dropper or dispenser in a loaded chunk. A chest that is half of a double chest gives
    /// both halves (`ChestBlock.getContainer`, ignoring a block on top of the chest).
    pub(super) fn block_inv(&mut self, pos: BlockPos) -> Option<Inv> {
        let state = self.block_at(pos)?;
        if blocks::name(state) == Some(COMPOSTER) {
            return Some(Inv {
                kind: COMPOSTER,
                parts: vec![pos],
                entity: None,
            });
        }
        if matches!(
            blocks::name(state),
            Some(super::bookshelf::BOOKSHELF | super::pot::POT)
        ) {
            if !self.chunks.ensure_data_entity(pos) {
                return None;
            }
            let kind = if super::bookshelf::is_bookshelf(state) {
                super::bookshelf::BOOKSHELF
            } else {
                super::pot::POT
            };
            return Some(Inv {
                kind,
                parts: vec![pos],
                entity: None,
            });
        }
        let kind = container_kind(state)?;
        if !self.chunks.ensure_container(pos) {
            return None;
        }
        self.unpack_loot(pos, None);
        let mut parts = vec![pos];
        if matches!(kind, "minecraft:chest" | "minecraft:trapped_chest")
            && let (Some(side), Some(facing)) = (
                prop(state, "type").filter(|t| *t != "single"),
                composter_blocks::piston::facing(state),
            )
        {
            let towards = if side == "left" {
                clockwise(facing)
            } else {
                opposite(clockwise(facing))
            };
            let other = towards.offset(pos);
            let partner = self.block_at(other).filter(|s| {
                blocks::block_id(*s) == blocks::block_id(state)
                    && composter_blocks::piston::facing(*s) == Some(facing)
                    && prop(*s, "type").is_some_and(|t| t != "single" && t != side)
            });
            if partner.is_some() && self.chunks.ensure_container(other) {
                self.unpack_loot(other, None);
                if side == "right" {
                    parts.push(other);
                } else {
                    parts.insert(0, other);
                }
            }
        }
        Some(Inv { kind, parts, entity: None })
    }

    /// `HopperBlockEntity.getContainerAt(level, pos)`: the container block at `pos`, else a
    /// container entity within a block-sized box around its centre.
    pub(super) fn container_inv_at(&mut self, pos: BlockPos) -> Option<Inv> {
        if let Some(inv) = self.block_inv(pos) {
            return Some(inv);
        }
        let centre = [f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5];
        self.entity_inv_near(centre)
    }

    pub(super) fn inv_len(&self, inv: &Inv) -> usize {
        if let Some(id) = inv.entity {
            return self.vehicle_slots(id).map_or(0, <[_]>::len);
        }
        inv.parts
            .iter()
            .map(|pos| {
                self.chunks
                    .container(*pos)
                    .map_or(0, |(items, _)| items.len())
            })
            .sum()
    }

    /// `(block, slot of that block)` of slot `slot` of `inv`.
    fn locate(&self, inv: &Inv, mut slot: usize) -> Option<(BlockPos, u8)> {
        for pos in &inv.parts {
            let len = self.chunks.container(*pos)?.0.len();
            if slot < len {
                return Some((*pos, slot as u8));
            }
            slot -= len;
        }
        None
    }

    fn inv_get(&self, inv: &Inv, slot: usize) -> Option<Option<ItemStack>> {
        if let Some(id) = inv.entity {
            return self.vehicle_slots(id)?.get(slot).cloned();
        }
        let (pos, local) = self.locate(inv, slot)?;
        self.chunks
            .container(pos)?
            .0
            .get(usize::from(local))
            .cloned()
    }

    fn inv_set(&mut self, inv: &Inv, slot: usize, item: Option<ItemStack>) {
        if let Some(id) = inv.entity {
            self.set_vehicle_slot(id, slot, item);
            return;
        }
        if let Some((pos, local)) = self.locate(inv, slot) {
            self.set_block_slot(pos, local, item);
        }
    }

    fn inv_is_empty(&self, inv: &Inv) -> bool {
        (0..self.inv_len(inv)).all(|slot| matches!(self.inv_get(inv, slot), Some(None)))
    }

    /// `HopperBlockEntity.isFullContainer`.
    fn inv_full_through(&self, inv: &Inv, face: Face) -> bool {
        if inv.kind == COMPOSTER {
            return face != Face::Up
                || !self
                    .block_at(inv.parts[0])
                    .and_then(level_of)
                    .is_some_and(|level| level < 7);
        }
        if inv.kind == super::bookshelf::BOOKSHELF {
            return (0..self.inv_len(inv)).all(|slot| self.inv_get(inv, slot).flatten().is_some());
        }
        slots_for_face(inv.kind, self.inv_len(inv), face)
            .into_iter()
            .all(|slot| {
                self.inv_get(inv, slot)
                    .flatten()
                    .is_some_and(|stack| stack.count >= max_stack(&stack))
            })
    }

    /// `Container.canPlaceItem` together with `canPlaceItemThroughFace`.
    fn inv_can_place(&self, inv: &Inv, slot: usize, stack: &ItemStack) -> bool {
        if furnace_kind(inv.kind).is_some() {
            return match slot {
                2 => false,
                1 => {
                    items::fuel_ticks(stack.item) > 0
                        || (is_bucket(stack)
                            && !self
                                .inv_get(inv, 1)
                                .flatten()
                                .is_some_and(|fuel| is_bucket(&fuel)))
                }
                _ => true,
            };
        }
        if inv.kind == "minecraft:brewing_stand" {
            return match slot {
                3 => super::brewing::is_ingredient(stack.item),
                4 => super::brewing::is_fuel(stack.item),
                0..=2 => {
                    super::brewing::is_bottle(stack.item)
                        && matches!(self.inv_get(inv, slot), Some(None))
                }
                _ => false,
            };
        }
        if inv.kind == super::crafter::CRAFTER {
            return self
                .crafter_at(inv.parts[0])
                .is_some_and(|c| super::crafter::can_place(c, slot));
        }
        if inv.kind == super::bookshelf::BOOKSHELF {
            return super::bookshelf::accepts(stack.item)
                && matches!(self.inv_get(inv, slot), Some(None));
        }
        inv.kind != super::shulker::BLOCK_ENTITY || !items::is_shulker_box(stack.item)
    }

    /// `canTakeItemThroughFace`.
    fn inv_can_take(&self, inv: &Inv, slot: usize, stack: &ItemStack, face: Face) -> bool {
        if inv.kind == "minecraft:brewing_stand" && slot == 3 {
            return items::name(stack.item) == Some("minecraft:glass_bottle");
        }
        if furnace_kind(inv.kind).is_some() && face == Face::Down && slot == 1 {
            return tags::item_has_tag(stack.item, "furnace_fuel_bottom_takeable");
        }
        true
    }

    /// The block of the container: its first block, or the block a container entity stands in.
    pub(super) fn inv_pos(&self, inv: &Inv) -> Option<BlockPos> {
        match inv.entity {
            Some(id) => self.vehicle_block(id),
            None => inv.parts.first().copied(),
        }
    }

    fn inv_take_one(&mut self, inv: &Inv, slot: usize) {
        if let Some(Some(mut stack)) = self.inv_get(inv, slot) {
            stack.count -= 1;
            self.inv_set(inv, slot, (stack.count > 0).then_some(stack));
        }
    }

    /// `HopperBlockEntity.addItem`: inserts `stack` into `inv` through `face` (every slot
    /// when `None`), merging first-fit like vanilla. Returns what did not fit. `from` is the
    /// block that moves the item (it decides the cooldown of an emptied target hopper).
    pub(super) fn inv_add_item(
        &mut self,
        from: Option<BlockPos>,
        inv: &Inv,
        mut stack: ItemStack,
        face: Option<Face>,
    ) -> Option<ItemStack> {
        if inv.kind == COMPOSTER {
            let pos = inv.parts[0];
            if face == Some(Face::Up)
                && let Some(state) = self.block_at(pos)
                && let Some(level @ 0..=6) = level_of(state)
                && let Some(chance) = compost_chance(stack.item)
            {
                self.add_compost_layer(pos, state, level, chance);
                stack.count -= 1;
                return (stack.count != 0).then_some(stack);
            }
            return Some(stack);
        }
        let size = self.inv_len(inv);
        let slots = match face {
            Some(face) => slots_for_face(inv.kind, size, face),
            None => (0..size).collect(),
        };
        for slot in slots {
            stack = self.try_move_in(from, inv, stack, slot)?;
        }
        Some(stack)
    }

    /// `HopperBlockEntity.tryMoveInItem`. `None`: nothing is left of `stack`.
    fn try_move_in(
        &mut self,
        from: Option<BlockPos>,
        inv: &Inv,
        mut stack: ItemStack,
        slot: usize,
    ) -> Option<ItemStack> {
        let Some(current) = self.inv_get(inv, slot) else {
            return Some(stack);
        };
        if !self.inv_can_place(inv, slot, &stack) {
            return Some(stack);
        }
        let was_empty = self.inv_is_empty(inv);
        let moved = match current {
            None => {
                self.inv_set(inv, slot, Some(stack));
                stack = ItemStack::new(0, 0);
                true
            }
            Some(mut cur) if cur.count <= max_stack(&cur) && cur.stacks_with(&stack) => {
                let count = stack.count.min(max_stack(&stack).saturating_sub(cur.count));
                if count > 0 {
                    stack.count -= count;
                    cur.count += count;
                    self.inv_set(inv, slot, Some(cur));
                }
                count > 0
            }
            Some(_) => false,
        };
        if moved && was_empty && inv.kind == HOPPER {
            self.arm_emptied_hopper(from, inv.parts[0]);
        }
        (stack.count > 0).then_some(stack)
    }

    /// A hopper that received an item while empty starts its cooldown, one tick shorter when
    /// it already ticked this game tick after the hopper that fed it.
    fn arm_emptied_hopper(&mut self, from: Option<BlockPos>, target: BlockPos) {
        let Some(cooldown) = self.hopper_cooldown(target) else {
            return;
        };
        if cooldown > MOVE_ITEM_SPEED {
            return;
        }
        let ticked = self.chunks.hoppers.get(&target).copied().unwrap_or(0);
        let skip = from
            .and_then(|from| self.chunks.hoppers.get(&from).copied())
            .is_some_and(|from_ticked| ticked >= from_ticked);
        self.set_hopper_cooldown(target, MOVE_ITEM_SPEED - i32::from(skip));
    }

    // ---- the hopper block entity ----

    pub(super) fn hopper_cooldown(&self, pos: BlockPos) -> Option<i32> {
        match self.chunks.get(pos.chunk())?.block_entity(pos)? {
            BlockEntity::Hopper { cooldown, .. } => Some(*cooldown),
            _ => None,
        }
    }

    pub(super) fn set_hopper_cooldown(&mut self, pos: BlockPos, value: i32) {
        if self.hopper_cooldown(pos).is_none_or(|old| old == value) {
            return;
        }
        if let Some(chunk) = self.chunks.edit(pos.chunk())
            && let Some(BlockEntity::Hopper { cooldown, .. }) = chunk.block_entity_mut(pos)
        {
            *cooldown = value;
        }
    }

    /// `HopperBlockEntity.pushItemsTick` for every loaded hopper.
    pub(super) fn tick_hoppers(&mut self) {
        let now = self.chunks.tick;
        let mut positions: Vec<BlockPos> = self.chunks.hoppers.keys().copied().collect();
        // `Level.tickBlockEntities` runs the tickers in the order they were added.
        positions.sort_by_key(|p| self.chunks.hopper_order.get(p).copied().unwrap_or(u64::MAX));
        for pos in positions {
            if self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            let state = self
                .block_at(pos)
                .filter(|state| blocks::name(*state) == Some(HOPPER));
            let (Some(state), Some(cooldown)) = (state, self.hopper_cooldown(pos)) else {
                self.chunks.hoppers.remove(&pos);
                self.chunks.hopper_order.remove(&pos);
                continue;
            };
            self.chunks.hoppers.insert(pos, now);
            let cooldown = cooldown.saturating_sub(1);
            if cooldown > 0 {
                self.set_hopper_cooldown(pos, cooldown);
                continue;
            }
            self.set_hopper_cooldown(pos, 0);
            self.try_move_items(pos, state);
        }
    }

    /// `HopperBlockEntity.tryMoveItems` with the hopper's own suck action: push, pull, and
    /// start the cooldown when anything moved.
    fn try_move_items(&mut self, pos: BlockPos, state: BlockState) -> bool {
        if self.hopper_cooldown(pos).is_none_or(|c| c > 0) || prop(state, "enabled") != Some("true")
        {
            return false;
        }
        let Some(hopper) = self.block_inv(pos) else {
            return false;
        };
        let mut changed = false;
        if !self.inv_is_empty(&hopper) {
            changed = self.hopper_eject(pos, state, &hopper);
        }
        if !self.hopper_full(&hopper) {
            changed |= self.hopper_suck(pos, &hopper);
        }
        if changed {
            self.set_hopper_cooldown(pos, MOVE_ITEM_SPEED);
        }
        changed
    }

    fn hopper_full(&self, hopper: &Inv) -> bool {
        (0..self.inv_len(hopper)).all(|slot| {
            self.inv_get(hopper, slot)
                .flatten()
                .is_some_and(|stack| stack.count == max_stack(&stack))
        })
    }

    /// Fires [`Event::InventoryMoveItem`]; the stack to move, or `None` when a plugin vetoed it.
    pub(super) fn move_item_allowed(
        &mut self,
        source: BlockPos,
        destination: BlockPos,
        initiator: BlockPos,
        item: ItemStack,
    ) -> Option<ItemStack> {
        self.move_item_between(source, None, destination, None, initiator, item)
    }

    /// [`Game::move_item_allowed`] where either side may be a container entity (its position is the
    /// block it stands in).
    pub(super) fn move_item_between(
        &mut self,
        source: BlockPos,
        source_entity: Option<i32>,
        destination: BlockPos,
        destination_entity: Option<i32>,
        initiator: BlockPos,
        item: ItemStack,
    ) -> Option<ItemStack> {
        let mut event = Event::InventoryMoveItem {
            source,
            destination,
            initiator,
            item,
            source_entity,
            destination_entity,
            cancelled: false,
        };
        self.fire(&mut event);
        match event {
            Event::InventoryMoveItem {
                item,
                cancelled: false,
                ..
            } if item.count > 0 => Some(item),
            _ => None,
        }
    }

    /// `ejectItems`: one item into the container the hopper faces.
    fn hopper_eject(&mut self, pos: BlockPos, state: BlockState, hopper: &Inv) -> bool {
        let Some(facing) = composter_blocks::piston::facing(state) else {
            return false;
        };
        let front = self.hopper_search(pos, facing.offset(pos), true);
        let Some(target) = self.container_inv_at(front) else {
            return false;
        };
        let face = opposite(facing);
        if self.inv_full_through(&target, face) {
            return false;
        }
        for slot in 0..self.inv_len(hopper) {
            let Some(Some(mut one)) = self.inv_get(hopper, slot) else {
                continue;
            };
            one.count = 1;
            let Some(one) = self.move_item_between(pos, hopper.entity, front, target.entity, pos, one) else {
                return false;
            };
            if self
                .inv_add_item(Some(pos), &target, one, Some(face))
                .is_none()
            {
                self.inv_take_one(hopper, slot);
                return true;
            }
        }
        false
    }

    /// `HopperInventorySearchEvent`: the container the hopper at `pos` uses instead of the one at `search`
    /// (the block above it, or in front of it for `destination`), as a plugin left it. Only built while a
    /// plugin listens (`interest::HOPPER_SEARCH`).
    fn hopper_search(&mut self, pos: BlockPos, search: BlockPos, destination: bool) -> BlockPos {
        if !self.wants(crate::extension::interest::HOPPER_SEARCH) {
            return search;
        }
        let mut nums = self.block_nums(pos);
        nums.extend([
            f64::from(search.x),
            f64::from(search.y),
            f64::from(search.z),
            f64::from(u8::from(destination)),
            0.0,
            0.0,
            0.0,
            0.0,
        ]);
        self.occur("hopper_search", Vec::new(), &mut nums);
        if nums.len() >= 12 && nums[8] != 0.0 {
            BlockPos::new(nums[9] as i32, nums[10] as i32, nums[11] as i32)
        } else {
            search
        }
    }

    /// `suckInItems`: one item from the container above, or from an item entity above.
    fn hopper_suck(&mut self, pos: BlockPos, hopper: &Inv) -> bool {
        let above = Face::Up.offset(pos);
        let container_at = self.hopper_search(pos, above, false);
        if let Some(source) = self.block_inv(container_at) {
            if source.kind == COMPOSTER {
                if let Some(state) = self.block_at(container_at)
                    && level_of(state) == Some(8)
                    && let Some(meal) = items::id("minecraft:bone_meal")
                    && self
                        .inv_add_item(Some(container_at), hopper, ItemStack::new(meal, 1), None)
                        .is_none()
                {
                    self.empty_composter(container_at, state);
                    return true;
                }
                return false;
            }
            let size = self.inv_len(&source);
            for slot in slots_for_face(source.kind, size, Face::Down) {
                if self.take_one_from(container_at, hopper, &source, slot, Face::Down) {
                    return true;
                }
            }
            return false;
        }
        // `getEntityContainer`: a container minecart or chest boat in the cell above.
        let centre = [f64::from(pos.x) + 0.5, f64::from(pos.y) + 1.5, f64::from(pos.z) + 0.5];
        if let Some(source) = self.entity_inv_near(centre) {
            let size = self.inv_len(&source);
            for slot in slots_for_face(source.kind, size, Face::Down) {
                if self.take_one_from(container_at, hopper, &source, slot, Face::Down) {
                    return true;
                }
            }
            return false;
        }
        let blocked = self.block_at(above).is_some_and(|state| {
            blocks::is_solid_full_cube(state)
                && !matches!(
                    blocks::name(state),
                    Some("minecraft:beehive" | "minecraft:bee_nest")
                )
        });
        if blocked {
            return false;
        }
        // The box above the hopper: from 11/16 up to two blocks over its base.
        let area = Bx {
            min: [
                f64::from(pos.x),
                f64::from(pos.y) + 11.0 / 16.0,
                f64::from(pos.z),
            ],
            max: [
                f64::from(pos.x) + 1.0,
                f64::from(pos.y) + 2.0,
                f64::from(pos.z) + 1.0,
            ],
        };
        let mut ids: Vec<i32> = self
            .items
            .iter()
            .filter(|(_, item)| item.stack.count > 0 && item.bbox().intersects(&area))
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        for id in ids {
            let Some(stack) = self.items.get(&id).map(|item| item.stack.clone()) else {
                continue;
            };
            let mut event = Event::InventoryPickupItem {
                hopper: pos,
                item_entity: id,
                hopper_entity: None,
                cancelled: false,
            };
            self.fire(&mut event);
            if matches!(
                event,
                Event::InventoryPickupItem {
                    cancelled: true,
                    ..
                }
            ) {
                continue;
            }
            match self.inv_add_item(None, hopper, stack, None) {
                None => {
                    self.remove_item(id);
                    return true;
                }
                Some(left) => {
                    if let Some(item) = self.items.get_mut(&id) {
                        item.stack = left;
                    }
                }
            }
        }
        false
    }

    /// `tryTakeInItemFromSlot`.
    pub(super) fn take_one_from(
        &mut self,
        source_pos: BlockPos,
        hopper: &Inv,
        source: &Inv,
        slot: usize,
        face: Face,
    ) -> bool {
        let Some(Some(stack)) = self.inv_get(source, slot) else {
            return false;
        };
        if !self.inv_can_take(source, slot, &stack, face) {
            return false;
        }
        let mut one = stack;
        one.count = 1;
        let Some(hopper_pos) = self.inv_pos(hopper) else {
            return false;
        };
        let Some(one) =
            self.move_item_between(source_pos, source.entity, hopper_pos, hopper.entity, hopper_pos, one)
        else {
            return false;
        };
        if self
            .inv_add_item(Some(source_pos), hopper, one, None)
            .is_none()
        {
            self.inv_take_one(source, slot);
            return true;
        }
        false
    }
}

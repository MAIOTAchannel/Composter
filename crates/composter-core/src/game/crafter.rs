//! The crafter (`CrafterBlock`, `CrafterBlockEntity`, `CrafterMenu`).
//!
//! A crafter keeps a 3 x 3 grid in its block entity ([`composter_world::Crafter`]). A rising
//! power edge sets `triggered` and schedules a craft 4 ticks later; the craft matches the
//! grid against the crafting recipes, throws (or inserts into the container in front) the
//! result and the remainders, uses up one of every item in the grid and shows `crafting` for
//! 6 ticks. With no recipe the fail sound plays.
//!
//! An empty slot can be disabled from the window; a disabled slot takes no item (and a
//! comparator counts it as filled). The window shows the result of the grid in a display-only
//! slot (the slot after the nine, [`RESULT_SLOT`]) and the slot states as data slots.
//!
//! Not modelled: the recipe cache and the smoke
//! particles of the craft.

use composter_blocks::redstone;
use composter_data::{blocks, items, recipes};
use composter_world::{BlockEntity, BlockPos, BlockState, Crafter, Face};

use super::Game;
use super::hoppers::{opposite, prop};
use crate::session::{ItemStack, Slot, ViewUpdate};

pub(super) const CRAFTER: &str = "minecraft:crafter";
/// `level.scheduleTick(pos, this, 4)`.
const CRAFT_DELAY: u64 = 4;
/// `CrafterBlockEntity.setCraftingTicksRemaining(6)`.
const CRAFTING_TICKS: i32 = 6;
/// The display-only result slot of the window, after the nine grid slots.
pub(super) const RESULT_SLOT: u8 = 9;
/// The data slot with the powered flag (`CrafterBlockEntity.DATA_TRIGGERED`).
const DATA_TRIGGERED: u8 = 9;

/// The face the crafter ejects through (`FrontAndTop.front`).
pub(super) fn front(state: BlockState) -> Option<Face> {
    let name = prop(state, "orientation")?.split('_').next()?;
    Some(match name {
        "down" => Face::Down,
        "up" => Face::Up,
        "north" => Face::North,
        "south" => Face::South,
        "west" => Face::West,
        "east" => Face::East,
        _ => return None,
    })
}

/// `CrafterBlockEntity.canPlaceItem` for slot `slot` of `crafter`.
pub(super) fn can_place(crafter: &Crafter, slot: usize) -> bool {
    if crafter.is_disabled(slot) {
        return false;
    }
    let Some(held) = crafter.items.get(slot) else {
        return false;
    };
    let Some(current) = held else {
        return true;
    };
    if current.count >= items::max_stack_size(current.item).max(1) {
        return false;
    }
    // `smallerStackExist`: fill the emptier of two equal stacks first.
    !crafter
        .items
        .iter()
        .enumerate()
        .skip(slot + 1)
        .any(|(n, other)| {
            !crafter.is_disabled(n)
                && match other {
                    None => true,
                    Some(other) => other.count < current.count && other.stacks_with(current),
                }
        })
}

/// `getRedstoneSignal`: the filled and disabled slots.
pub(super) fn comparator_signal(crafter: &Crafter) -> u8 {
    (0..Crafter::SLOTS)
        .filter(|&n| crafter.items[n].is_some() || crafter.is_disabled(n))
        .count() as u8
}

/// The recipe result of the grid (`CrafterBlock.getPotentialResults` + `assemble`).
fn grid_result(crafter: &Crafter) -> Option<ItemStack> {
    grid_recipe(crafter).map(|(_, stack)| stack)
}

/// The recipe the grid matches (its name) and what it makes.
fn grid_recipe(crafter: &Crafter) -> Option<(&'static str, ItemStack)> {
    let cells: Vec<Option<u32>> = crafter
        .items
        .iter()
        .map(|c| c.as_ref().map(|s| s.item))
        .collect();
    let found = recipes::match_crafting(&cells, 3, 3)?;
    let name = recipes::get(found.recipe).map_or("", |r| r.name);
    Some((
        name,
        super::inventory::sanitize_stack(&crate::crafting::crafted_stack(&found))?,
    ))
}

fn with_props(state: BlockState, changes: &[(&str, &str)]) -> BlockState {
    let name = blocks::name(state).unwrap_or(CRAFTER);
    let props: Vec<(&str, &str)> = blocks::properties(state)
        .map(|(key, value)| {
            changes
                .iter()
                .find(|(k, _)| *k == key)
                .map_or((key, value), |c| (c.0, c.1))
        })
        .collect();
    blocks::state_from_properties(name, &props).unwrap_or(state)
}

fn flag(state: BlockState, key: &str) -> bool {
    prop(state, key) == Some("true")
}

impl Game {
    pub(super) fn crafter_at(&self, pos: BlockPos) -> Option<&Crafter> {
        match self.chunks.entity(pos) {
            Some(BlockEntity::Crafter(crafter)) => Some(crafter),
            _ => None,
        }
    }

    pub(super) fn crafter_mut(&mut self, pos: BlockPos) -> Option<&mut Crafter> {
        match self.chunks.entity_mut(pos) {
            Some(BlockEntity::Crafter(crafter)) => Some(crafter),
            _ => None,
        }
    }

    /// The crafter block player `i` has open.
    pub(super) fn open_crafter(&self, i: usize) -> Option<BlockPos> {
        let pos = self.container_pos(self.players[i].open_container_id()?)?;
        self.crafter_at(pos).map(|_| pos)
    }

    /// Whether slot `slot` of the open crafter window of player `i` is disabled (or the
    /// result slot, which never takes items).
    pub(super) fn crafter_slot_blocked(&self, i: usize, slot: u8) -> Option<bool> {
        let pos = self.open_crafter(i)?;
        Some(slot >= RESULT_SLOT || self.crafter_at(pos)?.is_disabled(usize::from(slot)))
    }

    /// The items of the window of the crafter at `pos`: the grid and the result display.
    pub(super) fn crafter_window_items(&self, pos: BlockPos) -> Vec<Option<ItemStack>> {
        let mut items = self
            .crafter_at(pos)
            .map(|c| c.items.clone())
            .unwrap_or_default();
        items.push(self.crafter_at(pos).and_then(grid_result));
        items
    }

    /// Sends the slot states of the crafter at `pos` to the player that opened it.
    pub(super) fn send_crafter_data(&mut self, i: usize, pos: BlockPos) {
        let Some(crafter) = self.crafter_at(pos) else {
            return;
        };
        let mut values: Vec<(u8, i32)> = (0..Crafter::SLOTS)
            .map(|n| (n as u8, i32::from(crafter.is_disabled(n))))
            .collect();
        values.push((DATA_TRIGGERED, i32::from(crafter.triggered)));
        let p = &mut self.players[i];
        for (index, value) in values {
            p.send(ViewUpdate::MenuData { index, value });
        }
    }

    /// The crafter at `pos` changed (a slot or a slot state): the viewers see the result
    /// and the slot states again.
    fn refresh_crafter_viewers(&mut self, pos: BlockPos, data: Option<usize>) {
        let Some(id) = self.containers.by_pos.get(&pos).copied() else {
            return;
        };
        let result = self.crafter_at(pos).and_then(grid_result);
        let state = data.and_then(|n| {
            self.crafter_at(pos)
                .map(|c| (n as u8, i32::from(c.is_disabled(n))))
        });
        for n in self.viewers_of(id) {
            let p = &mut self.players[n];
            p.send(ViewUpdate::SetSlot {
                slot: Slot::Container(RESULT_SLOT),
                item: result.clone(),
            });
            if let Some((index, value)) = state {
                p.send(ViewUpdate::MenuData { index, value });
            }
        }
    }

    /// A slot of the crafter at `pos` was written: `CrafterBlockEntity.setItem` enables a
    /// disabled slot that gets an item. False when this is not a crafter.
    pub(super) fn crafter_slot_written(&mut self, pos: BlockPos, slot: usize) -> bool {
        let Some(crafter) = self.crafter_mut(pos) else {
            return false;
        };
        let reenabled = crafter.items[slot].is_some() && crafter.is_disabled(slot);
        if reenabled {
            crafter.disabled &= !(1 << slot);
        }
        self.refresh_crafter_viewers(pos, reenabled.then_some(slot));
        true
    }

    /// `ServerboundContainerSlotStateChangedPacket`: slot `slot` of the open crafter is
    /// switched (`CrafterBlockEntity.setSlotState`, only for an empty slot).
    pub(super) fn crafter_slot_state(&mut self, i: usize, slot: u8, enabled: bool) {
        if self.players[i].game_mode == crate::session::GameMode::Spectator
            || usize::from(slot) >= Crafter::SLOTS
        {
            return;
        }
        let Some(pos) = self.open_crafter(i) else {
            return;
        };
        let n = usize::from(slot);
        let Some(crafter) = self.crafter_mut(pos) else {
            return;
        };
        if crafter.items[n].is_some() {
            return;
        }
        let changed = crafter.is_disabled(n) == enabled;
        if enabled {
            crafter.disabled &= !(1 << n);
        } else {
            crafter.disabled |= 1 << n;
        }
        if changed {
            self.notify_circuits(pos);
        }
        self.refresh_crafter_viewers(pos, Some(n));
    }

    /// `CrafterBlock.neighborChanged`: a rising power edge schedules the craft, a falling
    /// one clears `triggered` and `crafting`.
    pub(super) fn crafter_neighbor_changed(&mut self, pos: BlockPos, state: BlockState) {
        let powered = redstone::has_neighbor_signal(self, pos);
        let triggered = flag(state, "triggered");
        if powered && !triggered {
            self.schedule_circuit_tick(pos, CRAFT_DELAY);
            self.put_block(pos, with_props(state, &[("triggered", "true")]));
            self.set_crafter_triggered(pos, true);
        } else if !powered && triggered {
            self.put_block(
                pos,
                with_props(state, &[("triggered", "false"), ("crafting", "false")]),
            );
            self.set_crafter_triggered(pos, false);
        }
    }

    fn set_crafter_triggered(&mut self, pos: BlockPos, value: bool) {
        if let Some(crafter) = self.crafter_mut(pos) {
            crafter.triggered = value;
        }
        if let Some(id) = self.containers.by_pos.get(&pos).copied() {
            for n in self.viewers_of(id) {
                self.players[n].send(ViewUpdate::MenuData {
                    index: DATA_TRIGGERED,
                    value: i32::from(value),
                });
            }
        }
    }

    /// `CrafterBlockEntity.serverTick` for every crafter that is showing `crafting`.
    pub(super) fn tick_crafters(&mut self) {
        let active: Vec<BlockPos> = self.chunks.tickers.iter().copied().collect();
        for pos in active {
            let Some(crafter) = self.crafter_at(pos) else {
                continue;
            };
            let left = crafter.crafting_ticks - 1;
            if left < 0 {
                self.chunks.tickers.remove(&pos);
                continue;
            }
            if let Some(crafter) = self.crafter_mut(pos) {
                crafter.crafting_ticks = left;
            }
            if left == 0 {
                self.chunks.tickers.remove(&pos);
                if let Some(state) = self.block_at(pos).filter(|s| flag(*s, "crafting")) {
                    self.apply_block_changes(
                        &[(pos, with_props(state, &[("crafting", "false")]))],
                        super::blocks::ContainerFate::Discard,
                    );
                }
            }
        }
    }

    /// The scheduled tick of a crafter: `CrafterBlock.dispenseFrom`.
    pub(super) fn crafter_craft(&mut self, pos: BlockPos, state: BlockState) {
        if !self.chunks.ensure_container(pos) {
            return;
        }
        let Some(crafter) = self.crafter_at(pos).cloned() else {
            return;
        };
        let Some((recipe, result)) = grid_recipe(&crafter) else {
            self.block_sound(pos, "block.crafter.fail", 1.0, 1.0, None);
            return;
        };
        let Some(facing) = front(state) else {
            return;
        };
        let remainders: Vec<ItemStack> = crafter
            .items
            .iter()
            .flatten()
            .filter_map(|s| items::use_remainder(s.item))
            .map(|item| ItemStack::new(item, 1))
            .collect();
        // `CrafterCraftEvent`: a plugin may veto the craft, replace the result or change the remaining items.
        let mut stacks = vec![Some(result)];
        stacks.extend(remainders.iter().cloned().map(Some));
        let (cancelled, _, stacks) = self.block_occurrence(
            "crafter_craft",
            vec![recipe.to_owned()],
            pos,
            &[],
            stacks,
        );
        if cancelled {
            return;
        }
        let mut stacks = stacks.into_iter();
        let Some(result) = stacks.next().flatten().filter(|s| s.count > 0) else {
            self.block_sound(pos, "block.crafter.fail", 1.0, 1.0, None);
            return;
        };
        let remainders: Vec<ItemStack> = stacks.flatten().filter(|s| s.count > 0).collect();
        if let Some(entity) = self.crafter_mut(pos) {
            entity.crafting_ticks = CRAFTING_TICKS;
        }
        self.chunks.tickers.insert(pos);
        self.put_block(pos, with_props(state, &[("crafting", "true")]));
        self.crafter_dispense(pos, facing, result, recipe);
        for rest in remainders {
            self.crafter_dispense(pos, facing, rest, recipe);
        }
        for slot in 0..Crafter::SLOTS {
            let Some(Some(mut stack)) = self.crafter_at(pos).map(|c| c.items[slot].clone()) else {
                continue;
            };
            stack.count -= 1;
            self.set_block_slot(pos, slot as u8, (stack.count > 0).then_some(stack));
        }
    }

    /// `CRAFTER_RECIPE_CRAFTED` for every player within the 17 block cube around the crafter.
    fn trigger_crafter_recipe_crafted(&mut self, pos: BlockPos, recipe: &str) {
        let ingredients: Vec<ItemStack> = self
            .crafter_at(pos)
            .map(|c| c.items.iter().flatten().cloned().collect())
            .unwrap_or_default();
        let centre = [f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5];
        let near: Vec<usize> = self
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.dim == self.dim
                    && (p.position.x - centre[0]).abs() <= 8.5
                    && (p.position.y - centre[1]).abs() <= 8.5
                    && (p.position.z - centre[2]).abs() <= 8.5
            })
            .map(|(i, _)| i)
            .collect();
        for i in near {
            let ctx = super::triggers::Ctx {
                recipe: Some(recipe.to_owned()),
                ingredients: ingredients.clone(),
                ..Default::default()
            };
            self.fire_trigger(i, "crafter_recipe_crafted", &ctx);
        }
    }

    /// `CrafterBlock.dispenseItem`: into the container in front, or thrown out of the front.
    fn crafter_dispense(&mut self, pos: BlockPos, facing: Face, stack: ItemStack, recipe: &str) {
        let mut remaining = Some(stack);
        if let Some(target) = self.container_inv_at(facing.offset(pos)) {
            let into_crafter = self.crafter_at(facing.offset(pos)).is_some();
            let face = Some(opposite(facing));
            if into_crafter {
                // A crafter takes the result one item at a time, so it spreads over the grid.
                while let Some(mut left) = remaining.take() {
                    let mut one = left.clone();
                    one.count = 1;
                    if self.inv_add_item(Some(pos), &target, one, face).is_some() {
                        remaining = Some(left);
                        break;
                    }
                    left.count -= 1;
                    remaining = (left.count > 0).then_some(left);
                }
            } else if let Some(left) = remaining.take() {
                remaining = self.inv_add_item(Some(pos), &target, left, face);
            }
        }
        if let Some(rest) = remaining {
            self.spawn_dispensed_stack(pos, facing, rest);
            self.trigger_crafter_recipe_crafted(pos, recipe);
            self.block_sound(pos, "block.crafter.craft", 1.0, 1.0, None);
        }
    }
}

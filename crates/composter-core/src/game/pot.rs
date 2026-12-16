//! Decorated pots (`DecoratedPotBlock`, `DecoratedPotBlockEntity`, `PotDecorations`).
//!
//! * A click with an item puts one into the pot when the pot is empty or holds the same item
//!   (same components) below its stack limit; the pot wobbles (positive), plays
//!   `block.decorated_pot.insert` with a pitch that follows how full it is, and one item is
//!   used up (creative keeps it). Anything else, and an empty-handed click, only wobbles
//!   (negative) with `block.decorated_pot.insert_fail`.
//! * The pot never gives items to a hand; hoppers and droppers move items in and out one at
//!   a time, and the comparator reads the fullness of the single slot.
//! * `sherds` (back, left, right, front) come from the `pot_decorations` component of the
//!   placed item. Breaking a pot that is not cracked drops a decorated pot item that keeps
//!   them; a cracked pot (a pickaxe-class tool, or a projectile) drops the sherds instead.
//!   The held item drops either way.

use composter_data::{blocks, items};
use composter_nbt::Tag;
use composter_world::{BlockEntity, BlockPos, BlockState, Component, DecoratedPot, ItemStack};

use super::Game;
use super::fluids::property;
use crate::components;
use crate::session::{Hand, ViewUpdate};

pub(super) const POT: &str = "minecraft:decorated_pot";
/// The component that carries the sherds on the item.
const DECORATIONS: &str = "minecraft:pot_decorations";
/// `WobbleStyle.POSITIVE.ordinal()` and `NEGATIVE.ordinal()`.
const WOBBLE_POSITIVE: u8 = 0;
const WOBBLE_NEGATIVE: u8 = 1;

pub(super) fn is_pot(state: BlockState) -> bool {
    blocks::name(state) == Some(POT)
}

/// The sherd item names of `sherds` in the order back, left, right, front.
pub(crate) fn sherd_names(sherds: &Component) -> [Option<String>; 4] {
    let Tag::Compound(c) = &sherds.0 else {
        return [None, None, None, None];
    };
    ["back", "left", "right", "front"].map(|side| match c.get(side) {
        Some(Tag::String(id)) => Some(id.clone()),
        Some(Tag::Compound(entry)) => entry.get_str("id").map(str::to_owned),
        _ => None,
    })
}

/// The sherds of the `pot_decorations` component of an item.
pub(crate) fn decorations_of(stack: &ItemStack) -> Option<Component> {
    components::get(stack, DECORATIONS).map(Component)
}

impl Game {
    fn pot_at(&self, pos: BlockPos) -> Option<&DecoratedPot> {
        match self.chunks.entity(pos)? {
            BlockEntity::DecoratedPot(pot) => Some(pot),
            _ => None,
        }
    }

    /// `DecoratedPotBlockEntity.wobble`: a block event (type 1) everybody viewing sees.
    pub(super) fn pot_wobble(&mut self, pos: BlockPos, positive: bool) {
        let Some(state) = self.block_at(pos) else {
            return;
        };
        let chunk = pos.chunk();
        let data = if positive {
            WOBBLE_POSITIVE
        } else {
            WOBBLE_NEGATIVE
        };
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::BlockEvent {
                    pos,
                    state,
                    kind: 1,
                    data,
                });
            }
        }
    }

    /// `DecoratedPotBlock.useItemOn` / `useWithoutItem`. True when the click is consumed.
    pub(super) fn use_decorated_pot(&mut self, i: usize, hand: Hand, pos: BlockPos) -> bool {
        if !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        // `getTheItem` unpacks a pending loot table first.
        self.unpack_loot(pos, None);
        let Some(pot) = self.pot_at(pos).cloned() else {
            return false;
        };
        let held = self.players[i].inventory[self.hand_slot(i, hand)].clone();
        if let Some(held) = held {
            let max = items::max_stack_size(held.item).max(1);
            let fits = match &pot.item {
                None => true,
                Some(inside) => inside.stacks_with(&held) && inside.count < max,
            };
            if fits {
                let mut one = held.clone();
                one.count = 1;
                let count = match &pot.item {
                    None => 1,
                    Some(inside) => inside.count + 1,
                };
                if let Some(BlockEntity::DecoratedPot(stored)) = self.chunks.entity_mut(pos) {
                    stored.item = Some(ItemStack { count, ..one });
                }
                self.consume_hand_item(i, hand);
                self.pot_wobble(pos, true);
                let bend = f32::from(count) / f32::from(max);
                self.block_sound(
                    pos,
                    "block.decorated_pot.insert",
                    1.0,
                    0.7 + 0.5 * bend,
                    None,
                );
                self.send_block_entity(pos);
                self.notify_circuits(pos);
                return true;
            }
        }
        if hand != Hand::Main {
            return false;
        }
        self.block_sound(pos, "block.decorated_pot.insert_fail", 1.0, 1.0, None);
        self.pot_wobble(pos, false);
        true
    }

    /// The pot at `pos` was placed from `stack`: it takes the item's sherds.
    pub(super) fn pot_placed(&mut self, pos: BlockPos, stack: &ItemStack) {
        if !self.block_at(pos).is_some_and(is_pot) || !self.chunks.ensure_data_entity(pos) {
            return;
        }
        if let Some(sherds) = decorations_of(stack)
            && let Some(BlockEntity::DecoratedPot(pot)) = self.chunks.entity_mut(pos)
        {
            pot.sherds = Some(sherds);
            self.send_block_entity(pos);
        }
    }

    /// The stack a broken pot drops in place of its plain loot: the decorated pot item with
    /// its sherds, or (cracked pot) one item per sherd. `None` for a block that is no pot.
    pub(super) fn pot_loot(&mut self, pos: BlockPos, state: BlockState) -> Option<Vec<ItemStack>> {
        if !is_pot(state) {
            return None;
        }
        let sherds = self.chunks.pot_sherds.get(&pos).cloned();
        let cracked = property(state, "cracked") == Some("true");
        if cracked {
            let names = sherds.as_ref().map(sherd_names).unwrap_or_default();
            // The loot table of a cracked pot yields nothing of its own; the dynamic drop is
            // the four sherds, left, back, front, right.
            let order = [1, 0, 3, 2];
            return Some(
                order
                    .into_iter()
                    .filter_map(|n| names[n].as_deref())
                    .filter_map(items::id)
                    .map(|id| ItemStack::new(id, 1))
                    .collect(),
            );
        }
        let sherds = sherds?;
        let mut stack = ItemStack::new(items::id(POT)?, 1);
        components::set(&mut stack, DECORATIONS, Some(sherds.0));
        Some(vec![stack])
    }

    #[cfg(test)]
    pub(super) fn pot_state(&self, pos: BlockPos) -> Option<DecoratedPot> {
        self.pot_at(pos).cloned()
    }
}

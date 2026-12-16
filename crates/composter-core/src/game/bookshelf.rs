//! Chiseled bookshelves (`ChiseledBookShelfBlock`, `ChiseledBookShelfBlockEntity`,
//! `SelectableSlotContainer`).
//!
//! * The front face (the face `facing` points to) is a grid of two rows and three columns; the
//!   click position picks the slot (`getHitSlot`: slots count from the top left, row by row).
//! * A book (`#minecraft:bookshelf_books`) goes into an empty slot (one item, creative keeps
//!   it); an empty hand, or a click on an occupied slot, takes the book out. Clicking an empty
//!   slot with anything else does nothing.
//! * `slot_N_occupied` follows the items, `last_interacted_slot` remembers the slot touched
//!   last, and the comparator reads it plus one (0 when nothing was touched).
//! * Hoppers and droppers insert books one at a time into empty slots and hoppers take them
//!   out (the slot is bookshelf-books only, one item per slot).

use composter_data::{blocks, items, tags};
use composter_world::{BlockEntity, BlockPos, BlockState, ChiseledBookshelf, Face, ItemStack};

use super::Game;
use super::blocks::ContainerFate;
use super::fluids::{property, with_property};
use crate::session::Hand;

pub(super) const BOOKSHELF: &str = "minecraft:chiseled_bookshelf";

pub(super) fn is_bookshelf(state: BlockState) -> bool {
    blocks::name(state) == Some(BOOKSHELF)
}

/// Whether `item` may be stored (`#minecraft:bookshelf_books`).
pub(super) fn accepts(item: u32) -> bool {
    tags::item_has_tag(item, "bookshelf_books")
}

fn facing(state: BlockState) -> Face {
    match property(state, "facing") {
        Some("south") => Face::South,
        Some("west") => Face::West,
        Some("east") => Face::East,
        _ => Face::North,
    }
}

/// `SelectableSlotContainer.getSection`.
fn section(relative: f32, sections: i32) -> i32 {
    let pixel = relative * 16.0;
    let size = 16.0 / sections as f32;
    ((pixel / size).floor() as i32).clamp(0, sections - 1)
}

/// `SelectableSlotContainer.getHitSlot` for the bookshelf: the slot a click at `cursor` (the
/// position inside the block) on `face` picks, `None` when the face is not the front.
pub(super) fn hit_slot(state: BlockState, face: Face, cursor: [f32; 3]) -> Option<usize> {
    let front = facing(state);
    if face != front {
        return None;
    }
    let x = match front {
        Face::North => 1.0 - cursor[0],
        Face::South => cursor[0],
        Face::West => cursor[2],
        Face::East => 1.0 - cursor[2],
        _ => return None,
    };
    let row = section(1.0 - cursor[1], 2);
    let column = section(x, 3);
    Some((column + row * 3) as usize)
}

/// The comparator signal of a bookshelf (`getLastInteractedSlot() + 1`).
pub(super) fn comparator_signal(shelf: &ChiseledBookshelf) -> u8 {
    (shelf.last_interacted_slot + 1).clamp(0, 15) as u8
}

impl Game {
    fn bookshelf_at(&self, pos: BlockPos) -> Option<&ChiseledBookshelf> {
        match self.chunks.entity(pos)? {
            BlockEntity::ChiseledBookshelf(shelf) => Some(shelf),
            _ => None,
        }
    }

    /// `ChiseledBookShelfBlockEntity.setItem` / `removeItem` / `updateState`: stores `stack` in
    /// `slot` (empty slots take `None`), remembers the slot and brings the occupancy
    /// properties in line. False when the slot does not take the item.
    pub(super) fn bookshelf_set(
        &mut self,
        pos: BlockPos,
        slot: usize,
        stack: Option<ItemStack>,
    ) -> bool {
        if slot >= 6 || stack.as_ref().is_some_and(|s| !accepts(s.item)) {
            return false;
        }
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        let was_occupied;
        if let Some(BlockEntity::ChiseledBookshelf(shelf)) = self.chunks.entity_mut(pos) {
            was_occupied = shelf.items[slot].is_some();
            if stack.is_none() && !was_occupied {
                return true;
            }
            shelf.items[slot] = stack;
            shelf.last_interacted_slot = slot as i32;
        } else {
            return false;
        }
        let items = self
            .bookshelf_at(pos)
            .map(|s| s.items.clone())
            .unwrap_or_default();
        let mut next = state;
        for (n, item) in items.iter().enumerate() {
            let key = format!("slot_{n}_occupied");
            let value = if item.is_some() { "true" } else { "false" };
            if let Some(updated) = with_property(next, &key, value) {
                next = updated;
            }
        }
        if next != state {
            self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
        }
        self.notify_circuits(pos);
        true
    }

    /// `ChiseledBookShelfBlock.useItemOn` / `useWithoutItem`. True when the click is consumed.
    pub(super) fn use_bookshelf(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        state: BlockState,
        face: Face,
        cursor: [f32; 3],
    ) -> bool {
        if !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        let slot = hit_slot(state, face, cursor);
        let held = self.players[i].inventory[self.hand_slot(i, hand)].clone();
        if let Some(book) = held.as_ref().filter(|b| accepts(b.item)) {
            let Some(slot) = slot else {
                return false;
            };
            if property(state, &format!("slot_{slot}_occupied")) != Some("true") {
                let enchanted = items::name(book.item) == Some("minecraft:enchanted_book");
                let mut one = book.clone();
                one.count = 1;
                if self.bookshelf_set(pos, slot, Some(one)) {
                    self.consume_hand_item(i, hand);
                    let sound = if enchanted {
                        "block.chiseled_bookshelf.insert_enchanted"
                    } else {
                        "block.chiseled_bookshelf.insert"
                    };
                    self.block_sound(pos, sound, 1.0, 1.0, None);
                }
                return true;
            }
        }
        if hand != Hand::Main {
            return false;
        }
        let Some(slot) = slot else {
            return false;
        };
        let taken = self.bookshelf_at(pos).and_then(|s| s.items[slot].clone());
        let Some(book) = taken else {
            return true;
        };
        self.bookshelf_set(pos, slot, None);
        let enchanted = items::name(book.item) == Some("minecraft:enchanted_book");
        let sound = if enchanted {
            "block.chiseled_bookshelf.pickup_enchanted"
        } else {
            "block.chiseled_bookshelf.pickup"
        };
        self.block_sound(pos, sound, 1.0, 1.0, None);
        self.give_or_throw(i, book);
        true
    }
}

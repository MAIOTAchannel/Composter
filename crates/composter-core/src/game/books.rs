//! Writable and written books (`WritableBookItem`, `WrittenBookItem`,
//! `ServerGamePacketListenerImpl.handleEditBook`).
//!
//! * Using a written book opens the reading screen (`ClientboundOpenBookPacket`); a writable
//!   book opens its editor on the client by itself.
//! * The edit packet carries the new pages; with a title the book is signed: it becomes a
//!   `written_book` with the author set to the player and generation 0.
//! * Limits: 100 pages of at most 1024 characters, titles of at most 32 characters.

use composter_nbt::{Compound, Tag};

use super::Game;
use crate::components;
use crate::session::{Hand, Slot, ViewUpdate};

const WRITABLE: &str = "minecraft:writable_book_content";
const WRITTEN: &str = "minecraft:written_book_content";
const MAX_PAGES: usize = 100;
const MAX_PAGE_CHARS: usize = 1024;
const MAX_TITLE_CHARS: usize = 32;

fn page_list(pages: Vec<String>) -> Tag {
    Tag::List(pages.into_iter().map(Tag::String).collect())
}

impl Game {
    /// `WrittenBookItem.use`: a signed book opens its screen. True when it did.
    pub(super) fn use_written_book(&mut self, i: usize, hand: Hand) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].as_ref() else {
            return false;
        };
        if composter_data::items::name(stack.item) != Some("minecraft:written_book") {
            return false;
        }
        self.players[i].send(ViewUpdate::OpenBook { hand });
        true
    }

    /// `ServerboundEditBookPacket`: a writable book in `slot` gets new pages, or is signed.
    pub(super) fn edit_book(
        &mut self,
        i: usize,
        slot: u8,
        pages: Vec<String>,
        title: Option<String>,
    ) {
        let index = usize::from(slot);
        let valid_slot = slot < 9 || slot == crate::session::OFFHAND_SLOT;
        if !valid_slot
            || pages.len() > MAX_PAGES
            || pages.iter().any(|p| p.chars().count() > MAX_PAGE_CHARS)
            || title
                .as_ref()
                .is_some_and(|t| t.chars().count() > MAX_TITLE_CHARS)
        {
            return;
        }
        let Some(mut stack) = self.players[i].inventory[index].clone() else {
            return;
        };
        if composter_data::items::name(stack.item) != Some("minecraft:writable_book") {
            return;
        }
        let signing = title.is_some();
        match title {
            None => {
                let mut content = Compound::default();
                content.insert("pages", page_list(pages));
                components::set(&mut stack, WRITABLE, Some(Tag::Compound(content)));
            }
            Some(title) => {
                let Some(written) = composter_data::items::id("minecraft:written_book") else {
                    return;
                };
                let author = self.players[i].profile.name.clone();
                let mut content = Compound::default();
                content.insert("title", Tag::String(title));
                content.insert("author", Tag::String(author));
                content.insert("generation", Tag::Int(0));
                content.insert("pages", page_list(pages));
                components::set(&mut stack, WRITABLE, None);
                components::set(&mut stack, WRITTEN, Some(Tag::Compound(content)));
                stack.item = written;
            }
        }
        if self.listening() {
            // PlayerEditBookEvent (`CraftEventFactory.handleEditBookEvent`): the plugin may change the
            // book (its meta, or whether it is signed) or veto the edit.
            let old = self.players[i].inventory[index].clone();
            let strs = vec![self.players[i].profile.uuid.to_string()];
            let mut nums = vec![f64::from(slot), f64::from(u8::from(signing))];
            let mut stacks = vec![old, Some(stack.clone())];
            let vetoed = self.occur_stacks("player_edit_book", strs, &mut nums, &mut stacks);
            let still_writable = self.players[i].inventory[index]
                .as_ref()
                .is_some_and(|s| composter_data::items::name(s.item) == Some("minecraft:writable_book"));
            if vetoed || !still_writable {
                self.reject_slots(i, &[Slot::Inventory(slot)]);
                return;
            }
            match stacks.get(1).cloned().flatten().and_then(|s| super::inventory::sanitize_stack(&s)) {
                Some(changed) => stack = changed,
                None => {
                    self.reject_slots(i, &[Slot::Inventory(slot)]);
                    return;
                }
            }
        }
        self.players[i].put_slot(Slot::Inventory(slot), Some(stack));
    }
}

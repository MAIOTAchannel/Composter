//! Lecterns (`LecternBlock`, `LecternBlockEntity`, `LecternMenu`).
//!
//! * A writable or written book (`#minecraft:lectern_books`) goes onto an empty lectern (one
//!   item, creative keeps it): `has_book` turns on, `powered` off, the page starts at 0.
//! * A click on a lectern with a book opens the reading screen. Java gets the lectern menu (one
//!   display slot and the page as data slot 0); the buttons are previous page (1), next page
//!   (2), take the book (3) and jump to page `n` (`100 + n`). Bedrock reads the book in its own
//!   screen and answers with a lectern update (page, and whether to take the book).
//! * Turning the page signals it: `powered` for two ticks, level event 1043 (page sound).
//!   `powered` is a redstone source (15, strong towards the block below).
//! * The comparator reads `floor(page / (pages - 1) * 14) + 1`.
//! * Breaking the lectern drops the book.

use composter_data::tags;
use composter_nbt::Tag;
use composter_world::{BlockEntity, BlockPos, BlockState, ItemStack, Lectern};

use super::Game;
use super::blocks::ContainerFate;
use super::fluids::{property, with_property};
use super::stations::StationKind;
use crate::components;
use crate::session::{Edition, GameMode, Hand};

pub(super) const LECTERN: &str = "minecraft:lectern";
const WRITABLE: &str = "minecraft:writable_book_content";
const WRITTEN: &str = "minecraft:written_book_content";

pub(super) fn is_lectern(state: BlockState) -> bool {
    composter_data::blocks::name(state) == Some(LECTERN)
}

/// Whether `stack` has book contents (`LecternBlockEntity.hasBook`).
pub(crate) fn has_contents(stack: &ItemStack) -> bool {
    components::has(stack, WRITTEN) || components::has(stack, WRITABLE)
}

/// The number of pages of a book (`LecternBlockEntity.getPageCount`).
pub(crate) fn page_count(book: &ItemStack) -> usize {
    for key in [WRITTEN, WRITABLE] {
        if let Some(Tag::Compound(c)) = components::get(book, key) {
            return match c.get("pages") {
                Some(Tag::List(pages)) => pages.len(),
                _ => 0,
            };
        }
    }
    0
}

/// `LecternBlockEntity.getRedstoneSignal`.
pub(super) fn comparator_signal(lectern: &Lectern) -> u8 {
    let Some(book) = &lectern.book else {
        return 0;
    };
    let pages = page_count(book);
    let progress = if pages > 1 {
        lectern.page as f32 / (pages as f32 - 1.0)
    } else {
        1.0
    };
    ((progress * 14.0).floor() as i32 + i32::from(has_contents(book))).clamp(0, 15) as u8
}

impl Game {
    fn lectern_at(&self, pos: BlockPos) -> Option<&Lectern> {
        match self.chunks.entity(pos)? {
            BlockEntity::Lectern(lectern) => Some(lectern),
            _ => None,
        }
    }

    /// The book on the lectern at `pos`.
    pub(super) fn lectern_book(&self, pos: BlockPos) -> Option<ItemStack> {
        self.lectern_at(pos).and_then(|l| l.book.clone())
    }

    /// The page the lectern at `pos` shows.
    pub(super) fn lectern_page(&self, pos: BlockPos) -> i32 {
        self.lectern_at(pos).map_or(0, |l| l.page)
    }

    /// `LecternBlock.resetBookState`: the lectern now holds (or no longer holds) a book.
    fn lectern_reset_state(&mut self, pos: BlockPos, state: BlockState, has_book: bool) {
        let mut next = state;
        for (key, value) in [
            ("powered", "false"),
            ("has_book", if has_book { "true" } else { "false" }),
        ] {
            if let Some(updated) = with_property(next, key, value) {
                next = updated;
            }
        }
        if next != state {
            self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
        }
        self.notify_circuits(pos);
        self.send_block_entity(pos);
    }

    /// `LecternBlock.tryPlaceBook`: one book from the hand goes onto the lectern.
    fn lectern_place_book(&mut self, i: usize, hand: Hand, pos: BlockPos, state: BlockState) {
        let Some(mut book) = self.players[i].inventory[self.hand_slot(i, hand)].clone() else {
            return;
        };
        book.count = 1;
        if let Some(BlockEntity::Lectern(lectern)) = self.chunks.entity_mut(pos) {
            lectern.book = Some(book);
            lectern.page = 0;
        }
        self.consume_hand_item(i, hand);
        self.lectern_reset_state(pos, state, true);
        self.block_sound(pos, "item.book.put", 1.0, 1.0, None);
    }

    /// `LecternBlock.useItemOn` / `useWithoutItem`. True when the click is consumed.
    pub(super) fn use_lectern(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        state: BlockState,
    ) -> bool {
        if !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        let held = self.players[i].inventory[self.hand_slot(i, hand)].clone();
        if property(state, "has_book") != Some("true") {
            if let Some(book) = &held
                && tags::item_has_tag(book.item, "lectern_books")
            {
                self.lectern_place_book(i, hand, pos, state);
                return true;
            }
            return match (&held, hand) {
                (None, Hand::Main) => false,
                (_, Hand::Main) => true,
                _ => false,
            };
        }
        if hand != Hand::Main {
            return false;
        }
        if self.players[i].profile.edition == Edition::Bedrock {
            // The Bedrock client opens its book screen itself.
            return true;
        }
        if !self.container_open_event(i, crate::session::ContainerKind::Lectern, pos) {
            return true;
        }
        self.open_station(i, StationKind::Lectern, pos);
        true
    }

    /// `LecternBlockEntity.setPage`: the new page, clamped; a changed page signals.
    pub(super) fn lectern_set_page(&mut self, pos: BlockPos, page: i32) {
        let Some(lectern) = self.lectern_at(pos).cloned() else {
            return;
        };
        let pages = lectern.book.as_ref().map_or(0, page_count) as i32;
        let page = page.clamp(0, (pages - 1).max(0));
        if page == lectern.page {
            return;
        }
        if let Some(BlockEntity::Lectern(stored)) = self.chunks.entity_mut(pos) {
            stored.page = page;
        }
        self.send_block_entity(pos);
        if let Some(state) = self.block_at(pos)
            && let Some(powered) = with_property(state, "powered", "true")
        {
            self.apply_block_changes(&[(pos, powered)], ContainerFate::Drop);
            self.schedule_circuit_tick(pos, 2);
            self.block_sound(pos, "item.book.page_turn", 1.0, 1.0, None);
            self.notify_circuits(pos);
        }
        self.lectern_data_changed(pos);
    }

    /// Players with this lectern's menu open see the page.
    fn lectern_data_changed(&mut self, pos: BlockPos) {
        let page = self.lectern_at(pos).map_or(0, |l| l.page);
        let ids: Vec<_> = self
            .containers
            .stations
            .iter()
            .filter(|(_, s)| s.kind == StationKind::Lectern && s.pos == pos)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            for i in 0..self.players.len() {
                if self.open_station_id(i).map(|(open, _)| open) == Some(id) {
                    self.send_station_data(i, id, page);
                }
            }
        }
    }

    /// The scheduled tick: `powered` falls again (`LecternBlock.tick`).
    pub(super) fn lectern_tick(&mut self, pos: BlockPos, state: BlockState) {
        if let Some(next) = with_property(state, "powered", "false")
            && next != state
        {
            self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
            self.notify_circuits(pos);
        }
    }

    /// `LecternMenu.clickMenuButton`.
    pub(super) fn lectern_button(&mut self, i: usize, pos: BlockPos, button: u8) {
        let page = self.lectern_at(pos).map_or(0, |l| l.page);
        match button {
            100..=u8::MAX => self.lectern_set_page(pos, i32::from(button) - 100),
            1 => self.lectern_set_page(pos, page - 1),
            2 => self.lectern_set_page(pos, page + 1),
            3 => {
                if matches!(
                    self.players[i].game_mode,
                    GameMode::Survival | GameMode::Creative
                ) {
                    self.lectern_take_book(i, pos);
                }
            }
            _ => {}
        }
    }

    /// The book goes to the player (or is thrown) and the lectern is empty.
    pub(super) fn lectern_take_book(&mut self, i: usize, pos: BlockPos) {
        let Some(state) = self.block_at(pos).filter(|s| is_lectern(*s)) else {
            return;
        };
        if self.listening()
            && let Some(lectern) = self.lectern_at(pos)
            && let Some(book) = lectern.book.clone()
        {
            // PlayerTakeLecternBookEvent (`LecternMenu.clickMenuButton`): a veto leaves the book where it is.
            let strs = vec![self.players[i].profile.uuid.to_string()];
            let mut nums = vec![f64::from(pos.x), f64::from(pos.y), f64::from(pos.z), f64::from(lectern.page)];
            if self.occur_stacks("player_take_lectern_book", strs, &mut nums, &mut vec![Some(book)]) {
                return;
            }
        }
        let book = match self.chunks.entity_mut(pos) {
            Some(BlockEntity::Lectern(lectern)) => {
                lectern.page = 0;
                lectern.book.take()
            }
            _ => None,
        };
        let Some(book) = book else {
            return;
        };
        self.lectern_reset_state(pos, state, false);
        // The open menus show the empty slot.
        let ids: Vec<_> = self
            .containers
            .stations
            .iter()
            .filter(|(_, s)| s.kind == StationKind::Lectern && s.pos == pos)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.set_container_item(id, 0, None);
        }
        self.give_or_throw(i, book);
    }

    /// The lectern window's only slot was emptied by a click (vanilla lets a player take the book
    /// out of it): the lectern no longer holds it (`LecternBlockEntity.bookAccess.removeItem`).
    pub(super) fn lectern_slot_changed(&mut self, id: crate::extension::ContainerId) {
        let Some(pos) = self.containers.stations.get(&id).map(|s| s.pos) else {
            return;
        };
        let held = self.container_slots(id).and_then(|s| s.first().cloned()).flatten();
        if held.is_some() {
            return;
        }
        let Some(state) = self.block_at(pos).filter(|s| is_lectern(*s)) else {
            return;
        };
        let had = match self.chunks.entity_mut(pos) {
            Some(BlockEntity::Lectern(lectern)) => {
                lectern.page = 0;
                lectern.book.take().is_some()
            }
            _ => false,
        };
        if had {
            self.lectern_reset_state(pos, state, false);
        }
    }

    /// A Bedrock lectern update: turn to `page`, or take the book.
    pub(super) fn lectern_update(&mut self, i: usize, pos: BlockPos, page: i32, take: bool) {
        if !self.may_use_block(i, pos)
            || !self
                .block_at(pos)
                .is_some_and(|s| is_lectern(s) && property(s, "has_book") == Some("true"))
        {
            return;
        }
        if take {
            if matches!(
                self.players[i].game_mode,
                GameMode::Survival | GameMode::Creative
            ) {
                self.lectern_take_book(i, pos);
            }
        } else {
            self.lectern_set_page(pos, page);
        }
    }

    #[cfg(test)]
    pub(super) fn lectern_state(&self, pos: BlockPos) -> Option<Lectern> {
        self.lectern_at(pos).cloned()
    }
}

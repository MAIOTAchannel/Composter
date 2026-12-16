//! Ender chests (`EnderChestBlock`, `PlayerEnderChestContainer`).
//!
//! Every player owns one 27-slot inventory, shared by all ender chests. It is stored in the
//! player file as `EnderItems` and lives in [`Player::ender`]. Using an ender chest (unless a
//! conducting block sits on top of it) opens a window-only container that starts as a copy of
//! it; closing the window (by the player, by leaving, by death) copies the slots back and drops
//! the container. A save while the window is open takes the live slots from the container.

use composter_data::blocks;
use composter_world::{BlockPos, BlockState};

use super::Game;
use crate::extension::ContainerId;
use crate::session::{ContainerKind, ViewUpdate};

/// Slots of an ender chest.
pub(super) const SLOTS: usize = 27;
const TITLE: &str = "Ender Chest";

impl Game {
    /// The player used an ender chest. True: the click is consumed (even when nothing opens).
    pub(super) fn use_ender_chest(&mut self, i: usize, pos: BlockPos, state: BlockState) -> bool {
        let above = composter_world::Face::Up.offset(pos);
        if self
            .block_at(above)
            .is_some_and(blocks::is_redstone_conductor)
        {
            return true;
        }
        if !self.container_open_event(i, ContainerKind::Generic { rows: 3 }, pos) {
            return true;
        }
        if !self.may_use_block(i, pos)
            || self.block_at(pos).and_then(blocks::name) != Some("minecraft:ender_chest")
        {
            return true;
        }
        self.prepare_open(i);
        let items = self.players[i].ender.clone();
        let id = self.containers.alloc();
        self.containers.windows.insert(
            id,
            super::containers::WindowContainer {
                title: TITLE.to_string(),
                items: items.clone(),
            },
        );
        let p = &mut self.players[i];
        p.window = Some(super::containers::Window::Generic {
            id,
            range_check: false,
        });
        p.ender_window = Some((id, pos));
        p.container_dirty = 0;
        p.send(ViewUpdate::OpenContainer {
            kind: ContainerKind::Generic { rows: 3 },
            title: TITLE.to_string(),
            pos: Some(pos),
            items,
        });
        self.ender_lid(pos, state, true);
        true
    }

    /// `Player.openInventory(player.getEnderChest())`: the ender chest window without a block. The player's own
    /// cell stands in for the chest's position (it is only used to close the lid of a real ender chest).
    pub(super) fn api_open_ender(&mut self, i: usize) -> bool {
        let pos = BlockPos::new(
            self.players[i].position.x.floor() as i32,
            self.players[i].position.y.floor() as i32,
            self.players[i].position.z.floor() as i32,
        );
        if !self.container_open_event(i, ContainerKind::Generic { rows: 3 }, pos) {
            return false;
        }
        self.prepare_open(i);
        let items = self.players[i].ender.clone();
        let id = self.containers.alloc();
        self.containers.windows.insert(
            id,
            super::containers::WindowContainer { title: TITLE.to_string(), items: items.clone() },
        );
        let p = &mut self.players[i];
        p.window = Some(super::containers::Window::Generic { id, range_check: false });
        p.ender_window = Some((id, pos));
        p.container_dirty = 0;
        p.send(ViewUpdate::OpenContainer { kind: ContainerKind::Generic { rows: 3 }, title: TITLE.to_string(), pos: None, items });
        true
    }

    fn ender_lid(&mut self, pos: BlockPos, state: BlockState, open: bool) {
        let chunk = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::ContainerLid { pos, state, open });
            }
        }
        let pitch = self.rng.next_f32() * 0.1 + 0.9;
        let sound = if open {
            "block.ender_chest.open"
        } else {
            "block.ender_chest.close"
        };
        self.block_sound(pos, sound, 0.5, pitch, None);
    }

    /// The window of the open ender chest ended: its slots become the player's again.
    pub(super) fn close_ender_window(&mut self, i: usize, id: ContainerId) {
        if let Some(window) = self.containers.windows.remove(&id) {
            self.players[i].ender = window.items;
        }
        if let Some((_, pos)) = self.players[i].ender_window.take()
            && let Some(state) = self.block_at(pos)
            && blocks::name(state) == Some("minecraft:ender_chest")
        {
            self.ender_lid(pos, state, false);
        }
    }

    /// Copies the live slots of an open ender chest window into the player (before a save).
    pub(super) fn sync_ender_from_window(&mut self, i: usize) {
        if let Some((id, _)) = self.players[i].ender_window
            && let Some(window) = self.containers.windows.get(&id)
        {
            self.players[i].ender = window.items.clone();
        }
    }
}

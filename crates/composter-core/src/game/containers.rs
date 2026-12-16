//! Containers and windows: chest-like blocks, window-only containers of the extension, the
//! crafting-table window, and the life of a player's window.
//!
//! * A **block container** (chest, trapped chest, barrel) keeps its 27 slots in its chunk
//!   ([`composter_world::BlockEntity::Container`], persisted by the chunk storage); changing them
//!   marks the chunk dirty. Its [`ContainerId`] is assigned when it is first needed and stays
//!   valid while the block exists and its chunk is loaded. When the block is removed or the
//!   chunk is unloaded, the id becomes invalid for good (ids are never reused; asking again
//!   later gives a new id) and every window on it closes.
//! * A **window-only container** exists only in memory, from `create_container` until
//!   `remove_container`.
//! * A player has at most one **window** ([`Window`]): a generic container (shared: every
//!   change is sent as `SetSlot` to all its viewers, through the per-player dirty bits flushed
//!   with the player's other slots) or a crafting table (a 3 x 3 grid that belongs to the
//!   player). Opening a window closes the earlier one.
//!
//! A window closes when the client closes it, when its container or block is gone (block
//! broken or replaced, chunk unloaded, container removed), when the player moves out of
//! vanilla's `stillValid` range of the block (`block_interaction_range + 4.0` = 8.5 blocks from
//! the eyes to the block's box; only for windows opened by using the block), when the player
//! becomes a spectator, dies or leaves ([`Game::close_window`]), and when the extension closes
//! it. On every close the cursor and crafting-grid items go back to the inventory or drop.

use std::collections::HashMap;

use composter_data::blocks;
use composter_world::{BlockEntity, BlockPos, BlockState, ChunkPos};
use uuid::Uuid;

use super::chunks::container_kind;
use super::furnaces::furnace_kind;
use super::mining::within_range;
use super::{Game, Player};
use crate::extension::{ContainerId, Event};
use crate::session::{ContainerKind, GameMode, ItemStack, ViewUpdate};

/// `Container.stillValidBlockEntity` / `AbstractContainerMenu.stillValid`: the block
/// interaction range (4.5) plus a buffer of 4.0.
const STILL_VALID_RANGE: f64 = 8.5;
/// Largest window-only container, in rows.
const MAX_ROWS: u8 = 6;
/// Longest container title accepted from the extension, in characters.
const MAX_TITLE_CHARS: usize = 256;

/// The window a player has open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Window {
    /// A generic container. `range_check`: opened by using its block, so it closes when the
    /// player moves away from the block.
    Generic { id: ContainerId, range_check: bool },
    /// A crafting table: the crafting grid is 3 x 3 while it is open. `pos`: the table block
    /// it was opened with (the window closes when the block is gone or out of range).
    CraftingTable { pos: Option<BlockPos> },
}

pub(super) struct WindowContainer {
    pub(super) title: String,
    pub(super) items: Vec<Option<ItemStack>>,
}

/// Every container id in use.
#[derive(Default)]
pub(super) struct Containers {
    /// The last id handed out.
    last_id: u64,
    pub(super) windows: HashMap<ContainerId, WindowContainer>,
    /// The enchanting table, anvil and grindstone windows (their containers are in `windows`).
    pub(super) stations: HashMap<ContainerId, super::stations::Station>,
    blocks: HashMap<ContainerId, BlockPos>,
    /// Double chests (`CompoundContainer`): the window of the pair, its first half (the `right`
    /// chest, slots 0..27) and its second half (the `left` chest, slots 27..54). The window
    /// copy in `windows` is kept in step with both blocks.
    pub(super) doubles: HashMap<ContainerId, (BlockPos, BlockPos)>,
    // A plugin may retain the combined inventory after the last viewer closes it.
    exposed_pairs: std::collections::HashSet<ContainerId>,
    pub(super) by_pos: HashMap<BlockPos, ContainerId>,
    /// The window containers that hold the slots of a chest boat or container minecart, with the
    /// vehicle's entity id.
    pub(super) vehicles: HashMap<ContainerId, i32>,
    /// The window of a plugin container (`Bukkit.createInventory`) that is not a chest: the hopper (5 slots) and the
    /// dispenser and dropper (3 x 3) shapes. Every other window container is a chest-like grid.
    pub(super) window_shapes: HashMap<ContainerId, ContainerKind>,
}

impl Containers {
    pub(super) fn alloc(&mut self) -> ContainerId {
        self.last_id += 1;
        ContainerId(self.last_id)
    }
}

impl Player {
    /// The generic container this player has open.
    pub(super) fn open_container_id(&self) -> Option<ContainerId> {
        match self.window {
            Some(Window::Generic { id, .. }) => Some(id),
            _ => None,
        }
    }
}

fn default_title(pos_kind: Option<&str>) -> &'static str {
    match pos_kind {
        Some("minecraft:furnace") => "Furnace",
        Some("minecraft:smoker") => "Smoker",
        Some("minecraft:blast_furnace") => "Blast Furnace",
        Some("minecraft:barrel") => "Barrel",
        Some("minecraft:hopper") => "Item Hopper",
        Some("minecraft:brewing_stand") => "Brewing Stand",
        Some("minecraft:dropper") => "Dropper",
        Some("minecraft:dispenser") => "Dispenser",
        Some("minecraft:crafter") => "Crafter",
        Some(super::shulker::BLOCK_ENTITY) => "Shulker Box",
        _ => "Chest",
    }
}

fn menu_kind(state: Option<BlockState>, rows: u8) -> ContainerKind {
    match state.and_then(container_kind) {
        Some(super::shulker::BLOCK_ENTITY) => ContainerKind::ShulkerBox {
            facing: state
                .and_then(composter_blocks::piston::facing)
                .unwrap_or(crate::session::Face::Up),
        },
        Some(id) if let Some(kind) = furnace_kind(id) => ContainerKind::Furnace(kind),
        Some("minecraft:hopper") => ContainerKind::Hopper,
        Some("minecraft:brewing_stand") => ContainerKind::BrewingStand,
        Some("minecraft:dropper") => ContainerKind::Dropper,
        Some("minecraft:dispenser") => ContainerKind::Dispenser,
        Some("minecraft:crafter") => ContainerKind::Crafter,
        _ => ContainerKind::Generic { rows },
    }
}

impl Game {
    // ---- containers ----

    /// The slots of a container, if it exists.
    pub(super) fn container_slots(&self, id: ContainerId) -> Option<&[Option<ItemStack>]> {
        if let Some(w) = self.containers.windows.get(&id) {
            return Some(&w.items);
        }
        let pos = self.containers.blocks.get(&id)?;
        self.chunks.container(*pos).map(|(items, _)| items)
    }

    fn container_title(&self, id: ContainerId) -> String {
        if let Some(w) = self.containers.windows.get(&id) {
            return w.title.clone();
        }
        let Some(pos) = self.containers.blocks.get(&id) else {
            return String::new();
        };
        match self.chunks.container(*pos) {
            Some((_, Some(name))) => name.to_string(),
            _ => default_title(self.block_at(*pos).and_then(container_kind)).to_string(),
        }
    }

    pub(super) fn container_pos(&self, id: ContainerId) -> Option<BlockPos> {
        self.containers
            .blocks
            .get(&id)
            .copied()
            .or_else(|| self.containers.doubles.get(&id).map(|d| d.0))
    }

    /// The other half of the double chest at `pos`, with the chest block of `pos` first
    /// (`ChestBlock.getConnectedDirection`).
    fn chest_partner(&self, pos: BlockPos) -> Option<BlockPos> {
        let state = self.block_at(pos)?;
        let name = blocks::name(state)?;
        if !(matches!(name, "minecraft:chest" | "minecraft:trapped_chest")
            || composter_data::tags::block_has_tag(state, "copper_chests"))
        {
            return None;
        }
        let prop = |s: BlockState, key: &str| {
            blocks::properties(s).find(|(k, _)| *k == key).map(|(_, v)| v)
        };
        let (facing, kind) = (prop(state, "facing")?, prop(state, "type")?);
        // Clockwise of the facing is the side of the `left` half's partner.
        let (dx, dz) = match (facing, kind) {
            ("north", "left") | ("south", "right") => (1, 0),
            ("north", "right") | ("south", "left") => (-1, 0),
            ("east", "left") | ("west", "right") => (0, 1),
            ("east", "right") | ("west", "left") => (0, -1),
            _ => return None,
        };
        let other = BlockPos {
            x: pos.x + dx,
            y: pos.y,
            z: pos.z + dz,
        };
        let o = self.block_at(other)?;
        let opposite = if kind == "left" { "right" } else { "left" };
        (blocks::name(o) == Some(name)
            && prop(o, "facing") == Some(facing)
            && prop(o, "type") == Some(opposite))
        .then_some(other)
    }

    /// The halves of the container of the chest at `pos` in container order (`right` first), or
    /// `pos` alone.
    pub(super) fn chest_halves(&self, pos: BlockPos) -> Vec<BlockPos> {
        match self.chest_partner(pos) {
            None => vec![pos],
            Some(other) => {
                let right = self
                    .block_at(pos)
                    .is_some_and(|s| blocks::properties(s).any(|(k, v)| k == "type" && v == "right"));
                if right { vec![pos, other] } else { vec![other, pos] }
            }
        }
    }

    /// The number of players that have the chest half at `pos` open (alone or as part of a
    /// double chest).
    pub(super) fn player_viewers_at(&self, pos: BlockPos) -> usize {
        let mut ids: Vec<ContainerId> = self.doubles_of(pos).into_iter().map(|(id, _)| id).collect();
        ids.extend(self.containers.by_pos.get(&pos).copied());
        ids.into_iter().map(|id| self.viewers_of(id).len()).sum()
    }

    /// A copper golem opens or closes a lid (`ContainerOpenersCounter` with a mob as opener).
    pub(super) fn golem_lid(&mut self, pos: BlockPos, open: bool, golem: Uuid) {
        self.container_lid_by(pos, open, Some(golem));
    }

    /// The window container of the double chest the block at `pos` is half of, created on
    /// first use from both blocks. None for a single chest.
    pub(super) fn double_chest_id(&mut self, pos: BlockPos) -> Option<ContainerId> {
        let partner = self.chest_partner(pos)?;
        let state = self.block_at(pos)?;
        let is_right = blocks::properties(state).any(|(k, v)| k == "type" && v == "right");
        let (first, second) = if is_right { (pos, partner) } else { (partner, pos) };
        self.block_container_id(first)?;
        self.block_container_id(second)?;
        if let Some((id, _)) = self
            .containers
            .doubles
            .iter()
            .find(|(_, d)| **d == (first, second))
        {
            return Some(*id);
        }
        let mut items = self.chunks.container(first)?.0.to_vec();
        items.extend_from_slice(self.chunks.container(second)?.0);
        let id = self.containers.alloc();
        self.containers.windows.insert(
            id,
            WindowContainer {
                title: "Large Chest".to_string(),
                items,
            },
        );
        self.containers.doubles.insert(id, (first, second));
        Some(id)
    }

    /// The double chest windows `pos` is a half of, with the slot offset of that half.
    fn doubles_of(&self, pos: BlockPos) -> Vec<(ContainerId, usize)> {
        self.containers
            .doubles
            .iter()
            .filter_map(|(id, (a, b))| {
                (*a == pos).then_some((*id, 0)).or((*b == pos).then_some((*id, 27)))
            })
            .collect()
    }

    pub(super) fn api_double_chest(&mut self, pos: BlockPos) -> Option<Vec<String>> {
        let id = self.double_chest_id(pos)?;
        let &(a, b) = self.containers.doubles.get(&id)?;
        self.containers.exposed_pairs.insert(id);
        Some(vec![
            id.0.to_string(),
            a.x.to_string(), a.y.to_string(), a.z.to_string(),
            b.x.to_string(), b.y.to_string(), b.z.to_string(),
        ])
    }

    /// The double chest is gone (a half broke, its chunk unloaded or the last viewer left).
    fn drop_double(&mut self, id: ContainerId) {
        self.containers.exposed_pairs.remove(&id);
        if self.containers.doubles.remove(&id).is_some() {
            self.containers.windows.remove(&id);
        }
    }

    pub(super) fn open_furnace(&self, i: usize) -> Option<BlockPos> {
        let pos = self.container_pos(self.players[i].open_container_id()?)?;
        self.furnace(pos).map(|_| pos)
    }

    /// Indices of the players who have `id` open.
    pub(super) fn viewers_of(&self, id: ContainerId) -> Vec<usize> {
        (0..self.players.len())
            .filter(|&n| self.players[n].open_container_id() == Some(id))
            .collect()
    }

    /// Sets one slot of a container (no checks of the stack) and marks it for every viewer.
    /// False when the container or the slot does not exist.
    pub(super) fn set_container_item(
        &mut self,
        id: ContainerId,
        slot: u8,
        item: Option<ItemStack>,
    ) -> bool {
        let n = usize::from(slot);
        let Some(current) = self.container_slots(id).and_then(|s| s.get(n)) else {
            return false;
        };
        if *current == item {
            return true;
        }
        if item
            .as_ref()
            .is_some_and(|stack| composter_data::items::is_shulker_box(stack.item))
            && self
                .container_pos(id)
                .and_then(|pos| self.block_at(pos))
                .and_then(container_kind)
                == Some(super::shulker::BLOCK_ENTITY)
        {
            return false;
        }
        if let Some(&(a, b)) = self.containers.doubles.get(&id) {
            let (pos, local) = if n < 27 { (a, n) } else { (b, n - 27) };
            return self.set_block_slot(pos, local as u8, item);
        }
        if let Some(w) = self.containers.windows.get_mut(&id) {
            w.items[n] = item;
        } else {
            let Some(pos) = self.container_pos(id) else {
                return false;
            };
            if !self.set_block_slot(pos, slot, item) {
                return false;
            }
        }
        for p in &mut self.players {
            if p.open_container_id() == Some(id) {
                p.container_dirty |= 1 << slot;
            }
        }
        true
    }

    /// Writes one slot of the block container at `pos` (no checks of the stack): the chunk
    /// becomes dirty, furnaces wake up, comparators are told and every viewer gets the slot.
    /// False when there is no such container slot.
    pub(super) fn set_block_slot(
        &mut self,
        pos: BlockPos,
        slot: u8,
        item: Option<ItemStack>,
    ) -> bool {
        let n = usize::from(slot);
        let Some(current) = self
            .chunks
            .container(pos)
            .and_then(|(items, _)| items.get(n))
        else {
            return false;
        };
        if *current == item {
            return true;
        }
        match self.chunks.entity(pos) {
            Some(BlockEntity::ChiseledBookshelf(_)) => {
                return self.bookshelf_set(pos, n, item);
            }
            Some(BlockEntity::DecoratedPot(_)) => {
                if let Some(BlockEntity::DecoratedPot(pot)) = self.chunks.entity_mut(pos) {
                    pot.item = item;
                }
                self.send_block_entity(pos);
                self.notify_circuits(pos);
                return true;
            }
            _ => {}
        }
        let reset_cook = slot == 0
            && match (current.as_ref(), item.as_ref()) {
                (Some(old), Some(new)) => !old.stacks_with(new),
                _ => true,
            };
        let Some((items, _)) = self.chunks.container_mut(pos) else {
            return false;
        };
        items[n] = item.clone();
        for (id, offset) in self.doubles_of(pos) {
            if let Some(w) = self.containers.windows.get_mut(&id) {
                w.items[offset + n] = item.clone();
            }
            for p in &mut self.players {
                if p.open_container_id() == Some(id) {
                    p.container_dirty |= 1 << (offset + n);
                }
            }
        }
        self.furnace_slot_changed(pos, reset_cook);
        self.brewing_slot_changed(pos);
        self.crafter_slot_written(pos, n);
        self.notify_circuits(pos);
        if let Some(id) = self.containers.by_pos.get(&pos).copied() {
            for p in &mut self.players {
                if p.open_container_id() == Some(id) {
                    p.container_dirty |= 1 << slot;
                }
            }
        }
        true
    }

    /// The id of the container of the chest-like block at `pos` (its chunk must be loaded),
    /// creating the container data if the block has none yet.
    pub(super) fn block_container_id(&mut self, pos: BlockPos) -> Option<ContainerId> {
        if !self.chunks.ensure_container(pos) {
            return None;
        }
        self.unpack_loot(pos, None);
        if let Some(id) = self.containers.by_pos.get(&pos) {
            return Some(*id);
        }
        let id = self.containers.alloc();
        self.containers.by_pos.insert(pos, id);
        self.containers.blocks.insert(id, pos);
        Some(id)
    }

    /// The container block at `pos` is gone (or became another kind of container): its id
    /// dies, its windows close, then `drops` are spawned at the block.
    pub(super) fn container_block_removed(&mut self, pos: BlockPos, drops: Vec<ItemStack>) {
        for (id, _) in self.doubles_of(pos) {
            self.close_viewers(id);
            self.drop_double(id);
        }
        if let Some(id) = self.containers.by_pos.remove(&pos) {
            self.containers.blocks.remove(&id);
            self.close_viewers(id);
        }
        for stack in drops {
            self.spawn_popped_item(pos, stack);
        }
    }

    /// The chunks were unloaded: their block containers lose their ids and close.
    pub(super) fn forget_containers_in(&mut self, chunks: &[ChunkPos]) {
        let mut gone: Vec<BlockPos> = self
            .containers
            .by_pos
            .keys()
            .filter(|p| chunks.contains(&p.chunk()))
            .copied()
            .collect();
        gone.sort_unstable_by_key(|p| (p.x, p.y, p.z));
        for pos in gone {
            self.container_block_removed(pos, Vec::new());
        }
    }

    /// Closes the windows of everybody viewing `id` (the core closes them).
    pub(super) fn close_viewers(&mut self, id: ContainerId) {
        for n in self.viewers_of(id) {
            if self.players[n].open_container_id() == Some(id) {
                self.close_window(n);
            }
        }
    }

    /// Lid animation and sound of a chest-like block opened by its first viewer or closed by
    /// its last.
    fn container_lid(&mut self, pos: BlockPos, open: bool, by: usize) {
        // A golem that still has the chest open keeps the lid up.
        if !open && self.chest_golems.get(&pos).is_some_and(|v| !v.is_empty()) {
            return;
        }
        let by = self.players.get(by).map(|p| p.profile.uuid);
        self.container_lid_by(pos, open, by);
    }

    pub(super) fn container_lid_by(&mut self, pos: BlockPos, open: bool, by: Option<Uuid>) {
        if self.furnace(pos).is_some() || self.brewing_stand(pos).is_some() {
            return;
        }
        let Some(state) = self.block_at(pos) else {
            return;
        };
        if matches!(
            container_kind(state),
            Some("minecraft:hopper" | "minecraft:dropper" | "minecraft:dispenser" | "minecraft:crafter")
        ) {
            return;
        }
        let chunk = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::ContainerLid { pos, state, open });
            }
        }
        let barrel_state = self
            .block_at(pos)
            .filter(|&state| container_kind(state) == Some("minecraft:barrel"));
        if let Some(state) = barrel_state {
            let props: Vec<_> = blocks::properties(state)
                .map(|(key, value)| {
                    if key == "open" {
                        (key, if open { "true" } else { "false" })
                    } else {
                        (key, value)
                    }
                })
                .collect();
            if let Some(next) = blocks::state_from_properties("minecraft:barrel", &props) {
                self.apply_block_changes(&[(pos, next)], super::blocks::ContainerFate::Discard);
            }
        }
        let id = self.block_at(pos).and_then(container_kind);
        let sound = match (id, open) {
            (Some("minecraft:barrel"), true) => "block.barrel.open",
            (Some("minecraft:barrel"), false) => "block.barrel.close",
            (Some(super::shulker::BLOCK_ENTITY), true) => "block.shulker_box.open",
            (Some(super::shulker::BLOCK_ENTITY), false) => "block.shulker_box.close",
            (_, true) => "block.chest.open",
            (_, false) => "block.chest.close",
        };
        let pitch = self.rng.next_f32() * 0.1 + 0.9;
        self.block_sound(pos, sound, 0.5, pitch, None);
        // `ContainerOpenersCounter`: the first opener and the last closer emit the event.
        if let Some(player) = by {
            let event = if open {
                super::sculk::GameEvent::ContainerOpen
            } else {
                super::sculk::GameEvent::ContainerClose
            };
            self.game_event(
                event,
                super::sculk::sensors::block_centre(pos),
                super::sculk::Source::entity(player),
            );
        }
    }

    // ---- windows ----

    /// Ends the window of player `i` before another one opens, or for good. The cursor and
    /// the crafting grid are returned first (while the window, and so the 3 x 3 grid, still
    /// exists), then the window is gone, the client is told (`notify`), the lid closes if this
    /// was the last viewer, and `ContainerClose` fires. Without a window only the items are
    /// returned.
    fn end_window(&mut self, i: usize, notify: bool) {
        self.return_transient_items(i);
        self.flush_slots(i);
        let Some(window) = self.players[i].window.take() else {
            return;
        };
        let p = &mut self.players[i];
        p.container_dirty = 0;
        if notify {
            p.send(ViewUpdate::CloseContainer);
        }
        let container = match window {
            Window::Generic { id, .. } if self.containers.stations.contains_key(&id) => {
                self.close_station(i, id);
                None
            }
            Window::Generic { id, .. } if self.players[i].ender_window.map(|w| w.0) == Some(id) => {
                self.close_ender_window(i, id);
                Some(id)
            }
            Window::Generic { id, .. } => {
                self.vehicle_window_closed(i, id);
                if let Some(pos) = self.container_pos(id)
                    && self.viewers_of(id).is_empty()
                {
                    self.container_lid(pos, false, i);
                    if let Some(&(_, second)) = self.containers.doubles.get(&id) {
                        self.container_lid(second, false, i);
                        if !self.containers.exposed_pairs.contains(&id) {
                            self.drop_double(id);
                        }
                    }
                }
                Some(id)
            }
            Window::CraftingTable { .. } => None,
        };
        let mut event = Event::ContainerClose {
            player: self.players[i].profile.uuid,
            container,
        };
        self.fire(&mut event);
    }

    /// Closes player `i`'s window on the core's initiative: the client is told
    /// (`ViewUpdate::CloseContainer`), cursor and crafting-grid items go back to the inventory
    /// (or drop) and `ContainerClose` fires. Without an open window only the cursor and grid
    /// items are returned (no event). This is the hook for death, the switch to spectator mode
    /// and every other forced close.
    pub(super) fn close_window(&mut self, i: usize) {
        self.end_window(i, true);
    }

    /// `ClientAction::CloseContainer`: the client closed its window (or its own inventory
    /// screen). Always fires `ContainerClose`.
    pub(super) fn client_close_window(&mut self, i: usize) {
        if self.players[i].window.is_some() {
            self.end_window(i, false);
            return;
        }
        self.return_transient_items(i);
        let mut event = Event::ContainerClose {
            player: self.players[i].profile.uuid,
            container: None,
        };
        self.fire(&mut event);
    }

    /// Before a window opens: the earlier window closes (with its event; the new
    /// `OpenContainer` tells the client), or the items of the inventory screen are returned.
    pub(super) fn prepare_open(&mut self, i: usize) {
        self.end_window(i, false);
    }

    /// Opens the generic container `id` for player `i`. False if it does not exist (any more,
    /// after the earlier window's close event).
    pub(super) fn open_generic(&mut self, i: usize, id: ContainerId, range_check: bool) -> bool {
        if self.container_slots(id).is_none() {
            return false;
        }
        self.prepare_open(i);
        let Some(items) = self.container_slots(id).map(<[_]>::to_vec) else {
            return false;
        };
        let pos = self.container_pos(id);
        let first = self.viewers_of(id).is_empty();
        let title = self.container_title(id);
        let mut kind = menu_kind(pos.and_then(|p| self.block_at(p)), (items.len() / 9) as u8);
        if let Some(shape) = self.containers.window_shapes.get(&id) {
            kind = *shape;
        }
        if self.containers.vehicles.contains_key(&id) && items.len() == 5 {
            // A hopper minecart shows the hopper window.
            kind = ContainerKind::Hopper;
        }
        let crafter = pos.filter(|_| kind == ContainerKind::Crafter);
        let items = match crafter {
            // The crafter's window also shows the result of its grid.
            Some(pos) => self.crafter_window_items(pos),
            None => items,
        };
        let progress = pos.and_then(|p| {
            self.furnace_progress(p)
                .or_else(|| self.brewing_progress(p))
        });
        let p = &mut self.players[i];
        p.window = Some(Window::Generic { id, range_check });
        p.storage_revision = p.storage_revision.wrapping_add(1);
        p.container_dirty = 0;
        if let Some(chest) = self.bundle_chest(i) {
            self.players[i].send(ViewUpdate::BundleChest(chest));
        }
        let p = &mut self.players[i];
        p.send(ViewUpdate::OpenContainer {
            kind,
            title,
            pos,
            items,
        });
        if let Some(progress) = progress {
            p.send(progress);
        }
        if let Some(pos) = crafter {
            self.send_crafter_data(i, pos);
        }
        if first && let Some(pos) = pos {
            self.container_lid(pos, true, i);
            if let Some(&(_, second)) = self.containers.doubles.get(&id) {
                self.container_lid(second, true, i);
            }
        }
        true
    }

    /// Direct bundle edits can use only real, nearby chest-like storage.
    /// A station, vehicle, private ender inventory or plugin window may look
    /// like a grid to Bedrock, but does not have these plain-slot semantics.
    pub(super) fn bundle_chest(&self, i: usize) -> Option<crate::bundle_move::ChestSession> {
        let Window::Generic {
            id,
            range_check: true,
        } = self.players[i].window?
        else {
            return None;
        };
        let valid = |pos| {
            self.in_still_valid_range(i, pos)
                && self.block_at(pos).is_some_and(|s| {
                    matches!(
                        blocks::name(s),
                        Some("minecraft:chest" | "minecraft:trapped_chest" | "minecraft:barrel")
                    ) || composter_data::tags::block_has_tag(s, "copper_chests")
                })
                && self
                    .chunks
                    .container(pos)
                    .is_some_and(|(slots, _)| slots.len() == 27)
        };
        let accessible = if let Some(&(a, b)) = self.containers.doubles.get(&id) {
            valid(a) && valid(b)
        } else {
            valid(*self.containers.blocks.get(&id)?)
        };
        accessible.then_some(crate::bundle_move::ChestSession {
            container: id,
            revision: self.players[i].storage_revision,
        })
    }

    /// Opens a crafting-table window for player `i` (`pos`: the table block used).
    pub(super) fn open_table(&mut self, i: usize, pos: Option<BlockPos>) {
        self.prepare_open(i);
        let p = &mut self.players[i];
        p.window = Some(Window::CraftingTable { pos });
        p.send(ViewUpdate::OpenContainer {
            kind: ContainerKind::CraftingTable,
            title: "Crafting".to_string(),
            pos,
            items: Vec::new(),
        });
    }

    /// Whether player `i` may keep the block at `pos` open.
    pub(super) fn in_still_valid_range(&self, i: usize, pos: BlockPos) -> bool {
        let p = &self.players[i];
        within_range(p.position, p.sneaking, pos, STILL_VALID_RANGE)
    }

    /// Closes player `i`'s window when it is no longer valid (vanilla checks `stillValid`
    /// every tick).
    pub(super) fn check_window(&mut self, i: usize) {
        let valid = match self.players[i].window {
            None => return,
            Some(Window::Generic { id, .. }) if self.containers.stations.contains_key(&id) => {
                self.station_valid(i, id)
            }
            Some(Window::Generic { id, range_check }) => {
                self.container_slots(id).is_some()
                    && self.vehicle_window_valid(i, id)
                    && (!range_check
                        || self
                            .container_pos(id)
                            .is_none_or(|pos| self.in_still_valid_range(i, pos))
                            && self
                                .containers
                                .doubles
                                .get(&id)
                                .is_none_or(|d| self.in_still_valid_range(i, d.1)))
            }
            Some(Window::CraftingTable { pos: None }) => true,
            Some(Window::CraftingTable { pos: Some(pos) }) => {
                self.block_at(pos).and_then(blocks::name) == Some("minecraft:crafting_table")
                    && self.in_still_valid_range(i, pos)
            }
        };
        if !valid {
            self.close_window(i);
        }
    }

    // ---- using blocks ----

    /// Fires `ContainerOpen`; true if not cancelled and the player is still there.
    pub(super) fn container_open_event(
        &mut self,
        i: usize,
        kind: ContainerKind,
        pos: BlockPos,
    ) -> bool {
        self.container_open_event_of(i, kind, pos, None)
    }

    /// [`Game::container_open_event`] for the inventory of the entity `entity` (a container vehicle).
    pub(super) fn container_open_event_of(
        &mut self,
        i: usize,
        kind: ContainerKind,
        pos: BlockPos,
        entity: Option<i32>,
    ) -> bool {
        let mut event = Event::ContainerOpen {
            player: self.players[i].profile.uuid,
            kind,
            pos,
            entity,
            cancelled: false,
        };
        self.fire(&mut event);
        !matches!(
            event,
            Event::ContainerOpen {
                cancelled: true,
                ..
            }
        ) && !self.players[i].closing
    }

    /// The player used a chest-like block.
    pub(super) fn use_container_block(&mut self, i: usize, pos: BlockPos) {
        let Some(state) = self
            .block_at(pos)
            .filter(|&state| container_kind(state).is_some())
        else {
            return;
        };
        let player = &self.players[i];
        if player.game_mode != GameMode::Spectator && self.chest_halves(pos).into_iter().any(|half| {
            let Some(BlockEntity::Container { metadata, .. }) = self.chunks.entity(half) else {
                return false;
            };
            !metadata.bytes().is_empty() && !matches_lock(metadata, player.inventory[usize::from(player.held)].as_ref())
        }) {
            self.players[i].send(ViewUpdate::ActionBar("Container is locked".to_owned()));
            return;
        }
        let kind = menu_kind(Some(state), 3);
        if let ContainerKind::ShulkerBox { facing } = kind
            && !self.shulker_lid_clear(pos, facing)
        {
            return;
        }
        if !self.container_open_event(i, kind, pos) {
            return;
        }
        // The extension may have changed the block or the player meanwhile.
        if !self.may_use_block(i, pos)
            || self
                .block_at(pos)
                .filter(|&now| container_kind(now).is_some())
                .is_none_or(|now| menu_kind(Some(now), 3) != kind)
        {
            return;
        }
        self.unpack_loot_chest(pos, Some(i));
        if let Some(id) = self
            .double_chest_id(pos)
            .or_else(|| self.block_container_id(pos))
        {
            self.open_generic(i, id, true);
        }
    }

    /// The player used a crafting table.
    pub(super) fn use_crafting_table(&mut self, i: usize, pos: BlockPos) {
        if !self.container_open_event(i, ContainerKind::CraftingTable, pos) {
            return;
        }
        if !self.may_use_block(i, pos)
            || self.block_at(pos).and_then(blocks::name) != Some("minecraft:crafting_table")
        {
            return;
        }
        self.open_table(i, Some(pos));
    }

    /// Whether player `i` may (still) use the block at `pos`.
    pub(super) fn may_use_block(&self, i: usize, pos: BlockPos) -> bool {
        let p = &self.players[i];
        !p.closing
            && p.game_mode != GameMode::Spectator
            && super::mining::within_reach(p.position, p.sneaking, pos)
    }

    // ---- the extension's view ----

    pub(super) fn api_create_container(&mut self, rows: u8, title: &str) -> Option<ContainerId> {
        if !(1..=MAX_ROWS).contains(&rows) {
            return None;
        }
        let id = self.containers.alloc();
        self.containers.windows.insert(
            id,
            WindowContainer {
                title: title.chars().take(MAX_TITLE_CHARS).collect(),
                items: vec![None; usize::from(rows) * 9],
            },
        );
        Some(id)
    }

    /// `InventoryView.setTitle` of a window-only container: the viewers get the window again with the new title
    /// (no close, no event), the slots stay.
    pub(super) fn api_set_container_title(&mut self, id: ContainerId, title: &str) -> bool {
        let Some(window) = self.containers.windows.get_mut(&id) else {
            return false;
        };
        window.title = title.chars().take(MAX_TITLE_CHARS).collect();
        let (title, items) = (window.title.clone(), window.items.clone());
        let kind = self
            .containers
            .window_shapes
            .get(&id)
            .copied()
            .unwrap_or_else(|| menu_kind(None, (items.len() / 9) as u8));
        for n in self.viewers_of(id) {
            self.players[n].send(ViewUpdate::OpenContainer {
                kind,
                title: title.clone(),
                pos: None,
                items: items.clone(),
            });
        }
        true
    }

    pub(super) fn api_remove_container(&mut self, id: ContainerId) -> bool {
        if !self.containers.windows.contains_key(&id) {
            return false;
        }
        // Closed while it still exists (its slots are flushed first), then discarded.
        self.close_viewers(id);
        self.containers.windows.remove(&id);
        self.containers.window_shapes.remove(&id);
        true
    }

    /// A window-only container of a non-chest shape (`hopper`, `dispenser`, `dropper`) for the plugin API.
    pub(super) fn api_create_shaped_container(&mut self, shape: &str, title: &str) -> Option<ContainerId> {
        let (kind, slots) = match shape {
            "hopper" => (ContainerKind::Hopper, 5),
            "dispenser" => (ContainerKind::Dispenser, 9),
            "dropper" => (ContainerKind::Dropper, 9),
            _ => return None,
        };
        let id = self.containers.alloc();
        self.containers.windows.insert(
            id,
            WindowContainer { title: title.chars().take(MAX_TITLE_CHARS).collect(), items: vec![None; slots] },
        );
        self.containers.window_shapes.insert(id, kind);
        Some(id)
    }

    pub(super) fn api_block_container(&mut self, pos: BlockPos) -> Option<ContainerId> {
        if !self.in_world_height(pos) || !self.chunks.ensure(pos.chunk()) {
            return None;
        }
        self.block_container_id(pos)
    }

    /// Validate the entire snapshot before touching slots, including double-chest views.
    pub(super) fn apply_container_snapshot(
        &mut self,
        pos: BlockPos,
        mut slots: Vec<Option<ItemStack>>,
        name: Option<String>,
        data: composter_world::ContainerMetadata,
    ) -> Option<()> {
        if slots.len() != 27 {
            return None;
        }
        for stack in slots.iter_mut().flatten() {
            *stack = super::inventory::sanitize_stack(stack)?;
        }
        if !self.chunks.ensure_container(pos) {
            return None;
        }
        let Some(BlockEntity::Container { items, custom_name, loot_table, metadata }) = self.chunks.entity_mut(pos) else {
            return None;
        };
        if items.len() != slots.len() {
            return None;
        }
        *custom_name = name;
        *metadata = data;
        if slots.iter().any(Option::is_some) {
            *loot_table = None;
        }
        for (i, slot) in slots.into_iter().enumerate() {
            if !self.set_block_slot(pos, i as u8, slot) {
                return None;
            }
        }
        if let Some(id) = self.containers.by_pos.get(&pos).copied() {
            self.flush_viewers(id);
        }
        for (id, _) in self.doubles_of(pos) {
            self.flush_viewers(id);
        }
        Some(())
    }

    pub(super) fn api_set_container_slot(
        &mut self,
        id: ContainerId,
        slot: u8,
        item: Option<ItemStack>,
    ) -> bool {
        let item = match item {
            None => None,
            Some(stack) => match super::inventory::sanitize_stack(&stack) {
                Some(s) => Some(s),
                None => return false,
            },
        };
        if !self.set_container_item(id, slot, item) {
            return false;
        }
        self.flush_viewers(id);
        true
    }

    /// Sends the pending slot changes of everybody viewing `id`.
    pub(super) fn flush_viewers(&mut self, id: ContainerId) {
        for n in self.viewers_of(id) {
            self.flush_slots(n);
        }
    }

    pub(super) fn api_container_viewers(&self, id: ContainerId) -> Vec<Uuid> {
        self.viewers_of(id)
            .into_iter()
            .map(|n| self.players[n].profile.uuid)
            .collect()
    }

    /// Slot `slot` of the generic container player `i` has open, if both exist.
    pub(super) fn open_container_slot(&self, i: usize, slot: u8) -> Option<Option<ItemStack>> {
        let id = self.players[i].open_container_id()?;
        self.container_slots(id)?.get(usize::from(slot)).cloned()
    }

    #[cfg(test)]
    pub(super) fn container_count(&self) -> (usize, usize) {
        (self.containers.windows.len(), self.containers.blocks.len())
    }
}

/// Named keys and explicit item/component predicates. Unknown constraints must not silently pass.
fn matches_lock(metadata: &composter_world::ContainerMetadata, held: Option<&ItemStack>) -> bool {
    use composter_nbt::Tag;
    let data = metadata.tags();
    let Some(lock) = data.get("lock") else { return true };
    if let Tag::String(name) = lock {
        return name.is_empty() || held.and_then(|s| s.meta.as_ref()).and_then(|m| m.custom_name.as_ref()) == Some(name);
    }
    let Some(lock) = lock.as_compound() else { return false };
    if lock.is_empty() {
        return true;
    }
    let Some(key) = held.and_then(composter_anvil::container_key) else { return false };
    lock.0.iter().all(|(field, value)| match (field.as_str(), value) {
        ("items", Tag::List(ids)) => key.get("items").is_some_and(|id| ids.contains(id)),
        ("items", Tag::String(_)) => key.get("items") == Some(value),
        ("components", Tag::Compound(required)) => {
            let actual = key.get("components").and_then(Tag::as_compound);
            required.0.iter().all(|(name, v)| actual.and_then(|c| c.get(name)) == Some(v))
        }
        _ => false,
    })
}

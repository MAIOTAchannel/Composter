//! The windows of the enchanting table, the anvil, the grindstone, the stonecutter, the loom,
//! the cartography table and the smithing table, and of a trading mob.
//!
//! Each is a window-only container of the player (2 or 3 slots, addressed as
//! [`Slot::Container`]) that lives from the use of the block until the window closes; the
//! items in it go back to the player on close, except a result. What makes each of them
//! special lives in [`super::enchanting`], [`super::anvil`] and [`super::grindstone`]; this
//! module holds the shared state and hooks them into opening, closing, validity checks and
//! the slot rules of [`super::inventory`].
//!
//! The window closes like a block window: when the block changes or leaves reach (the vanilla
//! `stillValid` of the menus: `4.5 + 4.0` blocks).

use composter_data::blocks;
use composter_world::BlockPos;

use super::Game;
use super::containers::{Window, WindowContainer};
use super::enchanting::{NO_OFFER, Offer};
use crate::extension::ContainerId;
use crate::session::{ContainerKind, ItemStack, Slot, ViewUpdate};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum StationKind {
    Enchanting,
    Anvil,
    Grindstone,
    Stonecutter,
    Loom,
    Cartography,
    Smithing,
    /// A villager's or trader's trading window (not a block).
    Merchant,
    Lectern,
    Beacon,
    /// The inventory screen of a mount (see mobs::mount_screen).
    Mount,
}

/// Slot numbers of a station's container.
pub(super) struct StationSlot;

impl StationSlot {
    pub const RESULT: u8 = 2;
}

impl StationKind {
    pub(super) fn container_kind(self) -> ContainerKind {
        match self {
            Self::Enchanting => ContainerKind::Enchanting,
            Self::Anvil => ContainerKind::Anvil,
            Self::Grindstone => ContainerKind::Grindstone,
            Self::Stonecutter => ContainerKind::Stonecutter,
            Self::Loom => ContainerKind::Loom,
            Self::Cartography => ContainerKind::Cartography,
            Self::Smithing => ContainerKind::Smithing,
            Self::Merchant => ContainerKind::Merchant,
            Self::Lectern => ContainerKind::Lectern,
            Self::Beacon => ContainerKind::Beacon,
            // The real menu is Station::menu.
            Self::Mount => ContainerKind::Mount {
                mob: -1,
                columns: 0,
                llama: false,
                saddle: false,
                armor: false,
            },
        }
    }

    pub(super) fn slots(self) -> usize {
        self.container_kind().container_slots().unwrap_or(0)
    }

    /// The slot of the result (`None` for the enchanting table, which has none).
    pub(super) fn result_slot(self) -> Option<u8> {
        self.container_kind().result_slot()
    }

    /// How many slots before the result take items.
    pub(super) fn inputs(self) -> usize {
        if matches!(self, Self::Lectern | Self::Mount) {
            return 0;
        }
        self.result_slot().map_or(2, usize::from)
    }

    fn title(self) -> &'static str {
        match self {
            Self::Enchanting => "Enchant",
            Self::Anvil => "Repair & Name",
            Self::Grindstone => "Repair & Disenchant",
            Self::Stonecutter => "Stonecutter",
            Self::Loom => "Loom",
            Self::Cartography => "Cartography Table",
            Self::Smithing => "Upgrade Gear",
            Self::Merchant => "Trade",
            Self::Lectern => "Lectern",
            Self::Beacon => "Beacon",
            Self::Mount => "Mount",
        }
    }

    /// Whether the block at `pos` is still this kind of block.
    fn is_block(self, name: Option<&str>) -> bool {
        match self {
            Self::Enchanting => name == Some("minecraft:enchanting_table"),
            Self::Anvil => matches!(
                name,
                Some("minecraft:anvil" | "minecraft:chipped_anvil" | "minecraft:damaged_anvil")
            ),
            Self::Grindstone => name == Some("minecraft:grindstone"),
            Self::Stonecutter => name == Some("minecraft:stonecutter"),
            Self::Loom => name == Some("minecraft:loom"),
            Self::Cartography => name == Some("minecraft:cartography_table"),
            Self::Smithing => name == Some("minecraft:smithing_table"),
            Self::Merchant => false,
            Self::Lectern => name == Some(super::lectern::LECTERN),
            Self::Beacon => name == Some("minecraft:beacon"),
            Self::Mount => false,
        }
    }

    /// The kind of the block at `pos`, if it is a station block.
    pub(super) fn of_block(name: Option<&str>) -> Option<StationKind> {
        [
            Self::Enchanting,
            Self::Anvil,
            Self::Grindstone,
            Self::Stonecutter,
            Self::Loom,
            Self::Cartography,
            Self::Smithing,
        ]
        .into_iter()
        .find(|k| k.is_block(name))
    }
}

/// The state of one open station window.
pub(super) struct Station {
    pub kind: StationKind,
    pub pos: BlockPos,
    /// Enchanting: the seed of the offers (the player's `XpSeed` when it opened).
    pub seed: i32,
    pub offers: [Offer; 3],
    /// Whether the offers were sent at least once.
    pub announced: bool,
    /// Anvil: the text of the rename field.
    pub name: Option<String>,
    /// Anvil: the cost of the shown result (kept when the result is too expensive).
    pub cost: i32,
    pub cost_sent: Option<i32>,
    /// Anvil: how many repair materials taking the result uses up.
    pub repair_count: u8,
    pub maximum_repair_cost: i32,
    pub only_renaming: bool,
    /// Merchant: the entity id of the villager or trader, and the offer picked last.
    pub mob: i32,
    /// Mount: the menu as it was opened (columns and active slots).
    pub menu: Option<ContainerKind>,
    pub selected: usize,
    /// Stonecutter, loom: the selected recipe or pattern index (`-1` for none).
    pub button: i32,
    /// Stonecutter: the item the recipe list was built for.
    pub input_item: Option<u32>,
    /// Loom: the patterns the player can pick right now (`LoomMenu.selectablePatterns`).
    pub patterns: Vec<&'static str>,
    /// Stonecutter, loom, smithing: the last data slot value sent to the client.
    pub data_sent: Option<i32>,
    /// Opened by a plugin at a position that need not hold the block (Player.openEnchanting): no block check.
    pub detached: bool,
}

impl Station {
    pub(super) fn new(kind: StationKind, pos: BlockPos, seed: i32) -> Self {
        Self {
            kind,
            pos,
            seed,
            offers: [NO_OFFER; 3],
            announced: false,
            name: None,
            cost: 0,
            cost_sent: None,
            repair_count: 0,
            maximum_repair_cost: 40,
            only_renaming: false,
            mob: -1,
            menu: None,
            selected: 0,
            button: -1,
            input_item: None,
            patterns: Vec::new(),
            data_sent: None,
            detached: false,
        }
    }
}

impl Game {
    /// Opens a station window that does not depend on a block at pos (the position only decides the bookshelves).
    pub(super) fn open_detached_station(&mut self, i: usize, kind: StationKind, pos: BlockPos) {
        self.open_station(i, kind, pos);
        if let Some((id, _)) = self.open_station_id(i)
            && let Some(station) = self.containers.stations.get_mut(&id)
        {
            station.detached = true;
        }
    }

    /// Opens a station window for player `i` at the block `pos`.
    pub(super) fn open_station(&mut self, i: usize, kind: StationKind, pos: BlockPos) {
        self.prepare_open(i);
        let id = self.containers.alloc();
        let slots = kind.slots();
        let mut initial = vec![None; slots];
        if kind == StationKind::Lectern {
            initial[0] = self.lectern_book(pos);
        }
        self.containers.windows.insert(
            id,
            WindowContainer {
                title: kind.title().to_string(),
                items: initial.clone(),
            },
        );
        let seed = self.players[i].xp.seed;
        self.containers
            .stations
            .insert(id, Station::new(kind, pos, seed));
        let p = &mut self.players[i];
        p.window = Some(Window::Generic {
            id,
            range_check: false,
        });
        p.container_dirty = 0;
        if kind == StationKind::Stonecutter && p.profile.edition == crate::session::Edition::Bedrock {
            p.send(ViewUpdate::BedrockFeedback(
                crate::session::BedrockFeedback::StonecutterOpened(id),
            ));
        }
        p.send(ViewUpdate::OpenContainer {
            kind: kind.container_kind(),
            title: kind.title().to_string(),
            pos: Some(pos),
            items: initial,
        });
        self.station_changed(i);
        match kind {
            StationKind::Lectern => {
                let page = self.lectern_page(pos);
                self.send_station_data(i, id, page);
            }
            StationKind::Beacon => self.send_beacon_data(i, pos),
            _ => {}
        }
    }

    /// The station of the window player `i` has open.
    pub(super) fn open_station_id(&self, i: usize) -> Option<(ContainerId, StationKind)> {
        let Some(Window::Generic { id, .. }) = self.players[i].window else {
            return None;
        };
        self.containers.stations.get(&id).map(|s| (id, s.kind))
    }

    /// The player used a station block.
    pub(super) fn use_station_block(&mut self, i: usize, pos: BlockPos, kind: StationKind) {
        if !self.container_open_event(i, kind.container_kind(), pos) {
            return;
        }
        if !self.may_use_block(i, pos)
            || StationKind::of_block(self.block_at(pos).and_then(blocks::name)) != Some(kind)
        {
            return;
        }
        self.open_station(i, kind, pos);
    }

    /// Recomputes the derived parts of the open station after one of its slots changed.
    pub(super) fn station_changed(&mut self, i: usize) {
        let Some((id, kind)) = self.open_station_id(i) else {
            return;
        };
        match kind {
            StationKind::Enchanting => self.enchanting_changed(i, id),
            StationKind::Anvil => self.anvil_changed(i, id),
            StationKind::Grindstone => self.grindstone_changed(i, id),
            StationKind::Stonecutter => self.stonecutter_changed(i, id),
            StationKind::Loom => self.loom_changed(i, id),
            StationKind::Cartography => self.cartography_changed(id),
            StationKind::Smithing => self.smithing_changed(i, id),
            StationKind::Merchant => self.merchant_changed(i, id),
            StationKind::Lectern => self.lectern_slot_changed(id),
            StationKind::Mount => self.mount_changed(id),
            StationKind::Beacon => {}
        }
    }

    /// Tells the client the data slot 0 of the open station menu when it changed.
    pub(super) fn send_station_data(&mut self, i: usize, id: ContainerId, value: i32) {
        let Some(station) = self.containers.stations.get_mut(&id) else {
            return;
        };
        if station.data_sent != Some(value) {
            station.data_sent = Some(value);
            self.players[i].send(ViewUpdate::StationData(value));
        }
    }

    /// `ClientAction::MenuButton`: `clickMenuButton` of the open station menu.
    pub(super) fn station_button(&mut self, i: usize, button: u8) {
        match self.open_station_id(i) {
            Some((_, StationKind::Enchanting)) => self.enchant_button(i, button),
            Some((id, StationKind::Stonecutter)) if !self.players[i].closing => {
                self.stonecutter_button(i, id, usize::from(button));
            }
            Some((id, StationKind::Loom)) if !self.players[i].closing => {
                self.loom_button(i, id, usize::from(button));
            }
            Some((id, StationKind::Lectern)) if !self.players[i].closing => {
                if let Some(pos) = self.containers.stations.get(&id).map(|s| s.pos) {
                    self.lectern_button(i, pos, button);
                }
            }
            _ => {}
        }
    }

    /// Whether the window of player `i` is still valid (called every tick).
    pub(super) fn station_valid(&self, i: usize, id: ContainerId) -> bool {
        let Some(station) = self.containers.stations.get(&id) else {
            return true;
        };
        if station.detached {
            return self.container_slots(id).is_some();
        }
        if station.kind == StationKind::Merchant {
            return self.merchant_valid(i, station.mob);
        }
        if station.kind == StationKind::Mount {
            return self.mount_valid(i, id);
        }
        let state = self.block_at(station.pos);
        // A lectern menu stays open without its book (`LecternMenu.stillValid` asks the block entity
        // only); the client closes the screen itself.
        station.kind.is_block(state.and_then(blocks::name))
            && self.container_slots(id).is_some()
            && self.in_still_valid_range(i, station.pos)
    }

    /// The window is ending: the items go back to the player (a result is dropped) and the
    /// container is forgotten.
    pub(super) fn close_station(&mut self, i: usize, id: ContainerId) {
        let Some(station) = self.containers.stations.remove(&id) else {
            return;
        };
        if station.kind == StationKind::Merchant {
            self.merchant_closed(station.mob);
        }
        let slots = self
            .containers
            .windows
            .remove(&id)
            .map(|w| w.items)
            .unwrap_or_default();
        // The inputs go back; a result slot only ever holds a copy. The payment of a beacon is
        // dropped (`BeaconMenu.removed`).
        for stack in slots.into_iter().take(station.kind.inputs()).flatten() {
            if station.kind == StationKind::Beacon {
                self.throw_stack(i, stack);
            } else {
                self.give_or_throw(i, stack);
            }
        }
    }

    /// Puts `stack` into the inventory of player `i`; what does not fit is thrown.
    pub(super) fn give_or_throw(&mut self, i: usize, stack: ItemStack) {
        let left = super::inventory::add_to_main(&mut self.players[i], stack.clone());
        if left > 0 {
            let mut over = stack;
            over.count = left;
            if self.throw_stack(i, over).is_none() {
                tracing::warn!(name = %self.players[i].profile.name,
                    "no room to return an item and nowhere to throw it; it is lost");
            }
        }
    }

    // ---- slot rules ----

    /// Whether `stack` may be put into `slot` of a station window; `None` for other windows.
    pub(super) fn station_accepts(&self, i: usize, slot: Slot, stack: &ItemStack) -> Option<bool> {
        let (id, kind) = self.open_station_id(i)?;
        let Slot::Container(n) = slot else {
            return None;
        };
        let menu = self
            .containers
            .stations
            .get(&id)
            .and_then(|s| s.menu)
            .unwrap_or_else(|| kind.container_kind());
        Some(crate::station_rules::accepts(menu, n, stack))
    }

    /// The largest stack a station slot holds (`None`: the item's own limit).
    pub(super) fn station_limit(&self, i: usize, slot: Slot) -> Option<u8> {
        let (_, kind) = self.open_station_id(i)?;
        match slot {
            Slot::Container(0) if matches!(kind, StationKind::Enchanting | StationKind::Beacon) => {
                Some(1)
            }
            Slot::Container(0 | 1) if kind == StationKind::Mount => Some(1),
            _ => None,
        }
    }

    /// Whether the content of a station's result slot may be taken now, all of it.
    /// True for every other slot.
    pub(super) fn station_may_take(&self, i: usize, slot: Slot, count: u8) -> bool {
        let Some((id, kind)) = self.open_station_id(i) else {
            return true;
        };
        let Some(result_slot) = kind.result_slot() else {
            return true;
        };
        if slot != Slot::Container(result_slot) {
            return true;
        }
        let Some(Some(result)) = self
            .container_slots(id)
            .and_then(|s| s.get(usize::from(result_slot)))
        else {
            return true;
        };
        if result.count != count {
            return false;
        }
        match kind {
            StationKind::Anvil => self.anvil_may_take(i, id),
            _ => true,
        }
    }

    /// The result of a station was taken by player `i`: use up its inputs, pay for it.
    pub(super) fn station_taken(&mut self, i: usize) {
        let Some((id, kind)) = self.open_station_id(i) else {
            return;
        };
        match kind {
            StationKind::Enchanting => {}
            StationKind::Anvil => self.anvil_taken(i, id),
            StationKind::Grindstone => self.grindstone_taken(i, id),
            StationKind::Stonecutter => self.stonecutter_taken(i, id),
            StationKind::Loom => self.loom_taken(i, id),
            StationKind::Cartography => self.cartography_taken(i, id),
            StationKind::Smithing => self.smithing_taken(i, id),
            StationKind::Merchant => self.merchant_taken(i, id),
            StationKind::Lectern | StationKind::Beacon | StationKind::Mount => {}
        }
        self.station_changed(i);
    }
}

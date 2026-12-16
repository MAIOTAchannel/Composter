//! The Bedrock-side view of the player's inventory under server-authoritative inventory.
//!
//! The client sends `ItemStackRequest`s that refer to stacks by *stack network id* and expects an
//! `ItemStackResponse` that either accepts the request (with the new ids) or rejects it, in which
//! case it rolls its prediction back. This module mirrors the 41 player slots (hotbar `0..=8`,
//! storage `9..=35`, armor `36..=39`, offhand `40`), the cursor, crafting grid, any open container
//! and the created-item output, validates requests all-or-nothing, and emits the corresponding
//! [`ClientAction`]s for the core.

mod bundles;
pub(crate) use bundles::BundleResponse;

use std::collections::{BTreeMap, VecDeque};

use composter_bedrock_protocol::packets::{
    CREATED_OUTPUT_SLOT, FullContainerName, ItemInstance, ItemStackRequestEntry, StackAction,
    StackResponse, StackResponseContainer, StackResponseSlot, StackSlot, container_id,
    container_type, stack_status, ui_slot, window_id,
};
use composter_core::session::{
    ClientAction, ContainerKind, FEET_SLOT, FurnaceKind, HEAD_SLOT, INVENTORY_SLOTS, ItemStack,
    MAIN_INVENTORY_SLOTS, OFFHAND_SLOT, PLAYER_CRAFT_SLOTS, Slot, TABLE_CRAFT_SLOTS, TradeOffer,
};
use tokio::time::Instant;

use crate::{crafting, items, screens};
use composter_core::crafting::{CraftRequest, CraftSlot, choose_inputs};

/// Ids produced by earlier requests that the client may still refer to (as `-request_id`).
const HISTORY: usize = 256;
/// Maximum number of slots in a generic container (`6 * 9`).
const MAX_CONTAINER_SLOTS: usize = 54;

/// A non-empty stack and its stack network id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stack {
    pub item: ItemStack,
    pub id: i32,
    // A bundle keeps its dynamic identity through whole-stack moves, even as
    // the stack request gets a fresh network id.
    bundle: Option<i32>,
}

/// Information about the currently open container window (if any).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OpenContainerState {
    pub window_id: u8,
    pub container_type: u8,
    pub kind: ContainerKind,
    pub slots: u8,
}

/// Where a stack lives, independent of the container id the client used to name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Place {
    /// A core player inventory slot, `0..INVENTORY_SLOTS` (`0..36` main, `36..40` armor, `40` offhand).
    Slot(u8),
    Cursor,
    /// A crafting grid slot, `0..4` (player) or `0..9` (crafting table).
    Craft(u8),
    /// A slot of the open generic container, `0..rows * 9`.
    Container(u8),
    CreatedOutput,
}

impl Place {
    fn to_core_slot(self) -> Option<Slot> {
        match self {
            Place::Slot(s) => Some(Slot::Inventory(s)),
            Place::Cursor => Some(Slot::Cursor),
            Place::Craft(s) => Some(Slot::Craft(s)),
            Place::Container(s) => Some(Slot::Container(s)),
            Place::CreatedOutput => None,
        }
    }

    fn from_core_slot(slot: Slot, open: Option<OpenContainerState>) -> Option<Place> {
        match slot {
            Slot::Inventory(s) if s < INVENTORY_SLOTS => Some(Place::Slot(s)),
            Slot::Cursor => Some(Place::Cursor),
            Slot::Craft(s) => {
                let limit = match open.map(|o| o.kind) {
                    Some(ContainerKind::CraftingTable) => TABLE_CRAFT_SLOTS,
                    _ => PLAYER_CRAFT_SLOTS,
                };
                (s < limit).then_some(Place::Craft(s))
            }
            Slot::Container(s) => {
                let limit = open.map_or(0, |o| o.slots);
                (s < limit).then_some(Place::Container(s))
            }
            _ => None,
        }
    }

    fn resolve(slot: &StackSlot, open: Option<OpenContainerState>) -> Option<Place> {
        if slot.container.dynamic_id.is_some() {
            return None;
        }
        match slot.container.container_id {
            container_id::HOTBAR
            | container_id::INVENTORY
            | container_id::COMBINED_HOTBAR_AND_INVENTORY => {
                (slot.slot < MAIN_INVENTORY_SLOTS).then_some(Place::Slot(slot.slot))
            }
            // Bedrock armor slots: 0=helmet, 1=chestplate, 2=leggings, 3=boots.
            // Core armor slots: 36=feet, 37=legs, 38=chest, 39=head.
            container_id::ARMOR => (slot.slot < 4).then_some(Place::Slot(HEAD_SLOT - slot.slot)),
            // Bedrock sends slot 1 (or 0) for the offhand container.
            container_id::OFFHAND => (slot.slot <= 1).then_some(Place::Slot(OFFHAND_SLOT)),
            container_id::CURSOR => (slot.slot == 0).then_some(Place::Cursor),
            container_id::CREATED_OUTPUT => {
                (slot.slot == CREATED_OUTPUT_SLOT).then_some(Place::CreatedOutput)
            }
            container_id::CRAFTING_INPUT => match open.map(|o| o.kind) {
                Some(ContainerKind::CraftingTable) if (32..41).contains(&slot.slot) => {
                    Some(Place::Craft(slot.slot - 32))
                }
                None if (28..32).contains(&slot.slot) => Some(Place::Craft(slot.slot - 28)),
                _ => None,
            },
            container_id::BREWING_INPUT
            | container_id::BREWING_RESULT
            | container_id::BREWING_FUEL => {
                let open = open?;
                if !matches!(open.kind, ContainerKind::BrewingStand) {
                    return None;
                }
                let core = match (slot.container.container_id, slot.slot) {
                    (container_id::BREWING_INPUT, 0) => 3,
                    (container_id::BREWING_RESULT, n @ 1..=3) => n - 1,
                    (container_id::BREWING_FUEL, 4) => 4,
                    _ => return None,
                };
                Some(Place::Container(core))
            }
            container_id::ENCHANTING_INPUT
            | container_id::ENCHANTING_MATERIAL
            | container_id::ANVIL_INPUT
            | container_id::ANVIL_MATERIAL
            | container_id::GRINDSTONE_INPUT
            | container_id::GRINDSTONE_ADDITIONAL
            | container_id::STONECUTTER_INPUT
            | container_id::LOOM_INPUT
            | container_id::LOOM_DYE
            | container_id::LOOM_MATERIAL
            | container_id::CARTOGRAPHY_INPUT
            | container_id::CARTOGRAPHY_ADDITIONAL
            | container_id::SMITHING_TABLE_INPUT
            | container_id::SMITHING_TABLE_MATERIAL
            | container_id::SMITHING_TABLE_TEMPLATE
            | container_id::BEACON_PAYMENT
            | container_id::TRADE2_INGREDIENT_1
            | container_id::TRADE2_INGREDIENT_2 => {
                let open = open?;
                let (index, ui) = Self::station_slot(open.kind, slot.container.container_id)?;
                // The merchant slots are the one place no reference states the UI slot number:
                // the container id alone identifies the payment slot there.
                (slot.slot == ui || matches!(open.kind, ContainerKind::Merchant))
                    .then_some(Place::Container(index))
            }
            container_id::HORSE_EQUIP => {
                let ContainerKind::Mount { saddle, armor, .. } = open?.kind else { return None };
                match (saddle, armor, slot.slot) {
                    (true, _, 0) => Some(Place::Container(0)),
                    (true, true, 1) | (false, true, 0) => Some(Place::Container(1)),
                    _ => None,
                }
            }
            container_id::LEVEL_ENTITY if matches!(open.map(|o| o.kind), Some(ContainerKind::Mount { .. })) => {
                match open {
                    Some(OpenContainerState { slots, .. }) if slot.slot < slots.saturating_sub(2) => {
                        Some(Place::Container(slot.slot + 2))
                    }
                    _ => None,
                }
            }
            container_id::LEVEL_ENTITY => match open {
                Some(OpenContainerState {
                    kind:
                        ContainerKind::Generic { .. }
                        | ContainerKind::Hopper
                        | ContainerKind::Dropper
                        | ContainerKind::Dispenser,
                    slots,
                    ..
                }) if slot.slot < slots => Some(Place::Container(slot.slot)),
                _ => None,
            },
            container_id::CRAFTER_LEVEL_ENTITY => match open {
                Some(OpenContainerState {
                    kind: ContainerKind::Crafter,
                    slots,
                    ..
                }) if slot.slot < slots => Some(Place::Container(slot.slot)),
                _ => None,
            },
            container_id::SHULKER_BOX => match open {
                Some(OpenContainerState {
                    kind: ContainerKind::ShulkerBox { .. },
                    slots,
                    ..
                }) if slot.slot < slots => Some(Place::Container(slot.slot)),
                _ => None,
            },
            container_id::FURNACE_FUEL
            | container_id::FURNACE_INGREDIENT
            | container_id::FURNACE_RESULT
            | container_id::BLAST_FURNACE_INGREDIENT
            | container_id::SMOKER_INGREDIENT => {
                let open = open?;
                let ContainerKind::Furnace(kind) = open.kind else {
                    return None;
                };
                (Self::furnace_slot_id(kind, slot.slot) == Some(slot.container.container_id))
                    .then_some(Place::Container(slot.slot))
            }
            _ => None,
        }
    }

    /// The container id and wire slot number for `ItemStackResponse`.
    fn canonical(self, open: Option<OpenContainerState>) -> (u8, u8) {
        match self {
            Place::Slot(s) if s < 9 => (container_id::HOTBAR, s),
            Place::Slot(s) if s < MAIN_INVENTORY_SLOTS => (container_id::INVENTORY, s),
            Place::Slot(s) if (FEET_SLOT..=HEAD_SLOT).contains(&s) => {
                (container_id::ARMOR, HEAD_SLOT - s)
            }
            Place::Slot(_) => (container_id::OFFHAND, 1),
            Place::Cursor => (container_id::CURSOR, 0),
            Place::Craft(s) => {
                let base = match open.map(|o| o.kind) {
                    Some(ContainerKind::CraftingTable) => 32,
                    _ => 28,
                };
                (container_id::CRAFTING_INPUT, base + s)
            }
            Place::Container(s)
                if matches!(open.map(|o| o.kind), Some(ContainerKind::BrewingStand)) =>
            {
                match s {
                    0..=2 => (container_id::BREWING_RESULT, s + 1),
                    3 => (container_id::BREWING_INPUT, 0),
                    _ => (container_id::BREWING_FUEL, 4),
                }
            }
            Place::Container(s)
                if open.is_some_and(|o| {
                    Self::is_station(o.kind) && o.kind.result_slot().is_none_or(|r| s < r)
                }) =>
            {
                let kind = open.map_or(ContainerKind::Enchanting, |o| o.kind);
                Self::station_ui(kind, s).unwrap_or((container_id::LEVEL_ENTITY, s))
            }
            Place::Container(s) if matches!(open.map(|o| o.kind), Some(ContainerKind::Mount { .. })) => {
                if s < 2 {
                    let saddle = matches!(open.map(|o| o.kind), Some(ContainerKind::Mount { saddle: true, .. }));
                    (container_id::HORSE_EQUIP, if saddle { s } else { 0 })
                } else {
                    (container_id::LEVEL_ENTITY, s - 2)
                }
            }
            Place::Container(s) => {
                let id = match open.map(|o| o.kind) {
                    Some(ContainerKind::Furnace(kind)) => Self::furnace_slot_id(kind, s),
                    Some(ContainerKind::ShulkerBox { .. }) => Some(container_id::SHULKER_BOX),
                    Some(ContainerKind::Crafter) => Some(container_id::CRAFTER_LEVEL_ENTITY),
                    _ => None,
                };
                (id.unwrap_or(container_id::LEVEL_ENTITY), s)
            }
            Place::CreatedOutput => (container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT),
        }
    }

    /// The screens whose slots live in the player UI container instead of a window of their own.
    pub(crate) fn is_station(kind: ContainerKind) -> bool {
        matches!(
            kind,
            ContainerKind::Enchanting
                | ContainerKind::Anvil
                | ContainerKind::Grindstone
                | ContainerKind::Merchant
                | ContainerKind::Stonecutter
                | ContainerKind::Loom
                | ContainerKind::Cartography
                | ContainerKind::Smithing
                | ContainerKind::Beacon
        )
    }

    /// The core slot index and UI slot number of the slot a station container id names.
    fn station_slot(kind: ContainerKind, container: u8) -> Option<(u8, u8)> {
        (0..3).find_map(|index| {
            let (id, ui) = Self::station_ui(kind, index)?;
            (id == container).then_some((index, ui))
        })
    }

    /// The container id and UI slot number the client uses for payment/input slot `index` (0 or 1).
    fn station_ui(kind: ContainerKind, index: u8) -> Option<(u8, u8)> {
        Some(match (kind, index) {
            (ContainerKind::Enchanting, 0) => {
                (container_id::ENCHANTING_INPUT, ui_slot::ENCHANTING_INPUT)
            }
            (ContainerKind::Enchanting, 1) => (
                container_id::ENCHANTING_MATERIAL,
                ui_slot::ENCHANTING_MATERIAL,
            ),
            (ContainerKind::Beacon, 0) => (container_id::BEACON_PAYMENT, ui_slot::BEACON_PAYMENT),
            (ContainerKind::Anvil, 0) => (container_id::ANVIL_INPUT, ui_slot::ANVIL_INPUT),
            (ContainerKind::Anvil, 1) => (container_id::ANVIL_MATERIAL, ui_slot::ANVIL_MATERIAL),
            (ContainerKind::Grindstone, 0) => {
                (container_id::GRINDSTONE_INPUT, ui_slot::GRINDSTONE_INPUT)
            }
            (ContainerKind::Grindstone, 1) => (
                container_id::GRINDSTONE_ADDITIONAL,
                ui_slot::GRINDSTONE_ADDITIONAL,
            ),
            (ContainerKind::Stonecutter, 0) => {
                (container_id::STONECUTTER_INPUT, ui_slot::STONECUTTER_INPUT)
            }
            (ContainerKind::Loom, 0) => (container_id::LOOM_INPUT, ui_slot::LOOM_INPUT),
            (ContainerKind::Loom, 1) => (container_id::LOOM_DYE, ui_slot::LOOM_DYE),
            (ContainerKind::Loom, 2) => (container_id::LOOM_MATERIAL, ui_slot::LOOM_MATERIAL),
            (ContainerKind::Cartography, 0) => {
                (container_id::CARTOGRAPHY_INPUT, ui_slot::CARTOGRAPHY_INPUT)
            }
            (ContainerKind::Cartography, 1) => (
                container_id::CARTOGRAPHY_ADDITIONAL,
                ui_slot::CARTOGRAPHY_ADDITIONAL,
            ),
            // The core's order is template, base, addition.
            (ContainerKind::Smithing, 0) => (
                container_id::SMITHING_TABLE_TEMPLATE,
                ui_slot::SMITHING_TEMPLATE,
            ),
            (ContainerKind::Smithing, 1) => {
                (container_id::SMITHING_TABLE_INPUT, ui_slot::SMITHING_INPUT)
            }
            (ContainerKind::Smithing, 2) => (
                container_id::SMITHING_TABLE_MATERIAL,
                ui_slot::SMITHING_MATERIAL,
            ),
            (ContainerKind::Merchant, 0) => (
                container_id::TRADE2_INGREDIENT_1,
                ui_slot::TRADE2_INGREDIENT_1,
            ),
            (ContainerKind::Merchant, 1) => (
                container_id::TRADE2_INGREDIENT_2,
                ui_slot::TRADE2_INGREDIENT_2,
            ),
            _ => return None,
        })
    }

    fn furnace_slot_id(kind: FurnaceKind, slot: u8) -> Option<u8> {
        Some(match slot {
            0 => match kind {
                FurnaceKind::Furnace => container_id::FURNACE_INGREDIENT,
                FurnaceKind::Smoker => container_id::SMOKER_INGREDIENT,
                FurnaceKind::BlastFurnace => container_id::BLAST_FURNACE_INGREDIENT,
            },
            1 => container_id::FURNACE_FUEL,
            2 => container_id::FURNACE_RESULT,
            _ => return None,
        })
    }
}

#[derive(Clone)]
struct State {
    slots: [Option<Stack>; INVENTORY_SLOTS as usize],
    cursor: Option<Stack>,
    craft: [Option<Stack>; TABLE_CRAFT_SLOTS as usize],
    container: Vec<Option<Stack>>,
    created: Option<Stack>,
    next_id: i32,
}

impl State {
    fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            cursor: None,
            craft: std::array::from_fn(|_| None),
            container: Vec::new(),
            created: None,
            next_id: 0,
        }
    }

    fn get(&self, place: Place) -> Option<Stack> {
        match place {
            Place::Slot(s) => self.slots.get(usize::from(s)).cloned().flatten(),
            Place::Cursor => self.cursor.clone(),
            Place::Craft(s) => self.craft.get(usize::from(s)).cloned().flatten(),
            Place::Container(s) => self.container.get(usize::from(s)).cloned().flatten(),
            Place::CreatedOutput => self.created.clone(),
        }
    }

    fn set(&mut self, place: Place, stack: Option<Stack>) {
        match place {
            Place::Slot(s) => {
                if let Some(slot) = self.slots.get_mut(usize::from(s)) {
                    *slot = stack;
                }
            }
            Place::Cursor => self.cursor = stack,
            Place::Craft(s) => {
                if let Some(slot) = self.craft.get_mut(usize::from(s)) {
                    *slot = stack;
                }
            }
            Place::Container(s) => {
                if let Some(slot) = self.container.get_mut(usize::from(s)) {
                    *slot = stack;
                }
            }
            Place::CreatedOutput => self.created = stack,
        }
    }

    fn fresh_id(&mut self) -> i32 {
        // Ids stay positive; wrapping to 1 after two billion changes is far beyond a session.
        self.next_id = if self.next_id >= i32::MAX - 1 {
            1
        } else {
            self.next_id + 1
        };
        self.next_id
    }
}

/// What the caller has to do after a request.
#[derive(Debug)]
pub(crate) struct Outcome {
    pub response: StackResponse,
    /// Core actions to forward to `composter-core`.
    pub actions: Vec<ClientAction>,
    /// Places whose content the client may have predicted wrongly (rejected request): send them
    /// again with [`InventoryView::resend`].
    pub resend: Vec<Place>,
}

/// Display slots and container aliases for a recipe awaiting the core decision.
pub(crate) struct CraftResponse {
    pub request_id: i32,
    changes: Vec<(Place, u8)>,
}

pub(crate) struct InventoryView {
    state: State,
    bundles: BTreeMap<i32, bundles::Registration>,
    // Supplied by the core, not derived from the recycled wire window id.
    bundle_chest: Option<composter_core::bundle_move::ChestSession>,
    stonecutter: Option<composter_core::extension::ContainerId>,
    creative: bool,
    open: Option<OpenContainerState>,
    next_window_id: u8,
    history: VecDeque<(i32, Place, i32)>,
    /// The offers of the open merchant window, as last announced by the core.
    merchant_offers: Vec<TradeOffer>,
    /// Sent by the core at OpenContainer, before the first MerchantOffers.
    pub(crate) merchant_title: String,
}

/// A station request (enchant, anvil, grindstone, trade) whose actions went to the core: the
/// mirror before them and what the client named, so the answer can say what really changed.
pub(crate) struct StationResponse {
    pub request_id: i32,
    before: State,
    containers: BTreeMap<Place, u8>,
    touched: Vec<Place>,
}

#[derive(Debug)]
enum Reject {
    /// Not an error of the client: the request was understood and refused.
    Refused(&'static str),
}

type Applied = (
    State,
    Vec<(Place, u8)>,
    Vec<(Place, i32)>,
    Vec<ClientAction>,
);

impl InventoryView {
    pub fn new(creative: bool) -> Self {
        Self {
            state: State::new(),
            bundles: BTreeMap::new(),
            bundle_chest: None,
            stonecutter: None,
            creative,
            open: None,
            next_window_id: 1,
            history: VecDeque::new(),
            merchant_offers: Vec::new(),
            merchant_title: String::new(),
        }
    }

    /// The open container window, if any.
    pub fn open(&self) -> Option<OpenContainerState> {
        self.open
    }

    pub fn bind_stonecutter(&mut self, id: composter_core::extension::ContainerId) {
        if self.open.is_some_and(|o| o.kind == ContainerKind::Stonecutter) {
            self.stonecutter = Some(id);
        }
    }

    fn stonecutter_input(&self) -> Option<u32> {
        Some(self.state.container.first()?.as_ref()?.item.item)
    }

    pub fn stonecutter_preview(&self, window: u8, recipe: i32) -> Option<ClientAction> {
        let open = self.open?;
        if open.kind != ContainerKind::Stonecutter || open.window_id != window {
            return None;
        }
        let input = self.stonecutter_input()?;
        let index = match recipe {
            -1 => None,
            _ => Some(crafting::stonecutter_buttons(input).nth(usize::try_from(recipe).ok()?)?),
        };
        Some(ClientAction::StonecutterPreview {
            station: self.stonecutter?,
            input,
            index,
        })
    }

    pub fn stonecutter_selection(&self, core_button: i32) -> Option<(u8, i32)> {
        let open = self.open?;
        if self.stonecutter.is_none() || open.kind != ContainerKind::Stonecutter {
            return None;
        }
        let index = if core_button == -1 {
            -1
        } else {
            let button = usize::try_from(core_button).ok()?;
            let row = crafting::stonecutter_buttons(self.stonecutter_input()?)
                .position(|index| index == button)?;
            i32::try_from(row).ok()?
        };
        Some((open.window_id, index))
    }

    /// Remembers the offers of the open merchant window (the net ids of its trades index them).
    pub fn set_merchant_offers(&mut self, offers: Vec<TradeOffer>) {
        self.merchant_offers = offers;
    }

    pub fn set_creative(&mut self, creative: bool) {
        self.creative = creative;
    }

    /// Opens a container window and populates its mirror slots, returning the assigned window id
    /// and Bedrock container type.
    pub fn open_container(
        &mut self,
        kind: ContainerKind,
        items: &[Option<ItemStack>],
    ) -> OpenContainerState {
        self.bundle_chest = None;
        self.stonecutter = None;
        self.merchant_title.clear();
        self.merchant_offers.clear();
        let win_id = self.next_window_id;
        self.next_window_id = if self.next_window_id >= 100 {
            1
        } else {
            self.next_window_id + 1
        };
        let (ctype, slot_count) = match kind {
            ContainerKind::Generic { rows } => (
                container_type::CONTAINER,
                (usize::from(rows) * 9).min(MAX_CONTAINER_SLOTS) as u8,
            ),
            ContainerKind::CraftingTable => (container_type::WORKBENCH, 0),
            ContainerKind::ShulkerBox { .. } => (container_type::CONTAINER, 27),
            ContainerKind::Furnace(FurnaceKind::Furnace) => (container_type::FURNACE, 3),
            ContainerKind::Furnace(FurnaceKind::Smoker) => (container_type::SMOKER, 3),
            ContainerKind::Furnace(FurnaceKind::BlastFurnace) => (container_type::BLAST_FURNACE, 3),
            ContainerKind::Hopper => (container_type::HOPPER, 5),
            ContainerKind::BrewingStand => (container_type::BREWING_STAND, 5),
            ContainerKind::Dropper => (container_type::DROPPER, 9),
            ContainerKind::Dispenser => (container_type::DISPENSER, 9),
            // Bedrock's own crafter screen: nine slots in `CrafterLevelEntityContainer`; the
            // disabled slots travel in the block entity and `ToggleCrafterSlotRequest`.
            ContainerKind::Crafter => (container_type::CRAFTER, 9),
            // The station screens keep their slots in the player UI container; the mirror holds
            // the core's slots (the result at index 2 never goes to the client).
            ContainerKind::Enchanting => (container_type::ENCHANTMENT, 2),
            ContainerKind::Anvil => (container_type::ANVIL, 3),
            ContainerKind::Grindstone => (container_type::GRINDSTONE, 3),
            ContainerKind::Merchant => (container_type::TRADE, 3),
            ContainerKind::Stonecutter => (container_type::STONECUTTER, 2),
            ContainerKind::Loom => (container_type::LOOM, 4),
            ContainerKind::Cartography => (container_type::CARTOGRAPHY, 3),
            ContainerKind::Smithing => (container_type::SMITHING_TABLE, 4),
            ContainerKind::Beacon => (container_type::BEACON, 1),
            ContainerKind::Lectern => (container_type::LECTERN, 1),
            // Saddle and armor in HorseEquipContainer, the chest in the entity's own
            // container (LevelEntityContainer).
            ContainerKind::Mount { columns, .. } => {
                (container_type::HORSE, 2 + columns * 3)
            }
        };
        self.state.container.clear();
        self.state.container.resize(usize::from(slot_count), None);
        for (i, item) in items.iter().take(usize::from(slot_count)).enumerate() {
            if let Some(stack) = item.as_ref().filter(|s| s.count > 0) {
                let id = self.state.fresh_id();
                self.state.container[i] = Some(Stack::new(stack.clone(), id));
            }
        }
        let info = OpenContainerState {
            window_id: win_id,
            container_type: ctype,
            kind,
            slots: slot_count,
        };
        self.open = Some(info);
        info
    }

    /// The window just opened is an entity container of another Bedrock type (a container
    /// minecart or a chest boat shows the slots of a chest or hopper).
    pub fn retype_open_container(&mut self, container_type: u8) -> Option<OpenContainerState> {
        let open = self.open.as_mut()?;
        open.container_type = container_type;
        Some(*open)
    }

    /// The item in inventory slot `slot` as the client sees it.
    pub fn slot_item(&self, slot: u8) -> Option<&ItemStack> {
        self.state
            .slots
            .get(usize::from(slot))?
            .as_ref()
            .map(|s| &s.item)
    }

    pub fn brewing_window(&self) -> Option<u8> {
        let open = self.open?;
        matches!(open.kind, ContainerKind::BrewingStand).then_some(open.window_id)
    }

    pub fn furnace_window(&self) -> Option<u8> {
        let open = self.open?;
        matches!(open.kind, ContainerKind::Furnace(_)).then_some(open.window_id)
    }

    /// Closes any open container and clears its mirror slots.
    pub fn close_container(&mut self) -> Option<OpenContainerState> {
        self.bundle_chest = None;
        self.stonecutter = None;
        let closed = self.open.take();
        self.state.container.clear();
        self.merchant_offers.clear();
        self.merchant_title.clear();
        self.clear_ui();
        closed
    }

    /// Current container items formatted for `InventoryContent`.
    pub fn container_content(&self) -> Vec<ItemInstance> {
        let convert = |s: &Option<Stack>| self.instance(s.as_ref());
        let slots = &self.state.container;
        if self.brewing_window().is_some() && slots.len() == 5 {
            // Bedrock order: ingredient, the three bottles, fuel.
            return [3, 0, 1, 2, 4]
                .iter()
                .map(|&n| convert(&slots[n]))
                .collect();
        }
        slots.iter().map(convert).collect()
    }

    pub fn item(&self, place: Place) -> Option<(ItemStack, i32)> {
        self.state.get(place).map(|s| (s.item, s.id))
    }

    /// The core changed a slot (`ViewUpdate::SetSlot`). The stack keeps its id when the content is
    /// the same, so in-flight client requests that name it stay valid.
    pub fn set_from_core(&mut self, slot: Slot, item: Option<ItemStack>) -> Option<Place> {
        let place = Place::from_core_slot(slot, self.open)?;
        let new = match (self.state.get(place), item) {
            (Some(old), Some(item)) if old.item == item => Some(old),
            (_, Some(item)) if item.count > 0 => Some(Stack::new(item, self.state.fresh_id())),
            _ => None,
        };
        self.state.set(place, new);
        Some(place)
    }

    /// Forget the cursor, crafting grid and created output (the screen closed).
    pub fn clear_ui(&mut self) {
        self.state.cursor = None;
        self.state.created = None;
        self.state.craft.fill(None);
    }

    /// Validates and applies one request.
    pub fn process(&mut self, request: &ItemStackRequestEntry) -> Outcome {
        let mut touched = Vec::new();
        let result = if request.unsupported {
            Err(Reject::Refused("unsupported action"))
        } else {
            self.apply(request, &mut touched)
        };
        match result {
            Ok((state, changes, produced, actions)) => {
                self.state = state;
                self.record_history(request.request_id, produced);
                Outcome {
                    response: self.accept(request.request_id, &changes),
                    actions,
                    resend: Vec::new(),
                }
            }
            Err(Reject::Refused(why)) => Self::refuse(request.request_id, touched, why),
        }
    }

    /// For a recipe selection, validate the request and build an action for the tick thread.
    /// The mirror will receive the authoritative slots before the acknowledgement arrives.
    pub fn prepare_craft(
        &self,
        request: &ItemStackRequestEntry,
    ) -> Option<Result<(ClientAction, CraftResponse), Outcome>> {
        if request.unsupported || self.open.is_some_and(|o| Place::is_station(o.kind)) {
            return None;
        }
        let (id, times, automatic) = match request.actions.first()? {
            StackAction::CraftRecipe {
                recipe_network_id,
                number_of_crafts,
            } => (*recipe_network_id, *number_of_crafts, false),
            StackAction::CraftRecipeAuto {
                recipe_network_id,
                number_of_crafts,
                ..
            } => (*recipe_network_id, *number_of_crafts, true),
            _ => return None,
        };
        let mut touched = Vec::new();
        Some(
            self.apply_recipe(request, &mut touched, id, times, automatic)
                .map_err(|Reject::Refused(why)| Self::refuse(request.request_id, touched, why)),
        )
    }

    /// Called after the mirror received the authoritative slot changes for this recipe.
    pub fn complete_craft(&mut self, craft: CraftResponse, accepted: bool) -> Outcome {
        if !accepted {
            let touched = craft.changes.into_iter().map(|(place, _)| place).collect();
            return Self::refuse(craft.request_id, touched, "core refused the recipe");
        }
        self.state.created = None;
        let produced: Vec<_> = craft
            .changes
            .iter()
            .map(|&(place, _)| (place, self.state.get(place).map_or(0, |s| s.id)))
            .collect();
        self.record_history(craft.request_id, produced);
        Outcome {
            response: self.accept(craft.request_id, &craft.changes),
            actions: Vec::new(),
            resend: Vec::new(),
        }
    }

    /// For the request of an enchanting table, anvil, grindstone or merchant screen: validates
    /// it and returns the core actions that carry it out. `None` when the request is not one of
    /// those (the caller then tries the normal paths). The core decides whether it works (levels,
    /// materials, stock), so the answer is built later by [`InventoryView::complete_station`]
    /// from what really changed.
    pub fn prepare_station(
        &self,
        request: &ItemStackRequestEntry,
    ) -> Option<Result<(Vec<ClientAction>, StationResponse), Outcome>> {
        if request.unsupported {
            return None;
        }
        let mut touched = Vec::new();
        match self.plan_station(request, &mut touched) {
            Ok(plan) => plan.map(Ok),
            Err(Reject::Refused(why)) => Some(Err(Self::refuse(request.request_id, touched, why))),
        }
    }

    fn plan_station(
        &self,
        req: &ItemStackRequestEntry,
        touched: &mut Vec<Place>,
    ) -> Result<Option<(Vec<ClientAction>, StationResponse)>, Reject> {
        enum Step {
            Enchant(u8),
            Anvil(String),
            Grindstone,
            Trade {
                index: usize,
                auto: bool,
            },
            /// The recipe's position in the list the core's stonecutter offers, and how often.
            Stonecut {
                index: usize,
                crafts: u8,
            },
            Smithing,
            /// The pattern's position in the list the core's loom offers, and how often.
            Loom {
                index: usize,
                crafts: u8,
            },
            Cartography,
            /// The Java registry ids of the chosen effects.
            Beacon {
                primary: Option<i32>,
                secondary: Option<i32>,
            },
        }
        let Some(open) = self.open.filter(|o| Place::is_station(o.kind)) else {
            return Ok(None);
        };
        let Some(first) = req.actions.first() else {
            return Ok(None);
        };
        let trade = |id: u32, auto: bool| {
            let index = id
                .checked_sub(screens::TRADE_NET_ID_BASE)
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n < self.merchant_offers.len())
                .ok_or(Reject::Refused("unknown trade"))?;
            Ok::<_, Reject>(Step::Trade { index, auto })
        };
        let beacon_payment = req.actions.iter().find_map(|a| match a {
            StackAction::BeaconPayment {
                primary_effect,
                secondary_effect,
            } => Some((*primary_effect, *secondary_effect)),
            _ => None,
        });
        let step = match (open.kind, first) {
            (ContainerKind::Beacon, _) => {
                let (primary, secondary) =
                    beacon_payment.ok_or(Reject::Refused("missing beacon payment"))?;
                let java = |id: i32| -> Result<Option<i32>, Reject> {
                    if id == 0 {
                        return Ok(None);
                    }
                    (0..=u8::MAX)
                        .find(|j| crate::items::bedrock_effect_id(*j) == Some(id))
                        .map(|j| Some(i32::from(j)))
                        .ok_or(Reject::Refused("unknown beacon effect"))
                };
                Step::Beacon {
                    primary: java(primary)?,
                    secondary: java(secondary)?,
                }
            }
            (
                ContainerKind::Enchanting,
                StackAction::CraftRecipe {
                    recipe_network_id, ..
                },
            ) => Step::Enchant(
                recipe_network_id
                    .checked_sub(screens::ENCHANT_NET_ID_BASE)
                    .and_then(|n| u8::try_from(n).ok())
                    .filter(|n| *n < 3)
                    .ok_or(Reject::Refused("unknown enchantment option"))?,
            ),
            (
                ContainerKind::Anvil,
                StackAction::CraftRecipeOptional {
                    filter_string_index,
                    ..
                },
            ) => Step::Anvil(match usize::try_from(*filter_string_index) {
                Ok(index) => req
                    .filter_strings
                    .get(index)
                    .cloned()
                    .ok_or(Reject::Refused("bad filter string index"))?,
                // No rename: the field of the core's anvil must be empty too.
                Err(_) => String::new(),
            }),
            (ContainerKind::Grindstone, StackAction::CraftGrindstone { .. }) => Step::Grindstone,
            (
                ContainerKind::Stonecutter,
                StackAction::CraftRecipe {
                    recipe_network_id,
                    number_of_crafts,
                },
            ) => {
                let recipe = crafting::stonecutter_for_network_id(*recipe_network_id)
                    .ok_or(Reject::Refused("unknown stonecutter recipe"))?;
                let input = self.state.container.first().and_then(Option::as_ref);
                let index = input
                    .map(|s| composter_data::recipes::stonecutting_for(s.item.item))
                    .and_then(|list| list.iter().position(|r| r.name == recipe.name))
                    .ok_or(Reject::Refused(
                        "the stonecutter input does not fit the recipe",
                    ))?;
                Step::Stonecut {
                    index,
                    crafts: (*number_of_crafts).max(1),
                }
            }
            (
                ContainerKind::Smithing,
                StackAction::CraftRecipe {
                    recipe_network_id, ..
                },
            ) => {
                if !crafting::smithing_network_id_announced(*recipe_network_id) {
                    return Err(Reject::Refused("unknown smithing recipe"));
                }
                Step::Smithing
            }
            (ContainerKind::Loom, StackAction::CraftLoom { pattern, crafts }) => {
                let name = screens::loom_pattern(pattern)
                    .ok_or(Reject::Refused("unknown banner pattern"))?;
                let pattern_item = self
                    .state
                    .container
                    .get(2)
                    .and_then(Option::as_ref)
                    .map(|s| &s.item);
                let index = composter_core::station_rules::loom_selectable(pattern_item)
                    .iter()
                    .position(|p| *p == name)
                    .ok_or(Reject::Refused(
                        "the pattern is not available for this item",
                    ))?;
                Step::Loom {
                    index,
                    crafts: (*crafts).max(1),
                }
            }
            // The cartography recipes are not announced; the core decides from the slots what
            // the table makes (the wire form of this action is unverified).
            (
                ContainerKind::Cartography,
                StackAction::CraftRecipe { .. } | StackAction::CraftRecipeOptional { .. },
            ) => Step::Cartography,
            (
                ContainerKind::Merchant,
                StackAction::CraftRecipe {
                    recipe_network_id, ..
                },
            ) => trade(*recipe_network_id, false)?,
            (
                ContainerKind::Merchant,
                StackAction::CraftRecipeAuto {
                    recipe_network_id, ..
                },
            ) => trade(*recipe_network_id, true)?,
            _ => return Ok(None),
        };
        let mut containers = BTreeMap::new();
        for action in &req.actions {
            for slot in action_slots(action) {
                if let Some(place) = Place::resolve(slot, self.open) {
                    touched.push(place);
                    containers.insert(place, slot.container.container_id);
                }
            }
        }
        touched.push(Place::CreatedOutput);
        // Where the client moves the result: the actions after the first name it.
        let mut dest: Option<(Place, u8)> = None;
        for action in &req.actions[1..] {
            match action {
                StackAction::Consume { .. }
                | StackAction::Create { .. }
                | StackAction::BeaconPayment { .. }
                | StackAction::CraftResultsDeprecated { .. } => {}
                StackAction::Take {
                    count,
                    source,
                    destination,
                }
                | StackAction::Place {
                    count,
                    source,
                    destination,
                } if Place::resolve(source, self.open) == Some(Place::CreatedOutput) => {
                    let to = Place::resolve(destination, self.open)
                        .filter(|p| *p != Place::CreatedOutput)
                        .ok_or(Reject::Refused("unknown result destination"))?;
                    if dest.replace((to, *count)).is_some() {
                        return Err(Reject::Refused("two result destinations"));
                    }
                }
                _ => return Err(Reject::Refused("unexpected station action")),
            }
        }
        let core_slot = |place: Place| {
            place
                .to_core_slot()
                .ok_or(Reject::Refused("invalid result destination"))
        };
        let result_slot = open.kind.result_slot().unwrap_or(2);
        let take_result = |dest: Option<(Place, u8)>| {
            let (to, count) = dest.ok_or(Reject::Refused("missing result destination"))?;
            Ok::<_, Reject>(ClientAction::MoveItems {
                from: Slot::Container(result_slot),
                to: core_slot(to)?,
                count,
            })
        };
        // A request that crafts several times takes the result that many times, an equal share
        // of the destination's count each.
        let take_results = |dest: Option<(Place, u8)>, crafts: u8| {
            let (to, count) = dest.ok_or(Reject::Refused("missing result destination"))?;
            if crafts == 0 || count % crafts != 0 {
                return Err(Reject::Refused("the result count does not fit the crafts"));
            }
            (0..crafts)
                .map(|_| take_result(Some((to, count / crafts))))
                .collect::<Result<Vec<_>, _>>()
        };
        let mut actions = Vec::new();
        match step {
            Step::Enchant(button) => {
                actions.push(ClientAction::MenuButton(button));
                // The core enchants in place; the client expects the item where it put it.
                if let Some((to, _)) = dest.filter(|(to, _)| *to != Place::Container(0)) {
                    actions.push(ClientAction::MoveItems {
                        from: Slot::Container(0),
                        to: core_slot(to)?,
                        count: 1,
                    });
                }
            }
            Step::Anvil(name) => {
                actions.push(ClientAction::RenameItem(name));
                actions.push(take_result(dest)?);
            }
            Step::Grindstone | Step::Smithing | Step::Cartography => {
                actions.push(take_result(dest)?)
            }
            Step::Stonecut { index, crafts } => {
                actions.push(ClientAction::MenuButton(
                    u8::try_from(index).map_err(|_| Reject::Refused("recipe index"))?,
                ));
                actions.extend(take_results(dest, crafts)?);
            }
            Step::Loom { index, crafts } => {
                actions.push(ClientAction::MenuButton(
                    u8::try_from(index).map_err(|_| Reject::Refused("pattern index"))?,
                ));
                actions.extend(take_results(dest, crafts)?);
            }
            Step::Beacon { primary, secondary } => {
                actions.push(ClientAction::SetBeacon { primary, secondary });
            }
            Step::Trade { index, auto } => {
                // Picking a trade fills the payment slots like the Java client's recipe click.
                if auto || !self.payment_ready(index) {
                    actions.push(ClientAction::SelectTrade(index));
                }
                if dest.is_some() || !auto {
                    actions.push(take_result(dest)?);
                }
            }
        }
        Ok(Some((
            actions,
            StationResponse {
                request_id: req.request_id,
                before: self.state.clone(),
                containers,
                touched: touched.clone(),
            },
        )))
    }

    /// Whether the payment slots already hold what offer `index` costs.
    fn payment_ready(&self, index: usize) -> bool {
        let Some(offer) = self.merchant_offers.get(index) else {
            return false;
        };
        let covers = |slot: usize, cost: &ItemStack| {
            self.state
                .container
                .get(slot)
                .and_then(Option::as_ref)
                .is_some_and(|s| s.item.item == cost.item && s.item.count >= cost.count)
        };
        covers(0, &offer.cost_a) && offer.cost_b.as_ref().is_none_or(|b| covers(1, b))
    }

    /// Called once the core answered the actions of a station request (the mirror holds its
    /// slot updates): everything that changed is reported, or the request is refused when
    /// nothing did.
    pub fn complete_station(&mut self, station: StationResponse) -> Outcome {
        let station_open = self.open.is_some_and(|o| Place::is_station(o.kind));
        // The result slot of a station is the core's alone.
        let result_slot = self.open.and_then(|o| o.kind.result_slot()).unwrap_or(2);
        let visible = |place: &Place| {
            !(station_open && matches!(place, Place::Container(s) if *s >= result_slot))
        };
        let mut places: Vec<Place> = (0..INVENTORY_SLOTS).map(Place::Slot).collect();
        places.push(Place::Cursor);
        places.extend(
            (0..self.state.container.len())
                .filter_map(|s| u8::try_from(s).ok().map(Place::Container)),
        );
        let mut changes: Vec<(Place, u8)> = places
            .into_iter()
            .filter(visible)
            .filter(|p| station.before.get(*p) != self.state.get(*p))
            .map(|p| {
                let container = station
                    .containers
                    .get(&p)
                    .copied()
                    .unwrap_or_else(|| p.canonical(self.open).0);
                (p, container)
            })
            .collect();
        if changes.is_empty() {
            let touched = station.touched.into_iter().filter(visible).collect();
            return Self::refuse(
                station.request_id,
                touched,
                "the core refused the station request",
            );
        }
        changes.push((Place::CreatedOutput, container_id::CREATED_OUTPUT));
        let produced: Vec<_> = changes
            .iter()
            .map(|&(place, _)| (place, self.state.get(place).map_or(0, |s| s.id)))
            .collect();
        self.record_history(station.request_id, produced);
        Outcome {
            response: self.accept(station.request_id, &changes),
            actions: Vec::new(),
            resend: Vec::new(),
        }
    }

    fn record_history(&mut self, request_id: i32, produced: Vec<(Place, i32)>) {
        self.history.extend(
            produced
                .into_iter()
                .map(|(place, id)| (request_id, place, id)),
        );
        while self.history.len() > HISTORY {
            self.history.pop_front();
        }
    }

    fn refuse(request_id: i32, mut touched: Vec<Place>, why: &'static str) -> Outcome {
        tracing::debug!(request_id, why, "item stack request refused");
        touched.sort();
        touched.dedup();
        Outcome {
            response: StackResponse {
                status: stack_status::ERROR,
                request_id,
                containers: Vec::new(),
            },
            actions: Vec::new(),
            resend: touched,
        }
    }

    fn accept(&self, request_id: i32, changes: &[(Place, u8)]) -> StackResponse {
        let mut by_container: BTreeMap<u8, Vec<StackResponseSlot>> = BTreeMap::new();
        for (place, container) in changes {
            let (_, slot) = place.canonical(self.open);
            let stack = self.state.get(*place);
            by_container
                .entry(*container)
                .or_default()
                .push(StackResponseSlot {
                    slot,
                    hotbar_slot: slot,
                    count: stack.as_ref().map_or(0, |s| s.item.count),
                    stack_network_id: stack.as_ref().map_or(0, |s| s.id),
                    custom_name: String::new(),
                    filtered_custom_name: None,
                    durability_correction: 0,
                });
        }
        StackResponse {
            status: stack_status::OK,
            request_id,
            containers: by_container
                .into_iter()
                .map(|(container, slots)| StackResponseContainer {
                    container: FullContainerName::new(container),
                    slots,
                })
                .collect(),
        }
    }

    /// Applies the actions to a copy of the state. On success returns the new state, the places
    /// that changed with the container id the client used for them, the ids created, and the core
    /// actions to forward.
    fn apply(
        &self,
        request: &ItemStackRequestEntry,
        touched: &mut Vec<Place>,
    ) -> Result<Applied, Reject> {
        let mut st = self.state.clone();
        let mut changes: Vec<(Place, u8)> = Vec::new();
        let mut produced: Vec<(Place, i32)> = Vec::new();
        let mut actions: Vec<ClientAction> = Vec::new();
        if request.actions.is_empty() {
            return Err(Reject::Refused("empty request"));
        }
        for action in &request.actions {
            // The places this action names are resent if the request fails.
            for slot in action_slots(action) {
                if let Some(p) = Place::resolve(slot, self.open) {
                    touched.push(p);
                }
            }
            match action {
                StackAction::CraftCreative {
                    creative_item_network_id,
                    crafts,
                } => {
                    touched.push(Place::CreatedOutput);
                    if !self.creative {
                        return Err(Reject::Refused("creative craft needs creative mode"));
                    }
                    if *crafts == 0 || *crafts > 1 {
                        return Err(Reject::Refused("bad craft count"));
                    }
                    if st.created.is_some() {
                        return Err(Reject::Refused("created output is occupied"));
                    }
                    let item = items::creative_stack(*creative_item_network_id)
                        .ok_or(Reject::Refused("unknown creative item"))?;
                    let id = st.fresh_id();
                    st.created = Some(Stack::new(item, id));
                    note(
                        &mut changes,
                        Place::CreatedOutput,
                        container_id::CREATED_OUTPUT,
                    );
                    produced.push((Place::CreatedOutput, id));
                }
                StackAction::Take {
                    count,
                    source,
                    destination,
                }
                | StackAction::Place {
                    count,
                    source,
                    destination,
                } => {
                    let (from, to) = self.transfer(
                        &mut st,
                        request.request_id,
                        &produced,
                        *count,
                        source,
                        destination,
                        &mut changes,
                    )?;
                    for (p, _) in &changes {
                        if let Some(stack) = st.get(*p) {
                            produced.push((*p, stack.id));
                        }
                    }
                    if from == Place::CreatedOutput {
                        let to_slot = to
                            .to_core_slot()
                            .ok_or(Reject::Refused("invalid creative destination"))?;
                        if !matches!(to_slot, Slot::Inventory(_) | Slot::Cursor) {
                            return Err(Reject::Refused(
                                "creative set slot only supports inventory or cursor",
                            ));
                        }
                        actions.push(ClientAction::CreativeSetSlot {
                            slot: to_slot,
                            item: st.get(to).map(|s| s.item),
                        });
                    } else if let (Some(from_slot), Some(to_slot)) =
                        (from.to_core_slot(), to.to_core_slot())
                    {
                        actions.push(ClientAction::MoveItems {
                            from: from_slot,
                            to: to_slot,
                            count: *count,
                        });
                    }
                }
                StackAction::Swap {
                    source,
                    destination,
                } => {
                    let (a, b) = self.places(source, destination)?;
                    if a == Place::CreatedOutput || b == Place::CreatedOutput {
                        return Err(Reject::Refused("swap with the created output"));
                    }
                    self.verify(&st, request.request_id, &produced, a, source)?;
                    self.verify(&st, request.request_id, &produced, b, destination)?;
                    let (sa, sb) = (st.get(a), st.get(b));
                    self.check_container_slot(a, sb.as_ref())?;
                    self.check_container_slot(b, sa.as_ref())?;
                    let sa = sa.map(|s| Stack {
                        id: st.fresh_id(),
                        ..s
                    });
                    let sb = sb.map(|s| Stack {
                        id: st.fresh_id(),
                        ..s
                    });
                    let sa_id = sa.as_ref().map(|s| s.id);
                    let sb_id = sb.as_ref().map(|s| s.id);
                    st.set(a, sb);
                    st.set(b, sa);
                    note(&mut changes, a, source.container.container_id);
                    note(&mut changes, b, destination.container.container_id);
                    produced.extend(sb_id.map(|id| (a, id)));
                    produced.extend(sa_id.map(|id| (b, id)));
                    if let (Some(slot_a), Some(slot_b)) = (a.to_core_slot(), b.to_core_slot()) {
                        actions.push(ClientAction::SwapItems {
                            a: slot_a,
                            b: slot_b,
                        });
                    }
                }
                StackAction::Destroy { count, source } => {
                    if !self.creative {
                        return Err(Reject::Refused("destroy needs creative mode"));
                    }
                    let place = Place::resolve(source, self.open)
                        .ok_or(Reject::Refused("unknown container"))?;
                    if place == Place::CreatedOutput {
                        return Err(Reject::Refused("destroying the created output"));
                    }
                    self.verify(&st, request.request_id, &produced, place, source)?;
                    let stack = st
                        .get(place)
                        .filter(|s| *count > 0 && s.item.count >= *count)
                        .ok_or(Reject::Refused("not enough items to destroy"))?;
                    let left = stack.item.count - count;
                    let after = (left > 0).then(|| Stack {
                        item: ItemStack {
                            count: left,
                            ..stack.item
                        },
                        id: st.fresh_id(),
                        bundle: stack.bundle,
                    });
                    let after_id = after.as_ref().map(|s| s.id);
                    let after_item = after.as_ref().map(|s| s.item.clone());
                    st.set(place, after);
                    note(&mut changes, place, source.container.container_id);
                    produced.extend(after_id.map(|id| (place, id)));
                    if let Some(slot) = place.to_core_slot() {
                        actions.push(ClientAction::CreativeSetSlot {
                            slot,
                            item: after_item,
                        });
                    }
                }
                StackAction::Drop { count, source, .. } => {
                    let place = Place::resolve(source, self.open)
                        .ok_or(Reject::Refused("unknown container"))?;
                    self.verify(&st, request.request_id, &produced, place, source)?;
                    let stack = st
                        .get(place)
                        .filter(|s| *count > 0 && s.item.count >= *count)
                        .ok_or(Reject::Refused("not enough items to drop"))?;
                    let left = stack.item.count - count;
                    let dropped = ItemStack {
                        count: *count,
                        ..stack.item.clone()
                    };
                    let after = (left > 0).then(|| Stack {
                        item: ItemStack {
                            count: left,
                            ..stack.item
                        },
                        id: st.fresh_id(),
                        bundle: stack.bundle,
                    });
                    let after_id = after.as_ref().map(|s| s.id);
                    st.set(place, after);
                    note(&mut changes, place, source.container.container_id);
                    produced.extend(after_id.map(|id| (place, id)));
                    if place == Place::CreatedOutput {
                        if !self.creative {
                            return Err(Reject::Refused("creative drop needs creative mode"));
                        }
                        actions.push(ClientAction::CreativeDrop(dropped));
                    } else if let Some(slot) = place.to_core_slot() {
                        actions.push(ClientAction::DropItems {
                            from: slot,
                            count: *count,
                        });
                    }
                }
                StackAction::MineBlock {
                    hotbar_slot,
                    stack_network_id,
                    ..
                } => {
                    let slot = u8::try_from(*hotbar_slot)
                        .ok()
                        .filter(|s| *s < 9)
                        .ok_or(Reject::Refused("bad hotbar slot"))?;
                    let place = Place::Slot(slot);
                    touched.push(place);
                    let claimed = StackSlot {
                        container: FullContainerName::new(container_id::HOTBAR),
                        slot,
                        stack_network_id: *stack_network_id,
                    };
                    self.verify(&st, request.request_id, &produced, place, &claimed)?;
                    note(&mut changes, place, container_id::HOTBAR);
                }
                StackAction::Consume { .. }
                | StackAction::Create { .. }
                | StackAction::CraftRecipe { .. }
                | StackAction::CraftRecipeAuto { .. }
                | StackAction::CraftRecipeOptional { .. }
                | StackAction::CraftGrindstone { .. }
                | StackAction::CraftLoom { .. }
                | StackAction::BeaconPayment { .. }
                | StackAction::CraftResultsDeprecated { .. } => {
                    return Err(Reject::Refused("missing or misplaced recipe selection"));
                }
            }
        }
        // Whatever is left in the created output is not kept (the client moved what it wanted).
        if st.created.is_some() {
            st.created = None;
            note(
                &mut changes,
                Place::CreatedOutput,
                container_id::CREATED_OUTPUT,
            );
        }
        Ok((st, changes, produced, actions))
    }

    fn apply_recipe(
        &self,
        req: &ItemStackRequestEntry,
        touched: &mut Vec<Place>,
        id: u32,
        times: u8,
        automatic: bool,
    ) -> Result<(ClientAction, CraftResponse), Reject> {
        let mut containers = BTreeMap::new();
        for a in &req.actions {
            for s in action_slots(a) {
                if let Some(p) = Place::resolve(s, self.open) {
                    touched.push(p);
                    containers.insert(p, s.container.container_id);
                }
            }
        }
        touched.push(Place::CreatedOutput);
        let width = match self.open.map(|o| o.kind) {
            None => 2,
            Some(ContainerKind::CraftingTable) => 3,
            _ => return Err(Reject::Refused("wrong crafting window")),
        };
        let (recipe, variant) =
            crate::crafting::recipe_for_network_id(id).ok_or(Reject::Refused("unknown recipe"))?;
        let read = |s| {
            Place::from_core_slot(s, self.open)
                .and_then(|p| self.item(p))
                .map(|(item, _)| item)
        };
        let mut inputs: Vec<CraftSlot> = Vec::new();
        let mut outputs: Vec<CraftSlot> = Vec::new();
        // A batch can produce several stacks (including one stack per non-stackable item).
        // The client selects these with Create and then moves them out of slot 50.
        let total = u16::from(recipe.result_count) * u16::from(times);
        let stack_size = u16::from(composter_data::items::max_stack_size(recipe.result_item)).max(1);
        let num_stacks = usize::from(total.div_ceil(stack_size));
        let mut claimed = vec![false; num_stacks];
        let mut available = if num_stacks == 1 { total } else { 0 };
        for action in &req.actions[1..] {
            let (slot, count, input) = match action {
                StackAction::Consume { count, source } if outputs.is_empty() => {
                    (source, *count, true)
                }
                StackAction::Take {
                    source,
                    destination,
                    count,
                }
                | StackAction::Place {
                    source,
                    destination,
                    count,
                } if Place::resolve(source, self.open) == Some(Place::CreatedOutput)
                    && (source.stack_network_id == req.request_id
                        || source.stack_network_id == 0) =>
                {
                    available = available
                        .checked_sub(u16::from(*count))
                        .ok_or(Reject::Refused("created stack exhausted"))?;
                    (destination, *count, false)
                }
                StackAction::CraftResultsDeprecated { .. } => continue,
                StackAction::Create { results_slot } => {
                    let index = usize::from(*results_slot);
                    let selected = claimed
                        .get_mut(index)
                        .ok_or(Reject::Refused("unknown recipe result"))?;
                    // A single result is implicit. Also accept an explicit selection before taking it.
                    if *selected
                        || (num_stacks == 1 && available != total)
                        || (num_stacks > 1 && available != 0)
                    {
                        return Err(Reject::Refused("invalid recipe result selection"));
                    }
                    *selected = true;
                    available = stack_size.min(total - u16::from(*results_slot) * stack_size);
                    continue;
                }
                _ => return Err(Reject::Refused("unexpected recipe action")),
            };
            let place =
                Place::resolve(slot, self.open).ok_or(Reject::Refused("unknown crafting slot"))?;
            let core = place
                .to_core_slot()
                .ok_or(Reject::Refused("invalid crafting slot"))?;
            if count == 0 {
                return Err(Reject::Refused("empty recipe transfer"));
            }
            if !input && outputs.is_empty() {
                if let StackAction::CraftRecipeAuto { ingredients, .. } = &req.actions[0] {
                    inputs = variant
                        .select(ingredients, times, width, inputs, read)
                        .ok_or(Reject::Refused("materials differ from announced recipe"))?;
                } else if inputs.is_empty() {
                    inputs = choose_inputs(recipe, times, width, automatic, read)
                        .ok_or(Reject::Refused("missing ingredients"))?;
                }
            }
            let already_touched = inputs.iter().chain(&outputs).any(|s| s.slot == core);
            // Taking the last ingredient exposes an empty destination inside this transaction.
            let freshly_empty = !input
                && slot.stack_network_id == 0
                && !outputs.iter().any(|s| s.slot == core)
                && inputs.iter().any(|s| {
                    s.slot == core
                        && s.before
                            .as_ref()
                            .is_some_and(|stack| stack.count == s.count)
                });
            if !freshly_empty && (slot.stack_network_id != req.request_id || !already_touched) {
                self.verify(&self.state, req.request_id, &[], place, slot)?;
            }
            let entries = if input { &mut inputs } else { &mut outputs };
            if let Some(prior) = entries.iter_mut().find(|s| s.slot == core) {
                prior.count = prior
                    .count
                    .checked_add(count)
                    .ok_or(Reject::Refused("craft count overflow"))?;
            } else {
                entries.push(CraftSlot {
                    slot: core,
                    count,
                    before: read(core),
                });
            }
        }
        let order = CraftRequest {
            recipe: recipe.id,
            times,
            automatic,
            grid_width: width,
            inputs,
            outputs,
        };
        let plan = order
            .plan(usize::from(width), read)
            .ok_or(Reject::Refused("invalid recipe transaction"))?;
        let mut changed = vec![(Place::CreatedOutput, container_id::CREATED_OUTPUT)];
        for slot in plan.slots.into_keys() {
            let place = Place::from_core_slot(slot, self.open)
                .ok_or(Reject::Refused("invalid planned slot"))?;
            changed.push((
                place,
                containers
                    .get(&place)
                    .copied()
                    .unwrap_or_else(|| place.canonical(self.open).0),
            ));
        }
        Ok((
            ClientAction::CraftRecipe {
                request_id: req.request_id,
                request: order,
            },
            CraftResponse {
                request_id: req.request_id,
                changes: changed,
            },
        ))
    }

    fn places(&self, a: &StackSlot, b: &StackSlot) -> Result<(Place, Place), Reject> {
        let a = Place::resolve(a, self.open).ok_or(Reject::Refused("unknown container"))?;
        let b = Place::resolve(b, self.open).ok_or(Reject::Refused("unknown container"))?;
        if a == b {
            return Err(Reject::Refused("same source and destination"));
        }
        Ok((a, b))
    }

    /// Checks the stack id the client names for `place`.
    fn verify(
        &self,
        st: &State,
        request_id: i32,
        produced: &[(Place, i32)],
        place: Place,
        claimed: &StackSlot,
    ) -> Result<(), Reject> {
        let actual = st.get(place).map_or(0, |s| s.id);
        let id = claimed.stack_network_id;
        let expected = if id >= 0 {
            id
        } else if id == request_id {
            // The output of an earlier action of this very request.
            produced
                .iter()
                .rev()
                .find(|(p, _)| *p == place)
                .map(|(_, id)| *id)
                .ok_or(Reject::Refused("stack is not a result of this request"))?
        } else {
            self.history
                .iter()
                .rev()
                .find(|(req, p, _)| *req == id && *p == place)
                .map(|(_, _, id)| *id)
                .ok_or(Reject::Refused("stack of an unknown earlier request"))?
        };
        if expected == actual {
            Ok(())
        } else {
            Err(Reject::Refused("stack id mismatch"))
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn transfer(
        &self,
        st: &mut State,
        request_id: i32,
        produced: &[(Place, i32)],
        count: u8,
        source: &StackSlot,
        destination: &StackSlot,
        changes: &mut Vec<(Place, u8)>,
    ) -> Result<(Place, Place), Reject> {
        let (from, to) = self.places(source, destination)?;
        if to == Place::CreatedOutput {
            return Err(Reject::Refused("placing into the created output"));
        }
        self.verify(st, request_id, produced, from, source)?;
        self.verify(st, request_id, produced, to, destination)?;
        let src = st
            .get(from)
            .filter(|s| count > 0 && s.item.count >= count)
            .ok_or(Reject::Refused("not enough items"))?;
        let dst_stack = match st.get(to) {
            None => {
                let mut moved = Stack::new(ItemStack { count, ..src.item.clone() }, st.fresh_id());
                if count == src.item.count {
                    moved.bundle = src.bundle;
                }
                moved
            }
            Some(dst) => {
                if !dst.item.stacks_with(&src.item) {
                    return Err(Reject::Refused("stacks differ"));
                }
                let total = u16::from(dst.item.count) + u16::from(count);
                if total > u16::from(items::max_stack(dst.item.item).max(src.item.count)) {
                    return Err(Reject::Refused("stack would overflow"));
                }
                Stack {
                    item: ItemStack {
                        count: total as u8,
                        ..dst.item
                    },
                    id: st.fresh_id(),
                    bundle: dst.bundle,
                }
            }
        };
        self.check_container_slot(to, Some(&dst_stack))?;
        let left = src.item.count - count;
        let src_after = (left > 0).then(|| Stack {
            item: ItemStack {
                count: left,
                ..src.item
            },
            id: st.fresh_id(),
            bundle: src.bundle,
        });
        st.set(from, src_after);
        st.set(to, Some(dst_stack));
        note(changes, from, source.container.container_id);
        note(changes, to, destination.container.container_id);
        Ok((from, to))
    }

    fn check_container_slot(&self, place: Place, stack: Option<&Stack>) -> Result<(), Reject> {
        let Some(stack) = stack else {
            return Ok(());
        };
        if let Some(kind @ ContainerKind::Mount { .. }) = self.open.map(|o| o.kind)
            && let Place::Container(n @ 0..=1) = place
            && (stack.item.count != 1 || !composter_core::station_rules::accepts(kind, n, &stack.item))
        {
            return Err(Reject::Refused("invalid mount equipment"));
        }
        if self
            .open
            .is_some_and(|open| matches!(open.kind, ContainerKind::ShulkerBox { .. }))
            && matches!(place, Place::Container(_))
            && composter_data::items::is_shulker_box(stack.item.item)
        {
            return Err(Reject::Refused("nested shulker box"));
        }
        if !self
            .open
            .is_some_and(|open| matches!(open.kind, ContainerKind::Furnace(_)))
        {
            return Ok(());
        }
        match place {
            Place::Container(2) => Err(Reject::Refused("placing into the furnace result")),
            Place::Container(1) if composter_data::items::fuel_ticks(stack.item.item) == 0 => {
                if stack.item.count == 1
                    && Some(stack.item.item) == composter_data::items::id("minecraft:bucket")
                {
                    Ok(())
                } else {
                    Err(Reject::Refused("invalid furnace fuel"))
                }
            }
            _ => Ok(()),
        }
    }

    /// The `InventorySlot` parameters that put a place back to the truth.
    pub fn resend(
        &self,
        place: Place,
    ) -> Option<(u32, u32, Option<FullContainerName>, ItemInstance)> {
        let instance = self.place_instance(place);
        match place {
            Place::Slot(s) if s < MAIN_INVENTORY_SLOTS => {
                Some((window_id::INVENTORY, u32::from(s), None, instance))
            }
            Place::Slot(s) if (FEET_SLOT..=HEAD_SLOT).contains(&s) => Some((
                window_id::ARMOR,
                u32::from(HEAD_SLOT - s),
                Some(FullContainerName::new(container_id::ARMOR)),
                instance,
            )),
            Place::Slot(_) => Some((
                window_id::OFFHAND,
                0,
                Some(FullContainerName::new(container_id::OFFHAND)),
                instance,
            )),
            Place::Cursor => Some((
                window_id::UI,
                0,
                Some(FullContainerName::new(container_id::CURSOR)),
                instance,
            )),
            Place::Craft(s) => {
                let base = match self.open.map(|o| o.kind) {
                    Some(ContainerKind::CraftingTable) => 32,
                    _ => 28,
                };
                Some((
                    window_id::UI,
                    u32::from(base + s),
                    Some(FullContainerName::new(container_id::CRAFTING_INPUT)),
                    instance,
                ))
            }
            Place::Container(s) => {
                let open = self.open?;
                if let ContainerKind::Mount { saddle, armor, .. } = open.kind {
                    if (s == 0 && !saddle) || (s == 1 && !armor) || s >= open.slots { return None; }
                    let (container, number) = place.canonical(self.open);
                    return Some((u32::from(open.window_id), u32::from(number),
                        Some(FullContainerName::new(container)), instance));
                }
                if Place::is_station(open.kind) {
                    // The result slot only exists in the core; the client computes its own.
                    let (container, ui) = Place::station_ui(open.kind, s)?;
                    return Some((
                        window_id::UI,
                        u32::from(ui),
                        Some(FullContainerName::new(container)),
                        instance,
                    ));
                }
                Some((
                    u32::from(open.window_id),
                    u32::from(s),
                    Some(FullContainerName::new(place.canonical(self.open).0)),
                    instance,
                ))
            }
            Place::CreatedOutput => Some((
                window_id::UI,
                u32::from(CREATED_OUTPUT_SLOT),
                Some(FullContainerName::new(container_id::CREATED_OUTPUT)),
                instance,
            )),
        }
    }
}

fn note(changes: &mut Vec<(Place, u8)>, place: Place, container: u8) {
    if let Some(entry) = changes.iter_mut().find(|(p, _)| *p == place) {
        entry.1 = container;
    } else {
        changes.push((place, container));
    }
}

fn action_slots(action: &StackAction) -> Vec<&StackSlot> {
    match action {
        StackAction::Take {
            source,
            destination,
            ..
        }
        | StackAction::Place {
            source,
            destination,
            ..
        }
        | StackAction::Swap {
            source,
            destination,
        } => vec![source, destination],
        StackAction::Drop { source, .. }
        | StackAction::Destroy { source, .. }
        | StackAction::Consume { source, .. } => vec![source],
        _ => Vec::new(),
    }
}

/// A token bucket over client packets of one kind.
pub(crate) struct RequestLimit {
    tokens: f64,
    last: Instant,
    burst: f64,
    per_second: f64,
}

impl RequestLimit {
    /// Item stack requests: a legitimate client sends a handful per second.
    pub fn new() -> Self {
        Self::with(100.0, 100.0)
    }

    /// A bucket holding at most `burst` tokens, refilled at `per_second`.
    pub fn with(burst: f64, per_second: f64) -> Self {
        Self {
            tokens: burst,
            last: Instant::now(),
            burst,
            per_second,
        }
    }

    /// `false` when `n` more requests exceed the budget.
    pub fn allow(&mut self, now: Instant, n: usize) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.per_second).min(self.burst);
        self.tokens -= n as f64;
        self.tokens >= 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_bedrock_protocol::data;
    use std::time::Duration;

    fn slot(container: u8, slot: u8, id: i32) -> StackSlot {
        StackSlot {
            container: FullContainerName::new(container),
            slot,
            stack_network_id: id,
        }
    }

    /// Every container the core can open: its Bedrock window type and slot count.
    fn every_container() -> Vec<ContainerKind> {
        let mut kinds: Vec<ContainerKind> = (1..=6).map(|rows| ContainerKind::Generic { rows }).collect();
        kinds.extend([
            ContainerKind::ShulkerBox { facing: composter_world::Face::Up },
            ContainerKind::Furnace(FurnaceKind::Furnace),
            ContainerKind::Furnace(FurnaceKind::Smoker),
            ContainerKind::Furnace(FurnaceKind::BlastFurnace),
            ContainerKind::CraftingTable,
            ContainerKind::Hopper,
            ContainerKind::Dropper,
            ContainerKind::Dispenser,
            ContainerKind::Crafter,
            ContainerKind::BrewingStand,
            ContainerKind::Enchanting,
            ContainerKind::Anvil,
            ContainerKind::Grindstone,
            ContainerKind::Stonecutter,
            ContainerKind::Loom,
            ContainerKind::Cartography,
            ContainerKind::Smithing,
            ContainerKind::Merchant,
            ContainerKind::Lectern,
            ContainerKind::Beacon,
        ]);
        for (columns, llama) in [(0, false), (3, false), (5, false), (3, true)] {
            kinds.push(ContainerKind::Mount { mob: 7, columns, llama, saddle: true, armor: true });
        }
        kinds
    }

    /// Each input slot of every container has a Bedrock name the request decoder resolves back to the
    /// same core slot (result slots are never named by a request).
    #[test]
    fn every_container_slot_round_trips_through_its_bedrock_name() {
        for kind in every_container() {
            // A lectern is a Java screen: Bedrock turns pages with LecternUpdate, no window.
            if matches!(kind, ContainerKind::Lectern) {
                continue;
            }
            let mut view = InventoryView::new(false);
            let open = view.open_container(kind, &vec![None; 64]);
            let inputs = kind.result_slot().unwrap_or(open.slots).min(open.slots);
            for index in 0..inputs {
                let place = Place::Container(index);
                let (container, number) = place.canonical(Some(open));
                let named = StackSlot {
                    container: FullContainerName::new(container),
                    slot: number,
                    stack_network_id: 0,
                };
                assert_eq!(
                    Place::resolve(&named, Some(open)),
                    Some(place),
                    "{kind:?} slot {index} as container {container} slot {number}"
                );
            }
        }
    }

    #[test]
    fn mounts_pack_only_enabled_equipment_and_address_chest_separately() {
        for (saddle, armor, llama, columns) in [(false, true, true, 2), (true, false, false, 5)] {
            let kind = ContainerKind::Mount { mob: 7, columns, llama, saddle, armor };
            let mut view = InventoryView::new(false);
            let open = view.open_container(kind, &[]);
            let resolve = |c, n| Place::resolve(&slot(c, n, 0), Some(open));
            let active = u8::from(!saddle);
            assert_eq!(resolve(container_id::HORSE_EQUIP, 0), Some(Place::Container(active)));
            assert_eq!(resolve(container_id::HORSE_EQUIP, 1), None);
            assert_eq!(view.resend(Place::Container(active)).unwrap().1, 0);
            assert!(view.resend(Place::Container(1 - active)).is_none());
            assert_eq!(resolve(container_id::LEVEL_ENTITY, 0), Some(Place::Container(2)));
            assert_eq!(resolve(container_id::LEVEL_ENTITY, 255), None);
            assert_eq!(resolve(container_id::LEVEL_ENTITY, columns * 3), None);
            assert_eq!(view.resend(Place::Container(2)).unwrap().1, 0);
            let eq = screens::mount_equipment(open.window_id, kind);
            assert_eq!(eq.size, 1 + 3 * i32::from(columns));
            let Some(composter_nbt::Tag::List(slots)) = eq.data.get("slots") else { panic!() };
            assert_eq!(slots.len(), 1);
            assert_eq!(slots[0].as_compound().unwrap().get_i32("slotNumber"), Some(i32::from(active)));
        }
    }

    /// The window types are all distinct per screen family and every screen has one.
    #[test]
    fn every_container_opens_with_a_bedrock_screen_type() {
        use std::collections::BTreeSet;
        let mut seen = BTreeSet::new();
        for kind in every_container() {
            let mut view = InventoryView::new(false);
            let open = view.open_container(kind, &vec![None; 64]);
            seen.insert(open.container_type);
            assert!(open.slots as usize <= MAX_CONTAINER_SLOTS, "{kind:?}");
        }
        // 6 generic row counts share one type; 4 furnace-like, 3 dispensers and so on.
        assert!(seen.len() >= 18, "{seen:?}");
    }
    fn request(id: i32, actions: Vec<StackAction>) -> ItemStackRequestEntry {
        ItemStackRequestEntry {
            request_id: id,
            actions,
            ..ItemStackRequestEntry::default()
        }
    }

    /// The creative id of a Java item, as the client would name it.
    fn creative_id(java: &str) -> u32 {
        let java_id = composter_data::items::id(java).unwrap();
        data::creative_content()
            .items
            .iter()
            .find(|e| {
                items::creative_stack(e.creative_item_network_id).is_some_and(|s| s.item == java_id)
            })
            .map(|e| e.creative_item_network_id)
            .unwrap_or_else(|| panic!("{java} is not in the creative menu"))
    }

    /// `[CraftCreative, Take(created -> cursor)]` in one request.
    fn pick_to_cursor(id: i32, java: &str) -> ItemStackRequestEntry {
        let count = items::creative_stack(creative_id(java)).unwrap().count;
        request(
            id,
            vec![
                StackAction::CraftCreative {
                    creative_item_network_id: creative_id(java),
                    crafts: 1,
                },
                StackAction::Take {
                    count,
                    source: slot(container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT, id),
                    destination: slot(container_id::CURSOR, 0, 0),
                },
            ],
        )
    }

    fn place_cursor(
        id: i32,
        count: u8,
        cursor_id: i32,
        to: u8,
        to_id: i32,
    ) -> ItemStackRequestEntry {
        request(
            id,
            vec![StackAction::Place {
                count,
                source: slot(container_id::CURSOR, 0, cursor_id),
                destination: slot(container_id::HOTBAR, to, to_id),
            }],
        )
    }

    fn ok(outcome: &Outcome) {
        assert_eq!(
            outcome.response.status,
            stack_status::OK,
            "{:?}",
            outcome.response
        );
    }

    #[test]
    fn creative_pick_into_the_hotbar() {
        let mut v = InventoryView::new(true);
        let stone = composter_data::items::id("minecraft:stone").unwrap();
        let out = v.process(&pick_to_cursor(-1, "minecraft:stone"));
        ok(&out);
        let cursor = v.item(Place::Cursor).unwrap();
        assert_eq!(cursor.0.item, stone);
        assert_eq!(
            out.actions,
            vec![ClientAction::CreativeSetSlot {
                slot: Slot::Cursor,
                item: Some(ItemStack::new(stone, cursor.0.count)),
            }]
        );
        let resp = &out.response;
        let cursor_info = resp
            .containers
            .iter()
            .find(|c| c.container.container_id == container_id::CURSOR)
            .unwrap();
        assert_eq!(cursor_info.slots[0].stack_network_id, cursor.1);
        assert_eq!(cursor_info.slots[0].count, cursor.0.count);
        let created = resp
            .containers
            .iter()
            .find(|c| c.container.container_id == container_id::CREATED_OUTPUT)
            .unwrap();
        assert_eq!(created.slots[0].count, 0);
        assert_eq!(created.slots[0].stack_network_id, 0);

        // Place the whole stack into hotbar slot 3, naming the cursor by the earlier request.
        let out = v.process(&place_cursor(-3, cursor.0.count, -1, 3, 0));
        ok(&out);
        assert_eq!(
            out.actions,
            vec![ClientAction::MoveItems {
                from: Slot::Cursor,
                to: Slot::Inventory(3),
                count: cursor.0.count,
            }]
        );
        assert!(v.item(Place::Cursor).is_none());
        assert_eq!(v.item(Place::Slot(3)).unwrap().0.item, stone);
    }

    #[test]
    fn batch_recipe_validates_each_created_stack_before_committing() {
        let mut view = InventoryView::new(false);
        let log = ItemStack::new(composter_data::items::id("minecraft:oak_log").unwrap(), 17);
        view.set_from_core(Slot::Inventory(0), Some(log));
        let packets = crate::crafting::crafting_data();
        let recipe = packets
            .iter()
            .flat_map(|p| p.shapeless.iter().chain(&p.shaped))
            .find(|r| r.id == "minecraft:oak_planks")
            .unwrap();
        let select = StackAction::CraftRecipeAuto {
            recipe_network_id: recipe.network_id,
            number_of_crafts: 17,
            ingredients: vec![],
        };
        let take = |to, count| StackAction::Take {
            count,
            source: slot(container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT, -7),
            destination: slot(container_id::HOTBAR, to, 0),
        };
        let first = StackAction::Create { results_slot: 0 };
        let second = StackAction::Create { results_slot: 1 };
        for steps in [
            vec![second.clone(), take(1, 5)],
            vec![first.clone(), take(1, 64), first.clone(), take(2, 4)],
            vec![first.clone(), take(1, 60), second.clone(), take(2, 8)],
        ] {
            let req = request(-7, [vec![select.clone()], steps].concat());
            assert!(
                view.apply_recipe(&req, &mut Vec::new(), recipe.network_id, 17, true)
                    .is_err()
            );
        }
        let req = request(-7, vec![select, first, take(1, 64), second, take(2, 4)]);
        let (action, _) = view
            .apply_recipe(&req, &mut Vec::new(), recipe.network_id, 17, true)
            .unwrap();
        let ClientAction::CraftRecipe { request, .. } = action else {
            panic!("expected core craft")
        };
        assert_eq!(request.inputs[0].count, 17);
        assert_eq!(request.outputs[0].count, 64);
        assert_eq!(request.outputs[1].count, 4);
        assert_eq!(view.item(Place::Slot(0)).unwrap().0.count, 17);
    }

    #[test]
    fn recipe_book_can_reuse_the_slot_of_the_last_ingredient() {
        let mut view = InventoryView::new(false);
        let log = composter_data::items::id("minecraft:oak_log").unwrap();
        let packets = crate::crafting::crafting_data();
        let recipe = packets
            .iter()
            .flat_map(|p| &p.shaped)
            .find(|r| r.id == "minecraft:oak_planks")
            .unwrap();
        let req = request(
            -3,
            vec![
                StackAction::CraftRecipeAuto {
                    recipe_network_id: recipe.network_id,
                    number_of_crafts: 1,
                    ingredients: vec![],
                },
                StackAction::Take {
                    count: 4,
                    source: slot(container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT, -3),
                    destination: slot(container_id::HOTBAR, 0, 0),
                },
            ],
        );
        view.set_from_core(Slot::Inventory(0), Some(ItemStack::new(log, 1)));
        assert!(view.prepare_craft(&req).unwrap().is_ok());
        view.set_from_core(Slot::Inventory(0), Some(ItemStack::new(log, 2)));
        assert!(view.prepare_craft(&req).unwrap().is_err());
    }

    #[test]
    fn creative_pick_straight_into_a_slot() {
        let mut v = InventoryView::new(true);
        let dirt = composter_data::items::id("minecraft:dirt").unwrap();
        let count = items::creative_stack(creative_id("minecraft:dirt"))
            .unwrap()
            .count;
        let out = v.process(&request(
            -1,
            vec![
                StackAction::CraftCreative {
                    creative_item_network_id: creative_id("minecraft:dirt"),
                    crafts: 1,
                },
                StackAction::Place {
                    count,
                    source: slot(container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT, -1),
                    destination: slot(container_id::INVENTORY, 20, 0),
                },
            ],
        ));
        ok(&out);
        assert_eq!(
            out.actions,
            vec![ClientAction::CreativeSetSlot {
                slot: Slot::Inventory(20),
                item: Some(ItemStack::new(dirt, count)),
            }]
        );
    }

    #[test]
    fn unknown_creative_item_is_rejected_and_changes_nothing() {
        let mut v = InventoryView::new(true);
        let out = v.process(&request(
            -1,
            vec![StackAction::CraftCreative {
                creative_item_network_id: 9_999_999,
                crafts: 1,
            }],
        ));
        assert_eq!(out.response.status, stack_status::ERROR);
        assert_eq!(out.response.request_id, -1);
        assert!(out.response.containers.is_empty());
        assert!(out.actions.is_empty());
        assert!(v.item(Place::CreatedOutput).is_none());
        assert!(out.resend.contains(&Place::CreatedOutput));
    }

    #[test]
    fn rejected_requests_are_all_or_nothing() {
        let mut v = InventoryView::new(true);
        ok(&v.process(&pick_to_cursor(-1, "minecraft:stone")));
        let cursor_id = v.item(Place::Cursor).unwrap().1;
        // Place into slot 1 (fine), then swap with a wrong id (rejected): slot 1 stays empty.
        let out = v.process(&request(
            -3,
            vec![
                StackAction::Place {
                    count: 1,
                    source: slot(container_id::CURSOR, 0, cursor_id),
                    destination: slot(container_id::HOTBAR, 1, 0),
                },
                StackAction::Swap {
                    source: slot(container_id::HOTBAR, 1, -3),
                    destination: slot(container_id::HOTBAR, 2, 77),
                },
            ],
        ));
        assert_eq!(out.response.status, stack_status::ERROR);
        assert!(v.item(Place::Slot(1)).is_none());
        assert_eq!(v.item(Place::Cursor).unwrap().1, cursor_id);
        assert!(out.actions.is_empty());
        assert!(out.resend.contains(&Place::Cursor));
        assert!(out.resend.contains(&Place::Slot(1)));
    }

    #[test]
    fn split_move_swap_destroy_and_drop() {
        let mut v = InventoryView::new(true);
        let stone = composter_data::items::id("minecraft:stone").unwrap();
        let dirt = composter_data::items::id("minecraft:dirt").unwrap();
        ok(&v.process(&pick_to_cursor(-1, "minecraft:stone")));
        let total = v.item(Place::Cursor).unwrap().0.count;
        let c = v.item(Place::Cursor).unwrap().1;
        ok(&v.process(&place_cursor(-3, total, c, 0, 0)));
        // Split: take half of slot 0 to the cursor.
        let s0 = v.item(Place::Slot(0)).unwrap();
        let half = s0.0.count / 2;
        let out = v.process(&request(
            -5,
            vec![StackAction::Take {
                count: half,
                source: slot(container_id::HOTBAR, 0, s0.1),
                destination: slot(container_id::CURSOR, 0, 0),
            }],
        ));
        ok(&out);
        assert_eq!(
            out.actions,
            vec![ClientAction::MoveItems {
                from: Slot::Inventory(0),
                to: Slot::Cursor,
                count: half,
            }]
        );
        assert_eq!(v.item(Place::Cursor).unwrap().0.count, half);
        // Place the half on slot 5, then merge one back.
        let c = v.item(Place::Cursor).unwrap().1;
        ok(&v.process(&place_cursor(-7, half, c, 5, 0)));
        let s5 = v.item(Place::Slot(5)).unwrap();
        let s0 = v.item(Place::Slot(0)).unwrap();
        let out = v.process(&request(
            -9,
            vec![StackAction::Place {
                count: 1,
                source: slot(container_id::HOTBAR, 5, s5.1),
                destination: slot(container_id::HOTBAR, 0, s0.1),
            }],
        ));
        ok(&out);
        assert_eq!(v.item(Place::Slot(0)).unwrap().0.count, total - half + 1);
        assert_eq!(v.item(Place::Slot(5)).unwrap().0.count, half - 1);

        // Swap slot 0 (stone) with a dirt stack in slot 8.
        ok(&v.process(&pick_to_cursor(-11, "minecraft:dirt")));
        let c = v.item(Place::Cursor).unwrap();
        ok(&v.process(&place_cursor(-13, c.0.count, c.1, 8, 0)));
        let (a, b) = (
            v.item(Place::Slot(0)).unwrap(),
            v.item(Place::Slot(8)).unwrap(),
        );
        let out = v.process(&request(
            -15,
            vec![StackAction::Swap {
                source: slot(container_id::HOTBAR, 0, a.1),
                destination: slot(container_id::HOTBAR, 8, b.1),
            }],
        ));
        ok(&out);
        assert_eq!(v.item(Place::Slot(0)).unwrap().0.item, dirt);
        assert_eq!(v.item(Place::Slot(8)).unwrap().0.item, stone);
        assert_eq!(
            out.actions,
            vec![ClientAction::SwapItems {
                a: Slot::Inventory(0),
                b: Slot::Inventory(8),
            }]
        );

        // Merging different items is refused.
        let (a, b) = (
            v.item(Place::Slot(0)).unwrap(),
            v.item(Place::Slot(8)).unwrap(),
        );
        let out = v.process(&request(
            -17,
            vec![StackAction::Place {
                count: 1,
                source: slot(container_id::HOTBAR, 0, a.1),
                destination: slot(container_id::HOTBAR, 8, b.1),
            }],
        ));
        assert_eq!(out.response.status, stack_status::ERROR);

        // Destroy part of a stack and then drop the rest.
        let a = v.item(Place::Slot(0)).unwrap();
        let out = v.process(&request(
            -19,
            vec![StackAction::Destroy {
                count: 1,
                source: slot(container_id::HOTBAR, 0, a.1),
            }],
        ));
        ok(&out);
        assert_eq!(
            out.actions,
            vec![ClientAction::CreativeSetSlot {
                slot: Slot::Inventory(0),
                item: Some(ItemStack::new(dirt, 63)),
            }]
        );
        let a = v.item(Place::Slot(0)).unwrap();
        assert_eq!(a.0.count, 63);
        let out = v.process(&request(
            -21,
            vec![StackAction::Drop {
                count: 63,
                source: slot(container_id::HOTBAR, 0, a.1),
                randomly: false,
            }],
        ));
        ok(&out);
        assert!(v.item(Place::Slot(0)).is_none());
        assert_eq!(
            out.actions,
            vec![ClientAction::DropItems {
                from: Slot::Inventory(0),
                count: 63,
            }]
        );
        let info = &out.response.containers[0].slots[0];
        assert_eq!((info.count, info.stack_network_id), (0, 0));
    }

    #[test]
    fn survival_allows_move_swap_drop_and_containers_but_refuses_creative() {
        let mut v = InventoryView::new(false);
        let stone = composter_data::items::id("minecraft:stone").unwrap();
        // Creative pick is refused in survival.
        let out = v.process(&pick_to_cursor(-1, "minecraft:stone"));
        assert_eq!(out.response.status, stack_status::ERROR);
        assert!(v.item(Place::Cursor).is_none());

        // Survival move and drop work, plus open containers.
        v.set_from_core(Slot::Inventory(2), Some(ItemStack::new(stone, 5)));
        let held = v.item(Place::Slot(2)).unwrap();
        let out = v.process(&request(
            -3,
            vec![StackAction::MineBlock {
                hotbar_slot: 2,
                predicted_durability: 0,
                stack_network_id: held.1,
            }],
        ));
        ok(&out);
        assert!(out.actions.is_empty());

        // Open a 3-row chest and move 2 stones into container slot 4.
        v.open_container(ContainerKind::Generic { rows: 3 }, &[const { None }; 27]);
        let out = v.process(&request(
            -5,
            vec![StackAction::Place {
                count: 2,
                source: slot(container_id::HOTBAR, 2, held.1),
                destination: slot(container_id::LEVEL_ENTITY, 4, 0),
            }],
        ));
        ok(&out);
        assert_eq!(
            out.actions,
            vec![ClientAction::MoveItems {
                from: Slot::Inventory(2),
                to: Slot::Container(4),
                count: 2,
            }]
        );
        assert_eq!(v.item(Place::Container(4)).unwrap().0.count, 2);

        // Destroy is refused in survival.
        let rem = v.item(Place::Slot(2)).unwrap();
        let out = v.process(&request(
            -7,
            vec![StackAction::Destroy {
                count: 1,
                source: slot(container_id::HOTBAR, 2, rem.1),
            }],
        ));
        assert_eq!(out.response.status, stack_status::ERROR);
    }

    #[test]
    fn hopper_dropper_and_dispenser_windows_use_their_container_types() {
        for (kind, ctype, size) in [
            (ContainerKind::Hopper, container_type::HOPPER, 5u8),
            (ContainerKind::Dropper, container_type::DROPPER, 9),
            (ContainerKind::Dispenser, container_type::DISPENSER, 9),
        ] {
            let mut v = InventoryView::new(false);
            let open = v.open_container(kind, &vec![None; usize::from(size)]);
            assert_eq!((open.container_type, open.slots), (ctype, size));
            let stone = composter_data::items::id("minecraft:stone").unwrap();
            v.set_from_core(Slot::Inventory(2), Some(ItemStack::new(stone, 5)));
            let held = v.item(Place::Slot(2)).unwrap();
            let out = v.process(&request(
                -5,
                vec![StackAction::Place {
                    count: 2,
                    source: slot(container_id::HOTBAR, 2, held.1),
                    destination: slot(container_id::LEVEL_ENTITY, size - 1, 0),
                }],
            ));
            ok(&out);
            assert_eq!(
                out.actions,
                vec![ClientAction::MoveItems {
                    from: Slot::Inventory(2),
                    to: Slot::Container(size - 1),
                    count: 2,
                }]
            );
        }
    }

    #[test]
    fn armor_and_offhand_map_between_bedrock_and_core_slots() {
        let mut v = InventoryView::new(false);
        let helmet = composter_data::items::id("minecraft:diamond_helmet").unwrap();
        v.set_from_core(Slot::Inventory(0), Some(ItemStack::new(helmet, 1)));
        let s0 = v.item(Place::Slot(0)).unwrap();
        // Bedrock armor slot 0 = helmet -> core HEAD_SLOT (39).
        let out = v.process(&request(
            -1,
            vec![StackAction::Place {
                count: 1,
                source: slot(container_id::HOTBAR, 0, s0.1),
                destination: slot(container_id::ARMOR, 0, 0),
            }],
        ));
        ok(&out);
        assert_eq!(
            out.actions,
            vec![ClientAction::MoveItems {
                from: Slot::Inventory(0),
                to: Slot::Inventory(HEAD_SLOT),
                count: 1,
            }]
        );
        assert!(v.item(Place::Slot(HEAD_SLOT)).is_some());
    }

    #[test]
    fn stale_ids_are_rejected() {
        let mut v = InventoryView::new(true);
        ok(&v.process(&pick_to_cursor(-1, "minecraft:stone")));
        let c = v.item(Place::Cursor).unwrap();
        let out = v.process(&place_cursor(-3, c.0.count, c.1 + 1000, 0, 0));
        assert_eq!(out.response.status, stack_status::ERROR);
        let out = v.process(&place_cursor(-5, c.0.count, -99, 0, 0));
        assert_eq!(out.response.status, stack_status::ERROR);
        let out = v.process(&place_cursor(-7, c.0.count, c.1, 0, 5));
        assert_eq!(out.response.status, stack_status::ERROR);
        assert_eq!(v.item(Place::Cursor).unwrap(), c);
    }

    #[test]
    fn bad_slots_and_unknown_containers_are_refused() {
        let mut v = InventoryView::new(true);
        for destination in [
            slot(container_id::HOTBAR, 36, 0),
            slot(container_id::ARMOR, 4, 0),
            slot(container_id::OFFHAND, 2, 0),
            slot(container_id::CURSOR, 1, 0),
            slot(container_id::CREATED_OUTPUT, 49, 0),
            slot(container_id::LEVEL_ENTITY, 0, 0),
            StackSlot {
                container: FullContainerName {
                    container_id: container_id::INVENTORY,
                    dynamic_id: Some(1),
                },
                slot: 1,
                stack_network_id: 0,
            },
        ] {
            ok(&v.process(&pick_to_cursor(-1, "minecraft:stone")));
            let c = v.item(Place::Cursor).unwrap();
            let out = v.process(&request(
                -3,
                vec![StackAction::Place {
                    count: 1,
                    source: slot(container_id::CURSOR, 0, c.1),
                    destination,
                }],
            ));
            assert_eq!(out.response.status, stack_status::ERROR, "{destination:?}");
            v.clear_ui();
        }
        // Zero counts and over-counts are refused too.
        ok(&v.process(&pick_to_cursor(-5, "minecraft:stone")));
        let c = v.item(Place::Cursor).unwrap();
        for count in [0u8, 200] {
            let out = v.process(&place_cursor(-7, count, c.1, 0, 0));
            assert_eq!(out.response.status, stack_status::ERROR, "count {count}");
        }
    }

    #[test]
    fn unsupported_and_empty_requests_are_refused() {
        let mut v = InventoryView::new(true);
        let mut r = request(-1, vec![]);
        assert_eq!(v.process(&r).response.status, stack_status::ERROR);
        r.unsupported = true;
        assert_eq!(v.process(&r).response.status, stack_status::ERROR);
        let out = v.process(&request(-3, vec![StackAction::Create { results_slot: 0 }]));
        assert_eq!(out.response.status, stack_status::ERROR);
    }

    #[test]
    fn core_updates_keep_ids_when_nothing_changed() {
        let mut v = InventoryView::new(true);
        let stack = ItemStack::new(composter_data::items::id("minecraft:stone").unwrap(), 4);
        v.set_from_core(Slot::Inventory(1), Some(stack.clone()));
        let id = v.item(Place::Slot(1)).unwrap().1;
        v.set_from_core(Slot::Inventory(1), Some(stack.clone()));
        assert_eq!(v.item(Place::Slot(1)).unwrap().1, id);
        v.set_from_core(
            Slot::Inventory(1),
            Some(ItemStack {
                count: 3,
                ..stack.clone()
            }),
        );
        assert_ne!(v.item(Place::Slot(1)).unwrap().1, id);
        v.set_from_core(Slot::Inventory(1), None);
        assert!(v.item(Place::Slot(1)).is_none());
        // Out-of-range slots and empty stacks are ignored without panicking.
        v.set_from_core(Slot::Inventory(200), Some(stack.clone()));
        v.set_from_core(Slot::Inventory(2), Some(ItemStack { count: 0, ..stack }));
        assert!(v.item(Place::Slot(2)).is_none());
    }

    #[test]
    fn request_limit_allows_bursts_and_refills() {
        let mut limit = RequestLimit::new();
        let start = limit.last;
        assert!(limit.allow(start, 100));
        assert!(!limit.allow(start, 1));
        assert!(limit.allow(start + Duration::from_secs(1), 50));
    }

    fn java(name: &str) -> u32 {
        composter_data::items::id(name).unwrap()
    }

    fn station_view(kind: ContainerKind) -> InventoryView {
        let mut v = InventoryView::new(false);
        let slots = kind.container_slots().unwrap();
        v.open_container(kind, &vec![None; slots]);
        v
    }

    /// A station result taken into hotbar slot 0.
    fn take_result(count: u8, id: i32) -> StackAction {
        StackAction::Take {
            count,
            source: slot(container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT, id),
            destination: slot(container_id::HOTBAR, 0, 0),
        }
    }

    fn prepared(
        v: &InventoryView,
        req: &ItemStackRequestEntry,
    ) -> (Vec<ClientAction>, StationResponse) {
        match v.prepare_station(req) {
            Some(Ok(plan)) => plan,
            other => panic!(
                "expected a station plan, got {:?}",
                other.map(|r| r.is_ok())
            ),
        }
    }

    #[test]
    fn enchanting_selects_the_option_by_its_recipe_id() {
        let mut v = station_view(ContainerKind::Enchanting);
        let lapis = ItemStack::new(java("minecraft:lapis_lazuli"), 3);
        v.set_from_core(
            Slot::Container(0),
            Some(ItemStack::new(java("minecraft:iron_sword"), 1)),
        );
        v.set_from_core(Slot::Container(1), Some(lapis.clone()));
        let take = StackAction::Take {
            count: 1,
            source: slot(container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT, -5),
            destination: StackSlot {
                container: FullContainerName::new(container_id::ENCHANTING_INPUT),
                slot: ui_slot::ENCHANTING_INPUT,
                stack_network_id: 0,
            },
        };
        let select = |option| StackAction::CraftRecipe {
            recipe_network_id: screens::ENCHANT_NET_ID_BASE + option,
            number_of_crafts: 1,
        };
        let req = request(-5, vec![select(1), take.clone()]);
        let (actions, response) = prepared(&v, &req);
        assert_eq!(actions, vec![ClientAction::MenuButton(1)]);
        // The core took one lapis and enchanted the sword.
        v.set_from_core(Slot::Container(1), Some(ItemStack { count: 2, ..lapis }));
        let out = v.complete_station(response);
        ok(&out);
        assert!(!out.response.containers.is_empty());
        // An option the table never offered is refused without reaching the core.
        let bad = request(-6, vec![select(3), take]);
        assert!(matches!(v.prepare_station(&bad), Some(Err(_))));
    }

    #[test]
    fn a_station_request_the_core_did_not_act_on_is_refused() {
        let mut v = station_view(ContainerKind::Enchanting);
        v.set_from_core(
            Slot::Container(0),
            Some(ItemStack::new(java("minecraft:iron_sword"), 1)),
        );
        let req = request(
            -5,
            vec![
                StackAction::CraftRecipe {
                    recipe_network_id: 0,
                    number_of_crafts: 1,
                },
                take_result(1, -5),
            ],
        );
        let (_, response) = prepared(&v, &req);
        let out = v.complete_station(response);
        assert_eq!(out.response.status, stack_status::ERROR);
    }

    #[test]
    fn anvil_rename_and_combine_goes_through_the_core() {
        let mut v = station_view(ContainerKind::Anvil);
        let sword = ItemStack::new(java("minecraft:iron_sword"), 1);
        v.set_from_core(Slot::Container(0), Some(sword.clone()));
        v.set_from_core(Slot::Container(1), Some(sword.clone()));
        let mut req = request(
            -9,
            vec![
                StackAction::CraftRecipeOptional {
                    recipe_network_id: 0,
                    filter_string_index: 0,
                },
                take_result(1, -9),
            ],
        );
        req.filter_strings = vec!["Excalibur".to_string()];
        let (actions, response) = prepared(&v, &req);
        assert_eq!(
            actions,
            vec![
                ClientAction::RenameItem("Excalibur".to_string()),
                ClientAction::MoveItems {
                    from: Slot::Container(2),
                    to: Slot::Inventory(0),
                    count: 1,
                },
            ]
        );
        v.set_from_core(Slot::Container(0), None);
        v.set_from_core(Slot::Container(1), None);
        v.set_from_core(Slot::Inventory(0), Some(ItemStack { damage: 3, ..sword }));
        let out = v.complete_station(response);
        ok(&out);
        // No rename: the filter index is -1 and the name stays empty.
        let mut plain = req.clone();
        plain.actions[0] = StackAction::CraftRecipeOptional {
            recipe_network_id: 0,
            filter_string_index: -1,
        };
        let (actions, _) = prepared(&v, &plain);
        assert_eq!(actions[0], ClientAction::RenameItem(String::new()));
        // A filter index the request does not have is refused.
        plain.actions[0] = StackAction::CraftRecipeOptional {
            recipe_network_id: 0,
            filter_string_index: 4,
        };
        assert!(matches!(v.prepare_station(&plain), Some(Err(_))));
    }

    #[test]
    fn grindstone_takes_the_result_through_the_core() {
        let mut v = station_view(ContainerKind::Grindstone);
        let sword = ItemStack::new(java("minecraft:iron_sword"), 1);
        v.set_from_core(Slot::Container(0), Some(sword.clone()));
        let req = request(
            -4,
            vec![
                StackAction::CraftGrindstone {
                    recipe_network_id: 0,
                    crafts: 1,
                    repair_cost: 0,
                },
                take_result(1, -4),
            ],
        );
        let (actions, response) = prepared(&v, &req);
        assert_eq!(
            actions,
            vec![ClientAction::MoveItems {
                from: Slot::Container(2),
                to: Slot::Inventory(0),
                count: 1,
            }]
        );
        v.set_from_core(Slot::Container(0), None);
        v.set_from_core(Slot::Inventory(0), Some(sword));
        ok(&v.complete_station(response));
    }

    fn offer(cost_a: ItemStack, cost_b: Option<ItemStack>) -> TradeOffer {
        TradeOffer {
            cost_a: cost_a.clone(),
            base_cost_a: cost_a,
            cost_b,
            result: ItemStack::new(java("minecraft:bread"), 3),
            uses: 0,
            max_uses: 12,
            reward_exp: true,
            special_price_diff: 0,
            demand: 0,
            price_multiplier: 0.05,
            xp: 2,
        }
    }

    fn trade(id: u32) -> ItemStackRequestEntry {
        request(
            -2,
            vec![
                StackAction::CraftRecipe {
                    recipe_network_id: screens::TRADE_NET_ID_BASE + id,
                    number_of_crafts: 1,
                },
                take_result(3, -2),
            ],
        )
    }

    #[test]
    fn trading_fills_the_payment_only_when_it_is_missing() {
        let emerald = ItemStack::new(java("minecraft:emerald"), 2);
        let book = ItemStack::new(java("minecraft:book"), 1);
        let mut v = station_view(ContainerKind::Merchant);
        v.set_merchant_offers(vec![
            offer(emerald.clone(), None),
            offer(emerald.clone(), Some(book.clone())),
        ]);
        let take = ClientAction::MoveItems {
            from: Slot::Container(2),
            to: Slot::Inventory(0),
            count: 3,
        };
        // Without a second input: empty slots, the trade is selected first.
        let (actions, _) = prepared(&v, &trade(0));
        assert_eq!(actions, vec![ClientAction::SelectTrade(0), take.clone()]);
        // One emerald of the two it costs is not enough.
        v.set_from_core(
            Slot::Container(0),
            Some(ItemStack {
                count: 1,
                ..emerald.clone()
            }),
        );
        let (actions, _) = prepared(&v, &trade(0));
        assert_eq!(actions, vec![ClientAction::SelectTrade(0), take.clone()]);
        let mut paid = emerald.clone();
        paid.count = 5;
        v.set_from_core(Slot::Container(0), Some(paid));
        let (actions, response) = prepared(&v, &trade(0));
        assert_eq!(actions, vec![take.clone()]);
        v.set_from_core(Slot::Container(0), None);
        v.set_from_core(
            Slot::Inventory(0),
            Some(ItemStack::new(java("minecraft:bread"), 3)),
        );
        ok(&v.complete_station(response));
        // With a second input, both slots must be covered.
        v.set_from_core(Slot::Container(0), Some(emerald.clone()));
        let (actions, _) = prepared(&v, &trade(1));
        assert_eq!(actions, vec![ClientAction::SelectTrade(1), take.clone()]);
        v.set_from_core(Slot::Container(1), Some(book));
        let (actions, _) = prepared(&v, &trade(1));
        assert_eq!(actions, vec![take]);
        // The recipe book click of an unknown trade is refused, and a click without a result
        // only fills the payment.
        assert!(matches!(v.prepare_station(&trade(2)), Some(Err(_))));
        let auto = request(
            -8,
            vec![StackAction::CraftRecipeAuto {
                recipe_network_id: screens::TRADE_NET_ID_BASE,
                number_of_crafts: 1,
                ingredients: vec![],
            }],
        );
        let (actions, _) = prepared(&v, &auto);
        assert_eq!(actions, vec![ClientAction::SelectTrade(0)]);
    }

    #[test]
    fn brewing_stand_slots_map_to_the_core_slots() {
        let mut v = InventoryView::new(false);
        let open = v.open_container(ContainerKind::BrewingStand, &vec![None; 5]);
        assert_eq!(open.container_type, container_type::BREWING_STAND);
        let bottle = ItemStack::new(java("minecraft:glass_bottle"), 1);
        v.set_from_core(Slot::Inventory(0), Some(bottle.clone()));
        let id = v.item(Place::Slot(0)).unwrap().1;
        // (container, client slot, core container slot)
        for (container, client, core) in [
            (container_id::BREWING_RESULT, 1, 0),
            (container_id::BREWING_RESULT, 3, 2),
            (container_id::BREWING_INPUT, 0, 3),
            (container_id::BREWING_FUEL, 4, 4),
        ] {
            let mut v = InventoryView::new(false);
            v.open_container(ContainerKind::BrewingStand, &vec![None; 5]);
            v.set_from_core(Slot::Inventory(0), Some(bottle.clone()));
            let out = v.process(&request(
                -1,
                vec![StackAction::Take {
                    count: 1,
                    source: slot(container_id::HOTBAR, 0, id),
                    destination: slot(container, client, 0),
                }],
            ));
            ok(&out);
            assert_eq!(
                out.actions,
                vec![ClientAction::MoveItems {
                    from: Slot::Inventory(0),
                    to: Slot::Container(core),
                    count: 1,
                }]
            );
        }
    }

    #[test]
    fn a_double_chest_window_has_54_slots() {
        let stone = ItemStack::new(1, 5);
        let mut items = vec![None; 54];
        items[40] = Some(stone.clone());
        let mut v = InventoryView::new(false);
        let open = v.open_container(ContainerKind::Generic { rows: 6 }, &items);
        assert_eq!(open.slots, 54);
        assert_eq!(v.open().map(|o| o.slots), Some(54));
    }}

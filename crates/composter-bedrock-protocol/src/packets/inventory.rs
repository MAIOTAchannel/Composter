//! Inventory, hotbar and command packets.
//!
//! Checked against gophertunnel (`minecraft/protocol/packet`, 2225) and CloudburstMC/Protocol
//! (`InventorySlotSerializer_v975`, `InventoryContentSerializer_v1001`,
//! `MobEquipmentSerializer_v975`, `InventoryTransactionSerializer_v2225`,
//! `ItemStackResponseSerializer_v2193`, `CommandRequestSerializer_v898`). None of these changed
//! between 2225 and 2259 (`codec/v2259` has no serializer for them); the tests
//! `inventory_packets_are_identical_in_2225_and_2259` and
//! `item_stack_packets_are_identical_in_2225_and_2259` pin that down.

use super::PacketBody;
use super::items::ItemInstance;
use super::player::{InventoryAction, LegacySetItemSlot, UseItemTransactionData};
use crate::codec::{BlockPos, Reader, Vec3, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;
use uuid::Uuid;

/// Container ids as they travel in `FullContainerName` (`ContainerEnumName` of the Mojang
/// protocol documents, gophertunnel `Container*` of 2225 and Cloudburst `ContainerSlotType`
/// after its `shift(21, 1)` for `RecipeBook` all agree on these numbers).
pub mod container_id {
    pub const ANVIL_INPUT: u8 = 0;
    pub const ANVIL_MATERIAL: u8 = 1;
    pub const ANVIL_RESULT_PREVIEW: u8 = 2;
    pub const SMITHING_TABLE_INPUT: u8 = 3;
    pub const SMITHING_TABLE_MATERIAL: u8 = 4;
    pub const SMITHING_TABLE_RESULT_PREVIEW: u8 = 5;
    pub const ARMOR: u8 = 6;
    pub const LEVEL_ENTITY: u8 = 7;
    pub const BEACON_PAYMENT: u8 = 8;
    pub const BREWING_INPUT: u8 = 9;
    pub const BREWING_RESULT: u8 = 10;
    pub const BREWING_FUEL: u8 = 11;
    pub const COMBINED_HOTBAR_AND_INVENTORY: u8 = 12;
    pub const CRAFTING_INPUT: u8 = 13;
    pub const CRAFTING_OUTPUT_PREVIEW: u8 = 14;
    pub const ENCHANTING_INPUT: u8 = 22;
    pub const ENCHANTING_MATERIAL: u8 = 23;
    pub const FURNACE_FUEL: u8 = 24;
    pub const FURNACE_INGREDIENT: u8 = 25;
    pub const FURNACE_RESULT: u8 = 26;
    pub const HORSE_EQUIP: u8 = 27;
    pub const HOTBAR: u8 = 28;
    pub const INVENTORY: u8 = 29;
    pub const SHULKER_BOX: u8 = 30;
    /// The old trade screen (`TradeIngredient1`..): not used by `UpdateTrade` with the new UI.
    pub const TRADE_INGREDIENT_1: u8 = 31;
    pub const TRADE_INGREDIENT_2: u8 = 32;
    pub const TRADE_RESULT_PREVIEW: u8 = 33;
    pub const OFFHAND: u8 = 34;
    pub const LOOM_INPUT: u8 = 41;
    pub const LOOM_DYE: u8 = 42;
    pub const LOOM_MATERIAL: u8 = 43;
    pub const LOOM_RESULT_PREVIEW: u8 = 44;
    pub const BLAST_FURNACE_INGREDIENT: u8 = 45;
    pub const SMOKER_INGREDIENT: u8 = 46;
    /// The new trade screen (`UpdateTrade.new_trade_ui`).
    pub const TRADE2_INGREDIENT_1: u8 = 47;
    pub const TRADE2_INGREDIENT_2: u8 = 48;
    pub const TRADE2_RESULT_PREVIEW: u8 = 49;
    pub const GRINDSTONE_INPUT: u8 = 50;
    pub const GRINDSTONE_ADDITIONAL: u8 = 51;
    pub const GRINDSTONE_RESULT_PREVIEW: u8 = 52;
    pub const STONECUTTER_INPUT: u8 = 53;
    pub const STONECUTTER_RESULT_PREVIEW: u8 = 54;
    pub const CARTOGRAPHY_INPUT: u8 = 55;
    pub const CARTOGRAPHY_ADDITIONAL: u8 = 56;
    pub const CARTOGRAPHY_RESULT_PREVIEW: u8 = 57;
    pub const BARREL: u8 = 58;
    pub const CURSOR: u8 = 59;
    pub const CREATED_OUTPUT: u8 = 60;
    pub const SMITHING_TABLE_TEMPLATE: u8 = 61;
    /// `CrafterLevelEntityContainer` (`ContainerEnumName`, protocol documentation 2269).
    pub const CRAFTER_LEVEL_ENTITY: u8 = 62;
    pub const DYNAMIC: u8 = 63;
}

/// Slot numbers inside the player UI container (window id 124) that the station screens use.
/// Enchanting, anvil and grindstone come from Dragonfly's handlers; the trade slots are the
/// ones the client is known to use but no reference states them (see BEDROCK-SCREENS.md).
pub mod ui_slot {
    pub const ANVIL_INPUT: u8 = 1;
    /// `PlayerUIContainer.md`: the beacon payment slot.
    pub const BEACON_PAYMENT: u8 = 27;
    pub const ANVIL_MATERIAL: u8 = 2;
    pub const ENCHANTING_INPUT: u8 = 14;
    pub const ENCHANTING_MATERIAL: u8 = 15;
    pub const GRINDSTONE_INPUT: u8 = 16;
    pub const GRINDSTONE_ADDITIONAL: u8 = 17;
    pub const TRADE2_INGREDIENT_1: u8 = 4;
    pub const TRADE2_INGREDIENT_2: u8 = 5;
    /// `PlayerUIContainer.md` (official) lists these; Dragonfly's handlers agree.
    pub const STONECUTTER_INPUT: u8 = 3;
    pub const LOOM_INPUT: u8 = 9;
    pub const LOOM_DYE: u8 = 10;
    pub const LOOM_MATERIAL: u8 = 11;
    pub const CARTOGRAPHY_INPUT: u8 = 12;
    pub const CARTOGRAPHY_ADDITIONAL: u8 = 13;
    /// Smithing table: not in the official table; Dragonfly's `handler_smithing.go` only.
    pub const SMITHING_INPUT: u8 = 51;
    pub const SMITHING_MATERIAL: u8 = 52;
    pub const SMITHING_TEMPLATE: u8 = 53;
}

/// Container types carried by `ContainerOpen` and `ContainerClose`.
pub mod container_type {
    pub const CONTAINER: u8 = 0;
    pub const WORKBENCH: u8 = 1;
    pub const FURNACE: u8 = 2;
    pub const ENCHANTMENT: u8 = 3;
    pub const BREWING_STAND: u8 = 4;
    pub const ANVIL: u8 = 5;
    pub const DISPENSER: u8 = 6;
    pub const DROPPER: u8 = 7;
    pub const HOPPER: u8 = 8;
    /// `ContainerType.MINECART_CHEST` and `MINECART_HOPPER`: the screens of the container
    /// minecarts (the entity's unique id travels in the open packet).
    pub const MINECART_CHEST: u8 = 10;
    pub const MINECART_HOPPER: u8 = 11;
    /// `ContainerType.HORSE`: the screen of a horse, donkey, mule or llama (the entity's unique
    /// id travels in the open packet).
    pub const HORSE: u8 = 12;
    /// `ContainerType.TRADING`: the villager trade screen.
    pub const TRADE: u8 = 15;
    pub const BEACON: u8 = 13;
    pub const LOOM: u8 = 24;
    pub const LECTERN: u8 = 25;
    pub const GRINDSTONE: u8 = 26;
    pub const BLAST_FURNACE: u8 = 27;
    pub const SMOKER: u8 = 28;
    pub const STONECUTTER: u8 = 29;
    pub const CARTOGRAPHY: u8 = 30;
    pub const SMITHING_TABLE: u8 = 33;
    /// `ContainerType.CHEST_BOAT`: the screen of a chest boat or raft.
    pub const CHEST_BOAT: u8 = 34;
    /// `ContainerType.CRAFTER` (protocol documentation, Cloudburst `ContainerType`).
    pub const CRAFTER: u8 = 36;
}

/// Window ids used by `InventoryContent`, `InventorySlot`, `MobEquipment` and `ContainerClose`.
pub mod window_id {
    pub const INVENTORY: u32 = 0;
    pub const OFFHAND: u32 = 119;
    pub const ARMOR: u32 = 120;
    /// The player UI container (cursor, crafting grids, the created-item output).
    pub const UI: u32 = 124;
    pub const DYNAMIC: u32 = 125;
}

/// The slot of the created-item output in the UI container.
pub const CREATED_OUTPUT_SLOT: u8 = 50;

/// Most requests accepted in one `ItemStackRequest` packet.
pub const MAX_STACK_REQUESTS: usize = 32;
/// Most actions accepted in one request.
pub const MAX_STACK_ACTIONS: usize = 32;
/// Most filter strings accepted in one request.
pub const MAX_FILTER_STRINGS: usize = 4;
const MAX_FILTER_STRING_BYTES: usize = 256;
/// Most legacy slot descriptors and actions accepted in one `InventoryTransaction`.
pub const MAX_TRANSACTION_ENTRIES: usize = 64;
/// Longest command line accepted, in bytes (vanilla caps it at 1000 characters).
pub const MAX_COMMAND_BYTES: usize = 4096;
/// Largest content array of `InventoryContent` accepted.
const MAX_CONTENT_SLOTS: usize = 256;

/// `FullContainerName`: a container kind and, for dynamic containers, its dynamic id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FullContainerName {
    pub container_id: u8,
    pub dynamic_id: Option<u32>,
}

impl FullContainerName {
    pub const fn new(container_id: u8) -> Self {
        Self {
            container_id,
            dynamic_id: None,
        }
    }

    pub(crate) fn encode(&self, w: &mut Writer) {
        w.u8(self.container_id);
        w.optional(&self.dynamic_id, |w, id| w.u32(*id));
    }

    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            container_id: r.u8()?,
            dynamic_id: r.optional(|r| r.u32())?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// InventoryContent / InventorySlot / MobEquipment / ContainerClose
// ---------------------------------------------------------------------------------------------

/// Maximum names per packet (Mojang ContainerRegistryCleanupPacketPayload).
pub const MAX_REMOVED_CONTAINERS: usize = 1000;

/// Release previously registered dynamic containers, not ordinary screen ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerRegistryCleanup {
    pub removed_containers: Vec<FullContainerName>,
}

impl ContainerRegistryCleanup {
    fn check_len(len: usize) -> Result<()> {
        if len > MAX_REMOVED_CONTAINERS {
            return Err(ProtocolError::TooLarge {
                what: "removed containers",
                len,
                max: MAX_REMOVED_CONTAINERS,
            });
        }
        Ok(())
    }
}

impl PacketBody for ContainerRegistryCleanup {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        Self::check_len(self.removed_containers.len())?;
        w.array_with(&self.removed_containers, |w, name| name.encode(w));
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let len = r.count(2)?;
        Self::check_len(len)?;
        let mut removed_containers = crate::codec::vec_for_count(len);
        for _ in 0..len {
            removed_containers.push(FullContainerName::decode(r)?);
        }
        Ok(Self { removed_containers })
    }
}

/// Select the player's hotbar slot on the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerHotbar {
    pub selected_slot: u32,
    pub container_id: u8,
    pub select: bool,
}

impl PacketBody for PlayerHotbar {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u32(self.selected_slot);
        w.u8(self.container_id);
        w.bool(self.select);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            selected_slot: r.var_u32()?,
            container_id: r.u8()?,
            select: r.bool()?,
        })
    }
}

/// The whole content of a window (server to client).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InventoryContent {
    pub window_id: u32,
    pub content: Vec<ItemInstance>,
    pub container: FullContainerName,
    pub storage_item: ItemInstance,
}

impl PacketBody for InventoryContent {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u32(self.window_id);
        w.array_with(&self.content, |w, i| i.encode(w));
        self.container.encode(w);
        self.storage_item.encode(w);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let window_id = r.var_u32()?;
        let n = r.count(1)?;
        if n > MAX_CONTENT_SLOTS {
            return Err(ProtocolError::TooLarge {
                what: "inventory content",
                len: n,
                max: MAX_CONTENT_SLOTS,
            });
        }
        let mut content = crate::codec::vec_for_count(n);
        for _ in 0..n {
            content.push(ItemInstance::decode(r)?);
        }
        Ok(Self {
            window_id,
            content,
            container: FullContainerName::decode(r)?,
            storage_item: ItemInstance::decode(r)?,
        })
    }
}

/// One slot of a window (server to client).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InventorySlot {
    pub window_id: u32,
    pub slot: u32,
    pub container: Option<FullContainerName>,
    pub storage_item: Option<ItemInstance>,
    pub item: ItemInstance,
}

impl PacketBody for InventorySlot {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u32(self.window_id);
        w.var_u32(self.slot);
        w.optional(&self.container, |w, c| c.encode(w));
        w.optional(&self.storage_item, |w, i| i.encode(w));
        self.item.encode(w);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            window_id: r.var_u32()?,
            slot: r.var_u32()?,
            container: r.optional(FullContainerName::decode)?,
            storage_item: r.optional(ItemInstance::decode)?,
            item: ItemInstance::decode(r)?,
        })
    }
}

/// Selecting a hotbar slot. Client to server when the player scrolls or presses a number key;
/// server to client to select a slot (dragonfly `SendHeldSlot`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MobEquipment {
    pub entity_runtime_id: u64,
    pub item: ItemInstance,
    pub inventory_slot: u8,
    pub hotbar_slot: u8,
    pub window_id: u8,
}

impl PacketBody for MobEquipment {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        self.item.encode(w);
        w.u8(self.inventory_slot);
        w.u8(self.hotbar_slot);
        w.u8(self.window_id);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            item: ItemInstance::decode(r)?,
            inventory_slot: r.u8()?,
            hotbar_slot: r.u8()?,
            window_id: r.u8()?,
        })
    }
}

/// Opens a container screen on the client (ID 46).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContainerOpen {
    pub window_id: u8,
    pub container_type: u8,
    pub position: BlockPos,
    pub entity_unique_id: i64,
}

impl PacketBody for ContainerOpen {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.window_id);
        w.u8(self.container_type);
        w.block_pos(self.position);
        w.var_i64(self.entity_unique_id);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            window_id: r.u8()?,
            container_type: r.u8()?,
            position: r.block_pos()?,
            entity_unique_id: r.var_i64()?,
        })
    }
}

/// Mounted inventory layout. Equipment acceptance rules are encoded in
/// network-little-endian NBT, not a length-prefixed item list.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateEquip {
    pub window_id: u8,
    pub window_type: u8,
    pub size: i32,
    pub entity_unique_id: i64,
    pub data: composter_nbt::Compound,
}

impl PacketBody for UpdateEquip {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.window_id);
        w.u8(self.window_type);
        w.var_i32(self.size);
        w.var_i64(self.entity_unique_id);
        w.nbt_compound(&self.data)
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            window_id: r.u8()?,
            window_type: r.u8()?,
            size: r.var_i32()?,
            entity_unique_id: r.var_i64()?,
            data: r.nbt_compound()?,
        })
    }
}

/// The trade screen of a villager or wandering trader (ID 80, `UpdateTrade`).
///
/// `offers` is the network NBT of the offers: `{Recipes: [{buyA, buyB, sell, maxUses, uses,
/// rewardExp, traderExp, buyCountA, demand, priceMultiplierA, tier, netId, ...}], TierExpRequirements}`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateTrade {
    pub window_id: u8,
    pub window_type: u8,
    /// The merchant level (`TradeTier`).
    pub size: i32,
    pub trade_tier: i32,
    pub villager_unique_id: i64,
    pub entity_unique_id: i64,
    pub display_name: String,
    pub new_trade_ui: bool,
    pub demand_based_prices: bool,
    pub offers: composter_nbt::Compound,
}

impl PacketBody for UpdateTrade {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.window_id);
        w.u8(self.window_type);
        w.var_i32(self.size);
        w.var_i32(self.trade_tier);
        w.var_i64(self.villager_unique_id);
        w.var_i64(self.entity_unique_id);
        w.string(&self.display_name);
        w.bool(self.new_trade_ui);
        w.bool(self.demand_based_prices);
        w.nbt_compound(&self.offers)
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            window_id: r.u8()?,
            window_type: r.u8()?,
            size: r.var_i32()?,
            trade_tier: r.var_i32()?,
            villager_unique_id: r.var_i64()?,
            entity_unique_id: r.var_i64()?,
            display_name: r.string()?,
            new_trade_ui: r.bool()?,
            demand_based_prices: r.bool()?,
            offers: r.nbt_compound()?,
        })
    }
}

/// One enchantment of an enchanting table option (type id below 128, so the type is a single
/// byte whether the version writes it as `uint8` or as a varint).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EnchantInstance {
    pub kind: u8,
    pub level: u8,
}

/// One of the options of the enchanting table.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EnchantOption {
    /// The level requirement and cost shown on the option.
    pub cost: u8,
    /// `ItemEnchants.slot`: the index of the option (0, 1 or 2).
    pub slot: i32,
    /// Three lists: enchantments applied on equipment, on self-use items and on items that are
    /// both. Vanilla fills one of them; clients show the one that matches the held item.
    pub enchantments: [Vec<EnchantInstance>; 3],
    /// The text shown in the Standard Galactic Alphabet.
    pub name: String,
    /// The recipe network id the client sends back in `CraftRecipe` to select the option.
    pub recipe_network_id: u32,
}

/// The options of the open enchanting table (ID 146, `PlayerEnchantOptions`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlayerEnchantOptions {
    pub options: Vec<EnchantOption>,
}

impl PacketBody for PlayerEnchantOptions {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.options, |w, o| {
            w.u8(o.cost);
            w.i32(o.slot);
            for list in &o.enchantments {
                w.array_with(list, |w, e| {
                    w.u8(e.kind);
                    w.u8(e.level);
                });
            }
            w.string(&o.name);
            w.var_u32(o.recipe_network_id);
        });
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let options = r.array_with_max(10, 16, "enchant options", |r| {
            let cost = r.u8()?;
            let slot = r.i32()?;
            let mut enchantments: [Vec<EnchantInstance>; 3] = Default::default();
            for list in &mut enchantments {
                *list = r.array_with_max(2, 64, "enchantments", |r| {
                    Ok(EnchantInstance {
                        kind: r.u8()?,
                        level: r.u8()?,
                    })
                })?;
            }
            Ok(EnchantOption {
                cost,
                slot,
                enchantments,
                name: r.string()?,
                recipe_network_id: r.var_u32()?,
            })
        })?;
        Ok(Self { options })
    }
}

pub mod brewing_data {
    pub const BREW_TIME: i32 = 0;
    pub const FUEL_AMOUNT: i32 = 1;
    pub const FUEL_TOTAL: i32 = 2;
}

pub mod furnace_data {
    pub const COOK_TIME: i32 = 0;
    pub const LIT_TIME: i32 = 1;
    pub const LIT_DURATION: i32 = 2;
}

/// Updates a property of an open block menu.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContainerSetData {
    pub window_id: u8,
    pub property: i32,
    pub value: i32,
}

impl PacketBody for ContainerSetData {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.window_id);
        w.var_i32(self.property);
        w.var_i32(self.value);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            window_id: r.u8()?,
            property: r.var_i32()?,
            value: r.var_i32()?,
        })
    }
}

/// A window was closed. The client sends it when it closes a screen; the server answers with the
/// same ids (dragonfly `ContainerCloseHandler`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContainerClose {
    pub window_id: u8,
    pub container_type: u8,
    pub server_side: bool,
}

impl PacketBody for ContainerClose {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.window_id);
        w.u8(self.container_type);
        w.bool(self.server_side);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            window_id: r.u8()?,
            container_type: r.u8()?,
            server_side: r.bool()?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// InventoryTransaction
// ---------------------------------------------------------------------------------------------

pub mod use_item_action {
    pub const CLICK_BLOCK: i32 = 0;
    pub const CLICK_AIR: i32 = 1;
    pub const BREAK_BLOCK: i32 = 2;
}

#[derive(Debug, Clone, PartialEq)]
pub struct UseItemOnEntityData {
    pub target_runtime_id: u64,
    /// 0 interact, 1 attack.
    pub action_type: i32,
    pub hotbar_slot: i32,
    pub hand: u8,
    pub held_item: ItemInstance,
    pub position: Vec3,
    pub clicked_position: Vec3,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReleaseItemData {
    pub action_type: i32,
    pub hotbar_slot: i32,
    pub held_item: ItemInstance,
    pub head_position: Vec3,
    pub hand: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TransactionData {
    Normal,
    Mismatch,
    /// Only the item-use fields are set; the legacy request and the actions live in
    /// [`InventoryTransaction`].
    UseItem(UseItemTransactionData),
    UseItemOnEntity(UseItemOnEntityData),
    ReleaseItem(ReleaseItemData),
}

impl TransactionData {
    fn type_id(&self) -> u32 {
        match self {
            TransactionData::Normal => 0,
            TransactionData::Mismatch => 1,
            TransactionData::UseItem(_) => 2,
            TransactionData::UseItemOnEntity(_) => 3,
            TransactionData::ReleaseItem(_) => 4,
        }
    }
}

/// The legacy inventory transaction. Servers with server-authoritative inventory still receive
/// item use on blocks (placing), dropping from the hotbar and attacks through it.
#[derive(Debug, Clone, PartialEq)]
pub struct InventoryTransaction {
    pub legacy_request_id: i32,
    pub legacy_set_item_slots: Option<Vec<LegacySetItemSlot>>,
    pub actions: Vec<InventoryAction>,
    pub data: TransactionData,
}

impl PacketBody for InventoryTransaction {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.legacy_request_id);
        w.optional(&self.legacy_set_item_slots, |w, slots| {
            w.array_with(slots, |w, s| {
                w.u8(s.container_id);
                w.byte_slice(&s.slots);
            })
        });
        w.var_u32(self.data.type_id());
        w.array_with(&self.actions, |w, a| a.encode(w));
        match &self.data {
            TransactionData::Normal | TransactionData::Mismatch => {}
            TransactionData::UseItem(d) => d.encode_data(w),
            TransactionData::UseItemOnEntity(d) => {
                w.var_u64(d.target_runtime_id);
                w.var_i32(d.action_type);
                w.var_i32(d.hotbar_slot);
                w.u8(d.hand);
                d.held_item.encode(w);
                w.vec3(d.position);
                w.vec3(d.clicked_position);
            }
            TransactionData::ReleaseItem(d) => {
                w.var_i32(d.action_type);
                w.var_i32(d.hotbar_slot);
                d.held_item.encode(w);
                w.vec3(d.head_position);
                w.u8(d.hand);
            }
        }
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let legacy_request_id = r.var_i32()?;
        let legacy_set_item_slots = r.optional(|r| {
            let n = r.count(2)?;
            if n > MAX_TRANSACTION_ENTRIES {
                return Err(ProtocolError::TooLarge {
                    what: "legacy item slots",
                    len: n,
                    max: MAX_TRANSACTION_ENTRIES,
                });
            }
            let mut out = crate::codec::vec_for_count(n);
            for _ in 0..n {
                out.push(LegacySetItemSlot {
                    container_id: r.u8()?,
                    slots: r.byte_slice_max(MAX_TRANSACTION_ENTRIES)?.to_vec(),
                });
            }
            Ok(out)
        })?;
        let kind = r.var_u32()?;
        let n = r.count(6)?;
        if n > MAX_TRANSACTION_ENTRIES {
            return Err(ProtocolError::TooLarge {
                what: "inventory actions",
                len: n,
                max: MAX_TRANSACTION_ENTRIES,
            });
        }
        let mut actions = crate::codec::vec_for_count(n);
        for _ in 0..n {
            actions.push(InventoryAction::decode(r)?);
        }
        let data = match kind {
            0 => TransactionData::Normal,
            1 => TransactionData::Mismatch,
            2 => TransactionData::UseItem(UseItemTransactionData::decode_data(r)?),
            3 => TransactionData::UseItemOnEntity(UseItemOnEntityData {
                target_runtime_id: r.var_u64()?,
                action_type: r.var_i32()?,
                hotbar_slot: r.var_i32()?,
                hand: r.u8()?,
                held_item: ItemInstance::decode(r)?,
                position: r.vec3()?,
                clicked_position: r.vec3()?,
            }),
            4 => TransactionData::ReleaseItem(ReleaseItemData {
                action_type: r.var_i32()?,
                hotbar_slot: r.var_i32()?,
                held_item: ItemInstance::decode(r)?,
                head_position: r.vec3()?,
                hand: r.u8()?,
            }),
            other => {
                return Err(ProtocolError::InvalidValue {
                    what: "inventory transaction type",
                    value: i64::from(other),
                });
            }
        };
        Ok(Self {
            legacy_request_id,
            legacy_set_item_slots,
            actions,
            data,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// ItemStackRequest / ItemStackResponse
// ---------------------------------------------------------------------------------------------

/// `StackRequestSlotInfo`: where an action reads or writes. `stack_network_id` is the stack id the
/// client believes is in the slot; negative ids refer to the output of an earlier request
/// (`-request_id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StackSlot {
    pub container: FullContainerName,
    pub slot: u8,
    pub stack_network_id: i32,
}

impl StackSlot {
    fn encode(&self, w: &mut Writer) {
        self.container.encode(w);
        w.u8(self.slot);
        w.i32(self.stack_network_id);
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            container: FullContainerName::decode(r)?,
            slot: r.u8()?,
            stack_network_id: r.i32()?,
        })
    }
}

/// Action variants on the wire (the index in the client's variant list, which skips the two
/// container actions that are never sent).
mod variant {
    pub const TAKE: u32 = 0;
    pub const PLACE: u32 = 1;
    pub const SWAP: u32 = 2;
    pub const DROP: u32 = 3;
    pub const DESTROY: u32 = 4;
    pub const CONSUME: u32 = 5;
    pub const CREATE: u32 = 6;
    pub const MINE_BLOCK: u32 = 9;
    pub const CRAFT_RECIPE: u32 = 10;
    pub const CRAFT_RECIPE_AUTO: u32 = 11;
    pub const BEACON_PAYMENT: u32 = 8;
    pub const CRAFT_CREATIVE: u32 = 12;
    pub const CRAFT_RECIPE_OPTIONAL: u32 = 13;
    pub const CRAFT_REPAIR_AND_DISENCHANT: u32 = 14;
    pub const CRAFT_LOOM: u32 = 15;
    pub const CRAFT_RESULTS_DEPRECATED: u32 = 18;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackAction {
    Take {
        count: u8,
        source: StackSlot,
        destination: StackSlot,
    },
    Place {
        count: u8,
        source: StackSlot,
        destination: StackSlot,
    },
    Swap {
        source: StackSlot,
        destination: StackSlot,
    },
    Drop {
        count: u8,
        source: StackSlot,
        randomly: bool,
    },
    Destroy {
        count: u8,
        source: StackSlot,
    },
    Consume {
        count: u8,
        source: StackSlot,
    },
    Create {
        results_slot: u8,
    },
    MineBlock {
        hotbar_slot: i32,
        predicted_durability: i32,
        stack_network_id: i32,
    },
    CraftRecipe {
        recipe_network_id: u32,
        number_of_crafts: u8,
    },
    CraftRecipeAuto {
        recipe_network_id: u32,
        number_of_crafts: u8,
        ingredients: Vec<super::ItemDescriptorCount>,
    },
    CraftResultsDeprecated {
        result_items: Vec<super::StackRequestItem>,
        times_crafted: u8,
    },
    CraftCreative {
        creative_item_network_id: u32,
        crafts: u8,
    },
    /// An anvil result (`CraftRecipeOptional`). `filter_string_index` names the entry of the
    /// request's filter strings that holds the new item name (`-1`: no rename).
    CraftRecipeOptional {
        recipe_network_id: u32,
        filter_string_index: i32,
    },
    /// A grindstone result (`CraftRepairAndDisenchant`).
    CraftGrindstone {
        recipe_network_id: i32,
        crafts: u8,
        repair_cost: i32,
    },
    /// The beacon's effect choice: Bedrock effect ids, 0 for none.
    BeaconPayment {
        primary_effect: i32,
        secondary_effect: i32,
    },
    /// A loom result: the pattern identifier.
    CraftLoom {
        pattern: String,
        crafts: u8,
    },
}

impl StackAction {
    fn encode(&self, w: &mut Writer) {
        let (variant, legacy) = match self {
            StackAction::Take { .. } => (variant::TAKE, 0),
            StackAction::Place { .. } => (variant::PLACE, 1),
            StackAction::Swap { .. } => (variant::SWAP, 2),
            StackAction::Drop { .. } => (variant::DROP, 3),
            StackAction::Destroy { .. } => (variant::DESTROY, 4),
            StackAction::Consume { .. } => (variant::CONSUME, 5),
            StackAction::Create { .. } => (variant::CREATE, 6),
            StackAction::BeaconPayment { .. } => (variant::BEACON_PAYMENT, 10),
            StackAction::MineBlock { .. } => (variant::MINE_BLOCK, 11),
            StackAction::CraftRecipe { .. } => (variant::CRAFT_RECIPE, 12),
            StackAction::CraftRecipeAuto { .. } => (variant::CRAFT_RECIPE_AUTO, 13),
            StackAction::CraftCreative { .. } => (variant::CRAFT_CREATIVE, 14),
            StackAction::CraftRecipeOptional { .. } => (variant::CRAFT_RECIPE_OPTIONAL, 15),
            StackAction::CraftGrindstone { .. } => (variant::CRAFT_REPAIR_AND_DISENCHANT, 16),
            StackAction::CraftLoom { .. } => (variant::CRAFT_LOOM, 17),
            StackAction::CraftResultsDeprecated { .. } => (variant::CRAFT_RESULTS_DEPRECATED, 20),
        };
        w.var_u32(variant);
        w.u8(legacy);
        match self {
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
                w.u8(*count);
                source.encode(w);
                destination.encode(w);
            }
            StackAction::Swap {
                source,
                destination,
            } => {
                source.encode(w);
                destination.encode(w);
            }
            StackAction::Drop {
                count,
                source,
                randomly,
            } => {
                w.u8(*count);
                source.encode(w);
                w.bool(*randomly);
            }
            StackAction::Destroy { count, source } | StackAction::Consume { count, source } => {
                w.u8(*count);
                source.encode(w);
            }
            StackAction::Create { results_slot } => w.u8(*results_slot),
            StackAction::MineBlock {
                hotbar_slot,
                predicted_durability,
                stack_network_id,
            } => {
                w.var_i32(*hotbar_slot);
                w.var_i32(*predicted_durability);
                w.i32(*stack_network_id);
            }
            StackAction::BeaconPayment {
                primary_effect,
                secondary_effect,
            } => {
                w.var_i32(*primary_effect);
                w.var_i32(*secondary_effect);
            }
            StackAction::CraftCreative {
                creative_item_network_id,
                crafts,
            } => {
                w.var_u32(*creative_item_network_id);
                w.u8(*crafts);
            }
            StackAction::CraftRecipeOptional {
                recipe_network_id,
                filter_string_index,
            } => {
                w.var_u32(*recipe_network_id);
                w.i32(*filter_string_index);
            }
            StackAction::CraftGrindstone {
                recipe_network_id,
                crafts,
                repair_cost,
            } => {
                w.i32(*recipe_network_id);
                w.u8(*crafts);
                w.var_i32(*repair_cost);
            }
            StackAction::CraftLoom { pattern, crafts } => {
                w.string(pattern);
                w.u8(*crafts);
            }
            StackAction::CraftRecipe {
                recipe_network_id,
                number_of_crafts,
            } => {
                w.var_u32(*recipe_network_id);
                w.u8(*number_of_crafts);
            }
            StackAction::CraftRecipeAuto {
                recipe_network_id,
                number_of_crafts,
                ingredients,
            } => {
                w.var_u32(*recipe_network_id);
                w.u8(*number_of_crafts);
                w.array_with(ingredients, |w, item| item.encode_request(w));
            }
            StackAction::CraftResultsDeprecated {
                result_items,
                times_crafted,
            } => {
                w.array_with(result_items, |w, item| item.encode(w));
                w.u8(*times_crafted);
            }
        }
    }

    /// `None` for an action this crate cannot parse (its length is unknown, so the rest of the
    /// packet is lost with it).
    fn decode(r: &mut Reader<'_>) -> Result<Option<Self>> {
        let variant = r.var_u32()?;
        let _legacy = r.u8()?;
        Ok(Some(match variant {
            variant::TAKE => StackAction::Take {
                count: r.u8()?,
                source: StackSlot::decode(r)?,
                destination: StackSlot::decode(r)?,
            },
            variant::PLACE => StackAction::Place {
                count: r.u8()?,
                source: StackSlot::decode(r)?,
                destination: StackSlot::decode(r)?,
            },
            variant::SWAP => StackAction::Swap {
                source: StackSlot::decode(r)?,
                destination: StackSlot::decode(r)?,
            },
            variant::DROP => StackAction::Drop {
                count: r.u8()?,
                source: StackSlot::decode(r)?,
                randomly: r.bool()?,
            },
            variant::DESTROY => StackAction::Destroy {
                count: r.u8()?,
                source: StackSlot::decode(r)?,
            },
            variant::CONSUME => StackAction::Consume {
                count: r.u8()?,
                source: StackSlot::decode(r)?,
            },
            variant::CREATE => StackAction::Create {
                results_slot: r.u8()?,
            },
            variant::BEACON_PAYMENT => StackAction::BeaconPayment {
                primary_effect: r.var_i32()?,
                secondary_effect: r.var_i32()?,
            },
            variant::MINE_BLOCK => StackAction::MineBlock {
                hotbar_slot: r.var_i32()?,
                predicted_durability: r.var_i32()?,
                stack_network_id: r.i32()?,
            },
            variant::CRAFT_CREATIVE => StackAction::CraftCreative {
                creative_item_network_id: r.var_u32()?,
                crafts: r.u8()?,
            },
            variant::CRAFT_RECIPE_OPTIONAL => StackAction::CraftRecipeOptional {
                recipe_network_id: r.var_u32()?,
                filter_string_index: r.i32()?,
            },
            variant::CRAFT_REPAIR_AND_DISENCHANT => StackAction::CraftGrindstone {
                recipe_network_id: r.i32()?,
                crafts: r.u8()?,
                repair_cost: r.var_i32()?,
            },
            variant::CRAFT_LOOM => StackAction::CraftLoom {
                pattern: r.string_max(MAX_FILTER_STRING_BYTES)?,
                crafts: r.u8()?,
            },
            variant::CRAFT_RECIPE => StackAction::CraftRecipe {
                recipe_network_id: r.var_u32()?,
                number_of_crafts: r.u8()?,
            },
            variant::CRAFT_RECIPE_AUTO => StackAction::CraftRecipeAuto {
                recipe_network_id: r.var_u32()?,
                number_of_crafts: r.u8()?,
                ingredients: r.array_with_max(
                    4,
                    64,
                    "auto craft ingredient descriptors",
                    super::ItemDescriptorCount::decode_request,
                )?,
            },
            variant::CRAFT_RESULTS_DEPRECATED => StackAction::CraftResultsDeprecated {
                result_items: r.array_with_max(
                    6,
                    64,
                    "predicted craft results",
                    super::StackRequestItem::decode,
                )?,
                times_crafted: r.u8()?,
            },
            _ => return Ok(None),
        }))
    }
}

/// One request of an `ItemStackRequest` (also embedded in `PlayerAuthInput`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemStackRequestEntry {
    pub request_id: i32,
    pub actions: Vec<StackAction>,
    pub filter_strings: Vec<String>,
    pub filter_cause: i32,
    /// An action this crate cannot parse was found: `actions` holds what came before it and
    /// nothing after this request could be read. The request must be rejected.
    pub unsupported: bool,
}

impl ItemStackRequestEntry {
    pub(crate) fn encode(&self, w: &mut Writer) -> Result<()> {
        if self.unsupported {
            return Err(ProtocolError::InvalidValue {
                what: "unsupported stack request action (cannot encode)",
                value: i64::from(self.request_id),
            });
        }
        w.var_i32(self.request_id);
        w.array_with(&self.actions, |w, a| a.encode(w));
        w.array_with(&self.filter_strings, |w, s| w.string(s));
        w.i32(self.filter_cause);
        Ok(())
    }

    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let request_id = r.var_i32()?;
        let n = r.count(2)?;
        if n > MAX_STACK_ACTIONS {
            return Err(ProtocolError::TooLarge {
                what: "stack request actions",
                len: n,
                max: MAX_STACK_ACTIONS,
            });
        }
        let mut actions = crate::codec::vec_for_count(n);
        for _ in 0..n {
            match StackAction::decode(r)? {
                Some(a) => actions.push(a),
                None => {
                    return Ok(Self {
                        request_id,
                        actions,
                        unsupported: true,
                        ..Self::default()
                    });
                }
            }
        }
        let n = r.count(1)?;
        if n > MAX_FILTER_STRINGS {
            return Err(ProtocolError::TooLarge {
                what: "filter strings",
                len: n,
                max: MAX_FILTER_STRINGS,
            });
        }
        let mut filter_strings = crate::codec::vec_for_count(n);
        for _ in 0..n {
            filter_strings.push(r.string_max(MAX_FILTER_STRING_BYTES)?);
        }
        Ok(Self {
            request_id,
            actions,
            filter_strings,
            filter_cause: r.i32()?,
            unsupported: false,
        })
    }
}

/// Item stack requests of the client (server-authoritative inventory).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemStackRequest {
    pub requests: Vec<ItemStackRequestEntry>,
}

impl PacketBody for ItemStackRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.count(self.requests.len());
        for request in &self.requests {
            request.encode(w)?;
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let n = r.count(4)?;
        if n > MAX_STACK_REQUESTS {
            return Err(ProtocolError::TooLarge {
                what: "stack requests",
                len: n,
                max: MAX_STACK_REQUESTS,
            });
        }
        let mut requests = crate::codec::vec_for_count(n);
        for _ in 0..n {
            let entry = ItemStackRequestEntry::decode(r)?;
            let stop = entry.unsupported;
            requests.push(entry);
            if stop {
                // The rest of the packet cannot be located.
                r.rest();
                break;
            }
        }
        Ok(Self { requests })
    }
}

pub mod stack_status {
    pub const OK: u8 = 0;
    pub const ERROR: u8 = 1;
}

/// The stack the server says is in a slot after a request.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StackResponseSlot {
    pub slot: u8,
    pub hotbar_slot: u8,
    pub count: u8,
    /// 0 for an empty slot (not sent).
    pub stack_network_id: i32,
    pub custom_name: String,
    pub filtered_custom_name: Option<String>,
    pub durability_correction: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StackResponseContainer {
    pub container: FullContainerName,
    pub slots: Vec<StackResponseSlot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StackResponse {
    pub status: u8,
    pub request_id: i32,
    pub containers: Vec<StackResponseContainer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemStackResponse {
    pub responses: Vec<StackResponse>,
}

impl PacketBody for ItemStackResponse {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.responses, |w, resp| {
            w.u8(resp.status);
            w.var_i32(resp.request_id);
            if resp.containers.is_empty() {
                w.bool(false);
                return;
            }
            w.bool(true);
            w.array_with(&resp.containers, |w, c| {
                c.container.encode(w);
                w.array_with(&c.slots, |w, s| {
                    w.u8(s.slot);
                    w.u8(s.hotbar_slot);
                    w.u8(s.count);
                    // Only a positive id is sent; an empty slot has none.
                    if s.stack_network_id > 0 {
                        w.bool(true);
                        w.var_i32(s.stack_network_id);
                    } else {
                        w.bool(false);
                    }
                    w.string(&s.custom_name);
                    w.optional(&s.filtered_custom_name, |w, n| w.string(n));
                    w.var_i32(s.durability_correction);
                });
            });
        });
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            responses: r.array_with(3, |r| {
                let status = r.u8()?;
                let request_id = r.var_i32()?;
                let containers = if r.bool()? {
                    r.array_with(3, |r| {
                        Ok(StackResponseContainer {
                            container: FullContainerName::decode(r)?,
                            slots: r.array_with(6, |r| {
                                Ok(StackResponseSlot {
                                    slot: r.u8()?,
                                    hotbar_slot: r.u8()?,
                                    count: r.u8()?,
                                    stack_network_id: if r.bool()? { r.var_i32()? } else { 0 },
                                    custom_name: r.string_max(256)?,
                                    filtered_custom_name: r.optional(|r| r.string_max(256))?,
                                    durability_correction: r.var_i32()?,
                                })
                            })?,
                        })
                    })?
                } else {
                    Vec::new()
                };
                Ok(StackResponse {
                    status,
                    request_id,
                    containers,
                })
            })?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// PlayerAction / commands
// ---------------------------------------------------------------------------------------------

/// A player action sent on its own (the ones that are not part of `PlayerAuthInput`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlayerAction {
    pub entity_runtime_id: u64,
    pub action: i32,
    pub block_position: BlockPos,
    pub result_position: BlockPos,
    pub face: i32,
}

impl PacketBody for PlayerAction {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        w.var_i32(self.action);
        w.block_pos(self.block_position);
        w.block_pos(self.result_position);
        w.var_i32(self.face);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            action: r.var_i32()?,
            block_position: r.block_pos()?,
            result_position: r.block_pos()?,
            face: r.var_i32()?,
        })
    }
}

/// Origin of a command. Since 1.21.120 (protocol 898) the origin travels as its name and the
/// player's unique id as a fixed 64-bit integer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOrigin {
    pub origin: String,
    pub uuid: Uuid,
    pub request_id: String,
    pub player_unique_id: i64,
}

impl Default for CommandOrigin {
    fn default() -> Self {
        Self {
            origin: "player".to_string(),
            uuid: Uuid::nil(),
            request_id: String::new(),
            player_unique_id: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandRequest {
    /// The command line including the leading slash.
    pub command: String,
    pub origin: CommandOrigin,
    pub internal: bool,
    pub version: String,
}

impl PacketBody for CommandRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.command);
        w.string(&self.origin.origin);
        w.uuid(&self.origin.uuid);
        w.string(&self.origin.request_id);
        w.i64(self.origin.player_unique_id);
        w.bool(self.internal);
        w.string(&self.version);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            command: r.string_max(MAX_COMMAND_BYTES)?,
            origin: CommandOrigin {
                origin: r.string_max(64)?,
                uuid: r.uuid()?,
                request_id: r.string_max(256)?,
                player_unique_id: r.i64()?,
            },
            internal: r.bool()?,
            version: r.string_max(64)?,
        })
    }
}

/// Parameter of a command overload.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandParameter {
    pub name: String,
    pub param_type: u32,
    pub optional: bool,
    pub options: u8,
}

/// One overload (parameter list) of a command.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandOverload {
    pub chaining: bool,
    pub parameters: Vec<CommandParameter>,
}

/// One command entry in [`AvailableCommands`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub description: String,
    pub flags: u16,
    /// Permission level name (`"any"`, `"gamedirectors"`, `"admin"`, `"host"`, `"owner"`,
    /// `"internal"`).
    pub permission_level: String,
    pub aliases_offset: u32,
    pub chained_subcommand_offsets: Vec<u32>,
    pub overloads: Vec<CommandOverload>,
}

impl Command {
    /// A simple command accepting optional free-text arguments.
    pub fn simple(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            flags: 0,
            permission_level: "any".to_owned(),
            aliases_offset: u32::MAX,
            chained_subcommand_offsets: Vec::new(),
            overloads: vec![CommandOverload {
                chaining: false,
                parameters: vec![CommandParameter {
                    name: "args".to_owned(),
                    // Valid | RawText in protocols 2225 and 2259.
                    param_type: 0x0010_0046,
                    optional: true,
                    options: 0,
                }],
            }],
        }
    }
}

/// Suggested values for a named command argument. Soft enums allow free input as well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSoftEnum {
    pub name: String,
    pub values: Vec<String>,
}

/// The command list (ID 76).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AvailableCommands {
    pub enum_values: Vec<String>,
    pub chained_subcommand_values: Vec<String>,
    pub suffixes: Vec<String>,
    pub commands: Vec<Command>,
    pub soft_enums: Vec<CommandSoftEnum>,
}

impl PacketBody for AvailableCommands {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        for list in [
            &self.enum_values,
            &self.chained_subcommand_values,
            &self.suffixes,
        ] {
            w.array_with(list, |w, s| w.string(s));
        }
        // Enums, chained subcommands: none.
        w.count(0);
        w.count(0);
        // Commands.
        w.array_with(&self.commands, |w, cmd| {
            w.string(&cmd.name);
            w.string(&cmd.description);
            w.u16(cmd.flags);
            w.string(&cmd.permission_level);
            w.u32(cmd.aliases_offset);
            w.array_with(&cmd.chained_subcommand_offsets, |w, o| w.u32(*o));
            w.array_with(&cmd.overloads, |w, ov| {
                w.bool(ov.chaining);
                w.array_with(&ov.parameters, |w, p| {
                    w.string(&p.name);
                    w.u32(p.param_type);
                    w.bool(p.optional);
                    w.u8(p.options);
                });
            });
        });
        w.array_with(&self.soft_enums, |w, choices| {
            w.string(&choices.name);
            w.array_with(&choices.values, |w, value| w.string(value));
        });
        // Constraints: none.
        w.count(0);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let enum_values = r.array_with(1, |r| r.string())?;
        let chained_subcommand_values = r.array_with(1, |r| r.string())?;
        let suffixes = r.array_with(1, |r| r.string())?;
        // Enums, chained subcommands: must be empty.
        for _ in 0..2 {
            if r.count(1)? != 0 {
                return Err(ProtocolError::InvalidValue {
                    what: "command enums (not supported)",
                    value: 0,
                });
            }
        }
        let commands = r.array_with(10, |r| {
            Ok(Command {
                name: r.string_max(128)?,
                description: r.string_max(512)?,
                flags: r.u16()?,
                permission_level: r.string_max(32)?,
                aliases_offset: r.u32()?,
                chained_subcommand_offsets: r.array_with(4, |r| r.u32())?,
                overloads: r.array_with(2, |r| {
                    Ok(CommandOverload {
                        chaining: r.bool()?,
                        parameters: r.array_with(7, |r| {
                            Ok(CommandParameter {
                                name: r.string_max(64)?,
                                param_type: r.u32()?,
                                optional: r.bool()?,
                                options: r.u8()?,
                            })
                        })?,
                    })
                })?,
            })
        })?;
        let soft_enums = r.array_with(2, |r| {
            Ok(CommandSoftEnum {
                name: r.string()?,
                values: r.array_with(1, |r| r.string())?,
            })
        })?;
        if r.count(1)? != 0 {
            return Err(ProtocolError::InvalidValue {
                what: "command constraints (not supported)",
                value: 0,
            });
        }
        Ok(Self {
            enum_values,
            chained_subcommand_values,
            suffixes,
            commands,
            soft_enums,
        })
    }
}

/// Preferences for furnace (1), blast furnace (2) and smoker (3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetPlayerFurnaceOptions {
    pub furnace_type: u8,
    pub left_tab: i32,
    pub filtering: bool,
    pub layout: i32,
}

impl PacketBody for SetPlayerFurnaceOptions {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.furnace_type);
        w.var_i32(self.left_tab);
        w.bool(self.filtering);
        w.var_i32(self.layout);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            furnace_type: r.u8()?,
            left_tab: r.var_i32()?,
            filtering: r.bool()?,
            layout: r.var_i32()?,
        })
    }
}

/// Pick-block feedback. PlayerHotbar remains authoritative for slot selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuiDataPickItem {
    pub item_name: String,
    pub item_effects: String,
    pub hotbar_slot: i32,
}

impl PacketBody for GuiDataPickItem {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.item_name);
        w.string(&self.item_effects);
        w.i32(self.hotbar_slot);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            item_name: r.string()?,
            item_effects: r.string()?,
            hotbar_slot: r.i32()?,
        })
    }
}

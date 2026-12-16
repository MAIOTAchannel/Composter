//! Inventory mirror and Java 26.3 container/item translation.

mod bundles;

use std::sync::Arc;

use composter_core::session::{
    CHEST_SLOT, ClientAction, ContainerKind, Enchantment, FEET_SLOT, FurnaceKind, GameMode,
    HEAD_SLOT, HOTBAR_SLOTS, INVENTORY_SLOTS, ItemMeta, ItemStack, LEGS_SLOT, MAIN_INVENTORY_SLOTS,
    OFFHAND_SLOT, PLAYER_CRAFT_SLOTS, Slot, TABLE_CRAFT_SLOTS,
};
use composter_java_protocol::codec::{Component, Decode, Reader};
use composter_java_protocol::packets::play::clientbound::{
    ContainerClose, ContainerSetContent, ContainerSetData, ContainerSetSlot, MountScreenOpen, OpenScreen,
    SetCursorItem, SetPlayerInventory,
};
use composter_java_protocol::packets::play::serverbound::ContainerClick;
use composter_java_protocol::packets::play::{
    self, UntrustedItemStack, container_input, data_component, menu_type,
};

fn max_stack_size(item_id: u32) -> u8 {
    let max = composter_data::items::max_stack_size(item_id);
    if max == 0 { 64 } else { max }
}

/// Converts a core [`ItemStack`] into the Java 26.3 wire representation.
pub(crate) fn item_to_wire(stack: &ItemStack) -> play::ItemStack {
    item_to_wire_inner(stack, true)
}

fn item_to_wire_inner(stack: &ItemStack, include_bundle: bool) -> play::ItemStack {
    let mut wire = play::ItemStack::new(
        i32::try_from(stack.item).unwrap_or(0),
        i32::from(stack.count),
    );
    wire.damage = i32::from(stack.damage);
    if let Some(meta) = &stack.meta {
        wire.custom_name = meta.custom_name.as_deref().map(Component::from_legacy);
        wire.lore = meta
            .lore
            .iter()
            .map(|l| Component::from_legacy(l))
            .collect();
        wire.enchantments = meta
            .enchantments
            .iter()
            .map(|e| (i32::from(e.id), i32::from(e.level)))
            .collect();
        wire.stored_enchantments = meta
            .stored_enchantments
            .iter()
            .map(|e| (i32::from(e.id), i32::from(e.level)))
            .collect();
        wire.repair_cost = i32::try_from(meta.repair_cost).unwrap_or(i32::MAX);
        wire.unbreakable = meta.unbreakable;
        if meta.disk_components.is_some() {
            let adventure = |key| {
                composter_core::adventure::block_names(stack, key)
                    .and_then(|names| {
                        names.into_iter()
                            .map(|name| composter_data::blocks::block_id_by_name(name).map(i32::from))
                            .collect::<Option<Vec<_>>>()
                    })
                    .unwrap_or_default()
            };
            wire.can_place_on = adventure(composter_core::adventure::CAN_PLACE);
            wire.can_break = adventure(composter_core::adventure::CAN_BREAK);
            wire.map_id = composter_core::maps::map_id(stack);
            wire.map_post_processing = composter_core::maps::map_post_processing(stack);
            wire.instrument = composter_core::item_wire::goat_horn(stack).and_then(|n| {
                composter_java_protocol::generated::registries::entry_id(
                    "minecraft:instrument", composter_core::item_wire::GOAT_HORNS[n],
                )
            });
            wire.suspicious_stew_effects = composter_core::item_wire::stew_effects(stack)
                .map(|entries| entries.into_iter().map(|(id, duration)| (i32::from(id), duration)).collect());
            wire.ominous_bottle_amplifier = composter_core::potion::ominous_amplifier(stack).map(i32::from);
            wire.lodestone_tracker = composter_core::maps::lodestone_tracker(stack).map(|t| {
                play::LodestoneTracker {
                    target: t.target.and_then(|(dim, pos)| {
                        Some((
                            composter_java_protocol::codec::Identifier::parse(&dim).ok()?,
                            composter_java_protocol::codec::BlockPos::new(pos.x, pos.y, pos.z),
                        ))
                    }),
                    tracked: t.tracked,
                }
            });
            wire.potion_contents = potion_to_wire(stack);
            wire.charged_projectiles = composter_core::charged::charged_projectiles(stack)
                .iter()
                .map(|loaded| item_to_wire_inner(&loaded.stack, false))
                .collect();
        }
        if meta.disk_components.is_some() {
            component_extras(stack, &mut wire);
            if include_bundle
                && let Some(items) = composter_core::bundle_move::BundleMove::plain_contents(stack)
            {
                wire.bundle_contents = items.iter().map(|item| item_to_wire_inner(item, false)).collect();
            }
        }
        if let Some(slots) = &meta.container
            && let Some(last) = slots.iter().take(27).rposition(Option::is_some)
        {
            wire.container = slots[..=last]
                .iter()
                .map(|item| item.as_ref().map(|s| item_to_wire_inner(s, false)))
                .collect();
        }
    }
    wire
}

/// The banner patterns, dyed colour, book contents and pot sherds kept in the disk components
/// of `stack`.
fn component_extras(stack: &ItemStack, wire: &mut play::ItemStack) {
    use composter_core::item_wire::component;
    use composter_nbt::Tag;
    let decoration = |data: &composter_nbt::Compound| {
        let colors = |key| match data.get(key) {
            Some(Tag::IntArray(values)) => values.iter().take(1024).copied().collect(),
            _ => Vec::new(),
        };
        let flag = |key| matches!(data.get(key), Some(Tag::Byte(n)) if *n != 0);
        play::Decoration {
            shape: match data.get_str("shape") {
                Some("large_ball") => 1,
                Some("star") => 2,
                Some("creeper") => 3,
                Some("burst") => 4,
                _ => 0,
            },
            colors: colors("colors"),
            fade_colors: colors("fade_colors"),
            trail: flag("has_trail"),
            twinkle: flag("has_twinkle"),
        }
    };
    if let Some(Tag::Compound(c)) = component(stack, "minecraft:firework_explosion") {
        wire.firework_star = Some(Box::new(decoration(&c)));
    }
    if let Some(Tag::Compound(c)) = component(stack, "minecraft:fireworks") {
        let duration = match c.get("flight_duration") {
            Some(Tag::Byte(n)) => i32::from(*n as u8),
            Some(Tag::Int(n)) => (*n).clamp(0, 255),
            _ => 0,
        };
        let list = match c.get("explosions") {
            Some(Tag::List(entries)) => entries.iter().take(256)
                .filter_map(Tag::as_compound).map(decoration).collect(),
            _ => Vec::new(),
        };
        wire.fireworks = Some((duration, list));
    }
    if let Some(Tag::List(layers)) = component(stack, "minecraft:banner_patterns") {
        wire.banner_patterns = layers
            .iter()
            .filter_map(|layer| {
                let Tag::Compound(c) = layer else {
                    return None;
                };
                let id = composter_java_protocol::generated::registries::entry_id(
                    "minecraft:banner_pattern",
                    c.get_str("pattern")?,
                )?;
                let name = c.get_str("color")?;
                let color = composter_world::DYE_NAMES.iter().position(|n| *n == name)?;
                Some((id, color as i32))
            })
            .collect();
    }
    match component(stack, "minecraft:dyed_color") {
        Some(Tag::Int(rgb)) => wire.dyed_color = Some(rgb),
        Some(Tag::Compound(c)) => wire.dyed_color = c.get_i32("rgb"),
        _ => {}
    }
    let page_text = |tag: &Tag| match tag {
        Tag::String(text) => Some(text.clone()),
        Tag::Compound(c) => c.get_str("raw").map(str::to_owned),
        _ => None,
    };
    if let Some(Tag::Compound(c)) = component(stack, "minecraft:writable_book_content")
        && let Some(Tag::List(pages)) = c.get("pages")
    {
        wire.writable_book = Some(pages.iter().filter_map(page_text).collect());
    }
    if let Some(Tag::Compound(c)) = component(stack, "minecraft:written_book_content") {
        let pages = match c.get("pages") {
            Some(Tag::List(pages)) => pages
                .iter()
                .filter_map(page_text)
                .map(Component::text)
                .collect(),
            _ => Vec::new(),
        };
        wire.written_book = Some(Box::new(play::WrittenBookWire {
            title: c.get("title").and_then(page_text).unwrap_or_default(),
            author: c.get_str("author").unwrap_or_default().to_owned(),
            generation: c.get_i32("generation").unwrap_or(0),
            pages,
            resolved: false,
        }));
    }
    wire.hive_honey = composter_core::item_wire::hive_honey(stack);
    if let Some(Tag::List(list)) = component(stack, "minecraft:bees") {
        wire.bees = list
            .iter()
            .filter_map(|entry| {
                let Tag::Compound(c) = entry else {
                    return None;
                };
                let Some(Tag::Compound(data)) = c.get("entity_data") else {
                    return None;
                };
                let kind = composter_data::entities::id(data.get_str("id")?)?;
                let mut data = data.clone();
                data.0.remove("id");
                Some(play::BeeOccupantWire {
                    entity_type: i32::try_from(kind).ok()?,
                    data,
                    ticks_in_hive: c.get_i32("ticks_in_hive").unwrap_or(0),
                    min_ticks_in_hive: c.get_i32("min_ticks_in_hive").unwrap_or(0),
                })
            })
            .take(3)
            .collect();
    }
    if let Some(names) = composter_core::item_wire::pot_sherds(stack) {
        wire.pot_decorations = Some(names.map(|n| {
            n.as_deref()
                .and_then(composter_data::items::id)
                .map(|id| id as i32)
        }));
    }
}

/// The `potion_contents` component of `stack`.
fn potion_to_wire(stack: &ItemStack) -> Option<Box<play::PotionContentsWire>> {
    let contents = composter_core::potion::contents_of(stack)?;
    let details = |e: &composter_world::EffectInstance| play::EffectDetails {
        amplifier: i32::from(e.amplifier),
        duration: e.duration,
        ambient: e.ambient,
        show_particles: e.show_particles,
        show_icon: e.show_icon,
    };
    Some(Box::new(play::PotionContentsWire {
        potion: contents
            .potion
            .as_deref()
            .and_then(composter_data::alchemy::potion_by_name)
            .map(|p| i32::from(p.id)),
        custom_color: contents.custom_color,
        custom_effects: contents
            .custom_effects
            .iter()
            .map(|e| (i32::from(e.effect), details(e)))
            .collect(),
        custom_name: contents.custom_name.clone(),
    }))
}

/// Converts a client-supplied [`UntrustedItemStack`] into a core [`ItemStack`], decoding
/// supported data components (`damage`, `unbreakable`, `custom_name`, `lore`, `enchantments`)
/// and ignoring unknown ones.
pub(crate) fn item_from_untrusted(wire: &UntrustedItemStack) -> Option<ItemStack> {
    if wire.count <= 0 {
        return None;
    }
    let item = u32::try_from(wire.item).ok()?;
    let count = u8::try_from(wire.count).unwrap_or(u8::MAX).max(1);
    let mut damage = 0u16;
    let mut meta = ItemMeta::default();
    let mut bottle = None;
    let mut instrument = None;
    let mut stew = None;
    for (id, bytes) in &wire.components {
        let mut r = Reader::new(bytes);
        match *id {
            data_component::INSTRUMENT => {
                let id = r.varint().ok()?.checked_sub(1)?;
                if instrument.is_some() || !r.is_empty() { return None; }
                instrument = Some(composter_core::item_wire::GOAT_HORNS.iter().position(|name| {
                    composter_java_protocol::generated::registries::entry_id("minecraft:instrument", name) == Some(id)
                })?);
            }
            data_component::SUSPICIOUS_STEW_EFFECTS => {
                let entries = r.list(256, |r| Ok((r.varint()?, r.varint()?))).ok()?;
                if stew.is_some() || !r.is_empty() { return None; }
                stew = Some(entries.into_iter().map(|(id, ticks)| {
                    Some((u8::try_from(id).ok()?, ticks))
                }).collect::<Option<Vec<_>>>()?);
            }
            data_component::OMINOUS_BOTTLE_AMPLIFIER => {
                let &[level @ 0..=4] = bytes.as_slice() else { return None };
                bottle = Some(level);
            }
            data_component::DAMAGE => {
                if let Ok(d) = r.varint()
                    && d >= 0
                {
                    damage = u16::try_from(d).unwrap_or(u16::MAX);
                }
            }
            data_component::UNBREAKABLE => {
                meta.unbreakable = true;
            }
            data_component::CUSTOM_NAME => {
                if let Ok(c) = Component::decode(&mut r) {
                    meta.custom_name = Some(c.plain_text());
                }
            }
            data_component::LORE => {
                if let Ok(lines) = r.list(256, Component::decode) {
                    meta.lore = lines.into_iter().map(|c| c.plain_text()).collect();
                }
            }
            data_component::ENCHANTMENTS => {
                if let Ok(list) = r.list(256, |r| Ok((r.varint()?, r.varint()?))) {
                    meta.enchantments = list
                        .into_iter()
                        .filter_map(|(eid, lvl)| {
                            Some(Enchantment {
                                id: u16::try_from(eid).ok()?,
                                level: u8::try_from(lvl).ok()?,
                            })
                        })
                        .collect();
                }
            }
            data_component::STORED_ENCHANTMENTS => {
                if let Ok(list) = r.list(256, |r| Ok((r.varint()?, r.varint()?))) {
                    meta.stored_enchantments = list
                        .into_iter()
                        .filter_map(|(eid, lvl)| {
                            Some(Enchantment {
                                id: u16::try_from(eid).ok()?,
                                level: u8::try_from(lvl).ok()?,
                            })
                        })
                        .collect();
                }
            }
            data_component::REPAIR_COST => {
                if let Ok(cost) = r.varint() {
                    meta.repair_cost = u32::try_from(cost).unwrap_or(0);
                }
            }
            _ => {}
        }
    }
    let has_meta = meta.custom_name.is_some()
        || !meta.lore.is_empty()
        || !meta.stored_enchantments.is_empty()
        || meta.repair_cost > 0
        || !meta.enchantments.is_empty()
        || meta.unbreakable;
    let mut stack = ItemStack {
        item,
        count,
        damage,
        meta: has_meta.then(|| Arc::new(meta)),
    };
    if let Some(n) = instrument && !composter_core::item_wire::set_goat_horn(&mut stack, n) {
        return None;
    }
    if let Some(effects) = stew && !composter_core::item_wire::set_stew_effects(&mut stack, &effects) {
        return None;
    }
    if let Some(level) = bottle
        && !composter_core::potion::set_ominous_amplifier(&mut stack, level)
    {
        return None;
    }
    Some(stack)
}

/// Converts a creative-mode packet menu slot (`InventoryMenu`) to a core [`Slot`].
pub(crate) fn creative_menu_slot(menu_slot: i16) -> Option<Slot> {
    player_menu_to_slot(menu_slot)
}

/// Maps a slot index in the player's own `InventoryMenu` (`container_id == 0`) to a core [`Slot`].
pub(crate) fn player_menu_to_slot(menu_slot: i16) -> Option<Slot> {
    match menu_slot {
        0 => Some(Slot::CraftResult),
        1..=4 => Some(Slot::Craft((menu_slot - 1) as u8)),
        5 => Some(Slot::Inventory(HEAD_SLOT)),
        6 => Some(Slot::Inventory(CHEST_SLOT)),
        7 => Some(Slot::Inventory(LEGS_SLOT)),
        8 => Some(Slot::Inventory(FEET_SLOT)),
        9..=35 => Some(Slot::Inventory(menu_slot as u8)),
        36..=44 => Some(Slot::Inventory((menu_slot - 36) as u8)),
        45 => Some(Slot::Inventory(OFFHAND_SLOT)),
        _ => None,
    }
}

/// Maps a core [`Slot`] to a slot index in the player's own `InventoryMenu` (`container_id == 0`).
fn slot_to_player_menu(slot: Slot) -> Option<i16> {
    match slot {
        Slot::CraftResult => Some(0),
        Slot::Craft(i) if i < PLAYER_CRAFT_SLOTS => Some(1 + i16::from(i)),
        Slot::Inventory(HEAD_SLOT) => Some(5),
        Slot::Inventory(CHEST_SLOT) => Some(6),
        Slot::Inventory(LEGS_SLOT) => Some(7),
        Slot::Inventory(FEET_SLOT) => Some(8),
        Slot::Inventory(i) if (9..36).contains(&i) => Some(i16::from(i)),
        Slot::Inventory(i) if i < HOTBAR_SLOTS => Some(36 + i16::from(i)),
        Slot::Inventory(OFFHAND_SLOT) => Some(45),
        _ => None,
    }
}

struct OpenWindow {
    container_id: i32,
    kind: ContainerKind,
    items: Vec<Option<ItemStack>>,
    /// The offers of a merchant window as last sent, to foresee what a repeated take leaves.
    trades: Vec<composter_core::session::TradeOffer>,
}

impl OpenWindow {
    fn top_slots(&self) -> i16 {
        match self.kind {
            ContainerKind::Generic { rows } => i16::from(rows) * 9,
            ContainerKind::Furnace(_) => 3,
            ContainerKind::Enchanting => 2,
            ContainerKind::Anvil
            | ContainerKind::Grindstone
            | ContainerKind::Merchant
            | ContainerKind::Cartography => 3,
            ContainerKind::Stonecutter => 2,
            ContainerKind::Loom | ContainerKind::Smithing => 4,
            ContainerKind::ShulkerBox { .. } => 27,
            ContainerKind::Hopper | ContainerKind::BrewingStand => 5,
            ContainerKind::Lectern | ContainerKind::Beacon => 1,
            ContainerKind::Dropper | ContainerKind::Dispenser | ContainerKind::Crafter => 9,
            ContainerKind::Mount { columns, .. } => 2 + i16::from(columns) * 3,
            ContainerKind::CraftingTable => 1 + i16::from(TABLE_CRAFT_SLOTS),
        }
    }

    /// Player inventory slots the menu lists after its own (the lectern menu has none).
    fn player_slots(&self) -> usize {
        if self.kind == ContainerKind::Lectern { 0 } else { 36 }
    }

    fn menu_to_slot(&self, wire_slot: i16) -> Option<Slot> {
        if wire_slot < 0 {
            return None;
        }
        let top = self.top_slots();
        if wire_slot < top {
            match self.kind {
                ContainerKind::Generic { .. }
                | ContainerKind::Furnace(_)
                | ContainerKind::Hopper
                | ContainerKind::BrewingStand
                | ContainerKind::Dropper
                | ContainerKind::Dispenser
                | ContainerKind::Crafter
                | ContainerKind::Enchanting
                | ContainerKind::Anvil
                | ContainerKind::Grindstone
                | ContainerKind::Merchant
                | ContainerKind::Stonecutter
                | ContainerKind::Loom
                | ContainerKind::Cartography
                | ContainerKind::Smithing
                | ContainerKind::Lectern
                | ContainerKind::Beacon
                | ContainerKind::Mount { .. }
                | ContainerKind::ShulkerBox { .. } => Some(Slot::Container(wire_slot as u8)),
                ContainerKind::CraftingTable => {
                    if wire_slot == 0 {
                        Some(Slot::CraftResult)
                    } else {
                        Some(Slot::Craft((wire_slot - 1) as u8))
                    }
                }
            }
        } else if self.player_slots() == 0 {
            None
        } else {
            let offset = wire_slot - top;
            if offset < 27 {
                Some(Slot::Inventory((9 + offset) as u8))
            } else if offset < 36 {
                Some(Slot::Inventory((offset - 27) as u8))
            } else {
                None
            }
        }
    }

    fn slot_to_menu(&self, slot: Slot) -> Option<i16> {
        let top = self.top_slots();
        match (self.kind, slot) {
            (ContainerKind::Generic { rows }, Slot::Container(i)) if i < rows * 9 => {
                Some(i16::from(i))
            }
            (ContainerKind::Furnace(_), Slot::Container(i)) if i < 3 => Some(i16::from(i)),
            (ContainerKind::Enchanting, Slot::Container(i)) if i < 2 => Some(i16::from(i)),
            (
                ContainerKind::Anvil
                | ContainerKind::Grindstone
                | ContainerKind::Merchant
                | ContainerKind::Stonecutter
                | ContainerKind::Loom
                | ContainerKind::Cartography
                | ContainerKind::Smithing,
                Slot::Container(i),
            ) if i16::from(i) < top => Some(i16::from(i)),
            (ContainerKind::ShulkerBox { .. }, Slot::Container(i)) if i < 27 => Some(i16::from(i)),
            (ContainerKind::Hopper, Slot::Container(i)) if i < 5 => Some(i16::from(i)),
            (
                ContainerKind::Dropper | ContainerKind::Dispenser | ContainerKind::Crafter,
                Slot::Container(i),
            ) if i < 9 => Some(i16::from(i)),
            // The crafter's result display is the last slot of its menu, after the inventory.
            (ContainerKind::Crafter, Slot::Container(9)) => Some(top + 36),
            (ContainerKind::CraftingTable, Slot::CraftResult) => Some(0),
            (ContainerKind::CraftingTable, Slot::Craft(i)) if i < TABLE_CRAFT_SLOTS => {
                Some(1 + i16::from(i))
            }
            (ContainerKind::Lectern, Slot::Inventory(_)) => None,
            (_, Slot::Inventory(i)) if (9..36).contains(&i) => Some(top + i16::from(i - 9)),
            (_, Slot::Inventory(i)) if i < HOTBAR_SLOTS => Some(top + 27 + i16::from(i)),
            _ => None,
        }
    }
}

struct DragState {
    /// Wire slot numbers of `slots`, for the single-slot case.
    wire: Vec<i16>,
    /// 0 = left (split evenly), 1 = right (one each), 2 = middle (creative clone).
    mode: u8,
    slots: Vec<Slot>,
}

/// Wire update emitted when the core changes a single slot.
pub(crate) enum SlotPacket {
    PlayerInventory(SetPlayerInventory),
    Cursor(SetCursorItem),
    ContainerSlot(ContainerSetSlot),
}

/// Mirrors the player's inventory, cursor, crafting grid, and currently open container window
/// so that Java's click-based protocol can be translated into core's slot actions and kept in
/// sync.
pub(crate) struct InventoryMirror {
    inventory: [Option<ItemStack>; INVENTORY_SLOTS as usize],
    cursor: Option<ItemStack>,
    craft: [Option<ItemStack>; TABLE_CRAFT_SLOTS as usize],
    craft_result: Option<ItemStack>,
    held_slot: u8,
    open: Option<OpenWindow>,
    next_container_id: i32,
    state_id: i32,
    drag: Option<DragState>,
    bundle_selection: [Option<u8>; MAIN_INVENTORY_SLOTS as usize],
}

impl Default for InventoryMirror {
    fn default() -> Self {
        Self {
            inventory: std::array::from_fn(|_| None),
            cursor: None,
            craft: std::array::from_fn(|_| None),
            craft_result: None,
            held_slot: 0,
            open: None,
            next_container_id: 1,
            state_id: 1,
            drag: None,
            bundle_selection: [None; MAIN_INVENTORY_SLOTS as usize],
        }
    }
}

impl InventoryMirror {
    pub fn held_slot(&self) -> u8 {
        self.held_slot
    }

    pub fn set_held_slot(&mut self, slot: u8) {
        if slot < HOTBAR_SLOTS {
            self.held_slot = slot;
        }
    }

    fn next_state_id(&mut self) -> i32 {
        self.state_id = self.state_id.wrapping_add(1) & 0x7FFF;
        if self.state_id == 0 {
            self.state_id = 1;
        }
        self.state_id
    }

    pub fn get(&self, slot: Slot) -> Option<&ItemStack> {
        match slot {
            Slot::Cursor => self.cursor.as_ref(),
            Slot::Inventory(i) => self.inventory.get(usize::from(i))?.as_ref(),
            Slot::Craft(i) => self.craft.get(usize::from(i))?.as_ref(),
            Slot::CraftResult => self.craft_result.as_ref(),
            Slot::Container(i) => self.open.as_ref()?.items.get(usize::from(i))?.as_ref(),
        }
    }

    fn set_local(&mut self, slot: Slot, item: Option<ItemStack>) {
        match slot {
            Slot::Cursor => self.cursor = item,
            Slot::Inventory(i) => {
                if let Some(s) = self.inventory.get_mut(usize::from(i)) {
                    *s = item;
                }
            }
            Slot::Craft(i) => {
                if let Some(s) = self.craft.get_mut(usize::from(i)) {
                    *s = item;
                }
            }
            Slot::CraftResult => self.craft_result = item,
            Slot::Container(i) => {
                if let Some(open) = &mut self.open
                    && let Some(s) = open.items.get_mut(usize::from(i))
                {
                    *s = item;
                }
            }
        }
    }

    /// Applies a core `ViewUpdate::SetSlot` to the mirror and returns the wire packet to send.
    pub fn on_set_slot(&mut self, slot: Slot, item: Option<ItemStack>) -> Option<SlotPacket> {
        let wire = item.as_ref().map(item_to_wire);
        if let Slot::Inventory(n) = slot
            && n < MAIN_INVENTORY_SLOTS
            && self.get(slot) != item.as_ref()
        {
            self.bundle_selection[usize::from(n)] = None;
        }
        self.set_local(slot, item);
        match slot {
            Slot::Cursor => Some(SlotPacket::Cursor(SetCursorItem { contents: wire })),
            Slot::Inventory(idx) if idx < INVENTORY_SLOTS => {
                if let Some(open) = &self.open
                    && let Some(menu_slot) = open.slot_to_menu(slot)
                {
                    let cid = open.container_id;
                    let state_id = self.next_state_id();
                    return Some(SlotPacket::ContainerSlot(ContainerSetSlot {
                        container_id: cid,
                        state_id,
                        slot: menu_slot,
                        item: wire,
                    }));
                }
                Some(SlotPacket::PlayerInventory(SetPlayerInventory {
                    slot: i32::from(idx),
                    contents: wire,
                }))
            }
            Slot::Craft(_) | Slot::CraftResult | Slot::Container(_) => {
                let (container_id, menu_slot) = match &self.open {
                    Some(open) => (open.container_id, open.slot_to_menu(slot)?),
                    None => (0, slot_to_player_menu(slot)?),
                };
                let state_id = self.next_state_id();
                Some(SlotPacket::ContainerSlot(ContainerSetSlot {
                    container_id,
                    state_id,
                    slot: menu_slot,
                    item: wire,
                }))
            }
            _ => None,
        }
    }

    /// Opens a container window from `ViewUpdate::OpenContainer`.
    pub fn on_open_container(
        &mut self,
        kind: ContainerKind,
        title: &str,
        items: Vec<Option<ItemStack>>,
    ) -> (OpenScreen, ContainerSetContent) {
        let container_id = self.next_container_id;
        self.next_container_id = if self.next_container_id >= 100 {
            1
        } else {
            self.next_container_id + 1
        };
        self.craft = std::array::from_fn(|_| None);
        self.craft_result = None;
        self.drag = None;

        let menu = match kind {
            ContainerKind::Generic { rows } => match rows {
                1 => menu_type::GENERIC_9X1,
                2 => menu_type::GENERIC_9X2,
                3 => menu_type::GENERIC_9X3,
                4 => menu_type::GENERIC_9X4,
                5 => menu_type::GENERIC_9X5,
                _ => menu_type::GENERIC_9X6,
            },
            ContainerKind::CraftingTable => menu_type::CRAFTING,
            ContainerKind::ShulkerBox { .. } => menu_type::SHULKER_BOX,
            ContainerKind::Furnace(FurnaceKind::Furnace) => menu_type::FURNACE,
            ContainerKind::Furnace(FurnaceKind::Smoker) => menu_type::SMOKER,
            ContainerKind::Furnace(FurnaceKind::BlastFurnace) => menu_type::BLAST_FURNACE,
            ContainerKind::Hopper => menu_type::HOPPER,
            ContainerKind::Enchanting => menu_type::ENCHANTMENT,
            ContainerKind::Anvil => menu_type::ANVIL,
            ContainerKind::Grindstone => menu_type::GRINDSTONE,
            ContainerKind::Merchant => menu_type::MERCHANT,
            ContainerKind::Stonecutter => menu_type::STONECUTTER,
            ContainerKind::Loom => menu_type::LOOM,
            ContainerKind::Cartography => menu_type::CARTOGRAPHY_TABLE,
            ContainerKind::Smithing => menu_type::SMITHING,
            ContainerKind::BrewingStand => menu_type::BREWING_STAND,
            ContainerKind::Dropper | ContainerKind::Dispenser => menu_type::GENERIC_3X3,
            ContainerKind::Crafter => menu_type::CRAFTER_3X3,
            ContainerKind::Lectern => menu_type::LECTERN,
            ContainerKind::Beacon => menu_type::BEACON,
            // mount_screen_open carries no menu type.
            ContainerKind::Mount { .. } => 0,
        };
        // The crafter's window also carries its result display.
        let expected_len = kind.container_slots().unwrap_or(0) + usize::from(kind == ContainerKind::Crafter);
        let mut container_items = items;
        container_items.resize(expected_len, None);
        self.bundle_selection.fill(None);
        self.open = Some(OpenWindow {
            container_id,
            kind,
            items: container_items,
            trades: Vec::new(),
        });
        let open_screen = OpenScreen {
            container_id,
            menu_type: menu,
            title: Component::from_legacy(title),
        };
        let content = self.full_content();
        (open_screen, content)
    }

    /// The mount_screen_open packet that replaces open_screen for a mount window.
    pub fn mount_screen_open(&self) -> Option<MountScreenOpen> {
        let open = self.open.as_ref()?;
        let ContainerKind::Mount { mob, columns, .. } = open.kind else {
            return None;
        };
        Some(MountScreenOpen {
            container_id: open.container_id,
            inventory_columns: i32::from(columns),
            entity_id: mob,
        })
    }

    pub fn furnace_progress(&self, values: [u32; 4]) -> Option<[ContainerSetData; 4]> {
        let open = self.open.as_ref()?;
        if !matches!(open.kind, ContainerKind::Furnace(_)) {
            return None;
        }
        Some(std::array::from_fn(|property| ContainerSetData {
            container_id: open.container_id,
            property: property as i16,
            value: values[property] as i16,
        }))
    }

    /// Whether window `container_id` is the open container window.
    /// The id of the open menu that has a recipe book (`RecipeBookMenu`): the player's own menu
    /// (id 0), a crafting table or a furnace family block.
    pub fn recipe_menu(&self) -> Option<i32> {
        match &self.open {
            None => Some(0),
            Some(open) => matches!(open.kind, ContainerKind::CraftingTable | ContainerKind::Furnace(_))
                .then_some(open.container_id),
        }
    }

    pub fn is_open(&self, container_id: i32) -> bool {
        self.open
            .as_ref()
            .is_some_and(|open| open.container_id == container_id)
    }

    /// The data slots of an enchanting table menu: costs, seed, enchantment and level hints.
    pub fn enchant_data(
        &self,
        offers: &[composter_core::session::EnchantOption; 3],
        seed: i32,
    ) -> Vec<ContainerSetData> {
        let Some(open) = self
            .open
            .as_ref()
            .filter(|open| open.kind == ContainerKind::Enchanting)
        else {
            return Vec::new();
        };
        let mut values = Vec::with_capacity(10);
        values.extend(offers.iter().map(|o| o.cost));
        values.push(seed);
        values.extend(offers.iter().map(|o| o.enchantment));
        values.extend(offers.iter().map(|o| o.level));
        values
            .into_iter()
            .enumerate()
            .map(|(property, value)| ContainerSetData {
                container_id: open.container_id,
                property: property as i16,
                // Data slots travel as shorts.
                value: value as i16,
            })
            .collect()
    }

    /// The `merchant_offers` packet of the open merchant window.
    pub fn merchant_offers(
        &mut self,
        info: &composter_core::session::MerchantInfo,
    ) -> Option<play::clientbound::MerchantOffers> {
        let open = self
            .open
            .as_mut()
            .filter(|open| open.kind == ContainerKind::Merchant)?;
        open.trades = info.offers.clone();
        let cost = |stack: &ItemStack| {
            let wire = item_to_wire(stack);
            play::clientbound::TradeCost {
                item: wire.item,
                count: wire.count,
                potion_contents: wire.potion_contents,
            }
        };
        let offers = info
            .offers
            .iter()
            .map(|o| play::clientbound::WireTradeOffer {
                cost_a: cost(&o.base_cost_a),
                result: Some(item_to_wire(&o.result)),
                cost_b: o.cost_b.as_ref().map(cost),
                out_of_stock: o.uses >= o.max_uses,
                uses: o.uses,
                max_uses: o.max_uses,
                xp: o.xp,
                special_price_diff: o.special_price_diff,
                price_multiplier: o.price_multiplier,
                demand: o.demand,
            })
            .collect();
        Some(play::clientbound::MerchantOffers {
            container_id: open.container_id,
            offers,
            level: info.level,
            xp: info.xp,
            show_progress: info.show_progress,
            can_restock: info.can_restock,
        })
    }

    /// The cost data slot of an anvil menu.
    pub fn anvil_cost(&self, cost: i32) -> Option<ContainerSetData> {
        let open = self
            .open
            .as_ref()
            .filter(|open| open.kind == ContainerKind::Anvil)?;
        Some(ContainerSetData {
            container_id: open.container_id,
            property: 0,
            value: cost as i16,
        })
    }

    /// Data slot 0 of a stonecutter, loom or smithing table menu (selected index, or the
    /// smithing "recipe error" flag).
    pub fn station_data(&self, value: i32) -> Option<ContainerSetData> {
        let open = self.open.as_ref().filter(|open| {
            matches!(
                open.kind,
                ContainerKind::Stonecutter
                    | ContainerKind::Loom
                    | ContainerKind::Smithing
                    | ContainerKind::Lectern
            )
        })?;
        Some(ContainerSetData {
            container_id: open.container_id,
            property: 0,
            value: value as i16,
        })
    }

    /// Data slot `index` of the open beacon window (levels, primary, secondary effect).
    pub fn menu_data(&self, index: u8, value: i32) -> Option<ContainerSetData> {
        let open = self
            .open
            .as_ref()
            .filter(|open| matches!(open.kind, ContainerKind::Beacon | ContainerKind::Crafter))?;
        Some(ContainerSetData {
            container_id: open.container_id,
            property: i16::from(index),
            value: value as i16,
        })
    }

    /// The two data slots of a brewing stand window: brew time and fuel.
    pub fn brewing_progress(&self, brew_time: u32, fuel: u32) -> Option<[ContainerSetData; 2]> {
        let open = self.open.as_ref()?;
        if !matches!(open.kind, ContainerKind::BrewingStand) {
            return None;
        }
        let values = [brew_time, fuel];
        Some(std::array::from_fn(|property| ContainerSetData {
            container_id: open.container_id,
            property: property as i16,
            value: values[property].min(i16::MAX as u32) as i16,
        }))
    }

    /// Closes the open container on server request (`ViewUpdate::CloseContainer`).
    pub fn on_server_close(&mut self) -> Option<ContainerClose> {
        self.drag = None;
        self.bundle_selection.fill(None);
        let open = self.open.take()?;
        Some(ContainerClose {
            container_id: open.container_id,
        })
    }

    /// Handles a client-sent `ContainerClose` packet.
    pub fn on_client_close(&mut self, container_id: i32) {
        self.bundle_selection.fill(None);
        self.drag = None;
        if let Some(open) = &self.open
            && open.container_id == container_id
        {
            self.open = None;
        }
    }

    /// Builds a `ContainerSetContent` snapshot of the currently active window (open container
    /// or player inventory `0`) to correct any client-side prediction drift.
    pub fn full_content(&mut self) -> ContainerSetContent {
        let state_id = self.next_state_id();
        let carried_item = self.cursor.as_ref().map(item_to_wire);
        if let Some(open) = &self.open {
            let mut items = Vec::with_capacity(open.top_slots() as usize + open.player_slots());
            match open.kind {
                ContainerKind::Generic { .. }
                | ContainerKind::Furnace(_)
                | ContainerKind::Hopper
                | ContainerKind::BrewingStand
                | ContainerKind::Dropper
                | ContainerKind::Dispenser
                | ContainerKind::Crafter
                | ContainerKind::Enchanting
                | ContainerKind::Anvil
                | ContainerKind::Grindstone
                | ContainerKind::Merchant
                | ContainerKind::Stonecutter
                | ContainerKind::Loom
                | ContainerKind::Cartography
                | ContainerKind::Smithing
                | ContainerKind::Lectern
                | ContainerKind::Beacon
                | ContainerKind::Mount { .. }
                | ContainerKind::ShulkerBox { .. } => {
                    for s in open.items.iter().take(open.top_slots() as usize) {
                        items.push(s.as_ref().map(item_to_wire));
                    }
                }
                ContainerKind::CraftingTable => {
                    items.push(self.craft_result.as_ref().map(item_to_wire));
                    for s in &self.craft {
                        items.push(s.as_ref().map(item_to_wire));
                    }
                }
            }
            if open.player_slots() > 0 {
                for s in &self.inventory[9..36] {
                    items.push(s.as_ref().map(item_to_wire));
                }
                for s in &self.inventory[0..9] {
                    items.push(s.as_ref().map(item_to_wire));
                }
            }
            if open.kind == ContainerKind::Crafter {
                items.push(open.items.get(9).and_then(|s| s.as_ref()).map(item_to_wire));
            }
            ContainerSetContent {
                container_id: open.container_id,
                state_id,
                items,
                carried_item,
            }
        } else {
            let mut items = Vec::with_capacity(46);
            items.push(self.craft_result.as_ref().map(item_to_wire));
            for s in &self.craft[..usize::from(PLAYER_CRAFT_SLOTS)] {
                items.push(s.as_ref().map(item_to_wire));
            }
            for idx in [HEAD_SLOT, CHEST_SLOT, LEGS_SLOT, FEET_SLOT] {
                items.push(self.inventory[usize::from(idx)].as_ref().map(item_to_wire));
            }
            for s in &self.inventory[9..36] {
                items.push(s.as_ref().map(item_to_wire));
            }
            for s in &self.inventory[0..9] {
                items.push(s.as_ref().map(item_to_wire));
            }
            items.push(
                self.inventory[usize::from(OFFHAND_SLOT)]
                    .as_ref()
                    .map(item_to_wire),
            );
            ContainerSetContent {
                container_id: 0,
                state_id,
                items,
                carried_item,
            }
        }
    }

    fn resolve_slot(&self, container_id: i32, wire_slot: i16) -> Option<Slot> {
        if let Some(open) = &self.open {
            if open.container_id == container_id {
                return open.menu_to_slot(wire_slot);
            }
            return None;
        }
        if container_id == 0 {
            player_menu_to_slot(wire_slot)
        } else {
            None
        }
    }

    /// Translates a client `ContainerClick` into zero or more core [`ClientAction`]s.
    pub fn on_container_click(
        &mut self,
        click: &ContainerClick,
        game_mode: GameMode,
    ) -> Vec<ClientAction> {
        let mut out = Vec::new();
        // Quick-craft (drag) spans multiple packets; clear drag on any other mode.
        if click.mode != container_input::QUICK_CRAFT {
            self.drag = None;
        }

        match click.mode {
            container_input::PICKUP => {
                if click.slot_num == -999 {
                    if let Some(cur) = &self.cursor {
                        let count = if click.button_num == 0 { cur.count } else { 1 };
                        out.push(ClientAction::DropItems {
                            from: Slot::Cursor,
                            count,
                        });
                    }
                    return out;
                }
                let Some(slot) = self.resolve_slot(click.container_id, click.slot_num) else {
                    return out;
                };
                if slot == Slot::CraftResult {
                    out.push(ClientAction::Craft {
                        times: 1,
                        to: Some(Slot::Cursor),
                    });
                    return out;
                }
                let cur = self.cursor.clone();
                let target = self.get(slot).cloned();
                if self.bundle_click(slot, click.button_num, cur.as_ref(), target.as_ref(), &mut out) {
                    return out;
                }
                if slot == Slot::Container(2)
                    && self
                        .open
                        .as_ref()
                        .is_some_and(|open| matches!(open.kind, ContainerKind::Furnace(_)))
                    && let (Some(carried), Some(result)) = (&cur, &target)
                {
                    let room = max_stack_size(result.item).saturating_sub(carried.count);
                    if matches!(click.button_num, 0 | 1) && carried.stacks_with(result) && room > 0
                    {
                        out.push(ClientAction::MoveItems {
                            from: slot,
                            to: Slot::Cursor,
                            count: result.count.min(room),
                        });
                    }
                    return out;
                }
                // A trade result joins a cursor of the same item when all of it fits
                // (`Slot.tryRemove`: a slot that takes nothing back cannot be taken in part).
                if slot == Slot::Container(2)
                    && self.open.as_ref().is_some_and(|open| open.kind == ContainerKind::Merchant)
                    && let (Some(carried), Some(result)) = (&cur, &target)
                {
                    let room = max_stack_size(result.item).saturating_sub(carried.count);
                    if matches!(click.button_num, 0 | 1) && carried.stacks_with(result) && room >= result.count {
                        out.push(ClientAction::MoveItems {
                            from: slot,
                            to: Slot::Cursor,
                            count: result.count,
                        });
                    }
                    return out;
                }
                if let Slot::Container(n) = slot
                    && self
                        .open
                        .as_ref()
                        .is_some_and(|open| open.kind.result_slot() == Some(n))
                {
                    // A result is taken whole, and only onto an empty cursor.
                    if cur.is_none()
                        && let Some(result) = target
                    {
                        out.push(ClientAction::MoveItems {
                            from: slot,
                            to: Slot::Cursor,
                            count: result.count,
                        });
                    }
                    return out;
                }
                match click.button_num {
                    0 => match (cur, target) {
                        (Some(c), Some(t)) => {
                            let max_stack = self.slot_cap(slot, t.item);
                            if c.stacks_with(&t) {
                                // Same item: only what fits moves; a full slot changes nothing.
                                if t.count < max_stack {
                                    out.push(ClientAction::MoveItems {
                                        from: Slot::Cursor,
                                        to: slot,
                                        count: c.count.min(max_stack - t.count),
                                    });
                                }
                            } else if c.count <= self.slot_cap(slot, c.item) {
                                out.push(ClientAction::SwapItems {
                                    a: Slot::Cursor,
                                    b: slot,
                                });
                            }
                        }
                        (Some(c), None) => out.push(ClientAction::MoveItems {
                            from: Slot::Cursor,
                            to: slot,
                            // A slot may hold fewer than the stack (an enchanting item, a bottle).
                            count: c.count.min(self.slot_cap(slot, c.item)),
                        }),
                        (None, Some(t)) => out.push(ClientAction::MoveItems {
                            from: slot,
                            to: Slot::Cursor,
                            count: t.count,
                        }),
                        (None, None) => {}
                    },
                    1 => match (cur, target) {
                        (Some(c), Some(t)) => {
                            let max_stack = self.slot_cap(slot, t.item);
                            if c.stacks_with(&t) {
                                if t.count < max_stack {
                                    out.push(ClientAction::MoveItems {
                                        from: Slot::Cursor,
                                        to: slot,
                                        count: 1,
                                    });
                                }
                            } else if c.count <= self.slot_cap(slot, c.item) {
                                out.push(ClientAction::SwapItems {
                                    a: Slot::Cursor,
                                    b: slot,
                                });
                            }
                        }
                        (Some(_), None) => out.push(ClientAction::MoveItems {
                            from: Slot::Cursor,
                            to: slot,
                            count: 1,
                        }),
                        (None, Some(t)) => out.push(ClientAction::MoveItems {
                            from: slot,
                            to: Slot::Cursor,
                            count: t.count.div_ceil(2),
                        }),
                        (None, None) => {}
                    },
                    _ => {}
                }
            }
            container_input::QUICK_MOVE => {
                if click.slot_num == -999 && matches!(click.button_num, 0 | 1) {
                    // `doClick` drops the cursor for an outside click of either kind.
                    if let Some(cur) = &self.cursor {
                        let count = if click.button_num == 0 { cur.count } else { 1 };
                        out.push(ClientAction::DropItems {
                            from: Slot::Cursor,
                            count,
                        });
                    }
                    return out;
                }
                let Some(slot) = self.resolve_slot(click.container_id, click.slot_num) else {
                    return out;
                };
                if slot == Slot::CraftResult {
                    self.shift_craft(&mut out);
                    return out;
                }
                if crate::quick_move::supports(self.open.as_ref().map(|o| o.kind)) {
                    let (kind, top, mut cells) = self.menu_cells();
                    let trades = self.open.as_ref().map_or(&[][..], |open| &open.trades[..]);
                    if let Some(from) = cells.iter().position(|c| c.slot == Some(slot)) {
                        let moves = crate::quick_move::quick_move(kind, top, &mut cells, from, trades);
                        return self.whole_result_takes(slot, moves);
                    }
                    return out;
                }
                let Some(src) = self.get(slot).cloned() else {
                    return out;
                };
                let max_stack = max_stack_size(src.item);
                let candidates = self.quick_move_targets(slot);
                let mut remaining = src.count;
                // First pass: top up existing matching stacks.
                for &dest in &candidates {
                    if remaining == 0 {
                        break;
                    }
                    if let Some(existing) = self.get(dest)
                        && src.stacks_with(existing)
                        && existing.count < max_stack
                    {
                        let take = remaining.min(max_stack - existing.count);
                        out.push(ClientAction::MoveItems {
                            from: slot,
                            to: dest,
                            count: take,
                        });
                        remaining -= take;
                    }
                }
                // Second pass: empty slots.
                for &dest in &candidates {
                    if remaining == 0 {
                        break;
                    }
                    if self.get(dest).is_none() {
                        out.push(ClientAction::MoveItems {
                            from: slot,
                            to: dest,
                            count: remaining,
                        });
                        remaining = 0;
                    }
                }
            }
            container_input::SWAP => {
                let Some(slot) = self.resolve_slot(click.container_id, click.slot_num) else {
                    return out;
                };
                let other = match click.button_num {
                    0..=8 => Slot::Inventory(click.button_num as u8),
                    40 => Slot::Inventory(OFFHAND_SLOT),
                    _ => return out,
                };
                if slot == Slot::CraftResult {
                    out.push(ClientAction::Craft {
                        times: 1,
                        to: Some(other),
                    });
                } else if slot != other
                    && !self.swap_into_limited_slot(slot, other, &mut out)
                {
                    out.push(ClientAction::SwapItems { a: slot, b: other });
                }
            }
            container_input::CLONE => {
                if game_mode == GameMode::Creative
                    && self.cursor.is_none()
                    && let Some(slot) = self.resolve_slot(click.container_id, click.slot_num).or_else(|| {
                        // The crafter's result display, the last slot of its menu.
                        self.open
                            .as_ref()
                            .filter(|o| {
                                o.kind == ContainerKind::Crafter
                                    && click.container_id == o.container_id
                                    && click.slot_num == 9 + 36
                            })
                            .map(|_| Slot::Container(9))
                    })
                    && let Some(src) = self.get(slot).cloned()
                {
                    out.push(ClientAction::CreativeSetSlot {
                        slot: Slot::Cursor,
                        item: Some(ItemStack {
                            count: max_stack_size(src.item),
                            ..src
                        }),
                    });
                }
            }
            container_input::THROW => {
                let Some(slot) = self.resolve_slot(click.container_id, click.slot_num) else {
                    return out;
                };
                if slot == Slot::CraftResult {
                    // Every throw takes the result (and its ingredients); a ctrl-throw repeats
                    // while the grid still makes the same item.
                    if let Some(res) = self.craft_result.clone() {
                        let times = if click.button_num == 1 {
                            self.craft
                                .iter()
                                .flatten()
                                .map(|s| s.count)
                                .min()
                                .unwrap_or(1)
                        } else {
                            1
                        };
                        let max = u16::from(max_stack_size(res.item));
                        let mut held = 0u16;
                        for n in 0..times {
                            out.push(ClientAction::Craft {
                                times: 1,
                                to: Some(Slot::Cursor),
                            });
                            held += u16::from(res.count);
                            // One drop per full cursor keeps within the per-tick drop budget.
                            if held + u16::from(res.count) > max || n + 1 == times {
                                out.push(ClientAction::DropItems {
                                    from: Slot::Cursor,
                                    count: held as u8,
                                });
                                held = 0;
                            }
                        }
                    }
                } else if let Some(src) = self.get(slot).cloned() {
                    // A trade result leaves whole (`MerchantContainer.removeItem` of its result slot).
                    let whole = click.button_num == 1
                        || (slot == Slot::Container(2)
                            && self.open.as_ref().is_some_and(|open| open.kind == ContainerKind::Merchant));
                    let count = if whole { src.count } else { 1 };
                    let (kind, top, mut cells) = self.menu_cells();
                    let trades = self.open.as_ref().map_or(&[][..], |open| &open.trades[..]);
                    let takes = match cells.iter().position(|c| c.slot == Some(slot)) {
                        Some(idx) if click.button_num == 1 && self.is_result_slot(slot) => {
                            crate::quick_move::repeat_takes(kind, top, &mut cells, idx, trades)
                        }
                        _ => 1,
                    };
                    if takes <= 1 {
                        out.push(ClientAction::DropItems { from: slot, count });
                    } else {
                        let max = u16::from(max_stack_size(src.item));
                        let mut held = 0u16;
                        for n in 0..takes {
                            out.push(ClientAction::MoveItems {
                                from: slot,
                                to: Slot::Cursor,
                                count,
                            });
                            held += u16::from(count);
                            if held + u16::from(count) > max || n + 1 == takes {
                                out.push(ClientAction::DropItems {
                                    from: Slot::Cursor,
                                    count: held as u8,
                                });
                                held = 0;
                            }
                        }
                    }
                }
            }
            container_input::QUICK_CRAFT => {
                let btn = click.button_num as u8;
                let stage = btn & 3;
                let mode = (btn >> 2) & 3;
                // Any stage with an empty cursor ends the drag (`doClick`).
                if self.cursor.is_none() {
                    self.drag = None;
                    return out;
                }
                match stage {
                    0 => {
                        let valid = mode < 2 || (mode == 2 && game_mode == GameMode::Creative);
                        self.drag = valid.then(|| DragState {
                            mode,
                            slots: Vec::new(),
                            wire: Vec::new(),
                        });
                    }
                    1 => {
                        let Some(drag) = self.drag.take() else {
                            return out;
                        };
                        let mut drag = drag;
                        let cursor = self.cursor.clone().unwrap();
                        let (kind, top, cells) = self.menu_cells();
                        if let Some(slot) = self.resolve_slot(click.container_id, click.slot_num)
                            && let Some(idx) = cells.iter().position(|c| c.slot == Some(slot))
                            && !drag.slots.contains(&slot)
                            && crate::quick_move::can_drag_to(
                                kind,
                                top,
                                &cells,
                                idx,
                                &cursor,
                                drag.mode,
                                drag.slots.len(),
                            )
                        {
                            drag.slots.push(slot);
                            drag.wire.push(click.slot_num);
                        }
                        self.drag = Some(drag);
                    }
                    2 => {
                        let Some(drag) = self.drag.take() else {
                            return out;
                        };
                        let cursor = self.cursor.clone().unwrap();
                        if drag.slots.len() == 1 {
                            // One slot: the drag is a plain click with the drag type as button.
                            let again = ContainerClick {
                                container_id: click.container_id,
                                state_id: click.state_id,
                                slot_num: drag.wire[0],
                                button_num: drag.mode as i8,
                                mode: container_input::PICKUP,
                                changed_slots: Vec::new(),
                                carried_item: None,
                            };
                            return self.on_container_click(&again, game_mode);
                        }
                        let (kind, top, cells) = self.menu_cells();
                        let idxs: Vec<usize> = drag
                            .slots
                            .iter()
                            .filter_map(|s| cells.iter().position(|c| c.slot == Some(*s)))
                            .collect();
                        let (places, remaining) =
                            crate::quick_move::drag_plan(kind, top, &cells, &idxs, drag.mode, &cursor);
                        // One action: the core fires the drag event (not a click per slot).
                        let placements = places
                            .into_iter()
                            .filter_map(|(idx, new_count, _)| {
                                let slot = cells[idx].slot?;
                                Some((slot, ItemStack { count: new_count, ..cursor.clone() }))
                            })
                            .collect();
                        out.push(ClientAction::DragItems {
                            mode: drag.mode,
                            placements,
                            cursor: (remaining > 0).then(|| ItemStack {
                                count: remaining.min(255) as u8,
                                ..cursor.clone()
                            }),
                        });
                    }
                    _ => self.drag = None,
                }
            }
            container_input::PICKUP_ALL => {
                let Some(cur) = self.cursor.clone() else {
                    return out;
                };
                // `MerchantMenu.canTakeItemForPickAll` is false: a double click gathers nothing.
                if self.open.as_ref().is_some_and(|open| open.kind == ContainerKind::Merchant) {
                    return out;
                }
                // Only when the clicked slot is empty or cannot be picked up from.
                if click.slot_num < 0 {
                    return out;
                }
                let clicked = self.resolve_slot(click.container_id, click.slot_num);
                if clicked.is_some_and(|slot| self.get(slot).is_some()) {
                    return out;
                }
                let max_stack = max_stack_size(cur.item);
                let mut need = max_stack.saturating_sub(cur.count);
                let mut slots = self.all_window_slots();
                if click.button_num != 0 {
                    slots.reverse();
                }
                // Two passes: stacks that are not full first, then the full ones.
                for pass in 0..2 {
                    for &slot in &slots {
                        if need == 0 {
                            break;
                        }
                        if self.is_result_slot(slot) {
                            continue;
                        }
                        if let Some(s) = self.get(slot)
                            && cur.stacks_with(s)
                            && (pass != 0 || s.count != max_stack_size(s.item))
                        {
                            let already: u8 = out
                                .iter()
                                .map(|a| match a {
                                    ClientAction::MoveItems { from, count, .. } if *from == slot => {
                                        *count
                                    }
                                    _ => 0,
                                })
                                .sum();
                            let take = need.min(s.count.saturating_sub(already));
                            if take > 0 {
                                out.push(ClientAction::MoveItems {
                                    from: slot,
                                    to: Slot::Cursor,
                                    count: take,
                                });
                                need -= take;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        out
    }

    /// The core takes a station result whole or not at all, while `moveItemStackTo` may spread it
    /// over several slots: such a take goes through the empty cursor instead.
    fn whole_result_takes(&self, result: Slot, moves: Vec<ClientAction>) -> Vec<ClientAction> {
        let Slot::Container(n) = result else {
            return moves;
        };
        let Some(open) = self.open.as_ref() else {
            return moves;
        };
        let is_station_result = open.kind.result_slot() == Some(n) && !matches!(open.kind, ContainerKind::Furnace(_));
        let Some(total) = self.get(result).map(|s| s.count).filter(|_| is_station_result) else {
            return moves;
        };
        // With an item on the cursor the result is parked in a slot that was empty instead.
        let via_cursor = self.cursor.is_none();
        let mut used: Vec<Slot> = Vec::new();
        let mut out = Vec::with_capacity(moves.len() + 2);
        let mut group: Vec<(Slot, u8)> = Vec::new();
        let mut sum = 0u16;
        for action in moves {
            match action {
                ClientAction::MoveItems { from, to, count } if from == result => {
                    group.push((to, count));
                    sum += u16::from(count);
                    if sum >= u16::from(total) {
                        let parking = group
                            .iter()
                            .map(|&(to, _)| to)
                            .find(|to| !used.contains(to) && self.get(*to).is_none());
                        if let [(to, count)] = group[..] {
                            out.push(ClientAction::MoveItems { from: result, to, count });
                        } else if !via_cursor {
                            if let Some(park) = parking {
                                out.push(ClientAction::MoveItems {
                                    from: result,
                                    to: park,
                                    count: total,
                                });
                                for &(to, count) in group.iter().filter(|(to, _)| *to != park) {
                                    out.push(ClientAction::MoveItems { from: park, to, count });
                                }
                            } else {
                                out.extend(group.iter().map(|&(to, count)| ClientAction::MoveItems {
                                    from: result,
                                    to,
                                    count,
                                }));
                            }
                        } else {
                            out.push(ClientAction::MoveItems {
                                from: result,
                                to: Slot::Cursor,
                                count: total,
                            });
                            for &(to, count) in &group {
                                out.push(ClientAction::MoveItems {
                                    from: Slot::Cursor,
                                    to,
                                    count,
                                });
                            }
                        }
                        used.extend(group.iter().map(|&(to, _)| to));
                        group.clear();
                        sum = 0;
                    }
                }
                other => out.push(other),
            }
        }
        out.extend(group.into_iter().map(|(to, count)| ClientAction::MoveItems { from: result, to, count }));
        out
    }

    /// The slots of the current menu in wire order with their contents.
    fn menu_cells(&self) -> (Option<ContainerKind>, usize, Vec<crate::quick_move::Cell>) {
        type Wire<'a> = Box<dyn Fn(i16) -> Option<Slot> + 'a>;
        let (kind, top, total, wire): (_, usize, usize, Wire) =
            match &self.open {
                Some(open) => {
                    let top = open.top_slots() as usize;
                    (Some(open.kind), top, top + open.player_slots(), Box::new(|n| open.menu_to_slot(n)))
                }
                None => (None, 9, 46, Box::new(player_menu_to_slot)),
            };
        let cells = (0..total)
            .map(|n| {
                let slot = wire(n as i16);
                crate::quick_move::Cell {
                    item: slot.and_then(|s| self.get(s).cloned()),
                    slot,
                }
            })
            .collect();
        (kind, top, cells)
    }

    /// Shift-click on the crafting result: `moveItemStackTo(result, 9, 45, true)` once per
    /// craft, the hotbar from its last slot back, then the main rows from their last slot back,
    /// stacks before empty slots, while the grid still makes the item.
    /// The most items slot of the open menu holds of item.
    fn slot_cap(&self, slot: Slot, item: u32) -> u8 {
        let (kind, top, cells) = self.menu_cells();
        match cells.iter().position(|c| c.slot == Some(slot)) {
            Some(idx) => crate::quick_move::slot_limit(kind, top, idx, item),
            None => max_stack_size(item),
        }
    }

    fn shift_craft(&self, out: &mut Vec<ClientAction>) {
        let Some(res) = self.craft_result.clone() else {
            return;
        };
        let crafts = self.craft.iter().flatten().map(|s| s.count).min().unwrap_or(0);
        let max = max_stack_size(res.item);
        let mut inv: Vec<Option<ItemStack>> = self.inventory.to_vec();
        let order: Vec<u8> = (0..9).rev().chain((9..36).rev()).collect();
        for _ in 0..crafts {
            let merge = order.iter().find(|&&n| {
                inv.get(usize::from(n))
                    .and_then(|c| c.as_ref())
                    .is_some_and(|c| c.stacks_with(&res) && u16::from(c.count) + u16::from(res.count) <= u16::from(max))
            });
            let free = order.iter().find(|&&n| inv.get(usize::from(n)).is_some_and(Option::is_none));
            let Some(&dest) = merge.or(free) else {
                break;
            };
            match &mut inv[usize::from(dest)] {
                Some(c) => c.count += res.count,
                cell => *cell = Some(res.clone()),
            }
            out.push(ClientAction::Craft {
                times: 1,
                to: Some(Slot::Inventory(dest)),
            });
        }
    }

    /// SWAP into a slot that takes fewer items than the hotbar stack holds (armor, a bottle,
    /// the enchanting item, ...): the slot gets what fits, the rest stays, and a stack that was
    /// in the slot goes to the inventory (`Inventory.add`) or is dropped. Returns false when the
    /// plain swap applies.
    fn swap_into_limited_slot(&self, slot: Slot, other: Slot, out: &mut Vec<ClientAction>) -> bool {
        let (kind, top, cells) = self.menu_cells();
        let Some(idx) = cells.iter().position(|c| c.slot == Some(slot)) else {
            return false;
        };
        let (Some(src), target) = (self.get(other), self.get(slot)) else {
            return false;
        };
        let limit = crate::quick_move::slot_limit(kind, top, idx, src.item);
        if src.count <= limit {
            return false;
        }
        if !crate::quick_move::slot_accepts(kind, top, idx, src) {
            // `target.mayPlace(source)` is false: nothing happens.
            return true;
        }
        if let Some(old) = target {
            // `Inventory.add` after the split: the source slot already holds the rest.
            let left_in_other = src.count - limit;
            let room = |n: u8| -> Option<(bool, bool)> {
                let s = Slot::Inventory(n);
                let cell = if s == other {
                    Some((src.item, src.stacks_with(old), left_in_other))
                } else {
                    self.get(s).map(|c| (c.item, c.stacks_with(old), c.count))
                };
                cell.map(|(item, same, count)| (same && count < max_stack_size(item), false))
            };
            let order: Vec<u8> = (0..36).collect();
            let merge = order.iter().copied().find(|&n| room(n) == Some((true, false)));
            let free = order
                .iter()
                .copied()
                .find(|&n| Slot::Inventory(n) != other && self.get(Slot::Inventory(n)).is_none());
            match merge.or(free) {
                Some(n) if Slot::Inventory(n) == other => {
                    // The old stack ends up where the rest stayed: only the difference moves.
                    if limit > old.count {
                        out.push(ClientAction::MoveItems {
                            from: other,
                            to: slot,
                            count: limit - old.count,
                        });
                    }
                    return true;
                }
                Some(n) => out.push(ClientAction::MoveItems {
                    from: slot,
                    to: Slot::Inventory(n),
                    count: old.count,
                }),
                None => out.push(ClientAction::DropItems {
                    from: slot,
                    count: old.count,
                }),
            }
        }
        out.push(ClientAction::MoveItems {
            from: other,
            to: slot,
            count: limit,
        });
        true
    }

    /// Result slots never take part in "collect all" (`canTakeItemForPickAll`) and are taken whole.
    fn is_result_slot(&self, slot: Slot) -> bool {
        match (&self.open, slot) {
            (_, Slot::CraftResult) => true,
            (Some(open), Slot::Container(n)) => open.kind.result_slot() == Some(n),
            _ => false,
        }
    }

    fn all_window_slots(&self) -> Vec<Slot> {
        let mut slots = Vec::new();
        if let Some(open) = &self.open {
            match open.kind {
                ContainerKind::Generic { rows } => {
                    for i in 0..rows * 9 {
                        slots.push(Slot::Container(i));
                    }
                }
                ContainerKind::CraftingTable => {
                    for i in 0..TABLE_CRAFT_SLOTS {
                        slots.push(Slot::Craft(i));
                    }
                }
                ContainerKind::Mount { columns, .. } => {
                    slots.extend((0..2 + columns * 3).map(Slot::Container));
                }
                ContainerKind::Furnace(_) => slots.extend((0..3).map(Slot::Container)),
                // Result slots never take part in "collect all" (`canTakeItemForPickAll`).
                ContainerKind::Enchanting => slots.extend((0..2).map(Slot::Container)),
                ContainerKind::Anvil | ContainerKind::Grindstone | ContainerKind::Merchant => {
                    slots.extend((0..2).map(Slot::Container));
                }
                ContainerKind::Stonecutter | ContainerKind::Lectern | ContainerKind::Beacon => {
                    slots.push(Slot::Container(0));
                }
                ContainerKind::Loom | ContainerKind::Smithing => {
                    slots.extend((0..3).map(Slot::Container));
                }
                ContainerKind::Cartography => slots.extend((0..2).map(Slot::Container)),
                ContainerKind::ShulkerBox { .. } => slots.extend((0..27).map(Slot::Container)),
                ContainerKind::Hopper | ContainerKind::BrewingStand => {
                    slots.extend((0..5).map(Slot::Container));
                }
                ContainerKind::Dropper | ContainerKind::Dispenser | ContainerKind::Crafter => {
                    slots.extend((0..9).map(Slot::Container));
                }
            }
        } else {
            for i in 0..PLAYER_CRAFT_SLOTS {
                slots.push(Slot::Craft(i));
            }
        }
        for i in 9..MAIN_INVENTORY_SLOTS {
            slots.push(Slot::Inventory(i));
        }
        for i in 0..HOTBAR_SLOTS {
            slots.push(Slot::Inventory(i));
        }
        if self.open.is_none() {
            slots.push(Slot::Inventory(OFFHAND_SLOT));
        }
        slots
    }

    fn quick_move_targets(&self, from: Slot) -> Vec<Slot> {
        if let Some(open) = &self.open {
            match (open.kind, from) {
                (ContainerKind::Generic { .. }, Slot::Container(_))
                | (ContainerKind::ShulkerBox { .. }, Slot::Container(_))
                | (ContainerKind::Furnace(_), Slot::Container(_))
                | (
                    ContainerKind::Enchanting
                    | ContainerKind::Anvil
                    | ContainerKind::Grindstone
                    | ContainerKind::Merchant
                    | ContainerKind::Stonecutter
                    | ContainerKind::Loom
                    | ContainerKind::Cartography
                    | ContainerKind::Smithing,
                    Slot::Container(_),
                )
                | (ContainerKind::Hopper, Slot::Container(_))
                | (
                    ContainerKind::Dropper | ContainerKind::Dispenser | ContainerKind::Crafter,
                    Slot::Container(_),
                )
                | (ContainerKind::CraftingTable, Slot::Craft(_)) => {
                    // Move into player inventory: hotbar (reverse, like vanilla) then storage.
                    let mut v: Vec<Slot> = (0..HOTBAR_SLOTS).rev().map(Slot::Inventory).collect();
                    v.extend((9..MAIN_INVENTORY_SLOTS).rev().map(Slot::Inventory));
                    v
                }
                (ContainerKind::Generic { rows }, Slot::Inventory(_)) => {
                    (0..rows * 9).map(Slot::Container).collect()
                }
                (
                    ContainerKind::Hopper
                    | ContainerKind::Dropper
                    | ContainerKind::Dispenser
                    | ContainerKind::Crafter,
                    Slot::Inventory(_),
                ) => (0..open.kind.container_slots().unwrap_or(0) as u8)
                    .map(Slot::Container)
                    .collect(),
                (ContainerKind::ShulkerBox { .. }, Slot::Inventory(i)) => {
                    if self.inventory[usize::from(i)]
                        .as_ref()
                        .is_some_and(|stack| composter_data::items::is_shulker_box(stack.item))
                    {
                        Vec::new()
                    } else {
                        (0..27).map(Slot::Container).collect()
                    }
                }
                (ContainerKind::Furnace(kind), Slot::Inventory(i)) => {
                    if let Some(item) = &self.inventory[usize::from(i)] {
                        if composter_data::recipes::find_cooking(kind.recipe_kind(), item.item).is_some()
                        {
                            return vec![Slot::Container(0)];
                        }
                        if composter_data::items::fuel_ticks(item.item) > 0 {
                            return vec![Slot::Container(1)];
                        }
                    }
                    Self::opposite_inventory(i)
                }
                (ContainerKind::CraftingTable, Slot::Inventory(i)) => Self::opposite_inventory(i),
                (ContainerKind::Enchanting, Slot::Inventory(i)) => {
                    match self.inventory[usize::from(i)].as_ref() {
                        Some(item)
                            if Some(item.item) == composter_data::items::id("minecraft:lapis_lazuli") =>
                        {
                            vec![Slot::Container(1)]
                        }
                        Some(_) if self.open_item_slot_empty(0) => vec![Slot::Container(0)],
                        _ => Vec::new(),
                    }
                }
                (
                    ContainerKind::Anvil
                    | ContainerKind::Grindstone
                    | ContainerKind::Merchant
                    | ContainerKind::Stonecutter
                    | ContainerKind::Loom
                    | ContainerKind::Cartography
                    | ContainerKind::Smithing,
                    Slot::Inventory(i),
                ) => {
                    // `quickMoveStack`: the input slots that take the item, or the other half
                    // of the inventory.
                    let Some(stack) = self.inventory[usize::from(i)].as_ref() else {
                        return Vec::new();
                    };
                    let inputs = composter_core::station_rules::quick_move_slots(open.kind, stack);
                    if inputs.is_empty() {
                        return Self::opposite_inventory(i);
                    }
                    inputs.into_iter().map(Slot::Container).collect()
                }
                _ => Vec::new(),
            }
        } else {
            match from {
                Slot::Inventory(i) if i < HOTBAR_SLOTS => {
                    (9..MAIN_INVENTORY_SLOTS).map(Slot::Inventory).collect()
                }
                Slot::Inventory(_) | Slot::Craft(_) => {
                    let mut v: Vec<Slot> = (0..HOTBAR_SLOTS).map(Slot::Inventory).collect();
                    if !matches!(from, Slot::Inventory(9..36)) {
                        v.extend((9..MAIN_INVENTORY_SLOTS).map(Slot::Inventory));
                    }
                    v
                }
                _ => Vec::new(),
            }
        }
    }

    /// Whether slot `n` of the open window holds nothing.
    fn open_item_slot_empty(&self, n: usize) -> bool {
        self.open
            .as_ref()
            .is_some_and(|open| open.items.get(n).is_some_and(Option::is_none))
    }

    fn opposite_inventory(slot: u8) -> Vec<Slot> {
        if slot < HOTBAR_SLOTS {
            (9..MAIN_INVENTORY_SLOTS).map(Slot::Inventory).collect()
        } else {
            (0..HOTBAR_SLOTS).map(Slot::Inventory).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_java_protocol::codec::{Encode, WriteExt};

    #[test]
    fn item_roundtrip_with_meta() {
        let stack = ItemStack {
            item: 25,
            count: 3,
            damage: 12,
            meta: Some(Arc::new(ItemMeta {
                custom_name_component: None,
                custom_name: Some("§6Sword".into()),
                lore: vec!["§7Sharp".into()],
                enchantments: vec![Enchantment { id: 9, level: 2 }],
                stored_enchantments: Vec::new(),
                repair_cost: 0,
                unbreakable: true,
                container: None,
                disk_components: None,
            })),
        };
        let wire = item_to_wire(&stack);
        assert_eq!(wire.item, 25);
        assert_eq!(wire.count, 3);
        assert_eq!(wire.damage, 12);
        assert!(wire.unbreakable);
        assert_eq!(wire.custom_name.as_ref().unwrap().plain_text(), "Sword");
        assert_eq!(wire.enchantments, vec![(9, 2)]);

        // Build an UntrustedItemStack with the same components and decode it back.
        let mut dmg = Vec::new();
        dmg.put_varint(12);
        let mut name = Vec::new();
        Component::text("Sword").encode(&mut name).unwrap();
        let mut lore = Vec::new();
        lore.put_varint(1);
        Component::text("Sharp").encode(&mut lore).unwrap();
        let mut ench = Vec::new();
        ench.put_varint(1);
        ench.put_varint(9);
        ench.put_varint(2);
        let untrusted = UntrustedItemStack {
            item: 25,
            count: 3,
            components: vec![
                (data_component::DAMAGE, dmg),
                (data_component::UNBREAKABLE, Vec::new()),
                (data_component::CUSTOM_NAME, name),
                (data_component::LORE, lore),
                (data_component::ENCHANTMENTS, ench),
                (999, vec![1, 2, 3]), // unknown component ignored
            ],
            removed: vec![],
        };
        let decoded = item_from_untrusted(&untrusted).unwrap();
        assert_eq!(decoded.item, 25);
        assert_eq!(decoded.count, 3);
        assert_eq!(decoded.damage, 12);
        let m = decoded.meta.as_ref().unwrap();
        assert_eq!(m.custom_name.as_deref(), Some("Sword"));
        assert_eq!(m.lore, vec!["Sharp"]);
        assert_eq!(m.enchantments, vec![Enchantment { id: 9, level: 2 }]);
        assert!(m.unbreakable);
        assert!(m.disk_components.is_none());
    }

    #[test]
    fn decorative_palette_colors_survive_java_item_serialization() {
        for item in ["minecraft:firework_star", "minecraft:firework_rocket"] {
            let mut stack = ItemStack::new(composter_data::items::id(item).unwrap(), 1);
            assert!(composter_core::item_wire::palette_decoration(&mut stack, Some(0x123456)));
            let wire = item_to_wire(&stack);
            let mut bytes = Vec::new();
            play::ItemStack::encode_optional(Some(&wire), &mut bytes).unwrap();
            let decoded = play::ItemStack::decode_optional(&mut Reader::new(&bytes)).unwrap().unwrap();
            assert_eq!(wire, decoded);
            let decoration = if item.ends_with("_star") {
                *decoded.firework_star.unwrap()
            } else {
                let (ticks, list) = decoded.fireworks.unwrap();
                assert_eq!(ticks, 1);
                list.into_iter().next().unwrap()
            };
            assert_eq!(decoration.colors, vec![0x123456]);
        }
    }

    #[test]
    fn instrument_registry_and_stew_effects_are_not_bedrock_metadata() {
        let mut item = UntrustedItemStack {
            item: composter_data::items::id("minecraft:goat_horn").unwrap() as i32,
            count: 1,
            components: vec![(63, vec![3])], // Java holder 3 = dream, Bedrock variant 7.
            removed: vec![],
        };
        let stack = item_from_untrusted(&item).unwrap();
        assert_eq!(composter_core::item_wire::goat_horn(&stack), Some(7));
        assert_eq!(item_to_wire(&stack).instrument, Some(2));
        for bytes in [vec![0], vec![9], vec![3, 0]] {
            item.components[0].1 = bytes;
            assert!(item_from_untrusted(&item).is_none());
        }
        item.item = composter_data::items::id("minecraft:suspicious_stew").unwrap() as i32;
        item.components = vec![(55, vec![2, 0, 100, 2, 140, 1])];
        let stack = item_from_untrusted(&item).unwrap();
        let wire = item_to_wire(&stack);
        assert_eq!(wire.suspicious_stew_effects, Some(vec![(0, 100), (2, 140)]));
        let mut bytes = Vec::new();
        play::ItemStack::encode_optional(Some(&wire), &mut bytes).unwrap();
        assert_eq!(play::ItemStack::decode_optional(&mut Reader::new(&bytes)).unwrap(), Some(wire));
        item.components[0].1.pop();
        assert!(item_from_untrusted(&item).is_none());
    }

    #[test]
    fn ominous_bottle_creative_level_survives_the_java_round_trip() {
        let mut item = UntrustedItemStack {
            item: composter_data::items::id("minecraft:ominous_bottle").unwrap() as i32,
            count: 1,
            components: vec![(65, vec![4])],
            removed: vec![],
        };
        let core = item_from_untrusted(&item).unwrap();
        assert_eq!(item_to_wire(&core).ominous_bottle_amplifier, Some(4));
        item.components[0].1 = vec![5];
        assert!(item_from_untrusted(&item).is_none());
    }

    #[test]
    fn adventure_permissions_never_come_from_untrusted_creative_components() {
        let wire = UntrustedItemStack {
            item: 1,
            count: 1,
            components: vec![
                (data_component::CAN_PLACE_ON, vec![1, 1, 2, 1, 0, 0, 0, 0]),
                (data_component::CAN_BREAK, vec![1, 1, 2, 1, 0, 0, 0, 0]),
            ],
            removed: Vec::new(),
        };
        let stack = item_from_untrusted(&wire).unwrap();
        assert_eq!(stack, ItemStack::new(1, 1));
    }

    #[test]
    fn disk_components_do_not_change_java_wire_stack() {
        let plain = ItemStack::new(25, 1);
        let mut retained = plain.clone();
        retained.meta = Some(Arc::new(ItemMeta {
            container: None,
            disk_components: Some(
                composter_world::ItemDiskComponents::from_nbt(
                    composter_nbt::Compound::new().with("minecraft:custom_data", "disk only"),
                )
                .unwrap(),
            ),
            ..ItemMeta::default()
        }));
        assert_eq!(item_to_wire(&plain), item_to_wire(&retained));
    }

    #[test]
    fn player_and_chest_click_translation() {
        let mut mirror = InventoryMirror::default();
        let _ = mirror.on_set_slot(Slot::Inventory(0), Some(ItemStack::new(1, 10)));
        // Left-click hotbar 0 (menu slot 36) -> picks up 10 items onto cursor.
        let click = ContainerClick {
            container_id: 0,
            state_id: 1,
            slot_num: 36,
            button_num: 0,
            mode: container_input::PICKUP,
            changed_slots: vec![],
            carried_item: None,
        };
        assert_eq!(
            mirror.on_container_click(&click, GameMode::Survival),
            vec![ClientAction::MoveItems {
                from: Slot::Inventory(0),
                to: Slot::Cursor,
                count: 10,
            }]
        );

        // Open a 3-row chest and shift-click slot 0 of the chest.
        let (screen, content) = mirror.on_open_container(
            ContainerKind::Generic { rows: 3 },
            "Chest",
            vec![Some(ItemStack::new(2, 4))],
        );
        assert_eq!(screen.menu_type, menu_type::GENERIC_9X3);
        assert_eq!(content.items.len(), 27 + 36);
        let shift_click = ContainerClick {
            container_id: screen.container_id,
            state_id: content.state_id,
            slot_num: 0,
            button_num: 0,
            mode: container_input::QUICK_MOVE,
            changed_slots: vec![],
            carried_item: None,
        };
        let actions = mirror.on_container_click(&shift_click, GameMode::Survival);
        assert_eq!(
            actions,
            vec![ClientAction::MoveItems {
                from: Slot::Container(0),
                to: Slot::Inventory(8),
                count: 4,
            }]
        );
    }

    #[test]
    fn hopper_and_dropper_windows_use_their_menus_and_shift_clicks_fill_them() {
        for (kind, menu, size) in [
            (ContainerKind::Hopper, menu_type::HOPPER, 5usize),
            (ContainerKind::Dropper, menu_type::GENERIC_3X3, 9),
            (ContainerKind::Dispenser, menu_type::GENERIC_3X3, 9),
        ] {
            let mut mirror = InventoryMirror::default();
            let (screen, content) = mirror.on_open_container(kind, "x", vec![None; size]);
            assert_eq!(screen.menu_type, menu);
            assert_eq!(content.items.len(), size + 36);
            // The first hotbar slot sits after the 27 inventory slots.
            mirror.inventory[0] = Some(ItemStack::new(2, 3));
            let shift_click = ContainerClick {
                container_id: screen.container_id,
                state_id: content.state_id,
                slot_num: (size + 27) as i16,
                button_num: 0,
                mode: container_input::QUICK_MOVE,
                changed_slots: vec![],
                carried_item: None,
            };
            let actions = mirror.on_container_click(&shift_click, GameMode::Survival);
            assert_eq!(
                actions,
                vec![ClientAction::MoveItems {
                    from: Slot::Inventory(0),
                    to: Slot::Container(0),
                    count: 3,
                }]
            );
        }
    }

    fn player_click(slot_num: i16, button_num: i8, mode: i32) -> ContainerClick {
        ContainerClick {
            container_id: 0,
            state_id: 1,
            slot_num,
            button_num,
            mode,
            changed_slots: vec![],
            carried_item: None,
        }
    }

    #[test]
    fn stack_size_16_items_respect_max_stack() {
        let pearl = composter_data::items::id("minecraft:ender_pearl").expect("ender_pearl id");
        assert_eq!(max_stack_size(pearl), 16);

        let mut mirror = InventoryMirror::default();

        // PICKUP: partial top-up up to 16, and swap when already at 16.
        let _ = mirror.on_set_slot(Slot::Cursor, Some(ItemStack::new(pearl, 10)));
        let _ = mirror.on_set_slot(Slot::Inventory(0), Some(ItemStack::new(pearl, 12)));
        assert_eq!(
            mirror.on_container_click(
                &player_click(36, 0, container_input::PICKUP),
                GameMode::Survival,
            ),
            vec![ClientAction::MoveItems {
                from: Slot::Cursor,
                to: Slot::Inventory(0),
                count: 4,
            }]
        );
        let _ = mirror.on_set_slot(Slot::Inventory(0), Some(ItemStack::new(pearl, 16)));
        assert_eq!(
            mirror.on_container_click(
                &player_click(36, 0, container_input::PICKUP),
                GameMode::Survival,
            ),
            // The same item that no longer fits is left alone, not swapped.
            Vec::<ClientAction>::new()
        );
        assert_eq!(
            mirror.on_container_click(
                &player_click(36, 1, container_input::PICKUP),
                GameMode::Survival,
            ),
            // The same item that no longer fits is left alone, not swapped.
            Vec::<ClientAction>::new()
        );

        // CLONE: creative clone gives a full 16-stack, not 64.
        let _ = mirror.on_set_slot(Slot::Cursor, None);
        let _ = mirror.on_set_slot(Slot::Inventory(0), Some(ItemStack::new(pearl, 3)));
        assert_eq!(
            mirror.on_container_click(
                &player_click(36, 2, container_input::CLONE),
                GameMode::Creative,
            ),
            vec![ClientAction::CreativeSetSlot {
                slot: Slot::Cursor,
                item: Some(ItemStack::new(pearl, 16)),
            }]
        );

        // QUICK_MOVE: tops up slot 9 to 16, then spills remainder into empty slot 10.
        let _ = mirror.on_set_slot(Slot::Inventory(0), Some(ItemStack::new(pearl, 10)));
        let _ = mirror.on_set_slot(Slot::Inventory(9), Some(ItemStack::new(pearl, 12)));
        assert_eq!(
            mirror.on_container_click(
                &player_click(36, 0, container_input::QUICK_MOVE),
                GameMode::Survival,
            ),
            vec![
                ClientAction::MoveItems {
                    from: Slot::Inventory(0),
                    to: Slot::Inventory(9),
                    count: 4,
                },
                ClientAction::MoveItems {
                    from: Slot::Inventory(0),
                    to: Slot::Inventory(10),
                    count: 6,
                },
            ]
        );

        // PICKUP_ALL: gathers only up to 16 onto cursor.
        let mut mirror = InventoryMirror::default();
        let _ = mirror.on_set_slot(Slot::Cursor, Some(ItemStack::new(pearl, 10)));
        let _ = mirror.on_set_slot(Slot::Inventory(9), Some(ItemStack::new(pearl, 4)));
        let _ = mirror.on_set_slot(Slot::Inventory(10), Some(ItemStack::new(pearl, 5)));
        assert_eq!(
            mirror.on_container_click(
                &player_click(36, 0, container_input::PICKUP_ALL),
                GameMode::Survival,
            ),
            vec![
                ClientAction::MoveItems {
                    from: Slot::Inventory(9),
                    to: Slot::Cursor,
                    count: 4,
                },
                ClientAction::MoveItems {
                    from: Slot::Inventory(10),
                    to: Slot::Cursor,
                    count: 2,
                },
            ]
        );
        // Cursor already at 16 -> no-op.
        let _ = mirror.on_set_slot(Slot::Cursor, Some(ItemStack::new(pearl, 16)));
        assert!(
            mirror
                .on_container_click(
                    &player_click(36, 0, container_input::PICKUP_ALL),
                    GameMode::Survival,
                )
                .is_empty()
        );
    }

    #[test]
    fn stack_size_1_items_never_stack() {
        let sword = composter_data::items::id("minecraft:diamond_sword").expect("diamond_sword id");
        assert_eq!(max_stack_size(sword), 1);

        let mut mirror = InventoryMirror::default();

        // PICKUP: identical 1-stacks neither stack nor swap (vanilla leaves them alone).
        let _ = mirror.on_set_slot(Slot::Cursor, Some(ItemStack::new(sword, 1)));
        let _ = mirror.on_set_slot(Slot::Inventory(0), Some(ItemStack::new(sword, 1)));
        assert_eq!(
            mirror.on_container_click(
                &player_click(36, 0, container_input::PICKUP),
                GameMode::Survival,
            ),
            // The same item that no longer fits is left alone, not swapped.
            Vec::<ClientAction>::new()
        );
        assert_eq!(
            mirror.on_container_click(
                &player_click(36, 1, container_input::PICKUP),
                GameMode::Survival,
            ),
            // The same item that no longer fits is left alone, not swapped.
            Vec::<ClientAction>::new()
        );

        // CLONE: creative clone gives count 1.
        let _ = mirror.on_set_slot(Slot::Cursor, None);
        assert_eq!(
            mirror.on_container_click(
                &player_click(36, 2, container_input::CLONE),
                GameMode::Creative,
            ),
            vec![ClientAction::CreativeSetSlot {
                slot: Slot::Cursor,
                item: Some(ItemStack::new(sword, 1)),
            }]
        );

        // QUICK_MOVE: skips full 1-stack in slot 9 and moves into empty slot 10.
        let _ = mirror.on_set_slot(Slot::Inventory(9), Some(ItemStack::new(sword, 1)));
        assert_eq!(
            mirror.on_container_click(
                &player_click(36, 0, container_input::QUICK_MOVE),
                GameMode::Survival,
            ),
            vec![ClientAction::MoveItems {
                from: Slot::Inventory(0),
                to: Slot::Inventory(10),
                count: 1,
            }]
        );

        // PICKUP_ALL: cursor already at max stack (1) -> no-op.
        let _ = mirror.on_set_slot(Slot::Cursor, Some(ItemStack::new(sword, 1)));
        assert!(
            mirror
                .on_container_click(
                    &player_click(36, 0, container_input::PICKUP_ALL),
                    GameMode::Survival,
                )
                .is_empty()
        );
    }

    #[test]
    fn the_merchant_window_translates_offers_and_slots() {
        use composter_core::session::{MerchantInfo, TradeOffer};
        let wheat = composter_data::items::id("minecraft:wheat").unwrap();
        let emerald = composter_data::items::id("minecraft:emerald").unwrap();
        let mut mirror = InventoryMirror::default();
        let (open, _) = mirror.on_open_container(ContainerKind::Merchant, "Farmer", vec![None; 3]);
        assert_eq!(open.menu_type, menu_type::MERCHANT);
        let info = MerchantInfo {
            mob: 7,
            offers: vec![TradeOffer {
                cost_a: ItemStack::new(wheat, 22),
                base_cost_a: ItemStack::new(wheat, 20),
                cost_b: None,
                result: ItemStack::new(emerald, 1),
                uses: 16,
                max_uses: 16,
                reward_exp: true,
                special_price_diff: 0,
                demand: 2,
                price_multiplier: 0.05,
                xp: 2,
            }],
            level: 2,
            xp: 14,
            show_progress: true,
            can_restock: true,
        };
        let packet = mirror
            .merchant_offers(&info)
            .expect("the window is a merchant");
        assert_eq!(packet.container_id, open.container_id);
        assert_eq!((packet.level, packet.xp), (2, 14));
        let o = &packet.offers[0];
        // The client prices the offer itself, so the base cost is sent.
        assert_eq!((o.cost_a.item, o.cost_a.count), (wheat as i32, 20));
        assert!(o.out_of_stock);
        assert_eq!(o.demand, 2);
        // Payment slots 0/1 and the result 2 are container slots, the inventory follows.
        assert_eq!(
            mirror
                .open
                .as_ref()
                .unwrap()
                .slot_to_menu(Slot::Container(2)),
            Some(2)
        );
        assert_eq!(
            mirror
                .open
                .as_ref()
                .unwrap()
                .slot_to_menu(Slot::Inventory(9)),
            Some(3)
        );
        // Without a merchant window nothing is produced.
        mirror.on_open_container(ContainerKind::Anvil, "x", vec![None; 3]);
        assert!(mirror.merchant_offers(&info).is_none());
    }

    #[test]
    fn a_double_click_in_a_merchant_window_gathers_nothing() {
        let emerald = composter_data::items::id("minecraft:emerald").unwrap();
        let mut mirror = InventoryMirror::default();
        let _ = mirror.on_open_container(ContainerKind::Merchant, "x", vec![None; 3]);
        let _ = mirror.on_set_slot(Slot::Cursor, Some(ItemStack::new(emerald, 5)));
        let _ = mirror.on_set_slot(Slot::Inventory(9), Some(ItemStack::new(emerald, 7)));
        let id = mirror.open.as_ref().unwrap().container_id;
        let click = ContainerClick {
            container_id: id,
            state_id: 0,
            slot_num: 0,
            button_num: 0,
            mode: container_input::PICKUP_ALL,
            changed_slots: vec![],
            carried_item: None,
        };
        // `MerchantMenu.canTakeItemForPickAll` is false.
        assert!(mirror.on_container_click(&click, GameMode::Survival).is_empty());
    }

    #[test]
    fn the_lectern_window_lists_only_its_book_slot() {
        let book = composter_data::items::id("minecraft:writable_book").unwrap();
        let mut mirror = InventoryMirror::default();
        let (_, content) = mirror.on_open_container(
            ContainerKind::Lectern,
            "x",
            vec![Some(ItemStack::new(book, 1))],
        );
        assert_eq!(content.items.len(), 1);
        assert_eq!(mirror.full_content().items.len(), 1);
        // Slots past the book belong to no inventory slot.
        let open = mirror.open.as_ref().unwrap();
        assert_eq!(open.menu_to_slot(1), None);
        assert_eq!(open.slot_to_menu(Slot::Inventory(0)), None);
    }

    #[test]
    fn picking_up_onto_a_full_identical_stack_changes_nothing() {
        let stone = composter_data::items::id("minecraft:stone").unwrap();
        let mut mirror = InventoryMirror::default();
        let _ = mirror.on_set_slot(Slot::Cursor, Some(ItemStack::new(stone, 64)));
        let _ = mirror.on_set_slot(Slot::Inventory(0), Some(ItemStack::new(stone, 64)));
        let actions = mirror.on_container_click(
            &player_click(36, 0, container_input::PICKUP),
            GameMode::Survival,
        );
        assert!(actions.is_empty(), "{actions:?}");
    }

    #[test]
    fn a_shift_click_outside_the_window_does_nothing() {
        let stone = composter_data::items::id("minecraft:stone").unwrap();
        let mut mirror = InventoryMirror::default();
        let _ = mirror.on_set_slot(Slot::Inventory(0), Some(ItemStack::new(stone, 5)));
        let actions = mirror.on_container_click(
            &player_click(-999, 0, container_input::QUICK_MOVE),
            GameMode::Survival,
        );
        assert!(actions.is_empty(), "{actions:?}");
    }

    fn open_click(mirror: &mut InventoryMirror, kind: ContainerKind, size: usize, slot: i16, button: i8, mode: i32) -> Vec<ClientAction> {
        let (screen, content) = mirror.on_open_container(kind, "x", vec![None; size]);
        mirror.on_container_click(
            &ContainerClick {
                container_id: screen.container_id,
                state_id: content.state_id,
                slot_num: slot,
                button_num: button,
                mode,
                changed_slots: vec![],
                carried_item: None,
            },
            GameMode::Survival,
        )
    }

    #[test]
    fn a_hotbar_swap_into_a_one_item_slot_inserts_one_and_keeps_the_rest() {
        let bottle = composter_data::items::id("minecraft:glass_bottle").unwrap();
        let mut mirror = InventoryMirror::default();
        let _ = mirror.on_set_slot(Slot::Inventory(0), Some(ItemStack::new(bottle, 3)));
        let actions = open_click(&mut mirror, ContainerKind::BrewingStand, 5, 0, 0, container_input::SWAP);
        assert_eq!(
            actions,
            vec![ClientAction::MoveItems {
                from: Slot::Inventory(0),
                to: Slot::Container(0),
                count: 1,
            }]
        );
        // What the slot cannot take changes nothing.
        let stone = composter_data::items::id("minecraft:dirt").unwrap();
        let mut mirror = InventoryMirror::default();
        let _ = mirror.on_set_slot(Slot::Inventory(0), Some(ItemStack::new(stone, 3)));
        assert!(open_click(&mut mirror, ContainerKind::BrewingStand, 5, 0, 0, container_input::SWAP).is_empty());
    }

    #[test]
    fn placing_a_stack_on_a_one_item_slot_puts_one() {
        let bottle = composter_data::items::id("minecraft:glass_bottle").unwrap();
        let mut mirror = InventoryMirror::default();
        let _ = mirror.on_set_slot(Slot::Cursor, Some(ItemStack::new(bottle, 3)));
        let actions = open_click(&mut mirror, ContainerKind::BrewingStand, 5, 1, 0, container_input::PICKUP);
        assert_eq!(
            actions,
            vec![ClientAction::MoveItems {
                from: Slot::Cursor,
                to: Slot::Container(1),
                count: 1,
            }]
        );
    }

    #[test]
    fn potion_contents_reach_the_java_wire_stack() {
        let stack = composter_core::potion::potion_stack("splash_potion", "swiftness", 1).unwrap();
        let wire = item_to_wire(&stack);
        let contents = wire.potion_contents.expect("potion_contents component");
        assert_eq!(
            contents.potion,
            composter_data::alchemy::potion_by_name("swiftness").map(|p| i32::from(p.id))
        );
        assert!(contents.custom_effects.is_empty());
        let plain = item_to_wire(&ItemStack::new(1, 1));
        assert!(plain.potion_contents.is_none());
    }
}

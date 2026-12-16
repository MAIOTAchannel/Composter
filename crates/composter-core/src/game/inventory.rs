//! A player's slots and everything done to them: moving, swapping, throwing, creative
//! edits, crafting and the equipment other players see.
//!
//! Every action is checked against the true state *before* anything changes and again after the
//! `InventoryAction` event (the extension may have changed anything meanwhile). An action that
//! fails either check changes nothing and answers the client with the true content of every slot
//! it named. Every change of a slot, whoever causes it, marks the slot dirty; the dirty slots
//! are sent as `SetSlot` at the end of the action (and of the tick for server-side changes).
//!
//! [`Slot::Container`] exists while the player has a generic container open (`0..rows * 9`); the
//! crafting grid is 3 x 3 while a crafting table is open and the 2 x 2 grid of the player's own
//! inventory otherwise. Container slots are shared by every viewer: a change marks the slot
//! dirty for all of them (see `containers`). Slots out of range for the current window do not
//! exist, so actions naming them are rejected.

mod recipe_placement;

use composter_data::enchantments;
use composter_data::items::{self, EquipSlot, max_damage, max_stack_size};
use composter_data::recipes;

use super::Game;
use super::Player;
use super::containers::Window;
use crate::extension::{Event, InventoryOp};
use crate::session::{
    CHEST_SLOT, EquipmentSlot, FEET_SLOT, GameMode, HEAD_SLOT, HOTBAR_SLOTS, Hand, INVENTORY_SLOTS,
    ItemMeta, ItemStack, LEGS_SLOT, MAIN_INVENTORY_SLOTS, OFFHAND_SLOT, PLAYER_CRAFT_SLOTS, Slot,
    TABLE_CRAFT_SLOTS, ViewUpdate,
};

/// The order of [`equipment`] and of `Player::equip_synced`.
pub(super) const EQUIPMENT_ORDER: [EquipmentSlot; 6] = [
    EquipmentSlot::MainHand,
    EquipmentSlot::OffHand,
    EquipmentSlot::Feet,
    EquipmentSlot::Legs,
    EquipmentSlot::Chest,
    EquipmentSlot::Head,
];

/// The order of what a mob wears and holds (MobBehavior::equip_synced): the player slots,
/// then the body armor and the saddle.
pub(super) const MOB_EQUIPMENT_ORDER: [EquipmentSlot; 8] = [
    EquipmentSlot::MainHand,
    EquipmentSlot::OffHand,
    EquipmentSlot::Feet,
    EquipmentSlot::Legs,
    EquipmentSlot::Chest,
    EquipmentSlot::Head,
    EquipmentSlot::Body,
    EquipmentSlot::Saddle,
];

const CURSOR_BIT: u32 = INVENTORY_SLOTS as u32;
const CRAFT_BIT: u32 = CURSOR_BIT + 1;
const RESULT_BIT: u32 = 60;
pub(super) const CRAFT_MASK: u64 = ((1u64 << TABLE_CRAFT_SLOTS) - 1) << CRAFT_BIT;

// Bounds for the free-form parts of a stack a client may send.
const MAX_NAME_CHARS: usize = 256;
const MAX_LORE_LINES: usize = 64;
const MAX_ENCHANTMENTS: usize = 64;

/// What a player holds and wears, in [`EQUIPMENT_ORDER`].
pub(super) fn equipment(p: &Player) -> [Option<ItemStack>; 6] {
    let inv = &p.inventory;
    [
        inv[usize::from(p.held)].clone(),
        inv[usize::from(OFFHAND_SLOT)].clone(),
        inv[usize::from(FEET_SLOT)].clone(),
        inv[usize::from(LEGS_SLOT)].clone(),
        inv[usize::from(CHEST_SLOT)].clone(),
        inv[usize::from(HEAD_SLOT)].clone(),
    ]
}

/// Checks a stack that came from outside (a client, an extension, a file) and returns it in
/// canonical form: a known item, a count within the item's maximum stack size, damage only on
/// damageable items and below their durability, bounded names and lore, known enchantments
/// (each at most once, level at least 1). `None` if it fails any of that.
pub(crate) fn sanitize_stack(stack: &ItemStack) -> Option<ItemStack> {
    if stack.item >= items::ITEM_COUNT || items::name(stack.item).is_none() {
        return None;
    }
    if stack.count == 0 || stack.count > max_stack_size(stack.item) {
        return None;
    }
    let max = max_damage(stack.item);
    let damage_ok = if max == 0 {
        stack.damage == 0
    } else {
        stack.damage < max
    };
    if !damage_ok {
        return None;
    }
    let mut out = stack.clone();
    if let Some(meta) = &stack.meta {
        let ItemMeta {
            custom_name,
            custom_name_component: _,
            lore,
            enchantments: enchants,
            stored_enchantments: stored,
            repair_cost,
            unbreakable,
            container,
            disk_components,
        } = meta.as_ref();
        if custom_name
            .as_ref()
            .is_some_and(|n| n.chars().count() > MAX_NAME_CHARS)
            || lore.len() > MAX_LORE_LINES
            || lore.iter().any(|l| l.chars().count() > MAX_NAME_CHARS)
            || enchants.len() > MAX_ENCHANTMENTS
            || stored.len() > MAX_ENCHANTMENTS
        {
            return None;
        }
        if let Some(slots) = container
            && (!items::is_shulker_box(stack.item)
                || slots.len() > super::chunks::CONTAINER_SLOTS
                || slots.iter().flatten().any(|item| {
                    items::is_shulker_box(item.item)
                        || item
                            .meta
                            .as_ref()
                            .is_some_and(|meta| meta.container.is_some())
                        || sanitize_stack(item).is_none()
                }))
        {
            return None;
        }
        for list in [enchants, stored] {
            let mut seen = std::collections::HashSet::new();
            for e in list {
                if u32::from(e.id) >= enchantments::COUNT || e.level == 0 || !seen.insert(e.id) {
                    return None;
                }
            }
        }
        if custom_name.is_none()
            && lore.is_empty()
            && enchants.is_empty()
            && stored.is_empty()
            && *repair_cost == 0
            && !unbreakable
            && container.is_none()
            && disk_components.is_none()
        {
            out.meta = None;
        }
    }
    Some(out)
}

/// Level of the enchantment called `name` on `stack`.
pub(super) fn enchant_level(stack: &ItemStack, name: &str) -> u8 {
    let (Some(meta), Some(id)) = (&stack.meta, enchantments::id(name)) else {
        return 0;
    };
    meta.enchantments
        .iter()
        .find(|e| u32::from(e.id) == id)
        .map_or(0, |e| e.level)
}

/// How many items of `stack` fit into the main inventory (existing stacks first).
pub(super) fn room_for(p: &Player, stack: &ItemStack) -> u32 {
    let max = u32::from(max_stack_size(stack.item));
    p.inventory[..usize::from(MAIN_INVENTORY_SLOTS)]
        .iter()
        .map(|slot| match slot {
            None => max,
            Some(s) if s.stacks_with(stack) => max.saturating_sub(u32::from(s.count)),
            Some(_) => 0,
        })
        .sum()
}

/// Adds as much of `stack` as fits to a main inventory array: into existing stacks first, then
/// empty slots, lowest slot (hotbar) first. Returns how many items did not fit.
fn add_to_array(inv: &mut [Option<ItemStack>], stack: ItemStack) -> u8 {
    let order: Vec<usize> = (0..usize::from(MAIN_INVENTORY_SLOTS)).collect();
    add_in_order(inv, stack, &order)
}

fn add_in_order(inv: &mut [Option<ItemStack>], mut stack: ItemStack, order: &[usize]) -> u8 {
    let max = max_stack_size(stack.item);
    for &n in order {
        let Some(slot) = inv.get_mut(n) else { continue };
        if let Some(s) = slot
            && s.stacks_with(&stack)
            && s.count < max
        {
            let moved = (max - s.count).min(stack.count);
            s.count += moved;
            stack.count -= moved;
            if stack.count == 0 {
                return 0;
            }
        }
    }
    for &n in order {
        let Some(slot) = inv.get_mut(n) else { continue };
        if slot.is_none() {
            let moved = max.min(stack.count);
            let mut placed = stack.clone();
            placed.count = moved;
            *slot = Some(placed);
            stack.count -= moved;
            if stack.count == 0 {
                return 0;
            }
        }
    }
    stack.count
}

/// [`add_to_array`] on a player, marking the slots that changed. Returns the leftover.
pub(super) fn add_to_main(p: &mut Player, stack: ItemStack) -> u8 {
    let before = p.inventory.clone();
    let left = add_to_array(&mut p.inventory, stack);
    for (slot, (old, new)) in before.iter().zip(p.inventory.iter()).enumerate() {
        if old != new {
            p.slot_dirty |= 1 << slot;
        }
    }
    left
}

fn slot_bit(slot: Slot) -> Option<u32> {
    match slot {
        Slot::Inventory(i) if i < INVENTORY_SLOTS => Some(u32::from(i)),
        Slot::Cursor => Some(CURSOR_BIT),
        Slot::Craft(i) if i < TABLE_CRAFT_SLOTS => Some(CRAFT_BIT + u32::from(i)),
        Slot::CraftResult => Some(RESULT_BIT),
        _ => None,
    }
}

fn slot_of_bit(bit: u32) -> Slot {
    match bit {
        b if b < CURSOR_BIT => Slot::Inventory(b as u8),
        CURSOR_BIT => Slot::Cursor,
        RESULT_BIT => Slot::CraftResult,
        b => Slot::Craft((b - CRAFT_BIT) as u8),
    }
}

/// The equipment slot an armor slot of the inventory stands for.
fn armor_slot(slot: Slot) -> Option<EquipSlot> {
    match slot {
        Slot::Inventory(FEET_SLOT) => Some(EquipSlot::Feet),
        Slot::Inventory(LEGS_SLOT) => Some(EquipSlot::Legs),
        Slot::Inventory(CHEST_SLOT) => Some(EquipSlot::Chest),
        Slot::Inventory(HEAD_SLOT) => Some(EquipSlot::Head),
        _ => None,
    }
}

impl Game {
    /// Equips swappable player armor or elytra from the hand that was used.
    pub(super) fn equip_hand_item(&mut self, i: usize, hand: Hand) -> bool {
        let p = &self.players[i];
        if p.dead || p.closing || p.game_mode == GameMode::Spectator {
            return false;
        }
        let hand_index = self.hand_slot(i, hand);
        let Some(mut held) = p.inventory[hand_index].clone() else {
            return false;
        };
        let name = items::name(held.item).unwrap_or("");
        let material = if name == "minecraft:elytra" {
            "elytra"
        } else {
            // Player armor has armor modifiers. Heads, pumpkins, shields, and animal armor
            // either have a non-swappable component or use a slot the player does not have.
            if items::armor(held.item).is_none() {
                return false;
            }
            match name.trim_start_matches("minecraft:").split('_').next() {
                Some("chainmail") => "chain",
                Some("golden") => "gold",
                Some(m) => m,
                None => return false,
            }
        };
        let armor_index = match items::equipment_slot(held.item) {
            Some(EquipSlot::Head) => HEAD_SLOT,
            Some(EquipSlot::Chest) => CHEST_SLOT,
            Some(EquipSlot::Legs) => LEGS_SLOT,
            Some(EquipSlot::Feet) => FEET_SLOT,
            _ => return false,
        };
        let creative = p.game_mode == GameMode::Creative;
        let worn = p.inventory[usize::from(armor_index)].clone();
        if worn.as_ref().is_some_and(|stack| {
            (stack.item == held.item && stack.damage == held.damage && stack.meta == held.meta)
                || (!creative && enchant_level(stack, "minecraft:binding_curse") > 0)
        }) {
            return true;
        }
        let next = ItemStack {
            count: 1,
            ..held.clone()
        };
        let p = &mut self.players[i];
        let hand_slot = Slot::Inventory(hand_index as u8);
        if held.count == 1 {
            if !creative || worn.is_some() {
                p.put_slot(hand_slot, worn);
            }
        } else {
            if !creative {
                held.count -= 1;
                p.put_slot(hand_slot, Some(held));
            }
            if let Some(mut worn) = worn {
                worn.count = add_to_main(p, worn.clone());
                if worn.count > 0 {
                    self.throw_stack(i, worn);
                }
            }
        }
        self.players[i].put_slot(Slot::Inventory(armor_index), Some(next));
        let pos = self.players[i].position;
        let chunk = pos.chunk();
        let sound = format!("minecraft:item.armor.equip_{material}");
        for player in &mut self.players {
            if player.sent_chunks.contains(&chunk) {
                player.send(ViewUpdate::Sound {
                    source: 7,
                    seed: 0,
                    sound: sound.clone(),
                    position: pos,
                    volume: 1.0,
                    pitch: 1.0,
                });
            }
        }
        true
    }
}

/// Whether `stack` may be put into `slot` by a player (not by creative mode or the extension).
/// Whether the slot exists right now is checked separately.
fn accepts(slot: Slot, stack: &ItemStack) -> bool {
    match slot {
        Slot::CraftResult => false,
        Slot::Cursor | Slot::Craft(_) | Slot::Container(_) => true,
        Slot::Inventory(i) => {
            if i >= INVENTORY_SLOTS {
                return false;
            }
            armor_slot(slot).is_none_or(|want| items::equipment_slot(stack.item) == Some(want))
        }
    }
}

/// Largest stack `slot` holds (armor slots hold one item).
fn slot_limit(slot: Slot, item: u32) -> u8 {
    if armor_slot(slot).is_some() {
        1
    } else {
        max_stack_size(item)
    }
}

impl Player {
    /// Slots of the crafting grid in use: 3 x 3 while a crafting table is open, else 2 x 2.
    pub(super) fn grid_slots(&self) -> u8 {
        if matches!(self.window, Some(Window::CraftingTable { .. })) {
            TABLE_CRAFT_SLOTS
        } else {
            PLAYER_CRAFT_SLOTS
        }
    }

    fn grid_width(&self) -> usize {
        if self.grid_slots() == TABLE_CRAFT_SLOTS {
            3
        } else {
            2
        }
    }

    /// One of the player's own slots (everything but [`Slot::Container`]), if it exists now.
    fn slot_ref(&self, slot: Slot) -> Option<&Option<ItemStack>> {
        match slot {
            Slot::Inventory(i) => self.inventory.get(usize::from(i)),
            Slot::Cursor => Some(&self.cursor),
            Slot::Craft(i) if i < self.grid_slots() => self.craft.get(usize::from(i)),
            Slot::Craft(_) => None,
            Slot::CraftResult => Some(&self.craft_result),
            Slot::Container(_) => None,
        }
    }

    /// The content of one of the player's own slots (not [`Slot::Container`]: see
    /// [`Game::slot_get`]); `None` when the slot does not exist now.
    pub(super) fn slot_content(&self, slot: Slot) -> Option<Option<ItemStack>> {
        self.slot_ref(slot).cloned()
    }

    /// Writes one of the player's own existing slots (not the crafting result, not a container
    /// slot) and marks it dirty if it changed. No other check.
    pub(super) fn put_slot(&mut self, slot: Slot, item: Option<ItemStack>) {
        let grid = self.grid_slots();
        let cell = match slot {
            Slot::Inventory(i) => self.inventory.get_mut(usize::from(i)),
            Slot::Cursor => Some(&mut self.cursor),
            Slot::Craft(i) if i < grid => self.craft.get_mut(usize::from(i)),
            Slot::Craft(_) | Slot::CraftResult | Slot::Container(_) => None,
        };
        let (Some(cell), Some(bit)) = (cell, slot_bit(slot)) else {
            return;
        };
        if *cell != item {
            *cell = item;
            self.slot_dirty |= 1 << bit;
            if self
                .eating
                .as_ref()
                .is_some_and(|e| slot == Slot::Inventory(e.slot))
            {
                self.eating = None;
            }
            if slot == Slot::Inventory(self.held) {
                self.attack_ticks = 0;
            }
        }
    }
}

/// The recipe result for the first `width * width` cells of a crafting grid.
fn match_grid(grid: &[Option<ItemStack>], width: usize) -> Option<recipes::CraftResult> {
    let cells: Vec<Option<u32>> = grid
        .iter()
        .take(width * width)
        .map(|c| c.as_ref().map(|s| s.item))
        .collect();
    recipes::match_crafting(&cells, width, width)
}

struct CraftPlan {
    inventory: [Option<ItemStack>; INVENTORY_SLOTS as usize],
    cursor: Option<ItemStack>,
    craft: [Option<ItemStack>; TABLE_CRAFT_SLOTS as usize],
    /// Stacks that did not fit anywhere and are thrown.
    drops: Vec<ItemStack>,
    /// One crafted stack.
    each: ItemStack,
    recipe: u32,
}

/// Puts `stack` where a craft's result goes. All or nothing on the scratch state.
fn place_result(
    inv: &mut [Option<ItemStack>; INVENTORY_SLOTS as usize],
    cursor: &mut Option<ItemStack>,
    to: Option<Slot>,
    stack: &ItemStack,
) -> bool {
    let merge = |cell: &mut Option<ItemStack>, slot: Slot| -> bool {
        if !accepts(slot, stack) {
            return false;
        }
        let limit = slot_limit(slot, stack.item);
        match cell {
            None if stack.count <= limit => {
                *cell = Some(stack.clone());
                true
            }
            Some(s)
                if s.stacks_with(stack)
                    && u16::from(s.count) + u16::from(stack.count) <= u16::from(limit) =>
            {
                s.count += stack.count;
                true
            }
            _ => false,
        }
    };
    match to {
        None => add_to_array(inv, stack.clone()) == 0,
        Some(Slot::Cursor) => merge(cursor, Slot::Cursor),
        Some(Slot::Inventory(i)) if i < INVENTORY_SLOTS => {
            merge(&mut inv[usize::from(i)], Slot::Inventory(i))
        }
        Some(_) => false,
    }
}

/// What crafting `times` times would do, or `None` if not even once is possible.
fn plan_craft(p: &Player, times: u8, to: Option<Slot>) -> Option<(CraftPlan, u32)> {
    if times == 0 {
        return None;
    }
    let width = p.grid_width();
    let first = match_grid(&p.craft, width)?;
    let each = sanitize_stack(&crate::crafting::crafted_stack(&first))?;
    let mut plan = CraftPlan {
        inventory: p.inventory.clone(),
        cursor: p.cursor.clone(),
        craft: p.craft.clone(),
        drops: Vec::new(),
        each,
        recipe: first.recipe,
    };
    let mut crafted = 0u32;
    for _ in 0..times {
        match match_grid(&plan.craft, width) {
            Some(m) if m.recipe == first.recipe => {}
            _ => break,
        }
        let mut inv = plan.inventory.clone();
        let mut cursor = plan.cursor.clone();
        let mut craft = plan.craft.clone();
        let mut remainders = Vec::new();
        for cell in &mut craft {
            if let Some(s) = cell {
                if let Some(rest) = items::use_remainder(s.item) {
                    remainders.push(ItemStack::new(rest, 1));
                }
                s.count -= 1;
                if s.count == 0 {
                    *cell = None;
                }
            }
        }
        if !place_result(&mut inv, &mut cursor, to, &plan.each) {
            break;
        }
        let mut drops = plan.drops.clone();
        for rest in remainders {
            let left = add_to_array(&mut inv, rest.clone());
            if left > 0 {
                let mut over = rest;
                over.count = left;
                drops.push(over);
            }
        }
        plan.inventory = inv;
        plan.cursor = cursor;
        plan.craft = craft;
        plan.drops = drops;
        crafted += 1;
    }
    (crafted > 0).then_some((plan, crafted))
}

impl Game {
    /// Sends a `SetSlot` for every slot changed since the last call, and keeps the crafting
    /// result up to date with the grid.
    pub(super) fn flush_slots(&mut self, i: usize) {
        if self.players[i].slot_dirty == 0 && self.players[i].container_dirty == 0 {
            return;
        }
        if self.players[i].slot_dirty & CRAFT_MASK != 0 {
            let p = &self.players[i];
            let mut result =
                match_grid(&p.craft, p.grid_width()).map(|m| crate::crafting::crafted_stack(&m));
            if result != p.craft_result {
                let mut event = crate::extension::Event::PrepareItemCraft {
                    player: p.profile.uuid,
                    grid: p.craft.to_vec(),
                    result: result.clone(),
                };
                self.fire(&mut event);
                if let crate::extension::Event::PrepareItemCraft { result: None, .. } = event {
                    result = None;
                }
            }
            let p = &mut self.players[i];
            if result != p.craft_result {
                p.craft_result = result;
                p.slot_dirty |= 1 << RESULT_BIT;
            }
        }
        let p = &mut self.players[i];
        let bits = std::mem::take(&mut p.slot_dirty);
        for bit in 0..64 {
            if bits >> bit & 1 == 1 {
                let slot = slot_of_bit(bit);
                // A slot that stopped existing (the 3 x 3 grid after its window) is not sent.
                if let Some(item) = p.slot_content(slot) {
                    p.send(ViewUpdate::SetSlot { slot, item });
                }
            }
        }
        self.trigger_inventory_changed(i, bits & ((1 << INVENTORY_SLOTS) - 1));
        let bits = std::mem::take(&mut self.players[i].container_dirty);
        if bits == 0 {
            return;
        }
        let Some(items) = self.players[i]
            .open_container_id()
            .and_then(|id| self.container_slots(id))
            .map(<[_]>::to_vec)
        else {
            return;
        };
        let p = &mut self.players[i];
        for (n, item) in items.into_iter().enumerate() {
            if bits >> n & 1 == 1 {
                p.send(ViewUpdate::SetSlot {
                    slot: Slot::Container(n as u8),
                    item,
                });
            }
        }
    }

    /// The content of any of player `i`'s slots, including the open container's; `None` when
    /// the slot does not exist right now.
    pub(super) fn slot_get(&self, i: usize, slot: Slot) -> Option<Option<ItemStack>> {
        match slot {
            Slot::Container(n) => self.open_container_slot(i, n),
            _ => self.players[i].slot_content(slot),
        }
    }

    /// Writes any existing slot of player `i` but the crafting result and marks it dirty (for
    /// every viewer, for a container slot). No other check.
    pub(super) fn slot_put(&mut self, i: usize, slot: Slot, item: Option<ItemStack>) {
        match slot {
            Slot::Container(n) => {
                if let Some(id) = self.players[i].open_container_id() {
                    // Taking from a furnace's result slot pays out the smelting experience.
                    let was = self.slot_get(i, slot).flatten().map_or(0, |s| s.count);
                    let now = item.as_ref().map_or(0, |s| s.count);
                    let taken = n == 2 && self.open_furnace(i).is_some() && was > now;
                    let potion_taken = (n < 3 && was > now && self.open_brewing_stand(i).is_some())
                        .then(|| self.slot_get(i, slot).flatten())
                        .flatten()
                        .and_then(|stack| crate::potion::contents_of(&stack))
                        .map(|contents| contents.potion);
                    let station = self.open_station_id(i);
                    // `onCraftedBy`: the furnace output and the crafting stations count the item.
                    let crafted_from = (was > now
                        && (taken
                            || station.is_some_and(|(_, kind)| {
                                kind.result_slot() == Some(n)
                                    && !matches!(
                                        kind,
                                        super::stations::StationKind::Anvil
                                            | super::stations::StationKind::Grindstone
                                    )
                            })))
                    .then(|| self.slot_get(i, slot).flatten())
                    .flatten();
                    let crafted_item = crafted_from.as_ref().map(|s| s.item);
                    if let Some(result) = crafted_from {
                        self.award_item_stat(
                            i,
                            super::stats::StatType::Crafted,
                            result.item,
                            i32::from(was - now),
                        );
                    }
                    self.set_container_item(id, n, item);
                    if let Some(potion) = potion_taken {
                        self.trigger_brewed_potion(i, potion);
                    }
                    if taken {
                        let result = crafted_item.map(|item| (item, was - now));
                        self.furnace_result_taken(i, result);
                    }
                    if let Some((_, kind)) = station {
                        if kind.result_slot() == Some(n) {
                            if was > now {
                                self.station_taken(i);
                            }
                        } else {
                            self.station_changed(i);
                        }
                    }
                }
            }
            _ => self.players[i].put_slot(slot, item),
        }
    }

    /// Sends the true content of the slots an action named. A slot that does not exist is
    /// skipped (a frontend has no such slot to correct).
    pub(super) fn reject_slots(&mut self, i: usize, slots: &[Slot]) {
        for slot in slots {
            if let Some(item) = self.slot_get(i, *slot) {
                self.players[i].send(ViewUpdate::SetSlot { slot: *slot, item });
            }
        }
    }

    /// Whether the player may use its inventory at all right now.
    fn may_use_inventory(&self, i: usize) -> bool {
        let p = &self.players[i];
        !p.closing && !p.dead && p.loaded && p.game_mode != GameMode::Spectator
    }

    /// Fires `InventoryAction`; true if the operation may go on.
    fn inventory_event(&mut self, i: usize, op: InventoryOp) -> bool {
        let mut event = Event::InventoryAction {
            player: self.players[i].profile.uuid,
            op,
            cancelled: false,
        };
        self.fire(&mut event);
        !matches!(
            event,
            Event::InventoryAction {
                cancelled: true,
                ..
            }
        ) && !self.players[i].closing
            && !self.players[i].dead
    }

    // ---- moving ----

    fn accepts_open_slot(&self, i: usize, slot: Slot, stack: &ItemStack) -> bool {
        if let Some(accepted) = self.station_accepts(i, slot, stack) {
            return accepted;
        }
        if let Slot::Container(n) = slot
            && let Some(blocked) = self.crafter_slot_blocked(i, n)
        {
            return !blocked && accepts(slot, stack);
        }
        if let Slot::Container(n) = slot
            && self.open_brewing_stand(i).is_some()
        {
            return match n {
                0..=2 => super::brewing::is_bottle(stack.item),
                3 => super::brewing::is_ingredient(stack.item),
                4 => super::brewing::is_fuel(stack.item),
                _ => false,
            };
        }
        if matches!(slot, Slot::Container(_)) && self.open_furnace(i).is_some() {
            return match slot {
                Slot::Container(0) => true,
                Slot::Container(1) => {
                    items::fuel_ticks(stack.item) > 0
                        || Some(stack.item) == items::id("minecraft:bucket")
                }
                _ => false,
            };
        }
        if matches!(slot, Slot::Container(_))
            && items::is_shulker_box(stack.item)
            && self.players[i]
                .open_container_id()
                .and_then(|id| self.container_pos(id))
                .and_then(|pos| self.block_at(pos))
                .and_then(super::chunks::container_kind)
                == Some(super::shulker::BLOCK_ENTITY)
        {
            return false;
        }
        accepts(slot, stack)
    }

    fn open_slot_limit(&self, i: usize, slot: Slot, item: u32) -> u8 {
        if let Some(limit) = self.station_limit(i, slot) {
            return limit;
        }
        if matches!(slot, Slot::Container(0..=2)) && self.open_brewing_stand(i).is_some() {
            return 1;
        }
        if slot == Slot::Container(1)
            && self.open_furnace(i).is_some()
            && Some(item) == items::id("minecraft:bucket")
        {
            return 1;
        }
        slot_limit(slot, item)
    }

    /// The stack that `MoveItems` would move, or `None` if the move is not allowed.
    fn plan_move(&self, i: usize, from: Slot, to: Slot, count: u8) -> Option<ItemStack> {
        if from == to || count == 0 || from == Slot::CraftResult || to == Slot::CraftResult {
            return None;
        }
        let src = self.slot_get(i, from)??;
        let dest = self.slot_get(i, to)?;
        if src.count < count || !self.station_may_take(i, from, count) {
            return None;
        }
        let mut moved = src.clone();
        moved.count = count;
        if !self.accepts_open_slot(i, to, &moved) {
            return None;
        }
        let limit = u16::from(self.open_slot_limit(i, to, moved.item));
        match &dest {
            None if u16::from(count) <= limit => Some(moved),
            Some(d) if d.stacks_with(&moved) && u16::from(d.count) + u16::from(count) <= limit => {
                Some(moved)
            }
            _ => None,
        }
    }

    /// Validate the entire sequence against the original slots. Each
    /// successive step must match the previous result, including compacted
    /// bundle indices. Never commit a prefix before a later plugin can veto.
    pub(super) fn bundle_moves(&mut self, i: usize, requests: &[crate::bundle_move::BundleMove]) {
        // Same bound as the Bedrock stack request decoder. External peers
        // must be bound to plain storage, never station inputs or results.
        if requests.is_empty() || requests.len() > 32 {
            return;
        }
        // A bundle may be edited more than once, but it is never an ordinary
        // peer in the same transaction (no nesting, moving or aliasing owners).
        let owners: std::collections::BTreeSet<_> = requests.iter().map(|r| r.owner).collect();
        // Pin the actual block container across all callbacks, even if a
        // plugin opens another window with exactly the same slot contents.
        let valid_window = |game: &Game| {
            let Some(expected) = requests.iter().find_map(|r| r.chest) else {
                return true;
            };
            game.bundle_chest(i) == Some(expected)
                && requests
                    .iter()
                    .all(|r| r.chest.is_none_or(|id| id == expected))
        };
        let mut slots: Vec<_> = owners.iter().copied().collect();
        slots.extend(requests.iter().map(|r| r.peer));
        slots.sort_unstable();
        slots.dedup();
        let before: std::collections::BTreeMap<_, _> = slots
            .iter()
            .filter_map(|&slot| self.slot_get(i, slot).map(|stack| (slot, stack)))
            .collect();
        let mut after = before.clone();
        if !self.may_use_inventory(i) || !valid_window(self) || before.len() != slots.len() {
            self.reject_slots(i, &slots);
            return;
        }
        for r in requests {
            if owners.contains(&r.peer)
                || after[&r.owner].as_ref() != Some(&r.bundle)
                || after[&r.peer] != r.other
            {
                self.reject_slots(i, &slots);
                return;
            }
            let Some((bundle, other)) = r.plan() else {
                self.reject_slots(i, &slots);
                return;
            };
            after.insert(r.owner, Some(bundle));
            after.insert(r.peer, other);
        }
        // An unchanged snapshot cannot distinguish success from cancellation
        // at the sync barrier. Decline cycles instead of falsely ACKing them.
        if after == before {
            self.reject_slots(i, &slots);
            return;
        }
        for r in requests {
            let (from, to) = if r.deposit {
                (r.peer, r.owner)
            } else {
                (r.owner, r.peer)
            };
            let op = InventoryOp::Move {
                from,
                to,
                count: r.count,
            };
            if !self.inventory_event(i, op)
                || !self.may_use_inventory(i)
                || !valid_window(self)
                || before
                    .iter()
                    .any(|(&s, item)| self.slot_get(i, s).as_ref() != Some(item))
            {
                // Preserve plugin changes; discard our invisible plan only.
                self.reject_slots(i, &slots);
                return;
            }
        }
        for (slot, item) in after {
            if before[&slot] != item {
                self.slot_put(i, slot, item);
            }
        }
    }

    pub(super) fn move_items(&mut self, i: usize, from: Slot, to: Slot, count: u8) {
        let op = InventoryOp::Move { from, to, count };
        if !self.may_use_inventory(i)
            || self.plan_move(i, from, to, count).is_none()
            || !self.inventory_event(i, op)
            || !self.may_use_inventory(i)
        {
            self.reject_slots(i, &[from, to]);
            return;
        }
        let Some(mut moved) = self.plan_move(i, from, to, count) else {
            self.reject_slots(i, &[from, to]);
            return;
        };
        if !self.finish_cartography(i, from, &mut moved) {
            self.reject_slots(i, &[from, to]);
            return;
        }
        let mut rest = self.slot_get(i, from).flatten();
        if let Some(s) = &mut rest {
            s.count -= count;
            if s.count == 0 {
                rest = None;
            }
        }
        let mut target = self.slot_get(i, to).flatten();
        match &mut target {
            Some(t) => t.count += count,
            None => target = Some(moved),
        }
        self.slot_put(i, from, rest);
        self.slot_put(i, to, target);
    }

    fn plan_swap(
        &self,
        i: usize,
        a: Slot,
        b: Slot,
    ) -> Option<(Option<ItemStack>, Option<ItemStack>)> {
        if a == b || a == Slot::CraftResult || b == Slot::CraftResult {
            return None;
        }
        let (ca, cb) = (self.slot_get(i, a)?, self.slot_get(i, b)?);
        let may_take = |slot: Slot, content: &Option<ItemStack>| {
            content
                .as_ref()
                .is_none_or(|s| self.station_may_take(i, slot, s.count))
        };
        if !may_take(a, &ca) || !may_take(b, &cb) {
            return None;
        }
        let fits = |slot: Slot, item: &Option<ItemStack>| {
            item.as_ref().is_none_or(|s| {
                self.accepts_open_slot(i, slot, s)
                    && s.count <= self.open_slot_limit(i, slot, s.item)
            })
        };
        (fits(b, &ca) && fits(a, &cb)).then_some((ca, cb))
    }

    pub(super) fn swap_items(&mut self, i: usize, a: Slot, b: Slot) {
        let named = [a, b];
        let Some((ca, cb)) = self
            .plan_swap(i, a, b)
            .filter(|_| self.may_use_inventory(i))
        else {
            self.reject_slots(i, &named);
            return;
        };
        if ca.is_none() && cb.is_none() {
            return; // Nothing to exchange.
        }
        // PlayerSwapHandItemsEvent: the F key (the held slot with the off hand while no window is open).
        let mut swapped: Option<(Option<ItemStack>, Option<ItemStack>)> = None;
        if self.listening()
            && self.players[i].window.is_none()
            && a == Slot::Inventory(self.hand_slot(i, Hand::Main) as u8)
            && b == Slot::Inventory(self.hand_slot(i, Hand::Off) as u8)
        {
            let uuid = self.players[i].profile.uuid.to_string();
            let mut stacks = vec![cb.clone(), ca.clone()];
            if self.occur_stacks("player_swap_hand_items", vec![uuid], &mut Vec::new(), &mut stacks) {
                self.reject_slots(i, &named);
                return;
            }
            let mut stacks = stacks.into_iter();
            swapped = Some((stacks.next().flatten(), stacks.next().flatten()));
        }
        if !self.inventory_event(i, InventoryOp::Swap { a, b }) || !self.may_use_inventory(i) {
            self.reject_slots(i, &named);
            return;
        }
        let Some((ca, cb)) = self.plan_swap(i, a, b) else {
            self.reject_slots(i, &named);
            return;
        };
        let (mut cb, mut ca) = match swapped {
            Some((main, off)) => (main, off),
            None => (cb, ca),
        };
        if ca.as_mut().is_some_and(|s| !self.finish_cartography(i, a, s))
            || cb.as_mut().is_some_and(|s| !self.finish_cartography(i, b, s))
        {
            self.reject_slots(i, &named);
            return;
        }
        self.slot_put(i, a, cb);
        self.slot_put(i, b, ca);
    }

    // ---- dragging ----

    /// Whether a finished drag is consistent with the true state: every slot exists and takes
    /// its stack, and the items taken from the cursor add up (creative clones are free).
    fn drag_valid(
        &self,
        i: usize,
        mode: u8,
        placements: &[(Slot, ItemStack)],
        cursor: &Option<ItemStack>,
    ) -> bool {
        let Some(Some(held)) = self.slot_get(i, Slot::Cursor) else {
            return false;
        };
        let creative = mode == 2;
        if mode > 2
            || (creative && self.players[i].game_mode != GameMode::Creative)
            || cursor.as_ref().is_some_and(|c| !c.stacks_with(&held) && !creative)
        {
            return false;
        }
        let mut seen: Vec<Slot> = Vec::new();
        let mut taken = 0u32;
        for (slot, new) in placements {
            if matches!(slot, Slot::Cursor | Slot::CraftResult)
                || seen.contains(slot)
                || !new.stacks_with(&held)
                || new.count == 0
                || new.count > self.open_slot_limit(i, *slot, new.item)
                || !self.accepts_open_slot(i, *slot, new)
            {
                return false;
            }
            seen.push(*slot);
            let Some(existing) = self.slot_get(i, *slot) else {
                return false;
            };
            if creative {
                if matches!(slot, Slot::Container(_))
                    && self.creative_container_slot(i, *slot, Some(new)).is_none()
                {
                    return false;
                }
                continue;
            }
            let before = match &existing {
                None => 0,
                Some(e) if e.stacks_with(&held) && e.count <= new.count => e.count,
                Some(_) => return false,
            };
            taken += u32::from(new.count - before);
        }
        creative
            || taken + u32::from(cursor.as_ref().map_or(0, |c| c.count)) == u32::from(held.count)
    }

    /// `ClientAction::DragItems`: a drag over several slots ends. Only the drag event fires (not
    /// one click event per slot, as in CraftBukkit); the cursor already shows what is left while
    /// listeners run, a veto restores it and answers the client with the true slots.
    pub(super) fn drag_items(
        &mut self,
        i: usize,
        mode: u8,
        placements: Vec<(Slot, ItemStack)>,
        cursor: Option<ItemStack>,
    ) {
        let named: Vec<Slot> = placements
            .iter()
            .map(|(slot, _)| *slot)
            .chain([Slot::Cursor])
            .collect();
        if !self.may_use_inventory(i) || !self.drag_valid(i, mode, &placements, &cursor) {
            self.reject_slots(i, &named);
            return;
        }
        let old_cursor = self.slot_get(i, Slot::Cursor).flatten();
        let mut cursor = cursor;
        if self.listening() {
            let window = self.players[i].open_container_id();
            self.slot_put(i, Slot::Cursor, cursor.clone());
            let mut nums = vec![f64::from(mode), placements.len() as f64];
            for (slot, _) in &placements {
                let (kind, index) = match slot {
                    Slot::Cursor => (0, 0),
                    Slot::Inventory(n) => (1, i32::from(*n)),
                    Slot::Craft(n) => (2, i32::from(*n)),
                    Slot::CraftResult => (3, 0),
                    Slot::Container(n) => (4, i32::from(*n)),
                };
                nums.push(f64::from(kind));
                nums.push(f64::from(index));
            }
            let mut stacks = vec![old_cursor.clone(), cursor.clone()];
            stacks.extend(placements.iter().map(|(_, stack)| Some(stack.clone())));
            let uuid = self.players[i].profile.uuid.to_string();
            let vetoed = self.occur_stacks("inventory_drag", vec![uuid], &mut nums, &mut stacks);
            // A listener that closed the window already got the cursor back.
            let moved = !self.may_use_inventory(i) || self.players[i].open_container_id() != window;
            if vetoed || moved {
                if !moved {
                    self.slot_put(i, Slot::Cursor, old_cursor);
                }
                self.reject_slots(i, &named);
                return;
            }
            cursor = stacks.get(1).cloned().flatten().and_then(|s| sanitize_stack(&s));
        }
        for (slot, stack) in placements {
            self.slot_put(i, slot, Some(stack));
        }
        self.slot_put(i, Slot::Cursor, cursor);
        if self.listening() {
            // `sendAllDataToRemote`: the client is told the result whatever the listener did.
            self.reject_slots(i, &named);
        }
    }

    // ---- throwing ----

    fn plan_drop(&self, i: usize, from: Slot, count: u8) -> Option<ItemStack> {
        let p = &self.players[i];
        if count == 0 || from == Slot::CraftResult || p.drops_this_tick >= super::MAX_DROPS_PER_TICK
        {
            return None;
        }
        let s = self.slot_get(i, from)??;
        if s.count < count || !self.station_may_take(i, from, count) {
            return None;
        }
        let mut thrown = s;
        thrown.count = count;
        Some(thrown)
    }

    pub(super) fn drop_items(&mut self, i: usize, from: Slot, count: u8) {
        if !self.may_use_inventory(i)
            || self.plan_drop(i, from, count).is_none()
            || !self.inventory_event(i, InventoryOp::Drop { from, count })
            || !self.may_use_inventory(i)
        {
            self.reject_slots(i, &[from]);
            return;
        }
        let Some(stack) = self.plan_drop(i, from, count) else {
            self.reject_slots(i, &[from]);
            return;
        };
        if !self.throw_with_event(i, stack) || !self.may_use_inventory(i) {
            self.reject_slots(i, &[from]);
            return;
        }
        // The extension may have changed the slot during the second event.
        let Some(stack) = self.plan_drop(i, from, count) else {
            self.reject_slots(i, &[from]);
            return;
        };
        let mut stack = stack;
        let dropped = (stack.item, stack.count);
        if !self.finish_cartography(i, from, &mut stack) || self.throw_stack(i, stack).is_none() {
            self.reject_slots(i, &[from]);
            return;
        }
        self.award_item_stat(
            i,
            super::stats::StatType::Dropped,
            dropped.0,
            i32::from(dropped.1),
        );
        self.award_custom(i, "drop", 1);
        self.players[i].drops_this_tick += 1;
        let mut rest = self.slot_get(i, from).flatten();
        if let Some(s) = &mut rest {
            s.count -= count;
            if s.count == 0 {
                rest = None;
            }
        }
        self.slot_put(i, from, rest);
    }

    // ---- creative ----

    pub(super) fn creative_set_slot(&mut self, i: usize, slot: Slot, item: Option<ItemStack>) {
        let item = match item {
            None => None,
            Some(stack) => match sanitize_stack(&stack) {
                Some(s) => Some(s),
                None => {
                    self.reject_slots(i, &[slot]);
                    return;
                }
            },
        };
        let allowed = |g: &Game| {
            let p = &g.players[i];
            !p.closing
                && !p.dead
                && p.loaded
                && p.game_mode == GameMode::Creative
                && (matches!(slot, Slot::Cursor)
                    || matches!(slot, Slot::Inventory(s) if s < INVENTORY_SLOTS)
                    || matches!(slot, Slot::Craft(n) if n < p.grid_slots())
                    || g.creative_container_slot(i, slot, item.as_ref()).is_some())
        };
        if !allowed(self)
            || !self.inventory_event(
                i,
                InventoryOp::CreativeSet {
                    slot,
                    item: item.clone(),
                },
            )
            || !allowed(self)
        {
            self.reject_slots(i, &[slot]);
            return;
        }
        match slot {
            Slot::Container(n) => {
                if let Some(id) = self.players[i].open_container_id() {
                    self.set_container_item(id, n, item);
                    if self.containers.stations.contains_key(&id) {
                        self.station_changed(i);
                    }
                }
            }
            _ => self.players[i].put_slot(slot, item),
        }
    }

    /// The window and slot a creative set of `Slot::Container(n)` reaches: a slot of the open
    /// window that takes `item` (`Slot.mayPlace`, the slot limit; the result slot never does).
    fn creative_container_slot(
        &self,
        i: usize,
        slot: Slot,
        item: Option<&ItemStack>,
    ) -> Option<()> {
        let Slot::Container(n) = slot else {
            return None;
        };
        let id = self.players[i].open_container_id()?;
        let slots = self.container_slots(id)?;
        if usize::from(n) >= slots.len() {
            return None;
        }
        if let Some((_, kind)) = self.open_station_id(i)
            && kind.result_slot() == Some(n)
        {
            return None;
        }
        if let Some(stack) = item
            && (!self.accepts_open_slot(i, slot, stack)
                || stack.count > self.open_slot_limit(i, slot, stack.item))
        {
            return None;
        }
        Some(())
    }

    pub(super) fn creative_drop(&mut self, i: usize, stack: ItemStack) {
        let p = &self.players[i];
        if p.closing
            || p.dead
            || !p.loaded
            || p.game_mode != GameMode::Creative
            || p.drops_this_tick >= super::MAX_DROPS_PER_TICK
        {
            return;
        }
        let Some(stack) = sanitize_stack(&stack) else {
            return;
        };
        if !self.throw_with_event(i, stack.clone()) {
            return;
        }
        if !self.players[i].dead && self.players[i].game_mode == GameMode::Creative {
            self.players[i].drops_this_tick += 1;
            let dropped = (stack.item, stack.count);
            if self.throw_stack(i, stack).is_some() {
                self.award_item_stat(
                    i,
                    super::stats::StatType::Dropped,
                    dropped.0,
                    i32::from(dropped.1),
                );
                self.award_custom(i, "drop", 1);
            }
        }
    }

    // ---- crafting ----

    pub(super) fn craft(&mut self, i: usize, times: u8, to: Option<Slot>) {
        let reject = |g: &mut Game| {
            let mut slots = vec![Slot::CraftResult, Slot::Cursor];
            slots.extend(to);
            slots.extend((0..g.players[i].grid_slots()).map(Slot::Craft));
            g.reject_slots(i, &slots);
        };
        let Some((first, _)) =
            plan_craft(&self.players[i], times, to).filter(|_| self.may_use_inventory(i))
        else {
            reject(self);
            return;
        };
        // `PrepareItemCraftEvent` blanked the result: the recipe is blocked.
        self.flush_slots(i);
        if self.players[i].craft_result.is_none() {
            reject(self);
            return;
        }
        let op = InventoryOp::Craft {
            times,
            to,
            result: first.each.clone(),
        };
        if !self.inventory_event(i, op) || !self.may_use_inventory(i) {
            reject(self);
            return;
        }
        // The grid may have changed while the extension ran.
        let Some((plan, crafted)) = plan_craft(&self.players[i], times, to) else {
            reject(self);
            return;
        };
        if plan.each != first.each || plan.recipe != first.recipe {
            reject(self);
            return;
        }
        tracing::trace!(crafted, "crafted");
        let ingredients: Vec<ItemStack> = self.players[i].craft.iter().flatten().cloned().collect();
        let recipe = recipes::get(plan.recipe).map(|r| r.name.to_owned());
        let p = &mut self.players[i];
        for slot in 0..INVENTORY_SLOTS {
            p.put_slot(
                Slot::Inventory(slot),
                plan.inventory[usize::from(slot)].clone(),
            );
        }
        p.put_slot(Slot::Cursor, plan.cursor);
        for (n, cell) in plan.craft.into_iter().enumerate() {
            p.put_slot(Slot::Craft(n as u8), cell);
        }
        for stack in plan.drops {
            self.throw_stack(i, stack);
        }
        self.award_item_stat(
            i,
            super::stats::StatType::Crafted,
            plan.each.item,
            i32::from(plan.each.count) * crafted as i32,
        );
        self.trigger_recipe_crafted(i, recipe, ingredients);
    }

    /// `ResultSlot.checkTakeAchievements`: `recipe_crafted`.
    fn trigger_recipe_crafted(&mut self, i: usize, recipe: Option<String>, ingredients: Vec<ItemStack>) {
        let ctx = super::triggers::Ctx {
            recipe,
            ingredients,
            ..Default::default()
        };
        self.fire_trigger(i, "recipe_crafted", &ctx);
    }

    pub(super) fn craft_recipe(
        &mut self,
        i: usize,
        request: &crate::crafting::CraftRequest,
    ) -> bool {
        let plan = |game: &Game| {
            if !game.may_use_inventory(i)
                || matches!(game.players[i].window, Some(Window::Generic { .. }))
            {
                return None;
            }
            request.plan(game.players[i].grid_width(), |s| {
                game.slot_get(i, s).flatten()
            })
        };
        let reject = |game: &mut Game| {
            let slots: Vec<_> = request
                .inputs
                .iter()
                .chain(&request.outputs)
                .map(|s| s.slot)
                .chain([Slot::CraftResult])
                .collect();
            game.reject_slots(i, &slots);
        };
        let Some(recipe) = recipes::get(request.recipe) else {
            reject(self);
            return false;
        };
        if plan(self).is_none() {
            reject(self);
            return false;
        }
        let op = InventoryOp::Craft {
            times: request.times,
            to: request
                .outputs
                .first()
                .map(|o| o.slot)
                .filter(|_| request.outputs.len() == 1),
            result: ItemStack::new(recipe.result_item, recipe.result_count),
        };
        if !self.inventory_event(i, op) {
            reject(self);
            return false;
        }
        let Some(result) = plan(self) else {
            reject(self);
            return false;
        };
        let ingredients: Vec<ItemStack> = request
            .inputs
            .iter()
            .filter_map(|s| self.slot_get(i, s.slot).flatten())
            .collect();
        for (slot, stack) in result.slots {
            self.slot_put(i, slot, stack);
        }
        for remainder in result.remainders {
            let mut left = add_to_main(&mut self.players[i], remainder.clone());
            while left > 0 {
                let count = left.min(max_stack_size(remainder.item));
                self.throw_stack(i, ItemStack::new(remainder.item, count));
                left -= count;
            }
        }
        self.award_item_stat(
            i,
            super::stats::StatType::Crafted,
            recipe.result_item,
            i32::from(recipe.result_count) * i32::from(request.times),
        );
        self.trigger_recipe_crafted(i, Some(recipe.name.to_owned()), ingredients);
        true
    }

    // ---- windows ----

    /// Puts the cursor stack and the crafting grid (2 x 2 or 3 x 3) back into the inventory;
    /// what does not fit is thrown.
    pub(super) fn return_transient_items(&mut self, i: usize) {
        let mut stacks: Vec<ItemStack> = Vec::new();
        let p = &mut self.players[i];
        stacks.extend(p.cursor.clone());
        p.put_slot(Slot::Cursor, None);
        for n in 0..p.grid_slots() {
            stacks.extend(p.craft[usize::from(n)].clone());
            p.put_slot(Slot::Craft(n), None);
        }
        for stack in stacks {
            let left = add_to_main(&mut self.players[i], stack.clone());
            if left > 0 {
                let mut over = stack;
                over.count = left;
                if self.throw_stack(i, over).is_none() {
                    tracing::warn!(name = %self.players[i].profile.name,
                        "no room to return an item and nowhere to throw it; it is lost");
                }
            }
        }
    }

    // ---- held slot ----

    pub(super) fn client_set_held_slot(&mut self, i: usize, slot: u8) {
        let p = &mut self.players[i];
        if p.closing || !p.loaded {
            return;
        }
        let from = p.held;
        if slot >= HOTBAR_SLOTS {
            tracing::warn!(name = %p.profile.name, slot, "invalid held slot");
            p.send(ViewUpdate::HeldSlot(from));
            return;
        }
        if slot == from {
            return;
        }
        let mut event = Event::PlayerHeldSlot {
            player: p.profile.uuid,
            from,
            to: slot,
            cancelled: false,
        };
        self.fire(&mut event);
        let p = &mut self.players[i];
        let cancelled = matches!(
            event,
            Event::PlayerHeldSlot {
                cancelled: true,
                ..
            }
        );
        // Re-validate: the extension may have moved the selection itself.
        if cancelled || p.held != from || p.closing {
            let held = p.held;
            p.send(ViewUpdate::HeldSlot(held));
            return;
        }
        p.held = slot;
        p.attack_ticks = 0;
        if p.eating
            .as_ref()
            .is_some_and(|e| e.hand == crate::session::Hand::Main)
        {
            p.eating = None;
        }
        // Digging with another item restarts nothing in vanilla; the time check at the finish
        // uses the item held then.
    }

    // ---- extension API helpers ----

    /// Sets a slot on behalf of the extension. False if the slot does not exist, is the
    /// crafting result, or `item` is not a valid stack.
    pub(super) fn api_set_slot(&mut self, i: usize, slot: Slot, item: Option<ItemStack>) -> bool {
        let item = match item {
            None => None,
            Some(stack) => match sanitize_stack(&stack) {
                Some(s) => Some(s),
                None => return false,
            },
        };
        if slot == Slot::CraftResult || self.slot_get(i, slot).is_none() {
            return false;
        }
        let id = self.players[i].open_container_id();
        self.slot_put(i, slot, item);
        self.flush_slots(i);
        if let (Slot::Container(_), Some(id)) = (slot, id) {
            self.flush_viewers(id);
        }
        true
    }

    /// Adds a stack to the main inventory. `None` for an invalid stack, else the leftover.
    pub(super) fn api_give_item(&mut self, i: usize, stack: ItemStack) -> Option<u8> {
        let stack = sanitize_stack(&stack)?;
        let left = add_to_main(&mut self.players[i], stack);
        self.flush_slots(i);
        Some(left)
    }

    pub(super) fn pick_block(&mut self, i: usize, pos: composter_world::BlockPos) {
        let p = &self.players[i];
        if !p.loaded
            || !p.sent_chunks.contains(&pos.chunk())
            || !super::mining::within_reach(p.position, p.sneaking, pos)
        {
            return;
        }
        let Some(state) = self.block_at(pos) else {
            return;
        };
        let Some(item) = composter_blocks::pick_item(state) else {
            return;
        };
        self.pick_stack(i, ItemStack::new(item, 1));
    }

    pub(super) fn pick_entity(&mut self, i: usize, id: i32) {
        let p = &self.players[i];
        if !p.loaded || !p.visible.contains(&id) {
            return;
        }
        let Some(target) = self.mobs.get(&id) else {
            return;
        };
        let mut eye = p.position;
        eye.y += super::mining::eye_height(p.sneaking);
        let range = if p.game_mode == GameMode::Creative {
            8.0
        } else {
            6.0
        };
        if !super::combat::within_box_range(eye, target.bbox(), range) {
            return;
        }
        if let Some(item) = composter_data::entities::egg_for_mob(target.appearance().kind) {
            self.pick_stack(i, ItemStack::new(item, 1));
        }
    }

    fn pick_stack(&mut self, i: usize, stack: ItemStack) {
        let p = &mut self.players[i];
        let contents = &p.inventory[..usize::from(MAIN_INVENTORY_SLOTS)];
        let existing = contents
            .iter()
            .position(|s| s.as_ref().is_some_and(|s| s.stacks_with(&stack)));
        if let Some(slot) = existing.filter(|&n| n < usize::from(HOTBAR_SLOTS)) {
            self.select_picked_stack(i, slot as u8);
            return;
        }
        if existing.is_none() && p.game_mode != GameMode::Creative {
            return;
        }
        let slots = (0..HOTBAR_SLOTS).map(|n| (p.held + n) % HOTBAR_SLOTS);
        let selected = slots
            .clone()
            .find(|&n| contents[usize::from(n)].is_none())
            .or_else(|| {
                slots.clone().find(|&n| {
                    contents[usize::from(n)]
                        .as_ref()
                        .is_some_and(|s| s.meta.as_ref().is_none_or(|m| m.enchantments.is_empty()))
                })
            })
            .unwrap_or(p.held);
        let old = p.inventory[usize::from(selected)].clone();
        let next = existing
            .and_then(|n| p.inventory[n].clone())
            .unwrap_or(stack);
        if let Some(dest) = existing.or_else(|| {
            if old.is_some() {
                contents.iter().position(Option::is_none)
            } else {
                None
            }
        }) {
            p.put_slot(Slot::Inventory(dest as u8), old);
        }
        p.put_slot(Slot::Inventory(selected), Some(next));
        self.select_picked_stack(i, selected);
    }

    fn select_picked_stack(&mut self, i: usize, slot: u8) {
        self.api_set_held_slot(i, slot);
        let player = &mut self.players[i];
        if player.profile.edition == crate::session::Edition::Bedrock
            && let Some(stack) = &player.inventory[usize::from(slot)]
            && let Some(name) = items::name(stack.item)
        {
            let label = super::commands::display_name(name.strip_prefix("minecraft:").unwrap_or(name));
            player.send(ViewUpdate::PickedItem { slot, label });
        }
    }

    pub(super) fn api_set_held_slot(&mut self, i: usize, slot: u8) -> bool {
        if slot >= HOTBAR_SLOTS {
            return false;
        }
        let p = &mut self.players[i];
        if p.held != slot {
            p.held = slot;
            p.attack_ticks = 0;
            if p.eating
                .as_ref()
                .is_some_and(|e| e.hand == crate::session::Hand::Main)
            {
                p.eating = None;
            }
        }
        p.send(ViewUpdate::HeldSlot(slot));
        true
    }
}

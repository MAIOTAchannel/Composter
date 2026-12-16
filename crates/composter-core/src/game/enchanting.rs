//! The enchanting table: its bookshelves, the three offers of its menu and enchanting itself.
//!
//! The numbers follow `EnchantmentMenu`, `EnchantmentHelper`, `EnchantingTableBlock` and
//! `Player` of the reference:
//! - A bookshelf counts when it stands on the ring two blocks around the table (one and two
//!   blocks high, edges and corners included) and the block between it and the table is
//!   `replaceable` (`isValidBookShelf`). At most 15 count.
//! - The menu seeds a `LegacyRandomSource` with the player's enchantment seed (`XpSeed`):
//!   slot costs are `max(sel / 3, 1)`, `sel * 2 / 3 + 1`, `max(sel, bookshelves * 2)` with
//!   `sel = nextInt(8) + 1 + bookshelves / 2 + nextInt(bookshelves + 1)`; a cost below
//!   `slot + 1` becomes 0. The hint of a slot is a random entry of the list the slot would
//!   enchant with (`seed + slot` as the seed of that list).
//! - The list: the cost grows by the item's enchantability (two draws), is spread by up to
//!   15 %, every `in_enchanting_table` enchantment whose primary items include the item (any
//!   enchantment for a book) offers its highest level whose cost range holds the value; one
//!   is picked by weight, then more while `nextInt(50) <= value` (halving it, dropping the
//!   incompatible ones). A book loses one random entry when it got more than one.
//! - Enchanting costs `slot + 1` lapis and levels (neither in creative mode; the levels are
//!   taken regardless and can reset the bar), changes the item (a book becomes an enchanted
//!   book with `stored_enchantments`) and rolls a new enchantment seed.

use std::sync::Arc;

use composter_data::{blocks, enchantments, items, tags};
use composter_world::BlockPos;

use super::Game;
use super::containers::Window;
use super::stations::StationKind;
use crate::session::{Enchantment, EnchantOption, GameMode, ItemStack, ViewUpdate};

/// `net.minecraft.world.level.levelgen.LegacyRandomSource` (`java.util.Random`).
#[derive(Debug, Clone)]
pub(crate) struct JavaRandom(i64);

impl composter_data::loot::LootRng for JavaRandom {
    fn next_int(&mut self, bound: u32) -> u32 {
        if bound == 0 {
            return 0;
        }
        self.next_int_bounded(bound as i32) as u32
    }

    fn next_float(&mut self) -> f32 {
        JavaRandom::next_float(self)
    }
}

const MASK: i64 = (1 << 48) - 1;

impl JavaRandom {
    pub fn new(seed: i64) -> Self {
        let mut r = Self(0);
        r.set_seed(seed);
        r
    }

    pub fn set_seed(&mut self, seed: i64) {
        self.0 = (seed ^ 0x5DEE_CE66D) & MASK;
    }

    fn next(&mut self, bits: u32) -> i32 {
        self.0 = (self.0.wrapping_mul(0x5DEE_CE66D).wrapping_add(11)) & MASK;
        (self.0 >> (48 - bits)) as i32
    }

    /// `nextInt(bound)` for `bound > 0`.
    pub fn next_int_bounded(&mut self, bound: i32) -> i32 {
        debug_assert!(bound > 0);
        if bound & (bound - 1) == 0 {
            return ((i64::from(bound) * i64::from(self.next(31))) >> 31) as i32;
        }
        loop {
            let sample = self.next(31);
            let modulo = sample % bound;
            if sample.wrapping_sub(modulo).wrapping_add(bound - 1) >= 0 {
                return modulo;
            }
        }
    }

    pub fn next_float(&mut self) -> f32 {
        self.next(24) as f32 * 5.960_464_5e-8
    }
}

/// Offsets of `EnchantingTableBlock.BOOKSHELF_OFFSETS`.
pub(crate) fn bookshelf_offsets() -> impl Iterator<Item = (i32, i32, i32)> {
    (0..=1).flat_map(|y| {
        (-2..=2).flat_map(move |z: i32| {
            (-2..=2)
                .filter(move |x: &i32| x.abs() == 2 || z.abs() == 2)
                .map(move |x| (x, y, z))
        })
    })
}

/// One of the three offers of the menu.
pub(crate) type Offer = EnchantOption;

pub(crate) const NO_OFFER: Offer = EnchantOption {
    cost: 0,
    enchantment: -1,
    level: -1,
};

/// `Item.isEnchantable`: has an enchantability and is not enchanted yet.
pub(crate) fn is_enchantable(stack: &ItemStack) -> bool {
    enchantments::enchantability(stack.item) > 0
        && stack
            .meta
            .as_ref()
            .is_none_or(|meta| meta.enchantments.is_empty())
}

fn is_book(stack: &ItemStack) -> bool {
    Some(stack.item) == items::id("minecraft:book")
}

/// `EnchantmentHelper.getEnchantmentCost`.
fn slot_cost(random: &mut JavaRandom, slot: i32, bookshelves: u32) -> i32 {
    let bookshelves = bookshelves.min(15) as i32;
    let selected = random.next_int_bounded(8) + 1 + (bookshelves >> 1)
        + random.next_int_bounded(bookshelves + 1);
    match slot {
        0 => (selected / 3).max(1),
        1 => selected * 2 / 3 + 1,
        _ => selected.max(bookshelves * 2),
    }
}

/// `WeightedRandom.getRandomItem` over `(id, level)` candidates.
fn pick_weighted(random: &mut JavaRandom, list: &[(u16, u8)]) -> Option<(u16, u8)> {
    let weight = |id: u16| {
        enchantments::rules(u32::from(id)).map_or(0, |r| i32::from(r.weight))
    };
    let total: i32 = list.iter().map(|(id, _)| weight(*id)).sum();
    if total <= 0 {
        return None;
    }
    let mut selection = random.next_int_bounded(total);
    for &(id, level) in list {
        selection -= weight(id);
        if selection < 0 {
            return Some((id, level));
        }
    }
    None
}

/// `EnchantmentHelper.getAvailableEnchantmentResults` over the enchanting table's tag.
fn available(value: i32, stack: &ItemStack) -> Vec<(u16, u8)> {
    let book = is_book(stack);
    let mut candidates: Vec<(u8, u32)> = (0..enchantments::COUNT)
        .filter_map(|id| {
            let rules = enchantments::rules(id)?;
            (rules.in_enchanting_table && (book || rules.is_primary(stack.item)))
                .then_some((rules.table_order, id))
        })
        .collect();
    candidates.sort_unstable();
    let mut out = Vec::new();
    for (_, id) in candidates {
        let (Some(rules), Some(max)) = (enchantments::rules(id), enchantments::max_level(id))
        else {
            continue;
        };
        for level in (1..=i32::from(max)).rev() {
            if value >= rules.min_cost_at(level) && value <= rules.max_cost_at(level) {
                out.push((id as u16, level as u8));
                break;
            }
        }
    }
    out
}

/// `EnchantmentHelper.selectEnchantment`.
pub(crate) fn select_enchantments(
    random: &mut JavaRandom,
    stack: &ItemStack,
    cost: i32,
) -> Vec<(u16, u8)> {
    let enchantability = i32::from(enchantments::enchantability(stack.item));
    if enchantability == 0 {
        return Vec::new();
    }
    let mut cost = cost
        + 1
        + random.next_int_bounded(enchantability / 4 + 1)
        + random.next_int_bounded(enchantability / 4 + 1);
    let span = (random.next_float() + random.next_float() - 1.0) * 0.15;
    let spread = cost as f32 + cost as f32 * span;
    cost = ((spread + 0.5).floor() as i32).max(1);
    let mut results = Vec::new();
    let mut pool = available(cost, stack);
    if pool.is_empty() {
        return results;
    }
    results.extend(pick_weighted(random, &pool));
    while random.next_int_bounded(50) <= cost {
        if let Some(&(last, _)) = results.last() {
            pool.retain(|&(id, _)| enchantments::compatible(u32::from(last), u32::from(id)));
        }
        if pool.is_empty() {
            break;
        }
        results.extend(pick_weighted(random, &pool));
        cost /= 2;
    }
    results
}

/// `EnchantmentMenu.getEnchantmentList` for `slot` (`seed + slot` seeds the random).
pub(crate) fn enchantment_list(
    random: &mut JavaRandom,
    stack: &ItemStack,
    seed: i32,
    slot: i32,
    cost: i32,
) -> Vec<(u16, u8)> {
    random.set_seed(i64::from(seed.wrapping_add(slot)));
    let mut list = select_enchantments(random, stack, cost);
    if is_book(stack) && list.len() > 1 {
        let drop = random.next_int_bounded(list.len() as i32) as usize;
        list.remove(drop);
    }
    list
}

/// The three offers of the menu for `stack` (`EnchantmentMenu.slotsChanged`).
pub(crate) fn offers(stack: &ItemStack, seed: i32, bookshelves: u32) -> [Offer; 3] {
    let mut out = [NO_OFFER; 3];
    if !is_enchantable(stack) {
        return out;
    }
    let mut random = JavaRandom::new(i64::from(seed));
    for (slot, offer) in out.iter_mut().enumerate() {
        offer.cost = slot_cost(&mut random, slot as i32, bookshelves);
        if offer.cost < slot as i32 + 1 {
            offer.cost = 0;
        }
    }
    for (slot, offer) in out.iter_mut().enumerate() {
        if offer.cost > 0 {
            let list = enchantment_list(&mut random, stack, seed, slot as i32, offer.cost);
            if !list.is_empty() {
                let (id, level) = list[random.next_int_bounded(list.len() as i32) as usize];
                offer.enchantment = i32::from(id);
                offer.level = i32::from(level);
            }
        }
    }
    out
}

/// What enchanting `stack` with `list` makes (`ItemStack.enchant` per entry; a book becomes an
/// enchanted book that stores them).
pub(crate) fn enchanted(stack: &ItemStack, list: &[(u16, u8)]) -> ItemStack {
    let mut out = stack.clone();
    let book = is_book(stack);
    if book && let Some(id) = items::id("minecraft:enchanted_book") {
        out.item = id;
    }
    let mut meta = out.meta.as_deref().cloned().unwrap_or_default();
    let target = if book {
        &mut meta.stored_enchantments
    } else {
        &mut meta.enchantments
    };
    for &(id, level) in list {
        match target.iter_mut().find(|e| e.id == id) {
            Some(existing) => existing.level = existing.level.max(level),
            None => target.push(Enchantment { id, level }),
        }
    }
    out.meta = Some(Arc::new(meta));
    out
}

/// The enchantments `stack` carries for crafting: an enchanted book's stored ones, else its own
/// (`EnchantmentHelper.getEnchantmentsForCrafting`).
pub(crate) fn crafting_enchants(stack: &ItemStack) -> Vec<Enchantment> {
    let Some(meta) = &stack.meta else {
        return Vec::new();
    };
    if Some(stack.item) == items::id("minecraft:enchanted_book") {
        meta.stored_enchantments.clone()
    } else {
        meta.enchantments.clone()
    }
}

/// `EnchantmentHelper.setEnchantments`.
pub(crate) fn set_crafting_enchants(stack: &mut ItemStack, list: Vec<Enchantment>) {
    let mut meta = stack.meta.as_deref().cloned().unwrap_or_default();
    if Some(stack.item) == items::id("minecraft:enchanted_book") {
        meta.stored_enchantments = list;
    } else {
        meta.enchantments = list;
    }
    stack.meta = super::grindstone::tidy(meta);
}

impl Game {
    /// How many bookshelves power the table at `pos` (`EnchantingTableBlock.isValidBookShelf`).
    pub(super) fn bookshelf_count(&self, pos: BlockPos) -> u32 {
        let at = |dx: i32, dy: i32, dz: i32| {
            self.block_at(BlockPos {
                x: pos.x + dx,
                y: pos.y + dy,
                z: pos.z + dz,
            })
        };
        bookshelf_offsets()
            .filter(|&(x, y, z)| {
                at(x, y, z).is_some_and(|s| blocks::name(s) == Some("minecraft:bookshelf"))
                    && at(x / 2, y, z / 2)
                        .is_some_and(|s| tags::block_has_tag(s, "minecraft:replaceable"))
            })
            .count() as u32
    }

    /// Recomputes the offers of player `i`'s enchanting window after any change of its slots
    /// and tells the client.
    pub(super) fn enchanting_changed(&mut self, i: usize, id: crate::extension::ContainerId) {
        let Some(station) = self.containers.stations.get(&id) else {
            return;
        };
        let (pos, seed) = (station.pos, station.seed);
        let item = self
            .container_slots(id)
            .and_then(|s| s.first().cloned().flatten());
        let mut offers = [NO_OFFER; 3];
        if let Some(stack) = item {
            let original_item = stack.clone();
            let bookshelves = self.bookshelf_count(pos);
            offers = self::offers(&stack, seed, bookshelves);
            let cancelled = !is_enchantable(&stack);
            let mut event = crate::extension::Event::PrepareItemEnchant {
                player: self.players[i].profile.uuid,
                pos,
                seed,
                item: stack,
                bookshelves,
                offers,
                cancelled,
            };
            self.fire(&mut event);
            if self.players[i].closing
                || !matches!(self.players[i].window, Some(Window::Generic { id: current, .. }) if current == id)
                || self.container_slots(id).and_then(|s| s.first()).and_then(Option::as_ref) != Some(&original_item)
            {
                return;
            }
            if let crate::extension::Event::PrepareItemEnchant {
                offers: changed,
                cancelled,
                ..
            } = event
            {
                offers = if cancelled { [NO_OFFER; 3] } else { changed };
            }
        }
        let Some(station) = self.containers.stations.get_mut(&id) else {
            return;
        };
        if station.offers != offers || !station.announced {
            station.offers = offers;
            station.announced = true;
            self.players[i].send(ViewUpdate::EnchantOptions { offers, seed });
        }
    }

    /// `ClientAction::MenuButton`: the player picked offer `button` (`clickMenuButton`).
    pub(super) fn enchant_button(&mut self, i: usize, button: u8) {
        let Some(Window::Generic { id, .. }) = self.players[i].window else {
            return;
        };
        let Some(station) = self.containers.stations.get(&id) else {
            return;
        };
        if station.kind != StationKind::Enchanting || button >= 3 || self.players[i].closing {
            return;
        }
        let (pos, seed, offer) = (station.pos, station.seed, station.offers[usize::from(button)]);
        let creative = self.players[i].game_mode == GameMode::Creative;
        let need = i32::from(button) + 1;
        let slots = self.container_slots(id).map(<[_]>::to_vec).unwrap_or_default();
        let (Some(Some(item)), lapis) = (slots.first(), slots.get(1).cloned().flatten()) else {
            return;
        };
        if !creative && lapis.as_ref().is_none_or(|l| i32::from(l.count) < need) {
            return;
        }
        let levels = self.players[i].xp.level;
        if offer.cost <= 0 || (!creative && (levels < need || levels < offer.cost)) {
            return;
        }
        let mut random = JavaRandom::new(0);
        let list = enchantment_list(&mut random, item, seed, i32::from(button), offer.cost);
        let cost = offer.cost;
        let mut event = crate::extension::Event::EnchantItem {
            player: self.players[i].profile.uuid,
            pos,
            button,
            hint: offer.enchantment,
            hint_level: offer.level,
            level_cost: need,
            offer_cost: cost,
            item: item.clone(),
            enchantments: list.iter().map(|&(id, level)| Enchantment { id, level }).collect(),
            cancelled: false,
        };
        self.fire(&mut event);
        let crate::extension::Event::EnchantItem { enchantments, offer_cost, cancelled, .. } = event else {
            return;
        };
        if cancelled || enchantments.is_empty() || self.players[i].closing
            || (!creative && self.players[i].xp.level < offer_cost.max(0))
            || !matches!(self.players[i].window, Some(Window::Generic { id: current, .. }) if current == id)
            || self.container_slots(id).is_none_or(|current| current != slots.as_slice())
        {
            return;
        }
        let changed: Vec<_> = enchantments.into_iter().map(|e| (e.id, e.level)).collect();
        let enchanted_item = enchanted(item, &changed);
        // `Player.onEnchantmentPerformed`: the levels go (and the bar resets below zero).
        let old_level = self.players[i].xp.level;
        let p = &mut self.players[i];
        p.xp.level -= need;
        if p.xp.level < 0 {
            p.xp.level = 0;
            p.xp.progress = 0.0;
            p.xp.total = 0;
        }
        p.xp_dirty = true;
        p.xp.seed = self.rng.next_u64() as i32;
        self.fire_level_change(i, old_level);
        // `EnchantmentMenu.clickMenuButton`.
        self.award_custom(i, "enchant_item", 1);
        let new_seed = self.players[i].xp.seed;
        if let Some(station) = self.containers.stations.get_mut(&id) {
            station.seed = new_seed;
        }
        self.set_container_item(id, 0, Some(enchanted_item));
        if !creative {
            let left = lapis.map(|mut l| {
                l.count -= need as u8;
                l
            });
            self.set_container_item(id, 1, left.filter(|l| l.count > 0));
        }
        self.enchanting_changed(i, id);
        {
            let done = self.container_slots(id).and_then(|s| s.first().cloned().flatten());
            self.fire_trigger(
                i,
                "enchanted_item",
                &super::triggers::Ctx {
                    item: done,
                    level: Some(need),
                    ..Default::default()
                },
            );
        }
        let pitch = self.rng.next_f32() * 0.1 + 0.9;
        self.block_sound(pos, "block.enchantment_table.use", 1.0, pitch, None);
        self.flush_slots(i);
    }
}

//! The grindstone: takes the enchantments off an item (curses stay), merges two like items and
//! pays experience for what it took away (`GrindstoneMenu`).
//!
//! - A slot takes only damageable or enchanted items. One item alone yields a copy without
//!   its non-curse enchantments (nothing when it had none), two stacks of the same item merge:
//!   durability `r1 + r2 + max * 5 / 100` left (capped at new), two equal unbreakable stackable
//!   items double into one stack, enchantments are upgraded together except that a curse is
//!   only carried over when the result has none yet. A merged or cleaned enchanted book with
//!   nothing left becomes a plain book.
//! - The result's `repair_cost` follows the number of remaining enchantments
//!   (`cost = cost * 2 + 1` for each).
//! - Taking the result gives `ceil(x / 2) + nextInt(ceil(x / 2))` points of experience where
//!   `x` is the sum of the minimum cost of every non-curse enchantment level that was on the
//!   inputs, dropped as orbs at the block.

use std::sync::Arc;

use composter_data::{enchantments, items};

use super::Game;
use super::enchanting::{crafting_enchants, set_crafting_enchants};
use super::stations::StationSlot;
use crate::extension::ContainerId;
use crate::session::{Enchantment, ItemMeta, ItemStack};

fn is_curse(id: u16) -> bool {
    enchantments::rules(u32::from(id)).is_some_and(|r| r.curse)
}

/// `EnchantmentHelper.hasAnyEnchantments`.
pub(crate) fn has_any_enchantments(stack: &ItemStack) -> bool {
    stack
        .meta
        .as_ref()
        .is_some_and(|m| !m.enchantments.is_empty() || !m.stored_enchantments.is_empty())
}

/// `GrindstoneMenu` input slots: `mayPlace`.
pub(crate) fn may_place(stack: &ItemStack) -> bool {
    items::max_damage(stack.item) > 0 || has_any_enchantments(stack)
}

/// `AnvilMenu.calculateIncreasedRepairCost`.
pub(crate) fn increased_repair_cost(base: u32) -> u32 {
    (u64::from(base) * 2 + 1).min(i32::MAX as u64) as u32
}

/// Experience value of the enchantments on `stack` (`getExperienceFromItem`).
fn experience_of(stack: &ItemStack) -> i32 {
    crafting_enchants(stack)
        .iter()
        .filter(|e| !is_curse(e.id))
        .filter_map(|e| {
            enchantments::rules(u32::from(e.id)).map(|r| r.min_cost_at(i32::from(e.level)))
        })
        .sum()
}

/// The base experience of taking a result made from these inputs.
pub(crate) fn experience(inputs: &[Option<ItemStack>]) -> i32 {
    inputs.iter().flatten().map(experience_of).sum()
}

fn removed_non_curses(mut item: ItemStack) -> ItemStack {
    let kept: Vec<Enchantment> = crafting_enchants(&item)
        .into_iter()
        .filter(|e| is_curse(e.id))
        .collect();
    // Always written, even for 0 (`item.set(REPAIR_COST, repairCost)`).
    let mut repair_cost = 0;
    for _ in &kept {
        repair_cost = increased_repair_cost(repair_cost);
    }
    let was_book = item.item == items::id("minecraft:enchanted_book").unwrap_or(u32::MAX);
    let empty = kept.is_empty();
    set_crafting_enchants(&mut item, kept);
    if was_book
        && empty
        && let Some(book) = items::id("minecraft:book")
    {
        item.item = book;
    }
    let mut meta = item.meta.as_deref().cloned().unwrap_or_default();
    meta.repair_cost = repair_cost;
    item.meta = tidy(meta);
    item
}

/// `None` for a meta with nothing in it (stacks never carry an all-default meta).
pub(crate) fn tidy(meta: ItemMeta) -> Option<Arc<ItemMeta>> {
    (meta != ItemMeta::default()).then(|| Arc::new(meta))
}

fn merged(input: &ItemStack, additional: &ItemStack) -> Option<ItemStack> {
    if input.item != additional.item {
        return None;
    }
    let max = i32::from(items::max_damage(input.item));
    let remaining = (max - i32::from(input.damage))
        + (max - i32::from(additional.damage))
        + max * 5 / 100;
    let mut count = 1;
    if max == 0 {
        if items::max_stack_size(input.item) < 2 || input != additional {
            return None;
        }
        count = 2;
    }
    let mut out = input.clone();
    out.count = count;
    if max > 0 {
        out.damage = (max - remaining).max(0) as u16;
    }
    let mut list = crafting_enchants(&out);
    for e in crafting_enchants(additional) {
        if is_curse(e.id) && list.iter().any(|x| x.id == e.id) {
            continue;
        }
        match list.iter_mut().find(|x| x.id == e.id) {
            Some(x) => x.level = x.level.max(e.level),
            None => list.push(e),
        }
    }
    set_crafting_enchants(&mut out, list);
    Some(removed_non_curses(out))
}

/// `GrindstoneMenu.computeResult`.
pub(crate) fn compute(input: Option<&ItemStack>, additional: Option<&ItemStack>) -> Option<ItemStack> {
    if input.is_none() && additional.is_none() {
        return None;
    }
    if input.is_some_and(|s| s.count > 1) || additional.is_some_and(|s| s.count > 1) {
        return None;
    }
    match (input, additional) {
        (Some(a), Some(b)) => merged(a, b),
        (Some(only), None) | (None, Some(only)) => {
            has_any_enchantments(only).then(|| removed_non_curses(only.clone()))
        }
        (None, None) => None,
    }
}

impl Game {
    pub(super) fn grindstone_changed(&mut self, _i: usize, id: ContainerId) {
        let Some(slots) = self.container_slots(id) else {
            return;
        };
        let mut result = compute(slots.first().and_then(Option::as_ref), slots.get(1).and_then(Option::as_ref));
        if self.listening() {
            // PrepareGrindstoneEvent: the plugin may replace (or clear) the result.
            let uuid = self.players[_i].profile.uuid.to_string();
            let mut stacks = vec![result.clone()];
            self.occur_stacks("prepare_grindstone", vec![uuid], &mut Vec::new(), &mut stacks);
            result = stacks.into_iter().next().flatten().and_then(|r| super::inventory::sanitize_stack(&r));
        }
        self.set_container_item(id, StationSlot::RESULT, result);
    }

    /// The result was taken: orbs for the removed enchantments, the inputs are gone.
    pub(super) fn grindstone_taken(&mut self, _i: usize, id: ContainerId) {
        let Some(station) = self.containers.stations.get(&id) else {
            return;
        };
        let pos = station.pos;
        let inputs: Vec<Option<ItemStack>> = self
            .container_slots(id)
            .map(|s| s.iter().take(2).cloned().collect())
            .unwrap_or_default();
        let amount = experience(&inputs);
        if amount > 0 {
            let half = (f64::from(amount) / 2.0).ceil() as i32;
            let total = half + self.rng.below(half as u32) as i32;
            self.award_experience(super::blocks::block_centre(pos), [0.0; 3], total);
        }
        self.block_sound(pos, "block.grindstone.use", 1.0, 1.0, None);
        self.set_container_item(id, 0, None);
        self.set_container_item(id, 1, None);
    }
}

//! The anvil (`AnvilMenu`, `AnvilBlock`): repairs with a material or a like item, combines
//! enchantments, renames, and charges levels with a growing prior work penalty.
//!
//! - Price: repairing with a material is 1 per material used (a quarter of the maximum
//!   durability each), repairing with a like item 2 and its enchantments are merged: same level
//!   becomes the next, otherwise the higher, capped at the maximum; each enchantment costs
//!   `anvil_cost * level` (halved, at least 1, from a book), an enchantment the item does not
//!   support (or that clashes with one it has, +1 each) is dropped, and nothing is made when
//!   none can be applied. A stack of more than one costs 40. Renaming costs 1 (also for
//!   clearing a name). To the price add the `repair_cost` of both items.
//! - 40 or more levels is "too expensive" in survival (no result); a pure rename is capped at
//!   39. The result's `repair_cost` becomes `2 * max(both) + 1`, unless it is a pure rename.
//! - Taking the result pays the levels (not in creative), uses up the material or the second
//!   item, and in survival the anvil is damaged with probability 12 %: anvil, chipped anvil,
//!   damaged anvil, destroyed. The sounds are `block.anvil.use` and `block.anvil.destroy`.

use composter_data::{blocks, enchantments, items};

use super::Game;
use super::containers::Window;
use super::enchanting::{crafting_enchants, set_crafting_enchants};
use super::grindstone::{increased_repair_cost, tidy};
use super::stations::StationSlot;
use crate::extension::{ContainerId, Event};
use crate::session::{Enchantment, GameMode, ItemStack, ViewUpdate};

/// `AnvilMenu.MAX_NAME_LENGTH`.
const MAX_NAME_LENGTH: usize = 50;

/// What `AnvilMenu.createResult` made of the inputs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Outcome {
    pub result: Option<ItemStack>,
    pub cost: i32,
    pub repair_count: u8,
    pub only_renaming: bool,
}

impl Outcome {
    fn nothing() -> Self {
        Self {
            result: None,
            cost: 0,
            repair_count: 0,
            only_renaming: false,
        }
    }
}

/// The name an item has without a custom name (`ItemStack.getItemName`): the registry name in
/// title case, which is the English translation for nearly every item.
pub(crate) fn default_item_name(item: u32) -> String {
    let name = items::name(item).unwrap_or("minecraft:air");
    name.strip_prefix("minecraft:")
        .unwrap_or(name)
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `ItemStack.getHoverName`.
fn hover_name(stack: &ItemStack) -> String {
    stack
        .meta
        .as_ref()
        .and_then(|m| m.custom_name.clone())
        .unwrap_or_else(|| default_item_name(stack.item))
}

/// `AnvilMenu.validateName`: control characters are dropped; longer than 50 is refused.
pub(crate) fn validate_name(name: &str) -> Option<String> {
    let filtered: String = name.chars().filter(|&c| c >= ' ' && c != '\u{7f}').collect();
    (filtered.encode_utf16().count() <= MAX_NAME_LENGTH).then_some(filtered)
}

fn is_blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

fn is_enchanted_book(stack: &ItemStack) -> bool {
    Some(stack.item) == items::id("minecraft:enchanted_book")
}

/// `AnvilMenu.createResult`. `infinite`: the player has infinite materials (creative).
#[cfg(test)]
pub(crate) fn compute(
    input: Option<&ItemStack>,
    addition: Option<&ItemStack>,
    name: Option<&str>,
    infinite: bool,
) -> Outcome {
    compute_with_maximum(input, addition, name, infinite, 40)
}

pub(super) fn compute_with_maximum(
    input: Option<&ItemStack>, addition: Option<&ItemStack>, name: Option<&str>,
    infinite: bool, maximum_cost: i32,
) -> Outcome {
    let Some(input) = input else {
        return Outcome::nothing();
    };
    let mut result = input.clone();
    let mut list: Vec<Enchantment> = crafting_enchants(input);
    let repair_of = |s: &ItemStack| s.meta.as_ref().map_or(0, |m| m.repair_cost);
    let tax = i64::from(repair_of(input)) + addition.map_or(0, |a| i64::from(repair_of(a)));
    let mut price = 0i32;
    let mut repair_count = 0u8;
    let max_damage = i32::from(items::max_damage(input.item));
    let damageable = max_damage > 0;
    if let Some(addition) = addition {
        let using_book = is_enchanted_book(addition)
            || addition
                .meta
                .as_ref()
                .is_some_and(|m| !m.stored_enchantments.is_empty());
        if damageable && enchantments::is_repair_material(input.item, addition.item) {
            let mut damage = i32::from(result.damage);
            let mut repair_amount = damage.min(max_damage / 4);
            if repair_amount <= 0 {
                return Outcome::nothing();
            }
            let mut count = 0u8;
            while repair_amount > 0 && count < addition.count {
                damage -= repair_amount;
                price += 1;
                repair_amount = damage.min(max_damage / 4);
                count += 1;
            }
            result.damage = damage as u16;
            repair_count = count;
        } else {
            if !using_book && (result.item != addition.item || !damageable) {
                return Outcome::nothing();
            }
            if damageable && !using_book {
                let remaining1 = max_damage - i32::from(input.damage);
                let remaining2 = i32::from(items::max_damage(addition.item))
                    - i32::from(addition.damage);
                let additional = remaining2 + max_damage * 12 / 100;
                let remaining = remaining1 + additional;
                let damage = (max_damage - remaining).max(0);
                if damage < i32::from(result.damage) {
                    result.damage = damage as u16;
                    price += 2;
                }
            }
            let mut any_compatible = false;
            let mut any_incompatible = false;
            for add in crafting_enchants(addition) {
                let id = u32::from(add.id);
                let current = list.iter().find(|e| e.id == add.id).map_or(0, |e| e.level);
                let mut level = if current == add.level {
                    add.level.saturating_add(1)
                } else {
                    add.level.max(current)
                };
                let Some(rules) = enchantments::rules(id) else {
                    continue;
                };
                let mut compatible = rules.supports(input.item);
                if infinite || is_enchanted_book(input) {
                    compatible = true;
                }
                for other in &list {
                    if other.id != add.id
                        && !enchantments::compatible(id, u32::from(other.id))
                    {
                        compatible = false;
                        price += 1;
                    }
                }
                if !compatible {
                    any_incompatible = true;
                    continue;
                }
                any_compatible = true;
                let max = enchantments::max_level(id).unwrap_or(1);
                level = level.min(max);
                match list.iter_mut().find(|e| e.id == add.id) {
                    Some(e) => e.level = level,
                    None => list.push(Enchantment { id: add.id, level }),
                }
                let mut fee = i32::from(rules.anvil_cost);
                if using_book {
                    fee = (fee / 2).max(1);
                }
                price += fee * i32::from(level);
                if input.count > 1 {
                    price = 40;
                }
            }
            if any_incompatible && !any_compatible {
                return Outcome::nothing();
            }
        }
    }
    let mut naming_cost = 0;
    let had_name = input.meta.as_ref().is_some_and(|m| m.custom_name.is_some());
    match name {
        Some(text) if !is_blank(text) => {
            if text != hover_name(input) {
                naming_cost = 1;
                price += 1;
                let mut meta = result.meta.as_deref().cloned().unwrap_or_default();
                meta.custom_name = Some(text.to_string());
                meta.custom_name_component = None;
                result.meta = Some(std::sync::Arc::new(meta));
            }
        }
        _ if had_name => {
            naming_cost = 1;
            price += 1;
            let mut meta = result.meta.as_deref().cloned().unwrap_or_default();
            meta.custom_name = None;
            result.meta = tidy(meta);
        }
        _ => {}
    }
    let mut cost = if price <= 0 {
        0
    } else {
        (tax + i64::from(price)).clamp(0, i64::from(i32::MAX)) as i32
    };
    let mut keep = price > 0;
    let mut only_renaming = false;
    if naming_cost == price && naming_cost > 0 {
        if cost >= maximum_cost {
            cost = maximum_cost.saturating_sub(1);
        }
        only_renaming = true;
    }
    if cost >= maximum_cost && !infinite {
        keep = false;
    }
    if keep {
        let add_repair = addition.map_or(0, repair_of);
        let mut base = repair_of(&result).max(add_repair);
        if naming_cost != price || naming_cost == 0 {
            base = increased_repair_cost(base);
        }
        set_crafting_enchants(&mut result, list);
        let mut meta = result.meta.as_deref().cloned().unwrap_or_default();
        meta.repair_cost = base;
        result.meta = tidy(meta);
    }
    Outcome {
        result: keep.then_some(result),
        cost,
        repair_count,
        only_renaming,
    }
}

/// `AnvilBlock.damage`: anvil, chipped, damaged, gone.
fn damaged_state(name: &str) -> Option<&'static str> {
    match name {
        "minecraft:anvil" => Some("minecraft:chipped_anvil"),
        "minecraft:chipped_anvil" => Some("minecraft:damaged_anvil"),
        _ => None,
    }
}

impl Game {
    /// Recomputes the result and the cost of player `i`'s anvil window.
    pub(super) fn anvil_changed(&mut self, i: usize, id: ContainerId) {
        let Some(station) = self.containers.stations.get(&id) else {
            return;
        };
        let name = station.name.clone();
        let maximum_cost = station.maximum_repair_cost;
        let creative = self.players[i].game_mode == GameMode::Creative;
        let slots = self.container_slots(id).map(<[_]>::to_vec).unwrap_or_default();
        let mut outcome = compute_with_maximum(
            slots.first().and_then(Option::as_ref),
            slots.get(1).and_then(Option::as_ref),
            name.as_deref(),
            creative,
            maximum_cost,
        );
        let mut event = Event::PrepareAnvil {
            player: self.players[i].profile.uuid,
            first: slots.first().cloned().flatten(),
            second: slots.get(1).cloned().flatten(),
            rename: name.clone(),
            result: outcome.result.clone(),
            cost: outcome.cost,
            repair_count: outcome.repair_count,
            maximum_cost,
        };
        self.fire(&mut event);
        let mut updated_maximum = maximum_cost;
        if let Event::PrepareAnvil { result, cost, repair_count, maximum_cost, .. } = event {
            outcome.result = result.and_then(|r| super::inventory::sanitize_stack(&r));
            outcome.cost = cost;
            outcome.repair_count = repair_count;
            updated_maximum = maximum_cost.max(1);
        }
        if self.players[i].closing
            || !matches!(self.players[i].window, Some(Window::Generic { id: current, .. }) if current == id)
        {
            return;
        }
        let input_changed = self.container_slots(id).is_none_or(|current| {
            current.first() != slots.first() || current.get(1) != slots.get(1)
        });
        let name_changed = self.containers.stations.get(&id).is_none_or(|s| s.name != name);
        if input_changed || name_changed {
            if let Some(station) = self.containers.stations.get_mut(&id) {
                station.cost = 0;
                station.cost_sent = Some(0);
                station.repair_count = 0;
                station.only_renaming = false;
            }
            self.set_container_item(id, StationSlot::RESULT, None);
            self.players[i].send(ViewUpdate::AnvilCost(0));
            self.flush_slots(i);
            return;
        }
        let Some(station) = self.containers.stations.get_mut(&id) else {
            return;
        };
        station.cost = outcome.cost;
        station.maximum_repair_cost = updated_maximum;
        station.repair_count = outcome.repair_count;
        station.only_renaming = outcome.only_renaming;
        let send = station.cost_sent != Some(outcome.cost);
        station.cost_sent = Some(outcome.cost);
        self.set_container_item(id, StationSlot::RESULT, outcome.result);
        if send {
            self.players[i].send(ViewUpdate::AnvilCost(outcome.cost));
        }
    }

    /// `ClientAction::RenameItem`: the text of the rename field changed.
    pub(super) fn anvil_rename(&mut self, i: usize, text: &str) {
        let Some((id, super::stations::StationKind::Anvil)) = self.open_station_id(i) else {
            return;
        };
        let Some(name) = validate_name(text) else {
            return;
        };
        let Some(station) = self.containers.stations.get_mut(&id) else {
            return;
        };
        if station.name.as_deref() == Some(name.as_str()) {
            return;
        }
        station.name = Some(name);
        self.anvil_changed(i, id);
        self.flush_slots(i);
    }

    /// `AnvilMenu.mayPickup`.
    pub(super) fn anvil_may_take(&self, i: usize, id: ContainerId) -> bool {
        let Some(station) = self.containers.stations.get(&id) else {
            return false;
        };
        station.cost >= 0
            && (self.players[i].game_mode == GameMode::Creative
                || self.players[i].xp.level >= station.cost)
    }

    /// `AnvilMenu.onTake`.
    pub(super) fn anvil_taken(&mut self, i: usize, id: ContainerId) {
        let Some(station) = self.containers.stations.get_mut(&id) else {
            return;
        };
        let (cost, repair_count, only_renaming, pos) = (
            station.cost,
            station.repair_count,
            station.only_renaming,
            station.pos,
        );
        station.cost = 0;
        let creative = self.players[i].game_mode == GameMode::Creative;
        if !creative {
            self.give_xp_levels(i, -cost);
        }
        if repair_count > 0 {
            let addition = self.container_slots(id).and_then(|s| s.get(1).cloned().flatten());
            let left = addition.filter(|a| a.count > repair_count).map(|mut a| {
                a.count -= repair_count;
                a
            });
            self.set_container_item(id, 1, left);
        } else if !only_renaming {
            self.set_container_item(id, 1, None);
        }
        self.set_container_item(id, 0, None);
        let state = self.block_at(pos);
        let name = state.and_then(blocks::name);
        let anvil = name.is_some_and(|n| n.ends_with("anvil"));
        if !creative && anvil && self.rng.next_f32() < 0.12 {
            let next = name.and_then(damaged_state);
            match (state, next) {
                (Some(state), Some(next)) => {
                    let props: Vec<_> = blocks::properties(state).collect();
                    if let Some(next) = blocks::state_from_properties(next, &props) {
                        self.apply_block_changes(
                            &[(pos, next)],
                            super::blocks::ContainerFate::Discard,
                        );
                    }
                    let pitch = self.anvil_pitch();
                    self.block_sound(pos, "block.anvil.use", 1.0, pitch, None);
                }
                _ => {
                    self.apply_block_changes(
                        &[(pos, composter_world::BlockState::AIR)],
                        super::blocks::ContainerFate::Discard,
                    );
                    let pitch = self.anvil_pitch();
                    self.block_sound(pos, "block.anvil.destroy", 1.0, pitch, None);
                }
            }
        } else {
            let pitch = self.anvil_pitch();
            self.block_sound(pos, "block.anvil.use", 1.0, pitch, None);
        }
    }

    fn anvil_pitch(&mut self) -> f32 {
        self.rng.next_f32() * 0.1 + 0.9
    }
}

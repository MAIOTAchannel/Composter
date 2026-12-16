//! EquipmentTable.slot_drop_chances is either a single chance or a per-slot map.
//! Only slots actually filled by the table inherit its settings. Store chances
//! alongside the equipment so they survive saves and changes of dimension.

use super::Game;
use crate::game::mobs::{Mob, mount_screen};
use crate::session::Position;
use composter_nbt::{Compound, Tag};

const SLOTS: [&str; 8] = [
    "mainhand", "offhand", "feet", "legs", "chest", "head", "body", "saddle",
];
const DEFAULT_CHANCE: f32 = 0.085;

fn chance(tag: Option<&Tag>) -> Option<f32> {
    let value = match tag? {
        Tag::Float(n) => *n,
        Tag::Double(n) => *n as f32,
        tag => super::number(Some(tag))? as f32,
    };
    (value.is_finite() && value >= 0.0).then_some(value)
}

impl Mob {
    pub(in crate::game) fn configure_drop_chance(&mut self, slot: &str, chances: Option<&Tag>) {
        if !SLOTS.contains(&slot) {
            return;
        }
        let supplied = match chances {
            Some(Tag::Compound(entries)) => chance(entries.get(slot)),
            tag => chance(tag),
        };
        let entries = self
            .common
            .extra
            .0
            .entry("drop_chances".to_owned())
            .or_insert_with(|| Tag::Compound(Compound::new()));
        if let Tag::Compound(entries) = entries {
            let current = chance(entries.get(slot)).unwrap_or(DEFAULT_CHANCE);
            entries.insert(slot, Tag::Float(supplied.unwrap_or(current)));
        }
    }
}

impl Game {
    /// Mob.dropCustomDeathLoot: chances above one preserve the item even without
    /// a player kill. A zero chance is final, before any Looting bonus.
    pub(in crate::game) fn drop_configured_equipment(
        &mut self,
        id: i32,
        at: Position,
        by_player: bool,
        looting: u8,
    ) {
        let Some(mob) = self.mobs.get(&id) else {
            return;
        };
        let Some(Tag::Compound(chances)) = mob.common.extra.get("drop_chances") else {
            return;
        };
        let mount = mount_screen::has_mount_screen(mob.name());
        let rates = SLOTS.map(|slot| chance(chances.get(slot)));
        for (slot, rate) in SLOTS.into_iter().zip(rates) {
            // Mount inventory was already handled by drop_mount_gear.
            if mount && matches!(slot, "saddle" | "body") {
                continue;
            }
            let Some(rate) = rate.filter(|c| *c > 0.0) else {
                continue;
            };
            let preserved = rate > 1.0;
            if !by_player && !preserved {
                continue;
            }
            let Some(mut stack) = self.mobs.get(&id).and_then(|m| m.equipment_stack(slot)) else {
                continue;
            };
            if crate::game::enchant_effects::vanishes(&stack)
                || self.rng.next_f32() >= rate + 0.01 * f32::from(looting)
            {
                continue;
            }
            let max = composter_data::items::max_damage(stack.item);
            if !preserved && max > 0 {
                let span = self.rng.below(u32::from(max.saturating_sub(3).max(1)));
                stack.damage = max - self.rng.below(1 + span) as u16;
            }
            let velocity = self.drop_velocity();
            self.drop_item_from(id, at, stack, velocity, 10);
            if let Some(mob) = self.mobs.get_mut(&id) {
                mob.set_equipment_stack(slot, None);
            }
        }
    }
}

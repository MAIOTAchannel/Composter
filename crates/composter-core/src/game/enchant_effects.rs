//! Enchantment effects on melee damage, knockback, protection and thorns.
//!
//! Follows the data pack's enchantment definitions of Java Edition 26.3: Sharpness adds
//! `1 + 0.5 * (level - 1)` damage, Smite and Bane of Arthropods add `2.5 * level` against their
//! mobs, Knockback adds `level` to the knockback (half a block per point), Protection and its
//! relatives add protection points that `CombatRules.getDamageAfterMagicAbsorb` caps at 20.

use composter_data::items::{self, EquipSlot};

use super::inventory::enchant_level;
use super::{Game, Player};
use crate::extension::DamageCause;
use crate::session::{CHEST_SLOT, FEET_SLOT, GameMode, HEAD_SLOT, ItemStack, LEGS_SLOT, Slot};

/// Mobs `#minecraft:sensitive_to_smite` covers.
const UNDEAD: &[&str] = &[
    "minecraft:zombie",
    "minecraft:husk",
    "minecraft:drowned",
    "minecraft:zombie_villager",
    "minecraft:zombified_piglin",
    "minecraft:zoglin",
    "minecraft:skeleton",
    "minecraft:stray",
    "minecraft:bogged",
    "minecraft:wither_skeleton",
    "minecraft:wither",
    "minecraft:phantom",
    "minecraft:skeleton_horse",
    "minecraft:zombie_horse",
];

/// Mobs `#minecraft:sensitive_to_bane_of_arthropods` covers.
const ARTHROPODS: &[&str] = &[
    "minecraft:spider",
    "minecraft:cave_spider",
    "minecraft:bee",
    "minecraft:silverfish",
    "minecraft:endermite",
];

/// Extra melee damage of `weapon` against a victim (`mob` is its entity type; `None` for a
/// player), before the attack cooldown scales it.
pub(super) fn melee_damage_bonus(weapon: &ItemStack, mob: Option<&str>) -> f32 {
    let mut bonus = 0.0f32;
    let sharpness = enchant_level(weapon, "minecraft:sharpness");
    if sharpness > 0 {
        bonus += 1.0 + 0.5 * f32::from(sharpness - 1);
    }
    if let Some(name) = mob {
        let smite = enchant_level(weapon, "minecraft:smite");
        if smite > 0 && UNDEAD.contains(&name) {
            bonus += 2.5 * f32::from(smite);
        }
        let bane = enchant_level(weapon, "minecraft:bane_of_arthropods");
        if bane > 0 && ARTHROPODS.contains(&name) {
            bonus += 2.5 * f32::from(bane);
        }
    }
    bonus
}

/// Extra knockback strength of the Knockback enchantment (`level` points, half a block each).
pub(super) fn knockback_bonus(weapon: &ItemStack) -> f64 {
    0.5 * f64::from(enchant_level(weapon, "minecraft:knockback"))
}

/// Protection points the armor of `p` gives against `cause`.
pub(super) fn protection_points(p: &Player, cause: DamageCause) -> f32 {
    if matches!(
        cause,
        DamageCause::Void | DamageCause::Kill | DamageCause::Custom
    ) {
        return 0.0;
    }
    let fall = matches!(cause, DamageCause::Fall | DamageCause::EnderPearl | DamageCause::Stalagmite);
    let projectile = matches!(cause, DamageCause::Projectile { .. });
    let fire = matches!(
        cause,
        DamageCause::Fire | DamageCause::OnFire | DamageCause::Lava | DamageCause::HotFloor
    );
    let blast = matches!(cause, DamageCause::Explosion);
    let mut points = 0.0f32;
    for (slot, expected) in ARMOR_SLOTS {
        let Some(stack) = &p.inventory[usize::from(slot)] else {
            continue;
        };
        if items::armor(stack.item).is_none_or(|a| a.slot != expected) {
            continue;
        }
        points += f32::from(enchant_level(stack, "minecraft:protection"));
        if fall {
            points += 3.0 * f32::from(enchant_level(stack, "minecraft:feather_falling"));
        }
        if projectile {
            points += 2.0 * f32::from(enchant_level(stack, "minecraft:projectile_protection"));
        }
        if fire {
            points += 2.0 * f32::from(enchant_level(stack, "minecraft:fire_protection"));
        }
        if blast {
            points += 2.0 * f32::from(enchant_level(stack, "minecraft:blast_protection"));
        }
    }
    points
}

pub(super) const ARMOR_SLOTS: [(u8, EquipSlot); 4] = [
    (FEET_SLOT, EquipSlot::Feet),
    (LEGS_SLOT, EquipSlot::Legs),
    (CHEST_SLOT, EquipSlot::Chest),
    (HEAD_SLOT, EquipSlot::Head),
];

/// `CombatRules.getDamageAfterMagicAbsorb`.
pub(super) fn after_protection(damage: f32, points: f32) -> f32 {
    damage * (1.0 - points.clamp(0.0, 20.0) / 25.0)
}

/// Fire Aspect: ticks of burning (4 seconds per level).
pub(super) fn fire_aspect_ticks(weapon: &ItemStack) -> i32 {
    80 * i32::from(enchant_level(weapon, "minecraft:fire_aspect"))
}

/// Whether `stack` carries Curse of Vanishing (`prevent_equipment_drop`).
pub(super) fn vanishes(stack: &ItemStack) -> bool {
    enchant_level(stack, "minecraft:vanishing_curse") > 0
}

/// Whether `item` is a netherite piece (it resists fire damage: `damage_resistant`).
fn fire_resistant(item: u32) -> bool {
    items::name(item).is_some_and(|n| n.starts_with("minecraft:netherite_"))
}

/// Chance that Unbreaking removes one point of wear: armor `2L / (5L + 5)`, other items
/// `L / (L + 1)` (the `item_damage` / `remove_binomial` effect of the data pack).
pub(super) fn unbreaking_removal(level: u8, armor: bool) -> f32 {
    let l = f32::from(level);
    if level == 0 {
        0.0
    } else if armor {
        (2.0 + 2.0 * (l - 1.0)) / (10.0 + 5.0 * (l - 1.0))
    } else {
        l / (l + 1.0)
    }
}

impl Game {
    /// Wear of one armor stack by `points` with Unbreaking (armor curve), in place. Returns the
    /// worn stack, or `None` when it broke.
    fn wear_armor_stack(&mut self, mut stack: ItemStack, points: u16) -> Option<ItemStack> {
        let max = items::max_damage(stack.item);
        let p = unbreaking_removal(enchant_level(&stack, "minecraft:unbreaking"), true);
        let mut worn = 0u16;
        for _ in 0..points {
            if self.rng.next_f32() >= p {
                worn += 1;
            }
        }
        stack.damage = stack.damage.saturating_add(worn);
        (max == 0 || stack.damage < max).then_some(stack)
    }

    /// `LivingEntity.doHurtEquipment`: armor takes `max(1, damage / 4)` points of wear each
    /// when the wearer is hurt (not in Creative, not unbreakable, netherite resists fire).
    pub(super) fn wear_armor(&mut self, i: usize, damage: f32, cause: DamageCause) {
        if damage <= 0.0 || self.players[i].game_mode == GameMode::Creative {
            return;
        }
        let points = (damage / 4.0).max(1.0) as u16;
        let fire = matches!(
            cause,
            DamageCause::Fire | DamageCause::OnFire | DamageCause::Lava | DamageCause::HotFloor
        );
        self.wear_equipment(i, points, fire, &ARMOR_SLOTS.map(|(slot, _)| slot));
    }

    /// Wears the armor in `slots` by `points`; `fire` spares netherite.
    fn wear_equipment(&mut self, i: usize, points: u16, fire: bool, slots: &[u8]) {
        for &slot in slots {
            let Some(stack) = self.players[i].inventory[usize::from(slot)].clone() else {
                continue;
            };
            let expected = ARMOR_SLOTS
                .iter()
                .find(|(s, _)| *s == slot)
                .map(|(_, e)| *e);
            if items::armor(stack.item).is_none_or(|a| Some(a.slot) != expected)
                || items::max_damage(stack.item) == 0
                || stack.meta.as_ref().is_some_and(|m| m.unbreakable)
                || (fire && fire_resistant(stack.item))
            {
                continue;
            }
            let before = stack.damage;
            let original = stack.clone();
            let Some(points) = self.item_damage_allowed(i, &stack, points) else {
                continue;
            };
            let result = self.wear_armor_stack(stack, points);
            let new_damage = result.as_ref().map_or(items::max_damage(original.item), |s| s.damage);
            self.trigger_item_durability(i, &original, new_damage);
            let broke = result.is_none();
            if broke {
                self.award_item_stat(i, super::stats::StatType::Broken, original.item, 1);
                self.item_broke(i, original);
            }
            if broke || result.as_ref().is_some_and(|s| s.damage != before) {
                self.players[i].put_slot(Slot::Inventory(slot), result);
            }
            if broke {
                let at = self.players[i].position;
                self.emit_sound("minecraft:entity.item.break", at, 0.8, 1.0);
            }
        }
    }

    /// Thorns on the armor of player `victim` hurts player `attacker` after a melee hit: every
    /// worn piece has a `15% * level` chance of dealing 1 to 5 damage (it ignores armor here).
    pub(super) fn apply_thorns(&mut self, victim: usize, attacker: usize) {
        let mut chance_rolls: Vec<(u8, f32)> = Vec::new();
        for (slot, expected) in ARMOR_SLOTS {
            if let Some(stack) = &self.players[victim].inventory[usize::from(slot)]
                && items::armor(stack.item).is_some_and(|a| a.slot == expected)
            {
                let level = enchant_level(stack, "minecraft:thorns");
                if level > 0 {
                    chance_rolls.push((slot, 0.15 * f32::from(level)));
                }
            }
        }
        for (slot, chance) in chance_rolls {
            if self.rng.next_f32() < chance {
                let amount = 1.0 + self.rng.below(5) as f32;
                // `Enchantment.doPostAttack` thorns: the attacker is hurt, and the piece that
                // thorned wears by 2 (`hurtAndBreak(2)` on the victim's equipment slot).
                if self.players[attacker].game_mode != GameMode::Creative {
                    self.damage_player(attacker, DamageCause::Custom, amount);
                }
                if self.players[victim].game_mode != GameMode::Creative {
                    self.wear_equipment(victim, 2, false, &[slot]);
                }
            }
        }
    }
}

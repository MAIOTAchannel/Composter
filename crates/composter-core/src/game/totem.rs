//! Death protection (`LivingEntity.checkTotemDeathProtection`, `DeathProtection`).
//!
//! A living entity that would die from damage that does not bypass invulnerability (so not
//! `/kill` and not the void) looks at its main hand, then its off hand, for a stack with the
//! `death_protection` component. The first one is used up (one item), the entity is left at 1
//! health, the component's death effects run and entity event 35 plays the totem animation (a
//! Bedrock actor event 65). A player also gets the `used_totem` trigger. The totem of undying
//! carries `DeathProtection.TOTEM_OF_UNDYING`: clear all effects, then regeneration II for 900
//! ticks, absorption II for 100 and fire resistance for 800.
//!
//! A stack may carry its own `minecraft:death_protection` component with `clear_all_effects` and
//! `apply_effects` (with a `probability`) death effects; `teleport_randomly` is not modelled.
//! Illagers (vindicators and evokers of a raid) hold the totem in their hands the same way.

use composter_data::{alchemy, items};
use composter_nbt::Tag;
use composter_world::EffectInstance;

use super::Game;
use super::effects::{Target, ids};
use crate::extension::{EntityRef, Event};
use crate::session::{EntityStatus, ItemStack, OFFHAND_SLOT, Slot};

const TOTEM: &str = "minecraft:totem_of_undying";

/// One `ConsumeEffect` of a death protection.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum DeathEffect {
    ClearAll,
    Apply {
        effects: Vec<EffectInstance>,
        probability: f32,
    },
}

/// `DeathProtection.TOTEM_OF_UNDYING`.
fn totem_protection() -> Vec<DeathEffect> {
    vec![
        DeathEffect::ClearAll,
        DeathEffect::Apply {
            effects: vec![
                EffectInstance::new(ids::REGENERATION, 900, 1),
                EffectInstance::new(ids::ABSORPTION, 100, 1),
                EffectInstance::new(ids::FIRE_RESISTANCE, 800, 0),
            ],
            probability: 1.0,
        },
    ]
}

/// The `death_protection` of a stack: its own component, else the totem's default.
pub(super) fn protection_of(stack: &ItemStack) -> Option<Vec<DeathEffect>> {
    if let Some(Tag::Compound(c)) = crate::components::get(stack, "minecraft:death_protection") {
        let mut out = Vec::new();
        if let Some(Tag::List(list)) = c.get("death_effects") {
            for entry in list.iter().filter_map(Tag::as_compound) {
                match entry.get_str("type").map(|t| t.trim_start_matches("minecraft:")) {
                    Some("clear_all_effects") => out.push(DeathEffect::ClearAll),
                    Some("apply_effects") => out.push(DeathEffect::Apply {
                        effects: alchemy::effects_from_nbt(entry.get("effects")),
                        probability: match entry.get("probability") {
                            Some(Tag::Float(f)) => *f,
                            Some(Tag::Double(d)) => *d as f32,
                            _ => 1.0,
                        },
                    }),
                    _ => {}
                }
            }
        }
        return Some(out);
    }
    (items::name(stack.item) == Some(TOTEM)).then(totem_protection)
}

impl Game {
    /// `checkTotemDeathProtection` for player `i` whose health reached 0. True if a totem saved
    /// the player (the caller then skips the death).
    pub(super) fn try_player_totem(&mut self, i: usize) -> bool {
        let uuid = self.players[i].profile.uuid;
        let main = usize::from(self.players[i].held);
        let slots = [main, usize::from(OFFHAND_SLOT)];
        let Some((slot, protection)) = slots.into_iter().find_map(|slot| {
            let stack = self.players[i].inventory[slot].as_ref()?;
            Some((slot, protection_of(stack)?))
        }) else {
            return false;
        };
        let mut event = Event::EntityResurrect {
            entity: EntityRef::Player(uuid),
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(event, Event::EntityResurrect { cancelled: true, .. }) {
            return false;
        }
        let Some(i) = self.player_index(uuid) else {
            return false;
        };
        let Some(used) = self.players[i].inventory[slot].clone() else {
            return false;
        };
        let mut left = used.clone();
        left.count -= 1;
        self.players[i].put_slot(Slot::Inventory(slot as u8), (left.count > 0).then_some(left));
        self.players[i].health = 1.0;
        self.apply_death_effects(Target::Player(i), &protection);
        self.sync_health(i);
        self.fire_trigger(
            i,
            "used_totem",
            &super::triggers::Ctx {
                item: Some(used),
                ..Default::default()
            },
        );
        self.send_entity_status(i, EntityStatus::TotemUse, true);
        true
    }

    /// `checkTotemDeathProtection` for a mob that held a totem when it would die. The totem is
    /// taken from the main hand first, then the off hand.
    pub(super) fn try_mob_totem(&mut self, id: i32) -> bool {
        let Some(mob) = self.mobs.get(&id) else {
            return false;
        };
        let Some((slot, protection)) = ["mainhand", "offhand"].into_iter().find_map(|slot| {
            let name = mob.equipment(slot)?;
            let stack = ItemStack::new(items::id(name)?, 1);
            Some((slot, protection_of(&stack)?))
        }) else {
            return false;
        };
        let mut event = Event::EntityResurrect {
            entity: EntityRef::Entity(id),
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(event, Event::EntityResurrect { cancelled: true, .. }) {
            return false;
        }
        let Some(mob) = self.mobs.get_mut(&id) else {
            return false;
        };
        if let Some(Tag::Compound(equipment)) = mob.common.extra.0.get_mut("equipment")
            && let Some(Tag::Compound(item)) = equipment.0.get_mut(slot)
        {
            match item.get("count") {
                Some(Tag::Int(n)) if *n > 1 => {
                    let n = *n - 1;
                    item.insert("count", n);
                }
                _ => {
                    equipment.0.remove(slot);
                }
            }
        }
        mob.health = 1.0;
        self.apply_death_effects(Target::Mob(id), &protection);
        self.mob_status(id, EntityStatus::TotemUse);
        true
    }

    /// `DeathProtection.applyEffects`.
    fn apply_death_effects(&mut self, target: Target, protection: &[DeathEffect]) {
        for effect in protection {
            match effect {
                DeathEffect::ClearAll => {
                    self.clear_effects(target);
                }
                DeathEffect::Apply {
                    effects,
                    probability,
                } => {
                    if *probability < 1.0 && self.rng.next_f32() >= *probability {
                        continue;
                    }
                    for e in effects {
                        self.add_effect(target, e.clone());
                    }
                }
            }
        }
    }
}

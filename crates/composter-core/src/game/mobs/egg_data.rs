//! 26.3 SpawnEggItem / TypedEntityData. Parse a small declarative subset
//! before allocating a mob. The egg item remains authoritative for species;
//! no wholesale load of supplied entity NBT, position, UUID or passengers.

use super::{Game, ItemStack, Mob, Position, Velocity, entities, wildlife};
use composter_nbt::{Compound, Tag};

#[derive(Default)]
struct EggData {
    name: Option<String>,
    visible: Option<bool>,
    persistent: Option<bool>,
    age: Option<i32>,
    locked: Option<bool>,
    health: Option<f32>,
    motion: Option<Velocity>,
}

impl EggData {
    fn read(data: &Compound, kind: u32) -> Result<Self, ()> {
        if data.get_str("id") != Some(entities::name(kind).ok_or(())?) {
            return Err(());
        }
        let mut out = Self::default();
        for (key, value) in &data.0 {
            match (key.as_str(), value) {
                ("id", _) => {}
                ("CustomName", Tag::String(s)) if s.len() <= 1024 => out.name = Some(s.clone()),
                ("CustomNameVisible", Tag::Byte(b @ (0 | 1))) => out.visible = Some(*b != 0),
                ("PersistenceRequired", Tag::Byte(b @ (0 | 1))) => out.persistent = Some(*b != 0),
                ("AgeLocked", Tag::Byte(b @ (0 | 1))) => out.locked = Some(*b != 0),
                ("Age", Tag::Int(age)) if *age != i32::MIN => out.age = Some(*age),
                ("Health", Tag::Float(h)) if h.is_finite() && *h > 0.0 => out.health = Some(*h),
                ("Motion", Tag::List(motion)) => {
                    let [Tag::Double(x), Tag::Double(y), Tag::Double(z)] = motion.as_slice() else {
                        return Err(());
                    };
                    if [x, y, z].iter().any(|n| !n.is_finite() || n.abs() > 10.0) {
                        return Err(());
                    }
                    out.motion = Some(Velocity { x: *x, y: *y, z: *z });
                }
                _ => return Err(()),
            }
        }
        Ok(out)
    }

    fn apply(self, mob: &mut Mob) -> Result<(), ()> {
        if self.age.is_some() || self.locked.is_some() {
            if mob.food().is_none()
                && !wildlife::ageable(mob.name)
                && !mob.npc.as_ref().is_some_and(|npc| npc.villager)
            {
                return Err(());
            }
            if let Some(age) = self.age {
                mob.prop_set_age(i64::from(age));
            }
            if let Some(locked) = self.locked {
                mob.set_flag("AgeLocked", locked);
            }
        }
        if let Some(health) = self.health {
            mob.health = health.min(mob.attributes.health);
        }
        if let Some(motion) = self.motion {
            mob.velocity = motion;
        }
        if let Some(name) = self.name {
            mob.apply_custom_name(Some(Tag::String(name)));
        }
        if let Some(visible) = self.visible {
            mob.common.set_custom_name_visible(visible);
        }
        if let Some(persistent) = self.persistent {
            mob.persistence_required = persistent;
        }
        mob.synced_appearance = mob.appearance();
        Ok(())
    }
}

impl Game {
    /// Err = invalid template (do not consume); Ok(None) = normal failed
    /// spawn/cancel, for which the dispenser and player policies differ.
    pub(in crate::game) fn spawn_egg_mob(
        &mut self,
        kind: u32,
        stack: &ItemStack,
        position: Position,
    ) -> Result<Option<i32>, ()> {
        if entities::spawn_egg(stack.item) != Some(kind)
            || crate::components::has(stack, "!minecraft:entity_data")
        {
            return Err(());
        }
        let Some(raw) = crate::components::get(stack, "minecraft:entity_data") else {
            return Ok(self.spawn_mob(kind, position));
        };
        let data = EggData::read(raw.as_compound().ok_or(())?, kind)?;
        let Some(id) = self.create_fresh_mob(kind, position) else {
            return Ok(None);
        };
        if data.apply(self.mobs.get_mut(&id).ok_or(())?).is_err() {
            self.mobs.remove(&id);
            return Err(());
        }
        let reason = self.spawn_reason.take();
        Ok(self.publish_mob_spawn(id, position, reason))
    }
}

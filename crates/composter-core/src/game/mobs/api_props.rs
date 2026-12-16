//! The species state behind the typed Bukkit entity interfaces (`Ageable`, `Animals`, `Tameable`, `Sittable`, `Wolf`,
//! `Cat`, `Creeper`, `Steerable`, `Villager`, `Bee`, `AbstractHorse`, `AbstractCubeMob`), read and written through
//! `CoreApi::ext_op` as `mob_prop <id> <key>` and `set_mob_prop <id> <key> <value>`. Every key reads or writes a field
//! the mob model already keeps (and saves); a key the species does not have is refused (`None`).

use composter_nbt::Tag;
use uuid::Uuid;

use super::pets::uuid_to_ints;
use super::{BABY_TICKS, Mob, behaviors};
use crate::game::Game;
use crate::game::trading::{self, PROFESSIONS, Profession};

fn int(a: &[String], i: usize) -> i64 {
    a.get(i).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn text(a: &[String], i: usize) -> &str {
    a.get(i).map(String::as_str).unwrap_or("")
}

fn one(v: impl ToString) -> Option<Vec<String>> {
    Some(vec![v.to_string()])
}

impl Mob {
    /// `AgeableMob.getAge`: negative while a baby (the ticks left), else the breeding cooldown.
    fn prop_age(&self) -> i64 {
        if self.baby_ticks > 0 { -i64::from(self.baby_ticks) } else { i64::from(self.breed_cooldown) }
    }

    pub(super) fn prop_set_age(&mut self, age: i64) {
        if age < 0 {
            self.baby_ticks = age.unsigned_abs().min(u64::from(u32::MAX)) as u32;
            self.breed_cooldown = 0;
        } else {
            self.baby_ticks = 0;
            self.breed_cooldown = age.min(i64::from(u32::MAX)) as u32;
        }
    }
}

impl Game {
    pub(in crate::game) fn mob_prop_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        let id = int(a, 0) as i32;
        let key = text(a, 1);
        if op == "mob_prop" {
            let m = self.mobs.get(&id)?;
            return match key {
                "age" => one(m.prop_age()),
                "age_lock" => one(i32::from(m.flag("AgeLocked"))),
                // `Entity.getCustomName` as plain text (nothing when unnamed) and `isCustomNameVisible`.
                "custom_name" => Some(m.common.custom_name().iter().map(crate::session::custom_name_text).collect()),
                "custom_name_visible" => one(i32::from(m.common.custom_name_visible())),
                "love" => one(m.love_ticks),
                "love_cause" => Some(m.love_cause.map(|u| u.to_string()).into_iter().collect()),
                "tamed" => one(i32::from(m.tamed())),
                "owner" => Some(m.owner().map(|u| u.to_string()).into_iter().collect()),
                "sitting" => one(i32::from(m.sitting())),
                "pet_variant" => one(format!("minecraft:{}", m.pet_appearance()?.variant)),
                "collar" => one(m.collar()),
                "saddle" => one(i32::from(m.saddled())),
                "domestication" => one(m.temper()),
                "slime_size" => (m.size > 0).then(|| vec![m.size.to_string()]),
                "powered" => one(i32::from(m.creeper?.powered)),
                "ignited" => one(i32::from(m.creeper?.ignited)),
                "max_fuse" => one(m.creeper?.max_swell),
                "fuse" => one(m.creeper?.swell),
                "radius" => one(m.creeper?.radius),
                "profession" => one(m.npc.as_ref().filter(|n| n.villager)?.profession.name()),
                "villager_type" => one(trading::villager_type_name(m.npc.as_ref().filter(|n| n.villager)?.vtype)),
                "villager_level" => one(m.npc.as_ref().filter(|n| n.villager)?.level),
                "villager_xp" => one(m.npc.as_ref().filter(|n| n.villager)?.xp),
                "nectar" if m.name == "minecraft:bee" => one(i32::from(m.flag("HasNectar"))),
                "stung" if m.name == "minecraft:bee" => one(i32::from(m.flag("HasStung"))),
                _ => None,
            };
        }
        let value = text(a, 2);
        let n = int(a, 2);
        let on = n != 0;
        let m = self.mobs.get_mut(&id)?;
        match key {
            "age" => m.prop_set_age(n),
            "age_lock" => m.set_flag("AgeLocked", on),
            "custom_name" => {
                m.apply_custom_name((!value.is_empty()).then(|| Tag::String(value.to_owned())));
            }
            "custom_name_visible" => m.common.set_custom_name_visible(on),
            "love" => m.love_ticks = n.clamp(0, i64::from(u32::MAX)) as u32,
            "love_cause" => {
                m.love_cause = match value {
                    "" => None,
                    s => Some(Uuid::parse_str(s).ok()?),
                }
            }
            "baby" => {
                // `Zombie.setBaby` and `Ageable.setBaby`: a baby with the full growing time, or an adult.
                if behaviors::is_zombie_kind(m.name) {
                    // A baby zombie never grows up: one standing tick that the mob loop does not count down.
                    if on {
                        m.make_baby_zombie();
                    } else if m.baby_ticks > 0 {
                        m.baby_ticks = 0;
                        m.attributes.speed /= 1.5;
                    }
                } else {
                    m.baby_ticks = if on { BABY_TICKS } else { 0 };
                }
                m.breed_cooldown = 0;
            }
            "tamed" => {
                m.set_flag("Tame", on);
                if !on {
                    m.common.extra.0.remove("Owner");
                }
            }
            "owner" => match value {
                "" => {
                    m.common.extra.0.remove("Owner");
                    m.set_flag("Tame", false);
                }
                s => {
                    let owner = Uuid::parse_str(s).ok()?;
                    m.common.extra.insert("Owner", Tag::IntArray(uuid_to_ints(owner)));
                    m.set_flag("Tame", true);
                }
            },
            "sitting" => m.set_flag("Sitting", on),
            "pet_variant" => {
                let key = super::pets::pet_variant(m.name, value)?;
                m.common.extra.insert("variant", format!("minecraft:{key}"));
            }
            "collar" => {
                m.common.extra.insert("CollarColor", Tag::Byte(n.clamp(0, 15) as i8));
            }
            "saddle" => {
                if on {
                    if !m.saddled() {
                        m.equip("saddle", "minecraft:saddle");
                    }
                } else if let Some(Tag::Compound(e)) = m.common.extra.0.get_mut("equipment") {
                    e.0.remove("saddle");
                }
            }
            "domestication" => {
                m.common.extra.insert("Temper", Tag::Int(n.clamp(0, 100) as i32));
            }
            "slime_size" => {
                if m.size == 0 {
                    return None;
                }
                m.set_slime_size(n.clamp(1, 127) as u8);
            }
            "powered" => m.creeper.as_mut()?.powered = on,
            "ignited" => m.creeper.as_mut()?.ignited = on,
            "max_fuse" => m.creeper.as_mut()?.max_swell = n.clamp(1, i64::from(i32::MAX)) as i32,
            "fuse" => m.creeper.as_mut()?.swell = n.clamp(0, i64::from(i32::MAX)) as i32,
            "radius" => m.creeper.as_mut()?.radius = n.clamp(0, 127) as i32,
            "profession" => {
                let p: Profession = Profession::from_name(value)?;
                debug_assert!(PROFESSIONS.contains(&p));
                m.npc.as_mut().filter(|n| n.villager)?.profession = p;
            }
            "villager_type" => m.npc.as_mut().filter(|n| n.villager)?.vtype = trading::villager_type_from_name(value)?,
            "villager_level" => {
                if !(1..=5).contains(&n) {
                    return None;
                }
                m.npc.as_mut().filter(|n| n.villager)?.level = n as i32;
            }
            "villager_xp" => {
                if n < 0 {
                    return None;
                }
                m.npc.as_mut().filter(|n| n.villager)?.xp = n.min(i64::from(i32::MAX)) as i32;
            }
            "nectar" if m.name == "minecraft:bee" => m.set_flag("HasNectar", on),
            "stung" if m.name == "minecraft:bee" => m.set_flag("HasStung", on),
            _ => return None,
        }
        if matches!(key, "collar" | "tamed" | "sitting" | "owner") {
            self.announce_tame(id);
        }
        Some(Vec::new())
    }
}


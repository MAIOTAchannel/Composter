//! The entity data behind the typed Bukkit entity interfaces (`ArmorStand`, `AbstractArrow`, `Firework`,
//! `AreaEffectCloud`, `Raider`, `Fox`, `Panda`, the `Display` family ...), read and written through `CoreApi::ext_op` as
//! `entity_data <id> <key>`, `set_entity_data <id> <key> <hex>` and `entity_data_keys <id>`.
//!
//! The value is a one-entry compound `{v: ...}` in network NBT, hex encoded; an empty value removes the key. Keys are the
//! vanilla NBT names of the entity (`Small`, `ShowArms`, `Pose`, `damage`, `pickup`, `Radius`, `LifeTime`, `Wave` ...).
//!
//! * **Typed state**: the keys of an armor stand, an arrow, a firework rocket and an area effect cloud read and write
//!   the fields the simulation and the client views use (a stand's `Small` changes its box and the `ArmorStand`
//!   metadata every observer gets; an arrow's `damage` is what it deals on impact).
//! * **Everything else** lives in the entity's `extra` compound, which is saved with the entity record (the anvil
//!   entity files) and shown by `/data get entity`, exactly like the keys a stored entity brings from a vanilla world.

use composter_nbt::{Compound, Tag};

use super::Game;
use super::armor_stand::DEFAULT_POSE;
use super::arrows::Pickup;
use super::hanging::Decor;
use super::structures::{hex, unhex};

fn text(a: &[String], i: usize) -> &str {
    a.get(i).map(String::as_str).unwrap_or("")
}

fn wrap(tag: Option<Tag>) -> Vec<String> {
    match tag {
        None => Vec::new(),
        Some(t) => {
            let mut bytes = Vec::new();
            if composter_nbt::write_network(&Tag::Compound(Compound::new().with("v", t)), &mut bytes).is_err() {
                return Vec::new();
            }
            vec![hex(&bytes)]
        }
    }
}

fn unwrap_value(h: &str) -> Option<Option<Tag>> {
    if h.is_empty() {
        return Some(None);
    }
    let bytes = unhex(h)?;
    let mut input = bytes.as_slice();
    let Tag::Compound(mut c) = composter_nbt::read_network(&mut input, composter_nbt::Limits::default()).ok()? else {
        return None;
    };
    Some(Some(c.0.remove("v")?))
}

fn number(tag: &Tag) -> Option<f64> {
    match tag {
        Tag::Byte(v) => Some(f64::from(*v)),
        Tag::Short(v) => Some(f64::from(*v)),
        Tag::Int(v) => Some(f64::from(*v)),
        Tag::Long(v) => Some(*v as f64),
        Tag::Float(v) => Some(f64::from(*v)),
        Tag::Double(v) => Some(*v),
        _ => None,
    }
}

const POSE_KEYS: [&str; 6] = ["Head", "Body", "LeftArm", "RightArm", "LeftLeg", "RightLeg"];

fn pose_tag(pose: &[[f32; 3]; 6]) -> Tag {
    let mut c = Compound::new();
    for (key, p) in POSE_KEYS.iter().zip(pose) {
        c.insert(*key, Tag::List(p.iter().map(|v| Tag::Float(*v)).collect()));
    }
    Tag::Compound(c)
}

fn pose_from(tag: &Tag) -> Option<[[f32; 3]; 6]> {
    let Tag::Compound(c) = tag else { return None };
    let mut pose = DEFAULT_POSE;
    for (slot, key) in POSE_KEYS.iter().enumerate() {
        if let Some(Tag::List(list)) = c.get(key) {
            let v: Vec<f64> = list.iter().filter_map(number).collect();
            let [x, y, z] = v[..] else { return None };
            pose[slot] = [x as f32, y as f32, z as f32];
        }
    }
    Some(pose)
}

impl Game {
    /// A typed key of the entity `id`: `Some(value)` when the entity keeps `key` in a field of its own.
    fn typed_entity_data(&self, id: i32, key: &str) -> Option<Option<Tag>> {
        let flag = |v: bool| Some(Some(Tag::Byte(i8::from(v))));
        if key.starts_with("mcs:panda_") {
            let Some(m) = self.mobs.get(&id).filter(|m| m.name == "minecraft:panda") else {
                return Some(None);
            };
            let s = &m.beh.fauna.panda;
            return match key {
                "mcs:panda_rolling" => flag(s.rolling),
                "mcs:panda_sneezing" => flag(s.sneezing),
                "mcs:panda_on_back" => flag(s.on_back),
                "mcs:panda_eating" => flag(s.eat_counter > 0),
                "mcs:panda_scared" => flag(self.panda_scared(id)),
                "mcs:panda_unhappy_ticks" => Some(Some(Tag::Int(s.unhappy_counter))),
                _ => Some(None),
            };
        }
        if let Some(stand) = self.hangings.get(&id).and_then(|h| h.stand()) {
            return match key {
                "Small" => flag(stand.small),
                "ShowArms" => flag(stand.show_arms),
                "NoBasePlate" => flag(stand.no_base_plate),
                "Marker" => flag(stand.marker),
                "Invisible" => flag(stand.invisible),
                "DisabledSlots" => Some(Some(Tag::Int(stand.disabled_slots))),
                "Pose" => Some(Some(pose_tag(&stand.pose))),
                _ => None,
            };
        }
        if let Some(shot) = self.projectiles.get(&id).and_then(|p| p.shot.as_ref()) {
            return match key {
                "damage" => Some(Some(Tag::Double(shot.base_damage))),
                "pickup" => Some(Some(Tag::Byte(match shot.pickup {
                    Pickup::Disallowed => 0,
                    Pickup::Allowed => 1,
                    Pickup::CreativeOnly => 2,
                }))),
                "crit" => flag(shot.crit),
                "PierceLevel" => Some(Some(Tag::Byte(shot.pierce as i8))),
                _ => None,
            };
        }
        if let Some(fw) = self.projectiles.get(&id).and_then(|p| p.firework.as_ref()) {
            return match key {
                "Life" => Some(Some(Tag::Int(fw.life as i32))),
                "LifeTime" => Some(Some(Tag::Int(fw.lifetime as i32))),
                _ => None,
            };
        }
        if let Some(cloud) = self.clouds.iter().find(|c| c.id == id) {
            return match key {
                "Radius" => Some(Some(Tag::Float(cloud.radius))),
                "RadiusPerTick" => Some(Some(Tag::Float(cloud.radius_per_tick))),
                "RadiusOnUse" => Some(Some(Tag::Float(cloud.radius_on_use))),
                "DurationOnUse" => Some(Some(Tag::Int(cloud.duration_on_use))),
                "ReapplicationDelay" => Some(Some(Tag::Int(cloud.reapplication_delay))),
                "potion_contents" => Some(Some(crate::potion::to_nbt(&cloud.contents))),
                "Duration" => Some(Some(Tag::Int(cloud.duration))),
                "Age" => Some(Some(Tag::Int(cloud.age))),
                "WaitTime" => Some(Some(Tag::Int(cloud.wait))),
                "Color" => Some(Some(Tag::Int(cloud.color))),
                _ => None,
            };
        }
        None
    }

    /// Writes a typed key; `None` when `key` is not one of the entity's typed keys, `Some(false)` when the value is bad.
    fn set_typed_entity_data(&mut self, id: i32, key: &str, value: &Option<Tag>) -> Option<bool> {
        let as_bool = || value.as_ref().and_then(number).map(|v| v != 0.0);
        let as_f = || value.as_ref().and_then(number);
        if key.starts_with("mcs:panda_") {
            // Panda.roll/sneeze/setOnBack/eat operate on the live AI fields.
            // Never fall through to saved entity extras, even for a read-only key.
            let Some(m) = self.mobs.get_mut(&id).filter(|m| m.name == "minecraft:panda") else {
                return Some(false);
            };
            let Some(on) = as_bool() else { return Some(false) };
            let s = &mut m.beh.fauna.panda;
            match key {
                "mcs:panda_rolling" => s.rolling = on,
                "mcs:panda_sneezing" => {
                    s.sneezing = on;
                    if !on {
                        s.sneeze_counter = 0;
                    }
                }
                "mcs:panda_on_back" => s.on_back = on,
                "mcs:panda_eating" => s.eat_counter = i32::from(on),
                _ => return Some(false),
            }
            return Some(true);
        }
        if let Some(stand) = self.hangings.get_mut(&id).and_then(|h| match &mut h.decor {
            Decor::ArmorStand(s) => Some(s),
            _ => None,
        }) {
            return match key {
                "Small" | "ShowArms" | "NoBasePlate" | "Marker" | "Invisible" => {
                    let Some(on) = as_bool() else { return Some(false) };
                    match key {
                        "Small" => stand.small = on,
                        "ShowArms" => stand.show_arms = on,
                        "NoBasePlate" => stand.no_base_plate = on,
                        "Marker" => stand.marker = on,
                        _ => stand.invisible = on,
                    }
                    Some(true)
                }
                "DisabledSlots" => {
                    let Some(v) = as_f() else { return Some(false) };
                    stand.disabled_slots = v as i32;
                    Some(true)
                }
                "Pose" => {
                    let Some(pose) = value.as_ref().and_then(pose_from) else { return Some(false) };
                    stand.pose = pose;
                    Some(true)
                }
                _ => None,
            };
        }
        if let Some(shot) = self.projectiles.get_mut(&id).and_then(|p| p.shot.as_mut()) {
            return match key {
                "damage" => {
                    let Some(v) = as_f().filter(|v| v.is_finite() && *v >= 0.0) else { return Some(false) };
                    shot.base_damage = v;
                    Some(true)
                }
                "pickup" => {
                    shot.pickup = match as_f() {
                        Some(0.0) => Pickup::Disallowed,
                        Some(1.0) => Pickup::Allowed,
                        Some(2.0) => Pickup::CreativeOnly,
                        _ => return Some(false),
                    };
                    Some(true)
                }
                "crit" => {
                    let Some(on) = as_bool() else { return Some(false) };
                    shot.crit = on;
                    Some(true)
                }
                "PierceLevel" => {
                    let Some(v) = as_f() else { return Some(false) };
                    shot.pierce = v.clamp(0.0, 127.0) as u8;
                    Some(true)
                }
                _ => None,
            };
        }
        if let Some(fw) = self.projectiles.get_mut(&id).and_then(|p| p.firework.as_mut()) {
            return match key {
                "Life" | "LifeTime" => {
                    let Some(v) = as_f().filter(|v| *v >= 0.0) else { return Some(false) };
                    if key == "Life" {
                        fw.life = v as u32;
                    } else {
                        fw.lifetime = v as u32;
                    }
                    Some(true)
                }
                _ => None,
            };
        }
        if let Some(cloud) = self.clouds.iter_mut().find(|c| c.id == id) {
            return match key {
                "potion_contents" => {
                    let contents = match value {
                        None => crate::potion::PotionContents::default(),
                        Some(tag) => {
                            let Some(contents) = crate::potion::parse(tag) else { return Some(false) };
                            if contents.potion.as_deref().is_some_and(|name| composter_data::alchemy::potion_by_name(name).is_none()) {
                                return Some(false);
                            }
                            contents
                        }
                    };
                    cloud.color = contents.color();
                    cloud.contents = contents;
                    Some(true)
                }
                "Radius" | "RadiusPerTick" | "RadiusOnUse" => {
                    let Some(v) = as_f().map(|v| v as f32).filter(|v| v.is_finite()) else { return Some(false) };
                    match key {
                        "Radius" => cloud.radius = v.clamp(0.0, 32.0),
                        "RadiusPerTick" => cloud.radius_per_tick = v,
                        _ => cloud.radius_on_use = v,
                    }
                    Some(true)
                }
                "Duration" | "Age" | "WaitTime" | "Color" | "DurationOnUse" | "ReapplicationDelay" => {
                    let Some(v) = as_f() else { return Some(false) };
                    let v = v as i32;
                    match key {
                        "Duration" => cloud.duration = v,
                        "Age" => cloud.age = v,
                        "WaitTime" => cloud.wait = v,
                        "DurationOnUse" => cloud.duration_on_use = v,
                        "ReapplicationDelay" => cloud.reapplication_delay = v,
                        _ => {
                            cloud.color = v & 0xFF_FFFF;
                            cloud.contents.custom_color = Some(cloud.color);
                        }
                    }
                    Some(true)
                }
                _ => None,
            };
        }
        None
    }

    /// `entity_data`, `set_entity_data` and `entity_data_keys`.
    pub(super) fn entity_data_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        let id: i32 = text(a, 0).parse().ok()?;
        let key = text(a, 1);
        match op {
            "entity_data_keys" => {
                let common = self.entity_common(id)?;
                Some(common.extra.0.keys().cloned().collect())
            }
            "entity_data" => {
                if let Some(typed) = self.typed_entity_data(id, key) {
                    return Some(wrap(typed));
                }
                Some(wrap(self.entity_common(id)?.extra.get(key).cloned()))
            }
            _ => {
                let value = unwrap_value(text(a, 2))?;
                self.entity_common(id)?;
                match self.set_typed_entity_data(id, key, &value) {
                    Some(true) => return Some(Vec::new()),
                    Some(false) => return None,
                    None => {}
                }
                let common = self.entity_common_mut(id)?;
                match value {
                    Some(tag) => {
                        common.extra.insert(key, tag);
                    }
                    None => {
                        common.extra.0.remove(key);
                    }
                }
                Some(Vec::new())
            }
        }
    }
}

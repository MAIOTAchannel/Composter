//! Entity types (`minecraft:entity_type` protocol ids) with their bounding box size
//! (`data/entities.bin`, magic `MCSN`: count `u32`, then name, width `f32`, height `f32`
//! per type in id order). Dimensions come from the game code (`EntityType.getWidth/getHeight`).

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::{Reader, u32_at};

static BLOB: &[u8] = include_bytes!("../data/entities.bin");

/// Number of entity types; valid ids are `0..COUNT`.
pub const COUNT: u32 = u32_at(BLOB, 8);

#[derive(Default)]
struct Table {
    list: Vec<(&'static str, f32, f32)>,
    ids: HashMap<&'static str, u32>,
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| parse().unwrap_or_default())
}

fn parse() -> Option<Table> {
    let mut r = Reader { data: BLOB, at: 0 };
    r.header(b"MCSN")?;
    let n = r.u32()?;
    let mut t = Table::default();
    for id in 0..n {
        let name = r.str()?;
        t.list.push((name, r.f32()?, r.f32()?));
        t.ids.insert(name, id);
    }
    Some(t)
}

/// Id of the entity type called `name` (e.g. `"minecraft:player"`).
pub fn id(name: &str) -> Option<u32> {
    table().ids.get(name).copied()
}

/// Registry name of entity type `id`.
pub fn name(id: u32) -> Option<&'static str> {
    table().list.get(id as usize).map(|e| e.0)
}

/// Bounding box width (x and z extent) in blocks.
pub fn width(id: u32) -> Option<f32> {
    table().list.get(id as usize).map(|e| e.1)
}

/// Bounding box height in blocks.
pub fn height(id: u32) -> Option<f32> {
    table().list.get(id as usize).map(|e| e.2)
}

/// Default attributes of a living Java entity (excluding player and armor stand).
#[derive(Debug, Clone, Copy)]
pub struct MobAttributes {
    pub health: f32,
    pub speed: f32,
    pub damage: f32,
    pub armor: f32,
}

#[derive(Default)]
struct MobTable {
    attributes: HashMap<u32, MobAttributes>,
    eggs: HashMap<u32, u32>,
}

fn mob_table() -> &'static MobTable {
    static MOBS: OnceLock<MobTable> = OnceLock::new();
    MOBS.get_or_init(|| {
        let mut table = MobTable::default();
        for row in include_str!("../data/mob_facts.tsv").lines() {
            let columns: Vec<_> = row.split('\t').collect();
            let [name, egg, health, speed, damage, armor] = columns.as_slice() else {
                panic!("invalid generated mob row {row}");
            };
            let kind = id(name).expect("generated mob type missing from registry");
            let parse = |value: &str| value.parse().expect("invalid generated mob attribute");
            table.attributes.insert(
                kind,
                MobAttributes {
                    health: parse(health),
                    speed: parse(speed),
                    damage: parse(damage),
                    armor: parse(armor),
                },
            );
            if *egg != "-" {
                let item =
                    crate::items::id(egg).expect("generated spawn egg missing from registry");
                table.eggs.insert(item, kind);
            }
        }
        table
    })
}

pub fn mob(id: u32) -> Option<MobAttributes> {
    mob_table().attributes.get(&id).copied()
}

pub fn spawn_egg(item: u32) -> Option<u32> {
    mob_table().eggs.get(&item).copied()
}

/// Item used when picking a living entity in the world.
pub fn egg_for_mob(kind: u32) -> Option<u32> {
    mob_table()
        .eggs
        .iter()
        .find_map(|(&egg, &entity)| (entity == kind).then_some(egg))
}

/// A known identifier for the same mob in both supported Bedrock registries.
/// Verified against Mojang's `mojang-entities.json` in the 1.26.60 and 1.26.70 samples.
pub fn bedrock_mob_name(id: u32) -> Option<&'static str> {
    mob(id)?;
    match name(id)? {
        "minecraft:giant" | "minecraft:illusioner" | "minecraft:mannequin" => None,
        "minecraft:evoker" => Some("minecraft:evocation_illager"),
        "minecraft:tropical_fish" => Some("minecraft:tropicalfish"),
        "minecraft:zombified_piglin" => Some("minecraft:zombie_pigman"),
        "minecraft:villager" => Some("minecraft:villager_v2"),
        "minecraft:zombie_villager" => Some("minecraft:zombie_villager_v2"),
        same => Some(same),
    }
}

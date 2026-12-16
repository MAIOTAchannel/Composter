//! Item registry (`minecraft:item`, protocol ids).

use std::collections::HashMap;
use std::sync::OnceLock;

use composter_world::BlockState;

use crate::{Reader, u32_at};

static BLOB: &[u8] = include_bytes!("../data/items.bin");

pub fn is_shulker_box(item: u32) -> bool {
    name(item).is_some_and(|name| name == "minecraft:shulker_box" || name.ends_with("_shulker_box"))
}

/// Number of items; valid protocol ids are `0..ITEM_COUNT`.
pub const ITEM_COUNT: u32 = u32_at(BLOB, 8);

struct Table {
    names: Vec<&'static str>,
    ids: HashMap<&'static str, u32>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        parse().unwrap_or_else(|| Table {
            names: Vec::new(),
            ids: HashMap::new(),
        })
    })
}

fn parse() -> Option<Table> {
    let mut r = Reader { data: BLOB, at: 0 };
    if r.take(4)? != b"MCSI" || r.u32()? != 1 {
        return None;
    }
    let count = r.u32()? as usize;
    let mut names = Vec::with_capacity(count);
    let mut ids = HashMap::with_capacity(count);
    for id in 0..count {
        let name = r.str()?;
        names.push(name);
        ids.insert(name, id as u32);
    }
    Some(Table { names, ids })
}

/// Registry name of the item with protocol id `item`.
pub fn name(item: u32) -> Option<&'static str> {
    table().names.get(item as usize).copied()
}

/// Protocol id of the item called `name`.
pub fn id(name: &str) -> Option<u32> {
    table().ids.get(name).copied()
}

/// Default state of the block with the same name as the item, if there is one.
pub fn block_state(item: u32) -> Option<BlockState> {
    crate::blocks::default_state(name(item)?)
}

pub use crate::block_class::{BlockItem, block_item};
pub use crate::item_data::{
    Armor, Attack, Consumable, ConsumeAnimation, EquipSlot, Food, Tool, ToolRule, armor, attack,
    consumable, equipment_slot, food, fuel_ticks, max_damage, max_stack_size, tool, use_remainder,
};

#[cfg(test)]
mod tests;

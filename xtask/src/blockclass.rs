//! `block_class.bin` (`MCSK`): the Java class chain of every block and the block items.
//!
//! Layout (little endian): `"MCSK"`, version `u32` (1), class count `u32`, class names
//! (`u8` length + UTF-8), block count `u32`, per block (registry order) a `u8` chain length
//! and that many `u16` class indexes (most derived class first), item record count `u32`,
//! then per block item (ordered by protocol id): item id `u32`, block id `u16`, wall block
//! id `u16` (`0xFFFF`: none), attachment direction `u8` (`0xFF`: none; otherwise 0..=5 for
//! down, up, north, south, west, east).

use std::collections::BTreeMap;

use crate::gamedata::Ctx;
use crate::{Result, read_json};

fn direction(name: &str) -> Result<u8> {
    ["down", "up", "north", "south", "west", "east"]
        .iter()
        .position(|d| *d == name)
        .map(|i| i as u8)
        .ok_or_else(|| format!("unknown direction {name}"))
}

pub fn block_class_blob(ctx: &Ctx) -> Result<Vec<u8>> {
    let json = read_json(&ctx.reference.join("dump").join("block_classes.json"))?;
    let blocks = json["blocks"]
        .as_array()
        .ok_or("no blocks in block_classes.json")?;
    let mut classes: Vec<String> = Vec::new();
    let mut class_ids: BTreeMap<String, u16> = BTreeMap::new();
    let mut chains: Vec<Vec<u16>> = Vec::new();
    for (index, b) in blocks.iter().enumerate() {
        let name = b["name"].as_str().ok_or("block without name")?;
        if ctx.blocks.id(name)? != index as u32 {
            return Err(format!("{name}: block order differs from the registry"));
        }
        let mut chain = Vec::new();
        for c in b["classes"].as_array().ok_or("block without classes")? {
            let c = c.as_str().ok_or("class name is not a string")?;
            let id = *class_ids.entry(c.to_string()).or_insert_with(|| {
                classes.push(c.to_string());
                (classes.len() - 1) as u16
            });
            chain.push(id);
        }
        chains.push(chain);
    }
    let mut items = BTreeMap::new();
    for i in json["items"]
        .as_array()
        .ok_or("no items in block_classes.json")?
    {
        let item = i["item"].as_str().ok_or("item without name")?;
        let item_id = ctx.items.id(item)?;
        let block = i["block"].as_str().ok_or("item without block")?;
        let block_id = ctx.blocks.id(block)?;
        let wall = match i["wall"].as_str() {
            Some(w) => ctx.blocks.id(w)? as u16,
            None => 0xFFFF,
        };
        let attach = match i["attach"].as_str() {
            Some(a) => direction(a)?,
            None => 0xFF,
        };
        items.insert(item_id, (block_id as u16, wall, attach));
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"MCSK");
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(classes.len() as u32).to_le_bytes());
    for c in &classes {
        out.push(u8::try_from(c.len()).map_err(|_| "class name too long")?);
        out.extend_from_slice(c.as_bytes());
    }
    out.extend_from_slice(&(chains.len() as u32).to_le_bytes());
    for chain in &chains {
        out.push(u8::try_from(chain.len()).map_err(|_| "class chain too long")?);
        for c in chain {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    out.extend_from_slice(&(items.len() as u32).to_le_bytes());
    for (item, (block, wall, attach)) in &items {
        out.extend_from_slice(&item.to_le_bytes());
        out.extend_from_slice(&block.to_le_bytes());
        out.extend_from_slice(&wall.to_le_bytes());
        out.push(*attach);
    }
    Ok(out)
}

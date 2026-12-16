//! `cargo xtask gen-data`: block state and item tables for `composter-data`.
//!
//! Output is two binary blobs (see `crates/composter-data/src/lib.rs` for the layout):
//! - `blocks.bin`: every block with its first state id, default state, and ordered
//!   property definitions. The properties of a state are *not* stored per state: state ids
//!   of one block enumerate the cartesian product of its property values (properties
//!   sorted by name, the last property varying fastest, values in the order listed by the
//!   report). The generator verifies this against every state of `blocks.json`.
//! - `items.bin`: item names indexed by protocol id.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::gamedata::{self, Ctx};
use crate::{Result, loot, read_json, recipes, workspace_root, write_bytes};

struct Block {
    name: String,
    first: u32,
    default_offset: u32,
    /// Sorted by property name; values in report order.
    props: Vec<(String, Vec<String>)>,
}

pub fn generate() -> Result<()> {
    let root = workspace_root();
    let reports = root.join(".reference").join("java-26.3").join("reports");
    if !reports.is_dir() {
        return Err(format!(
            "reference data not found at {}; see docs/ARCHITECTURE.md",
            reports.display()
        ));
    }
    let blocks_json = read_json(&reports.join("blocks.json"))?;
    let registries = read_json(&reports.join("registries.json"))?;
    let out_dir = root.join("crates").join("composter-data").join("data");
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
    write_bytes(&out_dir.join("blocks.bin"), &blocks_blob(&blocks_json)?)?;
    write_bytes(&out_dir.join("items.bin"), &items_blob(&registries)?)?;

    // Gameplay tables (need `cargo xtask dump` output and the extracted data pack).
    let mut ctx = Ctx::load(&root)?;
    write_bytes(
        &out_dir.join("block_data.bin"),
        &gamedata::block_blob(&ctx)?,
    )?;
    write_bytes(
        &out_dir.join("item_data.bin"),
        &gamedata::item_blob(&mut ctx)?,
    )?;
    write_bytes(
        &out_dir.join("block_class.bin"),
        &crate::blockclass::block_class_blob(&ctx)?,
    )?;
    write_bytes(&out_dir.join("entities.bin"), &gamedata::entity_blob(&ctx)?)?;
    write_bytes(
        &out_dir.join("enchantments.bin"),
        &gamedata::enchantment_blob(&ctx)?,
    )?;
    write_bytes(
        &out_dir.join("enchant_rules.bin"),
        &gamedata::enchant_rules_blob(&mut ctx)?,
    )?;
    let (loot, loot_report) = loot::loot_blob(&mut ctx)?;
    write_bytes(&out_dir.join("loot.bin"), &loot)?;
    let (recipes, recipe_report) = recipes::recipe_blob(&mut ctx)?;
    write_bytes(&out_dir.join("recipes.bin"), &recipes)?;
    // Last: the set pools grow while the tables above are encoded.
    write_bytes(&out_dir.join("sets.bin"), &gamedata::sets_blob(&ctx)?)?;
    print_reports(&loot_report, &recipe_report);
    println!("generated tables in {}", out_dir.display());
    Ok(())
}

fn blocks_blob(json: &Value) -> Result<Vec<u8>> {
    let object = json.as_object().ok_or("blocks.json is not an object")?;
    let mut blocks = Vec::new();
    for (name, entry) in object {
        let states = entry["states"]
            .as_array()
            .ok_or_else(|| format!("{name}: no states"))?;
        let mut props: Vec<(String, Vec<String>)> = Vec::new();
        if let Some(p) = entry.get("properties") {
            for (key, values) in p.as_object().ok_or("properties is not an object")? {
                let values = values
                    .as_array()
                    .ok_or("property values are not an array")?
                    .iter()
                    .map(|v| v.as_str().map(str::to_string).ok_or("non-string value"))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                props.push((key.clone(), values));
            }
        }
        props.sort_by(|a, b| a.0.cmp(&b.0));
        let ids: Vec<u32> = states
            .iter()
            .map(|s| s["id"].as_u64().map(|v| v as u32).ok_or("state without id"))
            .collect::<std::result::Result<_, _>>()?;
        let first = *ids
            .iter()
            .min()
            .ok_or_else(|| format!("{name}: no states"))?;
        let expected: usize = props.iter().map(|(_, v)| v.len()).product();
        if expected != states.len() {
            return Err(format!(
                "{name}: {} states, expected {expected}",
                states.len()
            ));
        }
        let mut default_offset = None;
        for state in states {
            let id = state["id"].as_u64().unwrap_or(0) as u32;
            // Recompute the id from the state's properties with the mixed-radix rule.
            let mut offset = 0u32;
            for (key, values) in &props {
                let value = state["properties"][key.as_str()]
                    .as_str()
                    .ok_or_else(|| format!("{name}: state {id} lacks {key}"))?;
                let digit = values
                    .iter()
                    .position(|v| v == value)
                    .ok_or_else(|| format!("{name}: bad value {value} for {key}"))?;
                offset = offset * values.len() as u32 + digit as u32;
            }
            if first + offset != id {
                return Err(format!(
                    "{name}: state id {id} does not follow the property enumeration order"
                ));
            }
            if state["default"].as_bool() == Some(true) {
                default_offset = Some(offset);
            }
        }
        blocks.push(Block {
            name: name.clone(),
            first,
            default_offset: default_offset.ok_or_else(|| format!("{name}: no default state"))?,
            props,
        });
    }
    blocks.sort_by_key(|b| b.first);
    let mut next = 0;
    for b in &blocks {
        if b.first != next {
            return Err(format!("{}: state ids are not contiguous", b.name));
        }
        let count: usize = b.props.iter().map(|(_, v)| v.len()).product();
        next += count as u32;
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"MCSB");
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(blocks.len() as u32).to_le_bytes());
    out.extend_from_slice(&next.to_le_bytes());
    for b in &blocks {
        push_str(&mut out, &b.name)?;
        out.extend_from_slice(&b.first.to_le_bytes());
        out.extend_from_slice(&b.default_offset.to_le_bytes());
        out.push(u8::try_from(b.props.len()).map_err(|_| "too many properties")?);
        for (key, values) in &b.props {
            push_str(&mut out, key)?;
            out.push(u8::try_from(values.len()).map_err(|_| "too many values")?);
            for v in values {
                push_str(&mut out, v)?;
            }
        }
    }
    Ok(out)
}

fn items_blob(registries: &Value) -> Result<Vec<u8>> {
    let entries = registries["minecraft:item"]["entries"]
        .as_object()
        .ok_or("minecraft:item has no entries")?;
    let mut by_id = BTreeMap::new();
    for (name, entry) in entries {
        let id = entry["protocol_id"]
            .as_u64()
            .ok_or_else(|| format!("{name}: no protocol_id"))? as u32;
        if by_id.insert(id, name.as_str()).is_some() {
            return Err(format!("duplicate item protocol id {id}"));
        }
    }
    for (expected, id) in by_id.keys().enumerate() {
        if *id as usize != expected {
            return Err("item protocol ids are not contiguous".to_string());
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"MCSI");
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(by_id.len() as u32).to_le_bytes());
    for name in by_id.values() {
        push_str(&mut out, name)?;
    }
    Ok(out)
}

fn push_str(out: &mut Vec<u8>, s: &str) -> Result<()> {
    out.push(u8::try_from(s.len()).map_err(|_| format!("string too long: {s}"))?);
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

fn print_reports(loot: &loot::Report, recipes: &recipes::Report) {
    println!(
        "loot: {} block tables ({} exact, {} approximate), {} shared-table blocks, {} blocks without a table",
        loot.tables, loot.exact, loot.approximate, loot.aliases, loot.blocks_without_table
    );
    for (what, n) in &loot.dropped {
        println!("  approximated in {n} tables: {what}");
    }
    println!(
        "recipes: {} shaped, {} shapeless, cooking {:?}, {} stonecutting, {} smithing",
        recipes.shaped, recipes.shapeless, recipes.cooking, recipes.stonecutting, recipes.smithing
    );
    for (ty, n) in &recipes.skipped {
        println!("  skipped recipe type {ty}: {n}");
    }
}

/// Writes only `enchant_rules.bin` (needs `reports/` and `data/` of the reference, not the dump).
pub fn generate_enchant_rules() -> Result<()> {
    let root = crate::workspace_root();
    let out_dir = root.join("crates").join("composter-data").join("data");
    let mut ctx = Ctx::load(&root)?;
    write_bytes(
        &out_dir.join("enchant_rules.bin"),
        &gamedata::enchant_rules_blob(&mut ctx)?,
    )
}

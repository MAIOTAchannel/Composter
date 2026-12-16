//! `loot.bin`: block loot tables (`data/minecraft/loot_table/blocks/*.json`) in a compact
//! tree encoding that `composter-data::loot` decodes. See that module for the layout.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::gamedata::{Ctx, W, num};
use crate::{Result, json_entries, read_json};

/// Condition tags.
mod c {
    #[allow(dead_code)] // Tag 0 stays reserved for the loader's constant-true condition.
    pub const TRUE: u8 = 0;
    pub const FALSE: u8 = 1;
    pub const ALL_OF: u8 = 2;
    pub const ANY_OF: u8 = 3;
    pub const INVERTED: u8 = 4;
    pub const MATCH_BLOCK: u8 = 5;
    pub const RANDOM_CHANCE: u8 = 6;
    pub const TABLE_BONUS: u8 = 7;
    pub const MATCH_TOOL: u8 = 8;
    pub const BY_ENTITY: u8 = 9;
    pub const LOCATION_BLOCK: u8 = 10;
    pub const SURVIVES_EXPLOSION: u8 = 11;
}

pub struct Report {
    pub tables: usize,
    pub aliases: usize,
    pub exact: usize,
    pub approximate: usize,
    /// What was dropped, with the number of tables affected.
    pub dropped: Vec<(String, usize)>,
    pub blocks_without_table: usize,
}

struct Enc<'a> {
    ctx: &'a mut Ctx,
    w: W,
    /// Features approximated in the table being encoded.
    approx: BTreeSet<String>,
}

pub fn loot_blob(ctx: &mut Ctx) -> Result<(Vec<u8>, Report)> {
    let dir = ctx.data("loot_table/blocks");
    let mut names = json_entries(&dir)?;
    names.sort();
    let mut tables: Vec<(u16, Vec<u8>)> = Vec::new();
    let mut table_ids = BTreeMap::new();
    let mut dropped = BTreeMap::new();
    let mut approximate = 0;
    for name in &names {
        let full = format!("minecraft:{name}");
        let Some(&block) = ctx.blocks.map.get(&full) else {
            return Err(format!("loot table {name}: no such block"));
        };
        let json = read_json(&dir.join(format!("{name}.json")))?;
        let mut enc = Enc {
            ctx,
            w: W::default(),
            approx: BTreeSet::new(),
        };
        enc.table(&json)
            .map_err(|e| format!("loot table {name}: {e}"))?;
        if !enc.approx.is_empty() {
            approximate += 1;
            for a in &enc.approx {
                *dropped.entry(a.clone()).or_default() += 1;
            }
        }
        tables.push((block as u16, enc.w.0));
        table_ids.insert(format!("minecraft:blocks/{name}"), block as u16);
    }
    // The native registry can point several blocks to one table (wall torches, signs,...).
    let dump = read_json(&ctx.reference.join("dump/blocks.json"))?;
    let blocks = dump.as_array().ok_or("invalid dumped block registry")?;
    let mut aliases = Vec::new();
    let mut seen = BTreeSet::new();
    for block in blocks {
        let name = block["name"].as_str().ok_or("dumped block without name")?;
        let id = ctx.blocks.id(name)? as u16;
        if !seen.insert(id) {
            return Err(format!("duplicate dumped block {name}"));
        }
        let key = block["loot_table"]
            .as_str()
            .ok_or_else(|| format!("missing loot table key for {name}; run cargo xtask dump"))?;
        let has_own_table = table_ids.contains_key(&format!(
            "minecraft:blocks/{}",
            crate::strip_namespace(name)
        ));
        if key.is_empty() {
            if has_own_table {
                return Err(format!("unreferenced loot table for {name}"));
            }
            continue;
        }
        let &target = table_ids
            .get(key)
            .ok_or_else(|| format!("{name}: missing loot table {key}"))?;
        if id != target {
            if has_own_table {
                return Err(format!(
                    "{name}: shared loot table {key} shadows its own table"
                ));
            }
            aliases.push((id, target));
        }
    }
    if seen.len() != ctx.blocks.list.len() {
        return Err("incomplete dumped block registry".into());
    }
    aliases.sort_unstable();
    let mut w = W::default();
    w.0.extend_from_slice(b"MCSL");
    w.u32(2);
    w.u32(aliases.len() as u32);
    for &(block, target) in &aliases {
        w.u16(block);
        w.u16(target);
    }
    w.u32(tables.len() as u32);
    let mut offset = 0u32;
    for (block, data) in &tables {
        w.u16(*block);
        w.u32(offset);
        offset += data.len() as u32;
    }
    w.u32(offset);
    for (_, data) in &tables {
        w.0.extend_from_slice(data);
    }
    let report = Report {
        tables: tables.len(),
        aliases: aliases.len(),
        exact: tables.len() - approximate,
        approximate,
        dropped: dropped.into_iter().collect(),
        blocks_without_table: ctx.blocks.list.len() - tables.len() - aliases.len(),
    };
    Ok((w.0, report))
}

impl Enc<'_> {
    fn table(&mut self, t: &Value) -> Result<()> {
        if t["type"].as_str() != Some("minecraft:block") {
            return Err("not a block loot table".into());
        }
        self.functions(t.get("modifier"))?;
        let pools = t.get("pools").and_then(Value::as_array);
        let pools = pools.map(Vec::as_slice).unwrap_or_default();
        self.w.u16(pools.len() as u16);
        for p in pools {
            self.conditions(p.get("condition"))?;
            self.functions(p.get("modifier"))?;
            self.number(&p["rolls"])?;
            if p.get("bonus_rolls").is_some() {
                return Err("bonus_rolls".into());
            }
            let entries = p["entries"].as_array().ok_or("pool without entries")?;
            self.w.u16(entries.len() as u16);
            for e in entries {
                self.entry(e)?;
            }
        }
        Ok(())
    }

    fn entry(&mut self, e: &Value) -> Result<()> {
        let ty = e["type"].as_str().ok_or("entry without type")?;
        let kind = match ty {
            "minecraft:item" => 0u8,
            "minecraft:alternatives" => 1,
            "minecraft:group" => 2,
            "minecraft:sequence" => 3,
            "minecraft:empty" => 4,
            "minecraft:dynamic" => {
                self.approx.insert("dynamic entry (contents)".into());
                4
            }
            other => return Err(format!("entry type {other}")),
        };
        self.w.u8(kind);
        self.conditions(e.get("condition"))?;
        self.functions(e.get("modifier"))?;
        self.w.u16(e["weight"].as_u64().unwrap_or(1) as u16);
        match kind {
            0 => {
                let name = e["name"].as_str().ok_or("item entry without name")?;
                let id = self.ctx.items.id(name)?;
                self.w.u16(id as u16);
            }
            1..=3 => {
                let children = e["children"].as_array().ok_or("entry without children")?;
                self.w.u16(children.len() as u16);
                for ch in children {
                    self.entry(ch)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `condition` field: absent, one condition, or (defensively) a list. Written as a
    /// count followed by the conditions (all must pass).
    fn conditions(&mut self, v: Option<&Value>) -> Result<()> {
        match v {
            None => self.w.u8(0),
            Some(Value::Array(a)) => {
                self.w.u8(a.len() as u8);
                for x in a {
                    self.condition(x)?;
                }
            }
            Some(x) => {
                self.w.u8(1);
                self.condition(x)?;
            }
        }
        Ok(())
    }

    fn condition(&mut self, v: &Value) -> Result<()> {
        if let Some(name) = v.as_str() {
            let rel = name.strip_prefix("minecraft:").unwrap_or(name);
            let json = read_json(&self.ctx.data(&format!("predicate/{rel}.json")))?;
            return self.condition(&json);
        }
        let ty = v["type"].as_str().ok_or("condition without type")?;
        match ty {
            "minecraft:survives_explosion" => self.w.u8(c::SURVIVES_EXPLOSION),
            "minecraft:all_of" | "minecraft:any_of" => {
                self.w.u8(if ty == "minecraft:all_of" {
                    c::ALL_OF
                } else {
                    c::ANY_OF
                });
                let terms = v["terms"].as_array().ok_or("terms")?;
                self.w.u8(terms.len() as u8);
                for t in terms {
                    self.condition(t)?;
                }
            }
            "minecraft:inverted" => {
                self.w.u8(c::INVERTED);
                self.condition(&v["term"])?;
            }
            "minecraft:match_block" => {
                self.w.u8(c::MATCH_BLOCK);
                self.block_matches(v)?;
            }
            "minecraft:random_chance" => {
                self.w.u8(c::RANDOM_CHANCE);
                self.w.f32(num(&v["chance"], "chance")? as f32);
            }
            "minecraft:table_bonus" => {
                if v["enchantment"].as_str() != Some("minecraft:fortune") {
                    return Err("table_bonus for an enchantment other than fortune".into());
                }
                self.w.u8(c::TABLE_BONUS);
                let chances = v["chances"].as_array().ok_or("chances")?;
                self.w.u8(chances.len() as u8);
                for ch in chances {
                    self.w.f32(num(ch, "chance")? as f32);
                }
            }
            "minecraft:match_tool" => {
                self.w.u8(c::MATCH_TOOL);
                let p = &v["predicate"];
                let mut silk = false;
                if let Some(obj) = p.as_object() {
                    for k in obj.keys() {
                        if k != "items" && k != "predicates" {
                            return Err(format!("match_tool predicate key {k}"));
                        }
                    }
                }
                if let Some(preds) = p.get("predicates") {
                    let ench = preds["minecraft:enchantments"]
                        .as_array()
                        .ok_or("match_tool predicates other than enchantments")?;
                    for e in ench {
                        if e["enchantments"].as_str() != Some("minecraft:silk_touch") {
                            return Err("match_tool enchantment other than silk_touch".into());
                        }
                        silk = true;
                    }
                }
                match p.get("items") {
                    Some(items) => {
                        let set = self.ctx.item_set(items)?;
                        self.w.u32(set);
                    }
                    None => self.w.u32(u32::MAX),
                }
                self.w.u8(u8::from(silk));
            }
            "minecraft:entity_properties" => {
                // `entity: this` with an empty predicate: "an entity broke the block".
                let empty = v["predicate"].as_object().is_some_and(|o| o.is_empty());
                if empty && v["entity"].as_str() == Some("this") {
                    self.w.u8(c::BY_ENTITY);
                } else {
                    self.approx.insert("entity_properties (false)".into());
                    self.w.u8(c::FALSE);
                }
            }
            "minecraft:location_check" => {
                let predicate = v["predicate"].as_object().ok_or("location predicate")?;
                if predicate.len() != 1 || !predicate.contains_key("block") {
                    return Err("location predicate other than a block check".into());
                }
                let block = &predicate["block"];
                if !block
                    .as_object()
                    .is_some_and(|obj| obj.keys().all(|key| key == "blocks" || key == "state"))
                {
                    return Err("unsupported location block predicate".into());
                }
                self.w.u8(c::LOCATION_BLOCK);
                for axis in ["offsetX", "offsetY", "offsetZ"] {
                    let offset = v
                        .get(axis)
                        .map_or(Some(0), Value::as_i64)
                        .and_then(|number| i32::try_from(number).ok())
                        .ok_or_else(|| format!("invalid location {axis}"))?;
                    self.w.u32(offset as u32);
                }
                self.block_matches(block)?;
            }
            other => return Err(format!("condition {other}")),
        }
        Ok(())
    }

    fn block_matches(&mut self, block: &Value) -> Result<()> {
        let set = self.ctx.block_set(&block["blocks"])?;
        self.w.u32(set);
        let state = block
            .get("state")
            .map(|s| s.as_object().ok_or("invalid block state predicate"))
            .transpose()?;
        self.w.u8(state.map_or(0, |s| s.len() as u8));
        for (key, value) in state.into_iter().flatten() {
            self.w.str(key)?;
            self.w
                .str(value.as_str().ok_or("state value is not a string")?)?;
        }
        Ok(())
    }

    /// `modifier` field: absent, one function or a list.
    fn functions(&mut self, v: Option<&Value>) -> Result<()> {
        let list: Vec<&Value> = match v {
            None => Vec::new(),
            Some(Value::Array(a)) => a.iter().collect(),
            Some(x) => vec![x],
        };
        self.w.u16(list.len() as u16);
        for f in list {
            self.conditions(f.get("condition"))?;
            let ty = f["type"].as_str().ok_or("function without type")?;
            match ty {
                "minecraft:set_count" => {
                    self.w.u8(0);
                    self.w.u8(u8::from(f["add"].as_bool().unwrap_or(false)));
                    self.number(&f["count"])?;
                }
                "minecraft:apply_bonus" => {
                    if f["enchantment"].as_str() != Some("minecraft:fortune") {
                        return Err("apply_bonus for an enchantment other than fortune".into());
                    }
                    self.w.u8(1);
                    match f["formula"].as_str().ok_or("formula")? {
                        "minecraft:ore_drops" => self.w.u8(0),
                        "minecraft:uniform_bonus_count" => {
                            self.w.u8(1);
                            self.w
                                .f32(num(&f["parameters"]["bonusMultiplier"], "bonusMultiplier")?
                                    as f32);
                        }
                        "minecraft:binomial_with_bonus_count" => {
                            self.w.u8(2);
                            self.w.u32(num(&f["parameters"]["extra"], "extra")? as u32);
                            self.w
                                .f32(num(&f["parameters"]["probability"], "probability")? as f32);
                        }
                        other => return Err(format!("formula {other}")),
                    }
                }
                "minecraft:limit_count" => {
                    self.w.u8(2);
                    let l = &f["limit"];
                    let (min, max) = (l.get("min"), l.get("max"));
                    self.w
                        .u8(u8::from(min.is_some()) | u8::from(max.is_some()) << 1);
                    self.w.f32(min.map_or(Ok(0.0), |v| num(v, "min"))? as f32);
                    self.w.f32(max.map_or(Ok(0.0), |v| num(v, "max"))? as f32);
                }
                "minecraft:explosion_decay" => self.w.u8(4),
                "minecraft:copy_components" | "minecraft:copy_state" => {
                    self.approx.insert(format!("{ty} (item components)"));
                    self.w.u8(3);
                }
                other => {
                    self.approx.insert(format!("{other} (ignored)"));
                    self.w.u8(3);
                }
            }
        }
        Ok(())
    }

    fn number(&mut self, v: &Value) -> Result<()> {
        if let Some(n) = v.as_f64() {
            self.w.u8(0);
            self.w.f32(n as f32);
            return Ok(());
        }
        match v["type"].as_str() {
            Some("minecraft:constant") => {
                self.w.u8(0);
                self.w.f32(num(&v["value"], "value")? as f32);
            }
            Some("minecraft:uniform") => {
                self.w.u8(1);
                self.w.f32(num(&v["min"], "min")? as f32);
                self.w.f32(num(&v["max"], "max")? as f32);
            }
            Some("minecraft:binomial") => {
                self.w.u8(2);
                self.w.f32(num(&v["n"], "n")? as f32);
                self.w.f32(num(&v["p"], "p")? as f32);
            }
            other => return Err(format!("number provider {other:?}")),
        }
        Ok(())
    }
}

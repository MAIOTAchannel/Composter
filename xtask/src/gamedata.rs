//! Game data tables for `composter-data` (survival gameplay facts): shared context, tags and
//! id sets, block/item/entity/enchantment tables. Loot tables and recipes live in
//! `loot.rs` and `recipes.rs` and use the context defined here.
//!
//! Inputs: `reports/` (official data generator), `data/minecraft/` (vanilla data pack),
//! `dump/` (written by `cargo xtask dump`, see `xtask/java/Dump.java`) and the decompiled
//! source for the fuel burn times.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{Result, json_entries, read_json, read_text};

/// Little-endian binary writer.
#[derive(Default)]
pub struct W(pub Vec<u8>);

impl W {
    pub fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    pub fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    /// `u8` length + UTF-8.
    pub fn str(&mut self, s: &str) -> Result<()> {
        self.u8(u8::try_from(s.len()).map_err(|_| format!("string too long: {s}"))?);
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
    pub fn magic(&mut self, magic: &[u8; 4]) {
        self.0.extend_from_slice(magic);
        self.u32(1);
    }
}

/// A dense name registry (`minecraft:` names, index = id).
pub struct Names {
    pub list: Vec<String>,
    pub map: HashMap<String, u32>,
}

impl Names {
    fn new(list: Vec<String>) -> Self {
        let map = list
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i as u32))
            .collect();
        Names { list, map }
    }

    pub fn id(&self, name: &str) -> Result<u32> {
        self.map
            .get(name)
            .copied()
            .ok_or_else(|| format!("unknown registry entry {name}"))
    }
}

/// Deduplicated pool of sorted id sets (block ids or item ids, `u16`).
#[derive(Default)]
pub struct SetPool {
    pub sets: Vec<Vec<u16>>,
    index: HashMap<Vec<u16>, u32>,
}

impl SetPool {
    pub fn intern(&mut self, mut set: Vec<u16>) -> u32 {
        set.sort_unstable();
        set.dedup();
        if let Some(i) = self.index.get(&set) {
            return *i;
        }
        let i = self.sets.len() as u32;
        self.index.insert(set.clone(), i);
        self.sets.push(set);
        i
    }
}

pub struct Ctx {
    pub reference: PathBuf,
    pub blocks: Names,
    pub items: Names,
    pub block_tags: BTreeMap<String, u32>,
    pub item_tags: BTreeMap<String, u32>,
    pub block_pool: SetPool,
    pub item_pool: SetPool,
    block_tag_members: BTreeMap<String, Vec<u16>>,
    item_tag_members: BTreeMap<String, Vec<u16>>,
}

pub fn num(v: &Value, what: &str) -> Result<f64> {
    v.as_f64().ok_or_else(|| format!("{what}: not a number"))
}

fn pairs_to_names(registries: &Value, registry: &str) -> Result<Names> {
    let entries = registries[registry]["entries"]
        .as_object()
        .ok_or_else(|| format!("{registry}: no entries"))?;
    let mut by_id = BTreeMap::new();
    for (name, e) in entries {
        let id = e["protocol_id"]
            .as_u64()
            .ok_or_else(|| format!("{name}: no protocol_id"))?;
        by_id.insert(id, name.clone());
    }
    for (expected, id) in by_id.keys().enumerate() {
        if *id as usize != expected {
            return Err(format!("{registry}: ids are not dense"));
        }
    }
    Ok(Names::new(by_id.into_values().collect()))
}

impl Ctx {
    pub fn load(root: &Path) -> Result<Ctx> {
        let reference = root.join(".reference").join("java-26.3");
        let registries = read_json(&reference.join("reports").join("registries.json"))?;
        let blocks = pairs_to_names(&registries, "minecraft:block")?;
        let items = pairs_to_names(&registries, "minecraft:item")?;
        let tags_dir = reference.join("data").join("minecraft").join("tags");
        let block_tag_members = load_tags(&tags_dir.join("block"), &blocks)?;
        let item_tag_members = load_tags(&tags_dir.join("item"), &items)?;
        let mut ctx = Ctx {
            reference,
            blocks,
            items,
            block_tags: BTreeMap::new(),
            item_tags: BTreeMap::new(),
            block_pool: SetPool::default(),
            item_pool: SetPool::default(),
            block_tag_members,
            item_tag_members,
        };
        for (name, members) in ctx.block_tag_members.clone() {
            let set = ctx.block_pool.intern(members);
            ctx.block_tags.insert(name, set);
        }
        for (name, members) in ctx.item_tag_members.clone() {
            let set = ctx.item_pool.intern(members);
            ctx.item_tags.insert(name, set);
        }
        Ok(ctx)
    }

    pub fn data(&self, rel: &str) -> PathBuf {
        self.reference.join("data").join("minecraft").join(rel)
    }

    /// A set of block ids from `"minecraft:id"`, `"#minecraft:tag"` or a list of those.
    pub fn block_set(&mut self, v: &Value) -> Result<u32> {
        let mut out = Vec::new();
        self.collect(v, true, &mut out)?;
        Ok(self.block_pool.intern(out))
    }

    /// A set of item ids; same input forms as [`Ctx::block_set`].
    pub fn item_set(&mut self, v: &Value) -> Result<u32> {
        let mut out = Vec::new();
        self.collect(v, false, &mut out)?;
        Ok(self.item_pool.intern(out))
    }

    fn collect(&self, v: &Value, block: bool, out: &mut Vec<u16>) -> Result<()> {
        match v {
            Value::String(s) => {
                if let Some(tag) = s.strip_prefix('#') {
                    let tags = if block {
                        &self.block_tag_members
                    } else {
                        &self.item_tag_members
                    };
                    out.extend(tags.get(tag).ok_or_else(|| format!("unknown tag {s}"))?);
                } else {
                    let names = if block { &self.blocks } else { &self.items };
                    out.push(names.id(s)? as u16);
                }
                Ok(())
            }
            Value::Array(a) => a.iter().try_for_each(|x| self.collect(x, block, out)),
            other => Err(format!("unsupported id set value {other}")),
        }
    }
}

/// Reads a tag directory and resolves nested `#tag` references.
fn load_tags(dir: &Path, registry: &Names) -> Result<BTreeMap<String, Vec<u16>>> {
    let mut raw: BTreeMap<String, Vec<(String, bool)>> = BTreeMap::new();
    for name in json_entries(dir)? {
        let json = read_json(&dir.join(format!("{name}.json")))?;
        let values = json["values"]
            .as_array()
            .ok_or_else(|| format!("tag {name}: no values"))?;
        let mut entries = Vec::new();
        for v in values {
            match v {
                Value::String(s) => entries.push((s.clone(), true)),
                Value::Object(o) => {
                    let id = o
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| format!("tag {name}: entry without id"))?;
                    let required = o.get("required").and_then(Value::as_bool).unwrap_or(true);
                    entries.push((id.to_string(), required));
                }
                _ => return Err(format!("tag {name}: bad entry")),
            }
        }
        raw.insert(format!("minecraft:{name}"), entries);
    }
    fn resolve(
        name: &str,
        raw: &BTreeMap<String, Vec<(String, bool)>>,
        registry: &Names,
        done: &mut BTreeMap<String, BTreeSet<u16>>,
        stack: &mut Vec<String>,
    ) -> Result<BTreeSet<u16>> {
        if let Some(d) = done.get(name) {
            return Ok(d.clone());
        }
        if stack.iter().any(|s| s == name) {
            return Err(format!("tag cycle at {name}"));
        }
        let entries = raw.get(name).ok_or_else(|| format!("unknown tag {name}"))?;
        stack.push(name.to_string());
        let mut set = BTreeSet::new();
        for (entry, required) in entries {
            if let Some(tag) = entry.strip_prefix('#') {
                if !raw.contains_key(tag) && !required {
                    continue;
                }
                set.extend(resolve(tag, raw, registry, done, stack)?);
            } else if let Some(id) = registry.map.get(entry) {
                set.insert(*id as u16);
            } else if *required {
                return Err(format!("tag {name}: unknown entry {entry}"));
            }
        }
        stack.pop();
        done.insert(name.to_string(), set.clone());
        Ok(set)
    }
    let mut done = BTreeMap::new();
    let mut out = BTreeMap::new();
    for name in raw.keys() {
        let set = resolve(name, &raw, registry, &mut done, &mut Vec::new())?;
        out.insert(name.clone(), set.into_iter().collect());
    }
    Ok(out)
}

/// `sets.bin`: the block and item id set pools and the named tags.
pub fn sets_blob(ctx: &Ctx) -> Result<Vec<u8>> {
    let mut w = W::default();
    w.magic(b"MCSE");
    for (pool, tags) in [
        (&ctx.block_pool, &ctx.block_tags),
        (&ctx.item_pool, &ctx.item_tags),
    ] {
        w.u32(pool.sets.len() as u32);
        for set in &pool.sets {
            w.u32(set.len() as u32);
            for id in set {
                w.u16(*id);
            }
        }
        w.u32(tags.len() as u32);
        for (name, set) in tags {
            w.str(name)?;
            w.u32(*set);
        }
    }
    Ok(w.0)
}

// ------------------------------------------------------------------------ blocks

/// Verifies the dump against the report (every state id: same block name and properties)
/// and returns `block_data.bin`.
pub fn block_blob(ctx: &Ctx) -> Result<Vec<u8>> {
    let dump = ctx.reference.join("dump");
    let states = read_json(&dump.join("block_states.json"))?;
    let blocks = read_json(&dump.join("blocks.json"))?;
    let report = read_json(&ctx.reference.join("reports").join("blocks.json"))?;
    let states = states.as_array().ok_or("block_states.json: not an array")?;
    let blocks = blocks.as_array().ok_or("blocks.json: not an array")?;

    // Report: state id -> (block, properties)
    let mut expected: BTreeMap<u64, (String, BTreeMap<String, String>)> = BTreeMap::new();
    for (name, entry) in report.as_object().ok_or("report blocks: not an object")? {
        for s in entry["states"].as_array().ok_or("report: no states")? {
            let id = s["id"].as_u64().ok_or("report: state without id")?;
            let mut props = BTreeMap::new();
            if let Some(p) = s["properties"].as_object() {
                for (k, v) in p {
                    props.insert(k.clone(), v.as_str().unwrap_or_default().to_string());
                }
            }
            expected.insert(id, (name.clone(), props));
        }
    }
    if expected.len() != states.len() {
        return Err(format!(
            "dump has {} states, report has {}",
            states.len(),
            expected.len()
        ));
    }

    // Block order must equal the block registry (and thus the existing blocks.bin).
    let mut order = Vec::new();
    for s in states {
        let b = s["block"].as_str().ok_or("state without block")?;
        if order.last().map(String::as_str) != Some(b) {
            order.push(b.to_string());
        }
    }
    if order != ctx.blocks.list {
        return Err("dump block order differs from the block registry".into());
    }
    if blocks.len() != ctx.blocks.list.len() {
        return Err("blocks.json block count differs from the registry".into());
    }

    let mut shapes: Vec<Vec<u32>> = vec![Vec::new()];
    let mut shape_index: HashMap<Vec<u32>, u16> = HashMap::from([(Vec::new(), 0)]);
    let mut state_records = Vec::new();
    for (i, s) in states.iter().enumerate() {
        if s["id"].as_u64() != Some(i as u64) {
            return Err(format!("dump state {i}: ids out of order"));
        }
        let (name, props) = &expected[&(i as u64)];
        if s["block"].as_str() != Some(name) {
            return Err(format!("state {i}: block name differs from the report"));
        }
        let mut dumped = BTreeMap::new();
        for (k, v) in s["props"].as_object().ok_or("state without props")? {
            dumped.insert(k.clone(), v.as_str().unwrap_or_default().to_string());
        }
        if &dumped != props {
            return Err(format!(
                "state {i} ({name}): properties differ from the report"
            ));
        }
        let boxes: Vec<u32> = s["boxes"]
            .as_array()
            .ok_or("state without boxes")?
            .iter()
            .map(|v| Ok((num(v, "box")? as f32).to_bits()))
            .collect::<Result<_>>()?;
        let shape = match shape_index.get(&boxes) {
            Some(i) => *i,
            None => {
                let i = u16::try_from(shapes.len()).map_err(|_| "too many shapes")?;
                shape_index.insert(boxes.clone(), i);
                shapes.push(boxes);
                i
            }
        };
        let flag = |k: &str| s[k].as_bool().unwrap_or(false);
        let flags = u8::from(flag("solid"))
            | u8::from(flag("full")) << 1
            | u8::from(flag("replaceable")) << 2
            | u8::from(flag("skylight")) << 3
            | u8::from(flag("fluid_source")) << 4
            | u8::from(
                s["redstone_conductor"]
                    .as_bool()
                    .ok_or("missing conductor flag; run cargo xtask dump")?,
            ) << 5
            | u8::from(
                s["signal_source"]
                    .as_bool()
                    .ok_or("missing signal source flag; run cargo xtask dump")?,
            ) << 6;
        let light = s["light"].as_u64().ok_or("no light")?;
        let opacity = s["opacity"].as_u64().ok_or("no opacity")?;
        if light > 15 || opacity > 15 {
            return Err(format!("state {i}: light {light}/{opacity} out of range"));
        }
        let kind = match s["fluid"].as_str().ok_or("no fluid")? {
            "minecraft:empty" => 0u8,
            "minecraft:water" | "minecraft:flowing_water" => 1,
            "minecraft:lava" | "minecraft:flowing_lava" => 2,
            other => return Err(format!("unknown fluid {other}")),
        };
        let level = s["fluid_level"].as_u64().ok_or("no fluid_level")?;
        if level > 8 {
            return Err(format!("state {i}: fluid level {level}"));
        }
        state_records.push((
            shape,
            flags,
            (light as u8) << 4 | opacity as u8,
            kind << 4 | level as u8,
        ));
    }

    let mut w = W::default();
    w.magic(b"MCSD");
    // block entity type names
    let mut be_names: Vec<String> = Vec::new();
    for b in blocks {
        if let Some(be) = b["be"].as_str()
            && !be_names.iter().any(|n| n == be)
        {
            be_names.push(be.to_string());
        }
    }
    be_names.sort();
    w.u8(u8::try_from(be_names.len()).map_err(|_| "too many block entity types")?);
    for n in &be_names {
        w.str(n)?;
    }
    w.u32(blocks.len() as u32);
    for (i, b) in blocks.iter().enumerate() {
        if b["name"].as_str() != Some(ctx.blocks.list[i].as_str()) {
            return Err(format!("blocks.json entry {i}: name mismatch"));
        }
        w.f32(num(&b["destroy"], "destroy")? as f32);
        w.f32(num(&b["blast"], "blast")? as f32);
        let reaction = match b["push_reaction"].as_str() {
            Some("PUSH_PULL") => 0,
            Some("PUSH") => 1,
            Some("POPPED") => 2,
            Some("IMMOVEABLE") => 3,
            Some("IGNORE_ENTITY") => 4,
            other => {
                return Err(format!(
                    "unknown push reaction {other:?}; run cargo xtask dump"
                ));
            }
        };
        w.u8(u8::from(b["tool"].as_bool().unwrap_or(false)) | reaction << 1);
        w.u8(match b["be"].as_str() {
            Some(be) => 1 + be_names.iter().position(|n| n == be).unwrap_or(0) as u8,
            None => 0,
        });
        let item = b["item"].as_str().ok_or("block without item")?;
        w.u16(if item == "minecraft:air" {
            0xFFFF
        } else {
            ctx.items.id(item)? as u16
        });
    }
    w.u32(shapes.len() as u32);
    for s in &shapes {
        w.u8(u8::try_from(s.len() / 6).map_err(|_| "shape with too many boxes")?);
        for bits in s {
            w.u32(*bits);
        }
    }
    w.u32(state_records.len() as u32);
    for (shape, flags, lo, fluid) in state_records {
        w.u16(shape);
        w.u8(flags);
        w.u8(lo);
        w.u8(fluid);
    }
    Ok(w.0)
}

// ------------------------------------------------------------------------- items

fn slot_code(s: &str) -> Result<u8> {
    Ok(match s {
        "head" => 1,
        "chest" => 2,
        "legs" => 3,
        "feet" => 4,
        "offhand" => 5,
        "body" => 6,
        "saddle" => 7,
        "mainhand" => 8,
        other => return Err(format!("unknown equipment slot {other}")),
    })
}

/// Burn time in ticks per `minecraft:cooking/time_*` provider, from the decompiled source.
fn burn_times(ctx: &Ctx) -> Result<HashMap<String, u32>> {
    let text = read_text(&ctx.reference.join(
        "src/net/minecraft/world/level/storage/loot/providers/number/ints/ContextIntProviders.java",
    ))?;
    let mut consts = HashMap::new();
    let mut times = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) =
            line.strip_prefix("public static final ResourceKey<ContextIntProvider> ")
            && let Some((name, rhs)) = rest.split_once(" = createKey(\"")
            && let Some((key, _)) = rhs.split_once('"')
        {
            consts.insert(name.to_string(), key.to_string());
        }
        if let Some(rest) = line.strip_prefix("context.register(COOKING_TIME_")
            && let Some((name, rhs)) = rest.split_once(", cooking(")
            && let Some((args, _)) = rhs.rsplit_once("))")
            && let Some(secs) = args.rsplit(',').next()
        {
            let ticks: u32 = secs
                .trim()
                .parse()
                .map_err(|_| format!("bad burn time in {line}"))?;
            times.insert(format!("COOKING_TIME_{name}"), ticks);
        }
    }
    let mut out = HashMap::new();
    for (name, ticks) in times {
        let key = consts
            .get(&name)
            .ok_or_else(|| format!("no key for {name}"))?;
        out.insert(format!("minecraft:{key}"), ticks);
    }
    if out.is_empty() {
        return Err("no burn times parsed".into());
    }
    Ok(out)
}

pub fn item_blob(ctx: &mut Ctx) -> Result<Vec<u8>> {
    let dir = ctx
        .reference
        .join("reports")
        .join("minecraft")
        .join("components")
        .join("item");
    let burn = burn_times(ctx)?;
    let mut tools: Vec<Vec<u8>> = Vec::new();
    let mut tool_index: HashMap<Vec<u8>, u16> = HashMap::new();
    let mut records = W::default();
    let item_names = ctx.items.list.clone();
    for name in &item_names {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        let json = read_json(&dir.join(format!("{short}.json")))?;
        let c = &json["components"];
        let max_stack = c["minecraft:max_stack_size"].as_u64().unwrap_or(1);
        let max_damage = c["minecraft:max_damage"].as_u64().unwrap_or(0);
        let equip = match c["minecraft:equippable"]["slot"].as_str() {
            Some(s) => slot_code(s)?,
            None => 0,
        };
        let food = c.get("minecraft:food");
        let consumable = c.get("minecraft:consumable");
        let (mut attack_damage, mut attack_speed) = (0.0f32, 0.0f32);
        let (mut armor, mut toughness, mut knockback) = (0.0f32, 0.0f32, 0.0f32);
        let (mut has_attack, mut has_armor, mut armor_slot) = (false, false, 0u8);
        for m in c["minecraft:attribute_modifiers"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            if m["operation"].as_str() != Some("add_value") {
                continue;
            }
            let amount = num(&m["amount"], "amount")? as f32;
            let slot = m["slot"].as_str().unwrap_or("any");
            match m["type"].as_str().unwrap_or_default() {
                "minecraft:attack_damage" if slot == "mainhand" => {
                    attack_damage += amount;
                    has_attack = true;
                }
                "minecraft:attack_speed" if slot == "mainhand" => attack_speed += amount,
                "minecraft:armor" => {
                    armor += amount;
                    has_armor = true;
                    armor_slot = slot_code(slot)?;
                }
                "minecraft:armor_toughness" => {
                    toughness += amount;
                    armor_slot = slot_code(slot)?;
                }
                "minecraft:knockback_resistance" => {
                    knockback += amount;
                    armor_slot = slot_code(slot)?;
                }
                _ => {}
            }
        }
        let (mut ticks, mut anim) = (0u64, 0u8);
        if let Some(cons) = consumable {
            let secs = cons
                .get("consume_seconds")
                .map_or(Ok(1.6), |v| num(v, "consume_seconds"))?;
            ticks = (secs * 20.0) as u64;
            anim = match cons
                .get("animation")
                .and_then(Value::as_str)
                .unwrap_or("eat")
            {
                "eat" => 1,
                "drink" => 2,
                _ => 3,
            };
        }
        let remainder = match c["minecraft:use_remainder"]["id"].as_str() {
            Some(id) => ctx.items.id(id)? as u16,
            None => 0xFFFF,
        };
        let fuel = match c["minecraft:cooking_fuel"]["burn_time"].as_str() {
            Some(key) => *burn
                .get(key)
                .ok_or_else(|| format!("{name}: unknown burn time {key}"))?,
            None => 0,
        };
        let tool = match c.get("minecraft:tool") {
            Some(t) => {
                let mut tw = W::default();
                tw.f32(
                    t.get("default_mining_speed")
                        .map_or(Ok(1.0), |v| num(v, "default_mining_speed"))?
                        as f32,
                );
                tw.u8(t["damage_per_block"].as_u64().unwrap_or(1) as u8);
                tw.u8(u8::from(
                    t["can_destroy_blocks_in_creative"]
                        .as_bool()
                        .unwrap_or(true),
                ));
                let rules = t["rules"].as_array().ok_or("tool without rules")?;
                tw.u8(rules.len() as u8);
                for r in rules {
                    let set = ctx.block_set(&r["blocks"])?;
                    tw.u32(set);
                    tw.f32(match r.get("speed") {
                        Some(v) => num(v, "speed")? as f32,
                        None => f32::NAN,
                    });
                    tw.u8(match r["correct_for_drops"].as_bool() {
                        None => 0,
                        Some(false) => 1,
                        Some(true) => 2,
                    });
                }
                match tool_index.get(&tw.0) {
                    Some(i) => *i,
                    None => {
                        let i = tools.len() as u16;
                        tool_index.insert(tw.0.clone(), i);
                        tools.push(tw.0);
                        i
                    }
                }
            }
            None => 0xFFFF,
        };
        let w = &mut records;
        w.u8(u8::try_from(max_stack).map_err(|_| "stack size")?);
        w.u16(u16::try_from(max_damage).map_err(|_| "max damage")?);
        w.u8(equip);
        let always = food.is_some_and(|f| f["can_always_eat"].as_bool().unwrap_or(false));
        w.u8(u8::from(food.is_some())
            | u8::from(always) << 1
            | u8::from(consumable.is_some()) << 2
            | u8::from(has_attack) << 3
            | u8::from(has_armor) << 4);
        w.u8(food.map_or(0, |f| f["nutrition"].as_u64().unwrap_or(0) as u8));
        w.f32(match food {
            Some(f) => num(&f["saturation"], "saturation")? as f32,
            None => 0.0,
        });
        w.f32(attack_damage);
        w.f32(attack_speed);
        w.f32(armor);
        w.f32(toughness);
        w.f32(knockback);
        w.u8(armor_slot);
        w.u16(u16::try_from(ticks).map_err(|_| "consume ticks")?);
        w.u8(anim);
        w.u16(remainder);
        w.u16(u16::try_from(fuel).map_err(|_| "fuel ticks")?);
        w.u16(tool);
    }
    let mut out = W::default();
    out.magic(b"MCSJ");
    out.u32(item_names.len() as u32);
    out.u32(tools.len() as u32);
    for t in &tools {
        out.0.extend_from_slice(t);
    }
    out.0.extend_from_slice(&records.0);
    Ok(out.0)
}

// ---------------------------------------------------------- entities, enchantments

pub fn entity_blob(ctx: &Ctx) -> Result<Vec<u8>> {
    let registries = read_json(&ctx.reference.join("reports").join("registries.json"))?;
    let names = pairs_to_names(&registries, "minecraft:entity_type")?;
    let dump = read_json(&ctx.reference.join("dump").join("entities.json"))?;
    let dump = dump.as_array().ok_or("entities.json: not an array")?;
    if dump.len() != names.list.len() {
        return Err("entity dump count differs from registries.json".into());
    }
    let mut w = W::default();
    w.magic(b"MCSN");
    w.u32(dump.len() as u32);
    for (i, e) in dump.iter().enumerate() {
        if e["name"].as_str() != Some(names.list[i].as_str()) || e["id"].as_u64() != Some(i as u64)
        {
            return Err(format!("entity {i}: differs from registries.json"));
        }
        w.str(&names.list[i])?;
        w.f32(num(&e["width"], "width")? as f32);
        w.f32(num(&e["height"], "height")? as f32);
    }
    Ok(w.0)
}

/// Order: sorted by id, the same as the synchronized `minecraft:enchantment` registry
/// that `cargo xtask gen` emits for the protocol crates.
pub fn enchantment_blob(ctx: &Ctx) -> Result<Vec<u8>> {
    let dir = ctx.data("enchantment");
    let mut names = json_entries(&dir)?;
    names.sort();
    let mut w = W::default();
    w.magic(b"MCSH");
    w.u32(names.len() as u32);
    for n in &names {
        let json = read_json(&dir.join(format!("{n}.json")))?;
        let max = json["max_level"]
            .as_u64()
            .ok_or("enchantment: no max_level")?;
        w.str(&format!("minecraft:{n}"))?;
        w.u8(u8::try_from(max).map_err(|_| "max_level")?);
    }
    Ok(w.0)
}

/// `enchant_rules.bin` (magic `MCSQ`): the enchanting rules of every enchantment and the
/// enchantability of every item. Layout after the header: item count `u32` and one
/// enchantability `u8` per item (0: not enchantable); enchantment count `u32` and, per
/// enchantment in registry order: `weight u8`, `anvil cost u8`, `min cost base/per level
/// i32`, `max cost base/per level i32`, `flags u8` (bit 0 in the enchanting table, 1
/// treasure, 2 curse, 3 tradeable), `table order u8` (255: not in the table), `exclusive
/// count u8` + ids `u8`, `supported count u16` + item ids `u16`, `primary count u16` + item
/// ids `u16` (equal to the supported items when the enchantment names no primary items).
pub fn enchant_rules_blob(ctx: &mut Ctx) -> Result<Vec<u8>> {
    let dir = ctx.data("enchantment");
    let mut names = json_entries(&dir)?;
    names.sort();
    let tags_dir = ctx.reference.join("data").join("minecraft").join("tags").join("enchantment");
    let tag_members = |tag: &str| -> Result<Vec<String>> {
        fn walk(dir: &Path, tag: &str, out: &mut Vec<String>) -> Result<()> {
            let json = read_json(&dir.join(format!("{tag}.json")))?;
            for v in json["values"].as_array().ok_or("enchantment tag: no values")? {
                let s = v.as_str().ok_or("enchantment tag: bad entry")?;
                match s.strip_prefix("#minecraft:") {
                    Some(inner) => walk(dir, inner, out)?,
                    None => out.push(s.to_string()),
                }
            }
            Ok(())
        }
        let mut out = Vec::new();
        walk(&tags_dir, tag, &mut out)?;
        Ok(out)
    };
    let id_of = |name: &str| -> Result<u8> {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        names
            .iter()
            .position(|n| n == short)
            .map(|i| i as u8)
            .ok_or_else(|| format!("unknown enchantment {name}"))
    };
    let in_table = tag_members("in_enchanting_table")?;
    let treasure = tag_members("treasure")?;
    let curse = tag_members("curse")?;
    let tradeable = tag_members("tradeable")?;

    let mut w = W::default();
    w.magic(b"MCSQ");
    let item_total = ctx.items.list.len();
    w.u32(item_total as u32);
    for name in ctx.items.list.clone() {
        let short = name.strip_prefix("minecraft:").unwrap_or(&name);
        let path = ctx
            .reference
            .join("reports")
            .join("minecraft")
            .join("components")
            .join("item")
            .join(format!("{short}.json"));
        let value = if path.is_file() {
            read_json(&path)?["components"]["minecraft:enchantable"]["value"]
                .as_u64()
                .unwrap_or(0)
        } else {
            0
        };
        w.u8(u8::try_from(value).map_err(|_| "enchantable value")?);
    }
    w.u32(names.len() as u32);
    for n in &names {
        let json = read_json(&dir.join(format!("{n}.json")))?;
        let full = format!("minecraft:{n}");
        let int = |v: &Value, what: &str| -> Result<i32> {
            v.as_i64()
                .and_then(|x| i32::try_from(x).ok())
                .ok_or_else(|| format!("enchantment {n}: bad {what}"))
        };
        w.u8(int(&json["weight"], "weight")? as u8);
        w.u8(int(&json["anvil_cost"], "anvil_cost")? as u8);
        for key in ["min_cost", "max_cost"] {
            w.i32(int(&json[key]["base"], key)?);
            w.i32(int(&json[key]["per_level_above_first"], key)?);
        }
        let flags = u8::from(in_table.contains(&full))
            | u8::from(treasure.contains(&full)) << 1
            | u8::from(curse.contains(&full)) << 2
            | u8::from(tradeable.contains(&full)) << 3;
        w.u8(flags);
        // The position in the `in_enchanting_table` tag: the order the table's weighted
        // selection walks the candidates in.
        w.u8(in_table.iter().position(|m| *m == full).map_or(255, |i| i as u8));
        let mut exclusive = Vec::new();
        match &json["exclusive_set"] {
            Value::Null => {}
            Value::String(s) => {
                let tag = s.strip_prefix("#minecraft:").ok_or("exclusive_set: not a tag")?;
                for member in tag_members(tag)? {
                    exclusive.push(id_of(&member)?);
                }
            }
            Value::Array(a) => {
                for member in a {
                    exclusive.push(id_of(member.as_str().ok_or("exclusive_set entry")?)?);
                }
            }
            other => return Err(format!("exclusive_set {other}")),
        }
        w.u8(exclusive.len() as u8);
        for id in exclusive {
            w.u8(id);
        }
        let supported = ctx.item_set(&json["supported_items"])?;
        let supported = ctx.item_pool.sets[supported as usize].clone();
        let primary = if json["primary_items"].is_null() {
            supported.clone()
        } else {
            let set = ctx.item_set(&json["primary_items"])?;
            ctx.item_pool.sets[set as usize].clone()
        };
        for list in [&supported, &primary] {
            w.u16(list.len() as u16);
            for id in list.iter() {
                w.u16(*id);
            }
        }
    }
    // The `repairable` component: which items repair which.
    let mut repairable: Vec<(u16, Vec<u16>)> = Vec::new();
    for (id, name) in ctx.items.list.clone().iter().enumerate() {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        let path = ctx
            .reference
            .join("reports")
            .join("minecraft")
            .join("components")
            .join("item")
            .join(format!("{short}.json"));
        if !path.is_file() {
            continue;
        }
        let json = read_json(&path)?;
        let value = &json["components"]["minecraft:repairable"]["items"];
        if value.is_null() {
            continue;
        }
        let set = ctx.item_set(value)?;
        repairable.push((id as u16, ctx.item_pool.sets[set as usize].clone()));
    }
    w.u32(repairable.len() as u32);
    for (item, materials) in &repairable {
        w.u16(*item);
        w.u16(materials.len() as u16);
        for m in materials {
            w.u16(*m);
        }
    }
    Ok(w.0)
}

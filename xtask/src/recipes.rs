//! `recipes.bin`: shaped/shapeless crafting recipes and cooking recipes from
//! `data/minecraft/recipe/*.json`. Layout is documented in `composter-data::recipes`.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::gamedata::{Ctx, W, num};
use crate::{Result, json_entries, read_json};

pub struct Report {
    pub shaped: usize,
    pub shapeless: usize,
    pub cooking: BTreeMap<String, usize>,
    pub stonecutting: usize,
    pub smithing: usize,
    /// Recipe types that are not represented, with their counts.
    pub skipped: BTreeMap<String, usize>,
}

struct Crafting {
    name: String,
    kind: u8,
    width: u8,
    height: u8,
    cells: Vec<u32>,
    item: u16,
    count: u8,
}

pub const EMPTY: u32 = u32::MAX;

fn result(ctx: &Ctx, r: &Value) -> Result<(u16, u8)> {
    let id = r["id"].as_str().ok_or("result without id")?;
    let count = r["count"].as_u64().unwrap_or(1);
    Ok((
        ctx.items.id(id)? as u16,
        u8::try_from(count).map_err(|_| "result count")?,
    ))
}

pub fn recipe_blob(ctx: &mut Ctx) -> Result<(Vec<u8>, Report)> {
    let dir = ctx.data("recipe");
    let mut names = json_entries(&dir)?;
    names.sort();
    let mut crafting = Vec::new();
    let mut cooking: Vec<(String, u8, u32, u16, u8, u16, f32)> = Vec::new();
    // (name, ingredient item, result item, result count), in recipe name order.
    let mut stonecutting: Vec<(String, u16, u16, u8)> = Vec::new();
    // (name, kind 0 transform / 1 trim, template, base, addition, result item, count, pattern)
    #[allow(clippy::type_complexity)]
    let mut smithing: Vec<(String, u8, u32, u32, u32, u16, u8, String)> = Vec::new();
    let mut report = Report {
        shaped: 0,
        shapeless: 0,
        cooking: BTreeMap::new(),
        stonecutting: 0,
        smithing: 0,
        skipped: BTreeMap::new(),
    };
    for name in &names {
        let json = read_json(&dir.join(format!("{name}.json")))?;
        let ty = json["type"].as_str().ok_or("recipe without type")?;
        let full = format!("minecraft:{name}");
        let wrap = |e: String| format!("recipe {name}: {e}");
        match ty {
            "minecraft:crafting_shaped" => {
                let pattern: Vec<&str> = json["pattern"]
                    .as_array()
                    .ok_or_else(|| wrap("pattern".into()))?
                    .iter()
                    .map(|l| l.as_str().unwrap_or_default())
                    .collect();
                let key = json["key"].as_object().ok_or_else(|| wrap("key".into()))?;
                let rows: Vec<Vec<char>> = pattern.iter().map(|l| l.chars().collect()).collect();
                let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0, usize::MAX, 0);
                for (y, row) in rows.iter().enumerate() {
                    for (x, ch) in row.iter().enumerate() {
                        if *ch != ' ' {
                            x0 = x0.min(x);
                            x1 = x1.max(x);
                            y0 = y0.min(y);
                            y1 = y1.max(y);
                        }
                    }
                }
                if x0 == usize::MAX {
                    return Err(wrap("empty pattern".into()));
                }
                let mut cells = Vec::new();
                for row in &rows[y0..=y1] {
                    for x in x0..=x1 {
                        let ch = row.get(x).copied().unwrap_or(' ');
                        if ch == ' ' {
                            cells.push(EMPTY);
                        } else {
                            let ing = key
                                .get(&ch.to_string())
                                .ok_or_else(|| wrap(format!("key {ch}")))?;
                            cells.push(ctx.item_set(ing).map_err(wrap)?);
                        }
                    }
                }
                let (item, count) = result(ctx, &json["result"]).map_err(wrap)?;
                crafting.push(Crafting {
                    name: full,
                    kind: 0,
                    width: (x1 - x0 + 1) as u8,
                    height: (y1 - y0 + 1) as u8,
                    cells,
                    item,
                    count,
                });
                report.shaped += 1;
            }
            "minecraft:crafting_shapeless" => {
                let mut cells = Vec::new();
                for ing in json["ingredients"]
                    .as_array()
                    .ok_or_else(|| wrap("ingredients".into()))?
                {
                    cells.push(ctx.item_set(ing).map_err(wrap)?);
                }
                let (item, count) = result(ctx, &json["result"]).map_err(wrap)?;
                crafting.push(Crafting {
                    name: full,
                    kind: 1,
                    width: 0,
                    height: 0,
                    cells,
                    item,
                    count,
                });
                report.shapeless += 1;
            }
            "minecraft:smelting"
            | "minecraft:blasting"
            | "minecraft:smoking"
            | "minecraft:campfire_cooking" => {
                let kind = match ty {
                    "minecraft:smelting" => 0u8,
                    "minecraft:blasting" => 1,
                    "minecraft:smoking" => 2,
                    _ => 3,
                };
                let ing = ctx.item_set(&json["ingredient"]).map_err(wrap)?;
                let (item, count) = result(ctx, &json["result"]).map_err(wrap)?;
                let time = json["cookingtime"].as_u64().unwrap_or(200);
                let xp = num(&json["experience"], "experience").map_err(wrap)? as f32;
                cooking.push((full, kind, ing, item, count, time as u16, xp));
                *report.cooking.entry(ty.to_string()).or_default() += 1;
            }
            "minecraft:stonecutting" => {
                let ing = ctx.item_set(&json["ingredient"]).map_err(wrap)?;
                let single = *ctx.item_pool.sets[ing as usize]
                    .first()
                    .ok_or_else(|| wrap("empty stonecutting ingredient".into()))?;
                let (item, count) = result(ctx, &json["result"]).map_err(wrap)?;
                stonecutting.push((full, single, item, count));
                report.stonecutting += 1;
            }
            "minecraft:smithing_transform" | "minecraft:smithing_trim" => {
                let trim = ty == "minecraft:smithing_trim";
                let mut set = |key: &str| -> Result<u32> {
                    match json.get(key) {
                        Some(v) => ctx.item_set(v).map_err(wrap),
                        None => Ok(EMPTY),
                    }
                };
                let (template, base, addition) = (set("template")?, set("base")?, set("addition")?);
                let (item, count) = if trim {
                    (0, 0)
                } else {
                    result(ctx, &json["result"]).map_err(wrap)?
                };
                let pattern = if trim {
                    json["pattern"]
                        .as_str()
                        .ok_or_else(|| wrap("pattern".into()))?
                        .to_string()
                } else {
                    String::new()
                };
                smithing.push((
                    full,
                    u8::from(trim),
                    template,
                    base,
                    addition,
                    item,
                    count,
                    pattern,
                ));
                report.smithing += 1;
            }
            other => *report.skipped.entry(other.to_string()).or_default() += 1,
        }
    }
    let mut w = W::default();
    w.magic(b"MCSR");
    w.u32(crafting.len() as u32);
    for r in &crafting {
        w.str(&r.name)?;
        w.u8(r.kind);
        w.u8(r.width);
        w.u8(r.height);
        w.u8(r.cells.len() as u8);
        for c in &r.cells {
            w.u32(*c);
        }
        w.u16(r.item);
        w.u8(r.count);
    }
    w.u32(cooking.len() as u32);
    for (name, kind, ing, item, count, time, xp) in &cooking {
        w.str(name)?;
        w.u8(*kind);
        w.u32(*ing);
        w.u16(*item);
        w.u8(*count);
        w.u16(*time);
        w.f32(*xp);
    }
    w.u32(stonecutting.len() as u32);
    for (name, ing, item, count) in &stonecutting {
        w.str(name)?;
        w.u16(*ing);
        w.u16(*item);
        w.u8(*count);
    }
    w.u32(smithing.len() as u32);
    for (name, kind, template, base, addition, item, count, pattern) in &smithing {
        w.str(name)?;
        w.u8(*kind);
        w.u32(*template);
        w.u32(*base);
        w.u32(*addition);
        w.u16(*item);
        w.u8(*count);
        w.str(pattern)?;
    }
    Ok((w.0, report))
}

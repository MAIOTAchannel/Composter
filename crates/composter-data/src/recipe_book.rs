//! Learnable recipe names and exact Java 26.3 wire displays from the official server codecs.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::Reader;

#[derive(Debug)]
pub struct Display {
    pub id: u32,
    pub payload: &'static [u8],
}

pub struct Catalog {
    pub update_recipes: &'static [u8],
    pub recipes: BTreeMap<&'static str, Vec<Display>>,
    pub names_by_display: BTreeMap<u32, &'static str>,
}

pub fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| parse().expect("generated Java recipe book catalog"))
}

fn uint(reader: &mut Reader, size: usize) -> Option<u32> {
    let bytes = reader.take(size)?;
    Some(bytes.iter().fold(0, |n, &byte| (n << 8) | u32::from(byte)))
}

fn parse() -> Option<Catalog> {
    let mut reader = Reader {
        data: include_bytes!("../data/recipe_book.bin"),
        at: 0,
    };
    if reader.take(5)? != b"MCSB\x01" {
        return None;
    }
    let length = uint(&mut reader, 4)?;
    let update_recipes = reader.take(length as usize)?;
    let count = uint(&mut reader, 4)?;
    let mut recipes = BTreeMap::new();
    let mut names_by_display = BTreeMap::new();
    for _ in 0..count {
        let length = uint(&mut reader, 2)?;
        let name = std::str::from_utf8(reader.take(length as usize)?).ok()?;
        let mut entries = Vec::new();
        for _ in 0..uint(&mut reader, 2)? {
            let id = uint(&mut reader, 4)?;
            let length = uint(&mut reader, 4)?;
            let payload = reader.take(length as usize)?;
            if names_by_display.insert(id, name).is_some() {
                return None;
            }
            entries.push(Display { id, payload });
        }
        if recipes.insert(name, entries).is_some() {
            return None;
        }
    }
    (reader.at == reader.data.len()).then_some(Catalog {
        update_recipes,
        recipes,
        names_by_display,
    })
}

// ---- recipes added at run time -------------------------------------------------------------------------------
//
// The data pack's displays above were generated from the official codecs. A recipe added through
// `composter_data::recipes` has no such entry, so its `RecipeDisplayEntry` is encoded here, field for field as
// `RecipeDisplayEntry.STREAM_CODEC` does (display id, display, group, category, crafting requirements).

use std::borrow::Cow;

use crate::recipes::{self, CookingKind, RecipeKind};

fn varint(out: &mut Vec<u8>, mut v: u32) {
    while v >= 0x80 {
        out.push((v & 0x7F) as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// `SlotDisplay` type ids in registry order.
const SLOT_EMPTY: u32 = 0;
const SLOT_ANY_FUEL: u32 = 1;
const SLOT_ITEM: u32 = 4;
const SLOT_ITEM_STACK: u32 = 5;
const SLOT_TAG: u32 = 6;

fn slot_item(out: &mut Vec<u8>, item: u32) {
    varint(out, SLOT_ITEM);
    varint(out, item);
}

fn slot_station(out: &mut Vec<u8>, name: &str) {
    match crate::items::id(name) {
        Some(id) => slot_item(out, id),
        None => varint(out, SLOT_EMPTY),
    }
}

fn slot_set(out: &mut Vec<u8>, set: &[u16]) {
    // Ingredient.display: a tag display over the ingredient's item set
    varint(out, SLOT_TAG);
    ingredient(out, set);
}

fn slot_result(out: &mut Vec<u8>, item: u32, count: u8) {
    varint(out, SLOT_ITEM_STACK);
    varint(out, item);
    varint(out, u32::from(count));
    // no added or removed components
    varint(out, 0);
    varint(out, 0);
}

fn ingredient(out: &mut Vec<u8>, set: &[u16]) {
    varint(out, set.len() as u32 + 1);
    for item in set {
        varint(out, u32::from(*item));
    }
}

fn custom_entry(name: &str, id: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    varint(&mut out, id);
    if let Some(r) = recipes::all().iter().find(|r| r.name == name) {
        match r.kind {
            RecipeKind::Shapeless => {
                varint(&mut out, 0);
                varint(&mut out, r.ingredients.len() as u32);
                for cell in &r.ingredients {
                    slot_set(&mut out, cell.unwrap_or(&[]));
                }
            }
            RecipeKind::Shaped => {
                varint(&mut out, 1);
                varint(&mut out, u32::from(r.width));
                varint(&mut out, u32::from(r.height));
                varint(&mut out, r.ingredients.len() as u32);
                for cell in &r.ingredients {
                    match cell {
                        Some(set) => slot_set(&mut out, set),
                        None => varint(&mut out, SLOT_EMPTY),
                    }
                }
            }
        }
        slot_result(&mut out, r.result_item, r.result_count);
        slot_station(&mut out, "minecraft:crafting_table");
        varint(&mut out, 0); // no group
        varint(&mut out, 3); // crafting_misc
        out.push(1);
        let needed: Vec<_> = r.ingredients.iter().flatten().collect();
        varint(&mut out, needed.len() as u32);
        for set in needed {
            ingredient(&mut out, set);
        }
        return Some(out);
    }
    if let Some(r) = recipes::cooking_recipes().iter().find(|r| r.name == name) {
        varint(&mut out, 2);
        slot_set(&mut out, r.ingredient);
        varint(&mut out, SLOT_ANY_FUEL);
        slot_result(&mut out, r.result_item, r.result_count);
        let (station, category) = match r.kind {
            CookingKind::Smelting => ("minecraft:furnace", 6),
            CookingKind::Blasting => ("minecraft:blast_furnace", 8),
            CookingKind::Smoking => ("minecraft:smoker", 9),
            CookingKind::Campfire => ("minecraft:campfire", 12),
        };
        slot_station(&mut out, station);
        varint(&mut out, u32::from(r.cooking_time));
        out.extend_from_slice(&r.experience.to_be_bytes());
        varint(&mut out, 0);
        varint(&mut out, category);
        out.push(1);
        varint(&mut out, 1);
        ingredient(&mut out, r.ingredient);
        return Some(out);
    }
    if let Some(r) = recipes::stonecutting().iter().find(|r| r.name == name) {
        varint(&mut out, 3);
        slot_set(&mut out, &[r.ingredient as u16]);
        slot_result(&mut out, r.result_item, r.result_count);
        slot_station(&mut out, "minecraft:stonecutter");
        varint(&mut out, 0);
        varint(&mut out, 10);
        out.push(1);
        varint(&mut out, 1);
        ingredient(&mut out, &[r.ingredient as u16]);
        return Some(out);
    }
    None
}

/// Whether the recipe book offers a recipe of this name: a data pack recipe that is still there, or one added
/// at run time.
pub fn known(name: &str) -> bool {
    recipes::custom_display_id(name).is_some() || (catalog().recipes.contains_key(name) && !recipes::hides_data_pack_recipe(name))
}

/// Every recipe name the book can unlock, sorted.
pub fn names() -> Vec<String> {
    let mut all: Vec<String> = catalog()
        .recipes
        .keys()
        .filter(|n| !recipes::hides_data_pack_recipe(n))
        .map(|n| (*n).to_owned())
        .chain(recipes::custom_names().into_iter().map(str::to_owned))
        .collect();
    all.sort();
    all.dedup();
    all
}

/// The displays (id and wire entry) of a recipe name.
pub fn displays(name: &str) -> Option<Vec<(u32, Cow<'static, [u8]>)>> {
    if let Some(id) = recipes::custom_display_id(name) {
        return custom_entry(name, id).map(|p| vec![(id, Cow::Owned(p))]);
    }
    if recipes::hides_data_pack_recipe(name) {
        return None;
    }
    catalog()
        .recipes
        .get(name)
        .map(|entries| entries.iter().map(|d| (d.id, Cow::Borrowed(d.payload))).collect())
}

/// The recipe name behind a display id the client sent.
pub fn name_of_display(id: u32) -> Option<&'static str> {
    if let Some(name) = recipes::custom_name_of_display(id) {
        return Some(name);
    }
    let name = catalog().names_by_display.get(&id).copied()?;
    (!recipes::hides_data_pack_recipe(name)).then_some(name)
}

fn read_varint(data: &[u8], at: &mut usize) -> Option<u32> {
    let mut v = 0u32;
    for shift in (0..35).step_by(7) {
        let b = *data.get(*at)?;
        *at += 1;
        v |= u32::from(b & 0x7F) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// The `UPDATE_RECIPES` payload: the data pack's property sets and stonecutter list, with the stonecutting recipes
/// added at run time appended to the list and the removed ones taken out.
pub fn update_recipes() -> Cow<'static, [u8]> {
    let base = catalog().update_recipes;
    if recipes::generation() == 0 {
        return Cow::Borrowed(base);
    }
    let rebuilt = (|| {
        let mut at = 0usize;
        // item sets: key string, then a list of item ids
        let sets = read_varint(base, &mut at)?;
        for _ in 0..sets {
            let len = read_varint(base, &mut at)? as usize;
            at += len;
            let items = read_varint(base, &mut at)?;
            for _ in 0..items {
                read_varint(base, &mut at)?;
            }
        }
        let mut out = base.get(..at)?.to_vec();
        let stonecutting = recipes::stonecutting();
        varint(&mut out, stonecutting.len() as u32);
        for r in stonecutting {
            ingredient(&mut out, &[r.ingredient as u16]);
            // SelectableRecipe: the option display
            let mut result = Vec::new();
            slot_result(&mut result, r.result_item, r.result_count);
            out.extend_from_slice(&result);
        }
        Some(out)
    })();
    rebuilt.map_or(Cow::Borrowed(base), Cow::Owned)
}

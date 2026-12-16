//! Enchantment registry (`data/enchantments.bin`, magic `MCSH`: count `u32`, then name and
//! maximum level `u8` per enchantment).
//!
//! Ids are the entries of the `minecraft:enchantment` registry sorted by name, which is
//! the order `cargo xtask gen` uses for the synchronized registry in the protocol crates
//! (and therefore the network ids sent to clients). Max levels come from
//! `data/minecraft/enchantment/*.json`.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::{Reader, u32_at};

static BLOB: &[u8] = include_bytes!("../data/enchantments.bin");

/// Number of enchantments; valid ids are `0..COUNT`.
pub const COUNT: u32 = u32_at(BLOB, 8);

#[derive(Default)]
struct Table {
    list: Vec<(&'static str, u8)>,
    ids: HashMap<&'static str, u32>,
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| parse().unwrap_or_default())
}

fn parse() -> Option<Table> {
    let mut r = Reader { data: BLOB, at: 0 };
    r.header(b"MCSH")?;
    let n = r.u32()?;
    let mut t = Table::default();
    for id in 0..n {
        let name = r.str()?;
        t.list.push((name, r.u8()?));
        t.ids.insert(name, id);
    }
    Some(t)
}

/// Id of the enchantment called `name` (e.g. `"minecraft:fortune"`).
pub fn id(name: &str) -> Option<u32> {
    table().ids.get(name).copied()
}

/// Registry name of enchantment `id`.
pub fn name(id: u32) -> Option<&'static str> {
    table().list.get(id as usize).map(|e| e.0)
}

/// Maximum level of enchantment `id`.
pub fn max_level(id: u32) -> Option<u8> {
    table().list.get(id as usize).map(|e| e.1)
}

static RULES: &[u8] = include_bytes!("../data/enchant_rules.bin");

/// The enchanting rules of one enchantment (`data/minecraft/enchantment/*.json`).
#[derive(Debug, Clone, Default)]
pub struct Rules {
    pub weight: u8,
    pub anvil_cost: u8,
    pub min_cost: (i32, i32),
    pub max_cost: (i32, i32),
    /// In the `in_enchanting_table` tag.
    pub in_enchanting_table: bool,
    pub treasure: bool,
    pub curse: bool,
    pub tradeable: bool,
    /// Position in the `in_enchanting_table` tag (`u8::MAX`: not in it).
    pub table_order: u8,
    /// Enchantment ids that cannot be combined with this one.
    pub exclusive: Vec<u8>,
    /// Items the enchantment may be applied to (sorted item ids).
    pub supported: &'static [u16],
    /// Items the enchanting table offers it for (sorted item ids).
    pub primary: &'static [u16],
}

#[derive(Default)]
struct RuleTable {
    enchantability: Vec<u8>,
    rules: Vec<Rules>,
    /// `repairable` component: (item, sorted repair materials), sorted by item.
    repairable: Vec<(u16, &'static [u16])>,
}

fn rule_table() -> &'static RuleTable {
    static T: OnceLock<RuleTable> = OnceLock::new();
    T.get_or_init(|| parse_rules().unwrap_or_default())
}

fn id_list(r: &mut Reader) -> Option<&'static [u16]> {
    let n = usize::from(r.u16()?);
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        v.push(r.u16()?);
    }
    // Leaked once: the table lives for the whole process.
    Some(Box::leak(v.into_boxed_slice()))
}

fn parse_rules() -> Option<RuleTable> {
    let mut r = Reader { data: RULES, at: 0 };
    r.header(b"MCSQ")?;
    let items = r.u32()? as usize;
    let mut table = RuleTable::default();
    for _ in 0..items {
        table.enchantability.push(r.u8()?);
    }
    let count = r.u32()?;
    for _ in 0..count {
        let weight = r.u8()?;
        let anvil_cost = r.u8()?;
        let min_cost = (r.i32()?, r.i32()?);
        let max_cost = (r.i32()?, r.i32()?);
        let flags = r.u8()?;
        let table_order = r.u8()?;
        let n = r.u8()?;
        let mut exclusive = Vec::new();
        for _ in 0..n {
            exclusive.push(r.u8()?);
        }
        let supported = id_list(&mut r)?;
        let primary = id_list(&mut r)?;
        table.rules.push(Rules {
            weight,
            anvil_cost,
            min_cost,
            max_cost,
            in_enchanting_table: flags & 1 != 0,
            treasure: flags & 2 != 0,
            curse: flags & 4 != 0,
            tradeable: flags & 8 != 0,
            table_order,
            exclusive,
            supported,
            primary,
        });
    }
    let repairable = r.u32()?;
    for _ in 0..repairable {
        let item = r.u16()?;
        table.repairable.push((item, id_list(&mut r)?));
    }
    Some(table)
}

/// Whether `material` repairs `item` on an anvil (`Repairable.isValidRepairItem`).
pub fn is_repair_material(item: u32, material: u32) -> bool {
    let (Ok(item), Ok(material)) = (u16::try_from(item), u16::try_from(material)) else {
        return false;
    };
    let table = &rule_table().repairable;
    table
        .binary_search_by_key(&item, |(i, _)| *i)
        .ok()
        .is_some_and(|n| table[n].1.binary_search(&material).is_ok())
}

/// Enchanting rules of enchantment `id`.
pub fn rules(id: u32) -> Option<&'static Rules> {
    rule_table().rules.get(id as usize)
}

/// The `enchantable` component of `item`: how good its enchantments tend to be (0: none).
pub fn enchantability(item: u32) -> u8 {
    rule_table()
        .enchantability
        .get(item as usize)
        .copied()
        .unwrap_or(0)
}

impl Rules {
    /// `Enchantment.getMinCost`.
    pub fn min_cost_at(&self, level: i32) -> i32 {
        self.min_cost.0 + self.min_cost.1 * (level - 1)
    }

    /// `Enchantment.getMaxCost`.
    pub fn max_cost_at(&self, level: i32) -> i32 {
        self.max_cost.0 + self.max_cost.1 * (level - 1)
    }

    pub fn supports(&self, item: u32) -> bool {
        u16::try_from(item).is_ok_and(|i| self.supported.binary_search(&i).is_ok())
    }

    pub fn is_primary(&self, item: u32) -> bool {
        u16::try_from(item).is_ok_and(|i| self.primary.binary_search(&i).is_ok())
    }
}

/// `Enchantment.areCompatible`: different enchantments that do not exclude each other.
pub fn compatible(a: u32, b: u32) -> bool {
    if a == b {
        return false;
    }
    let (Some(ra), Some(rb)) = (rules(a), rules(b)) else {
        return false;
    };
    !ra.exclusive.contains(&(b as u8)) && !rb.exclusive.contains(&(a as u8))
}

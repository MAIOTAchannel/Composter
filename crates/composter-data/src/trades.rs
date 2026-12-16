//! Villager and wandering trader trade sets of Java 26.3 (`data/villager_trades.tsv`, produced by
//! `docs/parity/game/gen_villager_trades.py` from `VillagerTrades` and its tags). A set is the
//! trade list of a profession level (`armorer/level_1`) or of the wandering trader
//! (`wandering_trader/common`), in the order of the vanilla `HolderSet`, which the random pick
//! indexes into.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::items;

static TSV: &str = include_str!("../data/villager_trades.tsv");

/// What a trade does to the item it gives (`given_item_modifier`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    None,
    /// `EnchantWithLevels` 5..=19 over the enchantments of traded equipment, price grows by the levels.
    EnchantItem,
    /// A random tradeable enchantment on a book, price `2 + rand(5 + 10 * level) + 3 * level`.
    EnchantBook,
    /// Leather armor with 1 + binomial(2, 0.75) random dyes.
    Dyed,
    /// Suspicious stew with one of the farmer's effects.
    Stew,
    /// Tipped arrows with a random tradeable potion.
    TippedArrow,
    /// A long invisibility potion.
    LongInvisibility,
    /// An exploration map: needs structures, which are not generated, so the trade is discarded.
    ExplorerMap,
}

/// Villager type names by `minecraft:villager_type` protocol id.
pub const VILLAGER_TYPES: [&str; 7] = [
    "desert", "jungle", "plains", "savanna", "snow", "swamp", "taiga",
];

#[derive(Debug, Clone)]
pub struct TradeDef {
    pub wants: u32,
    /// `wants` must be a water bottle (`potion_contents` = water).
    pub wants_water_bottle: bool,
    pub wants_count: u8,
    pub wants2: Option<(u32, u8)>,
    pub gives: u32,
    pub gives_count: u8,
    pub max_uses: i32,
    pub xp: i32,
    pub price_multiplier: f32,
    pub modifier: Modifier,
    /// Villager types the trade is restricted to (empty: any).
    pub villager_types: Vec<u8>,
    /// `double_trade_price_enchantments`: a treasure enchantment doubles the extra price.
    pub double_price: bool,
}

fn table() -> &'static HashMap<&'static str, Vec<TradeDef>> {
    static T: OnceLock<HashMap<&'static str, Vec<TradeDef>>> = OnceLock::new();
    T.get_or_init(|| {
        let mut sets: HashMap<&'static str, Vec<TradeDef>> = HashMap::new();
        for line in TSV.lines().filter(|l| !l.is_empty()) {
            let f: Vec<&'static str> = line.split('\t').collect();
            if f.len() < 13 {
                continue;
            }
            let item = |n: &str| items::id(&format!("minecraft:{n}"));
            let (water, wants_name) = match f[1].strip_suffix("[water]") {
                Some(base) => (true, base),
                None => (false, f[1]),
            };
            let (Some(wants), Some(gives)) = (item(wants_name), item(f[5])) else {
                continue;
            };
            let wants2 = if f[3] == "-" {
                None
            } else {
                match item(f[3]) {
                    Some(i) => Some((i, f[4].parse().unwrap_or(1))),
                    None => continue,
                }
            };
            let modifier = match f[10] {
                "enchant_item" => Modifier::EnchantItem,
                "enchant_book" => Modifier::EnchantBook,
                "dyed" => Modifier::Dyed,
                "stew" => Modifier::Stew,
                "tipped_arrow" => Modifier::TippedArrow,
                "long_invisibility" => Modifier::LongInvisibility,
                "explorer_map" => Modifier::ExplorerMap,
                _ => Modifier::None,
            };
            let villager_types = if f[11] == "-" {
                Vec::new()
            } else {
                f[11]
                    .split(',')
                    .filter_map(|t| VILLAGER_TYPES.iter().position(|v| *v == t))
                    .map(|p| p as u8)
                    .collect()
            };
            sets.entry(f[0]).or_default().push(TradeDef {
                wants,
                wants_water_bottle: water,
                wants_count: f[2].parse().unwrap_or(1),
                wants2,
                gives,
                gives_count: f[6].parse().unwrap_or(1),
                max_uses: f[7].parse().unwrap_or(4),
                xp: f[8].parse().unwrap_or(1),
                price_multiplier: f[9].parse().unwrap_or(0.0),
                modifier,
                villager_types,
                double_price: f.get(12).is_some_and(|x| x.contains("double")),
            });
        }
        sets
    })
}

/// The trades of set `name` (`"farmer/level_2"`); empty for an unknown set.
pub fn set(name: &str) -> &'static [TradeDef] {
    table().get(name).map_or(&[], Vec::as_slice)
}

/// Names of every trade set.
pub fn set_names() -> impl Iterator<Item = &'static str> {
    table().keys().copied()
}

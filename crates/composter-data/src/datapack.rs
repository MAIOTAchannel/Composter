//! The vanilla data pack content the command layer reads as JSON: all loot tables and all
//! advancements (reduced to parent, display, criteria triggers, requirements and rewards).
//!
//! Both files are written by `docs/parity/game/gen_command_data.py` from the server jar. Ids have no
//! namespace (`blocks/stone`, `adventure/root`); the namespace is always `minecraft`.

use std::sync::OnceLock;

use serde_json::{Map, Value};

static LOOT: &str = include_str!("../data/loot_tables.json");
static ADVANCEMENTS: &str = include_str!("../data/advancements.json");
static TRIAL_SPAWNERS: &str = include_str!("../data/trial_spawner_configs.json");
static TITLES: &str = include_str!("../data/advancement_titles.json");

fn parse(text: &str) -> Map<String, Value> {
    match serde_json::from_str(text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// Every loot table by id without namespace.
pub fn loot_tables() -> &'static Map<String, Value> {
    static TABLES: OnceLock<Map<String, Value>> = OnceLock::new();
    TABLES.get_or_init(|| parse(LOOT))
}

/// One loot table; the id may carry the `minecraft:` namespace.
pub fn loot_table(id: &str) -> Option<&'static Value> {
    loot_tables().get(id.strip_prefix("minecraft:").unwrap_or(id))
}

/// One `trial_spawner` registry entry (`trial_chamber/melee/zombie/normal`); the id may carry the
/// `minecraft:` namespace. Written by `docs/parity/game/gen_trial_spawner_configs.py`.
pub fn trial_spawner_config(id: &str) -> Option<&'static Value> {
    static CONFIGS: OnceLock<Map<String, Value>> = OnceLock::new();
    CONFIGS
        .get_or_init(|| parse(TRIAL_SPAWNERS))
        .get(id.strip_prefix("minecraft:").unwrap_or(id))
}

/// Every advancement by id without namespace.
pub fn advancements() -> &'static Map<String, Value> {
    static ADV: OnceLock<Map<String, Value>> = OnceLock::new();
    ADV.get_or_init(|| parse(ADVANCEMENTS))
}

/// One advancement; the id may carry the `minecraft:` namespace.
pub fn advancement(id: &str) -> Option<&'static Value> {
    advancements().get(id.strip_prefix("minecraft:").unwrap_or(id))
}

/// The en_us title of a displayed advancement (id without namespace).
pub fn advancement_title(id: &str) -> Option<&'static str> {
    static T: OnceLock<Map<String, Value>> = OnceLock::new();
    T.get_or_init(|| parse(TITLES))
        .get(id.strip_prefix("minecraft:").unwrap_or(id))?
        .get(0)?
        .as_str()
}

/// The ids (without namespace) of the advancements whose parent is `id`, in id order.
pub fn advancement_children(id: &str) -> &'static [String] {
    static C: OnceLock<std::collections::HashMap<String, Vec<String>>> = OnceLock::new();
    let map = C.get_or_init(|| {
        let mut out: std::collections::HashMap<String, Vec<String>> = Default::default();
        for (key, value) in advancements() {
            if let Some(parent) = value.get("parent").and_then(Value::as_str) {
                out.entry(parent.strip_prefix("minecraft:").unwrap_or(parent).to_owned())
                    .or_default()
                    .push(key.clone());
            }
        }
        out
    });
    map.get(id.strip_prefix("minecraft:").unwrap_or(id))
        .map_or(&[], Vec::as_slice)
}

/// One criterion of an advancement that fires on a trigger type.
pub struct TriggerEntry {
    pub advancement: &'static str,
    pub criterion: &'static str,
    /// The `conditions` object of the criterion, if it has one.
    pub conditions: Option<&'static Value>,
}

/// Every criterion that listens to the trigger type `trigger` (`inventory_changed`, with or
/// without the `minecraft:` namespace), in advancement id order.
pub fn trigger_entries(trigger: &str) -> &'static [TriggerEntry] {
    type Index = std::collections::HashMap<&'static str, Vec<TriggerEntry>>;
    static INDEX: OnceLock<Index> = OnceLock::new();
    let index = INDEX.get_or_init(|| {
        let mut out: Index = Default::default();
        for (id, advancement) in advancements() {
            let Some(criteria) = advancement["criteria"].as_object() else {
                continue;
            };
            for (name, kind) in criteria {
                let Some(kind) = kind.as_str() else { continue };
                out.entry(kind.strip_prefix("minecraft:").unwrap_or(kind))
                    .or_default()
                    .push(TriggerEntry {
                        advancement: id,
                        criterion: name,
                        conditions: advancement["conditions"].get(name),
                    });
            }
        }
        out
    });
    index
        .get(trigger.strip_prefix("minecraft:").unwrap_or(trigger))
        .map_or(&[], Vec::as_slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_pack_is_present() {
        assert!(loot_table("minecraft:chests/simple_dungeon").is_some());
        assert!(loot_table("blocks/stone").is_some());
        let root = advancement("story/root").unwrap();
        assert_eq!(root["criteria"]["crafting_table"], "minecraft:inventory_changed");
        assert!(advancements().len() > 1800);
    }
}

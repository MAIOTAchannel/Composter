//! The data pack state for the Bukkit `DataPackManager`, the advancements plugins add at runtime
//! (`UnsafeValues.loadAdvancement` / `removeAdvancement`) and the vanilla item and potion data the
//! `UnsafeValues` asks for.
//!
//! Operations (strings in, strings out, `None` is the failure answer):
//! * `datapacks` -> one line per pack, in load order, fields separated by U+001F: id, enabled (0/1),
//!   required (0/1), source (`built_in` / `world`), title, description, min format major and minor, max
//!   format major and minor, compatibility (`compatible` / `old` / `new`), requested features (comma list).
//! * `adv_load id json` -> `[]`: registers the advancement and writes it to the world's `bukkit` data
//!   pack (`datapacks/bukkit/data/<ns>/advancement/<path>.json`), like CraftBukkit does.
//! * `adv_remove id` -> `[]` when an advancement of a plugin or of a data pack was removed.
//! * `item_modifiers item` -> the default attribute modifiers of the item (`attribute, amount, operation,
//!   slot group, modifier id` joined by U+001F), as its `attribute_modifiers` component holds them.
//! * `potion_data name` -> `[flags, effect...]`: `flags` is `upgradeable,extendable,instant` (0/1 each), an
//!   effect is `name,duration,amplifier` (`PotionType.InternalPotionData`); `None` for an unknown potion.
//! * `item_modify args` with one stack -> the stack with the component patch `[a=b,...]` applied
//!   (`UnsafeValues.modifyItemStack`; the components the item parser of the commands knows).

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use super::Game;

/// The data pack format of Java Edition 26.3 (`SharedConstants.DATA_PACK_FORMAT_MAJOR` / `MINOR`).
pub(super) const PACK_FORMAT: (i32, i32) = (121, 0);
const SEP: char = '\u{1f}';

/// An advancement definition: one of the built-in data pack or one added at runtime.
pub(super) enum AdvDef {
    Static(&'static Value),
    Custom(Arc<Value>),
}

impl Deref for AdvDef {
    type Target = Value;

    fn deref(&self) -> &Value {
        match self {
            AdvDef::Static(v) => v,
            AdvDef::Custom(v) => v,
        }
    }
}

/// What `pack.mcmeta` says.
#[derive(Debug, PartialEq)]
pub(super) struct PackMeta {
    pub description: String,
    pub min: (i32, i32),
    pub max: (i32, i32),
    pub features: Vec<String>,
}

fn flatten_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(list) => list.iter().map(flatten_text).collect(),
        Value::Object(o) => {
            let mut out = String::new();
            if let Some(t) = o.get("text").and_then(Value::as_str) {
                out.push_str(t);
            } else if let Some(t) = o.get("translate").and_then(Value::as_str) {
                out.push_str(t);
            }
            if let Some(extra) = o.get("extra") {
                out.push_str(&flatten_text(extra));
            }
            out
        }
        _ => String::new(),
    }
}

/// A pack format: `121` or `[121, 1]`.
fn format_of(v: &Value) -> Option<(i32, i32)> {
    match v {
        Value::Number(n) => Some((i32::try_from(n.as_i64()?).ok()?, 0)),
        Value::Array(a) => Some((
            i32::try_from(a.first()?.as_i64()?).ok()?,
            a.get(1).and_then(Value::as_i64).and_then(|m| i32::try_from(m).ok()).unwrap_or(0),
        )),
        _ => None,
    }
}

/// `PackMetadata` of a `pack.mcmeta` text: the description, the supported format range (`min_format` /
/// `max_format`, or the older `pack_format` with `supported_formats`) and the requested features.
pub(super) fn parse_meta(text: &str) -> PackMeta {
    let root: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let pack = &root["pack"];
    let mut min = format_of(&pack["min_format"]);
    let mut max = format_of(&pack["max_format"]);
    if min.is_none()
        && let Some(single) = format_of(&pack["pack_format"])
    {
        min = Some(single);
        max = Some(single);
        match &pack["supported_formats"] {
            v @ (Value::Number(_) | Value::Array(_)) => {
                if let Value::Array(a) = v {
                    if let (Some(lo), Some(hi)) = (a.first().and_then(format_of), a.get(1).and_then(format_of)) {
                        min = Some(lo);
                        max = Some(hi);
                    }
                } else if let Some(only) = format_of(v) {
                    min = Some(only);
                    max = Some(only);
                }
            }
            Value::Object(o) => {
                if let (Some(lo), Some(hi)) =
                    (o.get("min_inclusive").and_then(format_of), o.get("max_inclusive").and_then(format_of))
                {
                    min = Some(lo);
                    max = Some(hi);
                }
            }
            _ => {}
        }
    }
    let min = min.unwrap_or((0, 0));
    let features = root["features"]["enabled"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|f| f.strip_prefix("minecraft:").unwrap_or(f).to_owned())
                .collect()
        })
        .unwrap_or_default();
    PackMeta { description: flatten_text(&pack["description"]), min, max: max.unwrap_or(min), features }
}

/// `PackCompatibility.forVersion`: `old` when the pack ends before the current format, `new` when it
/// starts after it.
fn compatibility(min: (i32, i32), max: (i32, i32)) -> &'static str {
    if max < PACK_FORMAT {
        "old"
    } else if min > PACK_FORMAT {
        "new"
    } else {
        "compatible"
    }
}

/// Where plugin advancements are written: the `bukkit` pack of the world.
fn bukkit_pack(datapacks: &Path) -> PathBuf {
    datapacks.join("bukkit")
}

fn valid_part(s: &str, extra: &[char]) -> bool {
    !s.is_empty() && s.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.') || extra.contains(&c))
}

/// `namespace:path` of a valid advancement id, `minecraft` for a bare path.
fn full_id(id: &str) -> Option<(String, String)> {
    let (ns, path) = id.split_once(':').unwrap_or(("minecraft", id));
    (valid_part(ns, &[]) && valid_part(path, &['/']) && !path.contains("//")).then(|| (ns.to_owned(), path.to_owned()))
}

impl Game {
    /// One advancement: the built-in data pack first, then the ones added at runtime (by full id).
    pub(super) fn advancement_def(&self, id: &str) -> Option<AdvDef> {
        if let Some(v) = composter_data::datapack::advancement(id) {
            return Some(AdvDef::Static(v));
        }
        let key = if id.contains(':') { id.to_owned() } else { format!("minecraft:{id}") };
        self.funcs.custom_advancements.get(&key).cloned().map(AdvDef::Custom)
    }

    fn datapack_lines(&self) -> Vec<String> {
        self.funcs
            .packs
            .iter()
            .map(|pack| {
                let meta = match &pack.dir {
                    Some(_) => parse_meta(&pack.meta_text()),
                    None => PackMeta {
                        description: "The default data for Minecraft".into(),
                        min: PACK_FORMAT,
                        max: PACK_FORMAT,
                        features: Vec::new(),
                    },
                };
                let (title, source, required) = match &pack.dir {
                    Some(_) => (pack.id.strip_prefix("file/").unwrap_or(&pack.id).to_owned(), "world", "0"),
                    None => ("Default".to_owned(), "built_in", "1"),
                };
                let fields = [
                    pack.id.clone(),
                    u8::from(pack.enabled).to_string(),
                    required.to_owned(),
                    source.to_owned(),
                    title,
                    meta.description,
                    meta.min.0.to_string(),
                    meta.min.1.to_string(),
                    meta.max.0.to_string(),
                    meta.max.1.to_string(),
                    compatibility(meta.min, meta.max).to_owned(),
                    meta.features.join(","),
                ];
                fields.join(&SEP.to_string())
            })
            .collect()
    }

    /// Registers `json` as the advancement `id`; false when it exists, is not valid or cannot be written.
    fn api_load_advancement(&mut self, id: &str, json: &str) -> bool {
        let Some((ns, path)) = full_id(id) else { return false };
        let key = format!("{ns}:{path}");
        if self.advancement_def(&key).is_some() {
            return false;
        }
        let Ok(value) = serde_json::from_str::<Value>(json) else { return false };
        // `Advancement.CODEC`: an object whose `criteria` hold at least one trigger.
        let valid = value
            .get("criteria")
            .and_then(Value::as_object)
            .is_some_and(|c| !c.is_empty() && c.values().all(|c| c.get("trigger").and_then(Value::as_str).is_some()));
        if !valid {
            return false;
        }
        if let Some(datapacks) = self.funcs.dir.clone() {
            let pack = bukkit_pack(&datapacks);
            let file = pack.join("data").join(&ns).join("advancement").join(format!("{path}.json"));
            let write = || -> std::io::Result<()> {
                if let Some(parent) = file.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let meta = pack.join("pack.mcmeta");
                if !meta.is_file() {
                    let text = serde_json::json!({ "pack": {
                        "description": "Data pack for resources provided by Bukkit plugins",
                        "min_format": PACK_FORMAT.0,
                        "max_format": PACK_FORMAT.0,
                    }});
                    std::fs::write(&meta, serde_json::to_string_pretty(&text)?)?;
                }
                std::fs::write(&file, json)
            };
            if let Err(e) = write() {
                tracing::warn!("Failed to save advancement {key}: {e}");
                return false;
            }
        }
        let value = Arc::new(value);
        if self.funcs.dir.is_some() && !self.funcs.packs.iter().any(|p| p.id == "file/bukkit") {
            // The pack was just created: the pack list learns about it.
            self.load_packs();
        }
        self.funcs.custom_advancements.insert(key, value);
        true
    }

    /// Takes the advancement `id` of a plugin or data pack away, with its file in the `bukkit` pack and the
    /// progress of the players.
    fn api_remove_advancement(&mut self, id: &str) -> bool {
        let Some((ns, path)) = full_id(id) else { return false };
        let key = format!("{ns}:{path}");
        if self.funcs.custom_advancements.remove(&key).is_none() {
            return false;
        }
        if let Some(datapacks) = &self.funcs.dir {
            let file = bukkit_pack(datapacks).join("data").join(&ns).join("advancement").join(format!("{path}.json"));
            let _ = std::fs::remove_file(file);
        }
        let progress_key = if ns == "minecraft" { path } else { key };
        for player in &mut self.players {
            player.advancements.remove(&progress_key);
        }
        true
    }

    pub(super) fn api_op_datapacks(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        let text = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
        match op {
            "datapacks" => Some(self.datapack_lines()),
            "adv_load" => self.api_load_advancement(text(0), text(1)).then(Vec::new),
            "adv_remove" => self.api_remove_advancement(text(0)).then(Vec::new),
            "item_modifiers" => item_modifiers(text(0)),
            "potion_data" => potion_data(text(0)),
            _ => None,
        }
    }
}

/// The `attribute_modifiers` component of the item `name` (`minecraft:diamond_sword`): the weapon
/// attributes of `Item.createAttributes` and the armor ones of `ArmorMaterial.createAttributes`.
fn item_modifiers(name: &str) -> Option<Vec<String>> {
    use composter_data::items::{self as item_data, EquipSlot};
    let item = composter_data::items::id(&if name.contains(':') { name.to_owned() } else { format!("minecraft:{name}") })?;
    let line = |attribute: &str, amount: f32, group: &str, id: &str| {
        [attribute, &f64::from(amount).to_string(), "add_value", group, id].join(&SEP.to_string())
    };
    let mut out = Vec::new();
    if let Some(attack) = item_data::attack(item) {
        out.push(line("minecraft:attack_damage", attack.damage, "mainhand", "minecraft:base_attack_damage"));
        out.push(line("minecraft:attack_speed", attack.speed, "mainhand", "minecraft:base_attack_speed"));
    }
    if let Some(armor) = item_data::armor(item) {
        let (group, id) = match armor.slot {
            EquipSlot::Head => ("head", "minecraft:armor.helmet"),
            EquipSlot::Chest => ("chest", "minecraft:armor.chestplate"),
            EquipSlot::Legs => ("legs", "minecraft:armor.leggings"),
            EquipSlot::Feet => ("feet", "minecraft:armor.boots"),
            EquipSlot::Body => ("body", "minecraft:armor.body"),
            EquipSlot::Offhand => ("offhand", "minecraft:armor.offhand"),
            EquipSlot::Saddle => ("saddle", "minecraft:armor.saddle"),
            EquipSlot::MainHand => ("mainhand", "minecraft:armor.mainhand"),
        };
        out.push(line("minecraft:armor", armor.armor, group, id));
        if armor.toughness > 0.0 {
            out.push(line("minecraft:armor_toughness", armor.toughness, group, id));
        }
        if armor.knockback_resistance > 0.0 {
            out.push(line("minecraft:knockback_resistance", armor.knockback_resistance, group, id));
        }
    }
    Some(out)
}

/// The effects of the potion `name` and whether `strong_` and `long_` variants of it exist
/// (`CraftPotionType`).
fn potion_data(name: &str) -> Option<Vec<String>> {
    use composter_data::alchemy;
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    let potion = alchemy::potion_by_name(name)?;
    let flag = |b: bool| u8::from(b).to_string();
    let mut out = vec![[
        flag(alchemy::potion_by_name(&format!("strong_{name}")).is_some()),
        flag(alchemy::potion_by_name(&format!("long_{name}")).is_some()),
        flag(potion.has_instant_effects()),
    ]
    .join(",")];
    for effect in potion.effects.iter() {
        out.push(format!("{},{},{}", effect.0, effect.1, effect.2));
    }
    Some(out)
}

impl Game {
    /// The operations that carry item stacks (`CoreApi::ext_op_stacks`).
    pub(super) fn api_op_stacks_more(
        &mut self,
        op: &str,
        a: &[String],
        items: Vec<Option<composter_world::ItemStack>>,
    ) -> Option<(Vec<String>, Vec<Option<composter_world::ItemStack>>)> {
        match op {
            // x, y, z -> [] and the key item of the vault (none when it has no key)
            "vault_key_get" => {
                let pos = composter_world::BlockPos::new(a.first()?.parse().ok()?, a.get(1)?.parse().ok()?, a.get(2)?.parse().ok()?);
                self.chunks.ensure(pos.chunk());
                Some((Vec::new(), vec![self.vault_at(pos)?.key_item.clone()]))
            }
            // x, y, z, the key item (air: none)
            "vault_key_set" => {
                let pos = composter_world::BlockPos::new(a.first()?.parse().ok()?, a.get(1)?.parse().ok()?, a.get(2)?.parse().ok()?);
                self.chunks.ensure(pos.chunk());
                let key = items.into_iter().next().flatten();
                self.vault_mut(pos)?.key_item = key;
                self.send_block_entity(pos);
                Some((Vec::new(), Vec::new()))
            }
            "item_modify" => {
                let stack = items.into_iter().next().flatten()?;
                let spec = format!("{}{}", composter_data::items::name(stack.item)?, a.first().map_or("", String::as_str));
                let patch = super::commands::parse_item_spec(&spec).ok()?;
                Some((Vec::new(), vec![Some(patched(stack, patch))]))
            }
            _ => None,
        }
    }
}

/// `ItemStack.applyComponents`: the components `patch` sets replace those of `stack`.
fn patched(mut stack: composter_world::ItemStack, patch: composter_world::ItemStack) -> composter_world::ItemStack {
    if patch.damage != 0 {
        stack.damage = patch.damage;
    }
    if let Some(patch) = patch.meta.as_deref() {
        let mut meta = stack.meta.as_deref().cloned().unwrap_or_default();
        if patch.custom_name.is_some() {
            meta.custom_name.clone_from(&patch.custom_name);
        }
        if !patch.lore.is_empty() {
            meta.lore.clone_from(&patch.lore);
        }
        if !patch.enchantments.is_empty() {
            meta.enchantments.clone_from(&patch.enchantments);
        }
        meta.unbreakable |= patch.unbreakable;
        stack.meta = Some(std::sync::Arc::new(meta));
    }
    stack
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_current_pack_format_is_compatible() {
        let meta = parse_meta(r#"{"pack":{"description":"Hi","min_format":121,"max_format":121}}"#);
        assert_eq!(meta, PackMeta { description: "Hi".into(), min: (121, 0), max: (121, 0), features: vec![] });
        assert_eq!(compatibility(meta.min, meta.max), "compatible");
    }

    #[test]
    fn old_and_new_packs_are_told_apart() {
        let old = parse_meta(r#"{"pack":{"description":{"text":"A","extra":["b"]},"pack_format":48}}"#);
        assert_eq!((old.description.as_str(), old.min, old.max), ("Ab", (48, 0), (48, 0)));
        assert_eq!(compatibility(old.min, old.max), "old");
        let new = parse_meta(r#"{"pack":{"description":"","min_format":[122,1],"max_format":[123,0]}}"#);
        assert_eq!(new.min, (122, 1));
        assert_eq!(compatibility(new.min, new.max), "new");
        let ranged = parse_meta(
            r#"{"pack":{"description":"","pack_format":80,"supported_formats":{"min_inclusive":80,"max_inclusive":130}},
                "features":{"enabled":["minecraft:bundle"]}}"#,
        );
        assert_eq!((ranged.min, ranged.max), ((80, 0), (130, 0)));
        assert_eq!(ranged.features, vec!["bundle".to_owned()]);
        assert_eq!(compatibility(ranged.min, ranged.max), "compatible");
    }

    #[test]
    fn advancement_ids_need_a_valid_namespace_and_path() {
        assert_eq!(full_id("bukkit:plugin/first"), Some(("bukkit".into(), "plugin/first".into())));
        assert_eq!(full_id("first"), Some(("minecraft".into(), "first".into())));
        assert_eq!(full_id("Bad:Id"), None);
        assert_eq!(full_id("a:b//c"), None);
    }
}

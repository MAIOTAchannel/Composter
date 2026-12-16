//! The `minecraft:charged_projectiles` component of a loaded crossbow.
//!
//! The list is kept in the stack's retained disk components, in the same shape vanilla writes
//! to disk (`[{id, count, components?}]`), so it survives saving, comparison and plugin
//! round-trips without a field of its own in `ItemMeta`. Frontends read it through
//! [`charged_projectiles`] to show a loaded crossbow.

use std::sync::Arc;

use composter_data::items;
use composter_nbt::{Compound, Tag};
use composter_world::ItemDiskComponents;

use crate::session::{ItemMeta, ItemStack};

const CHARGED: &str = "minecraft:charged_projectiles";
const INTANGIBLE: &str = "minecraft:intangible_projectile";

/// One loaded projectile. `intangible` projectiles (extra multishot arrows, creative or
/// Infinity ammo) cannot be picked up again except by creative players.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChargedProjectile {
    pub stack: ItemStack,
    pub intangible: bool,
}

fn components_of(stack: &ItemStack) -> Compound {
    stack
        .meta
        .as_ref()
        .and_then(|m| m.disk_components.as_ref())
        .map(ItemDiskComponents::to_nbt)
        .unwrap_or_default()
}

/// The projectiles a crossbow is loaded with (empty when not loaded). Entries of an unknown
/// item are skipped.
pub fn charged_projectiles(crossbow: &ItemStack) -> Vec<ChargedProjectile> {
    let components = components_of(crossbow);
    let Some(Tag::List(entries)) = components.get(CHARGED) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let entry = entry.as_compound()?;
            let item = items::id(entry.get_str("id")?)?;
            let mut stack = ItemStack::new(item, 1);
            let mut intangible = false;
            if let Some(Tag::Compound(inner)) = entry.get("components") {
                let mut inner = inner.clone();
                intangible = inner.0.remove(INTANGIBLE).is_some();
                if !inner.is_empty() {
                    let disk = ItemDiskComponents::from_nbt(inner).ok()?;
                    stack.meta = Some(Arc::new(ItemMeta {
                        disk_components: Some(disk),
                        ..ItemMeta::default()
                    }));
                }
            }
            Some(ChargedProjectile { stack, intangible })
        })
        .collect()
}

/// Whether the crossbow is loaded.
pub fn is_charged(crossbow: &ItemStack) -> bool {
    !charged_projectiles(crossbow).is_empty()
}

/// Replaces the loaded projectiles of `crossbow` (an empty list unloads it).
pub fn set_charged_projectiles(crossbow: &mut ItemStack, loaded: &[ChargedProjectile]) {
    let mut components = components_of(crossbow);
    if loaded.is_empty() {
        components.0.remove(CHARGED);
    } else {
        let list = loaded
            .iter()
            .filter_map(|p| {
                let name = items::name(p.stack.item)?;
                let mut inner = components_of(&p.stack);
                if p.intangible {
                    inner.insert(INTANGIBLE, Tag::Compound(Compound::new()));
                }
                let mut entry = Compound::new()
                    .with("id", Tag::string(name))
                    .with("count", 1_i32);
                if !inner.is_empty() {
                    entry.insert("components", Tag::Compound(inner));
                }
                Some(Tag::Compound(entry))
            })
            .collect();
        components.insert(CHARGED, Tag::List(list));
    }
    let mut meta = crossbow
        .meta
        .as_deref()
        .cloned()
        .unwrap_or_default();
    meta.disk_components = if components.is_empty() {
        None
    } else {
        ItemDiskComponents::from_nbt(components).ok()
    };
    crossbow.meta = if meta == ItemMeta::default() {
        None
    } else {
        Some(Arc::new(meta))
    };
}

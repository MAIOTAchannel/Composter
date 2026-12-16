//! Reading and writing single data components kept in the retained disk components of an
//! [`ItemStack`] (the ones [`ItemMeta`] has no field of its own for: banner patterns, armor
//! trims, map ids ...). The shape is the one vanilla writes to disk.

use std::sync::Arc;

use composter_nbt::{Compound, Tag};
use composter_world::ItemDiskComponents;

use crate::session::{ItemMeta, ItemStack};

fn all(stack: &ItemStack) -> Compound {
    stack
        .meta
        .as_ref()
        .and_then(|m| m.disk_components.as_ref())
        .map(ItemDiskComponents::to_nbt)
        .unwrap_or_default()
}

/// The component `key` (with its `minecraft:` prefix) of `stack`.
pub(crate) fn get(stack: &ItemStack, key: &str) -> Option<Tag> {
    all(stack).get(key).cloned()
}

/// Whether `stack` has the component `key`.
pub(crate) fn has(stack: &ItemStack, key: &str) -> bool {
    stack
        .meta
        .as_ref()
        .and_then(|m| m.disk_components.as_ref())
        .is_some_and(|d| d.to_nbt().get(key).is_some())
}

/// Sets (`Some`) or removes (`None`) the component `key` of `stack`.
pub(crate) fn set(stack: &mut ItemStack, key: &str, value: Option<Tag>) {
    let mut components = all(stack);
    match value {
        Some(tag) => {
            components.insert(key, tag);
        }
        None => {
            components.0.remove(key);
        }
    }
    let mut meta = stack.meta.as_deref().cloned().unwrap_or_default();
    meta.disk_components = if components.is_empty() {
        None
    } else {
        ItemDiskComponents::from_nbt(components).ok()
    };
    stack.meta = if meta == ItemMeta::default() {
        None
    } else {
        Some(Arc::new(meta))
    };
}

//! The data components of a stack that matter to hanging entities and maps.
//!
//! They live in the stack's retained disk components (see [`crate::charged`]), in the shape
//! vanilla writes to disk: `minecraft:map_id` (an int), `minecraft:painting/variant` (an
//! identifier) and `minecraft:entity_data` (a compound with the entity's saved fields).

use std::sync::Arc;

use composter_nbt::{Compound, Tag};
use composter_world::ItemDiskComponents;

use crate::session::ItemStack;

/// A plain Java empty map tracks players. The Bedrock creative palette also
/// offers a non-locator variant; remember it using a vanilla custom_data patch.
pub fn empty_map_tracks(stack: &ItemStack) -> bool {
    let Some(Tag::Compound(custom)) = crate::components::get(stack, "minecraft:custom_data")
        else { return true };
    !matches!(custom.get("mcs:non_locator_map"), Some(Tag::Byte(1)))
}

pub fn non_locator_map(count: u8) -> Option<ItemStack> {
    let mut stack = ItemStack::new(composter_data::items::id("minecraft:map")?, count);
    let data = Compound::new().with("mcs:non_locator_map", Tag::Byte(1));
    crate::components::set(&mut stack, "minecraft:custom_data", Some(Tag::Compound(data)));
    Some(stack)
}

const LODESTONE: &str = "minecraft:lodestone_tracker";

/// A compass keeps the component (and the special name/glint) after losing its target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LodestoneTracker {
    pub target: Option<(String, composter_world::BlockPos)>,
    pub tracked: bool,
}

pub fn lodestone_tracker(stack: &ItemStack) -> Option<LodestoneTracker> {
    let Tag::Compound(c) = crate::components::get(stack, LODESTONE)? else {
        return None;
    };
    let target = match c.get("target") {
        None => None,
        Some(Tag::Compound(t)) => {
            let dim = t.get("dimension")?.as_str()?;
            let Tag::IntArray(v) = t.get("pos")? else { return None };
            let &[x, y, z] = v.as_slice() else { return None };
            Some((dim.to_owned(), composter_world::BlockPos::new(x, y, z)))
        }
        _ => return None,
    };
    Some(LodestoneTracker {
        target,
        tracked: !matches!(c.get("tracked"), Some(Tag::Byte(0))),
    })
}

pub(crate) fn set_lodestone(stack: &mut ItemStack, target: Option<(&str, composter_world::BlockPos)>) {
    let mut c = Compound::new();
    if let Some((dim, pos)) = target {
        let mut t = Compound::new();
        t.insert("dimension", Tag::String(dim.to_owned()));
        t.insert("pos", Tag::IntArray(vec![pos.x, pos.y, pos.z]));
        c.insert("target", Tag::Compound(t));
    }
    crate::components::set(stack, LODESTONE, Some(Tag::Compound(c)));
}

pub(crate) const MAP_POST_PROCESSING: &str = "minecraft:map_post_processing";

/// Network-only preview on a cartography table result: lock (0) or scale (1).
pub fn map_post_processing(stack: &ItemStack) -> Option<i32> {
    match crate::components::get(stack, MAP_POST_PROCESSING)? {
        Tag::Int(n @ 0..=1) => Some(n),
        _ => None,
    }
}

const MAP_ID: &str = "minecraft:map_id";
const PAINTING_VARIANT: &str = "minecraft:painting/variant";
const ENTITY_DATA: &str = "minecraft:entity_data";
const RECIPES: &str = "minecraft:recipes";

fn components_of(stack: &ItemStack) -> Compound {
    stack
        .meta
        .as_ref()
        .and_then(|m| m.disk_components.as_ref())
        .map(ItemDiskComponents::to_nbt)
        .unwrap_or_default()
}

fn int_of(tag: &Tag) -> Option<i32> {
    match tag {
        Tag::Int(v) => Some(*v),
        Tag::Short(v) => Some(i32::from(*v)),
        Tag::Byte(v) => Some(i32::from(*v)),
        _ => None,
    }
}

/// The `minecraft:map_id` of a filled map.
pub fn map_id(stack: &ItemStack) -> Option<i32> {
    components_of(stack).get(MAP_ID).and_then(int_of)
}

/// `stack` carrying the map `id` (the `minecraft:map_id` component).
pub fn with_map_id(mut stack: ItemStack, id: i32) -> ItemStack {
    let mut components = components_of(&stack);
    components.insert(MAP_ID, id);
    let mut meta = stack.meta.as_deref().cloned().unwrap_or_default();
    meta.disk_components = ItemDiskComponents::from_nbt(components).ok();
    stack.meta = Some(Arc::new(meta));
    stack
}

/// Whether `item` is a `MapItem` (the filled map and the explorer maps of the trades and chests).
pub fn is_map_item(item: u32) -> bool {
    composter_data::items::name(item).is_some_and(|n| n.ends_with("_map") && n != "minecraft:map")
}

/// The `minecraft:painting/variant` of a painting item (`minecraft:kebab`).
pub fn painting_variant(stack: &ItemStack) -> Option<String> {
    components_of(stack)
        .get(PAINTING_VARIANT)
        .and_then(Tag::as_str)
        .map(str::to_string)
}

/// The `minecraft:entity_data` of an item frame or painting item.
pub fn entity_data(stack: &ItemStack) -> Option<Compound> {
    match components_of(stack).get(ENTITY_DATA) {
        Some(Tag::Compound(c)) => Some(c.clone()),
        _ => None,
    }
}

/// The `minecraft:recipes` of a knowledge book (empty when the component is absent).
pub fn recipes(stack: &ItemStack) -> Vec<String> {
    match components_of(stack).get(RECIPES) {
        Some(Tag::List(list)) => list
            .iter()
            .filter_map(|t| t.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// `stack` with the given `minecraft:recipes` (test and command helper).
pub fn with_recipes(mut stack: ItemStack, recipes: &[&str]) -> ItemStack {
    let mut components = components_of(&stack);
    components.insert(
        RECIPES,
        Tag::List(recipes.iter().map(|r| Tag::String((*r).to_owned())).collect()),
    );
    let mut meta = stack.meta.as_deref().cloned().unwrap_or_default();
    meta.disk_components = ItemDiskComponents::from_nbt(components).ok();
    stack.meta = Some(Arc::new(meta));
    stack
}

/// `stack` with the given `minecraft:entity_data` (test and command helper).
pub fn with_entity_data(mut stack: ItemStack, data: Compound) -> ItemStack {
    let mut components = components_of(&stack);
    components.insert(ENTITY_DATA, Tag::Compound(data));
    let mut meta = stack.meta.as_deref().cloned().unwrap_or_default();
    meta.disk_components = ItemDiskComponents::from_nbt(components).ok();
    stack.meta = Some(Arc::new(meta));
    stack
}

/// The `minecraft:map_decorations` of a map item (`MapDecorations`): `(key, decoration type id,
/// x, z, rotation)`.
pub fn map_decorations(stack: &ItemStack) -> Vec<(String, String, f64, f64, f64)> {
    let components = components_of(stack);
    let Some(Tag::Compound(list)) = components.get("minecraft:map_decorations") else {
        return Vec::new();
    };
    let number = |tag: Option<&Tag>| match tag {
        Some(Tag::Int(v)) => f64::from(*v),
        Some(Tag::Short(v)) => f64::from(*v),
        Some(Tag::Byte(v)) => f64::from(*v),
        Some(Tag::Float(v)) => f64::from(*v),
        Some(Tag::Double(v)) => *v,
        Some(Tag::Long(v)) => *v as f64,
        _ => 0.0,
    };
    list.0
        .iter()
        .filter_map(|(key, entry)| {
            let Tag::Compound(entry) = entry else {
                return None;
            };
            let kind = entry.get("type").and_then(Tag::as_str)?;
            Some((
                key.clone(),
                kind.to_owned(),
                number(entry.get("x")),
                number(entry.get("z")),
                number(entry.get("rotation")),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::ItemMeta;

    #[test]
    fn a_map_id_round_trips_through_the_components() {
        let item = composter_data::items::id("minecraft:filled_map").unwrap();
        let stack = with_map_id(ItemStack::new(item, 1), 7);
        assert_eq!(map_id(&stack), Some(7));
        assert_eq!(map_id(&ItemStack::new(item, 1)), None);
        assert!(
            stack
                .meta
                .is_some_and(|m: Arc<ItemMeta>| m.disk_components.is_some())
        );
    }
}

//! The `minecraft:potion_contents` component of potions, splash and lingering potions and tipped
//! arrows (`PotionContents`).
//!
//! The component lives in the stack's retained disk components in the shape vanilla writes
//! (`{potion, custom_color, custom_effects, custom_name}`, or just the potion name), like
//! [`crate::charged`] does for crossbows, so it survives saving, comparison and plugin
//! round-trips without a field of its own in `ItemMeta`. Frontends and the game read it through
//! the functions here.

use std::sync::Arc;

use composter_data::alchemy;
use composter_data::items;
use composter_nbt::{Compound, Tag};
use composter_world::{EffectInstance, ItemDiskComponents, ItemMeta, ItemStack};

const OMINOUS_AMPLIFIER: &str = "minecraft:ominous_bottle_amplifier";

/// The optional patch. Unmodified ominous bottles have amplifier zero (level I).
pub fn ominous_amplifier(stack: &ItemStack) -> Option<u8> {
    if items::name(stack.item) != Some("minecraft:ominous_bottle") {
        return None;
    }
    match crate::components::get(stack, OMINOUS_AMPLIFIER)? {
        Tag::Int(n @ 0..=4) => Some(n as u8),
        Tag::Byte(n @ 0..=4) => Some(n as u8),
        _ => None,
    }
}

pub fn set_ominous_amplifier(stack: &mut ItemStack, value: u8) -> bool {
    if value > 4 || items::name(stack.item) != Some("minecraft:ominous_bottle") {
        return false;
    }
    crate::components::set(stack, OMINOUS_AMPLIFIER, Some(Tag::Int(i32::from(value))));
    true
}

const KEY: &str = "minecraft:potion_contents";
const SCALE_KEY: &str = "minecraft:potion_duration_scale";
/// `PotionContents.BASE_POTION_COLOR` as RGB (the colour of a potion without effects).
pub const BASE_POTION_COLOR: i32 = 0x385DC6;

/// What a potion item holds.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PotionContents {
    /// Registry key of the potion without the namespace (`long_swiftness`).
    pub potion: Option<String>,
    pub custom_color: Option<i32>,
    pub custom_effects: Vec<EffectInstance>,
    pub custom_name: Option<String>,
}

impl PotionContents {
    pub fn of_potion(name: &str) -> Self {
        Self {
            potion: Some(name.strip_prefix("minecraft:").unwrap_or(name).to_owned()),
            ..Self::default()
        }
    }

    /// The effects of the base potion followed by the custom ones (`getAllEffects`).
    pub fn all_effects(&self) -> Vec<EffectInstance> {
        let mut out = Vec::new();
        if let Some(def) = self.potion.as_deref().and_then(alchemy::potion_by_name) {
            out.extend(
                def.effects()
                    .map(|e| EffectInstance::new(e.effect, e.duration, e.amplifier)),
            );
        }
        out.extend(self.custom_effects.iter().cloned());
        out
    }

    pub fn has_effects(&self) -> bool {
        !self.all_effects().is_empty()
    }

    /// `PotionContents.is(potion)`: this exact potion without custom effects.
    pub fn is(&self, name: &str) -> bool {
        self.custom_effects.is_empty() && self.potion.as_deref() == Some(name)
    }

    /// The potion has an instant effect (`Potion.hasInstantEffects`).
    pub fn has_instant_effects(&self) -> bool {
        self.potion
            .as_deref()
            .and_then(alchemy::potion_by_name)
            .is_some_and(alchemy::PotionDef::has_instant_effects)
    }

    /// RGB colour: the custom one, or the average of the visible effects weighted by level.
    pub fn color(&self) -> i32 {
        if let Some(color) = self.custom_color {
            return color & 0xFF_FFFF;
        }
        let (mut r, mut g, mut b, mut weight) = (0u32, 0u32, 0u32, 0u32);
        for e in self.all_effects().iter().filter(|e| e.show_particles) {
            let Some(def) = alchemy::effect(e.effect) else {
                continue;
            };
            let level = u32::from(e.amplifier) + 1;
            r += level * (def.color >> 16 & 0xFF);
            g += level * (def.color >> 8 & 0xFF);
            b += level * (def.color & 0xFF);
            weight += level;
        }
        match (r.checked_div(weight), g.checked_div(weight), b.checked_div(weight)) {
            (Some(r), Some(g), Some(b)) => (r << 16 | g << 8 | b) as i32,
            _ => BASE_POTION_COLOR,
        }
    }
}

pub(crate) fn components_of(stack: &ItemStack) -> Compound {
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

pub(crate) fn parse(tag: &Tag) -> Option<PotionContents> {
    match tag {
        Tag::String(name) => Some(PotionContents::of_potion(name)),
        Tag::Compound(c) => {
            let potion = c
                .get_str("potion")
                .map(|n| n.strip_prefix("minecraft:").unwrap_or(n).to_owned());
            let custom_effects = match c.get("custom_effects") {
                Some(Tag::List(list)) => list
                    .iter()
                    .filter_map(Tag::as_compound)
                    .filter_map(alchemy::effect_from_nbt)
                    .collect(),
                _ => Vec::new(),
            };
            Some(PotionContents {
                potion,
                custom_color: c.get("custom_color").and_then(int_of),
                custom_effects,
                custom_name: c.get_str("custom_name").map(str::to_owned),
            })
        }
        _ => None,
    }
}

/// The potion contents of `stack`, `None` without the component.
pub fn contents_of(stack: &ItemStack) -> Option<PotionContents> {
    parse(components_of(stack).get(KEY)?)
}

/// `potion_duration_scale`: the stack's own value, else its item's default (lingering potion
/// `0.25`, tipped arrow `0.125`).
pub fn duration_scale(stack: &ItemStack) -> f32 {
    match components_of(stack).get(SCALE_KEY) {
        Some(Tag::Float(f)) => *f,
        Some(Tag::Double(f)) => *f as f32,
        _ => items::name(stack.item)
            .map_or(1.0, |n| alchemy::potion_duration_scale(n.strip_prefix("minecraft:").unwrap_or(n))),
    }
}

pub(crate) fn to_nbt(contents: &PotionContents) -> Tag {
    let mut c = Compound::new();
    if let Some(potion) = &contents.potion {
        c.insert("potion", format!("minecraft:{potion}"));
    }
    if let Some(color) = contents.custom_color {
        c.insert("custom_color", color);
    }
    if !contents.custom_effects.is_empty() {
        c.insert("custom_effects", alchemy::effects_to_nbt(&contents.custom_effects));
    }
    if let Some(name) = &contents.custom_name {
        c.insert("custom_name", name.as_str());
    }
    Tag::Compound(c)
}

/// Sets (or, with `None`, removes) the potion contents of `stack`.
pub fn set_contents(stack: &mut ItemStack, contents: Option<&PotionContents>) {
    let mut components = components_of(stack);
    match contents {
        Some(contents) => {
            components.insert(KEY, to_nbt(contents));
        }
        None => {
            components.0.remove(KEY);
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

/// A stack of `count` items called `item` (`minecraft:potion`) holding `potion`.
pub fn potion_stack(item: &str, potion: &str, count: u8) -> Option<ItemStack> {
    let id = items::id(&format!("minecraft:{}", item.strip_prefix("minecraft:").unwrap_or(item)))?;
    let mut stack = ItemStack::new(id, count);
    set_contents(&mut stack, Some(&PotionContents::of_potion(potion)));
    Some(stack)
}

/// Whether the item is a drinkable, splash or lingering potion.
pub fn is_potion_item(item: u32) -> bool {
    matches!(
        items::name(item),
        Some("minecraft:potion" | "minecraft:splash_potion" | "minecraft:lingering_potion")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_potion_and_custom_effects() {
        let mut stack = potion_stack("potion", "long_swiftness", 1).unwrap();
        let contents = contents_of(&stack).unwrap();
        assert_eq!(contents.potion.as_deref(), Some("long_swiftness"));
        let mut custom = contents.clone();
        custom.custom_effects.push(EffectInstance::new(19, 100, 2));
        custom.custom_color = Some(0x123456);
        set_contents(&mut stack, Some(&custom));
        assert_eq!(contents_of(&stack), Some(custom));
        set_contents(&mut stack, None);
        assert_eq!(contents_of(&stack), None);
        assert!(stack.meta.is_none());
    }

    #[test]
    fn plain_string_form_is_read() {
        let components = Compound::new().with(KEY, "minecraft:healing");
        let mut stack = ItemStack::new(items::id("minecraft:potion").unwrap(), 1);
        stack.meta = Some(Arc::new(ItemMeta {
            disk_components: ItemDiskComponents::from_nbt(components).ok(),
            ..ItemMeta::default()
        }));
        assert!(contents_of(&stack).unwrap().is("healing"));
    }

    #[test]
    fn colours_follow_vanilla() {
        // Water has no effects: the base colour. Speed is the colour of the effect.
        assert_eq!(PotionContents::of_potion("water").color(), BASE_POTION_COLOR);
        assert_eq!(PotionContents::of_potion("swiftness").color(), 3402751 & 0xFF_FFFF);
    }

    #[test]
    fn duration_scale_defaults_per_item() {
        let lingering = potion_stack("lingering_potion", "poison", 1).unwrap();
        assert_eq!(duration_scale(&lingering), 0.25);
        let arrow = potion_stack("tipped_arrow", "poison", 1).unwrap();
        assert_eq!(duration_scale(&arrow), 0.125);
        assert_eq!(duration_scale(&potion_stack("potion", "poison", 1).unwrap()), 1.0);
    }
}

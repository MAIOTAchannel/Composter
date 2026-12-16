//! Edition-agnostic game core: world state, tick loop and the frontend contract.

pub mod adventure;
pub mod bundle_move;
pub mod charged;
mod components;
mod config;
pub mod crafting;
pub mod extension;
mod game;
pub mod maps;
pub mod potion;
mod server;
pub mod session;
pub mod station_rules;
pub mod worlds;

pub use config::{CoreConfig, ServerResourcePack};
pub use server::{DimensionBackend, Server, ServerBuilder, ServerHandle};

/// Storage contract for players, world data and operators (defined next to the chunk storage
/// contract in `composter-world`).
pub use composter_world::persist;

/// The item components the frontends put on the wire, read from the retained disk components.
pub mod item_wire {
    use composter_nbt::Tag;

    use crate::session::ItemStack;

    /// The component `key` (with its `minecraft:` prefix) of `stack`.
    pub fn component(stack: &ItemStack, key: &str) -> Option<Tag> {
        crate::components::get(stack, key)
    }

    /// A literal 26.3 BlockItemStateProperties honey level, only for hives.
    pub fn hive_honey(stack: &ItemStack) -> Option<u8> {
        if !matches!(composter_data::items::name(stack.item), Some("minecraft:bee_nest" | "minecraft:beehive")) {
            return None;
        }
        let Tag::Compound(properties) = component(stack, "minecraft:block_state")? else {
            return None;
        };
        match properties.get_str("honey_level")?.as_bytes() {
            [level @ b'0'..=b'5'] => Some(*level - b'0'),
            _ => None,
        }
    }

    /// Read a bundle in Java order without changing the retained source components.
    /// A malformed list must not be projected as a partially empty inventory.
    pub fn bundle_contents(stack: &ItemStack) -> Option<Vec<ItemStack>> {
        match component(stack, "minecraft:bundle_contents") {
            None => Some(Vec::new()),
            Some(Tag::List(entries)) if entries.len() <= 64 => entries
                .iter()
                .map(|entry| {
                    let data = entry.as_compound()?;
                    if let Some(count) = data.get("count")
                        && !matches!(count, Tag::Int(1..=99))
                    {
                        return None;
                    }
                    crate::game::stack_from_nbt(data)
                })
                .collect(),
            _ => None,
        }
    }

    /// Bedrock metadata / sound order. Java's synchronized instrument registry
    /// is ordered differently; always translate through the namespaced key.
    pub const GOAT_HORNS: [&str; 8] = [
        "minecraft:ponder_goat_horn", "minecraft:sing_goat_horn",
        "minecraft:seek_goat_horn", "minecraft:feel_goat_horn",
        "minecraft:admire_goat_horn", "minecraft:call_goat_horn",
        "minecraft:yearn_goat_horn", "minecraft:dream_goat_horn",
    ];

    pub fn goat_horn(stack: &ItemStack) -> Option<usize> {
        if composter_data::items::name(stack.item) != Some("minecraft:goat_horn") { return None; }
        let Tag::String(value) = component(stack, "minecraft:instrument")? else { return None };
        GOAT_HORNS.iter().position(|name| *name == value)
    }

    pub fn set_goat_horn(stack: &mut ItemStack, variant: usize) -> bool {
        let Some(name) = GOAT_HORNS.get(variant) else { return false };
        if composter_data::items::name(stack.item) != Some("minecraft:goat_horn") { return false; }
        crate::components::set(stack, "minecraft:instrument", Some(Tag::String((*name).into())));
        true
    }

    /// Effect registry id and duration in ticks, shared by consumption and both frontends.
    pub fn stew_effects(stack: &ItemStack) -> Option<Vec<(u8, i32)>> {
        let Tag::List(entries) = component(stack, "minecraft:suspicious_stew_effects")? else { return None };
        entries.iter().map(|entry| {
            let data = entry.as_compound()?;
            let effect = composter_data::alchemy::effect_by_name(data.get_str("id")?)?;
            Some((effect.id, data.get_i32("duration").unwrap_or(160)))
        }).collect()
    }

    pub fn set_stew_effects(stack: &mut ItemStack, entries: &[(u8, i32)]) -> bool {
        if composter_data::items::name(stack.item) != Some("minecraft:suspicious_stew")
            || entries.len() > 256 { return false; }
        let mut list = Vec::with_capacity(entries.len());
        for &(id, duration) in entries {
            let Some(effect) = composter_data::alchemy::effect(id) else { return false };
            if duration < 0 { return false; }
            list.push(Tag::Compound(composter_nbt::Compound::new()
                .with("id", Tag::String(format!("minecraft:{}", effect.name)))
                .with("duration", Tag::Int(duration))));
        }
        crate::components::set(stack, "minecraft:suspicious_stew_effects", Some(Tag::List(list)));
        true
    }

    /// Some Bedrock stew flowers share identical Java effects. Keep only that
    /// provenance in vanilla custom_data so ordinary serialized stacks stay portable.
    pub fn set_stew_flower(stack: &mut ItemStack, flower: &str) {
        set_provenance(stack, "mcs:stew_flower", flower);
    }

    /// Bedrock has two non-effect mundane variants, Java only one.
    pub fn mark_long_mundane(stack: &mut ItemStack) {
        set_provenance(stack, "mcs:potion_variant", "long_mundane");
    }

    fn set_provenance(stack: &mut ItemStack, key: &str, value: &str) {
        let mut data = match component(stack, "minecraft:custom_data") {
            Some(Tag::Compound(data)) => data,
            None => composter_nbt::Compound::new(),
            _ => return,
        };
        data.insert(key, Tag::String(value.into()));
        crate::components::set(stack, "minecraft:custom_data", Some(Tag::Compound(data)));
    }

    /// Creative palette colour variants normalized to the same components as
    /// Java item stacks, Anvil and the bridge. Never trust client-supplied NBT.
    pub fn palette_decoration(stack: &mut ItemStack, rgb: Option<i32>) -> bool {
        let decoration = rgb.map(|rgb| Tag::Compound(composter_nbt::Compound::new()
            .with("shape", "small_ball")
            .with("colors", Tag::IntArray(vec![rgb]))));
        let (key, value) = match composter_data::items::name(stack.item) {
            Some("minecraft:firework_star") => ("minecraft:firework_explosion", decoration),
            Some("minecraft:firework_rocket") => ("minecraft:fireworks", Some(Tag::Compound(
                composter_nbt::Compound::new().with("flight_duration", Tag::Byte(1))
                    .with("explosions", Tag::List(decoration.into_iter().collect()))
            ))),
            _ => return false,
        };
        crate::components::set(stack, key, value);
        true
    }

    /// The sherd item names of a decorated pot item: back, left, right, front.
    pub fn pot_sherds(stack: &ItemStack) -> Option<[Option<String>; 4]> {
        crate::game::pot::decorations_of(stack).map(|c| crate::game::pot::sherd_names(&c))
    }
}

//! Bounded literal subset of Java 26.3 AdventureModePredicate.CODEC.
//! Only server-retained components drive permission. Client item descriptors,
//! including their Bedrock restriction lists, are not converted into permissions.

use composter_data::blocks;
use composter_nbt::Tag;
use composter_world::BlockState;

use crate::session::ItemStack;

pub const CAN_PLACE: &str = "minecraft:can_place_on";
pub const CAN_BREAK: &str = "minecraft:can_break";

/// BlockPredicate is a compound or a nonempty list of alternatives. Only
/// a direct, finite holder set is representable as a Bedrock item extra.
/// Never widen a state/nbt/component-constrained predicate to its block name.
pub(crate) fn literals(value: &Tag) -> Option<Vec<&'static str>> {
    fn list_or_one(value: &Tag) -> Option<&[Tag]> {
        match value {
            Tag::List(list) => (1..=16).contains(&list.len()).then_some(list.as_slice()),
            _ => Some(std::slice::from_ref(value)),
        }
    }

    let mut names = Vec::new();
    for predicate in list_or_one(value)? {
        let fields = predicate.as_compound()?;
        if fields.0.len() != 1 {
            return None;
        }
        for block in list_or_one(fields.get("blocks")?)? {
            let Tag::String(id) = block else { return None };
            if names.len() >= 16 || id.len() > 128 {
                return None;
            }
            let state = if id.contains(':') {
                blocks::default_state(id)?
            } else {
                blocks::default_state(&format!("minecraft:{id}"))?
            };
            let name = blocks::name(state)?;
            if state.is_air() || names.contains(&name) {
                return None;
            }
            names.push(name);
        }
    }
    Some(names)
}

/// The shared interpretation for server decisions and outbound display.
pub fn block_names(stack: &ItemStack, key: &str) -> Option<Vec<&'static str>> {
    if !matches!(key, CAN_PLACE | CAN_BREAK) {
        return None;
    }
    literals(&crate::components::get(stack, key)?)
}

pub(crate) fn permits(stack: &ItemStack, key: &str, state: BlockState) -> bool {
    blocks::name(state)
        .is_some_and(|name| block_names(stack, key).is_some_and(|allowed| allowed.contains(&name)))
}

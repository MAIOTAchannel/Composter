//! Only the three 27-slot container kinds supported by the detached structure bridge.
//! Validate the entire set before /place mutates a block. Do not pass arbitrary
//! block-entity NBT through to the live world.
use std::collections::{HashMap, HashSet};

use composter_nbt::{Compound, Tag};
use composter_world::{BlockEntity, BlockPos, BlockState, PlaceOutput};

use super::Game;

fn supported(id: &str) -> bool {
    matches!(
        id,
        "minecraft:chest" | "minecraft:trapped_chest" | "minecraft:barrel"
    )
}

/// The command may receive a mixture of chests and unrelated vanilla records.
/// Leave the latter to the pre-existing loot-table path (e.g. dispensers).
pub(super) fn prepare(
    game: &Game,
    out: &mut PlaceOutput,
) -> Option<Vec<(BlockPos, BlockState, BlockEntity)>> {
    let mut ready = Vec::new();
    if out.block_entities.is_empty() {
        return Some(ready);
    }
    let targets: HashMap<_, _> = out.blocks.iter().copied().collect();
    let mut seen = HashSet::new();
    for &(xyz @ (x, y, z), ref data) in &out.block_entities {
        let state = targets.get(&xyz).copied().map(BlockState);
        let actual = state.and_then(composter_data::blocks::block_entity_type);
        let claimed = data.get_str("id");
        if !actual.is_some_and(supported) && !claimed.is_some_and(supported) {
            continue;
        }
        let pos = BlockPos::new(x, y, z);
        if actual != claimed
            || !seen.insert(pos)
            || !game.in_world_height(pos)
            || !game.chunks.is_loaded(pos.chunk())
        {
            return None;
        }
        let state = state?;
        ready.push((pos, state, decode(state, pos, data)?));
    }
    out.block_entities.retain(|(xyz, data)| {
        let Some(id) = data.get_str("id") else {
            return false;
        };
        !supported(id)
            && targets.get(xyz).is_some_and(|&state| {
                composter_data::blocks::block_entity_type(BlockState(state)) == Some(id)
            })
    });
    Some(ready)
}

fn decode(state: BlockState, pos: BlockPos, data: &Compound) -> Option<BlockEntity> {
    // Generation templates use id, coordinates, empty components and the
    // normal inventory / loot fields. Only bounded bridge metadata is writable.
    for (key, value) in &data.0 {
        let ok = match (key.as_str(), value) {
            ("id", Tag::String(_)) | ("LootTableSeed", Tag::Long(_)) => true,
            ("x", Tag::Int(v)) => *v == pos.x,
            ("y", Tag::Int(v)) => *v == pos.y,
            ("z", Tag::Int(v)) => *v == pos.z,
            ("components", Tag::Compound(c)) => c.is_empty(),
            ("CustomName", Tag::String(s)) => s.chars().count() <= 8192,
            ("CustomName", Tag::Compound(c)) => {
                c.len() == 1 && c.get_str("text")?.chars().count() <= 8192
            }
            ("lock", Tag::Compound(_)) => true,
            ("PublicBukkitValues", Tag::Compound(c)) => {
                c.0.keys().all(|key| composter_world::valid_level_key(key))
            }
            ("LootTable", Tag::String(s)) => {
                s.len() <= 32767 && composter_world::valid_level_key(&super::full_id(s))
            }
            ("Items", Tag::List(items)) => items.len() <= 27,
            _ => false,
        };
        if !ok {
            return None;
        }
    }
    let mut bytes = Vec::new();
    composter_nbt::write_network(&Tag::Compound(data.clone()), &mut bytes).ok()?;
    let limits = composter_nbt::Limits {
        max_depth: 64,
        ..Default::default()
    };
    composter_nbt::read_network(&mut bytes.as_slice(), limits).ok()?;
    let mut entity = composter_anvil::block_entity_from_nbt(state, data)?;
    let BlockEntity::Container {
        items, loot_table, ..
    } = &mut entity
    else {
        return None;
    };
    // ChestBlockEntity.loadAdditional initializes a fresh inventory. A pending
    // loot table wins over Items and must never be rolled by this operation.
    if loot_table.is_none()
        && let Some(Tag::List(entries)) = data.get("Items")
    {
        let mut used = HashSet::new();
        for entry in entries {
            let row = entry.as_compound()?;
            let Tag::Byte(slot) = row.get("Slot")? else {
                return None;
            };
            if !used.insert(*slot)
                || row
                    .0
                    .keys()
                    .any(|key| !matches!(key.as_str(), "Slot" | "id" | "count" | "components"))
            {
                return None;
            }
            // Anvil loading tolerates unmodelled stacks to preserve old files.
            // For a *new* placement reject them instead of silently dropping items.
            let stack = items.get_mut(usize::try_from(*slot).ok()?)?.as_mut()?;
            *stack = crate::game::inventory::sanitize_stack(stack)?;
            if let Some(components) = row.get("components") {
                let encoded = composter_anvil::item_stack_to_nbt(stack)?;
                if !components.as_compound()?.is_empty()
                    && encoded.get("components") != Some(components)
                {
                    return None;
                }
            }
        }
    }
    Some(entity)
}

pub(super) fn apply(game: &mut Game, ready: Vec<(BlockPos, BlockState, BlockEntity)>) {
    for (pos, state, entity) in ready {
        // Neighbour updates may have replaced the block since preflight.
        if game
            .block_at(pos)
            .and_then(composter_data::blocks::block_entity_type)
            != composter_data::blocks::block_entity_type(state)
        {
            continue;
        }
        // StructureTemplate places a temporary barrier when a payload exists.
        // Invalidate old windows even if the replacement has the same state.
        game.container_block_removed(pos, Vec::new());
        if let Some(chunk) = game.chunks.edit(pos.chunk()) {
            chunk.set_block_entity(pos, Some(entity));
            game.notify_circuits(pos);
        }
    }
}

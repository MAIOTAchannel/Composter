//! One block entity to and from its vanilla NBT form, for structure templates (`blocks[].nbt`,
//! written by `BlockEntity.saveWithId`: the entry has an `id` but no `x`, `y`, `z`).
//!
//! The conversion reuses the chunk code (`load_into` / `merge_for_save`) on a throw-away chunk, so a
//! block entity round-trips exactly as it does through a region file, and the kinds the chunk code
//! does not model behave the same way here (they have no representation, `None`).

use composter_nbt::{Compound, Tag};
use composter_world::{BlockEntity, BlockPos, BlockState, Chunk, ChunkPos};

use crate::block_entities::{load_into, merge_for_save};
use crate::item_nbt::LoadReport;

/// A position inside the scratch chunk (its chunk position is 0, 0).
const AT: BlockPos = BlockPos { x: 0, y: 64, z: 0 };

/// The block entity a structure block entry (`nbt`, as saved by [`block_entity_to_nbt`] or by vanilla)
/// describes for the block `state`. `None` when the block has no block entity or the kind is not modelled.
pub fn block_entity_from_nbt(state: BlockState, nbt: &Compound) -> Option<BlockEntity> {
    composter_data::blocks::block_entity_type(state)?;
    let mut chunk = Chunk::new(ChunkPos { x: 0, z: 0 }, "minecraft:plains");
    chunk.set_block(0, AT.y, 0, state);
    let mut entry = nbt.clone();
    entry.insert("x", AT.x);
    entry.insert("y", AT.y);
    entry.insert("z", AT.z);
    if entry.get_str("id").is_none() {
        entry.insert("id", composter_data::blocks::block_entity_type(state)?);
    }
    let root = Compound::new().with("block_entities", Tag::List(vec![Tag::Compound(entry)]));
    load_into(&mut chunk, &root, &mut LoadReport::default());
    chunk.block_entity(AT).cloned()
}

/// The structure form of a block entity of the block `state`: the chunk entry without `x`, `y`, `z` and
/// `keepPacked`. `None` for a kind the chunk code cannot write.
pub fn block_entity_to_nbt(state: BlockState, entity: &BlockEntity) -> Option<Compound> {
    composter_data::blocks::block_entity_type(state)?;
    let mut chunk = Chunk::new(ChunkPos { x: 0, z: 0 }, "minecraft:plains");
    chunk.set_block(0, AT.y, 0, state);
    chunk.set_block_entity(AT, Some(entity.clone()));
    let Some(Tag::Compound(mut entry)) = merge_for_save(&chunk, None).into_iter().next() else {
        return None;
    };
    for key in ["x", "y", "z", "keepPacked"] {
        entry.0.remove(key);
    }
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_world::ItemStack;

    fn chest() -> BlockState {
        composter_data::blocks::default_state("minecraft:chest").expect("chest")
    }

    #[test]
    fn a_chest_round_trips_through_its_structure_entry() {
        let mut items = vec![None; 27];
        items[3] = Some(ItemStack::new(composter_data::items::id("minecraft:stone").expect("stone"), 5));
        let entity = BlockEntity::Container { items, custom_name: Some("Loot".into()), loot_table: None, metadata: Default::default() };
        let nbt = block_entity_to_nbt(chest(), &entity).expect("encodes");
        assert_eq!(nbt.get_str("id"), Some("minecraft:chest"));
        assert!(nbt.get("x").is_none() && nbt.get("y").is_none() && nbt.get("z").is_none());
        assert_eq!(block_entity_from_nbt(chest(), &nbt), Some(entity));
    }

    #[test]
    fn a_block_without_a_block_entity_has_no_entry() {
        let stone = composter_data::blocks::default_state("minecraft:stone").expect("stone");
        assert!(block_entity_to_nbt(stone, &BlockEntity::Bell).is_none());
        assert!(block_entity_from_nbt(stone, &Compound::new()).is_none());
    }
}

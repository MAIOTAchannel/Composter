mod common;

use common::*;
use composter_anvil::AnvilStorage;
use composter_world::{BlockPos, BlockState, Chunk, ChunkStorage};

#[test]
fn the_portal_poi_index_survives_a_restart() {
    let world = TempWorld::new("poi");
    let portal = composter_data::blocks::default_state("minecraft:nether_portal").unwrap();
    let mut chunk = Chunk::new(at(-3, 5), "minecraft:plains");
    chunk.set_block(4, 70, 6, portal);
    chunk.set_block(4, 71, 6, portal);
    {
        let mut storage = AnvilStorage::open_dimension(&world.0, "minecraft:the_nether").unwrap();
        storage.save(&chunk).unwrap();
        storage.flush().unwrap();
    }
    assert!(
        world
            .0
            .join("dimensions/minecraft/the_nether/poi/r.-1.0.mca")
            .is_file()
    );
    let mut storage = AnvilStorage::open_dimension(&world.0, "minecraft:the_nether").unwrap();
    assert_eq!(
        storage.portal_index(),
        vec![(
            at(-3, 5),
            vec![BlockPos::new(-44, 70, 86), BlockPos::new(-44, 71, 86)]
        )]
    );
    // Removing the portal clears the record.
    chunk.set_block(4, 70, 6, BlockState::AIR);
    chunk.set_block(4, 71, 6, BlockState::AIR);
    storage.save(&chunk).unwrap();
    storage.flush().unwrap();
    assert!(storage.portal_index().is_empty());
}

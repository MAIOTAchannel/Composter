//! Falling blocks: gravity, landing, concrete powder, anvils and persistence.

use composter_data::blocks;

use super::*;
use crate::game::falling;
use crate::session::{GameMode, Position};

fn block(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn name_at(g: &Game, pos: BlockPos) -> &'static str {
    blocks::name(g.block_at(pos).expect("loaded")).unwrap_or("?")
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

#[test]
fn unsupported_sand_falls_and_lands_on_the_floor() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "a", 2);
    let top = BlockPos::new(20, -50, 20);
    g.set_block(top, block("minecraft:sand"));
    run(&mut g, 4);
    assert!(!g.falling.is_empty(), "the block became an entity");
    assert_eq!(name_at(&g, top), "minecraft:air");
    let spawned = c.drain().into_iter().any(|u| {
        matches!(
            u,
            ViewUpdate::EntitySpawn(s)
                if matches!(s.kind, EntityKind::FallingBlock { state } if state == block("minecraft:sand"))
        )
    });
    assert!(spawned, "viewers are told about the falling block");
    run(&mut g, 40);
    assert!(g.falling.is_empty());
    assert_eq!(name_at(&g, BlockPos::new(20, -60, 20)), "minecraft:sand");
    let cell = BlockPos::new(20, -60, 20);
    let sand = block("minecraft:sand");
    let updates = c.drain();
    let block_update = updates.iter().position(|u| matches!(u,
        ViewUpdate::BlockChange { pos, state } if *pos == cell && *state == sand
    )).expect("authoritative update");
    let visual = updates.iter().position(|u| matches!(u,
        ViewUpdate::TransientBlock { pos, state } if *pos == cell && *state == sand
    )).expect("landing visual");
    let despawn = updates.iter().position(|u| matches!(u, ViewUpdate::EntityDespawn(_)))
        .expect("falling entity removed");
    assert!(block_update < visual && visual < despawn);
}

#[test]
fn supported_gravel_stays_and_falls_when_the_support_goes() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "a", 2);
    let support = BlockPos::new(20, -60, 20);
    let gravel = BlockPos::new(20, -59, 20);
    g.set_block(support, block("minecraft:stone"));
    g.set_block(gravel, block("minecraft:gravel"));
    run(&mut g, 6);
    assert!(g.falling.is_empty());
    assert_eq!(name_at(&g, gravel), "minecraft:gravel");
    g.apply_block_changes(
        &[(support, BlockState::AIR)],
        crate::game::blocks::ContainerFate::Drop,
    );
    run(&mut g, 4);
    assert_eq!(name_at(&g, gravel), "minecraft:air", "the gravel fell");
    run(&mut g, 10);
    assert_eq!(name_at(&g, support), "minecraft:gravel");
}

#[test]
fn a_falling_block_breaks_into_an_item_over_a_non_replaceable_cell() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "a", 2);
    // A half slab: the landing cell holds a slab that is not replaceable.
    let slab = BlockPos::new(20, -60, 20);
    g.set_block(slab, block("minecraft:oak_slab"));
    let id = g
        .spawn_falling_block(BlockPos::new(20, -52, 20), block("minecraft:sand"))
        .unwrap();
    // spawn_falling_block removes whatever was at the cell; the sand lands on the slab.
    assert!(g.falling.contains_key(&id));
    run(&mut g, 40);
    assert!(g.falling.is_empty());
    assert_eq!(name_at(&g, slab), "minecraft:oak_slab");
    assert!(
        g.items.values().any(|i| composter_data::items::name(i.stack.item) == Some("minecraft:sand")),
        "the sand dropped as an item"
    );
}

#[test]
fn concrete_powder_solidifies_in_water_and_beside_water() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "a", 2);
    let water = block("minecraft:water");
    g.set_block(BlockPos::new(20, -60, 20), water);
    g.spawn_falling_block(BlockPos::new(20, -52, 20), block("minecraft:red_concrete_powder"));
    run(&mut g, 40);
    assert!(g.falling.is_empty());
    assert_eq!(name_at(&g, BlockPos::new(20, -60, 20)), "minecraft:red_concrete");

    // Placed next to water, it turns at once (after the two-tick check).
    g.set_block(BlockPos::new(25, -60, 25), block("minecraft:stone"));
    g.set_block(BlockPos::new(26, -59, 25), water);
    g.set_block(BlockPos::new(25, -59, 25), block("minecraft:white_concrete_powder"));
    run(&mut g, 5);
    assert_eq!(name_at(&g, BlockPos::new(25, -59, 25)), "minecraft:white_concrete");
}

#[test]
fn an_anvil_hurts_the_player_under_it_and_can_chip() {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "a", 2);
    let i = g.players.iter().position(|p| p.profile.uuid == c.uuid).unwrap();
    g.players[i].game_mode = GameMode::Survival;
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 20.5 };
    let before = g.players[i].health;
    g.spawn_falling_block(BlockPos::new(20, -54, 20), block("minecraft:anvil"));
    run(&mut g, 30);
    assert!(g.players[i].health < before, "the anvil hurt the player");
    assert!(g.falling.is_empty());
    let landed = (-62..=-58)
        .map(|y| name_at(&g, BlockPos::new(20, y, 20)))
        .find(|n| n.ends_with("anvil"));
    assert!(landed.is_some(), "the anvil is placed again (maybe chipped)");
}

#[test]
fn anvil_damage_steps_through_the_chipped_states() {
    let anvil = block("minecraft:anvil");
    let chipped = falling::damaged_anvil(anvil).unwrap();
    assert_eq!(blocks::name(chipped), Some("minecraft:chipped_anvil"));
    let damaged = falling::damaged_anvil(chipped).unwrap();
    assert_eq!(blocks::name(damaged), Some("minecraft:damaged_anvil"));
    assert!(falling::damaged_anvil(damaged).is_none());
}

#[test]
fn falling_blocks_survive_a_save_and_restore() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "a", 2);
    let id = g
        .spawn_falling_block(BlockPos::new(20, -40, 20), block("minecraft:anvil"))
        .unwrap();
    run(&mut g, 3);
    let stored = g.falling[&id].to_record();
    assert!(matches!(
        stored.data,
        composter_world::EntityData::FallingBlock { time, hurt_entities: true, .. } if time == 3
    ));
    g.falling.remove(&id);
    let back = g.restore_falling_block(stored.clone()).expect("restored");
    assert_eq!(g.falling[&back].to_record(), stored);
    assert_eq!(g.falling[&back].time, 3);
}

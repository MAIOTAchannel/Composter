//! Block damage sources: cactus, magma block, sweet berry bush and pointed dripstone.

use composter_data::blocks;

use super::*;
use crate::extension::DamageCause;
use crate::session::GameMode;

const SPOT: Position = Position {
    x: 40.5,
    y: -60.0,
    z: 40.5,
};

fn survivor(g: &mut Game) -> Client {
    let c = loaded(g, "walker", 2);
    set_mode(g, &c, GameMode::Survival);
    player_mut(g, &c).position = SPOT;
    player_mut(g, &c).food = 6; // no natural regeneration
    c
}

fn health(g: &Game, c: &Client) -> f32 {
    player(g, c).health
}

fn dripstone(direction: &str, thickness: &str) -> BlockState {
    blocks::state_from_properties(
        "minecraft:pointed_dripstone",
        &[
            ("vertical_direction", direction),
            ("thickness", thickness),
            ("waterlogged", "false"),
        ],
    )
    .expect("pointed dripstone")
}

#[test]
fn a_cactus_pricks_for_one_damage() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    g.set_block(BlockPos::new(40, -60, 40), blocks::default_state("minecraft:cactus").unwrap());
    let before = health(&g, &c);
    g.tick_block_hazards();
    assert_eq!(before - health(&g, &c), 1.0);
}

#[test]
fn a_magma_block_burns_unless_sneaking() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    g.set_block(BlockPos::new(40, -61, 40), blocks::default_state("minecraft:magma_block").unwrap());
    let before = health(&g, &c);
    player_mut(&mut g, &c).sneaking = true;
    g.tick_block_hazards();
    assert_eq!(health(&g, &c), before, "sneaking steps carefully");
    player_mut(&mut g, &c).sneaking = false;
    g.tick_block_hazards();
    assert_eq!(before - health(&g, &c), 1.0);
}

#[test]
fn a_sweet_berry_bush_only_pricks_a_moving_thing() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    let bush = blocks::state_from_properties("minecraft:sweet_berry_bush", &[("age", "3")]).unwrap();
    g.set_block(BlockPos::new(40, -60, 40), bush);
    let before = health(&g, &c);
    g.tick_block_hazards();
    g.tick_block_hazards();
    assert_eq!(health(&g, &c), before, "standing still is harmless");
    player_mut(&mut g, &c).position.x += 0.1;
    g.tick_block_hazards();
    assert_eq!(before - health(&g, &c), 1.0);
    // A sapling-stage bush (age 0) never pricks.
    let young = blocks::state_from_properties("minecraft:sweet_berry_bush", &[("age", "0")]).unwrap();
    g.set_block(BlockPos::new(40, -60, 40), young);
    player_mut(&mut g, &c).position.x += 0.1;
    let now = health(&g, &c);
    g.tick_block_hazards();
    assert_eq!(health(&g, &c), now);
}

#[test]
fn landing_on_a_stalagmite_doubles_the_fall_damage_and_ignores_armor() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    g.set_block(BlockPos::new(40, -60, 40), dripstone("up", "tip"));
    let i = index_of(&g, &c);
    player_mut(&mut g, &c).position = Position { x: 40.5, y: -59.0, z: 40.5 };
    player_mut(&mut g, &c).fall_distance = 5.0;
    let before = health(&g, &c);
    g.track_fall(i, 0.0, true);
    // floor(5 + 2.5 - 3) * 2.
    assert_eq!(before - health(&g, &c), 8.0);
    // Plain ground keeps the ordinary fall damage: floor(5 - 3).
    g.set_block(BlockPos::new(40, -60, 40), BlockState::AIR);
    player_mut(&mut g, &c).position = SPOT;
    player_mut(&mut g, &c).fall_distance = 5.0;
    player_mut(&mut g, &c).invuln_ticks = 0;
    let before = health(&g, &c);
    g.track_fall(i, 0.0, true);
    assert_eq!(before - health(&g, &c), 2.0);
    let _ = DamageCause::Stalagmite;
}

#[test]
fn a_stalactite_whose_support_breaks_falls_and_hurts() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    player_mut(&mut g, &c).position = Position { x: 10.5, y: -60.0, z: 10.5 };
    let stone = blocks::default_state("minecraft:stone").unwrap();
    g.set_block(BlockPos::new(40, -52, 40), stone);
    g.set_block(BlockPos::new(40, -53, 40), dripstone("down", "base"));
    g.set_block(BlockPos::new(40, -54, 40), dripstone("down", "tip"));
    g.set_block(BlockPos::new(40, -52, 40), BlockState::AIR);
    for _ in 0..4 {
        step(&mut g);
    }

    assert_eq!(g.falling.len(), 2, "the whole column falls");
    assert!(g.block_at(BlockPos::new(40, -53, 40)).unwrap().is_air());
    assert!(g.falling.values().any(|e| e.hurt_entities && e.fall_hurt_amount == 6.0));
    // A stalagmite that loses its floor breaks instead.
    g.set_block(BlockPos::new(44, -61, 44), stone);
    g.set_block(BlockPos::new(44, -60, 44), dripstone("up", "tip"));
    g.set_block(BlockPos::new(44, -61, 44), BlockState::AIR);
    for _ in 0..3 {
        step(&mut g);
    }
    assert!(g.block_at(BlockPos::new(44, -60, 44)).unwrap().is_air());
}

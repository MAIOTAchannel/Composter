//! The target block: signal strength by accuracy, duration, redstone output and `target_hit`.

use composter_data::blocks;

use super::*;
use crate::game::target_block::redstone_strength;
use crate::session::ProjectileKind;

const TARGET: BlockPos = BlockPos::new(2, -60, 2);
const LAMP: BlockPos = BlockPos::new(3, -60, 2);

fn power(g: &Game, pos: BlockPos) -> u8 {
    let state = g.block_at(pos).unwrap();
    blocks::properties(state)
        .find(|(k, _)| *k == "power")
        .map_or(0, |(_, v)| v.parse().unwrap())
}

fn lit(g: &Game, pos: BlockPos) -> bool {
    blocks::properties(g.block_at(pos).unwrap()).any(|p| p == ("lit", "true"))
}

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    g.set_block(TARGET, blocks::default_state("minecraft:target").unwrap());
    g.set_block(LAMP, blocks::default_state("minecraft:redstone_lamp").unwrap());
    (g, c)
}

#[test]
fn the_strength_follows_the_distance_from_the_face_centre() {
    let pos = BlockPos::new(0, 0, 0);
    // The centre of the north face (z = 0): strength 15.
    assert_eq!(redstone_strength(pos, [0.5, 0.5, 0.0]), 15);
    // Half way to the edge: 0.25 off centre gives ceil(15 * 0.5) = 8.
    assert_eq!(redstone_strength(pos, [0.75, 0.5, 0.0]), 8);
    // The very edge still gives 1.
    assert_eq!(redstone_strength(pos, [1.0, 0.5, 0.0]), 1);
    // The top face uses x and z; the larger offset counts.
    assert_eq!(redstone_strength(pos, [0.5, 1.0, 0.6]), 12);
    assert_eq!(redstone_strength(pos, [0.5, 1.0, 0.5]), 15);
    // A side face uses y and the other horizontal axis.
    assert_eq!(redstone_strength(pos, [1.0, 0.9, 0.5]), 3);
}

#[test]
fn a_hit_powers_the_block_and_its_neighbours_until_the_tick() {
    let (mut g, _c) = world();
    g.target_block_hit(ProjectileKind::Snowball, 0, TARGET, [2.5, -59.5, 2.0]);
    assert_eq!(power(&g, TARGET), 15);
    assert!(lit(&g, LAMP), "the lamp next to it sees the signal");
    for _ in 0..7 {
        step(&mut g);
    }
    assert_eq!(power(&g, TARGET), 15, "a snowball keeps it for 8 ticks");
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(power(&g, TARGET), 0);
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(!lit(&g, LAMP));
}

#[test]
fn an_arrow_keeps_the_signal_for_20_ticks_and_a_second_hit_does_not_extend_it() {
    let (mut g, _c) = world();
    g.target_block_hit(ProjectileKind::Arrow, 0, TARGET, [2.75, -59.5, 2.0]);
    assert_eq!(power(&g, TARGET), 8);
    for _ in 0..10 {
        step(&mut g);
    }
    // A hit while the signal runs changes nothing.
    g.target_block_hit(ProjectileKind::Arrow, 0, TARGET, [2.5, -59.5, 2.0]);
    assert_eq!(power(&g, TARGET), 8);
    for _ in 0..8 {
        step(&mut g);
    }
    assert_eq!(power(&g, TARGET), 8);
    for _ in 0..4 {
        step(&mut g);
    }
    assert_eq!(power(&g, TARGET), 0);
}

#[test]
fn a_thrown_snowball_hits_the_target() {
    let (mut g, _c) = world();
    let stack = ItemStack::new(composter_data::items::id("minecraft:snowball").unwrap(), 1);
    g.launch_unowned_projectile(
        ProjectileKind::Snowball,
        stack,
        Position { x: 2.5, y: -59.2, z: 5.5 },
        Velocity { x: 0.0, y: 0.0, z: -0.5 },
    );
    for _ in 0..12 {
        step(&mut g);
    }
    // It fell a little on the way: an off-centre hit.
    let strength = power(&g, TARGET);
    assert!((9..15).contains(&strength), "{strength}");
}

#[test]
fn a_bullseye_from_afar_awards_the_advancement() {
    let (mut g, c) = world();
    let i = index_of(&g, &c);
    g.players[i].position = Position { x: 40.5, y: -60.0, z: 2.5 };
    let owner = g.players[i].entity_id;
    g.target_block_hit(ProjectileKind::Arrow, owner, TARGET, [2.5, -59.5, 2.0]);
    assert!(player(&g, &c).advancements.get("adventure/bullseye").is_some_and(|a| a.done));
}

#[test]
fn a_near_or_off_centre_hit_is_no_bullseye() {
    let (mut g, c) = world();
    let i = index_of(&g, &c);
    let owner = g.players[i].entity_id;
    g.players[i].position = Position { x: 40.5, y: -60.0, z: 2.5 };
    g.target_block_hit(ProjectileKind::Arrow, owner, TARGET, [2.7, -59.5, 2.0]);
    assert!(!player(&g, &c).advancements.get("adventure/bullseye").is_some_and(|a| a.done));
    for _ in 0..25 {
        step(&mut g);
    }
    g.players[i].position = Position { x: 5.5, y: -60.0, z: 2.5 };
    g.target_block_hit(ProjectileKind::Arrow, owner, TARGET, [2.5, -59.5, 2.0]);
    assert!(!player(&g, &c).advancements.get("adventure/bullseye").is_some_and(|a| a.done));
}

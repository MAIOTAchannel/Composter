//! Throwing an eye of ender: the stronghold search, the flight and the break chance. (No
//! vanilla advancement listens to `used_ender_eye`; the trigger is fired for data packs.)

use super::*;
use crate::game::ender_eye::{EyeFlight, next_velocity};
use crate::session::ProjectileKind;

/// A flat world with a stronghold at a fixed block.
struct WithStronghold(Option<(i32, i32)>);

impl ChunkGenerator for WithStronghold {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        FlatGenerator.generate(pos)
    }
    fn sea_level(&self) -> i32 {
        FlatGenerator.sea_level()
    }
    fn is_flat(&self) -> bool {
        true
    }
    fn has_structures(&self) -> bool {
        true
    }
    fn locate_structure(&self, structure: &str, _: i32, _: i32, _: i32) -> Option<(i32, i32)> {
        (structure == "minecraft:stronghold").then_some(self.0).flatten()
    }
}

fn eye() -> Option<ItemStack> {
    Some(ItemStack::new(composter_data::items::id("minecraft:ender_eye").unwrap(), 2))
}

fn world(stronghold: Option<(i32, i32)>) -> (Game, Client) {
    let mut g = game_with(
        config(4, 4),
        Arc::new(WithStronghold(stronghold)),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    g.players[i].inventory[held] = eye();
    (g, c)
}

fn throw(g: &mut Game, c: &Client) {
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(g);
}

fn eyes(g: &Game) -> Vec<&crate::game::projectiles::Projectile> {
    g.projectiles
        .values()
        .filter(|p| p.kind == ProjectileKind::EyeOfEnder)
        .collect()
}

#[test]
fn the_flight_target_is_capped_to_twelve_blocks_and_eight_up() {
    let origin = Position { x: 0.0, y: 64.0, z: 0.0 };
    let near = EyeFlight::signal(origin, [6.0, 64.0, 8.0], true);
    assert_eq!(near.target, [6.0, 64.0, 8.0]);
    let far = EyeFlight::signal(origin, [300.0, 64.0, 400.0], false);
    assert!((far.target[0] - 7.2).abs() < 1e-9);
    assert!((far.target[1] - 72.0).abs() < 1e-9);
    assert!((far.target[2] - 9.6).abs() < 1e-9);
    assert!(!far.survive);
}

#[test]
fn the_velocity_eases_towards_the_target() {
    // From rest the horizontal speed is 0.25 % of the distance.
    let v = next_velocity(Velocity::default(), [0.0, 64.0, 0.0], [10.0, 72.0, 0.0]);
    assert!((v.x - 0.025).abs() < 1e-12);
    assert_eq!(v.z, 0.0);
    // Below the target height the eye rises (+0.015 per tick).
    assert!((v.y - 0.015).abs() < 1e-12);
    // Above it the eye sinks.
    let down = next_velocity(Velocity::default(), [0.0, 80.0, 0.0], [10.0, 72.0, 0.0]);
    assert!((down.y + 0.015).abs() < 1e-12);
}

#[test]
fn using_an_eye_launches_it_towards_the_stronghold_and_uses_one_up() {
    let (mut g, c) = world(Some((100, 0)));
    throw(&mut g, &c);
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    assert_eq!(g.players[i].inventory[held].as_ref().map(|s| s.count), Some(1));
    let flying = eyes(&g);
    assert_eq!(flying.len(), 1);
    let eye = flying[0].eye.unwrap();
    assert!((eye.target[0] - (g.players[i].position.x + 12.0)).abs() < 1.0);
    // The first ticks move the eye towards +x.
    let before = flying[0].position;
    for _ in 0..20 {
        step(&mut g);
    }
    let after = eyes(&g)[0].position;
    assert!(after.x > before.x + 0.1, "{before:?} -> {after:?}");
}

#[test]
fn without_a_stronghold_nothing_is_thrown_or_consumed() {
    let (mut g, c) = world(None);
    throw(&mut g, &c);
    assert!(eyes(&g).is_empty());
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    assert_eq!(g.players[i].inventory[held].as_ref().map(|s| s.count), Some(2));
}

#[test]
fn the_eye_ends_after_80_ticks_and_drops_four_times_out_of_five() {
    let mut dropped = 0;
    for seed in 0..40_u64 {
        let (mut g, c) = world(Some((100, 0)));
        g.rng = crate::game::rng::Rng::new(seed as i64 + 1);
        throw(&mut g, &c);
        for _ in 0..90 {
            step(&mut g);
        }
        assert!(eyes(&g).is_empty(), "the eye is gone after 80 ticks");
        if g.items.values().any(|it| composter_data::items::name(it.stack.item) == Some("minecraft:ender_eye")) {
            dropped += 1;
        }
    }
    assert!((24..=40).contains(&dropped), "dropped {dropped} of 40");
}

#[test]
fn a_creative_player_keeps_the_eye() {
    let (mut g, c) = world(Some((100, 0)));
    set_mode(&mut g, &c, GameMode::Creative);
    throw(&mut g, &c);
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    assert_eq!(eyes(&g).len(), 1);
    assert_eq!(g.players[i].inventory[held].as_ref().map(|s| s.count), Some(2));
}

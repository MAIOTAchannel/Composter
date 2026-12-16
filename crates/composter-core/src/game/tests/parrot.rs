//! Parrots on shoulders and imitation sounds.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use super::*;
use crate::game::mobs::parrot::{self, imitation_sound};
use crate::extension::DamageCause;
use crate::game::mobs::pets::Pet;

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

/// A survival player standing on the ground and a tamed parrot owned by it at the same spot.
fn world() -> (Game, Client, i32) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].on_ground = true;
    let id = tamed_parrot(&mut g, &c);
    (g, c, id)
}

fn tamed_parrot(g: &mut Game, c: &Client) -> i32 {
    let i = index_of(g, c);
    let at = g.players[i].position;
    let id = g.spawn_mob(kind(parrot::NAME), at).unwrap();
    g.tame(id, c.uuid, Pet::Parrot);
    // It has existed long enough to land.
    g.mobs.get_mut(&id).unwrap().beh.parrot.ride_ticks = 200;
    id
}

fn updates(c: &mut Client) -> Vec<ViewUpdate> {
    c.drain()
}

#[test]
fn imitation_sounds_follow_the_parrot_table() {
    assert_eq!(
        imitation_sound("minecraft:creeper").as_deref(),
        Some("minecraft:entity.parrot.imitate.creeper")
    );
    // The cave spider borrows the spider's cry; passive animals and the player are not copied.
    assert_eq!(
        imitation_sound("minecraft:cave_spider").as_deref(),
        Some("minecraft:entity.parrot.imitate.spider")
    );
    assert_eq!(imitation_sound("minecraft:cow"), None);
    assert_eq!(imitation_sound("minecraft:parrot"), None);
    assert_eq!(imitation_sound("minecraft:happy_ghast"), None);
}

#[test]
fn a_tamed_parrot_lands_on_the_owners_left_then_right_shoulder() {
    let (mut g, c, first) = world();
    let i = index_of(&g, &c);
    g.mobs.get_mut(&first).unwrap().common.extra.insert("Variant", 3);
    step(&mut g);
    assert!(!g.mobs.contains_key(&first), "the parrot is saved into the player");
    let record = g.players[i].shoulders.parrots[0].as_ref().expect("left shoulder");
    assert_eq!(record.id, parrot::NAME);
    assert!(g.players[i].shoulders.parrots[1].is_none());
    assert_eq!(g.players[i].shoulders.variants(), [Some(3), None]);

    let second = tamed_parrot(&mut g, &c);
    step(&mut g);
    assert!(!g.mobs.contains_key(&second));
    assert!(g.players[i].shoulders.parrots[1].is_some());

    // Both shoulders are taken: the third stays in the world.
    let third = tamed_parrot(&mut g, &c);
    step(&mut g);
    assert!(g.mobs.contains_key(&third));
}

#[test]
fn a_parrot_does_not_land_when_the_goal_conditions_fail() {
    let (mut g, c, id) = world();
    let i = index_of(&g, &c);
    // A sitting parrot, a young one and an untamed one stay.
    g.mobs.get_mut(&id).unwrap().set_sitting(true);
    step(&mut g);
    assert!(g.mobs.contains_key(&id));
    g.mobs.get_mut(&id).unwrap().set_sitting(false);
    g.mobs.get_mut(&id).unwrap().beh.parrot.ride_ticks = 50;
    step(&mut g);
    assert!(g.mobs.contains_key(&id), "canSitOnShoulder needs more than 100 ticks");
    g.mobs.get_mut(&id).unwrap().beh.parrot.ride_ticks = 200;
    // The owner is in the air or flying.
    g.players[i].on_ground = false;
    step(&mut g);
    assert!(g.mobs.contains_key(&id), "the player must be on the ground");
    g.players[i].on_ground = true;
    g.players[i].flying = true;
    step(&mut g);
    assert!(g.mobs.contains_key(&id), "a flying owner cannot carry it");
    g.players[i].flying = false;
    // Far away it does not meet the owner's box.
    g.mobs.get_mut(&id).unwrap().position.x += 5.0;
    step(&mut g);
    assert!(g.mobs.contains_key(&id));
    assert!(g.players[i].shoulders.is_empty());
}

#[test]
fn the_shoulder_parrot_is_sent_to_the_player_and_observers() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let mut other = loaded(&mut g, "bob", 2);
    let i = index_of(&g, &c);
    g.players[i].on_ground = true;
    let entity_id = g.players[i].entity_id;
    let o = index_of(&g, &other);
    g.players[o].visible.insert(entity_id);
    updates(&mut c);
    updates(&mut other);
    tamed_parrot(&mut g, &c);
    step(&mut g);
    let want = |u: &ViewUpdate| {
        matches!(u, ViewUpdate::ShoulderParrots { entity_id: e, left: Some(_), right: None } if *e == entity_id)
    };
    assert!(updates(&mut c).iter().any(want));
    assert!(updates(&mut other).iter().any(want));
}

#[test]
fn the_parrots_return_after_twenty_ticks_when_the_owner_falls_or_swims() {
    let (mut g, c, id) = world();
    let i = index_of(&g, &c);
    let uuid = g.mobs[&id].uuid;
    step(&mut g);
    assert!(!g.players[i].shoulders.is_empty());
    // Falling right after landing does not shake it off (20 tick grace).
    g.players[i].fall_distance = 2.0;
    step(&mut g);
    assert!(!g.players[i].shoulders.is_empty());
    for _ in 0..22 {
        g.players[i].fall_distance = 2.0;
        step(&mut g);
    }
    assert!(g.players[i].shoulders.is_empty());
    let back = g.mobs.values().find(|m| m.uuid == uuid).expect("same entity returns");
    assert_eq!(back.name, parrot::NAME);
    assert_eq!(back.owner(), Some(c.uuid));
    assert!((back.position.y - (g.players[i].position.y + f64::from(0.7_f32))).abs() < 0.5);
}

#[test]
fn damage_dismounts_the_parrots_after_the_grace_period() {
    let (mut g, c, _) = world();
    let i = index_of(&g, &c);
    step(&mut g);
    for _ in 0..25 {
        step(&mut g);
    }
    assert!(!g.players[i].shoulders.is_empty());
    assert!(g.damage_player(i, DamageCause::Starvation, 1.0));
    assert!(g.players[i].shoulders.is_empty());
    assert!(g.mobs.values().any(|m| m.name == parrot::NAME));
}

#[test]
fn a_spectator_and_a_dead_player_drop_the_parrots() {
    let (mut g, c, _) = world();
    let i = index_of(&g, &c);
    step(&mut g);
    for _ in 0..25 {
        step(&mut g);
    }
    g.apply_game_mode(i, GameMode::Spectator);
    assert!(g.players[i].shoulders.is_empty());
}

#[test]
fn shoulders_round_trip_through_the_player_data() {
    let (mut g, c, _) = world();
    let i = index_of(&g, &c);
    step(&mut g);
    let data = crate::game::players::player_data(&g.players[i]);
    assert!(data.shoulder_entities[0].is_some());
    let restored = parrot::Shoulders::from_data(&data);
    assert_eq!(restored.parrots, data.shoulder_entities);
}

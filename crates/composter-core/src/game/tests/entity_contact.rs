use super::*;
use crate::game::items::player_box;

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn mob(g: &mut Game, kind: &str, position: Position) -> i32 {
    let kind = composter_data::entities::id(kind).unwrap();
    g.spawn_mob(kind, position).unwrap()
}

fn separate(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        g.hold_velocities();
        g.tick_entity_contact();
    }
}

#[test]
fn coincident_mixed_mobs_separate_without_damage_or_added_entities() {
    let mut g = game(2, 4);
    let _viewer = loaded(&mut g, "viewer", 3);
    let a = mob(&mut g, "minecraft:zombie", at(6.5, 6.5));
    let b = mob(&mut g, "minecraft:cow", at(6.5, 6.5));
    let c = mob(&mut g, "minecraft:skeleton", at(6.5, 6.5));
    let ids = [a, b, c];
    let health = ids.map(|id| g.mobs[&id].health);
    separate(&mut g, 16);
    for (i, id) in ids.into_iter().enumerate() {
        for other in &ids[i + 1..] {
            assert!(!g.mobs[&id].bbox().intersects(&g.mobs[other].bbox()));
        }
    }
    assert_eq!(g.mobs.len(), 3);
    assert_eq!(ids.map(|id| g.mobs[&id].health), health);
}

#[test]
fn wall_blocks_one_mob_and_other_mob_takes_the_correction() {
    let mut g = game(2, 4);
    let _viewer = loaded(&mut g, "viewer", 3);
    let stone =
        composter_data::items::block_state(composter_data::items::id("minecraft:stone").unwrap())
            .unwrap();
    for y in -60..=-58 {
        for z in 5..=7 {
            g.set_block(BlockPos::new(3, y, z), stone);
        }
    }
    let a = mob(&mut g, "minecraft:zombie", at(4.31, 6.5));
    let b = mob(&mut g, "minecraft:zombie", at(4.51, 6.5));
    separate(&mut g, 8);
    let first = g.mobs[&a].bbox();
    let second = g.mobs[&b].bbox();
    assert!(first.min[0] >= 4.0 - 1e-7, "first crossed wall: {first:?}");
    assert!(
        second.min[0] >= 4.0 - 1e-7,
        "second crossed wall: {second:?}"
    );
    assert!(!first.intersects(&second));
}

#[test]
fn players_and_mobs_separate_but_spectators_do_not() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "first", 3);
    let _b = loaded(&mut g, "second", 3);
    let _s = loaded(&mut g, "spectator", 3);
    let spawn = at(6.5, 6.5);
    for p in &mut g.players {
        p.position = spawn;
    }
    g.players[2].game_mode = GameMode::Spectator;
    let id = mob(&mut g, "minecraft:pig", spawn);
    a.drain();
    separate(&mut g, 16);
    assert!(!player_box(&g.players[0]).intersects(&player_box(&g.players[1])));
    assert!(!g.mobs[&id].bbox().intersects(&player_box(&g.players[0])));
    assert!(!g.mobs[&id].bbox().intersects(&player_box(&g.players[1])));
    assert_eq!(g.players[2].position, spawn);
    let updates = a.drain();
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::Velocity(_))));
    assert!(
        !updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::Teleport { .. }))
    );
}

#[test]
fn a_boat_is_a_body_but_a_rider_stays_in_its_seat() {
    let mut g = game(2, 4);
    let _viewer = loaded(&mut g, "viewer", 3);
    let at = at(6.5, 6.5);
    let boat = g.spawn_vehicle("minecraft:oak_boat", at, 0.0).unwrap();
    let rider = mob(&mut g, "minecraft:pig", at);
    assert!(g.mount_entity(rider, boat));
    let position = g.mobs[&rider].position;
    let outside = mob(&mut g, "minecraft:skeleton", at);
    separate(&mut g, 12);
    assert!(
        !g.vehicles[&boat]
            .bbox()
            .intersects(&g.mobs[&outside].bbox())
    );
    assert_eq!(g.mobs[&rider].position, position);
    assert_eq!(g.vehicles[&boat].position, at);
}

#[test]
fn contact_does_not_override_this_ticks_teleport_but_resumes_afterwards() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "first", 3);
    let b = loaded(&mut g, "second", 3);
    let (a_idx, b_idx) = (index_of(&g, &a), index_of(&g, &b));
    let spawn = at(6.5, 6.5);
    g.players[b_idx].position = spawn;
    a.drain();
    let rotation = g.players[a_idx].rotation;
    g.teleport_player(a_idx, spawn, rotation);
    separate(&mut g, 1);
    assert_eq!(g.players[a_idx].position, spawn);
    assert_eq!(g.players[b_idx].position, spawn);
    assert_eq!(teleports(&a.drain()), vec![spawn]);

    g.ticks += 1;
    separate(&mut g, 8);
    assert!(!player_box(&g.players[a_idx]).intersects(&player_box(&g.players[b_idx])));
    let updates = a.drain();
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::Velocity(_))));
    assert!(teleports(&updates).is_empty());
}

#[test]
fn contact_does_not_replace_an_explicit_velocity() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "first", 3);
    let b = loaded(&mut g, "second", 3);
    let (a_idx, b_idx) = (index_of(&g, &a), index_of(&g, &b));
    let position = at(6.5, 6.5);
    g.players[a_idx].position = position;
    g.players[b_idx].position = position;
    a.drain();
    g.hold_velocities();
    let knockback = Velocity {
        x: 0.6,
        y: 0.35,
        z: 0.0,
    };
    g.players[a_idx].send(ViewUpdate::Velocity(knockback));
    g.tick_entity_contact();
    let velocities: Vec<_> = a
        .drain()
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::Velocity(v) => Some(v),
            _ => None,
        })
        .collect();
    assert_eq!(velocities, [knockback]);
    assert_eq!(g.players[a_idx].position, position);
}

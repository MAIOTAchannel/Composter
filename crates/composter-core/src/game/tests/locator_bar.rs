//! The locator bar: `ServerWaypointManager` connections, the transmit and receive ranges, the
//! `locator_bar` game rule, the `/waypoint` command and the `waypoint` packet contents.

use super::*;
use crate::session::{WaypointOp, WaypointPosition};

type Tracked = (WaypointOp, Uuid, WaypointPosition);

fn waypoints(updates: &[ViewUpdate]) -> Vec<Tracked> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Waypoint {
                op, id, position, ..
            } => Some((*op, *id, *position)),
            _ => None,
        })
        .collect()
}

fn colors(updates: &[ViewUpdate]) -> Vec<(String, Option<u32>)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Waypoint { style, color, .. } => Some((style.clone(), *color)),
            _ => None,
        })
        .collect()
}

fn op_client(g: &mut Game, name: &str) -> Client {
    let mut c = loaded(g, name, 2);
    CoreApi::set_op(g, c.uuid, name, true);
    c.drain();
    c
}

/// Moves a player and refreshes its view centre, then runs a tick.
fn put(g: &mut Game, c: &Client, x: f64, y: f64, z: f64) {
    let p = player_mut(g, c);
    p.position = Position { x, y, z };
    p.view_dirty = true;
}

fn run(g: &mut Game, c: &Client, line: &str) {
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
}

#[test]
fn a_second_player_becomes_tracked_and_untracked_on_leaving() {
    let mut g = game(4, 2);
    let mut a = loaded(&mut g, "a", 2);
    let mut b = loaded(&mut g, "b", 2);
    // Joining at the spawn already connects them; the walk below makes the connection again.
    assert_eq!(g.locator.connected(a.uuid), vec![b.uuid]);
    assert_eq!(g.locator.connected(b.uuid), vec![a.uuid]);
    a.drain();
    b.drain();
    put(&mut g, &a, 8.5, 5.0, 8.5);
    put(&mut g, &b, 12.5, 5.0, 8.5);
    step(&mut g);
    // Both see each other as a block position within view.
    let seen_by_a = waypoints(&a.drain());
    assert_eq!(
        seen_by_a.last(),
        Some(&(
            WaypointOp::Track,
            b.uuid,
            WaypointPosition::Block([12, 5, 8])
        ))
    );
    assert_eq!(waypoints(&b.drain()).last().unwrap().1, a.uuid);
    assert_eq!(g.locator.connected(a.uuid), vec![b.uuid]);
    // Walking two blocks sends an update, standing still nothing.
    step(&mut g);
    assert!(waypoints(&a.drain()).is_empty());
    put(&mut g, &b, 14.5, 5.0, 8.5);
    step(&mut g);
    assert_eq!(
        waypoints(&a.drain()),
        vec![(
            WaypointOp::Track,
            b.uuid,
            WaypointPosition::Block([14, 5, 8])
        )],
        "a jump of two blocks breaks the connection, which is made again"
    );
    put(&mut g, &b, 15.5, 5.0, 8.5);
    step(&mut g);
    assert_eq!(
        waypoints(&a.drain()),
        vec![(
            WaypointOp::Update,
            b.uuid,
            WaypointPosition::Block([15, 5, 8])
        )]
    );
    // B leaves: A drops the waypoint.
    let b_uuid = b.uuid;
    b.send(ClientAction::Disconnected);
    step(&mut g);
    step(&mut g);
    assert_eq!(
        waypoints(&a.drain()),
        vec![(WaypointOp::Untrack, b_uuid, WaypointPosition::Empty)]
    );
    assert!(g.locator.connected(a.uuid).is_empty());
}

#[test]
fn far_transmitters_are_chunk_then_azimuth_connections() {
    let mut g = game(4, 2);
    let mut a = loaded(&mut g, "a", 2);
    let b = loaded(&mut g, "b", 2);
    put(&mut g, &a, 8.5, 5.0, 8.5);
    put(&mut g, &b, 108.5, 5.0, 8.5);
    step(&mut g);
    let first = waypoints(&a.drain());
    assert_eq!(
        first.last(),
        Some(&(
            WaypointOp::Track,
            b.uuid,
            WaypointPosition::Chunk { x: 6, z: 0 }
        ))
    );
    // Further than 332 blocks only the direction is sent: `atan2(rotateClockwise90(receiver - source))`.
    put(&mut g, &b, 508.5, 5.0, 8.5);
    step(&mut g);
    let far = waypoints(&a.drain());
    assert_eq!(far.len(), 1);
    let WaypointPosition::Azimuth(angle) = far[0].2 else {
        panic!("azimuth connection expected, got {far:?}");
    };
    assert_eq!(far[0].0, WaypointOp::Track);
    // receiver - source = (-500, 0, 0); rotated clockwise: (-z, x) = (0, -500); atan2(z=-500, x=0).
    assert!(
        (angle + std::f32::consts::FRAC_PI_2).abs() < 1e-3,
        "{angle}"
    );
    // Moving round the receiver changes the angle by more than half a degree: an update.
    put(&mut g, &b, 508.5, 5.0, 108.5);
    step(&mut g);
    let turned = waypoints(&a.drain());
    assert_eq!(turned.len(), 1);
    assert_eq!(turned[0].0, WaypointOp::Update);
    // Back to the chunk range: the azimuth connection breaks and becomes a chunk connection.
    put(&mut g, &b, 108.5, 5.0, 8.5);
    step(&mut g);
    let near = waypoints(&a.drain());
    assert_eq!(
        near,
        vec![(
            WaypointOp::Track,
            b.uuid,
            WaypointPosition::Chunk { x: 6, z: 0 }
        )]
    );
}

#[test]
fn ranges_hide_and_the_game_rule_switches_the_bar_off() {
    let mut g = game(4, 2);
    let mut a = loaded(&mut g, "a", 2);
    let b = loaded(&mut g, "b", 2);
    put(&mut g, &a, 8.5, 5.0, 8.5);
    put(&mut g, &b, 40.5, 5.0, 8.5);
    step(&mut g);
    assert_eq!(g.locator.connected(a.uuid), vec![b.uuid]);
    a.drain();
    // The transmit range of B is shorter than the distance: A loses it.
    assert!(g.api_set_player_attribute_base(b.uuid, "waypoint_transmit_range", 30.0));
    step(&mut g);
    assert_eq!(
        waypoints(&a.drain()),
        vec![(WaypointOp::Untrack, b.uuid, WaypointPosition::Empty)]
    );
    // The receive range of A caps it as well: `min(transmit, receive)`.
    assert!(g.api_set_player_attribute_base(b.uuid, "waypoint_transmit_range", 60_000_000.0));
    assert!(g.api_set_player_attribute_base(a.uuid, "waypoint_receive_range", 32.0));
    step(&mut g);
    assert!(
        waypoints(&a.drain()).is_empty(),
        "32 blocks reach, B is at 32"
    );
    assert!(g.api_set_player_attribute_base(a.uuid, "waypoint_receive_range", 33.0));
    step(&mut g);
    assert_eq!(waypoints(&a.drain()).len(), 1);
    assert!(g.api_set_player_attribute_base(a.uuid, "waypoint_receive_range", 60_000_000.0));
    step(&mut g);
    a.drain();
    // Sneaking hides the transmitter (the crouch modifier is -1 multiplied total).
    player_mut(&mut g, &b).sneaking = true;
    step(&mut g);
    assert_eq!(
        waypoints(&a.drain()),
        vec![(WaypointOp::Untrack, b.uuid, WaypointPosition::Empty)]
    );
    player_mut(&mut g, &b).sneaking = false;
    step(&mut g);
    assert_eq!(waypoints(&a.drain()).len(), 1);
    // A carved pumpkin on the head hides, a plain helmet does not.
    player_mut(&mut g, &b).inventory[39] = some_stack("minecraft:carved_pumpkin", 1);
    step(&mut g);
    assert_eq!(waypoints(&a.drain())[0].0, WaypointOp::Untrack);
    player_mut(&mut g, &b).inventory[39] = some_stack("minecraft:iron_helmet", 1);
    step(&mut g);
    assert_eq!(waypoints(&a.drain())[0].0, WaypointOp::Track);
    // Invisibility hides (`effect.waypoint_transmit_range_hide`).
    player_mut(&mut g, &b)
        .effects
        .push(composter_world::EffectInstance {
            effect: super::super::effects::ids::INVISIBILITY,
            amplifier: 0,
            duration: 600,
            ambient: false,
            show_particles: true,
            show_icon: true,
            hidden: None,
        });
    step(&mut g);
    assert_eq!(waypoints(&a.drain())[0].0, WaypointOp::Untrack);
    player_mut(&mut g, &b).effects.clear();
    step(&mut g);
    assert_eq!(waypoints(&a.drain())[0].0, WaypointOp::Track);
    // A spectating transmitter is ignored, but a spectating receiver sees everyone.
    set_mode(&mut g, &b, GameMode::Spectator);
    step(&mut g);
    assert_eq!(waypoints(&a.drain())[0].0, WaypointOp::Untrack);
    set_mode(&mut g, &a, GameMode::Spectator);
    step(&mut g);
    assert_eq!(waypoints(&a.drain())[0].0, WaypointOp::Track);
    set_mode(&mut g, &a, GameMode::Survival);
    set_mode(&mut g, &b, GameMode::Survival);
    step(&mut g);
    a.drain();
    // The game rule: off drops every connection, on makes them again.
    let mut op = op_client(&mut g, "op");
    run(&mut g, &op, "gamerule locator_bar false");
    step(&mut g);
    let off = waypoints(&a.drain());
    assert!(
        off.contains(&(WaypointOp::Untrack, b.uuid, WaypointPosition::Empty)),
        "{off:?}"
    );
    assert!(g.locator.connected(a.uuid).is_empty());
    step(&mut g);
    assert!(waypoints(&a.drain()).is_empty());
    run(&mut g, &op, "gamerule locator_bar true");
    step(&mut g);
    assert!(
        waypoints(&a.drain())
            .iter()
            .any(|w| w.0 == WaypointOp::Track && w.1 == b.uuid)
    );
    op.drain();
}

#[test]
fn waypoint_command_changes_the_icon_clients_see() {
    let mut g = game(4, 2);
    let mut a = loaded(&mut g, "a", 2);
    let b = loaded(&mut g, "b", 2);
    CoreApi::set_op(&mut g, b.uuid, "b", true);
    put(&mut g, &a, 8.5, 5.0, 8.5);
    put(&mut g, &b, 12.5, 5.0, 8.5);
    step(&mut g);
    assert_eq!(
        colors(&a.drain()).last(),
        Some(&("minecraft:default".to_owned(), None))
    );
    run(&mut g, &b, "waypoint modify b color red");
    let got = a.drain();
    assert_eq!(
        waypoints(&got).iter().map(|w| w.0).collect::<Vec<_>>(),
        vec![WaypointOp::Untrack, WaypointOp::Track],
        "mutateIcon untracks and tracks again"
    );
    assert_eq!(
        colors(&got)[1],
        ("minecraft:default".to_owned(), Some(0xFF5555))
    );
    run(&mut g, &b, "waypoint modify b style set minecraft:bowtie");
    assert_eq!(
        colors(&a.drain())[1],
        ("minecraft:bowtie".to_owned(), Some(0xFF5555))
    );
    run(&mut g, &b, "waypoint modify b color reset");
    run(&mut g, &b, "waypoint modify b style reset");
    a.drain();
    // A team colour applies while the icon has no colour (black is 0x303030).
    run(&mut g, &b, "team add red_team");
    run(&mut g, &b, "team modify red_team color black");
    run(&mut g, &b, "team join red_team b");
    step(&mut g);
    step(&mut g);
    let got = a.drain();
    assert!(
        colors(&got).iter().all(|c| c.1.is_none()),
        "the connection keeps the icon it was made with: {got:?}"
    );
    run(&mut g, &b, "waypoint modify b style set minecraft:default");
    assert_eq!(colors(&a.drain())[1].1, Some(0x30_3030));
}

#[test]
fn a_mob_with_a_transmit_range_is_a_waypoint() {
    let mut g = game(4, 2);
    let mut a = loaded(&mut g, "a", 2);
    CoreApi::set_op(&mut g, a.uuid, "a", true);
    put(&mut g, &a, 8.5, 5.0, 8.5);
    step(&mut g);
    a.drain();
    let pig = g
        .spawn_mob(
            composter_data::entities::id("minecraft:pig").unwrap(),
            Position {
                x: 12.5,
                y: -60.0,
                z: 8.5,
            },
        )
        .unwrap();
    let uuid = g.mobs[&pig].uuid;
    step(&mut g);
    assert!(
        waypoints(&a.drain()).is_empty(),
        "a mob transmits nothing by default"
    );
    run(
        &mut g,
        &a,
        "attribute @e[type=pig,limit=1] minecraft:waypoint_transmit_range base set 100",
    );
    step(&mut g);
    let updates = a.drain();
    let got = waypoints(&updates);
    assert_eq!(got.len(), 1, "{got:?} {updates:?}");
    assert_eq!((got[0].0, got[0].1), (WaypointOp::Track, uuid));
    run(
        &mut g,
        &a,
        "attribute @e[type=pig,limit=1] minecraft:waypoint_transmit_range base set 0",
    );
    step(&mut g);
    assert_eq!(waypoints(&a.drain())[0].0, WaypointOp::Untrack);
}

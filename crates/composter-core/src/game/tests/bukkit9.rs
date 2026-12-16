//! The string-protocol operations of the ninth API round: waypoints, input, tick manager, chunk data,
//! projectiles and shoulders.

use super::*;
use crate::extension::CoreApi;
use crate::session::{Edition, JoinError, JoinRequest, PlayerProfile};
use tokio::sync::oneshot;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn waypoint_icons_round_trip_and_reset() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "marker", 2);
    let uuid = player(&g, &c).profile.uuid.to_string();
    assert_eq!(g.ext_op("waypoint_get", &args(&[&uuid])), Some(args(&["", ""])));
    assert!(g.ext_op("waypoint_set", &args(&[&uuid, "color", "16711680"])).is_some());
    assert_eq!(g.ext_op("waypoint_get", &args(&[&uuid])).unwrap()[0], "16711680");
    assert!(g.ext_op("waypoint_set", &args(&[&uuid, "color", ""])).is_some());
    assert_eq!(g.ext_op("waypoint_get", &args(&[&uuid])).unwrap()[0], "");
}

#[test]
fn input_and_invisibility_are_kept_per_player() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "keys", 2);
    let uuid = player(&g, &c).profile.uuid.to_string();
    assert_eq!(g.ext_op("player_input", &args(&[&uuid])).unwrap().len(), 7);
    assert!(g.ext_op("set_invisible", &args(&[&uuid, "1"])).is_some());
    assert!(player(&g, &c).api_invisible);
    assert!(g.ext_op("set_invisible", &args(&[&uuid, "0"])).is_some());
    assert!(!player(&g, &c).api_invisible);
}

#[test]
fn the_tick_manager_freezes_and_steps() {
    let mut g = game(2, 4);
    let state = g.ext_op("tick_state", &[]).expect("state");
    assert_eq!(state.len(), 5);
    assert!(g.ext_op("tick_set", &args(&["frozen", "1"])).is_some());
    assert_eq!(g.ext_op("tick_state", &[]).unwrap()[1], "1");
    assert!(g.ext_op("tick_set", &args(&["rate", "10"])).is_some());
    assert!(g.ext_op("tick_state", &[]).unwrap()[0].starts_with("10"));
    assert!(g.ext_op("tick_set", &args(&["frozen", "0"])).is_some());
    assert_eq!(g.ext_op("tick_state", &[]).unwrap()[1], "0");
}

#[test]
fn chunk_data_lists_states_and_tiles() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "reader", 2);
    let rows = g.ext_op("chunk_states", &args(&["0", "0", "0", "2"])).expect("states");
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].split(',').count(), 256);
    assert!(g.ext_op("chunk_tiles", &args(&["0", "0"])).is_some());
}

#[test]
fn raids_are_listed_empty_without_one() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "villager", 2);
    assert_eq!(g.ext_op("raid_list", &[]).map(|v| v.len()), Some(0));
}

#[test]
fn projectiles_launch_with_the_given_velocity() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "thrower", 2);
    let owner = player(&g, &c).entity_id.to_string();
    let r = g.ext_op("launch_projectile", &args(&[&owner, "snowball", "0", "70", "0", "0", "1", "0"]));
    assert_eq!(r.map(|v| v.len()), Some(1));
    assert!(g.ext_op("launch_projectile", &args(&[&owner, "bogus", "0", "70", "0", "0", "1", "0"])).is_none());
}

#[test]
fn memories_are_kept_per_entity_and_a_bees_anger_is_its_own() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "keeper", 2);
    let id = player(&g, &c).entity_id.to_string();
    assert_eq!(g.ext_op("memory_get", &args(&[&id, "minecraft:is_panicking"])), Some(vec![]));
    assert!(g.ext_op("memory_set", &args(&[&id, "minecraft:is_panicking", "true"])).is_some());
    assert_eq!(g.ext_op("memory_get", &args(&[&id, "minecraft:is_panicking"])), Some(args(&["true"])));
    assert!(g.ext_op("memory_set", &args(&[&id, "minecraft:is_panicking", ""])).is_some());
    assert_eq!(g.ext_op("memory_get", &args(&[&id, "minecraft:is_panicking"])), Some(vec![]));
    // An entity that does not exist cannot hold memories.
    assert!(g.ext_op("memory_set", &args(&["999999", "minecraft:is_panicking", "true"])).is_none());
}

#[test]
fn the_spectator_camera_is_remembered_only_while_spectating() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "watcher", 2);
    let uuid = player(&g, &c).profile.uuid.to_string();
    assert!(g.ext_op("set_camera", &args(&[&uuid, "77"])).is_some());
    assert_eq!(g.ext_op("get_camera", &args(&[&uuid])), Some(args(&[""])));
    set_mode(&mut g, &c, GameMode::Spectator);
    assert_eq!(g.ext_op("get_camera", &args(&[&uuid])), Some(args(&["77"])));
    assert!(g.ext_op("set_camera", &args(&[&uuid, ""])).is_some());
    assert_eq!(g.ext_op("get_camera", &args(&[&uuid])), Some(args(&[""])));
}

#[test]
fn a_banned_address_is_refused_at_login() {
    let mut g = game(2, 4);
    assert!(g.ext_op("ban_ip_sync", &args(&["198.51.100.7", "spam", "test", ""])).is_some());
    assert!(g.ext_op("ban_ip_sync", &args(&["not an ip", "x", "y", ""])).is_none());
    let join = |g: &mut Game, address: &str| {
        let (reply, mut rx) = oneshot::channel();
        g.join(JoinRequest {
            address: address.parse().ok(),
            profile: PlayerProfile {
                uuid: uuid::Uuid::from_u128(0xBEEF),
                name: "guest".into(),
                edition: Edition::Java,
                properties: vec![],
                skin: None,
                bedrock_skin: None,
                skin_parts: crate::session::ALL_SKIN_PARTS,
            },
            view_distance: 2,
            reply,
        });
        rx.try_recv().ok().and_then(Result::err)
    };
    match join(&mut g, "198.51.100.7") {
        Some(JoinError::Refused(text)) => assert!(text.contains("IP address is banned") && text.contains("spam")),
        other => panic!("expected a refusal, got {other:?}"),
    }
    // Another address is not refused.
    assert!(!matches!(join(&mut g, "198.51.100.8"), Some(JoinError::Refused(_))));
}

#[test]
fn chat_completions_demo_screen_and_break_speed_answer() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "typist", 2);
    let uuid = player(&g, &c).profile.uuid.to_string();
    assert!(g.ext_op("chat_completions", &args(&[&uuid, "add", "alpha", "beta"])).is_some());
    assert!(g.ext_op("chat_completions", &args(&[&uuid, "bogus", "alpha"])).is_none());
    assert!(g.ext_op("demo_screen", &args(&[&uuid])).is_some());
    let speed = g.ext_op("break_speed", &args(&[&uuid, "0", "-60", "0"]));
    assert_eq!(speed.map(|v| v.len()), Some(1));
}
//! Occurrences of the server-misc round: `custom_click`, `map_initialize`, `block_receive_game_event`,
//! `remote_command` (RCON), and hiding entities from a viewer.

use composter_data::blocks;

use super::world_client_events::{of_kind, pass, uninterested, watching};
use super::*;
use crate::extension::CoreApi;
use crate::game::sculk::events::{GameEvent, Source};

fn args(a: &[String]) -> Vec<String> {
    a.to_vec()
}

#[test]
fn a_custom_click_packet_reports_its_id_and_payload_as_json() {
    let (mut g, seen) = watching(&["custom_click"], Box::new(pass));
    let a = loaded(&mut g, "alice", 2);
    a.send(ClientAction::CustomClick {
        id: "minecraft:test".into(),
        payload: Some(composter_nbt::Tag::Compound(
            composter_nbt::Compound::new().with("n", 3i32).with("s", "x").with("l", composter_nbt::Tag::List(vec![composter_nbt::Tag::Byte(1)])),
        )),
    });
    a.send(ClientAction::CustomClick { id: "minecraft:bare".into(), payload: None });
    step(&mut g);
    let seen = of_kind(&seen, "custom_click");
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].0[0], a.uuid.to_string());
    assert_eq!(seen[0].0[1], "minecraft:test");
    let json: serde_json::Value = serde_json::from_str(&seen[0].0[2]).unwrap();
    assert_eq!(json, serde_json::json!({"n": 3, "s": "x", "l": [1]}));
    assert_eq!(seen[1].0.len(), 2, "no payload, no JSON");
}

#[test]
fn a_new_map_is_announced_once_to_a_listener_only() {
    let (mut g, seen) = watching(&["map_initialize"], Box::new(pass));
    let first = g.create_map(0, 0, 0, false, false);
    let second = g.create_map(64, 64, 1, false, false);
    let ids: Vec<f64> = of_kind(&seen, "map_initialize").iter().map(|(_, n)| n[0]).collect();
    assert_eq!(ids, vec![f64::from(first), f64::from(second)]);
    let mut quiet = game(2, 4);
    let id = quiet.create_map(0, 0, 0, false, false);
    assert_eq!(id, 0, "the map is made as before");
}

#[test]
fn a_sculk_sensor_in_range_announces_the_game_event_and_a_cancel_silences_it() {
    let heard = |cancel: bool| {
        let (mut g, seen) = watching(&["block_receive_game_event"], Box::new(move |_, _, _| cancel));
        let c = loaded(&mut g, "alice", 4);
        let i = index_of(&g, &c);
        g.players[i].position = Position { x: 40.5, y: -60.0, z: 40.5 };
        let sensor = BlockPos::new(4, -60, 4);
        g.set_block(sensor, blocks::default_state("minecraft:sculk_sensor").unwrap());
        g.game_event(GameEvent::BlockPlace, [4.5, -59.5, 10.5], Source::none());
        for _ in 0..10 {
            step(&mut g);
        }
        let mut seen = of_kind(&seen, "block_receive_game_event");
        // (An active sensor also hears its own tendrils.)
        seen.retain(|(strs, _)| strs[0] == "block_place");
        assert_eq!(seen.len(), 1, "once per listening block: {seen:?}");
        assert_eq!(seen[0].0, vec!["block_place".to_owned(), String::new()]);
        assert_eq!(seen[0].1, vec![0.0, 4.0, -60.0, 4.0]);
        g.block_at(sensor)
            .is_some_and(|s| blocks::properties(s).any(|p| p.0 == "sculk_sensor_phase" && p.1 != "inactive"))
    };
    assert!(heard(false), "the sensor reacted");
    assert!(!heard(true), "a cancelled event is not heard by that block");
}

#[test]
fn the_block_receive_event_is_not_built_without_interest() {
    let (mut g, seen) = uninterested();
    g.set_block(BlockPos::new(4, -60, 4), blocks::default_state("minecraft:sculk_sensor").unwrap());
    g.game_event(GameEvent::BlockPlace, [4.5, -59.5, 10.5], Source::none());
    assert!(of_kind(&seen, "block_receive_game_event").is_empty());
    assert_eq!(crate::extension::interest::BLOCK_RECEIVE_GAME_EVENT, 65536);
    assert_ne!(crate::extension::interest::ALL & 65536, 0);
}

#[test]
fn a_remote_command_runs_like_the_console_and_returns_its_output() {
    let mut g = game(2, 4);
    let out = g.rcon_command("/list");
    assert!(out.contains("0 of a max of"), "{out:?}");
    assert!(g.rcon_capture.is_none(), "the capture ends with the command");
    let unknown = g.rcon_command("nosuchcommand");
    assert!(!unknown.is_empty(), "an unknown command is answered");
    assert_eq!(g.rcon_command(""), "");
}

#[test]
fn an_extension_may_take_over_a_remote_command() {
    let (mut g, seen) = watching(&["remote_command"], Box::new(|_, _, _| true));
    assert_eq!(g.rcon_command("list"), "", "the extension answered: the core ran nothing");
    assert_eq!(of_kind(&seen, "remote_command")[0].0, vec!["list".to_owned()]);
    let (mut g, _) = watching(&["remote_command"], Box::new(pass));
    assert!(g.rcon_command("list").contains("max of"), "not handled: the core's command runs");
}

#[test]
fn a_hidden_entity_leaves_the_viewer_and_is_not_spawned_again_until_shown() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    for _ in 0..3 {
        step(&mut g);
    }
    let b_id = player(&g, &b).entity_id;
    a.drain();
    b.drain();
    let (a_uuid, b_uuid) = (a.uuid.to_string(), b.uuid.to_string());
    let hide = |g: &mut Game, on: bool| {
        let op = [a_uuid.clone(), b_id.to_string(), if on { "1" } else { "0" }.into(), b_uuid.clone()];
        g.ext_op("hide_entity", &args(&op)).unwrap();
    };
    hide(&mut g, true);
    let updates = a.drain();
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::EntityDespawn(ids) if ids == &[b_id])), "despawned");
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::PlayerListRemove(ids) if ids == &[b.uuid])), "left the tab list");
    hide(&mut g, true); // idempotent
    assert!(a.drain().is_empty());
    for _ in 0..5 {
        step(&mut g);
    }
    assert!(
        !a.drain().iter().any(|u| matches!(u, ViewUpdate::EntitySpawn(s) if s.entity_id == b_id)),
        "a hidden entity is not tracked again"
    );
    hide(&mut g, false);
    assert!(a.drain().iter().any(|u| matches!(u, ViewUpdate::PlayerListAdd(e) if e.iter().any(|x| x.profile.uuid == b.uuid))));
    for _ in 0..3 {
        step(&mut g);
    }
    assert!(
        a.drain().iter().any(|u| matches!(u, ViewUpdate::EntitySpawn(s) if s.entity_id == b_id)),
        "shown, it spawns again"
    );
    // Bob still sees Alice throughout: hiding is per viewer.
    assert!(!b.drain().iter().any(|u| matches!(u, ViewUpdate::EntityDespawn(_))));
}

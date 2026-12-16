//! The string-protocol operations of the twelfth API round: the mutable recipe tables, maps, memories that steer mobs.
//! Recipe names sort last ("zzz:") so the parallel tests of other modules keep their crafting ids.

use super::*;
use crate::extension::CoreApi;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn a_plugin_recipe_is_added_found_and_removed() {
    let mut g = game(2, 4);
    let item = |n: &str| composter_data::items::id(n).unwrap();
    let stone = ItemStack::new(item("minecraft:diamond"), 3);
    let before = g.ext_op("recipe_generation", &[]).unwrap();
    let dirt = item("minecraft:dirt").to_string();
    let added = g.ext_op_items("recipe_add_shapeless", &args(&["zzz:bukkit12_dirt", &dirt, &dirt]), vec![Some(stone)]);
    assert_eq!(added, Some(Vec::new()));
    assert_ne!(g.ext_op("recipe_generation", &[]).unwrap(), before);
    assert!(composter_data::recipes::by_name("zzz:bukkit12_dirt").is_some());
    // The same name cannot be taken twice.
    let again = g.ext_op_items("recipe_add_shapeless", &args(&["zzz:bukkit12_dirt", &dirt]), vec![Some(ItemStack::new(item("minecraft:stone"), 1))]);
    assert_eq!(again, None);
    assert_eq!(g.ext_op("recipe_remove", &args(&["zzz:bukkit12_dirt"])), Some(Vec::new()));
    assert!(composter_data::recipes::by_name("zzz:bukkit12_dirt").is_none());
    assert_eq!(g.ext_op("recipe_remove", &args(&["zzz:bukkit12_dirt"])), None);
}

#[test]
fn plugin_maps_are_drawn_and_read_back() {
    let mut g = game(2, 4);
    let id = g.ext_op("map_create", &args(&["minecraft:overworld", "0", "0", "3", "0", "0"])).unwrap().remove(0);
    assert!(g.ext_op("map_exists", &args(&[&id])).is_some());
    assert!(g.ext_op("map_exists", &args(&["99999"])).is_none());
    let pixels = g.ext_op("map_pixels", &args(&[&id])).unwrap().remove(0);
    assert_eq!(pixels.len(), 128 * 128 * 2);
    // Two pixels of colour 0x2a: both change; painting them again changes nothing.
    assert_eq!(g.ext_op("map_paint", &args(&[&id, "1", "1", "2", "1", "2a2a"])), Some(args(&["2"])));
    assert_eq!(g.ext_op("map_paint", &args(&[&id, "1", "1", "2", "1", "2a2a"])), Some(args(&["0"])));
    assert!(g.ext_op("map_paint", &args(&[&id, "127", "0", "2", "1", "2a2a"])).is_none());
}

#[test]
fn memories_steer_the_mobs_that_have_an_equivalent() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "herder", 2);
    let uuid = player(&g, &c).profile.uuid.to_string();
    // A player holds a memory without it steering anything.
    let id = player(&g, &c).entity_id.to_string();
    assert!(g.ext_op("memory_set", &args(&[&id, "minecraft:attack_target", &uuid])).is_some());
    // Unknown targets are refused by the hook but the memory is kept.
    assert_eq!(g.ext_op("memory_get", &args(&[&id, "minecraft:attack_target"])), Some(args(&[&uuid])));
}
#[test]
fn chat_becomes_chat_packets_only_for_java_players_when_enabled_and_a_message_can_be_deleted() {
    use crate::session::DisguisedKind;
    let mut cfg = config(4, 4);
    cfg.java_chat_packets = true;
    let mut g = game_with(
        cfg,
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let mut a = loaded(&mut g, "Alice", 2);
    a.drain();
    a.send(ClientAction::Chat("hi".into()));
    step(&mut g);
    let seen = a.drain();
    assert!(
        seen.iter().any(|u| matches!(u, ViewUpdate::PlayerChat { name, message, .. } if name == "Alice" && message == "hi")),
        "{seen:?}"
    );
    assert!(!seen.iter().any(|u| matches!(u, ViewUpdate::SystemMessage(_))));
    g.console_command("say hey");
    let seen = a.drain();
    assert!(seen.iter().any(|u| matches!(
        u,
        ViewUpdate::DisguisedChat { kind: DisguisedKind::Say, name, message } if name == "Server" && message == "hey"
    )));
    // `Player.deleteMessage`: a 256 byte signature as hex
    let hex = "ab".repeat(256);
    assert_eq!(
        g.ext_op("delete_chat", &args(&[&a.uuid.to_string(), &hex])),
        Some(Vec::new())
    );
    assert!(a.drain().iter().any(|u| matches!(u, ViewUpdate::DeleteChat(s) if s.len() == 256 && s[0] == 0xab)));
    assert_eq!(g.ext_op("delete_chat", &args(&[&a.uuid.to_string(), "abcd"])), None);
}

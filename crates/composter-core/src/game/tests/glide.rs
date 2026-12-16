//! Elytra gliding and plugin messages.

use super::*;
use crate::session::CHEST_SLOT;

fn gliding(updates: &[ViewUpdate]) -> Vec<bool> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntityFlags { gliding, .. } => Some(*gliding),
            _ => None,
        })
        .collect()
}

fn airborne_with_elytra(damage: u16) -> (Game, Client) {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "glider", 2);
    let mut worn = stack("minecraft:elytra", 1);
    worn.damage = damage;
    give(&mut g, &c, Slot::Inventory(CHEST_SLOT), Some(worn));
    step(&mut g);
    player_mut(&mut g, &c).on_ground = false;
    (g, c)
}

#[test]
fn a_glide_starts_in_the_air_with_an_elytra_and_shows_in_the_flags() {
    let (mut g, c) = airborne_with_elytra(0);
    let mut watcher = loaded(&mut g, "watcher", 2);
    step(&mut g);
    watcher.drain();
    c.send(ClientAction::SetGliding(true));
    step(&mut g);
    assert!(player(&g, &c).gliding);
    assert_eq!(gliding(&watcher.drain()), vec![true]);
}

#[test]
fn a_glide_is_refused_without_an_elytra_on_the_ground_or_when_it_is_about_to_break() {
    let (mut g, c) = airborne_with_elytra(0);
    give(&mut g, &c, Slot::Inventory(CHEST_SLOT), None);
    c.send(ClientAction::SetGliding(true));
    step(&mut g);
    assert!(!player(&g, &c).gliding, "no elytra");

    let (mut g, c) = airborne_with_elytra(0);
    player_mut(&mut g, &c).on_ground = true;
    c.send(ClientAction::SetGliding(true));
    step(&mut g);
    assert!(!player(&g, &c).gliding, "on the ground");

    let max = composter_data::items::max_damage(item_id("minecraft:elytra"));
    let (mut g, c) = airborne_with_elytra(max - 1);
    c.send(ClientAction::SetGliding(true));
    step(&mut g);
    assert!(
        !player(&g, &c).gliding,
        "the next point of wear would break it"
    );
}

#[test]
fn a_glide_ends_on_landing_and_wears_the_elytra_every_twenty_ticks() {
    let (mut g, c) = airborne_with_elytra(0);
    c.send(ClientAction::SetGliding(true));
    step(&mut g);
    for _ in 0..40 {
        step(&mut g);
    }
    let worn = slot_of(&g, &c, Slot::Inventory(CHEST_SLOT)).expect("still worn");
    assert!(worn.damage >= 1, "worn after 40 ticks: {}", worn.damage);
    assert!(player(&g, &c).gliding);
    player_mut(&mut g, &c).on_ground = true;
    step(&mut g);
    assert!(!player(&g, &c).gliding);
}

#[test]
fn plugin_messages_track_brand_and_channels() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "plug", 2);
    let uuid = c.uuid;
    let mut brand = vec![7];
    brand.extend_from_slice(b"vanilla");
    c.send(ClientAction::PluginMessage {
        channel: "minecraft:brand".into(),
        data: brand,
    });
    c.send(ClientAction::PluginMessage {
        channel: "minecraft:register".into(),
        data: b"mcs:test\0mcs:other".to_vec(),
    });
    step(&mut g);
    c.drain();
    let api = &mut g as &mut dyn CoreApi;
    assert_eq!(api.client_brand(uuid).as_deref(), Some("vanilla"));
    assert!(api.send_plugin_message(uuid, "mcs:test", b"hi"));
    assert!(!api.send_plugin_message(uuid, "mcs:unregistered", b"hi"));
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::PluginMessage { channel, data } if channel == "mcs:test" && data == b"hi"
    )));
    c.send(ClientAction::PluginMessage {
        channel: "minecraft:unregister".into(),
        data: b"mcs:test".to_vec(),
    });
    step(&mut g);
    assert!(!(&mut g as &mut dyn CoreApi).send_plugin_message(uuid, "mcs:test", b"hi"));
}

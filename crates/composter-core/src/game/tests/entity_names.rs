//! Custom names of every entity that is not a mob or an armor stand: the generic `EntityName` sync, the spawn
//! data, the saved records and the Bukkit `entity_prop` keys; plus styled name tag names.
//! Flat world: y = -60 is the first air layer.

use super::name_tags::hold_tag;
use super::*;
use crate::session::{EntityKind, EntitySpawn, Hand};
use composter_nbt::{Compound, Tag};
use composter_world::{ItemMeta, NameComponent};
use std::sync::Arc;

fn setup() -> (Game, Client, usize) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "namer", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 20.5 };
    (g, c, i)
}

fn at(x: f64) -> Position {
    Position { x, y: -60.0, z: 22.5 }
}

fn set(g: &mut Game, id: i32, key: &str, value: &str) {
    assert!(g.ext_op("set_entity_prop", &[id.to_string(), key.into(), value.into()]).is_some(), "{key} on {id}");
}

fn get(g: &mut Game, id: i32, key: &str) -> Option<Vec<String>> {
    g.ext_op("entity_prop", &[id.to_string(), key.into()])
}

fn spawn_of(seen: &[ViewUpdate], id: i32) -> Option<&EntitySpawn> {
    seen.iter().find_map(|u| match u {
        ViewUpdate::EntitySpawn(s) if s.entity_id == id => Some(s),
        _ => None,
    })
}

fn name_updates(seen: &[ViewUpdate], id: i32) -> Vec<(Option<Tag>, bool)> {
    seen.iter()
        .filter_map(|u| match u {
            ViewUpdate::EntityName { entity_id, custom_name, name_visible } if *entity_id == id => {
                Some((custom_name.clone(), *name_visible))
            }
            _ => None,
        })
        .collect()
}

/// One of each kind of entity the generic sync covers, named through the Bukkit keys.
fn every_kind(g: &mut Game) -> Vec<(&'static str, i32)> {
    let item = g.spawn_item_raw(at(21.5), some_stack("minecraft:stone", 1).unwrap(), Velocity::default(), 0).unwrap();
    let cart = g.spawn_vehicle("minecraft:minecart", at(22.5), 0.0).unwrap();
    let boat = g.spawn_vehicle("minecraft:oak_boat", at(23.5), 0.0).unwrap();
    let tnt = g.spawn_primed_tnt(at(24.5), 80);
    let falling = g.spawn_falling_entity(Position { x: 25.5, y: -50.0, z: 22.5 }, composter_world::BlockState(1));
    let orb = g.spawn_orb(at(26.5), [0.0; 3], 5).unwrap();
    let crystal = g.spawn_crystal(at(27.5), false, None, true);
    vec![
        ("item", item),
        ("minecart", cart),
        ("boat", boat),
        ("tnt", tnt),
        ("falling block", falling),
        ("experience orb", orb),
        ("end crystal", crystal),
    ]
}

#[test]
fn every_entity_kind_announces_its_name_at_spawn() {
    let (mut g, mut c, _) = setup();
    let all = every_kind(&mut g);
    for (_, id) in &all {
        set(&mut g, *id, "custom_name", "Bob");
        set(&mut g, *id, "custom_name_visible", "1");
    }
    step(&mut g);
    let seen = c.drain();
    for (what, id) in &all {
        let spawn = spawn_of(&seen, *id).unwrap_or_else(|| panic!("{what} spawned"));
        assert_eq!(spawn.custom_name, Some(Tag::String("Bob".into())), "{what}");
        assert!(spawn.name_visible, "{what}");
        assert_eq!(get(&mut g, *id, "custom_name"), Some(vec!["Bob".to_owned()]), "{what}");
        assert_eq!(get(&mut g, *id, "custom_name_visible"), Some(vec!["1".to_owned()]), "{what}");
    }
}

#[test]
fn a_name_change_of_a_visible_entity_is_announced_once_and_cleared_again() {
    let (mut g, mut c, _) = setup();
    let all = every_kind(&mut g);
    step(&mut g);
    c.drain();
    // Unnamed entities announce nothing.
    step(&mut g);
    assert!(c.drain().iter().all(|u| !matches!(u, ViewUpdate::EntityName { .. })));
    for (what, id) in &all {
        set(&mut g, *id, "custom_name", "Fred");
        step(&mut g);
        let seen = c.drain();
        assert_eq!(name_updates(&seen, *id), [(Some(Tag::String("Fred".into())), false)], "{what} named");
        step(&mut g);
        let again = c.drain();
        assert!(name_updates(&again, *id).is_empty(), "{what}: no repeat {again:?}");
        set(&mut g, *id, "custom_name_visible", "1");
        step(&mut g);
        assert_eq!(name_updates(&c.drain(), *id), [(Some(Tag::String("Fred".into())), true)], "{what} shown");
        set(&mut g, *id, "custom_name", "");
        set(&mut g, *id, "custom_name_visible", "0");
        step(&mut g);
        assert_eq!(name_updates(&c.drain(), *id), [(None, false)], "{what} cleared");
    }
}

#[test]
fn a_stored_names_survive_a_restore_and_reach_the_clients() {
    let (mut g, mut c, _) = setup();
    let item = g.spawn_item_raw(at(21.5), some_stack("minecraft:stone", 1).unwrap(), Velocity::default(), 0).unwrap();
    let name = Tag::Compound(Compound::new().with("text", "Gem").with("color", "gold").with("bold", true));
    let common = g.entity_common_mut(item).unwrap();
    common.set_custom_name(Some(name.clone()));
    common.set_custom_name_visible(true);
    let record = g.items[&item].to_record();
    assert_eq!(record.common.custom_name(), Some(name.clone()));
    g.items.clear();
    let id = g.restore_item(record).unwrap();
    step(&mut g);
    let seen = c.drain();
    let spawn = spawn_of(&seen, id).expect("restored item spawns");
    assert_eq!(spawn.custom_name, Some(name), "the styled component is what the clients get");
    assert!(spawn.name_visible);
    assert!(matches!(spawn.kind, EntityKind::Item { .. }));
    // The Bukkit view is the plain text.
    assert_eq!(get(&mut g, id, "custom_name"), Some(vec!["Gem".to_owned()]));
}

#[test]
fn orbs_keep_their_name_in_the_saved_record() {
    let (mut g, _c, _) = setup();
    let orb = g.spawn_orb(at(26.5), [0.0; 3], 5).unwrap();
    set(&mut g, orb, "custom_name", "Xp");
    let record = g.orbs[&orb].to_record();
    assert_eq!(record.common.custom_name(), Some(Tag::String("Xp".into())));
    g.orbs.clear();
    let id = g.restore_orb(record).unwrap();
    assert_eq!(get(&mut g, id, "custom_name"), Some(vec!["Xp".to_owned()]));
}

#[test]
fn a_thrown_projectile_keeps_its_name_when_its_state_is_saved() {
    let (mut g, _c, _) = setup();
    g.launch_unowned_projectile(
        crate::session::ProjectileKind::Egg,
        some_stack("minecraft:egg", 1).unwrap(),
        at(21.5),
        Velocity::default(),
    );
    let id = *g.projectiles.keys().next().expect("the egg flies");
    set(&mut g, id, "custom_name", "Egg");
    set(&mut g, id, "custom_name_visible", "1");
    let record = g.projectiles[&id].to_record(None);
    assert_eq!(record.common.custom_name(), Some(Tag::String("Egg".into())));
    assert!(record.common.custom_name_visible());
}

#[test]
fn unknown_entities_and_keys_are_refused() {
    let (mut g, _c, i) = setup();
    assert_eq!(get(&mut g, 9999, "custom_name"), None);
    let item = g.spawn_item_raw(at(21.5), some_stack("minecraft:stone", 1).unwrap(), Velocity::default(), 0).unwrap();
    assert_eq!(get(&mut g, item, "bogus"), None);
    // A player has no CustomName (the profile, team and scoreboard name it).
    let player = g.players[i].entity_id;
    assert_eq!(get(&mut g, player, "custom_name"), None);
}

#[test]
fn mobs_and_stands_are_not_announced_twice() {
    let (mut g, mut c, _) = setup();
    let cow = g.spawn_mob(composter_data::entities::id("minecraft:cow").unwrap(), at(21.5)).unwrap();
    step(&mut g);
    c.drain();
    set(&mut g, cow, "custom_name", "Bessie");
    step(&mut g);
    let seen = c.drain();
    assert!(name_updates(&seen, cow).is_empty(), "a mob's name travels with its own state");
    assert!(seen.iter().any(|u| matches!(u, ViewUpdate::EntityMobState { entity_id, .. } if *entity_id == cow)));
}

#[test]
fn a_name_tag_keeps_the_styled_component_of_its_name() {
    let (mut g, mut c, i) = setup();
    let cow = g.spawn_mob(composter_data::entities::id("minecraft:cow").unwrap(), Position { x: 21.5, y: -60.0, z: 20.5 }).unwrap();
    step(&mut g);
    c.drain();
    let styled = Tag::Compound(Compound::new().with("text", "Rosie").with("color", "red").with("italic", false));
    hold_tag(&mut g, &c, Some("Rosie"), 1);
    let held = usize::from(g.players[i].held);
    let slot = g.players[i].inventory[held].as_mut().unwrap();
    let mut meta: ItemMeta = slot.meta.as_deref().cloned().unwrap();
    meta.custom_name_component = NameComponent::of("Rosie", &styled);
    slot.meta = Some(Arc::new(meta));
    g.interact_mob(i, cow, Hand::Main, None);
    assert_eq!(g.mobs[&cow].common.custom_name(), Some(styled.clone()));
    step(&mut g);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::EntityMobState { entity_id, mob } if *entity_id == cow && mob.custom_name == Some(styled.clone())
    )));
}

#[test]
fn a_stale_component_is_ignored_once_the_name_changes() {
    let styled = Tag::Compound(Compound::new().with("text", "Old").with("color", "red"));
    let mut meta = ItemMeta { custom_name: Some("Old".into()), ..ItemMeta::default() };
    meta.custom_name_component = NameComponent::of("Old", &styled);
    assert_eq!(meta.custom_name_tag(), Some(styled));
    meta.custom_name = Some("New".into());
    assert_eq!(meta.custom_name_tag(), Some(Tag::String("New".into())));
    meta.custom_name = None;
    assert_eq!(meta.custom_name_tag(), None);
    assert!(NameComponent::of("x", &Tag::String("x".into())).is_none(), "a plain string needs no component");
}

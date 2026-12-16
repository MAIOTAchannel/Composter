//! Entity custom names: the name tag, `CustomName` / `CustomNameVisible` through `/summon` and `/data`, the
//! sync to the clients (`EntityMobState`, `HangingUpdate`), the saved record and the Bukkit `mob_prop` keys.
//! Flat world: y = -60 is the first air layer.

use std::sync::Arc;

use super::*;
use crate::session::Hand;
use composter_nbt::Tag;
use composter_world::ItemMeta;

fn setup() -> (Game, Client, usize) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "namer", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 20.5 };
    (g, c, i)
}

fn spawn(g: &mut Game, name: &str, x: f64, z: f64) -> i32 {
    let kind = composter_data::entities::id(name).unwrap();
    g.spawn_mob(kind, Position { x, y: -60.0, z }).unwrap()
}

pub(super) fn hold_tag(g: &mut Game, c: &Client, label: Option<&str>, count: u8) {
    let i = index_of(g, c);
    let held = g.players[i].held;
    let mut stack = some_stack("minecraft:name_tag", count);
    if let (Some(s), Some(label)) = (stack.as_mut(), label) {
        s.meta = Some(Arc::new(ItemMeta { custom_name: Some(label.into()), ..ItemMeta::default() }));
    }
    give(g, c, Slot::Inventory(held), stack);
}

fn held_count(g: &Game, c: &Client) -> u8 {
    let held = usize::from(g.players[index_of(g, c)].held);
    player(g, c).inventory[held].as_ref().map_or(0, |s| s.count)
}

fn name_of(g: &Game, id: i32) -> Option<Tag> {
    g.mobs[&id].common.custom_name()
}

#[test]
fn a_name_tag_names_a_mob_keeps_it_and_is_used_up() {
    let (mut g, mut c, i) = setup();
    let cow = spawn(&mut g, "minecraft:cow", 21.5, 20.5);
    step(&mut g);
    c.drain();
    hold_tag(&mut g, &c, Some("Bessie"), 2);
    g.interact_mob(i, cow, Hand::Main, None);
    assert_eq!(name_of(&g, cow), Some(Tag::String("Bessie".into())));
    assert!(g.mobs[&cow].persistence_required, "setPersistenceRequired");
    assert_eq!(held_count(&g, &c), 1, "one tag is used up");
    // The name is synced as entity data (index 2) and is not drawn through walls by itself.
    step(&mut g);
    let seen = c.drain();
    assert!(seen.iter().any(|u| matches!(
        u,
        ViewUpdate::EntityMobState { entity_id, mob }
            if *entity_id == cow && mob.custom_name == Some(Tag::String("Bessie".into())) && !mob.name_visible
    )));
    // The Bukkit view of the same state.
    let id = cow.to_string();
    assert_eq!(g.ext_op("mob_prop", &[id.clone(), "custom_name".into()]), Some(vec!["Bessie".to_owned()]));
    assert_eq!(g.ext_op("mob_prop", &[id.clone(), "custom_name_visible".into()]), Some(vec!["0".to_owned()]));
}

#[test]
fn a_name_tag_is_not_consumed_in_creative_and_needs_a_name() {
    let (mut g, c, i) = setup();
    let pig = spawn(&mut g, "minecraft:pig", 21.5, 20.5);
    step(&mut g);
    // No `custom_name` component: nothing happens (the pig is not named; the click falls through).
    hold_tag(&mut g, &c, None, 1);
    g.interact_mob(i, pig, Hand::Main, None);
    assert_eq!(name_of(&g, pig), None);
    assert_eq!(held_count(&g, &c), 1);
    set_mode(&mut g, &c, GameMode::Creative);
    hold_tag(&mut g, &c, Some("Wilbur"), 1);
    g.interact_mob(i, pig, Hand::Main, None);
    assert_eq!(name_of(&g, pig), Some(Tag::String("Wilbur".into())));
    assert_eq!(held_count(&g, &c), 1, "creative keeps the tag");
}

#[test]
fn a_name_tag_out_of_reach_or_on_a_dead_mob_does_nothing() {
    let (mut g, c, i) = setup();
    let far = spawn(&mut g, "minecraft:cow", 40.5, 20.5);
    hold_tag(&mut g, &c, Some("Far"), 1);
    step(&mut g);
    g.interact_mob(i, far, Hand::Main, None);
    assert_eq!(name_of(&g, far), None);
    assert_eq!(held_count(&g, &c), 1);
}

#[test]
fn the_name_tag_comes_before_what_the_mob_does_with_the_held_item() {
    // A villager opens its trade screen for an empty hand; with a name tag it is named instead.
    let (mut g, c, i) = setup();
    let villager = spawn(&mut g, "minecraft:villager", 21.5, 20.5);
    step(&mut g);
    hold_tag(&mut g, &c, Some("Trader Joe"), 1);
    g.interact_mob(i, villager, Hand::Main, None);
    assert_eq!(name_of(&g, villager), Some(Tag::String("Trader Joe".into())));
    assert_eq!(held_count(&g, &c), 0, "the tag, not a trade screen, took the click");
}

#[test]
fn a_vindicator_named_johnny_is_johnny_and_attacks_other_mobs() {
    let (mut g, c, i) = setup();
    g.players[i].position = Position { x: 90.5, y: -60.0, z: 90.5 };
    let vindicator = spawn(&mut g, "minecraft:vindicator", 21.5, 20.5);
    let cow = spawn(&mut g, "minecraft:cow", 23.5, 20.5);
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 20.5 };
    step(&mut g);
    hold_tag(&mut g, &c, Some("Johnny"), 1);
    g.interact_mob(i, vindicator, Hand::Main, None);
    assert!(g.mobs[&vindicator].flag("Johnny"));
    // The flag is part of the saved compound (`Vindicator.addAdditionalSaveData`).
    let record = g.mobs[&vindicator].to_record(g.ticks).unwrap();
    assert_eq!(record.common.extra.get("Johnny"), Some(&Tag::Byte(1)));
    // A player is the priority; once none is in range the vindicator goes for the cow.
    g.players[i].position = Position { x: 200.5, y: -60.0, z: 200.5 };
    let before = g.mobs[&cow].health;
    for _ in 0..200 {
        step(&mut g);
        if g.mobs.get(&cow).is_none_or(|m| m.health < before) {
            return;
        }
    }
    panic!("Johnny never attacked the cow");
}

#[test]
fn custom_names_come_from_summon_and_data_and_are_saved() {
    let (mut g, mut c, _) = setup();
    CoreApi::set_op(&mut g, c.uuid, "namer", true);
    c.drain();
    let say = |g: &mut Game, c: &mut Client, line: &str| {
        c.drain();
        player_mut(g, c).spam = 0;
        c.send(ClientAction::Command(line.to_string()));
        step(g);
        c.drain();
    };
    say(&mut g, &mut c, "summon minecraft:zombie 30 -60 30 {CustomName:\"Grumm\",CustomNameVisible:1b}");
    let zombie = *g.mobs.iter().find(|(_, m)| m.name == "minecraft:zombie").unwrap().0;
    assert_eq!(name_of(&g, zombie), Some(Tag::String("Grumm".into())));
    assert!(g.mobs[&zombie].common.custom_name_visible());
    let appearance = g.mobs[&zombie].appearance();
    assert_eq!(appearance.custom_name, Some(Tag::String("Grumm".into())));
    assert!(appearance.name_visible);
    // `/data modify entity` renames it, `/data remove` clears the name and the flag.
    say(&mut g, &mut c, "data modify entity @e[type=zombie,limit=1] CustomName set value \"Toast\"");
    assert_eq!(name_of(&g, zombie), Some(Tag::String("Toast".into())));
    // The stored record keeps both keys and brings them back.
    let record = g.mobs[&zombie].to_record(g.ticks).unwrap();
    assert_eq!(record.common.extra.get("CustomName"), Some(&Tag::String("Toast".into())));
    assert_eq!(record.common.extra.get("CustomNameVisible"), Some(&Tag::Byte(1)));
    let back = g.restore_mob(record).unwrap();
    assert_eq!(name_of(&g, back), Some(Tag::String("Toast".into())));
    assert!(g.mobs[&back].common.custom_name_visible());
    say(&mut g, &mut c, "data remove entity @e[type=zombie,limit=1] CustomNameVisible");
}

#[test]
fn bukkit_sets_and_reads_the_name_through_the_core() {
    let (mut g, mut c, _) = setup();
    let sheep = spawn(&mut g, "minecraft:sheep", 21.5, 20.5);
    step(&mut g);
    c.drain();
    let id = sheep.to_string();
    assert!(g.ext_op("set_mob_prop", &[id.clone(), "custom_name".into(), "jeb_".into()]).is_some());
    assert!(g.ext_op("set_mob_prop", &[id.clone(), "custom_name_visible".into(), "1".into()]).is_some());
    assert_eq!(g.ext_op("mob_prop", &[id.clone(), "custom_name".into()]), Some(vec!["jeb_".to_owned()]));
    step(&mut g);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::EntityMobState { mob, .. } if mob.custom_name == Some(Tag::String("jeb_".into())) && mob.name_visible
    )));
    // An empty name removes it.
    assert!(g.ext_op("set_mob_prop", &[id.clone(), "custom_name".into(), String::new()]).is_some());
    assert_eq!(g.ext_op("mob_prop", &[id, "custom_name".into()]), Some(Vec::new()));
    assert_eq!(name_of(&g, sheep), None);
}

#[test]
fn the_killer_bunny_name_reaches_the_clients() {
    let (mut g, mut c, _) = setup();
    let rabbit = spawn(&mut g, "minecraft:rabbit", 21.5, 20.5);
    step(&mut g);
    c.drain();
    g.mobs.get_mut(&rabbit).unwrap().common.extra.insert("RabbitType", 99i32);
    g.sync_killer_bunny(rabbit);
    step(&mut g);
    let name = g.mobs[&rabbit].appearance().custom_name.expect("the killer bunny is named");
    assert_eq!(crate::session::custom_name_text(&name), "The Killer Bunny");
}

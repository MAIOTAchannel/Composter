//! Events the core announces as occurrences in the fourteenth Bukkit round: entity interaction, health regained,
//! vehicles, hand swapping and note blocks. Flat world: y = -60 is the first air layer.

use std::sync::{Arc, Mutex};

use super::*;
use crate::extension::{CoreApi, Event, Extension};
use crate::session::Hand;

type Seen = Arc<Mutex<Vec<(String, Vec<String>, Vec<f64>)>>>;

/// Records every occurrence (`kind`, strs, nums) and cancels the kinds it was told to.
struct Spy {
    seen: Seen,
    cancel: &'static [&'static str],
}

impl Extension for Spy {
    fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
        if let Event::Occurrence { kind, strs, nums, cancelled, .. } = event {
            self.seen.lock().unwrap().push(((*kind).to_owned(), strs.clone(), nums.clone()));
            if self.cancel.contains(kind) {
                *cancelled = true;
            }
        }
    }
}

fn spy(g: &mut Game, cancel: &'static [&'static str]) -> Seen {
    let seen: Seen = Arc::default();
    g.set_extension(Some(Box::new(Spy { seen: seen.clone(), cancel })));
    g.start_extension();
    seen
}

fn count(seen: &Seen, kind: &str) -> usize {
    seen.lock().unwrap().iter().filter(|e| e.0 == kind).count()
}

fn setup() -> (Game, Client, usize) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "actor", 2);
    let i = index_of(&g, &c);
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 20.5 };
    (g, c, i)
}

#[test]
fn interacting_with_a_mob_is_an_event_that_can_cancel_the_use() {
    let (mut g, c, i) = setup();
    let kind = composter_data::entities::id("minecraft:sheep").unwrap();
    let sheep = g.spawn_mob(kind, Position { x: 21.5, y: -60.0, z: 20.5 }).unwrap();
    g.mobs.get_mut(&sheep).unwrap().baby_ticks = 0;
    step(&mut g);
    let held = usize::from(g.players[i].held);
    give(&mut g, &c, Slot::Inventory(held as u8), some_stack("minecraft:shears", 1));
    let seen = spy(&mut g, &["player_interact_entity"]);
    g.interact_mob(i, sheep, Hand::Main, Some([0.1, 0.5, 0.2]));
    assert!(!g.mobs[&sheep].is_sheared(), "the cancelled interaction shears nothing");
    assert_eq!(count(&seen, "player_interact_entity"), 1);
    let nums = seen.lock().unwrap()[0].2.clone();
    assert_eq!(nums, vec![f64::from(sheep), 0.0, 1.0, 0.1, 0.5, 0.2]);
}

#[test]
fn regained_health_is_announced_and_can_be_cancelled() {
    let (mut g, _c, i) = setup();
    g.players[i].health = 10.0;
    let seen = spy(&mut g, &[]);
    g.heal_target_as(super::super::effects::Target::Player(i), 2.0, "EATING");
    assert_eq!(g.players[i].health, 12.0);
    {
        let seen = seen.lock().unwrap();
        let (_, strs, nums) = seen.iter().find(|e| e.0 == "entity_regain_health").expect("announced");
        assert_eq!(strs[1], "EATING");
        assert_eq!(nums[0], 2.0);
    }
    let _ = spy(&mut g, &["entity_regain_health"]);
    g.heal_target(super::super::effects::Target::Player(i), 5.0);
    assert_eq!(g.players[i].health, 12.0, "a cancelled regain heals nothing");
}

#[test]
fn a_cancelled_vehicle_create_event_leaves_no_vehicle() {
    let (mut g, _c, _i) = setup();
    let seen = spy(&mut g, &["vehicle_create"]);
    let at = Position { x: 25.5, y: -60.0, z: 25.5 };
    assert!(g.spawn_vehicle("minecraft:oak_boat", at, 0.0).is_none());
    assert!(g.vehicles.is_empty());
    assert_eq!(count(&seen, "vehicle_create"), 1);
    let _ = spy(&mut g, &[]);
    assert!(g.spawn_vehicle("minecraft:oak_boat", at, 0.0).is_some());
}

#[test]
fn a_cancelled_hand_swap_keeps_both_items() {
    let (mut g, c, i) = setup();
    let held = g.players[i].held;
    give(&mut g, &c, Slot::Inventory(held), some_stack("minecraft:stone", 1));
    give(&mut g, &c, Slot::Inventory(crate::session::OFFHAND_SLOT), some_stack("minecraft:dirt", 1));
    let seen = spy(&mut g, &["player_swap_hand_items"]);
    g.swap_items(i, Slot::Inventory(held), Slot::Inventory(crate::session::OFFHAND_SLOT));
    assert_eq!(count(&seen, "player_swap_hand_items"), 1);
    let stone = composter_data::items::id("minecraft:stone").unwrap();
    assert_eq!(player(&g, &c).inventory[usize::from(held)].as_ref().unwrap().item, stone);
    let _ = spy(&mut g, &[]);
    g.swap_items(i, Slot::Inventory(held), Slot::Inventory(crate::session::OFFHAND_SLOT));
    let dirt = composter_data::items::id("minecraft:dirt").unwrap();
    assert_eq!(player(&g, &c).inventory[usize::from(held)].as_ref().unwrap().item, dirt);
}
//! Shearing, berry harvests, entity targets, portal events and the other behaviour behind the
//! Bukkit events of the sixth round. Flat world: y = -60 is the first air layer.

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

fn spawn(g: &mut Game, name: &str, x: f64, z: f64) -> i32 {
    let kind = composter_data::entities::id(name).unwrap();
    g.spawn_mob(kind, Position { x, y: -60.0, z }).unwrap()
}

fn held_shears(g: &mut Game, c: &Client) -> usize {
    let i = index_of(g, c);
    let held = g.players[i].held;
    give(g, c, Slot::Inventory(held), some_stack("minecraft:shears", 1));
    i
}

fn setup() -> (Game, Client, usize) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "shearer", 2);
    let i = index_of(&g, &c);
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 20.5 };
    (g, c, i)
}

fn items_named(g: &Game, name: &str) -> i32 {
    let id = composter_data::items::id(name).unwrap();
    g.items.values().filter(|e| e.stack.item == id).map(|e| i32::from(e.stack.count)).sum()
}

#[test]
fn shearing_a_sheep_drops_its_wool_wears_the_shears_and_regrows_after_a_meal() {
    let (mut g, c, i) = setup();
    let sheep = spawn(&mut g, "minecraft:sheep", 21.5, 20.5);
    g.mobs.get_mut(&sheep).unwrap().baby_ticks = 0;
    step(&mut g);
    held_shears(&mut g, &c);
    let seen = spy(&mut g, &[]);
    g.interact_mob(i, sheep, Hand::Main, None);
    assert!(g.mobs[&sheep].is_sheared());
    assert_eq!(count(&seen, "player_shear_entity"), 1);
    step(&mut g);
    let wool = items_named(&g, "minecraft:white_wool");
    assert!((1..=3).contains(&wool), "1 to 3 wool, got {wool}");
    let held = usize::from(g.players[i].held);
    assert_eq!(player(&g, &c).inventory[held].as_ref().unwrap().damage, 1);
    // A second use changes nothing.
    g.interact_mob(i, sheep, Hand::Main, None);
    assert_eq!(player(&g, &c).inventory[held].as_ref().unwrap().damage, 1);
    // A sheared sheep drops no wool on death.
    assert!(g.sheep_wool_drop(sheep).is_none());
    // Eating grass grows it back.
    g.mobs.get_mut(&sheep).unwrap().beh.fauna.graze_since = g.ticks.max(1);
    run_ticks(&mut g, 40);
    assert!(!g.mobs[&sheep].is_sheared());
    assert_eq!(g.sheep_wool_drop(sheep), Some("minecraft:white_wool"));
}

fn run_ticks(g: &mut Game, n: usize) {
    for _ in 0..n {
        step(g);
    }
}

#[test]
fn a_cancelled_shear_event_keeps_the_wool() {
    let (mut g, c, i) = setup();
    let sheep = spawn(&mut g, "minecraft:sheep", 21.5, 20.5);
    g.mobs.get_mut(&sheep).unwrap().baby_ticks = 0;
    step(&mut g);
    held_shears(&mut g, &c);
    let _seen = spy(&mut g, &["player_shear_entity"]);
    g.interact_mob(i, sheep, Hand::Main, None);
    assert!(!g.mobs[&sheep].is_sheared());
    let held = usize::from(g.players[i].held);
    assert_eq!(player(&g, &c).inventory[held].as_ref().unwrap().damage, 0);
}

#[test]
fn a_mooshroom_becomes_a_cow_and_a_snow_golem_loses_its_pumpkin() {
    let (mut g, c, i) = setup();
    let cow = spawn(&mut g, "minecraft:mooshroom", 21.5, 20.5);
    let golem = spawn(&mut g, "minecraft:snow_golem", 19.5, 20.5);
    g.mobs.get_mut(&cow).unwrap().baby_ticks = 0;
    step(&mut g);
    held_shears(&mut g, &c);
    g.interact_mob(i, cow, Hand::Main, None);
    assert!(!g.mobs.contains_key(&cow), "the mooshroom is replaced");
    assert!(g.mobs.values().any(|m| m.name == "minecraft:cow"));
    step(&mut g);
    let mushrooms = items_named(&g, "minecraft:red_mushroom") + items_named(&g, "minecraft:brown_mushroom");
    assert_eq!(mushrooms, 5);
    g.interact_mob(i, golem, Hand::Main, None);
    assert!(!g.mobs[&golem].has_pumpkin());
    step(&mut g);
    assert_eq!(items_named(&g, "minecraft:carved_pumpkin"), 1);
}

#[test]
fn a_dispenser_shears_the_animal_in_front_of_it() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "watcher", 2);
    let sheep = spawn(&mut g, "minecraft:sheep", 21.5, 20.5);
    g.mobs.get_mut(&sheep).unwrap().baby_ticks = 0;
    let seen = spy(&mut g, &[]);
    let mut stack = some_stack("minecraft:shears", 1).unwrap();
    let ok = g.dispenser_shear(BlockPos::new(20, -60, 20), Face::East, &mut stack);
    assert!(ok);
    assert_eq!(stack.damage, 1);
    assert!(g.mobs[&sheep].is_sheared());
    assert_eq!(count(&seen, "block_shear_entity"), 1);
}

#[test]
fn berries_are_harvested_by_hand_and_the_event_may_cancel() {
    let (mut g, c, i) = setup();
    let pos = BlockPos::new(20, -60, 21);
    let ripe = composter_data::blocks::state_from_properties("minecraft:sweet_berry_bush", &[("age", "3")]).unwrap();
    g.set_block(pos, ripe);
    let seen = spy(&mut g, &[]);
    g.use_item_on(i, Hand::Main, pos, Face::Up, [0.5, 0.5, 0.5]);
    let young = composter_data::blocks::state_from_properties("minecraft:sweet_berry_bush", &[("age", "1")]).unwrap();
    assert_eq!(g.block_at(pos), Some(young));
    assert_eq!(count(&seen, "player_harvest_block"), 1);
    step(&mut g);
    let berries = items_named(&g, "minecraft:sweet_berries");
    assert!((2..=3).contains(&berries), "age 3 yields 2 to 3, got {berries}");
    // Cancelled: nothing changes.
    g.set_block(pos, ripe);
    let _ = c;
    g.set_extension(None);
    let _seen = spy(&mut g, &["player_harvest_block"]);
    g.use_item_on(i, Hand::Main, pos, Face::Up, [0.5, 0.5, 0.5]);
    assert_eq!(g.block_at(pos), Some(ripe));
}

#[test]
fn a_hostile_mob_reports_its_target_and_a_cancel_keeps_it_calm() {
    let (mut g, _c, i) = setup();
    g.players[i].position = Position { x: 21.5, y: -60.0, z: 20.5 };
    let zombie = spawn(&mut g, "minecraft:zombie", 20.5, 20.5);
    let seen = spy(&mut g, &[]);
    // `NearestAttackableTargetGoal` looks 1 in 5 goal ticks (every other tick).
    run_ticks(&mut g, 40);
    assert_eq!(g.mob_target(zombie), Some(g.players[i].profile.uuid));
    let event = seen.lock().unwrap().iter().find(|e| e.0 == "entity_target").cloned().unwrap();
    assert_eq!(event.1[1], "closest_player");
    assert_eq!(count(&seen, "entity_target"), 1, "only the change is reported");

    let (mut g, _c, i) = setup();
    g.players[i].position = Position { x: 21.5, y: -60.0, z: 20.5 };
    let zombie = spawn(&mut g, "minecraft:zombie", 20.5, 20.5);
    let _seen = spy(&mut g, &["entity_target"]);
    run_ticks(&mut g, 40);
    assert_eq!(g.mob_target(zombie), None);
}

#[test]
fn an_item_in_a_nether_portal_fires_the_entity_portal_events() {
    let (mut g, _c, _i) = setup();
    let obsidian = composter_data::blocks::default_state("minecraft:obsidian").unwrap();
    let portal = super::super::portals::portal_state(true);
    for x in 0..4 {
        for y in 0..5 {
            let edge = x == 0 || x == 3 || y == 0 || y == 4;
            g.set_block(BlockPos::new(30 + x, -60 + y, 30), if edge { obsidian } else { portal });
        }
    }
    let seen = spy(&mut g, &[]);
    let id = g
        .spawn_item_raw(
            Position { x: 31.5, y: -59.0, z: 30.5 },
            ItemStack::new(composter_data::items::id("minecraft:stone").unwrap(), 1),
            Velocity::default(),
            0,
        )
        .unwrap();
    let _ = id;
    run_ticks(&mut g, 2);
    assert_eq!(count(&seen, "entity_portal_enter"), 1);
    assert_eq!(count(&seen, "entity_portal"), 1);
    assert_eq!(count(&seen, "entity_portal_exit"), 1);
}

#[test]
fn swimming_is_sprinting_in_water_and_fires_the_toggle_and_pose_events() {
    let (mut g, _c, i) = setup();
    let water = composter_data::blocks::default_state("minecraft:water").unwrap();
    for y in -61..=-58 {
        g.set_block(BlockPos::new(20, y, 20), water);
    }
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 20.5 };
    g.players[i].sprinting = true;
    let seen = spy(&mut g, &[]);
    g.tick_swimming();
    assert!(g.players[i].swimming);
    assert_eq!(count(&seen, "toggle_swim"), 1);
    assert_eq!(count(&seen, "pose_change"), 1);
    g.players[i].sprinting = false;
    g.tick_swimming();
    assert!(!g.players[i].swimming);
    assert_eq!(count(&seen, "pose_change"), 2);
}

#[test]
fn shearing_sends_an_entity_bound_sound_in_the_players_category() {
    let (mut g, mut c, i) = setup();
    let sheep = spawn(&mut g, "minecraft:sheep", 21.5, 20.5);
    g.mobs.get_mut(&sheep).unwrap().baby_ticks = 0;
    step(&mut g);
    held_shears(&mut g, &c);
    c.drain();
    g.interact_mob(i, sheep, Hand::Main, None);
    let heard = c.drain();
    assert!(
        heard.iter().any(|u| matches!(u, ViewUpdate::SoundEntity {
            sound, source: 7, entity_id, volume, pitch, ..
        } if sound == "entity.sheep.shear" && *entity_id == sheep && *volume == 1.0 && *pitch == 1.0)),
        "{heard:?}"
    );
    assert!(!heard.iter().any(|u| matches!(u, ViewUpdate::Sound { .. })));
}

#[test]
fn a_placed_pale_moss_carpet_may_grow_a_topper_above_it() {
    let (mut g, _c, _i) = setup();
    let floor = BlockPos::new(20, -60, 20);
    let stone = composter_data::blocks::default_state("minecraft:stone").unwrap();
    for at in [BlockPos::new(21, -60, 20), BlockPos::new(21, -59, 20)] {
        g.put_block(at, stone);
    }
    let base = composter_data::blocks::state_from_properties(
        "minecraft:pale_moss_carpet",
        &[("bottom", "true"), ("east", "low")],
    )
    .unwrap();
    g.put_block(floor, base);
    // Over many tries the coin flip keeps the east side at least once and drops it at least once.
    let (mut grown, mut empty) = (0, 0);
    for _ in 0..40 {
        g.put_block(Face::Up.offset(floor), BlockState::AIR);
        g.moss_carpet_placed(floor);
        match g.block_at(Face::Up.offset(floor)) {
            Some(s) if composter_data::blocks::name(s) == Some("minecraft:pale_moss_carpet") => grown += 1,
            _ => empty += 1,
        }
    }
    assert!(grown > 0 && empty > 0, "grown {grown}, empty {empty}");
}

#[test]
fn swimming_can_rise_in_an_unobstructed_water_column() {
    let (mut g, _c, i) = setup();
    let water = composter_data::blocks::default_state("minecraft:water").unwrap();
    for y in -60..=-56 {
        g.set_block(BlockPos::new(20, y, 20), water);
    }
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 20.5 };
    g.players[i].move_origin = g.players[i].position;
    g.players[i].sprinting = true;
    g.tick_swimming();
    assert!(g.players[i].swimming);
    let rise = Position { x: 20.5, y: -59.6, z: 20.5 };
    g.handle_move(i, Some(rise), None, false);
    assert_eq!(g.players[i].position, rise, "open water cannot reject a short upward move");
}

#[test]
fn swimming_uses_the_short_collision_box_in_a_submerged_passage() {
    let (mut g, _c, i) = setup();
    let water = composter_data::blocks::default_state("minecraft:water").unwrap();
    g.set_block(BlockPos::new(20, -60, 20), water);
    g.set_block(BlockPos::new(20, -59, 20), water);
    g.set_block(BlockPos::new(21, -60, 20), water);
    let stone = composter_data::blocks::default_state("minecraft:stone").unwrap();
    g.set_block(BlockPos::new(21, -59, 20), stone);
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 20.5 };
    let into_passage = [1.0, 0.0, 0.0];
    assert!(g.collision_rejects_walk(i, into_passage), "standing player must hit the ceiling");
    g.players[i].sprinting = true;
    g.tick_swimming();
    assert!(g.players[i].swimming, "starts swimming in the deep part");
    assert!(!g.collision_rejects_walk(i, into_passage), "swimmer fits through a single block");
}

#[test]
fn swim_entry_needs_eyes_and_feet_but_surfacing_alone_does_not_stop_it() {
    let (mut g, _c, i) = setup();
    let water = composter_data::blocks::default_state("minecraft:water").unwrap();
    let air = composter_data::blocks::default_state("minecraft:air").unwrap();
    let feet = BlockPos::new(20, -60, 20);
    let eyes = BlockPos::new(20, -59, 20);
    g.players[i].sprinting = true;
    g.set_block(feet, water);
    g.tick_swimming();
    assert!(!g.players[i].swimming, "running in shallow water");
    g.set_block(feet, air);
    g.set_block(eyes, water);
    g.tick_swimming();
    assert!(!g.players[i].swimming, "feet not in water");
    g.set_block(feet, water);
    g.tick_swimming();
    assert!(g.players[i].swimming);
    g.set_block(eyes, air);
    g.tick_swimming();
    assert!(g.players[i].swimming, "surface swim");
    g.set_block(feet, air);
    g.tick_swimming();
    assert!(!g.players[i].swimming);
    let seen = spy(&mut g, &["toggle_swim"]);
    g.set_block(feet, water);
    g.set_block(eyes, water);
    g.tick_swimming();
    assert!(!g.players[i].swimming);
    assert_eq!(count(&seen, "toggle_swim"), 1);
    assert_eq!(count(&seen, "pose_change"), 0);
}

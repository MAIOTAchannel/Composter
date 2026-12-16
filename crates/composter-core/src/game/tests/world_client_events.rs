//! World and client-report occurrences: `time_skip`, `entities_load`/`entities_unload`, `loot_generate`,
//! `game_event`, `main_hand_change`, `player_input`, the plugin channel registration, the recipe book
//! reports, `player_velocity`, `exp_cooldown` and the vehicle occurrences.

use std::sync::{Arc, Mutex};

use composter_data::blocks;

use super::beds_respawn::{click, night, place_bed, sleeping, stand, survivor};
use super::loot_functions::{contents, loot_chest};
use super::*;
use crate::extension::{CoreApi, Event, Extension};
use crate::game::sculk::events::{GameEvent, Source};

/// What a scripted extension saw: `(kind, strs, nums)` of each occurrence.
pub(super) type Seen = Arc<Mutex<Vec<(&'static str, Vec<String>, Vec<f64>)>>>;

pub(super) type Decide = Box<dyn Fn(&'static str, &mut Vec<f64>, &mut Vec<Option<ItemStack>>) -> bool + Send>;

/// A game whose extension records the occurrences of `kinds` and lets `decide` change or cancel them.
pub(super) fn watching(kinds: &'static [&'static str], decide: Decide) -> (Game, Seen) {
    let seen: Seen = Arc::default();
    let sink = Arc::clone(&seen);
    let (g, _log) = scripted(move |_, event| {
        if let Event::Occurrence {
            kind,
            strs,
            nums,
            stacks,
            cancelled,
        } = event
            && kinds.contains(kind)
        {
            sink.lock().unwrap().push((*kind, strs.clone(), nums.clone()));
            if decide(kind, nums, stacks) {
                *cancelled = true;
            }
        }
    });
    (g, seen)
}

pub(super) fn pass(_: &'static str, _: &mut Vec<f64>, _: &mut Vec<Option<ItemStack>>) -> bool {
    false
}

pub(super) fn of_kind(seen: &Seen, kind: &str) -> Vec<(Vec<String>, Vec<f64>)> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(k, _, _)| *k == kind)
        .map(|(_, strs, nums)| (strs.clone(), nums.clone()))
        .collect()
}

/// An extension that wants none of the hot events.
struct Uninterested(Seen);

impl Extension for Uninterested {
    fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
        if let Event::Occurrence { kind, strs, nums, .. } = event {
            self.0.lock().unwrap().push((*kind, strs.clone(), nums.clone()));
        }
    }

    fn interest(&self) -> u32 {
        0
    }
}

pub(super) fn uninterested() -> (Game, Seen) {
    let seen: Seen = Arc::default();
    let mut g = game(4, 4);
    g.set_extension(Some(Box::new(Uninterested(Arc::clone(&seen)))));
    g.start_extension();
    (g, seen)
}

#[test]
fn the_time_command_announces_the_skip_and_obeys_the_extension() {
    let (mut g, seen) = watching(
        &["time_skip"],
        Box::new(|_, nums, _| {
            // A skip of exactly 100 ticks is shortened.
            if nums[1] == 100.0 {
                nums[1] = 40.0;
            }
            nums[1] == 5000.0 - 0.0 && false
        }),
    );
    g.world.time_of_day = 1000;
    g.console_command("time add 100");
    assert_eq!(g.world.time_of_day, 1040, "the extension shortened the skip");
    let skips = of_kind(&seen, "time_skip");
    assert_eq!(skips[0].1, vec![0.0, 100.0], "COMMAND, 100 ticks");

    // `time set` skips by the difference to the target; a cancelled skip keeps the time.
    let (mut g, seen) = watching(&["time_skip"], Box::new(|_, _, _| true));
    g.world.time_of_day = 1000;
    g.console_command("time set 5000");
    assert_eq!(g.world.time_of_day, 1000, "cancelled");
    assert_eq!(of_kind(&seen, "time_skip")[0].1, vec![0.0, 4000.0]);
    g.console_command("time set 100");
    assert_eq!(of_kind(&seen, "time_skip")[1].1, vec![0.0, -900.0], "a set may go back");
}

#[test]
fn without_a_listener_the_time_command_is_unchanged() {
    let mut g = game(4, 4);
    g.world.time_of_day = 10;
    g.console_command("time add 90");
    assert_eq!(g.world.time_of_day, 100);
}

#[test]
fn sleeping_through_the_night_announces_a_night_skip() {
    let (mut g, seen) = watching(&["time_skip"], Box::new(pass));
    let a = survivor(&mut g, "alice");
    night(&mut g);
    let head = place_bed(&mut g, 4, 3);
    player_mut(&mut g, &a).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &a, head);
    for _ in 0..150 {
        step(&mut g);
    }
    assert!(!sleeping(&g, &a), "morning came");
    assert!(g.world.time_of_day >= 24_000);
    let skips = of_kind(&seen, "time_skip");
    assert_eq!(skips.len(), 1);
    // NIGHT_SKIP: from the tick the last sleeper was deep asleep to the next morning.
    assert_eq!(skips[0].1[0], 2.0);
    assert!(skips[0].1[1] > 0.0 && skips[0].1[1] <= 6000.0);
}

#[test]
fn a_cancelled_night_skip_keeps_the_night_but_wakes_the_sleepers() {
    let (mut g, _seen) = watching(&["time_skip"], Box::new(|_, _, _| true));
    let a = survivor(&mut g, "alice");
    night(&mut g);
    let head = place_bed(&mut g, 4, 3);
    player_mut(&mut g, &a).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &a, head);
    for _ in 0..150 {
        step(&mut g);
    }
    assert!(!sleeping(&g, &a), "the sleeper woke up");
    assert!(g.world.time_of_day < 24_000, "but the night stayed: {}", g.world.time_of_day);
}

#[test]
fn a_chunk_announces_its_entities_when_they_go_and_come_back() {
    // A game whose chunks are kept between the unload and the next visit.
    let seen: Seen = Arc::default();
    let sink = Arc::clone(&seen);
    let (script, _log) = script(move |_, event| {
        if let Event::Occurrence { kind, strs, nums, .. } = event
            && kind.starts_with("entities_")
        {
            sink.lock().unwrap().push((*kind, strs.clone(), nums.clone()));
        }
    });
    let mut g = game_with(
        config(2, 2),
        Arc::new(FlatGenerator),
        Box::new(MemStorage::default()),
        Box::new(NullStateStorage),
    );
    g.set_extension(Some(Box::new(script)));
    g.start_extension();
    let a = loaded(&mut g, "alice", 2);
    let item = g
        .spawn_item_raw(
            Position { x: 8.5, y: -60.0, z: 8.5 },
            stack("minecraft:stick", 3),
            Velocity::default(),
            7,
        )
        .unwrap();
    let cow = g
        .spawn_mob(composter_data::entities::id("minecraft:cow").unwrap(), Position { x: 8.5, y: -60.0, z: 8.5 })
        .unwrap();
    step(&mut g);
    a.send(ClientAction::Disconnected);
    for _ in 0..40 {
        step(&mut g);
        if g.chunks.len() == 0 {
            break;
        }
    }
    let unloads = of_kind(&seen, "entities_unload");
    let unloaded = unloads.iter().find(|(_, n)| n[1] == 0.0 && n[2] == 0.0).expect("chunk (0, 0)");
    assert_eq!(unloaded.1[0], 0.0, "the overworld");
    let mut ids: Vec<i32> = unloaded.1[3..].iter().map(|v| *v as i32).collect();
    ids.sort_unstable();
    let mut expected = vec![item, cow];
    expected.sort_unstable();
    assert_eq!(ids, expected, "both entities were still live when the extension was told");

    let mut b = join(&mut g, "bob", 2);
    b.send(ClientAction::Loaded);
    settle(&mut g);
    let loads = of_kind(&seen, "entities_load");
    let loaded_here = loads.iter().find(|(_, n)| n[1] == 0.0 && n[2] == 0.0).expect("chunk (0, 0)");
    assert_eq!(loaded_here.1.len(), 3 + 2, "the item and the cow are live again");
    for id in &loaded_here.1[3..] {
        assert!(g.items.contains_key(&(*id as i32)) || g.mobs.contains_key(&(*id as i32)));
    }
    let _ = b.drain();
}

#[test]
fn a_loot_chest_announces_its_roll_and_takes_the_extensions_list() {
    let (mut g, seen) = watching(
        &["loot_generate"],
        Box::new(|_, _, stacks| {
            // Whatever was rolled becomes seven diamonds.
            *stacks = vec![Some(stack("minecraft:diamond", 7))];
            false
        }),
    );
    let _a = loaded(&mut g, "alice", 2);
    let pos = BlockPos::new(1, 10, 0);
    loot_chest(&mut g, pos, "minecraft:chests/simple_dungeon", 123);
    g.unpack_loot_chest(pos, Some(0));
    let rolls = of_kind(&seen, "loot_generate");
    assert_eq!(rolls.len(), 1);
    assert_eq!(rolls[0].0[0], "minecraft:chests/simple_dungeon");
    assert!(!rolls[0].0[1].is_empty(), "the opener is named");
    assert_eq!(rolls[0].1, vec![0.0, 1.0, 10.0, 0.0]);
    let filled: Vec<ItemStack> = contents(&g, pos).into_iter().flatten().collect();
    assert_eq!(filled, vec![stack("minecraft:diamond", 7)]);

    // A cancelled roll leaves the chest empty (and the table is spent).
    let (mut g, _seen) = watching(&["loot_generate"], Box::new(|_, _, _| true));
    let _a = loaded(&mut g, "alice", 2);
    loot_chest(&mut g, pos, "minecraft:chests/simple_dungeon", 123);
    g.unpack_loot_chest(pos, Some(0));
    assert!(contents(&g, pos).iter().all(Option::is_none));
}

#[test]
fn loot_can_be_added_to_a_roll_that_found_nothing() {
    let (mut g, _seen) = watching(
        &["loot_generate"],
        Box::new(|_, _, stacks| {
            stacks.clear();
            stacks.push(Some(stack("minecraft:emerald", 2)));
            stacks.push(Some(stack("minecraft:gold_ingot", 1)));
            false
        }),
    );
    let _a = loaded(&mut g, "alice", 2);
    let pos = BlockPos::new(1, 10, 0);
    loot_chest(&mut g, pos, "minecraft:chests/simple_dungeon", 5);
    g.unpack_loot_chest(pos, None);
    let filled: Vec<ItemStack> = contents(&g, pos).into_iter().flatten().collect();
    assert_eq!(filled.len(), 2);
}

#[test]
fn game_events_reach_the_extension_which_may_cancel_them_or_shrink_the_radius() {
    let (mut g, seen) = watching(
        &["game_event"],
        Box::new(|_, nums, _| {
            nums[4] = 3.0;
            false
        }),
    );
    g.game_event(GameEvent::BlockPlace, [4.5, -59.0, 2.5], Source::none());
    let events = of_kind(&seen, "game_event");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, vec!["block_place".to_owned(), String::new()]);
    assert_eq!(events[0].1, vec![0.0, 4.5, -59.0, 2.5, 16.0], "the default radius is announced");
    assert_eq!(GameEvent::Resonate(4).key(), "resonate_4");

    // A sculk sensor in range hears an event unless the extension cancels it.
    let heard = |cancel: bool| {
        let (mut g, _) = watching(&["game_event"], Box::new(move |_, _, _| cancel));
        let c = loaded(&mut g, "alice", 4);
        let i = index_of(&g, &c);
        g.players[i].position = Position { x: 40.5, y: -60.0, z: 40.5 };
        let sensor = BlockPos::new(4, -60, 4);
        g.set_block(sensor, blocks::default_state("minecraft:sculk_sensor").unwrap());
        g.game_event(GameEvent::BlockPlace, [4.5, -59.5, 10.5], Source::none());
        for _ in 0..10 {
            step(&mut g);
        }
        g.block_at(sensor)
            .is_some_and(|s| blocks::properties(s).any(|p| p.0 == "sculk_sensor_phase" && p.1 != "inactive"))
    };
    assert!(heard(false), "the sensor reacted");
    assert!(!heard(true), "a cancelled game event reaches nobody");
}

#[test]
fn hot_game_events_are_not_built_while_nobody_listens() {
    let (mut g, seen) = uninterested();
    g.game_event(GameEvent::BlockPlace, [4.5, -59.0, 2.5], Source::none());
    assert!(of_kind(&seen, "game_event").is_empty());
}

#[test]
fn the_main_hand_is_a_change_only_after_the_join_state() {
    let (mut g, seen) = watching(&["main_hand_change"], Box::new(pass));
    let a = loaded(&mut g, "alice", 2);
    a.send(ClientAction::InitialMainHand { left: true });
    a.send(ClientAction::MainHand { left: true });
    step(&mut g);
    a.send(ClientAction::MainHand { left: false });
    a.send(ClientAction::MainHand { left: false });
    step(&mut g);
    let seen = of_kind(&seen, "main_hand_change");
    assert_eq!(seen.len(), 2, "the join state and one change: {seen:?}");
    assert_eq!(seen[0].1, vec![1.0, 1.0], "the left hand as the join state");
    assert_eq!(seen[1].1, vec![0.0], "back to the right hand");
}

#[test]
fn client_reports_become_occurrences() {
    let (mut g, seen) = watching(
        &[
            "player_input",
            "register_channel",
            "unregister_channel",
            "recipe_book_click",
            "recipe_book_settings",
        ],
        Box::new(pass),
    );
    let a = loaded(&mut g, "alice", 2);
    a.send(ClientAction::PlayerInput(0b0100_0011));
    a.send(ClientAction::PluginMessage {
        channel: "minecraft:register".into(),
        data: b"mcs:one\0mcs:two".to_vec(),
    });
    a.send(ClientAction::PluginMessage {
        channel: "minecraft:register".into(),
        data: b"mcs:one".to_vec(),
    });
    a.send(ClientAction::PluginMessage {
        channel: "minecraft:unregister".into(),
        data: b"mcs:one\0mcs:unknown".to_vec(),
    });
    a.send(ClientAction::RecipeBookClick {
        recipe: "minecraft:oak_planks".into(),
        shift: true,
    });
    a.send(ClientAction::RecipeBookSettings {
        book: 2,
        open: true,
        filtering: false,
    });
    step(&mut g);
    assert_eq!(of_kind(&seen, "player_input")[0].1, vec![67.0]);
    let registered: Vec<String> = of_kind(&seen, "register_channel").iter().map(|(s, _)| s[1].clone()).collect();
    assert_eq!(registered, ["mcs:one", "mcs:two"], "a channel announced twice is registered once");
    let unregistered: Vec<String> = of_kind(&seen, "unregister_channel").iter().map(|(s, _)| s[1].clone()).collect();
    assert_eq!(unregistered, ["mcs:one"], "only a registered channel can be unregistered");
    let click = &of_kind(&seen, "recipe_book_click")[0];
    assert_eq!((click.0[1].as_str(), click.1.clone()), ("minecraft:oak_planks", vec![1.0]));
    assert_eq!(of_kind(&seen, "recipe_book_settings")[0].1, vec![2.0, 1.0, 0.0]);
}

fn velocities(updates: &[ViewUpdate]) -> Vec<Velocity> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Velocity(v) => Some(*v),
            _ => None,
        })
        .collect()
}

#[test]
fn a_velocity_sent_to_a_player_is_announced_changed_or_dropped() {
    let (mut g, seen) = watching(
        &["player_velocity"],
        Box::new(|_, nums, _| {
            // Upward pushes are doubled, sideways ones refused.
            if nums[0] != 0.0 {
                return true;
            }
            nums[1] *= 2.0;
            false
        }),
    );
    let mut a = loaded(&mut g, "alice", 2);
    a.drain();
    // The extension asks for the hold from the tick after it registered; the game starts with everything.
    assert!(CoreApi::set_velocity(&mut g, a.uuid, Velocity { x: 0.0, y: 0.5, z: 0.0 }));
    assert!(velocities(&a.drain()).is_empty(), "nothing is sent before the tick ends");
    step(&mut g);
    assert_eq!(velocities(&a.drain()), vec![Velocity { x: 0.0, y: 1.0, z: 0.0 }]);
    assert!(CoreApi::set_velocity(&mut g, a.uuid, Velocity { x: 0.8, y: 0.0, z: 0.0 }));
    step(&mut g);
    assert!(velocities(&a.drain()).is_empty(), "cancelled: the client is not told");
    let events = of_kind(&seen, "player_velocity");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].1, vec![0.0, 0.5, 0.0]);
}

#[test]
fn without_interest_a_velocity_goes_out_at_once() {
    let (mut g, seen) = uninterested();
    let mut a = loaded(&mut g, "alice", 2);
    a.drain();
    assert!(CoreApi::set_velocity(&mut g, a.uuid, Velocity { x: 0.0, y: 0.5, z: 0.0 }));
    assert_eq!(velocities(&a.drain()), vec![Velocity { x: 0.0, y: 0.5, z: 0.0 }]);
    step(&mut g);
    assert!(of_kind(&seen, "player_velocity").is_empty());
}

#[test]
fn collecting_an_orb_announces_the_cooldown_which_the_extension_may_change() {
    let (mut g, seen) = watching(
        &["exp_cooldown"],
        Box::new(|_, nums, _| {
            nums[0] = 9.0;
            false
        }),
    );
    let a = loaded(&mut g, "alice", 2);
    let at = player(&g, &a).position;
    g.spawn_orb(at, [0.0; 3], 1);
    step(&mut g);
    step(&mut g);
    let cooldowns = of_kind(&seen, "exp_cooldown");
    assert_eq!(cooldowns.len(), 1);
    assert_eq!(cooldowns[0].1, vec![2.0], "PICKUP_ORB announces the vanilla 2 ticks");
    assert!(player(&g, &a).take_xp_delay >= 7, "the extension's 9 ticks are counting down");
}

#[test]
fn a_vehicle_update_is_built_only_while_somebody_listens() {
    let (mut g, seen) = watching(&["vehicle_update"], Box::new(pass));
    let _c = loaded(&mut g, "rider", 2);
    let id = g
        .spawn_vehicle("minecraft:oak_boat", Position { x: 3.5, y: -60.0, z: 3.5 }, 0.0)
        .unwrap();
    step(&mut g);
    step(&mut g);
    let updates = of_kind(&seen, "vehicle_update");
    assert_eq!(updates.len(), 2, "one per tick");
    assert_eq!(updates[0].1, vec![0.0, f64::from(id)]);

    let (mut g, seen) = uninterested();
    let _c = loaded(&mut g, "rider", 2);
    g.spawn_vehicle("minecraft:oak_boat", Position { x: 3.5, y: -60.0, z: 3.5 }, 0.0)
        .unwrap();
    step(&mut g);
    assert!(of_kind(&seen, "vehicle_update").is_empty());
}

#[test]
fn a_boat_bumping_a_mob_asks_the_extension_before_it_picks_the_mob_up() {
    let refuse_pickup = Arc::new(Mutex::new(true));
    let flag = Arc::clone(&refuse_pickup);
    let (mut g, seen) = watching(
        &["vehicle_entity_collision"],
        Box::new(move |_, nums, _| {
            // Out: pickup cancelled.
            nums[3] = if *flag.lock().unwrap() { 1.0 } else { 0.0 };
            false
        }),
    );
    let _c = loaded(&mut g, "rider", 2);
    let boat = g
        .spawn_vehicle("minecraft:oak_boat", Position { x: 3.5, y: -60.0, z: 3.5 }, 0.0)
        .unwrap();
    let pig = g
        .spawn_mob(composter_data::entities::id("minecraft:pig").unwrap(), Position { x: 3.5, y: -60.0, z: 3.5 })
        .unwrap();
    for _ in 0..3 {
        step(&mut g);
    }
    assert!(g.rides.vehicle(pig).is_none(), "pickup cancelled: the pig stays ashore");
    assert_eq!(of_kind(&seen, "vehicle_entity_collision")[0].1[1..3], [f64::from(boat), f64::from(pig)]);
    *refuse_pickup.lock().unwrap() = false;
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(g.rides.vehicle(pig), Some(boat), "allowed again, the pig climbs aboard");
}

#[test]
fn a_collision_cancelled_by_the_extension_keeps_the_mob_out_of_the_boat() {
    let (mut g, _seen) = watching(&["vehicle_entity_collision"], Box::new(|_, _, _| true));
    let _c = loaded(&mut g, "rider", 2);
    g.spawn_vehicle("minecraft:oak_boat", Position { x: 3.5, y: -60.0, z: 3.5 }, 0.0)
        .unwrap();
    let pig = g
        .spawn_mob(composter_data::entities::id("minecraft:pig").unwrap(), Position { x: 3.5, y: -60.0, z: 3.5 })
        .unwrap();
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(g.rides.vehicle(pig).is_none());
}

#[test]
fn a_cart_off_its_rails_that_hits_a_wall_reports_the_block() {
    let (mut g, seen) = watching(&["vehicle_block_collision"], Box::new(pass));
    let _c = loaded(&mut g, "rider", 2);
    // A stone wall at x = 8 (two blocks high: the cart's box is checked at two heights).
    for y in -60..=-59 {
        g.set_block(BlockPos::new(8, y, 3), blocks::default_state("minecraft:stone").unwrap());
    }
    let id = g
        .spawn_vehicle("minecraft:minecart", Position { x: 6.5, y: -60.0, z: 3.5 }, 0.0)
        .unwrap();
    for _ in 0..3 {
        step(&mut g);
    }
    // A cart off its rails has no floor in this core: it is held at the height of the floor's top.
    for _ in 0..10 {
        match &mut g.vehicles.get_mut(&id).unwrap().body {
            crate::game::vehicles::Body::Cart(cart) => {
                cart.pos[1] = -60.0;
                cart.vel = [0.35, 0.0, 0.0];
            }
            _ => unreachable!(),
        }
        step(&mut g);
    }
    let hits = of_kind(&seen, "vehicle_block_collision");
    assert!(!hits.is_empty(), "the cart ran into the wall");
    assert_eq!(hits[0].1[..2], [0.0, f64::from(id)]);
    assert_eq!(hits[0].1[2], 8.0, "the block is the wall's");
}

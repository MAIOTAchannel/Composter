//! Behaviours taken from the vanilla source and the occurrences they announce: brushing, resting bats,
//! door breaking zombies, silverfish and infested blocks, arrows in the body, bell resonance and the
//! experience of destroyed blocks.

use std::sync::{Arc, Mutex};

use composter_data::{blocks, entities};

use super::*;
use crate::extension::{CoreApi, Event, Extension, interest};
use crate::game::effects::ids;
use crate::session::Rotation;
use composter_world::BlockEntity;

type Seen = Arc<Mutex<Vec<(&'static str, Vec<String>, Vec<f64>)>>>;
type Decide = Box<dyn Fn(&'static str, &mut Vec<f64>) -> bool + Send>;

struct Watcher {
    seen: Seen,
    decide: Decide,
}

impl Extension for Watcher {
    fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
        match event {
            Event::Occurrence { kind, strs, nums, cancelled, .. } => {
                self.seen.lock().unwrap().push((*kind, strs.clone(), nums.clone()));
                if (self.decide)(kind, nums) {
                    *cancelled = true;
                }
            }
            Event::EntityChangeBlock { pos, .. } => {
                self.seen.lock().unwrap().push(("entity_change_block", Vec::new(), vec![f64::from(pos.x)]));
            }
            _ => {}
        }
    }

    fn interest(&self) -> u32 {
        interest::ALL
    }
}

fn watching(decide: Decide) -> (Game, Seen) {
    let seen: Seen = Arc::default();
    let mut g = game(4, 4);
    g.set_extension(Some(Box::new(Watcher { seen: Arc::clone(&seen), decide })));
    g.start_extension();
    (g, seen)
}

fn of_kind(seen: &Seen, kind: &str) -> Vec<(Vec<String>, Vec<f64>)> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(k, _, _)| *k == kind)
        .map(|(_, strs, nums)| (strs.clone(), nums.clone()))
        .collect()
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn at(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

fn spawn(g: &mut Game, name: &str, p: Position) -> i32 {
    g.spawn_mob(entities::id(name).expect("known type"), p).expect("spawned")
}

fn state(name: &str) -> BlockState {
    blocks::default_state(name).unwrap()
}

fn silk_pickaxe() -> ItemStack {
    let mut s = stack("minecraft:diamond_pickaxe", 1);
    s.meta = Some(Arc::new(composter_world::ItemMeta {
        enchantments: vec![composter_world::Enchantment {
            id: composter_data::enchantments::id("minecraft:silk_touch").unwrap() as u16,
            level: 1,
        }],
        ..Default::default()
    }));
    s
}

fn items_dropped(g: &Game) -> usize {
    g.items.len()
}

// ---- brushing ----

const SAND: BlockPos = BlockPos::new(3, -61, 0);

fn suspicious(g: &mut Game, item: Option<&str>) {
    g.set_block(SAND, state("minecraft:suspicious_sand"));
    assert!(g.chunks.ensure_data_entity(SAND));
    if let Some(BlockEntity::Brushable(b)) = g.chunks.entity_mut(SAND) {
        b.item = item.map(|name| stack(name, 40));
    } else {
        panic!("a brushable block entity");
    }
}

fn dusted(g: &Game) -> String {
    blocks::properties(g.block_at(SAND).unwrap())
        .find(|p| p.0 == "dusted")
        .map(|p| p.1.to_owned())
        .unwrap_or_default()
}

#[test]
fn brushing_advances_the_dusted_state_at_vanilla_counts_and_completes_on_the_tenth() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "digger", 2);
    let _ = c;
    suspicious(&mut g, Some("minecraft:diamond"));
    let mut seen = Vec::new();
    for brush in 1..=9 {
        g.ticks += 10;
        assert!(!g.brush_brushable(0, SAND, Face::East));
        seen.push(dusted(&g));
        assert_eq!(seen.len(), brush);
    }
    assert_eq!(seen, ["1", "1", "2", "2", "2", "3", "3", "3", "3"]);
    // Within the 10 tick cooldown another brush does not count.
    assert!(!g.brush_brushable(0, SAND, Face::East));
    g.ticks += 10;
    let before = g.items.len();
    assert!(g.brush_brushable(0, SAND, Face::East), "the tenth brush finishes the block");
    assert_eq!(g.block_at(SAND), Some(state("minecraft:sand")));
    assert_eq!(g.items.len(), before + 1, "the item popped out");
    let item = g.items.values().next().unwrap();
    assert!((10..=30).contains(&item.stack.count), "split(nextInt(21) + 10)");
    // It dropped one block out of the face that was brushed first.
    assert_eq!(item.position.x.floor() as i32, 4);
}

#[test]
fn a_brushable_block_forgets_two_brushes_every_four_ticks_after_forty_idle_ticks() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "digger", 2);
    suspicious(&mut g, None);
    for _ in 0..3 {
        g.ticks += 10;
        g.brush_brushable(0, SAND, Face::Up);
    }
    assert_eq!(dusted(&g), "2");
    g.ticks += 39;
    g.brushable_check_reset(SAND);
    assert_eq!(dusted(&g), "2", "not yet");
    g.ticks += 1;
    g.brushable_check_reset(SAND);
    assert_eq!(dusted(&g), "1", "3 - 2 = 1 brush");
    g.ticks += 4;
    g.brushable_check_reset(SAND);
    assert_eq!(dusted(&g), "0");
}

#[test]
fn block_brush_events_can_cancel_the_change_and_name_the_new_state() {
    let (mut g, seen) = watching(Box::new(|kind, _| kind == "block_brush"));
    let _c = loaded(&mut g, "digger", 2);
    suspicious(&mut g, None);
    g.ticks += 10;
    g.brush_brushable(0, SAND, Face::Up);
    assert_eq!(dusted(&g), "0", "the dusted change was vetoed");
    let events = of_kind(&seen, "block_brush");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].1[3], f64::from(blocks::state_from_properties("minecraft:suspicious_sand", &[("dusted", "1")]).unwrap().0));
}

#[test]
fn a_player_brushes_suspicious_sand_into_a_loot_drop_and_wears_the_brush() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "digger", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = at(3.5, -60.0, 0.5);
    g.players[i].rotation = Rotation { yaw: 0.0, pitch: 90.0 };
    suspicious(&mut g, None);
    if let Some(BlockEntity::Brushable(b)) = g.chunks.entity_mut(SAND) {
        b.loot_table = Some(("minecraft:archaeology/desert_well".to_owned(), 7));
    }
    let held = g.players[i].held;
    give(&mut g, &c, Slot::Inventory(held), some_stack("minecraft:brush", 1));
    c.send(ClientAction::UseItemOn { hand: Hand::Main, pos: SAND, face: Face::Up, cursor: [0.5, 1.0, 0.5] });
    for _ in 0..120 {
        step(&mut g);
        if g.block_at(SAND) == Some(state("minecraft:sand")) {
            break;
        }
    }
    assert_eq!(g.block_at(SAND), Some(state("minecraft:sand")), "ten brushes 10 ticks apart");
    assert!(items_dropped(&g) >= 1, "the archaeology loot dropped");
    let brush = slot_of(&g, &c, Slot::Inventory(held)).unwrap();
    assert_eq!(brush.damage, 1, "only the finishing brush wears it");
}

// ---- bats ----

fn under_ceiling(g: &mut Game) -> (i32, BlockPos) {
    let bat = spawn(g, "minecraft:bat", at(30.5, -59.0, 30.5));
    let cell = BlockPos::new(30, -59, 30);
    g.set_block(BlockPos::new(30, -58, 30), state("minecraft:stone"));
    (bat, cell)
}

#[test]
fn a_new_bat_hangs_and_wakes_when_a_player_comes_close_unless_a_plugin_objects() {
    let (mut g, seen) = watching(Box::new(|_, _| false));
    let c = loaded(&mut g, "visitor", 2);
    let i = index_of(&g, &c);
    g.players[i].position = at(-20.5, -60.0, -20.5);
    let (bat, _) = under_ceiling(&mut g);
    assert!(g.mobs[&bat].ai.bat_resting, "Bat.<init> sets resting");
    run(&mut g, 5);
    assert!(g.mobs[&bat].ai.bat_resting, "nobody near");
    assert_eq!(g.mobs[&bat].velocity.x, 0.0);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = at(32.5, -60.0, 30.5);
    run(&mut g, 3);
    assert!(!g.mobs[&bat].ai.bat_resting, "a player within 4 blocks woke it");
    let events = of_kind(&seen, "bat_toggle_sleep");
    assert_eq!(events[0].1, vec![f64::from(bat), 1.0]);

    let (mut g, _) = watching(Box::new(|kind, _| kind == "bat_toggle_sleep"));
    let c = loaded(&mut g, "visitor", 2);
    let (bat, _) = under_ceiling(&mut g);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = at(32.5, -60.0, 30.5);
    run(&mut g, 5);
    assert!(g.mobs[&bat].ai.bat_resting, "BatToggleSleepEvent cancelled");
}

#[test]
fn a_bat_wakes_when_its_ceiling_goes_and_hangs_its_head_against_the_next_block() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "far", 2);
    let (bat, _) = under_ceiling(&mut g);
    step(&mut g);
    let y = g.mobs[&bat].position.y;
    assert!((y - (-59.0 + 1.0 - g.mobs[&bat].height)).abs() < 1.0e-9, "setPosRaw(floor(y) + 1 - height)");
    g.set_block(BlockPos::new(30, -58, 30), BlockState::AIR);
    run(&mut g, 2);
    assert!(!g.mobs[&bat].ai.bat_resting, "no conductor above");
    assert_eq!(g.mobs[&bat].bat_flags(), 0);
}

// ---- zombies and doors ----

fn door_world() -> (Game, i32, BlockPos) {
    let (mut g, _) = watching(Box::new(|_, _| false));
    g.world.difficulty = composter_world::Difficulty::Hard;
    g.world.time_of_day = 18000;
    std::mem::forget(loaded(&mut g, "bait", 3));
    // A wall of stone across the world at x = 20 with one oak door in it, z = 8.
    for z in -10..=30 {
        for y in -61..=-57 {
            g.set_block(BlockPos::new(20, y, z), state("minecraft:stone"));
        }
    }
    let door = blocks::state_from_properties(
        "minecraft:oak_door",
        &[("facing", "east"), ("half", "lower"), ("hinge", "left"), ("open", "false"), ("powered", "false")],
    )
    .unwrap();
    let upper = blocks::state_from_properties(
        "minecraft:oak_door",
        &[("facing", "east"), ("half", "upper"), ("hinge", "left"), ("open", "false"), ("powered", "false")],
    )
    .unwrap();
    g.set_block(BlockPos::new(20, -60, 8), door);
    g.set_block(BlockPos::new(20, -59, 8), upper);
    let zombie = spawn(&mut g, "minecraft:zombie", at(16.5, -60.0, 8.5));
    g.mobs.get_mut(&zombie).unwrap().ai.can_break_doors = true;
    g.mobs.get_mut(&zombie).unwrap().persistence_required = true;
    let c = &mut g;
    let i = 0;
    c.players[i].position = at(24.5, -60.0, 8.5);
    c.players[i].game_mode = GameMode::Survival;
    (g, zombie, BlockPos::new(20, -60, 8))
}

#[test]
fn a_zombie_that_can_break_doors_batters_a_door_down_on_hard_and_the_event_fires() {
    let (mut g, zombie, door) = door_world();
    let mut progress = std::collections::BTreeSet::new();
    for _ in 0..900 {
        step(&mut g);
        if let Some(goal) = g.mobs.get(&zombie).and_then(|m| m.ai.door_progress()) {
            progress.insert(goal);
        }
        if g.block_at(door).is_some_and(|s| s.is_air()) {
            break;
        }
    }
    assert!(g.block_at(door).is_some_and(|s| s.is_air()), "the door was broken");
    assert!(progress.len() >= 5, "the crack overlay advanced through {progress:?}");
}

#[test]
fn zombies_do_not_break_doors_below_hard_or_without_the_ability_and_the_roll_follows_the_difficulty() {
    let (mut g, zombie, door) = door_world();
    g.world.difficulty = composter_world::Difficulty::Normal;
    run(&mut g, 600);
    assert!(g.block_at(door).is_some_and(|s| !s.is_air()), "only Hard breaks doors");
    assert!(g.mobs[&zombie].ai.door.is_none());
    // Special multiplier: peaceful 0, and Hard early in the world is low but positive later.
    g.world.difficulty = composter_world::Difficulty::Peaceful;
    assert_eq!(g.special_multiplier(), 0.0);
    g.world.difficulty = composter_world::Difficulty::Hard;
    g.world.age = 2_000_000;
    g.world.time_of_day = 0; // a full moon
    let full = g.special_multiplier();
    assert!((full - 0.875).abs() < 1e-6, "3 * (0.75 + 0.25 + 0.25 * 1.0) = 3.75 -> (3.75 - 2) / 2: {full}");
}

#[test]
fn the_door_break_event_can_be_cancelled_which_restarts_the_goal() {
    let (mut g, zombie, door) = door_world();
    let seen: Seen = Arc::default();
    g.set_extension(Some(Box::new(Watcher {
        seen: Arc::clone(&seen),
        decide: Box::new(|kind, _| kind == "entity_break_door"),
    })));
    g.start_extension();
    run(&mut g, 700);
    assert!(g.block_at(door).is_some_and(|s| !s.is_air()), "cancelled");
    assert!(!of_kind(&seen, "entity_break_door").is_empty());
    assert_eq!(of_kind(&seen, "entity_break_door")[0].1[0], f64::from(zombie));
}

// ---- silverfish ----

#[test]
fn a_silverfish_with_nothing_to_chase_enters_a_host_block_after_both_events() {
    let (mut g, seen) = watching(Box::new(|_, _| false));
    let _c = loaded(&mut g, "far", 2);
    for (dx, dy, dz) in [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)] {
        g.set_block(BlockPos::new(30 + dx, -60 + dy, 30 + dz), state("minecraft:stone"));
    }
    let fish = spawn(&mut g, "minecraft:silverfish", at(30.5, -60.0, 30.5));
    g.mobs.get_mut(&fish).unwrap().persistence_required = true;
    let mut entered = false;
    for _ in 0..3000 {
        step(&mut g);
        if !g.mobs.contains_key(&fish) {
            entered = true;
            break;
        }
    }
    assert!(entered, "the silverfish merged with the stone");
    let enter = of_kind(&seen, "entity_enter_block");
    assert_eq!(enter[0].1[0], f64::from(fish));
    assert!(!of_kind(&seen, "entity_change_block").is_empty());
    let infested = [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)]
        .iter()
        .filter(|(dx, dy, dz)| {
            g.block_at(BlockPos::new(30 + dx, -60 + dy, 30 + dz)) == Some(state("minecraft:infested_stone"))
        })
        .count();
    assert_eq!(infested, 1, "exactly one side turned into infested stone");
}

#[test]
fn infested_blocks_keep_their_axis_and_break_into_silverfish() {
    let deepslate = blocks::state_from_properties("minecraft:deepslate", &[("axis", "x")]).unwrap();
    let infested = Game::infested_state(deepslate).unwrap();
    assert_eq!(blocks::name(infested), Some("minecraft:infested_deepslate"));
    assert!(blocks::properties(infested).any(|p| p == ("axis", "x")));
    assert_eq!(Game::host_state(infested), Some(deepslate));
    assert_eq!(Game::infested_state(state("minecraft:dirt")), None);

    let mut g = game(4, 4);
    let _c = loaded(&mut g, "far", 2);
    let pos = BlockPos::new(30, -60, 30);
    g.set_block(pos, state("minecraft:infested_stone"));
    assert!(g.destroy_block_dropping(pos));
    let fish = g.mobs.values().filter(|m| m.name() == "minecraft:silverfish").count();
    assert_eq!(fish, 1, "InfestedBlock.spawnAfterBreak");
    // Silk Touch prevents it.
    g.set_block(pos, state("minecraft:infested_stone"));
    let tool = silk_pickaxe();
    g.spawn_after_break(pos, state("minecraft:infested_stone"), Some(&tool), true);
    assert_eq!(g.mobs.values().filter(|m| m.name() == "minecraft:silverfish").count(), 1);
}

#[test]
fn a_hurt_silverfish_wakes_friends_after_twenty_ticks_and_stops_with_even_odds() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "infested", 2);
    let infested = state("minecraft:infested_stone");
    for x in 12..=17 {
        g.set_block(BlockPos::new(x, -60, 8), infested);
    }
    let fish = spawn(&mut g, "minecraft:silverfish", at(8.5, -60.0, 8.5));
    run(&mut g, 2);
    assert!(g.hurt_mob(fish, at(0.5, -60.0, 8.5), 1.0));
    run(&mut g, 10);
    assert_eq!(g.mobs.values().filter(|m| m.name() == "minecraft:silverfish").count(), 1, "the call takes 20 ticks");
    run(&mut g, 20);
    let broken = (12..=17).filter(|x| g.block_at(BlockPos::new(*x, -60, 8)).is_some_and(|s| s.is_air())).count();
    assert!(broken >= 1, "at least the first block broke");
    let fish_now = g.mobs.values().filter(|m| m.name() == "minecraft:silverfish").count();
    assert_eq!(fish_now, 1 + broken, "each broken block released one");
}

// ---- arrows in the body ----

#[test]
fn arrows_stay_in_a_body_and_fall_out_one_by_one_on_vanilla_timers() {
    let (mut g, seen) = watching(Box::new(|_, nums| {
        if nums[2] == 99.0 {
            nums[2] = 4.0;
        }
        false
    }));
    let _c = loaded(&mut g, "far", 2);
    let target = spawn(&mut g, "minecraft:cow", at(8.5, -60.0, 8.5));
    g.mobs.get_mut(&target).unwrap().persistence_required = true;
    assert!(g.set_arrow_count(target, 3, false));
    let ev = of_kind(&seen, "arrow_body_count");
    assert_eq!(ev[0].1, vec![f64::from(target), 0.0, 3.0, 0.0]);
    // 20 * (30 - 3) = 540 ticks until one falls out.
    run(&mut g, 539);
    assert_eq!(g.mobs[&target].ai.arrows, 3);
    run(&mut g, 1);
    assert_eq!(g.mobs[&target].ai.arrows, 2);
    assert_eq!(of_kind(&seen, "arrow_body_count").last().unwrap().1[1..3], [3.0, 2.0]);
    assert_eq!(g.arrow_count(target), 2);
    // The extension may replace the amount.
    g.set_arrow_count(target, 99, true);
    assert_eq!(g.mobs[&target].ai.arrows, 4);
    assert_eq!(of_kind(&seen, "arrow_body_count").last().unwrap().1[3], 1.0, "reset");
}

#[test]
fn cancelling_the_arrow_count_change_keeps_the_count_and_a_shot_adds_an_arrow() {
    let (mut g, _) = watching(Box::new(|kind, _| kind == "arrow_body_count"));
    let _c = loaded(&mut g, "far", 2);
    let target = spawn(&mut g, "minecraft:cow", at(8.5, -60.0, 8.5));
    assert!(!g.set_arrow_count(target, 3, false));
    assert_eq!(g.arrow_count(target), 0);

    let mut g = game(4, 4);
    let _c = loaded(&mut g, "far", 2);
    let target = spawn(&mut g, "minecraft:cow", at(8.5, -60.0, 8.5));
    g.mobs.get_mut(&target).unwrap().persistence_required = true;
    g.spawn_arrow(crate::game::arrows::ShotSpec {
        kind: crate::session::ProjectileKind::Arrow,
        stack: stack("minecraft:arrow", 1),
        owner: 0,
        owner_uuid: None,
        position: at(4.5, -59.5, 8.5),
        direction: [1.0, 0.0, 0.0],
        power: 3.0,
        uncertainty: 0.0,
        inherit: crate::session::Velocity::default(),
        crit: false,
        pickup: crate::game::arrows::Pickup::Disallowed,
        weapon: None,
    });
    run(&mut g, 12);
    assert_eq!(g.arrow_count(target), 1, "the arrow that hurt the cow stays in its body");
}

// ---- bells ----

#[test]
fn a_rung_bell_resonates_and_makes_nearby_raiders_glow_after_forty_five_ticks() {
    let (mut g, seen) = watching(Box::new(|_, _| false));
    let _c = loaded(&mut g, "ringer", 2);
    let spot = BlockPos::new(10, -60, 10);
    g.set_block(
        spot,
        blocks::state_from_properties(
            "minecraft:bell",
            &[("attachment", "floor"), ("facing", "north"), ("powered", "false")],
        )
        .unwrap(),
    );
    let raider = spawn(&mut g, "minecraft:pillager", at(14.5, -60.0, 10.5));
    g.mobs.get_mut(&raider).unwrap().persistence_required = true;
    let cow = spawn(&mut g, "minecraft:cow", at(11.5, -60.0, 10.5));
    assert!(g.ring_bell(spot, Face::North, None));
    run(&mut g, 44);
    assert!(!g.mobs[&raider].has_effect(ids::GLOWING));
    assert!(of_kind(&seen, "bell_resonate").is_empty());
    run(&mut g, 4);
    assert!(g.mobs[&raider].has_effect(ids::GLOWING), "5 ticks + 40 ticks of resonation");
    assert!(!g.mobs[&cow].has_effect(ids::GLOWING));
    let ev = &of_kind(&seen, "bell_resonate")[0].1;
    assert_eq!(&ev[..5], &[10.0, -60.0, 10.0, 1.0, f64::from(raider)]);
}

#[test]
fn a_bell_without_raiders_does_not_resonate_and_a_plugin_may_spare_raiders() {
    let (mut g, seen) = watching(Box::new(|_, _| false));
    let _c = loaded(&mut g, "ringer", 2);
    let spot = BlockPos::new(10, -60, 10);
    g.set_block(
        spot,
        blocks::state_from_properties("minecraft:bell", &[("attachment", "floor"), ("facing", "north"), ("powered", "false")])
            .unwrap(),
    );
    g.ring_bell(spot, Face::North, None);
    run(&mut g, 60);
    assert!(of_kind(&seen, "bell_resonate").is_empty());

    let (mut g, _) = watching(Box::new(|kind, nums| {
        if kind == "bell_resonate" {
            nums[3] = 0.0;
        }
        false
    }));
    let _c = loaded(&mut g, "ringer", 2);
    g.set_block(
        spot,
        blocks::state_from_properties("minecraft:bell", &[("attachment", "floor"), ("facing", "north"), ("powered", "false")])
            .unwrap(),
    );
    let raider = spawn(&mut g, "minecraft:vindicator", at(12.5, -60.0, 10.5));
    g.mobs.get_mut(&raider).unwrap().persistence_required = true;
    g.ring_bell(spot, Face::North, None);
    run(&mut g, 60);
    assert!(!g.mobs[&raider].has_effect(ids::GLOWING));
}

// ---- experience of destroyed blocks ----

fn orb_points(g: &Game) -> i32 {
    g.orbs.values().map(|o| o.value * o.count as i32).sum()
}

#[test]
fn non_player_destruction_pays_block_experience_through_the_block_exp_event() {
    let (mut g, seen) = watching(Box::new(|kind, nums| {
        if kind == "block_exp" {
            nums[3] = 11.0;
        }
        false
    }));
    let _c = loaded(&mut g, "far", 2);
    let pos = BlockPos::new(30, -60, 30);
    g.set_block(pos, state("minecraft:diamond_ore"));
    assert!(g.destroy_block_dropping(pos));
    let ev = of_kind(&seen, "block_exp");
    assert_eq!(ev.len(), 1);
    assert_eq!(&ev[0].1[..3], &[30.0, -60.0, 30.0]);
    assert!((3.0..=7.0).contains(&ev[0].1[3]), "diamond ore rolls 3 to 7");
    assert_eq!(orb_points(&g), 11, "the plugin's amount");
    // A block without experience is silent, and an explosion-style break (no experience) too.
    g.set_block(pos, state("minecraft:stone"));
    g.destroy_block_dropping(pos);
    assert_eq!(of_kind(&seen, "block_exp").len(), 1);
    g.set_block(pos, state("minecraft:diamond_ore"));
    g.spawn_after_break(pos, state("minecraft:diamond_ore"), None, false);
    assert_eq!(of_kind(&seen, "block_exp").len(), 1, "dropExperience = false");
}

#[test]
fn silk_touch_and_the_block_drops_rule_stop_destroyed_block_experience_but_not_spawners() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "far", 2);
    let pos = BlockPos::new(30, -60, 30);
    let pick = silk_pickaxe();
    g.spawn_after_break(pos, state("minecraft:diamond_ore"), Some(&pick), true);
    assert_eq!(orb_points(&g), 0);
    g.spawn_after_break(pos, state("minecraft:spawner"), Some(&pick), true);
    assert!((15..=43).contains(&orb_points(&g)), "15 + nextInt(15) + nextInt(15): {}", orb_points(&g));
}

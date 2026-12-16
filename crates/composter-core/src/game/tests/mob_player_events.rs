//! Mob and player occurrences (`entity_exhaustion`, `entity_knockback`, `dragon_change_phase`, `entity_love_mode`,
//! `piglin_barter`, `villager_reputation_change`, `strider_temperature`, `entity_interact`, `player_egg_throw`, ...):
//! each test lets the extension observe, change or cancel the occurrence and checks what the core then does.

use std::sync::{Arc, Mutex};

use composter_data::{blocks, entities};

use super::*;
use crate::extension::{CoreApi, Event, Extension, interest};
use crate::game::mob_events::Knocked;

type Seen = Arc<Mutex<Vec<(&'static str, Vec<String>, Vec<f64>)>>>;
type Decide = Box<dyn Fn(&'static str, &mut Vec<f64>) -> bool + Send>;

struct Watcher {
    seen: Seen,
    interest: u32,
    decide: Decide,
}

impl Extension for Watcher {
    fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
        if let Event::Occurrence { kind, strs, nums, cancelled, .. } = event {
            self.seen.lock().unwrap().push((*kind, strs.clone(), nums.clone()));
            if (self.decide)(kind, nums) {
                *cancelled = true;
            }
        }
    }

    fn interest(&self) -> u32 {
        self.interest
    }
}

fn watching(mask: u32, decide: Decide) -> (Game, Seen) {
    let seen: Seen = Arc::default();
    let mut g = game(4, 4);
    g.set_extension(Some(Box::new(Watcher { seen: Arc::clone(&seen), interest: mask, decide })));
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

fn pos(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn spawn(g: &mut Game, name: &str, x: f64, z: f64) -> i32 {
    g.spawn_mob(entities::id(name).expect("known type"), pos(x, z)).expect("spawned")
}

#[test]
fn exhaustion_is_announced_with_its_reason_and_can_be_changed_or_cancelled() {
    let (mut g, seen) = watching(
        interest::ALL,
        Box::new(|_, nums| {
            if nums[0] == 0.5 {
                nums[0] = 2.0;
            }
            nums[0] == 9.0
        }),
    );
    let _c = loaded(&mut g, "a", 2);
    g.players[0].game_mode = crate::session::GameMode::Survival;
    g.players[0].exhaustion = 0.0;
    g.add_exhaustion_because(0, 0.5, "ATTACK");
    assert_eq!(g.players[0].exhaustion, 2.0, "the extension changed the amount");
    let events = of_kind(&seen, "entity_exhaustion");
    assert_eq!(events[0].0[0], "ATTACK");
    g.add_exhaustion_because(0, 9.0, "SPRINT");
    assert_eq!(g.players[0].exhaustion, 2.0, "cancelled");
}

#[test]
fn exhaustion_costs_nothing_without_interest() {
    let (mut g, seen) = watching(interest::ALL & !interest::EXHAUSTION, Box::new(|_, _| true));
    let _c = loaded(&mut g, "a", 2);
    g.players[0].exhaustion = 0.0;
    g.add_exhaustion_because(0, 0.5, "JUMP");
    assert_eq!(g.players[0].exhaustion, 0.5);
    assert!(of_kind(&seen, "entity_exhaustion").is_empty());
}

#[test]
fn knockback_can_be_replaced_or_cancelled_and_is_gated() {
    let (mut g, seen) = watching(
        interest::ALL,
        Box::new(|kind, nums| {
            if kind != "entity_knockback" {
                return false;
            }
            if nums[1] > 1.0 {
                return true;
            }
            nums[5] = 7.0;
            false
        }),
    );
    let v = |x: f64| crate::session::Velocity { x, y: 0.1, z: 0.0 };
    let _c = loaded(&mut g, "a", 2);
    let id = spawn(&mut g, "minecraft:zombie", 2.5, 2.5);
    let out = g.knockback_event(Knocked::Mob(id), None, 0.4, v(1.0), v(1.0));
    assert_eq!(out.map(|o| o.x), Some(7.0));
    assert_eq!(g.knockback_event(Knocked::Mob(id), None, 2.0, v(1.0), v(1.0)).map(|o| o.x), None);
    assert_eq!(of_kind(&seen, "entity_knockback")[0].0[0], "ENTITY_ATTACK");

    let (mut g, seen) = watching(interest::ALL & !interest::KNOCKBACK, Box::new(|_, _| true));
    let _c = loaded(&mut g, "a", 2);
    let id = spawn(&mut g, "minecraft:zombie", 2.5, 2.5);
    assert_eq!(g.knockback_event(Knocked::Mob(id), None, 0.4, v(1.0), v(3.0)).map(|o| o.x), Some(3.0));
    assert!(of_kind(&seen, "entity_knockback").is_empty());
}

#[test]
fn a_dragon_phase_change_can_be_vetoed_or_redirected() {
    use crate::game::mobs::dragon::Phase;
    let (mut g, seen) = watching(interest::ALL, Box::new(|_, nums| nums[2] == 3.0));
    let _c = loaded(&mut g, "a", 2);
    let dragon = spawn(&mut g, "minecraft:ender_dragon", 2.5, 2.5);
    let before = g.mobs[&dragon].dragon.as_ref().unwrap().phase;
    g.set_dragon_phase(dragon, Phase::Landing);
    assert_eq!(g.mobs[&dragon].dragon.as_ref().unwrap().phase, before, "vetoed");
    g.set_dragon_phase(dragon, Phase::Takeoff);
    assert_eq!(g.mobs[&dragon].dragon.as_ref().unwrap().phase, Phase::Takeoff);
    assert_eq!(of_kind(&seen, "dragon_change_phase")[0].1[2], 3.0);
}

#[test]
fn love_mode_and_barter_outcomes_can_be_changed() {
    let (mut g, seen) = watching(
        interest::ALL,
        Box::new(|kind, nums| {
            if kind == "entity_love_mode" {
                nums[1] = 50.0;
            }
            false
        }),
    );
    let _c = loaded(&mut g, "a", 2);
    let cow = spawn(&mut g, "minecraft:cow", 2.5, 2.5);
    assert_eq!(g.love_mode_ticks(cow, Uuid::from_u128(1), 600), Some(50));
    assert_eq!(of_kind(&seen, "entity_love_mode")[0].0[0], Uuid::from_u128(1).to_string());

    let (mut g, _) = watching(interest::ALL, Box::new(|kind, _| kind == "entity_love_mode"));
    assert_eq!(g.love_mode_ticks(cow, Uuid::from_u128(1), 600), None);
    let _c = loaded(&mut g, "b", 2);
    let piglin = spawn(&mut g, "minecraft:piglin", 2.5, 2.5);
    let ingot = ItemStack::new(composter_data::items::id("minecraft:gold_ingot").unwrap(), 1);
    // Without a veto the outcome comes back unchanged.
    assert_eq!(g.piglin_barter(piglin, ingot.clone(), vec![ingot.clone()]).map(|o| o.len()), Some(1));
}

#[test]
fn a_cancelled_barter_throws_nothing() {
    let (mut g, seen) = watching(interest::ALL, Box::new(|kind, _| kind == "piglin_barter"));
    let _c = loaded(&mut g, "b", 2);
    let piglin = spawn(&mut g, "minecraft:piglin", 2.5, 2.5);
    let ingot = ItemStack::new(composter_data::items::id("minecraft:gold_ingot").unwrap(), 1);
    assert!(g.piglin_barter(piglin, ingot.clone(), vec![ingot]).is_none());
    assert_eq!(of_kind(&seen, "piglin_barter").len(), 1);
}

#[test]
fn villager_reputation_changes_are_announced_and_can_be_replaced() {
    let (mut g, seen) = watching(
        interest::ALL,
        Box::new(|_, nums| {
            nums[2] = 7.0;
            false
        }),
    );
    let _c = loaded(&mut g, "a", 2);
    let villager = spawn(&mut g, "minecraft:villager", 2.5, 2.5);
    let who = Uuid::from_u128(9);
    g.reputation_event(villager, who, crate::game::mobs::villager::Reputation::Hurt);
    let events = of_kind(&seen, "villager_reputation_change");
    assert_eq!(events[0].0, vec![who.to_string(), "VILLAGER_HURT".to_owned(), "MINOR_NEGATIVE".to_owned()]);
    assert_eq!(events[0].1, vec![f64::from(villager), 0.0, 25.0, 200.0]);
    let npc = g.mobs[&villager].npc.as_deref().unwrap();
    assert_eq!(npc.gossips.get(who, crate::game::trading::GossipType::MinorNegative), 7);

    let (mut g, _) = watching(interest::ALL, Box::new(|_, _| true));
    let _c = loaded(&mut g, "a", 2);
    let villager = spawn(&mut g, "minecraft:villager", 2.5, 2.5);
    g.reputation_event(villager, who, crate::game::mobs::villager::Reputation::Killed);
    let npc = g.mobs[&villager].npc.as_deref().unwrap();
    assert_eq!(npc.gossips.reputation(who), 0, "cancelled");
}

#[test]
fn a_strider_on_land_shivers_unless_the_extension_vetoes_it() {
    let (mut g, seen) = watching(interest::ALL, Box::new(|_, _| false));
    let _c = loaded(&mut g, "a", 2);
    let strider = spawn(&mut g, "minecraft:strider", 2.5, 2.5);
    g.update_strider(strider);
    assert!(g.mobs[&strider].beh.fauna.strider.suffocating);
    assert_eq!(of_kind(&seen, "strider_temperature")[0].1, vec![f64::from(strider), 1.0]);

    let (mut g, _) = watching(interest::ALL, Box::new(|_, _| true));
    let _c = loaded(&mut g, "a", 2);
    let strider = spawn(&mut g, "minecraft:strider", 2.5, 2.5);
    g.update_strider(strider);
    assert!(!g.mobs[&strider].beh.fauna.strider.suffocating, "vetoed");
}

fn plate_world(mask: u32, veto: bool) -> (Game, Seen, BlockPos, Client) {
    let (mut g, seen) = watching(mask, Box::new(move |kind, _| veto && kind == "entity_interact"));
    let client = loaded(&mut g, "a", 2);
    let at = BlockPos::new(2, -60, 2);
    assert!(g.set_block(at, blocks::default_state("minecraft:stone_pressure_plate").unwrap()));
    spawn(&mut g, "minecraft:pig", 2.5, 2.5);
    (g, seen, at, client)
}

fn pressed(g: &Game, at: BlockPos) -> bool {
    g.block_at(at).and_then(composter_blocks::redstone::pressure_plate).is_some_and(|p| p.signal(g.block_at(at).unwrap()) > 0)
}

#[test]
fn a_mob_presses_a_plate_through_an_entity_interact_event() {
    let (mut g, seen, at, _c) = plate_world(interest::ALL, false);
    steps(&mut g, 3);
    assert!(pressed(&g, at), "a pig presses a stone plate");
    assert!(!of_kind(&seen, "entity_interact").is_empty());
    let (mut g, _, at, _c) = plate_world(interest::ALL, true);
    steps(&mut g, 3);
    assert!(!pressed(&g, at), "the extension kept the pig off the plate");
    let (mut g, seen, at, _c) = plate_world(interest::ALL & !interest::ENTITY_INTERACT, true);
    steps(&mut g, 3);
    assert!(pressed(&g, at), "without interest nothing asks");
    assert!(of_kind(&seen, "entity_interact").is_empty());
}

fn steps(g: &mut Game, n: usize) {
    for _ in 0..n {
        step(g);
    }
}

#[test]
fn fire_blocks_announce_the_combustion_only_while_wanted() {
    let (mut g, seen) = watching(interest::ALL, Box::new(|_, _| true));
    let _c = loaded(&mut g, "a", 2);
    assert!(g.set_block(BlockPos::new(2, -60, 2), blocks::default_state("minecraft:fire").unwrap()));
    let pig = spawn(&mut g, "minecraft:pig", 2.5, 2.5);
    steps(&mut g, 2);
    assert!(!of_kind(&seen, "entity_combust_by_block").is_empty());
    assert_eq!(g.mobs[&pig].ai.fire_ticks, 0, "cancelled: the pig does not burn");

    let (mut g, seen) = watching(interest::ALL & !interest::COMBUST_BLOCK, Box::new(|_, _| true));
    let _c = loaded(&mut g, "a", 2);
    assert!(g.set_block(BlockPos::new(2, -60, 2), blocks::default_state("minecraft:fire").unwrap()));
    let pig = spawn(&mut g, "minecraft:pig", 2.5, 2.5);
    steps(&mut g, 2);
    assert!(of_kind(&seen, "entity_combust_by_block").is_empty());
    assert!(g.mobs[&pig].ai.fire_ticks > 0);
}

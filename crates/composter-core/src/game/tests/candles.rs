//! Cakes and candles: eating, candle cakes, putting candles out and lighting them.

use composter_data::{blocks, items};

use super::*;
use crate::game::composter::state_signal;
use crate::session::{GameMode, ItemStack};

const SPOT: BlockPos = BlockPos::new(3, -60, 0);

fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap()
}

fn prop(g: &Game, key: &str) -> Option<String> {
    blocks::properties(g.block_at(SPOT).unwrap())
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_owned())
}

fn name(g: &Game) -> &'static str {
    blocks::name(g.block_at(SPOT).unwrap()).unwrap()
}

fn click(g: &mut Game, c: &Client, cursor_y: f32) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: SPOT,
        face: Face::Up,
        cursor: [0.5, cursor_y, 0.5],
    });
    step(g);
}

fn world(mode: GameMode, food: u8) -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    let i = g.players.iter().position(|p| p.profile.name == "alice").unwrap();
    g.players[i].food = food;
    g.players[i].saturation = 0.0;
    (g, c)
}

fn food_of(g: &Game) -> (u8, f32) {
    let p = &g.players[0];
    (p.food, p.saturation)
}

fn item_count(g: &Game, name: &str) -> usize {
    g.items
        .values()
        .filter(|i| items::name(i.stack.item) == Some(name))
        .count()
}

#[test]
fn a_hungry_player_eats_a_cake_in_seven_bites() {
    let (mut g, c) = world(GameMode::Survival, 4);
    g.set_block(SPOT, state("minecraft:cake", &[("bites", "0")]));
    for bite in 1..=6 {
        click(&mut g, &c, 0.5);
        assert_eq!(name(&g), "minecraft:cake");
        assert_eq!(prop(&g, "bites").unwrap(), bite.to_string());
    }
    assert_eq!(food_of(&g).0, 16, "two food a bite");
    assert!((food_of(&g).1 - 2.4).abs() < 1e-4, "0.4 saturation a bite: {}", food_of(&g).1);
    click(&mut g, &c, 0.5);
    assert!(g.block_at(SPOT).unwrap().is_air(), "the seventh bite takes the cake");
    assert_eq!(food_of(&g).0, 18);
}

#[test]
fn a_full_player_cannot_eat_but_a_creative_player_can() {
    let (mut g, c) = world(GameMode::Survival, 20);
    g.set_block(SPOT, state("minecraft:cake", &[("bites", "0")]));
    click(&mut g, &c, 0.5);
    assert_eq!(prop(&g, "bites").unwrap(), "0");
    set_mode(&mut g, &c, GameMode::Creative);
    click(&mut g, &c, 0.5);
    assert_eq!(prop(&g, "bites").unwrap(), "1");
    assert_eq!(food_of(&g).0, 20);
}

#[test]
fn cake_gives_the_comparator_signal_of_its_bites() {
    for (bites, signal) in [("0", 14), ("1", 12), ("3", 8), ("6", 2)] {
        let cake = state("minecraft:cake", &[("bites", bites)]);
        assert_eq!(state_signal(cake), Some(signal));
    }
    assert_eq!(state_signal(state("minecraft:red_candle_cake", &[("lit", "false")])), Some(14));
}

#[test]
fn a_candle_goes_on_an_uneaten_cake_and_eating_it_drops_the_candle() {
    let (mut g, c) = world(GameMode::Survival, 10);
    g.set_block(SPOT, state("minecraft:cake", &[("bites", "0")]));
    let candle = items::id("minecraft:red_candle").unwrap();
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(candle, 2)));
    click(&mut g, &c, 0.5);
    assert_eq!(name(&g), "minecraft:red_candle_cake");
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)).unwrap().count, 1);

    give(&mut g, &c, Slot::Inventory(0), None);
    click(&mut g, &c, 0.2);
    assert_eq!(name(&g), "minecraft:cake");
    assert_eq!(prop(&g, "bites").unwrap(), "1");
    assert_eq!(food_of(&g).0, 12);
    assert_eq!(item_count(&g, "minecraft:red_candle"), 1, "the candle dropped");
}

#[test]
fn a_candle_does_not_go_on_a_bitten_cake() {
    let (mut g, c) = world(GameMode::Survival, 20);
    g.set_block(SPOT, state("minecraft:cake", &[("bites", "1")]));
    let candle = items::id("minecraft:candle").unwrap();
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(candle, 1)));
    click(&mut g, &c, 0.5);
    assert_eq!(name(&g), "minecraft:cake");
}

#[test]
fn an_empty_hand_puts_out_a_lit_candle() {
    let (mut g, c) = world(GameMode::Survival, 20);
    g.set_block(SPOT, state("minecraft:candle", &[("candles", "3"), ("lit", "true"), ("waterlogged", "false")]));
    click(&mut g, &c, 0.5);
    assert_eq!(prop(&g, "lit").unwrap(), "false");
    assert_eq!(prop(&g, "candles").unwrap(), "3");
}

#[test]
fn a_candle_cake_goes_out_only_when_its_top_is_clicked() {
    let (mut g, c) = world(GameMode::Survival, 20);
    g.set_block(SPOT, state("minecraft:candle_cake", &[("lit", "true")]));
    click(&mut g, &c, 0.3);
    assert_eq!(prop(&g, "lit").unwrap(), "true", "a full player cannot eat either");
    click(&mut g, &c, 0.8);
    assert_eq!(prop(&g, "lit").unwrap(), "false");
}

#[test]
fn flint_and_steel_lights_candles_and_candle_cakes() {
    let (mut g, c) = world(GameMode::Survival, 20);
    let steel = items::id("minecraft:flint_and_steel").unwrap();
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(steel, 1)));
    g.set_block(SPOT, state("minecraft:candle", &[("candles", "1"), ("lit", "false"), ("waterlogged", "false")]));
    click(&mut g, &c, 0.5);
    assert_eq!(prop(&g, "lit").unwrap(), "true");
    g.set_block(SPOT, state("minecraft:white_candle_cake", &[("lit", "false")]));
    click(&mut g, &c, 0.5);
    assert_eq!(prop(&g, "lit").unwrap(), "true");
    // A waterlogged candle cannot be lit.
    g.set_block(SPOT, state("minecraft:candle", &[("candles", "1"), ("lit", "false"), ("waterlogged", "true")]));
    click(&mut g, &c, 0.5);
    assert_eq!(prop(&g, "lit").unwrap(), "false");
}

#[test]
fn water_puts_a_lit_candle_out() {
    let (mut g, _c) = world(GameMode::Survival, 20);
    let lit = state("minecraft:candle", &[("candles", "2"), ("lit", "true"), ("waterlogged", "false")]);
    g.set_block(SPOT, lit);
    assert!(g.place_liquid(SPOT, lit));
    assert_eq!(prop(&g, "lit").unwrap(), "false");
    assert_eq!(prop(&g, "waterlogged").unwrap(), "true");
}

#[test]
fn a_burning_projectile_lights_a_dry_candle_only() {
    let (mut g, _c) = world(GameMode::Survival, 20);
    g.set_block(SPOT, state("minecraft:candle", &[("candles", "1"), ("lit", "false"), ("waterlogged", "false")]));
    g.burning_projectile_hit(0, SPOT);
    assert_eq!(prop(&g, "lit").unwrap(), "true");
    g.set_block(SPOT, state("minecraft:candle", &[("candles", "1"), ("lit", "false"), ("waterlogged", "true")]));
    g.burning_projectile_hit(0, SPOT);
    assert_eq!(prop(&g, "lit").unwrap(), "false");
}

#[test]
fn a_water_splash_puts_out_candles_and_campfires_beside_the_hit() {
    let (mut g, _c) = world(GameMode::Survival, 20);
    let hit = BlockPos::new(3, -61, 0);
    g.set_block(hit, state("minecraft:stone", &[]));
    g.set_block(SPOT, state("minecraft:candle", &[("candles", "1"), ("lit", "true"), ("waterlogged", "false")]));
    let side = BlockPos::new(4, -60, 0);
    g.set_block(
        side,
        state("minecraft:campfire", &[("facing", "north"), ("lit", "true"), ("signal_fire", "false"), ("waterlogged", "false")]),
    );
    g.splash_douse_fire(0, hit, Face::Up);
    assert_eq!(prop(&g, "lit").unwrap(), "false");
    let camp = g.block_at(side).unwrap();
    assert!(blocks::properties(camp).any(|p| p == ("lit", "false")));
}

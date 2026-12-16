//! Copper: waxing, scraping, stripping and oxidation through the real input path.

use composter_data::blocks;

use super::*;
use crate::session::{GameMode, ItemStack};

const SPOT: BlockPos = BlockPos::new(3, -60, 0);

fn state(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn stack(name: &str, count: u8) -> Option<ItemStack> {
    Some(ItemStack::new(composter_data::items::id(name).expect("item"), count))
}

fn name_at(g: &Game, pos: BlockPos) -> &'static str {
    blocks::name(g.block_at(pos).expect("loaded")).unwrap_or("?")
}

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    (g, c)
}

fn click(g: &mut Game, c: &Client) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: SPOT,
        face: Face::Up,
        cursor: [0.5, 0.5, 0.5],
    });
    step(g);
}

#[test]
fn honeycomb_waxes_and_an_axe_unwaxes_then_scrapes_and_strips() {
    let (mut g, c) = world();
    g.set_block(SPOT, state("minecraft:weathered_cut_copper"));
    give(&mut g, &c, Slot::Inventory(0), stack("minecraft:honeycomb", 2));
    click(&mut g, &c);
    assert_eq!(name_at(&g, SPOT), "minecraft:waxed_weathered_cut_copper");
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)).unwrap().count, 1);

    give(&mut g, &c, Slot::Inventory(0), stack("minecraft:iron_axe", 1));
    click(&mut g, &c);
    assert_eq!(name_at(&g, SPOT), "minecraft:weathered_cut_copper");
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)).unwrap().damage, 1);
    click(&mut g, &c);
    assert_eq!(name_at(&g, SPOT), "minecraft:exposed_cut_copper");
    click(&mut g, &c);
    assert_eq!(name_at(&g, SPOT), "minecraft:cut_copper");
    click(&mut g, &c);
    assert_eq!(name_at(&g, SPOT), "minecraft:cut_copper", "nothing left to scrape");
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)).unwrap().damage, 3);

    g.set_block(SPOT, state("minecraft:oak_log"));
    click(&mut g, &c);
    assert_eq!(name_at(&g, SPOT), "minecraft:stripped_oak_log");
}

#[test]
fn unwaxed_copper_weathers_on_random_ticks_but_waxed_copper_does_not() {
    let (mut g, _c) = world();
    let alone = BlockPos::new(8, -60, 8);
    g.set_block(alone, state("minecraft:copper_block"));
    for _ in 0..4000 {
        let Some(now) = g.block_at(alone) else { break };
        g.random_tick_copper(alone, now);
    }
    assert_ne!(name_at(&g, alone), "minecraft:copper_block", "it weathered");

    let wax = BlockPos::new(10, -60, 10);
    g.set_block(wax, state("minecraft:waxed_copper_block"));
    assert!(!crate::game::copper::oxidizes(g.block_at(wax).unwrap()));
}

#[test]
fn a_younger_neighbour_holds_weathering_back() {
    let (mut g, _c) = world();
    let weathered = BlockPos::new(8, -60, 8);
    g.set_block(weathered, state("minecraft:weathered_copper"));
    g.set_block(BlockPos::new(9, -60, 8), state("minecraft:copper_block"));
    for _ in 0..2000 {
        g.random_tick_copper(weathered, state("minecraft:weathered_copper"));
    }
    assert_eq!(name_at(&g, weathered), "minecraft:weathered_copper");
}

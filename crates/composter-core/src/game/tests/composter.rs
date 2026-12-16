//! Composters: filling, ripening, harvesting and the comparator signal.

use composter_data::blocks;

use super::*;
use crate::game::composter::{compost_chance, state_signal};
use crate::session::{GameMode, ItemStack};

const SPOT: BlockPos = BlockPos::new(3, -60, 0);

fn level(n: u8) -> BlockState {
    blocks::state_from_properties("minecraft:composter", &[("level", &n.to_string())]).unwrap()
}

fn level_at(g: &Game) -> u8 {
    blocks::properties(g.block_at(SPOT).unwrap())
        .find(|(k, _)| *k == "level")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap()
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

fn world(mode: GameMode) -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    (g, c)
}

#[test]
fn the_compostable_table_has_the_vanilla_chances() {
    let chance = |name: &str| compost_chance(composter_data::items::id(name).unwrap());
    assert_eq!(chance("minecraft:oak_leaves"), Some(30));
    assert_eq!(chance("minecraft:apple"), Some(65));
    assert_eq!(chance("minecraft:baked_potato"), Some(85));
    assert_eq!(chance("minecraft:cake"), Some(100));
    assert_eq!(chance("minecraft:stone"), None);
}

#[test]
fn compost_fills_ripens_and_gives_bone_meal() {
    let (mut g, c) = world(GameMode::Survival);
    g.set_block(SPOT, level(0));
    let cake = composter_data::items::id("minecraft:cake").unwrap();
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(cake, 20)));
    // The first layer of an empty composter is certain; cakes always add one.
    for expected in 1..=7 {
        click(&mut g, &c);
        assert_eq!(level_at(&g), expected);
    }
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)).unwrap().count, 13);
    // Level 7 is full of input: more items are consumed by the click but nothing changes.
    click(&mut g, &c);
    assert_eq!(level_at(&g), 7);
    for _ in 0..21 {
        step(&mut g);
    }
    assert_eq!(level_at(&g), 8, "the composter ripened after 20 ticks");
    assert_eq!(state_signal(g.block_at(SPOT).unwrap()), Some(8));

    give(&mut g, &c, Slot::Inventory(0), None);
    click(&mut g, &c);
    assert_eq!(level_at(&g), 0);
    assert!(
        g.items
            .values()
            .any(|i| composter_data::items::name(i.stack.item) == Some("minecraft:bone_meal")),
        "a bone meal dropped"
    );
}

#[test]
fn state_signals_follow_the_block_state() {
    assert_eq!(state_signal(level(5)), Some(5));
    let cake = blocks::state_from_properties("minecraft:cake", &[("bites", "3")]).unwrap();
    assert_eq!(state_signal(cake), Some(8));
    for name in ["minecraft:candle_cake", "minecraft:blue_candle_cake"] {
        for lit in ["true", "false"] {
            let cake = blocks::state_from_properties(name, &[("lit", lit)]).unwrap();
            assert_eq!(state_signal(cake), Some(14));
        }
    }
    assert_eq!(state_signal(blocks::default_state("minecraft:stone").unwrap()), None);
}

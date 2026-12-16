//! Campfires: cooking on the four slots, dousing and the cooldown of an unlit fire.

use composter_data::blocks;
use composter_world::BlockEntity;

use super::*;
use crate::game::blocks::ContainerFate;
use crate::game::campfire::fire_damage;
use crate::session::{GameMode, ItemStack};

const SPOT: BlockPos = BlockPos::new(3, -60, 0);

fn fire(name: &str, lit: bool) -> BlockState {
    blocks::state_from_properties(
        name,
        &[
            ("facing", "north"),
            ("lit", if lit { "true" } else { "false" }),
            ("signal_fire", "false"),
            ("waterlogged", "false"),
        ],
    )
    .expect("campfire")
}

fn world(lit: bool) -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    g.set_block(SPOT, fire("minecraft:campfire", lit));
    c.drain();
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

fn campfire(g: &Game) -> composter_world::Campfire {
    match g.chunks.entity(SPOT) {
        Some(BlockEntity::Campfire(c)) => c.clone(),
        other => panic!("no campfire: {other:?}"),
    }
}

fn shorten(g: &mut Game, total: i32) {
    if let Some(BlockEntity::Campfire(c)) = g.chunks.entity_mut(SPOT) {
        c.total = [total; 4];
    }
}

#[test]
fn raw_food_goes_onto_the_four_slots_in_order_and_the_fifth_is_refused() {
    let (mut g, c) = world(true);
    let beef = item_id("minecraft:beef");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(ItemStack::new(beef, 6)),
    );
    for expected in 1..=4 {
        click(&mut g, &c);
        let placed = campfire(&g).items.iter().flatten().count();
        assert_eq!(placed, expected);
    }
    click(&mut g, &c);
    assert_eq!(campfire(&g).items.iter().flatten().count(), 4);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)).unwrap().count, 2);
    assert_eq!(campfire(&g).total, [600; 4], "beef cooks for 600 ticks");
}

#[test]
fn cooked_food_pops_out_of_a_lit_campfire() {
    let (mut g, mut c) = world(true);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(ItemStack::new(item_id("minecraft:beef"), 1)),
    );
    click(&mut g, &c);
    shorten(&mut g, 3);
    c.drain();
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(campfire(&g).items.iter().all(Option::is_none));
    assert!(!spawn_ids(&c.drain()).is_empty(), "the steak is thrown");
}

#[test]
fn an_unlit_campfire_does_not_cook_and_cools_the_progress_down() {
    let (mut g, c) = world(false);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(ItemStack::new(item_id("minecraft:beef"), 1)),
    );
    click(&mut g, &c);
    if let Some(BlockEntity::Campfire(f)) = g.chunks.entity_mut(SPOT) {
        f.progress[0] = 5;
    }
    step(&mut g);
    assert_eq!(campfire(&g).progress[0], 3);
    assert!(campfire(&g).items[0].is_some());
}

#[test]
fn a_shovel_douses_the_flame() {
    let (mut g, c) = world(true);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(ItemStack::new(item_id("minecraft:iron_shovel"), 1)),
    );
    click(&mut g, &c);
    let lit = blocks::properties(g.block_at(SPOT).unwrap()).any(|(k, v)| k == "lit" && v == "true");
    assert!(!lit);
    let tool = slot_of(&g, &c, Slot::Inventory(0)).unwrap();
    assert!(tool.damage > 0 || tool.meta.is_some(), "the shovel wears");
}

#[test]
fn campfires_burn_by_one_and_soul_campfires_by_two() {
    assert_eq!(fire_damage(fire("minecraft:campfire", true)), Some(1.0));
    assert_eq!(
        fire_damage(fire("minecraft:soul_campfire", true)),
        Some(2.0)
    );
    assert_eq!(fire_damage(fire("minecraft:campfire", false)), None);
}

#[test]
fn breaking_a_campfire_drops_its_food() {
    let (mut g, mut c) = world(true);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(ItemStack::new(item_id("minecraft:beef"), 2)),
    );
    click(&mut g, &c);
    click(&mut g, &c);
    c.drain();
    g.apply_block_changes(
        &[(SPOT, blocks::default_state("minecraft:air").unwrap())],
        ContainerFate::Drop,
    );
    step(&mut g);
    assert!(g.chunks.entity(SPOT).is_none());
    assert!(spawn_ids(&c.drain()).len() >= 2);
}

//! Ender chests: one private inventory per player, shared by every ender chest, persisted as
//! `EnderItems`.

use composter_data::blocks;

use super::*;
use crate::game::players::player_data;
use crate::session::{ContainerKind, GameMode, ItemStack};

const CHEST: BlockPos = BlockPos::new(3, -60, 0);

fn stack(name: &str, count: u8) -> Option<ItemStack> {
    Some(ItemStack::new(composter_data::items::id(name).expect("item"), count))
}

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    g.set_block(CHEST, blocks::default_state("minecraft:ender_chest").unwrap());
    (g, c)
}

fn click(g: &mut Game, c: &Client) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: CHEST,
        face: Face::Up,
        cursor: [0.5, 0.5, 0.5],
    });
    step(g);
}

#[test]
fn the_window_shows_the_players_own_items_and_gives_them_back_on_close() {
    let (mut g, mut c) = world();
    give(&mut g, &c, Slot::Inventory(0), stack("minecraft:diamond", 5));
    c.drain();
    click(&mut g, &c);
    let ups = c.drain();
    let opened = ups.iter().find_map(|u| match u {
        ViewUpdate::OpenContainer { kind, title, items, .. } => {
            Some((*kind, title.clone(), items.clone()))
        }
        _ => None,
    });
    let (kind, title, items) = opened.expect("the window opened");
    assert_eq!(kind, ContainerKind::Generic { rows: 3 });
    assert_eq!(title, "Ender Chest");
    assert_eq!(items.len(), 27);
    assert!(items.iter().all(Option::is_none));
    assert!(
        ups.iter().any(|u| matches!(u, ViewUpdate::ContainerLid { open: true, .. })),
        "the lid opens"
    );

    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Container(4),
        count: 5,
    });
    step(&mut g);
    // A save while the window is open already carries the new contents.
    let i = index_of(&g, &c);
    g.sync_ender_from_window(i);
    assert_eq!(g.players[i].ender[4], stack("minecraft:diamond", 5));
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    let i = index_of(&g, &c);
    assert_eq!(g.players[i].ender[4], stack("minecraft:diamond", 5));
    assert!(g.players[i].window.is_none() && g.players[i].ender_window.is_none());
    assert!(g.containers.windows.is_empty(), "the window container is dropped");
    assert!(slot_of(&g, &c, Slot::Inventory(0)).is_none(), "the items moved out");
}

#[test]
fn the_contents_are_the_same_at_another_chest_and_survive_saving() {
    let (mut g, c) = world();
    let i = index_of(&g, &c);
    g.players[i].ender[0] = stack("minecraft:emerald", 9);
    let data = player_data(&g.players[i]);
    assert_eq!(data.ender_items.len(), 1);
    assert_eq!(data.ender_items[0].0, 0);
    // A second chest elsewhere shows the same items.
    let other = BlockPos::new(5, -60, 0);
    g.set_block(other, blocks::default_state("minecraft:ender_chest").unwrap());
    let mut c = c;
    c.drain();
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: other,
        face: Face::Up,
        cursor: [0.5, 0.5, 0.5],
    });
    step(&mut g);
    let shown = c.drain().into_iter().find_map(|u| match u {
        ViewUpdate::OpenContainer { items, .. } => Some(items),
        _ => None,
    });
    assert_eq!(shown.expect("opened")[0], stack("minecraft:emerald", 9));
}

#[test]
fn a_conducting_block_on_top_keeps_the_chest_shut() {
    let (mut g, mut c) = world();
    g.set_block(
        BlockPos::new(3, -59, 0),
        blocks::default_state("minecraft:stone").unwrap(),
    );
    c.drain();
    click(&mut g, &c);
    assert!(!c.drain().iter().any(|u| matches!(u, ViewUpdate::OpenContainer { .. })));
}

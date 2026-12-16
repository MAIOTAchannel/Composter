//! Signs: the editor, text updates, applicators and waxing.

use composter_data::blocks;
use composter_world::{BlockEntity, Position};

use super::*;
use crate::session::{GameMode, ItemStack};

const SPOT: BlockPos = BlockPos::new(3, -60, 0);

fn sign_state() -> BlockState {
    blocks::state_from_properties(
        "minecraft:oak_sign",
        &[("rotation", "0"), ("waterlogged", "false")],
    )
    .expect("oak_sign")
}

fn world(mode: GameMode, behind: bool) -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    // Rotation 0 faces south: a player south of the sign sees the front.
    let z = if behind { -3.5 } else { 3.5 };
    player_mut(&mut g, &c).position = Position {
        x: 3.5,
        y: -60.0,
        z,
    };
    g.set_block(SPOT, sign_state());
    c.drain();
    (g, c)
}

fn click(g: &mut Game, c: &Client) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: SPOT,
        face: Face::South,
        cursor: [0.5, 0.5, 0.5],
    });
    step(g);
}

fn sign(g: &Game) -> composter_world::Sign {
    match g.chunks.entity(SPOT) {
        Some(BlockEntity::Sign(s)) => (**s).clone(),
        other => panic!("no sign: {other:?}"),
    }
}

fn lines(text: &str) -> [String; 4] {
    [text.into(), String::new(), "x".into(), String::new()]
}

fn editors(updates: &[ViewUpdate]) -> Vec<bool> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::OpenSignEditor { front, .. } => Some(*front),
            _ => None,
        })
        .collect()
}

#[test]
fn a_click_opens_the_editor_on_the_side_the_player_faces() {
    let (mut g, mut c) = world(GameMode::Survival, false);
    click(&mut g, &c);
    assert_eq!(editors(&c.drain()), vec![true]);
    let (mut g, mut c) = world(GameMode::Survival, true);
    click(&mut g, &c);
    assert_eq!(editors(&c.drain()), vec![false]);
}

#[test]
fn spectators_cannot_edit() {
    let (mut g, mut c) = world(GameMode::Spectator, false);
    click(&mut g, &c);
    assert!(editors(&c.drain()).is_empty());
}

#[test]
fn the_editor_may_update_the_text_once_and_others_may_not() {
    let (mut g, mut c) = world(GameMode::Survival, false);
    // Without the editor permission an update is ignored.
    c.send(ClientAction::UpdateSign {
        pos: SPOT,
        front: true,
        lines: lines("sneaky"),
    });
    step(&mut g);
    assert!(!sign(&g).front.has_message());
    click(&mut g, &c);
    c.drain();
    c.send(ClientAction::UpdateSign {
        pos: SPOT,
        front: true,
        lines: lines("hello"),
    });
    step(&mut g);
    let s = sign(&g);
    assert_eq!(s.front.messages[0].text(), "hello");
    assert_eq!(s.front.messages[2].text(), "x");
    assert!(s.editor.is_none(), "the permission is spent");
    let sent = c
        .drain()
        .iter()
        .filter(|u| matches!(u, ViewUpdate::BlockEntity { pos, .. } if *pos == SPOT))
        .count();
    assert_eq!(sent, 1, "the text is shown to the viewers");
    c.send(ClientAction::UpdateSign {
        pos: SPOT,
        front: true,
        lines: lines("again"),
    });
    step(&mut g);
    assert_eq!(sign(&g).front.messages[0].text(), "hello");
}

#[test]
fn formatting_codes_are_stripped_from_submitted_lines() {
    let (mut g, c) = world(GameMode::Survival, false);
    click(&mut g, &c);
    c.send(ClientAction::UpdateSign {
        pos: SPOT,
        front: true,
        lines: lines("\u{a7}cred"),
    });
    step(&mut g);
    assert_eq!(sign(&g).front.messages[0].text(), "red");
}

#[test]
fn dyes_ink_and_honeycomb_change_the_side_and_are_consumed() {
    let (mut g, c) = world(GameMode::Survival, false);
    let red = composter_data::items::id("minecraft:red_dye").unwrap();
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(red, 2)));
    click(&mut g, &c);
    assert_eq!(sign(&g).front.color, 14, "red");
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)).unwrap().count, 1);
    let glow = composter_data::items::id("minecraft:glow_ink_sac").unwrap();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(ItemStack::new(glow, 1)),
    );
    click(&mut g, &c);
    assert!(sign(&g).front.glowing);
    let wax = composter_data::items::id("minecraft:honeycomb").unwrap();
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(wax, 1)));
    click(&mut g, &c);
    assert!(sign(&g).waxed);
    assert!(slot_of(&g, &c, Slot::Inventory(0)).is_none());
}

#[test]
fn a_waxed_sign_stays_closed() {
    let (mut g, mut c) = world(GameMode::Survival, false);
    let wax = composter_data::items::id("minecraft:honeycomb").unwrap();
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(wax, 1)));
    click(&mut g, &c);
    c.drain();
    click(&mut g, &c);
    let heard = c.drain();
    assert!(editors(&heard).is_empty());
    assert!(heard.iter().any(
        |u| matches!(u, ViewUpdate::Sound { sound, .. } if sound.ends_with("waxed_interact_fail"))
    ));
}

#[test]
fn breaking_a_sign_removes_its_block_entity() {
    let (mut g, c) = world(GameMode::Survival, false);
    click(&mut g, &c);
    assert!(g.chunks.entity(SPOT).is_some());
    g.set_block(SPOT, blocks::default_state("minecraft:air").unwrap());
    assert!(g.chunks.entity(SPOT).is_none());
}

// ---- PlayerSignOpenEvent ----

/// Starts an extension that records `player_sign_open` occurrences and vetoes them when `veto` is set.
#[allow(clippy::type_complexity)]
fn sign_open_spy(g: &mut Game, veto: bool) -> std::sync::Arc<std::sync::Mutex<Vec<(Vec<String>, Vec<f64>)>>> {
    let seen: std::sync::Arc<std::sync::Mutex<Vec<(Vec<String>, Vec<f64>)>>> = Default::default();
    let log = seen.clone();
    let (script, _) = script(move |_, event| {
        if let Event::Occurrence { kind: "player_sign_open", strs, nums, cancelled, .. } = event {
            log.lock().unwrap().push((strs.clone(), nums.clone()));
            *cancelled = veto;
        }
    });
    g.set_extension(Some(Box::new(script)));
    g.start_extension();
    seen
}

#[test]
fn opening_the_editor_by_a_click_announces_the_cause_the_side_and_the_text() {
    let (mut g, mut c) = world(GameMode::Survival, false);
    if let Some(BlockEntity::Sign(stored)) = g.chunks.entity_mut(SPOT) {
        stored.front.messages[1] = composter_world::Component::plain("hi");
    }
    let seen = sign_open_spy(&mut g, false);
    click(&mut g, &c);
    assert_eq!(editors(&c.drain()), vec![true]);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let (strs, nums) = &seen[0];
    assert_eq!(&strs[1..3], ["INTERACT", "1"]);
    assert_eq!(&strs[3..7], ["", "hi", "", ""]);
    assert_eq!(nums, &vec![3.0, -60.0, 0.0]);
}

#[test]
fn a_vetoed_sign_open_shows_no_editor_and_grants_no_edit_permission() {
    let (mut g, mut c) = world(GameMode::Survival, false);
    let seen = sign_open_spy(&mut g, true);
    click(&mut g, &c);
    assert!(editors(&c.drain()).is_empty());
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(sign(&g).editor.is_none());
    // Placing a sign is the PLACE cause.
    let i = index_of(&g, &c);
    g.sign_placed(i, SPOT);
    assert_eq!(seen.lock().unwrap()[1].0[1], "PLACE");
    assert!(editors(&c.drain()).is_empty());
}

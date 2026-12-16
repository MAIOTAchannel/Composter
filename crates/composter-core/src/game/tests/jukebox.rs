//! Jukeboxes: inserting and ejecting discs, playback, the comparator signal.

use composter_blocks::redstone::SignalView;
use composter_data::blocks;

use super::*;
use crate::game::blocks::ContainerFate;
use crate::game::jukebox::finished;
use crate::game::jukebox_songs::SONGS;
use crate::session::{GameMode, ItemStack};

const SPOT: BlockPos = BlockPos::new(3, -60, 0);

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    g.set_block(
        SPOT,
        blocks::state_from_properties("minecraft:jukebox", &[("has_record", "false")]).unwrap(),
    );
    c.drain();
    (g, c)
}

fn click(g: &mut Game, c: &Client) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: SPOT,
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    step(g);
}

fn disc(name: &str) -> u32 {
    item_id(&format!("minecraft:music_disc_{name}"))
}

fn has_record(g: &Game) -> bool {
    blocks::properties(g.block_at(SPOT).unwrap()).any(|(k, v)| k == "has_record" && v == "true")
}

fn records(updates: &[ViewUpdate]) -> Vec<(bool, i32)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Record { playing, song, .. } => Some((*playing, *song)),
            _ => None,
        })
        .collect()
}

#[test]
fn every_disc_has_a_song_and_the_finish_time_is_length_plus_a_second() {
    assert_eq!(SONGS.len(), 22);
    assert!(!finished(178.0, 178 * 20 + 19));
    assert!(finished(178.0, 178 * 20 + 20));
}

#[test]
fn a_disc_starts_playing_and_a_click_ejects_it() {
    let (mut g, mut c) = world();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(ItemStack::new(disc("13"), 1)),
    );
    click(&mut g, &c);
    assert!(has_record(&g));
    assert!(slot_of(&g, &c, Slot::Inventory(0)).is_none());
    let heard = records(&c.drain());
    assert_eq!(heard.len(), 1);
    assert!(heard[0].0, "playing");
    assert_eq!(g.analog_output(SPOT), Some(1), "disc 13 outputs 1");
    // An empty hand pops the disc back out and silences it.
    click(&mut g, &c);
    assert!(!has_record(&g));
    let heard = records(&c.drain());
    assert_eq!(heard.len(), 1);
    assert!(!heard[0].0, "stopped");
    assert_eq!(g.analog_output(SPOT), Some(0));
    assert!(!spawn_ids(&c.drain()).is_empty() || g.jukebox_state(SPOT).unwrap().record.is_none());
}

#[test]
fn a_song_ends_after_its_length_and_the_disc_stays() {
    let (mut g, mut c) = world();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(ItemStack::new(disc("pigstep"), 1)),
    );
    click(&mut g, &c);
    assert_eq!(g.analog_output(SPOT), Some(13));
    c.drain();
    // Jump the clock to the last tick instead of stepping 3000 times.
    if let Some(composter_world::BlockEntity::Jukebox(j)) = g.chunks.entity_mut(SPOT) {
        j.ticks_since_started = Some(149 * 20 + 20 - 1);
    }
    step(&mut g);
    assert!(g.jukebox_state(SPOT).unwrap().ticks_since_started.is_some());
    step(&mut g);
    step(&mut g);
    let j = g.jukebox_state(SPOT).unwrap();
    assert!(j.ticks_since_started.is_none(), "the song is over");
    assert!(j.record.is_some(), "the disc stays inside");
    assert_eq!(records(&c.drain()).iter().filter(|r| !r.0).count(), 1);
    assert!(has_record(&g));
}

#[test]
fn breaking_a_playing_jukebox_stops_the_song() {
    let (mut g, mut c) = world();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(ItemStack::new(disc("cat"), 1)),
    );
    click(&mut g, &c);
    c.drain();
    g.apply_block_changes(
        &[(SPOT, blocks::default_state("minecraft:air").unwrap())],
        ContainerFate::Drop,
    );
    step(&mut g);
    assert_eq!(records(&c.drain()).iter().filter(|r| !r.0).count(), 1);
}

#[test]
fn other_items_are_not_accepted() {
    let (mut g, c) = world();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(ItemStack::new(item_id("minecraft:stick"), 1)),
    );
    click(&mut g, &c);
    assert!(!has_record(&g));
    assert!(slot_of(&g, &c, Slot::Inventory(0)).is_some());
}

//! Note blocks: instrument by the block below, pitch, punching and the redstone trigger.

use composter_data::blocks;

use super::*;
use crate::game::tests::Client;
use crate::session::GameMode;

const NOTE: BlockPos = BlockPos::new(2, -60, 1);

fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    (g, c)
}

fn sounds(updates: Vec<ViewUpdate>) -> Vec<(String, f32, f32)> {
    updates
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::Sound {
                sound,
                volume,
                pitch,
                ..
            } if sound.contains("note_block") => Some((sound, volume, pitch)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_punch_plays_the_instrument_at_the_notes_pitch() {
    let (mut g, mut c) = world();
    g.set_block(
        NOTE,
        state(
            "minecraft:note_block",
            &[("instrument", "bell"), ("note", "24")],
        ),
    );
    c.drain();
    c.send(ClientAction::DigStart {
        pos: NOTE,
        face: Face::Up,
    });
    step(&mut g);
    let heard = sounds(c.drain());
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(heard[0].0.ends_with("block.note_block.bell"), "{heard:?}");
    assert!((heard[0].2 - 2.0).abs() < 1e-6, "two octaves up is pitch 2");
    assert!((heard[0].1 - 3.0).abs() < 1e-6);
}

#[test]
fn a_rising_redstone_signal_plays_once_and_sets_powered() {
    let (mut g, mut c) = world();
    g.set_block(
        NOTE,
        state(
            "minecraft:note_block",
            &[("instrument", "harp"), ("note", "12")],
        ),
    );
    step(&mut g);
    c.drain();
    g.apply_block_changes(
        &[(
            BlockPos::new(3, -60, 1),
            blocks::default_state("minecraft:redstone_block").unwrap(),
        )],
        crate::game::blocks::ContainerFate::Drop,
    );
    for _ in 0..3 {
        step(&mut g);
    }
    let heard = sounds(c.drain());
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!((heard[0].2 - 1.0).abs() < 1e-6, "note 12 is the base pitch");
    let now = g.block_at(NOTE).unwrap();
    assert!(blocks::properties(now).any(|p| p == ("powered", "true")));

    // Removing the power resets the flag without a sound.
    g.apply_block_changes(
        &[(BlockPos::new(3, -60, 1), BlockState::AIR)],
        crate::game::blocks::ContainerFate::Drop,
    );
    for _ in 0..3 {
        step(&mut g);
    }
    assert!(sounds(c.drain()).is_empty());
    let now = g.block_at(NOTE).unwrap();
    assert!(blocks::properties(now).any(|p| p == ("powered", "false")));
}

#[test]
fn decoration_updates_control_custom_head_sound_and_reject_invalid_or_stale_writes() {
    use composter_nbt::{Compound, Tag};
    let (mut g, mut c) = world();
    let at = Face::Up.offset(NOTE);
    let head = state("minecraft:player_head", &[]);
    let rotated = state("minecraft:player_head", &[("rotation", "4")]);
    g.set_block(NOTE, state("minecraft:note_block", &[("instrument", "custom_head"), ("note", "24")]));
    g.set_block(at, head);
    let args = |delta: Compound| {
        let mut bytes = Vec::new();
        composter_nbt::write_network(&Tag::Compound(delta), &mut bytes).unwrap();
        vec![
            at.x.to_string(), at.y.to_string(), at.z.to_string(), head.0.to_string(),
            rotated.0.to_string(), "false".into(), "false".into(), crate::game::structures::hex(&bytes),
        ]
    };
    for bad in [
        Compound::new().with("note_block_sound", "Bad Sound"),
        Compound::new().with("patterns", Tag::List(vec![])),
        Compound::new().with("profile", Tag::Compound(Compound::new().with("id", Tag::IntArray(vec![1])))),
        Compound::new().with("id", "minecraft:banner"),
    ] {
        assert!(g.ext_op("decoration_set", &args(bad)).is_none());
        assert_eq!(g.block_at(at), Some(head), "validate before rotating");
    }
    c.drain();
    g.note_block_attacked(NOTE);
    assert!(sounds(c.drain()).is_empty());
    let set = args(Compound::new().with("note_block_sound", "local:note_block.test"));
    assert!(g.ext_op("decoration_set", &set).is_some());
    assert_eq!(g.block_at(at), Some(rotated));
    g.note_block_attacked(NOTE);
    assert_eq!(sounds(c.drain()), vec![("local:note_block.test".into(), 3.0, 1.0)]);
    assert!(g.ext_op("decoration_set", &args(Compound::new().with("note_block_sound", Tag::Byte(0)))).is_some());
    g.note_block_attacked(NOTE);
    assert!(sounds(c.drain()).is_empty());
    let stone = state("minecraft:stone", &[]);
    g.set_block(at, stone);
    assert!(g.ext_op("decoration_set", &set).is_none());
    assert_eq!(g.block_at(at), Some(stone));
}

#[test]
fn the_block_below_picks_the_instrument() {
    let (mut g, _c) = world();
    g.set_block(
        BlockPos::new(2, -61, 1),
        blocks::default_state("minecraft:gold_block").unwrap(),
    );
    g.apply_block_changes(
        &[(NOTE, blocks::default_state("minecraft:note_block").unwrap())],
        crate::game::blocks::ContainerFate::Drop,
    );
    let now = g.block_at(NOTE).unwrap();
    // Placing through the cascade does not run the placement logic; the update does.
    g.apply_block_changes(
        &[(
            BlockPos::new(2, -61, 1),
            blocks::default_state("minecraft:hay_block").unwrap(),
        )],
        crate::game::blocks::ContainerFate::Drop,
    );
    let after = g.block_at(NOTE).unwrap();
    let instrument = |s: BlockState| {
        blocks::properties(s)
            .find(|(k, _)| *k == "instrument")
            .map(|(_, v)| v)
    };
    assert!(instrument(now).is_some());
    assert_eq!(instrument(after), Some("banjo"), "hay bale is the banjo");
}

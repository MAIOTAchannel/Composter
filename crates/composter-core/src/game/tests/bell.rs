//! Bells: proper hits, the ring event and the redstone trigger.

use composter_data::blocks;

use super::*;
use crate::game::blocks::ContainerFate;
use crate::session::GameMode;

const SPOT: BlockPos = BlockPos::new(3, -60, 0);

fn bell(attachment: &str, facing: &str) -> BlockState {
    blocks::state_from_properties(
        "minecraft:bell",
        &[
            ("attachment", attachment),
            ("facing", facing),
            ("powered", "false"),
        ],
    )
    .expect("bell")
}

fn world(state: BlockState) -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    g.set_block(SPOT, state);
    c.drain();
    (g, c)
}

fn hit(g: &mut Game, c: &Client, face: Face, y: f32) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: SPOT,
        face,
        cursor: [0.5, y, 0.5],
    });
    step(g);
}

fn rings(updates: &[ViewUpdate]) -> Vec<u8> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::BlockEvent { kind: 1, data, .. } => Some(*data),
            _ => None,
        })
        .collect()
}

#[test]
fn a_floor_bell_rings_when_hit_along_its_axis() {
    let (mut g, mut c) = world(bell("floor", "north"));
    hit(&mut g, &c, Face::North, 0.5);
    let heard = c.drain();
    assert_eq!(rings(&heard), vec![2], "direction north");
    assert!(heard.iter().any(
        |u| matches!(u, ViewUpdate::Sound { sound, .. } if sound.ends_with("block.bell.use"))
    ));
}

#[test]
fn hits_across_the_axis_from_above_or_over_the_top_do_not_ring() {
    let (mut g, mut c) = world(bell("floor", "north"));
    hit(&mut g, &c, Face::East, 0.5);
    hit(&mut g, &c, Face::Up, 0.5);
    hit(&mut g, &c, Face::North, 0.9);
    assert!(rings(&c.drain()).is_empty());
}

#[test]
fn a_wall_bell_rings_across_its_axis_and_a_ceiling_bell_from_any_side() {
    let (mut g, mut c) = world(bell("single_wall", "north"));
    hit(&mut g, &c, Face::East, 0.5);
    assert_eq!(rings(&c.drain()), vec![5]);
    hit(&mut g, &c, Face::North, 0.5);
    assert!(rings(&c.drain()).is_empty());
    let (mut g, mut c) = world(bell("ceiling", "north"));
    hit(&mut g, &c, Face::West, 0.5);
    assert_eq!(rings(&c.drain()), vec![4]);
}

#[test]
fn a_rising_redstone_signal_rings_the_bell_once() {
    let (mut g, mut c) = world(bell("floor", "east"));
    g.apply_block_changes(
        &[(
            BlockPos::new(3, -60, 1),
            blocks::default_state("minecraft:redstone_block").unwrap(),
        )],
        ContainerFate::Drop,
    );
    step(&mut g);
    assert_eq!(rings(&c.drain()), vec![5], "rung in the bell's facing");
    step(&mut g);
    assert!(rings(&c.drain()).is_empty(), "no repeat while powered");
}

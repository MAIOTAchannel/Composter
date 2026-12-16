//! The hot block events as occurrences: `piston`, `block_redstone` and `block_physics`, and the
//! `interest` mask that keeps them from being built when nobody listens.
//!
//! Flat world: `ABOVE` is the first air layer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::extension::{CoreApi, Event, Extension};

/// What a scripted extension saw: `(kind, nums)` of each occurrence.
type Seen = Arc<Mutex<Vec<(&'static str, Vec<f64>)>>>;

fn east(name: &str) -> BlockState {
    with(state(name), &[("facing", "east")])
}

fn api(g: &mut Game, pos: BlockPos, state: BlockState) {
    g.api_set_block(pos, state);
    g.run_piston_events();
}

fn finish_stroke(g: &mut Game) {
    for _ in 0..3 {
        step(g);
    }
}

/// An extension that records every occurrence of `kinds` and lets `decide` change it.
fn watching(
    kinds: &'static [&'static str],
    decide: impl Fn(&'static str, &mut Vec<f64>, &mut Vec<Option<ItemStack>>) -> bool + Send + 'static,
) -> (Game, Seen, Client) {
    let seen: Seen = Arc::default();
    let sink = Arc::clone(&seen);
    let (mut g, _log) = scripted(move |_, event| {
        if let Event::Occurrence {
            kind,
            nums,
            stacks,
            cancelled,
            ..
        } = event
            && kinds.contains(kind)
        {
            sink.lock().unwrap().push((*kind, nums.clone()));
            if decide(kind, nums, stacks) {
                *cancelled = true;
            }
        }
    });
    let alice = loaded(&mut g, "alice", 2);
    (g, seen, alice)
}

fn power() -> BlockState {
    state("minecraft:redstone_block")
}

#[test]
fn a_cancelled_piston_extension_leaves_the_piston_and_its_blocks_alone() {
    let veto = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&veto);
    let (mut g, seen, _alice) = watching(&["piston"], move |_, _, _| flag.load(Ordering::SeqCst));
    let base = ABOVE;
    let front = Face::East.offset(base);
    let source = Face::West.offset(base);
    api(&mut g, base, east("minecraft:piston"));
    api(&mut g, front, stone());
    api(&mut g, source, power());
    finish_stroke(&mut g);
    assert_eq!(g.block_at(base), Some(east("minecraft:piston")), "still retracted");
    assert_eq!(g.block_at(front), Some(stone()));
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        // dimension, piston x y z, facing (east = 5), extending, one block: the stone.
        assert_eq!(
            seen[0].1,
            vec![
                0.0,
                f64::from(base.x),
                f64::from(base.y),
                f64::from(base.z),
                5.0,
                1.0,
                1.0,
                f64::from(front.x),
                f64::from(front.y),
                f64::from(front.z),
            ]
        );
    }
    // Asked again by the next update of its neighbourhood, a piston that is let go moves.
    veto.store(false, Ordering::SeqCst);
    api(&mut g, source, BlockState::AIR);
    api(&mut g, source, power());
    finish_stroke(&mut g);
    assert!(has(g.block_at(base).unwrap(), "extended", "true"));
    assert_eq!(g.block_at(Face::East.offset(front)), Some(stone()));
}

#[test]
fn a_cancelled_retraction_keeps_the_piston_extended() {
    let veto = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&veto);
    let (mut g, seen, _alice) = watching(&["piston"], move |_, nums, _| {
        nums[5] == 0.0 && flag.load(Ordering::SeqCst)
    });
    let base = ABOVE;
    let source = Face::West.offset(base);
    api(&mut g, base, east("minecraft:piston"));
    api(&mut g, source, power());
    finish_stroke(&mut g);
    assert!(has(g.block_at(base).unwrap(), "extended", "true"));
    veto.store(true, Ordering::SeqCst);
    api(&mut g, source, BlockState::AIR);
    finish_stroke(&mut g);
    assert!(has(g.block_at(base).unwrap(), "extended", "true"), "retraction vetoed");
    assert_eq!(name_of(&g, Face::East.offset(base)), "minecraft:piston_head");
    let seen = seen.lock().unwrap();
    let retract = seen.iter().find(|(_, n)| n[5] == 0.0).expect("the retraction was announced");
    assert_eq!(retract.1[4], 5.0, "a retraction reports the facing too");
    assert_eq!(retract.1[6], 0.0, "a plain piston pulls nothing");
}

#[test]
fn a_cancelled_sticky_pull_retracts_the_head_but_leaves_the_block() {
    let veto = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&veto);
    let (mut g, seen, _alice) = watching(&["piston"], move |_, nums, _| {
        nums[5] == 0.0 && flag.load(Ordering::SeqCst)
    });
    let base = ABOVE;
    let front = Face::East.offset(base);
    let end = Face::East.offset(front);
    let source = Face::West.offset(base);
    api(&mut g, base, east("minecraft:sticky_piston"));
    api(&mut g, front, stone());
    api(&mut g, source, power());
    finish_stroke(&mut g);
    assert_eq!(g.block_at(end), Some(stone()));
    veto.store(true, Ordering::SeqCst);
    api(&mut g, source, BlockState::AIR);
    finish_stroke(&mut g);
    assert!(has(g.block_at(base).unwrap(), "extended", "false"));
    assert!(is_air(&g, front), "the head is gone");
    assert_eq!(g.block_at(end), Some(stone()), "the block was not pulled");
    let seen = seen.lock().unwrap();
    let retract = seen.iter().find(|(_, n)| n[5] == 0.0).unwrap();
    assert_eq!(retract.1[6], 1.0, "the pulled block is listed");
    assert_eq!(&retract.1[7..10], &[f64::from(end.x), f64::from(end.y), f64::from(end.z)]);
}

#[test]
fn the_event_lists_blocks_in_vanilla_resolver_order() {
    let (mut g, seen, _alice) = watching(&["piston"], |_, _, _| false);
    // Up in the air: a slime block would also stick to the ground below it.
    let base = BlockPos::new(3, -58, 0);
    let source = Face::West.offset(base);
    let front = Face::East.offset(base);
    let line: Vec<BlockPos> = (1..=3).map(|i| BlockPos::new(base.x + i, base.y, base.z)).collect();
    api(&mut g, base, east("minecraft:piston"));
    // A slime block with a stone hanging on its north side and one in front of it.
    api(&mut g, line[0], state("minecraft:slime_block"));
    api(&mut g, line[1], stone());
    let branch = Face::North.offset(line[0]);
    api(&mut g, branch, stone());
    api(&mut g, source, power());
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let listed: Vec<BlockPos> = seen[0].1[7..]
        .chunks(3)
        .map(|c| BlockPos::new(c[0] as i32, c[1] as i32, c[2] as i32))
        .collect();
    // `PistonStructureResolver`: the line first (nearest first), then the sticky block's branch.
    assert_eq!(listed, vec![front, line[1], branch]);
}

#[test]
fn redstone_wire_power_can_be_changed_and_lamps_and_levers_can_be_vetoed() {
    // A wire next to a redstone block is 15; the plugin makes it 7.
    let (mut g, seen, _alice) = watching(&["block_redstone"], |_, nums, _| {
        if nums[5] == 15.0 {
            nums[5] = 7.0;
        }
        false
    });
    let wire = ABOVE;
    api(&mut g, wire, state("minecraft:redstone_wire"));
    api(&mut g, Face::East.offset(wire), power());
    step(&mut g);
    let at = g.block_at(wire).unwrap();
    assert!(has(at, "power", "7"), "the plugin's current was applied");
    let seen = seen.lock().unwrap();
    assert!(
        seen.iter().any(|(_, n)| n[1] == f64::from(wire.x) && n[4] == 0.0 && n[5] == 15.0),
        "{seen:?}"
    );
}

#[test]
fn a_lamp_stays_dark_while_the_plugin_refuses_the_current() {
    let veto = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&veto);
    let (mut g, seen, _alice) = watching(&["block_redstone"], move |_, nums, _| {
        if flag.load(Ordering::SeqCst) {
            nums[5] = nums[4];
        }
        false
    });
    let lamp = ABOVE;
    let source = Face::East.offset(lamp);
    api(&mut g, lamp, state("minecraft:redstone_lamp"));
    api(&mut g, source, power());
    step(&mut g);
    assert!(has(g.block_at(lamp).unwrap(), "lit", "false"));
    {
        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|(_, n)| n[4] == 0.0 && n[5] == 15.0));
    }
    veto.store(false, Ordering::SeqCst);
    api(&mut g, source, BlockState::AIR);
    api(&mut g, source, power());
    step(&mut g);
    assert!(has(g.block_at(lamp).unwrap(), "lit", "true"));
}

#[test]
fn cancelling_block_physics_stops_the_neighbour_update() {
    let veto = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&veto);
    let (mut g, seen, _alice) = watching(&["block_physics"], move |_, nums, _| {
        flag.load(Ordering::SeqCst) && nums[4] != 0.0 && nums[1] == 3.0
    });
    let lamp = ABOVE;
    let source = Face::East.offset(lamp);
    api(&mut g, lamp, state("minecraft:redstone_lamp"));
    api(&mut g, source, power());
    step(&mut g);
    assert!(has(g.block_at(lamp).unwrap(), "lit", "false"), "the update never ran");
    {
        let seen = seen.lock().unwrap();
        // dimension, block x y z, its state, the changed neighbour x y z.
        let lamp_event = seen
            .iter()
            .find(|(_, n)| n[1] == f64::from(lamp.x) && n[2] == f64::from(lamp.y) && n[5] == f64::from(source.x))
            .expect("the lamp was told");
        assert_eq!(&lamp_event.1[5..8], &[f64::from(source.x), f64::from(source.y), f64::from(source.z)]);
        assert_eq!(lamp_event.1[4], f64::from(state("minecraft:redstone_lamp").0));
    }
    veto.store(false, Ordering::SeqCst);
    api(&mut g, source, BlockState::AIR);
    api(&mut g, source, power());
    step(&mut g);
    assert!(has(g.block_at(lamp).unwrap(), "lit", "true"));
}

#[test]
fn a_cancelled_lever_use_keeps_the_lever_off() {
    let veto = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&veto);
    let (mut g, seen, alice) = watching(&["block_redstone"], move |_, nums, _| {
        if flag.load(Ordering::SeqCst) {
            nums[5] = nums[4];
        }
        false
    });
    set_mode(&mut g, &alice, GameMode::Survival);
    let lever = with(state("minecraft:lever"), &[("face", "floor"), ("facing", "north")]);
    api(&mut g, ABOVE, lever);
    use_on(&alice, ABOVE, Face::Up);
    step(&mut g);
    assert!(has(g.block_at(ABOVE).unwrap(), "powered", "false"));
    assert!(seen.lock().unwrap().iter().any(|(_, n)| n[4] == 0.0 && n[5] == 15.0));
    veto.store(false, Ordering::SeqCst);
    use_on(&alice, ABOVE, Face::Up);
    step(&mut g);
    assert!(has(g.block_at(ABOVE).unwrap(), "powered", "true"));
}

/// An extension with no interest in the hot events, which counts what reaches it.
struct Quiet(Arc<Mutex<Vec<String>>>);

impl Extension for Quiet {
    fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
        if let Event::Occurrence { kind, .. } = event {
            self.0.lock().unwrap().push((*kind).to_owned());
        }
    }

    fn interest(&self) -> u32 {
        0
    }
}

#[test]
fn without_interest_no_hot_event_is_built_and_the_world_behaves_the_same() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mut g = game(4, 4);
    g.set_extension(Some(Box::new(Quiet(Arc::clone(&heard)))));
    g.start_extension();
    let _alice = loaded(&mut g, "alice", 2);
    let base = ABOVE;
    let source = Face::West.offset(base);
    let lamp = BlockPos::new(base.x, base.y, base.z + 3);
    api(&mut g, lamp, state("minecraft:redstone_lamp"));
    api(&mut g, Face::East.offset(lamp), power());
    api(&mut g, base, east("minecraft:piston"));
    api(&mut g, source, power());
    finish_stroke(&mut g);
    assert!(has(g.block_at(base).unwrap(), "extended", "true"));
    assert!(has(g.block_at(lamp).unwrap(), "lit", "true"));
    let heard = heard.lock().unwrap();
    for kind in ["piston", "block_physics", "block_redstone", "block_drop_items"] {
        assert!(!heard.iter().any(|k| k == kind), "{kind} was built without a listener: {heard:?}");
    }
}

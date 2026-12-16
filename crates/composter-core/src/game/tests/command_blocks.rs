//! Command blocks: redstone triggering, the three modes, conditional blocks, the output, the
//! comparator, the permission level and the edit screen.

use composter_blocks::redstone::SignalView;
use composter_data::blocks;
use composter_world::{BlockEntity, CommandBlock, Component};

use super::*;
use crate::game::blocks::ContainerFate;
use crate::session::GameMode;

const AT: BlockPos = BlockPos::new(3, -60, 0);
/// Where the test commands put gold.
const GOLD: &str = "setblock 9 -60 9 minecraft:gold_block";
const GOLD_AT: BlockPos = BlockPos::new(9, -60, 9);

fn state(name: &str, facing: &str, conditional: bool) -> BlockState {
    blocks::state_from_properties(
        name,
        &[
            ("facing", facing),
            ("conditional", if conditional { "true" } else { "false" }),
        ],
    )
    .expect("command block state")
}

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Creative);
    c.drain();
    (g, c)
}

fn put(g: &mut Game, pos: BlockPos, name: &str, facing: &str, conditional: bool, command: &str) {
    g.set_block(pos, state(name, facing, conditional));
    g.chunks.ensure_data_entity(pos);
    block(g, pos).command = command.to_owned();
}

fn block(g: &mut Game, pos: BlockPos) -> &mut CommandBlock {
    match g.chunks.entity_mut(pos) {
        Some(BlockEntity::CommandBlock(b)) => b,
        other => panic!("no command block at {pos:?}: {other:?}"),
    }
}

fn read(g: &Game, pos: BlockPos) -> CommandBlock {
    match g.chunks.entity(pos) {
        Some(BlockEntity::CommandBlock(b)) => (**b).clone(),
        other => panic!("no command block at {pos:?}: {other:?}"),
    }
}

fn power(g: &mut Game, pos: BlockPos, on: bool) {
    let state = if on {
        blocks::default_state("minecraft:redstone_block").unwrap()
    } else {
        BlockState::AIR
    };
    g.apply_block_changes(&[(pos, state)], ContainerFate::Drop);
}

fn steps(g: &mut Game, n: usize) {
    for _ in 0..n {
        step(g);
    }
}

fn is_gold(g: &Game) -> bool {
    g.block_at(GOLD_AT) == blocks::default_state("minecraft:gold_block")
}

fn clear_gold(g: &mut Game) {
    g.apply_block_changes(&[(GOLD_AT, BlockState::AIR)], ContainerFate::Drop);
}

fn op_player(g: &mut Game, c: &Client) {
    let name = player(g, c).profile.name.clone();
    CoreApi::set_op(g, c.uuid, &name, true);
}

#[test]
fn an_impulse_block_runs_once_on_a_rising_edge() {
    let (mut g, _c) = world();
    put(&mut g, AT, "minecraft:command_block", "east", false, GOLD);
    steps(&mut g, 2);
    assert!(!is_gold(&g), "no power, no run");
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    assert!(is_gold(&g));
    let b = read(&g, AT);
    assert!(b.powered);
    assert_eq!(b.success_count, 1);
    let out = b.last_output.expect("tracked output").text();
    assert!(out.starts_with('[') && out.contains("Changed the block at "), "{out}");
    clear_gold(&mut g);
    steps(&mut g, 4);
    assert!(!is_gold(&g), "no repeat while the power stays");
    power(&mut g, BlockPos::new(3, -60, 1), false);
    steps(&mut g, 2);
    assert!(!read(&g, AT).powered);
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    assert!(is_gold(&g), "runs again on the next edge");
}

#[test]
fn command_blocks_work_off_runs_nothing() {
    let (mut g, _c) = world();
    g.run_core_command(CommandSource::Console, "gamerule command_blocks_work false");
    put(&mut g, AT, "minecraft:command_block", "east", false, GOLD);
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    assert!(!is_gold(&g));
    assert_eq!(read(&g, AT).success_count, 0);
    g.run_core_command(CommandSource::Console, "gamerule command_blocks_work true");
    power(&mut g, BlockPos::new(3, -60, 1), false);
    steps(&mut g, 2);
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    assert!(is_gold(&g));
}

#[test]
fn a_repeating_block_runs_every_tick_while_powered() {
    let (mut g, _c) = world();
    put(
        &mut g,
        AT,
        "minecraft:repeating_command_block",
        "east",
        false,
        GOLD,
    );
    block(&mut g, AT).auto = false;
    steps(&mut g, 3);
    assert!(!is_gold(&g), "idle without power");
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    assert!(is_gold(&g));
    let first = read(&g, AT).last_execution;
    steps(&mut g, 1);
    let second = read(&g, AT).last_execution;
    steps(&mut g, 1);
    let third = read(&g, AT).last_execution;
    assert_eq!((second - first, third - second), (1, 1));
}

#[test]
fn an_always_active_repeating_block_needs_no_power() {
    let (mut g, _c) = world();
    put(
        &mut g,
        AT,
        "minecraft:repeating_command_block",
        "east",
        false,
        GOLD,
    );
    block(&mut g, AT).auto = true;
    g.schedule_circuit_tick(AT, 1);
    steps(&mut g, 3);
    assert!(is_gold(&g));
}

#[test]
fn a_chain_runs_after_its_head_and_a_conditional_block_follows_the_success() {
    let (mut g, _c) = world();
    // impulse (3) -> chain (4) -> conditional chain (5) -> chain (6), all facing east.
    put(&mut g, AT, "minecraft:command_block", "east", false, GOLD);
    put(
        &mut g,
        BlockPos::new(4, -60, 0),
        "minecraft:chain_command_block",
        "east",
        false,
        "setblock 9 -60 10 minecraft:gold_block",
    );
    // Fails: an unknown block.
    put(
        &mut g,
        BlockPos::new(5, -60, 0),
        "minecraft:chain_command_block",
        "east",
        false,
        "setblock 9 -60 11 minecraft:no_such_block",
    );
    put(
        &mut g,
        BlockPos::new(6, -60, 0),
        "minecraft:chain_command_block",
        "east",
        true,
        "setblock 9 -60 12 minecraft:gold_block",
    );
    // The last chain block runs whether or not the one before it did.
    put(
        &mut g,
        BlockPos::new(7, -60, 0),
        "minecraft:chain_command_block",
        "east",
        false,
        "setblock 9 -60 13 minecraft:gold_block",
    );
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    let gold = blocks::default_state("minecraft:gold_block");
    assert!(is_gold(&g));
    assert_eq!(g.block_at(BlockPos::new(9, -60, 10)), gold);
    assert_eq!(read(&g, BlockPos::new(5, -60, 0)).success_count, 0);
    assert_ne!(g.block_at(BlockPos::new(9, -60, 11)), gold);
    assert_eq!(
        read(&g, BlockPos::new(6, -60, 0)).success_count,
        0,
        "the conditional block after a failure does not run"
    );
    assert_ne!(g.block_at(BlockPos::new(9, -60, 12)), gold);
    assert_eq!(g.block_at(BlockPos::new(9, -60, 13)), gold);
}

#[test]
fn the_chain_length_is_limited_by_the_gamerule() {
    let (mut g, _c) = world();
    g.run_core_command(
        CommandSource::Console,
        "gamerule max_command_sequence_length 2",
    );
    put(&mut g, AT, "minecraft:command_block", "east", false, GOLD);
    for (i, z) in [10, 11, 12].into_iter().enumerate() {
        put(
            &mut g,
            BlockPos::new(4 + i as i32, -60, 0),
            "minecraft:chain_command_block",
            "east",
            false,
            &format!("setblock 9 -60 {z} minecraft:gold_block"),
        );
    }
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    let gold = blocks::default_state("minecraft:gold_block");
    assert_eq!(g.block_at(BlockPos::new(9, -60, 10)), gold);
    assert_eq!(g.block_at(BlockPos::new(9, -60, 11)), gold);
    assert_ne!(
        g.block_at(BlockPos::new(9, -60, 12)),
        gold,
        "the third chain block is beyond the limit"
    );
}

#[test]
fn a_comparator_reads_the_success_count() {
    let (mut g, _c) = world();
    put(&mut g, AT, "minecraft:command_block", "east", false, GOLD);
    assert_eq!(g.analog_output(AT), Some(0));
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    assert_eq!(g.analog_output(AT), Some(1));
}

#[test]
fn a_command_block_has_permission_level_two() {
    let (mut g, _c) = world();
    put(&mut g, AT, "minecraft:command_block", "east", false, "stop");
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    let b = read(&g, AT);
    assert_eq!(b.success_count, 0, "stop is a level 4 command");
    assert!(!g.shutdown_requested, "the server keeps running");
}

#[test]
fn the_output_is_kept_only_while_tracking_and_the_block_is_named() {
    let (mut g, _c) = world();
    put(&mut g, AT, "minecraft:command_block", "east", false, GOLD);
    block(&mut g, AT).track_output = false;
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    let b = read(&g, AT);
    assert!(is_gold(&g));
    assert_eq!(b.success_count, 1);
    assert_eq!(b.last_output, None);
}

#[test]
fn operators_hear_the_block_while_command_block_output_is_on() {
    let (mut g, mut c) = world();
    op_player(&mut g, &c);
    put(
        &mut g,
        AT,
        "minecraft:command_block",
        "east",
        false,
        "bossbar add test:x X",
    );
    block(&mut g, AT).custom_name = Some(Component::plain("Dispatcher"));
    c.drain();
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    let heard = messages(&c.drain());
    assert!(
        heard.iter().any(|m| m.starts_with("[Dispatcher: ")),
        "{heard:?}"
    );
    g.run_core_command(CommandSource::Console, "gamerule command_block_output false");
    power(&mut g, BlockPos::new(3, -60, 1), false);
    steps(&mut g, 2);
    g.run_core_command(CommandSource::Console, "bossbar remove test:x");
    c.drain();
    power(&mut g, BlockPos::new(3, -60, 1), true);
    steps(&mut g, 3);
    assert!(
        !messages(&c.drain())
            .iter()
            .any(|m| m.starts_with("[Dispatcher: ")),
        "silenced by the rule"
    );
}

#[test]
fn only_a_creative_operator_edits_a_command_block() {
    let (mut g, mut c) = world();
    put(&mut g, AT, "minecraft:command_block", "east", false, "");
    let edit = |mode| ClientAction::SetCommandBlock {
        pos: AT,
        command: GOLD.to_owned(),
        mode,
        track_output: true,
        conditional: false,
        automatic: false,
    };
    c.send(edit(2));
    step(&mut g);
    assert_eq!(read(&g, AT).command, "", "not an operator");
    assert!(
        messages(&c.drain())
            .iter()
            .any(|m| m == "Must be an opped player in creative mode")
    );
    op_player(&mut g, &c);
    c.send(edit(1));
    step(&mut g);
    assert_eq!(read(&g, AT).command, GOLD);
    assert_eq!(
        blocks::name(g.block_at(AT).unwrap()),
        Some("minecraft:repeating_command_block"),
        "the mode picks the block"
    );
    assert!(
        messages(&c.drain())
            .iter()
            .any(|m| m == &format!("Command set: {GOLD}"))
    );
}

#[test]
fn right_clicking_sends_the_block_entity_to_a_creative_operator() {
    let (mut g, mut c) = world();
    put(&mut g, AT, "minecraft:command_block", "east", false, GOLD);
    c.drain();
    let click = |c: &Client| {
        c.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: AT,
            face: Face::Up,
            cursor: [0.5, 1.0, 0.5],
        });
    };
    click(&c);
    step(&mut g);
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::BlockEntity { pos, .. } if *pos == AT)),
        "not an operator"
    );
    op_player(&mut g, &c);
    click(&c);
    step(&mut g);
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::BlockEntity { pos, .. } if *pos == AT))
    );
}

#[test]
fn game_master_blocks_only_break_for_a_creative_operator() {
    let (mut g, c) = world();
    put(&mut g, AT, "minecraft:command_block", "east", false, GOLD);
    let dig = |g: &mut Game| {
        c.send(ClientAction::DigStart {
            pos: AT,
            face: Face::Up,
        });
        step(g);
    };
    dig(&mut g);
    assert!(g.block_at(AT).is_some_and(|s| !s.is_air()), "not an operator");
    op_player(&mut g, &c);
    dig(&mut g);
    assert!(g.block_at(AT).is_some_and(|s| s.is_air()));
}

#[test]
fn repeating_and_chain_blocks_are_created_always_active() {
    let (mut g, _c) = world();
    put(&mut g, AT, "minecraft:command_block", "east", false, "");
    assert!(!read(&g, AT).auto);
    let chain = BlockPos::new(4, -60, 0);
    put(&mut g, chain, "minecraft:chain_command_block", "east", false, "");
    assert!(read(&g, chain).auto);
}

#[test]
fn the_edit_packet_is_decoded_for_java_modes() {
    // Mode ordinals: 0 chain, 1 repeating, 2 impulse (`CommandBlockEntity.Mode`).
    let (mut g, c) = world();
    op_player(&mut g, &c);
    put(&mut g, AT, "minecraft:command_block", "east", false, "");
    c.send(ClientAction::SetCommandBlock {
        pos: AT,
        command: "say x".into(),
        mode: 0,
        track_output: false,
        conditional: true,
        automatic: true,
    });
    step(&mut g);
    let b = read(&g, AT);
    assert!(b.auto && !b.track_output);
    let s = g.block_at(AT).unwrap();
    assert_eq!(blocks::name(s), Some("minecraft:chain_command_block"));
    assert!(blocks::properties(s).any(|p| p == ("conditional", "true")));
    assert!(blocks::properties(s).any(|p| p == ("facing", "east")));
}

#[test]
fn a_block_counts_successful_forks_not_the_result_or_the_last_branch() {
    let (mut g, _c) = world();
    let _second = loaded(&mut g, "bob", 2);
    let power_at = BlockPos::new(3, -60, 1);
    put(&mut g, AT, "minecraft:command_block", "east", false, "");
    for (command, count) in [
        ("execute as @a run return 0", 2),
        ("execute as @a run execute as @a run return 7", 4),
        ("execute as @a run return fail", 0),
        ("execute as @a if entity @s[name=alice] run return 9", 1),
        ("execute if entity @a", 1),
        ("execute as @s run return 1", 0),
        ("execute as @p run return 0", 1),
        ("return 0", 1),
    ] {
        block(&mut g, AT).command = command.to_owned();
        block(&mut g, AT).track_output = false;
        power(&mut g, power_at, true);
        steps(&mut g, 3);
        assert_eq!(read(&g, AT).success_count, count, "{command}");
        assert!(read(&g, AT).last_output.is_none());
        power(&mut g, power_at, false);
        steps(&mut g, 2);
    }
}

#[test]
fn local_setblock_uses_the_block_center_and_facing_not_the_nearest_player() {
    for (facing, dx, dz) in [
        ("east", 1, 0), ("west", -1, 0), ("north", 0, -1),
        ("south", 0, 1), ("up", 1, 0), ("down", 1, 0),
    ] {
        let (mut g, _c) = world();
        put(&mut g, AT, "minecraft:command_block", facing, false, "setblock ^ ^ ^1 gold_block");
        power(&mut g, BlockPos::new(AT.x, AT.y + 1, AT.z), true);
        steps(&mut g, 3);
        assert_eq!(read(&g, AT).success_count, 1, "{facing}");
        assert_eq!(
            g.block_at(BlockPos::new(AT.x + dx, AT.y, AT.z + dz)),
            blocks::default_state("minecraft:gold_block"),
            "{facing}"
        );
    }
}

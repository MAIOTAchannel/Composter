//! Block-tick / redstone oracle driver (observation only): replays
//! `docs/parity/interactions/tick-scenarios.tsv` (see `gen_ticks.py`) through the console commands
//! and the block-use path of the core, one game tick at a time, and writes every non-air block
//! state of each scenario box after each tick, in the format of `TickOracle.java`.
//! Enabled by `COMPOSTER_TICK_SCENARIOS` (input) and `COMPOSTER_TICK_OUT` (output); otherwise a no-op.

use std::fmt::Write as _;

use composter_data::{blocks, items};

use super::*;

const ORIGIN: BlockPos = BlockPos::new(2, -40, 2);

fn rel(xyz: &str) -> BlockPos {
    let v: Vec<i32> = xyz.split(',').map(|n| n.trim().parse().unwrap()).collect();
    BlockPos::new(ORIGIN.x + v[0], ORIGIN.y + v[1], ORIGIN.z + v[2])
}

fn abs(p: BlockPos) -> String {
    format!("{} {} {}", p.x, p.y, p.z)
}

fn serialize(state: BlockState) -> String {
    let mut props: Vec<(&str, &str)> = blocks::properties(state).collect();
    props.sort();
    let name = blocks::name(state).unwrap_or("?");
    if props.is_empty() {
        return name.to_string();
    }
    let inner: Vec<String> = props.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{name}[{}]", inner.join(","))
}

fn snapshot(g: &Game, w: i32, h: i32, d: i32) -> String {
    let mut cells = Vec::new();
    for y in 0..h {
        for z in 0..d {
            for x in 0..w {
                let pos = BlockPos::new(ORIGIN.x + x, ORIGIN.y + y, ORIGIN.z + z);
                let Some(state) = g.block_at(pos).filter(|s| !s.is_air()) else {
                    continue;
                };
                let mut cell = format!("{x},{y},{z}={}", serialize(state));
                if let Some((slots, _)) = g.chunks.container(pos) {
                    let items: Vec<String> = slots
                        .iter()
                        .enumerate()
                        .filter_map(|(i, s)| {
                            let s = s.as_ref()?;
                            let name = items::name(s.item)?;
                            Some(format!(
                                "{i}:{}*{}",
                                name.strip_prefix("minecraft:").unwrap_or(name),
                                s.count
                            ))
                        })
                        .collect();
                    if !items.is_empty() {
                        let _ = write!(cell, "{{{}}}", items.join(","));
                    }
                }
                cells.push(cell);
            }
        }
    }
    if cells.is_empty() {
        "-".into()
    } else {
        cells.join(" ")
    }
}

fn face(name: &str) -> Face {
    match name {
        "up" => Face::Up,
        "down" => Face::Down,
        "north" => Face::North,
        "south" => Face::South,
        "west" => Face::West,
        "east" => Face::East,
        _ => panic!("face {name}"),
    }
}

fn cursor(f: Face) -> [f32; 3] {
    let o = f.offset(BlockPos::new(0, 0, 0));
    [
        0.5 + 0.5 * o.x as f32,
        0.5 + 0.5 * o.y as f32,
        0.5 + 0.5 * o.z as f32,
    ]
}

/// The player stands two blocks above a block it uses (within reach), and otherwise outside the box.
fn near(g: &mut Game, c: &Client, pos: BlockPos) {
    player_mut(g, c).position = Position {
        x: f64::from(pos.x) + 0.5,
        y: f64::from(pos.y) + 2.0,
        z: f64::from(pos.z) + 0.5,
    };
}

fn away(g: &mut Game, c: &Client) {
    player_mut(g, c).position = Position {
        x: f64::from(ORIGIN.x) - 3.5,
        y: f64::from(ORIGIN.y),
        z: f64::from(ORIGIN.z) - 3.5,
    };
}

fn run_scenario(id: &str, size: &str, steps: &str, out: &mut String) {
    let dims: Vec<i32> = size.split(',').map(|n| n.parse().unwrap()).collect();
    let (w, h, d) = (dims[0], dims[1], dims[2]);
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "audit", 4);
    set_mode(&mut g, &c, GameMode::Creative);
    for rule in [
        "random_tick_speed 0",
        "advance_time false",
        "advance_weather false",
        "fire_spread_radius_around_player 0",
        "spawn_mobs false",
        "spawn_monsters false",
        "mob_griefing false",
    ] {
        g.console_command(&format!("gamerule {rule}"));
    }
    g.console_command("time set 6000");
    g.console_command("weather clear");
    away(&mut g, &c);
    for _ in 0..3 {
        step(&mut g);
    }
    // Both sides start at a game time divisible by 20 (daylight detectors update on those).
    while !g.world.age.is_multiple_of(20) {
        step(&mut g);
    }
    c.drain();
    let i = index_of(&g, &c);
    let mut tick = 0;
    for step_spec in steps.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(n) = step_spec.strip_prefix("t*") {
            for _ in 0..n.parse::<u32>().unwrap() {
                step(&mut g);
                c.drain();
                tick += 1;
                let _ = writeln!(out, "{id}\t{tick}\t{}", snapshot(&g, w, h, d));
            }
        } else if let Some(at) = step_spec.strip_prefix("use@") {
            give(&mut g, &c, Slot::Inventory(0), None);
            near(&mut g, &c, rel(at));
            g.use_item_on(i, Hand::Main, rel(at), Face::Up, cursor(Face::Up));
            away(&mut g, &c);
        } else if let Some(rest) = step_spec.strip_prefix("place@") {
            let (at, item) = rest.split_once('=').unwrap();
            let (at, f) = at.split_once('^').unwrap();
            give(
                &mut g,
                &c,
                Slot::Inventory(0),
                some_stack(&format!("minecraft:{item}"), 1),
            );
            let f = face(f);
            near(&mut g, &c, rel(at));
            g.use_item_on(i, Hand::Main, rel(at), f, cursor(f));
            away(&mut g, &c);
            give(&mut g, &c, Slot::Inventory(0), None);
        } else if let Some((at, rest)) = step_spec.split_once('#') {
            let (slot, spec) = rest.split_once('=').unwrap();
            let (item, count) = spec.split_once('*').unwrap();
            g.console_command(&format!(
                "item replace block {} container.{slot} with minecraft:{item} {count}",
                abs(rel(at))
            ));
        } else {
            let (at, state) = step_spec.split_once('=').unwrap();
            if let Some((a, b)) = at.split_once("..") {
                g.console_command(&format!(
                    "fill {} {} minecraft:{state}",
                    abs(rel(a)),
                    abs(rel(b))
                ));
            } else {
                g.console_command(&format!("setblock {} minecraft:{state}", abs(rel(at))));
            }
        }
    }
}

#[test]
fn tick_oracle() {
    let (Ok(input), Ok(output)) = (
        std::env::var("COMPOSTER_TICK_SCENARIOS"),
        std::env::var("COMPOSTER_TICK_OUT"),
    ) else {
        return;
    };
    let only = std::env::var("COMPOSTER_TICK_ONLY").ok();
    let mut out = String::from("id\ttick\tblocks\n");
    for line in std::fs::read_to_string(input).unwrap().lines() {
        if line.is_empty() || line.starts_with("id\t") || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        if only.as_deref().is_some_and(|o| !o.split(',').any(|x| x == f[0])) {
            continue;
        }
        run_scenario(f[0], f[1], f[2], &mut out);
    }
    std::fs::write(output, out).unwrap();
}

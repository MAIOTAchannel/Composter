//! Entity oracle driver (observation only): replays `docs/parity/game/entity-scenarios.tsv` through
//! the console commands, entity spawning, block use and player actions of the core, one game tick
//! at a time, and writes the observed quantities in the format of `EntityOracle.java`
//! (`id rep tick key value`, see `docs/parity/game/ENTITY-ORACLE.md`).
//! Enabled by `COMPOSTER_ENTITY_SCENARIOS` (input) and `COMPOSTER_ENTITY_OUT` (output); otherwise a no-op.
//! `COMPOSTER_ENTITY_ONLY` (comma-separated ids) restricts the run.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use composter_data::{alchemy, blocks, entities, items};

use super::*;

// Match EntityOracle.java: absolute command feedback is also an observation.
const ORIGIN: BlockPos = BlockPos::new(0, 100, 0);
const MARGIN: f64 = 8.0;

fn rel_d(xyz: &str) -> Position {
    let v: Vec<f64> = xyz.split(',').map(|n| n.trim().parse().unwrap()).collect();
    Position {
        x: f64::from(ORIGIN.x) + v[0],
        y: f64::from(ORIGIN.y) + v[1],
        z: f64::from(ORIGIN.z) + v[2],
    }
}

fn rel(xyz: &str) -> BlockPos {
    let v: Vec<i32> = xyz.split(',').map(|n| n.trim().parse().unwrap()).collect();
    BlockPos::new(ORIGIN.x + v[0], ORIGIN.y + v[1], ORIGIN.z + v[2])
}

fn num(v: f64) -> String {
    if v == v.round() {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// Replaces `{x,y,z}` (offsets from the origin) by absolute coordinates.
fn coords(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(a) = rest.find('{') {
        let Some(b) = rest[a..].find('}').map(|b| a + b) else {
            break;
        };
        let inner = &rest[a + 1..b];
        let ok = inner.split(',').count() == 3
            && inner
                .split(',')
                .all(|n| !n.is_empty() && n.parse::<f64>().is_ok());
        if !ok {
            out.push_str(&rest[..=a]);
            rest = &rest[a + 1..];
            continue;
        }
        let p = rel_d(inner);
        let _ = write!(out, "{}{} {} {}", &rest[..a], num(p.x), num(p.y), num(p.z));
        rest = &rest[b + 1..];
    }
    out.push_str(rest);
    out
}

fn abs(p: BlockPos) -> String {
    format!("{} {} {}", p.x, p.y, p.z)
}

fn f(v: f64) -> String {
    let s = format!("{v:.3}");
    if s == "-0.000" { "0.000".into() } else { s }
}

fn serialize(state: BlockState) -> String {
    let mut props: Vec<(&str, &str)> = blocks::properties(state).collect();
    props.sort();
    let name = blocks::name(state).unwrap_or("?");
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    if props.is_empty() {
        return name.to_string();
    }
    let inner: Vec<String> = props.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{name}[{}]", inner.join(","))
}

fn show(s: &ItemStack) -> String {
    let name = items::name(s.item).unwrap_or("?");
    format!("{}*{}", name.strip_prefix("minecraft:").unwrap_or(name), s.count)
}

fn short(name: &str) -> String {
    name.strip_prefix("minecraft:").unwrap_or(name).to_string()
}

/// One observed entity: type, entity id, position, velocity, health, ground, fire, extra.
struct Seen {
    kind: String,
    id: i32,
    pos: Position,
    vel: [f64; 3],
    hp: Option<f32>,
    ground: bool,
    fire: bool,
    extra: String,
}

fn within(p: Position, w: i32, h: i32, d: i32) -> bool {
    let lo = |o: i32| f64::from(o) - MARGIN;
    p.x >= lo(ORIGIN.x)
        && p.x <= f64::from(ORIGIN.x + w) + MARGIN
        && p.y >= lo(ORIGIN.y)
        && p.y <= f64::from(ORIGIN.y + h) + MARGIN
        && p.z >= lo(ORIGIN.z)
        && p.z <= f64::from(ORIGIN.z + d) + MARGIN
}

/// The entities of the scenario area in the order both oracles use: type, then x, z, y.
fn entities_of(g: &Game, w: i32, h: i32, d: i32) -> Vec<Seen> {
    let mut out = Vec::new();
    for (&id, m) in &g.mobs {
        if !m.alive() {
            continue;
        }
        out.push(Seen {
            kind: short(entities::name(m.appearance().kind).unwrap_or("?")),
            id,
            pos: m.position,
            vel: [m.velocity.x, m.velocity.y, m.velocity.z],
            hp: Some(m.health),
            ground: m.on_ground,
            fire: m.ai.fire_ticks > 0,
            extra: "-".into(),
        });
    }
    for (&id, it) in &g.items {
        out.push(Seen {
            kind: "item".into(),
            id,
            pos: it.position,
            vel: [it.velocity.x, it.velocity.y, it.velocity.z],
            hp: None,
            ground: it.on_ground,
            fire: false,
            extra: show(&it.stack),
        });
    }
    for (&id, o) in &g.orbs {
        out.push(Seen {
            kind: "experience_orb".into(),
            id,
            pos: o.position,
            vel: [o.velocity.x, o.velocity.y, o.velocity.z],
            hp: None,
            ground: o.on_ground,
            fire: false,
            extra: format!("value{}", o.value),
        });
    }
    for (&id, t) in &g.tnts {
        out.push(Seen {
            kind: "tnt".into(),
            id,
            pos: t.position,
            vel: [t.velocity.x, t.velocity.y, t.velocity.z],
            hp: None,
            ground: t.on_ground,
            fire: false,
            extra: format!("fuse{}", t.fuse),
        });
    }
    for (&id, fb) in &g.falling {
        out.push(Seen {
            kind: "falling_block".into(),
            id,
            pos: fb.position,
            vel: [fb.velocity.x, fb.velocity.y, fb.velocity.z],
            hp: None,
            ground: fb.on_ground,
            fire: false,
            extra: serialize(fb.state),
        });
    }
    for (&id, v) in &g.vehicles {
        out.push(Seen {
            kind: short(v.name),
            id,
            pos: v.position,
            vel: [v.velocity.x, v.velocity.y, v.velocity.z],
            hp: None,
            ground: v.on_ground,
            fire: false,
            extra: "-".into(),
        });
    }
    for (&id, p) in &g.projectiles {
        out.push(Seen {
            kind: short(p.kind.entity_name()),
            id,
            pos: p.position,
            vel: [p.velocity.x, p.velocity.y, p.velocity.z],
            hp: None,
            ground: false,
            fire: false,
            extra: "-".into(),
        });
    }
    for (&id, hg) in &g.hangings {
        use crate::game::hanging::Decor;
        let (kind, pos, vel, hp, ground, extra) = match &hg.decor {
            Decor::Frame { glow, item, .. } => (
                if *glow { "glow_item_frame" } else { "item_frame" },
                hg.centre(),
                [0.0; 3],
                None,
                false,
                item.as_ref().map_or_else(|| "-".into(), show),
            ),
            Decor::Painting { .. } => ("painting", hg.centre(), [0.0; 3], None, false, "-".into()),
            Decor::ArmorStand(s) => (
                "armor_stand",
                s.at,
                [0.0, s.fall_speed, 0.0],
                Some(s.health),
                s.on_ground,
                "-".into(),
            ),
            Decor::Cushion(p) => ("cushion", p.at, [0.0; 3], None, false, "-".into()),
        };
        out.push(Seen {
            kind: kind.into(),
            id,
            pos,
            vel,
            hp,
            ground,
            fire: false,
            extra,
        });
    }
    for (&id, s) in &g.specials {
        out.push(Seen {
            kind: short(s.kind.name()),
            id,
            pos: s.position,
            vel: [0.0; 3],
            hp: None,
            ground: false,
            fire: false,
            extra: "-".into(),
        });
    }
    out.retain(|s| within(s.pos, w, h, d));
    out.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then(a.pos.x.total_cmp(&b.pos.x))
            .then(a.pos.z.total_cmp(&b.pos.z))
            .then(a.pos.y.total_cmp(&b.pos.y))
    });
    out
}

struct Run<'a> {
    id: &'a str,
    rep: u32,
    w: i32,
    h: i32,
    d: i32,
    observe: &'a str,
}

impl Run<'_> {
    fn emit(&self, out: &mut String, tick: u32, key: &str, value: &str) {
        let _ = writeln!(out, "{}\t{}\t{tick}\t{key}\t{value}", self.id, self.rep);
    }

    fn record(&self, g: &Game, c: &Client, tick: u32, out: &mut String) {
        let (w, h, d) = (self.w, self.h, self.d);
        if self.observe.contains("blocks") {
            for y in 0..h {
                for z in 0..d {
                    for x in 0..w {
                        let pos = BlockPos::new(ORIGIN.x + x, ORIGIN.y + y, ORIGIN.z + z);
                        let Some(state) = g.block_at(pos).filter(|s| !s.is_air()) else {
                            continue;
                        };
                        let mut cell = serialize(state);
                        if let Some((slots, _)) = g.chunks.container(pos) {
                            let stacks: Vec<String> = slots
                                .iter()
                                .enumerate()
                                .filter_map(|(i, s)| Some(format!("{i}:{}", show(s.as_ref()?))))
                                .collect();
                            if !stacks.is_empty() {
                                let _ = write!(cell, "{{{}}}", stacks.join(","));
                            }
                        }
                        self.emit(out, tick, &format!("b:{x},{y},{z}"), &cell);
                    }
                }
            }
        }
        if self.observe.contains("entities") {
            let mut seen: BTreeMap<String, usize> = BTreeMap::new();
            for e in entities_of(g, w, h, d) {
                let n = seen.entry(e.kind.clone()).or_insert(0);
                let value = format!(
                    "pos={},{},{};vel={},{},{};hp={};ground={};fire={};extra={}",
                    f(e.pos.x - f64::from(ORIGIN.x)),
                    f(e.pos.y - f64::from(ORIGIN.y)),
                    f(e.pos.z - f64::from(ORIGIN.z)),
                    f(e.vel[0]),
                    f(e.vel[1]),
                    f(e.vel[2]),
                    e.hp.map_or_else(|| "-".into(), |h| f(f64::from(h))),
                    e.ground,
                    e.fire,
                    e.extra
                );
                self.emit(out, tick, &format!("e:{}#{n}", e.kind), &value);
                *n += 1;
            }
            for (kind, n) in seen {
                self.emit(out, tick, &format!("n:{kind}"), &n.to_string());
            }
        }
        if self.observe.contains("player") {
            let p = player(g, c);
            let at = format!(
                "{},{},{}",
                f(p.position.x - f64::from(ORIGIN.x)),
                f(p.position.y - f64::from(ORIGIN.y)),
                f(p.position.z - f64::from(ORIGIN.z))
            );
            self.emit(out, tick, "p:pos", &at);
            self.emit(out, tick, "p:health", &f(f64::from(p.health)));
            self.emit(out, tick, "p:food", &p.food.to_string());
            self.emit(out, tick, "p:saturation", &f(f64::from(p.saturation)));
            self.emit(out, tick, "p:air", &p.air_supply.to_string());
            self.emit(out, tick, "p:exhaustion", &f(f64::from(p.exhaustion)));
            self.emit(out, tick, "p:fire", &(p.fire_ticks > 0).to_string());
            self.emit(out, tick, "p:xp", &p.xp.total.to_string());
            let mut effects: Vec<String> = p
                .effects
                .iter()
                .map(|e| {
                    let name = alchemy::effect(e.effect).map_or("?", |d| d.name);
                    format!("{name}:{}:{}", e.duration, e.amplifier)
                })
                .collect();
            effects.sort();
            self.emit(
                out,
                tick,
                "p:effects",
                &if effects.is_empty() { "-".into() } else { effects.join(",") },
            );
            let hand = p.inventory[usize::from(p.held)].as_ref();
            self.emit(out, tick, "p:hand", &hand.map_or_else(|| "-".into(), show));
        }
        if self.observe.contains("clock") {
            self.emit(out, tick, "cmd:clock", &g.world.time_of_day.to_string());
        }
        if self.observe.contains("score") {
            let score = g.world.scoreboard.score("Steve", "points");
            self.emit(out, tick, "cmd:score", &score.map_or_else(|| "-".into(), |s| s.value.to_string()));
        }
        if let Some(recipe) = self.observe.strip_prefix("book:") {
            let p = player(g, c);
            let known = p.recipe_book.known.contains(&format!("minecraft:{recipe}"));
            self.emit(out, tick, "book:known", &known.to_string());
            for (n, item) in std::iter::once(&p.craft_result).chain(&p.craft[..4]).enumerate() {
                self.emit(out, tick, &format!("book:slot{n}"), &item.as_ref().map_or_else(|| "-".into(), show));
            }
            for (n, item) in p.inventory[..36].iter().enumerate() {
                self.emit(out, tick, &format!("book:inv{n}"), &item.as_ref().map_or_else(|| "-".into(), show));
            }
        }
        if self.observe.contains("world") {
            let w = &g.world.weather;
            self.emit(out, tick, "w:raining", &w.is_raining().to_string());
            self.emit(out, tick, "w:thundering", &w.is_thundering().to_string());
            self.emit(out, tick, "w:rain", &f(f64::from(w.rain())));
            self.emit(out, tick, "w:thunder", &f(f64::from(w.thunder())));
        }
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

fn place_player(g: &mut Game, c: &Client, at: Position, yaw: f32, pitch: f32) {
    let p = player_mut(g, c);
    p.position = at;
    // A teleport, not a move: nothing thrown inherits the displacement.
    p.move_origin = at;
    p.rotation = crate::session::Rotation { yaw, pitch };
}

fn away(g: &mut Game, c: &Client) {
    let at = Position {
        x: f64::from(ORIGIN.x) - 3.5,
        y: f64::from(ORIGIN.y),
        z: f64::from(ORIGIN.z) - 3.5,
    };
    place_player(g, c, at, 0.0, 0.0);
}

fn parse_stack(spec: &str) -> ItemStack {
    let (name, count) = spec.split_once('*').unwrap_or((spec, "1"));
    stack(&format!("minecraft:{name}"), count.parse().unwrap())
}

/// `spawn@x,y,z=type{k=v,...}`: the entity as `/summon type x y z {nbt}` makes it.
fn spawn(g: &mut Game, spec: &str) {
    let (at, rest) = spec.split_once('=').unwrap();
    let pos = rel_d(at);
    let (kind, args) = match rest.split_once('{') {
        Some((k, a)) => (k, a.strip_suffix('}').unwrap()),
        None => (rest, ""),
    };
    let mut kv: BTreeMap<&str, &str> = BTreeMap::new();
    for pair in args.split(',').filter(|s| !s.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        kv.insert(k, v);
    }
    let vel = Velocity {
        x: kv.get("vx").map_or(0.0, |v| v.parse().unwrap()),
        y: kv.get("vy").map_or(0.0, |v| v.parse().unwrap()),
        z: kv.get("vz").map_or(0.0, |v| v.parse().unwrap()),
    };
    let full = format!("minecraft:{kind}");
    match kind {
        "item" => {
            let stack = parse_stack(kv.get("item").expect("item="));
            let delay = kv.get("pickup").map_or(0, |v| v.parse().unwrap());
            g.spawn_item_raw(pos, stack, vel, delay).expect("item spawned");
        }
        "tnt" => {
            let fuse = kv.get("fuse").map_or(80, |v| v.parse().unwrap());
            let id = g.spawn_primed_tnt(pos, fuse);
            // `/summon tnt` uses the plain constructor: no random hop.
            g.tnts.get_mut(&id).unwrap().velocity = vel;
        }
        "falling_block" => {
            let state = blocks::default_state(&format!("minecraft:{}", kv["block"])).unwrap();
            let id = g.spawn_falling_entity(pos, state);
            g.falling.get_mut(&id).unwrap().velocity = vel;
        }
        "experience_orb" => {
            let value = kv.get("value").map_or(1, |v| v.parse().unwrap());
            let id = g.spawn_orb(pos, [0.0; 3], value).unwrap();
            g.orbs.get_mut(&id).unwrap().velocity = vel;
        }
        _ if kind.contains("minecart") || kind.contains("boat") || kind.contains("raft") => {
            let id = g.spawn_vehicle(&full, pos, 0.0).expect("vehicle spawned");
            let v = g.vehicles.get_mut(&id).unwrap();
            v.velocity = vel;
            match &mut v.body {
                crate::game::vehicles::Body::Boat(b) => b.vel = [vel.x, vel.y, vel.z],
                crate::game::vehicles::Body::Cart(c) => c.vel = [vel.x, vel.y, vel.z],
            }
        }
        _ => {
            let k = entities::id(&full).expect("entity type");
            let id = if kv.contains_key("baby") {
                g.spawn_baby_mob(k, pos)
            } else {
                g.spawn_mob(k, pos)
            }
            .expect("mob spawned");
            let mob = g.mobs.get_mut(&id).unwrap();
            mob.velocity = vel;
            mob.rotation = crate::session::Rotation { yaw: 0.0, pitch: 0.0 };
            if let Some(hp) = kv.get("hp") {
                mob.health = hp.parse().unwrap();
            }
            if kv.contains_key("noai") {
                mob.common.extra.insert("NoAI", composter_nbt::Tag::Byte(1));
            }
        }
    }
}

fn target(g: &Game, spec: &str, w: i32, h: i32, d: i32) -> i32 {
    let (kind, n) = spec.split_once('#').unwrap_or((spec, "0"));
    let n: usize = n.parse().unwrap();
    entities_of(g, w, h, d)
        .into_iter()
        .filter(|e| e.kind == kind)
        .nth(n)
        .unwrap_or_else(|| panic!("no entity {spec}"))
        .id
}

const RULES: [&str; 14] = [
    "random_tick_speed 0",
    "advance_time false",
    "advance_weather false",
    "fire_spread_radius_around_player 0",
    "spawn_mobs false",
    "spawn_monsters false",
    "mob_griefing false",
    "fall_damage true",
    "drowning_damage true",
    "fire_damage true",
    "natural_health_regeneration true",
    "keep_inventory false",
    "mob_drops true",
    "block_drops true",
];

fn run_scenario(cols: &[&str], out: &mut String) {
    let reps: u32 = cols[2].parse().unwrap();
    let dims: Vec<i32> = cols[3].split(',').map(|n| n.parse().unwrap()).collect();
    for rep in 0..reps {
        let run = Run {
            id: cols[0],
            rep,
            w: dims[0],
            h: dims[1],
            d: dims[2],
            observe: cols[4],
        };
        // EntityOracle.java admits only the Audit player; /list observes this limit.
        let mut g = game(1, 4);
        g.rng = crate::game::rng::Rng::new(0x5EED + i64::from(rep));
        let mut c = loaded(&mut g, "Audit", 4);
        set_mode(&mut g, &c, GameMode::Creative);
        for rule in RULES {
            g.console_command(&format!("gamerule {rule}"));
        }
        g.console_command("time set 6000");
        g.console_command("weather clear");
        g.console_command("difficulty normal");
        away(&mut g, &c);
        for _ in 0..3 {
            step(&mut g);
        }
        while !g.world.age.is_multiple_of(20) {
            step(&mut g);
        }
        c.drain();
        let i = index_of(&g, &c);
        let (w, h, d) = (run.w, run.h, run.d);
        let mut tick = 0;
        for spec in cols[6].split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(n) = spec.strip_prefix("t*").or_else(|| spec.strip_prefix("w*")) {
                for _ in 0..n.parse::<u32>().unwrap() {
                    step(&mut g);
                    c.drain();
                    tick += 1;
                    if spec.starts_with('t') {
                        run.record(&g, &c, tick, out);
                    }
                }
            } else if spec == "?" {
                run.record(&g, &c, tick, out);
            } else if let Some(cmd) = spec.strip_prefix('!') {
                let feedback = g.rcon_command(&coords(cmd));
                run.emit(out, tick, "cmd:feedback", &feedback.trim_end_matches('\n').replace('\n', "\\n"));
            } else if let Some(cmd) = spec.strip_prefix('/') {
                g.console_command(&coords(cmd));
            } else if let Some(rest) = spec.strip_prefix("spawn@") {
                spawn(&mut g, rest);
            } else if let Some(rest) = spec.strip_prefix("player@") {
                let p: Vec<&str> = rest.split(',').collect();
                let at = rel_d(&p[..3].join(","));
                let yaw = p.get(3).map_or(0.0, |v| v.parse().unwrap());
                let pitch = p.get(4).map_or(0.0, |v| v.parse().unwrap());
                place_player(&mut g, &c, at, yaw, pitch);
            } else if let Some(rest) = spec.strip_prefix("move@") {
                let (xyz, ground) = rest.rsplit_once(',').unwrap();
                let on_ground = match ground {
                    "ground" => true,
                    "air" => false,
                    _ => panic!("bad move {spec}"),
                };
                g.handle_action(i, ClientAction::Move {
                    position: Some(rel_d(xyz)),
                    rotation: None,
                    on_ground,
                });
                g.handle_action(i, ClientAction::ClientTickEnd);
            } else if let Some(request) = spec.strip_prefix("book=") {
                let (name, how_many) = request.split_once(',').unwrap();
                g.handle_action(i, ClientAction::RecipeBookClick {
                    recipe: format!("minecraft:{name}"),
                    shift: how_many == "max",
                });
            } else if let Some(mode) = spec.strip_prefix("mode=") {
                let mode = match mode {
                    "survival" => GameMode::Survival,
                    "creative" => GameMode::Creative,
                    "adventure" => GameMode::Adventure,
                    "spectator" => GameMode::Spectator,
                    _ => panic!("mode {mode}"),
                };
                set_mode(&mut g, &c, mode);
            } else if let Some(item) = spec.strip_prefix("hold=") {
                let held = usize::from(player(&g, &c).held);
                let stack = (item != "-").then(|| parse_stack(item));
                give(&mut g, &c, Slot::Inventory(held as u8), stack);
            } else if let Some(t) = spec.strip_prefix("attack=") {
                let id = target(&g, t, w, h, d);
                g.attack(i, id);
            } else if let Some(t) = spec.strip_prefix("interact=") {
                let id = target(&g, t, w, h, d);
                // The official harness calls `interactOn` directly; a client would have been sent
                // the entity before clicking it.
                g.players[i].visible.insert(id);
                g.interact_mob(i, id, Hand::Main, None);
            } else if spec == "useitem" {
                g.use_item(i, Hand::Main, None);
            } else if let Some(at) = spec.strip_prefix("use@") {
                let held = usize::from(player(&g, &c).held);
                give(&mut g, &c, Slot::Inventory(held as u8), None);
                let pos = rel(at);
                let stand = Position {
                    x: f64::from(pos.x) + 0.5,
                    y: f64::from(pos.y) + 2.0,
                    z: f64::from(pos.z) + 0.5,
                };
                place_player(&mut g, &c, stand, 0.0, 0.0);
                g.use_item_on(i, Hand::Main, pos, Face::Up, cursor(Face::Up));
                away(&mut g, &c);
            } else if let Some(rest) = spec.strip_prefix("place@") {
                let (at, item) = rest.split_once('=').unwrap();
                let (at, fc) = at.split_once('^').unwrap();
                let held = usize::from(player(&g, &c).held);
                give(&mut g, &c, Slot::Inventory(held as u8), Some(parse_stack(item)));
                let fc = face(fc);
                let pos = rel(at);
                let stand = Position {
                    x: f64::from(pos.x) + 0.5,
                    y: f64::from(pos.y) + 2.0,
                    z: f64::from(pos.z) + 0.5,
                };
                place_player(&mut g, &c, stand, 0.0, 0.0);
                g.use_item_on(i, Hand::Main, pos, fc, cursor(fc));
                away(&mut g, &c);
                give(&mut g, &c, Slot::Inventory(held as u8), None);
            } else if let Some((at, rest)) = spec.split_once('#') {
                let (slot, item) = rest.split_once('=').unwrap();
                let (item, count) = item.split_once('*').unwrap();
                g.console_command(&format!(
                    "item replace block {} container.{slot} with minecraft:{item} {count}",
                    abs(rel(at))
                ));
            } else if let Some((at, state)) = spec.split_once('=') {
                if let Some((a, b)) = at.split_once("..") {
                    g.console_command(&format!(
                        "fill {} {} minecraft:{state}",
                        abs(rel(a)),
                        abs(rel(b))
                    ));
                } else {
                    g.console_command(&format!("setblock {} minecraft:{state}", abs(rel(at))));
                }
            } else {
                panic!("step {spec}");
            }
        }
    }
}

#[test]
fn entity_oracle() {
    let (Ok(input), Ok(output)) = (
        std::env::var("COMPOSTER_ENTITY_SCENARIOS"),
        std::env::var("COMPOSTER_ENTITY_OUT"),
    ) else {
        return;
    };
    let only = std::env::var("COMPOSTER_ENTITY_ONLY").ok();
    let mut out = String::from("id\trep\ttick\tkey\tvalue\n");
    for line in std::fs::read_to_string(input).unwrap().lines() {
        if line.is_empty() || line.starts_with("id\t") || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if only
            .as_deref()
            .is_some_and(|o| !o.split(',').any(|x| x == cols[0]))
        {
            continue;
        }
        run_scenario(&cols, &mut out);
    }
    std::fs::write(output, out).unwrap();
}

#[test]
fn coordinates_are_replaced_relative_to_the_origin() {
    assert_eq!(coords("tp @p {1,2.5,-3}"), "tp @p 1 102.5 -3");
    assert_eq!(coords("summon cow ~ ~ ~ {NoAI:1b}"), "summon cow ~ ~ ~ {NoAI:1b}");
}

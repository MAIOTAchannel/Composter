//! `/execute`: the modifier chain, the conditions, `store` and `run`.

use composter_world::{BlockPos, Dimension};

use super::blocks::Filter;
use super::selector::{Ent, Exec};
use super::{CommandSource, Game, Position, Rotation};
use crate::extension::Event;

/// Where a command's result is stored.
#[derive(Clone)]
enum Store {
    Score {
        holders: Vec<String>,
        objective: String,
        success: bool,
    },
    BossBar {
        id: String,
        max: bool,
        success: bool,
    },
    Data {
        target: super::data::DataTarget,
        path: super::nbt::Path,
        kind: String,
        scale: f64,
        success: bool,
    },
}

/// Splits off the next argument; brackets, braces and quotes keep their spaces.
fn take(rest: &str) -> Option<(&str, &str)> {
    let rest = rest.trim_start();
    if rest.is_empty() {
        return None;
    }
    let (mut depth, mut quote, mut escaped) = (0i32, None::<char>, false);
    for (i, c) in rest.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            c if c.is_whitespace() && depth <= 0 => {
                return Some((&rest[..i], rest[i..].trim_start()));
            }
            _ => {}
        }
    }
    Some((rest, ""))
}

fn take_n(rest: &str, n: usize) -> Option<(Vec<&str>, &str)> {
    let mut out = Vec::new();
    let mut rest = rest;
    for _ in 0..n {
        let (a, r) = take(rest)?;
        out.push(a);
        rest = r;
    }
    Some((out, rest))
}

/// `a..b` ranges of `matches`.
fn int_range(text: &str) -> Result<(Option<i64>, Option<i64>), String> {
    let num = |s: &str| -> Result<Option<i64>, String> {
        if s.is_empty() {
            Ok(None)
        } else {
            s.parse()
                .map(Some)
                .map_err(|_| format!("Invalid integer '{s}'"))
        }
    };
    match text.split_once("..") {
        Some((a, b)) => {
            let (a, b) = (num(a)?, num(b)?);
            if a.is_none() && b.is_none() {
                return Err("Expected value or range of values".into());
            }
            Ok((a, b))
        }
        None => {
            let v = num(text)?.ok_or("Expected value or range of values")?;
            Ok((Some(v), Some(v)))
        }
    }
}

/// `RangeArgument.floatRange()`: `a..b`, `a..`, `..b` or a single value.
fn float_range(text: &str) -> Result<(Option<f64>, Option<f64>), String> {
    let num = |s: &str| -> Result<Option<f64>, String> {
        if s.is_empty() {
            Ok(None)
        } else {
            s.parse()
                .map(Some)
                .map_err(|_| format!("Invalid number '{s}'"))
        }
    };
    match text.split_once("..") {
        Some((a, b)) => {
            let (a, b) = (num(a)?, num(b)?);
            if a.is_none() && b.is_none() {
                return Err("Expected value or range of values".into());
            }
            Ok((a, b))
        }
        None => {
            let v = num(text)?.ok_or("Expected value or range of values")?;
            Ok((Some(v), Some(v)))
        }
    }
}

/// The inventory slots a slot source names (`SlotSourceArgument`).
fn slot_list(slots: &str) -> Result<Vec<u8>, String> {
    Ok(match slots {
        "container.*" => (0..36).collect(),
        "hotbar.*" => (0..9).collect(),
        "inventory.*" => (9..36).collect(),
        "armor.*" => (36..40).collect(),
        "weapon.*" => vec![0, 40],
        // A data-driven slot source (`namespace:id`) this server does not know has no slots.
        other if other.contains(':') => Vec::new(),
        other => match super::misc::slot_for(other) {
            Some(i) => vec![i],
            None => return Err(format!("Unknown slot '{other}'")),
        },
    })
}

fn incomplete() -> String {
    "Unknown or incomplete command, see below for error".to_owned()
}

impl Game {
    pub(in crate::game) fn cmd_execute(&mut self, source: CommandSource, rest: &str) {
        let exec = self.ctx(source);
        if self.cmd.depth == 0 {
            self.cmd.chain = 0;
        }
        match self.exec_chain(source, exec, Vec::new(), rest, 0) {
            Ok(n) => {
                // Functions run in their own frame. Only the outer dispatcher
                // and its explicit forks carry the block source's callback.
                if self.cmd.silent == 0 && let Some(block) = &mut self.cmd.block {
                    block.branches = Some(n);
                }
                if !self.cmd.success && n == 0 {
                    // A chain that ran nothing (a selector without entities, a failed condition).
                    self.finish(0, false);
                } else {
                    self.cmd.success = n > 0 || self.cmd.success;
                }
            }
            Err(e) => self.fail(source, e),
        }
    }

    fn with_exec<T>(&mut self, exec: &Exec, f: impl FnOnce(&mut Self) -> T) -> T {
        let previous = self.exec.replace(exec.clone());
        let out = f(self);
        self.exec = previous;
        out
    }

    fn select_in(
        &mut self,
        source: CommandSource,
        exec: &Exec,
        text: &str,
    ) -> Result<Vec<Ent>, String> {
        self.with_exec(exec, |g| g.select(source, text, false))
    }

    fn exec_fork(&mut self, source: CommandSource, exec: Exec, stores: Vec<Store>, rest: &str, depth: u32) -> Result<i32, String> {
        let previous = std::mem::replace(&mut self.cmd.forked, true);
        let result = self.exec_chain(source, exec, stores, rest, depth);
        self.cmd.forked = previous;
        result
    }

    fn exec_chain(
        &mut self,
        source: CommandSource,
        exec: Exec,
        stores: Vec<Store>,
        rest: &str,
        depth: u32,
    ) -> Result<i32, String> {
        if depth > 64 {
            return Err("The execute chain is nested too deeply".into());
        }
        let Some((word, rest)) = take(rest) else {
            return Err(incomplete());
        };
        let forks_cap = self
            .world
            .rules
            .int(composter_world::gamerules::Rule::MaxCommandForks)
            .max(1) as u32;
        match word {
            "run" => self.exec_run(source, &exec, &stores, rest),
            "as" | "at" => {
                let (arg, rest) = take(rest).ok_or_else(incomplete)?;
                let found = match self.select_in(source, &exec, arg) {
                    Ok(f) => f,
                    Err(e) if e.starts_with("No ") => return Ok(0),
                    Err(e) => return Err(e),
                };
                if found.len() as u32 > forks_cap {
                    return Err(format!("Too many command forks (maximum {forks_cap})"));
                }
                let mut total = 0;
                for e in found {
                    let mut next = exec.clone();
                    if word == "as" {
                        next.executor = Some(e);
                    } else if let Some(p) = self.ent_pos(e) {
                        next.pos = p;
                        next.rot = self.ent_rot(e);
                        next.dim = self.ent_dim(e);
                    }
                    total += self.exec_fork(source, next, stores.clone(), rest, depth + 1)?;
                }
                Ok(total)
            }
            "positioned" => {
                let mut next = exec.clone();
                let rest = if let Some(("as", after)) = take(rest) {
                    let (arg, after) = take(after).ok_or_else(incomplete)?;
                    let found = match self.select_in(source, &exec, arg) {
                        Ok(f) => f,
                        Err(e) if e.starts_with("No ") => return Ok(0),
                        Err(e) => return Err(e),
                    };
                    let mut total = 0;
                    for e in found {
                        let mut n = exec.clone();
                        if let Some(p) = self.ent_pos(e) {
                            n.pos = p;
                        }
                        total += self.exec_chain(source, n, stores.clone(), after, depth + 1)?;
                    }
                    return Ok(total);
                } else if let Some(("over", _)) = take(rest) {
                    return Err("positioned over <heightmap> is not supported".into());
                } else {
                    let (coords, after) = take_n(rest, 3).ok_or_else(incomplete)?;
                    next.pos = self.exec_vec3(&exec, &coords)?;
                    after
                };
                self.exec_chain(source, next, stores, rest, depth + 1)
            }
            "rotated" => {
                if let Some(("as", after)) = take(rest) {
                    let (arg, after) = take(after).ok_or_else(incomplete)?;
                    let found = match self.select_in(source, &exec, arg) {
                        Ok(f) => f,
                        Err(e) if e.starts_with("No ") => return Ok(0),
                        Err(e) => return Err(e),
                    };
                    let mut total = 0;
                    for e in found {
                        let mut n = exec.clone();
                        n.rot = self.ent_rot(e);
                        total += self.exec_chain(source, n, stores.clone(), after, depth + 1)?;
                    }
                    return Ok(total);
                }
                let (coords, after) = take_n(rest, 2).ok_or_else(incomplete)?;
                let mut next = exec.clone();
                next.rot = super::command_rotation(coords[0], coords[1], exec.rot)?;
                self.exec_chain(source, next, stores, after, depth + 1)
            }
            "facing" => {
                let mut next = exec.clone();
                let rest = if let Some(("entity", after)) = take(rest) {
                    let (arg, after) = take(after).ok_or_else(incomplete)?;
                    let (anchor, after) = take(after).ok_or_else(incomplete)?;
                    if anchor != "eyes" && anchor != "feet" {
                        return Err("Incorrect argument for command".into());
                    }
                    let found = match self.select_in(source, &exec, arg) {
                        Ok(f) => f,
                        Err(e) if e.starts_with("No ") => return Ok(0),
                        Err(e) => return Err(e),
                    };
                    let mut total = 0;
                    for e in found {
                        let Some(mut target) = self.ent_pos(e) else {
                            continue;
                        };
                        if anchor == "eyes" {
                            target.y += 1.62;
                        }
                        let mut n = exec.clone();
                        n.rot = look_at(self.anchored(&exec), target, exec.rot);
                        total += self.exec_chain(source, n, stores.clone(), after, depth + 1)?;
                    }
                    return Ok(total);
                } else {
                    let (coords, after) = take_n(rest, 3).ok_or_else(incomplete)?;
                    let target = self.exec_vec3(&exec, &coords)?;
                    next.rot = look_at(self.anchored(&exec), target, exec.rot);
                    after
                };
                self.exec_chain(source, next, stores, rest, depth + 1)
            }
            "align" => {
                let (axes, after) = take(rest).ok_or_else(incomplete)?;
                if axes.is_empty()
                    || !axes.chars().all(|c| "xyz".contains(c))
                    || (1..axes.len()).any(|i| axes[i..].contains(&axes[i - 1..i]))
                {
                    return Err("Invalid swizzle, expected combination of 'x', 'y' and 'z'".into());
                }
                let mut next = exec.clone();
                if axes.contains('x') {
                    next.pos.x = next.pos.x.floor();
                }
                if axes.contains('y') {
                    next.pos.y = next.pos.y.floor();
                }
                if axes.contains('z') {
                    next.pos.z = next.pos.z.floor();
                }
                self.exec_chain(source, next, stores, after, depth + 1)
            }
            "anchored" => {
                let (anchor, after) = take(rest).ok_or_else(incomplete)?;
                let mut next = exec.clone();
                next.eyes = match anchor {
                    "eyes" => true,
                    "feet" => false,
                    _ => return Err("Invalid entity anchor position ".to_owned() + anchor),
                };
                self.exec_chain(source, next, stores, after, depth + 1)
            }
            "in" => {
                let (name, after) = take(rest).ok_or_else(incomplete)?;
                let key = if name.contains(':') {
                    name.to_owned()
                } else {
                    format!("minecraft:{name}")
                };
                let dim = Dimension::from_key(&key)
                    .ok_or_else(|| format!("Unknown dimension '{name}'"))?;
                let mut next = exec.clone();
                let scale = exec.dim.coordinate_scale() / dim.coordinate_scale();
                next.pos.x *= scale;
                next.pos.z *= scale;
                next.dim = dim;
                self.exec_chain(source, next, stores, after, depth + 1)
            }
            "on" => {
                let (relation, after) = take(rest).ok_or_else(incomplete)?;
                if ![
                    "attacker",
                    "controller",
                    "leasher",
                    "origin",
                    "owner",
                    "passengers",
                    "target",
                    "vehicle",
                ]
                .contains(&relation)
                {
                    return Err("Incorrect argument for command".into());
                }
                let Some(id) = exec.executor.and_then(|e| self.ent_network_id(e)) else {
                    return Ok(0);
                };
                let ids: Vec<i32> = match relation {
                    "vehicle" => self.rides.vehicle(id).into_iter().collect(),
                    "passengers" => self.rides.riders(id).to_vec(),
                    _ => return Ok(0),
                };
                if ids.len() as u32 > forks_cap {
                    return Err(format!("Too many command forks (maximum {forks_cap})"));
                }
                let mut total = 0;
                for id in ids {
                    let mut next = exec.clone();
                    next.executor = if let Some(player) = self.players.iter().find(|p| !p.closing && p.entity_id == id) {
                        Some(Ent::Player(player.profile.uuid))
                    } else if self.mobs.contains_key(&id) {
                        Some(Ent::Mob(id))
                    } else {
                        continue;
                    };
                    total += self.exec_fork(source, next, stores.clone(), after, depth + 1)?;
                }
                Ok(total)
            }
            "summon" => {
                let (name, after) = take(rest).ok_or_else(incomplete)?;
                let full = if name.contains(':') {
                    name.to_owned()
                } else {
                    format!("minecraft:{name}")
                };
                let kind = composter_data::entities::id(&full)
                    .filter(|&k| composter_data::entities::mob(k).is_some());
                if kind.is_none() && full != "minecraft:armor_stand" {
                    return Err(format!("Unknown or unsupported summonable entity: {full}"));
                }
                if exec.dim != self.dim {
                    return Err("Unable to summon entity outside the current dimension".into());
                }
                let pos = exec.pos;
                if !self.chunks.ensure(pos.chunk()) {
                    return Err("Unable to summon entity at this position".into());
                }
                let mut next = exec.clone();
                next.executor = Some(if full == "minecraft:armor_stand" {
                    Ent::Stand(self.summon_stand(pos, None)?)
                } else {
                    let id = kind.and_then(|kind| self.spawn_mob(kind, pos))
                        .ok_or("Unable to summon entity at this position")?;
                    Ent::Mob(id)
                });
                self.exec_chain(source, next, stores, after, depth + 1)
            }
            "if" | "unless" => {
                let (outcome, after) = self.exec_condition(source, &exec, rest)?;
                // A missing function or an empty tag produces no continuation,
                // even for "unless". It is not a function that returned zero.
                let pass = if matches!(take(rest), Some(("function", _))) {
                    outcome.is_some_and(|c| (c != 0) == (word == "if"))
                } else {
                    outcome.is_some_and(|c| c > 0) == (word == "if")
                };
                if !pass {
                    self.exec_store(&stores, 0, false)?;
                    if after.trim().is_empty() {
                        let count = outcome.unwrap_or(0);
                        if word == "unless" && matches!(take(rest), Some(("entity" | "items" | "blocks" | "slots", _))) {
                            self.fail(source, format!("Test failed. Count: {count}"));
                        } else {
                            self.fail(source, "Test failed");
                        }
                    }
                    return Ok(0);
                }
                if after.trim().is_empty() {
                    // The condition is the end of the chain: its count is the result.
                    let count = outcome.unwrap_or(0).max(i32::from(word == "unless"));
                    self.finish(count, true);
                    self.exec_store(&stores, count, true)?;
                    let text = if word == "if" && matches!(take(rest), Some(("entity" | "items" | "blocks" | "slots", _))) {
                        format!("Test passed. Count: {count}")
                    } else {
                        "Test passed".to_owned()
                    };
                    self.reply_success(exec.reply_to, text, false);
                    return Ok(1);
                }
                self.exec_chain(source, exec, stores, after, depth + 1)
            }
            "store" => {
                let (kind, rest) = take(rest).ok_or_else(incomplete)?;
                if kind != "result" && kind != "success" {
                    return Err("Incorrect argument for command".into());
                }
                let (target, rest) = take(rest).ok_or_else(incomplete)?;
                let mut stores = stores;
                let marker = if kind == "result" { 0 } else { 1 };
                let (store, rest) = match target {
                    "score" => {
                        let (holders, rest) = take(rest).ok_or_else(incomplete)?;
                        let (objective, rest) = take(rest).ok_or_else(incomplete)?;
                        let holders = self.with_exec(&exec, |g| g.holders(source, holders))?;
                        if self.world.scoreboard.objective(objective).is_none() {
                            return Err(format!("Unknown scoreboard objective '{objective}'"));
                        }
                        (
                            Store::Score {
                                holders,
                                objective: objective.to_owned(),
                                success: marker == 1,
                            },
                            rest,
                        )
                    }
                    "bossbar" => {
                        let (id, rest) = take(rest).ok_or_else(incomplete)?;
                        let (what, rest) = take(rest).ok_or_else(incomplete)?;
                        let full = if id.contains(':') {
                            id.to_owned()
                        } else {
                            format!("minecraft:{id}")
                        };
                        if !self.cmd.bossbars.iter().any(|b| b.id == full) {
                            return Err(format!("No bossbar exists with the ID '{full}'"));
                        }
                        (
                            Store::BossBar {
                                id: full,
                                max: what == "max",
                                success: marker == 1,
                            },
                            rest,
                        )
                    }
                    "entity" | "block" | "storage" => {
                        let (data_target, after) = self
                            .with_exec(&exec, |g| g.parse_data_target_kind(source, target, rest))?;
                        let (path, after) = take(after).ok_or_else(incomplete)?;
                        let (kind, after) = take(after).ok_or_else(incomplete)?;
                        let (scale, after) = take(after).ok_or_else(incomplete)?;
                        if !matches!(kind, "byte" | "short" | "int" | "long" | "float" | "double") {
                            return Err("Incorrect argument for command".into());
                        }
                        let scale: f64 = scale
                            .parse()
                            .map_err(|_| format!("Expected double, found '{scale}'"))?;
                        (
                            Store::Data {
                                target: data_target,
                                path: super::nbt::Path::parse(path)?,
                                kind: kind.to_owned(),
                                scale,
                                success: marker == 1,
                            },
                            after,
                        )
                    }
                    _ => return Err("Incorrect argument for command".into()),
                };
                stores.push(store);
                self.exec_chain(source, exec, stores, rest, depth + 1)
            }
            _ => Err("Incorrect argument for command".into()),
        }
    }

    /// Writes `result` (or the success) to every store of the chain.
    fn exec_store(&mut self, stores: &[Store], result: i32, success: bool) -> Result<(), String> {
        for store in stores {
            match store {
                Store::Score {
                    holders,
                    objective,
                    success: as_success,
                } => {
                    let value = if *as_success {
                        i32::from(success)
                    } else {
                        result
                    };
                    for h in holders {
                        self.world.scoreboard.set_score(h, objective, value);
                    }
                    self.board_changed();
                }
                Store::BossBar {
                    id,
                    max,
                    success: as_success,
                } => {
                    let value = if *as_success {
                        i32::from(success)
                    } else {
                        result
                    };
                    if let Some(i) = self.cmd.bossbars.iter().position(|b| &b.id == id) {
                        if *max {
                            self.cmd.bossbars[i].max = value.max(1);
                        } else {
                            self.cmd.bossbars[i].value = value.clamp(0, self.cmd.bossbars[i].max);
                        }
                        self.bar_resend(i);
                    }
                }
                Store::Data {
                    target,
                    path,
                    kind,
                    scale,
                    success: as_success,
                } => {
                    let value = if *as_success {
                        i32::from(success)
                    } else {
                        result
                    };
                    self.data_store(target, path, kind, *scale, value)?;
                }
            }
        }
        Ok(())
    }

    fn exec_run(
        &mut self,
        source: CommandSource,
        exec: &Exec,
        stores: &[Store],
        command: &str,
    ) -> Result<i32, String> {
        // A created world is a level of its own (time, weather, rules, blocks): what runs `in`
        // it runs with it active. The vanilla dimensions keep the existing behaviour.
        if exec.dim.is_custom() && exec.dim != self.dim && self.has_world(exec.dim) {
            let back = self.dim;
            self.enter(exec.dim);
            let result = self.exec_run_here(source, exec, stores, command);
            self.enter(back);
            return result;
        }
        self.exec_run_here(source, exec, stores, command)
    }

    fn exec_run_here(
        &mut self,
        source: CommandSource,
        exec: &Exec,
        stores: &[Store],
        command: &str,
    ) -> Result<i32, String> {
        if command.trim().is_empty() {
            return Err(incomplete());
        }
        self.cmd.chain += 1;
        let limit = self
            .world
            .rules
            .int(composter_world::gamerules::Rule::MaxCommandSequenceLength)
            .max(1) as u32;
        if self.cmd.chain > limit {
            return Err(format!(
                "Too many commands in the sequence (maximum {limit})"
            ));
        }
        // The executor decides who `@s` is; the feedback goes to whoever started the chain.
        let run_source = match exec.executor {
            Some(Ent::Player(u)) => CommandSource::Player(u),
            _ => source,
        };
        let mut event = Event::Command {
            source: run_source,
            line: command.to_owned(),
            handled: false,
        };
        self.fire(&mut event);
        if matches!(event, Event::Command { handled: true, .. }) {
            return Ok(1);
        }
        if stores.is_empty()
            && self.funcs.quota.is_some()
            && let Some(("function", rest)) = super::split_first_token(command)
        {
            let ctx = exec.clone();
            return self
                .with_exec(&ctx, |g| g.queue_function(run_source, rest))
                .map(|()| 1);
        }
        let mut ctx = exec.clone();
        ctx.reply_to = self.exec.as_ref().map_or(exec.reply_to, |e| e.reply_to);
        let previous = self.exec.replace(ctx);
        self.cmd.result = 0;
        self.cmd.success = false;
        self.cmd.depth += 1;
        self.run_core_command_in(run_source, command);
        self.cmd.depth -= 1;
        self.exec = previous;
        let (result, success) = (self.cmd.result, self.cmd.success);
        // A nested "run execute as ..." completes several leaves. Consume the
        // subtree's tally before proceeding to the next sibling. The result and
        // success passed to /execute store remain distinct from this tally.
        let callbacks = self.cmd.block.as_mut().and_then(|block| block.branches.take());
        self.exec_store(stores, result, success)?;
        Ok(callbacks.unwrap_or(i32::from(success)))
    }

    /// Evaluates one `if`/`unless` condition: the count (blocks, entities) or 1/0, and the rest.
    fn exec_condition<'a>(
        &mut self,
        source: CommandSource,
        exec: &Exec,
        rest: &'a str,
    ) -> Result<(Option<i32>, &'a str), String> {
        let (kind, rest) = take(rest).ok_or_else(incomplete)?;
        match kind {
            "block" => {
                let (coords, rest) = take_n(rest, 3).ok_or_else(incomplete)?;
                let (spec, rest) = take(rest).ok_or_else(incomplete)?;
                let pos = self.exec_block_pos(exec, &coords)?;
                let filter = Filter::parse(strip_nbt(spec))?;
                let state = self.block_at(pos).ok_or("That position is not loaded")?;
                Ok((Some(i32::from(filter.matches(state))), rest))
            }
            "blocks" => {
                let (a, rest) = take_n(rest, 3).ok_or_else(incomplete)?;
                let (b, rest) = take_n(rest, 3).ok_or_else(incomplete)?;
                let (c, rest) = take_n(rest, 3).ok_or_else(incomplete)?;
                let (mode, rest) = take(rest).ok_or_else(incomplete)?;
                let (start, end, dest) = (
                    self.exec_block_pos(exec, &a)?,
                    self.exec_block_pos(exec, &b)?,
                    self.exec_block_pos(exec, &c)?,
                );
                let masked = match mode {
                    "all" => false,
                    "masked" => true,
                    _ => return Err("Incorrect argument for command".into()),
                };
                let (x0, x1) = (start.x.min(end.x), start.x.max(end.x));
                let (y0, y1) = (start.y.min(end.y), start.y.max(end.y));
                let (z0, z1) = (start.z.min(end.z), start.z.max(end.z));
                let volume =
                    i64::from(x1 - x0 + 1) * i64::from(y1 - y0 + 1) * i64::from(z1 - z0 + 1);
                let max = i64::from(
                    self.world
                        .rules
                        .int(composter_world::gamerules::Rule::MaxBlockModifications),
                );
                if volume > max {
                    return Err(format!(
                        "Too many blocks in the specified area (maximum {max}, specified {volume})"
                    ));
                }
                let mut count = 0;
                for z in z0..=z1 {
                    for y in y0..=y1 {
                        for x in x0..=x1 {
                            let from = BlockPos::new(x, y, z);
                            let to = BlockPos::new(
                                dest.x + (x - x0),
                                dest.y + (y - y0),
                                dest.z + (z - z0),
                            );
                            let (Some(a), Some(b)) = (self.block_at(from), self.block_at(to))
                            else {
                                return Err("That position is not loaded".into());
                            };
                            if masked && a.is_air() {
                                continue;
                            }
                            if a != b {
                                return Ok((Some(0), rest));
                            }
                            count += 1;
                        }
                    }
                }
                Ok((Some(count), rest))
            }
            "entity" => {
                let (arg, rest) = take(rest).ok_or_else(incomplete)?;
                match self.select_in(source, exec, arg) {
                    Ok(f) => Ok((Some(f.len() as i32), rest)),
                    Err(e) if e.starts_with("No ") => Ok((Some(0), rest)),
                    Err(e) => Err(e),
                }
            }
            "score" => {
                let (target, rest) = take(rest).ok_or_else(incomplete)?;
                let (objective, rest) = take(rest).ok_or_else(incomplete)?;
                if self.world.scoreboard.objective(objective).is_none() {
                    return Err(format!("Unknown scoreboard objective '{objective}'"));
                }
                let holders = self.with_exec(exec, |g| g.holders(source, target))?;
                let Some(holder) = holders.first() else {
                    return Ok((Some(0), rest));
                };
                let mine = self
                    .world
                    .scoreboard
                    .score(holder, objective)
                    .map(|s| s.value);
                let (op, rest) = take(rest).ok_or_else(incomplete)?;
                if op == "matches" {
                    let (range, rest) = take(rest).ok_or_else(incomplete)?;
                    let (lo, hi) = int_range(range)?;
                    let ok = mine.is_some_and(|v| {
                        lo.is_none_or(|l| i64::from(v) >= l) && hi.is_none_or(|h| i64::from(v) <= h)
                    });
                    return Ok((Some(i32::from(ok)), rest));
                }
                if !["<", "<=", "=", ">", ">="].contains(&op) {
                    return Err("Incorrect argument for command".into());
                }
                let (other, rest) = take(rest).ok_or_else(incomplete)?;
                let (other_obj, rest) = take(rest).ok_or_else(incomplete)?;
                if self.world.scoreboard.objective(other_obj).is_none() {
                    return Err(format!("Unknown scoreboard objective '{other_obj}'"));
                }
                let others = self.with_exec(exec, |g| g.holders(source, other))?;
                let theirs = others
                    .first()
                    .and_then(|h| self.world.scoreboard.score(h, other_obj))
                    .map(|s| s.value);
                let ok = match (mine, theirs) {
                    (Some(a), Some(b)) => match op {
                        "<" => a < b,
                        "<=" => a <= b,
                        "=" => a == b,
                        ">" => a > b,
                        _ => a >= b,
                    },
                    _ => false,
                };
                Ok((Some(i32::from(ok)), rest))
            }
            "dimension" => {
                let (name, rest) = take(rest).ok_or_else(incomplete)?;
                let key = if name.contains(':') {
                    name.to_owned()
                } else {
                    format!("minecraft:{name}")
                };
                let dim = Dimension::from_key(&key)
                    .ok_or_else(|| format!("Unknown dimension '{name}'"))?;
                Ok((Some(i32::from(exec.dim == dim)), rest))
            }
            "loaded" => {
                let (coords, rest) = take_n(rest, 3).ok_or_else(incomplete)?;
                let pos = self.exec_block_pos(exec, &coords)?;
                Ok((
                    Some(i32::from(
                        exec.dim == self.dim && self.chunks.is_loaded(pos.chunk()),
                    )),
                    rest,
                ))
            }
            "predicate" => {
                let (name, tail) = take(rest).ok_or_else(incomplete)?;
                if super::syntax::has_vanilla_predicate(&super::extra::namespaced(name)) {
                    // COMMAND has no block-state or tool context parameter.
                    Ok((Some(0),tail))
                } else {
                    Err(format!("Unknown predicate '{name}'"))
                }
            }
            "function" => {
                let (name, after) = take(rest).ok_or_else(incomplete)?;
                let ids = if let Some(tag) = name.strip_prefix('#') {
                    self.funcs
                        .resolve_tag(&crate::game::functions::namespaced(tag))
                        .unwrap_or_default()
                } else {
                    let id = crate::game::functions::namespaced(name);
                    if !self.funcs.functions.contains_key(&id) {
                        return Ok((None, after));
                    }
                    vec![id]
                };
                if ids.is_empty() {
                    return Ok((None, after));
                }
                // The isolated call shares a return consumer across the tag;
                // do not add its values like the top-level /function command.
                for id in ids {
                    if let Some((value, _)) =
                        self.with_exec(exec, |g| g.call_function(source, &id, None))?
                    {
                        return Ok((Some(value), after));
                    }
                }
                Ok((Some(0), after))
            }
            "data" => {
                let (target, after) = self.with_exec(exec, |g| g.parse_data_target(source, rest))?;
                let (path, after) = take(after).ok_or_else(incomplete)?;
                let path = super::nbt::Path::parse(path)?;
                Ok((Some(self.data_count(&target, &path)?), after))
            }
            "stopwatch" => {
                let (id, rest) = take(rest).ok_or_else(incomplete)?;
                let (range, rest) = take(rest).ok_or_else(incomplete)?;
                let id = super::world_cmds::full_id(id);
                let (lo, hi) = float_range(range)?;
                let Some(&start) = self.cmd.stopwatches.get(&id) else {
                    return Err(format!("Stopwatch '{id}' does not exist"));
                };
                let seconds = self.world.age.saturating_sub(start) as f64 / 20.0;
                let ok = lo.is_none_or(|l| seconds >= l) && hi.is_none_or(|h| seconds <= h);
                Ok((Some(i32::from(ok)), rest))
            }
            "slots" => {
                let (kind, rest) = take(rest).ok_or_else(incomplete)?;
                if kind == "block" {
                    let (coords, rest) = take_n(rest, 3).ok_or_else(incomplete)?;
                    let (slots, rest) = take(rest).ok_or_else(incomplete)?;
                    let pos = self.exec_block_pos(exec, &coords)?;
                    let Some((items, _)) = self.chunks.container(pos) else {
                        return Err(format!("Source position {}, {}, {} is not a container", pos.x, pos.y, pos.z));
                    };
                    let wanted = super::item_cmd::slot_set(slots, Some(items.len())).unwrap_or_default();
                    return Ok((Some(wanted.len() as i32), rest));
                }
                if kind != "entity" {
                    return Err("Incorrect argument for command".into());
                }
                let (target, rest) = take(rest).ok_or_else(incomplete)?;
                let (slots, rest) = take(rest).ok_or_else(incomplete)?;
                let wanted = slot_list(slots)?;
                let entity = self.select_in(source, exec, target)?;
                let [Ent::Player(_)] = entity[..] else {
                    return Err("Only players have item slots on this server".into());
                };
                Ok((Some(wanted.len() as i32), rest))
            }
            "biome" => {
                let (coords, rest) = take_n(rest, 3).ok_or_else(incomplete)?;
                let (spec, rest) = take(rest).ok_or_else(incomplete)?;
                let pos = self.exec_block_pos(exec, &coords)?;
                if exec.dim != self.dim {
                    return Err("The dimension is not loaded".into());
                }
                let chunk = self.chunks.get(pos.chunk()).ok_or("That position is not loaded")?;
                // Level.getBiome uses the obfuscated world seed and a jittered
                // nearest quart cell, not just floor(block / 4).
                let manager = composter_worldgen::vanilla::biome::BiomeManager::from_world_seed(self.world.seed);
                let (qx, qy, qz) = manager.zoomed_quart(pos.x, pos.y, pos.z);
                let min_y = chunk.min_y();
                let max_y = min_y + chunk.sections.len() as i32 * 16 - 1;
                let sample = BlockPos::new(qx << 2, (qy << 2).clamp(min_y, max_y), qz << 2);
                let current = self.biome_at(sample).ok_or("That position is not loaded")?;
                let filter = super::world_cmds::BiomeFilter::parse(
                    spec, composter_worldgen::vanilla::biome::biome_names()
                ).map_err(|message| {
                    // Brigadier positions ResourceOrTag failures at the end
                    // of the token and prints ten characters of context.
                    let prefix = format!("biome {} {spec}", coords.join(" "));
                    let failure = super::syntax::Failure { message, cursor: prefix.len() };
                    let suffix = if rest.is_empty() { String::new() } else { format!(" {rest}") };
                    format!("{}\n{}", failure.message, failure.context(&(prefix + &suffix)))
                })?;
                let matches = filter.matches(&current);
                Ok((Some(i32::from(matches)), rest))
            }
            "items" => {
                let (kind, rest) = take(rest).ok_or_else(incomplete)?;
                if kind == "block" {
                    let (coords, rest) = take_n(rest, 3).ok_or_else(incomplete)?;
                    let (slots, rest) = take(rest).ok_or_else(incomplete)?;
                    let (predicate, rest) = take(rest).ok_or_else(incomplete)?;
                    let pos = self.exec_block_pos(exec, &coords)?;
                    let wanted_id = (predicate != "*").then(|| {
                        if predicate.contains(':') {
                            predicate.to_owned()
                        } else {
                            format!("minecraft:{predicate}")
                        }
                    });
                    let count = match self.chunks.container(pos) {
                        Some((items, _)) => {
                            let wanted =
                                super::item_cmd::slot_set(slots, Some(items.len())).unwrap_or_default();
                            wanted
                                .iter()
                                .filter_map(|&slot| items.get(usize::from(slot))?.as_ref())
                                .filter(|stack| {
                                    wanted_id
                                        .as_deref()
                                        .is_none_or(|n| composter_data::items::name(stack.item) == Some(n))
                                })
                                .map(|stack| i32::from(stack.count))
                                .sum()
                        }
                        None => 0,
                    };
                    return Ok((Some(count), rest));
                }
                if kind != "entity" {
                    return Err("Incorrect argument for command".into());
                }
                let (target, rest) = take(rest).ok_or_else(incomplete)?;
                let (slots, rest) = take(rest).ok_or_else(incomplete)?;
                let (predicate, rest) = take(rest).ok_or_else(incomplete)?;
                let found = match self.select_in(source, exec, target) {
                    Ok(f) => f,
                    Err(e) if e.starts_with("No ") => return Ok((Some(0), rest)),
                    Err(e) => return Err(e),
                };
                let wanted = slot_list(slots)?;
                let id = (predicate != "*").then(|| {
                    if predicate.contains(':') {
                        predicate.to_owned()
                    } else {
                        format!("minecraft:{predicate}")
                    }
                });
                let mut count = 0;
                for e in found {
                    let Ent::Player(u) = e else { continue };
                    let Some(i) = self.player_index(u) else {
                        continue;
                    };
                    for &slot in &wanted {
                        let at = if slots == "weapon.*" || slots == "weapon.mainhand" {
                            if slot == 0 {
                                self.players[i].held
                            } else {
                                slot
                            }
                        } else {
                            slot
                        };
                        // `countItems`: the total of the matching stacks' counts.
                        if let Some(stack) = &self.players[i].inventory[usize::from(at)]
                            && id
                                .as_deref()
                                .is_none_or(|n| composter_data::items::name(stack.item) == Some(n))
                        {
                            count += i32::from(stack.count);
                        }
                    }
                }
                Ok((Some(count), rest))
            }
            _ => Err("Incorrect argument for command".into()),
        }
    }
}

fn strip_nbt(spec: &str) -> &str {
    spec.split_once('{').map_or(spec, |(head, _)| head)
}

/// The rotation that looks from `from` toward `to`.
pub(super) fn look_at(from: Position, to: Position, keep: Rotation) -> Rotation {
    let (dx, dy, dz) = (to.x - from.x, to.y - from.y, to.z - from.z);
    let horizontal = (dx * dx + dz * dz).sqrt();
    if horizontal == 0.0 && dy == 0.0 {
        return keep;
    }
    Rotation {
        yaw: ((-dx.atan2(dz)).to_degrees() as f32 + 180.0).rem_euclid(360.0) - 180.0,
        pitch: (-dy.atan2(horizontal)).to_degrees() as f32,
    }
}

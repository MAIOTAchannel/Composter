//! `/scoreboard`, `/team`, `/trigger` and the criteria that keep scores up to date.

use std::sync::Arc;

use composter_world::scoreboard::{
    Collision, DISPLAY_SLOTS, Objective, RenderType, Score, Team, Visibility, COLORS,
};

use super::{CommandSource, Game, split_first_token};
use crate::session::ViewUpdate;

/// Criteria whose value the server computes itself.
const READ_ONLY: &[&str] = &["health", "food", "air", "armor", "level", "xp"];

pub(super) fn valid_criteria(name: &str) -> bool {
    matches!(
        name,
        "dummy"
            | "trigger"
            | "deathCount"
            | "playerKillCount"
            | "totalKillCount"
            | "health"
            | "food"
            | "air"
            | "armor"
            | "level"
            | "xp"
    ) || name
        .strip_prefix("teamkill.")
        .or_else(|| name.strip_prefix("killedByTeam."))
        .is_some_and(|c| COLORS.iter().any(|(n, _)| *n == c))
        || super::super::stats::parse_criteria(name).is_some()
}

/// `Mth.floorDiv`.
fn floor_div(a: i32, b: i32) -> i32 {
    let q = a.wrapping_div(b);
    if a.wrapping_rem(b) != 0 && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

fn parse_int(word: &str) -> Result<i32, String> {
    word.parse::<i32>().map_err(|_| {
        if word.parse::<i64>().is_ok() {
            format!("Integer must not be {} than the limit, found {word}", if word.starts_with('-') { "less" } else { "more" })
        } else {
            format!("Invalid integer '{word}'")
        }
    })
}

impl Game {
    /// Marks the scoreboard changed; the clients are told at the end of the tick.
    pub(in crate::game) fn board_changed(&mut self) {
        self.cmd.board_dirty = true;
    }

    /// Sends the scoreboard to the players if it changed.
    pub(in crate::game) fn flush_board(&mut self) {
        if std::mem::take(&mut self.cmd.bars_dirty) {
            self.bars_for_join();
        }
        if !std::mem::take(&mut self.cmd.board_dirty) {
            return;
        }
        let snapshot = Arc::new(self.world.scoreboard.clone());
        for p in &mut self.players {
            if !p.closing {
                p.send(ViewUpdate::Scoreboard(Arc::clone(&snapshot)));
            }
        }
    }

    /// The scoreboard a joining player is shown.
    pub(in crate::game) fn board_for_join(&self) -> Option<ViewUpdate> {
        (!self.world.scoreboard.is_empty())
            .then(|| ViewUpdate::Scoreboard(Arc::new(self.world.scoreboard.clone())))
    }

    pub(in crate::game) fn fail(&mut self, source: CommandSource, text: impl AsRef<str>) {
        self.cmd.success = false;
        self.cmd.result = 0;
        if !self.cmd.forked {
            self.reply(source, text);
        }
    }

    /// Records what the command returned (`execute store`).
    pub(in crate::game) fn finish(&mut self, result: i32, success: bool) {
        self.cmd.result = result;
        self.cmd.success = success;
    }

    fn objective_name(&self, word: &str) -> Result<String, String> {
        if self.world.scoreboard.objective(word).is_some() {
            Ok(word.to_owned())
        } else {
            Err(format!("Unknown scoreboard objective '{word}'"))
        }
    }

    fn writable_objective(&self, word: &str) -> Result<String, String> {
        let name = self.objective_name(word)?;
        let criteria = &self.world.scoreboard.objective(&name).map_or("", |o| &o.criteria[..]);
        if READ_ONLY.contains(criteria) {
            return Err(format!("The objective '{name}' is read-only"));
        }
        Ok(name)
    }

    fn objective_label(&self, name: &str) -> String {
        self.world
            .scoreboard
            .objective(name)
            .map_or_else(|| name.to_owned(), |o| {
                // RconConsoleSource consumes Component.getString(): no synthetic
                // style reset. Keep the in-game chat formatting unchanged.
                let reset = if self.rcon_capture.is_some() { "" } else { "§r" };
                format!("[{}{reset}]", o.display_name)
            })
    }

    pub(in crate::game) fn cmd_scoreboard(&mut self, source: CommandSource, rest: &str) {
        let Some((group, rest)) = split_first_token(rest) else {
            self.reply(source, "Unknown or incomplete command, see below for error");
            return;
        };
        let result = match group {
            "objectives" => self.board_objectives(source, rest),
            "players" => self.board_players(source, rest),
            _ => Err("Unknown or incomplete command, see below for error".to_owned()),
        };
        if let Err(e) = result {
            self.fail(source, e);
        }
    }

    fn board_objectives(&mut self, source: CommandSource, rest: &str) -> Result<(), String> {
        let Some((action, rest)) = split_first_token(rest) else {
            return Err("Unknown or incomplete command, see below for error".into());
        };
        match action {
            "list" => {
                let board = &self.world.scoreboard;
                if board.objectives.is_empty() {
                    self.reply_success(source, "There are no objectives".into(), false);
                    self.finish(0, true);
                } else {
                    let names: Vec<String> = board
                        .objectives
                        .iter()
                        .map(|o| format!("[{}]", o.display_name))
                        .collect();
                    let n = names.len();
                    self.reply_success(
                        source,
                        format!("There are {n} objective(s): {}", names.join(", ")),
                        false,
                    );
                    self.finish(n as i32, true);
                }
            }
            "add" => {
                let (name, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let (criteria, display) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                if !name.chars().all(|c| c.is_ascii_alphanumeric() || "_-.+".contains(c)) {
                    return Err(format!("Invalid objective name '{name}'"));
                }
                if self.world.scoreboard.objective(name).is_some() {
                    return Err("An objective already exists by that name".into());
                }
                if !valid_criteria(criteria) {
                    return Err(format!("Unknown criteria '{criteria}'"));
                }
                let display_name = if display.is_empty() {
                    name.to_owned()
                } else {
                    self.parse_component(source, display)?
                };
                self.world.scoreboard.objectives.push(Objective {
                    name: name.to_owned(),
                    display_name,
                    criteria: criteria.to_owned(),
                    render: if criteria == "health" { RenderType::Hearts } else { RenderType::Integer },
                    auto_update: false,
                });
                self.board_changed();
                let label = self.objective_label(name);
                self.reply_success(source, format!("Created new objective {label}"), true);
                self.finish(1, true);
            }
            "remove" => {
                let (name, _) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let name = self.objective_name(name)?;
                let label = self.objective_label(&name);
                self.world.scoreboard.remove_objective(&name);
                self.board_changed();
                self.reply_success(source, format!("Removed objective {label}"), true);
                let remaining = self.world.scoreboard.objectives.len() as i32;
                self.finish(remaining, true);
            }
            "setdisplay" => {
                let (slot, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                if !DISPLAY_SLOTS.contains(&slot) {
                    return Err(format!("Unknown display slot '{slot}'"));
                }
                match split_first_token(rest) {
                    None => {
                        if self.world.scoreboard.display.remove(slot).is_none() {
                            return Err("Nothing changed. That display slot is already empty".into());
                        }
                        self.board_changed();
                        self.reply_success(source, format!("Cleared any objectives in display slot {slot}"), true);
                        self.finish(0, true);
                    }
                    Some((name, _)) => {
                        let name = self.objective_name(name)?;
                        if self.world.scoreboard.display.get(slot) == Some(&name) {
                            return Err("Nothing changed. That display slot is already showing that objective".into());
                        }
                        self.world.scoreboard.display.insert(slot.to_owned(), name.clone());
                        self.board_changed();
                        let display = self
                            .world
                            .scoreboard
                            .objective(&name)
                            .map_or_else(|| name.clone(), |o| o.display_name.clone());
                        self.reply_success(
                            source,
                            format!("Set display slot {slot} to show objective {display}"),
                            true,
                        );
                        self.finish(0, true);
                    }
                }
            }
            "modify" => {
                let (name, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let name = self.objective_name(name)?;
                let (what, value) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                match what {
                    "displayname" => {
                        let text = self.parse_component(source, value)?;
                        if let Some(o) = self.world.scoreboard.objectives.iter_mut().find(|o| o.name == name) {
                            o.display_name = text;
                        }
                        self.board_changed();
                        let label = self.objective_label(&name);
                        self.reply_success(source, format!("Changed the display name of {name} to {label}"), true);
                    }
                    "rendertype" => {
                        let render = RenderType::parse(value.trim()).ok_or("Incorrect argument for command")?;
                        if let Some(o) = self.world.scoreboard.objectives.iter_mut().find(|o| o.name == name) {
                            o.render = render;
                        }
                        self.board_changed();
                        let label = self.objective_label(&name);
                        self.reply_success(source, format!("Changed the render type of objective {label}"), true);
                    }
                    "displayautoupdate" => {
                        let on = match value.trim() {
                            "true" => true,
                            "false" => false,
                            other => return Err(format!("Invalid boolean, expected 'true' or 'false' but found '{other}'")),
                        };
                        if let Some(o) = self.world.scoreboard.objectives.iter_mut().find(|o| o.name == name) {
                            o.auto_update = on;
                        }
                        self.board_changed();
                        let label = self.objective_label(&name);
                        self.reply_success(
                            source,
                            format!(
                                "Display name of objective {label} {} auto-update",
                                if on { "will now" } else { "will no longer" }
                            ),
                            true,
                        );
                    }
                    "numberformat" => return Err("Number formats are not supported".into()),
                    _ => return Err("Incorrect argument for command".into()),
                }
                self.finish(0, true);
            }
            _ => return Err("Unknown or incomplete command, see below for error".into()),
        }
        Ok(())
    }

    fn board_players(&mut self, source: CommandSource, rest: &str) -> Result<(), String> {
        let Some((action, rest)) = split_first_token(rest) else {
            return Err("Unknown or incomplete command, see below for error".into());
        };
        match action {
            "list" => {
                if let Some((target, _)) = split_first_token(rest) {
                    let holders = self.holders(source, target)?;
                    let holder = holders.into_iter().next().ok_or("No entity was found")?;
                    let scores: Vec<(String, i32)> = self
                        .world
                        .scoreboard
                        .scores
                        .get(&holder)
                        .map(|m| m.iter().map(|(o, s)| (o.clone(), s.value)).collect())
                        .unwrap_or_default();
                    if scores.is_empty() {
                        self.reply_success(source, format!("{holder} has no scores to show"), false);
                        self.finish(0, true);
                    } else {
                        let mut text = format!("{holder} has {} score(s):", scores.len());
                        for (o, v) in &scores {
                            text.push_str(&format!("\n- {}: {v}", self.objective_label(o)));
                        }
                        self.reply_success(source, text, false);
                        self.finish(scores.len() as i32, true);
                    }
                } else {
                    let names: Vec<String> = self.world.scoreboard.scores.keys().cloned().collect();
                    if names.is_empty() {
                        self.reply_success(source, "There are no tracked entities".into(), false);
                        self.finish(0, true);
                    } else {
                        let n = names.len();
                        self.reply_success(
                            source,
                            format!("There are {n} tracked entity/entities: {}", names.join(", ")),
                            false,
                        );
                        self.finish(n as i32, true);
                    }
                }
            }
            "get" => {
                let (target, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let (objective, _) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let holder = self.single_holder(source, target)?;
                let objective = self.objective_name(objective)?;
                let score = self
                    .world
                    .scoreboard
                    .score(&holder, &objective)
                    .ok_or_else(|| format!("Can't get value of {objective} for {holder}; none is set"))?;
                let label = self.objective_label(&objective);
                self.reply_success(source, format!("{holder} has {} {label}", score.value), false);
                self.finish(score.value, true);
            }
            "set" | "add" | "remove" => {
                let (targets, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let (objective, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let (amount, _) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let amount = parse_int(amount)?;
                if action != "set" && amount < 0 {
                    return Err(format!("Integer must not be less than 0, found {amount}"));
                }
                let holders = self.holders(source, targets)?;
                let objective = self.writable_objective(objective)?;
                let mut last = 0;
                for holder in &holders {
                    let current = self.world.scoreboard.score(holder, &objective).map_or(0, |s| s.value);
                    last = match action {
                        "set" => amount,
                        "add" => current.wrapping_add(amount),
                        _ => current.wrapping_sub(amount),
                    };
                    self.world.scoreboard.set_score(holder, &objective, last);
                }
                self.board_changed();
                let label = self.objective_label(&objective);
                let text = match (action, holders.len()) {
                    ("set", 1) => format!("Set {label} for {} to {last}", holders[0]),
                    ("set", n) => format!("Set {label} for {n} entities to {amount}"),
                    ("add", 1) => format!("Added {amount} to {label} for {} (now {last})", holders[0]),
                    ("add", n) => format!("Added {amount} to {label} for {n} entities"),
                    (_, 1) => format!("Removed {amount} from {label} for {} (now {last})", holders[0]),
                    (_, n) => format!("Removed {amount} from {label} for {n} entities"),
                };
                self.reply_success(source, text, true);
                self.finish(if holders.len() == 1 { last } else { holders.len() as i32 }, true);
            }
            "reset" => {
                let (targets, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let holders = self.holders(source, targets)?;
                let objective = match split_first_token(rest) {
                    Some((o, _)) => Some(self.objective_name(o)?),
                    None => None,
                };
                for h in &holders {
                    self.world.scoreboard.reset_score(h, objective.as_deref());
                }
                self.board_changed();
                let text = match (&objective, holders.len()) {
                    (None, 1) => format!("Reset all scores for {}", holders[0]),
                    (None, n) => format!("Reset all scores for {n} entities"),
                    (Some(o), 1) => format!("Reset {} for {}", self.objective_label(o), holders[0]),
                    (Some(o), n) => format!("Reset {} for {n} entities", self.objective_label(o)),
                };
                self.reply_success(source, text, true);
                self.finish(holders.len() as i32, true);
            }
            "enable" => {
                let (targets, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let (objective, _) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let holders = self.holders(source, targets)?;
                let objective = self.objective_name(objective)?;
                if self.world.scoreboard.objective(&objective).is_none_or(|o| o.criteria != "trigger") {
                    return Err("Can only enable trigger-type objectives".into());
                }
                let mut changed = 0;
                for h in &holders {
                    let entry = self
                        .world
                        .scoreboard
                        .scores
                        .entry(h.clone())
                        .or_default()
                        .entry(objective.clone())
                        .or_insert(Score { value: 0, locked: true });
                    if entry.locked {
                        entry.locked = false;
                        changed += 1;
                    }
                }
                if changed == 0 {
                    return Err("Nothing changed, that trigger is already enabled".into());
                }
                self.board_changed();
                let label = self.objective_label(&objective);
                let text = if holders.len() == 1 {
                    format!("Enabled trigger {label} for {}", holders[0])
                } else {
                    format!("Enabled trigger {label} for {} entities", holders.len())
                };
                self.reply_success(source, text, true);
                self.finish(holders.len() as i32, true);
            }
            "operation" => {
                let (targets, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let (target_obj, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let (op, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let (sources, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let (source_obj, _) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                if !matches!(op, "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "<" | ">" | "><") {
                    return Err("Incorrect argument for command".into());
                }
                let targets = self.holders(source, targets)?;
                let target_obj = self.writable_objective(target_obj)?;
                let sources = self.holders(source, sources)?;
                let source_obj = self.objective_name(source_obj)?;
                let mut total = 0i64;
                let mut last = 0;
                for t in &targets {
                    for s in &sources {
                        let mut a = self.world.scoreboard.score(t, &target_obj).map_or(0, |x| x.value);
                        let mut b = self.world.scoreboard.score(s, &source_obj).map_or(0, |x| x.value);
                        match op {
                            "=" => a = b,
                            "+=" => a = a.wrapping_add(b),
                            "-=" => a = a.wrapping_sub(b),
                            "*=" => a = a.wrapping_mul(b),
                            "/=" => {
                                if b == 0 {
                                    return Err("Cannot divide by zero".into());
                                }
                                a = floor_div(a, b);
                            }
                            "%=" => {
                                if b == 0 {
                                    return Err("Cannot divide by zero".into());
                                }
                                a = a.wrapping_sub(floor_div(a, b).wrapping_mul(b));
                            }
                            "<" => a = a.min(b),
                            ">" => a = a.max(b),
                            _ => {
                                std::mem::swap(&mut a, &mut b);
                                self.world.scoreboard.set_score(s, &source_obj, b);
                            }
                        }
                        self.world.scoreboard.set_score(t, &target_obj, a);
                        last = a;
                        total += i64::from(a);
                    }
                }
                let _ = total;
                self.board_changed();
                let label = self.objective_label(&target_obj);
                let text = if targets.len() == 1 {
                    format!("Set {label} for {} to {last}", targets[0])
                } else {
                    format!("Operation applied to {label} for {} entities", targets.len())
                };
                self.reply_success(source, text, true);
                self.finish(last, true);
            }
            "display" => return Err("Score display names and number formats are not supported".into()),
            _ => return Err("Unknown or incomplete command, see below for error".into()),
        }
        Ok(())
    }

    fn single_holder(&mut self, source: CommandSource, text: &str) -> Result<String, String> {
        let holders = self.holders(source, text)?;
        match holders.len() {
            1 => Ok(holders.into_iter().next().unwrap_or_default()),
            0 => Err("No entity was found".into()),
            _ => Err("Only one entity is allowed, but the provided selector allows more than one".into()),
        }
    }

    // ---- /trigger ----

    pub(in crate::game) fn cmd_trigger(&mut self, source: CommandSource, rest: &str) {
        let Some(super::selector::Ent::Player(uuid)) = self.ctx(source).executor else {
            return self.fail(source, "A player is required to run this command here");
        };
        let words: Vec<&str> = rest.split_whitespace().collect();
        let Some(objective) = words.first() else {
            return self.fail(source, "Incorrect argument for command");
        };
        let Ok(name) = self.objective_name(objective) else {
            return self.fail(source, format!("Unknown scoreboard objective '{objective}'"));
        };
        let holder = self.ent_label(super::selector::Ent::Player(uuid));
        let is_trigger = self.world.scoreboard.objective(&name).is_some_and(|o| o.criteria == "trigger");
        let enabled = self.world.scoreboard.score(&holder, &name).is_some_and(|s| !s.locked);
        if !is_trigger {
            return self.fail(source, "You can only trigger objectives that are 'trigger' type");
        }
        if !enabled {
            return self.fail(source, "You cannot trigger this objective yet");
        }
        let current = self.world.scoreboard.score(&holder, &name).map_or(0, |s| s.value);
        let value = match words.as_slice() {
            [_] => current.wrapping_add(1),
            [_, "add", n] => match parse_int(n) {
                Ok(n) => current.wrapping_add(n),
                Err(e) => return self.fail(source, e),
            },
            [_, "set", n] => match parse_int(n) {
                Ok(n) => n,
                Err(e) => return self.fail(source, e),
            },
            _ => return self.fail(source, "Incorrect argument for command"),
        };
        self.world.scoreboard.set_score(&holder, &name, value);
        if let Some(e) = self.world.scoreboard.scores.get_mut(&holder).and_then(|m| m.get_mut(&name)) {
            e.locked = true;
        }
        self.board_changed();
        let label = self.objective_label(&name);
        let text = match words.as_slice() {
            [_] => format!("Triggered {label}"),
            [_, "add", n] => format!("Triggered {label} (added {n} to value)"),
            _ => format!("Triggered {label} (set value to {value})"),
        };
        self.reply_success(source, text, true);
        self.finish(value, true);
    }

    // ---- criteria ----

    /// Keeps the scores of the `health`, `food`, `air`, `armor`, `level` and `xp` criteria.
    pub(in crate::game) fn update_criteria(&mut self) {
        let auto: Vec<(String, String)> = self
            .world
            .scoreboard
            .objectives
            .iter()
            .filter(|o| READ_ONLY.contains(&o.criteria.as_str()))
            .map(|o| (o.name.clone(), o.criteria.clone()))
            .collect();
        if auto.is_empty() {
            return;
        }
        let mut changed = false;
        for (objective, criteria) in &auto {
            for i in 0..self.players.len() {
                let p = &self.players[i];
                if p.closing {
                    continue;
                }
                let value = match criteria.as_str() {
                    "health" => p.health.ceil() as i32,
                    "food" => i32::from(p.food),
                    "air" => i32::from(p.air_supply),
                    "level" => p.xp.level,
                    "xp" => p.xp.total,
                    _ => super::super::health::armor_totals(p).0.ceil() as i32,
                };
                let name = p.profile.name.clone();
                if self.world.scoreboard.score(&name, objective).map(|s| s.value) != Some(value) {
                    self.world.scoreboard.set_score(&name, objective, value);
                    changed = true;
                }
            }
        }
        if changed {
            self.board_changed();
        }
    }

    /// Bumps `criteria` for `holder` (`deathCount`, `playerKillCount`, `totalKillCount`).
    pub(in crate::game) fn score_event(&mut self, holder: &str, criteria: &str) {
        let objectives: Vec<String> = self
            .world
            .scoreboard
            .objectives
            .iter()
            .filter(|o| o.criteria == criteria)
            .map(|o| o.name.clone())
            .collect();
        if objectives.is_empty() {
            return;
        }
        for o in objectives {
            let now = self.world.scoreboard.score(holder, &o).map_or(0, |s| s.value);
            self.world.scoreboard.set_score(holder, &o, now.wrapping_add(1));
        }
        self.board_changed();
    }

    // ---- /team ----

    pub(in crate::game) fn cmd_team(&mut self, source: CommandSource, rest: &str) {
        if let Err(e) = self.team_command(source, rest) {
            self.fail(source, e);
        }
    }

    fn team_name(&self, word: &str) -> Result<String, String> {
        if self.world.scoreboard.team(word).is_some() {
            Ok(word.to_owned())
        } else {
            Err(format!("Unknown team '{word}'"))
        }
    }

    fn team_command(&mut self, source: CommandSource, rest: &str) -> Result<(), String> {
        let (action, rest) = split_first_token(rest).ok_or("Unknown or incomplete command, see below for error")?;
        match action {
            "list" => {
                let board = &self.world.scoreboard;
                if let Some((name, _)) = split_first_token(rest) {
                    let name = self.team_name(name)?;
                    let team = board.team(&name).ok_or("Unknown team")?;
                    if team.members.is_empty() {
                        self.reply_success(source, format!("Team [{}] has no members", team.display_name), false);
                        self.finish(0, true);
                    } else {
                        let n = team.members.len();
                        let members = team.members.iter().cloned().collect::<Vec<_>>().join(", ");
                        let text = format!("Team [{}] has {n} member(s): {members}", team.display_name);
                        self.reply_success(source, text, false);
                        self.finish(n as i32, true);
                    }
                } else if board.teams.is_empty() {
                    self.reply_success(source, "There are no teams".into(), false);
                    self.finish(0, true);
                } else {
                    let names: Vec<String> = board.teams.iter().map(|t| format!("[{}]", t.display_name)).collect();
                    let n = names.len();
                    self.reply_success(source, format!("There are {n} team(s): {}", names.join(", ")), false);
                    self.finish(n as i32, true);
                }
            }
            "add" => {
                let (name, display) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                if self.world.scoreboard.team(name).is_some() {
                    return Err("A team already exists by that name".into());
                }
                let mut team = Team::new(name);
                if !display.is_empty() {
                    team.display_name = self.parse_component(source, display)?;
                }
                let label = format!("[{}]", team.display_name);
                self.world.scoreboard.teams.push(team);
                self.board_changed();
                self.reply_success(source, format!("Created team {label}"), true);
                self.finish(1, true);
            }
            "remove" => {
                let (name, _) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let name = self.team_name(name)?;
                let label = self.world.scoreboard.team(&name).map(|t| format!("[{}]", t.display_name)).unwrap_or_default();
                self.world.scoreboard.teams.retain(|t| t.name != name);
                self.board_changed();
                self.reply_success(source, format!("Removed team {label}"), true);
                let n = self.world.scoreboard.teams.len() as i32;
                self.finish(n, true);
            }
            "empty" => {
                let (name, _) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let name = self.team_name(name)?;
                let team = self.world.scoreboard.team_mut(&name).ok_or("Unknown team")?;
                if team.members.is_empty() {
                    return Err("Nothing changed. That team is already empty".into());
                }
                let n = team.members.len();
                team.members.clear();
                let label = format!("[{}]", team.display_name);
                self.board_changed();
                self.reply_success(source, format!("Removed {n} member(s) from team {label}"), true);
                self.finish(n as i32, true);
            }
            "join" => {
                let (name, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let name = self.team_name(name)?;
                let members = match split_first_token(rest) {
                    Some((t, _)) => self.holders(source, t)?,
                    None => match source {
                        CommandSource::Player(u) => vec![self.ent_label(super::selector::Ent::Player(u))],
                        CommandSource::Console => return Err("No entity was found".into()),
                    },
                };
                for m in &members {
                    for t in &mut self.world.scoreboard.teams {
                        t.members.remove(m);
                    }
                    if let Some(t) = self.world.scoreboard.team_mut(&name) {
                        t.members.insert(m.clone());
                    }
                }
                self.board_changed();
                let label = self.world.scoreboard.team(&name).map(|t| format!("[{}]", t.display_name)).unwrap_or_default();
                let text = if members.len() == 1 {
                    format!("Added {} to team {label}", members[0])
                } else {
                    format!("Added {} members to team {label}", members.len())
                };
                self.reply_success(source, text, true);
                self.finish(members.len() as i32, true);
            }
            "leave" => {
                let members = self.holders(source, rest.split_whitespace().next().ok_or("Incorrect argument for command")?)?;
                let mut removed = 0;
                for m in &members {
                    for t in &mut self.world.scoreboard.teams {
                        if t.members.remove(m) {
                            removed += 1;
                        }
                    }
                }
                if removed == 0 {
                    return Err("Nothing changed. Those entities aren't on any team".into());
                }
                self.board_changed();
                let text = if members.len() == 1 {
                    format!("Removed {} from any team", members[0])
                } else {
                    format!("Removed {} members from any team", members.len())
                };
                self.reply_success(source, text, true);
                self.finish(removed, true);
            }
            "modify" => {
                let (name, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let name = self.team_name(name)?;
                let (option, value) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let value = value.trim();
                let label = self.world.scoreboard.team(&name).map(|t| format!("[{}]", t.display_name)).unwrap_or_default();
                let nothing = || "Nothing changed. That team already has that value".to_owned();
                let bool_arg = |v: &str| match v {
                    "true" => Ok(true),
                    "false" => Ok(false),
                    other => Err(format!("Invalid boolean, expected 'true' or 'false' but found '{other}'")),
                };
                let text: String = match option {
                    "displayName" => {
                        let t = self.parse_component(source, value)?;
                        let team = self.world.scoreboard.team_mut(&name).ok_or("Unknown team")?;
                        team.display_name = t.clone();
                        format!("Changed team display name to {t}")
                    }
                    "prefix" | "suffix" => {
                        let t = self.parse_component(source, value)?;
                        let team = self.world.scoreboard.team_mut(&name).ok_or("Unknown team")?;
                        if option == "prefix" {
                            team.prefix = t.clone();
                            format!("Changed team prefix to {t}")
                        } else {
                            team.suffix = t.clone();
                            format!("Changed team suffix to {t}")
                        }
                    }
                    "color" => {
                        let color = if value == "reset" {
                            None
                        } else {
                            Some(
                                COLORS
                                    .iter()
                                    .find(|(n, _)| *n == value)
                                    .map(|(n, _)| *n)
                                    .ok_or_else(|| format!("Unknown color '{value}'"))?,
                            )
                        };
                        let team = self.world.scoreboard.team_mut(&name).ok_or("Unknown team")?;
                        team.color = color;
                        format!("Updated the color for team {label} to {}", color.unwrap_or("reset"))
                    }
                    "friendlyFire" => {
                        let on = bool_arg(value)?;
                        let team = self.world.scoreboard.team_mut(&name).ok_or("Unknown team")?;
                        if team.friendly_fire == on {
                            return Err(if on { "Nothing changed. Friendly fire is already enabled for that team".into() } else { "Nothing changed. Friendly fire is already disabled for that team".into() });
                        }
                        team.friendly_fire = on;
                        format!("{} friendly fire for team {label}", if on { "Enabled" } else { "Disabled" })
                    }
                    "seeFriendlyInvisibles" => {
                        let on = bool_arg(value)?;
                        let team = self.world.scoreboard.team_mut(&name).ok_or("Unknown team")?;
                        if team.see_friendly_invisibles == on {
                            return Err(nothing());
                        }
                        team.see_friendly_invisibles = on;
                        format!(
                            "Team {label} {} see invisible teammates",
                            if on { "can now" } else { "can no longer" }
                        )
                    }
                    "nametagVisibility" | "deathMessageVisibility" => {
                        let v = Visibility::parse(value).ok_or_else(|| format!("Unknown visibility '{value}'"))?;
                        let team = self.world.scoreboard.team_mut(&name).ok_or("Unknown team")?;
                        let slot = if option == "nametagVisibility" {
                            &mut team.name_tag_visibility
                        } else {
                            &mut team.death_message_visibility
                        };
                        if *slot == v {
                            return Err(nothing());
                        }
                        *slot = v;
                        let shown = match v {
                            Visibility::Always => "Always",
                            Visibility::Never => "Never",
                            Visibility::HideForOtherTeams => "Hide for other teams",
                            Visibility::HideForOwnTeam => "Hide for own team",
                        };
                        if option == "nametagVisibility" {
                            format!("Nametag visibility for team {label} is now \"{shown}\"")
                        } else {
                            format!("Death message visibility for team {label} is now \"{shown}\"")
                        }
                    }
                    "collisionRule" => {
                        let v = Collision::parse(value).ok_or_else(|| format!("Unknown collision rule '{value}'"))?;
                        let team = self.world.scoreboard.team_mut(&name).ok_or("Unknown team")?;
                        if team.collision == v {
                            return Err(nothing());
                        }
                        team.collision = v;
                        let shown = match v {
                            Collision::Always => "Always",
                            Collision::Never => "Never",
                            Collision::PushOtherTeams => "Push other teams",
                            Collision::PushOwnTeam => "Push own team",
                        };
                        format!("Collision rule for team {label} is now \"{shown}\"")
                    }
                    _ => return Err("Incorrect argument for command".into()),
                };
                self.board_changed();
                self.reply_success(source, text, true);
                self.finish(1, true);
            }
            _ => return Err("Unknown or incomplete command, see below for error".into()),
        }
        Ok(())
    }

    /// `/teammsg`: a message to the members of the sender's team.
    pub(in crate::game) fn cmd_teammsg(&mut self, source: CommandSource, rest: &str) {
        let Some(sender) = self.ctx(source).executor else {
            return self.fail(source, "An entity is required to run this command here");
        };
        if rest.is_empty() {
            return self.fail(source, "Incorrect argument for command");
        }
        let me = self.ent_label(sender);
        let holder = self.ent_holder(sender);
        let Some(team) = self.world.scoreboard.team_of(&holder).cloned() else {
            return self.fail(source, "You must be on a team to message your team");
        };
        let line = format!("[{}] <{me}> {rest}", team.display_name);
        let mut sent = 0;
        for p in &mut self.players {
            if !p.closing && team.members.contains(&p.profile.name) {
                let message = if sender == super::selector::Ent::Player(p.profile.uuid) {
                    format!("-> {line}")
                } else {
                    line.clone()
                };
                p.send(ViewUpdate::SystemMessage(message));
                sent += 1;
            }
        }
        self.finish(sent, true);
    }
}

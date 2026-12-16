//! The execution context of a command and the entity selector engine (`@a @p @r @e @s @n` with
//! every argument of `EntitySelectorOptions` the server can answer).

use std::collections::{BTreeSet, HashMap};

use composter_world::{Dimension, GameMode};
use uuid::Uuid;

use super::{CommandSource, Game, Position, Rotation, parse_position};

/// An entity a command can address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::game) enum Ent {
    Player(Uuid),
    Mob(i32),
    Item(i32),
    /// A display, interaction, marker, evoker fangs, leash knot or ominous item spawner.
    Special(i32),
    /// A native armor stand, not a simulated living mob.
    Stand(i32),
}

/// `CommandSourceStack`: who runs a command, where and with what rights.
#[derive(Debug, Clone)]
pub(in crate::game) struct Exec {
    /// Who receives the feedback.
    pub reply_to: CommandSource,
    pub executor: Option<Ent>,
    pub pos: Position,
    pub rot: Rotation,
    pub dim: Dimension,
    pub op: bool,
    /// The permission level (0..=4).
    pub level: u8,
    /// `anchored eyes`.
    pub eyes: bool,
}

/// State the commands keep in memory only.
#[derive(Default)]
pub(in crate::game) struct CommandState {
    /// Entity tags (`/tag`), by entity uuid.
    pub tags: HashMap<Uuid, BTreeSet<String>>,
    /// The result and success of the command that ran last (`execute store`).
    pub result: i32,
    pub success: bool,
    /// A forked execute branch reports failure to its result consumer, not to chat.
    pub forked: bool,
    /// Commands the `schedule` command queued: due tick, function name.
    /// Custom boss bars by id.
    pub bossbars: Vec<composter_world::scoreboard::CustomBar>,
    /// Command storage (`/data ... storage`), by namespaced id.
    pub storage: std::collections::BTreeMap<String, composter_nbt::Compound>,
    /// `/tick` state: the target rate, freezing, stepping and sprinting.
    pub tick: super::tick_cmd::TickManager,
    /// Stopwatches (`/stopwatch`): the world age they started at.
    pub stopwatches: std::collections::BTreeMap<String, u64>,
    /// Running profilers (`/perf`, `/debug`): the world age they started at.
    pub profiler: std::collections::BTreeMap<String, u64>,
    /// Waypoint icons set by /waypoint modify, by entity uuid.
    pub waypoints: HashMap<Uuid, super::extra::WaypointIcon>,
    /// Post-processing effects of /posteffect, by player uuid.
    pub post_effects: HashMap<Uuid, Vec<String>>,
    /// `trigger` scores enabled this session are kept in the scoreboard; nothing here.
    pub idle_timeout: i32,
    /// `save-off`: autosaves are skipped.
    pub save_off: bool,
    /// Random sequences of `/random` (`reset`).
    pub sequences: HashMap<String, u64>,
    /// Per-player scoreboard values last sent to the client, to send only the changes.
    /// Commands run by `execute` in this chain (`max_command_sequence_length`).
    pub chain: u32,
    /// Function executions that suppress the command output (`withSuppressedOutput`).
    pub silent: u32,
    /// Set by `/return` inside a function: the value the running frame returns.
    pub ret: Option<(i32, bool)>,
    /// Depth of the `execute` recursion.
    pub depth: u32,
    pub banned: Vec<composter_world::persist::AccessEntry>,
    pub banned_ips: Vec<composter_world::persist::AccessEntry>,
    pub allowed: Vec<composter_world::persist::AccessEntry>,
    pub whitelist_on: bool,
    pub bars_dirty: bool,
    pub board_dirty: bool,
    pub title_times: HashMap<Uuid, (u32, u32, u32)>,
    pub subtitles: HashMap<Uuid, String>,
    /// The command block source of the command that is running (see `command_blocks`).
    pub block: Option<crate::game::command_blocks::BlockOutput>,
}

#[derive(Clone, Copy, Default)]
struct Range {
    min: Option<f64>,
    max: Option<f64>,
}

impl Range {
    fn parse(text: &str) -> Result<Self, String> {
        let num = |s: &str| -> Result<Option<f64>, String> {
            if s.is_empty() {
                Ok(None)
            } else {
                s.parse::<f64>()
                    .map(Some)
                    .map_err(|_| format!("Invalid number '{s}'"))
            }
        };
        match text.split_once("..") {
            Some((lo, hi)) => {
                let (min, max) = (num(lo)?, num(hi)?);
                if min.is_none() && max.is_none() {
                    return Err("Expected value or range of values".into());
                }
                if let (Some(a), Some(b)) = (min, max)
                    && a > b
                {
                    return Err("Min cannot be bigger than max".into());
                }
                Ok(Self { min, max })
            }
            None => {
                let v = num(text)?.ok_or("Expected value or range of values")?;
                Ok(Self {
                    min: Some(v),
                    max: Some(v),
                })
            }
        }
    }

    fn contains(self, v: f64) -> bool {
        self.min.is_none_or(|m| v >= m) && self.max.is_none_or(|m| v <= m)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Nearest,
    Furthest,
    Random,
    Arbitrary,
}

struct Selector {
    kind: char,
    x: Option<f64>,
    y: Option<f64>,
    z: Option<f64>,
    distance: Option<Range>,
    delta: Option<(f64, f64, f64)>,
    scores: Vec<(String, Range)>,
    tags: Vec<(bool, String)>,
    nbt: Vec<(bool, composter_nbt::Tag)>,
    teams: Vec<(bool, String)>,
    names: Vec<(bool, String)>,
    types: Vec<(bool, String)>,
    level: Option<Range>,
    modes: Vec<(bool, GameMode)>,
    x_rot: Option<Range>,
    y_rot: Option<Range>,
    limit: Option<usize>,
    sort: Option<Sort>,
    never: bool,
    uuid: Option<Uuid>,
}

/// Splits `a=b,c={d=e,f=g},h="i,j"` at the top-level commas.
fn split_args(text: &str) -> Result<Vec<&str>, String> {
    let mut parts = Vec::new();
    let (mut depth, mut quote, mut start) = (0i32, None::<char>, 0usize);
    let mut escaped = false;
    for (i, c) in text.char_indices() {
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
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if quote.is_some() || depth != 0 {
        return Err("Expected end of options".into());
    }
    parts.push(&text[start..]);
    Ok(parts)
}

fn unquote(value: &str) -> String {
    let v = value.trim();
    if v.len() >= 2
        && (v.starts_with('"') && v.ends_with('"') || v.starts_with('\'') && v.ends_with('\''))
    {
        v[1..v.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        v.to_owned()
    }
}

fn negated(value: &str) -> (bool, &str) {
    match value.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, value),
    }
}

/// Return whether an explicit positive type filter restricts a selector to players.
/// Reuse the parsed options; a tag or quoted name containing "type=player" is not a filter.
pub(super) fn validate(text: &str) -> Result<bool, String> {
    let sel = parse_selector(text)?;
    Ok(sel.types.iter().any(|(neg, name)| !neg && name == "minecraft:player"))
}

fn parse_selector(text: &str) -> Result<Selector, String> {
    let mut chars = text.chars();
    chars.next();
    let kind = chars.next().ok_or("Missing selector type")?;
    if !matches!(kind, 'a' | 'p' | 'r' | 'e' | 's' | 'n') {
        return Err(format!("Unknown selector type '@{kind}'"));
    }
    let rest = &text[2..];
    let mut sel = Selector {
        kind,
        x: None,
        y: None,
        z: None,
        distance: None,
        delta: None,
        scores: Vec::new(),
        tags: Vec::new(),
        nbt: Vec::new(),
        teams: Vec::new(),
        names: Vec::new(),
        types: Vec::new(),
        level: None,
        modes: Vec::new(),
        x_rot: None,
        y_rot: None,
        limit: None,
        sort: None,
        never: false,
        uuid: None,
    };
    if rest.is_empty() {
        return Ok(sel);
    }
    let inner = rest
        .strip_prefix('[')
        .and_then(|r| r.strip_suffix(']'))
        .ok_or("Expected end of options")?;
    if inner.trim().is_empty() {
        return Ok(sel);
    }
    let num = |v: &str| {
        v.trim()
            .parse::<f64>()
            .map_err(|_| format!("Invalid double '{v}'"))
    };
    let (mut dx, mut dy, mut dz) = (None, None, None);
    for part in split_args(inner)? {
        let (key, value) = part
            .split_once('=')
            .ok_or_else(|| format!("Expected value for option '{}'", part.trim()))?;
        let (key, value) = (key.trim(), value.trim());
        match key {
            "x" => sel.x = Some(num(value)?),
            "y" => sel.y = Some(num(value)?),
            "z" => sel.z = Some(num(value)?),
            "dx" => dx = Some(num(value)?),
            "dy" => dy = Some(num(value)?),
            "dz" => dz = Some(num(value)?),
            "distance" => {
                let r = Range::parse(value)?;
                if r.min.is_some_and(|m| m < 0.0) || r.max.is_some_and(|m| m < 0.0) {
                    return Err("Distance cannot be negative".into());
                }
                sel.distance = Some(r);
            }
            "level" => {
                let r = Range::parse(value)?;
                if r.min.is_some_and(|m| m < 0.0) || r.max.is_some_and(|m| m < 0.0) {
                    return Err("Level cannot be negative".into());
                }
                sel.level = Some(r);
            }
            "x_rotation" => sel.x_rot = Some(Range::parse(value)?),
            "y_rotation" => sel.y_rot = Some(Range::parse(value)?),
            "limit" => {
                let n: i64 = value
                    .parse()
                    .map_err(|_| format!("Invalid integer '{value}'"))?;
                if n < 1 {
                    return Err("Limit must be at least 1".into());
                }
                if sel.kind == 's' {
                    return Err("Option 'limit' isn't applicable here".into());
                }
                sel.limit = Some(n as usize);
            }
            "sort" => {
                if sel.kind == 's' {
                    return Err("Option 'sort' isn't applicable here".into());
                }
                sel.sort = Some(match value {
                    "nearest" => Sort::Nearest,
                    "furthest" => Sort::Furthest,
                    "random" => Sort::Random,
                    "arbitrary" => Sort::Arbitrary,
                    _ => return Err(format!("Invalid or unknown sort type '{value}'")),
                });
            }
            "gamemode" => {
                let (neg, name) = negated(value);
                let mode = super::parse_game_mode(name)
                    .filter(|_| !name.chars().all(|c| c.is_ascii_digit()))
                    .ok_or_else(|| format!("Invalid or unknown game mode '{name}'"))?;
                sel.modes.push((neg, mode));
            }
            "name" => {
                let (neg, name) = negated(value);
                sel.names.push((neg, unquote(name)));
            }
            "team" => {
                let (neg, name) = negated(value);
                sel.teams.push((neg, name.to_owned()));
            }
            "tag" => {
                let (neg, name) = negated(value);
                sel.tags.push((neg, name.to_owned()));
            }
            "type" => {
                let (neg, name) = negated(value);
                if name.starts_with('#') {
                    return Err(format!("Unknown entity tag '{name}'"));
                }
                let full = if name.contains(':') {
                    name.to_owned()
                } else {
                    format!("minecraft:{name}")
                };
                if composter_data::entities::id(&full).is_none() {
                    return Err(format!("Invalid or unknown entity type '{full}'"));
                }
                sel.types.push((neg, full));
            }
            "scores" => {
                let body = value
                    .strip_prefix('{')
                    .and_then(|v| v.strip_suffix('}'))
                    .ok_or("Expected '{' to start a score map")?;
                for entry in split_args(body)?
                    .into_iter()
                    .filter(|e| !e.trim().is_empty())
                {
                    let (objective, range) = entry
                        .split_once('=')
                        .ok_or("Expected '=' after the objective name")?;
                    sel.scores
                        .push((objective.trim().to_owned(), Range::parse(range.trim())?));
                }
            }
            "advancements" => {
                // There are no advancements: nothing can have completed one.
                if value != "{}" {
                    sel.never = true;
                }
            }
            "predicate" => {
                let (invert, name) = negated(value);
                let id = super::extra::identifier(name.trim_start())?;
                // EntitySelectorOptions resolves this during selection, not
                // parsing. An unregistered condition fails even when inverted.
                // The vanilla predicates all need either a tool or a block
                // state; SELECTOR only supplies the entity and its origin.
                if !invert || !super::syntax::has_vanilla_predicate(&id) {
                    sel.never = true;
                }
            }
            "nbt" => {
                let (invert, pattern) = negated(value);
                let data = super::nbt::parse_compound(pattern.trim_start())?;
                sel.nbt.push((invert, composter_nbt::Tag::Compound(data)));
            }
            _ => return Err(format!("Unknown option '{key}'")),
        }
    }
    if dx.is_some() || dy.is_some() || dz.is_some() {
        sel.delta = Some((dx.unwrap_or(0.0), dy.unwrap_or(0.0), dz.unwrap_or(0.0)));
    }
    Ok(sel)
}

fn title_case(name: &str) -> String {
    name.trim_start_matches("minecraft:")
        .split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Game {
    /// The context a command runs in: the `execute` chain's, else the source's own.
    pub(in crate::game) fn ctx(&self, source: CommandSource) -> Exec {
        if let Some(exec) = &self.exec {
            return exec.clone();
        }
        match source {
            CommandSource::Console => Exec {
                reply_to: source,
                executor: None,
                pos: self.world.spawn,
                rot: Rotation {
                    yaw: 0.0,
                    pitch: 0.0,
                },
                dim: Dimension::Overworld,
                op: true,
                level: 4,
                eyes: false,
            },
            CommandSource::Player(uuid) => {
                let player = self.player_index(uuid).map(|i| &self.players[i]);
                Exec {
                    reply_to: source,
                    executor: Some(Ent::Player(uuid)),
                    pos: player.map_or(self.world.spawn, |p| p.position),
                    rot: player.map_or(
                        Rotation {
                            yaw: 0.0,
                            pitch: 0.0,
                        },
                        |p| p.rotation,
                    ),
                    dim: player.map_or(Dimension::Overworld, |p| p.dim),
                    op: player.is_some_and(|p| p.op),
                    level: player.map_or(0, |p| if p.op { self.config.op_permission_level.min(4) } else { 0 }),
                    eyes: false,
                }
            }
        }
    }

    pub(in crate::game) fn ent_pos(&self, e: Ent) -> Option<Position> {
        match e {
            Ent::Player(u) => self.player_index(u).map(|i| self.players[i].position),
            Ent::Mob(id) => self.mobs.get(&id).map(|m| m.position),
            Ent::Item(id) => self.items.get(&id).map(|m| m.position),
            Ent::Stand(id) => self.hangings.get(&id)?.stand().map(|s| s.at),
            Ent::Special(id) => self.specials.get(&id).map(|m| m.position),
        }
    }

    pub(in crate::game) fn ent_rot(&self, e: Ent) -> Rotation {
        match e {
            Ent::Player(u) => self.player_index(u).map_or(
                Rotation {
                    yaw: 0.0,
                    pitch: 0.0,
                },
                |i| self.players[i].rotation,
            ),
            Ent::Mob(id) => self.mobs.get(&id).map_or(
                Rotation {
                    yaw: 0.0,
                    pitch: 0.0,
                },
                |m| m.state().rotation,
            ),
            Ent::Item(_) => Rotation {
                yaw: 0.0,
                pitch: 0.0,
            },
            Ent::Stand(id) => self.hangings.get(&id).and_then(|h| h.stand()).map_or(
                Rotation::default(),
                |s| Rotation { yaw: s.yaw, pitch: 0.0 },
            ),
            Ent::Special(id) => self.specials.get(&id).map_or(
                Rotation {
                    yaw: 0.0,
                    pitch: 0.0,
                },
                |s| s.rotation,
            ),
        }
    }

    pub(in crate::game) fn ent_dim(&self, e: Ent) -> Dimension {
        match e {
            Ent::Player(u) => self
                .player_index(u)
                .map_or(self.dim, |i| self.players[i].dim),
            _ => self.dim,
        }
    }

    pub(in crate::game) fn ent_uuid(&self, e: Ent) -> Option<Uuid> {
        match e {
            Ent::Player(u) => Some(u),
            Ent::Mob(id) => self.mobs.get(&id).map(|m| m.uuid),
            Ent::Item(id) => self.items.get(&id).map(|m| m.uuid),
            Ent::Stand(id) => self.hangings.get(&id).filter(|h| h.stand().is_some()).map(|h| h.uuid),
            Ent::Special(id) => self.specials.get(&id).map(|m| m.uuid),
        }
    }

    pub(in crate::game) fn ent_alive(&self, e: Ent) -> bool {
        match e {
            Ent::Player(u) => self
                .player_index(u)
                .is_some_and(|i| !self.players[i].closing),
            Ent::Mob(id) => self.mobs.get(&id).is_some_and(|m| m.alive()),
            Ent::Item(id) => self.items.contains_key(&id),
            Ent::Stand(id) => self.hangings.get(&id).is_some_and(|h| h.stand().is_some()),
            Ent::Special(id) => self.specials.contains_key(&id),
        }
    }

    pub(in crate::game) fn ent_type(&self, e: Ent) -> String {
        match e {
            Ent::Player(_) => "minecraft:player".into(),
            Ent::Mob(id) => self
                .mobs
                .get(&id)
                .and_then(|m| composter_data::entities::name(m.appearance().kind))
                .unwrap_or("minecraft:pig")
                .to_owned(),
            Ent::Item(_) => "minecraft:item".into(),
            Ent::Stand(_) => "minecraft:armor_stand".into(),
            Ent::Special(id) => self
                .specials
                .get(&id)
                .map_or("minecraft:marker", |s| s.kind.name())
                .into(),
        }
    }

    /// The text a message shows for an entity.
    pub(in crate::game) fn ent_label(&self, e: Ent) -> String {
        match e {
            Ent::Player(u) => self
                .player_index(u)
                .map_or_else(|| "Player".into(), |i| self.players[i].profile.name.clone()),
            _ => title_case(&self.ent_type(e)),
        }
    }

    /// `ScoreHolder.getScoreboardName`: a player's name, else the entity's uuid.
    pub(in crate::game) fn ent_holder(&self, e: Ent) -> String {
        match e {
            Ent::Player(_) => self.ent_label(e),
            _ => self.ent_uuid(e).map(|u| u.to_string()).unwrap_or_default(),
        }
    }

    /// The position `anchored` selects: the feet or the eyes of the executor.
    pub(in crate::game) fn anchored(&self, exec: &Exec) -> Position {
        if exec.eyes {
            Position {
                y: exec.pos.y + 1.62,
                ..exec.pos
            }
        } else {
            exec.pos
        }
    }

    fn selector_entities(&self, exec: &Exec, all_dims: bool, players_only: bool) -> Vec<Ent> {
        let mut out: Vec<Ent> = self
            .players
            .iter()
            .filter(|p| !p.closing && (all_dims || p.dim == exec.dim))
            .map(|p| Ent::Player(p.profile.uuid))
            .collect();
        if !players_only && exec.dim == self.dim {
            out.extend(
                self.mobs
                    .iter()
                    .filter(|(_, m)| m.alive())
                    .map(|(&id, _)| Ent::Mob(id)),
            );
            out.extend(self.items.keys().map(|&id| Ent::Item(id)));
            out.extend(self.specials.keys().map(|&id| Ent::Special(id)));
            out.extend(self.hangings.iter().filter_map(|(&id, h)| h.stand().map(|_| Ent::Stand(id))));
        }
        out
    }

    /// Resolves a selector, player name or uuid to entities. `players_only` is the argument
    /// type (`EntityArgument.player(s)`).
    pub(in crate::game) fn select(
        &mut self,
        source: CommandSource,
        text: &str,
        players_only: bool,
    ) -> Result<Vec<Ent>, String> {
        let exec = self.ctx(source);
        let none = || {
            if players_only {
                "No player was found".to_owned()
            } else {
                "No entity was found".to_owned()
            }
        };
        if !text.starts_with('@') {
            // A player name or a uuid.
            if let Ok(uuid) = Uuid::parse_str(text) {
                let found = self
                    .players
                    .iter()
                    .find(|p| !p.closing && p.profile.uuid == uuid)
                    .map(|p| Ent::Player(p.profile.uuid))
                    .or_else(|| {
                        if players_only {
                            return None;
                        }
                        self.mobs
                            .iter()
                            .find(|(_, m)| m.uuid == uuid)
                            .map(|(&id, _)| Ent::Mob(id))
                            .or_else(|| {
                                self.items
                                    .iter()
                                    .find(|(_, i)| i.uuid == uuid)
                                    .map(|(&id, _)| Ent::Item(id))
                            })
                            .or_else(|| {
                                self.specials
                                    .iter()
                                    .find(|(_, s)| s.uuid == uuid)
                                    .map(|(&id, _)| Ent::Special(id))
                            })
                            .or_else(|| {
                                self.hangings
                                    .iter()
                                    .find(|(_, h)| h.uuid == uuid && h.stand().is_some())
                                    .map(|(&id, _)| Ent::Stand(id))
                            })
                    });
                return found.map(|e| vec![e]).ok_or_else(none);
            }
            return self
                .players
                .iter()
                .find(|p| !p.closing && p.profile.name.eq_ignore_ascii_case(text))
                .map(|p| vec![Ent::Player(p.profile.uuid)])
                .ok_or_else(none);
        }
        let sel = parse_selector(text)?;
        if sel.never {
            return Err(none());
        }
        let origin = Position {
            x: sel.x.unwrap_or(exec.pos.x),
            y: sel.y.unwrap_or(exec.pos.y),
            z: sel.z.unwrap_or(exec.pos.z),
        };
        let positional = sel.x.is_some()
            || sel.y.is_some()
            || sel.z.is_some()
            || sel.distance.is_some()
            || sel.delta.is_some()
            || matches!(sel.kind, 'p' | 'n');
        let player_kind = matches!(sel.kind, 'a' | 'p' | 'r' | 's');
        let candidates: Vec<Ent> = if sel.kind == 's' {
            exec.executor
                .into_iter()
                .filter(|e| self.ent_alive(*e))
                .collect()
        } else {
            self.selector_entities(&exec, !positional, players_only || player_kind)
        };
        let mut hits: Vec<(Ent, f64)> = Vec::new();
        for e in candidates {
            if !self.selector_matches(&sel, e, origin, &exec) {
                continue;
            }
            let pos = self.ent_pos(e).unwrap_or(origin);
            let d = (pos.x - origin.x).powi(2)
                + (pos.y - origin.y).powi(2)
                + (pos.z - origin.z).powi(2);
            hits.push((e, d));
        }
        if players_only {
            hits.retain(|(e, _)| matches!(e, Ent::Player(_)));
        }
        let sort = sel.sort.unwrap_or(match sel.kind {
            'p' | 'n' => Sort::Nearest,
            'r' => Sort::Random,
            _ => Sort::Arbitrary,
        });
        match sort {
            Sort::Nearest => hits.sort_by(|a, b| a.1.total_cmp(&b.1)),
            Sort::Furthest => hits.sort_by(|a, b| b.1.total_cmp(&a.1)),
            Sort::Random => {
                for i in (1..hits.len()).rev() {
                    let j = self.rng.below(i as u32 + 1) as usize;
                    hits.swap(i, j);
                }
            }
            Sort::Arbitrary => {}
        }
        let limit = sel
            .limit
            .unwrap_or(if matches!(sel.kind, 'p' | 'r' | 'n' | 's') {
                1
            } else {
                usize::MAX
            });
        hits.truncate(limit);
        if hits.is_empty() {
            return Err(none());
        }
        Ok(hits.into_iter().map(|(e, _)| e).collect())
    }

    fn selector_matches(&self, sel: &Selector, e: Ent, origin: Position, exec: &Exec) -> bool {
        let Some(pos) = self.ent_pos(e) else {
            return false;
        };
        if let Some(range) = sel.distance {
            let d = ((pos.x - origin.x).powi(2)
                + (pos.y - origin.y).powi(2)
                + (pos.z - origin.z).powi(2))
            .sqrt();
            if !range.contains(d) {
                return false;
            }
        }
        if let Some((dx, dy, dz)) = sel.delta {
            let (x0, x1) = (origin.x + dx.min(0.0), origin.x + dx.max(0.0) + 1.0);
            let (y0, y1) = (origin.y + dy.min(0.0), origin.y + dy.max(0.0) + 1.0);
            let (z0, z1) = (origin.z + dz.min(0.0), origin.z + dz.max(0.0) + 1.0);
            let (w, h) = if let Ent::Stand(id) = e {
                let Some(s) = self.hangings.get(&id).and_then(|h| h.stand()) else { return false };
                let (width, height) = s.size();
                (width / 2.0, height)
            } else {
                (0.3, 1.8)
            };
            if pos.x + w < x0
                || pos.x - w > x1
                || pos.y + h < y0
                || pos.y > y1
                || pos.z + w < z0
                || pos.z - w > z1
            {
                return false;
            }
        }
        let ty = self.ent_type(e);
        let mut positive = false;
        for (neg, t) in &sel.types {
            if *neg && *t == ty {
                return false;
            }
            if !*neg {
                positive = true;
            }
        }
        if positive && !sel.types.iter().any(|(neg, t)| !*neg && *t == ty) {
            return false;
        }
        let label = self.ent_label(e);
        if !sel.names.is_empty() {
            let matched_any = sel.names.iter().filter(|(n, _)| !*n).count() == 0
                || sel.names.iter().any(|(n, v)| !*n && *v == label);
            if !matched_any || sel.names.iter().any(|(n, v)| *n && *v == label) {
                return false;
            }
        }
        let holder = self.ent_holder(e);
        let board = &self.world.scoreboard;
        let team = board.team_of(&holder).map(|t| t.name.as_str());
        for (neg, name) in &sel.teams {
            let ok = if name.is_empty() {
                team.is_none() != *neg
            } else {
                (team == Some(name.as_str())) != *neg
            };
            if !ok {
                return false;
            }
        }
        if !sel.tags.is_empty() {
            let tags = self.ent_uuid(e).and_then(|u| self.cmd.tags.get(&u));
            for (neg, tag) in &sel.tags {
                let ok = if tag.is_empty() {
                    tags.is_none_or(BTreeSet::is_empty) != *neg
                } else {
                    tags.is_some_and(|t| t.contains(tag)) != *neg
                };
                if !ok {
                    return false;
                }
            }
        }
        for (objective, range) in &sel.scores {
            match board.score(&holder, objective) {
                Some(s) if range.contains(f64::from(s.value)) => {}
                _ => return false,
            }
        }
        let player = match e {
            Ent::Player(u) => self.player_index(u).map(|i| &self.players[i]),
            _ => None,
        };
        if !sel.nbt.is_empty() {
            // saveWithoutId, plus the selected stack for a server player.
            // Build one snapshot for all positive/negated filters.
            let Some(mut data) = self.entity_nbt(e) else { return false };
            data.0.remove("id");
            if matches!(data.get("Tags"), Some(composter_nbt::Tag::List(tags)) if tags.is_empty()) {
                data.0.remove("Tags");
            }
            if let Some(p) = player
                && let Some(selected) = p.inventory.get(usize::from(p.held)).and_then(Option::as_ref)
                    .and_then(crate::game::arrows::stack_to_nbt)
            {
                data.insert("SelectedItem",composter_nbt::Tag::Compound(selected));
            }
            let snapshot = composter_nbt::Tag::Compound(data);
            if sel.nbt.iter().any(|(neg,pattern)| super::nbt::matches(pattern,&snapshot) == *neg) {
                return false;
            }
        }
        if let Some(range) = sel.level
            && !player.is_some_and(|p| range.contains(f64::from(p.xp.level)))
        {
            return false;
        }
        if !sel.modes.is_empty() {
            let Some(p) = player else { return false };
            for (neg, mode) in &sel.modes {
                if (p.game_mode == *mode) == *neg {
                    return false;
                }
            }
        }
        let rot = self.ent_rot(e);
        if let Some(r) = sel.x_rot
            && !r.contains(f64::from(rot.pitch))
        {
            return false;
        }
        if let Some(r) = sel.y_rot
            && !r.contains(f64::from((rot.yaw + 180.0).rem_euclid(360.0) - 180.0))
        {
            return false;
        }
        let _ = (exec, sel.uuid);
        true
    }

    /// Resolves a selector to exactly one entity.
    pub(in crate::game) fn select_one(
        &mut self,
        source: CommandSource,
        text: &str,
        players_only: bool,
    ) -> Result<Ent, String> {
        let found = self.select(source, text, players_only)?;
        if found.len() > 1 {
            return Err(if players_only {
                "Only one player is allowed, but the provided selector allows more than one"
            } else {
                "Only one entity is allowed, but the provided selector allows more than one"
            }
            .into());
        }
        Ok(found[0])
    }

    /// A score holder argument: `*`, a selector, or a plain name.
    pub(in crate::game) fn holders(
        &mut self,
        source: CommandSource,
        text: &str,
    ) -> Result<Vec<String>, String> {
        if text == "*" {
            return Ok(self.world.scoreboard.scores.keys().cloned().collect());
        }
        if text.starts_with('@') {
            let found = self.select(source, text, false)?;
            return Ok(found.into_iter().map(|e| self.ent_holder(e)).collect());
        }
        Ok(vec![text.to_owned()])
    }

    /// A `x y z` position (absolute, `~` or `^` local) at the front of `tokens`.
    pub(in crate::game) fn exec_vec3(
        &self,
        exec: &Exec,
        tokens: &[&str],
    ) -> Result<Position, String> {
        let [x, y, z, ..] = tokens else {
            return Err("Incorrect argument for command".into());
        };
        let local = [x, y, z].iter().filter(|t| t.starts_with('^')).count();
        if local == 3 {
            let num = |t: &str| -> Result<f64, String> {
                let rest = &t[1..];
                if rest.is_empty() {
                    Ok(0.0)
                } else {
                    rest.parse().map_err(|_| format!("Invalid coordinate: {t}"))
                }
            };
            let (left, up, forward) = (num(x)?, num(y)?, num(z)?);
            let origin = self.anchored(exec);
            let yaw = f64::from(exec.rot.yaw).to_radians();
            let pitch = f64::from(exec.rot.pitch).to_radians();
            let (sy, cy) = (yaw.sin(), yaw.cos());
            let (sp, cp) = (pitch.sin(), pitch.cos());
            let fwd = (-sy * cp, -sp, cy * cp);
            let upv = (-sy * -sp, cp, cy * -sp);
            let lft = (cy, 0.0, sy);
            return Ok(Position {
                x: origin.x + lft.0 * left + upv.0 * up + fwd.0 * forward,
                y: origin.y + lft.1 * left + upv.1 * up + fwd.1 * forward,
                z: origin.z + lft.2 * left + upv.2 * up + fwd.2 * forward,
            });
        }
        if local != 0 {
            return Err(
                "Cannot mix world & local coordinates (everything must either use ^ or not)".into(),
            );
        }
        parse_position(x, y, z, Some(exec.pos))
    }

    /// A block position at the front of `tokens`.
    pub(in crate::game) fn exec_block_pos(
        &self,
        exec: &Exec,
        tokens: &[&str],
    ) -> Result<composter_world::BlockPos, String> {
        let [x, y, z, ..] = tokens else {
            return Err("Incorrect argument for command".into());
        };
        let int = |t: &str, base: f64| -> Result<i32, String> {
            if let Some(rest) = t.strip_prefix('~') {
                let off: f64 = if rest.is_empty() {
                    0.0
                } else {
                    rest.parse()
                        .map_err(|_| format!("Invalid coordinate: {t}"))?
                };
                Ok((base + off).floor() as i32)
            } else {
                t.parse::<i32>()
                    .map_err(|_| format!("Invalid integer '{t}'"))
            }
        };
        if x.starts_with('^') || y.starts_with('^') || z.starts_with('^') {
            let p = self.exec_vec3(exec, tokens)?;
            return Ok(composter_world::BlockPos::new(
                p.x.floor() as i32,
                p.y.floor() as i32,
                p.z.floor() as i32,
            ));
        }
        Ok(composter_world::BlockPos::new(
            int(x, exec.pos.x)?,
            int(y, exec.pos.y)?,
            int(z, exec.pos.z)?,
        ))
    }
}

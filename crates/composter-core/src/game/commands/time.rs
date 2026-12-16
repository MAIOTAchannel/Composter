use super::{CommandSource, Game};

const ACTIONS: &[&str] = &["add", "pause", "query", "rate", "resume", "set"];
const MARKERS: &[(&str, u64)] = &[
    ("day", 1_000),
    ("noon", 6_000),
    ("night", 13_000),
    ("midnight", 18_000),
];
pub(super) const TIMELINES: &[(&str, Option<u64>)] = &[
    ("day", Some(24_000)),
    ("early_game", None),
    ("moon", Some(192_000)),
    ("villager_schedule", Some(24_000)),
];

fn path(value: &str) -> &str {
    value.strip_prefix("minecraft:").unwrap_or(value)
}

pub(super) fn suggest(args: &[&str]) -> Vec<String> {
    if args == ["of"] {
        return vec!["minecraft:overworld".into()];
    }
    let scoped = matches!(args, ["of", clock, ..] if path(clock) == "overworld");
    let args = if scoped { &args[2..] } else { args };
    match args {
        [] => {
            let mut names = ACTIONS.to_vec();
            if !scoped {
                names.push("of");
            }
            names.into_iter().map(str::to_owned).collect()
        }
        ["set"] => MARKERS.iter().map(|(name, _)| name.to_string()).collect(),
        ["query"] => {
            let mut names = vec!["time".to_owned()];
            if !scoped {
                names.push("gametime".into());
                names.push("daytime".into());
            }
            names.extend(
                TIMELINES
                    .iter()
                    .map(|(name, _)| format!("minecraft:{name}")),
            );
            names.push("day".into());
            names
        }
        ["query", name] if TIMELINES.iter().any(|(n, _)| *n == path(name)) => {
            vec!["repetition".into()]
        }
        _ => Vec::new(),
    }
}

pub(super) fn duration(input: &str) -> Option<i32> {
    let (number, factor) = match input.as_bytes().last()? {
        b'd' => (&input[..input.len() - 1], 24_000.0),
        b's' => (&input[..input.len() - 1], 20.0),
        b't' => (&input[..input.len() - 1], 1.0),
        _ => (input, 1.0),
    };
    if !number
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return None;
    }
    let value = number.parse::<f32>().ok()? * factor;
    value
        .is_finite()
        .then(|| (f64::from(value) + 0.5).floor() as i32)
}

impl Game {
    fn time_registry_error(&mut self, source: CommandSource, rest: &str, token: &str, kind: &str, bedrock: bool) {
        let line = format!("time {rest}");
        let message = format!("Can't find element '{}' of type 'minecraft:{kind}'", super::extra::namespaced(token));
        self.fail(source, &message);
        if !bedrock && !self.cmd.forked {
            let suffix = if kind == "world_clock" {
                rest.strip_prefix("of").unwrap_or(rest).trim_start()
            } else {
                rest.split_once("query").map_or(rest, |(_, tail)| tail.trim_start())
            };
            let cursor = line.len() - suffix.len() + token.len();
            self.reply(source, super::syntax::Failure { message, cursor }.context(&line));
        }
    }

    pub(super) fn cmd_time(&mut self, source: CommandSource, rest: &str) {
        let args: Vec<_> = rest.split_whitespace().collect();
        let scoped = matches!(args.first(), Some(&"of"));
        let original = self.exec.as_ref().map_or(source, |e| e.reply_to);
        let bedrock = matches!(original, CommandSource::Player(id) if self.player_index(id)
            .is_some_and(|i| self.players[i].profile.edition == crate::session::Edition::Bedrock));
        let operation = match args.as_slice() {
            ["of", clock, operation @ ..] if path(clock) == "overworld" => operation,
            ["of", clock, ..] => {
                self.time_registry_error(source, rest, clock, "world_clock", bedrock);
                return;
            }
            other => other,
        };
        let now = self.world.time_of_day;
        match operation {
            [verb @ ("pause" | "resume")] => {
                if self.world.clock.paused == (*verb == "pause") {
                    self.reply(
                        source,
                        if *verb == "pause" {
                            "Clock minecraft:overworld is already paused"
                        } else {
                            "Clock minecraft:overworld is already running"
                        },
                    );
                    return;
                }
                self.world.clock.paused = *verb == "pause";
                self.send_time();
                self.reply(
                    source,
                    if *verb == "pause" {
                        "Paused clock minecraft:overworld"
                    } else {
                        "Resumed clock minecraft:overworld"
                    },
                );
            }
            ["rate", value] => {
                let Some(rate) = value
                    .parse::<f32>()
                    .ok()
                    .filter(|r| (1e-5..=1000.0).contains(r))
                else {
                    self.reply(source, "Rate must be between 0.00001 and 1000");
                    return;
                };
                if rate == self.world.clock.rate {
                    self.reply(source, format!("Clock minecraft:overworld is already advancing at {rate}x normal rate"));
                    return;
                }
                self.world.clock.rate = rate;
                self.send_time();
                self.reply(source, format!("Clock minecraft:overworld will now advance at {rate}x normal rate"));
            }
            [verb @ ("set" | "add"), value] => {
                let mut marker_name = None;
                let target = if *verb == "set" {
                    if let Some((name, marker)) = MARKERS.iter().find(|(name, _)| *name == path(value))
                    {
                        marker_name = Some(*name);
                        Some(now.saturating_add((marker + 24_000 - now % 24_000) % 24_000))
                    } else {
                        duration(value).and_then(|n| u64::try_from(n).ok())
                    }
                } else {
                    duration(value).map(|n| now.saturating_add_signed(i64::from(n)))
                };
                let Some(ticks) = target else {
                    if *verb == "set" && !value.is_empty() && !value.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '.')) {
                        self.fail(source, format!("Time marker {} does not exist for clock minecraft:overworld", super::extra::namespaced(value)));
                    } else {
                        self.reply(source, format!("Invalid time value: {value}"));
                    }
                    return;
                };
                if *verb == "set" && marker_name.is_none() && ticks == now {
                    self.reply(source, format!("Clock minecraft:overworld is already set to {ticks} tick(s)"));
                    return;
                }
                // `TimeSkipEvent` (COMMAND): a cancelled skip leaves the time as it is, the feedback follows.
                let ticks = match self.time_skip(0.0, ticks as i64 - now as i64) {
                    Some(skip) => u64::try_from(now as i64 + skip).unwrap_or(0),
                    None => now,
                };
                self.world.time_of_day = ticks;
                if *verb == "set" {
                    self.world.clock.partial_tick = 0.0;
                }
                self.send_time();
                let msg = match marker_name {
                    Some(m) => format!("Set minecraft:overworld to time marker minecraft:{m}"),
                    None => format!("Set minecraft:overworld to {ticks} tick(s)"),
                };
                self.reply(source, msg);
            }
            ["query", "gametime"] if !scoped => {
                self.reply(source, format!("The game time is {} tick(s)", self.world.age));
                self.finish((self.world.age % i32::MAX as u64) as i32, true);
            }
            ["query", "time"] => {
                self.reply(source, format!("Clock minecraft:overworld is at {now} tick(s)"));
                self.finish((now % i32::MAX as u64) as i32, true);
            }
            // Retain the pre-26.3 short commands used by existing Bedrock clients.
            ["query", "daytime"] if !scoped && bedrock => {
                self.reply(source, format!("The time is {}", now % 24_000))
            }
            ["query", "day"] if !scoped && bedrock =>
            {
                self.reply(source, format!("The time is {}", now / 24_000))
            }
            ["query", timeline] | ["query", timeline, "repetition"] => {
                let Some((_, period)) = TIMELINES.iter().find(|(name, _)| *name == path(timeline))
                else {
                    self.time_registry_error(source, rest, timeline, "timeline", bedrock);
                    return;
                };
                let name = super::extra::namespaced(timeline);
                if operation.len() == 3 {
                    let result = period.map_or(0, |p| now / p);
                    self.reply(source, format!("Timeline {name} has passed {result} repetition(s)"));
                    self.finish((result % i32::MAX as u64) as i32, true);
                } else {
                    let result = period.map_or(now, |p| now % p);
                    self.reply(source, format!("Timeline {name} is at {result} tick(s)"));
                    self.finish((result % i32::MAX as u64) as i32, true);
                }
            }
            _ => self.reply(
                source,
                "Usage: /time [of <clock>] <set|add|query|pause|resume|rate>",
            ),
        }
    }
}

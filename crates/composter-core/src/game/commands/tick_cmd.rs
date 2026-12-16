//! `/tick query|rate|freeze|unfreeze|step|sprint`: the tick manager of the dedicated server.

use std::time::{Duration, Instant};

use super::{CommandSource, Game, split_first_token};

/// `ServerTickRateManager.MAX_TICK_RATE`: the tick rate is `1.0..=10000.0`.
const MAX_RATE: f32 = 10_000.0;
const INCOMPLETE: &str = "Unknown or incomplete command, see below for error";
const INCORRECT: &str = "Incorrect argument for command";

/// A running `/tick sprint`.
pub(in crate::game) struct Sprint {
    pub remaining: u32,
    pub total: u32,
    pub started: Instant,
    pub source: CommandSource,
}

/// The tick manager state the commands change.
pub(in crate::game) struct TickManager {
    pub rate: f32,
    pub frozen: bool,
    /// Ticks still to run while frozen (`/tick step`).
    pub step: u32,
    pub sprint: Option<Sprint>,
}

impl Default for TickManager {
    fn default() -> Self {
        Self {
            rate: 20.0,
            frozen: false,
            step: 0,
            sprint: None,
        }
    }
}

/// A `time` argument: ticks, with the `d`, `s` and `t` suffixes (bare numbers are ticks).
pub(super) fn parse_time(text: &str, min: i32) -> Result<i32, String> {
    let (number, scale) = match text.chars().last() {
        Some('d') => (&text[..text.len() - 1], 24000.0),
        Some('s') => (&text[..text.len() - 1], 20.0),
        Some('t') => (&text[..text.len() - 1], 1.0),
        _ => (text, 1.0),
    };
    let value: f32 = number
        .parse()
        .map_err(|_| format!("Invalid time '{text}'"))
        .and_then(|v: f32| {
            if v.is_finite() {
                Ok(v)
            } else {
                Err(format!("Invalid time '{text}'"))
            }
        })?;
    let ticks = (f64::from(value * scale) + 0.5).floor() as i32;
    if ticks < min {
        return Err(format!("Tick count must be non-negative, found {ticks}"));
    }
    Ok(ticks)
}

fn rate_text(rate: f32) -> String {
    // Formatter rounds a half up after promotion of the original float.
    let rounded = (f64::from(rate) * 10.0).round() / 10.0;
    format!("{rounded:.1}")
}

impl Game {
    /// The time one tick takes at the current target rate.
    pub fn tick_interval(&self) -> Duration {
        Duration::from_secs_f64(1.0 / f64::from(self.cmd.tick.rate))
    }

    /// Whether `/tick sprint` is running ticks as fast as it can.
    pub fn sprinting(&self) -> bool {
        self.cmd.tick.sprint.is_some()
    }

    /// Whether the world simulation runs this tick; consumes one step of a frozen game.
    pub(in crate::game) fn world_runs_this_tick(&mut self) -> bool {
        let tick = &mut self.cmd.tick;
        if !tick.frozen {
            return true;
        }
        if tick.step > 0 {
            tick.step -= 1;
            return true;
        }
        false
    }

    /// Counts a finished tick of a running sprint and reports it when the last one is done.
    pub(in crate::game) fn finish_sprint_tick(&mut self) {
        let Some(sprint) = &mut self.cmd.tick.sprint else {
            return;
        };
        sprint.remaining = sprint.remaining.saturating_sub(1);
        if sprint.remaining > 0 {
            return;
        }
        let (total, started, source) = (sprint.total, sprint.started, sprint.source);
        self.cmd.tick.sprint = None;
        self.broadcast_ticking_state();
        let elapsed = started.elapsed().as_secs_f64().max(f64::EPSILON);
        let per_second = f64::from(total) / elapsed;
        let per_tick = elapsed * 1000.0 / f64::from(total.max(1));
        self.reply(
            source,
            format!(
                "Sprint completed with {per_second:.0} ticks per second, or {per_tick:.2} ms per tick"
            ),
        );
    }

    fn tick_status(&self) -> &'static str {
        if self.cmd.tick.sprint.is_some() {
            "The game is sprinting"
        } else if self.cmd.tick.frozen {
            "The game is frozen"
        } else {
            "The game is running normally"
        }
    }

    pub(in crate::game) fn cmd_tick(&mut self, source: CommandSource, rest: &str) {
        let Some((action, tail)) = split_first_token(rest) else {
            return self.fail(source, INCOMPLETE);
        };
        let words: Vec<&str> = tail.split_whitespace().collect();
        match (action, words.as_slice()) {
            ("query", []) => {
                let rate = self.cmd.tick.rate;
                let target = 1000.0 / rate;
                let line = if self.cmd.tick.sprint.is_some() {
                    format!(
                        "Target tick rate: {} per second (ignored, reference only).\nAverage time per tick: {target:.1}ms",
                        rate_text(rate)
                    )
                } else {
                    format!(
                        "Target tick rate: {} per second.\nAverage time per tick: {target:.1}ms (Target: {target:.1}ms)",
                        rate_text(rate)
                    )
                };
                let text = format!("{}\n{line}", self.tick_status());
                self.reply_success(source, text, false);
                self.finish(rate as i32, true);
            }
            ("rate", [value]) => {
                let rate: f32 = match value.parse() {
                    Ok(rate) => rate,
                    Err(_) => return self.fail(source, format!("Expected float, found '{value}'")),
                };
                if rate < 1.0 {
                    return self.fail(
                        source,
                        format!("Float must not be less than 1.0, found {rate}"),
                    );
                }
                if rate > MAX_RATE {
                    return self.fail(
                        source,
                        format!("Float must not be more than {MAX_RATE:.1}, found {rate}"),
                    );
                }
                self.cmd.tick.rate = rate;
                self.broadcast_ticking_state();
                self.reply_success(
                    source,
                    format!("Set the target tick rate to {} per second", rate_text(rate)),
                    true,
                );
                self.finish(rate as i32, true);
            }
            ("freeze", []) => {
                if self.cmd.tick.step != 0 {
                    self.cmd.tick.step = 0;
                    self.broadcast_ticking_step();
                }
                self.cmd.tick.frozen = true;
                self.cmd.tick.sprint = None;
                self.broadcast_ticking_state();
                self.reply_success(source, "The game is frozen".into(), true);
                self.finish(1, true);
            }
            ("unfreeze", []) => {
                self.cmd.tick.frozen = false;
                self.cmd.tick.step = 0;
                self.broadcast_ticking_state();
                self.reply_success(source, "The game is running normally".into(), true);
                self.finish(0, true);
            }
            ("step", rest) => self.tick_step(source, rest),
            ("sprint", ["stop"]) => {
                if self.cmd.tick.sprint.take().is_some() {
                    self.broadcast_ticking_state();
                    self.reply_success(source, "Interrupted the current tick sprint".into(), true);
                    self.finish(1, true);
                } else {
                    self.fail(source, "No tick sprint in progress");
                }
            }
            ("sprint", [time]) => {
                let ticks = match parse_time(time, 0) {
                    Ok(ticks) => ticks,
                    Err(error) => return self.fail(source, error),
                };
                if ticks <= 0 {
                    return self.fail(source, "Tick count must be positive");
                }
                self.cmd.tick.frozen = false;
                self.broadcast_ticking_state();
                self.cmd.tick.sprint = Some(Sprint {
                    remaining: ticks as u32,
                    total: ticks as u32,
                    started: Instant::now(),
                    source,
                });
                self.reply_success(source, "The game is sprinting".into(), true);
                self.finish(1, true);
            }
            ("rate" | "sprint", []) => self.fail(source, INCOMPLETE),
            _ => self.fail(source, INCORRECT),
        }
    }

    fn tick_step(&mut self, source: CommandSource, rest: &[&str]) {
        if rest == ["stop"] {
            if self.cmd.tick.step > 0 {
                self.cmd.tick.step = 0;
                self.broadcast_ticking_step();
                self.reply_success(source, "Interrupted the current tick step".into(), true);
                self.finish(1, true);
            } else {
                self.fail(source, "No tick step in progress");
            }
            return;
        }
        let ticks = match rest {
            [] => 1,
            [time] => match parse_time(time, 0) {
                Ok(ticks) => ticks,
                Err(error) => return self.fail(source, error),
            },
            _ => return self.fail(source, INCORRECT),
        };
        if !self.cmd.tick.frozen {
            return self.fail(
                source,
                "Unable to step the game - the game must be frozen first",
            );
        }
        if ticks <= 0 {
            return self.fail(source, "Tick count must be positive");
        }
        self.cmd.tick.step = ticks as u32;
        self.broadcast_ticking_step();
        self.reply_success(source, format!("Stepping {ticks} tick(s)"), true);
        self.finish(1, true);
    }
}

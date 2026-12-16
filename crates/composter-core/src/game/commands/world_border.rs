//! `/worldborder` (`WorldBorderCommand`): get, set, add, center, damage and warning, on the
//! border of the dimension the command runs in. Durations take the `d`, `s` and `t` suffixes
//! (a bare number is ticks, like every time argument).

use super::{CommandSource, Game, parse_coord};
use crate::game::world_border::{MAX_CENTER, max_size};

const SUBCOMMANDS: &[&str] = &["add", "center", "damage", "get", "set", "warning"];

pub(super) fn suggest(args: &[&str]) -> Vec<String> {
    match args {
        [] => SUBCOMMANDS.iter().map(|s| (*s).to_owned()).collect(),
        ["damage"] => vec!["amount".into(), "buffer".into()],
        ["warning"] => vec!["distance".into(), "time".into()],
        _ => Vec::new(),
    }
}

/// A non-negative number argument (`FloatArgumentType.floatArg(0)`).
fn non_negative(token: &str) -> Result<f64, String> {
    let value: f64 = token
        .parse()
        .map_err(|_| format!("Expected number, found {token}"))?;
    if !value.is_finite() {
        return Err(format!("Expected number, found {token}"));
    }
    if value < 0.0 {
        return Err(format!("Float must not be less than 0, found {token}"));
    }
    Ok(value)
}

fn number(token: &str) -> Result<f64, String> {
    token
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("Expected number, found {token}"))
}

fn time_argument(token: &str) -> Result<i64, String> {
    super::time::duration(token)
        .filter(|ticks| *ticks >= 0)
        .map(i64::from)
        .ok_or_else(|| format!("Invalid time: {token}"))
}

impl Game {
    pub(in crate::game) fn cmd_worldborder(&mut self, source: CommandSource, rest: &str) {
        match self.worldborder(source, rest) {
            Ok(message) | Err(message) => self.reply(source, message),
        }
    }

    fn worldborder(&mut self, source: CommandSource, rest: &str) -> Result<String, String> {
        let dim = self.command_dim(source);
        let args: Vec<&str> = rest.split_whitespace().collect();
        match args.as_slice() {
            ["get"] => Ok(format!(
                "The world border is currently {:.0} block(s) wide",
                self.border_of(dim).size()
            )),
            [verb @ ("set" | "add"), distance, time @ ..] if time.len() <= 1 => {
                let distance = number(distance)?;
                let ticks = match time {
                    [t] => time_argument(t)?,
                    _ => 0,
                };
                let current = self.border_of(dim).size();
                let target = if *verb == "add" {
                    current + distance
                } else {
                    distance
                };
                if target == current {
                    return Err("Nothing changed. The world border is already that size".into());
                }
                if target > max_size() {
                    return Err(format!(
                        "World border cannot be bigger than {:.0} blocks wide",
                        max_size()
                    ));
                }
                if target < 1.0 {
                    return Err("World border cannot be smaller than 1 block wide".into());
                }
                self.set_border_size(dim, target, ticks);
                Ok(if ticks > 0 {
                    let word = if target > current {
                        "Growing"
                    } else {
                        "Shrinking"
                    };
                    format!(
                        "{word} the world border to {target:.1} blocks wide over {} seconds",
                        ticks / 20
                    )
                } else {
                    format!("Set the world border to {target:.1} block(s) wide")
                })
            }
            ["center", xs, zs] => {
                let base = self.source_position(source);
                let x = parse_coord(xs, base.map(|p| p.x))?;
                let z = parse_coord(zs, base.map(|p| p.z))?;
                if x.abs() > MAX_CENTER || z.abs() > MAX_CENTER {
                    return Err(format!(
                        "World border cannot be further out than {MAX_CENTER:.0} blocks"
                    ));
                }
                let border = self.border_of(dim);
                if (border.center_x, border.center_z) == (x, z) {
                    return Err("Nothing changed. The world border is already centered there".into());
                }
                self.set_border_center(dim, x, z);
                Ok(format!("Set the world border center to {x:.2}, {z:.2}"))
            }
            ["damage", "amount", amount] => {
                let amount = non_negative(amount)?;
                let border = self.border_of(dim);
                if border.damage_per_block == amount {
                    return Err(
                        "Nothing changed. The world border damage is already that amount".into(),
                    );
                }
                let safe = border.safe_zone;
                self.set_border_damage(dim, amount, safe);
                Ok(format!(
                    "Set the world border damage amount to {amount:.2} per block"
                ))
            }
            ["damage", "buffer", distance] => {
                let distance = non_negative(distance)?;
                let border = self.border_of(dim);
                if border.safe_zone == distance {
                    return Err(
                        "Nothing changed. The world border damage buffer is already that distance"
                            .into(),
                    );
                }
                let per_block = border.damage_per_block;
                self.set_border_damage(dim, per_block, distance);
                Ok(format!(
                    "Set the world border damage buffer to {distance:.2} block(s)"
                ))
            }
            ["warning", "distance", distance] => {
                let distance = non_negative(distance)?.floor().min(f64::from(i32::MAX)) as i32;
                let border = self.border_of(dim);
                if border.warning_blocks == distance {
                    return Err(
                        "Nothing changed. The world border warning is already that distance".into(),
                    );
                }
                let ticks = border.warning_time;
                self.set_border_warning(dim, distance, ticks);
                Ok(format!(
                    "Set the world border warning distance to {distance} block(s)"
                ))
            }
            ["warning", "time", time] => {
                let ticks = i32::try_from(time_argument(time)?).unwrap_or(i32::MAX);
                let border = self.border_of(dim);
                if border.warning_time == ticks {
                    return Err(
                        "Nothing changed. The world border warning is already that amount of time"
                            .into(),
                    );
                }
                let blocks = border.warning_blocks;
                self.set_border_warning(dim, blocks, ticks);
                Ok(format!(
                    "Set the world border warning time to {} second(s)",
                    ticks / 20
                ))
            }
            _ => Err(
                "Usage: /worldborder <get|set|add|center|damage|warning> ...".into(),
            ),
        }
    }
}

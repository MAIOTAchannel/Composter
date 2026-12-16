//! `/experience` (and its alias `/xp`): add, set and query points or levels.

use super::{CommandSource, Game};
use crate::game::experience::xp_needed_for_next_level;

const USAGE: &str = "Usage: /experience (add|set) <players> <amount> [points|levels] | query <player> (points|levels)";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Points,
    Levels,
}

impl Unit {
    fn parse(token: &str) -> Option<Self> {
        match token {
            "points" => Some(Self::Points),
            "levels" => Some(Self::Levels),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Points => "points",
            Self::Levels => "levels",
        }
    }
}

fn parse_amount(token: &str, min: i32) -> Result<i32, String> {
    let amount: i32 = token.parse().map_err(|_| "Expected integer".to_owned())?;
    if amount < min {
        return Err(format!(
            "Integer must not be less than {min}, found {amount}"
        ));
    }
    Ok(amount)
}

impl Game {
    pub(super) fn cmd_experience(&mut self, source: CommandSource, rest: &str) {
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        let result = match tokens.as_slice() {
            [verb @ ("add" | "set"), target, amount] => {
                self.experience_change(source, target, amount, Unit::Points, *verb == "add")
            }
            [verb @ ("add" | "set"), target, amount, unit] => match Unit::parse(unit) {
                Some(unit) => self.experience_change(source, target, amount, unit, *verb == "add"),
                None => Err(USAGE.to_owned()),
            },
            ["query", target, unit] => match Unit::parse(unit) {
                Some(unit) => self.experience_query(source, target, unit),
                None => Err(USAGE.to_owned()),
            },
            _ => Err(USAGE.to_owned()),
        };
        match result {
            Ok(message) | Err(message) => self.reply(source, message),
        }
    }

    fn experience_query(
        &mut self,
        source: CommandSource,
        target: &str,
        unit: Unit,
    ) -> Result<String, String> {
        let uuid = self.resolve_single_target(source, target)?;
        let i = self
            .player_index(uuid)
            .ok_or_else(|| "No player was found".to_owned())?;
        let value = match unit {
            Unit::Points => self.xp_points_in_level(i),
            Unit::Levels => self.players[i].xp.level,
        };
        Ok(format!(
            "{} has {value} experience {}",
            self.players[i].profile.name,
            unit.name()
        ))
    }

    fn experience_change(
        &mut self,
        source: CommandSource,
        target: &str,
        amount: &str,
        unit: Unit,
        add: bool,
    ) -> Result<String, String> {
        let amount = parse_amount(amount, if add { i32::MIN } else { 0 })?;
        let targets = self.resolve_targets(source, target)?;
        let mut changed = Vec::new();
        for uuid in targets {
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            if self.players[i].closing {
                continue;
            }
            match (add, unit) {
                (true, Unit::Points) => self.give_xp_points(i, amount),
                (true, Unit::Levels) => self.give_xp_levels(i, amount),
                (false, Unit::Points) => {
                    if amount >= xp_needed_for_next_level(self.players[i].xp.level) {
                        continue;
                    }
                    self.set_xp_points(i, amount);
                }
                (false, Unit::Levels) => self.set_xp_levels(i, amount),
            }
            changed.push(self.players[i].profile.name.clone());
        }
        if changed.is_empty() {
            return Err(
                "Cannot set experience points above the maximum points for the player's current level"
                    .to_owned(),
            );
        }
        let (verb, preposition) = if add { ("Gave", "to") } else { ("Set", "on") };
        let who = if changed.len() == 1 {
            changed.remove(0)
        } else {
            format!("{} players", changed.len())
        };
        Ok(format!(
            "{verb} {amount} experience {} {preposition} {who}",
            unit.name()
        ))
    }
}

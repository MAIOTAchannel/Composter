//! `/effect give|clear`, with the vanilla syntax and feedback.

use composter_data::alchemy;
use composter_world::EffectInstance;

use super::{CommandSource, Game};
use crate::game::effects::Target;
use crate::game::potions::is_instant;

const USAGE: &str = "Usage: /effect give <players> <effect> [<seconds>|infinite] [<amplifier>] [<hideParticles>] | clear [<players>] [<effect>]";
/// `EffectCommands.give` accepts `0..=1000000` seconds.
const MAX_SECONDS: i32 = 1_000_000;

/// `MobEffect.getDisplayName` in English.
pub(in crate::game) fn display_name(name: &str) -> String {
    if name == "dolphins_grace" {
        return "Dolphin's Grace".to_owned();
    }
    name.split('_')
        .enumerate()
        .map(|(n, word)| match word {
            "of" | "the" if n > 0 => word.to_owned(),
            _ => {
                let mut chars = word.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                    .unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn find_effect(token: &str) -> Result<&'static alchemy::EffectDef, String> {
    let name = token.strip_prefix("minecraft:").unwrap_or(token);
    alchemy::effect_by_name(name).ok_or_else(|| format!("Unknown effect: {token}"))
}

fn count_text(names: &[String]) -> String {
    if names.len() == 1 {
        names[0].clone()
    } else {
        format!("{} targets", names.len())
    }
}

impl Game {
    pub(super) fn cmd_effect(&mut self, source: CommandSource, rest: &str) {
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        let result = match tokens.as_slice() {
            ["give", targets, effect, tail @ ..] if tail.len() <= 3 => {
                self.effect_give(source, targets, effect, tail)
            }
            ["clear"] => self.effect_clear(source, None, None),
            ["clear", targets] => self.effect_clear(source, Some(targets), None),
            ["clear", targets, effect] => self.effect_clear(source, Some(targets), Some(effect)),
            _ => Err(USAGE.to_owned()),
        };
        match result {
            Ok(message) | Err(message) => self.reply(source, message),
        }
    }

    fn effect_targets(
        &self,
        source: CommandSource,
        selector: &str,
    ) -> Result<Vec<(usize, String)>, String> {
        let uuids = self.resolve_targets(source, selector)?;
        Ok(uuids
            .into_iter()
            .filter_map(|uuid| self.player_index(uuid))
            .filter(|&i| !self.players[i].closing)
            .map(|i| (i, self.players[i].profile.name.clone()))
            .collect())
    }

    fn effect_give(
        &mut self,
        source: CommandSource,
        targets: &str,
        effect: &str,
        tail: &[&str],
    ) -> Result<String, String> {
        let def = find_effect(effect)?;
        let infinite = tail.first() == Some(&"infinite");
        let seconds = match tail.first() {
            None => 30,
            Some(_) if infinite => 30,
            Some(s) => {
                let value: i32 = s.parse().map_err(|_| "Expected integer".to_owned())?;
                if !(0..=MAX_SECONDS).contains(&value) {
                    return Err(format!(
                        "Integer must be between 0 and {MAX_SECONDS}, found {value}"
                    ));
                }
                value
            }
        };
        let amplifier = match tail.get(1) {
            None => 0,
            Some(s) => {
                let value: i32 = s.parse().map_err(|_| "Expected integer".to_owned())?;
                if !(0..=255).contains(&value) {
                    return Err(format!("Integer must be between 0 and 255, found {value}"));
                }
                value as u8
            }
        };
        let hide = match tail.get(2) {
            None | Some(&"false") => false,
            Some(&"true") => true,
            Some(other) => {
                return Err(format!(
                    "Invalid boolean, expected true or false but found '{other}'"
                ));
            }
        };
        let targets = self.effect_targets(source, targets)?;
        let duration = if infinite {
            composter_world::INFINITE_DURATION
        } else if is_instant(def.id) {
            seconds
        } else {
            seconds.saturating_mul(20)
        };
        let mut hit = Vec::new();
        for (i, name) in &targets {
            let mut instance = EffectInstance::new(def.id, duration, amplifier);
            instance.show_particles = !hide;
            instance.show_icon = true;
            if is_instant(def.id) {
                // `MobEffect.applyInstantenousEffect` right away; nothing is stored.
                if self.can_be_affected(Target::Player(*i), def.id) {
                    self.apply_instant_effect(Target::Player(*i), def.id, amplifier, 1.0);
                    hit.push(name.clone());
                }
            } else if self.add_effect(Target::Player(*i), instance) {
                hit.push(name.clone());
            }
        }
        if hit.is_empty() {
            return Err(
                "Unable to apply this effect (target is either immune to effects, or has something stronger)"
                    .to_owned(),
            );
        }
        Ok(format!(
            "Applied effect {} to {}",
            display_name(def.name),
            count_text(&hit)
        ))
    }

    fn effect_clear(
        &mut self,
        source: CommandSource,
        targets: Option<&str>,
        effect: Option<&str>,
    ) -> Result<String, String> {
        let targets = match targets {
            Some(selector) => self.effect_targets(source, selector)?,
            None => match source {
                CommandSource::Player(uuid) => self
                    .player_index(uuid)
                    .map(|i| vec![(i, self.players[i].profile.name.clone())])
                    .ok_or_else(|| "No player was found".to_owned())?,
                CommandSource::Console => {
                    return Err("An entity is required to run this command here".to_owned());
                }
            },
        };
        let def = effect.map(find_effect).transpose()?;
        let mut hit = Vec::new();
        for (i, name) in &targets {
            let changed = match def {
                Some(def) => self.remove_effect(Target::Player(*i), def.id),
                None => self.clear_effects(Target::Player(*i)) > 0,
            };
            if changed {
                hit.push(name.clone());
            }
        }
        if hit.is_empty() {
            return Err(match def {
                Some(_) => "Target doesn't have the requested effect".to_owned(),
                None => "Target has no effects to remove".to_owned(),
            });
        }
        Ok(match def {
            Some(def) => format!("Removed effect {} from {}", display_name(def.name), count_text(&hit)),
            None => format!("Removed every effect from {}", count_text(&hit)),
        })
    }
}

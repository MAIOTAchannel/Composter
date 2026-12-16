//! `/gamerule` (`GameRuleCommand`) and the effects of a rule change.

use composter_world::gamerules::{Rule, RuleValue};

use super::{CommandSource, Game, ViewUpdate};
use crate::session::Edition;

/// Every rule name the command accepts (short names first, sorted like the registry).
pub(super) fn rule_names() -> Vec<String> {
    let mut names: Vec<_> = Rule::ALL.iter().map(|r| r.name().to_owned()).collect();
    names.sort_unstable();
    names
}

pub(super) fn suggest(args: &[&str]) -> Vec<String> {
    match args {
        [] => rule_names(),
        [rule] => match Rule::from_name(rule) {
            Some(rule) if rule.is_bool() => vec!["false".into(), "true".into()],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

impl Game {
    /// `GameRules.set` with `MinecraftServer.onGameRuleChanged`: stores the value, tells the
    /// clients that mirror it, applies the rule's immediate effects and saves the world data.
    /// Returns whether the value changed.
    pub(in crate::game) fn set_game_rule(&mut self, rule: Rule, value: RuleValue) -> bool {
        if !self.world.rules.set(rule, value) {
            return false;
        }
        self.broadcast(ViewUpdate::GameRule { rule, value });
        if rule == Rule::SpectatorsGenerateChunks {
            // Spectators now load (or stop loading) the chunks that do not exist yet.
            for p in &mut self.players {
                p.view_dirty = true;
            }
        }
        if rule == Rule::AdvanceTime {
            // The clock the clients see stops or resumes.
            self.send_time();
        }
        self.save_world_data();
        true
    }

    pub(super) fn cmd_gamerule(&mut self, source: CommandSource, rest: &str) {
        let args: Vec<&str> = rest.split_whitespace().collect();
        let Some((name, value)) = (match args.as_slice() {
            [name] => Some((*name, None)),
            [name, value] => Some((*name, Some(*value))),
            _ => None,
        }) else {
            self.reply(source, "Unknown or incomplete command, see below for error");
            return;
        };
        let issuer = self.exec.as_ref().map_or(source, |exec| exec.reply_to);
        let is_bedrock = match issuer {
            CommandSource::Console => false,
            CommandSource::Player(uuid) => self
                .player_index(uuid)
                .is_some_and(|i| self.players[i].profile.edition == Edition::Bedrock),
        };
        let rule = Rule::from_name(name)
            .or_else(|| is_bedrock.then(|| Rule::from_bedrock(name)).flatten());
        let Some(rule) = rule else {
            self.reply(source, "Unknown or incomplete command, see below for error");
            return;
        };
        let Some(text) = value else {
            let current = self.world.rules.get(rule);
            self.reply_success(
                source,
                format!(
                    "Game rule {} is currently set to {}",
                    rule.name(),
                    current.serialize()
                ),
                false,
            );
            self.finish(current.command_result(), true);
            return;
        };
        let parsed = match rule.parse(text) {
            Ok(value) => value,
            Err(error) => {
                self.reply(source, error.to_string());
                return;
            }
        };
        if self.world.rules.get(rule) == parsed {
            self.fail(
                source,
                format!(
                    "Game rule {} is already set to {}",
                    rule.name(),
                    parsed.serialize()
                ),
            );
            return;
        }
        self.set_game_rule(rule, parsed);
        self.reply_success(
            source,
            format!(
                "Game rule {} is now set to {}",
                rule.name(),
                parsed.serialize()
            ),
            true,
        );
        self.finish(parsed.command_result(), true);
    }
}

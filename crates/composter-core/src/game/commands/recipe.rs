
use super::{CommandSource, Game};

impl Game {
    pub(super) fn cmd_recipe(&mut self, source: CommandSource, rest: &str) {
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        let [verb @ ("give" | "take"), target, name] = tokens.as_slice() else {
            self.reply(source, "Usage: /recipe <give|take> <players> <recipe|*>");
            return;
        };
        let targets = match self.resolve_targets(source, target) {
            Ok(targets) if !targets.is_empty() => targets,
            Ok(_) => {
                self.reply(source, "No players were found");
                return;
            }
            Err(reason) => {
                self.reply(source, reason);
                return;
            }
        };
        let all = composter_data::recipe_book::names();
        let selected: Vec<&str> = if *name == "*" {
            all.iter().map(String::as_str).collect()
        } else {
            let full = if name.contains(':') {
                (*name).to_owned()
            } else {
                format!("minecraft:{name}")
            };
            if !composter_data::recipe_book::known(&full) {
                self.reply(source, format!("Unknown recipe {full}"));
                return;
            }
            vec![all.iter().find(|n| **n == full).map(String::as_str).unwrap_or_default()]
        };
        let unlock = *verb == "give";
        let mut total = 0;
        let mut changed = 0;
        let mut first = None;
        for target in targets {
            if let Some(player) = self.player_index(target) {
                let count = self.change_recipe_book(player, &selected, unlock);
                if count > 0 {
                    total += count;
                    changed += 1;
                    first.get_or_insert(player);
                }
            }
        }
        let Some(first) = first else {
            self.fail(source, if unlock {
                "No new recipes were learned"
            } else {
                "No recipes could be forgotten"
            });
            return;
        };
        let label = if changed == 1 {
            self.players[first].profile.name.clone()
        } else {
            format!("{changed} player(s)")
        };
        let reply = if unlock {
            format!("Unlocked {total} recipe(s) for {label}")
        } else {
            format!("Took {total} recipe(s) from {label}")
        };
        self.reply_success(source, reply, true);
        self.finish(total as i32, true);
    }
}

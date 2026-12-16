//! `/advancement grant|revoke` (`AdvancementCommands`) and the per-player progress store the
//! command works on (`PlayerAdvancements.award` / `revoke`).
//!
//! Progress also changes through the criterion triggers ([`super::super::triggers`]). It is saved
//! in `players/advancements/<uuid>.json` like vanilla; the client is told by [`super::super::advancements`].

use std::time::{SystemTime, UNIX_EPOCH};

use composter_data::datapack;
use composter_world::gamerules::Rule;
use serde_json::Value;

use super::selector::Ent;
use super::{CommandSource, Game, ViewUpdate};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Grant,
    Revoke,
}

/// `AdvancementCommands.Mode`: which relatives of the named advancement are included.
#[derive(Clone, Copy)]
enum Mode {
    Only,
    Through,
    From,
    Until,
}

fn short(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// The `requirements` of an advancement: groups of criteria of which one each must be done.
pub(in crate::game) fn requirements(advancement: &Value) -> Vec<Vec<String>> {
    let listed: Vec<Vec<String>> = advancement["requirements"]
        .as_array()
        .map(|groups| {
            groups
                .iter()
                .map(|group| {
                    group
                        .as_array()
                        .map(|names| names.iter().filter_map(|n| n.as_str().map(str::to_owned)).collect())
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default();
    if !listed.is_empty() {
        return listed;
    }
    advancement["criteria"]
        .as_object()
        .map(|c| c.keys().map(|k| vec![k.clone()]).collect())
        .unwrap_or_default()
}

/// `Advancement.name`: the decorated title of a displayed advancement, else its id.
fn name_of(id: &str) -> String {
    match datapack::advancement_title(id) {
        Some(title) => format!("[{title}]"),
        None if id.contains(':') => id.to_owned(),
        None => format!("minecraft:{id}"),
    }
}

/// `yyyy-MM-dd HH:mm:ss +0000`, the time format of the advancement file.
fn timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from the day count (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} +0000",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

impl Game {
    pub(in crate::game) fn adv_done(&self, i: usize, id: &str, advancement: &Value) -> bool {
        let Some(entry) = self.players[i].advancements.get(id) else {
            return false;
        };
        let groups = requirements(advancement);
        !groups.is_empty()
            && groups
                .iter()
                .all(|g| g.iter().any(|c| entry.criteria.contains_key(c)))
    }

    /// `PlayerAdvancements.award`: marks one criterion obtained; true if it was not yet.
    pub(in crate::game) fn award_criterion(&mut self, i: usize, id: &str, criterion: &str) -> bool {
        let Some(advancement) = self.advancement_def(id) else {
            return false;
        };
        if advancement["criteria"].get(criterion).is_none() {
            return false;
        }
        if self.players[i]
            .advancements
            .get(id)
            .is_some_and(|e| e.criteria.contains_key(criterion))
        {
            return false;
        }
        // CraftBukkit: PlayerAdvancementCriterionGrantEvent before the progress is recorded.
        if self.listening() {
            let uuid = self.players[i].profile.uuid;
            let mut event = crate::extension::Event::AdvancementCriterionGrant {
                player: uuid,
                id: if id.contains(':') { id.to_owned() } else { format!("minecraft:{id}") },
                criterion: criterion.to_owned(),
                cancelled: false,
            };
            self.fire(&mut event);
            if matches!(event, crate::extension::Event::AdvancementCriterionGrant { cancelled: true, .. }) {
                return false;
            }
            if self.player_index(uuid) != Some(i) {
                return false;
            }
        }
        let entry = self.players[i].advancements.entry(id.to_owned()).or_default();
        let was_done = entry.done;
        entry.criteria.insert(criterion.to_owned(), timestamp());
        let done = self.adv_done(i, id, &advancement);
        if let Some(e) = self.players[i].advancements.get_mut(id) {
            e.done = done;
        }
        self.adv_mark(i, id, !was_done && done);
        if !was_done && done {
            let uuid = self.players[i].profile.uuid;
            self.fire(&mut crate::extension::Event::AdvancementDone {
                player: uuid,
                id: if id.contains(':') { id.to_owned() } else { format!("minecraft:{id}") },
            });
            let Some(i) = self.player_index(uuid) else {
                return true;
            };
            self.grant_rewards(i, &advancement);
            self.announce_advancement(i, id, &advancement);
        }
        true
    }

    /// `PlayerAdvancements.revoke`: takes one criterion back; true if the player had it.
    pub(in crate::game) fn revoke_criterion(&mut self, i: usize, id: &str, criterion: &str) -> bool {
        let Some(advancement) = self.advancement_def(id) else {
            return false;
        };
        let Some(entry) = self.players[i].advancements.get_mut(id) else {
            return false;
        };
        if entry.criteria.remove(criterion).is_none() {
            return false;
        }
        let empty = entry.criteria.is_empty();
        let was_done = entry.done;
        let done = self.adv_done(i, id, &advancement);
        if empty {
            self.players[i].advancements.remove(id);
        } else if let Some(e) = self.players[i].advancements.get_mut(id) {
            e.done = done;
        }
        self.adv_mark(i, id, was_done && !done);
        true
    }

    /// `AdvancementRewards.grant`: experience, loot tables, recipes and the `function` reward.
    fn grant_rewards(&mut self, i: usize, advancement: &Value) {
        let rewards = &advancement["rewards"];
        if let Some(points) = rewards["experience"].as_i64().filter(|p| *p > 0) {
            self.give_xp_points(i, points.min(i64::from(i32::MAX)) as i32);
        }
        if let Some(tables) = rewards["loot"].as_array() {
            for table in tables.iter().filter_map(Value::as_str) {
                self.reward_loot(i, table);
            }
        }
        if let Some(recipes) = rewards["recipes"].as_array() {
            let names: Vec<&str> = recipes
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| composter_data::recipe_book::known(name))
                .collect();
            if !names.is_empty() {
                self.change_recipe_book(i, &names, true);
            }
        }
        if let Some(function) = rewards["function"].as_str() {
            self.run_reward_function(i, function);
        }
    }

    /// The `loot` reward: the table is rolled with the player as `this` at the player's position
    /// and the stacks go into the inventory, the rest is thrown (`AdvancementRewards.grant`).
    pub(in crate::game) fn reward_loot(&mut self, i: usize, table: &str) {
        let p = &self.players[i];
        let mainhand = p.inventory[usize::from(p.held)].clone();
        let ctx = composter_data::loot_json::JsonContext {
            this_entity: Some(crate::game::loot_items::player_info(mainhand.as_ref())),
            origin: Some([p.position.x, p.position.y, p.position.z]),
            dimension: Some(p.dim.key().to_owned()),
            ..Default::default()
        };
        let id = table.strip_prefix("minecraft:").unwrap_or(table);
        let rolled = {
            let mut world = crate::game::loot_items::ChunkWorld::new(&self.chunks, &mut self.maps, &*self.generator, self.dim);
            composter_data::loot_json::roll_table(id, &ctx, &mut world, &mut self.rng)
        };
        for stack in rolled.iter().flatten().filter_map(crate::game::loot_items::new_item) {
            let left = crate::game::inventory::add_to_main(&mut self.players[i], stack.clone());
            if left > 0 {
                let mut rest = stack;
                rest.count = left;
                self.throw_stack(i, rest);
            }
        }
        self.flush_slots(i);
    }

    /// The chat line of a completed advancement (`DisplayInfo.type().createAnnouncement`).
    fn announce_advancement(&mut self, i: usize, id: &str, advancement: &Value) {
        let display = &advancement["display"];
        if display.is_null()
            || display["announce_to_chat"].as_bool() == Some(false)
            || !self.rule(Rule::ShowAdvancementMessages)
        {
            return;
        }
        let verb = match display["frame"].as_str() {
            Some("challenge") => "has completed the challenge",
            Some("goal") => "has reached the goal",
            _ => "has made the advancement",
        };
        let text = format!("{} {verb} {}", self.players[i].profile.name, name_of(id));
        // A broadcast is logged, not a second reply to a remote command.
        tracing::info!(target: "console", "{text}");
        self.broadcast(ViewUpdate::SystemMessage(text));
    }

    pub(in crate::game) fn cmd_advancement(&mut self, source: CommandSource, rest: &str) {
        match self.advancement_command(source, rest) {
            Ok((text, count)) => {
                self.reply_success(source, text, true);
                self.finish(count, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn advancement_command(
        &mut self,
        source: CommandSource,
        rest: &str,
    ) -> Result<(String, i32), String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let [verb, target, tail @ ..] = words.as_slice() else {
            return Err("Unknown or incomplete command, see below for error".into());
        };
        let action = if *verb == "grant" {
            Action::Grant
        } else {
            Action::Revoke
        };
        let found = self.select(source, target, true)?;
        let players: Vec<usize> = found
            .iter()
            .filter_map(|e| match e {
                Ent::Player(uuid) => self.player_index(*uuid),
                _ => None,
            })
            .collect();
        if players.is_empty() {
            return Err("No player was found".into());
        }
        let (mode, tail) = match tail {
            ["everything"] => {
                let all: Vec<String> = datapack::advancements().keys().cloned().collect();
                return self.advancement_perform(&players, action, &all);
            }
            ["only", t @ ..] => (Mode::Only, t),
            ["from", t @ ..] => (Mode::From, t),
            ["until", t @ ..] => (Mode::Until, t),
            ["through", t @ ..] => (Mode::Through, t),
            _ => return Err("Unknown or incomplete command, see below for error".into()),
        };
        let [name, criterion @ ..] = tail else {
            return Err("Unknown or incomplete command, see below for error".into());
        };
        let id = short(name);
        if datapack::advancement(id).is_none() || name.contains(':') && !name.starts_with("minecraft:") {
            let full = if name.contains(':') {
                (*name).to_owned()
            } else {
                format!("minecraft:{name}")
            };
            return Err(format!("Unknown advancement: {full}"));
        }
        if !criterion.is_empty() {
            let criterion = criterion.join(" ");
            return self.advancement_criterion(&players, action, id, &criterion);
        }
        let mut ids: Vec<String> = Vec::new();
        if matches!(mode, Mode::Through | Mode::Until) {
            let mut at = datapack::advancement(id).and_then(|a| a["parent"].as_str());
            while let Some(parent) = at {
                ids.push(short(parent).to_owned());
                at = datapack::advancement(parent).and_then(|a| a["parent"].as_str());
            }
        }
        ids.push(id.to_owned());
        if matches!(mode, Mode::Through | Mode::From) {
            fn children(id: &str, out: &mut Vec<String>) {
                for child in datapack::advancement_children(id) {
                    out.push(child.clone());
                    children(child, out);
                }
            }
            children(id, &mut ids);
        }
        self.advancement_perform(&players, action, &ids)
    }

    fn advancement_perform(
        &mut self,
        players: &[usize],
        action: Action,
        ids: &[String],
    ) -> Result<(String, i32), String> {
        let mut total = 0;
        let mut non_zero: Vec<usize> = Vec::new();
        for &i in players {
            let mut count = 0;
            for id in ids {
                let Some(advancement) = datapack::advancement(id) else {
                    continue;
                };
                let criteria: Vec<String> = advancement["criteria"]
                    .as_object()
                    .map(|c| c.keys().cloned().collect())
                    .unwrap_or_default();
                let changed = match action {
                    Action::Grant => {
                        if self.adv_done(i, id, advancement) {
                            false
                        } else {
                            let mut any = false;
                            for criterion in &criteria {
                                any |= self.award_criterion(i, id, criterion);
                            }
                            any
                        }
                    }
                    Action::Revoke => {
                        let obtained: Vec<String> = self.players[i]
                            .advancements
                            .get(id)
                            .map(|e| e.criteria.keys().cloned().collect())
                            .unwrap_or_default();
                        for criterion in &obtained {
                            self.revoke_criterion(i, id, criterion);
                        }
                        !obtained.is_empty()
                    }
                };
                count += i32::from(changed);
            }
            total += count;
            if count != 0 {
                non_zero.push(i);
            }
        }
        let single = ids.len() == 1;
        let subject = if single {
            name_of(&ids[0])
        } else {
            ids.len().to_string()
        };
        let shape = if single { "one" } else { "many" };
        if total == 0 {
            let who = if players.len() == 1 {
                (self.players[players[0]].profile.name.clone(), "one")
            } else {
                (players.len().to_string(), "many")
            };
            let to = if who.1 == "one" { "one" } else { "many" };
            let text = match (action, shape, to) {
                (Action::Grant, "one", "one") => {
                    format!("Couldn't grant advancement {subject} to {} as they already have it", who.0)
                }
                (Action::Grant, "one", _) => {
                    format!("Couldn't grant advancement {subject} to {} players as they already have it", who.0)
                }
                (Action::Grant, _, "one") => {
                    format!("Couldn't grant {subject} advancements to {} as they already have them", who.0)
                }
                (Action::Grant, _, _) => {
                    format!("Couldn't grant {subject} advancements to {} players as they already have them", who.0)
                }
                (Action::Revoke, "one", "one") => {
                    format!("Couldn't revoke advancement {subject} from {} as they don't have it", who.0)
                }
                (Action::Revoke, "one", _) => {
                    format!("Couldn't revoke advancement {subject} from {} players as they don't have it", who.0)
                }
                (Action::Revoke, _, "one") => {
                    format!("Couldn't revoke {subject} advancements from {} as they don't have them", who.0)
                }
                (Action::Revoke, _, _) => {
                    format!("Couldn't revoke {subject} advancements from {} players as they don't have them", who.0)
                }
            };
            return Err(text);
        }
        let who = if non_zero.len() == 1 {
            self.players[non_zero[0]].profile.name.clone()
        } else {
            non_zero.len().to_string()
        };
        let many_players = non_zero.len() != 1;
        let text = match (action, single, many_players) {
            (Action::Grant, true, false) => format!("Granted the advancement {subject} to {who}"),
            (Action::Grant, true, true) => format!("Granted the advancement {subject} to {who} players"),
            (Action::Grant, false, false) => format!("Granted {subject} advancements to {who}"),
            (Action::Grant, false, true) => format!("Granted {subject} advancements to {who} players"),
            (Action::Revoke, true, false) => format!("Revoked the advancement {subject} from {who}"),
            (Action::Revoke, true, true) => format!("Revoked the advancement {subject} from {who} players"),
            (Action::Revoke, false, false) => format!("Revoked {subject} advancements from {who}"),
            (Action::Revoke, false, true) => format!("Revoked {subject} advancements from {who} players"),
        };
        Ok((text, total))
    }

    fn advancement_criterion(
        &mut self,
        players: &[usize],
        action: Action,
        id: &str,
        criterion: &str,
    ) -> Result<(String, i32), String> {
        let advancement = datapack::advancement(id).ok_or("Unknown advancement")?;
        if advancement["criteria"].get(criterion).is_none() {
            return Err(format!(
                "The advancement {} does not contain the criterion '{criterion}'",
                name_of(id)
            ));
        }
        let name = name_of(id);
        let mut non_zero: Vec<usize> = Vec::new();
        for &i in players {
            let changed = match action {
                Action::Grant => self.award_criterion(i, id, criterion),
                Action::Revoke => self.revoke_criterion(i, id, criterion),
            };
            if changed {
                non_zero.push(i);
            }
        }
        let grant = action == Action::Grant;
        if non_zero.is_empty() {
            return Err(match (grant, players.len() == 1) {
                (true, true) => format!(
                    "Couldn't grant criterion '{criterion}' of advancement {name} to {} as they already have it",
                    self.players[players[0]].profile.name
                ),
                (true, false) => format!(
                    "Couldn't grant criterion '{criterion}' of advancement {name} to {} players as they already have it",
                    players.len()
                ),
                (false, true) => format!(
                    "Couldn't revoke criterion '{criterion}' of advancement {name} from {} as they don't have it",
                    self.players[players[0]].profile.name
                ),
                (false, false) => format!(
                    "Couldn't revoke criterion '{criterion}' of advancement {name} from {} players as they don't have it",
                    players.len()
                ),
            });
        }
        let one = non_zero.len() == 1;
        let who = if one {
            self.players[non_zero[0]].profile.name.clone()
        } else {
            non_zero.len().to_string()
        };
        let text = match (grant, one) {
            (true, true) => format!("Granted criterion '{criterion}' of advancement {name} to {who}"),
            (true, false) => format!("Granted criterion '{criterion}' of advancement {name} to {who} players"),
            (false, true) => format!("Revoked criterion '{criterion}' of advancement {name} from {who}"),
            (false, false) => format!("Revoked criterion '{criterion}' of advancement {name} from {who} players"),
        };
        Ok((text, non_zero.len() as i32))
    }
}

//! Built-in core commands, target selectors, permissions, and the client command list.
//!
//! Every command line from a player or the console is offered to the extension first via
//! [`Event::Command`]. If the extension leaves `handled == false`, [`Game::run_core_command`]
//! parses and executes the core's own commands here before falling back to "Unknown command".
//! Parsing is total: any malformed, overflowing, non-finite, or over-long input yields a
//! readable error message and never panics.

mod advancement;
pub(in crate::game) use advancement::requirements as advancement_requirements;
mod bedrock;
mod blocks;
mod bossbar;
mod data;
mod effect;
pub(super) use effect::display_name;
mod entity_cmds;
mod compute_data;
mod execute;
pub(in crate::game) mod extra;
mod experience;
mod function;
mod gamerule;
mod help;
mod item;

/// ItemParser of the commands: item[component=value,...] as a stack.
pub(in crate::game) fn parse_item_spec(input: &str) -> Result<ItemStack, String> {
    item::parse(input)
}
pub(in crate::game) mod misc;
pub(in crate::game) mod nbt;
pub(in crate::game) mod particle_opts;
mod recipe;
mod scoreboard;
pub(in crate::game) mod selector;
mod spawn;
mod spread;
pub(in crate::game) mod syntax;
mod table;
mod text;
mod item_cmd;
mod loot;
pub(in crate::game) mod tick_cmd;
mod time;
mod world_border;
pub(in crate::game) mod place;
mod world_cmds;

use std::collections::BTreeMap;

use composter_data::alchemy;
use composter_data::items::{self, max_stack_size};
use composter_world::Dimension;
use uuid::Uuid;

use super::{Game, MAX_COMMAND_CHARS, MAX_HORIZONTAL, MAX_VERTICAL, Player, clamp_position};
use crate::extension::{CommandSource, CoreApi, Event};
use crate::session::Edition;
use crate::session::{
    CommandInfo, GameMode, INVENTORY_SLOTS, ItemStack, Position, Rotation, Slot, Velocity,
    ViewUpdate,
};

/// Maximum stacks `/give` may grant in one command (matches vanilla `GiveCommand.MAX_STACKS`).
const MAX_GIVE_STACKS: u32 = 100;
#[derive(Clone, Copy)]
enum ClearFilter {
    All,
    Item(u32),
    Tag(&'static [u16]),
}
impl ClearFilter {
    fn matches(self, item: u32) -> bool {
        match self {
            Self::All => true,
            Self::Item(id) => id == item,
            Self::Tag(members) => {
                u16::try_from(item).is_ok_and(|id| members.binary_search(&id).is_ok())
            }
        }
    }
}

const MAX_SUGGESTIONS: usize = 100;
/// Keep repeated completion requests from monopolizing the tick thread or plugin callbacks.
const MAX_SUGGESTION_REQUESTS_PER_TICK: u32 = 4;

/// Metadata for a built-in command.
struct CoreCommand {
    name: &'static str,
    usage: &'static str,
    description: &'static str,
    op_only: bool,
}

const CORE_COMMANDS: &[CoreCommand] = &[
    CoreCommand {
        name: "clear",
        usage: "/clear [player] [item] [maxCount]",
        description: "Clear items from a player's inventory",
        op_only: true,
    },
    CoreCommand {
        name: "difficulty",
        usage: "/difficulty [peaceful|easy|normal|hard]",
        description: "Query or change the world difficulty",
        op_only: true,
    },
    CoreCommand {
        name: "execute",
        usage: "/execute [<modifier> ...] run <command> | (if|unless) <condition>",
        description: "Execute a command with the current source",
        op_only: true,
    },
    CoreCommand {
        name: "effect",
        usage: "/effect give <players> <effect> [<seconds>|infinite] [<amplifier>] [<hideParticles>] | clear [<players>] [<effect>]",
        description: "Add or remove status effects",
        op_only: true,
    },
    CoreCommand {
        name: "experience",
        usage: "/experience (add|set) <players> <amount> [points|levels] | query <player> (points|levels)",
        description: "Add, set or query experience points and levels",
        op_only: true,
    },
    CoreCommand {
        name: "xp",
        usage: "/xp (add|set) <players> <amount> [points|levels] | query <player> (points|levels)",
        description: "Add, set or query experience points and levels",
        op_only: true,
    },
    CoreCommand {
        name: "fill",
        usage: "/fill <from> <to> <block> [replace|keep|destroy|strict|outline|hollow]",
        description: "Fill an area with blocks",
        op_only: true,
    },
    CoreCommand {
        name: "summon",
        usage: "/summon <entity> [x y z]",
        description: "Summon a living entity",
        op_only: true,
    },
    CoreCommand {
        name: "setblock",
        usage: "/setblock <pos> <block> [replace|keep|destroy|strict]",
        description: "Set a block in the world",
        op_only: true,
    },
    CoreCommand {
        name: "deop",
        usage: "/deop <player>",
        description: "Revoke operator status from a player",
        op_only: true,
    },
    CoreCommand {
        name: "gamerule",
        usage: "/gamerule <rule> [value]",
        description: "Query or change a game rule",
        op_only: true,
    },
    CoreCommand {
        name: "gamemode",
        usage: "/gamemode <survival|creative|adventure|spectator> [player]",
        description: "Change a player's game mode",
        op_only: true,
    },
    CoreCommand {
        name: "give",
        usage: "/give <player> <item> [count]",
        description: "Give an item to a player",
        op_only: true,
    },
    CoreCommand {
        name: "recipe",
        usage: "/recipe <give|take> <players> <recipe|*>",
        description: "Give or remove recipe book discoveries",
        op_only: true,
    },
    CoreCommand {
        name: "help",
        usage: "/help [command]",
        description: "List available commands or show usage for one command",
        op_only: false,
    },
    CoreCommand {
        name: "kick",
        usage: "/kick <player> [reason...]",
        description: "Disconnect a player from the server",
        op_only: true,
    },
    CoreCommand {
        name: "kill",
        usage: "/kill [player]",
        description: "Kill a player",
        op_only: true,
    },
    CoreCommand {
        name: "list",
        usage: "/list [uuids]",
        description: "List online players",
        op_only: false,
    },
    CoreCommand {
        name: "me",
        usage: "/me <action...>",
        description: "Broadcast an action message",
        op_only: false,
    },
    CoreCommand {
        name: "msg",
        usage: "/msg <player> <message...>",
        description: "Send a private message to a player",
        op_only: false,
    },
    CoreCommand {
        name: "op",
        usage: "/op <player>",
        description: "Grant operator status to a player",
        op_only: true,
    },
    CoreCommand {
        name: "save-all",
        usage: "/save-all [flush]",
        description: "Save the world and players to disk",
        op_only: true,
    },
    CoreCommand {
        name: "say",
        usage: "/say <message...>",
        description: "Broadcast a message to all players",
        op_only: true,
    },
    CoreCommand {
        name: "seed",
        usage: "/seed",
        description: "Display the world seed",
        op_only: true,
    },
    CoreCommand {
        name: "setworldspawn",
        usage: "/setworldspawn [x y z [yaw pitch]]",
        description: "Set the world spawn point",
        op_only: true,
    },
    CoreCommand {
        name: "spawnpoint",
        usage: "/spawnpoint [targets] [x y z] [angle]",
        description: "Set the respawn point of players",
        op_only: true,
    },
    CoreCommand {
        name: "stop",
        usage: "/stop",
        description: "Stop the server",
        op_only: true,
    },
    CoreCommand {
        name: "teleport",
        usage: "/teleport <target> | <x> <y> <z> | <who> <target> | <who> <x> <y> <z>",
        description: "Teleport players to another player or coordinates",
        op_only: true,
    },
    CoreCommand {
        name: "tell",
        usage: "/tell <player> <message...>",
        description: "Send a private message to a player",
        op_only: false,
    },
    CoreCommand {
        name: "time",
        usage: "/time [of <clock>] <set|add|query|pause|resume|rate>",
        description: "Query or change the world time",
        op_only: true,
    },
    CoreCommand {
        name: "tp",
        usage: "/tp <target> | <x> <y> <z> | <who> <target> | <who> <x> <y> <z>",
        description: "Teleport players to another player or coordinates",
        op_only: true,
    },
    CoreCommand {
        name: "w",
        usage: "/w <player> <message...>",
        description: "Send a private message to a player",
        op_only: false,
    },
    CoreCommand {
        name: "weather",
        usage: "/weather <clear|rain|thunder> [duration]",
        description: "Set the weather",
        op_only: true,
    },
    CoreCommand {
        name: "worldborder",
        usage: "/worldborder <get|set|add|center|damage|warning> ...",
        description: "Query or change the world border",
        op_only: true,
    },
];

pub(in crate::game) fn is_core_command(name: &str) -> bool {
    lookup_core_command(name).is_some()
}

fn lookup_core_command(name: &str) -> Option<&'static CoreCommand> {
    CORE_COMMANDS
        .iter()
        .chain(table::EXTRA_COMMANDS)
        .find(|c| c.name == name)
}

/// Splits off the first whitespace-delimited token and returns `(token, rest_trimmed_start)`.
pub(in crate::game) fn split_first_token(s: &str) -> Option<(&str, &str)> {
    let trimmed = s.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.find(char::is_whitespace) {
        Some(idx) => {
            let (head, tail) = trimmed.split_at(idx);
            Some((head, tail.trim_start()))
        }
        None => Some((trimmed, "")),
    }
}

fn parse_game_mode(token: &str) -> Option<GameMode> {
    match token.to_ascii_lowercase().as_str() {
        "survival" | "0" => Some(GameMode::Survival),
        "creative" | "1" => Some(GameMode::Creative),
        "adventure" | "2" => Some(GameMode::Adventure),
        "spectator" | "3" => Some(GameMode::Spectator),
        _ => None,
    }
}

fn game_mode_label(mode: GameMode) -> &'static str {
    match mode {
        GameMode::Survival => "Survival Mode",
        GameMode::Creative => "Creative Mode",
        GameMode::Adventure => "Adventure Mode",
        GameMode::Spectator => "Spectator Mode",
    }
}

fn parse_coord(token: &str, base: Option<f64>) -> Result<f64, String> {
    if let Some(rest) = token.strip_prefix('~') {
        let Some(origin) = base else {
            return Err("Relative coordinates cannot be used from console".to_string());
        };
        if rest.is_empty() {
            return Ok(origin);
        }
        let offset: f64 = rest
            .parse()
            .map_err(|_| format!("Invalid coordinate: {token}"))?;
        if !offset.is_finite() {
            return Err(format!("Invalid coordinate: {token}"));
        }
        let value = origin + offset;
        if !value.is_finite() {
            return Err(format!("Coordinate out of range: {token}"));
        }
        Ok(value)
    } else {
        let value: f64 = token
            .parse()
            .map_err(|_| format!("Invalid coordinate: {token}"))?;
        if !value.is_finite() {
            return Err(format!("Invalid coordinate: {token}"));
        }
        Ok(value)
    }
}

fn parse_block_coord(token: &str, base: Option<i32>, limit: i32) -> Result<i32, String> {
    let value = if let Some(rest) = token.strip_prefix('~') {
        let Some(origin) = base else {
            return Err("Relative coordinates cannot be used from console".to_string());
        };
        if rest.is_empty() {
            origin
        } else {
            let offset: i32 = rest
                .parse()
                .map_err(|_| format!("Invalid coordinate: {token}"))?;
            origin
                .checked_add(offset)
                .ok_or_else(|| format!("Coordinate out of range: {token}"))?
        }
    } else {
        token
            .parse::<i32>()
            .map_err(|_| format!("Invalid coordinate: {token}"))?
    };
    if value < -limit || value > limit {
        return Err(format!("Coordinate out of range: {token}"));
    }
    Ok(value)
}

impl Game {
    /// Registry arguments that fail after their token get a Brigadier context line.
    fn registry_failure(&mut self, source: CommandSource, root: &str, rest: &str, error: String) {
        let line = format!("{root} {rest}");
        let failure = syntax::Failure { message: error, cursor: line.len() };
        self.fail(source, &failure.message);
        if !self.cmd.forked {
            self.reply(source, failure.context(&line));
        }
    }

    /// Commands a client may offer for completion: the core commands permitted for `is_op`
    /// merged with the extension's commands (extension entries win on name collisions),
    /// deduplicated and sorted by lowercase name.
    pub(super) fn commands_for(&self, is_op: bool) -> Vec<CommandInfo> {
        self.collect_commands(if is_op { self.config.op_permission_level.min(4) } else { 0 }, is_op, None)
    }

    pub(super) fn commands_for_player(&self, player: &Player) -> Vec<CommandInfo> {
        let level = if player.op { self.config.op_permission_level.min(4) } else { 0 };
        self.collect_commands(level, player.op, Some(player))
    }

    fn collect_commands(
        &self,
        level: u8,
        is_op: bool,
        player: Option<&Player>,
    ) -> Vec<CommandInfo> {
        let mut map: BTreeMap<String, CommandInfo> = BTreeMap::new();
        for cmd in CORE_COMMANDS.iter().chain(table::EXTRA_COMMANDS) {
            let tree = composter_data::command_tree::command_tree();
            let needed = tree.command(cmd.name).map_or(0, |node| tree.nodes[node].level);
            if !cmd.op_only || (is_op && level >= needed) {
                map.insert(
                    cmd.name.to_string(),
                    CommandInfo {
                        name: cmd.name.to_string(),
                        description: cmd.description.to_string(),
                        is_extension: false,
                        requires_permission: false,
                    },
                );
            }
        }
        // Bedrock-only hints have the same permissions as their parser. Add these
        // before applying extension overrides and PlayerCommandSend filters.
        if is_op && level >= 2 && player.is_some_and(|p| p.profile.edition == Edition::Bedrock) {
            for (name, description) in [
                ("aimassist", "Set or clear camera assist settings"),
                ("camera", "Select or release the assisted first-person camera"),
            ] {
                map.insert(name.into(), CommandInfo {
                    name: name.into(),
                    description: description.into(),
                    is_extension: false,
                    requires_permission: false,
                });
            }
        }
        let permitted = player.map(|p| &p.permitted_extension_commands);
        for cmd in &self.extension_commands {
            let key = cmd.name.to_ascii_lowercase();
            if cmd.requires_permission && permitted.is_some_and(|names| !names.contains(&key)) {
                map.remove(&key);
            } else {
                map.insert(
                    key,
                    CommandInfo {
                        name: cmd.name.clone(),
                        description: cmd.description.clone(),
                        is_extension: true,
                        requires_permission: cmd.requires_permission,
                    },
                );
            }
        }
        map.into_values().collect()
    }

    /// Sends the player the command tree they may use, after `PlayerCommandSendEvent` let the
    /// extension remove names. While an extension call is running the send waits until it returns
    /// (the extension is not reachable meanwhile), like `Commands.sendCommands` firing the event
    /// for a server-wide `syncCommands`.
    pub(super) fn send_command_tree(&mut self, i: usize) {
        let uuid = self.players[i].profile.uuid;
        if self.in_extension {
            if !self.command_resends.contains(&uuid) {
                self.command_resends.push(uuid);
            }
            return;
        }
        let mut list = self.commands_for_player(&self.players[i]);
        if self.listening() {
            let mut event = Event::PlayerCommandSend {
                player: uuid,
                commands: list.iter().map(|c| c.name.clone()).collect(),
            };
            self.fire(&mut event);
            if let Event::PlayerCommandSend { commands, .. } = event {
                let keep: std::collections::HashSet<String> = commands.into_iter().collect();
                list.retain(|c| keep.contains(&c.name));
            }
        }
        if let Some(i) = self.player_index(uuid) {
            self.players[i].send(ViewUpdate::Commands(list));
        }
    }

    /// Sends the command lists whose change was postponed by [`Game::send_command_tree`].
    pub(super) fn flush_command_resends(&mut self) {
        while !self.in_extension && !self.command_resends.is_empty() {
            let uuid = self.command_resends.remove(0);
            if let Some(i) = self.player_index(uuid) {
                self.send_command_tree(i);
            }
        }
    }

    pub(super) fn command_suggestions(&mut self, i: usize, id: i32, input: &str) {
        let mut suggestions = Vec::new();
        let mut start = input.len();
        self.players[i].suggestion_requests += 1;
        if self.players[i].suggestion_requests <= MAX_SUGGESTION_REQUESTS_PER_TICK
            && input.chars().count() <= MAX_COMMAND_CHARS + 1
        {
            let source = self.players[i].profile.uuid;
            let line = input.strip_prefix('/').unwrap_or(input);
            let start_in_line = line.rfind(char::is_whitespace).map_or(0, |offset| {
                offset + line[offset..].chars().next().unwrap_or(' ').len_utf8()
            });
            start = input.len() - line.len() + start_in_line;
            let prefix = line[start_in_line..].to_ascii_lowercase();
            let available = self.commands_for_player(&self.players[i]);
            let mut preceding = line[..start_in_line].split_whitespace();

            if let Some(command) = preceding.next() {
                if let Some(command) = available
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(command))
                {
                    let args: Vec<&str> = preceding.collect();
                    if command.is_extension {
                        let mut event = Event::CommandSuggestions {
                            player: source,
                            line: line.to_owned(),
                            suggestions: Vec::new(),
                        };
                        self.fire(&mut event);
                        if let Event::CommandSuggestions {
                            suggestions: output,
                            ..
                        } = event
                        {
                            suggestions = output;
                        }
                    } else {
                        suggestions =
                            self.suggest_core_arguments(&command.name, &args, &prefix, &available);
                    }
                }
            } else {
                suggestions.extend(
                    available
                        .into_iter()
                        .map(|command| command.name)
                        .filter(|label| label.to_ascii_lowercase().starts_with(&prefix)),
                );
            }
        }
        if self.listening() && self.players[i].suggestion_requests <= MAX_SUGGESTION_REQUESTS_PER_TICK {
            let mut event = Event::TabComplete {
                player: self.players[i].profile.uuid,
                buffer: input.to_owned(),
                completions: std::mem::take(&mut suggestions),
                cancelled: false,
            };
            self.fire(&mut event);
            if let Event::TabComplete { completions, cancelled, .. } = event {
                if cancelled {
                    // Like CraftBukkit, a cancelled completion is not answered at all.
                    return;
                }
                suggestions = completions;
            }
        }
        suggestions
            .retain(|value| !value.is_empty() && value.encode_utf16().count() <= MAX_COMMAND_CHARS);
        suggestions.sort_unstable();
        suggestions.dedup();
        suggestions.truncate(MAX_SUGGESTIONS);
        self.players[i].send(ViewUpdate::CommandSuggestions {
            id,
            start: input[..start].encode_utf16().count() as i32,
            length: input[start..].encode_utf16().count() as i32,
            matches: suggestions,
        });
    }

    fn suggest_core_arguments(
        &self,
        command: &str,
        args: &[&str],
        prefix: &str,
        available: &[CommandInfo],
    ) -> Vec<String> {
        let (mut command, mut args) = (command, args);
        while let ("execute", ["run", next, rest @ ..]) = (command, args) {
            let Some(inner) = available
                .iter()
                .find(|c| c.name == *next && !c.is_extension)
            else {
                return Vec::new();
            };
            command = &inner.name;
            args = rest;
        }
        let mut suggestions = match (command, args) {
            ("difficulty", []) => ["peaceful", "easy", "normal", "hard"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            ("setblock", [_, _, _])
            | ("fill", [_, _, _, _, _, _])
            | ("fill", [_, _, _, _, _, _, _, "replace"]) => (0..composter_data::blocks::BLOCK_COUNT)
                .filter_map(|i| composter_data::blocks::block_name(i as u16))
                .map(str::to_owned)
                .collect(),
            ("setblock", [_, _, _, _]) => ["keep", "replace", "destroy", "strict"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            ("fill", [_, _, _, _, _, _, _]) => {
                ["replace", "keep", "hollow", "outline", "destroy", "strict"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            }
            ("summon", []) => (0..composter_data::entities::COUNT)
                .filter(|&id| composter_data::entities::mob(id).is_some())
                .filter_map(composter_data::entities::name)
                .map(str::to_owned)
                .collect(),
            ("execute", []) => vec!["run".into(), "in".into()],
            ("execute", ["in"]) => self
                .world_dims()
                .iter()
                .map(|d| d.short_name().to_owned())
                .collect(),
            ("execute", ["run"]) => available.iter().map(|c| c.name.clone()).collect(),
            ("list", []) => vec!["uuids".to_owned()],
            ("save-all", []) => vec!["flush".to_owned()],
            ("help", []) => available.iter().map(|c| c.name.clone()).collect(),
            ("gamemode", []) => ["survival", "creative", "adventure", "spectator"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            ("gamerule", _) => gamerule::suggest(args),
            ("time", _) => time::suggest(args),
            ("weather", _) => super::weather::suggest(args),
            ("worldborder", _) => world_border::suggest(args),
            ("spawnpoint", []) => self.suggest_players(false),
            ("experience" | "xp", []) => ["add", "set", "query"].map(str::to_owned).to_vec(),
            ("experience" | "xp", ["add" | "set" | "query"]) => self.suggest_players(false),
            ("experience" | "xp", ["add" | "set", _, _]) | ("experience" | "xp", ["query", _]) => {
                ["points", "levels"].map(str::to_owned).to_vec()
            }
            ("effect", []) => vec!["give".into(), "clear".into()],
            ("effect", ["give" | "clear"]) => self.suggest_players(false),
            ("effect", ["give", _]) | ("effect", ["clear", _]) => alchemy::effects()
                .iter()
                .map(|e| e.name.to_owned())
                .collect(),
            ("recipe", []) => vec!["give".into(), "take".into()],
            ("recipe", ["give" | "take"]) => self.suggest_players(false),
            ("recipe", ["give" | "take", _]) => std::iter::once("*".to_owned())
                .chain(composter_data::recipe_book::names())
                .collect(),
            ("clear", [_]) if prefix.starts_with('#') => composter_data::tags::item_tag_names()
                .filter(|name| {
                    name.starts_with(&prefix[1..])
                        || name
                            .strip_prefix("minecraft:")
                            .is_some_and(|n| n.starts_with(&prefix[1..]))
                })
                .map(|name| format!("#{name}"))
                .collect(),
            ("give" | "clear", [_]) => (1..items::ITEM_COUNT)
                .filter(|&id| max_stack_size(id) > 0)
                .filter_map(items::name)
                .filter(|name| {
                    name.starts_with(prefix)
                        || name
                            .strip_prefix("minecraft:")
                            .is_some_and(|name| name.starts_with(prefix))
                })
                .map(str::to_owned)
                .collect::<Vec<_>>(),
            ("gamemode", [mode]) if parse_game_mode(mode).is_some() => self.suggest_players(false),
            ("clear" | "deop" | "give" | "kill" | "msg" | "op" | "tell" | "w", []) => {
                self.suggest_players(false)
            }
            ("kick", []) | ("teleport" | "tp", [_]) => self.suggest_players(true),
            ("teleport" | "tp", []) => self.suggest_players(false),
            _ => Vec::new(),
        };
        if !matches!(command, "give" | "clear") || args.len() != 1 {
            suggestions.retain(|item| {
                item.to_ascii_lowercase().starts_with(prefix)
                    || item
                        .strip_prefix("minecraft:")
                        .is_some_and(|key| key.starts_with(prefix))
            });
        }
        suggestions
    }

    fn suggest_players(&self, single: bool) -> Vec<String> {
        let mut suggestions = vec!["@s".into(), "@p".into()];
        if !single {
            suggestions.push("@a".into());
        }
        suggestions.extend(
            self.players
                .iter()
                .filter(|player| !player.closing)
                .map(|player| player.profile.name.clone()),
        );
        suggestions
    }

    /// Sends a command reply to the issuer (player chat or server console).
    pub(super) fn reply(&mut self, source: CommandSource, text: impl AsRef<str>) {
        let text = text.as_ref();
        if self.cmd.silent > 0 {
            return;
        }
        if let Some(block) = self.cmd.block.as_mut() {
            // A command block source keeps the output; nothing reaches players or the console.
            block.record(text);
            return;
        }
        let source = self.exec.as_ref().map_or(source, |e| e.reply_to);
        match source {
            CommandSource::Console => self.console_message(text),
            CommandSource::Player(uuid) => {
                if let Some(i) = self.player_index(uuid) {
                    self.players[i].send(ViewUpdate::SystemMessage(text.to_string()));
                }
            }
        }
    }

    /// `CommandSourceStack.sendSuccess`: the feedback goes to the issuer when the
    /// `send_command_feedback` rule allows it (the console always gets it); with `admin` the
    /// other operators and, for a player, the console are told too (`chat.type.admin`,
    /// `log_admin_commands`).
    pub(super) fn reply_success(&mut self, source: CommandSource, text: String, admin: bool) {
        self.cmd.success = true;
        if self.cmd.result == 0 {
            self.cmd.result = 1;
        }
        if self.cmd.silent > 0 {
            return;
        }
        let feedback = self.rule(composter_world::gamerules::Rule::SendCommandFeedback);
        if let Some(block) = self.cmd.block.as_mut() {
            // `CloseableCommandBlockSource`: `acceptsSuccess` is the feedback rule while tracking
            // and `shouldInformAdmins` the `command_block_output` rule.
            let (track, name) = (block.track, block.name.clone());
            if feedback {
                block.record(&text);
            }
            if admin && track && self.rule(composter_world::gamerules::Rule::CommandBlockOutput) {
                let line = format!("[{name}: {text}]");
                if feedback {
                    for p in &mut self.players {
                        if p.op && !p.closing {
                            p.send(ViewUpdate::SystemMessage(line.clone()));
                        }
                    }
                }
                if self.rule(composter_world::gamerules::Rule::LogAdminCommands) {
                    self.console_message(&line);
                }
            }
            return;
        }
        let source = self.exec.as_ref().map_or(source, |e| e.reply_to);
        match source {
            CommandSource::Console => self.console_message(&text),
            CommandSource::Player(_) if feedback => self.reply(source, &text),
            CommandSource::Player(_) => {}
        }
        if !admin {
            return;
        }
        let line = format!("[{}: {text}]", self.source_name(source));
        if feedback && self.source_informs_admins(source) {
            let issuer = match source {
                CommandSource::Player(uuid) => Some(uuid),
                CommandSource::Console => None,
            };
            for p in &mut self.players {
                if p.op && !p.closing && Some(p.profile.uuid) != issuer {
                    p.send(ViewUpdate::SystemMessage(line.clone()));
                }
            }
        }
        if matches!(source, CommandSource::Player(_))
            && self.rule(composter_world::gamerules::Rule::LogAdminCommands)
        {
            self.console_message(&line);
        }
    }

    /// `CommandSource.shouldInformAdmins`: players always do; the console and a remote console
    /// only with `broadcast-console-to-ops` and `broadcast-rcon-to-ops`.
    fn source_informs_admins(&self, source: CommandSource) -> bool {
        match source {
            CommandSource::Player(_) => true,
            CommandSource::Console if self.rcon_capture.is_some() => self.config.broadcast_rcon_to_ops,
            CommandSource::Console => self.config.broadcast_console_to_ops,
        }
    }

    /// The permission level of a command source: the console 4, an operator
    /// `op-permission-level`, anybody else 0; a function runs with `function-permission-level`.
    pub(super) fn source_level(&self, source: CommandSource) -> u8 {
        if let Some(exec) = &self.exec {
            return exec.level;
        }
        match source {
            CommandSource::Console => 4,
            CommandSource::Player(uuid) => {
                self.player_index(uuid).map_or(0, |i| self.permission_level(i))
            }
        }
    }

    /// The permission level of player `i`.
    pub(super) fn permission_level(&self, i: usize) -> u8 {
        if self.players[i].op { self.config.op_permission_level.min(4) } else { 0 }
    }

    fn source_is_op(&self, source: CommandSource) -> bool {
        if let Some(exec) = &self.exec {
            return exec.op;
        }
        match source {
            CommandSource::Console => true,
            CommandSource::Player(uuid) => {
                self.player_index(uuid).is_some_and(|i| self.players[i].op)
            }
        }
    }

    fn source_name(&self, source: CommandSource) -> String {
        match source {
            CommandSource::Console => "Server".to_string(),
            CommandSource::Player(uuid) => self
                .player_index(uuid)
                .map(|i| self.players[i].profile.name.clone())
                .unwrap_or_else(|| "Player".to_string()),
        }
    }

    /// The dimension a command works in: the one `/execute in` chose, else the source's own.
    fn command_dim(&self, source: CommandSource) -> Dimension {
        self.ctx(source).dim
    }

    fn source_position(&self, source: CommandSource) -> Option<Position> {
        if let Some(exec) = &self.exec {
            return Some(exec.pos);
        }
        match source {
            CommandSource::Console => None,
            CommandSource::Player(uuid) => {
                self.player_index(uuid).map(|i| self.players[i].position)
            }
        }
    }

    /// Resolves a player target selector (`@s`, `@a`, `@p`) or ASCII case-insensitive player name
    /// into online, non-closing player UUIDs.
    fn resolve_targets(&self, source: CommandSource, selector: &str) -> Result<Vec<Uuid>, String> {
        match selector {
            "@s" => match source {
                CommandSource::Console => {
                    Err("Selector @s cannot be used from console".to_string())
                }
                CommandSource::Player(uuid) => {
                    if self
                        .player_index(uuid)
                        .is_some_and(|i| !self.players[i].closing)
                    {
                        Ok(vec![uuid])
                    } else {
                        Err("No player was found".to_string())
                    }
                }
            },
            "@a" => {
                let all: Vec<Uuid> = self
                    .players
                    .iter()
                    .filter(|p| !p.closing)
                    .map(|p| p.profile.uuid)
                    .collect();
                if all.is_empty() {
                    Err("No player was found".to_string())
                } else {
                    Ok(all)
                }
            }
            "@p" => match source {
                CommandSource::Console => {
                    Err("Selector @p cannot be used from console".to_string())
                }
                CommandSource::Player(uuid) => {
                    let Some(origin) = self.source_position(CommandSource::Player(uuid)) else {
                        return Err("No player was found".to_string());
                    };
                    let nearest = self
                        .players
                        .iter()
                        .filter(|p| !p.closing)
                        .min_by(|a, b| {
                            let da = dist_sq(origin, a.position);
                            let db = dist_sq(origin, b.position);
                            da.total_cmp(&db)
                        })
                        .map(|p| p.profile.uuid);
                    match nearest {
                        Some(u) => Ok(vec![u]),
                        None => Err("No player was found".to_string()),
                    }
                }
            },
            name => {
                let found = self
                    .players
                    .iter()
                    .find(|p| !p.closing && p.profile.name.eq_ignore_ascii_case(name))
                    .map(|p| p.profile.uuid);
                match found {
                    Some(u) => Ok(vec![u]),
                    None => Err(format!("No player was found: {name}")),
                }
            }
        }
    }

    fn resolve_single_target(&self, source: CommandSource, selector: &str) -> Result<Uuid, String> {
        let targets = self.resolve_targets(source, selector)?;
        if targets.len() == 1 {
            Ok(targets[0])
        } else {
            Err(format!(
                "Only one player is allowed, but '{selector}' matched {} players",
                targets.len()
            ))
        }
    }

    /// Parses and runs a built-in command. Always replies with an answer or error message.
    pub(super) fn run_core_command(&mut self, source: CommandSource, raw_line: &str) {
        self.finish(0, false);
        self.run_core_command_in(source, raw_line);
    }

    /// Moves a player to `position` of dimension `dim`, across dimensions if need be.
    fn teleport_in(&mut self, i: usize, dim: Dimension, position: Position, rotation: Rotation) {
        self.teleport_evented(i, dim, position, rotation, crate::extension::TeleportCause::Command);
    }

    /// A teleport to coordinates, in the dimension `/execute in` chose (else the player's own).
    fn teleport_command(&mut self, i: usize, position: Position, rotation: Rotation) {
        let dim = self
            .exec
            .as_ref()
            .map(|e| e.dim)
            .unwrap_or(self.players[i].dim);
        self.teleport_in(i, dim, position, rotation);
    }

    pub(in crate::game) fn run_core_command_in(&mut self, source: CommandSource, raw_line: &str) {
        let trimmed = raw_line.trim();
        let trimmed = trimmed.strip_prefix('/').unwrap_or(trimmed).trim_start();
        let input = trimmed;
        let Some((cmd_token, rest)) = split_first_token(input) else {
            return;
        };
        let cmd_name = cmd_token.to_ascii_lowercase();
        // Bedrock presentation commands are not part of Java's command tree.
        if matches!(cmd_name.as_str(), "camerashake" | "aimassist" | "camera" | "hud" | "fog" | "playanimation" | "inputpermission") {
            let original = self.exec.as_ref().map_or(source, |exec| exec.reply_to);
            if matches!(original, CommandSource::Player(uuid) if self.player_index(uuid)
                .is_none_or(|i| self.players[i].profile.edition != Edition::Bedrock))
            {
                self.fail(source, "Unknown command");
            } else if !self.source_is_op(source) || self.source_level(source) < 2 {
                self.fail(source, "You do not have permission to use this command");
            } else {
                self.bedrock_presentation_command(source, &cmd_name, rest);
            }
            return;
        }
        let Some(meta) = lookup_core_command(&cmd_name) else {
            self.reply(source, "Unknown command");
            return;
        };
        let needed = composter_data::command_tree::command_tree()
            .command(meta.name)
            .map(|node| composter_data::command_tree::command_tree().nodes[node].level);
        if meta.op_only
            && (!self.source_is_op(source) || needed.is_some_and(|n| self.source_level(source) < n))
        {
            self.reply(source, "You do not have permission to use this command");
            return;
        }
        // A command block has permission level 2 (`LevelBasedPermissionSet.GAMEMASTER`).
        if self.cmd.block.is_some()
            && composter_data::command_tree::command_tree()
                .command(meta.name)
                .is_some_and(|node| composter_data::command_tree::command_tree().nodes[node].level > 2)
        {
            self.fail(source, "Unknown or incomplete command, see below for error");
            return;
        }
        // The vanilla tree is Java's; Bedrock clients type Bedrock syntax (numeric game modes,
        // `keepinventory`), which each command still parses itself.
        let bedrock_source = match self.exec.as_ref().map_or(source, |exec| exec.reply_to) {
            CommandSource::Console => false,
            CommandSource::Player(uuid) => self
                .player_index(uuid)
                .is_some_and(|i| self.players[i].profile.edition == Edition::Bedrock),
        };
        if !bedrock_source && composter_data::command_tree::command_tree().command(meta.name).is_some() {
            let line = if rest.is_empty() { meta.name.to_owned() } else { format!("{} {rest}", meta.name) };
            if let Err(failure) = syntax::check(&line) {
                self.fail(source, &failure.message);
                if failure.message.starts_with("Only one entity is allowed,")
                    || failure.message.starts_with("Only one player is allowed,")
                    || failure.message.starts_with("Only players may be affected by this command,")
                {
                    // EntityArgument resets Brigadier's reader to the start for cardinality errors.
                    self.reply(source, format!("{line}<--[HERE]"));
                } else if matches!(failure.message.as_str(), syntax::INCOMPLETE | syntax::INCORRECT
                    | "Expected whitespace to end one argument, but found trailing data" | "Invalid unit")
                    || failure.message.starts_with("The tick count must not be less than ")
                    || failure.message.starts_with("Float must not be ")
                    || failure.message.starts_with("Invalid boolean:")
                    || (!self.cmd.forked && (failure.message.starts_with("Can't find element ")
                        || failure.message.starts_with("No matches for selector ")
                        || failure.message.starts_with("Unknown criterion ")))
                {
                    self.reply(source, failure.context(&line));
                }
                return;
            }
        }
        match meta.name {
            "stop" => self.cmd_stop(source),
            "save-all" if rest.is_empty() || rest == "flush" => self.cmd_save_all(source),
            "save-all" => self.reply(source, "Usage: /save-all [flush]"),
            "difficulty" => {
                if rest.is_empty() {
                    let difficulty = self.world.difficulty;
                    self.reply_success(source, format!("The difficulty is {difficulty:?}"), false);
                    self.finish(difficulty as i32, true);
                } else if let Some(difficulty) = composter_world::Difficulty::parse(rest) {
                    if self.world.difficulty == difficulty {
                        self.fail(
                            source,
                            format!("The difficulty did not change; it is already set to {difficulty:?}"),
                        );
                        return;
                    }
                    self.set_difficulty(difficulty);
                    self.save_world_data();
                    self.reply_success(source, format!("The difficulty has been set to {difficulty:?}"), true);
                    // DifficultyCommand.setDifficulty returns zero even on success.
                    self.finish(0, true);
                } else {
                    self.fail(source, "Usage: /difficulty [peaceful|easy|normal|hard]");
                }
            }
            "fill" | "setblock" => {
                match self.edit_command_blocks(source, meta.name, rest) {
                    Ok((text, count)) => {
                        self.reply_success(source, text, true);
                        self.finish(count, true);
                    }
                    Err(text) => self.fail(source, text),
                }
            }
            "list" => self.cmd_list(source, rest),
            "say" => self.cmd_say(source, rest),
            "me" => self.cmd_me(source, rest),
            "msg" | "tell" | "w" => self.cmd_msg(source, rest),
            "help" => self.cmd_help(source, rest),
            "seed" => self.cmd_seed(source),
            "gamemode" => self.cmd_gamemode(source, rest),
            "gamerule" => self.cmd_gamerule(source, rest),
            "execute" => self.cmd_execute(source, rest),
            "scoreboard" => self.cmd_scoreboard(source, rest),
            "team" => self.cmd_team(source, rest),
            "teammsg" | "tm" => self.cmd_teammsg(source, rest),
            "trigger" => self.cmd_trigger(source, rest),
            "tellraw" => self.cmd_tellraw(source, rest),
            "title" => self.cmd_title(source, rest),
            "bossbar" => self.cmd_bossbar(source, rest),
            "data" => self.cmd_data(source, rest),
            "locate" => self.cmd_locate(source, rest),
            "place" => self.cmd_place(source, rest),
            "forceload" => self.cmd_forceload(source, rest),
            "fillbiome" => self.cmd_fillbiome(source, rest),
            "enchant" => self.cmd_enchant(source, rest),
            "attribute" => self.cmd_attribute(source, rest),
            "swing" => self.cmd_swing(source, rest),
            "stopwatch" => self.cmd_stopwatch(source, rest),
            "return" => self.cmd_return(source, rest),
            "perf" | "debug" | "jfr" => self.cmd_profiler(source, meta.name, rest),
            "transfer" => self.cmd_transfer(source, rest),
            "tag" => self.cmd_tag(source, rest),
            "defaultgamemode" => self.cmd_defaultgamemode(source, rest),
            "random" => self.cmd_random(source, rest),
            "version" => self.cmd_version(source),
            "save-on" => self.cmd_save_toggle(source, true),
            "save-off" => self.cmd_save_toggle(source, false),
            "setidletimeout" => self.cmd_setidletimeout(source, rest),
            "tick" => self.cmd_tick(source, rest),
            "whitelist" => self.cmd_whitelist(source, rest),
            "ban" => self.cmd_ban(source, rest),
            "ban-ip" => self.cmd_ban_ip(source, rest),
            "pardon" => self.cmd_pardon(source, rest),
            "pardon-ip" => self.cmd_pardon_ip(source, rest),
            "banlist" => self.cmd_banlist(source, rest),
            "playsound" => self.cmd_playsound(source, rest),
            "stopsound" => self.cmd_stopsound(source, rest),
            "damage" => self.cmd_damage(source, rest),
            "item" => self.cmd_item(source, rest),
            "advancement" => self.cmd_advancement(source, rest),
            "loot" => self.cmd_loot(source, rest),
            "particle" => self.cmd_particle(source, rest),
            "ride" => self.cmd_ride(source, rest),
            "spectate" => self.cmd_spectate(source, rest),
            "rotate" => self.cmd_rotate(source, rest),
            "spreadplayers" => self.cmd_spreadplayers(source, rest),
            "clone" => self.cmd_clone(source, rest),
            "function" => self.cmd_function(source, rest),
            "schedule" => self.cmd_schedule(source, rest),
            "reload" => self.cmd_reload(source),
            "datapack" => self.cmd_datapack(source, rest),
            "tp" | "teleport" => self.cmd_tp(source, rest),
            "give" => self.cmd_give(source, rest),
            "clear" => self.cmd_clear(source, rest),
            "time" => self.cmd_time(source, rest),
            "weather" => self.cmd_weather(source, rest),
            "recipe" => self.cmd_recipe(source, rest),
            "experience" | "xp" => self.cmd_experience(source, rest),
            "effect" => self.cmd_effect(source, rest),
            "summon" => self.cmd_summon(source, rest),
            "kill" => self.cmd_kill(source, rest),
            "kick" => self.cmd_kick(source, rest),
            "op" => self.cmd_op(source, rest, true),
            "deop" => self.cmd_op(source, rest, false),
            "setworldspawn" => self.cmd_setworldspawn(source, rest),
            "spawnpoint" => self.cmd_spawnpoint(source, rest),
            "worldborder" => self.cmd_worldborder(source, rest),
            "waypoint" => self.cmd_waypoint(source, rest),
            "dialog" => self.cmd_dialog(source, rest),
            "posteffect" => self.cmd_posteffect(source, rest),
            "fetchprofile" => self.cmd_fetchprofile(source, rest),
            "test" => self.cmd_test(source, rest),
            "compute" => self.cmd_compute(source, rest),
            _ => self.reply(source, "Unknown command"),
        }
    }

    fn cmd_stop(&mut self, source: CommandSource) {
        tracing::info!("stopping the server");
        self.reply_success(source, "Stopping the server".into(), true);
        self.shutdown_requested = true;
        self.finish(1, true);
    }

    fn cmd_save_all(&mut self, source: CommandSource) {
        self.reply_success(source, "Saving the game (this may take a moment!)".into(), false);
        self.save_all_now(true);
        self.reply_success(source, "Saved the game".into(), true);
        self.finish(1, true);
    }

    fn cmd_list(&mut self, source: CommandSource, rest: &str) {
        let uuids = match rest {
            "" => false,
            "uuids" => true,
            _ => {
                self.reply(source, "Usage: /list [uuids]");
                return;
            }
        };
        let names: Vec<String> = self
            .players
            .iter()
            .filter(|p| !p.closing)
            .map(|p| {
                if uuids {
                    format!("{} ({})", p.profile.name, p.profile.uuid)
                } else {
                    p.profile.name.clone()
                }
            })
            .collect();
        let msg = if names.is_empty() {
            format!(
                "There are 0 of a max of {} players online",
                self.config.max_players
            )
        } else {
            format!(
                "There are {} of a max of {} players online: {}",
                names.len(),
                self.config.max_players,
                names.join(", ")
            )
        };
        self.reply(source, msg);
    }

    fn cmd_say(&mut self, source: CommandSource, rest: &str) {
        let msg_body = rest.trim();
        if msg_body.is_empty() {
            self.reply(source, "Usage: /say <message...>");
            return;
        }
        let sender = self.source_name(source);
        let formatted = format!("[{sender}] {msg_body}");
        self.broadcast_chat(
            ViewUpdate::DisguisedChat {
                kind: crate::session::DisguisedKind::Say,
                name: sender,
                message: msg_body.to_owned(),
            },
            formatted.clone(),
        );
        // Console logging of the broadcast is not command feedback to RCON.
        if matches!(source, CommandSource::Console) {
            tracing::info!(target: "console", "{formatted}");
        }
        self.finish(1, true);
    }

    fn cmd_me(&mut self, source: CommandSource, rest: &str) {
        let action = rest.trim();
        if action.is_empty() {
            self.reply(source, "Usage: /me <action...>");
            return;
        }
        let sender = self.source_name(source);
        let formatted = format!("* {sender} {action}");
        self.broadcast_chat(
            ViewUpdate::DisguisedChat {
                kind: crate::session::DisguisedKind::Emote,
                name: sender,
                message: action.to_owned(),
            },
            formatted.clone(),
        );
        // Console logging of the broadcast is not command feedback to RCON.
        if matches!(source, CommandSource::Console) {
            tracing::info!(target: "console", "{formatted}");
        }
        self.finish(1, true);
    }

    fn cmd_msg(&mut self, source: CommandSource, rest: &str) {
        let Some((target_tok, msg_rest)) = split_first_token(rest) else {
            self.reply(source, "Usage: /msg <player> <message...>");
            return;
        };
        let body = msg_rest.trim();
        if body.is_empty() {
            self.reply(source, "Usage: /msg <player> <message...>");
            return;
        }
        let targets = match self.resolve_targets(source, target_tok) {
            Ok(t) => t,
            Err(err) => {
                self.reply(source, err);
                return;
            }
        };
        let sender_name = self.source_name(source);
        for uuid in targets {
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            let target_name = self.players[i].profile.name.clone();
            self.players[i].send(ViewUpdate::SystemMessage(format!(
                "{sender_name} whispers to you: {body}"
            )));
            self.reply(source, format!("You whisper to {target_name}: {body}"));
        }
    }

    fn cmd_seed(&mut self, source: CommandSource) {
        let seed = self.world.seed;
        self.reply(source, format!("Seed: [{seed}]"));
        self.finish(seed as i32, true);
    }

    pub(super) fn request_game_mode(&mut self, i: usize, mode: GameMode) {
        let uuid = self.players[i].profile.uuid;
        if self.is_op_uuid(uuid)
            && self.gamemode_targets(CommandSource::Player(uuid), mode, vec![uuid])
        {
            return;
        }
        // A Bedrock settings dropdown has already changed locally. On denial
        // or plugin veto, reconcile just the requester with the actual mode.
        if let Some(index) = self.player_index(uuid) {
            let p = &mut self.players[index];
            if !p.closing && p.profile.edition == crate::session::Edition::Bedrock {
                p.send(ViewUpdate::GameMode(p.game_mode, p.flying));
            }
        }
    }

    fn cmd_gamemode(&mut self, source: CommandSource, rest: &str) {
        let args: Vec<&str> = rest.split_whitespace().collect();
        if args.is_empty() || args.len() > 2 {
            self.reply(
                source,
                "Usage: /gamemode <survival|creative|adventure|spectator> [player]",
            );
            return;
        }
        let Some(mode) = parse_game_mode(args[0]) else {
            self.reply(source, format!("Invalid game mode: {}", args[0]));
            return;
        };
        let targets = if args.len() == 2 {
            match self.resolve_targets(source, args[1]) {
                Ok(t) => t,
                Err(err) => {
                    self.reply(source, err);
                    return;
                }
            }
        } else {
            match source {
                CommandSource::Player(uuid) => vec![uuid],
                CommandSource::Console => {
                    self.fail(source, "A player is required to run this command here");
                    return;
                }
            }
        };

        self.gamemode_targets(source, mode, targets);
    }

    /// The caller must look the player up again after extension callbacks.
    fn approved_game_mode(&mut self, player: Uuid, mode: GameMode) -> Option<GameMode> {
        let mut event = Event::PlayerGameMode {
            player,
            game_mode: mode,
            cancelled: false,
        };
        self.fire(&mut event);
        match event {
            Event::PlayerGameMode {
                game_mode,
                cancelled: false,
                ..
            } => Some(game_mode),
            _ => None,
        }
    }

    fn gamemode_targets(&mut self, source: CommandSource, mode: GameMode, targets: Vec<Uuid>) -> bool {
        let mut changed_names = Vec::new();
        let mut any_cancelled = false;
        for uuid in targets {
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            if self.players[i].closing {
                continue;
            }
            let Some(final_mode) = self.approved_game_mode(uuid, mode) else {
                any_cancelled = true;
                continue;
            };
            // Re-validate target after extension event.
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            if self.players[i].closing {
                continue;
            }
            let name = self.players[i].profile.name.clone();
            self.apply_game_mode(i, final_mode);
            let label = game_mode_label(final_mode);
            if source != CommandSource::Player(uuid) {
                self.players[i].send(ViewUpdate::SystemMessage(format!(
                    "Your game mode has been updated to {label}"
                )));
            }
            changed_names.push((uuid, name, label));
        }

        if changed_names.is_empty() {
            if any_cancelled {
                self.reply(source, "Game mode change was cancelled");
            } else {
                self.reply(source, "No player was found");
            }
        } else if changed_names.len() == 1 {
            let (uuid, ref name, label) = changed_names[0];
            if source == CommandSource::Player(uuid) {
                self.reply(source, format!("Set own game mode to {label}"));
            } else {
                self.reply(source, format!("Set {name}'s game mode to {label}"));
            }
        } else {
            let label = changed_names[0].2;
            self.reply(
                source,
                format!("Set {} players' game mode to {label}", changed_names.len()),
            );
        }
        !changed_names.is_empty()
    }

    fn cmd_tp(&mut self, source: CommandSource, rest: &str) {
        let args: Vec<&str> = rest.split_whitespace().collect();
        match args.as_slice() {
            // tp <target>
            [dest_sel] => {
                let CommandSource::Player(self_uuid) = source else {
                    self.fail(source, "An entity is required to run this command here");
                    return;
                };
                let dest_uuid = match self.resolve_single_target(source, dest_sel) {
                    Ok(u) => u,
                    Err(err) => {
                        self.reply(source, err);
                        return;
                    }
                };
                let (Some(src_i), Some(dst_i)) =
                    (self.player_index(self_uuid), self.player_index(dest_uuid))
                else {
                    self.reply(source, "No player was found");
                    return;
                };
                let (pos, rot, dest_name) = (
                    self.players[dst_i].position,
                    self.players[dst_i].rotation,
                    self.players[dst_i].profile.name.clone(),
                );
                let src_name = self.players[src_i].profile.name.clone();
                let dest_dim = self.players[dst_i].dim;
                self.teleport_in(src_i, dest_dim, clamp_position(pos), rot);
                self.reply_success(source, format!("Teleported {src_name} to {dest_name}"), true);
            }
            // tp <who> <target>
            [who_sel, dest_sel] => {
                let targets = match self.resolve_targets(source, who_sel) {
                    Ok(t) => t,
                    Err(err) => {
                        self.reply(source, err);
                        return;
                    }
                };
                let dest_uuid = match self.resolve_single_target(source, dest_sel) {
                    Ok(u) => u,
                    Err(err) => {
                        self.reply(source, err);
                        return;
                    }
                };
                let Some(dst_i) = self.player_index(dest_uuid) else {
                    self.reply(source, "No player was found");
                    return;
                };
                let (pos, rot, dest_name) = (
                    self.players[dst_i].position,
                    self.players[dst_i].rotation,
                    self.players[dst_i].profile.name.clone(),
                );
                let dest_dim = self.players[dst_i].dim;
                let mut moved = Vec::new();
                for uuid in targets {
                    if let Some(i) = self.player_index(uuid)
                        && !self.players[i].closing
                    {
                        moved.push(self.players[i].profile.name.clone());
                        self.teleport_in(i, dest_dim, clamp_position(pos), rot);
                    }
                }
                let text = match moved.as_slice() {
                    [] => return self.fail(source, "No player was found"),
                    [name] => format!("Teleported {name} to {dest_name}"),
                    _ => format!("Teleported {} entities to {dest_name}", moved.len()),
                };
                self.reply_success(source, text, true);
                self.finish(moved.len() as i32, true);
            }
            // tp <x> <y> <z>
            [xs, ys, zs] => {
                let CommandSource::Player(self_uuid) = source else {
                    self.fail(source, "An entity is required to run this command here");
                    return;
                };
                let origin = self.source_position(source);
                let pos = match parse_position(xs, ys, zs, origin) {
                    Ok(p) => clamp_position(p),
                    Err(err) => {
                        self.reply(source, err);
                        return;
                    }
                };
                let Some(i) = self.player_index(self_uuid) else {
                    return;
                };
                let rot = self.players[i].rotation;
                let name = self.players[i].profile.name.clone();
                self.teleport_command(i, pos, rot);
                self.reply_success(
                    source,
                    format!("Teleported {name} to {:.6}, {:.6}, {:.6}", pos.x, pos.y, pos.z),
                    true,
                );
            }
            // tp <who> <x> <y> <z>
            [who_sel, xs, ys, zs, tail @ ..] => {
                let targets = match self.resolve_targets(source, who_sel) {
                    Ok(t) => t,
                    Err(err) => {
                        self.reply(source, err);
                        return;
                    }
                };
                let origin = self.source_position(source);
                let pos = match parse_position(xs, ys, zs, origin) {
                    Ok(p) => clamp_position(p),
                    Err(err) => {
                        self.reply(source, err);
                        return;
                    }
                };
                let source_rot = match source {
                    CommandSource::Player(id) => {
                        self.player_index(id).map(|i| self.players[i].rotation)
                    }
                    CommandSource::Console => None,
                }
                .unwrap_or_default();
                let mut facing = None;
                let rotation = match tail {
                    [] => None,
                    [yaw, pitch] => match command_rotation(yaw, pitch, source_rot) {
                        Ok(rotation) => Some(rotation),
                        Err(err) => {
                            self.reply(source, err);
                            return;
                        }
                    },
                    ["facing", x, y, z] => match parse_position(x, y, z, origin) {
                        Ok(point) => {
                            facing = Some(point);
                            None
                        }
                        Err(err) => {
                            self.reply(source, err);
                            return;
                        }
                    },
                    _ => {
                        self.reply(
                            source,
                            "Usage: /tp <who> <x> <y> <z> [yaw pitch | facing x y z]",
                        );
                        return;
                    }
                };
                let mut moved = Vec::new();
                for uuid in targets {
                    if let Some(i) = self.player_index(uuid)
                        && !self.players[i].closing
                    {
                        let rot = facing
                            .map(|target| {
                                let dx = target.x - pos.x;
                                let dz = target.z - pos.z;
                                let dy = target.y
                                    - pos.y
                                    - if self.players[i].sneaking { 1.27 } else { 1.62 };
                                Rotation {
                                    yaw: (-dx.atan2(dz)).to_degrees() as f32,
                                    pitch: (-dy.atan2(dx.hypot(dz))).to_degrees() as f32,
                                }
                            })
                            .or(rotation)
                            .unwrap_or(self.players[i].rotation);
                        moved.push(self.players[i].profile.name.clone());
                        self.teleport_command(i, pos, rot);
                        // `ServerPlayer.lookAt` also tells the client what it faces.
                        if let Some(target) = facing {
                            self.players[i].send(ViewUpdate::LookAt { x: target.x, y: target.y, z: target.z });
                        }
                    }
                }
                let label = match moved.as_slice() {
                    [] => return self.fail(source, "No player was found"),
                    [name] => name.clone(),
                    _ => format!("{} entities", moved.len()),
                };
                self.reply_success(
                    source,
                    format!("Teleported {label} to {:.6}, {:.6}, {:.6}", pos.x, pos.y, pos.z),
                    true,
                );
                self.finish(moved.len() as i32, true);
            }
            _ => {
                self.reply(
                    source,
                    "Usage: /tp <target> | <x> <y> <z> | <who> <target> | <who> <x> <y> <z>",
                );
            }
        }
    }

    fn cmd_give(&mut self, source: CommandSource, rest: &str) {
        let args = match item::fields(rest, char::is_whitespace) {
            Ok(args) => args,
            Err(err) => {
                self.reply(source, err);
                return;
            }
        };
        if args.len() < 2 || args.len() > 3 {
            self.reply(source, "Usage: /give <player> <item> [count]");
            return;
        }
        let targets = match self.resolve_targets(source, args[0]) {
            Ok(t) => t,
            Err(err) => {
                self.reply(source, err);
                return;
            }
        };
        let base = match item::parse(args[1]) {
            Ok(stack) => stack,
            Err(err) => {
                self.reply(source, err);
                return;
            }
        };
        let label = item_cmd::item_label(&base);
        let max_stack = max_stack_size(base.item);
        let max_count = u32::from(max_stack) * MAX_GIVE_STACKS;
        let count: u32 = if args.len() == 3 {
            match args[2].parse::<i64>() {
                Ok(n) if n >= 1 && n <= i64::from(max_count) => n as u32,
                Ok(n) if n <= 0 => {
                    self.reply(source, "Count must be at least 1");
                    return;
                }
                Ok(_) => {
                    self.reply(
                        source,
                        format!("Can't give more than {max_count} of {}", item_cmd::item_label(&base)),
                    );
                    return;
                }
                Err(_) => {
                    self.reply(source, format!("Invalid count: {}", args[2]));
                    return;
                }
            }
        } else {
            1
        };

        let mut given_names = Vec::new();
        for uuid in targets {
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            if self.players[i].closing {
                continue;
            }
            let mut remaining = count;
            let mut total_given = 0u32;
            while remaining > 0 {
                let batch = remaining.min(u32::from(max_stack)) as u8;
                remaining -= u32::from(batch);
                let stack = ItemStack {
                    count: batch,
                    ..base.clone()
                };
                let overflow = super::inventory::add_to_main(&mut self.players[i], stack);
                total_given += u32::from(batch - overflow);
                if overflow > 0 {
                    let pos = self.players[i].position;
                    let drop_stack = ItemStack {
                        count: overflow,
                        ..base.clone()
                    };
                    if self
                        .spawn_item_raw(pos, drop_stack, Velocity::default(), 0)
                        .is_some()
                    {
                        total_given += u32::from(overflow);
                    }
                }
            }
            self.flush_slots(i);
            given_names.push((self.players[i].profile.name.clone(), total_given));
        }

        if given_names.len() == 1 {
            let (ref name, amount) = given_names[0];
            self.reply(source, format!("Gave {amount} {label} to {name}"));
        } else {
            self.reply(
                source,
                format!(
                    "Gave {count} {label} to {} players",
                    given_names.len()
                ),
            );
        }
    }

    fn cmd_clear(&mut self, source: CommandSource, rest: &str) {
        let args: Vec<&str> = rest.split_whitespace().collect();
        if args.len() > 3 {
            self.reply(source, "Usage: /clear [player] [item] [maxCount]");
            return;
        }
        let item = match args.get(1) {
            None | Some(&"*") => ClearFilter::All,
            Some(tag) if tag.starts_with('#') => {
                let Some(members) = composter_data::tags::item_tag(tag) else {
                    self.reply(source, format!("Unknown item tag: {tag}"));
                    return;
                };
                ClearFilter::Tag(members)
            }
            Some(name) => {
                let id = if name.contains(':') {
                    items::id(name)
                } else {
                    items::id(&format!("minecraft:{name}"))
                };
                let Some(id) = id else {
                    self.reply(source, format!("Unknown item: {name}"));
                    return;
                };
                ClearFilter::Item(id)
            }
        };
        let limit = match args.get(2) {
            Some(value) => match value.parse::<i32>() {
                Ok(n) if n >= 0 => Some(n as u32),
                _ => {
                    self.reply(source, "Max count must be a non-negative integer");
                    return;
                }
            },
            None => None,
        };
        let targets = if !args.is_empty() {
            match self.resolve_targets(source, args[0]) {
                Ok(t) => t,
                Err(err) => {
                    self.reply(source, err);
                    return;
                }
            }
        } else {
            match source {
                CommandSource::Player(uuid) => vec![uuid],
                CommandSource::Console => {
                    self.fail(source, "A player is required to run this command here");
                    return;
                }
            }
        };

        let mut total_removed = 0u32;
        let mut names = Vec::new();
        for uuid in targets {
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            if self.players[i].closing {
                continue;
            }
            let removed = self.clear_player_inventory(i, item, limit);
            self.flush_slots(i);
            total_removed += removed;
            names.push(self.players[i].profile.name.clone());
        }

        if limit == Some(0) && total_removed > 0 {
            let target = if names.len() == 1 {
                format!("player {}", names[0])
            } else {
                format!("{} players", names.len())
            };
            self.reply(source, format!("Found {total_removed} matching item(s) on {target}"));
            return;
        }
        if names.len() == 1 {
            if total_removed == 0 {
                self.reply(
                    source,
                    format!("No items were found on player {}", names[0]),
                );
            } else {
                self.reply(
                    source,
                    format!("Removed {total_removed} item(s) from player {}", names[0]),
                );
            }
        } else if total_removed == 0 {
            self.reply(
                source,
                format!("No items were found on {} players", names.len()),
            );
        } else {
            self.reply(
                source,
                format!("Removed {total_removed} item(s) from {} players", names.len()),
            );
        }
    }

    fn clear_player_inventory(&mut self, i: usize, item: ClearFilter, limit: Option<u32>) -> u32 {
        let p = &mut self.players[i];
        let mut matched = 0;
        // Vanilla counts or removes from inventory, crafting cells, then the carried stack.
        let slots = (0..INVENTORY_SLOTS)
            .map(Slot::Inventory)
            .chain((0..p.grid_slots()).map(Slot::Craft))
            .chain(std::iter::once(Slot::Cursor));
        for slot in slots {
            let Some(Some(mut stack)) = p.slot_content(slot) else {
                continue;
            };
            if !item.matches(stack.item) {
                continue;
            }
            if limit == Some(0) {
                matched += u32::from(stack.count);
                continue;
            }
            let count = (limit.unwrap_or(u32::MAX) - matched).min(u32::from(stack.count));
            matched += count;
            stack.count -= count as u8;
            p.put_slot(slot, (stack.count > 0).then_some(stack));
            if limit == Some(matched) {
                break;
            }
        }
        matched
    }

    fn cmd_summon(&mut self, source: CommandSource, rest: &str) {
        // `summon <entity> [<pos> [<nbt>]]`: the NBT keeps its spaces.
        let mut words: Vec<&str> = Vec::new();
        let mut tail = rest;
        loop {
            let (word, next) = nbt::split_arg(tail);
            if word.is_empty() {
                break;
            }
            words.push(word);
            tail = next;
        }
        let (name, coords, entity_nbt) = match words.split_first() {
            Some((name, coords)) if coords.is_empty() || coords.len() == 3 => (*name, coords, None),
            Some((name, coords)) if coords.len() == 4 => (*name, &coords[..3], Some(coords[3])),
            _ => {
                self.fail(source, "Unknown or incomplete command, see below for error");
                return;
            }
        };
        let summon_nbt = match entity_nbt.map(nbt::parse_snbt).transpose() {
            Ok(Some(composter_nbt::Tag::Compound(compound))) => Some(compound),
            Ok(Some(other)) => {
                self.fail(source, format!("Expected object, got: {}", nbt::snbt(&other)));
                return;
            }
            Ok(None) => None,
            Err(error) => {
                self.fail(source, error);
                return;
            }
        };
        let full = if name.contains(':') {
            name.to_owned()
        } else {
            format!("minecraft:{name}")
        };
        let is_stand = full == "minecraft:armor_stand";
        let special_kind = crate::session::SpecialKind::from_name(&full);
        if !is_stand && special_kind.is_none()
            && let Some(compound) = &summon_nbt
            && let Some(key) = compound
                .0
                .keys()
                .find(|k| !matches!(k.as_str(), "Pos" | "Rotation" | "Health" | "Tags" | "CustomName" | "CustomNameVisible" | "id" | "Offers" | "VillagerData" | "NoAI" | "Motion")
                    && !data::display_key(&full, k, compound.get(k))
                    && !(k.as_str() == "Tame" && super::mobs::mount_screen::has_mount_screen(&full))
                    && !(k.as_str() == "variant" && compound.get_str("variant")
                        .and_then(|key| super::mobs::pets::pet_variant(&full, key)).is_some()))
        {
            self.fail(
                source,
                format!("The entity tag '{key}' cannot be set on this server"),
            );
            return;
        }
        let vehicle = summon_nbt.is_none() && super::vehicles::parse(&full).is_some();
        let kind = composter_data::entities::id(&full).filter(|&k| composter_data::entities::mob(k).is_some());
        if kind.is_none() && special_kind.is_none() && !vehicle && !is_stand {
            self.reply(
                source,
                format!("Unknown or unsupported summonable entity: {full}"),
            );
            return;
        }
        if is_stand && self.ctx(source).dim != self.dim {
            self.fail(source, "Unable to summon entity outside the current dimension");
            return;
        }
        let origin = self.source_position(source).unwrap_or(self.world.spawn);
        let pos = match coords {
            [] => origin,
            [x, y, z] => match parse_position(x, y, z, Some(origin)) {
                Ok(p) => p,
                Err(err) => {
                    self.reply(source, err);
                    return;
                }
            },
            _ => unreachable!(),
        };
        if pos.x.abs() > MAX_HORIZONTAL
            || pos.z.abs() > MAX_HORIZONTAL
            || !(self.chunks.y_range.0..self.chunks.y_range.1).contains(&(pos.y.floor() as i32))
            || !self.chunks.ensure(pos.chunk())
        {
            self.fail(source, "Invalid position for summon");
            return;
        }
        if is_stand {
            match self.summon_stand(pos, summon_nbt.as_ref()) {
                Ok(id) => {
                    let label = self.ent_label(selector::Ent::Stand(id));
                    self.reply_success(source, format!("Summoned new {label}"), true);
                    self.finish(1, true);
                }
                Err(message) => self.fail(source, message),
            }
            return;
        }
        if vehicle {
            // A boat or minecart stands upright, facing south.
            let Some(id) = self.spawn_vehicle(&full, pos, 0.0) else {
                self.fail(source, "Unable to summon entity");
                return;
            };
            let _ = id;
            let label = full.trim_start_matches("minecraft:").replace('_', " ");
            self.reply_success(source, format!("Summoned new {label}"), true);
            self.finish(1, true);
            return;
        }
        let spawned = match (special_kind, kind) {
            (Some(special), _) => self
                .spawn_special(
                    special,
                    pos,
                    composter_world::Rotation::default(),
                    composter_nbt::Compound::new(),
                )
                .map(selector::Ent::Special),
            (None, Some(kind)) => self.spawn_mob(kind, pos).map(selector::Ent::Mob),
            (None, None) => None,
        };
        let Some(entity) = spawned else {
            self.fail(source, "Unable to summon entity");
            return;
        };
        if let Some(compound) = summon_nbt
            && let Some(old) = self.entity_nbt(entity)
        {
            let mut merged = old.clone();
            nbt::merge(&mut merged, &compound);
            if let Err(error) = self.write_data(&data::DataTarget::Entity(entity), &old, merged) {
                match entity {
                    selector::Ent::Special(id) => {
                        self.discard_special(id);
                    }
                    selector::Ent::Mob(id) => {
                        self.kill_mob(id, false);
                    }
                    _ => {}
                }
                self.fail(source, error);
                return;
            }
        }
        let label = self.ent_label(entity);
        self.reply_success(source, format!("Summoned new {label}"), true);
        self.finish(1, true);
    }

    // Use the same native stand and save path as item placement, not a dummy Mob.
    // Validate the full supported payload before allocating a UUID or changing the world.
    fn summon_stand(
        &mut self,
        pos: Position,
        data: Option<&composter_nbt::Compound>,
    ) -> Result<i32, String> {
        use super::{armor_stand::Stand, hanging::Decor};
        if !pos.x.is_finite() || !pos.y.is_finite() || !pos.z.is_finite()
            || pos.x.abs() > MAX_HORIZONTAL || pos.z.abs() > MAX_HORIZONTAL
            || !(self.chunks.y_range.0..self.chunks.y_range.1).contains(&(pos.y.floor() as i32))
        {
            return Err("Invalid position for summon".into());
        }
        use composter_nbt::Tag;
        let mut stand = Stand::new(pos, 0.0);
        let mut tags = std::collections::BTreeSet::new();
        if let Some(nbt) = data {
            for (key, value) in &nbt.0 {
                match (key.as_str(), value) {
                    ("id", _) => {} // /summon overrides the embedded id.
                    ("Small", Tag::Byte(v)) => stand.small = *v != 0,
                    ("ShowArms", Tag::Byte(v)) => stand.show_arms = *v != 0,
                    ("Marker", Tag::Byte(v)) => stand.marker = *v != 0,
                    ("NoBasePlate", Tag::Byte(v)) => stand.no_base_plate = *v != 0,
                    ("Invisible", Tag::Byte(v)) => stand.invisible = *v != 0,
                    ("DisabledSlots", Tag::Int(v)) => stand.disabled_slots = *v,
                    ("Tags", Tag::List(entries)) if entries.len() <= 1024 => {
                        for entry in entries {
                            let tag = entry.as_str().ok_or("Expected a string in Tags")?;
                            tags.insert(tag.to_owned());
                        }
                    }
                    _ => return Err(format!("The entity tag '{key}' cannot be set on this server")),
                }
            }
        }
        let cell = composter_world::BlockPos::new(
            pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32,
        );
        let mut h = self.new_hanging(cell, composter_world::Face::South, Decor::ArmorStand(Box::new(stand)));
        let id = self.alloc_entity_id();
        if !tags.is_empty() {
            h.common.extra.insert("Tags", Tag::List(tags.iter().cloned().map(Tag::String).collect()));
            self.cmd.tags.insert(h.uuid, tags);
        }
        self.hangings.insert(id, h);
        Ok(id)
    }

    fn discard_command_stand(&mut self, id: i32) -> bool {
        if !self.hangings.get(&id).is_some_and(|h| h.stand().is_some()) {
            return false;
        }
        self.remove_stand(id);
        true
    }

    fn cmd_kill(&mut self, source: CommandSource, rest: &str) {
        if matches!(rest, "@e[type=armor_stand]" | "@e[type=minecraft:armor_stand]") {
            return self.kill_selected(source, rest);
        }
        if rest.starts_with('@')
            && rest != "@e"
            && !(rest.starts_with("@e[type=") && rest.ends_with(']') && !rest.contains(','))
        {
            return self.kill_selected(source, rest);
        }
        if rest == "@e" || rest.starts_with("@e[type=") && rest.ends_with(']') {
            let requested = rest
                .strip_prefix("@e[type=")
                .and_then(|s| s.strip_suffix(']'))
                .map(|name| {
                    if name.contains(':') {
                        name.to_owned()
                    } else {
                        format!("minecraft:{name}")
                    }
                });
            if let Some(name) = requested.as_deref()
                && composter_data::entities::id(name).is_none()
            {
                self.reply(source, format!("Unknown entity type: {name}"));
                return;
            }
            let matches = |name: &str| requested.as_deref().is_none_or(|target| target == name);
            let mobs: Vec<_> = self
                .mobs
                .iter()
                .filter(|(_, m)| composter_data::entities::name(m.appearance().kind).is_some_and(matches))
                .map(|(&id, _)| id)
                .collect();
            let mut killed = 0;
            // Select the entities first so drops created by deaths survive this command.
            if matches("minecraft:item") {
                killed += self.items.len();
                self.items.clear();
            }
            if matches("minecraft:experience_orb") {
                killed += self.orbs.len();
                self.orbs.clear();
            }
            let before = self.projectiles.len();
            self.projectiles
                .retain(|_, p| !matches(p.kind.entity_name()));
            killed += before - self.projectiles.len();
            for id in mobs {
                killed += usize::from(self.kill_mob(id, false));
            }
            let specials: Vec<i32> = self
                .specials
                .iter()
                .filter(|(_, s)| matches(s.kind.name()))
                .map(|(&id, _)| id)
                .collect();
            for id in specials {
                killed += usize::from(self.discard_special(id));
            }
            if matches("minecraft:armor_stand") {
                let ids: Vec<_> = self.hangings.iter()
                    .filter_map(|(&id, h)| h.stand().map(|_| id))
                    .collect();
                for id in ids {
                    killed += usize::from(self.discard_command_stand(id));
                }
            }
            if matches("minecraft:player") {
                let targets: Vec<_> = self
                    .players
                    .iter()
                    .filter(|p| !p.closing && !p.dead)
                    .map(|p| p.profile.uuid)
                    .collect();
                for uuid in targets {
                    if let Some(i) = self.player_index(uuid) {
                        killed += usize::from(self.kill_player(i));
                    }
                }
            }
            if killed == 0 {
                self.reply(source, "No entity was found");
            } else {
                self.reply(
                    source,
                    format!(
                        "Killed {killed} {}",
                        requested.as_deref().unwrap_or("entities")
                    ),
                );
            }
            return;
        }
        let args: Vec<&str> = rest.split_whitespace().collect();
        if args.len() > 1 {
            self.reply(source, "Usage: /kill [player]");
            return;
        }
        let targets = if args.len() == 1 {
            match self.resolve_targets(source, args[0]) {
                Ok(t) => t,
                Err(err) => {
                    self.reply(source, err);
                    return;
                }
            }
        } else {
            match source {
                CommandSource::Player(uuid) => vec![uuid],
                CommandSource::Console => {
                    self.fail(source, "An entity is required to run this command here");
                    return;
                }
            }
        };

        let mut killed = Vec::new();
        for uuid in targets {
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            if self.players[i].closing {
                continue;
            }
            let name = self.players[i].profile.name.clone();
            if self.kill_player(i) {
                killed.push(name);
            }
        }
        if killed.is_empty() {
            self.reply(source, "No player was killed");
        } else if killed.len() == 1 {
            self.reply(source, format!("Killed {}", killed[0]));
        } else {
            self.reply(source, format!("Killed {} players", killed.len()));
        }
    }

    fn cmd_kick(&mut self, source: CommandSource, rest: &str) {
        let Some((target_tok, reason_rest)) = split_first_token(rest) else {
            self.reply(source, "Usage: /kick <player> [reason...]");
            return;
        };
        let targets = match self.select(source, target_tok, true) {
            Ok(t) => t,
            Err(err) => return self.fail(source, err),
        };
        let reason = match reason_rest.trim() {
            "" => "Kicked by an operator.",
            reason => reason,
        };
        let mut count = 0;
        for entity in targets {
            if let selector::Ent::Player(uuid) = entity
                && let Some(i) = self.player_index(uuid)
                && !self.players[i].closing
            {
                let name = self.players[i].profile.name.clone();
                if self.kick_evented(i, reason) {
                    self.reply_success(source, format!("Kicked {name}: {reason}"), true);
                    count += 1;
                }
            }
        }
        self.finish(count, count > 0);
    }

    fn cmd_op(&mut self, source: CommandSource, rest: &str, grant: bool) {
        let args: Vec<&str> = rest.split_whitespace().collect();
        if args.len() != 1 {
            let usage = if grant {
                "Usage: /op <player>"
            } else {
                "Usage: /deop <player>"
            };
            self.reply(source, usage);
            return;
        }
        let targets = match self.resolve_targets(source, args[0]) {
            Ok(t) => t,
            Err(err) => {
                self.reply(source, err);
                return;
            }
        };
        let mut changed = Vec::new();
        for uuid in targets {
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            let name = self.players[i].profile.name.clone();
            let already = self.is_op_uuid(uuid);
            if already == grant {
                continue;
            }
            self.change_op(uuid, &name, grant);
            changed.push(name);
        }
        if changed.is_empty() {
            let error = if grant {
                "Nothing changed. The player is already an operator"
            } else {
                "Nothing changed. The player is not an operator"
            };
            return self.fail(source, error);
        }
        for name in &changed {
            let text = if grant {
                format!("Made {name} a server operator")
            } else {
                format!("Made {name} no longer a server operator")
            };
            self.reply_success(source, text, true);
        }
        self.finish(changed.len() as i32, true);
    }

    fn cmd_setworldspawn(&mut self, source: CommandSource, rest: &str) {
        let args: Vec<&str> = rest.split_whitespace().collect();
        let (args, rotation) = match args.as_slice() {
            [coords @ .., yaw, pitch] if coords.len() == 3 => {
                let base = match source {
                    CommandSource::Player(uuid) => {
                        self.player_index(uuid).map(|i| self.players[i].rotation)
                    }
                    CommandSource::Console => None,
                }
                .unwrap_or_default();
                match command_rotation(yaw, pitch, base) {
                    Ok(rot) => (coords, rot),
                    Err(error) => {
                        self.reply(source, error);
                        return;
                    }
                }
            }
            args => (args, Rotation::default()),
        };
        let (bx, by, bz) = match args {
            [] => {
                let pos = self.ctx(source).pos;
                (
                    pos.x.floor() as i32,
                    pos.y.floor() as i32,
                    pos.z.floor() as i32,
                )
            }
            [xs, ys, zs] => {
                let base = self
                    .source_position(source)
                    .map(|p| (p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32));
                let hx = MAX_HORIZONTAL as i32;
                let hy = MAX_VERTICAL as i32;
                let x = match parse_block_coord(xs, base.map(|b| b.0), hx) {
                    Ok(v) => v,
                    Err(e) => {
                        self.reply(source, e);
                        return;
                    }
                };
                let y = match parse_block_coord(ys, base.map(|b| b.1), hy) {
                    Ok(v) => v,
                    Err(e) => {
                        self.reply(source, e);
                        return;
                    }
                };
                let z = match parse_block_coord(zs, base.map(|b| b.2), hx) {
                    Ok(v) => v,
                    Err(e) => {
                        self.reply(source, e);
                        return;
                    }
                };
                (x, y, z)
            }
            _ => {
                self.reply(source, "Usage: /setworldspawn [x y z]");
                return;
            }
        };
        self.set_world_spawn_in(
            self.command_dim(source),
            Position {
                x: f64::from(bx) + 0.5,
                y: f64::from(by),
                z: f64::from(bz) + 0.5,
            },
            rotation,
        );
        self.save_world_data();
        self.reply_success(
            source,
            format!(
                "Set the world spawn point to {bx}, {by}, {bz} [{:?}, {:?}] in {}",
                rotation.yaw, rotation.pitch, self.command_dim(source).key(),
            ),
            true,
        );
    }
}

fn command_rotation(yaw: &str, pitch: &str, base: Rotation) -> Result<Rotation, String> {
    let angle = |word: &str, origin: f32| -> Result<f32, String> {
        let value = parse_coord(word, Some(f64::from(origin)))? as f32;
        if !value.is_finite() {
            return Err("Invalid rotation".into());
        }
        Ok((value + 180.0).rem_euclid(360.0) - 180.0)
    };
    Ok(Rotation {
        yaw: angle(yaw, base.yaw)?,
        pitch: angle(pitch, base.pitch)?.clamp(-90.0, 90.0),
    })
}

fn parse_position(
    xs: &str,
    ys: &str,
    zs: &str,
    origin: Option<Position>,
) -> Result<Position, String> {
    // Brigadier centers absolute integer X/Z inputs. Decimal and relative positions stay exact.
    let horizontal = |token: &str, base| {
        parse_coord(token, base).map(|n| {
            if !token.starts_with('~') && !token.contains('.') {
                n + 0.5
            } else {
                n
            }
        })
    };
    let x = horizontal(xs, origin.map(|p| p.x))?;
    let y = parse_coord(ys, origin.map(|p| p.y))?;
    let z = horizontal(zs, origin.map(|p| p.z))?;
    Ok(Position { x, y, z })
}

fn dist_sq(a: Position, b: Position) -> f64 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

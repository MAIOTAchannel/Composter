//! /help uses the same argument nodes and permissions as the command parser.
//! The generator sorts JSON keys; EntityOracle records only groups where
//! the dedicated dispatcher actually registered siblings in another order.

use composter_data::command_tree::{CommandTree, Node, command_tree};
use std::{collections::HashMap, sync::OnceLock};

use super::{CommandSource, Game, syntax};

fn children(parent: usize) -> &'static [usize] {
    static ORDER: OnceLock<HashMap<usize, Vec<usize>>> = OnceLock::new();
    let tree = command_tree();
    let order = ORDER.get_or_init(|| {
        let child = |id: usize, name: &str| {
            tree.nodes[id]
                .children
                .iter()
                .copied()
                .find(|&i| tree.nodes[i].name == name)
                .expect("help-order.tsv must be regenerated with command_tree.json")
        };
        include_str!("help-order.tsv")
            .lines()
            .map(|line| {
                let (path, names) = line.split_once('\t').expect("command path and names");
                let id = path.split_ascii_whitespace().fold(CommandTree::ROOT, child);
                let ids = names
                    .split_ascii_whitespace()
                    .map(|name| child(id, name))
                    .collect();
                (id, ids)
            })
            .collect()
    });
    order.get(&parent).unwrap_or(&tree.nodes[parent].children)
}

fn token(node: &Node) -> String {
    if node.literal {
        node.name.clone()
    } else {
        format!("<{}>", node.name)
    }
}

// Brigadier getSmartUsage: follow required single children, but stop at
// optional arguments, redirects and alternatives (including recursive /execute).
fn usage(id: usize, level: u8, optional: bool, shallow: bool) -> String {
    let tree = command_tree();
    let node = &tree.nodes[id];
    let mut head = token(node);
    if optional {
        head = format!("[{head}]");
    }
    if shallow {
        return head;
    }
    if let Some(target) = node.redirect {
        return if target == CommandTree::ROOT {
            format!("{head} ...")
        } else {
            format!("{head} -> {}", token(&tree.nodes[target]))
        };
    }
    let next: Vec<_> = children(id)
        .iter()
        .copied()
        .filter(|&i| tree.nodes[i].level <= level)
        .collect();
    match next.as_slice() {
        [] => head,
        [only] => format!(
            "{head} {}",
            usage(*only, level, node.executable, node.executable)
        ),
        many => {
            let choices = many
                .iter()
                .map(|&i| token(&tree.nodes[i]))
                .collect::<Vec<_>>()
                .join("|");
            if node.executable {
                format!("{head} [{choices}]")
            } else {
                format!("{head} ({choices})")
            }
        }
    }
}

// /help accepts incomplete commands. Keep the last parsed node, even on a
// bad suffix. Redirects create a new context; HelpCommand uses the first one.
fn last_node(line: &str, level: u8) -> usize {
    let nodes = &command_tree().nodes;
    let mut id = CommandTree::ROOT;
    let mut start = 0;
    while start < line.len() {
        let next = children(id)
            .iter()
            .copied()
            .filter_map(|i| {
                let node = &nodes[i];
                if node.level > level {
                    return None;
                }
                let end = syntax::parse_node(node, line, start).ok()?;
                (end > start && (end == line.len() || line.as_bytes().get(end) == Some(&b' ')))
                    .then_some((i, end))
            })
            .max_by_key(|&(i, end)| (nodes[i].literal, end));
        let Some((index, end)) = next else {
            break;
        };
        id = index;
        if nodes[id].redirect.is_some() {
            break;
        }
        start = end + 1;
    }
    id
}

impl Game {
    pub(super) fn cmd_help(&mut self, source: CommandSource, rest: &str) {
        let line = rest.trim();
        let level = self.source_level(source);
        let player = match source {
            CommandSource::Player(uuid) => self.player_index(uuid).map(|i| &self.players[i]),
            CommandSource::Console => None,
        };
        let op = self.source_is_op(source);
        let commands = if player.is_none() && level == self.config.op_permission_level.min(4) && op {
            self.commands_for(true)
        } else {
            self.collect_commands(level, op, player)
        };
        let mut visible = commands
            .into_iter()
            .map(|c| (c.name.to_ascii_lowercase(), c))
            .collect::<HashMap<_, _>>();
        let nodes = &command_tree().nodes;
        let id = last_node(line, level);
        let missing = "Unknown command or insufficient permissions";
        if let Some(first) = line.split_whitespace().next() {
            let Some(info) = visible.get(&first.to_ascii_lowercase()) else {
                return self.fail(source, missing);
            };
            if info.is_extension || command_tree().command(&info.name).is_none() {
                let mut label = match super::lookup_core_command(&info.name) {
                    Some(cmd) if !info.is_extension => cmd.usage.to_owned(),
                    _ => format!("/{}", info.name),
                };
                if !info.description.is_empty() {
                    label.push_str(" - ");
                    label.push_str(&info.description);
                }
                self.reply_success(source, label, false);
                return self.finish(1, true);
            }
            if id == CommandTree::ROOT {
                return self.fail(source, missing);
            }
        }
        let prefix = if line.is_empty() {
            "/".to_owned()
        } else {
            format!("/{line} ")
        };
        let mut count = 0;
        for &i in children(id) {
            let node = &nodes[i];
            if node.level > level {
                continue;
            }
            if id == CommandTree::ROOT {
                if !visible
                    .get(&node.name)
                    .is_some_and(|info| !info.is_extension)
                {
                    continue;
                }
                visible.remove(&node.name);
            }
            let text = usage(i, level, nodes[id].executable, false);
            self.reply_success(source, format!("{prefix}{text}"), false);
            count += 1;
        }
        if id == CommandTree::ROOT {
            let mut extra: Vec<_> = visible
                .into_values()
                .filter(|c| c.is_extension || command_tree().command(&c.name).is_none())
                .map(|c| c.name)
                .collect();
            extra.sort();
            for name in extra {
                self.reply_success(source, format!("/{name}"), false);
                count += 1;
            }
        }
        self.finish(count, true);
    }
}

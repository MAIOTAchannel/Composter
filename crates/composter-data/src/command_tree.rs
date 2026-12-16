//! The Brigadier command tree of the vanilla 26.3 dedicated server (`data/command_tree.json`, the
//! `reports/commands.json` of the official data generator, minified by `gen_command_data.py`).
//!
//! The tree drives both the syntax check of command lines and the node list sent to Java clients.
//! `redirect` indexes are resolved once at load time. The generator report writes a redirect to the
//! root (`execute ... run`, `return run`) as a node without children, so those two nodes get the
//! root as their redirect here.

use std::sync::OnceLock;

use serde_json::Value;

static BLOB: &str = include_str!("../data/command_tree.json");

/// One node of the tree. Index `0` of [`CommandTree::nodes`] is the root.
#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    pub literal: bool,
    /// Parser id of an argument node, for example `brigadier:integer`.
    pub parser: Option<String>,
    /// Parser properties as text (`min`, `max`, `type`, `amount`, `registry`).
    pub props: Vec<(String, String)>,
    pub executable: bool,
    /// Permission level required to use the node (`0` for everyone).
    pub level: u8,
    /// Node whose children continue the command after this one.
    pub redirect: Option<usize>,
    pub children: Vec<usize>,
}

impl Node {
    /// The value of a parser property.
    pub fn prop(&self, key: &str) -> Option<&str> {
        self.props
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// The whole tree.
#[derive(Debug)]
pub struct CommandTree {
    pub nodes: Vec<Node>,
}

impl CommandTree {
    /// The root node index.
    pub const ROOT: usize = 0;

    /// The top-level node of the command `name`.
    pub fn command(&self, name: &str) -> Option<usize> {
        self.nodes[Self::ROOT]
            .children
            .iter()
            .copied()
            .find(|&i| self.nodes[i].name == name)
    }

    /// The children a parser may continue with after `node`: its own, or those of its redirect target.
    pub fn next(&self, node: usize) -> &[usize] {
        let n = &self.nodes[node];
        match n.redirect {
            Some(target) if n.children.is_empty() => &self.nodes[target].children,
            _ => &n.children,
        }
    }
}

fn level_of(value: &Value) -> u8 {
    match value
        .pointer("/permissions/permission/level")
        .and_then(Value::as_str)
    {
        Some("moderators") => 1,
        Some("gamemasters") => 2,
        Some("admins") => 3,
        Some("owners") => 4,
        _ => 0,
    }
}

fn add(
    nodes: &mut Vec<Node>,
    redirects: &mut Vec<(usize, Vec<String>)>,
    name: &str,
    value: &Value,
    inherited: u8,
) -> usize {
    let index = nodes.len();
    let props = value
        .get("properties")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    let text = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                    (k.clone(), text)
                })
                .collect()
        })
        .unwrap_or_default();
    let level = match level_of(value) {
        0 => inherited,
        own => own,
    };
    nodes.push(Node {
        name: name.to_owned(),
        literal: value.get("type").and_then(Value::as_str) != Some("argument"),
        parser: value
            .get("parser")
            .and_then(Value::as_str)
            .map(str::to_owned),
        props,
        executable: value
            .get("executable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        level,
        redirect: None,
        children: Vec::new(),
    });
    if let Some(path) = value.get("redirect").and_then(Value::as_array) {
        redirects.push((
            index,
            path.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        ));
    }
    let mut children = Vec::new();
    if let Some(map) = value.get("children").and_then(Value::as_object) {
        let mut entries: Vec<_> = map.iter().collect();
        // Literals first, then arguments, like the dispatcher tries them.
        entries.sort_by_key(|(name, child)| {
            (
                child.get("type").and_then(Value::as_str) == Some("argument"),
                (*name).clone(),
            )
        });
        for (child_name, child) in entries {
            children.push(add(nodes, redirects, child_name, child, level));
        }
    }
    nodes[index].children = children;
    index
}

fn build() -> CommandTree {
    let root: Value = serde_json::from_str(BLOB).expect("embedded command tree is valid JSON");
    let mut nodes = Vec::new();
    let mut redirects = Vec::new();
    add(&mut nodes, &mut redirects, "", &root, 0);
    let mut tree = CommandTree { nodes };
    for (index, path) in redirects {
        let mut at = CommandTree::ROOT;
        for step in &path {
            at = tree.nodes[at]
                .children
                .iter()
                .copied()
                .find(|&c| tree.nodes[c].name == *step)
                .expect("redirect path exists");
        }
        tree.nodes[index].redirect = Some(at);
    }
    // `run` of `execute` and `return` leads back to the root.
    for name in ["execute", "return"] {
        if let Some(command) = tree.command(name) {
            for child in tree.nodes[command].children.clone() {
                if tree.nodes[child].name == "run" && tree.nodes[child].children.is_empty() {
                    tree.nodes[child].redirect = Some(CommandTree::ROOT);
                }
            }
        }
    }
    tree
}

/// The embedded vanilla tree.
pub fn command_tree() -> &'static CommandTree {
    static TREE: OnceLock<CommandTree> = OnceLock::new();
    TREE.get_or_init(build)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_has_every_vanilla_command() {
        let tree = command_tree();
        assert_eq!(tree.nodes[CommandTree::ROOT].children.len(), 94);
        let execute = tree.command("execute").unwrap();
        let run = tree.nodes[execute]
            .children
            .iter()
            .copied()
            .find(|&c| tree.nodes[c].name == "run")
            .unwrap();
        assert_eq!(tree.nodes[run].redirect, Some(CommandTree::ROOT));
        assert_eq!(tree.nodes[tree.command("teleport").unwrap()].level, 2);
        assert_eq!(tree.nodes[tree.command("list").unwrap()].level, 0);
        assert_eq!(tree.nodes[tree.command("stop").unwrap()].level, 4);
    }
}

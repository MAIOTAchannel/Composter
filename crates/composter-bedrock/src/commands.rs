//! Bedrock command hints for the commands accepted by the core parser.
use composter_bedrock_protocol::packets::{
    AvailableCommands, Command, CommandOverload, CommandParameter, CommandSoftEnum,
};
use composter_core::session::CommandInfo;
use composter_data::command_tree::{CommandTree, Node, command_tree};
use composter_data::items;
use std::collections::HashMap;
use composter_world::gamerules::Rule;

// Command parameter type IDs shared by protocols 2225 and 2259.
const VALID: u32 = 0x100000;
const SOFT_ENUM: u32 = 0x4000000;
/// Soft enums the play loop keeps current with `UpdateSoftEnum`.
pub(crate) const OBJECTIVE_ENUM: &str = "Objective";
pub(crate) const TEAM_ENUM: &str = "Team";
const INT: u32 = VALID | 1;
const TARGET: u32 = VALID | 8;
const STRING: u32 = VALID | 56;
const POSITION: u32 = VALID | 65;
const RAW_TEXT: u32 = VALID | 70;
// Parameter types of the latest Cloudburst `COMMAND_PARAMS` table (`Bedrock_v975`), the same numbers
// the constants above use.
const FLOAT: u32 = VALID | 3;
const INT_RANGE: u32 = VALID | 23;
const BLOCK_POSITION: u32 = VALID | 64;
const MESSAGE: u32 = VALID | 67;
const JSON: u32 = VALID | 74;

/// Overloads one command may get from the tree before it is collapsed to its first words.
const MAX_OVERLOADS: usize = 96;
/// Parameters one overload may have.
const MAX_DEPTH: usize = 24;

/// What a tree argument is on the Bedrock wire. `None` for the types that become an enum.
fn argument_type(node: &Node) -> u32 {
    match node.parser.as_deref().unwrap_or("") {
        "brigadier:integer" | "brigadier:long" => INT,
        "brigadier:float" | "brigadier:double" => FLOAT,
        "brigadier:string" => match node.prop("type") {
            Some("greedy") => RAW_TEXT,
            _ => STRING,
        },
        "minecraft:entity" | "minecraft:game_profile" | "minecraft:score_holder" => TARGET,
        "minecraft:block_pos" => BLOCK_POSITION,
        "minecraft:vec3" | "minecraft:vec2" | "minecraft:column_pos" | "minecraft:rotation" => {
            POSITION
        }
        "minecraft:message" => MESSAGE,
        "minecraft:component" | "minecraft:style" => JSON,
        "minecraft:nbt_compound_tag" | "minecraft:nbt_tag" | "minecraft:nbt_path" => RAW_TEXT,
        "minecraft:int_range" => INT_RANGE,
        _ => STRING,
    }
}

/// The values an argument parser stands for, as a named soft enum shared by every command that uses it.
fn parser_values(node: &Node) -> Option<(&'static str, Vec<String>)> {
    let list = |values: &[&str]| values.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();
    Some(match node.parser.as_deref()? {
        "brigadier:bool" => ("Boolean", list(&["true", "false"])),
        "minecraft:gamemode" => ("GameMode", list(&["survival", "creative", "adventure", "spectator"])),
        "minecraft:objective" => (OBJECTIVE_ENUM, Vec::new()),
        "minecraft:team" => (TEAM_ENUM, Vec::new()),
        "minecraft:entity_anchor" => ("EntityAnchor", list(&["feet", "eyes"])),
        "minecraft:item_stack" | "minecraft:item_predicate" => (
            "Item",
            (1..items::ITEM_COUNT)
                .filter_map(items::name)
                .map(String::from)
                .collect(),
        ),
        _ => return None,
    })
}

/// The soft enum `name` (added on first use) as a parameter type.
fn shared_enum(packet: &mut AvailableCommands, name: &str, values: Vec<String>) -> u32 {
    let index = match packet.soft_enums.iter().position(|e| e.name == name) {
        Some(index) => index,
        None => {
            packet.soft_enums.push(CommandSoftEnum {
                name: name.into(),
                values,
            });
            packet.soft_enums.len() - 1
        }
    };
    VALID | SOFT_ENUM | index as u32
}

/// A shape of the subtree below `node` that ignores literal names: siblings with the same shape
/// (`gamerule`'s rules of one value type) become one enum parameter.
fn shape(tree: &CommandTree, node: usize, memo: &mut HashMap<usize, String>) -> String {
    if let Some(known) = memo.get(&node) {
        return known.clone();
    }
    let n = &tree.nodes[node];
    let mut out = String::new();
    if n.literal {
        out.push('L');
    } else {
        out.push_str(&format!("A{}:{}", n.parser.as_deref().unwrap_or(""), n.name));
    }
    out.push(if n.executable { '!' } else { '.' });
    if n.redirect.is_some() && n.children.is_empty() {
        out.push('R');
    }
    out.push('(');
    for &child in &n.children {
        out.push_str(&shape(tree, child, memo));
        out.push(',');
    }
    out.push(')');
    memo.insert(node, out.clone());
    out
}

/// The overloads of command `name`, from the Brigadier tree; `None` for a command the tree lacks.
/// Literals become one-value (or several, for same-shaped siblings) soft enums, arguments become
/// typed parameters, and a redirect (`execute ... run`) ends the overload in a raw text parameter.
fn tree_overloads(packet: &mut AvailableCommands, name: &str) -> Option<Vec<CommandOverload>> {
    let tree = command_tree();
    let root = tree.command(name)?;
    let mut memo = HashMap::new();
    let mut paths: Vec<Vec<CommandParameter>> = Vec::new();
    let mut trail = Vec::new();
    let mut overflow = false;
    expand(
        packet,
        tree,
        name,
        root,
        &mut trail,
        &mut paths,
        &mut memo,
        &mut overflow,
    );
    if overflow {
        // Too many branches: one overload per first word, the rest as raw text.
        paths.clear();
        for &child in &tree.nodes[root].children {
            let n = &tree.nodes[child];
            let first = if n.literal {
                let values = packet.soft_enums.len();
                packet.soft_enums.push(CommandSoftEnum {
                    name: format!("{name}_{}", n.name),
                    values: vec![n.name.clone()],
                });
                param(&n.name, VALID | SOFT_ENUM | values as u32, false)
            } else {
                param(&n.name, argument_type(n), false)
            };
            paths.push(vec![first, param("arguments", RAW_TEXT, true)]);
        }
        if tree.nodes[root].executable {
            paths.push(Vec::new());
        }
    }
    Some(paths.into_iter().map(overload).collect())
}

#[allow(clippy::too_many_arguments)]
fn expand(
    packet: &mut AvailableCommands,
    tree: &CommandTree,
    command: &str,
    node: usize,
    trail: &mut Vec<CommandParameter>,
    out: &mut Vec<Vec<CommandParameter>>,
    memo: &mut HashMap<usize, String>,
    overflow: &mut bool,
) {
    if *overflow {
        return;
    }
    let n = &tree.nodes[node];
    if n.executable {
        out.push(trail.clone());
    }
    if n.redirect.is_some() && n.children.is_empty() {
        let mut path = trail.clone();
        path.push(param("command", RAW_TEXT, false));
        out.push(path);
    }
    if out.len() > MAX_OVERLOADS || trail.len() >= MAX_DEPTH {
        *overflow = out.len() > MAX_OVERLOADS;
        return;
    }
    // Group same-shaped literal siblings; arguments each go their own way.
    let mut groups: Vec<(Vec<usize>, String)> = Vec::new();
    for &child in &n.children {
        let c = &tree.nodes[child];
        let key = shape(tree, child, memo);
        match groups
            .iter_mut()
            .find(|(members, k)| c.literal && tree.nodes[members[0]].literal && *k == key)
        {
            Some((members, _)) => members.push(child),
            None => groups.push((vec![child], key)),
        }
    }
    for (members, _) in groups {
        let first = &tree.nodes[members[0]];
        let parameter = if first.literal {
            let index = packet.soft_enums.len() as u32;
            packet.soft_enums.push(CommandSoftEnum {
                name: format!("{command}_{}_{}", trail.len(), first.name),
                values: members
                    .iter()
                    .map(|&m| tree.nodes[m].name.clone())
                    .collect(),
            });
            let label = if members.len() == 1 {
                first.name.clone()
            } else {
                format!("{}_{}", first.name, members.len())
            };
            param(&label, VALID | SOFT_ENUM | index, false)
        } else if let Some((name, values)) = parser_values(first) {
            param(&first.name, shared_enum(packet, name, values), false)
        } else {
            param(&first.name, argument_type(first), false)
        };
        trail.push(parameter);
        expand(packet, tree, command, members[0], trail, out, memo, overflow);
        trail.pop();
        if *overflow {
            return;
        }
    }
}

fn param(name: &str, kind: u32, optional: bool) -> CommandParameter {
    CommandParameter {
        name: name.into(),
        param_type: kind,
        optional,
        options: 0,
    }
}

fn overload(parameters: Vec<CommandParameter>) -> CommandOverload {
    CommandOverload {
        chaining: false,
        parameters,
    }
}

fn choices(
    packet: &mut AvailableCommands,
    name: &str,
    values: impl Iterator<Item = String>,
) -> u32 {
    let index = packet.soft_enums.len() as u32;
    packet.soft_enums.push(CommandSoftEnum {
        name: name.into(),
        values: values.collect(),
    });
    VALID | SOFT_ENUM | index
}

pub(crate) fn available(commands: Vec<CommandInfo>) -> AvailableCommands {
    let mut packet = AvailableCommands::default();
    for info in &commands {
        let mut cmd = Command::simple(&info.name, &info.description);
        if !info.is_extension
            && let Some(overloads) = tree_overloads(&mut packet, &info.name)
        {
            cmd.overloads = overloads;
        } else if !info.is_extension {
            let player = |optional| param("player", TARGET, optional);
            let message = || param("message", RAW_TEXT, false);
            let params = match info.name.as_str() {
                "camera" | "aimassist" => {
                    let set = shared_enum(&mut packet, "CameraSet", vec!["set".into()]);
                    let clear = shared_enum(&mut packet, "CameraClear", vec!["clear".into()]);
                    let mut args = vec![player(false), param("action", set, false)];
                    if info.name == "camera" {
                        let preset = shared_enum(
                            &mut packet, "McsCameraPreset",
                            vec![composter_core::session::ASSISTED_FIRST_PERSON.into()],
                        );
                        args.push(param("preset", preset, false));
                    } else {
                        let mode = shared_enum(
                            &mut packet, "CameraAssistMode", vec!["angle".into(), "distance".into()],
                        );
                        let registry = shared_enum(
                            &mut packet, "McsAssistPreset",
                            vec![composter_core::session::TRADING_ASSIST.into()],
                        );
                        args.extend([
                            param("horizontal", FLOAT, false), param("vertical", FLOAT, false),
                            param("distance", FLOAT, false), param("mode", mode, false),
                            param("preset", registry, true),
                        ]);
                    }
                    cmd.overloads = vec![
                        overload(args),
                        overload(vec![player(false), param("action", clear, false)]),
                    ];
                    packet.commands.push(cmd);
                    continue;
                }
                "summon" => vec![
                    param("entity", STRING, false),
                    param("position", POSITION, true),
                ],
                "setblock" => vec![
                    param("position", POSITION, false),
                    param("block", STRING, false),
                    param("mode", STRING, true),
                ],
                "fill" => vec![
                    param("from", POSITION, false),
                    param("to", POSITION, false),
                    param("block", STRING, false),
                    param("modeAndFilter", RAW_TEXT, true),
                ],
                "execute" => vec![param("command", RAW_TEXT, false)],
                "gamerule" => {
                    let rules = choices(
                        &mut packet,
                        "GameRule",
                        Rule::ALL.iter().flat_map(|rule| {
                            [Some(rule.name()), rule.def().bedrock]
                                .into_iter()
                                .flatten()
                                .map(str::to_owned)
                        }),
                    );
                    vec![param("rule", rules, false), param("value", STRING, true)]
                }
                "difficulty" => vec![param(
                    "difficulty",
                    choices(
                        &mut packet,
                        "Difficulty",
                        ["peaceful", "easy", "normal", "hard"]
                            .into_iter()
                            .map(String::from),
                    ),
                    true,
                )],
                "seed" | "stop" => vec![],
                "list" => vec![param(
                    "format",
                    choices(&mut packet, "ListFormat", std::iter::once("uuids".into())),
                    true,
                )],
                "save-all" => vec![param(
                    "mode",
                    choices(&mut packet, "SaveMode", std::iter::once("flush".into())),
                    true,
                )],
                "kill" => vec![player(true)],
                "clear" => vec![
                    player(true),
                    param("item", STRING, true),
                    param("maxCount", INT, true),
                ],
                "op" | "deop" => vec![player(false)],
                "kick" => vec![player(false), param("reason", RAW_TEXT, true)],
                "me" | "say" => vec![message()],
                "msg" | "tell" | "w" => vec![player(false), message()],
                "gamemode" => {
                    let modes = choices(
                        &mut packet,
                        "GameMode",
                        ["survival", "creative", "adventure", "spectator"]
                            .into_iter()
                            .map(String::from),
                    );
                    vec![param("mode", modes, false), player(true)]
                }
                "give" => {
                    let ids = choices(
                        &mut packet,
                        "Item",
                        (1..items::ITEM_COUNT)
                            .filter_map(items::name)
                            .map(String::from),
                    );
                    vec![
                        player(false),
                        param("item", ids, false),
                        param("count", INT, true),
                    ]
                }
                "help" => {
                    let names = choices(
                        &mut packet,
                        "CommandName",
                        commands.iter().map(|cmd| cmd.name.clone()),
                    );
                    vec![param("command", names, true)]
                }
                "recipe" => {
                    let operations = choices(
                        &mut packet,
                        "RecipeOperation",
                        ["give", "take"].into_iter().map(String::from),
                    );
                    vec![
                        param("operation", operations, false),
                        player(false),
                        param("recipe", STRING, false),
                    ]
                }
                "time" => {
                    let operations = choices(
                        &mut packet,
                        "TimeOperation",
                        ["set", "add", "query", "pause", "resume", "rate", "of"]
                            .into_iter()
                            .map(String::from),
                    );
                    vec![
                        param("operation", operations, false),
                        param("arguments", RAW_TEXT, true),
                    ]
                }
                "setworldspawn" => vec![
                    param("position", POSITION, true),
                    param("yaw", STRING, true),
                    param("pitch", STRING, true),
                ],
                "spawnpoint" => vec![
                    player(true),
                    param("position", POSITION, true),
                    param("angle", STRING, true),
                ],
                "tp" | "teleport" => {
                    cmd.overloads = vec![
                        overload(vec![param("destination", TARGET, false)]),
                        overload(vec![param("position", POSITION, false)]),
                        overload(vec![player(false), param("destination", TARGET, false)]),
                        overload(vec![
                            player(false),
                            param("position", POSITION, false),
                            param("rotationOrFacing", RAW_TEXT, true),
                        ]),
                    ];
                    packet.commands.push(cmd);
                    continue;
                }
                _ => {
                    packet.commands.push(cmd);
                    continue;
                }
            };
            cmd.overloads = vec![overload(params)];
        }
        packet.commands.push(cmd);
    }
    packet
}

#[cfg(test)]
mod tests {
    use super::*;
    fn info(name: &str, is_extension: bool) -> CommandInfo {
        CommandInfo {
            name: name.into(),
            description: String::new(),
            is_extension,
            requires_permission: false,
        }
    }

    #[test]
    fn overloads_come_from_the_brigadier_tree() {
        let packet = available(vec![
            info("gamerule", false),
            info("time", false),
            info("execute", false),
            info("give", true),
        ]);
        let by_name = |n: &str| packet.commands.iter().find(|c| c.name == n).unwrap();
        // `gamerule <rule> [value]`: same-shaped rules share an enum, one overload per value type.
        let gamerule = by_name("gamerule");
        assert!(gamerule.overloads.len() >= 3, "{}", gamerule.overloads.len());
        let rules = packet
            .soft_enums
            .iter()
            .filter(|e| e.name.starts_with("gamerule_0_"))
            .map(|e| e.values.len())
            .max()
            .unwrap();
        assert!(rules > 20, "{rules}");
        // `time set <value>`, `time add <time>`, ...
        let time = by_name("time");
        assert!(time.overloads.iter().any(|o| o.parameters.len() == 3));
        assert!(time.overloads.iter().all(|o| o.parameters.len() <= MAX_DEPTH));
        // `execute` is collapsed or ends in raw text, and stays bounded.
        let execute = by_name("execute");
        assert!(execute.overloads.len() <= MAX_OVERLOADS + 1, "{}", execute.overloads.len());
        assert!(execute.overloads.iter().all(|o| !o.parameters.is_empty()));
        // A plugin command keeps the free-text overload.
        assert_eq!(
            by_name("give").overloads[0].parameters,
            [param("args", RAW_TEXT, true)]
        );
    }

    #[test]
    fn argument_types_follow_the_parser() {
        let tree = command_tree();
        let fill = tree.command("fill").unwrap();
        let from = &tree.nodes[tree.nodes[fill].children[0]];
        assert_eq!(argument_type(from), BLOCK_POSITION);
        let mut packet = AvailableCommands::default();
        let overloads = tree_overloads(&mut packet, "kill").unwrap();
        assert!(overloads.iter().any(|o| o.parameters.is_empty()));
        assert!(
            overloads
                .iter()
                .any(|o| o.parameters == [param("targets", TARGET, false)])
        );
        assert!(tree_overloads(&mut packet, "no_such_command").is_none());
    }

    #[test]
    fn every_tree_command_stays_within_the_limits() {
        let tree = command_tree();
        for &c in &tree.nodes[CommandTree::ROOT].children {
            let name = &tree.nodes[c].name;
            let mut packet = AvailableCommands::default();
            let overloads = tree_overloads(&mut packet, name).unwrap();
            assert!(!overloads.is_empty(), "{name}");
            assert!(overloads.len() <= 4 * MAX_OVERLOADS, "{name}: {}", overloads.len());
        }
    }

    #[test]
    fn the_full_tree_encodes_and_decodes() {
        use composter_bedrock_protocol::packets::{Packet, PacketBody};
        let tree = command_tree();
        let infos = tree.nodes[CommandTree::ROOT]
            .children
            .iter()
            .map(|&c| info(&tree.nodes[c].name, false))
            .collect();
        let packet = available(infos);
        for version in composter_bedrock_protocol::ProtocolVersion::all() {
            let bytes = Packet::from(packet.clone()).encode(version).unwrap();
            assert!(bytes.len() < 900_000, "{} bytes", bytes.len());
            let (_, back) = Packet::decode_strict(&bytes, version).unwrap();
            assert_eq!(back, Packet::from(packet.clone()));
        }
        let _ = <AvailableCommands as PacketBody>::decode;
    }
}
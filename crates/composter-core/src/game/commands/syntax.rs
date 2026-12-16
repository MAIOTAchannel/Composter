//! The syntax check every vanilla command line passes before it runs.
//!
//! The check walks the real Brigadier tree of the 26.3 dedicated server
//! ([`composter_data::command_tree`]) the way `CommandDispatcher.parse` does: every child of a node is
//! tried, redirects (`execute ... run`, `tp`) continue at the target's children, and the line must
//! end on an executable node. Registry-backed parsers can resolve known entries here, before
//! selecting targets. Some other registries still resolve in the command body instead.

use composter_data::command_tree::{CommandTree, Node, command_tree};

use super::nbt::{self, split_arg};
use super::text;

/// Message of the dispatcher when a line stops early or names nothing.
pub(in crate::game) const INCOMPLETE: &str = "Unknown or incomplete command. See below for error";
/// Message of the dispatcher when a line has text no node accepts.
pub(super) const INCORRECT: &str = "Incorrect argument for command";

/// Why a line was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::game) struct Failure {
    pub(in crate::game) message: String,
    /// Byte offset of the problem, for the `<--[HERE]` marker.
    pub(in crate::game) cursor: usize,
}

impl Failure {
    fn new(message: impl Into<String>, cursor: usize) -> Self {
        Self {
            message: message.into(),
            cursor,
        }
    }

    /// The second line vanilla prints under the error: the text before the problem, a marker.
    pub fn context(&self, line: &str) -> String {
        let cursor = self.cursor.min(line.len());
        let cursor = (0..=cursor)
            .rev()
            .find(|&i| line.is_char_boundary(i))
            .unwrap_or(0);
        let mut out = String::new();
        let before = &line[..cursor];
        let chars: Vec<char> = before.chars().collect();
        if chars.len() > 10 {
            out.push_str("...");
        }
        out.extend(&chars[chars.len().saturating_sub(10)..]);
        out.push_str(&line[cursor..]);
        out.push_str("<--[HERE]");
        out
    }
}

/// Checks `line` (without the leading slash) against the tree.
pub(in crate::game) fn check(line: &str) -> Result<(), Failure> {
    check_with_registries(line, true)
}

/// Counterpart to the vanilla validation context, which lacks the reloadable
/// provider registries. Never use this for dispatch or as evidence of live acceptance.
#[cfg(test)]
pub(in crate::game) fn check_validation(line: &str) -> Result<(), Failure> {
    check_with_registries(line, false)
}

fn check_with_registries(line: &str, registered: bool) -> Result<(), Failure> {
    let line = line.trim_end();
    let tree = command_tree();
    walk(tree, &tree.nodes[CommandTree::ROOT].children, line, 0, registered)
}

fn walk(
    tree: &CommandTree,
    children: &[usize],
    line: &str,
    pos: usize,
    registered: bool,
) -> Result<(), Failure> {
    let mut errors: Vec<Failure> = Vec::new();
    for &child in children {
        let node = &tree.nodes[child];
        // The data generator also exports integrated-only roots and
        // all experimental gamerules. Dedicated default worlds do not.
        if node.literal && (matches!(node.name.as_str(), "publish" | "unpublish")
            || registered && matches!(node.name.as_str(), "max_minecart_speed" | "minecraft:max_minecart_speed"))
        {
            continue;
        }
        let end = match parse_node_in(node, line, pos, registered) {
            Ok(end) => end,
            Err(failure) => {
                errors.push(failure);
                continue;
            }
        };
        if end >= line.len() {
            if node.executable {
                return Ok(());
            }
            errors.push(Failure::new(INCOMPLETE, end));
            continue;
        }
        if line.as_bytes()[end] != b' ' {
            errors.push(Failure::new(
                "Expected whitespace to end one argument, but found trailing data",
                end,
            ));
            continue;
        }
        let next = tree.next(child);
        if next.is_empty() {
            errors.push(Failure::new(INCORRECT, end + 1));
            continue;
        }
        match walk(tree, next, line, end + 1, registered) {
            Ok(()) => return Ok(()),
            Err(failure) => {
                errors.push(failure);
                }
        }
    }
    Err(pick(errors, pos))
}

/// Chooses the error the dispatcher would report: the one that got furthest; several at the same
/// place read as an incorrect argument.
fn pick(errors: Vec<Failure>, pos: usize) -> Failure {
    let Some(furthest) = errors.iter().map(|e| e.cursor).max() else {
        return Failure::new(INCOMPLETE, pos);
    };
    let deepest: Vec<&Failure> = errors.iter().filter(|e| e.cursor == furthest).collect();
    if let Some(incomplete) = deepest.iter().find(|e| e.message == INCOMPLETE) {
        return (*incomplete).clone();
    }
    if deepest.len() == 1 {
        return deepest[0].clone();
    }
    let distinct = deepest
        .iter()
        .filter(|e| e.message != INCORRECT)
        .map(|e| &e.message)
        .collect::<std::collections::BTreeSet<_>>();
    if distinct.len() == 1 && deepest.iter().all(|e| e.message != INCORRECT) {
        return deepest[0].clone();
    }
    Failure::new(INCORRECT, furthest)
}

pub(super) fn parse_node(node: &Node, line: &str, pos: usize) -> Result<usize, Failure> {
    parse_node_in(node, line, pos, true)
}

fn parse_node_in(node: &Node, line: &str, pos: usize, registered: bool) -> Result<usize, Failure> {
    let rest = &line[pos..];
    if node.literal {
        let end = rest.find(' ').unwrap_or(rest.len());
        return if rest[..end] == node.name {
            Ok(pos + end)
        } else {
            Err(Failure::new(
                format!("Expected literal {}", node.name),
                pos,
            ))
        };
    }
    let parser = node.parser.as_deref().unwrap_or("");
    let end = parse_argument(parser, node, line, pos).map_err(|message| {
        let cursor = if parser == "minecraft:time" && message != "Expected float" {
            token_end(line, pos)
        } else {
            pos
        };
        Failure::new(message, cursor)
    })?;
    if registered
        && matches!(parser, "minecraft:context_float_provider" | "minecraft:context_int_provider")
        && !rest.starts_with('{')
    {
        // The reader has consumed the entire id, not any trailing scale.
        super::extra::registered_provider(&line[pos..end], parser == "minecraft:context_float_provider")
            .map_err(|message| Failure::new(message, end))?;
    }
    if !rest.starts_with(['{', '[']) {
        check_static_resource(node, parser, &line[pos..end], pos, end)?;
        if registered {
            check_registered_id(parser, &line[pos..end], end)?;
        }
    }
    Ok(end)
}

/// Built-in registry entries used by both the validation and the live
/// command dispatcher. Leave unsupported registries to the command body.
fn check_static_resource(node: &Node, parser: &str, token: &str, start: usize, end: usize) -> Result<(), Failure> {
    if parser == "minecraft:objective_criteria" && !super::scoreboard::valid_criteria(token) {
        return Err(Failure::new(format!("Unknown criterion '{token}'"), start));
    }
    if parser == "minecraft:dialog" {
        let id = super::extra::namespaced(token);
        if !super::extra::DIALOGS.contains(&id.as_str()) {
            return Err(Failure::new(format!("Can't find element '{id}' in registry 'minecraft:dialog'"), end));
        }
    }
    let Some(registry) = node.prop("registry") else { return Ok(()) };
    if parser == "minecraft:resource_selector" && registry == "minecraft:test_instance" {
        let pattern = super::extra::namespaced(token);
        if !matches_resource(&pattern, "minecraft:always_pass") {
            return Err(Failure::new(format!("No matches for selector '{pattern}' of type '{registry}'"), end));
        }
    }
    if !matches!(parser, "minecraft:resource" | "minecraft:resource_or_tag") || token.starts_with('#') {
        return Ok(());
    }
    let id = super::extra::namespaced(token);
    let present = match registry {
        "minecraft:world_clock" => matches!(id.as_str(), "minecraft:overworld" | "minecraft:the_end"),
        "minecraft:timeline" => id.strip_prefix("minecraft:").is_some_and(|key| super::time::TIMELINES.iter().any(|(name, _)| *name == key)),
        "minecraft:damage_type" => id.strip_prefix("minecraft:").is_some_and(|key| super::misc::DAMAGE_TYPES.contains(&key)),
        "minecraft:entity_type" => composter_data::entities::id(&id).is_some(),
        "minecraft:worldgen/biome" => composter_worldgen::vanilla::biome::biome_names().iter().any(|name| name == &id),
        _ => return Ok(()),
    };
    if present {
        Ok(())
    } else {
        Err(Failure::new(format!("Can't find element '{id}' of type '{registry}'"), end))
    }
}

/// ResourceSelectorArgument uses wildcards across the full namespaced
/// identifier. The DP state is bounded by the registered key, not input.
fn matches_resource(pattern: &str, key: &str) -> bool {
    let mut matches = vec![false; key.len()+1];
    matches[0] = true;
    for c in pattern.bytes() {
        if c == b'*' {
            for i in 1..=key.len() {
                matches[i] |= matches[i-1];
            }
        } else {
            for i in (1..=key.len()).rev() {
                matches[i] = matches[i-1] && (c == b'?' || c == key.as_bytes()[i-1]);
            }
            matches[0] = false;
        }
    }
    matches[key.len()]
}

/// The vanilla 26.3 reloadable registries. SlotSourceArgument first tries
/// the literal SlotRanges, then resolves IDs. The base pack ships no named
/// slot sources or item modifiers; the three predicate files are separate
/// from the inline dispatch codecs. User pack reload is not modelled here.
fn check_registered_id(parser: &str, token: &str, end: usize) -> Result<(), Failure> {
    let registry = match parser {
        "minecraft:slot_source" if !literal_slot_source(token) => "slot_source",
        "minecraft:loot_predicate" => "predicate",
        "minecraft:loot_modifier" => "item_modifier",
        _ => return Ok(()),
    };
    let id = super::extra::namespaced(token);
    if registry == "predicate" && has_vanilla_predicate(&id)
    {
        return Ok(());
    }
    Err(Failure::new(format!("Can't find element '{id}' in registry 'minecraft:{registry}'"), end))
}

pub(super) fn has_vanilla_predicate(id: &str) -> bool {
    matches!(id, "minecraft:block/fast_cooking" | "minecraft:tool/can_shear" | "minecraft:tool/can_silk_touch")
}

fn literal_slot_source(token: &str) -> bool {
    if matches!(token, "contents" | "weapon" | "weapon.mainhand" | "weapon.offhand" | "weapon.*"
        | "armor.head" | "armor.chest" | "armor.legs" | "armor.feet" | "armor.body" | "armor.*"
        | "saddle" | "horse.chest" | "player.cursor")
    {
        return true;
    }
    let Some((group, slot)) = token.rsplit_once('.') else { return false };
    let size = match group {
        "container" => 54,
        "hotbar" => 9,
        "inventory" | "enderchest" => 27,
        "mob.inventory" => 8,
        "horse" => 15,
        "player.crafting" => 4,
        _ => return false,
    };
    slot == "*" || (slot.len() <= 2 && (slot == "0" || !slot.starts_with('0'))
        && slot.bytes().all(|b| b.is_ascii_digit()) && slot.parse::<u8>().is_ok_and(|i| i < size))
}

fn token_end(line: &str, pos: usize) -> usize {
    line[pos..].find(' ').map_or(line.len(), |i| pos + i)
}

fn number_end(line: &str, pos: usize) -> usize {
    pos + line[pos..]
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(line.len() - pos)
}

fn word_end(line: &str, pos: usize) -> usize {
    pos + line[pos..]
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+')))
        .unwrap_or(line.len() - pos)
}

fn quoted_end(line: &str, pos: usize) -> Result<usize, String> {
    let quote = line[pos..].chars().next().unwrap_or('"');
    let mut escaped = false;
    for (i, c) in line[pos + 1..].char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == quote {
            return Ok(pos + 1 + i + 1);
        }
    }
    Err("Unclosed quoted string".to_owned())
}

fn bound(node: &Node, key: &str) -> Option<f64> {
    node.prop(key).and_then(|v| v.parse().ok())
}

fn number(node: &Node, line: &str, pos: usize, kind: &str) -> Result<usize, String> {
    let end = number_end(line, pos);
    let text = &line[pos..end];
    if text.is_empty() {
        return Err(format!("Expected {kind}"));
    }
    let value: f64 = match kind {
        "integer" | "long" => text
            .parse::<i64>()
            .map_err(|_| format!("Invalid {kind} '{text}'"))? as f64,
        _ => text
            .parse::<f64>()
            .map_err(|_| format!("Invalid {kind} '{text}'"))?,
    };
    if kind == "integer" && text.parse::<i32>().is_err() {
        return Err(format!("Invalid integer '{text}'"));
    }
    let show = |v: f64| match kind {
        "integer" | "long" => format!("{}", v as i64),
        "float" => java_float(v as f32),
        _ => java_double(v),
    };
    if let Some(min) = bound(node, "min")
        && value < min
    {
        return Err(format!(
            "{} must not be less than {}{} found {}",
            title(kind),
            show(min),
            if kind == "float" { ":" } else { "," },
            show(value)
        ));
    }
    if let Some(max) = bound(node, "max")
        && value > max
    {
        return Err(format!(
            "{} must not be more than {}{} found {}",
            title(kind),
            show(max),
            if kind == "float" { ":" } else { "," },
            show(value)
        ));
    }
    Ok(end)
}

/// `Double.toString`: plain between 1e-3 and 1e7, otherwise scientific with one leading digit.
fn java_double(value: f64) -> String {
    java_number(&format!("{value:e}"), value == 0.0 || (1e-3..1e7).contains(&value.abs()), format!("{value}"))
}

/// `Float.toString`.
pub(super) fn java_float(value: f32) -> String {
    java_number(&format!("{value:e}"), value == 0.0 || (1e-3..1e7).contains(&value.abs()), format!("{value}"))
}

fn java_number(scientific: &str, plain: bool, display: String) -> String {
    if plain {
        return if display.contains('.') { display } else { format!("{display}.0") };
    }
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((scientific, "0"));
    let mantissa = if mantissa.contains('.') { mantissa.to_owned() } else { format!("{mantissa}.0") };
    format!("{mantissa}E{exponent}")
}

fn title(kind: &str) -> &'static str {
    match kind {
        "integer" => "Integer",
        "long" => "Long",
        "float" => "Float",
        _ => "Double",
    }
}

const COLORS: &[&str] = &[
    "black",
    "dark_blue",
    "dark_green",
    "dark_aqua",
    "dark_red",
    "dark_purple",
    "gold",
    "gray",
    "dark_gray",
    "blue",
    "green",
    "aqua",
    "red",
    "light_purple",
    "yellow",
    "white",
    "reset",
];

fn identifier_ok(text: &str) -> bool {
    let (namespace, path) = text.split_once(':').unwrap_or(("minecraft", text));
    !path.is_empty()
        && namespace
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.'))
        && path.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.' | '/')
        })
}

fn identifier(line: &str, pos: usize, tag: bool) -> Result<usize, String> {
    let end = token_end(line, pos);
    let text = &line[pos..end];
    let body = if tag {
        text.strip_prefix('#').unwrap_or(text)
    } else {
        text
    };
    if identifier_ok(body) {
        Ok(end)
    } else {
        Err(format!("Invalid ID {text}"))
    }
}

/// The end of an entity selector or name token.
fn selector(line: &str, pos: usize, node: &Node, profile: bool) -> Result<usize, String> {
    let rest = &line[pos..];
    if let Some(after) = rest.strip_prefix('@') {
        let kind = after.chars().next().ok_or("Missing selector type")?;
        if !matches!(kind, 'a' | 'p' | 'r' | 'e' | 's' | 'n') {
            return Err(format!("Unknown selector type '@{kind}'"));
        }
        let mut end = pos + 2;
        let mut options = "";
        if line[end..].starts_with('[') {
            let (mut depth, mut quote, mut escaped) = (0i32, None::<char>, false);
            let mut close = None;
            for (i, c) in line[end..].char_indices() {
                if let Some(q) = quote {
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == q {
                        quote = None;
                    }
                    continue;
                }
                match c {
                    '"' | '\'' => quote = Some(c),
                    '[' | '{' => depth += 1,
                    ']' | '}' => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(end + i + 1);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let close = close.ok_or("Expected end of options")?;
            options = &line[end..close];
            end = close;
        }
        let (kind_text, whole) = (&line[pos..pos + 2], &line[pos..end]);
        let _ = kind_text;
        let player_filter = super::selector::validate(whole)?;
        let single = node.prop("amount") == Some("single");
        let players = node.prop("type") == Some("players") || profile;
        let limit = options_limit(options);
        let many = match kind {
            'a' | 'e' => limit.is_none_or(|l| l > 1),
            _ => limit.is_some_and(|l| l > 1),
        };
        if single && many {
            return Err(if players {
                "Only one player is allowed, but the provided selector allows more than one"
            } else {
                "Only one entity is allowed, but the provided selector allows more than one"
            }
            .to_owned());
        }
        if players && !profile && matches!(kind, 'e' | 'n') && !player_filter {
            return Err("Only players may be affected by this command, but the provided selector includes entities".to_owned());
        }
        return Ok(end);
    }
    let end = token_end(line, pos);
    let name = &line[pos..end];
    if name.is_empty() {
        return Err("Invalid name or UUID".to_owned());
    }
    Ok(end)
}

fn options_limit(options: &str) -> Option<i64> {
    let inner = options.strip_prefix('[')?.strip_suffix(']')?;
    inner.split(',').find_map(|part| {
        let (key, value) = part.split_once('=')?;
        (key.trim() == "limit")
            .then(|| value.trim().parse::<i64>().ok())
            .flatten()
    })
}

fn coordinates(
    line: &str,
    pos: usize,
    count: usize,
    integer: bool,
    allow_local: bool,
) -> Result<usize, String> {
    let mut at = pos;
    let (mut world, mut local) = (0, 0);
    for index in 0..count {
        if index > 0 {
            if !line[at..].starts_with(' ') {
                return Err(format!("Incomplete (expected {count} coordinates)"));
            }
            at += 1;
        }
        let end = token_end(line, at);
        if end == at {
            return Err(format!("Incomplete (expected {count} coordinates)"));
        }
        let token = &line[at..end];
        let (relative, body) = match token.chars().next() {
            Some('~') => (true, &token[1..]),
            Some('^') => {
                if !allow_local {
                    return Err("Cannot mix world & local coordinates (everything should use ~ or no tilde, or all ^)".to_owned());
                }
                local += 1;
                if !token[1..].is_empty() && token[1..].parse::<f64>().is_err() {
                    return Err(format!("Invalid double '{}'", &token[1..]));
                }
                at = end;
                continue;
            }
            _ => (false, token),
        };
        world += 1;
        if !body.is_empty() {
            if integer && !relative {
                if body.parse::<i32>().is_err() {
                    return Err(format!("Invalid integer '{body}'"));
                }
            } else if body.parse::<f64>().is_err() || body.contains(['e', 'E']) {
                return Err(format!("Invalid double '{body}'"));
            }
        }
        at = end;
    }
    if world > 0 && local > 0 {
        return Err("Cannot mix world & local coordinates (everything should use ~ or no tilde, or all ^)".to_owned());
    }
    Ok(at)
}

fn range(line: &str, pos: usize, integer: bool) -> Result<usize, String> {
    let end = token_end(line, pos);
    let text = &line[pos..end];
    let valid = |s: &str| {
        s.is_empty()
            || if integer {
                s.parse::<i32>().is_ok()
            } else {
                s.parse::<f64>().is_ok()
            }
    };
    let ok = match text.split_once("..") {
        Some((a, b)) => !(a.is_empty() && b.is_empty()) && valid(a) && valid(b),
        None => !text.is_empty() && valid(text),
    };
    if ok {
        Ok(end)
    } else {
        Err("Expected value or range of values".to_owned())
    }
}

fn time(line: &str, pos: usize, node: &Node) -> Result<usize, String> {
    let end = token_end(line, pos);
    let text = &line[pos..end];
    let split = number_end(line, pos).min(end) - pos;
    let (digits, unit) = text.split_at(split);
    let value: f32 = digits
        .parse()
        .map_err(|_| "Expected float".to_owned())?;
    let factor = match unit {
        "d" => 24_000.0,
        "s" => 20.0,
        "t" | "" => 1.0,
        _ => return Err("Invalid unit".to_owned()),
    };
    let ticks = (f64::from(value * factor) + 0.5).floor() as i32;
    let min = bound(node, "min").unwrap_or(0.0) as i32;
    if ticks < min {
        return Err(format!("The tick count must not be less than {min}: found {ticks}"));
    }
    Ok(end)
}

fn one_of(line: &str, pos: usize, names: &[&str], what: &str) -> Result<usize, String> {
    let end = token_end(line, pos);
    if names.contains(&&line[pos..end]) {
        Ok(end)
    } else {
        Err(format!("Invalid {what}"))
    }
}

fn slot_name(name: &str) -> bool {
    if matches!(
        name,
        "contents"
            | "weapon"
            | "weapon.mainhand"
            | "weapon.offhand"
            | "armor.head"
            | "armor.chest"
            | "armor.legs"
            | "armor.feet"
            | "armor.body"
            | "saddle"
            | "horse.saddle"
            | "horse.armor"
            | "player.cursor"
    ) {
        return true;
    }
    let Some((group, index)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        group,
        "container"
            | "hotbar"
            | "inventory"
            | "enderchest"
            | "villager"
            | "horse"
            | "horse.chest"
            | "player.crafting"
            | "bundle"
            | "armor"
            | "weapon"
    ) && (index == "*" || index.parse::<u8>().is_ok())
}

fn block_like(line: &str, pos: usize, predicate: bool) -> Result<usize, String> {
    let end = split_arg(&line[pos..]).0.len() + pos;
    let token = &line[pos..end];
    let head_end = token.find(['[', '{']).unwrap_or(token.len());
    let head = &token[..head_end];
    if predicate && let Some(tag) = head.strip_prefix('#') {
        return if identifier_ok(tag) {
            Ok(end)
        } else {
            Err(format!("Invalid ID {tag}"))
        };
    }
    let name = if head.contains(':') {
        head.to_owned()
    } else {
        format!("minecraft:{head}")
    };
    if composter_data::blocks::block_id_by_name(&name).is_none() {
        return Err(format!("Unknown block type '{head}'"));
    }
    Ok(end)
}

fn item_like(line: &str, pos: usize, predicate: bool) -> Result<usize, String> {
    let end = split_arg(&line[pos..]).0.len() + pos;
    let token = &line[pos..end];
    if predicate && token.starts_with('*') {
        return Ok(end);
    }
    let head_end = token.find(['[', '{']).unwrap_or(token.len());
    let head = &token[..head_end];
    if predicate && let Some(tag) = head.strip_prefix('#') {
        return if identifier_ok(tag) {
            Ok(end)
        } else {
            Err(format!("Invalid ID {tag}"))
        };
    }
    let name = if head.contains(':') {
        head.to_owned()
    } else {
        format!("minecraft:{head}")
    };
    if composter_data::items::id(&name).is_none() {
        return Err(format!("Unknown item '{head}'"));
    }
    Ok(end)
}

/// `ParticleArgument`: the particle id and its options, `name{...}` (26.3 reads them as SNBT).
fn particle(line: &str, pos: usize) -> Result<usize, String> {
    let end = split_arg(&line[pos..]).0.len() + pos;
    let token = &line[pos..end];
    let (id, options) = match token.find('{') {
        Some(at) => (&token[..at], Some(&token[at..])),
        None => (token, None),
    };
    if !identifier_ok(id) {
        return Err(format!("Invalid ID {id}"));
    }
    if let Some(options) = options {
        nbt::parse_compound(options).map_err(|e| format!("Can't parse particle options: {e}"))?;
    }
    Ok(end)
}
fn provider(line: &str, pos: usize) -> Result<usize, String> {
    let end = split_arg(&line[pos..]).0.len() + pos;
    let token = &line[pos..end];
    if token.is_empty() {
        return Err("Expected value".to_owned());
    }
    if token.starts_with('{') {
        nbt::parse_provider_input(token)?;
    } else if token.parse::<f64>().is_err()
        && token.split_once("..").is_none()
        // A registered provider id (`minecraft:cooking/speed_default`).
        && !(token.starts_with(|c: char| c.is_ascii_lowercase())
            && token
                .chars()
                .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.' | ':' | '/')))
    {
        nbt::parse_snbt(token)?;
    }
    Ok(end)
}

fn parse_argument(parser: &str, node: &Node, line: &str, pos: usize) -> Result<usize, String> {
    let end = token_end(line, pos);
    let token = &line[pos..end];
    match parser {
        "brigadier:bool" => matches!(token, "true" | "false")
            .then_some(end)
            .ok_or_else(|| format!("Invalid boolean: expected 'true' or 'false' but found '{token}'")),
        "brigadier:integer" => number(node, line, pos, "integer"),
        "brigadier:long" => number(node, line, pos, "long"),
        "brigadier:float" => number(node, line, pos, "float"),
        "brigadier:double" => number(node, line, pos, "double"),
        "brigadier:string" => match node.prop("type") {
            Some("greedy") => Ok(line.len()),
            Some("phrase") if line[pos..].starts_with(['"', '\'']) => quoted_end(line, pos),
            _ => {
                let end = word_end(line, pos);
                // A phrase or word is a run of allowed characters; anything else ends it.
                Ok(end)
            }
        },
        "minecraft:entity" => selector(line, pos, node, false),
        "minecraft:game_profile" => selector(line, pos, node, true),
        "minecraft:score_holder" => {
            if token == "*" {
                Ok(end)
            } else {
                selector(line, pos, node, true)
            }
        }
        "minecraft:block_pos" => coordinates(line, pos, 3, true, true),
        "minecraft:vec3" => coordinates(line, pos, 3, false, true),
        "minecraft:vec2" | "minecraft:rotation" => coordinates(line, pos, 2, false, false),
        "minecraft:column_pos" => coordinates(line, pos, 2, true, false),
        "minecraft:block_state" => block_like(line, pos, false),
        "minecraft:block_predicate" => block_like(line, pos, true),
        "minecraft:item_stack" => item_like(line, pos, false),
        "minecraft:item_predicate" => item_like(line, pos, true),
        "minecraft:nbt_compound_tag" => {
            let end = split_arg(&line[pos..]).0.len() + pos;
            nbt::parse_compound(&line[pos..end])?;
            Ok(end)
        }
        "minecraft:nbt_tag" => {
            let end = split_arg(&line[pos..]).0.len() + pos;
            nbt::parse_snbt(&line[pos..end])?;
            Ok(end)
        }
        "minecraft:nbt_path" => {
            let end = split_arg(&line[pos..]).0.len() + pos;
            nbt::Path::parse(&line[pos..end])?;
            Ok(end)
        }
        "minecraft:component" | "minecraft:style" => {
            let end = split_arg(&line[pos..]).0.len() + pos;
            text::parse_value(&line[pos..end]).map_err(|e| format!("Invalid chat component: {e}"))?;
            Ok(end)
        }
        "minecraft:message" => Ok(line.len()),
        "minecraft:objective" | "minecraft:team" => Ok(word_end(line, pos)),
        "minecraft:objective_criteria" => Ok(end),
        "minecraft:operation" => one_of(
            line,
            pos,
            &["=", "+=", "-=", "*=", "/=", "%=", "<", ">", "><"],
            "operation",
        ),
        "minecraft:scoreboard_slot" => {
            let ok = matches!(token, "list" | "sidebar" | "below_name")
                || token
                    .strip_prefix("sidebar.team.")
                    .is_some_and(|c| COLORS.contains(&c) && c != "reset");
            ok.then_some(end)
                .ok_or_else(|| format!("Unknown display slot '{token}'"))
        }
        "minecraft:swizzle" => {
            let valid = !token.is_empty()
                && token.chars().all(|c| matches!(c, 'x' | 'y' | 'z'))
                && token
                    .chars()
                    .enumerate()
                    .all(|(i, c)| !token[..i].contains(c));
            valid.then_some(end).ok_or_else(|| "Invalid swizzle, expected combination of 'x', 'y' and 'z'".to_owned())
        }
        "minecraft:team_color" => {
            COLORS.contains(&token)
                .then_some(end)
                .ok_or_else(|| format!("Unknown color '{token}'"))
        }
        "minecraft:hex_color" => {
            let hex = token.strip_prefix('#').unwrap_or(token);
            (matches!(hex.len(), 3 | 6) && hex.chars().all(|c| c.is_ascii_hexdigit()))
                .then_some(end)
                .ok_or_else(|| "Invalid color".to_owned())
        }
        "minecraft:time" => time(line, pos, node),
        // Identifier.read consumes just the valid prefix. A leading '#' is
        // legal for a function argument, but not for /schedule clear <id>.
        "minecraft:resource_location" => {
            let end = line[pos..].find(|c: char| {
                !(c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.' | '/' | ':'))
            }).map_or(line.len(), |i| pos + i);
            let raw = &line[pos..end];
            if raw.is_empty() || identifier_ok(raw) || raw.strip_suffix(':').is_some_and(|s| identifier_ok(&format!("{s}:_"))) {
                Ok(end)
            } else {
                Err(format!("Invalid ID {raw}"))
            }
        }
        "minecraft:entity_anchor" => one_of(line, pos, &["feet", "eyes"], "entity anchor"),
        "minecraft:gamemode" => one_of(
            line,
            pos,
            &["survival", "creative", "adventure", "spectator"],
            "game mode",
        ),
        "minecraft:heightmap" => one_of(
            line,
            pos,
            &[
                "world_surface",
                "ocean_floor",
                "motion_blocking",
                "motion_blocking_no_leaves",
            ],
            "heightmap",
        ),
        "minecraft:template_rotation" => one_of(
            line,
            pos,
            &["none", "clockwise_90", "180", "counterclockwise_90"],
            "rotation",
        ),
        "minecraft:template_mirror" => {
            one_of(line, pos, &["none", "left_right", "front_back"], "mirror")
        }
        "minecraft:swing_animation" => one_of(
            line,
            pos,
            &["mainhand", "offhand", "main_hand", "off_hand", "whack", "stab"],
            "swing animation",
        ),
        "minecraft:int_range" => range(line, pos, true),
        "minecraft:float_range" => range(line, pos, false),
        "minecraft:uuid" => {
            let ok = token.len() == 36
                && token
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || c == '-');
            ok.then_some(end).ok_or_else(|| "Invalid UUID".to_owned())
        }
        // Slot sources may end in the `*` wildcard (`container.*`); unknown groups are left to the command.
        "minecraft:slot_source"
            if !token.is_empty()
                && token
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '*')) =>
        {
            Ok(end)
        }
        "minecraft:item_slot" | "minecraft:item_slots" => slot_name(token)
            .then_some(end)
            .ok_or_else(|| format!("Unknown slot '{token}'")),
        "minecraft:particle" => particle(line, pos),
        "minecraft:context_float_provider" | "minecraft:context_int_provider" => {
            provider(line, pos)
        }
        "minecraft:slot_source" | "minecraft:dialog" | "minecraft:loot_modifier" | "minecraft:loot_predicate" | "minecraft:loot_table"
            if line[pos..].starts_with(['{', '[']) =>
        {
            // `ResourceOrIdArgument`: an inline definition in SNBT.
            let end = split_arg(&line[pos..]).0.len() + pos;
            nbt::parse_snbt(&line[pos..end])?;
            Ok(end)
        }
        "minecraft:resource_selector" if node.prop("registry") == Some("minecraft:test_instance")
            && token.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_-.:/*?".contains(&c)) => Ok(end),
        "minecraft:function"
        | "minecraft:resource_or_tag"
        | "minecraft:resource_or_tag_key"
        | "minecraft:resource_selector" => identifier(line, pos, true),
        _ => identifier(line, pos, false),
    }
}

#[cfg(test)]
mod route_audit;

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(line: &str) -> bool {
        check(line).is_ok()
    }

    #[test]
    fn registered_slots_and_resource_ids_follow_reloadable_registries() {
        for (slot, valid) in [
            ("hotbar.0", true), ("hotbar.09", false), ("hotbar.9", false),
            ("mob.inventory.*", true), ("horse.chest", true), ("horse.saddle", false),
            ("container.53", true), ("container.54", false), ("player.crafting.3", true),
            ("armor.*", true), ("inventory.*", true), ("unknown:slot", false)
        ] {
            let line = format!("execute if slots entity @s {slot}");
            assert!(check_validation(&line).is_ok(), "{line}");
            assert_eq!(check(&line).is_ok(), valid, "{line}");
        }
        for name in ["tool/can_shear", "tool/can_silk_touch", "block/fast_cooking"] {
            assert!(ok(&format!("execute if predicate {name}")));
        }
        for (line, registry) in [
            ("execute if predicate foo:bar run list", "predicate"),
            ("execute unless slots entity @s foo:bar run list", "slot_source"),
            ("item modify entity @a weapon.mainhand foo:bar", "item_modifier")
        ] {
            assert!(check_validation(line).is_ok());
            let failure = check(line).unwrap_err();
            assert_eq!(failure.cursor, line.find("foo:bar").unwrap() + 7);
            assert_eq!(failure.message, format!("Can't find element 'foo:bar' in registry 'minecraft:{registry}'"));
        }
    }

    #[test]
    fn dedicated_registry_and_experimental_boundaries() {
        for line in ["time of the_end query time","time query day","test run always_pass",
            "test run minecraft:always_*", "damage @s 1.0 generic", "summon pig", "dialog show @s quick_actions",
            "scoreboard objectives add demo dummy", "kill @e[nbt={Health:1f}]", "kill @e[predicate=foo:bar]"] {
            assert!(ok(line),"{line}");
        }
        for line in ["publish","unpublish","time of unknown query time","time query daytime",
            "test run missing","summon missing:mob","damage @s 1.0 bad:type","dialog show @s unknown:id",
            "scoreboard objectives add demo nonsense","kill @e[nbt=not_a_compound]"] {
            assert!(!ok(line),"{line}");
            assert!(check_validation(line).is_err(), "{line}");
        }
        for rule in ["max_minecart_speed","minecraft:max_minecart_speed"] {
            for suffix in ["", " 1"] {
                let line=format!("gamerule {rule}{suffix}");
                assert!(check_validation(&line).is_ok(), "{line}");
                assert!(!ok(&line),"{line}");
            }
        }
    }

    #[test]
    fn plain_commands_pass_and_fail_like_brigadier() {
        assert!(ok("list"));
        assert!(ok("list uuids"));
        assert!(!ok("list nope"));
        assert_eq!(check("tag @a").unwrap_err().message, INCOMPLETE);
        assert_eq!(check("data foo").unwrap_err().message, INCORRECT);
        assert!(ok("tp @a 0 64 0"));
        assert!(ok("teleport 0 64 0"));
        assert!(ok("execute as @a at @s run say hi"));
        assert!(!ok("execute as @a"));
        assert!(ok("kill"));
        assert!(ok("gamemode creative"));
    }

    #[test]
    fn arguments_are_checked() {
        assert!(ok("time add 5"));
        assert!(!ok("time add"));
        assert!(!ok("setblock 0 64 minecraft:stone"));
        assert!(ok("setblock ~ ~1 ~-1 minecraft:stone"));
        assert!(!ok("setblock ^ 64 ~ minecraft:stone"));
        assert!(ok("data modify storage foo:bar x set value {a:1}"));
        assert!(!ok("tellraw @a {oops"));
        assert!(!ok("kill @a[limit=0"));
    }

    #[test]
    fn failure_context_marks_the_cursor() {
        let failure = check("list nope").unwrap_err();
        assert_eq!(failure.context("list nope"), "list nope<--[HERE]");
    }

    #[test]
    fn reloadable_registry_arguments_match_vanilla() {
        let err = check("compute default float 1").unwrap_err();
        assert_eq!(
            err.message,
            "Can't find element 'minecraft:1' in registry 'minecraft:context_float_provider'"
        );
        assert_eq!(err.context("compute default float 1"), "...lt float 1<--[HERE]");
        let err = check("data modify entity @s Health set compute block 0 64 0 float 1").unwrap_err();
        assert_eq!(
            err.message,
            "Can't find element 'minecraft:1' in registry 'minecraft:context_float_provider'"
        );
        assert!(ok("compute default integer minecraft:brewing/uses_default"));
        assert!(ok("compute default float {type:'minecraft:constant',value:2.0f}"));
        let err = check("execute if predicate foo:bar run list").unwrap_err();
        assert_eq!(
            err.message,
            "Can't find element 'foo:bar' in registry 'minecraft:predicate'"
        );
        assert!(ok("execute if predicate minecraft:tool/can_shear run list"));
    }
}

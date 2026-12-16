//! `/waypoint`, `/dialog`, `/posteffect`, `/fetchprofile`, `/test` and `/compute`
//! (`WaypointCommand`, `DialogCommand`, `PostEffectCommand`, `FetchProfileCommand`,
//! `TestCommand` and `ComputeCommand`), and the `compute` source of `/data modify`.

mod arithmetic;

use composter_nbt::Tag;
use serde_json::Value;
use uuid::Uuid;

use super::compute_data::PROVIDERS;
use super::nbt;
use super::selector::Ent;
use super::{CommandSource, Game, ViewUpdate};

const INCOMPLETE: &str = "Unknown or incomplete command, see below for error";
const INCORRECT: &str = "Incorrect argument for command";

/// The `TeamColor`s (`ChatFormatting` colours) a waypoint can take, with their RGB value.
pub(in crate::game) const TEAM_COLORS: [(&str, u32); 16] = [
    ("black", 0x000000),
    ("dark_blue", 0x0000AA),
    ("dark_green", 0x00AA00),
    ("dark_aqua", 0x00AAAA),
    ("dark_red", 0xAA0000),
    ("dark_purple", 0xAA00AA),
    ("gold", 0xFFAA00),
    ("gray", 0xAAAAAA),
    ("dark_gray", 0x555555),
    ("blue", 0x5555FF),
    ("green", 0x55FF55),
    ("aqua", 0x55FFFF),
    ("red", 0xFF5555),
    ("light_purple", 0xFF55FF),
    ("yellow", 0xFFFF55),
    ("white", 0xFFFFFF),
];

/// The dialogs the vanilla data pack registers (`data/minecraft/dialog`).
pub(super) const DIALOGS: [&str; 3] = [
    "minecraft:custom_options",
    "minecraft:quick_actions",
    "minecraft:server_links",
];

/// The locator bar icon of a waypoint transmitter (`Waypoint.Icon`).
#[derive(Debug, Clone, Default)]
pub(in crate::game) struct WaypointIcon {
    pub color: Option<u32>,
    pub style: Option<String>,
}

pub(super) fn namespaced(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

/// ResourceOrIdArgument resolves a bare provider against the live registry
/// before a context is selected. Numeric paths are valid resource identifiers.
pub(super) fn registered_provider(text: &str, float: bool) -> Result<(String, &'static str), String> {
    let kind = if float { 'f' } else { 'i' };
    let registry = if float {
        "minecraft:context_float_provider"
    } else {
        "minecraft:context_int_provider"
    };
    let id = identifier(text)?;
    let (_, _, json) = PROVIDERS
        .iter()
        .find(|(k, name, _)| *k == kind && *name == id)
        .ok_or_else(|| format!("Can't find element '{id}' in registry '{registry}'"))?;
    Ok((id, json))
}

/// `IdentifierArgument.id()`.
pub(super) fn identifier(text: &str) -> Result<String, String> {
    let ok = |s: &str, extra: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.') || extra.contains(c))
    };
    let valid = match text.split_once(':') {
        Some((namespace, path)) => ok(namespace, "") && ok(path, "/"),
        None => ok(text, "/"),
    };
    if valid {
        Ok(namespaced(text))
    } else {
        Err("Invalid ID".into())
    }
}

/// `HexColorArgument`: `RGB` or `RRGGBB`.
fn hex_color(text: &str) -> Result<u32, String> {
    let invalid = || format!("Invalid hex color code '{text}'");
    if !text.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    match text.len() {
        3 => {
            let digit = |i: usize| u32::from_str_radix(&text[i..=i], 16).map_err(|_| invalid());
            Ok(((digit(0)? * 17) << 16) | ((digit(1)? * 17) << 8) | (digit(2)? * 17))
        }
        6 => u32::from_str_radix(text, 16).map_err(|_| invalid()),
        _ => Err(invalid()),
    }
}

/// What a `compute` command evaluates in (`LootContextSources`).
struct ComputeContext {
    /// The block state name and properties of `compute block`.
    block: Option<(String, Vec<(String, String)>)>,
    this: Option<String>,
    target: Option<String>,
}

/// A `float`/`integer` provider evaluated by `compute`.
struct Computed {
    float: bool,
    original: f64,
    scale: f64,
    name: Option<String>,
}

/// Java's `Float.toString` for the values that matter here.
fn java_float(value: f32) -> String {
    match value {
        f32::INFINITY => "Infinity".to_owned(),
        f32::NEG_INFINITY => "-Infinity".to_owned(),
        _ => format!("{value:?}"),
    }
}

impl Game {
    /// The registry index of a vanilla dialog (`ViewUpdate::ShowDialog`), `None` when the id is unknown.
    pub(in crate::game) fn dialog_index(id: &str) -> Option<i32> {
        let id = namespaced(id);
        DIALOGS.iter().position(|d| *d == id.as_str()).map(|i| i as i32)
    }

    // ---- /waypoint ----

    pub(in crate::game) fn cmd_waypoint(&mut self, source: CommandSource, rest: &str) {
        match self.waypoint_command(source, rest) {
            Ok((text, result)) => {
                self.reply_success(source, text, false);
                self.finish(result, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn waypoint_command(&mut self, source: CommandSource, rest: &str) -> Result<(String, i32), String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        match words.as_slice() {
            ["list"] => Ok(self.waypoint_list(source)),
            ["modify", target, tail @ ..] => {
                let uuid = self.waypoint_target(source, target)?;
                let icon = self.cmd.waypoints.entry(uuid).or_default();
                let text = match tail {
                    ["color", "reset"] => {
                        icon.color = None;
                        "Reset waypoint color".to_owned()
                    }
                    ["color", "hex", hex] => {
                        let rgb = hex_color(hex)?;
                        icon.color = Some(rgb);
                        format!("Waypoint color is now {:06X}", rgb)
                    }
                    ["color", "hex"] => return Err(INCOMPLETE.into()),
                    ["color", name] => {
                        let (name, rgb) = TEAM_COLORS
                            .iter()
                            .find(|(n, _)| n == name)
                            .ok_or_else(|| format!("Unknown color '{name}'"))?;
                        icon.color = Some(*rgb);
                        format!("Waypoint color is now {name}")
                    }
                    ["style", "reset"] => {
                        icon.style = None;
                        "Waypoint style changed".to_owned()
                    }
                    ["style", "set", style] => {
                        icon.style = Some(identifier(style)?);
                        "Waypoint style changed".to_owned()
                    }
                    [] | ["color"] | ["style"] | ["style", "set"] => {
                        return Err(INCOMPLETE.into());
                    }
                    _ => return Err(INCORRECT.into()),
                };
                // `WaypointCommand.mutateIcon`: untrack, change the icon, track again.
                self.locator_untrack(uuid);
                Ok((text, 0))
            }
            [] | ["modify"] => Err(INCOMPLETE.into()),
            _ => Err(INCORRECT.into()),
        }
    }

    /// `WaypointArgument`: one living entity (an item or a dead target is no transmitter).
    fn waypoint_target(&mut self, source: CommandSource, text: &str) -> Result<Uuid, String> {
        let entity = self.single_entity(source, text)?;
        match entity {
            Ent::Item(_) => Err("Selected entity is not a waypoint".into()),
            other => self
                .ent_uuid(other)
                .ok_or_else(|| "Selected entity is not a waypoint".to_owned()),
        }
    }

    fn waypoint_list(&mut self, source: CommandSource) -> (String, i32) {
        let dim = self.ctx(source).dim;
        let dimension = dim.key();
        // `ServerWaypointManager.transmitters`: everything with a `waypoint_transmit_range` above 0 in
        // the level of the source (spectators included).
        let names = self.locator_transmitter_names(dim);
        if names.is_empty() {
            return (format!("No waypoints in {dimension}"), 0);
        }
        (
            format!("{} waypoint(s) in {dimension}: {}", names.len(), names.join(", ")),
            names.len() as i32,
        )
    }

    // ---- /dialog ----

    pub(in crate::game) fn cmd_dialog(&mut self, source: CommandSource, rest: &str) {
        match self.dialog_command(source, rest) {
            Ok(count) => self.finish(count, true),
            Err(error) if error.starts_with("Can't find element '") => self.registry_failure(source, "dialog", rest, error),
            Err(error) => self.fail(source, error),
        }
    }

    fn dialog_command(&mut self, source: CommandSource, rest: &str) -> Result<i32, String> {
        let (action, rest) = nbt::split_arg(rest);
        let (targets, rest) = nbt::split_arg(rest);
        match action {
            "" => Err(INCOMPLETE.into()),
            "show" | "clear" if targets.is_empty() => Err(INCOMPLETE.into()),
            "show" => {
                let (dialog, trailing) = nbt::split_arg(rest);
                if dialog.is_empty() {
                    return Err(INCOMPLETE.into());
                }
                if !trailing.trim().is_empty() {
                    return Err(INCORRECT.into());
                }
                let (registered, inline) = if dialog.starts_with('{') {
                    match nbt::parse_snbt(dialog)? {
                        tag @ Tag::Compound(_) => (None, Some(tag)),
                        other => return Err(format!("Expected object, got: {}", nbt::snbt(&other))),
                    }
                } else {
                    let id = identifier(dialog)?;
                    let Some(index) = DIALOGS.iter().position(|d| *d == id.as_str()) else {
                        return Err(format!(
                            "Can't find element '{id}' in registry 'minecraft:dialog'"
                        ));
                    };
                    (Some(index as i32), None)
                };
                let players = self.dialog_targets(source, targets)?;
                for uuid in &players {
                    if let Some(i) = self.player_index(*uuid) {
                        self.players[i].send(ViewUpdate::ShowDialog {
                            registered,
                            inline: inline.clone(),
                        });
                    }
                }
                let message = match players.as_slice() {
                    [one] => format!("Displayed dialog to {}", self.ent_label(Ent::Player(*one))),
                    many => format!("Displayed dialog to {} players", many.len()),
                };
                self.reply_success(source, message, true);
                Ok(players.len() as i32)
            }
            "clear" => {
                if !rest.trim().is_empty() {
                    return Err(INCORRECT.into());
                }
                let players = self.dialog_targets(source, targets)?;
                for uuid in &players {
                    if let Some(i) = self.player_index(*uuid) {
                        self.players[i].send(ViewUpdate::ClearDialog);
                    }
                }
                let message = match players.as_slice() {
                    [one] => format!("Cleared dialog for {}", self.ent_label(Ent::Player(*one))),
                    many => format!("Cleared dialog for {} players", many.len()),
                };
                self.reply_success(source, message, true);
                Ok(players.len() as i32)
            }
            _ => Err(INCORRECT.into()),
        }
    }

    fn dialog_targets(&mut self, source: CommandSource, text: &str) -> Result<Vec<Uuid>, String> {
        Ok(self
            .select(source, text, true)?
            .into_iter()
            .filter_map(|e| match e {
                Ent::Player(u) => Some(u),
                _ => None,
            })
            .collect())
    }

    // ---- /posteffect ----

    pub(in crate::game) fn cmd_posteffect(&mut self, source: CommandSource, rest: &str) {
        match self.posteffect_command(source, rest) {
            Ok((text, result, broadcast)) => {
                self.reply_success(source, text, broadcast);
                self.finish(result, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn posteffect_command(
        &mut self,
        source: CommandSource,
        rest: &str,
    ) -> Result<(String, i32, bool), String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        match words.as_slice() {
            ["list", target] => {
                let [Ent::Player(uuid)] = self.select(source, target, true)?[..] else {
                    return Err("Only one player is allowed, but the provided selector allows more than one".into());
                };
                let name = self.ent_label(Ent::Player(uuid));
                let effects = self.cmd.post_effects.get(&uuid).cloned().unwrap_or_default();
                if effects.is_empty() {
                    return Ok((format!("Player {name} does not have any post effects"), 0, false));
                }
                Ok((
                    format!(
                        "Player {name} has {} post effects: {}",
                        effects.len(),
                        effects.join(", ")
                    ),
                    effects.len() as i32,
                    false,
                ))
            }
            [action @ ("add" | "remove"), targets, effect] => {
                let effect = identifier(effect)?;
                let players = self.dialog_targets(source, targets)?;
                let mut changed = Vec::new();
                for uuid in players {
                    let list = self.cmd.post_effects.entry(uuid).or_default();
                    let did = if *action == "add" {
                        let absent = !list.contains(&effect);
                        if absent {
                            list.push(effect.clone());
                        }
                        absent
                    } else {
                        let before = list.len();
                        list.retain(|e| *e != effect);
                        list.len() != before
                    };
                    if did {
                        changed.push(uuid);
                    }
                }
                if changed.is_empty() {
                    return Err(if *action == "add" {
                        "Player already has the specified post effect"
                    } else {
                        "Player does not have the specified post effect"
                    }
                    .into());
                }
                self.send_post_effects(&changed);
                let verb = if *action == "add" { "Added" } else { "Removed" };
                let prep = if *action == "add" { "to" } else { "from" };
                let text = match changed.as_slice() {
                    [one] => format!(
                        "{verb} post effect {effect} {prep} {}",
                        self.ent_label(Ent::Player(*one))
                    ),
                    many => format!("{verb} post effect {effect} {prep} {} players", many.len()),
                };
                Ok((text, changed.len() as i32, true))
            }
            ["clear", targets] => {
                let players = self.dialog_targets(source, targets)?;
                let mut changed = Vec::new();
                for uuid in players {
                    if self.cmd.post_effects.remove(&uuid).is_some_and(|l| !l.is_empty()) {
                        changed.push(uuid);
                    }
                }
                if changed.is_empty() {
                    return Err("Player does not have any post effects to remove".into());
                }
                self.send_post_effects(&changed);
                let text = match changed.as_slice() {
                    [one] => format!("Removed all post effects from {}", self.ent_label(Ent::Player(*one))),
                    many => format!("Removed all post effects from {} players", many.len()),
                };
                Ok((text, changed.len() as i32, true))
            }
            [] | ["add"] | ["remove"] | ["list"] | ["clear"] | ["add", _] | ["remove", _] => {
                Err(INCOMPLETE.into())
            }
            _ => Err(INCORRECT.into()),
        }
    }

    fn send_post_effects(&mut self, players: &[Uuid]) {
        for uuid in players {
            let list = self.cmd.post_effects.get(uuid).cloned().unwrap_or_default();
            if let Some(i) = self.player_index(*uuid) {
                self.players[i].send(ViewUpdate::PostEffects(list));
            }
        }
    }

    // ---- /fetchprofile ----

    pub(in crate::game) fn cmd_fetchprofile(&mut self, source: CommandSource, rest: &str) {
        match self.fetchprofile_command(source, rest) {
            Ok(text) => {
                self.reply_success(source, text, false);
                self.finish(1, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    /// The `ResolvableProfile` of a player as SNBT (`ResolvableProfile.CODEC` of a complete profile).
    fn profile_snbt(&self, uuid: Uuid) -> Option<String> {
        let i = self.player_index(uuid)?;
        let name = &self.players[i].profile.name;
        let bits = uuid.as_u128();
        Some(format!(
            "{{id:[I;{},{},{},{}],name:\"{name}\"}}",
            (bits >> 96) as i32,
            (bits >> 64) as i32,
            (bits >> 32) as i32,
            bits as i32
        ))
    }

    fn fetchprofile_command(&mut self, source: CommandSource, rest: &str) -> Result<String, String> {
        let (kind, rest) = nbt::split_arg(rest);
        let arg = rest.trim();
        if arg.is_empty() {
            return Err(INCOMPLETE.into());
        }
        let actions = "[Copy Component] [Give Item] [Summon Mannequin] [Copy ]";
        match kind {
            "name" => {
                let found = self
                    .players
                    .iter()
                    .find(|p| !p.closing && p.profile.name.eq_ignore_ascii_case(arg))
                    .map(|p| p.profile.uuid);
                match found.and_then(|u| self.profile_snbt(u)) {
                    Some(_) => Ok(format!("Resolved profile for name {arg}: {actions}")),
                    None => Err(format!("Failed to resolve profile for name {arg}")),
                }
            }
            "id" => {
                let uuid = Uuid::parse_str(arg).map_err(|_| "Invalid UUID".to_owned())?;
                match self.profile_snbt(uuid) {
                    Some(_) => Ok(format!("Resolved profile for ID {uuid}: {actions}")),
                    None => Err(format!("Failed to resolve profile for ID {uuid}")),
                }
            }
            "entity" => {
                let entity = self.single_entity(source, arg)?;
                let Ent::Player(uuid) = entity else {
                    return Err(format!("Entity {} has no profile", self.ent_label(entity)));
                };
                self.profile_snbt(uuid).ok_or("No entity was found")?;
                let name = self.ent_label(entity);
                let actions = format!("[Copy Component] [Give Item] [Summon Mannequin] [Copy [{name} head]]");
                Ok(format!("Resolved profile for entity {name}: {actions}"))
            }
            _ => Err(INCORRECT.into()),
        }
    }

    // ---- /test ----

    /// `TestCommand`: this server has no test instance blocks, structures or registered tests, so
    /// every selection of tests is empty.
    pub(in crate::game) fn cmd_test(&mut self, source: CommandSource, rest: &str) {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let outcome: Result<(String, i32), String> = match words.as_slice() {
            [] => Err(INCOMPLETE.into()),
            ["clearall", ..] | ["clearthat"] | ["clearthese"] => Err("Could not find any tests to clear".into()),
            ["resetclosest"] | ["resetthat"] | ["resetthese"] => Err("Could not find any tests to clear".into()),
            ["runthese", ..] | ["runthat", ..] | ["runclosest", ..] | ["runfailed", ..] => {
                Ok(("No tests to run".into(), 0))
            }
            ["run", _, ..] | ["runmultiple", _, ..] | ["verify", _] => Err(format!(
                "No matching resources of type minecraft:test_instance found for selector '{}'",
                words.get(1).copied().unwrap_or_default()
            )),
            ["locate", tests] => Err(format!(
                "No matches for selector '{tests}' of type 'minecraft:test_instance'"
            )),
            ["stop"] => return self.finish(1, true),
            ["pos"] | ["pos", _] => {
                let pos = self.ctx(source).pos;
                Err(format!(
                    "Can't find a test instance that contains {}, {}, {}",
                    pos.x.floor() as i32,
                    pos.y.floor() as i32,
                    pos.z.floor() as i32
                ))
            }
            ["create", id, tail @ ..] => {
                let id = match identifier(id) {
                    Ok(id) => id,
                    Err(e) => return self.fail(source, e),
                };
                let size_ok = matches!(tail.len(), 0 | 1 | 3)
                    && tail.iter().all(|n| n.parse::<i32>().is_ok());
                if !size_ok {
                    Err(INCORRECT.into())
                } else if tail.iter().filter_map(|n| n.parse::<i32>().ok()).any(|n| n > 48) {
                    Err("The structure size must be less than 48 blocks along each axis".into())
                } else {
                    Err(format!("Test structure {id} could not be found"))
                }
            }
            _ => Err(INCORRECT.into()),
        };
        match outcome {
            Ok((text, result)) => {
                self.reply_success(source, text, false);
                self.finish(result, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    // ---- /compute ----

    pub(in crate::game) fn cmd_compute(&mut self, source: CommandSource, rest: &str) {
        // ResourceOrIdArgument resolves provider identifiers before execution,
        // including before entity selection. A bare number is a legal identifier.
        let (kind, tail) = nbt::split_arg(rest);
        let skip = match kind { "entity" => 1, "block" => 3, _ => 0 };
        let tail = (0..skip).fold(tail, |s, _| nbt::split_arg(s).1);
        let (kind, tail) = nbt::split_arg(tail);
        let (provider, _) = nbt::split_arg(tail);
        if !provider.is_empty() && matches!(kind, "integer" | "float")
            && let Err(error) = self.provider_json(provider, kind == "float")
        {
            let line = format!("compute {rest}");
            let cursor = line.len() - tail.trim_start().len() + provider.len();
            let failure = super::syntax::Failure { message: error, cursor };
            self.fail(source, &failure.message);
            if !self.cmd.forked {
                self.reply(source, failure.context(&line));
            }
            return;
        }
        match self.compute_command(source, rest) {
            Ok(result) => self.finish(result, true),
            Err(error) => self.fail(source, error),
        }
    }

    fn compute_command(&mut self, source: CommandSource, rest: &str) -> Result<i32, String> {
        let (context, rest) = self.parse_compute_context(source, rest)?;
        let (computed, rest) = self.parse_compute_provider(&context, rest, true)?;
        if !rest.trim().is_empty() {
            return Err(INCORRECT.into());
        }
        let (result, rounded) = if computed.float {
            let original = computed.original as f32;
            let result = (original * computed.scale as f32).floor() as i32;
            (result, result as f32 != original)
        } else {
            (computed.original as i32, false)
        };
        let text = match (&computed.name, rounded) {
            (Some(id), false) => format!("{id} returned value {result}"),
            (Some(id), true) => format!(
                "{id} returned value {} (rounded to {result})",
                java_float(computed.original as f32)
            ),
            (None, false) => format!("Number provider returned value {result}"),
            (None, true) => format!(
                "Number provider returned value {} (rounded to {result})",
                java_float(computed.original as f32)
            ),
        };
        self.reply_success(source, text, false);
        Ok(result)
    }

    /// `LootContextSources.addContextSources`: `default`, `block <pos>` or `entity <target>`.
    fn parse_compute_context<'a>(
        &mut self,
        source: CommandSource,
        rest: &'a str,
    ) -> Result<(ComputeContext, &'a str), String> {
        let (kind, rest) = nbt::split_arg(rest);
        let this = self.ctx(source).executor.map(|e| self.ent_holder(e));
        match kind {
            "default" => Ok((ComputeContext { block: None, this, target: None }, rest)),
            "block" => {
                let exec = self.ctx(source);
                let mut tokens = Vec::new();
                let mut tail = rest;
                for _ in 0..3 {
                    let (token, next) = nbt::split_arg(tail);
                    if token.is_empty() {
                        return Err(INCOMPLETE.into());
                    }
                    tokens.push(token);
                    tail = next;
                }
                let pos = self.exec_block_pos(&exec, &tokens)?;
                let state = self.block_at(pos).ok_or("That position is not loaded")?;
                let name = composter_data::blocks::name(state).unwrap_or("minecraft:air").to_owned();
                let props = composter_data::blocks::properties(state)
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    .collect();
                Ok((ComputeContext { block: Some((name, props)), this, target: None }, tail))
            }
            "entity" => {
                let (target, tail) = nbt::split_arg(rest);
                if target.is_empty() {
                    return Err(INCOMPLETE.into());
                }
                let entity = self.single_entity(source, target)?;
                let target = Some(self.ent_holder(entity));
                Ok((ComputeContext { block: None, this, target }, tail))
            }
            "" => Err(INCOMPLETE.into()),
            _ => Err(INCORRECT.into()),
        }
    }

    /// `float <provider> [<scale>]` or `integer <provider>`, evaluated.
    fn parse_compute_provider<'a>(
        &mut self,
        context: &ComputeContext,
        rest: &'a str,
        allow_scale: bool,
    ) -> Result<(Computed, &'a str), String> {
        let (kind, rest) = nbt::split_arg(rest);
        let float = match kind {
            "float" => true,
            "integer" => false,
            "" => return Err(INCOMPLETE.into()),
            _ => return Err(INCORRECT.into()),
        };
        let (text, mut tail) = nbt::split_arg(rest);
        if text.is_empty() {
            return Err(INCOMPLETE.into());
        }
        let (json, name) = self.provider_json(text, float)?;
        let mut scale = 1.0f64;
        if float && allow_scale {
            let (scale_text, next) = nbt::split_arg(tail);
            if !scale_text.is_empty() {
                scale = scale_text
                    .parse::<f32>()
                    .map_err(|_| format!("Expected float, found '{scale_text}'"))?
                    .into();
                tail = next;
            }
        }
        let invalid = |value: String| match &name {
            Some(id) => format!("{id} returned invalid value ({value})"),
            None => format!("Number provider returned invalid value ({value})"),
        };
        let value = self
            .eval_provider(context, &json, float, 0)
            .map_err(&invalid)?;
        if float && !value.is_finite() {
            return Err(invalid(java_float(value as f32)));
        }
        Ok((
            Computed {
                float,
                original: value,
                scale,
                name,
            },
            tail,
        ))
    }

    /// `ResourceOrIdArgument`: an inline object or a registered id, including numeric paths.
    fn provider_json(&self, text: &str, float: bool) -> Result<(Value, Option<String>), String> {
        if text.starts_with('{') {
            return Ok((parse_inline_provider(text)?, None));
        }
        let (json, id) = lookup_provider_json(text, float)?;
        Ok((serde_json::from_str(json).map_err(|e| e.to_string())?, Some(id)))
    }

    /// Evaluates a number provider (`ContextFloatProvider`, `ContextIntProvider`).
    fn eval_provider(
        &mut self,
        context: &ComputeContext,
        value: &Value,
        float: bool,
        depth: u32,
    ) -> Result<f64, String> {
        if depth > 16 {
            return Err("provider nesting is too deep".into());
        }
        let sub = |this: &mut Self, v: &Value| this.eval_provider(context, v, float, depth + 1);
        let number = match value {
            Value::Number(n) => n.as_f64().unwrap_or(0.0),
            Value::String(id) => {
                let kind = if float { 'f' } else { 'i' };
                let id = namespaced(id);
                let (_, _, json) = PROVIDERS
                    .iter()
                    .find(|(k, name, _)| *k == kind && *name == id)
                    .ok_or_else(|| format!("unknown provider {id}"))?;
                let json: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
                sub(self, &json)?
            }
            Value::Object(object) => {
                let ty = object.get("type").and_then(Value::as_str).unwrap_or("");
                let field = |name: &str| object.get(name).ok_or_else(|| format!("missing {name}"));
                match ty.trim_start_matches("minecraft:") {
                    "constant" => sub(self, field("value")?)?,
                    op @ ("add" | "mul" | "min" | "max" | "avg") => {
                        let inputs = field("inputs")?.as_array().ok_or("inputs must be a list")?;
                        let values = inputs.iter().map(|v| sub(self, v)).collect::<Result<Vec<_>, _>>()?;
                        arithmetic::reduce(op, &values, float)?
                    }
                    op @ ("sub" | "div" | "floor_div" | "mod" | "floor_mod" | "pow") => {
                        let (left, right) = if op == "pow" { ("base", "exponent") } else { ("left", "right") };
                        let a = sub(self, field(left)?)?;
                        let b = sub(self, field(right)?)?;
                        arithmetic::binary(op, a, b, float)?
                    }
                    op @ ("abs" | "negate") => {
                        let a = sub(self, field("input")?)?;
                        arithmetic::unary(op, a, float)?
                    }
                    "from_float" if !float => {
                        let value = self.eval_provider(context, field("input")?, true, depth + 1)?;
                        if !value.is_finite() {
                            return Err(format!("Value {} can't be safely converted to int", java_float(value as f32)));
                        }
                        arithmetic::to_int(value as i64)?
                    }
                    "from_int" if float => self.eval_provider(context, field("input")?, false, depth + 1)?,
                    "score" => {
                        let target = field("target")?;
                        let holder = match target.as_str().or_else(|| target["target"].as_str()) {
                            Some("this") => context.this.as_deref(),
                            Some("target_entity") => context.target.as_deref(),
                            _ if matches!(target["type"].as_str(), Some("fixed" | "minecraft:fixed")) => target["name"].as_str(),
                            _ => None,
                        };
                        let key = field("score")?.as_str().ok_or("score must name an objective")?;
                        match holder.and_then(|holder| self.world.scoreboard.score(holder, key)) {
                            Some(s) => f64::from(s.value),
                            None => match object.get("fallback") {
                                Some(fallback) => sub(self, fallback)?,
                                None => 0.0,
                            },
                        }
                    }
                    "uniform" => {
                        let (lo, hi) = (sub(self, field("min")?)?, sub(self, field("max")?)?);
                        if float {
                            lo + (hi - lo) * self.rng.next_f64()
                        } else {
                            let span = (hi - lo + 1.0).max(1.0) as u64;
                            lo + (self.rng.next_u64() % span) as f64
                        }
                    }
                    "conditional" => {
                        let branch = if Self::provider_condition(context, field("condition")?) {
                            "on_true"
                        } else {
                            "on_false"
                        };
                        sub(self, field(branch)?)?
                    }
                    "number_dispatcher" => {
                        let mut chosen = None;
                        for case in object.get("cases").and_then(Value::as_array).into_iter().flatten() {
                            if Self::provider_condition(context, case.get("condition").unwrap_or(&Value::Null)) {
                                chosen = case.get("value");
                                break;
                            }
                        }
                        match chosen {
                            Some(v) => sub(self, v)?,
                            None => sub(self, field("default")?)?,
                        }
                    }
                    "weighted_list" => {
                        let entries: Vec<(&Value, f64)> = field("distribution")?
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|e| Some((e.get("data")?, e.get("weight")?.as_f64()?)))
                            .collect();
                        let total: f64 = entries.iter().map(|(_, w)| w).sum();
                        if entries.is_empty() || total <= 0.0 {
                            return Err("empty distribution".into());
                        }
                        let mut roll = self.rng.next_f64() * total;
                        let mut pick = entries[0].0;
                        for (data, weight) in &entries {
                            pick = data;
                            if roll < *weight {
                                break;
                            }
                            roll -= weight;
                        }
                        sub(self, pick)?
                    }
                    other => return Err(format!("unsupported provider type {other}")),
                }
            }
            _ => return Err("provider is not a number".into()),
        };
        Ok(if float { f64::from(number as f32) } else { number })
    }

    /// The loot conditions the vanilla providers use: `match_block` on the block of `compute block`.
    fn provider_condition(context: &ComputeContext, condition: &Value) -> bool {
        let (name, props) = match &context.block {
            Some((n, p)) => (n.as_str(), p),
            None => return false,
        };
        let object = match condition {
            Value::String(id) if id == "minecraft:block/fast_cooking" => {
                return matches!(name, "minecraft:smoker" | "minecraft:blast_furnace");
            }
            Value::Object(o) => o,
            _ => return false,
        };
        if object.get("type").and_then(Value::as_str) != Some("minecraft:match_block") {
            return false;
        }
        let blocks_match = match object.get("blocks") {
            Some(Value::String(b)) => b == name,
            Some(Value::Array(list)) => list.iter().any(|b| b.as_str() == Some(name)),
            _ => true,
        };
        let state_match = object.get("state").and_then(Value::as_object).is_none_or(|wanted| {
            wanted
                .iter()
                .all(|(k, v)| props.iter().any(|(pk, pv)| pk == k && Some(pv.as_str()) == v.as_str()))
        });
        blocks_match && state_match
    }

    /// The `compute` source of `data modify`: `<context> float|integer <provider>`.
    pub(in crate::game) fn compute_data_source<'a>(
        &mut self,
        source: CommandSource,
        rest: &'a str,
    ) -> Result<(Tag, &'a str), String> {
        let (context, rest) = self.parse_compute_context(source, rest)?;
        let (computed, rest) = self.parse_compute_provider(&context, rest, false)?;
        let tag = if computed.float {
            Tag::Float(computed.original as f32)
        } else {
            Tag::Int(computed.original as i32)
        };
        Ok((tag, rest))
    }
}

fn parse_inline_provider(text: &str) -> Result<Value, String> {
    let tag = nbt::parse_provider_input(text)?;
    let value = tag_to_json(&tag);
    let op = value["type"].as_str().unwrap_or("").trim_start_matches("minecraft:");
    if matches!(op, "add" | "mul" | "min" | "max" | "avg") && value.get("inputs").is_none() {
        return Err(format!(
            "Failed to parse structure: Failed to parse either. First: Not a number; Second: No key inputs in MapLike[{}]",
            nbt::snbt(&tag)
        ));
    }
    Ok(value)
}

fn lookup_provider_json(text: &str, float: bool) -> Result<(&'static str, String), String> {
    let kind = if float { 'f' } else { 'i' };
    let registry = if float {
        "minecraft:context_float_provider"
    } else {
        "minecraft:context_int_provider"
    };
    let id = identifier(text)?;
    let (_, _, json) = PROVIDERS
        .iter()
        .find(|(k, name, _)| *k == kind && *name == id)
        .ok_or_else(|| format!("Can't find element '{id}' in registry '{registry}'"))?;
    Ok((json, id))
}

fn tag_to_json(tag: &Tag) -> Value {
    match tag {
        Tag::Byte(v) => Value::from(*v),
        Tag::Short(v) => Value::from(*v),
        Tag::Int(v) => Value::from(*v),
        Tag::Long(v) => Value::from(*v),
        Tag::Float(v) => serde_json::Number::from_f64(f64::from(*v)).map_or(Value::Null, Value::Number),
        Tag::Double(v) => serde_json::Number::from_f64(*v).map_or(Value::Null, Value::Number),
        Tag::String(s) => Value::String(s.clone()),
        Tag::List(list) => Value::Array(list.iter().map(tag_to_json).collect()),
        Tag::Compound(c) => Value::Object(c.0.iter().map(|(k, v)| (k.clone(), tag_to_json(v))).collect()),
        _ => Value::Null,
    }
}

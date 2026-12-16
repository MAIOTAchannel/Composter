//! Data pack functions: loading `data/<ns>/function/**.mcfunction` and `tags/function` from the
//! world's `datapacks/` directory, macro expansion (`$(name)`), and a frame-stack executor, so
//! tail-recursive functions run in a loop instead of on the Rust stack (the vanilla
//! `ExecutionContext` queue). The `/function`, `/schedule`, `/reload` and `/datapack` commands
//! are in `commands/function.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use composter_nbt::{Compound, Tag};

pub(in crate::game) mod zip;

use super::Game;
use super::commands::selector::Exec;
use crate::extension::CommandSource;

/// Nested `execute run function` calls the Rust stack allows (direct `function` lines inside a
/// function are not nested, they are frames).
const MAX_NESTED_CALLS: u32 = 96;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::game) enum Piece {
    Text(String),
    Var(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::game) enum FLine {
    Plain(String),
    Macro(Vec<Piece>),
}

#[derive(Debug, PartialEq)]
pub(in crate::game) struct Function {
    pub lines: Vec<FLine>,
    /// The line of the file each entry of `lines` ended on (1-based), for load errors.
    pub numbers: Vec<usize>,
}

impl Function {
    pub fn is_macro(&self) -> bool {
        self.lines.iter().any(|l| matches!(l, FLine::Macro(_)))
    }

    /// `CommandFunction.instantiate`: the command lines, with macro variables substituted.
    pub fn instantiate(&self, id: &str, args: Option<&Compound>) -> Result<Vec<String>, String> {
        let mut out = Vec::with_capacity(self.lines.len());
        if self.is_macro() && args.is_none() {
            return Err(format!("Missing arguments to function {id}"));
        }
        for line in &self.lines {
            match line {
                FLine::Plain(text) => out.push(text.clone()),
                FLine::Macro(pieces) => {
                    let mut text = String::new();
                    for piece in pieces {
                        match piece {
                            Piece::Text(t) => text.push_str(t),
                            Piece::Var(name) => {
                                let value = args.and_then(|a| a.get(name)).ok_or_else(|| {
                                    format!("Missing argument {name} to function {id}")
                                })?;
                                text.push_str(&macro_value(value));
                            }
                        }
                    }
                    out.push(text);
                }
            }
        }
        Ok(out)
    }
}

/// `MacroFunction.stringify`: numbers without a suffix, strings raw, the rest as SNBT.
fn macro_value(tag: &Tag) -> String {
    match tag {
        Tag::Byte(v) => v.to_string(),
        Tag::Short(v) => v.to_string(),
        Tag::Int(v) => v.to_string(),
        Tag::Long(v) => v.to_string(),
        Tag::Float(v) => decimal(f64::from(*v)),
        Tag::Double(v) => decimal(*v),
        Tag::String(s) => s.clone(),
        other => super::commands::nbt::snbt(other),
    }
}

/// `DecimalFormat("#")` with up to 15 fraction digits.
fn decimal(v: f64) -> String {
    if !v.is_finite() {
        return if v.is_nan() {
            "NaN".into()
        } else if v > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    let text = format!("{v:.15}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-" {
        "0".into()
    } else if text == "-0" {
        "-0".into()
    } else {
        text.to_owned()
    }
}

/// `StringTemplate.fromString`.
fn parse_template(text: &str) -> Result<Vec<Piece>, String> {
    let mut pieces = Vec::new();
    let mut literal = String::new();
    let mut rest = text;
    let mut any = false;
    while let Some(at) = rest.find("$(") {
        literal.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        let end = after.find(')').ok_or("Unterminated macro variable")?;
        let name = &after[..end];
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("Invalid macro variable name".into());
        }
        if !literal.is_empty() {
            pieces.push(Piece::Text(std::mem::take(&mut literal)));
        }
        pieces.push(Piece::Var(name.to_owned()));
        any = true;
        rest = &after[end + 1..];
    }
    if !any {
        return Err("No variables in macro".into());
    }
    literal.push_str(rest);
    if !literal.is_empty() {
        pieces.push(Piece::Text(literal));
    }
    Ok(pieces)
}

/// `FunctionBuilder`: trims lines, joins `\` continuations, skips blanks and comments.
pub(in crate::game) fn parse_function(text: &str) -> Result<Function, String> {
    let mut lines = Vec::new();
    let mut numbers = Vec::new();
    let mut pending = String::new();
    let mut continuing = false;
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if let Some(head) = line.strip_suffix('\\') {
            pending.push_str(head);
            continuing = true;
            continue;
        }
        let full = if continuing {
            continuing = false;
            let mut joined = std::mem::take(&mut pending);
            joined.push_str(line);
            joined
        } else {
            line.to_owned()
        };
        let full = full.trim();
        if full.is_empty() || full.starts_with('#') {
            continue;
        }
        if let Some(command) = full.strip_prefix('$') {
            let pieces = parse_template(command).map_err(|e| format!("Line {}: {e}", n + 1))?;
            lines.push(FLine::Macro(pieces));
            numbers.push(n + 1);
        } else if full.starts_with('/') {
            return Err(format!(
                "Line {}: Unknown or invalid command '{full}' (did you mean '{}'? Do not use a preceding forwards slash.)",
                n + 1,
                full.trim_start_matches('/')
            ));
        } else {
            lines.push(FLine::Plain(full.to_owned()));
            numbers.push(n + 1);
        }
    }
    if continuing {
        return Err("Line continuation at end of file".into());
    }
    Ok(Function { lines, numbers })
}

/// One data pack: the built-in `vanilla` pack or a world pack directory.
#[derive(Clone, Debug)]
pub(in crate::game) struct Pack {
    pub id: String,
    /// The pack's folder, or its `.zip` file (see `zip`); `None` for the built-in pack.
    pub dir: Option<PathBuf>,
    /// `dir` is a zip archive (`FilePackResources`) and not a folder.
    pub zip: bool,
    pub enabled: bool,
}

impl Pack {
    /// The bytes of `pack.mcmeta`, from the folder or the archive.
    pub fn meta_text(&self) -> String {
        let Some(dir) = &self.dir else {
            return String::new();
        };
        let bytes = if self.zip {
            zip::read_entries(dir, |name| name == "pack.mcmeta", true)
                .ok()
                .and_then(|mut found| found.files.pop())
                .map(|(_, bytes)| bytes)
        } else {
            std::fs::read(dir.join("pack.mcmeta")).ok()
        };
        String::from_utf8(bytes.unwrap_or_default()).unwrap_or_default()
    }

    /// The files of the pack the function loader reads: `data/<ns>/function/**.mcfunction`,
    /// `data/<ns>/tags/function/**.json` and `data/<ns>/advancement/**.json`, as
    /// (path inside the pack, bytes), sorted by path.
    fn data_files(&self, errors: &mut Vec<String>) -> Vec<(String, Vec<u8>)> {
        let Some(dir) = &self.dir else {
            return Vec::new();
        };
        let mut out = if self.zip {
            match zip::read_entries(dir, is_wanted, false) {
                Ok(found) => {
                    errors.extend(found.problems.into_iter().map(|p| format!("Failed to read {p} (data pack {})", self.id)));
                    found.files
                }
                Err(e) => {
                    errors.push(format!("Failed to read data pack {}: {e}", self.id));
                    Vec::new()
                }
            }
        } else {
            let mut paths = Vec::new();
            walk(&dir.join("data"), "data/", 0, &mut paths);
            let mut files = Vec::new();
            for (rel, path) in paths.into_iter().filter(|(rel, _)| is_wanted(rel)) {
                match std::fs::read(&path) {
                    Ok(bytes) => files.push((rel, bytes)),
                    Err(e) => errors.push(format!("Failed to read {rel} in {}: {e}", self.id)),
                }
            }
            files
        };
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

/// `Identifier.isValidNamespace` and `isValidPath`: lower case letters, digits, `_`, `-`, `.` (and
/// `/` in a path).
fn valid_location(namespace: &str, path: &str) -> bool {
    let ok = |c: char, slash: bool| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.') || (slash && c == '/');
    !namespace.is_empty()
        && namespace.chars().all(|c| ok(c, false))
        && !path.is_empty()
        && path.chars().all(|c| ok(c, true))
}

/// `data/<ns>/function/...mcfunction`, `data/<ns>/tags/function/...json`, `data/<ns>/advancement/...json`.
fn is_wanted(path: &str) -> bool {
    let mut parts = path.split('/');
    let (Some("data"), Some(ns), Some(kind)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if ns.is_empty() {
        return false;
    }
    match kind {
        "function" => path.ends_with(".mcfunction"),
        "advancement" => path.ends_with(".json"),
        "tags" => path.starts_with(&format!("data/{ns}/tags/function/")) && path.ends_with(".json"),
        _ => false,
    }
}

/// Folders nested deeper than this are not followed (a link loop would never end).
const MAX_DEPTH: usize = 32;

/// Every file below `dir`, as (`prefix` + relative path, full path). Links to folders are not
/// followed.
fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            walk(&path, &format!("{prefix}{name}/"), depth + 1, out);
        } else if kind.is_file() {
            out.push((format!("{prefix}{name}"), path));
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::game) struct Scheduled {
    pub due: u64,
    /// The event id (`TimerQueue.Event.id`): `minecraft:name` for a function, `#minecraft:name`
    /// for a tag. `/schedule clear` and `replace` match it.
    pub key: String,
    /// What runs (`FunctionCallback` / `FunctionTagCallback`), spelled like `key`.
    pub callback: String,
}

#[derive(Default)]
pub(in crate::game) struct Functions {
    pub dir: Option<PathBuf>,
    pub packs: Vec<Pack>,
    /// The saved pack selection of the world (`level.dat`), applied by the next [`Functions::load`].
    pub selection: Option<composter_world::persist::DataPackSelection>,
    pub functions: BTreeMap<String, Arc<Function>>,
    /// Raw tag entries (`#tag` references kept), by tag id.
    pub tags: BTreeMap<String, Vec<String>>,
    pub scheduled: Vec<Scheduled>,
    /// Advancements of the world's data packs and of plugins, by full id (namespace:path).
    pub custom_advancements: BTreeMap<String, Arc<serde_json::Value>>,
    /// Problems found by the last load, one per rejected file.
    pub errors: Vec<String>,
    /// `execute run function` nesting.
    pub nested: u32,
    /// Commands left in this execution (`max_command_sequence_length`); `None` outside one.
    pub quota: Option<u32>,
    pub executed: u32,
    /// Frames queued by `execute run function` while a line runs; they run before the next line.
    pub pending: Vec<Frame>,
}

impl Functions {
    pub fn set_dir(&mut self, dir: Option<PathBuf>) {
        self.dir = dir;
        self.load();
    }

    /// Adds a function directly (tests).
    #[cfg(test)]
    pub fn insert(&mut self, id: &str, text: &str) -> Result<(), String> {
        let f = parse_function(text)?;
        self.functions.insert(id.to_owned(), Arc::new(f));
        Ok(())
    }

    /// Adds or extends a tag directly (tests).
    #[cfg(test)]
    pub fn insert_tag(&mut self, id: &str, values: &[&str], replace: bool) {
        let entry = self.tags.entry(id.to_owned()).or_default();
        if replace {
            entry.clear();
        }
        entry.extend(values.iter().map(|v| (*v).to_owned()));
    }

    /// The function ids of a tag, `#` references followed (each tag once).
    pub fn resolve_tag(&self, id: &str) -> Option<Vec<String>> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        self.tags.get(id)?;
        self.expand_tag(id, &mut seen, &mut out);
        Some(out)
    }

    fn expand_tag(&self, id: &str, seen: &mut BTreeSet<String>, out: &mut Vec<String>) {
        if !seen.insert(id.to_owned()) {
            return;
        }
        for value in self.tags.get(id).into_iter().flatten() {
            match value.strip_prefix('#') {
                Some(inner) => self.expand_tag(inner, seen, out),
                None if self.functions.contains_key(value) => out.push(value.clone()),
                None => {}
            }
        }
    }

    /// Scans the world's `datapacks/` directory again; enabled flags of known packs are kept.
    pub fn load(&mut self) {
        self.errors.clear();
        let mut old: BTreeMap<String, bool> = self
            .packs
            .iter()
            .map(|p| (p.id.clone(), p.enabled))
            .collect();
        let mut order: Vec<String> = self.packs.iter().map(|p| p.id.clone()).collect();
        // A saved selection decides what is on and in which order; packs it does not mention are
        // new, and a new pack is loaded ("Found new data pack ... loading it automatically").
        if let Some(saved) = self.selection.take() {
            old.clear();
            for id in &saved.disabled {
                old.insert(id.clone(), false);
            }
            for id in &saved.enabled {
                old.insert(id.clone(), true);
            }
            order = saved.enabled;
        }
        let mut packs = vec![Pack {
            id: "vanilla".into(),
            dir: None,
            zip: false,
            enabled: true,
        }];
        let mut found: Vec<Pack> = Vec::new();
        if let Some(dir) = &self.dir
            && let Ok(read) = std::fs::read_dir(dir)
        {
            for entry in read.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                // `FolderRepositorySource`: a folder with a `pack.mcmeta`, or a `.zip` file with
                // one at its root.
                let zip = path.is_file() && name.to_ascii_lowercase().ends_with(".zip");
                let valid = if zip {
                    match zip::read_entries(&path, |entry| entry == "pack.mcmeta", true) {
                        Ok(found) => !found.files.is_empty(),
                        Err(e) => {
                            self.errors.push(format!("Failed to read data pack file/{name}: {e}"));
                            false
                        }
                    }
                } else {
                    path.is_dir() && path.join("pack.mcmeta").is_file()
                };
                if valid {
                    let id = format!("file/{name}");
                    let enabled = old.get(&id).copied().unwrap_or(true);
                    found.push(Pack {
                        id,
                        dir: Some(path),
                        zip,
                        enabled,
                    });
                }
            }
        }
        found.sort_by(|a, b| {
            let pos = |p: &Pack| order.iter().position(|o| *o == p.id).unwrap_or(usize::MAX);
            pos(a).cmp(&pos(b)).then_with(|| a.id.cmp(&b.id))
        });
        packs.extend(found);
        self.packs = packs;
        self.functions.clear();
        self.tags.clear();
        if self.dir.is_some() {
            self.custom_advancements.clear();
        }
        let enabled: Vec<Pack> = self
            .packs
            .iter()
            .filter(|p| p.enabled && p.dir.is_some())
            .cloned()
            .collect();
        for pack in enabled {
            self.load_pack(&pack);
        }
    }

    fn load_pack(&mut self, pack: &Pack) {
        let mut problems = Vec::new();
        let files = pack.data_files(&mut problems);
        self.errors.extend(problems);
        let mut namespaces: Vec<&str> = files
            .iter()
            .filter_map(|(path, _)| path.split('/').nth(1))
            .collect();
        namespaces.dedup();
        for name in namespaces {
            let under = |kind: &str, ext: &str| -> Vec<(String, &[u8])> {
                let prefix = format!("data/{name}/{kind}/");
                let suffix = format!(".{ext}");
                files
                    .iter()
                    .filter_map(|(path, bytes)| {
                        let rel = path.strip_prefix(&prefix)?.strip_suffix(&suffix)?;
                        Some((rel.to_owned(), bytes.as_slice()))
                    })
                    .collect()
            };
            for (rel, bytes) in under("function", "mcfunction") {
                if !valid_location(name, &rel) {
                    self.errors.push(format!("Invalid path in pack: {name}:{rel}, ignoring"));
                    continue;
                }
                let id = format!("{name}:{rel}");
                match String::from_utf8(bytes.to_vec())
                    .map_err(|e| e.to_string())
                    .and_then(|t| parse_function(&t))
                {
                    Ok(f) => {
                        self.functions.insert(id, Arc::new(f));
                    }
                    Err(e) => self
                        .errors
                        .push(format!("Failed to load function {id}: {e}")),
                }
            }
            for (rel, bytes) in under("advancement", "json") {
                if !valid_location(name, &rel) {
                    self.errors.push(format!("Invalid path in pack: {name}:{rel}, ignoring"));
                    continue;
                }
                let id = format!("{name}:{rel}");
                if composter_data::datapack::advancement(&id).is_some() {
                    continue;
                }
                let parsed = std::str::from_utf8(bytes)
                    .map_err(|e| e.to_string())
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(t).map_err(|e| e.to_string()));
                match parsed {
                    Ok(json) if json["criteria"].is_object() => {
                        self.custom_advancements.insert(id, Arc::new(json));
                    }
                    Ok(_) => self.errors.push(format!("Failed to load advancement {id}: no criteria")),
                    Err(e) => self.errors.push(format!("Failed to load advancement {id}: {e}")),
                }
            }
            for (rel, bytes) in under("tags/function", "json") {
                if !valid_location(name, &rel) {
                    self.errors.push(format!("Invalid path in pack: {name}:{rel}, ignoring"));
                    continue;
                }
                let id = format!("{name}:{rel}");
                let parsed = std::str::from_utf8(bytes)
                    .map_err(|e| e.to_string())
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(t).map_err(|e| e.to_string()));
                match parsed {
                    Ok(json) => {
                        let entry = self.tags.entry(id).or_default();
                        if json["replace"].as_bool().unwrap_or(false) {
                            entry.clear();
                        }
                        for value in json["values"].as_array().into_iter().flatten() {
                            let text = value.as_str().or_else(|| value["id"].as_str());
                            if let Some(text) = text {
                                entry.push(text.to_owned());
                            }
                        }
                    }
                    Err(e) => self.errors.push(format!("Failed to load tag {id}: {e}")),
                }
            }
        }
    }
}

pub(in crate::game) fn namespaced(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

pub(in crate::game) struct Frame {
    lines: Vec<String>,
    next: usize,
    /// The source the lines run with: who, where, at which permission.
    exec: Exec,
}

impl Game {
    /// Reads the data packs again and checks every function the way the vanilla loader does.
    pub(in crate::game) fn load_packs(&mut self) {
        self.funcs.load();
        self.validate_functions();
    }

    /// `CommandFunction.fromLines`: every command line is parsed when the function loads, and a
    /// function with a line that does not parse is reported and left out. Macro lines are only
    /// parsed when the macro runs.
    fn validate_functions(&mut self) {
        let mut rejected = Vec::new();
        for (id, function) in &self.funcs.functions {
            for (line, number) in function.lines.iter().zip(&function.numbers) {
                let FLine::Plain(text) = line else {
                    continue;
                };
                if let Err(message) = self.check_function_line(text) {
                    rejected.push((
                        id.clone(),
                        format!("Failed to load function {id}: Whilst parsing command on line {number}: {message}"),
                    ));
                    break;
                }
            }
        }
        for (id, error) in rejected {
            self.funcs.functions.remove(&id);
            self.funcs.errors.push(error);
        }
    }

    /// The dispatcher's verdict on one function line, as `CommandSyntaxException.getMessage`.
    pub(in crate::game) fn check_function_line(&self, line: &str) -> Result<(), String> {
        let tree = composter_data::command_tree::command_tree();
        let name = line.split_whitespace().next().unwrap_or("");
        let lowered = name.to_ascii_lowercase();
        let known = tree.command(name);
        let mut failure = None;
        if let Some(node) = known {
            // The functions' own permission level (`function-permission-level`).
            if tree.nodes[node].level > self.config.function_permission_level {
                failure = Some((super::commands::syntax::INCOMPLETE.to_owned(), 0));
            } else if let Err(f) = super::commands::syntax::check(line) {
                failure = Some((f.message, f.cursor));
            }
        } else if !self.extension_commands.iter().any(|c| c.name.eq_ignore_ascii_case(&lowered))
            && !super::commands::is_core_command(&lowered)
        {
            failure = Some((super::commands::syntax::INCOMPLETE.to_owned(), 0));
        }
        match failure {
            None => Ok(()),
            Some((message, cursor)) => {
                let cursor = cursor.min(line.len());
                let cursor = (0..=cursor).rev().find(|&i| line.is_char_boundary(i)).unwrap_or(0);
                let before: Vec<char> = line[..cursor].chars().collect();
                let mut context = String::new();
                if before.len() > 10 {
                    context.push_str("...");
                }
                context.extend(&before[before.len().saturating_sub(10)..]);
                context.push_str("<--[HERE]");
                Err(format!("{message} at position {cursor}: {context}"))
            }
        }
    }

    /// The saved form of the scheduled events, written with the level data at autosave, `save-all`
    /// and shutdown like the vanilla `setDirty` (`TimerQueue.pack`: by time, then by order made).
    pub(in crate::game) fn packed_scheduled_events(&self) -> Vec<composter_world::persist::ScheduledEvent> {
        let mut events: Vec<(usize, &Scheduled)> = self.funcs.scheduled.iter().enumerate().collect();
        events.sort_by_key(|(order, s)| (s.due, *order));
        events
            .into_iter()
            .map(|(_, s)| {
                let (tag, id) = match s.callback.strip_prefix('#') {
                    Some(tag) => (true, tag),
                    None => (false, s.callback.as_str()),
                };
                composter_world::persist::ScheduledEvent {
                    trigger_time: s.due as i64,
                    id: s.key.clone(),
                    tag,
                    callback_id: id.to_owned(),
                }
            })
            .collect()
    }

    /// The pack selection `level.dat` keeps: enabled packs in load order, then the disabled ones.
    pub(in crate::game) fn packed_datapacks(&self) -> composter_world::persist::DataPackSelection {
        let ids = |on: bool| {
            self.funcs
                .packs
                .iter()
                .filter(|p| p.enabled == on)
                .map(|p| p.id.clone())
                .collect()
        };
        composter_world::persist::DataPackSelection {
            enabled: ids(true),
            disabled: ids(false),
        }
    }

    /// Takes the pack selection of a loaded world. The world data is read at startup before the
    /// `datapacks/` folder is scanned, which then applies it; once the folder is known the packs
    /// are reloaded right away.
    pub(in crate::game) fn restore_datapacks(&mut self, saved: &composter_world::persist::DataPackSelection) {
        self.funcs.selection = Some(saved.clone());
        if self.funcs.dir.is_some() {
            self.reload_datapacks();
        }
    }

    /// `initial-enabled-packs` and `initial-disabled-packs`: the selection of a world that has none
    /// saved. Packs the lists do not mention are found as new and load, as for any world.
    pub(in crate::game) fn restore_initial_datapacks(&mut self) {
        let selection = composter_world::persist::DataPackSelection {
            enabled: self.config.initial_enabled_packs.clone(),
            disabled: self.config.initial_disabled_packs.clone(),
        };
        self.restore_datapacks(&selection);
    }

    /// Takes the events of a loaded world.
    pub(in crate::game) fn restore_scheduled_events(&mut self, events: &[composter_world::persist::ScheduledEvent]) {
        self.funcs.scheduled.clear();
        for event in events {
            let due = event.trigger_time.max(0) as u64;
            if self.funcs.scheduled.iter().any(|s| s.key == event.id && s.due == due) {
                continue;
            }
            let callback = if event.tag { format!("#{}", event.callback_id) } else { event.callback_id.clone() };
            self.funcs.scheduled.push(Scheduled { due, key: event.id.clone(), callback });
        }
    }

    /// Runs the function `id` for `source`: `Ok(Some((value, success)))` when it ended with
    /// `/return`, `Ok(None)` when it just ran out of lines.
    pub(in crate::game) fn call_function(
        &mut self,
        source: CommandSource,
        id: &str,
        args: Option<&Compound>,
    ) -> Result<Option<(i32, bool)>, String> {
        let mut exec: Exec = self.ctx(source);
        exec.op = true;
        exec.level = exec.level.max(self.config.function_permission_level.clamp(0, 4));
        let frame = self.function_frame(id, args, exec.clone())?;
        if self.funcs.nested >= MAX_NESTED_CALLS {
            return Err("Too many nested function calls".into());
        }
        let root = self.funcs.quota.is_none();
        if root {
            let limit = self
                .world
                .rules
                .int(composter_world::gamerules::Rule::MaxCommandSequenceLength)
                .max(1) as u32;
            self.funcs.quota = Some(limit);
            self.funcs.executed = 0;
        }
        self.funcs.nested += 1;
        self.cmd.silent += 1;
        let previous = self.exec.replace(exec);
        let saved = (self.cmd.result, self.cmd.success, self.cmd.ret.take());
        let saved_pending = std::mem::take(&mut self.funcs.pending);
        let result = self.run_frames(source, frame);
        self.funcs.pending = saved_pending;
        self.cmd.ret = saved.2;
        self.cmd.result = saved.0;
        self.cmd.success = saved.1;
        self.exec = previous;
        self.cmd.silent -= 1;
        self.funcs.nested -= 1;
        if root {
            self.funcs.quota = None;
        }
        Ok(result)
    }

    fn function_frame(
        &self,
        id: &str,
        args: Option<&Compound>,
        exec: Exec,
    ) -> Result<Frame, String> {
        let id = namespaced(id);
        let function = self
            .funcs
            .functions
            .get(&id)
            .ok_or_else(|| format!("Unknown function {id}"))?;
        let lines = function.instantiate(&id, args).map_err(|e| {
            if e.starts_with("Missing argument") {
                format!("Failed to instantiate function {id}: {e}")
            } else {
                e
            }
        })?;
        Ok(Frame {
            lines,
            next: 0,
            exec,
        })
    }

    fn run_frames(&mut self, source: CommandSource, first: Frame) -> Option<(i32, bool)> {
        let mut stack = vec![first];
        let mut returned = None;
        while let Some(frame) = stack.last_mut() {
            let Some(line) = frame.lines.get(frame.next).cloned() else {
                stack.pop();
                continue;
            };
            frame.next += 1;
            self.exec = Some(frame.exec.clone());
            let left = self.funcs.quota.unwrap_or(0);
            if left == 0 {
                let n = self.funcs.executed;
                let text =
                    format!("Command execution stopped due to limit (executed {n} commands)");
                self.funcs.quota = Some(0);
                self.reply_unsilenced(source, text);
                break;
            }
            self.funcs.quota = Some(left - 1);
            self.funcs.executed += 1;
            self.cmd.ret = None;
            let (word, rest) = super::commands::split_first_token(&line).unwrap_or(("", ""));
            if word == "function" {
                match self.push_function_line(source, rest) {
                    Ok(frames) => stack.extend(frames),
                    Err(e) => self.fail(source, e),
                }
            } else {
                self.cmd.result = 0;
                self.cmd.success = false;
                self.run_core_command_in(source, &line);
            }
            if let Some(value) = self.cmd.ret.take() {
                stack.pop();
                if stack.is_empty() {
                    returned = Some(value);
                }
            }
            let queued = std::mem::take(&mut self.funcs.pending);
            stack.extend(queued.into_iter().rev());
        }
        returned
    }

    /// The frames a `function <id|#tag> [args]` line queues (the first to run is last).
    fn push_function_line(
        &mut self,
        source: CommandSource,
        rest: &str,
    ) -> Result<Vec<Frame>, String> {
        let (ids, args, _) = self.parse_function_call(source, rest)?;
        let mut exec = self.ctx(source);
        exec.op = true;
        exec.level = exec.level.max(self.config.function_permission_level.clamp(0, 4));
        let mut frames = Vec::new();
        for id in ids.iter().rev() {
            frames.push(self.function_frame(id, args.as_ref(), exec.clone())?);
        }
        Ok(frames)
    }

    /// `execute run function ...` inside a running function: the frames are queued and run once
    /// the line is done, so a function that calls itself loops instead of nesting.
    pub(in crate::game) fn queue_function(
        &mut self,
        source: CommandSource,
        rest: &str,
    ) -> Result<(), String> {
        let frames = self.push_function_line(source, rest)?;
        // `push_function_line` returns the first-to-run last; pending is first-to-run first.
        self.funcs.pending.extend(frames.into_iter().rev());
        Ok(())
    }

    /// Reports through the silenced output (the stop message reaches the issuer in vanilla).
    fn reply_unsilenced(&mut self, source: CommandSource, text: String) {
        let silent = std::mem::take(&mut self.cmd.silent);
        self.reply(source, text);
        self.cmd.silent = silent;
    }

    /// `#minecraft:load`: run on startup and by `/reload`.
    pub(in crate::game) fn run_load_functions(&mut self) {
        self.run_tag_functions("minecraft:load");
    }

    pub(in crate::game) fn run_tag_functions(&mut self, tag: &str) {
        for id in self.funcs.resolve_tag(tag).unwrap_or_default() {
            self.cmd.result = 0;
            if let Err(e) = self.call_function(CommandSource::Console, &id, None) {
                tracing::warn!(function = %id, "function failed: {e}");
            }
        }
    }

    /// `#minecraft:tick` and the `/schedule`d functions that are due.
    pub(in crate::game) fn tick_functions(&mut self) {
        if self.funcs.packs.is_empty()
            && self.funcs.scheduled.is_empty()
            && self.funcs.functions.is_empty()
        {
            return;
        }
        let now = self.world.age;
        let mut due = Vec::new();
        self.funcs.scheduled.retain(|s| {
            if s.due <= now {
                due.push(s.clone());
                false
            } else {
                true
            }
        });
        due.sort_by_key(|s| s.due);
        for s in due {
            let ids = match s.callback.strip_prefix('#') {
                Some(tag) => self.funcs.resolve_tag(tag).unwrap_or_default(),
                None => vec![s.callback.clone()],
            };
            for id in ids {
                if let Err(e) = self.call_function(CommandSource::Console, &id, None) {
                    tracing::warn!(function = %id, "scheduled function failed: {e}");
                }
            }
        }
        self.run_tag_functions("minecraft:tick");
    }

    /// Runs the `function` reward of an advancement for the player.
    pub(in crate::game) fn run_reward_function(&mut self, i: usize, id: &str) {
        let uuid = self.players[i].profile.uuid;
        let id = namespaced(id);
        if let Err(e) = self.call_function(CommandSource::Player(uuid), &id, None) {
            tracing::warn!(function = %id, "reward function failed: {e}");
        }
    }
}

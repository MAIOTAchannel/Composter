//! `/function`, `/schedule`, `/reload` and `/datapack` (the loader and executor are in
//! `game/functions.rs`).

use composter_nbt::{Compound, Tag};

use super::nbt;
use crate::session::ViewUpdate;
use super::{CommandSource, Game, split_first_token};
use crate::game::functions::{Pack, Scheduled, namespaced};

const INCOMPLETE: &str = "Unknown or incomplete command, see below for error";
const INCORRECT: &str = "Incorrect argument for command";

fn pack_label(pack: &Pack) -> String {
    let source = if pack.dir.is_some() {
        "world"
    } else {
        "built-in"
    };
    format!("[{} ({source})]", pack.id)
}

impl Game {
    /// The functions a `<id|#tag> [<compound> | with <target> [path]]` argument list names:
    /// the ids, the macro arguments and the name for messages.
    pub(in crate::game) fn parse_function_call(
        &mut self,
        source: CommandSource,
        rest: &str,
    ) -> Result<(Vec<String>, Option<Compound>, String), String> {
        let (name, after) = split_first_token(rest).ok_or_else(|| INCOMPLETE.to_owned())?;
        let (ids, label) = match name.strip_prefix('#') {
            Some(tag) => {
                let tag = namespaced(tag);
                let ids = self.funcs.resolve_tag(&tag).unwrap_or_default();
                // FunctionArgument resolves an unknown tag to an empty collection;
                // /function rejects it before evaluating any macro data source.
                if ids.is_empty() {
                    return Err(format!("Can't find any functions for name {tag}"));
                }
                (ids, format!("#{tag}"))
            }
            None => {
                let id = namespaced(name);
                if !self.funcs.functions.contains_key(&id) {
                    return Err(format!("Unknown function {id}"));
                }
                (vec![id.clone()], id)
            }
        };
        let args = if after.is_empty() {
            None
        } else if after.starts_with('{') {
            Some(nbt::parse_compound(after)?)
        } else if let Some(target) = after.strip_prefix("with ") {
            let (target, tail) = self.parse_data_target(source, target)?;
            let data = self.read_data(&target)?;
            if tail.trim().is_empty() {
                Some(data)
            } else {
                let path = nbt::Path::parse(tail.trim())?;
                let found = nbt::get(&Tag::Compound(data), &path.nodes);
                match found.as_slice() {
                    [] => return Err(format!("Found no elements matching {}", path.text())),
                    [Tag::Compound(c)] => Some(c.clone()),
                    [other, ..] => {
                        return Err(format!(
                            "Invalid argument type: {}. Expected Compound",
                            nbt::type_name(other)
                        ));
                    }
                }
            }
        } else {
            return Err(INCORRECT.to_owned());
        };
        Ok((ids, args, label))
    }

    pub(in crate::game) fn cmd_function(&mut self, source: CommandSource, rest: &str) {
        let (ids, args, label) = match self.parse_function_call(source, rest) {
            Ok(v) => v,
            Err(e) => return self.fail(source, e),
        };
        if ids.is_empty() {
            return self.fail(source, format!("Can't find any functions for name {label}"));
        }
        let text = if ids.len() == 1 {
            format!("Running function {}", ids[0])
        } else {
            format!("Running functions {}", ids.join(", "))
        };
        self.reply_success(source, text, true);
        let (mut sum, mut any) = (0i32, false);
        for id in &ids {
            match self.call_function(source, id, args.as_ref()) {
                Ok(Some((value, true))) => {
                    sum = sum.wrapping_add(value);
                    any = true;
                    self.reply_success(source, format!("Function {id} returned {value}"), false);
                }
                Ok(_) => {}
                Err(e) => return self.fail(source, e),
            }
        }
        self.finish(sum, any);
    }

    pub(in crate::game) fn cmd_schedule(&mut self, source: CommandSource, rest: &str) {
        let Some((word, tail)) = split_first_token(rest) else {
            return self.fail(source, INCOMPLETE);
        };
        match word {
            "clear" => {
                let Some((name, extra)) = split_first_token(tail) else {
                    return self.fail(source, INCOMPLETE);
                };
                if !extra.is_empty() {
                    return self.fail(source, INCORRECT);
                }
                let key = namespaced(name.strip_prefix('#').unwrap_or(name));
                let key = if name.starts_with('#') {
                    format!("#{key}")
                } else {
                    key
                };
                let before = self.funcs.scheduled.len();
                self.funcs.scheduled.retain(|s| s.key != key);
                let removed = (before - self.funcs.scheduled.len()) as i32;
                if removed == 0 {
                    return self.fail(source, format!("No schedules with ID {key}"));
                }
                self.reply_success(
                    source,
                    format!("Removed {removed} schedule(s) with ID {key}"),
                    true,
                );
                self.finish(removed, true);
            }
            "function" => self.schedule_function(source, tail),
            _ => self.fail(source, INCORRECT),
        }
    }

    fn schedule_function(&mut self, source: CommandSource, rest: &str) {
        let Some((name, tail)) = split_first_token(rest) else {
            return self.fail(source, INCOMPLETE);
        };
        let Some((time, mode)) = split_first_token(tail) else {
            return self.fail(source, INCOMPLETE);
        };
        let replace = match mode {
            "" | "replace" => true,
            "append" => false,
            _ => return self.fail(source, INCORRECT),
        };
        // A tag callback captures its identifier, not the current set of
        // functions. It may be defined (or replaced) before the timer fires.
        let is_tag = name.starts_with('#');
        let label = if let Some(tag) = name.strip_prefix('#') {
            format!("#{}", namespaced(tag))
        } else {
            let id = namespaced(name);
            if !self.funcs.functions.contains_key(&id) {
                return self.fail(source, format!("Unknown function {id}"));
            }
            id
        };
        let delay = match super::tick_cmd::parse_time(time, 0) {
            Ok(t) => t,
            Err(e) => return self.fail(source, e),
        };
        if delay == 0 {
            return self.fail(source, "Can't schedule for current tick");
        }
        if !is_tag
            && self
                .funcs
                .functions
                .get(&label)
                .is_some_and(|f| f.is_macro())
        {
            return self.fail(source, "Can't schedule a macro");
        }
        let due = self.world.age + delay as u64;
        let key = label.clone();
        if replace {
            self.funcs.scheduled.retain(|s| s.key != key);
        }
        // `TimerQueue.schedule`: the same id at the same time is kept once.
        if !self.funcs.scheduled.iter().any(|s| s.key == key && s.due == due) {
            self.funcs.scheduled.push(Scheduled { due, callback: key.clone(), key });
        }
        let kind = if is_tag { "tag" } else { "function" };
        let shown = label.trim_start_matches('#');
        self.reply_success(
            source,
            format!("Scheduled {kind} '{shown}' in {delay} tick(s) at gametime {due}"),
            true,
        );
        self.finish((due % i32::MAX as u64) as i32, true);
    }

    pub(in crate::game) fn cmd_reload(&mut self, source: CommandSource) {
        self.reload_datapacks();
        // `PlayerList.reloadResources`: every client gets the tags again.
        for player in &mut self.players {
            player.send(ViewUpdate::TagsReloaded);
        }
        self.reply_success(source, "Reloading!".to_owned(), true);
        self.finish(1, true);
    }

    /// Reads the data packs again and runs `#minecraft:load`.
    pub(in crate::game) fn reload_datapacks(&mut self) {
        self.load_packs();
        for error in self.funcs.errors.clone() {
            tracing::warn!("{error}");
        }
        self.run_load_functions();
    }

    pub(in crate::game) fn cmd_datapack(&mut self, source: CommandSource, rest: &str) {
        let Some((word, tail)) = split_first_token(rest) else {
            return self.fail(source, INCOMPLETE);
        };
        match word {
            "list" => {
                let which = tail.trim();
                if !matches!(which, "" | "enabled" | "available") {
                    return self.fail(source, INCORRECT);
                }
                if which != "available" {
                    self.datapack_list(source, true);
                }
                if which != "enabled" {
                    self.datapack_list(source, false);
                }
            }
            "enable" | "disable" => {
                let Some((name, place)) = split_first_token(tail) else {
                    return self.fail(source, INCOMPLETE);
                };
                let name = name.trim_matches('"');
                let enable = word == "enable";
                let Some(at) = self.funcs.packs.iter().position(|p| p.id == name) else {
                    return self.fail(source, format!("Unknown data pack '{name}'"));
                };
                let pack = &self.funcs.packs[at];
                if enable == pack.enabled {
                    let state = if enable {
                        "already enabled"
                    } else {
                        "not enabled"
                    };
                    return self.fail(source, format!("Pack '{name}' is {state}!"));
                }
                if !enable && pack.dir.is_none() {
                    if pack.id == "vanilla" {
                        self.reply_success(
                            source,
                            "Disabling data pack [vanilla (built-in)]\nReload failed; keeping old data".into(),
                            true,
                        );
                        self.finish(1, true);
                        return;
                    }
                    return self.fail(source, format!("Pack '{name}' is not enabled!"));
                }
                let mut pack = self.funcs.packs.remove(at);
                pack.enabled = enable;
                let index = self.datapack_place(place.trim(), enable);
                match index {
                    Ok(Some(i)) => self.funcs.packs.insert(i.min(self.funcs.packs.len()), pack),
                    Ok(None) => self.funcs.packs.insert(at, pack),
                    Err(e) => {
                        self.funcs.packs.insert(at, pack);
                        return self.fail(source, e);
                    }
                }
                self.reload_datapacks();
                let text = if enable { "Enabling" } else { "Disabling" };
                self.reply_success(source, format!("{text} data pack {name}"), true);
                self.finish(1, true);
            }
            "create" => {
                let Some((name, description)) = split_first_token(tail) else {
                    return self.fail(source, INCOMPLETE);
                };
                if description.trim().is_empty() {
                    return self.fail(source, INCOMPLETE);
                }
                let id = name.trim_matches('"');
                match self.datapack_create(id, description.trim()) {
                    Ok(()) => {
                        self.reply_success(
                            source,
                            format!("Created new empty pack with name '{id}'"),
                            true,
                        );
                        self.finish(1, true);
                    }
                    Err(e) => self.fail(source, e),
                }
            }
            _ => self.fail(source, INCORRECT),
        }
    }

    /// `DataPackCommand.createPack`: an empty pack with a `pack.mcmeta` in the world's `datapacks/`.
    fn datapack_create(&mut self, id: &str, description: &str) -> Result<(), String> {
        let segment_ok = !id.is_empty()
            && id != "."
            && id != ".."
            && !id.contains(['/', '\\', '\0']);
        if !segment_ok {
            return Err(format!("Invalid characters in new pack name '{id}'"));
        }
        let reserved = ["con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5",
            "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7",
            "lpt8", "lpt9"];
        let stem = id.split('.').next().unwrap_or(id).to_ascii_lowercase();
        if id.chars().any(|c| matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control())
            || id.ends_with([' ', '.'])
            || reserved.contains(&stem.as_str())
        {
            return Err(format!("Invalid new pack name '{id}'"));
        }
        let Some(root) = self.funcs.dir.clone() else {
            return Err(format!("Can't create pack with name '{id}'. Check logs"));
        };
        let pack = root.join(id);
        if pack.exists() {
            return Err(format!("Pack with name '{id}' already exists"));
        }
        let text = if description.starts_with(['"', '{', '[']) {
            super::nbt::parse_snbt(description)
                .ok()
                .and_then(|tag| match tag {
                    composter_nbt::Tag::String(s) => Some(serde_json::Value::String(s)),
                    _ => serde_json::from_str(description).ok(),
                })
                .unwrap_or_else(|| serde_json::Value::String(description.to_owned()))
        } else {
            serde_json::Value::String(description.to_owned())
        };
        let meta = serde_json::json!({
            "pack": { "description": text, "min_format": 121, "max_format": 121 }
        });
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&root)?;
            std::fs::create_dir(&pack)?;
            std::fs::create_dir(pack.join("data"))?;
            std::fs::write(pack.join("pack.mcmeta"), serde_json::to_string_pretty(&meta)?)
        };
        write().map_err(|e| {
            tracing::warn!("Failed to create pack at {}: {e}", root.display());
            format!("Can't create pack with name '{id}'. Check logs")
        })?;
        self.load_packs();
        Ok(())
    }

    /// Where an enabled pack goes: `first`, `last`, `before <pack>` or `after <pack>`.
    fn datapack_place(&self, place: &str, enable: bool) -> Result<Option<usize>, String> {
        if place.is_empty() || !enable {
            return Ok(None);
        }
        let (mode, other) = split_first_token(place).unwrap_or((place, ""));
        let index_of = |name: &str| {
            self.funcs
                .packs
                .iter()
                .position(|p| p.id == name.trim_matches('"'))
                .ok_or_else(|| format!("Unknown data pack '{name}'"))
        };
        match mode {
            // Index 0 is the built-in pack, which always loads first.
            "first" => Ok(Some(1)),
            "last" => Ok(Some(self.funcs.packs.len())),
            "before" => index_of(other).map(|i| Some(i.max(1))),
            "after" => index_of(other).map(|i| Some(i + 1)),
            _ => Err(INCORRECT.to_owned()),
        }
    }

    fn datapack_list(&mut self, source: CommandSource, enabled: bool) {
        let packs: Vec<String> = self
            .funcs
            .packs
            .iter()
            .filter(|p| p.enabled == enabled)
            .map(pack_label)
            .collect();
        let text = match (enabled, packs.len()) {
            (false, 0) => "There are no more data packs available".to_owned(),
            (true, n) => format!("There are {n} data pack(s) enabled: {}", packs.join(", ")),
            (false, n) => format!("There are {n} data pack(s) available: {}", packs.join(", ")),
        };
        self.reply_success(source, text, false);
        self.finish(packs.len() as i32, true);
    }
}

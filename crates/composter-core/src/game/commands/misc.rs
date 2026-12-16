//! The smaller commands: tags, ban lists, whitelist, sounds, random, damage and friends.

use composter_world::persist::{AccessEntry, AccessList};
use uuid::Uuid;

use super::selector::Ent;
use super::{CommandSource, Game, Position, split_first_token};
use crate::extension::DamageCause;
use crate::session::ViewUpdate;

const MAX_TAGS: usize = 1024;

fn timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format_secs(secs)
}

/// `yyyy-MM-dd HH:mm:ss Z` in UTC for a Unix time in seconds.
pub(in crate::game) fn format_secs(secs: u64) -> String {
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} +0000",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

fn valid_ip(text: &str) -> bool {
    text.parse::<std::net::IpAddr>().is_ok()
}

impl Game {
    // ---- /tag ----

    pub(in crate::game) fn cmd_tag(&mut self, source: CommandSource, rest: &str) {
        let Some((targets, rest)) = split_first_token(rest) else {
            return self.fail(source, "Incorrect argument for command");
        };
        let found = match self.select(source, targets, false) {
            Ok(f) => f,
            Err(e) => return self.fail(source, e),
        };
        let Some((action, name)) = split_first_token(rest) else {
            return self.fail(source, "Incorrect argument for command");
        };
        let name = name.trim();
        let uuids: Vec<(Ent, Uuid)> = found
            .iter()
            .filter_map(|e| self.ent_uuid(*e).map(|u| (*e, u)))
            .collect();
        match action {
            "add" | "remove" if !name.is_empty() => {
                let mut changed = 0;
                for (e, u) in &uuids {
                    let tags = self.cmd.tags.entry(*u).or_default();
                    let did = if action == "add" {
                        tags.len() < MAX_TAGS && tags.insert(name.to_owned())
                    } else {
                        tags.remove(name)
                    };
                    if did && let Ent::Stand(id) = *e && let Some(h) = self.hangings.get_mut(&id) {
                        use composter_nbt::Tag;
                        if tags.is_empty() {
                            h.common.extra.0.remove("Tags");
                        } else {
                            h.common.extra.insert("Tags", Tag::List(tags.iter().cloned().map(Tag::String).collect()));
                        }
                    }
                    changed += i32::from(did);
                }
                if changed == 0 {
                    return self.fail(
                        source,
                        if action == "add" {
                            "Target either already has the tag or has too many tags"
                        } else {
                            "Target does not have the tag"
                        },
                    );
                }
                let verb = if action == "add" { ("Added", "to") } else { ("Removed", "from") };
                let text = if uuids.len() == 1 {
                    format!("{} tag '{name}' {} {}", verb.0, verb.1, self.ent_label(found[0]))
                } else {
                    format!("{} tag '{name}' {} {} entities", verb.0, verb.1, uuids.len())
                };
                self.reply_success(source, text, true);
                self.finish(changed, true);
            }
            "list" => {
                let mut all: Vec<String> = Vec::new();
                for (_, u) in &uuids {
                    if let Some(t) = self.cmd.tags.get(u) {
                        for tag in t {
                            if !all.contains(tag) {
                                all.push(tag.clone());
                            }
                        }
                    }
                }
                all.sort();
                // TagCommand uses CommandResponseTracker's non-zero targets only.
                let mut tagged = uuids.iter().filter(|(_, u)| {
                    self.cmd.tags.get(u).is_some_and(|tags| !tags.is_empty())
                });
                let text = match tagged.next() {
                    None => "There are no tags on the 0 entities".to_owned(),
                    Some((entity, _)) => match tagged.count() {
                        0 => format!("{} has {} tag(s): {}", self.ent_label(*entity), all.len(), all.join(", ")),
                        n => format!("The {} entities have {} tag(s): {}", n + 1, all.len(), all.join(", ")),
                    },
                };
                self.reply_success(source, text, false);
                self.finish(all.len() as i32, true);
            }
            _ => self.fail(source, "Incorrect argument for command"),
        }
    }

    // ---- /defaultgamemode, /random, /version, /save-*, /setidletimeout ----

    pub(in crate::game) fn cmd_defaultgamemode(&mut self, source: CommandSource, rest: &str) {
        // GameModeArgument uses the exact named modes, not the shortcuts of /gamemode.
        let mode = match rest.trim() {
            "survival" => super::GameMode::Survival,
            "creative" => super::GameMode::Creative,
            "adventure" => super::GameMode::Adventure,
            "spectator" => super::GameMode::Spectator,
            _ => return self.fail(source, "Incorrect argument for command"),
        };
        self.apply_default_game_mode(mode);
        // DefaultGameModeCommands.setMode succeeds even when no player changed.
        // Without force-gamemode, leave all existing player modes alone.
        let mut changed = 0;
        if self.config.force_game_mode {
            let targets: Vec<_> = self
                .players
                .iter()
                .filter(|p| !p.closing)
                .map(|p| p.profile.uuid)
                .collect();
            for uuid in targets {
                let Some(i) = self.player_index(uuid) else {
                    continue;
                };
                if self.players[i].closing || self.players[i].game_mode == mode {
                    continue;
                }
                let Some(approved) = self.approved_game_mode(uuid, mode) else {
                    continue;
                };
                // The extension may have kicked the target or changed its mode.
                if let Some(i) = self.player_index(uuid)
                    && !self.players[i].closing
                    && self.players[i].game_mode != approved
                {
                    self.apply_game_mode(i, approved);
                    changed += 1;
                }
            }
        }
        self.reply_success(
            source,
            format!(
                "The default game mode is now {}",
                super::game_mode_label(mode)
            ),
            true,
        );
        self.finish(changed, true);
    }

    pub(in crate::game) fn cmd_random(&mut self, source: CommandSource, rest: &str) {
        let Some((action, rest)) = split_first_token(rest) else {
            return self.fail(source, "Unknown or incomplete command, see below for error");
        };
        match action {
            "value" | "roll" => {
                let (range, _) = split_first_token(rest).unwrap_or(("", ""));
                // `RangeArgument.intRange()`: a bare number is the range `n..n`.
                let (lo, hi) = range.split_once("..").unwrap_or((range, range));
                if range.is_empty() {
                    return self.fail(source, "Unknown or incomplete command, see below for error");
                }
                let parse = |s: &str, d: i64| -> Result<i64, String> {
                    if s.is_empty() { Ok(d) } else { s.parse().map_err(|_| format!("Invalid integer '{s}'")) }
                };
                let (lo, hi) = match (parse(lo, 1), parse(hi, i64::from(i32::MAX))) {
                    (Ok(a), Ok(b)) => (a, b),
                    (Err(e), _) | (_, Err(e)) => return self.fail(source, e),
                };
                if lo >= hi {
                    return self.fail(source, "The range of the random value must be at least 1");
                }
                if hi - lo >= i64::from(i32::MAX) {
                    return self.fail(source, "The range of values must be at most 2147483646");
                }
                let span = (hi - lo + 1) as u64;
                let value = lo + (self.rng.next_u64() % span) as i64;
                let text = if action == "value" {
                    format!("Randomly generated value: {value}")
                } else {
                    format!("{} rolled {value} (from {lo} to {hi})", self.source_name(source))
                };
                self.reply_success(source, text, action == "roll");
                self.finish(value as i32, true);
            }
            "reset" => {
                let (seq, _) = split_first_token(rest).unwrap_or(("", ""));
                if seq.is_empty() {
                    return self.fail(source, "Incorrect argument for command");
                }
                if seq == "*" {
                    let n = self.cmd.sequences.len();
                    self.cmd.sequences.clear();
                    self.reply_success(source, format!("Reset {n} random sequence(s)"), true);
                    self.finish(n as i32, true);
                } else {
                    self.cmd.sequences.remove(seq);
                    self.reply_success(source, format!("Reset random sequence {seq}"), true);
                    self.finish(1, true);
                }
            }
            _ => self.fail(source, "Unknown or incomplete command, see below for error"),
        }
    }

    pub(in crate::game) fn cmd_version(&mut self, source: CommandSource) {
        // The compatibility target's version.json, not the build date of the Rust binary.
        // VersionCommand.dumpVersion uses Date.toString; as for command blocks we use UTC.
        let (major, minor) = crate::game::datapack_info::PACK_FORMAT;
        let protocol = 777;
        for line in [
            "Server version info:".to_owned(),
            "id = 26.3".to_owned(),
            "name = 26.3".to_owned(),
            format!("data = {}", composter_anvil::DATA_VERSION),
            "series = main".to_owned(),
            format!("protocol = {protocol} ({protocol:#x})"),
            "build_time = Tue Sep 15 11:20:48 UTC 2026".to_owned(),
            "pack_resource = 97.1".to_owned(),
            format!("pack_data = {major}.{minor}"),
            "stable = yes".to_owned(),
        ] {
            self.reply(source, line);
        }
        self.finish(1, true);
    }

    pub(in crate::game) fn cmd_save_toggle(&mut self, source: CommandSource, on: bool) {
        if self.cmd.save_off == !on {
            return self.fail(
                source,
                if on { "Saving is already turned on" } else { "Saving is already turned off" },
            );
        }
        self.cmd.save_off = !on;
        self.reply_success(
            source,
            if on { "Automatic saving is now enabled" } else { "Automatic saving is now disabled" }.into(),
            true,
        );
        self.finish(1, true);
    }

    pub(in crate::game) fn cmd_setidletimeout(&mut self, source: CommandSource, rest: &str) {
        let word = rest.trim();
        match word.parse::<i32>() {
            Ok(n) if n >= 0 => {
                self.cmd.idle_timeout = n;
                let value = if n == 0 { "disabled".to_owned() } else { format!("{n} minute(s)") };
                self.reply_success(source, format!("The player idle timeout is now {value}"), true);
                self.finish(n, true);
            }
            Ok(n) => self.fail(source, format!("Integer must not be less than 0, found {n}")),
            Err(_) => self.fail(source, format!("Invalid integer '{word}'")),
        }
    }

    // ---- bans and the whitelist ----

    fn access_entries(&self, list: AccessList) -> &Vec<AccessEntry> {
        match list {
            AccessList::Banned => &self.cmd.banned,
            AccessList::BannedIps => &self.cmd.banned_ips,
            AccessList::Allowed => &self.cmd.allowed,
        }
    }

    pub(in crate::game) fn access_save(&mut self, list: AccessList) {
        let entries = self.access_entries(list).clone();
        self.chunks.io.save_access(list, entries);
    }

    /// The text a player refused by a ban or the whitelist sees, if refused.
    pub(in crate::game) fn login_refusal(&self, uuid: Uuid, name: &str) -> Option<String> {
        if let Some(e) = self.cmd.banned.iter().find(|e| {
            e.uuid == Some(uuid) || e.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name))
        }) {
            let mut text = "You are banned from this server.".to_owned();
            if !e.reason.is_empty() {
                text.push_str(&format!("\nReason: {}", e.reason));
            }
            return Some(text);
        }
        if self.not_whitelisted(uuid, name) {
            return Some("You are not white-listed on this server!".into());
        }
        None
    }

    /// The whitelist is on and the player is neither listed nor an operator.
    pub(in crate::game) fn not_whitelisted(&self, uuid: Uuid, name: &str) -> bool {
        self.cmd.whitelist_on
            && !self.is_op_uuid(uuid)
            && !self.cmd.allowed.iter().any(|e| {
                e.uuid == Some(uuid) || e.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name))
            })
    }

    /// The profile a name or selector refers to: an online player, else the bare name.
    fn profiles(&mut self, source: CommandSource, text: &str) -> Result<Vec<(Option<Uuid>, String)>, String> {
        if text.starts_with('@') {
            let found = self.select(source, text, true)?;
            return Ok(found
                .into_iter()
                .map(|e| match e {
                    Ent::Player(u) => (Some(u), self.ent_label(e)),
                    _ => (None, String::new()),
                })
                .collect());
        }
        if let Some(p) = self.players.iter().find(|p| !p.closing && p.profile.name.eq_ignore_ascii_case(text)) {
            return Ok(vec![(Some(p.profile.uuid), p.profile.name.clone())]);
        }
        if text.is_empty() || text.len() > 16 || !text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("That player does not exist".into());
        }
        Ok(vec![(None, text.to_owned())])
    }

    pub(in crate::game) fn cmd_ban(&mut self, source: CommandSource, rest: &str) {
        let Some((target, reason)) = split_first_token(rest) else {
            return self.fail(source, "Incorrect argument for command");
        };
        let profiles = match self.profiles(source, target) {
            Ok(p) => p,
            Err(e) => return self.fail(source, e),
        };
        let reason = match reason.trim() {
            "" => "Banned by an operator.",
            message => message,
        };
        let mut banned = Vec::new();
        for (uuid, name) in profiles {
            let already = self.cmd.banned.iter().any(|e| {
                uuid.is_some() && e.uuid == uuid || e.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&name))
            });
            if already {
                continue;
            }
            self.cmd.banned.push(AccessEntry {
                uuid,
                name: Some(name.clone()),
                ip: None,
                created: timestamp(),
                source: self.source_name(source),
                expires: "forever".into(),
                reason: reason.to_owned(),
            });
            if let Some(u) = uuid
                && let Some(i) = self.player_index(u)
            {
                self.kick_evented(i, &format!("You are banned from this server.\nReason: {reason}"));
            }
            banned.push(name);
        }
        if banned.is_empty() {
            return self.fail(source, "Nothing changed. The player is already banned");
        }
        self.access_save(AccessList::Banned);
        for name in &banned {
            self.reply_success(source, format!("Banned {name}: {reason}"), true);
        }
        self.finish(banned.len() as i32, true);
    }

    pub(in crate::game) fn cmd_ban_ip(&mut self, source: CommandSource, rest: &str) {
        let Some((target, reason)) = split_first_token(rest) else {
            return self.fail(source, "Incorrect argument for command");
        };
        // BanIpCommands accepts an address or an online name. Never look up a hostname
        // and never treat a missing peer address (e.g. an embedded user) as a wildcard.
        let Some(address) = target.parse::<std::net::IpAddr>().ok().or_else(|| {
            self.players.iter()
                .find(|p| !p.closing && p.profile.name.eq_ignore_ascii_case(target))
                .and_then(|p| p.address)
        }) else {
            return self.fail(source, "Invalid IP address or unknown player");
        };
        let ip = address.to_string();
        if self.cmd.banned_ips.iter().any(|e| e.ip.as_deref() == Some(ip.as_str())) {
            return self.fail(source, "Nothing changed. That IP is already banned");
        }
        let matched: Vec<_> = self.players.iter()
            .filter(|p| !p.closing && p.address == Some(address))
            .map(|p| (p.profile.uuid, p.profile.name.clone()))
            .collect();
        let reason = match reason.trim() {
            "" => "Banned by an operator.",
            text => text,
        };
        self.cmd.banned_ips.push(AccessEntry {
            ip: Some(ip.clone()),
            created: timestamp(),
            source: self.source_name(source),
            expires: "forever".into(),
            reason: reason.to_owned(),
            ..AccessEntry::default()
        });
        self.access_save(AccessList::BannedIps);
        self.reply_success(source, format!("Banned IP {ip}: {reason}"), true);
        if !matched.is_empty() {
            let names = matched.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>().join(", ");
            self.reply_success(source, format!("This ban affects {} player(s): {names}", matched.len()), true);
            for (uuid, _) in &matched {
                if let Some(i) = self.player_index(*uuid) {
                    self.kick_evented(i, "You have been IP banned from this server");
                }
            }
        }
        // Successful insertion with no online matches has result 0, not failure.
        self.finish(matched.len() as i32, true);
    }

    pub(in crate::game) fn cmd_pardon(&mut self, source: CommandSource, rest: &str) {
        let Some((target, _)) = split_first_token(rest) else {
            return self.fail(source, "Incorrect argument for command");
        };
        let profiles = match self.profiles(source, target) {
            Ok(p) => p,
            Err(e) => return self.fail(source, e),
        };
        let mut removed = Vec::new();
        self.cmd.banned.retain(|entry| {
            let matched = profiles.iter().find(|(uuid, name)| match (entry.uuid, uuid) {
                (Some(old), Some(id)) => old == *id,
                _ => entry.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)),
            });
            if let Some((_, name)) = matched {
                removed.push(entry.name.clone().unwrap_or_else(|| name.clone()));
                false
            } else {
                true
            }
        });
        if removed.is_empty() {
            return self.fail(source, "Nothing changed. The player isn't banned");
        }
        self.access_save(AccessList::Banned);
        for name in &removed {
            self.reply_success(source, format!("Unbanned {name}"), true);
        }
        self.finish(removed.len() as i32, true);
    }

    pub(in crate::game) fn cmd_pardon_ip(&mut self, source: CommandSource, rest: &str) {
        let Some((target, _)) = split_first_token(rest) else {
            return self.fail(source, "Incorrect argument for command");
        };
        if !valid_ip(target) {
            return self.fail(source, "Invalid IP address");
        }
        let address = target.parse::<std::net::IpAddr>().ok();
        let before = self.cmd.banned_ips.len();
        self.cmd.banned_ips.retain(|e| {
            e.ip.as_deref().and_then(|s| s.parse::<std::net::IpAddr>().ok()) != address
        });
        if self.cmd.banned_ips.len() == before {
            return self.fail(source, "Nothing changed. That IP isn't banned");
        }
        self.access_save(AccessList::BannedIps);
        self.reply_success(source, format!("Unbanned IP {target}"), true);
        self.finish(1, true);
    }

    pub(in crate::game) fn cmd_banlist(&mut self, source: CommandSource, rest: &str) {
        let which = rest.trim();
        let mut lines = Vec::new();
        if which.is_empty() || which == "players" {
            for e in &self.cmd.banned {
                lines.push(format!(
                    "{} was banned by {}: {}",
                    e.name.clone().unwrap_or_default(),
                    e.source,
                    e.reason
                ));
            }
        }
        if which.is_empty() || which == "ips" {
            for e in &self.cmd.banned_ips {
                lines.push(format!(
                    "{} was banned by {}: {}",
                    e.ip.clone().unwrap_or_default(),
                    e.source,
                    e.reason
                ));
            }
        }
        if !which.is_empty() && which != "players" && which != "ips" {
            return self.fail(source, "Incorrect argument for command");
        }
        let text = if lines.is_empty() {
            "There are no bans".to_owned()
        } else {
            format!("There are {} ban(s):\n{}", lines.len(), lines.join("\n"))
        };
        self.reply_success(source, text, false);
        self.finish(lines.len() as i32, true);
    }

    pub(in crate::game) fn cmd_whitelist(&mut self, source: CommandSource, rest: &str) {
        let Some((action, arg)) = split_first_token(rest) else {
            return self.fail(source, "Unknown or incomplete command, see below for error");
        };
        match action {
            "on" | "off" => {
                let on = action == "on";
                if self.cmd.whitelist_on == on {
                    return self.fail(
                        source,
                        if on { "Whitelist is already turned on" } else { "Whitelist is already turned off" },
                    );
                }
                self.cmd.whitelist_on = on;
                if on {
                    // `kickUnlistedPlayers`, which `enforce-whitelist` enables.
                    self.kick_unlisted_players();
                }
                self.reply_success(
                    source,
                    if on { "Whitelist is now turned on" } else { "Whitelist is now turned off" }.into(),
                    true,
                );
                self.finish(1, true);
            }
            "list" => {
                let names: Vec<String> = self.cmd.allowed.iter().filter_map(|e| e.name.clone()).collect();
                let text = if names.is_empty() {
                    "There are no whitelisted players".to_owned()
                } else {
                    format!("There are {} whitelisted player(s): {}", names.len(), names.join(", "))
                };
                self.reply_success(source, text, false);
                self.finish(names.len() as i32, true);
            }
            "reload" => {
                self.chunks.io.load_access(AccessList::Allowed);
                self.kick_unlisted_players();
                self.reply_success(source, "Reloaded the whitelist".into(), true);
                self.finish(1, true);
            }
            "add" | "remove" => {
                let profiles = match self.profiles(source, arg.trim()) {
                    Ok(p) => p,
                    Err(e) => return self.fail(source, e),
                };
                let mut done = Vec::new();
                for (uuid, name) in profiles {
                    let pos = self.cmd.allowed.iter().position(|e| {
                        uuid.is_some() && e.uuid == uuid
                            || e.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&name))
                    });
                    if action == "add" && pos.is_none() {
                        self.cmd.allowed.push(AccessEntry { uuid, name: Some(name.clone()), ..AccessEntry::default() });
                        done.push(name);
                    } else if action == "remove"
                        && let Some(p) = pos
                    {
                        self.cmd.allowed.remove(p);
                        done.push(name);
                    }
                }
                if done.is_empty() {
                    return self.fail(
                        source,
                        if action == "add" { "Player is already whitelisted" } else { "Player is not whitelisted" },
                    );
                }
                self.access_save(AccessList::Allowed);
                if action == "remove" {
                    self.kick_unlisted_players();
                }
                let text = if action == "add" {
                    format!("Added {} to the whitelist", done.join(", "))
                } else {
                    format!("Removed {} from the whitelist", done.join(", "))
                };
                self.reply_success(source, text, true);
                self.finish(done.len() as i32, true);
            }
            _ => self.fail(source, "Unknown or incomplete command, see below for error"),
        }
    }

    // ---- sounds ----

    pub(in crate::game) fn cmd_playsound(&mut self, source: CommandSource, rest: &str) {
        let words: Vec<&str> = rest.split_whitespace().collect();
        // `playsound <sound> [<source> [<targets> [<pos> [<volume> [<pitch> [<minVolume>]]]]]]`.
        let Some(&name) = words.first() else {
            return self.fail(source, "Unknown or incomplete command, see below for error");
        };
        let sound = if name.contains(':') { name.to_owned() } else { format!("minecraft:{name}") };
        if !sound.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-.:/".contains(c)) {
            return self.fail(source, format!("Invalid ID: {name}"));
        }
        let category = words.get(1).copied().unwrap_or("master");
        let Some(sound_source) = crate::session::sound_source_id(category) else {
            return self.fail(source, format!("Unknown sound source '{category}'"));
        };
        let targets = match words.get(2) {
            Some(text) => match self.select(source, text, true) {
                Ok(t) => t,
                Err(e) => return self.fail(source, e),
            },
            None => match self.ctx(source).executor {
                Some(entity @ Ent::Player(_)) => vec![entity],
                _ => return self.fail(source, "A player is required to run this command here"),
            },
        };
        let exec = self.ctx(source);
        let tail = words.get(3..).unwrap_or(&[]);
        let (origin, tail) = if tail.len() >= 3 {
            match self.exec_vec3(&exec, tail) {
                Ok(p) => (p, &tail[3..]),
                Err(e) => return self.fail(source, e),
            }
        } else {
            (exec.pos, tail)
        };
        let num = |i: usize, d: f32| -> Result<f32, String> {
            tail.get(i).map_or(Ok(d), |w| w.parse::<f32>().map_err(|_| format!("Invalid float '{w}'")))
        };
        let (volume, pitch, min_volume) = match (num(0, 1.0), num(1, 1.0), num(2, 0.0)) {
            (Ok(a), Ok(b), Ok(c)) => (a, b, c),
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return self.fail(source, e),
        };
        if !volume.is_finite() || volume < 0.0 {
            return self.fail(source, "Float must not be less than 0.0, found ".to_owned() + &volume.to_string());
        }
        if !(0.0..=2.0).contains(&pitch) {
            return self.fail(source, format!("Float must be between 0.0 and 2.0, found {pitch}"));
        }
        if !(0.0..=1.0).contains(&min_volume) {
            return self.fail(source, format!("Float must be between 0.0 and 1.0, found {min_volume}"));
        }
        let seed = self.rng.next_u64() as i64;
        let range = f64::from(if volume > 1.0 { volume * 16.0 } else { 16.0 });
        let mut played = Vec::new();
        for e in targets {
            let Ent::Player(u) = e else { continue };
            let Some(i) = self.player_index(u) else { continue };
            if self.players[i].dim != exec.dim {
                continue;
            }
            let there = self.players[i].position;
            let d = ((there.x - origin.x).powi(2) + (there.y - origin.y).powi(2) + (there.z - origin.z).powi(2)).sqrt();
            let (at, vol) = if d > range {
                if min_volume <= 0.0 {
                    continue;
                }
                // Too far: the sound is heard from two blocks away at the minimum volume.
                let k = 2.0 / d;
                (
                    Position {
                        x: there.x + (origin.x - there.x) * k,
                        y: there.y + (origin.y - there.y) * k,
                        z: there.z + (origin.z - there.z) * k,
                    },
                    min_volume,
                )
            } else {
                (origin, volume)
            };
            self.players[i].send(ViewUpdate::Sound {
                sound: sound.clone(), source: sound_source, seed, position: at, volume: vol, pitch,
            });
            played.push(self.players[i].profile.name.clone());
        }
        if played.is_empty() {
            return self.fail(source, "The sound is too far away to be heard");
        }
        let text = if played.len() == 1 {
            format!("Played sound {sound} to {}", played[0])
        } else {
            format!("Played sound {sound} to {} players", played.len())
        };
        self.reply_success(source, text, true);
        self.finish(played.len() as i32, true);
    }

    pub(in crate::game) fn cmd_stopsound(&mut self, source: CommandSource, rest: &str) {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let Some(target) = words.first() else {
            return self.fail(source, "Incorrect argument for command");
        };
        let targets = match self.select(source, target, true) {
            Ok(t) => t,
            Err(e) => return self.fail(source, e),
        };
        let src = words.get(1).copied().filter(|s| *s != "*");
        if let Some(s) = src
            && crate::session::sound_source_id(s).is_none()
        {
            return self.fail(source, format!("Unknown sound source '{s}'"));
        }
        let sound = words.get(2).map(|s| if s.contains(':') { (*s).to_owned() } else { format!("minecraft:{s}") });
        let mut n = 0;
        for e in targets {
            if let Ent::Player(u) = e
                && let Some(i) = self.player_index(u)
            {
                self.players[i].send(ViewUpdate::StopSound { source: src.map(str::to_owned), sound: sound.clone() });
                n += 1;
            }
        }
        let text = match (src, &sound) {
            (Some(s), Some(n)) => format!("Stopped sound '{n}' on source '{s}'"),
            (Some(s), None) => format!("Stopped all '{s}' sounds"),
            (None, Some(n)) => format!("Stopped sound '{n}'"),
            (None, None) => "Stopped all sounds".to_owned(),
        };
        self.reply_success(source, text, true);
        self.finish(n, true);
    }

    // ---- /damage ----

    pub(in crate::game) fn cmd_damage(&mut self, source: CommandSource, rest: &str) {
        let words: Vec<&str> = rest.split_whitespace().collect();
        if words.len() < 2 {
            return self.fail(source, "Incorrect argument for command");
        }
        let kind = words.get(2).copied().unwrap_or("generic");
        let key = kind.strip_prefix("minecraft:").unwrap_or(kind);
        if !kind.contains(':') || kind.starts_with("minecraft:") {
            if !DAMAGE_TYPES.contains(&key) {
                return self.fail(
                    source,
                    format!("Can't find element 'minecraft:{key}' of type 'minecraft:damage_type'"),
                );
            }
        } else {
            return self.fail(
                source,
                format!("Can't find element '{kind}' of type 'minecraft:damage_type'"),
            );
        }
        let target = match self.select_one(source, words[0], false) {
            Ok(t) => t,
            Err(e) => return self.fail(source, e),
        };
        let Ok(amount) = words[1].parse::<f32>() else {
            return self.fail(source, format!("Invalid float '{}'", words[1]));
        };
        if amount < 0.0 {
            return self.fail(source, format!("Float must not be less than 0.0, found {amount}"));
        }
        let attacker = match words.get(3..) {
            Some(["by", who, ..]) => match self.select_one(source, who, false) {
                Ok(e @ (Ent::Player(_) | Ent::Mob(_))) => self.ent_uuid(e),
                Ok(_) => None,
                Err(e) => return self.fail(source, e),
            },
            _ => None,
        };
        let cause = match key {
            "fall" | "ender_pearl" => DamageCause::Fall,
            "drown" => DamageCause::Drowning,
            "lava" => DamageCause::Lava,
            "on_fire" => DamageCause::OnFire,
            "in_fire" | "campfire" | "hot_floor" => DamageCause::Fire,
            "magic" | "indirect_magic" | "dragon_breath" | "thorns" => DamageCause::Magic,
            "wither" => DamageCause::Wither,
            "explosion" | "player_explosion" => DamageCause::Explosion,
            "lightning_bolt" => DamageCause::Lightning,
            "out_of_world" => DamageCause::Void,
            "starve" => DamageCause::Starvation,
            // Without `by`, still the attack type (armour and its 0.1 exhaustion apply).
            "player_attack" | "mob_attack" => DamageCause::Attack {
                attacker: attacker.unwrap_or(uuid::Uuid::nil()),
            },
            "arrow" | "trident" | "thrown" => DamageCause::Projectile { shooter: attacker },
            _ => DamageCause::Generic,
        };
        let hurt = match target {
            Ent::Player(u) => match self.player_index(u) {
                Some(i) => self.damage_player(i, cause, amount),
                None => false,
            },
            Ent::Mob(id) => {
                let from = self.ent_pos(target).unwrap_or(self.world.spawn);
                self.hurt_mob(id, from, amount)
            }
            Ent::Item(_) | Ent::Special(_) | Ent::Stand(_) => false,
        };
        if !hurt {
            return self.fail(source, "Unable to damage the target");
        }
        let label = self.ent_label(target);
        self.reply_success(source, format!("Applied {amount:?} damage to {label}"), true);
        self.finish(1, true);
    }

    // ---- /kill with selectors ----

    pub(in crate::game) fn kill_selected(&mut self, source: CommandSource, text: &str) {
        let found = match self.select(source, text, false) {
            Ok(f) => f,
            Err(e) => return self.fail(source, e),
        };
        let mut killed = 0;
        let mut last = String::new();
        for e in &found {
            last = self.ent_label(*e);
            match *e {
                Ent::Player(u) => {
                    if let Some(i) = self.player_index(u) {
                        killed += i32::from(self.kill_player(i));
                    }
                }
                Ent::Mob(id) => killed += i32::from(self.kill_mob(id, false)),
                Ent::Item(id) => killed += i32::from(self.items.remove(&id).is_some()),
                Ent::Special(id) => killed += i32::from(self.discard_special(id)),
                Ent::Stand(id) => killed += i32::from(self.discard_command_stand(id)),
            }
        }
        let text = if found.len() == 1 {
            format!("Killed {last}")
        } else {
            format!("Killed {} entities", found.len())
        };
        self.reply_success(source, text, true);
        self.finish(killed, true);
    }

    // ---- /rotate (players and mobs) ----

    pub(in crate::game) fn cmd_rotate(&mut self, source: CommandSource, rest: &str) {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let [target, tail @ ..] = words.as_slice() else {
            return self.fail(source, "Unknown or incomplete command, see below for error");
        };
        let ent = match self.select_one(source, target, false) {
            Ok(e) => e,
            Err(e) => return self.fail(source, e),
        };
        let Some(mut eyes) = self.ent_pos(ent) else {
            return self.fail(source, "No entity was found");
        };
        let eye_height = |g: &Game, target| match target {
            Ent::Player(u) => g.player_index(u).map_or(1.62, |i| {
                crate::game::mining::eye_height(g.players[i].sneaking)
            }),
            Ent::Mob(id) => g.mobs.get(&id).map_or(0.0, |m| m.height * 0.85),
            _ => 0.0,
        };
        eyes.y += eye_height(self, ent);
        let base = self.ent_rot(ent);
        let exec = self.ctx(source);
        let rot = match tail {
            [a, b] => match super::command_rotation(a, b, exec.rot) {
                Ok(r) => r,
                Err(e) => return self.fail(source, e),
            },
            // `LookAt`: face a position or an entity (its feet or eyes).
            ["facing", "entity", who, anchor @ ..] if anchor.len() <= 1 => {
                let who = match self.select_one(source, who, false) {
                    Ok(e) => e,
                    Err(e) => return self.fail(source, e),
                };
                let Some(mut at) = self.ent_pos(who) else {
                    return self.fail(source, "No entity was found");
                };
                match anchor {
                    [] | ["feet"] => {}
                    ["eyes"] => at.y += eye_height(self, who),
                    [other] => return self.fail(source, format!("Invalid entity anchor position {other}")),
                    _ => {}
                }
                super::execute::look_at(eyes, at, base)
            }
            ["facing", x, y, z] => {
                let at = match self.exec_vec3(&exec, &[x, y, z]) {
                    Ok(p) => p,
                    Err(e) => return self.fail(source, e),
                };
                super::execute::look_at(eyes, at, base)
            }
            _ => return self.fail(source, "Incorrect argument for command"),
        };
        match ent {
            Ent::Player(uuid) => {
                let Some(i) = self.player_index(uuid) else {
                    return self.fail(source, "No player was found");
                };
                self.players[i].rotation = rot;
                self.players[i].send(ViewUpdate::PlayerRotation { yaw: rot.yaw, pitch: rot.pitch });
            }
            Ent::Mob(id) => {
                let Some(mob) = self.mobs.get_mut(&id) else {
                    return self.fail(source, "No entity was found");
                };
                mob.rotation = rot;
            }
            _ => return self.fail(source, "Only players and mobs can be rotated"),
        }
        let label = self.ent_label(ent);
        self.reply_success(source, format!("Rotated {label}"), true);
        self.finish(1, true);
    }

}

/// The damage types of the vanilla data pack (`data/minecraft/damage_type`).
pub(super) const DAMAGE_TYPES: &[&str] = &[
    "arrow", "bad_respawn_point", "cactus", "campfire", "cramming", "dragon_breath", "drown",
    "dry_out", "ender_pearl", "explosion", "fall", "falling_anvil", "falling_block",
    "falling_stalactite", "fireball", "fireworks", "fly_into_wall", "freeze", "generic_kill",
    "generic", "hot_floor", "in_fire", "in_wall", "indirect_magic", "lava", "lightning_bolt",
    "mace_smash", "magic", "mob_attack_no_aggro", "mob_attack", "mob_projectile", "on_fire",
    "out_of_world", "outside_border", "player_attack", "player_explosion", "sonic_boom", "spear",
    "spit", "stalagmite", "starve", "sting", "sulfur_cube_hot", "sweet_berry_bush", "thorns",
    "thrown", "trident", "unattributed_fireball", "wind_charge", "wither_skull", "wither",
];

/// An inventory index for an `/item` slot name.
pub(super) fn slot_for(name: &str) -> Option<u8> {
    let n = |prefix: &str, max: u8| -> Option<u8> {
        name.strip_prefix(prefix)?.parse::<u8>().ok().filter(|v| *v < max)
    };
    Some(match name {
        "weapon" | "weapon.mainhand" => 0,
        "weapon.offhand" => 40,
        "armor.feet" => 36,
        "armor.legs" => 37,
        "armor.chest" => 38,
        "armor.head" => 39,
        _ => {
            if let Some(v) = n("hotbar.", 9) {
                v
            } else if let Some(v) = n("inventory.", 27) {
                9 + v
            } else {
                n("container.", 36)?
            }
        }
    })
}
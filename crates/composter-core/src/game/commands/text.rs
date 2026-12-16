//! Text components in commands: the SNBT/JSON parser, the conversion to the legacy `§` text both
//! protocols render, and `/tellraw`, `/title`.

use composter_world::scoreboard::COLORS;

use super::selector::Ent;
use super::{CommandSource, Game};
use crate::session::ViewUpdate;

/// A parsed SNBT/JSON value.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::game) enum Value {
    Str(String),
    Num(f64),
    Bool(bool),
    List(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

impl Value {
    fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Num(n) => *n != 0.0,
            Self::Str(s) => s == "true",
            _ => false,
        }
    }
}

struct Parser<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.text[self.pos..].chars().next()
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip_ws();
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn quoted(&mut self) -> Result<String, String> {
        let quote = self.peek().ok_or("Expected a string")?;
        self.pos += 1;
        let mut out = String::new();
        loop {
            let c = self.peek().ok_or("Unclosed quoted string")?;
            self.pos += c.len_utf8();
            if c == quote {
                return Ok(out);
            }
            if c == '\\' {
                let e = self.peek().ok_or("Unclosed quoted string")?;
                self.pos += e.len_utf8();
                match e {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    's' => out.push(' '),
                    'u' => {
                        let hex = self.text.get(self.pos..self.pos + 4).ok_or("Invalid unicode escape")?;
                        let code = u32::from_str_radix(hex, 16).map_err(|_| "Invalid unicode escape")?;
                        out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        self.pos += 4;
                    }
                    other => out.push(other),
                }
            } else {
                out.push(c);
            }
        }
    }

    fn bare(&mut self) -> String {
        let start = self.pos;
        while self
            .peek()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | ':' | '#'))
        {
            self.pos += self.peek().map_or(1, char::len_utf8);
        }
        self.text[start..self.pos].to_owned()
    }

    fn value(&mut self, depth: u32) -> Result<Value, String> {
        if depth > 64 {
            return Err("Text component is nested too deeply".into());
        }
        self.skip_ws();
        match self.peek() {
            Some('{') => {
                self.pos += 1;
                let mut fields = Vec::new();
                if self.eat('}') {
                    return Ok(Value::Obj(fields));
                }
                loop {
                    self.skip_ws();
                    let key = if matches!(self.peek(), Some('"' | '\'')) {
                        self.quoted()?
                    } else {
                        self.bare()
                    };
                    if key.is_empty() {
                        return Err("Expected a key".into());
                    }
                    if !self.eat(':') {
                        return Err("Expected ':' after the key".into());
                    }
                    fields.push((key, self.value(depth + 1)?));
                    if self.eat(',') {
                        if self.eat('}') {
                            break;
                        }
                        continue;
                    }
                    if self.eat('}') {
                        break;
                    }
                    return Err("Expected ',' or '}'".into());
                }
                Ok(Value::Obj(fields))
            }
            Some('[') => {
                self.pos += 1;
                let mut items = Vec::new();
                if self.eat(']') {
                    return Ok(Value::List(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    if self.eat(',') {
                        if self.eat(']') {
                            break;
                        }
                        continue;
                    }
                    if self.eat(']') {
                        break;
                    }
                    return Err("Expected ',' or ']'".into());
                }
                Ok(Value::List(items))
            }
            Some('"' | '\'') => Ok(Value::Str(self.quoted()?)),
            Some(_) => {
                let word = self.bare();
                if word.is_empty() {
                    return Err("Expected a value".into());
                }
                Ok(match word.as_str() {
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    _ => {
                        let trimmed = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                        match trimmed.parse::<f64>() {
                            Ok(n) if !trimmed.is_empty() && trimmed.len() + 1 >= word.len() => Value::Num(n),
                            _ => Value::Str(word),
                        }
                    }
                })
            }
            None => Err("Expected a value".into()),
        }
    }
}

/// Parses one SNBT/JSON value; trailing text is an error.
pub(in crate::game) fn parse_value(text: &str) -> Result<Value, String> {
    let mut p = Parser { text, pos: 0 };
    let value = p.value(0)?;
    p.skip_ws();
    if p.pos < text.len() {
        return Err(format!("Trailing data at position {}", p.pos));
    }
    Ok(value)
}

/// `chat.*`/`commands.*` strings the server itself produces; others render as their key.
fn translation(key: &str) -> Option<&'static str> {
    Some(match key {
        "chat.type.text" => "<%s> %s",
        "chat.type.emote" => "* %s %s",
        "chat.type.announcement" => "[%s] %s",
        "chat.type.admin" => "[%s: %s]",
        "multiplayer.player.joined" => "%s joined the game",
        "multiplayer.player.left" => "%s left the game",
        "death.attack.generic" => "%s died",
        "death.attack.outOfWorld" => "%s fell out of the world",
        "death.attack.fall" => "%s hit the ground too hard",
        "death.attack.drown" => "%s drowned",
        "death.attack.lava" => "%s tried to swim in lava",
        "death.attack.onFire" => "%s went up in flames",
        "death.attack.player" => "%s was slain by %s",
        "death.attack.mob" => "%s was slain by %s",
        "commands.give.success.single" => "Gave %s %s to %s",
        "gameMode.survival" => "Survival Mode",
        "gameMode.creative" => "Creative Mode",
        "gameMode.adventure" => "Adventure Mode",
        "gameMode.spectator" => "Spectator Mode",
        "block.minecraft.stone" => "Stone",
        "item.minecraft.diamond" => "Diamond",
        "entity.minecraft.zombie" => "Zombie",
        "entity.minecraft.pig" => "Pig",
        "entity.minecraft.creeper" => "Creeper",
        _ => return None,
    })
}

#[derive(Clone, Default, PartialEq)]
struct Style {
    color: Option<char>,
    bold: bool,
    italic: bool,
    underlined: bool,
    strikethrough: bool,
    obfuscated: bool,
}

impl Style {
    fn codes(&self) -> String {
        let mut s = String::from("§r");
        if let Some(c) = self.color {
            s.push('§');
            s.push(c);
        }
        for (on, code) in [
            (self.bold, 'l'),
            (self.italic, 'o'),
            (self.underlined, 'n'),
            (self.strikethrough, 'm'),
            (self.obfuscated, 'k'),
        ] {
            if on {
                s.push('§');
                s.push(code);
            }
        }
        s
    }
}

/// The nearest of the 16 chat colors to `#rrggbb`.
fn nearest_color(hex: &str) -> Option<char> {
    let n = u32::from_str_radix(hex.strip_prefix('#')?, 16).ok()?;
    let (r, g, b) = ((n >> 16) as i32, (n >> 8 & 0xff) as i32, (n & 0xff) as i32);
    const RGB: [u32; 16] = [
        0x000000, 0x0000aa, 0x00aa00, 0x00aaaa, 0xaa0000, 0xaa00aa, 0xffaa00, 0xaaaaaa, 0x555555,
        0x5555ff, 0x55ff55, 0x55ffff, 0xff5555, 0xff55ff, 0xffff55, 0xffffff,
    ];
    let mut best = (i64::MAX, 'f');
    for (i, c) in RGB.iter().enumerate() {
        let (cr, cg, cb) = ((c >> 16) as i32, (c >> 8 & 0xff) as i32, (c & 0xff) as i32);
        let d = i64::from((r - cr).pow(2) + (g - cg).pow(2) + (b - cb).pow(2));
        if d < best.0 {
            best = (d, COLORS[i].1);
        }
    }
    Some(best.1)
}

impl Game {
    /// Renders a component to legacy text, resolving `score` and `selector` components for
    /// `source`.
    pub(in crate::game) fn component_text(
        &mut self,
        source: CommandSource,
        value: &Value,
    ) -> Result<String, String> {
        let mut out = String::new();
        self.render(source, value, &Style::default(), &mut out, 0)?;
        Ok(out)
    }

    fn render(
        &mut self,
        source: CommandSource,
        value: &Value,
        parent: &Style,
        out: &mut String,
        depth: u32,
    ) -> Result<(), String> {
        if depth > 32 {
            return Err("Text component is nested too deeply".into());
        }
        match value {
            Value::Str(s) => out.push_str(s),
            Value::Num(n) => out.push_str(&if n.fract() == 0.0 { format!("{}", *n as i64) } else { n.to_string() }),
            Value::Bool(b) => out.push_str(&b.to_string()),
            Value::List(items) => {
                // The first element is the parent of the rest.
                let mut first_style = parent.clone();
                for (i, item) in items.iter().enumerate() {
                    if i == 0 {
                        if let Value::Obj(_) = item {
                            first_style = Self::style_of(item, parent);
                        }
                        self.render(source, item, parent, out, depth + 1)?;
                    } else {
                        self.render(source, item, &first_style, out, depth + 1)?;
                    }
                }
            }
            Value::Obj(_) => {
                let style = Self::style_of(value, parent);
                if style != *parent || !out.is_empty() && style != Style::default() {
                    out.push_str(&style.codes());
                }
                let mut text = String::new();
                if let Some(t) = value.get("text") {
                    self.render(source, t, &style, &mut text, depth + 1)?;
                } else if let Some(key) = value.get("translate").and_then(Value::as_str) {
                    let mut args = Vec::new();
                    if let Some(Value::List(list)) = value.get("with").or_else(|| value.get("args")) {
                        for a in list {
                            let mut s = String::new();
                            self.render(source, a, &style, &mut s, depth + 1)?;
                            if style != Style::default() {
                                s.push_str(&style.codes());
                            }
                            args.push(s);
                        }
                    }
                    let fallback = value.get("fallback").and_then(Value::as_str);
                    let format = translation(key).or(fallback).unwrap_or(key);
                    let mut next = args.into_iter();
                    let mut chars = format.chars().peekable();
                    while let Some(c) = chars.next() {
                        if c == '%' {
                            match chars.peek().copied() {
                                Some('s') => {
                                    chars.next();
                                    text.push_str(&next.next().unwrap_or_default());
                                    continue;
                                }
                                Some('%') => {
                                    chars.next();
                                    text.push('%');
                                    continue;
                                }
                                Some(d) if d.is_ascii_digit() => {
                                    // `%1$s`
                                    let mut digits = String::from(d);
                                    chars.next();
                                    while chars.peek().is_some_and(char::is_ascii_digit) {
                                        digits.push(chars.next().unwrap_or('0'));
                                    }
                                    if chars.peek() == Some(&'$') {
                                        chars.next();
                                        chars.next();
                                    }
                                    let _ = digits;
                                    text.push_str(&next.next().unwrap_or_default());
                                    continue;
                                }
                                _ => {}
                            }
                        }
                        text.push(c);
                    }
                } else if let Some(score) = value.get("score") {
                    let name = score.get("name").and_then(Value::as_str).unwrap_or("");
                    let objective = score.get("objective").and_then(Value::as_str).unwrap_or("");
                    let holders = self.holders(source, name)?;
                    let holder = holders.first().cloned().unwrap_or_default();
                    if let Some(s) = self.world.scoreboard.score(&holder, objective) {
                        text.push_str(&s.value.to_string());
                    }
                } else if let Some(sel) = value.get("selector").and_then(Value::as_str) {
                    let found = self.select(source, sel, false).unwrap_or_default();
                    let names: Vec<String> = found.iter().map(|e| self.ent_label(*e)).collect();
                    let sep = match value.get("separator") {
                        Some(sep) => {
                            let mut s = String::new();
                            self.render(source, sep, &Style::default(), &mut s, depth + 1)?;
                            s
                        }
                        None => ", ".into(),
                    };
                    text.push_str(&names.join(&sep));
                } else if let Some(key) = value.get("keybind").and_then(Value::as_str) {
                    text.push_str(key);
                } else if value.get("nbt").is_some() {
                    return Err("NBT text components are not supported".into());
                }
                out.push_str(&text);
                if let Some(Value::List(extra)) = value.get("extra") {
                    for e in extra {
                        self.render(source, e, &style, out, depth + 1)?;
                    }
                }
                if style != *parent {
                    out.push_str(&parent.codes());
                }
            }
        }
        Ok(())
    }

    fn style_of(value: &Value, parent: &Style) -> Style {
        let mut s = parent.clone();
        if let Some(color) = value.get("color").and_then(Value::as_str) {
            s.color = if color == "reset" {
                None
            } else if let Some((_, code)) = COLORS.iter().find(|(n, _)| *n == color) {
                Some(*code)
            } else {
                nearest_color(color).or(s.color)
            };
        }
        let flag = |key: &str, now: bool| value.get(key).map_or(now, Value::truthy);
        s.bold = flag("bold", s.bold);
        s.italic = flag("italic", s.italic);
        s.underlined = flag("underlined", s.underlined);
        s.strikethrough = flag("strikethrough", s.strikethrough);
        s.obfuscated = flag("obfuscated", s.obfuscated);
        s
    }

    /// A component argument (`/tellraw` message, display names) as legacy text.
    pub(in crate::game) fn parse_component(
        &mut self,
        source: CommandSource,
        text: &str,
    ) -> Result<String, String> {
        let value = parse_value(text).map_err(|e| format!("Invalid chat component: {e}"))?;
        self.component_text(source, &value)
    }

    pub(in crate::game) fn cmd_tellraw(&mut self, source: CommandSource, rest: &str) {
        let Some((targets, message)) = super::split_first_token(rest) else {
            self.reply(source, "Usage: /tellraw <targets> <message>");
            return;
        };
        let found = match self.select(source, targets, true) {
            Ok(f) => f,
            Err(e) => return self.fail(source, e),
        };
        let text = match self.parse_component(source, message) {
            Ok(t) => t,
            Err(e) => return self.fail(source, e),
        };
        let mut count = 0;
        for e in found {
            if let Ent::Player(uuid) = e
                && let Some(i) = self.player_index(uuid)
            {
                self.players[i].send(ViewUpdate::SystemMessage(text.clone()));
                count += 1;
            }
        }
        self.finish(count, true);
    }

    pub(in crate::game) fn cmd_title(&mut self, source: CommandSource, rest: &str) {
        let Some((targets, rest)) = super::split_first_token(rest) else {
            self.reply(source, "Usage: /title <targets> clear|reset|title|subtitle|actionbar|times ...");
            return;
        };
        let found = match self.select(source, targets, true) {
            Ok(f) => f,
            Err(e) => return self.fail(source, e),
        };
        let players: Vec<_> = found
            .iter()
            .filter_map(|e| match e {
                Ent::Player(u) => Some(*u),
                _ => None,
            })
            .collect();
        let Some((action, args)) = super::split_first_token(rest) else {
            self.reply(source, "Incorrect argument for command");
            return;
        };
        let who = if players.len() == 1 {
            self.ent_label(found[0])
        } else {
            String::new()
        };
        let many = |single: &str, multiple: &str| {
            if players.len() == 1 {
                single.replace("%s", &who)
            } else {
                multiple.replace("%s", &players.len().to_string())
            }
        };
        match action {
            "clear" | "reset" => {
                let reset = action == "reset";
                for &u in &players {
                    self.cmd.title_times.remove(&u);
                    self.cmd.subtitles.remove(&u);
                    if let Some(i) = self.player_index(u) {
                        self.players[i].send(ViewUpdate::TitleClear { reset });
                    }
                }
                let text = if reset {
                    many("Reset title options for %s", "Reset title options for %s players")
                } else {
                    many("Cleared titles for %s", "Cleared titles for %s players")
                };
                self.reply_success(source, text, true);
            }
            "title" | "subtitle" | "actionbar" => {
                if args.is_empty() {
                    self.reply(source, "Incorrect argument for command");
                    return;
                }
                let text = match self.parse_component(source, args) {
                    Ok(t) => t,
                    Err(e) => return self.fail(source, e),
                };
                for &u in &players {
                    let Some(i) = self.player_index(u) else { continue };
                    match action {
                        "actionbar" => self.players[i].send(ViewUpdate::ActionBar(text.clone())),
                        "subtitle" => {
                            self.cmd.subtitles.insert(u, text.clone());
                        }
                        _ => {
                            let (fade_in, stay, fade_out) =
                                self.cmd.title_times.get(&u).copied().unwrap_or((10, 70, 20));
                            let subtitle = self.cmd.subtitles.remove(&u).unwrap_or_default();
                            self.players[i].send(ViewUpdate::Title {
                                title: text.clone(),
                                subtitle,
                                fade_in,
                                stay,
                                fade_out,
                            });
                        }
                    }
                }
                let line = match action {
                    "title" => many("Showing new title for %s", "Showing new title for %s players"),
                    "subtitle" => many("Showing new subtitle for %s", "Showing new subtitle for %s players"),
                    _ => many("Showing new actionbar title for %s", "Showing new actionbar title for %s players"),
                };
                self.reply_success(source, line, true);
            }
            "times" => {
                let words: Vec<&str> = args.split_whitespace().collect();
                let [a, b, c] = words.as_slice() else {
                    self.reply(source, "Usage: /title <targets> times <fadeIn> <stay> <fadeOut>");
                    return;
                };
                let parse = |w: &str| -> Result<u32, String> {
                    let n = parse_time(w)?;
                    if n < 0 {
                        return Err(format!("Integer must not be less than 0, found {n}"));
                    }
                    Ok(n as u32)
                };
                let times = match (parse(a), parse(b), parse(c)) {
                    (Ok(a), Ok(b), Ok(c)) => (a, b, c),
                    (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return self.fail(source, e),
                };
                for &u in &players {
                    self.cmd.title_times.insert(u, times);
                }
                let line = many(
                    "Changed title display times for %s",
                    "Changed title display times for %s players",
                );
                self.reply_success(source, line, true);
            }
            _ => self.reply(source, "Incorrect argument for command"),
        }
        self.finish(players.len() as i32, true);
    }
}

/// A `time` argument: an integer with an optional `d`, `s` or `t` unit.
pub(in crate::game) fn parse_time(word: &str) -> Result<i32, String> {
    let (number, scale) = match word.chars().last() {
        Some('d') => (&word[..word.len() - 1], 24_000.0),
        Some('s') => (&word[..word.len() - 1], 20.0),
        Some('t') => (&word[..word.len() - 1], 1.0),
        _ => (word, 1.0),
    };
    let value: f32 = number
        .parse()
        .map_err(|_| format!("Invalid float '{word}'"))?;
    Ok((value * scale).round() as i32)
}

//! Typed SNBT parsing and printing and NBT paths, the parts of `/data` that do not touch the world.

use composter_nbt::{Compound, Tag};

const MAX_DEPTH: usize = 64;

fn is_bare(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+')
}

/// Splits the first argument off `text`: a run without whitespace outside brackets and quotes.
/// Used for NBT paths and SNBT values, whose text may hold spaces.
pub(super) fn split_arg(text: &str) -> (&str, &str) {
    let text = text.trim_start();
    let (mut depth, mut quote, mut escaped) = (0i32, None::<char>, false);
    for (index, c) in text.char_indices() {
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
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            c if c.is_whitespace() && depth <= 0 => {
                return (&text[..index], text[index..].trim_start());
            }
            _ => {}
        }
    }
    (text, "")
}

// ---- SNBT ----

struct Parser<'a> {
    text: &'a str,
    pos: usize,
    // Codec input may combine literals and objects. Binary NBT may not.
    provider: bool,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.pos..].chars().next()
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += self.peek().map_or(1, char::len_utf8);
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

    fn error(&self, message: &str) -> String {
        format!("{message} at position {}", self.pos)
    }

    fn quoted(&mut self) -> Result<String, String> {
        let quote = self.peek().ok_or_else(|| self.error("Expected string"))?;
        self.pos += 1;
        let mut out = String::new();
        loop {
            let c = self
                .peek()
                .ok_or_else(|| self.error("Unclosed quoted string"))?;
            self.pos += c.len_utf8();
            if c == quote {
                return Ok(out);
            }
            if c == '\\' {
                let e = self
                    .peek()
                    .ok_or_else(|| self.error("Unclosed quoted string"))?;
                self.pos += e.len_utf8();
                match e {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    's' => out.push(' '),
                    '\\' | '\'' | '"' => out.push(e),
                    _ => return Err(self.error("Invalid escape sequence")),
                }
            } else {
                out.push(c);
            }
        }
    }

    fn bare(&mut self) -> &str {
        let start = self.pos;
        while self.peek().is_some_and(is_bare) {
            self.pos += 1;
        }
        &self.text[start..self.pos]
    }

    fn value(&mut self, depth: usize) -> Result<Tag, String> {
        if depth > MAX_DEPTH {
            return Err("Tag is nested too deeply".into());
        }
        self.skip_ws();
        match self.peek() {
            None => Err(self.error("Expected value")),
            Some('{') => self.compound(depth).map(Tag::Compound),
            Some('[') => self.list(depth),
            Some('"' | '\'') => self.quoted().map(Tag::String),
            Some(_) => {
                let token = self.bare().to_owned();
                if token.is_empty() {
                    return Err(self.error("Expected value"));
                }
                Ok(scalar(&token))
            }
        }
    }

    fn compound(&mut self, depth: usize) -> Result<Compound, String> {
        self.eat('{');
        let mut out = Compound::new();
        if self.eat('}') {
            return Ok(out);
        }
        loop {
            self.skip_ws();
            let key = match self.peek() {
                Some('"' | '\'') => self.quoted()?,
                _ => self.bare().to_owned(),
            };
            if key.is_empty() {
                return Err(self.error("Expected key"));
            }
            if !self.eat(':') {
                return Err(self.error("Expected ':'"));
            }
            let value = self.value(depth + 1)?;
            out.insert(key, value);
            if self.eat(',') {
                continue;
            }
            if self.eat('}') {
                return Ok(out);
            }
            return Err(self.error("Expected '}'"));
        }
    }

    fn list(&mut self, depth: usize) -> Result<Tag, String> {
        self.eat('[');
        self.skip_ws();
        let rest = &self.text[self.pos..];
        for (prefix, kind) in [("B;", 'B'), ("I;", 'I'), ("L;", 'L')] {
            if rest.starts_with(prefix) {
                self.pos += 2;
                return self.array(kind, depth);
            }
        }
        let mut items: Vec<Tag> = Vec::new();
        if self.eat(']') {
            return Ok(Tag::List(items));
        }
        loop {
            let value = self.value(depth + 1)?;
            if !self.provider && let Some(first) = items.first()
                && first.type_id() != value.type_id()
            {
                return Err(self.error(&format!(
                    "Can't insert {} into list of {}",
                    type_name(&value),
                    type_name(first)
                )));
            }
            items.push(value);
            if self.eat(',') {
                continue;
            }
            if self.eat(']') {
                return Ok(Tag::List(items));
            }
            return Err(self.error("Expected ']'"));
        }
    }

    fn array(&mut self, kind: char, depth: usize) -> Result<Tag, String> {
        let mut items = Vec::new();
        if !self.eat(']') {
            loop {
                items.push(self.value(depth + 1)?);
                if self.eat(',') {
                    continue;
                }
                if self.eat(']') {
                    break;
                }
                return Err(self.error("Expected ']'"));
            }
        }
        let bad = |this: &Self| this.error("Can't insert a value of the wrong type into the array");
        match kind {
            'B' => items
                .iter()
                .map(|t| if let Tag::Byte(v) = t { Some(*v) } else { None })
                .collect::<Option<Vec<_>>>()
                .map(Tag::ByteArray),
            'I' => items
                .iter()
                .map(|t| if let Tag::Int(v) = t { Some(*v) } else { None })
                .collect::<Option<Vec<_>>>()
                .map(Tag::IntArray),
            _ => items
                .iter()
                .map(|t| if let Tag::Long(v) = t { Some(*v) } else { None })
                .collect::<Option<Vec<_>>>()
                .map(Tag::LongArray),
        }
        .ok_or_else(|| bad(self))
    }
}

/// `true`/`false`, a suffixed or plain number, else a bare string.
fn scalar(token: &str) -> Tag {
    match token {
        "true" => return Tag::Byte(1),
        "false" => return Tag::Byte(0),
        _ => {}
    }
    let clean: String = token.chars().filter(|&c| c != '_').collect();
    let body = clean.as_str();
    if !body
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'))
    {
        return Tag::String(token.to_owned());
    }
    let last = body.chars().last().unwrap_or(' ').to_ascii_lowercase();
    let int_body = |s: &str| -> Option<i128> {
        let (neg, digits) = match s.strip_prefix('-') {
            Some(d) => (true, d),
            None => (false, s.strip_prefix('+').unwrap_or(s)),
        };
        let value = if let Some(hex) = digits
            .strip_prefix("0x")
            .or_else(|| digits.strip_prefix("0X"))
        {
            i128::from_str_radix(hex, 16).ok()?
        } else if let Some(bin) = digits
            .strip_prefix("0b")
            .or_else(|| digits.strip_prefix("0B"))
        {
            i128::from_str_radix(bin, 2).ok()?
        } else if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            digits.parse::<i128>().ok()?
        } else {
            return None;
        };
        Some(if neg { -value } else { value })
    };
    let plain = |s: &str| {
        s.parse::<f64>()
            .ok()
            .filter(|_| !s.ends_with('.') || s.len() > 1)
    };
    let (head, tail) = body.split_at(body.len() - 1);
    let tagged = match last {
        'b' if !(body.starts_with("0b") && body.len() > 2) => int_body(head)
            .and_then(|v| i8::try_from(v).ok())
            .map(Tag::Byte),
        's' => int_body(head)
            .and_then(|v| i16::try_from(v).ok())
            .map(Tag::Short),
        'l' => int_body(head)
            .and_then(|v| i64::try_from(v).ok())
            .map(Tag::Long),
        'f' if !body.starts_with("0x") => plain(head).map(|v| Tag::Float(v as f32)),
        'd' if !body.starts_with("0x") => plain(head).map(Tag::Double),
        _ => None,
    };
    let _ = tail;
    if let Some(tag) = tagged {
        return tag;
    }
    if let Some(v) = int_body(body)
        && let Ok(v) = i32::try_from(v)
    {
        return Tag::Int(v);
    }
    if body.chars().any(|c| c.is_ascii_digit())
        && (body.contains('.') || body.contains(['e', 'E']))
        && body
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))
        && let Some(v) = plain(body)
    {
        return Tag::Double(v);
    }
    Tag::String(token.to_owned())
}

/// Parses one value and reports an error for trailing text.
pub(in crate::game) fn parse_snbt(text: &str) -> Result<Tag, String> {
    parse_value(text, false)
}

/// Only for read-only context-provider input. A heterogeneous list is
/// immediately consumed by the codec, never written to an NBT record.
pub(super) fn parse_provider_input(text: &str) -> Result<Tag, String> {
    parse_value(text, true)
}

fn parse_value(text: &str, provider: bool) -> Result<Tag, String> {
    let mut parser = Parser { text, pos: 0, provider };
    let value = parser.value(0)?;
    parser.skip_ws();
    if parser.pos < text.len() {
        return Err(parser.error("Trailing data"));
    }
    Ok(value)
}

/// Parses a compound (`/data merge`, `execute if data`, path filters).
pub(in crate::game) fn parse_compound(text: &str) -> Result<Compound, String> {
    match parse_snbt(text)? {
        Tag::Compound(c) => Ok(c),
        _ => Err("Expected compound tag".into()),
    }
}

pub(in crate::game) fn type_name(tag: &Tag) -> &'static str {
    match tag {
        Tag::Byte(_) => "TAG_Byte",
        Tag::Short(_) => "TAG_Short",
        Tag::Int(_) => "TAG_Int",
        Tag::Long(_) => "TAG_Long",
        Tag::Float(_) => "TAG_Float",
        Tag::Double(_) => "TAG_Double",
        Tag::ByteArray(_) => "TAG_Byte_Array",
        Tag::String(_) => "TAG_String",
        Tag::List(_) => "TAG_List",
        Tag::Compound(_) => "TAG_Compound",
        Tag::IntArray(_) => "TAG_Int_Array",
        Tag::LongArray(_) => "TAG_Long_Array",
    }
}

// ---- printing ----

/// `Double.toString` / `Float.toString`: plain decimal in `1e-3 <= |v| < 1e7`, else `1.0E10`.
fn java_float(shortest: &str, magnitude: f64) -> String {
    if magnitude == 0.0 || (1e-3..1e7).contains(&magnitude) {
        if shortest.contains('.') {
            shortest.to_owned()
        } else {
            format!("{shortest}.0")
        }
    } else {
        let (mantissa, exponent) = shortest.split_once('e').unwrap_or((shortest, "0"));
        let mantissa = if mantissa.contains('.') {
            mantissa.to_owned()
        } else {
            format!("{mantissa}.0")
        };
        format!("{mantissa}E{exponent}")
    }
}

fn float_text(value: f64, single: bool) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let magnitude = value.abs();
    let shortest = if single {
        let v = value as f32;
        if (1e-3..1e7).contains(&magnitude) || v == 0.0 {
            format!("{v}")
        } else {
            format!("{v:e}")
        }
    } else if (1e-3..1e7).contains(&magnitude) || value == 0.0 {
        format!("{value}")
    } else {
        format!("{value:e}")
    };
    java_float(&shortest, magnitude)
}

/// `Double.toString`.
pub(in crate::game) fn java_double(value: f64) -> String {
    float_text(value, false)
}

pub(in crate::game) fn quote(text: &str) -> String {
    let quote = if text.contains('"') && !text.contains('\'') {
        '\''
    } else {
        '"'
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// The SNBT text of a tag, as `/data get` prints it.
pub(in crate::game) fn snbt(tag: &Tag) -> String {
    let mut out = String::new();
    write_tag(tag, &mut out);
    out
}

fn write_tag(tag: &Tag, out: &mut String) {
    use std::fmt::Write;
    match tag {
        Tag::Byte(v) => {
            let _ = write!(out, "{v}b");
        }
        Tag::Short(v) => {
            let _ = write!(out, "{v}s");
        }
        Tag::Int(v) => {
            let _ = write!(out, "{v}");
        }
        Tag::Long(v) => {
            let _ = write!(out, "{v}L");
        }
        Tag::Float(v) => {
            out.push_str(&float_text(f64::from(*v), true));
            out.push('f');
        }
        Tag::Double(v) => {
            out.push_str(&float_text(*v, false));
            out.push('d');
        }
        Tag::String(s) => out.push_str(&quote(s)),
        Tag::ByteArray(v) => {
            out.push_str("[B;");
            for (n, e) in v.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{e}B");
            }
            out.push(']');
        }
        Tag::IntArray(v) => {
            out.push_str("[I;");
            for (n, e) in v.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{e}");
            }
            out.push(']');
        }
        Tag::LongArray(v) => {
            out.push_str("[L;");
            for (n, e) in v.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{e}L");
            }
            out.push(']');
        }
        Tag::List(items) => {
            out.push('[');
            for (n, e) in items.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                write_tag(e, out);
            }
            out.push(']');
        }
        Tag::Compound(c) => {
            out.push('{');
            for (n, (key, value)) in c.0.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                if !key.is_empty() && key.chars().all(is_bare) {
                    out.push_str(key);
                } else {
                    out.push_str(&quote(key));
                }
                out.push(':');
                write_tag(value, out);
            }
            out.push('}');
        }
    }
}

// ---- comparison ----

/// `NbtUtils.compareNbt(pattern, tag, true)`: every entry of `pattern` is present in `tag`.
pub(in crate::game) fn matches(pattern: &Tag, tag: &Tag) -> bool {
    match (pattern, tag) {
        (Tag::Compound(p), Tag::Compound(t)) => {
            p.0.iter()
                .all(|(k, pv)| t.get(k).is_some_and(|tv| matches(pv, tv)))
        }
        (Tag::List(p), Tag::List(t)) if p.is_empty() => t.is_empty(),
        (Tag::List(p), Tag::List(t)) => p.iter().all(|pe| t.iter().any(|te| matches(pe, te))),
        _ => pattern == tag,
    }
}

pub(in crate::game) fn merge(target: &mut Compound, source: &Compound) {
    for (key, value) in &source.0 {
        match (value, target.0.get_mut(key)) {
            (Tag::Compound(s), Some(Tag::Compound(t))) => merge(t, s),
            _ => {
                target.0.insert(key.clone(), value.clone());
            }
        }
    }
}

// ---- paths ----

#[derive(Debug, Clone, PartialEq)]
pub(in crate::game) enum Node {
    /// `{...}` at the start: the root must match.
    Root(Compound),
    Key(String),
    /// `key{...}`: the child must match.
    KeyMatch(String, Compound),
    /// `[]`.
    All,
    /// `[n]`.
    Index(i32),
    /// `[{...}]`.
    Filter(Compound),
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::game) struct Path {
    pub nodes: Vec<Node>,
    text: String,
}

impl Path {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut parser = Parser { text, pos: 0, provider: false };
        let mut nodes = Vec::new();
        if parser.peek().is_none() {
            return Err("Invalid NBT path".into());
        }
        let bad = |p: &Parser| format!("Invalid NBT path element at position {}", p.pos);
        let mut first = true;
        while parser.peek().is_some() {
            match parser.peek() {
                Some('{') if first => nodes.push(Node::Root(parser.compound(0)?)),
                Some('[') => {
                    parser.pos += 1;
                    match parser.peek() {
                        Some(']') => {
                            parser.pos += 1;
                            nodes.push(Node::All);
                        }
                        Some('{') => {
                            let filter = parser.compound(0)?;
                            if parser.peek() != Some(']') {
                                return Err(bad(&parser));
                            }
                            parser.pos += 1;
                            nodes.push(Node::Filter(filter));
                        }
                        _ => {
                            let start = parser.pos;
                            while parser
                                .peek()
                                .is_some_and(|c| c.is_ascii_digit() || c == '-')
                            {
                                parser.pos += 1;
                            }
                            let index = parser.text[start..parser.pos]
                                .parse::<i32>()
                                .map_err(|_| bad(&parser))?;
                            if parser.peek() != Some(']') {
                                return Err(bad(&parser));
                            }
                            parser.pos += 1;
                            nodes.push(Node::Index(index));
                        }
                    }
                }
                Some('.') if !first => {
                    parser.pos += 1;
                    if matches!(parser.peek(), None | Some('.' | '[' | '{')) {
                        return Err(bad(&parser));
                    }
                    continue;
                }
                Some(c) if (c == '"' || (is_bare(c) && c != '.')) => {
                    let key = if c == '"' {
                        parser.quoted()?
                    } else {
                        let start = parser.pos;
                        while parser.peek().is_some_and(|c| is_bare(c) && c != '.') {
                            parser.pos += 1;
                        }
                        parser.text[start..parser.pos].to_owned()
                    };
                    if parser.peek() == Some('{') {
                        nodes.push(Node::KeyMatch(key, parser.compound(0)?));
                    } else {
                        nodes.push(Node::Key(key));
                    }
                }
                _ => return Err(bad(&parser)),
            }
            first = false;
            if let Some(c) = parser.peek()
                && !matches!(c, '.' | '[')
            {
                return Err(bad(&parser));
            }
        }
        if nodes.is_empty() {
            return Err("Invalid NBT path".into());
        }
        Ok(Self {
            nodes,
            text: text.to_owned(),
        })
    }
}

fn elements(tag: &Tag) -> Option<Vec<Tag>> {
    match tag {
        Tag::List(v) => Some(v.clone()),
        Tag::ByteArray(v) => Some(v.iter().map(|&e| Tag::Byte(e)).collect()),
        Tag::IntArray(v) => Some(v.iter().map(|&e| Tag::Int(e)).collect()),
        Tag::LongArray(v) => Some(v.iter().map(|&e| Tag::Long(e)).collect()),
        _ => None,
    }
}

fn rebuild(like: &Tag, items: Vec<Tag>) -> Tag {
    match like {
        Tag::ByteArray(_) => Tag::ByteArray(
            items
                .iter()
                .filter_map(|t| if let Tag::Byte(v) = t { Some(*v) } else { None })
                .collect(),
        ),
        Tag::IntArray(_) => Tag::IntArray(
            items
                .iter()
                .filter_map(|t| if let Tag::Int(v) = t { Some(*v) } else { None })
                .collect(),
        ),
        Tag::LongArray(_) => Tag::LongArray(
            items
                .iter()
                .filter_map(|t| if let Tag::Long(v) = t { Some(*v) } else { None })
                .collect(),
        ),
        _ => Tag::List(items),
    }
}

fn resolve_index(index: i32, len: usize) -> Option<usize> {
    let at = if index < 0 {
        i64::try_from(len).ok()? + i64::from(index)
    } else {
        i64::from(index)
    };
    usize::try_from(at).ok().filter(|&at| at < len)
}

fn placeholder(next: Option<&Node>) -> Tag {
    match next {
        Some(Node::All | Node::Index(_) | Node::Filter(_)) => Tag::List(Vec::new()),
        _ => Tag::Compound(Compound::new()),
    }
}

/// The values a path selects.
pub(in crate::game) fn get(root: &Tag, nodes: &[Node]) -> Vec<Tag> {
    let mut copy = root.clone();
    let mut out = Vec::new();
    walk(&mut copy, nodes, false, &mut |t| out.push(t.clone()));
    out
}

/// Visits the selected values mutably; with `create` the missing keys are made on the way.
/// Returns how many values were visited.
pub(in crate::game) fn walk(
    tag: &mut Tag,
    nodes: &[Node],
    create: bool,
    f: &mut dyn FnMut(&mut Tag),
) -> usize {
    let Some((node, rest)) = nodes.split_first() else {
        f(tag);
        return 1;
    };
    match node {
        Node::Root(pattern) => {
            if matches(&Tag::Compound(pattern.clone()), tag) {
                walk(tag, rest, create, f)
            } else {
                0
            }
        }
        Node::Key(key) => {
            let Tag::Compound(c) = tag else { return 0 };
            if !c.0.contains_key(key) {
                if !create {
                    return 0;
                }
                c.0.insert(key.clone(), placeholder(rest.first()));
            }
            c.0.get_mut(key)
                .map_or(0, |child| walk(child, rest, create, f))
        }
        Node::KeyMatch(key, pattern) => {
            let Tag::Compound(c) = tag else { return 0 };
            if !c.0.contains_key(key) {
                if !create {
                    return 0;
                }
                c.0.insert(key.clone(), Tag::Compound(pattern.clone()));
            }
            let Some(child) = c.0.get_mut(key) else {
                return 0;
            };
            if matches(&Tag::Compound(pattern.clone()), child) {
                walk(child, rest, create, f)
            } else {
                0
            }
        }
        Node::All | Node::Index(_) | Node::Filter(_) => {
            let Some(mut items) = elements(tag) else {
                return 0;
            };
            if create && items.is_empty() && matches!(node, Node::All) {
                items.push(placeholder(rest.first()));
            }
            if create
                && matches!(node, Node::Index(i) if usize::try_from(*i).is_ok_and(|i| i == items.len()))
            {
                items.push(placeholder(rest.first()));
            }
            let mut count = 0;
            let selected: Vec<usize> = match node {
                Node::All => (0..items.len()).collect(),
                Node::Index(i) => resolve_index(*i, items.len()).into_iter().collect(),
                Node::Filter(pattern) => {
                    let pattern = Tag::Compound(pattern.clone());
                    (0..items.len())
                        .filter(|&n| matches(&pattern, &items[n]))
                        .collect()
                }
                _ => Vec::new(),
            };
            for n in selected {
                count += walk(&mut items[n], rest, create, f);
            }
            *tag = rebuild(tag, items);
            count
        }
    }
}

/// `NbtPath.remove`: how many values were removed.
pub(in crate::game) fn remove(root: &mut Tag, nodes: &[Node]) -> usize {
    let Some((last, parents)) = nodes.split_last() else {
        return 0;
    };
    let mut removed = 0;
    walk(root, parents, false, &mut |parent| match last {
        Node::Key(key) => {
            if let Tag::Compound(c) = parent
                && c.0.remove(key).is_some()
            {
                removed += 1;
            }
        }
        Node::KeyMatch(key, pattern) => {
            if let Tag::Compound(c) = parent
                && c.0
                    .get(key)
                    .is_some_and(|child| matches(&Tag::Compound(pattern.clone()), child))
            {
                c.0.remove(key);
                removed += 1;
            }
        }
        Node::All | Node::Index(_) | Node::Filter(_) => {
            let Some(mut items) = elements(parent) else {
                return;
            };
            let before = items.len();
            match last {
                Node::All => items.clear(),
                Node::Index(i) => {
                    if let Some(at) = resolve_index(*i, items.len()) {
                        items.remove(at);
                    }
                }
                Node::Filter(pattern) => {
                    let pattern = Tag::Compound(pattern.clone());
                    items.retain(|e| !matches(&pattern, e));
                }
                _ => {}
            }
            removed += before - items.len();
            *parent = rebuild(parent, items);
        }
        Node::Root(_) => {}
    });
    removed
}

/// The numeric value of a tag (`NumericTag.doubleValue`).
pub(in crate::game) fn number(tag: &Tag) -> Option<f64> {
    match tag {
        Tag::Byte(v) => Some(f64::from(*v)),
        Tag::Short(v) => Some(f64::from(*v)),
        Tag::Int(v) => Some(f64::from(*v)),
        Tag::Long(v) => Some(*v as f64),
        Tag::Float(v) => Some(f64::from(*v)),
        Tag::Double(v) => Some(*v),
        _ => None,
    }
}

/// How `/data modify` places values into a list: `(index, items)` or an error text.
pub(in crate::game) fn insert_into(
    list: &mut Tag,
    index: Option<i32>,
    items: &[Tag],
) -> Result<(), String> {
    let Some(mut current) = elements(list) else {
        return Err(format!("Expected a list: got {}", snbt(list)));
    };
    let at = match index {
        None => current.len(),
        Some(i) => {
            let len = i32::try_from(current.len()).map_err(|_| "Invalid list index")?;
            let at = if i < 0 { len + i } else { i };
            usize::try_from(at.clamp(0, len)).unwrap_or(0)
        }
    };
    for (offset, item) in items.iter().enumerate() {
        let wanted = match list {
            Tag::ByteArray(_) => Some(1),
            Tag::IntArray(_) => Some(3),
            Tag::LongArray(_) => Some(4),
            _ => current.first().map(Tag::type_id),
        };
        if let Some(wanted) = wanted
            && wanted != item.type_id()
        {
            return Err(format!(
                "Can't insert {} into list of {}",
                type_name(item),
                match wanted {
                    1 => "TAG_Byte",
                    3 => "TAG_Int",
                    4 => "TAG_Long",
                    _ => current.first().map_or("TAG_End", type_name),
                }
            ));
        }
        current.insert(at + offset, item.clone());
    }
    *list = rebuild(list, current);
    Ok(())
}

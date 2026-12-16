//! Text components.
//!
//! Wire format in 26.3 (verified in `ComponentSerialization` / `ByteBufCodecs.fromCodecTrusted`):
//! - Status response and login disconnect carry the component as a **JSON string**.
//! - Configuration/play packets (disconnect, system chat, player-info display name, ...) carry
//!   it as **network NBT**: a plain string tag for unstyled text, otherwise a compound.
//!
//! This type models literal text with a basic style and children. Non-literal components
//! received from the network (translatable etc.) are reduced to their plain text on decode.

use composter_nbt::{Compound, Tag};
use serde_json::{Map, Value};

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Component {
    pub text: String,
    /// Color name (`red`) or `#RRGGBB`.
    pub color: Option<String>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underlined: Option<bool>,
    pub strikethrough: Option<bool>,
    pub obfuscated: Option<bool>,
    pub extra: Vec<Component>,
}

impl Component {
    pub fn text(text: impl Into<String>) -> Self {
        Component {
            text: text.into(),
            ..Default::default()
        }
    }

    pub fn colored(text: impl Into<String>, color: impl Into<String>) -> Self {
        Component {
            text: text.into(),
            color: Some(color.into()),
            ..Default::default()
        }
    }

    /// Parses legacy `§` formatting codes into a styled [`Component`].
    /// Returns a plain component with no overhead when `text` contains no `§`.
    pub fn from_legacy(text: &str) -> Self {
        if !text.contains('§') {
            return Component::text(text);
        }
        let mut parts: Vec<Component> = Vec::new();
        let mut cur = Component::default();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '§'
                && let Some(&code) = chars.peek()
            {
                let code_lower = code.to_ascii_lowercase();
                let color = match code_lower {
                    '0' => Some("black"),
                    '1' => Some("dark_blue"),
                    '2' => Some("dark_green"),
                    '3' => Some("dark_aqua"),
                    '4' => Some("dark_red"),
                    '5' => Some("dark_purple"),
                    '6' => Some("gold"),
                    '7' => Some("gray"),
                    '8' => Some("dark_gray"),
                    '9' => Some("blue"),
                    'a' => Some("green"),
                    'b' => Some("aqua"),
                    'c' => Some("red"),
                    'd' => Some("light_purple"),
                    'e' => Some("yellow"),
                    'f' => Some("white"),
                    _ => None,
                };
                if color.is_some() || matches!(code_lower, 'k' | 'l' | 'm' | 'n' | 'o' | 'r') {
                    chars.next();
                    if !cur.text.is_empty() {
                        parts.push(cur.clone());
                        cur.text.clear();
                    }
                    if let Some(col) = color {
                        cur = Component {
                            color: Some(col.to_string()),
                            ..Default::default()
                        };
                    } else {
                        match code_lower {
                            'k' => cur.obfuscated = Some(true),
                            'l' => cur.bold = Some(true),
                            'm' => cur.strikethrough = Some(true),
                            'n' => cur.underlined = Some(true),
                            'o' => cur.italic = Some(true),
                            'r' => cur = Component::default(),
                            _ => {}
                        }
                    }
                    continue;
                }
            }
            cur.text.push(c);
        }
        if !cur.text.is_empty() {
            parts.push(cur);
        }
        match parts.len() {
            0 => Component::default(),
            1 => parts.pop().unwrap(),
            _ => Component {
                extra: parts,
                ..Default::default()
            },
        }
    }

    fn is_plain(&self) -> bool {
        self.color.is_none()
            && self.bold.is_none()
            && self.italic.is_none()
            && self.underlined.is_none()
            && self.strikethrough.is_none()
            && self.obfuscated.is_none()
            && self.extra.is_empty()
    }

    /// Text without any formatting, children appended in order.
    pub fn plain_text(&self) -> String {
        let mut s = self.text.clone();
        for e in &self.extra {
            s.push_str(&e.plain_text());
        }
        s
    }

    /// NBT form used outside of status/login.
    pub fn to_nbt(&self) -> Tag {
        if self.is_plain() {
            return Tag::String(self.text.clone());
        }
        self.to_nbt_compound()
    }

    fn to_nbt_compound(&self) -> Tag {
        let mut c = Compound::new().with("text", self.text.as_str());
        if let Some(v) = &self.color {
            c.insert("color", v.as_str());
        }
        for (k, v) in self.flags() {
            if let Some(b) = v {
                c.insert(k, b);
            }
        }
        if !self.extra.is_empty() {
            // An NBT list holds one tag type only: if any child needs a compound, all do.
            let all_plain = self.extra.iter().all(Component::is_plain);
            let items = self
                .extra
                .iter()
                .map(|e| {
                    if all_plain {
                        e.to_nbt()
                    } else {
                        e.to_nbt_compound()
                    }
                })
                .collect();
            c.insert("extra", Tag::List(items));
        }
        Tag::Compound(c)
    }

    fn flags(&self) -> [(&'static str, Option<bool>); 5] {
        [
            ("bold", self.bold),
            ("italic", self.italic),
            ("underlined", self.underlined),
            ("strikethrough", self.strikethrough),
            ("obfuscated", self.obfuscated),
        ]
    }

    pub fn from_nbt(tag: &Tag) -> Component {
        Self::from_nbt_depth(tag, 0)
    }

    fn from_nbt_depth(tag: &Tag, depth: usize) -> Component {
        match tag {
            Tag::String(s) => Component::text(s.clone()),
            Tag::List(items) => {
                // A list is "first element with the rest as siblings".
                let mut it = items.iter().filter(|_| depth < 32);
                let mut c = it
                    .next()
                    .map(|t| Self::from_nbt_depth(t, depth + 1))
                    .unwrap_or_default();
                c.extra
                    .extend(it.map(|t| Self::from_nbt_depth(t, depth + 1)));
                c
            }
            Tag::Compound(c) if depth < 32 => {
                let text = c
                    .get_str("text")
                    .or_else(|| c.get_str("translate"))
                    .unwrap_or_default()
                    .to_owned();
                let flag = |k: &str| match c.get(k) {
                    Some(Tag::Byte(b)) => Some(*b != 0),
                    _ => None,
                };
                let extra = match c.get("extra") {
                    Some(Tag::List(items)) => items
                        .iter()
                        .map(|t| Self::from_nbt_depth(t, depth + 1))
                        .collect(),
                    _ => Vec::new(),
                };
                Component {
                    text,
                    color: c.get_str("color").map(str::to_owned),
                    bold: flag("bold"),
                    italic: flag("italic"),
                    underlined: flag("underlined"),
                    strikethrough: flag("strikethrough"),
                    obfuscated: flag("obfuscated"),
                    extra,
                }
            }
            Tag::Byte(v) => Component::text(v.to_string()),
            Tag::Short(v) => Component::text(v.to_string()),
            Tag::Int(v) => Component::text(v.to_string()),
            Tag::Long(v) => Component::text(v.to_string()),
            _ => Component::default(),
        }
    }

    /// JSON form used in status responses and login disconnects.
    pub fn to_json(&self) -> Value {
        if self.is_plain() {
            return Value::String(self.text.clone());
        }
        let mut m = Map::new();
        m.insert("text".into(), Value::String(self.text.clone()));
        if let Some(v) = &self.color {
            m.insert("color".into(), Value::String(v.clone()));
        }
        for (k, v) in self.flags() {
            if let Some(b) = v {
                m.insert(k.into(), Value::Bool(b));
            }
        }
        if !self.extra.is_empty() {
            m.insert(
                "extra".into(),
                Value::Array(self.extra.iter().map(Component::to_json).collect()),
            );
        }
        Value::Object(m)
    }

    pub fn from_json(v: &Value) -> Component {
        Self::from_json_depth(v, 0)
    }

    fn from_json_depth(v: &Value, depth: usize) -> Component {
        match v {
            Value::String(s) => Component::text(s.clone()),
            Value::Array(items) if depth < 32 => {
                let mut it = items.iter();
                let mut c = it
                    .next()
                    .map(|t| Self::from_json_depth(t, depth + 1))
                    .unwrap_or_default();
                c.extra
                    .extend(it.map(|t| Self::from_json_depth(t, depth + 1)));
                c
            }
            Value::Object(o) if depth < 32 => {
                let flag = |k: &str| o.get(k).and_then(Value::as_bool);
                Component {
                    text: o
                        .get("text")
                        .or_else(|| o.get("translate"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    color: o.get("color").and_then(Value::as_str).map(str::to_owned),
                    bold: flag("bold"),
                    italic: flag("italic"),
                    underlined: flag("underlined"),
                    strikethrough: flag("strikethrough"),
                    obfuscated: flag("obfuscated"),
                    extra: o
                        .get("extra")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .map(|t| Self::from_json_depth(t, depth + 1))
                                .collect()
                        })
                        .unwrap_or_default(),
                }
            }
            Value::Number(n) => Component::text(n.to_string()),
            Value::Bool(b) => Component::text(b.to_string()),
            _ => Component::default(),
        }
    }

    pub fn to_json_string(&self) -> String {
        self.to_json().to_string()
    }
}

impl From<&str> for Component {
    fn from(s: &str) -> Self {
        Component::text(s)
    }
}
impl From<String> for Component {
    fn from(s: String) -> Self {
        Component::text(s)
    }
}

/// NBT-on-the-wire form (configuration and play states).
impl Encode for Component {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_nbt(&self.to_nbt())
    }
}
impl Decode for Component {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(Component::from_nbt(&r.nbt()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_children_are_all_compounds() {
        let c = Component {
            text: "a".into(),
            extra: vec![Component::text("plain"), Component::colored("red", "red")],
            ..Default::default()
        };
        let Tag::Compound(root) = c.to_nbt() else {
            panic!("expected a compound")
        };
        let Some(Tag::List(items)) = root.get("extra") else {
            panic!("expected an extra list")
        };
        assert!(items.iter().all(|t| matches!(t, Tag::Compound(_))));

        let mut bytes = Vec::new();
        c.encode(&mut bytes).unwrap();
        let back = Component::decode(&mut Reader::new(&bytes)).unwrap();
        assert_eq!(back.plain_text(), "aplainred");
        assert_eq!(back.extra[0], Component::text("plain"));
        assert_eq!(back.extra[1], Component::colored("red", "red"));
    }

    #[test]
    fn all_plain_children_stay_strings() {
        let c = Component {
            extra: vec![Component::text("x"), Component::text("y")],
            ..Default::default()
        };
        let Tag::Compound(root) = c.to_nbt() else {
            panic!()
        };
        let Some(Tag::List(items)) = root.get("extra") else {
            panic!()
        };
        assert!(items.iter().all(|t| matches!(t, Tag::String(_))));
    }
}

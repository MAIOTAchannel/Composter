//! Whitelisted fields of BannerBlockEntity and SkullBlockEntity (Java 26.3).
//! Store their canonical network NBT bytes for Eq, including arbitrary floating point
//! bit patterns in plugin data. Never expose PublicBukkitValues in a client update.
use composter_nbt::{Compound, Tag};

const BANNER: &str = "minecraft:banner";
const SKULL: &str = "minecraft:skull";
const PDC: &str = "PublicBukkitValues";
const MAX: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoration {
    id: &'static str,
    data: Vec<u8>,
}

fn identifier(value: &str) -> bool {
    if value.contains(':') {
        crate::valid_level_key(value)
    } else {
        crate::valid_level_key(&format!("minecraft:{value}"))
    }
}

fn valid_profile(tag: &Tag) -> bool {
    match tag {
        Tag::String(s) => !s.is_empty() && s.chars().count() <= 16,
        Tag::Compound(c) => {
            c.get("name").is_none_or(|v| matches!(v, Tag::String(s) if s.chars().count() <= 16))
                && c.get("id").is_none_or(|v| matches!(v, Tag::IntArray(a) if a.len() == 4))
                && c.get("properties").is_none_or(|v| matches!(v, Tag::List(items)
                    if items.iter().all(|p| matches!(p, Tag::Compound(prop)
                        if prop.get_str("name").is_some() && prop.get_str("value").is_some()))))
        }
        _ => false,
    }
}

fn valid_layer(tag: &Tag) -> bool {
    matches!(tag, Tag::Compound(c)
        if c.get_str("pattern").is_some_and(identifier)
            && c.get_str("color").is_some_and(|color| crate::DYE_NAMES.contains(&color)))
}

impl Decoration {
    pub fn id(&self) -> &'static str {
        self.id
    }

    fn keys(id: &str) -> Option<&'static [&'static str]> {
        match id {
            BANNER => Some(&["patterns", "CustomName", PDC]),
            SKULL => Some(&["profile", "note_block_sound", "custom_name", PDC]),
            _ => None,
        }
    }

    /// Unsupported legacy / malformed payloads must stay opaque on disk.
    pub fn capture(id: &str, entry: &Compound) -> Option<Self> {
        if ["Patterns", "SkullOwner", "Owner"].iter().any(|k| entry.get(k).is_some()) {
            return None;
        }
        let mut fields = Compound::new();
        for &key in Self::keys(id)? {
            let Some(v) = entry.get(key) else { continue };
            let valid = match key {
                "patterns" => matches!(v, Tag::List(layers) if layers.iter().all(valid_layer)),
                "profile" => valid_profile(v),
                "note_block_sound" => matches!(v, Tag::String(s) if identifier(s)),
                PDC => matches!(v, Tag::Compound(_)),
                _ => true, // keep complex, unmodified name components
            };
            if !valid {
                return None;
            }
            fields.insert(key, v.clone());
        }
        let mut data = Vec::new();
        composter_nbt::write_network(&Tag::Compound(fields), &mut data).ok()?;
        (data.len() <= MAX).then_some(Self { id: if id == BANNER { BANNER } else { SKULL }, data })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn fields(&self) -> Compound {
        let Ok(Tag::Compound(c)) = composter_nbt::read_network(&mut self.bytes(), Default::default()) else {
            unreachable!("validated decoration payload")
        };
        c
    }

    pub fn client_fields(&self) -> Compound {
        let mut c = self.fields();
        c.0.remove(PDC);
        c
    }

    pub fn apply(&self, out: &mut Compound) {
        for &k in Self::keys(self.id).unwrap() {
            out.0.remove(k);
        }
        out.0.extend(self.fields().0);
    }

    /// Only changed fields cross the bridge. A zero byte means explicit removal;
    /// a missing field leaves the current value (including signed profiles) untouched.
    pub fn updated(&self, bytes: &[u8]) -> Option<Self> {
        let mut input = bytes;
        let Tag::Compound(delta) = composter_nbt::read_network(&mut input, Default::default()).ok()? else {
            return None;
        };
        if !input.is_empty() {
            return None;
        }
        let mut next = self.fields();
        for (k, v) in delta.0 {
            if !matches!((self.id, k.as_str()),
                (_, PDC) | (BANNER, "patterns") | (SKULL, "profile" | "note_block_sound")) {
                return None;
            }
            if v == Tag::Byte(0) {
                next.0.remove(&k);
            } else {
                next.insert(k, v);
            }
        }
        Self::capture(self.id, &next)
    }
}

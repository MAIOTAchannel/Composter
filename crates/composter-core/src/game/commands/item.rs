use std::collections::HashSet;

use crate::session::{Enchantment, ItemMeta, ItemStack};
use composter_data::{enchantments, items};

/// Split at top-level separators while preserving spaces and commas inside component values.
pub(super) fn fields(input: &str, separator: impl Fn(char) -> bool) -> Result<Vec<&str>, String> {
    let mut parts = Vec::new();
    let mut closing = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    let mut start = 0;
    for (offset, ch) in input.char_indices() {
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == delimiter {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '[' => closing.push(']'),
            '{' => closing.push('}'),
            ']' | '}' if closing.pop() != Some(ch) => {
                return Err("Unexpected closing delimiter".into());
            }
            _ if closing.is_empty() && separator(ch) => {
                if start < offset {
                    parts.push(input[start..offset].trim());
                } else if !ch.is_whitespace() {
                    return Err("Expected a value between separators".into());
                }
                start = offset + ch.len_utf8();
            }
            _ => {}
        }
    }
    if quote.is_some() || !closing.is_empty() {
        return Err("Unterminated component value".into());
    }
    if start < input.len() {
        parts.push(input[start..].trim());
    }
    Ok(parts)
}

fn text(input: &str) -> Result<String, String> {
    let input = input.trim();
    let Some(c) = input.chars().next() else {
        return Err("Expected text".into());
    };
    if c != '\'' && c != '"' {
        if input
            .chars()
            .all(|x| x.is_alphanumeric() || "+-_.".contains(x))
        {
            return Ok(input.into());
        }
        return Err("Expected a literal text component".into());
    }
    let inner = input
        .get(1..input.len().saturating_sub(1))
        .filter(|_| input.ends_with(c))
        .ok_or("Unterminated text")?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == c {
            return Err("Unexpected quote in text".into());
        }
        out.push(if ch == '\\' {
            match chars.next() {
                Some(escaped) if escaped == '\\' || escaped == c => escaped,
                _ => return Err("Invalid escape".into()),
            }
        } else {
            ch
        });
    }
    Ok(out)
}

fn identifier(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    }
}

/// `PotionContents.CODEC`: either the bare potion id or `{potion:<id>}`; only the base potion is
/// read here.
fn potion_contents(value: &str) -> Result<String, String> {
    let text = |v: &str| {
        if v.starts_with(['"', '\'']) {
            text(v)
        } else {
            Ok(v.to_owned())
        }
    };
    let name = match value.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        None => text(value)?,
        Some(body) => {
            let mut found = None;
            for field in fields(body, |c| c == ',')? {
                let (key, v) = field.split_once(':').ok_or("Expected key:value")?;
                match key.trim().trim_matches('"') {
                    "potion" => found = Some(text(v.trim())?),
                    other => return Err(format!("Unsupported potion_contents field: {other}")),
                }
            }
            found.ok_or("Expected a potion")?
        }
    };
    let name = identifier(&name);
    composter_data::alchemy::potion_by_name(name.strip_prefix("minecraft:").unwrap_or(&name))
        .ok_or_else(|| format!("Unknown potion: {name}"))?;
    Ok(name)
}

pub(super) fn parse(input: &str) -> Result<ItemStack, String> {
    let (name, components) = match input.split_once('[') {
        None => (input, None),
        Some((name, rest)) => (
            name,
            Some(rest.strip_suffix(']').ok_or("Unclosed component list")?),
        ),
    };
    let item = items::id(&identifier(&name.to_ascii_lowercase()))
        .filter(|&i| i != 0 && items::max_stack_size(i) > 0)
        .ok_or_else(|| format!("Unknown item: {name}"))?;
    let mut stack = ItemStack::new(item, 1);
    let mut meta = ItemMeta::default();
    let mut seen = HashSet::new();
    let mut potion = None;
    let mut adventure = Vec::new();
    for component in fields(components.unwrap_or(""), |c| c == ',')? {
        let (key, value) = component
            .split_once('=')
            .ok_or("Expected component=value")?;
        let key = key.trim().strip_prefix("minecraft:").unwrap_or(key.trim());
        let value = value.trim();
        if !seen.insert(key) {
            return Err(format!("Duplicate component: {key}"));
        }
        match key {
            "custom_name" => meta.custom_name = Some(text(value)?),
            "damage" => stack.damage = value.parse().map_err(|_| "Invalid damage")?,
            "unbreakable" if value == "{}" => meta.unbreakable = true,
            "lore" => {
                let list = value
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .ok_or("Expected a lore list")?;
                meta.lore = fields(list, |c| c == ',')?
                    .into_iter()
                    .map(text)
                    .collect::<Result<_, _>>()?;
            }
            "enchantments" => {
                let entries = value
                    .strip_prefix('{')
                    .and_then(|s| s.strip_suffix('}'))
                    .ok_or("Expected an enchantment map")?;
                for entry in fields(entries, |c| c == ',')? {
                    let (key, level) = entry
                        .rsplit_once(':')
                        .ok_or("Expected an enchantment level")?;
                    let name = identifier(&text(key.trim())?);
                    let id = enchantments::id(&name)
                        .ok_or_else(|| format!("Unknown enchantment: {name}"))?;
                    meta.enchantments.push(Enchantment {
                        id: id as u16,
                        level: level
                            .trim()
                            .parse()
                            .map_err(|_| "Invalid enchantment level")?,
                    });
                }
            }
            "can_place_on" | "can_break" => {
                // Check that each predicate has exactly one key before SNBT
                // parsing (the general compound reader accepts duplicate keys).
                let alternatives = if let Some(body) = value.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                    fields(body, |c| c == ',')?
                } else {
                    vec![value]
                };
                for alternative in alternatives {
                    let body = alternative.strip_prefix('{').and_then(|s| s.strip_suffix('}'))
                        .ok_or("Expected a block predicate")?;
                    if fields(body, |c| c == ',')?.len() != 1 {
                        return Err("Expected only a blocks field".into());
                    }
                }
                let tag = super::nbt::parse_snbt(value)?;
                crate::adventure::literals(&tag).ok_or("Expected 1-16 distinct literal block names")?;
                adventure.push((identifier(key), tag));
            }
            "potion_contents" => potion = Some(potion_contents(value)?),
            _ => return Err(format!("Unsupported item component or value: {key}")),
        }
    }
    if meta != ItemMeta::default() {
        stack.meta = Some(meta.into());
    }
    for (key, tag) in adventure {
        crate::components::set(&mut stack, &key, Some(tag));
    }
    if let Some(name) = potion {
        crate::potion::set_contents(&mut stack, Some(&crate::potion::PotionContents::of_potion(&name)));
    }
    super::super::inventory::sanitize_stack(&stack).ok_or("Invalid component value".into())
}

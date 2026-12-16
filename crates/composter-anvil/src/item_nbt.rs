//! Item stacks <-> vanilla 26.3 NBT (`ItemStack.MAP_CODEC`, `ItemStackWithSlot.CODEC`).
//!
//! A stack is stored as `{id: "minecraft:...", count: <int 1..=99>, components: {...}}`; a
//! container or inventory entry carries an additional `Slot` byte. The modelled data maps to
//! these components (`DataComponents`):
//!
//! | `ItemStack` / `ItemMeta` | component                                   |
//! | ------------------------ | ------------------------------------------- |
//! | `damage`                 | `minecraft:damage` (int, only when > 0)     |
//! | `custom_name`            | `minecraft:custom_name` (text component)    |
//! | `lore`                   | `minecraft:lore` (list of text components)  |
//! | `enchantments`           | `minecraft:enchantments` (`{id: level}`)    |
//! | `unbreakable`            | `minecraft:unbreakable` (empty compound)    |
//!
//! For gameplay and client rendering, text components also have a plain-text projection.
//! The stack retains the disk components that the model cannot reconstruct, including styled
//! text, unknown components and enchantments, and component removal markers. Those follow
//! the stack when it moves slots, splits, or changes count or damage.
//!
//! Unknown items, malformed stacks and out-of-range counts never fail a load; the stack is
//! skipped and counted in the same report.

use std::sync::Arc;

use composter_nbt::{Compound, Tag};
use composter_world::{Enchantment, ItemDiskComponents, ItemMeta, ItemStack};

/// Largest count vanilla accepts (`ExtraCodecs.intRange(1, 99)`).
pub(crate) const MAX_COUNT: i64 = 99;
/// Lines of lore vanilla accepts (`ItemLore.MAX_LINES`).
const MAX_LORE_LINES: usize = 256;
/// Longest text kept in names and lore lines (characters). Vanilla allows more; the cap keeps
/// every string far below the 65535-byte limit of an NBT string.
const MAX_TEXT_CHARS: usize = 8192;
/// Most `Items` entries looked at per container (the real maximum is 256 slots).
pub(crate) const MAX_ENTRIES: usize = 4096;
/// Deepest nesting of text components that is followed.
const MAX_TEXT_DEPTH: usize = 16;
/// Invalid stacks skipped while loading. Logged once per load.
#[derive(Debug, Default, Clone)]
pub(crate) struct LoadReport {
    /// Stacks (or slots) skipped because they were unknown or invalid.
    pub skipped_stacks: u32,
    /// Why the first skipped stack was skipped.
    first_skip: Option<String>,
}

impl LoadReport {
    pub(crate) fn skip(&mut self, why: impl Into<String>) {
        self.skipped_stacks = self.skipped_stacks.saturating_add(1);
        self.first_skip.get_or_insert_with(|| why.into());
    }

    /// Logs one warning (when there is anything to say) for the load of `what`.
    pub(crate) fn warn(&self, what: &str) {
        if self.skipped_stacks > 0 {
            tracing::warn!(
                "{what}: skipped {} unknown or invalid item stack(s), first: {}",
                self.skipped_stacks,
                self.first_skip.as_deref().unwrap_or("?")
            );
        }
    }
}

/// Result of decoding one stack compound.
#[derive(Debug, PartialEq)]
pub(crate) enum Decoded {
    Stack(ItemStack),
    /// An explicitly empty stack (`{}` or count 0): not an error, just nothing.
    Empty,
}

/// Decodes `{id, count, components}`. `Err` carries the reason the stack cannot be used.
pub(crate) fn decode_stack(tag: &Tag) -> Result<Decoded, String> {
    let Tag::Compound(c) = tag else {
        return Err("item entry is not a compound".to_string());
    };
    decode_compound(c)
}

fn decode_compound(c: &Compound) -> Result<Decoded, String> {
    decode_compound_with_portable_contents(c, true)
}

fn decode_compound_with_portable_contents(
    c: &Compound,
    allow_container: bool,
) -> Result<Decoded, String> {
    let id_tag = c.get("id");
    if id_tag.is_none() && c.get("count").is_none_or(|t| int_of(t) == Some(0)) {
        // Vanilla's optional codec: an empty compound is the empty stack.
        let has_other = c.0.keys().any(|k| k != "Slot");
        if !has_other {
            return Ok(Decoded::Empty);
        }
    }
    let Some(name) = id_tag.and_then(Tag::as_str) else {
        return Err("item entry without an `id`".to_string());
    };
    let Some(item) = composter_data::items::id(&normalize_id(name)) else {
        return Err(format!("unknown item `{name}`"));
    };
    if composter_data::items::name(item) == Some("minecraft:air") {
        return Ok(Decoded::Empty);
    }
    let count = match c.get("count") {
        None => 1,
        Some(t) => int_of(t).ok_or_else(|| "`count` is not a number".to_string())?,
    };
    if count == 0 {
        return Ok(Decoded::Empty);
    }
    if !(1..=MAX_COUNT).contains(&count) {
        return Err(format!("count {count} of `{name}` is outside 1..=99"));
    }
    let mut stack = ItemStack::new(item, count as u8);
    let mut meta = ItemMeta::default();
    match c.get("components") {
        None => {}
        Some(Tag::Compound(components)) => {
            for (key, value) in &components.0 {
                match key.as_str() {
                    "minecraft:damage" | "damage" => {
                        let max = composter_data::items::max_damage(item);
                        if let Some(d) = int_of(value)
                            && max > 0
                        {
                            stack.damage = d.clamp(0, i64::from(max)) as u16;
                        }
                    }
                    "minecraft:custom_name" | "custom_name" => {
                        let text = flatten_text(value);
                        meta.custom_name_component = composter_world::NameComponent::of(&text, value);
                        meta.custom_name = Some(text);
                    }
                    "minecraft:lore" | "lore" => {
                        if let Tag::List(lines) = value {
                            meta.lore = lines
                                .iter()
                                .take(MAX_LORE_LINES)
                                .map(flatten_text)
                                .collect();
                        }
                    }
                    "minecraft:enchantments" | "enchantments" => {
                        meta.enchantments = decode_enchantments(value);
                    }
                    "minecraft:stored_enchantments" | "stored_enchantments" => {
                        meta.stored_enchantments = decode_enchantments(value);
                    }
                    "minecraft:repair_cost" | "repair_cost" => {
                        if let Some(cost) = int_of(value) {
                            meta.repair_cost = cost.clamp(0, i64::from(i32::MAX)) as u32;
                        }
                    }
                    "minecraft:unbreakable" | "unbreakable" => {
                        if matches!(value, Tag::Compound(_)) {
                            meta.unbreakable = true;
                        }
                    }
                    "minecraft:container" | "container"
                        if allow_container && composter_data::items::is_shulker_box(item) =>
                    {
                        meta.container = decode_portable_contents(value);
                    }
                    _ => {}
                }
            }
            let modeled = modeled_components(stack.item, stack.damage, &meta);
            let preserved = Compound(
                components
                    .0
                    .iter()
                    .filter(|(key, value)| modeled.get(&normalize_id(key)) != Some(*value))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            );
            if !preserved.is_empty() {
                meta.disk_components =
                    Some(ItemDiskComponents::from_nbt(preserved).map_err(|e| {
                        format!("invalid preserved item components of `{name}`: {e}")
                    })?);
            }
        }
        Some(_) => return Err(format!("`components` of `{name}` is not a compound")),
    }
    if meta != ItemMeta::default() {
        stack.meta = Some(Arc::new(meta));
    }
    Ok(Decoded::Stack(stack))
}

/// Encode the same 27-slot component used by Anvil and the Bukkit bridge.
/// A malformed, unknown or nested item must not disappear from this list.
pub fn portable_contents_tag(slots: &[Option<ItemStack>], previous: Option<&Tag>) -> Option<Tag> {
    if let Some(raw) = previous
        && decode_portable_contents(raw).as_deref() == Some(slots)
    {
        return Some(raw.clone());
    }
    if slots.len() > 27 {
        return None;
    }
    let mut entries = Vec::new();
    for (slot, stack) in slots.iter().enumerate() {
        let Some(stack) = stack else { continue };
        if composter_data::items::is_shulker_box(stack.item) || !(1..=99).contains(&stack.count) {
            return None;
        }
        entries.push(Tag::Compound(
            Compound::new()
                .with("slot", slot as i32)
                .with("item", encode_stack(stack, None)?),
        ));
    }
    Some(Tag::List(entries))
}

/// Return only a nonempty list with a lossless, canonical round trip. Other
/// representations remain disk components so the core's opaque-item guard
/// keeps rejecting placement instead of dropping unmodelled contents.
pub fn canonical_portable_contents(tag: &Tag) -> Option<Arc<[Option<ItemStack>]>> {
    let slots = decode_portable_contents(tag)?;
    (portable_contents_tag(&slots, None).as_ref() == Some(tag)).then_some(slots)
}

fn decode_portable_contents(tag: &Tag) -> Option<Arc<[Option<ItemStack>]>> {
    let Tag::List(entries) = tag else {
        return None;
    };
    if entries.len() > 27 {
        return None;
    }
    let mut slots = vec![None; 27];
    for entry in entries {
        let entry = entry.as_compound()?;
        let slot = usize::try_from(entry.get_i32("slot")?).ok()?;
        let dest = slots.get_mut(slot)?;
        if dest.is_some() {
            return None;
        }
        let item = entry.get("item")?;
        let Decoded::Stack(stack) = (match item {
            Tag::String(name) => decode_compound_with_portable_contents(
                &Compound::new().with("id", name.as_str()),
                false,
            ),
            Tag::Compound(stack) => decode_compound_with_portable_contents(stack, false),
            _ => return None,
        })
        .ok()?
        else {
            return None;
        };
        if composter_data::items::is_shulker_box(stack.item) {
            return None;
        }
        *dest = Some(stack);
    }
    slots.iter().any(Option::is_some).then(|| slots.into())
}

fn normalize_id(name: &str) -> String {
    if name.contains(':') {
        name.to_string()
    } else {
        format!("minecraft:{name}")
    }
}

fn decode_enchantments(tag: &Tag) -> Vec<Enchantment> {
    let Tag::Compound(map) = tag else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, level) in &map.0 {
        let id = composter_data::enchantments::id(&normalize_id(name));
        match (id, int_of(level)) {
            (Some(id), Some(l)) if (1..=255).contains(&l) => out.push(Enchantment {
                id: id as u16,
                level: l as u8,
            }),
            _ => {}
        }
    }
    out
}

/// Integer value of any integer tag.
pub(crate) fn int_of(tag: &Tag) -> Option<i64> {
    match tag {
        Tag::Byte(v) => Some(i64::from(*v)),
        Tag::Short(v) => Some(i64::from(*v)),
        Tag::Int(v) => Some(i64::from(*v)),
        Tag::Long(v) => Some(*v),
        _ => None,
    }
}

/// Plain text of a text component in NBT form.
pub(crate) fn flatten_text(tag: &Tag) -> String {
    let mut out = String::new();
    flatten_into(tag, &mut out, 0);
    truncate_chars(&mut out, MAX_TEXT_CHARS);
    out
}

fn flatten_into(tag: &Tag, out: &mut String, depth: usize) {
    if depth > MAX_TEXT_DEPTH || out.len() > MAX_TEXT_CHARS * 4 {
        return;
    }
    match tag {
        Tag::String(s) => out.push_str(s),
        Tag::List(items) => {
            for item in items {
                flatten_into(item, out, depth + 1);
            }
        }
        // A list of mixed element types is stored with every non-compound element wrapped
        // as `{"": element}` (`ListTag.write`); unwrap it.
        Tag::Compound(c) if c.len() == 1 && c.get("").is_some() => {
            if let Some(inner) = c.get("") {
                flatten_into(inner, out, depth + 1);
            }
        }
        Tag::Compound(c) => {
            if let Some(text) = c.get_str("text") {
                out.push_str(text);
            } else if let Some(key) = c.get_str("translate") {
                out.push_str(c.get_str("fallback").unwrap_or(key));
            } else if let Some(key) = c.get_str("keybind") {
                out.push_str(key);
            } else if let Some(sel) = c.get_str("selector") {
                out.push_str(sel);
            }
            if let Some(Tag::List(extra)) = c.get("extra") {
                for item in extra {
                    flatten_into(item, out, depth + 1);
                }
            }
        }
        _ => {}
    }
}

fn truncate_chars(s: &mut String, max: usize) {
    if let Some((i, _)) = s.char_indices().nth(max) {
        s.truncate(i);
    }
}

fn limited(text: &str) -> String {
    let mut s = text.to_string();
    truncate_chars(&mut s, MAX_TEXT_CHARS);
    s
}

/// Encodes a stack as `{id, count, components?}`.
///
/// When `previous` (the compound that was on disk for this slot) decodes to exactly `stack`,
/// a clone of it is returned to preserve unchanged stack compounds verbatim.
pub(crate) fn encode_stack(stack: &ItemStack, previous: Option<&Compound>) -> Option<Compound> {
    if let Some(prev) = previous
        && let Ok(Decoded::Stack(old)) = decode_compound(prev)
        && old == *stack
    {
        return Some(prev.clone());
    }
    let name = composter_data::items::name(stack.item)?;
    let count = i32::from(stack.count).clamp(1, MAX_COUNT as i32);
    let mut c = Compound::new().with("id", name).with("count", count);
    let meta = stack.meta.as_deref().unwrap_or(&DEFAULT_META);
    let mut components = modeled_components(stack.item, stack.damage, meta);
    if let Some(disk) = &meta.disk_components {
        restore_disk_components(&mut components, disk.to_nbt(), stack, meta);
    }
    if !components.is_empty() {
        c.insert("components", components);
    }
    Some(c)
}

static DEFAULT_META: ItemMeta = ItemMeta {
    custom_name: None,
    custom_name_component: None,
    lore: Vec::new(),
    enchantments: Vec::new(),
    stored_enchantments: Vec::new(),
    repair_cost: 0,
    unbreakable: false,
    container: None,
    disk_components: None,
};

fn modeled_components(item: u32, damage: u16, meta: &ItemMeta) -> Compound {
    let mut components = Compound::new();
    if damage > 0 && composter_data::items::max_damage(item) > 0 {
        components.insert("minecraft:damage", i32::from(damage));
    }
    if let Some(name) = &meta.custom_name {
        match meta.custom_name_tag() {
            Some(tag) if !matches!(tag, Tag::String(_)) => {
                components.insert("minecraft:custom_name", tag);
            }
            _ => {
                components.insert("minecraft:custom_name", limited(name));
            }
        }
    }
    if !meta.lore.is_empty() {
        components.insert(
            "minecraft:lore",
            Tag::List(
                meta.lore
                    .iter()
                    .take(MAX_LORE_LINES)
                    .map(|line| Tag::String(limited(line)))
                    .collect(),
            ),
        );
    }
    let mut enchantments = Compound::new();
    for e in &meta.enchantments {
        if let Some(name) = composter_data::enchantments::name(u32::from(e.id))
            && e.level >= 1
        {
            enchantments.insert(name, i32::from(e.level));
        }
    }
    if !enchantments.is_empty() {
        components.insert("minecraft:enchantments", enchantments);
    }
    let mut stored = Compound::new();
    for e in &meta.stored_enchantments {
        if let Some(name) = composter_data::enchantments::name(u32::from(e.id))
            && e.level >= 1
        {
            stored.insert(name, i32::from(e.level));
        }
    }
    if !stored.is_empty() {
        components.insert("minecraft:stored_enchantments", stored);
    }
    if meta.repair_cost > 0 {
        components.insert(
            "minecraft:repair_cost",
            i32::try_from(meta.repair_cost).unwrap_or(i32::MAX),
        );
    }
    if meta.unbreakable {
        components.insert("minecraft:unbreakable", Compound::new());
    }
    if composter_data::items::is_shulker_box(item)
        && let Some(slots) = &meta.container
    {
        let entries = slots
            .iter()
            .take(27)
            .enumerate()
            .filter_map(|(slot, item)| {
                let item = item.as_ref()?;
                if composter_data::items::is_shulker_box(item.item) {
                    return None;
                }
                Some(Tag::Compound(
                    Compound::new()
                        .with("slot", slot as i32)
                        .with("item", encode_stack(item, None)?),
                ))
            })
            .collect();
        components.insert("minecraft:container", Tag::List(entries));
    }
    components
}

fn restore_disk_components(
    components: &mut Compound,
    disk: Compound,
    stack: &ItemStack,
    meta: &ItemMeta,
) {
    for (key, raw) in disk.0 {
        if let Some(removed) = key.strip_prefix('!') {
            // An explicit new component wins over a retained removal for that same key.
            if components.get(&normalize_id(removed)).is_none() {
                components.insert(key, raw);
            }
            continue;
        }
        let canonical = normalize_id(&key);
        let preserve = match canonical.as_str() {
            "minecraft:damage" => {
                let max = i64::from(composter_data::items::max_damage(stack.item));
                int_of(&raw).unwrap_or(0).clamp(0, max) as u16 == stack.damage
            }
            "minecraft:custom_name" => meta.custom_name.as_deref() == Some(&flatten_text(&raw)),
            "minecraft:lore" => match &raw {
                Tag::List(lines) => lines
                    .iter()
                    .take(MAX_LORE_LINES)
                    .map(flatten_text)
                    .eq(meta.lore.iter().cloned()),
                _ => meta.lore.is_empty(),
            },
            "minecraft:unbreakable" => matches!(raw, Tag::Compound(_)) == meta.unbreakable,
            "minecraft:container" if composter_data::items::is_shulker_box(stack.item) => {
                decode_portable_contents(&raw) == meta.container
            }
            "minecraft:repair_cost" => meta.repair_cost == 0 && int_of(&raw).is_none(),
            "minecraft:enchantments" | "minecraft:stored_enchantments" => {
                let model_empty = if canonical == "minecraft:enchantments" {
                    meta.enchantments.is_empty()
                } else {
                    meta.stored_enchantments.is_empty()
                };
                if let Tag::Compound(raw_enchants) = raw {
                    let mut known = match components.0.remove(&canonical) {
                        Some(Tag::Compound(known)) => known,
                        _ => Compound::new(),
                    };
                    for (name, level) in raw_enchants.0 {
                        let full = normalize_id(&name);
                        let same_level = known.get(&full).and_then(int_of) == int_of(&level);
                        if composter_data::enchantments::id(&full).is_none()
                            || same_level
                            || (!(1..=255).contains(&int_of(&level).unwrap_or(0))
                                && known.get(&full).is_none())
                        {
                            known.0.remove(&full);
                            known.insert(name, level);
                        }
                    }
                    components.insert(key, known);
                } else if model_empty {
                    components.insert(key, raw);
                }
                continue;
            }
            _ => true,
        };
        if preserve {
            components.0.remove(&canonical);
            components.insert(key, raw);
        }
    }
}

/// The `Slot` of an `Items` / `Inventory` entry: an unsigned byte (`ExtraCodecs.UNSIGNED_BYTE`,
/// default 0). `None` for values outside `0..=255`.
fn slot_of(c: &Compound) -> Option<usize> {
    match c.get("Slot") {
        None => Some(0),
        Some(t) => int_of(t)
            .filter(|s| (0..=255).contains(s))
            .map(|s| s as usize),
    }
}

/// Decodes a list of `{Slot, id, count, components}` entries into `(slot, stack)` pairs for
/// slots below `size`; later entries replace earlier ones for the same slot. Everything that
/// cannot be used is skipped and recorded in `report`.
pub(crate) fn decode_slot_list(
    list: Option<&Tag>,
    size: usize,
    report: &mut LoadReport,
) -> Vec<(usize, ItemStack)> {
    let Some(Tag::List(entries)) = list else {
        return Vec::new();
    };
    let mut slots: Vec<Option<ItemStack>> = vec![None; size];
    for entry in entries.iter().take(MAX_ENTRIES) {
        let Tag::Compound(c) = entry else {
            report.skip("slot entry is not a compound");
            continue;
        };
        let Some(slot) = slot_of(c) else {
            report.skip("slot number outside 0..=255");
            continue;
        };
        if slot >= size {
            report.skip(format!("slot {slot} outside the container ({size} slots)"));
            continue;
        }
        match decode_stack(entry) {
            Ok(Decoded::Stack(s)) => slots[slot] = Some(s),
            Ok(Decoded::Empty) => slots[slot] = None,
            Err(why) => report.skip(why),
        }
    }
    slots
        .into_iter()
        .enumerate()
        .filter_map(|(i, s)| s.map(|s| (i, s)))
        .collect()
}

/// Indexes the entries of a previous `Items` / `Inventory` list by slot (the last entry of a
/// slot wins, as when loading).
pub(crate) fn previous_by_slot(list: Option<&Tag>) -> std::collections::HashMap<usize, &Compound> {
    let mut map = std::collections::HashMap::new();
    if let Some(Tag::List(entries)) = list {
        for entry in entries.iter().take(MAX_ENTRIES) {
            if let Tag::Compound(c) = entry
                && let Some(slot) = slot_of(c)
            {
                map.insert(slot, c);
            }
        }
    }
    map
}

/// Encodes `(slot, stack)` pairs as a list of `{Slot, ...}` compounds, in slot order,
/// reusing the compound of `previous` for unchanged stacks.
pub(crate) fn encode_slot_list(
    stacks: &[(usize, &ItemStack)],
    previous: &std::collections::HashMap<usize, &Compound>,
) -> Tag {
    let mut sorted: Vec<&(usize, &ItemStack)> = stacks.iter().collect();
    sorted.sort_by_key(|(slot, _)| *slot);
    let mut out = Vec::with_capacity(sorted.len());
    for (slot, stack) in sorted {
        if *slot > 255 {
            continue;
        }
        if let Some(mut c) = encode_stack(stack, previous.get(slot).copied()) {
            c.insert("Slot", *slot as i8);
            out.push(Tag::Compound(c));
        }
    }
    Tag::List(out)
}

/// Most unreadable entries carried over per list; a hostile file cannot make a list grow
/// past what a real container (at most 256 slots) could ever hold.
const MAX_KEPT_UNREADABLE: usize = 512;

/// Whether `decode_slot_list` of a `size`-slot list ignores `entry` (the entry at `index`).
fn is_unreadable_entry(entry: &Tag, index: usize, size: usize) -> bool {
    if index >= MAX_ENTRIES {
        return true;
    }
    let Tag::Compound(c) = entry else {
        return true;
    };
    match slot_of(c) {
        Some(slot) if slot < size => decode_stack(entry).is_err(),
        _ => true,
    }
}

/// Like [`encode_slot_list`], but entries of the previous list that cannot be modelled
/// (unknown or modded items, counts outside 1..=99, slots outside the container, malformed
/// entries) are kept verbatim in front of the written stacks, so a rewrite never drops them.
/// A stack that now occupies the slot of such an entry takes precedence when the list is read.
/// At most [`MAX_KEPT_UNREADABLE`] entries are kept.
pub(crate) fn encode_slot_list_keeping(
    previous_list: Option<&Tag>,
    size: usize,
    stacks: &[(usize, &ItemStack)],
    previous: &std::collections::HashMap<usize, &Compound>,
) -> Tag {
    let Tag::List(written) = encode_slot_list(stacks, previous) else {
        unreachable!("encode_slot_list builds a list");
    };
    let mut out: Vec<Tag> = match previous_list {
        Some(Tag::List(entries)) => entries
            .iter()
            .enumerate()
            .filter(|(i, e)| is_unreadable_entry(e, *i, size))
            .map(|(_, e)| e.clone())
            .take(MAX_KEPT_UNREADABLE)
            .collect(),
        _ => Vec::new(),
    };
    out.extend(written);
    Tag::List(out)
}

#[cfg(test)]
mod preservation_tests;
#[cfg(test)]
mod tests;

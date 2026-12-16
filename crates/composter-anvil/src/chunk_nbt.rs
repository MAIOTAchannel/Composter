//! Chunk <-> vanilla 26.3 chunk NBT (`SerializableChunkData`, `PalettedContainer`).
//!
//! Layout written (all verified against the reference unless marked otherwise):
//! `DataVersion`, `xPos`, `yPos` (lowest section Y = -4), `zPos`, `LastUpdate`,
//! `InhabitedTime`, `Status` (`minecraft:full`), `sections`, `isLightOn` (only with
//! persisted light), `block_entities`, `block_ticks`, `fluid_ticks`, `PostProcessing`,
//! `Heightmaps` (all four final maps from the saved block states), `structures`.
//!
//! Each section: `Y` (byte), `block_states` and `biomes` containers
//! (`palette` list, `data` long array when the palette has more than one entry) and
//! optional `BlockLight` / `SkyLight` byte arrays of 2048 bytes.
//!
//! ## Chunks that already exist on disk
//! Much of a vanilla chunk is not modelled (fluid and non-circuit ticks, structures, `InhabitedTime`, ...).
//! When a chunk is saved over an existing full chunk, [`encode`] gets the old root and carries
//! over every top-level field and every per-section field it does not write itself, unchanged.
//! Block entities: chests, trapped chests and barrels are modelled as `BlockEntity::Container`
//! and comparators carry their analog output (see [`crate::block_entities`]).
//! Implemented circuit updates are read and written as vanilla `block_ticks` with relative delays.
//! Other kinds are carried over untouched as long as the
//! block at its position still has that block entity type, and dropped otherwise. A chunk whose palette
//! holds a block or property this crate cannot represent is loaded (as air for those entries)
//! but [`encode`] refuses to overwrite it with `StorageError::Unsupported`.
//! Light, heightmaps and the section contents are always rewritten from the in-memory chunk.
//! Known gap: carried-over data keeps its old format even when the old `DataVersion` was lower.

use std::borrow::Cow;
use std::collections::HashMap;

use composter_nbt::{Compound, Limits, Tag, read_named, write_named};
use composter_world::{
    BlockState, Chunk, ChunkPos, LIGHT_BYTES, PalettedStorage, Section,
    StorageError, WORLD_HEIGHT, WORLD_MIN_Y,
};

mod heightmaps;

use crate::block_entities;
use crate::item_nbt::LoadReport;

/// `version.json` `world_version` of the reference.
pub const DATA_VERSION: i32 = 5023;

const BLOCKS: usize = 4096;
const BIOMES: usize = 64;
const STATUS_FULL: &str = "minecraft:full";

/// The height range a dimension is stored with (`min_y` / `height` of its dimension type).
///
/// In memory every chunk spans the overworld range (-64..320); the nether and the end only use
/// `0..256` of it. Saving writes just the sections of the dimension's range and `yPos` of its
/// lowest section, as vanilla does; loading accepts any layout, so worlds saved by older
/// versions (every dimension at -64..320) still open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeightRange {
    pub min_y: i32,
    pub height: i32,
}

impl HeightRange {
    pub const OVERWORLD: Self = Self {
        min_y: WORLD_MIN_Y,
        height: WORLD_HEIGHT,
    };

    /// Lowest section Y.
    pub const fn min_section(self) -> i32 {
        self.min_y.div_euclid(16)
    }

    /// Number of sections.
    pub const fn count(self) -> usize {
        (self.height / 16) as usize
    }

    /// Index of section `y` in a chunk matching this range.
    fn section_index(self, y: i32) -> Option<usize> {
        self.contains_section(y)
            .then(|| (y - self.min_section()) as usize)
    }

    fn contains_section(self, y: i32) -> bool {
        (self.min_section()..self.min_section() + self.count() as i32).contains(&y)
    }
}

impl Default for HeightRange {
    fn default() -> Self {
        Self::OVERWORLD
    }
}

/// What to do with light data when writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LightMode {
    /// Write no light data and no `isLightOn`; a vanilla server then recomputes light
    /// itself, and this crate recomputes the per-column sky light when loading.
    #[default]
    Recompute,
    /// Write the chunk's sky and block light and set `isLightOn`, which makes a vanilla
    /// server trust it. Only sensible when the light data is vanilla-correct.
    Persist,
}

/// Top-level fields this module writes from the in-memory chunk; everything else in the
/// previous root is carried over.
const OWN_FIELDS: [&str; 10] = [
    "block_ticks",
    "DataVersion",
    "xPos",
    "yPos",
    "zPos",
    "LastUpdate",
    "Status",
    "sections",
    "isLightOn",
    "Heightmaps",
];
/// Per-section fields this module writes.
const OWN_SECTION_FIELDS: [&str; 5] = ["Y", "block_states", "biomes", "BlockLight", "SkyLight"];

/// Parses the chunk currently on disk so [`encode`] can carry over what it does not model.
/// `Ok(None)`: nothing worth preserving (unreadable, not a full chunk of this position), the
/// chunk is written from scratch. An error: the data must not be overwritten.
pub(crate) fn parse_previous(
    expected: ChunkPos,
    nbt: &[u8],
) -> Result<Option<Compound>, StorageError> {
    let mut input = nbt;
    let limits = Limits {
        max_bytes: crate::region::MAX_UNCOMPRESSED,
        ..Limits::default()
    };
    let Ok((_, Tag::Compound(root))) = read_named(&mut input, limits) else {
        return Ok(None);
    };
    let Some(version) = root.get_i32("DataVersion") else {
        return Ok(None);
    };
    if version > DATA_VERSION || root.get("Level").is_some() {
        return Err(StorageError::unsupported(
            Some(expected),
            "the chunk on disk was written by a newer version or has a pre-1.18 layout; \
             refusing to overwrite it",
        ));
    }
    let full = matches!(root.get_str("Status"), Some(STATUS_FULL | "full"));
    let here = root.get_i32("xPos") == Some(expected.x) && root.get_i32("zPos") == Some(expected.z);
    Ok((full && here).then_some(root))
}

pub(crate) fn encode(
    chunk: &Chunk,
    mode: LightMode,
    game_time: i64,
    previous: Option<&Compound>,
    range: HeightRange,
) -> Result<Vec<u8>, StorageError> {
    let pos = chunk.pos;
    let old_sections = previous.map_or_else(HashMap::new, old_sections_by_y);
    let mut root = Compound::new()
        .with("DataVersion", DATA_VERSION)
        .with("xPos", pos.x)
        .with("yPos", range.min_section())
        .with("zPos", pos.z)
        .with("LastUpdate", game_time)
        .with("InhabitedTime", 0i64)
        .with("Status", STATUS_FULL);

    let persist = mode == LightMode::Persist;
    let mut sections = Vec::with_capacity(range.count() + 1);
    let chunk_min_sec = chunk.min_y().div_euclid(16);
    let dropped = chunk
        .sections
        .iter()
        .enumerate()
        .any(|(i, s)| !range.contains_section(chunk_min_sec + i as i32) && !s.is_empty());
    let mut heights = heightmaps::Heightmaps::new();
    for y in range.min_section()..range.min_section() + range.count() as i32 {
        let owned_empty;
        let section = match usize::try_from(y - chunk_min_sec)
            .ok()
            .and_then(|i| chunk.sections.get(i))
        {
            Some(s) => s,
            None => {
                owned_empty = Section::new("minecraft:plains");
                &owned_empty
            }
        };
        let mut blocks = Cow::Borrowed(&section.blocks);
        for motion in &chunk.moving_pistons {
            if motion.pos.y.div_euclid(16) == y {
                let index = Section::block_index(
                    motion.pos.x.rem_euclid(16) as usize,
                    motion.pos.y.rem_euclid(16) as usize,
                    motion.pos.z.rem_euclid(16) as usize,
                );
                blocks
                    .to_mut()
                    .set(index, composter_data::piston::placeholder(motion));
            }
        }
        let mut tag = Compound::new()
            .with("block_states", encode_blocks(&blocks, &mut heights, y * 16 - range.min_y))
            .with("biomes", encode_biomes(&section.biomes))
            .with("Y", y as i8);
        if let Some(old) = old_sections.get(&y) {
            for (k, v) in &old.0 {
                if !OWN_SECTION_FIELDS.contains(&k.as_str()) {
                    tag.insert(k.clone(), v.clone());
                }
            }
        }
        if persist {
            if let Some(light) = &section.block_light
                && light.iter().any(|&b| b != 0)
            {
                tag.insert("BlockLight", bytes(light.as_ref()));
            }
            if let Some(light) = &section.sky_light {
                tag.insert("SkyLight", bytes(light.as_ref()));
            }
        }
        sections.push(Tag::Compound(tag));
    }
    if dropped {
        tracing::warn!(
            x = pos.x,
            z = pos.z,
            "blocks outside the height range {}..{} of this dimension are not saved",
            range.min_y,
            range.min_y + range.height
        );
    }
    if persist {
        // The layer above the world is fully lit; vanilla stores it as section Y=20.
        if let Some(top) = chunk.sky_light_layers().last() {
            sections.push(Tag::Compound(
                Compound::new()
                    .with("SkyLight", bytes(top))
                    .with("Y", (range.min_section() + range.count() as i32) as i8),
            ));
        }
        root.insert("isLightOn", true);
    }
    root.insert("sections", Tag::List(sections));
    root.insert(
        "block_entities",
        Tag::List(block_entities::merge_for_save(
            chunk,
            previous.and_then(|p| p.get("block_entities")),
        )),
    );
    root.insert(
        "block_ticks",
        crate::block_ticks::save(chunk, previous.and_then(|p| p.get("block_ticks")), false)?,
    );
    root.insert(
        "fluid_ticks",
        crate::block_ticks::save(chunk, previous.and_then(|p| p.get("fluid_ticks")), true)?,
    );
    root.insert(
        "PostProcessing",
        Tag::List(vec![Tag::List(Vec::new()); range.count()]),
    );
    root.insert("Heightmaps", heights.finish(range));
    root.insert(
        "structures",
        chunk.structures.clone().unwrap_or_else(|| {
            Compound::new()
                .with("starts", Compound::new())
                .with("References", Compound::new())
        }),
    );

    if let Some(old) = previous {
        carry_over(&mut root, old, pos, range, &old_sections)?;
    }

    let mut out = Vec::with_capacity(64 * 1024);
    write_named("", &Tag::Compound(root), &mut out)
        .map_err(|e| StorageError::corrupt(Some(pos), format!("cannot encode chunk NBT: {e}")))?;
    Ok(out)
}

/// The old root's section compounds by section Y.
fn old_sections_by_y(old: &Compound) -> HashMap<i32, &Compound> {
    let Some(Tag::List(list)) = old.get("sections") else {
        return HashMap::new();
    };
    list.iter()
        .filter_map(|t| match t {
            Tag::Compound(c) => match c.get("Y") {
                Some(Tag::Byte(y)) => Some((i32::from(*y), c)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Copies what the previous root holds and this module does not model into `root`, and checks
/// that the previous data can be replaced without loss. Block entities are handled by
/// [`block_entities::merge_for_save`].
fn carry_over(
    root: &mut Compound,
    old: &Compound,
    pos: ChunkPos,
    range: HeightRange,
    old_sections: &HashMap<i32, &Compound>,
) -> Result<(), StorageError> {
    for (&y, c) in old_sections {
        let index = y - range.min_section();
        if index < 0 || index >= range.count() as i32 {
            continue;
        }
        let mut issue = None;
        let _ = decode_section(c, &mut issue);
        if let Some(issue) = issue {
            return Err(unrepresentable(pos, &issue));
        }
    }
    for (k, v) in &old.0 {
        if !OWN_FIELDS.contains(&k.as_str()) && k != "block_entities" {
            root.insert(k.clone(), v.clone());
        }
    }
    Ok(())
}

fn unrepresentable(pos: ChunkPos, issue: &str) -> StorageError {
    StorageError::unsupported(
        Some(pos),
        format!(
            "the chunk on disk contains {issue}, which this server cannot represent; \
             it can be viewed but is never written back"
        ),
    )
}

fn bytes(data: &[u8]) -> Tag {
    Tag::ByteArray(data.iter().map(|&b| b as i8).collect())
}

/// `SimpleBitStorage` layout: `64 / bits` entries per long, never spanning two longs.
fn pack(values: &[usize], bits: u32) -> Vec<i64> {
    let per_long = (64 / bits) as usize;
    let mut out = vec![0u64; values.len().div_ceil(per_long)];
    for (i, &v) in values.iter().enumerate() {
        out[i / per_long] |= (v as u64) << ((i % per_long) as u32 * bits);
    }
    out.into_iter().map(|w| w as i64).collect()
}

fn unpack(data: &[i64], count: usize, bits: u32) -> Vec<usize> {
    let per_long = (64 / bits) as usize;
    let mask = (1u64 << bits) - 1;
    (0..count)
        .map(|i| ((data[i / per_long] as u64 >> ((i % per_long) as u32 * bits)) & mask) as usize)
        .collect()
}

fn longs_needed(count: usize, bits: u32) -> usize {
    count.div_ceil((64 / bits) as usize)
}

fn ceil_log2(n: usize) -> u32 {
    if n <= 1 {
        0
    } else {
        usize::BITS - (n - 1).leading_zeros()
    }
}

/// Stored bits per entry for a palette of `size` entries (`Strategy`): 0 for a single
/// entry; blocks never go below 4, biomes use the exact width.
fn stored_bits(size: usize, min_bits: u32) -> u32 {
    if size <= 1 {
        0
    } else {
        ceil_log2(size).max(min_bits)
    }
}

/// Palette in first-occurrence order plus per-entry ids, as `PalettedContainer.pack`.
fn compact<T>(storage: &PalettedStorage<T>) -> (Vec<&T>, Vec<usize>)
where
    T: Clone + PartialEq,
{
    let mut remap = vec![usize::MAX; storage.palette().len()];
    let mut order: Vec<&T> = Vec::new();
    let mut ids = Vec::with_capacity(storage.len());
    for slot in storage.palette_indices() {
        if remap[slot] == usize::MAX {
            remap[slot] = order.len();
            order.push(&storage.palette()[slot]);
        }
        ids.push(remap[slot]);
    }
    (order, ids)
}

fn container(palette: Vec<Tag>, ids: &[usize], min_bits: u32) -> Compound {
    let bits = stored_bits(palette.len(), min_bits);
    let mut c = Compound::new();
    if bits > 0 {
        c.insert("data", Tag::LongArray(pack(ids, bits)));
    }
    c.insert("palette", list_tag(palette));
    c
}

/// `ListTag.write`: a list whose elements differ in type is stored as a list of
/// compounds, each non-compound element wrapped as `{"": element}`. Readers unwrap
/// compounds that consist of exactly that one empty-named key.
fn list_tag(items: Vec<Tag>) -> Tag {
    let first = items.first().map(Tag::type_id);
    if items.iter().all(|t| Some(t.type_id()) == first) {
        return Tag::List(items);
    }
    Tag::List(
        items
            .into_iter()
            .map(|t| match t {
                Tag::Compound(c) if !is_wrapper(&c) => Tag::Compound(c),
                other => Tag::Compound(Compound::new().with("", other)),
            })
            .collect(),
    )
}

fn is_wrapper(c: &Compound) -> bool {
    c.len() == 1 && c.get("").is_some()
}

fn unwrap_entry(tag: &Tag) -> &Tag {
    match tag {
        Tag::Compound(c) if is_wrapper(c) => c.get("").unwrap_or(tag),
        other => other,
    }
}

fn encode_blocks(
    storage: &PalettedStorage<BlockState>,
    heights: &mut heightmaps::Heightmaps,
    base: i32,
) -> Compound {
    let (order, ids) = compact(storage);
    heights.section(&order, &ids, base as usize);
    let palette = order
        .into_iter()
        .map(|&s| composter_data::piston::block_state_tag(s))
        .collect();
    container(palette, &ids, 4)
}

fn encode_biomes(storage: &PalettedStorage<String>) -> Compound {
    let (order, ids) = compact(storage);
    let palette = order.into_iter().map(|b| Tag::string(b.as_str())).collect();
    container(palette, &ids, 0)
}

/// A chunk read from disk.
pub(crate) struct Decoded {
    pub chunk: Chunk,
    /// The first block or property of the stored palettes that this crate cannot represent
    /// (those entries were read as air or as the block's default state). Such a chunk must
    /// never be written back.
    pub unsupported: Option<String>,
}

pub(crate) fn decode(
    expected: ChunkPos,
    nbt: &[u8],
    range: HeightRange,
) -> Result<Option<Decoded>, StorageError> {
    let corrupt = |detail: String| StorageError::corrupt(Some(expected), detail);
    let mut input = nbt;
    let limits = Limits {
        max_bytes: crate::region::MAX_UNCOMPRESSED,
        ..Limits::default()
    };
    let (_, root) =
        read_named(&mut input, limits).map_err(|e| corrupt(format!("invalid NBT: {e}")))?;
    let Tag::Compound(root) = root else {
        return Err(corrupt("root tag is not a compound".to_string()));
    };

    let Some(version) = root.get_i32("DataVersion") else {
        return Err(StorageError::unsupported(
            Some(expected),
            "chunk has no DataVersion",
        ));
    };
    if version > DATA_VERSION {
        return Err(StorageError::unsupported(
            Some(expected),
            format!("chunk written by a newer version (data version {version})"),
        ));
    }
    if root.get("Level").is_some() {
        return Err(StorageError::unsupported(
            Some(expected),
            "pre-1.18 chunk layout (`Level` compound)",
        ));
    }
    let status = root
        .get_str("Status")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| corrupt("missing Status".to_string()))?;
    if status != STATUS_FULL && status != "full" {
        // A chunk that never finished generating counts as not generated.
        return Ok(None);
    }
    let (Some(x), Some(z)) = (root.get_i32("xPos"), root.get_i32("zPos")) else {
        return Err(corrupt("missing xPos/zPos".to_string()));
    };
    if (x, z) != (expected.x, expected.z) {
        return Err(corrupt(format!("chunk is stored under ({x}, {z})")));
    }
    let light_on = matches!(root.get("isLightOn"), Some(Tag::Byte(b)) if *b != 0);
    // Light is only trusted when the writer declared it correct.
    let use_light = light_on;

    let default_biome = "minecraft:plains";
    let mut sections: Vec<Section> = (0..range.count())
        .map(|_| Section::new(default_biome))
        .collect();
    let mut unsupported = None;
    let list: &[Tag] = match root.get("sections") {
        Some(Tag::List(l)) => l,
        None => &[],
        Some(_) => return Err(corrupt("`sections` is not a list".to_string())),
    };
    for tag in list {
        let Tag::Compound(c) = tag else { continue };
        let y = match c.get("Y") {
            Some(Tag::Byte(y)) => i32::from(*y),
            _ => 0,
        };
        let Some(index) = range.section_index(y) else {
            continue; // light-only sections or old saves outside the dimension's range
        };
        let mut section = decode_section(c, &mut unsupported)
            .map_err(|d| corrupt(format!("section {y}: {d}")))?;
        if use_light {
            section.block_light =
                light(c, "BlockLight").map_err(|d| corrupt(format!("section {y}: {d}")))?;
            section.sky_light =
                light(c, "SkyLight").map_err(|d| corrupt(format!("section {y}: {d}")))?;
        }
        sections[index] = section;
    }
    let mut chunk = Chunk::from_sections_in(expected, range.min_y, sections, !use_light)
        .ok_or_else(|| corrupt("wrong section count".to_string()))?;
    let mut report = LoadReport::default();
    block_entities::load_into(&mut chunk, &root, &mut report);
    crate::block_ticks::load(&mut chunk, &root);
    report.warn(&format!("chunk ({}, {})", expected.x, expected.z));
    Ok(Some(Decoded { chunk, unsupported }))
}

fn light(c: &Compound, key: &str) -> Result<Option<Box<[u8; LIGHT_BYTES]>>, String> {
    match c.get(key) {
        None => Ok(None),
        Some(Tag::ByteArray(a)) if a.len() == LIGHT_BYTES => {
            let mut out = Box::new([0u8; LIGHT_BYTES]);
            for (o, b) in out.iter_mut().zip(a) {
                *o = *b as u8;
            }
            Ok(Some(out))
        }
        Some(_) => Err(format!(
            "{key} is not a byte array of {LIGHT_BYTES} entries"
        )),
    }
}

fn decode_section(c: &Compound, issue: &mut Option<String>) -> Result<Section, String> {
    let blocks = match c.get("block_states") {
        Some(Tag::Compound(b)) => {
            let (palette, ids) = read_container(b, BLOCKS, 4, |t| block_state_from_tag(t, issue))?;
            PalettedStorage::from_palette_indices(palette, &ids)
                .ok_or_else(|| "invalid block palette".to_string())?
        }
        _ => PalettedStorage::new(BLOCKS, BlockState::AIR),
    };
    let biomes = match c.get("biomes") {
        Some(Tag::Compound(b)) => {
            let (palette, ids) = read_container(b, BIOMES, 0, |t| {
                Ok(t.as_str().unwrap_or("minecraft:plains").to_string())
            })?;
            PalettedStorage::from_palette_indices(palette, &ids)
                .ok_or_else(|| "invalid biome palette".to_string())?
        }
        _ => PalettedStorage::new(BIOMES, "minecraft:plains".to_string()),
    };
    Section::from_storage(blocks, biomes).ok_or_else(|| "wrong container size".to_string())
}

/// Reads a `PalettedContainer` (`PalettedContainer.unpack`): the stored width follows
/// from the palette size and the data length must match it exactly.
fn read_container<T>(
    c: &Compound,
    count: usize,
    min_bits: u32,
    mut entry: impl FnMut(&Tag) -> Result<T, String>,
) -> Result<(Vec<T>, Vec<usize>), String> {
    let Some(Tag::List(tags)) = c.get("palette") else {
        return Err("missing palette".to_string());
    };
    if tags.is_empty() || tags.len() > count {
        return Err(format!("palette has {} entries", tags.len()));
    }
    let palette = tags
        .iter()
        .map(|t| entry(unwrap_entry(t)))
        .collect::<Result<Vec<_>, _>>()?;
    let bits = stored_bits(palette.len(), min_bits);
    if bits == 0 {
        return Ok((palette, vec![0; count]));
    }
    let Some(Tag::LongArray(data)) = c.get("data") else {
        return Err("missing data for a multi-entry palette".to_string());
    };
    let need = longs_needed(count, bits);
    if data.len() != need {
        return Err(format!("data has {} longs, expected {need}", data.len()));
    }
    let ids = unpack(data, count, bits);
    if ids.iter().any(|&i| i >= palette.len()) {
        return Err("palette index out of range".to_string());
    }
    Ok((palette, ids))
}

/// Unknown blocks read as air and unknown properties fall back to the default state, so the
/// chunk can be shown; the first such case is recorded in `issue` (the chunk is then read-only).
pub(crate) fn block_state_from_tag(
    tag: &Tag,
    issue: &mut Option<String>,
) -> Result<BlockState, String> {
    let mut note = |what: String| {
        issue.get_or_insert(what);
    };
    match tag {
        Tag::String(name) => Ok(composter_data::blocks::default_state(name).unwrap_or_else(|| {
            note(format!("the unknown block `{name}`"));
            BlockState::AIR
        })),
        Tag::Compound(c) => {
            // `id`/`properties` since data version 5006, `Name`/`Properties` before.
            let Some(name) = c.get_str("id").or_else(|| c.get_str("Name")) else {
                note("a palette entry without a block id".to_string());
                return Ok(BlockState::AIR);
            };
            let mut props: Vec<(&str, &str)> = Vec::new();
            if let Some(Tag::Compound(p)) = c.get("properties").or_else(|| c.get("Properties")) {
                for (k, v) in &p.0 {
                    match v.as_str() {
                        Some(v) => props.push((k.as_str(), v)),
                        None => note(format!("a non-string property `{k}` on `{name}`")),
                    }
                }
            }
            if let Some(state) = composter_data::blocks::state_from_properties(name, &props) {
                return Ok(state);
            }
            match composter_data::blocks::default_state(name) {
                Some(default) => {
                    note(format!("an unknown property of `{name}`"));
                    Ok(default)
                }
                None => {
                    note(format!("the unknown block `{name}`"));
                    Ok(BlockState::AIR)
                }
            }
        }
        _ => Err("palette entry is neither a string nor a compound".to_string()),
    }
}

#[cfg(test)]
mod tests;

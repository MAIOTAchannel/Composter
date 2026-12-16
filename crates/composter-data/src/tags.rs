//! Block and item tags (`data/minecraft/tags/{block,item}`) with nested `#tag` references
//! resolved, and the deduplicated id sets they share with tool rules, loot conditions and
//! recipe ingredients (`data/sets.bin`, magic `MCSE`).
//!
//! Layout after the header, once for blocks and once for items: set count `u32`, per set
//! `len u32` + `len` ids as `u16` (sorted); tag count `u32`, per tag name (`u8` length +
//! UTF-8, with `minecraft:`) + set index `u32`.
//!
//! Tag names may be given as `minecraft:mineable/pickaxe`, `mineable/pickaxe` or with a
//! leading `#`. Members are block ids (see [`crate::blocks::block_id`]) and item ids.

use std::collections::HashMap;
use std::sync::OnceLock;

use composter_world::BlockState;

use crate::Reader;

static BLOB: &[u8] = include_bytes!("../data/sets.bin");

#[derive(Default)]
struct Pool {
    data: Vec<u16>,
    /// `offsets[i]..offsets[i + 1]` is set `i` in `data`.
    offsets: Vec<u32>,
    tags: HashMap<&'static str, u32>,
}

impl Pool {
    fn set(&self, i: u32) -> &[u16] {
        let i = i as usize;
        match (self.offsets.get(i), self.offsets.get(i + 1)) {
            (Some(a), Some(b)) => &self.data[*a as usize..*b as usize],
            _ => &[],
        }
    }
}

#[derive(Default)]
struct Sets {
    blocks: Pool,
    items: Pool,
}

fn sets() -> &'static Sets {
    static S: OnceLock<Sets> = OnceLock::new();
    S.get_or_init(|| parse().unwrap_or_default())
}

fn parse_pool(r: &mut Reader) -> Option<Pool> {
    let n = r.u32()? as usize;
    let mut pool = Pool {
        offsets: Vec::with_capacity(n + 1),
        ..Pool::default()
    };
    pool.offsets.push(0);
    for _ in 0..n {
        let len = r.u32()?;
        for _ in 0..len {
            pool.data.push(r.u16()?);
        }
        pool.offsets.push(pool.data.len() as u32);
    }
    let tags = r.u32()?;
    for _ in 0..tags {
        let name = r.str()?;
        let set = r.u32()?;
        if set as usize >= n {
            return None;
        }
        pool.tags.insert(name, set);
    }
    Some(pool)
}

fn parse() -> Option<Sets> {
    let mut r = Reader { data: BLOB, at: 0 };
    r.header(b"MCSE")?;
    Some(Sets {
        blocks: parse_pool(&mut r)?,
        items: parse_pool(&mut r)?,
    })
}

/// A block id set by pool index (used by tool rules and loot conditions).
pub(crate) fn block_set(index: u32) -> &'static [u16] {
    sets().blocks.set(index)
}

/// An item id set by pool index (used by loot conditions and recipe ingredients).
pub(crate) fn item_set(index: u32) -> &'static [u16] {
    sets().items.set(index)
}

fn lookup(pool: &'static Pool, tag: &str) -> Option<&'static [u16]> {
    let tag = tag.strip_prefix('#').unwrap_or(tag);
    let index = if tag.contains(':') {
        pool.tags.get(tag)
    } else {
        pool.tags.get(format!("minecraft:{tag}").as_str())
    }?;
    Some(pool.set(*index))
}

/// Members (block ids, sorted) of the block tag `tag`.
pub fn block_tag(tag: &str) -> Option<&'static [u16]> {
    lookup(&sets().blocks, tag)
}

/// Members (item ids, sorted) of the item tag `tag`.
pub fn item_tag(tag: &str) -> Option<&'static [u16]> {
    lookup(&sets().items, tag)
}

/// True if the block of `state` is in the block tag `tag` (unknown tags are empty).
pub fn block_has_tag(state: BlockState, tag: &str) -> bool {
    match (crate::blocks::block_id(state), block_tag(tag)) {
        (Some(id), Some(members)) => members.binary_search(&id).is_ok(),
        _ => false,
    }
}

/// True if item `item` is in the item tag `tag` (unknown tags are empty).
pub fn item_has_tag(item: u32, tag: &str) -> bool {
    match (u16::try_from(item), item_tag(tag)) {
        (Ok(id), Some(members)) => members.binary_search(&id).is_ok(),
        _ => false,
    }
}

/// Names (with `minecraft:`) of all block tags, sorted.
pub fn block_tag_names() -> impl Iterator<Item = &'static str> {
    sorted_names(&sets().blocks)
}

/// Names (with `minecraft:`) of all item tags, sorted.
pub fn item_tag_names() -> impl Iterator<Item = &'static str> {
    sorted_names(&sets().items)
}

fn sorted_names(pool: &'static Pool) -> impl Iterator<Item = &'static str> {
    let mut names: Vec<&'static str> = pool.tags.keys().copied().collect();
    names.sort_unstable();
    names.into_iter()
}

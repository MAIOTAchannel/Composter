//! Java block classes and block items (`block_class.bin`, magic `MCSK`).
//!
//! Layout: see `xtask/src/blockclass.rs`. The class names are the simple names of the Java
//! classes of the vanilla server (for example `StairBlock`), which tell what behaviour a
//! block has.

use std::sync::OnceLock;

use composter_world::{BlockState, Face};

use crate::Reader;

static BLOB: &[u8] = include_bytes!("../data/block_class.bin");

struct ItemRecord {
    item: u32,
    block: u16,
    wall: u16,
    attach: u8,
}

struct Table {
    classes: Vec<&'static str>,
    chains: Vec<Vec<u16>>,
    items: Vec<ItemRecord>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        parse().unwrap_or(Table {
            classes: Vec::new(),
            chains: Vec::new(),
            items: Vec::new(),
        })
    })
}

fn parse() -> Option<Table> {
    let mut r = Reader { data: BLOB, at: 0 };
    r.header(b"MCSK")?;
    let class_count = r.u32()? as usize;
    let classes = (0..class_count)
        .map(|_| r.str())
        .collect::<Option<Vec<_>>>()?;
    let block_count = r.u32()? as usize;
    let mut chains = Vec::with_capacity(block_count);
    for _ in 0..block_count {
        let n = usize::from(r.u8()?);
        chains.push((0..n).map(|_| r.u16()).collect::<Option<Vec<_>>>()?);
    }
    let item_count = r.u32()? as usize;
    let mut items = Vec::with_capacity(item_count);
    for _ in 0..item_count {
        items.push(ItemRecord {
            item: r.u32()?,
            block: r.u16()?,
            wall: r.u16()?,
            attach: r.u8()?,
        });
    }
    Some(Table {
        classes,
        chains,
        items,
    })
}

/// Simple names of the Java classes of block `block`, most derived first and ending with `"Block"`
/// and `"BlockBehaviour"` (anonymous classes are skipped). Empty for an unknown block id.
pub fn classes_of_block(block: u16) -> impl Iterator<Item = &'static str> {
    let t = table();
    t.chains
        .get(usize::from(block))
        .into_iter()
        .flatten()
        .filter_map(|c| t.classes.get(usize::from(*c)).copied())
}

/// True when the block `block` is an instance of the Java class called `class`
/// (for example `"StairBlock"`, `"BushBlock"`), including through superclasses.
pub fn block_is_a(block: u16, class: &str) -> bool {
    classes_of_block(block).any(|c| c == class)
}

/// How a block item places its block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockItem {
    /// Id of the block the item places (the standing variant for standing/wall items).
    pub block: u16,
    /// Wall variant of a standing-and-wall item (torch, sign, banner, skull, coral fan).
    pub wall_block: Option<u16>,
    /// Face of the neighbouring block the standing variant rests against (`Down` for a
    /// torch standing on the floor, `Up` for a hanging sign); only set with `wall_block`.
    pub attachment: Option<Face>,
}

/// The block item record of item `item`; `None` when the item is not a block item.
pub fn block_item(item: u32) -> Option<BlockItem> {
    let items = &table().items;
    let record = &items[items.binary_search_by_key(&item, |r| r.item).ok()?];
    let attachment = match record.attach {
        0 => Some(Face::Down),
        1 => Some(Face::Up),
        2 => Some(Face::North),
        3 => Some(Face::South),
        4 => Some(Face::West),
        5 => Some(Face::East),
        _ => None,
    };
    Some(BlockItem {
        block: record.block,
        wall_block: (record.wall != u16::MAX).then_some(record.wall),
        attachment,
    })
}

/// Class chain of the block `state` belongs to; see [`classes_of_block`].
pub fn classes(state: BlockState) -> impl Iterator<Item = &'static str> {
    classes_of_block(crate::blocks::block_id(state).unwrap_or(u16::MAX))
}

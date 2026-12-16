//! Block state tables. See the crate docs for the stored layout.

use std::collections::HashMap;
use std::sync::OnceLock;

use composter_world::BlockState;

use crate::{Reader, u32_at};

static BLOB: &[u8] = include_bytes!("../data/blocks.bin");

/// Number of block states; valid state ids are `0..STATE_COUNT`.
pub const STATE_COUNT: u32 = u32_at(BLOB, 12);

struct Property {
    name: &'static str,
    values: Vec<&'static str>,
    /// How much the state offset changes per step of this property's value.
    stride: u32,
}

struct Block {
    name: &'static str,
    first: u32,
    default_offset: u32,
    properties: Vec<Property>,
}

struct Table {
    blocks: Vec<Block>,
    by_name: HashMap<&'static str, u32>,
    /// Block index of every state.
    block_of_state: Vec<u16>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    // A damaged embedded blob yields an empty table rather than a panic; the tests
    // verify the real blob.
    TABLE.get_or_init(|| {
        parse().unwrap_or_else(|| Table {
            blocks: Vec::new(),
            by_name: HashMap::new(),
            block_of_state: Vec::new(),
        })
    })
}

fn parse() -> Option<Table> {
    let mut r = Reader { data: BLOB, at: 0 };
    if r.take(4)? != b"MCSB" || r.u32()? != 1 {
        return None;
    }
    let block_count = r.u32()? as usize;
    let state_count = r.u32()?;
    let mut blocks = Vec::with_capacity(block_count);
    let mut by_name = HashMap::with_capacity(block_count);
    let mut block_of_state = Vec::with_capacity(state_count as usize);
    for index in 0..block_count {
        let name = r.str()?;
        let first = r.u32()?;
        let default_offset = r.u32()?;
        let property_count = usize::from(r.u8()?);
        let mut properties = Vec::with_capacity(property_count);
        for _ in 0..property_count {
            let name = r.str()?;
            let value_count = usize::from(r.u8()?);
            let values = (0..value_count)
                .map(|_| r.str())
                .collect::<Option<Vec<_>>>()?;
            properties.push(Property {
                name,
                values,
                stride: 0,
            });
        }
        let mut count = 1u32;
        for p in properties.iter_mut().rev() {
            p.stride = count;
            count = count.checked_mul(p.values.len() as u32)?;
        }
        if first as usize != block_of_state.len() || default_offset >= count {
            return None;
        }
        block_of_state.extend(std::iter::repeat_n(
            u16::try_from(index).ok()?,
            count as usize,
        ));
        by_name.insert(name, index as u32);
        blocks.push(Block {
            name,
            first,
            default_offset,
            properties,
        });
    }
    (block_of_state.len() == state_count as usize).then_some(Table {
        blocks,
        by_name,
        block_of_state,
    })
}

fn block_of(state: BlockState) -> Option<&'static Block> {
    let t = table();
    let index = *t.block_of_state.get(state.0 as usize)?;
    t.blocks.get(usize::from(index))
}

/// Registry name of the block `state` belongs to, e.g. `"minecraft:stone"`.
pub fn name(state: BlockState) -> Option<&'static str> {
    block_of(state).map(|b| b.name)
}

/// Default state of the block called `name`.
pub fn default_state(name: &str) -> Option<BlockState> {
    let t = table();
    let block = &t.blocks[*t.by_name.get(name)? as usize];
    Some(BlockState(block.first + block.default_offset))
}

/// Properties of `state` as `(name, value)` sorted by name; empty for blocks without
/// properties and for invalid states.
pub fn properties(state: BlockState) -> impl Iterator<Item = (&'static str, &'static str)> {
    let found = block_of(state);
    PropertyIter {
        properties: found.map_or(&[][..], |b| &b.properties),
        offset: found.map_or(0, |b| state.0 - b.first),
        next: 0,
    }
}

struct PropertyIter {
    properties: &'static [Property],
    offset: u32,
    next: usize,
}

impl Iterator for PropertyIter {
    type Item = (&'static str, &'static str);

    fn next(&mut self) -> Option<Self::Item> {
        let p = self.properties.get(self.next)?;
        self.next += 1;
        let digit = (self.offset / p.stride) as usize % p.values.len();
        Some((p.name, p.values[digit]))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.properties.len() - self.next;
        (n, Some(n))
    }
}

/// State of block `name` with the given properties; properties not listed keep the
/// block's default. `None` for an unknown block, property or value.
pub fn state_from_properties(name: &str, props: &[(&str, &str)]) -> Option<BlockState> {
    let t = table();
    let block = &t.blocks[*t.by_name.get(name)? as usize];
    let mut offset = block.default_offset;
    for (key, value) in props {
        let p = block.properties.iter().find(|p| p.name == *key)?;
        let new_digit = p.values.iter().position(|v| v == value)? as u32;
        // Swap this property's digit; repeated keys simply overwrite each other.
        offset = offset - digit_of(offset, p) * p.stride + new_digit * p.stride;
    }
    Some(BlockState(block.first + offset))
}

fn digit_of(offset: u32, p: &Property) -> u32 {
    (offset / p.stride) % p.values.len() as u32
}

/// Number of blocks; valid block ids are `0..BLOCK_COUNT`.
pub const BLOCK_COUNT: u32 = u32_at(BLOB, 8);

/// Id (index in the `minecraft:block` registry) of the block `state` belongs to.
pub fn block_id(state: BlockState) -> Option<u16> {
    table().block_of_state.get(state.0 as usize).copied()
}

/// Registry name of the block with id `block`.
pub fn block_name(block: u16) -> Option<&'static str> {
    table().blocks.get(usize::from(block)).map(|b| b.name)
}

/// Id of the block called `name`.
pub fn block_id_by_name(name: &str) -> Option<u16> {
    table().by_name.get(name).map(|i| *i as u16)
}

/// Default state of the block with id `block`.
pub fn block_default_state(block: u16) -> Option<BlockState> {
    let b = table().blocks.get(usize::from(block))?;
    Some(BlockState(b.first + b.default_offset))
}

pub use crate::block_data::{
    Aabb, FluidKind, FluidState, PushReaction, block_entity_type, blocks_motion, collision_boxes,
    destroy_time, explosion_resistance, fluid, is_redstone_conductor, is_replaceable,
    is_signal_source, is_solid, is_solid_full_cube, is_solid_render, item, light_emission, light_opacity,
    propagates_skylight_down, push_reaction, requires_correct_tool,
};

pub use crate::block_class::{block_is_a, classes, classes_of_block};

/// Registry name of the fluid type of the state (`water`, `flowing_water`, `lava`,
/// `flowing_lava`): the id of a fluid tick in the chunk's `fluid_ticks`.
pub fn fluid_type_name(state: BlockState) -> Option<&'static str> {
    let f = fluid(state)?;
    Some(match (f.kind, f.is_source) {
        (FluidKind::Water, true) => "minecraft:water",
        (FluidKind::Water, false) => "minecraft:flowing_water",
        (FluidKind::Lava, true) => "minecraft:lava",
        (FluidKind::Lava, false) => "minecraft:flowing_lava",
    })
}

/// True for `air`, `cave_air` and `void_air`.
pub fn is_air(state: BlockState) -> bool {
    state.is_air()
}

#[cfg(test)]
mod tests;

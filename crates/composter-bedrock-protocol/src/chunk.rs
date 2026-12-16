//! Serialisation of chunk columns for [`crate::packets::LevelChunk`].
//!
//! A *full* chunk payload (sub-chunk count > 0) is
//! `sub-chunk * count | biomes (one storage per sub-chunk) | 0x00 (border blocks) | block entity NBT*`.
//! Sub-chunk requests (`SubChunk`/`SubChunkRequest`) are not implemented.
//!
//! Block values are Bedrock network ids ([`crate::blocks`]); storages use the *network* palette
//! form (zigzag-varint palette entries, flag bit set in the header byte).

use crate::codec::Writer;
use crate::error::{ProtocolError, Result};
use composter_nbt::Compound;

/// Blocks per sub-chunk side.
pub const SUB_CHUNK_SIZE: usize = 16;
/// Values in one storage (16 * 16 * 16).
pub const STORAGE_LEN: usize = 4096;
const SUB_CHUNK_VERSION: u8 = 9;
/// Header byte of a biome storage meaning "same as the previous one".
const COPY_PREVIOUS: u8 = (0x7f << 1) | 1;

/// Index of block `(x, y, z)` (each 0..16) inside a storage: `x << 8 | z << 4 | y`.
pub fn storage_index(x: usize, y: usize, z: usize) -> usize {
    (x << 8) | (z << 4) | y
}

fn bits_for(palette_len: usize) -> u32 {
    // Allowed widths of the format.
    for bits in [1u32, 2, 3, 4, 5, 6, 8, 16] {
        if palette_len <= 1usize << bits {
            return bits;
        }
    }
    16
}

/// Encode a storage of [`STORAGE_LEN`] values. A storage whose values are all equal is written
/// without index words.
pub fn encode_storage(w: &mut Writer, values: &[u32]) -> Result<()> {
    if values.len() != STORAGE_LEN {
        return Err(ProtocolError::InvalidValue {
            what: "storage length",
            value: values.len() as i64,
        });
    }
    let mut palette: Vec<u32> = Vec::new();
    let mut indices = Vec::with_capacity(STORAGE_LEN);
    for v in values {
        let at = match palette.iter().position(|p| p == v) {
            Some(i) => i,
            None => {
                palette.push(*v);
                palette.len() - 1
            }
        };
        indices.push(at as u32);
    }
    if palette.len() == 1 {
        w.u8(1); // 0 bits per block, network flag
        w.var_i32(palette[0] as i32);
        return Ok(());
    }
    let bits = bits_for(palette.len());
    w.u8(((bits << 1) | 1) as u8);
    let per_word = (32 / bits) as usize;
    let words = STORAGE_LEN.div_ceil(per_word);
    for word in 0..words {
        let mut v = 0u32;
        for slot in 0..per_word {
            if let Some(idx) = indices.get(word * per_word + slot) {
                v |= idx << (slot as u32 * bits);
            }
        }
        w.u32(v);
    }
    w.var_i32(palette.len() as i32);
    for p in &palette {
        w.var_i32(*p as i32);
    }
    Ok(())
}

/// One sub-chunk (16x16x16 blocks): `layers` are usually just the block layer, optionally followed
/// by the water layer. `index` is the signed sub-chunk row (`y >> 4`, so -4 for y = -64).
pub fn encode_sub_chunk(index: i8, layers: &[&[u32]]) -> Result<Vec<u8>> {
    let mut w = Writer::new();
    w.u8(SUB_CHUNK_VERSION);
    w.u8(layers.len() as u8);
    w.i8(index);
    for layer in layers {
        encode_storage(&mut w, layer)?;
    }
    Ok(w.into_inner())
}

/// A sub-chunk full of one block.
pub fn uniform_sub_chunk(index: i8, block: u32) -> Vec<u8> {
    let mut w = Writer::new();
    w.u8(SUB_CHUNK_VERSION);
    w.u8(1);
    w.i8(index);
    w.u8(1);
    w.var_i32(block as i32);
    w.into_inner()
}

/// Biomes of one sub-chunk row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BiomeSection {
    Uniform(u32),
    Full(Vec<u32>),
}

/// The biome part of a chunk payload: one storage per sub-chunk, equal neighbours collapsed.
pub fn encode_biomes(sections: &[BiomeSection]) -> Result<Vec<u8>> {
    let mut w = Writer::new();
    let mut previous: Option<&BiomeSection> = None;
    for s in sections {
        if previous == Some(s) {
            w.u8(COPY_PREVIOUS);
        } else {
            match s {
                BiomeSection::Uniform(id) => {
                    w.u8(1);
                    w.var_i32(*id as i32);
                }
                BiomeSection::Full(values) => encode_storage(&mut w, values)?,
            }
        }
        previous = Some(s);
    }
    Ok(w.into_inner())
}

/// Assemble the payload of a full `LevelChunk`.
pub fn assemble_payload(
    sub_chunks: &[Vec<u8>],
    biomes: &[u8],
    block_entities: &[Compound],
) -> Result<Vec<u8>> {
    let mut w = Writer::new();
    for s in sub_chunks {
        w.raw(s);
    }
    w.raw(biomes);
    w.u8(0); // border block count
    for be in block_entities {
        w.nbt_compound(be)?;
    }
    Ok(w.into_inner())
}

/// A chunk column of `sub_chunk_count` rows starting at row `min_row` (-4 for the overworld),
/// filled by `block_at(x, y, z)` (`y` relative to the sub-chunk, 0..16) per row and one biome
/// everywhere. Returns the payload for `LevelChunk::full`.
pub fn encode_column(
    min_row: i8,
    sub_chunk_count: usize,
    biome: u32,
    mut block_at: impl FnMut(i8, usize, usize, usize) -> u32,
) -> Result<Vec<u8>> {
    let mut sub_chunks = Vec::with_capacity(sub_chunk_count);
    let mut values = vec![0u32; STORAGE_LEN];
    for row in 0..sub_chunk_count {
        let index = min_row.wrapping_add(row as i8);
        for x in 0..SUB_CHUNK_SIZE {
            for z in 0..SUB_CHUNK_SIZE {
                for y in 0..SUB_CHUNK_SIZE {
                    values[storage_index(x, y, z)] = block_at(index, x, y, z);
                }
            }
        }
        sub_chunks.push(encode_sub_chunk(index, &[&values])?);
    }
    let biomes = encode_biomes(&vec![BiomeSection::Uniform(biome); sub_chunk_count])?;
    assemble_payload(&sub_chunks, &biomes, &[])
}

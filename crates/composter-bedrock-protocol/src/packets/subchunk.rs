//! Sub-chunk delivery: the client asks for the sub-chunks of a column (`SubChunkRequest`) after
//! a `LevelChunk` in request mode, the server answers with `SubChunk`; `UpdateSubChunkBlocks`
//! batches the block changes of one sub-chunk.
//!
//! The wire layout is the one of the CloudburstMC serializers `SubChunkSerializer_v2193`,
//! `SubChunkRequestSerializer_v1001` and `UpdateSubChunkBlocksSerializer_v465`, which both
//! 2225 and 2259 use.

use super::PacketBody;
use crate::codec::{BlockPos, Reader, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;

/// Values per height map (16 x 16 columns, one signed byte each).
pub const HEIGHT_MAP_LEN: usize = 256;
/// Most sub-chunk offsets one request may list.
pub const MAX_SUB_CHUNK_OFFSETS: usize = 8192;

/// `SubChunk` entry results.
pub mod sub_chunk_result {
    pub const UNDEFINED: u8 = 0;
    pub const SUCCESS: u8 = 1;
    pub const CHUNK_NOT_FOUND: u8 = 2;
    pub const INVALID_DIMENSION: u8 = 3;
    pub const PLAYER_NOT_FOUND: u8 = 4;
    pub const INDEX_OUT_OF_BOUNDS: u8 = 5;
    pub const SUCCESS_ALL_AIR: u8 = 6;
}

/// `SubChunk` height map types.
pub mod height_map_type {
    pub const NO_DATA: u8 = 0;
    pub const HAS_DATA: u8 = 1;
    /// Every column ends above the sub-chunk.
    pub const TOO_HIGH: u8 = 2;
    /// Every column ends below the sub-chunk.
    pub const TOO_LOW: u8 = 3;
    /// Render height map only: the same as the height map.
    pub const COPIED: u8 = 4;
}

/// One sub-chunk of a [`SubChunk`] answer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubChunkEntry {
    /// Offset from the center of the request.
    pub offset: [i8; 3],
    pub result: u8,
    /// The serialised sub-chunk followed by its block entities.
    pub data: Option<Vec<u8>>,
    pub height_map_type: u8,
    /// `HEIGHT_MAP_LEN` values, row-major by z then x.
    pub height_map: Option<Vec<i8>>,
    pub render_height_map_type: u8,
    pub render_height_map: Option<Vec<i8>>,
    /// Cache blob id (client cache only).
    pub blob_id: Option<u64>,
}

fn write_height_map(w: &mut Writer, kind: u8, map: &Option<Vec<i8>>) -> Result<()> {
    w.u8(kind);
    match map {
        Some(map) => {
            if map.len() != HEIGHT_MAP_LEN {
                return Err(ProtocolError::InvalidValue {
                    what: "height map length",
                    value: map.len() as i64,
                });
            }
            w.bool(true);
            for row in map.chunks(16) {
                w.var_u32(16);
                for v in row {
                    w.i8(*v);
                }
            }
        }
        None => w.bool(false),
    }
    Ok(())
}

fn read_height_map(r: &mut Reader<'_>) -> Result<(u8, Option<Vec<i8>>)> {
    let kind = r.u8()?;
    let map = r.optional(|r| {
        let mut map = Vec::with_capacity(HEIGHT_MAP_LEN);
        for _ in 0..HEIGHT_MAP_LEN / 16 {
            let len = r.var_u32()?;
            if len != 16 {
                return Err(ProtocolError::InvalidValue {
                    what: "height map row length",
                    value: i64::from(len),
                });
            }
            for _ in 0..16 {
                map.push(r.i8()?);
            }
        }
        Ok(map)
    })?;
    Ok((kind, map))
}

/// The sub-chunks the client asked for (ID 174).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubChunk {
    pub cache_enabled: bool,
    pub dimension: i32,
    /// The center the entry offsets are relative to, in sub-chunk coordinates.
    pub center: [i32; 3],
    pub entries: Vec<SubChunkEntry>,
}

impl PacketBody for SubChunk {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.bool(self.cache_enabled);
        w.var_i32(self.dimension);
        for v in self.center {
            w.i32(v);
        }
        w.count(self.entries.len());
        for e in &self.entries {
            for v in e.offset {
                w.i8(v);
            }
            w.u8(e.result);
            w.optional(&e.data, |w, d| w.byte_slice(d));
            write_height_map(w, e.height_map_type, &e.height_map)?;
            write_height_map(w, e.render_height_map_type, &e.render_height_map)?;
            w.optional(&e.blob_id, |w, b| w.u64(*b));
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let cache_enabled = r.bool()?;
        let dimension = r.var_i32()?;
        let center = [r.i32()?, r.i32()?, r.i32()?];
        let entries = r.array_with(8, |r| {
            let offset = [r.i8()?, r.i8()?, r.i8()?];
            let result = r.u8()?;
            let data = r.optional(|r| Ok(r.byte_slice_max(8 * 1024 * 1024)?.to_vec()))?;
            let (height_map_type, height_map) = read_height_map(r)?;
            let (render_height_map_type, render_height_map) = read_height_map(r)?;
            let blob_id = r.optional(|r| r.u64())?;
            Ok(SubChunkEntry {
                offset,
                result,
                data,
                height_map_type,
                height_map,
                render_height_map_type,
                render_height_map,
                blob_id,
            })
        })?;
        Ok(Self {
            cache_enabled,
            dimension,
            center,
            entries,
        })
    }
}

/// A request for the sub-chunks around `center` (ID 175).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubChunkRequest {
    pub dimension: i32,
    pub center: [i32; 3],
    pub offsets: Vec<[i8; 3]>,
}

impl PacketBody for SubChunkRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.dimension);
        w.array_with(&self.offsets, |w, o| {
            for v in o {
                w.i8(*v);
            }
        });
        for v in self.center {
            w.i32(v);
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let dimension = r.var_i32()?;
        let offsets = r.array_with_max(3, MAX_SUB_CHUNK_OFFSETS, "sub-chunk offsets", |r| {
            Ok([r.i8()?, r.i8()?, r.i8()?])
        })?;
        Ok(Self {
            dimension,
            center: [r.i32()?, r.i32()?, r.i32()?],
            offsets,
        })
    }
}

/// `UpdateSubChunkBlocks` entry message types.
pub mod block_change_message {
    pub const NONE: u32 = 0;
    pub const CREATE: u32 = 1;
    pub const DESTROY: u32 = 2;
}

/// One changed block of an [`UpdateSubChunkBlocks`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockChange {
    pub position: BlockPos,
    pub runtime_id: u32,
    pub flags: u32,
    /// The entity the change is tied to (a falling block), 0 for none.
    pub message_entity_id: u64,
    pub message_type: u32,
}

impl BlockChange {
    fn encode(&self, w: &mut Writer) {
        w.block_pos(self.position);
        w.var_u32(self.runtime_id);
        w.var_u32(self.flags);
        w.var_u64(self.message_entity_id);
        w.var_u32(self.message_type);
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            position: r.block_pos()?,
            runtime_id: r.var_u32()?,
            flags: r.var_u32()?,
            message_entity_id: r.var_u64()?,
            message_type: r.var_u32()?,
        })
    }
}

/// Block changes of one sub-chunk in a single packet (ID 172).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateSubChunkBlocks {
    /// The block position of the sub-chunk's origin.
    pub position: BlockPos,
    /// Changes of the block layer.
    pub standard: Vec<BlockChange>,
    /// Changes of the liquid layer.
    pub extra: Vec<BlockChange>,
}

impl PacketBody for UpdateSubChunkBlocks {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.block_pos(self.position);
        w.array_with(&self.standard, |w, c| c.encode(w));
        w.array_with(&self.extra, |w, c| c.encode(w));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.block_pos()?,
            standard: r.array_with_max(5, 4096, "block changes", BlockChange::decode)?,
            extra: r.array_with_max(5, 4096, "block changes", BlockChange::decode)?,
        })
    }
}

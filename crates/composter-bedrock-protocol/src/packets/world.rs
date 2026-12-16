//! World-related packets: chunks, blocks, time, chunk radius, and the static join payloads.

use super::PacketBody;
use crate::codec::{BlockPos, ChunkPos, Reader, Vec3, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;
use composter_nbt::{Compound, Tag};
use uuid::Uuid;

/// ID 124: unlike LevelEvent, the position is part of the typed compound
/// payload. Unlike BlockActorData, that compound is not a named NBT root.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelEventGeneric {
    pub event_type: i32,
    pub data: Compound,
}

impl PacketBody for LevelEventGeneric {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.event_type);
        w.compound_value(&self.data)
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self { event_type: r.var_i32()?, data: r.compound_value()? })
    }
}

/// A built-in sound event at a world position (protocol packet 123).
#[derive(Debug, Clone, PartialEq)]
pub struct LevelSoundEvent {
    pub sound: String,
    pub position: Vec3,
    pub extra_data: i32,
    pub entity_type: String,
    pub baby: bool,
    pub global: bool,
    pub entity_unique_id: i64,
    pub fire_at_position: Option<Vec3>,
}

impl PacketBody for LevelSoundEvent {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.sound);
        w.vec3(self.position);
        w.var_i32(self.extra_data);
        w.string(&self.entity_type);
        w.bool(self.baby);
        w.bool(self.global);
        w.i64(self.entity_unique_id);
        w.optional(&self.fire_at_position, |w, p| w.vec3(*p));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            sound: r.string_max(256)?, position: r.vec3()?, extra_data: r.var_i32()?,
            entity_type: r.string_max(256)?, baby: r.bool()?, global: r.bool()?,
            entity_unique_id: r.i64()?, fire_at_position: r.optional(|r| r.vec3())?,
        })
    }
}

/// Moves the client to another dimension (ID 61): it shows a loading screen, forgets its chunks
/// and entities, and answers with `PlayerAction` `DIMENSION_CHANGE_DONE` once it has the new
/// level ready.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeDimension {
    pub dimension: i32,
    pub position: Vec3,
    pub respawn: bool,
    /// Present since 1.21.20; identifies the loading screen shown.
    pub loading_screen_id: Option<u32>,
}

impl PacketBody for ChangeDimension {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.dimension);
        w.vec3(self.position);
        w.bool(self.respawn);
        w.optional(&self.loading_screen_id, |w, v| w.u32(*v));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            dimension: r.var_i32()?,
            position: r.vec3()?,
            respawn: r.bool()?,
            loading_screen_id: r.optional(|r| r.u32())?,
        })
    }
}

/// What a [`BossEvent`] does (`BossEventUpdateType`).
#[derive(Debug, Clone, PartialEq)]
pub enum BossEventKind {
    /// 0: show a new bar.
    Show {
        name: String,
        percent: f32,
        darken: i16,
        color: u32,
        overlay: u32,
    },
    /// 1: a player starts seeing the bar.
    RegisterPlayer(i64),
    /// 2: remove the bar.
    Hide,
    /// 3: a player stops seeing the bar.
    UnregisterPlayer(i64),
    /// 4: new fill, `0.0..=1.0`.
    Percent(f32),
    /// 5: new title.
    Title(String),
    /// 6: screen darkening, colour and overlay.
    Properties {
        darken: i16,
        color: u32,
        overlay: u32,
    },
    /// 7: colour and overlay.
    Style { color: u32, overlay: u32 },
}

/// Boss bar (ID 74). `boss_unique_id` is the actor the bar belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct BossEvent {
    pub boss_unique_id: i64,
    pub kind: BossEventKind,
}
impl PacketBody for BossEvent {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.boss_unique_id);
        match &self.kind {
            BossEventKind::Show {
                name,
                percent,
                darken,
                color,
                overlay,
            } => {
                w.var_u32(0);
                w.string(name);
                w.string(name); // filtered name
                w.f32(*percent);
                w.i16(*darken);
                w.var_u32(*color);
                w.var_u32(*overlay);
            }
            BossEventKind::RegisterPlayer(id) => {
                w.var_u32(1);
                w.var_i64(*id);
            }
            BossEventKind::Hide => w.var_u32(2),
            BossEventKind::UnregisterPlayer(id) => {
                w.var_u32(3);
                w.var_i64(*id);
            }
            BossEventKind::Percent(p) => {
                w.var_u32(4);
                w.f32(*p);
            }
            BossEventKind::Title(name) => {
                w.var_u32(5);
                w.string(name);
                w.string(name);
            }
            BossEventKind::Properties {
                darken,
                color,
                overlay,
            } => {
                w.var_u32(6);
                w.i16(*darken);
                w.var_u32(*color);
                w.var_u32(*overlay);
            }
            BossEventKind::Style { color, overlay } => {
                w.var_u32(7);
                w.var_u32(*color);
                w.var_u32(*overlay);
            }
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let boss_unique_id = r.var_i64()?;
        let kind = match r.var_u32()? {
            0 => {
                let name = r.string()?;
                let _filtered = r.string()?;
                BossEventKind::Show {
                    name,
                    percent: r.f32()?,
                    darken: r.i16()?,
                    color: r.var_u32()?,
                    overlay: r.var_u32()?,
                }
            }
            1 => BossEventKind::RegisterPlayer(r.var_i64()?),
            2 => BossEventKind::Hide,
            3 => BossEventKind::UnregisterPlayer(r.var_i64()?),
            4 => BossEventKind::Percent(r.f32()?),
            5 => {
                let name = r.string()?;
                let _filtered = r.string()?;
                BossEventKind::Title(name)
            }
            6 => BossEventKind::Properties {
                darken: r.i16()?,
                color: r.var_u32()?,
                overlay: r.var_u32()?,
            },
            7 => BossEventKind::Style {
                color: r.var_u32()?,
                overlay: r.var_u32()?,
            },
            other => {
                return Err(ProtocolError::InvalidValue {
                    what: "boss event type",
                    value: i64::from(other),
                });
            }
        };
        Ok(Self {
            boss_unique_id,
            kind,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetDifficulty {
    pub difficulty: u32,
}
impl PacketBody for SetDifficulty {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u32(self.difficulty);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            difficulty: r.var_u32()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetSpawnPosition {
    pub kind: i32,
    pub position: BlockPos,
    pub dimension: i32,
    pub spawn: BlockPos,
}
impl PacketBody for SetSpawnPosition {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.kind);
        w.block_pos(self.position);
        w.var_i32(self.dimension);
        w.block_pos(self.spawn);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            kind: r.var_i32()?,
            position: r.block_pos()?,
            dimension: r.var_i32()?,
            spawn: r.block_pos()?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockPickRequest {
    pub position: BlockPos,
    pub include_data: bool,
    pub hotbar_slot: u8,
}
impl PacketBody for BlockPickRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.block_pos(self.position);
        w.bool(self.include_data);
        w.u8(self.hotbar_slot);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.block_pos()?,
            include_data: r.bool()?,
            hotbar_slot: r.u8()?,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActorPickRequest {
    pub entity_id: i64,
    pub hotbar_slot: u8,
    pub include_data: bool,
}
impl PacketBody for ActorPickRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.i64(self.entity_id);
        w.u8(self.hotbar_slot);
        w.bool(self.include_data);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_id: r.i64()?,
            hotbar_slot: r.u8()?,
            include_data: r.bool()?,
        })
    }
}

/// `SetTime`: day time in ticks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetTime {
    pub time: i32,
}

impl PacketBody for SetTime {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.time);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self { time: r.var_i32()? })
    }
}

/// `UpdateBlock` flag bits.
pub mod block_update_flags {
    pub const NEIGHBOURS: u32 = 1;
    pub const NETWORK: u32 = 2;
    pub const NO_GRAPHIC: u32 = 4;
    pub const PRIORITY: u32 = 8;
    /// What servers normally send.
    pub const DEFAULT: u32 = NEIGHBOURS | NETWORK;
}

/// Set one block. `block_runtime_id` is the hashed network id (see [`crate::blocks`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateBlock {
    pub position: BlockPos,
    pub block_runtime_id: u32,
    pub flags: u32,
    /// 0 = the normal layer, 1 = liquid layer.
    pub layer: u32,
}

impl PacketBody for UpdateBlock {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.block_pos(self.position);
        w.var_u32(self.block_runtime_id);
        w.var_u32(self.flags);
        w.var_u32(self.layer);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.block_pos()?,
            block_runtime_id: r.var_u32()?,
            flags: r.var_u32()?,
            layer: r.var_u32()?,
        })
    }
}

/// Replace a block actor's client-side data with a network-little-endian NBT compound.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockActorData {
    pub position: BlockPos,
    pub data: Compound,
}

impl PacketBody for BlockActorData {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.block_pos(self.position);
        w.nbt_compound(&self.data)
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.block_pos()?,
            data: r.nbt_compound()?,
        })
    }
}

/// Defines a client-side volume entity (ID 166, protocol 2225 only).
#[derive(Debug, Clone, PartialEq)]
pub struct AddVolumeEntity {
    pub entity_runtime_id: u32,
    pub components: Compound,
    pub json_identifier: String,
    pub instance_name: String,
    pub min_bounds: BlockPos,
    pub max_bounds: BlockPos,
    pub dimension: i32,
    pub engine_version: String,
}

impl PacketBody for AddVolumeEntity {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u32(self.entity_runtime_id);
        w.nbt_compound(&self.components)?;
        w.string(&self.json_identifier);
        w.string(&self.instance_name);
        w.block_pos(self.min_bounds);
        w.block_pos(self.max_bounds);
        w.var_i32(self.dimension);
        w.string(&self.engine_version);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let entity_runtime_id = r.var_u32()?;
        let components = match r.nbt()? {
            Tag::Compound(components) => components,
            other => {
                return Err(ProtocolError::InvalidValue {
                    what: "volume entity components NBT root type",
                    value: i64::from(other.type_id()),
                });
            }
        };
        Ok(Self {
            entity_runtime_id,
            components,
            json_identifier: r.string()?,
            instance_name: r.string()?,
            min_bounds: r.block_pos()?,
            max_bounds: r.block_pos()?,
            dimension: r.var_i32()?,
            engine_version: r.string()?,
        })
    }
}

/// Removes a client-side volume entity (ID 167, protocol 2225 only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveVolumeEntity {
    pub entity_runtime_id: u32,
    pub dimension: i32,
}

impl PacketBody for RemoveVolumeEntity {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u32(self.entity_runtime_id);
        w.var_i32(self.dimension);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u32()?,
            dimension: r.var_i32()?,
        })
    }
}

/// Shared by the structure editor and template requests. The entity ID
/// describes the last editor and must never determine permissions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StructureSettings {
    pub palette: String,
    pub ignore_entities: bool,
    pub ignore_blocks: bool,
    pub allow_non_ticking: bool,
    pub size: BlockPos,
    pub offset: BlockPos,
    pub editor: i64,
    pub rotation: u8,
    pub mirror: u8,
    pub animation: u8,
    pub animation_duration: f32,
    pub integrity: f32,
    pub seed: u32,
    pub pivot: Vec3,
}

impl StructureSettings {
    fn encode(&self, w: &mut Writer) {
        w.string(&self.palette);
        w.bool(self.ignore_entities);
        w.bool(self.ignore_blocks);
        w.bool(self.allow_non_ticking);
        w.block_pos(self.size);
        w.block_pos(self.offset);
        w.var_i64(self.editor);
        w.u8(self.rotation);
        w.u8(self.mirror);
        w.u8(self.animation);
        w.f32(self.animation_duration);
        w.f32(self.integrity);
        w.u32(self.seed);
        w.vec3(self.pivot);
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            palette: r.string_max(256)?,
            ignore_entities: r.bool()?,
            ignore_blocks: r.bool()?,
            allow_non_ticking: r.bool()?,
            size: r.block_pos()?,
            offset: r.block_pos()?,
            editor: r.var_i64()?,
            rotation: r.u8()?,
            mirror: r.u8()?,
            animation: r.u8()?,
            animation_duration: r.f32()?,
            integrity: r.f32()?,
            seed: r.u32()?,
            pivot: r.vec3()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructureTemplateDataRequest {
    pub name: String,
    pub position: BlockPos,
    pub settings: StructureSettings,
    /// 1 export from save, 2 export from load, 3 query a saved template.
    pub operation: u8,
}

impl PacketBody for StructureTemplateDataRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.name);
        w.block_pos(self.position);
        self.settings.encode(w);
        w.u8(self.operation);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            name: r.string_max(256)?,
            position: r.block_pos()?,
            settings: StructureSettings::decode(r)?,
            operation: r.u8()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructureTemplateDataResponse {
    pub name: String,
    /// None is a failed lookup, not a successful empty template.
    pub template: Option<Compound>,
    /// 1 export, 2 query.
    pub response_type: u8,
}

impl PacketBody for StructureTemplateDataResponse {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.name);
        w.bool(self.template.is_some());
        if let Some(template) = &self.template { w.nbt_compound(template)?; }
        w.u8(self.response_type);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            name: r.string_max(256)?,
            template: r.optional(|r| r.nbt_compound())?,
            response_type: r.u8()?,
        })
    }
}

/// StructureEditorData and StructureSettings in the order of the 2225/2259
/// packet schemas. The actor ID is advisory; the session owns the edit.
#[derive(Debug, Clone, PartialEq)]
pub struct StructureBlockUpdate {
    pub position: BlockPos,
    pub name: String,
    pub filtered_name: Option<String>,
    pub metadata: String,
    pub include_players: bool,
    pub show_bounds: bool,
    pub mode: i32,
    pub settings: StructureSettings,
    pub redstone_save_mode: u8,
    pub trigger: bool,
    pub waterlogged: bool,
    /// Added in protocol 2259.
    pub keep_structure_void: bool,
}

impl PacketBody for StructureBlockUpdate {
    fn encode(&self, w: &mut Writer, version: ProtocolVersion) -> Result<()> {
        w.block_pos(self.position);
        w.string(&self.name);
        w.optional(&self.filtered_name, |w, v| w.string(v));
        w.string(&self.metadata);
        w.bool(self.include_players);
        w.bool(self.show_bounds);
        w.var_i32(self.mode);
        self.settings.encode(w);
        w.u8(self.redstone_save_mode);
        w.bool(self.trigger);
        w.bool(self.waterlogged);
        if version.number() >= 2259 {
            w.bool(self.keep_structure_void);
        }
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, version: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.block_pos()?,
            name: r.string_max(256)?,
            filtered_name: r.optional(|r| r.string_max(256))?,
            metadata: r.string_max(512)?,
            include_players: r.bool()?,
            show_bounds: r.bool()?,
            mode: r.var_i32()?,
            settings: StructureSettings::decode(r)?,
            redstone_save_mode: r.u8()?,
            trigger: r.bool()?,
            waterlogged: r.bool()?,
            keep_structure_void: version.number() >= 2259 && r.bool()?,
        })
    }
}

/// Client asks for a view distance (in chunks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestChunkRadius {
    pub radius: i32,
    pub max_radius: u8,
}

impl PacketBody for RequestChunkRadius {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.radius);
        w.u8(self.max_radius);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            radius: r.var_i32()?,
            max_radius: r.u8()?,
        })
    }
}

/// Server's answer: the radius it actually grants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkRadiusUpdated {
    pub radius: i32,
}

impl PacketBody for ChunkRadiusUpdated {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.radius);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            radius: r.var_i32()?,
        })
    }
}

/// Tells the client the centre and radius (in **blocks**) of the area it should render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkChunkPublisherUpdate {
    pub position: BlockPos,
    pub radius: u32,
    /// Chunks the client already has and may keep; a fresh server sends none.
    pub saved_chunks: Vec<ChunkPos>,
}

impl NetworkChunkPublisherUpdate {
    /// `radius_chunks` is the view distance in chunks; the wire value is in blocks.
    pub fn new(position: BlockPos, radius_chunks: u32) -> Self {
        Self {
            position,
            radius: radius_chunks.saturating_mul(16),
            saved_chunks: Vec::new(),
        }
    }
}

const MAX_SAVED_CHUNKS: usize = 9216;

impl PacketBody for NetworkChunkPublisherUpdate {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        if self.saved_chunks.len() > MAX_SAVED_CHUNKS {
            return Err(ProtocolError::TooLarge {
                what: "saved chunks",
                len: self.saved_chunks.len(),
                max: MAX_SAVED_CHUNKS,
            });
        }
        w.block_pos(self.position);
        w.var_u32(self.radius);
        w.u32(self.saved_chunks.len() as u32);
        for c in &self.saved_chunks {
            w.chunk_pos(*c);
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let position = r.block_pos()?;
        let radius = r.var_u32()?;
        let n = r.count_u32(2)?;
        if n > MAX_SAVED_CHUNKS {
            return Err(ProtocolError::TooLarge {
                what: "saved chunks",
                len: n,
                max: MAX_SAVED_CHUNKS,
            });
        }
        let mut saved_chunks = crate::codec::vec_for_count(n);
        for _ in 0..n {
            saved_chunks.push(r.chunk_pos()?);
        }
        Ok(Self {
            position,
            radius,
            saved_chunks,
        })
    }
}

/// One chunk column. `payload` is the serialised sub-chunks followed by biomes, border byte and
/// block entities (see [`crate::chunk`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelChunk {
    pub position: ChunkPos,
    pub dimension: i32,
    /// Number of sub-chunks inside `payload` (at most 64). With sub-chunk requests the value is
    /// 0 and `sub_chunk_limit` is set instead.
    pub sub_chunk_count: u32,
    pub sub_chunk_limit: Option<i32>,
    pub cache_enabled: bool,
    pub blob_hashes: Vec<u64>,
    pub payload: Vec<u8>,
    pub client_biome_update: bool,
}

impl LevelChunk {
    /// A full chunk without client-side caching.
    pub fn full(
        position: ChunkPos,
        dimension: i32,
        sub_chunk_count: u32,
        payload: Vec<u8>,
    ) -> Self {
        Self {
            position,
            dimension,
            sub_chunk_count,
            sub_chunk_limit: None,
            cache_enabled: false,
            blob_hashes: Vec::new(),
            payload,
            client_biome_update: false,
        }
    }
}

/// Largest payload accepted when decoding (the client never sends this packet).
const MAX_CHUNK_PAYLOAD: usize = 8 * 1024 * 1024;

impl PacketBody for LevelChunk {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        if self.sub_chunk_count > 64 {
            return Err(ProtocolError::TooLarge {
                what: "sub-chunk count",
                len: self.sub_chunk_count as usize,
                max: 64,
            });
        }
        w.chunk_pos(self.position);
        w.var_i32(self.dimension);
        w.var_u32(self.sub_chunk_count);
        w.optional(&self.sub_chunk_limit, |w, v| w.var_i32(*v));
        w.bool(self.cache_enabled);
        w.array_with(&self.blob_hashes, |w, h| w.u64(*h));
        w.byte_slice(&self.payload);
        w.bool(self.client_biome_update);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let position = r.chunk_pos()?;
        let dimension = r.var_i32()?;
        let sub_chunk_count = r.var_u32()?;
        if sub_chunk_count > 64 {
            return Err(ProtocolError::TooLarge {
                what: "sub-chunk count",
                len: sub_chunk_count as usize,
                max: 64,
            });
        }
        Ok(Self {
            position,
            dimension,
            sub_chunk_count,
            sub_chunk_limit: r.optional(|r| r.var_i32())?,
            cache_enabled: r.bool()?,
            blob_hashes: r.array_with(8, |r| r.u64())?,
            payload: r.byte_slice_max(MAX_CHUNK_PAYLOAD)?.to_vec(),
            client_biome_update: r.bool()?,
        })
    }
}

/// Client says its world is loaded and it can be controlled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetLocalPlayerAsInitialised {
    pub entity_runtime_id: u64,
}

impl PacketBody for SetLocalPlayerAsInitialised {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
        })
    }
}

/// One biome of a [`BiomeDefinitionList`]. Chunk-generation data (client-side terrain
/// prediction) is not supported; decoding such data fails, encoding never writes it.
#[derive(Debug, Clone, PartialEq)]
pub struct BiomeDefinition {
    /// Index into [`BiomeDefinitionList::string_list`].
    pub name_index: i16,
    /// -1 for vanilla biomes (the client knows their ids by name).
    pub biome_id: i16,
    pub temperature: f32,
    pub downfall: f32,
    pub foliage_snow: f32,
    pub depth: f32,
    pub scale: f32,
    /// ARGB.
    pub map_water_colour: i32,
    pub rain: bool,
    pub tags: Option<Vec<u16>>,
}

/// All biomes, sent once during the join.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BiomeDefinitionList {
    pub definitions: Vec<BiomeDefinition>,
    pub string_list: Vec<String>,
}

impl PacketBody for BiomeDefinitionList {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.definitions, |w, d| {
            w.i16(d.name_index);
            w.i16(d.biome_id);
            w.f32(d.temperature);
            w.f32(d.downfall);
            w.f32(d.foliage_snow);
            w.f32(d.depth);
            w.f32(d.scale);
            w.i32(d.map_water_colour);
            w.bool(d.rain);
            w.optional(&d.tags, |w, tags| w.array_with(tags, |w, t| w.u16(*t)));
            w.bool(false); // no chunk generation data
        });
        w.array_with(&self.string_list, |w, s| w.string(s));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let definitions = r.array_with(30, |r| {
            let d = BiomeDefinition {
                name_index: r.i16()?,
                biome_id: r.i16()?,
                temperature: r.f32()?,
                downfall: r.f32()?,
                foliage_snow: r.f32()?,
                depth: r.f32()?,
                scale: r.f32()?,
                map_water_colour: r.i32()?,
                rain: r.bool()?,
                tags: r.optional(|r| r.array_with(2, |r| r.u16()))?,
            };
            if r.bool()? {
                return Err(ProtocolError::InvalidValue {
                    what: "biome chunk generation data (unsupported)",
                    value: 1,
                });
            }
            Ok(d)
        })?;
        Ok(Self {
            definitions,
            string_list: r.array_with(1, |r| r.string())?,
        })
    }
}

/// Entities the client may spawn, as network NBT `{"idlist": [{"id": "minecraft:..."}]}`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AvailableActorIdentifiers {
    pub identifiers: Compound,
}

impl AvailableActorIdentifiers {
    pub fn from_identifiers<'a>(ids: impl IntoIterator<Item = &'a str>) -> Self {
        let list = ids
            .into_iter()
            .map(|id| {
                let mut c = Compound::new();
                c.insert("id".to_owned(), Tag::String(id.to_owned()));
                Tag::Compound(c)
            })
            .collect();
        let mut root = Compound::new();
        root.insert("idlist".to_owned(), Tag::List(list));
        Self { identifiers: root }
    }
}

impl PacketBody for AvailableActorIdentifiers {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.nbt_compound(&self.identifiers)
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            identifiers: r.nbt_compound()?,
        })
    }
}

/// A custom dimension (only needed when the server defines dimensions of its own).
#[derive(Debug, Clone, PartialEq)]
pub struct DimensionDefinition {
    pub name: String,
    pub minimum_y: i32,
    pub height_range: i32,
    pub generator: i32,
    pub dimension_type: i32,
    pub pack_id: Uuid,
    pub default_biome: String,
    pub cloud_height: i32,
    pub render_clouds: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DimensionData {
    pub definitions: Vec<DimensionDefinition>,
}

impl PacketBody for DimensionData {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.definitions, |w, d| {
            w.string(&d.name);
            w.var_i32(d.minimum_y);
            w.var_i32(d.height_range);
            w.var_i32(d.generator);
            w.var_i32(d.dimension_type);
            w.uuid(&d.pack_id);
            w.string(&d.default_biome);
            w.var_i32(d.cloud_height);
            w.bool(d.render_clouds);
        });
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            definitions: r.array_with(10, |r| {
                Ok(DimensionDefinition {
                    name: r.string()?,
                    minimum_y: r.var_i32()?,
                    height_range: r.var_i32()?,
                    generator: r.var_i32()?,
                    dimension_type: r.var_i32()?,
                    pack_id: r.uuid()?,
                    default_biome: r.string()?,
                    cloud_height: r.var_i32()?,
                    render_clouds: r.bool()?,
                })
            })?,
        })
    }
}

/// Jigsaw data registry. Vanilla clients accept four empty lists.
#[derive(Debug, Clone, PartialEq)]
pub struct JigsawStructureData {
    pub data: Compound,
}

impl JigsawStructureData {
    pub fn empty() -> Self {
        let mut data = Compound::new();
        for key in ["processors", "template_pools", "jigsaws", "structure_sets"] {
            data.insert(key.to_owned(), Tag::List(Vec::new()));
        }
        Self { data }
    }
}

impl PacketBody for JigsawStructureData {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.nbt_compound(&self.data)
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            data: r.nbt_compound()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VoxelShape {
    pub x_size: u8,
    pub y_size: u8,
    pub z_size: u8,
    pub storage: Vec<u8>,
    pub x_coordinates: Vec<f32>,
    pub y_coordinates: Vec<f32>,
    pub z_coordinates: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoxelShapeName {
    pub name: String,
    pub id: u16,
}

/// Collision shape registry; an empty one is accepted.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VoxelShapes {
    pub shapes: Vec<VoxelShape>,
    pub names: Vec<VoxelShapeName>,
    pub custom_shape_count: u16,
}

impl PacketBody for VoxelShapes {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.shapes, |w, s| {
            w.u8(s.x_size);
            w.u8(s.y_size);
            w.u8(s.z_size);
            w.array_with(&s.storage, |w, b| w.u8(*b));
            for axis in [&s.x_coordinates, &s.y_coordinates, &s.z_coordinates] {
                w.array_with(axis, |w, f| w.f32(*f));
            }
        });
        w.array_with(&self.names, |w, n| {
            w.string(&n.name);
            w.u16(n.id);
        });
        w.u16(self.custom_shape_count);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let shapes = r.array_with(6, |r| {
            Ok(VoxelShape {
                x_size: r.u8()?,
                y_size: r.u8()?,
                z_size: r.u8()?,
                storage: r.array_with(1, |r| r.u8())?,
                x_coordinates: r.array_with(4, |r| r.f32())?,
                y_coordinates: r.array_with(4, |r| r.f32())?,
                z_coordinates: r.array_with(4, |r| r.f32())?,
            })
        })?;
        let names = r.array_with(3, |r| {
            Ok(VoxelShapeName {
                name: r.string()?,
                id: r.u16()?,
            })
        })?;
        Ok(Self {
            shapes,
            names,
            custom_shape_count: r.u16()?,
        })
    }
}

pub mod level_event {
    pub const SOUND_FIZZ: i32 = 1004;
    pub const PARTICLE_DESTROY_BLOCK: i32 = 2001;
    pub const PARTICLES_FIZZ_EFFECT: i32 = 2029;
    pub const PARTICLES_EXPLOSION: i32 = 2025;
    pub const START_RAINING: i32 = 3001;
    pub const START_THUNDERSTORM: i32 = 3002;
    pub const STOP_RAINING: i32 = 3003;
    pub const STOP_THUNDERSTORM: i32 = 3004;
    pub const BLOCK_START_BREAK: i32 = 3600;
    pub const BLOCK_STOP_BREAK: i32 = 3601;
    pub const BLOCK_UPDATE_BREAK: i32 = 3602;
    /// `PARTICLE_EYE_OF_ENDER_DEATH`: the shards of a breaking eye of ender.
    pub const PARTICLES_EYE_OF_ENDER_DEATH: i32 = 2003;
    /// `PARTICLE_ELECTRIC_SPARK` (gophertunnel `LevelEventParticlesElectricSpark`).
    pub const PARTICLES_ELECTRIC_SPARK: i32 = 2033;
    /// `PARTICLE_SCULK_SHRIEK`: the rings of a shrieking sculk shrieker.
    pub const PARTICLE_SCULK_SHRIEK: i32 = 2035;
    pub const SCULK_CATALYST_BLOOM: i32 = 2036;
    /// A sculk charge; `data` carries the charge and the faces (format unverified).
    pub const SCULK_CHARGE: i32 = 2037;
    pub const SCULK_CHARGE_POP: i32 = 2038;
    pub const SONIC_EXPLOSION: i32 = 2039;
    /// `LevelEventParticlesWindExplosion`.
    pub const PARTICLES_WIND_EXPLOSION: i32 = 3614;
    /// `LevelEventParticlesBreezeWindExplosion`.
    pub const PARTICLES_BREEZE_WIND_EXPLOSION: i32 = 3610;
}

/// Spawns a named particle effect (ID 118; `SpawnParticleEffectPacket`). The name has to be an
/// effect the client knows (vanilla ones such as `minecraft:sonic_explosion`).
#[derive(Debug, Clone, PartialEq)]
pub struct SpawnParticleEffect {
    pub dimension: u8,
    /// The actor the position is relative to, `-1` for the world.
    pub entity_unique_id: i64,
    pub position: Vec3,
    pub particle_name: String,
    /// JSON map of Molang variables (2225 and 2259 carry it as an optional string).
    pub molang_variables: Option<String>,
}

impl SpawnParticleEffect {
    pub fn at(dimension: u8, position: Vec3, name: &str) -> Self {
        Self {
            dimension,
            entity_unique_id: -1,
            position,
            particle_name: name.to_owned(),
            molang_variables: None,
        }
    }
}

impl PacketBody for SpawnParticleEffect {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.dimension);
        w.var_i64(self.entity_unique_id);
        w.vec3(self.position);
        w.string(&self.particle_name);
        w.optional(&self.molang_variables, |w, s| w.string(s));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            dimension: r.u8()?,
            entity_unique_id: r.var_i64()?,
            position: r.vec3()?,
            particle_name: r.string_max(256)?,
            molang_variables: r.optional(|r| r.string_max(4096))?,
        })
    }
}

/// World-level particle, sound or block-break event (ID 25).
#[derive(Debug, Clone, PartialEq)]
pub struct LevelEvent {
    pub event_type: i32,
    pub position: Vec3,
    pub data: i32,
}

impl PacketBody for LevelEvent {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.event_type);
        w.vec3(self.position);
        w.var_i32(self.data);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            event_type: r.var_i32()?,
            position: r.vec3()?,
            data: r.var_i32()?,
        })
    }
}

pub mod block_event {
    pub const CHANGE_CHEST_STATE: i32 = 1;
}

/// Block-specific event such as a chest lid opening or closing (ID 26).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockEvent {
    pub position: BlockPos,
    pub event_type: i32,
    pub event_data: i32,
}

impl PacketBody for BlockEvent {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.block_pos(self.position);
        w.var_i32(self.event_type);
        w.var_i32(self.event_data);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.block_pos()?,
            event_type: r.var_i32()?,
            event_data: r.var_i32()?,
        })
    }
}

/// Stop a named sound, or every sound (ID 87).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StopSound {
    pub sound_name: String,
    pub stop_all: bool,
    pub stop_music_legacy: bool,
}

impl PacketBody for StopSound {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.sound_name);
        w.bool(self.stop_all);
        w.bool(self.stop_music_legacy);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            sound_name: r.string_max(256)?,
            stop_all: r.bool()?,
            stop_music_legacy: r.bool()?,
        })
    }
}

/// Sends the client to another server (ID 85; `TransferPacket`). Layout from the Mojang schema
/// (`Server Address`, `Server Port`, `Reload World`, then the optional `Gatherings Configuration`
/// and, from 2259, the optional `Server Transfer Settings`): the two trailing optionals are not in
/// the schema's `required` list and are written as absent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Transfer {
    pub address: String,
    pub port: u16,
    pub reload_world: bool,
}

impl PacketBody for Transfer {
    fn encode(&self, w: &mut Writer, v: ProtocolVersion) -> Result<()> {
        w.string(&self.address);
        w.u16(self.port);
        w.bool(self.reload_world);
        // Gatherings Configuration: absent.
        w.bool(false);
        if v.at_least(ProtocolVersion::V2259) {
            // Server Transfer Settings: absent.
            w.bool(false);
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, v: ProtocolVersion) -> Result<Self> {
        let packet = Self {
            address: r.string_max(256)?,
            port: r.u16()?,
            reload_world: r.bool()?,
        };
        let optionals = if v.at_least(ProtocolVersion::V2259) { 2 } else { 1 };
        for _ in 0..optionals {
            // Only absent optionals are ever sent; a present one is not modelled.
            if r.bool()? {
                return Err(ProtocolError::InvalidValue {
                    what: "transfer optional",
                    value: 1,
                });
            }
        }
        Ok(packet)
    }
}

/// What a [`BookEdit`] does (`BookEditPacket.Action`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BookEditAction {
    /// Replace the text of `page`.
    ReplacePage {
        page: u8,
        text: String,
        photo: String,
    },
    /// Insert a page with `text` at `page`.
    AddPage {
        page: u8,
        text: String,
        photo: String,
    },
    DeletePage {
        page: u8,
    },
    SwapPages {
        page: u8,
        other: u8,
    },
    /// Sign the book.
    Sign {
        title: String,
        author: String,
        xuid: String,
    },
}

/// The client edited or signed a writable book (ID 97).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookEdit {
    /// The inventory slot (hotbar slot, 40 for the off hand is not used by this client).
    pub slot: u8,
    pub action: BookEditAction,
}

impl PacketBody for BookEdit {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        match &self.action {
            BookEditAction::ReplacePage { page, text, photo } => {
                w.u8(0);
                w.u8(self.slot);
                w.u8(*page);
                w.string(text);
                w.string(photo);
            }
            BookEditAction::AddPage { page, text, photo } => {
                w.u8(1);
                w.u8(self.slot);
                w.u8(*page);
                w.string(text);
                w.string(photo);
            }
            BookEditAction::DeletePage { page } => {
                w.u8(2);
                w.u8(self.slot);
                w.u8(*page);
            }
            BookEditAction::SwapPages { page, other } => {
                w.u8(3);
                w.u8(self.slot);
                w.u8(*page);
                w.u8(*other);
            }
            BookEditAction::Sign {
                title,
                author,
                xuid,
            } => {
                w.u8(4);
                w.u8(self.slot);
                w.string(title);
                w.string(author);
                w.string(xuid);
            }
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let kind = r.u8()?;
        let slot = r.u8()?;
        let action = match kind {
            0 | 1 => {
                let page = r.u8()?;
                let text = r.string_max(2048)?;
                let photo = r.string_max(256)?;
                if kind == 0 {
                    BookEditAction::ReplacePage { page, text, photo }
                } else {
                    BookEditAction::AddPage { page, text, photo }
                }
            }
            2 => BookEditAction::DeletePage { page: r.u8()? },
            3 => BookEditAction::SwapPages {
                page: r.u8()?,
                other: r.u8()?,
            },
            4 => BookEditAction::Sign {
                title: r.string_max(256)?,
                author: r.string_max(256)?,
                xuid: r.string_max(256)?,
            },
            other => {
                return Err(ProtocolError::InvalidValue {
                    what: "book edit action",
                    value: i64::from(other),
                });
            }
        };
        Ok(Self { slot, action })
    }
}

/// The lectern screen turned to `page` (ID 125); `total_pages` is what the client shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LecternUpdate {
    pub page: u8,
    pub total_pages: u8,
    pub position: BlockPos,
}

impl PacketBody for LecternUpdate {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.page);
        w.u8(self.total_pages);
        w.block_pos(self.position);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            page: r.u8()?,
            total_pages: r.u8()?,
            position: r.block_pos()?,
        })
    }
}

/// The player switched a slot of the open crafter on or off (ID 306,
/// `PlayerToggleCrafterSlotRequestPacket`; the position is three plain little-endian `i32`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToggleCrafterSlotRequest {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub slot: u8,
    pub disabled: bool,
}

impl PacketBody for ToggleCrafterSlotRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.i32(self.x);
        w.i32(self.y);
        w.i32(self.z);
        w.u8(self.slot);
        w.bool(self.disabled);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            x: r.i32()?,
            y: r.i32()?,
            z: r.i32()?,
            slot: r.u8()?,
            disabled: r.bool()?,
        })
    }
}

/// The command block screen was confirmed (ID 78). `mode` is 0 impulse, 1 repeating, 2 chain;
/// `redstone` is "needs redstone" (the opposite of "always active").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandBlockUpdate {
    /// `Some` for a command block; `None` for a command block minecart (`minecart`).
    pub block: Option<CommandBlockTarget>,
    /// The runtime id of the minecart when `block` is `None`.
    pub minecart: u64,
    pub command: String,
    pub last_output: String,
    pub name: String,
    pub filtered_name: String,
    pub track_output: bool,
    pub tick_delay: u32,
    pub execute_on_first_tick: bool,
}

/// The block a [`CommandBlockUpdate`] edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandBlockTarget {
    pub position: BlockPos,
    pub mode: u32,
    pub redstone: bool,
    pub conditional: bool,
}

impl PacketBody for CommandBlockUpdate {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.bool(self.block.is_some());
        match &self.block {
            Some(b) => {
                w.block_pos(b.position);
                w.var_u32(b.mode);
                w.bool(b.redstone);
                w.bool(b.conditional);
            }
            None => w.var_u64(self.minecart),
        }
        w.string(&self.command);
        w.string(&self.last_output);
        w.string(&self.name);
        w.string(&self.filtered_name);
        w.bool(self.track_output);
        w.u32(self.tick_delay);
        w.bool(self.execute_on_first_tick);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let is_block = r.bool()?;
        let (block, minecart) = if is_block {
            (
                Some(CommandBlockTarget {
                    position: r.block_pos()?,
                    mode: r.var_u32()?,
                    redstone: r.bool()?,
                    conditional: r.bool()?,
                }),
                0,
            )
        } else {
            (None, r.var_u64()?)
        };
        Ok(Self {
            block,
            minecart,
            command: r.string()?,
            last_output: r.string()?,
            name: r.string()?,
            filtered_name: r.string()?,
            track_output: r.bool()?,
            tick_delay: r.u32()?,
            execute_on_first_tick: r.bool()?,
        })
    }
}

/// The server asks the client to open the sign editor for one side (ID 303).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenSign {
    pub position: BlockPos,
    pub front: bool,
}

impl PacketBody for OpenSign {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.block_pos(self.position);
        w.bool(self.front);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.block_pos()?,
            front: r.bool()?,
        })
    }
}

/// Play a named sound at a position (ID 86). On the wire, position is scaled by 8 as a `BlockPos`.
/// 2259 appends `start_delay_seconds` and `attach_entity_runtime_id`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlaySound {
    pub sound_name: String,
    pub position: Vec3,
    pub volume: f32,
    pub pitch: f32,
    pub loop_count: i32,
    pub bypass_listener_range_check: bool,
    pub handle: Option<u64>,
    pub playback_position_seconds: Option<f32>,
    /// 2259+: optional start delay in seconds.
    pub start_delay_seconds: Option<f32>,
    /// 2259+: optional entity runtime ID to attach the sound to.
    pub attach_entity_runtime_id: Option<u64>,
}

impl PacketBody for PlaySound {
    fn encode(&self, w: &mut Writer, version: ProtocolVersion) -> Result<()> {
        w.string(&self.sound_name);
        w.block_pos(BlockPos {
            x: (self.position.x * 8.0) as i32,
            y: (self.position.y * 8.0) as i32,
            z: (self.position.z * 8.0) as i32,
        });
        w.f32(self.volume);
        w.f32(self.pitch);
        w.var_i32(self.loop_count);
        w.bool(self.bypass_listener_range_check);
        w.optional(&self.handle, |w, h| w.u64(*h));
        w.optional(&self.playback_position_seconds, |w, p| w.f32(*p));
        if version.at_least(ProtocolVersion::V2259) {
            w.optional(&self.start_delay_seconds, |w, d| w.f32(*d));
            w.optional(&self.attach_entity_runtime_id, |w, id| w.var_u64(*id));
        }
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, version: ProtocolVersion) -> Result<Self> {
        let sound_name = r.string_max(256)?;
        let bp = r.block_pos()?;
        let position = Vec3::new(bp.x as f32 / 8.0, bp.y as f32 / 8.0, bp.z as f32 / 8.0);
        let volume = r.f32()?;
        let pitch = r.f32()?;
        let loop_count = r.var_i32()?;
        let bypass_listener_range_check = r.bool()?;
        let handle = r.optional(|r| r.u64())?;
        let playback_position_seconds = r.optional(|r| r.f32())?;
        let (start_delay_seconds, attach_entity_runtime_id) =
            if version.at_least(ProtocolVersion::V2259) {
                (r.optional(|r| r.f32())?, r.optional(|r| r.var_u64())?)
            } else {
                (None, None)
            };
        Ok(Self {
            sound_name,
            position,
            volume,
            pitch,
            loop_count,
            bypass_listener_range_check,
            handle,
            playback_position_seconds,
            start_delay_seconds,
            attach_entity_runtime_id,
        })
    }
}

/// `PlayerStartItemCooldown`: the item category (the shield's is `shield`) cools down for
/// `ticks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerStartItemCooldown {
    pub category: String,
    pub ticks: i32,
}

impl PacketBody for PlayerStartItemCooldown {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.category);
        w.var_i32(self.ticks);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            category: r.string_max(256)?,
            ticks: r.var_i32()?,
        })
    }
}

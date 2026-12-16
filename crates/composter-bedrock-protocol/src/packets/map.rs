//! Paintings and maps: `AddPainting`, `ClientBoundMapItemData` and `MapInfoRequest`.
//!
//! The layouts follow gophertunnel (`add_painting.go`, `client_bound_map_item_data.go`,
//! `map_info_request.go`, `map.go`), which matches protocol 2225 and 2259. The 2269 documents
//! describe a reflected layout that neither supported version uses.

use super::PacketBody;
use crate::codec::{BlockPos, Reader, Vec3, Writer};
use crate::error::Result;
use crate::version::ProtocolVersion;

/// Resolve the tracking handle attached to a lodestone compass (ID 154).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionTrackingDBClientRequest {
    pub action: u8,
    pub tracking_id: i32,
}

impl PacketBody for PositionTrackingDBClientRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.action);
        w.var_i32(self.tracking_id);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            action: r.u8()?,
            tracking_id: r.var_i32()?,
        })
    }
}

/// Update (0), destroy (1), or report an unknown (2) handle (ID 153).
#[derive(Debug, Clone, PartialEq)]
pub struct PositionTrackingDBServerBroadcast {
    pub action: u8,
    pub tracking_id: i32,
    pub payload: composter_nbt::Compound,
}

impl PacketBody for PositionTrackingDBServerBroadcast {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.action);
        w.var_i32(self.tracking_id);
        w.nbt_compound(&self.payload)
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            action: r.u8()?,
            tracking_id: r.var_i32()?,
            payload: r.nbt_compound()?,
        })
    }
}

/// Cartography table locked copy: source ID and server-assigned destination ID (131).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapCreateLockedCopy {
    pub original_map_id: i64,
    pub new_map_id: i64,
}

impl PacketBody for MapCreateLockedCopy {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.original_map_id);
        w.var_i64(self.new_map_id);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            original_map_id: r.var_i64()?,
            new_map_id: r.var_i64()?,
        })
    }
}

/// A structure feature currently occupied by the player (314); empty means none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentStructureFeature {
    pub feature: String,
}

impl PacketBody for CurrentStructureFeature {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.feature);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self { feature: r.string()? })
    }
}

/// Most map pixels one update can carry (128 * 128).
const MAX_MAP_PIXELS: usize = 16384;
const MAX_MAP_LIST: usize = 4096;

/// Decoration kinds of `MapDecoration.Type` that the server uses.
pub mod map_decoration {
    /// A player marker (white).
    pub const PLAYER: u8 = 0;
    /// An item frame holding the map.
    pub const FRAME: u8 = 1;
    /// A player beyond the map edge (white square).
    pub const PLAYER_OFF_MAP: u8 = 6;
    /// A player far beyond the map edge (small white square).
    pub const PLAYER_OFF_LIMITS: u8 = 13;
    /// A white cross (the generic target marker).
    pub const CROSS_WHITE: u8 = 4;
    pub const MANSION: u8 = 14;
    pub const MONUMENT: u8 = 15;
    /// `VILLAGE_DESERT`, then plains, savanna, snowy and taiga (17..=21).
    pub const VILLAGE_DESERT: u8 = 17;
    pub const JUNGLE_TEMPLE: u8 = 22;
    pub const WITCH_HUT: u8 = 23;
    pub const TRIAL_CHAMBERS: u8 = 24;
    pub const ABANDONED_CAMP: u8 = 25;
    pub const BURIED_ANCIENT_CITY: u8 = 26;
    pub const BURIED_MINESHAFT: u8 = 27;
    pub const DESERT_PYRAMID: u8 = 28;
    pub const WARM_OCEAN_RUINS: u8 = 29;
}

/// Spawns a painting (ID 22). `direction` is the facing: 0 south, 1 west, 2 north, 3 east.
#[derive(Debug, Clone, PartialEq)]
pub struct AddPainting {
    pub entity_unique_id: i64,
    pub entity_runtime_id: u64,
    pub position: Vec3,
    pub direction: i32,
    /// The motive title, for example `Kebab`.
    pub title: String,
}

impl PacketBody for AddPainting {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.entity_unique_id);
        w.var_u64(self.entity_runtime_id);
        w.vec3(self.position);
        w.var_i32(self.direction);
        w.string(&self.title);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_unique_id: r.var_i64()?,
            entity_runtime_id: r.var_u64()?,
            position: r.vec3()?,
            direction: r.var_i32()?,
            title: r.string()?,
        })
    }
}

/// One decoration of a map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapDecoration {
    pub kind: u8,
    pub rotation: u8,
    pub x: u8,
    pub y: u8,
    pub label: String,
    /// `0xAARRGGBB`.
    pub colour: u32,
}

/// An object the client keeps tracking on a map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapTrackedObject {
    /// 0 entity, 1 block.
    pub kind: i32,
    pub entity_unique_id: Option<i64>,
    pub block_position: Option<BlockPos>,
}

/// Map pixels and decorations (ID 67). Every part is optional on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClientBoundMapItemData {
    pub map_id: i64,
    pub dimension: u8,
    pub locked: bool,
    pub origin: BlockPos,
    pub maps_included_in: Option<Vec<i64>>,
    pub scale: Option<u8>,
    pub tracked_objects: Option<Vec<MapTrackedObject>>,
    pub decorations: Option<Vec<MapDecoration>>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub x_offset: Option<i32>,
    pub y_offset: Option<i32>,
    /// `0xAARRGGBB`, row by row.
    pub pixels: Option<Vec<u32>>,
}

impl PacketBody for ClientBoundMapItemData {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.map_id);
        w.u8(self.dimension);
        w.bool(self.locked);
        w.block_pos(self.origin);
        w.optional(&self.maps_included_in, |w, list| {
            w.array_with(list, |w, id| w.var_i64(*id));
        });
        w.optional(&self.scale, |w, v| w.u8(*v));
        w.optional(&self.tracked_objects, |w, list| {
            w.array_with(list, |w, o| {
                w.i32(o.kind);
                w.optional(&o.entity_unique_id, |w, id| w.var_i64(*id));
                w.optional(&o.block_position, |w, p| w.block_pos(*p));
            });
        });
        w.optional(&self.decorations, |w, list| {
            w.array_with(list, |w, d| {
                w.u8(d.kind);
                w.u8(d.rotation);
                w.u8(d.x);
                w.u8(d.y);
                w.string(&d.label);
                w.u32(d.colour);
            });
        });
        w.optional(&self.width, |w, v| w.var_i32(*v));
        w.optional(&self.height, |w, v| w.var_i32(*v));
        w.optional(&self.x_offset, |w, v| w.var_i32(*v));
        w.optional(&self.y_offset, |w, v| w.var_i32(*v));
        w.optional(&self.pixels, |w, list| {
            w.array_with(list, |w, p| w.u32(*p));
        });
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let map_id = r.var_i64()?;
        let dimension = r.u8()?;
        let locked = r.bool()?;
        let origin = r.block_pos()?;
        let maps_included_in =
            r.optional(|r| r.array_with_max(1, MAX_MAP_LIST, "map ids", |r| r.var_i64()))?;
        let scale = r.optional(|r| r.u8())?;
        let tracked_objects = r.optional(|r| {
            r.array_with_max(6, MAX_MAP_LIST, "tracked map objects", |r| {
                Ok(MapTrackedObject {
                    kind: r.i32()?,
                    entity_unique_id: r.optional(|r| r.var_i64())?,
                    block_position: r.optional(|r| r.block_pos())?,
                })
            })
        })?;
        let decorations = r.optional(|r| {
            r.array_with_max(9, MAX_MAP_LIST, "map decorations", |r| {
                Ok(MapDecoration {
                    kind: r.u8()?,
                    rotation: r.u8()?,
                    x: r.u8()?,
                    y: r.u8()?,
                    label: r.string()?,
                    colour: r.u32()?,
                })
            })
        })?;
        let width = r.optional(|r| r.var_i32())?;
        let height = r.optional(|r| r.var_i32())?;
        let x_offset = r.optional(|r| r.var_i32())?;
        let y_offset = r.optional(|r| r.var_i32())?;
        let pixels =
            r.optional(|r| r.array_with_max(4, MAX_MAP_PIXELS, "map pixels", |r| r.u32()))?;
        Ok(Self {
            map_id,
            dimension,
            locked,
            origin,
            maps_included_in,
            scale,
            tracked_objects,
            decorations,
            width,
            height,
            x_offset,
            y_offset,
            pixels,
        })
    }
}

/// A pixel the client reports it lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRequest {
    /// `R, G, B, A` bytes.
    pub colour: [u8; 4],
    pub index: u16,
}

/// The client asks for the data of a map in its inventory (ID 68).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapInfoRequest {
    pub map_id: i64,
    pub client_pixels: Vec<PixelRequest>,
}

impl PacketBody for MapInfoRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.map_id);
        w.u32(self.client_pixels.len() as u32);
        for p in &self.client_pixels {
            w.raw(&p.colour);
            w.u16(p.index);
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let map_id = r.var_i64()?;
        let n = r.count_u32(6)?;
        let mut client_pixels = Vec::with_capacity(n.min(MAX_MAP_PIXELS));
        for _ in 0..n {
            let c = r.take(4)?;
            client_pixels.push(PixelRequest {
                colour: [c[0], c[1], c[2], c[3]],
                index: r.u16()?,
            });
        }
        Ok(Self {
            map_id,
            client_pixels,
        })
    }
}

//! Item wire types: stacks, instances, the item registry and the creative inventory.

use super::PacketBody;
use crate::codec::{Reader, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;
use composter_nbt::{Compound, LeFormat, Limits, Tag};

/// Cap on item user-data blobs.
const MAX_ITEM_EXTRA: usize = 1 << 20;

/// Item "user data": NBT, can-place-on / can-break lists (and the blocking tick of a shield), as
/// it travels inside a length-prefixed blob after every stack.
///
/// Layout (gophertunnel `Writer.itemUserData`, Cloudburst `writeNetworkItemStackDescriptor`): an
/// item that is not air always carries a non-empty blob: `i16` marker (0, or -1 followed by a
/// `u8` version 1 and little-endian NBT), `u32` count + `u16`-length strings for can-place-on,
/// the same for can-break, and an `i64` blocking tick for shields only. Only air has an empty
/// blob. [`ItemExtra`] is the opaque carrier inside [`ItemStack`]/[`ItemInstance`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ItemExtraData {
    pub nbt: Option<Compound>,
    pub can_place_on: Vec<String>,
    pub can_break: Vec<String>,
    /// `Some` only for a shield (the tick it started blocking). The wire has no flag for it: the
    /// reader knows the shield by network id, this type by the trailing eight bytes.
    pub blocking_tick: Option<i64>,
}

/// The validated user-data blob of a non-air item. It can only be built from [`ItemExtraData`] or
/// from a blob that parses, so the typed API cannot produce an invalid one. The empty value means
/// "default" and is written as the default encoding (`00 00 00000000 00000000`) for non-air items.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemExtra(Vec<u8>);

impl ItemExtra {
    /// The default blob: no NBT, no can-place-on, no can-break.
    const DEFAULT_BLOB: [u8; 10] = [0; 10];

    /// The default encoding (what a plain item carries). Internally the empty value, so that the
    /// default blob and "unset" compare equal after a round trip.
    pub fn standard() -> Self {
        Self(Vec::new())
    }

    fn normalised(blob: Vec<u8>) -> Self {
        if blob == Self::DEFAULT_BLOB {
            Self(Vec::new())
        } else {
            Self(blob)
        }
    }

    /// A shield with the given blocking tick.
    pub fn shield(blocking_tick: i64) -> Self {
        let mut v = Self::DEFAULT_BLOB.to_vec();
        v.extend_from_slice(&blocking_tick.to_le_bytes());
        Self::normalised(v)
    }

    pub fn from_data(data: &ItemExtraData) -> Result<Self> {
        let blob = data.encode()?;
        if blob.len() > MAX_ITEM_EXTRA {
            return Err(ProtocolError::TooLarge {
                what: "item user data",
                len: blob.len(),
                max: MAX_ITEM_EXTRA,
            });
        }
        Ok(Self::normalised(blob))
    }

    /// Parse the structure back out.
    pub fn data(&self) -> Result<ItemExtraData> {
        ItemExtraData::decode(&self.0)
    }

    /// The bytes as written for a non-air item.
    pub fn as_bytes(&self) -> &[u8] {
        if self.0.is_empty() {
            &Self::DEFAULT_BLOB
        } else {
            &self.0
        }
    }

    /// Read the length-prefixed blob; it must parse. An empty blob is accepted (as in gophertunnel).
    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self> {
        let blob = r.byte_slice_max(MAX_ITEM_EXTRA)?;
        ItemExtraData::decode(blob)?;
        Ok(Self::normalised(blob.to_vec()))
    }

    pub(crate) fn write(&self, w: &mut Writer, present: bool) {
        if present {
            w.byte_slice(self.as_bytes());
        } else {
            w.byte_slice(&[]);
        }
    }
}

impl ItemExtraData {
    /// Serialise for the blob. An item without any extra data is encoded as an empty blob by the
    /// stack types themselves; this always writes the full structure.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        match &self.nbt {
            Some(c) if !c.is_empty() => {
                out.extend_from_slice(&(-1i16).to_le_bytes());
                out.push(1);
                composter_nbt::write_le(
                    "",
                    &Tag::Compound(c.clone()),
                    LeFormat::LittleEndian,
                    &mut out,
                )?;
            }
            _ => out.extend_from_slice(&0i16.to_le_bytes()),
        }
        for list in [&self.can_place_on, &self.can_break] {
            out.extend_from_slice(&(list.len() as u32).to_le_bytes());
            for s in list {
                let len = u16::try_from(s.len()).map_err(|_| ProtocolError::TooLarge {
                    what: "can-place/can-break string",
                    len: s.len(),
                    max: usize::from(u16::MAX),
                })?;
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(s.as_bytes());
            }
        }
        if let Some(tick) = self.blocking_tick {
            out.extend_from_slice(&tick.to_le_bytes());
        }
        Ok(out)
    }

    /// Parse a blob. An empty blob means "no extra data".
    pub fn decode(blob: &[u8]) -> Result<Self> {
        if blob.is_empty() {
            return Ok(Self::default());
        }
        let mut r = Reader::new(blob);
        let nbt = match r.i16()? {
            0 => None,
            -1 => {
                let version = r.u8()?;
                if version != 1 {
                    return Err(ProtocolError::InvalidValue {
                        what: "item NBT version",
                        value: i64::from(version),
                    });
                }
                let mut rest = r.rest();
                let (_, tag) =
                    composter_nbt::read_le(&mut rest, LeFormat::LittleEndian, Limits::default())?;
                r = Reader::new(rest);
                match tag {
                    Tag::Compound(c) => Some(c),
                    _ => None,
                }
            }
            n => {
                return Err(ProtocolError::InvalidValue {
                    what: "item NBT marker",
                    value: i64::from(n),
                });
            }
        };
        let mut lists = [Vec::new(), Vec::new()];
        for list in &mut lists {
            let n = r.count_u32(2)?;
            for _ in 0..n {
                let len = usize::from(r.u16()?);
                let bytes = r.take(len)?;
                list.push(
                    String::from_utf8(bytes.to_vec()).map_err(|_| ProtocolError::InvalidUtf8)?,
                );
            }
        }
        let [can_place_on, can_break] = lists;
        let blocking_tick = if r.remaining() >= 8 {
            Some(r.i64()?)
        } else {
            None
        };
        Ok(Self {
            nbt,
            can_place_on,
            can_break,
            blocking_tick,
        })
    }
}

/// `Item`: the variant used in creative content (no stack network id, ids are varints).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemStack {
    pub network_id: i32,
    pub count: u16,
    pub metadata: u32,
    /// Hashed block network id for block items, 0 otherwise.
    pub block_runtime_id: i32,
    /// Ignored (written empty) for air; see [`ItemExtra`].
    pub extra: ItemExtra,
}

impl ItemStack {
    pub(crate) fn encode(&self, w: &mut Writer) {
        w.var_i32(self.network_id);
        w.u16(self.count);
        w.var_u32(self.metadata);
        w.var_i32(self.block_runtime_id);
        self.extra.write(w, self.network_id != 0);
    }
    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            network_id: r.var_i32()?,
            count: r.u16()?,
            metadata: r.var_u32()?,
            block_runtime_id: r.var_i32()?,
            extra: ItemExtra::read(r)?,
        })
    }
}

/// `ItemInstance` (network item stack descriptor): the variant used in inventories, held items
/// and transactions. The network id is a fixed 16-bit value here. An empty slot is `network_id == 0`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemInstance {
    pub network_id: i16,
    pub count: u16,
    pub metadata: u32,
    /// Server-authoritative inventory stack id; `None` (0) when unused or the slot is empty.
    pub stack_network_id: Option<i32>,
    pub block_runtime_id: u32,
    /// Ignored (written empty) for air; see [`ItemExtra`].
    pub extra: ItemExtra,
}

impl ItemInstance {
    pub const AIR: ItemInstance = ItemInstance {
        network_id: 0,
        count: 0,
        metadata: 0,
        stack_network_id: None,
        block_runtime_id: 0,
        extra: ItemExtra(Vec::new()),
    };

    pub(crate) fn encode(&self, w: &mut Writer) {
        w.i16(self.network_id);
        w.u16(self.count);
        w.var_u32(self.metadata);
        w.optional(&self.stack_network_id, |w, id| w.var_i32(*id));
        w.var_u32(self.block_runtime_id);
        self.extra.write(w, self.network_id != 0);
    }
    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            network_id: r.i16()?,
            count: r.u16()?,
            metadata: r.var_u32()?,
            stack_network_id: r.optional(|r| r.var_i32())?,
            block_runtime_id: r.var_u32()?,
            extra: ItemExtra::read(r)?,
        })
    }
}

/// One entry of the `ItemRegistry`: name to runtime id.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemEntry {
    pub name: String,
    pub runtime_id: i16,
    pub component_based: bool,
    pub version: i32,
    pub data: Compound,
}

/// Item name to network id table; sent after `StartGame` (called `ItemComponent` in older versions).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ItemRegistry {
    pub items: Vec<ItemEntry>,
}

impl PacketBody for ItemRegistry {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.count(self.items.len());
        for i in &self.items {
            w.string(&i.name);
            w.i16(i.runtime_id);
            w.bool(i.component_based);
            w.var_i32(i.version);
            w.nbt_compound(&i.data)?;
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            items: r.array_with(6, |r| {
                Ok(ItemEntry {
                    name: r.string()?,
                    runtime_id: r.i16()?,
                    component_based: r.bool()?,
                    version: r.var_i32()?,
                    data: r.nbt_compound()?,
                })
            })?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CreativeGroup {
    /// 0 all, 1 construction, 2 nature, 3 equipment, 4 items, 5 command-only, 6 undefined.
    pub category: u8,
    pub name: String,
    pub icon: ItemStack,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CreativeItem {
    pub creative_item_network_id: u32,
    pub item: ItemStack,
    pub group_index: u32,
}

/// The creative inventory. Sent after `StartGame` (an empty one during the handshake, the real
/// one before the player spawns).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CreativeContent {
    pub groups: Vec<CreativeGroup>,
    pub items: Vec<CreativeItem>,
}

impl PacketBody for CreativeContent {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.groups, |w, g| {
            w.u8(g.category);
            w.string(&g.name);
            g.icon.encode(w);
        });
        w.array_with(&self.items, |w, i| {
            w.var_u32(i.creative_item_network_id);
            i.item.encode(w);
            w.var_u32(i.group_index);
        });
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            groups: r.array_with(6, |r| {
                Ok(CreativeGroup {
                    category: r.u8()?,
                    name: r.string()?,
                    icon: ItemStack::decode(r)?,
                })
            })?,
            items: r.array_with(6, |r| {
                Ok(CreativeItem {
                    creative_item_network_id: r.var_u32()?,
                    item: ItemStack::decode(r)?,
                    group_index: r.var_u32()?,
                })
            })?,
        })
    }
}

//! Camera assist registries, common to 2225 and 2259. Follow the ordinal
//! indices and *referenced types* in CameraAimAssistPresetsPacketPayload:
//! the two English property labels are swapped. Cloudburst v924 and
//! gophertunnel camera.go confirm categories precede presets on the wire.

use super::PacketBody;
use crate::codec::{Reader, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AssistOperation {
    Set = 0,
    AddToExisting = 1,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssistCategory {
    pub name: String,
    pub entities: Vec<(String, i32)>,
    pub blocks: Vec<(String, i32)>,
    pub block_tags: Vec<(String, i32)>,
    pub families: Vec<(String, i32)>,
    pub entity_default: Option<i32>,
    pub block_default: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssistPreset {
    pub identifier: String,
    pub exclude_blocks: Vec<String>,
    pub exclude_entities: Vec<String>,
    pub exclude_block_tags: Vec<String>,
    pub exclude_families: Vec<String>,
    pub liquid_items: Vec<String>,
    pub items: Vec<(String, String)>,
    pub default_category: Option<String>,
    pub hand_category: Option<String>,
}

/// Clientbound #320. Names in a preset reference the category list by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraAimAssistPresets {
    pub categories: Vec<AssistCategory>,
    pub presets: Vec<AssistPreset>,
    pub operation: AssistOperation,
}

fn name(r: &mut Reader<'_>) -> Result<String> {
    r.string_max(256)
}

fn names(r: &mut Reader<'_>) -> Result<Vec<String>> {
    r.array_with_max(1, 1024, "assist exclusions", name)
}

fn priority(r: &mut Reader<'_>) -> Result<i32> {
    let v = r.i32()?;
    if !(0..=100).contains(&v) {
        return Err(ProtocolError::InvalidValue {
            what: "assist priority",
            value: v.into(),
        });
    }
    Ok(v)
}

fn priorities(r: &mut Reader<'_>) -> Result<Vec<(String, i32)>> {
    r.array_with_max(5, 1024, "category priorities", |r| {
        Ok((name(r)?, priority(r)?))
    })
}

impl PacketBody for CameraAimAssistPresets {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.categories, |w, c| {
            w.string(&c.name);
            for entries in [&c.entities, &c.blocks, &c.block_tags, &c.families] {
                w.array_with(entries, |w, (id, value)| {
                    w.string(id);
                    w.i32(*value);
                });
            }
            w.optional(&c.entity_default, |w, v| w.i32(*v));
            w.optional(&c.block_default, |w, v| w.i32(*v));
        });
        w.array_with(&self.presets, |w, p| {
            w.string(&p.identifier);
            for entries in [
                &p.exclude_blocks,
                &p.exclude_entities,
                &p.exclude_block_tags,
                &p.exclude_families,
                &p.liquid_items,
            ] {
                w.array_with(entries, |w, id| w.string(id));
            }
            w.array_with(&p.items, |w, (item, category)| {
                w.string(item);
                w.string(category);
            });
            w.optional(&p.default_category, |w, s| w.string(s));
            w.optional(&p.hand_category, |w, s| w.string(s));
        });
        w.u8(self.operation as u8);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            categories: r.array_with_max(7, 128, "assist categories", |r| {
                Ok(AssistCategory {
                    name: name(r)?,
                    entities: priorities(r)?,
                    blocks: priorities(r)?,
                    block_tags: priorities(r)?,
                    families: priorities(r)?,
                    entity_default: r.optional(priority)?,
                    block_default: r.optional(priority)?,
                })
            })?,
            presets: r.array_with_max(9, 128, "assist presets", |r| {
                Ok(AssistPreset {
                    identifier: name(r)?,
                    exclude_blocks: names(r)?,
                    exclude_entities: names(r)?,
                    exclude_block_tags: names(r)?,
                    exclude_families: names(r)?,
                    liquid_items: names(r)?,
                    items: r
                        .array_with_max(2, 1024, "assist items", |r| Ok((name(r)?, name(r)?)))?,
                    default_category: r.optional(name)?,
                    hand_category: r.optional(name)?,
                })
            })?,
            operation: match r.u8()? {
                0 => AssistOperation::Set,
                1 => AssistOperation::AddToExisting,
                v => {
                    return Err(ProtocolError::InvalidValue {
                        what: "assist registry operation",
                        value: v.into(),
                    });
                }
            },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssistActorPriority {
    pub preset: i32,
    pub category: i32,
    pub actor: i32,
    pub priority: i32,
}

/// Clientbound #339. Four fixed little-endian ints, not ActorRuntimeIDs or VarInts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraAimAssistActorPriority {
    pub entries: Vec<AssistActorPriority>,
}

impl PacketBody for CameraAimAssistActorPriority {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.entries, |w, entry| {
            w.i32(entry.preset);
            w.i32(entry.category);
            w.i32(entry.actor);
            w.i32(entry.priority);
        });
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let entries = r.array_with_max(16, 4096, "assist actors", |r| {
            Ok(AssistActorPriority {
                preset: r.i32()?,
                category: r.i32()?,
                actor: r.i32()?,
                priority: r.i32()?,
            })
        })?;
        Ok(Self { entries })
    }
}

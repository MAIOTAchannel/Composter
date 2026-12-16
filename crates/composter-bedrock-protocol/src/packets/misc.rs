//! Packets of the second connection group: command output, armor damage, property sync, delta
//! movement, scoreboard identities, the server settings form and the world clocks.
//!
//! The wire layout is the one of the CloudburstMC codecs for 2225 and 2259 (`Bedrock_v2225`,
//! `Bedrock_v2259`), checked against Mojang's `*Packet.json` of each version.

use super::{CommandOrigin, PacketBody};
use crate::codec::{Reader, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;
use composter_nbt::Compound;

// ---------------------------------------------------------------------------------------------
// CommandOutput (79)
// ---------------------------------------------------------------------------------------------

/// `CommandOutput` output types, sent by name.
pub const COMMAND_OUTPUT_TYPES: [&str; 5] = ["none", "lastoutput", "silent", "alloutput", "dataset"];

/// One line of command output: a message (or translation key) with its parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandOutputMessage {
    /// True for a message that is shown as a success, false for a failure (red).
    pub internal: bool,
    pub message_id: String,
    pub parameters: Vec<String>,
    /// 2259: a rawtext JSON the client resolves instead of `message_id` and `parameters`.
    pub raw_message: Option<String>,
}

/// Feedback of a command to the origin that ran it (ID 79).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub origin: CommandOrigin,
    /// An index into [`COMMAND_OUTPUT_TYPES`].
    pub output_type: u8,
    pub success_count: u32,
    pub messages: Vec<CommandOutputMessage>,
    pub data_set: Option<String>,
}

impl PacketBody for CommandOutput {
    fn encode(&self, w: &mut Writer, version: ProtocolVersion) -> Result<()> {
        w.string(&self.origin.origin);
        w.uuid(&self.origin.uuid);
        w.string(&self.origin.request_id);
        w.i64(self.origin.player_unique_id);
        let name = COMMAND_OUTPUT_TYPES
            .get(usize::from(self.output_type))
            .ok_or(ProtocolError::InvalidValue {
                what: "command output type",
                value: i64::from(self.output_type),
            })?;
        w.string(name);
        w.u32(self.success_count);
        let raw = version.at_least(ProtocolVersion::V2259);
        w.array_with(&self.messages, |w, m| {
            w.string(&m.message_id);
            w.bool(m.internal);
            w.array_with(&m.parameters, |w, p| w.string(p));
            if raw {
                w.optional(&m.raw_message, |w, s| w.string(s));
            }
        });
        w.optional(&self.data_set, |w, s| w.string(s));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, version: ProtocolVersion) -> Result<Self> {
        let origin = CommandOrigin {
            origin: r.string_max(64)?,
            uuid: r.uuid()?,
            request_id: r.string_max(256)?,
            player_unique_id: r.i64()?,
        };
        let name = r.string_max(32)?;
        let output_type = COMMAND_OUTPUT_TYPES
            .iter()
            .position(|n| *n == name)
            .ok_or(ProtocolError::InvalidValue {
                what: "command output type",
                value: -1,
            })? as u8;
        let success_count = r.u32()?;
        let raw = version.at_least(ProtocolVersion::V2259);
        let messages = r.array_with(2, |r| {
            Ok(CommandOutputMessage {
                message_id: r.string()?,
                internal: r.bool()?,
                parameters: r.array_with(1, |r| r.string())?,
                raw_message: if raw { r.optional(|r| r.string())? } else { None },
            })
        })?;
        let data_set = r.optional(|r| r.string())?;
        Ok(Self {
            origin,
            output_type,
            success_count,
            messages,
            data_set,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// PlayerArmorDamage (149)
// ---------------------------------------------------------------------------------------------

/// `PlayerArmorDamage` armor slots.
pub mod armor_slot {
    pub const HEAD: i32 = 0;
    pub const TORSO: i32 = 1;
    pub const LEGS: i32 = 2;
    pub const FEET: i32 = 3;
    pub const BODY: i32 = 4;
}

/// The durability an armor slot lost (ID 149).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlayerArmorDamage {
    /// `(armor slot, damage)` pairs.
    pub damage: Vec<(i32, i16)>,
}

impl PacketBody for PlayerArmorDamage {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.damage, |w, (slot, damage)| {
            w.var_i32(*slot);
            w.i16(*damage);
        });
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            damage: r.array_with_max(3, 5, "armor slots", |r| Ok((r.var_i32()?, r.i16()?)))?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// SyncActorProperty (165)
// ---------------------------------------------------------------------------------------------

/// The synchronised custom properties of an actor type, as one compound (ID 165).
#[derive(Debug, Clone, PartialEq)]
pub struct SyncActorProperty {
    pub properties: Compound,
}

impl PacketBody for SyncActorProperty {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.nbt_compound(&self.properties)
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            properties: r.nbt_compound()?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// UpdateBlockSynced (110)
// ---------------------------------------------------------------------------------------------

/// `UpdateBlockSynced` transition types.
pub mod block_transition {
    pub const NONE: u64 = 0;
    pub const BLOCK_TO_ENTITY: u64 = 1;
    pub const ENTITY_TO_BLOCK: u64 = 2;
}

/// A block change tied to the entity it turns into or from (a falling block landing) (ID 110).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateBlockSynced {
    pub position: crate::codec::BlockPos,
    pub runtime_id: u32,
    pub flags: u32,
    pub layer: u32,
    pub entity_unique_id: u64,
    pub transition: u64,
}

impl PacketBody for UpdateBlockSynced {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.block_pos(self.position);
        w.var_u32(self.runtime_id);
        w.var_u32(self.flags);
        w.var_u32(self.layer);
        w.var_u64(self.entity_unique_id);
        w.var_u64(self.transition);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.block_pos()?,
            runtime_id: r.var_u32()?,
            flags: r.var_u32()?,
            layer: r.var_u32()?,
            entity_unique_id: r.var_u64()?,
            transition: r.var_u64()?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// MoveActorDelta (111)
// ---------------------------------------------------------------------------------------------

/// Movement of an entity: every present component is the new absolute value (ID 111).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MoveActorDelta {
    pub entity_runtime_id: u64,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub z: Option<f32>,
    pub pitch: Option<f32>,
    pub yaw: Option<f32>,
    pub head_yaw: Option<f32>,
    pub on_ground: bool,
    pub force_move: bool,
    pub force_move_local_entity: bool,
    pub force_completion: bool,
    pub tick: u64,
}

impl PacketBody for MoveActorDelta {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        for v in [self.x, self.y, self.z] {
            w.optional(&v, |w, v| w.f32(*v));
        }
        for v in [self.pitch, self.yaw, self.head_yaw] {
            w.optional(&v, |w, v| w.byte_angle(*v));
        }
        w.bool(self.on_ground);
        w.bool(self.force_move);
        w.bool(self.force_move_local_entity);
        w.bool(self.force_completion);
        w.var_u64(self.tick);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            x: r.optional(|r| r.f32())?,
            y: r.optional(|r| r.f32())?,
            z: r.optional(|r| r.f32())?,
            pitch: r.optional(|r| r.byte_angle())?,
            yaw: r.optional(|r| r.byte_angle())?,
            head_yaw: r.optional(|r| r.byte_angle())?,
            on_ground: r.bool()?,
            force_move: r.bool()?,
            force_move_local_entity: r.bool()?,
            force_completion: r.bool()?,
            tick: r.var_u64()?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// SetScoreboardIdentity (112)
// ---------------------------------------------------------------------------------------------

/// `SetScoreboardIdentity` actions.
pub mod scoreboard_identity_action {
    pub const REGISTER: u8 = 0;
    pub const CLEAR: u8 = 1;
}

/// Binds scoreboard entries to the players or entities they stand for (ID 112).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SetScoreboardIdentity {
    pub action: u8,
    /// `(scoreboard id, unique id)`; the unique id is only sent when registering.
    pub entries: Vec<(i64, i64)>,
}

impl PacketBody for SetScoreboardIdentity {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.action);
        let register = self.action == scoreboard_identity_action::REGISTER;
        w.array_with(&self.entries, |w, (id, unique)| {
            w.var_i64(*id);
            w.optional(&register.then_some(*unique), |w, u| w.var_i64(*u));
        });
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let action = r.u8()?;
        if action > scoreboard_identity_action::CLEAR {
            return Err(ProtocolError::InvalidValue {
                what: "scoreboard identity action",
                value: i64::from(action),
            });
        }
        Ok(Self {
            action,
            entries: r.array_with_max(2, 4096, "scoreboard identities", |r| {
                Ok((r.var_i64()?, r.optional(|r| r.var_i64())?.unwrap_or(0)))
            })?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// ServerSettingsResponse (103)
// ---------------------------------------------------------------------------------------------

/// The form the client shows in the server's settings tab (ID 103).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSettingsResponse {
    pub form_id: u32,
    pub form_data: String,
}

impl PacketBody for ServerSettingsResponse {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u32(self.form_id);
        w.string(&self.form_data);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            form_id: r.var_u32()?,
            form_data: r.string()?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// SyncWorldClocks (344)
// ---------------------------------------------------------------------------------------------

/// A named moment of a clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeMarker {
    pub id: u64,
    pub name: String,
    pub time: i32,
    pub period: Option<i32>,
}

impl TimeMarker {
    fn encode(&self, w: &mut Writer) {
        w.var_u64(self.id);
        w.string(&self.name);
        w.var_i32(self.time);
        w.optional(&self.period, |w, p| w.i32(*p));
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            id: r.var_u64()?,
            name: r.string()?,
            time: r.var_i32()?,
            period: r.optional(|r| r.i32())?,
        })
    }
}

/// One world clock of the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldClock {
    pub id: u64,
    pub name: String,
    pub time: i32,
    pub paused: bool,
    pub markers: Vec<TimeMarker>,
}

/// `SyncWorldClocks` payloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldClocksPayload {
    /// `(clock id, time, paused)` of clocks that exist.
    SyncState(Vec<(u64, i32, bool)>),
    InitializeRegistry(Vec<WorldClock>),
    AddTimeMarker {
        clock: u64,
        markers: Vec<TimeMarker>,
    },
    RemoveTimeMarker {
        clock: u64,
        markers: Vec<u64>,
    },
}

/// The clocks of the world and their time (ID 344).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncWorldClocks {
    pub payload: WorldClocksPayload,
}

impl PacketBody for SyncWorldClocks {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        match &self.payload {
            WorldClocksPayload::SyncState(states) => {
                w.var_u32(0);
                w.array_with(states, |w, (id, time, paused)| {
                    w.var_u64(*id);
                    w.var_i32(*time);
                    w.bool(*paused);
                });
            }
            WorldClocksPayload::InitializeRegistry(clocks) => {
                w.var_u32(1);
                w.array_with(clocks, |w, c| {
                    w.var_u64(c.id);
                    w.string(&c.name);
                    w.var_i32(c.time);
                    w.bool(c.paused);
                    w.array_with(&c.markers, |w, m| m.encode(w));
                });
            }
            WorldClocksPayload::AddTimeMarker { clock, markers } => {
                w.var_u32(2);
                w.var_u64(*clock);
                w.array_with(markers, |w, m| m.encode(w));
            }
            WorldClocksPayload::RemoveTimeMarker { clock, markers } => {
                w.var_u32(3);
                w.var_u64(*clock);
                w.array_with(markers, |w, m| w.var_u64(*m));
            }
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let payload = match r.var_u32()? {
            0 => WorldClocksPayload::SyncState(r.array_with_max(3, 64, "clock states", |r| {
                Ok((r.var_u64()?, r.var_i32()?, r.bool()?))
            })?),
            1 => WorldClocksPayload::InitializeRegistry(r.array_with_max(
                4,
                64,
                "world clocks",
                |r| {
                    Ok(WorldClock {
                        id: r.var_u64()?,
                        name: r.string()?,
                        time: r.var_i32()?,
                        paused: r.bool()?,
                        markers: r.array_with_max(4, 256, "time markers", TimeMarker::decode)?,
                    })
                },
            )?),
            2 => WorldClocksPayload::AddTimeMarker {
                clock: r.var_u64()?,
                markers: r.array_with_max(4, 256, "time markers", TimeMarker::decode)?,
            },
            3 => WorldClocksPayload::RemoveTimeMarker {
                clock: r.var_u64()?,
                markers: r.array_with_max(1, 256, "time markers", |r| r.var_u64())?,
            },
            other => {
                return Err(ProtocolError::InvalidValue {
                    what: "clock payload type",
                    value: i64::from(other),
                })
            }
        };
        Ok(Self { payload })
    }
}


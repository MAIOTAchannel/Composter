//! Small clientbound feedback packets: the credits, camera shake, fog stack, on-screen texture
//! animation, entity animations, the legacy health and armor messages and a few state hints.
//!
//! Field order is the `x-ordinal-index` of Mojang's `*Packet*.json` (identical in 1.26.60 and
//! 1.26.70). `Compression` integers are zig-zag (signed) or plain (unsigned) varints; everything
//! else is little endian.

use super::PacketBody;
use crate::codec::{Reader, Vec3, Writer};
use crate::error::Result;
use crate::version::ProtocolVersion;

/// `ShowCredits` credits state.
pub mod credits_state {
    pub const START: i32 = 0;
    pub const END: i32 = 1;
}

/// `ShowCredits` (ID 75). Clientbound: roll the credits. The client answers with the same packet
/// and [`credits_state::END`] when they finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowCredits {
    pub runtime_id: u64,
    pub state: i32,
}

impl PacketBody for ShowCredits {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.runtime_id);
        w.var_i32(self.state);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            runtime_id: r.var_u64()?,
            state: r.var_i32()?,
        })
    }
}

/// ID 196. The 2225 and 2259 payload schemas both omit the pre-v944 position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateClientInputLocks {
    pub locks: u32,
}

impl PacketBody for UpdateClientInputLocks {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u32(self.locks);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self { locks: r.var_u32()? })
    }
}

/// ID 157. A velocity-only correction when a normal spatial update was suppressed.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionPredictionHints {
    pub entity_runtime_id: u64,
    pub velocity: Vec3,
    pub on_ground: bool,
}

impl PacketBody for MotionPredictionHints {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        w.vec3(self.velocity);
        w.bool(self.on_ground);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            velocity: r.vec3()?,
            on_ground: r.bool()?,
        })
    }
}

/// `CameraShakePacket` shake type and action.
pub mod camera_shake {
    pub const POSITIONAL: u8 = 0;
    pub const ROTATIONAL: u8 = 1;
    pub const ADD: u8 = 0;
    pub const STOP: u8 = 1;
}

/// `CameraShake` (ID 159).
#[derive(Debug, Clone, PartialEq)]
pub struct CameraShake {
    pub intensity: f32,
    pub seconds: f32,
    pub shake_type: u8,
    pub action: u8,
}

impl PacketBody for CameraShake {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.f32(self.intensity);
        w.f32(self.seconds);
        w.u8(self.shake_type);
        w.u8(self.action);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            intensity: r.f32()?,
            seconds: r.f32()?,
            shake_type: r.u8()?,
            action: r.u8()?,
        })
    }
}

/// `PlayerFogSetting` (ID 160): the fog stack, as `namespace:fog_id` strings (at most 16).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlayerFog {
    pub stack: Vec<String>,
}

impl PacketBody for PlayerFog {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.stack, |w, s| w.string(s));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            stack: r.array_with_max(1, 16, "fog stack", |r| r.string())?,
        })
    }
}

/// `OnScreenTextureAnimation` (ID 130): the full-screen effect `effect_id` (an unsigned int).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnScreenTextureAnimation {
    pub effect_id: u32,
}

impl PacketBody for OnScreenTextureAnimation {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u32(self.effect_id);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            effect_id: r.u32()?,
        })
    }
}

/// `TriggerAnimation` (ID 158, `AnimateEntityPacket`): play a client animation on entities.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AnimateEntity {
    pub animation: String,
    pub next_state: String,
    pub stop_expression: String,
    pub stop_expression_version: i32,
    pub controller: String,
    pub blend_out_time: f32,
    pub runtime_ids: Vec<u64>,
}

impl PacketBody for AnimateEntity {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.animation);
        w.string(&self.next_state);
        w.string(&self.stop_expression);
        w.i32(self.stop_expression_version);
        w.string(&self.controller);
        w.f32(self.blend_out_time);
        w.array_with(&self.runtime_ids, |w, id| w.var_u64(*id));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            animation: r.string()?,
            next_state: r.string()?,
            stop_expression: r.string()?,
            stop_expression_version: r.i32()?,
            controller: r.string()?,
            blend_out_time: r.f32()?,
            runtime_ids: r.array_with(1, |r| r.var_u64())?,
        })
    }
}

/// `SetLastHurtBy` (ID 96): the `ActorType` that last hurt the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetLastHurtBy {
    pub actor_type: i32,
}

impl PacketBody for SetLastHurtBy {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.actor_type);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            actor_type: r.var_i32()?,
        })
    }
}

/// `HurtArmor` (ID 38): the damage the armor slots in the `slots` bit mask took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HurtArmor {
    pub cause: i32,
    pub damage: i32,
    pub slots: u64,
}

impl PacketBody for HurtArmor {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.cause);
        w.var_i32(self.damage);
        w.var_u64(self.slots);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            cause: r.var_i32()?,
            damage: r.var_i32()?,
            slots: r.var_u64()?,
        })
    }
}

/// `SetHealth` (ID 42): the player's health in half hearts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetHealth {
    pub health: i32,
}

impl PacketBody for SetHealth {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.health);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            health: r.var_i32()?,
        })
    }
}

/// `SpawnExperienceOrb` (ID 66).
#[derive(Debug, Clone, PartialEq)]
pub struct SpawnExperienceOrb {
    pub position: Vec3,
    pub xp_value: i32,
}

impl PacketBody for SpawnExperienceOrb {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.vec3(self.position);
        w.var_i32(self.xp_value);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.vec3()?,
            xp_value: r.var_i32()?,
        })
    }
}

/// `MovementEffect` effect ids.
pub mod movement_effect {
    pub const GLIDE_BOOST: i32 = 0;
    pub const DOLPHIN_BOOST: i32 = 1;
    pub const GEYSER_BOOST: i32 = 2;
}

/// `MovementEffect` (ID 318): a boost the server-authoritative movement of `runtime_id` applies
/// for `duration` ticks, as of input tick `tick`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovementEffect {
    pub runtime_id: u64,
    pub effect: i32,
    pub duration: i32,
    pub tick: u64,
}

impl PacketBody for MovementEffect {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.runtime_id);
        w.var_i32(self.effect);
        w.var_i32(self.duration);
        w.var_u64(self.tick);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            runtime_id: r.var_u64()?,
            effect: r.var_i32()?,
            duration: r.var_i32()?,
            tick: r.var_u64()?,
        })
    }
}

/// `SetHud` element ids (`HudElement`).
pub mod hud_element {
    pub const PAPER_DOLL: i32 = 0;
    pub const ARMOR: i32 = 1;
    pub const TOOL_TIPS: i32 = 2;
    pub const TOUCH_CONTROLS: i32 = 3;
    pub const CROSSHAIR: i32 = 4;
    pub const HOT_BAR: i32 = 5;
    pub const HEALTH: i32 = 6;
    pub const PROGRESS_BAR: i32 = 7;
    pub const HUNGER: i32 = 8;
    pub const AIR_BUBBLES: i32 = 9;
    pub const HORSE_HEALTH: i32 = 10;
    pub const STATUS_EFFECTS: i32 = 11;
    pub const ITEM_TEXT: i32 = 12;
}

/// `SetHud` (ID 308): hide (`visible` false, wire 0) or reset (wire 1) HUD elements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetHud {
    pub elements: Vec<i32>,
    pub visible: bool,
}

impl PacketBody for SetHud {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.elements, |w, e| w.var_i32(*e));
        w.var_i32(if self.visible { 1 } else { 0 });
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            elements: r.array_with(1, |r| r.var_i32())?,
            visible: r.var_i32()? == 1,
        })
    }
}

/// `PlayerLocation` (ID 326): where the locator bar shows a player (or hides it).
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerLocation {
    pub target_unique_id: i64,
    /// `Some` places the marker (`PLAYER_LOCATION_COORDINATES`, 0), `None` hides it (1).
    pub position: Option<Vec3>,
}

impl PacketBody for PlayerLocation {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.target_unique_id);
        match self.position {
            Some(p) => {
                w.i32(0);
                w.vec3(p);
            }
            None => w.i32(1),
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let target_unique_id = r.var_i64()?;
        let position = match r.i32()? {
            0 => Some(r.vec3()?),
            _ => None,
        };
        Ok(Self {
            target_unique_id,
            position,
        })
    }
}

/// `UpdateSoftEnum` update types.
pub mod soft_enum_update {
    pub const ADD: u8 = 0;
    pub const REMOVE: u8 = 1;
    pub const REPLACE: u8 = 2;
}

/// `UpdateSoftEnum` (ID 114): change the values of a command argument's soft enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSoftEnum {
    pub name: String,
    pub values: Vec<String>,
    pub update: u8,
}

impl PacketBody for UpdateSoftEnum {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.name);
        w.array_with(&self.values, |w, s| w.string(s));
        w.u8(self.update);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            name: r.string()?,
            values: r.array_with(1, |r| r.string())?,
            update: r.u8()?,
        })
    }
}

/// `SimpleEvent` subtype values.
pub mod simple_event {
    pub const ENABLE_COMMANDS: u16 = 1;
    pub const DISABLE_COMMANDS: u16 = 2;
    pub const UNLOCK_WORLD_TEMPLATE_SETTINGS: u16 = 3;
}

/// `SimpleEvent` (ID 64): a bare event type (1 enable commands, 2 disable commands, 3 unlock
/// world template settings).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleEvent {
    pub event: u16,
}

impl PacketBody for SimpleEvent {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u16(self.event);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            event: r.u16()?,
        })
    }
}

//! Camera presets (198), instructions (300) and assist settings (316, 321).
//!
//! The field order is that of Mojang's `CameraPresets.json` and `CameraInstruction*.json`
//! (identical in 1.26.60 and 1.26.70). A preset optional has a presence bool, then the value.
//! #321 instead uses a plain allowance bool (gophertunnel ClientCameraAimAssist.Marshal).

use super::PacketBody;
use crate::codec::{Reader, Vec3, Writer};
use crate::error::Result;
use crate::version::ProtocolVersion;

/// Client-side camera targeting UI, not a change to server interaction rules.
/// Field order and underlying enum values match CameraAimAssistPacketPayload
/// in Mojang v1.26.60 and v1.26.70. Clear also carries the fixed-width fields.
#[derive(Debug, Clone, PartialEq)]
pub struct CameraAimAssist {
    pub preset: String,
    pub view_angle: crate::codec::Vec2,
    pub distance: f32,
    pub mode: AimAssistMode,
    pub action: AimAssistAction,
    pub debug_render: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AimAssistAction {
    Set = 0,
    Clear = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AimAssistMode {
    Angle = 0,
    Distance = 1,
}

impl PacketBody for CameraAimAssist {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.preset);
        w.vec2(self.view_angle);
        w.f32(self.distance);
        w.u8(self.mode as u8);
        w.u8(self.action as u8);
        w.bool(self.debug_render);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        use crate::error::ProtocolError::InvalidValue;
        Ok(Self {
            preset: r.string_max(256)?,
            view_angle: r.vec2()?,
            distance: r.f32()?,
            mode: match r.u8()? {
                0 => AimAssistMode::Angle,
                1 => AimAssistMode::Distance,
                v => return Err(InvalidValue { what: "camera targeting mode", value: v.into() }),
            },
            action: match r.u8()? {
                0 => AimAssistAction::Set,
                1 => AimAssistAction::Clear,
                v => return Err(InvalidValue { what: "camera targeting action", value: v.into() }),
            },
            debug_render: r.bool()?,
        })
    }
}

/// The client may only name a camera; the server owns its settings. This is a
/// camera preset ID, not a reference to the separate #320 category registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientCameraAimAssist {
    pub camera_preset_id: String,
    pub action: ClientAimAssistAction,
    pub allow_aim_assist: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ClientAimAssistAction {
    SetFromCameraPreset = 0,
    Clear = 1,
}

impl PacketBody for ClientCameraAimAssist {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.camera_preset_id);
        w.u8(self.action as u8);
        w.bool(self.allow_aim_assist);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        use crate::error::ProtocolError::InvalidValue;
        Ok(Self {
            camera_preset_id: r.string_max(256)?,
            action: match r.u8()? {
                0 => ClientAimAssistAction::SetFromCameraPreset,
                1 => ClientAimAssistAction::Clear,
                v => return Err(InvalidValue { what: "client camera action", value: v.into() }),
            },
            allow_aim_assist: match r.u8()? {
                0 => false,
                1 => true,
                v => return Err(InvalidValue { what: "allow camera assist", value: v.into() }),
            },
        })
    }
}

/// Explicit values of CameraPresets.Aim Assist, optionally linked to a registry.
/// Each field has its own presence flag (2225 and 2259).
#[derive(Debug, Clone, PartialEq)]
pub struct CameraPresetAssist {
    /// Optional registry identifier defined by #320, not the camera name.
    pub preset_id: Option<String>,
    pub mode: AimAssistMode,
    pub view_angle: crate::codec::Vec2,
    pub distance: f32,
}

impl CameraPresetAssist {
    fn write(&self, w: &mut Writer) {
        w.optional(&self.preset_id, |w, id| w.string(id));
        w.bool(true);
        w.u8(self.mode as u8);
        w.bool(true);
        w.vec2(self.view_angle);
        w.bool(true);
        w.f32(self.distance);
    }

    fn read(r: &mut Reader<'_>) -> Result<Self> {
        use crate::error::ProtocolError::InvalidValue;
        let unsupported = || InvalidValue { what: "unsupported camera assist preset", value: 1 };
        let preset_id = r.optional(|r| r.string_max(256))?;
        if !r.bool()? {
            return Err(unsupported());
        }
        let mode = match r.u8()? {
            0 => AimAssistMode::Angle,
            1 => AimAssistMode::Distance,
            v => return Err(InvalidValue { what: "camera preset mode", value: v.into() }),
        };
        if !r.bool()? {
            return Err(unsupported());
        }
        let view_angle = r.vec2()?;
        if !r.bool()? {
            return Err(unsupported());
        }
        Ok(Self { preset_id, mode, view_angle, distance: r.f32()? })
    }
}

/// One server-defined camera.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CameraPreset {
    pub name: String,
    /// The built-in preset this one extends (`minecraft:free`, `minecraft:first_person` ...).
    pub parent: String,
    pub aim_assist: Option<CameraPresetAssist>,
}

/// The presets the client may select by index in a [`CameraInstruction`] (ID 198).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CameraPresets {
    pub presets: Vec<CameraPreset>,
}

/// Optionals of a preset between the parent and `Aim Assist`: pos x/y/z,
/// rot x/y, rotation speed, snap to target, horizontal and vertical limits, continue targeting,
/// block listening radius, view and entity offset, radius, yaw limits, listener, player effects.
const PRESET_ABSENT_BEFORE_ASSIST: usize = 18;

impl PacketBody for CameraPresets {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.presets, |w, preset| {
            w.string(&preset.name);
            w.string(&preset.parent);
            for _ in 0..PRESET_ABSENT_BEFORE_ASSIST {
                w.bool(false);
            }
            w.bool(preset.aim_assist.is_some());
            if let Some(settings) = &preset.aim_assist {
                settings.write(w);
            }
            w.bool(false); // control scheme
            // Apply Inherited Starting Rotation, then the optional Starting Rotation.
            w.bool(false);
            w.bool(false);
        });
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let presets = r.array_with(2, |r| {
            let mut preset = CameraPreset {
                name: r.string_max(256)?,
                parent: r.string_max(256)?,
                aim_assist: None,
            };
            for _ in 0..PRESET_ABSENT_BEFORE_ASSIST {
                if r.bool()? {
                    return Err(crate::error::ProtocolError::InvalidValue {
                        what: "camera preset option",
                        value: 1,
                    });
                }
            }
            if r.bool()? {
                preset.aim_assist = Some(CameraPresetAssist::read(r)?);
            }
            if r.bool()? {
                return Err(crate::error::ProtocolError::InvalidValue {
                    what: "camera control scheme",
                    value: 1,
                });
            }
            let _inherited_rotation = r.bool()?;
            if r.bool()? {
                return Err(crate::error::ProtocolError::InvalidValue {
                    what: "camera preset starting rotation",
                    value: 1,
                });
            }
            Ok(preset)
        })?;
        Ok(Self { presets })
    }
}

/// What a [`CameraInstruction`] asks of the client (ID 300). Several can be combined; they are
/// written in the schema order: set, clear, fade, target, remove target, field of view, spline,
/// attach to entity, detach from entity.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CameraInstruction {
    /// Select the preset with this index of the last [`CameraPresets`].
    pub set_preset: Option<u32>,
    /// With `set_preset`: where the camera stands (`pos` of the `Set` instruction).
    pub position: Option<Vec3>,
    /// With `set_preset`: the camera's pitch and yaw in degrees (`rot`, fields `x` and `y`).
    pub rotation: Option<(f32, f32)>,
    /// With `set_preset`: a point the camera looks at (`facing`).
    pub facing: Option<Vec3>,
    /// Drop every camera instruction.
    pub clear: bool,
    /// Attach the camera to the actor with this unique id.
    pub attach_to_entity: Option<i64>,
    /// Detach the camera from its actor.
    pub detach_from_entity: bool,
}

impl PacketBody for CameraInstruction {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        // Set: the preset, then ease (absent), pos, rot, facing, view offset and entity offset
        // (the last two absent), the optional default flag (absent) and
        // `removeIgnoreStartingValuesComponent`.
        w.optional(&self.set_preset, |w, preset| {
            w.u32(*preset);
            w.bool(false);
            w.optional(&self.position, |w, pos| w.vec3(*pos));
            w.optional(&self.rotation, |w, (x, y)| {
                w.f32(*x);
                w.f32(*y);
            });
            w.optional(&self.facing, |w, pos| w.vec3(*pos));
            for _ in 0..3 {
                w.bool(false);
            }
            w.bool(false);
        });
        w.optional(&self.clear.then_some(true), |w, v| w.bool(*v));
        // Fade, target, remove target, field of view, spline: absent.
        for _ in 0..5 {
            w.bool(false);
        }
        w.optional(&self.attach_to_entity, |w, id| w.i64(*id));
        w.optional(&self.detach_from_entity.then_some(true), |w, v| w.bool(*v));
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let mut position = None;
        let mut rotation = None;
        let mut facing = None;
        let set_preset = r.optional(|r| {
            let preset = r.u32()?;
            r.bool()?;
            position = r.optional(|r| r.vec3())?;
            rotation = r.optional(|r| Ok((r.f32()?, r.f32()?)))?;
            facing = r.optional(|r| r.vec3())?;
            for _ in 0..4 {
                r.bool()?;
            }
            Ok(preset)
        })?;
        let clear = r.optional(|r| r.bool())?.unwrap_or(false);
        for _ in 0..5 {
            r.bool()?;
        }
        let attach_to_entity = r.optional(|r| r.i64())?;
        let detach_from_entity = r.optional(|r| r.bool())?.unwrap_or(false);
        Ok(Self {
            set_preset,
            position,
            rotation,
            facing,
            clear,
            attach_to_entity,
            detach_from_entity,
        })
    }
}

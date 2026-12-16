//! `MoveControl` and its subclasses (`FlyingMoveControl`, `SmoothSwimmingMoveControl`) plus the
//! `JumpControl` request, restated as a pure step: given the mob and the wanted position they
//! produce the yaw, pitch, speed and jump the mob applies.

use composter_data::{blocks, tags};

use super::path_type::{PathType, collision_top};
use super::profile::PathLevel;

/// `MoveControl.MIN_SPEED_SQR`.
const MIN_SPEED_SQR: f64 = 2.500_000_3e-7;

/// `MoveControl.Operation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(in crate::game) enum Operation {
    #[default]
    Wait,
    MoveTo,
    Strafe,
    Jumping,
}

/// Which control class a mob has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::game) enum MoveKind {
    /// Plain `MoveControl`.
    Ground,
    /// `FlyingMoveControl(maxTurn, hoversInPlace)`.
    Flying { max_turn: i32, hovers: bool },
    /// `SmoothSwimmingMoveControl(maxTurnX, maxTurnY, inWater, outsideWater, gravity)`.
    SmoothSwimming {
        max_turn_x: i32,
        max_turn_y: i32,
        in_water_speed: f32,
        outside_water_speed: f32,
        gravity: bool,
    },
}

/// The mob state a move control reads.
#[derive(Clone, Copy, Debug)]
pub(in crate::game) struct MoveMob {
    pub position: [f64; 3],
    /// `Entity.getYRot()` in degrees.
    pub yaw: f32,
    /// `Entity.getXRot()` in degrees.
    pub pitch: f32,
    pub width: f64,
    pub max_up_step: f32,
    /// `Attributes.MOVEMENT_SPEED` and `Attributes.FLYING_SPEED`.
    pub movement_speed: f32,
    pub flying_speed: f32,
    pub on_ground: bool,
    pub in_water: bool,
    pub in_liquid: bool,
    pub navigation_done: bool,
}

/// What one control tick tells the mob to do (`setYRot`, `setSpeed`, `setZza`, ...).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub(in crate::game) struct MoveOutput {
    pub yaw: Option<f32>,
    pub pitch: Option<f32>,
    /// `Mob.setSpeed`.
    pub speed: f32,
    /// Forward and vertical input (`zza`, `yya`) and strafe (`xxa`).
    pub zza: f32,
    pub yya: f32,
    pub xxa: f32,
    /// `JumpControl.jump()` was requested.
    pub jump: bool,
    /// `Mob.setNoGravity`, when the control changes it.
    pub no_gravity: Option<bool>,
}

/// One mob's move control.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::game) struct MoveControl {
    pub operation: Operation,
    pub wanted: [f64; 3],
    pub speed_modifier: f64,
    strafe_forwards: f32,
    strafe_right: f32,
}

fn wrap_degrees(angle: f32) -> f32 {
    let mut a = angle % 360.0;
    if a >= 180.0 {
        a -= 360.0;
    }
    if a < -180.0 {
        a += 360.0;
    }
    a
}

/// `MoveControl.rotlerp`.
pub(in crate::game) fn rotlerp(a: f32, b: f32, max: f32) -> f32 {
    let diff = wrap_degrees(b - a).clamp(-max, max);
    let mut result = a + diff;
    if result < 0.0 {
        result += 360.0;
    } else if result > 360.0 {
        result -= 360.0;
    }
    result
}

fn atan2_degrees(y: f64, x: f64) -> f32 {
    (y.atan2(x) * 180.0 / std::f64::consts::PI) as f32
}

impl MoveControl {
    pub(in crate::game) fn has_wanted(&self) -> bool {
        self.operation == Operation::MoveTo
    }

    /// `setWantedPosition`.
    pub(in crate::game) fn set_wanted_position(&mut self, x: f64, y: f64, z: f64, speed: f64) {
        self.wanted = [x, y, z];
        self.speed_modifier = speed;
        if self.operation != Operation::Jumping {
            self.operation = Operation::MoveTo;
        }
    }

    /// `strafe(forwards, right)`.
    pub(in crate::game) fn strafe(&mut self, forwards: f32, right: f32) {
        self.operation = Operation::Strafe;
        self.strafe_forwards = forwards;
        self.strafe_right = right;
        self.speed_modifier = 0.25;
    }

    pub(in crate::game) fn set_wait(&mut self) {
        self.operation = Operation::Wait;
    }

    /// `MoveControl.tick` of the control `kind`.
    pub(in crate::game) fn tick(
        &mut self,
        kind: MoveKind,
        mob: &MoveMob,
        level: &dyn PathLevel,
        walkable_at: &mut dyn FnMut(i32, i32, i32) -> bool,
    ) -> MoveOutput {
        match kind {
            MoveKind::Ground => self.tick_ground(mob, level, walkable_at),
            MoveKind::Flying { max_turn, hovers } => self.tick_flying(mob, max_turn, hovers),
            MoveKind::SmoothSwimming {
                max_turn_x,
                max_turn_y,
                in_water_speed,
                outside_water_speed,
                gravity: _,
            } => self.tick_swimming(
                mob,
                max_turn_x,
                max_turn_y,
                in_water_speed,
                outside_water_speed,
            ),
        }
    }

    fn deltas(&self, mob: &MoveMob) -> (f64, f64, f64, f64) {
        let xd = self.wanted[0] - mob.position[0];
        let yd = self.wanted[1] - mob.position[1];
        let zd = self.wanted[2] - mob.position[2];
        (xd, yd, zd, xd * xd + yd * yd + zd * zd)
    }

    fn tick_ground(
        &mut self,
        mob: &MoveMob,
        level: &dyn PathLevel,
        walkable_at: &mut dyn FnMut(i32, i32, i32) -> bool,
    ) -> MoveOutput {
        let mut out = MoveOutput::default();
        match self.operation {
            Operation::Strafe => {
                let speed = mob.movement_speed;
                let speed_modified = self.speed_modifier as f32 * speed;
                let (mut xa, mut za) = (self.strafe_forwards, self.strafe_right);
                let mut dist = (xa * xa + za * za).sqrt();
                if dist < 1.0 {
                    dist = 1.0;
                }
                dist = speed_modified / dist;
                xa *= dist;
                za *= dist;
                let (sin, cos) = (mob.yaw.to_radians().sin(), mob.yaw.to_radians().cos());
                let dx = xa * cos - za * sin;
                let dz = za * cos + xa * sin;
                let target = (
                    (mob.position[0] + f64::from(dx)).floor() as i32,
                    mob.position[1].floor() as i32,
                    (mob.position[2] + f64::from(dz)).floor() as i32,
                );
                if !walkable_at(target.0, target.1, target.2) {
                    self.strafe_forwards = 1.0;
                    self.strafe_right = 0.0;
                }
                out.speed = speed_modified;
                out.zza = self.strafe_forwards;
                out.xxa = self.strafe_right;
                self.operation = Operation::Wait;
            }
            Operation::MoveTo => {
                self.operation = Operation::Wait;
                let (xd, yd, zd, dd) = self.deltas(mob);
                if dd < MIN_SPEED_SQR {
                    return out;
                }
                let yaw_wanted = atan2_degrees(zd, xd) - 90.0;
                out.yaw = Some(rotlerp(mob.yaw, yaw_wanted, 90.0));
                out.speed = (self.speed_modifier * f64::from(mob.movement_speed)) as f32;
                out.zza = 1.0;
                let block = [
                    mob.position[0].floor() as i32,
                    mob.position[1].floor() as i32,
                    mob.position[2].floor() as i32,
                ];
                let state = level.state(block[0], block[1], block[2]);
                let top = state.map_or(0.0, collision_top);
                let solid = state.is_some_and(blocks::blocks_motion);
                let door_or_fence = state.is_some_and(|s| {
                    tags::block_has_tag(s, "minecraft:doors")
                        || tags::block_has_tag(s, "minecraft:fences")
                });
                let step_too_high = yd > f64::from(mob.max_up_step)
                    && xd * xd + zd * zd < f64::from((mob.width as f32).max(1.0));
                if step_too_high
                    || (solid
                        && mob.position[1] < top + f64::from(block[1])
                        && !door_or_fence)
                {
                    out.jump = true;
                    self.operation = Operation::Jumping;
                }
            }
            Operation::Jumping => {
                out.speed = (self.speed_modifier * f64::from(mob.movement_speed)) as f32;
                out.zza = 0.0;
                if mob.on_ground || mob.in_liquid {
                    self.operation = Operation::Wait;
                }
            }
            Operation::Wait => {}
        }
        out
    }

    fn tick_flying(&mut self, mob: &MoveMob, max_turn: i32, hovers: bool) -> MoveOutput {
        let mut out = MoveOutput::default();
        if self.operation == Operation::MoveTo {
            self.operation = Operation::Wait;
            out.no_gravity = Some(true);
            let (xd, yd, zd, dd) = self.deltas(mob);
            if dd < MIN_SPEED_SQR {
                return out;
            }
            let yaw_wanted = atan2_degrees(zd, xd) - 90.0;
            out.yaw = Some(rotlerp(mob.yaw, yaw_wanted, 90.0));
            let speed = if mob.on_ground {
                (self.speed_modifier * f64::from(mob.movement_speed)) as f32
            } else {
                (self.speed_modifier * f64::from(mob.flying_speed)) as f32
            };
            out.speed = speed;
            let sd = (xd * xd + zd * zd).sqrt();
            if yd.abs() > f64::from(1.0e-5f32) || sd.abs() > f64::from(1.0e-5f32) {
                let pitch_wanted = -atan2_degrees(yd, sd);
                out.pitch = Some(wrap_degrees(rotlerp(mob.pitch, pitch_wanted, max_turn as f32)));
                out.yya = if yd > 0.0 { speed } else { -speed };
            }
        } else {
            if !hovers {
                out.no_gravity = Some(false);
            }
            out.yya = 0.0;
            out.zza = 0.0;
        }
        out
    }

    fn tick_swimming(
        &mut self,
        mob: &MoveMob,
        max_turn_x: i32,
        max_turn_y: i32,
        in_water_speed: f32,
        outside_water_speed: f32,
    ) -> MoveOutput {
        let mut out = MoveOutput::default();
        if self.operation == Operation::MoveTo && !mob.navigation_done {
            let (xd, yd, zd, dd) = self.deltas(mob);
            if dd < MIN_SPEED_SQR {
                return out;
            }
            let yaw_wanted = atan2_degrees(zd, xd) - 90.0;
            let yaw = rotlerp(mob.yaw, yaw_wanted, max_turn_y as f32);
            out.yaw = Some(yaw);
            let speed = (self.speed_modifier * f64::from(mob.movement_speed)) as f32;
            if mob.in_water {
                out.speed = speed * in_water_speed;
                let horizontal = (xd * xd + zd * zd).sqrt();
                let mut pitch = mob.pitch;
                if yd.abs() > f64::from(1.0e-5f32) || horizontal.abs() > f64::from(1.0e-5f32) {
                    let wanted = -atan2_degrees(yd, horizontal);
                    let wanted = wrap_degrees(wanted).clamp(-(max_turn_x as f32), max_turn_x as f32);
                    pitch = rotate_towards(pitch, wanted, 5.0);
                    out.pitch = Some(pitch);
                }
                out.zza = pitch.to_radians().cos() * speed;
                out.yya = -pitch.to_radians().sin() * speed;
            } else {
                let left = wrap_degrees(yaw - yaw_wanted).abs();
                let factor = 1.0 - ((left - 10.0) / 50.0).clamp(0.0, 1.0);
                out.speed = speed * outside_water_speed * factor;
            }
        }
        out
    }
}

/// `SmoothSwimmingMoveControl.rotateTowards`.
fn rotate_towards(from: f32, to: f32, max: f32) -> f32 {
    from + (to - from).clamp(-max, max)
}

/// `MoveControl.isWalkable`'s test: a cell the evaluator rates [`PathType::Walkable`].
pub(in crate::game) fn is_walkable_type(ty: PathType) -> bool {
    ty == PathType::Walkable
}

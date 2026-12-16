//! The eye of ender (`EnderEyeItem.use`, `EyeOfEnder`).
//!
//! Using an eye (not aimed at an end portal frame) looks for the nearest stronghold within 100
//! chunks (`#minecraft:eye_of_ender_located`). If there is one, an `EyeOfEnder` starts at the
//! player's x/z and half the body height, flies towards it, the `used_ender_eye` trigger fires
//! with the horizontal distance to it, one eye is used up (not in creative) and the launch sound
//! plays. The eye flies at most 12 blocks horizontally towards the target and rises to 8 blocks
//! above its start when the target is farther. After 80 ticks it breaks; in 4 of 5 cases
//! (`nextInt(5) > 0`) it drops as an item, otherwise it shatters.
//!
//! The flight (`updateDeltaMovement`): the horizontal speed eases towards the horizontal
//! distance (`lerp(0.0025, speed, distance)`, scaled by 0.8 within one block), the vertical
//! speed eases towards +-1 (`0.015` per tick) depending on whether the eye is below the target
//! height. Without a stronghold nothing happens (the use is consumed without effect).
//! The particles of the flight are drawn by clients; the shatter particles are not sent.

use composter_world::BlockPos;

use super::Game;
use super::projectiles::Projectile;
use super::triggers::Ctx;
use super::EntityState;
use crate::session::{Hand, ItemStack, Position, ProjectileKind, Rotation, Velocity};

const STRONGHOLD: &str = "minecraft:stronghold";
/// `findNearestMapStructure(.., 100, false)`.
const SEARCH_CHUNKS: i32 = 100;
const MAX_LIFE: u32 = 80;
const TOO_FAR_DISTANCE: f64 = 12.0;
const TOO_FAR_HEIGHT: f64 = 8.0;
const REACH: f64 = 5.0;

/// Flight state of an eye of ender.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct EyeFlight {
    pub target: [f64; 3],
    pub life: u32,
    /// `surviveAfterDeath`: the eye drops as an item when it ends.
    pub survive: bool,
}

impl EyeFlight {
    /// `signalTo`: the target is capped to 12 blocks away and 8 blocks up.
    pub(super) fn signal(origin: Position, feature: [f64; 3], survive: bool) -> Self {
        let (dx, dz) = (feature[0] - origin.x, feature[2] - origin.z);
        let horizontal = dx.hypot(dz);
        let target = if horizontal > TOO_FAR_DISTANCE {
            [
                origin.x + dx / horizontal * TOO_FAR_DISTANCE,
                origin.y + TOO_FAR_HEIGHT,
                origin.z + dz / horizontal * TOO_FAR_DISTANCE,
            ]
        } else {
            feature
        };
        Self {
            target,
            life: 0,
            survive,
        }
    }
}

/// The level event of a broken eye of ender (Java `2003`; Bedrock `PARTICLE_EYE_OF_ENDER_DEATH`).
const LEVEL_EVENT_EYE_BREAK: i32 = 2003;

/// `EyeOfEnder.updateDeltaMovement`.
pub(super) fn next_velocity(old: Velocity, position: [f64; 3], target: [f64; 3]) -> Velocity {
    let (hx, hz) = (target[0] - position[0], target[2] - position[2]);
    let length = hx.hypot(hz);
    if length == 0.0 {
        return Velocity {
            x: 0.0,
            y: old.y,
            z: 0.0,
        };
    }
    let mut speed = 0.0025 * length + (1.0 - 0.0025) * old.x.hypot(old.z);
    let mut y = old.y;
    if length < 1.0 {
        speed *= 0.8;
        y *= 0.8;
    }
    let wanted_y = if position[1] - old.y < target[1] { 1.0 } else { -1.0 };
    Velocity {
        x: hx * speed / length,
        y: y + (wanted_y - y) * 0.015,
        z: hz * speed / length,
    }
}

impl Game {
    /// `EnderEyeItem.use`. True if the item was an eye of ender that this handled (including a
    /// use that found no stronghold); false lets the other item uses try (a frame is aimed at).
    pub(super) fn try_use_eye_of_ender(&mut self, i: usize, hand: Hand) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].clone() else {
            return false;
        };
        if composter_data::items::name(stack.item) != Some("minecraft:ender_eye") {
            return false;
        }
        if self.players[i].game_mode == crate::session::GameMode::Spectator
            || self.aims_at_end_portal_frame(i)
        {
            return false;
        }
        let p = &self.players[i];
        let origin = p.position;
        let generator = if p.dim == self.dim {
            Some(std::sync::Arc::clone(&self.generator))
        } else {
            self.generator_of(p.dim)
        };
        let found = generator.and_then(|g| {
            g.locate_structure(STRONGHOLD, origin.x.floor() as i32, origin.z.floor() as i32, SEARCH_CHUNKS)
        });
        let Some((fx, fz)) = found else {
            // `startUsingItem` still happens: the held use starts without effect.
            return false;
        };
        let height = if self.players[i].sneaking { 1.5 } else { 1.8 };
        let position = Position {
            y: origin.y + height * 0.5,
            ..origin
        };
        let survive = self.rng.below(5) > 0;
        let feature = [f64::from(fx), position.y, f64::from(fz)];
        let flight = EyeFlight::signal(position, feature, survive);
        let mut item = stack;
        item.count = 1;
        let mut projectile = Projectile {
            uuid: self.rng.uuid(),
            owner: self.players[i].entity_id,
            kind: ProjectileKind::EyeOfEnder,
            stack: item,
            position,
            velocity: Velocity::default(),
            synced: EntityState {
                position,
                rotation: Rotation::default(),
                on_ground: false,
            },
            rotation: Rotation::default(),
            shot: None,
            created: self.birth_tick(),
            left_owner: true,
            common: Default::default(),
            firework: None,
            eye: Some(flight),
            fishing: None,
        };
        projectile.synced = projectile.state();
        let id = self.alloc_entity_id();
        self.projectiles.insert(id, projectile);
        let distance = (origin.x - f64::from(fx)).hypot(origin.z - f64::from(fz));
        self.fire_trigger(
            i,
            "used_ender_eye",
            &Ctx {
                eye_distance: Some(distance),
                ..Default::default()
            },
        );
        let pitch = 0.33 + self.rng.next_f32() * (0.5 - 0.33);
        self.emit_sound("minecraft:entity.ender_eye.launch", origin, 1.0, pitch);
        self.consume_hand_item(i, hand);
        true
    }

    /// `getPlayerPOVHitResult(.., Fluid.NONE)` ended on an end portal frame.
    fn aims_at_end_portal_frame(&self, i: usize) -> bool {
        let p = &self.players[i];
        let eye = [
            p.position.x,
            p.position.y + super::mining::eye_height(p.sneaking),
            p.position.z,
        ];
        let (sin_yaw, cos_yaw) = f64::from(p.rotation.yaw).to_radians().sin_cos();
        let (sin_pitch, cos_pitch) = f64::from(p.rotation.pitch).to_radians().sin_cos();
        let dir = [-sin_yaw * cos_pitch, -sin_pitch, cos_yaw * cos_pitch];
        let mut t = 0.0;
        while t <= REACH {
            let at = BlockPos::new(
                (eye[0] + dir[0] * t).floor() as i32,
                (eye[1] + dir[1] * t).floor() as i32,
                (eye[2] + dir[2] * t).floor() as i32,
            );
            if let Some(state) = self.block_at(at)
                && !composter_data::blocks::is_air(state)
            {
                return composter_data::blocks::name(state) == Some("minecraft:end_portal_frame");
            }
            t += 0.05;
        }
        false
    }

    /// `EyeOfEnder.tick` on the server.
    pub(super) fn tick_eye(&mut self, mut p: Projectile) -> Option<Projectile> {
        let mut eye = p.eye?;
        let new = [
            p.position.x + p.velocity.x,
            p.position.y + p.velocity.y,
            p.position.z + p.velocity.z,
        ];
        p.velocity = next_velocity(p.velocity, new, eye.target);
        p.position = Position {
            x: new[0],
            y: new[1],
            z: new[2],
        };
        eye.life += 1;
        if eye.life > MAX_LIFE {
            self.emit_sound("minecraft:entity.ender_eye.death", p.position, 1.0, 1.0);
            if eye.survive {
                let velocity = Velocity {
                    x: self.rng.next_f64() * 0.2 - 0.1,
                    y: 0.2,
                    z: self.rng.next_f64() * 0.2 - 0.1,
                };
                let stack = ItemStack::new(p.stack.item, 1);
                self.spawn_item_raw(p.position, stack, velocity, 10);
            } else {
                // `levelEvent(2003, blockPosition(), 0)`: the shards of the broken eye.
                let cell = BlockPos {
                    x: p.position.x.floor() as i32,
                    y: p.position.y.floor() as i32,
                    z: p.position.z.floor() as i32,
                };
                self.send_level_event(LEVEL_EVENT_EYE_BREAK, cell, 0);
            }
            return None;
        }
        p.eye = Some(eye);
        Some(p)
    }
}

//! Camels (`Camel`, `CamelAi`): sitting, the dash and two riders.
//!
//! * A camel that nobody rides and that is not in love or leashed sits down at random (1 in
//!   2000 ticks) and stands up again at random (1 in 1500 ticks) or as soon as someone mounts it
//!   or hurts it (`standUpInstantly`). A sitting camel does not walk. `LastPoseTick` (saved, as
//!   in the game) is the game time of the last change, negative while it sits
//!   (`Camel.isCamelSitting`); Java gets `LAST_POSE_CHANGE_TICK` and the `SITTING` pose, Bedrock
//!   the sitting flag.
//! * The riding jump of a saddled, standing camel on the ground with no dash cooldown is the
//!   dash (`executeRidersJump`): the camel is pushed along the rider's look direction by
//!   `22.2222 * amount * speed` and up by `1.4285 * amount * 0.42`, where `amount` is 1 for a
//!   full bar and `0.4 + 0.4 * bar / 90` below; `DASH` is set for at least 5 ticks, until the
//!   camel lands (the cooldown, 55 ticks, counts down meanwhile). Java riders move the camel with
//!   their own client, so the push matters for Bedrock riders and mob riders.
//! * The seat count is 2 (`riding.rs`), the second rider sits behind the first.
//!
//! The time a camel takes to sit and to rise (40 and 52 ticks of animation) is not modelled: it
//! is sitting or standing at once.

use super::super::Game;
use super::species::Walk;
use super::Mob;
use crate::session::{ExtraValue, MobPose, SpeciesPose};

pub(in crate::game) fn is_camel(name: &str) -> bool {
    matches!(name, "minecraft:camel" | "minecraft:camel_husk")
}

const DASH_COOLDOWN: u32 = 55;
const POSE_SITTING: u8 = 10;
/// The camel's jump strength attribute (`Attributes.JUMP_STRENGTH` default of 0.42).
const JUMP_STRENGTH: f64 = 0.42;

/// Working state of a camel (not saved).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct CamelState {
    pub dash_cooldown: u32,
    pub dashing: bool,
}

impl Mob {
    fn last_pose_tick(&self) -> i64 {
        match self.common.extra.get("LastPoseTick") {
            Some(composter_nbt::Tag::Long(v)) => *v,
            _ => 0,
        }
    }

    pub(in crate::game) fn camel_sitting(&self) -> bool {
        self.last_pose_tick() < 0
    }

    pub(in crate::game) fn camel_pose(&self) -> SpeciesPose {
        SpeciesPose::Pose(if self.camel_sitting() { POSE_SITTING } else { 0 })
    }

    /// `LAST_POSE_CHANGE_TICK` and `DASH` as entity data, the sitting flag for Bedrock.
    pub(in crate::game) fn camel_data(&self, pose: MobPose) -> MobPose {
        pose.with_extra("Camel", "DASH", ExtraValue::Bool(self.beh.fauna.camel.dashing))
            .with_extra("Camel", "LAST_POSE_CHANGE_TICK", ExtraValue::Long(self.last_pose_tick()))
            .with_flag(24, self.camel_sitting())
            // A saddled camel is steered with WASD, charges a jump and can dash;
            // `HAS_DASH_COOLDOWN` while it cannot.
            .with_flag(44, self.saddled())
            .with_flag(45, self.saddled())
            .with_flag(46, self.saddled())
            .with_flag(108, self.beh.fauna.camel.dash_cooldown > 0)
    }
}

impl Game {
    pub(in crate::game) fn camel_set_sitting(&mut self, id: i32, sitting: bool) {
        let now = self.ticks as i64;
        let m = self.mobs.get_mut(&id).unwrap();
        if m.camel_sitting() == sitting {
            return;
        }
        let value = if sitting { -now.max(1) } else { now.max(1) };
        m.common.extra.insert("LastPoseTick", composter_nbt::Tag::Long(value));
        let at = m.position;
        let sound = if sitting { "entity.camel.sit" } else { "entity.camel.stand" };
        self.world_sound(sound, at, 1.0, 1.0);
    }

    /// `Camel.standUpInstantly`: used when it is hurt.
    pub(in crate::game) fn camel_hurt(&mut self, id: i32) {
        let now = self.ticks as i64;
        let m = self.mobs.get_mut(&id).unwrap();
        if m.camel_sitting() {
            m.common.extra.insert("LastPoseTick", composter_nbt::Tag::Long((now - 53).max(1)));
        }
    }

    /// The dash timers, and standing up for a rider. Runs for ridden camels as well.
    pub(in crate::game) fn update_camel(&mut self, id: i32) {
        let ridden = self.rides.is_ridden(id);
        let m = self.mobs.get_mut(&id).unwrap();
        let s = &mut m.beh.fauna.camel;
        s.dash_cooldown = s.dash_cooldown.saturating_sub(1);
        if s.dashing && s.dash_cooldown < DASH_COOLDOWN - 5 && m.on_ground {
            s.dashing = false;
        }
        if ridden {
            self.camel_set_sitting(id, false);
        }
    }

    /// A riding jump packet of a player who rides a camel: the dash. True when it dashed.
    pub(in crate::game) fn camel_dash(&mut self, vehicle: i32, strength: u8, yaw: f32) -> bool {
        let Some(m) = self.mobs.get(&vehicle).filter(|m| is_camel(m.name)) else {
            return false;
        };
        if !m.saddled()
            || m.beh.fauna.camel.dash_cooldown > 0
            || !m.on_ground
            || m.camel_sitting()
            || m.baby_ticks > 0
        {
            return false;
        }
        let amount = if strength >= 90 { 1.0 } else { 0.4 + 0.4 * f64::from(strength) / 90.0 };
        let speed = f64::from(m.attributes.speed);
        let yaw = f64::from(yaw).to_radians();
        let push = 22.2222 * amount * speed;
        let at = m.position;
        let m = self.mobs.get_mut(&vehicle).unwrap();
        m.velocity.x += -yaw.sin() * push;
        m.velocity.z += yaw.cos() * push;
        m.velocity.y += 1.4285 * amount * JUMP_STRENGTH;
        m.on_ground = false;
        m.beh.fauna.camel.dash_cooldown = DASH_COOLDOWN;
        m.beh.fauna.camel.dashing = true;
        self.world_sound("entity.camel.dash", at, 1.0, 1.0);
        true
    }

    /// The random sitting of a camel that has nothing to do. True when the tick is spent.
    pub(super) fn tick_camel(&mut self, id: i32) -> bool {
        let m = &self.mobs[&id];
        let free = m.baby_ticks == 0 && m.love_ticks == 0 && !m.leashed();
        let sitting = m.camel_sitting();
        if sitting {
            if !free || self.mob_rng(id, |r| r.below(1500)) == 0 {
                self.camel_set_sitting(id, false);
                return false;
            }
            self.walk(
                id,
                Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false },
            );
            return true;
        }
        if free && m.on_ground && self.mob_rng(id, |r| r.below(2000)) == 0 {
            self.camel_set_sitting(id, true);
            return true;
        }
        false
    }
}

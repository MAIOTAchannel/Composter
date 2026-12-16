//! The free-roaming creaking (`Creaking`, `CreakingAi`, `checkCanMove`).
//!
//! A creaking stands still while a survival or adventure player within 32 blocks looks at it
//! (`isLookingAtMe(player, 0.5, false, true, eye, y + 0.5, middle)`, the view vector against the
//! creaking's top, bottom and middle with a line of sight). An idle creaking that is seen from
//! within 12 blocks wakes (`activate`: sound, `IS_ACTIVE`) and from then on only the players that
//! do not wear a carved pumpkin freeze it. While it may move and is active it walks at the
//! player (speed modifier 1.0) and hits for 3 every 40 ticks; with nobody to attack it deactivates
//! and strolls at 0.3 again. `CAN_MOVE` and `IS_ACTIVE` go to Java as entity data.
//!
//! Not modelled: the creaking heart (`home_pos`, the protector link, the invulnerability
//! animation and the tear down), which needs the creaking heart block entity; the glowing eyes
//! and the `playerIsStuckInYou` push; Bedrock has no known flags for the freeze.

use composter_data::tags;

use super::species::{Prey, Walk, view_vector};
use crate::game::Game;
use crate::session::{ExtraValue, HEAD_SLOT, MobPose};

const FOLLOW_RANGE: f64 = 32.0;
const ACTIVATION_RANGE_SQ: f64 = 144.0;
const ATTACK_INTERVAL: u64 = 40;
const LOOK_TOLERANCE: f64 = 0.5;

/// Per creaking state (`CAN_MOVE`, `IS_ACTIVE`).
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::game) struct CreakingState {
    pub active: bool,
    pub frozen: bool,
    /// IS_TEARING_DOWN: the death animation of a heart-bound creaking.
    pub tearing_down: bool,
}

impl super::Mob {
    /// The synced `CAN_MOVE` and `IS_ACTIVE` of a creaking.
    pub(in crate::game) fn creaking_data(&self, pose: MobPose) -> MobPose {
        let s = self.beh.creaking;
        pose.with_extra("Creaking", "CAN_MOVE", ExtraValue::Bool(!s.frozen))
            .with_extra("Creaking", "IS_ACTIVE", ExtraValue::Bool(s.active))
            .with_extra("Creaking", "IS_TEARING_DOWN", ExtraValue::Bool(s.tearing_down))
    }
}

impl Game {
    /// `LivingEntity.isLookingAtMe` of `p` for a creaking at `at` with the given height.
    fn creaking_seen_by(&self, at: crate::session::Position, height: f64, p: &Prey) -> bool {
        let look = view_vector(p.rotation);
        [at.y + height * 0.9, at.y + 0.5, at.y + (height * 0.9 + at.y) / 2.0 - 0.0]
            .into_iter()
            .any(|y| {
                let d = [at.x - p.position.x, y - p.eye_y, at.z - p.position.z];
                let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1.0e-9);
                let dot = (look[0] * d[0] + look[1] * d[1] + look[2] * d[2]) / len;
                dot > 1.0 - LOOK_TOLERANCE
                    && self.clear_line(
                        [p.position.x, p.eye_y, p.position.z],
                        [at.x, y, at.z],
                    )
            })
    }

    /// `Creaking.checkCanMove` and `CreakingAi`.
    pub(super) fn tick_creaking(&mut self, id: i32) {
        // Creaking.tick: without the protection of its heart it dies.
        if !self.heart_protects(id) {
            self.kill_mob(id, false);
            return;
        }
        let (position, height, active, was_frozen) = {
            let m = &self.mobs[&id];
            (m.position, m.height, m.beh.creaking.active, m.beh.creaking.frozen)
        };
        let players: Vec<(Prey, f64)> = self
            .prey_for(id)
            .into_iter()
            .filter_map(|p| {
                let d = super::species::dist2(position, p.position);
                (d <= FOLLOW_RANGE * FOLLOW_RANGE).then_some((p, d))
            })
            .collect();
        let mut now_active = active;
        let mut frozen = false;
        let mut target: Option<Prey> = None;
        if players.is_empty() {
            now_active = false;
        } else {
            let mut potential = false;
            for (p, d) in &players {
                potential = true;
                let disguised = self.players[p.index]
                    .inventory[usize::from(HEAD_SLOT)]
                    .as_ref()
                    .is_some_and(|s| tags::item_has_tag(s.item, "gaze_disguise_equipment"));
                if (!active || !disguised) && self.creaking_seen_by(position, height, p) {
                    if active {
                        frozen = true;
                        break;
                    }
                    if *d < ACTIVATION_RANGE_SQ {
                        now_active = true;
                        target = Some(*p);
                        frozen = true;
                        break;
                    }
                }
            }
            if !potential && active {
                now_active = false;
            }
        }
        if now_active != active {
            let sound = if now_active { "entity.creaking.activate" } else { "entity.creaking.deactivate" };
            self.world_sound(sound, position, 1.0, 1.0);
        }
        if frozen != was_frozen {
            let sound = if frozen { "entity.creaking.freeze" } else { "entity.creaking.unfreeze" };
            self.world_sound(sound, position, 1.0, 1.0);
            if frozen {
                let m = self.mobs.get_mut(&id).unwrap();
                m.velocity.x = 0.0;
                m.velocity.z = 0.0;
            }
        }
        {
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.creaking;
            s.active = now_active;
            s.frozen = frozen;
        }
        if frozen {
            self.stop_navigation(id);
            self.walk(
                id,
                Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false },
            );
            return;
        }
        if now_active {
            let nearest = target.or_else(|| {
                players
                    .iter()
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(p, _)| *p)
            });
            // `MeleeAttack.create(canMove, 40)` with the reach of the creaking's hit box.
            self.chase_and_bite(id, nearest, 1.8, ATTACK_INTERVAL, 1.0);
            return;
        }
        // `RandomStroll.stroll(0.3F)`.
        let heading = self.wander_heading(id);
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * 0.3;
        self.walk(id, Walk { heading, speed, swim_to: None, climber: false, hop: false });
    }
}

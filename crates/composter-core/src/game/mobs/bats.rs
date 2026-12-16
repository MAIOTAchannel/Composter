//! Bats (`Bat`): hanging upside down under a solid block and flying about.
//!
//! - A bat starts resting (`setResting(true)` in the constructor; saved as `BatFlags`). A resting bat
//!   hangs in its block cell with its head against the ceiling and does not move. It wakes up when
//!   the block above is no longer a redstone conductor, or a player within 4 blocks is in sight of
//!   it (`BAT_RESTING_TARGETING`), playing `entity.bat.takeoff` (level event 1025).
//! - A flying bat picks a target cell near itself (re-picked when it is not air any more, one tick in
//!   30, or within 2 blocks), accelerates towards it (`(signum * 0.5 - v) * 0.1` sideways, `0.7`
//!   vertically, the vertical speed first multiplied by 0.6 every tick) and one tick in 100 goes back
//!   to rest when the block above its head is a conductor.
//!
//! Waking and resting go through `BatToggleSleepEvent`, which a plugin can cancel.
//! Not modelled: a hurt resting bat waking up is not reported to plugins.

use composter_data::blocks;
use composter_world::BlockPos;

use super::species::dist2;
use crate::game::Game;
use crate::game::mining::eye_height;
use crate::session::{GameMode, Position};

const SIGHT_RANGE: f64 = 4.0;

impl Game {
    pub(super) fn tick_bat(&mut self, id: i32) {
        let (resting, height) = {
            let m = &self.mobs[&id];
            (m.ai.bat_resting, m.height)
        };
        {
            let m = self.mobs.get_mut(&id).unwrap();
            if resting {
                m.velocity = Default::default();
                m.position.y = m.position.y.floor() + 1.0 - height;
            } else {
                m.velocity.y *= 0.6;
            }
        }
        let position = self.mobs[&id].position;
        let pos = BlockPos::new(
            position.x.floor() as i32,
            position.y.floor() as i32,
            position.z.floor() as i32,
        );
        let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
        let conductor = |g: &Game, p: BlockPos| g.state_at(p).is_some_and(blocks::is_redstone_conductor);
        if resting {
            if conductor(self, above) {
                if self.rng.below(200) == 0 {
                    self.mobs.get_mut(&id).unwrap().rotation.yaw = self.rng.below(360) as f32;
                }
                if self.bat_sees_player(id) {
                    self.bat_wakes(id, pos);
                }
            } else {
                self.bat_wakes(id, pos);
            }
            return;
        }
        // Flying.
        let (min_y, bat_target) = (self.chunks.y_range.0, self.mobs[&id].ai.bat_target);
        let mut target = bat_target.filter(|t| {
            self.state_at(BlockPos::new(t[0], t[1], t[2])).is_some_and(|s| s.is_air()) && t[1] > min_y
        });
        let near = |t: [i32; 3]| {
            let (dx, dy, dz) = (
                f64::from(t[0]) + 0.5 - position.x,
                f64::from(t[1]) + 0.5 - position.y,
                f64::from(t[2]) + 0.5 - position.z,
            );
            dx * dx + dy * dy + dz * dz < 4.0
        };
        if target.is_none_or(|t| self.rng.below(30) == 0 || near(t)) {
            let dx = self.rng.below(7) as i32 - self.rng.below(7) as i32;
            let dy = self.rng.below(6) as i32 - 2;
            let dz = self.rng.below(7) as i32 - self.rng.below(7) as i32;
            target = Some([
                (position.x + f64::from(dx)).floor() as i32,
                (position.y + f64::from(dy)).floor() as i32,
                (position.z + f64::from(dz)).floor() as i32,
            ]);
        }
        let t = target.unwrap();
        let (dx, dy, dz) = (
            f64::from(t[0]) + 0.5 - position.x,
            f64::from(t[1]) + 0.1 - position.y,
            f64::from(t[2]) + 0.5 - position.z,
        );
        let sign = |v: f64| if v > 0.0 { 1.0 } else if v < 0.0 { -1.0 } else { 0.0 };
        let (body, v) = {
            let m = self.mobs.get_mut(&id).unwrap();
            m.ai.bat_target = target;
            let f = f64::from(0.1_f32);
            m.velocity.x += (sign(dx) * 0.5 - m.velocity.x) * f;
            m.velocity.y += (sign(dy) * f64::from(0.7_f32) - m.velocity.y) * f;
            m.velocity.z += (sign(dz) * 0.5 - m.velocity.z) * f;
            m.rotation.yaw = (m.velocity.z.atan2(m.velocity.x).to_degrees() as f32) - 90.0;
            (m.bbox(), m.velocity)
        };
        self.move_with_collision(id, body, [v.x, v.y, v.z], false);
        let m = self.mobs.get_mut(&id).unwrap();
        // `LivingEntity.travelInAir`: air friction and gravity.
        m.velocity.x *= 0.91;
        m.velocity.z *= 0.91;
        m.velocity.y = (m.velocity.y / 0.98 - 0.08) * 0.98;
        if self.rng.below(100) == 0 && conductor(self, above) && self.bat_toggle(id, false) {
            self.mobs.get_mut(&id).unwrap().ai.bat_resting = true;
        }
    }

    /// `level.getNearestPlayer(BAT_RESTING_TARGETING, bat) != null`: a non-spectator player within 4
    /// blocks that the bat has a line of sight to.
    fn bat_sees_player(&self, id: i32) -> bool {
        let m = &self.mobs[&id];
        let eye = [m.position.x, m.position.y + m.height * 0.45 / 0.9, m.position.z];
        self.players.iter().any(|p| {
            p.loaded
                && !p.dead
                && !p.closing
                && p.here
                && p.game_mode != GameMode::Spectator
                && dist2(m.position, p.position) <= SIGHT_RANGE * SIGHT_RANGE
                && self.clear_line(eye, [p.position.x, p.position.y + eye_height(p.sneaking), p.position.z])
        })
    }

    fn bat_wakes(&mut self, id: i32, pos: BlockPos) {
        if self.bat_toggle(id, true) {
            self.mobs.get_mut(&id).unwrap().ai.bat_resting = false;
            let at = Position {
                x: f64::from(pos.x) + 0.5,
                y: f64::from(pos.y) + 0.5,
                z: f64::from(pos.z) + 0.5,
            };
            self.world_sound("entity.bat.takeoff", at, 1.0, 1.0);
        }
    }

    /// `BatToggleSleepEvent`: false when a plugin cancelled it.
    fn bat_toggle(&mut self, id: i32, awake: bool) -> bool {
        !self.listening()
            || !self.occur("bat_toggle_sleep", Vec::new(), &mut vec![f64::from(id), f64::from(u8::from(awake))])
    }
}

impl super::Mob {
    /// The `BatFlags` byte as saved (bit 0: resting).
    pub(in crate::game) fn bat_flags(&self) -> u8 {
        u8::from(self.ai.bat_resting)
    }
}

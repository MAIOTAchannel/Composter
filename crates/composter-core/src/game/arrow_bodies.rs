//! Arrows stuck in a living body (`LivingEntity.getArrowCount`, `AbstractArrow.onHitEntity`).
//!
//! An arrow that hurt a creature without piercing adds one to its count. While the count is `n > 0` a
//! timer of `20 * (30 - n)` ticks runs and removes one arrow when it ends, then restarts. Mobs show
//! them through `DATA_ARROW_COUNT_ID`; the count of a player is tracked and reported to plugins
//! (`ArrowBodyCountChangeEvent`) but the player's client is not told. Stingers are not modelled.

use super::Game;

impl Game {
    /// The arrows in the body of the creature `id` and the ticks to the next one falling out.
    fn arrow_state(&self, id: i32) -> (i32, i32) {
        if let Some(m) = self.mobs.get(&id) {
            return (m.ai.arrows, m.ai.arrow_time);
        }
        self.player_arrows.get(&id).copied().unwrap_or((0, 0))
    }

    fn store_arrows(&mut self, id: i32, state: (i32, i32)) {
        if let Some(m) = self.mobs.get_mut(&id) {
            m.ai.arrows = state.0;
            m.ai.arrow_time = state.1;
        } else if state == (0, 0) {
            self.player_arrows.remove(&id);
        } else {
            self.player_arrows.insert(id, state);
        }
    }

    /// The arrows now in the body of `id`.
    pub(super) fn arrow_count(&self, id: i32) -> i32 {
        self.arrow_state(id).0
    }

    /// `LivingEntity.setArrowCount(count, reset)` with `ArrowBodyCountChangeEvent`: false when a plugin
    /// cancelled the change.
    pub(super) fn set_arrow_count(&mut self, id: i32, count: i32, reset: bool) -> bool {
        let (old, time) = self.arrow_state(id);
        let mut count = count.max(0);
        if self.listening() {
            let uuid = self.player_uuid_text(id);
            let mut nums = vec![f64::from(id), f64::from(old), f64::from(count), f64::from(u8::from(reset))];
            if self.occur("arrow_body_count", vec![uuid], &mut nums) {
                return false;
            }
            count = nums.get(2).map_or(count, |n| (*n as i32).max(0));
        }
        self.store_arrows(id, (count, time));
        true
    }

    /// The tick of `LivingEntity.tick` that makes arrows fall out of the body.
    pub(super) fn tick_arrow_bodies(&mut self) {
        let ids: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.ai.arrows > 0)
            .map(|(id, _)| *id)
            .chain(self.player_arrows.keys().copied())
            .collect();
        for id in ids {
            if !self.mobs.contains_key(&id)
                && !self.players.iter().any(|p| p.entity_id == id && !p.closing)
            {
                self.player_arrows.remove(&id);
                continue;
            }
            let (count, mut time) = self.arrow_state(id);
            if count <= 0 {
                continue;
            }
            if time <= 0 {
                time = 20 * (30 - count);
            }
            time -= 1;
            self.store_arrows(id, (count, time));
            if time <= 0 {
                self.set_arrow_count(id, count - 1, false);
            }
        }
    }
}

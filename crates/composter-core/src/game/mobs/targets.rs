//! The stored attack target of a mob (`Mob.getTarget`) and the one place where it changes.
//!
//! Species pick their targets in their own code; each of those paths reports its choice here
//! (`retarget`), which fires `EntityTargetEvent` (reason, new target; cancelling keeps the old
//! target) and keeps the result in `fauna.target`. A target that stops existing or is lost is
//! reported as `target_died` / `forgot_target` with no new target.

use uuid::Uuid;

use super::super::Game;

/// A mob's stored target: a player or another mob, by UUID.
pub(in crate::game) type Target = Uuid;

impl Game {
    /// The stored target of mob `id`.
    pub(in crate::game) fn mob_target(&self, id: i32) -> Option<Target> {
        self.mobs.get(&id)?.beh.fauna.target
    }

    /// Whether a living thing with this UUID still exists and is alive.
    pub(in crate::game) fn target_exists(&self, uuid: Uuid) -> bool {
        self.players
            .iter()
            .any(|p| p.profile.uuid == uuid && p.here && !p.dead && !p.closing)
            || self.mobs.values().any(|m| m.uuid == uuid && m.alive())
    }

    /// Switches mob `id` to `new` (`None` clears it) for `reason` (an `EntityTargetEvent.TargetReason`
    /// name in lower case). Returns false when a plugin cancelled the change (the old target stays).
    pub(in crate::game) fn retarget(&mut self, id: i32, new: Option<Target>, reason: &'static str) -> bool {
        let Some(mob) = self.mobs.get(&id) else {
            return false;
        };
        if mob.beh.fauna.target == new {
            return true;
        }
        let mut nums = vec![f64::from(id)];
        let strs = vec![new.map(|u| u.to_string()).unwrap_or_default(), reason.to_owned()];
        // A plugin may drop or keep a target, but a lost one is gone either way.
        let cancelled = self.listening() && self.occur("entity_target", strs, &mut nums);
        if cancelled && new.is_some() {
            return false;
        }
        if let Some(mob) = self.mobs.get_mut(&id) {
            mob.beh.fauna.target = new;
        }
        true
    }

    /// Reports the player a species chose this tick (`closest_player`, or `forgot_target` for none)
    /// and returns it unless a plugin refused it.
    pub(super) fn report_player_target(
        &mut self,
        id: i32,
        prey: Option<super::species::Prey>,
    ) -> Option<super::species::Prey> {
        self.drop_dead_target(id);
        match prey {
            Some(p) => {
                let uuid = self.players.get(p.index)?.profile.uuid;
                self.retarget(id, Some(uuid), "closest_player").then_some(p)
            }
            None => {
                self.retarget(id, None, "forgot_target");
                None
            }
        }
    }

    /// Clears targets that are gone (`target_died`) before the species code looks again.
    pub(in crate::game) fn drop_dead_target(&mut self, id: i32) {
        if let Some(t) = self.mob_target(id)
            && !self.target_exists(t)
        {
            self.retarget(id, None, "target_died");
        }
    }
}

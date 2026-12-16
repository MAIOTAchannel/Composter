//! Elytra gliding (`Player.tryToStartFallFlying`, `LivingEntity.updateFallFlying`).
//!
//! The client simulates the flight; the server only tracks the state: a glide starts when the
//! player is airborne, not riding, not levitating, not in a liquid and wears an elytra that
//! can still take a hit, ends as soon as one of those stops being true, and wears the elytra
//! by one point every 20 ticks.

use composter_data::items;

use super::Game;
use super::effects::{ids, level};
use crate::session::{CHEST_SLOT, GameMode};

impl Game {
    /// `LivingEntity.canGlide` for the elytra in the chest slot.
    fn can_glide(&self, i: usize) -> bool {
        let p = &self.players[i];
        if p.on_ground
            || self.rides.vehicle(p.entity_id).is_some()
            || level(&p.effects, ids::LEVITATION).is_some()
            || p.game_mode == GameMode::Spectator
        {
            return false;
        }
        p.inventory[usize::from(CHEST_SLOT)]
            .as_ref()
            .is_some_and(|s| {
                let max = items::max_damage(s.item);
                items::name(s.item) == Some("minecraft:elytra") && s.damage.saturating_add(1) < max
            })
    }

    /// `EntityToggleGlideEvent`: whether the extension cancelled the change of the glide state.
    fn toggle_glide_cancelled(&mut self, i: usize, on: bool) -> bool {
        if !self.listening() {
            return false;
        }
        let strs = vec![self.players[i].profile.uuid.to_string()];
        self.occur("toggle_glide", strs, &mut vec![if on { 1.0 } else { 0.0 }])
    }

    /// The client asked to start (`true`) or stop (`false`) gliding. A start that does not
    /// hold up is ignored (the client ends its own glide when it fails the same checks).
    pub(super) fn set_gliding(&mut self, i: usize, on: bool) {
        if self.players[i].closing || self.players[i].dead || self.players[i].gliding == on {
            return;
        }
        if on {
            if !self.can_glide(i) || self.player_in_water(i) {
                return;
            }
            self.players[i].glide_ticks = 0;
        }
        if self.toggle_glide_cancelled(i, on) {
            return;
        }
        self.players[i].gliding = on;
    }

    /// Ends a glide that no longer holds and wears the elytra.
    pub(super) fn tick_gliding(&mut self, i: usize) {
        if !self.players[i].gliding {
            return;
        }
        if !self.can_glide(i) || self.player_in_water(i) {
            if self.toggle_glide_cancelled(i, false) {
                return;
            }
            self.players[i].gliding = false;
            self.players[i].glide_ticks = 0;
            return;
        }
        let ticks = self.players[i].glide_ticks + 1;
        self.players[i].glide_ticks = ticks;
        if ticks.is_multiple_of(10) && (ticks / 10).is_multiple_of(2) {
            self.wear_item(i, usize::from(CHEST_SLOT), 1);
        }
    }
}

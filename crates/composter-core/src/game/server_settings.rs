//! The dedicated server settings that act on the game: `difficulty`, `hardcore`,
//! `white-list`, `enforce-whitelist`, `player-idle-timeout`, `allow-flight` and
//! `pause-when-empty-seconds` (`DedicatedServerProperties`, `MinecraftServer`,
//! `ServerGamePacketListenerImpl`).

use super::Game;
use crate::session::GameMode;
use composter_world::Difficulty;

/// `ServerGamePacketListenerImpl.getMaximumFlyingTicks` for the default gravity of 0.08.
pub(super) const MAX_FLYING_TICKS: i32 = 80;
const TICKS_PER_MINUTE: u64 = 20 * 60;

/// `noBlocksAround`: only air within the box inflated by 0.0625 and extended 0.55 down.
fn nothing_below(game: &Game, i: usize) -> bool {
    nothing_around(game, &super::items::player_box(&game.players[i]))
}

fn nothing_around(game: &Game, b: &super::phys::Bx) -> bool {
    let (x0, x1) = ((b.min[0] - 0.0625).floor() as i32, (b.max[0] + 0.0625).floor() as i32);
    let (y0, y1) = ((b.min[1] - 0.0625 - 0.55).floor() as i32, (b.max[1] + 0.0625).floor() as i32);
    let (z0, z1) = ((b.min[2] - 0.0625).floor() as i32, (b.max[2] + 0.0625).floor() as i32);
    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                if game
                    .block_at(composter_world::BlockPos { x, y, z })
                    .is_some_and(|s| !s.is_air())
                {
                    return false;
                }
            }
        }
    }
    true
}

impl Game {
    /// Applies the startup settings that live in the world and the command state.
    pub(super) fn apply_server_settings(&mut self) {
        if self.hardcore {
            self.world.difficulty = Difficulty::Hard;
        } else if let Some(difficulty) = self.config.difficulty {
            self.world.difficulty = difficulty;
        }
        self.cmd.whitelist_on = self.config.white_list;
        self.cmd.idle_timeout = self.config.player_idle_timeout.max(0);
    }

    /// `MinecraftServer.tickServer` with `pause-when-empty-seconds`: with nobody online for
    /// that long the server stops ticking (it saves once when it pauses). True while paused.
    /// Pending joins and startup forced-chunk preloading keep ticking active so `apply_results`
    /// can finish them.
    pub(super) fn server_paused(&mut self) -> bool {
        let limit = i64::from(self.config.pause_when_empty_seconds) * 20;
        if limit <= 0 {
            self.empty_ticks = 0;
            return false;
        }
        if self.players.is_empty()
            && self.pending_joins.is_empty()
            && !self.sprinting()
            && *self.shared.preload.borrow() != Some(true)
        {
            self.empty_ticks = self.empty_ticks.saturating_add(1);
        } else {
            self.empty_ticks = 0;
        }
        let empty = i64::from(self.empty_ticks);
        if empty < limit {
            return false;
        }
        if empty == limit {
            tracing::info!(seconds = self.config.pause_when_empty_seconds, "server empty, pausing");
            self.autosave();
        }
        true
    }

    /// `ServerGamePacketListenerImpl.tick`: the idle kick and the floating kick.
    pub(super) fn tick_idle_and_floating(&mut self, i: usize) {
        let timeout = self.cmd.idle_timeout;
        let p = &self.players[i];
        if p.closing {
            return;
        }
        if timeout > 0 && self.ticks.saturating_sub(p.last_action_tick) > TICKS_PER_MINUTE * timeout as u64 {
            self.kick_evented(i, "You have been idle for too long!");
            return;
        }
        let p = &mut self.players[i];
        // A rider whose vehicle hovers (`clientVehicleIsFloating`): boats and minecarts fall at 0.04,
        // so they get twice the ticks; a flying mount never counts.
        if p.vehicle_floating && !p.closing && self.rides.vehicle(p.entity_id).is_some() {
            p.vehicle_floating_ticks += 1;
            if p.vehicle_floating_ticks > p.vehicle_floating_limit {
                tracing::warn!(name = %p.profile.name, "kicked for floating a vehicle too long");
                self.kick_evented(i, "Flying is not enabled on this server");
                return;
            }
        } else {
            p.vehicle_floating = false;
            p.vehicle_floating_ticks = 0;
        }
        let p = &mut self.players[i];
        if p.client_floating && p.sleeping.is_none() && !p.dead && self.rides.vehicle(p.entity_id).is_none() {
            p.floating_ticks += 1;
            if p.floating_ticks > MAX_FLYING_TICKS {
                tracing::warn!(name = %p.profile.name, "kicked for floating too long");
                self.kick_evented(i, "Flying is not enabled on this server");
            }
        } else {
            p.client_floating = false;
            p.floating_ticks = 0;
        }
    }

    /// The `clientIsFloating` of `handleMovePlayer`, evaluated after a move of `dy` blocks.
    pub(super) fn note_floating(&mut self, i: usize, dy: f64) {
        let p = &self.players[i];
        let floating = dy >= -0.031_25
            && !self.config.allow_flight
            && !matches!(p.game_mode, GameMode::Creative | GameMode::Spectator)
            && !p.gliding
            && p.spin_ticks == 0
            && !p.effects.iter().any(|e| e.effect == super::effects::ids::LEVITATION)
            && nothing_below(self, i);
        self.players[i].client_floating = floating;
    }

    /// The `clientVehicleIsFloating` of `handleMoveVehicle`, after the vehicle moved `dy` blocks to
    /// a hull `b`. `gravity_scale` is 2 for the vehicles that fall at 0.04 (boats, minecarts), 1
    /// for 0.08, 0 for a mount that does not fall.
    pub(super) fn note_vehicle_floating(&mut self, i: usize, dy: f64, b: &super::phys::Bx, gravity_scale: i32) {
        let floating = dy >= -0.031_25
            && !self.config.allow_flight
            && gravity_scale > 0
            && nothing_around(self, b);
        let p = &mut self.players[i];
        p.vehicle_floating = floating;
        p.vehicle_floating_limit = MAX_FLYING_TICKS * gravity_scale.max(1);
    }

    /// `MinecraftServer.kickUnlistedPlayers`: with `enforce-whitelist` and the whitelist on,
    /// everybody not on the list (operators excepted) is disconnected.
    pub(super) fn kick_unlisted_players(&mut self) {
        if !self.config.enforce_whitelist || !self.cmd.whitelist_on {
            return;
        }
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if p.closing {
                continue;
            }
            if self.not_whitelisted(p.profile.uuid, &p.profile.name) {
                self.kick_evented(i, "You are not white-listed on this server!");
            }
        }
    }

    /// After a respawn on a hardcore server the player is a spectator
    /// (`handleClientCommand` `PERFORM_RESPAWN`), who no longer generates chunks.
    pub(super) fn hardcore_respawned(&mut self, i: usize) {
        if !self.hardcore {
            return;
        }
        self.apply_game_mode(i, GameMode::Spectator);
        self.set_game_rule(
            composter_world::gamerules::Rule::SpectatorsGenerateChunks,
            composter_world::gamerules::RuleValue::Bool(false),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{NullStateStorage, config, game_with, profile};
    use crate::session::{JoinError, JoinRequest};
    use composter_world::{FlatGenerator, NullStorage};
    use std::sync::Arc;
    use tokio::sync::oneshot;

    #[test]
    fn max_players_zero_rejects_joins_with_server_full() {
        let mut g = game_with(
            config(0, 4),
            Arc::new(FlatGenerator),
            Box::new(NullStorage),
            Box::new(NullStateStorage),
        );
        let (reply, mut rx) = oneshot::channel();
        g.join(JoinRequest {
            address: None,
            profile: profile("alice", uuid::Uuid::from_u128(1)),
            view_distance: 2,
            reply,
        });
        assert!(matches!(rx.try_recv().unwrap(), Err(JoinError::ServerFull)));
    }
}

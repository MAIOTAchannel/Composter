//! Client movement: validation, the `PlayerMove` event, and server-side moves.
//!
//! Check the speed envelope, new overlapping shapes and excessive horizontal obstruction.

use super::items::player_box;
use super::{Game, MAX_BURST_MOVE_PACKETS, MAX_ELYTRA_MOVE_DISTANCE_SQUARED, MAX_MOVE_DISTANCE_SQUARED, clamp_position};
use crate::extension::{Event, TeleportCause};
use crate::session::{GameMode, Position, Rotation, ViewUpdate};
use composter_world::Dimension;

impl Game {
    /// Validates a movement, asks the extension, and applies the outcome. `PlayerMove` fires
    /// only when the position or rotation would change (a pure `on_ground` change does not).
    pub(super) fn handle_move(
        &mut self,
        i: usize,
        position: Option<Position>,
        rotation: Option<Rotation>,
        on_ground: bool,
    ) {
        self.handle_movement(i, position, rotation, on_ground, None);
    }

    pub(super) fn handle_movement(
        &mut self,
        i: usize,
        position: Option<Position>,
        rotation: Option<Rotation>,
        on_ground: bool,
        prediction: Option<u64>,
    ) {
        if self.rides.vehicle(self.players[i].entity_id).is_some() {
            // A rider is moved by its vehicle (`VehicleMove`); only its view direction counts.
            if let Some(r) = rotation.filter(|r| r.yaw.is_finite() && r.pitch.is_finite()) {
                self.players[i].rotation = r;
            }
            return;
        }
        // `ServerGamePacketListenerImpl.shouldCheckPlayerMovement`.
        // A gliding player is checked only with `elytra_movement_check`, and against 300
        // instead of 100 squared blocks per packet.
        let gliding = self.players[i].gliding;
        let check_speed = self.rule(composter_world::gamerules::Rule::PlayerMovementCheck)
            && (!gliding || self.rule(composter_world::gamerules::Rule::ElytraMovementCheck));
        let p = &mut self.players[i];
        if !p.loaded || p.dead {
            return;
        }
        let finite = position.is_none_or(|v| v.x.is_finite() && v.y.is_finite() && v.z.is_finite())
            && rotation.is_none_or(|r| r.yaw.is_finite() && r.pitch.is_finite());
        if !finite {
            tracing::warn!(name = %p.profile.name, "ignoring non-finite movement");
            return;
        }
        // Every movement packet counts, like vanilla's `receivedMovePacketCount`.
        p.move_packets = p.move_packets.saturating_add(1);
        let mut target = p.position;
        if let Some(requested) = position {
            let requested = clamp_position(requested);
            let (dx, dy, dz) = (
                requested.x - p.move_origin.x,
                requested.y - p.move_origin.y,
                requested.z - p.move_origin.z,
            );
            let factor = if p.move_packets > MAX_BURST_MOVE_PACKETS {
                1
            } else {
                p.move_packets
            };
            if check_speed
                && dx * dx + dy * dy + dz * dz
                    > if gliding { MAX_ELYTRA_MOVE_DISTANCE_SQUARED } else { MAX_MOVE_DISTANCE_SQUARED }
                        * f64::from(factor)
            {
                if !p.corrected_this_tick {
                    p.corrected_this_tick = true;
                    tracing::warn!(name = %p.profile.name, "moved too quickly");
                    let (position, rotation) = (p.position, p.rotation);
                    p.send(ViewUpdate::Teleport { position, rotation });
                }
                return;
            }
            if p.sleeping.is_some() {
                // Lying in a bed: the client may not walk off.
                return;
            }
            target = requested;
            let limited = self.border_limited_move(i, target);
            if limited != target {
                let p = &mut self.players[i];
                p.rotation = rotation.unwrap_or(p.rotation);
                p.corrected_this_tick = true;
                let rotation = p.rotation;
                self.teleport_player(i, limited, rotation);
                return;
            }
            let p = &self.players[i];
            let motion = [
                target.x - p.position.x,
                target.y - p.position.y,
                target.z - p.position.z,
            ];
            if self.collision_rejects_walk(i, motion) {
                let p = &mut self.players[i];
                p.rotation = rotation.unwrap_or(p.rotation);
                // Only a collision with a known input frame can be replayed.
                // Speed, border, plugins and explicit teleports retain their
                // existing hard-reset semantics.
                let update = match prediction {
                    Some(tick) => ViewUpdate::RejectedWalk {
                        tick,
                        position: p.position,
                        rotation: p.rotation,
                        on_ground: p.on_ground,
                    },
                    None => ViewUpdate::Teleport {
                        position: p.position,
                        rotation: p.rotation,
                    },
                };
                p.send(update);
                return;
            }
        }
        if target != self.players[i].position || rotation.is_some_and(|r| r != self.players[i].rotation) {
            // `ServerPlayer.resetLastActionTime` after a real movement.
            self.players[i].last_action_tick = self.ticks;
        }
        let p = &self.players[i];
        let target_rotation = rotation.unwrap_or(p.rotation);

        if target != p.position || target_rotation != p.rotation {
            let from = (p.position, p.rotation);
            let to = (target, target_rotation);
            let mut event = Event::PlayerMove {
                player: p.profile.uuid,
                from,
                to,
                cancelled: false,
            };
            self.fire(&mut event);
            let Event::PlayerMove {
                to: new_to,
                cancelled,
                ..
            } = event
            else {
                return;
            };
            let p = &mut self.players[i];
            if p.closing || (p.position, p.rotation) != from {
                // Kicked, or moved by the extension itself during the event: that teleport
                // already told the client, so this movement is moot.
                return;
            }
            let usable = new_to.0.x.is_finite()
                && new_to.0.y.is_finite()
                && new_to.0.z.is_finite()
                && new_to.1.yaw.is_finite()
                && new_to.1.pitch.is_finite();
            if cancelled || !usable {
                if !p.corrected_this_tick {
                    p.corrected_this_tick = true;
                    p.send(ViewUpdate::Teleport {
                        position: from.0,
                        rotation: from.1,
                    });
                }
                return;
            }
            if new_to != to {
                p.on_ground = on_ground;
                p.corrected_this_tick = true;
                self.teleport_player(i, clamp_position(new_to.0), new_to.1);
                return;
            }
        }
        let (old_pos, was_on_ground, sprinting) = {
            let p = &mut self.players[i];
            let old = (p.position, p.on_ground, p.sprinting);
            p.position = target;
            p.rotation = target_rotation;
            p.on_ground = on_ground;
            #[cfg(test)]
            if self.per_packet_moves {
                p.move_origin = target;
            }
            if p.center != Some(p.position.chunk()) {
                p.view_dirty = true;
            }
            old
        };
        let dx = target.x - old_pos.x;
        let dy = target.y - old_pos.y;
        let dz = target.z - old_pos.z;
        self.players[i].known_movement = [dx, dy, dz];
        self.note_floating(i, dy);
        self.players[i].received_movement_this_client_tick = true;
        let was_unsupported = was_on_ground && self.players[i].supporting_block.is_none();
        self.players[i].supporting_block = on_ground
            .then(|| {
                self.supporting_block_for(
                    player_box(&self.players[i]),
                    [dx, dy, dz],
                    was_unsupported,
                    None,
                    self.player_powder_surface(i),
                )
            })
            .flatten();
        if was_on_ground && !on_ground && dy > 0.0 {
            self.add_exhaustion_because(i, if sprinting { 0.2 } else { 0.05 }, if sprinting { "JUMP_SPRINT" } else { "JUMP" });
            // `ServerPlayer.jumpFromGround`: a jump is leaving the ground upwards.
            self.award_custom(i, "jump", 1);
        }
        if self.player_in_water(i) {
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if dist > 0.0 {
                self.add_exhaustion_because(i, 0.01 * dist as f32, "SWIM");
            }
        } else if sprinting && on_ground {
            let horiz = (dx * dx + dz * dz).sqrt();
            if horiz > 0.0 {
                self.add_exhaustion_because(i, 0.1 * horiz as f32, "SPRINT");
            }
        }
        self.track_fall(i, dy, on_ground);
        self.movement_stats(i, dx, dy, dz);
        if (dx != 0.0 || dz != 0.0)
            && self.players[i].game_mode != GameMode::Spectator
            && !self.players[i].dead
        {
            let at = self.players[i].position;
            if self.feet_in_powder(at) {
                let cell = composter_world::BlockPos::new(
                    at.x.floor() as i32,
                    at.y.floor() as i32,
                    at.z.floor() as i32,
                );
                self.powder_snow_particle(cell, at);
            }
        }
        // `Player.getMovementEmission`: nothing while flying or sneaking on the ground.
        if self.players[i].game_mode != GameMode::Spectator && !self.players[i].dead {
            let (uuid, at, silent) = {
                let p = &self.players[i];
                (
                    p.profile.uuid,
                    [p.position.x, p.position.y, p.position.z],
                    p.flying || (on_ground && p.sneaking),
                )
            };
            let in_water = self.player_in_water(i);
            self.step_events(uuid, at, (dx, dz), on_ground, silent, in_water);
        }
    }

    /// Moves a player on the server's behalf: tells the client, and observers see the new
    /// state at the end of the tick like any other movement.
    pub(super) fn teleport_player(&mut self, i: usize, position: Position, rotation: Rotation) {
        let p = &mut self.players[i];
        p.position = position;
        p.rotation = rotation;
        p.supporting_block = None;
        p.fall_distance = 0.0;
        p.last_teleport_tick = Some(self.ticks);
        p.send(ViewUpdate::Teleport { position, rotation });
        if p.center != Some(p.position.chunk()) {
            p.view_dirty = true;
        }
    }

    /// A server-initiated teleport that plugins may veto or redirect ([`Event::PlayerTeleport`]),
    /// across dimensions if need be. False when it was cancelled.
    pub(super) fn teleport_evented(
        &mut self,
        i: usize,
        dim: Dimension,
        position: Position,
        rotation: Rotation,
        cause: TeleportCause,
    ) -> bool {
        let uuid = self.players[i].profile.uuid;
        let mut event = Event::PlayerTeleport {
            player: uuid,
            cause,
            from_dimension: self.players[i].dim,
            to_dimension: dim,
            from: self.players[i].position,
            to: position,
            cancelled: false,
        };
        self.fire(&mut event);
        let Event::PlayerTeleport { to, cancelled, .. } = event else {
            return false;
        };
        let Some(i) = self.player_index(uuid) else {
            return false;
        };
        if cancelled || self.players[i].closing {
            return false;
        }
        let to = clamp_position(to);
        if self.players[i].dim == dim {
            self.teleport_player(i, to, rotation);
        } else {
            self.change_dimension(i, dim, to, rotation, true);
        }
        true
    }
}

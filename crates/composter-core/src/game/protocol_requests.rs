//! Requests only a vanilla client sends (the options screen, F3+I, the command minecart editor,
//! the spectator camera) and the state broadcasts that answer them (`ServerTickRateManager`).

use composter_nbt::Tag;
use composter_world::{BlockPos, Difficulty};

use super::Game;
use super::commands::selector::Ent;
use crate::extension::{CoreApi, DamageCause};
use crate::session::{GameMode, ViewUpdate};

/// `Entity.isWithinEntityInteractionRange(aabb, 3.0)` for a spectator: the interaction range
/// (3 blocks) plus the 3 block buffer. Measured to the entity's position, not its box.
const SPECTATOR_PICK_RANGE: f64 = 6.0;
/// Height of the eyes above the feet of a standing player.
const EYE_HEIGHT: f64 = 1.62;

impl Game {
    /// The entity with the network id `id`, if it is the player itself or in its view.
    fn ent_in_view(&self, i: usize, id: i32) -> Option<Ent> {
        let player = &self.players[i];
        if player.entity_id == id {
            return Some(Ent::Player(player.profile.uuid));
        }
        if !player.visible.contains(&id) {
            return None;
        }
        if let Some(other) = self
            .players
            .iter()
            .find(|p| p.entity_id == id && !p.closing)
        {
            return Some(Ent::Player(other.profile.uuid));
        }
        if self.mobs.contains_key(&id) {
            return Some(Ent::Mob(id));
        }
        self.items.contains_key(&id).then_some(Ent::Item(id))
    }

    /// `ServerboundChangeDifficultyPacket`: only operators; a locked difficulty stays
    /// (`MinecraftServer.setDifficulty(difficulty, false)`).
    pub(super) fn request_difficulty(&mut self, i: usize, difficulty: Difficulty) {
        if !self.players[i].op || self.world.difficulty_locked {
            return;
        }
        if self.world.difficulty != difficulty {
            self.set_difficulty(difficulty);
            self.save_world_data();
        }
    }

    /// `ServerboundLockDifficultyPacket`: only operators (`MinecraftServer.setDifficultyLocked`).
    pub(super) fn request_difficulty_lock(&mut self, i: usize, locked: bool) {
        if !self.players[i].op {
            return;
        }
        self.set_difficulty_locked(locked);
    }

    /// Locks or unlocks the difficulty and tells every client.
    pub(super) fn set_difficulty_locked(&mut self, locked: bool) {
        self.world.difficulty_locked = locked;
        self.broadcast(ViewUpdate::DifficultyLocked(locked));
        self.save_world_data();
    }

    /// `ServerboundBlockEntityTagQueryPacket`: operators get the block entity's data without
    /// the `id`, `x`, `y` and `z` metadata (`saveWithoutMetadata`), or an empty answer.
    pub(super) fn query_block_tag(&mut self, i: usize, transaction_id: i32, pos: BlockPos) {
        if !self.players[i].op {
            return;
        }
        let tag = self.queried_block_tag(pos).map(|mut tag| {
            for key in ["id", "x", "y", "z"] {
                tag.0.remove(key);
            }
            Tag::Compound(tag)
        });
        self.players[i].send(ViewUpdate::TagQuery {
            transaction_id,
            tag,
        });
    }

    /// `ServerboundEntityTagQueryPacket`: operators get the data of an entity in view
    /// (`saveWithoutId`); other ids are not answered.
    pub(super) fn query_entity_tag(&mut self, i: usize, transaction_id: i32, entity_id: i32) {
        if !self.players[i].op {
            return;
        }
        let Some(mut tag) = self
            .ent_in_view(i, entity_id)
            .and_then(|entity| self.entity_nbt(entity))
        else {
            return;
        };
        tag.0.remove("id");
        self.players[i].send(ViewUpdate::TagQuery {
            transaction_id,
            tag: Some(Tag::Compound(tag)),
        });
    }

    /// `ServerboundSpectatorActionPacket`: a loaded spectator looks through an entity in reach
    /// that can be picked (items cannot).
    pub(super) fn spectator_action(&mut self, i: usize, entity_id: i32) {
        let player = &self.players[i];
        if !player.loaded
            || player.game_mode != GameMode::Spectator
            || player.entity_id == entity_id
        {
            return;
        }
        let Some(target) = self.ent_in_view(i, entity_id) else {
            return;
        };
        if matches!(target, Ent::Item(_)) {
            return;
        }
        let Some(at) = self.ent_pos(target) else {
            return;
        };
        let from = player.position;
        let (dx, dy, dz) = (at.x - from.x, at.y - (from.y + EYE_HEIGHT), at.z - from.z);
        if dx * dx + dy * dy + dz * dz >= SPECTATOR_PICK_RANGE * SPECTATOR_PICK_RANGE {
            return;
        }
        self.players[i].camera = Some(entity_id);
        self.players[i].send(ViewUpdate::Camera(Some(entity_id)));
    }

    /// Tells every client the tick rate and whether the game is frozen
    /// (`ServerTickRateManager.updateStateToClients`).
    pub(in crate::game) fn broadcast_ticking_state(&mut self) {
        let (rate, frozen) = (self.cmd.tick.rate, self.cmd.tick.frozen);
        self.broadcast(ViewUpdate::TickingState { rate, frozen });
    }

    /// Tells every client how many ticks a frozen game still runs (`updateStepTicks`).
    pub(in crate::game) fn broadcast_ticking_step(&mut self) {
        let steps = self.cmd.tick.step;
        self.broadcast(ViewUpdate::TickingStep(steps));
    }

    /// What a joining player is told about the tick manager and the difficulty lock.
    pub(super) fn send_world_state(&mut self, i: usize) {
        let (rate, frozen, steps) = (self.cmd.tick.rate, self.cmd.tick.frozen, self.cmd.tick.step);
        let locked = self.world.difficulty_locked;
        let player = &mut self.players[i];
        player.send(ViewUpdate::TickingState { rate, frozen });
        player.send(ViewUpdate::TickingStep(steps));
        if locked {
            player.send(ViewUpdate::DifficultyLocked(true));
        }
    }
}

/// The `minecraft:damage_type` a damage cause stands for.
fn damage_type_key(cause: DamageCause) -> &'static str {
    match cause {
        DamageCause::Fall => "minecraft:fall",
        DamageCause::Void => "minecraft:out_of_world",
        DamageCause::Starvation => "minecraft:starve",
        DamageCause::Drowning => "minecraft:drown",
        DamageCause::EnderPearl => "minecraft:ender_pearl",
        DamageCause::Lava => "minecraft:lava",
        DamageCause::Attack { .. } => "minecraft:player_attack",
        DamageCause::Projectile { .. } => "minecraft:arrow",
        DamageCause::Magic => "minecraft:magic",
        DamageCause::Wither => "minecraft:wither",
        DamageCause::Kill => "minecraft:generic_kill",
        DamageCause::Custom | DamageCause::Generic => "minecraft:generic",
        DamageCause::Fire => "minecraft:in_fire",
        DamageCause::OnFire => "minecraft:on_fire",
        DamageCause::Explosion => "minecraft:explosion",
        DamageCause::Lightning => "minecraft:lightning_bolt",
        DamageCause::Border => "minecraft:outside_border",
        DamageCause::FallingBlock => "minecraft:falling_block",
        DamageCause::Cramming => "minecraft:cramming",
        DamageCause::Freeze => "minecraft:freeze",
        DamageCause::SonicBoom { .. } => "minecraft:sonic_boom",
        DamageCause::Cactus => "minecraft:cactus",
        DamageCause::SweetBerryBush => "minecraft:sweet_berry_bush",
        DamageCause::HotFloor => "minecraft:hot_floor",
        DamageCause::Stalagmite => "minecraft:stalagmite",
        DamageCause::FallingStalactite => "minecraft:falling_stalactite",
    }
}

impl Game {
    /// `ServerLevel.broadcastDamageEvent` for a player that took damage: the player itself and
    /// every client that sees it learn the damage type and the entities behind it.
    pub(super) fn send_damage_event(&mut self, i: usize, cause: DamageCause) {
        let entity_id = self.players[i].entity_id;
        let entity_of = |game: &Game, uuid: uuid::Uuid| {
            game.player_index(uuid).map(|n| game.players[n].entity_id)
                .or_else(|| game.mobs.iter().find(|(_, mob)| mob.uuid == uuid).map(|(&id, _)| id))
        };
        let (cause_id, direct_id) = match cause {
            DamageCause::Attack { attacker } | DamageCause::SonicBoom { attacker } => {
                let id = entity_of(self, attacker);
                (id, id)
            }
            // The arrow itself is not tracked with the damage; only its owner is known.
            DamageCause::Projectile { shooter } => (shooter.and_then(|s| entity_of(self, s)), None),
            _ => (None, None),
        };
        let update = ViewUpdate::DamageEvent {
            entity_id,
            damage_type: if matches!(cause, DamageCause::Attack { .. })
                && cause_id.is_some_and(|id| self.mobs.contains_key(&id))
            {
                "minecraft:mob_attack"
            } else {
                damage_type_key(cause)
            },
            cause_id,
            direct_id,
            position: None,
        };
        for (n, player) in self.players.iter_mut().enumerate() {
            if n == i || player.visible.contains(&entity_id) {
                player.send(update.clone());
            }
        }
    }
}

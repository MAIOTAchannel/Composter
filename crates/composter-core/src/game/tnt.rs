//! Primed TNT (`PrimedTnt`, `TntBlock`).
//!
//! A TNT block is primed by flint and steel (or a fire charge), by a redstone signal, by
//! fire burning it away, by another explosion (short random fuse) and by a dispenser. Priming
//! removes the block and spawns the entity at the block's centre with a small sideways kick and
//! an upward speed of 0.2; it falls with gravity 0.04, drag 0.98 and bounces on the ground with
//! `(0.7, -0.5, 0.7)`; after 80 ticks (10 to 29 after an explosion) it explodes with power 4.
//! The entity is shown to Java as `minecraft:tnt` with the fuse in its entity data and to
//! Bedrock as a `minecraft:tnt` actor with fuse time and the ignited flag; both clients count
//! the fuse down themselves.
//!
//! Primed TNT persists in the entity storage (`fuse`, `explosion_power`).

use composter_world::{BlockPos, BlockState, EntityCommon, EntityData, EntityRecord};
use uuid::Uuid;

use super::explosion::{Source, Spec};
use super::phys::{Bx, collide, swept};
use super::{EntityState, Game};
use crate::session::{Position, Rotation, Velocity};

const GRAVITY: f64 = 0.04;
const AIR_DRAG: f64 = 0.98;
const SIZE: f64 = 0.98;
pub(super) const DEFAULT_FUSE: i32 = 80;
const DEFAULT_POWER: f32 = 4.0;
/// `PrimedTnt` explodes this far above its feet: `getY(0.0625)`.
const EXPLOSION_HEIGHT: f64 = SIZE * 0.0625;

/// What primes a TNT block (`TNTPrimeEvent.PrimeCause`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Prime {
    /// Burnt away by the fire block at the position.
    Fire(BlockPos),
    Redstone,
    /// Lit by the player with that index.
    Player(usize),
    Explosion,
    Projectile,
    /// Lit by the dispenser at the position.
    Dispenser(BlockPos),
}

pub(super) struct PrimedTnt {
    pub uuid: Uuid,
    pub position: Position,
    pub velocity: Velocity,
    pub fuse: i32,
    pub power: f32,
    pub on_ground: bool,
    pub synced: EntityState,
    /// Stored fields kept only to write them back (the fire ticks are not used).
    pub common: EntityCommon,
}

impl PrimedTnt {
    pub fn bbox(&self) -> Bx {
        Bx::around(self.position, SIZE, SIZE)
    }

    pub fn state(&self) -> EntityState {
        EntityState {
            position: self.position,
            rotation: Rotation::default(),
            on_ground: self.on_ground,
        }
    }

    pub fn to_record(&self) -> EntityRecord {
        EntityRecord {
            id: "minecraft:tnt".to_string(),
            uuid: self.uuid,
            position: [self.position.x, self.position.y, self.position.z],
            motion: [self.velocity.x, self.velocity.y, self.velocity.z],
            rotation: [0.0, 0.0],
            on_ground: self.on_ground,
            common: self.common.clone(),
            data: EntityData::PrimedTnt {
                fuse: self.fuse.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
                explosion_power: self.power,
            },
        }
    }
}

impl Game {
    pub(super) fn spawn_primed_tnt(&mut self, position: Position, fuse: i32) -> i32 {
        let id = self.alloc_entity_id();
        let rot = self.rng.next_f64() * std::f64::consts::TAU;
        let velocity = Velocity {
            x: -rot.sin() * 0.02,
            y: f64::from(0.2_f32),
            z: -rot.cos() * 0.02,
        };
        let tnt = PrimedTnt {
            uuid: self.rng.uuid(),
            position,
            velocity,
            fuse,
            power: DEFAULT_POWER,
            on_ground: false,
            synced: EntityState {
                position,
                rotation: Rotation::default(),
                on_ground: false,
            },
            common: EntityCommon::default(),
        };
        self.tnts.insert(id, tnt);
        if !self.entity_spawn_allowed(id) {
            self.tnts.remove(&id);
        }
        id
    }

    /// Plays `sound` for every player within earshot of `position`.
    pub(super) fn world_sound(&mut self, sound: &str, position: Position, volume: f32, pitch: f32) {
        self.world_sound_from(sound, position, 0, volume, pitch);
    }

    pub(super) fn world_sound_from(
        &mut self, sound: &str, position: Position, source: i32, volume: f32, pitch: f32,
    ) {
        let range = 16.0 * f64::from(volume.max(1.0));
        for p in &mut self.players {
            let d = (p.position.x - position.x).powi(2)
                + (p.position.y - position.y).powi(2)
                + (p.position.z - position.z).powi(2);
            if p.here && !p.closing && d <= range * range {
                p.send(crate::session::ViewUpdate::Sound {
                    source,
                    seed: 0,
                    sound: sound.to_string(),
                    position,
                    volume,
                    pitch,
                });
            }
        }
    }

    /// `Level.playSound(null, entity, sound, source, volume, pitch)`: the sound is bound to the
    /// entity (`sound_entity` on Java) and carries a random seed. `source` is the
    /// `SoundSource` ordinal (4 blocks, 6 neutral, 7 players).
    pub(super) fn entity_sound(
        &mut self,
        entity_id: i32,
        sound: &str,
        position: Position,
        source: i32,
        volume: f32,
        pitch: f32,
    ) {
        let seed = self.rng.next_u64() as i64;
        let range = 16.0 * f64::from(volume.max(1.0));
        for p in &mut self.players {
            let d = (p.position.x - position.x).powi(2)
                + (p.position.y - position.y).powi(2)
                + (p.position.z - position.z).powi(2);
            if p.here && !p.closing && d <= range * range {
                p.send(crate::session::ViewUpdate::SoundEntity {
                    sound: sound.to_string(),
                    source,
                    entity_id,
                    position,
                    volume,
                    pitch,
                    seed,
                });
            }
        }
    }

    /// `TntBlock.prime`: spawns the primed entity for the TNT block at `pos` and plays the
    /// fuse sound. The block itself is not touched (the callers remove it). False when TNT is
    /// switched off.
    pub(super) fn prime_tnt(&mut self, pos: BlockPos, cause: Prime) -> bool {
        if !self.rule(composter_world::gamerules::Rule::TntExplodes) || !self.prime_allowed(pos, cause) {
            return false;
        }
        let position = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y),
            z: f64::from(pos.z) + 0.5,
        };
        self.spawn_primed_tnt(position, DEFAULT_FUSE);
        self.world_sound("minecraft:entity.tnt.primed", position, 1.0, 1.0);
        self.game_event(
            super::sculk::GameEvent::PrimeFuse,
            [position.x, position.y, position.z],
            super::sculk::Source::none(),
        );
        true
    }

    /// `TNTPrimeEvent`: false when a plugin vetoed the priming.
    fn prime_allowed(&mut self, pos: BlockPos, cause: Prime) -> bool {
        let (name, by, block) = match cause {
            Prime::Fire(at) => ("FIRE", None, Some(at)),
            Prime::Redstone => ("REDSTONE", None, None),
            Prime::Player(i) => ("PLAYER", Some(i), None),
            Prime::Explosion => ("EXPLOSION", None, None),
            Prime::Projectile => ("PROJECTILE", None, None),
            Prime::Dispenser(at) => ("DISPENSER", None, Some(at)),
        };
        let (cancelled, _, _) = self.block_occurrence(
            "tnt_prime",
            vec![name.to_owned(), self.player_text(by)],
            pos,
            &[
                f64::from(block.map_or(0, |b| b.x)),
                f64::from(block.map_or(0, |b| b.y)),
                f64::from(block.map_or(0, |b| b.z)),
                f64::from(u8::from(block.is_some())),
            ],
            Vec::new(),
        );
        !cancelled
    }

    /// `TntBlock.wasExploded`: primed with a fuse of 10 to 29 ticks, silently.
    pub(super) fn prime_tnt_with_short_fuse(&mut self, pos: BlockPos) {
        if !self.rule(composter_world::gamerules::Rule::TntExplodes)
            || !self.prime_allowed(pos, Prime::Explosion)
        {
            return;
        }
        let position = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y),
            z: f64::from(pos.z) + 0.5,
        };
        // `PrimedTnt.getRandomShortFuse(80, random)`.
        let fuse = self.rng.below(DEFAULT_FUSE as u32 / 4) as i32 + DEFAULT_FUSE / 8;
        self.spawn_primed_tnt(position, fuse);
    }

    /// Primes the TNT block at `pos` and removes it (`level.removeBlock`). False if the block
    /// is not TNT or TNT is switched off.
    pub(super) fn ignite_tnt_block(&mut self, pos: BlockPos, cause: Prime) -> bool {
        if self.block_at(pos).and_then(composter_data::blocks::name) != Some("minecraft:tnt")
            || !self.prime_tnt(pos, cause)
        {
            return false;
        }
        self.apply_block_changes(
            &[(pos, BlockState::AIR)],
            super::blocks::ContainerFate::Drop,
        );
        true
    }

    /// `TntBlock.neighborChanged` / `onPlace`: powered TNT primes.
    pub(super) fn tnt_neighbor_changed(&mut self, pos: BlockPos) {
        if self.block_at(pos).and_then(composter_data::blocks::name) != Some("minecraft:tnt") {
            return;
        }
        if composter_blocks::redstone::has_neighbor_signal(self, pos) {
            self.ignite_tnt_block(pos, Prime::Redstone);
        }
    }

    /// `PrimedTnt.tick` for every primed TNT in a loaded chunk.
    pub(super) fn tick_tnt(&mut self) {
        let ids: Vec<i32> = self.tnts.keys().copied().collect();
        for id in ids {
            let Some(mut tnt) = self.tnts.remove(&id) else {
                continue;
            };
            if !self.chunks.is_loaded(tnt.position.chunk()) {
                self.tnts.insert(id, tnt);
                continue;
            }
            tnt.velocity.y -= GRAVITY;
            let motion = [tnt.velocity.x, tnt.velocity.y, tnt.velocity.z];
            let bx = tnt.bbox();
            let mut obstacles = Vec::new();
            self.gather_collision(&swept(&bx, motion), None, &mut obstacles);
            let moved = collide(&bx, motion, &obstacles);
            tnt.position.x += moved[0];
            tnt.position.y += moved[1];
            tnt.position.z += moved[2];
            tnt.on_ground = moved[1] != motion[1] && motion[1] < 0.0;
            if moved[0] != motion[0] {
                tnt.velocity.x = 0.0;
            }
            if moved[2] != motion[2] {
                tnt.velocity.z = 0.0;
            }
            if moved[1] != motion[1] {
                tnt.velocity.y = 0.0;
            }
            tnt.velocity.x *= AIR_DRAG;
            tnt.velocity.y *= AIR_DRAG;
            tnt.velocity.z *= AIR_DRAG;
            if tnt.on_ground {
                tnt.velocity.x *= 0.7;
                tnt.velocity.y *= -0.5;
                tnt.velocity.z *= 0.7;
            }
            tnt.fuse -= 1;
            if tnt.position.y < f64::from(composter_world::WORLD_MIN_Y) - 64.0 {
                continue;
            }
            if tnt.fuse <= 0 {
                self.announce_removal(
                    id,
                    "EXPLODE",
                    Some(super::entity_events::Gone {
                        type_name: "minecraft:tnt",
                        uuid: tnt.uuid,
                        position: tnt.position,
                        velocity: tnt.velocity,
                    }),
                );
                self.explode_tnt(&tnt);
            } else {
                self.tnts.insert(id, tnt);
            }
        }
    }

    fn explode_tnt(&mut self, tnt: &PrimedTnt) {
        if !self.rule(composter_world::gamerules::Rule::TntExplodes) {
            return;
        }
        self.explosion_cause = Some("minecraft:tnt");
        self.explode(Spec {
            center: [
                tnt.position.x,
                tnt.position.y + EXPLOSION_HEIGHT,
                tnt.position.z,
            ],
            radius: tnt.power,
            fire: false,
            interaction: self.destroy_interaction(composter_world::gamerules::Rule::TntExplosionDropDecay),
            source: Source {
                mob: None,
                entity: true,
            },
        });
        self.explosion_cause = None;
    }

    /// Brings stored primed TNT back with a fresh entity id and its saved UUID.
    pub(super) fn restore_tnt(&mut self, record: EntityRecord) -> Option<i32> {
        let EntityData::PrimedTnt {
            fuse,
            explosion_power,
        } = record.data
        else {
            return None;
        };
        let position = Position {
            x: record.position[0],
            y: record.position[1],
            z: record.position[2],
        };
        let id = self.alloc_entity_id();
        self.tnts.insert(
            id,
            PrimedTnt {
                uuid: record.uuid,
                position,
                velocity: Velocity {
                    x: record.motion[0],
                    y: record.motion[1],
                    z: record.motion[2],
                },
                fuse: i32::from(fuse),
                power: if explosion_power.is_finite() {
                    explosion_power.clamp(0.0, 128.0)
                } else {
                    DEFAULT_POWER
                },
                on_ground: record.on_ground,
                synced: EntityState {
                    position,
                    rotation: Rotation::default(),
                    on_ground: record.on_ground,
                },
                common: record.common,
            },
        );
        Some(id)
    }
}

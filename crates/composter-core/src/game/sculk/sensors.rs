//! Sculk sensors, calibrated sculk sensors and sculk shriekers.
//!
//! * A **sculk sensor** (`SculkSensorBlock`) is `inactive` until it takes a vibration, then
//!   `active` for 30 ticks (10 for the calibrated one) with `power` from the distance
//!   (`15 - floor(15 / radius * distance)`, at least 1), then `cooldown` for 10 ticks. The
//!   vibration also resonates through adjacent `#vibration_resonators` (amethyst) and sounds
//!   `sculk_sensor_tendrils_clicking`, which shriekers and wardens hear. Its comparator output is
//!   the frequency of the last vibration while active. It powers redstone like a weak source on
//!   every side and strongly the block below; the calibrated one gives no power into the face it
//!   faces and only hears the frequency set by the signal entering its back.
//! * A **sculk shrieker** (`SculkShriekerBlock`) shrieks when it hears a player's sensor click
//!   (or a player stepping on it): `shrieking` for 90 ticks, a `shriek` event and the level event
//!   3007. With `can_summon` (placed by world generation, or natural spread in generated worlds),
//!   survival difficulty and `spawn_wardens`, the nearby players' warning level goes up (each at
//!   most every 200 ticks, see `mobs/warden.rs`); when the shriek ends it sounds
//!   the warning of that level, darkens players within 40 blocks and, at level 4, summons a warden.

use composter_world::{BlockPos, BlockState, Difficulty, EffectInstance};

use super::events::{GameEvent, Source};
use super::vibration::{Actor, redstone_strength};
use super::{Listener, UserKind};
use crate::game::Game;
use crate::game::blocks::ContainerFate;
use crate::game::effects::{Target, ids};
use crate::game::fluids::{property, with_property};
use crate::session::{GameMode, ViewUpdate};

pub(in crate::game) const SENSOR: &str = "minecraft:sculk_sensor";
pub(in crate::game) const CALIBRATED: &str = "minecraft:calibrated_sculk_sensor";
pub(in crate::game) const SHRIEKER: &str = "minecraft:sculk_shrieker";

/// `SculkSensorBlock.ACTIVE_TICKS` / `CalibratedSculkSensorBlock.getActiveTicks`.
const ACTIVE_TICKS: u64 = 30;
const CALIBRATED_ACTIVE_TICKS: u64 = 10;
const COOLDOWN_TICKS: u64 = 10;
const SHRIEKING_TICKS: u64 = 90;
const DARKNESS_RADIUS: f64 = 40.0;
/// `NoteBlock.getPitchFromNote` of `RESONANCE_PITCH_BEND`'s tone map.
const RESONANCE_TONES: [i32; 16] = [0, 0, 2, 4, 6, 7, 9, 10, 12, 14, 15, 18, 19, 21, 22, 24];

pub(in crate::game) fn is_sensor(state: BlockState) -> bool {
    matches!(composter_data::blocks::name(state), Some(SENSOR | CALIBRATED))
}

fn phase(state: BlockState) -> &'static str {
    property(state, "sculk_sensor_phase").unwrap_or("inactive")
}

fn flag(state: BlockState, key: &str) -> bool {
    property(state, key) == Some("true")
}

fn horizontal(state: BlockState) -> composter_world::Face {
    match property(state, "facing") {
        Some("south") => composter_world::Face::South,
        Some("west") => composter_world::Face::West,
        Some("east") => composter_world::Face::East,
        _ => composter_world::Face::North,
    }
}

fn opposite(face: composter_world::Face) -> composter_world::Face {
    use composter_world::Face::*;
    match face {
        Down => Up,
        Up => Down,
        North => South,
        South => North,
        West => East,
        East => West,
    }
}

impl Game {
    /// `getAnalogOutputSignal` of a sensor: the last frequency while it is active.
    pub(in crate::game) fn sculk_analog_output(&self, pos: BlockPos) -> Option<u8> {
        let state = self.block_at(pos).filter(|s| is_sensor(*s))?;
        Some(if phase(state) == "active" {
            self.chunks
                .sculk
                .nodes
                .get(&pos)
                .map_or(0, |n| n.last_frequency)
        } else {
            0
        })
    }

    /// `SculkSensorBlockEntity.VibrationUser.canReceiveVibration` and the shrieker's.
    pub(super) fn block_can_receive_vibration(
        &self,
        own: BlockPos,
        kind: UserKind,
        pos: BlockPos,
        event: GameEvent,
        source: &Source,
    ) -> bool {
        let Some(state) = self.block_at(own) else {
            return false;
        };
        match kind {
            UserKind::Shrieker => !flag(state, "shrieking") && self.shrieker_player(source).is_some(),
            UserKind::Sensor | UserKind::Calibrated => {
                if kind == UserKind::Calibrated {
                    // The signal entering the back picks the one frequency it listens to.
                    let back = opposite(horizontal(state));
                    let wanted = composter_blocks::redstone::signal_from(self, own, back);
                    if wanted != 0 && event.frequency() != wanted {
                        return false;
                    }
                }
                if pos == own && matches!(event, GameEvent::BlockDestroy | GameEvent::BlockPlace) {
                    return false;
                }
                event.frequency() != 0 && phase(state) == "inactive"
            }
            UserKind::Warden => false,
        }
    }

    /// `SculkShriekerBlockEntity.tryGetPlayer`: the player that caused the event, directly or
    /// as the owner of a projectile.
    fn shrieker_player(&self, source: &Source) -> Option<usize> {
        [source.entity, source.projectile_owner]
            .into_iter()
            .flatten()
            .find_map(|uuid| match self.actor(uuid) {
                Some(Actor::Player(i)) => Some(i),
                _ => None,
            })
    }

    /// `onReceiveVibration` of the block listeners.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn block_receive_vibration(
        &mut self,
        own: BlockPos,
        kind: UserKind,
        _origin: BlockPos,
        event: GameEvent,
        entity: Option<Actor>,
        owner: Option<Actor>,
        distance: f32,
    ) {
        let Some(state) = self.block_at(own) else {
            return;
        };
        match kind {
            UserKind::Shrieker => {
                let player = [owner, entity].into_iter().flatten().find_map(|a| match a {
                    Actor::Player(i) => Some(i),
                    _ => None,
                });
                if let Some(i) = player {
                    self.shrieker_try_shriek(own, i);
                }
            }
            UserKind::Sensor | UserKind::Calibrated => {
                if phase(state) != "inactive" {
                    return;
                }
                let frequency = event.frequency();
                self.chunks.sculk.nodes.entry(own).or_default().last_frequency = frequency;
                let power = redstone_strength(distance, kind.radius());
                let source = entity.and_then(|a| self.actor_uuid(a));
                self.sensor_activate(own, state, source, power, frequency);
            }
            UserKind::Warden => {}
        }
    }

    fn actor_uuid(&self, actor: Actor) -> Option<uuid::Uuid> {
        match actor {
            Actor::Player(i) => self.players.get(i).map(|p| p.profile.uuid),
            Actor::Mob(id) => self.mobs.get(&id).map(|m| m.uuid),
        }
    }

    /// `SculkSensorBlock.activate`.
    pub(in crate::game) fn sensor_activate(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        source: Option<uuid::Uuid>,
        power: u8,
        frequency: u8,
    ) {
        let active = with_property(state, "sculk_sensor_phase", "active")
            .and_then(|s| with_property(s, "power", &power.to_string()));
        let Some(active) = active else {
            return;
        };
        self.apply_block_changes(&[(pos, active)], ContainerFate::Drop);
        let ticks = if composter_data::blocks::name(state) == Some(CALIBRATED) {
            CALIBRATED_ACTIVE_TICKS
        } else {
            ACTIVE_TICKS
        };
        self.schedule_circuit_tick(pos, ticks);
        self.sensor_update_neighbours(pos);
        self.sensor_resonate(source, pos, frequency);
        self.game_event(
            GameEvent::SculkSensorTendrilsClicking,
            block_centre(pos),
            Source {
                entity: source,
                ..Source::none()
            },
        );
        if !flag(state, "waterlogged") {
            let pitch = self.rng.next_f32() * 0.2 + 0.8;
            self.block_sound(pos, "block.sculk_sensor.clicking", 1.0, pitch, None);
        }
    }

    /// `SculkSensorBlock.updateNeighbours`: the neighbours of the sensor and of the block below.
    fn sensor_update_neighbours(&mut self, pos: BlockPos) {
        self.notify_circuits(pos);
        self.notify_circuits(BlockPos::new(pos.x, pos.y - 1, pos.z));
    }

    /// `SculkSensorBlock.tryResonateVibration`: amethyst blocks next to the sensor repeat the
    /// frequency as a `resonate_n` event and chime at a pitch from the note table.
    fn sensor_resonate(&mut self, source: Option<uuid::Uuid>, pos: BlockPos, frequency: u8) {
        use composter_world::Face::*;
        for face in [Down, Up, North, South, West, East] {
            let at = face.offset(pos);
            let Some(state) = self.block_at(at) else {
                continue;
            };
            if !composter_data::tags::block_has_tag(state, "vibration_resonators") {
                continue;
            }
            self.game_event(
                GameEvent::resonance(frequency),
                block_centre(at),
                Source {
                    entity: source,
                    state: Some(state),
                    projectile_owner: None,
                },
            );
            let note = RESONANCE_TONES[usize::from(frequency.min(15))];
            let pitch = 2.0_f32.powf((note - 12) as f32 / 12.0);
            self.block_sound(at, "block.amethyst_block.resonate", 1.0, pitch, None);
        }
    }

    /// `SculkSensorBlock.deactivate`: cooldown, no power.
    fn sensor_deactivate(&mut self, pos: BlockPos, state: BlockState) {
        let cooldown = with_property(state, "sculk_sensor_phase", "cooldown")
            .and_then(|s| with_property(s, "power", "0"));
        let Some(cooldown) = cooldown else {
            return;
        };
        self.apply_block_changes(&[(pos, cooldown)], ContainerFate::Drop);
        self.schedule_circuit_tick(pos, COOLDOWN_TICKS);
        self.sensor_update_neighbours(pos);
    }

    /// The scheduled tick of a sensor, shrieker or catalyst block.
    pub(in crate::game) fn sculk_block_tick(&mut self, pos: BlockPos, state: BlockState) {
        match composter_data::blocks::name(state) {
            Some(SENSOR | CALIBRATED) => match phase(state) {
                "active" => self.sensor_deactivate(pos, state),
                "cooldown" => {
                    if let Some(next) = with_property(state, "sculk_sensor_phase", "inactive") {
                        self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
                    }
                    if !flag(state, "waterlogged") {
                        let pitch = self.rng.next_f32() * 0.2 + 0.8;
                        self.block_sound(pos, "block.sculk_sensor.clicking_stop", 1.0, pitch, None);
                    }
                }
                _ => {}
            },
            Some(SHRIEKER) => {
                if flag(state, "shrieking")
                    && let Some(next) = with_property(state, "shrieking", "false")
                {
                    self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
                    self.shrieker_try_respond(pos, next);
                }
            }
            Some("minecraft:sculk_catalyst") => {
                if flag(state, "bloom")
                    && let Some(next) = with_property(state, "bloom", "false")
                {
                    self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
                }
            }
            _ => {}
        }
    }

    /// `SculkSensorBlock.stepOn`: an entity walking on an inactive sensor sets it off at once.
    /// Wardens do not trigger it.
    pub(in crate::game) fn sculk_step_on(&mut self, pos: BlockPos, uuid: uuid::Uuid, at: [f64; 3]) {
        let Some(state) = self.block_at(pos) else {
            return;
        };
        match composter_data::blocks::name(state) {
            Some(kind @ (SENSOR | CALIBRATED)) => {
                if phase(state) != "inactive" || self.mob_is_warden(uuid) {
                    return;
                }
                let user = if kind == CALIBRATED {
                    UserKind::Calibrated
                } else {
                    UserKind::Sensor
                };
                let source = Source::entity(uuid);
                if self.block_can_receive_vibration(pos, user, pos, GameEvent::Step, &source) {
                    let info = super::vibration::VibrationInfo {
                        event: GameEvent::Step,
                        distance: ((at[0] - f64::from(pos.x) - 0.5).powi(2)
                            + (at[1] - f64::from(pos.y) - 0.5).powi(2)
                            + (at[2] - f64::from(pos.z) - 0.5).powi(2))
                        .sqrt() as f32,
                        pos: at,
                        entity: Some(uuid),
                        projectile_owner: None,
                    };
                    let tick = self.chunks.tick;
                    if let Some(data) = self.vibration_data_mut(Listener::Block(pos, user)) {
                        data.add_candidate(info, tick);
                    }
                }
            }
            Some(SHRIEKER) => {
                if let Some(Actor::Player(i)) = self.actor(uuid) {
                    self.shrieker_try_shriek(pos, i);
                }
            }
            _ => {}
        }
    }

    fn mob_is_warden(&self, uuid: uuid::Uuid) -> bool {
        matches!(self.actor(uuid), Some(Actor::Mob(id)) if self.mobs[&id].warden.is_some())
    }

    /// `SculkShriekerBlockEntity.canRespond`.
    fn shrieker_can_respond(&self, state: BlockState) -> bool {
        flag(state, "can_summon")
            && self.world.difficulty != Difficulty::Peaceful
            && self.rule(composter_world::gamerules::Rule::SpawnWardens)
    }

    /// `SculkShriekerBlockEntity.tryShriek`.
    pub(in crate::game) fn shrieker_try_shriek(&mut self, pos: BlockPos, player: usize) {
        let Some(state) = self.block_at(pos).filter(|s| composter_data::blocks::name(*s) == Some(SHRIEKER))
        else {
            return;
        };
        if flag(state, "shrieking") || player >= self.players.len() {
            return;
        }
        self.chunks.sculk.nodes.entry(pos).or_default().warning_level = 0;
        if !self.shrieker_can_respond(state) {
            self.shrieker_shriek(pos, state, player);
            return;
        }
        if let Some(level) = self.warden_try_warn(pos, player) {
            self.chunks.sculk.nodes.entry(pos).or_default().warning_level = level;
            self.shrieker_shriek(pos, state, player);
        }
    }

    /// `SculkShriekerBlockEntity.shriek`.
    fn shrieker_shriek(&mut self, pos: BlockPos, state: BlockState, player: usize) {
        if let Some(next) = with_property(state, "shrieking", "true") {
            self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
        }
        self.schedule_circuit_tick(pos, SHRIEKING_TICKS);
        let chunk = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::LevelEvent {
                    kind: LEVEL_EVENT_SHRIEK,
                    pos,
                    data: 0,
                });
            }
        }
        let uuid = self.players[player].profile.uuid;
        self.game_event(GameEvent::Shriek, block_centre(pos), Source::entity(uuid));
    }

    /// `SculkShriekerBlockEntity.tryRespond` (the end of the shriek, or the block removed while
    /// it shrieks).
    pub(in crate::game) fn shrieker_try_respond(&mut self, pos: BlockPos, state: BlockState) {
        let level = self
            .chunks
            .sculk
            .nodes
            .get(&pos)
            .map_or(0, |n| n.warning_level);
        if !self.shrieker_can_respond(state) || level <= 0 {
            return;
        }
        if !self.shrieker_summon_warden(pos, level) {
            self.shrieker_reply_sound(pos, level);
        }
        self.apply_darkness_around(block_centre(pos), None, DARKNESS_RADIUS);
    }

    /// `playWardenReplySound`: a sound up to ten blocks from the shrieker in each axis.
    fn shrieker_reply_sound(&mut self, pos: BlockPos, level: i32) {
        let sound = match level {
            1 => "entity.warden.nearby_close",
            2 => "entity.warden.nearby_closer",
            3 => "entity.warden.nearby_closest",
            4 => "entity.warden.listening_angry",
            _ => return,
        };
        let at = crate::session::Position {
            x: f64::from(pos.x + self.rng.below(21) as i32 - 10),
            y: f64::from(pos.y + self.rng.below(21) as i32 - 10),
            z: f64::from(pos.z + self.rng.below(21) as i32 - 10),
        };
        self.emit_sound(&format!("minecraft:{sound}"), at, 5.0, 1.0);
    }

    /// `trySummonWarden`: from warning level 4, `SpawnUtil.trySpawnMob` within 5 blocks
    /// horizontally and 6 vertically, 20 attempts.
    fn shrieker_summon_warden(&mut self, pos: BlockPos, level: i32) -> bool {
        level >= 4 && self.spawn_warden_near(pos, 20, 5, 6).is_some()
    }

    /// `Warden.applyDarknessAround` / `MobEffectUtil.addEffectToPlayersAround`: darkness for 260
    /// ticks to survival and adventure players within `radius` who do not have it, or have it
    /// ending within 200 ticks.
    pub(in crate::game) fn apply_darkness_around(
        &mut self,
        at: [f64; 3],
        source: Option<i32>,
        radius: f64,
    ) {
        let targets: Vec<usize> = self
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.dim == self.dim
                    && !p.closing
                    && p.loaded
                    && matches!(p.game_mode, GameMode::Survival | GameMode::Adventure)
                    && (p.position.x - at[0]).powi(2)
                        + (p.position.y - at[1]).powi(2)
                        + (p.position.z - at[2]).powi(2)
                        < radius * radius
                    && p.effects
                        .iter()
                        .find(|e| e.effect == ids::DARKNESS)
                        .is_none_or(|e| (0..=199).contains(&e.duration))
            })
            .map(|(i, _)| i)
            .collect();
        let _ = source;
        for i in targets {
            let mut darkness = EffectInstance::new(ids::DARKNESS, 260, 0);
            darkness.show_particles = false;
            darkness.show_icon = false;
            self.add_effect(Target::Player(i), darkness);
        }
    }
}

/// `LevelEvent.PARTICLES_SHRIEK` (the shrieker's particles and sound).
pub(in crate::game) const LEVEL_EVENT_SHRIEK: i32 = 3007;
/// `LevelEvent.PARTICLES_SCULK_CHARGE`.
pub(in crate::game) const LEVEL_EVENT_SCULK_CHARGE: i32 = 3006;

pub(in crate::game) fn block_centre(pos: BlockPos) -> [f64; 3] {
    [
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    ]
}

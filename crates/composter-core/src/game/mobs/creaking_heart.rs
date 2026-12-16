//! The creaking heart (`CreakingHeartBlock`, `CreakingHeartBlockEntity`) and the link to its
//! creaking.
//!
//! * The block has `creaking_heart_state`: `uprooted` without logs of its axis on both ends,
//!   otherwise `awake` while the creaking is active (night) and `dormant` by day.
//! * Every 20 to 24 ticks an awake heart without a creaking, with a player within 32 blocks and a
//!   difficulty above peaceful, spawns its protector (5 attempts within 16 by 8 blocks, on top of
//!   a collider). The creaking remembers the heart in `home_pos`; the heart saves the creaking's
//!   UUID in `creaking`.
//! * The link ends (the creaking is torn down) when the heart goes away, when it becomes day and
//!   the creaking is not persistent, when it is more than 34 blocks away or when a player is stuck
//!   in it.
//! * A heart-bound creaking cannot lose health. A hit by a player makes the heart spread 2 to 3
//!   resin clumps over the pale oak logs around it (`creakingHurt`).
//!
//! * Every heart ticks `ticker` (20 to 24 ticks between updates, `ticker-- < 0`), keeps the
//!   comparator output (15 next to the creaking down to 0 at 32 blocks, 0 uprooted), runs the 100
//!   tick `emitter` after a hit (trail particles, `creaking_heart.hurt` every 10 ticks) and gives
//!   a natural heart's experience (20 to 24) to the player that breaks it.
//! * A heart broken by a player kills its creaking with the tear down animation
//!   (`IS_TEARING_DOWN`, 45 ticks, then crumble particles); a heart that only goes away tears it
//!   down at once.
//!
//! Not modelled: the explosion path of `removeProtector` (a heart blown up tears the creaking
//! down at once and gives no experience).

use composter_data::{blocks, tags};
use composter_nbt::Tag;
use composter_world::{BlockEntity, BlockPos, Difficulty};
use uuid::Uuid;

use super::pets::{uuid_from_ints, uuid_to_ints};
use super::species::dist2;
use crate::game::Game;
use crate::game::fluids::{property, with_property};
use crate::session::{EntityStatus, Position, ViewUpdate};

const PLAYER_RANGE: f64 = 32.0;
const TOO_FAR: f64 = 34.0;
const SPAWN_XZ: i32 = 16;
const SPAWN_Y: i32 = 8;
const ATTEMPTS: u32 = 5;
/// `TICKS_GRACE_PERIOD`.
const GRACE_TICKS: u64 = 30;
/// `creaking_heart_state` values.
const UPROOTED: &str = "uprooted";
const DORMANT: &str = "dormant";
const AWAKE: &str = "awake";

/// The runtime state of one `CreakingHeartBlockEntity` (not saved).
#[derive(Clone, Debug, Default)]
pub(in crate::game) struct Heart {
    ticks_existed: u64,
    ticker: i32,
    emitter: i32,
    target: Option<[f64; 3]>,
    output: u8,
}

pub(in crate::game) fn varint(out: &mut Vec<u8>, value: i32) {
    let mut v = value as u32;
    loop {
        if v & !0x7f == 0 {
            out.push(v as u8);
            return;
        }
        out.push((v & 0x7f) as u8 | 0x80);
        v >>= 7;
    }
}

fn is_heart(state: composter_world::BlockState) -> bool {
    blocks::name(state) == Some("minecraft:creaking_heart")
}

fn is_pale_log(state: composter_world::BlockState) -> bool {
    tags::block_has_tag(state, "pale_oak_logs")
}

impl super::Mob {
    /// The heart a creaking is bound to (`home_pos`).
    pub(in crate::game) fn home_pos(&self) -> Option<BlockPos> {
        if self.name != "minecraft:creaking" {
            return None;
        }
        match self.common.extra.get("home_pos") {
            Some(Tag::IntArray(v)) if v.len() == 3 => Some(BlockPos::new(v[0], v[1], v[2])),
            _ => None,
        }
    }
}

impl Game {
    /// `CreakingHeartBlock.hasRequiredLogs`.
    fn heart_has_logs(&self, state: composter_world::BlockState, pos: BlockPos) -> bool {
        let axis = property(state, "axis").unwrap_or("y");
        let (a, b) = match axis {
            "x" => ((1, 0, 0), (-1, 0, 0)),
            "z" => ((0, 0, 1), (0, 0, -1)),
            _ => ((0, 1, 0), (0, -1, 0)),
        };
        [a, b].into_iter().all(|(dx, dy, dz)| {
            self.block_at(BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz)).is_some_and(|n| {
                is_pale_log(n) && property(n, "axis").unwrap_or("y") == axis
            })
        })
    }

    /// `EnvironmentAttributes.CREAKING_ACTIVE` of the overworld: at night.
    fn creaking_active_now(&self) -> bool {
        (12542..23460).contains(&(self.world.time_of_day % 24000))
    }

    /// The mob with this UUID.
    fn creaking_by_uuid(&self, uuid: Uuid) -> Option<i32> {
        self.mobs.iter().find(|(_, m)| m.uuid == uuid && m.alive()).map(|(id, _)| *id)
    }

    fn heart_creaking(&self, pos: BlockPos) -> Option<i32> {
        let Some(BlockEntity::CreakingHeart(h)) = self.chunks.entity(pos) else {
            return None;
        };
        let uuid = uuid_from_ints(Some(&Tag::IntArray(h.creaking?.to_vec())))?;
        self.creaking_by_uuid(uuid)
    }

    /// `CreakingHeartBlockEntity.isProtector` for the creaking `id`.
    pub(in crate::game) fn heart_protects(&self, id: i32) -> bool {
        let Some(home) = self.mobs.get(&id).and_then(|m| m.home_pos()) else {
            return true;
        };
        self.heart_creaking(home) == Some(id)
    }

    /// `removeProtector(null)`: the creaking is torn down.
    pub(in crate::game) fn heart_remove_protector(&mut self, pos: BlockPos) {
        if let Some(id) = self.heart_creaking(pos) {
            self.creaking_tear_down(id);
        }
        if let Some(BlockEntity::CreakingHeart(h)) = self.chunks.entity_mut(pos) {
            h.creaking = None;
        }
    }

    /// `Creaking.tearDown`: the creaking crumbles and is removed.
    pub(in crate::game) fn creaking_tear_down(&mut self, id: i32) {
        if let Some(m) = self.mobs.remove(&id) {
            self.world_sound("entity.creaking.death", m.position, 1.0, 1.0);
        }
    }

    /// `CreakingHeartBlockEntity.removeProtector` for a heart whose block was removed: the
    /// creaking with this UUID goes away.
    pub(in crate::game) fn heart_removed(&mut self, creaking: Option<[i32; 4]>) {
        let Some(ints) = creaking else {
            return;
        };
        if let Some(uuid) = uuid_from_ints(Some(&Tag::IntArray(ints.to_vec())))
            && let Some(id) = self.creaking_by_uuid(uuid)
        {
            self.creaking_tear_down(id);
        }
    }

    /// `Creaking.hurtServer` for a heart-bound creaking: it takes no damage; a hit by a player
    /// makes the heart spread resin.
    pub(in crate::game) fn heart_bound_hurt(&mut self, id: i32, by_player: bool) -> bool {
        let Some(home) = self.mobs.get(&id).and_then(|m| m.home_pos()) else {
            return false;
        };
        if self.ticks.saturating_sub(self.mobs[&id].hurt_at) < 8 && self.mobs[&id].hurt_at != 0 {
            return true;
        }
        self.mobs.get_mut(&id).unwrap().hurt_at = self.ticks;
        self.mob_status(id, EntityStatus::Event(66));
        if self.heart_creaking(home) == Some(id) {
            if by_player {
                self.heart_hurt(home);
            }
            let at = self.mobs[&id].position;
            self.world_sound("entity.creaking.sway", at, 1.0, 1.0);
        }
        true
    }

    /// `spreadResin`: a breadth first search over the pale oak logs around the heart (depth 2, at
    /// most 64 blocks) that puts a resin clump on the first free face.
    pub(in crate::game) fn heart_spread_resin(&mut self, start: BlockPos) -> Option<BlockPos> {
        const DIRS: [(&str, (i32, i32, i32)); 6] = [
            ("down", (0, -1, 0)),
            ("up", (0, 1, 0)),
            ("north", (0, 0, -1)),
            ("south", (0, 0, 1)),
            ("west", (-1, 0, 0)),
            ("east", (1, 0, 0)),
        ];
        let mut seen = vec![start];
        let mut frontier = vec![start];
        for depth in 0..=2 {
            let mut next = Vec::new();
            for pos in &frontier {
                let log = self.block_at(*pos).is_some_and(is_pale_log);
                let mut dirs = DIRS;
                for i in (1..6).rev() {
                    dirs.swap(i, self.rng.below(i as u32 + 1) as usize);
                }
                for (name, (dx, dy, dz)) in dirs {
                    let n = BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz);
                    let state = self.block_at(n)?;
                    if log {
                        let opposite = match name {
                            "down" => "up",
                            "up" => "down",
                            "north" => "south",
                            "south" => "north",
                            "west" => "east",
                            _ => "west",
                        };
                        if blocks::is_air(state) {
                            let clump = blocks::default_state("minecraft:resin_clump")?;
                            if let Some(s) = with_property(clump, opposite, "true") {
                                self.set_block(n, s);
                                return Some(n);
                            }
                        } else if blocks::name(state) == Some("minecraft:water")
                            && property(state, "level") == Some("0")
                        {
                            let clump = blocks::default_state("minecraft:resin_clump")?;
                            if let Some(s) = with_property(clump, "waterlogged", "true")
                                .and_then(|s| with_property(s, opposite, "true"))
                            {
                                self.set_block(n, s);
                                return Some(n);
                            }
                        } else if blocks::name(state) == Some("minecraft:resin_clump")
                            && property(state, opposite) != Some("true")
                            && let Some(s) = with_property(state, opposite, "true")
                        {
                            self.set_block(n, s);
                            return Some(n);
                        }
                    }
                    if is_pale_log(state) && depth < 2 && !seen.contains(&n) && seen.len() < 64 {
                        seen.push(n);
                        next.push(n);
                    }
                }
            }
            frontier = next;
        }
        None
    }

    /// `CreakingHeartBlockEntity.serverTick` of every creaking heart.
    pub(in crate::game) fn tick_creaking_hearts(&mut self) {
        let active: Vec<BlockPos> = self.chunks.tickers.iter().copied().collect();
        for pos in active {
            let Some(BlockEntity::CreakingHeart(_)) = self.chunks.entity(pos) else {
                continue;
            };
            if self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            let Some(state) = self.block_at(pos).filter(|s| is_heart(*s)) else {
                // The block went away: the creaking with it.
                let creaking = match self.chunks.entity(pos) {
                    Some(BlockEntity::CreakingHeart(h)) => h.creaking,
                    _ => None,
                };
                self.heart_removed(creaking);
                self.chunks.tickers.remove(&pos);
                self.hearts.remove(&pos);
                continue;
            };
            let mut rt = self.hearts.remove(&pos).unwrap_or_default();
            self.heart_tick(pos, state, &mut rt);
            self.hearts.insert(pos, rt);
        }
    }

    /// `getCreakingProtector`: a linked creaking that is gone for 30 ticks clears the link.
    fn heart_protector(&mut self, pos: BlockPos, rt: &Heart) -> Option<i32> {
        let linked = match self.chunks.entity(pos) {
            Some(BlockEntity::CreakingHeart(h)) => h.creaking.is_some(),
            _ => false,
        };
        if !linked {
            return None;
        }
        let found = self.heart_creaking(pos);
        if found.is_none()
            && rt.ticks_existed >= GRACE_TICKS
            && let Some(BlockEntity::CreakingHeart(h)) = self.chunks.entity_mut(pos)
        {
            h.creaking = None;
        }
        found
    }

    /// `computeAnalogOutputSignal`: 15 next to the heart down to 0 at 32 blocks.
    fn heart_compute_signal(&self, pos: BlockPos, protector: Option<i32>) -> u8 {
        let Some(id) = protector else {
            return 0;
        };
        let heart = Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y), z: f64::from(pos.z) + 0.5 };
        let distance = dist2(self.mobs[&id].position, heart).sqrt();
        15 - ((distance.clamp(0.0, 32.0) / 32.0 * 15.0).floor() as u8)
    }

    /// `CreakingHeartBlock.getAnalogOutputSignal`.
    pub(in crate::game) fn heart_analog_output(&self, pos: BlockPos) -> u8 {
        let uprooted = self
            .block_at(pos)
            .is_none_or(|s| property(s, "creaking_heart_state") == Some(UPROOTED));
        if uprooted {
            return 0;
        }
        self.hearts.get(&pos).map_or(0, |h| h.output)
    }

    fn heart_tick(&mut self, pos: BlockPos, state: composter_world::BlockState, rt: &mut Heart) {
        rt.ticks_existed += 1;
        let protector = self.heart_protector(pos, rt);
        let signal = self.heart_compute_signal(pos, protector);
        if rt.output != signal {
            rt.output = signal;
            self.notify_circuits(pos);
        }
        if rt.emitter > 0 {
            if rt.emitter > 50 {
                self.heart_emit(pos, protector, 1, true);
                self.heart_emit(pos, protector, 1, false);
            }
            if rt.emitter % 10 == 0 && rt.target.is_some() {
                if let Some(id) = protector {
                    rt.target = Some(self.mob_centre(id));
                }
                let target = rt.target.expect("checked");
                let heart = [f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5];
                let progress = f64::from(0.2_f32 + 0.8 * (100 - rt.emitter) as f32 / 100.0);
                let sound_at = BlockPos::new(
                    ((heart[0] - target[0]) * progress + target[0]).floor() as i32,
                    ((heart[1] - target[1]) * progress + target[1]).floor() as i32,
                    ((heart[2] - target[2]) * progress + target[2]).floor() as i32,
                );
                let volume = rt.emitter as f32 / 2.0 / 100.0 + 0.5;
                self.block_sound(sound_at, "block.creaking_heart.hurt", volume, 1.0, None);
            }
            rt.emitter -= 1;
        }
        let due = rt.ticker < 0;
        rt.ticker -= 1;
        if !due {
            return;
        }
        rt.ticker = 20 + self.rng.below(5) as i32;
        self.heart_update(pos, state, protector);
    }

    /// The centre of a mob's box.
    fn mob_centre(&self, id: i32) -> [f64; 3] {
        let b = self.mobs[&id].bbox();
        [(b.min[0] + b.max[0]) / 2.0, (b.min[1] + b.max[1]) / 2.0, (b.min[2] + b.max[2]) / 2.0]
    }

    /// `emitParticles`: trail particles between the creaking and the heart.
    fn heart_emit(&mut self, pos: BlockPos, protector: Option<i32>, count: u32, towards_creaking: bool) {
        let Some(id) = protector else {
            return;
        };
        let color: i32 = if towards_creaking { 16_545_810 } else { 6_250_335 };
        let b = self.mobs[&id].bbox();
        for _ in 0..count {
            let mut source = [0.0; 3];
            for (axis, s) in source.iter_mut().enumerate() {
                *s = b.min[axis] + self.rng.next_f64() * (b.max[axis] - b.min[axis]);
            }
            let mut destination = [
                f64::from(pos.x) + self.rng.next_f64(),
                f64::from(pos.y) + self.rng.next_f64(),
                f64::from(pos.z) + self.rng.next_f64(),
            ];
            if towards_creaking {
                std::mem::swap(&mut source, &mut destination);
            }
            let mut options = Vec::new();
            for d in destination {
                options.extend_from_slice(&d.to_be_bytes());
            }
            options.extend_from_slice(&color.to_be_bytes());
            varint(&mut options, self.rng.below(40) as i32 + 10);
            self.broadcast_particle(
                "trail",
                Position { x: source[0], y: source[1], z: source[2] },
                [0.0; 3],
                0.0,
                1,
                options,
            );
        }
    }

    /// Sends a particle to every player that has the chunk loaded, ignoring the distance limit.
    pub(in crate::game) fn broadcast_particle(
        &mut self,
        name: &str,
        position: Position,
        delta: [f32; 3],
        speed: f32,
        count: i32,
        options: Vec<u8>,
    ) {
        let Some(particle) = composter_data::particles::find(name) else {
            return;
        };
        let chunk = position.chunk();
        for p in &mut self.players {
            if p.here && !p.closing && p.dim == self.dim && p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::Particle {
                    id: particle.id,
                    name: particle.name,
                    position,
                    delta,
                    speed,
                    count,
                    force: true,
                    options: options.clone(),
                });
            }
        }
    }

    fn heart_update(&mut self, pos: BlockPos, state: composter_world::BlockState, protector: Option<i32>) {
        let linked = match self.chunks.entity(pos) {
            Some(BlockEntity::CreakingHeart(h)) => h.creaking.is_some(),
            _ => false,
        };
        // `updateCreakingState`.
        let wanted = if !self.heart_has_logs(state, pos) && !linked {
            UPROOTED
        } else if self.creaking_active_now() {
            AWAKE
        } else {
            DORMANT
        };
        if property(state, "creaking_heart_state") != Some(wanted)
            && let Some(next) = with_property(state, "creaking_heart_state", wanted)
        {
            self.set_block(pos, next);
            if wanted == UPROOTED {
                return;
            }
        }
        if !linked {
            if wanted != AWAKE || self.world.difficulty == Difficulty::Peaceful {
                return;
            }
            let centre = Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y) + 0.5, z: f64::from(pos.z) + 0.5 };
            if self.nearest_player(centre, PLAYER_RANGE, |_, _| true).is_none() {
                return;
            }
            if let Some(id) = self.heart_spawn_protector(pos) {
                let uuid = self.mobs[&id].uuid;
                if let Some(BlockEntity::CreakingHeart(h)) = self.chunks.entity_mut(pos) {
                    let ints = uuid_to_ints(uuid);
                    h.creaking = Some([ints[0], ints[1], ints[2], ints[3]]);
                }
                let at = self.mobs[&id].position;
                self.world_sound("entity.creaking.spawn", at, 1.0, 1.0);
                self.block_sound(pos, "block.creaking_heart.spawn", 1.0, 1.0, None);
            }
            return;
        }
        if let Some(id) = protector {
            let (at, persistent) = {
                let m = &self.mobs[&id];
                (m.position, m.persistence_required)
            };
            let heart = Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y), z: f64::from(pos.z) + 0.5 };
            let stuck = self.creaking_stuck(id);
            if (!self.creaking_active_now() && !persistent) || dist2(at, heart) > TOO_FAR * TOO_FAR || stuck {
                self.heart_remove_protector(pos);
            }
        }
    }

    /// `creakingHurt`: while the emitter is idle, particles, 2 or 3 resin clumps when awake and
    /// a 100 tick emitter.
    fn heart_hurt(&mut self, pos: BlockPos) {
        let Some(id) = self.heart_creaking(pos) else {
            return;
        };
        let mut rt = self.hearts.remove(&pos).unwrap_or_default();
        if rt.emitter <= 0 {
            self.heart_emit(pos, Some(id), 20, false);
            let awake = self
                .block_at(pos)
                .is_some_and(|s| property(s, "creaking_heart_state") == Some(AWAKE));
            if awake {
                for _ in 0..(2 + self.rng.below(2)) {
                    if let Some(at) = self.heart_spread_resin(pos) {
                        self.block_sound(at, "block.resin.place", 1.0, 1.0, None);
                    }
                }
            }
            rt.emitter = 100;
            rt.target = Some(self.mob_centre(id));
        }
        self.hearts.insert(pos, rt);
    }

    /// `CreakingHeartBlock.playerWillDestroy`: the creaking dies with its death animation and a
    /// natural heart pays 20 to 24 experience.
    pub(in crate::game) fn heart_will_destroy(&mut self, i: usize, pos: BlockPos, state: composter_world::BlockState) {
        if !matches!(self.chunks.entity(pos), Some(BlockEntity::CreakingHeart(_))) {
            return;
        }
        self.heart_remove_protector_dying(pos);
        let mode = self.players[i].game_mode;
        if property(state, "natural") == Some("true")
            && mode != crate::session::GameMode::Creative
            && mode != crate::session::GameMode::Spectator
        {
            let centre = Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y) + 0.5, z: f64::from(pos.z) + 0.5 };
            let amount = 20 + self.rng.below(5) as i32;
            self.award_experience(centre, [0.0; 3], amount);
        }
    }

    /// `removeProtector(damageSource)`: the creaking twitches, plays its tear down animation
    /// and dies.
    pub(in crate::game) fn heart_remove_protector_dying(&mut self, pos: BlockPos) {
        let Some(id) = self.heart_creaking(pos) else {
            return;
        };
        if let Some(BlockEntity::CreakingHeart(h)) = self.chunks.entity_mut(pos) {
            h.creaking = None;
        }
        let at = self.mobs[&id].position;
        self.world_sound("entity.creaking.twitch", at, 1.0, 1.0);
        self.mobs.get_mut(&id).unwrap().beh.creaking.tearing_down = true;
        self.kill_mob(id, false);
    }

    /// The end of the tear down animation (`Creaking.tearDown`): crumble particles and the
    /// death sound.
    pub(in crate::game) fn creaking_tear_down_effects(&mut self, at: Position, height: f64, width: f64) {
        let centre = Position { x: at.x, y: at.y + height / 2.0, z: at.z };
        let spread = [(width * 0.3) as f32, (height * 0.3) as f32, (width * 0.3) as f32];
        for (block, state, count) in [
            ("minecraft:pale_oak_wood", None, 100),
            ("minecraft:creaking_heart", Some(("creaking_heart_state", AWAKE)), 10),
        ] {
            let Some(mut s) = blocks::default_state(block) else {
                continue;
            };
            if let Some((k, v)) = state
                && let Some(n) = with_property(s, k, v)
            {
                s = n;
            }
            let mut options = Vec::new();
            varint(&mut options, s.0 as i32);
            self.broadcast_particle("block_crumble", centre, spread, 0.0, count, options);
        }
        self.world_sound("entity.creaking.death", at, 1.0, 1.0);
    }

    /// `Creaking.playerIsStuckInYou`: a player's eyes inside the creaking's box.
    fn creaking_stuck(&self, id: i32) -> bool {
        let body = self.mobs[&id].bbox();
        self.prey().into_iter().any(|p| {
            p.eye_y >= body.min[1]
                && p.eye_y <= body.max[1]
                && p.position.x >= body.min[0]
                && p.position.x <= body.max[0]
                && p.position.z >= body.min[2]
                && p.position.z <= body.max[2]
        })
    }

    /// `spawnProtector`: the creaking appears on top of a collider near the heart.
    fn heart_spawn_protector(&mut self, pos: BlockPos) -> Option<i32> {
        let kind = composter_data::entities::id("minecraft:creaking")?;
        for _ in 0..ATTEMPTS {
            let x = pos.x + self.rng.below(2 * SPAWN_XZ as u32 + 1) as i32 - SPAWN_XZ;
            let z = pos.z + self.rng.below(2 * SPAWN_XZ as u32 + 1) as i32 - SPAWN_XZ;
            // `moveToPossibleSpawnPosition`: from 8 above the heart down to 9 below it.
            let mut above = self.block_at(BlockPos::new(x, pos.y + SPAWN_Y, z));
            let mut ground = None;
            for step in 1..=(2 * SPAWN_Y + 1) {
                let y = pos.y + SPAWN_Y - step;
                let here = self.block_at(BlockPos::new(x, y, z));
                if let (Some(h), Some(a)) = (here, above)
                    && blocks::blocks_motion(h)
                    && !tags::block_has_tag(h, "leaves")
                    && !blocks::blocks_motion(a)
                {
                    ground = Some(y + 1);
                    break;
                }
                above = here;
            }
            let Some(y) = ground else {
                continue;
            };
            let at = Position { x: f64::from(x) + 0.5, y: f64::from(y), z: f64::from(z) + 0.5 };
            if let Some(id) = self.spawn_mob(kind, at) {
                let m = self.mobs.get_mut(&id).unwrap();
                m.common.extra.insert("home_pos", Tag::IntArray(vec![pos.x, pos.y, pos.z]));
                self.mob_status(id, EntityStatus::Event(60));
                return Some(id);
            }
        }
        None
    }
}

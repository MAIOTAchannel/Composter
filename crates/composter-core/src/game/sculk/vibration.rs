//! `GameEventDispatcher`, `VibrationSystem.Listener` and `VibrationSystem.Ticker`.
//!
//! An event reaches every listener whose own radius covers it (block distance, the listener's
//! radius squared) and whose section lies inside the event's notification radius. A listener
//! that is not already holding a vibration, hears the event (tag, spectators, sneaking,
//! dampening blocks and wardens), is willing (`canReceiveVibration`) and is not walled off by
//! wool (`#occludes_vibration_signals` on every one of six nudged lines from the centre of the
//! source block to the centre of the listener) takes it as a candidate. Of the candidates of one
//! tick the closest, then the highest frequency, wins on the next tick; the vibration travels one
//! tick per block of distance and is then received.

use composter_data::tags;
use composter_world::{BlockPos, ChunkPos};
use uuid::Uuid;

use super::events::{GameEvent, Source};
use super::{Listener, UserKind};
use crate::game::Game;

/// `VibrationInfo`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::game) struct VibrationInfo {
    pub event: GameEvent,
    pub distance: f32,
    pub pos: [f64; 3],
    pub entity: Option<Uuid>,
    pub projectile_owner: Option<Uuid>,
}

/// `VibrationSystem.Data` with its `VibrationSelector`.
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct VibrationData {
    /// The vibration on its way to the listener.
    pub current: Option<VibrationInfo>,
    /// The best candidate of the tick `selected.1` (`VibrationSelector.currentVibrationData`).
    selected: Option<(VibrationInfo, u64)>,
    /// Ticks until `current` arrives.
    pub travel: i32,
}

impl VibrationData {
    /// `VibrationSelector.addCandidate`.
    pub(in crate::game) fn add_candidate(&mut self, new: VibrationInfo, tick: u64) {
        let replace = match &self.selected {
            None => true,
            Some((old, old_tick)) => {
                tick == *old_tick
                    && (new.distance < old.distance
                        || (new.distance == old.distance
                            && new.event.frequency() > old.event.frequency()))
            }
        };
        if replace {
            self.selected = Some((new, tick));
        }
    }

    /// `VibrationSelector.chosenCandidate`: the candidate once its tick is over.
    fn chosen(&self, time: u64) -> Option<VibrationInfo> {
        self.selected
            .filter(|(_, tick)| *tick < time)
            .map(|(info, _)| info)
    }

    /// Something is pending, so the listener has to be ticked.
    pub(in crate::game) fn busy(&self) -> bool {
        self.current.is_some() || self.selected.is_some()
    }
}

/// The entity behind a UUID in an event source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum Actor {
    Player(usize),
    Mob(i32),
}

pub(in crate::game) fn block_of(at: [f64; 3]) -> BlockPos {
    BlockPos::new(
        at[0].floor() as i32,
        at[1].floor() as i32,
        at[2].floor() as i32,
    )
}

fn dist_sq(a: BlockPos, b: BlockPos) -> i64 {
    let (dx, dy, dz) = (
        i64::from(a.x) - i64::from(b.x),
        i64::from(a.y) - i64::from(b.y),
        i64::from(a.z) - i64::from(b.z),
    );
    dx * dx + dy * dy + dz * dz
}

/// `VibrationSystem.getRedstoneStrengthForDistance`.
pub(in crate::game) fn redstone_strength(distance: f32, radius: i32) -> u8 {
    let scale = 15.0 / f64::from(radius);
    (15 - (scale * f64::from(distance)).floor() as i32).max(1) as u8
}

impl Game {
    /// The player or mob with this UUID in the current dimension.
    pub(in crate::game) fn actor(&self, uuid: Uuid) -> Option<Actor> {
        if let Some(i) = self
            .players
            .iter()
            .position(|p| p.profile.uuid == uuid && p.dim == self.dim && !p.closing)
        {
            return Some(Actor::Player(i));
        }
        self.mobs
            .iter()
            .find_map(|(id, m)| (m.uuid == uuid).then_some(Actor::Mob(*id)))
    }

    /// `Level.gameEvent(source, event, pos)`: tells every listener in range.
    pub(in crate::game) fn game_event(&mut self, event: GameEvent, at: [f64; 3], source: Source) {
        if !at.iter().all(|v| v.is_finite()) {
            return;
        }
        let mut radius = event.radius();
        // `GenericGameEvent`: the extension may cancel the event or change its radius.
        if self.wants(crate::extension::interest::GAME_EVENT) {
            let looking_at = source.entity.map(|u| u.to_string()).unwrap_or_default();
            let mut nums = vec![
                self.dim.index() as f64,
                at[0],
                at[1],
                at[2],
                f64::from(radius),
            ];
            if self.occur("game_event", vec![event.key(), looking_at], &mut nums) {
                return;
            }
            radius = nums.get(4).map_or(radius, |r| *r as i32).clamp(0, 1024);
        }
        let center = block_of(at);
        let section = |v: i32| v.div_euclid(16);
        let (x0, x1) = (section(center.x - radius), section(center.x + radius));
        let (y0, y1) = (section(center.y - radius), section(center.y + radius));
        let (z0, z1) = (section(center.z - radius), section(center.z + radius));
        let mut blocks: Vec<(BlockPos, UserKind)> = Vec::new();
        let mut catalysts: Vec<(i64, BlockPos)> = Vec::new();
        for cx in x0..=x1 {
            for cz in z0..=z1 {
                let Some(set) = self.chunks.sculk_blocks.get(&ChunkPos { x: cx, z: cz }) else {
                    continue;
                };
                for &pos in set {
                    if !(y0..=y1).contains(&section(pos.y)) {
                        continue;
                    }
                    let d = dist_sq(pos, center);
                    match self.block_at(pos).and_then(composter_data::blocks::name) {
                        Some("minecraft:sculk_sensor") if d <= 64 => {
                            blocks.push((pos, UserKind::Sensor));
                        }
                        Some("minecraft:calibrated_sculk_sensor") if d <= 256 => {
                            blocks.push((pos, UserKind::Calibrated));
                        }
                        Some("minecraft:sculk_shrieker") if d <= 64 => {
                            blocks.push((pos, UserKind::Shrieker));
                        }
                        Some("minecraft:sculk_catalyst") if d <= 64 => catalysts.push((d, pos)),
                        _ => {}
                    }
                }
            }
        }
        let wardens: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.warden.is_some() && m.alive())
            .filter(|(_, m)| {
                let eye = super::super::mobs::warden::eye_position(m);
                (x0..=x1).contains(&section(block_of(eye).x))
                    && (y0..=y1).contains(&section(block_of(eye).y))
                    && (z0..=z1).contains(&section(block_of(eye).z))
                    && dist_sq(block_of(eye), center) <= 256
            })
            .map(|(id, _)| *id)
            .collect();
        // `BlockReceiveGameEvent`: every block listener in range, before its own checks; cancelled, it hears nothing.
        let announce = self.wants(crate::extension::interest::BLOCK_RECEIVE_GAME_EVENT);
        let entity = source.entity.map(|u| u.to_string()).unwrap_or_default();
        let hears = |game: &mut Game, pos: BlockPos| {
            !announce
                || !game.occur(
                    "block_receive_game_event",
                    vec![event.key(), entity.clone()],
                    &mut vec![game.dim.index() as f64, f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)],
                )
        };
        blocks.retain(|(pos, _)| hears(self, *pos));
        catalysts.retain(|(_, pos)| hears(self, *pos));
        for (pos, kind) in blocks {
            self.handle_vibration(Listener::Block(pos, kind), event, &source, at);
        }
        for id in wardens {
            self.handle_vibration(Listener::Mob(id), event, &source, at);
        }
        // `DeliveryMode.BY_DISTANCE`: the catalysts hear it nearest first.
        catalysts.sort();
        for (_, pos) in catalysts {
            self.catalyst_hears(pos, event, &source, at);
        }
    }

    /// Where the listener is (`PositionSource.getPosition`).
    pub(in crate::game) fn listener_position(&self, l: Listener) -> Option<[f64; 3]> {
        match l {
            Listener::Block(pos, _) => Some([
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ]),
            Listener::Mob(id) => self
                .mobs
                .get(&id)
                .map(super::super::mobs::warden::eye_position),
        }
    }

    fn vibration_data(&self, l: Listener) -> Option<&VibrationData> {
        match l {
            Listener::Block(pos, _) => self.chunks.sculk.nodes.get(&pos).map(|n| &n.data),
            Listener::Mob(id) => self
                .mobs
                .get(&id)
                .and_then(|m| m.warden.as_ref())
                .map(|w| &w.vib),
        }
    }

    pub(in crate::game) fn vibration_data_mut(&mut self, l: Listener) -> Option<&mut VibrationData> {
        match l {
            Listener::Block(pos, _) => Some(&mut self.chunks.sculk.nodes.entry(pos).or_default().data),
            Listener::Mob(id) => self
                .mobs
                .get_mut(&id)
                .and_then(|m| m.warden.as_mut())
                .map(|w| &mut w.vib),
        }
    }

    /// `VibrationSystem.Listener.handleGameEvent`. True when the vibration was taken.
    fn handle_vibration(
        &mut self,
        l: Listener,
        event: GameEvent,
        source: &Source,
        origin: [f64; 3],
    ) -> bool {
        if self.vibration_data(l).is_some_and(|d| d.current.is_some()) {
            return false;
        }
        if !self.valid_vibration(l, event, source) {
            return false;
        }
        let Some(dest) = self.listener_position(l) else {
            return false;
        };
        if !self.can_receive_vibration(l, block_of(origin), event, source) {
            return false;
        }
        if self.occluded(origin, dest) {
            return false;
        }
        let distance = ((origin[0] - dest[0]).powi(2)
            + (origin[1] - dest[1]).powi(2)
            + (origin[2] - dest[2]).powi(2))
        .sqrt() as f32;
        let info = VibrationInfo {
            event,
            distance,
            pos: origin,
            entity: source.entity,
            projectile_owner: source.projectile_owner,
        };
        // level.getGameTime(): the world phase already runs on the next game tick.
        let tick = self.chunks.tick;
        if let Some(data) = self.vibration_data_mut(l) {
            data.add_candidate(info, tick);
        }
        true
    }

    /// `VibrationSystem.User.isValidVibration`.
    fn valid_vibration(&mut self, l: Listener, event: GameEvent, source: &Source) -> bool {
        let kind = l.kind();
        let listens = match kind {
            UserKind::Sensor | UserKind::Calibrated => event.is_vibration(),
            UserKind::Shrieker => event.shrieker_listens(),
            UserKind::Warden => event.warden_listens(),
        };
        if !listens {
            return false;
        }
        if let Some(actor) = source.entity.and_then(|u| self.actor(u)) {
            let (spectator, careful, dampens) = match actor {
                Actor::Player(i) => {
                    let p = &self.players[i];
                    (
                        p.game_mode == crate::session::GameMode::Spectator,
                        p.sneaking,
                        false,
                    )
                }
                Actor::Mob(id) => (false, false, self.mobs[&id].warden.is_some()),
            };
            if spectator {
                return false;
            }
            if careful && event.ignored_when_sneaking() {
                if kind.can_trigger_avoid()
                    && let Actor::Player(i) = actor
                {
                    self.fire_trigger(
                        i,
                        "avoid_vibration",
                        &crate::game::triggers::Ctx::default(),
                    );
                }
                return false;
            }
            if dampens {
                return false;
            }
        }
        source
            .state
            .is_none_or(|state| !tags::block_has_tag(state, "dampens_vibrations"))
    }

    /// `User.canReceiveVibration` of each kind of listener.
    fn can_receive_vibration(
        &self,
        l: Listener,
        pos: BlockPos,
        event: GameEvent,
        source: &Source,
    ) -> bool {
        match l {
            Listener::Block(own, kind) => {
                self.block_can_receive_vibration(own, kind, pos, event, source)
            }
            Listener::Mob(id) => self.warden_can_receive_vibration(id, pos, source),
        }
    }

    /// `Listener.isOccluded`.
    fn occluded(&self, origin: [f64; 3], dest: [f64; 3]) -> bool {
        let centre = |v: [f64; 3]| [v[0].floor() + 0.5, v[1].floor() + 0.5, v[2].floor() + 0.5];
        let (from, to) = (centre(origin), centre(dest));
        const NUDGE: f64 = 1.0e-5;
        for axis in 0..3 {
            for sign in [-1.0, 1.0] {
                let mut start = from;
                start[axis] += sign * NUDGE;
                if !self.line_hits_occluder(start, to) {
                    return false;
                }
            }
        }
        true
    }

    /// `BlockGetter.isBlockInLine` with `#occludes_vibration_signals`: a voxel walk from `from`
    /// to `to` (`traverseBlocks`) that stops at the first block with the tag.
    fn line_hits_occluder(&self, from: [f64; 3], to: [f64; 3]) -> bool {
        if from == to {
            return false;
        }
        let lerp = |t: f64, a: f64, b: f64| a + t * (b - a);
        let to_n = [
            lerp(-1.0e-7, to[0], from[0]),
            lerp(-1.0e-7, to[1], from[1]),
            lerp(-1.0e-7, to[2], from[2]),
        ];
        let from_n = [
            lerp(-1.0e-7, from[0], to[0]),
            lerp(-1.0e-7, from[1], to[1]),
            lerp(-1.0e-7, from[2], to[2]),
        ];
        let mut cell = [
            from_n[0].floor() as i32,
            from_n[1].floor() as i32,
            from_n[2].floor() as i32,
        ];
        let blocks = |cell: [i32; 3]| {
            self.block_at(BlockPos::new(cell[0], cell[1], cell[2]))
                .is_some_and(|s| tags::block_has_tag(s, "occludes_vibration_signals"))
        };
        if blocks(cell) {
            return true;
        }
        let delta = [
            to_n[0] - from_n[0],
            to_n[1] - from_n[1],
            to_n[2] - from_n[2],
        ];
        let sign = delta.map(|d| if d > 0.0 { 1 } else if d < 0.0 { -1 } else { 0 });
        let step: [f64; 3] = std::array::from_fn(|a| {
            if sign[a] == 0 {
                f64::MAX
            } else {
                f64::from(sign[a]) / delta[a]
            }
        });
        let mut t: [f64; 3] = std::array::from_fn(|a| {
            let frac = from_n[a] - from_n[a].floor();
            step[a] * if sign[a] > 0 { 1.0 - frac } else { frac }
        });
        while t[0] <= 1.0 || t[1] <= 1.0 || t[2] <= 1.0 {
            let axis = if t[0] < t[1] {
                if t[0] < t[2] { 0 } else { 2 }
            } else if t[1] < t[2] {
                1
            } else {
                2
            };
            cell[axis] += sign[axis];
            t[axis] += step[axis];
            if blocks(cell) {
                return true;
            }
        }
        false
    }

    /// `Ticker.tick` for one listener: picks the winner of the last tick, lets it travel and
    /// delivers it.
    pub(in crate::game) fn vibration_tick(&mut self, l: Listener) {
        let time = self.chunks.tick;
        let Some(data) = self.vibration_data_mut(l) else {
            return;
        };
        if data.current.is_none()
            && let Some(chosen) = data.chosen(time)
        {
            data.current = Some(chosen);
            data.travel = chosen.distance.floor() as i32;
            data.selected = None;
        }
        let Some(current) = data.current else {
            return;
        };
        data.travel = (data.travel - 1).max(0);
        if data.travel <= 0 {
            self.receive_vibration(l, current);
        }
    }

    /// `Ticker.receiveVibration`.
    fn receive_vibration(&mut self, l: Listener, info: VibrationInfo) -> bool {
        let origin = block_of(info.pos);
        let destination = self
            .listener_position(l)
            .map_or(origin, block_of);
        if l.kind().needs_adjacent_chunks() && !self.adjacent_chunks_loaded(destination) {
            return false;
        }
        let entity = info.entity.and_then(|u| self.actor(u));
        let owner = info.projectile_owner.and_then(|u| self.actor(u));
        let distance = (dist_sq(origin, destination) as f64).sqrt() as f32;
        match l {
            Listener::Block(pos, kind) => {
                self.block_receive_vibration(pos, kind, origin, info.event, entity, owner, distance);
            }
            Listener::Mob(id) => {
                self.warden_receive_vibration(id, origin, entity, owner);
            }
        }
        if let Some(data) = self.vibration_data_mut(l) {
            data.current = None;
        }
        true
    }

    /// `areAdjacentChunksTicking`: the 3 x 3 chunks around the listener are loaded.
    fn adjacent_chunks_loaded(&self, pos: BlockPos) -> bool {
        let c = pos.chunk();
        (c.x - 1..=c.x + 1)
            .all(|x| (c.z - 1..=c.z + 1).all(|z| self.chunks.is_loaded(ChunkPos { x, z })))
    }

    /// Ticks every sculk listener that holds a vibration, forgets the ones whose block is gone,
    /// and runs the catalysts.
    pub(in crate::game) fn tick_sculk(&mut self) {
        self.tick_warden_trackers();
        self.sculk_step_on_all();
        let busy: Vec<BlockPos> = self
            .chunks
            .sculk
            .nodes
            .iter()
            .filter(|(_, n)| n.data.busy())
            .map(|(p, _)| *p)
            .collect();
        for pos in busy {
            let kind = match self.block_at(pos).and_then(composter_data::blocks::name) {
                Some("minecraft:sculk_sensor") => UserKind::Sensor,
                Some("minecraft:calibrated_sculk_sensor") => UserKind::Calibrated,
                Some("minecraft:sculk_shrieker") => UserKind::Shrieker,
                _ => {
                    self.chunks.sculk.nodes.remove(&pos);
                    continue;
                }
            };
            self.vibration_tick(Listener::Block(pos, kind));
        }
        self.tick_catalysts();
    }


    /// `Entity.applyMovementEmissionAndPlaySound`: the walker moved `(dx, dz)` this step; every
    /// block it covers (0.6 per block) it emits `STEP` (or `SWIM` in water) unless it sneaks on
    /// the ground or flies.
    pub(in crate::game) fn step_events(
        &mut self,
        uuid: Uuid,
        at: [f64; 3],
        moved: (f64, f64),
        on_ground: bool,
        silent: bool,
        in_water: bool,
    ) {
        let entry = self.chunks.sculk.steps.entry(uuid).or_insert((0.0, 1.0));
        entry.0 += (moved.0.hypot(moved.1) * 0.6) as f32;
        if entry.0 <= entry.1 {
            return;
        }
        let below = block_of([at[0], at[1] - 0.2, at[2]]);
        let Some(state) = self.block_at(below).filter(|s| !s.is_air()) else {
            return;
        };
        let entry = self.chunks.sculk.steps.entry(uuid).or_insert((0.0, 1.0));
        if on_ground || in_water {
            entry.1 = entry.0.trunc() + 1.0;
            if !silent {
                let event = if on_ground { GameEvent::Step } else { GameEvent::Swim };
                self.game_event(event, at, Source::entity_state(uuid, state));
            }
        }
    }

    /// `Entity.applyEffectsFromBlocks` for the block under a walker: sculk sensors and
    /// shriekers feel an entity standing on them (`stepOn`).
    pub(in crate::game) fn sculk_step_on_all(&mut self) {
        if self.chunks.sculk_blocks.is_empty() {
            return;
        }
        let mut walkers: Vec<(Uuid, [f64; 3])> = self
            .players
            .iter()
            .filter(|p| p.here && p.dim == self.dim && !p.closing && !p.dead && p.on_ground)
            .map(|p| (p.profile.uuid, [p.position.x, p.position.y, p.position.z]))
            .collect();
        walkers.extend(
            self.mobs
                .values()
                .filter(|m| m.alive() && m.on_ground)
                .map(|m| (m.uuid, [m.position.x, m.position.y, m.position.z])),
        );
        for (uuid, at) in walkers {
            let on = block_of([at[0], at[1] - 0.2, at[2]]);
            let listens = self
                .chunks
                .sculk_blocks
                .get(&on.chunk())
                .is_some_and(|set| set.contains(&on));
            if listens {
                self.sculk_step_on(on, uuid, at);
            }
        }
    }
}

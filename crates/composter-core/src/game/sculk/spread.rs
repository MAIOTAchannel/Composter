//! Sculk catalysts and `SculkSpreader`.
//!
//! A catalyst hears `entity_die` within 8 blocks. If the dead mob would have dropped experience
//! it takes it (no orbs) and starts charge cursors at the death position; the catalyst blooms
//! (`bloom` for 8 ticks, soul particles, a sound). Every tick a catalyst advances its cursors
//! (`SculkSpreader.updateCursors`): a cursor sits on a sculk block or sculk vein (or any other
//! block it was carried over), may turn nearby surfaces into sculk veins, convert the blocks
//! under a vein into sculk, grow a sensor or shrieker (one in 11) above sculk, decays, and
//! moves on to a neighbouring sculk block. The level spreader uses `growth_spawn_cost` 10,
//! `no_growth_radius` 4, `charge_decay_rate` 10 and `additional_decay_rate` 5.

use std::collections::HashMap;

use composter_data::blocks;
use composter_data::tags;
use composter_world::{BlockPos, BlockState, Face};

use super::events::{GameEvent, Source};
use super::sensors::LEVEL_EVENT_SCULK_CHARGE;
use super::vibration::{Actor, block_of};
use crate::game::Game;
use crate::extension::BlockChangeKind;
use crate::game::blocks::ContainerFate;
use crate::game::fluids::{property, with_property};
use crate::session::{Position, ViewUpdate};

const ALL: [Face; 6] = [
    Face::Down,
    Face::Up,
    Face::North,
    Face::South,
    Face::West,
    Face::East,
];

const MAX_CHARGE: i32 = 1000;
const MAX_CURSORS: usize = 32;
const MAX_CURSOR_DISTANCE: i32 = 1024;
/// `SculkBlock.getDecayPenalty` and the growth probabilities.
const SHRIEKER_PLACEMENT_RATE: u32 = 11;
const MAX_GROWTH_RATE_RADIUS: i32 = 24;
const BLOOM_TICKS: u64 = 8;

const GROWTH_SPAWN_COST: i32 = 10;
const NO_GROWTH_RADIUS: i32 = 4;
const CHARGE_DECAY_RATE: u32 = 10;
const ADDITIONAL_DECAY_RATE: u32 = 5;

fn opposite(face: Face) -> Face {
    match face {
        Face::Down => Face::Up,
        Face::Up => Face::Down,
        Face::North => Face::South,
        Face::South => Face::North,
        Face::West => Face::East,
        Face::East => Face::West,
    }
}

fn axis(face: Face) -> u8 {
    match face {
        Face::West | Face::East => 0,
        Face::Down | Face::Up => 1,
        Face::North | Face::South => 2,
    }
}

fn face_key(face: Face) -> &'static str {
    match face {
        Face::Down => "down",
        Face::Up => "up",
        Face::North => "north",
        Face::South => "south",
        Face::West => "west",
        Face::East => "east",
    }
}

fn pack(faces: &[Face]) -> i32 {
    faces
        .iter()
        .fold(0, |bits, f| bits | 1 << ALL.iter().position(|a| a == f).unwrap_or(0))
}

/// `SculkSpreader.ChargeCursor`.
#[derive(Clone, Debug)]
pub(in crate::game) struct Cursor {
    pub pos: BlockPos,
    pub charge: i32,
    update_delay: i32,
    decay_delay: i32,
    /// `None` until the cursor has stood on a sculk block or vein.
    facings: Option<Vec<Face>>,
}

impl Cursor {
    pub(in crate::game) fn new(pos: BlockPos, charge: i32) -> Self {
        Self {
            pos,
            charge,
            update_delay: 0,
            decay_delay: 1,
            facings: None,
        }
    }
}

/// The charge cursors of one catalyst.
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct Spreader {
    pub cursors: Vec<Cursor>,
}

impl Spreader {
    /// `SculkSpreader.addCursors`: cursors of at most 1000 charge, at most 32 in all.
    pub(in crate::game) fn add_cursors(&mut self, start: BlockPos, mut charge: i32) {
        while charge > 0 {
            let current = charge.min(MAX_CHARGE);
            if self.cursors.len() < MAX_CURSORS {
                self.cursors.push(Cursor::new(start, current));
            }
            charge -= current;
        }
    }
}

/// Which `SculkBehaviour` a block has.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Behaviour {
    Default,
    Sculk,
    Vein,
}

fn behaviour_of(state: Option<BlockState>) -> Behaviour {
    match state.and_then(blocks::name) {
        Some("minecraft:sculk") => Behaviour::Sculk,
        Some("minecraft:sculk_vein") => Behaviour::Vein,
        _ => Behaviour::Default,
    }
}

fn has_face(state: BlockState, face: Face) -> bool {
    blocks::name(state) == Some("minecraft:sculk_vein")
        && property(state, face_key(face)) == Some("true")
}

/// `MultifaceBlock.availableFaces`.
fn available_faces(state: BlockState) -> Vec<Face> {
    ALL.into_iter().filter(|f| has_face(state, *f)).collect()
}

fn is_air(state: BlockState) -> bool {
    state.is_air()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpreadType {
    SamePosition,
    SamePlane,
    WrapAround,
}

impl Game {
    fn state(&self, pos: BlockPos) -> Option<BlockState> {
        self.block_at(pos)
    }

    fn is_water_state(&self, state: BlockState) -> bool {
        blocks::name(state) == Some("minecraft:water")
    }

    /// The vein state for a face placed over `old`, or `None` when it cannot be placed
    /// (`MultifaceBlock.getStateForPlacement`).
    fn vein_state_for(&self, old: BlockState, face: Face) -> Option<BlockState> {
        if has_face(old, face) {
            return None;
        }
        let base = if blocks::name(old) == Some("minecraft:sculk_vein") {
            old
        } else {
            let source_water = self.is_water_state(old)
                && property(old, "level") == Some("0");
            let waterlogged = source_water
                || (property(old, "waterlogged") == Some("true"));
            let default = blocks::default_state("minecraft:sculk_vein")?;
            if waterlogged {
                with_property(default, "waterlogged", "true")?
            } else {
                default
            }
        };
        with_property(base, face_key(face), "true")
    }

    /// `MultifaceBlock.canAttachTo`: the block against `face` is a full wall.
    fn vein_can_attach(&self, pos: BlockPos, face: Face) -> bool {
        composter_blocks::multiface_neighbour_acceptable(self, face.offset(pos), face)
    }

    /// `SculkVeinSpreaderConfig.canSpreadInto`.
    fn vein_can_spread_into(&self, source: BlockPos, at: BlockPos, face: Face) -> bool {
        let Some(existing) = self.state(at) else {
            return false;
        };
        // stateCanBeReplaced
        let Some(against) = self.state(face.offset(at)) else {
            return false;
        };
        if matches!(
            blocks::name(against),
            Some("minecraft:sculk" | "minecraft:sculk_catalyst" | "minecraft:moving_piston")
        ) {
            return false;
        }
        let manhattan = (source.x - at.x).abs() + (source.y - at.y).abs() + (source.z - at.z).abs();
        if manhattan == 2 {
            let neighbour = opposite(face).offset(source);
            if self
                .state(neighbour)
                .is_some_and(|s| composter_blocks::is_face_sturdy(s, face))
            {
                return false;
            }
        }
        let fluid = self.fluid_at(at);
        if fluid.is_some_and(|f| f.kind != blocks::FluidKind::Water) {
            return false;
        }
        if blocks::name(existing).is_some_and(|n| n == "minecraft:fire" || n == "minecraft:soul_fire") {
            return false;
        }
        let replaceable = blocks::is_replaceable(existing)
            || existing.is_air()
            || blocks::name(existing) == Some("minecraft:sculk_vein")
            || (self.is_water_state(existing) && property(existing, "level") == Some("0"));
        if !replaceable {
            return false;
        }
        // isValidStateForPlacement
        if has_face(existing, face) {
            return false;
        }
        self.vein_can_attach(at, face)
    }

    /// `MultifaceSpreader.getSpreadFromFaceTowardDirection` for the sculk vein.
    fn vein_spread_pos(
        &self,
        state: BlockState,
        pos: BlockPos,
        starting: Face,
        direction: Face,
        types: &[SpreadType],
    ) -> Option<(BlockPos, Face)> {
        if axis(direction) == axis(starting) {
            return None;
        }
        let other_valid = blocks::name(state) != Some("minecraft:sculk_vein");
        if !(other_valid || (has_face(state, starting) && !has_face(state, direction))) {
            return None;
        }
        for kind in types {
            let (at, face) = match kind {
                SpreadType::SamePosition => (pos, direction),
                SpreadType::SamePlane => (direction.offset(pos), starting),
                SpreadType::WrapAround => (
                    starting.offset(direction.offset(pos)),
                    opposite(direction),
                ),
            };
            if self.vein_can_spread_into(pos, at, face) {
                return Some((at, face));
            }
        }
        None
    }

    /// `MultifaceSpreader.spreadAll` of the sculk vein: the number of faces placed.
    fn vein_spread_all(&mut self, state: BlockState, pos: BlockPos, same_space_only: bool) -> usize {
        let types: &[SpreadType] = if same_space_only {
            &[SpreadType::SamePosition]
        } else {
            &[
                SpreadType::SamePosition,
                SpreadType::SamePlane,
                SpreadType::WrapAround,
            ]
        };
        let other_valid = blocks::name(state) != Some("minecraft:sculk_vein");
        let mut placed = 0;
        for starting in ALL {
            if !(other_valid || has_face(state, starting)) {
                continue;
            }
            for direction in ALL {
                let Some((at, face)) = self.vein_spread_pos(state, pos, starting, direction, types)
                else {
                    continue;
                };
                let Some(old) = self.state(at) else {
                    continue;
                };
                if let Some(next) = self.vein_state_for(old, face)
                    && self.block_change_allowed(BlockChangeKind::Spread, at, next, Some(pos))
                    && self.put_block(at, next).is_some()
                {
                    placed += 1;
                }
            }
        }
        placed
    }

    /// `SculkVeinBlock.regrow`.
    fn vein_regrow(&mut self, pos: BlockPos, existing: BlockState, faces: &[Face]) -> bool {
        let Some(mut state) = blocks::default_state("minecraft:sculk_vein") else {
            return false;
        };
        let mut any = false;
        for face in faces {
            if self.vein_can_attach(pos, *face)
                && let Some(next) = with_property(state, face_key(*face), "true")
            {
                state = next;
                any = true;
            }
        }
        if !any {
            return false;
        }
        if self.fluid_at(pos).is_some()
            && let Some(next) = with_property(state, "waterlogged", "true")
        {
            state = next;
        }
        let _ = existing;
        if !self.block_change_allowed(BlockChangeKind::Spread, pos, state, None) {
            return false;
        }
        self.apply_block_changes(&[(pos, state)], ContainerFate::Drop);
        true
    }

    /// `SculkBehaviour.attemptSpreadVein`.
    fn attempt_spread_vein(
        &mut self,
        behaviour: Behaviour,
        pos: BlockPos,
        state: BlockState,
        facings: Option<&Vec<Face>>,
    ) -> bool {
        if behaviour == Behaviour::Default {
            return match facings {
                None => {
                    let current = self.state(pos).unwrap_or(state);
                    self.vein_spread_all(current, pos, true) > 0
                }
                Some(faces) if !faces.is_empty() => {
                    let water = self.is_water_state(state);
                    if !state.is_air() && !water {
                        false
                    } else {
                        let faces = faces.clone();
                        self.vein_regrow(pos, state, &faces)
                    }
                }
                Some(_) => self.vein_spread_all(state, pos, false) > 0,
            };
        }
        self.vein_spread_all(state, pos, false) > 0
    }

    /// `SculkBehaviour.onDischarged`.
    fn on_discharged(&mut self, behaviour: Behaviour, pos: BlockPos, mut state: BlockState) {
        if behaviour != Behaviour::Vein || blocks::name(state) != Some("minecraft:sculk_vein") {
            return;
        }
        for face in ALL {
            if has_face(state, face)
                && self
                    .state(face.offset(pos))
                    .and_then(blocks::name)
                    == Some("minecraft:sculk")
                && let Some(next) = with_property(state, face_key(face), "false")
            {
                state = next;
            }
        }
        if available_faces(state).is_empty() {
            let name = if self.fluid_at(pos).is_some() {
                "minecraft:water"
            } else {
                "minecraft:air"
            };
            if let Some(next) = blocks::default_state(name) {
                state = next;
            }
        }
        self.apply_block_changes(&[(pos, state)], ContainerFate::Drop);
    }

    /// `SculkBlock.canPlaceGrowth`.
    fn can_place_growth(&self, pos: BlockPos) -> bool {
        let above = self.state(BlockPos::new(pos.x, pos.y + 1, pos.z));
        let free = above.is_some_and(|s| {
            is_air(s) || (self.is_water_state(s) && property(s, "level") == Some("0"))
        });
        if !free {
            return false;
        }
        let mut inhibitors = 0;
        for x in pos.x - 4..=pos.x + 4 {
            for y in pos.y..=pos.y + 2 {
                for z in pos.z - 4..=pos.z + 4 {
                    if self
                        .state(BlockPos::new(x, y, z))
                        .is_some_and(|s| tags::block_has_tag(s, "sculk_growth_inhibitors"))
                    {
                        inhibitors += 1;
                        if inhibitors > 2 {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    /// `SculkBlock.getRandomGrowthState`.
    fn random_growth_state(&mut self, pos: BlockPos) -> Option<BlockState> {
        let name = if self.rng.below(SHRIEKER_PLACEMENT_RATE) == 0 {
            "minecraft:sculk_shrieker"
        } else {
            "minecraft:sculk_sensor"
        };
        let state = blocks::default_state(name)?;
        if self.fluid_at(pos).is_some() {
            with_property(state, "waterlogged", "true")
        } else {
            Some(state)
        }
    }

    /// `SculkBlock.attemptUseCharge`.
    fn sculk_use_charge(&mut self, cursor: &Cursor, origin: BlockPos) -> i32 {
        let charge = cursor.charge;
        if charge == 0 || self.rng.below(CHARGE_DECAY_RATE) != 0 {
            return charge;
        }
        let at = cursor.pos;
        let close = {
            let (dx, dy, dz) = (at.x - origin.x, at.y - origin.y, at.z - origin.z);
            f64::from(dx * dx + dy * dy + dz * dz) < f64::from(NO_GROWTH_RADIUS * NO_GROWTH_RADIUS)
        };
        if !close && self.can_place_growth(at) {
            if (self.rng.below(GROWTH_SPAWN_COST as u32) as i32) < charge {
                let placement = BlockPos::new(at.x, at.y + 1, at.z);
                if let Some(state) = self.random_growth_state(placement) {
                    self.apply_block_changes(&[(placement, state)], ContainerFate::Drop);
                    let sound = match blocks::name(state) {
                        Some("minecraft:sculk_shrieker") => "block.sculk_shrieker.place",
                        _ => "block.sculk_sensor.place",
                    };
                    self.block_sound(at, sound, 1.0, 1.0, None);
                }
            }
            return (charge - GROWTH_SPAWN_COST).max(0);
        }
        if self.rng.below(ADDITIONAL_DECAY_RATE) != 0 {
            return charge;
        }
        charge
            - if close {
                1
            } else {
                decay_penalty(at, origin, charge)
            }
    }

    /// `SculkVeinBlock.attemptUseCharge`.
    fn vein_use_charge(&mut self, cursor: &Cursor, spread_veins: bool) -> i32 {
        if spread_veins && self.vein_place_sculk(cursor.pos) {
            return cursor.charge - 1;
        }
        if self.rng.below(CHARGE_DECAY_RATE) == 0 {
            (cursor.charge as f32 * 0.5).floor() as i32
        } else {
            cursor.charge
        }
    }

    /// `SculkVeinBlock.attemptPlaceSculk`: the block a face is against turns into sculk.
    fn vein_place_sculk(&mut self, pos: BlockPos) -> bool {
        let Some(state) = self.state(pos) else {
            return false;
        };
        let mut faces = ALL;
        for i in (1..6).rev() {
            faces.swap(i, self.rng.below(i as u32 + 1) as usize);
        }
        for support in faces {
            if !has_face(state, support) {
                continue;
            }
            let support_pos = support.offset(pos);
            let Some(support_state) = self.state(support_pos) else {
                continue;
            };
            if !tags::block_has_tag(support_state, "sculk_replaceable") {
                continue;
            }
            let Some(sculk) = blocks::default_state("minecraft:sculk") else {
                return false;
            };
            if !self.block_change_allowed(BlockChangeKind::Spread, support_pos, sculk, Some(pos)) {
                return false;
            }
            self.apply_block_changes(&[(support_pos, sculk)], ContainerFate::Drop);
            self.block_sound(support_pos, "block.sculk.spread", 1.0, 1.0, None);
            let sculk_now = self.state(support_pos).unwrap_or(sculk);
            self.vein_spread_all(sculk_now, support_pos, false);
            let skip = opposite(support);
            for face in ALL {
                if face == skip {
                    continue;
                }
                let vein_pos = face.offset(support_pos);
                if let Some(vein) = self.state(vein_pos)
                    && blocks::name(vein) == Some("minecraft:sculk_vein")
                {
                    self.on_discharged(Behaviour::Vein, vein_pos, vein);
                }
            }
            return true;
        }
        false
    }

    /// `ChargeCursor.getValidMovementPos`.
    fn cursor_movement_pos(&mut self, pos: BlockPos) -> Option<BlockPos> {
        let mut offsets = Vec::with_capacity(18);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if (dx == 0 || dy == 0 || dz == 0) && (dx, dy, dz) != (0, 0, 0) {
                        offsets.push((dx, dy, dz));
                    }
                }
            }
        }
        for i in (1..offsets.len()).rev() {
            offsets.swap(i, self.rng.below(i as u32 + 1) as usize);
        }
        let mut sculk_pos = pos;
        for (dx, dy, dz) in offsets {
            let neighbour = BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz);
            let Some(state) = self.state(neighbour) else {
                continue;
            };
            if behaviour_of(Some(state)) != Behaviour::Default
                && self.movement_unobstructed(pos, neighbour)
            {
                sculk_pos = neighbour;
                if self.vein_substrate_access(state, neighbour) {
                    break;
                }
            }
        }
        (sculk_pos != pos).then_some(sculk_pos)
    }

    /// `SculkVeinBlock.hasSubstrateAccess`.
    fn vein_substrate_access(&self, state: BlockState, pos: BlockPos) -> bool {
        blocks::name(state) == Some("minecraft:sculk_vein")
            && ALL.into_iter().any(|face| {
                has_face(state, face)
                    && self
                        .state(face.offset(pos))
                        .is_some_and(|s| tags::block_has_tag(s, "sculk_replaceable"))
            })
    }

    /// `ChargeCursor.isMovementUnobstructed`.
    fn movement_unobstructed(&self, from: BlockPos, to: BlockPos) -> bool {
        let manhattan = (from.x - to.x).abs() + (from.y - to.y).abs() + (from.z - to.z).abs();
        if manhattan == 1 {
            return true;
        }
        let delta = (to.x - from.x, to.y - from.y, to.z - from.z);
        let dir_x = if delta.0 < 0 { Face::West } else { Face::East };
        let dir_y = if delta.1 < 0 { Face::Down } else { Face::Up };
        let dir_z = if delta.2 < 0 { Face::North } else { Face::South };
        let open = |dir: Face| {
            let test = dir.offset(from);
            !self
                .state(test)
                .is_some_and(|s| composter_blocks::is_face_sturdy(s, opposite(dir)))
        };
        if delta.0 == 0 {
            open(dir_y) || open(dir_z)
        } else if delta.1 == 0 {
            open(dir_x) || open(dir_z)
        } else {
            open(dir_x) || open(dir_y)
        }
    }

    /// `ChargeCursor.update`.
    fn update_cursor(&mut self, cursor: &mut Cursor, origin: BlockPos, spread_veins: bool) {
        if cursor.charge <= 0 || !self.chunks.is_loaded(origin.chunk()) {
            return;
        }
        if cursor.update_delay > 0 {
            cursor.update_delay -= 1;
            return;
        }
        let Some(mut state) = self.state(cursor.pos) else {
            return;
        };
        let mut behaviour = behaviour_of(Some(state));
        if spread_veins {
            let facings = cursor.facings.clone();
            if self.attempt_spread_vein(behaviour, cursor.pos, state, facings.as_ref()) {
                if behaviour == Behaviour::Default || behaviour == Behaviour::Vein {
                    // `canChangeBlockStateOnSpread`: only the sculk block keeps its state.
                    if let Some(now) = self.state(cursor.pos) {
                        state = now;
                        behaviour = behaviour_of(Some(state));
                    }
                }
                self.block_sound(cursor.pos, "block.sculk.spread", 1.0, 1.0, None);
            }
        }
        cursor.charge = match behaviour {
            Behaviour::Sculk => self.sculk_use_charge(cursor, origin),
            Behaviour::Vein => self.vein_use_charge(cursor, spread_veins),
            Behaviour::Default => {
                if cursor.decay_delay > 0 {
                    cursor.charge
                } else {
                    0
                }
            }
        };
        if cursor.charge <= 0 {
            self.on_discharged(behaviour, cursor.pos, state);
            return;
        }
        if let Some(target) = self.cursor_movement_pos(cursor.pos) {
            self.on_discharged(behaviour, cursor.pos, state);
            cursor.pos = target;
            state = self.state(target).unwrap_or(state);
        }
        if behaviour_of(Some(state)) != Behaviour::Default {
            cursor.facings = Some(available_faces(state));
        }
        cursor.decay_delay = match behaviour {
            Behaviour::Default => (cursor.decay_delay - 1).max(0),
            _ => 1,
        };
        cursor.update_delay = 1;
    }

    /// `SculkSpreader.updateCursors`.
    fn update_spreader(&mut self, origin: BlockPos, spread_veins: bool) {
        let Some(mut spreader) = self.chunks.sculk.spreaders.remove(&origin) else {
            return;
        };
        let cursors = std::mem::take(&mut spreader.cursors);
        let mut processed: Vec<Cursor> = Vec::new();
        let mut mergeable: HashMap<BlockPos, usize> = HashMap::new();
        let mut charge_map: HashMap<BlockPos, i32> = HashMap::new();
        let mut events: Vec<(BlockPos, i32)> = Vec::new();
        for mut cursor in cursors {
            let far = (cursor.pos.x - origin.x)
                .abs()
                .max((cursor.pos.y - origin.y).abs())
                .max((cursor.pos.z - origin.z).abs())
                > MAX_CURSOR_DISTANCE;
            if far {
                continue;
            }
            self.update_cursor(&mut cursor, origin, spread_veins);
            if cursor.charge <= 0 {
                events.push((cursor.pos, 0));
                continue;
            }
            *charge_map.entry(cursor.pos).or_default() += cursor.charge;
            match mergeable.get(&cursor.pos).copied() {
                None => {
                    mergeable.insert(cursor.pos, processed.len());
                    processed.push(cursor);
                }
                Some(existing) if cursor.charge + processed[existing].charge <= MAX_CHARGE => {
                    let e = &mut processed[existing];
                    e.charge += cursor.charge;
                    e.update_delay = e.update_delay.min(cursor.update_delay);
                }
                Some(existing) => {
                    let lighter = cursor.charge < processed[existing].charge;
                    let pos = cursor.pos;
                    processed.push(cursor);
                    if lighter {
                        mergeable.insert(pos, processed.len() - 1);
                    }
                }
            }
        }
        for (pos, charge) in charge_map {
            let faces = mergeable
                .get(&pos)
                .and_then(|i| processed[*i].facings.as_ref());
            if charge > 0
                && let Some(faces) = faces
            {
                let particles = ((charge as f32).ln_1p() / 2.3) as i32 + 1;
                events.push((pos, (particles << 6) + pack(faces)));
            }
        }
        for (pos, data) in events {
            self.send_level_event(LEVEL_EVENT_SCULK_CHARGE, pos, data);
        }
        spreader.cursors = processed;
        self.chunks.sculk.spreaders.insert(origin, spreader);
    }

    /// Sends a level event to everyone who has the chunk.
    pub(in crate::game) fn send_level_event(&mut self, kind: i32, pos: BlockPos, data: i32) {
        let chunk = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::LevelEvent { kind, pos, data });
            }
        }
    }

    /// `SculkCatalystBlockEntity.serverTick` for every catalyst with charge.
    pub(in crate::game) fn tick_catalysts(&mut self) {
        let origins: Vec<BlockPos> = self.chunks.sculk.spreaders.keys().copied().collect();
        for origin in origins {
            if self
                .block_at(origin)
                .and_then(blocks::name)
                != Some("minecraft:sculk_catalyst")
            {
                self.chunks.sculk.spreaders.remove(&origin);
                continue;
            }
            self.update_spreader(origin, true);
            if self
                .chunks
                .sculk
                .spreaders
                .get(&origin)
                .is_some_and(|s| s.cursors.is_empty())
            {
                self.chunks.sculk.spreaders.remove(&origin);
            }
        }
    }

    /// The experience a dying mob would drop (`getExperienceReward`), 0 for none.
    fn mob_experience_reward(&mut self, id: i32) -> i32 {
        let Some(mob) = self.mobs.get(&id) else {
            return 0;
        };
        let (name, baby, size) = (mob.name, mob.baby_ticks != 0, i32::from(mob.size));
        if size > 0 {
            size
        } else {
            self.mob_experience(name, baby)
        }
    }

    /// `SculkCatalystBlockEntity.CatalystListener.handleGameEvent`.
    pub(super) fn catalyst_hears(
        &mut self,
        pos: BlockPos,
        event: GameEvent,
        source: &Source,
        at: [f64; 3],
    ) {
        if event != GameEvent::EntityDie {
            return;
        }
        let Some(Actor::Mob(id)) = source.entity.and_then(|u| self.actor(u)) else {
            return;
        };
        if self.chunks.sculk.consumed.contains(&id) {
            return;
        }
        let reward = self.mob_experience_reward(id);
        if reward > 0 {
            // `SculkBloomEvent`: a plugin may change the charge or veto the spreading.
            let (cancelled, nums, _) = self.block_occurrence(
                "sculk_bloom",
                Vec::new(),
                pos,
                &[f64::from(reward)],
                Vec::new(),
            );
            if !cancelled {
                let start = block_of([at[0], at[1] + 0.5, at[2]]);
                self.chunks
                    .sculk
                    .spreaders
                    .entry(pos)
                    .or_default()
                    .add_cursors(start, (nums[4] as i32).max(0));
                self.award_catalyst_advancement(id);
            }
        }
        self.chunks.sculk.consumed.insert(id);
        self.catalyst_bloom(pos);
    }

    /// `CriteriaTriggers.KILL_MOB_NEAR_SCULK_CATALYST` for the player that last hurt the mob.
    fn award_catalyst_advancement(&mut self, id: i32) {
        let Some(attacker) = self.adv_attacker.as_ref().map(|a| a.player) else {
            return;
        };
        let Some(Actor::Player(i)) = self.actor(attacker) else {
            return;
        };
        if let Some(facts) = self.mob_facts(id) {
            self.fire_trigger(
                i,
                "kill_mob_near_sculk_catalyst",
                &crate::game::triggers::Ctx {
                    entities: vec![("entity", facts)],
                    ..Default::default()
                },
            );
        }
    }

    /// `CatalystListener.bloom`.
    fn catalyst_bloom(&mut self, pos: BlockPos) {
        let Some(state) = self.block_at(pos) else {
            return;
        };
        if let Some(next) = with_property(state, "bloom", "true") {
            self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
        }
        self.schedule_circuit_tick(pos, BLOOM_TICKS);
        if let Some(particle) = composter_data::particles::find("sculk_soul") {
            let at = Position {
                x: f64::from(pos.x) + 0.5,
                y: f64::from(pos.y) + 1.15,
                z: f64::from(pos.z) + 0.5,
            };
            let chunk = pos.chunk();
            for p in &mut self.players {
                if p.sent_chunks.contains(&chunk) {
                    p.send(ViewUpdate::Particle {
                        id: particle.id,
                        name: particle.name,
                        position: at,
                        delta: [0.2, 0.0, 0.2],
                        speed: 0.0,
                        count: 2,
                        force: false,
                        options: Vec::new(),
                    });
                }
            }
        }
        let pitch = 0.6 + self.rng.next_f32() * 0.4;
        self.block_sound(pos, "block.sculk_catalyst.bloom", 2.0, pitch, None);
    }
}

/// `SculkBlock.getDecayPenalty`.
fn decay_penalty(pos: BlockPos, origin: BlockPos, charge: i32) -> i32 {
    let (dx, dy, dz) = (pos.x - origin.x, pos.y - origin.y, pos.z - origin.z);
    let distance = f64::from(dx * dx + dy * dy + dz * dz).sqrt() as f32;
    let outer = (distance - NO_GROWTH_RADIUS as f32).powi(2);
    let max_reach = ((MAX_GROWTH_RATE_RADIUS - NO_GROWTH_RADIUS) as f32).powi(2);
    let factor = (outer / max_reach).min(1.0);
    ((charge as f32 * factor * 0.5) as i32).max(1)
}

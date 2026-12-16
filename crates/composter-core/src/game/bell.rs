//! Bells (`BellBlock`, `BellBlockEntity`).
//!
//! * A click rings it when it hits the bell body from the correct side (`isProperHit`: a side
//!   face below the top 19 percent; the facing axis for a floor bell, the other axis for a wall
//!   bell, any side for a ceiling bell).
//! * A rising redstone signal rings it in the direction it faces (`neighborChanged`); the
//!   `powered` property follows the signal.
//! * Ringing plays `block.bell.use` (volume 2) for everybody and a block event (type 1, the
//!   3D direction) that makes the client swing the bell for 50 ticks.
//!
//! After a ring the bell counts 50 swing ticks. Once 5 have passed and a raider (`#minecraft:raiders`)
//! within 32 blocks was among the creatures within 48 blocks when it was rung, the bell resonates
//! (`block.bell.resonate`); 40 ticks later every raider within 48 blocks glows for 60 ticks
//! (`BellResonateEvent` lets a plugin choose which).

use composter_world::{BlockEntity, BlockPos, BlockState, Face};

use super::Game;
use super::fluids::{property, with_property};
use crate::session::{Position, ViewUpdate};

pub(super) const BELL: &str = "minecraft:bell";

/// `#minecraft:raiders`.
const RAIDERS: [&str; 6] = [
    "minecraft:evoker",
    "minecraft:pillager",
    "minecraft:ravager",
    "minecraft:vindicator",
    "minecraft:illusioner",
    "minecraft:witch",
];

/// The swing and resonation of one rung bell (`BellBlockEntity`: `ticks`, `shaking`, `resonating`,
/// `resonationTicks`, `nearbyEntities`, `lastRingTimestamp`).
#[derive(Clone, Default)]
pub(super) struct Swing {
    ticks: u32,
    shaking: bool,
    resonating: bool,
    resonation_ticks: u32,
    last_ring: u64,
    nearby: Vec<i32>,
}

/// The 3D data value of a direction (`Direction.get3DDataValue`).
fn data_value(face: Face) -> u8 {
    match face {
        Face::Down => 0,
        Face::Up => 1,
        Face::North => 2,
        Face::South => 3,
        Face::West => 4,
        Face::East => 5,
    }
}

pub(super) fn facing(state: BlockState) -> Face {
    match property(state, "facing") {
        Some("south") => Face::South,
        Some("west") => Face::West,
        Some("east") => Face::East,
        _ => Face::North,
    }
}

fn axis(face: Face) -> u8 {
    match face {
        Face::East | Face::West => 0,
        Face::Up | Face::Down => 1,
        Face::North | Face::South => 2,
    }
}

/// `BellBlock.isProperHit`.
fn proper_hit(state: BlockState, clicked: Face, click_y: f32) -> bool {
    if axis(clicked) == 1 || click_y > 0.8124 {
        return false;
    }
    let facing = facing(state);
    match property(state, "attachment") {
        Some("floor") => axis(facing) == axis(clicked),
        Some("single_wall" | "double_wall") => axis(facing) != axis(clicked),
        Some("ceiling") => true,
        _ => false,
    }
}

impl Game {
    /// `BellBlock.attemptToRing`: false when there is no bell block entity.
    pub(super) fn ring_bell(&mut self, pos: BlockPos, direction: Face, by: Option<usize>) -> bool {
        if !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        if !matches!(self.chunks.entity(pos), Some(BlockEntity::Bell)) {
            return false;
        }
        // `BellRingEvent`: a plugin may stop the ringing.
        let (cancelled, _, _) = self.block_occurrence(
            "bell_ring",
            vec![self.player_text(by)],
            pos,
            &[super::block_misc::face_index(direction)],
            Vec::new(),
        );
        if cancelled {
            return false;
        }
        let chunk = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::BlockEvent {
                    pos,
                    state,
                    kind: 1,
                    data: data_value(direction),
                });
            }
        }
        self.block_sound(pos, "block.bell.use", 2.0, 1.0, None);
        self.villagers_hear_bell(pos);
        self.bell_hit(pos);
        true
    }

    /// `BellBlockEntity.onHit` and `triggerEvent(1)`: the swing starts over and the creatures around
    /// are listed again when the last listing is older than 60 ticks.
    fn bell_hit(&mut self, pos: BlockPos) {
        let now = self.ticks;
        let key = (self.dim.index(), pos.x, pos.y, pos.z);
        let stale = self
            .bells
            .get(&key)
            .is_none_or(|s| now > s.last_ring + 60);
        let nearby = if stale { Some(self.creatures_within(pos, 48.0)) } else { None };
        let swing = self.bells.entry(key).or_default();
        if let Some(list) = nearby {
            swing.nearby = list;
            swing.last_ring = now;
        }
        swing.shaking = true;
        swing.ticks = 0;
        swing.resonation_ticks = 0;
    }

    /// Ids of the living creatures whose box overlaps the cube of `radius` around the block `pos`.
    fn creatures_within(&self, pos: BlockPos, radius: f64) -> Vec<i32> {
        let (cx, cy, cz) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
        let inside = |p: Position| {
            (cx - radius..=cx + 1.0 + radius).contains(&p.x)
                && (cy - radius..=cy + 1.0 + radius).contains(&p.y)
                && (cz - radius..=cz + 1.0 + radius).contains(&p.z)
        };
        self.mobs
            .iter()
            .filter(|(_, m)| m.alive() && inside(m.position))
            .map(|(id, _)| *id)
            .collect()
    }

    /// `BlockPos.closerToCenterThan` for a mob.
    fn mob_near_bell(&self, pos: BlockPos, id: i32, distance: f64) -> bool {
        self.mobs.get(&id).is_some_and(|m| {
            let (dx, dy, dz) = (
                m.position.x - (f64::from(pos.x) + 0.5),
                m.position.y - (f64::from(pos.y) + 0.5),
                m.position.z - (f64::from(pos.z) + 0.5),
            );
            m.alive() && dx * dx + dy * dy + dz * dz < distance * distance
        })
    }

    fn is_raider(&self, id: i32) -> bool {
        self.mobs
            .get(&id)
            .is_some_and(|m| RAIDERS.contains(&m.name()))
    }

    /// `BellBlockEntity.serverTick` of every swinging bell.
    pub(super) fn tick_bells(&mut self) {
        if self.bells.is_empty() {
            return;
        }
        let here = self.dim.index();
        let keys: Vec<_> = self.bells.keys().copied().filter(|k| k.0 == here).collect();
        for key in keys {
            let pos = BlockPos::new(key.1, key.2, key.3);
            if self.block_at(pos).and_then(composter_data::blocks::name) != Some(BELL) {
                self.bells.remove(&key);
                continue;
            }
            let Some(mut swing) = self.bells.get(&key).cloned() else {
                continue;
            };
            if swing.shaking {
                swing.ticks += 1;
            }
            if swing.ticks >= 50 {
                swing.shaking = false;
                swing.ticks = 0;
            }
            if swing.ticks >= 5
                && swing.resonation_ticks == 0
                && swing
                    .nearby
                    .iter()
                    .any(|&id| self.mob_near_bell(pos, id, 32.0) && self.is_raider(id))
            {
                swing.resonating = true;
                self.block_sound(pos, "block.bell.resonate", 1.0, 1.0, None);
            }
            let mut glow = false;
            if swing.resonating {
                if swing.resonation_ticks < 40 {
                    swing.resonation_ticks += 1;
                } else {
                    glow = true;
                    swing.resonating = false;
                }
            }
            let idle = !swing.shaking && !swing.resonating && swing.resonation_ticks >= 40;
            let nearby = swing.nearby.clone();
            if idle {
                self.bells.remove(&key);
            } else {
                self.bells.insert(key, swing);
            }
            if glow {
                self.bell_resonates(pos, &nearby);
            }
        }
    }

    /// `makeRaidersGlow`: `BellResonateEvent` over the raiders within 48 blocks, then 60 ticks of glowing.
    fn bell_resonates(&mut self, pos: BlockPos, nearby: &[i32]) {
        let mut raiders: Vec<i32> = nearby
            .iter()
            .copied()
            .filter(|&id| self.mob_near_bell(pos, id, 48.0) && self.is_raider(id))
            .collect();
        if self.listening() {
            let mut nums = vec![
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
                raiders.len() as f64,
            ];
            nums.extend(raiders.iter().map(|&id| f64::from(id)));
            self.occur("bell_resonate", Vec::new(), &mut nums);
            let kept = nums.get(3).map_or(0, |n| *n as usize);
            raiders = nums.iter().skip(4).take(kept).map(|n| *n as i32).collect();
        }
        for id in raiders {
            if self.mobs.contains_key(&id) {
                self.add_effect(
                    super::effects::Target::Mob(id),
                    composter_world::EffectInstance::new(super::effects::ids::GLOWING, 60, 0),
                );
            }
        }
    }

    /// `BellBlock.useWithoutItem`. True when the click is consumed (a proper hit).
    pub(super) fn use_bell(
        &mut self,
        i: usize,
        pos: BlockPos,
        state: BlockState,
        face: Face,
        click_y: f32,
    ) -> bool {
        if !proper_hit(state, face, click_y) {
            return false;
        }
        self.ring_bell(pos, face, Some(i));
        true
    }

    /// `BellBlock.neighborChanged`: a rising signal rings the bell, `powered` follows it.
    pub(super) fn bell_neighbor_changed(&mut self, pos: BlockPos, state: BlockState) {
        let signal = composter_blocks::redstone::has_neighbor_signal(self, pos);
        if signal == (property(state, "powered") == Some("true")) {
            return;
        }
        if signal {
            self.ring_bell(pos, facing(state), None);
        }
        let value = if signal { "true" } else { "false" };
        if let Some(next) = with_property(state, "powered", value) {
            self.put_block(pos, next);
        }
    }
}

//! Sniffers (`Sniffer`, `SnifferAi`) and sniffer eggs (`SnifferEggBlock`).
//!
//! * An adult that can sniff (on the ground, not in water, not leashed, not in love, not
//!   ridden) cycles through the states of `Sniffer.State`: scenting, sniffing, searching, digging
//!   and rising. While sniffing it picks a dig position: up to five random land spots at 10 to
//!   18 blocks whose block below is in `#minecraft:sniffer_diggable_block` (dirt, mud, moss,
//!   grass, podzol) and that it has not dug before (the 20 last are saved in the extra
//!   `ExploredPositions`). Searching walks there until the head, 2.25 blocks in front of it, is
//!   over the block. Digging lasts 160 to 180 ticks; 120 ticks in, `gameplay/sniffer_digging` is
//!   rolled (torchflower seeds or a pitcher pod) and dropped at the head, with
//!   `DATA_DROP_SEED_AT_TICK` set for the clients. The state is `DATA_STATE` of Java and a flag
//!   of Bedrock. After rising (40 ticks) the sniffer remembers the spot and is happy (40 to 100
//!   ticks; flag 112) and sniffs again only after a cooldown of 9600 ticks.
//! * Feeding a sniffer torchflower seeds puts it in love; instead of a baby, a breeding pair
//!   leaves a sniffer egg item (`spawnChildFromBreeding`).
//! * A placed sniffer egg schedules its stages (`REGULAR_HATCH_TIME_TICKS / 3`, or a half of
//!   that above a moss block, plus up to 300 random ticks): the second and third stages crack
//!   it, the fourth hatches a baby sniffer with a 48000 tick age.
//!
//! Scenting and sniffing last 40 to 80 ticks. A sniffer does not dig under a rider.

use composter_data::{blocks, tags};
use composter_nbt::Tag;
use composter_world::{BlockPos, BlockState};

use super::super::Game;
use super::species::{Walk, floor_pos};
use super::{Mob, distance_squared};
use crate::session::{ExtraValue, MobPose, Position, SpeciesPose};

pub(in crate::game) const NAME: &str = "minecraft:sniffer";
pub(in crate::game) const EGG: &str = "minecraft:sniffer_egg";

const FEELING_HAPPY: u8 = 1;
const SCENTING: u8 = 2;
const SNIFFING: u8 = 3;
const SEARCHING: u8 = 4;
const DIGGING: u8 = 5;
const RISING: u8 = 6;

/// `Scenting(40, 80)` and `Sniffing(40, 80)`.
const SCENT_TICKS: u64 = 40;
const SNIFF_MAX: u64 = 80;
/// `Searching` times out after 600 ticks.
const SEARCH_TIMEOUT: u64 = 600;
/// `Digging(160, 180)`; the seed comes 120 ticks in.
const DIG_TICKS: u64 = 160;
const DIG_MAX: u64 = 180;
const SEED_AT: u64 = 120;
/// `FinishedDigging(40)`.
const RISE_TICKS: u64 = 40;
/// `FeelingHappy(40, 100)`.
const HAPPY_MIN: u64 = 40;
const HAPPY_MAX: u64 = 100;
/// `SNIFF_COOLDOWN` after a finished dig.
const SNIFF_COOLDOWN: u64 = 9600;
const BABY_AGE: u32 = 48_000;

/// Working state of a sniffer (the explored positions are saved in `ExploredPositions`).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct SnifferState {
    /// `Sniffer.State` id: idling 0, feeling happy 1, scenting 2 ... rising 6.
    pub state: u8,
    pub since: u64,
    /// How long the current state lasts.
    pub length: u64,
    pub next_cycle: u64,
    /// No new sniffing until this tick.
    pub cooldown_until: u64,
    pub target: Option<[i32; 3]>,
    pub drop_at: u64,
}
impl Mob {
    pub(in crate::game) fn sniffer_pose(&self) -> SpeciesPose {
        SpeciesPose::State(self.beh.fauna.sniffer.state)
    }

    /// `DATA_DROP_SEED_AT_TICK` and the Bedrock flags of the states.
    pub(in crate::game) fn sniffer_data(&self, pose: MobPose) -> MobPose {
        let s = &self.beh.fauna.sniffer;
        pose.with_extra("Sniffer", "DATA_DROP_SEED_AT_TICK", ExtraValue::Int(s.drop_at as i32))
            .with_flag(110, s.state == SCENTING)
            .with_flag(111, s.state == RISING)
            .with_flag(112, s.state == FEELING_HAPPY)
            .with_flag(113, s.state == SEARCHING)
    }
}

fn diggable(state: BlockState) -> bool {
    tags::block_has_tag(state, "sniffer_diggable_block")
}

impl Game {
    /// The position of the head block: 2.25 blocks in front, at the height of the feet.
    fn sniffer_head(&self, id: i32) -> BlockPos {
        let m = &self.mobs[&id];
        let yaw = f64::from(m.rotation.yaw).to_radians();
        floor_pos(
            Position {
                x: m.position.x - yaw.sin() * 2.25,
                y: m.position.y + 0.2,
                z: m.position.z + yaw.cos() * 2.25,
            },
            0.0,
        )
    }

    /// Enters `state` and draws how long it lasts (`Behavior` durations: `min + nextInt(max -
    /// min + 1)`; scenting and sniffing 40 to 80, digging 160 to 180, rising 40, feeling
    /// happy 40 to 100). The sounds are those of `Sniffer.transitionTo`.
    fn sniffer_set(&mut self, id: i32, state: u8) {
        let (min, max) = match state {
            SCENTING | SNIFFING => (SCENT_TICKS, SNIFF_MAX),
            DIGGING => (DIG_TICKS, DIG_MAX),
            RISING => (RISE_TICKS, RISE_TICKS),
            FEELING_HAPPY => (HAPPY_MIN, HAPPY_MAX),
            _ => (0, 0),
        };
        let length = min + self.mob_rng(id, |r| u64::from(r.below((max - min + 1) as u32)));
        let at = self.mobs[&id].position;
        let sound = match state {
            FEELING_HAPPY => Some("entity.sniffer.happy"),
            SCENTING => Some("entity.sniffer.scenting"),
            SNIFFING => Some("entity.sniffer.sniffing"),
            DIGGING => Some("entity.sniffer.digging"),
            RISING => Some("entity.sniffer.digging_stop"),
            _ => None,
        };
        if let Some(sound) = sound {
            self.world_sound(sound, at, 1.0, 1.0);
        }
        let ticks = self.ticks;
        let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.sniffer;
        s.state = state;
        s.since = ticks;
        s.length = length;
    }

    /// `SnifferAi.resetSniffing`: back to idling (panic starts with it).
    pub(super) fn sniffer_stop_sniffing(&mut self, id: i32) {
        self.sniffer_set(id, 0);
    }

    /// `SNIFFER_EXPLORED_POSITIONS`, newest first (saved as `ExploredPositions`).
    pub(in crate::game) fn sniffer_explored(&self, id: i32) -> Vec<[i32; 3]> {
        match self.mobs[&id].common.extra.get("ExploredPositions") {
            Some(Tag::List(list)) => list
                .iter()
                .filter_map(|t| match t {
                    Tag::IntArray(a) if a.len() == 3 => Some([a[0], a[1], a[2]]),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// `Sniffer.storeExploredPosition`: the 20 newest positions are kept.
    fn sniffer_explore(&mut self, id: i32, pos: [i32; 3]) {
        let mut list = self.sniffer_explored(id);
        list.insert(0, pos);
        list.truncate(21);
        let tags = list.into_iter().map(|p| Tag::IntArray(p.to_vec())).collect();
        self.mobs
            .get_mut(&id)
            .unwrap()
            .common
            .extra
            .insert("ExploredPositions", Tag::List(tags));
    }

    /// `Sniffer.canDig(position)`: a diggable block that was not explored yet.
    fn sniffer_can_dig(&self, id: i32, pos: BlockPos) -> bool {
        self.state_at(pos).is_some_and(diggable) && !self.sniffer_explored(id).contains(&[pos.x, pos.y, pos.z])
    }

    /// `Sniffer.calculateDigPosition`: a diggable block 10 to 18 blocks away.
    fn sniffer_dig_position(&mut self, id: i32) -> Option<[i32; 3]> {
        let at = self.mobs[&id].position;
        for n in 0..5 {
            let range = f64::from(10 + 2 * n);
            let (angle, distance) = self.mob_rng(id, |r| (r.next_f64() * std::f64::consts::TAU, r.range(3.0, range)));
            let pos = floor_pos(
                Position { x: at.x + angle.cos() * distance, y: at.y, z: at.z + angle.sin() * distance },
                0.0,
            );
            for dy in [0, -1, 1] {
                let below = BlockPos::new(pos.x, pos.y + dy - 1, pos.z);
                let air = BlockPos::new(pos.x, pos.y + dy, pos.z);
                let Some(head) = self.state_at(air) else {
                    continue;
                };
                if self.sniffer_can_dig(id, below) && !blocks::is_solid(head) {
                    return Some([below.x, below.y, below.z]);
                }
            }
        }
        None
    }

    /// The sniffer's cycle. True when it spent the tick (the generic wander is skipped).
    pub(super) fn tick_sniffer(&mut self, id: i32) -> bool {
        let m = &self.mobs[&id];
        let baby = m.baby_ticks > 0;
        let busy = m.love_ticks > 0
            || m.leashed()
            || self.rides.is_ridden(id)
            || self.rides.vehicle(id).is_some();
        let ground = m.on_ground;
        let s = m.beh.fauna.sniffer.clone();
        let since = self.ticks.saturating_sub(s.since);
        let stand = Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false };
        match s.state {
            0 => {
                // `RunOne` of the idle activity: now and then it scents, and once the sniff
                // cooldown (`SNIFF_COOLDOWN`, 9600 ticks after a dig) is over it sniffs.
                if baby || busy || !ground || self.ticks < s.next_cycle {
                    return false;
                }
                let (wait, roll) = self.mob_rng(id, |r| (20 + u64::from(r.below(40)), r.below(8)));
                self.mobs.get_mut(&id).unwrap().beh.fauna.sniffer.next_cycle = self.ticks + wait;
                match roll {
                    0 => {
                        self.sniffer_set(id, SCENTING);
                        true
                    }
                    1 if self.ticks >= s.cooldown_until => {
                        self.sniffer_set(id, SNIFFING);
                        true
                    }
                    _ => false,
                }
            }
            FEELING_HAPPY => {
                self.walk(id, stand);
                if since >= s.length {
                    self.sniffer_set(id, 0);
                }
                true
            }
            SCENTING => {
                self.walk(id, stand);
                if busy || baby || since >= s.length {
                    self.sniffer_set(id, 0);
                }
                true
            }
            SNIFFING => {
                self.walk(id, stand);
                if busy || baby || !ground {
                    self.sniffer_set(id, 0);
                } else if since >= s.length {
                    match self.sniffer_dig_position(id) {
                        Some(target) => {
                            self.mobs.get_mut(&id).unwrap().beh.fauna.sniffer.target = Some(target);
                            self.sniffer_set(id, SEARCHING);
                        }
                        None => self.sniffer_set(id, 0),
                    }
                }
                true
            }
            SEARCHING => {
                let Some(target) = s.target else {
                    self.sniffer_set(id, 0);
                    return false;
                };
                if busy || baby || !ground || since > SEARCH_TIMEOUT {
                    self.sniffer_set(id, 0);
                    self.mobs.get_mut(&id).unwrap().beh.fauna.sniffer.target = None;
                    return false;
                }
                let block = Position {
                    x: f64::from(target[0]) + 0.5,
                    y: f64::from(target[1] + 1),
                    z: f64::from(target[2]) + 0.5,
                };
                let position = self.mobs[&id].position;
                let (dx, dz) = (block.x - position.x, block.z - position.z);
                let length = dx.hypot(dz).max(1.0e-6);
                // Stand 2.25 blocks short of the block, so that the head is over it.
                let stand_at = Position {
                    x: block.x - dx / length * 2.25,
                    z: block.z - dz / length * 2.25,
                    y: block.y,
                };
                if distance_squared(position, stand_at).sqrt() > 0.6 && length > 2.25 {
                    let (heading, _) = self.steer_heading(id, stand_at, 1.25, true);
                    let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * 1.25;
                    self.walk(id, Walk { heading: Some(heading), speed, ..stand });
                    return true;
                }
                self.face(id, block);
                self.walk(id, stand);
                let head = self.sniffer_head(id);
                let below = BlockPos::new(head.x, head.y - 1, head.z);
                if self.sniffer_can_dig(id, below) {
                    let drop_at = self.ticks + SEED_AT;
                    let m = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.sniffer;
                    m.drop_at = drop_at;
                    m.target = Some([below.x, below.y, below.z]);
                    self.sniffer_set(id, DIGGING);
                } else {
                    self.sniffer_set(id, 0);
                    self.mobs.get_mut(&id).unwrap().beh.fauna.sniffer.target = None;
                }
                true
            }
            DIGGING => {
                self.walk(id, stand);
                // `Digging.canStillUse`: a sniffer that is disturbed stops without the cooldown.
                if busy || baby || !ground {
                    self.sniffer_set(id, 0);
                    self.mobs.get_mut(&id).unwrap().beh.fauna.sniffer.target = None;
                    return true;
                }
                if self.ticks == s.drop_at {
                    let head = self.sniffer_head(id);
                    let at = Position {
                        x: f64::from(head.x) + 0.5,
                        y: f64::from(head.y),
                        z: f64::from(head.z) + 0.5,
                    };
                    self.drop_loot_table_from(Some(id), "gameplay/sniffer_digging", at);
                    self.world_sound("entity.sniffer.drop_seed", at, 1.0, 1.0);
                }
                if since >= s.length {
                    let until = self.ticks + SNIFF_COOLDOWN;
                    let m = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.sniffer;
                    m.cooldown_until = until;
                    m.target = None;
                    self.sniffer_set(id, RISING);
                }
                true
            }
            RISING => {
                self.walk(id, stand);
                if since >= s.length {
                    // `FinishedDigging.stop`: the spot is remembered and the sniffer is happy.
                    let p = self.mobs[&id].position;
                    let on_pos = [p.x.floor() as i32, p.y.floor() as i32 - 1, p.z.floor() as i32];
                    self.sniffer_explore(id, on_pos);
                    self.sniffer_set(id, FEELING_HAPPY);
                }
                true
            }
            _ => {
                self.sniffer_set(id, 0);
                false
            }
        }
    }
    // ---- the egg ----

    /// `SnifferEggBlock.onPlace`: schedules the next stage.
    pub(in crate::game) fn schedule_sniffer_egg(&mut self, pos: BlockPos) {
        let boosted = self
            .state_at(BlockPos::new(pos.x, pos.y - 1, pos.z))
            .is_some_and(|b| tags::block_has_tag(b, "sniffer_egg_hatch_boost"));
        let stage = if boosted { 12_000 } else { 24_000 } / 3;
        let delay = stage + u64::from(self.rng.below(300));
        self.chunks.schedule_tick(pos, EGG, delay);
    }

    /// `SnifferEggBlock.tick`: crack, or hatch at the last stage.
    pub(in crate::game) fn tick_sniffer_egg(&mut self, pos: BlockPos, state: BlockState) {
        let level = super::super::fluids::property(state, "hatch")
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(0);
        let at = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y),
            z: f64::from(pos.z) + 0.5,
        };
        let pitch = 0.9 + self.rng.next_f32() * 0.2;
        if level < 2 {
            self.world_sound("block.sniffer_egg.crack", at, 0.7, pitch);
            if let Some(next) = blocks::state_from_properties(
                EGG,
                &[("hatch", &(level + 1).to_string())],
            ) {
                self.put_block(pos, next);
            }
            return;
        }
        self.world_sound("block.sniffer_egg.hatch", at, 0.7, pitch);
        self.put_block(pos, composter_world::BlockState::AIR);
        if let Some(kind) = composter_data::entities::id(NAME)
            && let Some(baby) = self.spawn_baby_mob(kind, at)
        {
            let yaw = self.rng.next_f32() * 360.0 - 180.0;
            let m = self.mobs.get_mut(&baby).unwrap();
            m.baby_ticks = BABY_AGE;
            m.rotation.yaw = yaw;
        }
    }
}

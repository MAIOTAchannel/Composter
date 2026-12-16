//! What a tamed cat does about its owner's bed and about furniture (`CatRelaxOnOwnerGoal`,
//! `CatSitOnBlockGoal`).
//!
//! * While the owner sleeps within 10 blocks, a cat that is not told to sit walks to the bed
//!   (speed 1.1). Within 1.6 blocks of the owner it relaxes (`RELAX_STATE_ONE`) and after 16
//!   ticks lies down (`IS_LYING`), unless another cat within 2 blocks of the spot already does.
//!   When the owner gets up (`Player.stopSleeping`) after a sleep of at least 100 ticks, each such
//!   cat gives a morning gift with the chance of the `cat_waking_up_gift_chance` environment
//!   attribute: 0.7 from time of day 23667 to 362, none otherwise. The gift is a roll of
//!   `gameplay/cat_morning_gift` dropped behind the cat. The cat first jumps to a random
//!   place nearby (`randomTeleport` within 5 blocks, 2 vertically, never onto a block of
//!   `#cat_does_not_teleport_to`).
//! * Otherwise a tamed cat looks every 200 to 400 ticks for a chest nobody has open, a lit furnace
//!   or a bed (its foot) within 8 blocks, walks there at 1.1 and sits on it for up to 1200 ticks
//!   (`MoveToBlockGoal` gives up after that), standing up if the block stops being valid. The
//!   sitting pose is the tame flag of the other pets, set for as long as the cat sits there.

use composter_data::{blocks, tags};
use composter_world::{BlockPos, BlockState};

use super::super::Game;
use super::species::Walk;
use super::{Mob, distance_squared};
use crate::session::{ExtraValue, MobPose, Position};

const RELAX_RANGE_SQ: f64 = 100.0;
const SIT_SEARCH: i32 = 8;
const SIT_MAX_TICKS: u64 = 1200;

/// Working state of a cat (not saved).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct CatState {
    /// 1: relaxing (`RELAX_STATE_ONE`), 2: lying (`IS_LYING`).
    pub relax: u8,
    pub on_bed: u32,
    /// Ticks the owner has been asleep while the cat was relaxing.
    pub slept: u32,
    /// The furniture the cat walks to or sits on, and whether it sits.
    pub furniture: Option<BlockPos>,
    pub seated: bool,
    pub since: u64,
    pub next_search: u64,
}

/// `EnvironmentAttributes.CAT_WAKING_UP_GIFT_CHANCE` at a time of day.
pub(in crate::game) fn gift_chance(time_of_day: u64) -> f32 {
    let t = time_of_day % 24_000;
    if !(362..23_667).contains(&t) { 0.7 } else { 0.0 }
}

impl Mob {
    /// `IS_LYING` and `RELAX_STATE_ONE`.
    pub(in crate::game) fn cat_data(&self, pose: MobPose) -> MobPose {
        let s = &self.beh.fauna.cat;
        pose.with_extra("Cat", "IS_LYING", ExtraValue::Bool(s.relax == 2))
            .with_extra("Cat", "RELAX_STATE_ONE", ExtraValue::Bool(s.relax == 1))
    }
}

/// Whether a block is somewhere a cat sits (`CatSitOnBlockGoal.isValidTarget`, without the air
/// check).
fn seat(state: BlockState) -> bool {
    if !tags::block_has_tag(state, "cats_can_sit_on") {
        return false;
    }
    match blocks::name(state) {
        Some("minecraft:furnace") => {
            crate::game::fluids::property(state, "lit") == Some("true")
        }
        Some(_) if tags::block_has_tag(state, "beds") => {
            crate::game::fluids::property(state, "part") != Some("head")
        }
        _ => true,
    }
}

impl Game {
    /// A cat that is tamed and not told to sit. True when it spent the tick on a goal.
    pub(in crate::game) fn tick_cat_goals(&mut self, id: i32) -> bool {
        let m = &self.mobs[&id];
        if m.sitting() && !m.beh.fauna.cat.seated {
            self.cat_stop(id);
            return false;
        }
        let owner = m.owner();
        let position = m.position;
        let sleeper = owner.and_then(|o| {
            self.players.iter().position(|p| {
                p.profile.uuid == o
                    && p.sleeping.is_some()
                    && distance_squared(p.position, position) <= RELAX_RANGE_SQ
            })
        });
        if let Some(i) = sleeper {
            self.cat_relax(id, i);
            return true;
        }
        {
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.cat;
            s.relax = 0;
            s.on_bed = 0;
            s.slept = 0;
        }
        self.cat_sit_on_block(id)
    }

    fn cat_stop(&mut self, id: i32) {
        let m = self.mobs.get_mut(&id).unwrap();
        let s = &mut m.beh.fauna.cat;
        let was_seated = s.seated;
        *s = CatState { next_search: s.next_search, ..CatState::default() };
        if was_seated {
            m.set_flag("Sitting", false);
        }
    }

    fn cat_relax(&mut self, id: i32, owner: usize) {
        let goal = self.players[owner].position;
        let position = self.mobs[&id].position;
        let occupied = self.mobs.iter().any(|(&o, m)| {
            o != id
                && m.name == "minecraft:cat"
                && m.beh.fauna.cat.relax != 0
                && distance_squared(m.position, goal) < 4.0
        });
        if occupied {
            self.mobs.get_mut(&id).unwrap().beh.fauna.cat.relax = 0;
            return;
        }
        if self.mobs[&id].beh.fauna.cat.seated {
            self.cat_stop(id);
        }
        let near = distance_squared(position, goal) < 2.5;
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * 1.1;
        let (heading, _) = self.steer_heading(id, goal, 1.1, false);
        let walk = if near {
            Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false }
        } else {
            Walk { heading: Some(heading), speed, swim_to: None, climber: false, hop: false }
        };
        self.walk(id, walk);
        let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.cat;
        if near {
            s.on_bed += 1;
            s.slept += 1;
            s.relax = if s.on_bed > 16 { 2 } else { 1 };
        } else {
            s.relax = 0;
        }
        if near && s.on_bed <= 16 {
            self.face(id, goal);
        }
    }

    /// `Player.stopSleeping` for the cats: a morning gift each from the cats that lay by the
    /// owner during a sleep of at least 100 ticks.
    pub(in crate::game) fn cats_wake_gift(&mut self, owner: usize, slept: u32) {
        if slept < 100 {
            return;
        }
        let uuid = self.players[owner].profile.uuid;
        let chance = gift_chance(self.world.time_of_day);
        let cats: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| {
                m.name == "minecraft:cat" && m.owner() == Some(uuid) && m.beh.fauna.cat.relax != 0
            })
            .map(|(&id, _)| id)
            .collect();
        for id in cats {
            let roll = self.mob_rng(id, |r| r.next_f32());
            if roll < chance {
                self.cat_gift_teleport(id);
                let (at, yaw) = {
                    let m = &self.mobs[&id];
                    (m.position, f64::from(m.rotation.yaw).to_radians())
                };
                let gift_at = Position { x: at.x - yaw.sin(), y: at.y, z: at.z + yaw.cos() };
                self.drop_loot_table("gameplay/cat_morning_gift", gift_at);
            }
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.cat;
            s.relax = 0;
            s.on_bed = 0;
            s.slept = 0;
        }
    }

    /// `CatRelaxOnOwnerGoal.giveMorningGift`: before the gift the cat jumps to a random spot
    /// within 5 blocks (2 vertically) of where it is (`randomTeleport`, never onto
    /// `#cat_does_not_teleport_to`, as leaves).
    fn cat_gift_teleport(&mut self, id: i32) {
        let old = self.mobs[&id].position;
        let (dx, dy, dz) =
            self.mob_rng(id, |r| (r.below(11) as f64 - 5.0, r.below(5) as f64 - 2.0, r.below(11) as f64 - 5.0));
        let (x, y, z) = (old.x.floor() + dx, old.y.floor() + dy, old.z.floor() + dz);
        if !self.teleport_mob(id, x, y, z) {
            return;
        }
        let now = self.mobs[&id].position;
        let below = BlockPos::new(now.x.floor() as i32, now.y.floor() as i32 - 1, now.z.floor() as i32);
        if self
            .state_at(below)
            .is_some_and(|s| tags::block_has_tag(s, "cat_does_not_teleport_to"))
        {
            self.mobs.get_mut(&id).unwrap().position = old;
        }
    }

    /// `CatSitOnBlockGoal`. True when the cat walks to or sits on furniture.
    fn cat_sit_on_block(&mut self, id: i32) -> bool {
        let ticks = self.ticks;
        let s = self.mobs[&id].beh.fauna.cat.clone();
        if let Some(pos) = s.furniture {
            let valid = self.state_at(pos).is_some_and(seat)
                && self.state_at(BlockPos::new(pos.x, pos.y + 1, pos.z)).is_some_and(BlockState::is_air);
            if !valid || ticks.saturating_sub(s.since) > SIT_MAX_TICKS {
                self.cat_stop(id);
                self.mobs.get_mut(&id).unwrap().beh.fauna.cat.next_search = ticks + 200;
                return false;
            }
            let at = Position {
                x: f64::from(pos.x) + 0.5,
                y: f64::from(pos.y + 1),
                z: f64::from(pos.z) + 0.5,
            };
            let position = self.mobs[&id].position;
            let flat = (at.x - position.x).hypot(at.z - position.z);
            if flat > 1.0 || (at.y - position.y).abs() > 1.5 {
                let (heading, _) = self.steer_heading(id, at, 1.1, false);
                let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * 1.1;
                self.walk(
                    id,
                    Walk { heading: Some(heading), speed, swim_to: None, climber: false, hop: false },
                );
                return true;
            }
            self.walk(id, Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false });
            let m = self.mobs.get_mut(&id).unwrap();
            if !m.beh.fauna.cat.seated {
                m.beh.fauna.cat.seated = true;
                m.set_flag("Sitting", true);
                self.announce_tame(id);
            }
            return true;
        }
        if ticks < s.next_search {
            return false;
        }
        let wait = self.mob_rng(id, |r| 200 + u64::from(r.below(200)));
        self.mobs.get_mut(&id).unwrap().beh.fauna.cat.next_search = ticks + wait;
        let at = self.mobs[&id].position;
        let (cx, cy, cz) = (at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32);
        let mut best: Option<(f64, BlockPos)> = None;
        for dx in -SIT_SEARCH..=SIT_SEARCH {
            for dz in -SIT_SEARCH..=SIT_SEARCH {
                for dy in -2..=1 {
                    let pos = BlockPos::new(cx + dx, cy + dy - 1, cz + dz);
                    let (Some(state), Some(above)) =
                        (self.state_at(pos), self.state_at(BlockPos::new(pos.x, pos.y + 1, pos.z)))
                    else {
                        continue;
                    };
                    if !above.is_air() || !seat(state) {
                        continue;
                    }
                    let d = f64::from(dx * dx + dz * dz + dy * dy);
                    if best.is_none_or(|(b, _)| d < b) {
                        best = Some((d, pos));
                    }
                }
            }
        }
        let Some((_, pos)) = best else {
            return false;
        };
        let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.cat;
        s.furniture = Some(pos);
        s.since = ticks;
        true
    }
}

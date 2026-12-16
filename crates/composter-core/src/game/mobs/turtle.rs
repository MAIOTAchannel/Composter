//! Turtle goals: `TurtleGoHomeGoal`, `TurtleLayEggGoal` and the egg of `TurtleBreedGoal`.
//!
//! The state is saved the way `Turtle.addAdditionalSaveData` does: `home_pos` (block position as an int array; a
//! turtle without one takes the block it stands on, like `readAdditionalSaveData` and `finalizeSpawn`) and `has_egg`.
//! Two turtles in love (fed seagrass, `#turtle_food`) do not bear a young: the first one carries an egg
//! (`setHasEgg(true)`, both get the 6000 tick cooldown, 1 to 7 experience; see the birth code in `mobs.rs`).
//!
//! * `TurtleLayEggGoal` (priority 1, speed 1.0): while it has an egg and is within 9 blocks of home, a `MoveToBlockGoal`
//!   (search 16, vertical 1, first start after `200 + nextInt(200)` ticks) looks for a sand block with air above and walks
//!   onto the air above it. Once there for a tick it starts laying (`layEggCounter` = 1) and counts up; every 5 ticks a
//!   sand block-break effect plays; past 200 it plays `entity.turtle.lay_egg`, places a `turtle_egg` with
//!   `1 + nextInt(4)` eggs on the block above, drops `has_egg` and puts the turtle in love for 600 ticks.
//!   The goal ends after 1200 try ticks, after a stay longer than `nextInt(nextInt(1200) + 1200) + 1200` ticks
//!   away from the target, if the block stops being valid, or if it loses the egg or strays 9 blocks from home.
//! * `TurtleGoHomeGoal` (priority 4, speed 1.0): an adult goes home whenever it has an egg and, by a 1 in 700 chance a
//!   tick, when it is 64 blocks or more from home. It sets `goingHome` (which stops the water preference of
//!   `getWalkTargetValue`) and walks to points `DefaultRandomPos.getPosTowards` picks (16, 3, within 18 degrees;
//!   else 8, 7, within 90 degrees; once outside 16 blocks and not onto water, 16, 5, within 90 degrees). It stops within 7
//!   blocks of home, when no point exists (stuck) or after 600 ticks within 16 blocks.
//! * A hatched baby takes the egg's block as its home.
//!
//! * `TurtleGoToWaterGoal` (priority 3, speed 1.0; the baby's 2.0 is chosen when the goal is built, before the age is
//!   read, so it never applies): a `MoveToBlockGoal` (search 24, vertical range 1 starting at -1, so it looks one block
//!   under the feet's layer, first start after `200 + nextInt(200)` ticks) for a water block. A baby on land always
//!   uses it, an adult only when it is not going home and has no egg. It ends in water, after 1200 try ticks or when
//!   the block stops being water.
//! * `TurtleTravelGoal` (priority 7, speed 1.0): a turtle in water with no egg and not going home picks a point up to
//!   512 blocks away (4 vertically, not above sea level - 1) and swims to it in hops of `getPosTowards(16, 3, ..,
//!   pi/10)` (else `8, 7, pi/2`) while the 68 x 68 blocks around the hop are loaded. While it travels, the
//!   navigation accepts only water as a stable destination (`TurtlePathNavigation.isStableDestination`). It ends
//!   when the hop is reached with no further one, when no hop exists, or when it goes home, falls in love or lays.
//!
//! Not modelled: the amphibious move control (`TurtleMoveControl`: the speed on land and in the water far from home).
//! `TurtleRandomStrollGoal` is the old wander.

use composter_data::{blocks, tags};
use composter_world::BlockPos;

use super::species::{Walk, is_water};
use crate::game::Game;
use crate::session::Position;


/// A goal in progress that walks to a block (`MoveToBlockGoal`).
#[derive(Clone, Copy, Debug)]
pub(in crate::game) struct LayRun {
    block: BlockPos,
    try_ticks: i32,
    max_stay: i32,
    reached: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(in crate::game) struct TurtleState {
    /// `Turtle.goingHome`.
    pub going_home: bool,
    stuck: bool,
    close_ticks: u32,
    /// The point `TurtleGoHomeGoal` is walking to.
    goal: Option<[f64; 3]>,
    lay: Option<LayRun>,
    /// `MoveToBlockGoal.nextStartTick`.
    next_start: i32,
    /// `Turtle.layEggCounter`.
    pub lay_counter: i32,
    /// `Turtle.isLayingEgg`.
    pub laying: bool,
    /// `TurtleGoToWaterGoal` in progress, and its `nextStartTick`.
    water: Option<WaterRun>,
    water_next_start: i32,
    /// `Turtle.travelPos` and `TurtleTravelGoal` state.
    pub(in crate::game) travel: Option<TravelRun>,
}

/// `TurtleGoToWaterGoal` (a `MoveToBlockGoal`).
#[derive(Clone, Copy, Debug)]
pub(in crate::game) struct WaterRun {
    block: BlockPos,
    try_ticks: i32,
}

/// `TurtleTravelGoal`.
#[derive(Clone, Copy, Debug)]
pub(in crate::game) struct TravelRun {
    /// `Turtle.travelPos`.
    pub target: BlockPos,
    goal: Option<[f64; 3]>,
    stuck: bool,
}

impl super::Mob {
    /// `Turtle.homePos`.
    pub(in crate::game) fn turtle_home(&self) -> Option<BlockPos> {
        match self.common.extra.get("home_pos") {
            Some(composter_nbt::Tag::IntArray(v)) if v.len() == 3 => Some(BlockPos::new(v[0], v[1], v[2])),
            _ => None,
        }
    }

    pub(in crate::game) fn set_turtle_home(&mut self, pos: BlockPos) {
        self.common.extra.insert("home_pos", composter_nbt::Tag::IntArray(vec![pos.x, pos.y, pos.z]));
    }
}

/// `BlockPos.closerToCenterThan`.
fn closer_than(home: BlockPos, at: Position, distance: f64) -> bool {
    let (dx, dy, dz) = (
        f64::from(home.x) + 0.5 - at.x,
        f64::from(home.y) + 0.5 - at.y,
        f64::from(home.z) + 0.5 - at.z,
    );
    dx * dx + dy * dy + dz * dz < distance * distance
}

impl Game {
    fn turtle_in_water(&self, id: i32) -> bool {
        let m = &self.mobs[&id];
        self.state_at(super::species::floor_pos(m.position, 0.1)).is_some_and(is_water)
    }

    /// `TurtleEggBlock.isSand`.
    fn is_sand_block(&self, pos: BlockPos) -> bool {
        self.state_at(pos).is_some_and(|s| tags::block_has_tag(s, "minecraft:sand"))
    }

    /// `TurtleLayEggGoal.isValidTarget`: sand with air above.
    fn lay_target_valid(&self, pos: BlockPos) -> bool {
        self.state_at(BlockPos::new(pos.x, pos.y + 1, pos.z)).is_some_and(blocks::is_air) && self.is_sand_block(pos)
    }

    /// `MoveToBlockGoal.findNearestBlock` (search range 16, vertical range 1).
    fn find_lay_block(&self, id: i32) -> Option<BlockPos> {
        self.find_move_block(id, 16, 0, 1, |g, pos| g.lay_target_valid(pos))
    }

    /// `MoveToBlockGoal.findNearestBlock`: the first valid block in the goal's search order.
    fn find_move_block(
        &self,
        id: i32,
        search: i32,
        vertical_start: i32,
        vertical: i32,
        valid: impl Fn(&Game, BlockPos) -> bool,
    ) -> Option<BlockPos> {
        let m = &self.mobs[&id];
        let origin = super::species::floor_pos(m.position, 0.0);
        let mut y = vertical_start;
        while y <= vertical {
            for r in 0..search {
                let mut x = 0;
                while x <= r {
                    let mut z = if x < r && x > -r { r } else { 0 };
                    while z <= r {
                        let pos = BlockPos::new(origin.x + x, origin.y + y - 1, origin.z + z);
                        if valid(self, pos) {
                            return Some(pos);
                        }
                        z = if z > 0 { -z } else { 1 - z };
                    }
                    x = if x > 0 { -x } else { 1 - x };
                }
            }
            y = if y > 0 { -y } else { 1 - y };
        }
        None
    }

    /// The goals of the turtle that need its home. True when one of them spent the tick.
    pub(in crate::game) fn tick_turtle(&mut self, id: i32) -> bool {
        let Some(m) = self.mobs.get_mut(&id) else {
            return false;
        };
        if m.turtle_home().is_none() {
            let here = super::species::floor_pos(m.position, 0.0);
            m.set_turtle_home(here);
        }
        let home = m.turtle_home().expect("home set");
        let (baby, has_egg) = (m.baby_ticks > 0, m.flag("has_egg"));
        // `Turtle.aiStep`: the sand effect while laying.
        {
            let t = self.mobs[&id].beh.fauna.turtle;
            if t.laying && t.lay_counter >= 1 && t.lay_counter % 5 == 0 {
                let pos = super::species::floor_pos(self.mobs[&id].position, 0.0);
                let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
                if self.is_sand_block(below)
                    && let Some(state) = self.state_at(below)
                {
                    self.send_level_event(2001, pos, state.0 as i32);
                }
            }
        }
        if self.rides.vehicle(id).is_some() {
            return false;
        }
        if self.tick_turtle_lay(id, home, has_egg) {
            return true;
        }
        if self.tick_turtle_water(id, baby, has_egg) {
            return true;
        }
        if self.tick_turtle_home(id, home, baby, has_egg) {
            return true;
        }
        self.tick_turtle_travel(id, has_egg)
    }

    /// `TurtleGoToWaterGoal.isValidTarget`.
    fn is_water_block(&self, pos: BlockPos) -> bool {
        self.state_at(pos).is_some_and(|s| blocks::name(s) == Some("minecraft:water"))
    }

    /// `TurtleGoToWaterGoal`.
    fn tick_turtle_water(&mut self, id: i32, baby: bool, has_egg: bool) -> bool {
        let position = self.mobs[&id].position;
        let in_water = self.turtle_in_water(id);
        let t = self.mobs[&id].beh.fauna.turtle;
        let mut run = t.water;
        if let Some(r) = run {
            // `canContinueToUse`.
            if in_water || r.try_ticks > 1200 || !self.is_water_block(r.block) {
                run = None;
            }
        } else if (baby && !in_water) || (!t.going_home && !in_water && !has_egg) {
            // `MoveToBlockGoal.canUse`.
            if t.water_next_start > 0 {
                self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.water_next_start -= 1;
            } else {
                let next = 200 + self.mob_rng(id, |r| r.below(200)) as i32;
                self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.water_next_start = next;
                if let Some(block) = self.find_move_block(id, 24, -1, 1, |g, pos| g.is_water_block(pos)) {
                    // `start`: the stay limit is drawn too (it is unused by this goal).
                    self.mob_rng(id, |r| {
                        let inner = r.below(1200) + 1200;
                        r.below(inner)
                    });
                    run = Some(WaterRun { block, try_ticks: 0 });
                }
            }
        }
        let Some(mut r) = run else {
            self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.water = None;
            return false;
        };
        // `tick`.
        let target = BlockPos::new(r.block.x, r.block.y + 1, r.block.z);
        if closer_than(target, position, 1.0) {
            r.try_ticks -= 1;
            self.walk(id, Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false });
        } else {
            r.try_ticks += 1;
            let at = Position { x: f64::from(target.x) + 0.5, y: f64::from(target.y), z: f64::from(target.z) + 0.5 };
            let heading = self.steer_heading_to(id, at, 1.0, 0, false).0;
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
            self.walk(id, Walk { heading: Some(heading), speed, swim_to: Some(at.y), climber: false, hop: false });
        }
        self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.water = Some(r);
        true
    }

    /// `TurtleTravelGoal`.
    fn tick_turtle_travel(&mut self, id: i32, has_egg: bool) -> bool {
        let position = self.mobs[&id].position;
        let in_water = self.turtle_in_water(id);
        let t = self.mobs[&id].beh.fauna.turtle;
        let mut run = t.travel;
        if let Some(r) = run {
            // `canContinueToUse`: the navigation is not done (a hop is under way), no stuck, nothing else to do.
            let hopping = r.goal.is_some_and(|g| (g[0] - position.x).hypot(g[2] - position.z) >= 1.0);
            if !hopping || r.stuck || t.going_home || self.mobs[&id].love_ticks > 0 || has_egg {
                run = None;
            }
        } else if !t.going_home && !has_egg && in_water {
            // `canUse`, then `start`.
            let (xt, yt, zt) = self.mob_rng(id, |r| (r.below(1025) as i32 - 512, r.below(9) as i32 - 4, r.below(1025) as i32 - 512));
            let sea = self.generator.sea_level();
            let yt = if f64::from(yt) + position.y > f64::from(sea - 1) { 0 } else { yt };
            let target = BlockPos::new(
                (f64::from(xt) + position.x).floor() as i32,
                (f64::from(yt) + position.y).floor() as i32,
                (f64::from(zt) + position.z).floor() as i32,
            );
            run = Some(TravelRun { target, goal: None, stuck: false });
        }
        let Some(mut r) = run else {
            self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.travel = None;
            return false;
        };
        // `tick`: the navigation is done at the start and whenever the hop is reached.
        let done = r.goal.is_none_or(|g| (g[0] - position.x).hypot(g[2] - position.z) < 1.0);
        if done {
            let at = Position { x: f64::from(r.target.x) + 0.5, y: f64::from(r.target.y), z: f64::from(r.target.z) + 0.5 };
            // `Turtle.travelPos` is set, so only water is a stable destination.
            self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.travel = Some(r);
            let mut next = self.random_pos_towards(id, 16, 3, at, std::f64::consts::PI / 10.0);
            if next.is_none() {
                next = self.random_pos_towards(id, 8, 7, at, std::f64::consts::FRAC_PI_2);
            }
            if let Some(p) = next {
                let (xc, zc) = (p[0].floor() as i32, p[2].floor() as i32);
                let loaded = ((xc - 34) >> 4..=(xc + 34) >> 4).all(|cx| {
                    ((zc - 34) >> 4..=(zc + 34) >> 4).all(|cz| self.chunks.is_loaded(composter_world::ChunkPos { x: cx, z: cz }))
                });
                if !loaded {
                    next = None;
                }
            }
            let Some(p) = next else {
                r.stuck = true;
                self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.travel = Some(r);
                return true;
            };
            r.goal = Some(p);
        }
        if let Some(g) = r.goal {
            let at = Position { x: g[0], y: g[1], z: g[2] };
            let heading = self.steer_heading_to(id, at, 1.0, 0, false).0;
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
            self.walk(id, Walk { heading: Some(heading), speed, swim_to: Some(at.y), climber: false, hop: false });
        }
        self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.travel = Some(r);
        true
    }

    /// `TurtleLayEggGoal`.
    fn tick_turtle_lay(&mut self, id: i32, home: BlockPos, has_egg: bool) -> bool {
        let position = self.mobs[&id].position;
        let near_home = closer_than(home, position, 9.0);
        let mut run = self.mobs[&id].beh.fauna.turtle.lay;
        if let Some(r) = run {
            // `canContinueToUse`.
            if !(r.try_ticks >= -r.max_stay
                && r.try_ticks <= 1200
                && self.lay_target_valid(r.block)
                && has_egg
                && near_home)
            {
                run = None;
            }
        } else if has_egg && near_home {
            // `MoveToBlockGoal.canUse`.
            if self.mobs[&id].beh.fauna.turtle.next_start > 0 {
                self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.next_start -= 1;
            } else {
                let next = 200 + self.mob_rng(id, |r| r.below(200)) as i32;
                self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.next_start = next;
                if let Some(block) = self.find_lay_block(id) {
                    // `start`.
                    let max_stay = self.mob_rng(id, |r| {
                        let inner = r.below(1200) + 1200;
                        r.below(inner) as i32 + 1200
                    });
                    run = Some(LayRun { block, try_ticks: 0, max_stay, reached: false });
                }
            }
        }
        let Some(mut r) = run else {
            self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.lay = None;
            return false;
        };
        // `tick`.
        let target = BlockPos::new(r.block.x, r.block.y + 1, r.block.z);
        if !closer_than(target, position, 1.0) {
            r.reached = false;
            r.try_ticks += 1;
        } else {
            r.reached = true;
            r.try_ticks -= 1;
        }
        let at = Position { x: f64::from(target.x) + 0.5, y: f64::from(target.y), z: f64::from(target.z) + 0.5 };
        if !r.reached {
            let heading = self.steer_heading_to(id, at, 1.0, 0, false).0;
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
            self.walk(id, Walk { heading: Some(heading), speed, swim_to: None, climber: false, hop: false });
        } else {
            self.walk(id, Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false });
        }
        let in_water = self.turtle_in_water(id);
        if !in_water && r.reached {
            let counter = self.mobs[&id].beh.fauna.turtle.lay_counter;
            if counter < 1 {
                let t = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.turtle;
                t.laying = true;
                t.lay_counter = 1;
            } else if counter > 200 {
                self.turtle_lays_egg(id, r.block);
            }
            let t = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.turtle;
            if t.laying {
                t.lay_counter += 1;
            }
        }
        self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.lay = Some(r);
        true
    }

    /// The end of `TurtleLayEggGoal.tick`.
    fn turtle_lays_egg(&mut self, id: i32, sand: BlockPos) {
        let at = self.mobs[&id].position;
        let pitch = 0.9 + self.rng.next_f32() * 0.2;
        self.world_sound("minecraft:entity.turtle.lay_egg", at, 0.3, pitch);
        let eggs = 1 + self.mob_rng(id, |r| r.below(4));
        let pos = BlockPos::new(sand.x, sand.y + 1, sand.z);
        let eggs = eggs.to_string();
        if let Some(state) = blocks::state_from_properties("minecraft:turtle_egg", &[("eggs", &eggs)]) {
            self.put_block(pos, state);
        }
        let m = self.mobs.get_mut(&id).unwrap();
        m.set_flag("has_egg", false);
        m.love_ticks = 600;
        let t = &mut m.beh.fauna.turtle;
        t.laying = false;
        t.lay_counter = 0;
    }

    /// `TurtleGoHomeGoal`.
    fn tick_turtle_home(&mut self, id: i32, home: BlockPos, baby: bool, has_egg: bool) -> bool {
        let position = self.mobs[&id].position;
        let t = self.mobs[&id].beh.fauna.turtle;
        if !t.going_home {
            // `canUse`.
            let use_it = if baby {
                false
            } else if has_egg {
                true
            } else {
                self.mob_rng(id, |r| r.below(700)) == 0 && !closer_than(home, position, 64.0)
            };
            if !use_it {
                return false;
            }
            let t = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.turtle;
            t.going_home = true;
            t.stuck = false;
            t.close_ticks = 0;
            t.goal = None;
        } else if closer_than(home, position, 7.0) || t.stuck || t.close_ticks > 600 || baby {
            // `canContinueToUse` is false.
            let t = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.turtle;
            t.going_home = false;
            t.goal = None;
            return false;
        }
        // `tick`.
        let close = closer_than(home, position, 16.0);
        if close {
            self.mobs.get_mut(&id).unwrap().beh.fauna.turtle.close_ticks += 1;
        }
        let goal = self.mobs[&id].beh.fauna.turtle.goal;
        let done = goal.is_none_or(|g| (g[0] - position.x).hypot(g[2] - position.z) < 1.0);
        let goal = if done {
            let home_at = Position { x: f64::from(home.x) + 0.5, y: f64::from(home.y), z: f64::from(home.z) + 0.5 };
            let mut next = self.random_pos_towards(id, 16, 3, home_at, std::f64::consts::PI / 10.0);
            if next.is_none() {
                next = self.random_pos_towards(id, 8, 7, home_at, std::f64::consts::FRAC_PI_2);
            }
            if let Some(p) = next
                && !close
                && !self
                    .state_at(BlockPos::new(p[0].floor() as i32, p[1].floor() as i32, p[2].floor() as i32))
                    .is_some_and(|s| blocks::name(s) == Some("minecraft:water"))
            {
                next = self.random_pos_towards(id, 16, 5, home_at, std::f64::consts::FRAC_PI_2);
            }
            let t = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.turtle;
            if next.is_none() {
                t.stuck = true;
            }
            t.goal = next;
            next
        } else {
            goal
        };
        if let Some(g) = goal {
            let at = Position { x: g[0], y: g[1], z: g[2] };
            let heading = self.steer_heading_to(id, at, 1.0, 0, false).0;
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
            self.walk(id, Walk { heading: Some(heading), speed, swim_to: Some(at.y), climber: false, hop: false });
        }
        true
    }

    /// A baby hatched from the egg at `pos` takes it as its home (`TurtleEggBlock.spawnTurtle`).
    pub(in crate::game) fn hatched_turtle(&mut self, id: i32, pos: BlockPos) {
        if let Some(m) = self.mobs.get_mut(&id) {
            m.set_turtle_home(pos);
        }
    }
}


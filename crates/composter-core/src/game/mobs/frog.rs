//! Frogs and tadpoles (`Frog`, `ShootTongue`, `Tadpole`).
//!
//! * A frog's `variant` is chosen where it spawns: the cold variant in the biomes of
//!   `#minecraft:spawns_cold_variant_frogs`, the warm one in `#spawns_warm_variant_frogs`, the
//!   temperate one elsewhere. Java gets the registry entry (cold 0, temperate 1, warm 2),
//!   Bedrock its own numbering (temperate 0, cold 1, warm 2).
//! * `FrogAttackablesSensor`: a slime or a magma cube of size 1 within 10 blocks is food. The
//!   frog walks up to it at twice its pace, shoots the tongue within 1.75 blocks (pose
//!   `using_tongue`, the target is pulled in at 0.75), and 6 ticks later eats it. A magma cube
//!   eaten by a frog leaves a froglight (`entities/magma_cube`): ochre for a temperate frog,
//!   pearlescent for a warm one, verdant for a cold one. A slime leaves what a slime leaves.
//! * A tadpole swims about, grows for 24000 ticks (`Age`; a slimeball adds a tenth of the time
//!   it still needs, a golden dandelion locks the age) and then becomes a frog of the variant of
//!   its biome. A tadpole is always "from a bucket" (it never despawns).
//!
//! * Two frogs fed a slimeball do not leave a baby: the mother becomes pregnant (`Pregnant`),
//!   walks to the shore within 8 blocks and lays frogspawn on water with air above it
//!   (`TryLaySpawnOnFluidNearLand`). Frogspawn hatches after 3600 to 12000 ticks into 2 to 5
//!   persistent tadpoles, and breaks when its water is gone.
//!
//! * `LongJumpToPreferredBlock` (`frog_pick_jump`): every 100 to 140 ticks an idle frog on land
//!   picks a landing cell within 4 blocks (2 up or down) that a walk cannot reach, preferring
//!   lily pads and big dripleaf half of the time, crouches 40 ticks (pose `long_jumping` begins at
//!   the leap), leaps with `LongJumpUtil`'s vector (angles 65 to 80, maximum 0.42 * 3.5714288)
//!   and lands with its horizontal speed cut to a tenth.
//! * `Croak` (pose `croaking`, 60 ticks) takes 3 of the 7 idle `RunOne` weights.
//!
//! A frog does not pick up items in vanilla either (`Frog` has no `canPickUpLoot` goal).

use composter_data::tags;
use composter_world::{BlockPos, BlockState};

use super::super::Game;
use super::species::{Walk, floor_pos, is_water};
use super::breeze::jump_vector_max;
use super::pathfinder::path_type::PathType;
use super::{Mob, distance_squared};
use crate::session::{ExtraValue, Hand, MobPose, Position, SpeciesPose, Velocity};

pub(in crate::game) const FROGSPAWN: &str = "minecraft:frogspawn";

pub(in crate::game) const NAME: &str = "minecraft:frog";
pub(in crate::game) const TADPOLE: &str = "minecraft:tadpole";

const CROAK_TICKS: u32 = 60;
const PREFER_JUMP_TO: &str = "frog_prefer_jump_to";
const TONGUE_RANGE: f64 = 1.75;
const SEARCH_RANGE: f64 = 10.0;
const TADPOLE_GROWTH: i32 = 24_000;
const POSE_USING_TONGUE: u8 = 9;
const POSE_LONG_JUMPING: u8 = 6;
const POSE_CROAKING: u8 = 8;
const GRAVITY: f64 = 0.08;
/// MAX_JUMP_VELOCITY_MULTIPLIER times the 0.42 jump strength of a frog.
const MAX_JUMP_VELOCITY: f64 = 0.42 * 3.571_428_8;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Phase {
    #[default]
    Idle,
    Move,
    Catch,
    Eat,
    /// `LongJumpToRandomPos`: crouched for 40 ticks before the leap.
    Prepare,
    /// `LongJumpMidJump`: in the air, pose `long_jumping`.
    Air,
    /// `Croak`: pose `croaking` for 60 ticks.
    Croak,
}

/// Working state of a frog (not saved).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct FrogState {
    phase: Phase,
    target: Option<i32>,
    timer: u32,
    next_search: u64,
    /// `LONG_JUMP_COOLDOWN_TICKS` as the tick it ends (0 = not drawn yet).
    jump_ready: u64,
    jump_target: Option<BlockPos>,
    jump_velocity: [f64; 3],
    jump_origin: Option<Position>,
    next_croak: u64,
}

/// The frog variant of a biome (`frog_variant` spawn conditions).
pub(in crate::game) fn variant_of_biome(biome: &str) -> &'static str {
    const COLD: &[&str] = &[
        "minecraft:snowy_plains",
        "minecraft:ice_spikes",
        "minecraft:frozen_peaks",
        "minecraft:jagged_peaks",
        "minecraft:snowy_slopes",
        "minecraft:frozen_ocean",
        "minecraft:deep_frozen_ocean",
        "minecraft:grove",
        "minecraft:deep_dark",
        "minecraft:frozen_river",
        "minecraft:snowy_taiga",
        "minecraft:snowy_beach",
        "minecraft:the_end",
        "minecraft:end_highlands",
        "minecraft:end_midlands",
        "minecraft:small_end_islands",
        "minecraft:end_barrens",
    ];
    const WARM: &[&str] = &[
        "minecraft:desert",
        "minecraft:warm_ocean",
        "minecraft:jungle",
        "minecraft:sparse_jungle",
        "minecraft:bamboo_jungle",
        "minecraft:savanna",
        "minecraft:savanna_plateau",
        "minecraft:windswept_savanna",
        "minecraft:nether_wastes",
        "minecraft:soul_sand_valley",
        "minecraft:crimson_forest",
        "minecraft:warped_forest",
        "minecraft:basalt_deltas",
        "minecraft:badlands",
        "minecraft:eroded_badlands",
        "minecraft:wooded_badlands",
        "minecraft:mangrove_swamp",
    ];
    if COLD.contains(&biome) {
        "minecraft:cold"
    } else if WARM.contains(&biome) {
        "minecraft:warm"
    } else {
        "minecraft:temperate"
    }
}

/// The froglight a frog of `variant` leaves behind a magma cube.
pub(in crate::game) fn froglight_of(variant: &str) -> &'static str {
    match variant {
        "minecraft:warm" => "minecraft:pearlescent_froglight",
        "minecraft:cold" => "minecraft:verdant_froglight",
        _ => "minecraft:ochre_froglight",
    }
}

impl Mob {
    pub(in crate::game) fn frog_variant(&self) -> &str {
        self.common.extra.get_str("variant").unwrap_or("minecraft:temperate")
    }

    /// The Java registry id and the Bedrock id of the variant.
    fn frog_variant_ids(&self) -> (i32, i32) {
        match self.frog_variant() {
            "minecraft:cold" => (0, 1),
            "minecraft:warm" => (2, 2),
            _ => (1, 0),
        }
    }

    pub(in crate::game) fn frog_bedrock_variant(&self) -> i32 {
        self.frog_variant_ids().1
    }

    pub(in crate::game) fn frog_pose(&self) -> SpeciesPose {
        let pose = match self.beh.fauna.frog.phase {
            Phase::Catch | Phase::Eat => POSE_USING_TONGUE,
            Phase::Air => POSE_LONG_JUMPING,
            Phase::Croak => POSE_CROAKING,
            _ => 0,
        };
        SpeciesPose::Pose(pose)
    }

    /// Variant and tongue target as entity data.
    pub(in crate::game) fn frog_data(&self, pose: MobPose) -> MobPose {
        let s = &self.beh.fauna.frog;
        let target = matches!(s.phase, Phase::Move | Phase::Catch | Phase::Eat)
            .then_some(s.target)
            .flatten();
        pose.with_extra("Frog", "DATA_VARIANT_ID", ExtraValue::Registry(self.frog_variant_ids().0))
            .with_extra("Frog", "DATA_TONGUE_TARGET_ID", ExtraValue::Optional(target))
    }

    pub(in crate::game) fn tadpole_age(&self) -> i32 {
        self.common.extra.get_i32("Age").unwrap_or(0)
    }
}

impl Game {
    /// `Frog.finalizeSpawn`: the variant of the biome.
    pub(super) fn init_frog(&mut self, id: i32) {
        let at = self.mobs[&id].position;
        let variant = self
            .biome_at(floor_pos(at, 0.0))
            .map_or("minecraft:temperate", |b| variant_of_biome(&b));
        self.mobs.get_mut(&id).unwrap().common.extra.insert("variant", variant);
    }

    /// The tongue of a frog. True when the frog spent the tick on it.
    pub(super) fn tick_frog(&mut self, id: i32) -> bool {
        let phase = self.mobs[&id].beh.fauna.frog.phase;
        match phase {
            Phase::Idle => {
                if self.ticks < self.mobs[&id].beh.fauna.frog.next_search
                    || self.mobs[&id].baby_ticks > 0
                {
                    return false;
                }
                self.mobs.get_mut(&id).unwrap().beh.fauna.frog.next_search = self.ticks + 10;
                if self.mobs[&id].flag("Pregnant") && self.frog_lay_spawn(id) {
                    return true;
                }
                let food = self
                    .nearby_mobs(id, SEARCH_RANGE, |m| {
                        matches!(m.name, "minecraft:slime" | "minecraft:magma_cube") && m.size == 1
                    })
                    .into_iter()
                    .next();
                let Some((foe, _)) = food else {
                    return self.frog_idle_extras(id);
                };
                let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.frog;
                s.phase = Phase::Move;
                s.target = Some(foe.id);
                s.timer = 0;
                true
            }
            Phase::Move => {
                let s = self.mobs[&id].beh.fauna.frog.clone();
                let Some(target) = s.target.filter(|t| self.mobs.get(t).is_some_and(Mob::alive))
                else {
                    self.frog_reset(id);
                    return false;
                };
                if s.timer >= 100 {
                    self.frog_reset(id);
                    return false;
                }
                self.mobs.get_mut(&id).unwrap().beh.fauna.frog.timer += 1;
                let (position, at) = (self.mobs[&id].position, self.mobs[&target].position);
                if distance_squared(position, at).sqrt() < TONGUE_RANGE {
                    let (dx, dz) = (position.x - at.x, position.z - at.z);
                    let length = dx.hypot(dz).max(1.0e-6);
                    let m = self.mobs.get_mut(&target).unwrap();
                    m.velocity.x = dx / length * 0.75;
                    m.velocity.z = dz / length * 0.75;
                    self.world_sound("entity.frog.tongue", position, 2.0, 1.0);
                    let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.frog;
                    s.phase = Phase::Catch;
                    s.timer = 0;
                    self.face(id, at);
                    return true;
                }
                let (heading, _) = self.steer_heading(id, at, 2.0, true);
                let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * 2.0;
                self.walk(
                    id,
                    Walk { heading: Some(heading), speed, swim_to: None, climber: false, hop: true },
                );
                true
            }
            Phase::Catch => {
                let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.frog;
                s.timer += 1;
                if s.timer > 6 {
                    s.phase = Phase::Eat;
                    self.frog_eat(id);
                }
                true
            }
            Phase::Eat => {
                let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.frog;
                s.timer += 1;
                if s.timer >= 10 {
                    self.frog_reset(id);
                }
                true
            }
            Phase::Prepare => self.frog_prepare_jump(id),
            Phase::Air => self.frog_in_air(id),
            Phase::Croak => {
                let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.frog;
                s.timer += 1;
                if s.timer >= CROAK_TICKS {
                    s.phase = Phase::Idle;
                    s.timer = 0;
                }
                true
            }
        }
    }

    /// What an idle frog does when there is nothing to eat: `LongJumpToPreferredBlock` once its
    /// cooldown ends, otherwise `Croak` (weight 3 of the 7 of the idle `RunOne`). True when it
    /// spent the tick.
    fn frog_idle_extras(&mut self, id: i32) -> bool {
        let (on_ground, position) = {
            let m = &self.mobs[&id];
            (m.on_ground, m.position)
        };
        let in_water = self.state_at(floor_pos(position, 0.0)).is_some_and(is_water);
        if !on_ground || in_water {
            return false;
        }
        let now = self.ticks;
        if self.mobs[&id].beh.fauna.frog.jump_ready == 0 {
            let wait = self.frog_jump_wait(id);
            self.mobs.get_mut(&id).unwrap().beh.fauna.frog.jump_ready = now + wait;
        }
        if now >= self.mobs[&id].beh.fauna.frog.jump_ready && !self.mobs[&id].flag("Pregnant") {
            // Whatever happens next the cooldown restarts at half the time between jumps.
            let half = self.frog_jump_wait(id) / 2;
            self.mobs.get_mut(&id).unwrap().beh.fauna.frog.jump_ready = now + half;
            if let Some((target, velocity)) = self.frog_pick_jump(id) {
                let at = Position {
                    x: f64::from(target.x) + 0.5,
                    y: f64::from(target.y) + 0.5,
                    z: f64::from(target.z) + 0.5,
                };
                self.face(id, at);
                let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.frog;
                s.phase = Phase::Prepare;
                s.jump_target = Some(target);
                s.jump_velocity = velocity;
                s.jump_origin = Some(position);
                s.timer = 0;
                return true;
            }
        }
        if now >= self.mobs[&id].beh.fauna.frog.next_croak {
            self.mobs.get_mut(&id).unwrap().beh.fauna.frog.next_croak = now + 20;
            // `RunOne` weights: stroll 1, look target 1, croak 3, on ground 2.
            if self.mob_rng(id, |r| r.below(7)) < 3 {
                self.world_sound("entity.frog.ambient", position, 1.0, 1.0);
                let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.frog;
                s.phase = Phase::Croak;
                s.timer = 0;
                return true;
            }
        }
        false
    }

    /// `TIME_BETWEEN_LONG_JUMPS`: 100 to 140 ticks.
    fn frog_jump_wait(&mut self, id: i32) -> u64 {
        100 + u64::from(self.mob_rng(id, |r| r.below(41)))
    }

    /// `FrogAi.isAcceptableLandingSpot`.
    pub(in crate::game) fn frog_acceptable_landing(&self, target: BlockPos) -> bool {
        let below = BlockPos::new(target.x, target.y - 1, target.z);
        let above = BlockPos::new(target.x, target.y + 1, target.z);
        let fluid = |p: BlockPos| self.state_at(p).is_none_or(|s| composter_data::blocks::fluid(s).is_some());
        if fluid(target) || fluid(below) || fluid(above) {
            return false;
        }
        let (Some(here), Some(under)) = (self.state_at(target), self.state_at(below)) else {
            return false;
        };
        if tags::block_has_tag(here, PREFER_JUMP_TO) || tags::block_has_tag(under, PREFER_JUMP_TO) {
            return true;
        }
        let ty = self.path_type_for(NAME, [target.x, target.y, target.z]);
        let ty_below = self.path_type_for(NAME, [below.x, below.y, below.z]);
        if ty == PathType::Trapdoor || (here == BlockState::AIR && ty_below == PathType::Trapdoor) {
            return true;
        }
        // `LongJumpToRandomPos.defaultAcceptableLandingSpot`.
        composter_data::blocks::is_solid_render(under) && ty.malus() == 0.0
    }

    /// `LongJumpToPreferredBlock.pickCandidate`: a landing cell within 4 blocks and 2 up or down,
    /// drawn by squared distance as the weight; half of the time the cells over a preferred block
    /// (lily pad, big dripleaf) come first. The leap must not be one a walk reaches. Returns the
    /// cell and the launch velocity.
    fn frog_pick_jump(&mut self, id: i32) -> Option<(BlockPos, [f64; 3])> {
        let position = self.mobs[&id].position;
        let origin = floor_pos(position, 0.0);
        let mut candidates: Vec<(BlockPos, u32)> = Vec::new();
        for dx in -4..=4 {
            for dy in -2..=2 {
                for dz in -4..=4 {
                    // `isAcceptableLandingPosition`: never straight above or below.
                    if dx == 0 && dz == 0 {
                        continue;
                    }
                    let weight = (dx * dx + dy * dy + dz * dz) as u32;
                    candidates.push((BlockPos::new(origin.x + dx, origin.y + dy, origin.z + dz), weight));
                }
            }
        }
        let wants_preferred = self.mob_rng(id, |r| r.next_f32()) < 0.5;
        let mut preferred: Vec<BlockPos> = Vec::new();
        let mut others: Vec<BlockPos> = Vec::new();
        // Weighted draw without replacement, 60 cells at most.
        for _ in 0..60 {
            if candidates.is_empty() {
                break;
            }
            let total: u32 = candidates.iter().map(|c| c.1).sum();
            let mut pick = self.mob_rng(id, |r| r.below(total.max(1)));
            let at = candidates
                .iter()
                .position(|c| {
                    if pick < c.1 {
                        true
                    } else {
                        pick -= c.1;
                        false
                    }
                })
                .unwrap_or(0);
            let (cell, _) = candidates.remove(at);
            let below = BlockPos::new(cell.x, cell.y - 1, cell.z);
            if wants_preferred
                && self.state_at(below).is_some_and(|s| tags::block_has_tag(s, PREFER_JUMP_TO))
            {
                preferred.push(cell);
            } else {
                others.push(cell);
            }
        }
        let mut angles = [65.0, 70.0, 75.0, 80.0];
        let mut path_checks = 0;
        for cell in preferred.into_iter().chain(others) {
            if !self.frog_acceptable_landing(cell) {
                continue;
            }
            let to = Position {
                x: f64::from(cell.x) + 0.5,
                y: f64::from(cell.y) + 0.5,
                z: f64::from(cell.z) + 0.5,
            };
            self.mob_rng(id, |r| {
                for i in (1..angles.len()).rev() {
                    angles.swap(i, r.below(i as u32 + 1) as usize);
                }
            });
            let velocity =
                angles.iter().find_map(|&a| jump_vector_max(position, to, a, MAX_JUMP_VELOCITY));
            let Some(velocity) = velocity else {
                continue;
            };
            // Only a spot a walk cannot reach is worth the leap (`path.canReach()`).
            path_checks += 1;
            if path_checks > 8 {
                return None;
            }
            let reachable =
                self.plan_path(id, [cell.x, cell.y, cell.z], 0).is_some_and(|p| p.can_reach());
            if !reachable {
                return Some((cell, velocity));
            }
        }
        None
    }

    /// `LongJumpToRandomPos.tick`: 40 ticks of preparation (the frog must stay put), then the
    /// leap.
    fn frog_prepare_jump(&mut self, id: i32) -> bool {
        let (origin, velocity, target) = {
            let s = &self.mobs[&id].beh.fauna.frog;
            (s.jump_origin, s.jump_velocity, s.jump_target)
        };
        let position = self.mobs[&id].position;
        let moved = origin.is_none_or(|o| distance_squared(o, position) > 1.0e-6);
        let in_water = self.state_at(floor_pos(position, 0.0)).is_some_and(is_water);
        if moved || in_water || target.is_none() {
            self.frog_end_jump(id, false);
            return false;
        }
        let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.frog;
        s.timer += 1;
        if s.timer >= 40 {
            s.phase = Phase::Air;
            s.timer = 0;
            let m = self.mobs.get_mut(&id).unwrap();
            m.velocity = Velocity { x: velocity[0], y: velocity[1], z: velocity[2] };
            m.on_ground = false;
            self.world_sound("entity.frog.long_jump", position, 1.0, 1.0);
        }
        true
    }

    /// `LongJumpMidJump`: no friction, only gravity, until the frog lands (100 ticks at most).
    fn frog_in_air(&mut self, id: i32) -> bool {
        let (body, v) = {
            let m = &self.mobs[&id];
            (m.bbox(), m.velocity)
        };
        let blocked = self.move_with_collision(id, body, [v.x, v.y, v.z], false);
        let m = self.mobs.get_mut(&id).unwrap();
        m.velocity = Velocity {
            x: if blocked[0] { 0.0 } else { v.x },
            y: if blocked[1] { 0.0 } else { v.y - GRAVITY },
            z: if blocked[2] { 0.0 } else { v.z },
        };
        let on_ground = m.on_ground;
        let s = &mut m.beh.fauna.frog;
        s.timer += 1;
        let landed = on_ground && s.timer > 1;
        if landed || s.timer >= 100 {
            self.frog_end_jump(id, landed);
        }
        true
    }

    /// `LongJumpMidJump.stop`: the landing is slowed to a tenth and the cooldown restarts.
    fn frog_end_jump(&mut self, id: i32, landed: bool) {
        let at = self.mobs[&id].position;
        let wait = self.frog_jump_wait(id);
        let now = self.ticks;
        let m = self.mobs.get_mut(&id).unwrap();
        if landed {
            m.velocity.x *= 0.1;
            m.velocity.z *= 0.1;
        }
        let s = &mut m.beh.fauna.frog;
        s.phase = Phase::Idle;
        s.timer = 0;
        s.jump_target = None;
        s.jump_origin = None;
        s.jump_ready = now + if landed { wait } else { wait / 2 };
        if landed {
            self.world_sound("entity.frog.step", at, 2.0, 1.0);
        }
    }

    /// `TryLaySpawnOnFluidNearLand` (with `GoToWantedItem`-like walking): a pregnant frog on land
    /// looks for water within 8 blocks, walks to the shore and lays frogspawn on the water.
    /// True when the frog spent the tick walking.
    fn frog_lay_spawn(&mut self, id: i32) -> bool {
        let (position, on_ground) = {
            let m = &self.mobs[&id];
            (m.position, m.on_ground)
        };
        let here = floor_pos(position, 0.0);
        if on_ground
            && !self.state_at(here).is_some_and(is_water)
            && let Some(spot) = self.frogspawn_spot(here)
        {
            if let Some(state) = composter_data::blocks::default_state(FROGSPAWN) {
                self.put_block(spot, state);
            }
            let at = Position { x: f64::from(spot.x) + 0.5, y: f64::from(spot.y), z: f64::from(spot.z) + 0.5 };
            self.world_sound("entity.frog.lay_spawn", at, 1.0, 1.0);
            self.mobs.get_mut(&id).unwrap().set_flag("Pregnant", false);
            return false;
        }
        // Find the nearest shore water to walk to.
        let mut best: Option<(i32, BlockPos)> = None;
        for dx in -8..=8 {
            for dz in -8..=8 {
                for dy in -2..=2 {
                    let p = BlockPos::new(here.x + dx, here.y - 1 + dy, here.z + dz);
                    if self.frogspawn_supported(p) {
                        let d = dx * dx + dz * dz + dy * dy;
                        if best.is_none_or(|(b, _)| d < b) {
                            best = Some((d, p));
                        }
                    }
                }
            }
        }
        let Some((_, water)) = best else {
            return false;
        };
        let at = Position { x: f64::from(water.x) + 0.5, y: f64::from(water.y), z: f64::from(water.z) + 0.5 };
        let (heading, _) = self.steer_heading(id, at, 2.0, true);
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
        self.walk(id, Walk { heading: Some(heading), speed, swim_to: None, climber: false, hop: true });
        self.mobs.get_mut(&id).unwrap().beh.fauna.frog.next_search = self.ticks;
        true
    }

    /// Whether frogspawn may float on `pos`: water with air above it (`SUPPORTS_FROGSPAWN`).
    fn frogspawn_supported(&self, pos: BlockPos) -> bool {
        self.state_at(pos).is_some_and(is_water)
            && self
                .state_at(BlockPos::new(pos.x, pos.y + 1, pos.z))
                .is_some_and(|s| s == BlockState::AIR)
    }

    /// The block the frog lays frogspawn on: one of the four neighbours of the block below it
    /// that holds water with air above.
    fn frogspawn_spot(&self, here: BlockPos) -> Option<BlockPos> {
        let below = BlockPos::new(here.x, here.y - 1, here.z);
        [(1, 0), (-1, 0), (0, 1), (0, -1)].into_iter().find_map(|(dx, dz)| {
            let n = BlockPos::new(below.x + dx, below.y, below.z + dz);
            self.frogspawn_supported(n).then(|| BlockPos::new(n.x, n.y + 1, n.z))
        })
    }

    /// `FrogspawnBlock.onPlace`: schedules the hatching.
    pub(in crate::game) fn schedule_frogspawn(&mut self, pos: BlockPos) {
        let delay = 3600 + u64::from(self.rng.below(12_000 - 3600));
        self.chunks.schedule_tick(pos, FROGSPAWN, delay);
    }

    /// `FrogspawnBlock.tick`: hatches 2 to 5 tadpoles, or breaks when it lost its water.
    pub(in crate::game) fn tick_frogspawn(&mut self, pos: BlockPos) {
        let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
        let held = self.state_at(below).is_some_and(is_water);
        self.put_block(pos, BlockState::AIR);
        if !held {
            return;
        }
        let centre = Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y), z: f64::from(pos.z) + 0.5 };
        self.world_sound("block.frogspawn.hatch", centre, 1.0, 1.0);
        let Some(kind) = composter_data::entities::id(TADPOLE) else {
            return;
        };
        for _ in 0..2 + self.rng.below(4) {
            let fx = f64::from(self.rng.next_f32()).clamp(0.2, 0.8);
            let fz = f64::from(self.rng.next_f32()).clamp(0.2, 0.8);
            let at = Position { x: f64::from(pos.x) + fx, y: f64::from(pos.y) - 0.5, z: f64::from(pos.z) + fz };
            if let Some(t) = self.spawn_baby_mob(kind, at) {
                self.mobs.get_mut(&t).unwrap().persistence_required = true;
            }
        }
    }

    fn frog_reset(&mut self, id: i32) {
        let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.frog;
        s.phase = Phase::Idle;
        s.target = None;
        s.timer = 0;
        s.next_search = self.ticks + 100;
    }

    /// `ShootTongue.eatEntity`: the frog hits the target for its attack damage.
    fn frog_eat(&mut self, id: i32) {
        let (position, target) = {
            let m = &self.mobs[&id];
            (m.position, m.beh.fauna.frog.target)
        };
        self.world_sound("entity.frog.eat", position, 2.0, 1.0);
        let Some(target) = target else {
            return;
        };
        let Some(prey) = self.mobs.get(&target).filter(|m| m.alive()) else {
            return;
        };
        let (name, at) = (prey.name, prey.position);
        let variant = self.mobs[&id].frog_variant().to_owned();
        self.hurt_mob_by(id, target, position, 10.0);
        if name == "minecraft:magma_cube"
            && self.mobs.get(&target).is_none_or(|m| !m.alive())
            && let Some(item) = composter_data::items::id(froglight_of(&variant))
        {
            self.drop_stack(at, item, 1);
        }
    }

    /// `Tadpole.aiStep`: growing up. True when the tadpole became a frog.
    pub(super) fn tick_tadpole(&mut self, id: i32) -> bool {
        let m = self.mobs.get_mut(&id).unwrap();
        if m.flag("AgeLocked") {
            return false;
        }
        let age = m.tadpole_age() + 1;
        m.common.extra.insert("Age", age);
        if age >= TADPOLE_GROWTH {
            self.tadpole_grows_up(id);
            return true;
        }
        false
    }

    fn tadpole_grows_up(&mut self, id: i32) {
        let Some(frog) = self.convert_mob_because(id, NAME, "METAMORPHOSIS") else {
            return;
        };
        if let Some(m) = self.mobs.get_mut(&frog) {
            m.persistence_required = true;
            m.baby_ticks = 0;
        }
        let at = self.mobs[&frog].position;
        self.world_sound("entity.tadpole.grow_up", at, 0.15, 1.0);
    }

    /// A click on a tadpole: a slimeball feeds it, a golden dandelion locks its age.
    pub(in crate::game) fn interact_tadpole(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
        held: Option<&'static str>,
    ) -> bool {
        match held {
            Some("minecraft:slime_ball") if !self.mobs[&target].flag("AgeLocked") => {
                let m = self.mobs.get_mut(&target).unwrap();
                // `getSpeedUpSecondsWhenFeeding`: a tenth of the time left, in seconds.
                let left = (TADPOLE_GROWTH - m.tadpole_age()).max(0);
                let seconds = (f64::from(left) / 20.0 * 0.1) as i32;
                let age = m.tadpole_age() + seconds * 20;
                m.common.extra.insert("Age", age);
                self.consume_hand_item(i, hand);
                if age >= TADPOLE_GROWTH {
                    self.tadpole_grows_up(target);
                }
                true
            }
            Some("minecraft:golden_dandelion") => {
                let m = self.mobs.get_mut(&target).unwrap();
                let locked = !m.flag("AgeLocked");
                m.set_flag("AgeLocked", locked);
                m.common.extra.insert("Age", 0);
                self.consume_hand_item(i, hand);
                true
            }
            _ => false,
        }
    }
}

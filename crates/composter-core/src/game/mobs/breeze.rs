//! The breeze (`Breeze`, `BreezeAi`, `Shoot`, `LongJump`, `Slide`, `ShootWhenStuck`).
//!
//! The brain's behaviours are restated as one state machine with the same memories as timers
//! (`BREEZE_SHOOT`, `BREEZE_SHOOT_COOLDOWN`, `BREEZE_JUMP_COOLDOWN`):
//!
//! * Target: the nearest survival or adventure player (or iron golem) within the follow range
//!   of 24 blocks that it sees, kept while it stays in range and alive; whoever hurt it becomes
//!   the target.
//! * `Shoot` (pose 16 shooting): needs the `BREEZE_SHOOT` memory and no cooldown, a target under
//!   16 blocks away and a standing breeze. It inhales for 15 ticks, then fires a breeze wind
//!   charge at the target's lower body (`y + 0.3`, from `y + height / 2 + 0.3`) at speed 0.7
//!   with `5 - difficulty * 4` of uncertainty, plays `entity.breeze.shoot` and ends 4 ticks
//!   later; the memory is erased and a 10 tick cooldown starts.
//! * `LongJump` (pose 17 inhaling, then 6 long jumping): with no shoot memory, a landed breeze
//!   more than 4 blocks from its target, four free cells above it and a landing cell behind the
//!   target (4 to 8 blocks, snapped to the ground within 10 blocks) it can see, inhales 10
//!   ticks, then leaps with a velocity from `LongJumpUtil` (angles 40, 55, 60, 75, 80 in random
//!   order, at most `0.058333334 * 24` = 1.4). Landing starts a 10 tick jump cooldown (2 when
//!   hurt) and grants 100 ticks of shoot memory.
//! * `Slide` (pose 15 sliding): with no shoot memory and no jump cooldown it walks at 0.6 to a
//!   point behind the target or in the middle circle (4 to 8 blocks short of it), or away from
//!   a target inside the inner circle (4 blocks, 10 high); when it stops, 60 ticks of shoot
//!   memory.
//! * `ShootWhenStuck`: in water or levitating it grants 60 ticks of shoot memory.
//! * Without a target it strolls. Breezes ignore each other's wind charges and deflect arrows
//!   and the like (`#deflects_projectiles`) without damage.
//!
//! The breeze draws on its own random source (seeded by its uuid).
//!
//! Not modelled: the animation states and particles (client side), the path finding of the
//! slide (it walks straight), `Swim`, and the `Sensor` memory of targets that went out of sight
//! (a target is kept while it is in range and alive).

use composter_data::blocks;
use composter_world::BlockPos;
use uuid::Uuid;

use super::super::Game;
use super::species::{Walk, dist2};
use crate::game::projectiles::Projectile;
use crate::game::EntityState;
use crate::session::{
    GameMode, ItemStack, Position, ProjectileKind, Rotation, SpeciesPose, Velocity,
};

pub(in crate::game) const NAME: &str = "minecraft:breeze";
const FOLLOW_RANGE: f64 = 24.0;
const SHOOT_RANGE_SQR: f64 = 256.0;
const SHOOT_CHARGE: i32 = 15;
const SHOOT_RECOVER: i32 = 4;
const SHOOT_COOLDOWN: u64 = 10;
const INHALE_TICKS: i32 = 10;
const JUMP_COOLDOWN: u64 = 10;
const JUMP_COOLDOWN_HURT: u64 = 2;
const MAX_JUMP_VELOCITY: f64 = 0.058_333_334 * FOLLOW_RANGE;
const ANGLES: [f64; 5] = [40.0, 55.0, 60.0, 75.0, 80.0];
const GRAVITY: f64 = 0.08;
/// Java `Pose` ids.
pub(in crate::game) const POSE_STANDING: u8 = 0;
pub(in crate::game) const POSE_LONG_JUMPING: u8 = 6;
pub(in crate::game) const POSE_SLIDING: u8 = 15;
pub(in crate::game) const POSE_SHOOTING: u8 = 16;
pub(in crate::game) const POSE_INHALING: u8 = 17;

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(in crate::game) enum Phase {
    #[default]
    Standing,
    /// `Shoot`: ticks since it started; it fires on tick 16 and ends on tick 20.
    Shooting { age: i32 },
    Inhaling { left: i32 },
    Jumping { age: i32 },
    Sliding { to: [f64; 2], left: i32 },
}

#[derive(Default, Clone, Debug)]
pub(in crate::game) struct BreezeState {
    pub target: Option<Uuid>,
    pub phase: Phase,
    /// `BREEZE_SHOOT` expires at this tick.
    pub shoot_until: u64,
    pub shoot_cooldown_until: u64,
    pub jump_cooldown_until: u64,
    pub jump_target: Option<BlockPos>,
}

impl BreezeState {
    pub(in crate::game) fn pose(&self) -> u8 {
        match self.phase {
            Phase::Standing => POSE_STANDING,
            Phase::Shooting { .. } => POSE_SHOOTING,
            Phase::Inhaling { .. } => POSE_INHALING,
            Phase::Jumping { .. } => POSE_LONG_JUMPING,
            Phase::Sliding { .. } => POSE_SLIDING,
        }
    }
}

impl super::Mob {
    pub(in crate::game) fn breeze_pose(&self) -> SpeciesPose {
        SpeciesPose::Pose(self.beh.breeze.pose())
    }
}

impl Game {
    fn breeze_set_phase(&mut self, id: i32, phase: Phase) {
        self.mobs.get_mut(&id).unwrap().beh.breeze.phase = phase;
    }

    /// The target, if it is still a legal one.
    fn breeze_target(&mut self, id: i32) -> Option<(Position, f64, Uuid)> {
        let position = self.mobs[&id].position;
        let kept = self.mobs[&id].beh.breeze.target.and_then(|uuid| {
            let (at, height, who) = self.shulker_victim(uuid)?;
            let legal = match who {
                Ok(i) => matches!(
                    self.players[i].game_mode,
                    GameMode::Survival | GameMode::Adventure
                ),
                Err(m) => self.mobs[&m].name == "minecraft:iron_golem",
            };
            (legal && dist2(position, at) < FOLLOW_RANGE * FOLLOW_RANGE)
                .then_some((at, height, uuid))
        });
        if kept.is_some() {
            return kept;
        }
        self.mobs.get_mut(&id).unwrap().beh.breeze.target = None;
        // `BREEZE_ATTACK_ENTITY_SENSOR`: the nearest attackable within the follow range that it
        // sees.
        let eye = [position.x, position.y + 1.0, position.z];
        let player = self
            .prey_for(id)
            .into_iter()
            .filter(|p| dist2(position, p.position) < FOLLOW_RANGE * FOLLOW_RANGE)
            .filter(|p| self.clear_line(eye, [p.position.x, p.eye_y, p.position.z]))
            .map(|p| (dist2(position, p.position), p.index))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let (_, index) = player?;
        let uuid = self.players[index].profile.uuid;
        self.mobs.get_mut(&id).unwrap().beh.breeze.target = Some(uuid);
        let (at, height, _) = self.shulker_victim(uuid)?;
        Some((at, height, uuid))
    }

    /// After a damaging hit: whoever hurt the breeze is the target (`HURT_BY`).
    pub(in crate::game) fn breeze_hurt(&mut self, id: i32) {
        if let Some(attacker) = self.mob_attacker
            && self.players.iter().any(|p| p.profile.uuid == attacker)
            && let Some(m) = self.mobs.get_mut(&id)
        {
            m.beh.breeze.target = Some(attacker);
        }
    }

    /// One tick of a breeze.
    pub(super) fn tick_breeze(&mut self, id: i32) {
        self.tick_burning(id);
        if !self.mobs.get(&id).is_some_and(|m| m.alive()) {
            return;
        }
        let now = self.ticks;
        let target = self.breeze_target(id);
        let Some((target_at, target_height, _)) = target else {
            // Idle: stroll, and give up what was under way.
            if self.mobs[&id].beh.breeze.phase != Phase::Standing {
                self.breeze_set_phase(id, Phase::Standing);
            }
            let heading = self.wander_heading(id);
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.55 * 0.6;
            self.walk(
                id,
                Walk {
                    heading,
                    speed,
                    swim_to: None,
                    climber: false,
                    hop: false,
                },
            );
            return;
        };
        match self.mobs[&id].beh.breeze.phase {
            Phase::Standing => self.breeze_choose(id, target_at, target_height),
            Phase::Shooting { age } => self.breeze_shoot(id, age, target_at, target_height),
            Phase::Inhaling { left } => self.breeze_inhale(id, left),
            Phase::Jumping { age } => self.breeze_jump(id, age),
            Phase::Sliding { to, left } => self.breeze_slide(id, to, left, now),
        }
    }

    fn breeze_face(&mut self, id: i32, at: Position) {
        self.face(id, at);
    }

    /// The fight activity with nothing under way: the first behaviour that can start.
    fn breeze_choose(&mut self, id: i32, target_at: Position, target_height: f64) {
        let now = self.ticks;
        // Standing still: gravity and ground contact still apply.
        self.walk(
            id,
            Walk {
                heading: None,
                speed: 0.0,
                swim_to: None,
                climber: false,
                hop: false,
            },
        );
        let (position, on_ground, st) = {
            let m = &self.mobs[&id];
            (m.position, m.on_ground, m.beh.breeze.clone())
        };
        self.breeze_face(id, target_at);
        // `ShootWhenStuck`.
        let stuck = self.breeze_in_water(id)
            || self.mobs[&id]
                .effects
                .iter()
                .any(|e| e.effect == crate::game::effects::ids::LEVITATION);
        if stuck && st.shoot_until <= now && st.jump_target.is_none() {
            self.mobs.get_mut(&id).unwrap().beh.breeze.shoot_until = now + 60;
        }
        let shoot_until = self.mobs[&id].beh.breeze.shoot_until;
        // `Shoot`.
        if shoot_until > now
            && st.shoot_cooldown_until <= now
            && dist2(position, target_at) < SHOOT_RANGE_SQR
        {
            self.breeze_set_phase(id, Phase::Shooting { age: 0 });
            self.world_sound("minecraft:entity.breeze.inhale", position, 1.0, 1.0);
            return;
        }
        if shoot_until > now {
            return;
        }
        // `LongJump`.
        if st.jump_cooldown_until <= now
            && (on_ground || self.breeze_in_water(id))
            && self.breeze_try_jump(id, target_at, target_height)
        {
            return;
        }
        // `Slide`.
        if st.jump_cooldown_until <= now && on_ground && !self.breeze_in_water(id) {
            self.breeze_start_slide(id, target_at);
        }
    }

    fn breeze_in_water(&self, id: i32) -> bool {
        let p = self.mobs[&id].position;
        self.state_at(super::species::floor_pos(p, 0.1))
            .is_some_and(super::species::is_water)
    }

    /// `Shoot.tick`.
    fn breeze_shoot(&mut self, id: i32, age: i32, target_at: Position, target_height: f64) {
        let now = self.ticks;
        self.breeze_face(id, target_at);
        let age = age + 1;
        if age == SHOOT_CHARGE + 1 {
            self.breeze_fire(id, target_at, target_height);
        }
        if age >= SHOOT_CHARGE + 1 + SHOOT_RECOVER {
            // `Shoot.stop`.
            let st = &mut self.mobs.get_mut(&id).unwrap().beh.breeze;
            st.phase = Phase::Standing;
            st.shoot_cooldown_until = now + SHOOT_COOLDOWN;
            st.shoot_until = 0;
        } else {
            self.breeze_set_phase(id, Phase::Shooting { age });
        }
    }

    fn breeze_fire(&mut self, id: i32, target_at: Position, target_height: f64) {
        let m = &self.mobs[&id];
        let from = Position {
            x: m.position.x,
            y: m.position.y + m.height / 2.0 + 0.3,
            z: m.position.z,
        };
        let aim = [
            target_at.x - from.x,
            target_at.y + target_height * 0.3 / 1.8 - from.y,
            target_at.z - from.z,
        ];
        let length = (aim[0] * aim[0] + aim[1] * aim[1] + aim[2] * aim[2])
            .sqrt()
            .max(1.0e-6);
        let spread = f64::from((5 - self.difficulty_id() * 4).abs()) * 0.007_499_999_8;
        let noise = self.mob_rng(id, |r| {
            [gaussian(r), gaussian(r), gaussian(r)]
        });
        let velocity = Velocity {
            x: (aim[0] / length + noise[0] * spread) * 0.7,
            y: (aim[1] / length + noise[1] * spread) * 0.7,
            z: (aim[2] / length + noise[2] * spread) * 0.7,
        };
        let mut projectile = Projectile {
            uuid: self.rng.uuid(),
            owner: id,
            kind: ProjectileKind::BreezeWindCharge,
            stack: ItemStack::new(
                composter_data::items::id("minecraft:wind_charge").unwrap_or(0),
                1,
            ),
            position: from,
            velocity,
            synced: EntityState {
                position: from,
                rotation: Rotation::default(),
                on_ground: false,
            },
            rotation: Rotation::default(),
            shot: None,
            created: self.birth_tick(),
            left_owner: true,
            common: Default::default(),
            firework: None,
            eye: None,
            fishing: None,
        };
        projectile.synced = projectile.state();
        let eid = self.alloc_entity_id();
        self.projectiles.insert(eid, projectile);
        self.world_sound("minecraft:entity.breeze.shoot", from, 1.5, 1.0);
    }

    // ---- long jump ----

    fn breeze_clear_above(&self, id: i32) -> bool {
        let p = self.mobs[&id].position;
        let cell = BlockPos::new(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32);
        if self
            .state_at(cell)
            .and_then(blocks::name)
            .is_some_and(|n| n == "minecraft:honey_block")
        {
            return false;
        }
        (1..=4).all(|i| {
            self.state_at(BlockPos::new(cell.x, cell.y + i, cell.z))
                .is_some_and(|s| s.is_air() || super::species::is_water(s))
        })
    }

    /// `BreezeUtil.randomPointBehindTarget`.
    fn breeze_point_behind(&mut self, id: i32, target_at: Position) -> Position {
        let (gauss, r, yaw_head) = self.mob_rng(id, |rng| {
            (gaussian(rng), 4.0 + rng.next_f64() * 4.0, 0.0)
        });
        // The target's facing: a player's, else the nearest mob's; the breeze itself is the
        // reference when it cannot be told, which still puts the point on the far side.
        let facing = self.facing_of_point(target_at).unwrap_or(yaw_head);
        let angle = (facing + 180.0 + gauss * 90.0 / 2.0).to_radians();
        Position {
            x: target_at.x - angle.sin() * r,
            y: target_at.y,
            z: target_at.z + angle.cos() * r,
        }
    }

    fn facing_of_point(&self, at: Position) -> Option<f64> {
        let near = |p: Position| (p.x - at.x).abs() < 1.0e-6 && (p.z - at.z).abs() < 1.0e-6;
        if let Some(p) = self.players.iter().find(|p| near(p.position)) {
            return Some(f64::from(p.rotation.yaw));
        }
        self.mobs
            .values()
            .find(|m| near(m.position))
            .map(|m| f64::from(m.rotation.yaw))
    }

    /// `LongJump.snapToSurface`.
    fn breeze_snap(&self, at: Position) -> Option<BlockPos> {
        let (x, z) = (at.x.floor() as i32, at.z.floor() as i32);
        let y0 = at.y.floor() as i32;
        for dy in 0..=10 {
            let below = BlockPos::new(x, y0 - dy, z);
            if self
                .state_at(below)
                .is_some_and(blocks::blocks_motion)
            {
                return Some(BlockPos::new(x, y0 - dy + 1, z));
            }
        }
        for dy in 1..=10 {
            let above = BlockPos::new(x, y0 + dy, z);
            if self
                .state_at(above)
                .is_some_and(blocks::blocks_motion)
            {
                return Some(BlockPos::new(x, y0 + dy + 1, z));
            }
        }
        None
    }

    fn breeze_try_jump(&mut self, id: i32, target_at: Position, _height: f64) -> bool {
        let position = self.mobs[&id].position;
        let distance = dist2(position, target_at).sqrt();
        if distance >= FOLLOW_RANGE {
            self.mobs.get_mut(&id).unwrap().beh.breeze.target = None;
            return false;
        }
        if distance - 4.0 <= 0.0 || !self.breeze_clear_above(id) {
            return false;
        }
        let behind = self.breeze_point_behind(id, target_at);
        let Some(cell) = self.breeze_snap(behind) else {
            return false;
        };
        let floor = self.state_at(BlockPos::new(cell.x, cell.y - 1, cell.z));
        if floor.is_some_and(|s| {
            matches!(
                blocks::name(s),
                Some(
                    "minecraft:lava"
                        | "minecraft:fire"
                        | "minecraft:soul_fire"
                        | "minecraft:magma_block"
                        | "minecraft:cactus"
                        | "minecraft:campfire"
                        | "minecraft:soul_campfire"
                        | "minecraft:sweet_berry_bush"
                        | "minecraft:wither_rose"
                        | "minecraft:powder_snow"
                )
            )
        }) {
            return false;
        }
        // Vanilla clips from the feet; a ray exactly on the floor's top face is a grazing hit
        // here, so it starts half a block up.
        let eye = [position.x, position.y + 0.5, position.z];
        let centre = [
            f64::from(cell.x) + 0.5,
            f64::from(cell.y) + 0.5,
            f64::from(cell.z) + 0.5,
        ];
        let high = [centre[0], centre[1] + 4.0, centre[2]];
        if !self.clear_line(eye, centre) && !self.clear_line(eye, high) {
            return false;
        }
        let st = &mut self.mobs.get_mut(&id).unwrap().beh.breeze;
        st.jump_target = Some(cell);
        st.phase = Phase::Inhaling {
            left: INHALE_TICKS,
        };
        self.world_sound("minecraft:entity.breeze.charge", position, 1.0, 1.0);
        true
    }

    fn breeze_inhale(&mut self, id: i32, left: i32) {
        let left = left - 1;
        if left > 0 {
            self.breeze_set_phase(id, Phase::Inhaling { left });
            return;
        }
        let Some(cell) = self.mobs[&id].beh.breeze.jump_target else {
            self.breeze_set_phase(id, Phase::Standing);
            return;
        };
        let to = Position {
            x: f64::from(cell.x) + 0.5,
            y: f64::from(cell.y),
            z: f64::from(cell.z) + 0.5,
        };
        let mut angles = ANGLES;
        let n = angles.len();
        self.mob_rng(id, |r| {
            for i in (1..n).rev() {
                angles.swap(i, r.below(i as u32 + 1) as usize);
            }
        });
        let from = self.mobs[&id].position;
        let velocity = angles
            .iter()
            .find_map(|&angle| jump_vector(from, to, angle));
        let Some(velocity) = velocity else {
            let st = &mut self.mobs.get_mut(&id).unwrap().beh.breeze;
            st.phase = Phase::Standing;
            st.jump_target = None;
            return;
        };
        self.world_sound("minecraft:entity.breeze.jump", from, 1.0, 1.0);
        let m = self.mobs.get_mut(&id).unwrap();
        m.velocity = Velocity {
            x: velocity[0],
            y: velocity[1],
            z: velocity[2],
        };
        m.on_ground = false;
        m.beh.breeze.phase = Phase::Jumping { age: 0 };
    }

    fn breeze_jump(&mut self, id: i32, age: i32) {
        let now = self.ticks;
        let (body, v) = {
            let m = &self.mobs[&id];
            (m.bbox(), m.velocity)
        };
        let blocked = self.move_with_collision(id, body, [v.x, v.y, v.z], false);
        let m = self.mobs.get_mut(&id).unwrap();
        // `discardFriction`: no drag at all, only gravity; a wall stops that axis.
        m.velocity = Velocity {
            x: if blocked[0] { 0.0 } else { v.x },
            y: if blocked[1] { 0.0 } else { v.y - GRAVITY },
            z: if blocked[2] { 0.0 } else { v.z },
        };
        if m.velocity.x.hypot(m.velocity.z) > 1.0e-3 {
            m.rotation.yaw = m.velocity.z.atan2(m.velocity.x).to_degrees() as f32 - 90.0;
        }
        let landed = m.on_ground && age > 0;
        if landed {
            let at = m.position;
            let hurt = now.saturating_sub(m.hurt_at) < 40 && m.hurt_at > 0;
            let st = &mut m.beh.breeze;
            st.phase = Phase::Standing;
            st.jump_target = None;
            st.jump_cooldown_until = now + if hurt { JUMP_COOLDOWN_HURT } else { JUMP_COOLDOWN };
            st.shoot_until = now + 100;
            m.velocity = Velocity::default();
            self.world_sound("minecraft:entity.breeze.land", at, 1.0, 1.0);
        } else {
            self.breeze_set_phase(id, Phase::Jumping { age: age + 1 });
        }
    }

    // ---- slide ----

    fn breeze_start_slide(&mut self, id: i32, target_at: Position) {
        let position = self.mobs[&id].position;
        let horizontal = (position.x - target_at.x).hypot(position.z - target_at.z);
        let inner = horizontal < 4.0 && (position.y - target_at.y).abs() < 10.0;
        let mut point = None;
        if inner {
            // `DefaultRandomPos.getPosAway(breeze, 5, 5, enemy)`: a point 5 blocks directly away.
            let away = [position.x - target_at.x, position.z - target_at.z];
            let len = away[0].hypot(away[1]).max(1.0e-6);
            let candidate = Position {
                x: position.x + away[0] / len * 5.0,
                y: position.y,
                z: position.z + away[1] / len * 5.0,
            };
            if self.clear_line(
                [position.x, position.y + 0.5, position.z],
                [candidate.x, candidate.y + 0.5, candidate.z],
            ) {
                point = Some(candidate);
            }
        }
        let point = match point {
            Some(p) => p,
            None => {
                if self.mob_rng(id, |r| r.below(2)) == 0 {
                    self.breeze_point_behind(id, target_at)
                } else {
                    // `randomPointInMiddleCircle`: 4 to 8 blocks short of the target.
                    let d = [
                        target_at.x - position.x,
                        target_at.z - position.z,
                    ];
                    let len = d[0].hypot(d[1]).max(1.0e-6);
                    let short = len - (8.0 - self.mob_rng(id, |r| r.next_f64()) * 4.0);
                    Position {
                        x: position.x + d[0] / len * short,
                        y: position.y,
                        z: position.z + d[1] / len * short,
                    }
                }
            }
        };
        let left = 20 + self.mob_rng(id, |r| r.below(21)) as i32;
        self.world_sound("minecraft:entity.breeze.slide", position, 1.0, 1.0);
        self.breeze_set_phase(
            id,
            Phase::Sliding {
                to: [point.x, point.z],
                left,
            },
        );
    }

    fn breeze_slide(&mut self, id: i32, to: [f64; 2], left: i32, now: u64) {
        let position = self.mobs[&id].position;
        let heading = (to[1] - position.z).atan2(to[0] - position.x);
        let arrived = (to[0] - position.x).hypot(to[1] - position.z) < 1.0;
        if arrived || left <= 1 {
            // `SlideToTargetSink.stop`: shoot memory for 60 ticks while there is a target.
            let st = &mut self.mobs.get_mut(&id).unwrap().beh.breeze;
            st.phase = Phase::Standing;
            st.shoot_until = now + 60;
            return;
        }
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.55 * 0.6;
        self.walk(
            id,
            Walk {
                heading: Some(heading),
                speed,
                swim_to: None,
                climber: false,
                hop: false,
            },
        );
        self.breeze_set_phase(
            id,
            Phase::Sliding {
                to,
                left: left - 1,
            },
        );
    }
}

pub(super) fn gaussian(r: &mut crate::game::rng::Rng) -> f64 {
    // Box-Muller; `RandomSource.nextGaussian` is a polar method with the same distribution.
    let u1 = r.next_f64().max(1.0e-12);
    let u2 = r.next_f64();
    (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
}

/// `LongJumpUtil.calculateJumpVectorForAngle` (without the collision samples).
pub(in crate::game) fn jump_vector(from: Position, to: Position, angle_degrees: f64) -> Option<[f64; 3]> {
    jump_vector_max(from, to, angle_degrees, MAX_JUMP_VELOCITY)
}

/// The jump vector for a mob whose jump strength times its multiplier is `max_velocity`.
pub(in crate::game) fn jump_vector_max(
    from: Position,
    to: Position,
    angle_degrees: f64,
    max_velocity: f64,
) -> Option<[f64; 3]> {
    let flat = [to.x - from.x, to.z - from.z];
    let flat_len = flat[0].hypot(flat[1]);
    let back = if flat_len > 1.0e-9 {
        [flat[0] / flat_len * 0.5, flat[1] / flat_len * 0.5]
    } else {
        [0.0, 0.0]
    };
    let direction = [to.x - back[0] - from.x, to.y - from.y, to.z - back[1] - from.z];
    let angle = angle_degrees.to_radians();
    let xz = direction[2].atan2(direction[0]);
    let r2 = direction[0] * direction[0] + direction[2] * direction[2];
    let r = r2.sqrt();
    let y = direction[1];
    let sin2 = (2.0 * angle).sin();
    let cos_sqr = angle.cos().powi(2);
    let v0_sqr = r2 * GRAVITY / (r * sin2 - 2.0 * y * cos_sqr);
    if v0_sqr.is_nan() || v0_sqr < 0.0 {
        return None;
    }
    let v0 = v0_sqr.sqrt();
    if v0 > max_velocity {
        return None;
    }
    let (v0r, v0y) = (v0 * angle.cos(), v0 * angle.sin());
    Some([
        v0r * xz.cos() * 0.95,
        v0y * 0.95,
        v0r * xz.sin() * 0.95,
    ])
}

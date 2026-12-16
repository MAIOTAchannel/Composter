//! The shulker (`Shulker`, `ShulkerBullet`).
//!
//! * A shulker sits in a block cell, attached to the face of a neighbouring block
//!   (`AttachFace`: 0 down, 1 up, 2 north, 3 south, 4 west, 5 east). Its cell is always the
//!   centre of a block (`setPos`: `floor(x) + 0.5`, `floor(y + 0.5)`, `floor(z) + 0.5`). It can
//!   stay when the cell is air, the block behind the attach face holds it up and the cell on the
//!   open side is free (`canStayAt`). A shulker that cannot stay takes the first face (down, up,
//!   north, south, west, east) that works, or teleports.
//! * `teleportSomewhere`: five tries at a cell within 8 blocks on every axis, empty, with an
//!   attachable face whose block is not in `#shulker_does_not_teleport_to`. It plays
//!   `entity.shulker.teleport`, closes and forgets its target.
//! * Targets (`ShulkerNearestAttackGoal`): the nearest survival or adventure player within the
//!   follow range of 16 blocks that it sees, searched in a box inflated by 4 along the attach
//!   axis and 16 otherwise, rolled once in 10 ticks. Not on peaceful. A hit by a player makes
//!   the attacker the target (`HurtByTargetGoal`).
//! * `ShulkerAttackGoal`: opens fully (peek 100), 20 ticks until the first shot, then a bullet
//!   every `20 + nextInt(10) * 10` ticks while the target is under 20 blocks away; further away
//!   the target is dropped and the shell closes.
//! * `ShulkerPeekGoal`: without a target, 1 in 40 ticks it opens a little (peek 30) for 20 to 60
//!   ticks. Open and closing play `entity.shulker.open` and `entity.shulker.close`.
//! * A closed shulker has 20 armour (`covered` modifier) and arrows bounce off it. Hurt below
//!   half health there is a 1 in 4 chance to teleport.
//! * A shulker bullet hitting an open shulker teleports it and, with the chance
//!   `1 - (shulkers within 8 blocks - 1) / 5`, leaves a new shulker of the same colour behind.
//! * `ShulkerBullet`: flies at 0.15 blocks per tick towards the target in steps along one axis
//!   at a time, 10 to 50 ticks per step; the velocity eases towards the wanted one by 20 % per
//!   tick, the wanted one grows by 2.5 % per tick. It hurts for 4 and gives levitation for 200
//!   ticks. It is gone on any hit, and a punch destroys it. Without a living target it falls.
//!
//! The shulker draws on its own random source (seeded by its uuid), a bullet on one seeded by
//! its uuid and age, so neither shifts the world's random sequence.
//!
//! Not modelled: the box that grows with the peek (the cell stays 1 x 1 x 1 so a peeking
//! shulker does not push entities), carrying a passenger away on a piston, the team defence
//! goal and boxes of shulkers moving it (`SHULKER_BOX` moves).

use composter_data::{blocks, items, tags};
use composter_nbt::Tag;
use composter_world::BlockPos;
use uuid::Uuid;

use super::super::Game;
use crate::extension::DamageCause;
use crate::game::effects::{Target, ids};
use crate::game::projectiles::Projectile;
use crate::game::rng::Rng;
use crate::game::EntityState;
use crate::session::{
    ItemStack, Position, ProjectileKind, Rotation, SpeciesPose, Velocity,
};
use composter_world::EffectInstance;

pub(in crate::game) const NAME: &str = "minecraft:shulker";
const FOLLOW_RANGE: f64 = 16.0;
const BULLET_SPEED: f64 = 0.15;
const BULLET_DAMAGE: f32 = 4.0;
const NO_COLOR: i8 = 16;
/// `Direction.values()` order, by 3D data value, as unit steps.
const STEPS: [[i32; 3]; 6] = [
    [0, -1, 0],
    [0, 1, 0],
    [0, 0, -1],
    [0, 0, 1],
    [-1, 0, 0],
    [1, 0, 0],
];

fn opposite(face: u8) -> u8 {
    face ^ 1
}

fn axis(face: u8) -> u8 {
    face / 2
}

#[derive(Default, Clone, Debug)]
pub(in crate::game) struct ShulkerState {
    /// The player the shulker shoots at.
    pub target: Option<Uuid>,
    /// `ShulkerAttackGoal.attackTime`.
    pub attack_time: i32,
    /// `ShulkerPeekGoal.peekTime`, 0 when the goal is not running.
    pub peek_time: i32,
    /// `ShulkerAttackGoal` is running.
    pub attacking: bool,
}

impl super::Mob {
    fn shulker_byte(&self, key: &str, default: i8) -> i8 {
        match self.common.extra.get(key) {
            Some(Tag::Byte(v)) => *v,
            _ => default,
        }
    }

    pub(in crate::game) fn shulker_face(&self) -> u8 {
        self.shulker_byte("AttachFace", 0).clamp(0, 5) as u8
    }

    /// `Shulker.getRawPeekAmount`.
    pub(in crate::game) fn shulker_peek(&self) -> u8 {
        self.shulker_byte("Peek", 0).clamp(0, 100) as u8
    }

    pub(in crate::game) fn shulker_color(&self) -> u8 {
        self.shulker_byte("Color", NO_COLOR).clamp(0, 16) as u8
    }

    /// `Shulker.isClosed`.
    pub(in crate::game) fn shulker_closed(&self) -> bool {
        self.name == NAME && self.shulker_peek() == 0
    }

    pub(in crate::game) fn shulker_pose(&self) -> SpeciesPose {
        SpeciesPose::Shulker {
            face: self.shulker_face(),
            peek: self.shulker_peek(),
            color: self.shulker_color(),
        }
    }
}

fn step(face: u8) -> [i32; 3] {
    STEPS[usize::from(face)]
}

fn offset(pos: BlockPos, by: [i32; 3]) -> BlockPos {
    BlockPos::new(pos.x + by[0], pos.y + by[1], pos.z + by[2])
}

impl Game {
    /// `Shulker.finalizeSpawn` and `setPos`: the shulker sits in the middle of its cell.
    pub(super) fn init_shulker(&mut self, id: i32) {
        let Some(m) = self.mobs.get_mut(&id) else {
            return;
        };
        m.position.x = m.position.x.floor() + 0.5;
        m.position.y = (m.position.y + 0.5).floor();
        m.position.z = m.position.z.floor() + 0.5;
        m.rotation = Rotation {
            yaw: 0.0,
            pitch: 0.0,
        };
        m.common.extra.insert("AttachFace", 0i8);
        m.common.extra.insert("Peek", 0i8);
        m.common.extra.insert("Color", NO_COLOR);
    }

    fn shulker_cell(&self, id: i32) -> BlockPos {
        let p = self.mobs[&id].position;
        BlockPos::new(
            p.x.floor() as i32,
            (p.y + 0.5).floor() as i32,
            p.z.floor() as i32,
        )
    }

    fn solid_cell(&self, pos: BlockPos) -> Option<bool> {
        self.state_at(pos).map(blocks::blocks_motion)
    }

    /// `Shulker.canStayAt`.
    fn shulker_can_stay(&self, cell: BlockPos, face: u8) -> bool {
        // `isPositionBlocked`: anything but air in the cell.
        if !self.state_at(cell).is_some_and(|s| s.is_air()) {
            return false;
        }
        // The block it is attached to holds it up; the open side must be free.
        self.solid_cell(offset(cell, step(face))) == Some(true)
            && self.solid_cell(offset(cell, step(opposite(face)))) == Some(false)
    }

    /// `Shulker.findAttachableSurface`.
    fn shulker_attachable(&self, cell: BlockPos) -> Option<u8> {
        (0u8..6).find(|&face| self.shulker_can_stay(cell, face))
    }

    fn shulker_set_face(&mut self, id: i32, face: u8) {
        if let Some(m) = self.mobs.get_mut(&id) {
            m.common.extra.insert("AttachFace", face as i8);
        }
    }

    /// `Shulker.setRawPeekAmount`: the shell opens or closes with its sound.
    fn shulker_set_peek(&mut self, id: i32, amount: u8) {
        let at = self.mobs[&id].position;
        self.mobs
            .get_mut(&id)
            .unwrap()
            .common
            .extra
            .insert("Peek", amount as i8);
        let sound = if amount == 0 {
            "minecraft:entity.shulker.close"
        } else {
            "minecraft:entity.shulker.open"
        };
        self.world_sound(sound, at, 1.0, 1.0);
    }

    /// `Shulker.teleportSomewhere`. True when it moved.
    pub(in crate::game) fn shulker_teleport(&mut self, id: i32) -> bool {
        let old = self.shulker_cell(id);
        for _ in 0..5 {
            let (dx, dy, dz) = self.mob_rng(id, |r| {
                (
                    r.below(17) as i32 - 8,
                    r.below(17) as i32 - 8,
                    r.below(17) as i32 - 8,
                )
            });
            let target = offset(old, [dx, dy, dz]);
            if target.y <= composter_world::WORLD_MIN_Y
                || !self.state_at(target).is_some_and(|s| s.is_air())
            {
                continue;
            }
            let Some(face) = self.shulker_attachable(target) else {
                continue;
            };
            let behind = offset(target, step(face));
            if self
                .state_at(behind)
                .is_some_and(|s| tags::block_has_tag(s, "minecraft:shulker_does_not_teleport_to"))
            {
                continue;
            }
            self.shulker_set_face(id, face);
            let from = self.mobs[&id].position;
            self.world_sound("minecraft:entity.shulker.teleport", from, 1.0, 1.0);
            let m = self.mobs.get_mut(&id).unwrap();
            m.position = Position {
                x: f64::from(target.x) + 0.5,
                y: f64::from(target.y),
                z: f64::from(target.z) + 0.5,
            };
            m.common.extra.insert("Peek", 0i8);
            m.beh.shulker.target = None;
            m.beh.shulker.attacking = false;
            m.beh.shulker.peek_time = 0;
            return true;
        }
        false
    }

    /// Where a target is: its centre, its height and who it is.
    pub(in crate::game) fn shulker_victim(&self, uuid: Uuid) -> Option<(Position, f64, Result<usize, i32>)> {
        if let Some(i) = self.players.iter().position(|p| p.profile.uuid == uuid) {
            let p = &self.players[i];
            if p.here && p.loaded && !p.dead && !p.closing {
                return Some((p.position, 1.8, Ok(i)));
            }
            return None;
        }
        self.mobs
            .iter()
            .find(|(_, m)| m.uuid == uuid && m.alive())
            .map(|(&id, m)| (m.position, m.height, Err(id)))
    }

    /// `ShulkerNearestAttackGoal`.
    fn shulker_find_target(&mut self, id: i32) -> Option<Uuid> {
        if self.world.difficulty == composter_world::Difficulty::Peaceful {
            return None;
        }
        if self.mob_rng(id, |r| r.below(10)) != 0 {
            return None;
        }
        let (position, face) = {
            let m = &self.mobs[&id];
            (m.position, m.shulker_face())
        };
        let (ax, ay, az) = match axis(face) {
            2 => (4.0, FOLLOW_RANGE, FOLLOW_RANGE),
            1 => (FOLLOW_RANGE, FOLLOW_RANGE, 4.0),
            _ => (FOLLOW_RANGE, 4.0, FOLLOW_RANGE),
        };
        let eye = [position.x, position.y + 0.5, position.z];
        self.prey_for(id)
            .into_iter()
            .filter(|p| {
                (p.position.x - position.x).abs() <= ax + 0.5
                    && (p.position.y - position.y).abs() <= ay + 1.0
                    && (p.position.z - position.z).abs() <= az + 0.5
                    && super::species::dist2(position, p.position) < FOLLOW_RANGE * FOLLOW_RANGE
                    && self.clear_line(eye, [p.position.x, p.eye_y, p.position.z])
            })
            .min_by(|a, b| {
                super::species::dist2(position, a.position)
                    .total_cmp(&super::species::dist2(position, b.position))
            })
            .map(|p| self.players[p.index].profile.uuid)
    }

    /// One tick of a shulker.
    pub(super) fn tick_shulker(&mut self, id: i32) {
        self.tick_burning(id);
        if !self.mobs.get(&id).is_some_and(|m| m.alive()) {
            return;
        }
        // `Shulker.tick`: keep the hold on the wall.
        let cell = self.shulker_cell(id);
        let face = self.mobs[&id].shulker_face();
        if !self.shulker_can_stay(cell, face) {
            match self.shulker_attachable(cell) {
                Some(face) => self.shulker_set_face(id, face),
                None => {
                    self.shulker_teleport(id);
                }
            }
        }
        // Targets: forget one that is gone, too far or no longer a legal target.
        let peaceful = self.world.difficulty == composter_world::Difficulty::Peaceful;
        let target = self.mobs[&id].beh.shulker.target;
        let target = target.filter(|&u| self.shulker_victim(u).is_some() && !peaceful);
        self.mobs.get_mut(&id).unwrap().beh.shulker.target = target;
        let target = match target {
            Some(t) => Some(t),
            None => {
                let found = self.shulker_find_target(id);
                self.mobs.get_mut(&id).unwrap().beh.shulker.target = found;
                found
            }
        };
        match target {
            Some(uuid) => self.shulker_attack(id, uuid),
            None => {
                if self.mobs[&id].beh.shulker.attacking {
                    // `ShulkerAttackGoal.stop`.
                    self.mobs.get_mut(&id).unwrap().beh.shulker.attacking = false;
                    self.shulker_set_peek(id, 0);
                }
                self.shulker_peek_goal(id);
            }
        }
    }

    /// `ShulkerAttackGoal`.
    fn shulker_attack(&mut self, id: i32, uuid: Uuid) {
        if !self.mobs[&id].beh.shulker.attacking {
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.shulker;
            s.attacking = true;
            s.attack_time = 20;
            s.peek_time = 0;
            self.shulker_set_peek(id, 100);
        }
        let Some((at, _, _)) = self.shulker_victim(uuid) else {
            return;
        };
        let position = self.mobs[&id].position;
        self.mobs.get_mut(&id).unwrap().beh.shulker.attack_time -= 1;
        if super::species::dist2(position, at) >= 400.0 {
            self.mobs.get_mut(&id).unwrap().beh.shulker.target = None;
            return;
        }
        if self.mobs[&id].beh.shulker.attack_time > 0 {
            return;
        }
        let (wait, pitch) = self.mob_rng(id, |r| {
            (
                20 + r.below(10) as i32 * 20 / 2,
                (r.next_f32() - r.next_f32()) * 0.2 + 1.0,
            )
        });
        self.mobs.get_mut(&id).unwrap().beh.shulker.attack_time = wait;
        let face = self.mobs[&id].shulker_face();
        self.launch_shulker_bullet(id, uuid, axis(face));
        self.world_sound("minecraft:entity.shulker.shoot", position, 2.0, pitch);
    }

    /// `ShulkerPeekGoal`.
    fn shulker_peek_goal(&mut self, id: i32) {
        if self.mobs[&id].beh.shulker.peek_time > 0 {
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.shulker;
            s.peek_time -= 1;
            if s.peek_time == 0 {
                self.shulker_set_peek(id, 0);
            }
            return;
        }
        let cell = self.shulker_cell(id);
        let face = self.mobs[&id].shulker_face();
        if self.mob_rng(id, |r| r.below(40)) == 0 && self.shulker_can_stay(cell, face) {
            let time = self.mob_rng(id, |r| 20 * (1 + r.below(3) as i32));
            self.mobs.get_mut(&id).unwrap().beh.shulker.peek_time = time;
            self.shulker_set_peek(id, 30);
        }
    }

    /// After a damaging hit (`Shulker.hurtServer`): `by_player` is the attacker, if any.
    pub(in crate::game) fn shulker_hurt(&mut self, id: i32) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        if !m.alive() {
            return;
        }
        // `HurtByTargetGoal`.
        if let Some(attacker) = self.mob_attacker
            && self.players.iter().any(|p| p.profile.uuid == attacker)
            && self.world.difficulty != composter_world::Difficulty::Peaceful
        {
            self.mobs.get_mut(&id).unwrap().beh.shulker.target = Some(attacker);
        }
        let m = &self.mobs[&id];
        if m.health < m.attributes.health * 0.5 && self.mob_rng(id, |r| r.below(4)) == 0 {
            self.shulker_teleport(id);
        }
    }

    /// `Shulker.hitByShulkerBullet`: an open shulker teleports away and may leave a copy.
    pub(in crate::game) fn shulker_hit_by_bullet(&mut self, id: i32) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        let (old, old_box, color, kind) = (m.position, m.bbox(), m.shulker_color(), m.kind);
        if m.shulker_closed() || !self.shulker_teleport(id) {
            return;
        }
        let area = old_box.inflate(8.0, 8.0, 8.0);
        let count = self
            .mobs
            .values()
            .filter(|m| m.name == NAME && m.alive() && m.bbox().intersects(&area))
            .count();
        let failure = (count as f32 - 1.0) / 5.0;
        if self.mob_rng(id, |r| r.next_f32()) < failure {
            return;
        }
        if let Some(baby) = self.spawn_mob(kind, old)
            && let Some(m) = self.mobs.get_mut(&baby)
        {
            m.common.extra.insert("Color", color as i8);
        }
    }

    // ---- the bullet ----

    /// `new ShulkerBullet(level, owner, target, invalidStartAxis)`.
    fn launch_shulker_bullet(&mut self, owner: i32, target: Uuid, invalid_axis: u8) {
        let Some((from, height)) = self.mobs.get(&owner).map(|m| (m.position, m.height)) else {
            return;
        };
        let centre = Position {
            x: from.x,
            y: from.y + height / 2.0,
            z: from.z,
        };
        let (hi, lo) = target.as_u64_pair();
        let mut common = composter_world::EntityCommon::default();
        common.extra.insert(
            "Target",
            Tag::IntArray(vec![
                (hi >> 32) as i32,
                hi as i32,
                (lo >> 32) as i32,
                lo as i32,
            ]),
        );
        let mut projectile = Projectile {
            uuid: self.rng.uuid(),
            owner,
            kind: ProjectileKind::ShulkerBullet,
            stack: ItemStack::new(items::id("minecraft:fire_charge").unwrap_or(0), 1),
            position: centre,
            velocity: Velocity::default(),
            synced: EntityState {
                position: centre,
                rotation: Rotation::default(),
                on_ground: false,
            },
            rotation: Rotation::default(),
            shot: None,
            created: self.birth_tick(),
            left_owner: true,
            common,
            firework: None,
            eye: None,
            fishing: None,
        };
        // `currentMoveDirection = UP`, then the first choice.
        projectile.common.extra.insert("Dir", 1i8);
        let target_at = self.shulker_victim(target);
        self.select_bullet_direction(&mut projectile, Some(invalid_axis), target_at);
        projectile.synced = projectile.state();
        let id = self.alloc_entity_id();
        self.projectiles.insert(id, projectile);
    }

    fn bullet_double(p: &Projectile, key: &str) -> f64 {
        match p.common.extra.get(key) {
            Some(Tag::Double(v)) => *v,
            _ => 0.0,
        }
    }

    fn bullet_target(p: &Projectile) -> Option<Uuid> {
        let Some(Tag::IntArray(a)) = p.common.extra.get("Target") else {
            return None;
        };
        if a.len() != 4 {
            return None;
        }
        let hi = (u64::from(a[0] as u32) << 32) | u64::from(a[1] as u32);
        let lo = (u64::from(a[2] as u32) << 32) | u64::from(a[3] as u32);
        Some(Uuid::from_u64_pair(hi, lo))
    }

    fn bullet_dir(p: &Projectile) -> Option<u8> {
        match p.common.extra.get("Dir") {
            Some(Tag::Byte(v)) if (0..6).contains(v) => Some(*v as u8),
            _ => None,
        }
    }

    fn bullet_empty(&self, pos: BlockPos) -> bool {
        self.state_at(pos).is_some_and(|s| s.is_air())
    }

    /// `ShulkerBullet.selectNextMoveDirection`.
    fn select_bullet_direction(
        &mut self,
        p: &mut Projectile,
        avoid_axis: Option<u8>,
        target: Option<(Position, f64, Result<usize, i32>)>,
    ) {
        let here = p.position;
        let current = BlockPos::new(
            here.x.floor() as i32,
            here.y.floor() as i32,
            here.z.floor() as i32,
        );
        let mut y_offset = 0.5;
        let target_pos = match target {
            None => offset(current, [0, -1, 0]),
            Some((at, height, _)) => {
                y_offset = height * 0.5;
                BlockPos::new(
                    at.x.floor() as i32,
                    (at.y + y_offset).floor() as i32,
                    at.z.floor() as i32,
                )
            }
        };
        let mut goal = [
            f64::from(target_pos.x) + 0.5,
            f64::from(target_pos.y) + y_offset,
            f64::from(target_pos.z) + 0.5,
        ];
        let mut selection: Option<u8> = None;
        let centre = [
            f64::from(target_pos.x) + 0.5,
            f64::from(target_pos.y) + 0.5,
            f64::from(target_pos.z) + 0.5,
        ];
        // `BlockPos.closerToCenterThan(position, 2.0)`.
        let close = (centre[0] - here.x).powi(2)
            + (centre[1] - here.y).powi(2)
            + (centre[2] - here.z).powi(2)
            < 4.0;
        if !close {
            let mut options: Vec<u8> = Vec::new();
            let free = |g: &Game, f: u8| g.bullet_empty(offset(current, step(f)));
            if avoid_axis != Some(2) {
                if current.x < target_pos.x && free(self, 5) {
                    options.push(5);
                } else if current.x > target_pos.x && free(self, 4) {
                    options.push(4);
                }
            }
            if avoid_axis != Some(0) {
                if current.y < target_pos.y && free(self, 1) {
                    options.push(1);
                } else if current.y > target_pos.y && free(self, 0) {
                    options.push(0);
                }
            }
            if avoid_axis != Some(1) {
                if current.z < target_pos.z && free(self, 3) {
                    options.push(3);
                } else if current.z > target_pos.z && free(self, 2) {
                    options.push(2);
                }
            }
            // `Axis` numbering here is the face/2 one: 0 = Y, 1 = Z, 2 = X.
            let seed = p.uuid.as_u128() as i64 ^ (self.ticks as i64).wrapping_mul(0x9E37_79B9);
            let mut rng = Rng::new(seed);
            let mut pick = rng.below(6) as u8;
            if options.is_empty() {
                let mut attempts = 5;
                while !self.bullet_empty(offset(current, step(pick))) && attempts > 0 {
                    pick = rng.below(6) as u8;
                    attempts -= 1;
                }
            } else {
                pick = options[rng.below(options.len() as u32) as usize];
            }
            let flight_steps = 10 + rng.below(5) as i32 * 10;
            p.common.extra.insert("Steps", flight_steps);
            selection = Some(pick);
            let s = step(pick);
            goal = [
                here.x + f64::from(s[0]),
                here.y + f64::from(s[1]),
                here.z + f64::from(s[2]),
            ];
        } else {
            let seed = p.uuid.as_u128() as i64 ^ (self.ticks as i64).wrapping_mul(0x9E37_79B9);
            let mut rng = Rng::new(seed);
            p.common
                .extra
                .insert("Steps", 10 + rng.below(5) as i32 * 10);
        }
        match selection {
            Some(dir) => p.common.extra.insert("Dir", dir as i8),
            None => p.common.extra.0.remove("Dir"),
        };
        let delta = [goal[0] - here.x, goal[1] - here.y, goal[2] - here.z];
        let length = (delta[0].powi(2) + delta[1].powi(2) + delta[2].powi(2)).sqrt();
        let unit = |v: f64| if length == 0.0 { 0.0 } else { v / length * BULLET_SPEED };
        p.common.extra.insert("TXD", Tag::Double(unit(delta[0])));
        p.common.extra.insert("TYD", Tag::Double(unit(delta[1])));
        p.common.extra.insert("TZD", Tag::Double(unit(delta[2])));
    }

    /// One tick of a shulker bullet. `None`: it hit something and is gone.
    pub(in crate::game) fn tick_shulker_bullet(
        &mut self,
        _id: i32,
        mut p: Projectile,
    ) -> Option<Projectile> {
        let victim = Self::bullet_target(&p).and_then(|u| self.shulker_victim(u));
        // `Player` targets in spectator mode do not count.
        let victim = victim.filter(|(_, _, who)| match who {
            Ok(i) => self.players[*i].game_mode != crate::session::GameMode::Spectator,
            Err(_) => true,
        });
        match victim {
            Some(_) => {
                let t = [
                    (Self::bullet_double(&p, "TXD") * 1.025).clamp(-1.0, 1.0),
                    (Self::bullet_double(&p, "TYD") * 1.025).clamp(-1.0, 1.0),
                    (Self::bullet_double(&p, "TZD") * 1.025).clamp(-1.0, 1.0),
                ];
                p.common.extra.insert("TXD", Tag::Double(t[0]));
                p.common.extra.insert("TYD", Tag::Double(t[1]));
                p.common.extra.insert("TZD", Tag::Double(t[2]));
                p.velocity = Velocity {
                    x: p.velocity.x + (t[0] - p.velocity.x) * 0.2,
                    y: p.velocity.y + (t[1] - p.velocity.y) * 0.2,
                    z: p.velocity.z + (t[2] - p.velocity.z) * 0.2,
                };
            }
            None => {
                p.common.extra.0.remove("Target");
                p.velocity.y -= 0.04;
            }
        }
        let movement = [p.velocity.x, p.velocity.y, p.velocity.z];
        let start = [p.position.x, p.position.y, p.position.z];
        if let Some(hit) = self.trace_flight(&p, movement) {
            self.shulker_bullet_impact(&p, hit.at(&p), hit.who);
            return None;
        }
        p.position = Position {
            x: start[0] + movement[0],
            y: start[1] + movement[1],
            z: start[2] + movement[2],
        };
        if let Some((target_at, height, who)) = victim {
            let steps = match p.common.extra.get("Steps") {
                Some(Tag::Int(v)) => *v,
                _ => 0,
            };
            if steps > 0 {
                p.common.extra.insert("Steps", steps - 1);
                if steps - 1 == 0 {
                    let avoid = Self::bullet_dir(&p).map(axis);
                    self.select_bullet_direction(&mut p, avoid, Some((target_at, height, who)));
                }
            }
            if let Some(dir) = Self::bullet_dir(&p) {
                let current = BlockPos::new(
                    p.position.x.floor() as i32,
                    p.position.y.floor() as i32,
                    p.position.z.floor() as i32,
                );
                let a = axis(dir);
                if self.solid_cell(offset(current, step(dir))) != Some(false) {
                    self.select_bullet_direction(&mut p, Some(a), Some((target_at, height, who)));
                } else {
                    let tp = BlockPos::new(
                        target_at.x.floor() as i32,
                        target_at.y.floor() as i32,
                        target_at.z.floor() as i32,
                    );
                    if (a == 2 && current.x == tp.x)
                        || (a == 1 && current.z == tp.z)
                        || (a == 0 && current.y == tp.y)
                    {
                        self.select_bullet_direction(
                            &mut p,
                            Some(a),
                            Some((target_at, height, who)),
                        );
                    }
                }
            }
        }
        Some(p)
    }

    /// `ShulkerBullet.onHitEntity` and `onHitBlock`.
    fn shulker_bullet_impact(
        &mut self,
        p: &Projectile,
        at: Position,
        who: Option<Result<usize, i32>>,
    ) {
        let shooter = self.mobs.get(&p.owner).map(|m| m.uuid);
        match who {
            Some(Ok(i)) => {
                if self.damage_player_from(
                    i,
                    DamageCause::Projectile { shooter },
                    BULLET_DAMAGE,
                    Some(at),
                    false,
                ) {
                    self.add_effect(
                        Target::Player(i),
                        EffectInstance::new(ids::LEVITATION, 200, 0),
                    );
                }
            }
            Some(Err(mob)) => {
                if self.hurt_mob_from(p.owner, mob, at, BULLET_DAMAGE) {
                    self.add_effect(
                        Target::Mob(mob),
                        EffectInstance::new(ids::LEVITATION, 200, 0),
                    );
                    if self.mobs.get(&mob).is_some_and(|m| m.name == NAME) {
                        self.shulker_hit_by_bullet(mob);
                    }
                }
            }
            None => {
                self.world_sound("minecraft:entity.shulker_bullet.hit", at, 1.0, 1.0);
            }
        }
    }

    /// A punch on a bullet (`ShulkerBullet.hurtServer`) destroys it.
    pub(in crate::game) fn punch_shulker_bullet(&mut self, target: i32) -> bool {
        let Some(p) = self.projectiles.get(&target) else {
            return false;
        };
        if p.kind != ProjectileKind::ShulkerBullet {
            return false;
        }
        let at = p.position;
        self.projectiles.remove(&target);
        self.world_sound("minecraft:entity.shulker_bullet.hurt", at, 1.0, 1.0);
        true
    }
}

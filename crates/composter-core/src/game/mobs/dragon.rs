//! The ender dragon (`EnderDragon`, its eight parts and the phase machine of
//! `EnderDragonPhaseManager`).
//!
//! The dragon is a `Mob` with a [`Dragon`] sub-state. Its movement, flight history, flight
//! nodes and phases follow `EnderDragon.aiStep` and `phases/*`. Parts are not entities of
//! their own: the server keeps their boxes and routes hits on them to [`Game::hurt_dragon`].
//! Java clients derive the part ids as `dragon id + 1..=8`, so the dragon owns that block of
//! ids (see `Game::alloc_dragon_ids`).

use composter_world::end::JavaRandom;
use composter_world::{BlockPos, EntityCommon};
use uuid::Uuid;

use super::dragon_math::{
    FlightHistory, FlightNodes, Path, atan2, clamp, cos, sin, wrap_degrees, wrap_degrees_f64,
};
use crate::extension::DamageCause;
use crate::game::blocks::ContainerFate;
use crate::game::phys::Bx;
use crate::game::{Game, items::player_box};
use crate::session::{EntityStatus, Position, ProjectileKind, Velocity, ViewUpdate};

/// Head, neck, body, three tail parts, two wings (`EnderDragon.subEntities`).
pub(in crate::game) const PART_COUNT: usize = 8;
pub(in crate::game) const HEAD: usize = 0;
pub(in crate::game) const NECK: usize = 1;
pub(in crate::game) const BODY: usize = 2;
const WING1: usize = 6;
const WING2: usize = 7;
/// Width and height of each part.
const PART_SIZE: [(f64, f64); PART_COUNT] = [
    (1.0, 1.0),
    (3.0, 3.0),
    (5.0, 3.0),
    (2.0, 2.0),
    (2.0, 2.0),
    (2.0, 2.0),
    (4.0, 2.0),
    (4.0, 2.0),
];
const DEG: f32 = std::f32::consts::PI / 180.0;
/// `EnderDragon.getEyeHeight` for the line-of-sight test.
const EYE_HEIGHT: f64 = 6.8;
const SITTING_ALLOWED_DAMAGE: f32 = 0.25;

/// `EnderDragonPhase`, with the vanilla ids.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum Phase {
    HoldingPattern,
    StrafePlayer,
    LandingApproach,
    Landing,
    Takeoff,
    SittingFlaming,
    SittingScanning,
    SittingAttacking,
    ChargingPlayer,
    Dying,
    Hovering,
}

impl Phase {
    pub(in crate::game) fn id(self) -> u8 {
        match self {
            Self::HoldingPattern => 0,
            Self::StrafePlayer => 1,
            Self::LandingApproach => 2,
            Self::Landing => 3,
            Self::Takeoff => 4,
            Self::SittingFlaming => 5,
            Self::SittingScanning => 6,
            Self::SittingAttacking => 7,
            Self::ChargingPlayer => 8,
            Self::Dying => 9,
            Self::Hovering => 10,
        }
    }

    pub(in crate::game) fn from_id(id: i32) -> Self {
        match id {
            0 => Self::HoldingPattern,
            1 => Self::StrafePlayer,
            2 => Self::LandingApproach,
            3 => Self::Landing,
            4 => Self::Takeoff,
            5 => Self::SittingFlaming,
            6 => Self::SittingScanning,
            7 => Self::SittingAttacking,
            8 => Self::ChargingPlayer,
            9 => Self::Dying,
            _ => Self::Hovering,
        }
    }

    /// `DragonPhaseInstance.isSitting`.
    pub(in crate::game) fn sitting(self) -> bool {
        matches!(
            self,
            Self::SittingFlaming | Self::SittingScanning | Self::SittingAttacking | Self::Hovering
        )
    }

    fn fly_speed(self) -> f32 {
        match self {
            Self::Landing => 1.5,
            Self::ChargingPlayer | Self::Dying => 3.0,
            Self::Hovering => 1.0,
            _ => 0.6,
        }
    }

    fn turn_speed(self, horizontal_speed: f64) -> f32 {
        let rot_speed = horizontal_speed as f32 + 1.0;
        let dist = rot_speed.min(40.0);
        if self == Self::Landing {
            dist / rot_speed
        } else {
            0.7 / dist / rot_speed
        }
    }
}

/// Where a hit on the dragon comes from (`DamageSource` as `EnderDragon.hurt` sees it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum HitSource {
    /// A player's attack or projectile (`source.getEntity() instanceof Player`).
    Player,
    /// An arrow shot by a player (ignored while the dragon sits).
    Arrow,
    /// Explosions, fireworks and bad respawn points (`#always_hurts_ender_dragons`).
    Explosion,
    /// Anything else: ignored.
    Other,
}

/// The state of one ender dragon.
pub(in crate::game) struct Dragon {
    /// The entity id of the dragon's mob (set whenever the dragon is taken out of its mob to tick).
    pub id: i32,
    pub phase: Phase,
    rng: JavaRandom,
    history: FlightHistory,
    nodes: Option<FlightNodes>,
    y_rot_a: f32,
    /// `dragonDeathTime`.
    pub death_time: i32,
    /// `sittingDamageReceived`.
    pub sitting_damage: f32,
    path: Option<Path>,
    target: Option<[f64; 3]>,
    clockwise: bool,
    strafe_target: Option<Uuid>,
    fireball_charge: i32,
    first_tick: bool,
    time_since_charge: i32,
    scanning_time: i32,
    flame_ticks: i32,
    flame_count: i32,
    attacking_ticks: i32,
    flame: Option<i32>,
    /// Feet of each part.
    pub parts: [[f64; 3]; PART_COUNT],
    in_wall: bool,
    pub(in crate::game) nearest_crystal: Option<i32>,
    tick_count: u64,
}

impl Dragon {
    pub(in crate::game) fn new(seed: i64, at: Position) -> Self {
        Self {
            id: 0,
            phase: Phase::Hovering,
            rng: JavaRandom::new(seed),
            history: FlightHistory::new(),
            nodes: None,
            y_rot_a: 0.0,
            death_time: 0,
            sitting_damage: 0.0,
            path: None,
            target: None,
            clockwise: false,
            strafe_target: None,
            fireball_charge: 0,
            first_tick: false,
            time_since_charge: 0,
            scanning_time: 0,
            flame_ticks: 0,
            flame_count: 0,
            attacking_ticks: 0,
            flame: None,
            parts: [[at.x, at.y, at.z]; PART_COUNT],
            in_wall: false,
            nearest_crystal: None,
            tick_count: 0,
        }
    }

    /// The box of part `i`.
    pub(in crate::game) fn part_box(&self, i: usize) -> Bx {
        let (w, h) = PART_SIZE[i];
        let c = self.parts[i];
        Bx {
            min: [c[0] - w / 2.0, c[1], c[2] - w / 2.0],
            max: [c[0] + w / 2.0, c[1] + h, c[2] + w / 2.0],
        }
    }

    /// The smallest box around every part.
    pub(in crate::game) fn union_box(&self) -> Bx {
        let mut bx = self.part_box(0);
        for i in 1..PART_COUNT {
            let p = self.part_box(i);
            for a in 0..3 {
                bx.min[a] = bx.min[a].min(p.min[a]);
                bx.max[a] = bx.max[a].max(p.max[a]);
            }
        }
        bx
    }

    /// Stores the fields vanilla saves (`DragonPhase`, `DragonDeathTime`,
    /// `sitting_damage_received`).
    pub(in crate::game) fn store(&self, common: &mut EntityCommon) {
        common
            .extra
            .insert("DragonPhase", composter_nbt::Tag::Int(i32::from(self.phase.id())));
        common
            .extra
            .insert("DragonDeathTime", composter_nbt::Tag::Int(self.death_time));
        common.extra.insert(
            "sitting_damage_received",
            composter_nbt::Tag::Float(self.sitting_damage),
        );
    }

    pub(in crate::game) fn load(&mut self, common: &mut EntityCommon) {
        if let Some(composter_nbt::Tag::Int(id)) = common.extra.0.remove("DragonPhase") {
            self.begin(Phase::from_id(id));
        }
        if let Some(composter_nbt::Tag::Int(t)) = common.extra.0.remove("DragonDeathTime") {
            self.death_time = t;
        }
        if let Some(composter_nbt::Tag::Float(d)) = common.extra.0.remove("sitting_damage_received") {
            self.sitting_damage = d;
        }
    }

    /// `DragonPhaseInstance.begin` of the phase that is now current.
    fn begin(&mut self, phase: Phase) {
        self.phase = phase;
        match phase {
            Phase::HoldingPattern | Phase::LandingApproach => {
                self.path = None;
                self.target = None;
            }
            Phase::StrafePlayer => {
                self.fireball_charge = 0;
                self.target = None;
                self.path = None;
                self.strafe_target = None;
            }
            Phase::Landing | Phase::Hovering | Phase::Dying => self.target = None,
            Phase::Takeoff => {
                self.first_tick = true;
                self.path = None;
                self.target = None;
            }
            Phase::SittingFlaming => {
                self.flame_ticks = 0;
                self.flame_count += 1;
            }
            Phase::SittingScanning => self.scanning_time = 0,
            Phase::SittingAttacking => self.attacking_ticks = 0,
            Phase::ChargingPlayer => {
                self.target = None;
                self.time_since_charge = 0;
            }
        }
    }
}

/// The mutable motion state of the dragon while it is being ticked.
struct Body {
    pos: [f64; 3],
    vel: [f64; 3],
    yaw: f32,
    health: f32,
    max_health: f32,
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn len2(a: [f64; 3]) -> f64 {
    dot(a, a)
}

/// `Vec3.normalize`.
fn normalize(a: [f64; 3]) -> [f64; 3] {
    let len = len2(a).sqrt();
    if len < 1.0e-5 {
        [0.0; 3]
    } else {
        [a[0] / len, a[1] / len, a[2] / len]
    }
}

/// `Entity.calculateViewVector` with the sine table.
pub(in crate::game) fn view(pitch: f32, yaw: f32) -> [f64; 3] {
    let x = pitch * DEG;
    let y = -yaw * DEG;
    let (cy, sy) = (f64::from(cos(f64::from(y))), f64::from(sin(f64::from(y))));
    let (cx, sx) = (f64::from(cos(f64::from(x))), f64::from(sin(f64::from(x))));
    [sy * cx, -sx, cy * cx]
}

/// The dragon's facing as the model uses it: opposite to the view vector.
fn facing(yaw: f32) -> [f64; 3] {
    let r = yaw * DEG;
    [
        f64::from(sin(f64::from(r))),
        0.0,
        -f64::from(cos(f64::from(r))),
    ]
}

impl Game {
    /// Allocates the dragon's entity id with its eight part ids (`id + 1..=id + 8`).
    pub(in crate::game) fn alloc_dragon_ids(&mut self) -> i32 {
        loop {
            let id = self.alloc_entity_id();
            if (1..=PART_COUNT as i32).all(|k| !self.entity_id_in_use(id + k)) {
                return id;
            }
        }
    }

    /// Maps the id of a dragon part (as a Java client names it) to `(dragon id, part)`.
    pub(in crate::game) fn dragon_part_owner(&self, entity_id: i32) -> Option<(i32, usize)> {
        self.mobs.iter().find_map(|(&id, m)| {
            (m.dragon.is_some() && (id + 1..=id + PART_COUNT as i32).contains(&entity_id))
                .then(|| (id, (entity_id - id - 1) as usize))
        })
    }

    /// The part of dragon `id` nearest to `point`.
    pub(in crate::game) fn dragon_part_nearest(&self, id: i32, point: [f64; 3]) -> usize {
        let Some(d) = self.mobs.get(&id).and_then(|m| m.dragon.as_ref()) else {
            return BODY;
        };
        (0..PART_COUNT)
            .min_by(|&a, &b| {
                let dist = |i: usize| {
                    let bx = d.part_box(i);
                    let mut s = 0.0;
                    for k in 0..3 {
                        let v = point[k].clamp(bx.min[k], bx.max[k]) - point[k];
                        s += v * v;
                    }
                    s
                };
                dist(a).total_cmp(&dist(b))
            })
            .unwrap_or(BODY)
    }

    /// The part boxes of dragon `id`.
    #[cfg(test)]
    pub(in crate::game) fn dragon_part_boxes(&self, id: i32) -> Option<Vec<Bx>> {
        let d = self.mobs.get(&id)?.dragon.as_ref()?;
        Some((0..PART_COUNT).map(|i| d.part_box(i)).collect())
    }

    /// `EnderDragon.hurt(level, part, source, damage)` followed by `LivingEntity.hurtServer`.
    /// True when the dragon took damage.
    pub(in crate::game) fn hurt_dragon(
        &mut self,
        id: i32,
        part: usize,
        mut damage: f32,
        source: HitSource,
    ) -> bool {
        let ticks = self.ticks;
        let Some(mob) = self.mobs.get_mut(&id) else {
            return false;
        };
        let Some(d) = mob.dragon.as_mut() else {
            return false;
        };
        if d.phase == Phase::Dying || mob.health <= 0.0 {
            return false;
        }
        let sitting = d.phase.sitting();
        // `AbstractDragonSittingPhase.onHurt`: a sitting dragon shrugs off arrows.
        if sitting && source == HitSource::Arrow {
            damage = 0.0;
        }
        damage = part_damage(part, damage);
        if damage < 0.01 {
            return false;
        }
        if source == HitSource::Other {
            return true;
        }
        // `LivingEntity.hurtServer`: the half-second invulnerability keeps only the excess.
        let protected = mob.last_hurt > 0.0 && ticks.saturating_sub(mob.hurt_at) < 10;
        let amount = if protected {
            (damage - mob.last_hurt).max(0.0)
        } else {
            damage
        };
        if amount <= 0.0 {
            return true;
        }
        mob.last_hurt = damage;
        if !protected {
            mob.hurt_at = ticks;
        }
        let before = mob.health;
        mob.health = (mob.health - amount).max(0.0);
        let mut killed = false;
        let mut next = None;
        if mob.health <= 0.0 {
            // `handleKillingBlow`: a flying dragon is only brought down to 1 health.
            if sitting {
                killed = true;
            } else {
                mob.health = 1.0;
                next = Some(Phase::Dying);
            }
        } else if sitting {
            d.sitting_damage += before - mob.health;
            if d.sitting_damage > SITTING_ALLOWED_DAMAGE * mob.attributes.health {
                d.sitting_damage = 0.0;
                next = Some(Phase::Takeoff);
            }
        }
        let (uuid, health, max) = (mob.uuid, mob.health, mob.attributes.health);
        if let Some(phase) = next {
            self.set_dragon_phase(id, phase);
        }
        if killed {
            self.mob_status(id, EntityStatus::Death);
        } else if !protected {
            self.mob_status(id, EntityStatus::Hurt);
        }
        self.fight_update_dragon(uuid, health, max);
        true
    }

    /// Switches the phase of dragon `id` (`EnderDragonPhaseManager.setPhase`).
    pub(in crate::game) fn set_dragon_phase(&mut self, id: i32, phase: Phase) {
        let Some(mut d) = self.mobs.get_mut(&id).and_then(|m| m.dragon.take()) else {
            return;
        };
        d.id = id;
        self.change_phase(&mut d, phase);
        self.mobs.get_mut(&id).expect("dragon mob").dragon = Some(d);
    }

    fn change_phase(&mut self, d: &mut Dragon, phase: Phase) {
        if d.phase == phase {
            return;
        }
        // EnderDragonChangePhaseEvent: a plugin may pick another phase or keep the current one.
        let phase = match self.dragon_phase_change(d.id, d.phase.id(), phase.id()) {
            Some(id) => Phase::from_id(i32::from(id)),
            None => return,
        };
        if d.phase == phase {
            return;
        }
        if d.phase == Phase::SittingFlaming
            && let Some(cloud) = d.flame.take()
        {
            self.clouds.retain(|c| c.id != cloud);
        }
        d.begin(phase);
    }

    /// `EnderDragon.onCrystalDestroyed`: the dragon is hurt for 10 through its head when it
    /// was healing from that crystal, and its phase reacts to the player.
    pub(in crate::game) fn dragon_crystal_destroyed(
        &mut self,
        crystal: i32,
        position: Position,
        by_player: Option<usize>,
    ) {
        let ids: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.dragon.is_some())
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            let nearest = self.mobs[&id]
                .dragon
                .as_ref()
                .is_some_and(|d| d.nearest_crystal == Some(crystal));
            if nearest {
                self.hurt_dragon(id, HEAD, 10.0, HitSource::Explosion);
            }
            let player = by_player.or_else(|| {
                self.nearest_survival(
                    [position.x, position.y, position.z],
                    Some(64.0),
                    None,
                )
            });
            let react = self.mobs[&id]
                .dragon
                .as_ref()
                .is_some_and(|d| d.phase == Phase::HoldingPattern);
            if react && let Some(i) = player {
                self.dragon_strafe(id, i);
            }
        }
    }

    /// Puts dragon `id` into the strafe phase against player `i`
    /// (`DragonStrafePlayerPhase.setTarget`).
    fn dragon_strafe(&mut self, id: i32, i: usize) {
        let Some(mut d) = self.mobs.get_mut(&id).and_then(|m| m.dragon.take()) else {
            return;
        };
        d.id = id;
        let pos = self.mobs[&id].position;
        self.change_phase(&mut d, Phase::StrafePlayer);
        self.strafe_set_target(&mut d, [pos.x, pos.y, pos.z], i);
        self.mobs.get_mut(&id).expect("dragon mob").dragon = Some(d);
    }

    /// The nearest survival or adventure player to `from`, within `range` blocks and
    /// `max_dy` vertically (`TargetingConditions.forCombat`).
    pub(in crate::game) fn nearest_survival(
        &self,
        from: [f64; 3],
        range: Option<f64>,
        max_dy: Option<f64>,
    ) -> Option<usize> {
        self.prey()
            .into_iter()
            .filter(|p| max_dy.is_none_or(|dy| (p.position.y - from[1]).abs() <= dy))
            .map(|p| {
                let d = len2(sub([p.position.x, p.position.y, p.position.z], from));
                (p.index, d)
            })
            .filter(|(_, d)| range.is_none_or(|r| *d <= r * r))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// `Heightmap.MOTION_BLOCKING_NO_LEAVES` position above the podium column.
    fn podium_top(&self) -> [f64; 3] {
        [0.0, f64::from(self.column_top(0, 0).unwrap_or(64)), 0.0]
    }

    fn ensure_nodes(&self, d: &mut Dragon) {
        if d.nodes.is_none() {
            d.nodes = Some(FlightNodes::build(&|x, z| self.column_top(x, z).unwrap_or(0)));
        }
    }

    fn closest_node(&self, d: &mut Dragon, at: [f64; 3]) -> usize {
        self.ensure_nodes(d);
        d.nodes
            .as_ref()
            .expect("nodes")
            .closest(at[0], at[1], at[2], self.alive_crystals() > 0)
    }

    fn find_path(
        &self,
        d: &mut Dragon,
        start: usize,
        end: usize,
        finish: Option<[i32; 3]>,
    ) -> Option<Path> {
        self.ensure_nodes(d);
        let alive = self.alive_crystals() > 0;
        d.nodes
            .as_mut()
            .expect("nodes")
            .find_path(start, end, finish, alive)
    }

    /// `findNewTarget` of the holding pattern, strafe and takeoff phases: the next node of
    /// the ring, flipping direction now and then.
    fn ring_target(&self, d: &mut Dragon, at: [f64; 3]) {
        let current = self.closest_node(d, at);
        let mut target = current as i32;
        if d.rng.next_int_bound(8) == 0 {
            d.clockwise = !d.clockwise;
            target += 6;
        }
        if d.clockwise {
            target += 1;
        } else {
            target -= 1;
        }
        target = self.wrap_node(target);
        d.path = self.find_path(d, current, target as usize, None);
        if let Some(p) = &mut d.path {
            p.advance();
        }
    }

    fn wrap_node(&self, mut target: i32) -> i32 {
        if self.alive_crystals() > 0 {
            target %= 12;
            if target < 0 {
                target += 12;
            }
        } else {
            target -= 12;
            target &= 7;
            target += 12;
        }
        target
    }

    /// `navigateToNextPathNode` of the phases that fly along a path.
    fn navigate(d: &mut Dragon) {
        if let Some(path) = &mut d.path
            && !path.is_done()
        {
            let cur = path.next_node_pos();
            path.advance();
            let y = cur[1] as f32 + d.rng.next_float() * 20.0;
            d.target = Some([f64::from(cur[0]), f64::from(y), f64::from(cur[2])]);
        }
    }

    /// `DragonStrafePlayerPhase.setTarget`.
    fn strafe_set_target(&self, d: &mut Dragon, dragon_pos: [f64; 3], player: usize) {
        let p = &self.players[player];
        d.strafe_target = Some(p.profile.uuid);
        let at = [p.position.x, p.position.y, p.position.z];
        let current = self.closest_node(d, dragon_pos);
        let target = self.closest_node(d, at);
        let (fx, fz) = (p.position.x.floor() as i32, p.position.z.floor() as i32);
        let xd = f64::from(fx) - dragon_pos[0];
        let zd = f64::from(fz) - dragon_pos[2];
        let sd = (xd * xd + zd * zd).sqrt();
        let ho = (f64::from(0.4_f32) + sd / 80.0 - 1.0).min(10.0);
        let fy = (at[1] + ho).floor() as i32;
        d.path = self.find_path(d, current, target, Some([fx, fy, fz]));
        if let Some(path) = &mut d.path {
            path.advance();
        }
        Self::navigate(d);
    }

    /// One tick of dragon `id` while it is alive (`EnderDragon.aiStep`).
    pub(in crate::game) fn tick_dragon(&mut self, id: i32) {
        let Some(mut d) = self.mobs.get_mut(&id).and_then(|m| m.dragon.take()) else {
            return;
        };
        d.id = id;
        let mob = &self.mobs[&id];
        let mut b = Body {
            pos: [mob.position.x, mob.position.y, mob.position.z],
            vel: [mob.velocity.x, mob.velocity.y, mob.velocity.z],
            yaw: mob.rotation.yaw,
            health: mob.health,
            max_health: mob.attributes.health,
        };
        let uuid = mob.uuid;
        let hurt_recently = mob.last_hurt > 0.0 && self.ticks.saturating_sub(mob.hurt_at) < 10;
        d.tick_count += 1;
        self.dragon_check_crystals(&mut d, &mut b);
        b.yaw = wrap_degrees(b.yaw);
        d.history.record(b.pos[1], b.yaw);

        // The phase ticks; a phase that changes during its tick runs once more.
        let current = d.phase;
        self.phase_tick(id, &mut d, &mut b);
        if d.phase != current {
            self.phase_tick(id, &mut d, &mut b);
        }
        if let Some(t) = d.target {
            self.dragon_fly(&mut d, &mut b, t);
        }

        // Parts.
        let old = d.parts;
        let tilt = (d.history.get(5).0 - d.history.get(10).0) as f32 * 10.0 * DEG;
        let (cc_tilt, ss_tilt) = (
            cos(f64::from(tilt)),
            sin(f64::from(tilt)),
        );
        let rot1 = b.yaw * DEG;
        let (ss1, cc1) = (sin(f64::from(rot1)), cos(f64::from(rot1)));
        let set = |d: &mut Dragon, part: usize, x: f64, y: f64, z: f64| {
            d.parts[part] = [b.pos[0] + x, b.pos[1] + y, b.pos[2] + z];
        };
        set(&mut d, BODY, f64::from(ss1 * 0.5), 0.0, f64::from(-cc1 * 0.5));
        set(&mut d, WING1, f64::from(cc1 * 4.5), 2.0, f64::from(ss1 * 4.5));
        set(&mut d, WING2, f64::from(cc1 * -4.5), 2.0, f64::from(ss1 * -4.5));
        if !hurt_recently {
            self.dragon_melee(id, &d, &b);
        }
        let ss2 = sin(f64::from(b.yaw * DEG - d.y_rot_a * 0.01));
        let cc2 = cos(f64::from(b.yaw * DEG - d.y_rot_a * 0.01));
        let y_offset = if d.phase.sitting() {
            -1.0
        } else {
            (d.history.get(5).0 - d.history.get(0).0) as f32
        };
        set(
            &mut d,
            HEAD,
            f64::from(ss2 * 6.5 * cc_tilt),
            f64::from(y_offset + ss_tilt * 6.5),
            f64::from(-cc2 * 6.5 * cc_tilt),
        );
        set(
            &mut d,
            NECK,
            f64::from(ss2 * 5.5 * cc_tilt),
            f64::from(y_offset + ss_tilt * 5.5),
            f64::from(-cc2 * 5.5 * cc_tilt),
        );
        let p1 = d.history.get(5);
        for i in 0..3 {
            let p0 = d.history.get(12 + i * 2);
            let rot = b.yaw * DEG + wrap_degrees_f64(f64::from(p0.1 - p1.1)) as f32 * DEG;
            let (ss, cc) = (sin(f64::from(rot)), cos(f64::from(rot)));
            let dd = (i as f32 + 1.0) * 2.0;
            set(
                &mut d,
                3 + i as usize,
                f64::from(-(ss1 * 1.5 + ss * dd) * cc_tilt),
                p0.0 - p1.0 - f64::from((dd + 1.5) * ss_tilt) + 1.5,
                f64::from((cc1 * 1.5 + cc * dd) * cc_tilt),
            );
        }
        let _ = old;
        let mut wall = false;
        for part in [HEAD, NECK, BODY] {
            let bx = d.part_box(part);
            wall |= self.dragon_check_walls(&mut d, bx);
        }
        d.in_wall = wall;

        let mob = self.mobs.get_mut(&id).expect("dragon mob");
        mob.position = Position {
            x: b.pos[0],
            y: b.pos[1],
            z: b.pos[2],
        };
        mob.velocity = Velocity {
            x: b.vel[0],
            y: b.vel[1],
            z: b.vel[2],
        };
        mob.rotation.yaw = b.yaw;
        mob.rotation.pitch = 0.0;
        mob.health = b.health;
        mob.dragon = Some(d);
        self.fight_update_dragon(uuid, b.health, b.max_health);
    }

    /// `EnderDragon.checkCrystals`: heals from the nearest crystal and looks for a new one.
    fn dragon_check_crystals(&mut self, d: &mut Dragon, b: &mut Body) {
        if let Some(c) = d.nearest_crystal {
            if !self.crystals.contains_key(&c) {
                d.nearest_crystal = None;
            } else if d.tick_count.is_multiple_of(10) && b.health < b.max_health {
                b.health = (b.health + 1.0).min(b.max_health);
            }
        }
        if d.rng.next_int_bound(10) == 0 {
            let around = Bx {
                min: [b.pos[0] - 8.0, b.pos[1], b.pos[2] - 8.0],
                max: [b.pos[0] + 8.0, b.pos[1] + 8.0, b.pos[2] + 8.0],
            }
            .inflate(32.0, 32.0, 32.0);
            let mut best: Option<(f64, i32)> = None;
            for (&cid, c) in &self.crystals {
                let bx = c.bbox();
                if !around.intersects(&bx) {
                    continue;
                }
                let dist = len2(sub([c.position.x, c.position.y, c.position.z], b.pos));
                if best.is_none_or(|(bd, _)| dist < bd) {
                    best = Some((dist, cid));
                }
            }
            d.nearest_crystal = best.map(|(_, id)| id);
        }
    }

    /// The flight step of `aiStep` towards the phase's fly target.
    fn dragon_fly(&self, d: &mut Dragon, b: &mut Body, target: [f64; 3]) {
        let (xdd, mut ydd, zdd) = (
            target[0] - b.pos[0],
            target[1] - b.pos[1],
            target[2] - b.pos[2],
        );
        let dist = xdd * xdd + ydd * ydd + zdd * zdd;
        let max = d.phase.fly_speed();
        let horizontal = (xdd * xdd + zdd * zdd).sqrt();
        if horizontal > 0.0 {
            ydd = (ydd / horizontal).clamp(f64::from(-max), f64::from(max));
        }
        b.vel[1] += ydd * 0.01;
        b.yaw = wrap_degrees(b.yaw);
        let aim = normalize(sub(target, b.pos));
        let dir = normalize([
            f64::from(sin(f64::from(b.yaw * DEG))),
            b.vel[1],
            -f64::from(cos(f64::from(b.yaw * DEG))),
        ]);
        let dot_ = ((dot(dir, aim) as f32 + 0.5) / 1.5).max(0.0);
        if xdd.abs() > f64::from(1.0e-5_f32) || zdd.abs() > f64::from(1.0e-5_f32) {
            let y_rot_d = clamp(
                wrap_degrees(180.0 - atan2(xdd, zdd) as f32 * (180.0 / std::f32::consts::PI) - b.yaw),
                -50.0,
                50.0,
            );
            d.y_rot_a *= 0.8;
            d.y_rot_a += y_rot_d * d.phase.turn_speed(b.vel[0].hypot(b.vel[2]));
            b.yaw += d.y_rot_a * 0.1;
        }
        let span = (2.0 / (dist + 1.0)) as f32;
        // `moveRelative(speed, (0, 0, -1))`.
        let speed = 0.06 * (dot_ * span + (1.0 - span));
        let (s, c) = (sin(f64::from(b.yaw * DEG)), cos(f64::from(b.yaw * DEG)));
        b.vel[0] += f64::from(speed * s);
        b.vel[2] += f64::from(-speed * c);
        let scale = if d.in_wall { f64::from(0.8_f32) } else { 1.0 };
        for a in 0..3 {
            b.pos[a] += b.vel[a] * scale;
        }
        let actual = normalize(b.vel);
        let slide = 0.8 + 0.15 * (dot(actual, dir) + 1.0) / 2.0;
        b.vel[0] *= slide;
        b.vel[1] *= f64::from(0.91_f32);
        b.vel[2] *= slide;
    }

    /// `DragonPhaseInstance.doServerTick` of the current phase.
    fn phase_tick(&mut self, id: i32, d: &mut Dragon, b: &mut Body) {
        match d.phase {
            Phase::HoldingPattern => {
                let dist = d.target.map_or(0.0, |t| len2(sub(t, b.pos)));
                if dist < 100.0 || dist > 22500.0 {
                    self.holding_new_target(d, b);
                }
            }
            Phase::StrafePlayer => self.strafe_tick(id, d, b),
            Phase::LandingApproach => {
                let dist = d.target.map_or(0.0, |t| len2(sub(t, b.pos)));
                if dist < 100.0 || dist > 22500.0 {
                    self.approach_new_target(d, b);
                }
            }
            Phase::Landing => {
                if d.target.is_none() {
                    let top = self.podium_top();
                    d.target = Some([top[0] + 0.5, top[1], top[2] + 0.5]);
                }
                if len2(sub(d.target.expect("target"), b.pos)) < 1.0 {
                    d.flame_count = 0;
                    self.change_phase(d, Phase::SittingScanning);
                }
            }
            Phase::Takeoff => self.takeoff_tick(d, b),
            Phase::SittingScanning => self.scanning_tick(d, b),
            Phase::SittingAttacking => {
                let ticks = d.attacking_ticks;
                d.attacking_ticks += 1;
                if ticks >= 40 {
                    self.change_phase(d, Phase::SittingFlaming);
                }
            }
            Phase::SittingFlaming => self.flaming_tick(id, d, b),
            Phase::ChargingPlayer => {
                let expired = d.time_since_charge > 0 && {
                    let t = d.time_since_charge;
                    d.time_since_charge += 1;
                    t >= 10
                };
                match d.target {
                    Some(target) if !expired => {
                        let dist = len2(sub(target, b.pos));
                        if !(100.0..=22500.0).contains(&dist) {
                            d.time_since_charge += 1;
                        }
                    }
                    _ => self.change_phase(d, Phase::HoldingPattern),
                }
            }
            Phase::Dying => {
                if d.target.is_none() {
                    let top = self.podium_top();
                    d.target = Some([top[0] + 0.5, top[1], top[2] + 0.5]);
                }
                let dist = len2(sub(d.target.expect("target"), b.pos));
                b.health = if dist < 100.0 || dist > 22500.0 { 0.0 } else { 1.0 };
            }
            Phase::Hovering => {
                if d.target.is_none() {
                    d.target = Some(b.pos);
                }
            }
        }
    }

    fn holding_new_target(&mut self, d: &mut Dragon, b: &Body) {
        if d.path.as_ref().is_some_and(Path::is_done) {
            let egg = self.podium_top();
            let crystals = self.alive_crystals();
            if d.rng.next_int_bound(crystals + 3) == 0 {
                self.change_phase(d, Phase::LandingApproach);
                return;
            }
            let near = self.nearest_survival(egg, None, None);
            let dist_sqr = near.map_or(64.0, |i| {
                let p = self.players[i].position;
                let c = [egg[0] + 0.5, egg[1] + 0.5, egg[2] + 0.5];
                len2(sub([p.x, p.y, p.z], c)) / 512.0
            });
            if let Some(i) = near
                && (d.rng.next_int_bound((dist_sqr + 2.0) as i32) == 0
                    || d.rng.next_int_bound(crystals + 2) == 0)
            {
                self.change_phase(d, Phase::StrafePlayer);
                self.strafe_set_target(d, b.pos, i);
                return;
            }
        }
        if d.path.as_ref().is_none_or(Path::is_done) {
            self.ring_target(d, b.pos);
        }
        Self::navigate(d);
    }

    fn approach_new_target(&mut self, d: &mut Dragon, b: &Body) {
        if d.path.as_ref().is_none_or(Path::is_done) {
            let current = self.closest_node(d, b.pos);
            let egg = self.podium_top();
            let near = self.nearest_survival(egg, None, None);
            let target = if let Some(i) = near {
                let p = self.players[i].position;
                let aim = normalize([p.x, 0.0, p.z]);
                self.closest_node(d, [-aim[0] * 40.0, 105.0, -aim[2] * 40.0])
            } else {
                self.closest_node(d, [40.0, egg[1], 0.0])
            };
            let finish = [egg[0] as i32, egg[1] as i32, egg[2] as i32];
            d.path = self.find_path(d, current, target, Some(finish));
            if let Some(p) = &mut d.path {
                p.advance();
            }
        }
        Self::navigate(d);
        if d.path.as_ref().is_some_and(Path::is_done) {
            self.change_phase(d, Phase::Landing);
        }
    }

    fn takeoff_tick(&mut self, d: &mut Dragon, b: &Body) {
        if !d.first_tick && d.path.is_some() {
            let egg = self.podium_top();
            let c = [egg[0] + 0.5, egg[1] + 0.5, egg[2] + 0.5];
            if len2(sub(b.pos, c)) >= 100.0 {
                self.change_phase(d, Phase::HoldingPattern);
            }
        } else {
            d.first_tick = false;
            let current = self.closest_node(d, b.pos);
            let look = self.head_look(d, b);
            let target = self.closest_node(d, [-look[0] * 40.0, 105.0, -look[2] * 40.0]);
            let target = self.wrap_node(target as i32);
            d.path = self.find_path(d, current, target as usize, None);
            if let Some(path) = &mut d.path {
                path.advance();
                if !path.is_done() {
                    let cur = path.next_node_pos();
                    path.advance();
                    let y = cur[1] as f32 + d.rng.next_float() * 20.0;
                    d.target = Some([f64::from(cur[0]), f64::from(y), f64::from(cur[2])]);
                }
            }
        }
    }

    /// `EnderDragon.getHeadLookVector`.
    fn head_look(&self, d: &Dragon, b: &Body) -> [f64; 3] {
        match d.phase {
            Phase::Landing | Phase::Takeoff => {
                let egg = self.podium_top();
                let c = [egg[0] + 0.5, egg[1] + 0.5, egg[2] + 0.5];
                let dist = ((len2(sub(b.pos, c)).sqrt()) as f32 / 4.0).max(1.0);
                let offset = 6.0 / dist;
                view(-offset * 1.5 * 5.0, b.yaw)
            }
            p if p.sitting() => view(-45.0, b.yaw),
            _ => view(0.0, b.yaw),
        }
    }

    fn scanning_tick(&mut self, d: &mut Dragon, b: &mut Body) {
        d.scanning_time += 1;
        let target = self.nearest_survival(b.pos, Some(20.0), Some(10.0));
        if let Some(i) = target {
            if d.scanning_time > 25 {
                self.change_phase(d, Phase::SittingAttacking);
            } else {
                let p = self.players[i].position;
                let aim = normalize([p.x - b.pos[0], 0.0, p.z - b.pos[2]]);
                let dir = normalize(facing(b.yaw));
                let angle = (dot(dir, aim) as f32).clamp(-1.0, 1.0).acos() * 180.0
                    / std::f32::consts::PI
                    + 0.5;
                if !(0.0..=10.0).contains(&angle) {
                    let head = d.parts[HEAD];
                    let xd = p.x - head[0];
                    let zd = p.z - head[2];
                    let y_rot_delta = (wrap_degrees_f64(
                        180.0 - atan2(xd, zd) * f64::from(180.0_f32) / f64::from(std::f32::consts::PI)
                            - f64::from(b.yaw),
                    ))
                    .clamp(-100.0, 100.0);
                    d.y_rot_a *= 0.8;
                    let mut dist = (xd * xd + zd * zd).sqrt() as f32 + 1.0;
                    let rot_speed = dist;
                    if dist > 40.0 {
                        dist = 40.0;
                    }
                    d.y_rot_a += y_rot_delta as f32 * (0.7 / dist / rot_speed);
                    b.yaw += d.y_rot_a;
                }
            }
        } else if d.scanning_time >= 100 {
            let charge = self.nearest_survival(b.pos, Some(150.0), None);
            self.change_phase(d, Phase::Takeoff);
            if let Some(i) = charge {
                let p = self.players[i].position;
                self.change_phase(d, Phase::ChargingPlayer);
                d.target = Some([p.x, p.y, p.z]);
            }
        }
    }

    fn flaming_tick(&mut self, id: i32, d: &mut Dragon, _b: &Body) {
        d.flame_ticks += 1;
        if d.flame_ticks >= 200 {
            let next = if d.flame_count >= 4 {
                Phase::Takeoff
            } else {
                Phase::SittingScanning
            };
            self.change_phase(d, next);
        } else if d.flame_ticks == 10 {
            let head = d.parts[HEAD];
            let pos = self.mobs[&id].position;
            let look = normalize([head[0] - pos.x, 0.0, head[2] - pos.z]);
            let x = head[0] + look[0] * 5.0 / 2.0;
            let z = head[2] + look[2] * 5.0 / 2.0;
            let initial_y = head[1] + 0.5;
            let mut y = initial_y;
            let cell = |y: f64| BlockPos::new(x.floor() as i32, y.floor() as i32, z.floor() as i32);
            while self.block_at(cell(y)).is_some_and(|s| s.is_air()) {
                y -= 1.0;
                if y < 0.0 {
                    y = initial_y;
                    break;
                }
            }
            let y = y.floor() + 1.0;
            let effects = vec![composter_world::EffectInstance::new(
                crate::game::effects::ids::INSTANT_DAMAGE,
                1,
                0,
            )];
            d.flame = Some(self.spawn_effect_cloud(Position { x, y, z }, 5.0, 200, 0.0, effects));
        }
    }

    /// `DragonStrafePlayerPhase.doServerTick`.
    fn strafe_tick(&mut self, id: i32, d: &mut Dragon, b: &mut Body) {
        let target = d
            .strafe_target
            .and_then(|u| self.player_index(u))
            .filter(|&i| !self.players[i].dead && !self.players[i].closing);
        let Some(ti) = target else {
            self.change_phase(d, Phase::HoldingPattern);
            return;
        };
        let at = self.players[ti].position;
        if d.path.as_ref().is_some_and(Path::is_done) {
            let xd = at.x - b.pos[0];
            let zd = at.z - b.pos[2];
            let dist = (xd * xd + zd * zd).sqrt();
            let ho = (f64::from(0.4_f32) + dist / 80.0 - 1.0).min(10.0);
            d.target = Some([at.x, at.y + ho, at.z]);
        }
        let dist = d.target.map_or(0.0, |t| len2(sub(t, b.pos)));
        if dist < 100.0 || dist > 22500.0 {
            if d.path.as_ref().is_none_or(Path::is_done) {
                self.ring_target(d, b.pos);
            }
            Self::navigate(d);
        }
        let player = [at.x, at.y, at.z];
        if len2(sub(player, b.pos)) < 4096.0 {
            let eye = [b.pos[0], b.pos[1] + EYE_HEIGHT, b.pos[2]];
            let seen = self.clear_line(
                eye,
                [
                    at.x,
                    at.y + crate::game::mining::eye_height(self.players[ti].sneaking),
                    at.z,
                ],
            );
            if seen {
                d.fireball_charge += 1;
                let aim = normalize([at.x - b.pos[0], 0.0, at.z - b.pos[2]]);
                let dir = normalize(facing(b.yaw));
                let angle = (dot(dir, aim) as f32).clamp(-1.0, 1.0).acos() * 180.0
                    / std::f32::consts::PI
                    + 0.5;
                if d.fireball_charge >= 5 && (0.0..10.0).contains(&angle) {
                    let head = d.parts[HEAD];
                    let v = view(0.0, b.yaw);
                    let start = [head[0] - v[0], head[1] + 0.5 + 0.5, head[2] - v[2]];
                    let direction = [
                        at.x - start[0],
                        at.y + 0.9 - start[1],
                        at.z - start[2],
                    ];
                    self.emit_sound(
                        "minecraft:entity.ender_dragon.shoot",
                        Position {
                            x: b.pos[0],
                            y: b.pos[1],
                            z: b.pos[2],
                        },
                        64.0,
                        1.0,
                    );
                    self.launch_fireball(
                        ProjectileKind::DragonFireball,
                        id,
                        Position {
                            x: start[0],
                            y: start[1],
                            z: start[2],
                        },
                        direction,
                        0,
                    );
                    d.fireball_charge = 0;
                    if let Some(p) = &mut d.path {
                        while !p.is_done() {
                            p.advance();
                        }
                    }
                    self.change_phase(d, Phase::HoldingPattern);
                }
            } else if d.fireball_charge > 0 {
                d.fireball_charge -= 1;
            }
        } else if d.fireball_charge > 0 {
            d.fireball_charge -= 1;
        }
    }

    /// Wing knockback and the head and neck bites of `aiStep`.
    fn dragon_melee(&mut self, id: i32, d: &Dragon, b: &Body) {
        let sitting = d.phase.sitting();
        let body = d.part_box(BODY);
        let (xm, zm) = (
            (body.min[0] + body.max[0]) / 2.0,
            (body.min[2] + body.max[2]) / 2.0,
        );
        let from = Position {
            x: b.pos[0],
            y: b.pos[1],
            z: b.pos[2],
        };
        let attacker = self.mobs[&id].uuid;
        for wing in [WING1, WING2] {
            let bx = d.part_box(wing).inflate(4.0, 2.0, 4.0).translate([0.0, -2.0, 0.0]);
            for victim in self.victims_in(&bx, id) {
                let (px, pz) = victim.position(self);
                let (xd, zd) = (px - xm, pz - zm);
                let dd = (xd * xd + zd * zd).max(0.1);
                victim.push(self, [xd / dd * 4.0, f64::from(0.2_f32), zd / dd * 4.0]);
                if !sitting {
                    victim.hurt(self, attacker, 5.0, from);
                }
            }
        }
        for part in [HEAD, NECK] {
            let bx = d.part_box(part).inflate(1.0, 1.0, 1.0);
            for victim in self.victims_in(&bx, id) {
                victim.hurt(self, attacker, 10.0, from);
            }
        }
    }

    /// Players (not creative or spectating) and living mobs inside `bx`.
    fn victims_in(&self, bx: &Bx, except: i32) -> Vec<Victim> {
        let mut found = Vec::new();
        for (i, p) in self.players.iter().enumerate() {
            if p.here
                && p.loaded
                && !p.dead
                && !p.closing
                && matches!(
                    p.game_mode,
                    crate::session::GameMode::Survival | crate::session::GameMode::Adventure
                )
                && bx.intersects(&player_box(p))
            {
                found.push(Victim::Player(i));
            }
        }
        for (&mid, m) in &self.mobs {
            if mid != except && m.alive() && m.dragon.is_none() && bx.intersects(&m.bbox()) {
                found.push(Victim::Mob(mid));
            }
        }
        found
    }

    /// `EnderDragon.checkWalls`: breaks every block of `bx` that is not `dragon_immune` (with
    /// mob griefing on); true when something solid was left standing.
    fn dragon_check_walls(&mut self, d: &mut Dragon, bx: Bx) -> bool {
        let lo = [
            bx.min[0].floor() as i32,
            bx.min[1].floor() as i32,
            bx.min[2].floor() as i32,
        ];
        let hi = [
            bx.max[0].floor() as i32,
            bx.max[1].floor() as i32,
            bx.max[2].floor() as i32,
        ];
        let air = composter_data::blocks::default_state("minecraft:air");
        let mut hit_wall = false;
        let mut changes = Vec::new();
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    let pos = BlockPos::new(x, y, z);
                    let Some(state) = self.block_at(pos) else {
                        continue;
                    };
                    match dragon_breaks(state, self.rule(composter_world::gamerules::Rule::MobGriefing)) {
                        Breaks::Nothing => {}
                        Breaks::Wall => hit_wall = true,
                        Breaks::Destroy => {
                            if let Some(air) = air {
                                changes.push((pos, air));
                            }
                        }
                    }
                }
            }
        }
        if !changes.is_empty() {
            // `levelEvent(2008)` is the explosion particle only; the blocks just vanish.
            self.apply_block_changes(&changes, ContainerFate::Discard);
            let _ = d.rng.next_int_bound(1);
        }
        hit_wall
    }

    /// One tick of a dying dragon (`EnderDragon.tickDeath`).
    pub(in crate::game) fn tick_dragon_death(&mut self, id: i32) {
        let Some(mut d) = self.mobs.get_mut(&id).and_then(|m| m.dragon.take()) else {
            return;
        };
        d.id = id;
        let (uuid, position) = {
            let m = &self.mobs[&id];
            (m.uuid, m.position)
        };
        d.death_time += 1;
        if d.death_time == 1 {
            let sound = "minecraft:entity.ender_dragon.death";
            if !self.global_sound(sound, position, 5.0) {
                self.emit_sound(sound, position, 64.0, 1.0);
            }
        }
        let in_fight = self.end_fight.dragon_uuid == Some(uuid);
        let xp = if in_fight && !self.end_fight.previously_killed {
            12000
        } else {
            500
        };
        if d.death_time > 150 && d.death_time % 5 == 0 {
            self.award_experience(position, [0.0; 3], (xp as f32 * 0.08) as i32);
        }
        // `move(SELF, (0, 0.1, 0))`.
        for p in &mut d.parts {
            p[1] += f64::from(0.1_f32);
        }
        let done = d.death_time >= 200;
        let mob = self.mobs.get_mut(&id).expect("dragon mob");
        mob.position.y += f64::from(0.1_f32);
        mob.dragon = Some(d);
        if done {
            let at = self.mobs[&id].position;
            self.award_experience(at, [0.0; 3], (xp as f32 * 0.2) as i32);
            self.fight_dragon_killed(uuid);
            self.mobs.remove(&id);
        }
    }

    /// The phase of dragon `id`.
    #[cfg(test)]
    pub(in crate::game) fn dragon_phase_of(&self, id: i32) -> Option<Phase> {
        self.mobs.get(&id)?.dragon.as_ref().map(|d| d.phase)
    }
}

/// Something a dragon part can hit.
enum Victim {
    Player(usize),
    Mob(i32),
}

impl Victim {
    fn position(&self, game: &Game) -> (f64, f64) {
        match *self {
            Victim::Player(i) => (game.players[i].position.x, game.players[i].position.z),
            Victim::Mob(id) => game
                .mobs
                .get(&id)
                .map_or((0.0, 0.0), |m| (m.position.x, m.position.z)),
        }
    }

    fn push(&self, game: &mut Game, v: [f64; 3]) {
        match *self {
            Victim::Player(i) => game.players[i].send(ViewUpdate::Velocity(Velocity {
                x: v[0],
                y: v[1],
                z: v[2],
            })),
            Victim::Mob(id) => {
                if let Some(m) = game.mobs.get_mut(&id) {
                    m.velocity.x += v[0];
                    m.velocity.y += v[1];
                    m.velocity.z += v[2];
                }
            }
        }
    }

    fn hurt(&self, game: &mut Game, attacker: Uuid, amount: f32, from: Position) {
        match *self {
            Victim::Player(i) => {
                game.damage_player_from(i, DamageCause::Attack { attacker }, amount, Some(from), false);
            }
            Victim::Mob(id) => {
                game.hurt_mob(id, from, amount);
            }
        }
    }
}

/// `EnderDragon.hurt`: the head and neck take the full damage, every other part a quarter of
/// it plus at most 1.
pub(in crate::game) fn part_damage(part: usize, damage: f32) -> f32 {
    if part == HEAD || part == NECK {
        damage
    } else {
        damage / 4.0 + damage.min(1.0)
    }
}

/// What the dragon's body does to a block it flies through.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(in crate::game) enum Breaks {
    Nothing,
    Wall,
    Destroy,
}

/// `checkWalls` for one block: air and `#dragon_transparent` are passed through, `#dragon_immune`
/// blocks (and every block when mob griefing is off) stop the dragon, anything else is broken.
pub(in crate::game) fn dragon_breaks(state: composter_world::BlockState, griefing: bool) -> Breaks {
    use composter_data::tags::block_has_tag;
    if state.is_air() || block_has_tag(state, "minecraft:dragon_transparent") {
        Breaks::Nothing
    } else if griefing && !block_has_tag(state, "minecraft:dragon_immune") {
        Breaks::Destroy
    } else {
        Breaks::Wall
    }
}

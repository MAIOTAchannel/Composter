//! Arrows, spectral arrows (and tipped arrows, which are arrows whose stack carries potion
//! contents) and tridents: flight, sticking, damage, pickup, trident return and the Java NBT
//! form.
//!
//! Follows vanilla Java Edition 26.3 (`AbstractArrow`, `ThrownTrident`, `Projectile`):
//! - Each tick the arrow travels its current velocity (checked against block collision boxes
//!   and entity boxes inflated by 0.3), then loses speed (`0.99` in air, `0.6` in water; the
//!   trident `0.99` in both) and gravity `0.05` pulls it down.
//! - A block hit moves the arrow back `0.05` along each moving axis, zeroes its motion and
//!   sticks it (`inGround`, shake 7 ticks, no crit or piercing any more). A stuck arrow
//!   despawns after 1200 ticks, falls again if its block disappears, and can be picked up once
//!   the shake is over, according to its [`Pickup`] rule.
//! - An entity hit deals `ceil(speed * base damage)`, plus a random `0..=damage / 2 + 1` for a
//!   critical arrow. Power adds `1.0 + 0.5 * (level - 1)` to the base damage, Punch pushes by
//!   `level * 0.6`. A hit that does no damage (invulnerability window, creative player,
//!   shield) bounces the arrow off at a tenth of its speed.
//! - A trident deals 8, stays in the world after its hit and returns to its owner when it has
//!   Loyalty.
//!
//! Not modelled: Flame setting entities on fire (there is no fire state; the arrow itself
//! burns and shows it), potion and glowing effects on hit, hit sounds for the shooter, the
//! `inBlockState` field.

use composter_data::{blocks, enchantments, items};
use composter_nbt::{Compound, Tag};
use composter_world::{BlockPos, BlockState, Enchantment, ItemDiskComponents, ItemMeta};
use uuid::Uuid;

use super::inventory::{add_to_main, enchant_level};
use super::items::player_box;
use super::mining::eye_height;
use super::phys::{Bx, origin, ray_box, state_boxes, swept, visit_static};
use super::projectiles::Projectile;
use super::{EntityState, Game};
use crate::extension::DamageCause;
use crate::session::{
    GameMode, ItemStack, Position, ProjectileKind, ProjectileStateData, Rotation, Velocity,
    ViewUpdate,
};

/// `AbstractArrow.baseDamage`.
pub(super) const ARROW_BASE_DAMAGE: f64 = 2.0;
/// Damage of a thrown trident.
pub(super) const TRIDENT_DAMAGE: f32 = 8.0;
const GRAVITY: f64 = 0.05;
const SHAKE_TICKS: u8 = 7;
const DESPAWN_LIFE: u16 = 1200;
/// Width and height of the arrow and trident entities.
const SIZE: f64 = 0.5;
/// Fire ticks Flame puts on an arrow (`ignite` 100 seconds).
pub(super) const FLAME_FIRE_TICKS: i32 = 100 * 20;

fn air_drag() -> f64 {
    f64::from(0.99_f32)
}

fn water_drag(kind: ProjectileKind) -> f64 {
    if kind == ProjectileKind::Trident {
        f64::from(0.99_f32)
    } else {
        f64::from(0.6_f32)
    }
}

/// Who may pick a stuck arrow up (`AbstractArrow.Pickup`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pickup {
    Disallowed,
    Allowed,
    CreativeOnly,
}

impl Pickup {
    fn ordinal(self) -> i8 {
        match self {
            Self::Disallowed => 0,
            Self::Allowed => 1,
            Self::CreativeOnly => 2,
        }
    }

    fn from_ordinal(n: i8) -> Self {
        match n {
            1 => Self::Allowed,
            2 => Self::CreativeOnly,
            _ => Self::Disallowed,
        }
    }
}

/// The state of an arrow or trident beyond what every projectile has.
#[derive(Debug, Clone)]
pub(super) struct ShotData {
    pub pickup: Pickup,
    pub in_ground: bool,
    pub shake: u8,
    /// Ticks spent stuck (`life`); the arrow despawns at 1200.
    pub life: u16,
    pub crit: bool,
    pub pierce: u8,
    pub base_damage: f64,
    /// The bow or crossbow it was fired from (enchantments), `None` for dispensers.
    pub weapon: Option<ItemStack>,
    pub owner_uuid: Option<Uuid>,
    pub fire_ticks: i32,
    /// Entities a piercing arrow already went through.
    pub pierced: Vec<i32>,
    /// What this arrow killed so far (`piercedAndKilledEntities`), for `killed_by_arrow`.
    pub killed: Vec<super::predicates::EntityFacts>,
    /// Trident: hit something already (no more damage; Loyalty may bring it back).
    pub dealt_damage: bool,
    /// Trident: flying back to the owner.
    pub no_physics: bool,
    pub in_ground_time: u32,
    returned_sound: bool,
    /// The block state it is stuck in (to notice the block going away).
    in_block: Option<BlockState>,
    /// What observers were last told.
    pub synced: ProjectileStateData,
}

impl ShotData {
    pub(super) fn new(pickup: Pickup) -> Self {
        Self {
            pickup,
            in_ground: false,
            shake: 0,
            life: 0,
            crit: false,
            pierce: 0,
            base_damage: ARROW_BASE_DAMAGE,
            weapon: None,
            owner_uuid: None,
            fire_ticks: 0,
            pierced: Vec::new(),
            killed: Vec::new(),
            dealt_damage: false,
            no_physics: false,
            in_ground_time: 0,
            returned_sound: false,
            in_block: None,
            synced: ProjectileStateData::default(),
        }
    }

    /// What clients display.
    pub(super) fn display(&self, kind: ProjectileKind, stack: &ItemStack) -> ProjectileStateData {
        let trident = kind == ProjectileKind::Trident;
        ProjectileStateData {
            crit: self.crit,
            in_ground: self.in_ground,
            pierce_level: self.pierce,
            on_fire: self.fire_ticks > 0,
            loyalty: if trident {
                enchant_level(stack, "minecraft:loyalty").min(127)
            } else {
                0
            },
            foil: trident
                && stack
                    .meta
                    .as_ref()
                    .is_some_and(|m| !m.enchantments.is_empty()),
        }
    }
}

/// Everything needed to launch an arrow or trident.
///
/// A dispenser launches an arrow with `power` 1.1 and `uncertainty` 6.0, no owner, no weapon
/// and [`Pickup::Allowed`] through [`Game::spawn_arrow`].
pub(super) struct ShotSpec {
    pub kind: ProjectileKind,
    /// What picking it up gives back (one item; potion contents stay on it).
    pub stack: ItemStack,
    /// Entity id of the shooting player, 0 for none.
    pub owner: i32,
    pub owner_uuid: Option<Uuid>,
    pub position: Position,
    /// Direction to shoot in; it is normalised.
    pub direction: [f64; 3],
    pub power: f32,
    pub uncertainty: f32,
    /// The shooter's own motion added to the shot.
    pub inherit: Velocity,
    pub crit: bool,
    pub pickup: Pickup,
    pub weapon: Option<ItemStack>,
}

/// Vanilla `BowItem.getPowerForTime`.
pub(super) fn bow_power(ticks: u32) -> f32 {
    let t = ticks as f32 / 20.0;
    ((t * t + t * 2.0) / 3.0).min(1.0)
}

/// `ceil(speed * base damage)`; a critical arrow adds a roll of `0..damage / 2 + 2`.
pub(super) fn arrow_damage(
    speed: f64,
    base_damage: f64,
    crit: bool,
    mut roll: impl FnMut(u32) -> u32,
) -> i32 {
    let mut damage = (speed * base_damage).clamp(0.0, f64::from(i32::MAX)).ceil() as i32;
    if crit {
        damage = damage.saturating_add(roll((damage / 2 + 2) as u32) as i32);
    }
    damage
}

/// What is left of the velocity after a tick of flight: drag, then gravity.
pub(super) fn decay_velocity(
    velocity: Velocity,
    water: bool,
    kind: ProjectileKind,
    gravity: bool,
) -> Velocity {
    let drag = if water { water_drag(kind) } else { air_drag() };
    Velocity {
        x: velocity.x * drag,
        y: velocity.y * drag - if gravity { GRAVITY } else { 0.0 },
        z: velocity.z * drag,
    }
}

/// One tick of free flight: the arrow travels its velocity, then loses speed and falls.
#[cfg(test)]
pub(super) fn flight_step(
    position: Position,
    velocity: Velocity,
    water: bool,
    kind: ProjectileKind,
) -> (Position, Velocity) {
    let moved = Position {
        x: position.x + velocity.x,
        y: position.y + velocity.y,
        z: position.z + velocity.z,
    };
    (moved, decay_velocity(velocity, water, kind, true))
}

fn lerp_rotation(old: f32, new: f32) -> f32 {
    let mut old = old;
    while new - old < -180.0 {
        old -= 360.0;
    }
    while new - old >= 180.0 {
        old += 360.0;
    }
    old + 0.2 * (new - old)
}

pub(super) fn rotation_of(v: Velocity) -> Rotation {
    Rotation {
        yaw: v.x.atan2(v.z).to_degrees() as f32,
        pitch: v.y.atan2(v.x.hypot(v.z)).to_degrees() as f32,
    }
}

enum Target {
    Player(i32),
    Mob(i32),
}

enum HitOutcome {
    /// The arrow is gone.
    Removed,
    /// The arrow went through (piercing) and flies on.
    Pierced,
    /// The arrow stopped where it is (bounced off or the trident's hit).
    Stopped,
}

impl Game {
    /// Launches an arrow or trident. Returns its entity id.
    pub(super) fn spawn_arrow(&mut self, spec: ShotSpec) -> i32 {
        let [dx, dy, dz] = spec.direction;
        let length = (dx * dx + dy * dy + dz * dz).sqrt();
        let (dx, dy, dz) = if length > 0.0 {
            (dx / length, dy / length, dz / length)
        } else {
            (0.0, -1.0, 0.0)
        };
        let uncertainty = f64::from(spec.uncertainty) * 0.0172275;
        let power = f64::from(spec.power);
        let spread = |rng: &mut super::rng::Rng| (rng.next_f64() - rng.next_f64()) * uncertainty;
        let shot_velocity = Velocity {
            x: (dx + spread(&mut self.rng)) * power,
            y: (dy + spread(&mut self.rng)) * power,
            z: (dz + spread(&mut self.rng)) * power,
        };
        // The rotation follows the shot itself, before the shooter's motion is added.
        let rotation = rotation_of(shot_velocity);
        let velocity = Velocity {
            x: shot_velocity.x + spec.inherit.x,
            y: shot_velocity.y + spec.inherit.y,
            z: shot_velocity.z + spec.inherit.z,
        };
        let mut stack = spec.stack;
        stack.count = 1;
        let mut shot = ShotData::new(spec.pickup);
        shot.crit = spec.crit;
        shot.owner_uuid = spec.owner_uuid;
        if let Some(weapon) = &spec.weapon {
            shot.pierce = enchant_level(weapon, "minecraft:piercing");
            if enchant_level(weapon, "minecraft:flame") > 0 {
                shot.fire_ticks = FLAME_FIRE_TICKS;
            }
        }
        shot.weapon = spec.weapon;
        let projectile = Projectile {
            uuid: self.rng.uuid(),
            owner: spec.owner,
            kind: spec.kind,
            stack,
            position: spec.position,
            velocity,
            synced: EntityState {
                position: spec.position,
                rotation,
                on_ground: false,
            },
            rotation,
            shot: Some(shot),
            created: self.birth_tick(),
            common: Default::default(),
            firework: None,
            eye: None,
            fishing: None,
            left_owner: false,
        };
        let id = self.alloc_entity_id();
        let (owner, at) = (projectile.shot.as_ref().and_then(|s| s.owner_uuid), spec.position);
        if !self.launch_projectile_entity(id, projectile) {
            return id;
        }
        if let Some(owner) = owner {
            // `Projectile.shoot`: `PROJECTILE_SHOOT` by the shooter.
            self.game_event(
                super::sculk::GameEvent::ProjectileShoot,
                [at.x, at.y, at.z],
                super::sculk::Source::entity(owner),
            );
        }
        id
    }

    /// One tick of an arrow or trident. `None`: it is gone.
    pub(super) fn tick_shot(&mut self, mut p: Projectile) -> Option<Projectile> {
        let mut shot = p.shot.take().expect("a shot projectile");
        let alive = self.tick_shot_inner(&mut p, &mut shot);
        p.shot = Some(shot);
        alive.then_some(p)
    }

    fn tick_shot_inner(&mut self, p: &mut Projectile, s: &mut ShotData) -> bool {
        let kind = p.kind;
        if kind == ProjectileKind::Trident && !self.tick_trident_return(p, s) {
            return false;
        }
        let physics = !s.no_physics;
        if physics && !s.in_ground {
            // Flowing water and lava carry a flying arrow (`updateFluidHeightAndDoFluidPushing`).
            let body = Bx::around(p.position, SIZE, SIZE);
            let mut v = [p.velocity.x, p.velocity.y, p.velocity.z];
            for kind in [blocks::FluidKind::Water, blocks::FluidKind::Lava] {
                let (depth, flow) = self.fluid_push(&body, kind, false);
                if depth > 0.0 {
                    Game::apply_fluid_push(kind, flow, &mut v);
                }
            }
            p.velocity = Velocity {
                x: v[0],
                y: v[1],
                z: v[2],
            };
        }
        let movement = p.velocity;
        let cell = BlockPos::new(
            p.position.x.floor() as i32,
            p.position.y.floor() as i32,
            p.position.z.floor() as i32,
        );
        let here = self.block_at(cell);
        if physics && let Some(state) = here.filter(|b| !b.is_air()) {
            let at = origin(cell);
            let inside = state_boxes(state, at).any(|b| {
                (0..3).all(|a| {
                    let c = [p.position.x, p.position.y, p.position.z][a];
                    c >= b.min[a] && c <= b.max[a]
                })
            });
            if inside {
                p.velocity = Velocity::default();
                if !s.in_ground {
                    // `Projectile.onHitBlock`: `PROJECTILE_LAND` heard through the owner.
                    self.game_event(
                        super::sculk::GameEvent::ProjectileLand,
                        [p.position.x, p.position.y, p.position.z],
                        super::sculk::Source::projectile(s.owner_uuid),
                    );
                }
                s.in_ground = true;
            }
        }
        s.shake = s.shake.saturating_sub(1);
        let water = here
            .and_then(blocks::fluid)
            .is_some_and(|f| f.kind == blocks::FluidKind::Water);
        if water {
            s.fire_ticks = 0;
        }
        if s.in_ground && physics {
            if s.in_block != here && self.should_fall(p.position) {
                // The block it was stuck in is gone.
                s.in_ground = false;
                p.velocity = Velocity {
                    x: p.velocity.x * f64::from(self.rng.next_f32() * 0.2),
                    y: p.velocity.y * f64::from(self.rng.next_f32() * 0.2),
                    z: p.velocity.z * f64::from(self.rng.next_f32() * 0.2),
                };
                s.life = 0;
            } else if kind != ProjectileKind::Trident
                || s.pickup != Pickup::Allowed
                || enchant_level(&p.stack, "minecraft:loyalty") == 0
            {
                s.life += 1;
                if s.life >= DESPAWN_LIFE {
                    return false;
                }
            }
            s.in_ground_time += 1;
        } else {
            s.in_ground_time = 0;
            if s.fire_ticks > 0 {
                s.fire_ticks -= 1;
            }
            let heading = if physics {
                rotation_of(movement)
            } else {
                rotation_of(Velocity {
                    x: -movement.x,
                    y: movement.y,
                    z: -movement.z,
                })
            };
            let target = Rotation {
                yaw: heading.yaw,
                pitch: rotation_of(movement).pitch,
            };
            p.rotation = Rotation {
                yaw: lerp_rotation(p.rotation.yaw, target.yaw),
                pitch: lerp_rotation(p.rotation.pitch, target.pitch),
            };
            let start = [p.position.x, p.position.y, p.position.z];
            let step = [movement.x, movement.y, movement.z];
            let trip = swept(&Bx::around(p.position, SIZE, SIZE), step).inflate(1.0, 1.0, 1.0);
            p.left_owner |= p.owner == 0
                || !self.players.iter().any(|owner| {
                    owner.entity_id == p.owner
                        && !owner.closing
                        && trip.intersects(&player_box(owner))
                });
            if physics {
                if !self.shot_travel(p, s, start, step) {
                    return false;
                }
            } else {
                p.position = Position {
                    x: start[0] + step[0],
                    y: start[1] + step[1],
                    z: start[2] + step[2],
                };
            }
            p.velocity = decay_velocity(p.velocity, water, kind, physics && !s.in_ground);
        }
        if (s.in_ground || s.no_physics) && s.shake == 0 {
            return !self.shot_picked_up(p, s);
        }
        true
    }

    /// `Entity.noCollision(AABB(pos).inflate(0.06))` negated.
    fn should_fall(&self, position: Position) -> bool {
        let area = Bx {
            min: [position.x - 0.06, position.y - 0.06, position.z - 0.06],
            max: [position.x + 0.06, position.y + 0.06, position.z + 0.06],
        };
        let mut free = true;
        visit_static(
            &area,
            |pos| self.block_at(pos),
            |_, shape| {
                free &= !area.intersects(&shape);
            },
        );
        free
    }

    /// Trident Loyalty: fly back to the owner once the trident hit something (or is already
    /// returning). False: the trident is gone.
    fn tick_trident_return(&mut self, p: &mut Projectile, s: &mut ShotData) -> bool {
        if s.in_ground_time > 4 {
            s.dealt_damage = true;
        }
        let loyalty = i32::from(enchant_level(&p.stack, "minecraft:loyalty").min(127));
        if loyalty == 0 || !(s.dealt_damage || s.no_physics) || p.owner == 0 {
            return true;
        }
        let owner = self.players.iter().find(|o| {
            o.entity_id == p.owner
                && o.loaded
                && !o.closing
                && !o.dead
                && o.game_mode != GameMode::Spectator
        });
        let Some(owner) = owner else {
            if s.pickup == Pickup::Allowed {
                let at = p.position;
                self.spawn_item_raw(at, p.stack.clone(), Velocity::default(), 10);
            }
            return false;
        };
        let eye = Position {
            x: owner.position.x,
            y: owner.position.y + eye_height(owner.sneaking),
            z: owner.position.z,
        };
        s.no_physics = true;
        let to = [
            eye.x - p.position.x,
            eye.y - p.position.y,
            eye.z - p.position.z,
        ];
        let length = (to[0] * to[0] + to[1] * to[1] + to[2] * to[2]).sqrt();
        p.position.y += to[1] * 0.015 * f64::from(loyalty);
        let accel = 0.05 * f64::from(loyalty);
        let unit = if length > 0.0 {
            [to[0] / length, to[1] / length, to[2] / length]
        } else {
            [0.0; 3]
        };
        p.velocity = Velocity {
            x: p.velocity.x * 0.95 + unit[0] * accel,
            y: p.velocity.y * 0.95 + unit[1] * accel,
            z: p.velocity.z * 0.95 + unit[2] * accel,
        };
        if !s.returned_sound {
            s.returned_sound = true;
            self.emit_sound("minecraft:item.trident.return", p.position, 10.0, 1.0);
        }
        true
    }

    /// Moves the arrow along `step`, hitting entities on the way and the first block.
    /// False: the arrow is gone.
    fn shot_travel(
        &mut self,
        p: &mut Projectile,
        s: &mut ShotData,
        start: [f64; 3],
        step: [f64; 3],
    ) -> bool {
        let region = swept(
            &Bx {
                min: start,
                max: start,
            },
            step,
        );
        let mut block: Option<(f64, BlockPos, bool)> = None;
        visit_static(
            &region,
            |pos| self.block_at(pos),
            |pos, shape| {
                if let Some(t) = ray_box(start, step, &shape)
                    && block.is_none_or(|(best, _, _)| t < best)
                {
                    block = Some((t, pos, self.block_at(pos).is_some()));
                }
            },
        );
        if block.is_some_and(|(_, _, loaded)| !loaded) {
            return false;
        }
        let end_t = block.map_or(1.0, |(t, _, _)| t);
        let trip = swept(&Bx::around(p.position, SIZE, SIZE), step).inflate(1.0, 1.0, 1.0);
        let mut hits: Vec<(f64, Target)> = Vec::new();
        for other in &self.players {
            if other.loaded
                && !other.closing
                && !other.dead
                && other.solid_body()
                && (other.entity_id != p.owner || p.left_owner)
                && !s.pierced.contains(&other.entity_id)
                && let Some(t) = super::phys::clip_box(start, step, &player_box(other).inflate(0.3, 0.3, 0.3))
                && t <= end_t
            {
                hits.push((t, Target::Player(other.entity_id)));
            }
        }
        for (&id, mob) in &self.mobs {
            if id != p.owner
                && mob.appearance().health > 0.0
                && !s.pierced.contains(&id)
                && mob.bbox().intersects(&trip)
                && let Some(t) = super::phys::clip_box(start, step, &mob.bbox().inflate(0.3, 0.3, 0.3))
                && t <= end_t
            {
                hits.push((t, Target::Mob(id)));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        // An end crystal in the way explodes and stops the shot.
        let crystal = self
            .crystals
            .iter()
            .filter_map(|(&id, c)| {
                super::phys::clip_box(start, step, &c.bbox().inflate(0.3, 0.3, 0.3))
                    .filter(|t| *t <= end_t)
                    .map(|t| (t, id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((t, id)) = crystal
            && hits.first().is_none_or(|h| t <= h.0)
            && !s.dealt_damage
        {
            p.position = Position {
                x: start[0] + step[0] * t,
                y: start[1] + step[1] * t,
                z: start[2] + step[2] * t,
            };
            let by_player = s.owner_uuid.and_then(|u| self.player_index(u));
            if self.hit_crystal(id, super::crystals::CrystalHit::Projectile(by_player)) {
                return false;
            }
        }
        // An armor stand in the way is broken by the shot (`ALWAYS_KILLS_ARMOR_STANDS`).
        let stand = self
            .hangings
            .iter()
            .filter(|(_, h)| h.stand().is_some())
            .filter_map(|(&id, h)| {
                super::phys::clip_box(start, step, &h.bbox().inflate(0.3, 0.3, 0.3))
                    .filter(|t| *t <= end_t)
                    .map(|t| (t, id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((t, id)) = stand
            && hits.first().is_none_or(|h| t <= h.0)
            && !s.dealt_damage
        {
            p.position = Position {
                x: start[0] + step[0] * t,
                y: start[1] + step[1] * t,
                z: start[2] + step[2] * t,
            };
            let guarded = self
                .hangings
                .get(&id)
                .is_some_and(|h| self.entity_under_spawn_protection(p.owner, h.pos));
            if !guarded && self.hurt_hanging(id, super::hanging::HangingHit::Projectile) {
                return false;
            }
        }
        if s.dealt_damage {
            hits.clear();
        } else if p.kind == ProjectileKind::Trident {
            hits.truncate(1);
        }
        let at = |t: f64| Position {
            x: start[0] + step[0] * t,
            y: start[1] + step[1] * t,
            z: start[2] + step[2] * t,
        };
        for (t, target) in hits {
            p.position = at(t);
            let (Target::Player(hit_id) | Target::Mob(hit_id)) = target;
            let entity = self.entity_ref_by_id(hit_id);
            if !self.projectile_hit_allowed(p, entity, None) {
                // A plugin cancelled the hit: the shot flies through this entity.
                s.pierced.push(hit_id);
                continue;
            }
            match self.shot_hits_entity(p, s, target) {
                HitOutcome::Removed => return false,
                HitOutcome::Stopped => return true,
                HitOutcome::Pierced => {}
            }
        }
        match block {
            Some((t, pos, _)) => {
                p.position = at(t);
                let face = super::projectiles::hit_face(pos, [p.position.x, p.position.y, p.position.z], step);
                if self.projectile_hit_allowed(p, None, Some((pos, face))) {
                    self.shot_hits_block(p, s, pos);
                } else {
                    p.position = at(1.0);
                }
            }
            None => p.position = at(1.0),
        }
        true
    }

    fn shot_hits_block(&mut self, p: &mut Projectile, s: &mut ShotData, pos: BlockPos) {
        s.in_block = self.block_at(pos);
        let hit = [p.position.x, p.position.y, p.position.z];
        let back = f64::from(0.05_f32);
        let motion = p.velocity;
        p.position = Position {
            x: p.position.x - motion.x.signum() * back * f64::from(u8::from(motion.x != 0.0)),
            y: p.position.y - motion.y.signum() * back * f64::from(u8::from(motion.y != 0.0)),
            z: p.position.z - motion.z.signum() * back * f64::from(u8::from(motion.z != 0.0)),
        };
        p.velocity = Velocity::default();
        s.in_ground = true;
        s.shake = SHAKE_TICKS;
        s.crit = false;
        s.pierce = 0;
        s.pierced.clear();
        let sound = if p.kind == ProjectileKind::Trident {
            "minecraft:item.trident.hit_ground"
        } else {
            "minecraft:entity.arrow.hit"
        };
        let pitch = 1.2 / (self.rng.next_f32() * 0.2 + 0.9);
        self.emit_sound(sound, p.position, 1.0, pitch);
        let speed = (motion.x.powi(2) + motion.y.powi(2) + motion.z.powi(2)).sqrt();
        self.projectile_hit_block(p.kind, p.owner, speed, pos);
        if s.fire_ticks > 0 {
            // `Projectile.onHitBlock` -> `AbstractCandleBlock.onProjectileHit`.
            self.burning_projectile_hit(p.owner, pos);
        }
        if p.kind == ProjectileKind::Trident
            && s.weapon.as_ref().is_some_and(|w| enchant_level(w, "minecraft:channeling") > 0)
        {
            self.channeling_hit_block(
                Position { x: hit[0], y: hit[1], z: hit[2] },
                s.owner_uuid,
            );
        }
        self.target_block_hit(p.kind, p.owner, pos, hit);
    }

    /// Reverses the projectile (`ProjectileDeflection.REVERSE`).
    fn bounce(&mut self, p: &mut Projectile, scale: [f64; 3]) {
        p.velocity = Velocity {
            x: p.velocity.x * -scale[0] * 0.5,
            y: p.velocity.y * -scale[1] * 0.5,
            z: p.velocity.z * -scale[2] * 0.5,
        };
        p.rotation.yaw += 170.0 + self.rng.next_f32() * 20.0;
    }

    fn shot_hits_entity(
        &mut self,
        p: &mut Projectile,
        s: &mut ShotData,
        target: Target,
    ) -> HitOutcome {
        let speed = (p.velocity.x.powi(2) + p.velocity.y.powi(2) + p.velocity.z.powi(2)).sqrt();
        let trident = p.kind == ProjectileKind::Trident;
        let weapon_level = |name: &str| s.weapon.as_ref().map_or(0, |w| enchant_level(w, name));
        let mut damage = if trident {
            TRIDENT_DAMAGE as i32
        } else {
            let power = weapon_level("minecraft:power");
            let base = if power > 0 {
                s.base_damage + 1.0 + 0.5 * f64::from(power - 1)
            } else {
                s.base_damage
            };
            let id = match &target {
                Target::Player(id) | Target::Mob(id) => *id,
            };
            if s.pierce > 0 {
                if s.pierced.len() > usize::from(s.pierce) {
                    return HitOutcome::Removed;
                }
                s.pierced.push(id);
            }
            let rng = &mut self.rng;
            arrow_damage(speed, base, s.crit, |bound| rng.below(bound))
        };
        if trident {
            s.dealt_damage = true;
            damage = TRIDENT_DAMAGE as i32;
        }
        let shooter = s.owner_uuid;
        let punch = f64::from(weapon_level("minecraft:punch"));
        let hurt = match target {
            Target::Player(id) => {
                let Some(ti) = self.players.iter().position(|o| o.entity_id == id) else {
                    return HitOutcome::Stopped;
                };
                let hurt = self.damage_player_from(
                    ti,
                    DamageCause::Projectile { shooter },
                    damage as f32,
                    Some(p.position),
                    s.pierce > 0,
                );
                if hurt && let Some(ti) = self.players.iter().position(|o| o.entity_id == id) {
                    let (_, _, resistance) = super::health::armor_totals(&self.players[ti]);
                    let mut extra = (0.0, 0.0);
                    if punch > 0.0 {
                        let horizontal = (p.velocity.x.powi(2) + p.velocity.z.powi(2)).sqrt();
                        if horizontal > 0.0 {
                            let scale =
                                punch * 0.6 * f64::from(1.0 - resistance).max(0.0) / horizontal;
                            extra = (p.velocity.x * scale, p.velocity.z * scale);
                        }
                    }
                    self.knock_player(ti, p.position, 0.4 * f64::from(1.0 - resistance), extra);
                }
                hurt
            }
            Target::Mob(id) => {
                let hurt = if self.mobs.get(&id).is_some_and(|m| m.dragon.is_some()) {
                    let at = [p.position.x, p.position.y, p.position.z];
                    let part = self.dragon_part_nearest(id, at);
                    let by_player = shooter.is_some_and(|u| self.player_index(u).is_some());
                    let source = if by_player {
                        super::mobs::dragon::HitSource::Arrow
                    } else {
                        super::mobs::dragon::HitSource::Other
                    };
                    self.hurt_dragon(id, part, damage as f32, source)
                } else {
                    self.adv_attacker = shooter.map(|player| super::triggers::AdvAttack {
                        player,
                        arrow: !trident,
                        weapon: s.weapon.clone(),
                        kills: s.killed.clone(),
                    });
                    // `Shulker.hurtServer`: a closed shell turns arrows away.
                    let deflects = self.mobs.get(&id).is_some_and(|m| {
                        m.shulker_closed() || m.name == "minecraft:breeze"
                    }) || self.wither_shrugs_off(id, true, shooter);
                    if deflects
                        && self.mobs.get(&id).is_some_and(|m| m.name == "minecraft:breeze")
                    {
                        self.world_sound("minecraft:entity.breeze.deflect", p.position, 1.0, 1.0);
                    }
                    let hurt = !deflects && self.hurt_mob_from(p.owner, id, p.position, damage as f32);
                    if let Some(attack) = self.adv_attacker.take() {
                        s.killed = attack.kills;
                    }
                    hurt
                };
                if hurt
                    && punch > 0.0
                    && let Some(mob) = self.mobs.get_mut(&id)
                {
                    let horizontal = (p.velocity.x.powi(2) + p.velocity.z.powi(2)).sqrt();
                    if horizontal > 0.0 {
                        let scale = punch * 0.6 / horizontal;
                        mob.velocity.x += p.velocity.x * scale;
                        mob.velocity.y += 0.1;
                        mob.velocity.z += p.velocity.z * scale;
                    }
                }
                hurt
            }
        };
        if hurt && !trident && s.pierce == 0 {
            // `AbstractArrow.onHitEntity`: the arrow stays in the body.
            let (Target::Player(id) | Target::Mob(id)) = target;
            let count = self.arrow_count(id) + 1;
            self.set_arrow_count(id, count, false);
        }
        if hurt && !trident {
            let stack = p.stack.clone();
            match target {
                Target::Player(id) => self.arrow_effects(id, true, &stack),
                Target::Mob(id) => self.arrow_effects(id, false, &stack),
            }
        }
        if hurt && s.fire_ticks > 0 {
            // A flaming arrow sets what it hurts on fire for five seconds.
            let (Target::Player(id) | Target::Mob(id)) = target;
            self.set_on_fire(id, 100);
        }
        if trident && hurt && weapon_level("minecraft:channeling") > 0 {
            self.channeling_strike(target, s.owner_uuid);
        }
        if trident {
            self.emit_sound("minecraft:item.trident.hit", p.position, 1.0, 1.0);
            self.bounce(p, [0.02, 0.2, 0.02]);
            return HitOutcome::Stopped;
        }
        if hurt {
            let pitch = 1.2 / (self.rng.next_f32() * 0.2 + 0.9);
            self.emit_sound("minecraft:entity.arrow.hit", p.position, 1.0, pitch);
            if s.pierce == 0 {
                return HitOutcome::Removed;
            }
            return HitOutcome::Pierced;
        }
        self.bounce(p, [0.2, 0.2, 0.2]);
        if p.velocity.x.powi(2) + p.velocity.y.powi(2) + p.velocity.z.powi(2) < 1.0e-7 {
            if s.pickup == Pickup::Allowed {
                let at = p.position;
                self.spawn_item_raw(at, p.stack.clone(), Velocity::default(), 10);
            }
            return HitOutcome::Removed;
        }
        HitOutcome::Stopped
    }

    /// Channeling (`POST_ATTACK`): a trident that hurt something under open sky in a thunderstorm
    /// calls down lightning on it, with `item.trident.thunder` at volume 5.
    fn channeling_strike(&mut self, target: Target, cause: Option<Uuid>) {
        let at = match target {
            Target::Player(id) => self
                .players
                .iter()
                .find(|o| o.entity_id == id)
                .map(|o| o.position),
            Target::Mob(id) => self.mobs.get(&id).map(|m| m.position),
        };
        let Some(at) = at else {
            return;
        };
        let (x, y, z) = (
            at.x.floor() as i32,
            at.y.floor() as i32,
            at.z.floor() as i32,
        );
        let sees_sky = self.column_top(x, z).is_some_and(|top| y >= top);
        if !self.thundering_here() || !sees_sky {
            return;
        }
        self.spawn_lightning_by(at, cause);
        self.emit_sound("minecraft:item.trident.thunder", at, 5.0, 1.0);
    }

    /// Channeling (`HIT_BLOCK`): a trident that strikes a lightning rod under open sky in a
    /// thunderstorm calls down lightning at the point it hit.
    fn channeling_hit_block(&mut self, hit: Position, cause: Option<Uuid>) {
        let at = BlockPos::new(hit.x.floor() as i32, hit.y.floor() as i32, hit.z.floor() as i32);
        let rod = self.block_at(at).is_some_and(super::lightning_rod::is_rod);
        let sees_sky = self.column_top(at.x, at.z).is_some_and(|top| at.y >= top);
        if !self.thundering_here() || !rod || !sees_sky {
            return;
        }
        self.spawn_lightning_by(hit, cause);
        self.emit_sound("minecraft:item.trident.thunder", hit, 5.0, 1.0);
    }

    /// Hands a stuck arrow to a player touching it. True: it was taken.
    fn shot_picked_up(&mut self, p: &Projectile, s: &ShotData) -> bool {
        let body = Bx::around(p.position, SIZE, SIZE);
        let owner_uuid = s.owner_uuid;
        for i in 0..self.players.len() {
            let candidate = &self.players[i];
            if !candidate.here
                || !candidate.loaded
                || candidate.closing
                || candidate.dead
                || candidate.game_mode == GameMode::Spectator
                || !body.intersects(&player_box(candidate).inflate(1.0, 0.5, 1.0))
            {
                continue;
            }
            let is_owner = p.owner != 0 && candidate.entity_id == p.owner
                || owner_uuid == Some(candidate.profile.uuid);
            if p.kind == ProjectileKind::Trident && !(is_owner || p.owner == 0) {
                continue;
            }
            let creative = candidate.game_mode == GameMode::Creative;
            // `PlayerPickupArrowEvent`: asked once the player would take the arrow; a cancelled one stays.
            let would_take = match s.pickup {
                Pickup::Disallowed => false,
                Pickup::Allowed => super::inventory::room_for(candidate, &p.stack) > 0,
                Pickup::CreativeOnly => creative,
            } || (p.kind == ProjectileKind::Trident
                && s.no_physics
                && is_owner
                && super::inventory::room_for(candidate, &p.stack) > 0);
            if would_take && !self.arrow_pickup_allowed(i, p) {
                continue;
            }
            let candidate = &self.players[i];
            let taken = match s.pickup {
                Pickup::Disallowed => false,
                Pickup::Allowed => {
                    let room = super::inventory::room_for(candidate, &p.stack) > 0;
                    room && add_to_main(&mut self.players[i], p.stack.clone()) == 0
                }
                Pickup::CreativeOnly => creative,
            } || (p.kind == ProjectileKind::Trident
                && s.no_physics
                && is_owner
                && super::inventory::room_for(&self.players[i], &p.stack) > 0
                && add_to_main(&mut self.players[i], p.stack.clone()) == 0);
            if taken {
                return true;
            }
        }
        false
    }

    /// Sends a knockback velocity (`LivingEntity.knockback`) away from `from`.
    pub(super) fn knock_player(&mut self, i: usize, from: Position, power: f64, extra: (f64, f64)) {
        if power <= 0.0 && extra == (0.0, 0.0) {
            return;
        }
        let target = &self.players[i];
        let mut xd = from.x - target.position.x;
        let mut zd = from.z - target.position.z;
        while xd * xd + zd * zd < 1.0e-5 {
            xd = (f64::from(self.rng.next_f32()) - f64::from(self.rng.next_f32())) * 0.01;
            zd = (f64::from(self.rng.next_f32()) - f64::from(self.rng.next_f32())) * 0.01;
        }
        let len = (xd * xd + zd * zd).sqrt();
        let vy = if target.on_ground {
            power
                .min(0.4)
                .max(if extra == (0.0, 0.0) { 0.0 } else { 0.1 })
        } else if extra == (0.0, 0.0) {
            0.0
        } else {
            0.1
        };
        let raw = Velocity { x: -xd / len * power, y: 0.0, z: -zd / len * power };
        let result = Velocity { x: raw.x + extra.0, y: vy, z: raw.z + extra.1 };
        if let Some(v) = self.knockback_event(super::mob_events::Knocked::Player(i), None, power, raw, result) {
            self.players[i].send(ViewUpdate::Velocity(v));
        }
    }
}

// ---- NBT (Java entity format) ----

fn item_name(item: u32) -> Option<&'static str> {
    items::name(item)
}

/// An item stack as vanilla writes it inside entity data: `{id, count, components}` with the
/// damage and enchantments written as components. Names, lore and containers are not kept.
pub(super) fn stack_to_nbt(stack: &ItemStack) -> Option<Compound> {
    let mut components = stack
        .meta
        .as_ref()
        .and_then(|m| m.disk_components.as_ref())
        .map(ItemDiskComponents::to_nbt)
        .unwrap_or_default();
    for key in [
        "minecraft:damage",
        "minecraft:enchantments",
        "minecraft:stored_enchantments",
        "minecraft:unbreakable",
    ] {
        components.0.remove(key);
    }
    if stack.damage > 0 {
        components.insert("minecraft:damage", i32::from(stack.damage));
    }
    if let Some(meta) = &stack.meta {
        if !meta.enchantments.is_empty() {
            let mut levels = Compound::new();
            for e in &meta.enchantments {
                if let Some(name) = enchantments::name(u32::from(e.id)) {
                    levels.insert(name, i32::from(e.level));
                }
            }
            components.insert("minecraft:enchantments", Tag::Compound(levels));
        }
        if !meta.stored_enchantments.is_empty() {
            let mut levels = Compound::new();
            for e in &meta.stored_enchantments {
                if let Some(name) = enchantments::name(u32::from(e.id)) {
                    levels.insert(name, i32::from(e.level));
                }
            }
            components.insert("minecraft:stored_enchantments", Tag::Compound(levels));
        }
        if meta.unbreakable {
            components.insert("minecraft:unbreakable", Tag::Compound(Compound::new()));
        }
    }
    let mut out = Compound::new()
        .with("id", Tag::string(item_name(stack.item)?))
        .with("count", i32::from(stack.count));
    if !components.is_empty() {
        out.insert("components", Tag::Compound(components));
    }
    Some(out)
}

pub(crate) fn stack_from_nbt(tag: &Compound) -> Option<ItemStack> {
    let item = items::id(tag.get_str("id")?)?;
    let count = u8::try_from(tag.get_i32("count").unwrap_or(1).clamp(1, 99)).ok()?;
    let mut stack = ItemStack::new(item, count);
    let mut meta = ItemMeta::default();
    if let Some(Tag::Compound(components)) = tag.get("components") {
        let mut rest = components.clone();
        if let Some(Tag::Int(d)) = rest.0.remove("minecraft:damage") {
            let max = items::max_damage(item);
            if max > 0 {
                stack.damage = d.clamp(0, i32::from(max) - 1) as u16;
            }
        }
        if let Some(Tag::Compound(levels)) = rest.0.remove("minecraft:enchantments") {
            for (name, level) in levels.0 {
                if let (Some(id), Tag::Int(level)) = (enchantments::id(&name), level)
                    && let Ok(level) = u8::try_from(level)
                    && level > 0
                {
                    meta.enchantments.push(Enchantment {
                        id: id as u16,
                        level,
                    });
                }
            }
        }
        if let Some(Tag::Compound(levels)) = rest.0.remove("minecraft:stored_enchantments") {
            for (name, level) in levels.0 {
                if let (Some(id), Tag::Int(level)) = (enchantments::id(&name), level)
                    && let Ok(level) = u8::try_from(level)
                    && level > 0
                {
                    meta.stored_enchantments.push(Enchantment {
                        id: id as u16,
                        level,
                    });
                }
            }
        }
        if rest.0.remove("minecraft:unbreakable").is_some() {
            meta.unbreakable = true;
        }
        if !rest.is_empty() {
            meta.disk_components = ItemDiskComponents::from_nbt(rest).ok();
        }
    }
    if meta != ItemMeta::default() {
        stack.meta = Some(std::sync::Arc::new(meta));
    }
    Some(stack)
}

fn doubles(a: [f64; 3]) -> Tag {
    Tag::List(a.iter().map(|&v| Tag::Double(v)).collect())
}

fn read_doubles(tag: Option<&Tag>) -> Option<[f64; 3]> {
    let Some(Tag::List(list)) = tag else {
        return None;
    };
    let mut out = [0.0; 3];
    if list.len() != 3 {
        return None;
    }
    for (slot, v) in out.iter_mut().zip(list) {
        let Tag::Double(v) = v else { return None };
        if !v.is_finite() {
            return None;
        }
        *slot = *v;
    }
    Some(out)
}

fn uuid_tag(u: Uuid) -> Tag {
    let (a, b) = u.as_u64_pair();
    Tag::IntArray(vec![(a >> 32) as i32, a as i32, (b >> 32) as i32, b as i32])
}

fn read_uuid(tag: Option<&Tag>) -> Option<Uuid> {
    let Some(Tag::IntArray(v)) = tag else {
        return None;
    };
    let [a, b, c, d] = v[..] else { return None };
    Some(Uuid::from_u64_pair(
        (u64::from(a as u32) << 32) | u64::from(b as u32),
        (u64::from(c as u32) << 32) | u64::from(d as u32),
    ))
}

/// A projectile read back from NBT; the caller gives it an entity id.
pub(super) struct StoredShot {
    pub uuid: Uuid,
    pub kind: ProjectileKind,
    pub stack: ItemStack,
    pub position: Position,
    pub velocity: Velocity,
    pub rotation: Rotation,
    pub left_owner: bool,
    pub shot: ShotData,
}

impl Projectile {
    /// The entity as vanilla's entity storage holds it (Java field names), for arrows,
    /// spectral arrows and tridents.
    pub(super) fn to_nbt(&self) -> Option<Compound> {
        let s = self.shot.as_ref()?;
        let mut out = Compound::new()
            .with("id", Tag::string(self.kind.entity_name()))
            .with(
                "Pos",
                doubles([self.position.x, self.position.y, self.position.z]),
            )
            .with(
                "Motion",
                doubles([self.velocity.x, self.velocity.y, self.velocity.z]),
            )
            .with(
                "Rotation",
                Tag::List(vec![
                    Tag::Float(self.rotation.yaw),
                    Tag::Float(self.rotation.pitch),
                ]),
            )
            .with("UUID", uuid_tag(self.uuid))
            .with(
                "Fire",
                Tag::Short(s.fire_ticks.clamp(-1, i32::from(i16::MAX)) as i16),
            )
            .with("HasBeenShot", true)
            .with("life", Tag::Short(s.life as i16))
            .with("shake", Tag::Byte(s.shake as i8))
            .with("inGround", s.in_ground)
            .with("pickup", Tag::Byte(s.pickup.ordinal()))
            .with("damage", Tag::Double(s.base_damage))
            .with("crit", s.crit)
            .with("PierceLevel", Tag::Byte(s.pierce as i8))
            .with("item", Tag::Compound(stack_to_nbt(&self.stack)?));
        if self.left_owner {
            out.insert("LeftOwner", true);
        }
        if let Some(owner) = s.owner_uuid {
            out.insert("Owner", uuid_tag(owner));
        }
        if let Some(weapon) = s.weapon.as_ref().and_then(stack_to_nbt) {
            out.insert("weapon", Tag::Compound(weapon));
        }
        if self.kind == ProjectileKind::Trident {
            out.insert("DealtDamage", s.dealt_damage);
        }
        Some(out)
    }

    /// Reads [`Self::to_nbt`] back. `None` for a malformed or foreign entity.
    pub(super) fn from_nbt(tag: &Compound) -> Option<StoredShot> {
        let kind = match tag.get_str("id")? {
            "minecraft:arrow" => ProjectileKind::Arrow,
            "minecraft:spectral_arrow" => ProjectileKind::SpectralArrow,
            "minecraft:trident" => ProjectileKind::Trident,
            _ => return None,
        };
        let [px, py, pz] = read_doubles(tag.get("Pos"))?;
        let [vx, vy, vz] = read_doubles(tag.get("Motion")).unwrap_or([0.0; 3]);
        let rotation = match tag.get("Rotation") {
            Some(Tag::List(r)) => match r[..] {
                [Tag::Float(yaw), Tag::Float(pitch)] if yaw.is_finite() && pitch.is_finite() => {
                    Rotation { yaw, pitch }
                }
                _ => return None,
            },
            _ => rotation_of(Velocity {
                x: vx,
                y: vy,
                z: vz,
            }),
        };
        let stack = match tag.get("item") {
            Some(Tag::Compound(item)) => stack_from_nbt(item)?,
            _ => {
                let id = if kind == ProjectileKind::Trident {
                    "minecraft:trident"
                } else if kind == ProjectileKind::SpectralArrow {
                    "minecraft:spectral_arrow"
                } else {
                    "minecraft:arrow"
                };
                ItemStack::new(items::id(id)?, 1)
            }
        };
        let flag = |key: &str| matches!(tag.get(key), Some(Tag::Byte(b)) if *b != 0);
        let mut shot = ShotData::new(match tag.get("pickup") {
            Some(Tag::Byte(n)) => Pickup::from_ordinal(*n),
            _ => Pickup::Disallowed,
        });
        if let Some(Tag::Short(life)) = tag.get("life") {
            shot.life = (*life).max(0) as u16;
        }
        if let Some(Tag::Byte(shake)) = tag.get("shake") {
            shot.shake = *shake as u8;
        }
        shot.in_ground = flag("inGround");
        if let Some(Tag::Double(d)) = tag.get("damage")
            && d.is_finite()
        {
            shot.base_damage = *d;
        }
        shot.crit = flag("crit");
        if let Some(Tag::Byte(level)) = tag.get("PierceLevel") {
            shot.pierce = (*level).max(0) as u8;
        }
        if let Some(Tag::Short(fire)) = tag.get("Fire") {
            shot.fire_ticks = i32::from(*fire).max(0);
        }
        shot.owner_uuid = read_uuid(tag.get("Owner"));
        if let Some(Tag::Compound(weapon)) = tag.get("weapon") {
            shot.weapon = stack_from_nbt(weapon);
        }
        shot.dealt_damage = flag("DealtDamage");
        Some(StoredShot {
            uuid: read_uuid(tag.get("UUID"))?,
            kind,
            stack,
            position: Position {
                x: px,
                y: py,
                z: pz,
            },
            velocity: Velocity {
                x: vx,
                y: vy,
                z: vz,
            },
            rotation,
            left_owner: flag("LeftOwner"),
            shot,
        })
    }
}

impl Game {
    /// Brings an arrow or trident back from its entity-storage record.
    pub(super) fn restore_shot_record(&mut self, record: composter_world::EntityRecord) -> Option<i32> {
        let mut tag = record.common.extra.clone();
        tag.insert("id", Tag::string(record.id.as_str()));
        tag.insert("Pos", doubles(record.position));
        tag.insert("Motion", doubles(record.motion));
        tag.insert(
            "Rotation",
            Tag::List(vec![
                Tag::Float(record.rotation[0]),
                Tag::Float(record.rotation[1]),
            ]),
        );
        tag.insert("UUID", uuid_tag(record.uuid));
        if let composter_world::EntityData::Projectile {
            owner, left_owner, ..
        } = &record.data
        {
            if let Some(owner) = owner {
                tag.insert("Owner", uuid_tag(*owner));
            }
            if *left_owner {
                tag.insert("LeftOwner", true);
            }
        }
        let mut stored = Projectile::from_nbt(&tag)?;
        stored.stack = super::inventory::sanitize_stack(&stored.stack)?;
        for v in [&mut stored.position.x, &mut stored.position.z] {
            *v = v.clamp(-super::MAX_HORIZONTAL, super::MAX_HORIZONTAL);
        }
        stored.position.y = stored.position.y.clamp(-2.0e7, 2.0e7);
        Some(self.restore_shot(stored))
    }

    /// Puts a stored arrow back into the world. Returns its new entity id.
    pub(super) fn restore_shot(&mut self, stored: StoredShot) -> i32 {
        let owner = stored
            .shot
            .owner_uuid
            .and_then(|u| self.players.iter().find(|p| p.profile.uuid == u))
            .map_or(0, |p| p.entity_id);
        let projectile = Projectile {
            uuid: stored.uuid,
            owner,
            kind: stored.kind,
            stack: stored.stack,
            position: stored.position,
            velocity: stored.velocity,
            synced: EntityState {
                position: stored.position,
                rotation: stored.rotation,
                on_ground: false,
            },
            rotation: stored.rotation,
            shot: Some(stored.shot),
            created: self.birth_tick(),
            common: Default::default(),
            firework: None,
            eye: None,
            fishing: None,
            left_owner: stored.left_owner,
        };
        let id = self.alloc_entity_id();
        self.projectiles.insert(id, projectile);
        id
    }
}

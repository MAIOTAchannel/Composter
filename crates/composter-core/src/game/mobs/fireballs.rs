//! Ghast and blaze fireballs (`LargeFireball`, `SmallFireball`, `AbstractHurtingProjectile`).
//!
//! A fireball starts at `0.1` blocks per tick along its aim and accelerates by `0.1` along its
//! motion each tick with 5 % drag (`(v + v̂ · 0.1) · 0.95`), so it settles near 1.9 blocks per
//! tick. A large fireball explodes with its power (1 for a ghast) when it hits a block or an
//! entity, after hurting the entity for 6; the fire and the block damage follow the mob
//! griefing flag. A small fireball hurts for 5, sets its victim on fire for 5 seconds and puts
//! a fire block into the free cell in front of a wall it hits.
//!
//! Hitting a large fireball in melee sends it back along the player's view with the player as
//! its owner (`AbstractHurtingProjectile.hurtServer`); a fireball that a player returned
//! kills a ghast outright (`Ghast.hurtServer`: 1000 damage).

use composter_data::items;
use composter_nbt::Tag;
use composter_world::{BlockPos, Face};

use super::species::view_vector;
use crate::extension::{DamageCause, EntityRef};
use crate::game::blocks::ContainerFate;
use crate::game::explosion::{Interaction, Source, Spec};
use crate::game::items::player_box;
use crate::game::mining::eye_height;
use crate::game::phys::{Bx, ray_box, swept};
use crate::game::projectiles::Projectile;
use crate::game::{EntityState, Game};
use crate::session::{ItemStack, Position, ProjectileKind, Rotation, Velocity};

/// The nearest swept contact, retaining the actual block and collision-shape
/// face even for non-full cubes. Used by fireballs, fireworks and shulker bullets.
pub(in crate::game) struct FlightHit {
    pub(in crate::game) fraction: f64,
    pub(in crate::game) who: Option<Result<usize, i32>>,
    pub(in crate::game) block: Option<(BlockPos, Face)>,
}

impl FlightHit {
    pub(in crate::game) fn at(&self, p: &Projectile) -> Position {
        Position {
            x: p.position.x + p.velocity.x * self.fraction,
            y: p.position.y + p.velocity.y * self.fraction,
            z: p.position.z + p.velocity.z * self.fraction,
        }
    }
}

const START_SPEED: f64 = 0.1;
const ACCELERATION: f64 = 0.1;
const DRAG: f64 = 0.95;
const LARGE_DAMAGE: f32 = 6.0;
const SMALL_DAMAGE: f32 = 5.0;
/// Reach of a melee hit on a fireball (`ENTITY_REACH_SURVIVAL`).
const DEFLECT_REACH: f64 = 3.0 + 3.0;

/// `ExplosionPower` of a stored large fireball.
fn explosion_power(p: &Projectile) -> f32 {
    match p.common.extra.get("ExplosionPower") {
        Some(Tag::Byte(v)) => f32::from(*v),
        Some(Tag::Int(v)) => *v as f32,
        _ => 1.0,
    }
}

impl Game {
    /// Launches a fireball of `owner` (a mob or player entity id) from `from` along
    /// `direction` (any length). Returns its entity id.
    pub(in crate::game) fn launch_fireball(
        &mut self,
        kind: ProjectileKind,
        owner: i32,
        from: Position,
        direction: [f64; 3],
        power: u8,
    ) -> i32 {
        debug_assert!(kind.is_fireball());
        let length = (direction[0].powi(2) + direction[1].powi(2) + direction[2].powi(2))
            .sqrt()
            .max(1.0e-6);
        let velocity = Velocity {
            x: direction[0] / length * START_SPEED,
            y: direction[1] / length * START_SPEED,
            z: direction[2] / length * START_SPEED,
        };
        let fire_charge = items::id("minecraft:fire_charge").unwrap_or(0);
        let mut common = composter_world::EntityCommon::default();
        if kind == ProjectileKind::Fireball {
            common
                .extra
                .insert("ExplosionPower", Tag::Byte(power.min(127) as i8));
        }
        if matches!(kind, ProjectileKind::WitherSkull | ProjectileKind::DangerousWitherSkull) {
            // `WitherSkull.addAdditionalSaveData`.
            common.extra.insert(
                "dangerous",
                Tag::Byte(i8::from(kind == ProjectileKind::DangerousWitherSkull)),
            );
        }
        let mut projectile = Projectile {
            uuid: self.rng.uuid(),
            owner,
            kind,
            stack: ItemStack::new(fire_charge, 1),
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
            common,
            firework: None,
            eye: None,
            fishing: None,
        };
        projectile.synced = projectile.state();
        let id = self.alloc_entity_id();
        self.launch_projectile_entity(id, projectile);
        id
    }

    /// The cloud a dragon fireball leaves: radius 3 growing to 7 over 600 ticks, instant
    /// damage II.
    pub(in crate::game) fn dragon_breath_cloud(&mut self, at: Position) -> i32 {
        let effects = vec![composter_world::EffectInstance::new(
            crate::game::effects::ids::INSTANT_DAMAGE,
            1,
            1,
        )];
        self.spawn_effect_cloud(at, 3.0, 600, (7.0 - 3.0) / 600.0, effects)
    }

    /// The uuid of whoever owns a projectile (a mob or an online player).
    pub(in crate::game) fn owner_uuid(&self, owner: i32) -> Option<uuid::Uuid> {
        self.mobs
            .get(&owner)
            .map(|m| m.uuid)
            .or_else(|| {
                self.players
                    .iter()
                    .find(|p| p.entity_id == owner)
                    .map(|p| p.profile.uuid)
            })
    }

    /// The first thing a projectile meets when it moves by `movement` from its position: the
    /// fraction of the move and `Some(Ok(player index) | Err(mob id))`, `None` for a block.
    pub(in crate::game) fn trace_flight(
        &self,
        p: &Projectile,
        movement: [f64; 3],
    ) -> Option<FlightHit> {
        let start = [p.position.x, p.position.y, p.position.z];
        let region = swept(
            &Bx {
                min: start,
                max: start,
            },
            movement,
        );
        let trip = swept(&Bx::around(p.position, 0.3125, 0.3125), movement).inflate(1.0, 1.0, 1.0);
        let mut block = None;
        self.visit_collision(&region, None, |pos, shape| {
            if let Some(t) = ray_box(start, movement, &shape)
                && block.is_none_or(|(best, _, _)| t < best)
            {
                block = Some((t, pos, shape));
            }
        });
        // (fraction, player index or mob id)
        let mut entity: Option<(f64, Result<usize, i32>)> = None;
        for (i, other) in self.players.iter().enumerate() {
            if other.loaded
                && !other.closing
                && !other.dead
                && other.solid_body()
                && (other.entity_id != p.owner || (p.kind == ProjectileKind::Firework && p.left_owner))
                && let Some(t) = crate::game::phys::clip_box(start, movement, &player_box(other).inflate(0.3, 0.3, 0.3))
                && entity.is_none_or(|(best, _)| t < best)
            {
                entity = Some((t, Ok(i)));
            }
        }
        for (&mob_id, mob) in &self.mobs {
            if mob_id != p.owner
                && mob.alive()
                && mob.bbox().intersects(&trip)
                && let Some(t) = crate::game::phys::clip_box(start, movement, &mob.bbox().inflate(0.3, 0.3, 0.3))
                && entity.is_none_or(|(best, _)| t < best)
            {
                entity = Some((t, Err(mob_id)));
            }
        }
        if let Some((fraction, who)) = entity
            && block.is_none_or(|(t, _, _)| fraction <= t)
        {
            return Some(FlightHit { fraction, who: Some(who), block: None });
        }
        let (fraction, pos, shape) = block?;
        let point = std::array::from_fn(|a| start[a] + movement[a] * fraction);
        let face = crate::game::windcharge::entered_face(&shape, point, movement);
        Some(FlightHit { fraction, who: None, block: Some((pos, face)) })
    }

    pub(in crate::game) fn flight_hit_allowed(&mut self, p: &Projectile, hit: &FlightHit) -> bool {
        let entity = hit.who.map(|who| match who {
            Ok(i) => EntityRef::Player(self.players[i].profile.uuid),
            Err(id) => EntityRef::Entity(id),
        });
        self.projectile_hit_allowed(p, entity, hit.block)
    }

    /// Projectile.onHitBlock runs before a fireball's explosion or cloud, and
    /// after the optional burst for FireworkRocketEntity. Do not infer the block
    /// by flooring the hit point on the east/up/south face.
    pub(in crate::game) fn flight_block_hit(&mut self, p: &Projectile, pos: BlockPos, face: Face, at: Position) {
        let speed = p.velocity.x.hypot(p.velocity.y).hypot(p.velocity.z);
        self.projectile_hit_block(p.kind, p.owner, speed, pos);
        self.target_block_hit(p.kind, p.owner, pos, [at.x, at.y, at.z]);
        if matches!(p.kind, ProjectileKind::Fireball | ProjectileKind::SmallFireball) {
            self.burning_projectile_hit(p.owner, pos);
        }
        if p.kind == ProjectileKind::SmallFireball
            && (!self.mobs.contains_key(&p.owner) || self.rule(composter_world::gamerules::Rule::MobGriefing))
        {
            let cell = face.offset(pos);
            if self.state_at(cell).is_some_and(|s| s.is_air())
                && !self.entity_under_spawn_protection(p.owner, cell)
                && let Some(fire) = composter_blocks::fire_state(self, cell)
            {
                self.apply_block_changes(&[(cell, fire)], ContainerFate::Drop);
            }
        }
        self.game_event(
            crate::game::sculk::GameEvent::ProjectileLand,
            [at.x, at.y, at.z],
            crate::game::sculk::Source::projectile(self.owner_uuid(p.owner)),
        );
    }

    /// One tick of a flying fireball. `None`: it hit something and is gone.
    pub(in crate::game) fn tick_fireball(&mut self, _id: i32, mut p: Projectile) -> Option<Projectile> {
        let movement = [p.velocity.x, p.velocity.y, p.velocity.z];
        let start = [p.position.x, p.position.y, p.position.z];
        if let Some(hit) = self.trace_flight(&p, movement)
            && self.flight_hit_allowed(&p, &hit)
        {
            let at = hit.at(&p);
            if let Some((pos, face)) = hit.block {
                self.flight_block_hit(&p, pos, face, at);
            }
            self.fireball_impact(&p, at, hit.who);
            return None;
        }
        p.position = Position {
            x: start[0] + movement[0],
            y: start[1] + movement[1],
            z: start[2] + movement[2],
        };
        let speed = (movement[0].powi(2) + movement[1].powi(2) + movement[2].powi(2)).sqrt();
        if speed > 1.0e-9 {
            // `AbstractHurtingProjectile.applyInertia`: 0.95, or 0.73 for a blue wither skull.
            let drag = match p.kind {
                ProjectileKind::DangerousWitherSkull => f64::from(0.73_f32),
                ProjectileKind::WitherSkull => f64::from(0.95_f32),
                _ => DRAG,
            };
            let scale = (1.0 + ACCELERATION / speed) * drag;
            p.velocity = Velocity {
                x: movement[0] * scale,
                y: movement[1] * scale,
                z: movement[2] * scale,
            };
        }
        Some(p)
    }

    fn fireball_impact(
        &mut self,
        p: &Projectile,
        at: Position,
        who: Option<Result<usize, i32>>,
    ) {
        if matches!(p.kind, ProjectileKind::WitherSkull | ProjectileKind::DangerousWitherSkull) {
            self.wither_skull_impact(p, at, who);
            return;
        }
        if p.kind == ProjectileKind::DragonFireball {
            // `DragonFireball.onHit`: no damage of its own, a lingering breath cloud instead.
            self.dragon_breath_cloud(at);
            return;
        }
        let shooter = self.owner_uuid(p.owner);
        let large = p.kind == ProjectileKind::Fireball;
        let damage = if large { LARGE_DAMAGE } else { SMALL_DAMAGE };
        match who {
            Some(Ok(i)) => {
                let entity_id = self.players[i].entity_id;
                let hurt = self.damage_player_from(
                    i,
                    DamageCause::Projectile { shooter },
                    damage,
                    Some(at),
                    false,
                );
                if hurt && !large {
                    self.set_on_fire(entity_id, 100);
                }
            }
            Some(Err(mob_id)) => {
                let returned_to_ghast = large
                    && self.players.iter().any(|o| o.entity_id == p.owner)
                    && self
                        .mobs
                        .get(&mob_id)
                        .is_some_and(|m| m.name == "minecraft:ghast");
                if returned_to_ghast {
                    // `Ghast.hurtServer`: a fireball a player sent back kills it.
                    self.hurt_mob(mob_id, at, 1000.0);
                } else if self.hurt_mob_from(p.owner, mob_id, at, damage) && !large {
                    self.set_on_fire(mob_id, 100);
                }
            }
            None => {}
        }
        if large {
            let power = explosion_power(p);
            let grief = self.rule(composter_world::gamerules::Rule::MobGriefing);
            self.explode(Spec {
                center: [at.x, at.y, at.z],
                radius: power,
                fire: grief,
                interaction: if grief {
                    self.destroy_interaction(composter_world::gamerules::Rule::MobExplosionDropDecay)
                } else {
                    Interaction::Keep
                },
                source: Source {
                    mob: self.mobs.contains_key(&p.owner).then_some(p.owner),
                    entity: true,
                },
            });
        }
    }

    /// A player's melee hit on an entity id that is a large fireball: it flies back along the
    /// player's view with the player as owner. False when `target` is not a fireball in reach.
    pub(in crate::game) fn deflect_fireball(&mut self, i: usize, target: i32) -> bool {
        let Some(p) = self.projectiles.get(&target) else {
            return false;
        };
        let pl = &self.players[i];
        // `WindCharge.deflect` refuses during its first 5 ticks (`noDeflectTicks`).
        let deflectable = p.kind == ProjectileKind::Fireball
            || p.kind == ProjectileKind::BreezeWindCharge
            || (p.kind == ProjectileKind::WindCharge
                && self.ticks - p.created >= crate::game::windcharge::NO_DEFLECT_TICKS);
        if !deflectable
            || !pl.loaded
            || pl.closing
            || pl.dead
            || pl.game_mode == crate::session::GameMode::Spectator
        {
            return false;
        }
        let eye = Position {
            x: pl.position.x,
            y: pl.position.y + eye_height(pl.sneaking),
            z: pl.position.z,
        };
        let d = (p.position.x - eye.x).powi(2)
            + (p.position.y - eye.y).powi(2)
            + (p.position.z - eye.z).powi(2);
        if d > DEFLECT_REACH * DEFLECT_REACH {
            return false;
        }
        let look = view_vector(pl.rotation);
        let entity_id = pl.entity_id;
        let p = self.projectiles.get_mut(&target).unwrap();
        p.velocity = Velocity {
            x: look[0],
            y: look[1],
            z: look[2],
        };
        p.owner = entity_id;
        true
    }
}

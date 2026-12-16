//! Tick-thread simulation of thrown snowballs, eggs and ender pearls.

use composter_data::{blocks, entities, items};
use composter_world::{BlockPos, Face, EntityData, EntityRecord, WORLD_HEIGHT, WORLD_MIN_Y};
use uuid::Uuid;

use super::items::player_box;
use super::mining::eye_height;
use super::phys::{Bx, ray_box, swept, visit_static};
use super::{EntityState, Game, MAX_BURST_MOVE_PACKETS, MAX_MOVE_DISTANCE_SQUARED};
use crate::extension::{DamageCause, EntityRef, Event};
use crate::session::{
    ChickenVariant, GameMode, Hand, ItemStack, Position, ProjectileKind, Rotation, Velocity,
    ViewUpdate,
};

mod breaks;

const MAX_AGE: u64 = 1200;

#[derive(Clone)]
pub(super) struct Projectile {
    pub uuid: Uuid,
    pub owner: i32,
    pub kind: ProjectileKind,
    pub stack: ItemStack,
    pub position: Position,
    pub velocity: Velocity,
    pub synced: EntityState,
    /// Facing of a shot arrow or trident (thrown items derive it from their velocity).
    pub rotation: Rotation,
    /// Arrow and trident state; `None` for thrown items.
    pub shot: Option<super::arrows::ShotData>,
    pub created: u64,
    pub(super) left_owner: bool,
    pub(super) common: composter_world::EntityCommon,
    /// Flight state of a firework rocket.
    pub(super) firework: Option<super::fireworks::Firework>,
    /// Flight state of an eye of ender.
    pub(super) eye: Option<super::ender_eye::EyeFlight>,
    /// State of a fishing bobber.
    pub(super) fishing: Option<super::fishing::FishingHook>,
}

impl Projectile {
    pub fn state(&self) -> EntityState {
        let v = self.velocity;
        if self.shot.is_some() {
            return EntityState {
                position: self.position,
                rotation: self.rotation,
                on_ground: false,
            };
        }
        EntityState {
            position: self.position,
            rotation: Rotation {
                yaw: v.x.atan2(v.z).to_degrees() as f32,
                pitch: v.y.atan2(v.x.hypot(v.z)).to_degrees() as f32,
            },
            on_ground: false,
        }
    }
}

/// The shooter's own motion a launched projectile inherits (`getKnownMovement`: the vertical
/// part only while airborne).
pub(super) fn inherited_motion(p: &super::Player) -> Velocity {
    let mut inherited = Velocity {
        x: p.position.x - p.move_origin.x,
        y: if p.on_ground {
            0.0
        } else {
            p.position.y - p.move_origin.y
        },
        z: p.position.z - p.move_origin.z,
    };
    let speed_squared =
        inherited.x * inherited.x + inherited.y * inherited.y + inherited.z * inherited.z;
    if speed_squared > MAX_MOVE_DISTANCE_SQUARED * f64::from(MAX_BURST_MOVE_PACKETS) {
        // Teleporting a player during the same tick does not launch the projectile with that displacement.
        inherited = Velocity::default();
    }
    inherited
}

impl Projectile {
    /// What the entity storage keeps of this projectile. `owner` is the thrower's UUID if
    /// the thrower is a player who is online.
    pub(super) fn to_record(&self, owner: Option<Uuid>) -> EntityRecord {
        let state = self.state();
        let mut common = self.common.clone();
        if let Some(fw) = &self.firework {
            common.extra = composter_nbt::Compound::new()
                .with("Life", fw.life as i32)
                .with("LifeTime", fw.lifetime as i32)
                .with("ShotAtAngle", i8::from(fw.at_angle));
        } else if let Some(eye) = &self.eye {
            common.extra = composter_nbt::Compound::new()
                .with("TargetX", eye.target[0])
                .with("TargetY", eye.target[1])
                .with("TargetZ", eye.target[2])
                .with("Life", eye.life as i32)
                .with("Survive", i8::from(eye.survive));
        } else if let Some(nbt) = self.to_nbt() {
            // Arrow and trident state travels in the passthrough compound under its Java names.
            common.extra = nbt;
        }
        // The typed state replaced the passthrough compound; the name stays.
        if let Some(name) = self.common.custom_name() {
            common.set_custom_name(Some(name));
        }
        if self.common.custom_name_visible() {
            common.set_custom_name_visible(true);
        }
        EntityRecord {
            id: self.kind.entity_name().to_string(),
            uuid: self.uuid,
            position: [self.position.x, self.position.y, self.position.z],
            motion: [self.velocity.x, self.velocity.y, self.velocity.z],
            rotation: [state.rotation.yaw, state.rotation.pitch],
            on_ground: false,
            common,
            data: EntityData::Projectile {
                stack: self.stack.clone(),
                owner,
                left_owner: self.left_owner,
                has_been_shot: true,
            },
        }
    }
}

impl Game {
    /// Brings a stored projectile back with a fresh entity id and its saved UUID. The owner
    /// is found again by UUID among the players online (otherwise nobody owns it).
    pub(super) fn restore_projectile(&mut self, record: EntityRecord) -> Option<i32> {
        if matches!(
            record.id.as_str(),
            "minecraft:arrow" | "minecraft:spectral_arrow" | "minecraft:trident"
        ) {
            return self.restore_shot_record(record);
        }
        let EntityData::Projectile {
            stack,
            owner,
            left_owner,
            ..
        } = record.data
        else {
            return None;
        };
        let kind = match record.id.as_str() {
            "minecraft:snowball" => ProjectileKind::Snowball,
            "minecraft:egg" => ProjectileKind::Egg,
            "minecraft:ender_pearl" => ProjectileKind::EnderPearl,
            "minecraft:experience_bottle" => ProjectileKind::ExperienceBottle,
            "minecraft:splash_potion" => ProjectileKind::SplashPotion,
            "minecraft:lingering_potion" => ProjectileKind::LingeringPotion,
            "minecraft:fireball" => ProjectileKind::Fireball,
            "minecraft:small_fireball" => ProjectileKind::SmallFireball,
            "minecraft:dragon_fireball" => ProjectileKind::DragonFireball,
            // `WitherSkull`: saved with `dangerous`.
            "minecraft:wither_skull" => {
                if matches!(record.common.extra.get("dangerous"), Some(composter_nbt::Tag::Byte(b)) if *b != 0) {
                    ProjectileKind::DangerousWitherSkull
                } else {
                    ProjectileKind::WitherSkull
                }
            }
            "minecraft:firework_rocket" => ProjectileKind::Firework,
            "minecraft:eye_of_ender" => ProjectileKind::EyeOfEnder,
            "minecraft:wind_charge" => ProjectileKind::WindCharge,
            "minecraft:breeze_wind_charge" => ProjectileKind::BreezeWindCharge,
            "minecraft:shulker_bullet" => ProjectileKind::ShulkerBullet,
            _ => return None,
        };
        let firework = (kind == ProjectileKind::Firework).then(|| {
            let int = |key: &str| match record.common.extra.get(key) {
                Some(composter_nbt::Tag::Int(v)) => (*v).max(0) as u32,
                _ => 0,
            };
            super::fireworks::Firework {
                life: int("Life"),
                lifetime: int("LifeTime"),
                at_angle: matches!(record.common.extra.get("ShotAtAngle"), Some(composter_nbt::Tag::Byte(b)) if *b != 0),
                collided: false,
            }
        });
        let eye = (kind == ProjectileKind::EyeOfEnder).then(|| {
            let double = |key: &str| match record.common.extra.get(key) {
                Some(composter_nbt::Tag::Double(v)) if v.is_finite() => *v,
                _ => 0.0,
            };
            super::ender_eye::EyeFlight {
                target: [double("TargetX"), double("TargetY"), double("TargetZ")],
                life: match record.common.extra.get("Life") {
                    Some(composter_nbt::Tag::Int(v)) => (*v).max(0) as u32,
                    _ => 0,
                },
                survive: matches!(record.common.extra.get("Survive"), Some(composter_nbt::Tag::Byte(b)) if *b != 0),
            }
        });
        let stack = super::inventory::sanitize_stack(&stack)?;
        let owner = owner
            .and_then(|uuid| self.players.iter().find(|p| p.profile.uuid == uuid))
            .map_or(0, |p| p.entity_id);
        let position = Position {
            x: record.position[0].clamp(-super::MAX_HORIZONTAL, super::MAX_HORIZONTAL),
            y: record.position[1].clamp(-2.0e7, 2.0e7),
            z: record.position[2].clamp(-super::MAX_HORIZONTAL, super::MAX_HORIZONTAL),
        };
        let velocity = Velocity {
            x: record.motion[0],
            y: record.motion[1],
            z: record.motion[2],
        };
        let projectile = Projectile {
            uuid: record.uuid,
            owner,
            kind,
            stack,
            position,
            velocity,
            synced: EntityState {
                position,
                rotation: Rotation {
                    yaw: record.rotation[0],
                    pitch: record.rotation[1],
                },
                on_ground: false,
            },
            rotation: Rotation {
                yaw: record.rotation[0],
                pitch: record.rotation[1],
            },
            shot: None,
            created: self.birth_tick(),
            left_owner,
            common: record.common,
            firework,
            eye,
            fishing: None,
        };
        let id = self.alloc_entity_id();
        self.projectiles.insert(id, projectile);
        Some(id)
    }

    pub(super) fn try_throw_projectile(
        &mut self,
        i: usize,
        hand: Hand,
        rotation: Option<Rotation>,
    ) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(mut stack) = self.players[i].inventory[slot].clone() else {
            return false;
        };
        let kind = match items::name(stack.item) {
            Some("minecraft:snowball") => ProjectileKind::Snowball,
            Some("minecraft:egg" | "minecraft:blue_egg" | "minecraft:brown_egg") => {
                ProjectileKind::Egg
            }
            Some("minecraft:ender_pearl") => ProjectileKind::EnderPearl,
            Some("minecraft:experience_bottle") => ProjectileKind::ExperienceBottle,
            Some("minecraft:splash_potion") => ProjectileKind::SplashPotion,
            Some("minecraft:lingering_potion") => ProjectileKind::LingeringPotion,
            Some("minecraft:wind_charge") => ProjectileKind::WindCharge,
            _ => return false,
        };
        let potion = matches!(
            kind,
            ProjectileKind::SplashPotion | ProjectileKind::LingeringPotion
        );
        if self.players[i].game_mode == GameMode::Spectator || !self.begin_block_action(i, &[]) {
            return true;
        }
        if self.on_cooldown(i, stack.item) {
            self.reject_blocks(i, &[]);
            return true;
        }
        self.start_use_cooldown(i, stack.item);
        let p = &mut self.players[i];
        let origin = p.position;
        let rotation = rotation
            .filter(|r| r.yaw.is_finite() && r.pitch.is_finite())
            .map_or(p.rotation, |r| Rotation {
                yaw: r.yaw % 360.0,
                pitch: r.pitch.clamp(-90.0, 90.0),
            });
        // `WindChargeItem.use` starts at the eyes; other throwables 0.1 below them.
        let position = Position {
            y: origin.y + eye_height(p.sneaking)
                - if kind == ProjectileKind::WindCharge {
                    0.0
                } else {
                    f64::from(0.1_f32)
                },
            ..origin
        };
        let (sin_yaw, cos_yaw) = f64::from(rotation.yaw).to_radians().sin_cos();
        let (sin_pitch, cos_pitch) = f64::from(rotation.pitch).to_radians().sin_cos();
        let inherited = inherited_motion(p);
        let mut spread = || (self.rng.next_f64() - self.rng.next_f64()) * 0.0172275;
        // A bottle o' enchanting is thrown at 0.7 and a potion at 0.5, both aimed 20 degrees
        // above the view (`shootFromRotation(.., -20.0F, power, 1.0F)`); other items at `1.5`.
        let bottle = kind == ProjectileKind::ExperienceBottle;
        let (power, lift) = if potion || bottle {
            (
                if bottle { 0.7 } else { 0.5 },
                (f64::from(rotation.pitch) - 20.0).to_radians().sin(),
            )
        } else {
            (1.5, sin_pitch)
        };
        let velocity = Velocity {
            x: power * (-sin_yaw * cos_pitch + spread()) + inherited.x,
            y: power * (-lift + spread()) + inherited.y,
            z: power * (cos_yaw * cos_pitch + spread()) + inherited.z,
        };
        stack.count = 1;
        let projectile = Projectile {
            uuid: self.rng.uuid(),
            owner: p.entity_id,
            kind,
            stack,
            position,
            velocity,
            synced: EntityState {
                position,
                rotation,
                on_ground: false,
            },
            rotation,
            shot: None,
            created: self.birth_tick(),
            left_owner: false,
            common: Default::default(),
            firework: None,
            eye: None,
            fishing: None,
        };
        let id = self.alloc_entity_id();
        if !self.launch_projectile_entity(id, projectile) {
            // A plugin cancelled the throw: the item stays in the hand.
            return true;
        }
        self.consume_hand_item(i, hand);
        let sound = match kind {
            ProjectileKind::Snowball => "minecraft:entity.snowball.throw",
            ProjectileKind::Egg => "minecraft:entity.egg.throw",
            ProjectileKind::EnderPearl => "minecraft:entity.ender_pearl.throw",
            ProjectileKind::ExperienceBottle => "minecraft:entity.experience_bottle.throw",
            ProjectileKind::SplashPotion => "minecraft:entity.splash_potion.throw",
            ProjectileKind::LingeringPotion => "minecraft:entity.lingering_potion.throw",
            ProjectileKind::WindCharge => "minecraft:entity.wind_charge.throw",
            ProjectileKind::BreezeWindCharge
            | ProjectileKind::LlamaSpit
            | ProjectileKind::ShulkerBullet
            | ProjectileKind::Arrow
            | ProjectileKind::SpectralArrow
            | ProjectileKind::Trident
            | ProjectileKind::Fireball
            | ProjectileKind::DragonFireball
            | ProjectileKind::SmallFireball
            | ProjectileKind::WitherSkull
            | ProjectileKind::DangerousWitherSkull
            | ProjectileKind::FishingBobber
            | ProjectileKind::Firework
            | ProjectileKind::EyeOfEnder => {
                unreachable!("shot projectiles are not thrown items")
            }
        };
        let pitch = 0.4 / (self.rng.next_f32() * 0.4 + 0.8);
        for p in &mut self.players {
            if p.sent_chunks.contains(&origin.chunk()) {
                p.send(ViewUpdate::Sound {
                    source: match kind {
                        ProjectileKind::Egg | ProjectileKind::SplashPotion => 7,
                        _ => 6,
                    },
                    seed: 0,
                    sound: sound.to_owned(),
                    position: origin,
                    volume: 0.5,
                    pitch,
                });
            }
        }
        true
    }

    /// The player or mob that has the entity id `id`.
    pub(super) fn entity_ref_by_id(&self, id: i32) -> Option<EntityRef> {
        if let Some(p) = self.players.iter().find(|p| p.entity_id == id && !p.closing) {
            return Some(EntityRef::Player(p.profile.uuid));
        }
        self.mobs.contains_key(&id).then_some(EntityRef::Entity(id))
    }

    /// Adds a freshly launched projectile and fires [`Event::ProjectileLaunch`]; false (and the
    /// projectile removed again) when a plugin cancelled the launch.
    /// The `created` tick of a projectile launched now. One thrown by a player's action (applied
    /// between world ticks in vanilla, `ServerGamePacketListenerImpl` tasks) moves in the coming
    /// world tick; one launched while the world ticks waits for the next.
    pub(super) fn birth_tick(&self) -> u64 {
        if self.simulating {
            self.ticks
        } else {
            self.ticks.saturating_sub(1)
        }
    }

    pub(super) fn launch_projectile_entity(&mut self, id: i32, projectile: Projectile) -> bool {
        let shooter = self.entity_ref_by_id(projectile.owner);
        self.projectiles.insert(id, projectile);
        let mut event = Event::ProjectileLaunch {
            entity_id: id,
            shooter,
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(
            event,
            Event::ProjectileLaunch {
                cancelled: true,
                ..
            }
        ) {
            self.projectiles.remove(&id);
            return false;
        }
        true
    }

    /// Fires [`Event::ProjectileHit`] for the projectile being ticked; false when cancelled.
    pub(super) fn projectile_hit_allowed(
        &mut self,
        projectile: &Projectile,
        hit_entity: Option<EntityRef>,
        hit_block: Option<(BlockPos, Face)>,
    ) -> bool {
        let id = self.ticking_projectile;
        let mut event = Event::ProjectileHit {
            entity_id: id,
            hit_entity,
            hit_block,
            cancelled: false,
        };
        // The projectile is out of the map while it ticks; plugins look it up by id.
        self.projectiles.insert(id, projectile.clone());
        self.fire(&mut event);
        self.projectiles.remove(&id);
        !matches!(
            event,
            Event::ProjectileHit {
                cancelled: true,
                ..
            }
        )
    }

    /// Launches a projectile that has no owner (a dispenser's); entity id 0 is never used.
    pub(super) fn launch_unowned_projectile(
        &mut self,
        kind: ProjectileKind,
        stack: ItemStack,
        position: Position,
        velocity: Velocity,
    ) {
        let mut projectile = Projectile {
            uuid: self.rng.uuid(),
            owner: 0,
            kind,
            stack,
            position,
            velocity,
            synced: EntityState {
                position,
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
        let id = self.alloc_entity_id();
        self.launch_projectile_entity(id, projectile);
    }

    pub(super) fn tick_projectiles(&mut self) {
        let projectiles = std::mem::take(&mut self.projectiles);
        for (id, mut p) in projectiles {
            self.ticking_projectile = id;
            if p.kind.is_wind_charge() {
                // A wind charge has no lifetime; it bursts 30 blocks above the world.
                if self.ticks == p.created {
                    self.projectiles.insert(id, p);
                } else if let Some(p) = self.tick_wind_charge(p) {
                    self.projectiles.insert(id, p);
                }
                continue;
            }
            if (p.shot.is_none() && p.fishing.is_none() && self.ticks - p.created >= MAX_AGE)
                || p.position.y < f64::from(WORLD_MIN_Y) - 64.0
                || p.position.y > f64::from(WORLD_MIN_Y + WORLD_HEIGHT) + 64.0
            {
                continue;
            }
            // `ThrownEnderpearl.tick`: a pearl whose owner is dead vanishes.
            if p.kind == ProjectileKind::EnderPearl
                && self.rule(composter_world::gamerules::Rule::EnderPearlsVanishOnDeath)
                && self
                    .players
                    .iter()
                    .any(|o| o.entity_id == p.owner && o.dead && !o.closing)
            {
                continue;
            }
            // Publish the launch state before the first simulation step.
            if self.ticks == p.created {
                self.projectiles.insert(id, p);
                continue;
            }
            if p.shot.is_some() {
                if let Some(p) = self.tick_shot(p) {
                    self.projectiles.insert(id, p);
                }
                continue;
            }
            if p.eye.is_some() {
                if let Some(p) = self.tick_eye(p) {
                    self.projectiles.insert(id, p);
                }
                continue;
            }
            if p.fishing.is_some() {
                if let Some(p) = self.tick_fishing(id, p) {
                    self.projectiles.insert(id, p);
                }
                continue;
            }
            if p.firework.is_some() {
                if let Some(p) = self.tick_firework(id, p) {
                    self.projectiles.insert(id, p);
                }
                continue;
            }
            if p.kind == ProjectileKind::ShulkerBullet {
                if let Some(p) = self.tick_shulker_bullet(id, p) {
                    self.projectiles.insert(id, p);
                }
                continue;
            }
            if p.kind.is_fireball() {
                if let Some(p) = self.tick_fireball(id, p) {
                    self.projectiles.insert(id, p);
                }
                continue;
            }
            let cell = BlockPos::new(
                p.position.x.floor() as i32,
                p.position.y.floor() as i32,
                p.position.z.floor() as i32,
            );
            let water = self
                .block_at(cell)
                .and_then(blocks::fluid)
                .is_some_and(|fluid| fluid.kind == blocks::FluidKind::Water);
            let drag = if water {
                f64::from(0.8_f32)
            } else {
                f64::from(0.99_f32)
            };
            let gravity = if p.kind == ProjectileKind::LlamaSpit {
                0.06
            } else if matches!(
                p.kind,
                ProjectileKind::SplashPotion | ProjectileKind::LingeringPotion
            ) {
                0.05
            } else if p.kind == ProjectileKind::ExperienceBottle {
                0.07
            } else {
                0.03
            };
            p.velocity = Velocity {
                x: p.velocity.x * drag,
                y: (p.velocity.y - gravity) * drag,
                z: p.velocity.z * drag,
            };
            let movement = [p.velocity.x, p.velocity.y, p.velocity.z];
            let start = [p.position.x, p.position.y, p.position.z];
            let region = swept(
                &Bx {
                    min: start,
                    max: start,
                },
                movement,
            );
            let trip = swept(&Bx::around(p.position, 0.25, 0.25), movement).inflate(1.0, 1.0, 1.0);
            p.left_owner |= !self.players.iter().any(|owner| {
                owner.here
                    && owner.entity_id == p.owner
                    && !owner.closing
                    && trip.intersects(&player_box(owner))
            });
            let mut hit = None;
            let mut record_hit = |shape: &Bx, loaded, block, entity: Option<EntityRef>| {
                // Entities are only hit through a face (`AABB.clip`); a block also from inside.
                if let Some(t) = ray_box(start, movement, shape).filter(|t| entity.is_none() || *t > 0.0)
                    && hit.is_none_or(|(best, _, _, _)| t < best)
                {
                    hit = Some((t, loaded, block, entity));
                }
            };
            visit_static(
                &region,
                |pos| self.block_at(pos),
                |pos, shape| {
                    record_hit(&shape, self.block_at(pos).is_some(), Some(pos), None);
                },
            );
            for other in &self.players {
                if other.loaded
                    && !other.closing
                    && other.solid_body()
                    && (other.entity_id != p.owner || p.left_owner)
                {
                    record_hit(
                        &player_box(other).inflate(0.3, 0.3, 0.3),
                        true,
                        None,
                        Some(EntityRef::Player(other.profile.uuid)),
                    );
                }
            }
            for (&mob_id, mob) in &self.mobs {
                if mob_id != p.owner
                    && mob.appearance().health > 0.0
                    && mob.bbox().intersects(&trip)
                {
                    record_hit(
                        &mob.bbox().inflate(0.3, 0.3, 0.3),
                        true,
                        None,
                        Some(EntityRef::Entity(mob_id)),
                    );
                }
            }
            // `ProjectileHitEvent`: a plugin may let the projectile fly on.
            let hit = hit.filter(|&(fraction, loaded, block, entity)| {
                !loaded || {
                    let at = [
                        start[0] + movement[0] * fraction,
                        start[1] + movement[1] * fraction,
                        start[2] + movement[2] * fraction,
                    ];
                    let face = block.map(|pos| (pos, hit_face(pos, at, movement)));
                    self.projectile_hit_allowed(&p, entity, face)
                }
            });
            if let Some((fraction, loaded, block, entity)) = hit {
                if loaded {
                    if let Some(pos) = block {
                        let speed =
                            (p.velocity.x.powi(2) + p.velocity.y.powi(2) + p.velocity.z.powi(2))
                                .sqrt();
                        self.projectile_hit_block(p.kind, p.owner, speed, pos);
                        let at = [
                            start[0] + movement[0] * fraction,
                            start[1] + movement[1] * fraction,
                            start[2] + movement[2] * fraction,
                        ];
                        self.target_block_hit(p.kind, p.owner, pos, at);
                    }
                    let hit_at = [
                        start[0] + movement[0] * fraction,
                        start[1] + movement[1] * fraction,
                        start[2] + movement[2] * fraction,
                    ];
                    let hit = super::entity_events::Hit {
                        entity,
                        block: block.map(|pos| (pos, hit_face(pos, hit_at, movement))),
                    };
                    if matches!(p.kind, ProjectileKind::SplashPotion | ProjectileKind::LingeringPotion)
                        && let Some((pos, face)) = hit.block
                        && crate::potion::contents_of(&p.stack).is_some_and(|c| c.is("water"))
                    {
                        // `AbstractThrownPotion.onHitBlock`: `DOUSES_FIRE` (water).
                        self.splash_douse_fire(p.owner, pos, face);
                    }
                    match p.kind {
                        ProjectileKind::EnderPearl => self.land_ender_pearl(&p),
                        ProjectileKind::LlamaSpit => self.llama_spit_hit(&p, entity),
                        ProjectileKind::Egg => self.egg_impact(&p, fraction),
                        ProjectileKind::ExperienceBottle => self.bottle_impact(&p, fraction, &hit),
                        ProjectileKind::SplashPotion | ProjectileKind::LingeringPotion => {
                            self.potion_impact(&p, fraction, &hit);
                        }
                        ProjectileKind::Snowball => self.snowball_hit(p.position, entity),
                        ProjectileKind::Arrow
                        | ProjectileKind::SpectralArrow
                        | ProjectileKind::Trident
                        | ProjectileKind::Fireball
                        | ProjectileKind::DragonFireball
                        | ProjectileKind::SmallFireball
                        | ProjectileKind::WitherSkull
                        | ProjectileKind::DangerousWitherSkull
                        | ProjectileKind::WindCharge
                        | ProjectileKind::BreezeWindCharge
                        | ProjectileKind::ShulkerBullet
                        | ProjectileKind::FishingBobber
                        | ProjectileKind::Firework
            | ProjectileKind::EyeOfEnder => {}
                    }
                    // A thrown item is discarded by its hit (`EntityRemoveEvent`, `HIT`).
                    if self.listening()
                        && matches!(
                            p.kind,
                            ProjectileKind::Snowball
                                | ProjectileKind::Egg
                                | ProjectileKind::EnderPearl
                                | ProjectileKind::ExperienceBottle
                                | ProjectileKind::SplashPotion
                                | ProjectileKind::LingeringPotion
                        )
                    {
                        self.projectiles.insert(id, p.clone());
                        self.announce_removal(id, "HIT", None);
                        self.projectiles.remove(&id);
                    }
                }
                continue;
            }
            p.position.x += p.velocity.x;
            p.position.y += p.velocity.y;
            p.position.z += p.velocity.z;
            self.projectiles.insert(id, p);
        }
    }

    /// A bottle o' enchanting breaks: `3 + nextInt(5) + nextInt(5)` points as orbs.
    fn bottle_impact(&mut self, bottle: &Projectile, fraction: f64, hit: &super::entity_events::Hit) {
        let position = Position {
            x: bottle.position.x + bottle.velocity.x * fraction,
            y: bottle.position.y + bottle.velocity.y * fraction,
            z: bottle.position.z + bottle.velocity.z * fraction,
        };
        let mut amount = 3 + self.rng.below(5) as i32 + self.rng.below(5) as i32;
        // `ExpBottleEvent`: a plugin may change the experience (the break effect is not changeable here).
        if self.listening() {
            let id = self.ticking_projectile;
            self.projectiles.insert(id, bottle.clone());
            let (mut strs, mut nums) = (Vec::new(), vec![f64::from(id)]);
            hit.append(self, &mut strs, &mut nums);
            nums.push(f64::from(amount));
            self.occur("exp_bottle", strs, &mut nums);
            self.projectiles.remove(&id);
            amount = nums.last().map_or(amount, |a| *a as i32);
        }
        self.award_experience(position, [0.0; 3], amount);
    }

    fn egg_impact(&mut self, egg: &Projectile, fraction: f64) {
        let mut hatching = self.rng.below(8) == 0;
        let mut count = if hatching && self.rng.below(32) == 0 { 4 } else { 1 };
        let mut kind = entities::id("minecraft:chicken").expect("registered chicken type");
        // `PlayerEggThrowEvent`: a plugin may stop or force the hatching, change how many hatch and what.
        if self.listening() && !self.player_uuid_text(egg.owner).is_empty() {
            let names: Vec<&'static str> = std::iter::once("minecraft:chicken")
                .chain((0..1024u32).filter(|k| entities::mob(*k).is_some()).filter_map(entities::name).filter(|n| *n != "minecraft:chicken"))
                .collect();
            let (h, c, index) = self.egg_throw(egg, hatching, count, &names);
            (hatching, count) = (h, c);
            if let Some(k) = names.get(index).and_then(|n| entities::id(n)) {
                kind = k;
            }
        }
        if !hatching || count == 0 {
            return;
        }
        let width = f64::from(entities::width(kind).unwrap()) * 0.5;
        let height = f64::from(entities::height(kind).unwrap()) * 0.5;
        let variant = match items::name(egg.stack.item) {
            Some("minecraft:blue_egg") => ChickenVariant::Cold,
            Some("minecraft:brown_egg") => ChickenVariant::Warm,
            _ => ChickenVariant::Temperate,
        };
        // Make room for the chick on the incoming side if the impact point touches a wall.
        for back in 0..=8 {
            let step = fraction * (1.0 - f64::from(back) / 8.0);
            let position = Position {
                x: egg.position.x + egg.velocity.x * step,
                y: egg.position.y + egg.velocity.y * step,
                z: egg.position.z + egg.velocity.z * step,
            };
            let body = Bx::around(position, width, height);
            let mut obstructed = false;
            visit_static(
                &body,
                |pos| self.block_at(pos),
                |_, shape| {
                    obstructed |= body.intersects(&shape);
                },
            );
            if !obstructed {
                for _ in 0..count {
                    if self
                        .hatch_chicken(kind, position, egg.state().rotation.yaw, variant)
                        .is_none()
                    {
                        break;
                    }
                }
                break;
            }
        }
    }

    fn land_ender_pearl(&mut self, p: &Projectile) {
        let Some(i) = self.players.iter().position(|owner| {
            owner.entity_id == p.owner
                && owner.loaded
                && !owner.closing
                && !owner.dead
                && owner.game_mode != GameMode::Spectator
        }) else {
            return;
        };
        // Vanilla teleports to the projectile's last position before impact.
        let (dim, rotation) = (self.players[i].dim, self.players[i].rotation);
        if self.teleport_evented(i, dim, p.position, rotation, crate::extension::TeleportCause::EnderPearl) {
            self.damage_player(i, DamageCause::EnderPearl, 5.0);
        }
    }
}

/// The face of the block `pos` that a projectile moving by `movement` hits at `at`: the
/// face plane nearest to the hit point among those facing against the motion.
pub(super) fn hit_face(pos: BlockPos, at: [f64; 3], movement: [f64; 3]) -> Face {
    let mut best = (f64::INFINITY, Face::Up);
    for (face, axis, plane, normal) in [
        (Face::West, 0, f64::from(pos.x), -1.0),
        (Face::East, 0, f64::from(pos.x) + 1.0, 1.0),
        (Face::Down, 1, f64::from(pos.y), -1.0),
        (Face::Up, 1, f64::from(pos.y) + 1.0, 1.0),
        (Face::North, 2, f64::from(pos.z), -1.0),
        (Face::South, 2, f64::from(pos.z) + 1.0, 1.0),
    ] {
        // An axis parallel to a face cannot be the entry direction. In
        // particular, a cancelled downward hit may start inside the same cell.
        if movement[axis] * normal >= 0.0 {
            continue;
        }
        let distance = (at[axis] - plane).abs();
        if distance < best.0 {
            best = (distance, face);
        }
    }
    best.1
}

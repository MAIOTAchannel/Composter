//! Wind charges (`WindCharge`, `BreezeWindCharge`, `AbstractWindCharge`, `WindChargeItem`).
//!
//! A thrown wind charge flies straight at 1.5 blocks per tick (no gravity, no drag, inertia 1.0)
//! until it touches a block or an entity. A hit entity takes 1 damage, then the charge bursts
//! (`Level.explode` with `TRIGGER_BLOCK`, radius 1.2): nothing is destroyed and nobody is hurt
//! by the burst, entities within `2.4` blocks are pushed away (a player's charge by 1.22 times
//! the usual strength, a creative flying player not at all), and the blocks in reach react: wooden
//! and copper doors, trapdoors, fence gates, buttons and levers toggle unless they are powered,
//! bells ring and lit candles go out. A block hit bursts 0.25 blocks in front of the face. Only
//! barrier and bedrock stop the burst's rays from reaching blocks behind other blocks. A charge
//! 30 blocks above the world's top bursts on its own. Hitting the block also gives
//! `onProjectileHit` its chance (decorated pots, chorus flowers) under `projectiles_can_break_blocks`.
//!
//! A player hitting a wind charge after its first 5 ticks (`noDeflectTicks`) sends it back along
//! the view with the player as owner (see [`Game::deflect_fireball`]). The item has a 10 tick
//! use cooldown (`useCooldown(0.5)`, see `cooldowns.rs`).

use composter_data::blocks;
use composter_world::{BlockPos, BlockState, Face, WORLD_HEIGHT, WORLD_MIN_Y};

use super::explosion::{Interaction, Resistance, Source, Spec};
use super::items::player_box;
use super::phys::{Bx, ray_box, swept, visit_static};
use super::projectiles::Projectile;
use super::{EntityState, Game};
use crate::extension::DamageCause;
use crate::session::{ItemStack, Position, ProjectileKind, Rotation, Velocity};
use composter_blocks::{Interaction as BlockInteraction, UseContext};

/// Radius of the burst (`WindCharge.RADIUS`).
const RADIUS: f32 = 1.2;
/// Damage of the direct hit (`entity.hurtServer(windCharge, 1.0F)`).
const DAMAGE: f32 = 1.0;
/// Ticks after launch during which a player's charge cannot be knocked back (`noDeflectTicks`).
pub(super) const NO_DEFLECT_TICKS: u64 = 5;
/// `AbstractWindCharge.makeBoundingBox`: 0.3125 wide and tall.
const SIZE: f64 = 0.3125;
/// Wind charges burst this far above the build limit.
const BURST_ABOVE_WORLD: f64 = 30.0;
/// `Explosion` resistance of the blocks that stop a wind burst (`blocks_wind_charge_explosions`).
const IMMUNE_RESISTANCE: f32 = 3_600_000.0;

fn property(state: BlockState, key: &str) -> Option<&'static str> {
    blocks::properties(state).find_map(|(k, v)| (k == key).then_some(v))
}

/// The face of `shape` a ray with the given `movement` entered at `hit`.
pub(super) fn entered_face(shape: &Bx, hit: [f64; 3], movement: [f64; 3]) -> Face {
    let mut best = (f64::MAX, Face::Up);
    for axis in 0..3 {
        if movement[axis] == 0.0 {
            continue;
        }
        let (plane, face) = match (axis, movement[axis] > 0.0) {
            (0, true) => (shape.min[0], Face::West),
            (0, false) => (shape.max[0], Face::East),
            (1, true) => (shape.min[1], Face::Down),
            (1, false) => (shape.max[1], Face::Up),
            (_, true) => (shape.min[2], Face::North),
            (_, false) => (shape.max[2], Face::South),
        };
        let distance = (hit[axis] - plane).abs();
        if distance < best.0 {
            best = (distance, face);
        }
    }
    best.1
}

fn face_step(face: Face) -> [f64; 3] {
    match face {
        Face::Down => [0.0, -1.0, 0.0],
        Face::Up => [0.0, 1.0, 0.0],
        Face::North => [0.0, 0.0, -1.0],
        Face::South => [0.0, 0.0, 1.0],
        Face::West => [-1.0, 0.0, 0.0],
        Face::East => [1.0, 0.0, 0.0],
    }
}

/// What a flying wind charge ran into.
enum Contact {
    Player(usize),
    Mob(i32),
    Stand(i32),
    Block { pos: BlockPos, shape: Bx },
}

impl Game {
    /// `SimpleExplosionDamageCalculator.getBlockExplosionResistance` with the
    /// `blocks_wind_charge_explosions` tag: only barrier and bedrock cost anything.
    pub(super) fn wind_resistance_at(&self, pos: BlockPos) -> Resistance {
        if !self.in_world_height(pos) {
            return None;
        }
        let state = self.block_at(pos)?;
        Some(
            matches!(
                blocks::name(state),
                Some("minecraft:barrier" | "minecraft:bedrock")
            )
            .then_some(IMMUNE_RESISTANCE),
        )
    }

    /// `ServerExplosion.interactWithBlocks` for `TRIGGER_BLOCK`: `Block.onExplosionHit` of every
    /// reached block. A breeze's charge needs mob griefing (`canTriggerBlocks`).
    pub(super) fn trigger_blocks(&mut self, blown: &[BlockPos], player_charge: bool, _source: Source) {
        if !player_charge && !self.rule(composter_world::gamerules::Rule::MobGriefing) {
            return;
        }
        for &pos in blown {
            self.trigger_block(pos);
        }
    }

    fn trigger_block(&mut self, pos: BlockPos) {
        let Some(state) = self.block_at(pos) else {
            return;
        };
        let Some(name) = blocks::name(state) else {
            return;
        };
        let powered = property(state, "powered") == Some("true");
        // `BlockSetType.canOpenByWindCharge` is false for iron only.
        let toggles = if name.ends_with("_door") {
            name != "minecraft:iron_door" && property(state, "half") == Some("lower") && !powered
        } else if name.ends_with("_trapdoor") {
            name != "minecraft:iron_trapdoor" && !powered
        } else if name.ends_with("_fence_gate") || name.ends_with("_button") {
            !powered
        } else {
            name == "minecraft:lever"
        };
        if toggles {
            let ctx = UseContext {
                clicked: pos,
                face: Face::Up,
                cursor: [0.5, 0.5, 0.5],
                player_feet: Position {
                    x: f64::from(pos.x) + 0.5,
                    y: f64::from(pos.y),
                    z: f64::from(pos.z) + 0.5,
                },
                player_rotation: Rotation::default(),
                sneaking: false,
            };
            if let Some(BlockInteraction::Changes { changes, sound }) =
                composter_blocks::interaction(self, pos, &ctx)
            {
                self.toggle_blocks(None, &changes, sound);
            }
        } else if name == super::bell::BELL {
            self.ring_bell(pos, super::bell::facing(state), None);
        } else if (name.ends_with("candle") || name.ends_with("candle_cake"))
            && property(state, "lit") == Some("true")
        {
            // `AbstractCandleBlock.extinguish`.
            let unlit = blocks::state_from_properties(
                name,
                &blocks::properties(state)
                    .map(|(k, v)| if k == "lit" { (k, "false") } else { (k, v) })
                    .collect::<Vec<_>>(),
            );
            if let Some(unlit) = unlit {
                self.put_block(pos, unlit);
                self.block_sound(pos, "block.candle.extinguish", 1.0, 1.0, None);
            }
        }
    }

    /// One tick of a flying wind charge. `None`: it burst.
    pub(super) fn tick_wind_charge(&mut self, mut p: Projectile) -> Option<Projectile> {
        if p.position.y > f64::from(WORLD_MIN_Y + WORLD_HEIGHT) + BURST_ABOVE_WORLD {
            self.wind_burst(&p, p.position);
            return None;
        }
        let movement = [p.velocity.x, p.velocity.y, p.velocity.z];
        let start = [p.position.x, p.position.y, p.position.z];
        let region = swept(
            &Bx {
                min: start,
                max: start,
            },
            movement,
        );
        let trip = swept(&Bx::around(p.position, SIZE, SIZE), movement).inflate(1.0, 1.0, 1.0);
        p.left_owner |= !self.players.iter().any(|owner| {
            owner.here
                && owner.entity_id == p.owner
                && !owner.closing
                && trip.intersects(&player_box(owner))
        });
        let mut hit: Option<(f64, Contact)> = None;
        visit_static(
            &region,
            |pos| self.block_at(pos),
            |pos, shape| {
                if let Some(t) = ray_box(start, movement, &shape)
                    && hit.as_ref().is_none_or(|(best, _)| t < *best)
                {
                    hit = Some((t, Contact::Block { pos, shape }));
                }
            },
        );
        for (i, other) in self.players.iter().enumerate() {
            if other.loaded
                && !other.closing
                && !other.dead
                && other.solid_body()
                && (other.entity_id != p.owner || p.left_owner)
                && let Some(t) = super::phys::clip_box(start, movement, &player_box(other).inflate(0.3, 0.3, 0.3))
                && hit.as_ref().is_none_or(|(best, _)| t < *best)
            {
                hit = Some((t, Contact::Player(i)));
            }
        }
        for (&mob_id, mob) in &self.mobs {
            if mob_id != p.owner
                && mob.alive()
                && mob.bbox().intersects(&trip)
                && let Some(t) = super::phys::clip_box(start, movement, &mob.bbox().inflate(0.3, 0.3, 0.3))
                && hit.as_ref().is_none_or(|(best, _)| t < *best)
            {
                hit = Some((t, Contact::Mob(mob_id)));
            }
        }
        for (&stand_id, h) in &self.hangings {
            if h.stand().is_some()
                && let Some(t) = super::phys::clip_box(start, movement, &h.bbox().inflate(0.3, 0.3, 0.3))
                && hit.as_ref().is_none_or(|(best, _)| t < *best)
            {
                hit = Some((t, Contact::Stand(stand_id)));
            }
        }
        let Some((t, contact)) = hit else {
            p.position = Position {
                x: start[0] + movement[0],
                y: start[1] + movement[1],
                z: start[2] + movement[2],
            };
            return Some(p);
        };
        let at = Position {
            x: start[0] + movement[0] * t,
            y: start[1] + movement[1] * t,
            z: start[2] + movement[2] * t,
        };
        match contact {
            Contact::Block { pos, shape } => {
                let speed = (movement[0].powi(2) + movement[1].powi(2) + movement[2].powi(2)).sqrt();
                self.projectile_hit_block(p.kind, p.owner, speed, pos);
                self.target_block_hit(p.kind, p.owner, pos, [at.x, at.y, at.z]);
                let normal = face_step(entered_face(&shape, [at.x, at.y, at.z], movement));
                let burst_at = Position {
                    x: at.x + normal[0] * 0.25,
                    y: at.y + normal[1] * 0.25,
                    z: at.z + normal[2] * 0.25,
                };
                self.wind_burst(&p, burst_at);
            }
            Contact::Player(i) => {
                let shooter = self.owner_uuid_of(p.owner);
                self.damage_player_from(
                    i,
                    DamageCause::Projectile { shooter },
                    DAMAGE,
                    Some(at),
                    false,
                );
                self.wind_burst(&p, at);
            }
            Contact::Mob(id) => {
                // `Breeze.isInvulnerableTo`: a breeze ignores what another breeze shoots.
                let breeze_vs_breeze = self
                    .mobs
                    .get(&p.owner)
                    .zip(self.mobs.get(&id))
                    .is_some_and(|(a, b)| a.name == b.name && a.name == "minecraft:breeze");
                let wither_ignores = self.wither_shrugs_off(id, true, self.owner_uuid_of(p.owner));
                if !breeze_vs_breeze && !wither_ignores {
                    self.hurt_mob_from(p.owner, id, at, DAMAGE);
                }
                self.wind_burst(&p, at);
            }
            Contact::Stand(id) => {
                let guarded = self
                    .hangings
                    .get(&id)
                    .is_some_and(|h| self.entity_under_spawn_protection(p.owner, h.pos));
                if !guarded {
                    self.hurt_hanging(id, super::hanging::HangingHit::Projectile);
                }
                self.wind_burst(&p, at);
            }
        }
        None
    }

    /// `WindCharge.explode` / `BreezeWindCharge.explode`.
    fn wind_burst(&mut self, p: &Projectile, at: Position) {
        self.explosion_cause = Some(if p.kind == ProjectileKind::WindCharge {
            "minecraft:wind_charge"
        } else {
            "minecraft:breeze_wind_charge"
        });
        self.explode(Spec {
            center: [at.x, at.y, at.z],
            radius: RADIUS,
            fire: false,
            interaction: Interaction::Trigger {
                player_charge: p.kind == ProjectileKind::WindCharge,
            },
            source: Source {
                mob: None,
                entity: true,
            },
        });
        self.explosion_cause = None;
    }

    fn owner_uuid_of(&self, owner: i32) -> Option<uuid::Uuid> {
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

    /// A dispenser's wind charge (`WindChargeItem.asProjectile`), flying at `velocity`.
    pub(super) fn launch_wind_charge(&mut self, from: Position, velocity: Velocity) {
        let stack = composter_data::items::id("minecraft:wind_charge")
            .map_or_else(|| ItemStack::new(0, 1), |item| ItemStack::new(item, 1));
        let mut projectile = Projectile {
            uuid: self.rng.uuid(),
            owner: 0,
            kind: ProjectileKind::WindCharge,
            stack,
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
        let id = self.alloc_entity_id();
        self.launch_projectile_entity(id, projectile);
    }
}

//! Firework rockets (`FireworkRocketEntity`, `FireworkRocketItem`).
//!
//! A rocket flies straight up (`x * 1.15`, `y + 0.04` per tick) for
//! `10 * (flight_duration + 1) + nextInt(6) + nextInt(7)` ticks, or until it touches an entity
//! (or a block while it carries an explosion), then explodes: clients play the burst on entity
//! event 17 and everything living within 5 blocks takes `(5 + 2 * explosions) *
//! sqrt((5 - distance) / 5)` damage. A crossbow shoots a rocket at 1.6 with `shot_at_angle`
//! (no acceleration), and a rocket used on a block starts at the clicked point.

use composter_data::items;
use composter_nbt::Tag;
use composter_world::BlockPos;

use super::phys::{Bx, swept};
use super::projectiles::Projectile;
use super::{EntityState, Game};
use crate::extension::DamageCause;
use crate::session::{
    EntityStatus, GameMode, Hand, ItemStack, Position, ProjectileKind, Rotation, Velocity,
    ViewUpdate,
};

/// Flight state of a rocket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Firework {
    pub life: u32,
    pub lifetime: u32,
    pub at_angle: bool,
    /// Whether the last move was blocked horizontally (the acceleration stops then).
    pub collided: bool,
}

/// The `flight_duration` and the number of explosions of a rocket stack (`minecraft:fireworks`).
pub(super) fn flight_and_explosions(stack: &ItemStack) -> (i32, usize) {
    let Some(disk) = stack.meta.as_ref().and_then(|m| m.disk_components.as_ref()) else {
        return (0, 0);
    };
    let components = disk.to_nbt();
    let Some(Tag::Compound(fireworks)) = components
        .get("minecraft:fireworks")
        .or_else(|| components.get("fireworks"))
    else {
        return (0, 0);
    };
    let flight = match fireworks.get("flight_duration") {
        Some(Tag::Byte(b)) => i32::from(*b),
        Some(Tag::Int(i)) => *i,
        _ => 0,
    };
    let explosions = match fireworks.get("explosions") {
        Some(Tag::List(list)) => list.len(),
        _ => 0,
    };
    (flight.clamp(0, 127), explosions)
}

/// Whether `item` is a firework rocket.
pub(super) fn is_rocket(item: u32) -> bool {
    items::name(item) == Some("minecraft:firework_rocket")
}

impl Game {
    /// Spawns a rocket at `position` (`FireworkRocketEntity(level, x, y, z, item)`): a small
    /// random drift, upward 0.05, and its lifetime from the flight duration.
    pub(super) fn spawn_firework(
        &mut self,
        owner: i32,
        mut stack: ItemStack,
        position: Position,
        velocity: Option<Velocity>,
        at_angle: bool,
    ) -> i32 {
        stack.count = 1;
        let (flight, _) = flight_and_explosions(&stack);
        let triangle =
            |rng: &mut super::rng::Rng, max: f64| max * (rng.next_f64() - rng.next_f64());
        let velocity = velocity.unwrap_or(Velocity {
            x: triangle(&mut self.rng, 0.002_297),
            y: 0.05,
            z: triangle(&mut self.rng, 0.002_297),
        });
        let lifetime = 10 * (flight as u32 + 1) + self.rng.below(6) + self.rng.below(7);
        let mut projectile = Projectile {
            uuid: self.rng.uuid(),
            owner,
            kind: ProjectileKind::Firework,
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
            left_owner: false,
            common: Default::default(),
            eye: None,
            fishing: None,
            firework: Some(Firework {
                life: 0,
                lifetime,
                at_angle,
                collided: false,
            }),
        };
        projectile.synced = projectile.state();
        let id = self.alloc_entity_id();
        self.launch_projectile_entity(id, projectile);
        id
    }

    /// `FireworkRocketItem.useOn`: the rocket starts 0.15 off the clicked face.
    pub(super) fn use_firework(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        face: composter_world::Face,
        cursor: [f32; 3],
    ) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].clone() else {
            return false;
        };
        if !is_rocket(stack.item) || self.players[i].game_mode == GameMode::Spectator {
            return false;
        }
        let step = face.offset(BlockPos::new(0, 0, 0));
        let (dx, dy, dz) = (step.x, step.y, step.z);
        let position = Position {
            x: f64::from(pos.x) + f64::from(cursor[0]) + f64::from(dx) * 0.15,
            y: f64::from(pos.y) + f64::from(cursor[1]) + f64::from(dy) * 0.15,
            z: f64::from(pos.z) + f64::from(cursor[2]) + f64::from(dz) * 0.15,
        };
        let owner = self.players[i].entity_id;
        self.spawn_firework(owner, stack, position, None, false);
        self.consume_hand_item(i, hand);
        true
    }

    /// One tick of a rocket (`FireworkRocketEntity.tick`); `None` once it has exploded.
    pub(super) fn tick_firework(&mut self, id: i32, mut p: Projectile) -> Option<Projectile> {
        let mut fw = p.firework?;
        if fw.life == 0 {
            self.emit_sound(
                "minecraft:entity.firework_rocket.launch",
                p.position,
                3.0,
                1.0,
            );
        }
        if !fw.at_angle {
            let horizontal = if fw.collided { 1.0 } else { 1.15 };
            p.velocity.x *= horizontal;
            p.velocity.z *= horizontal;
            p.velocity.y += 0.04;
        }
        let movement = [p.velocity.x, p.velocity.y, p.velocity.z];
        let trip = swept(&Bx::around(p.position, 0.125, 0.125), movement).inflate(1.0, 1.0, 1.0);
        let left = !self.players.iter().any(|owner| {
            owner.here
                && owner.entity_id == p.owner
                && !owner.closing
                && trip.intersects(&super::items::player_box(owner))
        });
        p.left_owner |= left;
        let hit = self.trace_flight(&p, movement).filter(|hit| self.flight_hit_allowed(&p, hit));
        let mut block_hit = false;
        if let Some(hit) = hit {
            let at = hit.at(&p);
            let (_, explosions) = flight_and_explosions(&p.stack);
            let burst = hit.who.is_some() || explosions > 0;
            if burst {
                p.position = at;
                self.explode_firework(id, &p);
            }
            if let Some((pos, face)) = hit.block {
                self.flight_block_hit(&p, pos, face, at);
                block_hit = true;
            }
            if burst {
                return None;
            }
        }
        if block_hit {
            fw.collided = true;
        } else {
            fw.collided = false;
            p.position.x += p.velocity.x;
            p.position.y += p.velocity.y;
            p.position.z += p.velocity.z;
        }
        fw.life += 1;
        p.firework = Some(fw);
        if fw.life > fw.lifetime {
            self.explode_firework(id, &p);
            return None;
        }
        Some(p)
    }

    /// `FireworkRocketEntity.explode`: entity event 17 for everyone who sees it, then the
    /// damage to the living within 5 blocks.
    fn explode_firework(&mut self, id: i32, p: &Projectile) {
        // `FireworkExplodeEvent`: cancelling skips the burst and its damage, the rocket is gone either way
        // (`EntityRemoveEvent`, `EXPLODE`). The rocket is out of the map while it ticks; plugins look it up by id.
        if self.listening() {
            self.projectiles.insert(id, p.clone());
            let cancelled = self.occur("firework_explode", Vec::new(), &mut vec![f64::from(id)]);
            self.announce_removal(id, "EXPLODE", None);
            self.projectiles.remove(&id);
            if cancelled {
                return;
            }
        }
        for observer in &mut self.players {
            if observer.visible.contains(&id) {
                observer.send(ViewUpdate::EntityStatus {
                    entity_id: id,
                    status: EntityStatus::FireworkExplode,
                });
            }
        }
        let (_, explosions) = flight_and_explosions(&p.stack);
        if explosions == 0 {
            return;
        }
        let amount = 5.0 + 2.0 * explosions as f32;
        let at = p.position;
        let damage_for = |target: Position| {
            let d =
                ((target.x - at.x).powi(2) + (target.y - at.y).powi(2) + (target.z - at.z).powi(2))
                    .sqrt();
            (d <= 5.0).then(|| amount * (((5.0 - d) / 5.0) as f32).sqrt())
        };
        for i in 0..self.players.len() {
            let q = &self.players[i];
            if !q.loaded || q.dead || q.closing || q.game_mode == GameMode::Spectator {
                continue;
            }
            if let Some(damage) = damage_for(q.position) {
                self.damage_player(i, DamageCause::Explosion, damage);
            }
        }
        let targets: Vec<(i32, f32)> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.alive())
            .filter_map(|(&mob_id, m)| damage_for(m.position).map(|d| (mob_id, d)))
            .collect();
        for (mob_id, damage) in targets {
            self.hurt_mob(mob_id, at, damage);
        }
    }
}

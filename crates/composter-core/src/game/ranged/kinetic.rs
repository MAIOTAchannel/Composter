//! Continuous-use contacts for the built-in 26.3 spear items. The advancement is
//! driven by the same successful interactions as gameplay, not by use packets.
//! Per-use memory is discarded by every existing cancellation/slot switch path.

use super::{Game, Using, view_vector};
use crate::extension::DamageCause;
use crate::game::{
    enchant_effects,
    health::armor_totals,
    inventory::enchant_level,
    items::player_box,
    mining::eye_height,
    mob_events::Knocked,
    phys::{self, Bx},
    triggers::{AdvAttack, Ctx},
};
use crate::session::{GameMode, Velocity, ViewUpdate};
use composter_data::items;
use composter_world::gamerules::Rule;

struct Profile {
    delay: u32,
    dismount_until: u32,
    dismount_speed: f64,
    push_until: u32,
    damage_until: u32,
    multiplier: f32,
}

impl Profile {
    // Item properties from the seven default 26.3 registrations; durations in server ticks.
    fn of(item: u32) -> Option<Self> {
        let (delay, dismount_until, dismount_speed, push_until, damage_until, multiplier) =
            match items::name(item)? {
                "minecraft:wooden_spear" => (15, 100, 14.0, 200, 300, 0.7),
                "minecraft:stone_spear" => (14, 90, 13.0, 180, 275, 0.82),
                "minecraft:copper_spear" => (13, 80, 12.0, 165, 250, 0.82),
                "minecraft:iron_spear" => (12, 50, 11.0, 135, 225, 0.95),
                "minecraft:golden_spear" => (14, 70, 13.0, 170, 275, 0.7),
                "minecraft:diamond_spear" => (10, 60, 10.0, 130, 200, 1.075),
                "minecraft:netherite_spear" => (8, 50, 9.0, 110, 175, 1.2),
                _ => return None,
            };
        Some(Self {
            delay,
            dismount_until,
            dismount_speed,
            push_until,
            damage_until,
            multiplier,
        })
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn vector(v: Velocity) -> [f64; 3] {
    [v.x, v.y, v.z]
}

impl Game {
    fn kinetic_root(&self, mut id: i32) -> i32 {
        for _ in 0..16 {
            let Some(next) = self.rides.vehicle(id) else {
                break;
            };
            id = next;
        }
        id
    }

    fn kinetic_motion(&self, id: i32) -> [f64; 3] {
        if let Some(p) = self.players.iter().find(|p| p.entity_id == id)
            && self
                .rides
                .vehicle(id)
                .is_none_or(|v| self.rides.controller(v) == Some(id))
        {
            return p.known_movement;
        }
        let root = self.kinetic_root(id);
        if let Some(v) = self.vehicles.get(&root) {
            vector(v.velocity)
        } else if let Some(m) = self.mobs.get(&root) {
            vector(m.velocity)
        } else {
            self.players
                .iter()
                .find(|p| p.entity_id == root)
                .map_or([0.0; 3], |p| p.known_movement)
        }
    }

    fn kinetic_clip(&self, at: [f64; 3], delta: [f64; 3]) -> f64 {
        let ray = phys::swept(&Bx { min: at, max: at }, delta);
        let mut end = 1.0_f64;
        self.visit_collision(&ray, None, |_, shape| {
            if let Some(t) = phys::ray_box(at, delta, &shape) {
                end = end.min(t);
            }
        });
        end
    }

    fn kinetic_visible(&self, from: [f64; 3], delta: [f64; 3], bbox: Bx) -> bool {
        if phys::ray_box(from, delta, &bbox).is_some() {
            return true;
        }
        // Only accept a margin hit if there is an unobstructed path from the
        // expanded box back to the real surface (e.g. not around a wall).
        let Some(t) = phys::clip_box(from, delta, &bbox.inflate(0.125, 0.125, 0.125)) else {
            return false;
        };
        let start: [f64; 3] = std::array::from_fn(|k| from[k] + t * delta[k]);
        let to_center = std::array::from_fn(|k| (bbox.min[k] + bbox.max[k]) * 0.5 - start[k]);
        phys::clip_box(start, to_center, &bbox)
            .is_some_and(|hit| hit < self.kinetic_clip(start, to_center))
    }

    pub(super) fn tick_spear(&mut self, i: usize, using: &mut Using) {
        let Some(profile) = Profile::of(using.item) else {
            return;
        };
        let Some(elapsed) = using.ticks.checked_sub(profile.delay) else {
            return;
        };
        if elapsed > profile.damage_until {
            return;
        }
        let p = &self.players[i];
        let id = p.entity_id;
        let uuid = p.profile.uuid;
        let root = self.kinetic_root(id);
        let position = p.position;
        let eye = [position.x, position.y + eye_height(p.sneaking), position.z];
        let look = view_vector(p.rotation);
        let forward = dot(self.kinetic_motion(id), look);
        let reach = if p.game_mode == GameMode::Creative {
            6.5
        } else {
            4.5
        } + forward.max(0.0);
        if !reach.is_finite() || reach > 64.0 {
            return;
        }
        let end = reach * self.kinetic_clip(eye, look.map(|x| x * reach));
        if end < 2.0 {
            return;
        }
        let from = std::array::from_fn(|k| eye[k] + 2.0 * look[k]);
        let delta = look.map(|x| x * (end - 2.0));
        let overlaps = |target, bbox| {
            self.kinetic_root(target) != root
                && using
                    .contacts
                    .get(&target)
                    .is_none_or(|t| self.ticks.saturating_sub(*t) >= 10)
                && self.kinetic_visible(from, delta, bbox)
        };
        let mut targets = Vec::new();
        for (&other, mob) in &self.mobs {
            if mob.alive() && overlaps(other, mob.bbox()) {
                targets.push((other, None, self.kinetic_motion(other)));
            }
        }
        if self.rule(Rule::Pvp) {
            for (index, q) in self.players.iter().enumerate() {
                if q.dim == self.dim
                    && q.loaded
                    && !q.dead
                    && !q.closing
                    && !matches!(q.game_mode, GameMode::Spectator | GameMode::Creative)
                    && overlaps(q.entity_id, player_box(q))
                    && !self.world.scoreboard.teams.iter().any(|team| {
                        !team.friendly_fire
                            && team.members.contains(&p.profile.name)
                            && team.members.contains(&q.profile.name)
                    })
                {
                    targets.push((q.entity_id, Some(index), self.kinetic_motion(q.entity_id)));
                }
            }
        }
        if targets.is_empty() {
            return;
        }
        targets.sort_unstable_by_key(|t| t.0);
        let speed = forward * 20.0;
        let slot = usize::from(using.slot);
        let base = self
            .api_player_attribute_base(uuid, "attack_damage")
            .unwrap_or(1.0) as f32;
        let mut affected = false;
        for (other, player, motion) in targets {
            let Some(stack) = self.players[i].inventory[slot]
                .clone()
                .filter(|s| s.item == using.item)
            else {
                break;
            };
            if self.players[i].closing || self.players[i].dead || self.players[i].using.is_none() {
                break;
            }
            // The reference remembers contact before checking the action windows;
            // repeat hits update the previous timestamp but never count twice.
            using.contacts.insert(other, self.ticks);
            let relative = (speed - dot(motion, look) * 20.0).max(0.0);
            let push = elapsed <= profile.push_until && speed >= f64::from(5.1_f32);
            let remove = elapsed <= profile.dismount_until && speed >= profile.dismount_speed;
            let damage = speed >= 0.0 && relative >= f64::from(4.6_f32);
            let mut hurt = false;
            if damage {
                let mob_name = self.mobs.get(&other).map(|m| m.name);
                let amount = base
                    + (relative * f64::from(profile.multiplier)).floor() as f32
                    + enchant_effects::melee_damage_bonus(&stack, mob_name);
                if let Some(ti) = player {
                    hurt = self.damage_player_from(
                        ti,
                        DamageCause::Attack { attacker: uuid },
                        amount,
                        Some(position),
                        false,
                    );
                } else {
                    let prev = self.mob_attacker.replace(uuid);
                    let previous_adv = self.adv_attacker.replace(AdvAttack {
                        player: uuid,
                        arrow: false,
                        weapon: None,
                        kills: Vec::new(),
                    });
                    hurt = self.hurt_mob_enchanted(
                        other,
                        position,
                        amount,
                        0.0,
                        enchant_level(&stack, "minecraft:looting"),
                    );
                    self.mob_attacker = prev;
                    self.adv_attacker = previous_adv;
                    if hurt {
                        self.mob_world
                            .owner_target
                            .insert(uuid, (other, self.ticks));
                        self.player_hurt_villager(other, uuid);
                    }
                }
                if hurt {
                    let fire = enchant_effects::fire_aspect_ticks(&stack);
                    if fire > 0 {
                        self.set_on_fire_by(other, fire, Some(id));
                    }
                }
            }
            if push {
                self.kinetic_push(i, player, other, 0.4);
                let bonus = enchant_effects::knockback_bonus(&stack);
                if bonus > 0.0 {
                    self.kinetic_push(i, player, other, bonus);
                }
                self.players[i].sprinting = false;
            }
            let dismounted = remove
                && self.rides.vehicle(other).is_some()
                && !composter_data::loot_json::entity_type_has_tag(
                    self.mobs.get(&other).map_or("minecraft:player", |m| m.name),
                    "minecraft:cannot_be_dismounted_by_item_usage",
                )
                && self.dismount_entity(other);
            if hurt || push || dismounted {
                affected = true;
                self.wear_item(i, slot, 1);
                self.add_exhaustion_because(i, 0.1, "ATTACK");
            }
        }
        if affected {
            let sound = if items::name(using.item) == Some("minecraft:wooden_spear") {
                "minecraft:item.spear_wood.hit"
            } else {
                "minecraft:item.spear.hit"
            };
            self.emit_sound(sound, position, 1.0, 1.0);
            self.fire_trigger(
                i,
                "spear_mobs",
                &Ctx {
                    count: Some(using.contacts.len() as i32),
                    ..Default::default()
                },
            );
        }
    }

    fn kinetic_push(&mut self, i: usize, player: Option<usize>, other: i32, power: f64) {
        let (target, ground, old, resistance) = if let Some(ti) = player {
            let q = &self.players[ti];
            if q.dead || q.closing {
                return;
            }
            (
                Knocked::Player(ti),
                q.on_ground,
                Velocity::default(),
                f64::from(armor_totals(q).2),
            )
        } else if let Some(m) = self.mobs.get(&other).filter(|m| m.alive()) {
            (Knocked::Mob(other), m.on_ground, m.velocity, 0.0)
        } else {
            return;
        };
        let power = power * (1.0 - resistance);
        if power <= 0.0 {
            return;
        }
        let (s, c) = f64::from(self.players[i].rotation.yaw)
            .to_radians()
            .sin_cos();
        let raw = Velocity {
            x: -s * power,
            y: 0.0,
            z: c * power,
        };
        let result = Velocity {
            x: old.x * 0.5 + raw.x,
            z: old.z * 0.5 + raw.z,
            y: if ground {
                (old.y * 0.5 + power).min(0.4)
            } else {
                old.y
            },
        };
        if let Some(v) = self.knockback_event(
            target,
            Some(self.players[i].profile.uuid),
            power,
            raw,
            result,
        ) {
            if let Some(ti) = player {
                self.players[ti].send(ViewUpdate::Velocity(v));
            } else if let Some(m) = self.mobs.get_mut(&other) {
                m.velocity = v;
            }
        }
    }
}

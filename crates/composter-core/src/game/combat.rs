//! Melee combat: `ClientAction::Attack`, attack cooldown scaling, reach checks, knockback
//! and weapon durability.
//!
//! Follows vanilla Java Edition 26.3 (`Player.attack`, `ServerGamePacketListenerImpl.handleAttack`,
//! `LivingEntity.knockback`). Armor does not lose durability yet.

use composter_data::items::{self, max_damage};

use super::Game;
use super::crystals::CrystalHit;
use super::enchant_effects;
use super::health::armor_totals;
use super::inventory::enchant_level;
use super::items::player_box;
use super::mining::eye_height;
use super::mobs::dragon::HitSource;
use super::phys::Bx;
use crate::extension::DamageCause;
use crate::session::{GameMode, ItemStack, Position, Slot, Velocity, ViewUpdate};
use uuid::Uuid;

/// Base entity interaction range (`Attributes.ENTITY_INTERACTION_RANGE`).
const ENTITY_REACH_SURVIVAL: f64 = 3.0;
const ENTITY_REACH_CREATIVE: f64 = 5.0;
/// Extra reach buffer vanilla adds on the server (`ServerGamePacketListenerImpl.handleAttack`).
const SERVER_REACH_BUFFER: f64 = 3.0;
/// Base player attack damage (`Attributes.ATTACK_DAMAGE` for players: 1.0).
const BASE_ATTACK_DAMAGE: f32 = 1.0;
/// Base player attack speed (`Attributes.DEFAULT_ATTACK_SPEED`: 4.0).
const BASE_ATTACK_SPEED: f32 = 4.0;
/// Base melee knockback strength (`LivingEntity.dealDefaultKnockback`: 0.4).
const BASE_KNOCKBACK: f64 = 0.4;
/// Extra knockback when sprinting with a full-strength (>0.9) attack (`Player.attack`: 0.5).
const SPRINT_KNOCKBACK: f64 = 0.5;
/// Exhaustion added to the attacker when a melee hit connects (`Player.attack`: 0.1).
const ATTACK_EXHAUSTION: f32 = 0.1;

/// Squared distance from `point` to `bbox`, matching vanilla `AABB.distanceToSqr`.
pub(super) fn within_box_range(eye: Position, bbox: Bx, range: f64) -> bool {
    let axis = |v: f64, lo: f64, hi: f64| {
        if v < lo {
            lo - v
        } else if v > hi {
            v - hi
        } else {
            0.0
        }
    };
    let dx = axis(eye.x, bbox.min[0], bbox.max[0]);
    let dy = axis(eye.y, bbox.min[1], bbox.max[1]);
    let dz = axis(eye.z, bbox.min[2], bbox.max[2]);
    dx * dx + dy * dy + dz * dz < range * range
}

/// Vanilla attack cooldown scale (`Player.getAttackStrengthScale(0.5)`).
pub(super) fn attack_strength_scale(attack_ticks: u32, attack_speed: f32) -> f32 {
    let delay = 20.0 / attack_speed.max(0.1);
    ((attack_ticks as f32 + 0.5) / delay).clamp(0.0, 1.0)
}

/// Vanilla damage scaling from cooldown (`Player.baseDamageScaleFactor`).
pub(super) fn scaled_attack_damage(base_damage: f32, scale: f32) -> f32 {
    base_damage * (0.2 + scale * scale * 0.8)
}

impl Game {
    /// `ClientAction::Attack { target }`: melee attack against another visible, live player
    /// within vanilla's server-side reach.
    pub(super) fn attack(&mut self, i: usize, target_entity_id: i32) {
        if self.projectiles.contains_key(&target_entity_id)
            && (self.deflect_fireball(i, target_entity_id)
                || self.punch_shulker_bullet(target_entity_id))
        {
            self.players[i].attack_ticks = 0;
            return;
        }
        // Java clients name a dragon part by an id after the dragon's own.
        let (target_entity_id, dragon_part) = match self.dragon_part_owner(target_entity_id) {
            Some((dragon, part)) => (dragon, Some(part)),
            None => (target_entity_id, None),
        };
        let attacker = &self.players[i];
        if !attacker.loaded
            || attacker.closing
            || attacker.dead
            || attacker.game_mode == GameMode::Spectator
        {
            return;
        }
        if target_entity_id == attacker.entity_id || !attacker.visible.contains(&target_entity_id) {
            return;
        }
        if self.vehicles.contains_key(&target_entity_id) {
            let eye = Position {
                x: attacker.position.x,
                y: attacker.position.y + eye_height(attacker.sneaking),
                z: attacker.position.z,
            };
            let bx = self.vehicles[&target_entity_id].bbox();
            if within_box_range(eye, bx, ENTITY_REACH_SURVIVAL + SERVER_REACH_BUFFER) {
                let damage = 1.0 + self.melee_damage_bonus(i);
                self.players[i].attack_ticks = 0;
                self.hit_vehicle(i, target_entity_id, damage);
            }
            return;
        }
        if self.hangings.contains_key(&target_entity_id) {
            let eye = Position {
                x: attacker.position.x,
                y: attacker.position.y + eye_height(attacker.sneaking),
                z: attacker.position.z,
            };
            let reach = if attacker.game_mode == GameMode::Creative {
                ENTITY_REACH_CREATIVE + SERVER_REACH_BUFFER
            } else {
                ENTITY_REACH_SURVIVAL + SERVER_REACH_BUFFER
            };
            let bx = self.hangings[&target_entity_id].bbox();
            if within_box_range(eye, bx, reach) {
                self.players[i].attack_ticks = 0;
                self.hurt_hanging(target_entity_id, super::hanging::HangingHit::Player(i));
            }
            return;
        }
        if let Some(special) = self.specials.get(&target_entity_id) {
            let eye = Position {
                x: attacker.position.x,
                y: attacker.position.y + eye_height(attacker.sneaking),
                z: attacker.position.z,
            };
            let reach = if attacker.game_mode == GameMode::Creative {
                ENTITY_REACH_CREATIVE + SERVER_REACH_BUFFER
            } else {
                ENTITY_REACH_SURVIVAL + SERVER_REACH_BUFFER
            };
            if within_box_range(eye, special.bbox(), reach) {
                self.players[i].attack_ticks = 0;
                self.interact_special(i, target_entity_id, true);
            }
            return;
        }
        if self.crystals.contains_key(&target_entity_id) {
            let eye = Position {
                x: attacker.position.x,
                y: attacker.position.y + eye_height(attacker.sneaking),
                z: attacker.position.z,
            };
            let reach = if attacker.game_mode == GameMode::Creative {
                ENTITY_REACH_CREATIVE + SERVER_REACH_BUFFER
            } else {
                ENTITY_REACH_SURVIVAL + SERVER_REACH_BUFFER
            };
            let bx = self.crystals[&target_entity_id].bbox();
            if within_box_range(eye, bx, reach) {
                self.players[i].attack_ticks = 0;
                self.hit_crystal(target_entity_id, CrystalHit::Player(i));
            }
            return;
        }
        let target_idx = self
            .players
            .iter()
            .position(|p| p.entity_id == target_entity_id);
        let target_box = match target_idx {
            Some(ti) if !self.players[ti].closing && !self.players[ti].dead => {
                Some(player_box(&self.players[ti]))
            }
            Some(_) => None,
            None => self
                .mobs
                .get(&target_entity_id)
                .filter(|mob| mob.appearance().health > 0.0)
                .map(|mob| match (&mob.dragon, dragon_part) {
                    (Some(d), Some(part)) => d.part_box(part),
                    _ => mob.bbox(),
                }),
        };
        let Some(target_box) = target_box else {
            return;
        };

        let eye = Position {
            x: attacker.position.x,
            y: attacker.position.y + eye_height(attacker.sneaking),
            z: attacker.position.z,
        };
        // `entity_interaction_range` (3 by default); creative adds two blocks (a modifier in vanilla).
        let reach = self
            .player_attribute_value(i, "entity_interaction_range")
            .unwrap_or(ENTITY_REACH_SURVIVAL)
            + if attacker.game_mode == GameMode::Creative {
                ENTITY_REACH_CREATIVE - ENTITY_REACH_SURVIVAL
            } else {
                0.0
            }
            + SERVER_REACH_BUFFER;
        if !within_box_range(eye, target_box, reach) {
            return;
        }

        // The attack damage and speed attributes (1 and 4 unless changed through the API).
        let own_damage = self
            .player_attribute_sync_value(i, "attack_damage")
            .unwrap_or(BASE_ATTACK_DAMAGE as f64) as f32;
        let own_speed = self
            .player_attribute_sync_value(i, "attack_speed")
            .unwrap_or(BASE_ATTACK_SPEED as f64) as f32;
        let (base_damage, attack_speed) =
            match self.held_item(i).and_then(|s| items::attack(s.item)) {
                Some(atk) => (
                    (own_damage + atk.damage).max(0.0),
                    (own_speed + atk.speed).max(0.1),
                ),
                None => (own_damage, own_speed),
            };
        let base_damage = (base_damage + self.melee_damage_bonus(i)).max(0.0);
        let scale = attack_strength_scale(self.players[i].attack_ticks, attack_speed);
        let weapon = self.held_item(i).cloned();
        let victim_mob = if target_idx.is_none() {
            self.mobs.get(&target_entity_id).map(|m| m.name)
        } else {
            None
        };
        // Enchantment damage scales with the cooldown only linearly.
        let enchant_damage = weapon
            .as_ref()
            .map_or(0.0, |w| enchant_effects::melee_damage_bonus(w, victim_mob))
            * scale;
        let kb_bonus = weapon
            .as_ref()
            .map_or(0.0, enchant_effects::knockback_bonus);
        let looting = weapon
            .as_ref()
            .map_or(0, |w| enchant_level(w, "minecraft:looting"));
        let fire_ticks = weapon
            .as_ref()
            .map_or(0, enchant_effects::fire_aspect_ticks);
        // Player.canCriticalAttack: only living targets, while falling and unrestricted.
        let critical = scale > 0.9
            && self.players[i].fall_distance > 0.0
            && !self.players[i].on_ground
            && !self.players[i].sprinting
            && !self.player_in_water(i)
            && !self.player_on_climbable(i)
            && self.rides.vehicle(self.players[i].entity_id).is_none()
            && super::effects::level(&self.players[i].effects, super::effects::ids::BLINDNESS)
                .is_none();
        let damage = scaled_attack_damage(base_damage, scale) * if critical { 1.5 } else { 1.0 }
            + enchant_damage;
        let sprint_kb = self.players[i].sprinting && scale > 0.9;
        // ServerPlayer.getKnownMovement is the last accepted client movement, reset on an
        // empty client tick. getSpeed includes the active movement speed modifiers.
        let p = &self.players[i];
        let speed_level =
            super::effects::level(&p.effects, super::effects::ids::SPEED).unwrap_or(0);
        let slow_level =
            super::effects::level(&p.effects, super::effects::ids::SLOWNESS).unwrap_or(0);
        let soul = p.inventory[usize::from(crate::session::FEET_SLOT)]
            .as_ref()
            .map_or(0, |w| enchant_level(w, "minecraft:soul_speed"));
        let speed =
            (0.1 + if p.soul_active && soul > 0 {
                super::boots::soul_speed_bonus(soul)
            } else {
                0.0
            }) * (1.0 + 0.2 * f64::from(speed_level))
                * (1.0 - 0.15 * f64::from(slow_level)).max(0.0);
        let horizontal_sq = p.known_movement[0].powi(2) + p.known_movement[2].powi(2);
        // `Player.isSweepAttack`: a full-strength, non-sprinting hit with a sword on the ground.
        let sweep = scale > 0.9
            && !critical
            && !sprint_kb
            && self.players[i].on_ground
            && horizontal_sq < (speed * 2.5).powi(2)
            && weapon
                .as_ref()
                .is_some_and(|w| items::name(w.item).is_some_and(|n| n.ends_with("_sword")));
        let attacker_uuid = self.players[i].profile.uuid;
        let attacker_pos = self.players[i].position;
        // Reset attack cooldown on every valid attack attempt (vanilla `Player.onAttack`).
        self.players[i].attack_ticks = 0;
        if sprint_kb {
            self.emit_sound("minecraft:entity.player.attack.knockback", attacker_pos, 1.0, 1.0);
        }

        let Some(target_idx) = target_idx else {
            if self
                .mobs
                .get(&target_entity_id)
                .is_some_and(|m| m.dragon.is_some())
            {
                let eye = [
                    attacker_pos.x,
                    attacker_pos.y + eye_height(self.players[i].sneaking),
                    attacker_pos.z,
                ];
                let part =
                    dragon_part.unwrap_or_else(|| self.dragon_part_nearest(target_entity_id, eye));
                if self.hurt_dragon(target_entity_id, part, damage, HitSource::Player) {
                    self.attack_visuals(i, target_entity_id, critical, false, scale, enchant_damage);
                    self.apply_attack_cost(i, sprint_kb);
                } else {
                    self.emit_sound("minecraft:entity.player.attack.nodamage", attacker_pos, 1.0, 1.0);
                }
                return;
            }
            self.mob_world.owner_target.insert(attacker_uuid, (target_entity_id, self.ticks));
            self.mob_attacker = Some(attacker_uuid);
            self.adv_attacker = Some(super::triggers::AdvAttack {
                player: attacker_uuid,
                arrow: false,
                weapon: None,
                kills: Vec::new(),
            });
            let hurt =
                self.hurt_mob_enchanted(target_entity_id, attacker_pos, damage, kb_bonus, looting);
            self.mob_attacker = None;
            self.adv_attacker = None;
            if hurt {
                self.player_hurt_villager(target_entity_id, attacker_uuid);
                if fire_ticks > 0 {
                    { let by = self.players.get(i).map(|p| p.entity_id); self.set_on_fire_by(target_entity_id, fire_ticks, by); }
                }
                if sweep {
                    self.sweep_attack(
                        i,
                        target_entity_id,
                        scaled_attack_damage(base_damage, scale),
                        scale,
                        weapon.as_ref(),
                    );
                }
                self.attack_visuals(i, target_entity_id, critical, sweep, scale, enchant_damage);
                self.apply_attack_cost(i, sprint_kb);
            } else {
                self.emit_sound("minecraft:entity.player.attack.nodamage", attacker_pos, 1.0, 1.0);
            }
            return;
        };
        let target_uuid = self.players[target_idx].profile.uuid;

        // An axe knocks a raised shield out of the defender's hand for a while.
        let axe_on_shield = self.held_item(i).is_some_and(|s| Game::is_axe(s.item))
            && self.shield_blocks(target_idx, Some(attacker_pos));
        let was_hurt = self.damage_player_from(
            target_idx,
            DamageCause::Attack {
                attacker: attacker_uuid,
            },
            damage,
            Some(attacker_pos),
            false,
        );
        if axe_on_shield && let Some(ti) = self.player_index(target_uuid) {
            self.disable_shield(ti, super::ranged::SHIELD_DISABLE_TICKS);
        }
        if !was_hurt {
            self.emit_sound("minecraft:entity.player.attack.nodamage", attacker_pos, 1.0, 1.0);
            return;
        }

        // Knockback to the victim if still alive and online.
        if let Some(ti) = self.player_index(target_uuid)
            && !self.players[ti].closing
            && !self.players[ti].dead
        {
            let (_, _, kb_res) = armor_totals(&self.players[ti]);
            let power =
                (BASE_KNOCKBACK + if sprint_kb { SPRINT_KNOCKBACK } else { 0.0 } + kb_bonus)
                    * f64::from(1.0 - kb_res);
            if power > 0.0 {
                let mut xd = attacker_pos.x - self.players[ti].position.x;
                let mut zd = attacker_pos.z - self.players[ti].position.z;
                while xd * xd + zd * zd < 1.0e-5 {
                    xd = (f64::from(self.rng.next_f32()) - f64::from(self.rng.next_f32())) * 0.01;
                    zd = (f64::from(self.rng.next_f32()) - f64::from(self.rng.next_f32())) * 0.01;
                }
                let len = (xd * xd + zd * zd).sqrt();
                let nx = xd / len;
                let nz = zd / len;
                let vy = if self.players[ti].on_ground {
                    power.min(0.4)
                } else {
                    0.0
                };
                let raw = Velocity { x: -nx * power, y: 0.0, z: -nz * power };
                let result = Velocity { x: raw.x, y: vy, z: raw.z };
                if let Some(v) =
                    self.knockback_event(super::mob_events::Knocked::Player(ti), Some(attacker_uuid), power, raw, result)
                {
                    self.players[ti].send(ViewUpdate::Velocity(v));
                }
            }
        }

        if fire_ticks > 0 {
            { let by = self.players.get(i).map(|p| p.entity_id); self.set_on_fire_by(target_entity_id, fire_ticks, by); }
        }
        if sweep {
            self.sweep_attack(
                i,
                target_entity_id,
                scaled_attack_damage(base_damage, scale),
                scale,
                weapon.as_ref(),
            );
        }
        self.attack_visuals(i, target_entity_id, critical, sweep, scale, enchant_damage);
        if let Some(ai) = self.player_index(attacker_uuid)
            && let Some(ti) = self.player_index(target_uuid)
        {
            self.apply_thorns(ti, ai);
        }

        // Attacker side effects: stop sprinting on sprint-kb, add exhaustion, wear weapon.
        if let Some(ai) = self.player_index(attacker_uuid)
            && !self.players[ai].closing
            && !self.players[ai].dead
        {
            self.apply_attack_cost(ai, sprint_kb);
        }
    }

    fn attack_visuals(&mut self, i: usize, target: i32, critical: bool, sweep: bool, scale: f32, magic_damage: f32) {
        let attacker = &self.players[i];
        let attacker_id = attacker.entity_id;
        let position = attacker.position;
        let dim = attacker.dim;
        if critical || magic_damage > 0.0 {
            for player in &mut self.players {
                if player.dim == dim && (player.entity_id == attacker_id || player.visible.contains(&attacker_id)) {
                    player.send(ViewUpdate::AttackEffect { target, critical, magic: magic_damage > 0.0 });
                }
            }
        }
        let sound = if critical {
            Some("minecraft:entity.player.attack.crit")
        } else if !sweep {
            Some(if scale > 0.9 { "minecraft:entity.player.attack.strong" } else { "minecraft:entity.player.attack.weak" })
        } else {
            None
        };
        if let Some(sound) = sound {
            self.emit_sound(sound, position, 1.0, 1.0);
        }
    }

    /// `Player.doSweepAttack`: the sword's sweep hits the other living entities within one
    /// block (a quarter vertically) of the target and three blocks of the attacker for
    /// `1 + sweeping_ratio * damage` (plus enchantment damage), scaled by the cooldown, with
    /// 0.4 knockback along the attacker's facing, plus the sweep sound and particle.
    fn sweep_attack(
        &mut self,
        i: usize,
        primary: i32,
        base_damage: f32,
        scale: f32,
        weapon: Option<&ItemStack>,
    ) {
        let attacker = &self.players[i];
        let (attacker_uuid, attacker_id, attacker_pos, yaw) = (
            attacker.profile.uuid,
            attacker.entity_id,
            attacker.position,
            attacker.rotation.yaw,
        );
        let level = weapon.map_or(0, |w| enchant_level(w, "minecraft:sweeping_edge"));
        let ratio = f32::from(level) / (f32::from(level) + 1.0);
        let sweep_damage = 1.0 + ratio * base_damage;
        let (sin, cos) = (yaw.to_radians().sin(), yaw.to_radians().cos());
        let facing = (-f64::from(sin), f64::from(cos));
        let area = if let Some(mob) = self.mobs.get(&primary) {
            mob.bbox()
        } else if let Some(p) = self.players.iter().find(|p| p.entity_id == primary) {
            player_box(p)
        } else {
            return;
        }
        .inflate(1.0, 0.25, 1.0);
        let near = |at: Position| {
            let (dx, dy, dz) = (
                at.x - attacker_pos.x,
                at.y - attacker_pos.y,
                at.z - attacker_pos.z,
            );
            dx * dx + dy * dy + dz * dz < 9.0
        };
        let mobs: Vec<(i32, Option<&'static str>)> = self
            .mobs
            .iter()
            .filter(|(id, m)| {
                **id != primary
                    && m.dragon.is_none()
                    && m.appearance().health > 0.0
                    && m.bbox().intersects(&area)
                    && near(m.position)
            })
            .map(|(id, m)| (*id, Some(m.name)))
            .collect();
        let players: Vec<Uuid> = self
            .players
            .iter()
            .filter(|p| {
                p.entity_id != primary
                    && p.entity_id != attacker_id
                    && !p.closing
                    && !p.dead
                    && p.dim == self.dim
                    && player_box(p).intersects(&area)
                    && near(p.position)
            })
            .map(|p| p.profile.uuid)
            .collect();
        for (id, name) in mobs {
            let damage = (sweep_damage
                + weapon.map_or(0.0, |w| enchant_effects::melee_damage_bonus(w, name)))
                * scale;
            let Some(mob) = self.mobs.get(&id) else {
                continue;
            };
            // `hurt_mob_enchanted` pushes away from the source: put it behind the mob.
            let from = Position {
                x: mob.position.x - facing.0,
                y: mob.position.y,
                z: mob.position.z - facing.1,
            };
            self.hurt_mob_enchanted(id, from, damage, 0.0, 0);
        }
        for uuid in players {
            let Some(ti) = self.player_index(uuid) else {
                continue;
            };
            let damage = (sweep_damage
                + weapon.map_or(0.0, |w| enchant_effects::melee_damage_bonus(w, None)))
                * scale;
            let hurt = self.damage_player_from(
                ti,
                DamageCause::Attack {
                    attacker: attacker_uuid,
                },
                damage,
                Some(attacker_pos),
                false,
            );
            if hurt && let Some(ti) = self.player_index(uuid) {
                let (_, _, kb_res) = armor_totals(&self.players[ti]);
                let power = BASE_KNOCKBACK * f64::from(1.0 - kb_res);
                if power > 0.0 {
                    let vy = if self.players[ti].on_ground {
                        power.min(0.4)
                    } else {
                        0.0
                    };
                    self.players[ti].send(ViewUpdate::Velocity(Velocity {
                        x: facing.0 * power,
                        y: vy,
                        z: facing.1 * power,
                    }));
                }
            }
        }
        self.emit_sound(
            "minecraft:entity.player.attack.sweep",
            attacker_pos,
            1.0,
            1.0,
        );
        let at = Position {
            x: attacker_pos.x + facing.0,
            y: attacker_pos.y + 0.9,
            z: attacker_pos.z + facing.1,
        };
        let dim = self.dim;
        for p in &mut self.players {
            if p.dim == dim
                && (p.position.x - at.x).powi(2) + (p.position.z - at.z).powi(2) < 32.0 * 32.0
            {
                p.send(ViewUpdate::SweepAttack {
                    position: at,
                    direction: [facing.0, facing.1],
                });
            }
        }
    }

    fn apply_attack_cost(&mut self, i: usize, sprint_kb: bool) {
        if sprint_kb {
            self.players[i].sprinting = false;
        }
        self.add_exhaustion_because(i, ATTACK_EXHAUSTION, "ATTACK");
        if self.players[i].game_mode != GameMode::Creative {
            self.wear_weapon(i);
        }
    }

    /// Applies melee durability wear to player `i`'s held weapon (1 for weapons like swords,
    /// 2 for mining tools like axes/pickaxes/shovels/hoes), respecting Unbreaking and
    /// `unbreakable`.
    fn wear_weapon(&mut self, i: usize) {
        let held = usize::from(self.players[i].held);
        let Some(stack) = self.players[i].inventory[held].clone() else {
            return;
        };
        let max = max_damage(stack.item);
        if max == 0
            || items::attack(stack.item).is_none()
            || stack.meta.as_ref().is_some_and(|m| m.unbreakable)
        {
            return;
        }
        // Mining tools (`damage_per_block == 1`) take 2 durability per melee hit in vanilla;
        // swords (`damage_per_block == 2`) and dedicated weapons (trident, mace) take 1.
        let base_points: u16 = if items::tool(stack.item).is_some_and(|t| t.damage_per_block == 1) {
            2
        } else {
            1
        };
        let unbreaking = u32::from(enchant_level(&stack, "minecraft:unbreaking"));
        let mut points = 0u16;
        for _ in 0..base_points {
            if self.rng.below(unbreaking + 1) == 0 {
                points += 1;
            }
        }
        if points == 0 {
            return;
        }
        let Some(points) = self.item_damage_allowed(i, &stack, points) else {
            return;
        };
        let mut worn = stack;
        self.trigger_item_durability(i, &worn, worn.damage.saturating_add(points));
        worn.damage = worn.damage.saturating_add(points);
        let slot = Slot::Inventory(held as u8);
        let broke = worn.damage >= max;
        let before = worn.clone();
        self.players[i].put_slot(slot, if broke { None } else { Some(worn) });
        if broke {
            self.award_item_stat(i, super::stats::StatType::Broken, before.item, 1);
            self.item_broke(i, before);
        }
    }
}

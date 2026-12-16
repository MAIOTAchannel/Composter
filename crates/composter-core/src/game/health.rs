//! Health, damage, environmental hazards (fall, void, drowning), death and respawn.
//!
//! Follows vanilla Java Edition 26.3 formulas (`LivingEntity`, `CombatRules`, `Entity`):
//! - Armor reduction (`CombatRules.getDamageAfterAbsorb`) applies to melee attacks; `Fall`,
//!   `Void`, `Starvation`, `Drowning`, `EnderPearl`, `Kill` and `Custom` bypass armor (matching vanilla's
//!   `#minecraft:bypasses_armor`).
//! - Invulnerability window: 20 ticks (`damageCooldownTime`); during the first 10 ticks
//!   (`> 10`), only damage strictly greater than `last_hurt` penetrates, dealing the difference
//!   without resetting the timer or re-sending `EntityStatus::Hurt`. `Kill` and `CoreApi::damage`
//!   bypass the window.
//! - Fall damage: `floor(fall_distance + 1e-6 - 3.0)` on landing; resets in water, on
//!   `#minecraft:climbable` blocks, on teleport and upward motion, and for Spectator.
//!   Creative is immune to fall damage but retains fall distance while descending.
//! - Void damage: `4.0` below `WORLD_MIN_Y - 64` (`-128.0`), paced by the invulnerability window
//!   (every 10 ticks).

use composter_data::blocks::{self, FluidKind};
use composter_data::items::{self, EquipSlot};
use composter_data::tags;
use composter_world::BlockPos;
use composter_world::persist::{MAX_AIR_SUPPLY, MIN_AIR_SUPPLY};

use super::attributes::{ADD_VALUE, AttrMod};
use super::{Game, Player, clamp_position};
use crate::extension::{DamageCause, Event};
use crate::session::{
    CHEST_SLOT, EntityStatus, FEET_SLOT, GameMode, HEAD_SLOT, INVENTORY_SLOTS, ItemStack,
    LEGS_SLOT, MAX_FOOD, Position, Slot, Velocity, ViewUpdate,
};

/// Safe fall distance in blocks (`Attributes.SAFE_FALL_DISTANCE`).
const SAFE_FALL_DISTANCE: f64 = 3.0;
/// Void damage per hit (`LivingEntity.onBelowWorld`).
const VOID_DAMAGE: f32 = 4.0;
const DROWNING_DAMAGE: f32 = 2.0;
/// Invulnerability ticks set on full damage (`LivingEntity.damageCooldownTime = 20`).
const INVULN_TICKS: u8 = 20;
/// Invulnerability is active while `invuln_ticks > INVULN_ACTIVE_THRESHOLD` (first 10 ticks).
const INVULN_ACTIVE_THRESHOLD: u8 = 10;
/// Pickup delay of items dropped on death (`Player.drop`: 40 ticks).
const DEATH_DROP_DELAY: u32 = 40;
/// Initial `attack_ticks` after join/respawn so the first attack is at full strength.
pub(super) const READY_ATTACK_TICKS: u32 = 1000;

/// Sums `(armor, toughness, knockback_resistance)` of worn armor pieces whose `EquipSlot`
/// matches the armor slot they occupy.
pub(super) fn armor_totals(p: &Player) -> (f32, f32, f32) {
    const SLOTS: [(u8, EquipSlot); 4] = [
        (FEET_SLOT, EquipSlot::Feet),
        (LEGS_SLOT, EquipSlot::Legs),
        (CHEST_SLOT, EquipSlot::Chest),
        (HEAD_SLOT, EquipSlot::Head),
    ];
    let (mut armor, mut toughness, mut kb_res) = (0.0f32, 0.0f32, 0.0f32);
    for (slot, expected) in SLOTS {
        if let Some(stack) = &p.inventory[usize::from(slot)]
            && let Some(a) = items::armor(stack.item)
            && a.slot == expected
        {
            armor += a.armor;
            toughness += a.toughness;
            kb_res += a.knockback_resistance;
        }
    }
    // The worn pieces are add-value modifiers on the player attributes, next to the API ones.
    let item = |name: &str, amount: f32| {
        p.attrs
            .value_with(
                name,
                &[AttrMod {
                    id: "minecraft:armor".to_owned(),
                    amount: f64::from(amount),
                    op: ADD_VALUE,
                }],
            )
            .unwrap_or(f64::from(amount)) as f32
    };
    (
        item("armor", armor),
        item("armor_toughness", toughness),
        item("knockback_resistance", kb_res).clamp(0.0, 1.0),
    )
}

/// Vanilla `CombatRules.getDamageAfterAbsorb`.
pub(super) fn apply_armor(damage: f32, total_armor: f32, total_toughness: f32) -> f32 {
    if total_armor <= 0.0 {
        return damage;
    }
    let toughness = 2.0 + total_toughness / 4.0;
    let effective = (total_armor - damage / toughness).clamp(total_armor * 0.2, 20.0);
    damage * (1.0 - effective / 25.0)
}

/// Whether `cause` bypasses armor (vanilla `#minecraft:bypasses_armor`).
fn bypasses_armor(cause: DamageCause) -> bool {
    matches!(
        cause,
        DamageCause::Fall
            | DamageCause::Void
            | DamageCause::Starvation
            | DamageCause::Drowning
            | DamageCause::EnderPearl
            | DamageCause::Magic
            | DamageCause::Wither
            | DamageCause::Kill
            | DamageCause::Custom
            | DamageCause::Generic
            | DamageCause::OnFire
            | DamageCause::Cramming
            | DamageCause::Freeze
            | DamageCause::Stalagmite
            | DamageCause::SonicBoom { .. }
    )
}

/// Whether `cause` can hurt Creative and Spectator players.
fn hurts_invulnerable(cause: DamageCause) -> bool {
    matches!(cause, DamageCause::Void | DamageCause::Kill)
}

/// Whether `cause` bypasses the invulnerability window.
fn bypasses_invuln(cause: DamageCause) -> bool {
    matches!(cause, DamageCause::Kill | DamageCause::Custom)
}

/// Vanilla `DamageType.exhaustion` for each `DamageCause`.
fn damage_exhaustion(cause: DamageCause) -> f32 {
    match cause {
        DamageCause::Attack { .. }
        | DamageCause::Projectile { .. }
        | DamageCause::Lava
        | DamageCause::Fire
        | DamageCause::Explosion
        | DamageCause::FallingBlock
        | DamageCause::FallingStalactite
        | DamageCause::Cactus
        | DamageCause::SweetBerryBush
        | DamageCause::HotFloor
        | DamageCause::Lightning => 0.1,
        DamageCause::OnFire
        | DamageCause::Fall
        | DamageCause::Void
        | DamageCause::Starvation
        | DamageCause::Drowning
        | DamageCause::EnderPearl
        | DamageCause::Magic
        | DamageCause::Wither
        | DamageCause::Kill
        | DamageCause::Border
        | DamageCause::Cramming
        | DamageCause::Freeze
        | DamageCause::Stalagmite
        | DamageCause::SonicBoom { .. }
        | DamageCause::Custom
        | DamageCause::Generic => 0.0,
    }
}

/// The share of the event damage `amount` that went through the invulnerability window.
fn took_full_share(through: f32, amount: f32) -> f32 {
    (through / amount).clamp(0.0, 1.0)
}

/// Vanilla fall damage (`LivingEntity.calculateFallDamage`) with the `safe_fall_distance` and
/// `fall_damage_multiplier` attributes.
pub(super) fn fall_damage_for(fall_distance: f64, safe_distance: f64, multiplier: f64) -> f32 {
    let dmg = (fall_distance + 1.0e-6 - safe_distance).floor();
    if dmg > 0.0 {
        (dmg * multiplier) as f32
    } else {
        0.0
    }
}

impl Game {
    /// Sends `ViewUpdate::Health` if health, food or saturation changed since the last send.
    pub(super) fn sync_health(&mut self, i: usize) {
        let p = &mut self.players[i];
        let now = (p.health, p.food, p.saturation);
        if now != p.health_synced {
            p.health_synced = now;
            p.send(ViewUpdate::Health {
                health: p.health,
                food: p.food,
                saturation: p.saturation,
            });
        }
        self.sync_health_extras(i);
    }

    /// Per-tick environmental health checks (void damage and drowning).
    pub(super) fn tick_health(&mut self, i: usize) {
        let p = &self.players[i];
        if !p.loaded || p.closing || p.dead {
            return;
        }
        if p.position.y < f64::from(self.dim.min_y() - 64) {
            self.damage_player(i, DamageCause::Void, VOID_DAMAGE);
            return;
        }
        let underwater = matches!(p.game_mode, GameMode::Survival | GameMode::Adventure)
            && !super::effects::has_water_breathing(&p.effects)
            && self.eyes_in_drowning_water(p);
        if underwater {
            let respiration = p.inventory[usize::from(HEAD_SLOT)].as_ref().map_or(0, |s| {
                super::inventory::enchant_level(s, "minecraft:respiration")
            });
            if respiration > 0 && self.rng.next_f32() >= 1.0 / (f32::from(respiration) + 1.0) {
                return;
            }
        }
        let p = &mut self.players[i];
        let air_supply = if underwater {
            p.air_supply - 1
        } else {
            (p.air_supply + 4).min(MAX_AIR_SUPPLY)
        };
        let drowning = air_supply < MIN_AIR_SUPPLY;
        let air_supply = if drowning { 0 } else { air_supply };
        let (air_supply, drowning) = if air_supply != self.players[i].air_supply && self.listening()
        {
            // `EntityAirChangeEvent`: the extension may change the new amount or keep the air.
            let strs = vec![self.players[i].profile.uuid.to_string()];
            let mut nums = vec![f64::from(air_supply)];
            if self.occur("air_change", strs, &mut nums) {
                return;
            }
            let changed = (nums[0] as i16).clamp(MIN_AIR_SUPPLY, MAX_AIR_SUPPLY);
            (changed, drowning && changed <= 0)
        } else {
            (air_supply, drowning)
        };
        let p = &mut self.players[i];
        if air_supply != p.air_supply {
            p.air_supply = air_supply;
            p.send(ViewUpdate::AirSupply {
                ticks: air_supply,
                max_ticks: MAX_AIR_SUPPLY,
            });
        }
        if drowning {
            self.damage_player(i, DamageCause::Drowning, DROWNING_DAMAGE);
        }
    }

    pub(super) fn eyes_in_drowning_water(&self, p: &Player) -> bool {
        self.eyes_in_water_fluid(p, false)
    }

    fn eyes_in_water_fluid(&self, p: &Player, allow_bubbles: bool) -> bool {
        // Avatar.POSES: once submerged, swimming uses a 0.4-block eye height,
        // even after the swimmer returns to one-block-deep water.
        let eye_y = p.position.y
            + if p.swimming {
                f64::from(0.4_f32)
            } else {
                super::mining::eye_height(p.sneaking)
            };
        let pos = BlockPos::new(
            p.position.x.floor() as i32,
            eye_y.floor() as i32,
            p.position.z.floor() as i32,
        );
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        let Some(fluid) = blocks::fluid(state).filter(|fluid| fluid.kind == FluidKind::Water)
        else {
            return false;
        };
        if !allow_bubbles
            && blocks::block_id(state).and_then(blocks::block_name) == Some("minecraft:bubble_column")
        {
            return false;
        }
        // FlowingFluid.getHeight and FluidState.getHeightForCamera.
        let full_height = self
            .block_at(BlockPos::new(pos.x, pos.y + 1, pos.z))
            .is_some_and(|above| {
                blocks::fluid(above).is_some_and(|f| f.kind == FluidKind::Water)
                    || (fluid.is_source
                        && blocks::collision_boxes(above).iter().any(|shape| {
                            shape.min_x == 0.0
                                && shape.min_y == 0.0
                                && shape.min_z == 0.0
                                && shape.max_x == 1.0
                                && shape.max_z == 1.0
                        }))
            });
        let height = if full_height {
            1.0
        } else {
            f64::from(f32::from(fluid.amount) / 9.0)
        };
        eye_y <= f64::from(pos.y) + height
    }

    /// `Entity.updateSwimming`: sprinting in water (not riding) is the swim pose. A change fires
    /// `EntityPoseChangeEvent` (swimming or standing) and `EntityToggleSwimEvent` (cancellable).
    pub(super) fn tick_swimming(&mut self) {
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if !p.here || p.closing || p.dead || !p.loaded {
                continue;
            }
            // Entity.updateSwimming: entry requires submersion and water at the feet.
            // Once swimming, surfacing alone does not cancel the pose.
            // Player.updateSwimming prevents creative flight from entering the pose.
            let want = !p.flying
                && p.sprinting
                && self.rides.vehicle(p.entity_id).is_none()
                && if p.swimming {
                    self.player_in_water(i)
                } else {
                    self.eyes_in_water_fluid(p, true)
                        && self.block_at(BlockPos::new(
                            p.position.x.floor() as i32,
                            p.position.y.floor() as i32,
                            p.position.z.floor() as i32,
                        )).and_then(blocks::fluid).is_some_and(|f| f.kind == FluidKind::Water)
                };
            let p = &self.players[i];
            if want == p.swimming {
                continue;
            }
            let uuid = p.profile.uuid.to_string();
            if self.occur(
                "toggle_swim",
                vec![uuid.clone()],
                &mut vec![f64::from(u8::from(want))],
            ) {
                continue;
            }
            self.players[i].swimming = want;
            self.occur(
                "pose_change",
                vec![uuid],
                &mut vec![if want { 3.0 } else { 0.0 }],
            );
        }
    }

    /// True if player `i`'s feet or body are in water.
    pub(super) fn player_in_water(&self, i: usize) -> bool {
        let p = &self.players[i];
        let bx = p.position.x.floor() as i32;
        let bz = p.position.z.floor() as i32;
        let y0 = p.position.y.floor() as i32;
        let top = if p.swimming {
            f64::from(0.6_f32) - 1.0e-3
        } else {
            super::mining::eye_height(p.sneaking)
        };
        let y1 = (p.position.y + top).floor() as i32;
        (y0..=y1).any(|by| {
            self.block_at(BlockPos::new(bx, by, bz))
                .and_then(blocks::fluid)
                .is_some_and(|f| f.kind == FluidKind::Water)
        })
    }

    /// True if player `i`'s feet are inside a `#minecraft:climbable` block (ladders, vines, ...).
    pub(super) fn player_on_climbable(&self, i: usize) -> bool {
        let p = &self.players[i];
        let pos = BlockPos::new(
            p.position.x.floor() as i32,
            p.position.y.floor() as i32,
            p.position.z.floor() as i32,
        );
        self.block_at(pos)
            .is_some_and(|state| tags::block_has_tag(state, "minecraft:climbable"))
    }

    /// Tracks fall distance from an accepted movement and applies fall damage on landing.
    pub(super) fn track_fall(&mut self, i: usize, dy: f64, on_ground: bool) {
        let p = &self.players[i];
        if p.dead || p.closing {
            return;
        }
        let in_powder = self.feet_in_powder(p.position)
            || (on_ground
                && self
                    .block_at(self.player_pos_below(i))
                    .and_then(composter_data::blocks::name)
                    == Some("minecraft:powder_snow"));
        if p.game_mode == GameMode::Spectator
            || p.flying
            || super::effects::level(&p.effects, super::effects::ids::SLOW_FALLING).is_some()
            || super::effects::level(&p.effects, super::effects::ids::LEVITATION).is_some()
            || self.player_in_water(i)
            || self.player_on_climbable(i)
            // PowderSnowBlock.fallOn does not invoke normal fall damage.
            || in_powder
        {
            if in_powder && on_ground && p.game_mode != GameMode::Spectator {
                let at = p.position;
                let fallen = p.fall_distance + (-dy).max(0.0);
                self.powder_snow_fall_sound(
                    at,
                    fallen,
                    "entity.player.small_fall",
                    "entity.player.big_fall",
                );
            }
            self.reset_fall_distance(i);
            return;
        }
        if self.players[i].gliding && dy > -0.5 {
            // `LivingEntity.checkFallDistanceAccumulation`: a shallow glide is not a fall.
            self.players[i].fall_distance = self.players[i].fall_distance.min(1.0);
        }
        if dy < 0.0 {
            self.players[i].fall_distance += -dy;
        } else if dy > 0.0 {
            // Java's server resets the accumulated distance after accepted upward motion.
            self.reset_fall_distance(i);
        }
        if on_ground {
            // Jump boost raises the safe fall distance by one block per level.
            let boost =
                super::effects::level(&self.players[i].effects, super::effects::ids::JUMP_BOOST)
                    .map_or(0.0, f64::from);
            let dist = self.players[i].fall_distance - boost;
            if self.players[i].fall_distance > 0.0 {
                // `Entity.checkFallDamage`: `HIT_GROUND` on the block that supports the player.
                let p = &self.players[i];
                let (uuid, at) = (p.profile.uuid, [p.position.x, p.position.y, p.position.z]);
                let below = self
                    .block_at(super::sculk::vibration::block_of([
                        at[0],
                        at[1] - 0.2,
                        at[2],
                    ]))
                    .unwrap_or_default();
                self.game_event(
                    super::sculk::GameEvent::HitGround,
                    at,
                    super::sculk::Source::entity_state(uuid, below),
                );
            }
            // `Player.causeFallDamage`: a fall of two blocks or more counts, unless the player may fly.
            let fell = self.players[i].fall_distance;
            if fell >= 2.0
                && !matches!(
                    self.players[i].game_mode,
                    GameMode::Creative | GameMode::Spectator
                )
            {
                self.award_custom(i, "fall_one_cm", (fell * 100.0).round() as i32);
            }
            let safe = self
                .player_attribute_value(i, "safe_fall_distance")
                .unwrap_or(SAFE_FALL_DISTANCE);
            let multiplier = self
                .player_attribute_value(i, "fall_damage_multiplier")
                .unwrap_or(1.0);
            // PointedDripstoneBlock.fallOn: a stalagmite tip adds 2.5 blocks and doubles the damage.
            let on = self.player_pos_below(i);
            let stalagmite = self
                .block_at(on)
                .is_some_and(super::hazards::is_stalagmite_tip);
            let (dist, multiplier) = if stalagmite {
                (dist + 2.5, multiplier * 2.0)
            } else {
                (dist, multiplier)
            };
            if self.players[i].fall_distance > 0.0 {
                self.land_on_block(i, self.players[i].fall_distance);
            }
            let dmg = fall_damage_for(dist, safe, multiplier);
            if dmg > 0.0 {
                let cause = if stalagmite {
                    DamageCause::Stalagmite
                } else {
                    DamageCause::Fall
                };
                self.damage_player(i, cause, dmg);
            }
            self.reset_fall_distance(i);
        }
    }

    /// Runs the full damage pipeline for player `i`: game mode -> armor -> `PlayerDamage` event ->
    /// invulnerability window -> health -> `EntityStatus::Hurt` -> exhaustion -> death.
    ///
    /// Returns `true` if damage was actually applied.
    pub(super) fn damage_player(&mut self, i: usize, cause: DamageCause, raw_amount: f32) -> bool {
        if !raw_amount.is_finite() || raw_amount <= 0.0 {
            return false;
        }
        let p = &self.players[i];
        if p.dead || p.closing {
            return false;
        }
        if matches!(p.game_mode, GameMode::Creative | GameMode::Spectator)
            && !hurts_invulnerable(cause)
        {
            return false;
        }
        if !self.cause_enabled_by_rules(cause) {
            return false;
        }
        // Fire Resistance blocks every burning damage (`#is_fire`).
        if matches!(
            cause,
            DamageCause::Fire | DamageCause::OnFire | DamageCause::Lava | DamageCause::HotFloor
        ) && super::effects::level(&p.effects, super::effects::ids::FIRE_RESISTANCE).is_some()
        {
            return false;
        }

        let reduced = if bypasses_armor(cause) {
            raw_amount
        } else {
            let (armor, toughness, _) = armor_totals(p);
            apply_armor(raw_amount, armor, toughness)
        };
        let reduced = super::enchant_effects::after_protection(
            reduced,
            super::enchant_effects::protection_points(p, cause),
        );
        // Resistance (`getDamageAfterMagicAbsorb`) does not apply to the void, `/kill`
        // and starvation.
        let before_resistance = reduced;
        let reduced = if matches!(
            cause,
            DamageCause::Void | DamageCause::Kill | DamageCause::Starvation
        ) {
            reduced
        } else {
            reduced * super::effects::resistance_factor(&p.effects)
        };
        let resisted = before_resistance - reduced;

        let uuid = p.profile.uuid;
        let mut event = Event::PlayerDamage {
            player: uuid,
            cause,
            amount: reduced,
            cancelled: false,
        };
        self.fire(&mut event);
        let Event::PlayerDamage {
            amount, cancelled, ..
        } = event
        else {
            return false;
        };
        if cancelled || !amount.is_finite() || amount <= 0.0 {
            return false;
        }

        // Re-validate after the event.
        let Some(i) = self.player_index(uuid) else {
            return false;
        };
        let p = &self.players[i];
        if p.dead || p.closing {
            return false;
        }
        if matches!(p.game_mode, GameMode::Creative | GameMode::Spectator)
            && !hurts_invulnerable(cause)
        {
            return false;
        }

        // `ServerPlayer.hurtServer`: the parrots on the shoulders fly off.
        self.remove_shoulder_entities(i);

        // Invulnerability window.
        let (effective, took_full) =
            if !bypasses_invuln(cause) && self.players[i].invuln_ticks > INVULN_ACTIVE_THRESHOLD {
                if amount <= self.players[i].last_hurt {
                    return false;
                }
                let diff = amount - self.players[i].last_hurt;
                self.players[i].last_hurt = amount;
                (diff, false)
            } else {
                self.players[i].last_hurt = amount;
                self.players[i].invuln_ticks = INVULN_TICKS;
                (amount, true)
            };

        // Absorption hearts take the damage first.
        let absorbed = effective.min(self.players[i].absorption);
        self.players[i].absorption -= absorbed;
        let effective = effective - absorbed;
        let health_before = self.players[i].health;
        if resisted > 0.0 {
            self.award_custom(i, "damage_resisted", super::stats::tenths(resisted));
        }
        if absorbed > 0.0 {
            self.award_custom(i, "damage_absorbed", super::stats::tenths(absorbed));
        }
        // `LivingEntity.hurtArmor`: the damage that reached the wearer (before armor) wears
        // every piece of armor, unless the damage bypasses armor.
        if !bypasses_armor(cause) {
            let wear_basis = if amount > 0.0 {
                raw_amount * (took_full_share(effective + absorbed, amount))
            } else {
                raw_amount
            };
            self.wear_armor(i, wear_basis, cause);
        }
        self.players[i].health = (self.players[i].health - effective).max(0.0);
        if effective != 0.0 {
            self.award_custom(i, "damage_taken", super::stats::tenths(effective));
        }
        if effective + absorbed > 0.0 {
            self.effects_hurt(super::effects::Target::Player(i));
        }
        if let DamageCause::Attack { attacker }
        | DamageCause::Projectile {
            shooter: Some(attacker),
        } = cause
        {
            let dealt = health_before - self.players[i].health;
            if absorbed > 0.0 {
                self.award_stat_to(
                    attacker,
                    super::stats::StatType::Custom,
                    "damage_dealt_absorbed",
                    super::stats::tenths(absorbed),
                );
            }
            // `Player.attack` counts the damage of melee hits only.
            if matches!(cause, DamageCause::Attack { .. }) {
                self.award_stat_to(
                    attacker,
                    super::stats::StatType::Custom,
                    "damage_dealt",
                    super::stats::tenths(dealt),
                );
            }
        }
        if let DamageCause::Attack { attacker } = cause {
            let killed = self.players[i].health <= 0.0;
            self.trigger_mob_attack(i, attacker, raw_amount, effective + absorbed, killed);
        }
        let exh = damage_exhaustion(cause);
        if exh > 0.0 {
            self.add_exhaustion_because(i, exh, "DAMAGED");
        }
        self.sync_health(i);
        if effective > 0.0 {
            self.combat_record(i, cause);
        }

        if took_full {
            self.send_entity_status(i, EntityStatus::Hurt, true);
            self.send_damage_event(i, cause);
        }
        {
            let p = &self.players[i];
            let (uuid, at) = (p.profile.uuid, [p.position.x, p.position.y, p.position.z]);
            self.game_event(
                super::sculk::GameEvent::EntityDamage,
                at,
                super::sculk::Source::entity(uuid),
            );
        }

        if self.players[i].health <= 0.0 {
            // `checkTotemDeathProtection`: not for damage that bypasses invulnerability.
            if hurts_invulnerable(cause) || !self.try_player_totem(i) {
                self.die(i, cause, true);
            }
        }
        true
    }

    /// The damage game rules (all_damage, drowning_damage, ire_damage, pvp).
    fn cause_enabled_by_rules(&self, cause: DamageCause) -> bool {
        match cause {
            DamageCause::Fall => self.rule(composter_world::gamerules::Rule::FallDamage),
            DamageCause::Drowning => self.rule(composter_world::gamerules::Rule::DrowningDamage),
            DamageCause::Freeze => self.rule(composter_world::gamerules::Rule::FreezeDamage),
            DamageCause::Fire | DamageCause::OnFire | DamageCause::Lava | DamageCause::HotFloor => {
                self.rule(composter_world::gamerules::Rule::FireDamage)
            }
            DamageCause::Attack { .. } => self.rule(composter_world::gamerules::Rule::Pvp),
            DamageCause::Projectile {
                shooter: Some(shooter),
            } if self.player_index(shooter).is_some() => self.rule(composter_world::gamerules::Rule::Pvp),
            _ => true,
        }
    }

    /// Deals fatal `DamageCause::Kill` (used by the `/kill` command).
    pub(super) fn kill_player(&mut self, i: usize) -> bool {
        self.damage_player(i, DamageCause::Kill, f32::MAX)
    }

    /// Sends `ViewUpdate::EntityStatus` to observers of player `i`, and optionally to player `i`.
    pub(super) fn send_entity_status(
        &mut self,
        i: usize,
        status: EntityStatus,
        include_self: bool,
    ) {
        let entity_id = self.players[i].entity_id;
        if include_self {
            self.players[i].send(ViewUpdate::EntityStatus { entity_id, status });
        }
        for (n, observer) in self.players.iter_mut().enumerate() {
            if n != i && observer.visible.contains(&entity_id) {
                observer.send(ViewUpdate::EntityStatus { entity_id, status });
            }
        }
    }

    fn default_death_message(&self, i: usize, cause: DamageCause) -> String {
        let name = &self.players[i].profile.name;
        match cause {
            DamageCause::Fall | DamageCause::EnderPearl => format!("{name} fell from a high place"),
            DamageCause::Void => format!("{name} fell out of the world"),
            DamageCause::Starvation => format!("{name} starved to death"),
            DamageCause::Drowning => format!("{name} drowned"),
            DamageCause::Lava => format!("{name} tried to swim in lava"),
            DamageCause::Attack { attacker } => match self.player_index(attacker) {
                Some(ai) => format!("{name} was slain by {}", self.players[ai].profile.name),
                None => format!("{name} was slain"),
            },
            DamageCause::Fire => format!("{name} went up in flames"),
            DamageCause::OnFire => format!("{name} burned to death"),
            DamageCause::Explosion => format!("{name} blew up"),
            DamageCause::Lightning => format!("{name} was struck by lightning"),
            DamageCause::Projectile { shooter } => match shooter.and_then(|s| self.player_index(s))
            {
                Some(ai) => format!("{name} was shot by {}", self.players[ai].profile.name),
                None => format!("{name} was shot"),
            },
            DamageCause::Magic => format!("{name} was killed by magic"),
            DamageCause::Wither => format!("{name} withered away"),
            DamageCause::Border => format!("{name} left the confines of this world"),
            DamageCause::FallingBlock => format!("{name} was squashed by a falling block"),
            DamageCause::Cramming => format!("{name} was squished too much"),
            DamageCause::Freeze => format!("{name} froze to death"),
            DamageCause::SonicBoom { .. } => {
                format!("{name} was obliterated by a sonically-charged shriek")
            }
            DamageCause::Cactus => format!("{name} was pricked to death"),
            DamageCause::SweetBerryBush => {
                format!("{name} was poked to death by a sweet berry bush")
            }
            DamageCause::HotFloor => format!("{name} discovered the floor was lava"),
            DamageCause::Stalagmite => format!("{name} was impaled on a stalagmite"),
            DamageCause::FallingStalactite => format!("{name} was spiked by a falling stalactite"),
            DamageCause::Kill | DamageCause::Custom | DamageCause::Generic => {
                format!("{name} died")
            }
        }
    }

    /// Kills player `i`: closes windows, fires `PlayerDeath` (unless called via `CoreApi`),
    /// drops or keeps items, sends `Health(0)` then `Died`, broadcasts message, and notifies
    /// observers with `EntityStatus::Death`.
    fn die(&mut self, i: usize, cause: DamageCause, fire_event: bool) {
        if self.players[i].dead {
            return;
        }
        let uuid = self.players[i].profile.uuid;
        let dying = self.players[i].profile.name.clone();
        self.score_event(&dying, "deathCount");
        self.stats_for_player_death(i, cause);
        let default_msg = self.default_death_message(i, cause);

        self.remove_shoulder_entities(i);
        {
            let p = &mut self.players[i];
            p.dead = true;
            p.health = 0.0;
            p.fall_distance = 0.0;
            p.eating = None;
            p.sneaking = false;
            p.sprinting = false;
            p.gliding = false;
            p.glide_ticks = 0;
            p.invuln_ticks = 0;
            p.last_hurt = 0.0;
            p.fire_ticks = 0;
        }
        let died_at = self.players[i].position;
        self.forgive_dead_player(died_at, uuid);
        self.effects_removed_by_death(super::effects::Target::Player(i));
        self.drop_player_effects(i);

        self.clear_dig_overlay(i);
        if self.players[i].window.is_some() {
            self.close_window(i);
        }

        let Some(_i) = self.player_index(uuid) else {
            return;
        };

        let (message, keep_inventory) = if fire_event {
            let mut event = Event::PlayerDeath {
                player: uuid,
                message: Some(default_msg.clone()),
                keep_inventory: false,
            };
            self.fire(&mut event);
            match event {
                Event::PlayerDeath {
                    message,
                    keep_inventory,
                    ..
                } => (message, keep_inventory),
                _ => (Some(default_msg.clone()), false),
            }
        } else {
            (Some(default_msg.clone()), false)
        };

        let Some(i) = self.player_index(uuid) else {
            return;
        };

        let keep_inventory = keep_inventory || self.rule(composter_world::gamerules::Rule::KeepInventory);
        self.players[i].keep_xp = keep_inventory;
        if keep_inventory {
            self.return_transient_items(i);
            self.flush_slots(i);
        } else {
            self.drop_all_items_on_death(i, fire_event);
            self.drop_death_experience(i);
        }

        // Ensure `Health` (0) precedes `Died`.
        self.sync_health(i);
        // `show_death_messages`: off, the death screen shows no message either.
        let message = message.filter(|_| self.rule(composter_world::gamerules::Rule::ShowDeathMessages));
        let screen_msg = message.clone().unwrap_or_default();
        self.players[i].send(ViewUpdate::Died {
            message: screen_msg,
        });
        self.combat_end_if_dead(i);
        self.send_entity_status(i, EntityStatus::Death, false);
        {
            let p = &self.players[i];
            let (uuid, at) = (p.profile.uuid, [p.position.x, p.position.y, p.position.z]);
            self.game_event(
                super::sculk::GameEvent::EntityDie,
                at,
                super::sculk::Source::entity(uuid),
            );
        }
        if let Some(msg) = message {
            self.broadcast(ViewUpdate::SystemMessage(msg));
        }
    }

    /// Empties inventory, cursor and crafting grid and drops every stack into the world.
    fn drop_all_items_on_death(&mut self, i: usize, fire_event: bool) {
        let mut drops: Vec<ItemStack> = Vec::new();
        {
            let p = &mut self.players[i];
            // Curse of Vanishing destroys the item instead of dropping it.
            for slot in 0..INVENTORY_SLOTS {
                if let Some(stack) = p.inventory[usize::from(slot)].clone() {
                    if !super::enchant_effects::vanishes(&stack) {
                        drops.push(stack);
                    }
                    p.put_slot(Slot::Inventory(slot), None);
                }
            }
            if let Some(stack) = p.cursor.clone() {
                if !super::enchant_effects::vanishes(&stack) {
                    drops.push(stack);
                }
                p.put_slot(Slot::Cursor, None);
            }
            for n in 0..p.grid_slots() {
                if let Some(stack) = p.craft[usize::from(n)].clone() {
                    if !super::enchant_effects::vanishes(&stack) {
                        drops.push(stack);
                    }
                    p.put_slot(Slot::Craft(n), None);
                }
            }
        }
        self.flush_slots(i);

        let origin = Position {
            x: self.players[i].position.x,
            y: self.players[i].position.y + super::mining::eye_height(self.players[i].sneaking)
                - 0.3,
            z: self.players[i].position.z,
        };
        for stack in drops {
            let pow = f64::from(self.rng.next_f32()) * 0.5;
            let dir = f64::from(self.rng.next_f32()) * std::f64::consts::TAU;
            let velocity = Velocity {
                x: -dir.sin() * pow,
                y: 0.2,
                z: dir.cos() * pow,
            };
            let mut pos = origin;
            if fire_event {
                let mut event = Event::ItemSpawn {
                    stack: stack.clone(),
                    position: pos,
                    cancelled: false,
                };
                self.fire(&mut event);
                let Event::ItemSpawn {
                    position: moved,
                    cancelled,
                    ..
                } = event
                else {
                    continue;
                };
                if cancelled {
                    continue;
                }
                if moved.x.is_finite() && moved.y.is_finite() && moved.z.is_finite() {
                    pos = moved;
                }
            }
            self.spawn_item_raw(pos, stack, velocity, DEATH_DROP_DELAY);
        }
    }

    /// `ClientAction::Respawn`: only when dead. Fires `PlayerRespawn`, resets health/food/state,
    /// sends `Respawn` + `Health`, re-centres chunks, and forces a fresh spawn for observers.
    pub(super) fn respawn(&mut self, i: usize) {
        let p = &self.players[i];
        if !p.dead || p.closing {
            return;
        }
        let uuid = p.profile.uuid;
        let died_in = p.dim;
        let spot = self.respawn_target(i, true);
        self.enter(died_in);
        let mut event = Event::PlayerRespawn {
            player: uuid,
            position: spot.position,
            dimension: spot.dim,
            bed_spawn: spot.kind == Some(super::respawn::SpawnKind::Bed),
            anchor_spawn: spot.kind == Some(super::respawn::SpawnKind::Anchor),
        };
        self.fire(&mut event);
        let (target, target_dim) = match event {
            Event::PlayerRespawn {
                position,
                dimension,
                ..
            } if position.x.is_finite() && position.y.is_finite() && position.z.is_finite() => {
                (clamp_position(position), dimension)
            }
            _ => (spot.position, spot.dim),
        };

        // Re-validate after the event.
        let Some(i) = self.player_index(uuid) else {
            return;
        };
        if !self.players[i].dead || self.players[i].closing {
            return;
        }

        self.drop_player_effects(i);
        self.stop_sleeping(i, false);
        let rotation = spot.rotation;
        let entity_id = {
            let p = &mut self.players[i];
            p.dead = false;
            p.health = super::effects::max_health_of(p);
            p.food = MAX_FOOD;
            p.saturation = 5.0;
            p.exhaustion = 0.0;
            p.food_tick_timer = 0;
            p.air_supply = MAX_AIR_SUPPLY;
            p.ticks_frozen = 0;
            p.frozen_synced = 0;
            p.freeze_age = 0;
            p.invuln_ticks = 0;
            p.last_hurt = 0.0;
            p.fall_distance = 0.0;
            p.attack_ticks = READY_ATTACK_TICKS;
            p.eating = None;
            p.sneaking = false;
            p.sprinting = false;
            p.position = target;
            p.supporting_block = None;
            p.rotation = rotation;
            p.on_ground = true;
            p.move_origin = target;
            p.synced = p.state();
            p.flags_synced = Default::default();
            p.swimming = false;
            p.gliding = false;
            p.glide_ticks = 0;
            p.fire_ticks = 0;
            p.fire_synced = false;
            p.entity_id
        };

        // Despawn from all observers so `sync_entities` sends a fresh spawn.
        for (n, observer) in self.players.iter_mut().enumerate() {
            if n != i && observer.visible.remove(&entity_id) {
                observer.send(ViewUpdate::EntityDespawn(vec![entity_id]));
            }
        }

        // A Nether anchor (or a non-Overworld default spawn) can revive us
        // in the same level. Do not request a spurious dimension-change ACK.
        let elsewhere = self.players[i].dim != target_dim;
        if elsewhere {
            self.change_dimension(i, target_dim, target, rotation, false);
        } else {
            let (spawn_dimension, spawn) = self.effective_world_spawn();
            self.players[i].send(ViewUpdate::Respawn {
                position: target,
                rotation,
                spawn_dimension,
                spawn: (spawn.x.floor() as i32, spawn.y.floor() as i32, spawn.z.floor() as i32),
                spawn_rotation: self.world.spawn_rotation,
            });
        }
        // The client starts with an empty bar after a respawn; a player that kept its
        // inventory keeps its experience.
        if self.players[i].keep_xp {
            let p = &mut self.players[i];
            p.xp_dirty |= p.xp.level != 0 || p.xp.progress != 0.0 || p.xp.total != 0;
            if p.xp.score != 0 {
                p.score_synced = -1;
            }
        } else {
            self.reset_experience_after_death(i);
        }
        self.players[i].keep_xp = false;
        self.sync_experience(i);
        // The client starts with default attributes after a respawn.
        self.resend_player_attributes(i);
        let player = &mut self.players[i];
        player.send(ViewUpdate::AirSupply {
            ticks: MAX_AIR_SUPPLY,
            max_ticks: MAX_AIR_SUPPLY,
        });
        player.send(ViewUpdate::EntitySkinParts {
            entity_id,
            parts: player.profile.skin_parts,
        });
        // Java's Respawn packet discards the client's ClientLevel (all chunks and entities).
        // Reset the player's view tracking so chunks and visible entities are cleanly re-sent.
        if !elsewhere {
            let p = &mut self.players[i];
            p.visible.clear();
            p.center = None;
            for pos in p.sent_chunks.drain().chain(p.pending_chunks.drain(..)) {
                self.chunks.release(pos);
            }
            p.view_dirty = true;
        }
        self.sync_health(i);
        self.update_view_if_dirty(i);
        if spot.missing {
            self.players[i].send(ViewUpdate::NoRespawnBlock);
        }
        self.hardcore_respawned(i);
    }

    /// `ServerPlayer.teleport` leaving the End: the player has won the game. The first time
    /// the client rolls the credits; either way it answers with a respawn request.
    pub(super) fn win_game(&mut self, i: usize) {
        let p = &mut self.players[i];
        if p.won_game || p.dead || p.closing {
            return;
        }
        p.won_game = true;
        let credits = !p.seen_credits;
        p.seen_credits = true;
        p.send(ViewUpdate::WinGame { credits });
    }

    /// The client finished the credits (`PERFORM_RESPAWN` of a player that won): it returns to
    /// its respawn point with everything it has (`PlayerList.respawn` keeping all data).
    pub(super) fn finish_win_game(&mut self, i: usize) {
        if !self.players[i].won_game || self.players[i].dead || self.players[i].closing {
            return;
        }
        self.players[i].won_game = false;
        let died_in = self.players[i].dim;
        let spot = self.respawn_target(i, false);
        self.enter(died_in);
        self.change_dimension(i, spot.dim, spot.position, spot.rotation, true);
        if spot.missing {
            self.players[i].send(ViewUpdate::NoRespawnBlock);
        }
    }

    // ---- CoreApi helpers (no events) ----

    /// `CoreApi::set_health`: clamps to `0.0..=max health`; `0` kills the player without events.
    pub(super) fn api_set_health(&mut self, i: usize, health: f32) -> bool {
        if !health.is_finite() || self.players[i].dead {
            return false;
        }
        let clamped = health.clamp(0.0, self.max_health(i));
        self.players[i].health = clamped;
        self.sync_health(i);
        if clamped <= 0.0 {
            self.die(i, DamageCause::Custom, false);
        }
        true
    }

    /// `CoreApi::damage`: `DamageCause::Custom`, ignoring armor and invulnerability time; no events.
    pub(super) fn api_damage(&mut self, i: usize, amount: f32) -> bool {
        if !amount.is_finite() || amount < 0.0 {
            return false;
        }
        let p = &self.players[i];
        if p.dead || matches!(p.game_mode, GameMode::Creative | GameMode::Spectator) {
            return false;
        }
        if amount == 0.0 {
            return true;
        }
        self.players[i].health = (self.players[i].health - amount).max(0.0);
        self.sync_health(i);
        self.send_entity_status(i, EntityStatus::Hurt, true);
        self.send_damage_event(i, DamageCause::Custom);
        if self.players[i].health <= 0.0 && !self.try_player_totem(i) {
            self.die(i, DamageCause::Custom, false);
        }
        true
    }
}

/// `CombatTracker`: whether the player is fighting a living entity (`in_combat`), took damage
/// since the last recheck, and the ticks of the last damage and of the combat start.
#[derive(Default, Clone, Copy)]
pub(super) struct Combat {
    in_combat: bool,
    taking_damage: bool,
    last_damage: i64,
    start: i64,
}

impl Game {
    /// `CombatTracker.recordDamage`: damage from a living entity starts a combat (the client is told
    /// with `player_combat_enter`).
    fn combat_record(&mut self, i: usize, cause: DamageCause) {
        let living = match cause {
            DamageCause::Attack { .. } => true,
            DamageCause::Projectile { shooter } => shooter.is_some(),
            _ => false,
        };
        let now = self.ticks as i64;
        let c = &mut self.players[i].combat;
        c.last_damage = now;
        c.taking_damage = true;
        if living && !c.in_combat {
            c.in_combat = true;
            c.start = now;
            self.players[i].send(ViewUpdate::CombatEnter);
        }
    }

    /// `CombatTracker.recheckStatus` (every 20 ticks): the combat ends 300 ticks after the last
    /// damage, a damage without combat is forgotten after 100.
    pub(super) fn combat_recheck(&mut self, i: usize) {
        let now = self.ticks as i64;
        let c = self.players[i].combat;
        let timeout = if c.in_combat { 300 } else { 100 };
        if c.taking_damage && now - c.last_damage > timeout {
            self.combat_leave(i, now);
        }
    }

    /// `CombatTracker.recheckStatus` of a dead player: the combat ends after the death screen.
    fn combat_end_if_dead(&mut self, i: usize) {
        if self.players[i].combat.taking_damage {
            let now = self.ticks as i64;
            self.combat_leave(i, now);
        }
    }

    fn combat_leave(&mut self, i: usize, now: i64) {
        let c = &mut self.players[i].combat;
        let was = c.in_combat;
        let duration = (now - c.start).clamp(0, i64::from(i32::MAX)) as i32;
        c.taking_damage = false;
        c.in_combat = false;
        if was {
            self.players[i].send(ViewUpdate::CombatEnd { duration });
        }
    }
}

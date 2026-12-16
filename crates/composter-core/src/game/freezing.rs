//! Powder snow freezing: `Entity.DATA_TICKS_FROZEN` (`ticksFrozen`).
//!
//! Vanilla 26.3 (`PowderSnowBlock.entityInside`, `InsideBlockEffectType.FREEZE`,
//! `LivingEntity.baseTick`):
//!
//! * An entity whose box overlaps a powder snow cell and that [`can freeze`](Game::player_can_freeze)
//!   gains one frozen tick per tick up to 140 (`getTicksRequiredToFreeze`); otherwise it thaws
//!   by 2 per tick. Powder snow also puts out a burning entity (and a burning entity destroys
//!   the block when `mob_griefing` allows it or the entity is a player).
//! * Every 40 ticks of the entity's age a fully frozen entity that can freeze takes 1 `freeze`
//!   damage (5 for `#freeze_hurts_extra_types`: strider, blaze, magma cube). The damage bypasses
//!   armor; for players the `freeze_damage` rule gates it (`Player.isInvulnerableTo`).
//! * `#freeze_immune_entity_types` (stray, polar bear, snow golem, wither), spectators and
//!   anyone wearing `#freeze_immune_wearables` (every leather armor piece) cannot freeze.
//! * While frozen on a non-air block the entity is slowed by `-0.05 * percent frozen` of its
//!   movement speed (`minecraft:powder_snow` modifier); players get it as an attribute
//!   modifier (Java), ground mobs use it in their walking acceleration.
//!
//! The ticks are saved as `TicksFrozen` (only when above 0) and sent as entity data to Java
//! clients (the player's own screen overlay and observers). Ordinary movement uses
//! entity-specific powder support and the high-fall surface. Player locomotion
//! remains client driven; mob travel applies the in-block multiplier. Non-living
//! entities (items and vehicles) also accumulate `TicksFrozen` in powder snow,
//! landing from 4+ blocks plays small/big fall sounds, and moving inside powder
//! snow emits `minecraft:snowflake` particles. Bedrock frozen-tick metadata is
//! not yet modelled.

use composter_data::{blocks, items, tags};
use composter_world::{BlockPos, BlockState};

use super::Game;
use super::blocks::ContainerFate;
use super::items::player_box;
use super::mobs::Mob;
use super::phys::Bx;
use crate::extension::DamageCause;
use crate::session::{FEET_SLOT, GameMode, Position, ViewUpdate};

/// `Entity.BASE_TICKS_REQUIRED_TO_FREEZE`.
pub(super) const TICKS_REQUIRED_TO_FREEZE: i32 = 140;
/// `Entity.FREEZE_HURT_FREQUENCY`.
const FREEZE_HURT_FREQUENCY: u32 = 40;
/// Damage of one freeze hit.
const FREEZE_DAMAGE: f32 = 1.0;
/// Multiplier for `#freeze_hurts_extra_types`.
const EXTRA_TYPE_MULTIPLIER: f32 = 5.0;
const POWDER_SNOW: &str = "minecraft:powder_snow";
const FREEZE_IMMUNE_WEARABLES: &str = "minecraft:freeze_immune_wearables";

/// `PowderSnowBlock.getCollisionShape`. A high fall takes precedence over
/// boots and crouching. Ordinary support is only from above, never a solid
/// wall around an entity already inside the powder.
#[derive(Clone, Copy)]
pub(super) struct PowderSurface {
    snow: BlockState,
    feet: f64,
    falling: bool,
}

impl PowderSurface {
    fn new(feet: f64, fall: f64, walks: bool) -> Option<Self> {
        if !walks && fall <= 2.5 {
            return None;
        }
        Some(Self {
            snow: blocks::default_state(POWDER_SNOW)?,
            feet,
            falling: fall > 2.5,
        })
    }

    pub(super) fn height(self, pos: BlockPos, state: BlockState) -> Option<f64> {
        if state != self.snow {
            return None;
        }
        if self.falling {
            return Some(f64::from(0.9_f32));
        }
        (self.feet > f64::from(pos.y) + 1.0 - f64::from(1e-5_f32)).then_some(1.0)
    }
}

/// `#minecraft:freeze_immune_entity_types`.
fn freeze_immune_type(name: &str) -> bool {
    matches!(
        name,
        "minecraft:stray" | "minecraft:polar_bear" | "minecraft:snow_golem" | "minecraft:wither"
    )
}

/// `Entity.canFreeze` for non-living entities (items, vehicles, etc.).
pub(super) fn entity_can_freeze(name: &str) -> bool {
    !freeze_immune_type(name)
}

fn extra_ticks_frozen(common: &composter_world::EntityCommon) -> i32 {
    match common.extra.get("TicksFrozen") {
        Some(composter_nbt::Tag::Int(n)) => *n,
        _ => 0,
    }
}

fn set_extra_ticks_frozen(common: &mut composter_world::EntityCommon, ticks: i32) {
    if ticks > 0 {
        common.extra.insert("TicksFrozen", composter_nbt::Tag::Int(ticks));
    } else {
        common.extra.0.remove("TicksFrozen");
    }
}

/// `#minecraft:freeze_hurts_extra_types`.
fn freeze_hurts_extra(name: &str) -> bool {
    matches!(
        name,
        "minecraft:strider" | "minecraft:blaze" | "minecraft:magma_cube"
    )
}

/// `Entity.getPercentFrozen`.
fn percent_frozen(ticks: i32) -> f32 {
    ticks.min(TICKS_REQUIRED_TO_FREEZE) as f32 / TICKS_REQUIRED_TO_FREEZE as f32
}

/// The next frozen-tick count: `+1` (up to 140) while freezing, else thawing by 2.
pub(super) fn next_ticks_frozen(ticks: i32, freezing: bool) -> i32 {
    if freezing {
        TICKS_REQUIRED_TO_FREEZE.min(ticks + 1)
    } else {
        (ticks - 2).max(0)
    }
}

impl Mob {
    /// 26.3 data/minecraft/tags/entity_type/powder_snow_walkable_mobs.json.
    /// This tag gives support, not immunity when already in the block.
    pub(in crate::game) fn powder_surface(&self) -> Option<PowderSurface> {
        let walks = matches!(
            self.name(),
            "minecraft:rabbit" | "minecraft:endermite" | "minecraft:silverfish" | "minecraft:fox"
        ) || self.equipment("feet") == Some("minecraft:leather_boots");
        PowderSurface::new(self.position.y, self.ai.fall_distance, walks)
    }

    /// `LivingEntity.canFreeze` for a mob: not immune by type and no leather armor on.
    pub(in crate::game) fn can_freeze(&self) -> bool {
        !freeze_immune_type(self.name())
            && !["feet", "legs", "chest", "head", "body"].iter().any(|slot| {
                self.equipment(slot)
                    .and_then(items::id)
                    .is_some_and(|item| tags::item_has_tag(item, FREEZE_IMMUNE_WEARABLES))
            })
    }
}

impl Game {
    pub(super) fn player_powder_surface(&self, i: usize) -> Option<PowderSurface> {
        let p = &self.players[i];
        if p.game_mode == GameMode::Spectator {
            return None;
        }
        let walks = !p.sneaking
            && p.inventory[usize::from(FEET_SLOT)]
                .as_ref()
                .and_then(|s| items::name(s.item))
                == Some("minecraft:leather_boots");
        PowderSurface::new(p.position.y, p.fall_distance, walks)
    }

    /// `entityInside` sets stuck speed only for the cell containing the feet,
    /// whereas partial bounding-box contact is sufficient to start freezing.
    pub(super) fn feet_in_powder(&self, at: Position) -> bool {
        let pos = BlockPos::new(
            at.x.floor() as i32,
            at.y.floor() as i32,
            at.z.floor() as i32,
        );
        self.block_at(pos).and_then(blocks::name) == Some(POWDER_SNOW)
    }

    /// The frost modifier is transient: never overwrite a saved base speed
    /// or scale externally applied velocities such as knockback.
    pub(super) fn frosted_speed(&self, mob: &Mob) -> f32 {
        let base = mob.attributes.speed;
        if mob.ticks_frozen <= 0 {
            return base;
        }
        let at = mob.position;
        let below = BlockPos::new(
            at.x.floor() as i32,
            (at.y - 0.2).floor() as i32,
            at.z.floor() as i32,
        );
        if self.block_at(below).is_none_or(|s| s == BlockState::AIR) {
            return base;
        }
        (base - 0.05_f32 * percent_frozen(mob.ticks_frozen)).max(0.0)
    }

    /// `LivingEntity.canFreeze` for player `i`: not a spectator and no leather armor piece.
    pub(super) fn player_can_freeze(&self, i: usize) -> bool {
        let p = &self.players[i];
        p.game_mode != GameMode::Spectator
            && !p.inventory[36..40].iter().flatten().any(|stack| {
                tags::item_has_tag(stack.item, FREEZE_IMMUNE_WEARABLES)
            })
    }

    /// The first powder snow cell `bx` overlaps (the shrink of `checkInsideBlocks`).
    pub(super) fn powder_snow_in(&self, bx: &Bx) -> Option<BlockPos> {
        let shrink = 1.0e-5;
        let lo = |a: usize| (bx.min[a] + shrink).floor() as i32;
        let hi = |a: usize| (bx.max[a] - shrink).floor() as i32;
        for y in lo(1)..=hi(1) {
            for z in lo(2)..=hi(2) {
                for x in lo(0)..=hi(0) {
                    let pos = BlockPos::new(x, y, z);
                    if self.block_at(pos).and_then(blocks::name) == Some(POWDER_SNOW) {
                        return Some(pos);
                    }
                }
            }
        }
        None
    }

    /// `PowderSnowBlock.entityInside`'s first effect: a burning entity breaks the block (no
    /// drops) when `mob_griefing` is on or the entity is a player.
    fn powder_snow_burns_away(&mut self, pos: BlockPos, player: Option<usize>) {
        // `Entity.mayInteract`: a player is stopped by spawn protection.
        if player.is_some_and(|i| self.protected_spawn(i, pos)) {
            return;
        }
        if player.is_some() || self.rule(composter_world::gamerules::Rule::MobGriefing) {
            self.apply_block_changes(&[(pos, BlockState::AIR)], ContainerFate::Discard);
        }
    }

    /// The `minecraft:powder_snow` movement speed modifier of player `i` (`tryAddFrost`):
    /// `-0.05 * percent frozen` while frozen and standing on a non-air block, else 0.
    pub(super) fn frost_speed_amount(&self, i: usize) -> f64 {
        let p = &self.players[i];
        if p.ticks_frozen <= 0 {
            return 0.0;
        }
        let below = BlockPos::new(
            p.position.x.floor() as i32,
            (p.position.y - 0.2).floor() as i32,
            p.position.z.floor() as i32,
        );
        if self.block_at(below).is_none_or(|s| s == BlockState::AIR) {
            return 0.0;
        }
        f64::from(-0.05_f32 * percent_frozen(p.ticks_frozen))
    }

    /// One tick of freezing for every player and mob.
    pub(super) fn tick_freezing(&mut self) {
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if !p.here || p.closing || p.dead {
                continue;
            }
            let (id, burning) = (p.entity_id, p.fire_ticks > 0);
            let cell = self.powder_snow_in(&player_box(p));
            let can = self.player_can_freeze(i);
            if let Some(pos) = cell
                && burning
            {
                self.powder_snow_burns_away(pos, Some(i));
            }
            let Some(p) = self.players.get_mut(i).filter(|p| p.entity_id == id) else {
                continue;
            };
            if cell.is_some() && p.fire_ticks > 0 {
                p.fire_ticks = 0;
            }
            p.freeze_age = p.freeze_age.wrapping_add(1);
            p.ticks_frozen = next_ticks_frozen(p.ticks_frozen, cell.is_some() && can);
            let hurt = p.freeze_age % FREEZE_HURT_FREQUENCY == 0
                && p.ticks_frozen >= TICKS_REQUIRED_TO_FREEZE
                && can;
            if hurt {
                self.damage_player(i, DamageCause::Freeze, FREEZE_DAMAGE);
            }
            self.sync_player_frozen(i);
        }
        let ids: Vec<i32> = self.mobs.keys().copied().collect();
        for id in ids {
            let Some(mob) = self.mobs.get(&id).filter(|m| m.alive()) else {
                continue;
            };
            if !self.chunks.is_loaded(mob.position.chunk()) {
                continue;
            }
            let cell = self.powder_snow_in(&mob.bbox());
            let can = mob.can_freeze();
            let extra = freeze_hurts_extra(mob.name());
            if let Some(pos) = cell
                && mob.ai.fire_ticks > 0
            {
                self.powder_snow_burns_away(pos, None);
            }
            let Some(mob) = self.mobs.get_mut(&id) else {
                continue;
            };
            if cell.is_some() {
                mob.ai.fire_ticks = 0;
            }
            mob.freeze_age = mob.freeze_age.wrapping_add(1);
            mob.ticks_frozen = next_ticks_frozen(mob.ticks_frozen, cell.is_some() && can);
            let hurt = mob.freeze_age % FREEZE_HURT_FREQUENCY == 0
                && mob.ticks_frozen >= TICKS_REQUIRED_TO_FREEZE
                && can;
            if hurt {
                let amount = if extra {
                    FREEZE_DAMAGE * EXTRA_TYPE_MULTIPLIER
                } else {
                    FREEZE_DAMAGE
                };
                self.mob_effect_damage(id, amount);
            }
        }
        self.tick_non_living_freezing();
    }

    /// `PowderSnowBlock.entityInside` + `InsideBlockEffectType.FREEZE` for non-living entities
    /// (items and vehicles): accumulates `TicksFrozen` up to 140, extinguishes fire (breaking the
    /// block when `mob_griefing` allows), and emits snowflake particles while moving.
    fn tick_non_living_freezing(&mut self) {
        let item_ids: Vec<i32> = self.items.keys().copied().collect();
        for id in item_ids {
            let Some(item) = self.items.get(&id) else {
                continue;
            };
            if !self.chunks.is_loaded(item.position.chunk()) {
                continue;
            }
            let Some(pos) = self.powder_snow_in(&item.bbox()) else {
                continue;
            };
            let (at, moving, burning) = (
                item.position,
                item.velocity.x != 0.0 || item.velocity.z != 0.0,
                item.common.fire > 0,
            );
            if moving {
                self.powder_snow_particle(pos, at);
            }
            if burning {
                self.powder_snow_burns_away(pos, None);
            }
            if let Some(item) = self.items.get_mut(&id) {
                if burning {
                    item.common.fire = 0;
                }
                if entity_can_freeze("minecraft:item") {
                    let next = TICKS_REQUIRED_TO_FREEZE.min(extra_ticks_frozen(&item.common) + 1);
                    set_extra_ticks_frozen(&mut item.common, next);
                }
            }
        }

        let vehicle_ids: Vec<i32> = self.vehicles.keys().copied().collect();
        for id in vehicle_ids {
            let Some(v) = self.vehicles.get(&id) else {
                continue;
            };
            if !self.chunks.is_loaded(v.position.chunk()) {
                continue;
            }
            let Some(pos) = self.powder_snow_in(&v.bbox()) else {
                continue;
            };
            let (at, moving, burning, kind_name) = (
                v.position,
                v.velocity.x != 0.0 || v.velocity.z != 0.0,
                v.common.fire > 0,
                v.name,
            );
            if moving {
                self.powder_snow_particle(pos, at);
            }
            if burning {
                self.powder_snow_burns_away(pos, None);
            }
            if let Some(v) = self.vehicles.get_mut(&id) {
                if burning {
                    v.common.fire = 0;
                }
                if entity_can_freeze(kind_name) {
                    let next = TICKS_REQUIRED_TO_FREEZE.min(extra_ticks_frozen(&v.common) + 1);
                    set_extra_ticks_frozen(&mut v.common, next);
                }
            }
        }
    }

    /// `PowderSnowBlock.fallOn`: plays small fall sound at 4..7 blocks and big fall sound at 7+.
    pub(super) fn powder_snow_fall_sound(
        &mut self,
        position: Position,
        fall_distance: f64,
        small: &str,
        big: &str,
    ) {
        if fall_distance < 4.0 {
            return;
        }
        let sound = if fall_distance < 7.0 { small } else { big };
        self.world_sound(sound, position, 1.0, 1.0);
    }

    /// `PowderSnowBlock.entityInside`: emits a `minecraft:snowflake` particle with 1/2 chance.
    pub(super) fn powder_snow_particle(&mut self, pos: BlockPos, at: Position) {
        if self.rng.below(2) != 0 {
            return;
        }
        let Some(particle) = composter_data::particles::find("snowflake") else {
            return;
        };
        let position = Position {
            x: at.x,
            y: f64::from(pos.y) + 1.0,
            z: at.z,
        };
        let chunk = position.chunk();
        for p in &mut self.players {
            if p.here && p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::Particle {
                    id: particle.id,
                    name: particle.name,
                    position,
                    delta: [0.0, 0.0, 0.0],
                    speed: 0.05,
                    count: 1,
                    force: false,
                    options: Vec::new(),
                });
            }
        }
    }

    /// Tells the player and its observers when the frozen ticks changed.
    fn sync_player_frozen(&mut self, i: usize) {
        let p = &mut self.players[i];
        if p.ticks_frozen == p.frozen_synced {
            return;
        }
        p.frozen_synced = p.ticks_frozen;
        let update = ViewUpdate::TicksFrozen {
            entity_id: p.entity_id,
            ticks: p.ticks_frozen,
        };
        let id = p.entity_id;
        p.send(update.clone());
        for observer in self.players.iter_mut() {
            if observer.visible.contains(&id) {
                observer.send(update.clone());
            }
        }
    }
}

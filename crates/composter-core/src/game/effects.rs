//! Mob effects (`MobEffectInstance`, `LivingEntity.tickEffects`) of players and mobs.
//!
//! Follows vanilla Java Edition 26.3:
//! - Adding an effect merges it into an existing one of the same kind
//!   ([`composter_world::EffectInstance::update`]): a stronger one replaces and hides the weaker, a
//!   longer one of the same level extends. Undead (the `undead` entity tag) ignore poison and
//!   regeneration and take damage from healing and heal from harming.
//! - Each tick an effect whose `shouldApplyEffectTickThisTick` holds acts (poison every
//!   `25 >> amplifier` ticks and never below 1 health, regeneration every `50 >> amplifier`,
//!   wither every `40 >> amplifier`, hunger exhaustion `0.005 * level` each tick, instant effects on
//!   their first tick); then the duration counts down. Infinite effects use the entity's age as
//!   the tick count.
//! - Absorption hearts (`4 * level`) absorb damage before health; health boost raises the
//!   maximum health by `4 * level`; resistance cuts damage by `20 %` per level; jump boost
//!   raises the safe fall distance by one block per level, slow falling resets the fall
//!   distance; water breathing, conduit power and the breath of the nautilus stop drowning.
//! - Speed, slowness, jump height, levitation, night vision, blindness, darkness and nausea are
//!   applied by the client from the synchronised effect (`Update Mob Effect` / Bedrock `MobEffect`);
//!   haste and mining fatigue change the mining speed, strength and weakness melee damage.
//!
//! Luck and unluck move the `luck` attribute (loot tables read it); weaving, oozing, wind charged
//! and infested act in `effect_triggers.rs`; conduit power, fire resistance and the omens have
//! their own handlers elsewhere.
//!
//! Dolphin's grace is given by dolphins (`mobs/dolphin.rs`) and applied by the client from the
//! synchronised effect. Stored only (no server effect modelled): glowing and invisibility beyond
//! the entity flag shown to observers (invisibility also hides the waypoint, `locator_bar.rs`).

use composter_data::alchemy;
use composter_world::EffectInstance;

use super::attributes::{ADD_MULTIPLIED_TOTAL, ADD_VALUE, AttrMod};
use super::{Game, Player};
use crate::extension::{DamageCause, EntityRef, Event};
use crate::session::{MAX_FOOD, ViewUpdate};

/// Protocol ids of the `minecraft:mob_effect` registry (checked against the generated table by
/// a test).
pub(super) mod ids {
    pub const SPEED: u8 = 0;
    pub const SLOWNESS: u8 = 1;
    pub const HASTE: u8 = 2;
    pub const MINING_FATIGUE: u8 = 3;
    pub const STRENGTH: u8 = 4;
    pub const INSTANT_HEALTH: u8 = 5;
    pub const INSTANT_DAMAGE: u8 = 6;
    pub const JUMP_BOOST: u8 = 7;
    pub const REGENERATION: u8 = 9;
    pub const RESISTANCE: u8 = 10;
    pub const FIRE_RESISTANCE: u8 = 11;
    pub const WATER_BREATHING: u8 = 12;
    pub const INVISIBILITY: u8 = 13;
    pub const BLINDNESS: u8 = 14;
    pub const HUNGER: u8 = 16;
    pub const WEAKNESS: u8 = 17;
    pub const POISON: u8 = 18;
    pub const WITHER: u8 = 19;
    pub const HEALTH_BOOST: u8 = 20;
    pub const ABSORPTION: u8 = 21;
    pub const SATURATION: u8 = 22;
    pub const GLOWING: u8 = 23;
    pub const LEVITATION: u8 = 24;
    pub const LUCK: u8 = 25;
    pub const UNLUCK: u8 = 26;
    pub const SLOW_FALLING: u8 = 27;
    pub const DOLPHINS_GRACE: u8 = 29;
    pub const CONDUIT_POWER: u8 = 28;
    pub const BAD_OMEN: u8 = 30;
    pub const HERO_OF_THE_VILLAGE: u8 = 31;
    pub const DARKNESS: u8 = 32;
    pub const TRIAL_OMEN: u8 = 33;
    pub const RAID_OMEN: u8 = 34;
    pub const BREATH_OF_THE_NAUTILUS: u8 = 39;
}

/// Who an effect is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Player(usize),
    Mob(i32),
}

/// `#minecraft:undead` (without the namespace).
pub(super) fn is_undead(entity: &str) -> bool {
    matches!(
        entity.strip_prefix("minecraft:").unwrap_or(entity),
        "skeleton"
            | "stray"
            | "wither_skeleton"
            | "skeleton_horse"
            | "bogged"
            | "parched"
            | "zombie_horse"
            | "camel_husk"
            | "zombie"
            | "zombie_villager"
            | "zombified_piglin"
            | "zoglin"
            | "drowned"
            | "husk"
            | "zombie_nautilus"
            | "wither"
            | "phantom"
    )
}

/// Level (`amplifier + 1`) of `effect` in the list.
pub(super) fn level(effects: &[EffectInstance], effect: u8) -> Option<u32> {
    effects
        .iter()
        .find(|e| e.effect == effect)
        .map(|e| u32::from(e.amplifier) + 1)
}

/// `20` plus `4` per level of health boost (`Attributes.MAX_HEALTH`).
#[cfg(test)]
pub(super) fn max_health_for(effects: &[EffectInstance]) -> f32 {
    20.0 + level(effects, ids::HEALTH_BOOST).map_or(0.0, |l| 4.0 * l as f32)
}

/// The modifiers the mob effects put on the player attribute `name` (`MobEffect` attribute modifiers).
pub(super) fn attribute_effect_mods(effects: &[EffectInstance], name: &str) -> Vec<AttrMod> {
    let per = |effect: u8, id: &str, amount: f64, op: u8| {
        level(effects, effect).map(|l| AttrMod {
            id: id.to_owned(),
            amount: amount * f64::from(l),
            op,
        })
    };
    let list: Vec<Option<AttrMod>> = match name.strip_prefix("minecraft:").unwrap_or(name) {
        "max_health" => vec![per(ids::HEALTH_BOOST, "minecraft:effect.health_boost", 4.0, ADD_VALUE)],
        "max_absorption" => vec![per(ids::ABSORPTION, "minecraft:effect.absorption", 4.0, ADD_VALUE)],
        "luck" => vec![
            per(ids::LUCK, "minecraft:effect.luck", 1.0, ADD_VALUE),
            per(ids::UNLUCK, "minecraft:effect.unluck", -1.0, ADD_VALUE),
        ],
        "waypoint_transmit_range" => vec![per(
            ids::INVISIBILITY,
            "minecraft:effect.waypoint_transmit_range_hide",
            -1.0,
            ADD_MULTIPLIED_TOTAL,
        )],
        "attack_damage" => vec![
            per(ids::STRENGTH, "minecraft:effect.strength", 3.0, ADD_VALUE),
            per(ids::WEAKNESS, "minecraft:effect.weakness", -4.0, ADD_VALUE),
        ],
        _ => Vec::new(),
    };
    list.into_iter().flatten().collect()
}

/// Maximum health of a player: the attribute with its modifiers and the health boost.
pub(super) fn max_health_of(p: &Player) -> f32 {
    p.attrs
        .value_with("max_health", &attribute_effect_mods(&p.effects, "max_health"))
        .unwrap_or(20.0) as f32
}

/// Maximum absorption of a player (`4` per level of absorption plus the attribute).
pub(super) fn max_absorption_of(p: &Player) -> f32 {
    p.attrs
        .value_with("max_absorption", &attribute_effect_mods(&p.effects, "max_absorption"))
        .unwrap_or(0.0) as f32
}
/// The maximum absorption (`4` per level of absorption).
#[cfg(test)]
pub(super) fn max_absorption_for(effects: &[EffectInstance]) -> f32 {
    level(effects, ids::ABSORPTION).map_or(0.0, |l| 4.0 * l as f32)
}

/// Remaining fraction of damage taken with resistance (`getDamageAfterMagicAbsorb`).
pub(super) fn resistance_factor(effects: &[EffectInstance]) -> f32 {
    match level(effects, ids::RESISTANCE) {
        None => 1.0,
        Some(level) => {
            let absorbed = level.saturating_mul(5).min(25);
            (25 - absorbed) as f32 / 25.0
        }
    }
}

/// Whether the effects stop drowning (`MobEffectUtil.hasWaterBreathing`).
pub(super) fn has_water_breathing(effects: &[EffectInstance]) -> bool {
    effects.iter().any(|e| {
        matches!(
            e.effect,
            ids::WATER_BREATHING | ids::CONDUIT_POWER | ids::BREATH_OF_THE_NAUTILUS
        )
    })
}

/// Effects read from storage: known effects only, once each.
pub(super) fn sanitize_effects(stored: &[EffectInstance]) -> Vec<EffectInstance> {
    let mut out: Vec<EffectInstance> = Vec::new();
    for e in stored {
        if alchemy::effect(e.effect).is_some()
            && e.duration >= -1
            && !out.iter().any(|o| o.effect == e.effect)
        {
            out.push(e.clone());
        }
    }
    out
}

/// `MobEffect.shouldApplyEffectTickThisTick`. `tick_count` is the remaining duration, or the
/// entity's age for an infinite effect.
pub(super) fn should_apply(effect: u8, tick_count: i32, amplifier: u8) -> bool {
    let interval = |base: i32| {
        let interval = base.checked_shr(u32::from(amplifier)).unwrap_or(0);
        interval <= 0 || tick_count % interval == 0
    };
    match effect {
        ids::POISON => interval(25),
        ids::REGENERATION => interval(50),
        ids::WITHER => interval(40),
        ids::HUNGER | ids::ABSORPTION | ids::BAD_OMEN => true,
        // `RaidOmenMobEffect`: only on the last tick.
        ids::RAID_OMEN => tick_count == 1,
        ids::INSTANT_HEALTH | ids::INSTANT_DAMAGE | ids::SATURATION => tick_count >= 1,
        _ => false,
    }
}

/// Java's `4 << amplifier` (the shift count is taken modulo 32).
pub(super) fn heal_amount(amplifier: u8) -> i32 {
    4i32.wrapping_shl(u32::from(amplifier)).max(0)
}

/// Java's `6 << amplifier`.
pub(super) fn harm_amount(amplifier: u8) -> i32 {
    6i32.wrapping_shl(u32::from(amplifier))
}

impl Game {
    fn effect_entity_ref(&self, target: Target) -> Option<EntityRef> {
        match target {
            Target::Player(i) => self
                .players
                .get(i)
                .map(|p| EntityRef::Player(p.profile.uuid)),
            Target::Mob(id) => Some(EntityRef::Entity(id)),
        }
    }

    /// The effects of a living entity.
    pub(super) fn effects_ref(&self, target: Target) -> Option<&Vec<EffectInstance>> {
        match target {
            Target::Player(i) => self.players.get(i).map(|p| &p.effects),
            Target::Mob(id) => self.mobs.get(&id).map(|m| &m.effects),
        }
    }

    fn effects_mut(&mut self, target: Target) -> Option<&mut Vec<EffectInstance>> {
        match target {
            Target::Player(i) => self.players.get_mut(i).map(|p| &mut p.effects),
            Target::Mob(id) => self.mobs.get_mut(&id).map(|m| &mut m.effects),
        }
    }

    fn target_alive(&self, target: Target) -> bool {
        match target {
            Target::Player(i) => self
                .players
                .get(i)
                .is_some_and(|p| p.loaded && !p.closing && !p.dead),
            Target::Mob(id) => self
                .mobs
                .get(&id)
                .is_some_and(|m| m.appearance().health > 0.0),
        }
    }

    fn target_undead(&self, target: Target) -> bool {
        match target {
            Target::Player(_) => false,
            Target::Mob(id) => self.mobs.get(&id).is_some_and(|m| is_undead(m.name())),
        }
    }

    /// `LivingEntity.canBeAffected`.
    pub(super) fn can_be_affected(&self, target: Target, effect: u8) -> bool {
        // `WitherBoss.addEffect` refuses everything; `WitherSkeleton.canBeAffected` the wither effect.
        if let Target::Mob(id) = target
            && let Some(m) = self.mobs.get(&id)
            && (m.name == "minecraft:wither"
                || (effect == ids::WITHER && m.name == "minecraft:wither_skeleton"))
        {
            return false;
        }
        // `Parched.canBeAffected`: immune to weakness.
        if effect == ids::WEAKNESS
            && matches!(target, Target::Mob(id) if self.mobs.get(&id).is_some_and(|m| m.name == "minecraft:parched"))
        {
            return false;
        }
        // AbstractNautilus.canBeAffected: no poison.
        if effect == ids::POISON
            && matches!(target, Target::Mob(id) if self.mobs.get(&id).is_some_and(|m| m.name == "minecraft:nautilus" || m.name == "minecraft:zombie_nautilus"))
        {
            return false;
        }
        !(self.target_undead(target) && matches!(effect, ids::POISON | ids::REGENERATION))
    }

    /// Current health of a target.
    pub(super) fn target_health(&self, target: Target) -> f32 {
        match target {
            Target::Player(i) => self.players[i].health,
            Target::Mob(id) => self.mobs.get(&id).map_or(0.0, |m| m.appearance().health),
        }
    }

    fn target_max_health(&self, target: Target) -> f32 {
        match target {
            Target::Player(i) => self.max_health(i),
            Target::Mob(id) => self
                .mobs
                .get(&id)
                .map_or(0.0, |m| m.appearance().max_health),
        }
    }

    /// The maximum health of player `i` (20, plus health boost).
    pub(super) fn max_health(&self, i: usize) -> f32 {
        max_health_of(&self.players[i])
    }

    /// The maximum absorption of player `i` (the `max_absorption` attribute and the absorption effect).
    pub(super) fn max_absorption(&self, i: usize) -> f32 {
        max_absorption_of(&self.players[i])
    }

    /// `LivingEntity.heal` for a magic source (instant health, a potion).
    pub(super) fn heal_target(&mut self, target: Target, amount: f32) {
        self.heal_target_as(target, amount, "MAGIC");
    }

    /// `EntityRegainHealthEvent`: the amount to heal (a plugin may change it), or `None` when it cancelled.
    /// `reason` is the Bukkit `RegainReason` name; a mob is announced by id, a player by uuid.
    pub(super) fn regain_amount(&mut self, target: Target, amount: f32, reason: &str) -> Option<f32> {
        if !self.listening() {
            return Some(amount);
        }
        let (uuid, id) = match target {
            Target::Player(i) => (self.players[i].profile.uuid.to_string(), -1),
            Target::Mob(id) => (String::new(), id),
        };
        let mut nums = vec![f64::from(amount), f64::from(id)];
        if self.occur("entity_regain_health", vec![uuid, reason.to_string()], &mut nums) {
            return None;
        }
        Some(nums.first().map_or(amount, |&a| a as f32))
    }

    pub(super) fn heal_target_as(&mut self, target: Target, amount: f32, reason: &str) {
        if !amount.is_finite() || amount <= 0.0 {
            return;
        }
        let Some(amount) = self.regain_amount(target, amount, reason) else {
            return;
        };
        if !amount.is_finite() || amount <= 0.0 {
            return;
        }
        match target {
            Target::Player(i) => {
                let max = self.max_health(i);
                let p = &mut self.players[i];
                if p.dead || p.health <= 0.0 {
                    return;
                }
                p.health = (p.health + amount).min(max);
                self.sync_health(i);
            }
            Target::Mob(id) => self.mob_heal(id, amount),
        }
    }

    /// Magic damage (`DamageTypes.MAGIC`) or wither damage.
    pub(super) fn harm_target(&mut self, target: Target, cause: DamageCause, amount: f32) {
        match target {
            Target::Player(i) => {
                self.damage_player(i, cause, amount);
            }
            Target::Mob(id) => {
                self.mob_effect_damage(id, amount);
            }
        }
    }

    /// `MobEffect.applyInstantaneousEffect`: heals or harms by `scale * (4 or 6 << amplifier)`
    /// (rounded), and applies the instant tick effects (saturation).
    pub(super) fn apply_instant_effect(
        &mut self,
        target: Target,
        effect: u8,
        amplifier: u8,
        scale: f64,
    ) {
        if !self.target_alive(target) {
            return;
        }
        match effect {
            ids::INSTANT_HEALTH | ids::INSTANT_DAMAGE => {
                let harm = effect == ids::INSTANT_DAMAGE;
                if harm == self.target_undead(target) {
                    let amount = (scale * f64::from(heal_amount(amplifier)) + 0.5) as i32;
                    self.heal_target(target, amount as f32);
                } else {
                    let amount = (scale * f64::from(harm_amount(amplifier)) + 0.5) as i32;
                    self.harm_target(target, DamageCause::Magic, amount as f32);
                }
            }
            _ => {
                self.apply_effect_tick(target, effect, amplifier);
            }
        }
    }

    /// `MobEffect.applyEffectTick`; false ends the effect.
    fn apply_effect_tick(&mut self, target: Target, effect: u8, amplifier: u8) -> bool {
        match effect {
            ids::POISON => {
                if self.target_health(target) > 1.0 {
                    self.harm_target(target, DamageCause::Magic, 1.0);
                }
            }
            ids::REGENERATION => {
                if self.target_health(target) < self.target_max_health(target) {
                    self.heal_target_as(target, 1.0, "MAGIC_REGEN");
                }
            }
            ids::WITHER => self.harm_target(target, DamageCause::Wither, 1.0),
            ids::HUNGER => {
                if let Target::Player(i) = target {
                    self.add_exhaustion_because(i, 0.005 * (f32::from(amplifier) + 1.0), "HUNGER_EFFECT");
                }
            }
            ids::SATURATION => {
                if let Target::Player(i) = target {
                    let nutrition = u16::from(amplifier) + 1;
                    let p = &mut self.players[i];
                    let food = (u16::from(p.food) + nutrition).min(u16::from(MAX_FOOD)) as u8;
                    p.food = food;
                    p.saturation = (p.saturation + f32::from(nutrition) * 2.0).min(f32::from(food));
                    self.sync_health(i);
                }
            }
            ids::INSTANT_HEALTH | ids::INSTANT_DAMAGE => {
                let harm = effect == ids::INSTANT_DAMAGE;
                if harm == self.target_undead(target) {
                    self.heal_target(target, heal_amount(amplifier) as f32);
                } else {
                    self.harm_target(target, DamageCause::Magic, harm_amount(amplifier) as f32);
                }
            }
            ids::BAD_OMEN => {
                if let Target::Player(i) = target {
                    return self.bad_omen_tick(i, amplifier);
                }
            }
            ids::RAID_OMEN => {
                if let Target::Player(i) = target {
                    return self.raid_omen_tick(i, amplifier);
                }
            }
            ids::ABSORPTION => {
                return match target {
                    Target::Player(i) => self.players[i].absorption > 0.0,
                    Target::Mob(_) => true,
                };
            }
            _ => {}
        }
        true
    }

    /// `MobEffect.onEffectStarted`.
    fn effect_started(&mut self, target: Target, effect: u8, amplifier: u8) {
        if effect == ids::ABSORPTION
            && let Target::Player(i) = target
        {
            let p = &mut self.players[i];
            p.absorption = p.absorption.max(4.0 * (f32::from(amplifier) + 1.0));
            self.sync_health(i);
        }
    }

    /// The effects left the entity: health and absorption follow the lower maximums.
    fn effects_ended(&mut self, target: Target, ended: &[EffectInstance]) {
        let Target::Player(i) = target else {
            return;
        };
        for e in ended {
            self.players[i].send(ViewUpdate::EffectRemoved(e.effect));
        }
        self.trigger_effects_changed(i);
        let max_absorption = self.max_absorption(i);
        let max_health = self.max_health(i);
        let p = &mut self.players[i];
        p.absorption = p.absorption.min(max_absorption);
        if p.health > max_health {
            p.health = max_health;
        }
        self.sync_health(i);
    }

    /// `LivingEntity.addEffect`: true if the entity's effects changed.
    pub(super) fn add_effect(&mut self, target: Target, new: EffectInstance) -> bool {
        if !self.target_alive(target) || !self.can_be_affected(target, new.effect) {
            return false;
        }
        let mut new = new;
        let entity = self.effect_entity_ref(target);
        if let Some(entity) = entity {
            let mut event = Event::EffectChange {
                entity,
                effect: new.effect,
                amplifier: new.amplifier,
                duration: new.duration,
                removed: false,
                cancelled: false,
            };
            self.fire(&mut event);
            if let Event::EffectChange {
                amplifier,
                duration,
                cancelled,
                ..
            } = event
            {
                if cancelled {
                    return false;
                }
                new.amplifier = amplifier;
                new.duration = duration;
            }
        }
        let (effect, amplifier) = (new.effect, new.amplifier);
        let Some(list) = self.effects_mut(target) else {
            return false;
        };
        let changed = match list.iter_mut().find(|e| e.effect == effect) {
            Some(existing) => existing.update(&new),
            None => {
                list.push(new);
                true
            }
        };
        if changed
            && let Target::Player(i) = target
            && let Some(current) = self.players[i].effects.iter().find(|e| e.effect == effect)
        {
            let update = ViewUpdate::EffectUpdate(current.clone());
            self.players[i].send(update);
        }
        self.effect_started(target, effect, amplifier);
        if changed && let Target::Player(i) = target {
            if effect == ids::LEVITATION {
                self.levitation_started(i);
            }
            self.sync_health(i);
            self.trigger_effects_changed(i);
        }
        changed
    }

    /// `LivingEntity.removeEffect`: true if the entity had it.
    pub(super) fn remove_effect(&mut self, target: Target, effect: u8) -> bool {
        let Some(found) = self
            .effects_ref(target)
            .and_then(|list| list.iter().find(|e| e.effect == effect))
            .map(|e| (e.amplifier, e.duration))
        else {
            return false;
        };
        if let Some(entity) = self.effect_entity_ref(target) {
            let mut event = Event::EffectChange {
                entity,
                effect,
                amplifier: found.0,
                duration: found.1,
                removed: true,
                cancelled: false,
            };
            self.fire(&mut event);
            if matches!(
                event,
                Event::EffectChange {
                    cancelled: true,
                    ..
                }
            ) {
                return false;
            }
        }
        let Some(list) = self.effects_mut(target) else {
            return false;
        };
        let Some(at) = list.iter().position(|e| e.effect == effect) else {
            return false;
        };
        let removed = list.remove(at);
        self.effects_ended(target, &[removed]);
        true
    }

    /// `LivingEntity.removeAllEffects`: how many there were.
    pub(super) fn clear_effects(&mut self, target: Target) -> usize {
        let Some(list) = self.effects_mut(target) else {
            return 0;
        };
        let removed = std::mem::take(list);
        let n = removed.len();
        self.effects_ended(target, &removed);
        n
    }

    /// `LivingEntity.tickEffects` for player `i`.
    pub(super) fn tick_player_effects(&mut self, i: usize) {
        if self.players[i].effects.is_empty() && self.players[i].absorption <= 0.0 {
            return;
        }
        self.tick_effects(Target::Player(i));
    }

    /// `LivingEntity.tickEffects` for every mob.
    pub(super) fn tick_mob_effects(&mut self) {
        let ids: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| !m.effects.is_empty())
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            self.tick_effects(Target::Mob(id));
        }
    }

    fn tick_effects(&mut self, target: Target) {
        if !self.target_alive(target) {
            return;
        }
        let Some(list) = self.effects_mut(target) else {
            return;
        };
        let list = std::mem::take(list);
        let age = (self.ticks & 0x7FFF_FFFF) as i32;
        let mut keep: Vec<EffectInstance> = Vec::new();
        let mut ended: Vec<EffectInstance> = Vec::new();
        let mut changed: Vec<EffectInstance> = Vec::new();
        for mut e in list {
            if !e.has_remaining_duration() {
                ended.push(e);
                continue;
            }
            let tick_count = if e.is_infinite() { age } else { e.duration };
            if should_apply(e.effect, tick_count, e.amplifier)
                && !self.apply_effect_tick(target, e.effect, e.amplifier)
            {
                ended.push(e);
                continue;
            }
            e.tick_down();
            if e.downgrade()
                || (e.has_remaining_duration() && e.duration % 600 == 0 && !e.is_infinite())
            {
                changed.push(e.clone());
            }
            if e.has_remaining_duration() {
                keep.push(e);
            } else {
                ended.push(e);
            }
        }
        if !self.target_alive(target) {
            // The target died while its effects acted: they are gone with it.
            return;
        }
        let Some(list) = self.effects_mut(target) else {
            return;
        };
        // Effects added while the list was out (none normally) stay behind the survivors.
        let added = std::mem::take(list);
        *list = keep;
        list.extend(added);
        if let Target::Player(i) = target {
            for e in changed {
                self.players[i].send(ViewUpdate::EffectUpdate(e));
            }
        }
        if !ended.is_empty() {
            self.effects_ended(target, &ended);
        } else if let Target::Player(i) = target {
            self.sync_health(i);
        }
    }

    /// The effects end with the player's death or respawn: removed and told to the client.
    pub(super) fn drop_player_effects(&mut self, i: usize) {
        let removed = std::mem::take(&mut self.players[i].effects);
        for e in &removed {
            self.players[i].send(ViewUpdate::EffectRemoved(e.effect));
        }
        self.players[i].absorption = 0.0;
        if !removed.is_empty() {
            self.sync_health(i);
        }
    }

    /// Sends `HealthExtras` if the maximum health or the absorption changed.
    pub(super) fn sync_health_extras(&mut self, i: usize) {
        let p = &mut self.players[i];
        let now = (max_health_of(p), p.absorption);
        if now != p.extras_synced {
            p.extras_synced = now;
            p.send(ViewUpdate::HealthExtras {
                max_health: now.0,
                absorption: now.1,
            });
        }
    }

    /// Mining effects of player `i`: `(haste level, mining fatigue level)`.
    pub(super) fn mining_effects(&self, i: usize) -> (u8, u8) {
        let effects = &self.players[i].effects;
        let clamp = |l: Option<u32>| l.map_or(0, |l| l.min(255) as u8);
        (
            // `MobEffectUtil.getDigSpeedAmplification`: Conduit Power digs as fast as Haste.
            clamp(level(effects, ids::HASTE).max(level(effects, ids::CONDUIT_POWER))),
            clamp(level(effects, ids::MINING_FATIGUE)),
        )
    }

    /// Melee damage change of the effects: `+3` per level of strength, `-4` per level of weakness
    /// (attribute modifiers on the attack damage).
    pub(super) fn melee_damage_bonus(&self, i: usize) -> f32 {
        let effects = &self.players[i].effects;
        level(effects, ids::STRENGTH).map_or(0.0, |l| 3.0 * l as f32)
            - level(effects, ids::WEAKNESS).map_or(0.0, |l| 4.0 * l as f32)
    }
}

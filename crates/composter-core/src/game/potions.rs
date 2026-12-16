//! Potions in the world: splash and lingering impacts, area effect clouds, drinking and other
//! consumables that apply effects, tipped arrows, and the milk / honey cures.
//!
//! Cloud metadata, plugin callbacks, and Anvil snapshots share one live cloud per entity id.

use composter_nbt::Tag;
use composter_world::{EntityData, EntityRecord};
use composter_data::{alchemy, items};
use composter_world::EffectInstance;

use super::Game;
use super::effects::{Target, ids};
use super::projectiles::Projectile;
use crate::potion::{self, PotionContents};
use crate::session::{GameMode, Hand, ItemStack, Position, Slot};

/// `AreaEffectCloud` defaults for a lingering potion.
const CLOUD_RADIUS: f32 = 3.0;
const CLOUD_RADIUS_ON_USE: f32 = -0.5;
const CLOUD_DURATION: i32 = 600;
const CLOUD_WAIT: i32 = 10;
const CLOUD_REAPPLY: i32 = 20;

/// A lingering potion's cloud.
#[derive(Clone)]
pub(super) struct Cloud {
    pub id: i32,
    pub uuid: uuid::Uuid,
    pub color: i32,
    pub synced_radius: f32,
    pub synced_visual: Option<crate::session::CloudVisual>,
    custom_particle: Option<(composter_data::particles::Particle, Vec<u8>)>,
    pub position: Position,
    pub radius: f32,
    pub radius_per_tick: f32,
    pub age: i32,
    pub wait: i32,
    pub duration: i32,
    pub radius_on_use: f32,
    pub duration_on_use: i32,
    pub reapplication_delay: i32,
    pub contents: PotionContents,
    pub duration_scale: f32,
    /// Entities hit recently: `(entity id, first tick eligible for another hit)`.
    pub victims: Vec<(i32, i32)>,
    /// Includes Owner UUID, custom_particle and unknown fields on a round trip.
    pub common: composter_world::EntityCommon,
}

impl Cloud {
    /// Unconfigured AreaEffectCloud defaults differ from a thrown lingering potion.
    fn new(id: i32, uuid: uuid::Uuid, position: Position, contents: PotionContents) -> Self {
        Self {
            id,
            uuid,
            color: contents.color(),
            synced_radius: CLOUD_RADIUS,
            synced_visual: None,
            custom_particle: None,
            position,
            radius: CLOUD_RADIUS,
            radius_per_tick: 0.0,
            radius_on_use: 0.0,
            duration_on_use: 0,
            reapplication_delay: CLOUD_REAPPLY,
            age: 0,
            wait: 20,
            duration: -1,
            contents,
            duration_scale: 1.0,
            victims: Vec::new(),
            common: composter_world::EntityCommon::default(),
        }
    }

    fn particle(tag: &Tag) -> Option<(composter_data::particles::Particle, Vec<u8>)> {
        let settings = tag.as_compound()?;
        let particle = composter_data::particles::find(settings.get_str("type")?)?;
        let bytes = super::commands::particle_opts::encode(particle.name, Some(settings)).ok()?;
        Some((particle, bytes))
    }

    pub(super) fn visual(&self) -> crate::session::CloudVisual {
        let (particle_id, particle_options) = match &self.custom_particle {
            Some((particle, bytes)) => (particle.id, bytes.clone()),
            None => {
                let particle = composter_data::particles::find("entity_effect").expect("26.3 particle");
                (particle.id, (self.color | 0xFF00_0000_u32 as i32).to_be_bytes().to_vec())
            }
        };
        crate::session::CloudVisual { waiting: self.age < self.wait, particle_id, particle_options }
    }

    pub(super) fn to_record(&self) -> EntityRecord {
        let mut common = self.common.clone();
        let extra = &mut common.extra;
        extra.insert("Age", self.age);
        extra.insert("WaitTime", self.wait);
        extra.insert("Duration", self.duration);
        extra.insert("DurationOnUse", self.duration_on_use);
        extra.insert("ReapplicationDelay", self.reapplication_delay);
        extra.insert("Radius", self.radius);
        extra.insert("RadiusPerTick", self.radius_per_tick);
        extra.insert("RadiusOnUse", self.radius_on_use);
        // Keep the original encoded data (including unknown components) if untouched.
        if extra.get("potion_contents").and_then(potion::parse).unwrap_or_default() != self.contents {
            if self.contents == PotionContents::default() {
                extra.0.remove("potion_contents");
            } else {
                extra.insert("potion_contents", potion::to_nbt(&self.contents));
            }
        }
        if self.duration_scale != 1.0 {
            extra.insert("potion_duration_scale", self.duration_scale);
        }
        EntityRecord {
            id: "minecraft:area_effect_cloud".into(),
            uuid: self.uuid,
            position: [self.position.x, self.position.y, self.position.z],
            motion: [0.0; 3],
            rotation: [0.0; 2],
            on_ground: false,
            common,
            data: EntityData::Special,
        }
    }

    fn advance(&mut self) -> bool {
        self.age = self.age.saturating_add(1);
        if self.duration != -1 && self.age.saturating_sub(self.wait) >= self.duration {
            return false;
        }
        if self.age >= self.wait && self.radius_per_tick != 0.0 {
            self.radius = (self.radius + self.radius_per_tick).min(32.0);
            if self.radius < 0.5 {
                return false;
            }
        }
        true
    }
}

/// `PotionContents` effects with the item's duration scale applied.
pub(super) fn scaled_effects(contents: &PotionContents, scale: f32) -> Vec<EffectInstance> {
    contents
        .all_effects()
        .into_iter()
        .map(|mut e| {
            if !e.is_infinite() && !is_instant(e.effect) {
                e.duration = ((e.duration as f32 * scale) as i32).max(1);
            }
            e
        })
        .collect()
}

pub(super) fn is_instant(effect: u8) -> bool {
    alchemy::effect(effect).is_some_and(|d| d.instant)
}

impl Game {
    fn entity_target(&self, entity_id: i32, is_player: bool) -> Option<Target> {
        if is_player {
            self.players
                .iter()
                .position(|p| p.entity_id == entity_id)
                .map(Target::Player)
        } else if self.mobs.contains_key(&entity_id) {
            Some(Target::Mob(entity_id))
        } else {
            None
        }
    }

    /// Living entities within `horizontal` / `vertical` of `at`, with their squared distance.
    fn living_near(&self, at: Position, horizontal: f64, vertical: f64) -> Vec<(Target, f64)> {
        let mut found = Vec::new();
        for (i, p) in self.players.iter().enumerate() {
            if !p.here || !p.loaded || p.closing || p.dead || p.game_mode == crate::session::GameMode::Spectator {
                continue;
            }
            let b = super::items::player_box(p);
            if b.min[0] - horizontal <= at.x
                && at.x <= b.max[0] + horizontal
                && b.min[1] - vertical <= at.y
                && at.y <= b.max[1] + vertical
                && b.min[2] - horizontal <= at.z
                && at.z <= b.max[2] + horizontal
            {
                found.push((Target::Player(i), dist2(p.position, at)));
            }
        }
        for (id, m) in &self.mobs {
            // The dragon cannot be affected by effects (`EnderDragon.addEffect`).
            if m.appearance().health <= 0.0 || m.dragon.is_some() {
                continue;
            }
            let b = m.bbox();
            if b.min[0] - horizontal <= at.x
                && at.x <= b.max[0] + horizontal
                && b.min[1] - vertical <= at.y
                && at.y <= b.max[1] + vertical
                && b.min[2] - horizontal <= at.z
                && at.z <= b.max[2] + horizontal
            {
                found.push((Target::Mob(*id), dist2(m.position, at)));
            }
        }
        found
    }

    /// `ThrownSplashPotion.onHit` / `ThrownLingeringPotion.onHit` after the projectile stopped
    /// `fraction` of the way along its last step.
    pub(super) fn potion_impact(&mut self, p: &Projectile, fraction: f64, hit: &super::entity_events::Hit) {
        let at = Position {
            x: p.position.x + p.velocity.x * fraction,
            y: p.position.y + p.velocity.y * fraction,
            z: p.position.z + p.velocity.z * fraction,
        };
        let contents = potion::contents_of(&p.stack).unwrap_or_default();
        let scale = potion::duration_scale(&p.stack);
        let lingering = p.kind == crate::session::ProjectileKind::LingeringPotion;
        let effects = scaled_effects(&contents, if lingering { scale } else { 1.0 });
        self.emit_sound(
"minecraft:entity.splash_potion.break",
            at,
            1.0,
            1.0,
        );
        let potion_id = self.ticking_projectile;
        if lingering {
            if !effects.is_empty() {
                let id = self.alloc_entity_id();
                let uuid = self.rng.uuid();
                let mut cloud = Cloud::new(id, uuid, at, contents);
                cloud.wait = CLOUD_WAIT;
                cloud.duration = CLOUD_DURATION;
                cloud.radius_on_use = CLOUD_RADIUS_ON_USE;
                cloud.radius_per_tick = -CLOUD_RADIUS / CLOUD_DURATION as f32;
                cloud.duration_scale = scale;
                let owner = self.players.iter().find(|q| q.entity_id == p.owner).map(|q| q.profile.uuid)
                    .or_else(|| self.mobs.get(&p.owner).map(|m| m.uuid));
                if let Some(owner) = owner {
                    cloud.common.extra.insert("Owner", Tag::IntArray(super::trading::uuid_to_ints(owner)));
                }
                self.clouds.push(cloud);
                // `LingeringPotionSplashEvent` (cancelling discards the cloud), then `EntitySpawnEvent`.
                let mut keep = true;
                if self.listening() {
                    self.projectiles.insert(potion_id, p.clone());
                    let (mut strs, mut nums) = (Vec::new(), vec![f64::from(potion_id)]);
                    hit.append(self, &mut strs, &mut nums);
                    nums.push(f64::from(id));
                    keep = !self.occur("lingering_potion_splash", strs, &mut nums);
                    self.projectiles.remove(&potion_id);
                }
                if !keep || !self.entity_spawn_allowed(id) {
                    self.clouds.retain(|c| c.id != id);
                }
            }
            return;
        }
        // `ThrownPotion.applySplash`: the entity that was hit takes the full strength.
        let hit_target = hit.entity.and_then(|e| match e {
            crate::extension::EntityRef::Player(uuid) => {
                self.players.iter().position(|q| q.profile.uuid == uuid).map(Target::Player)
            }
            crate::extension::EntityRef::Entity(id) => self.mobs.contains_key(&id).then_some(Target::Mob(id)),
        });
        let mut affected: Vec<(Target, f64)> = self
            .living_near(at, 4.0, 2.0)
            .into_iter()
            .filter(|(_, d2)| *d2 < 16.0)
            .map(|(target, d2)| (target, if Some(target) == hit_target { 1.0 } else { 1.0 - d2.sqrt() / 4.0 }))
            .collect();
        // `PotionSplashEvent`: the plugin may cancel, drop entities or change the intensities.
        if self.listening() && !effects.is_empty() {
            self.projectiles.insert(potion_id, p.clone());
            let mut strs = Vec::new();
            let mut nums = vec![f64::from(potion_id)];
            hit.append(self, &mut strs, &mut nums);
            nums.push(affected.len() as f64);
            for (target, strength) in &affected {
                let (uuid, id) = self.target_ref(*target);
                strs.push(uuid);
                nums.extend([f64::from(id), *strength]);
            }
            let cancelled = self.occur("potion_splash", strs, &mut nums);
            self.projectiles.remove(&potion_id);
            if cancelled {
                return;
            }
            let base = 8;
            for (j, (_, strength)) in affected.iter_mut().enumerate() {
                if let Some(v) = nums.get(base + 2 * j + 1) {
                    *strength = *v;
                }
            }
            affected.retain(|(_, strength)| *strength >= 0.0);
        }
        for (target, strength) in affected {
            for e in &effects {
                self.apply_splash_effect(target, e, strength);
            }
        }
    }

    /// The uuid text (empty for a mob) and entity id of a target.
    fn target_ref(&self, target: Target) -> (String, i32) {
        match target {
            Target::Player(i) => (self.players[i].profile.uuid.to_string(), self.players[i].entity_id),
            Target::Mob(id) => (String::new(), id),
        }
    }

    /// One effect of a splash potion on one target at distance scale `strength`.
    pub(super) fn apply_splash_effect(&mut self, target: Target, e: &EffectInstance, strength: f64) {
        if is_instant(e.effect) {
            self.apply_instant_effect(target, e.effect, e.amplifier, strength);
        } else {
            let duration = (strength * f64::from(e.duration) + 0.5) as i32;
            if duration > 20 || e.is_infinite() {
                let mut scaled = e.clone();
                if !e.is_infinite() {
                    scaled.duration = duration;
                }
                self.add_effect(target, scaled);
            }
        }
    }

    /// Validate and encode the particle before changing the running cloud or its NBT.
    pub(super) fn cloud_particle_op(&mut self, a: &[String]) -> Option<Vec<String>> {
        let [id, uuid, args @ ..] = a else { return None };
        let id: i32 = id.parse().ok()?;
        let uuid = uuid::Uuid::parse_str(uuid).ok()?;
        let c = self.clouds.iter_mut().find(|c| c.id == id && c.uuid == uuid)?;
        match args {
            [] => Some(vec![c.custom_particle.as_ref().map_or("entity_effect", |(p, _)| p.name).into()]),
            [name, options] => {
                let p = composter_data::particles::find(name)?;
                if p.name == "entity_effect" && options.is_empty() {
                    c.custom_particle = None;
                    c.common.extra.0.remove("custom_particle");
                    return Some(Vec::new());
                }
                let mut settings = if options.is_empty() {
                    composter_nbt::Compound::new()
                } else {
                    if p.simple { return None; }
                    let Tag::Compound(settings) = super::commands::nbt::parse_snbt(options).ok()? else {
                        return None;
                    };
                    settings
                };
                settings.insert("type", format!("minecraft:{}", p.name));
                let tag = Tag::Compound(settings);
                let particle = Cloud::particle(&tag)?;
                c.custom_particle = Some(particle);
                c.common.extra.insert("custom_particle", tag);
                Some(Vec::new())
            }
            _ => None,
        }
    }

    pub(super) fn spawn_empty_cloud(&mut self, at: Position) -> Option<i32> {
        if !self.valid_mob_position(at) {
            return None;
        }
        let id = self.alloc_entity_id();
        self.clouds.push(Cloud::new(id, self.rng.uuid(), at, PotionContents::default()));
        if !self.entity_spawn_allowed(id) {
            self.clouds.retain(|c| c.id != id);
            return None;
        }
        Some(id)
    }

    pub(super) fn restore_cloud(&mut self, record: EntityRecord) -> Option<i32> {
        let pos = Position { x: record.position[0], y: record.position[1], z: record.position[2] };
        let id = self.alloc_entity_id();
        let extra = &record.common.extra;
        let contents = extra.get("potion_contents").and_then(potion::parse).unwrap_or_default();
        let float = |key: &str, default| match extra.get(key) {
            Some(Tag::Float(f)) if f.is_finite() => *f,
            _ => default,
        };
        let mut c = Cloud::new(id, record.uuid, pos, contents);
        c.age = extra.get_i32("Age").unwrap_or(0);
        c.wait = extra.get_i32("WaitTime").unwrap_or(20);
        c.duration = extra.get_i32("Duration").unwrap_or(-1);
        c.duration_on_use = extra.get_i32("DurationOnUse").unwrap_or(0);
        c.reapplication_delay = extra.get_i32("ReapplicationDelay").unwrap_or(CLOUD_REAPPLY);
        c.radius = float("Radius", CLOUD_RADIUS).clamp(0.0, 32.0);
        c.synced_radius = c.radius;
        c.radius_per_tick = float("RadiusPerTick", 0.0);
        c.radius_on_use = float("RadiusOnUse", 0.0);
        c.duration_scale = float("potion_duration_scale", 1.0);
        c.custom_particle = extra.get("custom_particle").and_then(Cloud::particle);
        c.common = record.common;
        self.clouds.push(c);
        Some(id)
    }

    /// Adds an effect cloud that grows by `radius_per_tick` (`AreaEffectCloud` with a custom
    /// radius and duration, as the dragon's breath makes). Returns its entity id.
    pub(super) fn spawn_effect_cloud(
        &mut self,
        at: Position,
        radius: f32,
        duration: i32,
        radius_per_tick: f32,
        effects: Vec<EffectInstance>,
    ) -> i32 {
        let id = self.alloc_entity_id();
        let uuid = self.rng.uuid();
        let mut cloud = Cloud::new(id, uuid, at, PotionContents {
            custom_color: Some(0xA0_30_C8),
            custom_effects: effects,
            ..PotionContents::default()
        });
        cloud.wait = CLOUD_WAIT;
        cloud.radius = radius;
        cloud.synced_radius = radius;
        cloud.duration = duration;
        cloud.radius_per_tick = radius_per_tick;
        self.clouds.push(cloud);
        if !self.entity_spawn_allowed(id) {
            self.clouds.retain(|c| c.id != id);
        }
        id
    }

    /// `AreaEffectCloud.tick`.
    pub(super) fn tick_clouds(&mut self) {
        if self.clouds.is_empty() {
            return;
        }
        self.clouds.retain_mut(Cloud::advance);
        // Never remove live clouds while calling plugins. In particular, edits to
        // a cloud inside AreaEffectCloudApplyEvent must survive a cancelled event.
        let due: Vec<_> = self.clouds.iter().enumerate()
            .filter(|(_, c)| c.age >= c.wait && c.age % 5 == 0)
            .map(|(index, c)| (index, c.id))
            .collect();
        for (index, id) in due {
            self.apply_cloud(index, id);
        }
    }

    fn cloud_index(&self, index: usize, id: i32) -> Option<usize> {
        if self.clouds.get(index).is_some_and(|c| c.id == id) {
            Some(index)
        } else {
            self.clouds.iter().position(|c| c.id == id)
        }
    }

    fn apply_cloud(&mut self, index: usize, id: i32) {
        let Some(index) = self.cloud_index(index, id) else { return };
        let c = &mut self.clouds[index];
        let now = c.age;
        c.victims.retain(|(_, until)| now < *until);
        let effects = scaled_effects(&c.contents, c.duration_scale);
        if effects.is_empty() {
            c.victims.clear();
            return;
        }
        let c = &self.clouds[index];
        let radius = f64::from(c.radius);
        let mut hit: Vec<Target> = self
            .living_near(c.position, radius, 0.5)
            .into_iter()
            .filter(|(target, _)| {
                let target_id = self.entity_id_of(*target);
                !c.victims.iter().any(|(v, _)| *v == target_id)
                    && effects.iter().any(|e| self.can_be_affected(*target, e.effect))
            })
            .filter(|(target, _)| {
                let bounds = match *target {
                    Target::Player(i) => super::items::player_box(&self.players[i]),
                    Target::Mob(id) => self.mobs[&id].bbox(),
                };
                // AreaEffectCloud has height 0.5 at its feet, not a vertical sphere.
                if bounds.max[1] <= c.position.y || bounds.min[1] >= c.position.y + 0.5 {
                    return false;
                }
                let pos = self.target_position(*target);
                let (dx, dz) = (pos.x - c.position.x, pos.z - c.position.z);
                dx * dx + dz * dz <= radius * radius
            })
            .map(|(target, _)| target)
            .collect();
        if self.listening() && !hit.is_empty() {
            let mut strs = Vec::new();
            let mut nums = vec![f64::from(id), hit.len() as f64];
            for target in &hit {
                let (uuid, target_id) = self.target_ref(*target);
                strs.push(uuid);
                nums.push(f64::from(target_id));
            }
            if self.occur("area_effect_cloud_apply", strs, &mut nums) {
                return;
            }
            hit = hit.into_iter().enumerate()
                .filter(|(j, _)| nums.get(2 + j).is_some_and(|v| *v >= 0.0))
                .map(|(_, target)| target)
                .collect();
        }
        for target in hit {
            let Some(index) = self.cloud_index(index, id) else { return };
            if self.effects_ref(target).is_none() {
                continue;
            }
            let target_id = self.entity_id_of(target);
            let c = &mut self.clouds[index];
            c.victims.push((target_id, now.saturating_add(c.reapplication_delay)));
            for e in &effects {
                if !self.can_be_affected(target, e.effect) {
                    continue;
                }
                if is_instant(e.effect) {
                    self.apply_instant_effect(target, e.effect, e.amplifier, 0.5);
                } else {
                    self.add_effect(target, e.clone());
                }
            }
            let Some(index) = self.cloud_index(index, id) else { return };
            let c = &mut self.clouds[index];
            if c.radius_on_use != 0.0 {
                c.radius = (c.radius + c.radius_on_use).min(32.0);
                if c.radius < 0.5 {
                    self.clouds.remove(index);
                    return;
                }
            }
            if c.duration_on_use != 0 && c.duration != -1 {
                c.duration = c.duration.saturating_add(c.duration_on_use);
                if c.duration <= 0 {
                    self.clouds.remove(index);
                    return;
                }
            }
        }
    }

    fn entity_id_of(&self, target: Target) -> i32 {
        match target {
            Target::Player(i) => self.players[i].entity_id,
            Target::Mob(id) => id,
        }
    }

    fn target_position(&self, target: Target) -> Position {
        match target {
            Target::Player(i) => self.players[i].position,
            Target::Mob(id) => self.mobs.get(&id).map_or(Position { x: 0.0, y: 0.0, z: 0.0 }, |m| m.position),
        }
    }

    /// `AbstractArrow.doPostHurtEffects` for a tipped (or spectral) arrow.
    pub(super) fn arrow_effects(&mut self, entity_id: i32, is_player: bool, stack: &ItemStack) {
        let Some(target) = self.entity_target(entity_id, is_player) else {
            return;
        };
        if items::name(stack.item) == Some("minecraft:spectral_arrow") {
            self.add_effect(target, EffectInstance::new(ids::GLOWING, 200, 0));
            return;
        }
        let Some(contents) = potion::contents_of(stack) else {
            return;
        };
        for e in scaled_effects(&contents, potion::duration_scale(stack)) {
            if is_instant(e.effect) {
                self.apply_instant_effect(target, e.effect, e.amplifier, 1.0);
            } else {
                self.add_effect(target, e);
            }
        }
    }

    /// Effects of a finished meal or drink (`ConsumeEffect`s and potion contents).
    pub(super) fn apply_consumed(&mut self, i: usize, stack: &ItemStack) {
        let target = Target::Player(i);
        let Some(name) = items::name(stack.item) else {
            return;
        };
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        match name {
            "potion" => {
                if let Some(contents) = potion::contents_of(stack) {
                    for e in scaled_effects(&contents, 1.0) {
                        if is_instant(e.effect) {
                            self.apply_instant_effect(target, e.effect, e.amplifier, 1.0);
                        } else {
                            self.add_effect(target, e);
                        }
                    }
                }
            }
            "milk_bucket" => {
                self.clear_effects(target);
            }
            "ominous_bottle" => {
                // The bottle's level is assigned at creation, not rolled again at consumption.
                let amplifier = potion::ominous_amplifier(stack).unwrap_or(0);
                let mut effect = EffectInstance::new(ids::BAD_OMEN, 120_000, amplifier);
                effect.show_particles = false;
                self.add_effect(target, effect);
            }
            "honey_bottle" => {
                self.remove_effect(target, ids::POISON);
            }
            "suspicious_stew" => {
                for e in stew_effects(stack) {
                    self.add_effect(target, e);
                }
            }
            _ => {
                if let Some((probability, list)) = alchemy::consume_effects(name)
                    && (probability >= 1.0 || self.rng.next_f32() < probability)
                {
                    for c in list {
                        if let Some(def) = alchemy::effect_by_name(c.effect) {
                            self.add_effect(target, EffectInstance::new(def.id, c.duration, c.amplifier));
                        }
                    }
                }
            }
        }
    }

    /// `CaveSpider.doHurtTarget`: poison for 7 seconds on normal and 15 on hard.
    pub(super) fn cave_spider_poison(&mut self, player: usize) {
        let seconds = match self.world.difficulty {
            composter_world::Difficulty::Normal => 7,
            composter_world::Difficulty::Hard => 15,
            _ => return,
        };
        self.add_effect(
            Target::Player(player),
            EffectInstance::new(ids::POISON, seconds * 20, 0),
        );
    }

    #[cfg(test)]
    pub(super) fn cloud_count(&self) -> usize {
        self.clouds.len()
    }

    /// `BottleItem.use`: a glass bottle used while looking at a water source (within reach, with
    /// no solid block in the way) becomes a water bottle. True when it did.
    pub(super) fn try_fill_bottle(&mut self, i: usize, hand: Hand) -> bool {
        let slot = self.hand_slot(i, hand);
        let held = self.players[i].inventory[slot].clone();
        if held
            .as_ref()
            .is_none_or(|s| items::name(s.item) != Some("minecraft:glass_bottle"))
        {
            return false;
        }
        let p = &self.players[i];
        let rotation = p.rotation;
        let eye = [
            p.position.x,
            p.position.y + super::mining::eye_height(p.sneaking),
            p.position.z,
        ];
        let (sy, cy) = f64::from(rotation.yaw).to_radians().sin_cos();
        let (sp, cp) = f64::from(rotation.pitch).to_radians().sin_cos();
        let dir = [-sy * cp, -sp, cy * cp];
        let mut found = None;
        let mut t = 0.0;
        while t <= REACH {
            let at = [eye[0] + dir[0] * t, eye[1] + dir[1] * t, eye[2] + dir[2] * t];
            let pos = composter_world::BlockPos {
                x: at[0].floor() as i32,
                y: at[1].floor() as i32,
                z: at[2].floor() as i32,
            };
            if let Some(state) = self.block_at(pos) {
                if is_water_source(state) {
                    found = Some(pos);
                    break;
                }
                let solid = super::phys::state_boxes(state, super::phys::origin(pos))
                    .any(|b| (0..3).all(|a| b.min[a] <= at[a] && at[a] <= b.max[a]));
                if solid {
                    break;
                }
            }
            t += 0.05;
        }
        let Some(pos) = found else {
            return false;
        };
        // `Level.mayInteract` (spawn protection and the border) is checked on the water cell.
        if self.protected_spawn(i, pos) {
            return false;
        }
        let Some(water) = potion::potion_stack("potion", "water", 1) else {
            return false;
        };
        let at = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + 0.5,
            z: f64::from(pos.z) + 0.5,
        };
        self.emit_sound("minecraft:item.bottle.fill", at, 1.0, 1.0);
        if self.players[i].game_mode == GameMode::Creative {
            return true;
        }
        self.consume_hand_item(i, hand);
        if self.players[i].inventory[slot].is_none() {
            self.players[i].put_slot(Slot::Inventory(slot as u8), Some(water));
        } else if super::inventory::add_to_main(&mut self.players[i], water.clone()) > 0 {
            self.throw_stack(i, water);
        }
        self.flush_slots(i);
        true
    }
}

/// How far a bottle reaches for water (`Player.blockInteractionRange`).
const REACH: f64 = 4.5;

fn is_water_source(state: composter_world::BlockState) -> bool {
    composter_data::blocks::name(state) == Some("minecraft:water")
        && composter_data::blocks::properties(state).any(|p| p == ("level", "0"))
}

/// `suspicious_stew_effects`: `[{id, duration}]`.
fn stew_effects(stack: &ItemStack) -> Vec<EffectInstance> {
    crate::item_wire::stew_effects(stack).unwrap_or_default().into_iter()
        .map(|(id, duration)| EffectInstance::new(id, duration, 0))
        .collect()
}

fn dist2(a: Position, b: Position) -> f64 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

impl Game {
    /// `Witch` ranged attack (`RangedAttackGoal(1.0, 60, 10)`): every 60 ticks a splash potion
    /// flies at the nearest player within 10 blocks, chosen like `Witch.performRangedAttack`.
    /// `Witch.aiStep`: the potion a witch drinks for itself (water breathing under water, fire
    /// resistance when burning, healing when hurt, swiftness against a far target) takes 32
    /// ticks and then gives its effects.
    pub(super) fn witch_drink(&mut self, id: i32) {
        let Some(mob) = self.mobs.get(&id) else {
            return;
        };
        if mob.appearance().health <= 0.0 {
            return;
        }
        if let Some((potion, until)) = mob.ai.drinking {
            if self.ticks < until {
                return;
            }
            if let Some(mob) = self.mobs.get_mut(&id) {
                mob.ai.drinking = None;
            }
            if let Some(stack) = potion::potion_stack("potion", potion, 1)
                && let Some(contents) = potion::contents_of(&stack)
            {
                for e in scaled_effects(&contents, 1.0) {
                    if is_instant(e.effect) {
                        self.apply_instant_effect(Target::Mob(id), e.effect, e.amplifier, 1.0);
                    } else {
                        self.add_effect(Target::Mob(id), e);
                    }
                }
            }
            return;
        }
        let eye = composter_world::BlockPos::new(
            mob.position.x.floor() as i32,
            (mob.position.y + mob.height * 0.85).floor() as i32,
            mob.position.z.floor() as i32,
        );
        let in_water = self
            .block_at(eye)
            .and_then(composter_data::blocks::fluid)
            .is_some_and(|f| f.kind == composter_data::blocks::FluidKind::Water);
        let (burning, health, max_health) = (
            mob.ai.fire_ticks > 0,
            mob.health,
            mob.attributes.health,
        );
        let has = |effect: u8| mob.has_effect(effect);
        let (breathing, fire_resistant, fast) = (
            has(ids::WATER_BREATHING),
            has(super::effects::ids::FIRE_RESISTANCE),
            has(super::effects::ids::SPEED),
        );
        let target_far = self.players.iter().any(|p| {
            p.loaded
                && !p.dead
                && !p.closing
                && matches!(p.game_mode, GameMode::Survival | GameMode::Adventure)
                && dist2(mob.position, p.position) <= 32.0 * 32.0
                && dist2(mob.position, p.position) > 121.0
        });
        let potion = if self.rng.next_f32() < 0.15 && in_water && !breathing {
            Some("water_breathing")
        } else if self.rng.next_f32() < 0.15 && burning && !fire_resistant {
            Some("fire_resistance")
        } else if self.rng.next_f32() < 0.05 && health < max_health {
            Some("healing")
        } else if self.rng.next_f32() < 0.5 && target_far && !fast {
            Some("swiftness")
        } else {
            None
        };
        if let Some(potion) = potion {
            let at = self.mobs[&id].position;
            let until = self.ticks + 32;
            self.mobs.get_mut(&id).expect("witch").ai.drinking = Some((potion, until));
            let pitch = 0.8 + self.rng.next_f32() * 0.4;
            self.emit_sound("minecraft:entity.witch.drink", at, 1.0, pitch);
        }
    }

    pub(super) fn witch_throw(&mut self, id: i32) {
        let Some(mob) = self.mobs.get(&id) else {
            return;
        };
        // A drinking witch does not throw (`Witch.performRangedAttack`).
        if mob.ai.drinking.is_some()
            || self.ticks < mob.next_attack_at
            || mob.appearance().health <= 0.0
        {
            return;
        }
        let from = Position {
            x: mob.position.x,
            y: mob.position.y + 1.62,
            z: mob.position.z,
        };
        let target = self
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.loaded
                    && !p.dead
                    && !p.closing
                    && matches!(p.game_mode, GameMode::Survival | GameMode::Adventure)
            })
            .map(|(i, p)| (i, dist2(from, p.position)))
            .filter(|(_, d)| *d <= 100.0)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((index, d2)) = target else {
            return;
        };
        let p = &self.players[index];
        let slow = super::effects::level(&p.effects, ids::SLOWNESS).is_none();
        let poisoned = super::effects::level(&p.effects, ids::POISON).is_some();
        let weak = super::effects::level(&p.effects, ids::WEAKNESS).is_some();
        let health = p.health;
        let (px, py, pz) = (p.position.x, p.position.y, p.position.z);
        let name = if d2 >= 64.0 && slow {
            "slowness"
        } else if health >= 8.0 && !poisoned {
            "poison"
        } else if d2 <= 9.0 && !weak && self.rng.next_f32() < 0.25 {
            "weakness"
        } else {
            "harming"
        };
        let (dx, dz) = (px - from.x, pz - from.z);
        let horizontal = (dx * dx + dz * dz).sqrt();
        let dy = py + 1.62 - 1.1 - from.y + horizontal * 0.2;
        let length = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0e-6);
        let speed = 0.75 / length;
        let velocity = crate::session::Velocity {
            x: dx * speed,
            y: dy * speed,
            z: dz * speed,
        };
        let Some(stack) = potion::potion_stack("splash_potion", name, 1) else {
            return;
        };
        self.launch_unowned_projectile(
            crate::session::ProjectileKind::SplashPotion,
            stack,
            from,
            velocity,
        );
        let ticks = self.ticks;
        if let Some(mob) = self.mobs.get_mut(&id) {
            mob.next_attack_at = ticks + 60;
        }
    }
}

//! Authoritative living entities, including spawned mobs with and without implemented goals.

use composter_data::{blocks, entities, items, tags};
use composter_world::{BlockPos, BlockState, EntityCommon, EntityData, EntityRecord, WORLD_MIN_Y};
use uuid::Uuid;

use super::combat::within_box_range;
use super::mining::eye_height;
use super::phys::{Bx, collide, ray_box, step_up, swept};
use super::{EntityState, Game, MAX_HORIZONTAL};
use crate::extension::DamageCause;
use crate::session::{
    ChickenVariant, EntityStatus, Face, GameMode, Hand, ItemStack, MobState, Position, Rotation,
    Velocity, ViewUpdate,
};

pub(super) mod behaviors;
mod allay;
mod api_props;
mod ambient;
mod cats;
mod creaking;
mod copper_golem;
pub(in crate::game) mod happy_ghast;
mod sulfur_cube;
mod farm;
pub(in crate::game) mod creaking_heart;
mod creeper;
pub(super) mod dragon;
pub(in crate::game) mod dragon_math;
mod fireballs;
pub(in crate::game) mod armadillo;
mod bats;
mod door_breaking;
pub(in crate::game) mod axolotl;
pub(in crate::game) mod dolphin;
pub(in crate::game) mod bee;
pub(in crate::game) mod llama;
pub(in crate::game) mod mount_screen;
pub(in crate::game) mod frog;
pub(in crate::game) mod sniffer;
pub(in crate::game) mod camel;
pub(in crate::game) mod strider;
pub(in crate::game) mod cat_goals;
pub(in crate::game) mod swim;
pub(in crate::game) mod buckets;
pub(in crate::game) mod breeding;
pub(in crate::game) mod breeze;
pub(in crate::game) mod fauna;
pub(in crate::game) mod fox;
pub(in crate::game) mod goat;
pub(in crate::game) mod shearing;
mod name_tag;
mod egg_data;
pub(in crate::game) mod targets;
pub(in crate::game) mod shulker;
mod golems;
pub(in crate::game) mod illagers;
mod ravager_crops;
mod illusioner;
pub(in crate::game) mod nautilus;
mod misc_mobs;
pub(in crate::game) mod parrot;
mod nether_mobs;
mod loot_contact;
pub(in crate::game) mod pathfinder;
mod panic;
mod rabbit;
mod zombie_egg;
mod random_pos;
mod alert;
mod turtle;
mod revenge;
mod hunting;
mod panda;
mod panda_goals;
mod avoid;
mod pathing;
mod patrols;
pub(in crate::game) mod pets;
pub(in crate::game) mod raids;
mod ranged_mobs;
pub(in crate::game) mod trader;
pub(super) mod villager;
mod village_life;
pub(in crate::game) mod warden;
pub(in crate::game) mod wither;

pub(in crate::game) use misc_mobs::MobWorld;
#[cfg(test)]
pub(in crate::game) use nether_mobs::barter_weight;

use creeper::Creeper;

/// `Zombie` follow range attribute: how far it notices a villager.
const ZOMBIE_FOLLOW_RANGE: f64 = 35.0;
pub(super) const BABY_TICKS: u32 = 24_000;
pub(super) const BREED_COOLDOWN: u32 = 6_000;
const LOVE_TICKS: u32 = 600;
const DEATH_TICKS: u64 = 20;
/// `LivingEntity.DEFAULT_BASE_GRAVITY`.
pub(super) const GRAVITY: f64 = 0.08;
/// `Attributes.SAFE_FALL_DISTANCE` (its default).
const SAFE_FALL_DISTANCE: f64 = 3.0;
/// `#minecraft:fall_damage_immune`.
const FALL_DAMAGE_IMMUNE: [&str; 18] = [
    "minecraft:copper_golem",
    "minecraft:iron_golem",
    "minecraft:snow_golem",
    "minecraft:shulker",
    "minecraft:allay",
    "minecraft:bat",
    "minecraft:bee",
    "minecraft:blaze",
    "minecraft:cat",
    "minecraft:chicken",
    "minecraft:ghast",
    "minecraft:happy_ghast",
    "minecraft:phantom",
    "minecraft:magma_cube",
    "minecraft:ocelot",
    "minecraft:parrot",
    "minecraft:wither",
    "minecraft:breeze",
];

pub(super) mod spawning;
pub(super) mod species;
mod wildlife;

use species::Ai;

pub(in crate::game) struct Mob {
    pub uuid: Uuid,
    pub(in crate::game) kind: u32,
    pub(super) name: &'static str,
    pub(in crate::game) chicken_variant: Option<ChickenVariant>,
    pub(in crate::game) attributes: entities::MobAttributes,
    pub position: Position,
    pub(in crate::game) rotation: Rotation,
    pub velocity: Velocity,
    pub(in crate::game) width: f64,
    pub(in crate::game) height: f64,
    pub(super) on_ground: bool,
    pub(in crate::game) health: f32,
    pub(in crate::game) baby_ticks: u32,
    pub(in crate::game) love_ticks: u32,
    /// The player who fed the animal into love mode (`Animal.loveCause`).
    pub(in crate::game) love_cause: Option<Uuid>,
    pub(in crate::game) breed_cooldown: u32,
    breed_progress: u32,
    pub(in crate::game) hurt_at: u64,
    pub(in crate::game) last_hurt: f32,
    pub(in crate::game) remove_at: Option<u64>,
    pub(in crate::game) next_attack_at: u64,
    pub(in crate::game) wander_until: u64,
    pub(in crate::game) heading: Option<f64>,
    pub synced: EntityState,
    pub synced_appearance: MobState,
    /// Slime size (1, 2, 4), 0 for every other species.
    pub(in crate::game) size: u8,
    climbing: bool,
    pub(in crate::game) ai: Ai,
    /// `Mob.PersistenceRequired`: never despawns far from players.
    pub(in crate::game) persistence_required: bool,
    pub(super) can_pick_up_loot: bool,
    /// Ticks without a player within 32 blocks (`Mob.noActionTime`).
    pub(in crate::game) no_action_time: u32,
    /// Creeper-only state (`None` for every other species).
    creeper: Option<Creeper>,
    /// Ender dragon state (`None` for every other species).
    pub(in crate::game) dragon: Option<Box<dragon::Dragon>>,
    /// Villager and wandering trader state (`None` for every other species).
    pub(in crate::game) npc: Option<Box<villager::Npc>>,
    /// Warden state (`None` for every other species).
    pub(in crate::game) warden: Option<Box<warden::Warden>>,
    /// Wither state (`None` for every other species).
    pub(in crate::game) wither: Option<Box<wither::Wither>>,
    /// `Entity.DATA_TICKS_FROZEN` (powder snow freezing; saved as `TicksFrozen`).
    pub(in crate::game) ticks_frozen: i32,
    /// `Entity.tickCount` as far as the freeze damage interval needs it.
    pub(in crate::game) freeze_age: u32,
    /// Stored fields the model keeps only to write them back.
    pub(super) common: EntityCommon,
    /// The mob effects (`active_effects`).
    pub(in crate::game) effects: Vec<composter_world::EffectInstance>,
    /// State of the skeletons, nether mobs, illagers, guardians, phantoms and golems.
    pub(in crate::game) beh: behaviors::Beh,
}

/// `TicksFrozen` of a saved mob.
fn stored_ticks_frozen(common: &EntityCommon) -> i32 {
    match common.extra.get("TicksFrozen") {
        Some(composter_nbt::Tag::Int(t)) => (*t).max(0),
        _ => 0,
    }
}

impl Mob {
    /// `Mob.isNoAi` (the stored `NoAI` flag): no goals and no travel, only the base tick.
    pub(in crate::game) fn no_ai(&self) -> bool {
        matches!(self.common.extra.get("NoAI"), Some(composter_nbt::Tag::Byte(b)) if *b != 0)
    }

    pub(in crate::game) fn has_effect(&self, effect: u8) -> bool {
        self.effects.iter().any(|e| e.effect == effect)
    }

    pub(in crate::game) fn name(&self) -> &'static str {
        self.name
    }

    pub fn state(&self) -> EntityState {
        EntityState {
            position: self.position,
            rotation: self.rotation,
            on_ground: self.on_ground,
        }
    }

    pub fn appearance(&self) -> MobState {
        MobState {
            kind: self.kind,
            health: self.health,
            max_health: self.attributes.health,
            baby: self.baby_ticks != 0,
            chicken_variant: self.chicken_variant,
            size: self.size,
            climbing: self.climbing,
            burning: self.ai.fire_ticks > 0,
            ticks_frozen: self.ticks_frozen,
            invisible: self.has_effect(super::effects::ids::INVISIBILITY),
            glowing: self.has_effect(super::effects::ids::GLOWING),
            creeper: self.creeper.map(|c| c.state()),
            dragon_phase: self.dragon.as_ref().map(|d| d.phase.id()),
            npc: self.npc.as_ref().map(|n| n.state()),
            pose: {
                let mut pose = self.beh.pose();
                pose.variant = self.species_variant();
                if let Some((class, sounds)) = sound_variants(self.name) {
                    use crate::session::ExtraValue;
                    // Java 26.3 dynamic registry order, not Bedrock enum order.
                    let key = self.common.extra.get_str("sound_variant").unwrap_or("classic");
                    let sound = key.strip_prefix("minecraft:").unwrap_or(key);
                    let index = sounds.iter().position(|s| *s == sound)
                        .or_else(|| sounds.iter().position(|s| *s == "classic")).unwrap_or(0);
                    pose = pose.with_extra(class, "DATA_SOUND_VARIANT_ID", ExtraValue::Registry(index as i32));
                    if matches!(class, "Pig" | "Cow") {
                        let key = self.common.extra.get_str("variant").unwrap_or("temperate");
                        let climate = match variant_from_id(key) {
                            ChickenVariant::Cold => 0,
                            ChickenVariant::Temperate => 1,
                            ChickenVariant::Warm => 2,
                        };
                        pose = pose.with_extra(class, "DATA_VARIANT_ID", ExtraValue::Registry(climate));
                    }
                }
                pose.pet = self.pet_appearance();
                pose.carried = self.carried_block().map(|s| s.0);
                if self.name == goat::NAME {
                    let (left, right) = self.goat_horns();
                    pose.goat = Some((self.screaming_goat(), left, right));
                    pose.ramming = matches!(self.beh.goat.ram, goat::Ram::Charge { .. });
                }
                if self.name == shulker::NAME {
                    pose.species = self.shulker_pose();
                }
                if self.name == breeze::NAME {
                    pose.species = self.breeze_pose();
                }
                if let Some(species) = self.fauna_pose() {
                    pose.species = species;
                }
                if mount_screen::has_mount_screen(self.name) {
                    // The screen is available to tame mounts. Donkeys and mules,
                    // not only llamas, can gain a chest after their initial spawn.
                    pose = pose.with_flag(28, self.tamed()); // ActorFlags::TAMED
                    if llama::is_llama(self.name)
                        || matches!(self.name, "minecraft:donkey" | "minecraft:mule")
                    {
                        pose = self.pack_animal_pose(pose);
                    }
                }
                if self.name == frog::NAME {
                    pose = self.frog_data(pose);
                }
                pose = self.nautilus_data(pose);
                if self.name == sulfur_cube::NAME {
                    pose = self.cube_data(pose);
                }
                if self.name == copper_golem::NAME {
                    pose = self.copper_golem_data(pose);
                }
                if self.name == happy_ghast::NAME {
                    pose = self.ghast_data(pose);
                }
                if self.name == "minecraft:creaking" {
                    pose = self.creaking_data(pose);
                }
                if self.name == buckets::TROPICAL_FISH {
                    pose.tropical_fish = Some(self.tropical_look());
                }
                if self.name == sniffer::NAME {
                    pose = self.sniffer_data(pose);
                }
                if camel::is_camel(self.name) {
                    pose = self.camel_data(pose);
                }
                if self.name == strider::NAME {
                    pose = self.strider_data(pose);
                }
                if self.name == "minecraft:cat" {
                    pose = self.cat_data(pose);
                }
                if self.name == "minecraft:panda" {
                    pose = self.panda_data(pose);
                }
                if self.name == "minecraft:ocelot" {
                    // `Ocelot.DATA_TRUSTING`.
                    pose = pose.with_extra("Ocelot", "DATA_TRUSTING", crate::session::ExtraValue::Bool(self.flag("Trusting")));
                }
                if self.name == dolphin::NAME {
                    pose = self.dolphin_data(pose);
                }
                pose = self.bucket_data(pose);
                if self.saddled() {
                    // `ActorFlags::SADDLED`.
                    pose = pose.with_flag(8, true);
                }
                if self.species() == Some(species::Species::Bat) {
                    pose = pose.with_extra("Bat", "DATA_ID_FLAGS", crate::session::ExtraValue::Byte(self.bat_flags()));
                    pose = pose.with_flag(23, self.ai.bat_resting);
                }
                if self.name == allay::NAME {
                    use crate::session::ExtraValue::Bool;
                    pose.dancing = self.beh.allay.dancing;
                    let dancing = pose.dancing;
                    pose = pose
                        .with_extra("Allay", "DATA_DANCING", Bool(dancing))
                        .with_extra("Allay", "DATA_CAN_DUPLICATE", Bool(!self.beh.allay.duplication_blocked));
                }
                if self.ai.arrows > 0 {
                    pose = pose.with_extra(
                        "LivingEntity",
                        "DATA_ARROW_COUNT_ID",
                        crate::session::ExtraValue::Int(self.ai.arrows),
                    );
                }
                if let Some(w) = &self.wither {
                    use crate::session::ExtraValue::Int;
                    pose = pose
                        .with_extra("WitherBoss", "DATA_TARGET_A", Int(w.targets[0]))
                        .with_extra("WitherBoss", "DATA_TARGET_B", Int(w.targets[1]))
                        .with_extra("WitherBoss", "DATA_TARGET_C", Int(w.targets[2]))
                        .with_extra("WitherBoss", "DATA_ID_INV", Int(w.invul));
                }
                if let Some(w) = &self.warden {
                    pose.warden_pose = w.pose_id();
                    pose.sonic_boom = w.sonic_boom();
                    pose.anger_level = w.client_anger();
                }
                pose
            },
            custom_name: self.common.custom_name(),
            name_visible: self.common.custom_name_visible(),
        }
    }

    /// Width and height of a mob that may use a portal; `None` for one that is dying.
    pub(in crate::game) fn portal_body(&self) -> Option<(f64, f64)> {
        self.alive().then_some((self.width, self.height))
    }

    pub fn alive(&self) -> bool {
        self.health > 0.0 && self.remove_at.is_none()
    }

    pub fn bbox(&self) -> Bx {
        if let Some(d) = &self.dragon {
            return d.union_box();
        }
        let scale = if self.baby_ticks == 0 || self.name == sulfur_cube::NAME { 1.0 } else { 0.5 };
        let scale = if self.size > 0 {
            scale * f64::from(self.size)
        } else {
            scale
        };
        Bx::around(self.position, self.width * scale, self.height * scale)
    }

    fn food(&self) -> Option<&'static str> {
        match self.name {
            "minecraft:cow" | "minecraft:mooshroom" => Some("cow_food"),
            "minecraft:sheep" => Some("sheep_food"),
            "minecraft:pig" => Some("pig_food"),
            "minecraft:chicken" => Some("chicken_food"),
            _ => None,
        }
    }

    fn melee_hostile(&self) -> bool {
        matches!(
            self.name,
            "minecraft:zombie" | "minecraft:husk" | "minecraft:creeper"
        )
    }
}

/// The `TemptGoal` speed modifier of the species that follow food.
fn tempt_speed(name: &str) -> f64 {
    match name {
        "minecraft:cow" | "minecraft:mooshroom" => 1.25,
        "minecraft:pig" => 1.2,
        "minecraft:sheep" => 1.1,
        _ => 1.0,
    }
}

/// Keys in the order of the synced 26.3 sound-variant registries.
pub(in crate::game) fn sound_variants(name: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match name {
        "minecraft:cat" => ("Cat", &["classic", "royal"]),
        "minecraft:chicken" => ("Chicken", &["classic", "picky"]),
        "minecraft:cow" => ("Cow", &["classic", "moody"]),
        "minecraft:pig" => ("Pig", &["big", "classic", "mini"]),
        "minecraft:wolf" => ("Wolf", &["angry", "big", "classic", "cute", "grumpy", "puglin", "sad"]),
        _ => return None,
    })
}

pub(in crate::game) fn variant_id(variant: ChickenVariant) -> &'static str {
    match variant {
        ChickenVariant::Temperate => "minecraft:temperate",
        ChickenVariant::Cold => "minecraft:cold",
        ChickenVariant::Warm => "minecraft:warm",
    }
}

pub(in crate::game) fn variant_from_id(id: &str) -> ChickenVariant {
    match id.strip_prefix("minecraft:").unwrap_or(id) {
        "cold" => ChickenVariant::Cold,
        "warm" => ChickenVariant::Warm,
        _ => ChickenVariant::Temperate,
    }
}

impl Mob {
    /// What the entity storage keeps of this mob; `None` for one that is dying or dead.
    pub(super) fn to_record(&self, now: u64) -> Option<EntityRecord> {
        if self.health <= 0.0 || self.remove_at.is_some() {
            return None;
        }
        let ageable = self.food().is_some()
            || wildlife::ageable(self.name)
            || self.npc.as_ref().is_some_and(|n| n.villager);
        let hurt_left = 10u64.saturating_sub(now.saturating_sub(self.hurt_at));
        let mut common = self.common.clone();
        if self.name == "minecraft:rabbit" {
            common.extra.insert("MoreCarrotTicks", self.rabbit_food());
        }
        if self.effects.is_empty() {
            common.extra.0.remove("active_effects");
        } else {
            common.extra.insert(
                "active_effects",
                composter_data::alchemy::effects_to_nbt(&self.effects),
            );
        }
        Some(EntityRecord {
            id: self.name.to_string(),
            uuid: self.uuid,
            position: [self.position.x, self.position.y, self.position.z],
            motion: [self.velocity.x, self.velocity.y, self.velocity.z],
            rotation: [self.rotation.yaw, self.rotation.pitch],
            on_ground: self.on_ground,
            common: {
                let mut common = common;
                common.fire = self.ai.fire_ticks.min(i16::MAX as u32) as i16;
                if self.ticks_frozen > 0 {
                    common.extra.insert("TicksFrozen", self.ticks_frozen);
                } else {
                    common.extra.0.remove("TicksFrozen");
                }
                if let Some(c) = &self.creeper {
                    c.store(&mut common);
                }
                if let Some(d) = &self.dragon {
                    d.store(&mut common);
                }
                if self.name == allay::NAME {
                    common.extra.insert("DuplicationCooldown", self.beh.allay.duplication_cooldown);
                    self.beh.allay.store_inventory(&mut common.extra);
                }
                if let Some(n) = &self.npc {
                    n.store(&mut common.extra);
                }
                if let Some(w) = &self.warden {
                    w.store(&mut common);
                }
                if let Some(w) = &self.wither {
                    w.store(&mut common);
                }
                if self.ai.can_break_doors {
                    common.extra.insert("CanBreakDoors", composter_nbt::Tag::Byte(1));
                } else {
                    common.extra.0.remove("CanBreakDoors");
                }
                if self.species() == Some(species::Species::Bat) {
                    common.extra.insert("BatFlags", composter_nbt::Tag::Byte(self.bat_flags() as i8));
                }
                self.store_behavior(now, &mut common);
                common
            },
            data: EntityData::Mob {
                health: self.health,
                hurt_time: if self.last_hurt > 0.0 {
                    hurt_left as i16
                } else {
                    0
                },
                death_time: 0,
                persistence_required: self.persistence_required,
                can_pick_up_loot: self.can_pick_up_loot,
                age: ageable.then(|| {
                    if self.baby_ticks > 0 {
                        -(self.baby_ticks.min(i32::MAX as u32) as i32)
                    } else {
                        self.breed_cooldown.min(i32::MAX as u32) as i32
                    }
                }),
                in_love: ageable.then_some(self.love_ticks as i32),
                variant: self.chicken_variant.map(|v| variant_id(v).to_string()),
                size: (self.size > 0).then(|| i32::from(self.size) - 1),
            },
        })
    }

    /// Vanilla `Mob.removeWhenFarAway`: every simulated species except the land animals.
    pub(in crate::game) fn removable_when_far(&self) -> bool {
        // `Ocelot.removeWhenFarAway`: `!isTrusting() && tickCount > 2400` (`beh.age` counts the ticks of an ocelot).
        (species::can_despawn(self.name)
            || (self.name == "minecraft:ocelot" && !self.flag("Trusting") && self.beh.age > 2400))
            && !self.persistence_required
            && self.beh.raid_id.is_none()
    }
}

pub(in crate::game) fn distance_squared(a: Position, b: Position) -> f64 {
    (a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)
}

impl Game {
    /// Spawn a known living entity at feet coordinates in a loaded chunk.
    pub(super) fn spawn_mob(&mut self, kind: u32, position: Position) -> Option<i32> {
        let id = self.create_fresh_mob(kind, position)?;
        let reason = self.spawn_reason.take();
        self.publish_mob_spawn(id, position, reason)
    }

    pub(super) fn valid_mob_position(&self, position: Position) -> bool {
        [position.x, position.y, position.z].iter().all(|v| v.is_finite())
            && position.x.abs() <= MAX_HORIZONTAL
            && position.z.abs() <= MAX_HORIZONTAL
            && (f64::from(self.chunks.y_range.0)..f64::from(self.chunks.y_range.1))
                .contains(&position.y)
            && self.chunks.is_loaded(position.chunk())
    }

    /// Create the entity before its spawn callback: a spawner can still supply equipment.
    pub(super) fn create_fresh_mob(&mut self, kind: u32, position: Position) -> Option<i32> {
        let attributes = entities::mob(kind)?;
        if !self.valid_mob_position(position) {
            return None;
        }
        let rotation = Rotation {
            yaw: self.rng.next_f32() * 360.0 - 180.0,
            pitch: 0.0,
        };
        let state = EntityState {
            position,
            rotation,
            on_ground: false,
        };
        let name = entities::name(kind)?;
        let chicken_variant = (name == "minecraft:chicken").then_some(ChickenVariant::Temperate);
        let appearance = MobState {
            kind,
            health: attributes.health,
            max_health: attributes.health,
            baby: false,
            chicken_variant,
            size: 0,
            climbing: false,
            burning: false,
            ticks_frozen: 0,
            invisible: false,
            glowing: false,
            creeper: (name == "minecraft:creeper").then(|| Creeper::default().state()),
            dragon_phase: None,
            npc: None,
            pose: Default::default(),
            custom_name: None,
            name_visible: false,
        };
        let id = if name == "minecraft:ender_dragon" {
            self.alloc_dragon_ids()
        } else {
            self.alloc_entity_id()
        };
        let dragon = (name == "minecraft:ender_dragon")
            .then(|| Box::new(dragon::Dragon::new(self.rng.next_u64() as i64, position)));
        let mut mob = Mob {
            uuid: self.rng.uuid(),
            kind,
            name,
            chicken_variant,
            attributes,
            position,
            rotation,
            velocity: Velocity::default(),
            width: f64::from(entities::width(kind)?),
            height: f64::from(entities::height(kind)?),
            on_ground: false,
            health: attributes.health,
            baby_ticks: 0,
            love_ticks: 0,
            love_cause: None,
            breed_cooldown: 0,
            breed_progress: 0,
            hurt_at: 0,
            last_hurt: 0.0,
            remove_at: None,
            next_attack_at: 0,
            wander_until: self.ticks + u64::from(self.rng.below(40)),
            heading: None,
            synced: state,
            synced_appearance: appearance.clone(),
            ticks_frozen: appearance.ticks_frozen,
            freeze_age: 0,
            persistence_required: false,
            // Constructor defaults only: restoring a record (including
            // an explicit false) must not silently re-enable pickup.
            can_pick_up_loot: matches!(name, "minecraft:fox" | "minecraft:villager" | "minecraft:piglin"),
            no_action_time: 0,
            common: EntityCommon::default(),
            size: 0,
            climbing: false,
            ai: Ai::default(),
            effects: Vec::new(),
            beh: behaviors::Beh::default(),
            creeper: (name == "minecraft:creeper").then(Creeper::default),
            dragon,
            npc: None,
            warden: None,
            wither: None,
        };
        mob.warden = (name == "minecraft:warden").then(|| Box::new(warden::Warden::fresh()));
        mob.wither = (name == wither::NAME)
            .then(|| Box::new(wither::Wither::new(self.rng.uuid(), rotation.yaw)));
        mob.init_species(&mut self.rng);
        mob.init_riding(&mut self.rng);
        mob.npc = self.new_npc(name, position);
        self.mobs.insert(id, mob);
        self.init_wild(id);
        let mob = self.mobs.get_mut(&id)?;
        mob.synced_appearance = mob.appearance();
        Some(id)
    }

    pub(super) fn publish_mob_spawn(
        &mut self, id: i32, position: Position, reason: Option<&'static str>,
    ) -> Option<i32> {
        let mut event = crate::extension::Event::MobSpawn {
            entity_id: id,
            position,
            reason,
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(
            event,
            crate::extension::Event::MobSpawn {
                cancelled: true,
                ..
            }
        ) {
            self.mobs.remove(&id);
            return None;
        }
        Some(id)
    }

    /// Brings a stored mob back to life with a fresh entity id and its saved UUID.
    pub(super) fn restore_mob(&mut self, mut record: EntityRecord) -> Option<i32> {
        let EntityData::Mob {
            health,
            persistence_required,
            can_pick_up_loot,
            age,
            in_love,
            variant,
            size,
            ..
        } = record.data
        else {
            return None;
        };
        let kind = entities::id(&record.id)?;
        let mut attributes = entities::mob(kind)?;
        pets::apply_stored(&mut attributes, &record.common.extra);
        let clamp = |v: f64, limit: f64| v.clamp(-limit, limit);
        let position = Position {
            x: clamp(record.position[0], MAX_HORIZONTAL),
            y: clamp(record.position[1], 2.0e7),
            z: clamp(record.position[2], MAX_HORIZONTAL),
        };
        let rotation = Rotation {
            yaw: record.rotation[0],
            pitch: record.rotation[1],
        };
        let name = entities::name(kind)?;
        let chicken_variant = (name == "minecraft:chicken").then(|| {
            variant
                .as_deref()
                .map_or(ChickenVariant::Temperate, variant_from_id)
        });
        let health = if health.is_finite() && health > 0.0 {
            health.min(attributes.health)
        } else {
            attributes.health
        };
        let (baby_ticks, breed_cooldown) = match age {
            Some(a) if a < 0 => (a.unsigned_abs(), 0),
            Some(a) => (0, a as u32),
            None => (0, 0),
        };
        let passengers = std::mem::take(&mut record.common.passengers);
        let mut common = record.common;
        let creeper = (name == "minecraft:creeper").then(|| Creeper::load(&mut common));
        let state = EntityState {
            position,
            rotation,
            on_ground: record.on_ground,
        };
        let appearance = MobState {
            kind,
            health,
            max_health: attributes.health,
            baby: baby_ticks != 0,
            chicken_variant,
            size: 0,
            climbing: false,
            burning: common.fire > 0,
            ticks_frozen: stored_ticks_frozen(&common),
            invisible: false,
            glowing: false,
            creeper: creeper.map(|c| c.state()),
            dragon_phase: None,
            npc: None,
            pose: Default::default(),
            custom_name: common.custom_name(),
            name_visible: common.custom_name_visible(),
        };
        let id = if name == "minecraft:ender_dragon" {
            self.alloc_dragon_ids()
        } else {
            self.alloc_entity_id()
        };
        let dragon = (name == "minecraft:ender_dragon")
            .then(|| Box::new(dragon::Dragon::new(self.rng.next_u64() as i64, position)));
        let mut mob = Mob {
            uuid: record.uuid,
            kind,
            name,
            chicken_variant,
            attributes,
            position,
            rotation,
            velocity: Velocity {
                x: record.motion[0],
                y: record.motion[1],
                z: record.motion[2],
            },
            width: f64::from(entities::width(kind)?),
            height: f64::from(entities::height(kind)?),
            on_ground: record.on_ground,
            health,
            baby_ticks,
            love_ticks: in_love.unwrap_or(0).max(0) as u32,
            love_cause: None,
            breed_cooldown,
            breed_progress: 0,
            hurt_at: 0,
            last_hurt: 0.0,
            remove_at: None,
            next_attack_at: 0,
            wander_until: self.ticks + u64::from(self.rng.below(40)),
            heading: None,
            synced: state,
            synced_appearance: appearance.clone(),
            ticks_frozen: appearance.ticks_frozen,
            freeze_age: 0,
            persistence_required,
            can_pick_up_loot,
            no_action_time: 0,
            ai: Ai::default(),
            common,
            size: 0,
            climbing: false,
            effects: Vec::new(),
            beh: behaviors::Beh::default(),
            creeper,
            dragon,
            npc: None,
            warden: None,
            wither: None,
        };
        mob.wither = (name == wither::NAME).then(|| {
            Box::new(wither::Wither::load(&mob.common, self.rng.uuid(), rotation.yaw))
        });
        if let Some(d) = &mut mob.dragon {
            d.load(&mut mob.common);
        }
        mob.load_behavior(self.ticks);
        if name == allay::NAME {
            let cooldown = match mob.common.extra.get("DuplicationCooldown") {
                Some(composter_nbt::Tag::Long(value)) => *value,
                Some(composter_nbt::Tag::Int(value)) => i64::from(*value),
                _ => 0,
            };
            mob.beh.allay.set_cooldown(cooldown);
            mob.beh.allay.load_inventory(&mob.common.extra);
        }
        mob.ai.can_break_doors = matches!(mob.common.extra.get("CanBreakDoors"), Some(composter_nbt::Tag::Byte(b)) if *b != 0);
        if mob.species() == Some(species::Species::Bat) {
            mob.ai.bat_resting = matches!(mob.common.extra.get("BatFlags"), Some(composter_nbt::Tag::Byte(f)) if f & 1 != 0);
        }
        mob.warden = (name == "minecraft:warden").then(|| Box::new(warden::Warden::load(&mob.common)));
        if matches!(name, "minecraft:villager" | "minecraft:wandering_trader") {
            mob.npc = Some(Box::new(villager::Npc::load(
                name == "minecraft:villager",
                &mob.common.extra,
            )));
        }
        if name == "minecraft:slime" || name == "minecraft:magma_cube" {
            mob.set_slime_size(size.map_or(1, |s| (s + 1).clamp(1, 127)) as u8);
            mob.health = health.min(mob.attributes.health);
        }
        mob.effects = composter_data::alchemy::effects_from_nbt(mob.common.extra.get("active_effects"));
        mob.ai.fire_ticks = u32::try_from(mob.common.fire.max(0)).unwrap_or(0);
        mob.synced_appearance = mob.appearance();
        self.mobs.insert(id, mob);
        let unrestored = self.restore_riders(id, passengers);
        self.mobs.get_mut(&id)?.common.passengers = unrestored;
        Some(id)
    }

    /// Heals a mob (`LivingEntity.heal`), up to its maximum health.
    pub(super) fn mob_heal(&mut self, id: i32, amount: f32) {
        if let Some(mob) = self.mobs.get_mut(&id)
            && mob.health > 0.0
            && amount > 0.0
        {
            mob.health = (mob.health + amount).min(mob.attributes.health);
        }
    }

    /// Magic or wither damage to a mob: no armor, no knockback, no invulnerability window
    /// (effect damage ticks come at long intervals). True if it did damage.
    pub(super) fn mob_effect_damage(&mut self, id: i32, amount: f32) -> bool {
        let Some(mob) = self.mobs.get_mut(&id) else {
            return false;
        };
        if mob.health <= 0.0 || mob.remove_at.is_some() || amount <= 0.0 {
            return false;
        }
        mob.health = (mob.health - amount).max(0.0);
        mob.last_hurt = amount;
        mob.hurt_at = self.ticks;
        if mob.health > 0.0 {
            self.mob_status(id, EntityStatus::Hurt);
        } else if !self.try_mob_totem(id) {
            self.kill_mob(id, false);
        }
        true
    }

    pub(super) fn use_spawn_egg(
        &mut self,
        i: usize,
        hand: Hand,
        clicked: BlockPos,
        face: Face,
        state: BlockState,
    ) -> bool {
        let Some(kind) = self.players[i].inventory[self.hand_slot(i, hand)]
            .as_ref()
            .and_then(|item| entities::spawn_egg(item.item))
        else {
            return false;
        };
        let mode = self.players[i].game_mode;
        if matches!(
            blocks::name(state),
            Some(super::spawners::SPAWNER | super::trial_spawner::TRIAL_SPAWNER)
        ) && matches!(mode, GameMode::Creative | GameMode::Survival)
        {
            return self.use_spawn_egg_on_spawner(i, hand, clicked, kind);
        }
        if !matches!(mode, GameMode::Creative | GameMode::Survival)
            || matches!(
                blocks::name(state),
                Some("minecraft:spawner" | "minecraft:trial_spawner")
            )
        {
            return false;
        }
        let cell = if blocks::collision_boxes(state).is_empty() {
            clicked
        } else {
            face.offset(clicked)
        };
        let moved_up = cell != clicked && face == Face::Up;
        let [x, y, z] = [f64::from(cell.x), f64::from(cell.y), f64::from(cell.z)];
        let mut position = Position {
            x: x + 0.5,
            y: y + 1.0,
            z: z + 0.5,
        };
        let region = Bx {
            min: [x, if moved_up { y - 1.0 } else { y }, z],
            max: [x + 1.0, y + 1.0, z + 1.0],
        };
        let body = Bx::around(
            position,
            f64::from(entities::width(kind).unwrap_or(0.0)),
            f64::from(entities::height(kind).unwrap_or(0.0)),
        );
        let mut obstacles = Vec::new();
        self.gather_collision(&region, None, &mut obstacles);
        obstacles.retain(|shape| shape.intersects(&region));
        let down = if moved_up { -2.0 } else { -1.0 };
        position.y += collide(&body, [0.0, down, 0.0], &obstacles)[1];
        self.spawn_from_egg(i, hand, kind, position, cell)
    }

    pub(super) fn spawn_from_egg(
        &mut self, i: usize, hand: Hand, kind: u32, position: Position, cell: BlockPos,
    ) -> bool {
        let Some(stack) = self.players[i].inventory[self.hand_slot(i, hand)].clone() else {
            return false;
        };
        let previous = self.spawn_reason.replace("SPAWNER_EGG");
        let spawned = matches!(self.spawn_egg_mob(kind, &stack, position), Ok(Some(_)));
        self.spawn_reason = previous;
        if !spawned { return false; }
        self.consume_hand_item(i, hand);
        self.game_event(
            super::sculk::GameEvent::EntityPlace,
            [f64::from(cell.x) + 0.5, f64::from(cell.y) + 0.5, f64::from(cell.z) + 0.5],
            super::sculk::Source::entity(self.players[i].profile.uuid),
        );
        true
    }

    /// A right click on a mob; `player_interacted_with_entity` when it did something, with the stack
    /// the hand held before.
    pub(super) fn interact_mob(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
        location: Option<[f64; 3]>,
    ) {
        let item = self.players[i].inventory[self.hand_slot(i, hand)].clone();
        self.interact_ok = false;
        self.interact_mob_inner(i, target, hand, location);
        if std::mem::take(&mut self.interact_ok) && i < self.players.len() {
            self.trigger_interacted_with_entity(i, target, item);
        }
    }

    fn interact_mob_inner(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
        location: Option<[f64; 3]>,
    ) {
        let p = &self.players[i];
        if !p.loaded
            || p.closing
            || p.dead
            || p.game_mode == GameMode::Spectator
            || !p.visible.contains(&target)
        {
            return;
        }
        if self.listening() {
            // PlayerInteractAtEntityEvent (with a click point) then PlayerInteractEntityEvent; either can cancel.
            let uuid = self.players[i].profile.uuid.to_string();
            let at = location.unwrap_or([0.0; 3]);
            let mut nums = vec![
                f64::from(target),
                f64::from(u8::from(hand == Hand::Off)),
                f64::from(u8::from(location.is_some())),
                at[0],
                at[1],
                at[2],
            ];
            if self.occur("player_interact_entity", vec![uuid], &mut nums) {
                return;
            }
        }
        // `Mob.interact` and `Player.interactOn` hand a name tag to the living entity first.
        if self.use_name_tag(i, target, hand) {
            self.interact_ok = true;
            return;
        }
        if self.vehicles.contains_key(&target) {
            self.interact_vehicle(i, target, hand);
            return;
        }
        if let Some(special) = self.specials.get(&target) {
            let p = &self.players[i];
            let eye = Position {
                y: p.position.y + eye_height(p.sneaking),
                ..p.position
            };
            let reach = if p.game_mode == GameMode::Creative {
                8.0
            } else {
                6.0
            };
            let near = within_box_range(eye, special.bbox(), reach);
            if near && self.interact_special(i, target, false) {
                self.interact_ok = true;
            }
            return;
        }
        if self.hangings.contains_key(&target) {
            let p = &self.players[i];
            let eye = Position {
                y: p.position.y + eye_height(p.sneaking),
                ..p.position
            };
            let reach = if p.game_mode == GameMode::Creative {
                8.0
            } else {
                6.0
            };
            if within_box_range(eye, self.hangings[&target].bbox(), reach) {
                self.interact_hanging(i, target, hand, location);
            }
            return;
        }
        if self.mobs.get(&target).is_some_and(|m| m.name == allay::NAME)
            && self.interact_allay(i, target, hand)
        {
            self.interact_ok = true;
            return;
        }
        if self.mobs.get(&target).is_some_and(|m| m.name == "minecraft:panda")
            && let Some(done) = self.panda_interact_early(target)
        {
            self.interact_ok = done;
            return;
        }
        if self.interact_ride_mob(i, target, hand) {
            self.interact_ok = true;
            return;
        }
        let p = &self.players[i];
        let held_item = p.inventory[self.hand_slot(i, hand)]
            .as_ref()
            .map(|stack| stack.item);
        if self.mobs.get(&target).is_some_and(|m| m.npc.is_some())
            && held_item.is_none_or(|h| entities::spawn_egg(h).is_none())
        {
            let eye = Position {
                y: p.position.y + eye_height(p.sneaking),
                ..p.position
            };
            let reach = if p.game_mode == GameMode::Creative {
                8.0
            } else {
                6.0
            };
            let mob = &self.mobs[&target];
            if mob.health > 0.0 && within_box_range(eye, mob.bbox(), reach) {
                self.interact_ok = self.interact_npc(i, target);
            }
            return;
        }
        let Some(held) = held_item else {
            return;
        };
        if let Some(done) = self.try_player_shear(i, target, hand) {
            self.interact_ok = done;
            return;
        }
        let p = &self.players[i];
        let cause = p.profile.uuid;
        let Some(mob) = self.mobs.get_mut(&target) else {
            return;
        };
        let eye = Position {
            y: p.position.y + eye_height(p.sneaking),
            ..p.position
        };
        let reach = if p.game_mode == GameMode::Creative {
            8.0
        } else {
            6.0
        };
        if mob.health <= 0.0 || !within_box_range(eye, mob.bbox(), reach) {
            return;
        }
        if mob.creeper.is_some()
            && matches!(
                items::name(held),
                Some("minecraft:flint_and_steel" | "minecraft:fire_charge")
            )
        {
            if self.ignite_creeper(target) {
                self.interact_ok = true;
                self.wear_igniter(i, hand);
            }
            return;
        }
        match (mob.name, items::name(held)) {
            ("minecraft:sheep", Some(dye)) if shearing::dye_item_color(dye).is_some() => {
                let color = shearing::dye_item_color(dye).unwrap_or(0);
                self.interact_ok = self.dye_sheep(i, target, hand, color);
                return;
            }
            ("minecraft:piglin", Some("minecraft:gold_ingot")) => {
                self.interact_ok = self.piglin_try_barter(i, target, hand);
                return;
            }
            (dolphin::NAME, Some(_)) if tags::item_has_tag(held, "minecraft:fishes") => {
                self.interact_ok = self.feed_dolphin(i, target, hand);
                return;
            }
            ("minecraft:panda", Some(_)) if tags::item_has_tag(held, "minecraft:panda_food") => {
                self.interact_ok = self.panda_feed(i, target, hand);
                return;
            }
            ("minecraft:ocelot", Some(_))
                if tags::item_has_tag(held, "minecraft:ocelot_food")
                    && !mob.flag("Trusting")
                    && distance_squared(p.position, mob.position) < 9.0 =>
            {
                self.interact_ok = self.feed_ocelot(i, target, hand);
                return;
            }
            ("minecraft:armadillo", Some("minecraft:brush")) => {
                self.interact_ok = self.brush_armadillo(i, target, hand);
                return;
            }
            ("minecraft:zombie_villager", Some("minecraft:golden_apple")) => {
                self.interact_ok = self.cure_zombie_villager(i, target, hand);
                return;
            }
            _ => {}
        }
        if wildlife::ageable(mob.name) && entities::spawn_egg(held) == Some(mob.kind) {
            // A spawn egg on an adult: a baby (a fox trusts the player who used the egg).
            let (kind, position, fox) = (mob.kind, mob.position, mob.name == fox::NAME);
            if let Some(baby) = self.spawn_baby_mob(kind, position) {
                if fox && let Some(m) = self.mobs.get_mut(&baby) {
                    m.fox_trust(cause);
                }
                self.interact_ok = true;
                self.consume_hand_item(i, hand);
            }
            return;
        }
        if Self::is_wild_food(mob.name, held) {
            self.interact_ok = self.feed_wild_animal(i, target, hand);
            return;
        }
        let Some(food) = mob.food().or(mob.npc.as_ref().map(|_| "")) else {
            return;
        };
        if entities::spawn_egg(held) == Some(mob.kind) {
            let (kind, position) = (mob.kind, mob.position);
            if self.spawn_baby_mob(kind, position).is_some() {
                self.interact_ok = true;
                self.consume_hand_item(i, hand);
            }
            return;
        }
        if food.is_empty() || !tags::item_has_tag(held, food) {
            return;
        }
        if mob.baby_ticks > 0 {
            // AgeableMob.ageUp receives a rounded-down number of seconds.
            mob.baby_ticks -= mob.baby_ticks / 200 * 20;
        } else if mob.love_ticks == 0 && mob.breed_cooldown == 0 {
            // `EntityEnterLoveModeEvent`: the food is eaten either way, a cancelled event only keeps the love away.
            if let Some(ticks) = self.love_mode_ticks(target, cause, LOVE_TICKS)
                && let Some(mob) = self.mobs.get_mut(&target)
            {
                mob.love_ticks = ticks;
                mob.love_cause = Some(cause);
                self.mob_status(target, EntityStatus::InLove);
            }
        } else {
            return;
        }
        self.interact_ok = true;
        self.consume_hand_item(i, hand);
    }

    pub(super) fn spawn_baby_mob(&mut self, kind: u32, position: Position) -> Option<i32> {
        let id = self.spawn_mob(kind, position)?;
        self.mobs.get_mut(&id).unwrap().baby_ticks = BABY_TICKS;
        Some(id)
    }

    pub(super) fn hatch_chicken(
        &mut self,
        kind: u32,
        position: Position,
        yaw: f32,
        variant: ChickenVariant,
    ) -> Option<i32> {
        let id = self.spawn_baby_mob(kind, position)?;
        let chick = self.mobs.get_mut(&id).unwrap();
        chick.rotation.yaw = yaw;
        chick.chicken_variant = Some(variant);
        Some(id)
    }

    pub(super) fn mob_status(&mut self, entity_id: i32, status: EntityStatus) {
        for p in &mut self.players {
            if p.visible.contains(&entity_id) {
                p.send(ViewUpdate::EntityStatus { entity_id, status });
            }
        }
    }

    pub(super) fn hurt_mob(&mut self, target: i32, source: Position, raw: f32) -> bool {
        self.hurt_mob_enchanted(target, source, raw, 0.0, 0)
    }

    /// `hurt_mob` for a melee hit: `knockback` is added to the base 0.4 strength (Knockback), and
    /// `looting` is the attacker's Looting level for the drops of a kill.
    pub(super) fn hurt_mob_enchanted(
        &mut self,
        target: i32,
        source: Position,
        raw: f32,
        knockback: f64,
        looting: u8,
    ) -> bool {
        if self.cube_hurt(target, source, raw) {
            return true;
        }
        let Some(mob) = self.mobs.get(&target) else {
            return false;
        };
        // The dragon only takes damage through `hurt_dragon` (players, explosions).
        if mob.health <= 0.0 || raw <= 0.0 || mob.dragon.is_some() {
            return false;
        }
        // `WitherBoss.hurtServer`: nothing while it charges; damage rushes its heads.
        if mob.wither.is_some() && !self.wither_accepts_hurt(target) {
            return false;
        }
        let Some(mob) = self.mobs.get(&target) else {
            return false;
        };
        // `Warden.isInvulnerableTo`: a warden that digs or emerges takes nothing.
        if mob.warden.is_some() && self.warden_buried(target) {
            return false;
        }
        // `Panda.hurtServer`: it stands up.
        if mob.name == "minecraft:panda" {
            self.mobs.get_mut(&target).unwrap().beh.fauna.panda.sitting = false;
        }
        let Some(mob) = self.mobs.get(&target) else {
            return false;
        };
        // Creaking.hurtServer: a heart-bound creaking takes no damage.
        if mob.home_pos().is_some() {
            let by_player = self.mob_attacker.is_some();
            return self.heart_bound_hurt(target, by_player);
        }
        let mut event = crate::extension::Event::MobDamage {
            entity_id: target,
            amount: raw,
            attacker: self.mob_attacker,
            cancelled: false,
        };
        self.fire(&mut event);
        let raw = match event {
            crate::extension::Event::MobDamage {
                cancelled: true, ..
            } => return false,
            crate::extension::Event::MobDamage { amount, .. } if amount.is_finite() => amount,
            _ => raw,
        };
        if self.mobs.get(&target).is_some_and(|m| m.name == axolotl::NAME) {
            self.axolotl_hurt(target, raw);
        }
        let Some(mob) = self.mobs.get_mut(&target) else {
            return false;
        };
        // `Armadillo.hurtServer`: a rolled up armadillo takes `(damage - 1) / 2`.
        let raw = if mob.armadillo_scared() {
            (raw - 1.0) / 2.0
        } else {
            raw
        };
        if raw <= 0.0 {
            return false;
        }
        let protected = mob.last_hurt > 0.0 && self.ticks.saturating_sub(mob.hurt_at) < 10;
        let amount = if protected {
            (raw - mob.last_hurt).max(0.0)
        } else {
            raw
        };
        if amount <= 0.0 {
            return false;
        }
        mob.last_hurt = raw;
        mob.beh.fauna.panic_hit = self.ticks + 1;
        // `HurtBySensor`: a villager remembers who hurt it for 40 ticks (the last damage source).
        // `PiglinAi.wasHurtBy`: an admired item is dropped from the hand (a gold ingot is lost).
        mob.beh.admiring = 0;
        mob.beh.admire_barter = false;
        if let Some(npc) = mob.npc.as_deref_mut() {
            npc.hurt_until = self.ticks + 40;
            npc.hurt_from = Some(source);
            npc.sleeping = false;
        }
        let health_before = mob.health;
        if !protected {
            mob.hurt_at = self.ticks;
        }
        // A closed shulker has the `covered` armour modifier (+20).
        let armor = if self.mob_bypass_armor {
            0.0
        } else {
            mob.attributes.armor + if mob.shulker_closed() { 20.0 } else { 0.0 }
        };
        let effective_armor = (armor - amount / 2.0).clamp(armor * 0.2, 20.0);
        let resistance = super::effects::resistance_factor(&mob.effects);
        mob.health = (mob.health - amount * (1.0 - effective_armor / 25.0) * resistance).max(0.0);
        let (dx, dz) = (mob.position.x - source.x, mob.position.z - source.z);
        let distance = dx.hypot(dz);
        mob.ai.provoked_until = self.ticks + species::PROVOKED_TICKS;
        if (mob.food().is_some()
            || mob.melee_hostile()
            || mob.species().is_some()
            || wildlife::info(mob.name).is_some())
            && distance > 1.0e-5
            && !protected
        {
            let force = 0.4 + knockback;
            let raw = Velocity { x: force * dx / distance, y: 0.0, z: force * dz / distance };
            let result = Velocity { x: raw.x, y: if mob.on_ground { 0.4 } else { mob.velocity.y }, z: raw.z };
            let source = self.mob_attacker;
            // `LivingEntity.knockback`: a plugin may veto or replace the push.
            if let Some(v) = self.knockback_event(super::mob_events::Knocked::Mob(target), source, force, raw, result)
                && let Some(mob) = self.mobs.get_mut(&target)
            {
                mob.velocity = v;
            }
        }
        let Some(mob) = self.mobs.get_mut(&target) else {
            return false;
        };
        let alive = mob.health > 0.0;
        let is_warden = mob.warden.is_some();
        let (victim, victim_at) = (
            mob.uuid,
            [mob.position.x, mob.position.y, mob.position.z],
        );
        let taken = health_before - mob.health;
        if self.mob_attacker.is_some() || self.adv_attacker.is_some() {
            mob.beh.fauna.player_credit_at = Some(self.ticks);
        }
        if taken > 0.0 {
            self.effects_hurt(super::effects::Target::Mob(target));
        }
        let resisted = amount * (1.0 - effective_armor / 25.0) * (1.0 - resistance);
        if let Some(attack) = self.adv_attacker.as_ref().map(|a| (a.player, a.arrow)) {
            let (player, arrow) = attack;
            if !arrow {
                self.award_stat_to(
                    player,
                    super::stats::StatType::Custom,
                    "damage_dealt",
                    super::stats::tenths(taken),
                );
            }
            if resisted > 0.0 {
                self.award_stat_to(
                    player,
                    super::stats::StatType::Custom,
                    "damage_dealt_resisted",
                    super::stats::tenths(resisted),
                );
            }
        }
        self.trigger_player_hurt_entity(target, raw, taken);
        self.game_event(
            super::sculk::GameEvent::EntityDamage,
            victim_at,
            super::sculk::Source::entity(victim),
        );
        if is_warden {
            let attacker = self.mob_attacker;
            self.warden_hurt(target, attacker);
        }
        if alive && self.mobs.get(&target).is_some_and(|m| m.name == shulker::NAME) {
            self.shulker_hurt(target);
        }
        if alive && self.mobs.get(&target).is_some_and(|m| m.name == breeze::NAME) {
            self.breeze_hurt(target);
        }
        if self.mobs.get(&target).is_some_and(|m| camel::is_camel(m.name)) {
            self.camel_hurt(target);
        }
        if alive && self.mobs.get(&target).is_some_and(|m| llama::is_llama(m.name)) {
            self.llama_hurt(target);
        }
        if alive && self.mobs.get(&target).is_some_and(|m| m.name == "minecraft:wandering_trader") {
            self.trader_hurt(target);
        }
        if alive && self.mobs.get(&target).is_some_and(|m| m.name == armadillo::NAME) {
            self.armadillo_hurt(target);
        }
        if alive {
            self.alert_kin_on_hurt(target);
            self.mob_revenge(target);
        }
        if alive {
            if !protected {
                self.mob_status(target, EntityStatus::Hurt);
            }
        } else if !self.try_mob_totem(target) {
            self.kill_mob_looting(target, true, looting);
        }
        true
    }

    /// Kills a mob. A player's kill (`by_player`) also pays out experience.
    pub(super) fn kill_mob(&mut self, target: i32, by_player: bool) -> bool {
        self.kill_mob_looting(target, by_player, 0)
    }

    /// `kill_mob` with the killer's Looting level.
    pub(super) fn kill_mob_looting(&mut self, target: i32, by_player: bool, looting: u8) -> bool {
        self.release_leash(target, true);
        // Copper golems carry sorted items in the same mainhand field as
        // ordinary mob equipment. Do not bypass drop chances for every mob.
        if self.mobs.get(&target).is_some_and(|m| m.name == copper_golem::NAME) {
            self.golem_drop_held(target);
        }
        self.cube_drop_body(target);
        if self
            .mobs
            .get(&target)
            .is_none_or(|mob| mob.remove_at.is_some())
        {
            return false;
        }
        if by_player {
            self.stats_for_mob_kill(target);
            self.trigger_player_killed_entity(target);
        }
        let Some(mob) = self.mobs.get_mut(&target) else {
            return false;
        };
        let (name, position, adult) = (mob.name, mob.position, mob.baby_ticks == 0);
        let slime_size = i32::from(mob.size);
        let captain = mob.beh.patrol_leader && mob.equipment("head") == Some("minecraft:white_banner");
        let rose = self.wither_kill_credit(target);
        let wool = self.sheep_wool_drop(target);
        self.drop_mount_gear(target);
        // The extension sees the mob while it still counts as alive.
        let mut event = crate::extension::Event::MobDeath {
            entity_id: target,
            position,
            by_player,
        };
        self.fire(&mut event);
        self.raider_died(target, by_player);
        // `LivingEntity.die`: `ENTITY_DIE` (a sculk catalyst nearby drinks the experience).
        if let Some(mob) = self.mobs.get(&target) {
            let (uuid, at) = (mob.uuid, [mob.position.x, mob.position.y, mob.position.z]);
            self.game_event(
                super::sculk::GameEvent::EntityDie,
                at,
                super::sculk::Source::entity(uuid),
            );
        }
        let Some(mob) = self.mobs.get_mut(&target) else {
            return false;
        };
        mob.health = 0.0;
        // A heart-bound creaking plays its tear down animation for 46 ticks instead.
        let tearing = mob.beh.creaking.tearing_down;
        mob.remove_at = Some(self.ticks + if tearing { 46 } else { DEATH_TICKS });
        if !tearing {
            self.mob_status(target, EntityStatus::Death);
        }
        if name == "minecraft:warden" {
            self.world_sound("minecraft:entity.warden.death", position, 4.0, 1.0);
        }
        if name == "minecraft:enderman" {
            self.drop_carried_block(target);
        }
        if by_player {
            self.axolotl_support(name, position);
        }
        // Only the smallest slimes drop anything; `mob_drops` off drops no loot and no experience.
        if self.rule(composter_world::gamerules::Rule::MobDrops) {
            if name == wither::NAME {
                self.wither_drop_star(target, position);
            }
            if name == fox::NAME {
                self.drop_fox_mouth(target);
            }
            if name == dolphin::NAME {
                self.drop_dolphin_hand(target);
            }
            self.drop_configured_equipment(target, position, by_player, looting);
            if behaviors::Behavior::from_name(name).is_some() {
                self.drop_behavior_loot(name, position, by_player, slime_size, looting, captain);
            } else if adult && slime_size <= 1 {
                self.drop_mob_loot(name, position, looting);
                // entities/sheep/<colour>: a sheared sheep has no wool left.
                if let Some(wool) = wool.and_then(items::id) {
                    self.drop_stack(position, wool, 1);
                }
            }
        }
        if by_player && self.rule(composter_world::gamerules::Rule::MobDrops) {
            // A slime's experience is its size.
            let points = if slime_size > 0 {
                slime_size
            } else {
                self.mob_experience(name, !adult)
            };
            self.award_experience(position, [0.0; 3], points);
        }
        if rose {
            self.create_wither_rose(target, position);
        }
        true
    }

    fn drop_mob_loot(&mut self, name: &str, position: Position, looting: u8) {
        if wildlife::info(name).is_some() {
            self.drop_wild_loot(name, position, looting);
            return;
        }
        let pools: &[(&str, u32, u32)] = match name {
            "minecraft:cow" | "minecraft:mooshroom" => {
                &[("minecraft:leather", 0, 2), ("minecraft:beef", 1, 3)]
            }
            "minecraft:pig" => &[("minecraft:porkchop", 1, 3)],
            "minecraft:sheep" => &[("minecraft:mutton", 1, 2)],
            "minecraft:chicken" => &[("minecraft:feather", 0, 2), ("minecraft:chicken", 1, 1)],
            "minecraft:zombie" | "minecraft:husk" => &[("minecraft:rotten_flesh", 0, 2)],
            "minecraft:creeper" => &[("minecraft:gunpowder", 0, 2)],
            "minecraft:warden" => &[("minecraft:sculk_catalyst", 1, 1)],
            other => match species::loot(other) {
                Some(pools) => pools,
                None => return,
            },
        };
        for &(item, min, max) in pools {
            let mut count = min + self.rng.below(max + 1 - min);
            // Looting adds up to its level to every drop that is not a fixed one.
            if looting > 0 && !item.ends_with("_wool") && max > 0 {
                count += self.rng.below(u32::from(looting) + 1);
            }
            let count = count.min(64);
            if count > 0
                && let Some(item) = items::id(item)
            {
                self.spawn_dropped_item(position, ItemStack::new(item, count as u8));
            }
        }
    }

    pub(super) fn tick_mobs(&mut self) {
        // Keep loaded mobs across view changes. Dormant mobs resume when their chunk reloads.
        let ids: Vec<_> = self.mobs.keys().copied().collect();
        let mut births = Vec::new();
        for id in ids {
            let mob = &self.mobs[&id];
            if mob.remove_at.is_some_and(|when| when <= self.ticks) {
                let tear = mob.beh.creaking.tearing_down.then_some((mob.position, mob.height, mob.width));
                self.split_slime(id);
                self.split_sulfur_cube(id);
                if let Some((at, h, w)) = tear {
                    self.creaking_tear_down_effects(at, h, w);
                }
                let gone = self.mob_gone(id);
                self.announce_removal(id, "DEATH", gone);
                self.wither_bar_clear(id);
                // `LivingEntity.remove(KILLED)`: weaving, oozing and wind charged act now.
                self.effects_removed_by_death(super::effects::Target::Mob(id));
                self.mobs.remove(&id);
            } else if mob.position.y < f64::from(WORLD_MIN_Y) - 64.0
                || ((mob.is_monster() || mob.wither.is_some())
                    && mob.dragon.is_none()
                    && self.world.difficulty == composter_world::Difficulty::Peaceful)
            {
                let cause = if mob.position.y < f64::from(WORLD_MIN_Y) - 64.0 { "OUT_OF_WORLD" } else { "DESPAWN" };
                let gone = self.mob_gone(id);
                self.announce_removal(id, cause, gone);
                self.wither_bar_clear(id);
                self.mobs.remove(&id);
            } else if mob.dragon.is_some() && mob.health <= 0.0 && mob.remove_at.is_none() {
                self.tick_dragon_death(id);
            } else if mob.health > 0.0 && self.chunks.is_loaded(mob.position.chunk()) {
                if mob.dragon.is_none() && self.check_despawn(id) {
                    continue;
                }
                self.mob_fluid_effects(id);
                if self.mobs[&id].no_ai() {
                    // No goals or travel. LivingEntity.aiStep still checks the
                    // current box, then a golem runs its own SnowGolem.aiStep.
                    if self.mobs[&id].name == "minecraft:ravager" {
                        self.ravager_crops(id, self.mobs[&id].bbox(), [0.0; 3], false);
                        if !self.mobs.contains_key(&id) {
                            continue;
                        }
                    }
                    self.tick_burning(id);
                    if self.mobs.get(&id).is_some_and(|m| m.name == "minecraft:snow_golem") {
                        self.snow_golem_environment(id);
                    }
                } else {
                    // The villager's existing food sensor expects its inventory
                    // refreshed before the sharing and walk goals run.
                    let villager = self.mobs[&id].name == "minecraft:villager";
                    if villager {
                        self.mob_loot_contact(id);
                    }
                    self.tick_live_mob(id, &mut births);
                    if villager {
                        continue;
                    }
                    if self.mobs.get(&id).is_some_and(|m| m.name == "minecraft:rabbit" && m.alive()) {
                        self.rabbit_food_timer(id);
                    }
                }
                // Mob.aiStep runs the looting pass after movement, even
                // when the NoAI flag has disabled navigation and goals.
                self.mob_loot_contact(id);
            }
        }
        for (kind, position, a, b) in births {
            let causes: Vec<Uuid> = [a, b]
                .into_iter()
                .filter_map(|id| self.mobs.get_mut(&id).and_then(|m| m.love_cause.take()))
                .collect();
            let cause = causes.first().copied();
            if composter_data::entities::id(sniffer::NAME) == Some(kind) {
                // `Sniffer.spawnChildFromBreeding`: an egg instead of a baby.
                if let Some(item) = items::id(sniffer::EGG) {
                    self.drop_stack(position, item, 1);
                }
                self.world_sound("entity.sniffer.egg_plop", position, 1.0, 0.5);
                let xp = 1 + self.rng.below(7) as i32;
                self.spawn_orb(position, [0.0; 3], xp);
                if let Some(cause) = cause {
                    self.award_stat_to(cause, super::stats::StatType::Custom, "animals_bred", 1);
                }
                continue;
            }
            if composter_data::entities::id("minecraft:turtle") == Some(kind) {
                // `Turtle.TurtleBreedGoal.breed`: the mother carries an egg instead of a baby.
                if let Some(mother) = self.mobs.get_mut(&a) {
                    mother.set_flag("has_egg", true);
                }
                let xp = 1 + self.rng.below(7) as i32;
                self.spawn_orb(position, [0.0; 3], xp);
                if let Some(cause) = cause {
                    self.award_stat_to(cause, super::stats::StatType::Custom, "animals_bred", 1);
                }
                continue;
            }
            if composter_data::entities::id(frog::NAME) == Some(kind) {
                // `Frog.spawnChildFromBreeding`: the mother carries spawn instead of a baby.
                if let Some(mother) = self.mobs.get_mut(&a) {
                    mother.set_flag("Pregnant", true);
                }
                let xp = 1 + self.rng.below(7) as i32;
                self.spawn_orb(position, [0.0; 3], xp);
                if let Some(cause) = cause {
                    self.award_stat_to(cause, super::stats::StatType::Custom, "animals_bred", 1);
                }
                continue;
            }
            if let Some(foal) = self.spawn_baby_mob(kind, position) {
                self.wild_birth(foal, a, b, &causes);
                let mut event = crate::extension::Event::EntityBreed {
                    mother: a,
                    father: b,
                    child: foal,
                    breeder: cause,
                    experience: 1 + self.rng.below(7) as i32,
                    cancelled: false,
                };
                self.fire(&mut event);
                let crate::extension::Event::EntityBreed {
                    experience,
                    cancelled,
                    ..
                } = event
                else {
                    continue;
                };
                if cancelled {
                    self.mobs.remove(&foal);
                    continue;
                }
                if super::riding::is_horse_family(self.mobs[&foal].name) {
                    self.inherit_horse_stats(foal, a, b);
                }
                if let Some(cause) = cause {
                    self.award_stat_to(cause, super::stats::StatType::Custom, "animals_bred", 1);
                    self.trigger_bred_animals(cause, a, b, foal);
                }
                if experience > 0 {
                    self.spawn_orb(position, [0.0; 3], experience);
                }
            } else {
                self.breeding_experience(position);
            }
        }
    }

    /// `Mob.checkDespawn` for the monsters that are simulated: removed at once beyond 128 blocks
    /// of the nearest player, and with a 1 in 800 chance per tick beyond 32 blocks once they
    /// have been idle for 600 ticks. Mobs that require persistence never despawn. True if
    /// the mob was removed.
    pub(in crate::game) fn check_despawn(&mut self, id: i32) -> bool {
        let mob = self.mobs.get_mut(&id).expect("ticked mob exists");
        mob.no_action_time = mob.no_action_time.saturating_add(1);
        if mob.name == "minecraft:ocelot" {
            mob.beh.age = mob.beh.age.saturating_add(1);
        }
        if !mob.removable_when_far() {
            return false;
        }
        let (position, name) = (mob.position, mob.name);
        let idle = mob.no_action_time;
        // `PatrollingMonster.removeWhenFarAway`: a patrolling mob only goes beyond 128 blocks.
        let patrolling = mob.beh.patrolling;
        let nearest = self
            .players
            .iter()
            .filter(|p| p.loaded && !p.closing && p.game_mode != GameMode::Spectator)
            .map(|p| distance_squared(position, p.position))
            .min_by(f64::total_cmp);
        let Some(distance) = nearest else {
            return false;
        };
        let far = species::category_of(name).map_or(128.0, |c| c.despawn_distance());
        if distance > far * far
            || (!patrolling && idle > 600 && distance > 32.0 * 32.0 && self.rng.below(800) == 0)
        {
            let gone = self.mob_gone(id);
            self.announce_removal(id, "DESPAWN", gone);
            self.mobs.remove(&id);
            return true;
        }
        if distance < 32.0 * 32.0 {
            self.mobs.get_mut(&id).expect("mob exists").no_action_time = 0;
        }
        false
    }

    /// Moves a mob by `motion` against the blocks (stepping up one block when `grounded`) and
    /// stores the resulting position, ground contact and velocity. Returns the blocked axes.
    pub(super) fn move_with_collision(
        &mut self,
        id: i32,
        body: Bx,
        mut motion: [f64; 3],
        grounded: bool,
    ) -> [bool; 3] {
        let position = self.mobs[&id].position;
        // Entity.makeStuckInBlock resets fall distance and multiplies the
        // next self-move, not the piston displacement or the stored velocity.
        let stuck = self.feet_in_powder(position);
        if stuck {
            self.mobs.get_mut(&id).unwrap().ai.fall_distance = 0.0;
            motion[0] *= f64::from(0.9_f32);
            motion[1] *= 1.5;
            motion[2] *= f64::from(0.9_f32);
        }
        let powder = self.mobs[&id].powder_surface();
        let region =
            swept(&body, [motion[0], 0.6, motion[2]]).inflate(0.0, -motion[1].min(0.0), 0.0);
        let mut obstacles = Vec::new();
        self.visit_collision_for(&region, None, powder, |_, shape| obstacles.push(shape));
        let mut moved = collide(&body, motion, &obstacles);
        if grounded && (moved[0] != motion[0] || moved[2] != motion[2]) {
            moved = step_up(&body, motion, moved, &region, &obstacles);
        }
        let mob = self.mobs.get_mut(&id).unwrap();
        mob.position = Position {
            x: position.x + moved[0],
            y: position.y + moved[1],
            z: position.z + moved[2],
        };
        mob.on_ground = motion[1] < 0.0 && moved[1] != motion[1];
        // `Entity.checkFallDamage`: the drop is added up until the mob lands (water resets it).
        if moved[1] < 0.0 {
            mob.ai.fall_distance -= moved[1];
        }
        let landed = if mob.on_ground {
            std::mem::take(&mut mob.ai.fall_distance)
        } else {
            0.0
        };
        if landed > 0.0 {
            self.mob_lands(id, landed);
        }
        let Some(mob) = self.mobs.get_mut(&id) else {
            return [false; 3];
        };
        let (uuid, at, on_ground) = (
            mob.uuid,
            [mob.position.x, mob.position.y, mob.position.z],
            mob.on_ground,
        );
        self.step_events(uuid, at, (moved[0], moved[2]), on_ground, false, false);
        if stuck && (moved[0] != 0.0 || moved[2] != 0.0) {
            let cell = BlockPos::new(
                at[0].floor() as i32,
                at[1].floor() as i32,
                at[2].floor() as i32,
            );
            self.powder_snow_particle(
                cell,
                Position {
                    x: at[0],
                    y: at[1],
                    z: at[2],
                },
            );
        }
        let mob = self.mobs.get_mut(&id).unwrap();
        let z_first = motion[2].abs() > motion[0].abs();
        let mut blocked = [false; 3];
        for axis in 0..3 {
            if motion[axis] != moved[axis] {
                motion[axis] = 0.0;
                blocked[axis] = true;
            }
        }
        mob.ai.h_collision = blocked[0] || blocked[2];
        if stuck {
            motion = [0.0; 3];
            mob.ai.fall_distance = 0.0;
        }
        mob.velocity = Velocity {
            x: motion[0],
            y: motion[1] * 0.98,
            z: motion[2],
        };
        if mob.name == "minecraft:ravager" {
            self.ravager_crops(id, body, moved, z_first);
        }
        blocked
    }

    /// Moves a mob that falls under gravity the way `LivingEntity.travel` does: the move uses the
    /// velocity of the last tick (or the jump impulse), then gravity and drag apply for the next
    /// tick (`(vy - 0.08) * 0.98`, from 0 after hitting a floor or ceiling).
    pub(super) fn move_under_gravity(
        &mut self,
        id: i32,
        body: Bx,
        horizontal: [f64; 2],
        jump: Option<f64>,
        grounded: bool,
    ) -> [bool; 3] {
        let v = self.mobs[&id].velocity.y;
        // `LivingEntity.aiStep`: tiny velocities are dropped.
        let vy = jump.unwrap_or(if v.abs() < 0.003 { 0.0 } else { v });
        let blocked = self.move_with_collision(id, body, [horizontal[0], vy, horizontal[1]], grounded);
        if let Some(mob) = self.mobs.get_mut(&id) {
            let after = if blocked[1] || mob.velocity.y == 0.0 { 0.0 } else { vy };
            mob.velocity.y = (after - GRAVITY) * 0.98;
        }
        blocked
    }

    /// `Block.fallOn` and `LivingEntity.causeFallDamage` for a mob that lands after a drop of
    /// `fallen` blocks: hay bales and honey take 80% of the damage, beds half the distance, slime
    /// blocks all of it; `#fall_damage_immune` species take none.
    pub(super) fn mob_lands(&mut self, id: i32, fallen: f64) {
        // FarmlandBlock/TurtleEggBlock act before LivingEntity fall damage.
        self.mob_trample_on_landing(id, fallen);
        let Some(mob) = self.mobs.get(&id).filter(|mob| mob.alive()) else {
            return;
        };
        if FALL_DAMAGE_IMMUNE.contains(&mob.name) {
            return;
        }
        let position = mob.position;
        let below = BlockPos::new(
            position.x.floor() as i32,
            (position.y - 0.2).floor() as i32,
            position.z.floor() as i32,
        );
        let on = self.block_at(below).and_then(blocks::name).unwrap_or("");
        let (distance, multiplier) = match on {
            "minecraft:powder_snow" => {
                let (small, big) = if mob.is_monster() {
                    ("entity.hostile.small_fall", "entity.hostile.big_fall")
                } else {
                    ("entity.generic.small_fall", "entity.generic.big_fall")
                };
                self.powder_snow_fall_sound(position, fallen, small, big);
                return;
            }
            "minecraft:hay_block" | "minecraft:honey_block" => (fallen, 0.2),
            "minecraft:slime_block" => (fallen, 0.0),
            bed if bed.ends_with("_bed") => (fallen * 0.5, 1.0),
            _ => (fallen, 1.0),
        };
        let safe = SAFE_FALL_DISTANCE;
        let damage = (distance + 1.0e-6 - safe).max(0.0) * multiplier;
        let damage = damage.floor() as f32;
        if damage > 0.0 {
            // `PanicGoal.shouldPanic`: a fall has no attacker, so it does not frighten.
            let panic = self.mobs[&id].beh.fauna.panic_hit;
            self.mob_bypass_armor = true;
            self.hurt_mob(id, position, damage);
            self.mob_bypass_armor = false;
            if let Some(mob) = self.mobs.get_mut(&id) {
                mob.beh.fauna.panic_hit = panic;
            }
        }
    }

    fn tick_live_mob(&mut self, id: i32, births: &mut Vec<(u32, Position, i32, i32)>) {
        if self.mobs[&id].wither.is_some() {
            self.tick_wither(id);
            return;
        }
        self.tick_break_door(id);
        if self.mobs[&id].name == shulker::NAME {
            self.tick_shulker(id);
            return;
        }
        if self.mobs[&id].name == breeze::NAME {
            self.tick_breeze(id);
            return;
        }
        if self.mobs[&id].name == bee::NAME {
            self.tick_bee(id, births);
            return;
        }
        if self.mobs[&id].name == parrot::NAME {
            self.tick_parrot(id);
            if !self.mobs.contains_key(&id) {
                return;
            }
        }
        self.tick_ambient(id);
        self.tick_chicken_eggs(id);
        if self.mobs[&id].name == "minecraft:panda" && self.tick_panda(id) {
            return;
        }
        if self.tick_panic(id) {
            return;
        }
        if self.tick_alert_approach(id) {
            return;
        }
        if self.mobs[&id].warden.is_some() {
            self.tick_warden(id);
            return;
        }
        if self.tick_equine_love(id, births) {
            return;
        }
        if self.tick_wild_love(id, births) {
            return;
        }
        if self.tick_avoid(id) {
            return;
        }
        if self.tick_pets(id) {
            return;
        }
        if self.mobs[&id].dragon.is_some() {
            self.tick_dragon(id);
            return;
        }
        if self.mobs[&id].creeper.is_some() && self.tick_creeper(id) {
            return;
        }
        if self.mobs[&id].creeper.is_some() && self.creeper_avoids_cats(id) {
            return;
        }
        if self.mobs[&id].npc.is_some() {
            self.tick_npc(id);
            return;
        }
        if let Some(behavior) = self.mobs[&id].behavior() {
            self.tick_behavior(id, behavior);
            return;
        }
        if self.mobs[&id].name == allay::NAME {
            self.tick_allay(id);
            return;
        }
        if self.mobs[&id].species().is_some() {
            self.tick_species(id);
            return;
        }
        if self.mobs[&id].name == sulfur_cube::NAME && self.tick_sulfur_cube(id) {
            return;
        }
        if self.mobs[&id].name == copper_golem::NAME && self.tick_copper_golem(id) {
            return;
        }
        if self.mobs[&id].name == nautilus::NAME && self.tick_zombie_nautilus(id) {
            return;
        }
        if wildlife::info(self.mobs[&id].name).is_some() {
            self.tick_wild(id);
            return;
        }
        self.tick_burning(id);
        if self.tick_sheep_graze(id) {
            return;
        }
        let mob = &self.mobs[&id];
        if mob.health <= 0.0 {
            return;
        }
        let hostile = mob.melee_hostile();
        let food = mob.food();
        // `Attributes.FOLLOW_RANGE`: 35 for the zombie family, 16 for the creeper.
        let aware = if matches!(mob.name, "minecraft:zombie" | "minecraft:husk") {
            ZOMBIE_FOLLOW_RANGE
        } else {
            16.0
        };
        // Goals and collision movement currently apply to the supported ground species.
        if !hostile && food.is_none() {
            return;
        }
        let position = mob.position;
        let active = self.players.iter().enumerate().filter(|(_, p)| {
            p.here && p.loaded && !p.dead && !p.closing && p.game_mode != GameMode::Spectator
        });
        let player = active
            .filter(|(_, p)| {
                if hostile {
                    // `TargetingConditions.forCombat`: no player of its own team.
                    matches!(p.game_mode, GameMode::Survival | GameMode::Adventure)
                        && !self.mob_allied_to_player(id, p.profile.uuid)
                } else {
                    food.is_some_and(|tag| {
                        [
                            usize::from(p.held),
                            usize::from(crate::session::OFFHAND_SLOT),
                        ]
                        .iter()
                        .any(|&slot| {
                            p.inventory[slot]
                                .as_ref()
                                .is_some_and(|stack| tags::item_has_tag(stack.item, tag))
                        })
                    })
                }
            })
            .filter_map(|(i, p)| {
                let distance = distance_squared(position, p.position);
                (distance < if hostile { aware * aware } else { 10.0 * 10.0 })
                    .then_some((distance, i, p.position))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let partner = if mob.love_ticks > 0 {
            self.mobs
                .iter()
                .filter_map(|(&other_id, other)| {
                    let distance = distance_squared(position, other.position);
                    (other_id != id
                        && (other.kind == mob.kind || donkey_and_horse(mob.name, other.name))
                        && other.health > 0.0
                        && other.love_ticks > 0
                        && distance < 64.0)
                        .then_some((distance, other_id, other.position))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
        } else {
            None
        };
        let attack = player.filter(|(_, index, at)| {
            // `Mob.isWithinMeleeAttackRange`: the body inflated sideways by
            // `sqrt(2.04) - 0.6` touches the target's hitbox.
            let reach = f64::from(2.04_f32.sqrt() - 0.6);
            let body = mob.bbox();
            let target = super::items::player_box(&self.players[*index]);
            let touches = body.min[0] - reach < target.max[0]
                && body.max[0] + reach > target.min[0]
                && body.min[1] < target.max[1]
                && body.max[1] > target.min[1]
                && body.min[2] - reach < target.max[2]
                && body.max[2] + reach > target.min[2];
            if !hostile || mob.creeper.is_some() || !touches || self.ticks < mob.next_attack_at {
                return false;
            }
            let eye = [position.x, position.y + mob.height * 0.87, position.z];
            let movement = [
                at.x - eye[0],
                at.y + eye_height(self.players[*index].sneaking) - eye[1],
                at.z - eye[2],
            ];
            let region = swept(&Bx { min: eye, max: eye }, movement);
            let mut obstacles = Vec::new();
            self.gather_collision(&region, None, &mut obstacles);
            !obstacles
                .iter()
                .any(|shape| ray_box(eye, movement, shape).is_some())
        });
        // `NearestAttackableTargetGoal<AbstractVillager>` (priority 3, after the players).
        let villager = (hostile
            && player.is_none()
            && matches!(mob.name, "minecraft:zombie" | "minecraft:husk"))
        .then(|| self.villager_prey(id, ZOMBIE_FOLLOW_RANGE))
        .flatten();
        // `Mob.serverAiStep` starts goals on even ticks only, and `NearestAttackableTargetGoal`
        // (`randomInterval` 10, halved by `reducedTickDelay`) looks for a new target 1 in 5 times.
        let starting = self.ticks.is_multiple_of(2);
        let player = if hostile
            && self.mob_target(id).is_none()
            && !(starting && self.rng.below(5) == 0)
        {
            None
        } else {
            player
        };
        let player = if hostile {
            let prey = player.and_then(|(d, index, at)| {
                self.players.get(index).map(|p| (d, index, at, p.profile.uuid))
            });
            self.drop_dead_target(id);
            match prey {
                Some((d, index, at, uuid)) if self.retarget(id, Some(uuid), "closest_player") => {
                    Some((d, index, at))
                }
                Some(_) => None,
                None => {
                    if villager.is_none() {
                        self.retarget(id, None, "forgot_target");
                    }
                    None
                }
            }
        } else {
            player
        };
        // `MeleeAttackGoal.canUse`: checked on a goal tick at most once in 20 ticks; it runs
        // while the target lasts.
        let player = if hostile {
            let has_target = player.is_some() || villager.is_some();
            let ai = &mut self.mobs.get_mut(&id).unwrap().ai;
            if !has_target {
                ai.melee = false;
            }
            if !ai.melee
                && starting
                && ai.melee_check.is_none_or(|t| self.ticks.saturating_sub(t) >= 20)
            {
                ai.melee_check = Some(self.ticks);
                ai.melee = has_target;
            }
            player.filter(|_| ai.melee)
        } else {
            player
        };
        let villager = villager.filter(|_| !hostile || self.mobs[&id].ai.melee);
        let attack = attack.filter(|_| !hostile || self.mobs[&id].ai.melee);
        let target = partner
            .map(|(distance, _, pos)| (distance, pos))
            .or_else(|| player.map(|(distance, _, pos)| (distance, pos)))
            .or(villager);
        if matches!(self.mobs[&id].name, "minecraft:zombie" | "minecraft:husk")
            && self.zombie_egg_goal(id, target.is_some())
        {
            return;
        }
        // `MeleeAttackGoal` follows its path to the target's cell (a node counts as reached
        // within 0.45 for a zombie-sized mob); a tempted animal stops 1.5 away.
        let stop = if hostile { 0.45 * 0.45 } else { 2.25 };
        // Chasers and followers walk the vanilla pathfinder's route around obstacles
        // (`pathing.rs`); a mating pair keeps walking straight at each other.
        let steer = match target {
            Some((distance, at)) if partner.is_none() && distance > stop => self
                .nav_steer(id, at, 1.0, 1, hostile)
                .map(|steer| (steer.waypoint, steer.jump)),
            _ => {
                if let Some(m) = self.mobs.get_mut(&id) {
                    m.clear_route();
                }
                None
            }
        };
        // `getBlockPosBelowThatAffectsMyMovement`: the block 0.5 below the feet sets the friction.
        let ground_friction = {
            let at = self.mobs[&id].position;
            let below = BlockPos::new(
                at.x.floor() as i32,
                (at.y - 0.500_001).floor() as i32,
                at.z.floor() as i32,
            );
            self.block_at(below).map_or(0.6, super::items::friction_of)
        };
        // A monster without a target strolls the vanilla way (`WaterAvoidingRandomStrollGoal`).
        let stroll = (target.is_none() && self.mobs[&id].is_monster())
            .then(|| self.monster_stroll_heading(id));
        let walk_speed = self.frosted_speed(&self.mobs[&id]);
        let (horizontal, vy, body, grounded) = {
            let mob = self.mobs.get_mut(&id).unwrap();
            // An age-locked mob (`Ageable.setAgeLock`) neither grows up nor counts its cooldown down.
            if !mob.flag("AgeLocked") {
                if !behaviors::is_zombie_kind(mob.name) {
                    mob.baby_ticks = mob.baby_ticks.saturating_sub(1);
                }
                mob.breed_cooldown = mob.breed_cooldown.saturating_sub(1);
            }
            mob.love_ticks = mob.love_ticks.saturating_sub(1);
            if self.ticks >= mob.wander_until {
                mob.heading = if mob.heading.is_none() {
                    Some(self.rng.range(-std::f64::consts::PI, std::f64::consts::PI))
                } else {
                    None
                };
                mob.wander_until = self.ticks + 30 + u64::from(self.rng.below(90));
            }
            let heading = match target {
                Some((distance, at)) if distance > if partner.is_some() { 1.0 } else { stop } => {
                    let at = steer.map_or(at, |(waypoint, _)| waypoint);
                    Some((at.z - position.z).atan2(at.x - position.x))
                }
                Some(_) => None,
                None => stroll.unwrap_or(mob.heading),
            };
            // The goal's speed modifier: `MeleeAttackGoal`, `BreedGoal` and the strolls walk at
            // 1.0, `TemptGoal` at the species' own speed.
            let modifier = match target {
                Some(_) if hostile || partner.is_some() => 1.0,
                Some(_) => tempt_speed(mob.name),
                None if mob.name == "minecraft:creeper" => 0.8,
                None => 1.0,
            };
            let speed = f64::from(walk_speed) * modifier;
            let (mut vx, mut vz) = (mob.velocity.x, mob.velocity.z);
            if let Some(heading) = heading {
                // `LivingEntity.travelInAir`: `moveRelative` with the friction-influenced speed
                // (`speed * 0.216 / friction^3` on the ground, 0.02 in the air) of an input of
                // length `speed` (`Mob.setSpeed` sets `zza`).
                let accel = if mob.on_ground {
                    let f = ground_friction;
                    speed * speed * 0.216_000_02 / (f * f * f)
                } else {
                    speed * 0.02
                };
                vx += heading.cos() * accel;
                vz += heading.sin() * accel;
                mob.rotation.yaw = heading.to_degrees() as f32 - 90.0;
            }
            // `JumpControl`: a waypoint one block up is climbed with a jump.
            let jump = steer.is_some_and(|(_, up)| up) && mob.on_ground;
            let vy = jump.then_some(0.42);
            ([vx, vz], vy, mob.bbox(), mob.on_ground)
        };
        let inertia = if grounded { ground_friction * 0.91 } else { 0.91 };
        self.move_under_gravity(id, body, horizontal, vy, grounded);
        if let Some(mob) = self.mobs.get_mut(&id) {
            mob.velocity.x *= inertia;
            mob.velocity.z *= inertia;
        }
        let mob = self.mobs.get_mut(&id).unwrap();
        if let Some((_, player, _)) = attack {
            mob.next_attack_at = self.ticks + 20;
            let (attacker, damage, from) = (mob.uuid, mob.attributes.damage, mob.position);
            self.damage_player_from(
                player,
                DamageCause::Attack { attacker },
                damage,
                Some(from),
                false,
            );
        } else if let Some((_, other, _)) =
            partner.filter(|(distance, other, _)| *distance < 3.0 * 3.0 && id < *other)
        {
            if mob.love_ticks > 0 {
                mob.breed_progress += 1;
            }
            if mob.breed_progress >= 60 {
                mob.love_ticks = 0;
                mob.breed_progress = 0;
                mob.breed_cooldown = BREED_COOLDOWN;
                // `Horse.getBreedOffspring` / `Donkey.getBreedOffspring`: a horse and a donkey
                // breed a mule.
                let (own_name, own_kind) = (mob.name, mob.kind);
                let kind = match self.mobs.get(&other) {
                    Some(partner) if donkey_and_horse(own_name, partner.name) => {
                        composter_data::entities::id("minecraft:mule").unwrap_or(own_kind)
                    }
                    _ => own_kind,
                };
                let mob = self.mobs.get_mut(&id).unwrap();
                births.push((kind, mob.position, id, other));
                let partner = self.mobs.get_mut(&other).unwrap();
                partner.love_ticks = 0;
                partner.breed_progress = 0;
                partner.breed_cooldown = BREED_COOLDOWN;
            }
        } else {
            mob.breed_progress = 0;
        }
    }
}

/// A horse and a donkey in either order.
pub(in crate::game) fn donkey_and_horse(a: &str, b: &str) -> bool {
    matches!(
        (a, b),
        ("minecraft:horse", "minecraft:donkey") | ("minecraft:donkey", "minecraft:horse")
    )
}

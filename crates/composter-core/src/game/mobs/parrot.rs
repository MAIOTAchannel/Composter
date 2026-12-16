//! Parrots: imitating nearby monsters and sitting on a player's shoulder.
//!
//! * `Parrot.aiStep` imitates a nearby mob with a 1 in 400 chance per tick, and the parrot on a
//!   shoulder does the same with a 1 in 200 chance (`Player.playShoulderEntityAmbientSound`):
//!   with a 1 in 2 chance one of the mobs of the imitation table within 20 blocks is chosen
//!   (a silent one makes it fail) and its `entity.parrot.imitate.*` sound plays at volume 0.7;
//!   otherwise the shoulder parrot plays its ambient sound (a random imitation 1 in 1000 times
//!   outside peaceful).
//! * `LandOnOwnersShoulderGoal` / `ShoulderRidingEntity`: a tamed, standing, unleashed parrot that
//!   has existed for more than 100 ticks, whose box meets its owner's, saves itself into the
//!   owner's `ShoulderEntityLeft` (else `ShoulderEntityRight`) and disappears. The owner must be
//!   on the ground, not riding, not in water or powder snow, not flying and not a spectator.
//! * `Player.handleShoulderEntities` / `removeEntitiesOnShoulder`: more than 20 ticks after
//!   landing the parrots return (0.7 above the player, same data) when the player falls more
//!   than 0.5 blocks, enters water or powder snow, flies, sleeps, takes damage, dies or becomes
//!   a spectator.
//!
//! The party animation of a parrot near a playing jukebox is client side (the client calls
//! `setRecordPlayingNearby` on the level event), so nothing is sent for it. Java clients see the
//! parrots through `DATA_SHOULDER_PARROT_LEFT/RIGHT`; Bedrock has no counterpart here.

use composter_world::EntityRecord;
use composter_world::persist::PlayerData;

use super::super::Game;
use super::super::items::player_box;
use super::super::phys::Bx;
use super::pets::uuid_to_ints;
use crate::session::{GameMode, Position, ViewUpdate};

pub(in crate::game) const NAME: &str = "minecraft:parrot";
/// `ShoulderRidingEntity.canSitOnShoulder`: ticks the parrot must have lived.
const RIDE_COOLDOWN: u32 = 100;
/// `Player.timeEntitySatOnShoulder + 20`: ticks before the parrots may leave again.
const SIT_TIME: u64 = 20;
/// Species of `Parrot.MOB_SOUND_MAP` with the suffix of their `entity.parrot.imitate.*` sound
/// (`happy_ghast` maps to the empty sound and is left out).
const IMITATED: &[(&str, &str)] = &[
    ("blaze", "blaze"),
    ("bogged", "bogged"),
    ("breeze", "breeze"),
    ("camel_husk", "camel_husk"),
    ("cave_spider", "spider"),
    ("creaking", "creaking"),
    ("creeper", "creeper"),
    ("drowned", "drowned"),
    ("elder_guardian", "elder_guardian"),
    ("ender_dragon", "ender_dragon"),
    ("endermite", "endermite"),
    ("evoker", "evoker"),
    ("ghast", "ghast"),
    ("guardian", "guardian"),
    ("hoglin", "hoglin"),
    ("husk", "husk"),
    ("illusioner", "illusioner"),
    ("magma_cube", "magma_cube"),
    ("parched", "parched"),
    ("phantom", "phantom"),
    ("piglin", "piglin"),
    ("piglin_brute", "piglin_brute"),
    ("pillager", "pillager"),
    ("ravager", "ravager"),
    ("shulker", "shulker"),
    ("silverfish", "silverfish"),
    ("skeleton", "skeleton"),
    ("slime", "slime"),
    ("spider", "spider"),
    ("stray", "stray"),
    ("vex", "vex"),
    ("vindicator", "vindicator"),
    ("warden", "warden"),
    ("witch", "witch"),
    ("wither", "wither"),
    ("wither_skeleton", "wither_skeleton"),
    ("zoglin", "zoglin"),
    ("zombie", "zombie"),
    ("zombie_horse", "zombie_horse"),
    ("zombie_nautilus", "zombie_nautilus"),
    ("zombie_villager", "zombie_villager"),
];

/// `entity.parrot.imitate.*` sound of a mob species, `None` when parrots do not imitate it.
pub(in crate::game) fn imitation_sound(name: &str) -> Option<String> {
    let short = name.strip_prefix("minecraft:")?;
    IMITATED
        .iter()
        .find(|(species, _)| *species == short)
        .map(|(_, suffix)| format!("minecraft:entity.parrot.imitate.{suffix}"))
}

/// Per-parrot state.
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct ParrotState {
    /// `ShoulderRidingEntity.rideCooldownCounter`.
    pub ride_ticks: u32,
    /// The parrot's own random source for the 1 in 400 imitation roll (seeded by its uuid on the
    /// first tick), so that a parrot does not shift the world's random sequence every tick.
    pub rng: Option<crate::game::rng::Rng>,
}

/// The parrots on a player's shoulders (`ShoulderEntityLeft`, `ShoulderEntityRight`).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct Shoulders {
    pub parrots: [Option<EntityRecord>; 2],
    /// `Player.timeEntitySatOnShoulder`.
    pub since: u64,
    /// The variants last sent to the clients.
    pub synced: [Option<i32>; 2],
}

impl Shoulders {
    pub(in crate::game) fn from_data(data: &PlayerData) -> Shoulders {
        Shoulders {
            parrots: data.shoulder_entities.clone(),
            ..Default::default()
        }
    }

    /// `DATA_SHOULDER_PARROT_*`: the variant of each parrot, `None` for an empty shoulder or
    /// another species.
    pub(in crate::game) fn variants(&self) -> [Option<i32>; 2] {
        self.parrots.each_ref().map(|slot| {
            slot.as_ref()
                .filter(|r| r.id == NAME)
                .map(|r| match r.common.extra.get("Variant") {
                    Some(composter_nbt::Tag::Int(v)) => (*v).clamp(0, 4),
                    _ => 0,
                })
        })
    }

    pub(in crate::game) fn is_empty(&self) -> bool {
        self.parrots.iter().all(Option::is_none)
    }
}

fn overlaps(a: &Bx, b: &Bx) -> bool {
    (0..3).all(|k| a.min[k] < b.max[k] && a.max[k] > b.min[k])
}

fn silent(mob: &super::Mob) -> bool {
    matches!(mob.common.extra.get("Silent"), Some(composter_nbt::Tag::Byte(v)) if *v != 0)
}

impl Game {
    fn parrot_pitch(&mut self) -> f32 {
        (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0
    }

    /// `Parrot.imitateNearbyMobs` for a source whose box is `bx`: true if a sound was played.
    fn imitate_nearby_mobs(&mut self, at: Position, bx: Bx) -> bool {
        if self.rng.below(2) != 0 {
            return false;
        }
        let area = bx.inflate(20.0, 20.0, 20.0);
        let mut candidates: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.health > 0.0 && imitation_sound(m.name).is_some())
            .filter(|(_, m)| overlaps(&m.bbox(), &area))
            .map(|(&id, _)| id)
            .collect();
        if candidates.is_empty() {
            return false;
        }
        candidates.sort_unstable();
        let id = candidates[self.rng.below(candidates.len() as u32) as usize];
        if silent(&self.mobs[&id]) {
            return false;
        }
        let sound = imitation_sound(self.mobs[&id].name).expect("filtered");
        let pitch = self.parrot_pitch();
        self.emit_sound(&sound, at, 0.7, pitch);
        true
    }

    /// `Parrot.getAmbient`: its own cry, or now and then an imitation of any listed mob.
    fn parrot_ambient_sound(&mut self) -> String {
        if self.world.difficulty != composter_world::Difficulty::Peaceful && self.rng.below(1000) == 0 {
            let (_, suffix) = IMITATED[self.rng.below(IMITATED.len() as u32) as usize];
            format!("minecraft:entity.parrot.imitate.{suffix}")
        } else {
            "minecraft:entity.parrot.ambient".to_owned()
        }
    }

    /// Per-tick parrot behaviour: the ride counter, imitation and landing on the owner.
    pub(in crate::game) fn tick_parrot(&mut self, id: i32) {
        let Some(mob) = self.mobs.get_mut(&id).filter(|m| m.name == NAME) else {
            return;
        };
        mob.beh.parrot.ride_ticks = mob.beh.parrot.ride_ticks.saturating_add(1);
        let (position, bx, uuid) = (mob.position, mob.bbox(), mob.uuid);
        let roll = mob
            .beh
            .parrot
            .rng
            .get_or_insert_with(|| crate::game::rng::Rng::new(uuid.as_u128() as i64))
            .below(400);
        if roll == 0 {
            self.imitate_nearby_mobs(position, bx);
        }
        self.parrot_land_on_owner(id);
    }

    /// `LandOnOwnersShoulderGoal`.
    fn parrot_land_on_owner(&mut self, id: i32) {
        let mob = &self.mobs[&id];
        let Some(owner) = mob.owner() else {
            return;
        };
        if mob.sitting()
            || mob.beh.parrot.ride_ticks <= RIDE_COOLDOWN
            || mob.holder().is_some()
            || self.rides.vehicle(id).is_some()
        {
            return;
        }
        let Some(i) = self
            .players
            .iter()
            .position(|p| p.profile.uuid == owner && p.here && !p.closing && !p.dead && p.loaded)
        else {
            return;
        };
        let p = &self.players[i];
        if p.game_mode == GameMode::Spectator
            || p.flying
            || self.player_in_water(i)
            || self.powder_snow_in(&player_box(p)).is_some()
            || !overlaps(&mob.bbox(), &player_box(p))
        {
            return;
        }
        let Some(record) = mob.to_record(self.ticks) else {
            return;
        };
        if self.set_entity_on_shoulder(i, record) {
            self.mobs.remove(&id);
            self.sync_shoulders(i);
        }
    }

    /// `ServerPlayer.setEntityOnShoulder`: false when the player cannot carry one now.
    fn set_entity_on_shoulder(&mut self, i: usize, record: EntityRecord) -> bool {
        let p = &self.players[i];
        if self.rides.vehicle(p.entity_id).is_some()
            || !p.on_ground
            || self.player_in_water(i)
            || self.powder_snow_in(&player_box(p)).is_some()
        {
            return false;
        }
        let ticks = self.ticks;
        let shoulders = &mut self.players[i].shoulders;
        let Some(slot) = shoulders.parrots.iter_mut().find(|s| s.is_none()) else {
            return false;
        };
        *slot = Some(record);
        shoulders.since = ticks;
        true
    }

    /// `ServerPlayer.removeEntitiesOnShoulder`: the parrots fly off the shoulders (not within 20
    /// ticks of landing).
    pub(in crate::game) fn remove_shoulder_entities(&mut self, i: usize) {
        let p = &mut self.players[i];
        if p.shoulders.is_empty() || p.shoulders.since + SIT_TIME >= self.ticks {
            return;
        }
        let (uuid, at) = (p.profile.uuid, p.position);
        let records = p.shoulders.parrots.each_mut().map(Option::take);
        for mut record in records.into_iter().flatten() {
            record.position = [at.x, at.y + f64::from(0.7_f32), at.z];
            record.motion = [0.0; 3];
            if self.mobs.values().any(|m| m.uuid == record.uuid) {
                record.uuid = self.rng.uuid();
            }
            record
                .common
                .extra
                .insert("Owner", composter_nbt::Tag::IntArray(uuid_to_ints(uuid)));
            self.restore_mob(record);
        }
        self.sync_shoulders(i);
    }

    /// `Player.handleShoulderEntities`, every tick for every player.
    pub(in crate::game) fn tick_shoulders(&mut self) {
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if !p.here || p.closing || p.dead {
                continue;
            }
            if p.shoulders.is_empty() {
                continue;
            }
            let (at, bx) = (p.position, player_box(p));
            let parrots = p
                .shoulders
                .parrots
                .iter()
                .filter(|r| r.as_ref().is_some_and(|r| r.id == NAME))
                .count();
            for _ in 0..parrots {
                // `playShoulderEntityAmbientSound`.
                if self.rng.below(200) == 0 && !self.imitate_nearby_mobs(at, bx) {
                    let sound = self.parrot_ambient_sound();
                    let pitch = self.parrot_pitch();
                    self.emit_sound(&sound, at, 1.0, pitch);
                }
            }
            let p = &self.players[i];
            if p.fall_distance > 0.5
                || self.player_in_water(i)
                || p.flying
                || p.sleeping.is_some()
                || self.powder_snow_in(&player_box(p)).is_some()
            {
                self.remove_shoulder_entities(i);
            }
            self.sync_shoulders(i);
        }
    }

    /// Tells the player and the observers which parrots sit on the shoulders.
    pub(in crate::game) fn sync_shoulders(&mut self, i: usize) {
        let p = &mut self.players[i];
        let now = p.shoulders.variants();
        if now == p.shoulders.synced {
            return;
        }
        p.shoulders.synced = now;
        let entity_id = p.entity_id;
        let update = ViewUpdate::ShoulderParrots {
            entity_id,
            left: now[0],
            right: now[1],
        };
        p.send(update.clone());
        for observer in self.players.iter_mut().filter(|o| !o.closing && o.here) {
            if observer.entity_id != entity_id && observer.visible.contains(&entity_id) {
                observer.send(update.clone());
            }
        }
    }

    /// The shoulder update a newly seen player needs (`None` when nothing sits there).
    pub(in crate::game) fn shoulder_follow(&self, i: usize) -> Option<ViewUpdate> {
        let p = &self.players[i];
        let [left, right] = p.shoulders.synced;
        (left.is_some() || right.is_some()).then_some(ViewUpdate::ShoulderParrots {
            entity_id: p.entity_id,
            left,
            right,
        })
    }
}

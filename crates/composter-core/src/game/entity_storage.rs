//! Entity persistence: dropped items, mobs, experience orbs and thrown projectiles live in the entity storage
//! of the chunk they are in (`<dimension>/entities/r.X.Z.mca`, see `composter-anvil`).
//!
//! The chunk cache holds the stored form (`Chunk::entities`); the game holds the live
//! entities. Three moves connect them, all on the tick thread:
//!
//! * **Restore** (`restore_entities`): a loaded chunk that somebody views has its stored
//!   entities made live, with fresh entity ids and their saved UUIDs. Observers learn about them
//!   through the normal spawn path of `sync_entities`.
//! * **Stash** (`stash_entities`): a loaded chunk nobody views takes its live entities into the
//!   stored form and the game forgets them, so the chunk can be written and evicted. Because
//!   the entity is stored with the chunk it is in *now*, an entity that crossed a chunk border
//!   is saved in the right file.
//! * **Snapshot** (`snapshot_entities`): before every write of changed chunks (autosave,
//!   `save-all`, shutdown) the live entities are copied into the stored form without leaving
//!   the game.
//!
//! Entities the server cannot simulate (unknown types, items that do not exist) are never made
//! live; they stay in `Chunk::entities` untouched and are written back with the rest.

use std::collections::{HashMap, HashSet};

use composter_world::{ChunkPos, EntityRecord};
use uuid::Uuid;

use super::Game;

/// A live entity found in a chunk.
pub(super) enum Live {
    Item(i32),
    Mob(i32),
    Projectile(i32),
    Orb(i32),
    Tnt(i32),
    Crystal(i32),
    Falling(i32),
    Vehicle(i32),
    Hanging(i32),
    Special(i32),
    Cloud(i32),
}

impl Game {
    /// The live entities of the chunks `wanted` accepts, in entity-id order per kind. The
    /// record is `None` for an entity that must not be stored (a dying mob).
    pub(super) fn collect_entities(
        &self,
        wanted: impl Fn(ChunkPos) -> bool,
    ) -> HashMap<ChunkPos, Vec<(Live, Option<EntityRecord>)>> {
        let finite = |r: &EntityRecord| r.position.iter().chain(&r.motion).all(|v| v.is_finite());
        let mut groups: HashMap<ChunkPos, Vec<(Live, Option<EntityRecord>)>> = HashMap::new();
        for (&id, item) in &self.items {
            let chunk = item.position.chunk();
            if wanted(chunk) {
                let record = Some(item.to_record()).filter(|r| finite(r));
                groups
                    .entry(chunk)
                    .or_default()
                    .push((Live::Item(id), record));
            }
        }
        for (&id, mob) in &self.mobs {
            let chunk = mob.position.chunk();
            // A rider is stored inside its vehicle.
            if wanted(chunk) && self.rides.vehicle(id).is_none() {
                let record = self.record_with_riders(id).filter(|r| finite(r));
                groups
                    .entry(chunk)
                    .or_default()
                    .push((Live::Mob(id), record));
            }
        }
        for (&id, projectile) in &self.projectiles {
            let chunk = projectile.position.chunk();
            if wanted(chunk) {
                let owner = self
                    .players
                    .iter()
                    .find(|p| p.entity_id == projectile.owner)
                    .map(|p| p.profile.uuid);
                let record = Some(projectile.to_record(owner))
                    .filter(|r| finite(r) && projectile.fishing.is_none());
                groups
                    .entry(chunk)
                    .or_default()
                    .push((Live::Projectile(id), record));
            }
        }
        for (&id, orb) in &self.orbs {
            let chunk = orb.position.chunk();
            if wanted(chunk) {
                let record = Some(orb.to_record()).filter(|r| finite(r));
                groups
                    .entry(chunk)
                    .or_default()
                    .push((Live::Orb(id), record));
            }
        }
        for (&id, tnt) in &self.tnts {
            let chunk = tnt.position.chunk();
            if wanted(chunk) {
                let record = Some(tnt.to_record()).filter(|r| finite(r));
                groups
                    .entry(chunk)
                    .or_default()
                    .push((Live::Tnt(id), record));
            }
        }
        for (&id, crystal) in &self.crystals {
            let chunk = crystal.position.chunk();
            if wanted(chunk) {
                let record = Some(crystal.to_record()).filter(|r| finite(r));
                groups
                    .entry(chunk)
                    .or_default()
                    .push((Live::Crystal(id), record));
            }
        }
        for (&id, falling) in &self.falling {
            let chunk = falling.position.chunk();
            if wanted(chunk) {
                let record = Some(falling.to_record()).filter(|r| finite(r));
                groups
                    .entry(chunk)
                    .or_default()
                    .push((Live::Falling(id), record));
            }
        }
        for (&id, vehicle) in &self.vehicles {
            let chunk = vehicle.position.chunk();
            if wanted(chunk) && self.rides.vehicle(id).is_none() {
                let record = self.record_with_riders(id).filter(|r| finite(r));
                groups
                    .entry(chunk)
                    .or_default()
                    .push((Live::Vehicle(id), record));
            }
        }
        for (&id, hanging) in &self.hangings {
            let chunk = hanging.pos.chunk();
            if wanted(chunk) {
                let record = Some(hanging.to_record()).filter(|r| finite(r));
                groups
                    .entry(chunk)
                    .or_default()
                    .push((Live::Hanging(id), record));
            }
        }
        for cloud in &self.clouds {
            let chunk = cloud.position.chunk();
            if wanted(chunk) {
                let record = Some(cloud.to_record()).filter(|r| finite(r));
                groups.entry(chunk).or_default().push((Live::Cloud(cloud.id), record));
            }
        }
        for (&id, special) in &self.specials {
            let chunk = special.position.chunk();
            if wanted(chunk) {
                let record = Some(special.to_record()).filter(|r| finite(r));
                groups
                    .entry(chunk)
                    .or_default()
                    .push((Live::Special(id), record));
            }
        }
        groups
    }

    /// Makes the stored entities of freshly loaded, viewed chunks live.
    pub(super) fn restore_entities(&mut self) {
        let mut live_uuids: Option<HashSet<Uuid>> = None;
        while let Some(pos) = self.chunks.pop_restore() {
            let uuids = live_uuids.get_or_insert_with(|| {
                self.items
                    .values()
                    .map(|i| i.uuid)
                    .chain(self.mobs.values().map(|m| m.uuid))
                    .chain(self.projectiles.values().map(|p| p.uuid))
                    .chain(self.orbs.values().map(|o| o.uuid))
                    .chain(self.tnts.values().map(|t| t.uuid))
                    .chain(self.crystals.values().map(|c| c.uuid))
                    .chain(self.falling.values().map(|f| f.uuid))
                    .chain(self.vehicles.values().map(|v| v.uuid))
                    .chain(self.hangings.values().map(|h| h.uuid))
                    .chain(self.clouds.iter().map(|c| c.uuid))
                    .chain(self.specials.values().map(|s| s.uuid))
                    .collect()
            });
            let mut loaded: Vec<i32> = Vec::new();
            for record in self.chunks.take_restorable(pos) {
                if !uuids.insert(record.uuid) {
                    continue; // Already live: a second copy would duplicate it.
                }
                let id = record.id.clone();
                if record.is_unknown() {
                    continue;
                }
                let restored = self.restore_record(record);
                if restored.is_none() {
                    tracing::warn!(x = pos.x, z = pos.z, %id, "cannot restore a stored entity; dropped");
                }
                loaded.extend(restored);
            }
            // `EntitiesLoadEvent`: the chunk's entities are live now (only a chunk that had some).
            if !loaded.is_empty() && self.listening() {
                let mut nums = vec![self.dim.index() as f64, f64::from(pos.x), f64::from(pos.z)];
                nums.extend(loaded.iter().map(|id| f64::from(*id)));
                self.occur("entities_load", Vec::new(), &mut nums);
            }
        }
    }

    /// Makes one stored entity live, by its kind (None for an unknown kind or one that cannot be restored).
    pub(super) fn restore_record(&mut self, record: EntityRecord) -> Option<i32> {
        match record.data {
            composter_world::EntityData::Item { .. } => self.restore_item(record),
            composter_world::EntityData::Mob { .. } => self.restore_mob(record),
            composter_world::EntityData::Projectile { .. } => self.restore_projectile(record),
            composter_world::EntityData::Orb { .. } => self.restore_orb(record),
            composter_world::EntityData::PrimedTnt { .. } => self.restore_tnt(record),
            composter_world::EntityData::EndCrystal { .. } => self.restore_crystal(record),
            composter_world::EntityData::FallingBlock { .. } => self.restore_falling_block(record),
            composter_world::EntityData::Vehicle => self.restore_vehicle(record),
            composter_world::EntityData::Hanging(_) | composter_world::EntityData::ArmorStand(_) => {
                self.restore_hanging(record)
            }
            composter_world::EntityData::Special if record.id == "minecraft:area_effect_cloud" => self.restore_cloud(record),
            composter_world::EntityData::Special => self.restore_special(record),
            composter_world::EntityData::Unknown => None,
        }
    }
    /// Moves the live entities of chunks nobody views into the chunks' stored form.
    pub(super) fn stash_entities(&mut self) {
        let mut columns = self.chunks.unviewed_loaded();
        if self.listening() {
            columns.retain(|pos| self.chunks.unload_save.contains_key(pos));
        }
        self.stash_columns(columns);
    }

    pub(super) fn stash_columns(&mut self, unviewed: Vec<ChunkPos>) {
        if unviewed.is_empty() {
            return;
        }
        let set: HashSet<ChunkPos> = unviewed.iter().copied().collect();
        let mut groups = self.collect_entities(|c| set.contains(&c));
        for pos in unviewed {
            let group = groups.remove(&pos).unwrap_or_default();
            if group.is_empty() && !self.chunks.is_live(pos) {
                continue;
            }
            // `EntitiesUnloadEvent`: told while the entities are still live (and so can be inspected).
            if !group.is_empty() && self.listening() {
                let mut nums = vec![self.dim.index() as f64, f64::from(pos.x), f64::from(pos.z)];
                nums.extend(group.iter().map(|(live, _)| match live {
                    Live::Item(id)
                    | Live::Mob(id)
                    | Live::Projectile(id)
                    | Live::Orb(id)
                    | Live::Tnt(id)
                    | Live::Crystal(id)
                    | Live::Falling(id)
                    | Live::Vehicle(id)
                    | Live::Hanging(id)
                    | Live::Cloud(id)
                    | Live::Special(id) => f64::from(*id),
                }));
                self.occur("entities_unload", Vec::new(), &mut nums);
            }
            let mut records = Vec::new();
            for (live, record) in group {
                match live {
                    Live::Item(id) => {
                        self.items.remove(&id);
                    }
                    Live::Mob(id) | Live::Vehicle(id) => self.remove_with_riders(id),
                    Live::Projectile(id) => {
                        self.projectiles.remove(&id);
                    }
                    Live::Orb(id) => {
                        self.orbs.remove(&id);
                    }
                    Live::Tnt(id) => {
                        self.tnts.remove(&id);
                    }
                    Live::Crystal(id) => {
                        self.crystals.remove(&id);
                    }
                    Live::Falling(id) => {
                        self.falling.remove(&id);
                    }
                    Live::Hanging(id) => {
                        self.hangings.remove(&id);
                    }
                    Live::Cloud(id) => self.clouds.retain(|c| c.id != id),
                    Live::Special(id) => {
                        self.specials.remove(&id);
                    }
                }
                records.extend(record);
            }
            self.chunks.store_entities(pos, records, false);
        }
    }

    /// Copies every live entity into the stored form of the chunk it is in, so that the next
    /// write of changed chunks carries it.
    pub(super) fn snapshot_entities(&mut self) {
        let mut groups = self.collect_entities(|_| true);
        let mut positions: HashSet<ChunkPos> = groups.keys().copied().collect();
        positions.extend(self.chunks.live_entity_chunks());
        for pos in positions {
            let records = groups
                .remove(&pos)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(_, record)| record)
                .collect();
            self.chunks.store_entities(pos, records, true);
        }
    }
}

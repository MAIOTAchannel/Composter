//! Ordinary block/cart spawners: stage an entire mob tree before publishing it.
//! Java 26.3 loads passengers recursively and mounts them forcibly, without a
//! separate passenger count in SpawnData. These are MCS safety bounds, not
//! vanilla rules: Rides::rides_on searches 16 levels and a single attempt
//! may stage at most 256 mobs (both limits include the root). The normal
//! NBT decoder's byte/depth limits still apply. Reject malformed or unsupported
//! branches as a unit rather than silently losing a rider on save.

use super::{Compound, Game, Position, Tag, entities, number};
use crate::game::mobs::pets;
use uuid::Uuid;

const MAX_LEVELS: usize = 16;
const MAX_MOBS: usize = 256;

struct Node<'a> {
    entity: &'a Compound,
    kind: u32,
    parent: Option<usize>,
}

fn plan<'a>(
    entity: &'a Compound,
    parent: Option<usize>,
    level: usize,
    nodes: &mut Vec<Node<'a>>,
) -> Option<()> {
    if level > MAX_LEVELS || nodes.len() >= MAX_MOBS {
        return None;
    }
    let name = entity.get_str("id")?;
    let kind = if name.contains(':') {
        entities::id(name)?
    } else {
        entities::id(&format!("minecraft:{name}"))?
    };
    entities::mob(kind)?;
    let index = nodes.len();
    nodes.push(Node {
        entity,
        kind,
        parent,
    });
    match entity.get("Passengers") {
        None => {}
        Some(Tag::List(children)) if children.len() <= MAX_MOBS - nodes.len() => {
            for child in children {
                plan(child.as_compound()?, Some(index), level + 1, nodes)?;
            }
        }
        _ => return None,
    }
    Some(())
}

/// Bound the borrowed tree *before* cloning either SpawnData or a chosen
/// potential. An invalid selection must not fall back to the default pig.
pub(super) fn checked_copy(data: &Compound) -> Compound {
    let valid = data
        .get("entity")
        .and_then(Tag::as_compound)
        .and_then(|root| plan(root, None, 1, &mut Vec::new()));
    if valid.is_some() {
        data.clone()
    } else {
        Compound::new()
    }
}

impl Game {
    fn spawner_uuid_taken(&self, uuid: Uuid) -> bool {
        self.players.iter().any(|p| p.profile.uuid == uuid)
            || self.mobs.values().any(|e| e.uuid == uuid)
            || self.vehicles.values().any(|e| e.uuid == uuid)
            || self.items.values().any(|e| e.uuid == uuid)
            || self.orbs.values().any(|e| e.uuid == uuid)
            || self.projectiles.values().any(|e| e.uuid == uuid)
            || self.tnts.values().any(|e| e.uuid == uuid)
            || self.crystals.values().any(|e| e.uuid == uuid)
            || self.hangings.values().any(|e| e.uuid == uuid)
            || self.falling.values().any(|e| e.uuid == uuid)
            || self.specials.values().any(|e| e.uuid == uuid)
            || self.lightning.values().any(|e| e.uuid == uuid)
    }

    fn stage_spawner_mob(&mut self, node: &Node<'_>, position: Position) -> Option<i32> {
        let kind = node.kind;
        let entity = node.entity;
        if node.parent.is_none() && entity.0.len() == 1 {
            return self.create_fresh_mob(kind, position);
        }
        // Exclude nested records: every child is independently normalized and
        // validated at the root's position, then linked via the ride registry.
        let mut raw = Compound(
            entity
                .0
                .iter()
                .filter(|(k, _)| k.as_str() != "Passengers")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        );
        let uuid = pets::uuid_from_ints(raw.get("UUID")).unwrap_or_else(|| self.rng.uuid());
        // Previously staged nodes are already in the map: this also rejects
        // duplicate siblings and UUID cycles back to any ancestor.
        if self.spawner_uuid_taken(uuid) {
            return None;
        }
        raw.insert("UUID", Tag::IntArray(pets::uuid_to_ints(uuid)));
        raw.insert("id", Tag::string(entities::name(kind)?));
        raw.insert(
            "Pos",
            Tag::List(vec![
                Tag::Double(position.x),
                Tag::Double(position.y),
                Tag::Double(position.z),
            ]),
        );
        if node.parent.is_none() {
            raw.insert(
                "Rotation",
                Tag::List(vec![
                    Tag::Float(self.rng.next_f32() * 360.0),
                    Tag::Float(0.0),
                ]),
            );
        }
        if raw.get("Health").is_none() {
            // The saved-entity format defaults absent health to one, while a
            // spawner uses the mob's full (possibly configured) maximum.
            raw.insert("Health", Tag::Float(f32::MAX));
        }
        if let Some(size) = number(raw.get("Size")) {
            raw.insert("Size", Tag::Int(size.clamp(0, 126) as i32));
        }
        let mut record = composter_anvil::entity_from_nbt(&raw);
        for v in &mut record.motion {
            if !v.is_finite() || v.abs() > 10.0 {
                *v = 0.0;
            }
        }
        for v in &mut record.rotation {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
        let id = self.restore_mob(record)?;
        if let Some(Tag::Compound(gear)) = entity.get("equipment")
            && let Some(mob) = self.mobs.get_mut(&id)
        {
            for slot in gear.0.keys() {
                mob.configure_drop_chance(slot, None);
            }
        }
        Some(id)
    }

    /// Only discard IDs from this attempt. Even when a hook already removed
    /// a member, forget both ends of its ride links without dropping loot.
    pub(super) fn discard_spawn_group(&mut self, ids: &[i32]) {
        for &id in ids.iter().rev() {
            self.rides.forget(id);
            self.mobs.remove(&id);
        }
    }

    pub(super) fn spawn_from_template(
        &mut self,
        position: Position,
        entity: &Compound,
        data: &Compound,
    ) -> Option<Vec<i32>> {
        let mut nodes = Vec::new();
        plan(entity, None, 1, &mut nodes)?;
        let mut ids = Vec::with_capacity(nodes.len());
        for node in &nodes {
            let Some(id) = self.stage_spawner_mob(node, position) else {
                self.discard_spawn_group(&ids);
                return None;
            };
            ids.push(id);
            if let Some(parent) = node.parent
                && !self.rides.link(id, ids[parent])
            {
                self.discard_spawn_group(&ids);
                return None;
            }
        }
        for &id in &ids {
            if self.rides.is_ridden(id) {
                self.snap_riders(id);
            }
        }
        if let Some(Tag::Compound(equipment)) = data.get("equipment")
            && let Some(table) = equipment.get_str("loot_table")
        {
            self.equip_from_spawn_table(ids[0], table, equipment.get("slot_drop_chances"));
        }
        // One MobSpawn per member, parent before children, followed by one
        // SpawnerSpawn for the root in the caller. A veto stops later hooks.
        for &id in &ids {
            let at = self.mobs.get(&id).map(|mob| mob.position);
            if at
                .and_then(|at| self.publish_mob_spawn(id, at, Some("SPAWNER")))
                .is_none()
                || ids.iter().any(|id| !self.mobs.contains_key(id))
            {
                self.discard_spawn_group(&ids);
                return None;
            }
        }
        Some(ids)
    }
}

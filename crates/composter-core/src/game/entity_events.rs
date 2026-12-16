//! Announcements about the life of an entity that the Bukkit bridge turns into events
//! (`EntitySpawnEvent`, `EntityRemoveEvent`, `EntityDropItemEvent`, `EntityTransformEvent`, ...).
//! Every helper does nothing without an extension. They fire while the entity is still
//! reachable through the `CoreApi` (spawns: just after it was added; removals: just before it
//! goes), like CraftBukkit does.

use uuid::Uuid;

use composter_world::{BlockPos, Face};

use super::Game;
use crate::extension::EntityRef;
use crate::session::{Position, Velocity};

/// What the bridge needs to describe an entity that is already out of its map when the removal is
/// announced (an entity that is being ticked is taken out of its map for the duration).
pub(super) struct Gone {
    pub type_name: &'static str,
    pub uuid: Uuid,
    pub position: Position,
    pub velocity: Velocity,
}

/// What a thrown projectile hit: an entity, a block (with the face) or neither.
pub(super) struct Hit {
    pub entity: Option<EntityRef>,
    pub block: Option<(BlockPos, Face)>,
}

impl Hit {
    /// Appends the hit to an occurrence: `strs[0]` is the hit player's uuid (empty otherwise) and
    /// `nums` gets `[entity id or -1, 1 when a block was hit, x, y, z, face]` (the face is
    /// 0 down, 1 up, 2 north, 3 south, 4 west, 5 east).
    pub(super) fn append(&self, game: &Game, strs: &mut Vec<String>, nums: &mut Vec<f64>) {
        let (player, id) = match self.entity {
            Some(EntityRef::Player(uuid)) => (
                uuid.to_string(),
                game.players.iter().find(|p| p.profile.uuid == uuid).map_or(-1, |p| p.entity_id),
            ),
            Some(EntityRef::Entity(id)) => (String::new(), id),
            None => (String::new(), -1),
        };
        strs.insert(0, player);
        nums.push(f64::from(id));
        match self.block {
            Some((pos, face)) => nums.extend([1.0, f64::from(pos.x), f64::from(pos.y), f64::from(pos.z), f64::from(face as u8)]),
            None => nums.extend([0.0; 5]),
        }
    }
}

impl Game {
    /// `EntitySpawnEvent` for an entity that is not a mob, an item or a projectile (those have
    /// their own events): false when a plugin cancelled it and the caller must remove the entity.
    pub(super) fn entity_spawn_allowed(&mut self, id: i32) -> bool {
        !self.listening() || !self.occur("entity_spawn", Vec::new(), &mut vec![f64::from(id)])
    }

    /// `EntityRemoveEvent`: `cause` is the Bukkit `EntityRemoveEvent.Cause` name (`DEATH`,
    /// `DESPAWN`, `PICKUP`, `MERGE`, ...). `gone` describes entities that left their map already.
    /// What a mob (that is about to leave the tables) looks like to `announce_removal`: a dying mob is no
    /// longer a world entity for the extension, so the payload has to describe it.
    pub(super) fn mob_gone(&self, id: i32) -> Option<Gone> {
        let mob = self.mobs.get(&id)?;
        Some(Gone { type_name: mob.name, uuid: mob.uuid, position: mob.position, velocity: mob.velocity })
    }

    pub(super) fn announce_removal(&mut self, id: i32, cause: &'static str, gone: Option<Gone>) {
        if !self.listening() {
            return;
        }
        let mut strs = vec![cause.to_owned()];
        let mut nums = vec![f64::from(id)];
        if let Some(g) = gone {
            strs.push(g.type_name.to_owned());
            strs.push(g.uuid.to_string());
            nums.extend([
                g.position.x,
                g.position.y,
                g.position.z,
                g.velocity.x,
                g.velocity.y,
                g.velocity.z,
            ]);
        }
        self.occur("entity_remove", strs, &mut nums);
    }

    /// `EntityDropItemEvent`: the item entity `item` was just dropped by the entity `dropper`.
    /// Cancelling removes the item again; false in that case.
    pub(super) fn entity_drop_allowed(&mut self, dropper: i32, item: i32) -> bool {
        !self.listening()
            || !self.occur("entity_drop_item", Vec::new(), &mut vec![f64::from(dropper), f64::from(item)])
    }

    /// `Pig.thunderHit`: a pig struck by the bolt `bolt` becomes a zombified piglin unless the world
    /// is peaceful (`PigZapEvent`, then `EntityTransformEvent` with `LIGHTNING`). True when it was replaced;
    /// when a plugin cancels either event the pig is only hurt and set on fire by the caller.
    pub(super) fn thunder_hit_pig(&mut self, id: i32, bolt: i32) -> bool {
        if self.world.difficulty == composter_world::Difficulty::Peaceful
            || !self.mobs.get(&id).is_some_and(|m| m.alive() && m.name == "minecraft:pig")
        {
            return false;
        }
        if self.listening()
            && self.occur("pig_zap", Vec::new(), &mut vec![f64::from(id), f64::from(bolt)])
        {
            return false;
        }
        self.convert_mob_because(id, "minecraft:zombified_piglin", "LIGHTNING").is_some()
    }

    /// Drops `stack` from the entity `dropper` the way `Entity.spawnAtLocation` does and fires
    /// `EntityDropItemEvent`. The item entity's id when it stayed.
    pub(super) fn drop_item_from(
        &mut self,
        dropper: i32,
        position: Position,
        stack: crate::session::ItemStack,
        velocity: Velocity,
        pickup_delay: u32,
    ) -> Option<i32> {
        let id = self.spawn_item_raw(position, stack, velocity, pickup_delay)?;
        if self.entity_drop_allowed(dropper, id) {
            Some(id)
        } else {
            self.items.remove(&id);
            None
        }
    }
}

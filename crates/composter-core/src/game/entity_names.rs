//! `Entity.DATA_CUSTOM_NAME` and `DATA_CUSTOM_NAME_VISIBLE` for every entity that is not a mob or an armor stand
//! (those two sync their names with their own state). Both data items live on `Entity`, so vanilla syncs them for
//! dropped items, vehicles, falling blocks, primed TNT, item frames, paintings, projectiles, experience orbs, area
//! effect clouds and end crystals alike (`CustomName` / `CustomNameVisible` are saved with every entity). Nothing
//! in vanilla names them in play (`NameTagItem` only works on living entities); the names come from stored
//! entities, `/summon` NBT, and the Bukkit `Entity.setCustomName`. Players have no `CustomName` (their name is the
//! profile, team and scoreboard), so they are left out. The clients draw the name over the entity when it is
//! visible, or while the player looks at it (`EntityRenderer.shouldShowName`).

use composter_nbt::Tag;
use composter_world::EntityCommon;

use super::Game;

type Name = (Option<Tag>, bool);

/// Ticks a name entry outlives its entity's last sync.
const NAME_KEEP_TICKS: u64 = 400;

impl Game {
    /// The common fields of any entity the game keeps (`None` for players, lightning and unknown ids).
    pub(super) fn entity_common(&self, id: i32) -> Option<&EntityCommon> {
        self.mobs
            .get(&id)
            .map(|e| &e.common)
            .or_else(|| self.items.get(&id).map(|e| &e.common))
            .or_else(|| self.vehicles.get(&id).map(|e| &e.common))
            .or_else(|| self.falling.get(&id).map(|e| &e.common))
            .or_else(|| self.tnts.get(&id).map(|e| &e.common))
            .or_else(|| self.hangings.get(&id).map(|e| &e.common))
            .or_else(|| self.crystals.get(&id).map(|e| &e.common))
            .or_else(|| self.specials.get(&id).map(|e| &e.common))
            .or_else(|| self.projectiles.get(&id).map(|e| &e.common))
            .or_else(|| self.orbs.get(&id).map(|e| &e.common))
            .or_else(|| self.clouds.iter().find(|c| c.id == id).map(|c| &c.common))
    }

    pub(super) fn entity_common_mut(&mut self, id: i32) -> Option<&mut EntityCommon> {
        if self.mobs.contains_key(&id) {
            return self.mobs.get_mut(&id).map(|e| &mut e.common);
        }
        if let Some(e) = self.items.get_mut(&id) {
            return Some(&mut e.common);
        }
        if let Some(e) = self.vehicles.get_mut(&id) {
            return Some(&mut e.common);
        }
        if let Some(e) = self.falling.get_mut(&id) {
            return Some(&mut e.common);
        }
        if let Some(e) = self.tnts.get_mut(&id) {
            return Some(&mut e.common);
        }
        if let Some(e) = self.hangings.get_mut(&id) {
            return Some(&mut e.common);
        }
        if let Some(e) = self.crystals.get_mut(&id) {
            return Some(&mut e.common);
        }
        if let Some(e) = self.specials.get_mut(&id) {
            return Some(&mut e.common);
        }
        if let Some(e) = self.projectiles.get_mut(&id) {
            return Some(&mut e.common);
        }
        if let Some(e) = self.orbs.get_mut(&id) {
            return Some(&mut e.common);
        }
        self.clouds.iter_mut().find(|c| c.id == id).map(|c| &mut c.common)
    }

    /// The name the generic sync announces for `id`: nothing for mobs and armor stands (their own state carries it).
    pub(super) fn generic_entity_name(&self, id: i32) -> Name {
        if self.mobs.contains_key(&id) || self.hangings.get(&id).is_some_and(|h| h.stand().is_some()) {
            return (None, false);
        }
        self.entity_common(id).map_or((None, false), |c| (c.custom_name(), c.custom_name_visible()))
    }

    /// The `EntityName` updates for the entities (`ids`) whose name differs from the one last announced, and the
    /// bookkeeping for entities that are gone.
    pub(super) fn name_updates(&mut self, ids: &[i32]) -> Vec<(i32, crate::session::ViewUpdate)> {
        let mut updates = Vec::new();
        for &id in ids {
            let now = self.generic_entity_name(id);
            let before = self.name_synced.get(&id).map_or((None, false), |(n, v, _)| (n.clone(), *v));
            if now != before {
                updates.push((
                    id,
                    crate::session::ViewUpdate::EntityName {
                        entity_id: id,
                        custom_name: now.0.clone(),
                        name_visible: now.1,
                    },
                ));
            }
            if now == (None, false) {
                self.name_synced.remove(&id);
            } else {
                self.name_synced.insert(id, (now.0, now.1, self.ticks));
            }
        }
        // `sync_entities` runs once per dimension: an entry is dropped only after its entity was not seen for a
        // while (it left, or went to another dimension; a viewer is told the current name when it spawns again).
        let now = self.ticks;
        self.name_synced.retain(|_, (_, _, seen)| now.saturating_sub(*seen) < NAME_KEEP_TICKS);
        updates
    }

    /// `Entity.getCustomName` / `isCustomNameVisible` through the Bukkit bridge (`entity_prop`).
    pub(super) fn entity_prop_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        let id: i32 = a.first()?.parse().ok()?;
        let key = a.get(1)?.as_str();
        if op == "entity_prop" {
            let common = self.entity_common(id)?;
            return match key {
                "custom_name" => Some(common.custom_name().iter().map(crate::session::custom_name_text).collect()),
                "custom_name_visible" => Some(vec![i32::from(common.custom_name_visible()).to_string()]),
                _ => None,
            };
        }
        let value = a.get(2).map(String::as_str).unwrap_or("");
        match key {
            "custom_name" => {
                let name = (!value.is_empty()).then(|| Tag::String(value.to_owned()));
                if let Some(mob) = self.mobs.get_mut(&id) {
                    mob.apply_custom_name(name);
                } else {
                    self.entity_common_mut(id)?.set_custom_name(name);
                }
            }
            "custom_name_visible" => self.entity_common_mut(id)?.set_custom_name_visible(value == "1"),
            _ => return None,
        }
        Some(Vec::new())
    }
}

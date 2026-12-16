//! End crystals (`EndCrystal`, `EndCrystalItem`).
//!
//! A crystal is a 2 x 2 entity. Hurt by anything except an explosion it explodes with power 6;
//! hurt by an explosion it only vanishes (`IS_EXPLOSION` check). Either way the dragon fight
//! learns about it (`EnderDragonFight.onCrystalDestroyed`). A crystal puts fire into its own
//! cell while the End has a fight. The healing beam to the dragon is drawn by the clients; the
//! server only keeps `beam_target` (the respawn ritual beam) and `show_bottom`.

use composter_data::{blocks, items};
use composter_world::{BlockPos, EntityCommon, EntityData, EntityRecord};
use uuid::Uuid;

use super::blocks::ContainerFate;
use super::explosion::{Source, Spec};
use super::phys::Bx;
use super::{EntityState, Game};
use crate::session::{GameMode, Hand, Position, Rotation};

/// `EndCrystal` entity type size.
pub(in crate::game) const SIZE: f64 = 2.0;
const POWER: f32 = 6.0;

pub(in crate::game) struct Crystal {
    pub uuid: Uuid,
    /// Feet of the entity (centre of the bottom face).
    pub position: Position,
    pub rotation: Rotation,
    /// `DATA_BEAM_TARGET`.
    pub beam_target: Option<BlockPos>,
    /// `DATA_SHOW_BOTTOM`: the bedrock slab under the crystal.
    pub show_bottom: bool,
    /// The beam target the clients were last told.
    pub synced_beam: Option<BlockPos>,
    pub common: EntityCommon,
}

impl Crystal {
    pub fn bbox(&self) -> Bx {
        Bx::around(self.position, SIZE, SIZE)
    }

    pub fn state(&self) -> EntityState {
        EntityState {
            position: self.position,
            rotation: self.rotation,
            on_ground: false,
        }
    }

    pub(super) fn to_record(&self) -> EntityRecord {
        EntityRecord {
            id: "minecraft:end_crystal".to_string(),
            uuid: self.uuid,
            position: [self.position.x, self.position.y, self.position.z],
            motion: [0.0; 3],
            rotation: [self.rotation.yaw, self.rotation.pitch],
            on_ground: false,
            common: self.common.clone(),
            data: EntityData::EndCrystal {
                beam_target: self.beam_target.map(|p| [p.x, p.y, p.z]),
                show_bottom: self.show_bottom,
            },
        }
    }

    /// Whether the crystal is permanently invulnerable (the respawn ritual's crystals).
    pub fn invulnerable(&self) -> bool {
        self.common.invulnerable
    }
}

/// What hurts a crystal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum CrystalHit {
    /// An explosion: the crystal vanishes without exploding itself.
    Explosion,
    /// A player's melee hit.
    Player(usize),
    /// A projectile, shot by a player or not.
    Projectile(Option<usize>),
    /// Something else (fire, commands): explodes.
    #[cfg(test)]
    Other,
}

impl Game {
    /// Adds a crystal standing at `position` (feet).
    pub(super) fn spawn_crystal(
        &mut self,
        position: Position,
        show_bottom: bool,
        beam_target: Option<BlockPos>,
        invulnerable: bool,
    ) -> i32 {
        let id = self.alloc_entity_id();
        let common = EntityCommon {
            invulnerable,
            ..EntityCommon::default()
        };
        let crystal = Crystal {
            uuid: self.rng.uuid(),
            position,
            rotation: Rotation {
                yaw: self.rng.next_f32() * 360.0,
                pitch: 0.0,
            },
            beam_target,
            show_bottom,
            synced_beam: beam_target,
            common,
        };
        self.crystals.insert(id, crystal);
        if !self.entity_spawn_allowed(id) {
            self.crystals.remove(&id);
        }
        id
    }

    pub(super) fn restore_crystal(&mut self, record: EntityRecord) -> Option<i32> {
        let EntityData::EndCrystal {
            beam_target,
            show_bottom,
        } = record.data
        else {
            return None;
        };
        let position = Position {
            x: record.position[0],
            y: record.position[1],
            z: record.position[2],
        };
        let beam = beam_target.map(|p| BlockPos::new(p[0], p[1], p[2]));
        let id = self.alloc_entity_id();
        self.crystals.insert(
            id,
            Crystal {
                uuid: record.uuid,
                position,
                rotation: Rotation {
                    yaw: record.rotation[0],
                    pitch: record.rotation[1],
                },
                beam_target: beam,
                show_bottom,
                synced_beam: beam,
                common: record.common,
            },
        );
        Some(id)
    }

    /// The crystals whose box intersects `bx`.
    pub(super) fn crystals_in(&self, bx: &Bx) -> Vec<i32> {
        self.crystals
            .iter()
            .filter(|(_, c)| c.bbox().intersects(bx))
            .map(|(&id, _)| id)
            .collect()
    }

    /// The crystal with this uuid.
    pub(super) fn crystal_by_uuid(&self, uuid: Uuid) -> Option<i32> {
        self.crystals
            .iter()
            .find(|(_, c)| c.uuid == uuid)
            .map(|(&id, _)| id)
    }

    /// `EndCrystal.hurtServer`. False when the crystal is gone or invulnerable.
    pub(super) fn hit_crystal(&mut self, id: i32, hit: CrystalHit) -> bool {
        if self.crystals.get(&id).is_none_or(Crystal::invulnerable) {
            return false;
        }
        let crystal = self.crystals.remove(&id).expect("checked above");
        if hit != CrystalHit::Explosion {
            let p = crystal.position;
            self.explode(Spec {
                center: [p.x, p.y, p.z],
                radius: POWER,
                fire: false,
                interaction: self.destroy_interaction(composter_world::gamerules::Rule::BlockExplosionDropDecay),
                source: Source {
                    mob: None,
                    entity: true,
                },
            });
        }
        let by_player = match hit {
            CrystalHit::Player(i) | CrystalHit::Projectile(Some(i)) => Some(i),
            _ => None,
        };
        self.fight_crystal_destroyed(id, crystal.uuid, crystal.position, by_player);
        true
    }

    /// `EndCrystal.tick`: while the End has a fight the crystal lights its own cell.
    pub(super) fn tick_crystals(&mut self) {
        if self.dim != composter_world::Dimension::End || self.crystals.is_empty() {
            return;
        }
        let Some(fire) = blocks::default_state("minecraft:fire") else {
            return;
        };
        let cells: Vec<BlockPos> = self
            .crystals
            .values()
            .map(|c| {
                BlockPos::new(
                    c.position.x.floor() as i32,
                    c.position.y.floor() as i32,
                    c.position.z.floor() as i32,
                )
            })
            .collect();
        for cell in cells {
            if self.block_at(cell).is_some_and(|s| s.is_air()) {
                self.apply_block_changes(&[(cell, fire)], ContainerFate::Drop);
            }
        }
    }

    /// `EndCrystalItem.useOn`: a crystal on top of obsidian or bedrock. True when placed.
    pub(super) fn use_end_crystal(
        &mut self,
        i: usize,
        hand: Hand,
        clicked: BlockPos,
        state: composter_world::BlockState,
    ) -> bool {
        let slot = self.hand_slot(i, hand);
        let holds = self.players[i].inventory[slot]
            .as_ref()
            .is_some_and(|s| items::name(s.item) == Some("minecraft:end_crystal"));
        if !holds || !matches!(self.players[i].game_mode, GameMode::Creative | GameMode::Survival | GameMode::Adventure)
        {
            return false;
        }
        if !matches!(
            blocks::name(state),
            Some("minecraft:obsidian" | "minecraft:bedrock")
        ) {
            return false;
        }
        let above = BlockPos::new(clicked.x, clicked.y + 1, clicked.z);
        if !self.block_at(above).is_some_and(|s| s.is_air()) {
            return false;
        }
        let (x, y, z) = (
            f64::from(above.x),
            f64::from(above.y),
            f64::from(above.z),
        );
        let area = Bx {
            min: [x, y, z],
            max: [x + 1.0, y + 2.0, z + 1.0],
        };
        if !self.entities_in(&area).is_empty() {
            return false;
        }
        let id = self.spawn_crystal(
            Position {
                x: x + 0.5,
                y,
                z: z + 0.5,
            },
            false,
            None,
            false,
        );
        // `EntityPlaceEvent`: a cancelled crystal is taken back and the item stays.
        if !self.entity_place_allowed(id, i, hand, clicked, composter_world::Face::Up) {
            self.crystals.remove(&id);
            return true;
        }
        if self.dim == composter_world::Dimension::End {
            self.fight_try_respawn();
        }
        self.consume_hand_item(i, hand);
        true
    }

    /// Whether anything stands in `area`: players, mobs, items and crystals.
    pub(super) fn entities_in(&self, area: &Bx) -> Vec<i32> {
        let mut found = Vec::new();
        for p in &self.players {
            if p.here && !p.closing && p.game_mode != GameMode::Spectator
                && super::items::player_box(p).intersects(area)
            {
                found.push(p.entity_id);
            }
        }
        for (&id, m) in &self.mobs {
            if m.bbox().intersects(area) {
                found.push(id);
            }
        }
        for (&id, item) in &self.items {
            if item.bbox().intersects(area) {
                found.push(id);
            }
        }
        found.extend(self.crystals_in(area));
        found
    }
}

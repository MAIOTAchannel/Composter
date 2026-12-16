//! Per-connection camera settings. The command grants the numbers, the camera
//! chooses the registered definition, and #321 only carries consent and an ID.
//! Nothing here affects interaction checks, hit results, or another player's view.

use crate::conn::{Conn, ConnError};
use composter_bedrock_protocol::codec::Vec2;
use composter_bedrock_protocol::packets::{
    AimAssistAction, AimAssistMode, CameraAimAssist, CameraInstruction, CameraPreset,
    CameraPresetAssist, CameraPresets, ClientAimAssistAction, ClientCameraAimAssist,
};
use composter_bedrock_protocol::packets::{
    AssistActorPriority, AssistCategory, AssistOperation, AssistPreset,
    CameraAimAssistActorPriority, CameraAimAssistPresets, EntityMetadata, EntityProperties,
    MetadataValue, SetActorData, entity_data,
};
use composter_core::session::{ASSISTED_FIRST_PERSON, NpcState, TRADING_ASSIST};
use std::collections::HashMap;

// This is a server-authored trading accessibility profile, not BDS default
// weights. Fall back to species-level priorities when no individual binding
// is available. It does not grant interaction or alter merchant offers.
fn trading_registry() -> CameraAimAssistPresets {
    let category = "merchant";
    CameraAimAssistPresets {
        categories: vec![AssistCategory {
            name: category.into(),
            entities: vec![
                ("minecraft:villager_v2".into(), 50),
                ("minecraft:wandering_trader".into(), 50),
            ],
            entity_default: Some(0),
            block_default: Some(0),
            ..Default::default()
        }],
        presets: vec![AssistPreset {
            identifier: TRADING_ASSIST.into(),
            exclude_entities: vec!["minecraft:player".into()],
            default_category: Some(category.into()),
            hand_category: Some(category.into()),
            ..Default::default()
        }],
        operation: AssistOperation::Set,
    }
}

fn trading_priority(npc: &NpcState, baby: bool) -> i32 {
    // Profession IDs 0 and 11 are None and Nitwit in core::game::trading.
    if baby || npc.unhappy || (npc.villager && matches!(npc.profession, 0 | 11)) {
        0
    } else if npc.villager {
        50 + 10 * npc.level.clamp(1, 5)
    } else {
        80
    }
}

#[derive(Default)]
struct MerchantBindings {
    // The actor key is a small per-viewer index, never a truncated world ID.
    // Do not reuse it while the actor still exists, including after opt-out.
    used: u128,
    by_entity: HashMap<i32, (u32, i32)>,
}

impl MerchantBindings {
    fn update(&mut self, id: i32, priority: i32) -> Option<(bool, AssistActorPriority)> {
        use std::collections::hash_map::Entry;
        let (bind, slot) = match self.by_entity.entry(id) {
            Entry::Occupied(mut entry) => {
                let (slot, previous) = entry.get_mut();
                if *previous == priority {
                    return None;
                }
                *previous = priority;
                (false, *slot)
            }
            Entry::Vacant(entry) => {
                let slot = self.used.trailing_ones();
                if slot == u128::BITS {
                    return None;
                }
                self.used |= 1u128 << slot;
                entry.insert((slot, priority));
                (true, slot)
            }
        };
        // One preset and one category, both at index zero. Reserve actor key
        // zero so an entity without explicit metadata cannot inherit a row.
        Some((
            bind,
            AssistActorPriority {
                preset: 0,
                category: 0,
                actor: slot as i32 + 1,
                priority,
            },
        ))
    }

    fn retire(&mut self, id: i32) {
        if let Some((slot, _)) = self.by_entity.remove(&id) {
            self.used &= !(1u128 << slot);
        }
    }
}

#[derive(Default)]
pub(crate) struct AssistState {
    grant: Option<CameraPresetAssist>,
    // Only true from sending the preset and its instruction until that camera is replaced.
    selected: bool,
    displayed: bool,
    declined: bool,
    registered: bool,
    merchants: MerchantBindings,
    merchants_dirty: bool,
}

fn send(conn: &mut Conn, settings: Option<CameraPresetAssist>) -> Result<(), ConnError> {
    // Clear ignores the settings, but still carries all required fields in range.
    let action = if settings.is_some() {
        AimAssistAction::Set
    } else {
        AimAssistAction::Clear
    };
    let settings = settings.unwrap_or(CameraPresetAssist {
        preset_id: None,
        mode: AimAssistMode::Angle,
        view_angle: Vec2 { x: 10.0, y: 10.0 },
        distance: 1.0,
    });
    conn.queue(CameraAimAssist {
        preset: settings.preset_id.unwrap_or_default(),
        view_angle: settings.view_angle,
        distance: settings.distance,
        mode: settings.mode,
        action,
        debug_render: false,
    })
}

impl AssistState {
    pub(crate) fn trading(&self) -> bool {
        self.displayed
            && self.grant.as_ref().and_then(|s| s.preset_id.as_deref()) == Some(TRADING_ASSIST)
    }

    pub(crate) fn merchant(
        &mut self,
        conn: &mut Conn,
        id: i32,
        npc: &NpcState,
        baby: bool,
    ) -> Result<(), ConnError> {
        if !self.trading() {
            self.merchants_dirty = true;
            return Ok(());
        }
        let Some((bind, row)) = self.merchants.update(id, trading_priority(npc, baby)) else {
            return Ok(());
        };
        // The shared tuple in actor metadata and #339 is documented in
        // Mojang developer_notes/us1477587 (protocol 924, still in both pins).
        // Update the row before assigning a recycled key to the new actor.
        conn.queue(CameraAimAssistActorPriority { entries: vec![row] })?;
        if bind {
            let mut metadata = EntityMetadata::new();
            metadata.set(
                entity_data::ASSIST_PRESET_ID,
                MetadataValue::Int(row.preset),
            );
            metadata.set(
                entity_data::ASSIST_CATEGORY_ID,
                MetadataValue::Int(row.category),
            );
            metadata.set(entity_data::ASSIST_ACTOR_ID, MetadataValue::Int(row.actor));
            conn.queue(SetActorData {
                entity_runtime_id: id as u64,
                metadata,
                properties: EntityProperties::default(),
                tick: 0,
            })?;
        }
        Ok(())
    }

    pub(crate) fn retire(&mut self, id: i32) {
        self.merchants.retire(id);
    }

    pub(crate) fn need_snapshot(&mut self) -> bool {
        self.trading() && std::mem::take(&mut self.merchants_dirty)
    }

    pub(crate) fn reset_actors(&mut self) {
        self.merchants_dirty = false;
        self.merchants = MerchantBindings::default();
    }

    /// Preserve direct /aimassist, but never inherit old parameters in a selected camera.
    pub(crate) fn grant(
        &mut self,
        conn: &mut Conn,
        settings: CameraPresetAssist,
    ) -> Result<(), ConnError> {
        if settings.preset_id.is_some() && !self.registered {
            // Always define the registry before referencing it from #316 or #198.
            conn.queue(trading_registry())?;
            self.registered = true;
        }
        self.grant = Some(settings);
        if self.selected {
            return self.select(conn);
        }
        if !self.declined {
            send(conn, self.grant.clone())?;
            self.displayed = true;
        }
        Ok(())
    }

    pub(crate) fn revoke(&mut self, conn: &mut Conn) -> Result<(), ConnError> {
        self.grant = None;
        self.displayed = false;
        send(conn, None)?;
        self.release(conn)
    }

    pub(crate) fn select(&mut self, conn: &mut Conn) -> Result<(), ConnError> {
        let Some(settings) = self.grant.clone() else {
            return Ok(());
        };
        // Transition from direct command mode to the camera's client opt-in path.
        self.hide(conn)?;
        conn.queue(CameraPresets {
            presets: vec![CameraPreset {
                name: ASSISTED_FIRST_PERSON.into(),
                parent: "minecraft:first_person".into(),
                aim_assist: Some(settings),
            }],
        })?;
        conn.queue(CameraInstruction {
            set_preset: Some(0),
            ..Default::default()
        })?;
        self.selected = true;
        Ok(())
    }

    fn hide(&mut self, conn: &mut Conn) -> Result<(), ConnError> {
        if self.displayed {
            send(conn, None)?;
            self.displayed = false;
        }
        Ok(())
    }

    /// Invalidate the preset before a spectator camera replaces the registry.
    pub(crate) fn replaced(&mut self, conn: &mut Conn) -> Result<(), ConnError> {
        if self.selected {
            self.selected = false;
            self.hide(conn)?;
        }
        Ok(())
    }

    pub(crate) fn release(&mut self, conn: &mut Conn) -> Result<(), ConnError> {
        if self.selected {
            self.replaced(conn)?;
            conn.queue(CameraInstruction {
                clear: true,
                ..Default::default()
            })?;
        }
        Ok(())
    }

    pub(crate) fn request(
        &mut self,
        conn: &mut Conn,
        request: ClientCameraAimAssist,
    ) -> Result<(), ConnError> {
        if request.action == ClientAimAssistAction::Clear {
            // Clearing never grants permission. It may omit the camera name.
            let known = request.camera_preset_id.is_empty()
                || (self.selected && request.camera_preset_id == ASSISTED_FIRST_PERSON);
            if known && (self.selected || self.displayed) {
                self.declined |= !request.allow_aim_assist;
                self.hide(conn)?;
            }
            return Ok(());
        }
        if !self.selected || request.camera_preset_id != ASSISTED_FIRST_PERSON {
            return Ok(());
        }
        let Some(settings) = self.grant.clone() else {
            return Ok(());
        };
        self.declined = !request.allow_aim_assist;
        if self.declined {
            self.hide(conn)?;
        } else if !self.displayed {
            send(conn, Some(settings))?;
            self.displayed = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_bounded_deduplicated_and_reclaimed_only_when_removed() {
        let mut actors = MerchantBindings::default();
        for id in 0..128 {
            let (new, row) = actors.update(9000 + id, 50).unwrap();
            assert!(new);
            assert_eq!(row.actor, id + 1);
        }
        assert!(actors.update(42, 70).is_none());
        assert!(actors.update(9010, 50).is_none());
        let (new, changed) = actors.update(9010, 80).unwrap();
        assert!(!new);
        assert_eq!((changed.actor, changed.priority), (11, 80));
        actors.retire(9010);
        actors.retire(9010);
        let (new, replaced) = actors.update(42, 80).unwrap();
        assert!(new);
        assert_eq!(replaced.actor, 11);
        assert!(actors.update(9010, 55).is_none());
    }

    #[test]
    fn a_trading_profile_does_not_favor_children_or_refusing_villagers() {
        let mut npc = NpcState {
            villager: true,
            profession: 9,
            villager_type: 0,
            level: 3,
            xp: 0,
            unhappy: false,
        };
        assert_eq!(trading_priority(&npc, false), 80);
        assert_eq!(trading_priority(&npc, true), 0);
        npc.unhappy = true;
        assert_eq!(trading_priority(&npc, false), 0);
        npc.unhappy = false;
        for profession in [0, 11] {
            npc.profession = profession;
            assert_eq!(trading_priority(&npc, false), 0);
        }
        npc.villager = false;
        assert_eq!(trading_priority(&npc, false), 80);
    }
}

//! Player attributes (`Player.createAttributes`): base values and attribute modifiers that plugins and
//! commands set, the vanilla value formula, and the sync to the client.
//!
//! The formula is `AttributeInstance.calculateValue`:
//! `(base + sum(add_value)) * (1 + sum(add_multiplied_base)) * product(1 + add_multiplied_total)`,
//! clamped to the attribute's range. Gameplay reads the value through [`Game::player_attribute_value`]:
//! max health, armor, armor toughness, knockback resistance, attack damage, the fall damage rules and
//! the interaction ranges are enforced by the core; the rest (movement speed, scale, step height,
//! gravity, jump strength, ...) is applied by the client from the synced values.

use std::collections::BTreeMap;

use uuid::Uuid;

use super::Game;
use super::boots::ATTRIBUTE_MOVEMENT_SPEED;
use crate::session::{AttributeSnapshot, Edition, ViewUpdate};

pub(in crate::game) const ADD_VALUE: u8 = 0;
pub(in crate::game) const ADD_MULTIPLIED_BASE: u8 = 1;
pub(in crate::game) const ADD_MULTIPLIED_TOTAL: u8 = 2;

/// `(name, minecraft:attribute registry id, minimum, maximum)` of the attributes a player has.
const PLAYER_ATTRIBUTES: &[(&str, i32, f64, f64)] = &[
    ("armor", 1, 0.0, 30.0),
    ("armor_toughness", 2, 0.0, 20.0),
    ("attack_damage", 3, 0.0, 2048.0),
    ("attack_knockback", 4, 0.0, 5.0),
    ("attack_speed", 5, 0.0, 1024.0),
    ("block_break_speed", 7, 0.0, 1024.0),
    ("block_interaction_range", 8, 0.0, 64.0),
    ("burning_time", 10, 0.0, 1024.0),
    ("explosion_knockback_resistance", 12, 0.0, 1.0),
    ("entity_interaction_range", 13, 0.0, 64.0),
    ("fall_damage_multiplier", 14, 0.0, 100.0),
    ("gravity", 18, -1.0, 1.0),
    ("jump_strength", 19, 0.0, 32.0),
    ("knockback_resistance", 20, 0.0, 1.0),
    ("luck", 21, -1024.0, 1024.0),
    ("max_absorption", 22, 0.0, 2048.0),
    ("max_health", 23, 1.0, 1024.0),
    ("mining_efficiency", 24, 0.0, 1024.0),
    ("movement_efficiency", 25, 0.0, 1.0),
    ("movement_speed", 26, 0.0, 1024.0),
    ("oxygen_bonus", 28, 0.0, 1024.0),
    ("safe_fall_distance", 29, -1024.0, 1024.0),
    ("scale", 30, 0.0625, 16.0),
    ("sneaking_speed", 31, 0.0, 1.0),
    ("step_height", 33, 0.0, 10.0),
    ("submerged_mining_speed", 34, 0.0, 20.0),
    ("sweeping_damage_ratio", 35, 0.0, 1.0),
    ("water_movement_efficiency", 37, 0.0, 1.0),
    ("waypoint_transmit_range", 38, 0.0, 60_000_000.0),
    ("waypoint_receive_range", 39, 0.0, 60_000_000.0),
];

fn spec(name: &str) -> Option<&'static (&'static str, i32, f64, f64)> {
    let bare = name.strip_prefix("minecraft:").unwrap_or(name);
    PLAYER_ATTRIBUTES.iter().find(|a| a.0 == bare)
}

/// The vanilla default of a player attribute (`Player.createAttributes`).
pub(in crate::game) fn player_default(name: &str) -> Option<f64> {
    let (name, ..) = spec(name)?;
    Some(match *name {
        "max_health" => 20.0,
        "movement_speed" => 0.1,
        "attack_damage" => 1.0,
        "attack_speed" => 4.0,
        "step_height" => 0.6,
        "jump_strength" => 0.42,
        "gravity" => 0.08,
        "safe_fall_distance" => 3.0,
        "fall_damage_multiplier" | "scale" | "burning_time" | "block_break_speed" => 1.0,
        "block_interaction_range" => 4.5,
        "entity_interaction_range" => 3.0,
        "submerged_mining_speed" => 0.2,
        "sneaking_speed" => 0.3,
        "waypoint_transmit_range" | "waypoint_receive_range" => 60_000_000.0,
        _ => 0.0,
    })
}

/// One attribute modifier: `(id, amount, operation)`.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::game) struct AttrMod {
    pub id: String,
    pub amount: f64,
    pub op: u8,
}

/// A player's attribute overrides; an attribute without an entry has its default value and no modifiers.
#[derive(Debug, Default, Clone)]
pub(in crate::game) struct PlayerAttrs {
    base: BTreeMap<&'static str, f64>,
    mods: BTreeMap<&'static str, Vec<AttrMod>>,
}

fn clamp_to(name: &str, value: f64) -> f64 {
    spec(name).map_or(value, |a| value.clamp(a.2, a.3))
}

impl PlayerAttrs {
    /// The customized attributes as the player file keeps them (`attributes`).
    pub(in crate::game) fn to_records(&self) -> Vec<composter_world::persist::AttributeRecord> {
        PLAYER_ATTRIBUTES
            .iter()
            .filter(|a| self.customized(a.0))
            .map(|a| composter_world::persist::AttributeRecord {
                id: format!("minecraft:{}", a.0),
                base: self.base(a.0).unwrap_or(0.0),
                modifiers: self
                    .modifiers(a.0)
                    .iter()
                    .map(|m| (m.id.clone(), m.amount, m.op))
                    .collect(),
            })
            .collect()
    }

    /// The attributes of a stored player file; unknown ids and invalid values are dropped.
    pub(in crate::game) fn from_records(records: &[composter_world::persist::AttributeRecord]) -> Self {
        let mut attrs = Self::default();
        for r in records {
            if player_default(&r.id).is_none_or(|d| (d - r.base).abs() > 1e-12) {
                attrs.set_base(&r.id, r.base);
            }
            for (id, amount, op) in &r.modifiers {
                attrs.add_modifier(&r.id, AttrMod { id: id.clone(), amount: *amount, op: *op });
            }
        }
        attrs
    }

    pub(in crate::game) fn base(&self, name: &str) -> Option<f64> {
        let (key, ..) = spec(name)?;
        Some(
            self.base
                .get(key)
                .copied()
                .unwrap_or_else(|| player_default(key).unwrap_or(0.0)),
        )
    }

    pub(in crate::game) fn modifiers(&self, name: &str) -> &[AttrMod] {
        spec(name)
            .and_then(|a| self.mods.get(a.0))
            .map_or(&[], Vec::as_slice)
    }

    /// The value with the modifiers plus `extra` (the modifiers mob effects imply).
    pub(in crate::game) fn value_with(&self, name: &str, extra: &[AttrMod]) -> Option<f64> {
        let base = self.base(name)?;
        // Vanilla: base plus add values, then the base-relative scalars apply to that sum.
        let (mut add, mut scalar, mut total) = (0.0, 1.0, 1.0);
        for m in self.modifiers(name).iter().chain(extra) {
            match m.op {
                ADD_MULTIPLIED_BASE => scalar += m.amount,
                ADD_MULTIPLIED_TOTAL => total *= 1.0 + m.amount,
                _ => add += m.amount,
            }
        }
        Some(clamp_to(name, (base + add) * scalar * total))
    }

    pub(in crate::game) fn value(&self, name: &str) -> Option<f64> {
        self.value_with(name, &[])
    }

    /// Whether the attribute differs from its default (a base override or modifiers).
    pub(in crate::game) fn customized(&self, name: &str) -> bool {
        spec(name).is_some_and(|a| self.base.contains_key(a.0) || self.mods.contains_key(a.0))
    }

    pub(in crate::game) fn set_base(&mut self, name: &str, value: f64) -> bool {
        let Some(&(key, ..)) = spec(name) else {
            return false;
        };
        if !value.is_finite() {
            return false;
        }
        self.base.insert(key, clamp_to(key, value));
        true
    }

    /// Adds a modifier; `false` for an unknown attribute, operation or a duplicate id.
    pub(in crate::game) fn add_modifier(&mut self, name: &str, modifier: AttrMod) -> bool {
        let Some(&(key, ..)) = spec(name) else {
            return false;
        };
        if modifier.op > ADD_MULTIPLIED_TOTAL || !modifier.amount.is_finite() {
            return false;
        }
        let list = self.mods.entry(key).or_default();
        if list.iter().any(|m| m.id == modifier.id) {
            return false;
        }
        list.push(modifier);
        true
    }

    pub(in crate::game) fn remove_modifier(&mut self, name: &str, id: &str) -> bool {
        let Some(&(key, ..)) = spec(name) else {
            return false;
        };
        let Some(list) = self.mods.get_mut(key) else {
            return false;
        };
        let before = list.len();
        list.retain(|m| m.id != id);
        let removed = list.len() != before;
        if list.is_empty() {
            self.mods.remove(key);
        }
        removed
    }
}

impl Game {
    /// Effective value of a player attribute as gameplay uses it: the modifiers set through the API plus
    /// those the mob effects imply (health boost, strength, weakness, luck, bad luck).
    pub(in crate::game) fn player_attribute_value(&self, i: usize, name: &str) -> Option<f64> {
        let p = self.players.get(i)?;
        p.attrs.value_with(name, &super::effects::attribute_effect_mods(&p.effects, name))
    }

    /// Value from the API modifiers only (what the client receives; it applies the effects itself).
    pub(in crate::game) fn player_attribute_sync_value(&self, i: usize, name: &str) -> Option<f64> {
        self.players.get(i)?.attrs.value(name)
    }

    pub(in crate::game) fn api_player_attribute(&self, uuid: Uuid, name: &str) -> Option<f64> {
        self.player_attribute_value(self.player_index(uuid)?, name)
    }

    pub(in crate::game) fn api_player_attribute_base(&self, uuid: Uuid, name: &str) -> Option<f64> {
        self.players.get(self.player_index(uuid)?)?.attrs.base(name)
    }

    pub(in crate::game) fn api_player_attribute_modifiers(
        &self,
        uuid: Uuid,
        name: &str,
    ) -> Vec<AttrMod> {
        self.player_index(uuid)
            .and_then(|i| self.players.get(i))
            .map(|p| p.attrs.modifiers(name).to_vec())
            .unwrap_or_default()
    }

    pub(in crate::game) fn api_set_player_attribute_base(
        &mut self,
        uuid: Uuid,
        name: &str,
        value: f64,
    ) -> bool {
        let Some(i) = self.player_index(uuid) else {
            return false;
        };
        let ok = self.players[i].attrs.set_base(name, value);
        if ok {
            self.player_attribute_changed(i, name);
        }
        ok
    }

    pub(in crate::game) fn api_add_player_attribute_modifier(
        &mut self,
        uuid: Uuid,
        name: &str,
        modifier: AttrMod,
    ) -> bool {
        let Some(i) = self.player_index(uuid) else {
            return false;
        };
        let ok = self.players[i].attrs.add_modifier(name, modifier);
        if ok {
            self.player_attribute_changed(i, name);
        }
        ok
    }

    pub(in crate::game) fn api_remove_player_attribute_modifier(
        &mut self,
        uuid: Uuid,
        name: &str,
        id: &str,
    ) -> bool {
        let Some(i) = self.player_index(uuid) else {
            return false;
        };
        let ok = self.players[i].attrs.remove_modifier(name, id);
        if ok {
            self.player_attribute_changed(i, name);
        }
        ok
    }

    /// Applies a changed attribute: caps health and absorption, and tells the client.
    pub(in crate::game) fn player_attribute_changed(&mut self, i: usize, name: &str) {
        let bare = name.strip_prefix("minecraft:").unwrap_or(name);
        match bare {
            "max_health" => {
                let max = self.max_health(i);
                if self.players[i].health > max {
                    self.players[i].health = max;
                }
                self.sync_health(i);
            }
            "max_absorption" => {
                let max = self.max_absorption(i);
                let p = &mut self.players[i];
                p.absorption = p.absorption.min(max);
                self.sync_health(i);
            }
            _ => self.send_player_attribute(i, bare),
        }
    }

    /// Sends one attribute (not max health, which travels with the health extras).
    fn send_player_attribute(&mut self, i: usize, name: &str) {
        let Some(&(key, id, ..)) = spec(name) else {
            return;
        };
        let p = &self.players[i];
        let modifiers = p
            .attrs
            .modifiers(key)
            .iter()
            .map(|m| (m.id.clone(), m.amount, m.op))
            .collect();
        let mut snapshot = AttributeSnapshot {
            attribute: id,
            base: p.attrs.base(key).unwrap_or(0.0),
            modifiers,
        };
        if id == ATTRIBUTE_MOVEMENT_SPEED && p.profile.edition == Edition::Java {
            snapshot = self.movement_speed_snapshot(i, snapshot);
        }
        self.players[i].send(ViewUpdate::AttributeModifiers {
            attributes: vec![snapshot],
        });
    }

    /// Sends every customized attribute again (after joining).
    pub(in crate::game) fn resend_player_attributes(&mut self, i: usize) {
        // Max health and absorption travel with the health extras: send them again if customized.
        let p = &self.players[i];
        if p.attrs.customized("max_health") || p.attrs.customized("max_absorption") {
            self.players[i].extras_synced = (-1.0, -1.0);
            self.sync_health_extras(i);
        }
        let names: Vec<&str> = PLAYER_ATTRIBUTES
            .iter()
            .map(|a| a.0)
            .filter(|n| *n != "max_health" && *n != "max_absorption")
            .filter(|n| self.players[i].attrs.customized(n))
            .collect();
        for name in names {
            self.send_player_attribute(i, name);
        }
    }
}

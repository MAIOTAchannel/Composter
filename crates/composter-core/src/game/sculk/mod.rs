//! Game events, the vibration system and the sculk blocks (`GameEvent`, `VibrationSystem`,
//! `SculkSensorBlock`, `SculkShriekerBlock`, `SculkCatalystBlock`, `SculkSpreader`).
//!
//! | file | what |
//! |---|---|
//! | `events` | the game events, their vibration frequencies, notification radii and tags |
//! | `vibration` | dispatch of an event to the listeners in range, the selector, occlusion, travel time |
//! | `sensors` | sculk sensor, calibrated sculk sensor and sculk shrieker (phases, redstone, resonance) |
//! | `spread` | the catalyst, `SculkSpreader` charge cursors, sculk blocks and veins |
//!
//! The listeners are the sculk sensors (radius 8), calibrated sculk sensors (16), sculk
//! shriekers (8), sculk catalysts (8, they only hear `entity_die`) and the wardens (16, see
//! `mobs/warden.rs`). Which blocks listen is kept per chunk in `ChunkCache::sculk_blocks`; their
//! pending vibration is created on the first event that reaches them and lives in
//! [`SculkState`] until the block goes away or its chunk unloads.
//!
//! Known gaps: the pending vibration and the catalyst's charge cursors are not saved (a sensor
//! that is mid-vibration forgets it on unload; the block state and its scheduled tick persist),
//! the travelling vibration particle and the sculk charge particles are not sent, and world
//! generation does not place the spreader-grown sculk of ancient cities.

use std::collections::BTreeMap;

use composter_world::BlockPos;

pub(super) mod events;
pub(super) mod sensors;
pub(super) mod spread;
pub(super) mod vibration;

pub(super) use events::{GameEvent, Source};
pub(super) use vibration::VibrationData;

/// The kind of a vibration listener, which decides its radius, the events it hears and what it
/// does with a vibration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum UserKind {
    Sensor,
    Calibrated,
    Shrieker,
    Warden,
}

impl UserKind {
    /// `VibrationSystem.User.getListenerRadius`.
    pub(in crate::game) fn radius(self) -> i32 {
        match self {
            UserKind::Sensor | UserKind::Shrieker => 8,
            UserKind::Calibrated | UserKind::Warden => 16,
        }
    }

    /// `canTriggerAvoidVibration`: the avoid vibration advancement counts for these.
    pub(in crate::game) fn can_trigger_avoid(self) -> bool {
        self != UserKind::Shrieker
    }

    /// `requiresAdjacentChunksToBeTicking`.
    pub(in crate::game) fn needs_adjacent_chunks(self) -> bool {
        self != UserKind::Warden
    }
}

/// Which listener a vibration belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum Listener {
    Block(BlockPos, UserKind),
    /// A warden, by entity id.
    Mob(i32),
}

impl Listener {
    pub(in crate::game) fn kind(self) -> UserKind {
        match self {
            Listener::Block(_, kind) => kind,
            Listener::Mob(_) => UserKind::Warden,
        }
    }
}

/// The vibration state of one sensor or shrieker block.
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct Node {
    pub data: VibrationData,
    /// `SculkSensorBlockEntity.lastVibrationFrequency` (the comparator output while active).
    pub last_frequency: u8,
    /// The shrieker's last warning level (`SculkShriekerBlockEntity.warningLevel`).
    pub warning_level: i32,
}

/// Everything sculk keeps for one dimension.
#[derive(Default)]
pub(in crate::game) struct SculkState {
    pub nodes: BTreeMap<BlockPos, Node>,
    pub spreaders: BTreeMap<BlockPos, spread::Spreader>,
    /// Entity ids whose experience a catalyst already consumed.
    pub consumed: std::collections::HashSet<i32>,
    /// `Entity.moveDist` and `nextStep` of the walkers that emit step vibrations.
    pub steps: std::collections::HashMap<uuid::Uuid, (f32, f32)>,
}

impl SculkState {
    /// Forgets what the chunk at `chunk` held.
    pub(in crate::game) fn unload(&mut self, chunk: composter_world::ChunkPos) {
        self.nodes.retain(|pos, _| pos.chunk() != chunk);
        self.spreaders.retain(|pos, _| pos.chunk() != chunk);
    }
}

/// Whether the block is one that listens to game events (sensors, shriekers, catalysts).
pub(in crate::game) fn is_listener_block(state: composter_world::BlockState) -> bool {
    matches!(
        composter_data::blocks::name(state),
        Some(
            "minecraft:sculk_sensor"
                | "minecraft:calibrated_sculk_sensor"
                | "minecraft:sculk_shrieker"
                | "minecraft:sculk_catalyst"
        )
    )
}

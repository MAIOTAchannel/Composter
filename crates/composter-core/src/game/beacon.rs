//! Beacons (`BeaconBlock`, `BeaconBlockEntity`, `BeaconMenu`).
//!
//! * Every 80 game ticks a beacon whose beam is free (no block above it with light dampening 15,
//!   except bedrock) counts its pyramid: layer `n` (1 to 4) is the `(2n+1)` square `n` blocks
//!   below, made of `#minecraft:beacon_base_blocks`; `Levels` is the number of complete layers.
//!   While `Levels` is above 0 the beam is shown (the client scans the beam itself from the
//!   `Levels` in the block entity data) and the beacon plays `block.beacon.activate`,
//!   `block.beacon.ambient` and, when it falls back to 0, `block.beacon.deactivate`.
//! * The same pulse gives the primary effect to every player within `levels * 10 + 10` blocks
//!   (and any height above), for `(9 + levels * 2) * 20` ticks, ambient. At level 4 the same
//!   primary and secondary effect make the primary amplifier 1; a different secondary is applied
//!   at amplifier 0.
//! * The menu has one payment slot (`#minecraft:beacon_payment_items`, one item) and the data
//!   slots levels, primary and secondary effect (registry id plus one, 0 for none). The choice
//!   (`SetBeacon`) is checked against the levels, uses up the payment and is stored.
//! * Closing the window drops the payment.
//!
//! The beam scan is done in one go at the pulse instead of ten blocks per tick, so a beacon
//! that was just built or opened up starts at the next pulse.

use composter_data::alchemy;
use composter_data::{blocks, tags};
use composter_world::{Beacon, BlockEntity, BlockPos};

use super::Game;
use super::effects::Target;
use super::phys::Bx;
use super::stations::StationKind;
use crate::session::ViewUpdate;
use composter_world::EffectInstance;

/// `BeaconBlockEntity.BEACON_EFFECTS`.
const TIERS: [&[&str]; 4] = [
    &["speed", "haste"],
    &["resistance", "jump_boost"],
    &["strength"],
    &["regeneration"],
];

/// The tier (1 to 4) an effect belongs to, `usize::MAX` for any other effect, 0 for none.
fn required_levels(effect: Option<u8>) -> usize {
    let Some(effect) = effect else {
        return 0;
    };
    let Some(def) = alchemy::effect(effect) else {
        return usize::MAX;
    };
    TIERS
        .iter()
        .position(|tier| tier.contains(&def.name))
        .map_or(usize::MAX, |i| i + 1)
}

/// `BeaconBlockEntity.validateEffects`.
pub(crate) fn validate_effects(primary: Option<u8>, secondary: Option<u8>, levels: i32) -> bool {
    if secondary.is_some() && levels < 4 {
        return false;
    }
    let levels = usize::try_from(levels).unwrap_or(0);
    let (p, s) = (required_levels(primary), required_levels(secondary));
    if p > levels || s > levels {
        return false;
    }
    p < 4 && (s == 0 || s >= 4 || primary == secondary)
}

fn effect_id(name: &Option<String>) -> Option<u8> {
    alchemy::effect_by_name(name.as_deref()?).map(|e| e.id)
}

fn effect_name(id: Option<u8>) -> Option<String> {
    Some(format!("minecraft:{}", alchemy::effect(id?)?.name))
}

/// `BeaconMenu.encodeEffect`.
fn encode_effect(id: Option<u8>) -> i32 {
    id.map_or(0, |id| i32::from(id) + 1)
}

impl Game {
    fn beacon_at(&self, pos: BlockPos) -> Option<&Beacon> {
        match self.chunks.entity(pos)? {
            BlockEntity::Beacon(beacon) => Some(beacon),
            _ => None,
        }
    }

    /// Whether nothing above the beacon stops its beam.
    fn beacon_beam_clear(&self, pos: BlockPos) -> bool {
        let chunk = pos.chunk();
        let Some(loaded) = self.chunks.get(chunk) else {
            return false;
        };
        let surface = i32::from(loaded.height(
            composter_world::HeightmapKind::WorldSurface,
            (pos.x & 15) as usize,
            (pos.z & 15) as usize,
        )) + loaded.min_y()
            - 1;
        (pos.y + 1..=surface).all(|y| {
            self.block_at(BlockPos::new(pos.x, y, pos.z))
                .is_none_or(|s| {
                    blocks::light_opacity(s) < 15 || blocks::name(s) == Some("minecraft:bedrock")
                })
        })
    }

    /// `BeaconBlockEntity.updateBase`.
    fn beacon_base_levels(&self, pos: BlockPos) -> i32 {
        let mut levels = 0;
        for step in 1..=4 {
            let y = pos.y - step;
            if y < self.chunks.y_range.0 {
                break;
            }
            let complete = (pos.x - step..=pos.x + step).all(|x| {
                (pos.z - step..=pos.z + step).all(|z| {
                    self.block_at(BlockPos::new(x, y, z))
                        .is_some_and(|s| tags::block_has_tag(s, "beacon_base_blocks"))
                })
            });
            if !complete {
                break;
            }
            levels = step;
        }
        levels
    }

    /// `BeaconBlockEntity.applyEffects`.
    fn beacon_apply_effects(&mut self, pos: BlockPos, beacon: &Beacon) {
        let Some(primary) = effect_id(&beacon.primary) else {
            return;
        };
        let secondary = effect_id(&beacon.secondary);
        let levels = beacon.levels;
        let range = f64::from(levels * 10 + 10);
        let amplifier = u8::from(levels >= 4 && secondary == Some(primary));
        let duration = (9 + levels * 2) * 20;
        let area = Bx {
            min: [
                f64::from(pos.x) - range,
                f64::from(pos.y) - range,
                f64::from(pos.z) - range,
            ],
            max: [
                f64::from(pos.x) + 1.0 + range,
                f64::from(pos.y) + 1.0 + range + f64::from(composter_world::WORLD_HEIGHT),
                f64::from(pos.z) + 1.0 + range,
            ],
        };
        let targets: Vec<usize> = (0..self.players.len())
            .filter(|n| {
                let p = &self.players[*n];
                p.loaded
                    && !p.dead
                    && !p.closing
                    && p.dim == self.dim
                    && super::items::player_box(p).intersects(&area)
            })
            .collect();
        let pulse = |effect: u8, amplifier: u8| {
            let mut instance = EffectInstance::new(effect, duration, amplifier);
            instance.ambient = true;
            instance
        };
        for &n in &targets {
            self.add_effect(Target::Player(n), pulse(primary, amplifier));
        }
        if levels >= 4
            && let Some(secondary) = secondary.filter(|s| *s != primary)
        {
            for &n in &targets {
                self.add_effect(Target::Player(n), pulse(secondary, 0));
            }
        }
    }

    /// `BeaconBlockEntity.tick` for every loaded beacon, at the 80-tick pulse.
    pub(super) fn tick_beacons(&mut self) {
        if !self.chunks.tick.is_multiple_of(80) {
            return;
        }
        let active: Vec<BlockPos> = self.chunks.tickers.iter().copied().collect();
        for pos in active {
            if self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            let Some(beacon) = self.beacon_at(pos).cloned() else {
                continue;
            };
            if !self
                .block_at(pos)
                .is_some_and(|s| blocks::name(s) == Some("minecraft:beacon"))
            {
                self.chunks.tickers.remove(&pos);
                continue;
            }
            let beam = self.beacon_beam_clear(pos);
            let mut next = beacon.clone();
            if beam {
                next.levels = self.beacon_base_levels(pos);
            }
            if next.levels > 0 && beam {
                self.beacon_apply_effects(pos, &next);
                self.block_sound(pos, "block.beacon.ambient", 1.0, 1.0, None);
            }
            if beacon.levels == 0 && next.levels > 0 {
                self.block_sound(pos, "block.beacon.activate", 1.0, 1.0, None);
            } else if beacon.levels > 0 && next.levels == 0 {
                self.block_sound(pos, "block.beacon.deactivate", 1.0, 1.0, None);
            }
            if next.levels > beacon.levels {
                // `BeaconBlockEntity.tick`: players within 10 blocks around, 5 up and down.
                let near: Vec<usize> = (0..self.players.len())
                    .filter(|&n| {
                        let p = &self.players[n];
                        p.dim == self.dim
                            && (p.position.x - (f64::from(pos.x) + 0.5)).abs() <= 10.0
                            && (p.position.z - (f64::from(pos.z) + 0.5)).abs() <= 10.0
                            && p.position.y >= f64::from(pos.y) - 4.0
                            && p.position.y <= f64::from(pos.y) + 5.0
                    })
                    .collect();
                for n in near {
                    self.fire_trigger(
                        n,
                        "construct_beacon",
                        &super::triggers::Ctx {
                            level: Some(next.levels),
                            ..Default::default()
                        },
                    );
                }
            }
            if next != beacon {
                if let Some(BlockEntity::Beacon(stored)) = self.chunks.entity_mut(pos) {
                    *stored = next;
                }
                self.send_block_entity(pos);
                self.beacon_menu_changed(pos);
            }
        }
    }

    /// The values of the three data slots of the beacon menu.
    fn beacon_menu_values(&self, pos: BlockPos) -> [i32; 3] {
        let beacon = self.beacon_at(pos).cloned().unwrap_or_default();
        [
            beacon.levels,
            encode_effect(effect_id(&beacon.primary)),
            encode_effect(effect_id(&beacon.secondary)),
        ]
    }

    /// Sends the data slots to player `i`, who has the beacon menu at `pos` open.
    pub(super) fn send_beacon_data(&mut self, i: usize, pos: BlockPos) {
        let values = self.beacon_menu_values(pos);
        for (index, value) in values.into_iter().enumerate() {
            self.players[i].send(ViewUpdate::MenuData {
                index: index as u8,
                value,
            });
        }
    }

    /// Everybody with the menu of the beacon at `pos` open sees the new data.
    fn beacon_menu_changed(&mut self, pos: BlockPos) {
        for i in 0..self.players.len() {
            let open_here = self.open_station_id(i).is_some_and(|(id, kind)| {
                kind == StationKind::Beacon
                    && self
                        .containers
                        .stations
                        .get(&id)
                        .is_some_and(|s| s.pos == pos)
            });
            if open_here {
                self.send_beacon_data(i, pos);
            }
        }
    }

    /// `BeaconMenu.updateEffects` for the beacon window player `i` has open.
    pub(super) fn set_beacon(&mut self, i: usize, primary: Option<i32>, secondary: Option<i32>) {
        let Some((id, StationKind::Beacon)) = self.open_station_id(i) else {
            return;
        };
        let Some(pos) = self.containers.stations.get(&id).map(|s| s.pos) else {
            return;
        };
        let (Ok(primary), Ok(secondary)) = (
            primary.map(u8::try_from).transpose(),
            secondary.map(u8::try_from).transpose(),
        ) else {
            return;
        };
        let has_payment = self
            .container_slots(id)
            .is_some_and(|slots| matches!(slots.first(), Some(Some(_))));
        let levels = self.beacon_at(pos).map_or(0, |b| b.levels);
        if !has_payment || !validate_effects(primary, secondary, levels) {
            tracing::warn!(
                player = %self.players[i].profile.name,
                "tried to set invalid beacon effects"
            );
            return;
        }
        let beam = self.beacon_beam_clear(pos);
        if let Some(BlockEntity::Beacon(beacon)) = self.chunks.entity_mut(pos) {
            beacon.primary = effect_name(primary);
            beacon.secondary = effect_name(secondary);
        }
        if beam {
            self.block_sound(pos, "block.beacon.power_select", 1.0, 1.0, None);
        }
        self.set_container_item(id, 0, None);
        self.send_block_entity(pos);
        self.beacon_menu_changed(pos);
    }

    #[cfg(test)]
    pub(super) fn beacon_state(&self, pos: BlockPos) -> Option<Beacon> {
        self.beacon_at(pos).cloned()
    }
}

impl Game {
    /// `BeaconBlock.useWithoutItem`: a click opens the beacon window. True when consumed.
    pub(super) fn use_beacon(
        &mut self,
        i: usize,
        hand: crate::session::Hand,
        pos: BlockPos,
    ) -> bool {
        if hand != crate::session::Hand::Main || !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        if !self.container_open_event(i, crate::session::ContainerKind::Beacon, pos) {
            return true;
        }
        self.open_station(i, StationKind::Beacon, pos);
        true
    }
}

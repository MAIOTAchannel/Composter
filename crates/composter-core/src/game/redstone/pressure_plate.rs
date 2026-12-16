use std::collections::BTreeMap;

use composter_blocks::redstone::{PressurePlate, pressure_plate};
use composter_world::{BlockPos, BlockState};

use crate::session::GameMode;

use super::super::items::player_box;
use super::super::phys::{Bx, origin};
use super::Game;

// BasePressurePlateBlock.TOUCH_AABB: a 14 by 14 column four pixels tall.
const TOUCH: Bx = Bx {
    min: [1.0 / 16.0, 0.0, 1.0 / 16.0],
    max: [15.0 / 16.0, 4.0 / 16.0, 15.0 / 16.0],
};

impl Game {
    pub(super) fn pressure_plate_contacts(&mut self) -> BTreeMap<BlockPos, usize> {
        let mut contacts = BTreeMap::new();
        // Every body that can press: players, mobs and dropped items (`entity` is the id of the last two).
        let mut bodies: Vec<(Bx, bool, Option<i32>)> = self
            .players
            .iter()
            .filter(|p| !p.closing && !p.dead && p.game_mode != GameMode::Spectator)
            .map(|p| (player_box(p), false, None))
            .collect();
        bodies.extend(self.mobs.iter().filter(|(_, m)| m.alive()).map(|(&id, m)| (m.bbox(), false, Some(id))));
        bodies.extend(self.items.values().map(|item| (item.bbox(), true, Some(item.id))));
        for (body, is_item, entity) in bodies {
            let lo = body.min.map(|n| n.floor() as i32);
            let hi = body.max.map(|n| n.floor() as i32);
            for x in lo[0]..=hi[0] {
                for y in lo[1]..=hi[1] {
                    for z in lo[2]..=hi[2] {
                        let pos = BlockPos::new(x, y, z);
                        if let Some(plate) = self.block_at(pos).and_then(pressure_plate)
                            && (!is_item || plate.counts_items())
                            && body.intersects(&TOUCH.translate(origin(pos)))
                        {
                            // `EntityInteractEvent`: a cancelled entity does not press the plate.
                            if let Some(id) = entity
                                && !self.entity_interact_allowed(id, pos)
                            {
                                continue;
                            }
                            *contacts.entry(pos).or_default() += 1;
                        }
                    }
                }
            }
        }
        contacts
    }
    // First contact activates immediately. Once powered, only the scheduled tick
    // samples the contact count again, including for weighted plates gaining entities.
    pub(in crate::game) fn tick_pressure_plates(&mut self) {
        for (pos, count) in self.pressure_plate_contacts() {
            if let Some(state) = self.block_at(pos)
                && let Some(plate) = pressure_plate(state)
                && plate.signal(state) == 0
            {
                self.update_pressure_plate(pos, state, plate, count);
            }
        }
    }

    pub(super) fn update_pressure_plate(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        plate: PressurePlate,
        count: usize,
    ) {
        let mut next = plate.with_contacts(state, count);
        // `BasePressurePlateBlock.checkPressed`: only the on/off decision of the plugin is honoured.
        if next != state
            && (plate.signal(state) > 0) != (plate.signal(next) > 0)
            && (self.redstone_change(pos, plate.signal(state).into(), plate.signal(next).into()) > 0)
                != (plate.signal(next) > 0)
        {
            next = state;
        }
        let powered = plate.signal(next) > 0;
        if next != state {
            self.put_block(pos, next);
            self.notify_circuits(pos);
            self.settle_circuits();
            if powered != (plate.signal(state) > 0) {
                self.block_sound(pos, plate.sound(state, powered), 1.0, 1.0, None);
            }
        }
        if powered {
            self.schedule_circuit_tick(pos, plate.delay());
        }
    }
}

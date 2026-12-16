//! Striders (`Strider`, `ItemBasedSteering`): shivering and the warped fungus on a stick.
//!
//! * A strider that is neither in lava nor on it shivers and is slow (`DATA_SUFFOCATING`;
//!   `Strider.floatStrider` and `isSuffocating`). Java gets the flag; Bedrock has no flag
//!   for it in this server.
//! * A saddled strider ridden by the player who holds a warped fungus on a stick can be boosted
//!   (`ItemBasedSteering.boost`): `140 + nextInt(841)` ticks with a speed factor of
//!   `1 + 1.15 * sin(time / total * pi)`, once at a time. The item loses one durability point
//!   and becomes a fishing rod when it breaks. `DATA_BOOST_TIME` carries the total to the clients,
//!   which apply the speed to the ride themselves; the server does not drive a ridden strider.
//!   Its saddle comes from `pets.rs`.

use composter_data::items;

use super::super::Game;
use super::species::floor_pos;
use super::wildlife::is_lava;
use super::Mob;
use crate::session::{ExtraValue, Hand, MobPose, Slot};

pub(in crate::game) const NAME: &str = "minecraft:strider";
const STICK: &str = "minecraft:warped_fungus_on_a_stick";

/// Working state of a strider (not saved).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct StriderState {
    pub suffocating: bool,
    pub boost_total: u32,
    pub boost_time: u32,
}

impl StriderState {
    pub(in crate::game) fn boosting(&self) -> bool {
        self.boost_time < self.boost_total
    }

}

impl Mob {
    pub(in crate::game) fn strider_data(&self, pose: MobPose) -> MobPose {
        let s = &self.beh.fauna.strider;
        let total = if s.boosting() { s.boost_total as i32 } else { 0 };
        pose.with_extra("Strider", "DATA_BOOST_TIME", ExtraValue::Int(total))
            .with_extra("Strider", "DATA_SUFFOCATING", ExtraValue::Bool(s.suffocating))
            // Bedrock shows the cold as the `SHAKING` flag.
            .with_flag(40, s.suffocating)
    }
}

impl Game {
    /// Shivering and the boost clock. Runs for ridden striders as well.
    pub(in crate::game) fn update_strider(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        let lava = |g: &Game, dy: f64| g.state_at(floor_pos(position, dy)).is_some_and(is_lava);
        // `Strider.tick`: warm in or on lava, or when riding a strider that is warm
        // (`onWarmStrider`).
        let on_warm_strider = self
            .rides
            .vehicle(id)
            .and_then(|v| self.mobs.get(&v))
            .is_some_and(|v| v.name == NAME && !v.beh.fauna.strider.suffocating);
        let wet = lava(self, 0.1) || lava(self, -0.1) || on_warm_strider;
        // `StriderTemperatureChangeEvent`: only a change is announced; a veto keeps the old state.
        let shivering = !wet;
        let changed = self.mobs[&id].beh.fauna.strider.suffocating != shivering;
        let shivering = if changed && !self.strider_temperature_allowed(id, shivering) { !shivering } else { shivering };
        let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.strider;
        s.suffocating = shivering;
        if s.boosting() {
            s.boost_time += 1;
        }
    }

    /// A warped fungus on a stick used by the rider of a saddled strider. True when it boosted.
    pub(in crate::game) fn try_boost_strider(&mut self, i: usize, hand: Hand) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].clone() else {
            return false;
        };
        if items::name(stack.item) != Some(STICK) {
            return false;
        }
        let rider = self.players[i].entity_id;
        let Some(vehicle) = self.rides.vehicle(rider) else {
            return false;
        };
        if self.rides.controller(vehicle) != Some(rider)
            || !self.mobs.get(&vehicle).is_some_and(|m| m.name == NAME && m.saddled())
            || self.mobs[&vehicle].beh.fauna.strider.boosting()
        {
            return false;
        }
        let total = 140 + self.mob_rng(vehicle, |r| r.below(841));
        let s = &mut self.mobs.get_mut(&vehicle).unwrap().beh.fauna.strider;
        s.boost_total = total;
        s.boost_time = 0;
        if self.players[i].game_mode != crate::session::GameMode::Creative {
            let max = items::max_damage(stack.item);
            let mut stack = stack;
            self.trigger_item_durability(i, &stack, stack.damage + 1);
            stack.damage += 1;
            let result = if max > 0 && stack.damage >= max {
                items::id("minecraft:fishing_rod").map(|rod| crate::session::ItemStack::new(rod, 1))
            } else {
                Some(stack)
            };
            self.players[i].put_slot(Slot::Inventory(slot as u8), result);
        }
        let at = self.mobs[&vehicle].position;
        self.world_sound("entity.strider.saddle", at, 0.5, 1.0);
        true
    }
}

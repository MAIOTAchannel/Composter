//! Item use cooldowns (`ItemCooldowns`, `UseCooldown`, `InstrumentItem`).
//!
//! An item on cooldown cannot be used (`ServerPlayerGameMode.useItem` passes, `useItemOn`
//! skips the item's own `useOn`); the client is told with `cooldown` (Java) or
//! `PlayerStartItemCooldown` (Bedrock) so it greys the item out. The group is the item's
//! registry id, which is also what the vanilla default group resolves to.

use composter_data::items;

use super::Game;
use crate::session::ViewUpdate;

/// Ticks of the `use_cooldown` component of an item (`Item.Properties.useCooldown(seconds)`).
pub(super) fn use_cooldown_ticks(item: u32) -> Option<u32> {
    match items::name(item)? {
        "minecraft:ender_pearl" | "minecraft:chorus_fruit" => Some(20),
        "minecraft:wind_charge" => Some(10),
        _ => None,
    }
}

/// `Instrument.useDuration` of the default `ponder_goat_horn`, in ticks (`floor(7.0 * 20)`).
pub(super) const GOAT_HORN_COOLDOWN: u32 = 140;

impl Game {
    /// `ItemCooldowns.isOnCooldown`.
    pub(super) fn on_cooldown(&self, i: usize, item: u32) -> bool {
        self.players[i]
            .cooldowns
            .get(&item)
            .is_some_and(|&until| self.ticks < until)
    }

    /// `ItemCooldowns.addCooldown`: starts (or restarts) the cooldown and tells the client.
    pub(super) fn start_cooldown(&mut self, i: usize, item: u32, ticks: u32) {
        let until = self.ticks + u64::from(ticks);
        let Some(name) = items::name(item) else {
            return;
        };
        let now = self.ticks;
        let p = &mut self.players[i];
        p.cooldowns.retain(|_, until| *until > now);
        p.cooldowns.insert(item, until);
        p.send(ViewUpdate::ItemCooldown {
            item: name.to_owned(),
            ticks,
        });
    }

    /// Starts the `use_cooldown` component of `item`, if it has one.
    pub(super) fn start_use_cooldown(&mut self, i: usize, item: u32) {
        if let Some(ticks) = use_cooldown_ticks(item) {
            self.start_cooldown(i, item, ticks);
        }
    }
}

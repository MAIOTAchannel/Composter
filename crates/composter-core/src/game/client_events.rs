//! What a client reports about itself and what the server sends it, announced to the extension
//! (`PlayerChangedMainHandEvent`, `PlayerInputEvent`, `PlayerRecipeBookClickEvent`,
//! `PlayerRecipeBookSettingsChangeEvent`, `PlayerVelocityEvent`, `PlayerExpCooldownChangeEvent`).

use super::Game;
use crate::session::ViewUpdate;

/// NBT as the JSON a plugin reads (numbers stay numbers, arrays and lists become arrays).
fn nbt_json(tag: &composter_nbt::Tag) -> serde_json::Value {
    use composter_nbt::Tag;
    use serde_json::{Value, json};
    match tag {
        Tag::Byte(v) => json!(v),
        Tag::Short(v) => json!(v),
        Tag::Int(v) => json!(v),
        Tag::Long(v) => json!(v),
        Tag::Float(v) => json!(v),
        Tag::Double(v) => json!(v),
        Tag::String(v) => json!(v),
        Tag::ByteArray(v) => json!(v),
        Tag::IntArray(v) => json!(v),
        Tag::LongArray(v) => json!(v),
        Tag::List(items) => Value::Array(items.iter().map(nbt_json).collect()),
        Tag::Compound(c) => {
            Value::Object(c.0.iter().map(|(k, v)| (k.clone(), nbt_json(v))).collect())
        }
    }
}

impl Game {
    /// Client information carried a main hand (`left`: the left hand). A different one is a change
    /// (`PlayerChangedMainHandEvent`; the player already has the new hand during the event).
    pub(super) fn main_hand_update(&mut self, i: usize, left: bool) {
        if self.players[i].left_handed == left {
            return;
        }
        self.players[i].left_handed = left;
        if self.listening() {
            let uuid = self.players[i].profile.uuid.to_string();
            self.occur(
                "main_hand_change",
                vec![uuid],
                &mut vec![if left { 1.0 } else { 0.0 }],
            );
        }
    }

    /// The main hand of the configuration state: remembered (and told to the extension as the join state), no change.
    pub(super) fn initial_main_hand(&mut self, i: usize, left: bool) {
        self.players[i].left_handed = left;
        if self.listening() {
            let uuid = self.players[i].profile.uuid.to_string();
            self.occur(
                "main_hand_change",
                vec![uuid],
                &mut vec![if left { 1.0 } else { 0.0 }, 1.0],
            );
        }
    }

    /// A Java `player_input` packet: the key bits (`Input` bit set of the protocol).
    pub(super) fn client_input(&mut self, i: usize, flags: u8) {
        if self.listening() {
            let uuid = self.players[i].profile.uuid.to_string();
            self.occur("player_input", vec![uuid], &mut vec![f64::from(flags)]);
        }
    }

    /// A Java `custom_click_action` packet (`PlayerCustomClickEvent`; the payload is NBT rendered as JSON,
    /// absent when the packet carries none).
    pub(super) fn custom_click(&mut self, i: usize, id: String, payload: Option<&composter_nbt::Tag>) {
        if self.listening() {
            let uuid = self.players[i].profile.uuid.to_string();
            let mut strs = vec![uuid, id];
            strs.extend(payload.map(|tag| nbt_json(tag).to_string()));
            self.occur("custom_click", strs, &mut vec![]);
        }
    }

    /// The recipe book asked for a recipe to be placed (`PlayerRecipeBookClickEvent`).
    pub(super) fn recipe_book_click(&mut self, i: usize, recipe: String, shift: bool) {
        if self.listening() {
            let uuid = self.players[i].profile.uuid.to_string();
            self.occur(
                "recipe_book_click",
                vec![uuid, recipe],
                &mut vec![if shift { 1.0 } else { 0.0 }],
            );
        }
    }

    /// The client changed the open/filter state of a recipe book (`book`: the protocol order crafting,
    /// furnace, blast furnace, smoker).
    pub(super) fn recipe_book_settings(&mut self, i: usize, book: u8, open: bool, filtering: bool) {
        // ServerRecipeBook.setBookSetting: the choice is saved with the player.
        if let Some(setting) = self.players[i]
            .recipe_book
            .settings
            .get_mut(usize::from(book))
        {
            *setting = (open, filtering);
        }
        if self.listening() {
            let uuid = self.players[i].profile.uuid.to_string();
            self.occur(
                "recipe_book_settings",
                vec![uuid],
                &mut vec![
                    f64::from(book),
                    f64::from(u8::from(open)),
                    f64::from(u8::from(filtering)),
                ],
            );
        }
    }

    /// Starts holding the velocity updates of the players while the extension listens for them.
    pub(super) fn hold_velocities(&mut self) {
        let hold = self.wants(crate::extension::interest::VELOCITY);
        for player in &mut self.players {
            player.hold_velocity = hold;
            player.velocity_sent_this_tick = false;
        }
    }

    /// `PlayerVelocityEvent` for every velocity update held back this tick: the extension may change the
    /// velocity or cancel it (nothing is sent then).
    pub(super) fn flush_velocities(&mut self) {
        for i in 0..self.players.len() {
            let held = std::mem::take(&mut self.players[i].held_velocity);
            let mut outgoing = Vec::with_capacity(held.len());
            for velocity in held {
                let mut nums = vec![velocity.x, velocity.y, velocity.z];
                let uuid = self.players[i].profile.uuid.to_string();
                if self.occur("player_velocity", vec![uuid], &mut nums) {
                    continue;
                }
                outgoing.push(match nums.as_slice() {
                    [x, y, z, ..] if nums.iter().all(|v| v.is_finite()) => {
                        crate::session::Velocity {
                            x: *x,
                            y: *y,
                            z: *z,
                        }
                    }
                    _ => velocity,
                });
            }
            // What the extension decided goes out at once, not back into the hold.
            let hold = std::mem::replace(&mut self.players[i].hold_velocity, false);
            for velocity in outgoing {
                self.players[i].send(ViewUpdate::Velocity(velocity));
            }
            self.players[i].hold_velocity = hold;
        }
    }

    /// `takeXpDelay` after an orb was collected (`PlayerExpCooldownChangeEvent`, PICKUP_ORB): the
    /// extension may choose another cooldown.
    pub(super) fn exp_cooldown_after_pickup(&mut self, i: usize, ticks: u8) -> u8 {
        if !self.listening() {
            return ticks;
        }
        let uuid = self.players[i].profile.uuid.to_string();
        let mut nums = vec![f64::from(ticks)];
        self.occur("exp_cooldown", vec![uuid], &mut nums);
        nums.first().map_or(ticks, |v| v.clamp(0.0, 255.0) as u8)
    }
}

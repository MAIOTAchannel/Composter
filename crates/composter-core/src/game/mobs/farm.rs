//! Milk and eggs of the farm animals (`Cow.mobInteract`, `Goat.mobInteract`, `Chicken.aiStep`).
//!
//! * **Milking**: an empty bucket on an adult cow, mooshroom or goat turns into a milk bucket
//!   (`entity.cow.milk`, `entity.goat.milk`, `entity.goat.screaming.milk`); a creative player keeps
//!   the empty bucket.
//! * **Eggs**: an adult chicken lays an egg (`entity.chicken.egg`) every `random(6000) + 6000`
//!   ticks (`EggLayTime`).

use composter_data::items;

use super::super::Game;
use crate::session::{Hand, ItemStack, Position, Velocity};

const CHICKEN: &str = "minecraft:chicken";

/// Whether an empty bucket milks this species.
fn milkable(name: &str) -> bool {
    matches!(name, "minecraft:cow" | "minecraft:mooshroom" | "minecraft:goat")
}

impl super::Mob {
    /// `Chicken.eggTime` (saved as `EggLayTime`), 0 when it was never set.
    pub(in crate::game) fn egg_lay_time(&self) -> i32 {
        self.common.extra.get_i32("EggLayTime").unwrap_or(0)
    }

    fn set_egg_lay_time(&mut self, ticks: i32) {
        self.common.extra.insert("EggLayTime", composter_nbt::Tag::Int(ticks));
    }
}

impl Game {
    /// An empty bucket on a milkable adult. True when it was milked.
    pub(in crate::game) fn milk_mob(&mut self, i: usize, target: i32, hand: Hand) -> bool {
        let Some(m) = self.mobs.get(&target).filter(|m| m.alive() && milkable(m.name) && m.baby_ticks == 0) else {
            return false;
        };
        let sound = match m.name {
            "minecraft:goat" if m.screaming_goat() => {
                "entity.goat.screaming.milk"
            }
            "minecraft:goat" => "entity.goat.milk",
            _ => "entity.cow.milk",
        };
        let position = m.position;
        let Some(milk) = items::id("minecraft:milk_bucket") else {
            return false;
        };
        self.world_sound(sound, position, 1.0, 1.0);
        self.give_bucket_result(i, hand, ItemStack::new(milk, 1), true);
        true
    }

    /// `Chicken.aiStep`: the egg timer of an adult.
    pub(in crate::game) fn tick_chicken_eggs(&mut self, id: i32) {
        let Some(m) = self.mobs.get_mut(&id) else {
            return;
        };
        if m.name != CHICKEN || m.baby_ticks > 0 || !m.alive() {
            return;
        }
        let mut time = m.egg_lay_time();
        if time <= 0 {
            // First tick of a chicken without the tag: `random.nextInt(6000) + 6000`.
            let start = 6000 + self.rng.below(6000) as i32;
            self.mobs.get_mut(&id).unwrap().set_egg_lay_time(start);
            return;
        }
        time -= 1;
        if time > 0 {
            self.mobs.get_mut(&id).unwrap().set_egg_lay_time(time);
            return;
        }
        let at = self.mobs[&id].position;
        let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0;
        self.world_sound("entity.chicken.egg", at, 1.0, pitch);
        if let Some(egg) = items::id("minecraft:egg") {
            self.drop_item_from(id, Position { y: at.y + 0.3, ..at }, ItemStack::new(egg, 1), Velocity::default(), 10);
        }
        let next = 6000 + self.rng.below(6000) as i32;
        self.mobs.get_mut(&id).unwrap().set_egg_lay_time(next);
    }
}

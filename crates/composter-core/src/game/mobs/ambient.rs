//! Ambient sounds of the newer mobs (`Mob.baseTick`, `playAmbientSound`).
//!
//! Every tick a living mob rolls `nextInt(1000) < ambientSoundTime++`; on success the sound
//! plays and the counter restarts at `-getAmbientSoundInterval()` (80 ticks). Hurt, death and
//! step sounds are played by the client from entity events, so only the ambient sound is made
//! here.

use super::species::{floor_pos, is_water};
use crate::game::Game;

const INTERVAL: i32 = 80;

/// The ambient sound of `name` in its current state, if it has one.
fn ambient_of(name: &str, active: bool, in_water: bool, baby: bool) -> Option<&'static str> {
    Some(match name {
        "minecraft:parched" => "entity.parched.ambient",
        "minecraft:camel_husk" => "entity.camel_husk.ambient",
        "minecraft:illusioner" => "entity.illusioner.ambient",
        "minecraft:creaking" if !active => "entity.creaking.ambient",
        "minecraft:zombie_nautilus" if in_water => "entity.zombie_nautilus.ambient",
        "minecraft:zombie_nautilus" => "entity.zombie_nautilus.ambient_on_land",
        "minecraft:happy_ghast" if baby => "entity.ghastling.ambient",
        "minecraft:happy_ghast" => "entity.happy_ghast.ambient",
        _ => return None,
    })
}

impl Game {
    /// Rolls the ambient sound of a newer mob.
    pub(super) fn tick_ambient(&mut self, id: i32) {
        let (name, active, baby, position) = {
            let m = &self.mobs[&id];
            (m.name, m.beh.creaking.active, m.baby_ticks > 0, m.position)
        };
        if name == super::happy_ghast::NAME {
            self.ghast_heal(id);
        }
        let in_water = self.state_at(floor_pos(position, 0.3)).is_some_and(is_water);
        let Some(sound) = ambient_of(name, active, in_water, baby) else {
            return;
        };
        let roll = self.rng.below(1000) as i32;
        let m = self.mobs.get_mut(&id).unwrap();
        let t = m.beh.fauna.ambient_time;
        m.beh.fauna.ambient_time = t + 1;
        if roll < t {
            m.beh.fauna.ambient_time = -INTERVAL;
            self.world_sound(sound, position, 1.0, 1.0);
        }
    }
}

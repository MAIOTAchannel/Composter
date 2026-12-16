//! What cats and ocelots do to other mobs, and the ocelot's trust.
//!
//! * `Ocelot.mobInteract`: a player within 3 blocks feeds an ocelot that does not trust yet raw cod or salmon
//!   (`#ocelot_food`); the item is used up, and with a chance of 1 in 3 the ocelot trusts (`Trusting`, saved as a byte,
//!   entity event 41: hearts), otherwise it does not (event 40: smoke). A trusting ocelot no longer avoids players
//!   (`avoid.rs`) and no longer despawns (`Ocelot.removeWhenFarAway`). The tempt goal's `isRunning` is taken as true.
//!
//! * `Creeper` registers `AvoidEntityGoal` for `Ocelot` and `Cat` (6 blocks horizontally, 3
//!   vertically, speed 1.0 and 1.2 within 7 blocks). A creeper that is not swelling walks away
//!   from the nearest one. The goal plans a path to a point 16 blocks away; here the creeper
//!   heads straight away while one is within range.
//! * `PhantomSweepAttackGoal`: while swooping, every 20 ticks the phantom looks for cats within 16
//!   blocks (its box inflated by 16); each one hisses (`Cat.hiss`: `entity.cat.hiss`, then 40
//!   ticks of hissing) and the phantom gives up the swoop and circles again.

use super::super::Game;
use super::species::Walk;
use crate::session::Position;

/// `Cat.hiss`: ticks a cat keeps hissing.
const HISS_TICKS: u64 = 40;
/// Ticks between two cat searches of a swooping phantom.
const CAT_SEARCH_TICKS: u64 = 20;
const CREEPER_AVOID_HORIZONTAL: f64 = 6.0;
const CREEPER_AVOID_VERTICAL: f64 = 3.0;

fn is_cat(name: &str) -> bool {
    name == "minecraft:cat"
}

fn is_cat_or_ocelot(name: &str) -> bool {
    matches!(name, "minecraft:cat" | "minecraft:ocelot")
}

impl Game {
    /// `Ocelot.mobInteract`: feeds the ocelot. True when the item was used.
    pub(in crate::game) fn feed_ocelot(&mut self, i: usize, target: i32, hand: crate::session::Hand) -> bool {
        self.consume_hand_item(i, hand);
        let trusts = self.mob_rng(target, |r| r.below(3)) == 0;
        if trusts && let Some(m) = self.mobs.get_mut(&target) {
            m.set_flag("Trusting", true);
        }
        self.mob_status(target, crate::session::EntityStatus::Event(if trusts { 41 } else { 40 }));
        true
    }

    /// `Cat.hiss`: the sound, once per hissing spell.
    fn cat_hiss(&mut self, id: i32) {
        let ticks = self.ticks;
        let Some(cat) = self.mobs.get_mut(&id) else {
            return;
        };
        if cat.beh.hiss_until > ticks {
            return;
        }
        cat.beh.hiss_until = ticks + HISS_TICKS;
        let at = cat.position;
        self.world_sound("minecraft:entity.cat.hiss", at, 1.0, 1.0);
    }

    /// The `AvoidEntityGoal` of a creeper. True when the creeper moved away from a cat or
    /// an ocelot this tick.
    pub(in crate::game) fn creeper_avoids_cats(&mut self, id: i32) -> bool {
        let mob = &self.mobs[&id];
        if mob.creeper.is_some_and(|c| c.swell_dir > 0 || c.ignited) {
            return false;
        }
        let (position, speed) = (mob.position, f64::from(mob.attributes.speed));
        let nearest = self
            .mobs
            .iter()
            .filter(|(_, m)| m.alive() && is_cat_or_ocelot(m.name))
            .filter(|(_, m)| {
                (m.position.x - position.x).abs() <= CREEPER_AVOID_HORIZONTAL
                    && (m.position.z - position.z).abs() <= CREEPER_AVOID_HORIZONTAL
                    && (m.position.y - position.y).abs() <= CREEPER_AVOID_VERTICAL
            })
            .map(|(_, m)| {
                let d = (m.position.x - position.x).powi(2) + (m.position.z - position.z).powi(2);
                (d, m.position)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((d2, cat)) = nearest else {
            return false;
        };
        // Sprint modifier 1.2 within 7 blocks, 1.0 otherwise (the codebase's chase pace is 0.55
        // of the attribute).
        let modifier = if d2 < 49.0 { 1.2 } else { 1.0 };
        let heading = self.flee_heading(id, cat, 16.0, modifier);
        self.walk(
            id,
            Walk {
                heading: Some(heading),
                speed: speed * 0.55 * modifier,
                swim_to: None,
                climber: false,
                hop: false,
            },
        );
        true
    }

    /// `PhantomSweepAttackGoal.canContinueToUse`: true when a cat scared the phantom off its
    /// swoop (every cat within 16 blocks hisses).
    pub(in crate::game) fn phantom_scared_by_cats(&mut self, id: i32) -> bool {
        let ticks = self.ticks;
        let m = &mut self.mobs.get_mut(&id).unwrap().beh;
        if ticks < m.cat_search_tick {
            return false;
        }
        m.cat_search_tick = ticks + CAT_SEARCH_TICKS;
        let from: Position = self.mobs[&id].position;
        let half = self.mobs[&id].width / 2.0 + 16.0;
        let height = self.mobs[&id].height;
        let cats: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.alive() && is_cat(m.name))
            .filter(|(_, m)| {
                (m.position.x - from.x).abs() <= half + m.width / 2.0
                    && (m.position.z - from.z).abs() <= half + m.width / 2.0
                    && m.position.y <= from.y + height + 16.0
                    && m.position.y + m.height >= from.y - 16.0
            })
            .map(|(&cat, _)| cat)
            .collect();
        for cat in &cats {
            self.cat_hiss(*cat);
        }
        !cats.is_empty()
    }
}

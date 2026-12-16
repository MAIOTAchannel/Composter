//! `max_entity_cramming`: `LivingEntity.pushEntities`.
//!
//! Every living entity looks at the pushable entities its box overlaps. When the rule is above
//! zero and there are more than `rule - 1` of them, a one in four roll per tick counts the ones
//! that do not ride anything; if there are still more than `rule - 1` the entity takes 6 damage
//! (`cramming`, which bypasses armor). Players, mobs and vehicles are pushable; spectators, the
//! dying and items, projectiles and hanging entities are not.

use std::collections::HashMap;

use composter_world::gamerules::Rule;

use super::Game;
use super::items::player_box;
use super::phys::Bx;
use crate::extension::DamageCause;

/// Damage of `damageSources().cram()` hits.
const CRAMMING_DAMAGE: f32 = 6.0;
/// Width of a bucket of the lookup grid, in blocks.
const BUCKET: f64 = 4.0;

#[derive(Clone, Copy)]
enum Who {
    Player(usize),
    Mob(i32),
    Vehicle,
}

impl Game {
    pub(super) fn tick_cramming(&mut self) {
        let max = self.rule_int(Rule::MaxEntityCramming);
        if max <= 0 {
            return;
        }
        let max = max as usize;
        // (what, entity id, box, takes damage)
        let mut bodies: Vec<(Who, i32, Bx, bool)> = Vec::new();
        for (i, p) in self.players.iter().enumerate() {
            if p.solid_body() && !p.dead && !p.closing {
                bodies.push((Who::Player(i), p.entity_id, player_box(p), true));
            }
        }
        for (&id, m) in &self.mobs {
            if m.alive() {
                bodies.push((Who::Mob(id), id, m.bbox(), true));
            }
        }
        for (&id, v) in &self.vehicles {
            bodies.push((Who::Vehicle, id, v.bbox(), false));
        }
        if bodies.len() <= max {
            return;
        }
        let bucket = |v: f64| (v / BUCKET).floor() as i32;
        let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (n, (_, _, b, _)) in bodies.iter().enumerate() {
            for x in bucket(b.min[0])..=bucket(b.max[0]) {
                for z in bucket(b.min[2])..=bucket(b.max[2]) {
                    grid.entry((x, z)).or_default().push(n);
                }
            }
        }
        let mut hurt = Vec::new();
        for (n, (who, _, b, living)) in bodies.iter().enumerate() {
            if !living {
                continue;
            }
            let mut near: Vec<usize> = Vec::new();
            for x in bucket(b.min[0])..=bucket(b.max[0]) {
                for z in bucket(b.min[2])..=bucket(b.max[2]) {
                    for &o in grid.get(&(x, z)).into_iter().flatten() {
                        if o != n && bodies[o].2.intersects(b) && !near.contains(&o) {
                            near.push(o);
                        }
                    }
                }
            }
            if near.len() < max || self.rng.below(4) != 0 {
                continue;
            }
            let walking = near
                .iter()
                .filter(|&&o| self.rides.vehicle(bodies[o].1).is_none())
                .count();
            if walking >= max {
                hurt.push(*who);
            }
        }
        for who in hurt {
            match who {
                Who::Player(i) => {
                    self.damage_player(i, DamageCause::Cramming, CRAMMING_DAMAGE);
                }
                Who::Mob(id) => {
                    self.mob_effect_damage(id, CRAMMING_DAMAGE);
                }
                Who::Vehicle => {}
            }
        }
    }
}

//! Blaze, ghast, zombified piglin, piglin (bartering, zombification) and hoglin.
//!
//! - **Blaze** (`Blaze.BlazeAttackGoal`): hovers, melee within 2 blocks, else a burst of three
//!   small fireballs (steps 2 to 4, 6 ticks apart after a 60 tick charge, then a 100 tick
//!   pause) while it sees a target within 48 blocks. Water and rain hurt it each tick.
//! - **Ghast** (`Ghast.GhastShootFireballGoal`): drifts to random points; with a target in
//!   sight within 64 blocks it charges for 20 ticks, throws a large fireball (explosion power
//!   1) from 4 blocks in front of itself and waits 40 more ticks.
//! - **Zombified piglin**: neutral. A hit angers it (and every kin within 32 blocks) for 400 to
//!   779 ticks; angry it runs faster.
//! - **Piglin**: hostile to players without a piece of gold armor (or when hurt), admires a
//!   gold ingot for 120 ticks and then throws one roll of `gameplay/piglin_bartering`. After
//!   300 ticks in the overworld it becomes a zombified piglin unless immune.
//! - **Hoglin**: always hostile, throws its victim up and away.

use super::behaviors::MobFoe;
use composter_data::items;
use composter_world::{Enchantment, ItemMeta};

use super::species::{Walk, dist2, floor_pos, is_water};
use crate::game::Game;
use crate::game::weather::Precipitation;
use crate::potion::{self, PotionContents};
use crate::session::{Hand, ItemStack, Position, ProjectileKind, Velocity};
use std::sync::Arc;

const GHAST_CHARGE: i32 = 20;
const GHAST_COOLDOWN: i32 = -40;
const BLAZE_RANGE: f64 = 48.0;
const GHAST_RANGE: f64 = 64.0;
const ADMIRE_TICKS: u32 = 120;
const ZOMBIFY_TICKS: u32 = 300;
/// `MobEffects.NAUSEA`.
const NAUSEA: u8 = 8;

/// `gameplay/piglin_bartering`: `(entry, weight, min count, max count)`. Entries with a colon
/// carry a function (`potion:`, `splash:` a potion, `book:` and `boots:` Soul Speed).
const BARTER: &[(&str, u32, u32, u32)] = &[
    ("book:soul_speed", 5, 1, 1),
    ("boots:soul_speed", 8, 1, 1),
    ("potion:fire_resistance", 8, 1, 1),
    ("splash:fire_resistance", 8, 1, 1),
    ("potion:water", 10, 1, 1),
    ("minecraft:iron_nugget", 10, 10, 36),
    ("minecraft:ender_pearl", 10, 2, 4),
    ("minecraft:dried_ghast", 10, 1, 1),
    ("minecraft:string", 20, 3, 9),
    ("minecraft:quartz", 20, 5, 12),
    ("minecraft:obsidian", 40, 1, 1),
    ("minecraft:crying_obsidian", 40, 1, 3),
    ("minecraft:fire_charge", 40, 1, 1),
    ("minecraft:leather", 40, 2, 4),
    ("minecraft:soul_sand", 40, 2, 8),
    ("minecraft:nether_brick", 40, 2, 8),
    ("minecraft:spectral_arrow", 40, 6, 12),
    ("minecraft:gravel", 40, 8, 16),
    ("minecraft:blackstone", 40, 8, 16),
];

fn walk(heading: Option<f64>, speed: f64) -> Walk {
    Walk {
        heading,
        speed,
        swim_to: None,
        climber: false,
        hop: false,
    }
}

/// Total weight of the bartering table.
pub(in crate::game) fn barter_weight() -> u32 {
    BARTER.iter().map(|e| e.1).sum()
}

impl Game {
    fn soul_speed(stack: &mut ItemStack) {
        if let Some(id) = composter_data::enchantments::id("minecraft:soul_speed") {
            stack.meta = Some(Arc::new(ItemMeta {
                enchantments: vec![Enchantment {
                    id: id as u16,
                    level: 1,
                }],
                ..ItemMeta::default()
            }));
        }
    }

    /// One roll of the bartering table: the entry whose weight range holds `roll`
    /// (`0..barter_weight()`) and a count drawn from its range.
    pub(in crate::game) fn barter_stack(&mut self, roll: u32) -> Option<ItemStack> {
        let mut left = roll;
        let entry = BARTER.iter().find(|e| {
            if left < e.1 {
                true
            } else {
                left -= e.1;
                false
            }
        })?;
        let (name, _, min, max) = *entry;
        let count = min + self.rng.below(max - min + 1);
        let (kind, rest) = if name.starts_with("minecraft:") {
            ("", name)
        } else {
            name.split_once(':').unwrap_or(("", name))
        };
        Some(match kind {
            "book" | "boots" => {
                let item = if kind == "book" {
                    "minecraft:enchanted_book"
                } else {
                    "minecraft:iron_boots"
                };
                let mut stack = ItemStack::new(items::id(item)?, 1);
                Self::soul_speed(&mut stack);
                stack
            }
            "potion" | "splash" => {
                let item = if kind == "potion" {
                    "minecraft:potion"
                } else {
                    "minecraft:splash_potion"
                };
                let mut stack = ItemStack::new(items::id(item)?, 1);
                potion::set_contents(&mut stack, Some(&PotionContents::of_potion(rest)));
                stack
            }
            _ => ItemStack::new(items::id(name)?, count as u8),
        })
    }

    /// A player's use of a gold ingot on a piglin: it admires the ingot, then barters.
    pub(in crate::game) fn piglin_try_barter(&mut self, i: usize, target: i32, hand: Hand) -> bool {
        let uuid = self.players[i].profile.uuid;
        let angry = self.mobs.get(&target).is_some_and(|m| m.ai.provoked_until > self.ticks);
        let Some(m) = self
            .mobs
            .get_mut(&target)
            .filter(|m| m.alive() && m.name == "minecraft:piglin")
        else {
            return false;
        };
        if m.beh.admiring > 0 || angry || m.baby_ticks > 0 {
            return false;
        }
        m.beh.admiring = ADMIRE_TICKS;
        m.beh.admire_for = Some(uuid);
        m.beh.admire_barter = true;
        self.consume_hand_item(i, hand);
        true
    }

    fn piglin_throw_barter(&mut self, id: i32) {
        let (position, who) = {
            let m = &self.mobs[&id];
            (m.position, m.beh.admire_for)
        };
        let roll = self.rng.below(barter_weight());
        let Some(stack) = self.barter_stack(roll) else {
            return;
        };
        // `PiglinBarterEvent`: a plugin may replace what is thrown or veto the barter (the gold is lost).
        let Some(input) = items::id("minecraft:gold_ingot").map(|ingot| ItemStack::new(ingot, 1)) else {
            return;
        };
        let Some(outcome) = self.piglin_barter(id, input, vec![stack]) else {
            return;
        };
        // `throwItems`: towards the nearest visible player, else a random spot nearby.
        let nearest = self.nearest_player(position, 16.0, |_, _| true).map(|t| t.0.position);
        let fallback = who
            .and_then(|u| self.players.iter().find(|p| p.profile.uuid == u))
            .map(|p| p.position);
        let toward = nearest.or(fallback).unwrap_or(Position {
            x: position.x + self.rng.range(-4.0, 4.0),
            z: position.z + self.rng.range(-4.0, 4.0),
            ..position
        });
        let (dx, dy, dz) = (
            toward.x - position.x,
            toward.y - position.y,
            toward.z - position.z,
        );
        let length = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0e-6);
        for stack in outcome {
            self.spawn_item_raw(
                Position {
                    x: position.x,
                    y: position.y + 1.1,
                    z: position.z,
                },
                stack,
                Velocity {
                    x: dx / length * 0.3,
                    y: dy / length * 0.3 + 0.2,
                    z: dz / length * 0.3,
                },
                10,
            );
        }
    }

    /// Where the piglin and hoglin zombify (the overworld). A dimension aware world should
    /// answer from the mob's dimension; until then every mob lives in the overworld.
    pub(in crate::game) fn mob_zombifies_here(&self, _id: i32) -> bool {
        self.dim != composter_world::Dimension::Nether
    }

    pub(super) fn tick_piglin(&mut self, id: i32) {
        if self.zombification(id, "minecraft:zombified_piglin") {
            return;
        }
        let position = self.mobs[&id].position;
        if self.mobs[&id].beh.admiring > 0 {
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.admiring -= 1;
            let done = m.beh.admiring == 0;
            let barter = m.beh.admire_barter && m.baby_ticks == 0;
            self.walk(id, walk(None, 0.0));
            if done {
                // `stopHoldingOffHandItem`: an adult throws the barter; a loved item that is not
                // currency is kept (no inventory is modelled).
                if barter {
                    self.piglin_throw_barter(id);
                }
                let m = self.mobs.get_mut(&id).unwrap();
                m.beh.admire_for = None;
                m.beh.admire_barter = false;
            }
            return;
        }
        if self.piglin_pick_up(id) {
            return;
        }
        self.update_anger(id, false);
        let angry = self.is_angry(id);
        let target = self.nearest_player_for(id, position, 16.0, |g, p| angry || !g.wears_gold(p.index));
        if target.is_none() && self.piglin_hunt(id) {
            return;
        }
        self.chase_and_bite(id, target.map(|t| t.0), 2.0, 20, 1.2);
    }

    /// `GoToWantedItem` and `PiglinAi.pickUpItem`: a piglin walks to a gold ingot or another
    /// `#piglin_loved` item within 8 blocks, takes one and admires it for 120 ticks. True while it
    /// goes for an item.
    fn piglin_pick_up(&mut self, id: i32) -> bool {
        if !self.mobs[&id].can_pick_up_loot || !self.rule(composter_world::gamerules::Rule::MobGriefing) {
            return false;
        }
        let position = self.mobs[&id].position;
        let found = self
            .items
            .values()
            .filter(|e| e.pickup_delay == 0 && dist2(position, e.position) < 64.0)
            .filter(|e| composter_data::tags::item_has_tag(e.stack.item, "piglin_loved"))
            .min_by(|a, b| dist2(position, a.position).total_cmp(&dist2(position, b.position)))
            .map(|e| e.position);
        let Some(at) = found else {
            return false;
        };
        if !self.mobs[&id].bbox().inflate(1.0, 0.0, 1.0)
            .intersects(&super::Bx::around(at, 0.25, 0.25))
        {
            let heading = (at.z - position.z).atan2(at.x - position.x);
            let speed = f64::from(self.mobs[&id].attributes.speed) * 1.0;
            self.walk(id, walk(Some(heading), speed));
        }
        true
    }

    pub(super) fn piglin_take_loved(&mut self, id: i32, item_id: i32) {
        let item = self.items[&item_id].stack.item;
        let barter = items::name(item) == Some("minecraft:gold_ingot");
        self.take_contact_item(id, item_id, 1);
        let m = self.mobs.get_mut(&id).unwrap();
        m.beh.admiring = ADMIRE_TICKS;
        m.beh.admire_for = None;
        m.beh.admire_barter = barter;
    }

    /// `StartHuntingHoglin`: an adult piglin that sees an adult hoglin within 16 blocks, with no
    /// adult piglin near that hunted recently, attacks it, and none of the piglins nearby hunts
    /// again for 30 to 120 seconds. True while a hunt is on.
    fn piglin_hunt(&mut self, id: i32) -> bool {
        let now = self.ticks;
        let (position, baby) = {
            let m = &self.mobs[&id];
            (m.position, m.baby_ticks > 0)
        };
        if baby {
            return false;
        }
        if let Some(target) = self.mobs[&id].beh.hunt_target {
            let alive = self.mobs.get(&target).is_some_and(|h| h.alive() && dist2(position, h.position) < 32.0 * 32.0);
            if !alive {
                self.mobs.get_mut(&id).unwrap().beh.hunt_target = None;
                return false;
            }
        } else {
            let piglins: Vec<i32> = self
                .nearby_mobs(id, 16.0, |m| m.name == "minecraft:piglin" && m.baby_ticks == 0)
                .into_iter()
                .map(|(f, _)| f.id)
                .collect();
            let hoglins = self.nearby_mobs(id, 16.0, |m| m.name == "minecraft:hoglin" && m.baby_ticks == 0);
            let recently = piglins.iter().any(|p| self.mobs[p].beh.hunted_until > now);
            // `hoglinsOutnumberPiglins`: the piglins keep away from a herd.
            if recently || self.mobs[&id].beh.hunted_until > now || hoglins.is_empty() || hoglins.len() > piglins.len() + 1 {
                return false;
            }
            let target = hoglins[0].0.id;
            let until = now + 20 * (30 + u64::from(self.rng.below(91)));
            for who in piglins.iter().copied().chain([id]) {
                let b = &mut self.mobs.get_mut(&who).unwrap().beh;
                b.hunted_until = until;
                b.hunt_target = Some(target);
            }
        }
        let target = self.mobs[&id].beh.hunt_target.unwrap();
        let foe = self.mobs.get(&target).map(|h| MobFoe { id: target, position: h.position, height: h.height });
        let damage = self.mobs[&id].attributes.damage;
        self.chase_and_bite_mob(id, foe, 2.0, 20, damage);
        true
    }

    /// `PiglinBrute` (`PiglinBruteAi`): it never barters or hunts. It attacks the player it is
    /// angry at (`ANGRY_AT`, 600 ticks) or else the nearest attackable player within its follow
    /// range of 12, whatever gold the player wears, with a melee attack every 20 ticks.
    pub(super) fn tick_piglin_brute(&mut self, id: i32) {
        if self.zombification(id, "minecraft:zombified_piglin") {
            return;
        }
        let position = self.mobs[&id].position;
        self.update_anger(id, false);
        let target = self.nearest_player_for(id, position, 12.0, |_, _| true);
        self.chase_and_bite(id, target.map(|t| t.0), 2.0, 20, 1.0);
    }

    /// `TimeInOverworld`: 300 ticks and the mob is replaced. True when it was.
    fn zombification(&mut self, id: i32, into: &str) -> bool {
        let here = self.mob_zombifies_here(id);
        let m = self.mobs.get_mut(&id).unwrap();
        if !here || m.beh.immune_zombification {
            m.beh.time_in_overworld = 0;
            return false;
        }
        m.beh.time_in_overworld += 1;
        // `AbstractPiglin.customServerAiStep` / `Hoglin.customServerAiStep`: `> 300`.
        if m.beh.time_in_overworld <= ZOMBIFY_TICKS {
            return false;
        }
        let at = m.position;
        let was_brute = m.name == "minecraft:piglin_brute";
        let Some(new) = self.convert_mob_because(id, into, "PIGLIN_ZOMBIFIED") else {
            return false;
        };
        // `Mob.convertTo`: the sound of the conversion; a zoglin is nauseous for 200 ticks.
        let sound = if into == "minecraft:zoglin" {
            "minecraft:entity.hoglin.converted_to_zombified"
        } else if was_brute {
            "minecraft:entity.piglin_brute.converted_to_zombified"
        } else {
            "minecraft:entity.piglin.converted_to_zombified"
        };
        self.emit_sound(sound, at, 1.0, 1.0);
        if into == "minecraft:zoglin"
            && let Some(m) = self.mobs.get_mut(&new)
        {
            m.effects
                .push(composter_world::EffectInstance::new(NAUSEA, 200, 0));
        }
        true
    }

    pub(super) fn tick_zombified_piglin(&mut self, id: i32) {
        self.update_anger(id, true);
        let position = self.mobs[&id].position;
        let angry = self.is_angry(id);
        let target = if angry {
            let wanted = self.mobs[&id].beh.angry_at;
            let named = wanted.and_then(|u| {
                self.nearest_player_for(id, position, 64.0, |g, p| g.players[p.index].profile.uuid == u)
            });
            named.or_else(|| {
                self.nearest_player_for(id, position, 32.0, |g, p| {
                    g.angry_at_player(id, g.players[p.index].profile.uuid)
                })
            })
        } else {
            None
        };
        if self.zombie_egg_goal(id, target.is_some()) {
            return;
        }
        self.chase_and_bite(id, target.map(|t| t.0), 2.0, 20, if angry { 1.6 } else { 1.0 });
    }

    pub(super) fn tick_hoglin(&mut self, id: i32) {
        // `Hoglin.isConverting`: more than 300 ticks outside the nether and it becomes a zoglin
        // that is nauseous for 10 seconds.
        if self.zombification(id, "minecraft:zoglin") {
            return;
        }
        let position = self.mobs[&id].position;
        let target = self.nearest_player_for(id, position, 16.0, |_, _| true);
        if let Some((i, true)) = self.chase_and_bite(id, target.map(|t| t.0), 2.2, 20, 1.3) {
            // `HoglinBase.throwTarget`: away from the hoglin and up.
            self.knock_player(i, position, 1.0, (0.0, 0.0));
        }
    }

    /// `Zoglin` brain: attacks the nearest player or living mob that is not a zoglin or a
    /// creeper (`findNearestValidAttackTarget`), a bite every 40 ticks (15 for a baby) that
    /// throws the victim like the hoglin does.
    pub(super) fn tick_zoglin(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        let player = self.nearest_player_for(id, position, 16.0, |_, _| true);
        let foe = self
            .nearby_mobs(id, 16.0, |m| {
                !matches!(m.name, "minecraft:zoglin" | "minecraft:creeper")
            })
            .into_iter()
            .next();
        let interval = if self.mobs[&id].baby_ticks > 0 { 15 } else { 40 };
        let use_player = match (&player, &foe) {
            (Some((_, dp)), Some((_, dm))) => dp <= dm,
            (Some(_), None) => true,
            _ => false,
        };
        if use_player {
            let prey = player.map(|t| t.0);
            if let Some((i, true)) = self.chase_and_bite(id, prey, 2.2, interval, 1.0) {
                self.knock_player(i, position, 1.0, (0.0, 0.0));
            }
            return;
        }
        let damage = self.mobs[&id].attributes.damage;
        let foe = foe.map(|(f, _)| f);
        if self.chase_and_bite_mob(id, foe, 2.2, interval, damage)
            && let Some(f) = foe
            && let Some(victim) = self.mobs.get_mut(&f.id)
        {
            // `HoglinBase.throwTarget` on a mob.
            let (dx, dz) = (victim.position.x - position.x, victim.position.z - position.z);
            let length = dx.hypot(dz).max(1e-4);
            victim.velocity.x += dx / length * 0.5;
            victim.velocity.z += dz / length * 0.5;
            victim.velocity.y += 0.4;
        }
    }

    // ---- blaze ----

    pub(super) fn wet(&self, position: Position, height: f64) -> bool {
        self.state_at(floor_pos(position, 0.1)).is_some_and(is_water)
            || self.precipitation_at(floor_pos(position, height * 0.5)) == Precipitation::Rain
    }

    pub(super) fn tick_blaze(&mut self, id: i32) {
        let (position, height) = {
            let m = &self.mobs[&id];
            (m.position, m.height)
        };
        if self.wet(position, height) {
            self.hurt_mob(id, position, 1.0);
            if !self.mobs.get(&id).is_some_and(|m| m.alive()) {
                return;
            }
        }
        let target = self.nearest_player_for(id, position, BLAZE_RANGE, |_, _| true);
        let Some((p, d2)) = target else {
            self.mobs.get_mut(&id).unwrap().beh.step = 0;
            self.hover(id, None);
            return;
        };
        let eye = [position.x, position.y + height * 0.8, position.z];
        let los = self.clear_line(eye, [p.position.x, p.eye_y, p.position.z]);
        self.face(id, p.position);
        if d2 < 4.0 {
            let m = self.mobs.get_mut(&id).unwrap();
            if m.beh.attack_time <= 0 {
                m.beh.attack_time = 20;
                let (attacker, damage, from) = (m.uuid, m.melee_damage(), m.position);
                self.damage_player_from(
                    p.index,
                    crate::extension::DamageCause::Attack { attacker },
                    damage,
                    Some(from),
                    false,
                );
            }
            self.hover(id, Some(p.position));
        } else if los {
            let m = self.mobs.get_mut(&id).unwrap();
            let mut fire = false;
            if m.beh.attack_time <= 0 {
                m.beh.step += 1;
                match m.beh.step {
                    1 => m.beh.attack_time = 60,
                    2..=4 => m.beh.attack_time = 6,
                    _ => {
                        m.beh.attack_time = 100;
                        m.beh.step = 0;
                    }
                }
                fire = m.beh.step > 1;
            }
            if fire {
                let origin = Position {
                    x: position.x,
                    y: position.y + height * 0.5 + 0.5,
                    z: position.z,
                };
                let spread = d2.sqrt().sqrt() * 0.5;
                let tri = |g: &mut crate::game::rng::Rng| (g.next_f64() - g.next_f64()) * 2.297 * spread;
                let direction = [
                    p.position.x - origin.x + tri(&mut self.rng),
                    p.position.y + 0.9 - origin.y,
                    p.position.z - origin.z + tri(&mut self.rng),
                ];
                self.emit_sound("minecraft:entity.blaze.shoot", origin, 1.0, 1.0);
                self.launch_fireball(ProjectileKind::SmallFireball, id, origin, direction, 0);
            }
            self.hover(id, Some(p.position));
        } else {
            self.fly_towards(id, [p.position.x, p.position.y + 1.0, p.position.z], 0.12);
        }
    }

    /// The blaze's `aiStep`: climbs towards a target above it, sinks slowly otherwise.
    fn hover(&mut self, id: i32, target: Option<Position>) {
        let (body, velocity, position, grounded, height) = {
            let m = &self.mobs[&id];
            (m.bbox(), m.velocity, m.position, m.on_ground, m.height)
        };
        let mut vy = velocity.y;
        if !grounded && vy < 0.0 {
            vy *= 0.6;
        }
        if let Some(t) = target
            && t.y + 1.62 > position.y + height * 0.8 + 0.5
        {
            vy += (0.3 - vy) * 0.3;
        }
        let motion = [velocity.x * 0.8, (vy - 0.02).max(-0.5), velocity.z * 0.8];
        self.move_with_collision(id, body, motion, false);
        let m = self.mobs.get_mut(&id).unwrap();
        m.velocity.y = motion[1];
    }

    // ---- ghast ----

    pub(super) fn tick_ghast(&mut self, id: i32) {
        let (position, height) = {
            let m = &self.mobs[&id];
            (m.position, m.height)
        };
        // Drift to a random point within 16 blocks, picking a new one on arrival.
        let dest = self.mobs[&id].beh.dest;
        let reached = dest.is_none_or(|d| {
            dist2(position, Position { x: d[0], y: d[1], z: d[2] }) < 4.0
        });
        if reached {
            let goal = [
                position.x + (self.rng.next_f64() * 2.0 - 1.0) * 16.0,
                position.y + (self.rng.next_f64() * 2.0 - 1.0) * 8.0,
                position.z + (self.rng.next_f64() * 2.0 - 1.0) * 16.0,
            ];
            self.mobs.get_mut(&id).unwrap().beh.dest = Some(goal);
        }
        let goal = self.mobs[&id].beh.dest.unwrap();
        self.fly_towards(id, goal, 0.08);

        let position = self.mobs[&id].position;
        let eye = [position.x, position.y + height * 0.5, position.z];
        let target = self
            .nearest_player_for(id, position, GHAST_RANGE, |g, p| {
                g.clear_line(eye, [p.position.x, p.eye_y, p.position.z])
            });
        let m = self.mobs.get_mut(&id).unwrap();
        let Some((p, _)) = target else {
            if m.beh.charge > 0 {
                m.beh.charge -= 1;
            }
            return;
        };
        m.beh.charge += 1;
        let charge = m.beh.charge;
        self.face(id, p.position);
        if charge == GHAST_CHARGE / 2 {
            self.emit_sound("minecraft:entity.ghast.warn", position, 10.0, 1.0);
        }
        if charge >= GHAST_CHARGE {
            // The view vector of the (freshly turned) ghast, level with the ground.
            let yaw = f64::from(self.mobs[&id].rotation.yaw).to_radians();
            let view = [-yaw.sin(), 0.0, yaw.cos()];
            let from = Position {
                x: position.x + view[0] * 4.0,
                y: position.y + height * 0.5 + 0.5,
                z: position.z + view[2] * 4.0,
            };
            let direction = [
                p.position.x - from.x,
                p.position.y + 0.9 - from.y,
                p.position.z - from.z,
            ];
            self.emit_sound("minecraft:entity.ghast.shoot", position, 10.0, 1.0);
            self.launch_fireball(ProjectileKind::Fireball, id, from, direction, 1);
            self.mobs.get_mut(&id).unwrap().beh.charge = GHAST_COOLDOWN;
        }
    }
}

//! The zombie nautilus (`ZombieNautilus`, `ChargeAttack`).
//!
//! A swimming monster. With a survival or adventure player within 11 blocks it charges in a
//! straight line at 0.5 blocks per tick for at most 12 blocks, then a cooldown of 80 ticks
//! starts. When its box meets the player's, the player takes the attack damage and is pushed
//! along the charge.
//!
//! Taming (AbstractNautilus.mobInteract): a raw pufferfish (the taming item) tames an adult with a
//! 1 in 3 chance (events 7 and 6, the eating sound); tamed ones are healed by raw fish, take a
//! saddle and can be ridden, and a tamed nautilus no longer charges. The variant (`temperate` or
//! `warm`) comes from the biome and is synced as `DATA_VARIANT_ID`.
//!
//! Not modelled: the dash while ridden, the armor slot and the temptation by pufferfish.

use super::species::{Walk, dist2, floor_pos};
use crate::extension::DamageCause;
use crate::game::Game;
use crate::game::phys::Bx;
use crate::session::{EntityStatus, ExtraValue, Hand, MobPose, Position};
use composter_nbt::Tag;

use super::pets::uuid_to_ints;

fn overlaps(a: &Bx, b: &Bx) -> bool {
    (0..3).all(|k| a.min[k] < b.max[k] && a.max[k] > b.min[k])
}

pub(in crate::game) const NAME: &str = "minecraft:zombie_nautilus";
const CHARGE_SPEED: f64 = 0.5;
const MAX_CHARGE: f64 = 12.0;
const MAX_TARGET: f64 = 11.0;
const COOLDOWN: u64 = 80;

/// A charge in progress (not saved).
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::game) struct Charge {
    pub start: Option<Position>,
    pub heading: f64,
    pub ready_at: u64,
}

impl Game {
    /// True when the nautilus spent the tick charging.
    pub(super) fn tick_zombie_nautilus(&mut self, id: i32) -> bool {
        self.nautilus_dash_tick(id);
        if self.mobs[&id].tamed() {
            return false;
        }
        let now = self.ticks;
        let (position, uuid, charge) = {
            let m = &self.mobs[&id];
            (m.position, m.uuid, m.beh.fauna.charge)
        };
        if let Some(start) = charge.start {
            if dist2(position, start) >= MAX_CHARGE * MAX_CHARGE {
                self.nautilus_stop(id);
                return false;
            }
            self.walk(
                id,
                Walk {
                    heading: Some(charge.heading),
                    speed: CHARGE_SPEED,
                    swim_to: None,
                    climber: false,
                    hop: false,
                },
            );
            let body = self.mobs[&id].bbox();
            let hit = self.prey().into_iter().find(|p| {
                overlaps(
                    &body,
                    &Bx::around(p.position, 0.6, if self.players[p.index].sneaking { 1.5 } else { 1.8 }),
                )
            });
            if let Some(p) = hit {
                let damage = self.mobs[&id].melee_damage();
                self.damage_player(p.index, DamageCause::Attack { attacker: uuid }, damage);
                let from = Position {
                    x: p.position.x - charge.heading.cos(),
                    y: p.position.y,
                    z: p.position.z - charge.heading.sin(),
                };
                self.knock_player(p.index, from, 1.0, (0.0, 0.0));
                self.nautilus_stop(id);
            }
            return true;
        }
        if now < charge.ready_at {
            return false;
        }
        let Some((p, _)) = self.nearest_player_for(id, position, MAX_TARGET, |_, _| true) else {
            return false;
        };
        let heading = (p.position.z - position.z).atan2(p.position.x - position.x);
        self.mobs.get_mut(&id).unwrap().beh.fauna.charge =
            Charge { start: Some(position), heading, ready_at: charge.ready_at };
        self.world_sound("entity.zombie_nautilus.dash", position, 1.0, 1.0);
        true
    }

    /// `AbstractNautilus.executeRidersJump`: a ridden, saddled nautilus dashes along the look
    /// direction (1.2 in water, 0.5 on land) and then waits 40 ticks.
    pub(in crate::game) fn nautilus_ridden_dash(&mut self, id: i32, strength: u8, pitch: f32, yaw: f32) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        if !m.saddled() || self.ticks < m.beh.fauna.dash_ready || strength == 0 {
            return;
        }
        let j = f64::from(strength.min(100));
        let amount = if j >= 90.0 { 1.0 } else { 0.4 + 0.4 * j / 90.0 };
        let in_water = self.state_at(floor_pos(m.position, 0.2)).is_some_and(super::species::is_water);
        let speed = f64::from(m.attributes.speed);
        let (p, y) = (f64::from(pitch).to_radians(), f64::from(yaw).to_radians());
        let look = [-y.sin() * p.cos(), -p.sin(), y.cos() * p.cos()];
        let k = if in_water { 1.2 } else { 0.5 } * amount * speed;
        let ready = self.ticks + 40;
        let m = self.mobs.get_mut(&id).unwrap();
        m.velocity.x += look[0] * k;
        m.velocity.y += look[1] * k;
        m.velocity.z += look[2] * k;
        m.beh.fauna.dash_ready = ready;
        m.beh.fauna.dash_recent = true;
        let at = m.position;
        self.world_sound("entity.zombie_nautilus.dash", at, 1.0, 1.0);
    }

    /// Clears `DASH` 5 ticks into the cooldown.
    pub(in crate::game) fn nautilus_dash_tick(&mut self, id: i32) {
        let now = self.ticks;
        if let Some(m) = self.mobs.get_mut(&id)
            && m.beh.fauna.dash_recent
            && now + 35 >= m.beh.fauna.dash_ready
        {
            m.beh.fauna.dash_recent = false;
        }
    }

    fn nautilus_stop(&mut self, id: i32) {
        let ready = self.ticks + COOLDOWN;
        self.mobs.get_mut(&id).unwrap().beh.fauna.charge = Charge { start: None, heading: 0.0, ready_at: ready };
    }
}

/// Both nautilus species (`AbstractNautilus`).
pub(in crate::game) fn is_nautilus(name: &str) -> bool {
    name == NAME || name == "minecraft:nautilus"
}

/// `ItemTags.NAUTILUS_TAMING_ITEMS`.
fn taming_item(item: &str) -> bool {
    item == "minecraft:pufferfish"
}

/// `ItemTags.NAUTILUS_FOOD`.
fn nautilus_food(item: &str) -> bool {
    matches!(
        item,
        "minecraft:cod" | "minecraft:salmon" | "minecraft:tropical_fish" | "minecraft:pufferfish"
    )
}

/// The `ZombieNautilusVariants` of a biome (warm in the warm ocean).
pub(in crate::game) fn variant_of_biome(biome: &str) -> &'static str {
    if biome == "minecraft:warm_ocean" { "minecraft:warm" } else { "minecraft:temperate" }
}

impl super::Mob {
    /// The synced variant and dash flag of a zombie nautilus.
    pub(in crate::game) fn nautilus_data(&self, pose: MobPose) -> MobPose {
        if self.name != NAME {
            return pose;
        }
        let id = match self.common.extra.get_str("variant") {
            Some("minecraft:warm") => 1,
            _ => 0,
        };
        pose.with_extra("AbstractNautilus", "DASH", ExtraValue::Bool(self.beh.fauna.charge.start.is_some() || self.beh.fauna.dash_recent))
            .with_extra("ZombieNautilus", "DATA_VARIANT_ID", ExtraValue::Registry(id))
    }
}

impl Game {
    /// `ZombieNautilus.finalizeSpawn`: the variant of the biome.
    pub(super) fn init_zombie_nautilus(&mut self, id: i32) {
        let at = self.mobs[&id].position;
        let variant = self
            .biome_at(floor_pos(at, 0.0))
            .map_or("minecraft:temperate", |b| variant_of_biome(&b));
        self.mobs.get_mut(&id).unwrap().common.extra.insert("variant", variant);
    }

    /// `AbstractNautilus.mobInteract`. True when handled.
    pub(in crate::game) fn interact_nautilus(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
        held: Option<&'static str>,
    ) -> bool {
        let owner = self.players[i].profile.uuid;
        let rider = self.players[i].entity_id;
        let (tamed, saddled, baby, hurt) = {
            let m = &self.mobs[&target];
            (m.tamed(), m.saddled(), m.baby_ticks > 0, m.health < m.attributes.health)
        };
        let at = self.mobs[&target].position;
        if baby {
            return false;
        }
        if let Some(item) = held {
            if !tamed && taming_item(item) {
                self.consume_hand_item(i, hand);
                if self.rng.below(3) == 0 {
                    let m = self.mobs.get_mut(&target).unwrap();
                    m.common.extra.insert("Owner", Tag::IntArray(uuid_to_ints(owner)));
                    m.common.extra.insert("Tame", true);
                    m.persistence_required = true;
                    m.heading = None;
                    self.mob_status(target, EntityStatus::Event(7));
                } else {
                    self.mob_status(target, EntityStatus::Event(6));
                }
                self.world_sound("entity.zombie_nautilus.eat", at, 1.0, 1.0);
                return true;
            }
            if nautilus_food(item) && tamed && hurt {
                self.consume_hand_item(i, hand);
                self.mob_heal(target, 2.0);
                self.world_sound("entity.zombie_nautilus.eat", at, 1.0, 1.0);
                return true;
            }
            if item.ends_with("_nautilus_armor") && tamed && !self.mobs[&target].has_equip("body") {
                self.consume_hand_item(i, hand);
                self.mobs.get_mut(&target).unwrap().equip("body", item);
                self.world_sound("item.armor.equip_generic", at, 1.0, 1.0);
                return true;
            }
            if item == "minecraft:saddle" && tamed && !saddled {
                self.consume_hand_item(i, hand);
                self.mobs.get_mut(&target).unwrap().equip("saddle", "minecraft:saddle");
                self.world_sound("entity.zombie_nautilus.saddle", at, 0.5, 1.0);
                return true;
            }
        }
        if tamed && !self.players[i].sneaking && held.is_none_or(|h| !nautilus_food(h)) {
            if self.rides.is_ridden(target) {
                return true;
            }
            if saddled && self.mount_entity(rider, target) {
                return true;
            }
            return true;
        }
        false
    }
}

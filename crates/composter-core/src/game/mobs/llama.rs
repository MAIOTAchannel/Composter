//! Llamas and trader llamas (`Llama`, `TraderLlama`, `LlamaSpit`, `LlamaFollowCaravanGoal`).
//!
//! * `Variant` (0 to 3) and `Strength` (`1 + nextInt(3)`, or `1 + nextInt(5)` for 4 % of the
//!   animals) are rolled at spawn and saved; a foal gets `nextInt(max(parents)) + 1` strength
//!   (+1 with 3 % chance) and the variant of a random parent.
//! * Feeding: wheat gives temper 3, ages a foal by 10 seconds and heals 2; a hay bale gives
//!   temper 6, ages by 90 seconds and heals 10, and a tamed adult goes into love. An untamed
//!   adult that is ridden is tamed with chance `temper / 30` and gains 5 temper otherwise.
//! * A tamed llama takes a carpet (`equipment.body`) and a chest (`ChestedHorse`; its items are
//!   edited in the mount screen). Both drop when it dies. Java gets `DATA_ID_CHEST` and
//!   `DATA_STRENGTH_ID`, Bedrock the chested flag and the current/max strength.
//! * `RangedAttackGoal(1.25, 40, 20)`: a llama hurt in the last 600 ticks, or an untamed llama
//!   that sees a wild wolf within 16 blocks, spits at it every 40 ticks from up to 20 blocks:
//!   `LlamaSpit` flies at 1.5 with an aim error of `14 - 4 * difficulty`, gravity 0.06, and does
//!   1 damage.
//! * `LlamaFollowCaravanGoal`: a free llama within 9 x 4 x 9 of a llama that is leashed (or at
//!   the end of a caravan that starts at a leashed llama) joins the line and follows its head at
//!   2.1 times speed, keeping 2 blocks away; it leaves the line when the head dies or the first
//!   llama is no longer leashed.
//!
//! * A llama is ridden with an empty hand and tames while it carries a player (`tick_ridden`).
//!   The inventory screen is `mount_screen`. A trader llama on the trader's lead (`leash` is the
//!   trader uuid) is not ridden, and whoever hurts the trader becomes the target of its llamas
//!   (`TraderLlamaDefendWanderingTraderGoal`). The carpet is shown as the body equipment.
//!
//! Not modelled: llamas do not walk around crazily when mounted.

use uuid::Uuid;

use super::super::Game;
use super::super::projectiles::Projectile;
use super::species::Walk;
use super::{Mob, distance_squared};
use crate::extension::{DamageCause, EntityRef};
use crate::session::{
    ExtraValue, Hand, ItemStack, MobPose, Position, ProjectileKind, Velocity,
};

pub(in crate::game) fn is_llama(name: &str) -> bool {
    matches!(name, "minecraft:llama" | "minecraft:trader_llama")
}

const MAX_TEMPER: i32 = 30;
const SPIT_INTERVAL: u64 = 40;
const SPIT_RANGE: f64 = 20.0;
const GRUDGE_TICKS: u64 = 600;

/// Working state of a llama (not saved).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct LlamaState {
    /// The llama in front in a caravan.
    pub head: Option<i32>,
    /// The llama behind.
    pub tail: Option<i32>,
    pub next_spit: u64,
    /// `LlamaHurtByTargetGoal`: the last thing that hurt it, and until when it is remembered.
    pub attacker: Option<Uuid>,
    pub grudge_until: u64,
}

impl Mob {
    pub(in crate::game) fn llama_strength(&self) -> i32 {
        self.common.extra.get_i32("Strength").unwrap_or(1).clamp(1, 5)
    }

    pub(in crate::game) fn has_chest(&self) -> bool {
        self.flag("ChestedHorse")
    }

    pub(in crate::game) fn leashed(&self) -> bool {
        self.common.extra.get("leash").is_some()
    }

    /// AbstractChestedHorse owns the chest bit. Only llamas also have strength.
    pub(in crate::game) fn pack_animal_pose(&self, pose: MobPose) -> MobPose {
        let chested = self.has_chest();
        let pose = pose
            .with_extra("AbstractChestedHorse", "DATA_ID_CHEST", ExtraValue::Bool(chested))
            .with_flag(36, chested);
        if is_llama(self.name) {
            pose.with_extra("Llama", "DATA_STRENGTH_ID", ExtraValue::Int(self.llama_strength()))
        } else {
            pose
        }
    }
}

impl Game {
    /// `Llama.finalizeSpawn`: a random variant and strength.
    pub(super) fn init_llama(&mut self, id: i32) {
        let (variant, strength) = self.mob_rng(id, |r| {
            let variant = r.below(4) as i32;
            let max = if r.next_f32() < 0.04 { 5 } else { 3 };
            (variant, 1 + r.below(max) as i32)
        });
        let extra = &mut self.mobs.get_mut(&id).unwrap().common.extra;
        extra.insert("Variant", variant);
        extra.insert("Strength", strength);
    }

    /// A foal's strength and variant (`Llama.getBreedOffspring`).
    pub(in crate::game) fn llama_birth(&mut self, foal: i32, a: i32, b: i32) {
        let stat = |g: &Game, id: i32, key: &str, default: i32| {
            g.mobs
                .get(&id)
                .and_then(|m| m.common.extra.get_i32(key))
                .unwrap_or(default)
        };
        let max = stat(self, a, "Strength", 1).max(stat(self, b, "Strength", 1)).max(1) as u32;
        let chosen_parent = if self.mob_rng(foal, |r| r.below(2)) == 0 { a } else { b };
        let variant = stat(self, chosen_parent, "Variant", 0);
        let strength = self.mob_rng(foal, |r| {
            let base = 1 + r.below(max) as i32;
            base + i32::from(r.next_f32() < 0.03)
        });
        if let Some(m) = self.mobs.get_mut(&foal) {
            m.common.extra.insert("Strength", strength.clamp(1, 5));
            m.common.extra.insert("Variant", variant);
        }
    }

    /// A player clicks a llama. True when the click was used.
    pub(in crate::game) fn interact_llama(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
        held: Option<&'static str>,
    ) -> bool {
        let baby = self.mobs[&target].baby_ticks > 0;
        let tamed = self.mobs[&target].tamed();
        if let Some(item) = held {
            let (heal, age, temper) = match item {
                "minecraft:wheat" => (2.0, 10, 3),
                "minecraft:hay_block" => (10.0, 90, 6),
                _ => (0.0, 0, 0),
            };
            if temper > 0 {
                let m = &self.mobs[&target];
                let mut used = false;
                if m.health < m.attributes.health {
                    self.mob_heal(target, heal);
                    used = true;
                }
                let m = self.mobs.get_mut(&target).unwrap();
                if baby {
                    m.baby_ticks = m.baby_ticks.saturating_sub(age * 20);
                    used = true;
                }
                if !tamed && !baby && m.temper() < MAX_TEMPER {
                    let next = (m.temper() + temper).min(MAX_TEMPER);
                    m.common.extra.insert("Temper", next);
                    used = true;
                }
                let can_breed = tamed && !baby && m.love_ticks == 0 && m.breed_cooldown == 0;
                if can_breed && item == "minecraft:hay_block" {
                    return self.feed_wild_animal(i, target, hand) || used;
                }
                if used {
                    self.consume_hand_item(i, hand);
                }
                return used;
            }
        }
        if baby {
            return false;
        }
        if held.is_some() && !tamed {
            return true; // `makeMad`: a wild llama is not tamed with other items
        }
        let at = self.mobs[&target].position;
        match held {
            Some("minecraft:chest") if !self.mobs[&target].has_chest() => {
                self.consume_hand_item(i, hand);
                self.mobs.get_mut(&target).unwrap().set_flag("ChestedHorse", true);
                self.world_sound("entity.llama.chest", at, 1.0, 1.0);
                true
            }
            Some(item) if item.ends_with("_carpet") && !self.mobs[&target].has_equip("body") => {
                self.consume_hand_item(i, hand);
                self.mobs.get_mut(&target).unwrap().equip("body", item);
                self.world_sound("entity.horse.armor", at, 0.5, 1.0);
                true
            }
            // `AbstractHorse.doPlayerRide`: the llama is ridden (and tames while it carries
            // a player, `RunAroundLikeCrazyGoal`). A trader llama on the trader's lead is not.
            _ => {
                if self.mobs[&target].name == "minecraft:trader_llama" && self.leashed_to_trader(target) {
                    return false;
                }
                let rider = self.players[i].entity_id;
                if self.mount_entity(rider, target) {
                    self.players[i].sneaking = false;
                    return true;
                }
                false
            }
        }
    }
    /// Whether llama id is on the lead of a wandering trader.
    pub(in crate::game) fn leashed_to_trader(&self, id: i32) -> bool {
        let Some(super::pets::Holder::Player(uuid)) = self.mobs[&id].holder() else {
            return false;
        };
        self.mobs
            .values()
            .any(|m| m.uuid == uuid && m.name == "minecraft:wandering_trader" && m.alive())
    }

    /// TraderLlamaDefendWanderingTraderGoal: whoever hurts the wandering trader becomes the
    /// target of the trader llamas on its lead.
    pub(in crate::game) fn trader_hurt(&mut self, trader: i32) {
        let (Some(attacker), Some(uuid)) =
            (self.mob_attacker, self.mobs.get(&trader).map(|m| m.uuid))
        else {
            return;
        };
        let until = self.ticks + GRUDGE_TICKS;
        for m in self.mobs.values_mut() {
            if m.name == "minecraft:trader_llama"
                && m.alive()
                && m.holder() == Some(super::pets::Holder::Player(uuid))
            {
                m.beh.fauna.llama.attacker = Some(attacker);
                m.beh.fauna.llama.grudge_until = until;
            }
        }
    }

    /// `LlamaHurtByTargetGoal`: the attacker is remembered for the spit.
    pub(in crate::game) fn llama_hurt(&mut self, id: i32) {
        let Some(attacker) = self.mob_attacker else {
            return;
        };
        let until = self.ticks + GRUDGE_TICKS;
        let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.llama;
        s.attacker = Some(attacker);
        s.grudge_until = until;
    }

    /// The target of the spit: whoever hurt the llama lately, or a wild wolf. Its position,
    /// height and squared distance.
    fn llama_target(&mut self, id: i32) -> Option<(Position, f64, f64)> {
        let m = &self.mobs[&id];
        if m.baby_ticks > 0 {
            return None;
        }
        let position = m.position;
        let s = &m.beh.fauna.llama;
        if s.grudge_until > self.ticks
            && let Some(uuid) = s.attacker
        {
            if let Some(p) = self.players.iter().find(|p| p.profile.uuid == uuid)
                && p.loaded
                && !p.closing
                && !p.dead
                && p.game_mode != crate::session::GameMode::Creative
            {
                return Some((p.position, 1.8, distance_squared(position, p.position)));
            }
            if let Some(o) = self.mobs.values().find(|o| o.uuid == uuid && o.alive()) {
                return Some((o.position, o.height, distance_squared(position, o.position)));
            }
        }
        if !m.tamed() {
            let wolf = self
                .nearby_mobs(id, 16.0, |o| o.name == "minecraft:wolf" && !o.tamed())
                .into_iter()
                .next();
            if let Some((foe, d)) = wolf
                && let Some(w) = self.mobs.get(&foe.id)
            {
                return Some((w.position, w.height, d));
            }
        }
        None
    }

    /// `Llama.performRangedAttack`: spits at `at`.
    fn llama_spit(&mut self, id: i32, at: Position, height: f64) {
        let m = &self.mobs[&id];
        let yaw = f64::from(m.rotation.yaw).to_radians();
        let from = Position {
            x: m.position.x - (m.width + 1.0) * 0.5 * yaw.sin(),
            y: m.position.y + m.height * 0.9 - 0.1,
            z: m.position.z + (m.width + 1.0) * 0.5 * yaw.cos(),
        };
        let (dx, dz) = (at.x - m.position.x, at.z - m.position.z);
        let dy = at.y + height * 0.333_333_33 - from.y + dx.hypot(dz) * 0.2;
        let length = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0e-6);
        let spread = 0.0075 * f64::from(14 - self.difficulty_id() * 4);
        let owner_pos = m.position;
        // A triangular noise stands in for the gaussian of `Projectile.shoot`.
        let noise = self.mob_rng(id, |r| {
            let mut n = || (r.next_f64() + r.next_f64() - 1.0) * spread;
            [n(), n(), n()]
        });
        let velocity = Velocity {
            x: dx / length * 1.5 + noise[0],
            y: dy / length * 1.5 + noise[1],
            z: dz / length * 1.5 + noise[2],
        };
        let uuid = self.rng.uuid();
        let projectile = Projectile {
            uuid,
            owner: id,
            kind: ProjectileKind::LlamaSpit,
            stack: ItemStack::new(composter_data::items::id("minecraft:snowball").unwrap_or(0), 1),
            position: from,
            velocity,
            synced: crate::game::EntityState {
                position: from,
                rotation: Default::default(),
                on_ground: false,
            },
            rotation: Default::default(),
            shot: None,
            created: self.birth_tick(),
            left_owner: true,
            common: Default::default(),
            firework: None,
            eye: None,
            fishing: None,
        };
        let pid = self.alloc_entity_id();
        self.projectiles.insert(pid, projectile);
        self.world_sound("entity.llama.spit", owner_pos, 1.0, 1.0);
    }

    /// `LlamaSpit.onHitEntity`: one point of damage.
    pub(in crate::game) fn llama_spit_hit(&mut self, p: &Projectile, entity: Option<EntityRef>) {
        match entity {
            Some(EntityRef::Player(uuid)) => {
                if let Some(i) = self.players.iter().position(|q| q.profile.uuid == uuid) {
                    let attacker = self.mobs.get(&p.owner).map_or(uuid, |m| m.uuid);
                    self.damage_player_from(
                        i,
                        DamageCause::Attack { attacker },
                        1.0,
                        Some(p.position),
                        false,
                    );
                }
            }
            Some(EntityRef::Entity(id)) => {
                self.hurt_mob_from(p.owner, id, p.position, 1.0);
            }
            None => {}
        }
    }

    // ---- the caravan ----

    fn caravan_leashed_head(&self, id: i32, depth: u32) -> bool {
        if depth > 8 {
            return false;
        }
        let Some(head) = self.mobs[&id].beh.fauna.llama.head else {
            return false;
        };
        self.mobs.get(&head).is_some_and(Mob::leashed) || self.caravan_leashed_head(head, depth + 1)
    }

    fn leave_caravan(&mut self, id: i32) {
        let head = self.mobs.get_mut(&id).unwrap().beh.fauna.llama.head.take();
        if let Some(h) = head.and_then(|h| self.mobs.get_mut(&h)) {
            h.beh.fauna.llama.tail = None;
        }
    }

    /// `LlamaFollowCaravanGoal`. True when the llama spent the tick in a caravan.
    fn llama_caravan(&mut self, id: i32) -> bool {
        let (leashed, head) = {
            let m = &self.mobs[&id];
            (m.leashed(), m.beh.fauna.llama.head)
        };
        let Some(head) = head else {
            if leashed || !(self.ticks + id as u64).is_multiple_of(10) {
                return false;
            }
            return self.join_caravan(id);
        };
        let alive = self.mobs.get(&head).is_some_and(Mob::alive);
        if !alive || !self.caravan_leashed_head(id, 0) {
            self.leave_caravan(id);
            return false;
        }
        let (position, at) = (self.mobs[&id].position, self.mobs[&head].position);
        let gap = distance_squared(position, at).sqrt();
        if gap > 26.0 {
            self.leave_caravan(id);
            return false;
        }
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * 2.1;
        let heading = (gap > 2.0).then(|| (at.z - position.z).atan2(at.x - position.x));
        self.walk(
            id,
            Walk {
                heading,
                speed: if heading.is_some() { speed } else { 0.0 },
                swim_to: None,
                climber: false,
                hop: false,
            },
        );
        true
    }

    /// `LlamaFollowCaravanGoal.canUse`: finds the llama to follow.
    fn join_caravan(&mut self, id: i32) -> bool {
        let position = self.mobs[&id].position;
        let mut in_line: Option<(i32, f64)> = None;
        let mut leashed: Option<(i32, f64)> = None;
        for (&o, m) in &self.mobs {
            if o == id
                || !m.alive()
                || !is_llama(m.name)
                || (m.position.x - position.x).abs() > 9.0
                || (m.position.z - position.z).abs() > 9.0
                || (m.position.y - position.y).abs() > 4.0
                || m.beh.fauna.llama.tail.is_some()
            {
                continue;
            }
            let d = distance_squared(position, m.position);
            let slot = if m.beh.fauna.llama.head.is_some() {
                &mut in_line
            } else if m.leashed() {
                &mut leashed
            } else {
                continue;
            };
            if slot.is_none_or(|(_, best)| d <= best) {
                *slot = Some((o, d));
            }
        }
        let Some((front, d)) = in_line.or(leashed) else {
            return false;
        };
        if d < 4.0 {
            return false;
        }
        if !self.mobs[&front].leashed() && !self.caravan_leashed_head(front, 0) {
            return false;
        }
        self.mobs.get_mut(&id).unwrap().beh.fauna.llama.head = Some(front);
        self.mobs.get_mut(&front).unwrap().beh.fauna.llama.tail = Some(id);
        true
    }

    /// The llama behaviour of one tick. True when the tick is used up.
    pub(super) fn tick_llama(&mut self, id: i32) -> bool {
        if self.rides.is_ridden(id) || self.llama_caravan(id) {
            return true;
        }
        let Some((at, height, d2)) = self.llama_target(id) else {
            return false;
        };
        let position = self.mobs[&id].position;
        let sees = self.clear_line(
            [position.x, position.y + 1.4, position.z],
            [at.x, at.y + 1.0, at.z],
        );
        let stand = Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false };
        if d2.sqrt() > SPIT_RANGE || !sees {
            let (heading, _) = self.steer_heading(id, at, 1.25, true);
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * 1.25;
            self.walk(id, Walk { heading: Some(heading), speed, ..stand });
            return true;
        }
        self.face(id, at);
        self.walk(id, stand);
        if self.ticks >= self.mobs[&id].beh.fauna.llama.next_spit {
            self.mobs.get_mut(&id).unwrap().beh.fauna.llama.next_spit = self.ticks + SPIT_INTERVAL;
            self.llama_spit(id, at, height);
        }
        true
    }
}

//! The armadillo (`Armadillo`, `ArmadilloAi`): rolling up, scutes and brushing.
//!
//! * `ArmadilloState` idle (0), rolling (1, 10 ticks), scared (2) and unrolling (3, 30 ticks) is
//!   saved as `state` (a name) and synced as `ARMADILLO_STATE` (Bedrock: the rolling flag).
//! * The scare detector looks every 80 ticks at everything within 7 x 2 x 7 blocks of the
//!   armadillo: undead, its last attacker, and players that sprint or ride. A hit keeps
//!   `DANGER_DETECTED_RECENTLY` for 80 ticks. An idle armadillo on the ground and out of liquid
//!   rolls up; it is scared once the 10 ticks of rolling are over, starts unrolling when less
//!   than 30 ticks of danger are left and is idle again when the danger is gone. A scared
//!   armadillo peeks (entity event 64) every 50 to 450 ticks while danger is around.
//! * Being hurt by a living thing starts the danger as well and rolls it up. Damage taken while
//!   scared is `(damage - 1) / 2` (`hurtServer`, applied in `hurt_mob`).
//! * A scared armadillo does not move, cannot fall in love and refuses food.
//! * An adult drops a scute (`gameplay/armadillo_shed`) every 6000 to 12000 ticks
//!   (`scute_time` in the save). A brush on an adult yields `brush/armadillo` and costs 16
//!   durability points.
//!
//! Not modelled: panic after a hit (it rolls up instead), the head clamp.

use super::super::Game;
use super::species::Walk;
use crate::session::{EntityStatus, Hand};

pub(in crate::game) const NAME: &str = "minecraft:armadillo";

const IDLE: u8 = 0;
const ROLLING: u8 = 1;
const SCARED: u8 = 2;
const UNROLLING: u8 = 3;
const ROLLING_TICKS: u64 = 10;
const UNROLLING_TICKS: u64 = 30;
const DANGER_TICKS: u64 = 80;
const SCUTE_TICKS: u32 = 6000;

fn state_name(state: u8) -> &'static str {
    match state {
        ROLLING => "rolling",
        SCARED => "scared",
        UNROLLING => "unrolling",
        _ => "idle",
    }
}

impl super::Mob {
    pub(in crate::game) fn armadillo_state_id(&self) -> u8 {
        match self.common.extra.get_str("state") {
            Some("rolling") => ROLLING,
            Some("scared") => SCARED,
            Some("unrolling") => UNROLLING,
            _ => IDLE,
        }
    }

    /// `Armadillo.isScared`: any state but idle.
    pub(in crate::game) fn armadillo_scared(&self) -> bool {
        self.name == NAME && self.armadillo_state_id() != IDLE
    }
}

impl Game {
    /// `Armadillo` constructor: the first scute comes in 5 to 10 minutes.
    pub(super) fn init_armadillo(&mut self, id: i32) {
        let time = self.mob_rng(id, |rng| rng.below(SCUTE_TICKS)) + SCUTE_TICKS;
        self.mobs
            .get_mut(&id)
            .unwrap()
            .common
            .extra
            .insert("scute_time", time as i32);
    }

    fn armadillo_switch(&mut self, id: i32, state: u8) {
        let ticks = self.ticks;
        let m = self.mobs.get_mut(&id).unwrap();
        m.common.extra.insert("state", state_name(state));
        m.beh.fauna.state_since = ticks;
    }

    /// `Armadillo.canStayRolledUp`: not in a liquid, leashed or ridden.
    fn armadillo_can_roll(&self, id: i32) -> bool {
        let m = &self.mobs[&id];
        let wet = self
            .state_at(super::species::floor_pos(m.position, 0.1))
            .is_some_and(|s| composter_data::blocks::fluid(s).is_some());
        !wet && !self.rides.is_ridden(id) && self.rides.vehicle(id).is_none()
    }

    fn armadillo_roll_up(&mut self, id: i32) {
        if self.mobs[&id].armadillo_scared() {
            return;
        }
        let position = {
            let m = self.mobs.get_mut(&id).unwrap();
            // `stopInPlace`, `resetLove`.
            m.velocity.x = 0.0;
            m.velocity.z = 0.0;
            m.love_ticks = 0;
            m.breed_progress = 0;
            m.position
        };
        self.world_sound("entity.armadillo.roll", position, 1.0, 1.0);
        self.armadillo_switch(id, ROLLING);
    }

    /// `Armadillo.rollOut`: a rolled up armadillo is idle again at once.
    pub(in crate::game) fn armadillo_roll_out(&mut self, id: i32) {
        if !self.mobs[&id].armadillo_scared() {
            return;
        }
        let position = self.mobs[&id].position;
        self.world_sound("entity.armadillo.unroll_finish", position, 1.0, 1.0);
        self.mobs.get_mut(&id).unwrap().beh.fauna.danger_until = 0;
        self.armadillo_switch(id, IDLE);
    }

    /// `Armadillo.actuallyHurt`: a living attacker means danger for 80 ticks and a roll up.
    pub(in crate::game) fn armadillo_hurt(&mut self, id: i32) {
        let Some(attacker) = self.mob_attacker else {
            return;
        };
        let m = self.mobs.get_mut(&id).unwrap();
        m.beh.fauna.danger_until = self.ticks + DANGER_TICKS;
        m.beh.fauna.attacker = Some(attacker);
        if self.armadillo_can_roll(id) {
            self.armadillo_roll_up(id);
        }
    }

    /// `Armadillo.isScaredBy` for every living thing near this armadillo.
    fn armadillo_scare_scan(&self, id: i32) -> bool {
        let m = &self.mobs[&id];
        let zone = m.bbox().inflate(7.0, 2.0, 7.0);
        let attacker = m.beh.fauna.attacker;
        let player_scares = self.players.iter().any(|p| {
            if !p.loaded || p.closing || p.game_mode == crate::session::GameMode::Spectator {
                return false;
            }
            let body = crate::game::phys::Bx {
                min: [p.position.x - 0.3, p.position.y, p.position.z - 0.3],
                max: [p.position.x + 0.3, p.position.y + 1.8, p.position.z + 0.3],
            };
            zone.intersects(&body)
                && (attacker == Some(p.profile.uuid)
                    || p.sprinting
                    || self.rides.vehicle(p.entity_id).is_some())
        });
        player_scares
            || self.mobs.iter().any(|(&other, o)| {
                other != id
                    && o.health > 0.0
                    && zone.intersects(&o.bbox())
                    && (super::super::effects::is_undead(o.name) || attacker == Some(o.uuid))
            })
    }

    pub(super) fn tick_armadillo(&mut self, id: i32) -> bool {
        let ticks = self.ticks;
        // The scute.
        let (baby, time) = {
            let m = self.mobs.get_mut(&id).unwrap();
            let time = m.common.extra.get_i32("scute_time").unwrap_or(SCUTE_TICKS as i32) - 1;
            m.common.extra.insert("scute_time", time);
            (m.baby_ticks > 0, time)
        };
        if time <= 0 {
            let position = self.mobs[&id].position;
            if !baby && self.drop_loot_table_from(Some(id), "gameplay/armadillo_shed", position) {
                self.world_sound("entity.armadillo.scute_drop", position, 1.0, 1.0);
            }
            self.init_armadillo(id);
        }
        // The scare detector.
        if (ticks + id as u64).is_multiple_of(DANGER_TICKS) && self.armadillo_scare_scan(id) {
            self.mobs.get_mut(&id).unwrap().beh.fauna.danger_until = ticks + DANGER_TICKS;
        }
        let (state, since, danger_until, on_ground, position) = {
            let m = &self.mobs[&id];
            (
                m.armadillo_state_id(),
                m.beh.fauna.state_since,
                m.beh.fauna.danger_until,
                m.on_ground,
                m.position,
            )
        };
        let remaining = danger_until.saturating_sub(ticks);
        match state {
            IDLE => {
                if remaining > 0 && on_ground && self.armadillo_can_roll(id) {
                    self.armadillo_roll_up(id);
                }
            }
            ROLLING => {
                if ticks.saturating_sub(since) > ROLLING_TICKS {
                    self.armadillo_switch(id, SCARED);
                    if on_ground {
                        self.world_sound("entity.armadillo.land", position, 1.0, 1.0);
                    }
                }
            }
            SCARED => {
                let next = self.mobs[&id].beh.fauna.next_peek;
                if ticks >= next {
                    if on_ground && remaining > 75 {
                        self.mob_status(id, EntityStatus::Event(64));
                        self.world_sound("entity.armadillo.peek", position, 1.0, 1.0);
                    }
                    let wait = 50 + 100 + self.mob_rng(id, |rng| rng.below(301)) as u64;
                    self.mobs.get_mut(&id).unwrap().beh.fauna.next_peek = ticks + wait;
                }
                if remaining < UNROLLING_TICKS {
                    self.world_sound("entity.armadillo.unroll_start", position, 1.0, 1.0);
                    self.armadillo_switch(id, UNROLLING);
                }
            }
            _ => {
                if remaining > UNROLLING_TICKS {
                    self.armadillo_switch(id, SCARED);
                } else if remaining == 0 {
                    self.world_sound("entity.armadillo.unroll_finish", position, 1.0, 1.0);
                    self.armadillo_switch(id, IDLE);
                }
            }
        }
        if self.mobs[&id].armadillo_scared() {
            // A rolled up armadillo only falls and slides.
            self.walk(
                id,
                Walk {
                    heading: None,
                    speed: 0.0,
                    swim_to: None,
                    climber: false,
                    hop: false,
                },
            );
            return true;
        }
        false
    }

    /// A brush on an armadillo (`Armadillo.brushOffScute`). True when a scute was brushed off.
    pub(in crate::game) fn brush_armadillo(&mut self, i: usize, target: i32, hand: Hand) -> bool {
        let m = &self.mobs[&target];
        if m.baby_ticks > 0 {
            return false;
        }
        let position = m.position;
        self.drop_loot_table_from(Some(target), "brush/armadillo", position);
        self.world_sound("entity.armadillo.brush", position, 1.0, 1.0);
        self.wear_hand_by(i, hand, 16);
        true
    }
}

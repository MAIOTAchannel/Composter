//! The panda's state flags and idle goals (`Panda.tick`, `PandaSitGoal`, `PandaLieOnBackGoal`, `PandaSneezeGoal`,
//! `PandaRollGoal`, `PandaBreedGoal`, `getBreedOffspring`, `mobInteract`). The genes are in `panda.rs`.
//!
//! The synched flags (`DATA_ID_FLAGS`: 2 sneezing, 4 rolling, 8 sitting, 16 on the back) and the three counters are
//! sent to Java clients. While `!canPerformAction` (on the back, scared, eating, rolling, sitting) the `MoveControl`
//! does nothing, so the rest of the panda's AI is skipped. Goals are checked with a chance of `1/n` per tick for
//! `nextInt(reducedTickDelay(n))` every second tick, as elsewhere in this server.
//!
//! * `PandaSitGoal` (7): an adult that holds food, or sees `#panda_eats_from_ground` items within 6 blocks, walks to
//!   the item (1.2), picks it up (`Mob.aiStep`, whole stack, mob griefing) and sits; it eats when sitting with
//!   1/80 per tick, counting `EAT_COUNTER`, and an item from the ground is gone after 100+ ticks. The goal ends
//!   by chance (1/2000 per tick, 1/600 unless lazy): a held item drops and a wait of 10 to 160 seconds (10 to 60
//!   when lazy) follows.
//! * `PandaLieOnBackGoal` (8, lazy only, 1/400), `PandaSneezeGoal` (8, babies: 1/6000, weak ones 1/500; 20 ticks, then
//!   adults near jump and `gameplay/panda_sneeze` drops), `PandaRollGoal` (12, babies and playful pandas on the
//!   ground: at once when the next step is a drop, else 1/500, playful 1/60; 32 ticks with hops at 7, 15 and 23).
//! * Feeding: bamboo to a baby ages it; to an adult that can fall in love it starts love mode; otherwise the adult sits
//!   and eats it (`mobInteract`), dropping what it held. Fed while it is after someone, it sets `gotBamboo` and forgets
//!   the target. A panda on its back gets up when any item is used on it; a scared one ignores the player.
//! * Breeding: `PandaBreedGoal` needs bamboo within 7 blocks (a spiral over y 0 to 2 above the panda); without it
//!   the panda is unhappy (`UNHAPPY_COUNTER` 32, sounds at 29 and 14, retry after 600 ticks). The baby's genes are
//!   `setGeneFromParents` (one gene of each parent, 1/32 mutation each).

use super::panda::Gene;
use super::species::{Walk, dist2, floor_pos, is_water};
use crate::game::Game;
use crate::session::{ExtraValue, MobPose, Position};

/// Transient state of a panda (`Panda`'s synched data and the goals' fields; none of it is saved).
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct PandaState {
    pub sitting: bool,
    pub on_back: bool,
    pub rolling: bool,
    pub sneezing: bool,
    /// `Panda.gotBamboo`: fed bamboo while it was after someone.
    pub got_bamboo: bool,
    pub eat_counter: i32,
    pub sneeze_counter: i32,
    pub unhappy_counter: i32,
    pub roll_counter: i32,
    pub roll_delta: [f64; 2],
    /// `PandaSitGoal` is running, and the item entity it walks to.
    pub sit_goal: bool,
    pub sit_item: Option<i32>,
    pub back_goal: bool,
    /// `PandaSitGoal.cooldown`, `PandaLieOnBackGoal.cooldown`, `PandaBreedGoal.unhappyCooldown` (tick numbers).
    pub sit_cooldown: u64,
    pub back_cooldown: u64,
    pub unhappy_cooldown: u64,
}

impl Game {
    fn panda_in_water(&self, id: i32) -> bool {
        self.mobs.get(&id).is_some_and(|m| self.state_at(floor_pos(m.position, 0.1)).is_some_and(is_water))
    }

    /// `Panda.canPerformAction`.
    pub(in crate::game) fn panda_can_act(&self, id: i32) -> bool {
        self.mobs.get(&id).is_some_and(|m| {
            let s = &m.beh.fauna.panda;
            !s.on_back && !s.rolling && s.eat_counter <= 0
        }) && !self.panda_scared(id)
            && !self.panda_sitting(id)
    }

    /// `getBreedOffspring`: `setGeneFromParents(parent1, parent2)` and `setAttributes` for the baby `foal`.
    pub(in crate::game) fn panda_birth(&mut self, foal: i32, a: i32, b: i32) {
        let read = |g: &Game, id: i32| -> (Gene, Gene) {
            g.mobs.get(&id).map_or((Gene::Normal, Gene::Normal), |m| m.panda_genes())
        };
        let (pa, pb) = (read(self, a), read(self, b));
        let pick = |g: &mut Game, parent: (Gene, Gene)| {
            if g.mob_rng(foal, |r| r.below(2)) == 0 { parent.0 } else { parent.1 }
        };
        let (mut main, mut hidden) = if self.mob_rng(foal, |r| r.below(2)) == 0 {
            let m = pick(self, pa);
            (m, pick(self, pb))
        } else {
            let m = pick(self, pb);
            (m, pick(self, pa))
        };
        if self.mob_rng(foal, |r| r.below(32)) == 0 {
            main = Gene::random(self.mob_rng(foal, |r| r.below(16)));
        }
        if self.mob_rng(foal, |r| r.below(32)) == 0 {
            hidden = Gene::random(self.mob_rng(foal, |r| r.below(16)));
        }
        let m = self.mobs.get_mut(&foal).unwrap();
        m.set_panda_genes(main, hidden);
        // A new baby has the base attributes; `setAttributes` then changes them for its genes.
        m.attributes.health = 20.0;
        m.attributes.speed = 0.15;
        self.panda_set_attributes(foal);
    }

    /// `PandaBreedGoal.canUse` beyond `BreedGoal.canUse`: not while unhappy, and bamboo has to be near.
    pub(in crate::game) fn panda_breed_ok(&mut self, id: i32) -> bool {
        let now = self.ticks;
        if self.mobs[&id].beh.fauna.panda.unhappy_counter != 0 {
            return false;
        }
        if self.panda_can_find_bamboo(id) {
            return true;
        }
        let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.panda;
        if s.unhappy_cooldown <= now {
            s.unhappy_counter = 32;
            s.unhappy_cooldown = now + 600;
        }
        false
    }

    /// `PandaBreedGoal.canFindBamboo`.
    fn panda_can_find_bamboo(&self, id: i32) -> bool {
        let here = floor_pos(self.mobs[&id].position, 0.0);
        (0..3).any(|dy| {
            (-7..=7).any(|dx| {
                (-7..=7).any(|dz| {
                    self.state_at(composter_world::BlockPos::new(here.x + dx, here.y + dy, here.z + dz))
                        .is_some_and(|s| composter_data::blocks::name(s) == Some("minecraft:bamboo"))
                })
            })
        })
    }

    /// An item entity a panda eats from the ground (`canPickUpAndEat`), nearest first.
    fn panda_ground_items(&self, position: Position, reach: f64) -> Vec<(i32, Position)> {
        let mut found: Vec<_> = self
            .items
            .values()
            .filter(|it| {
                it.pickup_delay == 0
                    && composter_data::tags::item_has_tag(it.stack.item, "minecraft:panda_eats_from_ground")
                    && (it.position.x - position.x).abs() <= reach
                    && (it.position.y - position.y).abs() <= reach
                    && (it.position.z - position.z).abs() <= reach
            })
            .map(|it| (it.id, it.position))
            .collect();
        found.sort_by(|a, b| dist2(position, a.1).total_cmp(&dist2(position, b.1)));
        found
    }

    /// `Panda.tick` and the loot pickup. True when the panda cannot act this tick (its `MoveControl` does nothing, so
    /// no other goal moves it); only gravity or its roll moves it then.
    pub(in crate::game) fn tick_panda(&mut self, id: i32) -> bool {
        let now = self.ticks;
        let position = self.mobs[&id].position;
        let worried = self.mobs[&id].panda_worried();
        let in_water = self.panda_in_water(id);
        let thunder = self.thundering_here();
        let has_target = self.mobs[&id].ai.provoked_until > now;
        {
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.panda;
            if worried {
                if thunder && !in_water {
                    s.sitting = true;
                    s.eat_counter = 0;
                } else if s.eat_counter <= 0 {
                    s.sitting = false;
                }
            }
            if !has_target {
                s.got_bamboo = false;
            }
        }
        let unhappy = self.mobs[&id].beh.fauna.panda.unhappy_counter;
        if unhappy > 0 {
            if unhappy == 29 || unhappy == 14 {
                self.world_sound("minecraft:entity.panda.cant_breed", position, 1.0, 1.0);
            }
            self.mobs.get_mut(&id).unwrap().beh.fauna.panda.unhappy_counter -= 1;
        }
        if self.mobs[&id].beh.fauna.panda.sneezing {
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.panda;
            s.sneeze_counter += 1;
            let counter = s.sneeze_counter;
            if counter > 20 {
                s.sneezing = false;
                s.sneeze_counter = 0;
                self.panda_after_sneeze(id);
            } else if counter == 1 {
                self.world_sound("minecraft:entity.panda.pre_sneeze", position, 1.0, 1.0);
            }
        }
        if self.mobs[&id].beh.fauna.panda.rolling {
            self.panda_roll(id);
        } else {
            self.mobs.get_mut(&id).unwrap().beh.fauna.panda.roll_counter = 0;
        }
        self.panda_eat(id);
        self.panda_pick_up(id);
        if self.panda_can_act(id) {
            return false;
        }
        self.walk(id, Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false });
        true
    }

    /// `Panda.handleRoll`.
    fn panda_roll(&mut self, id: i32) {
        let m = self.mobs.get_mut(&id).unwrap();
        m.beh.fauna.panda.roll_counter += 1;
        let counter = m.beh.fauna.panda.roll_counter;
        if counter > 32 {
            m.beh.fauna.panda.rolling = false;
            return;
        }
        if counter == 1 {
            let angle = f64::from(m.rotation.yaw * (std::f32::consts::PI / 180.0));
            let multiplier = if m.baby_ticks > 0 { f64::from(0.1_f32) } else { f64::from(0.2_f32) };
            let delta = [m.velocity.x + -angle.sin() * multiplier, m.velocity.z + angle.cos() * multiplier];
            m.beh.fauna.panda.roll_delta = delta;
            m.velocity.x = delta[0];
            m.velocity.z = delta[1];
            m.velocity.y = 0.27;
        } else if counter != 7 && counter != 15 && counter != 23 {
            let delta = m.beh.fauna.panda.roll_delta;
            m.velocity.x = delta[0];
            m.velocity.z = delta[1];
        } else {
            m.velocity.x = 0.0;
            m.velocity.z = 0.0;
            if m.on_ground {
                m.velocity.y = 0.27;
            }
        }
    }

    /// `Panda.afterSneeze`: the sound, the adults near jump and a gift (`gameplay/panda_sneeze`) drops.
    fn panda_after_sneeze(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        self.world_sound("minecraft:entity.panda.sneeze", position, 1.0, 1.0);
        let near: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| {
                m.name == "minecraft:panda"
                    && m.alive()
                    && m.baby_ticks == 0
                    && m.on_ground
                    && (m.position.x - position.x).abs() <= 10.5
                    && (m.position.y - position.y).abs() <= 10.5
                    && (m.position.z - position.z).abs() <= 10.5
            })
            .map(|(&i, _)| i)
            .collect();
        for other in near {
            if !self.panda_in_water(other) && self.panda_can_act(other) {
                self.mobs.get_mut(&other).unwrap().velocity.y = 0.42;
            }
        }
        if self.rule(composter_world::gamerules::Rule::MobDrops) {
            self.drop_loot_table_from(Some(id), "gameplay/panda_sneeze", position);
        }
    }

    /// `Panda.handleEating`.
    fn panda_eat(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        let scared = self.panda_scared(id);
        let sitting = self.panda_sitting(id);
        let held = self.mobs[&id].equipment("mainhand").map(str::to_owned);
        let roll80 = self.mob_rng(id, |r| r.below(80)) == 1;
        let eating = self.mobs[&id].beh.fauna.panda.eat_counter > 0;
        {
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.panda;
            if !eating && sitting && !scared && held.is_some() && roll80 {
                s.eat_counter = 1;
            } else if held.is_none() || !sitting {
                s.eat_counter = 0;
            }
        }
        let counter = self.mobs[&id].beh.fauna.panda.eat_counter;
        if counter <= 0 {
            return;
        }
        if counter % 5 == 0 {
            let volume = 0.5 + 0.5 * self.mob_rng(id, |r| r.below(2)) as f32;
            let pitch = (self.mob_rng(id, |r| r.next_f32()) - self.mob_rng(id, |r| r.next_f32())) * 0.2 + 1.0;
            self.world_sound("minecraft:entity.panda.eat", position, volume, pitch);
        }
        if counter > 80 && self.mob_rng(id, |r| r.below(20)) == 1 {
            let from_ground = held
                .as_deref()
                .and_then(composter_data::items::id)
                .is_some_and(|item| composter_data::tags::item_has_tag(item, "minecraft:panda_eats_from_ground"));
            let m = self.mobs.get_mut(&id).unwrap();
            if counter > 100 && from_ground {
                m.clear_equipment("mainhand");
                m.beh.fauna.panda.sitting = false;
            }
            m.beh.fauna.panda.eat_counter = 0;
            return;
        }
        self.mobs.get_mut(&id).unwrap().beh.fauna.panda.eat_counter += 1;
    }

    /// `Mob.aiStep` loot pickup for an adult panda: a food item from the ground (mob griefing).
    fn panda_pick_up(&mut self, id: i32) {
        let m = &self.mobs[&id];
        if m.baby_ticks > 0 || m.equipment("mainhand").is_some() || !self.rule(composter_world::gamerules::Rule::MobGriefing) {
            return;
        }
        let position = m.position;
        let near = self
            .panda_ground_items(position, 1.5)
            .into_iter()
            .find(|(_, at)| (at.x - position.x).abs() <= 1.3 && (at.z - position.z).abs() <= 1.3 && (at.y - position.y).abs() <= 1.0);
        let Some((iid, _)) = near else {
            return;
        };
        let Some(name) = self.items.get(&iid).and_then(|it| composter_data::items::name(it.stack.item)) else {
            return;
        };
        for p in &mut self.players {
            if p.visible.contains(&iid) {
                p.send(crate::session::ViewUpdate::ItemPickup { item: iid, collector: id, count: 1 });
            }
        }
        self.items.remove(&iid);
        self.mobs.get_mut(&id).unwrap().set_equipment("mainhand", name);
    }

    /// `Panda.tryToSit`.
    fn panda_try_to_sit(&mut self, id: i32) {
        if !self.panda_in_water(id) {
            self.mobs.get_mut(&id).unwrap().beh.fauna.panda.sitting = true;
        }
    }

    /// The idle goals: `PandaSitGoal` (7), `PandaLieOnBackGoal` and `PandaSneezeGoal` (8) and `PandaRollGoal` (12).
    /// True when a goal moved the panda this tick.
    pub(in crate::game) fn tick_panda_goals(&mut self, id: i32) -> bool {
        let now = self.ticks;
        let (baby, lazy, playful, weak) = {
            let m = &self.mobs[&id];
            let v = m.panda_variant();
            (m.baby_ticks > 0, v == Gene::Lazy, v == Gene::Playful, v == Gene::Weak)
        };
        let in_water = self.panda_in_water(id);
        let held = self.mobs[&id].equipment("mainhand").is_some();
        let mut moved = false;
        // `PandaSitGoal`.
        if self.mobs[&id].beh.fauna.panda.sit_goal {
            let keep = !in_water
                && (lazy || self.mob_rng(id, |r| r.below(600)) != 1)
                && self.mob_rng(id, |r| r.below(2000)) != 1;
            if keep {
                if held && !self.panda_sitting(id) {
                    self.panda_try_to_sit(id);
                } else if !held && !self.panda_sitting(id) {
                    moved = self.panda_walk_to_item(id);
                }
            } else {
                self.panda_sit_stop(id, lazy);
            }
        } else if self.mobs[&id].beh.fauna.panda.sit_cooldown <= now
            && !baby
            && !in_water
            && self.panda_can_act(id)
            && self.mobs[&id].beh.fauna.panda.unhappy_counter <= 0
            && (held || !self.panda_ground_items(self.mobs[&id].position, 6.0).is_empty())
        {
            let item = if held {
                self.panda_try_to_sit(id);
                None
            } else {
                self.panda_ground_items(self.mobs[&id].position, 8.0).first().map(|i| i.0)
            };
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.panda;
            s.sit_goal = true;
            s.sit_item = item;
            s.sit_cooldown = 0;
        }
        let busy = self.mobs[&id].beh.fauna.panda.sit_goal;
        // `PandaLieOnBackGoal`.
        if self.mobs[&id].beh.fauna.panda.back_goal {
            let keep = !in_water
                && (lazy || self.mob_rng(id, |r| r.below(600)) != 1)
                && self.mob_rng(id, |r| r.below(2000)) != 1;
            if !keep {
                let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.panda;
                s.back_goal = false;
                s.on_back = false;
                s.back_cooldown = now + 200;
            }
        } else if self.mobs[&id].beh.fauna.panda.back_cooldown < now
            && lazy
            && self.panda_can_act(id)
            && self.mob_rng(id, |r| r.below(400)) == 1
        {
            let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.panda;
            s.back_goal = true;
            s.on_back = true;
            s.back_cooldown = 0;
        }
        // `PandaSneezeGoal`.
        if baby && self.panda_can_act(id) && !self.mobs[&id].beh.fauna.panda.sneezing {
            let go = if weak && self.mob_rng(id, |r| r.below(500)) == 1 {
                true
            } else {
                self.mob_rng(id, |r| r.below(6000)) == 1
            };
            if go {
                self.mobs.get_mut(&id).unwrap().beh.fauna.panda.sneezing = true;
            }
        }
        // `PandaRollGoal`.
        if !busy
            && (baby || playful)
            && self.mobs[&id].on_ground
            && self.panda_can_act(id)
            && self.panda_roll_wanted(id, playful)
        {
            self.mobs.get_mut(&id).unwrap().beh.fauna.panda.rolling = true;
        }
        moved
    }

    /// `PandaRollGoal.canUse` after its checks of the panda: a drop ahead, or a chance.
    fn panda_roll_wanted(&mut self, id: i32, playful: bool) -> bool {
        let (position, yaw) = {
            let m = &self.mobs[&id];
            (m.position, m.rotation.yaw * (std::f32::consts::PI / 180.0))
        };
        let (x_dir, z_dir) = (-yaw.sin(), yaw.cos());
        let step = |d: f32| if d.abs() > 0.5 { d.signum() as i32 } else { 0 };
        let here = floor_pos(position, 0.0);
        let below = composter_world::BlockPos::new(here.x + step(x_dir), here.y - 1, here.z + step(z_dir));
        if self.state_at(below).is_some_and(|s| s.0 == 0) {
            return true;
        }
        if playful && self.mob_rng(id, |r| r.below(60)) == 1 {
            return true;
        }
        self.mob_rng(id, |r| r.below(500)) == 1
    }

    /// `PandaSitGoal.start` for an empty mouth: the navigation walks to the item at 1.2.
    fn panda_walk_to_item(&mut self, id: i32) -> bool {
        let Some(iid) = self.mobs[&id].beh.fauna.panda.sit_item else {
            return false;
        };
        let Some(at) = self.items.get(&iid).map(|it| it.position) else {
            self.mobs.get_mut(&id).unwrap().beh.fauna.panda.sit_item = None;
            return false;
        };
        let heading = self.steer_heading(id, at, 1.2, true).0;
        let speed = f64::from(self.mobs[&id].attributes.speed) * 1.2;
        self.walk(id, Walk { heading: Some(heading), speed, swim_to: Some(at.y), climber: false, hop: false });
        true
    }

    /// `PandaSitGoal.stop`: the held item drops, with a wait before the goal may start again; the panda stands.
    fn panda_sit_stop(&mut self, id: i32, lazy: bool) {
        let now = self.ticks;
        let position = self.mobs[&id].position;
        let held = self.mobs[&id].equipment("mainhand").and_then(composter_data::items::id);
        let mut cooldown = None;
        if let Some(item) = held {
            self.drop_stack(position, item, 1);
            self.mobs.get_mut(&id).unwrap().clear_equipment("mainhand");
            let seconds = if lazy { self.mob_rng(id, |r| r.below(50)) } else { self.mob_rng(id, |r| r.below(150)) } + 10;
            cooldown = Some(now + u64::from(seconds) * 20);
        }
        let s = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.panda;
        if let Some(c) = cooldown {
            s.sit_cooldown = c;
        }
        s.sit_goal = false;
        s.sit_item = None;
        s.sitting = false;
    }

    /// `Panda.mobInteract` before the item checks: a scared panda ignores the player, one on its back gets up.
    pub(in crate::game) fn panda_interact_early(&mut self, target: i32) -> Option<bool> {
        if self.panda_scared(target) {
            return Some(false);
        }
        let s = &mut self.mobs.get_mut(&target)?.beh.fauna.panda;
        if s.on_back {
            s.on_back = false;
            s.back_goal = false;
            return Some(true);
        }
        None
    }

    /// `Panda.mobInteract` with panda food in hand.
    pub(in crate::game) fn panda_feed(&mut self, i: usize, target: i32, hand: crate::session::Hand) -> bool {
        if self.mobs[&target].ai.provoked_until > self.ticks {
            // `gotBamboo`: it stops going after the player.
            let m = self.mobs.get_mut(&target).unwrap();
            m.beh.fauna.panda.got_bamboo = true;
            m.ai.provoked_until = 0;
            self.retarget(target, None, "forgot_target");
        }
        let (baby, free) = {
            let m = &self.mobs[&target];
            (m.baby_ticks > 0, m.love_ticks == 0 && m.breed_cooldown == 0)
        };
        if baby || free {
            return self.feed_wild_animal(i, target, hand);
        }
        if self.panda_sitting(target) || self.panda_in_water(target) {
            return false;
        }
        let Some(item) = self.players[i].inventory[self.hand_slot(i, hand)].as_ref().map(|s| s.item) else {
            return false;
        };
        let (Some(name), position) = (composter_data::items::name(item), self.mobs[&target].position) else {
            return false;
        };
        self.panda_try_to_sit(target);
        self.mobs.get_mut(&target).unwrap().beh.fauna.panda.eat_counter = 1;
        let old = self.mobs[&target].equipment("mainhand").and_then(composter_data::items::id);
        if let Some(old) = old
            && self.players[i].game_mode != crate::session::GameMode::Creative
        {
            self.drop_stack(position, old, 1);
        }
        self.mobs.get_mut(&target).unwrap().set_equipment("mainhand", name);
        self.consume_hand_item(i, hand);
        true
    }
}

impl super::Mob {
    /// `Panda.getMainGene` and `getHiddenGene`.
    pub(in crate::game) fn panda_genes(&self) -> (Gene, Gene) {
        let read = |key: &str| self.common.extra.get_str(key).map_or(Gene::Normal, Gene::from_name);
        (read("MainGene"), read("HiddenGene"))
    }

    pub(in crate::game) fn set_panda_genes(&mut self, main: Gene, hidden: Gene) {
        self.common.extra.insert("MainGene", main.name());
        self.common.extra.insert("HiddenGene", hidden.name());
    }

    /// The synched data of a panda: the genes, the flags and the three counters.
    pub(in crate::game) fn panda_data(&self, pose: MobPose) -> MobPose {
        let s = &self.beh.fauna.panda;
        let (main, hidden) = self.panda_genes();
        let flags = u8::from(s.sneezing) * 2 + u8::from(s.rolling) * 4 + u8::from(s.sitting) * 8 + u8::from(s.on_back) * 16;
        pose.with_extra("Panda", "UNHAPPY_COUNTER", ExtraValue::Int(s.unhappy_counter))
            .with_extra("Panda", "SNEEZE_COUNTER", ExtraValue::Int(s.sneeze_counter))
            .with_extra("Panda", "MAIN_GENE_ID", ExtraValue::Byte(main.id()))
            .with_extra("Panda", "HIDDEN_GENE_ID", ExtraValue::Byte(hidden.id()))
            .with_extra("Panda", "DATA_ID_FLAGS", ExtraValue::Byte(flags))
            .with_extra("Panda", "EAT_COUNTER", ExtraValue::Int(s.eat_counter))
    }
}

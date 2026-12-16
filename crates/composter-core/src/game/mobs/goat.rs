//! The goat (`Goat`, `GoatAi`): ramming and losing its horns.
//!
//! * `GoatAi` keeps a ram cooldown (`RAM_COOLDOWN_TICKS`, 600 to 6000 ticks at spawn and between
//!   rams, 100 to 300 for a screaming goat). Without it and not in love, `PrepareRamNearestTarget`
//!   picks the nearest living thing that is not a goat within 16 blocks (survival or adventure
//!   players, every mob; armor stands only with `mobGriefing`) and a starting cell: of the four
//!   horizontal rows of walkable cells leading away from the target's cell (at most 7 long, at
//!   least 4 by Manhattan distance) the one nearest to the goat. The goat walks there at speed
//!   1.25 (event 58 while it stands on the cell), waits 20 ticks and picks the far edge of the
//!   target's cell. A moved target (another block) restarts the choice, no candidate or 160
//!   ticks without a ram start the cooldown anew (event 59).
//! * `RamTarget`: it runs at speed 3.0 towards the edge. The first living thing its box touches
//!   takes the attack damage (2, a baby 1) and is thrown away along the run with
//!   `clamp(speed * 1.65, 0.2, 3.0) * 2.5` (a baby 1.0; speed is the movement attribute). An
//!   adult whose next cell in the run direction, or the one above it, is in
//!   `#snaps_goat_horn` drops a horn (an item, 0.3 to 0.7 up) and the horn break sound is played;
//!   reaching the edge or 200 ticks end the run. After either the cooldown restarts.
//! * Spawning: 2 % of goats scream, 10 % of adults lose the left or right horn
//!   (`IsScreamingGoat`, `HasLeftHorn`, `HasRightHorn` in the save data).
//!
//! Not modelled: the long jump (`LONG_JUMP` activity), panicking when hurt, a path check of the
//! ram start (it is picked as if reachable) and the instrument of the dropped horn (a plain goat
//! horn is dropped).

use composter_data::{items, tags};
use composter_world::BlockPos;
use uuid::Uuid;

use super::super::Game;
use super::species::{Walk, dist2};
use crate::extension::DamageCause;
use crate::game::phys::Bx;
use crate::session::{EntityStatus, ItemStack, Position, Velocity};

pub(in crate::game) const NAME: &str = "minecraft:goat";
const PREPARE_TICKS: u64 = 20;
const PREPARE_TIMEOUT: u64 = 160;
const RAM_TIMEOUT: u64 = 200;
const MIN_RAM_DISTANCE: i32 = 4;
const MAX_RAM_DISTANCE: i32 = 7;
const RAM_RANGE: f64 = 16.0;
const RAM_SPEED: f64 = 3.0;
const PREPARE_SPEED: f64 = 1.25;

/// What a goat rams.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::game) enum Victim {
    Player(Uuid),
    Mob(i32),
}

#[derive(Default, Clone, Debug)]
pub(in crate::game) enum Ram {
    #[default]
    Idle,
    /// Walking to (and waiting on) the starting cell.
    Prepare {
        target: Victim,
        target_block: BlockPos,
        start: BlockPos,
        since: u64,
        reached: Option<u64>,
    },
    /// Running at the edge of the target's cell.
    Charge {
        goal: [f64; 2],
        /// From the target towards the goat's start (`RamTarget.ramDirection`).
        direction: [f64; 2],
        since: u64,
    },
}

#[derive(Default, Clone, Debug)]
pub(in crate::game) struct GoatState {
    /// `RAM_COOLDOWN_TICKS`; `None` before the first tick.
    pub cooldown: Option<i32>,
    pub ram: Ram,
}

impl super::Mob {
    fn goat_flag(&self, key: &str, default: bool) -> bool {
        match self.common.extra.get(key) {
            Some(composter_nbt::Tag::Byte(v)) => *v != 0,
            _ => default,
        }
    }

    pub(in crate::game) fn screaming_goat(&self) -> bool {
        self.goat_flag("IsScreamingGoat", false)
    }

    pub(in crate::game) fn goat_horns(&self) -> (bool, bool) {
        (
            self.goat_flag("HasLeftHorn", true),
            self.goat_flag("HasRightHorn", true),
        )
    }
}

fn overlaps(a: &Bx, b: &Bx) -> bool {
    (0..3).all(|k| a.min[k] < b.max[k] && a.max[k] > b.min[k])
}

impl Game {
    /// `Goat.finalizeSpawn`: screaming and missing horns.
    pub(super) fn init_goat(&mut self, id: i32) {
        // The goat's own random source (seeded by its uuid), so that spawning one does not
        // shift the world's random sequence.
        let Some(uuid) = self.mobs.get(&id).map(|m| m.uuid) else {
            return;
        };
        let mut rng = crate::game::rng::Rng::new(uuid.as_u128() as i64);
        let screaming = rng.next_f64() < 0.02;
        let lose_horn = rng.next_f32() < 0.1;
        let left = rng.below(2) == 0;
        let (min, max) = if screaming { (100, 300) } else { (600, 6000) };
        let cooldown = min + rng.below((max - min + 1) as u32) as i32;
        let Some(mob) = self.mobs.get_mut(&id) else {
            return;
        };
        mob.common.extra.insert("IsScreamingGoat", screaming);
        mob.beh.goat.cooldown = Some(cooldown);
        if mob.baby_ticks == 0 && lose_horn {
            mob.common
                .extra
                .insert(if left { "HasLeftHorn" } else { "HasRightHorn" }, false);
        }
    }

    /// `TIME_BETWEEN_RAMS` (or the screaming goat's shorter one) sampled.
    fn goat_cooldown(&mut self, screaming: bool) -> i32 {
        let (min, max) = if screaming { (100, 300) } else { (600, 6000) };
        min + self.rng.below((max - min + 1) as u32) as i32
    }

    fn goat_fail_cooldown(screaming: bool) -> i32 {
        if screaming { 100 } else { 600 }
    }

    /// The position of a ram victim, `None` once it is gone.
    fn victim_position(&self, victim: Victim) -> Option<Position> {
        match victim {
            Victim::Player(uuid) => self
                .prey()
                .into_iter()
                .find(|p| self.players[p.index].profile.uuid == uuid)
                .map(|p| p.position),
            Victim::Mob(id) => self
                .mobs
                .get(&id)
                .filter(|m| m.alive())
                .map(|m| m.position),
        }
    }

    /// The nearest thing a goat may ram within 16 blocks.
    fn goat_victim(&self, id: i32) -> Option<Victim> {
        let from = self.mobs[&id].position;
        let player = self
            .nearest_player(from, RAM_RANGE, |_, _| true)
            .map(|(p, d)| (Victim::Player(self.players[p.index].profile.uuid), d));
        let griefing = self.rule(composter_world::gamerules::Rule::MobGriefing);
        let mob = self
            .nearby_mobs(id, RAM_RANGE, |m| {
                m.name != NAME && (griefing || m.name != "minecraft:armor_stand")
            })
            .into_iter()
            .next()
            .map(|(f, d)| (Victim::Mob(f.id), d));
        match (player, mob) {
            (Some(p), Some(m)) => Some(if p.1 <= m.1 { p.0 } else { m.0 }),
            (Some(p), None) => Some(p.0),
            (None, Some(m)) => Some(m.0),
            (None, None) => None,
        }
    }

    fn walkable(&self, pos: BlockPos) -> bool {
        self.standable(pos.x, pos.y, pos.z)
    }

    /// `PrepareRamNearestTarget.calculateRammingStartPosition`.
    fn ram_start(&self, from: Position, target: BlockPos) -> Option<BlockPos> {
        if !self.walkable(target) {
            return None;
        }
        let mut found = Vec::new();
        for (dx, dz) in [(0, -1), (1, 0), (0, 1), (-1, 0)] {
            let mut at = target;
            for _ in 0..MAX_RAM_DISTANCE {
                let next = BlockPos::new(at.x + dx, at.y, at.z + dz);
                if !self.walkable(next) {
                    break;
                }
                at = next;
            }
            if (at.x - target.x).abs() + (at.y - target.y).abs() + (at.z - target.z).abs()
                >= MIN_RAM_DISTANCE
            {
                found.push(at);
            }
        }
        found.into_iter().min_by(|a, b| {
            let d = |p: &BlockPos| {
                let (x, y, z) = (
                    f64::from(p.x) + 0.5 - from.x,
                    f64::from(p.y) - from.y,
                    f64::from(p.z) + 0.5 - from.z,
                );
                x * x + y * y + z * z
            };
            d(a).total_cmp(&d(b))
        })
    }

    fn goat_stop_failed(&mut self, id: i32) {
        let screaming = self.mobs[&id].screaming_goat();
        self.mob_status(id, EntityStatus::GoatRamStop);
        let m = self.mobs.get_mut(&id).unwrap();
        m.beh.goat.cooldown = Some(Self::goat_fail_cooldown(screaming));
        m.beh.goat.ram = Ram::Idle;
    }

    fn goat_finish_ram(&mut self, id: i32) {
        let screaming = self.mobs[&id].screaming_goat();
        let cooldown = self.goat_cooldown(screaming);
        self.mob_status(id, EntityStatus::GoatRamStop);
        let m = self.mobs.get_mut(&id).unwrap();
        m.beh.goat.cooldown = Some(cooldown);
        m.beh.goat.ram = Ram::Idle;
    }

    /// One tick of the goat's ram activity. True when it is busy ramming or preparing (the
    /// ordinary wandering is skipped).
    pub(super) fn tick_goat(&mut self, id: i32) -> bool {
        let screaming = self.mobs[&id].screaming_goat();
        if self.mobs[&id].beh.goat.cooldown.is_none() {
            let cooldown = self.goat_cooldown(screaming);
            self.mobs.get_mut(&id).unwrap().beh.goat.cooldown = Some(cooldown);
        }
        // `CountDownCooldownTicks`.
        let m = self.mobs.get_mut(&id).unwrap();
        if let Some(c) = m.beh.goat.cooldown.as_mut()
            && *c > 0
        {
            *c -= 1;
        }
        let ready = m.beh.goat.cooldown.is_some_and(|c| c <= 0) && m.love_ticks == 0;
        match self.mobs[&id].beh.goat.ram.clone() {
            Ram::Idle => {
                if !ready {
                    return false;
                }
                let Some(victim) = self.goat_victim(id) else {
                    return false;
                };
                self.goat_choose(id, victim)
            }
            Ram::Prepare {
                target,
                target_block,
                start,
                since,
                reached,
            } => {
                let Some(at) = self.victim_position(target) else {
                    self.goat_stop_failed(id);
                    return false;
                };
                if self.ticks - since >= PREPARE_TIMEOUT {
                    self.goat_stop_failed(id);
                    return false;
                }
                let now_block = BlockPos::new(
                    at.x.floor() as i32,
                    at.y.floor() as i32,
                    at.z.floor() as i32,
                );
                if now_block != target_block {
                    self.mob_status(id, EntityStatus::GoatRamStop);
                    return self.goat_choose(id, target);
                }
                let position = self.mobs[&id].position;
                let here = BlockPos::new(
                    position.x.floor() as i32,
                    position.y.floor() as i32,
                    position.z.floor() as i32,
                );
                if here == start {
                    self.mob_status(id, EntityStatus::GoatRamStart);
                    let reached = reached.unwrap_or(self.ticks);
                    self.goat_set_prepare(id, start, reached);
                    self.walk(id, Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false });
                    if self.ticks - reached >= PREPARE_TICKS {
                        // `getEdgeOfBlock`: the target cell's centre pushed half a block on.
                        let goal = [
                            f64::from(target_block.x)
                                + 0.5
                                + 0.5 * f64::from((target_block.x - start.x).signum()),
                            f64::from(target_block.z)
                                + 0.5
                                + 0.5 * f64::from((target_block.z - start.z).signum()),
                        ];
                        let (dx, dz) = (f64::from(start.x) - goal[0], f64::from(start.z) - goal[1]);
                        let length = dx.hypot(dz).max(1e-6);
                        let sound = if screaming {
                            "minecraft:entity.goat.screaming.prepare_ram"
                        } else {
                            "minecraft:entity.goat.prepare_ram"
                        };
                        self.emit_sound(sound, position, 1.0, 1.0);
                        self.mobs.get_mut(&id).unwrap().beh.goat.ram = Ram::Charge {
                            goal,
                            direction: [dx / length, dz / length],
                            since: self.ticks,
                        };
                    }
                } else {
                    let (cx, cz) = (f64::from(start.x) + 0.5, f64::from(start.z) + 0.5);
                    let speed = f64::from(self.mobs[&id].attributes.speed) * PREPARE_SPEED;
                    // `PrepareRamNearestTarget`: `moveTo` the ram start along a path.
                    let goal = Position {
                        x: cx,
                        y: f64::from(start.y),
                        z: cz,
                    };
                    let heading = self.steer_heading_to(id, goal, PREPARE_SPEED, 0, false).0;
                    self.walk(
                        id,
                        Walk {
                            heading: Some(heading),
                            speed,
                            swim_to: None,
                            climber: false,
                            hop: false,
                        },
                    );
                }
                true
            }
            Ram::Charge {
                goal,
                direction,
                since,
            } => {
                self.goat_charge(id, goal, direction, since);
                true
            }
        }
    }

    fn goat_set_prepare(&mut self, id: i32, start: BlockPos, reached: u64) {
        if let Ram::Prepare {
            start: s,
            reached: r,
            ..
        } = &mut self.mobs.get_mut(&id).unwrap().beh.goat.ram
        {
            *s = start;
            *r = Some(reached);
        }
    }

    /// Picks the ram start for `victim`; false (and the failure cooldown) without one.
    fn goat_choose(&mut self, id: i32, victim: Victim) -> bool {
        let Some(at) = self.victim_position(victim) else {
            self.goat_stop_failed(id);
            return false;
        };
        let target_block = BlockPos::new(
            at.x.floor() as i32,
            at.y.floor() as i32,
            at.z.floor() as i32,
        );
        let from = self.mobs[&id].position;
        let Some(start) = self.ram_start(from, target_block) else {
            self.goat_stop_failed(id);
            return false;
        };
        self.mobs.get_mut(&id).unwrap().beh.goat.ram = Ram::Prepare {
            target: victim,
            target_block,
            start,
            since: self.ticks,
            reached: None,
        };
        true
    }

    /// `RamTarget.tick`.
    fn goat_charge(&mut self, id: i32, goal: [f64; 2], direction: [f64; 2], since: u64) {
        let (position, uuid, baby, speed, screaming, velocity) = {
            let m = &self.mobs[&id];
            (
                m.position,
                m.uuid,
                m.baby_ticks > 0,
                m.attributes.speed,
                m.screaming_goat(),
                m.velocity,
            )
        };
        // Run at the edge of the cell.
        let run = f64::from(speed) * RAM_SPEED;
        let heading = (goal[1] - position.z).atan2(goal[0] - position.x);
        self.walk(
            id,
            Walk {
                heading: Some(heading),
                speed: run,
                swim_to: None,
                climber: false,
                hop: false,
            },
        );
        let position = self.mobs[&id].position;
        let body_now = self.mobs[&id].bbox();
        // The first living thing the box touches.
        let damage = if baby { 1.0 } else { 2.0 };
        let hit_player = self.prey().into_iter().find(|p| {
            overlaps(
                &body_now,
                &Bx::around(
                    p.position,
                    f64::from(0.6_f32),
                    if self.players[p.index].sneaking { 1.5 } else { f64::from(1.8_f32) },
                ),
            )
        });
        let griefing = self.rule(composter_world::gamerules::Rule::MobGriefing);
        let hit_mob = self
            .mobs
            .iter()
            .filter(|(other, m)| {
                **other != id
                    && m.alive()
                    && m.name != NAME
                    && (griefing || m.name != "minecraft:armor_stand")
                    && overlaps(&body_now, &m.bbox())
            })
            .map(|(&other, _)| other)
            .min();
        if hit_player.is_some() || hit_mob.is_some() {
            // `knockback(speedFactor * force, ramDirection)`.
            let factor = (f64::from(speed) * 1.65).clamp(0.2, 3.0) * if baby { 1.0 } else { 2.5 };
            let behind = Position {
                x: position.x + direction[0],
                y: position.y,
                z: position.z + direction[1],
            };
            if let Some(p) = hit_player {
                self.damage_player(p.index, DamageCause::Attack { attacker: uuid }, damage);
                let from = Position {
                    x: p.position.x + direction[0],
                    y: p.position.y,
                    z: p.position.z + direction[1],
                };
                self.knock_player(p.index, from, factor, (0.0, 0.0));
            } else if let Some(other) = hit_mob {
                self.hurt_mob_by(id, other, behind, damage);
                if let Some(victim) = self.mobs.get_mut(&other) {
                    victim.velocity = Velocity {
                        x: victim.velocity.x / 2.0 - direction[0] * factor,
                        y: if victim.on_ground {
                            (victim.velocity.y / 2.0 + factor).min(0.4)
                        } else {
                            victim.velocity.y
                        },
                        z: victim.velocity.z / 2.0 - direction[1] * factor,
                    };
                }
            }
            let sound = if screaming {
                "minecraft:entity.goat.screaming.ram_impact"
            } else {
                "minecraft:entity.goat.ram_impact"
            };
            self.emit_sound(sound, position, 1.0, 1.0);
            self.goat_finish_ram(id);
            return;
        }
        // A horn-snapping block in front.
        let (mx, mz) = (velocity.x, velocity.z);
        let length = mx.hypot(mz);
        let ahead = if length > 1e-4 {
            Position {
                x: position.x + mx / length,
                y: position.y,
                z: position.z + mz / length,
            }
        } else {
            position
        };
        let cell = BlockPos::new(
            ahead.x.floor() as i32,
            ahead.y.floor() as i32,
            ahead.z.floor() as i32,
        );
        let snaps = |pos: BlockPos| {
            self.state_at(pos)
                .is_some_and(|s| tags::block_has_tag(s, "minecraft:snaps_goat_horn"))
        };
        if length > 1e-4 && (snaps(cell) || snaps(BlockPos::new(cell.x, cell.y + 1, cell.z))) {
            let sound = if screaming {
                "minecraft:entity.goat.screaming.ram_impact"
            } else {
                "minecraft:entity.goat.ram_impact"
            };
            self.emit_sound(sound, position, 1.0, 1.0);
            if self.goat_drop_horn(id) {
                self.emit_sound("minecraft:entity.goat.horn_break", position, 1.0, 1.0);
            }
            self.goat_finish_ram(id);
            return;
        }
        let remaining = dist2(position, Position { x: goal[0], y: position.y, z: goal[1] });
        if remaining < 0.25 || self.ticks - since >= RAM_TIMEOUT {
            self.goat_finish_ram(id);
        }
    }

    /// `Goat.dropHorn`: true if a horn was dropped.
    pub(in crate::game) fn goat_drop_horn(&mut self, id: i32) -> bool {
        let Some(mob) = self.mobs.get(&id) else {
            return false;
        };
        if mob.baby_ticks > 0 {
            return false;
        }
        let (left, right) = mob.goat_horns();
        if !left && !right {
            return false;
        }
        let drop_left = if !left {
            false
        } else if !right {
            true
        } else {
            self.rng.below(2) == 0
        };
        let position = mob.position;
        self.mobs
            .get_mut(&id)
            .unwrap()
            .common
            .extra
            .insert(if drop_left { "HasLeftHorn" } else { "HasRightHorn" }, false);
        let Some(item) = items::id("minecraft:goat_horn") else {
            return true;
        };
        let velocity = Velocity {
            x: self.rng.range(-0.2, 0.2),
            y: self.rng.range(0.3, 0.7),
            z: self.rng.range(-0.2, 0.2),
        };
        self.spawn_item_raw(position, ItemStack::new(item, 1), velocity, 10);
        true
    }
}

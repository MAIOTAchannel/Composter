//! Experience: the player's level, progress and total, experience orbs, and what awards them.
//!
//! The numbers follow `Player`, `ServerPlayer`, `ExperienceOrb`, `AbstractFurnaceBlockEntity`
//! and the block / mob classes of the reference:
//! - A level needs `7 + 2 * level` points up to level 14, `37 + 5 * (level - 15)` up to level 29
//!   and `112 + 9 * (level - 30)` after that. The bar (`progress`) is a fraction of that.
//! - An orb is a 0.5 x 0.5 box with gravity 0.03 (none while it overlaps a block), drag 0.98
//!   (times the block friction on the ground), a bounce of 0.4 of the landing speed, and slow
//!   drift in water. Within 8 blocks it accelerates towards the nearest player. Orbs of equal
//!   value merge when their ids agree modulo 40 (a scan every 20 ticks; a fresh award first
//!   tries to join an existing orb), live 6000 ticks, and are collected by a player touching
//!   them (the player's box grown by 1 / 0.5 / 1) at most once every 2 ticks. A collected orb
//!   mends damaged `mending` equipment first (2 durability per point), the rest becomes points.
//! - Sources: ores and sculk blocks mined in survival with the correct tool and without Silk
//!   Touch, mobs killed by a player (animals 1-3, monsters 5, babies of animals 0), breeding
//!   (1-7), smelting (taken from a furnace's result slot or released when it breaks) and a
//!   dead player (`min(level * 7, 100)`; the player itself starts again at 0 unless it keeps
//!   its inventory).
//!
//! Orbs are not saved, like dropped items; an orb whose chunk is unloaded is removed.

use std::collections::BTreeMap;

use composter_data::blocks::{self, FluidKind};
use composter_world::persist::Experience;
use composter_world::{BlockPos, BlockState};
use uuid::Uuid;

use super::items::{cell, finite, friction_of, player_box};
use super::phys::{Bx, collide, swept};
use super::{EntityState, Game};
use crate::session::{GameMode, Position, Rotation, Velocity, ViewUpdate};

const ORB_SIZE: f64 = 0.5;
const ORB_GRAVITY: f64 = 0.03;
const ORB_DRAG: f64 = 0.98;
const ORB_LIFETIME: u32 = 6000;
const ORB_EYE_HEIGHT: f64 = ORB_SIZE * 0.85;
const MAX_FOLLOW_DISTANCE: f64 = 8.0;
/// Ticks between two orb pickups of one player (`Player.takeXpDelay`).
const TAKE_XP_DELAY: u8 = 2;
/// A level-up sound needs this many ticks since the last one.
const LEVEL_UP_SOUND_GAP: i64 = 100;
/// Bound on the loops of [`Game::give_xp_points`] (saturated levels would never end).
const MAX_LEVEL_STEPS: u32 = 1_000_000;

/// Points a player needs to go from `level` to the next one (`getXpNeededForNextLevel`).
pub(super) fn xp_needed_for_next_level(level: i32) -> i32 {
    let level = i64::from(level.max(0));
    let needed = if level >= 30 {
        112 + (level - 30) * 9
    } else if level >= 15 {
        37 + (level - 15) * 5
    } else {
        7 + level * 2
    };
    needed.min(i64::from(i32::MAX)) as i32
}

/// Total points a player has collected on reaching `level` with an empty bar.
#[cfg(test)]
pub(super) fn xp_to_reach_level(level: i32) -> i64 {
    (0..level)
        .map(|l| i64::from(xp_needed_for_next_level(l)))
        .sum()
}

/// The orb size that `amount` is split into first (`ExperienceOrb.getExperienceValue`).
pub(super) fn orb_value_for(amount: i32) -> i32 {
    for bucket in [2477, 1237, 617, 307, 149, 73, 37, 17, 7, 3] {
        if amount >= bucket {
            return bucket;
        }
    }
    1
}

/// Points that `Player.drop`s as orbs when the player dies (`getBaseExperienceReward`).
pub(super) fn death_experience(level: i32) -> i32 {
    level.max(0).saturating_mul(7).min(100)
}

pub(super) struct XpOrb {
    pub id: i32,
    pub uuid: Uuid,
    pub value: i32,
    /// How many times the orb can be collected (merged orbs add up).
    pub count: u32,
    pub position: Position,
    pub velocity: Velocity,
    pub yaw: f32,
    pub on_ground: bool,
    pub supporting_block: Option<BlockPos>,
    /// Ticks since creation (`tickCount`).
    pub ticks: u32,
    pub age: u32,
    pub following: Option<Uuid>,
    /// What observers last received.
    pub synced: EntityState,
    /// The stored common fields (`CustomName` and the rest).
    pub common: composter_world::EntityCommon,
}

impl XpOrb {
    /// What the entity storage keeps of this orb (`Value`, `Count`, `Age`, `Health`).
    pub fn to_record(&self) -> composter_world::EntityRecord {
        composter_world::EntityRecord {
            id: "minecraft:experience_orb".to_string(),
            uuid: self.uuid,
            position: [self.position.x, self.position.y, self.position.z],
            motion: [self.velocity.x, self.velocity.y, self.velocity.z],
            rotation: [self.yaw, 0.0],
            on_ground: self.on_ground,
            common: self.common.clone(),
            data: composter_world::EntityData::Orb {
                value: self.value.clamp(0, i32::from(i16::MAX)) as i16,
                count: self.count.min(i32::MAX as u32) as i32,
                age: self.age.min(i16::MAX as u32) as i16,
                health: 5,
            },
        }
    }

    pub fn bbox(&self) -> Bx {
        Bx::around(self.position, ORB_SIZE, ORB_SIZE)
    }

    pub fn state(&self) -> EntityState {
        EntityState {
            position: self.position,
            rotation: Rotation {
                yaw: self.yaw,
                pitch: 0.0,
            },
            on_ground: self.on_ground,
        }
    }
}

fn normalized(v: [f64; 3]) -> [f64; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if length < 1.0e-5 {
        [0.0; 3]
    } else {
        [v[0] / length, v[1] / length, v[2] / length]
    }
}

/// The experience of a block that is mined (`DropExperienceBlock`, `RedStoneOreBlock`,
/// sculk blocks), as an inclusive range; `None` for a block without any.
fn block_experience_range(name: &str) -> Option<(u32, u32)> {
    Some(match name {
        "minecraft:coal_ore" | "minecraft:deepslate_coal_ore" => (0, 2),
        "minecraft:nether_gold_ore" => (0, 1),
        "minecraft:lapis_ore" | "minecraft:deepslate_lapis_ore" | "minecraft:nether_quartz_ore" => {
            (2, 5)
        }
        "minecraft:diamond_ore"
        | "minecraft:deepslate_diamond_ore"
        | "minecraft:emerald_ore"
        | "minecraft:deepslate_emerald_ore" => (3, 7),
        "minecraft:redstone_ore" | "minecraft:deepslate_redstone_ore" => (1, 5),
        // SculkBlock extends DropExperienceBlock(ConstantInt.of(1)).
        "minecraft:sculk" => (1, 1),
        "minecraft:sculk_sensor"
        | "minecraft:calibrated_sculk_sensor"
        | "minecraft:sculk_shrieker"
        | "minecraft:sculk_catalyst" => (5, 5),
        _ => return None,
    })
}

/// Whether a destroyed `state` can pay experience at all.
pub(super) fn has_block_experience(state: BlockState) -> bool {
    blocks::name(state).is_some_and(|n| n == "minecraft:spawner" || block_experience_range(n).is_some())
}

/// `Animal` and the other creatures that give 1 to 3 points when killed as adults.
fn is_animal(name: &str) -> bool {
    matches!(
        name,
        "minecraft:cow"
            | "minecraft:mooshroom"
            | "minecraft:sheep"
            | "minecraft:pig"
            | "minecraft:chicken"
            | "minecraft:horse"
            | "minecraft:donkey"
            | "minecraft:mule"
            | "minecraft:skeleton_horse"
            | "minecraft:zombie_horse"
            | "minecraft:llama"
            | "minecraft:trader_llama"
            | "minecraft:cat"
            | "minecraft:ocelot"
            | "minecraft:wolf"
            | "minecraft:fox"
            | "minecraft:rabbit"
            | "minecraft:goat"
            | "minecraft:panda"
            | "minecraft:polar_bear"
            | "minecraft:turtle"
            | "minecraft:camel"
            | "minecraft:sniffer"
            | "minecraft:armadillo"
            | "minecraft:bee"
            | "minecraft:axolotl"
            | "minecraft:frog"
            | "minecraft:strider"
            | "minecraft:parrot"
            | "minecraft:squid"
            | "minecraft:glow_squid"
            | "minecraft:dolphin"
    )
}

/// `Mob.xpReward` of the monsters that differ from `Monster`'s 5 (and of the ones that give
/// nothing). `None`: not a monster.
fn monster_reward(name: &str) -> Option<i32> {
    Some(match name {
        "minecraft:blaze"
        | "minecraft:breeze"
        | "minecraft:guardian"
        | "minecraft:elder_guardian"
        | "minecraft:evoker" => 10,
        "minecraft:piglin_brute" | "minecraft:ravager" => 20,
        "minecraft:endermite" | "minecraft:vex" => 3,
        "minecraft:wither" => 50,
        "minecraft:creaking" => 0,
        "minecraft:zombie"
        | "minecraft:husk"
        | "minecraft:drowned"
        | "minecraft:zombie_villager"
        | "minecraft:zombified_piglin"
        | "minecraft:skeleton"
        | "minecraft:stray"
        | "minecraft:wither_skeleton"
        | "minecraft:bogged"
        | "minecraft:parched"
        | "minecraft:creeper"
        | "minecraft:spider"
        | "minecraft:cave_spider"
        | "minecraft:enderman"
        | "minecraft:witch"
        | "minecraft:silverfish"
        | "minecraft:pillager"
        | "minecraft:vindicator"
        | "minecraft:illusioner"
        | "minecraft:ghast"
        | "minecraft:phantom"
        | "minecraft:piglin"
        | "minecraft:hoglin"
        | "minecraft:zoglin"
        | "minecraft:shulker"
        | "minecraft:warden" => 5,
        _ => return None,
    })
}

impl Game {
    // ---- the player's experience ----

    /// `Player.giveExperiencePoints` (negative amounts take points away).
    pub(super) fn give_xp_points(&mut self, i: usize, amount: i32) {
        let mut amount = amount;
        if amount > 0 {
            let mut event = crate::extension::Event::PlayerExpChange {
                player: self.players[i].profile.uuid,
                amount,
            };
            self.fire(&mut event);
            if let crate::extension::Event::PlayerExpChange { amount: changed, .. } = event {
                amount = changed;
            }
            if self.players[i].closing {
                return;
            }
        }
        if amount == 0 {
            return;
        }
        let p = &mut self.players[i];
        p.xp.score = p.xp.score.saturating_add(amount);
        p.xp.progress += amount as f32 / xp_needed_for_next_level(p.xp.level) as f32;
        p.xp.total =
            (i64::from(p.xp.total) + i64::from(amount)).clamp(0, i64::from(i32::MAX)) as i32;
        p.xp_dirty = true;
        let mut steps = 0;
        while self.players[i].xp.progress < 0.0 && steps < MAX_LEVEL_STEPS {
            steps += 1;
            let p = &mut self.players[i];
            let remaining = p.xp.progress * xp_needed_for_next_level(p.xp.level) as f32;
            if p.xp.level > 0 {
                self.give_xp_levels(i, -1);
                let p = &mut self.players[i];
                p.xp.progress = 1.0 + remaining / xp_needed_for_next_level(p.xp.level) as f32;
            } else {
                self.give_xp_levels(i, -1);
                self.players[i].xp.progress = 0.0;
            }
        }
        while self.players[i].xp.progress >= 1.0 && steps < MAX_LEVEL_STEPS {
            steps += 1;
            let p = &mut self.players[i];
            p.xp.progress = (p.xp.progress - 1.0) * xp_needed_for_next_level(p.xp.level) as f32;
            self.give_xp_levels(i, 1);
            let p = &mut self.players[i];
            p.xp.progress /= xp_needed_for_next_level(p.xp.level) as f32;
        }
        let p = &mut self.players[i];
        if !p.xp.progress.is_finite() || p.xp.progress < 0.0 {
            p.xp.progress = 0.0;
        }
        p.xp.progress = p.xp.progress.min(MAX_PROGRESS);
            }

    /// Fires `PlayerLevelChange` when player `i`'s level differs from `old`.
    pub(super) fn fire_level_change(&mut self, i: usize, old: i32) {
        let new = self.players[i].xp.level;
        if new != old {
            let mut event = crate::extension::Event::PlayerLevelChange {
                player: self.players[i].profile.uuid,
                old,
                new,
            };
            self.fire(&mut event);
        }
    }

    /// `ServerPlayer.giveExperienceLevels` (levels below 0 reset everything to 0).
    pub(super) fn give_xp_levels(&mut self, i: usize, amount: i32) {
        if amount == 0 {
            return;
        }
        let now = self.ticks as i64;
        let old_level = self.players[i].xp.level;
        let p = &mut self.players[i];
        p.xp.level = p.xp.level.saturating_add(amount);
        if p.xp.level < 0 {
            p.xp.level = 0;
            p.xp.progress = 0.0;
            p.xp.total = 0;
        }
        p.xp_dirty = true;
        if amount > 0 && p.xp.level % 5 == 0 && p.last_level_up + LEVEL_UP_SOUND_GAP < now {
            p.last_level_up = now;
            let volume = if p.xp.level > 30 {
                1.0
            } else {
                p.xp.level as f32 / 30.0
            };
            let (position, entity_id) = (p.position, p.entity_id);
            let update = ViewUpdate::Sound {
                source: 7,
                seed: 0,
                sound: "minecraft:entity.player.levelup".to_owned(),
                position,
                volume: volume * 0.75,
                pitch: 1.0,
            };
            for observer in &mut self.players {
                if observer.entity_id == entity_id || observer.visible.contains(&entity_id) {
                    observer.send(update.clone());
                }
            }
        }
        self.fire_level_change(i, old_level);
    }

    /// `ServerPlayer.setExperienceLevels` (the `/experience set ... levels` command).
    pub(super) fn set_xp_levels(&mut self, i: usize, level: i32) {
        let old = self.players[i].xp.level;
        let p = &mut self.players[i];
        if p.xp.level != level {
            p.xp.level = level.max(0);
            p.xp_dirty = true;
        }
        self.fire_level_change(i, old);
    }

    /// `ServerPlayer.setExperiencePoints`: the points into the current level, below its size.
    pub(super) fn set_xp_points(&mut self, i: usize, points: i32) {
        let p = &mut self.players[i];
        let limit = xp_needed_for_next_level(p.xp.level) as f32;
        let max = (limit - 1.0) / limit;
        let progress = (points as f32 / limit).clamp(0.0, max);
        if progress != p.xp.progress {
            p.xp.progress = progress;
            p.xp_dirty = true;
        }
    }

    /// The points shown in the bar right now (`floor(progress * needed)`).
    pub(super) fn xp_points_in_level(&self, i: usize) -> i32 {
        let p = &self.players[i];
        (p.xp.progress * xp_needed_for_next_level(p.xp.level) as f32).floor() as i32
    }

    /// Sends the experience (and the score) if they changed since the last send.
    pub(super) fn sync_experience(&mut self, i: usize) {
        let p = &mut self.players[i];
        if std::mem::take(&mut p.xp_dirty) {
            p.send(ViewUpdate::Experience {
                progress: p.xp.progress,
                level: p.xp.level,
                total: p.xp.total,
            });
        }
        if p.xp.score != p.score_synced {
            p.score_synced = p.xp.score;
            p.send(ViewUpdate::Score(p.xp.score));
        }
    }

    /// Mends one random damaged `mending` item for `amount` points of an orb
    /// (`ExperienceOrb.repairPlayerItems`); returns the points that are left over.
    fn repair_player_items(&mut self, i: usize, orb: i32, mut amount: i32) -> i32 {
        use crate::session::OFFHAND_SLOT;
        while amount > 0 {
            let p = &self.players[i];
            // `EquipmentSlot.VALUES` order: main hand, off hand, feet, legs, chest, head.
            let slots = [p.held, OFFHAND_SLOT, 36, 37, 38, 39];
            let damaged: Vec<u8> = slots
                .into_iter()
                .filter(|&slot| {
                    p.inventory[usize::from(slot)]
                        .as_ref()
                        .is_some_and(|stack| {
                            stack.damage > 0
                                && super::inventory::enchant_level(stack, "minecraft:mending") > 0
                        })
                })
                .collect();
            if damaged.is_empty() {
                return amount;
            }
            let slot = damaged[self.rng.below(damaged.len() as u32) as usize];
            let Some(stack) = self.players[i].inventory[usize::from(slot)].as_mut() else {
                return amount;
            };
            let to_repair = amount.saturating_mul(2);
            let mut repair = to_repair.min(i32::from(stack.damage));
            // `PlayerItemMendEvent`: the amount may change; cancelling leaves the orb's points whole.
            let (damage, tool) = (i32::from(stack.damage), stack.clone());
            let uuid = self.players[i].profile.uuid.to_string();
            let mut nums = vec![f64::from(orb), f64::from(slot), f64::from(repair)];
            let mut stacks = vec![Some(tool)];
            if self.occur_stacks("player_item_mend", vec![uuid], &mut nums, &mut stacks) {
                return amount;
            }
            repair = (nums[2] as i32).clamp(0, damage);
            let Some(stack) = self.players[i].inventory[usize::from(slot)].as_mut() else {
                return amount;
            };
            stack.damage -= repair as u16;
            let stack = stack.clone();
            self.players[i].put_slot(crate::session::Slot::Inventory(slot), Some(stack));
            if repair > 0 {
                let remaining =
                    amount - (i64::from(repair) * i64::from(amount) / i64::from(to_repair)) as i32;
                if remaining > 0 {
                    amount = remaining;
                    continue;
                }
            }
            return 0;
        }
        amount
    }

    // ---- orbs ----

    /// Spawns one orb (`new ExperienceOrb(level, pos, roughly, value)`): a random upward drift,
    /// reversed to point along `roughly` when that is given. `None` in an unloaded chunk.
    pub(super) fn spawn_orb(
        &mut self,
        position: Position,
        roughly: [f64; 3],
        value: i32,
    ) -> Option<i32> {
        if value <= 0 || !finite(position) || !self.chunks.is_loaded(position.chunk()) {
            return None;
        }
        let r = &mut self.rng;
        let yaw = r.next_f32() * 360.0;
        let mut motion = [
            (r.next_f64() * 0.2 - 0.1) * 2.0,
            r.next_f64() * 0.2 * 2.0,
            (r.next_f64() * 0.2 - 0.1) * 2.0,
        ];
        let length_sq = roughly.iter().map(|v| v * v).sum::<f64>();
        let dot: f64 = roughly.iter().zip(&motion).map(|(a, b)| a * b).sum();
        if length_sq > 0.0 && dot < 0.0 {
            motion = motion.map(|v| -v);
        }
        let shift = normalized(roughly).map(|v| v * ORB_SIZE * 0.5);
        let position = Position {
            x: position.x + shift[0],
            y: position.y + shift[1],
            z: position.z + shift[2],
        };
        let id = self.alloc_entity_id();
        let uuid = self.rng.uuid();
        let orb = XpOrb {
            id,
            uuid,
            value,
            count: 1,
            position,
            velocity: Velocity {
                x: motion[0],
                y: motion[1],
                z: motion[2],
            },
            yaw,
            on_ground: false,
            supporting_block: None,
            ticks: 0,
            age: 0,
            following: None,
            synced: EntityState {
                position,
                rotation: Rotation { yaw, pitch: 0.0 },
                on_ground: false,
            },
            common: composter_world::EntityCommon::default(),
        };
        self.orbs.insert(id, orb);
        if !self.entity_spawn_allowed(id) {
            self.orbs.remove(&id);
            return None;
        }
        Some(id)
    }

    /// Brings a stored orb back with a fresh entity id and its saved UUID.
    pub(super) fn restore_orb(&mut self, record: composter_world::EntityRecord) -> Option<i32> {
        let composter_world::EntityData::Orb {
            value, count, age, ..
        } = record.data
        else {
            return None;
        };
        let position = Position {
            x: record.position[0],
            y: record.position[1],
            z: record.position[2],
        };
        if value <= 0 || count <= 0 || !finite(position) {
            return None;
        }
        let yaw = record.rotation[0];
        let id = self.alloc_entity_id();
        let orb = XpOrb {
            id,
            uuid: record.uuid,
            value: i32::from(value),
            count: count as u32,
            position,
            velocity: crate::game::items::clamp_speed(Velocity {
                x: record.motion[0],
                y: record.motion[1],
                z: record.motion[2],
            }),
            yaw,
            on_ground: record.on_ground,
            supporting_block: None,
            ticks: 0,
            age: u32::try_from(age).unwrap_or(0),
            following: None,
            synced: EntityState {
                position,
                rotation: Rotation { yaw, pitch: 0.0 },
                on_ground: record.on_ground,
            },
            common: record.common,
        };
        self.orbs.insert(id, orb);
        Some(id)
    }

    /// `ExperienceOrb.award`: splits `amount` into orbs of the standard sizes, each joining an
    /// orb within half a block when one with the same value and a matching id exists.
    pub(super) fn award_experience(&mut self, position: Position, roughly: [f64; 3], amount: i32) {
        let mut amount = amount;
        while amount > 0 {
            let value = orb_value_for(amount);
            amount -= value;
            if !self.merge_into_existing_orb(position, value) {
                self.spawn_orb(position, roughly, value);
            }
        }
    }

    fn merge_into_existing_orb(&mut self, position: Position, value: i32) -> bool {
        let area = Bx::around(
            Position {
                y: position.y - 0.5,
                ..position
            },
            1.0,
            1.0,
        );
        let wanted = self.rng.below(40) as i32;
        let found = self
            .orbs
            .values()
            .find(|orb| {
                orb.value == value && (orb.id - wanted) % 40 == 0 && orb.bbox().intersects(&area)
            })
            .map(|orb| orb.id);
        match found.and_then(|id| self.orbs.get_mut(&id)) {
            Some(orb) => {
                orb.count += 1;
                orb.age = 0;
                true
            }
            None => false,
        }
    }

    /// Removes the orbs that lay in unloaded chunks.
    pub(super) fn remove_orbs_in(&mut self, chunks: &[composter_world::ChunkPos]) {
        self.orbs
            .retain(|_, orb| !chunks.contains(&orb.position.chunk()));
    }

    pub(super) fn tick_experience_orbs(&mut self) {
        let ids: Vec<i32> = self.orbs.keys().copied().collect();
        for id in ids {
            let Some(mut orb) = self.orbs.remove(&id) else {
                continue; // Merged into an earlier orb this tick.
            };
            if !self.chunks.is_loaded(orb.position.chunk()) {
                self.orbs.insert(id, orb);
                continue;
            }
            self.step_orb(&mut orb);
            orb.age += 1;
            if orb.age >= ORB_LIFETIME || orb.position.y < f64::from(self.dim.min_y() - 64) || !finite(orb.position) {
                continue; // Despawned: dropping it removes it.
            }
            self.orbs.insert(id, orb);
        }
        for p in self.players.iter_mut().filter(|p| p.here) {
            p.take_xp_delay = p.take_xp_delay.saturating_sub(1);
        }
        self.collect_orbs();
    }

    fn overlaps_blocks(&self, bx: &Bx) -> bool {
        let inner = bx.inflate(-1.0e-7, -1.0e-7, -1.0e-7);
        let mut boxes = Vec::new();
        self.gather_collision(&inner, None, &mut boxes);
        boxes.iter().any(|b| inner.intersects(b))
    }

    /// Whether the fluid of `kind` fills the cell containing `(x, y, z)` up to that height.
    fn fluid_covers(&self, kind: FluidKind, x: f64, y: f64, z: f64) -> bool {
        let here = BlockPos::new(x.floor() as i32, y.floor() as i32, z.floor() as i32);
        let Some(fluid) = self.physics_block_at(here).and_then(blocks::fluid) else {
            return false;
        };
        if fluid.kind != kind {
            return false;
        }
        let above = BlockPos::new(here.x, here.y + 1, here.z);
        let same_above = self
            .physics_block_at(above)
            .and_then(blocks::fluid)
            .is_some_and(|f| f.kind == kind);
        let height = if same_above {
            1.0
        } else {
            f64::from(fluid.amount) / 9.0
        };
        f64::from(here.y) + height > y
    }

    /// One tick of one orb (`ExperienceOrb.tick`).
    fn step_orb(&mut self, orb: &mut XpOrb) {
        orb.ticks += 1;
        let old_cell = cell(orb.position);
        let colliding = self.overlaps_blocks(&orb.bbox());
        let eye_y = orb.position.y + ORB_EYE_HEIGHT;
        if self.fluid_covers(FluidKind::Water, orb.position.x, eye_y, orb.position.z) {
            orb.velocity.x *= f64::from(0.99_f32);
            orb.velocity.y = (orb.velocity.y + f64::from(5.0e-4_f32)).min(f64::from(0.06_f32));
            orb.velocity.z *= f64::from(0.99_f32);
        } else if !colliding {
            orb.velocity.y -= ORB_GRAVITY;
        }
        let in_lava = self
            .physics_block_at(BlockPos::new(old_cell.0, old_cell.1, old_cell.2))
            .and_then(blocks::fluid)
            .is_some_and(|f| f.kind == FluidKind::Lava);
        if in_lava {
            let r = &mut self.rng;
            orb.velocity = Velocity {
                x: f64::from((r.next_f32() - r.next_f32()) * 0.2),
                y: f64::from(0.2_f32),
                z: f64::from((r.next_f32() - r.next_f32()) * 0.2),
            };
        }
        if orb.ticks % 20 == 1 {
            self.merge_nearby_orbs(orb);
        }
        self.follow_nearby_player(orb);
        if orb.following.is_none() && colliding {
            let next = orb
                .bbox()
                .translate([orb.velocity.x, orb.velocity.y, orb.velocity.z]);
            if self.overlaps_blocks(&next) {
                let mut velocity = orb.velocity;
                self.push_towards_free_space(orb.position, ORB_SIZE / 2.0, &mut velocity);
                orb.velocity = velocity;
            }
        }

        let fall_speed = orb.velocity.y;
        let motion = [orb.velocity.x, orb.velocity.y, orb.velocity.z];
        let moved = if motion.iter().map(|m| m * m).sum::<f64>() > 1.0e-7 {
            let bx = orb.bbox();
            let mut obstacles = Vec::new();
            self.gather_collision(&swept(&bx, motion), None, &mut obstacles);
            collide(&bx, motion, &obstacles)
        } else {
            [0.0; 3]
        };
        orb.position.x += moved[0];
        orb.position.y += moved[1];
        orb.position.z += moved[2];
        let vertical = motion[1] != moved[1];
        let was_unsupported = orb.on_ground && orb.supporting_block.is_none();
        orb.on_ground = vertical && motion[1] < 0.0;
        orb.supporting_block = orb
            .on_ground
            .then(|| self.supporting_block(orb.bbox(), moved, was_unsupported, None))
            .flatten();
        if motion[0] != moved[0] {
            orb.velocity.x = 0.0;
        }
        if motion[2] != moved[2] {
            orb.velocity.z = 0.0;
        }
        if vertical {
            orb.velocity.y = 0.0;
        }
        let mut friction = ORB_DRAG;
        if orb.on_ground {
            let below = self.item_floor(orb.position, orb.supporting_block);
            friction *= self.physics_block_at(below).map_or(0.6, friction_of);
        }
        orb.velocity.x *= friction;
        orb.velocity.y *= friction;
        orb.velocity.z *= friction;
        if vertical && motion[1] < 0.0 && fall_speed < -ORB_GRAVITY {
            orb.velocity.y = -fall_speed * 0.4;
        }
    }

    /// `ExperienceOrb.scanForMerges`.
    fn merge_nearby_orbs(&mut self, orb: &mut XpOrb) {
        let area = orb.bbox().inflate(0.5, 0.5, 0.5);
        let others: Vec<i32> = self
            .orbs
            .values()
            .filter(|o| {
                (o.id - orb.id) % 40 == 0 && o.value == orb.value && o.bbox().intersects(&area)
            })
            .map(|o| o.id)
            .collect();
        for other in others {
            if let Some(other) = self.orbs.remove(&other) {
                orb.count += other.count;
                orb.age = orb.age.min(other.age);
            }
        }
    }

    /// `ExperienceOrb.followNearbyPlayer`.
    fn follow_nearby_player(&mut self, orb: &mut XpOrb) {
        let usable =
            |p: &super::Player| !p.closing && !p.dead && p.game_mode != GameMode::Spectator;
        let keeps = orb.following.is_some_and(|uuid| {
            self.players.iter().any(|p| {
                p.here && p.profile.uuid == uuid
                    && p.game_mode != GameMode::Spectator
                    && dist_sq(p.position, orb.position)
                        <= MAX_FOLLOW_DISTANCE * MAX_FOLLOW_DISTANCE
            })
        });
        if !keeps {
            orb.following = self
                .players
                .iter()
                .filter(|p| usable(p))
                .map(|p| (dist_sq(p.position, orb.position), p))
                .filter(|(d, _)| *d < MAX_FOLLOW_DISTANCE * MAX_FOLLOW_DISTANCE)
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, p)| p.profile.uuid);
        }
        let Some(target) = orb
            .following
            .and_then(|uuid| self.players.iter().find(|p| p.profile.uuid == uuid))
        else {
            orb.following = None;
            return;
        };
        let eye = super::mining::eye_height(target.sneaking);
        let delta = [
            target.position.x - orb.position.x,
            target.position.y + eye / 2.0 - orb.position.y,
            target.position.z - orb.position.z,
        ];
        let length = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
        let power = 1.0 - length / MAX_FOLLOW_DISTANCE;
        let pull = normalized(delta).map(|v| v * power * power * 0.1);
        orb.velocity.x += pull[0];
        orb.velocity.y += pull[1];
        orb.velocity.z += pull[2];
    }

    /// Players touching orbs collect them (`ExperienceOrb.playerTouch`).
    fn collect_orbs(&mut self) {
        if self.orbs.is_empty() {
            return;
        }
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if p.closing || p.dead || !p.solid_body() {
                continue;
            }
            let area = player_box(p).inflate(1.0, 0.5, 1.0);
            let touching: Vec<i32> = self
                .orbs
                .iter()
                .filter(|(_, orb)| orb.bbox().intersects(&area))
                .map(|(id, _)| *id)
                .collect();
            for id in touching {
                if self.players[i].take_xp_delay != 0 {
                    break;
                }
                self.collect_orb(i, id);
            }
        }
    }

    fn collect_orb(&mut self, i: usize, id: i32) {
        let Some(value) = self.orbs.get(&id).map(|orb| orb.value) else {
            return;
        };
        self.players[i].take_xp_delay = self.exp_cooldown_after_pickup(i, TAKE_XP_DELAY);
        let collector = self.players[i].entity_id;
        for observer in &mut self.players {
            if observer.visible.contains(&id) {
                observer.send(ViewUpdate::ItemPickup {
                    item: id,
                    collector,
                    count: 1,
                });
            }
        }
        let remaining = self.repair_player_items(i, id, value);
        if remaining > 0 {
            self.give_xp_points(i, remaining);
        }
        if let Some(orb) = self.orbs.get_mut(&id) {
            orb.count -= 1;
            if orb.count == 0 {
                self.orbs.remove(&id);
            }
        }
    }

    // ---- sources ----

    /// `Block.tryDropExperience` for a block mined by player `i` with the correct tool.
    pub(super) fn drop_block_experience(&mut self, i: usize, pos: BlockPos, state: BlockState) {
        let amount = self.roll_block_experience(i, state);
        self.pop_block_experience(pos, amount);
    }

    /// `Block.popExperience`: orbs for `amount` points at the block's centre.
    pub(super) fn pop_block_experience(&mut self, pos: BlockPos, amount: i32) {
        let centre = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + 0.5,
            z: f64::from(pos.z) + 0.5,
        };
        self.award_experience(centre, [0.0; 3], amount);
    }

    /// `Block.getExpDrop` for a block player `i` breaks: the points it pays (0 for most blocks).
    pub(super) fn roll_block_experience(&mut self, i: usize, state: BlockState) -> i32 {
        let silk = self.held_item(i).is_some_and(|stack| {
            super::inventory::enchant_level(stack, "minecraft:silk_touch") > 0
        });
        self.roll_experience_of(state, silk)
    }

    /// The points a destroyed block pays (`tryDropExperience`, `SpawnerBlock.spawnAfterBreak`).
    pub(super) fn roll_experience_of(&mut self, state: BlockState, silk: bool) -> i32 {
        let Some(name) = blocks::name(state) else {
            return 0;
        };
        if name == "minecraft:spawner" {
            // Not affected by Silk Touch: `popExperience` directly.
            return (15 + self.rng.below(15) + self.rng.below(15)) as i32;
        }
        let Some((min, max)) = block_experience_range(name) else {
            return 0;
        };
        if silk {
            return 0;
        }
        (min + self.rng.below(max - min + 1)) as i32
    }

    /// The points a mob gives when a player kills it (`getBaseExperienceReward`).
    pub(super) fn mob_experience(&mut self, name: &str, baby: bool) -> i32 {
        if let Some(reward) = monster_reward(name) {
            if baby
                && matches!(
                    name,
                    "minecraft:zombie"
                        | "minecraft:husk"
                        | "minecraft:drowned"
                        | "minecraft:zombie_villager"
                        | "minecraft:zombified_piglin"
                )
            {
                return (f64::from(reward) * 2.5) as i32;
            }
            return reward;
        }
        if is_animal(name) && !baby {
            return 1 + self.rng.below(3) as i32;
        }
        0
    }

    /// Orbs for a breeding (`Animal.spawnChildFromBreeding`): 1 to 7 points.
    pub(super) fn breeding_experience(&mut self, position: Position) {
        let value = 1 + self.rng.below(7) as i32;
        self.spawn_orb(position, [0.0; 3], value);
    }

    /// Orbs for what a dying player carried; the caller decides whether it keeps its points.
    pub(super) fn drop_death_experience(&mut self, i: usize) {
        let p = &self.players[i];
        if p.game_mode == GameMode::Spectator {
            return;
        }
        let (position, amount) = (p.position, death_experience(p.xp.level));
        self.award_experience(position, [0.0; 3], amount);
    }

    /// The experience of `recipes_used` smelts (`getRecipesToAwardAndPopExperience`), spawned
    /// at `position`.
    pub(super) fn award_smelting_experience(
        &mut self,
        position: Position,
        recipes_used: &BTreeMap<String, u32>,
    ) {
        for amount in self.smelting_points(recipes_used) {
            self.award_experience(position, [0.0; 3], amount);
        }
    }

    /// The experience of each stored recipe, the fraction rolled (`getRecipesToAwardAndPopExperience`).
    fn smelting_points(&mut self, recipes_used: &BTreeMap<String, u32>) -> Vec<i32> {
        let mut points = Vec::new();
        for (name, count) in recipes_used {
            let Some(recipe) = composter_data::recipes::cooking_recipes()
                .iter()
                .find(|r| r.name == name)
            else {
                continue;
            };
            let total = *count as f32 * recipe.experience;
            let mut amount = total.floor() as i32;
            let fraction = total - total.floor();
            if fraction != 0.0 && self.rng.next_f32() < fraction {
                amount += 1;
            }
            points.push(amount);
        }
        points
    }

    /// Player `i` took the result of the furnace it has open: its stored smelts pay out at the
    /// player's position.
    pub(super) fn furnace_result_taken(&mut self, i: usize, result: Option<(u32, u8)>) {
        let Some(pos) = self.open_furnace(i) else {
            return;
        };
        let position = self.players[i].position;
        let used = match self
            .chunks
            .edit(pos.chunk())
            .and_then(|chunk| chunk.block_entity_mut(pos))
        {
            Some(composter_world::BlockEntity::Furnace(furnace)) => {
                std::mem::take(&mut furnace.recipes_used)
            }
            _ => return,
        };
        // `FurnaceExtractEvent`: the experience about to be paid may change.
        let mut points = self.smelting_points(&used);
        if let Some((item, count)) = result
            && self.listening()
        {
            let total: i32 = points.iter().sum();
            let mut nums = vec![
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
                f64::from(count),
                f64::from(total),
            ];
            let strs = vec![
                self.players[i].profile.uuid.to_string(),
                composter_data::items::name(item).unwrap_or("minecraft:air").to_owned(),
            ];
            self.occur("furnace_extract", strs, &mut nums);
            let changed = (nums[4] as i32).max(0);
            if changed != total {
                points = vec![changed];
            }
        }
        for amount in points {
            self.award_experience(position, [0.0; 3], amount);
        }
    }

    /// Resets the experience of a player that died and does not keep it.
    pub(super) fn reset_experience_after_death(&mut self, i: usize) {
        let p = &mut self.players[i];
        let fresh = Experience {
            seed: p.xp.seed,
            ..Experience::default()
        };
        p.xp_dirty |= p.xp != fresh;
        p.xp = fresh;
    }
}

/// Below this the bar does not reach the next level.
const MAX_PROGRESS: f32 = 1.0 - f32::EPSILON;

fn dist_sq(a: Position, b: Position) -> f64 {
    (a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)
}

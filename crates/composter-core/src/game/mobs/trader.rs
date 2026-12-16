//! `WanderingTraderSpawner`: the wandering trader and its two trader llamas.
//!
//! Every 1200 ticks the spawn delay (starting at 24000) loses 1200. At 0 it starts again and the
//! chance goes up by 25 percent points (25 to 75); a roll of `nextInt(100) <= oldChance` tries to
//! spawn: a random player, a 1 in 10 roll, a spot within 48 blocks of the player on the surface
//! and two llamas within 4 blocks of the trader. A success resets the chance to 25. The trader
//! stays 48000 ticks and keeps its wander target at the spawn spot.

use composter_data::entities;
use composter_world::BlockPos;

use super::villager::TRADER_DESPAWN;
use crate::game::Game;
use crate::game::rng::Rng;
use crate::session::Position;

/// Countdown and chance of the spawner (`WanderingTraderData`: `spawn_delay`, `spawn_chance`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::game) struct TraderSpawner {
    /// Ticks until the next check of the chance (`tickDelay`).
    pub tick_delay: i32,
    pub spawn_delay: i32,
    pub spawn_chance: i32,
}

impl Default for TraderSpawner {
    fn default() -> Self {
        Self {
            tick_delay: 1200,
            spawn_delay: 24_000,
            spawn_chance: 25,
        }
    }
}

impl TraderSpawner {
    /// One tick. Returns true when a spawn attempt is due (the caller reports its success with
    /// [`TraderSpawner::spawned`]).
    pub fn tick(&mut self, rng: &mut Rng) -> bool {
        self.tick_delay -= 1;
        if self.tick_delay > 0 {
            return false;
        }
        self.tick_delay = 1200;
        self.spawn_delay -= 1200;
        if self.spawn_delay > 0 {
            return false;
        }
        self.spawn_delay = 24_000;
        let old = self.spawn_chance;
        self.spawn_chance = (self.spawn_chance + 25).clamp(25, 75);
        rng.below(100) as i32 <= old
    }

    /// The attempt succeeded.
    pub fn spawned(&mut self) {
        self.spawn_chance = 25;
    }
}

impl Game {
    pub(in crate::game) fn tick_trader_spawner(&mut self) {
        if !self.rule(composter_world::gamerules::Rule::SpawnWanderingTraders) {
            return;
        }
        let mut spawner = self.mob_world.trader;
        let due = spawner.tick(&mut self.rng);
        if due && self.spawn_wandering_trader().is_some() {
            spawner.spawned();
        }
        self.mob_world.trader = spawner;
    }

    /// `WanderingTraderSpawner.spawn`: returns the trader.
    pub(in crate::game) fn spawn_wandering_trader(&mut self) -> Option<i32> {
        let players: Vec<Position> = self
            .players
            .iter()
            .filter(|p| p.loaded && !p.closing && !p.dead)
            .map(|p| p.position)
            .collect();
        if players.is_empty() {
            return None;
        }
        let player = players[self.rng.below(players.len() as u32) as usize];
        if self.rng.below(10) != 0 {
            return None;
        }
        let origin = BlockPos::new(
            player.x.floor() as i32,
            player.y.floor() as i32,
            player.z.floor() as i32,
        );
        let at = self.trader_spawn_spot(origin, 48)?;
        let kind = entities::id("minecraft:wandering_trader")?;
        let trader = self.spawn_mob(kind, at)?;
        let spot = BlockPos::new(at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32);
        let m = self.mobs.get_mut(&trader)?;
        m.persistence_required = true;
        if let Some(npc) = m.npc.as_deref_mut() {
            npc.despawn_delay = TRADER_DESPAWN;
            npc.wander_target = Some(origin);
            npc.home = Some(spot);
        }
        if let Some(llama) = entities::id("minecraft:trader_llama") {
            for _ in 0..2 {
                for _ in 0..10 {
                    let near = Position {
                        x: at.x + f64::from(self.rng.below(9)) - 4.0,
                        y: at.y,
                        z: at.z + f64::from(self.rng.below(9)) - 4.0,
                    };
                    if let Some(l) = self.spawn_mob(llama, near) {
                        // 	ryToSpawnLlamaFor: the llama is led by the trader.
                        let holder = self.mobs.get(&trader).map(|t| t.uuid);
                        let m = self.mobs.get_mut(&l).unwrap();
                        m.persistence_required = true;
                        if let Some(uuid) = holder {
                            m.common.extra.insert(
                                "leash",
                                composter_nbt::Tag::IntArray(super::pets::uuid_to_ints(uuid)),
                            );
                        }
                        break;
                    }
                }
            }
        }
        Some(trader)
    }

    /// `findSpawnPositionNear`: a surface spot within `radius` of `origin` (10 tries).
    fn trader_spawn_spot(&mut self, origin: BlockPos, radius: i32) -> Option<Position> {
        for _ in 0..10 {
            let x = origin.x + self.rng.below(radius as u32 * 2) as i32 - radius;
            let z = origin.z + self.rng.below(radius as u32 * 2) as i32 - radius;
            let Some(y) = self.surface_y(x, z) else {
                continue;
            };
            let at = Position {
                x: f64::from(x) + 0.5,
                y: f64::from(y),
                z: f64::from(z) + 0.5,
            };
            if self.chunks.is_loaded(BlockPos::new(x, y, z).chunk()) {
                return Some(at);
            }
        }
        None
    }
}

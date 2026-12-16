//! Pillager patrols (`PatrolSpawner`, `PatrollingMonster.LongDistancePatrolGoal`).
//!
//! Every 12000 + `nextInt(1200)` ticks (the `spawn_patrols` rule, monsters allowed, daylight)
//! there is a 1 in 5 chance to pick a random player who is more than 2 sections from a village
//! and spawn `ceil(effective difficulty) + 1` pillagers 24 to 47 blocks away on each axis; the
//! first is the leader with the banner. Patrols cannot start in the first 120000 ticks of the
//! world and not on mushroom fields. A patrolling mob walks in 10 block steps towards the
//! `patrol_target` of its leader (a point up to 500 blocks away that is re-rolled when reached);
//! a patrol member with nobody within 16 blocks stops patrolling.

use composter_data::entities;
use composter_world::{BlockPos, Difficulty};

use super::raids::is_raider_kind;
use super::species::{Walk, dist2};
use crate::game::Game;
use crate::session::{GameMode, Position};

/// `Timelines.EARLY_GAME`: no patrols while the world is younger than this.
const EARLY_GAME_TICKS: u64 = 120_000;

/// `Vec3.yRot` (the angle is in radians, even where vanilla passes `90.0F`).
fn y_rot(v: [f64; 3], angle: f64) -> [f64; 3] {
    let (sin, cos) = angle.sin_cos();
    [v[0] * cos + v[2] * sin, v[1], v[2] * cos - v[0] * sin]
}

impl Game {
    /// `PatrolSpawner.tick`.
    pub(in crate::game) fn tick_patrol_spawner(&mut self) {
        if !self.rule(composter_world::gamerules::Rule::SpawnPatrols)
            || !self.rule(composter_world::gamerules::Rule::SpawnMonsters)
            || self.world.difficulty == Difficulty::Peaceful
        {
            return;
        }
        self.mob_world.patrol_next_tick -= 1;
        if self.mob_world.patrol_next_tick > 0 {
            return;
        }
        self.mob_world.patrol_next_tick += 12_000 + self.rng.below(1200) as i32;
        if self.sky_darkness() >= 4 || self.rng.below(5) != 0 {
            return;
        }
        let players: Vec<usize> = (0..self.players.len())
            .filter(|&i| {
                let p = &self.players[i];
                p.here && p.loaded && !p.dead && !p.closing
            })
            .collect();
        if players.is_empty() {
            return;
        }
        let player = players[self.rng.below(players.len() as u32) as usize];
        if self.players[player].game_mode == GameMode::Spectator {
            return;
        }
        let origin = self.players[player].position;
        let origin = BlockPos::new(
            origin.x.floor() as i32,
            origin.y.floor() as i32,
            origin.z.floor() as i32,
        );
        if self.village_near(origin, 40, 24) {
            return;
        }
        let x = (24 + self.rng.below(24) as i32) * if self.rng.below(2) == 0 { 1 } else { -1 };
        let z = (24 + self.rng.below(24) as i32) * if self.rng.below(2) == 0 { 1 } else { -1 };
        let (mut sx, mut sz) = (origin.x + x, origin.z + z);
        if !self.chunks.is_loaded(BlockPos::new(sx, origin.y, sz).chunk()) {
            return;
        }
        if self.world.age < EARLY_GAME_TICKS {
            return;
        }
        if self
            .biome_at(BlockPos::new(sx, origin.y, sz))
            .is_some_and(|b| b == "minecraft:mushroom_fields")
        {
            return;
        }
        // `getEffectiveDifficulty`: the regional difficulty is not modelled; the base is used.
        let group = self.difficulty_id() + 1;
        for i in 0..group {
            let Some(y) = self.column_top(sx, sz) else {
                break;
            };
            let at = BlockPos::new(sx, y, sz);
            if !self.spawn_patrol_member(at, i == 0) && i == 0 {
                break;
            }
            sx += self.rng.below(5) as i32 - self.rng.below(5) as i32;
            sz += self.rng.below(5) as i32 - self.rng.below(5) as i32;
        }
    }

    /// `PatrolSpawner.spawnPatrolMember`.
    fn spawn_patrol_member(&mut self, at: BlockPos, leader: bool) -> bool {
        let Some(kind) = entities::id("minecraft:pillager") else {
            return false;
        };
        let free = self
            .state_at(at)
            .is_some_and(|s| !composter_data::blocks::is_solid(s) && composter_data::blocks::fluid(s).is_none());
        let ground = self
            .state_at(BlockPos::new(at.x, at.y - 1, at.z))
            .is_some_and(composter_data::blocks::is_solid);
        // `checkPatrollingMonsterSpawnRules`: no block light over 8.
        let lit = self.light_levels(at).is_some_and(|(_, block)| block > 8);
        if !free || !ground || lit {
            return false;
        }
        let position = Position {
            x: f64::from(at.x) + 0.5,
            y: f64::from(at.y),
            z: f64::from(at.z) + 0.5,
        };
        let Some(id) = self.spawn_mob(kind, position) else {
            return false;
        };
        let target = leader.then(|| self.random_patrol_target(at));
        let m = self.mobs.get_mut(&id).unwrap();
        m.beh.patrolling = true;
        if leader {
            m.beh.patrol_leader = true;
            m.beh.patrol_target = target;
            m.set_equipment("head", "minecraft:white_banner");
        }
        true
    }

    /// `PatrollingMonster.findPatrolTarget`: up to 500 blocks away on both axes.
    fn random_patrol_target(&mut self, from: BlockPos) -> [i32; 3] {
        [
            from.x - 500 + self.rng.below(1000) as i32,
            from.y,
            from.z - 500 + self.rng.below(1000) as i32,
        ]
    }

    /// `LongDistancePatrolGoal.tick` for a patrolling mob with nothing to fight. True when
    /// the patrol moved it this tick.
    pub(in crate::game) fn tick_patrol(&mut self, id: i32) -> bool {
        let (position, leader, patrolling, target) = {
            let m = &self.mobs[&id];
            (m.position, m.beh.patrol_leader, m.beh.patrolling, m.beh.patrol_target)
        };
        if !patrolling {
            return false;
        }
        let companions: Vec<i32> = self
            .nearby_mobs(id, 16.0, |m| {
                is_raider_kind(m.name) && m.beh.raid_id.is_none()
            })
            .into_iter()
            .map(|(f, _)| f.id)
            .collect();
        if companions.is_empty() {
            self.mobs.get_mut(&id).unwrap().beh.patrolling = false;
            return false;
        }
        let Some(target) = target else {
            if leader {
                let from = BlockPos::new(
                    position.x.floor() as i32,
                    position.y.floor() as i32,
                    position.z.floor() as i32,
                );
                let t = self.random_patrol_target(from);
                self.mobs.get_mut(&id).unwrap().beh.patrol_target = Some(t);
            }
            return false;
        };
        let goal = [
            f64::from(target[0]) + 0.5,
            f64::from(target[1]),
            f64::from(target[2]) + 0.5,
        ];
        let reached = dist2(
            position,
            Position {
                x: goal[0],
                y: goal[1],
                z: goal[2],
            },
        )
        .sqrt()
            < 10.0;
        if leader && reached {
            let from = BlockPos::new(
                position.x.floor() as i32,
                position.y.floor() as i32,
                position.z.floor() as i32,
            );
            let t = self.random_patrol_target(from);
            self.mobs.get_mut(&id).unwrap().beh.patrol_target = Some(t);
            return false;
        }
        // A new 10 block step once the last one was reached (or after 3 seconds).
        let stale = {
            let m = &self.mobs[&id];
            m.beh.patrol_dest.is_none_or(|d| {
                dist2(position, Position { x: d[0], y: d[1], z: d[2] }) < 4.0
                    || self.ticks.saturating_sub(m.beh.patrol_dest_at) > 60
            })
        };
        if stale {
            let rel = [position.x - goal[0], 0.0, position.z - goal[2]];
            let turned = y_rot(rel, 90.0);
            let around = [goal[0] + turned[0] * 0.4, 0.0, goal[2] + turned[2] * 0.4];
            let mut dir = [around[0] - position.x, around[2] - position.z];
            let len = dir[0].hypot(dir[1]).max(1.0e-6);
            dir = [dir[0] / len * 10.0, dir[1] / len * 10.0];
            let dest = [position.x + dir[0], position.y, position.z + dir[1]];
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.patrol_dest = Some(dest);
            m.beh.patrol_dest_at = self.ticks;
            if leader {
                let block = [
                    dest[0].floor() as i32,
                    position.y.floor() as i32,
                    dest[2].floor() as i32,
                ];
                for c in companions {
                    let cm = self.mobs.get_mut(&c).unwrap();
                    cm.beh.patrol_target = Some(block);
                    cm.beh.patrolling = true;
                }
            }
        }
        let dest = self.mobs[&id].beh.patrol_dest.unwrap();
        let modifier = if leader { 0.595 } else { 0.7 };
        let goal = Position {
            x: dest[0],
            y: dest[1],
            z: dest[2],
        };
        let heading = self.steer_heading(id, goal, modifier, false).0;
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.55 * modifier;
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
        true
    }
}

#[cfg(test)]
mod tests {
    use super::y_rot;

    #[test]
    fn y_rot_matches_vec3() {
        let v = y_rot([1.0, 2.0, 0.0], std::f64::consts::FRAC_PI_2);
        assert!((v[0]).abs() < 1.0e-12 && (v[2] + 1.0).abs() < 1.0e-12 && v[1] == 2.0);
    }
}

//! /spreadplayers: plan every group first; no entity moves if placement fails.

use std::collections::HashMap;

use composter_world::{BlockPos, Position};

use super::{CommandSource, Game, MAX_HORIZONTAL, parse_coord, selector::Ent, syntax::java_float};
use crate::extension::TeleportCause;

const MAX_ROUNDS: usize = 10_000;
// Bound work on the world thread even for a huge @e or a large empty target
// region. The Java loop limit alone does not bound its quadratic inner scan.
const PAIR_BUDGET: usize = 8_000_000;
const COLUMN_BUDGET: usize = 4096;
const LOAD_BUDGET: usize = 16;

#[derive(Clone, Copy)]
struct Point {
    x: f64,
    z: f64,
}

impl Point {
    fn distance(self, other: Self) -> f64 {
        ((self.x - other.x).powi(2) + (self.z - other.z).powi(2)).sqrt()
    }
}

struct Area {
    lo: Point,
    hi: Point,
    separation: f64,
    top: i32,
}

impl Area {
    fn random(&self, g: &mut Game) -> Point {
        Point {
            x: g.rng.range(self.lo.x, self.hi.x),
            z: g.rng.range(self.lo.z, self.hi.z),
        }
    }

    // Relax in place: adjacent positions in the same pass see the moves
    // already made. Retry coincident points instead of normalizing zero.
    fn separate(&self, g: &mut Game, points: &mut [Point]) -> (bool, f64) {
        let mut changed = false;
        let mut nearest = f64::INFINITY;
        for i in 0..points.len() {
            let mut p = points[i];
            let (mut dx, mut dz, mut neighbours) = (0.0, 0.0, 0);
            for (j, &q) in points.iter().enumerate() {
                if i == j {
                    continue;
                }
                let gap = p.distance(q);
                nearest = nearest.min(gap);
                if gap < self.separation {
                    dx += p.x - q.x;
                    dz += p.z - q.z;
                    neighbours += 1;
                }
            }
            if neighbours != 0 {
                changed = true;
                dx /= f64::from(neighbours);
                dz /= f64::from(neighbours);
                let length = (dx * dx + dz * dz).sqrt();
                if length > 0.0 {
                    p.x += dx / length;
                    p.z += dz / length;
                } else {
                    p = self.random(g);
                }
            }
            points[i] = Point {
                x: p.x.clamp(self.lo.x, self.hi.x),
                z: p.z.clamp(self.lo.z, self.hi.z),
            };
        }
        (changed, if nearest.is_finite() { nearest } else { 0.0 })
    }

    // Find the first non-air surface with two air blocks above it. An
    // unsafe surface invalidates this column; do not search below a liquid.
    fn landing(&self, g: &Game, x: i32, z: i32) -> Option<i32> {
        let (min_y, max_y) = g.chunks.y_range;
        let top = self.top.min(max_y);
        let air = |y| {
            y >= max_y
                || g.block_at(BlockPos::new(x, y, z))
                    .is_some_and(|s| s.is_air())
        };
        let (mut head, mut feet) = (air(top + 1), air(top));
        for y in (min_y..top).rev() {
            let state = g.block_at(BlockPos::new(x, y, z))?;
            if !state.is_air() && feet && head {
                return (!crate::game::fluids::is_liquid_block(state)
                    && composter_data::tags::block_has_tag(state, "entities_can_teleport_to"))
                .then_some(y + 1);
            }
            (head, feet) = (feet, state.is_air());
        }
        None
    }

    fn plan(&self, g: &mut Game, count: usize) -> Result<Vec<(Position, f64)>, f64> {
        let rounds = MAX_ROUNDS.min(PAIR_BUDGET / count.saturating_mul(count).max(1));
        if rounds == 0 {
            return Err(0.0);
        }
        let mut points: Vec<Point> = (0..count).map(|_| self.random(g)).collect();
        let mut columns = HashMap::new();
        let mut loads = 0;
        let mut nearest = 0.0;
        let mut spots = Vec::with_capacity(count);
        for _ in 0..rounds {
            let (changed, gap) = self.separate(g, &mut points);
            nearest = gap;
            if changed {
                continue;
            }
            spots.clear();
            for p in &mut points {
                let (x, z) = (p.x.floor() as i32, p.z.floor() as i32);
                let y = if let Some(&cached) = columns.get(&(x, z)) {
                    cached
                } else {
                    if columns.len() == COLUMN_BUDGET {
                        return Err(nearest);
                    }
                    let chunk = BlockPos::new(x, 0, z).chunk();
                    if !g.chunks.is_loaded(chunk) {
                        if loads == LOAD_BUDGET {
                            return Err(nearest);
                        }
                        loads += 1;
                        if !g.chunks.ensure(chunk) {
                            return Err(nearest);
                        }
                    }
                    let y = self.landing(g, x, z);
                    columns.insert((x, z), y);
                    y
                };
                if let Some(y) = y {
                    spots.push(Position {
                        x: f64::from(x) + 0.5,
                        y: f64::from(y),
                        z: f64::from(z) + 0.5,
                    });
                } else {
                    *p = self.random(g);
                }
            }
            if spots.len() == count {
                return Ok(spots
                    .into_iter()
                    .enumerate()
                    .map(|(i, pos)| {
                        let distance = points
                            .iter()
                            .enumerate()
                            .filter(|(j, _)| *j != i)
                            .map(|(_, &p)| p.distance(points[i]))
                            .fold(f64::MAX, f64::min);
                        (pos, distance)
                    })
                    .collect());
            }
        }
        Err(nearest)
    }
}

impl Game {
    pub(in crate::game) fn cmd_spreadplayers(&mut self, source: CommandSource, rest: &str) {
        match self.spread_players(source, rest) {
            Ok((message, count)) => {
                self.reply_success(source, message, true);
                self.finish(count, true);
            }
            Err(message) => self.fail(source, message),
        }
    }

    fn spread_players(
        &mut self,
        source: CommandSource,
        rest: &str,
    ) -> Result<(String, i32), String> {
        let words: Vec<_> = rest.split_whitespace().collect();
        let [x, z, distance, range, tail @ ..] = words.as_slice() else {
            return Err("Incorrect argument for command".into());
        };
        let exec = self.ctx(source);
        let center = |s: &str, origin| -> Result<f32, String> {
            let offset = if s.starts_with('~') || s.contains('.') {
                0.0
            } else {
                0.5
            };
            Ok((parse_coord(s, Some(origin))? + offset) as f32)
        };
        let (cx, cz) = (center(x, exec.pos.x)?, center(z, exec.pos.z)?);
        let number = |s: &str| {
            s.parse::<f32>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| format!("Invalid float '{s}'"))
        };
        let (spread, range) = (number(distance)?, number(range)?);
        if spread < 0.0 || range < 1.0 {
            return Err("Incorrect argument for command".into());
        }
        let (top, teams, selector) = match tail {
            [teams, target] => (self.chunks.y_range.1 - 1, *teams, *target),
            ["under", h, teams, target] => (
                h.parse::<i32>().map_err(|_| "Expected integer")?,
                *teams,
                *target,
            ),
            _ => return Err("Incorrect argument for command".into()),
        };
        let teams = teams.parse::<bool>().map_err(|_| "Expected bool")?;
        let targets = self.select(source, selector, false)?;
        let min = self.chunks.y_range.0;
        if top < min {
            return Err(format!(
                "Invalid maxHeight {top}; expected higher than world minimum {min}"
            ));
        }
        if targets.iter().any(|e| matches!(e, Ent::Stand(_))) {
            return Err("This entity cannot be teleported".into());
        }
        let area = Area {
            lo: Point {
                x: f64::from(cx - range),
                z: f64::from(cz - range),
            },
            hi: Point {
                x: f64::from(cx + range),
                z: f64::from(cz + range),
            },
            separation: f64::from(spread),
            top,
        };
        if [area.lo.x, area.lo.z, area.hi.x, area.hi.z]
            .iter()
            .any(|v| !v.is_finite() || v.abs() > MAX_HORIZONTAL)
        {
            return Err("Position is outside the world".into());
        }

        // Java groups non-players and teamless players under the same null
        // key. Entity scoreboard membership alone does not create a group.
        let mut keys = HashMap::new();
        let mut assignments = Vec::with_capacity(targets.len());
        for (i, &e) in targets.iter().enumerate() {
            let group = if teams {
                let key = match e {
                    Ent::Player(_) => self
                        .world
                        .scoreboard
                        .team_of(&self.ent_holder(e))
                        .map(|t| t.name.clone()),
                    _ => None,
                };
                let next = keys.len();
                *keys.entry(key).or_insert(next)
            } else {
                i
            };
            assignments.push(group);
        }
        let count = if teams { keys.len() } else { targets.len() };
        let noun = if teams { "team(s)" } else { "entity/entities" };
        let summary = format!(
            "{count} {noun} around {}, {}",
            java_float(cx),
            java_float(cz)
        );
        let spots = area.plan(self, count).map_err(|gap| {
            format!("Could not spread {summary} (too many entities for space - try using spread of at most {gap:.2})")
        })?;
        let mut sum = 0.0;
        for (&e, &index) in targets.iter().zip(&assignments) {
            let (position, gap) = spots[index];
            sum += gap;
            self.apply_spread(e, position, exec.dim)?;
        }
        // The feedback is per entity, while the result is per group. With
        // several entities but only one group, Java's sum overflows to Infinity.
        let mean = if targets.len() < 2 {
            0.0
        } else {
            sum / targets.len() as f64
        };
        let average = if mean.is_infinite() {
            "Infinity".to_owned()
        } else {
            format!("{mean:.2}")
        };
        Ok((
            format!("Spread {summary} with an average distance of {average} block(s) apart"),
            count as i32,
        ))
    }

    fn apply_spread(
        &mut self,
        e: Ent,
        position: Position,
        dim: composter_world::Dimension,
    ) -> Result<(), String> {
        let missing = "No entity was found";
        let rider = match e {
            Ent::Player(u) => self.players[self.player_index(u).ok_or(missing)?].entity_id,
            Ent::Mob(id) | Ent::Item(id) | Ent::Special(id) => id,
            Ent::Stand(_) => return Err("This entity cannot be teleported".into()),
        };
        if self.rides.vehicle(rider).is_some() && !self.dismount_entity(rider) {
            return Err("Unable to dismount target".into());
        }
        match e {
            Ent::Player(u) => {
                let i = self.player_index(u).ok_or(missing)?;
                if !self.teleport_evented(
                    i,
                    dim,
                    position,
                    self.players[i].rotation,
                    TeleportCause::Command,
                ) {
                    return Err("Teleport was cancelled".into());
                }
            }
            Ent::Mob(id) => {
                let mob = self.mobs.get_mut(&id).ok_or(missing)?;
                mob.position = position;
                mob.on_ground = false;
            }
            Ent::Item(id) => {
                let item = self.items.get_mut(&id).ok_or(missing)?;
                item.position = position;
                item.on_ground = false;
            }
            Ent::Special(id) => self.specials.get_mut(&id).ok_or(missing)?.position = position,
            Ent::Stand(_) => return Err("This entity cannot be teleported".into()),
        }
        Ok(())
    }
}

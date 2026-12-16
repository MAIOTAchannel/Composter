//! Soft separation for physical bodies. Resolve horizontal contact on the server,
//! independently of cramming damage, and clip every correction against terrain.

use std::collections::HashMap;

use super::Game;
use super::hanging::Decor;
use super::items::player_box;
use super::phys::{Bx, collide, swept};
use crate::session::{Position, Velocity, ViewUpdate};

const CELL: f64 = 4.0;
const SKIN: f64 = 1e-5;
const MAX_STEP: f64 = 0.22;
const PASSES: usize = 2;
const MAX_NEIGHBOURS: usize = 48;

#[derive(Clone, Copy)]
enum Body {
    Player(usize),
    Mob(i32),
    Obstacle,
}

struct Contact {
    id: i32,
    kind: Body,
    bounds: Bx,
    moved: [f64; 3],
}

impl Contact {
    fn new(id: i32, kind: Body, bounds: Bx) -> Option<Self> {
        (0..3)
            .all(|i| {
                bounds.min[i].is_finite()
                    && bounds.max[i].is_finite()
                    && bounds.max[i] > bounds.min[i]
                    && bounds.max[i] - bounds.min[i] <= 128.0
            })
            .then_some(Self {
                id,
                kind,
                bounds,
                moved: [0.0; 3],
            })
    }

    fn is_fixed(&self) -> bool {
        matches!(self.kind, Body::Obstacle)
    }

    fn shift(&mut self, game: &Game, axis: usize, wanted: f64, obstacles: &mut Vec<Bx>) -> f64 {
        if self.is_fixed() || wanted.abs() <= SKIN / 8.0 {
            return 0.0;
        }
        let mut motion = [0.0; 3];
        motion[axis] = (self.moved[axis] + wanted).clamp(-MAX_STEP, MAX_STEP) - self.moved[axis];
        if motion[axis].abs() <= SKIN / 8.0 {
            return 0.0;
        }
        obstacles.clear();
        game.gather_collision(&swept(&self.bounds, motion), None, obstacles);
        let moved = collide(&self.bounds, motion, obstacles);
        self.bounds = self.bounds.translate(moved);
        self.moved[axis] += moved[axis];
        moved[axis].abs()
    }
}

fn cells(bx: Bx) -> impl Iterator<Item = (i32, i32)> {
    let cell = |v: f64| (v / CELL).floor() as i32;
    let min_x = cell(bx.min[0]);
    let max_x = cell(bx.max[0]);
    let min_z = cell(bx.min[2]);
    let max_z = cell(bx.max[2]);
    (min_x..=max_x).flat_map(move |x| (min_z..=max_z).map(move |z| (x, z)))
}

fn axis_contact(a: Bx, b: Bx, axis: usize) -> (f64, f64) {
    let toward_positive = a.max[axis] - b.min[axis];
    let toward_negative = b.max[axis] - a.min[axis];
    if toward_positive <= toward_negative {
        (toward_positive, 1.0)
    } else {
        (toward_negative, -1.0)
    }
}

fn resolve_pair(game: &Game, a: &mut Contact, b: &mut Contact, obstacles: &mut Vec<Bx>) {
    if (a.is_fixed() && b.is_fixed()) || !a.bounds.intersects(&b.bounds) {
        return;
    }
    let first = if axis_contact(a.bounds, b.bounds, 0).0 <= axis_contact(a.bounds, b.bounds, 2).0 {
        0
    } else {
        2
    };
    for axis in [first, 2 - first] {
        let (overlap, sign) = axis_contact(a.bounds, b.bounds, axis);
        let distance = overlap + SKIN;
        let share = if b.is_fixed() {
            distance
        } else {
            distance / 2.0
        };
        let da = a.shift(game, axis, -sign * share, obstacles);
        let db = b.shift(game, axis, sign * (distance - da).max(0.0), obstacles);
        let unfilled = (distance - da - db).max(0.0);
        let extra = a.shift(game, axis, -sign * unfilled, obstacles);
        // If we made useful progress, let the next pass/tick finish separating
        // on the same axis. Try the other axis only when pinned between walls.
        if da + db + extra > SKIN {
            return;
        }
    }
}

impl Game {
    /// Resolve nearby physical bodies in the currently active dimension. Seats
    /// move with their vehicle and never collide with their own mount.
    pub(super) fn tick_entity_contact(&mut self) {
        let mut bodies = Vec::new();
        for (i, p) in self.players.iter().enumerate() {
            if p.loaded
                && p.solid_body()
                && !p.dead
                && !p.closing
                && p.sleeping.is_none()
                // Do not overwrite knockback or another explicit velocity.
                && !p.velocity_sent_this_tick
                && !p.corrected_this_tick
                && p.last_teleport_tick != Some(self.ticks)
                && self.rides.vehicle(p.entity_id).is_none()
            {
                bodies.extend(Contact::new(p.entity_id, Body::Player(i), player_box(p)));
            }
        }
        for (&id, mob) in &self.mobs {
            if mob.alive()
                && mob.name() != "minecraft:ender_dragon"
                && self.rides.vehicle(id).is_none()
            {
                bodies.extend(Contact::new(id, Body::Mob(id), mob.bbox()));
            }
        }
        // Do not knock carts off their rails or move seats out from under
        // riders. Vehicles and ordinary stands still displace living bodies.
        for (&id, vehicle) in &self.vehicles {
            if self.rides.vehicle(id).is_none() {
                bodies.extend(Contact::new(id, Body::Obstacle, vehicle.bbox()));
            }
        }
        for (&id, hanging) in &self.hangings {
            if let Decor::ArmorStand(stand) = &hanging.decor
                && !stand.marker
                && !stand.invisible
            {
                bodies.extend(Contact::new(id, Body::Obstacle, stand.bbox()));
            }
        }

        if bodies.len() < 2 {
            return;
        }
        bodies.sort_unstable_by_key(|b| b.id);
        let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (n, b) in bodies.iter().enumerate() {
            for cell in cells(b.bounds.inflate(MAX_STEP, 0.0, MAX_STEP)) {
                grid.entry(cell).or_default().push(n);
            }
        }

        let mut obstacles = Vec::new();
        let mut nearby = Vec::new();
        for _ in 0..PASSES {
            for i in 0..bodies.len() {
                nearby.clear();
                for cell in cells(bodies[i].bounds) {
                    if let Some(indices) = grid.get(&cell) {
                        let start = indices.partition_point(|&j| j <= i);
                        nearby.extend(indices[start..].iter().copied().take(MAX_NEIGHBOURS));
                    }
                }
                nearby.sort_unstable();
                nearby.dedup();
                for &j in nearby.iter().take(MAX_NEIGHBOURS) {
                    let (before, after) = bodies.split_at_mut(j);
                    resolve_pair(self, &mut before[i], &mut after[0], &mut obstacles);
                }
            }
        }

        for contact in bodies {
            let [x, _, z] = contact.moved;
            if x.abs() <= SKIN / 8.0 && z.abs() <= SKIN / 8.0 {
                continue;
            }
            let translate = |p: Position| Position {
                x: p.x + x,
                z: p.z + z,
                ..p
            };
            match contact.kind {
                Body::Player(i) => {
                    let p = &mut self.players[i];
                    p.position = translate(p.position);
                    if p.center != Some(p.position.chunk()) {
                        p.view_dirty = true;
                    }
                    // Contact is a small physical impulse, not a teleport. In
                    // particular, it must not discard Bedrock input awaiting
                    // reconciliation or put Java into a teleport-ack barrier.
                    let dy = p.position.y - p.move_origin.y;
                    p.send(ViewUpdate::Velocity(Velocity {
                        x,
                        y: if p.on_ground {
                            0.0
                        } else {
                            dy.clamp(-3.9, 3.9)
                        },
                        z,
                    }));
                }
                Body::Mob(id) => {
                    if let Some(mob) = self.mobs.get_mut(&id) {
                        mob.position = translate(mob.position);
                    }
                }
                Body::Obstacle => {}
            }
        }
    }
}

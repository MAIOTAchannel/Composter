//! Minecart motion on rails: `AbstractMinecart.tick`, `moveAlongTrack`, `comeOffTrack` and
//! `getPos` of the default (old) minecart behaviour (`OldMinecartBehavior`).
//!
//! Pure over [`CartWorld`], so the slope and powered-rail physics are deterministic tests.

use composter_world::BlockPos;

use crate::game::rails::{Rail, RailKind, RailWorld, Shape};

/// Gravity per tick (`AbstractMinecart.getDefaultGravity`).
pub const GRAVITY: f64 = 0.04;

/// What the cart physics asks of the world beyond the rails.
pub(in crate::game) trait CartWorld: RailWorld {
    /// `isRedstoneConductor`: a block that a stopped cart on a powered rail is pushed away from.
    fn conductor(&self, pos: BlockPos) -> bool;
    /// A full solid cell a cart cannot enter.
    fn solid(&self, pos: BlockPos) -> bool;
}

/// `applyNaturalSlowdown` of the cart kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::game) enum Slowdown {
    /// `AbstractMinecart`: 0.997 with a rider, 0.96 without; 0.95 in water.
    Plain,
    /// `AbstractMinecartContainer`: `keep` (0.98 plus 0.001 per empty signal step, 0.95 times
    /// that in water) on both axes.
    Container { keep: f32 },
    /// `MinecartFurnace`: the cart pushes itself along `CartBody::push`.
    Furnace,
}

/// The part of a minecart the motion changes.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::game) struct CartBody {
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub on_ground: bool,
    /// Whether the cart carries something (`isVehicle`): it keeps more speed and moves 0.75 of
    /// its velocity per tick.
    pub loaded: bool,
    /// A player rider's own input motion (`Player.getKnownMovement`), nudging a stopped cart.
    pub rider_push: Option<[f64; 2]>,
    pub in_water: bool,
    /// `minecartMaxSpeed` game rule divided by 20 (0.4 by default), already halved in water.
    pub max_speed: f64,
    /// The solid cell the last move ran into (horizontalCollision); read and cleared by the game each tick.
    pub hit_block: Option<BlockPos>,
    pub slowdown: Slowdown,
    /// `MinecartFurnace.push`.
    pub push: [f64; 3],
    /// Bukkit `Minecart.setSlowWhenEmpty` (an empty cart slows by 0.96 per tick instead of 0.997).
    pub slow_when_empty: bool,
    /// Bukkit `getFlyingVelocityMod` (a cart off the rails in the air) and `getDerailedVelocityMod`
    /// (on the ground), applied per axis.
    pub flying_mod: [f64; 3],
    pub derailed_mod: [f64; 3],
    /// Bukkit `getPoweredRailAccelerationMultiplier`.
    pub rail_accel: f64,
}

impl CartBody {
    pub fn new(pos: [f64; 3]) -> CartBody {
        CartBody {
            pos,
            vel: [0.0; 3],
            yaw: 0.0,
            on_ground: false,
            loaded: false,
            rider_push: None,
            in_water: false,
            max_speed: 0.4,
            hit_block: None,
            slowdown: Slowdown::Plain,
            push: [0.0; 3],
            slow_when_empty: true,
            flying_mod: [0.95; 3],
            derailed_mod: [0.5; 3],
            rail_accel: 1.0,
        }
    }

    pub fn horizontal_speed(&self) -> f64 {
        self.vel[0].hypot(self.vel[2])
    }

    fn block(&self) -> BlockPos {
        BlockPos::new(
            self.pos[0].floor() as i32,
            self.pos[1].floor() as i32,
            self.pos[2].floor() as i32,
        )
    }
}

/// `getPos(x, y, z)`: the point on the rail under `(x, y, z)`, with the slope applied.
pub(in crate::game) fn rail_point(world: &dyn RailWorld, x: f64, y: f64, z: f64) -> Option<[f64; 3]> {
    let (xt, mut yt, zt) = (x.floor() as i32, y.floor() as i32, z.floor() as i32);
    if world.rail(BlockPos::new(xt, yt - 1, zt)).is_some() {
        yt -= 1;
    }
    let rail = world.rail(BlockPos::new(xt, yt, zt))?;
    let [e0, e1] = rail.shape.exits();
    let x0 = f64::from(xt) + 0.5 + f64::from(e0[0]) * 0.5;
    let y0 = f64::from(yt) + 0.0625 + f64::from(e0[1]) * 0.5;
    let z0 = f64::from(zt) + 0.5 + f64::from(e0[2]) * 0.5;
    let x1 = f64::from(xt) + 0.5 + f64::from(e1[0]) * 0.5;
    let y1 = f64::from(yt) + 0.0625 + f64::from(e1[1]) * 0.5;
    let z1 = f64::from(zt) + 0.5 + f64::from(e1[2]) * 0.5;
    let xd = x1 - x0;
    let yd = (y1 - y0) * 2.0;
    let zd = z1 - z0;
    let progress = if xd == 0.0 {
        z - f64::from(zt)
    } else if zd == 0.0 {
        x - f64::from(xt)
    } else {
        ((x - x0) * xd + (z - z0) * zd) * 2.0
    };
    let mut out = [x0 + xd * progress, y0 + yd * progress, z0 + zd * progress];
    if yd < 0.0 {
        out[1] += 1.0;
    }
    if yd > 0.0 {
        out[1] += 0.5;
    }
    Some(out)
}

/// One tick of `AbstractMinecart.tick` for the physical part. Returns the rail the cart was on
/// (for activator and detector handling), if any.
pub(in crate::game) fn tick(world: &dyn CartWorld, body: &mut CartBody) -> Option<(BlockPos, Rail)> {
    body.vel[1] -= GRAVITY;
    let mut pos = body.block();
    let under = BlockPos::new(pos.x, pos.y - 1, pos.z);
    if world.rail(under).is_some() {
        pos = under;
    }
    match world.rail(pos) {
        Some(rail) => {
            move_along_track(world, body, pos, rail);
            Some((pos, rail))
        }
        None => {
            come_off_track(world, body);
            None
        }
    }
}

fn clamp(v: f64, limit: f64) -> f64 {
    v.clamp(-limit, limit)
}

/// `Entity.move` reduced to what a cart needs: the move stops at a solid cell.
fn step(world: &dyn CartWorld, body: &mut CartBody, dx: f64, dy: f64, dz: f64) {
    let at = |x: f64, y: f64, z: f64| {
        let low = BlockPos::new(x.floor() as i32, (y + 0.1).floor() as i32, z.floor() as i32);
        let high = BlockPos::new(x.floor() as i32, (y + 0.6).floor() as i32, z.floor() as i32);
        if world.solid(low) {
            Some(low)
        } else if world.solid(high) {
            Some(high)
        } else {
            None
        }
    };
    let [x, y, z] = body.pos;
    // A cart that already sank into a block (it has no floor to stand on) is not hitting a wall.
    let stuck = at(x, y, z).is_some();
    let nx = if let Some(cell) = at(x + dx, y, z) {
        body.vel[0] = 0.0;
        body.hit_block = body.hit_block.or((!stuck).then_some(cell));
        x
    } else {
        x + dx
    };
    let nz = if let Some(cell) = at(nx, y, z + dz) {
        body.vel[2] = 0.0;
        body.hit_block = body.hit_block.or((!stuck).then_some(cell));
        z
    } else {
        z + dz
    };
    body.pos = [nx, y + dy, nz];
}

fn come_off_track(world: &dyn CartWorld, body: &mut CartBody) {
    let m = body.max_speed;
    body.vel[0] = clamp(body.vel[0], m);
    body.vel[2] = clamp(body.vel[2], m);
    if body.on_ground {
        let d = body.derailed_mod;
        body.vel = [body.vel[0] * d[0], body.vel[1] * d[1], body.vel[2] * d[2]];
    }
    let v = body.vel;
    step(world, body, v[0], v[1], v[2]);
    // A fall that ended inside a solid block lands on top of it.
    let inside = BlockPos::new(
        body.pos[0].floor() as i32,
        body.pos[1].floor() as i32,
        body.pos[2].floor() as i32,
    );
    if v[1] < 0.0 && world.solid(inside) {
        body.pos[1] = f64::from(inside.y) + 1.0;
    }
    // Fall until something solid is below.
    let below = BlockPos::new(
        body.pos[0].floor() as i32,
        (body.pos[1] - 0.01).floor() as i32,
        body.pos[2].floor() as i32,
    );
    body.on_ground = world.solid(below) && body.pos[1] - body.pos[1].floor() < 0.05 + 1.0e-9;
    if body.on_ground {
        body.pos[1] = body.pos[1].floor() + 0.0;
        body.vel[1] = 0.0;
    }
    if !body.on_ground {
        let f = body.flying_mod;
        body.vel = [body.vel[0] * f[0], body.vel[1] * f[1], body.vel[2] * f[2]];
    }
}

/// `applyNaturalSlowdown` of the cart (and the new `push` of a furnace cart, kept in `body`).
fn natural_slowdown(body: &mut CartBody) -> [f64; 3] {
    let v = body.vel;
    let plain = |body: &CartBody, v: [f64; 3]| {
        let slow = if body.loaded || !body.slow_when_empty { 0.997 } else { 0.96 };
        let mut out = [v[0] * slow, 0.0, v[2] * slow];
        if body.in_water {
            let water = f64::from(0.95_f32);
            out = [out[0] * water, 0.0, out[2] * water];
        }
        out
    };
    match body.slowdown {
        Slowdown::Plain => plain(body, v),
        Slowdown::Container { keep } => [v[0] * f64::from(keep), 0.0, v[2] * f64::from(keep)],
        Slowdown::Furnace => {
            let p = body.push;
            let moved = if p[0] * p[0] + p[1] * p[1] + p[2] * p[2] > 1.0e-7 {
                body.push = push_along(p, v);
                let p = body.push;
                let mut out = [v[0] * 0.8 + p[0], p[1], v[2] * 0.8 + p[2]];
                if body.in_water {
                    out = [out[0] * 0.1, out[1] * 0.1, out[2] * 0.1];
                }
                out
            } else {
                [v[0] * 0.98, 0.0, v[2] * 0.98]
            };
            // `super.applyNaturalSlowdown`: the default factor, and 0.95 in water, on all three axes.
            let slow = if body.loaded || !body.slow_when_empty { 0.997 } else { 0.96 };
            let mut out = [moved[0] * slow, 0.0, moved[2] * slow];
            if body.in_water {
                let water = f64::from(0.95_f32);
                out = [out[0] * water, 0.0, out[2] * water];
            }
            out
        }
    }
}

/// `MinecartFurnace.calculateNewPushAlong`.
fn push_along(push: [f64; 3], delta: [f64; 3]) -> [f64; 3] {
    let horizontal = |v: [f64; 3]| v[0] * v[0] + v[2] * v[2];
    if horizontal(push) > 1.0e-4 && horizontal(delta) > 0.001 {
        // `push.projectedOn(delta).normalize().scale(push.length())`.
        let len_sqr = delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2];
        let dot = push[0] * delta[0] + push[1] * delta[1] + push[2] * delta[2];
        let projected = [
            delta[0] * dot * (1.0 / len_sqr),
            delta[1] * dot * (1.0 / len_sqr),
            delta[2] * dot * (1.0 / len_sqr),
        ];
        let length = (projected[0] * projected[0] + projected[1] * projected[1] + projected[2] * projected[2]).sqrt();
        let target = (push[0] * push[0] + push[1] * push[1] + push[2] * push[2]).sqrt();
        if length < 1.0e-5 {
            return [0.0; 3];
        }
        [
            projected[0] / length * target,
            projected[1] / length * target,
            projected[2] / length * target,
        ]
    } else {
        push
    }
}

fn move_along_track(world: &dyn CartWorld, body: &mut CartBody, pos: BlockPos, rail: Rail) {
    let old = rail_point(world, body.pos[0], body.pos[1], body.pos[2]);
    let (mut x, mut z) = (body.pos[0], body.pos[2]);
    let mut y = f64::from(pos.y);
    let mut power_rail = false;
    let mut halt = false;
    if rail.kind == RailKind::Powered {
        power_rail = rail.powered;
        halt = !rail.powered;
    }
    let slide = if body.in_water { 0.0078125 * 0.2 } else { 0.0078125 };
    match rail.shape {
        Shape::AscendingEast => {
            body.vel[0] -= slide;
            y += 1.0;
        }
        Shape::AscendingWest => {
            body.vel[0] += slide;
            y += 1.0;
        }
        Shape::AscendingNorth => {
            body.vel[2] += slide;
            y += 1.0;
        }
        Shape::AscendingSouth => {
            body.vel[2] -= slide;
            y += 1.0;
        }
        _ => {}
    }
    let [e0, e1] = rail.shape.exits();
    let mut xd = f64::from(e1[0] - e0[0]);
    let mut zd = f64::from(e1[2] - e0[2]);
    let dd = xd.hypot(zd);
    if body.vel[0] * xd + body.vel[2] * zd < 0.0 {
        xd = -xd;
        zd = -zd;
    }
    let pow = body.horizontal_speed().min(2.0);
    body.vel[0] = pow * xd / dd;
    body.vel[2] = pow * zd / dd;
    if let Some(push) = body.rider_push {
        let ph = push[0] * push[0] + push[1] * push[1];
        let mh = body.vel[0] * body.vel[0] + body.vel[2] * body.vel[2];
        if ph > 1.0e-4 && mh < 0.01 {
            body.vel[0] += push[0] * 0.1;
            body.vel[2] += push[1] * 0.1;
            halt = false;
        }
    }
    if halt {
        if body.horizontal_speed() < 0.03 {
            body.vel = [0.0; 3];
        } else {
            body.vel = [body.vel[0] * 0.5, 0.0, body.vel[2] * 0.5];
        }
    }
    let x0 = f64::from(pos.x) + 0.5 + f64::from(e0[0]) * 0.5;
    let z0 = f64::from(pos.z) + 0.5 + f64::from(e0[2]) * 0.5;
    let x1 = f64::from(pos.x) + 0.5 + f64::from(e1[0]) * 0.5;
    let z1 = f64::from(pos.z) + 0.5 + f64::from(e1[2]) * 0.5;
    let xd = x1 - x0;
    let zd = z1 - z0;
    let progress = if xd == 0.0 {
        z - f64::from(pos.z)
    } else if zd == 0.0 {
        x - f64::from(pos.x)
    } else {
        ((x - x0) * xd + (z - z0) * zd) * 2.0
    };
    x = x0 + xd * progress;
    z = z0 + zd * progress;
    body.pos = [x, y, z];
    let mult = if body.loaded { 0.75 } else { 1.0 };
    let m = body.max_speed;
    let (mx, mz) = (clamp(mult * body.vel[0], m), clamp(mult * body.vel[2], m));
    step(world, body, mx, 0.0, mz);
    let (fx, fz) = (body.pos[0].floor() as i32, body.pos[2].floor() as i32);
    if e0[1] != 0 && fx - pos.x == e0[0] && fz - pos.z == e0[2] {
        body.pos[1] += f64::from(e0[1]);
    } else if e1[1] != 0 && fx - pos.x == e1[0] && fz - pos.z == e1[2] {
        body.pos[1] += f64::from(e1[1]);
    }
    body.vel = natural_slowdown(body);
    let new = rail_point(world, body.pos[0], body.pos[1], body.pos[2]);
    if let (Some(new), Some(old)) = (new, old) {
        let modifier = (old[1] - new[1]) * 0.05;
        let speed = body.horizontal_speed();
        if speed > 0.0 {
            let k = (speed + modifier) / speed;
            body.vel[0] *= k;
            body.vel[2] *= k;
        }
        body.pos[1] = new[1];
    }
    let (xn, zn) = (body.pos[0].floor() as i32, body.pos[2].floor() as i32);
    if xn != pos.x || zn != pos.z {
        let speed = body.horizontal_speed();
        body.vel[0] = speed * f64::from(xn - pos.x);
        body.vel[2] = speed * f64::from(zn - pos.z);
    }
    if power_rail {
        let speed = body.horizontal_speed();
        if speed > 0.01 {
            let boost = 0.06 * body.rail_accel;
            body.vel[0] += body.vel[0] / speed * boost;
            body.vel[2] += body.vel[2] / speed * boost;
        } else {
            let (mut dx, mut dz) = (body.vel[0], body.vel[2]);
            match rail.shape {
                Shape::EastWest => {
                    if world.conductor(BlockPos::new(pos.x - 1, pos.y, pos.z)) {
                        dx = 0.02;
                    } else if world.conductor(BlockPos::new(pos.x + 1, pos.y, pos.z)) {
                        dx = -0.02;
                    }
                }
                Shape::NorthSouth => {
                    if world.conductor(BlockPos::new(pos.x, pos.y, pos.z - 1)) {
                        dz = 0.02;
                    } else if world.conductor(BlockPos::new(pos.x, pos.y, pos.z + 1)) {
                        dz = -0.02;
                    }
                }
                _ => return,
            }
            body.vel[0] = dx;
            body.vel[2] = dz;
        }
    }
    // The yaw follows the direction of travel; a cart never flips by more than a quarter turn.
    if body.horizontal_speed() > 1.0e-3 {
        body.yaw = (-body.vel[0]).atan2(body.vel[2]).to_degrees() as f32;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    struct Track {
        rails: HashMap<(i32, i32, i32), Rail>,
        walls: Vec<(i32, i32, i32)>,
    }

    impl Track {
        fn straight_east(len: i32, kind: RailKind, powered: bool) -> Track {
            let mut rails = HashMap::new();
            for x in 0..len {
                rails.insert(
                    (x, 64, 0),
                    Rail {
                        kind,
                        shape: Shape::EastWest,
                        powered,
                        waterlogged: false,
                    },
                );
            }
            Track {
                rails,
                walls: Vec::new(),
            }
        }
    }

    impl RailWorld for Track {
        fn rail(&self, pos: BlockPos) -> Option<Rail> {
            self.rails.get(&(pos.x, pos.y, pos.z)).copied()
        }
        fn has_signal(&self, _: BlockPos) -> bool {
            false
        }
    }

    impl CartWorld for Track {
        fn conductor(&self, pos: BlockPos) -> bool {
            self.walls.contains(&(pos.x, pos.y, pos.z))
        }
        fn solid(&self, pos: BlockPos) -> bool {
            self.walls.contains(&(pos.x, pos.y, pos.z))
        }
    }

    fn cart_at(x: f64) -> CartBody {
        CartBody::new([x, 64.0625, 0.5])
    }

    #[test]
    fn a_pushed_cart_on_plain_rail_slows_down_by_the_natural_factor() {
        let track = Track::straight_east(40, RailKind::Normal, false);
        let mut cart = cart_at(2.5);
        cart.vel[0] = 0.2;
        tick(&track, &mut cart);
        // 0.2 along the rail, then * 0.96 of the natural slowdown.
        assert!((cart.vel[0] - 0.2 * 0.96).abs() < 1.0e-9, "{:?}", cart.vel);
        assert!((cart.pos[0] - 2.7).abs() < 1.0e-9);
        assert!((cart.pos[1] - 64.0625).abs() < 1.0e-9, "stays on the rail");
    }

    #[test]
    fn a_powered_rail_accelerates_and_an_unpowered_one_brakes() {
        let powered = Track::straight_east(40, RailKind::Powered, true);
        let mut cart = cart_at(2.5);
        cart.vel[0] = 0.1;
        tick(&powered, &mut cart);
        // 0.1 * 0.96, then + 0.06 along the direction of travel.
        assert!((cart.vel[0] - (0.1 * 0.96 + 0.06)).abs() < 1.0e-9, "{:?}", cart.vel);

        let dead = Track::straight_east(40, RailKind::Powered, false);
        let mut cart = cart_at(2.5);
        cart.vel[0] = 0.2;
        tick(&dead, &mut cart);
        // Halved by the unpowered rail, then the natural slowdown.
        assert!((cart.vel[0] - 0.2 * 0.5 * 0.96).abs() < 1.0e-9, "{:?}", cart.vel);
        let mut slow = cart_at(2.5);
        slow.vel[0] = 0.02;
        tick(&dead, &mut slow);
        assert_eq!(slow.vel[0], 0.0, "below 0.03 an unpowered rail stops the cart");
    }

    #[test]
    fn speed_is_capped_per_tick() {
        let track = Track::straight_east(60, RailKind::Normal, false);
        let mut cart = cart_at(1.5);
        cart.vel[0] = 5.0;
        let before = cart.pos[0];
        tick(&track, &mut cart);
        assert!((cart.pos[0] - before - 0.4).abs() < 1.0e-9, "max speed 0.4 blocks per tick");
    }

    #[test]
    fn a_cart_rolls_down_a_slope_and_gains_speed() {
        // Ascending east: the east end is one block higher, so a cart at rest rolls west.
        let mut rails = HashMap::new();
        for x in 0..6 {
            rails.insert(
                (x, 64 + x, 0),
                Rail {
                    kind: RailKind::Normal,
                    shape: Shape::AscendingEast,
                    powered: false,
                    waterlogged: false,
                },
            );
        }
        let track = Track {
            rails,
            walls: Vec::new(),
        };
        let mut cart = CartBody::new([3.5, 67.0625 + 0.5, 0.5]);
        let start = cart.pos[0];
        for _ in 0..4 {
            tick(&track, &mut cart);
        }
        assert!(cart.pos[0] < start, "rolled west (downhill): {:?}", cart.pos);
        assert!(cart.vel[0] < 0.0);
    }

    #[test]
    fn a_curve_turns_the_motion() {
        // East-west run ending in a south-east curve at x = 3 (connects south and east).
        let mut track = Track::straight_east(3, RailKind::Normal, false);
        track.rails.insert(
            (3, 64, 0),
            Rail {
                kind: RailKind::Normal,
                shape: Shape::SouthWest,
                powered: false,
                waterlogged: false,
            },
        );
        for z in 1..8 {
            track.rails.insert(
                (3, 64, z),
                Rail {
                    kind: RailKind::Normal,
                    shape: Shape::NorthSouth,
                    powered: false,
                    waterlogged: false,
                },
            );
        }
        let mut cart = cart_at(1.5);
        cart.vel[0] = 0.4;
        for _ in 0..14 {
            tick(&track, &mut cart);
        }
        assert!(cart.pos[2] > 1.0, "turned south onto the next rail: {:?}", cart.pos);
        assert!((cart.pos[0] - 3.5).abs() < 0.6, "stayed on the southbound track: {:?}", cart.pos);
    }

    #[test]
    fn a_stopped_cart_on_a_powered_rail_is_pushed_away_from_a_wall() {
        let mut track = Track::straight_east(5, RailKind::Powered, true);
        track.walls.push((1, 64, 0));
        let mut cart = cart_at(2.5);
        for _ in 0..3 {
            tick(&track, &mut cart);
        }
        assert!(cart.pos[0] > 2.5, "pushed east, away from the wall: {:?}", cart.pos);
    }

    #[test]
    fn without_rails_the_cart_falls_and_slides() {
        let track = Track {
            rails: HashMap::new(),
            walls: Vec::new(),
        };
        let mut cart = CartBody::new([0.5, 70.0, 0.5]);
        tick(&track, &mut cart);
        assert!(cart.pos[1] < 70.0);
    }

    #[test]
    fn the_bukkit_tuning_changes_the_cart_physics() {
        let track = Track::straight_east(40, RailKind::Normal, false);
        // `setSlowWhenEmpty(false)`: an empty cart keeps 0.997 per tick like a loaded one.
        let mut cart = cart_at(2.5);
        cart.vel[0] = 0.2;
        cart.slow_when_empty = false;
        tick(&track, &mut cart);
        assert!((cart.vel[0] - 0.2 * 0.997).abs() < 1.0e-9, "{:?}", cart.vel);

        // `setMaxSpeed` (the game sets `max_speed` from it).
        let mut fast = cart_at(1.5);
        fast.vel[0] = 5.0;
        fast.max_speed = 1.0;
        let before = fast.pos[0];
        tick(&track, &mut fast);
        assert!((fast.pos[0] - before - 1.0).abs() < 1.0e-9);

        // `setPoweredRailAccelerationMultiplier`.
        let powered = Track::straight_east(40, RailKind::Powered, true);
        let mut boosted = cart_at(2.5);
        boosted.vel[0] = 0.1;
        boosted.rail_accel = 2.0;
        tick(&powered, &mut boosted);
        assert!((boosted.vel[0] - (0.1 * 0.96 + 0.12)).abs() < 1.0e-9, "{:?}", boosted.vel);

        // Off the rails: `getFlyingVelocityMod` in the air, `getDerailedVelocityMod` on the ground.
        let none = Track { rails: HashMap::new(), walls: Vec::new() };
        let mut flying = CartBody::new([0.5, 70.0, 0.5]);
        flying.vel[0] = 0.2;
        flying.flying_mod = [0.5, 1.0, 1.0];
        tick(&none, &mut flying);
        assert!((flying.vel[0] - 0.1).abs() < 1.0e-9, "{:?}", flying.vel);
        let mut grounded = CartBody::new([0.5, 70.0, 0.5]);
        grounded.vel[0] = 0.2;
        grounded.on_ground = true;
        grounded.derailed_mod = [0.25, 1.0, 1.0];
        come_off_track(&none, &mut grounded);
        // The cart then falls (nothing is solid below), which the default flying factor 0.95 damps.
        assert!((grounded.vel[0] - 0.05 * 0.95).abs() < 1.0e-9, "{:?}", grounded.vel);
    }
}

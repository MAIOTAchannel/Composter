//! Passengers: who rides what, seats, the dismount search and the numbers of rideable animals
//! (`Entity.startRiding`, `Entity.getDismountLocationForPassenger`, `AbstractHorse`).
//!
//! The pure parts (the ride registry, the escape vectors of the dismount search, the horse
//! attribute generation and breeding inheritance, feeding and taming odds) are free functions
//! with unit tests. The `Game` side, seat placement and packets, is below.

use std::collections::HashMap;

use crate::session::{Position, ViewUpdate};

use super::Game;

/// Who rides what. An entity id is a rider of at most one vehicle; a vehicle has an ordered
/// list of riders (the first is the controlling passenger).
#[derive(Default)]
pub(in crate::game) struct Rides {
    vehicle_of: HashMap<i32, i32>,
    riders: HashMap<i32, Vec<i32>>,
    /// What each viewer was last told: `(viewer entity id, vehicle)` -> passengers.
    pub(super) told: HashMap<(i32, i32), Vec<i32>>,
    /// The last keys of riding players.
    pub(super) inputs: HashMap<i32, crate::session::RiderInput>,
    /// Left/right strokes of the current boat driver; never movement keys on foot.
    pub(super) paddles: HashMap<i32, (bool, bool)>,
    /// The jump power of a rider (0 to 100), set by the client's riding-jump packets.
    pub(super) jump: HashMap<i32, i32>,
}

impl Rides {
    pub fn vehicle(&self, rider: i32) -> Option<i32> {
        self.vehicle_of.get(&rider).copied()
    }

    pub fn riders(&self, vehicle: i32) -> &[i32] {
        self.riders.get(&vehicle).map_or(&[], Vec::as_slice)
    }

    pub fn is_ridden(&self, vehicle: i32) -> bool {
        !self.riders(vehicle).is_empty()
    }

    /// The controlling passenger: the first rider.
    pub fn controller(&self, vehicle: i32) -> Option<i32> {
        self.riders(vehicle).first().copied()
    }

    /// Whether `a` is `b` or sits (however deep) on `b`.
    pub fn rides_on(&self, a: i32, b: i32) -> bool {
        let mut at = a;
        for _ in 0..16 {
            if at == b {
                return true;
            }
            match self.vehicle(at) {
                Some(v) => at = v,
                None => return false,
            }
        }
        true
    }

    /// Links `rider` to `vehicle`; false if it already rides something or this would loop.
    pub fn link(&mut self, rider: i32, vehicle: i32) -> bool {
        if rider == vehicle || self.vehicle_of.contains_key(&rider) || self.rides_on(vehicle, rider)
        {
            return false;
        }
        self.vehicle_of.insert(rider, vehicle);
        self.riders.entry(vehicle).or_default().push(rider);
        true
    }

    /// Removes `rider` from its vehicle and returns the vehicle.
    pub fn unlink(&mut self, rider: i32) -> Option<i32> {
        let vehicle = self.vehicle_of.remove(&rider)?;
        self.inputs.remove(&rider);
        self.jump.remove(&rider);
        self.paddles.remove(&rider);
        if let Some(list) = self.riders.get_mut(&vehicle) {
            list.retain(|r| *r != rider);
            if list.is_empty() {
                self.riders.remove(&vehicle);
            }
        }
        Some(vehicle)
    }

    /// Forgets an entity that is gone: its riders and its own ride. Returns the riders freed.
    pub fn forget(&mut self, id: i32) -> Vec<i32> {
        self.unlink(id);
        let freed = self.riders.remove(&id).unwrap_or_default();
        for r in &freed {
            self.vehicle_of.remove(r);
            self.inputs.remove(r);
            self.jump.remove(r);
            self.paddles.remove(r);
        }
        self.told
            .retain(|(viewer, vehicle), _| *viewer != id && *vehicle != id);
        self.inputs.remove(&id);
        self.jump.remove(&id);
        freed
    }
}

// ---- dismount search ----

/// `Entity.getCollisionHorizontalEscapeVector`: a horizontal vector along `yaw` that is long
/// enough to clear a vehicle of `vehicle_width` for a passenger of `passenger_width`.
pub fn escape_vector(vehicle_width: f64, passenger_width: f64, yaw: f32) -> [f64; 2] {
    let d = (vehicle_width + passenger_width + f64::from(1.0e-5_f32)) / 2.0;
    let r = f64::from(yaw) * f64::from(0.017_453_292_f32);
    let (sx, sz) = (-r.sin(), r.cos());
    let scale = sx.abs().max(sz.abs());
    [sx * d / scale, sz * d / scale]
}

/// The positions a passenger is tried at, in order: right of the vehicle, left of it, then
/// behind and in front, then on top of it.
pub fn dismount_candidates(
    vehicle: [f64; 3],
    vehicle_width: f64,
    passenger_width: f64,
    yaw: f32,
) -> Vec<[f64; 3]> {
    let mut out = Vec::with_capacity(5);
    for turn in [90.0_f32, -90.0, 180.0, 0.0] {
        let e = escape_vector(vehicle_width, passenger_width, yaw + turn);
        out.push([vehicle[0] + e[0], vehicle[1], vehicle[2] + e[1]]);
    }
    out.push([vehicle[0], vehicle[1] + 1.0, vehicle[2]]);
    out
}

/// The first candidate (and height step) `fits` accepts.
pub fn find_dismount(
    candidates: &[[f64; 3]],
    mut fits: impl FnMut([f64; 3]) -> bool,
) -> Option<[f64; 3]> {
    for c in candidates {
        for dy in [0.0, 1.0, -1.0] {
            let at = [c[0], c[1] + dy, c[2]];
            if fits(at) {
                return Some(at);
            }
        }
    }
    None
}

// ---- horses ----

/// A source of randomness for the pure generators below.
pub trait Roll {
    fn double(&mut self) -> f64;
    fn int(&mut self, bound: i32) -> i32;
}

/// `AbstractHorse.generateMaxHealth`.
pub fn horse_health(r: &mut impl Roll) -> f64 {
    15.0 + f64::from(r.int(8)) + f64::from(r.int(9))
}

/// `AbstractHorse.generateJumpStrength`.
pub fn horse_jump(r: &mut impl Roll) -> f64 {
    0.4 + r.double() * 0.2 + r.double() * 0.2 + r.double() * 0.2
}

/// `AbstractHorse.generateSpeed`.
pub fn horse_speed(r: &mut impl Roll) -> f64 {
    (0.45 + r.double() * 0.3 + r.double() * 0.3 + r.double() * 0.3) * 0.25
}

/// The attribute ranges breeding clamps to (`AbstractHorse.setOffspringAttributes`).
pub const HEALTH_RANGE: (f64, f64) = (15.0, 30.0);
pub const JUMP_RANGE: (f64, f64) = (0.4, 1.0);
pub const SPEED_RANGE: (f64, f64) = (0.1125, 0.3375);

/// `AbstractHorse.createOffspringAttribute`.
pub fn offspring_attribute(a: f64, b: f64, min: f64, max: f64, r: &mut impl Roll) -> f64 {
    let a = a.clamp(min, max);
    let b = b.clamp(min, max);
    let d = 0.15 * (max - min);
    let e = (a + b) / 2.0;
    let f = (a - b).abs() + d * 2.0;
    let g = (r.double() + r.double() + r.double()) / 3.0 - 0.5;
    let h = e + f * g;
    if h > max {
        max - (h - max)
    } else if h < min {
        min + (min - h)
    } else {
        h
    }
}

/// The three rolled stats of a horse.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HorseStats {
    pub health: f64,
    pub speed: f64,
    pub jump: f64,
}

impl HorseStats {
    pub fn generate(r: &mut impl Roll) -> HorseStats {
        HorseStats {
            health: horse_health(r),
            speed: horse_speed(r),
            jump: horse_jump(r),
        }
    }

    /// The foal of two parents.
    pub fn breed(a: HorseStats, b: HorseStats, r: &mut impl Roll) -> HorseStats {
        HorseStats {
            health: offspring_attribute(a.health, b.health, HEALTH_RANGE.0, HEALTH_RANGE.1, r),
            jump: offspring_attribute(a.jump, b.jump, JUMP_RANGE.0, JUMP_RANGE.1, r),
            speed: offspring_attribute(a.speed, b.speed, SPEED_RANGE.0, SPEED_RANGE.1, r),
        }
    }
}

/// What a food item does to a horse (`AbstractHorse.handleEating`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feed {
    pub heal: f32,
    /// Ticks a foal grows up by.
    pub growth: u32,
    pub temper: i32,
    /// Puts a tamed adult into love mode.
    pub love: bool,
}

pub fn horse_feed(item: &str) -> Option<Feed> {
    let (heal, growth, temper, love) = match item {
        "minecraft:wheat" => (2.0, 20, 3, false),
        "minecraft:sugar" => (1.0, 30, 3, false),
        "minecraft:hay_block" => (20.0, 180, 3, false),
        "minecraft:apple" => (3.0, 60, 3, false),
        "minecraft:golden_carrot" => (4.0, 60, 5, true),
        "minecraft:golden_apple" | "minecraft:enchanted_golden_apple" => (10.0, 240, 10, true),
        _ => return None,
    };
    Some(Feed {
        heal,
        growth,
        temper,
        love,
    })
}

/// The temper at which a horse is certain to accept its rider.
pub const MAX_TEMPER: i32 = 100;

/// `RunAroundLikeCrazyGoal`: the chance (out of `MAX_TEMPER`) that an untamed horse accepts the
/// rider is `temper / MAX_TEMPER`; otherwise its temper rises by five and the rider is thrown.
pub fn horse_accepts_rider(temper: i32, roll: i32) -> bool {
    roll < temper
}

/// Species that can be ridden at all, and how many riders they carry.
pub fn seat_count(name: &str) -> usize {
    match name {
        "minecraft:horse"
        | "minecraft:donkey"
        | "minecraft:mule"
        | "minecraft:skeleton_horse"
        | "minecraft:zombie_horse"
        | "minecraft:pig"
        | "minecraft:strider"
        | "minecraft:llama"
        | "minecraft:trader_llama"
        // Raid ravagers carry one illager.
        | "minecraft:ravager"
        | "minecraft:cushion"
        | "minecraft:nautilus"
        | "minecraft:zombie_nautilus" => 1,
        "minecraft:happy_ghast" => 4,
        "minecraft:camel" | "minecraft:camel_husk" => 2,
        n if composter_world::is_vehicle_id(n) => {
            // `AbstractChestBoat.getMaxPassengers`: one; a plain boat takes two.
            if n.ends_with("minecart") || n.contains("chest") {
                1
            } else {
                2
            }
        }
        _ => 0,
    }
}

/// Horse, donkey, mule, skeleton horse and zombie horse.
pub fn is_horse_family(name: &str) -> bool {
    matches!(
        name,
        "minecraft:horse"
            | "minecraft:donkey"
            | "minecraft:mule"
            | "minecraft:skeleton_horse"
            | "minecraft:zombie_horse"
    )
}

// ---- the game side ----

/// What the ride logic needs to know about any entity.
#[derive(Clone, Copy, Debug)]
pub(in crate::game) struct Body {
    pub position: Position,
    pub yaw: f32,
    pub width: f64,
    pub height: f64,
}

impl Game {
    /// Position and size of a player, mob or vehicle.
    pub(in crate::game) fn body_of(&self, id: i32) -> Option<Body> {
        if let Some(p) = self
            .players
            .iter()
            .find(|p| p.entity_id == id && !p.closing)
        {
            return Some(Body {
                position: p.position,
                yaw: p.rotation.yaw,
                width: 0.6,
                height: if p.sneaking { 1.5 } else { 1.8 },
            });
        }
        if let Some(m) = self.mobs.get(&id) {
            return Some(Body {
                position: m.position,
                yaw: m.rotation.yaw,
                width: m.width,
                height: m.height,
            });
        }
        if let Some(pad) = self.hangings.get(&id).and_then(super::hanging::Hanging::pad) {
            return Some(Body {
                position: pad.at,
                yaw: pad.yaw,
                width: 1.0,
                height: 0.25,
            });
        }
        self.vehicles.get(&id).map(|v| Body {
            position: v.position,
            yaw: v.rotation.yaw,
            width: v.width(),
            height: v.height(),
        })
    }

    /// Moves a rider to `position` without any client notice (the client follows its vehicle).
    pub(in crate::game) fn place_rider(&mut self, id: i32, position: Position, yaw: Option<f32>) {
        if let Some(p) = self.players.iter_mut().find(|p| p.entity_id == id) {
            p.position = position;
            if let Some(yaw) = yaw {
                p.rotation.yaw = yaw;
            }
        } else if let Some(m) = self.mobs.get_mut(&id) {
            m.position = position;
            m.velocity = Default::default();
            m.on_ground = true;
            if let Some(yaw) = yaw {
                m.rotation.yaw = yaw;
            }
        }
    }

    /// Where the rider with seat `index` of `count` sits on `vehicle`.
    pub(in crate::game) fn seat_position(
        &self,
        vehicle: i32,
        index: usize,
        count: usize,
    ) -> Option<Position> {
        let body = self.body_of(vehicle)?;
        let [dx, dy, dz] = if let Some(v) = self.vehicles.get(&vehicle) {
            v.seat_offset(index, count)
        } else if self.hangings.contains_key(&vehicle) {
            // The cushion's top (0.25) minus the rider's vehicle attachment (0.6).
            [0.0, -0.35, 0.0]
        } else {
            [0.0, body.height * 0.75, 0.0]
        };
        let r = f64::from(body.yaw).to_radians();
        Some(Position {
            x: body.position.x + dx * r.cos() - dz * r.sin(),
            y: body.position.y + dy,
            z: body.position.z + dx * r.sin() + dz * r.cos(),
        })
    }

    /// `Entity.startRiding`: false when the vehicle is full, `rider` already rides something or
    /// the entities cannot be found.
    pub(in crate::game) fn mount_entity(&mut self, rider: i32, vehicle: i32) -> bool {
        self.try_mount_entity(rider, vehicle, false)
    }

    /// The ride command forces the seat check only; it still goes through
    /// the normal enter hook, cycle guard, seating and advancement path.
    pub(in crate::game) fn try_mount_entity(&mut self, rider: i32, vehicle: i32, force: bool) -> bool {
        let Some(name) = self.entity_name(vehicle) else {
            return false;
        };
        if (!force && self.rides.riders(vehicle).len() >= seat_count(name))
            || self.body_of(rider).is_none()
            || self.rides.vehicle(rider).is_some()
        {
            return false;
        }
        let mut event = crate::extension::Event::VehicleEnter {
            rider,
            vehicle,
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(
            event,
            crate::extension::Event::VehicleEnter {
                cancelled: true,
                ..
            }
        ) || !self.rides.link(rider, vehicle)
        {
            return false;
        }
        self.snap_riders(vehicle);
        self.trigger_started_riding(rider);
        true
    }

    /// The registry id of a mob or vehicle.
    pub(in crate::game) fn entity_name(&self, id: i32) -> Option<&'static str> {
        self.mobs
            .get(&id)
            .map(|m| m.name)
            .or_else(|| self.vehicles.get(&id).map(|v| v.name))
            .or_else(|| {
                self.hangings
                    .get(&id)
                    .and_then(super::hanging::Hanging::pad)
                    .map(|_| "minecraft:cushion")
            })
    }

    /// Takes `rider` off its vehicle and puts it where it can stand.
    pub(in crate::game) fn dismount_entity(&mut self, rider: i32) -> bool {
        if let Some(vehicle) = self.rides.vehicle(rider) {
            let mut event = crate::extension::Event::VehicleExit {
                rider,
                vehicle,
                cancelled: false,
            };
            self.fire(&mut event);
            if matches!(
                event,
                crate::extension::Event::VehicleExit {
                    cancelled: true,
                    ..
                }
            ) {
                return false;
            }
        }
        let Some(vehicle) = self.rides.unlink(rider) else {
            return false;
        };
        let (Some(v), Some(r)) = (self.body_of(vehicle), self.body_of(rider)) else {
            return true;
        };
        let at = self.dismount_location(v.position, v.width, v.yaw, r.width, r.height);
        self.place_rider(rider, at, None);
        if let Some(i) = self.players.iter().position(|p| p.entity_id == rider) {
            let rotation = self.players[i].rotation;
            self.teleport_player(i, at, rotation);
        }
        true
    }

    /// The vanilla dismount search: beside the vehicle on a free, supported spot.
    pub(in crate::game) fn dismount_location(
        &self,
        vehicle: Position,
        vehicle_width: f64,
        yaw: f32,
        width: f64,
        height: f64,
    ) -> Position {
        let candidates =
            dismount_candidates([vehicle.x, vehicle.y, vehicle.z], vehicle_width, width, yaw);
        let found = find_dismount(&candidates, |at| {
            let feet = Position {
                x: at[0],
                y: at[1],
                z: at[2],
            };
            let body = super::phys::Bx::around(feet, width, height);
            let support = super::phys::Bx {
                min: [at[0] - width / 2.0, at[1] - 0.5, at[2] - width / 2.0],
                max: [at[0] + width / 2.0, at[1] - 1.0e-4, at[2] + width / 2.0],
            };
            let region = body.inflate(0.0, 0.5, 0.0);
            let mut obstacles = Vec::new();
            self.gather_collision(&region, None, &mut obstacles);
            !obstacles.iter().any(|o| o.intersects(&body))
                && obstacles.iter().any(|o| o.intersects(&support))
        });
        match found {
            Some(at) => Position {
                x: at[0],
                y: at[1],
                z: at[2],
            },
            None => Position {
                x: vehicle.x,
                y: vehicle.y + 1.0,
                z: vehicle.z,
            },
        }
    }

    /// Puts every rider of `vehicle` on its seat.
    pub(in crate::game) fn snap_riders(&mut self, vehicle: i32) {
        let riders: Vec<i32> = self.rides.riders(vehicle).to_vec();
        let count = riders.len();
        let yaw = self.body_of(vehicle).map(|b| b.yaw);
        for (index, rider) in riders.into_iter().enumerate() {
            if let Some(at) = self.seat_position(vehicle, index, count) {
                // A mob rider turns with its vehicle; a player keeps its own view direction.
                let yaw = (!self.players.iter().any(|p| p.entity_id == rider))
                    .then_some(yaw)
                    .flatten();
                self.place_rider(rider, at, yaw);
            }
        }
    }

    /// A riding jump packet: the power of the next jump of a horse.
    pub(in crate::game) fn riding_jump(&mut self, i: usize, strength: u8) {
        let id = self.players[i].entity_id;
        if let Some(vehicle) = self.rides.vehicle(id) {
            let yaw = self.players[i].rotation.yaw;
            if self.rides.controller(vehicle) == Some(id) {
                self.camel_dash(vehicle, strength, yaw);
                if self.mobs.get(&vehicle).is_some_and(|m| super::mobs::nautilus::is_nautilus(m.name)) {
                    let pitch = self.players[i].rotation.pitch;
                    self.nautilus_ridden_dash(vehicle, strength, pitch, yaw);
                }
            }
            let mut power = i32::from(strength).clamp(0, 100);
            // `HorseJumpEvent`: a plugin may change the power of the jump or cancel it.
            if power > 0
                && self.rides.controller(vehicle) == Some(id)
                && self.mobs.get(&vehicle).is_some_and(|m| is_horse_family(m.name))
            {
                match self.horse_jump(vehicle, power) {
                    Some(changed) => power = changed,
                    None => return,
                }
            }
            self.rides.jump.insert(id, power);
        }
    }

    /// Drops links to entities that no longer exist (a killed mount, a player who left) and
    /// keeps the riders on their seats.
    pub(in crate::game) fn tick_rides(&mut self) {
        let vehicles: Vec<i32> = self.rides.riders.keys().copied().collect();
        for v in vehicles {
            if self.body_of(v).is_none() {
                continue; // In another dimension: it is simulated when that one is entered.
            }
            let dead_mob = self.mobs.get(&v).is_some_and(|m| m.health <= 0.0);
            if dead_mob {
                for r in self.rides.riders(v).to_vec() {
                    self.dismount_entity(r);
                }
                continue;
            }
            // Riders that are gone (left, or died) leave the seat.
            for r in self.rides.riders(v).to_vec() {
                let gone = self.body_of(r).is_none() && !self.in_other_dimension(r)
                    || self
                        .players
                        .iter()
                        .any(|p| p.entity_id == r && (p.dead || p.closing));
                if gone {
                    self.rides.unlink(r);
                }
            }
            self.snap_riders(v);
        }
    }

    fn in_other_dimension(&self, id: i32) -> bool {
        self.players.iter().any(|p| p.entity_id == id && !p.here)
    }

    /// Tells every viewer who rides what it can see. A viewer is told again when the set of
    /// riders it can see changes (a rider coming into view).
    pub(in crate::game) fn sync_rides(&mut self) {
        let vehicles: Vec<i32> = self.rides.riders.keys().copied().collect();
        let mut stale: Vec<(i32, i32)> = self
            .rides
            .told
            .keys()
            .filter(|(_, v)| !vehicles.contains(v))
            .copied()
            .collect();
        for p in self.players.iter_mut().filter(|p| !p.closing && p.here) {
            let viewer = p.entity_id;
            for &v in &vehicles {
                let sees =
                    |id: i32, p: &super::Player| id == p.entity_id || p.visible.contains(&id);
                if !sees(v, p) {
                    if self.rides.told.remove(&(viewer, v)).is_some() {
                        // The vehicle left the view; its despawn already cleared the client.
                    }
                    continue;
                }
                let now: Vec<i32> = self
                    .rides
                    .riders(v)
                    .iter()
                    .copied()
                    .filter(|r| sees(*r, p))
                    .collect();
                if self.rides.told.get(&(viewer, v)) != Some(&now) {
                    p.send(ViewUpdate::SetPassengers {
                        vehicle: v,
                        passengers: now.clone(),
                    });
                    self.rides.told.insert((viewer, v), now);
                }
            }
        }
        // A vehicle that lost its last rider is told once with an empty list.
        for key in stale.drain(..) {
            if let Some(p) = self
                .players
                .iter_mut()
                .find(|p| p.entity_id == key.0 && !p.closing)
            {
                let sees = key.1 == p.entity_id || p.visible.contains(&key.1);
                if sees {
                    p.send(ViewUpdate::SetPassengers {
                        vehicle: key.1,
                        passengers: Vec::new(),
                    });
                }
            }
            self.rides.told.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(Vec<f64>, usize);

    impl Roll for Fixed {
        fn double(&mut self) -> f64 {
            let v = self.0[self.1 % self.0.len()];
            self.1 += 1;
            v
        }
        fn int(&mut self, bound: i32) -> i32 {
            ((self.double() * f64::from(bound)) as i32).min(bound - 1)
        }
    }

    #[test]
    fn rides_keep_order_forbid_loops_and_forget_cleanly() {
        let mut r = Rides::default();
        assert!(r.link(2, 1));
        assert!(r.link(3, 1));
        assert!(!r.link(2, 9), "already riding");
        assert!(!r.link(1, 2), "a loop");
        assert_eq!(r.riders(1), &[2, 3]);
        assert_eq!(r.controller(1), Some(2));
        assert_eq!(r.unlink(2), Some(1));
        assert_eq!(r.controller(1), Some(3));
        let freed = r.forget(1);
        assert_eq!(freed, vec![3]);
        assert_eq!(r.vehicle(3), None);
    }

    #[test]
    fn the_escape_vector_is_perpendicular_clearance() {
        // Facing +z (yaw 0): the vector points along z with half the summed widths.
        let e = escape_vector(1.375, 0.6, 0.0);
        assert!(e[0].abs() < 1.0e-9 && (e[1] - (1.375 + 0.6) / 2.0).abs() < 1.0e-4);
        // Turned 90 degrees it points along x.
        let e = escape_vector(1.375, 0.6, 90.0);
        assert!(e[1].abs() < 1.0e-6 && e[0].abs() > 0.9);
    }

    #[test]
    fn the_dismount_search_takes_the_first_free_spot() {
        let cands = dismount_candidates([0.0, 64.0, 0.0], 1.375, 0.6, 0.0);
        assert_eq!(cands.len(), 5);
        // Everything free: the right side wins.
        let first = find_dismount(&cands, |_| true).unwrap();
        assert_eq!(first, cands[0]);
        // The right side blocked: the left side is next.
        let second = find_dismount(&cands, |at| {
            (at[0] - cands[0][0]).abs() > 1.0e-6 || at[2] != cands[0][2]
        })
        .unwrap();
        assert_eq!(second, cands[1]);
        // A spot that only fits one block up is found with the step.
        let stepped = find_dismount(&cands[..1], |at| at[1] > 64.5).unwrap();
        assert_eq!(stepped[1], 65.0);
        assert!(find_dismount(&cands, |_| false).is_none());
    }

    #[test]
    fn horse_stats_stay_in_the_vanilla_ranges() {
        for seed in [0.0, 0.25, 0.5, 0.75, 0.9999] {
            let mut roll = Fixed(vec![seed], 0);
            let s = HorseStats::generate(&mut roll);
            assert!((15.0..=32.0).contains(&s.health), "{s:?}");
            assert!((0.4..=1.0).contains(&s.jump), "{s:?}");
            assert!((0.1125..=0.3375).contains(&s.speed), "{s:?}");
        }
        let lo = HorseStats::generate(&mut Fixed(vec![0.0], 0));
        assert_eq!(lo.health, 15.0);
        assert!((lo.jump - 0.4).abs() < 1.0e-9);
        assert!((lo.speed - 0.1125).abs() < 1.0e-9);
    }

    #[test]
    fn foals_inherit_between_the_parents_and_stay_in_range() {
        let a = HorseStats {
            health: 30.0,
            speed: 0.3375,
            jump: 1.0,
        };
        let b = HorseStats {
            health: 15.0,
            speed: 0.1125,
            jump: 0.4,
        };
        for seed in [0.0, 0.3, 0.5, 0.8, 1.0] {
            let c = HorseStats::breed(a, b, &mut Fixed(vec![seed], 0));
            assert!((15.0..=30.0).contains(&c.health), "{c:?}");
            assert!((0.4..=1.0).contains(&c.jump), "{c:?}");
            assert!((0.1125..=0.3375).contains(&c.speed), "{c:?}");
        }
        // Neutral rolls (mean 0.5) give exactly the parents' average.
        let c = HorseStats::breed(a, b, &mut Fixed(vec![0.5], 0));
        assert!((c.health - 22.5).abs() < 1.0e-9);
        assert!((c.jump - 0.7).abs() < 1.0e-9);
        // Two equal parents can still drift by the 15 percent spread, never beyond the range.
        let twins = offspring_attribute(20.0, 20.0, 15.0, 30.0, &mut Fixed(vec![1.0], 0));
        assert!((twins - 20.0 - 0.15 * 15.0 * 2.0 * 0.5).abs() < 1.0e-9);
    }

    #[test]
    fn feeding_and_taming_odds() {
        assert_eq!(horse_feed("minecraft:sugar").unwrap().temper, 3);
        assert_eq!(horse_feed("minecraft:golden_apple").unwrap().temper, 10);
        assert!(horse_feed("minecraft:golden_carrot").unwrap().love);
        assert!(horse_feed("minecraft:stick").is_none());
        // Temper 0 never accepts; temper 99 almost always; the roll is below the temper.
        assert!(!horse_accepts_rider(0, 0));
        assert!(horse_accepts_rider(50, 49));
        assert!(!horse_accepts_rider(50, 50));
        let accepted = (0..MAX_TEMPER)
            .filter(|r| horse_accepts_rider(30, *r))
            .count();
        assert_eq!(accepted, 30, "30 percent at temper 30");
    }

    #[test]
    fn seat_counts() {
        assert_eq!(seat_count("minecraft:oak_boat"), 2);
        assert_eq!(seat_count("minecraft:bamboo_chest_raft"), 1);
        assert_eq!(seat_count("minecraft:bamboo_raft"), 2);
        assert_eq!(seat_count("minecraft:minecart"), 1);
        assert_eq!(seat_count("minecraft:horse"), 1);
        assert_eq!(seat_count("minecraft:camel"), 2);
        assert_eq!(seat_count("minecraft:cow"), 0);
    }
}

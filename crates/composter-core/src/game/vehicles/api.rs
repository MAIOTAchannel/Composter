//! The vehicle operations of the Bukkit bridge behind `CoreApi::ext_op` (`vehicle_get`, `vehicle_set`,
//! `vehicle_ignite`, `vehicle_explode`) and the entity calls of `CoreApi` that reach vehicles (remove,
//! teleport, velocity).
//!
//! The values are those CraftBukkit's `CraftMinecart*`/`CraftBoat` classes read from the entity:
//! `Minecart.getDamage` (the accumulated hit damage), the speed and velocity tuning, `PoweredMinecart`
//! fuel, `ExplosiveMinecart` fuse, `HopperMinecart.isEnabled`, `CommandMinecart.getCommand` and the
//! `SpawnerMinecart` logic. Arguments and answers are strings; `None` is the failure answer (no such
//! vehicle, not of the kind that has the value, a value out of range).

use super::boat::Status;
use super::{Body, CartKind, Kind};
use crate::game::Game;
use crate::session::{Position, Velocity};

fn int(a: &[String], i: usize) -> i32 {
    a.get(i).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn text(a: &[String], i: usize) -> &str {
    a.get(i).map(String::as_str).unwrap_or("")
}

fn float(a: &[String], i: usize) -> Option<f64> {
    a.get(i)?.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn ok(b: bool) -> Option<Vec<String>> {
    b.then(Vec::new)
}

fn one(v: impl ToString) -> Option<Vec<String>> {
    Some(vec![v.to_string()])
}

fn triple(v: [f64; 3]) -> Option<Vec<String>> {
    Some(v.iter().map(ToString::to_string).collect())
}

fn triple_arg(a: &[String], at: usize) -> Option<[f64; 3]> {
    Some([float(a, at)?, float(a, at + 1)?, float(a, at + 2)?])
}

impl Game {
    pub(in crate::game) fn vehicle_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        let id = int(a, 0);
        match op {
            // vehicle id, key -> the value(s)
            "vehicle_get" => self.vehicle_get(id, text(a, 1)),
            // vehicle id, key, value(s)
            "vehicle_set" => self.vehicle_set(id, text(a, 1), a),
            // vehicle id: `MinecartTNT.primeFuse`
            "vehicle_ignite" => {
                let v = self.vehicles.get(&id)?;
                if v.kind != Kind::Cart(CartKind::Tnt) {
                    return None;
                }
                self.prime_tnt_cart(id);
                ok(true)
            }
            // vehicle id, speed squared: `MinecartTNT.explode` right now
            "vehicle_explode" => {
                let v = self.vehicles.get(&id)?;
                if v.kind != Kind::Cart(CartKind::Tnt) {
                    return None;
                }
                let speed_sqr = float(a, 1)?.max(0.0);
                self.explode_tnt_cart(id, speed_sqr);
                ok(true)
            }
            _ => None,
        }
    }

    fn vehicle_get(&mut self, id: i32, key: &str) -> Option<Vec<String>> {
        let v = self.vehicles.get(&id)?;
        let cart = matches!(v.kind, Kind::Cart(_));
        match key {
            "container" => one(v.container?.0),
            "damage" => one(v.damage),
            "max_speed" if cart => one(v.max_speed.unwrap_or(0.4)),
            "slow_when_empty" if cart => one(u8::from(v.slow_when_empty)),
            "flying_mod" if cart => triple(v.flying_mod),
            "derailed_mod" if cart => triple(v.derailed_mod),
            "rail_accel" if cart => one(v.rail_accel),
            "fuel" if v.kind == Kind::Cart(CartKind::Furnace) => one(v.fuel),
            "fuse" if v.kind == Kind::Cart(CartKind::Tnt) => one(v.fuse),
            "tnt_power" if v.kind == Kind::Cart(CartKind::Tnt) => one(v.tnt_power),
            "tnt_factor" if v.kind == Kind::Cart(CartKind::Tnt) => one(v.tnt_speed_factor),
            "enabled" if v.kind == Kind::Cart(CartKind::Hopper) => one(u8::from(v.enabled)),
            "command" if v.kind == Kind::Cart(CartKind::CommandBlock) => {
                one(v.command.as_ref().map_or("", |c| c.command.as_str()))
            }
            // `AbstractBoat.Status` by name
            "status" => {
                let Body::Boat(b) = &v.body else {
                    return None;
                };
                one(match b.status {
                    Status::InWater => "IN_WATER",
                    Status::UnderWater => "UNDER_WATER",
                    Status::UnderFlowingWater => "UNDER_FLOWING_WATER",
                    Status::OnLand => "ON_LAND",
                    Status::InAir => "IN_AIR",
                })
            }
            // delay, min delay, max delay, spawn count, max nearby, player range, spawn range, entity
            "spawner" => {
                let s = v.spawner.as_ref()?;
                let entity = s
                    .spawn_data
                    .as_ref()
                    .or_else(|| s.spawn_potentials.first().map(|p| &p.data))
                    .and_then(|d| match d.get("entity") {
                        Some(composter_nbt::Tag::Compound(e)) => e.get_str("id").map(str::to_owned),
                        _ => None,
                    })
                    .unwrap_or_else(|| "minecraft:pig".to_owned());
                Some(vec![
                    s.delay.to_string(),
                    s.min_delay.to_string(),
                    s.max_delay.to_string(),
                    s.spawn_count.to_string(),
                    s.max_nearby_entities.to_string(),
                    s.required_player_range.to_string(),
                    s.spawn_range.to_string(),
                    entity,
                ])
            }
            _ => None,
        }
    }

    fn vehicle_set(&mut self, id: i32, key: &str, a: &[String]) -> Option<Vec<String>> {
        let v = self.vehicles.get_mut(&id)?;
        let cart = matches!(v.kind, Kind::Cart(_));
        let kind = v.kind;
        match key {
            "damage" => v.damage = float(a, 2)?.clamp(0.0, 1.0e9) as f32,
            "max_speed" if cart => {
                let m = float(a, 2)?;
                if m < 0.0 {
                    return None;
                }
                v.max_speed = Some(m.min(1.0e3));
            }
            "slow_when_empty" if cart => v.slow_when_empty = int(a, 2) != 0,
            "flying_mod" if cart => v.flying_mod = triple_arg(a, 2)?,
            "derailed_mod" if cart => v.derailed_mod = triple_arg(a, 2)?,
            "rail_accel" if cart => v.rail_accel = float(a, 2)?,
            "fuel" if kind == Kind::Cart(CartKind::Furnace) => v.fuel = int(a, 2).max(0),
            "fuse" if kind == Kind::Cart(CartKind::Tnt) => v.fuse = int(a, 2).max(-1),
            "tnt_power" if kind == Kind::Cart(CartKind::Tnt) => v.tnt_power = float(a, 2)? as f32,
            "tnt_factor" if kind == Kind::Cart(CartKind::Tnt) => {
                v.tnt_speed_factor = float(a, 2)? as f32;
            }
            "enabled" if kind == Kind::Cart(CartKind::Hopper) => v.enabled = int(a, 2) != 0,
            "command" if kind == Kind::Cart(CartKind::CommandBlock) => {
                let c = v.command.as_mut()?;
                c.command = text(a, 2).to_owned();
                // `BaseCommandBlock.setCommand` leaves the success count alone.
            }
            "spawner" if kind == Kind::Cart(CartKind::Spawner) => {
                let s = v.spawner.as_mut()?;
                let value = int(a, 3);
                match text(a, 2) {
                    "delay" => s.delay = value,
                    "min_delay" => s.min_delay = value.max(0),
                    "max_delay" => s.max_delay = value.max(1),
                    "count" => s.spawn_count = value.max(0),
                    "max_nearby" => s.max_nearby_entities = value.max(0),
                    "player_range" => s.required_player_range = value.max(0),
                    "spawn_range" => s.spawn_range = value.max(0),
                    "entity" => {
                        let entity = text(a, 3);
                        composter_data::entities::id(entity)?;
                        let data = composter_nbt::Compound::new().with(
                            "entity",
                            composter_nbt::Tag::Compound(composter_nbt::Compound::new().with("id", entity)),
                        );
                        s.spawn_data = Some(data.clone());
                        s.spawn_potentials = vec![composter_world::SpawnPotential { weight: 1, data }];
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
        ok(true)
    }

    /// `Entity.setDeltaMovement` of a vehicle (a plugin's `Vehicle.setVelocity`).
    pub(in crate::game) fn vehicle_set_velocity(&mut self, id: i32, velocity: Velocity) -> bool {
        let Some(v) = self.vehicles.get_mut(&id) else {
            return false;
        };
        v.velocity = velocity;
        match &mut v.body {
            Body::Boat(b) => b.vel = [velocity.x, velocity.y, velocity.z],
            Body::Cart(c) => c.vel = [velocity.x, velocity.y, velocity.z],
        }
        v.on_ground = false;
        true
    }

    /// `Entity.teleportTo` of a vehicle: it and its riders move.
    pub(in crate::game) fn vehicle_teleport(&mut self, id: i32, position: Position) -> bool {
        if !self.vehicles.contains_key(&id) || !self.chunks.ensure(position.chunk()) {
            return false;
        }
        if let Some(v) = self.vehicles.get_mut(&id) {
            v.position = position;
            v.on_ground = false;
            match &mut v.body {
                Body::Boat(b) => b.pos = [position.x, position.y, position.z],
                Body::Cart(c) => c.pos = [position.x, position.y, position.z],
            }
        }
        self.snap_riders(id);
        true
    }
}

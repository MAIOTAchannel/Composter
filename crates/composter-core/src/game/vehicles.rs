//! Boats, chest boats, rafts and minecarts as entities: placing, riding, driving, breaking and
//! persistence.
//!
//! Boats are driven by the rider's client on Java (the server validates each reported position
//! like `handleMoveVehicle`); ridden from Bedrock, and when nobody rides them, the server
//! simulates them (`boat.rs`). Minecarts are always simulated by the server (`minecart.rs`):
//! Java clients only interpolate the old minecart behaviour. Rails live in `rails.rs`.
//!
//! Chest boats and the chest and hopper minecarts have a shared inventory with a screen
//! (`cargo.rs`); the hopper minecart collects items, the furnace minecart pushes itself, the TNT
//! minecart explodes by fuse, speed or fall, the command block minecart runs its command on an
//! activator rail and the spawner minecart spawns mobs. Not modelled: the new minecart behaviour
//! of 26.x (the `minecart_improvements` experiment).

use composter_data::{blocks, entities, items};
use composter_world::{BlockPos, BlockState, EntityCommon, EntityData, EntityRecord, Face};
use uuid::Uuid;

use super::explosion::Spec;
use super::phys::Bx;
use super::rails::{self, Rail, RailKind, RailWorld};
use super::{EntityState, Game};
use crate::session::{
    Edition, GameMode, Hand, ItemStack, Position, Rotation, VehicleSpawn, Velocity, ViewUpdate,
};

pub(super) mod api;
pub(super) mod boat;
pub(in crate::game) mod cargo;
pub(super) mod minecart;

use boat::{BoatBody, BoatInput, BoatWorld};
use minecart::{CartBody, CartWorld};

/// What a cart carries or does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum CartKind {
    Rideable,
    Chest,
    Furnace,
    Hopper,
    Tnt,
    CommandBlock,
    Spawner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum Kind {
    Boat { chest: bool, variant: u8 },
    Cart(CartKind),
}

const WOODS: [&str; 10] = [
    "oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "mangrove", "cherry", "pale_oak",
    "bamboo",
];

/// The registry name and kind of a vehicle item or entity name.
pub(in crate::game) fn parse(name: &str) -> Option<(&'static str, Kind)> {
    let registered = entities::name(entities::id(name)?)?;
    let short = registered.strip_prefix("minecraft:")?;
    let kind = match short {
        "minecart" => Kind::Cart(CartKind::Rideable),
        "chest_minecart" => Kind::Cart(CartKind::Chest),
        "furnace_minecart" => Kind::Cart(CartKind::Furnace),
        "hopper_minecart" => Kind::Cart(CartKind::Hopper),
        "tnt_minecart" => Kind::Cart(CartKind::Tnt),
        "command_block_minecart" => Kind::Cart(CartKind::CommandBlock),
        "spawner_minecart" => Kind::Cart(CartKind::Spawner),
        s if s.ends_with("_boat") || s.ends_with("_raft") => {
            let wood = s.split('_').next().unwrap_or("oak");
            let wood = if s.starts_with("dark_oak") {
                "dark_oak"
            } else if s.starts_with("pale_oak") {
                "pale_oak"
            } else {
                wood
            };
            Kind::Boat {
                chest: s.contains("chest"),
                variant: WOODS.iter().position(|w| *w == wood).unwrap_or(0) as u8,
            }
        }
        _ => return None,
    };
    Some((registered, kind))
}

pub(in crate::game) enum Body {
    Boat(BoatBody),
    Cart(CartBody),
}

pub(in crate::game) struct Vehicle {
    pub uuid: Uuid,
    pub name: &'static str,
    pub kind: Kind,
    pub position: Position,
    pub rotation: Rotation,
    pub velocity: Velocity,
    pub on_ground: bool,
    pub(in crate::game) body: Body,
    pub synced: EntityState,
    pub common: EntityCommon,
    /// `AbstractBoat.damage` / `VehicleEntity.hurtTime` accumulation.
    damage: f32,
    hurt_at: u64,
    /// TNT minecart fuse in ticks, `-1` while not lit.
    pub(in crate::game) fuse: i32,
    /// Furnace minecart fuel and push direction.
    pub(in crate::game) fuel: i32,
    pub(in crate::game) push: [f64; 3],
    /// Tick up to which the rider's client drives this boat.
    client_until: u64,
    /// The detector rail the cart currently presses.
    pressing: Option<BlockPos>,
    /// The window container that holds the slots of a chest boat or a container minecart.
    pub(in crate::game) container: Option<crate::extension::ContainerId>,
    /// `LootTable` and `LootTableSeed` that have not been rolled yet.
    pub(in crate::game) loot: Option<(String, i64)>,
    /// Hopper minecart: collecting items (`Enabled`).
    pub(in crate::game) enabled: bool,
    /// TNT minecart: `explosion_power` and `explosion_speed_factor`.
    pub(in crate::game) tnt_power: f32,
    pub(in crate::game) tnt_speed_factor: f32,
    /// Command block minecart: the command (`BaseCommandBlock`).
    pub(in crate::game) command: Option<composter_world::CommandBlock>,
    /// Spawner minecart: the spawner logic (`BaseSpawner`).
    pub(in crate::game) spawner: Option<composter_world::Spawner>,
    /// `tickCount`.
    pub(in crate::game) age: u64,
    /// Command block minecart: `tickCount` of the last activation.
    pub(in crate::game) last_activated: u64,
    /// Cart: the distance fallen since it was last on a rail or the ground.
    pub(in crate::game) fall: f64,
    /// Bukkit `Minecart` tuning (CraftBukkit keeps these on the entity, they are not saved):
    /// `setMaxSpeed` (`None`: 0.4), `setSlowWhenEmpty`, `setFlyingVelocityMod`,
    /// `setDerailedVelocityMod` and `setPoweredRailAccelerationMultiplier`.
    pub(in crate::game) max_speed: Option<f64>,
    pub(in crate::game) slow_when_empty: bool,
    pub(in crate::game) flying_mod: [f64; 3],
    pub(in crate::game) derailed_mod: [f64; 3],
    pub(in crate::game) rail_accel: f64,
}

/// `MinecartTNT.explode`: `explosion_power + explosion_speed_factor * random * 1.5 * min(speed, 5)`.
pub(in crate::game) fn tnt_cart_radius(power: f32, factor: f32, random: f64, speed_sqr: f64) -> f32 {
    let speed = speed_sqr.sqrt().min(5.0);
    (f64::from(power) + f64::from(factor) * random * 1.5 * speed) as f32
}

impl Vehicle {
    pub fn width(&self) -> f64 {
        match self.kind {
            Kind::Boat { .. } => boat::WIDTH,
            Kind::Cart(_) => 0.98,
        }
    }

    pub fn height(&self) -> f64 {
        match self.kind {
            Kind::Boat { .. } => boat::HEIGHT,
            Kind::Cart(_) => 0.7,
        }
    }

    pub fn bbox(&self) -> Bx {
        Bx::around(self.position, self.width(), self.height())
    }

    pub fn state(&self) -> EntityState {
        EntityState {
            position: self.position,
            rotation: self.rotation,
            on_ground: self.on_ground,
        }
    }

    pub fn spawn(&self) -> VehicleSpawn {
        VehicleSpawn {
            name: self.name,
            paddles: match &self.body {
                Body::Boat(b) => (b.paddle_left, b.paddle_right),
                Body::Cart(_) => (false, false),
            },
            boat_variant: match self.kind {
                Kind::Boat { variant, .. } => variant,
                Kind::Cart(_) => 0,
            },
        }
    }

    /// Where the rider with seat `index` of `count` sits relative to the vehicle's origin
    /// (`x` right, `y` up, `z` forward in the vehicle's frame).
    pub fn seat_offset(&self, index: usize, count: usize) -> [f64; 3] {
        match self.kind {
            // `AbstractChestBoat.getSinglePassengerXOffset`: the lone rider sits 0.15 forward.
            Kind::Boat { chest: true, .. } if count <= 1 => [0.0, 0.0625, 0.15],
            Kind::Boat { .. } => boat::seat_offset(index, count),
            Kind::Cart(_) => [0.0, 0.0, 0.0],
        }
    }

    fn set_position(&mut self, pos: [f64; 3]) {
        self.position = Position {
            x: pos[0],
            y: pos[1],
            z: pos[2],
        };
    }

    pub(super) fn to_record(&self, slots: Option<&[Option<ItemStack>]>) -> EntityRecord {
        let mut common = self.common.clone();
        if cargo::slots_of(self.kind) > 0 {
            self.write_cargo(&mut common, slots);
        }
        match self.kind {
            Kind::Cart(CartKind::Tnt) => {
                // `MinecartTNT.addAdditionalSaveData`: the fuse always, the power and the
                // speed factor only when they differ from the defaults.
                common.extra.0.remove("TNTFuse");
                common.extra.insert("fuse", self.fuse);
                for (key, value, default) in [
                    ("explosion_power", self.tnt_power, 4.0),
                    ("explosion_speed_factor", self.tnt_speed_factor, 1.0),
                ] {
                    if value != default {
                        common.extra.insert(key, value);
                    } else {
                        common.extra.0.remove(key);
                    }
                }
            }
            Kind::Cart(CartKind::Hopper) => {
                common.extra.insert("Enabled", self.enabled);
            }
            Kind::Cart(CartKind::CommandBlock) => {
                if let Some(command) = &self.command
                    && let Some(state) = blocks::default_state("minecraft:command_block")
                    && let Some(saved) = composter_anvil::block_entity_to_nbt(
                        state,
                        &composter_world::BlockEntity::CommandBlock(Box::new(command.clone())),
                    )
                {
                    for key in ["Command", "SuccessCount", "CustomName", "TrackOutput", "LastOutput"] {
                        match saved.get(key) {
                            Some(tag) => {
                                common.extra.insert(key, tag.clone());
                            }
                            None => {
                                common.extra.0.remove(key);
                            }
                        }
                    }
                }
            }
            Kind::Cart(CartKind::Spawner) => {
                if let Some(spawner) = &self.spawner
                    && let Some(state) = blocks::default_state("minecraft:spawner")
                    && let Some(saved) = composter_anvil::block_entity_to_nbt(
                        state,
                        &composter_world::BlockEntity::Spawner(Box::new(spawner.clone())),
                    )
                {
                    for (key, tag) in saved.0 {
                        if key != "id" {
                            common.extra.insert(key.as_str(), tag);
                        }
                    }
                }
            }
            Kind::Cart(CartKind::Furnace) => {
                common
                    .extra
                    .insert("Fuel", self.fuel.clamp(0, i32::from(i16::MAX)) as i16);
                common.extra.insert("PushX", self.push[0]);
                common.extra.insert("PushZ", self.push[2]);
            }
            _ => {}
        }
        EntityRecord {
            id: self.name.to_string(),
            uuid: self.uuid,
            position: [self.position.x, self.position.y, self.position.z],
            motion: [self.velocity.x, self.velocity.y, self.velocity.z],
            rotation: [self.rotation.yaw, 0.0],
            on_ground: self.on_ground,
            common,
            data: EntityData::Vehicle,
        }
    }
}

/// `getDropItem`: the item a broken vehicle leaves (the command block and spawner minecarts
/// leave a plain minecart).
fn drop_item_of(name: &str) -> &str {
    match name {
        "minecraft:command_block_minecart" | "minecraft:spawner_minecart" => "minecraft:minecart",
        other => other,
    }
}

/// What the physics modules read from the world.
struct Terrain<'a>(&'a Game);

impl RailWorld for Terrain<'_> {
    fn rail(&self, pos: BlockPos) -> Option<Rail> {
        self.0.block_at(pos).and_then(Rail::parse)
    }

    fn has_signal(&self, pos: BlockPos) -> bool {
        composter_blocks::redstone::has_neighbor_signal(self.0, pos)
    }
}

impl CartWorld for Terrain<'_> {
    fn conductor(&self, pos: BlockPos) -> bool {
        self.0
            .block_at(pos)
            .is_some_and(blocks::is_redstone_conductor)
    }

    fn solid(&self, pos: BlockPos) -> bool {
        self.0
            .block_at(pos)
            .is_none_or(|s| blocks::is_solid_full_cube(s) && Rail::parse(s).is_none())
    }
}

impl BoatWorld for Terrain<'_> {
    fn water_surface(&self, pos: BlockPos) -> Option<(f64, bool)> {
        let fluid = blocks::fluid(self.0.block_at(pos)?)?;
        if fluid.kind != blocks::FluidKind::Water {
            return None;
        }
        // A source (or falling) block is 8/9 high; flowing water is `amount / 9`.
        let height = f64::from(fluid.amount) / 9.0;
        Some((f64::from(pos.y) + height, !fluid.is_source))
    }

    fn friction_at(&self, pos: BlockPos) -> Option<f32> {
        let state = self.0.block_at(pos)?;
        if !blocks::is_solid_full_cube(state) {
            return None;
        }
        Some(match blocks::name(state) {
            Some("minecraft:ice" | "minecraft:packed_ice" | "minecraft:frosted_ice") => 0.98,
            Some("minecraft:blue_ice") => 0.989,
            Some("minecraft:slime_block") => 0.8,
            _ => 0.6,
        })
    }
}

impl Game {
    /// Adds a vehicle of the given entity (or item) name standing at `position`.
    pub(super) fn spawn_vehicle(
        &mut self,
        name: &str,
        position: Position,
        yaw: f32,
    ) -> Option<i32> {
        let (name, kind) = parse(name)?;
        if !self.chunks.is_loaded(position.chunk()) {
            return None;
        }
        let id = self.alloc_entity_id();
        let rotation = Rotation { yaw, pitch: 0.0 };
        let body = match kind {
            Kind::Boat { .. } => {
                Body::Boat(BoatBody::new([position.x, position.y, position.z], yaw))
            }
            Kind::Cart(_) => {
                let mut cart = CartBody::new([position.x, position.y, position.z]);
                cart.yaw = yaw;
                Body::Cart(cart)
            }
        };
        let vehicle = Vehicle {
            uuid: self.rng.uuid(),
            name,
            kind,
            position,
            rotation,
            velocity: Velocity::default(),
            on_ground: false,
            body,
            synced: EntityState {
                position,
                rotation,
                on_ground: false,
            },
            common: EntityCommon::default(),
            damage: 0.0,
            hurt_at: 0,
            fuse: -1,
            fuel: 0,
            push: [0.0; 3],
            client_until: 0,
            pressing: None,
            container: None,
            loot: None,
            enabled: true,
            tnt_power: 4.0,
            tnt_speed_factor: 1.0,
            command: matches!(kind, Kind::Cart(CartKind::CommandBlock))
                .then(composter_world::CommandBlock::default),
            spawner: matches!(kind, Kind::Cart(CartKind::Spawner))
                .then(composter_world::Spawner::default),
            age: 0,
            last_activated: 0,
            fall: 0.0,
            max_speed: None,
            slow_when_empty: true,
            flying_mod: [0.95; 3],
            derailed_mod: [0.5; 3],
            rail_accel: 1.0,
        };
        self.vehicles.insert(id, vehicle);
        self.attach_cargo(id, None);
        // VehicleCreateEvent: cancelling it removes the vehicle again.
        if self.listening() && self.occur("vehicle_create", Vec::new(), &mut vec![f64::from(id)]) {
            self.take_vehicle(id);
            return None;
        }
        Some(id)
    }

    /// A stored vehicle made live again, with its stored passengers.
    pub(super) fn restore_vehicle(&mut self, mut record: EntityRecord) -> Option<i32> {
        let passengers = std::mem::take(&mut record.common.passengers);
        let id = self.spawn_vehicle(
            &record.id,
            Position {
                x: record.position[0].clamp(-3.0e7, 3.0e7),
                y: record.position[1].clamp(-2.0e7, 2.0e7),
                z: record.position[2].clamp(-3.0e7, 3.0e7),
            },
            record.rotation[0],
        )?;
        let v = self.vehicles.get_mut(&id)?;
        v.uuid = record.uuid;
        v.velocity = Velocity {
            x: record.motion[0],
            y: record.motion[1],
            z: record.motion[2],
        };
        v.on_ground = record.on_ground;
        let mut common = record.common;
        let int = |t: Option<&composter_nbt::Tag>| match t {
            Some(composter_nbt::Tag::Int(v)) => Some(*v),
            Some(composter_nbt::Tag::Short(v)) => Some(i32::from(*v)),
            _ => None,
        };
        let float = |t: Option<&composter_nbt::Tag>, default: f32| match t {
            Some(composter_nbt::Tag::Float(v)) => v.clamp(0.0, 128.0),
            Some(composter_nbt::Tag::Double(v)) => (*v as f32).clamp(0.0, 128.0),
            _ => default,
        };
        // `fuse` of 26.x, `TNTFuse` of older saves.
        v.fuse = int(common.extra.get("fuse"))
            .or_else(|| int(common.extra.get("TNTFuse")))
            .unwrap_or(-1);
        v.tnt_power = float(common.extra.get("explosion_power"), 4.0);
        v.tnt_speed_factor = float(common.extra.get("explosion_speed_factor"), 1.0);
        v.enabled = !matches!(common.extra.get("Enabled"), Some(composter_nbt::Tag::Byte(0)));
        let size = cargo::slots_of(v.kind);
        let stored = (size > 0).then(|| cargo::read_cargo(&common, size));
        match v.kind {
            Kind::Cart(CartKind::CommandBlock) => {
                if let Some(state) = blocks::default_state("minecraft:command_block")
                    && let Some(composter_world::BlockEntity::CommandBlock(cb)) =
                        composter_anvil::block_entity_from_nbt(state, &common.extra)
                {
                    v.command = Some(*cb);
                }
            }
            Kind::Cart(CartKind::Spawner) => {
                if let Some(state) = blocks::default_state("minecraft:spawner")
                    && let Some(composter_world::BlockEntity::Spawner(sp)) =
                        composter_anvil::block_entity_from_nbt(state, &common.extra)
                {
                    v.spawner = Some(*sp);
                }
            }
            _ => {}
        }
        if let Some(composter_nbt::Tag::Short(f)) = common.extra.get("Fuel") {
            v.fuel = i32::from(*f);
        }
        v.push = [
            double_of(common.extra.get("PushX")),
            0.0,
            double_of(common.extra.get("PushZ")),
        ];
        common.extra.0.remove("TNTFuse");
        v.common = common;
        if let Some((loot, slots)) = stored {
            v.loot = loot;
            self.attach_cargo(id, Some(slots));
        }
        let v = self.vehicles.get_mut(&id)?;
        match &mut v.body {
            Body::Boat(b) => b.vel = [record.motion[0], record.motion[1], record.motion[2]],
            Body::Cart(c) => c.vel = [record.motion[0], record.motion[1], record.motion[2]],
        }
        let unrestored = self.restore_riders(id, passengers);
        self.vehicles.get_mut(&id)?.common.passengers = unrestored;
        Some(id)
    }

    /// Seats stored passengers the server can simulate. The caller keeps the rest for saving.
    pub(super) fn restore_riders(
        &mut self,
        vehicle: i32,
        passengers: Vec<EntityRecord>,
    ) -> Vec<EntityRecord> {
        let mut unrestored = Vec::new();
        for record in passengers {
            let rider = match record.data {
                EntityData::Mob { .. } => self.restore_mob(record.clone()),
                EntityData::Vehicle => self.restore_vehicle(record.clone()),
                _ => None,
            };
            if let Some(rider) = rider {
                self.rides.link(rider, vehicle);
            } else {
                unrestored.push(record);
            }
        }
        self.snap_riders(vehicle);
        unrestored
    }

    /// The stored form of a mob or vehicle with both simulated and unmodelled passengers.
    pub(super) fn record_with_riders(&self, id: i32) -> Option<EntityRecord> {
        let mut record = if let Some(v) = self.vehicles.get(&id) {
            v.to_record(self.vehicle_slots(id))
        } else {
            self.mobs.get(&id)?.to_record(self.ticks)?
        };
        let mut passengers: Vec<_> = self
            .rides
            .riders(id)
            .iter()
            .filter_map(|r| self.record_with_riders(*r))
            .collect();
        passengers.append(&mut record.common.passengers);
        record.common.passengers = passengers;
        Some(record)
    }

    /// Forgets `id` and everything that rides it (used when a chunk's entities are stored).
    pub(super) fn remove_with_riders(&mut self, id: i32) {
        for rider in self.rides.riders(id).to_vec() {
            if self.mobs.contains_key(&rider) || self.vehicles.contains_key(&rider) {
                self.remove_with_riders(rider);
            }
        }
        self.mobs.remove(&id);
        self.take_vehicle(id);
        self.rides.forget(id);
    }

    /// Takes vehicle `id` out of the world together with the window container of its inventory
    /// (the viewers are closed; the slots are not dropped).
    pub(super) fn take_vehicle(&mut self, id: i32) -> Option<Vehicle> {
        let v = self.vehicles.remove(&id)?;
        if let Some(cid) = v.container {
            self.detach_cargo(cid);
        }
        Some(v)
    }

    // ---- placing ----

    /// `BoatItem.use` / `MinecartItem` air use: a boat is put on the water or ground in front of
    /// the player. False if the held item is not a boat.
    pub(super) fn try_place_boat_item(
        &mut self,
        i: usize,
        hand: Hand,
        rotation: Option<Rotation>,
    ) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(name) = self.players[i].inventory[slot]
            .as_ref()
            .and_then(|s| items::name(s.item))
        else {
            return false;
        };
        let Some((entity, Kind::Boat { .. })) = parse(name) else {
            return false;
        };
        let p = &self.players[i];
        if !matches!(p.game_mode, GameMode::Survival | GameMode::Creative) {
            return true;
        }
        let rotation = rotation.unwrap_or(p.rotation);
        let (yaw, pitch) = (
            f64::from(rotation.yaw).to_radians(),
            f64::from(rotation.pitch).to_radians(),
        );
        let dir = [
            -yaw.sin() * pitch.cos(),
            -pitch.sin(),
            yaw.cos() * pitch.cos(),
        ];
        let eye = [
            p.position.x,
            p.position.y + super::mining::eye_height(p.sneaking),
            p.position.z,
        ];
        let Some(at) = self.boat_target(eye, dir, 5.0) else {
            return true;
        };
        let bx = Bx::around(at, boat::WIDTH, boat::HEIGHT);
        let mut obstacles = Vec::new();
        self.gather_collision(&bx.inflate(0.0, 0.1, 0.0), None, &mut obstacles);
        if obstacles.iter().any(|o| o.intersects(&bx)) {
            return true;
        }
        if self.vehicles.values().any(|v| v.bbox().intersects(&bx)) {
            return true;
        }
        if let Some(id) = self.spawn_vehicle(entity, at, rotation.yaw) {
            // `EntityPlaceEvent`: a cancelled boat is taken back and the item stays.
            let cell = BlockPos::new(at.x.floor() as i32, (at.y - 0.01).floor() as i32, at.z.floor() as i32);
            if !self.entity_place_allowed(id, i, hand, cell, Face::Up) {
                self.remove_with_riders(id);
                return true;
            }
            self.consume_hand_item(i, hand);
        }
        true
    }

    /// Where a boat is set down for a ray from `eye`: on top of the first water or solid cell.
    pub(in crate::game) fn boat_target(
        &self,
        eye: [f64; 3],
        dir: [f64; 3],
        reach: f64,
    ) -> Option<Position> {
        let mut t = 0.0;
        while t <= reach {
            let p = [
                eye[0] + dir[0] * t,
                eye[1] + dir[1] * t,
                eye[2] + dir[2] * t,
            ];
            let cell = BlockPos::new(
                p[0].floor() as i32,
                p[1].floor() as i32,
                p[2].floor() as i32,
            );
            if let Some(state) = self.block_at(cell) {
                if let Some(f) = blocks::fluid(state).filter(|f| f.kind == blocks::FluidKind::Water)
                {
                    let top = f64::from(cell.y) + f64::from(f.amount) / 9.0;
                    if p[1] <= top {
                        return Some(Position {
                            x: p[0],
                            y: top,
                            z: p[2],
                        });
                    }
                } else if blocks::is_solid_full_cube(state) {
                    return Some(Position {
                        x: p[0],
                        y: f64::from(cell.y) + 1.0,
                        z: p[2],
                    });
                }
            }
            t += 0.05;
        }
        None
    }

    /// `MinecartItem.useOn`: a cart is put on the clicked rail.
    pub(super) fn use_minecart_item(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        clicked: BlockState,
    ) -> bool {
        let Some(rail) = Rail::parse(clicked) else {
            return false;
        };
        let slot = self.hand_slot(i, hand);
        let Some(name) = self.players[i].inventory[slot]
            .as_ref()
            .and_then(|s| items::name(s.item))
        else {
            return false;
        };
        let Some((entity, Kind::Cart(_))) = parse(name) else {
            return false;
        };
        let lift = if rail.shape.is_ascending() { 0.5 } else { 0.0 };
        let at = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + 0.0625 + lift,
            z: f64::from(pos.z) + 0.5,
        };
        if self
            .vehicles
            .values()
            .any(|v| v.bbox().intersects(&Bx::around(at, 0.98, 0.7)))
        {
            return true;
        }
        let yaw = self.players[i].rotation.yaw;
        if let Some(id) = self.spawn_vehicle(entity, at, yaw) {
            // `EntityPlaceEvent`: a cancelled cart is taken back and the item stays.
            if !self.entity_place_allowed(id, i, hand, pos, Face::Up) {
                self.remove_with_riders(id);
                return true;
            }
            self.consume_hand_item(i, hand);
        }
        true
    }

    // ---- interaction ----

    /// A right click on a vehicle: boards it, fuels a furnace cart, opens an inventory or the
    /// command screen. True if `target` is a vehicle.
    pub(super) fn interact_vehicle(&mut self, i: usize, target: i32, hand: Hand) -> bool {
        let Some(v) = self.vehicles.get(&target) else {
            return false;
        };
        let p = &self.players[i];
        let eye = Position {
            y: p.position.y + super::mining::eye_height(p.sneaking),
            ..p.position
        };
        if !super::combat::within_box_range(eye, v.bbox(), 6.0) {
            return true;
        }
        let held = self.players[i].inventory[self.hand_slot(i, hand)]
            .as_ref()
            .map(|s| s.item);
        let kind = v.kind;
        let sneaking = self.players[i].sneaking;
        match kind {
            Kind::Cart(CartKind::Furnace) => {
                // `MinecartFurnace.interact`: fuel in, the cart pushes away from the player.
                let at = self.players[i].position;
                let v = self.vehicles.get_mut(&target).expect("checked");
                if held.is_some_and(|item| composter_data::tags::item_has_tag(item, "furnace_minecart_fuel"))
                    && v.fuel + 3600 <= 32000
                {
                    v.fuel += 3600;
                    v.push = [v.position.x - at.x, 0.0, v.position.z - at.z];
                    self.consume_hand_item(i, hand);
                }
            }
            Kind::Cart(CartKind::Rideable) if !sneaking => {
                let rider = self.players[i].entity_id;
                if self.rides.vehicle(rider).is_none() && self.mount_entity(rider, target) {
                    self.players[i].sneaking = false;
                }
            }
            Kind::Boat { chest, .. } => {
                // `AbstractBoat.interact`: a player boards a boat unless he sneaks; a chest boat
                // that cannot take another rider (or whose visitor sneaks) opens its chest.
                let rider = self.players[i].entity_id;
                let room = self.rides.riders(target).len() < super::riding::seat_count(self.vehicles[&target].name)
                    && !self.eye_in_water(i);
                if !sneaking && room {
                    if self.rides.vehicle(rider).is_none() && self.mount_entity(rider, target) {
                        self.players[i].sneaking = false;
                    }
                } else if chest {
                    self.open_vehicle_container(i, target);
                }
            }
            Kind::Cart(CartKind::Chest | CartKind::Hopper) => {
                self.open_vehicle_container(i, target);
            }
            // `MinecartCommandBlock.interact`: the command screen opens on the client of a game
            // master; the server only answers its `set_command_minecart` (`set_minecart_command`).
            _ => {}
        }
        true
    }

    fn eye_in_water(&self, i: usize) -> bool {
        let p = &self.players[i];
        let eye = BlockPos::new(
            p.position.x.floor() as i32,
            (p.position.y + super::mining::eye_height(p.sneaking)).floor() as i32,
            p.position.z.floor() as i32,
        );
        self.block_at(eye)
            .and_then(blocks::fluid)
            .is_some_and(|f| f.kind == blocks::FluidKind::Water)
    }

    /// `HasCustomInventoryScreen.openCustomInventoryScreen` for the vehicle player `i` rides:
    /// the client pressed its inventory key.
    pub(super) fn open_ridden_inventory(&mut self, i: usize) {
        let rider = self.players[i].entity_id;
        let Some(vehicle) = self.rides.vehicle(rider) else {
            return;
        };
        if self.vehicles.get(&vehicle).is_some_and(|v| matches!(v.kind, Kind::Boat { chest: true, .. })) {
            self.open_vehicle_container(i, vehicle);
        } else if self.mobs.contains_key(&vehicle) {
            self.open_mount_screen(i, vehicle);
        }
    }

    /// A hit on a vehicle (`VehicleEntity.hurtServer`): damage piles up and past 40 it breaks.
    pub(super) fn hit_vehicle(&mut self, i: usize, target: i32, amount: f32) {
        let creative = self.players[i].game_mode == GameMode::Creative;
        let ticks = self.ticks;
        if !self.vehicles.contains_key(&target) {
            return;
        }
        let mut amount = amount;
        let uuid = self.players[i].profile.uuid.to_string();
        if self.listening() {
            // VehicleDamageEvent: the attacker and the damage (a plugin may change it).
            let mut nums = vec![f64::from(target), f64::from(amount)];
            if self.occur("vehicle_damage", vec![uuid.clone()], &mut nums) {
                return;
            }
            amount = nums.get(1).map_or(amount, |&a| a as f32);
        }
        let Some(v) = self.vehicles.get_mut(&target) else {
            return;
        };
        v.hurt_at = ticks;
        v.damage += amount * 10.0;
        if creative || v.damage > 40.0 {
            if self.listening() && self.occur("vehicle_destroy", vec![uuid], &mut vec![f64::from(target)]) {
                // VehicleDestroyEvent cancelled: the vehicle stays, on the edge of breaking.
                if let Some(v) = self.vehicles.get_mut(&target) {
                    v.damage = 40.0;
                }
                return;
            }
            if creative {
                // `hurtServer`: a creative player's hit just discards the vehicle.
                self.discard_vehicle(target);
            } else {
                self.destroy_vehicle_by(target, true, Some(i), false);
            }
        }
    }

    /// `AbstractBoat.destroy` / `AbstractMinecart.destroy`: the vehicle breaks, its contents
    /// and its item drop. `by` is the player who broke it (the piglins around get angry);
    /// `ignites` is a fire, explosion or burning projectile (`damageSourceIgnitesTnt`).
    pub(super) fn destroy_vehicle_by(
        &mut self,
        id: i32,
        drop_item: bool,
        by: Option<usize>,
        ignites: bool,
    ) {
        let Some(v) = self.vehicles.get(&id) else {
            return;
        };
        if let Kind::Cart(CartKind::Tnt) = v.kind {
            // `MinecartTNT.destroy`: a fast or ignited cart does not break, it lights its fuse.
            let speed_sqr = v.velocity.x * v.velocity.x + v.velocity.z * v.velocity.z;
            if ignites || speed_sqr >= f64::from(0.01_f32) {
                if v.fuse < 0 {
                    self.prime_tnt_cart(id);
                    let fuse = (self.rng.below(20) + self.rng.below(20)) as i32;
                    if let Some(v) = self.vehicles.get_mut(&id).filter(|v| v.fuse >= 0) {
                        v.fuse = fuse;
                    }
                }
                return;
            }
        }
        let container = v.container.is_some();
        let (name, at) = (v.name, v.position);
        self.discard_vehicle(id);
        if drop_item
            && self.rule(composter_world::gamerules::Rule::EntityDrops)
            && let Some(item) = items::id(drop_item_of(name))
        {
            self.spawn_item_raw(at, ItemStack::new(item, 1), Velocity::default(), 10);
        }
        // `chestVehicleDestroyed`: the piglins that see the player are angry.
        if container && self.rule(composter_world::gamerules::Rule::EntityDrops) && let Some(i) = by {
            self.anger_nearby_piglins(i, true);
        }
    }

    /// `Entity.discard` of a vehicle: its riders get off, its contents drop (`remove` of a
    /// destroyed container entity), the detector rail it pressed is released.
    pub(super) fn discard_vehicle(&mut self, id: i32) {
        for rider in self.rides.riders(id).to_vec() {
            self.dismount_entity(rider);
        }
        if self.vehicles.get(&id).is_some_and(|v| v.container.is_some()) {
            self.drop_cargo(id);
        }
        let Some(v) = self.take_vehicle(id) else {
            return;
        };
        self.rides.forget(id);
        if let Some(pos) = v.pressing {
            self.release_detector(pos);
        }
    }

    /// `MinecartTNT.primeFuse`: the fuse burns for 80 ticks (`tnt_explodes` off: nothing).
    pub(super) fn prime_tnt_cart(&mut self, id: i32) {
        if !self.rule(composter_world::gamerules::Rule::TntExplodes) {
            return;
        }
        let Some(v) = self.vehicles.get_mut(&id) else {
            return;
        };
        v.fuse = 80;
        let at = v.position;
        self.mob_status(id, crate::session::EntityStatus::Event(70));
        self.world_sound("entity.tnt.primed", at, 1.0, 1.0);
    }

    /// `MinecartTNT.explode`: the power grows with the speed, the cart is gone.
    fn explode_tnt_cart(&mut self, id: i32, speed_sqr: f64) {
        let Some(v) = self.vehicles.get(&id) else {
            return;
        };
        let (at, power, factor, primed) = (v.position, v.tnt_power, v.tnt_speed_factor, v.fuse >= 0);
        if self.rule(composter_world::gamerules::Rule::TntExplodes) {
            let radius = tnt_cart_radius(power, factor, self.rng.next_f64(), speed_sqr);
            self.discard_vehicle(id);
            self.explode(Spec {
                center: [at.x, at.y, at.z],
                radius,
                fire: false,
                interaction: self
                    .destroy_interaction(composter_world::gamerules::Rule::TntExplosionDropDecay),
                source: super::explosion::Source {
                    mob: None,
                    entity: true,
                },
            });
        } else if primed {
            self.discard_vehicle(id);
        }
    }

    // ---- driving ----

    /// `handleMoveVehicle`: the controlling rider's reported vehicle position.
    pub(super) fn vehicle_move(&mut self, i: usize, position: Position, rotation: Rotation) {
        let rider = self.players[i].entity_id;
        let Some(vehicle) = self.rides.vehicle(rider) else {
            return;
        };
        if self.rides.controller(vehicle) != Some(rider)
            || ![position.x, position.y, position.z]
                .iter()
                .all(|v| v.is_finite())
            || !rotation.yaw.is_finite()
            || !rotation.pitch.is_finite()
        {
            return;
        }
        let Some(body) = self.body_of(vehicle) else {
            return;
        };
        let position = super::clamp_position(position);
        let (dx, dy, dz) = (
            position.x - body.position.x,
            position.y - body.position.y,
            position.z - body.position.z,
        );
        let mut reject = dx * dx + dy * dy + dz * dz > 100.0;
        if !reject {
            // The hull must not end up inside blocks (`vehicle moved wrongly`).
            let bx =
                Bx::around(position, body.width, body.height).inflate(-0.0625, -0.0625, -0.0625);
            let mut obstacles = Vec::new();
            self.gather_collision(&bx, None, &mut obstacles);
            reject = obstacles.iter().any(|o| o.intersects(&bx));
        }
        if reject {
            self.players[i].send(ViewUpdate::VehicleCorrection {
                position: body.position,
                rotation: Rotation {
                    yaw: body.yaw,
                    pitch: 0.0,
                },
            });
            return;
        }
        let ticks = self.ticks;
        let gravity_scale = if self.vehicles.contains_key(&vehicle) {
            2
        } else if self.mobs.get(&vehicle).is_some_and(|m| m.name().contains("ghast")) {
            0
        } else {
            1
        };
        let hull = Bx::around(position, body.width, body.height);
        self.note_vehicle_floating(i, dy, &hull, gravity_scale);
        if let Some(v) = self.vehicles.get_mut(&vehicle) {
            v.position = position;
            v.rotation.yaw = rotation.yaw;
            v.velocity = Velocity {
                x: dx,
                y: dy,
                z: dz,
            };
            v.client_until = ticks + 2;
            match &mut v.body {
                Body::Boat(b) => {
                    b.pos = [position.x, position.y, position.z];
                    b.yaw = rotation.yaw;
                    b.vel = [dx, dy, dz];
                }
                Body::Cart(c) => c.pos = [position.x, position.y, position.z],
            }
        } else if let Some(m) = self.mobs.get_mut(&vehicle) {
            m.position = position;
            m.rotation.yaw = rotation.yaw;
            m.rotation.pitch = rotation.pitch.clamp(-90.0, 90.0);
            m.velocity = Velocity {
                x: dx,
                y: dy,
                z: dz,
            };
        }
        self.snap_riders(vehicle);
    }

    /// `RiderInput`: remembers the keys of a riding player.
    pub(super) fn rider_input(&mut self, i: usize, input: crate::session::RiderInput) {
        let id = self.players[i].entity_id;
        self.players[i].input = input;
        if self.rides.vehicle(id).is_some() {
            self.rides.inputs.insert(id, input);
        } else {
            self.rides.inputs.remove(&id);
        }
    }

    /// Only the driver of an actual boat can submit strokes. In particular
    /// they must not become queued movement on a second seat, cart or mount.
    pub(super) fn paddle_boat(&mut self, i: usize, left: bool, right: bool) {
        let rider = self.players[i].entity_id;
        if let Some(vehicle) = self.rides.vehicle(rider)
            && self.rides.controller(vehicle) == Some(rider)
            && self.vehicles.get(&vehicle).is_some_and(|v| matches!(v.body, Body::Boat(_)))
            && (left || right)
        {
            self.rides.paddles.insert(rider, (left, right));
        } else {
            self.rides.paddles.remove(&rider);
        }
    }

    /// Sneaking leaves a vehicle.
    pub(super) fn sneak_dismount(&mut self, i: usize) {
        let id = self.players[i].entity_id;
        if self.rides.vehicle(id).is_some() {
            self.dismount_entity(id);
        }
    }

    // ---- the tick ----

    pub(super) fn tick_vehicles(&mut self) {
        self.process_rail_updates();
        let ids: Vec<i32> = self.vehicles.keys().copied().collect();
        let mut pressed: Vec<BlockPos> = Vec::new();
        let listening = self.listening();
        for id in ids {
            let Some(v) = self.vehicles.get(&id) else {
                continue;
            };
            let before = Some(v.position);
            if v.position.y < f64::from(composter_world::WORLD_MIN_Y) - 64.0 {
                self.discard_vehicle(id);
                continue;
            }
            if !self.chunks.is_loaded(v.position.chunk()) {
                continue;
            }
            // Flowing water and lava push boats and carts (`Entity.baseTick`).
            let body = v.bbox();
            let mut velocity = match &v.body {
                Body::Boat(b) => b.vel,
                Body::Cart(c) => c.vel,
            };
            for kind in [blocks::FluidKind::Water, blocks::FluidKind::Lava] {
                let (depth, flow) = self.fluid_push(&body, kind, false);
                if depth > 0.0 {
                    Game::apply_fluid_push(kind, flow, &mut velocity);
                }
            }
            let v = self.vehicles.get_mut(&id).expect("vehicle exists");
            match &mut v.body {
                Body::Boat(b) => b.vel = velocity,
                Body::Cart(c) => c.vel = velocity,
            }
            v.age += 1;
            match v.kind {
                Kind::Boat { .. } => self.tick_boat(id),
                Kind::Cart(kind) => {
                    if let Some(pos) = self.tick_cart(id) {
                        pressed.push(pos);
                    }
                    match kind {
                        CartKind::Hopper => self.tick_hopper_cart(id),
                        CartKind::Spawner if self.vehicles.contains_key(&id) => self.tick_spawner_cart(id),
                        _ => {}
                    }
                }
            }
            if let Some(v) = self.vehicles.get_mut(&id) {
                v.damage = (v.damage - 1.0).max(0.0);
            }
            self.snap_riders(id);
            if self.vehicles.contains_key(&id) && self.wants(crate::extension::interest::VEHICLE_UPDATE) {
                self.occur("vehicle_update", Vec::new(), &mut vec![self.dim.index() as f64, f64::from(id)]);
            }
            if listening && let Some(from) = before && let Some(v) = self.vehicles.get(&id) {
                let to = v.position;
                if (from.x, from.y, from.z) != (to.x, to.y, to.z) {
                    let mut nums = vec![f64::from(id), from.x, from.y, from.z, to.x, to.y, to.z];
                    self.occur("vehicle_move", Vec::new(), &mut nums);
                }
            }
        }
        self.update_detectors(&pressed);
    }

    fn rider_flags(&self, id: i32) -> (bool, bool, Option<i32>) {
        let riders = self.rides.riders(id);
        let controller = riders.first().copied();
        let player = controller.and_then(|c| self.players.iter().find(|p| p.entity_id == c));
        (
            !riders.is_empty(),
            player.is_some(),
            player
                .filter(|p| p.profile.edition == Edition::Java)
                .map(|p| p.entity_id),
        )
    }

    fn tick_boat(&mut self, id: i32) {
        let (has_passenger, has_player, java) = self.rider_flags(id);
        let ticks = self.ticks;
        let controller = self.rides.controller(id);
        let paddles = controller.and_then(|c| self.rides.paddles.get(&c)).copied();
        let input = controller.map(|c| {
            let k = self.rides.inputs.get(&c).copied().unwrap_or_default();
            if !(k.left || k.right || k.forward || k.back)
                && let Some((left, right)) = paddles
            {
                // Bedrock touch can send strokes without direction keys.
                // Invert AbstractBoat.controlBoat: a left stroke turns right.
                BoatInput {
                    left: right && !left,
                    right: left && !right,
                    up: left && right,
                    down: false,
                }
            } else {
                BoatInput { left: k.left, right: k.right, up: k.forward, down: k.back }
            }
        });
        let Some(v) = self.vehicles.get_mut(&id) else {
            return;
        };
        let driven_by_client = java.is_some() && v.client_until >= ticks;
        let Body::Boat(mut body) =
            std::mem::replace(&mut v.body, Body::Boat(BoatBody::new([0.0; 3], 0.0)))
        else {
            return;
        };
        let previous_paddles = (body.paddle_left, body.paddle_right);
        body.has_passenger = has_passenger;
        body.has_player_rider = has_player;
        if !driven_by_client {
            // A Java rider's keys are applied by its client; others by the server.
            let keys = if java.is_some() || !has_player { None } else { input };
            boat::tick(&Terrain(self), &mut body, keys);
        } else {
            body.old_status = body.status;
            body.status = boat::status(&Terrain(self), &mut body);
        }
        if java.is_some() || !has_player {
            // Java movement is already predicted by the controller. Strokes
            // describe the oars only; never add a second steering impulse.
            (body.paddle_left, body.paddle_right) = paddles.unwrap_or_default();
        }
        // Bumped mobs climb aboard.
        let full = self.rides.riders(id).len() >= 2;
        let at = Position {
            x: body.pos[0],
            y: body.pos[1],
            z: body.pos[2],
        };
        let hull = Bx::around(at, boat::WIDTH, boat::HEIGHT).inflate(0.2, -0.01, 0.2);
        let boarders: Vec<i32> = if full {
            Vec::new()
        } else {
            self.mobs
                .iter()
                .filter(|(mid, m)| {
                    m.health > 0.0
                        && m.width < boat::WIDTH
                        && self.rides.vehicle(**mid).is_none()
                        && !self.rides.is_ridden(**mid)
                        && !m.name.contains("squid")
                        && m.bbox().intersects(&hull)
                        && !matches!(
                            m.name,
                            "minecraft:cod"
                                | "minecraft:salmon"
                                | "minecraft:tropical_fish"
                                | "minecraft:pufferfish"
                                | "minecraft:dolphin"
                                | "minecraft:axolotl"
                                | "minecraft:tadpole"
                                | "minecraft:glow_squid"
                                | "minecraft:ender_dragon"
                        )
                })
                .map(|(mid, _)| *mid)
                .take(1)
                .collect()
        };
        for mob in boarders {
            // VehicleEntityCollisionEvent: the extension may refuse the collision or only the pickup.
            if self.listening() {
                let mut nums = vec![self.dim.index() as f64, f64::from(id), f64::from(mob), 0.0];
                if self.occur("vehicle_entity_collision", Vec::new(), &mut nums)
                    || nums.get(3).is_some_and(|pickup| *pickup != 0.0)
                {
                    continue;
                }
            }
            self.mount_entity(mob, id);
        }
        let Some(v) = self.vehicles.get_mut(&id) else {
            return;
        };
        v.set_position(body.pos);
        v.rotation.yaw = body.yaw;
        v.velocity = Velocity {
            x: body.vel[0],
            y: body.vel[1],
            z: body.vel[2],
        };
        v.on_ground = matches!(body.status, boat::Status::OnLand);
        let (left, right) = (body.paddle_left, body.paddle_right);
        v.body = Body::Boat(body);
        if (left, right) != previous_paddles {
            for p in &mut self.players {
                if !p.closing && p.here && p.profile.edition == Edition::Java && p.visible.contains(&id) {
                    p.send(ViewUpdate::BoatPaddles { entity_id: id, left, right });
                }
            }
        }
    }

    /// Runs one cart tick; returns the detector rail it presses.
    fn tick_cart(&mut self, id: i32) -> Option<BlockPos> {
        let (has_passenger, _, _) = self.rider_flags(id);
        let rider_push = self
            .rides
            .controller(id)
            .and_then(|c| self.rides.inputs.get(&c))
            .map(|k| {
                let f = f64::from(i32::from(k.forward) - i32::from(k.back));
                let s = f64::from(i32::from(k.left) - i32::from(k.right));
                let yaw = self
                    .players
                    .iter()
                    .find(|p| Some(p.entity_id) == self.rides.controller(id))
                    .map_or(0.0, |p| f64::from(p.rotation.yaw).to_radians());
                [
                    -yaw.sin() * f + yaw.cos() * s * 0.0,
                    yaw.cos() * f - yaw.sin() * s * 0.0,
                ]
            })
            .filter(|p| p[0] != 0.0 || p[1] != 0.0);
        let signal = i32::from(self.cargo_signal(id));
        let v = self.vehicles.get(&id)?;
        let kind = v.kind;
        let mut cart = match &v.body {
            Body::Cart(c) => c.clone(),
            Body::Boat(_) => return None,
        };
        let (fuel, push, before_y) = (v.fuel, v.push, v.position.y);
        let in_water = self
            .block_at(BlockPos::new(
                cart.pos[0].floor() as i32,
                cart.pos[1].floor() as i32,
                cart.pos[2].floor() as i32,
            ))
            .and_then(blocks::fluid)
            .is_some_and(|f| f.kind == blocks::FluidKind::Water);
        cart.loaded = has_passenger;
        cart.rider_push = rider_push;
        cart.in_water = in_water;
        // `OldMinecartBehavior.getMaxSpeed`; the furnace cart halves it (three quarters in water).
        // A plugin's `setMaxSpeed` replaces the 0.4 (the water halves it, the furnace cart scales it alike).
        let base = v.max_speed.unwrap_or(0.4);
        cart.max_speed = match (kind, in_water) {
            (Kind::Cart(CartKind::Furnace), true) => base * 0.5 * 0.75,
            (Kind::Cart(CartKind::Furnace), false) => base * 0.5,
            (_, true) => base * 0.5,
            _ => base,
        };
        cart.slow_when_empty = v.slow_when_empty;
        cart.flying_mod = v.flying_mod;
        cart.derailed_mod = v.derailed_mod;
        cart.rail_accel = v.rail_accel;
        cart.slowdown = match kind {
            Kind::Cart(CartKind::Furnace) => minecart::Slowdown::Furnace,
            Kind::Cart(CartKind::Chest | CartKind::Hopper) => {
                // `AbstractMinecartContainer.applyNaturalSlowdown`: emptier carts roll further.
                let mut keep = 0.98_f32;
                if v.loot.is_none() {
                    keep += (15 - signal) as f32 * 0.001_f32;
                }
                if in_water {
                    keep *= 0.95_f32;
                }
                minecart::Slowdown::Container { keep }
            }
            _ => minecart::Slowdown::Plain,
        };
        cart.push = push;
        cart.hit_block = None;
        let on = minecart::tick(&Terrain(self), &mut cart);
        let hit = cart.hit_block.take();
        let mut presses = None;
        let mut activator = None;
        if let Some((pos, rail)) = on {
            match rail.kind {
                RailKind::Detector => presses = Some(pos),
                RailKind::Activator => activator = Some(rail.powered),
                _ => {}
            }
        }
        let (px, py, pz) = (cart.pos[0], cart.pos[1], cart.pos[2]);
        let on_ground = cart.on_ground;
        let off_rails = on.is_none();
        let v = self.vehicles.get_mut(&id)?;
        v.set_position([px, py, pz]);
        v.rotation.yaw = cart.yaw;
        v.velocity = Velocity {
            x: cart.vel[0],
            y: cart.vel[1],
            z: cart.vel[2],
        };
        v.on_ground = on_ground;
        v.push = cart.push;
        v.body = Body::Cart(cart);
        // `MinecartFurnace.tick`: the fuel burns down and the push stops with it.
        if fuel > 0 {
            v.fuel -= 1;
        }
        if v.fuel <= 0 {
            v.push = [0.0; 3];
        }
        v.pressing = presses;
        // The fall distance: reset on the rails, grows while falling, ends on the ground.
        let mut landed = 0.0;
        if !off_rails {
            v.fall = 0.0;
        } else {
            if py < before_y {
                v.fall += before_y - py;
            }
            if on_ground {
                landed = std::mem::take(&mut v.fall);
            }
        }
        let speed_sqr = v.velocity.x * v.velocity.x + v.velocity.z * v.velocity.z;
        self.activate_cart(id, activator);
        if let Kind::Cart(CartKind::Tnt) = kind {
            // `MinecartTNT.tick`: the fuse, a hard hit against a block, a fall of 3 or more.
            let Some(v) = self.vehicles.get_mut(&id) else {
                return presses;
            };
            let mut blow = None;
            if v.fuse > 0 {
                v.fuse -= 1;
            } else if v.fuse == 0 {
                blow = Some(speed_sqr);
            }
            if blow.is_none() && hit.is_some() && speed_sqr >= f64::from(0.01_f32) {
                blow = Some(speed_sqr);
            }
            if blow.is_none() && landed >= 3.0 {
                let power = landed / 10.0;
                blow = Some(power * power);
            }
            if let Some(speed_sqr) = blow {
                self.explode_tnt_cart(id, speed_sqr);
                return None;
            }
        }
        // VehicleBlockCollisionEvent: a cart off its rails that ran into a block.
        if let Some(block) = hit
            && self.listening()
        {
            let mut nums = vec![
                self.dim.index() as f64,
                f64::from(id),
                f64::from(block.x),
                f64::from(block.y),
                f64::from(block.z),
            ];
            self.occur("vehicle_block_collision", Vec::new(), &mut nums);
        }
        presses
    }

    /// `AbstractMinecart.activateMinecart` on an activator rail (`powered`): a rideable cart
    /// throws its rider out, a TNT cart lights its fuse, a hopper cart is switched off while the
    /// rail is powered, a command block cart runs its command (at most every 4 ticks).
    fn activate_cart(&mut self, id: i32, powered: Option<bool>) {
        let Some(powered) = powered else {
            return;
        };
        let Some(v) = self.vehicles.get(&id) else {
            return;
        };
        match v.kind {
            Kind::Cart(CartKind::Rideable) if powered => {
                if let Some(rider) = self.rides.controller(id) {
                    self.dismount_entity(rider);
                }
            }
            Kind::Cart(CartKind::Tnt) if powered && v.fuse < 0 => self.prime_tnt_cart(id),
            Kind::Cart(CartKind::Hopper) => self.set_hopper_cart_enabled(id, !powered),
            Kind::Cart(CartKind::CommandBlock) if powered && v.age - v.last_activated >= 4 => {
                if let Some(v) = self.vehicles.get_mut(&id) {
                    v.last_activated = v.age;
                }
                self.perform_cart_command(id);
            }
            _ => {}
        }
    }

    /// Detector rails: powered while a cart is on them and for 20 ticks after.
    fn update_detectors(&mut self, pressed: &[BlockPos]) {
        for pos in pressed {
            // `DetectorRailBlock.checkPressed` runs every 20 ticks while pressed and tells the
            // comparators around (`updateNeighbourForOutputSignal`): they re-read the cart.
            if self.ticks.is_multiple_of(20) {
                self.notify_circuits(*pos);
            }
            self.rail_pressed.insert(*pos, self.ticks);
        }
        let due: Vec<BlockPos> = self
            .rail_pressed
            .iter()
            .filter(|(pos, at)| {
                (pressed.contains(pos) || self.ticks.saturating_sub(**at) < 20)
                    .then_some(())
                    .is_none()
            })
            .map(|(pos, _)| *pos)
            .collect();
        for pos in pressed {
            self.set_detector(*pos, true);
        }
        for pos in due {
            self.rail_pressed.remove(&pos);
            self.release_detector(pos);
        }
    }

    fn release_detector(&mut self, pos: BlockPos) {
        if !self.vehicles.values().any(|v| v.pressing == Some(pos)) {
            self.set_detector(pos, false);
        }
    }

    fn set_detector(&mut self, pos: BlockPos, on: bool) {
        let Some(rail) = self.block_at(pos).and_then(Rail::parse) else {
            return;
        };
        if rail.kind != RailKind::Detector || rail.powered == on {
            return;
        }
        let new = Rail {
            powered: on,
            ..rail
        };
        if let Some(state) = new.state() {
            self.put_block(pos, state);
            self.notify_circuits(pos);
        }
    }

    // ---- rails reacting to their surroundings ----

    /// A block changed: rails next to it (or it) get their shape and power recomputed later in the tick.
    pub(super) fn queue_rail_update(&mut self, pos: BlockPos) {
        use composter_world::Face;
        let near = std::iter::once(pos).chain(
            [
                Face::Down,
                Face::Up,
                Face::North,
                Face::South,
                Face::West,
                Face::East,
            ]
            .map(|f| f.offset(pos)),
        );
        for at in near {
            if self.block_at(at).is_some_and(|s| Rail::parse(s).is_some())
                && !self.rail_dirty.contains(&at)
            {
                self.rail_dirty.push(at);
            }
        }
    }

    fn process_rail_updates(&mut self) {
        let mut budget = 2048;
        while let Some(at) = self.rail_dirty.pop() {
            budget -= 1;
            if budget == 0 {
                self.rail_dirty.clear();
                break;
            }
            if !self.block_at(at).is_some_and(|s| Rail::parse(s).is_some()) {
                continue;
            }
            for (p, rail) in rails::update_after_change(&Terrain(self), at) {
                if let Some(state) = rail.state()
                    && let Some(old) = self.block_at(p)
                    && old != state
                {
                    self.put_block(p, state);
                    // `PoweredRailBlock.updateState` sets the block with neighbour updates:
                    // the rest of the line re-checks its power in the same tick.
                    if Rail::parse(old).is_some_and(|r| r.powered != rail.powered) {
                        self.queue_rail_update(p);
                    }
                }
            }
        }
    }
}
fn double_of(tag: Option<&composter_nbt::Tag>) -> f64 {
    match tag {
        Some(composter_nbt::Tag::Double(v)) => *v,
        _ => 0.0,
    }
}

/// #minecraft:fences: the posts a lead can be tied to.
pub(in crate::game) fn is_fence(state: BlockState) -> bool {
    blocks::name(state).is_some_and(|n| n.ends_with("_fence"))
}

//! Dropped items: spawning, motion, merging, pickup and expiry.
//!
//! The numbers follow `ItemEntity` and `Entity.move` of the reference: a 0.25 x 0.25 box,
//! gravity 0.04 per tick (not applied in fluids), collision against the collision shapes of
//! the surrounding blocks, drag 0.98 (times the block friction on the ground), a bounce factor
//! of -0.5 on the vertical speed after landing, and no movement at all for an item that lies
//! still (except every fourth tick, staggered by id, to notice a vanished floor). Items merge
//! with equal stacks within half a block every 2 ticks while they move into new blocks and
//! every 40 ticks otherwise, despawn after 6000 ticks, and disappear below the world.
//!
//! Items exist only in loaded chunks: an item whose chunk is unloaded is removed, and an item
//! in a chunk that is not loaded does not tick. A position in an unloaded chunk counts as solid
//! for collisions. Items persist in the entity storage of their chunk (`entity_storage`).

use composter_data::blocks::{self, FluidKind};
use composter_data::items::max_stack_size;
use composter_world::{BlockPos, BlockState, ChunkPos, EntityCommon, EntityData, EntityRecord};
use uuid::Uuid;

use super::phys::{Bx, collide, swept};
use super::{EntityState, Game};
use crate::extension::Event;
use crate::session::{ItemStack, Position, Rotation, Velocity, ViewUpdate};

const GRAVITY: f64 = 0.04;
const AIR_DRAG: f64 = 0.98;
const SIZE: f64 = 0.25;
const LIFETIME: u32 = 6000;
/// Ticks before a freshly dropped block item can be picked up.
pub(super) const BLOCK_DROP_DELAY: u32 = 10;
/// Ticks before a thrown stack can be picked up again.
pub(super) const THROW_DELAY: u32 = 40;
/// Largest velocity component an item may be given (a sanity bound for the extension API).
const MAX_SPEED: f64 = 10.0;

pub(super) struct ItemEntity {
    pub id: i32,
    pub uuid: Uuid,
    pub stack: ItemStack,
    pub position: Position,
    pub velocity: Velocity,
    pub yaw: f32,
    pub on_ground: bool,
    pub supporting_block: Option<BlockPos>,
    pub no_physics: bool,
    /// Ticks since the entity was created.
    pub ticks: u32,
    /// Age towards despawn; merging can lower it.
    pub age: u32,
    /// Ticks the age starts below zero (`setExtendedLifetime` is an age of -6000).
    pub age_bias: u32,
    pub pickup_delay: u32,
    /// Only this player may pick the item up.
    pub owner: Option<Uuid>,
    /// The player who threw the item.
    pub thrower: Option<Uuid>,
    /// Never despawns by age.
    pub unlimited_lifetime: bool,
    /// Gravity does not pull the item down.
    pub no_gravity: bool,
    /// What observers last received.
    pub synced: EntityState,
    pub synced_stack: ItemStack,
    /// The velocity was changed from outside; observers get an `EntityVelocity`.
    pub velocity_dirty: bool,
    pub health: f32,
    pub synced_fire: bool,
    /// Stored fields the model keeps only to write them back.
    pub common: EntityCommon,
}

impl ItemEntity {
    pub fn bbox(&self) -> Bx {
        Bx::around(self.position, SIZE, SIZE)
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

    /// What the entity storage keeps of this item.
    pub fn to_record(&self) -> EntityRecord {
        EntityRecord {
            id: "minecraft:item".to_string(),
            uuid: self.uuid,
            position: [self.position.x, self.position.y, self.position.z],
            motion: [self.velocity.x, self.velocity.y, self.velocity.z],
            rotation: [self.yaw, 0.0],
            on_ground: self.on_ground,
            common: self.stored_common(),
            data: EntityData::Item {
                stack: self.stack.clone(),
                age: if self.unlimited_lifetime {
                    i16::MIN
                } else {
                    (i64::from(self.age) - i64::from(self.age_bias))
                        .clamp(i64::from(i16::MIN) + 1, i64::from(i16::MAX)) as i16
                },
                pickup_delay: self.pickup_delay.min(i16::MAX as u32) as i16,
            },
        }
    }

    /// The common entity fields plus the item's typed `Owner`, `Thrower` and `NoGravity`.
    fn stored_common(&self) -> EntityCommon {
        let mut common = self.common.clone();
        let extra = &mut common.extra.0;
        for (key, uuid) in [("Owner", self.owner), ("Thrower", self.thrower)] {
            match uuid {
                Some(uuid) => {
                    extra.insert(key.to_owned(), uuid_tag(uuid));
                }
                None => {
                    extra.remove(key);
                }
            }
        }
        if self.no_gravity {
            extra.insert("NoGravity".to_owned(), composter_nbt::Tag::Byte(1));
        } else {
            extra.remove("NoGravity");
        }
        common
    }

    fn mergable(&self) -> bool {
        self.age < LIFETIME && self.stack.count < max_stack_size(self.stack.item)
    }
}

pub(super) fn friction_of(state: BlockState) -> f64 {
    match blocks::name(state) {
        Some("minecraft:ice" | "minecraft:packed_ice" | "minecraft:frosted_ice") => 0.98,
        Some("minecraft:blue_ice") => 0.989,
        Some("minecraft:slime_block") => 0.8,
        _ => 0.6,
    }
}

pub(super) fn clamp_speed(v: Velocity) -> Velocity {
    Velocity {
        x: v.x.clamp(-MAX_SPEED, MAX_SPEED),
        y: v.y.clamp(-MAX_SPEED, MAX_SPEED),
        z: v.z.clamp(-MAX_SPEED, MAX_SPEED),
    }
}

pub(super) fn finite(p: Position) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.z.is_finite()
}

impl Game {
    // ---- spawning ----

    /// The velocity of `new ItemEntity(level, x, y, z, stack)` (`Entity.spawnAtLocation`): a
    /// random sideways push of up to 0.1 and 0.2 up.
    pub(super) fn drop_velocity(&mut self) -> Velocity {
        let x = self.rng.next_f64() * 0.2 - 0.1;
        let z = self.rng.next_f64() * 0.2 - 0.1;
        Velocity { x, y: 0.2, z }
    }

    /// `Entity.spawnAtLocation`: a dropped stack with [`Self::drop_velocity`] and the default
    /// pickup delay.
    pub(super) fn spawn_dropped_item(&mut self, position: Position, stack: ItemStack) -> Option<i32> {
        let velocity = self.drop_velocity();
        self.spawn_item_raw(position, stack, velocity, 10)
    }

    /// Creates an item entity without any event. `None` for a stack that is not valid, a
    /// position that is not finite, or a chunk that is not loaded.
    pub(super) fn spawn_item_raw(
        &mut self,
        position: Position,
        stack: ItemStack,
        velocity: Velocity,
        pickup_delay: u32,
    ) -> Option<i32> {
        if !finite(position)
            || !velocity.x.is_finite()
            || !velocity.y.is_finite()
            || !velocity.z.is_finite()
            || !self.chunks.is_loaded(position.chunk())
        {
            return None;
        }
        let stack = super::inventory::sanitize_stack(&stack)?;
        let id = self.alloc_entity_id();
        let uuid = self.rng.uuid();
        let yaw = self.rng.next_f32() * 360.0;
        let item = ItemEntity {
            id,
            uuid,
            synced_stack: stack.clone(),
            stack,
            position,
            velocity: clamp_speed(velocity),
            yaw,
            on_ground: false,
            supporting_block: None,
            no_physics: false,
            ticks: 0,
            age: 0,
            age_bias: 0,
            pickup_delay,
            owner: None,
            thrower: None,
            unlimited_lifetime: false,
            no_gravity: false,
            synced: EntityState {
                position,
                rotation: Rotation { yaw, pitch: 0.0 },
                on_ground: false,
            },
            velocity_dirty: false,
            health: super::fire::ITEM_HEALTH,
            synced_fire: false,
            common: EntityCommon::default(),
        };
        self.items.insert(id, item);
        Some(id)
    }

    /// Brings a stored item back with a fresh entity id and its saved UUID. `None` for a
    /// stack that is not valid.
    pub(super) fn restore_item(&mut self, record: EntityRecord) -> Option<i32> {
        let EntityData::Item {
            stack,
            age,
            pickup_delay,
        } = record.data
        else {
            return None;
        };
        let stack = super::inventory::sanitize_stack(&stack)?;
        let limit = |v: f64, max: f64| v.clamp(-max, max);
        let position = Position {
            x: limit(record.position[0], super::MAX_HORIZONTAL),
            y: limit(record.position[1], 2.0e7),
            z: limit(record.position[2], super::MAX_HORIZONTAL),
        };
        let velocity = clamp_speed(Velocity {
            x: record.motion[0],
            y: record.motion[1],
            z: record.motion[2],
        });
        let yaw = record.rotation[0];
        let mut common = record.common;
        let owner = common.extra.0.remove("Owner").and_then(|t| uuid_of(&t));
        let thrower = common.extra.0.remove("Thrower").and_then(|t| uuid_of(&t));
        let no_gravity = common
            .extra
            .0
            .remove("NoGravity")
            .is_some_and(|t| matches!(t, composter_nbt::Tag::Byte(b) if b != 0));
        let id = self.alloc_entity_id();
        self.items.insert(
            id,
            ItemEntity {
                id,
                uuid: record.uuid,
                synced_stack: stack.clone(),
                stack,
                position,
                velocity,
                yaw,
                on_ground: record.on_ground,
                supporting_block: None,
                no_physics: false,
                ticks: 0,
                age: u32::try_from(age).unwrap_or(0),
                age_bias: if age < 0 && age != i16::MIN { age.unsigned_abs().into() } else { 0 },
                pickup_delay: u32::try_from(pickup_delay).unwrap_or(0),
                owner,
                thrower,
                unlimited_lifetime: age == i16::MIN,
                no_gravity,
                synced: EntityState {
                    position,
                    rotation: Rotation { yaw, pitch: 0.0 },
                    on_ground: record.on_ground,
                },
                velocity_dirty: false,
                health: super::fire::ITEM_HEALTH,
                synced_fire: false,
                common,
            },
        );
        Some(id)
    }

    /// A block drop at `pos` (`Block.popResource`): near the block's centre with a small random
    /// offset and upward velocity. Fires `ItemSpawn`.
    pub(super) fn spawn_block_drop(&mut self, pos: BlockPos, stack: ItemStack) {
        if self.rule(composter_world::gamerules::Rule::BlockDrops) {
            self.spawn_popped_item(pos, stack);
        }
    }

    /// \Block.popResource\ without the \lock_drops\ rule: the contents of a destroyed container
    /// fall out whatever the rule says.
    pub(super) fn spawn_popped_item(&mut self, pos: BlockPos, stack: ItemStack) {
        let r = &mut self.rng;
        let position = Position {
            x: f64::from(pos.x) + 0.5 + r.range(-0.25, 0.25),
            y: f64::from(pos.y) + 0.5 + r.range(-0.25, 0.25) - SIZE / 2.0,
            z: f64::from(pos.z) + 0.5 + r.range(-0.25, 0.25),
        };
        let velocity = Velocity {
            x: r.range(-0.1, 0.1),
            y: 0.2,
            z: r.range(-0.1, 0.1),
        };
        if let Some(held) = &mut self.drop_capture {
            held.push((position, velocity, stack));
            return;
        }
        self.finish_popped_item(position, stack, velocity);
    }

    /// The `ItemSpawn` event of a popped item and its creation.
    pub(super) fn finish_popped_item(
        &mut self,
        mut position: Position,
        stack: ItemStack,
        velocity: Velocity,
    ) {
        let mut event = Event::ItemSpawn {
            stack: stack.clone(),
            position,
            cancelled: false,
        };
        self.fire(&mut event);
        if let Event::ItemSpawn {
            position: moved,
            cancelled: false,
            ..
        } = event
        {
            if finite(moved) {
                position = moved;
            }
            self.spawn_item_raw(position, stack, velocity, BLOCK_DROP_DELAY);
        }
    }

    /// Throws `stack` from player `i`'s hand (`LivingEntity.createItemStackToDrop` with
    /// `randomly == false`): from the eyes, in the look direction. No event.
    pub(super) fn throw_stack(&mut self, i: usize, stack: ItemStack) -> Option<i32> {
        let p = &self.players[i];
        let (yaw, pitch) = (
            f64::from(p.rotation.yaw).to_radians(),
            f64::from(p.rotation.pitch).to_radians(),
        );
        let position = Position {
            x: p.position.x,
            y: p.position.y + super::mining::eye_height(p.sneaking) - 0.3,
            z: p.position.z,
        };
        let r = &mut self.rng;
        let dir = f64::from(r.next_f32()) * std::f64::consts::TAU;
        let pow = 0.02 * f64::from(r.next_f32());
        let velocity = Velocity {
            x: -yaw.sin() * pitch.cos() * 0.3 + dir.cos() * pow,
            y: -pitch.sin() * 0.3 + 0.1 + f64::from(r.next_f32() - r.next_f32()) * 0.1,
            z: yaw.cos() * pitch.cos() * 0.3 + dir.sin() * pow,
        };
        let thrower = self.players[i].profile.uuid;
        let id = self.spawn_item_raw(position, stack, velocity, THROW_DELAY)?;
        if let Some(item) = self.items.get_mut(&id) {
            item.thrower = Some(thrower);
        }
        Some(id)
    }

    /// The player `i` throws `stack` (an explicit drop): fires `PlayerDropItem`. Returns
    /// false when the extension cancelled it.
    pub(super) fn throw_with_event(&mut self, i: usize, stack: ItemStack) -> bool {
        let mut event = Event::PlayerDropItem {
            player: self.players[i].profile.uuid,
            stack: stack.clone(),
            cancelled: false,
        };
        self.fire(&mut event);
        let cancelled = matches!(
            event,
            Event::PlayerDropItem {
                cancelled: true,
                ..
            }
        );
        !cancelled && !self.players[i].closing && !self.players[i].dead
    }

    /// Removes an item entity; observers are told at the end of the tick.
    pub(super) fn remove_item(&mut self, id: i32) -> bool {
        self.items.remove(&id).is_some()
    }

    /// Removes the items lying in unloaded chunks.
    pub(super) fn remove_items_in(&mut self, chunks: &[ChunkPos]) {
        self.items
            .retain(|_, item| !chunks.contains(&item.position.chunk()));
    }

    // ---- the tick ----

    pub(super) fn tick_items(&mut self) {
        let ids: Vec<i32> = self.items.keys().copied().collect();
        let mut merge_due = Vec::new();
        let mut despawn_due = Vec::new();
        for id in ids {
            let Some(mut item) = self.items.remove(&id) else {
                continue;
            };
            if !self.chunks.is_loaded(item.position.chunk()) {
                self.items.insert(id, item);
                continue;
            }
            let moved_cell = self.step_item(&mut item);
            let rate = if moved_cell { 2 } else { 40 };
            if item.ticks.is_multiple_of(rate) && item.mergable() {
                merge_due.push(id);
            }
            item.age += 1;
            if item.position.y < f64::from(self.dim.min_y() - 64) || !finite(item.position) {
                // Despawned: dropping it removes it (`EntityRemoveEvent`, `OUT_OF_WORLD`, while it is still known).
                if self.listening() {
                    self.items.insert(id, item);
                    self.announce_removal(id, "OUT_OF_WORLD", None);
                    self.items.remove(&id);
                }
                continue;
            }
            if item.age >= LIFETIME + item.age_bias && !item.unlimited_lifetime {
                despawn_due.push(id);
            }
            self.items.insert(id, item);
        }
        for id in merge_due {
            self.merge_with_neighbours(id);
        }
        for id in despawn_due {
            self.expire_item(id);
        }
        self.pickups();
    }

    /// An item reached the end of its life: tell the extension, which may veto (the age then
    /// starts again), and remove it.
    fn expire_item(&mut self, id: i32) {
        let Some(item) = self.items.get(&id) else {
            return;
        };
        let mut event = Event::ItemDespawn {
            entity_id: id,
            stack: item.stack.clone(),
            position: item.position,
            cancelled: false,
        };
        self.fire(&mut event);
        let cancelled = matches!(
            event,
            Event::ItemDespawn {
                cancelled: true,
                ..
            }
        );
        if cancelled {
            if let Some(item) = self.items.get_mut(&id) {
                item.age = 0;
            }
        } else {
            self.announce_removal(id, "DESPAWN", None);
            self.items.remove(&id);
        }
    }

    /// Advances one item by one tick; true if it entered another block cell.
    fn step_item(&mut self, item: &mut ItemEntity) -> bool {
        item.ticks += 1;
        item.pickup_delay = item.pickup_delay.saturating_sub(1);
        let old_cell = cell(item.position);

        // Flowing fluid pushes the item (`Entity.updateFluidHeightAndDoFluidPushing`).
        let mut depths = [0.0; 2];
        for (slot, kind) in [FluidKind::Water, FluidKind::Lava].into_iter().enumerate() {
            let (depth, flow) = self.fluid_push(&item.bbox(), kind, false);
            depths[slot] = depth;
            if depth > 0.0 {
                let mut v = [item.velocity.x, item.velocity.y, item.velocity.z];
                Game::apply_fluid_push(kind, flow, &mut v);
                item.velocity.x = v[0];
                item.velocity.z = v[2];
            }
        }

        let mut v = [item.velocity.x, item.velocity.y, item.velocity.z];
        if self.bubble_column_push(&item.bbox(), &mut v) {
            item.velocity.y = v[1];
        }

        // `ItemEntity.tick`: deeper than 0.1 in water it swims up slowly, in lava likewise;
        // otherwise it falls (a source's surface is at 8/9 of its cell).
        if depths[0] > 0.1 {
            item.velocity.x *= 0.99;
            item.velocity.z *= 0.99;
            if item.velocity.y < 0.06 {
                item.velocity.y += 5.0e-4;
            }
        } else if depths[1] > 0.1 {
            item.velocity.x *= 0.95;
            item.velocity.z *= 0.95;
            if item.velocity.y < 0.06 {
                item.velocity.y += 5.0e-4;
            }
        } else if !item.no_gravity {
            item.velocity.y -= GRAVITY;
        }

        // Stuck inside a block: push towards the closest free space and move without collision.
        let mut boxes = Vec::new();
        let inner = item.bbox().inflate(-1.0e-7, -1.0e-7, -1.0e-7);
        self.gather_collision(&inner, None, &mut boxes);
        let stuck = boxes.iter().any(|b| inner.intersects(b));
        item.no_physics = stuck;
        if stuck {
            self.push_towards_free_space(item.position, SIZE / 2.0, &mut item.velocity);
        }

        let h_speed_sq = item.velocity.x * item.velocity.x + item.velocity.z * item.velocity.z;
        let resting = item.on_ground
            && h_speed_sq <= f64::from(1.0e-5f32)
            && !(item.ticks.wrapping_add(item.id as u32)).is_multiple_of(4);
        if !resting {
            let motion = [item.velocity.x, item.velocity.y, item.velocity.z];
            let moved = if stuck {
                motion
            } else if motion.iter().map(|m| m * m).sum::<f64>() > 1.0e-7 {
                let bx = item.bbox();
                let mut obstacles = Vec::new();
                self.gather_collision(&swept(&bx, motion), None, &mut obstacles);
                collide(&bx, motion, &obstacles)
            } else {
                [0.0; 3]
            };
            item.position.x += moved[0];
            item.position.y += moved[1];
            item.position.z += moved[2];
            let vertical = motion[1] != moved[1];
            let was_unsupported = item.on_ground && item.supporting_block.is_none();
            if !stuck {
                item.on_ground = vertical && motion[1] < 0.0;
                item.supporting_block = item
                    .on_ground
                    .then(|| self.supporting_block(item.bbox(), moved, was_unsupported, None))
                    .flatten();
                let factor = self.item_speed_factor(item.position, item.supporting_block);
                item.velocity.x *= factor;
                item.velocity.z *= factor;
            }
            if motion[0] != moved[0] {
                item.velocity.x = 0.0;
            }
            if motion[2] != moved[2] {
                item.velocity.z = 0.0;
            }
            if vertical {
                item.velocity.y = 0.0;
            }
            let mut friction = AIR_DRAG;
            if item.on_ground {
                let below = self.item_floor(item.position, item.supporting_block);
                friction *= self.physics_block_at(below).map_or(0.6, friction_of);
            }
            item.velocity.x *= friction;
            item.velocity.y *= AIR_DRAG;
            item.velocity.z *= friction;
            if item.on_ground && item.velocity.y < 0.0 {
                item.velocity.y *= -0.5;
            }
        }
        cell(item.position) != old_cell
    }

    /// `Entity.moveTowardsClosestSpace` for an entity whose box is centred `half_height` above
    /// `position`: accelerates `velocity` towards the closest side that is not a full block.
    pub(super) fn push_towards_free_space(
        &mut self,
        position: Position,
        half_height: f64,
        velocity: &mut Velocity,
    ) {
        let here = BlockPos::new(
            position.x.floor() as i32,
            (position.y + half_height).floor() as i32,
            position.z.floor() as i32,
        );
        let (dx, dy, dz) = (
            position.x - position.x.floor(),
            position.y + half_height - (position.y + half_height).floor(),
            position.z - position.z.floor(),
        );
        // Entity.moveTowardsClosestSpace uses this order to break distance ties.
        let candidates: [(usize, f64, f64, BlockPos); 5] = [
            (2, -1.0, dz, BlockPos::new(here.x, here.y, here.z - 1)),
            (2, 1.0, 1.0 - dz, BlockPos::new(here.x, here.y, here.z + 1)),
            (0, -1.0, dx, BlockPos::new(here.x - 1, here.y, here.z)),
            (0, 1.0, 1.0 - dx, BlockPos::new(here.x + 1, here.y, here.z)),
            (1, 1.0, 1.0 - dy, BlockPos::new(here.x, here.y + 1, here.z)),
        ];
        let mut best: Option<(usize, f64, f64)> = None;
        for (axis, step, distance, neighbour) in candidates {
            let full = self
                .chunks
                .pistons
                .collision_full(neighbour)
                .unwrap_or_else(|| {
                    self.physics_block_at(neighbour)
                        .is_none_or(blocks::is_solid_full_cube)
                });
            if !full && best.is_none_or(|(_, _, d)| distance < d) {
                best = Some((axis, step, distance));
            }
        }
        let (axis, step) = best.map_or((1, 1.0), |(a, s, _)| (a, s));
        let speed = f64::from(self.rng.next_f32() * 0.2 + 0.1);
        let v = velocity;
        match axis {
            0 => {
                v.x = step * speed;
                v.y *= 0.75;
                v.z *= 0.75;
            }
            2 => {
                v.x *= 0.75;
                v.y *= 0.75;
                v.z = step * speed;
            }
            _ => {
                v.x *= 0.75;
                v.y = step * speed;
                v.z *= 0.75;
            }
        }
    }

    pub(super) fn item_floor(&self, position: Position, support: Option<BlockPos>) -> BlockPos {
        let (x, _, z) = cell(position);
        let below = (position.y - f64::from(0.500001_f32)).floor() as i32;
        let Some(support) = support else {
            return BlockPos::new(x, below, z);
        };
        let name = self
            .physics_block_at(support)
            .and_then(blocks::name)
            .unwrap_or("");
        if name.ends_with("_wall") || name.ends_with("_fence_gate") {
            return support;
        }
        BlockPos::new(support.x, below, support.z)
    }

    /// Entity.getBlockSpeedFactor first tests the occupied cell, then the support.
    pub(super) fn item_speed_factor(&self, position: Position, support: Option<BlockPos>) -> f64 {
        let (x, y, z) = cell(position);
        let here = self
            .physics_block_at(BlockPos::new(x, y, z))
            .and_then(blocks::name);
        if matches!(here, Some("minecraft:water" | "minecraft:bubble_column")) {
            return 1.0;
        }
        if matches!(here, Some("minecraft:soul_sand" | "minecraft:honey_block"))
            || matches!(
                self.physics_block_at(self.item_floor(position, support))
                    .and_then(blocks::name),
                Some("minecraft:soul_sand" | "minecraft:honey_block")
            )
        {
            f64::from(0.4_f32)
        } else {
            1.0
        }
    }

    fn merge_with_neighbours(&mut self, id: i32) {
        let Some(this) = self.items.get(&id) else {
            return;
        };
        if !this.mergable() {
            return;
        }
        let area = this.bbox().inflate(0.5, 0.0, 0.5);
        let candidates: Vec<i32> = self
            .items
            .iter()
            .filter(|(other, o)| **other != id && o.mergable() && o.bbox().intersects(&area))
            .map(|(other, _)| *other)
            .collect();
        for other in candidates {
            let (Some(a), Some(b)) = (self.items.get(&id), self.items.get(&other)) else {
                continue;
            };
            let (a_count, b_count) = (a.stack.count, b.stack.count);
            let max = max_stack_size(b.stack.item);
            if !a.stack.stacks_with(&b.stack)
                || u16::from(a_count) + u16::from(b_count) > u16::from(max)
            {
                continue;
            }
            // The smaller stack flows into the larger one.
            let (to, from) = if b_count < a_count {
                (id, other)
            } else {
                (other, id)
            };
            // `ItemMergeEvent` (the item that is absorbed, the one that grows); cancelling keeps both.
            if self.listening()
                && self.occur("item_merge", Vec::new(), &mut vec![f64::from(from), f64::from(to)])
            {
                continue;
            }
            self.announce_removal(from, "MERGE", None);
            let Some(source) = self.items.remove(&from) else {
                continue;
            };
            if let Some(target) = self.items.get_mut(&to) {
                target.stack.count += source.stack.count;
                target.pickup_delay = target.pickup_delay.max(source.pickup_delay);
                target.age = target.age.min(source.age);
            }
            if from == id {
                break; // This item is gone.
            }
        }
    }

    // ---- pickup ----

    fn pickups(&mut self) {
        if self.items.is_empty() {
            return;
        }
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if p.closing || p.dead || !p.solid_body() {
                continue;
            }
            let area = player_box(p).inflate(1.0, 0.5, 1.0);
            let who = p.profile.uuid;
            let touching: Vec<i32> = self
                .items
                .iter()
                .filter(|(_, it)| {
                    it.pickup_delay == 0
                        && it.owner.is_none_or(|owner| owner == who)
                        && it.bbox().intersects(&area)
                })
                .map(|(id, _)| *id)
                .collect();
            for id in touching {
                self.try_pickup(i, id);
            }
        }
    }

    fn try_pickup(&mut self, i: usize, id: i32) {
        let Some(item) = self.items.get(&id) else {
            return;
        };
        let fits = super::inventory::room_for(&self.players[i], &item.stack);
        let take = fits.min(u32::from(item.stack.count)) as u8;
        if take == 0 {
            return;
        }
        let mut part = item.stack.clone();
        part.count = take;
        let uuid = self.players[i].profile.uuid;
        let mut event = Event::PlayerPickupItem {
            player: uuid,
            entity_id: id,
            stack: part,
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(
            event,
            Event::PlayerPickupItem {
                cancelled: true,
                ..
            }
        ) {
            return;
        }
        // The extension may have changed the item, the inventory or the player.
        let Some(i) = self
            .player_index(uuid)
            .filter(|i| !self.players[*i].closing && !self.players[*i].dead)
        else {
            return;
        };
        let Some(item) = self.items.get(&id) else {
            return;
        };
        if item.pickup_delay != 0 {
            return;
        }
        let area = player_box(&self.players[i]).inflate(1.0, 0.5, 1.0);
        if !item.bbox().intersects(&area) {
            return;
        }
        let fits = super::inventory::room_for(&self.players[i], &item.stack);
        let take = fits.min(u32::from(item.stack.count)) as u8;
        if take == 0 {
            return;
        }
        let mut taken = item.stack.clone();
        taken.count = take;
        let taken_item = taken.item;
        let left = super::inventory::add_to_main(&mut self.players[i], taken);
        debug_assert_eq!(left, 0);
        self.award_item_stat(
            i,
            super::stats::StatType::PickedUp,
            taken_item,
            i32::from(take),
        );
        let collector = self.players[i].entity_id;
        for observer in &mut self.players {
            if observer.visible.contains(&id) {
                observer.send(ViewUpdate::ItemPickup {
                    item: id,
                    collector,
                    count: take,
                });
            }
        }
        let item = self.items.get_mut(&id).expect("checked above");
        let thrower = item.thrower;
        let mut picked = item.stack.clone();
        picked.count = take;
        item.stack.count -= take;
        if item.stack.count == 0 {
            self.announce_removal(id, "PICKUP", None);
            self.items.remove(&id);
        }
        if let Some(thrower) = thrower {
            self.trigger_thrown_item_picked_up(i, thrower, picked);
        }
    }
}

pub(super) fn cell(p: Position) -> (i32, i32, i32) {
    (p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32)
}

pub(super) fn player_box(p: &super::Player) -> Bx {
    Bx::around(
        p.position,
        f64::from(0.6_f32),
        // Avatar.POSES gives swimmers a 0.6-block-high collision box.
        // A player can remain swimming at the surface while still in water.
        if p.swimming {
            f64::from(0.6_f32)
        } else if p.sneaking {
            1.5
        } else {
            f64::from(1.8_f32)
        },
    )
}

fn uuid_tag(uuid: Uuid) -> composter_nbt::Tag {
    let n = uuid.as_u128();
    composter_nbt::Tag::IntArray(vec![
        (n >> 96) as u32 as i32,
        (n >> 64) as u32 as i32,
        (n >> 32) as u32 as i32,
        n as u32 as i32,
    ])
}

fn uuid_of(tag: &composter_nbt::Tag) -> Option<Uuid> {
    let composter_nbt::Tag::IntArray(a) = tag else {
        return None;
    };
    let [a, b, c, d] = a.as_slice() else {
        return None;
    };
    Some(Uuid::from_u128(
        (u128::from(*a as u32) << 96)
            | (u128::from(*b as u32) << 64)
            | (u128::from(*c as u32) << 32)
            | u128::from(*d as u32),
    ))
}

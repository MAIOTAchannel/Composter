//! The inventories of chest boats, chest rafts and container minecarts
//! (`ContainerEntity`, `AbstractChestBoat`, `AbstractMinecartContainer`, `MinecartHopper`).
//!
//! * A chest boat and a chest minecart have 27 slots, a hopper minecart 5. The slots live in a
//!   window-only container (`containers.windows`) that is created with the vehicle and forgotten
//!   with it, so every player looking into it shares the same slots (`Container` of the entity).
//!   Java sees a 9 x 3 chest or a hopper window, Bedrock the minecart or chest boat screens.
//! * A boat opens with sneaking plus use, or when it cannot take another passenger, and for its
//!   rider with the inventory key (`openCustomInventoryScreen`); a minecart opens with use. The
//!   window closes when the vehicle is gone or the player is further than
//!   `entity_interaction_range + 4.0` from it.
//! * A `LootTable` (with its `LootTableSeed`) stays packed until the first access: opening, a hopper
//!   moving an item in or out, destroying the vehicle (`unpackChestVehicleLootTable`). A vehicle
//!   that still has one stores it instead of `Items`.
//! * Destroying a vehicle drops the contents in chunks of 10 to 30 with `Containers.dropItemStack`
//!   (always, `entity_drops` only decides about the vehicle's own item) and angers piglins that
//!   see the player (`angerNearbyPiglins`).
//! * A hopper minecart pulls one item per tick from the container or item entities above it while
//!   it is enabled (an unpowered activator rail enables it); hoppers and droppers see every
//!   container vehicle as a container; a comparator next to a pressed detector rail reads it.

use composter_world::{BlockPos, EntityCommon};

use super::{CartKind, Kind, Vehicle, WOODS};
use crate::extension::{ContainerId, Event};
use crate::game::hoppers::{Inv, slots_for_face};
use crate::game::phys::Bx;
use crate::game::Game;
use crate::session::{ContainerKind, GameMode, ItemStack, Position, Velocity, ViewUpdate};
use composter_data::items;
use composter_nbt::Tag;

/// `AbstractChestBoat.CONTAINER_SIZE` and `MinecartChest.getContainerSize`.
pub(in crate::game) const CHEST_SLOTS: usize = 27;
/// `MinecartHopper.getContainerSize`.
pub(in crate::game) const HOPPER_SLOTS: usize = 5;
/// `isChestVehicleStillValid`: the entity interaction range plus 4.0.
const STILL_VALID_RANGE: f64 = 3.0 + 4.0;

/// The number of slots of a vehicle kind (0: no inventory).
pub(in crate::game) const fn slots_of(kind: Kind) -> usize {
    match kind {
        Kind::Boat { chest: true, .. } | Kind::Cart(CartKind::Chest) => CHEST_SLOTS,
        Kind::Cart(CartKind::Hopper) => HOPPER_SLOTS,
        _ => 0,
    }
}

impl Vehicle {
    /// The name of the container window (the display name of the entity).
    fn window_title(&self) -> String {
        match self.kind {
            Kind::Boat { variant, .. } => {
                let wood = WOODS.get(usize::from(variant)).copied().unwrap_or("oak");
                let words: Vec<String> = wood
                    .split('_')
                    .map(|w| {
                        let mut c = w.chars();
                        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                    })
                    .collect();
                let what = if wood == "bamboo" { "Raft" } else { "Boat" };
                format!("{} {what} with Chest", words.join(" "))
            }
            Kind::Cart(CartKind::Hopper) => "Minecart with Hopper".to_owned(),
            _ => "Minecart with Chest".to_owned(),
        }
    }

    /// `ContainerEntity.addChestVehicleSaveData`: the stored form of the inventory. `slots` are
    /// the live slots of the window.
    pub(super) fn write_cargo(&self, common: &mut EntityCommon, slots: Option<&[Option<ItemStack>]>) {
        if let Some((table, seed)) = &self.loot {
            common.extra.insert("LootTable", table.as_str());
            if *seed != 0 {
                common.extra.insert("LootTableSeed", *seed);
            } else {
                common.extra.0.remove("LootTableSeed");
            }
            common.extra.0.remove("Items");
        } else if let Some(slots) = slots {
            common.extra.0.remove("LootTable");
            common.extra.0.remove("LootTableSeed");
            let tag = composter_anvil::slot_list_to_nbt(slots, common.extra.get("Items"));
            common.extra.insert("Items", tag);
        }
    }
}

/// `ContainerEntity.readChestVehicleSaveData` for the stored entity: the loot table and the
/// slots.
pub(super) fn read_cargo(common: &EntityCommon, size: usize) -> (Option<(String, i64)>, Vec<Option<ItemStack>>) {
    let loot = match common.extra.get("LootTable") {
        Some(Tag::String(table)) => {
            let seed = match common.extra.get("LootTableSeed") {
                Some(Tag::Long(v)) => *v,
                _ => 0,
            };
            Some((table.clone(), seed))
        }
        _ => None,
    };
    let slots = if loot.is_some() {
        vec![None; size]
    } else {
        composter_anvil::slot_list_from_nbt(common.extra.get("Items"), size)
    };
    (loot, slots)
}

impl Game {
    // ---- the slots ----

    /// The window container of vehicle `id` is created (with `slots`, or empty).
    pub(in crate::game) fn attach_cargo(&mut self, id: i32, slots: Option<Vec<Option<ItemStack>>>) {
        let Some(v) = self.vehicles.get(&id) else {
            return;
        };
        let size = slots_of(v.kind);
        if size == 0 {
            return;
        }
        if let Some(cid) = v.container {
            // Already attached (a restored vehicle was spawned empty): fill it.
            if let Some(mut items) = slots {
                items.resize(size, None);
                if let Some(w) = self.containers.windows.get_mut(&cid) {
                    w.items = items;
                }
            }
            return;
        }
        let title = v.window_title();
        let mut items = slots.unwrap_or_default();
        items.resize(size, None);
        let cid = self.containers.alloc();
        self.containers
            .windows
            .insert(cid, crate::game::containers::WindowContainer { title, items });
        self.containers.vehicles.insert(cid, id);
        if let Some(v) = self.vehicles.get_mut(&id) {
            v.container = Some(cid);
        }
    }

    /// Detaches the window container of a vehicle that is going away: its viewers are closed
    /// and the slots returned.
    pub(in crate::game) fn detach_cargo(&mut self, cid: ContainerId) -> Vec<Option<ItemStack>> {
        self.close_viewers(cid);
        self.containers.vehicles.remove(&cid);
        self.containers.windows.remove(&cid).map(|w| w.items).unwrap_or_default()
    }

    /// The slots of vehicle `id` as they are now (not unpacked).
    pub(in crate::game) fn vehicle_slots(&self, id: i32) -> Option<&[Option<ItemStack>]> {
        self.container_slots(self.vehicles.get(&id)?.container?)
    }

    /// Replaces one slot of vehicle `id` and tells its viewers.
    pub(in crate::game) fn set_vehicle_slot(&mut self, id: i32, slot: usize, item: Option<ItemStack>) {
        if let Some(cid) = self.vehicles.get(&id).and_then(|v| v.container) {
            self.set_container_item(cid, slot as u8, item);
        }
    }

    /// The block a vehicle stands in.
    pub(in crate::game) fn vehicle_block(&self, id: i32) -> Option<BlockPos> {
        let p = self.vehicles.get(&id)?.position;
        Some(BlockPos::new(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32))
    }

    /// `ContainerEntity.unpackChestVehicleLootTable`: rolls the pending loot table into the
    /// slots, for `player` (the one who opens it) or nobody.
    pub(in crate::game) fn unpack_vehicle_loot(&mut self, id: i32, player: Option<usize>) {
        let Some(v) = self.vehicles.get_mut(&id) else {
            return;
        };
        let Some((table, seed)) = v.loot.take() else {
            return;
        };
        let Some(cid) = v.container else {
            return;
        };
        let origin = [v.position.x, v.position.y, v.position.z];
        let size = slots_of(v.kind);
        if let Some(i) = player {
            self.trigger_generates_container_loot(i, &table);
        }
        let at = BlockPos::new(origin[0].floor() as i32, origin[1].floor() as i32, origin[2].floor() as i32);
        let filled = self.roll_container_loot_at(origin, at, &table, seed, size, player);
        for (slot, item) in filled.into_iter().enumerate() {
            if item.is_some() {
                self.set_container_item(cid, slot as u8, item);
            }
        }
    }

    /// The container entity (a vehicle with an inventory) in a block-sized box around `centre`
    /// (`HopperBlockEntity.getEntityContainer`): one of them, drawn at random.
    pub(in crate::game) fn entity_inv_near(&mut self, centre: [f64; 3]) -> Option<Inv> {
        let area = Bx {
            min: [centre[0] - 0.5, centre[1] - 0.5, centre[2] - 0.5],
            max: [centre[0] + 0.5, centre[1] + 0.5, centre[2] + 0.5],
        };
        let ids: Vec<i32> = self
            .vehicles
            .iter()
            .filter(|(_, v)| v.container.is_some() && v.bbox().intersects(&area))
            .map(|(id, _)| *id)
            .collect();
        if ids.is_empty() {
            return None;
        }
        let pick = ids[self.rng.below(ids.len() as u32) as usize];
        self.unpack_vehicle_loot(pick, None);
        Some(Inv::of_vehicle(pick))
    }

    // ---- opening ----

    /// `interactWithContainerVehicle` / `openCustomInventoryScreen`: player `i` opens the
    /// inventory of vehicle `id`. False when it has none or cannot be opened.
    pub(in crate::game) fn open_vehicle_container(&mut self, i: usize, id: i32) -> bool {
        let Some(v) = self.vehicles.get(&id) else {
            return false;
        };
        let Some(cid) = v.container else {
            return false;
        };
        if v.loot.is_some() && self.players[i].game_mode == GameMode::Spectator {
            return false;
        }
        let (size, boat) = (slots_of(v.kind), matches!(v.kind, Kind::Boat { .. }));
        let anger = !matches!(v.kind, Kind::Cart(CartKind::Hopper));
        let kind = if size == HOPPER_SLOTS {
            ContainerKind::Hopper
        } else {
            ContainerKind::Generic { rows: 3 }
        };
        let Some(pos) = self.vehicle_block(id) else {
            return false;
        };
        if !self.container_open_event_of(i, kind, pos, Some(id)) || !self.vehicles.contains_key(&id) {
            return true;
        }
        self.unpack_vehicle_loot(id, Some(i));
        self.players[i].send(ViewUpdate::VehicleContainer { entity_id: id, boat });
        if !self.open_generic(i, cid, false) {
            return true;
        }
        if let Some(v) = self.vehicles.get(&id) {
            let at = [v.position.x, v.position.y, v.position.z];
            let who = crate::game::sculk::Source::entity(self.players[i].profile.uuid);
            self.game_event(crate::game::sculk::GameEvent::ContainerOpen, at, who);
        }
        if anger {
            self.anger_nearby_piglins(i, true);
        }
        true
    }

    /// `isChestVehicleStillValid` for the window `cid` of player `i`: the vehicle still exists
    /// and the player is within reach of it.
    pub(in crate::game) fn vehicle_window_valid(&self, i: usize, cid: ContainerId) -> bool {
        let Some(&id) = self.containers.vehicles.get(&cid) else {
            return true;
        };
        let Some(v) = self.vehicles.get(&id) else {
            return false;
        };
        let p = &self.players[i];
        let eye = Position {
            y: p.position.y + crate::game::mining::eye_height(p.sneaking),
            ..p.position
        };
        crate::game::combat::within_box_range(eye, v.bbox(), STILL_VALID_RANGE)
    }

    /// A player closed (or lost) the window of a vehicle: `CONTAINER_CLOSE` at the vehicle.
    pub(in crate::game) fn vehicle_window_closed(&mut self, i: usize, cid: ContainerId) {
        let Some(&id) = self.containers.vehicles.get(&cid) else {
            return;
        };
        if let Some(v) = self.vehicles.get(&id) {
            let at = [v.position.x, v.position.y, v.position.z];
            let who = crate::game::sculk::Source::entity(self.players[i].profile.uuid);
            self.game_event(crate::game::sculk::GameEvent::ContainerClose, at, who);
        }
    }

    // ---- destroying ----

    /// `Containers.dropContents` of a vehicle: unpacks the loot table, then drops every stack
    /// like `Containers.dropItemStack`.
    pub(in crate::game) fn drop_cargo(&mut self, id: i32) {
        self.unpack_vehicle_loot(id, None);
        let Some(v) = self.vehicles.get(&id) else {
            return;
        };
        let (Some(cid), at) = (v.container, v.position) else {
            return;
        };
        let stacks: Vec<ItemStack> = self
            .container_slots(cid)
            .map(|s| s.iter().flatten().cloned().collect())
            .unwrap_or_default();
        for slot in 0..slots_of(v.kind) {
            self.set_container_item(cid, slot as u8, None);
        }
        for stack in stacks {
            self.drop_item_stack(at, stack);
        }
    }

    /// `Containers.dropItemStack`: the stack leaves in pieces of 10 to 30 from a random spot
    /// of the block.
    pub(in crate::game) fn drop_item_stack(&mut self, at: Position, mut stack: ItemStack) {
        const WIDTH: f64 = 0.25;
        let range = 1.0 - WIDTH;
        let x = at.x.floor() + self.rng.next_f64() * range + WIDTH / 2.0;
        let y = at.y.floor() + self.rng.next_f64() * range;
        let z = at.z.floor() + self.rng.next_f64() * range + WIDTH / 2.0;
        while stack.count > 0 {
            let take = (self.rng.below(21) as u8 + 10).min(stack.count);
            let mut part = stack.clone();
            part.count = take;
            stack.count -= take;
            let velocity = Velocity {
                x: self.triangle(0.0, 0.114_850_001_711_394_36),
                y: self.triangle(0.2, 0.114_850_001_711_394_36),
                z: self.triangle(0.0, 0.114_850_001_711_394_36),
            };
            self.spawn_item_raw(Position { x, y, z }, part, velocity, 10);
        }
    }

    /// `PiglinAi.angerNearbyPiglins`: the idle piglins within 16 blocks of the player (that see
    /// him when `must_see`) are angry at him for 600 ticks.
    pub(in crate::game) fn anger_nearby_piglins(&mut self, i: usize, must_see: bool) {
        let p = &self.players[i];
        let (at, uuid) = (p.position, p.profile.uuid);
        let eye = [at.x, at.y + crate::game::mining::eye_height(p.sneaking), at.z];
        let ids: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(id, m)| {
                m.name == "minecraft:piglin"
                    && m.alive()
                    && (m.position.x - at.x).abs() <= 16.0 + 0.3
                    && (m.position.y - at.y).abs() <= 16.0 + 0.9
                    && (m.position.z - at.z).abs() <= 16.0 + 0.3
                    && m.beh.admiring == 0
                    && !self.is_angry(**id)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if must_see && !self.piglin_sees(id, eye) {
                continue;
            }
            let until = self.ticks + 600;
            if let Some(m) = self.mobs.get_mut(&id) {
                m.ai.provoked_until = until;
                m.beh.angry_at = Some(uuid);
            }
        }
    }

    /// `BehaviorUtils.canSee`: nothing solid between the piglin's eyes and `target`.
    fn piglin_sees(&self, id: i32, target: [f64; 3]) -> bool {
        let Some(m) = self.mobs.get(&id) else {
            return false;
        };
        let eye = [m.position.x, m.position.y + m.height * 0.85, m.position.z];
        let movement = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
        let region = crate::game::phys::swept(&Bx { min: eye, max: eye }, movement);
        let mut obstacles = Vec::new();
        self.gather_collision(&region, None, &mut obstacles);
        !obstacles
            .iter()
            .any(|shape| crate::game::phys::ray_box(eye, movement, shape).is_some())
    }

    // ---- comparators ----

    /// `AbstractContainerMenu.getRedstoneSignalFromContainer` of vehicle `id`.
    pub(in crate::game) fn cargo_signal(&self, id: i32) -> u8 {
        let Some(slots) = self.vehicle_slots(id) else {
            return 0;
        };
        if slots.is_empty() {
            return 0;
        }
        let mut total = 0.0_f32;
        for stack in slots.iter().flatten() {
            let max = items::max_stack_size(stack.item).clamp(1, 99);
            total += f32::from(stack.count) / f32::from(max);
        }
        total /= slots.len() as f32;
        // `Mth.lerpDiscrete(total, 0, 15)`.
        ((total * 14.0).floor() as i32 + i32::from(total > 0.0)) as u8
    }

    /// `DetectorRailBlock.getAnalogOutputSignal`: a pressed rail reports the success count of a
    /// command block minecart on it, else the fullness of a container minecart. `None` when the
    /// block at `pos` is no detector rail.
    pub(in crate::game) fn detector_rail_signal(&self, pos: BlockPos) -> Option<u8> {
        let state = self.block_at(pos)?;
        if composter_data::blocks::name(state) != Some("minecraft:detector_rail") {
            return None;
        }
        if !crate::game::hoppers::prop(state, "powered").is_some_and(|p| p == "true") {
            return Some(0);
        }
        let area = Bx {
            min: [f64::from(pos.x) + 0.2, f64::from(pos.y), f64::from(pos.z) + 0.2],
            max: [f64::from(pos.x) + 0.8, f64::from(pos.y) + 0.8, f64::from(pos.z) + 0.8],
        };
        let on_rail = |v: &Vehicle| v.bbox().intersects(&area);
        if let Some(v) = self.vehicles.values().find(|v| on_rail(v) && v.command.is_some()) {
            return Some(v.command.as_ref().map_or(0, |c| c.success_count.clamp(0, 255) as u8));
        }
        let first = self
            .vehicles
            .iter()
            .filter(|(_, v)| matches!(v.kind, Kind::Cart(_)) && v.container.is_some())
            .find(|(_, v)| on_rail(v));
        Some(first.map_or(0, |(id, _)| self.cargo_signal(*id)))
    }

    // ---- the hopper minecart ----

    /// `MinecartHopper.tryConsumeItems`: one item per tick from the container above or the
    /// item entities around, while the cart is enabled.
    pub(in crate::game) fn tick_hopper_cart(&mut self, id: i32) {
        let Some(v) = self.vehicles.get(&id) else {
            return;
        };
        if !v.enabled || v.container.is_none() {
            return;
        }
        if v.loot.is_some() {
            self.unpack_vehicle_loot(id, None);
        }
        self.hopper_cart_suck(id);
    }

    /// `MinecartHopper.suckInItems`.
    fn hopper_cart_suck(&mut self, id: i32) -> bool {
        let Some(v) = self.vehicles.get(&id) else {
            return false;
        };
        let (x, y, z) = (v.position.x, v.position.y, v.position.z);
        let cart = Inv::of_vehicle(id);
        let Some(cart_pos) = self.vehicle_block(id) else {
            return false;
        };
        // `HopperBlockEntity.suckInItems`: the container above the cart's own level + 0.5.
        let above = BlockPos::new(x.floor() as i32, (y + 1.5).floor() as i32, z.floor() as i32);
        let source = self.block_inv_for_cart(above, [x, y + 1.5, z], id);
        if let Some(source) = source {
            let size = self.inv_len(&source);
            let kind = source.kind;
            for slot in slots_for_face(kind, size, composter_world::Face::Down) {
                if self.take_one_from(above, &cart, &source, slot, composter_world::Face::Down) {
                    return true;
                }
            }
        } else if self.cart_suck_item_entities(cart_pos, &cart, Bx {
            min: [x - 0.5, y + 11.0 / 16.0, z - 0.5],
            max: [x + 0.5, y + 2.0, z + 0.5],
        }) {
            return true;
        }
        let bbox = self.vehicles.get(&id).map(Vehicle::bbox);
        match bbox {
            Some(b) => self.cart_suck_item_entities(cart_pos, &cart, b.inflate(0.25, 0.0, 0.25)),
            None => false,
        }
    }

    /// The container at `pos` (a block) or a container entity around `centre` other than the
    /// cart itself.
    fn block_inv_for_cart(&mut self, pos: BlockPos, centre: [f64; 3], cart: i32) -> Option<Inv> {
        if let Some(inv) = self.block_inv(pos) {
            return Some(inv);
        }
        let area = Bx {
            min: [centre[0] - 0.5, centre[1] - 0.5, centre[2] - 0.5],
            max: [centre[0] + 0.5, centre[1] + 0.5, centre[2] + 0.5],
        };
        let ids: Vec<i32> = self
            .vehicles
            .iter()
            .filter(|(vid, v)| **vid != cart && v.container.is_some() && v.bbox().intersects(&area))
            .map(|(vid, _)| *vid)
            .collect();
        if ids.is_empty() {
            return None;
        }
        let pick = ids[self.rng.below(ids.len() as u32) as usize];
        self.unpack_vehicle_loot(pick, None);
        Some(Inv::of_vehicle(pick))
    }

    /// `HopperBlockEntity.addItem(hopper, itemEntity)` for the item entities in `area`.
    fn cart_suck_item_entities(&mut self, cart_pos: BlockPos, cart: &Inv, area: Bx) -> bool {
        let mut ids: Vec<i32> = self
            .items
            .iter()
            .filter(|(_, item)| item.stack.count > 0 && item.bbox().intersects(&area))
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        for id in ids {
            let Some(stack) = self.items.get(&id).map(|item| item.stack.clone()) else {
                continue;
            };
            let mut event = Event::InventoryPickupItem {
                hopper: cart_pos,
                item_entity: id,
                hopper_entity: cart.entity,
                cancelled: false,
            };
            self.fire(&mut event);
            if matches!(event, Event::InventoryPickupItem { cancelled: true, .. }) {
                continue;
            }
            match self.inv_add_item(None, cart, stack, None) {
                None => {
                    self.remove_item(id);
                    return true;
                }
                Some(left) => {
                    if let Some(item) = self.items.get_mut(&id) {
                        item.stack = left;
                    }
                }
            }
        }
        false
    }

    /// `MinecartHopper.activateMinecart`: a powered activator rail disables the cart.
    pub(in crate::game) fn set_hopper_cart_enabled(&mut self, id: i32, enabled: bool) {
        if let Some(v) = self.vehicles.get_mut(&id) {
            v.enabled = enabled;
        }
    }
}

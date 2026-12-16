//! Droppers and dispensers (`DispenserBlock`, `DropperBlock`, `DispenserBlockEntity`,
//! `DispenseItemBehavior`).
//!
//! A rising power edge (at the block or the block above it) sets `triggered` and schedules a
//! dispense 4 ticks later (the edge handling is in `redstone`). A dispense picks a random
//! non-empty slot (reservoir sampling over the filled slots, like `getRandomSlot`); with no
//! item the click-fail sound plays. A dropper pushes one item into the container in front of
//! it, or throws it out; a dispenser uses the behaviour of the item: eggs and snowballs are
//! launched, spawn eggs spawn their mob, flint and steel lights a fire or campfire, a shulker
//! box is placed, armor is put on a player standing in front, everything else is thrown out
//! like a dropper does.
//!
//! The dispense, fail and launch sounds are played; the smoke particles of the dispense
//! animation are not sent. Water and lava buckets and bucket pickup work (see `fluids`). Not
//! modelled because the server has no such thing yet: bone meal, TNT, arrows,
//! boats, minecarts, potions, fireworks, fire and wind charges, shears, brushes, honeycomb,
//! glass bottles, armor for mobs and the sulfur cube behaviours.

use composter_blocks::UseContext;
use composter_data::items::{self, EquipSlot};
use composter_data::{blocks, entities};
use composter_world::{BlockPos, BlockState, Face};

use super::Game;
use super::blocks::ContainerFate;
use super::hoppers::opposite;
use super::items::player_box;
use super::phys::{Bx, collide};
use crate::session::{
    CHEST_SLOT, FEET_SLOT, GameMode, HEAD_SLOT, ItemStack, LEGS_SLOT, Position, ProjectileKind,
    Slot, Velocity,
};

/// `ProjectileItem.DispenseConfig.DEFAULT`.
const PROJECTILE_POWER: f64 = 1.1;
const PROJECTILE_UNCERTAINTY: f64 = 6.0;
/// `DefaultDispenseItemBehavior.DEFAULT_ACCURACY`.
const DEFAULT_ACCURACY: f64 = 6.0;
/// `Mth`'s random spread per point of uncertainty.
const SPREAD: f64 = 0.0172275;

/// Which level event a behaviour plays: 1000, 1001 and 1002.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Event {
    Dispense,
    Fail,
    Launch,
}

fn step(face: Face) -> [f64; 3] {
    let o = face.offset(BlockPos::new(0, 0, 0));
    [f64::from(o.x), f64::from(o.y), f64::from(o.z)]
}

fn face_name(face: Face) -> &'static str {
    match face {
        Face::Down => "down",
        Face::Up => "up",
        Face::North => "north",
        Face::South => "south",
        Face::West => "west",
        Face::East => "east",
    }
}

impl Game {
    pub(super) fn triangle(&mut self, mode: f64, deviation: f64) -> f64 {
        let a = self.rng.next_f64();
        let b = self.rng.next_f64();
        mode + deviation * (a - b)
    }

    fn dispense_event(&mut self, pos: BlockPos, event: Event) {
        let (sound, pitch) = match event {
            Event::Dispense => ("block.dispenser.dispense", 1.0),
            Event::Fail => ("block.dispenser.fail", 1.2),
            Event::Launch => ("block.dispenser.launch", 1.2),
        };
        self.block_sound(pos, sound, 1.0, pitch, None);
    }

    /// `DispenserBlock.dispenseFrom` and `DropperBlock.dispenseFrom`, run by the scheduled
    /// tick of the block.
    pub(super) fn dispense_from(&mut self, pos: BlockPos, state: BlockState) {
        let dropper = blocks::name(state) == Some("minecraft:dropper");
        let Some(facing) = composter_blocks::piston::facing(state) else {
            return;
        };
        if !self.chunks.ensure_container(pos) {
            return;
        }
        self.unpack_loot(pos, None);
        let slots: Vec<bool> = self
            .chunks
            .container(pos)
            .map(|(items, _)| items.iter().map(Option::is_some).collect())
            .unwrap_or_default();
        let mut chosen = None;
        let mut odds = 1;
        for (slot, filled) in slots.into_iter().enumerate() {
            if filled {
                if self.rng.below(odds) == 0 {
                    chosen = Some(slot);
                }
                odds += 1;
            }
        }
        let Some(slot) = chosen else {
            self.dispense_event(pos, Event::Fail);
            return;
        };
        let Some(stack) = self
            .chunks
            .container(pos)
            .and_then(|(items, _)| items[slot].clone())
        else {
            return;
        };
        let mut one = stack.clone();
        one.count = 1;
        let mut event = crate::extension::Event::BlockDispense {
            pos,
            item: one.clone(),
            facing,
            cancelled: false,
        };
        self.fire(&mut event);
        let crate::extension::Event::BlockDispense {
            item: chosen,
            cancelled,
            ..
        } = event
        else {
            return;
        };
        if cancelled || chosen.count == 0 {
            return;
        }
        let remaining = if chosen != one {
            // A plugin swapped the item: the block dispenses that one and keeps its own.
            if dropper {
                self.dropper_dispense(pos, facing, chosen);
            } else {
                self.dispenser_dispense(pos, facing, chosen);
            }
            stack
        } else if dropper {
            self.dropper_dispense(pos, facing, stack)
        } else {
            self.dispenser_dispense(pos, facing, stack)
        };
        self.set_block_slot(pos, slot as u8, (remaining.count > 0).then_some(remaining));
    }

    fn dropper_dispense(&mut self, pos: BlockPos, facing: Face, mut stack: ItemStack) -> ItemStack {
        let Some(target) = self.container_inv_at(facing.offset(pos)) else {
            self.dispense_default(pos, facing, &mut stack);
            self.dispense_event(pos, Event::Dispense);
            return stack;
        };
        let mut one = stack.clone();
        one.count = 1;
        let Some(one) = self.move_item_allowed(pos, facing.offset(pos), pos, one) else {
            return stack;
        };
        if self
            .inv_add_item(Some(pos), &target, one, Some(opposite(facing)))
            .is_none()
        {
            stack.count -= 1;
        }
        stack
    }

    /// The behaviour registered for the item, or the default one.
    fn dispenser_dispense(
        &mut self,
        pos: BlockPos,
        facing: Face,
        mut stack: ItemStack,
    ) -> ItemStack {
        let name = items::name(stack.item).unwrap_or("");
        let event = match name {
            "minecraft:egg" | "minecraft:blue_egg" | "minecraft:brown_egg" => {
                self.dispense_projectile(pos, facing, &mut stack, ProjectileKind::Egg)
            }
            "minecraft:wind_charge" => {
                // `WindChargeItem.asProjectile`: starts one block out, flies along the facing
                // with a triangular scatter of 0.11485 and `shoot` does nothing.
                let [dx, dy, dz] = step(facing);
                let position = Position {
                    x: f64::from(pos.x) + 0.5 + dx,
                    y: f64::from(pos.y) + 0.5 + dy,
                    z: f64::from(pos.z) + 0.5 + dz,
                };
                let velocity = Velocity {
                    x: self.triangle(dx, 0.114_85),
                    y: self.triangle(dy, 0.114_85),
                    z: self.triangle(dz, 0.114_85),
                };
                self.launch_wind_charge(position, velocity);
                stack.count -= 1;
                Event::Launch
            }
            "minecraft:snowball" => {
                self.dispense_projectile(pos, facing, &mut stack, ProjectileKind::Snowball)
            }
            "minecraft:arrow" | "minecraft:spectral_arrow" | "minecraft:tipped_arrow" => {
                self.dispense_arrow(pos, facing, &mut stack)
            }
            "minecraft:flint_and_steel" => self.dispense_flint(pos, facing, &mut stack),
            "minecraft:shears" => {
                // `ShearsDispenseItemBehavior`: a full hive first, then shearable entities.
                if self.dispense_hive(pos, facing, &mut stack)
                    || self.dispenser_shear(pos, facing, &mut stack)
                {
                    Event::Dispense
                } else {
                    Event::Fail
                }
            }
            "minecraft:tnt" => {
                // `DispenserBlock` TNT behaviour: primed TNT with the default fuse in front.
                let target = facing.offset(pos);
                let at = Position {
                    x: f64::from(target.x) + 0.5,
                    y: f64::from(target.y),
                    z: f64::from(target.z) + 0.5,
                };
                self.spawn_primed_tnt(at, super::tnt::DEFAULT_FUSE);
                self.world_sound("entity.tnt.primed", at, 1.0, 1.0);
                stack.count -= 1;
                Event::Dispense
            }
            "minecraft:fire_charge" => {
                let target = facing.offset(pos);
                let Some(fire) = composter_blocks::fire_state(self, target) else {
                    return stack;
                };
                if self.block_at(target).is_none_or(|b| !b.is_air())
                    || self
                        .apply_block_changes(&[(target, fire)], ContainerFate::Drop)
                        .is_empty()
                {
                    self.dispense_event(pos, Event::Fail);
                    return stack;
                }
                stack.count -= 1;
                Event::Dispense
            }
            "minecraft:bone_meal" => {
                let target = facing.offset(pos);
                if self.dispense_bone_meal(target, facing) {
                    stack.count -= 1;
                    Event::Dispense
                } else {
                    Event::Fail
                }
            }
            "minecraft:glass_bottle"
                if self.dispense_hive(pos, facing, &mut stack) =>
            {
                Event::Dispense
            }
            _ if items::is_shulker_box(stack.item) => {
                self.dispense_shulker(pos, facing, &mut stack)
            }
            _ if entities::spawn_egg(stack.item).is_some() => {
                self.dispense_spawn_egg(pos, facing, &mut stack)
            }
            _ if self.dispense_bucket(pos, facing, &mut stack) => Event::Dispense,
            _ if self.dispense_equipment(pos, facing, &mut stack) => Event::Dispense,
            _ => {
                self.dispense_default(pos, facing, &mut stack);
                Event::Dispense
            }
        };
        self.dispense_event(pos, event);
        stack
    }

    /// `ShearsDispenseItemBehavior.tryShearBeehive` and the honey bottle pick-up of a glass
    /// bottle: a full hive in front gives its honeycomb or a bottle of honey, loses its honey
    /// and lets its bees out (angry at nobody; a smoking campfire keeps them in).
    fn dispense_hive(&mut self, pos: BlockPos, facing: Face, stack: &mut ItemStack) -> bool {
        let target = facing.offset(pos);
        let Some(state) = self.block_at(target) else {
            return false;
        };
        let level = super::fluids::property(state, "honey_level").and_then(|v| v.parse::<i32>().ok());
        if !composter_data::tags::block_has_tag(state, "beehives") || level != Some(5) {
            return false;
        }
        let at = Position {
            x: f64::from(target.x) + 0.5,
            y: f64::from(target.y) + 0.5,
            z: f64::from(target.z) + 0.5,
        };
        if items::name(stack.item) == Some("minecraft:shears") {
            self.drop_loot_table("harvest/beehive", at);
            self.world_sound("block.beehive.shear", at, 1.0, 1.0);
            stack.damage += 1;
            if stack.damage >= items::max_damage(stack.item) {
                stack.count = 0;
            }
        } else {
            let Some(honey) = items::id("minecraft:honey_bottle") else {
                return false;
            };
            self.world_sound("item.bottle.fill", at, 1.0, 1.0);
            stack.count -= 1;
            if stack.count == 0 {
                *stack = ItemStack::new(honey, 1);
            } else {
                let mut bottle = ItemStack::new(honey, 1);
                self.dispense_default(pos, facing, &mut bottle);
            }
        }
        self.hive_emptied(target, state);
        true
    }

    /// `DefaultDispenseItemBehavior.execute`: throws one item out of the front of the block.
    fn dispense_default(&mut self, pos: BlockPos, facing: Face, stack: &mut ItemStack) {
        let mut one = stack.clone();
        one.count = 1;
        stack.count -= 1;
        self.spawn_dispensed_stack(pos, facing, one);
    }

    /// `DefaultDispenseItemBehavior.spawnItem` (speed 6): throws `one` out of the `facing`
    /// side of the block at `pos`; also used by the crafter.
    pub(super) fn spawn_dispensed_stack(&mut self, pos: BlockPos, facing: Face, one: ItemStack) {
        let [dx, dy, dz] = step(facing);
        let mut y = f64::from(pos.y) + 0.5 + 0.7 * dy;
        y -= if dy != 0.0 { 0.125 } else { 0.15625 };
        let position = Position {
            x: f64::from(pos.x) + 0.5 + 0.7 * dx,
            y,
            z: f64::from(pos.z) + 0.5 + 0.7 * dz,
        };
        let pow = self.rng.next_f64() * 0.1 + 0.2;
        let velocity = Velocity {
            x: self.triangle(dx * pow, SPREAD * DEFAULT_ACCURACY),
            y: self.triangle(0.2, SPREAD * DEFAULT_ACCURACY),
            z: self.triangle(dz * pow, SPREAD * DEFAULT_ACCURACY),
        };
        self.spawn_item_raw(position, one, velocity, 0);
    }

    /// `ProjectileDispenseBehavior`: the shot starts 0.7 blocks in front (and 0.1 up), with
    /// speed 1.1 and a spread of 6.
    fn dispense_projectile(
        &mut self,
        pos: BlockPos,
        facing: Face,
        stack: &mut ItemStack,
        kind: ProjectileKind,
    ) -> Event {
        let [dx, dy, dz] = step(facing);
        let position = Position {
            x: f64::from(pos.x) + 0.5 + 0.7 * dx,
            y: f64::from(pos.y) + 0.5 + 0.7 * dy + 0.1,
            z: f64::from(pos.z) + 0.5 + 0.7 * dz,
        };
        let deviation = SPREAD * PROJECTILE_UNCERTAINTY;
        let length = (dx * dx + dy * dy + dz * dz).sqrt();
        let velocity = Velocity {
            x: (dx / length + self.triangle(0.0, deviation)) * PROJECTILE_POWER,
            y: (dy / length + self.triangle(0.0, deviation)) * PROJECTILE_POWER,
            z: (dz / length + self.triangle(0.0, deviation)) * PROJECTILE_POWER,
        };
        let mut shot = stack.clone();
        shot.count = 1;
        self.launch_unowned_projectile(kind, shot, position, velocity);
        stack.count -= 1;
        Event::Launch
    }

    /// Arrows use the same `ProjectileDispenseBehavior` and stay pickable.
    fn dispense_arrow(&mut self, pos: BlockPos, facing: Face, stack: &mut ItemStack) -> Event {
        let [dx, dy, dz] = step(facing);
        let kind = if items::name(stack.item) == Some("minecraft:spectral_arrow") {
            ProjectileKind::SpectralArrow
        } else {
            ProjectileKind::Arrow
        };
        let mut shot = stack.clone();
        shot.count = 1;
        self.spawn_arrow(super::arrows::ShotSpec {
            kind,
            stack: shot,
            owner: 0,
            owner_uuid: None,
            position: Position {
                x: f64::from(pos.x) + 0.5 + 0.7 * dx,
                y: f64::from(pos.y) + 0.5 + 0.7 * dy + 0.1,
                z: f64::from(pos.z) + 0.5 + 0.7 * dz,
            },
            direction: [dx, dy, dz],
            power: PROJECTILE_POWER as f32,
            uncertainty: PROJECTILE_UNCERTAINTY as f32,
            inherit: Velocity::default(),
            crit: false,
            pickup: super::arrows::Pickup::Allowed,
            weapon: None,
        });
        stack.count -= 1;
        Event::Launch
    }

    /// `FlintAndSteelDispenseItemBehavior`: lights the campfire or candle in front, or puts
    /// fire there; the tool loses one point of durability.
    fn dispense_flint(&mut self, pos: BlockPos, facing: Face, stack: &mut ItemStack) -> Event {
        let target = facing.offset(pos);
        let context = |clicked, face| UseContext {
            clicked,
            face,
            cursor: [0.5; 3],
            player_feet: Position {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            player_rotation: composter_world::Rotation::default(),
            sneaking: false,
        };
        if self
            .block_at(target)
            .is_some_and(|b| blocks::name(b) == Some("minecraft:tnt"))
        {
            if !self.ignite_tnt_block(target, super::tnt::Prime::Dispenser(pos)) {
                return Event::Fail;
            }
            stack.damage += 1;
            if stack.damage >= items::max_damage(stack.item) {
                stack.count -= 1;
                stack.damage = 0;
            }
            return Event::Dispense;
        }
        let change = composter_blocks::ignition(self, &context(target, Face::Up))
            .filter(|(at, _)| *at == target)
            .or_else(|| {
                composter_blocks::ignition(self, &context(pos, facing)).filter(|(at, _)| *at == target)
            });
        let Some(change) = change else {
            return Event::Fail;
        };
        if self
            .apply_block_changes(&[change], ContainerFate::Drop)
            .is_empty()
        {
            return Event::Fail;
        }
        stack.damage += 1;
        if stack.damage >= items::max_damage(stack.item) {
            stack.count -= 1;
            stack.damage = 0;
        }
        Event::Dispense
    }

    /// `ShulkerBoxDispenseBehavior`: places the box in front of the dispenser, facing the
    /// dispenser's direction over an empty space and up otherwise, and restores its contents.
    fn dispense_shulker(&mut self, pos: BlockPos, facing: Face, stack: &mut ItemStack) -> Event {
        let target = facing.offset(pos);
        let below_empty = self
            .block_at(Face::Down.offset(target))
            .is_some_and(|state| state.is_air());
        let side = if below_empty { facing } else { Face::Up };
        let Some(state) = items::name(stack.item)
            .and_then(|name| blocks::state_from_properties(name, &[("facing", face_name(side))]))
        else {
            return Event::Fail;
        };
        if self
            .block_at(target)
            .is_none_or(|old| !blocks::is_replaceable(old))
            || self.blocks_a_player(target, state)
            || self
                .apply_block_changes(&[(target, state)], ContainerFate::Drop)
                .is_empty()
        {
            return Event::Fail;
        }
        self.place_shulker_contents(target, stack);
        if let Some(name) = stack.meta.as_ref().and_then(|m| m.custom_name.clone())
            && let Some((_, custom_name)) = self.chunks.container_mut(target)
        {
            *custom_name = Some(name);
        }
        stack.count -= 1;
        Event::Dispense
    }

    /// `SpawnEggItemBehavior`: spawns the mob at the bottom of the block in front (dropped to
    /// the floor unless the dispenser faces up). The egg is used up even if nothing spawns.
    fn dispense_spawn_egg(&mut self, pos: BlockPos, facing: Face, stack: &mut ItemStack) -> Event {
        let Some(kind) = entities::spawn_egg(stack.item) else {
            return Event::Fail;
        };
        let cell = facing.offset(pos);
        let mut position = Position {
            x: f64::from(cell.x) + 0.5,
            y: f64::from(cell.y),
            z: f64::from(cell.z) + 0.5,
        };
        if facing != Face::Up {
            let top = Position {
                y: position.y + 1.0,
                ..position
            };
            let region = Bx {
                min: [f64::from(cell.x), f64::from(cell.y), f64::from(cell.z)],
                max: [
                    f64::from(cell.x) + 1.0,
                    f64::from(cell.y) + 1.0,
                    f64::from(cell.z) + 1.0,
                ],
            };
            let body = Bx::around(
                top,
                f64::from(entities::width(kind).unwrap_or(0.0)),
                f64::from(entities::height(kind).unwrap_or(0.0)),
            );
            let mut obstacles = Vec::new();
            self.gather_collision(&region, None, &mut obstacles);
            obstacles.retain(|shape| shape.intersects(&region));
            position.y = top.y + collide(&body, [0.0, -1.0, 0.0], &obstacles)[1];
        }
        if self.spawn_egg_mob(kind, stack, position).is_err() {
            return Event::Fail;
        }
        stack.count -= 1;
        Event::Dispense
    }

    /// `EquipmentDispenseItemBehavior.dispenseEquipment` for players: the first living
    /// player in the block in front whose slot for the item is free wears it.
    fn dispense_equipment(&mut self, pos: BlockPos, facing: Face, stack: &mut ItemStack) -> bool {
        let slot = match items::equipment_slot(stack.item) {
            Some(EquipSlot::Head) => HEAD_SLOT,
            Some(EquipSlot::Chest) => CHEST_SLOT,
            Some(EquipSlot::Legs) => LEGS_SLOT,
            Some(EquipSlot::Feet) => FEET_SLOT,
            _ => return false,
        };
        let cell = facing.offset(pos);
        let area = Bx {
            min: [f64::from(cell.x), f64::from(cell.y), f64::from(cell.z)],
            max: [
                f64::from(cell.x) + 1.0,
                f64::from(cell.y) + 1.0,
                f64::from(cell.z) + 1.0,
            ],
        };
        let Some(i) = self.players.iter().position(|p| {
            p.loaded
                && !p.closing
                && !p.dead
                && p.game_mode != GameMode::Spectator
                && p.inventory[usize::from(slot)].is_none()
                && player_box(p).intersects(&area)
        }) else {
            return false;
        };
        let mut worn = stack.clone();
        worn.count = 1;
        // `BlockDispenseArmorEvent` (after the plain `BlockDispenseEvent`): vetoing it leaves the armor
        // unworn, and the dispenser then throws it out like any item.
        let (cancelled, _, _) = self.block_occurrence(
            "dispense_armor",
            vec![self.players[i].profile.uuid.to_string()],
            pos,
            &[super::block_misc::face_index(facing)],
            vec![Some(worn.clone())],
        );
        if cancelled {
            return false;
        }
        stack.count -= 1;
        self.players[i].put_slot(Slot::Inventory(slot), Some(worn));
        true
    }

    /// The bucket behaviours: a water or lava bucket places its fluid in front (a bucket
    /// that cannot is thrown out like any item) and an empty bucket takes up a source,
    /// powder snow or a waterlogged block's water. The emptied or filled bucket replaces
    /// the used one, or goes into another slot (thrown out if there is none).
    fn dispense_bucket(&mut self, pos: BlockPos, facing: Face, stack: &mut ItemStack) -> bool {
        let target = facing.offset(pos);
        let remainder = match items::name(stack.item) {
            Some(name @ ("minecraft:water_bucket" | "minecraft:lava_bucket")) => {
                let kind = if name == "minecraft:water_bucket" {
                    blocks::FluidKind::Water
                } else {
                    blocks::FluidKind::Lava
                };
                if !self.bucket_empty(None, target, kind, None) {
                    return false;
                }
                "minecraft:bucket"
            }
            // DispensibleContainerItem.emptyContents: a mob bucket puts its water and its animal
            // in front of the dispenser.
            Some(name) if let Some(mob) = super::mobs::buckets::mob_of_bucket(name) => {
                if super::mobs::buckets::bucket_has_water(mob)
                    && !self.bucket_empty(None, target, blocks::FluidKind::Water, None)
                {
                    return false;
                }
                self.release_bucket_mob(mob, target, Some(&*stack));
                "minecraft:bucket"
            }
            Some("minecraft:bucket") => {
                let Some(state) = self.block_at(target) else {
                    return false;
                };
                let Some(pickup) = self.pickup_block(target, state) else {
                    return false;
                };
                pickup.item
            }
            _ => return false,
        };
        let Some(id) = items::id(remainder) else {
            return false;
        };
        let mut give = ItemStack::new(id, 1);
        stack.count -= 1;
        if stack.count == 0 {
            *stack = give;
        } else if let Some(inv) = self.block_inv(pos)
            && let Some(left) = self.inv_add_item(Some(pos), &inv, give.clone(), None)
        {
            give = left;
            self.dispense_default(pos, facing, &mut give);
        }
        true
    }
}

//! Village life of villagers: farming, picking up and sharing food, reacting to bells and
//! raids, fleeing the hostile illagers, and the golem call.
//!
//! - **Farmer** (`HarvestFarmland`): during work hours a farmer with `mob_griefing` on picks a
//!   mature crop or empty farmland (with seeds in the inventory) within 6 blocks of its job
//!   site, walks onto it, breaks the crop (its loot drops) and plants the next seed.
//! - **Items** (`Villager.wantsToPickUp`, `GoToWantedItem`): villagers pick up the items of the
//!   `villager_picks_up` tag, villager food and (farmers) wheat seeds and bone meal that lie
//!   within a block, walk to such an item within 4 blocks and keep up to 8 stacks.
//! - **Sharing** (`TradeWithVillager`): a villager with 24 or more food points throws half a
//!   stack of food to a villager within 5 blocks that has fewer than 12 (a farmer throws to
//!   any villager, and wheat beyond half a stack).
//! - **Bell** (`ReactToBell`, `HEARD_BELL_TIME`): villagers within 32 blocks of a ringing bell
//!   hide at their bed for 300 ticks unless a raid is near; a villager hides while a raid near
//!   it is running (`Activity.RAID` locates a hiding place as well).
//! - **Golem call** (`Villager.spawnGolemIfNeeded`): see [`Game::spawn_golem_if_needed`].

use composter_data::{blocks, items};
use composter_world::BlockPos;

use super::species::Walk;
use super::villager::Npc;
use super::distance_squared;
use crate::game::Game;
use crate::session::{ItemStack, Position, Velocity, ViewUpdate};
use crate::game::trading::Profession;

const BELL_HEARING: f64 = 32.0;
const HIDE_TICKS: u64 = 300;

/// `VillagerHostilesSensor.ACCEPTABLE_DISTANCE_FROM_HOSTILES`.
pub(in crate::game) fn hostile_range(name: &str) -> Option<f64> {
    Some(match name {
        "minecraft:drowned"
        | "minecraft:husk"
        | "minecraft:vex"
        | "minecraft:zombie"
        | "minecraft:zombie_villager" => 8.0,
        "minecraft:evoker" | "minecraft:illusioner" | "minecraft:ravager" => 12.0,
        "minecraft:pillager" => 15.0,
        "minecraft:vindicator" | "minecraft:zoglin" => 10.0,
        _ => return None,
    })
}

/// The crop block a seed item plants (`ItemTags.VILLAGER_PLANTABLE_SEEDS`, without the pitcher
/// pod, whose crop is two blocks tall).
fn crop_for_seed(item: &str) -> Option<&'static str> {
    Some(match item {
        "minecraft:wheat_seeds" => "minecraft:wheat",
        "minecraft:carrot" => "minecraft:carrots",
        "minecraft:potato" => "minecraft:potatoes",
        "minecraft:beetroot_seeds" => "minecraft:beetroots",
        "minecraft:torchflower_seeds" => "minecraft:torchflower_crop",
        _ => return None,
    })
}

/// The age at which a `CropBlock` is fully grown.
fn max_age(block: &str) -> Option<&'static str> {
    Some(match block {
        "minecraft:wheat" | "minecraft:carrots" | "minecraft:potatoes" => "7",
        "minecraft:beetroots" => "3",
        "minecraft:torchflower_crop" => "1",
        _ => return None,
    })
}

fn is_mature_crop(state: composter_world::BlockState) -> bool {
    let Some(name) = blocks::name(state) else {
        return false;
    };
    max_age(name).is_some_and(|max| blocks::properties(state).any(|(k, v)| k == "age" && v == max))
}

/// `VILLAGER_FOOD` nutrition of an item (bread 4, potato, carrot and beetroot 1).
fn food_points_of(item: u32) -> i32 {
    match items::name(item) {
        Some("minecraft:bread") => 4,
        Some("minecraft:potato" | "minecraft:carrot" | "minecraft:beetroot") => 1,
        _ => 0,
    }
}

fn inventory_food(npc: &Npc) -> i32 {
    npc.inventory
        .iter()
        .flatten()
        .map(|s| food_points_of(s.item) * i32::from(s.count))
        .sum()
}

/// `Villager.hasExcessFood`.
fn has_excess_food(npc: &Npc) -> bool {
    inventory_food(npc) >= 24
}

/// `Villager.wantsMoreFood`.
fn wants_more_food(npc: &Npc) -> bool {
    inventory_food(npc) < 12
}

/// Whether the villager `npc` picks the stack up (`Villager.wantsToPickUp`).
fn wants_to_pick_up(npc: &Npc, stack: &ItemStack) -> bool {
    let Some(name) = items::name(stack.item) else {
        return false;
    };
    let wanted = crop_for_seed(name).is_some()
        || matches!(
            name,
            "minecraft:bread" | "minecraft:wheat" | "minecraft:beetroot" | "minecraft:pitcher_pod"
        )
        || food_points_of(stack.item) > 0
        || (npc.profession == Profession::Farmer && name == "minecraft:bone_meal");
    wanted && room_for(npc, stack) > 0
}

/// How many of `stack` fit the inventory (`SimpleContainer.canAddItem` for 8 slots).
fn room_for(npc: &Npc, stack: &ItemStack) -> u32 {
    let max = u32::from(composter_data::items::max_stack_size(stack.item).max(1));
    let mut room = 0;
    for slot in &npc.inventory {
        match slot {
            Some(s) if s.stacks_with(stack) => room += max.saturating_sub(u32::from(s.count)),
            None => room += max,
            _ => {}
        }
    }
    room
}

pub(super) fn add_to_inventory(npc: &mut Npc, mut stack: ItemStack) -> u8 {
    let max = composter_data::items::max_stack_size(stack.item).max(1);
    for slot in npc.inventory.iter_mut().flatten() {
        if stack.count == 0 {
            break;
        }
        if slot.stacks_with(&stack) && slot.count < max {
            let moved = (max - slot.count).min(stack.count);
            slot.count += moved;
            stack.count -= moved;
        }
    }
    for slot in npc.inventory.iter_mut().filter(|s| s.is_none()) {
        if stack.count == 0 {
            break;
        }
        let moved = max.min(stack.count);
        let mut part = stack.clone();
        part.count = moved;
        *slot = Some(part);
        stack.count -= moved;
    }
    stack.count
}

fn block_of(p: Position) -> BlockPos {
    BlockPos::new(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32)
}

impl Game {
    // ---- bells and raids ----

    /// `BellBlockEntity.updateEntities`: villagers within 32 blocks hear the bell. Those not in
    /// a raid hide at their beds.
    pub(in crate::game) fn villagers_hear_bell(&mut self, bell: BlockPos) {
        let at = Position {
            x: f64::from(bell.x) + 0.5,
            y: f64::from(bell.y) + 0.5,
            z: f64::from(bell.z) + 0.5,
        };
        let ids: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| {
                m.alive()
                    && m.npc.as_deref().is_some_and(|n| n.villager)
                    && distance_squared(at, m.position) < BELL_HEARING * BELL_HEARING
            })
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            let pos = block_of(self.mobs[&id].position);
            if self.raid_at(pos).is_some() {
                continue;
            }
            let until = self.ticks + HIDE_TICKS;
            self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().hide_until = until;
        }
    }

    /// Whether a villager should hide because of a running raid near it.
    fn raid_threatens(&self, position: Position) -> bool {
        self.raid_at(block_of(position)).is_some_and(|id| {
            self.mob_world
                .raids
                .map
                .get(&id)
                .is_some_and(|r| r.started && r.status == super::raids::RaidStatus::Ongoing)
        })
    }

    /// The hide goal of a villager this tick: its bed, or standing still. `None` when it is
    /// not hiding.
    pub(in crate::game) fn npc_hide_goal(&mut self, id: i32) -> Option<Option<Position>> {
        let (position, hide_until, home) = {
            let m = &self.mobs[&id];
            let n = m.npc.as_deref()?;
            (m.position, n.hide_until, n.home)
        };
        if hide_until <= self.ticks && self.raid_threatens(position) {
            let until = self.ticks + 40;
            self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().hide_until = until;
        } else if hide_until <= self.ticks {
            return None;
        }
        Some(home.map(|h| Position {
            x: f64::from(h.x) + 0.5,
            y: f64::from(h.y),
            z: f64::from(h.z) + 0.5,
        }))
    }

    // ---- items ----

    /// `Mob.aiStep` pickup of a villager: items within a block that it wants go into its
    /// inventory.
    pub(super) fn npc_pick_up(&mut self, id: i32) {
        let me = &self.mobs[&id];
        let Some(npc) = me.npc.as_deref() else {
            return;
        };
        // Villager.wantsToPickUp checks inventory capacity and profession,
        // not age. A baby simply has a smaller bounding box.
        if !npc.villager {
            return;
        }
        let area = me.bbox().inflate(1.0, 0.0, 1.0);
        let touching: Vec<i32> = self
            .items
            .iter()
            .filter(|(_, it)| {
                it.pickup_delay == 0 && it.bbox().intersects(&area) && wants_to_pick_up(npc, &it.stack)
            })
            .map(|(&item, _)| item)
            .collect();
        for item in touching {
            let Some(entity) = self.items.get(&item) else {
                continue;
            };
            let stack = entity.stack.clone();
            let before = stack.count;
            let npc = self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap();
            let left = add_to_inventory(npc, stack);
            let taken = before - left;
            if taken == 0 {
                continue;
            }
            for observer in &mut self.players {
                if observer.visible.contains(&item) {
                    observer.send(ViewUpdate::ItemPickup {
                        item,
                        collector: id,
                        count: taken,
                    });
                }
            }
            let entity = self.items.get_mut(&item).unwrap();
            entity.stack.count = left;
            if left == 0 {
                self.items.remove(&item);
            }
        }
    }

    /// `GoToWantedItem`: the nearest wanted item within 4 blocks.
    pub(in crate::game) fn npc_wanted_item(&self, id: i32) -> Option<Position> {
        let me = &self.mobs[&id];
        let npc = me.npc.as_deref()?;
        if !npc.villager || me.baby_ticks > 0 {
            return None;
        }
        self.items
            .values()
            .filter(|it| wants_to_pick_up(npc, &it.stack))
            .map(|it| (distance_squared(me.position, it.position), it.position))
            .filter(|(d, _)| *d < 16.0)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, p)| p)
    }

    /// `TradeWithVillager`: throws food (and a farmer's wheat) to a villager nearby.
    pub(in crate::game) fn npc_share(&mut self, id: i32) {
        let me = &self.mobs[&id];
        let Some(npc) = me.npc.as_deref() else {
            return;
        };
        if !npc.villager || me.baby_ticks > 0 {
            return;
        }
        let farmer = npc.profession == Profession::Farmer;
        let wheat = items::id("minecraft:wheat");
        let wheat_count: u32 = npc
            .inventory
            .iter()
            .flatten()
            .filter(|s| Some(s.item) == wheat)
            .map(|s| u32::from(s.count))
            .sum();
        let excess = has_excess_food(npc);
        if !excess && !(farmer && wheat_count > 32) {
            return;
        }
        let position = me.position;
        let Some(target) = self
            .mobs
            .iter()
            .filter(|(other, o)| {
                **other != id
                    && o.alive()
                    && o.baby_ticks == 0
                    && o.npc.as_deref().is_some_and(|n| n.villager)
                    && distance_squared(position, o.position) <= 5.0
            })
            .map(|(&other, o)| (other, o.npc.as_deref().is_some_and(wants_more_food), o.position))
            .min_by_key(|(other, _, _)| *other)
        else {
            return;
        };
        let (_target_id, target_wants, target_at) = target;
        if excess && (farmer || target_wants) {
            self.throw_half_stack(id, target_at, |item| food_points_of(item) > 0);
        }
        if farmer && wheat_count > 32 {
            self.throw_half_stack(id, target_at, |item| Some(item) == wheat);
        }
    }

    /// `TradeWithVillager.throwHalfStack`: half of the first stack above half its size, or what
    /// is above 24.
    fn throw_half_stack(&mut self, id: i32, target: Position, wanted: impl Fn(u32) -> bool) {
        let npc = self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap();
        let mut thrown = None;
        for slot in &mut npc.inventory {
            let Some(stack) = slot.as_mut() else { continue };
            if !wanted(stack.item) {
                continue;
            }
            let max = composter_data::items::max_stack_size(stack.item).max(1);
            let count = if stack.count > max / 2 {
                stack.count / 2
            } else if stack.count > 24 {
                stack.count - 24
            } else {
                continue;
            };
            let mut part = stack.clone();
            part.count = count;
            stack.count -= count;
            if stack.count == 0 {
                *slot = None;
            }
            thrown = Some(part);
            break;
        }
        let Some(part) = thrown else { return };
        let from = self.mobs[&id].position;
        let (dx, dy, dz) = (target.x - from.x, target.y - from.y, target.z - from.z);
        let length = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0e-6);
        let eye = self.mobs[&id].height * 0.85;
        self.spawn_item_raw(
            Position {
                x: from.x,
                y: from.y + eye - 0.3,
                z: from.z,
            },
            part,
            Velocity {
                x: dx / length * 0.3,
                y: dy / length * 0.3,
                z: dz / length * 0.3,
            },
            10,
        );
    }

    // ---- the farmer ----

    fn crop_target_ok(&self, pos: BlockPos, seeds: bool) -> bool {
        let Some(state) = self.chunks.block_at(pos) else {
            return false;
        };
        if is_mature_crop(state) {
            return true;
        }
        seeds
            && state.is_air()
            && self
                .chunks
                .block_at(BlockPos::new(pos.x, pos.y - 1, pos.z))
                .and_then(blocks::name)
                == Some("minecraft:farmland")
    }

    fn seed_slot(npc: &Npc) -> Option<usize> {
        npc.inventory.iter().position(|s| {
            s.as_ref().and_then(|s| items::name(s.item))
                .and_then(crop_for_seed)
                .is_some()
        })
    }

    /// `HarvestFarmland`, once a second: work on the crop or farmland the farmer stands at;
    /// otherwise choose the next spot.
    pub(in crate::game) fn npc_farm(&mut self, id: i32) {
        if !self.rule(composter_world::gamerules::Rule::MobGriefing) {
            return;
        }
        let (position, profession, job_site, target, has_seeds, adult) = {
            let m = &self.mobs[&id];
            let Some(n) = m.npc.as_deref() else {
                return;
            };
            (
                m.position,
                n.profession,
                n.job_site,
                n.farm_target,
                Self::seed_slot(n).is_some(),
                m.baby_ticks == 0,
            )
        };
        let time = self.world.time_of_day % 24_000;
        if profession != Profession::Farmer || !adult || !(2000..9000).contains(&time) {
            self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().farm_target = None;
            return;
        }
        if let Some(target) = target {
            let (dx, dz) = (
                f64::from(target.x) + 0.5 - position.x,
                f64::from(target.z) + 0.5 - position.z,
            );
            let dy = f64::from(target.y) - position.y;
            if dx.hypot(dz) <= 1.0 && dy.abs() <= 1.5 {
                self.farm_at(id, target);
                self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().farm_target = None;
                return;
            }
            if self.crop_target_ok(target, has_seeds) {
                return;
            }
        }
        // The nearest crop or empty farmland around the job site (or the farmer).
        let origin = job_site.unwrap_or_else(|| block_of(position));
        let mut best: Option<(f64, BlockPos)> = None;
        for x in origin.x - 6..=origin.x + 6 {
            for z in origin.z - 6..=origin.z + 6 {
                for y in origin.y - 2..=origin.y + 2 {
                    let pos = BlockPos::new(x, y, z);
                    if !self.crop_target_ok(pos, has_seeds) {
                        continue;
                    }
                    let d = distance_squared(
                        position,
                        Position {
                            x: f64::from(x) + 0.5,
                            y: f64::from(y),
                            z: f64::from(z) + 0.5,
                        },
                    );
                    if best.is_none_or(|(b, _)| d < b) {
                        best = Some((d, pos));
                    }
                }
            }
        }
        self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().farm_target =
            best.map(|(_, p)| p);
    }

    /// The harvest or planting at `pos`.
    fn farm_at(&mut self, id: i32, pos: BlockPos) {
        let Some(state) = self.chunks.block_at(pos) else {
            return;
        };
        if is_mature_crop(state) {
            self.api_break_naturally(pos, None, true);
        }
        let now_free = self.chunks.block_at(pos).is_some_and(|s| s.is_air());
        let below_farmland = self
            .chunks
            .block_at(BlockPos::new(pos.x, pos.y - 1, pos.z))
            .and_then(blocks::name)
            == Some("minecraft:farmland");
        if !(now_free && below_farmland) {
            return;
        }
        let npc = self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap();
        let Some(slot) = Self::seed_slot(npc) else {
            return;
        };
        let Some(stack) = npc.inventory[slot].as_mut() else { return };
        let crop = items::name(stack.item).and_then(crop_for_seed);
        let Some(planted) = crop.and_then(blocks::default_state) else {
            return;
        };
        stack.count -= 1;
        if stack.count == 0 {
            npc.inventory[slot] = None;
        }
        self.set_block(pos, planted);
        self.emit_sound(
            "minecraft:item.crop.plant",
            Position {
                x: f64::from(pos.x) + 0.5,
                y: f64::from(pos.y),
                z: f64::from(pos.z) + 0.5,
            },
            1.0,
            1.0,
        );
    }

    /// Where a villager walks for its work this tick: the farmer's crop.
    pub(in crate::game) fn npc_work_goal(&self, id: i32) -> Option<Position> {
        let target = self.mobs.get(&id)?.npc.as_deref()?.farm_target?;
        Some(Position {
            x: f64::from(target.x) + 0.5,
            y: f64::from(target.y),
            z: f64::from(target.z) + 0.5,
        })
    }

    /// Walks towards `goal` at `speed`; true once it stands within `reach`.
    pub(in crate::game) fn npc_walk_to(&mut self, id: i32, goal: Position, speed: f64, reach: f64) {
        let position = self.mobs[&id].position;
        let (dx, dz) = (goal.x - position.x, goal.z - position.z);
        // `moveTo(goal)`: a villager follows a path around walls and through doors.
        let heading = if dx.hypot(dz) > reach {
            Some(self.steer_heading(id, goal, 1.0, false).0)
        } else {
            None
        };
        self.walk(
            id,
            Walk {
                heading,
                speed: if heading.is_some() { speed } else { 0.0 },
                swim_to: None,
                climber: false,
                hop: false,
            },
        );
    }
}

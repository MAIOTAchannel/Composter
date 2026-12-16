//! The inventory screen of a mount (`HorseInventoryMenu`, `AbstractMountInventoryMenu`) and
//! what it edits: the saddle and body armor slots of `AbstractHorse`, and the chest of a donkey,
//! mule or llama (`AbstractChestedHorse`).
//!
//! * The screen opens for a tamed, grown mount when its owner uses it while sneaking (and nobody
//!   else rides it): window slot 0 is the saddle, 1 the body armor (horse armor, or a carpet
//!   for a llama), then `columns * 3` chest slots in row-major order. The chest has 5 columns on
//!   a donkey or mule and `Strength` columns on a llama (`getInventoryColumns`).
//! * The saddle slot is only active on the species of `#can_equip_saddle` that are tamed and not
//!   foals (a llama has none); the armor slot on `#can_wear_horse_armor` (horse and zombie
//!   horse) and on llamas.
//! * The window is a window-only container the core copies the mount into on opening and writes
//!   back after every change (`equipment.saddle`, `equipment.body` and `Items` of the mob, as
//!   in a saved mount), so nothing returns to the player on closing.
//! * The window closes when the mount dies, changes its chest or moves out of the interaction
//!   range (`stillValid`: `4.5 + 4.0` blocks).

use composter_data::items;
use composter_nbt::{Compound, Tag};

use super::super::Game;
use super::super::arrows::{stack_from_nbt, stack_to_nbt};
use super::super::containers::{Window, WindowContainer};
use super::super::stations::{Station, StationKind};
use super::llama::is_llama;
use super::{Mob, distance_squared};
use crate::extension::ContainerId;
use crate::session::{ContainerKind, ItemStack, ViewUpdate};

/// `stillValid`: `player.isWithinEntityInteractionRange(mount, 4.0)`.
const RANGE: f64 = 8.5;

/// Species that have the mount screen.
pub(in crate::game) fn has_mount_screen(name: &str) -> bool {
    is_llama(name)
        || matches!(
            name,
            "minecraft:horse"
                | "minecraft:donkey"
                | "minecraft:mule"
                | "minecraft:skeleton_horse"
                | "minecraft:zombie_horse"
        )
}

/// `#minecraft:can_equip_saddle` (the part of it that is a horse).
fn can_equip_saddle(name: &str) -> bool {
    matches!(
        name,
        "minecraft:horse"
            | "minecraft:donkey"
            | "minecraft:mule"
            | "minecraft:skeleton_horse"
            | "minecraft:zombie_horse"
    )
}

impl Mob {
    /// `getInventoryColumns`.
    pub(in crate::game) fn mount_columns(&self) -> u8 {
        if !self.has_chest() {
            return 0;
        }
        match self.name {
            n if is_llama(n) => self.llama_strength() as u8,
            "minecraft:donkey" | "minecraft:mule" => 5,
            _ => 0,
        }
    }

    /// The menu of this mount as it is now (`None` for a species without the screen).
    pub(in crate::game) fn mount_menu(&self, id: i32) -> Option<ContainerKind> {
        if !has_mount_screen(self.name) {
            return None;
        }
        let llama = is_llama(self.name);
        let adult_tame = self.tamed() && self.baby_ticks == 0 && self.alive();
        Some(ContainerKind::Mount {
            mob: id,
            columns: self.mount_columns(),
            llama,
            saddle: adult_tame && can_equip_saddle(self.name),
            armor: llama || matches!(self.name, "minecraft:horse" | "minecraft:zombie_horse"),
        })
    }

    /// A stack of the `equipment` compound.
    pub(in crate::game) fn equipment_stack(&self, slot: &str) -> Option<ItemStack> {
        let Tag::Compound(equipment) = self.common.extra.get("equipment")? else {
            return None;
        };
        stack_from_nbt(equipment.get(slot)?.as_compound()?)
    }

    /// Puts `stack` into (or empties) a slot of the `equipment` compound.
    pub(in crate::game) fn set_equipment_stack(&mut self, slot: &str, stack: Option<&ItemStack>) {
        let mut equipment = match self.common.extra.get("equipment") {
            Some(Tag::Compound(c)) => c.clone(),
            _ => Compound::new(),
        };
        match stack.and_then(stack_to_nbt) {
            Some(tag) => {
                equipment.insert(slot, Tag::Compound(tag));
            }
            None => {
                equipment.0.remove(slot);
            }
        }
        if equipment.is_empty() {
            self.common.extra.0.remove("equipment");
        } else {
            self.common.extra.insert("equipment", Tag::Compound(equipment));
        }
    }

    /// The `Items` of the chest, by container slot (`columns * 3` of them).
    pub(in crate::game) fn chest_items(&self) -> Vec<Option<ItemStack>> {
        let mut out = vec![None; usize::from(self.mount_columns()) * 3];
        if let Some(Tag::List(list)) = self.common.extra.get("Items") {
            for entry in list {
                let Some(c) = entry.as_compound() else {
                    continue;
                };
                let slot = match c.get("Slot") {
                    Some(Tag::Byte(v)) => usize::from(*v as u8),
                    Some(Tag::Int(v)) if *v >= 0 => *v as usize,
                    _ => continue,
                };
                if let Some(cell) = out.get_mut(slot) {
                    *cell = stack_from_nbt(c);
                }
            }
        }
        out
    }

    /// Stores the chest (`Items`).
    pub(in crate::game) fn set_chest_items(&mut self, chest: &[Option<ItemStack>]) {
        let list: Vec<Tag> = chest
            .iter()
            .enumerate()
            .filter_map(|(n, stack)| {
                let mut c = stack_to_nbt(stack.as_ref()?)?;
                c.insert("Slot", Tag::Byte(n as i8));
                Some(Tag::Compound(c))
            })
            .collect();
        if list.is_empty() {
            self.common.extra.0.remove("Items");
        } else {
            self.common.extra.insert("Items", Tag::List(list));
        }
    }
}

fn title_of(name: &str) -> String {
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    name.split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Game {
    /// `AbstractHorse.openCustomInventoryScreen`: opens the screen of `mob` for player `i`.
    /// False when the mount cannot be opened (not tamed, ridden by another, no screen).
    pub(in crate::game) fn open_mount_screen(&mut self, i: usize, mob: i32) -> bool {
        let rider = self.players[i].entity_id;
        let Some(m) = self.mobs.get(&mob) else {
            return false;
        };
        if !m.tamed() || (self.rides.is_ridden(mob) && self.rides.controller(mob) != Some(rider)) {
            return false;
        }
        let Some(kind) = m.mount_menu(mob) else {
            return false;
        };
        let title = title_of(m.name);
        let mut slots = vec![m.equipment_stack("saddle"), m.equipment_stack("body")];
        slots.extend(m.chest_items());
        self.prepare_open(i);
        let id = self.containers.alloc();
        self.containers.windows.insert(
            id,
            WindowContainer {
                title: title.clone(),
                items: slots.clone(),
            },
        );
        self.containers.stations.insert(
            id,
            Station {
                mob,
                menu: Some(kind),
                ..Station::new(StationKind::Mount, composter_world::BlockPos::new(0, 0, 0), 0)
            },
        );
        let p = &mut self.players[i];
        p.window = Some(Window::Generic { id, range_check: false });
        p.container_dirty = 0;
        p.send(ViewUpdate::OpenContainer { kind, title, pos: None, items: slots });
        true
    }

    /// Writes the window of the mount back into the mob after a slot changed.
    pub(in crate::game) fn mount_changed(&mut self, id: ContainerId) {
        let Some(mob) = self.containers.stations.get(&id).map(|s| s.mob) else {
            return;
        };
        let Some(slots) = self.container_slots(id).map(<[_]>::to_vec) else {
            return;
        };
        let Some(m) = self.mobs.get_mut(&mob) else {
            return;
        };
        let (old_saddle, old_body) = (m.saddled(), m.has_equip("body"));
        m.set_equipment_stack("saddle", slots.first().and_then(Option::as_ref));
        m.set_equipment_stack("body", slots.get(1).and_then(Option::as_ref));
        m.set_chest_items(slots.get(2..).unwrap_or(&[]));
        let (saddle, body) = (m.saddled(), m.has_equip("body"));
        let at = m.position;
        if saddle && !old_saddle {
            self.world_sound("entity.horse.saddle", at, 0.5, 1.0);
        }
        if body && !old_body {
            self.world_sound("entity.horse.armor", at, 0.5, 1.0);
        }
    }

    /// `AbstractMountInventoryMenu.stillValid` for the window of player `i`.
    pub(in crate::game) fn mount_valid(&self, i: usize, id: ContainerId) -> bool {
        let Some(station) = self.containers.stations.get(&id) else {
            return true;
        };
        let Some(m) = self.mobs.get(&station.mob) else {
            return false;
        };
        m.alive()
            && m.mount_menu(station.mob) == station.menu
            && distance_squared(self.players[i].position, m.position) <= RANGE * RANGE
    }

    /// The items a dead mount drops: the chest block, the saddle, the body armor and the
    /// contents of the chest (`dropEquipment`, `AbstractChestedHorse.dropEquipment`).
    pub(in crate::game) fn drop_mount_gear(&mut self, id: i32) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        if !has_mount_screen(m.name) {
            return;
        }
        let position = m.position;
        let mut drops: Vec<ItemStack> = Vec::new();
        if m.has_chest()
            && let Some(item) = items::id("minecraft:chest")
        {
            drops.push(ItemStack::new(item, 1));
        }
        drops.extend(m.equipment_stack("saddle"));
        drops.extend(m.equipment_stack("body"));
        drops.extend(m.chest_items().into_iter().flatten());
        for stack in drops {
            self.spawn_item_raw(
                position,
                stack,
                crate::session::Velocity { x: 0.0, y: 0.2, z: 0.0 },
                10,
            );
        }
    }
}

//! Shared Mob.aiStep loot gate for the species serviced here. Goal code
//! controls navigation only: loot contact also runs on a stationary NoAI mob.
//! Allay and dolphin have their own reach, inventory and contact code.
use super::behaviors::is_zombie_kind;
use crate::game::Game;
use crate::session::ViewUpdate;
use composter_data::items::{self, EquipSlot};
use composter_world::gamerules::Rule;

impl Game {
    pub(super) fn mob_loot_contact(&mut self, id: i32) {
        if self.items.is_empty() || !self.rule(Rule::MobGriefing) {
            return;
        }
        let Some(mob) = self
            .mobs
            .get(&id)
            .filter(|m| m.alive() && m.can_pick_up_loot)
        else {
            return;
        };
        let name = mob.name();
        match name {
            "minecraft:villager" => return self.npc_pick_up(id),
            "minecraft:piglin" if mob.beh.admiring > 0 => return,
            "minecraft:fox" | "minecraft:piglin" => (),
            _ if is_zombie_kind(name) => (),
            _ => return,
        }
        let area = mob.bbox().inflate(1.0, 0.0, 1.0);
        let mut touching: Vec<_> = self
            .items
            .iter()
            .filter(|(_, e)| e.stack.count > 0 && e.pickup_delay == 0 && e.bbox().intersects(&area))
            .map(|(&iid, _)| iid)
            .collect();
        touching.sort_unstable();
        for iid in touching {
            let item = self.items[&iid].stack.item;
            match name {
                "minecraft:fox" => {
                    if self.fox_pick_up(id, iid) {
                        break;
                    }
                }
                "minecraft:piglin" => {
                    if composter_data::tags::item_has_tag(item, "piglin_loved") {
                        self.piglin_take_loved(id, iid);
                        break;
                    }
                }
                _ => self.zombie_empty_wearable(id, iid),
            }
        }
    }

    /// Only empty wearable slots. Comparing upgrades and selecting a fallback
    /// hand require the full equipment attribute model; never replace existing
    /// equipment or consume a stack if that decision cannot be made.
    fn zombie_empty_wearable(&mut self, id: i32, iid: i32) {
        let mut stack = self.items[&iid].stack.clone();
        let slot = match items::equipment_slot(stack.item) {
            Some(EquipSlot::Head) => "head",
            Some(EquipSlot::Chest) => "chest",
            Some(EquipSlot::Legs) => "legs",
            Some(EquipSlot::Feet) => "feet",
            _ => return,
        };
        let mob = self.mobs.get_mut(&id).unwrap();
        if mob.equipment(slot).is_some() {
            return;
        }
        stack.count = 1;
        mob.set_equipment_stack(slot, Some(&stack));
        if mob.equipment_stack(slot).as_ref() != Some(&stack) {
            mob.clear_equipment(slot);
            return;
        }
        mob.configure_drop_chance(slot, Some(&composter_nbt::Tag::Float(2.0)));
        mob.persistence_required = true;
        self.take_contact_item(id, iid, 1);
    }

    pub(super) fn take_contact_item(&mut self, id: i32, iid: i32, count: u8) {
        for viewer in &mut self.players {
            if viewer.visible.contains(&iid) {
                viewer.send(ViewUpdate::ItemPickup {
                    item: iid,
                    collector: id,
                    count,
                });
            }
        }
        let entity = self.items.get_mut(&iid).unwrap();
        entity.stack.count -= count;
        if entity.stack.count == 0 {
            self.remove_item(iid);
        }
    }
}

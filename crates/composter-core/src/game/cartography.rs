//! The cartography table (`CartographyTableMenu`).
//!
//! The map slot (0) takes items with a `minecraft:map_id` component (filled maps); the
//! additional slot (1) takes paper, an empty map or a glass pane. The result (2) is
//! computed when both are filled:
//!
//! - empty map: two copies of the map (`copyWithCount(2)`; both share the map's id).
//! - paper extends an extendable map below scale four; glass locks a map.
//!   Both need unlocked saved data and allocate a new ID only after a successful take.
//!
//! Taking the result uses up one map and one additional item.

use composter_data::items;

use super::Game;
use crate::components;
use crate::extension::ContainerId;
use crate::session::ItemStack;

const RESULT: u8 = 2;
const MAP_ID: &str = "minecraft:map_id";

/// `CartographyTableMenu` slot rules.
pub(crate) fn may_place(slot: u8, stack: &ItemStack) -> bool {
    match slot {
        0 => components::has(stack, MAP_ID),
        _ => matches!(
            items::name(stack.item),
            Some("minecraft:paper" | "minecraft:map" | "minecraft:glass_pane")
        ),
    }
}

/// An empty map duplicates the stack without allocating an ID.
pub(crate) fn compute(
    map: Option<&ItemStack>,
    additional: Option<&ItemStack>,
) -> Option<ItemStack> {
    let (map, additional) = (map?, additional?);
    if !components::has(map, MAP_ID) {
        return None;
    }
    if items::name(additional.item) != Some("minecraft:map") {
        return None;
    }
    let mut out = map.clone();
    out.count = 2;
    Some(out)
}

impl Game {
    pub(super) fn cartography_changed(&mut self, id: ContainerId) {
        let Some(slots) = self.container_slots(id) else {
            return;
        };
        let map = slots.first().and_then(Option::as_ref);
        let extra = slots.get(1).and_then(Option::as_ref);
        let result = compute(map, extra).or_else(|| {
            let mut map = map?.clone();
            let data = self.maps.data.get(&crate::maps::map_id(&map)?)?;
            if data.locked {
                return None;
            }
            let op = match items::name(extra?.item)? {
                "minecraft:glass_pane" => 0,
                "minecraft:paper" if data.scale < 4
                    && composter_data::tags::item_has_tag(map.item, "minecraft:extendable_maps") => 1,
                _ => return None,
            };
            map.count = 1;
            components::set(&mut map, crate::maps::MAP_POST_PROCESSING, Some(composter_nbt::Tag::Int(op)));
            Some(map)
        });
        self.set_container_item(id, RESULT, result);
    }

    pub(super) fn finish_cartography(&mut self, i: usize, from: crate::session::Slot, stack: &mut ItemStack) -> bool {
        if from != crate::session::Slot::Container(RESULT)
            || !matches!(self.open_station_id(i), Some((_, super::stations::StationKind::Cartography)))
        {
            return true;
        }
        let Some(op) = crate::maps::map_post_processing(stack) else { return true };
        let Some(copy) = crate::maps::map_id(stack).and_then(|id| self.process_map(id, op == 1)) else {
            return false;
        };
        components::set(stack, crate::maps::MAP_POST_PROCESSING, None);
        components::set(stack, MAP_ID, Some(composter_nbt::Tag::Int(copy)));
        true
    }

    /// The result was taken: one map and one additional item are used up.
    pub(super) fn cartography_taken(&mut self, _i: usize, id: ContainerId) {
        let Some(pos) = self.containers.stations.get(&id).map(|s| s.pos) else {
            return;
        };
        for n in 0..2 {
            let Some(Some(mut stack)) = self
                .container_slots(id)
                .and_then(|s| s.get(usize::from(n)))
                .cloned()
            else {
                continue;
            };
            stack.count -= 1;
            self.set_container_item(id, n, (stack.count > 0).then_some(stack));
        }
        self.block_sound(pos, "ui.cartography_table.take_result", 1.0, 1.0, None);
    }
}

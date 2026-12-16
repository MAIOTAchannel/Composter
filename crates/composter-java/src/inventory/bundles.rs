//! The selection belongs to one live menu slot. Java never serializes it as
//! a child index in the component or in the persistent bundle data.
use super::{ClientAction, InventoryMirror, ItemStack, MAIN_INVENTORY_SLOTS, Slot};
use composter_core::bundle_move::{BundleMove, is_bundle};
use composter_java_protocol::packets::play::serverbound::BundleItemSelected;

impl InventoryMirror {
    pub fn select_bundle_item(&mut self, packet: &BundleItemSelected) {
        let id = self.open.as_ref().map_or(0, |o| o.container_id);
        let Ok(wire) = i16::try_from(packet.slot_id) else {
            return;
        };
        let Some(slot @ Slot::Inventory(n)) = self.resolve_slot(id, wire) else {
            return;
        };
        if n >= MAIN_INVENTORY_SLOTS {
            return;
        }
        let Some(bundle) = self.get(slot).filter(|s| is_bundle(s.item)) else {
            return;
        };
        let len = BundleMove::plain_contents(bundle).map_or(0, |items| items.len());
        let selected = &mut self.bundle_selection[usize::from(n)];
        *selected = u8::try_from(packet.selected_item_index)
            .ok()
            .filter(|&i| usize::from(i) < len && *selected != Some(i));
    }

    /// Match BundleItem.overrideStackedOnOther before overrideOtherStackedOnMe.
    /// A consumed click with no valid plan (e.g. full, unsupported contents)
    /// must not fall through to a swap. A subsequent inventory barrier either
    /// confirms the authoritative result or repairs the prediction.
    pub(super) fn bundle_click(
        &mut self,
        slot: Slot,
        button: i8,
        cur: Option<&ItemStack>,
        target: Option<&ItemStack>,
        out: &mut Vec<ClientAction>,
    ) -> bool {
        let Slot::Inventory(n) = slot else {
            return false;
        };
        if n >= MAIN_INVENTORY_SLOTS {
            return false;
        }
        let selection = &mut self.bundle_selection[usize::from(n)];
        let (owner, bundle, peer, other, index) =
            if let Some(cursor) = cur.filter(|s| is_bundle(s.item)) {
                (Slot::Cursor, cursor, slot, target, None)
            } else if let Some(stack) = target.filter(|s| is_bundle(s.item)) {
                (slot, stack, Slot::Cursor, cur, *selection)
            } else {
                return false;
            };
        let deposit = match (button, other) {
            (0, Some(_)) => true,
            (1, None) => false,
            _ => {
                *selection = None;
                return false;
            }
        };
        if let Some(plan) = BundleMove::player_menu(owner, bundle, peer, other, index, deposit) {
            out.push(ClientAction::BundleMove(Box::new(plan)));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::item_to_wire;
    use composter_java_protocol::codec::Reader;
    use composter_java_protocol::packets::play::serverbound::ContainerClick;
    use composter_java_protocol::packets::play::{ItemStack as Template, container_input};

    fn stack(name: &str, count: u8) -> ItemStack {
        ItemStack {
            item: composter_data::items::id(name).unwrap(),
            count,
            damage: 0,
            meta: None,
        }
    }

    fn filled() -> ItemStack {
        let mut bundle = stack("minecraft:red_bundle", 1);
        for name in ["minecraft:stone", "minecraft:diamond"] {
            bundle = BundleMove::player_menu(
                Slot::Inventory(0),
                &bundle,
                Slot::Cursor,
                Some(&stack(name, 32)),
                None,
                true,
            )
            .unwrap()
            .plan()
            .unwrap()
            .0;
        }
        bundle
    }

    #[test]
    fn selection_is_valid_only_in_the_current_menu_and_same_slot_contents() {
        let mut inv = InventoryMirror::default();
        let select = BundleItemSelected {
            slot_id: 36,
            selected_item_index: 1,
        };
        inv.on_set_slot(Slot::Inventory(0), Some(filled()));
        inv.select_bundle_item(&select);
        assert_eq!(inv.bundle_selection[0], Some(1));
        inv.select_bundle_item(&BundleItemSelected {
            slot_id: 36 + 65_536,
            ..select
        });
        assert_eq!(inv.bundle_selection[0], Some(1));
        inv.select_bundle_item(&select);
        assert_eq!(inv.bundle_selection[0], None);
        inv.select_bundle_item(&select);
        inv.on_set_slot(Slot::Inventory(0), Some(stack("minecraft:red_bundle", 1)));
        assert_eq!(inv.bundle_selection[0], None);
        inv.on_set_slot(Slot::Inventory(0), Some(filled()));
        inv.select_bundle_item(&select);
        inv.on_client_close(0);
        assert_eq!(inv.bundle_selection[0], None);
    }

    #[test]
    fn full_or_unsupported_bundle_actions_do_not_fall_through_to_inventory_swaps() {
        let mut inv = InventoryMirror::default();
        inv.on_set_slot(Slot::Inventory(0), Some(filled()));
        let click = ContainerClick {
            container_id: 0,
            state_id: 1,
            slot_num: 36,
            button_num: 0,
            mode: container_input::PICKUP,
            changed_slots: vec![],
            carried_item: None,
        };
        for name in [
            "minecraft:ender_pearl",
            "minecraft:diamond",
            "minecraft:bundle",
            "minecraft:shulker_box",
        ] {
            inv.on_set_slot(Slot::Cursor, Some(stack(name, 1)));
            assert!(
                inv.on_container_click(&click, crate::inventory::GameMode::Survival)
                    .is_empty()
            );
        }
    }

    #[test]
    fn dyed_bundle_child_templates_use_unsigned_item_id_then_count_and_no_live_selection() {
        let mut wire = item_to_wire(&filled());
        assert_eq!(
            wire.bundle_contents[0].item,
            stack("minecraft:diamond", 1).item as i32
        );
        let mut bytes = Vec::new();
        Template::encode_optional(Some(&wire), &mut bytes).unwrap();
        let mut r = Reader::new(&bytes);
        assert_eq!(
            Template::decode_optional(&mut r).unwrap().as_ref(),
            Some(&wire)
        );
        assert!(r.is_empty());
        let child = wire.clone();
        wire.bundle_contents = vec![child];
        assert!(Template::encode_optional(Some(&wire), &mut Vec::new()).is_err());
    }
}

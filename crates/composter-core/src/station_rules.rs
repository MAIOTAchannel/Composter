//! The slot rules of the station windows (`Slot.mayPlace` of the vanilla menus), shared by
//! the core and the frontends that predict clicks.

use composter_data::items;

use crate::game::{cartography, grindstone, loom, smithing};
use crate::session::{ContainerKind, ItemStack};

/// Whether `stack` may be put into slot `slot` of a `kind` station window. A result slot
/// and the slots of any window that is not a station never accept.
pub fn accepts(kind: ContainerKind, slot: u8, stack: &ItemStack) -> bool {
    match (kind, slot) {
        (ContainerKind::Enchanting, 0) => true,
        (ContainerKind::Enchanting, 1) => Some(stack.item) == items::id("minecraft:lapis_lazuli"),
        (ContainerKind::Anvil | ContainerKind::Merchant, 0 | 1) => true,
        (ContainerKind::Grindstone, 0 | 1) => grindstone::may_place(stack),
        (ContainerKind::Stonecutter, 0) => true,
        (ContainerKind::Loom, 0..=2) => loom::may_place(slot, stack),
        (ContainerKind::Cartography, 0 | 1) => cartography::may_place(slot, stack),
        (ContainerKind::Smithing, 0..=2) => smithing::may_place(slot, stack),
        (ContainerKind::Beacon, 0) => {
            composter_data::tags::item_has_tag(stack.item, "beacon_payment_items")
        }
        (
            ContainerKind::Mount {
                saddle,
                llama,
                armor,
                ..
            },
            n,
        ) => match n {
            0 => saddle && items::name(stack.item) == Some("minecraft:saddle"),
            1 => armor && body_item(stack.item, llama),
            _ => true,
        },
        _ => false,
    }
}

/// Whether item goes into the body armor slot of a llama (llama: a carpet) or a horse.
fn body_item(item: u32, llama: bool) -> bool {
    items::name(item).is_some_and(|n| {
        if llama {
            n.ends_with("_carpet")
        } else {
            n.ends_with("_horse_armor")
        }
    })
}

/// Whether item fills a brewing stand slot: bottles `0..=2`, ingredient `3`, fuel `4`.
pub fn brewing_accepts(slot: u8, item: u32) -> bool {
    use crate::game::brewing;
    match slot {
        0..=2 => brewing::is_bottle(item),
        3 => brewing::is_ingredient(item),
        4 => brewing::is_fuel(item),
        _ => false,
    }
}

/// The input slots of a `kind` station window that take `stack`, in the order a shift-click
/// tries them (`quickMoveStack`).
pub fn quick_move_slots(kind: ContainerKind, stack: &ItemStack) -> Vec<u8> {
    let inputs = kind.result_slot().unwrap_or(2);
    (0..inputs).filter(|n| accepts(kind, *n, stack)).collect()
}

/// The banner patterns a loom offers for the given pattern item slot (`None`: the slot is
/// empty), as `minecraft:` names in the order of the selection index.
pub fn loom_selectable(pattern: Option<&ItemStack>) -> Vec<&'static str> {
    loom::selectable(pattern)
}

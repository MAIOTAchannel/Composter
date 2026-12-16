//! The loom (`LoomMenu`).
//!
//! Banner (0), dye (1) and pattern item (2) slots take banners (`#minecraft:banners`), loom dyes
//! (`#minecraft:loom_dyes`) and loom pattern items (`#minecraft:loom_patterns`). With a banner
//! and a dye in, the selectable patterns are the 32 plain ones (`#minecraft:no_item_required`)
//! when the pattern slot is empty, or the one(s) the pattern item provides. Picking one is
//! [`ClientAction::MenuButton`](crate::session::ClientAction::MenuButton) with its index in
//! that list; a single selectable pattern is picked by itself. The result (3) is one banner
//! with a new `minecraft:banner_patterns` layer of the pattern and the dye's color; none when
//! the banner already has six layers on `slotsChanged`. Taking it uses up one banner and one
//! dye.
//!
//! The layers live in the stack's retained disk components, in the shape vanilla writes
//! (`[{pattern, color}]`), so they save and compare like vanilla; neither frontend sends
//! them to its client yet.

use composter_data::items;
use composter_nbt::{Compound, Tag};

use super::Game;
use crate::components;
use crate::extension::ContainerId;
use crate::session::ItemStack;

const BANNER: u8 = 0;
const DYE: u8 = 1;
const PATTERN: u8 = 2;
const RESULT: u8 = 3;
const LAYERS: &str = "minecraft:banner_patterns";
/// `LoomMenu.setupResultSlot` does not cap the layers; `slotsChanged` stops at six.
const MAX_LAYERS: usize = 6;

/// `data/minecraft/tags/banner_pattern/no_item_required.json`, in tag order.
pub(crate) const NO_ITEM_REQUIRED: [&str; 32] = [
    "minecraft:square_bottom_left",
    "minecraft:square_bottom_right",
    "minecraft:square_top_left",
    "minecraft:square_top_right",
    "minecraft:stripe_bottom",
    "minecraft:stripe_top",
    "minecraft:stripe_left",
    "minecraft:stripe_right",
    "minecraft:stripe_center",
    "minecraft:stripe_middle",
    "minecraft:stripe_downright",
    "minecraft:stripe_downleft",
    "minecraft:small_stripes",
    "minecraft:cross",
    "minecraft:straight_cross",
    "minecraft:triangle_bottom",
    "minecraft:triangle_top",
    "minecraft:triangles_bottom",
    "minecraft:triangles_top",
    "minecraft:diagonal_left",
    "minecraft:diagonal_up_right",
    "minecraft:diagonal_up_left",
    "minecraft:diagonal_right",
    "minecraft:circle",
    "minecraft:rhombus",
    "minecraft:half_vertical",
    "minecraft:half_horizontal",
    "minecraft:half_vertical_right",
    "minecraft:half_horizontal_bottom",
    "minecraft:border",
    "minecraft:gradient",
    "minecraft:gradient_up",
];

/// The pattern a loom pattern item provides (`PROVIDES_BANNER_PATTERNS`, the
/// `#minecraft:pattern_item/*` tags).
fn item_pattern(item: u32) -> Option<&'static str> {
    Some(match items::name(item)? {
        "minecraft:flower_banner_pattern" => "minecraft:flower",
        "minecraft:creeper_banner_pattern" => "minecraft:creeper",
        "minecraft:skull_banner_pattern" => "minecraft:skull",
        "minecraft:mojang_banner_pattern" => "minecraft:mojang",
        "minecraft:globe_banner_pattern" => "minecraft:globe",
        "minecraft:piglin_banner_pattern" => "minecraft:piglin",
        "minecraft:flow_banner_pattern" => "minecraft:flow",
        "minecraft:guster_banner_pattern" => "minecraft:guster",
        "minecraft:field_masoned_banner_pattern" => "minecraft:bricks",
        "minecraft:bordure_indented_banner_pattern" => "minecraft:curly_border",
        _ => return None,
    })
}

/// The color name of a dye item (`DataComponents.DYE`), for example `light_blue`.
fn dye_color(stack: &ItemStack) -> Option<&'static str> {
    items::name(stack.item)?
        .strip_prefix("minecraft:")?
        .strip_suffix("_dye")
}

/// `LoomMenu` slot rules.
pub(crate) fn may_place(slot: u8, stack: &ItemStack) -> bool {
    let tag = match slot {
        BANNER => "minecraft:banners",
        DYE => "minecraft:loom_dyes",
        _ => "minecraft:loom_patterns",
    };
    composter_data::tags::item_has_tag(stack.item, tag)
        && match slot {
            DYE => dye_color(stack).is_some(),
            PATTERN => item_pattern(stack.item).is_some(),
            _ => true,
        }
}

fn layer_count(banner: &ItemStack) -> usize {
    match components::get(banner, LAYERS) {
        Some(Tag::List(layers)) => layers.len(),
        _ => 0,
    }
}

/// One banner with the layer added (`LoomMenu.setupResultSlot`).
pub(crate) fn with_layer(banner: &ItemStack, pattern: &str, color: &str) -> ItemStack {
    let mut out = banner.clone();
    out.count = 1;
    let mut layers = match components::get(banner, LAYERS) {
        Some(Tag::List(layers)) => layers,
        _ => Vec::new(),
    };
    layers.push(Tag::Compound(
        Compound::new()
            .with("color", Tag::string(color))
            .with("pattern", Tag::string(pattern)),
    ));
    components::set(&mut out, LAYERS, Some(Tag::List(layers)));
    out
}

/// `LoomMenu.getSelectablePatterns`.
pub(crate) fn selectable(pattern_stack: Option<&ItemStack>) -> Vec<&'static str> {
    match pattern_stack {
        None => NO_ITEM_REQUIRED.to_vec(),
        Some(stack) => item_pattern(stack.item).into_iter().collect(),
    }
}

impl Game {
    fn loom_slots(&self, id: ContainerId) -> [Option<ItemStack>; 3] {
        let slots = self.container_slots(id);
        std::array::from_fn(|n| slots.and_then(|s| s.get(n)).cloned().flatten())
    }

    fn loom_result(slots: &[Option<ItemStack>; 3], pattern: &str) -> Option<ItemStack> {
        let (banner, dye) = (
            slots[usize::from(BANNER)].as_ref()?,
            slots[usize::from(DYE)].as_ref()?,
        );
        Some(with_layer(banner, pattern, dye_color(dye)?))
    }

    /// `LoomMenu.slotsChanged`.
    pub(super) fn loom_changed(&mut self, i: usize, id: ContainerId) {
        let slots = self.loom_slots(id);
        let Some(station) = self.containers.stations.get_mut(&id) else {
            return;
        };
        let (mut button, result);
        if let (Some(banner), Some(_)) = (&slots[usize::from(BANNER)], &slots[usize::from(DYE)]) {
            let previous = std::mem::take(&mut station.patterns);
            station.patterns = selectable(slots[usize::from(PATTERN)].as_ref());
            let current = usize::try_from(station.button)
                .ok()
                .and_then(|n| previous.get(n).copied());
            let display = if station.patterns.len() == 1 {
                button = 0;
                Some(station.patterns[0])
            } else if let Some(shown) = current {
                match station.patterns.iter().position(|p| *p == shown) {
                    Some(n) => {
                        button = n as i32;
                        Some(shown)
                    }
                    None => {
                        button = -1;
                        None
                    }
                }
            } else {
                button = -1;
                None
            };
            result = match display {
                Some(_) if layer_count(banner) >= MAX_LAYERS => {
                    button = -1;
                    None
                }
                Some(pattern) => Self::loom_result(&slots, pattern),
                None => None,
            };
        } else {
            station.patterns.clear();
            button = -1;
            result = None;
        }
        station.button = button;
        self.set_container_item(id, RESULT, result);
        self.send_station_data(i, id, button);
    }

    /// `LoomMenu.clickMenuButton`: pattern `index` of the selectable list was picked.
    pub(super) fn loom_button(&mut self, i: usize, id: ContainerId, index: usize) {
        let slots = self.loom_slots(id);
        let Some(station) = self.containers.stations.get_mut(&id) else {
            return;
        };
        let Some(&pattern) = station.patterns.get(index) else {
            return;
        };
        station.button = index as i32;
        let result = Self::loom_result(&slots, pattern);
        self.set_container_item(id, RESULT, result);
        self.send_station_data(i, id, index as i32);
    }

    /// The result was taken: one banner and one dye are used up.
    pub(super) fn loom_taken(&mut self, _i: usize, id: ContainerId) {
        let Some(pos) = self.containers.stations.get(&id).map(|s| s.pos) else {
            return;
        };
        for n in [BANNER, DYE] {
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
        self.block_sound(pos, "ui.loom.take_result", 1.0, 1.0, None);
    }
}

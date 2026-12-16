//! The smithing table (`SmithingMenu`).
//!
//! Template (0), base (1) and addition (2) slots each take only what some smithing recipe
//! has in that position. The result (3) is the first recipe, in recipe name order, that fits
//! all three:
//!
//! - `smithing_transform`: the recipe's item with the base's components (damage, enchantments
//!   and so on) and the recipe's count (`TransmuteRecipe.createWithOriginalComponents`).
//! - `smithing_trim`: one copy of the base with a `minecraft:trim` component made of the
//!   recipe's pattern and the trim material the addition item provides; none when the base
//!   already has exactly that trim or the addition provides no material.
//!
//! Taking the result uses up one item of each input slot. The menu's data slot 0 is the
//! "recipe error" flag: all three inputs are filled but there is no result.

use composter_data::{items, recipes};
use composter_nbt::{Compound, Tag};

use super::Game;
use crate::components;
use crate::extension::ContainerId;
use crate::session::ItemStack;

const RESULT: u8 = 3;
const TRIM: &str = "minecraft:trim";

/// The trim material an addition item provides (`PROVIDES_TRIM_MATERIAL`).
fn trim_material(item: u32) -> Option<&'static str> {
    Some(match items::name(item)? {
        "minecraft:amethyst_shard" => "minecraft:amethyst",
        "minecraft:copper_ingot" => "minecraft:copper",
        "minecraft:diamond" => "minecraft:diamond",
        "minecraft:emerald" => "minecraft:emerald",
        "minecraft:gold_ingot" => "minecraft:gold",
        "minecraft:iron_ingot" => "minecraft:iron",
        "minecraft:lapis_lazuli" => "minecraft:lapis",
        "minecraft:netherite_ingot" => "minecraft:netherite",
        "minecraft:quartz" => "minecraft:quartz",
        "minecraft:redstone" => "minecraft:redstone",
        "minecraft:resin_brick" => "minecraft:resin",
        _ => return None,
    })
}

/// `SmithingMenu` input slots: `mayPlace` (the recipes' property sets).
pub(crate) fn may_place(slot: u8, stack: &ItemStack) -> bool {
    let Ok(item) = u16::try_from(stack.item) else {
        return false;
    };
    recipes::smithing().iter().any(|r| {
        let set = match slot {
            0 => r.template,
            1 => r.base,
            _ => r.addition,
        };
        set.is_some_and(|set| set.binary_search(&item).is_ok())
    })
}

/// `SmithingRecipe.assemble` of the first recipe that matches the three inputs.
pub(crate) fn compute(
    template: Option<&ItemStack>,
    base: Option<&ItemStack>,
    addition: Option<&ItemStack>,
) -> Option<ItemStack> {
    let recipe = recipes::find_smithing(
        template.map(|s| s.item),
        base.map(|s| s.item),
        addition.map(|s| s.item),
    )?;
    let (base, addition) = (base?, addition?);
    match recipe.kind {
        recipes::SmithingKind::Transform { item, count } => {
            let mut out = base.clone();
            out.item = item;
            out.count = count;
            if items::max_damage(item) == 0 {
                out.damage = 0;
            }
            Some(out)
        }
        recipes::SmithingKind::Trim { pattern } => {
            let material = trim_material(addition.item)?;
            let trim = Tag::Compound(
                Compound::new()
                    .with("material", Tag::string(material))
                    .with("pattern", Tag::string(pattern)),
            );
            if components::get(base, TRIM).as_ref() == Some(&trim) {
                return None;
            }
            let mut out = base.clone();
            out.count = 1;
            components::set(&mut out, TRIM, Some(trim));
            Some(out)
        }
    }
}

impl Game {
    pub(super) fn smithing_changed(&mut self, i: usize, id: ContainerId) {
        let Some(slots) = self.container_slots(id) else {
            return;
        };
        let get = |n: usize| slots.get(n).and_then(Option::as_ref);
        let mut result = compute(get(0), get(1), get(2));
        let error = get(0).is_some() && get(1).is_some() && get(2).is_some() && result.is_none();
        if self.listening() {
            // PrepareSmithingEvent: the plugin may replace (or clear) the result.
            let uuid = self.players[i].profile.uuid.to_string();
            let mut stacks = vec![result.clone()];
            self.occur_stacks("prepare_smithing", vec![uuid], &mut Vec::new(), &mut stacks);
            result = stacks.into_iter().next().flatten().and_then(|r| super::inventory::sanitize_stack(&r));
        }
        self.set_container_item(id, RESULT, result);
        self.send_station_data(i, id, i32::from(error));
    }

    /// The result was taken: one item of each input is used up.
    pub(super) fn smithing_taken(&mut self, _i: usize, id: ContainerId) {
        let Some(pos) = self.containers.stations.get(&id).map(|s| s.pos) else {
            return;
        };
        for n in 0..3 {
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
        self.block_sound(pos, "block.smithing_table.use", 1.0, 1.0, None);
    }
}

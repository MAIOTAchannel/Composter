//! Furnace, blast furnace and smoker block entity ticks and shared inventory.

use composter_data::recipes::{CookingRecipe, find_cooking};
use composter_data::{blocks, items};
use composter_world::{BlockEntity, BlockPos, BlockState, Furnace};

use super::Game;
use super::blocks::ContainerFate;
use crate::session::{FurnaceKind, ItemStack, ViewUpdate};

pub(super) fn furnace_kind(name: &str) -> Option<FurnaceKind> {
    match name {
        "minecraft:furnace" => Some(FurnaceKind::Furnace),
        "minecraft:blast_furnace" => Some(FurnaceKind::BlastFurnace),
        "minecraft:smoker" => Some(FurnaceKind::Smoker),
        _ => None,
    }
}

pub(super) fn kind_at(state: BlockState) -> Option<FurnaceKind> {
    furnace_kind(blocks::name(state)?)
}

fn divisor(kind: FurnaceKind) -> u32 {
    match kind {
        FurnaceKind::Furnace => 1,
        _ => 2,
    }
}

fn cook_time(recipe: &CookingRecipe, furnace: &Furnace) -> u32 {
    let speed = f32::from_bits(furnace.speed_multiplier_bits);
    if speed > 0.0 && speed.is_finite() {
        (f32::from(recipe.cooking_time) / speed).ceil().max(1.0) as u32
    } else {
        u32::from(recipe.cooking_time).max(1)
    }
}

fn oven_step(
    furnace: &mut Furnace,
    kind: FurnaceKind,
    pos: BlockPos,
    fire: &mut dyn FnMut(&mut crate::extension::Event),
) {
    furnace.burn = furnace.burn.saturating_sub(1);
    if furnace.burn == 0 && (furnace.items[1].is_none() || furnace.items[0].is_none()) {
        furnace.cook = furnace.cook.saturating_sub(2).min(furnace.cook_total);
        return;
    }
    let recipe = furnace.items[0]
        .as_ref()
        .and_then(|s| find_cooking(kind.recipe_kind(), s.item));
    let Some(recipe) = recipe else {
        furnace.cook = 0;
        return;
    };
    let cooked = ItemStack::new(recipe.result_item, recipe.result_count);
    if furnace.items[2].as_ref().is_some_and(|output| {
        !output.stacks_with(&cooked)
            || u16::from(output.count) + u16::from(cooked.count)
                > u16::from(items::max_stack_size(cooked.item))
    }) {
        furnace.cook = 0;
        return;
    }
    if furnace.burn == 0 {
        let div = divisor(kind);
        furnace.burn = furnace.items[1]
            .as_ref()
            .map_or(0, |s| items::fuel_ticks(s.item) / div);
        if furnace.burn > 0
            && let Some(fuel) = furnace.items[1].clone()
        {
            // `FurnaceBurnEvent`: a plugin may change the burn time or refuse the fuel.
            let mut event = crate::extension::Event::FurnaceBurn {
                pos,
                fuel,
                burn_ticks: furnace.burn,
                cancelled: false,
            };
            fire(&mut event);
            if let crate::extension::Event::FurnaceBurn {
                burn_ticks,
                cancelled,
                ..
            } = event
            {
                furnace.burn = if cancelled { 0 } else { burn_ticks };
            }
        }
        furnace.burn_total = furnace.burn;
        furnace.speed_multiplier_bits = (div as f32).to_bits();
        let next_total = cook_time(recipe, furnace);
        if furnace.cook_total > 0 && furnace.cook < furnace.cook_total {
            furnace.cook =
                (furnace.cook as f32 / furnace.cook_total as f32 * next_total as f32).ceil() as u32;
        }
        furnace.cook_total = next_total;
        if furnace.burn > 0 {
            let lava_bucket = items::id("minecraft:lava_bucket");
            let leave_bucket = furnace.items[1]
                .as_ref()
                .is_some_and(|s| Some(s.item) == lava_bucket);
            consume_one(&mut furnace.items[1]);
            if leave_bucket
                && furnace.items[1].is_none()
                && let Some(bucket) = items::id("minecraft:bucket")
            {
                furnace.items[1] = Some(ItemStack::new(bucket, 1));
            }
        }
    }
    if furnace.burn == 0 {
        furnace.cook = 0;
        return;
    }
    if furnace.cook_total == 0 {
        furnace.cook_total = cook_time(recipe, furnace);
    }
    furnace.cook += 1;
    if furnace.cook >= furnace.cook_total {
        furnace.cook = 0;
        furnace.cook_total = cook_time(recipe, furnace);
        // `FurnaceSmeltEvent`: a plugin may replace the result or stop the smelting.
        let mut event = crate::extension::Event::FurnaceSmelt {
            pos,
            source: furnace.items[0].clone().unwrap_or_else(|| ItemStack::new(0, 0)),
            result: cooked.clone(),
            cancelled: false,
        };
        fire(&mut event);
        let cooked = match event {
            crate::extension::Event::FurnaceSmelt {
                result,
                cancelled: false,
                ..
            } if result.count > 0
                && furnace.items[2].as_ref().is_none_or(|output| {
                    output.stacks_with(&result)
                        && u16::from(output.count) + u16::from(result.count)
                            <= u16::from(items::max_stack_size(result.item))
                }) =>
            {
                result
            }
            _ => return,
        };
        if let Some(output) = furnace.items[2].as_mut() {
            output.count += cooked.count;
        } else {
            furnace.items[2] = Some(cooked);
        }
        *furnace
            .recipes_used
            .entry(recipe.name.to_owned())
            .or_insert(0) += 1;
        let wet_sponge = furnace.items[0]
            .as_ref()
            .is_some_and(|s| Some(s.item) == items::id("minecraft:wet_sponge"));
        let bucket = furnace.items[1]
            .as_ref()
            .is_some_and(|s| Some(s.item) == items::id("minecraft:bucket"));
        if wet_sponge
            && bucket
            && let Some(water) = items::id("minecraft:water_bucket")
        {
            furnace.items[1] = Some(ItemStack::new(water, 1));
        }
        consume_one(&mut furnace.items[0]);
    }
}

fn consume_one(slot: &mut Option<ItemStack>) {
    if let Some(stack) = slot {
        stack.count -= 1;
        if stack.count == 0 {
            *slot = None;
        }
    }
}

impl Game {
    pub(super) fn furnace(&self, pos: BlockPos) -> Option<&Furnace> {
        match self.chunks.get(pos.chunk())?.block_entity(pos)? {
            BlockEntity::Furnace(furnace) => Some(furnace),
            _ => None,
        }
    }

    pub(super) fn furnace_progress(&self, pos: BlockPos) -> Option<ViewUpdate> {
        let furnace = self.furnace(pos)?;
        Some(ViewUpdate::FurnaceProgress {
            burn: furnace.burn,
            burn_total: furnace.burn_total,
            cook: furnace.cook,
            cook_total: furnace.cook_total,
        })
    }

    pub(super) fn furnace_slot_changed(&mut self, pos: BlockPos, reset_cook: bool) {
        let Some(kind) = self.block_at(pos).and_then(kind_at) else {
            return;
        };
        self.chunks.furnaces.insert(pos);
        if !reset_cook {
            return;
        }
        // `FurnaceStartSmeltEvent`: the source changed, so the total cooking time is computed anew and a
        // plugin may change it.
        let start = self.furnace(pos).and_then(|furnace| {
            let source = furnace.items[0].clone()?;
            let recipe = find_cooking(kind.recipe_kind(), source.item)?;
            Some((source, recipe.name, cook_time(recipe, furnace)))
        });
        let announced = start.map(|(source, recipe, total)| {
            let (_, nums, _) = self.block_occurrence(
                "furnace_start_smelt",
                vec![recipe.to_owned()],
                pos,
                &[total as f64],
                vec![Some(source)],
            );
            nums[4].clamp(0.0, f64::from(u16::MAX)) as u32
        });
        if let Some(chunk) = self.chunks.edit(pos.chunk())
            && let Some(BlockEntity::Furnace(furnace)) = chunk.block_entity_mut(pos)
        {
            furnace.cook = 0;
            furnace.cook_total = announced.unwrap_or(0);
        }
    }

    pub(super) fn tick_furnaces(&mut self) {
        let active: Vec<_> = self.chunks.furnaces.iter().copied().collect();
        for pos in active {
            if self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            let Some(kind) = self.block_at(pos).and_then(kind_at) else {
                self.chunks.furnaces.remove(&pos);
                continue;
            };
            let Some(current) = self.furnace(pos).cloned() else {
                self.chunks.furnaces.remove(&pos);
                continue;
            };
            let mut next = current.clone();
            oven_step(&mut next, kind, pos, &mut |event| self.fire(event));
            let changed = next != current;
            let mut slots = 0;
            for (i, (old, new)) in current.items.iter().zip(&next.items).enumerate() {
                if old != new {
                    slots |= 1 << i;
                }
            }
            let lit = next.burn > 0;
            // An idle furnace is woken by its next slot write. A burning furnace
            // continues ticking even while nobody has its window open.
            if !lit && next.cook == 0 {
                self.chunks.furnaces.remove(&pos);
            }
            if changed && let Some(chunk) = self.chunks.edit(pos.chunk()) {
                chunk.set_block_entity(pos, Some(BlockEntity::Furnace(next)));
            }
            if let Some(state) = self.block_at(pos)
                && blocks::properties(state).any(|p| p == ("lit", "true")) != lit
                && let Some(name) = blocks::name(state)
            {
                let properties: Vec<_> = blocks::properties(state)
                    .map(|(key, value)| {
                        (
                            key,
                            if key == "lit" {
                                if lit { "true" } else { "false" }
                            } else {
                                value
                            },
                        )
                    })
                    .collect();
                if let Some(state) = blocks::state_from_properties(name, &properties) {
                    self.apply_block_changes(&[(pos, state)], ContainerFate::Drop);
                }
            }
            if slots != 0 {
                self.notify_circuits(pos);
            }
            if changed
                && let Some(id) = self.containers.by_pos.get(&pos).copied()
                && let Some(progress) = self.furnace_progress(pos)
            {
                for p in &mut self.players {
                    if p.open_container_id() == Some(id) {
                        p.container_dirty |= slots;
                        p.send(progress.clone());
                    }
                }
            }
        }
    }
}

//! Brewing stands (`BrewingStandBlockEntity.serverTick`): blaze powder fuel, the 400 tick brew
//! and every vanilla mix (the recipe table is `composter_data::alchemy`, generated from the
//! `potion_brewing` data).

use composter_data::{alchemy, blocks, items};
use composter_world::{BlockEntity, BlockPos, BrewingStand};

use super::Game;
use super::blocks::ContainerFate;
use crate::potion;
use crate::session::{ItemStack, ViewUpdate};

/// Slot of the ingredient and of the fuel.
pub(super) const INGREDIENT: usize = 3;
pub(super) const FUEL: usize = 4;
/// Brews one blaze powder pays for (`BrewingFuel.uses`).
pub(super) const FUEL_USES: u32 = 20;
/// `BrewingStandBlockEntity.BREW_TIME`.
pub(super) const BREW_TICKS: u32 = 400;

fn short_name(item: u32) -> Option<&'static str> {
    items::name(item).map(|n| n.strip_prefix("minecraft:").unwrap_or(n))
}

/// Whether `item` is the brewing stand's fuel.
pub(crate) fn is_fuel(item: u32) -> bool {
    short_name(item) == Some("blaze_powder")
}

/// Whether `item` is the ingredient of some recipe.
pub(crate) fn is_ingredient(item: u32) -> bool {
    short_name(item).is_some_and(alchemy::is_brewing_reagent)
}

/// Whether `item` may sit in a bottle slot (`PotionBrewing.isPotionInput`).
pub(crate) fn is_bottle(item: u32) -> bool {
    short_name(item).is_some_and(alchemy::is_brewing_input_item)
}

/// The bottle `bottle` becomes when brewed with `reagent`, if there is a recipe.
pub fn brew_result(bottle: &ItemStack, reagent: &ItemStack) -> Option<ItemStack> {
    let item = short_name(bottle.item)?;
    let contents = potion::contents_of(bottle)?;
    let recipe = alchemy::find_brewing(item, contents.potion.as_deref()?, short_name(reagent.item)?)?;
    potion::potion_stack(recipe.output_item, recipe.output_potion, bottle.count)
}

/// `BrewingStandBlockEntity.isBrewable`.
fn brewable(stand: &BrewingStand) -> bool {
    let Some(reagent) = stand.items[INGREDIENT].as_ref() else {
        return false;
    };
    if !is_ingredient(reagent.item) {
        return false;
    }
    stand.items[..3]
        .iter()
        .flatten()
        .any(|bottle| brew_result(bottle, reagent).is_some())
}

/// What one tick of a stand did.
#[derive(Default, PartialEq, Eq)]
pub(super) struct BrewStep {
    pub brewed: bool,
}

/// `BrewingStandBlockEntity.serverTick` without the block state.
pub(super) fn brew_step(
    stand: &mut BrewingStand,
    pos: BlockPos,
    dim: f64,
    fire: &mut dyn FnMut(&mut crate::extension::Event),
) -> BrewStep {
    let at = [dim, f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)];
    let mut step = BrewStep::default();
    if stand.items.len() < 5 {
        stand.items.resize(5, None);
    }
    if stand.fuel == 0
        && let Some(fuel) = stand.items[FUEL].clone().filter(|s| is_fuel(s.item))
    {
        // `BrewingStandFuelEvent`: a plugin may change the power, keep the powder or veto the refuel (which
        // ends the tick).
        let mut nums = at.to_vec();
        nums.extend([f64::from(FUEL_USES), 1.0]);
        let out = super::block_misc::announce(fire, "brewing_fuel", Vec::new(), nums, vec![Some(fuel)]);
        if out.cancelled {
            return step;
        }
        stand.fuel = out.nums[4].clamp(0.0, f64::from(u16::MAX)) as u32;
        stand.total_fuel = FUEL_USES;
        if stand.fuel > 0 && out.nums[5] != 0.0 {
            shrink(&mut stand.items[FUEL]);
        }
    }
    let can_brew = brewable(stand);
    if stand.brew_time > 0 {
        stand.brew_time -= 1;
        if stand.brew_time == 0 && can_brew {
            step.brewed = do_brew(stand, pos, fire);
        } else if !can_brew
            || stand.items[INGREDIENT].as_ref().map(|s| s.item) != stand.ingredient
        {
            stand.brew_time = 0;
        }
    } else if can_brew && stand.fuel > 0 {
        stand.fuel -= 1;
        let speed = f32::from_bits(stand.speed_multiplier_bits);
        let speed = if speed > 0.0 && speed.is_finite() { speed } else { 1.0 };
        stand.brew_time = (BREW_TICKS as f32 / speed).ceil().max(1.0) as u32;
        // `BrewingStartEvent`: a plugin may change the total brewing time.
        let mut nums = at.to_vec();
        nums.push(f64::from(stand.brew_time));
        let out = super::block_misc::announce(
            fire,
            "brewing_start",
            Vec::new(),
            nums,
            vec![stand.items[INGREDIENT].clone()],
        );
        stand.brew_time = out.nums[4].clamp(1.0, f64::from(u16::MAX)) as u32;
        stand.total_brew_time = stand.brew_time;
        stand.ingredient = stand.items[INGREDIENT].as_ref().map(|s| s.item);
    }
    step
}

/// `BrewingStandBlockEntity.doBrew`. Fires [`Event::Brew`] first (`BrewEvent`); false when a
/// plugin cancelled the brew (nothing is consumed).
fn do_brew(
    stand: &mut BrewingStand,
    pos: BlockPos,
    fire: &mut dyn FnMut(&mut crate::extension::Event),
) -> bool {
    let Some(reagent) = stand.items[INGREDIENT].clone() else {
        return false;
    };
    let results: [Option<ItemStack>; 3] = std::array::from_fn(|n| {
        stand.items[n].as_ref().map(|bottle| {
            brew_result(bottle, &reagent).unwrap_or_else(|| bottle.clone())
        })
    });
    let mut event = crate::extension::Event::Brew {
        pos,
        ingredient: reagent,
        fuel: stand.fuel,
        results,
        cancelled: false,
    };
    fire(&mut event);
    let crate::extension::Event::Brew {
        results,
        cancelled: false,
        ..
    } = event
    else {
        return false;
    };
    for (slot, result) in stand.items[..3].iter_mut().zip(results) {
        *slot = result.filter(|r| r.count > 0);
    }
    shrink(&mut stand.items[INGREDIENT]);
    // `getCraftingRemainder` of the ingredient (none of the reagents has one today).
    stand.ingredient = None;
    true
}

fn shrink(slot: &mut Option<ItemStack>) {
    if let Some(stack) = slot {
        stack.count = stack.count.saturating_sub(1);
        if stack.count == 0 {
            *slot = None;
        }
    }
}

/// Whether the stand has anything left to do without outside help.
fn busy(stand: &BrewingStand) -> bool {
    stand.brew_time > 0
        || (stand.fuel == 0 && stand.items[FUEL].as_ref().is_some_and(|s| is_fuel(s.item)))
        || (stand.fuel > 0 && brewable(stand))
}

impl Game {
    pub(super) fn brewing_stand(&self, pos: BlockPos) -> Option<&BrewingStand> {
        match self.chunks.get(pos.chunk())?.block_entity(pos)? {
            BlockEntity::BrewingStand(stand) => Some(stand),
            _ => None,
        }
    }

    /// The stand whose window player `i` has open.
    pub(super) fn open_brewing_stand(&self, i: usize) -> Option<BlockPos> {
        let pos = self.container_pos(self.players[i].open_container_id()?)?;
        self.brewing_stand(pos).map(|_| pos)
    }

    pub(super) fn brewing_progress(&self, pos: BlockPos) -> Option<ViewUpdate> {
        let stand = self.brewing_stand(pos)?;
        Some(ViewUpdate::BrewingProgress {
            brew_time: stand.brew_time,
            total_brew_time: stand.total_brew_time,
            fuel: stand.fuel,
            total_fuel: stand.total_fuel,
        })
    }

    /// A slot of the stand at `pos` changed: it may have something to do.
    pub(super) fn brewing_slot_changed(&mut self, pos: BlockPos) {
        if self.brewing_stand(pos).is_some() {
            self.chunks.brewing_stands.insert(pos);
        }
    }

    pub(super) fn tick_brewing_stands(&mut self) {
        let active: Vec<_> = self.chunks.brewing_stands.iter().copied().collect();
        for pos in active {
            if self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            let Some(current) = self.brewing_stand(pos).cloned() else {
                self.chunks.brewing_stands.remove(&pos);
                continue;
            };
            let mut next = current.clone();
            let dim = self.dim_num();
            let step = brew_step(&mut next, pos, dim, &mut |event| self.fire(event));
            let changed = next != current;
            let mut slots = 0u64;
            for (n, (old, new)) in current.items.iter().zip(&next.items).enumerate() {
                if old != new {
                    slots |= 1 << n;
                }
            }
            let bottles: [bool; 3] = std::array::from_fn(|n| next.items[n].is_some());
            if !busy(&next) {
                self.chunks.brewing_stands.remove(&pos);
            }
            if changed && let Some(chunk) = self.chunks.edit(pos.chunk()) {
                chunk.set_block_entity(pos, Some(BlockEntity::BrewingStand(next)));
            }
            self.update_bottle_states(pos, bottles);
            if step.brewed {
                let at = crate::session::Position {
                    x: f64::from(pos.x) + 0.5,
                    y: f64::from(pos.y) + 0.5,
                    z: f64::from(pos.z) + 0.5,
                };
                self.emit_sound("minecraft:block.brewing_stand.brew", at, 1.0, 1.0);
            }
            if slots != 0 {
                self.notify_circuits(pos);
            }
            if changed
                && let Some(id) = self.containers.by_pos.get(&pos).copied()
                && let Some(progress) = self.brewing_progress(pos)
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

    /// The `has_bottle_0..2` properties follow the bottle slots.
    fn update_bottle_states(&mut self, pos: BlockPos, bottles: [bool; 3]) {
        let Some(state) = self.block_at(pos) else {
            return;
        };
        if blocks::name(state) != Some("minecraft:brewing_stand") {
            return;
        }
        let properties: Vec<_> = blocks::properties(state)
            .map(|(key, value)| {
                let n = match key {
                    "has_bottle_0" => Some(0),
                    "has_bottle_1" => Some(1),
                    "has_bottle_2" => Some(2),
                    _ => None,
                };
                match n {
                    Some(n) => (key, if bottles[n] { "true" } else { "false" }),
                    None => (key, value),
                }
            })
            .collect();
        if properties.iter().zip(blocks::properties(state)).all(|(a, b)| *a == b) {
            return;
        }
        if let Some(next) = blocks::state_from_properties("minecraft:brewing_stand", &properties) {
            self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
        }
    }
}

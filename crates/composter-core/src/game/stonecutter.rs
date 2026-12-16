//! The stonecutter (`StonecutterMenu`).
//!
//! The input slot (0) takes anything. The recipes offered are those of `data/recipe` of type
//! `stonecutting` that take the item in it, in recipe name order (the order the client lists
//! them: `SelectableRecipe.SingleInputSet.selectByInput`). Picking one is
//! [`ClientAction::MenuButton`](crate::session::ClientAction::MenuButton) with its index;
//! that fills the result slot (1). The recipe list and the picked index are reset only when
//! the *kind* of item in the input slot changes (`slotsChanged`), so taking one result
//! keeps the pick while input is left. Taking the result uses up one input item.

use composter_data::recipes;

use super::Game;
use crate::extension::ContainerId;
use crate::session::ItemStack;

const INPUT: u8 = 0;
const RESULT: u8 = 1;

/// The result of the recipe at `index` for `input` (`StonecutterRecipe.assemble`).
pub(crate) fn result_for(input: u32, index: usize) -> Option<ItemStack> {
    let recipe = recipes::stonecutting_for(input).into_iter().nth(index)?;
    Some(ItemStack::new(recipe.result_item, recipe.result_count))
}

impl Game {
    /// A UI selection never takes the output or spends the input.
    pub(super) fn preview_stonecutter(
        &mut self,
        i: usize,
        id: ContainerId,
        expected: u32,
        index: Option<usize>,
    ) {
        let p = &self.players[i];
        if p.profile.edition != crate::session::Edition::Bedrock
            || p.closing
            || p.dead
            || self.open_station_id(i) != Some((id, super::stations::StationKind::Stonecutter))
            || self.stonecutter_input(id).map(|s| s.item) != Some(expected)
        {
            return;
        }
        if let Some(index) = index {
            self.stonecutter_button(i, id, index);
        } else if let Some(station) = self.containers.stations.get_mut(&id)
            && station.button != -1
        {
            station.button = -1;
            self.set_container_item(id, RESULT, None);
            self.send_station_data(i, id, -1);
        }
    }

    fn stonecutter_input(&self, id: ContainerId) -> Option<ItemStack> {
        self.container_slots(id)?.get(usize::from(INPUT))?.clone()
    }

    /// `StonecutterMenu.slotsChanged`: a new kind of input item clears the pick.
    pub(super) fn stonecutter_changed(&mut self, i: usize, id: ContainerId) {
        let item = self.stonecutter_input(id).map(|s| s.item);
        let Some(station) = self.containers.stations.get_mut(&id) else {
            return;
        };
        if station.input_item != item || station.data_sent.is_none() {
            station.input_item = item;
            station.button = -1;
            self.set_container_item(id, RESULT, None);
            self.send_station_data(i, id, -1);
        }
    }

    /// `StonecutterMenu.clickMenuButton`: recipe `index` was picked.
    pub(super) fn stonecutter_button(&mut self, i: usize, id: ContainerId, index: usize) {
        let Some(input) = self.stonecutter_input(id) else {
            return;
        };
        let Some(station) = self.containers.stations.get_mut(&id) else {
            return;
        };
        let Ok(button) = i32::try_from(index) else {
            return;
        };
        if station.button == button {
            return;
        }
        let Some(result) = result_for(input.item, index) else {
            return;
        };
        station.button = button;
        self.set_container_item(id, RESULT, Some(result));
        self.send_station_data(i, id, button);
    }

    /// The result was taken: one input item is used up, and the pick is kept while input
    /// is left (`StonecutterMenu` result slot `onTake`).
    pub(super) fn stonecutter_taken(&mut self, i: usize, id: ContainerId) {
        let Some(mut input) = self.stonecutter_input(id) else {
            return;
        };
        let (pos, button) = match self.containers.stations.get(&id) {
            Some(station) => (station.pos, station.button),
            None => return,
        };
        self.block_sound(pos, "ui.stonecutter.take_result", 1.0, 1.0, None);
        input.count -= 1;
        if input.count == 0 {
            self.set_container_item(id, INPUT, None);
            return;
        }
        let item = input.item;
        self.set_container_item(id, INPUT, Some(input));
        let result = usize::try_from(button)
            .ok()
            .and_then(|n| result_for(item, n));
        self.set_container_item(id, RESULT, result);
        let _ = i;
    }
}

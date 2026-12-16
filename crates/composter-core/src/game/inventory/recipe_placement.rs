//! Java recipe-book placement fills the input grid; it does NOT craft the result.
//! Work on a private copy so an obstructed grid never loses or duplicates inputs.
use super::*;

type Grid = [Option<ItemStack>; TABLE_CRAFT_SLOTS as usize];

/// A cell can take a stack from any matching ingredient group. Use augmenting paths
/// instead of greedy selection so an overlapping tag cannot steal a required item.
fn assign(
    cell: usize,
    choices: &[Vec<usize>],
    used: &mut [Option<usize>],
    visited: &mut [bool],
) -> bool {
    for &slot in &choices[cell] {
        if std::mem::replace(&mut visited[slot], true) {
            continue;
        }
        if used[slot].is_none_or(|other| assign(other, choices, used, visited)) {
            used[slot] = Some(cell);
            return true;
        }
    }
    false
}

fn usable(s: &ItemStack) -> bool {
    s.damage == 0
        && s.meta
            .as_ref()
            .is_none_or(|m| m.custom_name.is_none() && m.enchantments.is_empty())
}

/// Choose stacks with identical components within each cell. A tag may resolve to
/// different item types in different cells, never within a single stack.
fn layout(
    recipe: &recipes::Recipe,
    width: usize,
    inventory: &[Option<ItemStack>],
    amount: u8,
) -> Option<Grid> {
    let mut groups: Vec<(&ItemStack, usize)> = Vec::new();
    for s in inventory.iter().flatten().filter(|s| usable(s)) {
        if let Some((_, total)) = groups.iter_mut().find(|(a, _)| a.stacks_with(s)) {
            *total += usize::from(s.count);
        } else {
            groups.push((s, usize::from(s.count)));
        }
    }
    let mut slots = Vec::new();
    for (s, total) in groups {
        if amount <= max_stack_size(s.item) {
            slots.extend(std::iter::repeat_n(
                s,
                (total / usize::from(amount)).min(width * width),
            ));
        }
    }
    let shaped = recipe.kind == recipes::RecipeKind::Shaped;
    let w = if shaped {
        usize::from(recipe.width)
    } else {
        width
    };
    let h = if shaped {
        usize::from(recipe.height)
    } else {
        width
    };
    if w == 0 || h == 0 || w > width || h > width || recipe.ingredients.len() > w * h {
        return None;
    }
    let mut targets = Vec::new();
    let mut choices: Vec<Vec<usize>> = Vec::new();
    for (at, set) in recipe.ingredients.iter().enumerate() {
        let Some(set) = set else { continue };
        let x = at % w + (width - w) / 2;
        let y = at / w + (width - h) / 2;
        targets.push(y * width + x);
        choices.push(
            slots
                .iter()
                .enumerate()
                .filter_map(|(n, s)| {
                    let id = u16::try_from(s.item).ok()?;
                    set.binary_search(&id).ok().map(|_| n)
                })
                .collect(),
        );
    }
    if targets.is_empty() {
        return None;
    }
    let mut used = vec![None; slots.len()];
    for cell in 0..targets.len() {
        if !assign(cell, &choices, &mut used, &mut vec![false; slots.len()]) {
            return None;
        }
    }
    let mut grid = Grid::default();
    for (n, cell) in used.into_iter().enumerate() {
        if let Some(cell) = cell {
            grid[targets[cell]] = Some(ItemStack {
                count: amount,
                ..slots[n].clone()
            });
        }
    }
    Some(grid)
}

impl Game {
    pub(in crate::game) fn place_book_recipe(&mut self, i: usize, name: String, shift: bool) {
        if !self.may_use_inventory(i) || !self.players[i].recipe_book.known.contains(&name) {
            return;
        }
        let p = &self.players[i];
        if !matches!(p.window, None | Some(Window::CraftingTable { .. })) {
            // Smelting uses a different container, never modify a hidden crafting grid.
            if self.open_furnace(i).is_some() {
                self.players[i].send(ViewUpdate::PlaceGhostRecipe(name));
            }
            return;
        }
        let Some(recipe) = recipes::by_name(&name) else {
            self.players[i].send(ViewUpdate::PlaceGhostRecipe(name));
            return;
        };
        let width = p.grid_width();
        let grid = &p.craft[..width * width];
        let current: Vec<_> = grid.iter().map(|s| s.as_ref().map(|s| s.item)).collect();
        let matches = recipes::matches_grid(recipe, &current, width, width);
        let mut inventory = p.inventory[..usize::from(MAIN_INVENTORY_SLOTS)].to_vec();
        for item in grid.iter().flatten() {
            if add_to_array(&mut inventory, item.clone()) != 0 {
                return;
            }
        }
        let mut lo = 0u8;
        let mut hi = inventory
            .iter()
            .flatten()
            .map(|s| max_stack_size(s.item))
            .max()
            .unwrap_or(0);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if layout(recipe, width, &inventory, mid).is_some() {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let ghost = lo == 0;
        let placed = if ghost {
            Grid::default()
        } else {
            if matches
                && grid
                    .iter()
                    .flatten()
                    .any(|s| s.count >= lo || s.count >= max_stack_size(s.item))
            {
                return;
            }
            let amount = if shift {
                lo
            } else if matches {
                grid.iter().flatten().map(|s| s.count).min().unwrap_or(0) + 1
            } else {
                1
            };
            let Some(placed) = layout(recipe, width, &inventory, amount) else {
                return;
            };
            for input in placed.iter().flatten() {
                let mut need = input.count;
                for cell in &mut inventory {
                    if let Some(s) = cell
                        && s.stacks_with(input)
                    {
                        let n = need.min(s.count);
                        need -= n;
                        s.count -= n;
                        if s.count == 0 {
                            *cell = None;
                        }
                        if need == 0 {
                            break;
                        }
                    }
                }
                if need != 0 {
                    return;
                }
            }
            placed
        };
        let p = &mut self.players[i];
        for (n, value) in inventory.into_iter().enumerate() {
            p.put_slot(Slot::Inventory(n as u8), value);
        }
        for (n, value) in placed.into_iter().take(width * width).enumerate() {
            p.put_slot(Slot::Craft(n as u8), value);
        }
        self.flush_slots(i);
        if ghost {
            self.players[i].send(ViewUpdate::PlaceGhostRecipe(name));
        }
    }
}

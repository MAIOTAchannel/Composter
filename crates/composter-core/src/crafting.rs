//! Validates client-selected recipe ingredients and destinations against the current inventory.
use std::collections::{BTreeMap, VecDeque};

use composter_data::{items, recipes};

use crate::session::{ItemStack, MAIN_INVENTORY_SLOTS, Slot};

/// The result stacks of recipes added at run time whose result has item data (a name, lore, enchantments...)
/// that the recipe tables do not carry; keyed by recipe name.
static RESULTS: std::sync::RwLock<BTreeMap<String, ItemStack>> = std::sync::RwLock::new(BTreeMap::new());

/// Remembers the full result stack of a recipe added at run time.
pub fn set_recipe_result(name: &str, stack: ItemStack) {
    RESULTS.write().unwrap_or_else(|e| e.into_inner()).insert(name.to_owned(), stack);
}

/// Forgets the result stack of a recipe (`None` forgets all of them).
pub fn forget_recipe_result(name: Option<&str>) {
    let mut results = RESULTS.write().unwrap_or_else(|e| e.into_inner());
    match name {
        Some(name) => {
            results.remove(name);
        }
        None => results.clear(),
    }
}

/// What a craft of `recipe` produces: the stack the plugin gave when it has item data, else the plain result.
pub fn crafted_stack_of(recipe: &recipes::Recipe) -> ItemStack {
    if let Some(stack) = RESULTS.read().unwrap_or_else(|e| e.into_inner()).get(recipe.name) {
        return stack.clone();
    }
    ItemStack::new(recipe.result_item, recipe.result_count)
}

/// [`crafted_stack_of`] for a match of the recipe tables.
pub fn crafted_stack(found: &recipes::CraftResult) -> ItemStack {
    recipes::get(found.recipe)
        .map(crafted_stack_of)
        .unwrap_or_else(|| ItemStack::new(found.item, found.count))
}

#[derive(Clone, Debug, PartialEq)]
pub struct CraftSlot {
    pub slot: Slot,
    pub count: u8,
    /// Content of this slot when the client selected it.
    pub before: Option<ItemStack>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CraftRequest {
    pub recipe: u32,
    pub times: u8,
    pub automatic: bool,
    pub grid_width: u8,
    pub inputs: Vec<CraftSlot>,
    pub outputs: Vec<CraftSlot>,
}

pub struct CraftPlan {
    pub slots: BTreeMap<Slot, Option<ItemStack>>,
    pub remainders: Vec<ItemStack>,
}

impl CraftRequest {
    /// Manual recipes must match the actual grid. Recipe-book crafts can draw the selected
    /// quantities from several stacks, but must satisfy every ingredient once per craft.
    pub fn plan(
        &self,
        width: usize,
        read: impl Fn(Slot) -> Option<ItemStack>,
    ) -> Option<CraftPlan> {
        let recipe = recipes::get(self.recipe)?;
        if usize::from(self.grid_width) != width
            || !matches!(width, 2 | 3)
            || self.times == 0
            || self.inputs.is_empty()
            || self.inputs.len() > 45
            || self.outputs.is_empty()
            || self.outputs.len() > 37
        {
            return None;
        }
        let ingredients: Vec<_> = recipe.ingredients.iter().flatten().copied().collect();
        if usize::from(recipe.width) > width
            || usize::from(recipe.height) > width
            || ingredients.len() > width * width
        {
            return None;
        }
        let mut slots = BTreeMap::new();
        let mut counts = BTreeMap::<u16, u16>::new();
        let mut remainders = Vec::new();
        if !self.automatic {
            let grid: Vec<_> = (0..width * width)
                .map(|i| read(Slot::Craft(i as u8)).map(|s| s.item))
                .collect();
            if !recipes::matches_grid(recipe, &grid, width, width) {
                return None;
            }
        }
        for input in &self.inputs {
            let allowed = match input.slot {
                Slot::Craft(s) => usize::from(s) < width * width,
                Slot::Inventory(s) => self.automatic && s < MAIN_INVENTORY_SLOTS,
                _ => false,
            };
            if !allowed
                || input.count == 0
                || slots.contains_key(&input.slot)
                || read(input.slot) != input.before
            {
                return None;
            }
            let mut stack = input.before.clone()?;
            if !self.automatic && input.count != self.times {
                return None;
            }
            stack.count = stack.count.checked_sub(input.count)?;
            slots.insert(input.slot, (stack.count > 0).then(|| stack.clone()));
            *counts.entry(u16::try_from(stack.item).ok()?).or_default() += u16::from(input.count);
            if let Some(id) = items::use_remainder(stack.item) {
                remainders.push(ItemStack::new(id, input.count));
            }
        }
        let crafts = u16::from(self.times);
        if counts.values().copied().sum::<u16>()
            != crafts * u16::try_from(ingredients.len()).ok()?
        {
            return None;
        }
        if self.automatic {
            allocate(&ingredients, &counts, crafts)?;
        }
        let output = crafted_stack_of(recipe);
        let mut total = 0u16;
        for dest in &self.outputs {
            if !(dest.slot == Slot::Cursor
                || matches!(dest.slot,Slot::Inventory(s) if s<MAIN_INVENTORY_SLOTS))
                || dest.count == 0
                || read(dest.slot) != dest.before
            {
                return None;
            }
            let cell = slots
                .entry(dest.slot)
                .or_insert_with(|| dest.before.clone());
            let count = match cell {
                Some(s) if s.stacks_with(&output) => s.count.checked_add(dest.count)?,
                Some(_) => return None,
                None => dest.count,
            };
            if count > items::max_stack_size(output.item) {
                return None;
            }
            *cell = Some(ItemStack { count, ..output.clone() });
            total += u16::from(dest.count);
        }
        (total == crafts * u16::from(recipe.result_count))
            .then_some(CraftPlan { slots, remainders })
    }
}

/// Some clients omit the informational consume entries. Pick the required materials from
/// the visible grid first, then the player's storage for recipe-book requests.
pub fn choose_inputs(
    recipe: &recipes::Recipe,
    times: u8,
    width: u8,
    automatic: bool,
    read: impl Fn(Slot) -> Option<ItemStack>,
) -> Option<Vec<CraftSlot>> {
    if !matches!(width, 2 | 3) || times == 0 {
        return None;
    }
    if automatic {
        let cells: Vec<_> = recipe.ingredients.iter().flatten().copied().collect();
        return select_auto_inputs(&cells, &[], times, width, Vec::new(), read);
    }
    Some(
        (0..width * width)
            .map(Slot::Craft)
            .filter_map(|slot| {
                let stack = read(slot)?;
                Some(CraftSlot {
                    slot,
                    before: Some(stack),
                    count: times,
                })
            })
            .collect(),
    )
}

/// Constrain automatic selection to the displayed variant AND the client's
/// material choices. Explicit Consume entries must be used in full, not
/// silently replaced with a different valid subset of the inventory.
pub fn select_auto_inputs(
    cells: &[&[u16]],
    requested: &[(&[u16], u16)],
    times: u8,
    width: u8,
    mut inputs: Vec<CraftSlot>,
    read: impl Fn(Slot) -> Option<ItemStack>,
) -> Option<Vec<CraftSlot>> {
    if !matches!(width, 2 | 3)
        || times == 0
        || cells.is_empty()
        || cells.len() > usize::from(width * width)
        || requested.len() > 64
        || inputs.len() > 45
    {
        return None;
    }
    let exact = !inputs.is_empty();
    if !exact {
        let grid = (0..width * width).map(Slot::Craft);
        let storage = (0..MAIN_INVENTORY_SLOTS).map(Slot::Inventory);
        for slot in grid.chain(storage) {
            if let Some(stack) = read(slot) {
                inputs.push(CraftSlot {
                    slot,
                    count: stack.count,
                    before: Some(stack),
                });
            }
        }
    }
    let mut counts = BTreeMap::<u16, u16>::new();
    for entry in &inputs {
        let stack = entry.before.as_ref()?;
        if entry.count == 0 || entry.count > stack.count {
            return None;
        }
        *counts.entry(u16::try_from(stack.item).ok()?).or_default() += u16::from(entry.count);
    }
    if exact && counts.values().sum::<u16>() != u16::from(times) * cells.len() as u16 {
        return None;
    }
    let mut used = allocate_selected(cells, &counts, u16::from(times), requested)?;
    inputs.retain_mut(|entry| {
        let id = entry.before.as_ref().unwrap().item as u16;
        let left = used.get_mut(&id).unwrap();
        let count = u16::from(entry.count).min(*left);
        *left -= count;
        entry.count = count as u8;
        count > 0
    });
    Some(inputs)
}

/// Bipartite flow between item quantities and recipe ingredients. A stack may match several
/// overlapping tags, so a greedy assignment can incorrectly reject a valid recipe.
fn allocate(
    ingredients: &[&[u16]],
    items: &BTreeMap<u16, u16>,
    crafts: u16,
) -> Option<BTreeMap<u16, u16>> {
    allocate_selected(ingredients, items, crafts, &[])
}

/// With requested materials, the flow is:
/// source -> request descriptors -> available stack quantities -> displayed
/// recipe cells -> sink. Splitting each item node enforces one shared stock
/// limit, even when several tags and explicit choices match the same item.
fn allocate_selected(
    ingredients: &[&[u16]],
    items: &BTreeMap<u16, u16>,
    crafts: u16,
    requested: &[(&[u16], u16)],
) -> Option<BTreeMap<u16, u16>> {
    let required = crafts * ingredients.len() as u16;
    if !requested.is_empty()
        && requested
            .iter()
            .try_fold(0u16, |n, (_, count)| n.checked_add(*count))?
            != required
    {
        return None;
    }
    let first_stock = 1 + requested.len();
    let first_item = first_stock + if requested.is_empty() { 0 } else { items.len() };
    let source = |n: usize| {
        if requested.is_empty() {
            0
        } else {
            first_stock + n
        }
    };
    let first_ingredient = first_item + items.len();
    let sink = first_ingredient + ingredients.len();
    let mut capacity = vec![vec![0u16; sink + 1]; sink + 1];
    for (i, &(set, demand)) in requested.iter().enumerate() {
        capacity[0][1 + i] = demand;
        for (n, &item) in items.keys().enumerate() {
            if set.binary_search(&item).is_ok() {
                capacity[1 + i][source(n)] = demand;
            }
        }
    }
    for (n, (&item, &count)) in items.iter().enumerate() {
        let node = first_item + n;
        capacity[source(n)][node] = count;
        for (i, set) in ingredients.iter().enumerate() {
            if set.binary_search(&item).is_ok() {
                capacity[node][first_ingredient + i] = count
            }
        }
    }
    for row in &mut capacity[first_ingredient..sink] {
        row[sink] = crafts
    }
    let mut remaining = required;
    while remaining > 0 {
        let mut previous = vec![usize::MAX; sink + 1];
        previous[0] = 0;
        let mut queue = VecDeque::from([0]);
        while let Some(from) = queue.pop_front() {
            for (to, &room) in capacity[from].iter().enumerate() {
                if room > 0 && previous[to] == usize::MAX {
                    previous[to] = from;
                    queue.push_back(to);
                }
            }
            if previous[sink] != usize::MAX {
                break;
            }
        }
        if previous[sink] == usize::MAX {
            return None;
        }
        let mut amount = remaining;
        let mut to = sink;
        while to != 0 {
            let from = previous[to];
            amount = amount.min(capacity[from][to]);
            to = from;
        }
        to = sink;
        while to != 0 {
            let from = previous[to];
            capacity[from][to] -= amount;
            capacity[to][from] += amount;
            to = from;
        }
        remaining -= amount;
    }
    Some(
        items
            .iter()
            .enumerate()
            .map(|(i, (&id, &count))| (id, count - capacity[source(i)][first_item + i]))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(name: &str) -> &'static recipes::Recipe {
        recipes::by_name(&format!("minecraft:{name}")).unwrap()
    }

    fn item(name: &str, count: u8) -> ItemStack {
        ItemStack::new(items::id(&format!("minecraft:{name}")).unwrap(), count)
    }

    #[test]
    fn requested_materials_and_displayed_cells_share_one_stock_limit() {
        let cells: &[&[u16]] = &[&[1, 2], &[1, 3]];
        let stock = BTreeMap::from([(1, 2), (2, 3), (3, 4)]);
        let selected = allocate_selected(cells, &stock, 2, &[(&[1, 2], 2), (&[1], 2)]);
        // The broad demand must give up both 1s to the exact demand;
        // variant cell two admits no 2, despite the remaining supply.
        assert_eq!(selected, Some(BTreeMap::from([(1, 2), (2, 2), (3, 0)])));
        for demands in [
            vec![(&[1u16][..], 2), (&[1][..], 2)], // same two items counted twice
            vec![(&[2][..], 3), (&[3][..], 1)],    // no suitable second cell
            vec![(&[1, 2, 3][..], 3)],             // incomplete batch
            vec![(&[1][..], u16::MAX), (&[2][..], 5)],
        ] {
            assert_eq!(allocate_selected(cells, &stock, 2, &demands), None);
        }
    }

    #[test]
    fn recipe_book_allocates_overlapping_tags_and_split_stacks() {
        // The broad ingredient has to relinquish item 1 to satisfy the narrow ingredient.
        assert_eq!(
            allocate(&[&[1, 2], &[1]], &BTreeMap::from([(1, 3), (2, 3)]), 3),
            Some(BTreeMap::from([(1, 3), (2, 3)]))
        );
        let recipe = recipe("crafting_table");
        let slots = BTreeMap::from([
            (Slot::Craft(0), item("oak_planks", 1)),
            (Slot::Inventory(0), item("birch_planks", 7)),
            (Slot::Inventory(1), item("cobblestone", 64)),
        ]);
        let read = |s| slots.get(&s).cloned();
        let mut request = CraftRequest {
            recipe: recipe.id,
            times: 2,
            automatic: true,
            grid_width: 2,
            inputs: choose_inputs(recipe, 2, 2, true, read).unwrap(),
            outputs: vec![CraftSlot {
                slot: Slot::Inventory(0),
                count: 2,
                before: read(Slot::Inventory(0)),
            }],
        };
        let plan = request.plan(2, read).unwrap();
        assert_eq!(plan.slots[&Slot::Craft(0)], None);
        assert_eq!(
            plan.slots[&Slot::Inventory(0)],
            Some(item("crafting_table", 2))
        );
        assert!(!plan.slots.contains_key(&Slot::Inventory(1)));
        assert!(request.plan(3, read).is_none());
        request.inputs[0].count = 0;
        assert!(request.plan(2, read).is_none());
    }

    #[test]
    fn manual_crafting_checks_shape_contents_and_capacity() {
        let recipe = recipe("stick");
        let cells = BTreeMap::from([
            (Slot::Craft(1), item("oak_planks", 4)),
            (Slot::Craft(3), item("birch_planks", 2)),
            (Slot::Cursor, item("stick", 56)),
        ]);
        let read = |s| cells.get(&s).cloned();
        let mut request = CraftRequest {
            recipe: recipe.id,
            times: 2,
            automatic: false,
            grid_width: 2,
            inputs: choose_inputs(recipe, 2, 2, false, read).unwrap(),
            outputs: vec![CraftSlot {
                slot: Slot::Cursor,
                count: 8,
                before: read(Slot::Cursor),
            }],
        };
        let plan = request.plan(2, read).unwrap();
        assert_eq!(plan.slots[&Slot::Cursor], Some(item("stick", 64)));
        assert_eq!(plan.slots[&Slot::Craft(1)], Some(item("oak_planks", 2)));
        assert_eq!(plan.slots[&Slot::Craft(3)], None);
        request.outputs[0].count = 9;
        assert!(request.plan(2, read).is_none());
        request.outputs[0].count = 8;
        assert!(
            request
                .plan(2, |s| if s == Slot::Craft(0) {
                    Some(item("stick", 1))
                } else {
                    read(s)
                })
                .is_none()
        );
        assert!(
            request
                .plan(2, |s| if s == Slot::Craft(1) {
                    Some(item("oak_planks", 3))
                } else {
                    read(s)
                })
                .is_none()
        );
    }

    #[test]
    fn cake_requires_table_and_returns_three_buckets() {
        let recipe = recipe("cake");
        let storage = [
            "milk_bucket",
            "milk_bucket",
            "milk_bucket",
            "sugar",
            "egg",
            "sugar",
            "wheat",
            "wheat",
            "wheat",
        ];
        let read = |s| match s {
            Slot::Inventory(i) => storage.get(usize::from(i)).map(|name| item(name, 1)),
            _ => None,
        };
        let mut request = CraftRequest {
            recipe: recipe.id,
            times: 1,
            automatic: true,
            grid_width: 2,
            inputs: choose_inputs(recipe, 1, 3, true, read).unwrap(),
            outputs: vec![CraftSlot {
                slot: Slot::Cursor,
                count: 1,
                before: None,
            }],
        };
        assert!(request.plan(2, read).is_none());
        request.grid_width = 3;
        let plan = request.plan(3, read).unwrap();
        assert_eq!(plan.slots[&Slot::Cursor], Some(item("cake", 1)));
        assert_eq!(plan.remainders, vec![item("bucket", 1); 3]);
    }
}

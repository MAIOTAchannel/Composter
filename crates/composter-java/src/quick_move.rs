//! Shift-click (`ContainerInput.QUICK_MOVE`) of the Java menus: a port of `quickMoveStack` of
//! every vanilla menu and of `AbstractContainerMenu.moveItemStackTo`, run on a copy of the menu's
//! slots. The result is the list of moves the core applies.

use composter_core::session::{ClientAction, ContainerKind, ItemStack, Slot, TradeOffer};
use composter_data::items::{self, EquipSlot};

/// One slot of the menu in wire order.
#[derive(Clone)]
pub(crate) struct Cell {
    pub slot: Option<Slot>,
    pub item: Option<ItemStack>,
}

/// Where a `quickMoveStack` call tries to put the stack, in order, until one moves something.
enum Try {
    /// `moveItemStackTo(stack, start, end, backwards)`
    Range(usize, usize, bool),
    /// The enchanting table's single item.
    Single(usize),
}

struct Menu<'a> {
    kind: Option<ContainerKind>,
    /// Slots before the 36 player slots (the whole menu head for the inventory menu).
    top: usize,
    cells: &'a mut Vec<Cell>,
    moves: Vec<ClientAction>,
    /// The offers of an open merchant window (their uses are counted as the takes are foreseen).
    trades: Vec<TradeOffer>,
}

/// `MerchantOffer.satisfiedBy(a, b)`.
fn pays(a: &Option<ItemStack>, b: &Option<ItemStack>, offer: &TradeOffer) -> bool {
    let has = |slot: &Option<ItemStack>, cost: &ItemStack| {
        slot.as_ref().is_some_and(|s| s.item == cost.item && s.count >= cost.count)
    };
    has(a, &offer.cost_a)
        && match &offer.cost_b {
            None => b.is_none(),
            Some(cost) => has(b, cost),
        }
}

fn max_stack(item: u32) -> u8 {
    items::max_stack_size(item)
}

impl Menu<'_> {
    fn count(&self, idx: usize) -> u8 {
        self.cells[idx].item.as_ref().map_or(0, |s| s.count)
    }

    /// `Slot.mayPlace`
    fn may_place(&self, idx: usize, stack: &ItemStack) -> bool {
        let top = self.top;
        match self.kind {
            None => match idx {
                0 => false,
                5..=8 => {
                    let want = match idx {
                        5 => EquipSlot::Head,
                        6 => EquipSlot::Chest,
                        7 => EquipSlot::Legs,
                        _ => EquipSlot::Feet,
                    };
                    items::equipment_slot(stack.item) == Some(want)
                }
                _ => true,
            },
            Some(kind) => {
                if idx >= top {
                    return idx < top + 36;
                }
                match kind {
                    ContainerKind::CraftingTable => idx != 0,
                    ContainerKind::ShulkerBox { .. } => !items::is_shulker_box(stack.item),
                    ContainerKind::Furnace(_) => match idx {
                        0 => true,
                        1 => {
                            items::fuel_ticks(stack.item) > 0
                                || Some(stack.item) == items::id("minecraft:bucket")
                        }
                        _ => false,
                    },
                    ContainerKind::BrewingStand => {
                        composter_core::station_rules::brewing_accepts(idx as u8, stack.item)
                    }
                    ContainerKind::Generic { .. }
                    | ContainerKind::Hopper
                    | ContainerKind::Dropper
                    | ContainerKind::Dispenser => true,
                    ContainerKind::Crafter => idx < 9,
                    ContainerKind::Mount { .. } => {
                        composter_core::station_rules::accepts(kind, idx as u8, stack)
                    }
                    _ => composter_core::station_rules::accepts(kind, idx as u8, stack),
                }
            }
        }
    }

    /// A result slot taken from is made again by the stations that keep their inputs
    /// (`slotsChanged` after `onTake`: every input loses one, the recipe still matches while all
    /// are left).
    fn replenish_result(&mut self, from: usize, stack: &ItemStack) -> bool {
        if self.kind == Some(ContainerKind::Merchant) && from == 2 {
            return self.merchant_replenish(stack);
        }
        let inputs: &[usize] = match self.kind {
            Some(ContainerKind::Stonecutter) if from == 1 => &[0],
            Some(ContainerKind::Loom) if from == 3 => &[0, 1],
            Some(ContainerKind::Cartography) if from == 2 => &[0, 1],
            Some(ContainerKind::Smithing) if from == 3 => &[0, 1, 2],
            _ => return false,
        };
        if self.cells[from].item.is_some() {
            return false;
        }
        let mut left = true;
        for &n in inputs {
            match self.cells[n].item.as_mut() {
                Some(s) if s.count > 1 => s.count -= 1,
                _ => {
                    self.cells[n].item = None;
                    left = false;
                }
            }
        }
        if left {
            self.cells[from].item = Some(stack.clone());
        }
        left
    }

    /// A trade result taken: the payments are used up, the trade counts, and the result comes back
    /// while the payments still cover the offer and it is not sold out (`MerchantResultSlot.onTake`).
    fn merchant_replenish(&mut self, stack: &ItemStack) -> bool {
        if self.cells[2].item.is_some() {
            return false;
        }
        let Some(n) = self
            .trades
            .iter()
            .position(|o| o.result.item == stack.item && o.result.count == stack.count)
        else {
            return false;
        };
        let offer = self.trades[n].clone();
        let (first, second) = (self.cells[0].item.clone(), self.cells[1].item.clone());
        let order = if pays(&first, &second, &offer) {
            [0, 1]
        } else if pays(&second, &first, &offer) {
            [1, 0]
        } else {
            return false;
        };
        let pay = |cell: &mut Cell, count: u8| {
            if let Some(s) = cell.item.as_mut() {
                s.count -= count.min(s.count);
                if s.count == 0 {
                    cell.item = None;
                }
            }
        };
        pay(&mut self.cells[order[0]], offer.cost_a.count);
        if let Some(cost) = &offer.cost_b {
            pay(&mut self.cells[order[1]], cost.count);
        }
        self.trades[n].uses += 1;
        let (first, second) = (self.cells[0].item.clone(), self.cells[1].item.clone());
        let again = self.trades[n].uses < offer.max_uses
            && (pays(&first, &second, &offer) || pays(&second, &first, &offer));
        if again {
            self.cells[2].item = Some(stack.clone());
        }
        again
    }

    /// `Slot.getMaxStackSize(stack)`
    fn limit(&self, idx: usize, item: u32) -> u8 {
        let cap = match self.kind {
            None if (5..=8).contains(&idx) => 1,
            Some(ContainerKind::BrewingStand) if idx < 3 => 1,
            Some(ContainerKind::Beacon | ContainerKind::Enchanting) if idx == 0 => 1,
            Some(ContainerKind::Mount { .. }) if idx < 2 => 1,
            _ => u8::MAX,
        };
        max_stack(item).min(cap)
    }

    fn push(&mut self, from: usize, to: usize, count: u8) {
        if let (Some(a), Some(b)) = (self.cells[from].slot, self.cells[to].slot) {
            self.moves.push(ClientAction::MoveItems {
                from: a,
                to: b,
                count,
            });
        }
    }

    /// `moveItemStackTo` of the stack in cell `from`; true when anything moved.
    fn move_to(&mut self, from: usize, start: usize, end: usize, backwards: bool) -> bool {
        let mut changed = false;
        let Some(source) = self.cells[from].item.clone() else {
            return false;
        };
        let item = source.item;
        let mut left = source.count;
        let order: Vec<usize> = if backwards {
            (start..end).rev().collect()
        } else {
            (start..end).collect()
        };
        if max_stack(item) > 1 {
            for &dest in &order {
                if left == 0 {
                    break;
                }
                if dest == from || self.cells[dest].slot.is_none() {
                    continue;
                }
                let Some(target) = self.cells[dest].item.clone() else {
                    continue;
                };
                if !source.stacks_with(&target) {
                    continue;
                }
                let cap = self.limit(dest, target.item);
                if target.count < cap {
                    let take = left.min(cap - target.count);
                    self.push(from, dest, take);
                    if let Some(t) = &mut self.cells[dest].item {
                        t.count += take;
                    }
                    left -= take;
                    changed = true;
                }
            }
        }
        if left > 0 {
            for &dest in &order {
                if dest == from || self.cells[dest].slot.is_none() {
                    continue;
                }
                if self.cells[dest].item.is_none() && self.may_place(dest, &source) {
                    let take = left.min(self.limit(dest, item));
                    self.push(from, dest, take);
                    self.cells[dest].item = Some(ItemStack {
                        count: take,
                        ..source.clone()
                    });
                    left -= take;
                    changed = true;
                    break;
                }
            }
        }
        let remaining = (left > 0).then_some(ItemStack {
            count: left,
            ..source
        });
        self.cells[from].item = remaining;
        changed
    }

    fn run(&mut self, from: usize, tries: &[Try]) -> bool {
        for attempt in tries {
            let moved = match *attempt {
                Try::Range(a, b, back) => self.move_to(from, a, b, back),
                Try::Single(dest) => {
                    let Some(stack) = self.cells[from].item.clone() else {
                        return false;
                    };
                    if self.cells[dest].item.is_some() || !self.may_place(dest, &stack) {
                        false
                    } else {
                        self.push(from, dest, 1);
                        self.cells[dest].item = Some(ItemStack {
                            count: 1,
                            ..stack.clone()
                        });
                        self.cells[from].item = (stack.count > 1).then(|| ItemStack {
                            count: stack.count - 1,
                            ..stack
                        });
                        true
                    }
                }
            };
            if moved {
                return true;
            }
        }
        false
    }

    /// The `quickMoveStack` of the menu for the stack in cell `idx`.
    fn tries(&self, idx: usize, stack: &ItemStack) -> Vec<Try> {
        let t = self.top;
        let all = t + 36;
        let main_end = t + 27;
        // Inventory halves: main to hotbar and back.
        let halves = |idx: usize| {
            if idx < main_end {
                vec![Try::Range(main_end, all, false)]
            } else {
                vec![Try::Range(t, main_end, false)]
            }
        };
        let Some(kind) = self.kind else {
            // `InventoryMenu`
            return match idx {
                0 => vec![Try::Range(9, 45, true)],
                1..=8 => vec![Try::Range(9, 45, false)],
                _ => {
                    for (pos, want) in [
                        (5, EquipSlot::Head),
                        (6, EquipSlot::Chest),
                        (7, EquipSlot::Legs),
                        (8, EquipSlot::Feet),
                    ] {
                        if items::equipment_slot(stack.item) == Some(want)
                            && self.cells[pos].item.is_none()
                        {
                            return vec![Try::Range(pos, pos + 1, false)];
                        }
                    }
                    if items::equipment_slot(stack.item) == Some(EquipSlot::Offhand)
                        && self.cells[45].item.is_none()
                    {
                        return vec![Try::Range(45, 46, false)];
                    }
                    match idx {
                        9..=35 => vec![Try::Range(36, 45, false)],
                        36..=44 => vec![Try::Range(9, 36, false)],
                        _ => vec![Try::Range(9, 45, false)],
                    }
                }
            };
        };
        match kind {
            ContainerKind::CraftingTable => {
                if idx == 0 {
                    vec![Try::Range(10, 46, true)]
                } else if idx >= 10 {
                    let other = if idx < 37 {
                        Try::Range(37, 46, false)
                    } else {
                        Try::Range(10, 37, false)
                    };
                    vec![Try::Range(1, 10, false), other]
                } else {
                    vec![Try::Range(10, 46, false)]
                }
            }
            ContainerKind::Generic { .. }
            | ContainerKind::ShulkerBox { .. }
            | ContainerKind::Hopper
            | ContainerKind::Dropper
            | ContainerKind::Dispenser
            | ContainerKind::Crafter => {
                if idx < t {
                    vec![Try::Range(t, all, true)]
                } else {
                    vec![Try::Range(0, t, false)]
                }
            }
            ContainerKind::Furnace(furnace) => {
                if idx == 2 {
                    vec![Try::Range(3, 39, true)]
                } else if idx < 2 {
                    vec![Try::Range(3, 39, false)]
                } else if composter_data::recipes::find_cooking(furnace.recipe_kind(), stack.item).is_some() {
                    vec![Try::Range(0, 1, false)]
                } else if items::fuel_ticks(stack.item) > 0 {
                    vec![Try::Range(1, 2, false)]
                } else if idx < 30 {
                    vec![Try::Range(30, 39, false)]
                } else {
                    vec![Try::Range(3, 30, false)]
                }
            }
            ContainerKind::BrewingStand => {
                let acc = |slot| composter_core::station_rules::brewing_accepts(slot, stack.item);
                if idx < 5 {
                    vec![Try::Range(5, 41, true)]
                } else if acc(4) {
                    // `moveItemStackTo(fuel) || ingredient && !moveItemStackTo(ingredient)`
                    let mut v = vec![Try::Range(4, 5, false)];
                    if acc(3) {
                        v.push(Try::Range(3, 4, false));
                    }
                    v
                } else if acc(3) {
                    vec![Try::Range(3, 4, false)]
                } else if acc(0) {
                    vec![Try::Range(0, 3, false)]
                } else if idx < 32 {
                    vec![Try::Range(32, 41, false)]
                } else {
                    vec![Try::Range(5, 32, false)]
                }
            }
            ContainerKind::Enchanting => {
                if idx < 2 {
                    vec![Try::Range(2, 38, true)]
                } else if Some(stack.item) == items::id("minecraft:lapis_lazuli") {
                    vec![Try::Range(1, 2, true)]
                } else {
                    vec![Try::Single(0)]
                }
            }
            ContainerKind::Merchant => {
                // `MerchantMenu.quickMoveStack`: the payments and the result go to the player, a
                // player stack to the other half of the inventory.
                if idx == 2 {
                    vec![Try::Range(3, 39, true)]
                } else if idx < 2 {
                    vec![Try::Range(3, 39, false)]
                } else {
                    halves(idx)
                }
            }
            ContainerKind::Anvil | ContainerKind::Smithing => {
                let result = kind.result_slot().map_or(2, usize::from);
                if idx == result {
                    vec![Try::Range(t, all, true)]
                } else if idx < result {
                    vec![Try::Range(t, all, false)]
                } else if idx < all
                    && composter_core::station_rules::quick_move_slots(kind, stack)
                        .iter()
                        // `SmithingMenu.canMoveIntoInputSlots`: only into a free slot.
                        .any(|&n| kind != ContainerKind::Smithing || self.cells[usize::from(n)].item.is_none())
                {
                    vec![Try::Range(0, result, false)]
                } else {
                    halves(idx)
                }
            }
            ContainerKind::Grindstone => {
                if idx == 2 {
                    vec![Try::Range(3, 39, true)]
                } else if idx < 2 {
                    vec![Try::Range(3, 39, false)]
                } else if self.cells[0].item.is_some() && self.cells[1].item.is_some() {
                    halves(idx)
                } else {
                    vec![Try::Range(0, 2, false)]
                }
            }
            ContainerKind::Stonecutter => {
                if idx == 1 {
                    vec![Try::Range(2, 38, true)]
                } else if idx == 0 {
                    vec![Try::Range(2, 38, false)]
                } else if composter_data::recipes::stonecutting_accepts(stack.item) {
                    vec![Try::Range(0, 1, false)]
                } else {
                    halves(idx)
                }
            }
            ContainerKind::Loom => {
                if idx == 3 {
                    vec![Try::Range(4, 40, true)]
                } else if idx < 3 {
                    vec![Try::Range(4, 40, false)]
                } else {
                    for slot in 0..3u8 {
                        if composter_core::station_rules::accepts(kind, slot, stack) {
                            return vec![Try::Range(usize::from(slot), usize::from(slot) + 1, false)];
                        }
                    }
                    halves(idx)
                }
            }
            ContainerKind::Cartography => {
                if idx == 2 {
                    vec![Try::Range(3, 39, true)]
                } else if idx < 2 {
                    vec![Try::Range(3, 39, false)]
                } else if composter_core::station_rules::accepts(kind, 0, stack) {
                    vec![Try::Range(0, 1, false)]
                } else if composter_core::station_rules::accepts(kind, 1, stack) {
                    vec![Try::Range(1, 2, false)]
                } else {
                    halves(idx)
                }
            }
            ContainerKind::Beacon => {
                if idx == 0 {
                    vec![Try::Range(1, 37, true)]
                } else if self.cells[0].item.is_none()
                    && self.may_place(0, stack)
                    && stack.count == 1
                {
                    vec![Try::Range(0, 1, false)]
                } else if idx < 28 {
                    vec![Try::Range(28, 37, false)]
                } else {
                    vec![Try::Range(1, 28, false)]
                }
            }
            ContainerKind::Lectern => Vec::new(),
            // AbstractMountInventoryMenu.quickMoveStack: the body armor slot, then the saddle,
            // then the chest; out of the mount into the player's slots.
            ContainerKind::Mount { .. } => {
                if idx < t {
                    vec![Try::Range(t, all, true)]
                } else if self.may_place(1, stack) && self.cells[1].item.is_none() {
                    vec![Try::Range(1, 2, false)]
                } else if self.may_place(0, stack) && self.cells[0].item.is_none() {
                    vec![Try::Range(0, 1, false)]
                } else {
                    let mut tries = Vec::new();
                    if t > 2 {
                        tries.push(Try::Range(2, t, false));
                    }
                    tries.extend(halves(idx));
                    tries
                }
            }
        }
    }
}

/// Whether the kind has a port here; the others keep the previous translation.
pub(crate) fn supports(kind: Option<ContainerKind>) -> bool {
    !matches!(kind, Some(ContainerKind::Lectern))
}

/// `doClick` for QUICK_MOVE of the cell `from`: repeat `quickMoveStack` while the same item stays.
pub(crate) fn quick_move(
    kind: Option<ContainerKind>,
    top: usize,
    cells: &mut Vec<Cell>,
    from: usize,
    trades: &[TradeOffer],
) -> Vec<ClientAction> {
    let mut menu = Menu {
        kind,
        top,
        cells,
        moves: Vec::new(),
        trades: trades.to_vec(),
    };
    for _ in 0..200 {
        let Some(stack) = menu.cells[from].item.clone() else {
            break;
        };
        let tries = menu.tries(from, &stack);
        let before = menu.count(from);
        let moved = menu.run(from, &tries);
        let again = moved && menu.replenish_result(from, &stack);
        let same = menu.cells[from]
            .item
            .as_ref()
            .is_some_and(|s| s.item == stack.item);
        if !moved || (menu.count(from) == before && !again) || !same {
            break;
        }
    }
    menu.moves
}

/// How many times the result slot `from` can be taken in a row (`doClick` repeats a shift-click
/// or a ctrl-throw while the same item is made again).
pub(crate) fn repeat_takes(
    kind: Option<ContainerKind>,
    top: usize,
    cells: &mut Vec<Cell>,
    from: usize,
    trades: &[TradeOffer],
) -> usize {
    let Some(stack) = cells[from].item.clone() else {
        return 0;
    };
    let mut menu = Menu {
        kind,
        top,
        cells,
        moves: Vec::new(),
        trades: trades.to_vec(),
    };
    let mut n = 0;
    while n < 200 {
        n += 1;
        menu.cells[from].item = None;
        menu.replenish_result(from, &stack);
        if menu.cells[from].item.is_none() {
            break;
        }
    }
    n
}

/// `Slot.mayPlace(stack)` of the cell `idx`.
pub(crate) fn slot_accepts(kind: Option<ContainerKind>, top: usize, idx: usize, stack: &ItemStack) -> bool {
    let mut none = Vec::new();
    Menu {
        kind,
        top,
        cells: &mut none,
        moves: Vec::new(),
        trades: Vec::new(),
    }
    .may_place(idx, stack)
}

/// `Slot.getMaxStackSize(stack)` of the cell `idx`.
pub(crate) fn slot_limit(kind: Option<ContainerKind>, top: usize, idx: usize, item: u32) -> u8 {
    let mut none = Vec::new();
    Menu {
        kind,
        top,
        cells: &mut none,
        moves: Vec::new(),
        trades: Vec::new(),
    }
    .limit(idx, item)
}

/// `canItemQuickReplace(slot, carried, true)`
fn quick_replace(cell: &Cell, carried: &ItemStack) -> bool {
    match &cell.item {
        None => true,
        Some(item) => carried.stacks_with(item) && item.count <= max_stack(item.item),
    }
}

/// The conditions to add a slot to a drag.
pub(crate) fn can_drag_to(
    kind: Option<ContainerKind>,
    top: usize,
    cells: &[Cell],
    idx: usize,
    carried: &ItemStack,
    mode: u8,
    already: usize,
) -> bool {
    let mut copy = cells.to_vec();
    let menu = Menu {
        kind,
        top,
        cells: &mut copy,
        moves: Vec::new(),
        trades: Vec::new(),
    };
    quick_replace(&cells[idx], carried)
        && menu.may_place(idx, carried)
        && (mode == 2 || usize::from(carried.count) > already)
}

/// The placements of a finished drag: (cell, new count, count before) and the carried count left.
pub(crate) fn drag_plan(
    kind: Option<ContainerKind>,
    top: usize,
    cells: &[Cell],
    idxs: &[usize],
    mode: u8,
    carried: &ItemStack,
) -> (Vec<(usize, u8, u8)>, i32) {
    let mut copy = cells.to_vec();
    let menu = Menu {
        kind,
        top,
        cells: &mut copy,
        moves: Vec::new(),
        trades: Vec::new(),
    };
    let n = idxs.len();
    let mut remaining = i32::from(carried.count);
    let mut places = Vec::new();
    for &idx in idxs {
        let now = i32::from(carried.count);
        if quick_replace(&cells[idx], carried)
            && menu.may_place(idx, carried)
            && (mode == 2 || now >= n as i32)
        {
            let carry = cells[idx].item.as_ref().map_or(0, |s| s.count);
            let max = menu.limit(idx, carried.item);
            let each = match mode {
                0 => (now / n as i32) as u8,
                1 => 1,
                _ => max_stack(carried.item),
            };
            let new_count = each.saturating_add(carry).min(max);
            remaining -= i32::from(new_count) - i32::from(carry);
            places.push((idx, new_count, carry));
        }
    }
    (places, remaining)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stone(count: u8) -> Option<ItemStack> {
        Some(ItemStack::new(items::id("minecraft:stone").unwrap(), count))
    }

    /// A menu with `top` window slots followed by the 27 main and 9 hotbar slots.
    fn menu(top: usize) -> Vec<Cell> {
        let mut cells: Vec<Cell> = (0..top)
            .map(|i| Cell {
                slot: Some(Slot::Container(i as u8)),
                item: None,
            })
            .collect();
        for i in (9..36).chain(0..9) {
            cells.push(Cell {
                slot: Some(Slot::Inventory(i)),
                item: None,
            });
        }
        cells
    }

    fn offer(cost: u32, result: u32, count: u8, max_uses: i32) -> TradeOffer {
        TradeOffer {
            cost_a: ItemStack::new(cost, 1),
            base_cost_a: ItemStack::new(cost, 1),
            cost_b: None,
            result: ItemStack::new(result, count),
            uses: 0,
            max_uses,
            reward_exp: true,
            special_price_diff: 0,
            demand: 0,
            price_multiplier: 0.05,
            xp: 1,
        }
    }

    #[test]
    fn a_merchant_payment_goes_to_the_first_free_inventory_slot() {
        let mut cells = menu(3);
        let emerald = items::id("minecraft:emerald").unwrap();
        cells[0].item = Some(ItemStack::new(emerald, 30));
        // `MerchantMenu.quickMoveStack` moves the payments forwards, not from the end.
        let moves = quick_move(Some(ContainerKind::Merchant), 3, &mut cells, 0, &[]);
        assert_eq!(
            moves,
            vec![ClientAction::MoveItems {
                from: Slot::Container(0),
                to: Slot::Inventory(9),
                count: 30,
            }]
        );
    }

    #[test]
    fn a_shift_clicked_trade_result_repeats_while_the_payment_lasts() {
        let mut cells = menu(3);
        let emerald = items::id("minecraft:emerald").unwrap();
        let bread = items::id("minecraft:bread").unwrap();
        cells[0].item = Some(ItemStack::new(emerald, 3));
        cells[2].item = Some(ItemStack::new(bread, 6));
        let trades = [offer(emerald, bread, 6, 12)];
        let moves = quick_move(Some(ContainerKind::Merchant), 3, &mut cells, 2, &trades);
        assert_eq!(
            moves.iter().filter(|m| matches!(m, ClientAction::MoveItems { from: Slot::Container(2), .. })).count(),
            3,
            "{moves:?}"
        );
        // A sold-out offer ends the repetition.
        let mut cells = menu(3);
        cells[0].item = Some(ItemStack::new(emerald, 30));
        cells[2].item = Some(ItemStack::new(bread, 6));
        let trades = [offer(emerald, bread, 6, 2)];
        let moves = quick_move(Some(ContainerKind::Merchant), 3, &mut cells, 2, &trades);
        assert_eq!(moves.len(), 2, "{moves:?}");
    }

    #[test]
    fn shift_click_from_a_hotbar_slot_fills_the_hopper_front_to_back() {
        let mut cells = menu(5);
        cells[5 + 27].item = stone(64);
        let moves = quick_move(Some(ContainerKind::Hopper), 5, &mut cells, 5 + 27, &[]);
        assert_eq!(
            moves,
            vec![ClientAction::MoveItems {
                from: Slot::Inventory(0),
                to: Slot::Container(0),
                count: 64,
            }]
        );
    }

    #[test]
    fn shift_click_from_the_hopper_fills_the_hotbar_back_to_front() {
        let mut cells = menu(5);
        cells[2].item = stone(5);
        let moves = quick_move(Some(ContainerKind::Hopper), 5, &mut cells, 2, &[]);
        assert_eq!(
            moves,
            vec![ClientAction::MoveItems {
                from: Slot::Container(2),
                to: Slot::Inventory(8),
                count: 5,
            }]
        );
    }

    #[test]
    fn shift_click_in_a_brewing_stand_only_takes_what_the_slot_accepts() {
        let mut cells = menu(5);
        cells[5].item = Some(ItemStack::new(items::id("minecraft:dirt").unwrap(), 3));
        // Dirt is neither a bottle, an ingredient nor fuel, so it moves between the
        // main inventory and the hotbar instead.
        let moves = quick_move(Some(ContainerKind::BrewingStand), 5, &mut cells, 5, &[]);
        assert!(moves.iter().all(|m| !matches!(
            m,
            ClientAction::MoveItems {
                to: Slot::Container(_),
                ..
            }
        )));
    }

    #[test]
    fn shift_clicked_bottles_go_one_per_brewing_slot() {
        let mut cells = menu(5);
        cells[5].item = Some(ItemStack::new(items::id("minecraft:glass_bottle").unwrap(), 3));
        let moves = quick_move(Some(ContainerKind::BrewingStand), 5, &mut cells, 5, &[]);
        assert_eq!(
            moves,
            (0..3)
                .map(|n| ClientAction::MoveItems {
                    from: Slot::Inventory(9),
                    to: Slot::Container(n),
                    count: 1,
                })
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn shift_clicking_a_stonecutter_result_takes_it_once_per_input() {
        let mut cells = menu(2);
        let stone = items::id("minecraft:stone").unwrap();
        cells[0].item = Some(ItemStack::new(stone, 3));
        cells[1].item = Some(ItemStack::new(items::id("minecraft:stone_bricks").unwrap(), 1));
        let moves = quick_move(Some(ContainerKind::Stonecutter), 2, &mut cells, 1, &[]);
        assert_eq!(moves.len(), 3, "{moves:?}");
        let mut cells = menu(2);
        cells[0].item = Some(ItemStack::new(stone, 3));
        cells[1].item = Some(ItemStack::new(items::id("minecraft:stone_bricks").unwrap(), 1));
        assert_eq!(repeat_takes(Some(ContainerKind::Stonecutter), 2, &mut cells, 1, &[]), 3);
    }

    #[test]
    fn a_drag_spreads_evenly_and_keeps_the_remainder() {
        let cells = menu(5);
        let carried = ItemStack::new(items::id("minecraft:stone").unwrap(), 10);
        let (plan, remaining) = drag_plan(Some(ContainerKind::Hopper), 5, &cells, &[0, 1, 2], 0, &carried);
        assert_eq!(plan.iter().map(|p| p.1).collect::<Vec<_>>(), vec![3, 3, 3]);
        assert_eq!(remaining, 1);
        // One item per slot in the right-button drag.
        let (plan, remaining) = drag_plan(Some(ContainerKind::Hopper), 5, &cells, &[0, 1], 1, &carried);
        assert_eq!(plan.iter().map(|p| p.1).collect::<Vec<_>>(), vec![1, 1]);
        assert_eq!(remaining, 8);
    }
}

//! The inventory actions of `ClientAction`: moving, swapping, throwing, creative edits,
//! crafting, closing, the held slot; and the guarantee that a client's mirror of its slots is
//! always exact.
//!
//! Every action goes through [`Rig::act`], which also checks that the `SetSlot` updates of the
//! tick reproduce the true state (so each test checks "every change is sent" for free).

use super::*;
use crate::extension::InventoryOp;
use crate::session::{
    CHEST_SLOT, Enchantment, EquipmentSlot, FEET_SLOT, HEAD_SLOT, INVENTORY_SLOTS, ItemMeta,
    LEGS_SLOT, MAIN_INVENTORY_SLOTS, OFFHAND_SLOT, PLAYER_CRAFT_SLOTS,
};

type Stack = Option<ItemStack>;

#[derive(Clone, PartialEq, Debug)]
struct Snap {
    inv: Vec<Stack>,
    cursor: Stack,
    craft: Vec<Stack>,
    result: Stack,
    held: u8,
}

fn snap_of(g: &Game, c: &Client) -> Snap {
    let p = player(g, c);
    Snap {
        inv: p.inventory.to_vec(),
        cursor: p.cursor.clone(),
        craft: p.craft.to_vec(),
        result: p.craft_result.clone(),
        held: p.held,
    }
}

/// A test player, its client's mirror of the slots and the game.
struct Rig {
    g: Game,
    c: Client,
    mirror: Snap,
}

fn inv(i: u8) -> Slot {
    Slot::Inventory(i)
}

fn st(name: &str, n: u8) -> Stack {
    some_stack(name, n)
}

fn planks(n: u8) -> Stack {
    st("minecraft:oak_planks", n)
}

fn named(name: &str, n: u8, label: &str) -> ItemStack {
    with_meta(
        name,
        n,
        ItemMeta {
            custom_name: Some(label.into()),
            ..ItemMeta::default()
        },
    )
}

fn with_meta(name: &str, n: u8, meta: ItemMeta) -> ItemStack {
    let mut s = stack(name, n);
    s.meta = Some(Arc::new(meta));
    s
}

fn enchanted(id: u16, level: u8) -> ItemStack {
    with_meta(
        "minecraft:diamond_pickaxe",
        1,
        ItemMeta {
            enchantments: vec![Enchantment { id, level }],
            ..ItemMeta::default()
        },
    )
}

impl Rig {
    fn new(mode: GameMode) -> Rig {
        let mut g = game(4, 4);
        let c = loaded(&mut g, "alice", 2);
        set_mode(&mut g, &c, mode);
        Rig::from(g, c)
    }

    fn from(g: Game, c: Client) -> Rig {
        let mirror = snap_of(&g, &c);
        Rig { g, c, mirror }
    }

    fn scripted(
        mode: GameMode,
        handler: impl FnMut(&mut dyn CoreApi, &mut Event) + Send + 'static,
    ) -> (Rig, Log) {
        let (mut g, log) = scripted(handler);
        let c = loaded(&mut g, "alice", 2);
        set_mode(&mut g, &c, mode);
        (Rig::from(g, c), log)
    }

    fn snap(&self) -> Snap {
        snap_of(&self.g, &self.c)
    }

    fn apply(&mut self, updates: &[ViewUpdate]) {
        for u in updates {
            match u {
                ViewUpdate::SetSlot { slot, item } => match slot {
                    Slot::Inventory(i) => self.mirror.inv[usize::from(*i)] = item.clone(),
                    Slot::Cursor => self.mirror.cursor = item.clone(),
                    Slot::Craft(i) => self.mirror.craft[usize::from(*i)] = item.clone(),
                    Slot::CraftResult => self.mirror.result = item.clone(),
                    Slot::Container(_) => panic!("no container in stage 1"),
                },
                ViewUpdate::HeldSlot(h) => self.mirror.held = *h,
                _ => {}
            }
        }
    }

    /// Runs one tick, applies the updates to the mirror and checks it against the truth.
    fn tick(&mut self) -> Vec<ViewUpdate> {
        step(&mut self.g);
        let updates = self.c.drain();
        self.apply(&updates);
        let truth = self.snap();
        assert_eq!(self.mirror.inv, truth.inv, "mirror of the inventory");
        assert_eq!(self.mirror.cursor, truth.cursor, "mirror of the cursor");
        assert_eq!(
            self.mirror.craft, truth.craft,
            "mirror of the crafting grid"
        );
        assert_eq!(
            self.mirror.result, truth.result,
            "mirror of the crafting result"
        );
        updates
    }

    fn act(&mut self, action: ClientAction) -> Vec<ViewUpdate> {
        self.c.send(action);
        self.tick()
    }

    /// Several actions within one tick.
    fn acts(&mut self, actions: Vec<ClientAction>) -> Vec<ViewUpdate> {
        for a in actions {
            self.c.send(a);
        }
        self.tick()
    }

    /// Puts a stack into a slot behind the rules; the client is told.
    fn put(&mut self, slot: Slot, item: Stack) {
        give(&mut self.g, &self.c, slot, item);
        let updates = self.c.drain();
        self.apply(&updates);
    }

    fn at(&self, i: u8) -> Stack {
        player(&self.g, &self.c).inventory[usize::from(i)].clone()
    }

    fn cursor(&self) -> Stack {
        player(&self.g, &self.c).cursor.clone()
    }

    fn craft_slot(&self, i: u8) -> Stack {
        player(&self.g, &self.c).craft[usize::from(i)].clone()
    }

    fn result(&self) -> Stack {
        player(&self.g, &self.c).craft_result.clone()
    }

    fn total(&self, name: &str) -> u32 {
        let id = item_id(name);
        let p = player(&self.g, &self.c);
        p.inventory
            .iter()
            .chain([&p.cursor])
            .chain(p.craft.iter())
            .flatten()
            .filter(|s| s.item == id)
            .map(|s| u32::from(s.count))
            .sum()
    }

    fn fill_main(&mut self, name: &str) {
        for s in 0..MAIN_INVENTORY_SLOTS {
            self.put(inv(s), st(name, 64));
        }
    }

    /// An action that must fail: nothing changes and every existing slot it named is corrected
    /// with a `SetSlot` of its true content (a slot that does not exist gets nothing).
    fn reject(&mut self, action: ClientAction, named: &[Slot]) -> Vec<ViewUpdate> {
        let before = self.snap();
        let updates = self.act(action.clone());
        assert_eq!(self.snap(), before, "{action:?} changed something");
        let sent = set_slots(&updates);
        for slot in named {
            let (exists, content) = match slot {
                Slot::Inventory(i) if *i < INVENTORY_SLOTS => {
                    (true, before.inv[usize::from(*i)].clone())
                }
                Slot::Craft(i) if *i < PLAYER_CRAFT_SLOTS => {
                    (true, before.craft[usize::from(*i)].clone())
                }
                Slot::Cursor => (true, before.cursor.clone()),
                Slot::CraftResult => (true, before.result.clone()),
                _ => (false, None),
            };
            let got: Vec<_> = sent.iter().filter(|(s, _)| s == slot).collect();
            if exists {
                assert!(!got.is_empty(), "{action:?}: no SetSlot for {slot:?}");
                assert!(
                    got.iter().all(|(_, i)| *i == content),
                    "{action:?}: wrong truth for {slot:?}"
                );
            } else {
                assert!(
                    got.is_empty(),
                    "{action:?}: SetSlot for the nonexistent {slot:?}"
                );
            }
        }
        updates
    }

    fn mv(&mut self, from: Slot, to: Slot, count: u8) -> Vec<ViewUpdate> {
        self.act(ClientAction::MoveItems { from, to, count })
    }

    fn reject_move(&mut self, from: Slot, to: Slot, count: u8) {
        self.reject(ClientAction::MoveItems { from, to, count }, &[from, to]);
    }

    fn reject_swap(&mut self, a: Slot, b: Slot) {
        self.reject(ClientAction::SwapItems { a, b }, &[a, b]);
    }

    fn swap(&mut self, a: Slot, b: Slot) -> Vec<ViewUpdate> {
        self.act(ClientAction::SwapItems { a, b })
    }

    fn reject_craft(&mut self, times: u8, to: Option<Slot>) {
        let mut named = vec![Slot::CraftResult, Slot::Cursor];
        named.extend((0..PLAYER_CRAFT_SLOTS).map(Slot::Craft));
        named.extend(to);
        self.reject(ClientAction::Craft { times, to }, &named);
    }

    fn thrown(&self) -> Vec<ItemStack> {
        self.g.items.values().map(|i| i.stack.clone()).collect()
    }
}

fn slots_sorted(updates: &[ViewUpdate]) -> Vec<(String, Stack)> {
    let mut v: Vec<_> = set_slots(updates)
        .into_iter()
        .map(|(s, i)| (format!("{s:?}"), i))
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn survival() -> Rig {
    Rig::new(GameMode::Survival)
}

fn creative() -> Rig {
    Rig::new(GameMode::Creative)
}

// ---------------------------------------------------------------------------------------------
// MoveItems
// ---------------------------------------------------------------------------------------------

#[test]
fn move_part_of_a_stack_into_an_empty_slot() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 10));
    let updates = r.mv(inv(0), inv(12), 4);
    assert_eq!(r.at(0), st("minecraft:stone", 6));
    assert_eq!(r.at(12), st("minecraft:stone", 4));
    assert_eq!(
        slots_sorted(&updates),
        vec![
            ("Inventory(0)".into(), st("minecraft:stone", 6)),
            ("Inventory(12)".into(), st("minecraft:stone", 4)),
        ]
    );
}

#[test]
fn disk_item_components_follow_split_stacks_and_participate_in_merge_checks() {
    use composter_nbt::Compound;
    use composter_world::ItemDiskComponents;

    let stone = |marker| {
        with_meta(
            "minecraft:stone",
            10,
            ItemMeta {
                container: None,
                disk_components: Some(
                    ItemDiskComponents::from_nbt(Compound::new().with(
                        "minecraft:custom_data",
                        Compound::new().with("marker", marker),
                    ))
                    .unwrap(),
                ),
                ..Default::default()
            },
        )
    };
    let mut r = survival();
    let original = stone(1i32);
    r.put(inv(0), Some(original.clone()));
    r.put(inv(1), Some(stone(2)));
    r.put(inv(2), st("minecraft:stone", 10));
    r.mv(inv(0), inv(12), 4);
    assert!(r.at(0).unwrap().stacks_with(&original));
    assert!(r.at(12).unwrap().stacks_with(&original));
    r.reject_move(inv(12), inv(1), 4);
    r.reject_move(inv(12), inv(2), 4);
    r.mv(inv(12), inv(0), 4);
    assert_eq!(r.at(0), Some(original));
    assert_eq!(r.at(12), None);
}

#[test]
fn move_a_whole_stack_empties_the_source() {
    let mut r = survival();
    r.put(inv(3), st("minecraft:stone", 10));
    r.mv(inv(3), inv(4), 10);
    assert_eq!((r.at(3), r.at(4)), (None, st("minecraft:stone", 10)));
}

#[test]
fn move_stacks_onto_an_equal_stack_up_to_exactly_the_maximum() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 20));
    r.put(inv(1), st("minecraft:stone", 44));
    r.mv(inv(0), inv(1), 20);
    assert_eq!((r.at(0), r.at(1)), (None, st("minecraft:stone", 64)));
}

#[test]
fn move_one_item_too_many_onto_a_stack_is_rejected() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 20));
    r.put(inv(1), st("minecraft:stone", 45));
    r.reject_move(inv(0), inv(1), 20);
    // Partial amounts that do fit are fine.
    r.mv(inv(0), inv(1), 19);
    assert_eq!(
        (r.at(0), r.at(1)),
        (st("minecraft:stone", 1), st("minecraft:stone", 64))
    );
}

#[test]
fn move_onto_a_different_stack_is_rejected() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 5));
    r.put(inv(1), st("minecraft:cobblestone", 5));
    r.reject_move(inv(0), inv(1), 5);
    r.put(inv(2), Some(named("minecraft:stone", 5, "special")));
    r.reject_move(inv(0), inv(2), 5);
    r.reject_move(inv(2), inv(0), 5);
    // Different damage: a damaged pickaxe never stacks (also max stack 1).
    let mut worn = stack("minecraft:diamond_pickaxe", 1);
    worn.damage = 10;
    r.put(inv(4), Some(worn));
    r.put(inv(5), st("minecraft:diamond_pickaxe", 1));
    r.reject_move(inv(4), inv(5), 1);
}

#[test]
fn move_with_a_bad_count_is_rejected() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 10));
    r.reject_move(inv(0), inv(1), 0);
    r.reject_move(inv(0), inv(1), 11);
    r.reject_move(inv(0), inv(1), 255);
    // From an empty slot.
    r.reject_move(inv(7), inv(8), 1);
}

#[test]
fn move_to_the_same_slot_is_rejected() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 10));
    r.reject_move(inv(0), inv(0), 5);
    r.put(Slot::Cursor, st("minecraft:dirt", 2));
    r.reject_move(Slot::Cursor, Slot::Cursor, 1);
}

#[test]
fn the_crafting_result_and_containers_are_no_source_or_destination_of_a_move() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 10));
    r.put(Slot::Craft(0), st("minecraft:oak_log", 1));
    assert_eq!(r.result(), planks(4));
    r.reject_move(Slot::CraftResult, inv(1), 4);
    r.reject_move(Slot::CraftResult, Slot::Cursor, 1);
    r.reject_move(inv(0), Slot::CraftResult, 1);
    r.reject_move(inv(0), Slot::Container(0), 1);
    r.reject_move(Slot::Container(0), inv(0), 1);
    r.reject_move(Slot::Container(26), Slot::Container(0), 1);
}

#[test]
fn move_with_an_invalid_inventory_index_is_rejected() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 10));
    for bad in [41u8, 42, 100, 255] {
        r.reject_move(inv(0), inv(bad), 1);
        r.reject_move(inv(bad), inv(0), 1);
        r.reject_move(inv(bad), inv(bad), 1);
    }
    // The last valid slot (the off hand) works.
    r.mv(inv(0), inv(OFFHAND_SLOT), 10);
    assert_eq!(r.at(OFFHAND_SLOT), st("minecraft:stone", 10));
}

#[test]
fn armor_slots_accept_one_matching_item_only() {
    let mut r = survival();
    let table = [
        (FEET_SLOT, "minecraft:diamond_boots"),
        (LEGS_SLOT, "minecraft:diamond_leggings"),
        (CHEST_SLOT, "minecraft:diamond_chestplate"),
        (HEAD_SLOT, "minecraft:diamond_helmet"),
    ];
    for (n, (_, name)) in table.iter().enumerate() {
        r.put(inv(n as u8), st(name, 1));
    }
    r.put(inv(10), st("minecraft:stone", 3));
    r.put(inv(11), st("minecraft:elytra", 1));
    r.put(inv(12), st("minecraft:shield", 1));
    for (armor, name) in table {
        for (n, (_, other)) in table.iter().enumerate() {
            if other != &name {
                r.reject_move(inv(n as u8), inv(armor), 1);
            }
        }
        r.reject_move(inv(10), inv(armor), 1);
        r.reject_move(inv(12), inv(armor), 1); // the shield belongs to the off hand
    }
    for (n, (armor, _)) in table.iter().enumerate() {
        r.mv(inv(n as u8), inv(*armor), 1);
        assert_eq!(r.at(*armor).unwrap().item, item_id(table[n].1));
    }
    // Elytra only into the chest slot, which holds one item: swap.
    r.reject_move(inv(11), inv(CHEST_SLOT), 1);
    r.swap(inv(11), inv(CHEST_SLOT));
    assert_eq!(r.at(CHEST_SLOT), st("minecraft:elytra", 1));
    assert_eq!(r.at(11), st("minecraft:diamond_chestplate", 1));
}

#[test]
fn an_armor_slot_takes_one_item_even_from_a_stack_of_equippable_items() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:carved_pumpkin", 5));
    r.reject_move(inv(0), inv(HEAD_SLOT), 2);
    r.mv(inv(0), inv(HEAD_SLOT), 1);
    assert_eq!(r.at(HEAD_SLOT), st("minecraft:carved_pumpkin", 1));
    assert_eq!(r.at(0), st("minecraft:carved_pumpkin", 4));
    // Occupied: a second one does not fit.
    r.reject_move(inv(0), inv(HEAD_SLOT), 1);
    // Swapping a stack of two into the slot is refused (it would hold two).
    r.put(inv(1), st("minecraft:carved_pumpkin", 2));
    r.reject_swap(inv(1), inv(HEAD_SLOT));
    // Taking the item back out is always fine.
    r.mv(inv(HEAD_SLOT), inv(2), 1);
    assert_eq!(r.at(HEAD_SLOT), None);
}

#[test]
fn the_off_hand_accepts_anything() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 64));
    r.put(inv(1), st("minecraft:diamond_pickaxe", 1));
    r.put(inv(2), st("minecraft:shield", 1));
    r.mv(inv(0), inv(OFFHAND_SLOT), 64);
    assert_eq!(r.at(OFFHAND_SLOT), st("minecraft:stone", 64));
    r.swap(inv(1), inv(OFFHAND_SLOT));
    assert_eq!(r.at(OFFHAND_SLOT), st("minecraft:diamond_pickaxe", 1));
    r.swap(inv(2), inv(OFFHAND_SLOT));
    assert_eq!(r.at(OFFHAND_SLOT), st("minecraft:shield", 1));
}

#[test]
fn the_cursor_works_as_source_and_destination() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 10));
    r.mv(inv(0), Slot::Cursor, 6);
    assert_eq!(r.cursor(), st("minecraft:stone", 6));
    // Stacking onto the cursor.
    r.mv(inv(0), Slot::Cursor, 4);
    assert_eq!((r.at(0), r.cursor()), (None, st("minecraft:stone", 10)));
    // A different item cannot go onto it.
    r.put(inv(1), st("minecraft:dirt", 1));
    r.reject_move(inv(1), Slot::Cursor, 1);
    // From the cursor to a slot, partly.
    r.mv(Slot::Cursor, inv(5), 3);
    assert_eq!(
        (r.at(5), r.cursor()),
        (st("minecraft:stone", 3), st("minecraft:stone", 7))
    );
    r.reject_move(Slot::Cursor, inv(5), 8);
    r.mv(Slot::Cursor, inv(6), 7);
    assert_eq!(r.cursor(), None);
    // From an empty cursor.
    r.reject_move(Slot::Cursor, inv(7), 1);
}

#[test]
fn the_crafting_grid_has_exactly_four_slots() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 64));
    for n in 0..PLAYER_CRAFT_SLOTS {
        r.mv(inv(0), Slot::Craft(n), 1);
        assert_eq!(r.craft_slot(n), st("minecraft:stone", 1));
    }
    r.reject_move(inv(0), Slot::Craft(4), 1);
    r.reject_move(inv(0), Slot::Craft(8), 1);
    r.reject_move(Slot::Craft(4), inv(0), 1);
    r.reject_move(Slot::Craft(255), inv(0), 1);
    // And out again.
    r.mv(Slot::Craft(3), inv(1), 1);
    assert_eq!(r.craft_slot(3), None);
}

#[path = "inventory/bundle_moves.rs"]
mod bundle_moves;

#[test]
fn a_move_that_the_extension_cancels_sends_the_truth() {
    let (mut r, log) = Rig::scripted(GameMode::Survival, |_, e| {
        if let Event::InventoryAction { op, cancelled, .. } = e {
            assert_eq!(
                *op,
                InventoryOp::Move {
                    from: Slot::Inventory(0),
                    to: Slot::Inventory(1),
                    count: 3
                }
            );
            *cancelled = true;
        }
    });
    r.put(inv(0), st("minecraft:stone", 10));
    r.reject_move(inv(0), inv(1), 3);
    assert_eq!(count(&log, "inventory"), 1);
}

#[test]
fn an_extension_that_empties_the_source_during_the_event_does_not_duplicate_items() {
    let (mut r, _log) = Rig::scripted(GameMode::Survival, |api, e| {
        if let Event::InventoryAction { player, .. } = e {
            api.set_slot(*player, Slot::Inventory(0), None);
        }
    });
    r.put(inv(0), st("minecraft:stone", 10));
    let updates = r.mv(inv(0), inv(1), 5);
    assert_eq!((r.at(0), r.at(1)), (None, None));
    assert_eq!(r.total("minecraft:stone"), 0, "nothing came from nowhere");
    assert!(!set_slots(&updates).is_empty());
}

#[test]
fn invalid_actions_do_not_even_fire_the_event() {
    let (mut r, log) = Rig::scripted(GameMode::Survival, |_, _| {});
    r.put(inv(0), st("minecraft:stone", 10));
    r.reject_move(inv(0), inv(1), 0);
    r.reject_move(inv(0), inv(41), 1);
    r.reject_move(inv(0), Slot::CraftResult, 1);
    r.reject_move(inv(0), inv(HEAD_SLOT), 1);
    assert_eq!(count(&log, "inventory"), 0);
    r.mv(inv(0), inv(1), 1);
    assert_eq!(count(&log, "inventory"), 1);
}

#[test]
fn two_dependent_actions_in_one_tick_see_each_other() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 10));
    let updates = r.acts(vec![
        ClientAction::MoveItems {
            from: inv(0),
            to: inv(1),
            count: 10,
        },
        ClientAction::MoveItems {
            from: inv(1),
            to: inv(2),
            count: 4,
        },
        // The source is empty by now: rejected, and the truth is sent.
        ClientAction::MoveItems {
            from: inv(0),
            to: inv(3),
            count: 1,
        },
        ClientAction::SwapItems {
            a: inv(1),
            b: inv(2),
        },
    ]);
    assert_eq!(
        (r.at(0), r.at(1), r.at(2), r.at(3)),
        (
            None,
            st("minecraft:stone", 4),
            st("minecraft:stone", 6),
            None
        )
    );
    // Each action answered on its own: 2 + 2 + 2 + 2 slot updates.
    assert_eq!(set_slots(&updates).len(), 8);
    assert_eq!(r.total("minecraft:stone"), 10);
}

#[test]
fn oversized_stacks_that_got_in_behind_the_rules_cannot_overflow_a_move() {
    let mut r = survival();
    // Stacks of 255 and 200 cannot come from a client, but the slots may hold what an extension
    // or an old file put there: no addition may wrap around `u8`.
    r.put(
        inv(0),
        Some(ItemStack::new(item_id("minecraft:stone"), 255)),
    );
    r.put(
        inv(1),
        Some(ItemStack::new(item_id("minecraft:stone"), 200)),
    );
    r.reject_move(inv(0), inv(1), 100);
    r.reject_move(inv(0), inv(1), 255);
    r.reject_move(inv(1), inv(0), 55);
    r.reject_move(inv(1), inv(0), 1);
    // Moving some of it out into an empty slot is within the limit.
    r.mv(inv(0), inv(2), 64);
    assert_eq!(r.at(2), st("minecraft:stone", 64));
    assert_eq!(r.at(0), st("minecraft:stone", 191));
    // `give_item` skips over such stacks without arithmetic trouble.
    let uuid = r.c.uuid;
    assert_eq!(
        CoreApi::give_item(&mut r.g, uuid, stack("minecraft:stone", 64)),
        Some(0)
    );
    r.tick();
    assert_eq!(r.total("minecraft:stone"), 255 + 200 + 64);
}

#[test]
fn a_pickup_next_to_oversized_stacks_does_not_overflow() {
    let mut r = survival();
    r.put(
        inv(0),
        Some(ItemStack::new(item_id("minecraft:stone"), 255)),
    );
    r.g.spawn_item_raw(
        Position {
            x: 0.5,
            y: -60.0,
            z: 0.5,
        },
        stack("minecraft:stone", 64),
        Velocity::default(),
        0,
    )
    .unwrap();
    r.tick();
    assert_eq!(
        r.at(0),
        Some(ItemStack::new(item_id("minecraft:stone"), 255))
    );
    assert_eq!(r.at(1), st("minecraft:stone", 64));
}

// ---------------------------------------------------------------------------------------------
// SwapItems
// ---------------------------------------------------------------------------------------------

#[test]
fn swap_exchanges_two_stacks_or_moves_one_into_an_empty_slot() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 64));
    r.put(inv(1), st("minecraft:dirt", 5));
    let updates = r.swap(inv(0), inv(1));
    assert_eq!(
        (r.at(0), r.at(1)),
        (st("minecraft:dirt", 5), st("minecraft:stone", 64))
    );
    assert_eq!(slots_sorted(&updates).len(), 2);
    r.swap(inv(1), inv(9));
    assert_eq!((r.at(1), r.at(9)), (None, st("minecraft:stone", 64)));
    r.swap(inv(20), inv(9));
    assert_eq!((r.at(20), r.at(9)), (st("minecraft:stone", 64), None));
    // With the cursor and the grid.
    r.swap(Slot::Cursor, inv(0));
    assert_eq!((r.cursor(), r.at(0)), (st("minecraft:dirt", 5), None));
    r.swap(Slot::Craft(2), Slot::Cursor);
    assert_eq!(
        (r.craft_slot(2), r.cursor()),
        (st("minecraft:dirt", 5), None)
    );
}

#[test]
fn swapping_two_empty_slots_does_nothing_and_fires_no_event() {
    let (mut r, log) = Rig::scripted(GameMode::Survival, |_, _| {});
    let updates = r.swap(inv(3), inv(4));
    assert!(set_slots(&updates).is_empty());
    assert_eq!(count(&log, "inventory"), 0);
    let updates = r.swap(Slot::Cursor, Slot::Craft(1));
    assert!(set_slots(&updates).is_empty());
    assert_eq!(count(&log, "inventory"), 0);
    // With content the event fires once.
    r.put(inv(3), st("minecraft:stone", 1));
    r.swap(inv(3), inv(4));
    assert_eq!(count(&log, "inventory"), 1);
}

#[test]
fn swap_refuses_the_same_slot_the_result_containers_and_bad_indices() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 1));
    r.put(Slot::Craft(0), st("minecraft:oak_log", 1));
    let cases = [
        (inv(0), inv(0)),
        (inv(0), Slot::CraftResult),
        (Slot::CraftResult, inv(0)),
        (inv(0), Slot::Container(0)),
        (Slot::Container(3), inv(0)),
        (inv(0), inv(41)),
        (inv(255), inv(0)),
        (inv(0), Slot::Craft(4)),
        (Slot::Craft(9), inv(0)),
        (Slot::CraftResult, Slot::Cursor),
    ];
    for (a, b) in cases {
        r.reject_swap(a, b);
    }
}

#[test]
fn swap_follows_the_armor_rules_in_both_directions() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 1));
    r.put(inv(1), st("minecraft:diamond_helmet", 1));
    r.put(inv(2), st("minecraft:diamond_boots", 1));
    r.put(inv(HEAD_SLOT), st("minecraft:turtle_helmet", 1));
    // Stone does not fit into the head slot, so no exchange either way.
    r.reject_swap(inv(0), inv(HEAD_SLOT));
    r.reject_swap(inv(HEAD_SLOT), inv(0));
    r.reject_swap(inv(2), inv(HEAD_SLOT));
    // A helmet does: the old one goes back into the slot the new one came from.
    r.swap(inv(1), inv(HEAD_SLOT));
    assert_eq!(r.at(HEAD_SLOT), st("minecraft:diamond_helmet", 1));
    assert_eq!(r.at(1), st("minecraft:turtle_helmet", 1));
    // Taking the helmet off into an empty slot, in both argument orders.
    r.swap(inv(HEAD_SLOT), inv(15));
    assert_eq!(r.at(15), st("minecraft:diamond_helmet", 1));
    r.swap(inv(15), inv(HEAD_SLOT));
    assert_eq!(r.at(HEAD_SLOT), st("minecraft:diamond_helmet", 1));
    // Between armor slots: only when each fits where it goes.
    r.put(inv(FEET_SLOT), st("minecraft:diamond_boots", 1));
    r.reject_swap(inv(FEET_SLOT), inv(HEAD_SLOT));
    // The cursor accepts anything.
    r.swap(inv(HEAD_SLOT), Slot::Cursor);
    assert_eq!(r.cursor(), st("minecraft:diamond_helmet", 1));
    assert_eq!(r.at(HEAD_SLOT), None);
}

#[test]
fn swap_of_two_full_stacks() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 64));
    r.put(inv(1), st("minecraft:dirt", 64));
    r.swap(inv(0), inv(1));
    assert_eq!(
        (r.at(0), r.at(1)),
        (st("minecraft:dirt", 64), st("minecraft:stone", 64))
    );
}

// ---------------------------------------------------------------------------------------------
// DropItems
// ---------------------------------------------------------------------------------------------

#[test]
fn drop_part_or_all_of_a_stack() {
    let (mut r, log) = Rig::scripted(GameMode::Survival, |_, _| {});
    r.put(inv(4), st("minecraft:stone", 10));
    r.act(ClientAction::DropItems {
        from: inv(4),
        count: 3,
    });
    assert_eq!(r.at(4), st("minecraft:stone", 7));
    assert_eq!(r.thrown(), vec![stack("minecraft:stone", 3)]);
    assert_eq!(count(&log, "drop"), 1);
    r.act(ClientAction::DropItems {
        from: inv(4),
        count: 7,
    });
    assert_eq!(r.at(4), None);
    // (Equal stacks that lie close together merge; the total is what counts.)
    assert_eq!(
        r.thrown().iter().map(|s| u32::from(s.count)).sum::<u32>(),
        10
    );
    assert_eq!(count(&log, "drop"), 2);
}

#[test]
fn drop_rejects_bad_counts_empty_slots_and_non_slots() {
    let (mut r, log) = Rig::scripted(GameMode::Survival, |_, _| {});
    r.put(inv(4), st("minecraft:stone", 10));
    for (from, n) in [
        (inv(4), 0),
        (inv(4), 11),
        (inv(4), 255),
        (inv(5), 1),
        (inv(41), 1),
        (Slot::CraftResult, 1),
        (Slot::Container(0), 1),
        (Slot::Craft(4), 1),
        (Slot::Cursor, 1),
    ] {
        r.reject(ClientAction::DropItems { from, count: n }, &[from]);
    }
    assert!(r.g.items.is_empty());
    assert_eq!(count(&log, "drop"), 0);
}

#[test]
fn drop_from_the_cursor_the_grid_and_an_armor_slot() {
    let mut r = survival();
    r.put(Slot::Cursor, st("minecraft:dirt", 5));
    r.put(Slot::Craft(1), st("minecraft:stone", 2));
    r.put(inv(HEAD_SLOT), st("minecraft:diamond_helmet", 1));
    r.act(ClientAction::DropItems {
        from: Slot::Cursor,
        count: 5,
    });
    r.act(ClientAction::DropItems {
        from: Slot::Craft(1),
        count: 1,
    });
    r.act(ClientAction::DropItems {
        from: inv(HEAD_SLOT),
        count: 1,
    });
    assert_eq!(r.cursor(), None);
    assert_eq!(r.craft_slot(1), st("minecraft:stone", 1));
    assert_eq!(r.at(HEAD_SLOT), None);
    assert_eq!(r.g.items.len(), 3);
}

#[test]
fn drops_are_limited_to_eight_per_tick() {
    let mut r = survival();
    assert_eq!(MAX_DROPS_PER_TICK, 8);
    r.put(inv(0), st("minecraft:stone", 30));
    let burst = || -> Vec<ClientAction> {
        (0..12)
            .map(|_| ClientAction::DropItems {
                from: inv(0),
                count: 1,
            })
            .collect()
    };
    r.acts(burst());
    assert_eq!(r.g.items.len(), 8);
    assert_eq!(r.at(0), st("minecraft:stone", 22));
    // The budget is per tick.
    r.acts(burst());
    assert_eq!(
        r.thrown().iter().map(|s| u32::from(s.count)).sum::<u32>(),
        16
    );
    assert_eq!(r.at(0), st("minecraft:stone", 14));
}

#[test]
fn a_cancelled_drop_leaves_the_slot_alone() {
    let (mut r, _log) = Rig::scripted(GameMode::Survival, |_, e| {
        if let Event::InventoryAction { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    r.put(inv(0), st("minecraft:stone", 10));
    r.reject(
        ClientAction::DropItems {
            from: inv(0),
            count: 3,
        },
        &[inv(0)],
    );
    assert!(r.g.items.is_empty());
}

#[test]
fn a_cancelled_drop_item_event_leaves_the_slot_alone() {
    let (mut r, _log) = Rig::scripted(GameMode::Survival, |_, e| {
        if let Event::PlayerDropItem { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    r.put(inv(0), st("minecraft:stone", 10));
    r.reject(
        ClientAction::DropItems {
            from: inv(0),
            count: 3,
        },
        &[inv(0)],
    );
    assert!(r.g.items.is_empty());
}

// ---------------------------------------------------------------------------------------------
// creative
// ---------------------------------------------------------------------------------------------

fn creative_set(r: &mut Rig, slot: Slot, item: Stack) -> Vec<ViewUpdate> {
    r.act(ClientAction::CreativeSetSlot { slot, item })
}

#[test]
fn creative_set_slot_puts_items_out_of_thin_air_and_clears() {
    let (mut r, log) = Rig::scripted(GameMode::Creative, |_, _| {});
    creative_set(&mut r, inv(2), st("minecraft:stone", 64));
    assert_eq!(r.at(2), st("minecraft:stone", 64));
    creative_set(&mut r, Slot::Cursor, st("minecraft:ender_pearl", 16));
    assert_eq!(r.cursor(), st("minecraft:ender_pearl", 16));
    creative_set(&mut r, inv(2), None);
    assert_eq!(r.at(2), None);
    creative_set(&mut r, inv(OFFHAND_SLOT), st("minecraft:dirt", 1));
    assert_eq!(r.at(OFFHAND_SLOT), st("minecraft:dirt", 1));
    assert_eq!(count(&log, "inventory"), 4);
}

#[test]
fn creative_set_slot_is_refused_outside_creative_mode() {
    for mode in [GameMode::Survival, GameMode::Adventure, GameMode::Spectator] {
        let mut r = Rig::new(mode);
        r.put(inv(6), st("minecraft:stone", 7));
        r.reject(
            ClientAction::CreativeSetSlot {
                slot: inv(6),
                item: st("minecraft:stone", 64),
            },
            &[inv(6)],
        );
        r.reject(
            ClientAction::CreativeSetSlot {
                slot: inv(7),
                item: st("minecraft:stone", 64),
            },
            &[inv(7)],
        );
        r.reject(
            ClientAction::CreativeSetSlot {
                slot: inv(6),
                item: None,
            },
            &[inv(6)],
        );
    }
}

#[test]
fn creative_set_slot_only_reaches_inventory_and_cursor() {
    let mut r = creative();
    for slot in [Slot::CraftResult, Slot::Container(0)] {
        r.reject(
            ClientAction::CreativeSetSlot {
                slot,
                item: st("minecraft:stone", 1),
            },
            &[slot],
        );
    }
    // Nonexistent slots: nothing changes and there is nothing to correct.
    for slot in [inv(41), inv(200), inv(255), Slot::Craft(4)] {
        let updates = r.reject(
            ClientAction::CreativeSetSlot {
                slot,
                item: st("minecraft:stone", 1),
            },
            &[slot],
        );
        assert!(set_slots(&updates).is_empty());
    }
}

#[test]
fn creative_set_slot_fills_the_crafting_grid_and_updates_the_result() {
    let mut r = creative();
    for n in 0..4 {
        creative_set(&mut r, Slot::Craft(n), st("minecraft:oak_planks", 20));
    }
    assert_eq!(r.craft_slot(0), st("minecraft:oak_planks", 20));
    assert_eq!(r.result(), st("minecraft:crafting_table", 1));
    // The 2 x 2 grid has no fifth cell.
    r.reject(
        ClientAction::CreativeSetSlot {
            slot: Slot::Craft(4),
            item: st("minecraft:oak_planks", 1),
        },
        &[Slot::Craft(4)],
    );
}

#[test]
fn creative_set_slot_validates_the_stack() {
    let mut r = creative();
    let stone = item_id("minecraft:stone");
    let pickaxe = item_id("minecraft:diamond_pickaxe");
    let max_damage = composter_data::items::max_damage(pickaxe);
    let many: Vec<_> = (0..65u16)
        .map(|i| Enchantment {
            id: i % 30,
            level: 1,
        })
        .collect();
    let bad: Vec<(&str, ItemStack)> = vec![
        (
            "unknown item",
            ItemStack::new(composter_data::items::ITEM_COUNT, 1),
        ),
        ("huge item id", ItemStack::new(u32::MAX, 1)),
        ("count 0", ItemStack::new(stone, 0)),
        ("count over the stack size", ItemStack::new(stone, 65)),
        ("count 255", ItemStack::new(stone, 255)),
        ("pearls over 16", stack("minecraft:ender_pearl", 17)),
        ("tools do not stack", stack("minecraft:diamond_pickaxe", 2)),
        (
            "damage on an undamageable item",
            ItemStack {
                damage: 1,
                ..stack("minecraft:stone", 1)
            },
        ),
        (
            "damage at the maximum",
            ItemStack {
                damage: max_damage,
                ..stack("minecraft:diamond_pickaxe", 1)
            },
        ),
        (
            "damage beyond the maximum",
            ItemStack {
                damage: u16::MAX,
                ..stack("minecraft:diamond_pickaxe", 1)
            },
        ),
        (
            "enchantment id out of range",
            enchanted(composter_data::enchantments::COUNT as u16, 1),
        ),
        ("enchantment id huge", enchanted(u16::MAX, 1)),
        ("enchantment level 0", enchanted(0, 0)),
        (
            "duplicate enchantment",
            with_meta(
                "minecraft:diamond_pickaxe",
                1,
                ItemMeta {
                    enchantments: vec![
                        Enchantment { id: 0, level: 1 },
                        Enchantment { id: 0, level: 2 },
                    ],
                    ..ItemMeta::default()
                },
            ),
        ),
        (
            "65 enchantments",
            with_meta(
                "minecraft:diamond_pickaxe",
                1,
                ItemMeta {
                    enchantments: many,
                    ..ItemMeta::default()
                },
            ),
        ),
        (
            "name of 257 characters",
            with_meta(
                "minecraft:stone",
                1,
                ItemMeta {
                    custom_name: Some("n".repeat(257)),
                    ..ItemMeta::default()
                },
            ),
        ),
        (
            "65 lore lines",
            with_meta(
                "minecraft:stone",
                1,
                ItemMeta {
                    lore: vec!["l".into(); 65],
                    ..ItemMeta::default()
                },
            ),
        ),
        (
            "lore line of 257 characters",
            with_meta(
                "minecraft:stone",
                1,
                ItemMeta {
                    lore: vec!["l".repeat(257)],
                    ..ItemMeta::default()
                },
            ),
        ),
    ];
    for (what, item) in bad {
        for slot in [inv(2), Slot::Cursor] {
            let before = r.snap();
            let updates = creative_set(&mut r, slot, Some(item.clone()));
            assert_eq!(r.snap(), before, "{what} was accepted into {slot:?}");
            assert!(
                set_slots(&updates).iter().any(|(s, _)| *s == slot),
                "{what}: the client's guess is corrected"
            );
        }
    }
    // The limits themselves are valid.
    let good: Vec<ItemStack> = vec![
        stack("minecraft:stone", 64),
        stack("minecraft:ender_pearl", 16),
        ItemStack {
            damage: max_damage - 1,
            ..stack("minecraft:diamond_pickaxe", 1)
        },
        enchanted(0, 1),
        enchanted((composter_data::enchantments::COUNT - 1) as u16, 1),
        with_meta(
            "minecraft:stone",
            1,
            ItemMeta {
                custom_name: Some("n".repeat(256)),
                ..ItemMeta::default()
            },
        ),
        with_meta(
            "minecraft:stone",
            1,
            ItemMeta {
                custom_name: Some("é".repeat(256)),
                ..ItemMeta::default()
            },
        ),
        with_meta(
            "minecraft:stone",
            1,
            ItemMeta {
                lore: vec!["l".repeat(256); 64],
                ..ItemMeta::default()
            },
        ),
        with_meta(
            "minecraft:stone",
            1,
            ItemMeta {
                unbreakable: true,
                ..ItemMeta::default()
            },
        ),
    ];
    for item in good {
        creative_set(&mut r, inv(3), Some(item.clone()));
        assert_eq!(r.at(3), Some(item));
    }
}

#[test]
fn creative_set_slot_normalises_default_meta() {
    let mut r = creative();
    let mut s = stack("minecraft:stone", 3);
    s.meta = Some(Arc::new(ItemMeta::default()));
    creative_set(&mut r, inv(0), Some(s));
    let got = r.at(0).unwrap();
    assert_eq!(got.meta, None, "an all-default meta is stored as None");
    assert_eq!(got, stack("minecraft:stone", 3));
    // It then stacks with a plain stack.
    r.put(inv(1), st("minecraft:stone", 3));
    r.mv(inv(0), inv(1), 3);
    assert_eq!(r.at(1), st("minecraft:stone", 6));
}

#[test]
fn a_cancelled_creative_set_slot_sends_the_truth() {
    let (mut r, _log) = Rig::scripted(GameMode::Creative, |_, e| {
        if let Event::InventoryAction { op, cancelled, .. } = e {
            assert!(matches!(op, InventoryOp::CreativeSet { .. }));
            *cancelled = true;
        }
    });
    r.reject(
        ClientAction::CreativeSetSlot {
            slot: inv(3),
            item: st("minecraft:stone", 1),
        },
        &[inv(3)],
    );
}

#[test]
fn creative_set_slot_is_refused_when_the_extension_ends_creative_mode_meanwhile() {
    let (mut r, _log) = Rig::scripted(GameMode::Creative, |api, e| {
        if let Event::InventoryAction { player, .. } = e {
            api.set_game_mode(*player, GameMode::Survival);
        }
    });
    r.reject(
        ClientAction::CreativeSetSlot {
            slot: inv(3),
            item: st("minecraft:stone", 1),
        },
        &[inv(3)],
    );
    assert_eq!(r.at(3), None);
}

#[test]
fn creative_drop_throws_a_validated_stack_with_a_budget() {
    let (mut r, log) = Rig::scripted(GameMode::Creative, |_, _| {});
    r.act(ClientAction::CreativeDrop(stack("minecraft:stone", 40)));
    assert_eq!(r.thrown(), vec![stack("minecraft:stone", 40)]);
    assert_eq!(count(&log, "drop"), 1);
    assert_eq!(r.total("minecraft:stone"), 0, "out of thin air");
    // Invalid stacks are ignored silently (the client predicted nothing).
    for bad in [
        ItemStack::new(item_id("minecraft:stone"), 0),
        ItemStack::new(item_id("minecraft:stone"), 255),
        ItemStack::new(composter_data::items::ITEM_COUNT, 1),
        ItemStack {
            damage: 5,
            ..stack("minecraft:stone", 1)
        },
    ] {
        r.act(ClientAction::CreativeDrop(bad));
    }
    assert_eq!(r.g.items.len(), 1);
    assert_eq!(count(&log, "drop"), 1);
    // The budget.
    let actions: Vec<_> = (0..20)
        .map(|_| ClientAction::CreativeDrop(stack("minecraft:dirt", 1)))
        .collect();
    r.acts(actions);
    assert_eq!(r.g.items.len(), 1 + 8);
}

#[test]
fn creative_drop_is_ignored_outside_creative_mode() {
    for mode in [GameMode::Survival, GameMode::Adventure, GameMode::Spectator] {
        let mut r = Rig::new(mode);
        r.act(ClientAction::CreativeDrop(stack("minecraft:stone", 1)));
        assert!(r.g.items.is_empty(), "{mode:?}");
    }
}

#[test]
fn a_cancelled_creative_drop_throws_nothing() {
    let (mut r, _log) = Rig::scripted(GameMode::Creative, |_, e| {
        if let Event::PlayerDropItem { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    r.act(ClientAction::CreativeDrop(stack("minecraft:stone", 1)));
    assert!(r.g.items.is_empty());
}

// ---------------------------------------------------------------------------------------------
// held slot
// ---------------------------------------------------------------------------------------------

#[test]
fn set_held_slot_accepts_hotbar_slots_without_an_answer() {
    let (mut r, log) = Rig::scripted(GameMode::Survival, |_, _| {});
    for slot in [1u8, 8, 0] {
        let updates = r.act(ClientAction::SetHeldSlot(slot));
        assert_eq!(player(&r.g, &r.c).held, slot);
        assert!(
            updates
                .iter()
                .all(|u| !matches!(u, ViewUpdate::HeldSlot(_))),
            "the client already switched"
        );
    }
    assert_eq!(count(&log, "held"), 3);
    // Selecting the selected slot is nothing: no event, no answer.
    let updates = r.act(ClientAction::SetHeldSlot(0));
    assert!(updates.is_empty());
    assert_eq!(count(&log, "held"), 3);
}

#[test]
fn set_held_slot_beyond_the_hotbar_is_answered_with_the_truth() {
    let (mut r, log) = Rig::scripted(GameMode::Survival, |_, _| {});
    r.act(ClientAction::SetHeldSlot(4));
    for bad in [9u8, 10, 40, 41, 255] {
        let updates = r.act(ClientAction::SetHeldSlot(bad));
        assert_eq!(player(&r.g, &r.c).held, 4);
        assert!(
            updates.iter().any(|u| matches!(u, ViewUpdate::HeldSlot(4))),
            "slot {bad}"
        );
    }
    assert_eq!(count(&log, "held"), 1, "no event for invalid slots");
}

#[test]
fn a_cancelled_held_slot_change_is_corrected() {
    let (mut r, log) = Rig::scripted(GameMode::Survival, |_, e| {
        if let Event::PlayerHeldSlot {
            from,
            to,
            cancelled,
            ..
        } = e
        {
            assert_eq!((*from, *to), (0, 5));
            *cancelled = true;
        }
    });
    let updates = r.act(ClientAction::SetHeldSlot(5));
    assert_eq!(player(&r.g, &r.c).held, 0);
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::HeldSlot(0))));
    assert_eq!(count(&log, "held"), 1);
}

#[test]
fn an_extension_that_moves_the_selection_itself_wins() {
    let (mut r, _log) = Rig::scripted(GameMode::Survival, |api, e| {
        if let Event::PlayerHeldSlot { player, .. } = e {
            api.set_held_slot(*player, 7);
        }
    });
    let updates = r.act(ClientAction::SetHeldSlot(5));
    assert_eq!(player(&r.g, &r.c).held, 7);
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::HeldSlot(7))));
}

#[test]
fn observers_see_the_item_in_hand_and_the_armor_change() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    give(&mut g, &a, inv(0), st("minecraft:stone", 1));
    give(&mut g, &a, inv(1), st("minecraft:dirt", 1));
    step(&mut g);
    a.drain();
    b.drain();
    a.send(ClientAction::SetHeldSlot(1));
    step(&mut g);
    let equipment = |updates: &[ViewUpdate]| -> Vec<(EquipmentSlot, Stack)> {
        updates
            .iter()
            .filter_map(|u| match u {
                ViewUpdate::EntityEquipment { slot, item, .. } => Some((*slot, item.clone())),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        equipment(&b.drain()),
        vec![(EquipmentSlot::MainHand, st("minecraft:dirt", 1))]
    );
    assert!(equipment(&a.drain()).is_empty(), "never about oneself");
    give(&mut g, &a, inv(2), st("minecraft:diamond_helmet", 1));
    a.send(ClientAction::MoveItems {
        from: inv(2),
        to: inv(HEAD_SLOT),
        count: 1,
    });
    step(&mut g);
    assert_eq!(
        equipment(&b.drain()),
        vec![(EquipmentSlot::Head, st("minecraft:diamond_helmet", 1))]
    );
}

// ---------------------------------------------------------------------------------------------
// CloseContainer
// ---------------------------------------------------------------------------------------------

#[test]
fn closing_returns_cursor_and_grid_to_the_inventory() {
    let (mut r, log) = Rig::scripted(GameMode::Survival, |_, _| {});
    r.put(inv(3), st("minecraft:stone", 60));
    r.put(Slot::Cursor, st("minecraft:stone", 10));
    r.put(Slot::Craft(0), st("minecraft:dirt", 2));
    r.put(Slot::Craft(3), st("minecraft:diamond_helmet", 1));
    let updates = r.act(ClientAction::CloseContainer);
    assert_eq!(count(&log, "container_close"), 1);
    assert_eq!(r.cursor(), None);
    assert!((0..4).all(|n| r.craft_slot(n).is_none()));
    assert_eq!(r.result(), None);
    // The cursor merges into the existing stack first, the rest takes the first empty slot.
    assert_eq!(r.at(3), st("minecraft:stone", 64));
    assert_eq!(r.at(0), st("minecraft:stone", 6));
    assert_eq!(r.at(1), st("minecraft:dirt", 2));
    assert_eq!(r.at(2), st("minecraft:diamond_helmet", 1));
    assert!(r.g.items.is_empty());
    assert!(updates.iter().any(|u| matches!(
        u,
        ViewUpdate::SetSlot {
            slot: Slot::Cursor,
            item: None
        }
    )));
    // Closing with nothing to return is quiet but still an event.
    let updates = r.act(ClientAction::CloseContainer);
    assert!(set_slots(&updates).is_empty());
    assert_eq!(count(&log, "container_close"), 2);
}

#[test]
fn closing_throws_what_does_not_fit() {
    let mut r = survival();
    r.fill_main("minecraft:stone");
    r.put(Slot::Cursor, st("minecraft:dirt", 5));
    r.put(Slot::Craft(1), st("minecraft:oak_log", 3));
    r.put(Slot::Craft(2), st("minecraft:stone", 10));
    r.act(ClientAction::CloseContainer);
    assert_eq!(r.cursor(), None);
    assert_eq!(r.craft_slot(1), None);
    // The stone has no room either (all 36 slots hold a full stack of it).
    let mut lying = r.thrown();
    lying.sort_by_key(|s| s.item);
    let mut want = vec![
        stack("minecraft:dirt", 5),
        stack("minecraft:oak_log", 3),
        stack("minecraft:stone", 10),
    ];
    want.sort_by_key(|s| s.item);
    assert_eq!(lying, want);
}

#[test]
fn a_partial_return_throws_only_the_overflow() {
    let mut r = survival();
    r.fill_main("minecraft:stone");
    r.put(inv(10), st("minecraft:dirt", 60));
    r.put(Slot::Cursor, st("minecraft:dirt", 10));
    r.act(ClientAction::CloseContainer);
    assert_eq!(r.at(10), st("minecraft:dirt", 64));
    assert_eq!(r.thrown(), vec![stack("minecraft:dirt", 6)]);
}

// ---------------------------------------------------------------------------------------------
// spectators and players that are not ready
// ---------------------------------------------------------------------------------------------

#[test]
fn a_spectator_cannot_use_the_inventory() {
    let mut r = Rig::new(GameMode::Spectator);
    r.put(inv(0), st("minecraft:stone", 10));
    r.put(Slot::Craft(0), st("minecraft:oak_log", 1));
    r.reject_move(inv(0), inv(1), 1);
    r.reject_swap(inv(0), inv(1));
    r.reject(
        ClientAction::DropItems {
            from: inv(0),
            count: 1,
        },
        &[inv(0)],
    );
    r.reject(
        ClientAction::CreativeSetSlot {
            slot: inv(2),
            item: st("minecraft:stone", 1),
        },
        &[inv(2)],
    );
    let updates = r.reject(
        ClientAction::Craft { times: 1, to: None },
        &[Slot::CraftResult, Slot::Cursor, Slot::Craft(0)],
    );
    assert!(!set_slots(&updates).is_empty());
    r.act(ClientAction::CreativeDrop(stack("minecraft:stone", 1)));
    assert!(r.g.items.is_empty());
}

#[test]
fn a_player_who_has_not_finished_loading_cannot_use_the_inventory() {
    let mut g = game(4, 4);
    let c = join(&mut g, "alice", 2);
    let mut r = Rig::from(g, c);
    r.put(inv(0), st("minecraft:stone", 10));
    // No `Loaded` yet: the client is still in the loading screen.
    r.reject_move(inv(0), inv(1), 1);
}

// ---------------------------------------------------------------------------------------------
// crafting
// ---------------------------------------------------------------------------------------------

#[test]
fn the_result_follows_every_change_of_the_grid() {
    let mut r = survival();
    assert_eq!(r.result(), None);
    // A log makes four planks.
    r.put(inv(0), st("minecraft:oak_log", 5));
    let updates = r.mv(inv(0), Slot::Craft(3), 1);
    assert_eq!(r.result(), planks(4));
    assert!(set_slots(&updates).contains(&(Slot::CraftResult, planks(4))));
    // The same recipe in another cell (the grid is trimmed).
    r.mv(Slot::Craft(3), Slot::Craft(0), 1);
    assert_eq!(r.result(), planks(4));
    // A second ingredient changes it: log + log matches nothing.
    let updates = r.mv(inv(0), Slot::Craft(1), 1);
    assert_eq!(r.result(), None);
    assert!(set_slots(&updates).contains(&(Slot::CraftResult, None)));
    // Removing it brings the recipe back.
    r.mv(Slot::Craft(1), inv(0), 1);
    assert_eq!(r.result(), planks(4));
    // Two planks in one cell match nothing.
    r.put(Slot::Cursor, st("minecraft:oak_planks", 2));
    r.swap(Slot::Cursor, Slot::Craft(0));
    // A lone plank is a button, however many are in the cell.
    assert_eq!(r.result(), st("minecraft:oak_button", 1));
    r.mv(Slot::Craft(0), Slot::Craft(2), 1);
    // Planks in cells 0 and 2 (a vertical pair) make sticks.
    assert_eq!(r.result(), st("minecraft:stick", 4));
    // Dropping and closing recompute too.
    r.act(ClientAction::DropItems {
        from: Slot::Craft(2),
        count: 1,
    });
    assert_eq!(r.result(), st("minecraft:oak_button", 1));
    r.act(ClientAction::CloseContainer);
    assert_eq!(r.result(), None);
    // Server-side changes as well.
    let uuid = r.c.uuid;
    assert!(CoreApi::set_slot(
        &mut r.g,
        uuid,
        Slot::Craft(2),
        st("minecraft:oak_log", 1)
    ));
    r.tick();
    assert_eq!(r.result(), planks(4));
    assert!(CoreApi::set_slot(&mut r.g, uuid, Slot::Craft(2), None));
    r.tick();
    assert_eq!(r.result(), None);
}

#[test]
fn craft_once_puts_the_result_into_the_inventory_and_eats_one_of_each() {
    let mut r = survival();
    r.put(Slot::Craft(0), st("minecraft:oak_log", 3));
    assert_eq!(r.result(), planks(4));
    r.act(ClientAction::Craft { times: 1, to: None });
    assert_eq!(r.at(0), planks(4));
    assert_eq!(r.craft_slot(0), st("minecraft:oak_log", 2));
    assert_eq!(r.result(), planks(4), "still a log in the grid");
    // The last one empties the cell and the result.
    r.act(ClientAction::Craft { times: 1, to: None });
    r.act(ClientAction::Craft { times: 1, to: None });
    assert_eq!(r.craft_slot(0), None);
    assert_eq!(r.result(), None);
    assert_eq!(r.at(0), planks(12));
    r.reject_craft(1, None);
}

#[test]
fn recipe_placement_uses_only_unlocked_unspecialised_inputs_and_preserves_the_total() {
    let mut r = survival();
    let click = || ClientAction::RecipeBookClick {
        recipe: "minecraft:stick".into(),
        shift: true,
    };
    let keep = Some(named("minecraft:oak_planks", 8, "keepsake"));
    r.put(inv(0), keep.clone());
    r.put(inv(1), planks(3));
    r.put(inv(2), planks(5));
    let i = index_of(&r.g, &r.c);
    r.g.change_recipe_book(i, &["minecraft:stick"], false);
    r.act(click());
    assert_eq!(r.result(), None);
    assert_eq!(r.at(1), planks(3));
    r.g.change_recipe_book(i, &["minecraft:stick"], true);
    r.act(click());
    assert_eq!(r.at(0), keep);
    assert_eq!(r.at(1), None);
    assert_eq!(r.at(2), None);
    assert_eq!(r.craft_slot(0), planks(4));
    assert_eq!(r.craft_slot(2), planks(4));
    assert_eq!(r.result(), st("minecraft:stick", 4));
    r.act(click());
    assert_eq!(r.total("minecraft:oak_planks"), 16);
}

#[test]
fn recipe_placement_cannot_clear_a_grid_into_a_full_inventory() {
    let mut r = survival();
    r.fill_main("minecraft:stone");
    r.put(Slot::Craft(2), planks(3));
    let i = index_of(&r.g, &r.c);
    r.g.change_recipe_book(i, &["minecraft:stick"], true);
    r.act(ClientAction::RecipeBookClick {
        recipe: "minecraft:stick".into(),
        shift: false,
    });
    assert_eq!(r.craft_slot(2), planks(3));
    assert_eq!(r.craft_slot(0), None);
    assert_eq!(r.total("minecraft:oak_planks"), 3);
}

#[test]
fn recipe_book_rechecks_destination_after_plugin_changes_it() {
    use crate::crafting::{CraftRequest, CraftSlot};
    let (mut r, _) = Rig::scripted(GameMode::Survival, |api, event| {
        if let Event::InventoryAction {
            player,
            op: InventoryOp::Craft { .. },
            ..
        } = event
        {
            api.set_slot(*player, inv(12), st("minecraft:cobblestone", 1));
        }
    });
    r.put(inv(0), st("minecraft:oak_log", 2));
    let request = CraftRequest {
        recipe: composter_data::recipes::by_name("minecraft:oak_planks")
            .unwrap()
            .id,
        times: 2,
        automatic: true,
        grid_width: 2,
        inputs: vec![CraftSlot {
            slot: inv(0),
            count: 2,
            before: r.at(0),
        }],
        outputs: vec![CraftSlot {
            slot: inv(12),
            count: 8,
            before: None,
        }],
    };
    let index = index_of(&r.g, &r.c);
    r.g.craft_recipe(index, &request);
    r.tick();
    assert_eq!(r.at(0), st("minecraft:oak_log", 2));
    assert_eq!(r.at(12), st("minecraft:cobblestone", 1));
    assert_eq!(r.total("minecraft:oak_planks"), 0);
}

#[test]
fn craft_many_is_limited_by_the_ingredients() {
    let mut r = survival();
    r.put(Slot::Craft(1), st("minecraft:oak_log", 3));
    r.act(ClientAction::Craft {
        times: 255,
        to: None,
    });
    assert_eq!(r.total("minecraft:oak_planks"), 12);
    assert_eq!(r.craft_slot(1), None);
    // Exactly the requested number when there is more to take.
    r.put(Slot::Craft(1), st("minecraft:oak_log", 10));
    r.act(ClientAction::Craft { times: 2, to: None });
    assert_eq!(r.craft_slot(1), st("minecraft:oak_log", 8));
    assert_eq!(r.total("minecraft:oak_planks"), 12 + 8);
}

#[test]
fn craft_many_is_limited_by_the_room() {
    let mut r = survival();
    r.fill_main("minecraft:stone");
    r.put(inv(20), planks(60));
    r.put(inv(21), None);
    r.put(Slot::Craft(0), st("minecraft:oak_log", 40));
    // Room for 4 planks in slot 20 and 64 in slot 21 = 68 = 17 crafts. Three are asked for.
    r.act(ClientAction::Craft { times: 3, to: None });
    assert_eq!(r.at(20), planks(64));
    assert_eq!(r.at(21), planks(8));
    assert_eq!(r.craft_slot(0), st("minecraft:oak_log", 37));
    // Asking for far more makes exactly as many as fit: 56 free places = 14 crafts.
    r.act(ClientAction::Craft {
        times: 255,
        to: None,
    });
    assert_eq!(r.at(21), planks(64));
    assert_eq!(r.craft_slot(0), st("minecraft:oak_log", 37 - 14));
    // No room at all: rejected, nothing is lost.
    r.reject_craft(1, None);
    assert_eq!(r.craft_slot(0), st("minecraft:oak_log", 23));
    assert!(r.g.items.is_empty());
}

#[test]
fn craft_with_times_zero_or_without_a_recipe_is_rejected() {
    let mut r = survival();
    r.put(Slot::Craft(0), st("minecraft:oak_log", 3));
    r.reject_craft(0, None);
    r.put(Slot::Craft(0), st("minecraft:diamond_pickaxe", 1));
    assert_eq!(r.result(), None);
    r.reject_craft(1, None);
    r.put(Slot::Craft(0), None);
    r.reject_craft(5, None);
}

#[test]
fn craft_into_the_cursor_stacks_on_it() {
    let mut r = survival();
    r.put(Slot::Craft(0), st("minecraft:oak_log", 3));
    r.act(ClientAction::Craft {
        times: 1,
        to: Some(Slot::Cursor),
    });
    assert_eq!(r.cursor(), planks(4));
    r.act(ClientAction::Craft {
        times: 1,
        to: Some(Slot::Cursor),
    });
    assert_eq!(r.cursor(), planks(8));
    // Another item on the cursor blocks it.
    r.put(Slot::Cursor, st("minecraft:stone", 1));
    r.reject_craft(1, Some(Slot::Cursor));
    // A full cursor takes nothing more.
    r.put(Slot::Cursor, planks(62));
    r.reject_craft(1, Some(Slot::Cursor));
    r.put(Slot::Cursor, planks(60));
    r.put(Slot::Craft(0), st("minecraft:oak_log", 5));
    r.act(ClientAction::Craft {
        times: 5,
        to: Some(Slot::Cursor),
    });
    assert_eq!(r.cursor(), planks(64), "one craft fit");
    assert_eq!(r.craft_slot(0), st("minecraft:oak_log", 4));
}

#[test]
fn craft_into_a_specific_inventory_slot_must_stack() {
    let mut r = survival();
    r.put(Slot::Craft(0), st("minecraft:oak_log", 6));
    r.act(ClientAction::Craft {
        times: 1,
        to: Some(inv(7)),
    });
    assert_eq!(r.at(7), planks(4));
    r.act(ClientAction::Craft {
        times: 1,
        to: Some(inv(7)),
    });
    assert_eq!(r.at(7), planks(8));
    r.put(inv(8), st("minecraft:stone", 1));
    r.reject_craft(1, Some(inv(8)));
    r.put(inv(9), planks(61));
    r.reject_craft(1, Some(inv(9)));
    // The off hand accepts planks, the armor slots do not.
    r.act(ClientAction::Craft {
        times: 1,
        to: Some(inv(OFFHAND_SLOT)),
    });
    assert_eq!(r.at(OFFHAND_SLOT), planks(4));
    r.reject_craft(1, Some(inv(HEAD_SLOT)));
}

#[test]
fn craft_destinations_that_cannot_receive_are_rejected() {
    let mut r = survival();
    r.put(Slot::Craft(0), st("minecraft:oak_log", 6));
    for to in [
        Slot::CraftResult,
        Slot::Craft(0),
        Slot::Craft(3),
        Slot::Craft(4),
        Slot::Container(0),
        inv(41),
        inv(255),
    ] {
        let before = r.snap();
        r.act(ClientAction::Craft {
            times: 1,
            to: Some(to),
        });
        assert_eq!(r.snap(), before, "{to:?}");
    }
    assert!(r.g.items.is_empty());
}

#[test]
fn craft_with_several_cells_and_a_larger_result() {
    let mut r = survival();
    // Four planks make a crafting table (all four cells).
    for n in 0..4 {
        r.put(Slot::Craft(n), planks(3));
    }
    assert_eq!(r.result(), st("minecraft:crafting_table", 1));
    r.act(ClientAction::Craft {
        times: 255,
        to: None,
    });
    assert_eq!(r.total("minecraft:crafting_table"), 3);
    assert!((0..4).all(|n| r.craft_slot(n).is_none()));
    // Sticks: two planks one above the other; the cells are consumed one each.
    r.put(Slot::Craft(0), planks(2));
    r.put(Slot::Craft(2), planks(3));
    assert_eq!(r.result(), st("minecraft:stick", 4));
    r.act(ClientAction::Craft {
        times: 255,
        to: None,
    });
    assert_eq!(r.total("minecraft:stick"), 8);
    assert_eq!(r.craft_slot(0), None);
    assert_eq!(r.craft_slot(2), planks(1));
    assert_eq!(
        r.result(),
        st("minecraft:oak_button", 1),
        "one plank is left"
    );
}

#[test]
fn craft_merges_into_existing_stacks_before_empty_slots_hotbar_first() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 1));
    r.put(inv(12), planks(62));
    r.put(Slot::Craft(0), st("minecraft:oak_log", 3));
    r.act(ClientAction::Craft { times: 1, to: None });
    // 2 into the existing stack, 2 into the first free slot.
    assert_eq!(r.at(12), planks(64));
    assert_eq!(r.at(1), planks(2));
}

#[test]
fn use_remainders_come_back_to_the_inventory() {
    let mut r = survival();
    let honey = item_id("minecraft:honey_bottle");
    assert_eq!(
        composter_data::items::use_remainder(honey),
        Some(item_id("minecraft:glass_bottle"))
    );
    r.put(Slot::Craft(0), st("minecraft:honey_bottle", 3));
    assert_eq!(r.result(), st("minecraft:sugar", 3));
    r.act(ClientAction::Craft { times: 2, to: None });
    assert_eq!(r.total("minecraft:sugar"), 6);
    assert_eq!(r.total("minecraft:glass_bottle"), 2);
    assert_eq!(r.craft_slot(0), st("minecraft:honey_bottle", 1));
    // Four bottles in the four cells make a honey block and give four bottles back.
    let mut r = survival();
    for n in 0..4 {
        r.put(Slot::Craft(n), st("minecraft:honey_bottle", 1));
    }
    assert_eq!(r.result(), st("minecraft:honey_block", 1));
    r.act(ClientAction::Craft { times: 1, to: None });
    assert_eq!(r.total("minecraft:honey_block"), 1);
    assert_eq!(r.total("minecraft:glass_bottle"), 4);
    assert_eq!(r.total("minecraft:honey_bottle"), 0);
}

#[test]
fn a_remainder_that_does_not_fit_is_thrown() {
    let mut r = survival();
    r.fill_main("minecraft:stone");
    r.put(inv(5), None);
    r.put(Slot::Craft(0), st("minecraft:honey_bottle", 1));
    r.act(ClientAction::Craft { times: 1, to: None });
    // The sugar took the only free slot; the bottle had nowhere to go.
    assert_eq!(r.at(5), st("minecraft:sugar", 3));
    assert_eq!(r.thrown(), vec![stack("minecraft:glass_bottle", 1)]);
    assert_eq!(r.craft_slot(0), None);
}

#[test]
fn a_grid_changed_by_the_extension_during_the_event_is_not_crafted() {
    // Removing the ingredient: nothing may come out.
    let (mut r, _log) = Rig::scripted(GameMode::Survival, |api, e| {
        if let Event::InventoryAction {
            player,
            op: InventoryOp::Craft { .. },
            ..
        } = e
        {
            api.set_slot(*player, Slot::Craft(0), None);
        }
    });
    r.put(Slot::Craft(0), st("minecraft:oak_log", 3));
    r.act(ClientAction::Craft { times: 1, to: None });
    assert_eq!(r.total("minecraft:oak_planks"), 0, "no free items");
    assert_eq!(r.craft_slot(0), None);
    assert_eq!(r.result(), None);

    // Changing to another recipe: rejected too, and the grid stays as the extension left it.
    let (mut r, _log) = Rig::scripted(GameMode::Survival, |api, e| {
        if let Event::InventoryAction {
            player,
            op: InventoryOp::Craft { .. },
            ..
        } = e
        {
            api.set_slot(
                *player,
                Slot::Craft(0),
                Some(stack("minecraft:oak_planks", 2)),
            );
            api.set_slot(
                *player,
                Slot::Craft(2),
                Some(stack("minecraft:oak_planks", 2)),
            );
        }
    });
    r.put(Slot::Craft(0), st("minecraft:oak_log", 3));
    r.act(ClientAction::Craft { times: 1, to: None });
    assert_eq!(r.total("minecraft:stick"), 0);
    assert_eq!(
        r.total("minecraft:oak_planks"),
        4,
        "only what the extension put there"
    );
    assert_eq!(r.craft_slot(0), planks(2));
}

#[test]
fn an_extension_that_only_changes_the_amount_does_not_break_the_craft() {
    let (mut r, _log) = Rig::scripted(GameMode::Survival, |api, e| {
        if let Event::InventoryAction {
            player,
            op: InventoryOp::Craft { .. },
            ..
        } = e
        {
            api.set_slot(*player, Slot::Craft(0), Some(stack("minecraft:oak_log", 1)));
        }
    });
    r.put(Slot::Craft(0), st("minecraft:oak_log", 3));
    r.act(ClientAction::Craft { times: 1, to: None });
    // The same recipe: crafted from what the grid holds now, once.
    assert_eq!(r.total("minecraft:oak_planks"), 4);
    assert_eq!(r.craft_slot(0), None);
}

#[test]
fn the_craft_event_carries_one_crafted_stack() {
    let seen: Arc<Mutex<Vec<InventoryOp>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let (mut r, _log) = Rig::scripted(GameMode::Survival, move |_, e| {
        if let Event::InventoryAction { op, .. } = e {
            sink.lock().unwrap().push(op.clone());
        }
    });
    r.put(Slot::Craft(0), st("minecraft:oak_log", 3));
    r.act(ClientAction::Craft {
        times: 3,
        to: Some(inv(10)),
    });
    // Nothing is left in the grid: no recipe, no event for the second action.
    r.reject_craft(255, None);
    let ops = seen.lock().unwrap().clone();
    assert_eq!(
        ops,
        vec![InventoryOp::Craft {
            times: 3,
            to: Some(inv(10)),
            result: stack("minecraft:oak_planks", 4)
        }]
    );
    assert_eq!(r.total("minecraft:oak_planks"), 12);
}

#[test]
fn a_cancelled_craft_leaves_everything_in_place() {
    let (mut r, _log) = Rig::scripted(GameMode::Survival, |_, e| {
        if let Event::InventoryAction { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    r.put(Slot::Craft(0), st("minecraft:oak_log", 3));
    r.reject_craft(1, None);
    assert_eq!(r.craft_slot(0), st("minecraft:oak_log", 3));
}

// ---------------------------------------------------------------------------------------------
// equipment items and the mirror under every kind of change
// ---------------------------------------------------------------------------------------------

#[test]
fn equipment_slots_of_the_wearable_items() {
    use composter_data::items::{EquipSlot, equipment_slot};
    let table = [
        ("minecraft:leather_helmet", EquipSlot::Head),
        ("minecraft:iron_helmet", EquipSlot::Head),
        ("minecraft:turtle_helmet", EquipSlot::Head),
        ("minecraft:carved_pumpkin", EquipSlot::Head),
        ("minecraft:player_head", EquipSlot::Head),
        ("minecraft:diamond_chestplate", EquipSlot::Chest),
        ("minecraft:elytra", EquipSlot::Chest),
        ("minecraft:netherite_leggings", EquipSlot::Legs),
        ("minecraft:chainmail_boots", EquipSlot::Feet),
    ];
    for (name, slot) in table {
        assert_eq!(equipment_slot(item_id(name)), Some(slot), "{name}");
    }
    for name in [
        "minecraft:stone",
        "minecraft:diamond_sword",
        "minecraft:apple",
    ] {
        assert_eq!(equipment_slot(item_id(name)), None, "{name}");
    }
    // The game honours it: each item goes into its slot and no other.
    let mut r = survival();
    let slots = [
        (EquipSlot::Head, HEAD_SLOT),
        (EquipSlot::Chest, CHEST_SLOT),
        (EquipSlot::Legs, LEGS_SLOT),
        (EquipSlot::Feet, FEET_SLOT),
    ];
    for (n, (name, want)) in table.iter().enumerate() {
        r.put(inv(n as u8), st(name, 1));
        for (equip, armor) in slots {
            if equip == *want {
                r.mv(inv(n as u8), inv(armor), 1);
                assert_eq!(r.at(armor), st(name, 1));
                r.mv(inv(armor), inv(n as u8), 1);
            } else {
                r.reject_move(inv(n as u8), inv(armor), 1);
            }
        }
    }
}

#[test]
fn every_kind_of_change_is_mirrored_by_set_slot() {
    let mut r = creative();
    // give_item and set_slot of the extension.
    let uuid = r.c.uuid;
    assert_eq!(
        CoreApi::give_item(&mut r.g, uuid, stack("minecraft:stone", 10)),
        Some(0)
    );
    r.tick();
    assert!(CoreApi::set_slot(
        &mut r.g,
        uuid,
        Slot::Cursor,
        st("minecraft:dirt", 3)
    ));
    assert!(CoreApi::set_slot(
        &mut r.g,
        uuid,
        Slot::Craft(1),
        st("minecraft:oak_log", 1)
    ));
    assert!(CoreApi::set_slot(
        &mut r.g,
        uuid,
        inv(HEAD_SLOT),
        st("minecraft:stone", 1)
    ));
    r.tick();
    assert_eq!(r.result(), planks(4));
    // Block placement consuming nothing in creative mode and one item in survival.
    r.act(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: BlockPos::new(1, -61, 0),
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    assert_eq!(
        r.g.block_at(BlockPos::new(1, -60, 0)),
        composter_data::items::block_state(item_id("minecraft:stone"))
    );
    assert_eq!(
        r.at(0),
        st("minecraft:stone", 10),
        "creative placing consumes nothing"
    );
    set_mode(&mut r.g, &r.c, GameMode::Survival);
    r.act(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: BlockPos::new(2, -61, 0),
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    assert_eq!(
        r.g.block_at(BlockPos::new(2, -60, 0)),
        composter_data::items::block_state(item_id("minecraft:stone"))
    );
    assert_eq!(r.at(0), st("minecraft:stone", 9));
    // Pickup, drop, close.
    let id =
        r.g.spawn_item_raw(
            Position {
                x: 0.5,
                y: -60.0,
                z: 0.5,
            },
            stack("minecraft:cobblestone", 7),
            Velocity::default(),
            0,
        )
        .unwrap();
    r.tick();
    assert!(!r.g.items.contains_key(&id));
    assert_eq!(r.total("minecraft:cobblestone"), 7);
    r.act(ClientAction::DropItems {
        from: inv(0),
        count: 9,
    });
    r.act(ClientAction::CloseContainer);
    assert_eq!(r.total("minecraft:dirt"), 3);
    assert_eq!(r.total("minecraft:oak_log"), 1);
}

#[test]
fn the_last_item_of_a_placed_stack_clears_the_slot() {
    let mut r = survival();
    r.put(inv(0), st("minecraft:stone", 1));
    r.act(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: BlockPos::new(1, -61, 0),
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    assert_eq!(r.at(0), None);
    assert_eq!(
        r.g.block_at(BlockPos::new(1, -60, 0)),
        composter_data::items::block_state(item_id("minecraft:stone"))
    );
}

#[test]
fn the_extension_api_validates_slots_and_stacks() {
    let mut r = survival();
    let u = r.c.uuid;
    let g = &mut r.g;
    assert!(CoreApi::set_slot(g, u, inv(0), st("minecraft:stone", 64)));
    assert!(CoreApi::set_slot(g, u, inv(0), None));
    assert!(CoreApi::set_slot(
        g,
        u,
        Slot::Craft(3),
        st("minecraft:stone", 1)
    ));
    assert!(!CoreApi::set_slot(
        g,
        u,
        Slot::Craft(4),
        st("minecraft:stone", 1)
    ));
    assert!(!CoreApi::set_slot(
        g,
        u,
        Slot::CraftResult,
        st("minecraft:stone", 1)
    ));
    assert!(!CoreApi::set_slot(
        g,
        u,
        Slot::Container(0),
        st("minecraft:stone", 1)
    ));
    assert!(!CoreApi::set_slot(g, u, inv(41), st("minecraft:stone", 1)));
    assert!(!CoreApi::set_slot(
        g,
        u,
        inv(0),
        Some(ItemStack::new(item_id("minecraft:stone"), 0))
    ));
    assert!(!CoreApi::set_slot(
        g,
        u,
        inv(0),
        Some(ItemStack::new(item_id("minecraft:stone"), 65))
    ));
    assert!(!CoreApi::set_slot(
        g,
        u,
        inv(0),
        Some(ItemStack::new(composter_data::items::ITEM_COUNT, 1))
    ));
    assert!(!CoreApi::set_slot(
        g,
        Uuid::from_u128(999_999),
        inv(0),
        None
    ));
    assert_eq!(
        CoreApi::slot(g, u, Slot::Craft(3)),
        Some(st("minecraft:stone", 1))
    );
    assert_eq!(CoreApi::slot(g, u, Slot::Craft(4)), None);
    assert_eq!(
        CoreApi::inventory(g, u).unwrap().len(),
        usize::from(INVENTORY_SLOTS)
    );
    r.tick();
}

#[test]
fn give_item_merges_fills_hotbar_first_and_reports_the_leftover() {
    let mut r = survival();
    let u = r.c.uuid;
    r.put(inv(20), st("minecraft:stone", 60));
    r.put(inv(0), st("minecraft:dirt", 1));
    assert_eq!(
        CoreApi::give_item(&mut r.g, u, stack("minecraft:stone", 10)),
        Some(0)
    );
    r.tick();
    assert_eq!(r.at(20), st("minecraft:stone", 64));
    assert_eq!(r.at(1), st("minecraft:stone", 6));
    // Invalid stacks and unknown players.
    assert_eq!(
        CoreApi::give_item(&mut r.g, u, ItemStack::new(item_id("minecraft:stone"), 0)),
        None
    );
    assert_eq!(
        CoreApi::give_item(&mut r.g, u, ItemStack::new(item_id("minecraft:stone"), 200)),
        None
    );
    assert_eq!(
        CoreApi::give_item(
            &mut r.g,
            Uuid::from_u128(999_999),
            stack("minecraft:stone", 1)
        ),
        None
    );
    // Full inventory: everything is left over, and armor/off hand are never used.
    r.fill_main("minecraft:dirt");
    assert_eq!(
        CoreApi::give_item(&mut r.g, u, stack("minecraft:stone", 5)),
        Some(5)
    );
    assert_eq!(
        CoreApi::give_item(&mut r.g, u, stack("minecraft:diamond_helmet", 1)),
        Some(1)
    );
    assert_eq!(r.at(HEAD_SLOT), None);
    assert_eq!(r.at(OFFHAND_SLOT), None);
    // Partially fitting.
    r.put(inv(30), st("minecraft:stone", 60));
    assert_eq!(
        CoreApi::give_item(&mut r.g, u, stack("minecraft:stone", 10)),
        Some(6)
    );
    r.tick();
    assert_eq!(r.at(30), st("minecraft:stone", 64));
}

#[test]
fn a_join_sends_the_inventory_and_later_changes_keep_the_mirror_exact() {
    let mut g = game(4, 4);
    let mut c = join(&mut g, "alice", 2);
    let mut mirror: Vec<Stack> = vec![None; usize::from(INVENTORY_SLOTS)];
    let apply = |c: &mut Client, mirror: &mut Vec<Stack>| {
        for u in c.drain() {
            if let ViewUpdate::SetSlot {
                slot: Slot::Inventory(i),
                item,
            } = u
            {
                mirror[usize::from(i)] = item;
            }
        }
    };
    apply(&mut c, &mut mirror);
    assert!(
        mirror.iter().all(|s| s.is_none()),
        "a new player starts empty"
    );
    c.send(ClientAction::Loaded);
    settle(&mut g);
    give(&mut g, &c, inv(2), st("minecraft:stone", 5));
    apply(&mut c, &mut mirror);
    assert_eq!(mirror, player(&g, &c).inventory.to_vec());
}

#[test]
fn killing_player_in_inventory_action_aborts_move_and_drop() {
    // 1. Killing the player inside InventoryAction aborts MoveItems (even if slot 0 is restored).
    let (mut g, _) = scripted(|api, e| {
        if let Event::InventoryAction { player, .. } = e {
            api.set_health(*player, 0.0);
            api.set_slot(*player, Slot::Inventory(0), st("minecraft:stone", 4));
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    give(&mut g, &c, inv(0), st("minecraft:stone", 4));
    c.drain();

    c.send(ClientAction::MoveItems {
        from: inv(0),
        to: inv(1),
        count: 4,
    });
    step(&mut g);
    assert!(player(&g, &c).dead);
    assert_eq!(player(&g, &c).inventory[0], st("minecraft:stone", 4));
    assert_eq!(player(&g, &c).inventory[1], None);

    // 2. Killing the player inside InventoryAction aborts DropItems.
    let (mut g, _) = scripted(|api, e| {
        if let Event::InventoryAction { player, .. } = e {
            api.set_health(*player, 0.0);
            // Remove death drops and restore slot 0 so only a post-event drop would spawn an item.
            for ent in api.entities() {
                api.remove_entity(ent.entity_id);
            }
            api.set_slot(*player, Slot::Inventory(0), st("minecraft:stone", 4));
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    give(&mut g, &c, inv(0), st("minecraft:stone", 4));
    c.drain();

    c.send(ClientAction::DropItems {
        from: inv(0),
        count: 4,
    });
    step(&mut g);
    assert!(player(&g, &c).dead);
    assert_eq!(player(&g, &c).inventory[0], st("minecraft:stone", 4));
    assert!(g.items.is_empty(), "DropItems must abort after player dies");

    // 3. Killing a creative player inside PlayerDropItem aborts CreativeDrop.
    let (mut g, _) = scripted(|api, e| {
        if let Event::PlayerDropItem { player, .. } = e {
            api.set_health(*player, 0.0);
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    CoreApi::set_game_mode(&mut g, c.uuid, GameMode::Creative);
    step(&mut g);
    c.drain();

    c.send(ClientAction::CreativeDrop(stack("minecraft:stone", 1)));
    step(&mut g);
    assert!(player(&g, &c).dead);
    assert!(
        g.items.is_empty(),
        "CreativeDrop must abort after player dies in PlayerDropItem"
    );
}

// ---- drags (`ClientAction::DragItems`) ----

fn drag_game() -> (Game, Client) {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "dragger", 2);
    give(&mut g, &c, Slot::Cursor, st("minecraft:stone", 10));
    c.drain();
    (g, c)
}

fn stone_drag(c: &Client, mode: u8, cursor: Option<ItemStack>) {
    c.send(ClientAction::DragItems {
        mode,
        placements: vec![
            (Slot::Inventory(10), stack("minecraft:stone", 4)),
            (Slot::Inventory(11), stack("minecraft:stone", 4)),
        ],
        cursor,
    });
}

#[test]
fn a_drag_fills_the_slots_and_leaves_the_rest_on_the_cursor() {
    let (mut g, mut c) = drag_game();
    stone_drag(&c, 0, Some(stack("minecraft:stone", 2)));
    step(&mut g);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(10)), Some(stack("minecraft:stone", 4)));
    assert_eq!(slot_of(&g, &c, Slot::Inventory(11)), Some(stack("minecraft:stone", 4)));
    assert_eq!(slot_of(&g, &c, Slot::Cursor), Some(stack("minecraft:stone", 2)));
    let sent = set_slots(&c.drain());
    assert!(sent.contains(&(Slot::Cursor, Some(stack("minecraft:stone", 2)))));
    assert!(sent.contains(&(Slot::Inventory(10), Some(stack("minecraft:stone", 4)))));
}

#[test]
fn a_drag_that_does_not_add_up_changes_nothing_and_resends_the_slots() {
    let (mut g, mut c) = drag_game();
    // 4 + 4 + 3 is not 10, the first slot does not stack, and a cursor of another item is not the dragged one.
    stone_drag(&c, 0, Some(stack("minecraft:stone", 3)));
    give(&mut g, &c, Slot::Inventory(10), st("minecraft:dirt", 1));
    c.drain();
    stone_drag(&c, 0, Some(stack("minecraft:stone", 2)));
    stone_drag(&c, 2, None);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(10)), Some(stack("minecraft:dirt", 1)));
    assert_eq!(slot_of(&g, &c, Slot::Inventory(11)), None);
    assert_eq!(slot_of(&g, &c, Slot::Cursor), Some(stack("minecraft:stone", 10)));
    assert!(set_slots(&c.drain()).contains(&(Slot::Cursor, Some(stack("minecraft:stone", 10)))));
}

#[test]
#[allow(clippy::type_complexity)]
fn a_listener_sees_one_drag_event_and_no_click_events_and_can_veto_or_replace_the_cursor() {
    use std::sync::{Arc, Mutex};
    let seen: Arc<Mutex<Vec<(Vec<f64>, Vec<Option<ItemStack>>)>>> = Arc::default();
    let verdict = Arc::new(Mutex::new((false, None::<ItemStack>)));
    let (script, log) = {
        let (seen, verdict) = (seen.clone(), verdict.clone());
        script(move |_, event| {
            if let Event::Occurrence { kind: "inventory_drag", nums, stacks, cancelled, .. } = event {
                seen.lock().unwrap().push((nums.clone(), stacks.clone()));
                let (veto, cursor) = verdict.lock().unwrap().clone();
                *cancelled = veto;
                if cursor.is_some() {
                    stacks[1] = cursor;
                }
            }
        })
    };
    let (mut g, mut c) = drag_game();
    g.set_extension(Some(Box::new(script)));
    g.start_extension();
    // Vetoed: nothing moves and the client is told the truth.
    *verdict.lock().unwrap() = (true, None);
    stone_drag(&c, 1, Some(stack("minecraft:stone", 2)));
    step(&mut g);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(10)), None);
    assert_eq!(slot_of(&g, &c, Slot::Cursor), Some(stack("minecraft:stone", 10)));
    let sent = set_slots(&c.drain());
    assert!(sent.contains(&(Slot::Cursor, Some(stack("minecraft:stone", 10)))));
    assert!(sent.contains(&(Slot::Inventory(11), None)));
    // Allowed, with a cursor of the listener's choosing.
    *verdict.lock().unwrap() = (false, Some(stack("minecraft:dirt", 7)));
    stone_drag(&c, 0, Some(stack("minecraft:stone", 2)));
    step(&mut g);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(10)), Some(stack("minecraft:stone", 4)));
    assert_eq!(slot_of(&g, &c, Slot::Cursor), Some(stack("minecraft:dirt", 7)));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    // type, slot count, then (kind, index) per slot; stacks: old cursor, new cursor, one per slot.
    assert_eq!(seen[0].0, vec![1.0, 2.0, 1.0, 10.0, 1.0, 11.0]);
    assert_eq!(seen[0].1[0], Some(stack("minecraft:stone", 10)));
    assert_eq!(seen[0].1[1], Some(stack("minecraft:stone", 2)));
    assert_eq!(seen[0].1.len(), 4);
    assert_eq!(count(&log, "inventory"), 0, "a drag is not a chain of click events");
}

#[test]
fn creative_drags_clone_full_stacks_and_survival_players_cannot_start_one() {
    let (mut g, mut c) = drag_game();
    stone_drag(&c, 2, None);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(10)), None, "mode 2 needs creative mode");
    set_mode(&mut g, &c, GameMode::Creative);
    c.drain();
    c.send(ClientAction::DragItems {
        mode: 2,
        placements: vec![
            (Slot::Inventory(10), stack("minecraft:stone", 64)),
            (Slot::Inventory(11), stack("minecraft:stone", 64)),
        ],
        cursor: Some(stack("minecraft:stone", 10)),
    });
    step(&mut g);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(11)), Some(stack("minecraft:stone", 64)));
    assert_eq!(slot_of(&g, &c, Slot::Cursor), Some(stack("minecraft:stone", 10)));
}

#[test]
fn a_drag_ends_in_the_state_the_per_slot_moves_it_replaced_produced() {
    // The frontend used to send one `MoveItems` from the cursor per slot; the result must not change.
    let setup = || {
        let mut g = game(2, 4);
        let mut c = loaded(&mut g, "dragger", 2);
        give(&mut g, &c, Slot::Cursor, st("minecraft:stone", 11));
        give(&mut g, &c, Slot::Inventory(10), st("minecraft:stone", 30));
        give(&mut g, &c, Slot::Inventory(0), st("minecraft:stone", 63));
        c.drain();
        (g, c)
    };
    let (mut moved, mc) = setup();
    for (slot, n) in [(Slot::Inventory(10), 4), (Slot::Inventory(11), 4), (Slot::Inventory(0), 1)] {
        mc.send(ClientAction::MoveItems { from: Slot::Cursor, to: slot, count: n });
    }
    step(&mut moved);
    let (mut dragged, dc) = setup();
    dc.send(ClientAction::DragItems {
        mode: 0,
        placements: vec![
            (Slot::Inventory(10), stack("minecraft:stone", 34)),
            (Slot::Inventory(11), stack("minecraft:stone", 4)),
            (Slot::Inventory(0), stack("minecraft:stone", 64)),
        ],
        cursor: Some(stack("minecraft:stone", 2)),
    });
    step(&mut dragged);
    assert_eq!(snap_of(&moved, &mc), snap_of(&dragged, &dc));
    assert_eq!(slot_of(&dragged, &dc, Slot::Cursor), Some(stack("minecraft:stone", 2)));
}

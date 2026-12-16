//! Enchanting table, anvil and grindstone.
//!
//! Expected offers come from `java.util.Random` (identical to the game's `LegacyRandomSource`)
//! driving a port of `EnchantmentMenu` / `EnchantmentHelper` over the data pack JSON.

use std::sync::Arc;

use composter_data::{blocks, enchantments};

use super::*;
use crate::game::anvil::{self, Outcome};
use crate::game::enchanting::{self, JavaRandom};
use crate::game::grindstone;
use crate::session::{ContainerKind, EnchantOption, Enchantment, ItemMeta};

const TABLE: BlockPos = BlockPos::new(3, -60, 0);

fn ench(name: &str, level: u8) -> Enchantment {
    Enchantment {
        id: enchantments::id(&format!("minecraft:{name}")).unwrap() as u16,
        level,
    }
}

pub(super) fn item(name: &str) -> ItemStack {
    stack(&format!("minecraft:{name}"), 1)
}

pub(super) fn with(name: &str, enchants: &[(&str, u8)]) -> ItemStack {
    let mut s = item(name);
    let list: Vec<Enchantment> = enchants.iter().map(|&(n, l)| ench(n, l)).collect();
    let mut meta = ItemMeta::default();
    if name == "enchanted_book" {
        meta.stored_enchantments = list;
    } else {
        meta.enchantments = list;
    }
    s.meta = Some(Arc::new(meta));
    s
}

fn meta_mut(s: &mut ItemStack) -> &mut ItemMeta {
    Arc::make_mut(s.meta.get_or_insert_with(Default::default))
}

fn levels(s: &ItemStack) -> Vec<(String, u8)> {
    let mut v: Vec<(String, u8)> = anvil_enchants(s)
        .iter()
        .map(|e| {
            (
                enchantments::name(u32::from(e.id)).unwrap().replace("minecraft:", ""),
                e.level,
            )
        })
        .collect();
    v.sort();
    v
}

fn anvil_enchants(s: &ItemStack) -> Vec<Enchantment> {
    enchanting::crafting_enchants(s)
}

fn hint(o: &EnchantOption) -> (String, i32) {
    (
        enchantments::name(o.enchantment as u32)
            .map(|n| n.replace("minecraft:", ""))
            .unwrap_or_default(),
        o.level,
    )
}

// ---- the random generator and the offers ----

#[test]
fn java_random_matches_java_util_random() {
    let mut r = JavaRandom::new(42);
    assert_eq!(r.next_int_bounded(100), 30);
    assert_eq!(r.next_int_bounded(100), 63);
    assert_eq!(r.next_int_bounded(7), 6);
    assert_eq!(r.next_int_bounded(8), 0);
    let mut f = JavaRandom::new(7);
    assert_eq!(f.next_float(), 0.730_699_f32);
    assert_eq!(f.next_float(), 0.638_537_65_f32);
}

#[test]
fn offers_for_a_sword_follow_the_vanilla_algorithm() {
    // (seed, bookshelves) -> costs and hints, from the java.util.Random port.
    type Case = (i32, u32, [i32; 3], [(&'static str, i32); 3]);
    let cases: [Case; 6] = [
        (0, 0, [2, 2, 6], [("sharpness", 1), ("sharpness", 1), ("sweeping_edge", 1)]),
        (0, 15, [8, 13, 30], [("unbreaking", 1), ("smite", 2), ("looting", 2)]),
        (12345, 0, [1, 6, 7], [("sweeping_edge", 1), ("sharpness", 1), ("bane_of_arthropods", 1)]),
        (12345, 15, [6, 20, 30], [("sharpness", 1), ("bane_of_arthropods", 3), ("knockback", 2)]),
        (-987_654_321, 5, [4, 7, 14], [("sweeping_edge", 1), ("smite", 1), ("unbreaking", 2)]),
        (1_234_567, 15, [6, 15, 30], [("smite", 1), ("unbreaking", 2), ("sharpness", 3)]),
    ];
    let sword = item("diamond_sword");
    for (seed, shelves, costs, hints) in cases {
        let offers = enchanting::offers(&sword, seed, shelves);
        assert_eq!(offers.map(|o| o.cost), costs, "costs seed {seed} shelves {shelves}");
        for (offer, (name, level)) in offers.iter().zip(hints) {
            assert_eq!(hint(offer), (name.to_string(), level), "seed {seed} shelves {shelves}");
        }
    }
}

#[test]
fn offers_for_a_book_follow_the_vanilla_algorithm() {
    let book = item("book");
    let o = enchanting::offers(&book, 12345, 15);
    assert_eq!(o.map(|o| o.cost), [6, 20, 30]);
    assert_eq!(
        [hint(&o[0]), hint(&o[1]), hint(&o[2])],
        [
            ("piercing".to_string(), 1),
            ("looting".to_string(), 1),
            ("lure".to_string(), 2)
        ]
    );
    let o = enchanting::offers(&book, 0, 0);
    assert_eq!(o.map(|o| o.cost), [2, 2, 6]);
    assert_eq!(hint(&o[0]), ("efficiency".to_string(), 1));
    assert_eq!(hint(&o[2]), ("sharpness".to_string(), 1));
}

#[test]
fn the_full_list_of_the_third_slot_is_weighted_and_compatible() {
    let sword = item("diamond_sword");
    let mut random = JavaRandom::new(0);
    let list = enchanting::enchantment_list(&mut random, &sword, 12345, 2, 30);
    let names: Vec<_> = list
        .iter()
        .map(|&(id, l)| (enchantments::name(u32::from(id)).unwrap().replace("minecraft:", ""), l))
        .collect();
    assert_eq!(
        names,
        [
            ("sweeping_edge".to_string(), 3),
            ("sharpness".to_string(), 3),
            ("fire_aspect".to_string(), 2),
            ("looting".to_string(), 3),
            ("knockback".to_string(), 2),
        ]
    );
    for (a, &(x, _)) in list.iter().enumerate() {
        for &(y, _) in &list[a + 1..] {
            assert!(enchantments::compatible(u32::from(x), u32::from(y)));
        }
    }
}

#[test]
fn only_unenchanted_enchantable_items_get_offers() {
    assert!(enchanting::offers(&item("stone"), 1, 15).iter().all(|o| o.cost == 0));
    let enchanted = with("diamond_sword", &[("sharpness", 1)]);
    assert!(enchanting::offers(&enchanted, 1, 15).iter().all(|o| o.cost == 0));
    assert!(enchanting::offers(&item("enchanted_book"), 1, 15).iter().all(|o| o.cost == 0));
}

#[test]
fn enchanting_a_book_makes_an_enchanted_book_with_stored_enchantments() {
    let out = enchanting::enchanted(&item("book"), &[(ench("looting", 1).id, 1)]);
    assert_eq!(out.item, item_id("minecraft:enchanted_book"));
    let meta = out.meta.as_ref().unwrap();
    assert_eq!(meta.stored_enchantments, vec![ench("looting", 1)]);
    assert!(meta.enchantments.is_empty());
    let sword = enchanting::enchanted(&item("diamond_sword"), &[(ench("sharpness", 2).id, 2)]);
    assert_eq!(sword.meta.as_ref().unwrap().enchantments, vec![ench("sharpness", 2)]);
}

// ---- bookshelves ----

fn put(g: &mut Game, pos: BlockPos, block: &str) {
    assert!(g.set_block(pos, blocks::default_state(block).unwrap()));
}

fn rel(dx: i32, dy: i32, dz: i32) -> BlockPos {
    BlockPos::new(TABLE.x + dx, TABLE.y + dy, TABLE.z + dz)
}

fn table_world() -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    put(&mut g, TABLE, "minecraft:enchanting_table");
    step(&mut g);
    c.drain();
    (g, c)
}

#[test]
fn extension_can_update_live_enchanting_offers_and_notify_viewer() {
    use crate::extension::CoreApi;
    let (mut g, mut c) = table_world();
    use_block(&mut g, &c, TABLE);
    let i = index_of(&g, &c);
    let id = g.players[i].open_container_id().unwrap();
    let (seed, mut offers) = g.enchantment_offers(id).unwrap();
    offers[0] = EnchantOption { cost: 9, enchantment: i32::from(ench("unbreaking", 1).id), level: 1 };
    c.drain();
    assert!(g.set_enchantment_offers(id, offers));
    assert_eq!(g.enchantment_offers(id).unwrap(), (seed, offers));
    assert!(c.drain().iter().any(|update| matches!(update, ViewUpdate::EnchantOptions { offers: sent, seed: s } if *sent == offers && *s == seed)));
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    assert!(g.enchantment_offers(id).is_none());
    assert!(!g.set_enchantment_offers(id, offers));
}

#[test]
fn bookshelves_count_on_the_ring_when_nothing_blocks_them() {
    let (mut g, _c) = table_world();
    assert_eq!(g.bookshelf_count(TABLE), 0);
    put(&mut g, rel(2, 0, 0), "minecraft:bookshelf");
    put(&mut g, rel(-2, 1, 2), "minecraft:bookshelf");
    put(&mut g, rel(2, 1, -2), "minecraft:bookshelf");
    assert_eq!(g.bookshelf_count(TABLE), 3);
    // A solid block between the shelf and the table blocks it; air and replaceable plants do not.
    put(&mut g, rel(1, 0, 0), "minecraft:stone");
    assert_eq!(g.bookshelf_count(TABLE), 2);
    put(&mut g, rel(1, 0, 0), "minecraft:short_grass");
    assert_eq!(g.bookshelf_count(TABLE), 3);
    // Not on the ring (one block away, three blocks away, two blocks up) or not a bookshelf.
    put(&mut g, rel(1, 0, 1), "minecraft:bookshelf");
    put(&mut g, rel(3, 0, 0), "minecraft:bookshelf");
    put(&mut g, rel(0, 2, 2), "minecraft:bookshelf");
    put(&mut g, rel(0, 0, 2), "minecraft:chiseled_bookshelf");
    assert_eq!(g.bookshelf_count(TABLE), 3);
    // The corner and the edge between the corners both count.
    put(&mut g, rel(2, 0, 2), "minecraft:bookshelf");
    put(&mut g, rel(0, 0, -2), "minecraft:bookshelf");
    // (2,0,2) is blocked by the shelf at (1,0,1), which is not replaceable.
    assert_eq!(g.bookshelf_count(TABLE), 4);
    assert_eq!(enchanting::bookshelf_offsets().count(), 32);
}

// ---- the table window ----

fn shelves(g: &mut Game, n: usize) {
    let ring: Vec<_> = enchanting::bookshelf_offsets().take(n).collect();
    for (x, y, z) in ring {
        put(g, rel(x, y, z), "minecraft:bookshelf");
    }
    assert_eq!(g.bookshelf_count(TABLE) as usize, n);
}

fn use_block(g: &mut Game, c: &Client, pos: BlockPos) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos,
        face: Face::Up,
        cursor: [0.5, 0.5, 0.5],
    });
    step(g);
}

fn container(g: &Game, c: &Client, slot: u8) -> Option<ItemStack> {
    g.open_container_slot(index_of(g, c), slot).flatten()
}

fn offers_sent(updates: &[ViewUpdate]) -> Vec<([EnchantOption; 3], i32)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EnchantOptions { offers, seed } => Some((*offers, *seed)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_enchanting_window_offers_and_enchants() {
    let (mut g, mut c) = table_world();
    shelves(&mut g, 15);
    let i = index_of(&g, &c);
    g.players[i].xp.seed = 12345;
    g.players[i].xp.level = 30;
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:diamond_sword", 1));
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:lapis_lazuli", 10));
    use_block(&mut g, &c, TABLE);
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(
        u,
        ViewUpdate::OpenContainer { kind: ContainerKind::Enchanting, .. }
    )));
    // Nothing to offer for an empty slot.
    assert!(offers_sent(&updates).iter().all(|(o, _)| o.iter().all(|o| o.cost == 0)));

    c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
    c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 10 });
    step(&mut g);
    let sent = offers_sent(&c.drain());
    let (offers, seed) = *sent.last().expect("offers are sent");
    assert_eq!(seed, 12345);
    assert_eq!(offers.map(|o| o.cost), [6, 20, 30]);
    assert_eq!(hint(&offers[0]), ("sharpness".to_string(), 1));
    assert_eq!(hint(&offers[2]), ("knockback".to_string(), 2));

    // The third offer: the vanilla list for seed + 2, 3 lapis and 3 levels.
    c.send(ClientAction::MenuButton(2));
    step(&mut g);
    let sword = container(&g, &c, 0).unwrap();
    assert_eq!(
        levels(&sword),
        [
            ("fire_aspect".to_string(), 2),
            ("knockback".to_string(), 2),
            ("looting".to_string(), 3),
            ("sharpness".to_string(), 3),
            ("sweeping_edge".to_string(), 3),
        ]
    );
    assert_eq!(container(&g, &c, 1).map(|s| s.count), Some(7));
    assert_eq!(g.players[i].xp.level, 27);
    // The seed was rolled again and the offers are gone (the item is enchanted now).
    assert_ne!(g.players[i].xp.seed, 12345);
    let after = offers_sent(&c.drain());
    assert!(after.last().is_some_and(|(o, s)| *s != 12345 && o.iter().all(|o| o.cost == 0)));
    // Closing the window returns the item and the lapis.
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    assert!(g.players[i].inventory.iter().flatten().any(|s| s.item == sword.item));
    assert_eq!(
        g.players[i]
            .inventory
            .iter()
            .flatten()
            .filter(|s| s.item == item_id("minecraft:lapis_lazuli"))
            .map(|s| u32::from(s.count))
            .sum::<u32>(),
        7
    );
}

struct EnchantOverride { cancel: bool, close: bool }

impl crate::extension::Extension for EnchantOverride {
    fn on_event(&mut self, api: &mut dyn crate::extension::CoreApi, event: &mut crate::extension::Event) {
        if let crate::extension::Event::EnchantItem { player, enchantments, cancelled, .. } = event {
            if self.close { api.close_container(*player); }
            *enchantments = vec![ench("unbreaking", 2)];
            *cancelled = self.cancel;
        }
    }
}

#[test]
fn extension_can_replace_or_cancel_enchantments_before_costs() {
    for cancel in [false, true] {
        let (mut g, c) = table_world();
        shelves(&mut g, 15);
        let i = index_of(&g, &c);
        g.players[i].xp.seed = 12345;
        g.players[i].xp.level = 30;
        give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:diamond_sword", 1));
        give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:lapis_lazuli", 10));
        use_block(&mut g, &c, TABLE);
        c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
        c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 10 });
        step(&mut g);
        g.set_extension(Some(Box::new(EnchantOverride { cancel, close: false })));
        g.start_extension();
        c.send(ClientAction::MenuButton(2));
        step(&mut g);
        let sword = container(&g, &c, 0).unwrap();
        if cancel {
            assert!(sword.meta.is_none());
            assert_eq!(g.players[i].xp.level, 30);
            assert_eq!(container(&g, &c, 1).unwrap().count, 10);
        } else {
            assert_eq!(levels(&sword), [("unbreaking".to_owned(), 2)]);
            assert_eq!(g.players[i].xp.level, 27);
            assert_eq!(container(&g, &c, 1).unwrap().count, 7);
        }
    }
}

struct EnchantMinimum(i32);

struct PrepareUnenchantable {
    seen: Arc<std::sync::Mutex<Vec<(BlockPos, bool)>>>,
    allow: bool,
}

impl crate::extension::Extension for PrepareUnenchantable {
    fn on_event(&mut self, _: &mut dyn crate::extension::CoreApi, event: &mut crate::extension::Event) {
        if let crate::extension::Event::PrepareItemEnchant { pos, item, offers, cancelled, .. } = event
            && item.item == item_id("minecraft:stone")
        {
            self.seen.lock().unwrap().push((*pos, *cancelled));
            if self.allow {
                *cancelled = false;
                offers[0] = EnchantOption { cost: 5, enchantment: i32::from(ench("unbreaking", 1).id), level: 1 };
            }
        }
    }
}

#[test]
fn prepare_event_can_override_default_cancellation_for_unenchantable_item() {
    for allow in [false, true] {
        let (mut g, c) = table_world();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        g.set_extension(Some(Box::new(PrepareUnenchantable { seen: seen.clone(), allow })));
        g.start_extension();
        give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:stone", 1));
        use_block(&mut g, &c, TABLE);
        c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
        step(&mut g);
        assert_eq!(&*seen.lock().unwrap(), &[(TABLE, true)]);
        let i = index_of(&g, &c);
        let Some(crate::game::containers::Window::Generic { id, .. }) = g.players[i].window else { panic!("table not open") };
        let offer = g.containers.stations.get(&id).unwrap().offers[0];
        assert_eq!(offer.cost, if allow { 5 } else { 0 });
    }
}

struct ClearEnchants;

impl crate::extension::Extension for ClearEnchants {
    fn on_event(&mut self, _: &mut dyn crate::extension::CoreApi, event: &mut crate::extension::Event) {
        if let crate::extension::Event::EnchantItem { enchantments, .. } = event {
            enchantments.clear();
        }
    }
}

#[test]
fn clearing_enchantments_does_not_charge_or_change_item() {
    let (mut g, c) = table_world();
    shelves(&mut g, 15);
    let i = index_of(&g, &c);
    g.players[i].xp.seed = 12345;
    g.players[i].xp.level = 30;
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:diamond_sword", 1));
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:lapis_lazuli", 10));
    use_block(&mut g, &c, TABLE);
    c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
    c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 10 });
    step(&mut g);
    g.set_extension(Some(Box::new(ClearEnchants)));
    g.start_extension();
    c.send(ClientAction::MenuButton(2));
    step(&mut g);
    assert!(container(&g, &c, 0).unwrap().meta.is_none());
    assert_eq!(g.players[i].xp.level, 30);
    assert_eq!(container(&g, &c, 1).unwrap().count, 10);
}

impl crate::extension::Extension for EnchantMinimum {
    fn on_event(&mut self, _: &mut dyn crate::extension::CoreApi, event: &mut crate::extension::Event) {
        if let crate::extension::Event::EnchantItem { offer_cost, .. } = event {
            *offer_cost = self.0;
        }
    }
}

#[test]
fn modified_enchant_minimum_is_checked_without_changing_consumed_levels() {
    for (minimum, should_enchant) in [(31, false), (20, true)] {
        let (mut g, c) = table_world();
        shelves(&mut g, 15);
        let i = index_of(&g, &c);
        g.players[i].xp.seed = 12345;
        g.players[i].xp.level = 30;
        give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:diamond_sword", 1));
        give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:lapis_lazuli", 10));
        use_block(&mut g, &c, TABLE);
        c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
        c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 10 });
        step(&mut g);
        g.set_extension(Some(Box::new(EnchantMinimum(minimum))));
        g.start_extension();
        c.send(ClientAction::MenuButton(2));
        step(&mut g);
        assert_eq!(container(&g, &c, 0).unwrap().meta.is_some(), should_enchant);
        assert_eq!(g.players[i].xp.level, if should_enchant { 27 } else { 30 });
        assert_eq!(container(&g, &c, 1).unwrap().count, if should_enchant { 7 } else { 10 });
    }
}

#[test]
fn closing_the_table_during_enchant_does_not_charge_or_enchant() {
    let (mut g, c) = table_world();
    shelves(&mut g, 15);
    let i = index_of(&g, &c);
    g.players[i].xp.seed = 12345;
    g.players[i].xp.level = 30;
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:diamond_sword", 1));
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:lapis_lazuli", 10));
    use_block(&mut g, &c, TABLE);
    c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
    c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 10 });
    step(&mut g);
    g.set_extension(Some(Box::new(EnchantOverride { cancel: false, close: true })));
    g.start_extension();
    c.send(ClientAction::MenuButton(2));
    step(&mut g);
    assert_eq!(g.players[i].xp.level, 30);
    let inv = &g.players[i].inventory;
    assert!(inv.iter().flatten().any(|s| s.item == item_id("minecraft:diamond_sword") && s.meta.is_none()));
    assert_eq!(inv.iter().flatten().filter(|s| s.item == item_id("minecraft:lapis_lazuli")).map(|s| u32::from(s.count)).sum::<u32>(), 10);
}

#[test]
fn an_offer_needs_the_levels_and_the_lapis() {
    let (mut g, c) = table_world();
    shelves(&mut g, 15);
    let i = index_of(&g, &c);
    g.players[i].xp.seed = 12345;
    g.players[i].xp.level = 29;
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:diamond_sword", 1));
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:lapis_lazuli", 2));
    use_block(&mut g, &c, TABLE);
    c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
    c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 2 });
    step(&mut g);
    // 29 levels cannot buy the 30 level offer, and two lapis cannot pay for slot three.
    c.send(ClientAction::MenuButton(2));
    step(&mut g);
    assert!(container(&g, &c, 0).unwrap().meta.is_none());
    g.players[i].xp.level = 30;
    c.send(ClientAction::MenuButton(2));
    step(&mut g);
    assert!(container(&g, &c, 0).unwrap().meta.is_none());
    assert_eq!(g.players[i].xp.level, 30);
    // The middle offer (20 levels, 2 lapis) works.
    c.send(ClientAction::MenuButton(1));
    step(&mut g);
    assert!(container(&g, &c, 0).unwrap().meta.is_some());
    assert_eq!(g.players[i].xp.level, 28);
    assert!(container(&g, &c, 1).is_none());
}

#[test]
fn creative_players_enchant_without_lapis_and_may_lose_their_bar() {
    let (mut g, c) = table_world();
    set_mode(&mut g, &c, GameMode::Creative);
    shelves(&mut g, 15);
    let i = index_of(&g, &c);
    g.players[i].xp.seed = 12345;
    g.players[i].xp.level = 2;
    g.players[i].xp.progress = 0.5;
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:book", 1));
    use_block(&mut g, &c, TABLE);
    c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
    step(&mut g);
    c.send(ClientAction::MenuButton(0));
    step(&mut g);
    let book = container(&g, &c, 0).unwrap();
    assert_eq!(book.item, item_id("minecraft:enchanted_book"));
    assert_eq!(levels(&book), [("piercing".to_string(), 1)]);
    assert_eq!(g.players[i].xp.level, 1);
    assert_eq!(g.players[i].xp.progress, 0.5);
}

#[test]
fn the_item_slot_holds_one_item_and_the_lapis_slot_only_lapis() {
    let (mut g, c) = table_world();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:diamond_sword", 1));
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:stone", 5));
    give(&mut g, &c, Slot::Inventory(2), some_stack("minecraft:book", 4));
    use_block(&mut g, &c, TABLE);
    c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 5 });
    c.send(ClientAction::MoveItems { from: Slot::Inventory(2), to: Slot::Container(0), count: 4 });
    step(&mut g);
    assert!(container(&g, &c, 0).is_none() && container(&g, &c, 1).is_none());
    c.send(ClientAction::MoveItems { from: Slot::Inventory(2), to: Slot::Container(0), count: 1 });
    step(&mut g);
    assert_eq!(container(&g, &c, 0).map(|s| s.count), Some(1));
}

// ---- the anvil ----

fn run(input: &ItemStack, addition: Option<&ItemStack>, name: Option<&str>, creative: bool) -> Outcome {
    anvil::compute(Some(input), addition, name, creative)
}

fn damaged(name: &str, damage: u16) -> ItemStack {
    let mut s = item(name);
    s.damage = damage;
    s
}

#[test]
fn repairing_with_a_material_costs_one_level_per_material() {
    let sword = damaged("diamond_sword", 500);
    let mut diamonds = item("diamond");
    diamonds.count = 5;
    let out = run(&sword, Some(&diamonds), None, false);
    // 1561 / 4 = 390 points per diamond: 500 -> 110 -> 0.
    let result = out.result.unwrap();
    assert_eq!(result.damage, 0);
    assert_eq!((out.cost, out.repair_count), (2, 2));
    assert_eq!(result.meta.as_ref().unwrap().repair_cost, 1);
    // An undamaged item and a wrong material give nothing.
    assert!(run(&item("diamond_sword"), Some(&diamonds), None, false).result.is_none());
    assert!(run(&sword, Some(&item("iron_ingot")), None, false).result.is_none());
}

#[test]
fn combining_two_items_merges_durability_and_enchantments() {
    let mut a = with("diamond_sword", &[("sharpness", 3)]);
    a.damage = 1000;
    let mut b = with("diamond_sword", &[("sharpness", 3), ("unbreaking", 1)]);
    b.damage = 300;
    let out = run(&a, Some(&b), None, false);
    let result = out.result.unwrap();
    // remaining 561 + (1261 + 187) -> damage 1561 - 2009 < 0 -> 0: +2 for repairing,
    // sharpness 3 + 3 -> 4 at 1 per level, unbreaking 1 at 2 per level.
    assert_eq!(result.damage, 0);
    assert_eq!(levels(&result), [("sharpness".to_string(), 4), ("unbreaking".to_string(), 1)]);
    assert_eq!(out.cost, 2 + 4 + 2);
    assert_eq!(result.meta.as_ref().unwrap().repair_cost, 1);
}

#[test]
fn books_cost_half_the_enchantment_fee_and_levels_are_capped() {
    let sword = item("diamond_sword");
    let book = with("enchanted_book", &[("sharpness", 5)]);
    let out = run(&sword, Some(&book), None, false);
    assert_eq!(out.cost, 5);
    assert_eq!(levels(&out.result.unwrap()), [("sharpness".to_string(), 5)]);
    // 5 + 5 is capped at the maximum, and costs for the capped level.
    let both = with("diamond_sword", &[("sharpness", 5)]);
    let out = run(&both, Some(&book), None, false);
    assert_eq!(levels(&out.result.unwrap()), [("sharpness".to_string(), 5)]);
    assert_eq!(out.cost, 5);
    // A book that costs 2 per level halves to 1; with level 3 unbreaking it is 3.
    let unbreaking = with("enchanted_book", &[("unbreaking", 3)]);
    assert_eq!(run(&sword, Some(&unbreaking), None, false).cost, 3);
    // Two books combine into a book that stays a book.
    let two = run(&with("enchanted_book", &[("sharpness", 2)]), Some(&with("enchanted_book", &[("unbreaking", 2)])), None, false);
    let result = two.result.unwrap();
    assert_eq!(result.item, item_id("minecraft:enchanted_book"));
    assert_eq!(levels(&result), [("sharpness".to_string(), 2), ("unbreaking".to_string(), 2)]);
}

#[test]
fn unsupported_and_clashing_enchantments_make_nothing_or_cost_extra() {
    let sword = with("diamond_sword", &[("sharpness", 3)]);
    // Smite clashes with sharpness: nothing is made.
    let smite = with("enchanted_book", &[("smite", 5)]);
    assert!(run(&sword, Some(&smite), None, false).result.is_none());
    // Fortune is not for swords; unbreaking is: the clash costs nothing, the rest applies.
    let mixed = with("enchanted_book", &[("fortune", 3), ("unbreaking", 1)]);
    let out = run(&sword, Some(&mixed), None, false);
    assert_eq!(levels(&out.result.unwrap()), [("sharpness".to_string(), 3), ("unbreaking".to_string(), 1)]);
    // Creative players may apply enchantments the item does not support, but clashes still fail.
    let fortune = with("enchanted_book", &[("fortune", 3)]);
    assert!(run(&sword, Some(&fortune), None, true).result.is_some());
    assert!(run(&sword, Some(&smite), None, true).result.is_none());
}

#[test]
fn renaming_costs_one_level_and_leaves_the_penalty_alone() {
    let sword = item("diamond_sword");
    let out = run(&sword, None, Some("Excalibur"), false);
    assert_eq!((out.cost, out.only_renaming), (1, true));
    let result = out.result.unwrap();
    assert_eq!(result.meta.as_ref().unwrap().custom_name.as_deref(), Some("Excalibur"));
    assert_eq!(result.meta.as_ref().unwrap().repair_cost, 0);
    // The default name is no rename; a blank name removes an existing one.
    assert!(run(&sword, None, Some("Diamond Sword"), false).result.is_none());
    let named = run(&sword, None, Some("Excalibur"), false).result.unwrap();
    let cleared = run(&named, None, Some(""), false);
    assert_eq!(cleared.cost, 1);
    assert!(cleared.result.unwrap().meta.is_none());
    assert!(run(&sword, None, None, false).result.is_none());
}

#[test]
fn prior_work_makes_it_cost_more_and_forty_levels_is_too_expensive() {
    let mut worn = with("diamond_sword", &[]);
    meta_mut(&mut worn).repair_cost = 7;
    let book = with("enchanted_book", &[("sharpness", 5)]);
    let out = run(&worn, Some(&book), None, false);
    assert_eq!(out.cost, 7 + 5);
    assert_eq!(out.result.unwrap().meta.as_ref().unwrap().repair_cost, 15);
    // The penalty doubles: 0, 1, 3, 7, 15, 31.
    let mut heavy = worn.clone();
    meta_mut(&mut heavy).repair_cost = 40;
    assert!(run(&heavy, Some(&book), None, false).result.is_none());
    assert_eq!(run(&heavy, Some(&book), None, false).cost, 45);
    assert!(run(&heavy, Some(&book), None, true).result.is_some());
    // A pure rename is capped at 39 and stays possible.
    let out = run(&heavy, None, Some("Name"), false);
    assert_eq!((out.cost, out.only_renaming), (39, true));
    assert!(out.result.is_some());
    // A stack of more than one costs 40.
    let mut many = item("diamond_sword");
    many.count = 2;
    assert!(run(&many, Some(&book), None, false).result.is_none());
    let raised = anvil::compute_with_maximum(Some(&many), Some(&book), None, false, 50);
    assert_eq!(raised.cost, 40);
    assert!(raised.result.is_some());
}

#[test]
fn names_are_validated_like_the_menu() {
    assert_eq!(anvil::validate_name("Ok name").as_deref(), Some("Ok name"));
    assert_eq!(anvil::validate_name("a\u{7}b\n").as_deref(), Some("ab"));
    assert!(anvil::validate_name(&"x".repeat(51)).is_none());
    assert!(anvil::validate_name(&"x".repeat(50)).is_some());
    assert_eq!(anvil::default_item_name(item_id("minecraft:diamond_sword")), "Diamond Sword");
}

fn anvil_world() -> (Game, Client) {
    let (mut g, mut c) = table_world();
    put(&mut g, TABLE, "minecraft:anvil");
    step(&mut g);
    c.drain();
    (g, c)
}

#[test]
fn anvil_maximum_cost_changes_future_calculations_and_live_state() {
    use crate::extension::CoreApi;
    let (mut g, mut c) = anvil_world();
    let i = index_of(&g, &c);
    g.players[i].xp.level = 60;
    let mut heavy = with("diamond_sword", &[]);
    meta_mut(&mut heavy).repair_cost = 40;
    give(&mut g, &c, Slot::Inventory(0), Some(heavy));
    give(&mut g, &c, Slot::Inventory(1), Some(with("enchanted_book", &[("sharpness", 5)])));
    use_block(&mut g, &c, TABLE);
    let id = g.players[i].open_container_id().unwrap();
    assert_eq!(g.anvil_state(id).unwrap().3, 40);
    assert!(g.set_anvil_state(id, 0, 0, 50));
    c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
    c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 1 });
    step(&mut g);
    assert_eq!(g.anvil_state(id).unwrap().1, 45);
    assert!(container(&g, &c, 2).is_some());
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::AnvilCost(45))));
    c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(2), count: 1 });
    step(&mut g);
    assert_eq!(g.players[i].xp.level, 15);
    assert!(g.players[i].inventory[2].is_some());
}

struct RemoveAnvilMaterial;

struct ChangeAnvilCost;
struct SetAnvilCost(i32);
impl crate::extension::Extension for SetAnvilCost {
    fn on_event(&mut self, _: &mut dyn crate::extension::CoreApi, event: &mut crate::extension::Event) {
        if let crate::extension::Event::PrepareAnvil { result: Some(_), cost, .. } = event { *cost = self.0; }
    }
}

#[test]
fn anvil_allows_free_result_and_rejects_negative_cost_in_all_modes() {
    for (mode, cost, can_take) in [
        (GameMode::Survival, 0, true),
        (GameMode::Survival, -1, false),
        (GameMode::Creative, -1, false),
    ] {
        let (mut g, c) = anvil_world();
        let i = index_of(&g, &c);
        set_mode(&mut g, &c, mode);
        g.players[i].xp.level = 0;
        give(&mut g, &c, Slot::Inventory(0), Some(damaged("diamond_sword", 500)));
        give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:diamond", 5));
        use_block(&mut g, &c, TABLE);
        g.set_extension(Some(Box::new(SetAnvilCost(cost))));
        g.start_extension();
        c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
        c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 5 });
        step(&mut g);
        assert!(container(&g, &c, 2).is_some());
        c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(2), count: 1 });
        step(&mut g);
        assert_eq!(g.players[i].inventory[2].is_some(), can_take, "{mode:?} cost {cost}");
        assert_eq!(g.players[i].xp.level, 0);
    }
}
impl crate::extension::Extension for ChangeAnvilCost {
    fn on_event(&mut self, _: &mut dyn crate::extension::CoreApi, event: &mut crate::extension::Event) {
        if let crate::extension::Event::PrepareAnvil { result: Some(_), cost, repair_count, .. } = event {
            *cost = 3;
            *repair_count = 1;
        }
    }
}

#[test]
fn anvil_applies_extension_cost_and_material_count() {
    let (mut g, c) = anvil_world();
    let i = index_of(&g, &c);
    g.players[i].xp.level = 30;
    give(&mut g, &c, Slot::Inventory(0), Some(damaged("diamond_sword", 500)));
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:diamond", 5));
    use_block(&mut g, &c, TABLE);
    g.set_extension(Some(Box::new(ChangeAnvilCost)));
    g.start_extension();
    c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
    c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 5 });
    step(&mut g);
    assert!(container(&g, &c, 2).is_some());
    c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(2), count: 1 });
    step(&mut g);
    assert_eq!(g.players[i].xp.level, 27);
    assert_eq!(container(&g, &c, 1).unwrap().count, 4);
    assert!(g.players[i].inventory[2].is_some());
}

impl crate::extension::Extension for RemoveAnvilMaterial {
    fn on_event(&mut self, api: &mut dyn crate::extension::CoreApi, event: &mut crate::extension::Event) {
        if let crate::extension::Event::PrepareAnvil { player, second: Some(_), .. } = event {
            assert!(api.set_slot(*player, Slot::Container(1), None));
        }
    }
}

#[test]
fn anvil_does_not_publish_result_for_material_removed_during_prepare() {
    let (mut g, mut c) = anvil_world();
    let i = index_of(&g, &c);
    g.players[i].xp.level = 30;
    give(&mut g, &c, Slot::Inventory(0), Some(damaged("diamond_sword", 500)));
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:diamond", 5));
    use_block(&mut g, &c, TABLE);
    c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
    step(&mut g);
    g.set_extension(Some(Box::new(RemoveAnvilMaterial)));
    g.start_extension();
    c.drain();
    c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 5 });
    step(&mut g);
    assert!(container(&g, &c, 1).is_none());
    assert!(container(&g, &c, 2).is_none());
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::AnvilCost(0))));
    assert_eq!(g.players[i].xp.level, 30);
}

#[test]
fn the_anvil_window_charges_levels_and_uses_up_the_material() {
    let (mut g, mut c) = anvil_world();
    let i = index_of(&g, &c);
    g.players[i].xp.level = 5;
    give(&mut g, &c, Slot::Inventory(0), Some(damaged("diamond_sword", 500)));
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:diamond", 5));
    use_block(&mut g, &c, TABLE);
    c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
    c.send(ClientAction::MoveItems { from: Slot::Inventory(1), to: Slot::Container(1), count: 5 });
    step(&mut g);
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::AnvilCost(2))));
    assert_eq!(container(&g, &c, 2).map(|s| s.damage), Some(0));
    // The result cannot be taken with too few levels.
    g.players[i].xp.level = 1;
    c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Cursor, count: 1 });
    step(&mut g);
    assert!(g.players[i].cursor.is_none());
    g.players[i].xp.level = 5;
    c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Cursor, count: 1 });
    step(&mut g);
    assert_eq!(g.players[i].cursor.as_ref().map(|s| s.damage), Some(0));
    assert_eq!(g.players[i].xp.level, 3);
    assert!(container(&g, &c, 0).is_none());
    // Two diamonds were used: three are left.
    assert_eq!(container(&g, &c, 1).map(|s| s.count), Some(3));
    assert!(container(&g, &c, 2).is_none());
}

#[test]
fn renaming_in_the_window_uses_the_rename_text() {
    let (mut g, mut c) = anvil_world();
    let i = index_of(&g, &c);
    g.players[i].xp.level = 1;
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:iron_pickaxe", 1));
    use_block(&mut g, &c, TABLE);
    c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
    c.send(ClientAction::RenameItem("Digger".to_string()));
    step(&mut g);
    c.drain();
    let result = container(&g, &c, 2).unwrap();
    assert_eq!(result.meta.as_ref().unwrap().custom_name.as_deref(), Some("Digger"));
    c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(5), count: 1 });
    step(&mut g);
    assert_eq!(g.players[i].xp.level, 0);
    assert_eq!(
        g.players[i].inventory[5].as_ref().unwrap().meta.as_ref().unwrap().custom_name.as_deref(),
        Some("Digger")
    );
    // A rename keeps the second slot (nothing was in it) and consumed the input.
    assert!(container(&g, &c, 0).is_none());
}

#[test]
fn the_anvil_wears_down_and_breaks_with_use() {
    let (mut g, c) = anvil_world();
    let i = index_of(&g, &c);
    set_mode(&mut g, &c, GameMode::Survival);
    let mut seen = vec![blocks::name(g.block_at(TABLE).unwrap()).unwrap().to_string()];
    for _ in 0..600 {
        g.players[i].xp.level = 5;
        if g.players[i].window.is_none() {
            let Some(name) = g.block_at(TABLE).and_then(blocks::name) else {
                break;
            };
            assert!(name.ends_with("anvil"));
            use_block(&mut g, &c, TABLE);
        }
        give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:iron_pickaxe", 1));
        c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
        c.send(ClientAction::RenameItem(format!("n{}", seen.len())));
        c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(1), count: 1 });
        step(&mut g);
        g.players[i].inventory[1] = None;
        if g.players[i].window.is_none() {
            // The anvil broke and the window closed.
        }
        let now = g.block_at(TABLE).and_then(blocks::name).unwrap_or("minecraft:air");
        if seen.last().map(String::as_str) != Some(now) {
            seen.push(now.to_string());
        }
        if now == "minecraft:air" {
            break;
        }
    }
    assert_eq!(
        seen,
        ["minecraft:anvil", "minecraft:chipped_anvil", "minecraft:damaged_anvil", "minecraft:air"]
    );
}

#[test]
fn creative_players_never_damage_the_anvil() {
    let (mut g, c) = anvil_world();
    let i = index_of(&g, &c);
    set_mode(&mut g, &c, GameMode::Creative);
    for n in 0..120 {
        g.players[i].xp.level = 0;
        give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:iron_pickaxe", 1));
        if g.players[i].window.is_none() {
            use_block(&mut g, &c, TABLE);
        }
        c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
        c.send(ClientAction::RenameItem(format!("n{n}")));
        c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(1), count: 1 });
        step(&mut g);
        g.players[i].inventory[1] = None;
    }
    assert_eq!(blocks::name(g.block_at(TABLE).unwrap()), Some("minecraft:anvil"));
}

// ---- the grindstone ----

#[test]
fn the_grindstone_strips_enchantments_but_keeps_curses() {
    let sword = with(
        "diamond_sword",
        &[("sharpness", 5), ("unbreaking", 3), ("vanishing_curse", 1)],
    );
    let out = grindstone::compute(Some(&sword), None).unwrap();
    assert_eq!(levels(&out), [("vanishing_curse".to_string(), 1)]);
    assert_eq!(out.meta.as_ref().unwrap().repair_cost, 1);
    // Nothing to remove: no result.
    assert!(grindstone::compute(Some(&damaged("diamond_sword", 5)), None).is_none());
    // A book with only normal enchantments becomes a plain book.
    let book = with("enchanted_book", &[("mending", 1)]);
    let plain = grindstone::compute(None, Some(&book)).unwrap();
    assert_eq!(plain.item, item_id("minecraft:book"));
    assert!(plain.meta.is_none());
    // Stacks of more than one are refused.
    let mut two = sword.clone();
    two.count = 2;
    assert!(grindstone::compute(Some(&two), None).is_none());
}

#[test]
fn the_grindstone_merges_like_items_and_their_durability() {
    let mut a = with("diamond_pickaxe", &[("efficiency", 3)]);
    a.damage = 1000;
    let mut b = damaged("diamond_pickaxe", 1200);
    meta_mut(&mut b).enchantments.push(ench("binding_curse", 1));
    // 561 + 361 + 5 % of 1561 (78) = 1000 left: 561 damage.
    let out = grindstone::compute(Some(&a), Some(&b)).unwrap();
    assert_eq!(out.damage, 561);
    assert_eq!(levels(&out), [("binding_curse".to_string(), 1)]);
    assert!(grindstone::compute(Some(&a), Some(&damaged("diamond_sword", 0))).is_none());
    // Two equal stackable enchanted items double up.
    let carrot_rod = with("enchanted_book", &[]);
    assert!(grindstone::compute(Some(&carrot_rod), Some(&carrot_rod)).is_none());
}

#[test]
fn grindstone_slots_take_only_damageable_or_enchanted_items() {
    assert!(grindstone::may_place(&item("diamond_sword")));
    assert!(grindstone::may_place(&with("enchanted_book", &[("mending", 1)])));
    assert!(!grindstone::may_place(&item("stone")));
    assert!(!grindstone::may_place(&item("enchanted_book")));
}

#[test]
fn the_grindstone_experience_is_half_to_full_of_the_minimum_costs() {
    let sword = with(
        "diamond_sword",
        &[("sharpness", 5), ("unbreaking", 3), ("vanishing_curse", 1)],
    );
    // Sharpness 5: 1 + 4 * 11 = 45; unbreaking 3: 5 + 2 * 8 = 21; curses pay nothing.
    assert_eq!(grindstone::experience(&[Some(sword.clone()), None]), 66);
    let (mut g, c) = table_world();
    put(&mut g, TABLE, "minecraft:grindstone");
    step(&mut g);
    let i = index_of(&g, &c);
    for _ in 0..5 {
        g.orbs.clear();
        give(&mut g, &c, Slot::Inventory(0), Some(sword.clone()));
        use_block(&mut g, &c, TABLE);
        c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
        step(&mut g);
        assert!(container(&g, &c, 2).is_some());
        c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(1), count: 1 });
        step(&mut g);
        let total: i32 = g.orbs.values().map(|o| o.value * o.count as i32).sum();
        assert!((33..66).contains(&total), "{total} points");
        assert!(container(&g, &c, 0).is_none());
        let taken = g.players[i].inventory[1].take().unwrap();
        assert_eq!(levels(&taken), [("vanishing_curse".to_string(), 1)]);
        c.send(ClientAction::CloseContainer);
        step(&mut g);
        g.players[i].inventory[0] = None;
    }
}

#[test]
fn closing_a_station_window_returns_its_items() {
    let (mut g, c) = anvil_world();
    let i = index_of(&g, &c);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:iron_pickaxe", 1));
    use_block(&mut g, &c, TABLE);
    c.send(ClientAction::MoveItems { from: Slot::Inventory(0), to: Slot::Container(0), count: 1 });
    step(&mut g);
    assert!(g.players[i].inventory[0].is_none());
    // Breaking the block closes the window and gives the items back.
    assert!(g.set_block(TABLE, BlockState::AIR));
    step(&mut g);
    assert!(g.players[i].window.is_none());
    assert!(g.players[i].inventory.iter().flatten().any(|s| s.item == item_id("minecraft:iron_pickaxe")));
    assert!(g.containers.stations.is_empty());
    assert_eq!(g.container_count().0, 0);
}

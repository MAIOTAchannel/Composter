//! Villagers, wandering traders and the merchant window (`mobs/villager.rs`, `trading.rs`,
//! `merchant.rs`).

use composter_data::items;
use composter_data::trades;
use composter_world::Difficulty;

use super::*;
use crate::game::mobs::villager::{Npc, Reputation, zombie_infects};
use crate::game::rng::Rng;
use crate::game::trading::{
    self, Cost, GossipType, Gossips, Offer, Profession, TradeContext, offers_from_set,
};
use crate::session::{ContainerKind, MerchantInfo};

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn item_id(name: &str) -> u32 {
    items::id(&format!("minecraft:{name}")).unwrap()
}

fn offer(buy: (&str, u8), sell: (&str, u8), uses: i32, xp: i32, mult: f32) -> Offer {
    Offer::new(
        Cost::new(item_id(buy.0), buy.1),
        None,
        ItemStack::new(item_id(sell.0), sell.1),
        uses,
        xp,
        mult,
    )
}

fn npc_of(g: &mut Game, id: i32) -> &mut Npc {
    g.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap()
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

// ---- trade tables ----

#[test]
fn every_profession_and_level_draws_offers_from_the_vanilla_table() {
    let mut rng = Rng::new(7);
    let ctx = TradeContext { villager_type: Some(trading::TYPE_PLAINS) };
    for profession in trading::PROFESSIONS {
        for level in 1..=5 {
            let Some(set) = profession.trade_set(level) else {
                assert!(matches!(profession, Profession::None | Profession::Nitwit));
                continue;
            };
            let table = trades::set(&set);
            assert!(!table.is_empty(), "{set} has trades");
            let offers = offers_from_set(&set, ctx, &mut rng);
            assert!(!offers.is_empty() && offers.len() <= trading::trades_per_set(&set), "{set}");
            for o in &offers {
                assert!(
                    table.iter().any(|t| t.wants == o.cost_a.item && t.max_uses == o.max_uses),
                    "{set}: the offer comes from the table"
                );
                assert!(o.cost_a.count >= 1 && o.xp >= 1, "{set}");
            }
        }
    }
}

#[test]
fn each_set_draws_two_offers_except_the_documented_ones() {
    let mut rng = Rng::new(1);
    let ctx = TradeContext { villager_type: Some(trading::TYPE_PLAINS) };
    for (set, n) in [
        ("farmer/level_1", 2),
        ("armorer/level_3", 2),
        ("librarian/level_5", 3),
        ("wandering_trader/common", 5),
        ("wandering_trader/uncommon", 2),
    ] {
        assert_eq!(trading::trades_per_set(set), n, "{set}");
        let offers = offers_from_set(set, ctx, &mut rng);
        assert!(offers.len() <= n && offers.len() >= n.min(trades::set(set).len()).saturating_sub(2));
    }
    // A set is drawn without duplicates.
    for seed in 0..40 {
        let mut rng = Rng::new(seed);
        let offers = offers_from_set("farmer/level_1", ctx, &mut rng);
        assert_eq!(offers.len(), 2);
        assert_ne!(
            (offers[0].cost_a.item, offers[0].result.item),
            (offers[1].cost_a.item, offers[1].result.item)
        );
    }
}

#[test]
fn the_farmer_table_has_the_vanilla_first_level_trades() {
    let set = trades::set("farmer/level_1");
    let find = |wants: &str, gives: &str| {
        set.iter().any(|t| t.wants == item_id(wants) && t.gives == item_id(gives))
    };
    assert!(find("wheat", "emerald"));
    assert!(find("potato", "emerald"));
    assert!(find("carrot", "emerald"));
    assert!(find("beetroot", "emerald"));
    assert!(find("emerald", "bread"));
    let wheat = set.iter().find(|t| t.wants == item_id("wheat")).unwrap();
    assert_eq!((wheat.wants_count, wheat.gives_count, wheat.max_uses, wheat.xp), (20, 1, 16, 2));
    assert!((wheat.price_multiplier - 0.05).abs() < 1e-6);
}

#[test]
fn enchanted_books_and_gear_follow_the_enchantment_rules() {
    let ctx = TradeContext { villager_type: Some(trading::TYPE_PLAINS) };
    let mut books = 0;
    for seed in 0..60 {
        let mut rng = Rng::new(seed);
        for o in offers_from_set("librarian/level_1", ctx, &mut rng) {
            if o.result.item == item_id("enchanted_book") {
                books += 1;
                let meta = o.result.meta.as_ref().expect("the book carries an enchantment");
                assert_eq!(meta.stored_enchantments.len(), 1);
                let e = meta.stored_enchantments[0];
                let max = composter_data::enchantments::max_level(u32::from(e.id)).unwrap();
                assert!((1..=max).contains(&e.level));
                // 2 + rand(5 + level * 10) + 3 * level emeralds, doubled for treasure.
                let level = i32::from(e.level);
                let treasure = composter_data::enchantments::rules(u32::from(e.id)).unwrap().treasure;
                let base = i32::from(o.cost_a.count);
                let (low, high) = (2 + 3 * level, 2 + (4 + level * 10) + 3 * level);
                let (low, high) = if treasure { (low * 2, high * 2) } else { (low, high) };
                assert!((low..=high.min(64)).contains(&base), "{base} for level {level}");
            }
        }
    }
    assert!(books > 0, "librarians sell books");
    // Gear: an armorer's enchanted trade keeps its enchantments in range.
    let mut gear = 0;
    for seed in 0..80 {
        let mut rng = Rng::new(seed);
        for o in offers_from_set("armorer/level_4", ctx, &mut rng) {
            if o.result.meta.as_ref().is_some_and(|m| !m.enchantments.is_empty()) {
                gear += 1;
                assert!(o.cost_a.count > 5, "the cost includes the enchantment levels");
            }
        }
    }
    assert!(gear > 0);
}

// ---- prices ----

#[test]
fn price_is_base_plus_demand_plus_special_price_clamped() {
    let mut o = offer(("wheat", 20), ("emerald", 1), 16, 2, 0.05);
    assert_eq!(o.cost_a_count(), 20);
    o.demand = 5; // floor(20 * 5 * 0.05) = 5
    assert_eq!(o.cost_a_count(), 25);
    o.special_price_diff = -8;
    assert_eq!(o.cost_a_count(), 17);
    o.special_price_diff = -100;
    assert_eq!(o.cost_a_count(), 1, "never below one");
    o.special_price_diff = 0;
    o.demand = 100;
    assert_eq!(o.cost_a_count(), 64, "never above a stack");
    o.demand = -50;
    assert_eq!(o.cost_a_count(), 20, "negative demand does not discount");
}

#[test]
fn demand_follows_the_use_of_the_stock() {
    let mut o = offer(("wheat", 20), ("emerald", 1), 16, 2, 0.05);
    o.uses = 16;
    o.update_demand();
    assert_eq!(o.demand, 16);
    o.uses = 0;
    o.update_demand();
    assert_eq!(o.demand, 16 - 16);
    o.uses = 4;
    o.update_demand();
    assert_eq!(o.demand, 4 - 12);
}

#[test]
fn reputation_and_hero_of_the_village_lower_the_price() {
    let player = Uuid::from_u128(5);
    let mut npc = Npc::new_villager(trading::TYPE_PLAINS);
    npc.offers = Some(vec![offer(("wheat", 20), ("emerald", 1), 16, 2, 0.05)]);
    npc.gossips.add(player, GossipType::MajorPositive, 20); // +5 each
    npc.gossips.add(player, GossipType::Trading, 10);
    assert_eq!(npc.gossips.reputation(player), 20 * 5 + 10);
    npc.update_special_prices(player, None);
    // floor(110 * 0.05) = 5 off.
    assert_eq!(npc.offers.as_ref().unwrap()[0].special_price_diff, -5);
    assert_eq!(npc.offers.as_ref().unwrap()[0].cost_a_count(), 15);
    // Hero of the Village I: floor((0.3 + 0.0625 * 1) * 20) = 7 more.
    npc.update_special_prices(player, Some(1));
    assert_eq!(npc.offers.as_ref().unwrap()[0].special_price_diff, -5 - 7);
    // A player nobody knows pays the full price.
    npc.update_special_prices(Uuid::from_u128(9), None);
    assert_eq!(npc.offers.as_ref().unwrap()[0].cost_a_count(), 20);
    // Bad reputation raises it.
    npc.gossips.add(Uuid::from_u128(9), GossipType::MajorNegative, 30);
    npc.update_special_prices(Uuid::from_u128(9), None);
    assert!(npc.offers.as_ref().unwrap()[0].cost_a_count() > 20);
}

#[test]
fn gossip_caps_decays_and_spreads() {
    let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let mut g = Gossips::default();
    g.add(a, GossipType::Trading, 40);
    assert_eq!(g.get(a, GossipType::Trading), 25, "capped at the maximum");
    g.add(a, GossipType::MinorPositive, 1);
    assert_eq!(g.get(a, GossipType::MinorPositive), 0, "below two is forgotten");
    g.decay();
    assert_eq!(g.get(a, GossipType::Trading), 23);
    let mut other = Gossips::default();
    other.add(b, GossipType::MajorPositive, 20);
    let mut rng = Rng::new(3);
    g.transfer_from(&other, &mut rng, 10);
    // A major positive loses 20 when it is passed on: gone.
    assert_eq!(g.get(b, GossipType::MajorPositive), 0);
    let mut minor = Gossips::default();
    minor.add(b, GossipType::MinorNegative, 100);
    g.transfer_from(&minor, &mut rng, 10);
    assert_eq!(g.get(b, GossipType::MinorNegative), 80);
    // NBT round trip.
    assert_eq!(Gossips::from_nbt(Some(&g.to_nbt())), g);
}

// ---- persistence ----

#[test]
fn a_villager_keeps_its_data_through_the_entity_record() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 2);
    let id = g.spawn_mob(kind("minecraft:villager"), at(0.5, 0.5)).unwrap();
    let player = Uuid::from_u128(77);
    {
        let rng = &mut g.rng;
        let npc = g.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap();
        npc.profession = Profession::Librarian;
        npc.vtype = 5;
        npc.level = 3;
        npc.xp = 80;
        npc.food = 7;
        npc.restocks_today = 1;
        npc.last_restock = 1234;
        npc.job_site = Some(BlockPos::new(4, -60, 4));
        npc.gossips.add(player, GossipType::MajorPositive, 12);
        npc.inventory[0] = Some(ItemStack::new(item_id("bread"), 3));
        npc.offers_mut(rng);
    }
    let before = g.mobs[&id].npc.as_deref().unwrap().clone();
    assert!(!before.offers.as_ref().unwrap().is_empty());
    let record = g.mobs[&id].to_record(g.ticks).unwrap();
    g.mobs.remove(&id);
    let again = g.restore_mob(record).unwrap();
    let after = g.mobs[&again].npc.as_deref().unwrap();
    assert_eq!(after.profession, Profession::Librarian);
    assert_eq!((after.vtype, after.level, after.xp, after.food), (5, 3, 80, 7));
    assert_eq!((after.restocks_today, after.last_restock), (1, 1234));
    assert_eq!(after.job_site, Some(BlockPos::new(4, -60, 4)));
    assert_eq!(after.gossips, before.gossips);
    assert_eq!(after.inventory, before.inventory);
    assert_eq!(after.offers, before.offers);
    let state = g.mobs[&again].appearance().npc.unwrap();
    assert_eq!((state.profession, state.villager_type, state.level), (Profession::Librarian.id(), 5, 3));
}

// ---- points of interest ----

#[test]
fn an_unemployed_villager_claims_a_job_site_and_loses_it_only_without_experience() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 2);
    let id = g.spawn_mob(kind("minecraft:villager"), at(0.5, 0.5)).unwrap();
    let lectern = BlockPos::new(6, -60, 3);
    let state = composter_data::blocks::default_state("minecraft:lectern").unwrap();
    g.set_block(lectern, state);
    assert!(g.claim_job_site(id));
    assert_eq!(npc_of(&mut g, id).profession, Profession::Librarian);
    assert_eq!(npc_of(&mut g, id).job_site, Some(lectern));
    // A second villager cannot take the same block.
    let other = g.spawn_mob(kind("minecraft:villager"), at(1.5, 0.5)).unwrap();
    assert!(!g.claim_job_site(other));
    // Without the block: level 1 and no trades means unemployed again...
    g.set_block(lectern, composter_data::blocks::default_state("minecraft:air").unwrap());
    g.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().offers = Some(vec![]);
    run(&mut g, 400);
    assert_eq!(npc_of(&mut g, id).profession, Profession::None);
    // ...but a villager that traded keeps its profession.
    g.set_block(lectern, state);
    assert!(g.claim_job_site(id));
    npc_of(&mut g, id).xp = 3;
    g.set_block(lectern, composter_data::blocks::default_state("minecraft:air").unwrap());
    run(&mut g, 400);
    assert_eq!(npc_of(&mut g, id).profession, Profession::Librarian);
    assert_eq!(npc_of(&mut g, id).job_site, None);
}

#[test]
fn villager_types_follow_the_biome() {
    assert_eq!(trading::villager_type_name(trading::villager_type_for_biome("minecraft:desert")), "desert");
    assert_eq!(trading::villager_type_name(trading::villager_type_for_biome("minecraft:snowy_taiga")), "snow");
    assert_eq!(trading::villager_type_name(trading::villager_type_for_biome("minecraft:swamp")), "swamp");
    assert_eq!(trading::villager_type_name(trading::villager_type_for_biome("minecraft:plains")), "plains");
    assert_eq!(trading::villager_type_name(trading::villager_type_for_biome("minecraft:the_end")), "plains");
}

// ---- restock and level up ----

#[test]
fn restock_twice_a_day_and_levelling_up() {
    let mut npc = Npc::new_villager(trading::TYPE_PLAINS);
    npc.profession = Profession::Farmer;
    let mut rng = Rng::new(11);
    npc.offers_mut(&mut rng);
    assert!(!npc.offers.as_ref().unwrap().is_empty());
    npc.offers.as_mut().unwrap()[0].uses = 3;
    assert!(npc.should_restock(100, 1), "stock was used");
    npc.restock(100);
    assert_eq!(npc.offers.as_ref().unwrap()[0].uses, 0);
    assert_eq!(npc.restocks_today, 1);
    npc.offers.as_mut().unwrap()[0].uses = 2;
    assert!(!npc.should_restock(200, 1), "the second restock waits 2400 ticks");
    assert!(npc.should_restock(100 + 2401, 1));
    npc.restock(100 + 2401);
    npc.offers.as_mut().unwrap()[0].uses = 1;
    assert!(!npc.should_restock(100 + 2500, 1), "two a day");
    // The next day starts again (and the demand catches up).
    assert!(npc.should_restock(100 + 13_000, 2));

    // Level up: 10 xp leaves level 1, the new level's offers are added.
    let before = npc.offers.as_ref().unwrap().len();
    npc.level = 1;
    npc.xp = 0;
    assert!(!npc.reward_trade_xp(9, &mut rng));
    assert!(npc.reward_trade_xp(1, &mut rng));
    assert_eq!(npc.level, 2);
    assert!(npc.offers.as_ref().unwrap().len() > before);
    // Thresholds: 10, 70, 150, 250; level 5 never advances.
    assert_eq!(trading::max_xp_for_level(1), 10);
    assert_eq!(trading::max_xp_for_level(2), 70);
    assert_eq!(trading::max_xp_for_level(3), 150);
    assert_eq!(trading::max_xp_for_level(4), 250);
    assert!(!trading::can_level_up(5));
}

// ---- the window ----

struct Shop {
    g: Game,
    c: Client,
    villager: i32,
}

fn shop() -> Shop {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "buyer", 2);
    let i = index_of(&g, &c);
    g.players[i].position = at(2.5, 0.5);
    let villager = g.spawn_mob(kind("minecraft:villager"), at(3.5, 0.5)).unwrap();
    run(&mut g, 3);
    let npc = npc_of(&mut g, villager);
    npc.profession = Profession::Farmer;
    npc.offers = Some(vec![
        offer(("wheat", 20), ("emerald", 1), 16, 2, 0.05),
        offer(("emerald", 1), ("bread", 6), 16, 1, 0.05),
    ]);
    c.drain();
    Shop { g, c, villager }
}

fn window_slot(s: &Shop, n: usize) -> Option<ItemStack> {
    let i = index_of(&s.g, &s.c);
    let Some(crate::game::containers::Window::Generic { id, .. }) = s.g.players[i].window else {
        panic!("no merchant window open");
    };
    s.g.container_slots(id).unwrap()[n].clone()
}

fn open(s: &mut Shop) -> Vec<ViewUpdate> {
    s.c.send(ClientAction::InteractMob { target: s.villager, hand: Hand::Main });
    step(&mut s.g);
    s.c.drain()
}

fn merchant_info(updates: &[ViewUpdate]) -> Option<MerchantInfo> {
    updates.iter().rev().find_map(|u| match u {
        ViewUpdate::MerchantOffers(info) => Some(info.clone()),
        _ => None,
    })
}

#[test]
fn using_a_villager_opens_the_merchant_window_with_its_offers() {
    let mut s = shop();
    let updates = open(&mut s);
    assert!(updates.iter().any(|u| matches!(
        u,
        ViewUpdate::OpenContainer { kind: ContainerKind::Merchant, .. }
    )));
    let info = merchant_info(&updates).expect("offers are sent");
    assert_eq!(info.offers.len(), 2);
    assert_eq!((info.level, info.xp, info.show_progress), (1, 0, true));
    assert_eq!(info.offers[0].base_cost_a.count, 20);
    assert_eq!(info.offers[0].result.item, item_id("emerald"));
    let uuid = s.g.players[0].profile.uuid;
    assert_eq!(npc_of(&mut s.g, s.villager).trading, Some(uuid));
    // Closing frees the villager again.
    s.c.send(ClientAction::CloseContainer);
    step(&mut s.g);
    assert_eq!(npc_of(&mut s.g, s.villager).trading, None);
}

#[test]
fn unemployed_villagers_and_nitwits_do_not_trade() {
    let mut s = shop();
    npc_of(&mut s.g, s.villager).profession = Profession::Nitwit;
    let updates = open(&mut s);
    assert!(!updates.iter().any(|u| matches!(u, ViewUpdate::OpenContainer { .. })));
    npc_of(&mut s.g, s.villager).profession = Profession::None;
    let updates = open(&mut s);
    assert!(!updates.iter().any(|u| matches!(u, ViewUpdate::OpenContainer { .. })));
}

#[test]
fn selecting_and_taking_a_trade_pays_uses_stock_and_rewards() {
    let mut s = shop();
    give(&mut s.g, &s.c, Slot::Inventory(9), some_stack("minecraft:wheat", 64));
    open(&mut s);
    s.c.send(ClientAction::SelectTrade(0));
    step(&mut s.g);
    // The payment moved from the inventory (a whole stack is moved, up to 64).
    assert_eq!(window_slot(&s, 0).unwrap().count, 64);
    let result = window_slot(&s, 2).expect("the result shows");
    assert_eq!((result.item, result.count), (item_id("emerald"), 1));
    s.c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(0), count: 1 });
    step(&mut s.g);
    assert_eq!(slot_of(&s.g, &s.c, Slot::Inventory(0)).unwrap().item, item_id("emerald"));
    assert_eq!(window_slot(&s, 0).unwrap().count, 44, "20 wheat paid");
    let npc = npc_of(&mut s.g, s.villager);
    assert_eq!(npc.offers.as_ref().unwrap()[0].uses, 1);
    assert_eq!(npc.xp, 2);
    assert_eq!(npc.gossips.get(Uuid::from_u128(0), GossipType::Trading), 0);
    let uuid = s.g.players[0].profile.uuid;
    assert_eq!(npc_of(&mut s.g, s.villager).gossips.get(uuid, GossipType::Trading), 2);
    // The new result is ready for the next purchase.
    assert!(window_slot(&s, 2).is_some());
    // An out of stock offer gives nothing.
    npc_of(&mut s.g, s.villager).offers.as_mut().unwrap()[0].uses = 16;
    s.c.send(ClientAction::SelectTrade(0));
    step(&mut s.g);
    assert!(window_slot(&s, 2).is_none());
    // The updated offers were sent to the client.
    assert!(merchant_info(&s.c.drain()).is_some_and(|i| i.xp == 2));
}

#[test]
fn trading_enough_levels_the_villager_up_and_it_heals() {
    let mut s = shop();
    {
        let npc = npc_of(&mut s.g, s.villager);
        npc.xp = 9;
    }
    give(&mut s.g, &s.c, Slot::Inventory(9), some_stack("minecraft:wheat", 20));
    open(&mut s);
    s.c.send(ClientAction::SelectTrade(0));
    s.c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(0), count: 1 });
    step(&mut s.g);
    let npc = npc_of(&mut s.g, s.villager);
    assert_eq!((npc.level, npc.xp), (2, 11));
    assert!(npc.offers.as_ref().unwrap().len() > 2, "level 2 offers were added");
    assert!(
        s.g.mobs[&s.villager].has_effect(crate::game::effects::ids::REGENERATION),
        "regeneration after levelling up"
    );
    assert!(s.g.mobs[&s.villager].appearance().npc.unwrap().level == 2);
}

#[test]
fn a_two_item_trade_swaps_the_payment_slots_too() {
    let mut s = shop();
    npc_of(&mut s.g, s.villager).offers = Some(vec![Offer::new(
        Cost::new(item_id("emerald"), 2),
        Some(Cost::new(item_id("book"), 1)),
        ItemStack::new(item_id("bookshelf"), 1),
        12,
        1,
        0.05,
    )]);
    give(&mut s.g, &s.c, Slot::Inventory(9), some_stack("minecraft:book", 3));
    give(&mut s.g, &s.c, Slot::Inventory(10), some_stack("minecraft:emerald", 5));
    open(&mut s);
    // Book first, emeralds second: the window finds the offer with the slots swapped.
    s.c.send(ClientAction::MoveItems { from: Slot::Inventory(9), to: Slot::Container(0), count: 1 });
    s.c.send(ClientAction::MoveItems { from: Slot::Inventory(10), to: Slot::Container(1), count: 2 });
    step(&mut s.g);
    assert_eq!(window_slot(&s, 2).unwrap().item, item_id("bookshelf"));
    s.c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(0), count: 1 });
    step(&mut s.g);
    assert!(window_slot(&s, 0).is_none() && window_slot(&s, 1).is_none());
}

#[test]
fn hero_of_the_village_discounts_in_the_window() {
    let mut s = shop();
    let hero = composter_data::alchemy::effect_by_name("hero_of_the_village").unwrap().id;
    s.g.players[0].effects.push(composter_world::EffectInstance::new(hero, 1000, 0));
    let info = merchant_info(&open(&mut s)).unwrap();
    // 20 wheat: floor(0.3 * 20) = 6 off.
    assert_eq!(info.offers[0].special_price_diff, -6);
}

#[test]
fn reputation_events_change_the_gossip() {
    let mut s = shop();
    let p = Uuid::from_u128(4);
    s.g.reputation_event(s.villager, p, Reputation::Hurt);
    s.g.reputation_event(s.villager, p, Reputation::Killed);
    s.g.reputation_event(s.villager, p, Reputation::Cured);
    let n = npc_of(&mut s.g, s.villager);
    assert_eq!(n.gossips.get(p, GossipType::MinorNegative), 25);
    assert_eq!(n.gossips.get(p, GossipType::MajorNegative), 25);
    assert_eq!(n.gossips.get(p, GossipType::MajorPositive), 20);
    assert_eq!(n.gossips.get(p, GossipType::MinorPositive), 25);
}

// ---- conversions ----

#[test]
fn zombies_infect_by_difficulty() {
    let mut rng = Rng::new(5);
    assert!((0..50).all(|_| zombie_infects(Difficulty::Hard, &mut rng)));
    assert!((0..50).all(|_| !zombie_infects(Difficulty::Easy, &mut rng)));
    assert!((0..50).all(|_| !zombie_infects(Difficulty::Peaceful, &mut rng)));
    let normal = (0..4000).filter(|_| zombie_infects(Difficulty::Normal, &mut rng)).count();
    assert!((1700..2300).contains(&normal), "about half on normal: {normal}");
}

#[test]
fn a_zombie_villager_keeps_the_villager_and_the_cure_gives_it_back() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 2);
    g.world.difficulty = Difficulty::Hard;
    let id = g.spawn_mob(kind("minecraft:villager"), at(0.5, 0.5)).unwrap();
    let uuid = Uuid::from_u128(3);
    {
        let rng = &mut g.rng;
        let npc = g.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap();
        npc.profession = Profession::Cleric;
        npc.level = 2;
        npc.xp = 15;
        npc.offers_mut(rng);
    }
    let offers = g.mobs[&id].npc.as_deref().unwrap().offers.clone();
    let zombie = g.zombie_killed_villager(id).expect("hard difficulty always infects");
    assert_eq!(g.mobs[&zombie].name(), "minecraft:zombie_villager");
    assert!(!g.mobs.contains_key(&id));
    // The player who cured it is remembered.
    g.mobs.get_mut(&zombie).unwrap().common.extra.insert("mcs_curer", trading::uuid_to_ints(uuid));
    let cured = g.villager_from_zombie_villager(zombie).expect("cured");
    let npc = g.mobs[&cured].npc.as_deref().unwrap();
    assert_eq!(g.mobs[&cured].name(), "minecraft:villager");
    assert_eq!((npc.profession, npc.level, npc.xp), (Profession::Cleric, 2, 15));
    assert_eq!(npc.offers, offers);
    assert_eq!(npc.gossips.get(uuid, GossipType::MajorPositive), 20);
    assert_eq!(npc.gossips.get(uuid, GossipType::MinorPositive), 25);
}

#[test]
fn lightning_turns_a_villager_into_a_witch_unless_peaceful() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 2);
    g.world.difficulty = Difficulty::Normal;
    let id = g.spawn_mob(kind("minecraft:villager"), at(0.5, 0.5)).unwrap();
    assert!(g.thunder_hit_npc(id));
    assert!(!g.mobs.contains_key(&id));
    assert!(g.mobs.values().any(|m| m.name() == "minecraft:witch"));
    g.world.difficulty = Difficulty::Peaceful;
    let id = g.spawn_mob(kind("minecraft:villager"), at(4.5, 0.5)).unwrap();
    assert!(!g.thunder_hit_npc(id));
}

// ---- the wandering trader ----

#[test]
fn the_trader_spawner_counts_down_and_raises_its_chance() {
    let mut s = crate::game::mobs::trader::TraderSpawner::default();
    let mut rng = Rng::new(9);
    assert_eq!((s.spawn_delay, s.spawn_chance), (24_000, 25));
    let mut attempts = 0;
    let mut chances = Vec::new();
    for _ in 0..24_000 * 3 {
        if s.tick(&mut rng) {
            attempts += 1;
        }
        if s.tick_delay == 1200 && s.spawn_delay == 24_000 && chances.last() != Some(&s.spawn_chance) {
            chances.push(s.spawn_chance);
        }
    }
    // One check per day with the chance 25, 50, 75 (rolled against the old value).
    assert_eq!(chances, [50, 75]);
    assert!(attempts <= 3);
    s.spawned();
    assert_eq!(s.spawn_chance, 25);
}

#[test]
fn a_spawned_trader_has_offers_llamas_and_leaves_after_its_delay() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "walker", 2);
    let i = index_of(&g, &c);
    g.players[i].position = at(2.5, 0.5);
    // The spawn has a 1 in 10 roll: retry until it passes.
    let trader = (0..400).find_map(|_| g.spawn_wandering_trader()).expect("spawns");
    let npc = npc_of(&mut g, trader);
    assert_eq!(npc.despawn_delay, 48_000);
    assert!(!npc.villager);
    let rng = &mut Rng::new(2);
    let offers = npc.offers_mut(rng).len();
    assert!(offers >= 5, "buying + uncommon + common offers: {offers}");
    let llamas = g.mobs.values().filter(|m| m.name() == "minecraft:trader_llama").count();
    assert!(llamas >= 2);
    // The offers survive saving.
    let record = g.mobs[&trader].to_record(g.ticks).unwrap();
    g.mobs.remove(&trader);
    let again = g.restore_mob(record).unwrap();
    let back = g.mobs[&again].npc.as_deref().unwrap();
    assert_eq!((back.despawn_delay, back.villager), (48_000, false));
    assert_eq!(back.offers.as_ref().map(Vec::len), Some(offers));
}

#[test]
fn a_villager_flees_a_zombie_within_eight_blocks() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 2);
    g.world.difficulty = Difficulty::Normal;
    let id = g.spawn_mob(kind("minecraft:villager"), at(0.5, 0.5)).unwrap();
    let zombie = g.spawn_mob(kind("minecraft:zombie"), at(-3.5, 0.5)).unwrap();
    let gap = |g: &Game| (g.mobs[&id].position.x - g.mobs[&zombie].position.x).abs();
    let before = gap(&g);
    run(&mut g, 40);
    assert!(gap(&g) > before, "ran away: {} -> {}", before, gap(&g));
}

#[test]
fn a_zombie_that_reaches_a_villager_turns_it_into_a_zombie_villager_on_hard() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 2);
    g.world.difficulty = Difficulty::Hard;
    let id = g.spawn_mob(kind("minecraft:villager"), at(0.5, 0.5)).unwrap();
    g.spawn_mob(kind("minecraft:zombie"), at(1.2, 0.5)).unwrap();
    g.hurt_mob(id, at(5.5, 0.5), 19.5);
    run(&mut g, 60);
    assert!(g.mobs.values().any(|m| m.name() == "minecraft:zombie_villager"));
    assert!(!g.mobs.contains_key(&id));
}

// ---- TradeSelectEvent ----

#[test]
fn a_trade_selection_is_announced_before_anything_moves_and_a_veto_keeps_the_window() {
    let mut s = shop();
    give(&mut s.g, &s.c, Slot::Inventory(9), some_stack("minecraft:wheat", 64));
    open(&mut s);
    let seen: std::sync::Arc<std::sync::Mutex<Vec<Vec<f64>>>> = Default::default();
    let log = seen.clone();
    let (script, _) = script(move |_, event| {
        if let Event::Occurrence { kind: "trade_select", nums, cancelled, .. } = event {
            log.lock().unwrap().push(nums.clone());
            *cancelled = nums[0] == 0.0;
        }
    });
    s.g.set_extension(Some(Box::new(script)));
    s.g.start_extension();
    s.c.send(ClientAction::SelectTrade(0));
    step(&mut s.g);
    assert!(window_slot(&s, 0).is_none(), "the vetoed selection moved no payment");
    assert_eq!(slot_of(&s.g, &s.c, Slot::Inventory(9)).unwrap().count, 64);
    s.c.send(ClientAction::SelectTrade(1));
    step(&mut s.g);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0][0], 0.0);
    assert_eq!(seen[0][1], f64::from(s.villager));
    assert_eq!(seen[0][3], 0.0, "the selection before the click");
    assert_eq!(seen[1][0], 1.0);
}

#[test]
fn carrier_sparse_slots_affect_food_and_reload_as_a_compact_vanilla_item_list() {
    use crate::extension::CoreApi;
    let Shop { mut g, c, villager } = shop();
    for id in [villager, g.spawn_mob(kind("minecraft:wandering_trader"), at(4.5, 0.5)).unwrap()] {
        let uuid = g.mobs[&id].uuid.to_string();
        let args = |id: i32, op: &str| [id.to_string(), uuid.clone(), op.into()];
        let mut contents = vec![None; 8];
        contents[1] = some_stack("minecraft:bread", 2);
        contents[7] = some_stack("minecraft:bread", 3);
        g.ext_op_stacks("carrier_inventory", &args(id, "replace"), contents.clone()).unwrap();
        assert_eq!(npc_of(&mut g, id).food_points(), 20);
        let mut wrong = args(id, "1");
        wrong[1] = c.uuid.to_string();
        assert!(g.ext_op_stacks("carrier_inventory", &wrong, vec![None]).is_none());
        let mut invalid = vec![None; 8];
        invalid[7] = some_stack("minecraft:bread", 65);
        assert!(g.ext_op_stacks("carrier_inventory", &args(id, "replace"), invalid).is_none());
        assert_eq!(g.ext_op_stacks("carrier_inventory", &args(id, "read"), vec![]).unwrap().1, contents);
        let record = g.mobs.remove(&id).unwrap().to_record(g.ticks).unwrap();
        let loaded = g.restore_mob(record).unwrap();
        let carried = g.ext_op_stacks("carrier_inventory", &args(loaded, "read"), vec![]).unwrap().1;
        assert_eq!(carried[0], some_stack("minecraft:bread", 5));
        assert!(carried[1..].iter().all(Option::is_none));
        g.ext_op_stacks("carrier_inventory", &args(loaded, "0"), vec![None]).unwrap();
        assert!(g.mobs[&loaded].to_record(g.ticks).unwrap().common.extra.get("Inventory").is_none());
    }
}

#[test]
fn bukkit_merchant_changes_an_open_result_without_reselecting_or_losing_payment() {
    use crate::extension::CoreApi;
    let mut s = shop();
    let mob = s.villager;
    let id = s.g.mobs[&mob].uuid.to_string();
    let args = |op: &str| [mob.to_string(), id.clone(), op.into()];
    let call = |g: &mut Game, op: &str| g.ext_op_stacks("npc_offers", &args(op), vec![]).unwrap();
    assert!(call(&mut s.g, "trader").0.is_empty());
    give(&mut s.g, &s.c, Slot::Inventory(9), some_stack("minecraft:emerald", 12));
    open(&mut s);
    s.c.send(ClientAction::SelectTrade(1));
    step(&mut s.g);
    let i = index_of(&s.g, &s.c);
    assert_eq!(call(&mut s.g, "trader").0, [s.c.uuid.to_string()]);
    assert_eq!(window_slot(&s, 2).unwrap().item, item_id("bread"));
    let (before, stacks) = call(&mut s.g, "read");
    assert_eq!(before.len(), 2);
    assert_eq!(stacks[0].as_ref().unwrap().count, 20);
    assert_eq!(stacks[1], None);
    let mut replace = args("replace:1").to_vec();
    replace.push("9;3;6;0;0.25;0;0".into());
    let updated = vec![some_stack("minecraft:emerald", 4), None, some_stack("minecraft:apple", 1)];
    s.g.ext_op_stacks("npc_offers", &replace, updated).unwrap();
    assert_eq!(s.g.open_merchant_of(i).unwrap().2, 1);
    assert_eq!(window_slot(&s, 0).unwrap().count, 12);
    assert_eq!(window_slot(&s, 2).unwrap().item, item_id("apple"));
    let info = merchant_info(&s.c.drain()).unwrap();
    assert_eq!(info.offers[1].uses, 3);
    assert_eq!(info.offers[1].result.item, item_id("apple"));
    s.c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(0), count: 1 });
    step(&mut s.g);
    assert_eq!(slot_of(&s.g, &s.c, Slot::Inventory(0)).unwrap().item, item_id("apple"));
    assert_eq!(window_slot(&s, 0).unwrap().count, 8, "new price charged");
    assert_eq!(call(&mut s.g, "read").0, [before[0].clone(), "9;4;6;0;0.25;0;0".into()]);
    call(&mut s.g, "set");
    assert!(window_slot(&s, 2).is_none());
    assert_eq!(window_slot(&s, 0).unwrap().count, 8);
}

#[test]
fn bukkit_npc_offer_rejects_partial_writes_and_stale_ids_and_restores_two_costs() {
    let Shop { mut g, c, villager } = shop();
    for id in [villager, g.spawn_mob(kind("minecraft:wandering_trader"), at(4.5, 0.5)).unwrap()] {
        let uuid = g.mobs[&id].uuid;
        let row = "11;2;7;0;0.25;4;-1".to_string();
        let mut cost = Cost::new(item_id("potion"), 1);
        cost.water = true;
        let items = vec![some_stack("minecraft:emerald", 2), Some(cost.stack(1)), some_stack("minecraft:book", 3)];
        let rows = [row.clone()];
        assert!(g.npc_offers_op(id, c.uuid, "set", &rows, items.clone()).is_none());
        let init = g.npc_offers_op(id, uuid, "read", &[], vec![]).unwrap();
        assert!(!init.0.is_empty());
        let mut doubled = items.clone();
        doubled.extend(items.clone());
        doubled[3].as_mut().unwrap().damage = 1; // a cost predicate the core cannot honour
        let rejected = g.npc_offers_op(id, uuid, "set", &[row.clone(), row.clone()], doubled).unwrap();
        assert_eq!(rejected.0, ["invalid"]);
        assert_eq!(g.npc_offers_op(id, uuid, "read", &[], vec![]).unwrap(), init);
        assert!(g.npc_offers_op(id, uuid, "replace:999", &rows, items.clone()).is_none());
        g.npc_offers_op(id, uuid, "set", &rows, items.clone()).unwrap();
        let record = g.mobs.remove(&id).unwrap().to_record(g.ticks).unwrap();
        let loaded = g.restore_mob(record).unwrap();
        assert_eq!(g.npc_offers_op(loaded, uuid, "read", &[], vec![]).unwrap(), (vec![row], items));
    }
}

#[test]
fn merchant_callbacks_may_replace_recipes_before_vetoing_the_original() {
    for kind in ["villager_replenish_trade", "villager_acquire_trade"] {
        let mut s = shop();
        let mob = s.villager;
        let uuid = s.g.mobs[&mob].uuid;
        npc_of(&mut s.g, mob).xp = 9;
        let (handler, _) = script(move |api, event| {
            if let Event::Occurrence { kind: active, cancelled, .. } = event && *active == kind {
                api.ext_op_stacks("npc_offers", &[mob.to_string(), uuid.to_string(), "set".into(),
                    "10;7;1;0;0;0;0".into()],
                    vec![some_stack("minecraft:gold_ingot", 1), None, some_stack("minecraft:apple", 1)]).unwrap();
                *cancelled = true;
            }
        });
        s.g.set_extension(Some(Box::new(handler)));
        s.g.start_extension();
        if kind == "villager_replenish_trade" {
            s.g.restock_villager(mob, 1000);
        } else {
            give(&mut s.g, &s.c, Slot::Inventory(9), some_stack("minecraft:wheat", 20));
            open(&mut s);
            s.c.send(ClientAction::SelectTrade(0));
            s.c.send(ClientAction::MoveItems { from: Slot::Container(2), to: Slot::Inventory(0), count: 1 });
            step(&mut s.g);
        }
        let offers = npc_of(&mut s.g, mob).offers.as_ref().unwrap();
        assert_eq!(offers.len(), 1, "{kind}");
        assert_eq!((offers[0].uses, offers[0].result.item), (7, item_id("apple")));
    }
}

#[test]
fn bukkit_gossip_changes_prices_survives_reload_and_checks_uuid() {
    use crate::extension::CoreApi;
    let Shop { mut g, c, villager } = shop();
    let who = g.mobs[&villager].uuid.to_string();
    let player = c.uuid.to_string();
    let call = |g: &mut Game, args: &[&str]| {
        let mut a = vec![villager.to_string(), who.clone()];
        a.extend(args.iter().map(|s| s.to_string()));
        g.ext_op("villager_gossip", &a)
    };
    assert_eq!(call(&mut g, &["interval"]).unwrap(), ["24000"]);
    assert!(call(&mut g, &["interval", "-1"]).is_none());
    call(&mut g, &["interval", "12345"]).unwrap();
    assert!(g.ext_op("villager_gossip", &[villager.to_string(), player.clone(), "interval".into()]).is_none());
    assert!(call(&mut g, &["get", &player, "invalid"]).is_none());
    call(&mut g, &["commit", &player, "major_positive", "0", "300"]).unwrap();
    assert!(call(&mut g, &["commit", &player, "major_positive", "0", "5"]).is_none());
    assert_eq!(call(&mut g, &["get", &player, "major_positive"]).unwrap(), ["20", "5", "20"]);
    assert_eq!(call(&mut g, &["sum", &player]).unwrap(), ["100"]);
    let record = g.mobs.remove(&villager).unwrap().to_record(g.ticks).unwrap();
    let live = g.restore_mob(record).unwrap();
    let npc = npc_of(&mut g, live);
    assert_eq!(npc.gossip_decay_time, 12345);
    npc.offers = Some(vec![offer(("wheat", 20), ("emerald", 1), 16, 2, 0.05)]);
    npc.update_special_prices(c.uuid, None);
    assert_eq!(npc.offers.as_ref().unwrap()[0].cost_a_count(), 15);
}

#[test]
fn reputation_decay_at_custom_tick_and_transfer_are_cancellable() {
    let Shop { mut g, c, villager } = shop();
    let other = g.spawn_mob(kind("minecraft:villager"), at(4.5, 0.5)).unwrap();
    let (script, _log) = script(|_, event| {
        if let Event::Occurrence { kind: "villager_reputation_change", strs, nums, cancelled, .. } = event {
            match strs[1].as_str() {
                "DECAY" if strs[2] == "MINOR_NEGATIVE" => *cancelled = true,
                "DECAY" => nums[2] = 6.0,
                "GOSSIP" => *cancelled = true,
                _ => {}
            }
        }
    });
    g.set_extension(Some(Box::new(script)));
    g.start_extension();
    let npc = npc_of(&mut g, villager);
    npc.gossip_decay_time = 13;
    npc.gossips.set(c.uuid, GossipType::MinorNegative, 25);
    npc.gossips.set(c.uuid, GossipType::Trading, 10);
    g.ticks = 12;
    g.tick_npc(villager);
    assert_eq!(npc_of(&mut g, villager).gossips.get(c.uuid, GossipType::Trading), 10);
    g.ticks = 13;
    g.tick_npc(villager);
    let npc = npc_of(&mut g, villager);
    assert_eq!(npc.last_gossip_decay, 13);
    assert_eq!(npc.gossips.get(c.uuid, GossipType::MinorNegative), 25);
    assert_eq!(npc.gossips.get(c.uuid, GossipType::Trading), 6);
    npc_of(&mut g, other).gossips.set(c.uuid, GossipType::MajorNegative, 70);
    g.ticks = 2400 - villager as u64 % 20;
    g.tick_npc(villager);
    let now = g.ticks;
    let npc = npc_of(&mut g, villager);
    assert_eq!(npc.last_gossip, now);
    assert_eq!(npc.gossips.get(c.uuid, GossipType::MajorNegative), 0);
}

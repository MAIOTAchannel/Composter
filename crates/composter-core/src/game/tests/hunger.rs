//! Tests for hunger (`FoodData`: exhaustion, natural regeneration, starvation), `FoodLevelChange`,
//! `CoreApi::set_food`, and eating (`UseItem`, `ReleaseItem`, `PlayerItemConsume`, interruptions).

use super::*;
use crate::session::{MAX_FOOD, OFFHAND_SLOT};

fn api(g: &mut Game) -> &mut dyn CoreApi {
    g
}

#[test]
fn long_sprint_drains_saturation_then_food_and_fires_food_level_change() {
    let (mut g, log) = scripted(|_, _| {});
    let c = loaded(&mut g, "alice", 2);
    c.send(ClientAction::SetSprinting(true));
    step(&mut g);
    log.lock().unwrap().clear();

    // Starting saturation = 5.0 (costs 20.0 exhaustion to drain), then 1 food = 4.0 exhaustion.
    // Sprinting costs 0.1 exhaustion per meter -> 250 meters = 25.0 exhaustion -> saturation 0, food 19.
    let mut x = 0.5;
    for _ in 0..50 {
        x += 5.0;
        c.mv(x);
        step(&mut g);
    }
    let p = player(&g, &c);
    assert_eq!(p.saturation, 0.0, "saturation drained");
    assert!(p.food < MAX_FOOD, "food drained: {}", p.food);
    assert!(
        log.lock().unwrap().iter().any(|e| e == "food"),
        "FoodLevelChange fired"
    );
}

#[test]
fn natural_regeneration_fast_and_slow() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);

    // 1. Fast regeneration: food = 20, saturation = 6.0, health = 10.0 -> heals 1.0 after 10 ticks.
    api(&mut g).set_health(c.uuid, 10.0);
    api(&mut g).set_food(c.uuid, MAX_FOOD, 6.0);
    for _ in 0..9 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).health, 10.0, "not yet at tick 9");
    step(&mut g);
    assert_eq!(
        player(&g, &c).health,
        11.0,
        "fast regen heals 1.0 at tick 10"
    );

    // 2. Slow regeneration: food = 18, saturation = 0.0, health = 10.0 -> heals 1.0 after 80 ticks.
    api(&mut g).set_health(c.uuid, 10.0);
    api(&mut g).set_food(c.uuid, 18, 0.0);
    // Reset exhaustion from earlier fast regen so food stays >= 18.
    player_mut(&mut g, &c).exhaustion = 0.0;
    for _ in 0..79 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).health, 10.0, "not yet at tick 79");
    step(&mut g);
    assert_eq!(
        player(&g, &c).health,
        11.0,
        "slow regen heals 1.0 at tick 80"
    );
}

#[test]
fn starvation_stops_at_normal_difficulty_floor_of_one_health() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    api(&mut g).set_food(c.uuid, 0, 0.0);
    api(&mut g).set_health(c.uuid, 3.0);

    // 80 ticks -> 2.0, another 80 ticks -> 1.0, another 160 ticks -> stays at 1.0 (alive).
    for _ in 0..80 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).health, 2.0);
    for _ in 0..80 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).health, 1.0);
    for _ in 0..160 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).health, 1.0, "starvation floor on Normal");
    assert!(!api(&mut g).player(c.uuid).unwrap().dead);
}

#[test]
fn creative_and_spectator_have_no_hunger_or_starvation() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);

    for mode in [GameMode::Creative, GameMode::Spectator] {
        api(&mut g).set_game_mode(c.uuid, mode);
        api(&mut g).set_food(c.uuid, 0, 0.0);
        api(&mut g).set_health(c.uuid, 10.0);
        for _ in 0..100 {
            step(&mut g);
        }
        assert_eq!(player(&g, &c).health, 10.0, "{mode:?} does not starve");
    }
}

#[test]
fn eating_completes_consumes_item_returns_remainder_and_orders_updates() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = loaded(&mut g, "alice", 2);
    api(&mut g).set_food(c.uuid, 10, 0.0);
    api(&mut g).set_slot(
        c.uuid,
        Slot::Inventory(0),
        some_stack("minecraft:mushroom_stew", 1),
    );
    step(&mut g);
    c.drain();
    log.lock().unwrap().clear();

    let ticks =
        composter_data::items::consumable(composter_data::items::id("minecraft:mushroom_stew").unwrap())
            .unwrap()
            .ticks;
    let food =
        composter_data::items::food(composter_data::items::id("minecraft:mushroom_stew").unwrap()).unwrap();

    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..(ticks - 1) {
        step(&mut g);
        assert!(
            !c.drain()
                .iter()
                .any(|u| matches!(u, ViewUpdate::ItemUseFinished { .. })),
            "must not finish early"
        );
    }
    // Final tick completes consumption.
    step(&mut g);
    let updates = c.drain();
    let set_pos = updates
        .iter()
        .position(|u| {
            matches!(
                u,
                ViewUpdate::SetSlot {
                    slot: Slot::Inventory(0),
                    ..
                }
            )
        })
        .expect("SetSlot sent");
    let health_pos = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::Health { .. }))
        .expect("Health sent");
    let finish_pos = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::ItemUseFinished { .. }))
        .expect("ItemUseFinished sent");
    assert!(set_pos < finish_pos, "SetSlot precedes ItemUseFinished");
    assert!(health_pos < finish_pos, "Health precedes ItemUseFinished");

    // Mushroom stew converted to empty bowl; nutrition and saturation applied.
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:bowl", 1)
    );
    assert_eq!(player(&g, &c).food, 10 + food.nutrition);
    assert!((player(&g, &c).saturation - food.saturation).abs() < 1e-4);
    assert!(log.lock().unwrap().iter().any(|e| e == "consume"));
}

#[test]
fn eating_rules_for_full_hunger_can_always_eat_and_creative() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);

    // 1. Full hunger + apple (can_always_eat == false): cannot eat.
    api(&mut g).set_slot(c.uuid, Slot::Inventory(0), some_stack("minecraft:apple", 3));
    step(&mut g);
    c.drain();
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..40 {
        step(&mut g);
    }
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:apple", 3)
    );

    // 2. Full hunger + golden_apple (can_always_eat == true): can eat!
    api(&mut g).set_slot(
        c.uuid,
        Slot::Inventory(0),
        some_stack("minecraft:golden_apple", 2),
    );
    step(&mut g);
    c.drain();
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..32 {
        step(&mut g);
    }
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:golden_apple", 1)
    );
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::ItemUseFinished { .. }))
    );

    // 3. Creative mode + full hunger + apple: can eat, stack NOT decremented.
    api(&mut g).set_game_mode(c.uuid, GameMode::Creative);
    api(&mut g).set_slot(c.uuid, Slot::Inventory(0), some_stack("minecraft:apple", 3));
    step(&mut g);
    c.drain();
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..32 {
        step(&mut g);
    }
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:apple", 3),
        "creative does not consume the item"
    );
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::ItemUseFinished { .. }))
    );
}

#[test]
fn eating_interrupted_by_release_slot_change_death_and_inventory_change() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);
    api(&mut g).set_food(c.uuid, 10, 0.0);

    // 1. Interrupted by ReleaseItem.
    api(&mut g).set_slot(c.uuid, Slot::Inventory(0), some_stack("minecraft:apple", 2));
    step(&mut g);
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..10 {
        step(&mut g);
    }
    c.send(ClientAction::ReleaseItem);
    for _ in 0..30 {
        step(&mut g);
    }
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:apple", 2)
    );
    assert_eq!(player(&g, &c).food, 10);

    // 2. Interrupted by hotbar slot change.
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..10 {
        step(&mut g);
    }
    c.send(ClientAction::SetHeldSlot(1));
    for _ in 0..30 {
        step(&mut g);
    }
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:apple", 2)
    );
    assert_eq!(player(&g, &c).food, 10);

    // 3. Interrupted by inventory change of the eating slot (offhand).
    api(&mut g).set_slot(
        c.uuid,
        Slot::Inventory(OFFHAND_SLOT),
        some_stack("minecraft:apple", 2),
    );
    step(&mut g);
    c.send(ClientAction::UseItem { hand: Hand::Off });
    for _ in 0..10 {
        step(&mut g);
    }
    api(&mut g).set_slot(
        c.uuid,
        Slot::Inventory(OFFHAND_SLOT),
        some_stack("minecraft:apple", 1),
    );
    for _ in 0..30 {
        step(&mut g);
    }
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(OFFHAND_SLOT)),
        some_stack("minecraft:apple", 1)
    );
    assert_eq!(player(&g, &c).food, 10);

    // 4. Interrupted by death.
    c.send(ClientAction::SetHeldSlot(0));
    step(&mut g);
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..10 {
        step(&mut g);
    }
    api(&mut g).set_health(c.uuid, 0.0);
    c.drain();
    for _ in 0..30 {
        step(&mut g);
    }
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::ItemUseFinished { .. }))
    );
}

#[test]
fn consume_and_food_level_events_can_cancel_or_modify_with_revalidation() {
    // 1. PlayerItemConsume cancelled -> item kept, no food gained, no ItemUseFinished.
    let (mut g, _) = scripted(|_, e| {
        if let Event::PlayerItemConsume { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    api(&mut g).set_food(c.uuid, 10, 0.0);
    api(&mut g).set_slot(c.uuid, Slot::Inventory(0), some_stack("minecraft:apple", 2));
    step(&mut g);
    c.drain();
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..35 {
        step(&mut g);
    }
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:apple", 2)
    );
    assert_eq!(player(&g, &c).food, 10);
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::ItemUseFinished { .. }))
    );

    // 2. Extension swaps the slot during PlayerItemConsume -> re-validation aborts.
    let (mut g, _) = scripted(|api, e| {
        if let Event::PlayerItemConsume { player, .. } = e {
            api.set_slot(*player, Slot::Inventory(0), None);
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    api(&mut g).set_food(c.uuid, 10, 0.0);
    api(&mut g).set_slot(c.uuid, Slot::Inventory(0), some_stack("minecraft:apple", 2));
    step(&mut g);
    c.drain();
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..35 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).food, 10);
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::ItemUseFinished { .. }))
    );

    // 3. FoodLevelChange can override food level.
    let (mut g, _) = scripted(|_, e| {
        if let Event::FoodLevelChange { food, .. } = e {
            *food = 19;
        }
    });
    let c = loaded(&mut g, "alice", 2);
    api(&mut g).set_food(c.uuid, 10, 0.0);
    api(&mut g).set_slot(c.uuid, Slot::Inventory(0), some_stack("minecraft:apple", 1));
    step(&mut g);
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..35 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).food, 19);
}

#[test]
fn core_api_set_food_clamps_and_fires_no_events() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = loaded(&mut g, "alice", 2);
    c.drain();
    log.lock().unwrap().clear();

    assert!(!api(&mut g).set_food(c.uuid, 10, f32::NAN));
    assert!(api(&mut g).set_food(c.uuid, 250, 99.0));
    assert_eq!(player(&g, &c).food, MAX_FOOD);
    assert_eq!(player(&g, &c).saturation, f32::from(MAX_FOOD));

    assert!(api(&mut g).set_food(c.uuid, 5, 10.0));
    assert_eq!(player(&g, &c).food, 5);
    assert_eq!(player(&g, &c).saturation, 5.0);

    assert!(log.lock().unwrap().is_empty());
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Health { food: 5, .. }))
    );
}

#[test]
fn a_bedrock_meal_only_stops_for_a_matching_release() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "diner", 2);
    player_mut(&mut g, &c).profile.edition = crate::session::Edition::Bedrock;
    api(&mut g).set_food(c.uuid, 10, 0.);
    api(&mut g).set_slot(c.uuid, Slot::Inventory(0), some_stack("minecraft:apple", 1));
    step(&mut g);
    c.drain();
    let release = |hand, slot, completed_charge| ClientAction::ReleaseHeldItem {
        hand, slot, completed_charge,
    };
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    c.send(release(Hand::Main, 0, false));
    for _ in 0..40 { step(&mut g); }
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), some_stack("minecraft:apple", 1));
    assert_eq!(player(&g, &c).food, 10);
    assert!(!c.drain().iter().any(|u| matches!(u, ViewUpdate::ItemUseFinished { .. })));
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    c.send(release(Hand::Off, crate::session::OFFHAND_SLOT, false));
    c.send(release(Hand::Main, 1, false));
    c.send(release(Hand::Main, 0, true));
    for _ in 0..40 { step(&mut g); }
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), None);
    assert!(player(&g, &c).food > 10);
    let apple = composter_data::items::id("minecraft:apple").unwrap();
    assert!(c.drain().iter().any(|u| matches!(u,
        ViewUpdate::ItemUseFinished { item, drinks: false } if *item == apple
    )));
}

#[test]
fn an_active_meal_is_visible_and_repeated_use_does_not_restart_the_timer() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "diner", 2);
    let mut b = loaded(&mut g, "guest", 2);
    let id = player(&g, &c).entity_id;
    b.drain();
    let milk = some_stack("minecraft:milk_bucket", 1);
    let spyglass = some_stack("minecraft:spyglass", 1);
    api(&mut g).set_slot(c.uuid, Slot::Inventory(0), spyglass.clone());
    api(&mut g).set_slot(c.uuid, Slot::Inventory(OFFHAND_SLOT), milk.clone());
    c.send(ClientAction::UseItem { hand: Hand::Off });
    step(&mut g);
    let updates = b.drain();
    let held = updates.iter().position(|u| matches!(u,
        ViewUpdate::EntityEquipment { entity_id, item, .. } if *entity_id == id && item == &milk
    )).expect("off-hand item");
    let used = updates.iter().position(|u| matches!(u,
        ViewUpdate::EntityUse { entity_id, using: Some(Hand::Off), blocking: false, .. } if *entity_id == id
    )).expect("drinking");
    assert!(held < used);
    let left = player(&g, &c).eating.as_ref().unwrap().remaining_ticks;
    c.send(ClientAction::UseItem { hand: Hand::Off });
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    assert_eq!(player(&g, &c).use_state(), Some((Hand::Off, false)));
    assert_eq!(player(&g, &c).eating.as_ref().unwrap().remaining_ticks, left - 1);
    for _ in 1..left {
        step(&mut g);
    }
    assert!(player(&g, &c).use_state().is_none());
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), spyglass);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(OFFHAND_SLOT)), some_stack("minecraft:bucket", 1));
    let updates = b.drain();
    let uses: Vec<_> = updates.iter().filter_map(|u| match u {
        ViewUpdate::EntityUse { entity_id, using, .. } if *entity_id == id => Some(*using),
        _ => None,
    }).collect();
    assert_eq!(uses, vec![None]);
}

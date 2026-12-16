//! Tests for melee combat: damage & cooldown scaling, knockback, reach/visibility/target
//! validation, weapon durability, and combat exhaustion.

use super::*;
use crate::extension::DamageCause;
use crate::session::{CHEST_SLOT, FEET_SLOT, HEAD_SLOT, ItemMeta, LEGS_SLOT, MAX_HEALTH};

fn api(g: &mut Game) -> &mut dyn CoreApi {
    g
}

fn pos(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

fn rot() -> Rotation {
    Rotation {
        yaw: 0.0,
        pitch: 0.0,
    }
}

#[test]
fn melee_damage_scales_with_weapon_and_attack_cooldown() {
    let mut g = game(4, 2);
    let attacker = loaded(&mut g, "attacker", 2);
    let victim = loaded(&mut g, "victim", 2);
    // Stand 2 blocks apart.
    api(&mut g).teleport(victim.uuid, pos(2.5, -60.0, 0.5), rot());
    step(&mut g);

    let victim_id = player(&g, &victim).entity_id;

    // 1. Fist attack at full charge: base 1.0 damage.
    for _ in 0..10 {
        step(&mut g);
    }
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    assert_eq!(player(&g, &victim).health, 19.0);

    // 2. Equip diamond sword (base 1 + 6 = 7, speed 4 - 2.4 = 1.6 -> delay 12.5 ticks).
    api(&mut g).set_slot(
        attacker.uuid,
        Slot::Inventory(0),
        some_stack("minecraft:diamond_sword", 1),
    );
    // Wait out victim invulnerability AND full sword recharge (13 ticks).
    for _ in 0..15 {
        step(&mut g);
    }
    api(&mut g).set_health(victim.uuid, MAX_HEALTH);
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    assert_eq!(player(&g, &victim).health, 13.0, "full sword hit deals 7.0");

    // 3. Wait 10 ticks for victim invulnerability to clear (so sword is only partly recharged:
    //    wait 10 ticks -> 10/12.5? Actually let's test an immediate hit after 1 tick on a fresh
    //    victim so invuln doesn't interfere!).
    let victim2 = loaded(&mut g, "victim2", 2);
    api(&mut g).teleport(victim2.uuid, pos(2.5, -60.0, 0.5), rot());
    step(&mut g);
    let v2_id = player(&g, &victim2).entity_id;
    // Reset cooldown by switching hotbar slot and back.
    attacker.send(ClientAction::SetHeldSlot(1));
    attacker.send(ClientAction::SetHeldSlot(0));
    step(&mut g);
    // Attack immediately next tick (attack_ticks == 1): scale = (1 + 0.5) / 12.5 = 0.12
    // factor = 0.2 + 0.12^2 * 0.8 = 0.21152 -> damage = 7 * 0.21152 = 1.48064
    attacker.send(ClientAction::Attack { target: v2_id });
    step(&mut g);
    let expected = MAX_HEALTH - 7.0 * (0.2 + 0.12_f32 * 0.12 * 0.8);
    assert!(
        (player(&g, &victim2).health - expected).abs() < 1e-3,
        "got {}, expected {expected}",
        player(&g, &victim2).health
    );
}

#[test]
fn melee_sends_knockback_velocity_and_scales_with_sprint_and_resistance() {
    let mut g = game(4, 2);
    let attacker = loaded(&mut g, "attacker", 2);
    let mut victim = loaded(&mut g, "victim", 2);
    api(&mut g).teleport(attacker.uuid, pos(0.5, -60.0, 0.5), rot());
    api(&mut g).teleport(victim.uuid, pos(2.5, -60.0, 0.5), rot());
    step(&mut g);
    victim.drain();

    let victim_id = player(&g, &victim).entity_id;
    // Base hit pushes victim in +X direction (away from attacker at x=0.5).
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    let vel = victim
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Velocity(v) => Some(v),
            _ => None,
        })
        .expect("knockback Velocity sent");
    assert!(vel.x > 0.35, "pushed +X: {vel:?}");
    assert!(vel.y > 0.35, "lifted on ground: {vel:?}");

    // Sprint full-strength attack gives extra knockback and stops sprinting.
    for _ in 0..15 {
        step(&mut g);
    }
    attacker.send(ClientAction::SetSprinting(true));
    step(&mut g);
    victim.drain();
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    let sprint_vel = victim
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Velocity(v) => Some(v),
            _ => None,
        })
        .expect("sprint knockback Velocity sent");
    assert!(
        sprint_vel.x > vel.x + 0.4,
        "sprint kb stronger: {sprint_vel:?} vs {vel:?}"
    );
    assert!(
        !player(&g, &attacker).sprinting,
        "sprint kb clears sprinting"
    );

    // Full netherite armor gives 0.4 knockback resistance (0.1 * 4) -> reduced knockback.
    for _ in 0..15 {
        step(&mut g);
    }
    for (slot, name) in [
        (HEAD_SLOT, "minecraft:netherite_helmet"),
        (CHEST_SLOT, "minecraft:netherite_chestplate"),
        (LEGS_SLOT, "minecraft:netherite_leggings"),
        (FEET_SLOT, "minecraft:netherite_boots"),
    ] {
        api(&mut g).set_slot(victim.uuid, Slot::Inventory(slot), some_stack(name, 1));
    }
    step(&mut g);
    victim.drain();
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    let res_vel = victim
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Velocity(v) => Some(v),
            _ => None,
        })
        .expect("resisted knockback sent");
    assert!(
        res_vel.x < vel.x,
        "netherite reduces knockback: {res_vel:?} vs {vel:?}"
    );
}

#[test]
fn invalid_melee_targets_are_ignored() {
    let mut g = game(4, 2);
    let attacker = loaded(&mut g, "attacker", 2);
    let victim = loaded(&mut g, "victim", 2);
    step(&mut g);

    let attacker_id = player(&g, &attacker).entity_id;
    let victim_id = player(&g, &victim).entity_id;

    // 1. Self attack ignored.
    attacker.send(ClientAction::Attack {
        target: attacker_id,
    });
    step(&mut g);
    assert_eq!(player(&g, &attacker).health, MAX_HEALTH);

    // 2. Item entity attack ignored.
    let item_id = api(&mut g)
        .spawn_item(
            pos(1.5, -60.0, 0.5),
            some_stack("minecraft:stone", 1).unwrap(),
            Velocity::default(),
        )
        .unwrap();
    step(&mut g);
    attacker.send(ClientAction::Attack { target: item_id });
    step(&mut g);
    assert!(api(&mut g).entity(item_id).is_some());

    // 3. Out of reach (> 6.0 blocks in survival) ignored.
    api(&mut g).teleport(victim.uuid, pos(10.0, -60.0, 0.5), rot());
    step(&mut g);
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    assert_eq!(player(&g, &victim).health, MAX_HEALTH);

    // 4. Invisible target (far away in another chunk) ignored.
    api(&mut g).teleport(victim.uuid, pos(200.0, -60.0, 0.5), rot());
    settle(&mut g);
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    assert_eq!(player(&g, &victim).health, MAX_HEALTH);

    // 5. Spectator cannot attack.
    api(&mut g).teleport(victim.uuid, pos(1.5, -60.0, 0.5), rot());
    api(&mut g).set_game_mode(attacker.uuid, GameMode::Spectator);
    settle(&mut g);
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    assert_eq!(player(&g, &victim).health, MAX_HEALTH);

    // 6. Dead target ignored.
    api(&mut g).set_game_mode(attacker.uuid, GameMode::Survival);
    let v_idx = index_of(&g, &victim);
    g.damage_player(v_idx, DamageCause::Kill, f32::MAX);
    step(&mut g);
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    assert!(api(&mut g).player(victim.uuid).unwrap().dead);
}

#[test]
fn weapon_loses_durability_and_breaks_except_in_creative_or_unbreakable() {
    let mut g = game(4, 2);
    let attacker = loaded(&mut g, "attacker", 2);
    let victim = loaded(&mut g, "victim", 2);
    api(&mut g).teleport(victim.uuid, pos(2.0, -60.0, 0.5), rot());
    step(&mut g);
    let victim_id = player(&g, &victim).entity_id;

    // 1. Iron sword loses 1 durability per hit.
    api(&mut g).set_slot(
        attacker.uuid,
        Slot::Inventory(0),
        some_stack("minecraft:iron_sword", 1),
    );
    for _ in 0..15 {
        step(&mut g);
    }
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    assert_eq!(
        slot_of(&g, &attacker, Slot::Inventory(0)).unwrap().damage,
        1
    );

    // 2. Iron axe (mining tool) loses 2 durability per hit.
    api(&mut g).set_slot(
        attacker.uuid,
        Slot::Inventory(0),
        some_stack("minecraft:iron_axe", 1),
    );
    for _ in 0..15 {
        step(&mut g);
    }
    api(&mut g).set_health(victim.uuid, MAX_HEALTH);
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    assert_eq!(
        slot_of(&g, &attacker, Slot::Inventory(0)).unwrap().damage,
        2
    );

    // 3. Almost-broken sword breaks and vanishes.
    let mut almost = some_stack("minecraft:wooden_sword", 1).unwrap();
    let max = composter_data::items::max_damage(almost.item);
    almost.damage = max - 1;
    api(&mut g).set_slot(attacker.uuid, Slot::Inventory(0), Some(almost));
    for _ in 0..15 {
        step(&mut g);
    }
    api(&mut g).set_health(victim.uuid, MAX_HEALTH);
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    assert_eq!(slot_of(&g, &attacker, Slot::Inventory(0)), None);

    // 4. Unbreakable sword takes no durability damage.
    let mut unb = some_stack("minecraft:diamond_sword", 1).unwrap();
    unb.meta = Some(Arc::new(ItemMeta {
        unbreakable: true,
        ..ItemMeta::default()
    }));
    api(&mut g).set_slot(attacker.uuid, Slot::Inventory(0), Some(unb));
    for _ in 0..15 {
        step(&mut g);
    }
    api(&mut g).set_health(victim.uuid, MAX_HEALTH);
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    assert_eq!(
        slot_of(&g, &attacker, Slot::Inventory(0)).unwrap().damage,
        0
    );

    // 5. Creative attacker loses no weapon durability.
    api(&mut g).set_game_mode(attacker.uuid, GameMode::Creative);
    api(&mut g).set_slot(
        attacker.uuid,
        Slot::Inventory(0),
        some_stack("minecraft:iron_sword", 1),
    );
    for _ in 0..15 {
        step(&mut g);
    }
    api(&mut g).set_health(victim.uuid, MAX_HEALTH);
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    assert_eq!(
        slot_of(&g, &attacker, Slot::Inventory(0)).unwrap().damage,
        0
    );
}

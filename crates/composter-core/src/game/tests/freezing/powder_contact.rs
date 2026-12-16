use super::*;

fn walk(c: &Client, x: f64, y: f64, grounded: bool) {
    c.send(ClientAction::Move {
        position: Some(Position { x, y, z: SPOT.z }),
        rotation: None,
        on_ground: grounded,
    });
}

#[test]
fn leather_boots_support_normal_walk_but_sneaking_descends() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g);
    let snow_pos = snow_at_feet(&mut g);
    give(
        &mut g,
        &c,
        Slot::Inventory(FEET_SLOT),
        some_stack("minecraft:leather_boots", 1),
    );
    player_mut(&mut g, &c).position.y = -59.0;
    c.drain();
    walk(&c, 40.6, -59.0, true);
    step(&mut g);
    assert_eq!(player(&g, &c).position.x, 40.6);
    assert_eq!(player(&g, &c).supporting_block, Some(snow_pos));
    assert_eq!(player(&g, &c).ticks_frozen, 0);
    c.drain();
    walk(&c, 40.6, -59.125, false);
    step(&mut g);
    assert_eq!(player(&g, &c).position.y, -59.0);
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Teleport { .. }))
    );
    c.send(ClientAction::SetSneaking(true));
    walk(&c, 40.6, -59.125, false);
    step(&mut g);
    assert_eq!(player(&g, &c).position.y, -59.125);
    assert_eq!(player(&g, &c).ticks_frozen, 0);
    // Releasing shift inside the powder must not trap or raise the player.
    c.send(ClientAction::SetSneaking(false));
    walk(&c, 40.6, -59.5, false);
    step(&mut g);
    assert_eq!(player(&g, &c).position.y, -59.5);
}

#[test]
fn contact_differs_from_freeze_immunity_and_the_damage_rule() {
    for (slot, gear, freezes) in [
        (HEAD_SLOT, "minecraft:leather_helmet", false),
        (FEET_SLOT, "minecraft:iron_boots", true),
    ] {
        let mut g = game(2, 2);
        let c = survivor(&mut g);
        snow_at_feet(&mut g);
        g.set_game_rule(Rule::FreezeDamage, RuleValue::Bool(false));
        give(&mut g, &c, Slot::Inventory(slot), some_stack(gear, 1));
        player_mut(&mut g, &c).position.y = -59.;
        walk(&c, 40.5, -59.25, false);
        step(&mut g);
        assert_eq!(player(&g, &c).position.y, -59.25);
        assert_eq!(player(&g, &c).ticks_frozen > 0, freezes);
        assert_eq!(player(&g, &c).fall_distance, 0.);
    }
}

#[test]
fn tagged_mobs_and_leather_boots_stay_above_powder() {
    for (kind, boots, support) in [
        ("minecraft:rabbit", false, true),
        ("minecraft:endermite", false, true),
        ("minecraft:silverfish", false, true),
        ("minecraft:fox", false, true),
        ("minecraft:zombie", true, true),
        ("minecraft:cow", false, false),
        ("minecraft:polar_bear", false, false),
    ] {
        let mut g = game(2, 2);
        let _c = survivor(&mut g);
        snow_at_feet(&mut g);
        let id = spawn(&mut g, kind);
        let mob = g.mobs.get_mut(&id).unwrap();
        mob.position.y = -59.0;
        if boots {
            let item = composter_nbt::Compound::new().with("id", "minecraft:leather_boots");
            let equipment = composter_nbt::Compound::new().with("feet", composter_nbt::Tag::Compound(item));
            mob.common
                .extra
                .insert("equipment", composter_nbt::Tag::Compound(equipment));
        }
        let body = mob.bbox();
        let blocked = g.move_with_collision(id, body, [0., -0.125, 0.], false);
        assert_eq!(blocked[1], support, "{kind}");
        assert_eq!(g.mobs[&id].on_ground, support, "{kind}");
        assert_eq!(
            g.mobs[&id].position.y,
            if support { -59.0 } else { -59.125 }
        );
    }
}

#[test]
fn long_fall_has_a_temporary_nine_tenths_surface_then_sinks() {
    let mut g = game(2, 2);
    let _c = survivor(&mut g);
    g.console_command("gamerule spawn_mobs false");
    g.console_command("setblock 40 -60 40 minecraft:powder_snow");
    let id = spawn(&mut g, "minecraft:cow");
    let m = g.mobs.get_mut(&id).unwrap();
    m.position.y = -49.;
    m.heading = None;
    m.wander_until = 1000;
    for _ in 0..25 {
        step(&mut g);
        if g.mobs[&id].on_ground {
            break;
        }
    }
    let cow = &g.mobs[&id];
    assert!(cow.on_ground);
    assert!((cow.position.y - (-60. + f64::from(0.9_f32))).abs() < 1e-6);
    assert_eq!(cow.health, 10.0);
    step(&mut g);
    assert!(g.mobs[&id].position.y < -59.2);
    assert!(g.mobs[&id].ticks_frozen > 0);
}

#[test]
fn stuck_multiplier_is_applied_once_and_frost_does_not_change_base_speed() {
    let mut g = game(2, 2);
    let _c = survivor(&mut g);
    snow_at_feet(&mut g);
    let id = spawn(&mut g, "minecraft:cow");
    let mob = g.mobs.get_mut(&id).unwrap();
    mob.position.y = -59.5;
    mob.ticks_frozen = 70;
    let speed = mob.attributes.speed;
    let body = mob.bbox();
    assert!((g.frosted_speed(&g.mobs[&id]) - (speed - 0.025)).abs() < 1e-6);
    g.move_with_collision(id, body, [0.25, -0.1, 0.1], false);
    let mob = &g.mobs[&id];
    assert!((mob.position.x - (SPOT.x + 0.225)).abs() < 1e-6);
    assert!((mob.position.z - (SPOT.z + 0.09)).abs() < 1e-6);
    assert!((mob.position.y - (-59.65)).abs() < 1e-6);
    assert_eq!(mob.ai.fall_distance, 0.0);
    assert_eq!(mob.velocity, crate::session::Velocity::default());
    assert_eq!(mob.attributes.speed, speed);
}

#[test]
fn a_burning_mob_only_breaks_powder_with_mob_griefing() {
    for allow in [false, true] {
        let mut g = game(2, 2);
        let _c = survivor(&mut g);
        let pos = snow_at_feet(&mut g);
        g.set_game_rule(Rule::MobGriefing, RuleValue::Bool(allow));
        let id = spawn(&mut g, "minecraft:cow");
        g.mobs.get_mut(&id).unwrap().ai.fire_ticks = 50;
        g.tick_freezing();
        assert_eq!(g.mobs[&id].ai.fire_ticks, 0);
        assert_eq!(
            g.block_at(pos),
            Some(if allow { BlockState::AIR } else { snow() })
        );
    }
}

#[test]
fn a_frosted_ground_mob_walks_slower_without_persisting_a_speed_penalty() {
    let stride = |frozen| {
        let mut g = game(2, 2);
        let _c = survivor(&mut g);
        let id = spawn(&mut g, "minecraft:cow");
        let cow = g.mobs.get_mut(&id).unwrap();
        cow.heading = Some(0.0);
        cow.wander_until = 1000;
        cow.on_ground = true;
        cow.ticks_frozen = frozen;
        let base = cow.attributes.speed;
        g.tick_mobs();
        assert_eq!(g.mobs[&id].attributes.speed, base);
        g.mobs.get_mut(&id).unwrap().position.y += 3.0;
        assert_eq!(g.frosted_speed(&g.mobs[&id]), base);
        g.mobs[&id].position.x - SPOT.x
    };
    let (warm, cold) = (stride(0), stride(140));
    assert!(cold > 0.0 && cold < warm, "warm {warm}, cold {cold}");
}

#[test]
fn an_ordinary_falling_player_lands_in_powder_without_stone_damage() {
    let mut g = game(2, 2);
    let c = survivor(&mut g);
    let snow_pos = snow_at_feet(&mut g);
    player_mut(&mut g, &c).position.y = -53.0;
    walk(&c, 40.5, -58.0, false);
    step(&mut g);
    assert!(player(&g, &c).fall_distance > 2.5);
    walk(&c, 40.5, -60.0 + f64::from(0.9_f32), true);
    step(&mut g);
    assert_eq!(player(&g, &c).supporting_block, Some(snow_pos));
    assert_eq!(player(&g, &c).health, 20.0);
    assert_eq!(player(&g, &c).fall_distance, 0.0);
}

#[test]
fn non_living_items_and_vehicles_freeze_and_extinguish_in_powder() {
    let mut g = game(2, 2);
    let _c = survivor(&mut g);
    let snow_pos = snow_at_feet(&mut g);
    let apple = composter_data::items::id("minecraft:apple").unwrap();
    let item_id = g
        .spawn_item_raw(
            Position { x: 40.5, y: -59.5, z: 40.5 },
            crate::session::ItemStack::new(apple, 1),
            crate::session::Velocity::default(),
            0,
        )
        .expect("item");
    let boat_id = g
        .spawn_vehicle(
            "minecraft:oak_boat",
            Position { x: 40.5, y: -59.5, z: 40.5 },
            0.0,
        )
        .expect("boat");

    for _ in 0..5 {
        g.tick_freezing();
    }
    assert_eq!(
        g.items[&item_id].common.extra.get("TicksFrozen"),
        Some(&composter_nbt::Tag::Int(5))
    );
    assert_eq!(
        g.vehicles[&boat_id].common.extra.get("TicksFrozen"),
        Some(&composter_nbt::Tag::Int(5))
    );

    // Burning item extinguishes and destroys powder snow when mob_griefing is true.
    g.set_game_rule(Rule::MobGriefing, RuleValue::Bool(true));
    g.items.get_mut(&item_id).unwrap().common.fire = 20;
    g.tick_freezing();
    assert_eq!(g.items[&item_id].common.fire, 0);
    assert_eq!(g.block_at(snow_pos), Some(BlockState::AIR));
}

#[test]
fn powder_snow_emits_fall_sounds_and_snowflake_particles() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g);
    snow_at_feet(&mut g);

    // Small fall sound (4 <= dist < 7) and big fall sound (dist >= 7).
    for (start_y, expected) in [(-55.0, "entity.player.small_fall"), (-51.0, "entity.player.big_fall")] {
        player_mut(&mut g, &c).position = Position { x: 40.5, y: start_y, z: 40.5 };
        player_mut(&mut g, &c).fall_distance = 0.0;
        c.drain();
        walk(&c, 40.5, -58.5, false);
        step(&mut g);
        walk(&c, 40.5, -60.0 + f64::from(0.9_f32), true);
        step(&mut g);
        let sounds: Vec<String> = c
            .drain()
            .into_iter()
            .filter_map(|u| match u {
                ViewUpdate::Sound { sound, .. } => Some(sound),
                _ => None,
            })
            .collect();
        assert!(
            sounds.iter().any(|s| s == expected),
            "expected {expected}, got {sounds:?}"
        );
    }

    // Moving inside powder snow emits minecraft:snowflake particles (1/2 chance per move).
    player_mut(&mut g, &c).position = Position { x: 40.2, y: -59.5, z: 40.5 };
    c.drain();
    let mut saw_snowflake = false;
    for step_i in 0..20 {
        let x = 40.2 + if step_i % 2 == 0 { 0.4 } else { 0.0 };
        walk(&c, x, -59.5, false);
        step(&mut g);
        if c.drain().iter().any(|u| {
            matches!(u, ViewUpdate::Particle { name, .. } if *name == "snowflake")
        }) {
            saw_snowflake = true;
            break;
        }
    }
    assert!(saw_snowflake, "expected snowflake particles while moving in powder snow");
}

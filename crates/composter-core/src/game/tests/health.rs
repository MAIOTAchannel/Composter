//! Tests for health, damage pipeline, armor reduction, invulnerability window, fall & void
//! damage, death, drops, respawn, dead-on-rejoin, and `CoreApi::{set_health, damage}`.

use super::*;
use crate::extension::DamageCause;
use crate::session::{
    CHEST_SLOT, EntityStatus, FEET_SLOT, HEAD_SLOT, LEGS_SLOT, MAX_FOOD, MAX_HEALTH,
};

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

fn move_to(c: &Client, y: f64, on_ground: bool) {
    c.send(ClientAction::Move {
        position: Some(Position { x: 0.5, y, z: 0.5 }),
        rotation: None,
        on_ground,
    });
}

fn fall_from(g: &mut Game, c: &mut Client, start_y: f64, end_y: f64) {
    api(g).teleport(
        c.uuid,
        Position {
            x: 0.5,
            y: start_y,
            z: 0.5,
        },
        Rotation {
            yaw: 0.0,
            pitch: 0.0,
        },
    );
    step(g);
    c.drain();
    // Descend in steps within the movement speed limit.
    let mut y = start_y;
    while y - end_y > 8.0 {
        y -= 8.0;
        move_to(c, y, false);
        step(g);
    }
    move_to(c, end_y, true);
    step(g);
}

#[test]
fn fall_damage_matches_vanilla_formula() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);

    // 3.0 blocks: safe, no damage.
    fall_from(&mut g, &mut c, -57.0, -60.0);
    assert_eq!(player(&g, &c).health, MAX_HEALTH);

    // 4.0 blocks: 1.0 damage.
    fall_from(&mut g, &mut c, -56.0, -60.0);
    assert_eq!(player(&g, &c).health, 19.0);

    // Wait out invulnerability window, then fall 10.0 blocks: 7.0 damage.
    for _ in 0..15 {
        step(&mut g);
    }
    api(&mut g).set_health(c.uuid, MAX_HEALTH);
    fall_from(&mut g, &mut c, -50.0, -60.0);
    assert_eq!(player(&g, &c).health, 13.0);

    // 23.0 blocks: 20.0 damage -> fatal.
    for _ in 0..15 {
        step(&mut g);
    }
    api(&mut g).set_health(c.uuid, MAX_HEALTH);
    fall_from(&mut g, &mut c, -37.0, -60.0);
    assert_eq!(player(&g, &c).health, 0.0);
    assert!(api(&mut g).player(c.uuid).unwrap().dead);
}

#[test]
fn fall_distance_resets_in_water_on_ladder_on_teleport_and_in_creative() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);

    // Place water at (0, -60, 0).
    let water = composter_data::blocks::default_state("minecraft:water").unwrap();
    assert!(api(&mut g).set_block(BlockPos::new(0, -60, 0), water));
    fall_from(&mut g, &mut c, -50.0, -60.0);
    assert_eq!(player(&g, &c).health, MAX_HEALTH, "water resets fall");

    // Replace with ladder.
    let ladder = composter_data::blocks::default_state("minecraft:ladder").unwrap();
    assert!(api(&mut g).set_block(BlockPos::new(0, -60, 0), ladder));
    fall_from(&mut g, &mut c, -50.0, -60.0);
    assert_eq!(player(&g, &c).health, MAX_HEALTH, "ladder resets fall");

    // Back to air; teleport mid-fall resets accumulated fall distance.
    assert!(api(&mut g).set_block(BlockPos::new(0, -60, 0), BlockState::AIR));
    api(&mut g).teleport(c.uuid, pos(0.5, -50.0, 0.5), rot());
    step(&mut g);
    move_to(&c, -57.0, false);
    step(&mut g);
    api(&mut g).teleport(c.uuid, pos(0.5, -58.0, 0.5), rot());
    step(&mut g);
    move_to(&c, -60.0, true);
    step(&mut g);
    assert_eq!(player(&g, &c).health, MAX_HEALTH, "teleport resets fall");

    // Creative and Spectator take no fall damage.
    for mode in [GameMode::Creative, GameMode::Spectator] {
        api(&mut g).set_game_mode(c.uuid, mode);
        fall_from(&mut g, &mut c, -40.0, -60.0);
        assert_eq!(player(&g, &c).health, MAX_HEALTH, "{mode:?} immune to fall");
    }
}

#[test]
fn upward_movement_resets_a_previous_fall_before_landing() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    api(&mut g).teleport(c.uuid, pos(0.5, -50.0, 0.5), rot());
    step(&mut g);
    move_to(&c, -55.0, false);
    step(&mut g);
    assert_eq!(player(&g, &c).fall_distance, 5.0);
    move_to(&c, -54.0, false);
    step(&mut g);
    assert_eq!(player(&g, &c).fall_distance, 0.0);
    move_to(&c, -57.0, true);
    step(&mut g);
    assert_eq!(player(&g, &c).health, MAX_HEALTH);
}

#[test]
fn creative_falling_tracks_distance_but_does_not_cause_fall_damage() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    api(&mut g).set_game_mode(c.uuid, GameMode::Creative);
    api(&mut g).teleport(c.uuid, pos(0.5, -50.0, 0.5), rot());
    step(&mut g);
    move_to(&c, -55.0, false);
    step(&mut g);
    assert_eq!(player(&g, &c).fall_distance, 5.0);
    move_to(&c, -60.0, true);
    step(&mut g);
    assert_eq!(player(&g, &c).fall_distance, 0.0);
    assert_eq!(player(&g, &c).health, MAX_HEALTH);
}

#[test]
fn levitation_resets_fall_distance() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    api(&mut g).teleport(c.uuid, pos(0.5, -50.0, 0.5), rot());
    step(&mut g);
    move_to(&c, -55.0, false);
    step(&mut g);
    let i = index_of(&g, &c);
    assert_eq!(g.players[i].fall_distance, 5.0);
    g.players[i].effects.push(composter_world::EffectInstance::new(
        crate::game::effects::ids::LEVITATION,
        100,
        0,
    ));
    move_to(&c, -56.0, false);
    step(&mut g);
    assert_eq!(g.players[i].fall_distance, 0.0);
}

#[test]
fn drowning_depletes_air_bypasses_armor_and_resets_on_respawn() {
    let (mut g, _) = scripted(|_, event| {
        if let Event::PlayerDamage {
            cause: DamageCause::Drowning,
            amount,
            ..
        } = event
        {
            assert_eq!(*amount, 2.0, "drowning bypasses armor");
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    let water = composter_data::blocks::default_state("minecraft:water").unwrap();
    assert!(api(&mut g).set_slot(
        c.uuid,
        Slot::Inventory(CHEST_SLOT),
        some_stack("minecraft:diamond_chestplate", 1),
    ));
    api(&mut g).set_food(c.uuid, 17, 0.0);
    assert!(api(&mut g).set_block(BlockPos::new(0, -59, 0), water));
    assert!(api(&mut g).teleport(c.uuid, pos(0.5, -60.0, 0.5), rot()));

    for _ in 0..319 {
        step(&mut g);
        c.drain();
    }
    assert_eq!(player(&g, &c).air_supply, -19);
    assert_eq!(player(&g, &c).health, MAX_HEALTH);
    step(&mut g);
    assert_eq!(player(&g, &c).health, 18.0);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::AirSupply {
            ticks: 0,
            max_ticks: 300
        }
    )));

    assert!(api(&mut g).set_health(c.uuid, 2.0));
    for _ in 0..19 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).health, 2.0);
    step(&mut g);
    assert!(c.drain().iter().any(|u| matches!(
        u, ViewUpdate::Died { message } if message == "alice drowned"
    )));

    assert!(api(&mut g).set_block(BlockPos::new(0, -59, 0), BlockState::AIR));
    c.send(ClientAction::Respawn);
    step(&mut g);
    assert_eq!(player(&g, &c).air_supply, 300);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::AirSupply {
            ticks: 300,
            max_ticks: 300
        }
    )));
}

#[test]
fn air_uses_fluid_height_and_recovers_in_breathable_conditions() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);
    let eye_block = BlockPos::new(0, -59, 0);
    let block = |name| composter_data::blocks::default_state(name).unwrap();
    let water = block("minecraft:water");
    assert!(api(&mut g).teleport(c.uuid, pos(0.5, -60.0, 0.5), rot()));

    // Water at the feet and shallow flowing water below the eyes are breathable.
    assert!(api(&mut g).set_block(BlockPos::new(0, -60, 0), water));
    let shallow_water =
        composter_data::blocks::state_from_properties("minecraft:water", &[("level", "7")]).unwrap();
    assert!(api(&mut g).set_block(eye_block, shallow_water));
    step(&mut g);
    assert_eq!(player(&g, &c).air_supply, 300);

    assert!(api(&mut g).set_block(eye_block, water));
    for _ in 0..8 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).air_supply, 292);
    c.drain();
    assert!(api(&mut g).set_block(eye_block, block("minecraft:bubble_column")));
    step(&mut g);
    assert_eq!(player(&g, &c).air_supply, 296);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::AirSupply {
            ticks: 296,
            max_ticks: 300
        }
    )));

    assert!(api(&mut g).set_block(eye_block, water));
    for mode in [GameMode::Creative, GameMode::Spectator] {
        assert!(api(&mut g).set_game_mode(c.uuid, mode));
        step(&mut g);
        assert_eq!(player(&g, &c).air_supply, 300);
        assert!(!c.drain().iter().any(|u| matches!(
            u, ViewUpdate::AirSupply { ticks, .. } if *ticks < 300
        )));
    }
}

#[test]
fn void_damage_hurts_below_world_including_creative_and_spectator() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);

    for mode in [GameMode::Survival, GameMode::Creative, GameMode::Spectator] {
        api(&mut g).set_game_mode(c.uuid, mode);
        api(&mut g).set_food(c.uuid, 17, 0.0);
        api(&mut g).set_health(c.uuid, MAX_HEALTH);
        // Wait out any previous invuln window.
        for _ in 0..20 {
            step(&mut g);
        }
        // Y = -128.0 is not below -128.0; Y = -129.0 triggers void damage (4.0 every 10 ticks).
        api(&mut g).teleport(c.uuid, pos(0.5, -129.0, 0.5), rot());
        step(&mut g);
        assert_eq!(
            player(&g, &c).health,
            16.0,
            "{mode:?} takes 4.0 void damage immediately"
        );
        // Next 9 ticks are within invuln window (> 10).
        for _ in 0..9 {
            step(&mut g);
        }
        assert_eq!(player(&g, &c).health, 16.0, "invuln paces void damage");
        // 10th tick after first hit: invuln reaches 10 -> second hit applies.
        step(&mut g);
        assert_eq!(
            player(&g, &c).health,
            12.0,
            "second void hit after 10 ticks"
        );

        // Move back up before next mode.
        api(&mut g).teleport(c.uuid, pos(0.5, -60.0, 0.5), rot());
        c.drain();
    }
}

#[test]
fn armor_reduction_matches_hand_computed_vanilla_formula() {
    let mut g = game(4, 2);
    let mut victim = loaded(&mut g, "victim", 2);
    let attacker = loaded(&mut g, "attacker", 2);
    step(&mut g);
    victim.drain();

    // Equip full diamond armor: armor = 3+8+6+3 = 20, toughness = 2*4 = 8.
    api(&mut g).set_slot(
        victim.uuid,
        Slot::Inventory(HEAD_SLOT),
        some_stack("minecraft:diamond_helmet", 1),
    );
    api(&mut g).set_slot(
        victim.uuid,
        Slot::Inventory(CHEST_SLOT),
        some_stack("minecraft:diamond_chestplate", 1),
    );
    api(&mut g).set_slot(
        victim.uuid,
        Slot::Inventory(LEGS_SLOT),
        some_stack("minecraft:diamond_leggings", 1),
    );
    api(&mut g).set_slot(
        victim.uuid,
        Slot::Inventory(FEET_SLOT),
        some_stack("minecraft:diamond_boots", 1),
    );
    // Give attacker a diamond sword (base 1 + 6 = 7 damage).
    api(&mut g).set_slot(
        attacker.uuid,
        Slot::Inventory(0),
        some_stack("minecraft:diamond_sword", 1),
    );
    // Let attack cooldown fully recharge.
    for _ in 0..20 {
        step(&mut g);
    }

    // Hand computation:
    // toughness = 2 + 8/4 = 4.0
    // effective = clamp(20 - 7/4, 4, 20) = 18.25
    // after = 7 * (1 - 18.25/25) = 7 * 0.27 = 1.89
    let victim_id = player(&g, &victim).entity_id;
    attacker.send(ClientAction::Attack { target: victim_id });
    step(&mut g);
    let expected = MAX_HEALTH - 1.89;
    assert!(
        (player(&g, &victim).health - expected).abs() < 1e-4,
        "got {}, expected {expected}",
        player(&g, &victim).health
    );

    // Fall damage bypasses armor (vanilla #minecraft:bypasses_armor).
    for _ in 0..15 {
        step(&mut g);
    }
    api(&mut g).set_health(victim.uuid, MAX_HEALTH);
    fall_from(&mut g, &mut victim, -53.0, -60.0); // 7 blocks -> 4.0 fall damage
    assert_eq!(player(&g, &victim).health, 16.0);
}

#[test]
fn invulnerability_window_blocks_equal_and_allows_higher_difference() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);
    let mut obs = loaded(&mut g, "bob", 2);
    api(&mut g).set_food(c.uuid, 17, 0.0);
    step(&mut g);
    c.drain();
    obs.drain();

    let idx = index_of(&g, &c);
    assert!(g.damage_player(idx, DamageCause::Fall, 4.0));
    assert_eq!(player(&g, &c).health, 16.0);

    // Both player and observer received EntityStatus::Hurt.
    let id = player(&g, &c).entity_id;
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::EntityStatus {
            entity_id,
            status: EntityStatus::Hurt
        } if *entity_id == id
    )));
    assert!(obs.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::EntityStatus {
            entity_id,
            status: EntityStatus::Hurt
        } if *entity_id == id
    )));

    // Equal or lower damage within the 10-tick window is blocked.
    assert!(!g.damage_player(idx, DamageCause::Fall, 4.0));
    assert!(!g.damage_player(idx, DamageCause::Fall, 2.0));
    assert_eq!(player(&g, &c).health, 16.0);

    // Higher damage deals only the difference (6.0 - 4.0 = 2.0) and does NOT re-send Hurt.
    assert!(g.damage_player(idx, DamageCause::Fall, 6.0));
    assert_eq!(player(&g, &c).health, 14.0);
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::EntityStatus { .. })),
        "partial invuln hit does not re-send Hurt"
    );

    // After 10 ticks, window expires and full damage applies again.
    for _ in 0..10 {
        step(&mut g);
    }
    assert!(g.damage_player(idx, DamageCause::Fall, 3.0));
    assert_eq!(player(&g, &c).health, 11.0);
}

#[test]
fn death_drops_inventory_cursor_grid_and_closes_open_window() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = loaded(&mut g, "alice", 2);
    let mut obs = loaded(&mut g, "bob", 2);
    step(&mut g);

    // Put items in inventory, open a window, put item on cursor and in 2x2/3x3 craft grid.
    api(&mut g).set_slot(
        c.uuid,
        Slot::Inventory(0),
        some_stack("minecraft:diamond", 2),
    );
    let cid = api(&mut g).create_container(3, "Stash").unwrap();
    assert!(api(&mut g).open_container(c.uuid, cid));
    api(&mut g).set_slot(c.uuid, Slot::Cursor, some_stack("minecraft:gold_ingot", 1));
    step(&mut g);
    c.drain();
    obs.drain();
    log.lock().unwrap().clear();

    // Kill via lethal fall damage.
    let idx = index_of(&g, &c);
    assert!(g.damage_player(idx, DamageCause::Fall, 20.0));
    step(&mut g);

    assert!(api(&mut g).player(c.uuid).unwrap().dead);
    assert_eq!(api(&mut g).open_container_of(c.uuid), None);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), None);
    assert_eq!(slot_of(&g, &c, Slot::Cursor), None);

    // Dropped items exist in the world.
    let entities = api(&mut g).entities();
    assert_eq!(entities.len(), 2, "inventory + cursor items dropped");

    // Victim received CloseContainer, Health(0) before Died, and broadcast death message.
    let updates = c.drain();
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::CloseContainer))
    );
    let health_pos = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::Health { health, .. } if *health == 0.0))
        .expect("Health(0) sent");
    let died_pos = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::Died { .. }))
        .expect("Died sent");
    assert!(health_pos < died_pos, "Health(0) precedes Died");

    // Observer received EntityStatus::Death.
    let id = player(&g, &c).entity_id;
    assert!(obs.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::EntityStatus {
            entity_id,
            status: EntityStatus::Death
        } if *entity_id == id
    )));

    // Events included ContainerClose and PlayerDeath.
    let events = log.lock().unwrap();
    assert!(events.iter().any(|e| e == "container_close"));
    assert!(events.iter().any(|e| e == "death"));
}

#[test]
fn death_with_keep_inventory_retains_items() {
    let (mut g, _) = scripted(|_, e| {
        if let Event::PlayerDeath {
            keep_inventory,
            message,
            ..
        } = e
        {
            *keep_inventory = true;
            *message = None;
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    api(&mut g).set_slot(
        c.uuid,
        Slot::Inventory(0),
        some_stack("minecraft:diamond", 5),
    );
    step(&mut g);
    c.drain();

    let idx = index_of(&g, &c);
    g.damage_player(idx, DamageCause::Kill, f32::MAX);
    step(&mut g);

    assert!(api(&mut g).player(c.uuid).unwrap().dead);
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:diamond", 5)
    );
    assert!(api(&mut g).entities().is_empty(), "no items dropped");
    let updates = c.drain();
    assert!(
        !updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::SystemMessage(_))),
        "suppressed death message is not broadcast"
    );
}

#[test]
fn dead_player_cannot_move_act_or_pickup_but_can_chat_and_respawn() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);
    let mut obs = loaded(&mut g, "bob", 2);
    api(&mut g).set_food(c.uuid, 17, 0.0);
    step(&mut g);

    let idx = index_of(&g, &c);
    g.damage_player(idx, DamageCause::Kill, f32::MAX);
    step(&mut g);
    c.drain();
    obs.drain();

    // Spawn an item right on the dead player: must not be picked up.
    let drop_pos = player(&g, &c).position;
    api(&mut g).spawn_item(
        drop_pos,
        some_stack("minecraft:stone", 1).unwrap(),
        Velocity::default(),
    );
    for _ in 0..15 {
        step(&mut g);
    }
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), None);

    // Movement and attacks are ignored while dead.
    let dead_pos = player(&g, &c).position;
    c.mv(dead_pos.x + 2.0);
    c.send(ClientAction::Attack {
        target: player(&g, &obs).entity_id,
    });
    c.send(ClientAction::Chat("still chatting".into()));
    step(&mut g);

    assert_eq!(player(&g, &c).position, dead_pos);
    assert_eq!(player(&g, &obs).health, MAX_HEALTH);
    assert!(
        obs.drain()
            .iter()
            .any(|u| is_message(u, "<alice> still chatting"))
    );

    // Respawn brings player back at spawn with full health/food; observer sees Despawn + Spawn.
    c.drain();
    c.send(ClientAction::Respawn);
    // Spamming a second Respawn in the same tick is ignored.
    c.send(ClientAction::Respawn);
    step(&mut g);

    let snap = api(&mut g).player(c.uuid).unwrap();
    assert!(!snap.dead);
    assert_eq!(snap.health, MAX_HEALTH);
    assert_eq!(snap.food, MAX_FOOD);
    let c_updates = c.drain();
    assert_eq!(
        c_updates
            .iter()
            .filter(|u| matches!(u, ViewUpdate::Respawn { .. }))
            .count(),
        1,
        "respawn spam sends only one Respawn"
    );
    let id = player(&g, &c).entity_id;
    let o_updates = obs.drain();
    let despawn_pos = o_updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::EntityDespawn(ids) if ids.contains(&id)))
        .expect("observer despawned dead player");
    let spawn_pos = o_updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::EntitySpawn(s) if s.entity_id == id))
        .expect("observer respawned live player");
    assert!(despawn_pos < spawn_pos);

    // Respawn while alive is ignored.
    c.send(ClientAction::Respawn);
    step(&mut g);
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Respawn { .. }))
    );
}

#[test]
fn respawn_event_can_override_position_and_recenters_view() {
    let target = pos(64.5, -60.0, 64.5);
    let (mut g, _) = scripted(move |_, e| {
        if let Event::PlayerRespawn { position, .. } = e {
            *position = target;
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    let idx = index_of(&g, &c);
    g.damage_player(idx, DamageCause::Kill, f32::MAX);
    step(&mut g);
    c.drain();

    c.send(ClientAction::Respawn);
    settle(&mut g);
    assert_eq!(player(&g, &c).position, target);
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(
        u,
        ViewUpdate::Respawn { position, .. } if *position == target
    )));
    assert!(updates.iter().any(|u| matches!(
        u,
        ViewUpdate::CenterChunk(ch) if *ch == target.chunk()
    )));
}

#[test]
fn dead_player_stays_dead_across_rejoin() {
    let state = MemState::default();
    let mut g = game_with(
        config(4, 2),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state.clone()),
    );
    let uuid = fresh_uuid();
    let c = loaded_as(&mut g, "alice", uuid, 2);
    let idx = index_of(&g, &c);
    g.damage_player(idx, DamageCause::Kill, f32::MAX);
    step(&mut g);
    assert!(api(&mut g).player(uuid).unwrap().dead);

    // Disconnect while dead.
    c.send(ClientAction::Disconnected);
    step(&mut g);
    assert!(g.chunks.wait_idle());

    // Rejoin: receives Health(0) then Died, and snapshot.dead is true.
    let mut c2 = join_as(&mut g, "alice", uuid, 2);
    let updates = c2.drain();
    let h_pos = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::Health { health, .. } if *health == 0.0))
        .expect("Health(0) on rejoin");
    let d_pos = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::Died { .. }))
        .expect("Died on rejoin");
    assert!(h_pos < d_pos);
    assert!(api(&mut g).player(uuid).unwrap().dead);
}

#[test]
fn player_damage_event_can_cancel_modify_or_switch_game_mode() {
    // 1. Cancel damage.
    let (mut g, _) = scripted(|_, e| {
        if let Event::PlayerDamage { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    let c = loaded(&mut g, "alice", 2);
    let idx = index_of(&g, &c);
    assert!(!g.damage_player(idx, DamageCause::Fall, 5.0));
    assert_eq!(player(&g, &c).health, MAX_HEALTH);

    // 2. Modify amount.
    let (mut g, _) = scripted(|_, e| {
        if let Event::PlayerDamage { amount, .. } = e {
            *amount = 2.5;
        }
    });
    let c = loaded(&mut g, "alice", 2);
    let idx = index_of(&g, &c);
    assert!(g.damage_player(idx, DamageCause::Fall, 10.0));
    assert_eq!(player(&g, &c).health, 17.5);

    // 3. Extension switches victim to Creative during PlayerDamage -> re-validation blocks it.
    let (mut g, _) = scripted(|api, e| {
        if let Event::PlayerDamage { player, .. } = e {
            api.set_game_mode(*player, GameMode::Creative);
        }
    });
    let c = loaded(&mut g, "alice", 2);
    let idx = index_of(&g, &c);
    assert!(!g.damage_player(idx, DamageCause::Fall, 5.0));
    assert_eq!(player(&g, &c).health, MAX_HEALTH);
}

#[test]
fn core_api_set_health_and_damage_fire_no_events_and_ignore_armor_and_invuln() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = loaded(&mut g, "alice", 2);
    api(&mut g).set_slot(
        c.uuid,
        Slot::Inventory(CHEST_SLOT),
        some_stack("minecraft:diamond_chestplate", 1),
    );
    step(&mut g);
    c.drain();
    log.lock().unwrap().clear();

    assert!(api(&mut g).set_health(c.uuid, 50.0));
    assert_eq!(player(&g, &c).health, MAX_HEALTH);

    // CoreApi::damage ignores armor and invulnerability window.
    assert!(api(&mut g).damage(c.uuid, 4.0));
    assert_eq!(player(&g, &c).health, 16.0);
    assert!(api(&mut g).damage(c.uuid, 4.0));
    assert_eq!(player(&g, &c).health, 12.0);

    // set_health(0.0) kills without firing events.
    assert!(api(&mut g).set_health(c.uuid, 0.0));
    assert!(api(&mut g).player(c.uuid).unwrap().dead);
    // The statistics the damage and the death count are announced as occurrences, nothing else.
    assert!(
        log.lock().unwrap().iter().all(|e| e == "stat_increment" || e == "game_event"),
        "CoreApi health/damage calls fire no events: {:?}",
        log.lock().unwrap()
    );
}

#[test]
fn respawn_in_same_chunk_resends_chunks_and_nearby_entities() {
    let mut g = game(4, 4);
    let mut alice = loaded(&mut g, "alice", 2);
    let mut bob = loaded(&mut g, "bob", 2);
    let bob_id = player(&g, &bob).entity_id;
    let item_id = api(&mut g)
        .spawn_item(
            pos(8.5, -60.0, 8.5),
            ItemStack::new(composter_data::items::id("minecraft:stone").unwrap(), 1),
            Velocity {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        )
        .expect("spawn item");
    step(&mut g);
    alice.drain();
    bob.drain();

    // Kill alice right at spawn (same chunk she will respawn in).
    assert!(api(&mut g).set_health(alice.uuid, 0.0));
    step(&mut g);
    alice.drain();

    alice.send(ClientAction::Respawn);
    step(&mut g);
    let updates = alice.drain();

    let respawn_idx = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::Respawn { .. }))
        .expect("Respawn update must be sent");
    let after = &updates[respawn_idx + 1..];

    let spawn_chunk = g.world.spawn.chunk();
    assert!(
        after
            .iter()
            .any(|u| matches!(u, ViewUpdate::CenterChunk(c) if *c == spawn_chunk)),
        "CenterChunk must be re-sent after Respawn"
    );
    assert!(
        after
            .iter()
            .any(|u| matches!(u, ViewUpdate::ChunkLoad(c) if c.pos == spawn_chunk)),
        "spawn ChunkLoad must be re-sent after same-chunk Respawn"
    );
    assert!(
        after
            .iter()
            .any(|u| matches!(u, ViewUpdate::EntitySpawn(s) if s.entity_id == bob_id)),
        "nearby player must be re-spawned after Respawn"
    );
    assert!(
        after
            .iter()
            .any(|u| matches!(u, ViewUpdate::EntitySpawn(s) if s.entity_id == item_id)),
        "nearby item entity must be re-spawned after Respawn"
    );
}

#[test]
fn flying_requires_permission_and_resets_fall_distance() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);
    c.send(ClientAction::SetFlying(true));
    step(&mut g);
    assert!(!player(&g, &c).flying);

    api(&mut g).teleport(c.uuid, pos(0.5, -50.0, 0.5), rot());
    step(&mut g);
    move_to(&c, -55.0, false);
    step(&mut g);
    api(&mut g).set_game_mode(c.uuid, GameMode::Creative);
    assert_eq!(player(&g, &c).fall_distance, 5.0);
    api(&mut g).teleport(c.uuid, pos(0.5, -50.0, 0.5), rot());
    step(&mut g);
    move_to(&c, -55.0, false);
    step(&mut g);
    assert_eq!(player(&g, &c).fall_distance, 5.0);
    c.send(ClientAction::SetFlying(true));
    step(&mut g);
    assert!(player(&g, &c).flying);
    assert_eq!(player(&g, &c).fall_distance, 0.0);
    move_to(&c, -58.0, false);
    step(&mut g);
    assert_eq!(player(&g, &c).fall_distance, 0.0);
    c.drain();
    api(&mut g).set_game_mode(c.uuid, GameMode::Spectator);
    api(&mut g).set_game_mode(c.uuid, GameMode::Creative);
    assert!(player(&g, &c).flying);
    assert!(c.drain().iter().any(|update| matches!(update, ViewUpdate::GameMode(GameMode::Creative, true))));
    api(&mut g).set_game_mode(c.uuid, GameMode::Survival);
    assert!(!player(&g, &c).flying);
}

#[test]
fn swim_eyes_remain_submerged_in_one_layer_until_standing() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    let upper = BlockPos::new(0, -59, 0);
    let feet = BlockPos::new(0, -60, 0);
    let water = composter_data::blocks::default_state("minecraft:water").unwrap();
    let air = composter_data::blocks::default_state("minecraft:air").unwrap();
    assert!(api(&mut g).teleport(c.uuid, pos(0.5, -60.0, 0.5), rot()));
    assert!(api(&mut g).set_block(feet, water));
    g.players[i].sprinting = true;
    step(&mut g);
    assert!(!g.players[i].swimming);
    assert_eq!(g.players[i].air_supply, 300);

    assert!(api(&mut g).set_block(upper, water));
    step(&mut g);
    assert!(g.players[i].swimming);
    assert!(api(&mut g).set_block(upper, air));
    g.players[i].air_supply = -19;
    step(&mut g);
    assert!(g.players[i].swimming);
    assert_eq!(g.players[i].health, 18.0);
    assert_eq!(g.players[i].air_supply, 0);

    g.players[i].sprinting = false;
    g.tick_swimming();
    step(&mut g);
    assert!(!g.players[i].swimming);
    assert_eq!(g.players[i].air_supply, 4);

    assert!(api(&mut g).set_game_mode(c.uuid, GameMode::Creative));
    assert!(api(&mut g).set_block(upper, water));
    g.players[i].sprinting = true;
    g.players[i].flying = true;
    g.tick_swimming();
    assert!(!g.players[i].swimming);
    g.players[i].flying = false;
    g.tick_swimming();
    assert!(g.players[i].swimming);
    g.players[i].flying = true;
    g.tick_swimming();
    assert!(!g.players[i].swimming);
}

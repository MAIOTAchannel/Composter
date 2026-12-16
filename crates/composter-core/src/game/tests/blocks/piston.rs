use super::*;

fn east(name: &str) -> BlockState {
    with(state(name), &[("facing", "east")])
}

fn assert_coordinate(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1.0e-7,
        "expected {expected}, got {actual}"
    );
}

/// A stroke publishes its moving-piston state immediately. The chunk also stores
/// the payload that will replace it after the two half-block movement steps.
fn moving_payload(g: &Game, pos: BlockPos) -> BlockState {
    assert_eq!(name_of(g, pos), "minecraft:moving_piston");
    g.chunks.block_at(pos).unwrap()
}

/// `api_set_block` followed by the block event phase of the tick, so a stroke the change
/// causes is visible at once (vanilla runs it in `ServerLevel.runBlockEvents`).
fn api(g: &mut Game, pos: BlockPos, state: BlockState) {
    g.api_set_block(pos, state);
    g.run_piston_events();
}

fn finish_stroke(g: &mut Game) {
    for _ in 0..3 {
        step(g);
    }
}

#[test]
fn piston_player_placement_lever_observers_and_sticky_retraction_after_anvil_restart() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("composter-piston-{}-{nonce}", std::process::id()));
    let new_game = || {
        game_with(
            config(4, 4),
            Arc::new(FlatGenerator),
            Box::new(composter_anvil::AnvilStorage::open(&dir).unwrap()),
            Box::new(NullStateStorage),
        )
    };
    let base = ABOVE;
    let front = Face::East.offset(base);
    let end = Face::East.offset(front);
    let switch = Face::South.offset(base);
    {
        let mut g = new_game();
        let alice = loaded(&mut g, "alice", 2);
        let mut bob = loaded(&mut g, "bob", 2);
        set_mode(&mut g, &alice, GameMode::Creative);
        looking(&mut g, &alice, 90.0);
        hold(&mut g, &alice, "minecraft:sticky_piston");
        use_on(&alice, GROUND, Face::Up);
        step(&mut g);
        assert_eq!(g.block_at(base), Some(east("minecraft:sticky_piston")));
        hold(&mut g, &alice, "minecraft:lever");
        use_on(&alice, Face::Down.offset(switch), Face::Up);
        step(&mut g);
        api(&mut g, front, stone());
        at(
            &mut g,
            &bob,
            f64::from(end.x) + 0.5,
            f64::from(end.y),
            f64::from(end.z) + 0.5,
        );
        bob.drain();
        use_on(&alice, switch, Face::Up);
        step(&mut g);
        assert_eq!(moving_payload(&g, end), stone());
        let head = moving_payload(&g, front);
        assert_eq!(blocks::name(head), Some("minecraft:piston_head"));
        assert!(has(head, "type", "sticky") && has(head, "facing", "east"));
        assert!(has(g.block_at(base).unwrap(), "extended", "true"));
        let updates = bob.drain();
        assert!(block_changes(&updates).contains(&(front, head)));
        assert!(sounds(&updates).contains(&"minecraft:block.piston.extend".to_owned()));
        assert!(
            teleports(&updates)
                .iter()
                .any(|p| (p.x - (f64::from(end.x) + 0.81)).abs() < 1.0e-6)
        );
        assert_coordinate(player_mut(&mut g, &bob).position.x, f64::from(end.x) + 0.81);
        step(&mut g);
        assert_coordinate(player_mut(&mut g, &bob).position.x, f64::from(end.x) + 1.31);
        g.shutdown("restart");
    }
    {
        let mut g = new_game();
        let alice = loaded(&mut g, "alice", 2);
        assert_eq!(moving_payload(&g, end), stone());
        assert!(has(g.block_at(base).unwrap(), "extended", "true"));
        for _ in 0..3 {
            step(&mut g);
        }
        assert_eq!(g.block_at(end), Some(stone()));
        use_on(&alice, switch, Face::Up);
        step(&mut g);
        assert_eq!(moving_payload(&g, base), east("minecraft:sticky_piston"));
        assert_eq!(moving_payload(&g, front), stone());
        finish_stroke(&mut g);
        assert_eq!(g.block_at(front), Some(stone()));
        assert!(is_air(&g, end));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn piston_push_limit_block_entities_slime_and_honey_are_atomic() {
    let (mut g, _a) = world(GameMode::Creative);
    let base = BlockPos::new(1, -57, 3);
    let line = |i| BlockPos::new(base.x + i, base.y, base.z);
    let source = Face::Down.offset(base);
    api(&mut g, base, east("minecraft:piston"));
    for i in 1..=13 {
        g.set_block(line(i), stone());
    }
    let power = state("minecraft:redstone_block");
    api(&mut g, source, power);
    assert_eq!(g.block_at(base), Some(east("minecraft:piston")));
    assert!(is_air(&g, line(14)));
    api(&mut g, source, BlockState::AIR);
    g.set_block(line(13), BlockState::AIR);
    api(&mut g, source, power);
    assert_eq!(moving_payload(&g, line(13)), stone());
    assert_eq!(
        blocks::name(moving_payload(&g, line(1))),
        Some("minecraft:piston_head")
    );
    api(&mut g, source, BlockState::AIR);
    assert!(is_air(&g, line(1)));
    assert_eq!(moving_payload(&g, line(2)), stone());
    // Finish the retraction before reusing this piston for the independent branch layout.
    for _ in 0..3 {
        step(&mut g);
    }
    for i in 1..=13 {
        g.set_block(line(i), BlockState::AIR);
    }
    let branch = Face::North.offset(line(1));
    let honey = Face::South.offset(line(1));
    g.set_block(line(1), state("minecraft:slime_block"));
    g.set_block(branch, stone());
    g.set_block(honey, state("minecraft:honey_block"));
    let blocker = Face::East.offset(branch);
    g.set_block(blocker, state("minecraft:chest"));
    api(&mut g, source, power);
    assert_eq!(name_of(&g, line(1)), "minecraft:slime_block");
    assert_eq!(name_of(&g, blocker), "minecraft:chest");
    api(&mut g, blocker, BlockState::AIR);
    api(&mut g, source, BlockState::AIR);
    api(&mut g, source, power);
    assert_eq!(
        blocks::name(moving_payload(&g, line(2))),
        Some("minecraft:slime_block")
    );
    finish_stroke(&mut g);
    assert_eq!(g.block_at(blocker), Some(stone()));
    assert!(is_air(&g, branch));
    assert_eq!(name_of(&g, honey), "minecraft:honey_block");
    assert!(is_air(&g, Face::East.offset(honey)));
    api(&mut g, line(1), BlockState::AIR);
    assert!(is_air(&g, base));
}

#[test]
fn piston_short_pulse_leaves_one_block_and_popped_attachment_drops_once() {
    let (mut g, _a) = world(GameMode::Creative);
    let base = ABOVE;
    let source = Face::West.offset(base);
    let front = Face::East.offset(base);
    let end = Face::East.offset(front);
    api(&mut g, base, east("minecraft:sticky_piston"));
    api(&mut g, front, stone());
    api(&mut g, end, state("minecraft:redstone_wire"));
    api(&mut g, source, state("minecraft:redstone_block"));
    assert_eq!(dropped_of(&g, "minecraft:redstone"), 1);
    api(&mut g, source, BlockState::AIR);
    assert!(is_air(&g, front));
    assert_eq!(g.block_at(end), Some(stone()));
    assert_eq!(moving_payload(&g, base), east("minecraft:sticky_piston"));
    finish_stroke(&mut g);
    assert_eq!(g.block_at(base), Some(east("minecraft:sticky_piston")));
    assert_eq!(dropped_of(&g, "minecraft:redstone"), 1);
}

#[test]
fn sticky_piston_drops_payload_until_the_moving_cell_finishes() {
    for held in 0..=3 {
        let (mut g, _a) = world(GameMode::Creative);
        let base = ABOVE;
        let power = Face::West.offset(base);
        let front = Face::East.offset(base);
        let dest = Face::East.offset(front);
        api(&mut g, base, east("minecraft:sticky_piston"));
        api(&mut g, front, stone());
        api(&mut g, power, state("minecraft:redstone_block"));
        for _ in 0..held {
            step(&mut g);
        }
        api(&mut g, power, BlockState::AIR);
        for _ in 0..4 {
            step(&mut g);
        }
        let pulled = held == 3;
        assert_eq!(
            g.block_at(front) == Some(stone()),
            pulled,
            "power held for {held} ticks"
        );
        assert_eq!(g.block_at(dest) == Some(stone()), !pulled);
    }
}

#[test]
fn piston_must_wait_for_a_perpendicular_moving_payload_to_settle() {
    let (mut g, _a) = world(GameMode::Creative);
    let base = BlockPos::new(6, -50, 6);
    let crossing = BlockPos::new(8, -50, 6);
    let other = Face::South.offset(crossing);
    api(&mut g, base, east("minecraft:piston"));
    api(&mut g, Face::East.offset(base), stone());
    let north = with(state("minecraft:piston"), &[("facing", "north")]);
    api(&mut g, other, north);
    api(&mut g, Face::West.offset(base), state("minecraft:redstone_block"));
    api(&mut g, Face::South.offset(other), state("minecraft:redstone_block"));
    for _ in 0..2 {
        assert_eq!(g.block_at(other), Some(north));
        assert_eq!(moving_payload(&g, crossing), stone());
        assert!(is_air(&g, Face::North.offset(crossing)));
        step(&mut g);
    }
    for _ in 0..4 {
        step(&mut g);
    }
    assert_eq!(name_of(&g, crossing), "minecraft:piston_head");
    assert_eq!(g.block_at(Face::North.offset(crossing)), Some(stone()));
}

#[test]
fn piston_keeps_packed_shulker_contents_and_pops_an_empty_box() {
    let (mut g, _a) = world(GameMode::Creative);
    let pos = Face::East.offset(ABOVE);
    let source = Face::West.offset(ABOVE);
    api(&mut g, ABOVE, east("minecraft:piston"));
    api(&mut g, pos, state("minecraft:shulker_box"));
    g.chunks
        .edit(pos.chunk())
        .unwrap()
        .set_block_entity(pos, Some(composter_world::BlockEntity::Opaque));
    api(&mut g, source, state("minecraft:redstone_block"));
    assert_eq!(name_of(&g, pos), "minecraft:shulker_box");
    assert_eq!(g.block_at(ABOVE), Some(east("minecraft:piston")));
    assert_eq!(
        g.chunks.get(pos.chunk()).unwrap().block_entity(pos),
        Some(&composter_world::BlockEntity::Opaque)
    );
    api(&mut g, source, BlockState::AIR);
    g.chunks
        .edit(pos.chunk())
        .unwrap()
        .set_block_entity(pos, None);
    api(&mut g, source, state("minecraft:redstone_block"));
    assert_eq!(
        blocks::name(moving_payload(&g, pos)),
        Some("minecraft:piston_head")
    );
    finish_stroke(&mut g);
    assert_eq!(name_of(&g, pos), "minecraft:piston_head");
}

#[test]
fn piston_retries_a_blocked_stroke_when_its_distant_destination_loads() {
    let (mut g, _a) = world(GameMode::Creative);
    let at = |x| BlockPos::new(x, -53, 5);
    let base = at(39);
    let destination = at(48);
    assert!(g.block_at(destination).is_none());
    api(&mut g, base, east("minecraft:piston"));
    for x in 40..48 {
        g.set_block(at(x), stone());
    }
    api(&mut g, Face::Down.offset(base), state("minecraft:redstone_block"));
    assert_eq!(g.block_at(base), Some(east("minecraft:piston")));
    assert!(
        g.block_at(destination).is_none(),
        "the stroke must not load terrain"
    );
    assert!(g.chunks.ensure(destination.chunk()));
    g.chunks.acquire(destination.chunk());
    circuit_ticks(&mut g, 150);
    assert!(has(g.block_at(base).unwrap(), "extended", "true"));
    assert_eq!(moving_payload(&g, destination), stone());
    finish_stroke(&mut g);
    assert_eq!(g.block_at(destination), Some(stone()));
    assert_eq!(name_of(&g, at(40)), "minecraft:piston_head");
    g.chunks.release(destination.chunk());
}

#[test]
fn piston_payload_pushes_a_living_mob_on_both_half_steps() {
    let (mut g, _a) = world(GameMode::Creative);
    let base = BlockPos::new(5, -57, 5);
    api(&mut g, base, east("minecraft:piston"));
    g.set_block(Face::East.offset(base), stone());
    let position = Position {
        x: 7.5,
        y: -57.0,
        z: 5.5,
    };
    let pig = g
        .spawn_mob(composter_data::entities::id("minecraft:pig").unwrap(), position)
        .unwrap();
    api(&mut g, Face::Down.offset(base), state("minecraft:redstone_block"));
    g.tick_pistons();
    let first = g.mobs[&pig].position.x;
    assert!(first > position.x && first <= position.x + 0.51);
    g.tick_pistons();
    assert_coordinate(g.mobs[&pig].position.x, first + 0.5);
}

#[test]
fn piston_slime_sets_item_velocity_after_the_first_half_step() {
    let (mut g, _a) = world(GameMode::Creative);
    let base = BlockPos::new(6, -50, 6);
    let source = Face::West.offset(base);
    let front = Face::East.offset(base);
    let end = Face::East.offset(front);
    api(&mut g, base, east("minecraft:piston"));
    api(&mut g, front, state("minecraft:slime_block"));
    for x in end.x..=end.x + 3 {
        g.set_block(BlockPos::new(x, end.y - 1, end.z), stone());
    }
    let item = g
        .spawn_item_raw(
            Position {
                x: f64::from(end.x) + 0.25,
                y: f64::from(end.y),
                z: f64::from(end.z) + 0.5,
            },
            stack("minecraft:stone", 1),
            Velocity::default(),
            100,
        )
        .unwrap();
    api(&mut g, source, state("minecraft:redstone_block"));
    assert_coordinate(g.items[&item].position.x, 8.25);
    assert_coordinate(g.items[&item].velocity.x, 0.0);
    step(&mut g);
    assert_coordinate(g.items[&item].position.x, 8.635);
    assert_eq!(g.items[&item].velocity.x, 1.0);
    step(&mut g);
    assert_coordinate(g.items[&item].position.x, 9.635);
}

#[test]
fn piston_slime_impulse_on_soul_sand_uses_the_surface_speed_factor() {
    let (mut g, _a) = world(GameMode::Creative);
    let base = BlockPos::new(6, -50, 6);
    api(&mut g, base, east("minecraft:piston"));
    api(&mut g, Face::East.offset(base), state("minecraft:slime_block"));
    api(&mut g, BlockPos::new(8, -51, 6), state("minecraft:soul_sand"));
    let id = g
        .spawn_item_raw(
            Position {
                x: 8.25,
                y: -50.125,
                z: 6.5,
            },
            stack("minecraft:stone", 1),
            Velocity::default(),
            100,
        )
        .unwrap();
    api(&mut g, Face::West.offset(base), state("minecraft:redstone_block"));
    step(&mut g);
    assert_coordinate(g.items[&id].position.x, 8.635);
    assert_coordinate(g.items[&id].velocity.x, f64::from(0.4f32));
}

#[test]
fn piston_embedded_item_escapes_north_on_a_tie_and_retains_air_drag() {
    let (mut g, _a) = world(GameMode::Creative);
    let base = BlockPos::new(6, -50, 6);
    api(&mut g, base, east("minecraft:piston"));
    api(&mut g, Face::East.offset(base), stone());
    api(&mut g, Face::West.offset(base), state("minecraft:redstone_block"));
    let id = g
        .spawn_item_raw(
            Position {
                x: 7.5,
                y: -49.625,
                z: 6.5,
            },
            stack("minecraft:stone", 1),
            Velocity::default(),
            100,
        )
        .unwrap();
    g.tick_items();
    let item = &g.items[&id];
    assert!(item.no_physics);
    assert_coordinate(item.position.x, 7.5);
    let dz = item.position.z - 6.5;
    assert!((-0.301..=-0.099).contains(&dz));
    assert_coordinate(item.velocity.z, dz * f64::from(0.98f32));
}

#[test]
fn piston_honey_carries_a_standing_player_through_two_half_steps() {
    let (mut g, a) = world(GameMode::Creative);
    let base = BlockPos::new(6, -50, 6);
    let source = Face::West.offset(base);
    let front = Face::East.offset(base);
    api(&mut g, base, east("minecraft:sticky_piston"));
    api(&mut g, front, state("minecraft:honey_block"));
    at(
        &mut g,
        &a,
        f64::from(front.x) + 0.5,
        f64::from(front.y) + 0.9375,
        f64::from(front.z) + 0.5,
    );
    player_mut(&mut g, &a).on_ground = true;
    api(&mut g, source, state("minecraft:redstone_block"));
    assert_coordinate(player_mut(&mut g, &a).position.x, 7.5);
    for expected in [8.0, 8.5, 8.5] {
        step(&mut g);
        let player = player_mut(&mut g, &a);
        assert_coordinate(player.position.x, expected);
        assert_coordinate(player.position.y, -49.0625);
        assert_coordinate(player.position.z, 6.5);
    }
    api(&mut g, source, BlockState::AIR);
    assert_coordinate(player_mut(&mut g, &a).position.x, 8.5);
    for expected in [8.0, 7.5, 7.5] {
        step(&mut g);
        let player = player_mut(&mut g, &a);
        assert_coordinate(player.position.x, expected);
        assert_coordinate(player.position.y, -49.0625);
        assert_coordinate(player.position.z, 6.5);
    }
}

#[test]
fn piston_stone_pushes_players_in_two_half_steps_in_all_six_directions() {
    let base = BlockPos::new(6, -50, 6);
    for (face, facing, axis, start, expected) in [
        (Face::West, "west", 0, 4.5, [4.19, 3.69, 3.69]),
        (Face::East, "east", 0, 8.5, [8.81, 9.31, 9.31]),
        (Face::North, "north", 2, 4.5, [4.19, 3.69, 3.69]),
        (Face::South, "south", 2, 8.5, [8.81, 9.31, 9.31]),
        (Face::Up, "up", 1, -47.75, [-47.49, -46.99, -46.99]),
        (Face::Down, "down", 1, -53.05, [-53.31, -53.81, -53.81]),
    ] {
        let (mut g, a) = world(GameMode::Creative);
        let front = face.offset(base);
        api(&mut g, base, with(state("minecraft:piston"), &[("facing", facing)]));
        api(&mut g, front, stone());
        let mut coords = [6.5, -50.0, 6.5];
        coords[axis] = start;
        at(&mut g, &a, coords[0], coords[1], coords[2]);
        let power = if axis == 2 { Face::West } else { Face::North };
        api(&mut g, power.offset(base), state("minecraft:redstone_block"));
        for target in expected {
            step(&mut g);
            let p = player_mut(&mut g, &a).position;
            coords[axis] = target;
            assert_coordinate(p.x, coords[0]);
            assert_coordinate(p.y, coords[1]);
            assert_coordinate(p.z, coords[2]);
        }
    }
}

#[test]
fn piston_retracting_source_keeps_player_outside_the_base() {
    let (mut g, a) = world(GameMode::Creative);
    let base = BlockPos::new(6, -50, 6);
    let power = Face::West.offset(base);
    api(&mut g, base, east("minecraft:sticky_piston"));
    api(&mut g, Face::East.offset(base), stone());
    api(&mut g, power, state("minecraft:redstone_block"));
    for _ in 0..3 {
        step(&mut g);
    }
    at(&mut g, &a, 7.6, -50.0, 6.15);
    api(&mut g, power, BlockState::AIR);
    // Measured from a ServerPlayer beside the retracting head in Java 26.3.
    for x in [7.189999988079, 7.300000011921, 7.300000011921] {
        step(&mut g);
        let pos = player_mut(&mut g, &a).position;
        assert_coordinate(pos.x, x);
        assert_coordinate(pos.y, -50.0);
        assert_coordinate(pos.z, 6.15);
    }
}

#[test]
fn piston_cannot_push_a_player_through_a_wall() {
    let (mut g, a) = world(GameMode::Creative);
    let base = BlockPos::new(6, -50, 6);
    api(&mut g, base, east("minecraft:piston"));
    api(&mut g, Face::East.offset(base), stone());
    api(&mut g, BlockPos::new(9, -50, 6), stone());
    at(&mut g, &a, 8.5, -50.0, 6.5);
    api(&mut g, Face::West.offset(base), state("minecraft:redstone_block"));
    assert_coordinate(player_mut(&mut g, &a).position.x, 8.5);
    for _ in 0..3 {
        step(&mut g);
        let p = player_mut(&mut g, &a).position;
        assert_coordinate(p.x, 8.7);
        assert_coordinate(p.y, -50.0);
        assert_coordinate(p.z, 6.5);
    }
}

#[test]
fn piston_steps_a_grounded_player_onto_a_slab_with_headroom() {
    for (grounded, low_ceiling, expected) in [
        (true, false, [(8.81, -49.5), (9.31, -49.5)]),
        (true, true, [(8.7, -50.0), (8.7, -50.0)]),
        (false, false, [(8.7, -50.0), (8.7, -50.0)]),
    ] {
        let (mut g, a) = world(GameMode::Survival);
        let base = BlockPos::new(6, -50, 6);
        api(&mut g, base, east("minecraft:piston"));
        api(&mut g, Face::East.offset(base), stone());
        api(&mut g, 
            BlockPos::new(9, -50, 6),
            with(state("minecraft:stone_slab"), &[("type", "bottom")]),
        );
        if grounded {
            api(&mut g, BlockPos::new(8, -51, 6), stone());
        }
        if low_ceiling {
            api(&mut g, BlockPos::new(8, -48, 6), stone());
        }
        at(&mut g, &a, 8.5, -50.0, 6.5);
        player_mut(&mut g, &a).on_ground = grounded;
        api(&mut g, Face::West.offset(base), state("minecraft:redstone_block"));
        for (x, y) in expected {
            step(&mut g);
            let p = player_mut(&mut g, &a).position;
            assert_coordinate(p.x, x);
            assert_coordinate(p.y, y);
            assert_coordinate(p.z, 6.5);
        }
    }
}

#[test]
fn piston_strokes_share_the_same_tick_displacement_limit() {
    let (mut g, a) = world(GameMode::Creative);
    let lower = BlockPos::new(6, -50, 6);
    let upper = BlockPos::new(7, -49, 6);
    for base in [lower, upper] {
        api(&mut g, base, east("minecraft:piston"));
        api(&mut g, Face::East.offset(base), stone());
    }
    at(&mut g, &a, 8.4, -50.0, 6.5);
    for base in [lower, upper] {
        api(&mut g, Face::West.offset(base), state("minecraft:redstone_block"));
    }
    // Both strokes push east in each tick, with a shared 0.51-block budget for the player.
    assert_coordinate(player_mut(&mut g, &a).position.x, 8.4);
    for expected in [8.91, 9.42, 9.42] {
        step(&mut g);
        let p = player_mut(&mut g, &a).position;
        assert_coordinate(p.x, expected);
        assert_coordinate(p.y, -50.0);
        assert_coordinate(p.z, 6.5);
    }
}

#[test]
fn piston_moving_block_collides_at_its_current_position() {
    let (mut g, _a) = world(GameMode::Creative);
    let base = BlockPos::new(6, -50, 6);
    let front = Face::East.offset(base);
    let dest = Face::East.offset(front);
    api(&mut g, base, east("minecraft:piston"));
    api(&mut g, front, stone());
    let spawn = |g: &mut Game, x| {
        g.spawn_item_raw(
            Position {
                x,
                y: -48.99,
                z: 6.5,
            },
            stack("minecraft:stone", 64),
            Velocity::default(),
            100,
        )
        .unwrap()
    };
    api(&mut g, Face::West.offset(base), state("minecraft:redstone_block"));
    assert_eq!(moving_payload(&g, dest), stone());
    // Sample an item above the cargo and one outside its shape at each progress value.
    for (supported_x, unsupported_x) in [(7.5, 8.8), (8.3, 7.1), (8.8, 7.6)] {
        let supported = spawn(&mut g, supported_x);
        let unsupported = spawn(&mut g, unsupported_x);
        step(&mut g);
        assert_coordinate(g.items[&supported].position.y, -49.0);
        assert_coordinate(g.items[&unsupported].position.y, -49.03);
    }
}

#[test]
fn piston_moving_block_blocks_player_movement_at_its_current_position() {
    let (mut g, a, b) = pair(GameMode::Survival);
    let base = BlockPos::new(6, -50, 6);
    api(&mut g, base, east("minecraft:piston"));
    api(&mut g, Face::East.offset(base), stone());
    api(&mut g, Face::West.offset(base), state("minecraft:redstone_block"));
    at(&mut g, &a, 7.5, -50.0, 7.5);
    at(&mut g, &b, 8.9, -50.0, 7.5);
    for (player, x) in [(&a, 7.5), (&b, 8.9)] {
        player.send(ClientAction::Move {
            position: Some(Position {
                x,
                y: -50.0,
                z: 6.5,
            }),
            rotation: None,
            on_ground: true,
        });
    }
    step(&mut g);
    assert_coordinate(player_mut(&mut g, &a).position.z, 7.5);
    assert_coordinate(player_mut(&mut g, &b).position.z, 6.5);
}

#[test]
fn piston_faces_and_height_limits_and_java_quasi_connectivity() {
    let (mut g, _a) = world(GameMode::Creative);
    let base = BlockPos::new(8, -45, 8);
    let power = state("minecraft:redstone_block");
    for (face, name) in [
        (Face::North, "north"),
        (Face::South, "south"),
        (Face::West, "west"),
        (Face::East, "east"),
        (Face::Up, "up"),
        (Face::Down, "down"),
    ] {
        let unextended = with(state("minecraft:piston"), &[("facing", name)]);
        api(&mut g, base, unextended);
        let front = face.offset(base);
        api(&mut g, front, power);
        assert_eq!(
            g.block_at(base),
            Some(unextended),
            "weak power on front ({name})"
        );
        api(&mut g, front, stone());
        let qc = Face::East.offset(Face::Up.offset(base));
        // A block update next to the piston (vanilla's redstone block only updates its own
        // neighbours, so the diagonal power alone leaves the piston as it is).
        let side = match face {
            Face::North | Face::South => Face::West,
            _ => Face::North,
        }
        .offset(base);
        api(&mut g, qc, power);
        assert_eq!(g.block_at(base), Some(unextended), "budded ({name})");
        api(&mut g, side, stone());
        assert!(has(g.block_at(base).unwrap(), "extended", "true"));
        assert!(has(g.block_at(front).unwrap(), "facing", name));
        assert_eq!(moving_payload(&g, face.offset(front)), stone());
        api(&mut g, qc, BlockState::AIR);
        assert!(has(g.block_at(base).unwrap(), "extended", "true"));
        api(&mut g, side, BlockState::AIR);
        assert_eq!(moving_payload(&g, base), unextended);
        finish_stroke(&mut g);
        assert_eq!(g.block_at(base), Some(unextended));
        api(&mut g, face.offset(front), BlockState::AIR);
    }
    let top = BlockPos::new(8, composter_world::WORLD_MIN_Y + composter_world::WORLD_HEIGHT - 2, 8);
    let up = with(state("minecraft:piston"), &[("facing", "up")]);
    api(&mut g, top, up);
    api(&mut g, Face::Up.offset(top), stone());
    api(&mut g, Face::West.offset(top), power);
    assert_eq!(g.block_at(top), Some(up));
    assert_eq!(g.block_at(Face::Up.offset(top)), Some(stone()));
}

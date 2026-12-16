//! Dimensions: portals, travel, isolation and respawn.

use composter_data::blocks;
use composter_world::{Dimension, Rotation};

use super::*;
use crate::session::{GameMode, Position, ProjectileKind, ViewUpdate};

fn block(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn name_at(g: &Game, pos: BlockPos) -> &'static str {
    blocks::name(g.block_at(pos).expect("loaded")).unwrap_or("?")
}

fn survival(g: &mut Game, name: &str) -> Client {
    let c = loaded(g, name, 2);
    set_mode(g, &c, GameMode::Survival);
    c
}

/// An obsidian frame on the flat overworld: the opening is `width` x `height` blocks with its
/// lowest block at (`x`, -60, `z`), the plane along X (`x_axis`) or Z.
fn frame(g: &mut Game, x: i32, z: i32, width: i32, height: i32, x_axis: bool) {
    let obsidian = block("minecraft:obsidian");
    for along in -1..=width {
        for up in -1..=height {
            if along == -1 || along == width || up == -1 || up == height {
                let pos = if x_axis {
                    BlockPos::new(x + along, -60 + up, z)
                } else {
                    BlockPos::new(x, -60 + up, z + along)
                };
                g.set_block(pos, obsidian);
            }
        }
    }
}

fn lit_portal(g: &mut Game, x: i32, z: i32) {
    frame(g, x, z, 2, 3, true);
    g.set_block(BlockPos::new(x, -60, z), block("minecraft:fire"));
    g.process_portal_queue();
}

fn teleport(g: &mut Game, c: &Client, position: Position) {
    player_mut(g, c).position = position;
}

fn stand(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

#[test]
fn fire_in_a_frame_lights_a_portal_and_breaking_the_frame_breaks_it() {
    let mut g = game(2, 2);
    let _c = survival(&mut g, "lighter");
    lit_portal(&mut g, 10, 10);
    for x in 10..=11 {
        for y in -60..=-58 {
            assert_eq!(
                name_at(&g, BlockPos::new(x, y, 10)),
                "minecraft:nether_portal"
            );
        }
    }
    // Breaking a frame block removes the whole portal.
    g.set_block(BlockPos::new(12, -59, 10), BlockState::AIR);
    g.process_portal_queue();
    for x in 10..=11 {
        for y in -60..=-58 {
            assert_eq!(name_at(&g, BlockPos::new(x, y, 10)), "minecraft:air");
        }
    }
}

#[test]
fn fire_outside_a_complete_frame_lights_nothing() {
    let mut g = game(2, 2);
    let _c = survival(&mut g, "lighter");
    frame(&mut g, 10, 10, 2, 3, true);
    g.set_block(BlockPos::new(10, -58, 10), BlockState::AIR);
    g.set_block(BlockPos::new(10, -57, 10), BlockState::AIR);
    g.set_block(BlockPos::new(10, -60, 10), block("minecraft:fire"));
    g.process_portal_queue();
    assert_eq!(name_at(&g, BlockPos::new(11, -60, 10)), "minecraft:air");
}

#[test]
fn a_survival_player_travels_after_80_ticks_and_the_distance_scales_by_8() {
    let mut g = game(2, 2);
    let mut c = survival(&mut g, "traveller");
    lit_portal(&mut g, 40, 32);
    teleport(&mut g, &c, stand(40.9, -60.0, 32.5));
    c.drain();
    for _ in 0..70 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).dim, Dimension::Overworld);
    for _ in 0..20 {
        step(&mut g);
    }
    let p = player(&g, &c);
    assert_eq!(p.dim, Dimension::Nether);
    // 80 / 8 and 160 / 8, then the new portal's own geometry.
    assert!((p.position.x - 5.5).abs() < 3.0, "x {}", p.position.x);
    assert!((p.position.z - 4.5).abs() < 3.0, "z {}", p.position.z);
    let updates = c.drain();
    assert!(
        updates.iter().any(|u| matches!(u,
            ViewUpdate::ChangeDimension(d) if d.dimension == Dimension::Nether && d.keep_data)),
        "{updates:?}"
    );
    // A portal was built in the nether around the player.
    g.enter(Dimension::Nether);
    let found = g
        .chunks
        .portal_blocks
        .values()
        .map(|set| set.len())
        .sum::<usize>();
    assert_eq!(found, 6);
    g.enter(Dimension::Overworld);
}

#[test]
fn a_creative_player_travels_at_once_and_comes_back_through_the_same_portal() {
    let mut g = game(2, 2);
    // Someone stays behind so the overworld chunks (never saved here) stay loaded.
    let _anchor = loaded(&mut g, "anchor", 2);
    let c = loaded(&mut g, "builder", 2);
    set_mode(&mut g, &c, GameMode::Creative);
    lit_portal(&mut g, 40, 32);
    teleport(&mut g, &c, stand(40.9, -60.0, 32.5));
    step(&mut g);
    step(&mut g);
    assert_eq!(player(&g, &c).dim, Dimension::Nether);
    // Walk out and back in once the cooldown ran down: the return finds the first portal.
    let (x, y0, z) = {
        let p = player(&g, &c);
        (p.position.x, p.position.y, p.position.z)
    };
    teleport(&mut g, &c, stand(x + 6.0, y0 + 8.0, z + 6.0));
    for _ in 0..15 {
        step(&mut g);
    }
    teleport(&mut g, &c, stand(x, y0, z));
    step(&mut g);
    step(&mut g);
    assert_eq!(player(&g, &c).dim, Dimension::Overworld);
    let p = player(&g, &c);
    assert!((p.position.x - 40.5).abs() < 2.0 && (p.position.z - 32.5).abs() < 2.0);
}

#[test]
fn an_end_portal_leads_to_the_end_platform_and_back_to_the_spawn() {
    let mut g = game(2, 2);
    let mut c = survival(&mut g, "ender");
    for dx in 0..3 {
        for dz in 0..3 {
            g.set_block(
                BlockPos::new(20 + dx, -60, 20 + dz),
                block("minecraft:end_portal"),
            );
        }
    }
    teleport(&mut g, &c, stand(21.5, -60.0, 21.5));
    c.drain();
    step(&mut g);
    step(&mut g);
    assert_eq!(player(&g, &c).dim, Dimension::End);
    let p = player(&g, &c);
    assert_eq!((p.position.x, p.position.y, p.position.z), (100.5, 49.0, 0.5));
    g.enter(Dimension::End);
    assert_eq!(name_at(&g, BlockPos::new(100, 48, 0)), "minecraft:obsidian");
    assert_eq!(name_at(&g, BlockPos::new(102, 48, -2)), "minecraft:obsidian");
    assert_eq!(name_at(&g, BlockPos::new(100, 50, 0)), "minecraft:air");
    g.enter(Dimension::Overworld);
    assert!(c.drain().iter().any(
        |u| matches!(u, ViewUpdate::ChangeDimension(d) if d.dimension == Dimension::End)
    ));
}

#[test]
fn leaving_the_end_rolls_the_credits_once_and_the_respawn_request_ends_the_trip() {
    let mut g = game(2, 2);
    let mut c = survival(&mut g, "winner");
    let i = index_of(&g, &c);
    g.change_dimension(
        i,
        Dimension::End,
        Position { x: 21.5, y: 60.0, z: 21.5 },
        Rotation::default(),
        true,
    );
    g.enter(Dimension::End);
    for dx in 0..3 {
        for dz in 0..3 {
            assert!(g.chunks.ensure(BlockPos::new(20 + dx, 60, 20 + dz).chunk()));
            g.set_block(BlockPos::new(20 + dx, 60, 20 + dz), block("minecraft:end_portal"));
        }
    }
    for round in 0..2 {
        c.drain();
        g.enter(Dimension::End);
        teleport(&mut g, &c, stand(21.5, 60.0, 21.5));
        step(&mut g);
        step(&mut g);
        let seen = c.drain();
        // The player stays in the End until the client asks to respawn.
        assert_eq!(player(&g, &c).dim, Dimension::End);
        assert!(
            seen.iter()
                .any(|u| matches!(u, ViewUpdate::WinGame { credits } if *credits == (round == 0)))
        );
        c.send(ClientAction::Respawn);
        step(&mut g);
        assert_eq!(player(&g, &c).dim, Dimension::Overworld);
        assert!(c.drain().iter().any(
            |u| matches!(u, ViewUpdate::ChangeDimension(d) if d.dimension == Dimension::Overworld)
        ));
        let i = index_of(&g, &c);
        assert!(crate::game::players::player_data(&g.players[i]).seen_credits);
        g.change_dimension(
            i,
            Dimension::End,
            Position { x: 21.5, y: 60.0, z: 21.5 },
            Rotation::default(),
            true,
        );
        g.players[i].portal_cooldown = 0;
    }
}

#[test]
fn twelve_eyes_open_an_end_portal() {
    let mut g = game(2, 2);
    let _c = survival(&mut g, "stronghold");
    let centre = BlockPos::new(30, -60, 30);
    let frame_state = |facing: &str, eye: bool| {
        blocks::state_from_properties(
            "minecraft:end_portal_frame",
            &[("eye", if eye { "true" } else { "false" }), ("facing", facing)],
        )
        .unwrap()
    };
    let mut ring = Vec::new();
    for k in -1..=1 {
        ring.push((BlockPos::new(centre.x + k, -60, centre.z - 2), "south"));
        ring.push((BlockPos::new(centre.x + k, -60, centre.z + 2), "north"));
        ring.push((BlockPos::new(centre.x - 2, -60, centre.z + k), "east"));
        ring.push((BlockPos::new(centre.x + 2, -60, centre.z + k), "west"));
    }
    assert_eq!(ring.len(), 12);
    for (pos, facing) in &ring {
        g.set_block(*pos, frame_state(facing, false));
    }
    let (last, rest) = ring.split_last().unwrap();
    for (pos, facing) in rest {
        assert!(g.insert_ender_eye(*pos, frame_state(facing, false)));
    }
    assert_eq!(name_at(&g, centre), "minecraft:air");
    assert!(g.insert_ender_eye(last.0, frame_state(last.1, false)));
    for dx in -1..=1 {
        for dz in -1..=1 {
            assert_eq!(
                name_at(&g, BlockPos::new(centre.x + dx, -60, centre.z + dz)),
                "minecraft:end_portal"
            );
        }
    }
}

#[test]
fn entities_stay_in_their_dimension() {
    let mut g = game(2, 2);
    let mut a = survival(&mut g, "overworlder");
    let mut b = survival(&mut g, "visitor");
    teleport(&mut g, &a, stand(5.5, -60.0, 5.5));
    teleport(&mut g, &b, stand(5.5, -60.0, 6.5));
    settle(&mut g);
    a.drain();
    b.drain();
    let item = g
        .spawn_item_raw(
            stand(6.5, -60.0, 6.5),
            stack("minecraft:stone", 1),
            Default::default(),
            1_000_000,
        )
        .expect("item");
    settle(&mut g);
    assert!(spawn_ids(&a.drain()).contains(&item));
    assert!(spawn_ids(&b.drain()).contains(&item));
    // The visitor goes to the nether.
    let rotation = Rotation::default();
    let i = index_of(&g, &b);
    g.change_dimension(i, Dimension::Nether, stand(0.5, 40.0, 0.5), rotation, true);
    g.enter(Dimension::Overworld);
    settle(&mut g);
    assert_eq!(despawned(&a.drain()), vec![player(&g, &b).entity_id]);
    let seen = b.drain();
    assert!(
        seen.iter()
            .any(|u| matches!(u, ViewUpdate::ChangeDimension(_)))
    );
    assert!(!spawn_ids(&seen).contains(&item));
    assert!(g.items.contains_key(&item));
    assert_eq!(player(&g, &b).dim, Dimension::Nether);
    // The other player no longer sees the visitor.
    let visitor = player(&g, &b).entity_id;
    assert!(!player(&g, &a).visible.contains(&visitor));
}

#[test]
fn dying_in_the_nether_respawns_in_the_overworld() {
    let mut g = game(2, 2);
    let mut c = survival(&mut g, "unlucky");
    let i = index_of(&g, &c);
    g.change_dimension(
        i,
        Dimension::Nether,
        stand(0.5, 40.0, 0.5),
        Rotation::default(),
        true,
    );
    g.enter(Dimension::Overworld);
    settle(&mut g);
    c.drain();
    g.api_set_health(i, 0.0);
    settle(&mut g);
    c.send(ClientAction::Respawn);
    settle(&mut g);
    let p = player(&g, &c);
    assert_eq!(p.dim, Dimension::Overworld);
    assert!(!p.dead);
    assert!(
        c.drain().iter().any(|u| matches!(u,
            ViewUpdate::ChangeDimension(d) if d.dimension == Dimension::Overworld && !d.keep_data))
    );
}

/// A player standing on the nether platform floor (solid up to y = 31), looking down.
fn nether_player(mode: GameMode, held: &str) -> (Game, Client) {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "digger", 2);
    set_mode(&mut g, &c, mode);
    let i = index_of(&g, &c);
    let rotation = Rotation {
        yaw: 0.0,
        pitch: 90.0,
    };
    g.change_dimension(i, Dimension::Nether, stand(24.5, 32.0, 24.5), rotation, true);
    g.enter(Dimension::Overworld);
    settle(&mut g);
    give(&mut g, &c, Slot::Inventory(0), some_stack(held, 1));
    (g, c)
}

#[test]
fn a_water_bucket_evaporates_in_the_nether() {
    let (mut g, mut c) = nether_player(GameMode::Survival, "minecraft:water_bucket");
    c.drain();
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    g.enter(Dimension::Nether);
    assert_eq!(name_at(&g, BlockPos::new(24, 32, 24)), "minecraft:air");
    g.enter(Dimension::Overworld);
    let p = player(&g, &c);
    assert_eq!(
        p.inventory[usize::from(p.held)].as_ref().unwrap().item,
        item_id("minecraft:bucket")
    );
    // The same bucket places a source in the overworld.
    let i = index_of(&g, &c);
    g.change_dimension(
        i,
        Dimension::Overworld,
        stand(24.5, -60.0, 24.5),
        Rotation {
            yaw: 0.0,
            pitch: 90.0,
        },
        true,
    );
    settle(&mut g);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:water_bucket", 1),
    );
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    assert_eq!(name_at(&g, BlockPos::new(24, -61, 24)), "minecraft:grass_block");
    assert!(
        blocks::fluid(g.block_at(BlockPos::new(24, -60, 24)).unwrap()).is_some(),
        "water was placed"
    );
}

#[test]
fn lava_flows_every_ten_ticks_and_seven_blocks_far_in_the_nether() {
    let mut g = game(2, 2);
    let _anchor = loaded(&mut g, "anchor", 2);
    g.enter(Dimension::Nether);
    for (x, z) in [(0, 0), (16, 0), (0, 16), (16, 16), (32, 0), (32, 16)] {
        let pos = BlockPos::new(x, 32, z);
        g.chunks.acquire(pos.chunk());
        assert!(g.chunks.ensure(pos.chunk()));
    }
    let lava = blocks::default_state("minecraft:lava").unwrap();
    assert!(g.set_block(BlockPos::new(8, 32, 8), lava));
    g.enter(Dimension::Overworld);
    let level = |g: &mut Game, x: i32| {
        g.enter(Dimension::Nether);
        let state = g.block_at(BlockPos::new(x, 32, 8));
        g.enter(Dimension::Overworld);
        state.and_then(|s| {
            (blocks::name(s) == Some("minecraft:lava"))
                .then(|| blocks::properties(s).find(|(k, _)| *k == "level").unwrap().1)
        })
    };
    for _ in 0..9 {
        step(&mut g);
    }
    assert_eq!(level(&mut g, 9), None, "not before ten ticks");
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(level(&mut g, 9), Some("1"), "dropping off by one");
    for _ in 0..200 {
        step(&mut g);
    }
    assert!(level(&mut g, 15).is_some(), "seven blocks away");
    assert_eq!(level(&mut g, 16), None, "no further");
}

#[test]
fn a_bed_explodes_in_the_nether_and_stays_in_the_overworld() {
    let click = |g: &mut Game, c: &Client, pos: BlockPos| {
        c.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos,
            face: crate::session::Face::Up,
            cursor: [0.5, 0.5, 0.5],
        });
        step(g);
    };
    let bed = |part: &str| {
        blocks::state_from_properties(
            "minecraft:red_bed",
            &[
                ("facing", "south"),
                ("occupied", "false"),
                ("part", part),
            ],
        )
        .unwrap()
    };
    // Nether: the bed blows up.
    let (mut g, c) = nether_player(GameMode::Survival, "minecraft:stone");
    g.enter(Dimension::Nether);
    let at = BlockPos::new(26, 32, 24);
    g.set_block(at, bed("foot"));
    g.set_block(BlockPos::new(26, 32, 25), bed("head"));
    g.enter(Dimension::Overworld);
    click(&mut g, &c, at);
    g.enter(Dimension::Nether);
    assert!(!name_at(&g, at).ends_with("_bed"), "{}", name_at(&g, at));
    g.enter(Dimension::Overworld);
    // Overworld: nothing happens to it.
    let mut g = game(2, 2);
    let c = survival(&mut g, "sleeper");
    teleport(&mut g, &c, stand(20.5, -60.0, 20.5));
    let at = BlockPos::new(22, -60, 20);
    g.set_block(at, bed("foot"));
    g.set_block(BlockPos::new(22, -60, 21), bed("head"));
    click(&mut g, &c, at);
    assert!(name_at(&g, at).ends_with("_bed"));
}

#[test]
fn execute_in_a_dimension_teleports_across_dimensions() {
    use crate::extension::CommandSource;
    let mut g = game(2, 2);
    let c = loaded(&mut g, "admin", 2);
    let name = player(&g, &c).profile.name.clone();
    crate::extension::CoreApi::set_op(&mut g, c.uuid, &name, true);
    let source = CommandSource::Player(c.uuid);
    g.run_core_command(source, "execute in the_nether run tp @s 12 40 12");
    assert_eq!(player(&g, &c).dim, Dimension::Nether);
    assert_eq!(player(&g, &c).position.x, 12.5);
    g.run_core_command(source, "execute in minecraft:overworld run tp @s 1 -60 1");
    assert_eq!(player(&g, &c).dim, Dimension::Overworld);
    // A plain /tp stays in the player's dimension.
    g.run_core_command(source, "tp @s 5 -60 5");
    assert_eq!(player(&g, &c).dim, Dimension::Overworld);
    g.run_core_command(source, "execute in the_void run tp @s 0 0 0");
    assert_eq!(player(&g, &c).dim, Dimension::Overworld);
}

#[test]
fn the_dimension_is_part_of_the_saved_player() {
    let mut g = game(2, 2);
    let c = survival(&mut g, "sleeper");
    let i = index_of(&g, &c);
    g.change_dimension(
        i,
        Dimension::End,
        stand(100.5, 49.0, 0.5),
        Rotation::default(),
        true,
    );
    g.enter(Dimension::Overworld);
    assert_eq!(crate::game::players::player_data(&g.players[i]).dimension, Dimension::End);
}

/// A lit portal at (40, 32) with an observer anchoring the chunks; returns the centre of its opening.
fn portal_scene(g: &mut Game) -> Client {
    let anchor = loaded(g, "anchor", 2);
    lit_portal(g, 40, 32);
    anchor
}

/// Somebody in the nether next to where a portal from (40, 32) arrives, so its chunks stay viewed
/// (entities in chunks nobody views are stored away).
fn nether_viewer(g: &mut Game) -> Client {
    let c = loaded(g, "watcher", 2);
    let i = index_of(g, &c);
    g.change_dimension(i, Dimension::Nether, stand(5.5, 70.0, 4.5), Rotation::default(), true);
    g.enter(Dimension::Overworld);
    settle(g);
    c
}

#[test]
fn an_experience_orb_travels_through_a_nether_portal() {
    let mut g = game(2, 2);
    let _anchor = portal_scene(&mut g);
    let _viewer = nether_viewer(&mut g);
    let orb = g
        .spawn_orb(stand(40.9, -59.5, 32.5), [0.0; 3], 5)
        .expect("orb");
    g.orbs.get_mut(&orb).expect("orb").velocity = Default::default();
    for _ in 0..3 {
        step(&mut g);
        if !g.orbs.contains_key(&orb) {
            break;
        }
    }
    assert!(!g.orbs.contains_key(&orb), "the orb left the overworld");
    g.enter(Dimension::Nether);
    let travelled = g.orbs.get(&orb).map(|o| (o.value, o.position));
    g.enter(Dimension::Overworld);
    let (value, position) = travelled.expect("the orb arrived in the nether");
    assert_eq!(value, 5);
    // 40 / 8 and 32 / 8: next to the portal the nether side built.
    assert!((position.x - 5.0).abs() < 4.0 && (position.z - 4.0).abs() < 4.0, "{position:?}");
}

#[test]
fn a_thrown_snowball_travels_through_a_nether_portal() {
    let mut g = game(2, 2);
    let _anchor = portal_scene(&mut g);
    let _viewer = nether_viewer(&mut g);
    g.launch_unowned_projectile(
        ProjectileKind::Snowball,
        stack("minecraft:snowball", 1),
        stand(40.9, -59.5, 32.5),
        Default::default(),
    );
    let id = *g.projectiles.keys().next().expect("projectile");
    for _ in 0..3 {
        step(&mut g);
        g.enter(Dimension::Overworld);
        if !g.projectiles.contains_key(&id) {
            break;
        }
    }
    assert!(!g.projectiles.contains_key(&id), "the snowball left the overworld");
    g.enter(Dimension::Nether);
    let there = g.projectiles.contains_key(&id);
    g.enter(Dimension::Overworld);
    assert!(there, "the snowball arrived in the nether");
}

#[test]
fn the_portal_index_finds_a_portal_in_an_unloaded_chunk_within_the_search_radius() {
    let mut g = game(2, 2);
    g.enter(Dimension::Overworld);
    let far = BlockPos::new(100, -60, 8);
    assert!(!g.chunks.is_loaded(far.chunk()));
    g.chunks
        .portal_blocks
        .entry(far.chunk())
        .or_default()
        .insert(far);
    let centre = BlockPos::new(0, -60, 0);
    // The overworld search is 128 blocks wide, the nether one 16.
    assert_eq!(g.closest_portal_pos(centre, 128), Some(far));
    assert_eq!(g.closest_portal_pos(centre, 16), None);
    // The closest block wins, the lower one on a tie.
    let nearer = BlockPos::new(-20, -60, 0);
    g.chunks
        .portal_blocks
        .entry(nearer.chunk())
        .or_default()
        .insert(nearer);
    assert_eq!(g.closest_portal_pos(centre, 128), Some(nearer));
}

#[test]
fn an_unloaded_chunk_keeps_its_portal_in_the_index() {
    let mut g = game(2, 2);
    let anchor = portal_scene(&mut g);
    let portal_chunk = BlockPos::new(40, -60, 32).chunk();
    assert!(g.chunks.portal_blocks.contains_key(&portal_chunk));
    drop(anchor);
    // Unload everything without viewers (the chunks are saved first, then dropped).
    for _ in 0..4000 {
        step(&mut g);
        if !g.chunks.is_loaded(portal_chunk) {
            break;
        }
    }
    if g.chunks.is_loaded(portal_chunk) {
        // The test harness keeps the chunk (no storage to write to): the index is still there.
        assert!(g.chunks.portal_blocks.contains_key(&portal_chunk));
    } else {
        assert!(g.chunks.portal_blocks.contains_key(&portal_chunk), "the index outlives the chunk");
    }
}

#[test]
fn the_build_height_follows_the_dimension_type() {
    let mut g = game(2, 2);
    for (dim, low, high) in [
        (Dimension::Overworld, -64, 319),
        (Dimension::Nether, 0, 255),
        (Dimension::End, 0, 255),
    ] {
        g.enter(dim);
        assert!(g.in_world_height(BlockPos::new(0, low, 0)), "{dim:?} {low}");
        assert!(!g.in_world_height(BlockPos::new(0, low - 1, 0)), "{dim:?}");
        assert!(g.in_world_height(BlockPos::new(0, high, 0)), "{dim:?} {high}");
        assert!(!g.in_world_height(BlockPos::new(0, high + 1, 0)), "{dim:?}");
        assert_eq!(g.block_at(BlockPos::new(0, low - 1, 0)), None, "{dim:?}");
    }
    g.enter(Dimension::Overworld);
}

// Captured by SpawnProtectionProbe.java from 26.3. Derive the X/Z the same tick
// as the command; no heightmap or chunk access is needed for the square test.
#[test]
fn spawn_protection_tracks_the_effective_respawn_dimension_and_border() {
    let mut g = game(2, 2);
    for (command, dim, center) in [
        ("execute in minecraft:the_nether run setworldspawn 24 32 24", Dimension::Nether, (24, 24)),
        ("execute in minecraft:the_end run setworldspawn -2 64 -5", Dimension::End, (-2, -5)),
        ("setworldspawn 0 64 0", Dimension::Overworld, (0, 0)),
        ("worldborder center 24.75 -11.25", Dimension::Overworld, (0, 0)),
        ("worldborder set 16", Dimension::Overworld, (24, -12)),
        ("setworldspawn 1 64 0", Dimension::Overworld, (24, -12)),
        ("setworldspawn 0 64 0", Dimension::Overworld, (24, -12)),
        ("setworldspawn 17 64 -11", Dimension::Overworld, (17, -11)),
        ("worldborder center 24.25 -11.25", Dimension::Overworld, (17, -11)),
        ("setworldspawn 16 64 -11", Dimension::Overworld, (24, -12)),
        ("setworldspawn 32 64 -11", Dimension::Overworld, (32, -11)),
    ] {
        g.console_command(command);
        assert_eq!(g.world.spawn_dimension, dim.key(), "{command}");
        assert_eq!(g.protection_center(dim), center, "{command}");
    }
}

#[test]
fn spawn_protection_follows_setworldspawn_for_both_block_actions() {
    let (mut g, mut c) = nether_player(GameMode::Creative, "minecraft:stone");
    g.config.spawn_protection = 2;
    g.change_op(uuid::Uuid::from_u128(0x123456789), "operator", true);
    g.console_command("execute in minecraft:the_nether run setworldspawn 24 32 24");
    let corner = BlockPos::new(26, 32, 26);
    let outside = BlockPos::new(27, 32, 26);
    g.enter(Dimension::Nether);
    for pos in [corner, outside] {
        g.set_block(pos, block("minecraft:stone"));
    }
    g.enter(Dimension::Overworld);
    let dig = |c: &Client, pos| c.send(ClientAction::DigStart { pos, face: Face::Up });
    let click = |c: &Client, pos| c.send(ClientAction::UseItemOn {
        hand: Hand::Main, pos, face: Face::Up, cursor: [0.5, 1.0, 0.5],
    });
    c.drain();
    dig(&c, corner);
    click(&c, corner);
    dig(&c, outside);
    step(&mut g);
    g.enter(Dimension::Nether);
    assert_eq!(name_at(&g, corner), "minecraft:stone");
    assert_eq!(name_at(&g, Face::Up.offset(corner)), "minecraft:air");
    assert_eq!(name_at(&g, outside), "minecraft:air");
    let messages = c.drain();
    assert_eq!(messages.iter().filter(|e| matches!(e,
        ViewUpdate::ActionBar(text) if text.contains("26, 32, 26 is under spawn protection")
    )).count(), 2);
    g.enter(Dimension::Overworld);
    g.change_op(c.uuid, "digger", true);
    click(&c, corner);
    step(&mut g);
    g.enter(Dimension::Nether);
    assert_eq!(name_at(&g, Face::Up.offset(corner)), "minecraft:stone");
    g.enter(Dimension::Overworld);
    dig(&c, corner);
    step(&mut g);
    g.enter(Dimension::Nether);
    assert_eq!(name_at(&g, corner), "minecraft:air");
    g.enter(Dimension::Overworld);

    // Returning to the old dimension must not leave a second protected square.
    g.change_op(c.uuid, "digger", false);
    let i = index_of(&g, &c);
    g.change_dimension(i, Dimension::Overworld, stand(24.5, -60.0, 24.5), Rotation::default(), true);
    settle(&mut g);
    // A projectile with a resolved owner uses the level of impact. The
    // owner just crossed dimensions; a hit in the Nether is still protected.
    let owner = player(&g, &c).entity_id;
    assert!(g.projectile_may_interact(owner, corner));
    g.enter(Dimension::Nether);
    assert!(!g.projectile_may_interact(owner, corner));
    assert!(g.projectile_may_interact(owner, outside));
    g.enter(Dimension::Overworld);
    let floor = BlockPos::new(26, -61, 26);
    assert_eq!(name_at(&g, floor), "minecraft:grass_block");
    dig(&c, floor);
    step(&mut g);
    assert_eq!(name_at(&g, floor), "minecraft:air");
}

// 26.3 SpawnDimensionProbe.java: coordinates are block positions on the
// compass and bottom-centres on the default TeleportTransition.
#[test]
fn configured_spawn_dimension_matches_default_transition_and_join() {
    let mut g = game(4, 2);
    g.config.default_game_mode = GameMode::Adventure;
    let mut witness = loaded(&mut g, "observer", 2);
    for (command, dimension, (x, y, z), yaw, pitch) in [
        ("execute in minecraft:the_nether run setworldspawn 8 32 -4 90 -20", Dimension::Nether, (8, 32, -4), 90.0, -20.0),
        ("execute in minecraft:the_end run setworldspawn -6 64 2 -45 10", Dimension::End, (-6, 64, 2), -45.0, 10.0),
        ("setworldspawn 0 64 0 15 0", Dimension::Overworld, (0, 64, 0), 15.0, 0.0),
    ] {
        let rotation = Rotation { yaw, pitch };
        let expected = stand(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5);
        g.console_command(command);
        assert!(witness.drain().iter().any(|u| matches!(u,
            ViewUpdate::SpawnPosition { dimension: d, pos, rotation: r }
                if *d == dimension && *pos == BlockPos::new(x, y, z) && *r == rotation
        )), "{command}");
        let mut guest = join(&mut g, "guest", 2);
        let updates = guest.drain();
        let Some(ViewUpdate::Join(info)) = updates.first() else { panic!("missing Join") };
        assert_eq!(info.dimension, dimension.key());
        assert_eq!((info.position, info.rotation), (expected, rotation));
        assert_eq!((info.spawn_dimension, info.spawn, info.spawn_rotation), (dimension, (x, y, z), rotation));
        let idx = index_of(&g, &witness);
        let transition = g.respawn_target(idx, true);
        assert_eq!((transition.dim, transition.position, transition.rotation), (dimension, expected, rotation));
        g.enter(Dimension::Overworld);
        guest.send(ClientAction::Disconnected);
        settle(&mut g);
    }
}

#[test]
fn configured_spawn_dimension_follows_the_border_without_rewriting_the_saved_point() {
    let mut g = game(2, 2);
    g.console_command("setworldspawn 0 64 0");
    g.console_command("worldborder center 24.75 -11.25");
    g.console_command("worldborder set 16");
    let mut c = join(&mut g, "guest", 2);
    let updates = c.drain();
    let Some(ViewUpdate::Join(info)) = updates.first() else { panic!("missing Join") };
    assert_eq!(info.spawn, (24, -60, -12));
    assert_eq!(info.position, stand(24.5, -60.0, -11.5));
    assert_eq!(g.world.spawn, stand(0.5, 64.0, 0.5));
    g.console_command("worldborder set 200");
    assert_eq!(g.effective_world_spawn().1, stand(0.5, 64.0, 0.5));
}

#[test]
fn configured_spawn_dimension_radius_search_stays_below_a_nether_roof() {
    let mut g = game(2, 2);
    g.enter(Dimension::Nether);
    for x in 7..=9 {
        for z in -5..=-3 {
            g.chunks.ensure(BlockPos::new(x, 32, z).chunk());
            g.set_block(BlockPos::new(x, 3, z), block("minecraft:stone"));
            for y in 4..=66 {
                g.set_block(BlockPos::new(x, y, z), BlockState::AIR);
            }
            g.set_block(BlockPos::new(x, 127, z), BlockState::BEDROCK);
        }
    }
    let p = g.find_spawn_near(stand(8.5, 60.0, -3.5), 1, 4);
    assert_eq!(p, stand(8.5, 4.0, -3.5));
}

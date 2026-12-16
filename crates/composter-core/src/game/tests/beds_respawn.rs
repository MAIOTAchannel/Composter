//! Beds, respawn points, respawn anchors, the world border and their commands.

use composter_data::blocks;
use composter_world::{Dimension, Rotation};

use super::*;
use crate::extension::DamageCause;
use crate::session::{BorderUpdate, GameMode, Position, ViewUpdate};

pub(super) fn stand(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

fn bed_state(part: &str, occupied: bool) -> BlockState {
    blocks::state_from_properties(
        "minecraft:red_bed",
        &[
            ("facing", "south"),
            ("occupied", if occupied { "true" } else { "false" }),
            ("part", part),
        ],
    )
    .unwrap()
}

/// A bed with its foot at (`x`, -60, `z`) and its head one block to the south.
pub(super) fn place_bed(g: &mut Game, x: i32, z: i32) -> BlockPos {
    g.set_block(BlockPos::new(x, -60, z), bed_state("foot", false));
    let head = BlockPos::new(x, -60, z + 1);
    g.set_block(head, bed_state("head", false));
    head
}

fn name_at(g: &Game, pos: BlockPos) -> &'static str {
    blocks::name(g.block_at(pos).expect("loaded")).unwrap_or("?")
}

fn prop_at(g: &Game, pos: BlockPos, key: &str) -> Option<&'static str> {
    blocks::properties(g.block_at(pos)?)
        .find(|p| p.0 == key)
        .map(|p| p.1)
}

pub(super) fn click(g: &mut Game, c: &Client, pos: BlockPos) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos,
        face: Face::Up,
        cursor: [0.5, 0.5, 0.5],
    });
    step(g);
}

pub(super) fn night(g: &mut Game) {
    g.world.time_of_day = 18_000;
}

pub(super) fn survivor(g: &mut Game, name: &str) -> Client {
    let c = loaded(g, name, 2);
    set_mode(g, &c, GameMode::Survival);
    c
}

fn op(g: &mut Game, c: &Client) -> CommandSource {
    let name = player(g, c).profile.name.clone();
    CoreApi::set_op(g, c.uuid, &name, true);
    CommandSource::Player(c.uuid)
}

pub(super) fn sleeping(g: &Game, c: &Client) -> bool {
    player(g, c).sleeping.is_some()
}

/// Kills the player and asks for the respawn.
fn die_and_respawn(g: &mut Game, c: &Client) {
    assert!(CoreApi::set_health(g, c.uuid, 0.0));
    step(g);
    assert!(player(g, c).dead);
    c.send(ClientAction::Respawn);
    step(g);
}

fn border_updates(updates: &[ViewUpdate]) -> Vec<BorderUpdate> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Border(b) => Some(*b),
            _ => None,
        })
        .collect()
}

// ---- beds ----

#[test]
fn breaking_either_half_of_a_bed_removes_both() {
    for broken_head in [false, true] {
        let mut g = game(2, 2);
        let c = loaded(&mut g, "builder", 2);
        set_mode(&mut g, &c, GameMode::Creative);
        let head = place_bed(&mut g, 4, 3);
        let foot = BlockPos::new(4, -60, 3);
        assert!(name_at(&g, head).ends_with("_bed"));
        let target = if broken_head { head } else { foot };
        c.send(ClientAction::DigStart {
            pos: target,
            face: Face::Up,
        });
        step(&mut g);
        assert_eq!(name_at(&g, head), "minecraft:air");
        assert_eq!(name_at(&g, foot), "minecraft:air");
    }
}

#[test]
fn a_bed_can_be_slept_in_at_night_and_sets_the_spawn() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g, "sleeper");
    night(&mut g);
    let head = place_bed(&mut g, 4, 3);
    player_mut(&mut g, &c).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &c, head);
    let updates = c.drain();
    assert!(sleeping(&g, &c), "{updates:?}");
    assert!(messages(&updates).contains(&"Respawn point set".to_string()));
    assert!(updates.iter().any(
        |u| matches!(u, ViewUpdate::EntitySleeping { bed: Some(b), .. } if *b == head)
    ));
    assert_eq!(prop_at(&g, head, "occupied"), Some("true"));
    assert_eq!(prop_at(&g, BlockPos::new(4, -60, 3), "occupied"), Some("true"));
    let p = player(&g, &c);
    assert_eq!(p.respawn.map(|r| (r.dimension, r.pos)), Some((Dimension::Overworld, head)));
    assert!((p.position.z - (f64::from(head.z) + 0.5)).abs() < 1e-6);
    // Another player cannot use an occupied bed.
    let mut other = survivor(&mut g, "intruder");
    player_mut(&mut g, &other).position = stand(4.5, -60.0, 1.5);
    other.drain();
    click(&mut g, &other, head);
    assert!(!sleeping(&g, &other));
    assert!(other
        .drain()
        .iter()
        .any(|u| matches!(u, ViewUpdate::ActionBar(t) if t == "This bed is occupied")));
}

#[test]
fn a_bed_refuses_sleep_by_day_but_still_sets_the_spawn() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g, "sleeper");
    g.world.time_of_day = 6_000;
    let head = place_bed(&mut g, 4, 3);
    player_mut(&mut g, &c).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &c, head);
    let updates = c.drain();
    assert!(!sleeping(&g, &c));
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::ActionBar(t)
        if t == "You can sleep only at night or during thunderstorms")), "{updates:?}");
    assert!(player(&g, &c).respawn.is_some());
}

#[test]
fn a_thunderstorm_allows_sleep_by_day() {
    let mut g = game(2, 2);
    let c = survivor(&mut g, "sleeper");
    g.world.time_of_day = 6_000;
    let state = composter_world::persist::WeatherState {
        clear_weather_time: 0,
        rain_time: 100_000,
        thunder_time: 100_000,
        raining: true,
        thundering: true,
    };
    g.world.weather = crate::game::weather::Weather::new(state, 1);
    let head = place_bed(&mut g, 4, 3);
    player_mut(&mut g, &c).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &c, head);
    assert!(sleeping(&g, &c));
}

#[test]
fn a_bed_that_is_too_far_away_is_refused() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g, "sleeper");
    night(&mut g);
    let head = place_bed(&mut g, 4, 3);
    // Within reach of the click, but more than 3 blocks from either half horizontally... the
    // vertical limit is 2: stand 3 blocks above.
    player_mut(&mut g, &c).position = stand(4.5, -57.0, 3.5);
    click(&mut g, &c, head);
    assert!(!sleeping(&g, &c));
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::ActionBar(t)
        if t == "You may not rest now; the bed is too far away")));
}

#[test]
fn monsters_nearby_stop_a_survival_player_from_sleeping() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g, "sleeper");
    night(&mut g);
    let head = place_bed(&mut g, 4, 3);
    let zombie = composter_data::entities::id("minecraft:zombie").unwrap();
    let id = g.spawn_mob(zombie, stand(10.5, -60.0, 3.5)).unwrap();
    player_mut(&mut g, &c).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &c, head);
    assert!(!sleeping(&g, &c));
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::ActionBar(t)
        if t == "You may not rest now; there are monsters nearby")));
    // Creative players ignore them.
    set_mode(&mut g, &c, GameMode::Creative);
    click(&mut g, &c, head);
    assert!(sleeping(&g, &c));
    let _ = id;
    // Out of range (more than 8 blocks) they do not matter.
    g.stop_sleeping(index_of(&g, &c), true);
    set_mode(&mut g, &c, GameMode::Survival);
    g.mobs.clear();
    g.spawn_mob(zombie, stand(14.5, -60.0, 3.5)).unwrap();
    player_mut(&mut g, &c).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &c, head);
    assert!(sleeping(&g, &c));
}

#[test]
fn a_player_leaves_the_bed_on_request() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = survivor(&mut g, "sleeper");
    night(&mut g);
    let head = place_bed(&mut g, 4, 3);
    player_mut(&mut g, &c).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &c, head);
    assert!(sleeping(&g, &c));
    assert_eq!(count(&log, "bed_enter"), 1);
    c.drain();
    c.send(ClientAction::StopSleeping);
    step(&mut g);
    assert!(!sleeping(&g, &c));
    assert_eq!(count(&log, "bed_leave"), 1);
    assert_eq!(prop_at(&g, head, "occupied"), Some("false"));
    let updates = c.drain();
    assert!(updates
        .iter()
        .any(|u| matches!(u, ViewUpdate::EntitySleeping { bed: None, .. })));
    // The player stands next to the bed, not in it.
    let p = player(&g, &c);
    assert!(p.position.y >= -60.0 - 1e-6 && p.position.y < -59.0, "{:?}", p.position);
}

#[test]
fn an_extension_can_cancel_the_bed_and_sees_the_spawn_change() {
    let (mut g, log) = scripted(|_, event| {
        if let Event::PlayerBedEnter { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let c = survivor(&mut g, "sleeper");
    night(&mut g);
    let head = place_bed(&mut g, 4, 3);
    player_mut(&mut g, &c).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &c, head);
    assert!(!sleeping(&g, &c));
    assert_eq!(count(&log, "bed_enter"), 1);
    assert_eq!(count(&log, "spawn_change:Bed"), 1);
    assert!(player(&g, &c).respawn.is_some());

    // A cancelled spawn change keeps the old point.
    let (mut g, _) = scripted(|_, event| {
        if let Event::PlayerSpawnChange { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let c = survivor(&mut g, "sleeper");
    night(&mut g);
    let head = place_bed(&mut g, 4, 3);
    player_mut(&mut g, &c).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &c, head);
    assert!(player(&g, &c).respawn.is_none());
    assert!(sleeping(&g, &c));
}

#[test]
fn everybody_sleeping_skips_the_night_and_clears_the_weather() {
    let (mut g, log) = scripted(|_, _| {});
    let a = survivor(&mut g, "alice");
    let b = survivor(&mut g, "bob");
    night(&mut g);
    let state = composter_world::persist::WeatherState {
        clear_weather_time: 0,
        rain_time: 100_000,
        thunder_time: 100_000,
        raining: true,
        thundering: true,
    };
    g.world.weather = crate::game::weather::Weather::new(state, 1);
    let head_a = place_bed(&mut g, 4, 3);
    let head_b = place_bed(&mut g, 8, 3);
    player_mut(&mut g, &a).position = stand(4.5, -60.0, 1.5);
    player_mut(&mut g, &b).position = stand(8.5, -60.0, 1.5);
    click(&mut g, &a, head_a);
    for _ in 0..150 {
        step(&mut g);
    }
    assert!(sleeping(&g, &a));
    assert!(g.world.time_of_day < 24_000, "one of two sleepers is not enough");
    click(&mut g, &b, head_b);
    for _ in 0..105 {
        step(&mut g);
    }
    assert!(!sleeping(&g, &a) && !sleeping(&g, &b));
    assert!(g.world.time_of_day >= 24_000 && g.world.time_of_day < 24_200);
    let w = g.world.weather.state;
    assert_eq!(count(&log, "weather_change"), 1);
    assert_eq!(count(&log, "thunder_change"), 1);
    assert!(!w.raining && !w.thundering);
}

#[test]
fn the_sleeping_percentage_decides_how_many_must_sleep() {
    let mut g = game_with(
        CoreConfig {
            players_sleeping_percentage: 50,
            ..config(4, 2)
        },
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let a = survivor(&mut g, "alice");
    let _b = survivor(&mut g, "bob");
    night(&mut g);
    let head = place_bed(&mut g, 4, 3);
    player_mut(&mut g, &a).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &a, head);
    for _ in 0..105 {
        step(&mut g);
    }
    assert!(g.world.time_of_day >= 24_000, "{}", g.world.time_of_day);
    assert!(!sleeping(&g, &a));
}

#[test]
fn sleeping_resets_the_phantom_counter_and_it_is_saved() {
    let state = MemState::default();
    let mut g = game_with(
        CoreConfig {
            default_game_mode: GameMode::Survival,
            ..config(4, 2)
        },
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state.clone()),
    );
    let uuid = fresh_uuid();
    let c = loaded_as(&mut g, "sleeper", uuid, 2);
    g.mob_world.time_since_rest.insert(uuid, 100_000);
    night(&mut g);
    let head = place_bed(&mut g, 4, 3);
    player_mut(&mut g, &c).position = stand(4.5, -60.0, 1.5);
    click(&mut g, &c, head);
    assert_eq!(g.mob_world.time_since_rest.get(&uuid), Some(&0));

    // The counter and the respawn point survive a restart.
    g.mob_world.time_since_rest.insert(uuid, 777);
    c.send(ClientAction::Disconnected);
    step(&mut g);
    g.chunks.expect_result();
    g.chunks.io.load_ops();
    assert!(g.chunks.wait_idle());
    g.apply_results();
    let stored = state.inner.lock().unwrap().players.get(&uuid).cloned().unwrap();
    assert_eq!(stored.time_since_rest, 777);
    let respawn = stored.respawn.expect("the bed is remembered");
    assert_eq!((respawn.dimension, respawn.pos), (Dimension::Overworld, head));
    assert!(!respawn.forced);

    let mut g = game_with(
        CoreConfig {
            default_game_mode: GameMode::Survival,
            ..config(4, 2)
        },
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state),
    );
    let c = join_as(&mut g, "sleeper", uuid, 2);
    assert_eq!(g.mob_world.time_since_rest.get(&uuid), Some(&777));
    assert_eq!(
        player(&g, &c).respawn.map(|r| (r.dimension, r.pos)),
        Some((Dimension::Overworld, head))
    );
}

// ---- respawn ----

#[test]
fn a_dead_player_respawns_next_to_the_bed() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = survivor(&mut g, "sleeper");
    night(&mut g);
    let head = place_bed(&mut g, 20, 20);
    player_mut(&mut g, &c).position = stand(20.5, -60.0, 18.5);
    click(&mut g, &c, head);
    c.send(ClientAction::StopSleeping);
    step(&mut g);
    player_mut(&mut g, &c).position = stand(0.5, -60.0, 0.5);
    c.drain();
    die_and_respawn(&mut g, &c);
    let p = player(&g, &c);
    assert!(!p.dead);
    assert!(
        (p.position.x - 20.5).abs() <= 2.0 && (p.position.z - 20.5).abs() <= 2.0,
        "{:?}",
        p.position
    );
    assert_eq!(count(&log, "respawn"), 1);
    let updates = c.drain();
    assert!(
        !updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::NoRespawnBlock)),
        "{updates:?}"
    );
}

#[test]
fn a_missing_bed_sends_the_player_to_the_world_spawn_and_says_so() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g, "sleeper");
    night(&mut g);
    let head = place_bed(&mut g, 20, 20);
    player_mut(&mut g, &c).position = stand(20.5, -60.0, 18.5);
    click(&mut g, &c, head);
    c.send(ClientAction::StopSleeping);
    step(&mut g);
    g.set_block(head, BlockState::AIR);
    g.set_block(BlockPos::new(20, -60, 20), BlockState::AIR);
    c.drain();
    die_and_respawn(&mut g, &c);
    let p = player(&g, &c);
    assert_eq!((p.position.x, p.position.z), (g.world.spawn.x, g.world.spawn.z));
    assert!(c
        .drain()
        .iter()
        .any(|u| matches!(u, ViewUpdate::NoRespawnBlock)));
}

#[test]
fn an_obstructed_bed_is_not_used() {
    let mut g = game(2, 2);
    let c = survivor(&mut g, "sleeper");
    night(&mut g);
    let head = place_bed(&mut g, 20, 20);
    player_mut(&mut g, &c).position = stand(20.5, -60.0, 18.5);
    click(&mut g, &c, head);
    let i = index_of(&g, &c);
    g.stop_sleeping(i, true);
    // Walls of stone around and above the bed: nowhere to stand up.
    let stone = blocks::default_state("minecraft:stone").unwrap();
    for x in 18..=22 {
        for z in 18..=23 {
            for y in -60..=-58 {
                let pos = BlockPos::new(x, y, z);
                if !name_at(&g, pos).ends_with("_bed") {
                    g.set_block(pos, stone);
                }
            }
        }
    }
    die_and_respawn(&mut g, &c);
    let p = player(&g, &c);
    assert_eq!((p.position.x, p.position.z), (g.world.spawn.x, g.world.spawn.z));
}

#[test]
fn an_extension_can_change_the_respawn_location_and_sees_the_bed_flag() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let (mut g, _) = scripted(move |_, event| {
        if let Event::PlayerRespawn {
            position,
            dimension,
            bed_spawn,
            anchor_spawn,
            ..
        } = event
        {
            sink.lock().unwrap().push((*dimension, *bed_spawn, *anchor_spawn));
            *position = Position {
                x: 3.5,
                y: -60.0,
                z: 3.5,
            };
        }
    });
    let c = survivor(&mut g, "sleeper");
    night(&mut g);
    let head = place_bed(&mut g, 20, 20);
    player_mut(&mut g, &c).position = stand(20.5, -60.0, 18.5);
    click(&mut g, &c, head);
    let i = index_of(&g, &c);
    g.stop_sleeping(i, true);
    die_and_respawn(&mut g, &c);
    assert_eq!(player(&g, &c).position.x, 3.5);
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        &[(Dimension::Overworld, true, false)]
    );
}

#[test]
fn spawnpoint_sets_a_forced_point_that_survives_the_block_being_air() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g, "walker");
    let source = op(&mut g, &c);
    c.drain();
    g.run_core_command(source, "spawnpoint @s 6 -60 7 90 0");
    let messages = messages(&c.drain());
    assert_eq!(
        messages,
        vec!["Set spawn point to 6, -60, 7 [90.0, 0.0] in minecraft:overworld for walker".to_string()]
    );
    let r = player(&g, &c).respawn.expect("set");
    assert!(r.forced);
    assert_eq!(r.pos, BlockPos::new(6, -60, 7));
    die_and_respawn(&mut g, &c);
    let p = player(&g, &c);
    assert_eq!((p.position.x, p.position.z), (6.5, 7.5));
    // Not an op: refused.
    let mut other = survivor(&mut g, "other");
    other.drain();
    g.run_core_command(CommandSource::Player(other.uuid), "spawnpoint");
    assert!(player(&g, &other).respawn.is_none());
}

#[test]
fn new_players_start_within_the_spawn_radius() {
    let mut g = game_with(
        CoreConfig {
            spawn_radius: 10,
            ..config(4, 2)
        },
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let spawn = g.world.spawn;
    for name in ["a", "b", "c"] {
        let c = loaded(&mut g, name, 2);
        let p = player(&g, &c);
        assert!((p.position.x - spawn.x).abs() <= 10.5, "{:?}", p.position);
        assert!((p.position.z - spawn.z).abs() <= 10.5, "{:?}", p.position);
        assert!((p.position.y - spawn.y).abs() < 3.0, "{:?}", p.position);
    }
}

// ---- respawn anchors ----

fn anchor(charges: u8) -> BlockState {
    let n = charges.to_string();
    blocks::state_from_properties("minecraft:respawn_anchor", &[("charges", n.as_str())]).unwrap()
}

/// A survival player in the nether on a stone floor with a respawn anchor to the south.
fn nether_with_anchor(charges: u8) -> (Game, Client, BlockPos) {
    let mut g = game(2, 2);
    let c = survivor(&mut g, "walker");
    let i = index_of(&g, &c);
    let rotation = Rotation {
        yaw: 0.0,
        pitch: 0.0,
    };
    g.change_dimension(i, Dimension::Nether, stand(24.5, 32.0, 24.5), rotation, true);
    g.enter(Dimension::Overworld);
    settle(&mut g);
    g.enter(Dimension::Nether);
    let stone = blocks::default_state("minecraft:stone").unwrap();
    for x in 18..=30 {
        for z in 18..=30 {
            g.set_block(BlockPos::new(x, 31, z), stone);
            for y in 32..=35 {
                g.set_block(BlockPos::new(x, y, z), BlockState::AIR);
            }
        }
    }
    let pos = BlockPos::new(24, 32, 26);
    g.set_block(pos, anchor(charges));
    g.enter(Dimension::Overworld);
    (g, c, pos)
}

fn anchor_charges(g: &mut Game, pos: BlockPos) -> Option<u8> {
    g.enter(Dimension::Nether);
    let charges = prop_at(g, pos, "charges").and_then(|v| v.parse().ok());
    g.enter(Dimension::Overworld);
    charges
}

#[test]
fn a_respawn_anchor_is_charged_with_glowstone_and_sets_the_spawn() {
    let (mut g, mut c, pos) = nether_with_anchor(0);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:glowstone", 2));
    c.drain();
    click(&mut g, &c, pos);
    assert_eq!(anchor_charges(&mut g, pos), Some(1));
    click(&mut g, &c, pos);
    assert_eq!(anchor_charges(&mut g, pos), Some(2));
    assert_eq!(
        player(&g, &c).inventory[0].as_ref().map(|s| s.count),
        None,
        "both were used"
    );
    c.drain();
    // Empty-handed: the anchor becomes the spawn.
    click(&mut g, &c, pos);
    let r = player(&g, &c).respawn.expect("anchor spawn");
    assert_eq!((r.dimension, r.pos), (Dimension::Nether, pos));
    assert!(messages(&c.drain()).contains(&"Respawn point set".to_string()));
}

#[test]
fn a_charged_anchor_is_used_up_one_charge_at_a_time_on_respawn() {
    let (mut g, mut c, pos) = nether_with_anchor(2);
    click(&mut g, &c, pos);
    assert!(player(&g, &c).respawn.is_some());
    // Walk away and die.
    c.drain();
    die_and_respawn(&mut g, &c);
    let p = player(&g, &c);
    assert_eq!(p.dim, Dimension::Nether);
    assert!(
        (p.position.x - 24.5).abs() <= 2.0 && (p.position.z - 26.5).abs() <= 2.0,
        "{:?}",
        p.position
    );
    assert_eq!(anchor_charges(&mut g, pos), Some(1));
    die_and_respawn(&mut g, &c);
    assert_eq!(anchor_charges(&mut g, pos), Some(0));
    // No charge left: back to the world spawn, with the notice.
    c.drain();
    die_and_respawn(&mut g, &c);
    assert_eq!(player(&g, &c).dim, Dimension::Overworld);
    assert!(c
        .drain()
        .iter()
        .any(|u| matches!(u, ViewUpdate::NoRespawnBlock)));
}

#[test]
fn an_anchor_outside_the_nether_explodes() {
    let mut g = game(2, 2);
    let c = survivor(&mut g, "walker");
    let pos = BlockPos::new(2, -60, 2);
    g.set_block(pos, anchor(1));
    player_mut(&mut g, &c).position = stand(2.5, -60.0, 0.5);
    click(&mut g, &c, pos);
    assert_ne!(name_at(&g, pos), "minecraft:respawn_anchor");
    assert!(player(&g, &c).respawn.is_none());
}

// ---- the world border ----

#[test]
fn the_border_lerps_between_sizes_tick_by_tick() {
    let mut g = game(2, 2);
    g.console_command("worldborder set 100");
    assert_eq!(g.border_of(Dimension::Overworld).size(), 100.0);
    g.console_command("worldborder set 200 100t");
    assert_eq!(g.border_of(Dimension::Overworld).size(), 100.0);
    for _ in 0..50 {
        g.tick_world_border();
    }
    assert!((g.border_of(Dimension::Overworld).size() - 150.0).abs() < 1e-9);
    for _ in 0..50 {
        g.tick_world_border();
    }
    assert_eq!(g.border_of(Dimension::Overworld).size(), 200.0);
    assert_eq!(g.border_of(Dimension::Overworld).lerp_ticks(), 0);
}

#[test]
fn the_border_commands_follow_vanilla() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g, "admin");
    let source = op(&mut g, &c);
    let run = |g: &mut Game, c: &mut Client, line: &str| -> String {
        c.drain();
        g.run_core_command(source, line);
        messages(&c.drain()).join("|")
    };
    assert_eq!(
        run(&mut g, &mut c, "worldborder get"),
        "The world border is currently 59999968 block(s) wide"
    );
    assert_eq!(
        run(&mut g, &mut c, "worldborder set 100"),
        "Set the world border to 100.0 block(s) wide"
    );
    assert_eq!(
        run(&mut g, &mut c, "worldborder set 100"),
        "Nothing changed. The world border is already that size"
    );
    assert_eq!(
        run(&mut g, &mut c, "worldborder add 50"),
        "Set the world border to 150.0 block(s) wide"
    );
    assert_eq!(
        run(&mut g, &mut c, "worldborder add 100 20s"),
        "Growing the world border to 250.0 blocks wide over 20 seconds"
    );
    assert_eq!(
        run(&mut g, &mut c, "worldborder set 0.5"),
        "World border cannot be smaller than 1 block wide"
    );
    assert_eq!(
        run(&mut g, &mut c, "worldborder set 99999999"),
        "Double must not be more than 5.9999968E7, found 9.9999999E7"
    );
    assert_eq!(
        run(&mut g, &mut c, "worldborder center 10 -20"),
        "Set the world border center to 10.00, -20.00"
    );
    assert_eq!(g.border_of(Dimension::Overworld).center_x, 10.0);
    assert_eq!(
        run(&mut g, &mut c, "worldborder center 10 -20"),
        "Nothing changed. The world border is already centered there"
    );
    assert_eq!(
        run(&mut g, &mut c, "worldborder damage amount 1.5"),
        "Set the world border damage amount to 1.50 per block"
    );
    assert_eq!(
        run(&mut g, &mut c, "worldborder damage buffer 2"),
        "Set the world border damage buffer to 2.00 block(s)"
    );
    assert_eq!(
        run(&mut g, &mut c, "worldborder warning distance 7"),
        "Set the world border warning distance to 7 block(s)"
    );
    assert_eq!(
        run(&mut g, &mut c, "worldborder warning time 200"),
        "Set the world border warning time to 10 second(s)"
    );
    let b = g.border_of(Dimension::Overworld);
    assert_eq!((b.damage_per_block, b.safe_zone, b.warning_blocks), (1.5, 2.0, 7));
    assert!(run(&mut g, &mut c, "worldborder damage amount -1").contains("must not be less"));
    // Not an op: refused.
    let mut other = survivor(&mut g, "other");
    other.drain();
    g.run_core_command(CommandSource::Player(other.uuid), "worldborder set 10");
    assert_eq!(g.border_of(Dimension::Overworld).lerp_target(), 250.0);
}

#[test]
fn clients_are_told_about_the_border_when_it_changes_and_when_they_arrive() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g, "watcher");
    c.drain();
    g.console_command("worldborder set 100");
    g.console_command("worldborder set 200 50t");
    g.console_command("worldborder center 4 5");
    g.console_command("worldborder warning time 100");
    g.console_command("worldborder warning distance 3");
    let updates = border_updates(&c.drain());
    assert!(matches!(updates[0], BorderUpdate::Size(s) if s == 100.0), "{updates:?}");
    assert!(matches!(updates[1], BorderUpdate::Lerp { old_size, new_size, ticks }
        if old_size == 100.0 && new_size == 200.0 && ticks == 50));
    assert!(matches!(updates[2], BorderUpdate::Center { x, z } if x == 4.0 && z == 5.0));
    assert!(matches!(updates[3], BorderUpdate::WarningTime(100)));
    assert!(matches!(updates[4], BorderUpdate::WarningBlocks(3)));
    // A joining player gets the whole border.
    let mut late = join(&mut g, "late", 2);
    let first = border_updates(&late.drain());
    assert!(matches!(first.first(), Some(BorderUpdate::Initialize { new_size, .. }) if *new_size == 200.0),
        "{first:?}");
}

#[test]
fn the_border_is_per_dimension() {
    let mut g = game(2, 2);
    g.console_command("execute in the_nether run worldborder set 64");
    assert_eq!(g.border_of(Dimension::Nether).size(), 64.0);
    assert!(g.border_of(Dimension::Overworld).size() > 1.0e7);
}

#[test]
fn a_player_cannot_walk_out_of_the_border() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g, "walker");
    g.console_command("worldborder set 20");
    c.drain();
    c.mv(5.0);
    step(&mut g);
    assert_eq!(player(&g, &c).position.x, 5.0);
    c.mv(15.0);
    step(&mut g);
    let p = player(&g, &c);
    assert!(p.position.x <= 10.0 - 0.3 + 1e-9, "{:?}", p.position);
    assert!(!teleports(&c.drain()).is_empty(), "the client is corrected");
}

#[test]
fn a_player_outside_the_border_takes_damage_beyond_the_buffer() {
    let mut g = game(2, 2);
    let c = survivor(&mut g, "walker");
    g.console_command("worldborder set 20");
    let i = index_of(&g, &c);
    // 2 blocks outside: inside the 5 block buffer, nothing happens.
    player_mut(&mut g, &c).position = stand(12.5, -60.0, 0.5);
    let before = player(&g, &c).health;
    g.tick_border_damage(i);
    assert_eq!(player(&g, &c).health, before);
    // 20 blocks outside with the default 0.2 damage per block: 15 * 0.2 = 3.
    player_mut(&mut g, &c).position = stand(30.5, -60.0, 0.5);
    g.tick_border_damage(i);
    let after = player(&g, &c).health;
    assert!(after < before, "{before} -> {after}");
    assert!((before - after - 3.0).abs() < 1e-3, "{before} -> {after}");
    // Damage per block 0 turns it off.
    g.console_command("worldborder damage amount 0");
    player_mut(&mut g, &c).invuln_ticks = 0;
    let kept = player(&g, &c).health;
    g.tick_border_damage(i);
    assert_eq!(player(&g, &c).health, kept);
}

#[test]
fn the_border_damage_has_its_own_cause() {
    let causes = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&causes);
    let (mut g, _) = scripted(move |_, event| {
        if let Event::PlayerDamage { cause, .. } = event {
            sink.lock().unwrap().push(*cause);
        }
    });
    let c = survivor(&mut g, "walker");
    g.console_command("worldborder set 20");
    player_mut(&mut g, &c).position = stand(30.5, -60.0, 0.5);
    let i = index_of(&g, &c);
    g.tick_border_damage(i);
    assert_eq!(causes.lock().unwrap().as_slice(), &[DamageCause::Border]);
}

#[test]
fn the_border_is_saved_and_loaded_again() {
    let state = MemState::default();
    let make = |state: &MemState| {
        game_with(
            config(2, 2),
            Arc::new(FlatGenerator),
            Box::new(NullStorage),
            Box::new(state.clone()),
        )
    };
    let mut g = make(&state);
    g.console_command("worldborder set 500");
    g.console_command("worldborder center 12 -34");
    g.console_command("worldborder damage amount 0.5");
    g.console_command("worldborder warning distance 9");
    g.console_command("worldborder set 900 1000t");
    for _ in 0..40 {
        g.tick_world_border();
    }
    g.save_borders();
    g.chunks.expect_result();
    g.chunks.io.load_ops();
    assert!(g.chunks.wait_idle());
    g.apply_results();
    let stored = state.inner.lock().unwrap().borders.get(&Dimension::Overworld).copied();
    let stored = stored.expect("the overworld border was written");
    assert_eq!((stored.center_x, stored.center_z), (12.0, -34.0));
    assert_eq!(stored.damage_per_block, 0.5);
    assert_eq!(stored.warning_blocks, 9);
    assert_eq!(stored.lerp_target, 900.0);
    assert_eq!(stored.lerp_time, 960);

    let g = make(&state);
    let b = g.border_of(Dimension::Overworld);
    assert_eq!((b.center_x, b.center_z), (12.0, -34.0));
    assert_eq!(b.lerp_ticks(), 960);
    assert_eq!(b.lerp_target(), 900.0);
    assert_eq!(b.warning_blocks, 9);
    // The other dimensions were not touched.
    assert!(g.border_of(Dimension::Nether).size() > 1.0e7);
}

#[test]
fn blocks_beyond_the_border_cannot_be_used() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g, "builder");
    g.console_command("worldborder set 20");
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:stone", 4));
    let pos = BlockPos::new(14, -61, 0);
    g.set_block(pos, blocks::default_state("minecraft:stone").unwrap());
    player_mut(&mut g, &c).position = stand(12.5, -60.0, 0.5);
    c.drain();
    let before = g.block_at(BlockPos::new(14, -60, 0));
    click(&mut g, &c, pos);
    assert_eq!(g.block_at(BlockPos::new(14, -60, 0)), before);
}

#[test]
fn the_border_stops_items_and_mobs() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "Watcher", 2);
    g.console_command("worldborder center 0 0");
    g.console_command("worldborder set 20");
    let stack = ItemStack {
        item: composter_data::items::id("minecraft:stick").unwrap(),
        count: 1,
        damage: 0,
        meta: None,
    };
    let item = g
        .spawn_item_raw(
            Position {
                x: 9.9,
                y: -59.0,
                z: 0.5,
            },
            stack,
            Velocity {
                x: 0.5,
                y: 0.0,
                z: 0.0,
            },
            0,
        )
        .expect("an item");
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let mob = g
        .spawn_mob(
            cow,
            Position {
                x: 0.5,
                y: -60.0,
                z: -9.8,
            },
        )
        .unwrap();
    g.mobs.get_mut(&mob).unwrap().velocity.z = -0.4;
    for _ in 0..10 {
        step(&mut g);
    }
    let item = &g.items[&item];
    assert!(item.position.x <= 10.0 - 0.125 + 1e-6, "{:?}", item.position);
    assert!(item.velocity.x <= 0.0);
    let cow = &g.mobs[&mob];
    assert!(cow.position.z >= -10.0 + 0.45 - 1e-6, "{:?}", cow.position);
}

#[test]
fn the_sleeping_percentage_rule_is_read_when_the_night_is_counted() {
    use composter_world::gamerules::{Rule, RuleValue};
    for (percentage, skipped) in [(50, true), (101, false)] {
        let mut g = game(4, 2);
        g.set_game_rule(Rule::PlayersSleepingPercentage, RuleValue::Int(percentage));
        let a = survivor(&mut g, "alice");
        let _b = survivor(&mut g, "bob");
        night(&mut g);
        let head = place_bed(&mut g, 4, 3);
        player_mut(&mut g, &a).position = stand(4.5, -60.0, 1.5);
        click(&mut g, &a, head);
        for _ in 0..105 {
            step(&mut g);
        }
        assert_eq!(g.world.time_of_day >= 24_000, skipped, "{percentage}%");
    }
}

#[test]
fn configured_spawn_dimension_is_only_a_fallback_for_a_bed_or_anchor() {
    let mut g = game(2, 2);
    let mut c = survivor(&mut g, "sleeper");
    night(&mut g);
    let head = place_bed(&mut g, 20, 20);
    player_mut(&mut g, &c).position = stand(20.5, -60.0, 18.5);
    click(&mut g, &c, head);
    c.send(ClientAction::StopSleeping);
    step(&mut g);
    g.console_command("execute in the_nether run setworldspawn 8 32 -4 90 -20");
    die_and_respawn(&mut g, &c);
    assert_eq!(player(&g, &c).dim, Dimension::Overworld);
    assert!((player(&g, &c).position.x - 20.5).abs() <= 2.0);
    g.set_block(head, BlockState::AIR);
    g.set_block(BlockPos::new(20, -60, 20), BlockState::AIR);
    c.drain();
    die_and_respawn(&mut g, &c);
    assert_eq!(player(&g, &c).dim, Dimension::Nether);
    assert_eq!(player(&g, &c).position, stand(8.5, 32.0, -3.5));
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::NoRespawnBlock)));

    let (mut g, mut c, anchor) = nether_with_anchor(1);
    click(&mut g, &c, anchor);
    g.console_command("execute in the_end run setworldspawn -6 64 2 -45 10");
    c.drain();
    die_and_respawn(&mut g, &c);
    assert_eq!(player(&g, &c).dim, Dimension::Nether);
    assert_eq!(anchor_charges(&mut g, anchor), Some(0));
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::Respawn { .. })));
    assert!(!updates.iter().any(|u| matches!(u, ViewUpdate::ChangeDimension(_))));
    die_and_respawn(&mut g, &c);
    assert_eq!(player(&g, &c).dim, Dimension::End);
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::NoRespawnBlock)));
}

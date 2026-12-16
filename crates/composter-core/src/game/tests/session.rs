//! Joining, views, chunks and entity fan-out between players.
//!
//! Covers the join sequence and its refusals, the asynchronous chunk pipeline as seen from a
//! view (cap on outstanding requests, nearest-first order, no leaks), time, pose flags,
//! equipment, the player list, the stage-2-only actions and the `Sync` barrier, plus movement
//! limits, chat throttling and the fan-out of entity state to observers.

use super::*;
use crate::session::{
    CHEST_SLOT, CommandInfo, EquipmentSlot, FEET_SLOT, HEAD_SLOT, JoinInfo, LEGS_SLOT, MAX_FOOD,
    MAX_HEALTH, OFFHAND_SLOT, UPDATES_CAPACITY,
};

// ---- helpers (private to this file) ----

fn moves(updates: &[ViewUpdate]) -> Vec<(i32, Position, Rotation, bool)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntityMove {
                entity_id,
                position,
                rotation,
                on_ground,
            } => Some((*entity_id, *position, *rotation, *on_ground)),
            _ => None,
        })
        .collect()
}

fn swings(updates: &[ViewUpdate]) -> Vec<i32> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntitySwing { entity_id, .. } => Some(*entity_id),
            _ => None,
        })
        .collect()
}

fn flags(updates: &[ViewUpdate]) -> Vec<(i32, bool, bool)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntityFlags {
                entity_id,
                sneaking,
                sprinting,
                ..
            } => Some((*entity_id, *sneaking, *sprinting)),
            _ => None,
        })
        .collect()
}

fn equips(updates: &[ViewUpdate]) -> Vec<(i32, EquipmentSlot, Option<ItemStack>)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntityEquipment {
                entity_id,
                slot,
                item,
            } => Some((*entity_id, *slot, item.clone())),
            _ => None,
        })
        .collect()
}

fn time_updates(updates: &[ViewUpdate]) -> Vec<(u64, u64)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Time {
                world_age,
                time_of_day,
                ..
            } => Some((*world_age, *time_of_day)),
            _ => None,
        })
        .collect()
}

fn without_time(updates: Vec<ViewUpdate>) -> Vec<ViewUpdate> {
    updates
        .into_iter()
        .filter(|u| !matches!(u, ViewUpdate::Time { .. }))
        .collect()
}

fn list_updates(updates: &[ViewUpdate]) -> Vec<(Uuid, GameMode, Option<String>)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::PlayerListUpdate {
                uuid,
                game_mode,
                display_name,
            } => Some((*uuid, *game_mode, display_name.clone())),
            _ => None,
        })
        .collect()
}

fn look(c: &Client, yaw: f32, pitch: f32) {
    c.send(ClientAction::Move {
        position: None,
        rotation: Some(Rotation { yaw, pitch }),
        on_ground: true,
    });
}

fn at(x: f64) -> Position {
    Position {
        x,
        y: -60.0,
        z: 0.5,
    }
}

fn no_rotation() -> Rotation {
    Rotation {
        yaw: 0.0,
        pitch: 0.0,
    }
}

/// Alice joins first, Bob second; both loaded, queues drained after the spawns happened.
fn two_players(g: &mut Game) -> (Client, Client) {
    let mut a = loaded(g, "alice", 2);
    let mut b = loaded(g, "bob", 2);
    step(g);
    a.drain();
    b.drain();
    (a, b)
}

/// Joined and loaded, view complete, but the queue is not drained.
fn loaded_keep(g: &mut Game, name: &str, view_distance: u8) -> Client {
    let c = join(g, name, view_distance);
    c.send(ClientAction::Loaded);
    settle(g);
    c
}

/// Asks to join without waiting for anything: the answer of the first phase only.
fn request_join(
    g: &mut Game,
    name: &str,
    uuid: Uuid,
    view_distance: u8,
) -> Result<Client, JoinError> {
    let (reply, mut rx) = oneshot::channel();
    g.join(JoinRequest {
        address: None,
        profile: profile(name, uuid),
        view_distance,
        reply,
    });
    let connection = rx.try_recv().expect("the core answers at once")?;
    Ok(Client {
        uuid,
        actions: connection.actions,
        updates: connection.updates,
    })
}

/// Joins several players "at once": every request is made before the player data is applied,
/// so the I/O thread never has a chunk job queued ahead of a player read.
fn join_all(g: &mut Game, players: &[(&str, u8)]) -> Vec<Client> {
    let clients: Vec<Client> = players
        .iter()
        .map(|(name, vd)| request_join(g, name, fresh_uuid(), *vd).expect("join accepted"))
        .collect();
    assert!(g.chunks.wait_idle());
    g.apply_results();
    clients
}

/// A game with the real limits over in-memory storage.
fn mem_game(cfg: CoreConfig, storage: &MemStorage, state: &MemState) -> Game {
    let mut g = game_with(
        cfg,
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(state.clone()),
    );
    g.chunk_load_cap = MAX_OUTSTANDING_CHUNKS;
    g.per_packet_moves = false;
    g
}

/// Opens a gate when dropped, so a failing test does not hang while the game shuts down.
struct Reopen(Gate);

impl Drop for Reopen {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// Every viewer registration belongs to a chunk some player has or has asked for, and the
/// other way round.
fn assert_no_leak(g: &Game) {
    let held: usize = g
        .players
        .iter()
        .map(|p| p.sent_chunks.len() + p.pending_chunks.len())
        .sum();
    assert_eq!(
        g.chunks.total_viewers(),
        held as u64,
        "viewer registrations"
    );
}

fn dist2(pos: ChunkPos, center: ChunkPos) -> i32 {
    let (dx, dz) = (pos.x - center.x, pos.z - center.z);
    dx * dx + dz * dz
}

fn is_sorted_nearest_first(loads: &[ChunkPos], center: ChunkPos) -> bool {
    loads
        .windows(2)
        .all(|w| dist2(w[0], center) <= dist2(w[1], center))
}

/// The updates about a view, nothing else.
fn view_only(updates: &[ViewUpdate]) -> Vec<&ViewUpdate> {
    updates
        .iter()
        .filter(|u| {
            matches!(
                u,
                ViewUpdate::ViewDistance(_)
                    | ViewUpdate::CenterChunk(_)
                    | ViewUpdate::ChunkLoad(_)
                    | ViewUpdate::ChunkUnload(_)
            )
        })
        .collect()
}

// ---- smoke tests ----

#[test]
fn smoke_two_players_see_each_other() {
    let mut g = game(3, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = join(&mut g, "bob", 2);
    b.send(ClientAction::Loaded);
    settle(&mut g);
    assert_eq!(g.players.len(), 2);
    let a_updates = a.drain();
    assert_eq!(spawn_ids(&a_updates).len(), 1);
    let b_updates = b.drain();
    assert!(matches!(b_updates[0], ViewUpdate::Join(_)));
    assert_eq!(chunk_loads(&b_updates).len(), 25);
}

#[test]
fn smoke_survival_break_drops_an_item_that_is_picked_up() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "alice", 2);
    // Dirt next to the player at y = -62 (flat world, grass at -61).
    let pos = BlockPos::new(1, -61, 0);
    assert_eq!(g.block_at(pos), Some(BlockState::GRASS_BLOCK));
    c.send(ClientAction::DigStart {
        pos,
        face: Face::Up,
    });
    step(&mut g);
    for _ in 0..40 {
        step(&mut g);
    }
    c.send(ClientAction::DigFinish {
        pos,
        face: Face::Up,
    });
    step(&mut g);
    let updates = c.drain();
    assert_eq!(block_changes(&updates), vec![(pos, BlockState::AIR)]);
    assert_eq!(g.items.len(), 1, "grass drops dirt");
    for _ in 0..80 {
        step(&mut g);
    }
    assert!(g.items.is_empty(), "picked up");
    let updates = c.drain();
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::ItemPickup { .. }))
    );
    assert!(player(&g, &c).inventory.iter().flatten().count() == 1);
}

// ---- movement limits ----

#[test]
fn coordinates_are_clamped_like_vanilla() {
    let p = clamp_position(Position {
        x: 1.0e9,
        y: -5.0e9,
        z: -1.0e12,
    });
    assert_eq!((p.x, p.y, p.z), (3.0e7, -2.0e7, -3.0e7));
    let q = clamp_position(Position {
        x: 12.5,
        y: -60.0,
        z: -7.0,
    });
    assert_eq!((q.x, q.y, q.z), (12.5, -60.0, -7.0));

    // A far-away request is clamped and then still too far from the player: rejected.
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    c.mv(1.0e9);
    step(&mut g);
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Teleport { .. }))
    );
    assert_eq!(player(&g, &c).position, CoreConfig::default().spawn);
}

#[test]
fn too_fast_move_is_answered_with_one_teleport_back() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    let spawn = CoreConfig::default().spawn;
    c.mv(50.0);
    c.mv(60.0);
    c.mv(5.0); // fine: measured from the last accepted position, not the rejected ones
    step(&mut g);
    assert_eq!(teleports(&c.drain()), vec![spawn]);
    assert_eq!(player(&g, &c).position.x, 5.0);
}

#[test]
fn real_move_limit_is_measured_from_the_tick_start_with_a_burst_allowance() {
    // The real rule: distance from the position at the start of the tick, squared <= 100 per
    // movement packet of the tick, the factor counting up to 5 and then falling back to 1.
    let mut g = strict_game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    let origin = player(&g, &c).position.x;

    // One packet 9 blocks away: fine. The second one 12 blocks from the origin: allowed by the
    // factor 2 even though it is more than 10 blocks from where the tick started.
    c.mv(origin + 9.0);
    c.mv(origin + 12.0);
    step(&mut g);
    assert!(teleports(&c.drain()).is_empty());
    assert_eq!(player(&g, &c).position.x, origin + 12.0);

    // From the 6th packet of a tick the factor is 1 again.
    let origin = player(&g, &c).position.x;
    for _ in 0..5 {
        c.mv(origin + 1.0);
    }
    c.mv(origin + 12.0);
    step(&mut g);
    let updates = c.drain();
    assert_eq!(teleports(&updates).len(), 1, "the 6th packet is too far");
    assert_eq!(player(&g, &c).position.x, origin + 1.0);

    // A fresh tick measures from the new position again.
    c.mv(origin + 10.0);
    step(&mut g);
    assert!(teleports(&c.drain()).is_empty());
    assert_eq!(player(&g, &c).position.x, origin + 10.0);
}

#[test]
fn non_finite_movement_is_ignored() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    let before = player(&g, &c).position;
    for position in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        c.send(ClientAction::Move {
            position: Some(Position {
                x: position,
                y: -60.0,
                z: 0.5,
            }),
            rotation: None,
            on_ground: true,
        });
    }
    c.send(ClientAction::Move {
        position: None,
        rotation: Some(Rotation {
            yaw: f32::NAN,
            pitch: 0.0,
        }),
        on_ground: true,
    });
    step(&mut g);
    assert_eq!(player(&g, &c).position, before);
    assert_eq!(player(&g, &c).rotation, no_rotation());
    assert_eq!(g.players.len(), 1);
    assert!(teleports(&c.drain()).is_empty());
}

#[test]
fn movement_before_loaded_is_not_accepted() {
    let mut g = game(2, 4);
    let mut c = join(&mut g, "alice", 2);
    c.mv(5.0);
    settle(&mut g);
    assert_eq!(player(&g, &c).position, CoreConfig::default().spawn);
    c.send(ClientAction::Loaded);
    c.mv(5.0);
    step(&mut g);
    assert_eq!(player(&g, &c).position.x, 5.0);
    c.drain();
}

#[test]
fn action_cap_does_not_starve_other_players() {
    let mut g = game(3, 4);
    let mut flooder = loaded(&mut g, "flood", 2);
    let mut other = loaded(&mut g, "other", 2);
    flooder.drain();
    other.drain();
    for _ in 0..MAX_ACTIONS_PER_TICK + 10 {
        flooder.send(ClientAction::Loaded);
    }
    flooder.send(ClientAction::Chat("late".into()));
    other.send(ClientAction::Chat("prompt".into()));

    step(&mut g);
    assert!(
        other
            .drain()
            .iter()
            .any(|u| is_message(u, "<other> prompt"))
    );
    assert!(
        !flooder
            .drain()
            .iter()
            .any(|u| is_message(u, "<flood> late")),
        "beyond the cap: still queued"
    );
    step(&mut g);
    assert!(other.drain().iter().any(|u| is_message(u, "<flood> late")));
}

// ---- views and the chunk cache ----

#[test]
fn view_is_updated_once_per_tick() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    // Four moves cross two chunk borders within one tick.
    c.walk_to(0.5, 32.5);
    settle(&mut g);
    let updates = c.drain();
    let centers: Vec<_> = updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::CenterChunk(p) => Some(*p),
            _ => None,
        })
        .collect();
    assert_eq!(centers, vec![ChunkPos { x: 2, z: 0 }]);
    assert_eq!(
        (chunk_unloads(&updates).len(), chunk_loads(&updates).len()),
        (10, 10),
        "one 2-column shift only"
    );
    assert_no_leak(&g);
}

#[test]
fn cache_shrinks_when_players_leave_or_move_away() {
    let mut g = game(3, 4);
    let a = loaded(&mut g, "alice", 2);
    assert_eq!(g.chunks.len(), 25);
    let b = loaded(&mut g, "bob", 2);
    assert_eq!(g.chunks.len(), 25, "shared chunks are cached once");
    assert_no_leak(&g);

    // Alice walks far away: her old view is dropped only where Bob does not look.
    a.walk_to(0.5, 400.5);
    settle(&mut g);
    assert_eq!(g.chunks.len(), 50);
    assert_no_leak(&g);

    a.send(ClientAction::Disconnected);
    step(&mut g);
    assert_eq!(g.chunks.len(), 25);
    assert_no_leak(&g);
    drop(b);
    step(&mut g);
    assert_eq!(g.chunks.len(), 0);
    assert_eq!(g.chunks.total_viewers(), 0);
    assert_eq!(g.chunks.outstanding_jobs(), 0);
}

#[test]
fn cache_stays_bounded_while_wandering() {
    let mut g = game(1, 4);
    let c = loaded(&mut g, "alice", 2);
    for n in 1..=100 {
        c.mv(0.5 + 8.0 * f64::from(n));
        step(&mut g);
        assert!(g.chunks.len() <= 25 + 10, "len {}", g.chunks.len());
        assert_no_leak(&g);
    }
}

#[test]
fn view_distance_update_precedes_chunk_changes() {
    let mut g = game(2, 8);
    let mut c = loaded(&mut g, "alice", 2);
    c.send(ClientAction::ViewDistance(4));
    c.mv(8.0);
    c.mv(16.5);
    settle(&mut g);
    let updates = c.drain();
    let view = view_only(&updates);
    assert!(matches!(view[0], ViewUpdate::ViewDistance(4)));
    assert!(matches!(
        view[1],
        ViewUpdate::CenterChunk(ChunkPos { x: 1, z: 0 })
    ));
    assert!(
        view[2..]
            .iter()
            .all(|u| matches!(u, ViewUpdate::ChunkUnload(_) | ViewUpdate::ChunkLoad(_)))
    );
    // 81 wanted around (1, 0); all 25 chunks of the old view are still inside it.
    assert_eq!(chunk_loads(&updates).len(), 81 - 25);
    assert!(chunk_unloads(&updates).is_empty());
    assert_no_leak(&g);

    // An unchanged effective distance sends nothing; a larger request is clamped to the
    // configured maximum.
    c.send(ClientAction::ViewDistance(4));
    step(&mut g);
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::ViewDistance(_)))
    );
    c.send(ClientAction::ViewDistance(100));
    c.send(ClientAction::ViewDistance(8));
    settle(&mut g);
    let distances: Vec<u8> = c
        .drain()
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::ViewDistance(d) => Some(*d),
            _ => None,
        })
        .collect();
    assert_eq!(distances, vec![8], "clamped to 8, then unchanged");
    assert_eq!(player(&g, &c).view_distance, 8);
}

#[test]
fn view_distance_below_the_minimum_is_raised() {
    let mut g = game(1, 8);
    let mut c = loaded(&mut g, "alice", 0);
    assert_eq!(player(&g, &c).view_distance, MIN_VIEW_DISTANCE);
    c.send(ClientAction::ViewDistance(1));
    settle(&mut g);
    assert!(c.drain().is_empty(), "already at the minimum");
    assert_eq!(player(&g, &c).sent_chunks.len(), 25);
}

#[test]
fn chat_spam_is_kicked() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    // Empty and over-long messages are ignored and cost nothing.
    c.send(ClientAction::Chat(String::new()));
    c.send(ClientAction::Chat("x".repeat(MAX_CHAT_CHARS + 1)));
    for _ in 0..10 {
        c.send(ClientAction::Chat("hi".into()));
    }
    step(&mut g);
    let updates = c.drain();
    assert_eq!(
        updates
            .iter()
            .filter(|u| is_message(u, "<alice> hi"))
            .count(),
        10
    );
    assert_eq!(g.players.len(), 1);

    // The score decays one point per tick: the next message is the 11th without enough decay.
    c.send(ClientAction::Chat("hi".into()));
    step(&mut g);
    assert_eq!(disconnects(&c.drain()), vec!["Kicked for spamming"]);
    assert!(g.players.is_empty());
    assert_eq!(g.shared.player_count.load(Ordering::Relaxed), 0);
    assert_no_leak(&g);
}

#[test]
fn chat_at_a_moderate_rate_is_fine() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    for _ in 0..50 {
        c.send(ClientAction::Chat("hi".into()));
        for _ in 0..20 {
            step(&mut g);
        }
    }
    assert_eq!(g.players.len(), 1);
    assert_eq!(
        c.drain()
            .iter()
            .filter(|u| is_message(u, "<alice> hi"))
            .count(),
        50
    );
}

#[test]
fn full_update_queue_removes_the_player() {
    let mut g = game(2, 32);
    let mut stuck = join(&mut g, "stuck", 2);
    let mut other = loaded(&mut g, "other", 2);
    stuck.send(ClientAction::Loaded);
    settle(&mut g);
    // `stuck` never reads its updates; whole-view swaps at the largest view distance flood
    // the queue (every swap is thousands of chunk updates).
    for round in 0..8 {
        stuck.send(ClientAction::ViewDistance(if round % 2 == 0 {
            32
        } else {
            2
        }));
        settle(&mut g);
        if g.players.len() == 1 {
            break;
        }
    }
    assert_eq!(g.players.len(), 1, "stuck player removed");
    assert_eq!(g.players[0].profile.name, "other");
    assert_eq!(g.shared.player_count.load(Ordering::Relaxed), 1);
    // The tick kept serving the healthy player and released the removed one's chunks.
    other.send(ClientAction::Chat("still here".into()));
    step(&mut g);
    assert!(
        other
            .drain()
            .iter()
            .any(|u| is_message(u, "<other> still here"))
    );
    settle(&mut g);
    assert_eq!(g.chunks.len(), 25);
    assert_no_leak(&g);
    assert_eq!(g.chunks.outstanding_jobs(), 0);
    // The removed player's channel is closed from the core side.
    while stuck.updates.try_recv().is_ok() {}
    assert!(matches!(
        stuck.updates.try_recv(),
        Err(TryRecvError::Disconnected)
    ));
}

#[test]
fn a_flood_of_broadcasts_removes_only_the_player_who_does_not_read() {
    let mut g = game(2, 4);
    let mut stuck = loaded(&mut g, "stuck", 2);
    let mut other = loaded(&mut g, "other", 2);
    let mut sent = 0;
    while g.players.iter().all(|p| !p.closing) {
        for _ in 0..100 {
            g.broadcast_message("flood");
        }
        sent += 100;
        other.drain(); // the healthy player keeps up
        assert!(sent <= UPDATES_CAPACITY + 200, "the queue is bounded");
    }
    step(&mut g);
    assert_eq!(g.players.len(), 1);
    assert_eq!(g.players[0].profile.name, "other");
    assert_eq!(g.shared.player_count.load(Ordering::Relaxed), 1);
    assert_eq!(
        despawned(&other.drain()).len(),
        1,
        "the removed player is despawned"
    );
    // Its queue holds what fitted and is then closed; the core never blocked.
    let mut held = 0;
    while let Ok(update) = stuck.updates.try_recv() {
        held += usize::from(is_message(&update, "flood"));
    }
    assert!(held > 0 && held <= UPDATES_CAPACITY);
    assert!(matches!(
        stuck.updates.try_recv(),
        Err(TryRecvError::Disconnected)
    ));
    assert_no_leak(&g);
}

// ---- join ----

#[test]
fn join_info_carries_world_facts() {
    let state = MemState::default();
    let op_uuid = fresh_uuid();
    state.inner.lock().unwrap().ops.push(OpEntry {
        uuid: op_uuid,
        name: "boss".into(),
    });
    let mut cfg = config(5, 6);
    cfg.seed = 987_654_321;
    cfg.spawn = Position {
        x: 5.5,
        y: -60.0,
        z: -3.5,
    };
    cfg.default_game_mode = GameMode::Creative;
    cfg.simulation_distance = 7;
    let mut g = mem_game(cfg, &MemStorage::default(), &state);
    g.world.age = 123_456;
    g.world.weather.rain_level = 0.75;
    g.world.weather.thunder_level = 0.25;

    let mut c = join_as(&mut g, "alice", fresh_uuid(), 2);
    let Some(ViewUpdate::Join(info)) = c.drain().into_iter().next() else {
        panic!("expected Join")
    };
    assert_eq!(
        info,
        JoinInfo {
            world_age: 123_456,
            default_game_mode: GameMode::Creative,
            rain_level: 0.75,
            thunder_level: 0.25,
            flying: false,
            hardcore: false,
            difficulty: Default::default(),
            spawn_dimension: composter_world::Dimension::Overworld,
            spawn_rotation: Default::default(),
            entity_id: player(&g, &c).entity_id,
            game_mode: GameMode::Creative,
            dimension: "minecraft:overworld".into(),
            levels: vec![
                "minecraft:overworld".into(),
                "minecraft:the_nether".into(),
                "minecraft:the_end".into(),
            ],
            position: Position {
                x: 5.5,
                y: -60.0,
                z: -3.5
            },
            rotation: no_rotation(),
            view_distance: 2,
            simulation_distance: 7,
            max_players: 5,
            spawn: (5, -60, -4),
            sea_level: -63,
            is_flat: true,
            seed: 987_654_321,
            op: false,
            rules: g.world.rules.clone(),
        }
    );

    // An operator is told so; a request above the maximum and one below the minimum are
    // clamped.
    let mut boss = join_as(&mut g, "boss", op_uuid, 50);
    let Some(ViewUpdate::Join(info)) = boss.drain().into_iter().next() else {
        panic!("expected Join")
    };
    assert!(info.op);
    assert_eq!(info.view_distance, 6);
    assert_ne!(
        info.entity_id,
        player(&g, &c).entity_id,
        "entity ids are unique"
    );
    let mut low = join_as(&mut g, "low", fresh_uuid(), 0);
    let Some(ViewUpdate::Join(info)) = low.drain().into_iter().next() else {
        panic!("expected Join")
    };
    assert_eq!(info.view_distance, MIN_VIEW_DISTANCE);
}

#[test]
fn join_info_and_time_come_from_stored_world_data() {
    let state = MemState::default();
    state.inner.lock().unwrap().world = Some(WorldData {
        seed: 42,
        spawn: Position {
            x: 1.5,
            y: -60.0,
            z: 1.5,
        },
        world_age: 19,
        next_tick_order: 0,
        time_of_day: 5,
        clock: Default::default(),
        spawn_dimension: "minecraft:overworld".into(),
        spawn_rotation: Default::default(),
        difficulty: Default::default(),
        difficulty_locked: false,
        hardcore: None,
        weather: Default::default(),
        end_fight: Default::default(),
        game_rules: Default::default(),
        scoreboard: Default::default(),
        bossbars: Default::default(),
        maps: Vec::new(),
        map_last_id: None,
        wandering_trader: None,
        raids: None,
        scheduled_events: None,
        datapacks: None,
    });
    let mut g = mem_game(config(2, 4), &MemStorage::default(), &state);
    let mut c = join_as(&mut g, "alice", fresh_uuid(), 2);
    let updates = c.drain();
    let ViewUpdate::Join(info) = &updates[0] else {
        panic!("expected Join")
    };
    assert_eq!((info.seed, info.spawn), (42, (1, -60, 1)));
    assert_eq!(info.position.x, 1.5);
    assert_eq!(time_updates(&updates), vec![(19, 5)]);
    // The next tick makes it 20: the periodic broadcast.
    step(&mut g);
    assert_eq!(time_updates(&c.drain()), vec![(20, 6)]);
}

#[test]
fn join_sends_the_initial_state_in_order_before_the_first_chunk() {
    let state = MemState::default();
    let uuid = fresh_uuid();
    state.inner.lock().unwrap().players.insert(
        uuid,
        PlayerData {
            attributes: Vec::new(),
            stats: Default::default(),
            flying: false,
            dimension: Default::default(),
            effects: Vec::new(),
            respawn: None,
            time_since_rest: 0,
            seen_credits: false,
            warden_spawn_tracker: Default::default(),
            shoulder_entities: Default::default(),
            ender_items: Vec::new(),
            advancements: Default::default(),
            bedrock_fog: Vec::new(),
        recipe_book: Default::default(),
            experience: Default::default(),
            position: Position {
                x: 10.5,
                y: -60.0,
                z: 3.5,
            },
            rotation: Rotation {
                yaw: 30.0,
                pitch: 5.0,
            },
            game_mode: GameMode::Creative,
            health: 15.0,
            air_supply: composter_world::persist::MAX_AIR_SUPPLY,
            ticks_frozen: 0,
            food: 12,
            saturation: 3.0,
            held_slot: 3,
            // Deliberately not in slot order.
            inventory: vec![
                (40, stack("minecraft:torch", 1)),
                (3, stack("minecraft:dirt", 2)),
                (38, stack("minecraft:iron_chestplate", 1)),
                (0, stack("minecraft:stone", 5)),
            ],
        },
    );
    let mut g = mem_game(config(2, 4), &MemStorage::default(), &state);
    g.set_commands(vec![CommandInfo {
        name: "home".into(),
        description: "go home".into(),
        is_extension: true,
        requires_permission: false,
    }]);
    let mut c = join_as(&mut g, "alice", uuid, 2);
    c.send(ClientAction::Loaded);
    settle(&mut g);
    let updates = c.drain();

    let ViewUpdate::Join(info) = &updates[0] else {
        panic!("Join is the first update")
    };
    assert_eq!(info.game_mode, GameMode::Creative);
    assert_eq!(info.position.x, 10.5);
    assert_eq!((info.rotation.yaw, info.rotation.pitch), (30.0, 5.0));
    match &updates[1] {
        ViewUpdate::Commands(commands) => {
            assert!(commands.iter().any(|c| c.name == "home"));
            assert!(commands.iter().any(|c| c.name == "list"));
            assert!(!commands.iter().any(|c| c.name == "stop"));
        }
        other => panic!("expected Commands, got {other:?}"),
    }
    assert!(matches!(
        updates[2],
        ViewUpdate::Time {
            world_age: 0,
            time_of_day: 0,
            ..
        }
    ));
    assert!(matches!(
        updates[3],
        ViewUpdate::Health {
            health,
            food: 12,
            saturation,
        } if health == 15.0 && saturation == 3.0
    ));
    assert!(matches!(updates[4], ViewUpdate::HeldSlot(3)));
    // One SetSlot per non-empty slot, in slot order, right after.
    let expected = vec![
        (Slot::Inventory(0), some_stack("minecraft:stone", 5)),
        (Slot::Inventory(3), some_stack("minecraft:dirt", 2)),
        (
            Slot::Inventory(38),
            some_stack("minecraft:iron_chestplate", 1),
        ),
        (Slot::Inventory(40), some_stack("minecraft:torch", 1)),
    ];
    assert_eq!(set_slots(&updates), expected);
    for (n, u) in updates[5..9].iter().enumerate() {
        assert!(
            matches!(u, ViewUpdate::SetSlot { slot, .. } if *slot == expected[n].0),
            "update {} is the SetSlot of {:?}",
            5 + n,
            expected[n].0
        );
    }
    // Everything above precedes the first chunk (and the centre chunk comes before it too).
    let first_chunk = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::ChunkLoad(_)))
        .expect("chunks follow");
    assert!(first_chunk >= 9);
    let center = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::CenterChunk(_)))
        .expect("centre chunk");
    assert!(center < first_chunk);
    // Nothing of the initial state is repeated later.
    assert_eq!(set_slots(&updates).len(), 4);
    assert_eq!(
        updates
            .iter()
            .filter(|u| matches!(u, ViewUpdate::Join(_)))
            .count(),
        1
    );
}

#[test]
fn a_fresh_player_gets_no_slot_updates_and_full_health_at_join() {
    let mut g = game(1, 2);
    let mut c = join(&mut g, "alice", 2);
    let updates = c.drain();
    assert!(set_slots(&updates).is_empty());
    assert!(matches!(
        updates[3],
        ViewUpdate::Health {
            health,
            food: MAX_FOOD,
            ..
        } if health == MAX_HEALTH
    ));
    assert!(matches!(updates[4], ViewUpdate::HeldSlot(0)));
}

#[test]
fn a_login_refused_by_the_extension_never_creates_a_player() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_in_handler = Arc::clone(&seen);
    let (mut g, log) = scripted(move |api, event| {
        if let Event::PlayerLogin { profile, refuse } = event {
            seen_in_handler
                .lock()
                .unwrap()
                .push(api.online_players().len());
            if profile.name == "bad" {
                *refuse = Some("go away".into());
            }
        }
    });
    let uuid = fresh_uuid();
    let refused = try_join_as(&mut g, "bad", uuid, 2);
    assert_eq!(refused.err(), Some(JoinError::Refused("go away".into())));
    assert!(g.players.is_empty());
    assert!(g.pending_joins.is_empty());
    assert_eq!(g.chunks.outstanding_jobs(), 0, "nothing was requested");
    assert_eq!(g.shared.player_count.load(Ordering::Relaxed), 0);
    step(&mut g);
    assert!(g.players.is_empty());
    assert_eq!(count(&log, "join"), 0);
    assert_eq!(count(&log, "quit"), 0);

    // The refusal leaves no trace: the same identity may log in again, and the refused login
    // did not use up a slot.
    let mut c = try_join_as(&mut g, "good", uuid, 2).expect("accepted");
    settle(&mut g);
    assert_eq!(g.players.len(), 1);
    assert!(matches!(c.drain()[0], ViewUpdate::Join(_)));
    assert_eq!(count(&log, "login"), 2);
    assert_eq!(count(&log, "join"), 1);
    // The player was not online yet while the login event ran.
    assert_eq!(*seen.lock().unwrap(), vec![0, 0]);
}

#[test]
fn duplicate_login_is_refused_even_while_the_first_join_reads_player_data() {
    let state = MemState::default();
    let gate = state.gate.clone();
    let mut g = mem_game(config(4, 4), &MemStorage::default(), &state);
    gate.close();
    let _reopen = Reopen(gate.clone());

    let uuid = fresh_uuid();
    let mut first = request_join(&mut g, "alice", uuid, 2).expect("accepted");
    assert!(g.players.is_empty(), "the player data is still being read");
    assert_eq!(g.pending_joins.len(), 1);
    let second = request_join(&mut g, "alice2", uuid, 2);
    assert_eq!(second.err(), Some(JoinError::DuplicateLogin));
    assert_eq!(g.pending_joins.len(), 1);

    gate.open();
    settle(&mut g);
    assert_eq!(g.players.len(), 1);
    assert_eq!(g.players[0].profile.name, "alice");
    assert!(matches!(first.drain()[0], ViewUpdate::Join(_)));
    let third = request_join(&mut g, "alice3", uuid, 2);
    assert_eq!(third.err(), Some(JoinError::DuplicateLogin), "still online");

    // Once the player is gone the identity is free again.
    first.send(ClientAction::Disconnected);
    step(&mut g);
    assert!(g.players.is_empty());
    let _again = request_join(&mut g, "alice4", uuid, 2).expect("accepted");
    settle(&mut g);
    assert_eq!(g.players.len(), 1);
}

#[test]
fn server_full_counts_the_joins_that_are_still_reading_player_data() {
    let state = MemState::default();
    let gate = state.gate.clone();
    let mut g = mem_game(config(2, 4), &MemStorage::default(), &state);
    gate.close();
    let _reopen = Reopen(gate.clone());

    let a = request_join(&mut g, "a", fresh_uuid(), 2).expect("accepted");
    let b = request_join(&mut g, "b", fresh_uuid(), 2).expect("accepted");
    assert!(g.players.is_empty());
    let c = request_join(&mut g, "c", fresh_uuid(), 2);
    assert_eq!(c.err(), Some(JoinError::ServerFull));

    gate.open();
    settle(&mut g);
    assert_eq!(g.players.len(), 2);
    assert_eq!(g.shared.player_count.load(Ordering::Relaxed), 2);
    let d = request_join(&mut g, "d", fresh_uuid(), 2);
    assert_eq!(d.err(), Some(JoinError::ServerFull));

    // A free slot is usable again as soon as somebody leaves.
    a.send(ClientAction::Disconnected);
    step(&mut g);
    let e = request_join(&mut g, "e", fresh_uuid(), 2).expect("accepted");
    settle(&mut g);
    assert_eq!(g.players.len(), 2);
    drop((b, e));
}

#[test]
fn a_frontend_that_gives_up_during_the_player_data_read_leaves_no_player() {
    let state = MemState::default();
    let gate = state.gate.clone();
    let mut g = mem_game(config(2, 4), &MemStorage::default(), &state);
    gate.close();
    let _reopen = Reopen(gate.clone());

    let c = request_join(&mut g, "alice", fresh_uuid(), 2).expect("accepted");
    drop(c);
    gate.open();
    settle(&mut g);
    assert!(g.players.is_empty());
    assert!(g.pending_joins.is_empty());
    assert_eq!(g.shared.player_count.load(Ordering::Relaxed), 0);
    assert_eq!(g.chunks.len(), 0);
    assert_eq!(g.chunks.total_viewers(), 0);
}

// ---- the asynchronous chunk pipeline in the view ----

#[test]
fn outstanding_chunk_requests_never_exceed_the_cap() {
    let mut g = strict_game(2, 10);
    let mut c = join(&mut g, "alice", 10);
    c.send(ClientAction::Loaded);
    let mut ticks = 0;
    let mut most = 0;
    loop {
        for p in &g.players {
            assert!(
                p.pending_chunks.len() <= MAX_OUTSTANDING_CHUNKS,
                "{} requested and not sent",
                p.pending_chunks.len()
            );
            most = most.max(p.pending_chunks.len());
        }
        assert_no_leak(&g);
        if ticks > 0 && !busy(&g) {
            break;
        }
        assert!(ticks < 400, "the view completes");
        step(&mut g);
        ticks += 1;
    }
    assert_eq!(most, MAX_OUTSTANDING_CHUNKS, "the cap is reached");
    assert!(ticks > 1, "441 chunks do not arrive in one tick");
    let p = player(&g, &c);
    assert_eq!(p.sent_chunks.len(), 21 * 21);
    assert!(p.pending_chunks.is_empty());
    assert_eq!(chunk_loads(&c.drain()).len(), 21 * 21);
    assert_eq!(g.chunks.outstanding_jobs(), 0);
}

#[test]
fn chunks_arrive_nearest_first_over_a_whole_join() {
    let mut g = strict_game(1, 6);
    let mut c = join(&mut g, "alice", 6);
    c.send(ClientAction::Loaded);
    settle(&mut g);
    let loads = chunk_loads(&c.drain());
    assert_eq!(loads.len(), 13 * 13);
    let distinct: HashSet<_> = loads.iter().copied().collect();
    assert_eq!(distinct.len(), loads.len(), "no chunk twice");
    assert_eq!(
        loads[0],
        ChunkPos { x: 0, z: 0 },
        "the chunk under the player first"
    );
    assert!(is_sorted_nearest_first(&loads, ChunkPos { x: 0, z: 0 }));
}

#[test]
fn chunks_after_a_long_teleport_arrive_nearest_first_around_the_new_centre() {
    let mut g = strict_game(1, 5);
    let mut c = loaded(&mut g, "alice", 5);
    let far = Position {
        x: 1600.5,
        y: -60.0,
        z: -800.5,
    };
    assert!(g.teleport(c.uuid, far, no_rotation()));
    settle(&mut g);
    let updates = c.drain();
    let new_center = far.chunk();
    let loads = chunk_loads(&updates);
    assert_eq!(loads.len(), 11 * 11);
    assert!(is_sorted_nearest_first(&loads, new_center));
    assert_eq!(
        chunk_unloads(&updates).len(),
        11 * 11,
        "the old view is dropped at once"
    );
    assert_eq!(g.chunks.len(), 11 * 11);
    assert_no_leak(&g);
}

#[test]
fn a_player_who_leaves_with_chunks_pending_leaks_nothing() {
    let storage = MemStorage::default();
    let gate = storage.gate.clone();
    let mut g = mem_game(config(2, 4), &storage, &MemState::default());
    gate.close(); // the I/O thread holds at the first chunk it is asked for
    let _reopen = Reopen(gate.clone());

    let c = join(&mut g, "alice", 4);
    let p = player(&g, &c);
    assert_eq!(p.pending_chunks.len(), MAX_OUTSTANDING_CHUNKS);
    assert!(p.sent_chunks.is_empty());
    assert_no_leak(&g);

    c.send(ClientAction::Disconnected);
    g.tick(); // no waiting: the I/O thread is held
    assert!(g.players.is_empty());
    assert_eq!(g.chunks.total_viewers(), 0, "the requests were withdrawn");

    gate.open();
    assert!(g.chunks.wait_idle());
    assert_eq!(
        g.chunks.len(),
        0,
        "a chunk nobody asks for any more is not inserted when it arrives"
    );
    assert_eq!(g.chunks.outstanding_jobs(), 0);
    g.tick();
    assert_eq!(g.chunks.len(), 0);
    assert_no_leak(&g);
}

#[test]
fn a_teleport_before_the_pending_chunks_arrive_leaks_nothing() {
    let storage = MemStorage::default();
    let gate = storage.gate.clone();
    let mut g = mem_game(config(2, 4), &storage, &MemState::default());
    gate.close();
    let _reopen = Reopen(gate.clone());

    let mut c = join(&mut g, "alice", 3); // 49 chunks, 32 may be requested
    assert_eq!(player(&g, &c).pending_chunks.len(), MAX_OUTSTANDING_CHUNKS);

    // Away to another place, then back before anything has arrived.
    let far = Position {
        x: 1600.5,
        y: -60.0,
        z: 0.5,
    };
    assert!(g.teleport(c.uuid, far, no_rotation()));
    g.tick();
    {
        let p = player(&g, &c);
        assert_eq!(p.center, Some(far.chunk()));
        assert_eq!(p.pending_chunks.len(), MAX_OUTSTANDING_CHUNKS);
        assert!(p.sent_chunks.is_empty());
        assert!(
            p.pending_chunks
                .iter()
                .all(|pos| (pos.x - far.chunk().x).abs() <= 3)
        );
    }
    assert_no_leak(&g);
    assert!(g.teleport(c.uuid, at(0.5), no_rotation()));
    g.tick();
    assert_eq!(player(&g, &c).center, Some(ChunkPos { x: 0, z: 0 }));
    assert_no_leak(&g);

    gate.open();
    settle(&mut g);
    let updates = c.drain();
    let loads = chunk_loads(&updates);
    assert_eq!(loads.len(), 7 * 7, "only the chunks of where the player is");
    assert!(loads.iter().all(|pos| pos.x.abs() <= 3 && pos.z.abs() <= 3));
    assert!(is_sorted_nearest_first(&loads, ChunkPos { x: 0, z: 0 }));
    assert!(
        chunk_unloads(&updates).is_empty(),
        "the client never had the chunks it gave up"
    );
    assert_eq!(player(&g, &c).sent_chunks.len(), 7 * 7);
    assert_eq!(g.chunks.len(), 7 * 7, "stale arrivals were not inserted");
    assert_eq!(g.chunks.outstanding_jobs(), 0);
    assert_no_leak(&g);
}

#[test]
fn walking_on_before_the_pending_chunks_arrive_leaks_nothing() {
    let storage = MemStorage::default();
    let gate = storage.gate.clone();
    let mut g = mem_game(config(2, 4), &storage, &MemState::default());
    gate.close();
    let _reopen = Reopen(gate.clone());

    let mut c = join(&mut g, "alice", 2); // 25 chunks, all requested at once
    c.send(ClientAction::Loaded);
    g.tick();
    assert_eq!(player(&g, &c).pending_chunks.len(), 25);
    // The real speed limit lets a player walk 9 blocks per tick; go 54 blocks (3 chunks).
    for n in 1..=6 {
        c.mv(0.5 + 9.0 * f64::from(n));
        g.tick();
        assert_eq!(player(&g, &c).position.x, 0.5 + 9.0 * f64::from(n));
        assert_no_leak(&g);
        assert!(player(&g, &c).pending_chunks.len() <= 25);
    }
    let center = player(&g, &c).position.chunk();
    assert_eq!(center, ChunkPos { x: 3, z: 0 });

    gate.open();
    settle(&mut g);
    let updates = c.drain();
    let p = player(&g, &c);
    assert_eq!(p.sent_chunks.len(), 25);
    assert!(
        p.sent_chunks
            .iter()
            .all(|pos| (pos.x - 3).abs() <= 2 && pos.z.abs() <= 2)
    );
    assert_eq!(chunk_loads(&updates).len(), 25);
    assert!(chunk_unloads(&updates).is_empty());
    assert_eq!(
        g.chunks.len(),
        25,
        "nothing of the places walked through stays"
    );
    assert_eq!(g.chunks.outstanding_jobs(), 0);
    assert_no_leak(&g);
}

#[test]
fn chunks_shared_by_a_player_who_leaves_while_pending_still_reach_the_other() {
    let storage = MemStorage::default();
    let gate = storage.gate.clone();
    let mut g = mem_game(config(2, 4), &storage, &MemState::default());
    gate.close();
    let _reopen = Reopen(gate.clone());

    let mut clients = join_all(&mut g, &[("alice", 2), ("bob", 2)]);
    let mut b = clients.pop().unwrap();
    let a = clients.pop().unwrap();
    b.send(ClientAction::Loaded);
    assert_eq!(g.players.len(), 2);
    assert_eq!(g.chunks.len(), 25, "one request per chunk, shared");
    assert_eq!(g.chunks.total_viewers(), 50);

    a.send(ClientAction::Disconnected);
    g.tick();
    assert_eq!(g.players.len(), 1);
    assert_eq!(g.chunks.total_viewers(), 25);
    assert_no_leak(&g);

    gate.open();
    settle(&mut g);
    assert_eq!(chunk_loads(&b.drain()).len(), 25);
    assert_eq!(g.chunks.len(), 25);
    assert_eq!(g.chunks.total_viewers(), 25);
    assert_eq!(g.chunks.viewers(ChunkPos { x: 0, z: 0 }), Some(1));
    assert_no_leak(&g);
}

// ---- time ----

#[test]
fn time_advances_one_per_tick_and_is_sent_every_twenty_ticks() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "alice", 2);
    let (age0, tod0) = CoreApi::time(&g);
    assert!(age0 > 0, "ticks have run");
    assert_eq!(age0, tod0, "both start together");
    let mut sent = Vec::new();
    for n in 1..=65 {
        step(&mut g);
        let (age, tod) = CoreApi::time(&g);
        assert_eq!((age, tod), (age0 + n, tod0 + n));
        let updates = time_updates(&c.drain());
        if age % TIME_INTERVAL == 0 {
            assert_eq!(updates, vec![(age, tod)]);
            sent.push(age);
        } else {
            assert!(updates.is_empty(), "no time update at age {age}");
        }
    }
    assert!(sent.len() >= 3);
    assert!(sent.windows(2).all(|w| w[1] - w[0] == TIME_INTERVAL));
}

#[test]
fn time_is_sent_at_join_and_set_time_reaches_everyone_at_once() {
    let mut g = game(3, 2);
    let mut a = loaded(&mut g, "alice", 2);
    step(&mut g);
    a.drain();
    let (age, _) = CoreApi::time(&g);
    let mut b = join(&mut g, "bob", 2);
    assert_eq!(
        time_updates(&b.drain()),
        vec![(age, age)],
        "the joiner gets the current time"
    );
    assert!(time_updates(&a.drain()).is_empty(), "nobody else does");

    g.set_time_of_day(6000);
    assert_eq!(CoreApi::time(&g), (age, 6000));
    let expected = vec![(age, 6000)];
    assert_eq!(time_updates(&a.drain()), expected, "no tick needed");
    assert_eq!(time_updates(&b.drain()), expected);

    step(&mut g);
    assert_eq!(CoreApi::time(&g), (age + 1, 6001));
    assert!(
        (age + 1) % TIME_INTERVAL == 0 || time_updates(&a.drain()).is_empty(),
        "set time is not repeated"
    );

    // The day time is not wrapped.
    g.set_time_of_day(23_999);
    step(&mut g);
    step(&mut g);
    assert_eq!(CoreApi::time(&g).1, 24_001);
}

#[test]
fn setting_the_day_time_to_the_maximum_does_not_break_the_tick() {
    let mut g = game(1, 2);
    let c = loaded(&mut g, "alice", 2);
    g.set_time_of_day(u64::MAX);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.players.len(), 1);
    assert!(c.actions.try_send(ClientAction::SwingArm).is_ok());
}

// ---- sneaking and sprinting ----

fn toggles(log: &Log) -> Vec<String> {
    entries(log)
        .into_iter()
        .filter(|e| e.starts_with("sneak:") || e.starts_with("sprint:"))
        .collect()
}

#[test]
fn sneaking_and_sprinting_update_state_fire_events_and_reach_observers_once() {
    let (mut g, log) = scripted(|_, _| {});
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    step(&mut g);
    a.drain();
    b.drain();
    let b_id = player(&g, &b).entity_id;

    b.send(ClientAction::SetSneaking(true));
    step(&mut g);
    assert!(player(&g, &b).sneaking);
    assert_eq!(toggles(&log), vec!["sneak:true"]);
    assert_eq!(flags(&a.drain()), vec![(b_id, true, false)]);
    assert!(
        flags(&b.drain()).is_empty(),
        "not sent to the player itself"
    );

    b.send(ClientAction::SetSprinting(true));
    step(&mut g);
    assert!(player(&g, &b).sprinting);
    assert_eq!(toggles(&log), vec!["sneak:true", "sprint:true"]);
    assert_eq!(
        flags(&a.drain()),
        vec![(b_id, true, true)],
        "the full state"
    );

    // No change, no event, nothing sent.
    b.send(ClientAction::SetSneaking(true));
    b.send(ClientAction::SetSprinting(true));
    step(&mut g);
    assert_eq!(toggles(&log).len(), 2);
    assert!(flags(&a.drain()).is_empty());

    // Both change in one tick: one update.
    b.send(ClientAction::SetSneaking(false));
    b.send(ClientAction::SetSprinting(false));
    step(&mut g);
    assert_eq!(
        toggles(&log)[2..],
        ["sneak:false".to_string(), "sprint:false".to_string()]
    );
    assert_eq!(flags(&a.drain()), vec![(b_id, false, false)]);
    assert!(!player(&g, &b).sneaking && !player(&g, &b).sprinting);
}

#[test]
fn toggling_twice_in_one_tick_back_to_the_original_value_sends_nothing() {
    let (mut g, log) = scripted(|_, _| {});
    let mut a = loaded(&mut g, "alice", 2);
    let b = loaded(&mut g, "bob", 2);
    step(&mut g);
    a.drain();
    b.send(ClientAction::SetSneaking(true));
    b.send(ClientAction::SetSneaking(false));
    b.send(ClientAction::SetSprinting(true));
    b.send(ClientAction::SetSprinting(false));
    step(&mut g);
    // Each real change fired its event ...
    assert_eq!(
        toggles(&log),
        vec!["sneak:true", "sneak:false", "sprint:true", "sprint:false"]
    );
    // ... but observers see no difference, so they are told nothing.
    assert!(flags(&a.drain()).is_empty());
}

#[test]
fn flags_are_not_sent_to_observers_who_cannot_see_the_player() {
    let mut g = game(3, 4);
    let (mut a, mut b) = two_players(&mut g);
    b.walk_to(0.5, 100.5);
    step(&mut g);
    a.drain();
    b.drain();
    b.send(ClientAction::SetSneaking(true));
    step(&mut g);
    assert!(flags(&a.drain()).is_empty());
}

// ---- equipment ----

#[test]
fn main_hand_changes_by_held_slot_and_by_contents_reach_observers_once_per_tick() {
    let mut g = game(3, 4);
    let (mut a, mut b) = two_players(&mut g);
    let b_id = player(&g, &b).entity_id;
    let stone = some_stack("minecraft:stone", 5);
    let dirt = some_stack("minecraft:dirt", 2);

    // Contents of the held slot.
    give(&mut g, &b, Slot::Inventory(0), stone.clone());
    give(&mut g, &b, Slot::Inventory(1), dirt.clone());
    step(&mut g);
    assert_eq!(
        equips(&a.drain()),
        vec![(b_id, EquipmentSlot::MainHand, stone.clone())]
    );

    // Another slot selected.
    b.send(ClientAction::SetHeldSlot(1));
    step(&mut g);
    assert_eq!(
        equips(&a.drain()),
        vec![(b_id, EquipmentSlot::MainHand, dirt.clone())]
    );

    // Several changes in one tick: only the last state is sent.
    give(
        &mut g,
        &b,
        Slot::Inventory(1),
        some_stack("minecraft:apple", 1),
    );
    give(
        &mut g,
        &b,
        Slot::Inventory(1),
        some_stack("minecraft:cobblestone", 3),
    );
    step(&mut g);
    assert_eq!(
        equips(&a.drain()),
        vec![(
            b_id,
            EquipmentSlot::MainHand,
            some_stack("minecraft:cobblestone", 3)
        )]
    );

    // Changed and changed back within the tick: nothing.
    give(
        &mut g,
        &b,
        Slot::Inventory(1),
        some_stack("minecraft:apple", 1),
    );
    give(
        &mut g,
        &b,
        Slot::Inventory(1),
        some_stack("minecraft:cobblestone", 3),
    );
    step(&mut g);
    assert!(equips(&a.drain()).is_empty());

    // A change of a slot that is not in hand is not equipment.
    give(
        &mut g,
        &b,
        Slot::Inventory(5),
        some_stack("minecraft:stone", 1),
    );
    give(
        &mut g,
        &b,
        Slot::Inventory(20),
        some_stack("minecraft:stone", 1),
    );
    step(&mut g);
    assert!(equips(&a.drain()).is_empty());

    // An empty hand is told as `None`.
    b.send(ClientAction::SetHeldSlot(7));
    step(&mut g);
    assert_eq!(
        equips(&a.drain()),
        vec![(b_id, EquipmentSlot::MainHand, None)]
    );

    // Select and change in the same tick: one update with the final state.
    give(
        &mut g,
        &b,
        Slot::Inventory(8),
        some_stack("minecraft:dirt", 9),
    );
    b.send(ClientAction::SetHeldSlot(8));
    give(
        &mut g,
        &b,
        Slot::Inventory(8),
        some_stack("minecraft:dirt", 4),
    );
    step(&mut g);
    assert_eq!(
        equips(&a.drain()),
        vec![(
            b_id,
            EquipmentSlot::MainHand,
            some_stack("minecraft:dirt", 4)
        )]
    );
    // The player itself is never sent its own equipment.
    assert!(equips(&b.drain()).is_empty());
}

#[test]
fn held_slot_selection_of_an_item_the_observer_already_saw_is_still_sent() {
    // Equipment is about what is in hand: moving the selection between two equal stacks
    // changes nothing and sends nothing.
    let mut g = game(3, 4);
    let (mut a, b) = two_players(&mut g);
    give(
        &mut g,
        &b,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    give(
        &mut g,
        &b,
        Slot::Inventory(1),
        some_stack("minecraft:stone", 5),
    );
    step(&mut g);
    a.drain();
    b.send(ClientAction::SetHeldSlot(1));
    step(&mut g);
    assert!(equips(&a.drain()).is_empty());
}

#[test]
fn off_hand_and_armor_changes_reach_observers() {
    let mut g = game(3, 4);
    let (mut a, mut b) = two_players(&mut g);
    let b_id = player(&g, &b).entity_id;
    let items = [
        (OFFHAND_SLOT, EquipmentSlot::OffHand, "minecraft:torch"),
        (FEET_SLOT, EquipmentSlot::Feet, "minecraft:iron_boots"),
        (LEGS_SLOT, EquipmentSlot::Legs, "minecraft:iron_leggings"),
        (
            CHEST_SLOT,
            EquipmentSlot::Chest,
            "minecraft:iron_chestplate",
        ),
        (HEAD_SLOT, EquipmentSlot::Head, "minecraft:iron_helmet"),
    ];
    for (slot, _, name) in items {
        give(&mut g, &b, Slot::Inventory(slot), some_stack(name, 1));
    }
    step(&mut g);
    let got = equips(&a.drain());
    assert_eq!(got.len(), 5, "one update per changed slot: {got:?}");
    for (_, equipment, name) in items {
        assert!(
            got.contains(&(b_id, equipment, some_stack(name, 1))),
            "{equipment:?}"
        );
    }
    assert!(equips(&b.drain()).is_empty());

    // Taking one off is told as empty; the others are not repeated.
    give(&mut g, &b, Slot::Inventory(HEAD_SLOT), None);
    step(&mut g);
    assert_eq!(equips(&a.drain()), vec![(b_id, EquipmentSlot::Head, None)]);
    step(&mut g);
    assert!(equips(&a.drain()).is_empty());
}

#[test]
fn a_spawned_player_is_followed_by_its_equipment_flags_and_skin_parts() {
    let mut g = game(3, 4);
    let mut a = loaded(&mut g, "alice", 2);
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    give(
        &mut g,
        &a,
        Slot::Inventory(HEAD_SLOT),
        some_stack("minecraft:iron_helmet", 1),
    );
    a.send(ClientAction::SetSprinting(true));
    a.send(ClientAction::SetSkinParts(0x02));
    step(&mut g);
    a.drain();
    let a_id = player(&g, &a).entity_id;

    let mut b = loaded_keep(&mut g, "bob", 2);
    let updates = b.drain();
    let spawn = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::EntitySpawn(s) if s.entity_id == a_id))
        .expect("bob sees alice");
    let ViewUpdate::EntitySpawn(s) = &updates[spawn] else {
        unreachable!()
    };
    assert_eq!(s.kind, EntityKind::Player);
    // Directly after the spawn: equipment, flags and the latest skin layers.
    let after: Vec<&ViewUpdate> = updates[spawn + 1..spawn + 4].iter().collect();
    let mut got = equips(&updates[spawn + 1..spawn + 3]);
    got.sort_by_key(|(_, slot, _)| format!("{slot:?}"));
    assert_eq!(
        got,
        vec![
            (
                a_id,
                EquipmentSlot::Head,
                some_stack("minecraft:iron_helmet", 1)
            ),
            (
                a_id,
                EquipmentSlot::MainHand,
                some_stack("minecraft:stone", 5)
            ),
        ],
        "{after:?}"
    );
    assert_eq!(
        flags(&updates[spawn + 3..spawn + 4]),
        vec![(a_id, false, true)]
    );
    assert!(matches!(
        updates[spawn + 4],
        ViewUpdate::EntitySkinParts { entity_id, parts: 0x02 } if entity_id == a_id
    ));
    // Nothing is sent twice for the same state.
    assert_eq!(equips(&updates).len(), 2);
    assert_eq!(flags(&updates).len(), 1);

    // Alice sees Bob's default skin layers. He wears nothing and has no pose flags.
    let a_updates = a.drain();
    assert_eq!(spawn_ids(&a_updates).len(), 1);
    assert!(equips(&a_updates).is_empty());
    assert!(flags(&a_updates).is_empty());
}

#[test]
fn an_observer_who_walks_into_view_later_gets_equipment_and_flags() {
    let mut g = game(3, 4);
    let (mut a, mut b) = two_players(&mut g);
    let a_id = player(&g, &a).entity_id;
    // Bob goes far away.
    assert!(g.teleport(b.uuid, at(200.5), no_rotation()));
    settle(&mut g);
    a.drain();
    b.drain();

    // Alice changes while Bob cannot see her: Bob is told nothing.
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    give(
        &mut g,
        &a,
        Slot::Inventory(CHEST_SLOT),
        some_stack("minecraft:iron_chestplate", 1),
    );
    a.send(ClientAction::SetSneaking(true));
    step(&mut g);
    let seen = b.drain();
    assert!(equips(&seen).is_empty() && flags(&seen).is_empty());

    // Bob comes back: the spawn is followed by the current state, once.
    assert!(g.teleport(b.uuid, at(2.5), no_rotation()));
    settle(&mut g);
    let seen = b.drain();
    assert_eq!(spawn_ids(&seen), vec![a_id]);
    let got = equips(&seen);
    assert_eq!(got.len(), 2);
    assert!(got.contains(&(
        a_id,
        EquipmentSlot::MainHand,
        some_stack("minecraft:stone", 5)
    )));
    assert!(got.contains(&(
        a_id,
        EquipmentSlot::Chest,
        some_stack("minecraft:iron_chestplate", 1)
    )));
    assert_eq!(flags(&seen), vec![(a_id, true, false)]);
}

// ---- the player list ----

#[test]
fn player_list_name_goes_to_everyone_and_to_later_joiners() {
    let mut g = game(4, 4);
    let (mut a, mut b) = two_players(&mut g);
    let a_uuid = a.uuid;

    assert!(g.set_player_list_name(a_uuid, Some("The Alice")));
    let expected = vec![(a_uuid, GameMode::Survival, Some("The Alice".to_string()))];
    assert_eq!(list_updates(&a.drain()), expected, "the player itself too");
    assert_eq!(list_updates(&b.drain()), expected);

    // A later joiner is told the profile together with the display name.
    let mut c = join(&mut g, "carol", 2);
    let updates = c.drain();
    let entries: Vec<&PlayerListEntry> = updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::PlayerListAdd(e) => Some(e.iter()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(entries.len(), 3);
    let alice = entries.iter().find(|e| e.profile.uuid == a_uuid).unwrap();
    assert_eq!(alice.display_name.as_deref(), Some("The Alice"));
    let bob = entries.iter().find(|e| e.profile.name == "bob").unwrap();
    assert_eq!(bob.display_name, None);

    // Resetting works and reaches the new player as well.
    assert!(g.set_player_list_name(a_uuid, None));
    for client in [&mut a, &mut b, &mut c] {
        assert_eq!(
            list_updates(&client.drain()),
            vec![(a_uuid, GameMode::Survival, None)]
        );
    }
    assert!(!g.set_player_list_name(fresh_uuid(), Some("nobody")));
    step(&mut g);
    assert!(list_updates(&a.drain()).is_empty());
}

#[test]
fn game_mode_change_reaches_the_player_and_the_player_list() {
    let mut g = game(4, 4);
    let (mut a, mut b) = two_players(&mut g);
    let a_uuid = a.uuid;
    assert!(g.set_game_mode(a_uuid, GameMode::Creative));
    assert_eq!(player(&g, &a).game_mode, GameMode::Creative);
    let a_updates = a.drain();
    assert_eq!(
        a_updates
            .iter()
            .filter(|u| matches!(u, ViewUpdate::GameMode(GameMode::Creative, _)))
            .count(),
        1
    );
    let expected = vec![(a_uuid, GameMode::Creative, None)];
    assert_eq!(list_updates(&a_updates), expected);
    let b_updates = b.drain();
    assert_eq!(list_updates(&b_updates), expected);
    assert!(
        !b_updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::GameMode(..))),
        "only the player itself is told its own mode"
    );
    // The list entry carries the display name too.
    assert!(g.set_player_list_name(a_uuid, Some("A")));
    a.drain();
    b.drain();
    assert!(g.set_game_mode(a_uuid, GameMode::Spectator));
    assert_eq!(
        list_updates(&b.drain()),
        vec![(a_uuid, GameMode::Spectator, Some("A".to_string()))]
    );
    assert!(!g.set_game_mode(fresh_uuid(), GameMode::Creative));
}

// ---- stage-2-only actions and the barrier ----

#[test]
fn stage_two_actions_are_ignored_and_leave_no_prediction_standing() {
    let (mut g, log) = scripted(|_, _| {});
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:apple", 3),
    );
    step(&mut g);
    a.drain();
    b.drain();
    let a_id = player(&g, &a).entity_id;

    for target in [a_id, 0, -1, i32::MAX, i32::MIN] {
        a.send(ClientAction::Attack { target });
    }
    a.send(ClientAction::Respawn);
    a.send(ClientAction::ReleaseItem);
    a.send(ClientAction::UseItem { hand: Hand::Main });
    a.send(ClientAction::UseItem { hand: Hand::Off });
    a.send(ClientAction::Sync(9));
    step(&mut g);

    // What is actually sent: nothing for the client to undo (no block, slot, position, health
    // or status change), only the barrier's answer.
    let updates = without_time(a.drain());
    assert!(
        matches!(updates.as_slice(), [ViewUpdate::Synced(9)]),
        "{updates:?}"
    );
    assert!(
        without_time(b.drain()).is_empty(),
        "observers see nothing either"
    );
    // The apple was neither eaten nor moved; the player is alive, online and not corrected.
    assert_eq!(
        slot_of(&g, &a, Slot::Inventory(0)),
        some_stack("minecraft:apple", 3)
    );
    assert_eq!(player(&g, &a).health, MAX_HEALTH);
    assert!(!player(&g, &a).closing);
    // Only the use of an item reaches the extension (as a click).
    assert_eq!(count(&log, "interact:RightClickAir"), 2);
    assert_eq!(count(&log, "damage"), 0);
    assert_eq!(count(&log, "respawn"), 0);

    // The game keeps running normally afterwards.
    step(&mut g);
    assert!(without_time(a.drain()).is_empty());
}

#[test]
fn stage_two_actions_before_loaded_are_harmless() {
    let mut g = game(2, 4);
    let mut a = join(&mut g, "alice", 2);
    a.send(ClientAction::Attack { target: 1 });
    a.send(ClientAction::Respawn);
    a.send(ClientAction::ReleaseItem);
    a.send(ClientAction::UseItem { hand: Hand::Main });
    settle(&mut g);
    assert_eq!(g.players.len(), 1);
    let updates = a.drain();
    assert!(!updates.iter().any(|u| matches!(
        u,
        ViewUpdate::Teleport { .. }
            | ViewUpdate::SetSlot { .. }
            | ViewUpdate::BlockChange { .. }
            | ViewUpdate::Disconnect { .. }
            | ViewUpdate::Died { .. }
    )));
}

#[test]
fn sync_is_answered_after_the_updates_of_the_tick_in_order() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    // Nothing else going on: only the answer.
    c.send(ClientAction::Sync(1));
    step(&mut g);
    assert!(matches!(
        without_time(c.drain()).as_slice(),
        [ViewUpdate::Synced(1)]
    ));

    // Tokens are answered in the order received, once, in the tick they were handled in --
    // after everything the other actions of that tick caused, even when they follow the barrier
    // in the queue.
    set_mode(&mut g, &c, GameMode::Creative);
    let pos = BlockPos::new(1, -61, 0);
    c.send(ClientAction::Sync(5));
    c.send(ClientAction::DigStart {
        pos,
        face: Face::Up,
    });
    c.send(ClientAction::Chat("after".into()));
    c.send(ClientAction::Sync(6));
    step(&mut g);
    let updates = without_time(c.drain());
    let last = updates.len() - 1;
    assert!(matches!(updates[last], ViewUpdate::Synced(6)));
    assert!(matches!(updates[last - 1], ViewUpdate::Synced(5)));
    assert_eq!(block_changes(&updates), vec![(pos, BlockState::AIR)]);
    assert!(updates.iter().any(|u| is_message(u, "<alice> after")));
    let first_sync = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::Synced(_)))
        .unwrap();
    assert_eq!(first_sync, last - 1, "nothing but the answers comes last");
    step(&mut g);
    assert!(without_time(c.drain()).is_empty(), "not answered twice");
}

#[test]
fn sync_is_answered_after_updates_caused_by_other_players_actions_of_the_tick() {
    let mut g = game(3, 4);
    let (mut a, mut b) = two_players(&mut g);
    // Alice's barrier is handled before Bob's chat in the tick, but is answered at its end.
    a.send(ClientAction::Sync(3));
    b.send(ClientAction::Chat("later".into()));
    step(&mut g);
    let updates = without_time(a.drain());
    assert!(matches!(updates.last(), Some(ViewUpdate::Synced(3))));
    assert!(updates.iter().any(|u| is_message(u, "<bob> later")));
    assert!(
        without_time(b.drain())
            .iter()
            .all(|u| !matches!(u, ViewUpdate::Synced(_)))
    );
}

// ---- entities seen by other players ----

#[test]
fn players_in_view_spawn_after_the_player_list_add() {
    let mut g = game(3, 4);
    let mut a = join(&mut g, "alice", 2);
    step(&mut g);
    let first = a.drain();
    assert!(spawn_ids(&first).is_empty(), "nobody else is online");

    let mut b = join(&mut g, "bob", 2);
    step(&mut g);
    let (a_id, b_id) = (g.players[0].entity_id, g.players[1].entity_id);
    let (a_uuid, b_uuid) = (g.players[0].profile.uuid, g.players[1].profile.uuid);

    let a_updates = a.drain();
    let add = a_updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::PlayerListAdd(e) if e.iter().any(|e| e.profile.uuid == b_uuid)))
        .expect("alice is told about bob's profile");
    let spawn = a_updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::EntitySpawn(_)))
        .expect("alice sees bob");
    assert!(add < spawn, "the profile precedes the entity");
    let ViewUpdate::EntitySpawn(s) = &a_updates[spawn] else {
        unreachable!()
    };
    assert_eq!(s.entity_id, b_id);
    assert_eq!(s.uuid, b_uuid);
    assert_eq!(s.kind, EntityKind::Player);
    assert_eq!(s.position, CoreConfig::default().spawn);

    let b_updates = b.drain();
    let add = b_updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::PlayerListAdd(e) if e.iter().any(|e| e.profile.uuid == a_uuid)))
        .expect("bob's list holds alice");
    let spawn = b_updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::EntitySpawn(_)))
        .expect("bob sees alice");
    assert!(add < spawn);
    // Nobody receives their own entity, and each entity spawns exactly once.
    assert_eq!(spawn_ids(&a_updates), vec![b_id]);
    assert_eq!(spawn_ids(&b_updates), vec![a_id]);
    step(&mut g);
    assert!(spawn_ids(&a.drain()).is_empty());
    assert!(spawn_ids(&b.drain()).is_empty());
}

#[test]
fn players_out_of_view_never_spawn() {
    let mut g = game(3, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    b.walk_to(0.5, 200.0);
    settle(&mut g);
    a.drain();
    b.drain();
    let mut c = join(&mut g, "carol", 2);
    step(&mut g);
    // Carol spawns at the origin: she sees alice but not far-away bob.
    let seen = spawn_ids(&c.drain());
    assert_eq!(seen, vec![g.players[0].entity_id]);
    assert!(!spawn_ids(&a.drain()).contains(&g.players[1].entity_id));
}

#[test]
fn movement_and_rotation_fan_out_once_per_tick() {
    let mut g = game(3, 4);
    let (mut a, mut b) = two_players(&mut g);
    let b_id = g.players[1].entity_id;

    // Several movements within one tick collapse into one absolute state.
    b.mv(1.5);
    b.mv(2.5);
    b.send(ClientAction::Move {
        position: None,
        rotation: Some(Rotation {
            yaw: 90.0,
            pitch: 15.0,
        }),
        on_ground: false,
    });
    step(&mut g);
    let got = moves(&a.drain());
    assert_eq!(got.len(), 1);
    let (id, pos, rot, ground) = got[0];
    assert_eq!(id, b_id);
    assert_eq!((pos.x, pos.y, pos.z), (2.5, -60.0, 0.5));
    assert_eq!((rot.yaw, rot.pitch), (90.0, 15.0));
    assert!(!ground);
    assert!(
        moves(&b.drain()).is_empty(),
        "the mover is not told about itself"
    );

    // Rotation alone also counts; an idle tick sends nothing.
    look(&b, -45.0, 0.0);
    step(&mut g);
    let got = moves(&a.drain());
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1.x, 2.5, "position is carried along");
    assert_eq!(got[0].2.yaw, -45.0);
    step(&mut g);
    assert!(moves(&a.drain()).is_empty());

    // Same state again: nothing to report.
    look(&b, -45.0, 0.0);
    step(&mut g);
    assert!(moves(&a.drain()).is_empty());
}

#[test]
fn walking_out_of_view_despawns_and_back_respawns() {
    let mut g = game(3, 4);
    let (mut a, mut b) = two_players(&mut g);
    let (a_id, b_id) = (g.players[0].entity_id, g.players[1].entity_id);

    // View distance 2 around chunk 0 covers chunks -2..=2: x < 48.
    b.walk_to(0.5, 100.5);
    step(&mut g);
    let a_updates = a.drain();
    assert_eq!(despawned(&a_updates), vec![b_id]);
    assert!(
        moves(&a_updates).is_empty(),
        "no move for an entity that just left the view"
    );
    // Bob moved out of Alice's view, and Alice out of Bob's.
    assert_eq!(despawned(&b.drain()), vec![a_id]);
    step(&mut g);
    assert!(despawned(&a.drain()).is_empty());

    // While out of view nothing about Bob reaches Alice.
    b.mv(101.5);
    step(&mut g);
    assert!(moves(&a.drain()).is_empty());

    // Walking back: spawned again with the state at that moment.
    let mut x = 101.5;
    while x > 20.0 {
        x -= 8.0;
        b.mv(x);
    }
    step(&mut g);
    let a_updates = a.drain();
    assert_eq!(spawn_ids(&a_updates), vec![b_id]);
    assert!(moves(&a_updates).is_empty());
    let ViewUpdate::EntitySpawn(s) = a_updates
        .iter()
        .find(|u| matches!(u, ViewUpdate::EntitySpawn(_)))
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(s.position.x, g.players[1].position.x);
    assert_eq!(spawn_ids(&b.drain()), vec![a_id]);
    settle(&mut g);
    assert_no_leak(&g);
}

#[test]
fn view_distance_decides_who_is_seen() {
    let mut g = game(3, 8);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 8);
    step(&mut g);
    a.drain();
    b.drain();
    // Chunk 4 is outside Alice's radius 2 but inside Bob's radius 8.
    b.walk_to(0.5, 72.5);
    step(&mut g);
    let (a_id, b_id) = (g.players[0].entity_id, g.players[1].entity_id);
    assert_eq!(despawned(&a.drain()), vec![b_id]);
    assert!(despawned(&b.drain()).is_empty(), "Bob still sees Alice");
    a.send(ClientAction::ViewDistance(8));
    step(&mut g);
    assert_eq!(spawn_ids(&a.drain()), vec![b_id]);
    assert!(g.players[1].visible.contains(&a_id));
}

#[test]
fn disconnect_despawns_the_entity_before_the_list_removal() {
    let mut g = game(3, 4);
    let (mut a, b) = two_players(&mut g);
    let b_id = g.players[1].entity_id;
    let b_uuid = g.players[1].profile.uuid;
    b.send(ClientAction::Disconnected);
    step(&mut g);
    let updates = a.drain();
    let despawn = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::EntityDespawn(ids) if *ids == vec![b_id]))
        .expect("despawn");
    let remove = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::PlayerListRemove(ids) if *ids == vec![b_uuid]))
        .expect("list removal");
    assert!(despawn < remove);
    assert_eq!(despawned(&updates), vec![b_id], "exactly one despawn");
    assert_no_leak(&g);
}

#[test]
fn dropped_actions_channel_despawns_too() {
    let mut g = game(3, 4);
    let (mut a, b) = two_players(&mut g);
    let b_id = g.players[1].entity_id;
    drop(b);
    step(&mut g);
    assert_eq!(despawned(&a.drain()), vec![b_id]);
    assert_eq!(g.players.len(), 1);
    assert_no_leak(&g);
}

#[test]
fn swing_reaches_observers_but_not_the_swinger() {
    let mut g = game(3, 4);
    let (mut a, mut b) = two_players(&mut g);
    let b_id = g.players[1].entity_id;
    b.send(ClientAction::SwingArm);
    step(&mut g);
    let a_updates = a.drain();
    assert_eq!(swings(&a_updates), vec![b_id]);
    assert!(a_updates.iter().any(|u| matches!(
        u,
        ViewUpdate::EntitySwing {
            hand: Hand::Main,
            ..
        }
    )));
    assert!(swings(&b.drain()).is_empty());

    // Spam within one tick is collapsed to one swing.
    for _ in 0..50 {
        b.send(ClientAction::SwingArm);
    }
    step(&mut g);
    assert_eq!(swings(&a.drain()), vec![b_id]);
}

#[test]
fn swing_is_not_sent_to_players_who_cannot_see_the_swinger() {
    let mut g = game(3, 4);
    let (mut a, mut b) = two_players(&mut g);
    b.walk_to(0.5, 100.5);
    step(&mut g);
    a.drain();
    b.drain();
    b.send(ClientAction::SwingArm);
    step(&mut g);
    assert!(swings(&a.drain()).is_empty());
}

#[test]
fn teleport_correction_reaches_observers_as_absolute_state() {
    let mut g = game(3, 4);
    let (mut a, mut b) = two_players(&mut g);
    let b_id = g.players[1].entity_id;
    b.mv(8.5);
    b.mv(200.0); // too far from 8.5: rejected, the client is teleported back
    step(&mut g);
    assert!(
        b.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Teleport { .. }))
    );
    let got = moves(&a.drain());
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, b_id);
    assert_eq!(got[0].1.x, 8.5, "observers never see the rejected position");
}

#[test]
fn a_server_teleport_reaches_observers_as_one_move() {
    let mut g = game(3, 4);
    let (mut a, mut b) = two_players(&mut g);
    let b_id = g.players[1].entity_id;
    assert!(g.teleport(
        b.uuid,
        at(20.5),
        Rotation {
            yaw: 45.0,
            pitch: 0.0
        }
    ));
    step(&mut g);
    assert_eq!(teleports(&b.drain()).len(), 1);
    let got = moves(&a.drain());
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].0, got[0].1.x, got[0].2.yaw), (b_id, 20.5, 45.0));
}

#[test]
fn full_queue_of_an_observer_does_not_stall_entity_updates() {
    let mut g = game(3, 4);
    let (a, mut b) = two_players(&mut g);
    let a_id = g.players[0].entity_id;
    // Alice never drains her queue; fill it so the next send removes her.
    let mut guard = 0;
    while !g.players[0].closing {
        g.players[0].send(ViewUpdate::SystemMessage("x".into()));
        guard += 1;
        assert!(guard <= UPDATES_CAPACITY + 1);
    }
    b.mv(3.5);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.players.len(), 1);
    assert!(despawned(&b.drain()).contains(&a_id));
    assert_no_leak(&g);
    drop(a);
}

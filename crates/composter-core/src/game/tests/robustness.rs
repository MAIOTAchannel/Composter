//! Bounds on what one client can make the tick thread do, the view converging after long
//! teleports, light coalescing, the `CoreApi` contract, a randomized soak test over a noise
//! world, and (ignored) tick-time measurements.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use composter_worldgen::NoiseGenerator;

use super::*;

fn walk_action(x: f64) -> ClientAction {
    ClientAction::Move {
        position: Some(Position {
            x,
            y: -60.0,
            z: 0.5,
        }),
        rotation: None,
        on_ground: true,
    }
}

fn view_square(center: ChunkPos, radius: i32) -> HashSet<ChunkPos> {
    let mut set = HashSet::new();
    for dx in -radius..=radius {
        for dz in -radius..=radius {
            set.insert(ChunkPos {
                x: center.x + dx,
                z: center.z + dz,
            });
        }
    }
    set
}

#[test]
fn many_fast_packets_in_one_tick_cannot_travel_far_or_load_a_new_view() {
    let mut g = strict_game(2, 8);
    let mut c = loaded(&mut g, "alice", 8);
    assert_eq!(g.chunks.len(), 289);

    // 200 packets of 9 blocks each: every single hop is legal, the sum would be 1800 blocks.
    for i in 1..=200 {
        c.send(walk_action(0.5 + 9.0 * f64::from(i)));
    }
    step(&mut g);
    let updates = c.drain();
    let x = g.players[0].position.x;
    // From the tick start only about sqrt(100 * 5) blocks are allowed.
    assert!(x <= 0.5 + 23.0, "travelled to {x}");
    assert_eq!(teleports(&updates).len(), 1, "one correction per tick");
    assert!(chunk_loads(&updates).len() <= MAX_OUTSTANDING_CHUNKS);
    assert!(g.players[0].pending_chunks.len() <= MAX_OUTSTANDING_CHUNKS);
}

#[test]
fn legitimate_bursts_of_movement_are_accepted() {
    let mut g = strict_game(2, 2);
    let mut c = loaded(&mut g, "alice", 2);

    // Sprint-jumping: ~0.4 blocks per packet, ten packets in one tick (a lagging client).
    for i in 1..=10 {
        c.send(walk_action(0.5 + 0.4 * f64::from(i)));
    }
    step(&mut g);
    assert!(teleports(&c.drain()).is_empty());
    assert!((g.players[0].position.x - 4.5).abs() < 1e-9);

    // A stall: five packets of 4 blocks arrive together. The allowance grows with the
    // packet count (up to five packets), measured from the position at the tick's start.
    let origin = g.players[0].position.x;
    for i in 1..=5 {
        c.send(walk_action(origin + 4.0 * f64::from(i)));
    }
    step(&mut g);
    assert!(teleports(&c.drain()).is_empty());
    assert!((g.players[0].position.x - (origin + 20.0)).abs() < 1e-9);

    // A new tick measures from the new position again.
    let origin = g.players[0].position.x;
    c.send(walk_action(origin + 9.0));
    step(&mut g);
    assert!(teleports(&c.drain()).is_empty());

    // From the sixth packet of a tick the factor is 1 again (`deltaPackets > 5`): a burst of
    // small steps stays accepted, a far hop is not.
    let origin = g.players[0].position.x;
    for i in 1..=5 {
        c.send(walk_action(origin + 0.1 * f64::from(i)));
    }
    c.send(walk_action(origin + 15.0));
    step(&mut g);
    assert_eq!(teleports(&c.drain()).len(), 1);
    assert!((g.players[0].position.x - (origin + 0.5)).abs() < 1e-9);
}

#[test]
fn the_view_converges_over_several_ticks_after_a_long_teleport() {
    let mut g = strict_game(2, 8);
    let mut c = loaded(&mut g, "alice", 8);
    let uuid = g.players[0].profile.uuid;

    let target = Position {
        x: 8000.5,
        y: -60.0,
        z: 0.5,
    };
    let rotation = g.players[0].rotation;
    assert!(CoreApi::teleport(&mut g, uuid, target, rotation));
    let (mut loads, mut unloads, mut ticks) = (0, 0, 0);
    loop {
        step(&mut g);
        ticks += 1;
        let updates = c.drain();
        assert!(chunk_loads(&updates).len() <= MAX_OUTSTANDING_CHUNKS);
        assert!(g.players[0].pending_chunks.len() <= MAX_OUTSTANDING_CHUNKS);
        loads += chunk_loads(&updates).len();
        unloads += chunk_unloads(&updates).len();
        // Never more chunks cached than the new view wants: the old view was released at once
        // and swept at the end of that tick.
        assert!(g.chunks.len() <= 289, "{} chunks cached", g.chunks.len());
        if !g.players[0].view_dirty {
            break;
        }
        assert!(ticks < 100, "no convergence");
    }
    assert!(
        ticks >= 289 / MAX_OUTSTANDING_CHUNKS,
        "took only {ticks} ticks"
    );
    assert_eq!((loads, unloads), (289, 289));
    let center = g.players[0].position.chunk();
    assert_eq!(g.players[0].center, Some(center));
    assert_eq!(g.players[0].sent_chunks, view_square(center, 8));
    assert_eq!(g.chunks.len(), 289, "the old view was released");
    assert_eq!(g.chunks.total_viewers(), 289);
}

#[test]
fn a_second_teleport_during_convergence_still_ends_consistent() {
    let mut g = strict_game(2, 8);
    let mut c = loaded(&mut g, "alice", 8);
    let uuid = g.players[0].profile.uuid;
    let rotation = g.players[0].rotation;
    let at = |x: f64| Position {
        x,
        y: -60.0,
        z: 0.5,
    };
    assert!(CoreApi::teleport(&mut g, uuid, at(8000.5), rotation));
    step(&mut g);
    step(&mut g);
    assert!(
        g.players[0].view_dirty,
        "still converging when the second teleport comes"
    );
    assert!(CoreApi::teleport(&mut g, uuid, at(-4000.5), rotation));
    settle(&mut g);
    let center = g.players[0].position.chunk();
    assert_eq!(g.players[0].sent_chunks, view_square(center, 8));
    assert_eq!(g.chunks.len(), 289);
    assert_eq!(g.chunks.total_viewers(), 289);
    // The frontend's picture: loads minus unloads is exactly the final view.
    let mut shown = view_square(ChunkPos { x: 0, z: 0 }, 8);
    for u in c.drain() {
        match u {
            ViewUpdate::ChunkLoad(chunk) => assert!(shown.insert(chunk.pos)),
            ViewUpdate::ChunkUnload(pos) => assert!(shown.remove(&pos)),
            _ => {}
        }
    }
    assert_eq!(shown, view_square(center, 8));
}

#[test]
fn light_updates_are_coalesced_per_chunk_and_follow_the_block_changes() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    // Raise the surface of three columns in chunk (0, 0) and of one in chunk (1, 0).
    for pos in [
        BlockPos::new(3, -60, 0),
        BlockPos::new(4, -60, 0),
        BlockPos::new(5, -60, 0),
        BlockPos::new(20, -60, 0),
    ] {
        assert!(g.set_block(pos, BlockState::BEDROCK));
    }
    assert!(
        light_updates(&c.drain()).is_empty(),
        "nothing before the end of the tick"
    );
    // Again, now observed through a tick.
    for pos in [
        BlockPos::new(3, -59, 0),
        BlockPos::new(4, -59, 0),
        BlockPos::new(5, -59, 0),
        BlockPos::new(20, -59, 0),
    ] {
        assert!(g.set_block(pos, BlockState::BEDROCK));
    }
    step(&mut g);
    let updates = c.drain();
    let mut lights = light_updates(&updates);
    lights.sort_unstable_by_key(|p| (p.x, p.z));
    assert_eq!(
        lights,
        vec![ChunkPos { x: 0, z: 0 }, ChunkPos { x: 1, z: 0 }]
    );
    let last_change = updates
        .iter()
        .rposition(|u| matches!(u, ViewUpdate::BlockChange { .. }))
        .unwrap();
    let first_light = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::LightUpdate(_)))
        .unwrap();
    assert!(last_change < first_light, "light after the block changes");
    // The snapshot carries the final state.
    for u in &updates {
        if let ViewUpdate::LightUpdate(chunk) = u
            && chunk.pos.x == 0
        {
            assert_eq!(chunk.get_block(5, -59, 0), BlockState::BEDROCK);
        }
    }
    // Nothing is repeated on the next tick.
    step(&mut g);
    assert!(light_updates(&c.drain()).is_empty());
}

#[test]
fn core_api_set_block_follows_its_contract() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    let pos = BlockPos::new(3, -60, 0);
    assert!(CoreApi::set_block(&mut g, pos, BlockState::BEDROCK));
    assert_eq!(CoreApi::block(&mut g, pos), BlockState::BEDROCK);
    // Already in that state: still true, the block is in the requested state.
    assert!(CoreApi::set_block(&mut g, pos, BlockState::BEDROCK));
    // Outside the height, or a state id that does not exist: false, nothing changes.
    assert!(!CoreApi::set_block(
        &mut g,
        BlockPos::new(3, 400, 0),
        BlockState::BEDROCK
    ));
    assert!(!CoreApi::set_block(
        &mut g,
        BlockPos::new(3, -65, 0),
        BlockState::BEDROCK
    ));
    let bad = BlockState(composter_data::blocks::STATE_COUNT);
    assert!(!CoreApi::set_block(&mut g, pos, bad));
    assert!(!CoreApi::set_block(&mut g, pos, BlockState(u32::MAX)));
    assert_eq!(CoreApi::block(&mut g, pos), BlockState::BEDROCK);
    let last = BlockState(composter_data::blocks::STATE_COUNT - 1);
    assert!(CoreApi::set_block(&mut g, pos, last));
    assert_eq!(CoreApi::block(&mut g, pos), last);
    drop(c.drain());
}

#[test]
fn core_api_set_block_in_a_chunk_nobody_views_loads_it_for_the_call() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    // Far outside the view: the call blocks for the chunk, edits it and the chunk is swept
    // again once it is clean (the null storage accepts the write).
    let pos = BlockPos::new(1600, -60, 1600);
    assert_eq!(g.block_at(pos), None);
    assert!(CoreApi::set_block(&mut g, pos, BlockState::BEDROCK));
    assert_eq!(g.block_at(pos), Some(BlockState::BEDROCK));
    for _ in 0..6 {
        step(&mut g);
    }
    assert_eq!(g.block_at(pos), None, "evicted after it was written");
    assert_eq!(g.chunks.len(), 25);
    assert!(block_changes(&c.drain()).is_empty(), "nobody saw it");
}

#[test]
fn core_api_agrees_about_players_that_are_kicked_but_not_removed_yet() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "alice", 2);
    let uuid = g.players[0].profile.uuid;
    assert!(CoreApi::kick(&mut g, uuid, "bye"));
    // Still online until the quit event has fired (at the end of the tick).
    assert_eq!(CoreApi::online_players(&g).len(), 1);
    assert!(CoreApi::player(&g, uuid).is_some());
    assert!(CoreApi::send_message(&mut g, uuid, "late"));
    assert!(CoreApi::kick(&mut g, uuid, "again"));
    let (spawn, rotation) = (g.config.spawn, g.players[0].rotation);
    assert!(CoreApi::teleport(&mut g, uuid, spawn, rotation));
    step(&mut g);
    assert!(CoreApi::player(&g, uuid).is_none());
    assert!(CoreApi::online_players(&g).is_empty());
    assert!(!CoreApi::send_message(&mut g, uuid, "late"));
    assert!(!CoreApi::kick(&mut g, uuid, "late"));
    // Only the first kick reason was delivered, nothing after it.
    let reasons: Vec<_> = c
        .drain()
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::Disconnect { reason } => Some(reason),
            ViewUpdate::SystemMessage(m) if m == "late" => Some("message".to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(reasons, vec!["bye".to_string()]);
}

// ---- soak ----

/// A tiny deterministic generator (splitmix64).
struct Prng(u64);

impl Prng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    /// Uniform in `[lo, hi)`.
    fn between(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (self.next() >> 11) as f64 / (1u64 << 53) as f64 * (hi - lo)
    }
}

/// A fake client that keeps the picture of the world a frontend would have, built from nothing
/// but the updates it receives.
struct Bot {
    client: Client,
    pos: Position,
    heading: f64,
    view_distance: u8,
    own_entity: i32,
    chunks: HashSet<ChunkPos>,
    entities: HashSet<i32>,
    list: HashSet<Uuid>,
    kicked: bool,
}

impl Bot {
    fn new(client: Client, view_distance: u8, heading: f64) -> Self {
        Self {
            client,
            pos: Position {
                x: 0.0,
                y: 70.0,
                z: 0.0,
            },
            heading,
            view_distance,
            own_entity: 0,
            chunks: HashSet::new(),
            entities: HashSet::new(),
            list: HashSet::new(),
            kicked: false,
        }
    }

    /// Reads every update the core queued, checking the stream's own consistency.
    fn absorb(&mut self) {
        for update in self.client.drain() {
            match update {
                ViewUpdate::Join(info) => {
                    self.own_entity = info.entity_id;
                    self.pos = info.position;
                }
                ViewUpdate::Teleport { position, .. } => self.pos = position,
                ViewUpdate::ChunkLoad(chunk) => {
                    assert!(
                        self.chunks.insert(chunk.pos),
                        "chunk {:?} sent twice",
                        chunk.pos
                    );
                }
                ViewUpdate::ChunkUnload(pos) => {
                    assert!(
                        self.chunks.remove(&pos),
                        "unloaded {pos:?} that was not sent"
                    );
                }
                ViewUpdate::BlockChange { pos, .. } => {
                    assert!(
                        self.chunks.contains(&pos.chunk()),
                        "block change in an unsent chunk {:?}",
                        pos.chunk()
                    );
                }
                ViewUpdate::LightUpdate(chunk) => {
                    assert!(
                        self.chunks.contains(&chunk.pos),
                        "light update of an unsent chunk {:?}",
                        chunk.pos
                    );
                }
                ViewUpdate::PlayerListAdd(entries) => {
                    for e in entries {
                        assert!(self.list.insert(e.profile.uuid), "listed twice");
                    }
                }
                ViewUpdate::PlayerListRemove(ids) => {
                    for id in ids {
                        assert!(
                            self.list.remove(&id),
                            "removed from the list but not listed"
                        );
                    }
                }
                ViewUpdate::EntitySpawn(s) => {
                    assert_ne!(s.entity_id, self.own_entity, "own entity spawned");
                    assert!(self.entities.insert(s.entity_id), "entity spawned twice");
                    assert!(
                        !matches!(s.kind, EntityKind::Player) || self.list.contains(&s.uuid),
                        "entity before its list entry"
                    );
                }
                ViewUpdate::EntityDespawn(ids) => {
                    for id in ids {
                        assert!(
                            self.entities.remove(&id),
                            "despawned an unknown entity {id}"
                        );
                    }
                }
                ViewUpdate::EntityMove { entity_id, .. }
                | ViewUpdate::EntitySwing { entity_id, .. }
                | ViewUpdate::EntityEquipment { entity_id, .. } => {
                    assert!(
                        self.entities.contains(&entity_id),
                        "update of unknown entity"
                    );
                }
                // The own entity's burning state is shown through the same update.
                ViewUpdate::EntityFlags { entity_id, .. } => {
                    assert!(
                        entity_id == self.own_entity || self.entities.contains(&entity_id),
                        "update of unknown entity"
                    );
                }
                ViewUpdate::Disconnect { .. } => self.kicked = true,
                _ => {}
            }
        }
    }
}

fn soak_game(max_players: u32, max_view: u8, seed: i64, strict: bool, workers: usize) -> Game {
    let mut cfg = config(max_players, max_view);
    cfg.worker_threads = workers;
    // The bots teleport and hop around without gravity; that is not what the soak is about.
    cfg.allow_flight = true;
    let mut g = game_with(
        cfg,
        Arc::new(NoiseGenerator::new(seed)),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    if strict {
        g.chunk_load_cap = MAX_OUTSTANDING_CHUNKS;
        g.chunks.apply_cap = MAX_CHUNK_APPLIES_PER_TICK;
        g.per_packet_moves = false;
    }
    g
}

/// Runs `body` on its own thread and fails (instead of hanging) when it stops making progress:
/// `body` bumps the counter whenever it gets somewhere.
fn run_with_watchdog(
    stall: Duration,
    body: impl FnOnce(&std::sync::atomic::AtomicU64) + Send + 'static,
) {
    let beat = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let thread_beat = Arc::clone(&beat);
    let handle = std::thread::Builder::new()
        .name("soak".into())
        .spawn(move || {
            let _done = tx; // dropped when the body ends, normally or by a panic
            body(&thread_beat);
        })
        .unwrap();
    let mut last = (0, Instant::now());
    // `Err(Timeout)` while the body runs; the sender is dropped when it ends.
    while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
        rx.recv_timeout(Duration::from_millis(250))
    {
        let now = beat.load(Ordering::Relaxed);
        if now != last.0 {
            last = (now, Instant::now());
        } else {
            assert!(
                last.1.elapsed() < stall,
                "no progress for {stall:?} (stuck at beat {now}): deadlock?"
            );
        }
    }
    if let Err(panic) = handle.join() {
        std::panic::resume_unwind(panic);
    }
}

/// The invariants between the players' views and the chunk cache that must hold after every
/// tick.
fn check_cache(g: &Game, edited: &HashSet<ChunkPos>) {
    let mut expected: HashMap<ChunkPos, u32> = HashMap::new();
    for p in &g.players {
        let mut seen = HashSet::new();
        for pos in p.sent_chunks.iter().chain(p.pending_chunks.iter()) {
            assert!(seen.insert(*pos), "{} has {pos:?} twice", p.profile.name);
            *expected.entry(*pos).or_default() += 1;
        }
        for pos in &p.sent_chunks {
            assert!(g.chunks.is_loaded(*pos), "sent chunk {pos:?} is not loaded");
        }
        assert!(
            p.pending_chunks.len() <= MAX_OUTSTANDING_CHUNKS,
            "{} asked for {} chunks",
            p.profile.name,
            p.pending_chunks.len()
        );
    }
    let total: u64 = expected.values().map(|n| u64::from(*n)).sum();
    assert_eq!(g.chunks.total_viewers(), total, "viewer count");
    for (pos, n) in &expected {
        assert_eq!(g.chunks.viewers(*pos), Some(*n), "viewers of {pos:?}");
    }
    // Every cached chunk is viewed, or in flight without a viewer, or an unsaved edit.
    let mut allowed: HashSet<ChunkPos> = expected.keys().copied().collect();
    allowed.extend(edited.iter().copied());
    assert!(
        g.chunks.len() >= expected.len()
            && g.chunks.len() <= allowed.len() + g.chunks.outstanding_jobs(),
        "{} chunks cached, {} viewed, {} allowed, {} in flight",
        g.chunks.len(),
        expected.len(),
        allowed.len(),
        g.chunks.outstanding_jobs()
    );
}

/// What the clients saw equals what the core believes it sent.
fn check_bots(g: &Game, bots: &[Bot]) {
    let online: HashSet<Uuid> = g.players.iter().map(|p| p.profile.uuid).collect();
    let entity_ids: HashSet<i32> = g.players.iter().map(|p| p.entity_id).collect();
    for bot in bots {
        let p = g
            .players
            .iter()
            .find(|p| p.profile.uuid == bot.client.uuid)
            .expect("bot is online");
        assert_eq!(
            bot.chunks, p.sent_chunks,
            "{}: chunk mirror",
            p.profile.name
        );
        assert_eq!(bot.entities, p.visible, "{}: entity mirror", p.profile.name);
        assert!(
            bot.entities
                .iter()
                .all(|id| entity_ids.contains(id) || g.entity_id_in_use(*id)),
            "ghost entity"
        );
        assert_eq!(bot.list, online, "{}: player list", p.profile.name);
    }
}

fn soak(beat: &std::sync::atomic::AtomicU64) {
    const TICKS: u64 = 320;
    const PLAYERS: usize = 30;
    let mut rng = Prng(0x5EED_0001);
    let mut g = soak_game(PLAYERS as u32 + 4, 8, 4242, true, 4);
    let mut bots: Vec<Bot> = Vec::new();
    let mut edited: HashSet<ChunkPos> = HashSet::new();
    let mut joined = 0u32;
    let mut stats = (0u32, 0u32, 0u32, 0u32); // leaves, kicks, teleports, abandoned joins

    for tick in 0..TICKS {
        beat.store(tick + 1, Ordering::Relaxed);

        // Joins: a ramp at the start, then replacements for the ones that left.
        let want = if tick < 15 {
            ((tick + 1) * 2) as usize
        } else {
            PLAYERS
        };
        while bots.len() < want.min(PLAYERS) {
            joined += 1;
            let vd = 4 + rng.below(3) as u8;
            let client = join_as(&mut g, &format!("bot{joined}"), fresh_uuid(), vd);
            client.send(ClientAction::Loaded);
            let heading = rng.between(0.0, std::f64::consts::TAU);
            bots.push(Bot::new(client, vd, heading));
        }
        // A frontend that gives up while its player data is being read.
        if rng.one_in(25) {
            let (reply, mut rx) = oneshot::channel();
            g.join(JoinRequest {
                address: None,
                profile: profile("ghost", fresh_uuid()),
                view_distance: 5,
                reply,
            });
            drop(rx.try_recv().expect("reply").expect("accepted"));
            stats.3 += 1;
        }

        // What the bots do this tick.
        let uuids: Vec<Uuid> = bots.iter().map(|b| b.client.uuid).collect();
        for (n, bot) in bots.iter_mut().enumerate() {
            if rng.one_in(120) {
                // The server moves the player: mostly nearby, sometimes far.
                let reach = if rng.one_in(5) { 700.0 } else { 120.0 };
                let target = Position {
                    x: rng.between(-reach, reach),
                    y: 70.0,
                    z: rng.between(-reach, reach),
                };
                let rotation = Rotation {
                    yaw: 0.0,
                    pitch: 0.0,
                };
                assert!(CoreApi::teleport(&mut g, uuids[n], target, rotation));
                bot.pos = target;
                stats.2 += 1;
            }
            if rng.one_in(60) {
                bot.heading = rng.between(0.0, std::f64::consts::TAU);
            }
            for _ in 0..1 + rng.below(3) {
                bot.pos.x += bot.heading.cos() * 2.0;
                bot.pos.z += bot.heading.sin() * 2.0;
                bot.client.send(ClientAction::Move {
                    position: Some(bot.pos),
                    rotation: Some(Rotation {
                        yaw: rng.between(-180.0, 180.0) as f32,
                        pitch: 0.0,
                    }),
                    on_ground: true,
                });
            }
            if rng.one_in(90) {
                // Far too fast: refused and corrected, the bot stays where it is.
                bot.client.send(ClientAction::Move {
                    position: Some(Position {
                        x: bot.pos.x + 60.0,
                        ..bot.pos
                    }),
                    rotation: None,
                    on_ground: true,
                });
            }
            if rng.one_in(80) {
                bot.view_distance = 3 + rng.below(6) as u8;
                bot.client
                    .send(ClientAction::ViewDistance(bot.view_distance));
            }
            if rng.one_in(30) {
                bot.client.send(ClientAction::SwingArm);
            }
            if rng.one_in(50) {
                bot.client.send(ClientAction::SetSneaking(rng.one_in(2)));
            }
        }
        // Block edits in views (dirty chunks, light, block changes).
        for _ in 0..3 {
            if bots.is_empty() {
                break;
            }
            let bot = &bots[rng.below(bots.len() as u64) as usize];
            let Some(chunk) = bot
                .chunks
                .iter()
                .nth(rng.below(bot.chunks.len().max(1) as u64) as usize)
            else {
                continue;
            };
            let pos = BlockPos::new(
                chunk.x * 16 + rng.below(16) as i32,
                40 + rng.below(40) as i32,
                chunk.z * 16 + rng.below(16) as i32,
            );
            let state = if rng.one_in(2) {
                BlockState::BEDROCK
            } else {
                BlockState::AIR
            };
            if g.set_block(pos, state) {
                edited.insert(pos.chunk());
            }
        }
        // Leaving: a disconnect action, a dropped connection, or a kick.
        let mut dropped: Vec<Bot> = Vec::new();
        if tick >= 20 && rng.one_in(6) && !bots.is_empty() {
            let n = rng.below(bots.len() as u64) as usize;
            let bot = bots.remove(n);
            match rng.below(3) {
                0 => {
                    bot.client.send(ClientAction::Disconnected);
                    dropped.push(bot);
                }
                1 => drop(bot), // both channels close
                _ => {
                    assert!(CoreApi::kick(&mut g, uuids[n], "soak"));
                    stats.1 += 1;
                    dropped.push(bot);
                }
            }
            stats.0 += 1;
        }

        step(&mut g);

        for bot in &mut bots {
            bot.absorb();
            assert!(!bot.kicked, "an online bot was kicked");
        }
        for bot in &mut dropped {
            bot.absorb();
        }
        drop(dropped);
        check_cache(&g, &edited);
        check_bots(&g, &bots);
        assert_eq!(g.players.len(), bots.len(), "tick {tick}");
        assert_eq!(
            g.shared.player_count.load(Ordering::Relaxed) as usize,
            g.players.len()
        );
    }
    eprintln!(
        "soak: {joined} joins, {} leaves ({} kicks), {} teleports, {} abandoned joins, {} chunks cached at the end",
        stats.0,
        stats.1,
        stats.2,
        stats.3,
        g.chunks.len()
    );

    // Everything comes to rest.
    settle(&mut g);
    for bot in &mut bots {
        bot.absorb();
    }
    check_cache(&g, &edited);
    check_bots(&g, &bots);
    assert_eq!(g.chunks.outstanding_jobs(), 0);
    assert!(g.pending_joins.is_empty());
    for p in &g.players {
        assert!(p.pending_chunks.is_empty() && !p.view_dirty);
        let center = p.position.chunk();
        assert_eq!(p.center, Some(center));
        assert_eq!(
            p.sent_chunks,
            view_square(center, i32::from(p.view_distance)),
            "{}: the view is exactly the square around the player",
            p.profile.name
        );
    }
    // Written-back edits are evicted again; the cache holds exactly the union of the views.
    let union: HashSet<ChunkPos> = g
        .players
        .iter()
        .flat_map(|p| p.sent_chunks.iter().copied())
        .collect();
    for _ in 0..10 {
        if g.chunks.len() == union.len() {
            break;
        }
        step(&mut g);
    }
    assert_eq!(g.chunks.len(), union.len());

    // Everybody leaves: nothing stays viewed or cached.
    for bot in &bots {
        bot.client.send(ClientAction::Disconnected);
    }
    for _ in 0..10 {
        step(&mut g);
        if g.chunks.len() == 0 {
            break;
        }
    }
    assert!(g.players.is_empty());
    assert_eq!(g.chunks.total_viewers(), 0);
    assert_eq!(g.chunks.len(), 0);
    assert_eq!(g.chunks.outstanding_jobs(), 0);
    assert_eq!(g.shared.player_count.load(Ordering::Relaxed), 0);
    g.shutdown("end");
}

#[test]
fn soak_many_players_moving_teleporting_joining_and_leaving_in_a_noise_world() {
    let started = Instant::now();
    run_with_watchdog(Duration::from_secs(30), soak);
    eprintln!("soak took {:?}", started.elapsed());
}

// ---- tick time measurements (run with --ignored --nocapture) ----

struct Timings(Vec<Duration>);

impl Timings {
    fn report(&mut self, label: &str) {
        if self.0.is_empty() {
            println!("{label}: no samples");
            return;
        }
        self.0.sort_unstable();
        let n = self.0.len();
        let mean = self.0.iter().sum::<Duration>() / n as u32;
        let at = |q: f64| self.0[(((n - 1) as f64) * q).round() as usize];
        println!(
            "{label:<44} n={n:<4} min={:>8.2?} mean={:>8.2?} p50={:>8.2?} p99={:>8.2?} max={:>8.2?}",
            self.0[0],
            mean,
            at(0.5),
            at(0.99),
            self.0[n - 1]
        );
    }
}

/// 20 stored players on a grid, 160 blocks apart: their views overlap only partly.
fn perf_state() -> (MemState, Vec<Uuid>) {
    let state = MemState::default();
    let mut ids = Vec::new();
    for n in 0..20u32 {
        let uuid = Uuid::from_u128(0x1000 + u128::from(n));
        let (col, row) = (n % 5, n / 5);
        let data = PlayerData {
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
                x: f64::from(col) * 160.0 - 320.0 + 0.5,
                y: 80.0,
                z: f64::from(row) * 160.0 - 240.0 + 0.5,
            },
            rotation: Rotation {
                yaw: 0.0,
                pitch: 0.0,
            },
            game_mode: GameMode::Survival,
            health: 20.0,
            air_supply: composter_world::persist::MAX_AIR_SUPPLY,
            ticks_frozen: 0,
            food: 20,
            saturation: 5.0,
            held_slot: 0,
            inventory: Vec::new(),
        };
        state.inner.lock().unwrap().players.insert(uuid, data);
        ids.push(uuid);
    }
    (state, ids)
}

struct PerfWorld {
    g: Game,
    clients: Vec<Client>,
    pos: Vec<Position>,
    heading: Vec<f64>,
    rng: Prng,
}

impl PerfWorld {
    fn new(view: u8, strict: bool) -> Self {
        let (state, ids) = perf_state();
        let mut cfg = config(20, view);
        cfg.worker_threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .clamp(1, 4);
        let mut g = game_with(
            cfg,
            Arc::new(NoiseGenerator::new(77)),
            Box::new(NullStorage),
            Box::new(state),
        );
        if strict {
            g.chunk_load_cap = MAX_OUTSTANDING_CHUNKS;
            g.chunks.apply_cap = MAX_CHUNK_APPLIES_PER_TICK;
            g.per_packet_moves = false;
        }
        let mut clients = Vec::new();
        for (n, uuid) in ids.iter().enumerate() {
            let (reply, mut rx) = oneshot::channel();
            g.join(JoinRequest {
                address: None,
                profile: profile(&format!("p{n}"), *uuid),
                view_distance: view,
                reply,
            });
            let connection = rx.try_recv().expect("reply").expect("accepted");
            let client = Client {
                uuid: *uuid,
                actions: connection.actions,
                updates: connection.updates,
            };
            client.send(ClientAction::Loaded);
            clients.push(client);
        }
        Self {
            g,
            clients,
            pos: Vec::new(),
            heading: (0..20).map(|n| f64::from(n) * 0.7).collect(),
            rng: Prng(99),
        }
    }

    fn drain_clients(&mut self) {
        for c in &mut self.clients {
            while c.updates.try_recv().is_ok() {}
        }
    }

    fn walk(&mut self) {
        if self.pos.is_empty() {
            self.pos = self.g.players.iter().map(|p| p.position).collect();
        }
        for n in 0..self.clients.len() {
            if self.rng.one_in(100) {
                self.heading[n] = self.rng.between(0.0, std::f64::consts::TAU);
            }
            // Walking speed: 4.3 blocks per second = about 0.2 per tick.
            self.pos[n].x += self.heading[n].cos() * 0.22;
            self.pos[n].z += self.heading[n].sin() * 0.22;
            self.clients[n].send(ClientAction::Move {
                position: Some(self.pos[n]),
                rotation: None,
                on_ground: true,
            });
        }
    }

    /// One tick paced like the server loop (no waiting for the workers); returns its duration.
    fn paced_tick(&mut self) -> Duration {
        let started = Instant::now();
        self.g.tick();
        let took = started.elapsed();
        self.drain_clients();
        if let Some(rest) = Duration::from_millis(50).checked_sub(started.elapsed()) {
            std::thread::sleep(rest);
        }
        took
    }

    /// One tick after waiting for every result (all arrive in this tick); returns its duration.
    fn eager_tick(&mut self) -> Duration {
        assert!(self.g.chunks.wait_idle());
        let started = Instant::now();
        self.g.tick();
        let took = started.elapsed();
        self.drain_clients();
        took
    }

    fn all_settled(&self) -> bool {
        !busy(&self.g)
    }
}

fn perf_scenario(view: u8, strict: bool) {
    let label = format!(
        "view {view}, {}",
        if strict { "strict limits" } else { "no limits" }
    );
    println!("--- {label}: 20 players, 160 blocks apart, noise world ---");

    // The join storm, ticks paced like the server (workers run in between).
    let mut w = PerfWorld::new(view, strict);
    let mut paced = Timings(Vec::new());
    let storm_started = Instant::now();
    loop {
        paced.0.push(w.paced_tick());
        if w.all_settled() || paced.0.len() > 2000 {
            break;
        }
    }
    println!(
        "join storm settled after {} ticks, {:?} wall, {} chunks cached",
        paced.0.len(),
        storm_started.elapsed(),
        w.g.chunks.len()
    );
    paced.report("join storm, paced ticks");

    // Steady walking, paced.
    let mut steady = Timings(Vec::new());
    for _ in 0..200 {
        w.walk();
        steady.0.push(w.paced_tick());
    }
    steady.report("steady walking, paced ticks");
    println!(
        "  (cache {} chunks, {} outstanding)",
        w.g.chunks.len(),
        w.g.chunks.outstanding_jobs()
    );

    // The same storm with every result applied in one tick (the worst tick the thread can get).
    let mut w = PerfWorld::new(view, strict);
    let mut eager = Timings(Vec::new());
    loop {
        eager.0.push(w.eager_tick());
        if w.all_settled() || eager.0.len() > 2000 {
            break;
        }
    }
    eager.report("join storm, results applied together");
}

#[test]
#[ignore = "measurement"]
fn tick_time_with_20_players() {
    println!(
        "available_parallelism = {:?}",
        std::thread::available_parallelism()
    );
    perf_scenario(10, true);
    perf_scenario(8, true);
    perf_scenario(10, false);
}

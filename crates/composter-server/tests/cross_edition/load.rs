//! Local-only 10 Java + 10 Bedrock load gate. These are protocol bots, not GUI clients.
//! Use --ignored --nocapture; the short smoke and the full 30-minute gate are separate.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Instant;
use tokio::task::JoinSet;

const RADIUS: u8 = 10;
const BOTS: usize = 20;
const CELLS: usize = (2 * RADIUS as usize + 1).pow(2);

async fn start(samples: mpsc::SyncSender<(u64, Duration)>) -> World {
    let core = Server::builder(CoreConfig {
        max_players: BOTS as u32,
        max_view_distance: RADIUS,
        ..CoreConfig::default()
    })
    .generator(Arc::new(FlatGenerator))
    .tick_samples(samples)
    .spawn();
    let java = JavaFrontend::start(
        JavaConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            online_mode: false,
            max_connections_per_ip: BOTS,
            ..JavaConfig::default()
        },
        core.clone(),
    )
    .await
    .unwrap();
    let bedrock = BedrockFrontend::bind(
        BedrockConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            max_sessions_per_ip: BOTS,
            max_pending_per_ip: BOTS,
            ..BedrockConfig::default()
        },
        core.clone(),
    )
    .await
    .unwrap();
    World {
        java_addr: java.local_addr(),
        bedrock_addr: bedrock.local_addr(),
        core,
        java: Some(java),
        bedrock: Some(bedrock),
    }
}

// Walk continuously inside the initial chunk, with a different phase per client.
fn path(slot: usize, count: &AtomicU64) -> (f64, f64) {
    let step = count.fetch_add(1, Ordering::Relaxed);
    let phase = step as f64 * 0.055 + slot as f64 * std::f64::consts::TAU / BOTS as f64;
    (4.5 + 3.0 * phase.cos(), 4.5 + 3.0 * phase.sin())
}

// Observe already-decoded Java position updates; no extra connections,
// commands, packets or server-side hooks. Two viewers cover one another.
// Keep their samples separate so a duplicate broadcast cannot inflate a count.
#[derive(Default)]
struct Motion {
    updates: std::sync::Mutex<HashMap<i32, [u64; 2]>>,
}

impl Motion {
    fn take(&self) -> HashMap<i32, [u64; 2]> {
        std::mem::take(&mut *self.updates.lock().unwrap())
    }
}

pub(super) async fn java_bot(addr: SocketAddr, slot: usize, count: Arc<AtomicU64>) {
    observed_bot(addr, slot, count, None).await
}

async fn observed_bot(addr: SocketAddr, slot: usize, count: Arc<AtomicU64>, motion: Option<Arc<Motion>>) {
    let (mut c, _) = Client::enter_with_view(addr, &format!("Java{slot}"), RADIUS).await;
    let player_type = composter_data::entities::id("minecraft:player").unwrap() as i32;
    let mut last = HashMap::<i32, (f64, f64)>::new();
    let mut timer = tokio::time::interval(Duration::from_millis(50));
    loop {
        tokio::select! {
            _ = timer.tick() => {
                let (x, z) = path(slot, &count);
                c.send(&play_in::MovePlayerPosRot {
                    x, y: -60.0, z, yaw: 0., pitch: 0.,
                    on_ground: true, horizontal_collision: false,
                }).await;
                c.send(&play_in::ClientTickEnd).await;
            }
            ev = c.next_event() => match ev.expect("Java connection closed") {
                Ev::KeepAlive(id) => c.send(&play_in::KeepAlive { id }).await,
                Ev::Disconnect(reason) => panic!("Java {slot} disconnected: {reason}"),
                Ev::AddEntity(a) if motion.is_some() && a.entity_type == player_type => {
                    last.insert(a.entity_id, (a.x, a.z));
                }
                Ev::EntitySync(s) if motion.is_some() => {
                    if let Some(previous) = last.get_mut(&s.entity_id) {
                        let delta = (s.x - previous.0).hypot(s.z - previous.1);
                        *previous = (s.x, s.z);
                        // Disregard rotation-only packets, rounding and off-path joins.
                        let radius = (s.x - 4.5).hypot(s.z - 4.5);
                        if delta > 0.05 && (radius - 3.0).abs() < 0.01 {
                            let mut updates = motion.as_ref().unwrap().updates.lock().unwrap();
                            updates.entry(s.entity_id).or_default()[slot] += 1;
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

pub(super) async fn bedrock_bot(addr: SocketAddr, slot: usize, count: Arc<AtomicU64>) {
    let protocol = if slot.is_multiple_of(2) { V2225 } else { V2259 };
    let mut c = BedrockClient::connect(addr, &ClientConfig::new(protocol, &format!("BE{slot}")))
        .await
        .expect("Bedrock login");
    c.spawn(i32::from(RADIUS), CELLS)
        .await
        .expect("Bedrock spawn");
    c.send(composter_bedrock_protocol::packets::SetPlayerFurnaceOptions {
        furnace_type: 2,
        left_tab: 3,
        layout: 2,
        filtering: true,
    }).await.unwrap();
    let mut timer = tokio::time::interval(Duration::from_millis(50));
    loop {
        tokio::select! {
            _ = timer.tick() => {
                let (x, z) = path(slot, &count);
                c.send_input(Vec3::new(x as f32, -58.38, z as f32), 0., 0., &[]).await.unwrap();
            }
            packet = c.recv() => {
                let packet = packet.expect("Bedrock connection closed");
                assert!(!matches!(packet, BePacket::Disconnect(_)), "Bedrock {slot} disconnected");
            }
        }
    }
}

async fn measure(seconds: u64) {
    let (tx, rx) = mpsc::sync_channel(4096);
    let world = start(tx).await;
    let mut clients = JoinSet::new();
    let ticks: Vec<_> = (0..BOTS).map(|_| Arc::new(AtomicU64::new(0))).collect();
    let motion = Arc::new(Motion::default());
    for (slot, count) in ticks.iter().enumerate() {
        if slot < BOTS / 2 {
            let probe = (slot < 2).then(|| motion.clone());
            clients.spawn(observed_bot(world.java_addr, slot, count.clone(), probe));
        } else {
            clients.spawn(bedrock_bot(world.bedrock_addr, slot, count.clone()));
        }
    }
    let ready = timeout(Duration::from_secs(120), async {
        while ticks.iter().any(|n| n.load(Ordering::Relaxed) < 20) {
            if !clients.is_empty() && clients.try_join_next().is_some() {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        true
    })
    .await
    .unwrap_or(false);
    let snapshot = || {
        ticks
            .iter()
            .map(|n| n.load(Ordering::Relaxed))
            .collect::<Vec<_>>()
    };
    let before = snapshot();
    let mut durations = Vec::new();
    let mut previous = rx.try_iter().last().map(|(seq, _)| seq);
    let mut contiguous = true;
    motion.take(); // discard the login and initial positioning phase
    let mut identities = Vec::new();
    let mut min_moves = u64::MAX;
    let mut windows = 0;
    let began = Instant::now();
    let mut connected = ready;
    while connected && began.elapsed() < Duration::from_secs(seconds) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        connected = world.core.player_count() == BOTS as u32
            && !world.core.is_finished()
            && clients.try_join_next().is_none();
        if began.elapsed().as_secs() / 5 > windows {
            let seen = motion.take();
            let mut ids: Vec<_> = seen.keys().copied().collect();
            ids.sort_unstable();
            if windows == 0 {
                identities = ids.clone();
            }
            if ids != identities || ids.len() != BOTS {
                min_moves = 0;
            }
            for [a, b] in seen.values() {
                min_moves = min_moves.min(*a.max(b));
            }
            windows += 1;
        }
        for (seq, duration) in rx.try_iter() {
            contiguous &= previous.is_none_or(|prev| seq == prev + 1);
            previous = Some(seq);
            durations.push(duration.as_secs_f64() * 1000.0);
        }
    }
    let elapsed = began.elapsed().as_secs_f64();
    let after = snapshot();
    clients.shutdown().await;
    world.stop().await;
    assert!(
        ready,
        "not all 20 clients loaded {CELLS} chunks and moved: {before:?}"
    );
    assert!(connected, "lost a client or the server during measurement");
    assert!(contiguous && !durations.is_empty(), "lost tick samples");
    let min_inputs = after.iter().zip(before).map(|(a, b)| a - b).min().unwrap();
    durations.sort_unstable_by(f64::total_cmp);
    let n = durations.len();
    let mean = durations.iter().sum::<f64>() / n as f64;
    let p99 = durations[(n * 99).div_ceil(100) - 1];
    let tps = n as f64 / elapsed;
    eprintln!(
        "clients={BOTS} view={RADIUS} seconds={elapsed:.2} inputs_min={min_inputs} ticks={n} TPS={tps:.3} mean_ms={mean:.3} p99_ms={p99:.3}"
    );
    eprintln!("observed_players={} windows_5s={windows} min_position_changes={min_moves}", identities.len());
    assert_eq!(windows, seconds / 5);
    assert_eq!(identities.len(), BOTS);
    assert!(min_moves >= 10, "not every player moved on the path in every 5s window");
    assert!(min_inputs >= 19 * seconds, "client input stalled");
    assert!(
        n + 2 >= seconds as usize * 20,
        "server did not maintain 20 TPS"
    );
    assert!(mean < 50. && p99 < 100., "MSPT limits exceeded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "20 active protocol clients; short diagnostic only"]
async fn mixed_load_smoke() {
    measure(20).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "30-minute parity load gate"]
async fn mixed_load_30_minutes() {
    measure(1800).await;
}

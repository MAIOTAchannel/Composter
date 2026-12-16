//! Full stack: tick-thread core + Java frontend + the real plugin host running the real test
//! plugin (`bridge/test-plugin`), driven by a Java protocol test client.
//!
//! A JVM can be created only once per process, so everything runs as ordered scenarios on one
//! server in the single test `plugin_stack`. The test skips with a message when Java, the
//! bridge or the test plugin are not built (`pwsh bridge/build.ps1`).

use std::collections::VecDeque;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use composter_anvil::AnvilStorage;
use composter_bukkit::BukkitConfig;
use composter_core::session::GameMode;
use composter_core::{CoreConfig, Server, ServerHandle};
use composter_java::{JavaConfig, JavaFrontend};
use composter_java_protocol::PROTOCOL_VERSION;
use composter_java_protocol::codec::Identifier;
use composter_java_protocol::frame::{FrameDecoder, FrameEncoder};
use composter_java_protocol::generated::packet_ids::{
    configuration::clientbound as cfg, play::clientbound as pb,
};
use composter_java_protocol::packets::handshake::{Intent, Intention};
use composter_java_protocol::packets::login::{
    LoginAcknowledged, LoginFinished, LoginHello, SetCompression,
};
use composter_java_protocol::packets::play::clientbound as play_out;
use composter_java_protocol::packets::play::serverbound as play_in;
use composter_java_protocol::packets::play::{self, UntrustedItemStack};
use composter_java_protocol::packets::{
    ClientInformation, KnownPack, Packet, configuration, write_packet,
};
use composter_java_protocol::sync::registry_data_packets;
use composter_world::{BlockState, ChunkPos, ChunkStorage, FlatGenerator};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tracing_subscriber::fmt::MakeWriter;
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(20);
const VIEW: u8 = 3;
const CHUNKS: usize = (2 * VIEW as usize + 1) * (2 * VIEW as usize + 1);

// The server binary's own plugin wiring (`plugins::build`, `ExitLink`), compiled into this test.
#[allow(dead_code)]
#[path = "../src/config.rs"]
mod config;
#[allow(dead_code)]
#[path = "../src/plugins.rs"]
mod plugins;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

// ---- log capture -------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<String>>);

impl io::Write for Logs {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap()
            .push_str(&String::from_utf8_lossy(buf));
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Logs {
    type Writer = Logs;
    fn make_writer(&'a self) -> Logs {
        self.clone()
    }
}

impl Logs {
    fn text(&self) -> String {
        self.0.lock().unwrap().clone()
    }

    fn count(&self, needle: &str) -> usize {
        self.text().matches(needle).count()
    }

    async fn wait_for(&self, needle: &str) {
        let start = Instant::now();
        while self.count(needle) == 0 {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "log never contained {needle:?}:\n{}",
                self.text()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

// ---- test client ---------------------------------------------------------------------------

#[allow(dead_code)]
#[derive(Debug)]
enum Ev {
    Position(play_out::PlayerPosition),
    Chunk,
    Chat(String),
    Block(i32, i32, i32, i32),
    Ack(i32),
    Slot(i32),
    Disconnect(String),
    Other(i32),
}

struct Client {
    stream: TcpStream,
    rbuf: BytesMut,
    decoder: FrameDecoder,
    encoder: FrameEncoder,
    backlog: VecDeque<Ev>,
    sequence: i32,
}

impl Client {
    async fn send<P: Packet>(&mut self, packet: &P) {
        let mut out = BytesMut::new();
        write_packet(packet, &mut self.encoder, &mut out).unwrap();
        let _ = self.stream.write_all(&out).await;
    }

    async fn frame(&mut self) -> Option<(i32, Bytes)> {
        loop {
            if let Some(frame) = self
                .decoder
                .decode(&mut self.rbuf)
                .expect("server sent a malformed frame")
            {
                return Some(frame);
            }
            match timeout(WAIT, self.stream.read_buf(&mut self.rbuf)).await {
                Err(_) => panic!("timed out waiting for the server"),
                Ok(Ok(0)) | Ok(Err(_)) => return None,
                Ok(Ok(_)) => {}
            }
        }
    }

    async fn expect<P: Packet>(&mut self) -> P {
        let (id, body) = self.frame().await.expect("connection closed");
        assert_eq!(id, P::ID, "unexpected packet id");
        P::from_body(&body).expect("malformed packet body")
    }

    /// Login and configuration, then play until the join teleport and the initial chunks were
    /// read; confirms the teleport and reports the client as loaded. Chat that arrives on the
    /// way is kept for `next_event`.
    async fn enter(addr: SocketAddr, name: &str) -> Self {
        let stream = timeout(WAIT, TcpStream::connect(addr))
            .await
            .unwrap()
            .unwrap();
        let mut c = Client {
            stream,
            rbuf: BytesMut::new(),
            decoder: FrameDecoder::new(),
            encoder: FrameEncoder::new(),
            backlog: VecDeque::new(),
            sequence: 0,
        };
        c.send(&Intention {
            protocol_version: PROTOCOL_VERSION,
            server_address: "localhost".into(),
            server_port: 25565,
            intent: Intent::Login,
        })
        .await;
        c.send(&LoginHello {
            name: name.into(),
            profile_id: Uuid::nil(),
        })
        .await;
        let compression: SetCompression = c.expect().await;
        c.decoder.set_compression(compression.threshold);
        c.encoder.set_compression(compression.threshold);
        let finished: LoginFinished = c.expect().await;
        assert_eq!(finished.name, name);
        c.send(&LoginAcknowledged).await;

        let (id, _) = c.frame().await.unwrap();
        assert_eq!(id, cfg::CUSTOM_PAYLOAD);
        let features: configuration::clientbound::UpdateEnabledFeatures = c.expect().await;
        assert_eq!(features.features, vec![Identifier::minecraft("vanilla")]);
        let packs: configuration::clientbound::SelectKnownPacks = c.expect().await;
        assert_eq!(packs.packs, vec![KnownPack::vanilla_core()]);
        c.send(&configuration::serverbound::ClientInformationPacket(
            ClientInformation {
                view_distance: VIEW as i8,
                ..ClientInformation::default()
            },
        ))
        .await;
        c.send(&configuration::serverbound::SelectKnownPacks { packs: packs.packs })
            .await;
        for _ in registry_data_packets() {
            let _: configuration::clientbound::RegistryData = c.expect().await;
        }
        let (id, _) = c.frame().await.unwrap();
        assert_eq!(id, cfg::UPDATE_TAGS);
        let _: configuration::clientbound::FinishConfiguration = c.expect().await;
        c.send(&configuration::serverbound::FinishConfiguration)
            .await;

        let mut chunks = 0;
        let mut teleport = None;
        let mut chats = Vec::new();
        while chunks < CHUNKS {
            match c.next_event().await.expect("closed while joining") {
                Ev::Chunk => chunks += 1,
                Ev::Position(p) => teleport = Some(p),
                ev @ Ev::Chat(_) => chats.push(ev),
                _ => {}
            }
        }
        c.backlog.extend(chats);
        let p = teleport.expect("join teleport");
        c.confirm(&p).await;
        c.send(&play_in::PlayerLoaded).await;
        c
    }

    async fn confirm(&mut self, p: &play_out::PlayerPosition) {
        self.send(&play_in::AcceptTeleportation {
            teleport_id: p.teleport_id,
            x: p.x,
            y: p.y,
            z: p.z,
            yaw: p.yaw,
            pitch: p.pitch,
        })
        .await;
    }

    async fn next_event(&mut self) -> Option<Ev> {
        if let Some(ev) = self.backlog.pop_front() {
            return Some(ev);
        }
        loop {
            let (id, body) = self.frame().await?;
            let ev = match id {
                pb::PLAYER_POSITION => {
                    Ev::Position(play_out::PlayerPosition::from_body(&body).unwrap())
                }
                pb::LEVEL_CHUNK_WITH_LIGHT => Ev::Chunk,
                pb::CHUNK_BATCH_FINISHED => {
                    self.send(&play_in::ChunkBatchReceived {
                        desired_chunks_per_tick: 25.0,
                    })
                    .await;
                    Ev::Other(id)
                }
                pb::KEEP_ALIVE => {
                    let id = play_out::KeepAlive::from_body(&body).unwrap().id;
                    self.send(&play_in::KeepAlive { id }).await;
                    continue;
                }
                pb::SYSTEM_CHAT => Ev::Chat(
                    play_out::SystemChat::from_body(&body)
                        .unwrap()
                        .content
                        .plain_text(),
                ),
                pb::SECTION_BLOCKS_UPDATE => {
                    let batch = play_out::SectionBlocksUpdate::from_body(&body).unwrap();
                    self.backlog.extend(batch.changes.into_iter().map(|(local, state)| {
                        Ev::Block(
                            batch.section_x * 16 + i32::from(local >> 8),
                            batch.section_y * 16 + i32::from(local & 15),
                            batch.section_z * 16 + i32::from((local >> 4) & 15),
                            state as i32,
                        )
                    }));
                    self.backlog.pop_front().expect("empty section update")
                }
                pb::BLOCK_UPDATE => {
                    let p = play_out::BlockUpdate::from_body(&body).unwrap();
                    Ev::Block(p.pos.x, p.pos.y, p.pos.z, p.state)
                }
                pb::BLOCK_CHANGED_ACK => Ev::Ack(
                    play_out::BlockChangedAck::from_body(&body)
                        .unwrap()
                        .sequence,
                ),
                pb::SET_PLAYER_INVENTORY => {
                    Ev::Slot(play_out::SetPlayerInventory::from_body(&body).unwrap().slot)
                }
                pb::DISCONNECT => Ev::Disconnect(
                    play_out::Disconnect::from_body(&body)
                        .unwrap()
                        .reason
                        .plain_text(),
                ),
                other => Ev::Other(other),
            };
            return Some(ev);
        }
    }

    async fn wait_for<T>(&mut self, mut f: impl FnMut(&Ev) -> Option<T>) -> T {
        loop {
            let ev = self
                .next_event()
                .await
                .expect("connection closed while waiting for an event");
            if let Some(found) = f(&ev) {
                return found;
            }
        }
    }

    /// Waits for a chat line accepted by `f`.
    async fn chat(&mut self, f: impl Fn(&str) -> bool) -> String {
        self.wait_for(|e| match e {
            Ev::Chat(t) if f(t) => Some(t.clone()),
            _ => None,
        })
        .await
    }

    async fn say(&mut self, message: &str) {
        self.send(&play_in::Chat {
            message: message.into(),
            timestamp: 0,
            salt: 0,
            signature: None,
            last_seen_offset: 0,
            last_seen_acknowledged: [0; 3],
            last_seen_checksum: 0,
        })
        .await;
    }

    async fn command(&mut self, command: &str) {
        self.send(&play_in::ChatCommand {
            command: command.into(),
        })
        .await;
    }

    async fn walk_to(&mut self, x: f64) {
        self.send(&play_in::MovePlayerPos {
            x,
            y: -60.0,
            z: 5.5, // where /setstone put the player
            on_ground: true,
            horizontal_collision: false,
        })
        .await;
        // The core limits how far a player may move within one tick: one step per tick.
        tokio::time::sleep(Duration::from_millis(120)).await;
    }

    async fn dig(&mut self, x: i32, y: i32, z: i32) -> i32 {
        self.sequence += 1;
        let sequence = self.sequence;
        self.send(&play_in::PlayerAction {
            action: play::player_action::START_DESTROY_BLOCK,
            pos: composter_java_protocol::codec::BlockPos::new(x, y, z),
            face: play::direction::UP,
            sequence,
        })
        .await;
        sequence
    }

    async fn place_on_top(&mut self, x: i32, y: i32, z: i32) -> i32 {
        self.sequence += 1;
        let sequence = self.sequence;
        self.send(&play_in::UseItemOn {
            hand: play::hand::MAIN_HAND,
            pos: composter_java_protocol::codec::BlockPos::new(x, y, z),
            face: i32::from(play::direction::UP),
            click_x: 0.5,
            click_y: 1.0,
            click_z: 0.5,
            inside: false,
            world_border_hit: false,
            sequence,
        })
        .await;
        sequence
    }

    async fn pick_to_hotbar(&mut self, item: &str) {
        let item = composter_data::items::id(item).unwrap() as i32;
        self.send(&play_in::SetCreativeModeSlot {
            slot: 36,
            item: Some(UntrustedItemStack {
                item,
                count: 64,
                components: vec![(1, vec![64])],
                removed: vec![3],
            }),
        })
        .await;
        self.send(&play_in::SetCarriedItem { slot: 0 }).await;
    }

    /// Everything up to and including the acknowledgement of `sequence`.
    async fn until_ack(&mut self, sequence: i32) -> Vec<Ev> {
        let mut seen = Vec::new();
        loop {
            let ev = self
                .next_event()
                .await
                .expect("connection closed while waiting for an acknowledgement");
            let done = matches!(ev, Ev::Ack(s) if s == sequence);
            seen.push(ev);
            if done {
                return seen;
            }
        }
    }
}

fn blocks_in(events: &[Ev]) -> Vec<(i32, i32, i32, i32)> {
    events
        .iter()
        .filter_map(|e| match e {
            Ev::Block(x, y, z, s) => Some((*x, *y, *z, *s)),
            _ => None,
        })
        .collect()
}

fn stone_state() -> u32 {
    composter_data::items::block_state(composter_data::items::id("minecraft:stone").unwrap())
        .unwrap()
        .0
}

// ---- the scenarios -----------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugin_stack() {
    let root = repo_root();
    let plugin_jar = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let tmp =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("plugins-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let plugins_dir = tmp.join("plugins");
    let world_dir = tmp.join("world");
    std::fs::create_dir_all(&plugins_dir).unwrap();

    let java_home = root.join(".tools/jdk-25");
    let bukkit = BukkitConfig::new(
        &java_home,
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        &plugins_dir,
    );
    if let Err(error) = bukkit.validate() {
        eprintln!("SKIPPED plugin_stack: {error}");
        return;
    }
    if !plugin_jar.is_file() {
        eprintln!(
            "SKIPPED plugin_stack: test plugin not built ({}); run `pwsh bridge/build.ps1`",
            plugin_jar.display()
        );
        return;
    }
    std::fs::copy(&plugin_jar, plugins_dir.join("composter-test-plugin.jar")).unwrap();

    let logs = Logs::default();
    tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .init();

    // -- start everything (built exactly as the server binary builds it) ---
    let host = plugins::build(&config::PluginSettings {
        enabled: true,
        java_home: java_home.to_string_lossy().into_owned(),
        bridge_jar: root.join("bridge/target/composter-bridge.jar"),
        libs_dir: root.join("bridge/target/libs"),
        plugins_dir: plugins_dir.clone(),
    })
    .expect("plugin host builds");
    let core: ServerHandle = Server::builder(CoreConfig {
        max_players: 4,
        max_view_distance: VIEW,
        default_game_mode: GameMode::Creative,
        ..CoreConfig::default()
    })
    .generator(std::sync::Arc::new(FlatGenerator))
    .storage(Box::new(AnvilStorage::open(&world_dir).unwrap()))
    .extension(host.extension)
    .spawn();
    // As in main.rs: the JVM's exit hook can reach the core once it exists.
    host.exit.attach(&core);
    // A failing assertion must not leave the tick thread (and the JVM) running.
    let _stop = StopOnDrop(core.clone());
    let frontend = JavaFrontend::start(
        JavaConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            // The test client logs in without authentication.
            online_mode: false,
            setup_timeout: Duration::from_secs(60),
            keep_alive_interval: Duration::from_secs(600),
            ..JavaConfig::default()
        },
        core.clone(),
    )
    .await
    .expect("frontend starts");
    let addr = frontend.local_addr();
    logs.wait_for("TestPlugin enabled; greeting=Hello from config,")
        .await;
    logs.wait_for("plugin host started").await;

    // -- join: the plugin's modified join message reaches the client ---
    let mut alice = Client::enter(addr, "Alice").await;
    let joined = alice.chat(|t| t.contains("joined")).await;
    assert!(joined.ends_with("Alice joined (test)"), "{joined:?}");
    assert!(!joined.contains("joined the game"));
    let mut bob = Client::enter(addr, "Bob").await;
    assert!(
        alice
            .chat(|t| t.contains("Bob joined"))
            .await
            .ends_with("Bob joined (test)")
    );
    eprintln!("scenario ok: join");

    // -- chat: blocked is dropped, other chat is rewritten ---
    alice.say("hello there").await;
    assert_eq!(
        bob.chat(|t| t.starts_with("<Alice>")).await,
        "<Alice> [T] hello there"
    );
    alice.say("this is blocked text").await;
    alice.say("after").await;
    assert_eq!(
        bob.chat(|t| t.starts_with("<Alice>")).await,
        "<Alice> [T] after",
        "the blocked message must not have been broadcast"
    );
    assert_eq!(
        alice.chat(|t| t.starts_with("<Alice> [T] hello")).await,
        "<Alice> [T] hello there"
    );
    // The event's format and recipients are honoured (the bridge delivers the line itself).
    alice.say("fmt").await;
    assert_eq!(
        bob.chat(|t| t.starts_with("[F]")).await,
        "[F] Alice said: fmt"
    );
    alice.say("hide").await; // the plugin removes Bob from the recipients
    alice.say("after hide").await;
    assert_eq!(
        bob.chat(|t| t.starts_with("<Alice>")).await,
        "<Alice> [T] after hide",
        "Bob must not receive the message he was removed from"
    );
    assert_eq!(
        alice.chat(|t| t.starts_with("<Alice> hide")).await,
        "<Alice> hide"
    );
    eprintln!("scenario ok: chat");

    // -- commands ---
    alice.command("hello").await;
    assert_eq!(
        alice.chat(|t| t.contains("Hello from")).await,
        "Hello from config, Alice"
    );
    alice.command("nosuchcommand").await;
    assert_eq!(
        alice.chat(|t| t.contains("command")).await,
        "Unknown command"
    );
    eprintln!("scenario ok: commands");

    // -- bedrock is protected by the plugin; other blocks break normally ---
    let seq = alice.dig(0, -64, 0).await;
    let events = alice.until_ack(seq).await;
    assert_eq!(
        blocks_in(&events),
        vec![(0, -64, 0, BlockState::BEDROCK.0 as i32)],
        "cancelled: resynced with the true state"
    );
    let seq = alice.dig(1, -61, 0).await;
    let events = alice.until_ack(seq).await;
    assert_eq!(blocks_in(&events), vec![(1, -61, 0, 0)]);
    eprintln!("scenario ok: block break");

    // -- placing: stone is fine, TNT is cancelled by the plugin ---
    alice.pick_to_hotbar("minecraft:stone").await;
    let seq = alice.place_on_top(3, -61, 0).await;
    let events = alice.until_ack(seq).await;
    assert_eq!(blocks_in(&events), vec![(3, -60, 0, stone_state() as i32)]);
    alice.pick_to_hotbar("minecraft:tnt").await;
    let seq = alice.place_on_top(4, -61, 0).await;
    let events = alice.until_ack(seq).await;
    assert!(
        blocks_in(&events).contains(&(4, -60, 0, 0)),
        "cancelled: resynced as air: {events:?}"
    );
    alice.command("status").await;
    let status = alice.chat(|t| t.starts_with("status:")).await;
    assert!(
        status.contains("places=2") && status.contains("players=2"),
        "{status}"
    );
    eprintln!("scenario ok: block place");

    // -- /setstone: block change for both players, then the player is teleported ---
    alice.command("setstone 5 -61 5").await;
    let (x, y, z, state) = alice
        .wait_for(|e| match e {
            Ev::Block(5, -61, 5, s) => Some((5, -61, 5, *s)),
            _ => None,
        })
        .await;
    assert_eq!((x, y, z, state), (5, -61, 5, stone_state() as i32));
    let position = alice
        .wait_for(|e| match e {
            Ev::Position(p) => Some(*p),
            _ => None,
        })
        .await;
    assert_eq!((position.x, position.y, position.z), (5.5, -60.0, 5.5));
    alice.confirm(&position).await;
    let seen = bob
        .wait_for(|e| match e {
            Ev::Block(5, -61, 5, s) => Some(*s),
            _ => None,
        })
        .await;
    assert_eq!(seen, stone_state() as i32);
    eprintln!("scenario ok: setstone + teleport");

    // -- forbidden region: past x = 100 the plugin cancels and the core teleports back ---
    let mut x = 5.5;
    while x < 99.0 {
        x = (x + 9.0_f64).min(99.0);
        alice.walk_to(x).await;
    }
    alice.walk_to(101.5).await;
    let back = alice
        .wait_for(|e| match e {
            Ev::Position(p) => Some(*p),
            _ => None,
        })
        .await;
    assert_eq!(back.x, 99.0, "put back at the last accepted position");
    alice.confirm(&back).await;
    eprintln!("scenario ok: move rule");

    // -- the plugin's repeating task runs ---
    let first = repeat_number(&alice.chat(|t| t.starts_with("[test] repeat ")).await);
    let second = loop {
        let n = repeat_number(&alice.chat(|t| t.starts_with("[test] repeat ")).await);
        if n > first {
            break n;
        }
    };
    assert!(second > first);
    eprintln!("scenario ok: scheduler");

    // -- console: handled by the plugin; unknown ones are logged ---
    assert!(core.console_command("hello".into()));
    logs.wait_for("Hello from config, CONSOLE").await;
    assert!(core.console_command("/definitely-not-a-command".into()));
    logs.wait_for("Unknown command").await;
    eprintln!("scenario ok: console");

    // -- the JVM exit hook: what a plugin's `System.exit` triggers, minus the exit itself ---
    // The test plugin runs the hook's logic on a side thread (`Bridge.runExitHook`): it asks the
    // host to stop the server and waits for the tick thread, exactly as the shutdown hook does.
    // (Calling `System.exit` here would kill the test process; that call itself is untested.)
    assert!(logs.count("TestPlugin disabled") == 0);
    alice.command("exithook").await;
    let reason = alice
        .wait_for(|e| match e {
            Ev::Disconnect(r) => Some(r.clone()),
            _ => None,
        })
        .await;
    assert_eq!(reason, "Server closed");
    logs.wait_for("EXITHOOK returned after").await;
    assert!(
        core.is_finished(),
        "the hook returned before the tick thread finished"
    );
    assert!(!core.has_panicked());
    frontend.shutdown().await;
    assert_eq!(
        logs.count("TestPlugin disabled"),
        1,
        "onDisable ran: {}",
        logs.text()
    );

    // The world was saved: reopen it and look at the stone from /setstone.
    let mut storage = AnvilStorage::open(&world_dir).unwrap();
    let chunk = storage
        .load(ChunkPos { x: 0, z: 0 })
        .unwrap()
        .expect("chunk saved");
    assert_eq!(chunk.get_block(5, -61, 5).0, stone_state());
    assert_eq!(chunk.get_block(1, -61, 0), BlockState::AIR);
    assert_eq!(chunk.get_block(0, -64, 0), BlockState::BEDROCK);
    eprintln!("scenario ok: stop + save");
    let _ = bob;
    let _ = std::fs::remove_dir_all(&tmp);
}

struct StopOnDrop(ServerHandle);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.shutdown();
    }
}

fn repeat_number(line: &str) -> u32 {
    line.trim_start_matches("[test] repeat ")
        .trim()
        .parse()
        .unwrap()
}

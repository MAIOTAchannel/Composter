//! Java and Bedrock clients in one world: each is listed for and spawned for the other at
//! consistent coordinates, and movement, swings, chat and departures travel both ways.
//!
//! The Java client is the one of `crates/composter-java/tests/e2e.rs`.
#![allow(dead_code)] // the copied Java client has more events than this scenario inspects

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use composter_bedrock::test_client::{BedrockClient, ClientConfig};
use composter_bedrock::{BedrockConfig, BedrockFrontend};
use composter_bedrock_protocol::codec::{BlockPos as BePos, Vec3};
use composter_bedrock_protocol::packets::{
    CREATED_OUTPUT_SLOT, Chat, FullContainerName, InventoryTransaction, ItemInstance,
    ItemStackRequest, ItemStackRequestEntry, Packet as BePacket, PlayerAuthInput,
    PlayerBlockAction, PlayerListEntry, StackAction, StackSlot, Text, TransactionData,
    UseItemTransactionData, container_id, input_flag, move_actor_flags, player_action,
    use_item_action,
};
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
use composter_java_protocol::packets::play::UntrustedItemStack;
use composter_java_protocol::packets::play::clientbound as play_out;
use composter_java_protocol::packets::play::serverbound as play_in;
use composter_java_protocol::packets::{
    ClientInformation, KnownPack, Packet, configuration, write_packet,
};
use composter_java_protocol::sync::registry_data_packets;
use composter_world::FlatGenerator;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use uuid::Uuid;

#[path = "cross_edition/load.rs"]
mod load;
#[path = "cross_edition/soak.rs"]
mod soak;

const WAIT: Duration = Duration::from_secs(15);
const VIEW: u8 = 3;
/// Chunks in a square of radius `VIEW`.
const CHUNKS: usize = (2 * VIEW as usize + 1) * (2 * VIEW as usize + 1);
const V2225: u32 = 2225;
const V2259: u32 = 2259;

struct World {
    core: ServerHandle,
    java: Option<JavaFrontend>,
    bedrock: Option<BedrockFrontend>,
    java_addr: SocketAddr,
    bedrock_addr: SocketAddr,
}

impl World {
    async fn start() -> Self {
        Self::start_in(GameMode::Survival).await
    }

    async fn start_in(mode: GameMode) -> Self {
        Self::start_with_skins(mode, None).await
    }

    async fn start_with_skins(
        mode: GameMode,
        skin_bridge: Option<std::sync::Arc<composter_skins::SkinBridge>>,
    ) -> Self {
        let core = Server::spawn(
            CoreConfig {
                max_players: 7,
                max_view_distance: VIEW,
                default_game_mode: mode,
                ..CoreConfig::default()
            },
            std::sync::Arc::new(FlatGenerator),
        );
        let java = JavaFrontend::start(
            JavaConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                // The test client logs in without authentication.
                online_mode: false,
                ..JavaConfig::default()
            },
            core.clone(),
        )
        .await
        .expect("java starts");
        let bedrock = BedrockFrontend::bind(
            BedrockConfig {
                skin_bridge,
                bind: "127.0.0.1:0".parse().unwrap(),
                ..BedrockConfig::default()
            },
            core.clone(),
        )
        .await
        .expect("bedrock starts");
        Self {
            java_addr: java.local_addr(),
            bedrock_addr: bedrock.local_addr(),
            core,
            java: Some(java),
            bedrock: Some(bedrock),
        }
    }

    async fn stop(mut self) {
        if let Some(b) = self.bedrock.take() {
            b.shutdown().await;
        }
        if let Some(j) = self.java.take() {
            j.shutdown().await;
        }
        self.core.shutdown();
        let core = self.core.clone();
        tokio::task::spawn_blocking(move || core.wait())
            .await
            .unwrap();
    }
}

// Payloads of unmatched variants only show up in assertion failure output.
#[allow(dead_code)]
#[derive(Debug)]
enum Ev {
    Login(play_out::Login),
    Abilities(play_out::PlayerAbilities),
    Position(play_out::PlayerPosition),
    Radius(i32),
    SimulationDistance(i32),
    Spawn(play_out::SetDefaultSpawnPosition),
    Game(play_out::GameEvent),
    PlayerInfo(Vec<play_out::PlayerInfoEntry>),
    PlayerRemove(Vec<Uuid>),
    Center(i32, i32),
    Forget(i32, i32),
    BatchStart,
    Chunk(i32, i32),
    BatchFinished(i32),
    Chat(String),
    KeepAlive(i64),
    Disconnect(String),
    AddEntity(play_out::AddEntity),
    EntityData(play_out::SetEntityData),
    RemoveEntities(Vec<i32>),
    Passengers(play_out::SetPassengers),
    Block(composter_java_protocol::codec::BlockPos, i32),
    EntitySync(play_out::EntityPositionSync),
    Head(play_out::RotateHead),
    Swing(play_out::SwingAnimation),
    Other(i32),
}

struct Client {
    stream: TcpStream,
    rbuf: BytesMut,
    decoder: FrameDecoder,
    encoder: FrameEncoder,
    /// Answer every chunk batch like a vanilla client does.
    auto_ack: bool,
    /// Events handed back by `enter`; `next_event` returns them before reading the socket.
    backlog: VecDeque<Ev>,
    /// Where the client believes each entity is: x, y, z, yaw, pitch.
    entity_places: HashMap<i32, (f64, f64, f64, f32, f32)>,
}

impl Client {
    async fn connect(addr: SocketAddr) -> Self {
        let stream = timeout(WAIT, TcpStream::connect(addr))
            .await
            .expect("connect timed out")
            .unwrap();
        Self {
            stream,
            rbuf: BytesMut::new(),
            decoder: FrameDecoder::new(),
            encoder: FrameEncoder::new(),
            auto_ack: true,
            backlog: VecDeque::new(),
            entity_places: HashMap::new(),
        }
    }

    async fn send<P: Packet>(&mut self, packet: &P) {
        let mut out = BytesMut::new();
        write_packet(packet, &mut self.encoder, &mut out).unwrap();
        // A closed connection shows up as a failed expectation on the next read.
        let _ = self.stream.write_all(&out).await;
    }

    /// Next frame; `None` once the server closed the connection.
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
        let (id, body) = self
            .frame()
            .await
            .unwrap_or_else(|| panic!("connection closed, expected packet {}", P::ID));
        assert_eq!(id, P::ID, "unexpected packet id");
        P::from_body(&body).expect("malformed packet body")
    }

    async fn expect_closed(&mut self) {
        if let Some((id, _)) = self.frame().await {
            panic!("expected the connection to close, got packet {id}");
        }
    }

    async fn handshake(&mut self, protocol: i32, intent: Intent) {
        self.send(&Intention {
            protocol_version: protocol,
            server_address: "localhost".into(),
            server_port: 25565,
            intent,
        })
        .await;
    }

    /// Handshake, login and configuration up to (and including) the client's finish packet.
    async fn join(addr: SocketAddr, name: &str, view: u8) -> Self {
        let mut c = Self::connect(addr).await;
        c.handshake(PROTOCOL_VERSION, Intent::Login).await;
        c.send(&LoginHello {
            name: name.into(),
            profile_id: Uuid::nil(),
        })
        .await;
        let compression: SetCompression = c.expect().await;
        assert_eq!(compression.threshold, 256);
        c.decoder.set_compression(compression.threshold);
        c.encoder.set_compression(compression.threshold);
        let finished: LoginFinished = c.expect().await;
        assert_eq!(finished.name, name);
        assert_eq!(finished.profile_id, composter_java::offline_uuid(name));
        c.send(&LoginAcknowledged).await;

        let (id, body) = c.frame().await.unwrap();
        assert_eq!(id, cfg::CUSTOM_PAYLOAD);
        let brand = configuration::clientbound::CustomPayload::from_body(&body).unwrap();
        assert!(brand.as_brand().is_some());
        let features: configuration::clientbound::UpdateEnabledFeatures = c.expect().await;
        assert_eq!(features.features, vec![Identifier::minecraft("vanilla")]);
        let packs: configuration::clientbound::SelectKnownPacks = c.expect().await;
        assert_eq!(packs.packs, vec![KnownPack::vanilla_core()]);

        let info = ClientInformation {
            view_distance: view as i8,
            ..ClientInformation::default()
        };
        c.send(&configuration::serverbound::ClientInformationPacket(info))
            .await;
        c.send(&configuration::serverbound::SelectKnownPacks { packs: packs.packs })
            .await;
        for expected in registry_data_packets() {
            let got: configuration::clientbound::RegistryData = c.expect().await;
            assert_eq!(got.registry, expected.registry);
            assert_eq!(got.entries.len(), expected.entries.len());
        }
        let (id, _) = c.frame().await.unwrap();
        assert_eq!(id, cfg::UPDATE_TAGS);
        let _: configuration::clientbound::FinishConfiguration = c.expect().await;
        c.send(&configuration::serverbound::FinishConfiguration)
            .await;
        c
    }

    /// Applies a relative movement packet the way `VecDeltaCodec` does on a vanilla client and
    /// reports the absolute result as a position sync.
    fn relative_move(
        &mut self,
        entity_id: i32,
        delta: Option<&play_out::VecDelta>,
        rotation: Option<(i8, i8)>,
        on_ground: bool,
    ) -> Ev {
        let (mut x, mut y, mut z, mut yaw, mut pitch) = self
            .entity_places
            .get(&entity_id)
            .copied()
            .expect("a relative move of an entity the client never saw");
        if let Some(delta) = delta {
            let apply = |base: f64, d: i16| {
                if d == 0 {
                    base
                } else {
                    ((base * 4096.0).round() as i64 + i64::from(d)) as f64 / 4096.0
                }
            };
            let mut step = |dx, dy, dz| {
                (x, y, z) = (apply(x, dx), apply(y, dy), apply(z, dz));
            };
            match delta {
                play_out::VecDelta::Linear { x, y, z } => step(*x, *y, *z),
                play_out::VecDelta::Stepped(steps) => {
                    assert!(!steps.is_empty());
                    for point in steps {
                        assert!(point.ticks > 0);
                        step(point.x, point.y, point.z);
                    }
                }
            }
        }
        if let Some((y_rot, x_rot)) = rotation {
            yaw = f32::from(y_rot) * 360.0 / 256.0;
            pitch = f32::from(x_rot) * 360.0 / 256.0;
        }
        self.entity_places.insert(entity_id, (x, y, z, yaw, pitch));
        Ev::EntitySync(play_out::EntityPositionSync { entity_id, x, y, z, yaw, pitch, on_ground })
    }

    async fn next_event(&mut self) -> Option<Ev> {
        if let Some(ev) = self.backlog.pop_front() {
            return Some(ev);
        }
        let (id, body) = self.frame().await?;
        let ev = match id {
            pb::LOGIN => Ev::Login(play_out::Login::from_body(&body).unwrap()),
            pb::PLAYER_ABILITIES => {
                Ev::Abilities(play_out::PlayerAbilities::from_body(&body).unwrap())
            }
            pb::PLAYER_POSITION => {
                Ev::Position(play_out::PlayerPosition::from_body(&body).unwrap())
            }
            pb::SET_CHUNK_CACHE_RADIUS => Ev::Radius(
                play_out::SetChunkCacheRadius::from_body(&body)
                    .unwrap()
                    .radius,
            ),
            pb::SET_SIMULATION_DISTANCE => Ev::SimulationDistance(
                play_out::SetSimulationDistance::from_body(&body)
                    .unwrap()
                    .distance,
            ),
            pb::SET_DEFAULT_SPAWN_POSITION => {
                Ev::Spawn(play_out::SetDefaultSpawnPosition::from_body(&body).unwrap())
            }
            pb::GAME_EVENT => Ev::Game(play_out::GameEvent::from_body(&body).unwrap()),
            pb::PLAYER_INFO_UPDATE => {
                let p = play_out::PlayerInfoUpdate::from_body(&body).unwrap();
                Ev::PlayerInfo(p.entries)
            }
            pb::PLAYER_INFO_REMOVE => {
                Ev::PlayerRemove(play_out::PlayerInfoRemove::from_body(&body).unwrap().uuids)
            }
            pb::SET_CHUNK_CACHE_CENTER => {
                let p = play_out::SetChunkCacheCenter::from_body(&body).unwrap();
                Ev::Center(p.x, p.z)
            }
            pb::FORGET_LEVEL_CHUNK => {
                let p = play_out::ForgetLevelChunk::from_body(&body).unwrap();
                Ev::Forget(p.pos.x, p.pos.z)
            }
            pb::CHUNK_BATCH_START => Ev::BatchStart,
            pb::LEVEL_CHUNK_WITH_LIGHT => {
                let p = play_out::LevelChunkWithLight::from_body(&body).unwrap();
                assert_eq!(p.heightmaps.len(), 3);
                assert!(!p.sections.is_empty());
                Ev::Chunk(p.x, p.z)
            }
            pb::CHUNK_BATCH_FINISHED => {
                let n = play_out::ChunkBatchFinished::from_body(&body)
                    .unwrap()
                    .batch_size;
                if self.auto_ack {
                    self.send(&play_in::ChunkBatchReceived {
                        desired_chunks_per_tick: 25.0,
                    })
                    .await;
                }
                Ev::BatchFinished(n)
            }
            pb::SYSTEM_CHAT => Ev::Chat(
                play_out::SystemChat::from_body(&body)
                    .unwrap()
                    .content
                    .plain_text(),
            ),
            pb::KEEP_ALIVE => Ev::KeepAlive(play_out::KeepAlive::from_body(&body).unwrap().id),
            pb::DISCONNECT => Ev::Disconnect(
                play_out::Disconnect::from_body(&body)
                    .unwrap()
                    .reason
                    .plain_text(),
            ),
            pb::ADD_ENTITY => {
                let add = play_out::AddEntity::from_body(&body).unwrap();
                self.entity_places.insert(
                    add.entity_id,
                    (
                        add.x,
                        add.y,
                        add.z,
                        f32::from(add.y_rot) * 360.0 / 256.0,
                        f32::from(add.x_rot) * 360.0 / 256.0,
                    ),
                );
                Ev::AddEntity(add)
            }
            pb::SET_ENTITY_DATA => {
                Ev::EntityData(play_out::SetEntityData::from_body(&body).unwrap())
            }
            pb::REMOVE_ENTITIES => Ev::RemoveEntities(
                play_out::RemoveEntities::from_body(&body)
                    .unwrap()
                    .entity_ids,
            ),
            pb::SET_PASSENGERS => {
                Ev::Passengers(play_out::SetPassengers::from_body(&body).unwrap())
            }
            pb::ENTITY_POSITION_SYNC => {
                let sync = play_out::EntityPositionSync::from_body(&body).unwrap();
                self.entity_places
                    .insert(sync.entity_id, (sync.x, sync.y, sync.z, sync.yaw, sync.pitch));
                Ev::EntitySync(sync)
            }
            pb::MOVE_ENTITY_POS => {
                let m = play_out::MoveEntityPos::from_body(&body).unwrap();
                self.relative_move(m.entity_id, Some(&m.delta), None, m.on_ground)
            }
            pb::MOVE_ENTITY_POS_ROT => {
                let m = play_out::MoveEntityPosRot::from_body(&body).unwrap();
                self.relative_move(m.entity_id, Some(&m.delta), Some((m.y_rot, m.x_rot)), m.on_ground)
            }
            pb::MOVE_ENTITY_ROT => {
                let m = play_out::MoveEntityRot::from_body(&body).unwrap();
                self.relative_move(m.entity_id, None, Some((m.y_rot, m.x_rot)), m.on_ground)
            }
            pb::TELEPORT_ENTITY => {
                let t = play_out::TeleportEntity::from_body(&body).unwrap();
                self.entity_places
                    .insert(t.entity_id, (t.x, t.y, t.z, t.yaw, t.pitch));
                Ev::EntitySync(play_out::EntityPositionSync {
                    entity_id: t.entity_id,
                    x: t.x,
                    y: t.y,
                    z: t.z,
                    yaw: t.yaw,
                    pitch: t.pitch,
                    on_ground: t.on_ground,
                })
            }
            pb::SECTION_BLOCKS_UPDATE => {
                // Several changes of one section: handed out one by one, like single updates.
                let update = play_out::SectionBlocksUpdate::from_body(&body).unwrap();
                let mut events: Vec<Ev> = update
                    .changes
                    .iter()
                    .map(|(local, state)| {
                        Ev::Block(
                            composter_java_protocol::codec::BlockPos {
                                x: update.section_x * 16 + i32::from(local >> 8),
                                y: update.section_y * 16 + i32::from(local & 15),
                                z: update.section_z * 16 + i32::from((local >> 4) & 15),
                            },
                            *state as i32,
                        )
                    })
                    .collect();
                let first = events.remove(0);
                for (i, ev) in events.into_iter().enumerate() {
                    self.backlog.insert(i, ev);
                }
                first
            }
            pb::BLOCK_UPDATE => {
                let p = play_out::BlockUpdate::from_body(&body).unwrap();
                Ev::Block(p.pos, p.state)
            }
            pb::ROTATE_HEAD => Ev::Head(play_out::RotateHead::from_body(&body).unwrap()),
            pb::SWING_ANIMATION => Ev::Swing(play_out::SwingAnimation::from_body(&body).unwrap()),
            other => Ev::Other(other),
        };
        Some(ev)
    }

    /// Reads events until `f` accepts one; panics if the connection closes first.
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

    /// Consumes events until `count` chunks were received; returns every event seen.
    async fn read_chunks(&mut self, count: usize) -> Vec<Ev> {
        let mut seen = Vec::new();
        let mut chunks = 0;
        while chunks < count {
            let ev = self
                .next_event()
                .await
                .expect("connection closed while loading chunks");
            if matches!(ev, Ev::Chunk(..)) {
                chunks += 1;
            }
            seen.push(ev);
        }
        seen
    }
}

impl Client {
    /// Joins, loads the initial chunks, confirms the join teleport and reports being loaded.
    /// Returns the client and its own entity id.
    async fn enter(addr: SocketAddr, name: &str) -> (Self, i32) {
        Self::enter_with_view(addr, name, VIEW).await
    }

    async fn enter_with_view(addr: SocketAddr, name: &str, view: u8) -> (Self, i32) {
        let mut c = Self::join(addr, name, view).await;
        let events = c.read_chunks((2 * usize::from(view) + 1).pow(2)).await;
        let mut entity_id = None;
        let mut teleport = None;
        for ev in events {
            match ev {
                Ev::Login(l) => entity_id = Some(l.entity_id),
                Ev::Position(p) => teleport = Some(p),
                // Player list and entity events that raced with the chunks stay available.
                Ev::PlayerInfo(_)
                | Ev::AddEntity(_)
                | Ev::EntityData(_)
                | Ev::RemoveEntities(_)
                | Ev::EntitySync(_)
                | Ev::Head(_)
                | Ev::Swing(_) => c.backlog.push_back(ev),
                _ => {}
            }
        }
        let p = teleport.expect("join teleport");
        c.send(&play_in::AcceptTeleportation {
            teleport_id: p.teleport_id,
            x: p.x,
            y: p.y,
            z: p.z,
            yaw: p.yaw,
            pitch: p.pitch,
        })
        .await;
        c.send(&play_in::PlayerLoaded).await;
        (c, entity_id.expect("login"))
    }
}

fn note(
    p: &BePacket,
    names: &mut Vec<String>,
    jen_add: &mut Option<composter_bedrock_protocol::packets::AddPlayer>,
    jen_uuid: Uuid,
) {
    match p {
        BePacket::PlayerList(list) => {
            for e in &list.entries {
                if let PlayerListEntry::Add(add) = e {
                    names.push(add.username.clone());
                }
            }
        }
        BePacket::AddPlayer(add) if add.uuid == jen_uuid => *jen_add = Some(add.clone()),
        _ => {}
    }
}

fn until_text_matches(p: &BePacket, wanted: &str) -> bool {
    matches!(p, BePacket::Text(t) if t.message == wanted)
}

async fn scenario(protocol: u32) {
    let world = World::start().await;
    let jen_uuid = composter_java::offline_uuid("Jen");
    let ben_uuid = composter_bedrock::offline_uuid(".Ben");

    let (mut java, jen_id) = Client::enter(world.java_addr, "Jen").await;
    let mut bedrock =
        BedrockClient::connect(world.bedrock_addr, &ClientConfig::new(protocol, "Ben"))
            .await
            .expect("bedrock login");
    let spawned = bedrock
        .spawn(i32::from(VIEW), CHUNKS)
        .await
        .expect("bedrock spawn");
    let ben_id = bedrock.start_game.as_ref().unwrap().entity_runtime_id as i32;
    assert_ne!(ben_id, jen_id);

    // Java sees the Bedrock player: listed under the prefixed name, spawned at the feet position.
    let listed = java
        .wait_for(|e| match e {
            Ev::PlayerInfo(list) => list.iter().find(|entry| entry.uuid == ben_uuid).cloned(),
            _ => None,
        })
        .await;
    assert_eq!(listed.name, ".Ben");
    let add = java
        .wait_for(|e| match e {
            Ev::AddEntity(add) => Some(add.clone()),
            _ => None,
        })
        .await;
    assert_eq!((add.entity_id, add.uuid), (ben_id, ben_uuid));
    assert_eq!((add.x, add.y, add.z), (0.5, -60.0, 0.5));

    // Bedrock sees the Java player: list entry with the plain name, AddPlayer at the feet position (no eye offset).
    let mut names = Vec::new();
    let mut jen_add = None;
    for p in &spawned.other {
        note(p, &mut names, &mut jen_add, jen_uuid);
    }
    while jen_add.is_none() {
        let p = bedrock.recv().await.unwrap();
        note(&p, &mut names, &mut jen_add, jen_uuid);
    }
    let jen_add = jen_add.unwrap();
    assert!(names.iter().any(|n| n == "Jen"), "{names:?}");
    assert_eq!(jen_add.entity_runtime_id as i32, jen_id);
    assert_eq!(jen_add.position, Vec3::new(0.5, -60.0, 0.5));

    // Bedrock walks (eye position): Java sees the feet position.
    bedrock
        .send_input(Vec3::new(4.5, -58.38, 2.5), 11.25, 90.0, &[])
        .await
        .unwrap();
    let sync = java
        .wait_for(|e| match e {
            Ev::EntitySync(s) if s.entity_id == ben_id => Some(*s),
            _ => None,
        })
        .await;
    assert_eq!((sync.x, sync.y, sync.z), (4.5, -60.0, 2.5));
    assert_eq!((sync.yaw, sync.pitch), (90.0, 11.25));

    // Java walks (feet position): Bedrock sees the eye position.
    java.send(&play_in::MovePlayerPosRot {
        x: 6.5,
        y: -60.0,
        z: 1.5,
        yaw: -90.0,
        pitch: 22.5,
        on_ground: true,
        horizontal_collision: false,
    })
    .await;
    let moved = bedrock
        .recv_until(|p| match p {
            BePacket::MoveActorAbsolute(m) if m.entity_runtime_id as i32 == jen_id => {
                Some(m.clone())
            }
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(moved.position, Vec3::new(6.5, -58.38, 1.5));
    // Entity rotation bytes cover 0..360, so -90 arrives as 270 (the same direction).
    assert_eq!(
        (moved.pitch, moved.yaw, moved.head_yaw),
        (22.5, 270.0, 270.0)
    );
    assert_eq!(
        moved.flags & move_actor_flags::ON_GROUND,
        move_actor_flags::ON_GROUND
    );

    // Swings both ways.
    java.send(&play_in::Punch).await;
    bedrock
        .recv_until(|p| match p {
            BePacket::Animate(a) if a.entity_runtime_id as i32 == jen_id => Some(()),
            _ => None,
        })
        .await
        .unwrap();
    bedrock
        .send_input(
            Vec3::new(4.5, -58.38, 2.5),
            11.25,
            90.0,
            &[input_flag::MISSED_SWING],
        )
        .await
        .unwrap();
    let swing = java
        .wait_for(|e| match e {
            Ev::Swing(s) => Some(*s),
            _ => None,
        })
        .await;
    assert_eq!(swing.entity_id, ben_id);

    // Chat both ways.
    java.send(&play_in::Chat {
        message: "hello from java".into(),
        timestamp: 0,
        salt: 0,
        signature: None,
        last_seen_offset: 0,
        last_seen_acknowledged: [0; 3],
        last_seen_checksum: 0,
    })
    .await;
    bedrock
        .recv_until(|p| until_text_matches(p, "<Jen> hello from java").then_some(()))
        .await
        .unwrap();
    bedrock
        .send(Text::chat(".Ben", "hello from bedrock"))
        .await
        .unwrap();
    java.wait_for(|e| match e {
        Ev::Chat(t) if t == "<.Ben> hello from bedrock" => Some(()),
        _ => None,
    })
    .await;
    if protocol == V2259 {
        bedrock
            .send(Chat {
                scan_text: "via chat packet".into(),
                ..Chat::default()
            })
            .await
            .unwrap();
        java.wait_for(|e| match e {
            Ev::Chat(t) if t == "<.Ben> via chat packet" => Some(()),
            _ => None,
        })
        .await;
    }

    // The Bedrock player leaves: Java loses the entity, then the list entry.
    drop(bedrock);
    let removed = java
        .wait_for(|e| match e {
            Ev::RemoveEntities(ids) => Some(ids.clone()),
            _ => None,
        })
        .await;
    assert_eq!(removed, vec![ben_id]);
    java.wait_for(|e| match e {
        Ev::PlayerRemove(u) if *u == vec![ben_uuid] => Some(()),
        _ => None,
    })
    .await;
    drop(java);
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn java_and_bedrock_2225_share_a_world() {
    scenario(V2225).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn java_and_bedrock_2259_share_a_world() {
    scenario(V2259).await;
}

// ---------------------------------------------------------------------------------------------
// Blocks placed and broken from one edition show up in the other
// ---------------------------------------------------------------------------------------------

/// The creative id of stone in the `CreativeContent` the Bedrock client received.
fn stone_creative_id(spawned: &composter_bedrock::test_client::Spawned) -> u32 {
    use composter_bedrock_protocol::data;
    spawned
        .other
        .iter()
        .find_map(|p| match p {
            BePacket::CreativeContent(c) => Some(c),
            _ => None,
        })
        .expect("creative content")
        .items
        .iter()
        .find(|e| {
            i16::try_from(e.item.network_id)
                .ok()
                .and_then(|id| data::bedrock_item_to_java(id, e.item.metadata))
                == Some("minecraft:stone")
        })
        .expect("stone is in the creative menu")
        .creative_item_network_id
}

fn click_on(pos: BePos, face: u8) -> InventoryTransaction {
    InventoryTransaction {
        legacy_request_id: 0,
        legacy_set_item_slots: None,
        actions: Vec::new(),
        data: TransactionData::UseItem(UseItemTransactionData {
            legacy_request_id: 0,
            legacy_set_item_slots: None,
            actions: Vec::new(),
            action_type: use_item_action::CLICK_BLOCK,
            trigger_type: 1,
            block_position: pos,
            block_face: face,
            hotbar_slot: 0,
            hand: 0,
            held_item: ItemInstance::AIR,
            position: Vec3::new(0.5, -58.38, 0.5),
            clicked_position: Vec3::new(0.5, 1.0, 0.5),
            block_runtime_id: 0,
            client_prediction: 0,
            client_cooldown_state: 0,
        }),
    }
}

async fn blocks_scenario(protocol: u32) {
    let world = World::start_in(GameMode::Creative).await;
    let (mut java, _) = Client::enter(world.java_addr, "Jen").await;
    let mut bedrock =
        BedrockClient::connect(world.bedrock_addr, &ClientConfig::new(protocol, "Ben"))
            .await
            .expect("bedrock login");
    let spawned = bedrock.spawn(i32::from(VIEW), CHUNKS).await.expect("spawn");
    let stone = composter_data::items::id("minecraft:stone").unwrap();
    let stone_state = composter_data::items::block_state(stone).unwrap().0;
    let java_state = i32::try_from(stone_state).unwrap();
    let bedrock_state = composter_bedrock_protocol::blocks::java_state_to_bedrock(stone_state);
    let air = composter_bedrock_protocol::blocks::java_state_to_bedrock(0);

    // Bedrock places: Java sees the block with the right Java state.
    bedrock
        .send(ItemStackRequest {
            requests: vec![ItemStackRequestEntry {
                request_id: -1,
                actions: vec![
                    StackAction::CraftCreative {
                        creative_item_network_id: stone_creative_id(&spawned),
                        crafts: 1,
                    },
                    StackAction::Place {
                        count: 64,
                        source: StackSlot {
                            container: FullContainerName::new(container_id::CREATED_OUTPUT),
                            slot: CREATED_OUTPUT_SLOT,
                            stack_network_id: -1,
                        },
                        destination: StackSlot {
                            container: FullContainerName::new(container_id::HOTBAR),
                            slot: 0,
                            stack_network_id: 0,
                        },
                    },
                ],
                ..ItemStackRequestEntry::default()
            }],
        })
        .await
        .unwrap();
    bedrock
        .recv_until(|p| matches!(p, BePacket::ItemStackResponse(_)).then_some(()))
        .await
        .unwrap();
    let from_bedrock = BePos { x: 3, y: -60, z: 0 };
    bedrock
        .send(click_on(
            BePos {
                y: -61,
                ..from_bedrock
            },
            1,
        ))
        .await
        .unwrap();
    let seen = java
        .wait_for(|e| match e {
            Ev::Block(pos, state) if (pos.x, pos.y, pos.z) == (3, -60, 0) => Some(*state),
            _ => None,
        })
        .await;
    assert_eq!(seen, java_state, "Java sees the Bedrock-placed stone");

    // Java breaks it: Bedrock sees air.
    java.send(&play_in::PlayerAction {
        action: composter_java_protocol::packets::play::player_action::START_DESTROY_BLOCK,
        pos: composter_java_protocol::codec::BlockPos { x: 3, y: -60, z: 0 },
        face: composter_java_protocol::packets::play::direction::UP,
        sequence: 1,
    })
    .await;
    // The placement echo (stone) may arrive first; wait for the break.
    let rid = bedrock
        .recv_until(|p| match p {
            BePacket::UpdateBlock(u)
                if u.position == from_bedrock && u.layer == 0 && u.block_runtime_id == air =>
            {
                Some(u.block_runtime_id)
            }
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(rid, air, "Bedrock sees the block Java broke");

    // Java places: Bedrock sees the block with the right Bedrock hash.
    java.send(&play_in::SetCreativeModeSlot {
        slot: 36,
        item: Some(UntrustedItemStack {
            item: i32::try_from(stone).unwrap(),
            count: 64,
            components: Vec::new(),
            removed: Vec::new(),
        }),
    })
    .await;
    java.send(&play_in::SetCarriedItem { slot: 0 }).await;
    let from_java = BePos { x: 5, y: -60, z: 0 };
    java.send(&play_in::UseItemOn {
        hand: composter_java_protocol::packets::play::hand::MAIN_HAND,
        pos: composter_java_protocol::codec::BlockPos { x: 5, y: -61, z: 0 },
        face: i32::from(composter_java_protocol::packets::play::direction::UP),
        click_x: 0.5,
        click_y: 1.0,
        click_z: 0.5,
        inside: false,
        world_border_hit: false,
        sequence: 2,
    })
    .await;
    let rid = bedrock
        .recv_until(|p| match p {
            BePacket::UpdateBlock(u) if u.position == from_java && u.layer == 0 => {
                Some(u.block_runtime_id)
            }
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(rid, bedrock_state, "Bedrock sees the Java-placed stone");

    // Bedrock breaks it: Java sees air.
    bedrock
        .send(PlayerAuthInput {
            position: Vec3::new(0.5, -58.38, 0.5),
            block_actions: Some(vec![PlayerBlockAction {
                action: player_action::CREATIVE_PLAYER_DESTROY_BLOCK,
                position: from_java,
                face: 1,
            }]),
            ..PlayerAuthInput::default()
        })
        .await
        .unwrap();
    let seen = java
        .wait_for(|e| match e {
            Ev::Block(pos, 0) if (pos.x, pos.y, pos.z) == (5, -60, 0) => Some(0),
            _ => None,
        })
        .await;
    assert_eq!(seen, 0, "Java sees the block Bedrock broke");
    drop(java);
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocks_cross_editions_2225() {
    blocks_scenario(V2225).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocks_cross_editions_2259() {
    blocks_scenario(V2259).await;
}

/// Place a small circuit through Java packets, operate it from Bedrock and check the
/// attenuated far end on both wires (Java state properties and the Bedrock runtime ID).
async fn redstone_scenario(protocol: u32) {
    use composter_bedrock_protocol::blocks::java_state_to_bedrock;
    use composter_data::blocks::{name, properties};
    use composter_world::BlockState;

    let world = World::start_in(GameMode::Creative).await;
    let (mut java, _) = Client::enter(world.java_addr, "Jen").await;
    let mut bedrock =
        BedrockClient::connect(world.bedrock_addr, &ClientConfig::new(protocol, "Ben"))
            .await
            .unwrap();
    bedrock.spawn(i32::from(VIEW), CHUNKS).await.unwrap();

    for (x, item) in [(1, "lever"), (2, "redstone"), (3, "redstone")] {
        let id = composter_data::items::id(&format!("minecraft:{item}")).unwrap();
        java.send(&play_in::SetCreativeModeSlot {
            slot: 36,
            item: Some(UntrustedItemStack {
                item: id as i32,
                count: 1,
                components: vec![],
                removed: vec![],
            }),
        })
        .await;
        java.send(&play_in::UseItemOn {
            hand: 0,
            pos: composter_java_protocol::codec::BlockPos { x, y: -61, z: 1 },
            face: 1,
            click_x: 0.5,
            click_y: 1.0,
            click_z: 0.5,
            inside: false,
            world_border_hit: false,
            sequence: x,
        })
        .await;
    }
    let end = BePos { x: 3, y: -60, z: 1 };
    // Wait until all three placement requests have been applied.
    java.wait_for(|e| match e {
        Ev::Block(pos, state)
            if (pos.x, pos.y, pos.z) == (end.x, end.y, end.z)
                && name(BlockState(*state as u32)) == Some("minecraft:redstone_wire") =>
        {
            Some(())
        }
        _ => None,
    })
    .await;
    for expected in ["14", "0"] {
        bedrock
            .send(click_on(BePos { x: 1, y: -60, z: 1 }, 1))
            .await
            .unwrap();
        let state = java
            .wait_for(|e| match e {
                Ev::Block(pos, state)
                    if (pos.x, pos.y, pos.z) == (end.x, end.y, end.z)
                        && properties(BlockState(*state as u32))
                            .any(|pair| pair == ("power", expected)) =>
                {
                    Some(*state as u32)
                }
                _ => None,
            })
            .await;
        assert_ne!(
            java_state_to_bedrock(state),
            composter_bedrock_protocol::blocks::UNKNOWN_BLOCK
        );
        bedrock
            .recv_until(|p| match p {
                BePacket::UpdateSubChunkBlocks(batch)
                    if batch.standard.iter().any(|change| {
                        change.position == end && change.runtime_id == java_state_to_bedrock(state)
                    }) =>
                {
                    Some(())
                }
                BePacket::UpdateBlock(u)
                    if u.position == end
                        && u.layer == 0
                        && u.block_runtime_id == java_state_to_bedrock(state) =>
                {
                    Some(())
                }
                _ => None,
            })
            .await
            .unwrap();
    }
    drop(java);
    drop(bedrock);
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn redstone_cross_editions_2225() {
    timeout(WAIT, redstone_scenario(V2225)).await.expect("redstone exchange timed out");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn redstone_cross_editions_2259() {
    timeout(WAIT, redstone_scenario(V2259)).await.expect("redstone exchange timed out");
}

/// The pushed Bedrock client and a Java observer must see both authoritative
/// positions while the north-facing piston head crosses the target cell.
async fn piston_push_scenario(protocol: u32) {
    let world = World::start_in(GameMode::Creative).await;
    let (mut java, _) = Client::enter(world.java_addr, "Builder").await;
    let mut bedrock =
        BedrockClient::connect(world.bedrock_addr, &ClientConfig::new(protocol, "Rider"))
            .await
            .unwrap();
    bedrock.spawn(i32::from(VIEW), CHUNKS).await.unwrap();
    let rider = bedrock.start_game.as_ref().unwrap().entity_runtime_id;
    bedrock
        .send_input(Vec3::new(3.5, -58.38, -0.375), 0.0, 0.0, &[])
        .await
        .unwrap();
    java.wait_for(|event| match event {
        Ev::EntitySync(s) if s.entity_id == rider as i32 && s.z == -0.375 => Some(()),
        _ => None,
    })
    .await;

    for (x, item) in [(3, "piston"), (2, "redstone_block")] {
        java.send(&play_in::SetCreativeModeSlot {
            slot: 36,
            item: Some(UntrustedItemStack {
                item: composter_data::items::id(&format!("minecraft:{item}")).unwrap() as i32,
                count: 1,
                components: vec![],
                removed: vec![],
            }),
        })
        .await;
        java.send(&play_in::UseItemOn {
            hand: 0,
            pos: composter_java_protocol::codec::BlockPos::new(x, -61, 0),
            face: 1,
            click_x: 0.5,
            click_y: 1.0,
            click_z: 0.5,
            inside: false,
            world_border_hit: false,
            sequence: 4 - x,
        })
        .await;
    }
    for expected_z in [-0.81, -1.31] {
        let z = bedrock
            .recv_until(|packet| match packet {
                BePacket::MovePlayer(p) if p.entity_runtime_id == rider => Some(p.position.z),
                _ => None,
            })
            .await
            .unwrap();
        assert!(
            (f64::from(z) - expected_z).abs() < 1e-5,
            "Bedrock sent {z}, expected {expected_z}"
        );
        let z = java
            .wait_for(|event| match event {
                Ev::EntitySync(p) if p.entity_id == rider as i32 => Some(p.z),
                _ => None,
            })
            .await;
        assert!(
            // Relative moves are quantised to 1/4096 of a block.
            (z - expected_z).abs() < 1.0 / 4096.0,
            "Java sent {z}, expected {expected_z}"
        );
    }
    drop((java, bedrock));
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn piston_push_cross_editions_2225() {
    piston_push_scenario(V2225).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn piston_push_cross_editions_2259() {
    piston_push_scenario(V2259).await;
}

/// A cart placed through Java can be ridden by either edition. Both connections must
/// receive the same mount and dismount, including a Bedrock client's own rider link.
async fn minecart_scenario(protocol: u32) {
    use composter_bedrock_protocol::packets::{UseItemOnEntityData, actor_link_type};
    use composter_java_protocol::codec::BlockPos;

    let world = World::start_in(GameMode::Creative).await;
    let (mut java, java_rider) = Client::enter(world.java_addr, "Builder").await;
    let mut bedrock =
        BedrockClient::connect(world.bedrock_addr, &ClientConfig::new(protocol, "Rider"))
            .await
            .unwrap();
    bedrock.spawn(i32::from(VIEW), CHUNKS).await.unwrap();
    let bedrock_rider =
        i32::try_from(bedrock.start_game.as_ref().unwrap().entity_runtime_id).unwrap();

    for (sequence, item, y) in [(1, "minecraft:rail", -61), (2, "minecraft:minecart", -60)] {
        java.send(&play_in::SetCreativeModeSlot {
            slot: 36,
            item: Some(UntrustedItemStack {
                item: composter_data::items::id(item).unwrap() as i32,
                count: 1,
                components: vec![],
                removed: vec![],
            }),
        })
        .await;
        java.send(&play_in::UseItemOn {
            hand: 0,
            pos: BlockPos::new(2, y, 1),
            face: 1,
            click_x: 0.5,
            click_y: 1.0,
            click_z: 0.5,
            inside: false,
            world_border_hit: false,
            sequence,
        })
        .await;
    }

    let cart_type = composter_data::entities::id("minecraft:minecart").unwrap() as i32;
    let cart = java
        .wait_for(|event| match event {
            Ev::AddEntity(spawn) if spawn.entity_type == cart_type => Some(spawn.entity_id),
            _ => None,
        })
        .await;
    let bedrock_cart = bedrock
        .recv_until(|packet| match packet {
            BePacket::AddActor(actor) if actor.entity_type == "minecraft:minecart" => {
                Some(actor.clone())
            }
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(bedrock_cart.entity_unique_id, i64::from(cart));

    for rider in [java_rider, bedrock_rider] {
        if rider == java_rider {
            java.send(&play_in::Interact {
                entity_id: cart,
                hand: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                secondary: false,
            })
            .await;
        } else {
            bedrock
                .send(InventoryTransaction {
                    legacy_request_id: 0,
                    legacy_set_item_slots: None,
                    actions: vec![],
                    data: TransactionData::UseItemOnEntity(UseItemOnEntityData {
                        target_runtime_id: bedrock_cart.entity_runtime_id,
                        action_type: 0,
                        hotbar_slot: 0,
                        hand: 0,
                        held_item: ItemInstance::AIR,
                        position: Vec3::new(0.5, -58.38, 0.5),
                        clicked_position: Vec3::new(0.0, 0.0, 0.0),
                    }),
                })
                .await
                .unwrap();
        }

        for (link_type, passengers) in [
            (actor_link_type::RIDER, &[rider][..]),
            (actor_link_type::REMOVE, &[][..]),
        ] {
            if link_type == actor_link_type::REMOVE {
                if rider == java_rider {
                    java.send(&play_in::PlayerInput {
                        flags: play_in::PlayerInput::SHIFT,
                    })
                    .await;
                } else {
                    bedrock
                        .send_input(
                            bedrock_cart.position,
                            0.0,
                            0.0,
                            &[input_flag::START_SNEAKING],
                        )
                        .await
                        .unwrap();
                }
            }
            java.wait_for(|event| match event {
                Ev::Passengers(update) if update.vehicle == cart => {
                    assert_eq!(update.passengers, passengers);
                    Some(())
                }
                _ => None,
            })
            .await;
            let link = bedrock
                .recv_until(|packet| match packet {
                    BePacket::SetActorLink(link)
                        if link.ridden_entity_unique_id == i64::from(cart) =>
                    {
                        Some(link.clone())
                    }
                    _ => None,
                })
                .await
                .unwrap();
            assert_eq!(link.rider_entity_unique_id, i64::from(rider));
            assert_eq!(link.link_type, link_type);
        }
    }
    drop((java, bedrock));
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn minecart_cross_editions_2225() {
    minecart_scenario(V2225).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn minecart_cross_editions_2259() {
    minecart_scenario(V2259).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cached_bedrock_signature_reaches_a_java_observer() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use composter_bedrock_protocol::packets::{PlayerSkin, Skin as WireSkin};
    let dir = tempfile::tempdir().unwrap();
    let skin = composter_core::session::Skin {
        width: 64,
        height: 64,
        slim: true,
        rgba: vec![42; 64 * 64 * 4],
    };
    let changed = composter_core::session::Skin {
        rgba: vec![76; 64 * 64 * 4],
        ..skin.clone()
    };
    let cache = |pixels, digit: &str, signature: &str| {
        let key = composter_skins::cache_key(pixels);
        let id = digit.repeat(64);
        let value = STANDARD.encode(format!(
            r#"{{"textures":{{"SKIN":{{"url":"https://textures.minecraft.net/texture/{id}","metadata":{{"model":"slim"}}}}}}}}"#
        ));
        std::fs::write(
            dir.path().join(format!("{key}.json")),
            format!(r#"{{"value":"{value}","signature":"{signature}"}}"#),
        )
        .unwrap();
        value
    };
    let value = cache(&skin, "1", "first-signature");
    let next_value = cache(&changed, "2", "second-signature");
    let bridge = composter_skins::SkinBridge::new(false, dir.path().into()).unwrap();
    let world =
        World::start_with_skins(GameMode::Creative, Some(std::sync::Arc::new(bridge))).await;
    let (mut java, _) = Client::enter(world.java_addr, "Viewer").await;
    let mut cfg = ClientConfig::new(V2259, "SkinTest");
    cfg.skin = Some(skin);
    let mut bedrock = BedrockClient::connect(world.bedrock_addr, &cfg)
        .await
        .unwrap();
    bedrock.spawn(i32::from(VIEW), CHUNKS).await.unwrap();
    let entry = java
        .wait_for(|event| match event {
            Ev::PlayerInfo(entries) => entries
                .iter()
                .find(|e| e.name == ".SkinTest" && !e.properties.is_empty())
                .cloned(),
            _ => None,
        })
        .await;
    assert_eq!(entry.properties[0].value, value);
    assert_eq!(
        entry.properties[0].signature.as_deref(),
        Some("first-signature")
    );
    java.wait_for(|e| match e {
        Ev::AddEntity(entity) if entity.uuid == entry.uuid => Some(()),
        _ => None,
    })
    .await;
    bedrock
        .send(BePacket::PlayerSkin(PlayerSkin {
            uuid: entry.uuid,
            skin: WireSkin {
                skin_id: "second".into(),
                full_id: "second".into(),
                image_width: changed.width,
                image_height: changed.height,
                image_data: changed.rgba,
                arm_size: 1, // defaulted field; stock geometry still identifies the slim UV layout
                resource_patch: br#"{"geometry":{"default":"geometry.humanoid.customSlim"}}"#
                    .to_vec(),
                ..WireSkin::default()
            },
            new_name: String::new(),
            old_name: String::new(),
        }))
        .await
        .unwrap();
    java.wait_for(|event| match event {
        Ev::PlayerInfo(entries)
            if entries.iter().any(|e| {
                e.uuid == entry.uuid
                    && e.properties.iter().any(|p| {
                        p.value == next_value && p.signature.as_deref() == Some("second-signature")
                    })
            }) =>
        {
            Some(())
        }
        _ => None,
    })
    .await;
    java.wait_for(|event| match event {
        Ev::AddEntity(entity) if entity.uuid == entry.uuid => Some(()),
        _ => None,
    })
    .await;
    drop((java, bedrock));
    world.stop().await;
}


async fn contact_is_visible_in_both_editions(protocol: u32) {
    let world = World::start().await;
    let (_keeper, _) = Client::enter(world.java_addr, "Keeper").await;
    for kind in ["cow", "pig"] {
        assert!(world.core.console_command(format!(
            "summon minecraft:{kind} 5.5 -60 2.5 {{NoAI:1b}}"
        )));
    }

    // The bodies are spawned at the exact same coordinates; use late viewers
    // to inspect the server-resolved positions rather than a client-only push.
    tokio::time::sleep(Duration::from_millis(650)).await;
    let (mut java, _) = Client::enter(world.java_addr, "JavaContact").await;
    let mut bedrock = BedrockClient::connect(
        world.bedrock_addr,
        &ClientConfig::new(protocol, "BedrockContact"),
    ).await.unwrap();
    let spawn = bedrock.spawn(i32::from(VIEW), CHUNKS).await.unwrap();
    let cow_type = composter_data::entities::id("minecraft:cow").unwrap() as i32;
    let pig_type = composter_data::entities::id("minecraft:pig").unwrap() as i32;
    let mut by_id = std::collections::HashMap::new();
    for _ in 0..2 {
        let j = java.wait_for(|ev| match ev {
            Ev::AddEntity(e) if e.entity_type == cow_type || e.entity_type == pig_type => Some(e.clone()),
            _ => None,
        }).await;
        assert!(by_id.insert(j.entity_id, (j.x, j.z)).is_none());
    }
    let mut actors: Vec<_> = spawn.other.iter().filter_map(|p| match p {
        BePacket::AddActor(actor) if matches!(actor.entity_type.as_str(), "minecraft:cow" | "minecraft:pig") => Some(actor.clone()),
        _ => None,
    }).collect();
    while actors.len() < 2 {
        actors.push(bedrock.recv_until(|p| match p {
            BePacket::AddActor(a) if matches!(a.entity_type.as_str(), "minecraft:cow" | "minecraft:pig") => Some(a.clone()),
            _ => None,
        }).await.unwrap());
    }
    assert_eq!(actors.len(), 2);
    assert_ne!(actors[0].entity_unique_id, actors[1].entity_unique_id);
    for a in &actors {
        let (x,z) = by_id[&(a.entity_unique_id as i32)];
        assert!((f64::from(a.position.x)-x).abs() < 0.001);
        assert!((f64::from(a.position.z)-z).abs() < 0.001);
    }
    let a = actors[0].position;
    let b = actors[1].position;
    assert!((a.x - b.x).abs().max((a.z - b.z).abs()) >= 0.89,
        "same-position cow and pig are not visually separated: {a:?} / {b:?}");
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn entity_contact_cross_editions_2225() {
    contact_is_visible_in_both_editions(V2225).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn entity_contact_cross_editions_2259() {
    contact_is_visible_in_both_editions(V2259).await;
}

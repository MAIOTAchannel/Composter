//! End-to-end tests: real core + real frontend on a loopback socket, driven by a test client
//! built from `composter-java-protocol`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use hmac::{Hmac, KeyInit, Mac};
use composter_core::session::GameMode;
use composter_core::{CoreConfig, Server, ServerHandle};
use composter_java::{JavaConfig, JavaFrontend, StartError, VelocitySecret};
use composter_java_protocol::cipher::{Decrypter, Encrypter};
use composter_java_protocol::codec::{
    Component, Decode, Encode, GameProfileProperty, Identifier, WriteExt, encode_properties,
};
use composter_java_protocol::frame::{FrameDecoder, FrameEncoder};
use composter_java_protocol::generated::packet_ids::{
    configuration::clientbound as cfg, play::clientbound as pb,
};
use composter_java_protocol::packets::handshake::{Intent, Intention};
use composter_java_protocol::packets::login::{
    EncryptionRequest, EncryptionResponse, LoginAcknowledged, LoginCustomQuery,
    LoginCustomQueryAnswer, LoginDisconnect, LoginFinished, LoginHello, SetCompression,
};
use composter_java_protocol::packets::play::clientbound as play_out;
use composter_java_protocol::packets::play::serverbound as play_in;
use composter_java_protocol::packets::play::{self, UntrustedItemStack};
use composter_java_protocol::packets::status::{
    PingRequest, PongResponse, StatusRequest, StatusResponse,
};
use composter_java_protocol::packets::{
    ClientInformation, KnownPack, Packet, configuration, write_packet,
};
use composter_java_protocol::sync::registry_data_packets;
use composter_java_protocol::{PROTOCOL_VERSION, VERSION_NAME};
use composter_world::{ChunkStorage, FlatGenerator};
use sha2::Sha256;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(15);
const VIEW: u8 = 3;
/// Chunks in a square of radius `VIEW`.
const CHUNKS: usize = (2 * VIEW as usize + 1) * (2 * VIEW as usize + 1);

struct TestServer {
    core: ServerHandle,
    frontend: Option<JavaFrontend>,
    addr: SocketAddr,
}

impl TestServer {
    async fn start() -> Self {
        Self::start_with(|_| {}).await
    }

    async fn start_with(tweak: impl FnOnce(&mut JavaConfig)) -> Self {
        Self::start_world(GameMode::Survival, None, tweak).await
    }

    async fn start_world(
        mode: GameMode,
        storage: Option<Box<dyn ChunkStorage>>,
        tweak: impl FnOnce(&mut JavaConfig),
    ) -> Self {
        Self::start_core(mode, storage, |_| {}, tweak).await
    }

    async fn start_core(
        mode: GameMode,
        storage: Option<Box<dyn ChunkStorage>>,
        core_tweak: impl FnOnce(&mut CoreConfig),
        tweak: impl FnOnce(&mut JavaConfig),
    ) -> Self {
        let mut config = CoreConfig {
            max_players: 7,
            max_view_distance: VIEW,
            default_game_mode: mode,
            ..CoreConfig::default()
        };
        core_tweak(&mut config);
        let core = match storage {
            Some(storage) => Server::spawn_with_storage(config, Arc::new(FlatGenerator), storage),
            None => Server::spawn(config, Arc::new(FlatGenerator)),
        };
        let mut config = JavaConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            motd: "e2e test server".into(),
            setup_timeout: Duration::from_secs(10),
            ..JavaConfig::default()
        };
        tweak(&mut config);
        let frontend = JavaFrontend::start(config, core.clone())
            .await
            .expect("frontend starts");
        let addr = frontend.local_addr();
        Self {
            core,
            frontend: Some(frontend),
            addr,
        }
    }

    async fn stop(mut self) {
        if let Some(frontend) = self.frontend.take() {
            frontend.shutdown().await;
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
    BlockEvent(play_out::BlockEvent),
    OpenSign(i32, i32, i32, bool),
    EntityTag(i32, i32, i32, String),
    Login(play_out::Login),
    Abilities(play_out::PlayerAbilities),
    Difficulty(play_out::ChangeDifficulty),
    ServerData(play_out::ServerData),
    TickingState(play_out::TickingState),
    TickingStep(play_out::TickingStep),
    TagQuery(play_out::TagQuery),
    Position(play_out::PlayerPosition),
    Radius(i32),
    SimulationDistance(i32),
    Spawn(play_out::SetDefaultSpawnPosition),
    Game(play_out::GameEvent),
    PlayerInfo(Vec<(Uuid, String)>),
    PlayerListHats(Vec<(Uuid, bool)>),
    PlayerRemove(Vec<Uuid>),
    Center(i32, i32),
    Forget(i32, i32),
    BatchStart,
    Chunk(i32, i32),
    BatchFinished(i32),
    Chat(String),
    KeepAlive(i64),
    PongResponse(i64),
    Ping(i32),
    Disconnect(String),
    AddEntity(play_out::AddEntity),
    EntityData(play_out::SetEntityData),
    Equipment(play_out::SetEquipment),
    Payload(play_out::CustomPayload),
    RemoveEntities(Vec<i32>),
    EntitySync(play_out::EntityPositionSync),
    Head(play_out::RotateHead),
    Swing(play_out::SwingAnimation),
    Block(i32, i32, i32, i32),
    Ack(i32),
    Slot(i32, Option<play::ItemStack>),
    Held(i32),
    Light(i32, i32),
    Health(play_out::SetHealth),
    Waypoint(play_out::TrackedWaypoint),
    Hurt(play_out::HurtAnimation),
    EntityEvent(play_out::EntityEvent),
    Motion(play_out::SetEntityMotion),
    Kill(play_out::PlayerCombatKill),
    Respawn(play_out::Respawn),
    OpenScreen(play_out::OpenScreen),
    ContainerContent(play_out::ContainerSetContent),
    ContainerData(play_out::ContainerSetData),
    ContainerSlot(play_out::ContainerSetSlot),
    ContainerClose(i32),
    Experience(i32),
    TakeItem(play_out::TakeItemEntity),
    Commands(play_out::Commands),
    CommandSuggestions(play_out::CommandSuggestions),
    Recipes(i32, Bytes),
    /// `set_time`: the game time of the tick that sent it (every 20 ticks).
    Time(i64),
    Other(i32),
}

/// `Mth.unpackDegrees`.
fn unpack_degrees(packed: i8) -> f32 {
    f32::from(packed) * 360.0 / 256.0
}

#[path = "support/action_paths.rs"]
mod action_paths;
#[path = "support/bundles.rs"]
mod bundles;
#[path = "support/route_trace.rs"]
mod route_trace;
#[path = "support/preferences.rs"]
mod preferences;
#[path = "support/registry_fallback.rs"]
mod registry_fallback;
use composter_java_protocol::packets::{Direction, State};

struct Client {
    wire_state: State,
    stream: TcpStream,
    rbuf: BytesMut,
    decoder: FrameDecoder,
    encoder: FrameEncoder,
    /// Answer every chunk batch like a vanilla client does.
    auto_ack: bool,
    /// Events handed back by `enter`; `next_event` returns them before reading the socket.
    backlog: VecDeque<Ev>,
    /// Section bytes of the last chunk packet received per chunk.
    sections: HashMap<(i32, i32), Vec<u8>>,
    sequence: i32,
    /// Online mode: decrypts what the server sends and encrypts what we send.
    cipher: Option<(Decrypter, Encrypter)>,
    /// Player-info entries seen with the ADD_PLAYER action.
    seen_profiles: HashMap<Uuid, play_out::PlayerInfoEntry>,
    /// Where the server last put each entity (x, y, z, yaw, pitch), so relative moves can be
    /// turned back into the absolute position a vanilla client computes.
    entity_places: HashMap<i32, (f64, f64, f64, f32, f32)>,
    /// The kind of every entity movement packet seen: (entity id, packet name).
    move_log: Vec<(i32, &'static str)>,
    /// The features the server enabled in the configuration state.
    features: Vec<Identifier>,
    /// How many `section_blocks_update` packets arrived.
    sections_updates: usize,
}

impl Client {
    async fn connect(addr: SocketAddr) -> Self {
        let stream = timeout(WAIT, TcpStream::connect(addr))
            .await
            .expect("connect timed out")
            .unwrap();
        Self {
            stream,
            wire_state: State::Handshake,
            rbuf: BytesMut::new(),
            decoder: FrameDecoder::new(),
            encoder: FrameEncoder::new(),
            auto_ack: true,
            backlog: VecDeque::new(),
            sections: HashMap::new(),
            sequence: 0,
            cipher: None,
            seen_profiles: HashMap::new(),
            entity_places: HashMap::new(),
            move_log: Vec::new(),
            features: Vec::new(),
            sections_updates: 0,
        }
    }

    async fn send<P: Packet>(&mut self, packet: &P) {
        let mut out = BytesMut::new();
        write_packet(packet, &mut self.encoder, &mut out).unwrap();
        if let Some((_, encrypter)) = &mut self.cipher {
            encrypter.apply(&mut out);
        }
        // A closed connection shows up as a failed expectation on the next read.
        if self.stream.write_all(&out).await.is_ok() {
            route_trace::observe(P::STATE, P::DIRECTION, P::ID);
            self.wire_state = match (P::STATE, P::ID) {
                (State::Login, LoginAcknowledged::ID)
                | (State::Play, play_in::ConfigurationAcknowledged::ID) => State::Configuration,
                (State::Configuration, configuration::serverbound::FinishConfiguration::ID) => {
                    State::Play
                }
                _ => self.wire_state,
            };
        }
    }

    /// Next frame; `None` once the server closed the connection.
    async fn frame(&mut self) -> Option<(i32, Bytes)> {
        loop {
            if let Some(frame) = self
                .decoder
                .decode(&mut self.rbuf)
                .expect("server sent a malformed frame")
            {
                route_trace::observe(self.wire_state, Direction::Clientbound, frame.0);
                return Some(frame);
            }
            let before = self.rbuf.len();
            match timeout(WAIT, self.stream.read_buf(&mut self.rbuf)).await {
                Err(_) => panic!("timed out waiting for the server"),
                Ok(Ok(0)) | Ok(Err(_)) => return None,
                Ok(Ok(_)) => {}
            }
            if let Some((decrypter, _)) = &mut self.cipher {
                decrypter.apply(&mut self.rbuf[before..]);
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
        self.wire_state = match intent {
            Intent::Status => State::Status,
            Intent::Login | Intent::Transfer => State::Login,
        };
    }

    /// Handshake, login and configuration up to (and including) the client's finish packet.
    async fn join(addr: SocketAddr, name: &str) -> Self {
        let mut c = Self::connect(addr).await;
        c.handshake(PROTOCOL_VERSION, Intent::Login).await;
        c.send(&LoginHello {
            name: name.into(),
            profile_id: Uuid::nil(),
        })
        .await;
        let finished = c.finish_login().await;
        assert_eq!(finished.name, name);
        assert_eq!(finished.profile_id, composter_java::offline_uuid(name));
        c.configure().await
    }

    /// Online mode: login with the encryption exchange (secret `secret`), then everything up to
    /// the client's configuration finish packet. Returns the client and the `LoginFinished`.
    async fn join_online(addr: SocketAddr, name: &str, secret: [u8; 16]) -> (Self, LoginFinished) {
        let mut c = Self::connect(addr).await;
        c.handshake(PROTOCOL_VERSION, Intent::Login).await;
        c.send(&LoginHello {
            name: name.into(),
            profile_id: Uuid::nil(),
        })
        .await;
        c.encryption_response(secret, |_| {}).await;
        let finished = c.finish_login().await;
        let c = c.configure().await;
        (c, finished)
    }

    /// Reads the encryption request and answers it (`tweak` may spoil the response), then
    /// switches this client to AES-CFB8 like a vanilla client does after sending the response.
    /// Returns the request.
    async fn encryption_response(
        &mut self,
        secret: [u8; 16],
        tweak: impl FnOnce(&mut EncryptionResponse),
    ) -> EncryptionRequest {
        let request: EncryptionRequest = self.expect().await;
        assert_eq!(request.server_id, "");
        assert!(request.should_authenticate);
        assert_eq!(request.verify_token.len(), 4);
        let public = <rsa::PublicKey as rsa::pkcs8::DecodePublicKey>::from_public_key_der(
            &request.public_key,
        )
        .expect("public key is X.509 DER");
        let mut response = EncryptionResponse {
            encrypted_secret: public.pkcs1v15_encrypt(&secret).unwrap(),
            encrypted_verify_token: public.pkcs1v15_encrypt(&request.verify_token).unwrap(),
        };
        tweak(&mut response);
        self.send(&response).await;
        self.cipher = Some((Decrypter::new(&secret), Encrypter::new(&secret)));
        request
    }

    /// Compression packet, `LoginFinished` and the acknowledgement.
    async fn finish_login(&mut self) -> LoginFinished {
        let c = self;
        let compression: SetCompression = c.expect().await;
        assert_eq!(compression.threshold, 256);
        c.decoder.set_compression(compression.threshold);
        c.encoder.set_compression(compression.threshold);
        let finished: LoginFinished = c.expect().await;
        c.send(&LoginAcknowledged).await;
        finished
    }

    /// Configuration state up to (and including) the client's finish packet.
    async fn configure(self) -> Self {
        self.configure_with_skin_parts(play::entity_data::ALL_SKIN_PARTS)
            .await
    }

    async fn configure_with_skin_parts(mut self, model_customisation: u8) -> Self {
        let c = &mut self;

        let (id, body) = c.frame().await.unwrap();
        assert_eq!(id, cfg::CUSTOM_PAYLOAD);
        let brand = configuration::clientbound::CustomPayload::from_body(&body).unwrap();
        assert!(brand.as_brand().is_some());
        let features: configuration::clientbound::UpdateEnabledFeatures = c.expect().await;
        assert_eq!(features.features[0], Identifier::minecraft("vanilla"));
        c.features = features.features;
        let packs: configuration::clientbound::SelectKnownPacks = c.expect().await;
        assert_eq!(packs.packs, vec![KnownPack::vanilla_core()]);

        let info = ClientInformation {
            view_distance: VIEW as i8,
            model_customisation,
            ..ClientInformation::default()
        };
        c.send(&configuration::serverbound::CustomPayload::brand("test-brand").unwrap())
            .await;
        c.send(&configuration::serverbound::CustomPayload {
            channel: Identifier::parse("minecraft:register").unwrap(),
            data: b"mcs:echo".to_vec(),
        })
        .await;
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
        self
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
        let place = self
            .entity_places
            .get(&entity_id)
            .copied()
            .expect("a relative move of an entity the client never saw");
        let (mut x, mut y, mut z, mut yaw, mut pitch) = place;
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
            (yaw, pitch) = (unpack_degrees(y_rot), unpack_degrees(x_rot));
        }
        self.entity_places.insert(entity_id, (x, y, z, yaw, pitch));
        Ev::EntitySync(play_out::EntityPositionSync {
            entity_id,
            x,
            y,
            z,
            yaw,
            pitch,
            on_ground,
        })
    }

    async fn next_event(&mut self) -> Option<Ev> {
        if let Some(ev) = self.backlog.pop_front() {
            return Some(ev);
        }
        let (id, body) = self.frame().await?;
        let ev = match id {
            pb::UPDATE_RECIPES | pb::RECIPE_BOOK_ADD | pb::RECIPE_BOOK_REMOVE => {
                Ev::Recipes(id, body)
            }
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
            pb::CHANGE_DIFFICULTY => {
                Ev::Difficulty(play_out::ChangeDifficulty::from_body(&body).unwrap())
            }
            pb::SERVER_DATA => Ev::ServerData(play_out::ServerData::from_body(&body).unwrap()),
            pb::TICKING_STATE => {
                Ev::TickingState(play_out::TickingState::from_body(&body).unwrap())
            }
            pb::TICKING_STEP => Ev::TickingStep(play_out::TickingStep::from_body(&body).unwrap()),
            pb::TAG_QUERY => Ev::TagQuery(play_out::TagQuery::from_body(&body).unwrap()),
            pb::GAME_EVENT => Ev::Game(play_out::GameEvent::from_body(&body).unwrap()),
            pb::PLAYER_INFO_UPDATE => {
                let p = play_out::PlayerInfoUpdate::from_body(&body).unwrap();
                if p.actions & play_out::player_info_action::ADD_PLAYER != 0 {
                    for entry in &p.entries {
                        self.seen_profiles.insert(entry.uuid, entry.clone());
                    }
                }
                if p.actions == play_out::player_info_action::UPDATE_HAT {
                    Ev::PlayerListHats(
                        p.entries
                            .into_iter()
                            .map(|e| (e.uuid, e.show_hat))
                            .collect(),
                    )
                } else {
                    Ev::PlayerInfo(p.entries.into_iter().map(|e| (e.uuid, e.name)).collect())
                }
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
                self.sections.insert((p.x, p.z), p.sections);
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
            pb::PING => Ev::Ping(play_out::Ping::from_body(&body).unwrap().id),
            pb::PONG_RESPONSE => Ev::PongResponse(play_out::PlayPongResponse::from_body(&body).unwrap().time),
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
                    (add.x, add.y, add.z, unpack_degrees(add.y_rot), unpack_degrees(add.x_rot)),
                );
                Ev::AddEntity(add)
            }
            pb::SECTION_BLOCKS_UPDATE => {
                // Several changes of one section: handed out one by one, like single updates.
                let update = play_out::SectionBlocksUpdate::from_body(&body).unwrap();
                let mut events: Vec<Ev> = update
                    .changes
                    .iter()
                    .map(|(local, state)| {
                        Ev::Block(
                            update.section_x * 16 + i32::from(local >> 8),
                            update.section_y * 16 + i32::from(local & 15),
                            update.section_z * 16 + i32::from((local >> 4) & 15),
                            *state as i32,
                        )
                    })
                    .collect();
                self.sections_updates += 1;
                let first = events.remove(0);
                for (i, ev) in events.into_iter().enumerate() {
                    self.backlog.insert(i, ev);
                }
                first
            }
            pb::MOVE_ENTITY_POS => {
                let m = play_out::MoveEntityPos::from_body(&body).unwrap();
                self.move_log.push((m.entity_id, "pos"));
                self.relative_move(m.entity_id, Some(&m.delta), None, m.on_ground)
            }
            pb::MOVE_ENTITY_POS_ROT => {
                let m = play_out::MoveEntityPosRot::from_body(&body).unwrap();
                if let play_out::VecDelta::Stepped(steps) = &m.delta {
                    assert_eq!(steps.len(), 1);
                    assert_eq!(steps[0].ticks, 1);
                    self.move_log.push((m.entity_id, "steps"));
                }
                self.move_log.push((m.entity_id, "pos_rot"));
                self.relative_move(m.entity_id, Some(&m.delta), Some((m.y_rot, m.x_rot)), m.on_ground)
            }
            pb::MOVE_ENTITY_ROT => {
                let m = play_out::MoveEntityRot::from_body(&body).unwrap();
                self.move_log.push((m.entity_id, "rot"));
                self.relative_move(m.entity_id, None, Some((m.y_rot, m.x_rot)), m.on_ground)
            }
            pb::TELEPORT_ENTITY => {
                let t = play_out::TeleportEntity::from_body(&body).unwrap();
                self.move_log.push((t.entity_id, "teleport"));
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
            pb::SET_ENTITY_DATA => {
                Ev::EntityData(play_out::SetEntityData::from_body(&body).unwrap())
            }
            pb::SET_EQUIPMENT => Ev::Equipment(play_out::SetEquipment::from_body(&body).unwrap()),
            pb::CUSTOM_PAYLOAD => Ev::Payload(play_out::CustomPayload::from_body(&body).unwrap()),
            pb::REMOVE_ENTITIES => Ev::RemoveEntities(
                play_out::RemoveEntities::from_body(&body)
                    .unwrap()
                    .entity_ids,
            ),
            pb::ENTITY_POSITION_SYNC => {
                let sync = play_out::EntityPositionSync::from_body(&body).unwrap();
                if let Ok(path) = play_out::SteppedEntityPositionSync::from_body(&body) {
                    assert_eq!(path.steps.len(), 1);
                    assert_eq!(path.steps[0].ticks, 1);
                    self.move_log.push((sync.entity_id, "full_steps"));
                }
                self.move_log.push((sync.entity_id, "sync"));
                self.entity_places
                    .insert(sync.entity_id, (sync.x, sync.y, sync.z, sync.yaw, sync.pitch));
                Ev::EntitySync(sync)
            }
            pb::ROTATE_HEAD => Ev::Head(play_out::RotateHead::from_body(&body).unwrap()),
            pb::SWING_ANIMATION => Ev::Swing(play_out::SwingAnimation::from_body(&body).unwrap()),
            pb::BLOCK_EVENT => Ev::BlockEvent(play_out::BlockEvent::from_body(&body).unwrap()),
            pb::OPEN_SIGN_EDITOR => {
                let p = play_out::OpenSignEditor::from_body(&body).unwrap();
                Ev::OpenSign(p.pos.x, p.pos.y, p.pos.z, p.is_front_text)
            }
            pb::BLOCK_ENTITY_DATA => {
                let p = play_out::BlockEntityData::from_body(&body).unwrap();
                Ev::EntityTag(p.pos.x, p.pos.y, p.pos.z, format!("{:?}", p.data))
            }
            pb::BLOCK_UPDATE => {
                let p = play_out::BlockUpdate::from_body(&body).unwrap();
                Ev::Block(p.pos.x, p.pos.y, p.pos.z, p.state)
            }
            pb::SET_TIME => Ev::Time(play_out::SetTime::from_body(&body).unwrap().game_time),
            pb::BLOCK_CHANGED_ACK => Ev::Ack(
                play_out::BlockChangedAck::from_body(&body)
                    .unwrap()
                    .sequence,
            ),
            pb::SET_PLAYER_INVENTORY => {
                let p = play_out::SetPlayerInventory::from_body(&body).unwrap();
                Ev::Slot(p.slot, p.contents)
            }
            pb::SET_HELD_SLOT => Ev::Held(play_out::SetHeldSlot::from_body(&body).unwrap().slot),
            pb::LIGHT_UPDATE => {
                let p = play_out::LightUpdate::from_body(&body).unwrap();
                Ev::Light(p.x, p.z)
            }
            pb::SET_HEALTH => Ev::Health(play_out::SetHealth::from_body(&body).unwrap()),
            pb::WAYPOINT => Ev::Waypoint(play_out::TrackedWaypoint::from_body(&body).unwrap()),
            pb::HURT_ANIMATION => Ev::Hurt(play_out::HurtAnimation::from_body(&body).unwrap()),
            pb::ENTITY_EVENT => Ev::EntityEvent(play_out::EntityEvent::from_body(&body).unwrap()),
            pb::SET_ENTITY_MOTION => {
                Ev::Motion(play_out::SetEntityMotion::from_body(&body).unwrap())
            }
            pb::PLAYER_COMBAT_KILL => {
                Ev::Kill(play_out::PlayerCombatKill::from_body(&body).unwrap())
            }
            pb::RESPAWN => Ev::Respawn(play_out::Respawn::from_body(&body).unwrap()),
            pb::OPEN_SCREEN => Ev::OpenScreen(play_out::OpenScreen::from_body(&body).unwrap()),
            pb::CONTAINER_SET_CONTENT => {
                Ev::ContainerContent(play_out::ContainerSetContent::from_body(&body).unwrap())
            }
            pb::CONTAINER_SET_DATA => {
                Ev::ContainerData(play_out::ContainerSetData::from_body(&body).unwrap())
            }
            pb::CONTAINER_SET_SLOT => {
                Ev::ContainerSlot(play_out::ContainerSetSlot::from_body(&body).unwrap())
            }
            pb::CONTAINER_CLOSE => Ev::ContainerClose(
                play_out::ContainerClose::from_body(&body)
                    .unwrap()
                    .container_id,
            ),
            pb::SET_EXPERIENCE => {
                Ev::Experience(play_out::SetExperience::from_body(&body).unwrap().level)
            }
            pb::TAKE_ITEM_ENTITY => {
                Ev::TakeItem(play_out::TakeItemEntity::from_body(&body).unwrap())
            }
            pb::COMMANDS => Ev::Commands(play_out::Commands::from_body(&body).unwrap()),
            pb::COMMAND_SUGGESTIONS => {
                Ev::CommandSuggestions(play_out::CommandSuggestions::from_body(&body).unwrap())
            }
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

    async fn skin_parts(&mut self, entity_id: i32) -> u8 {
        self.wait_for(|event| match event {
            Ev::EntityData(data) if data.entity_id == entity_id => {
                data.items.iter().find_map(|item| match item {
                    (
                        play::entity_data::PLAYER_SKIN_PARTS,
                        play_out::EntityDataValue::Byte(parts),
                    ) => Some(*parts),
                    _ => None,
                })
            }
            _ => None,
        })
        .await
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
        Self::load_world(Self::join(addr, name).await).await
    }

    /// The part of [`Client::enter`] after the login.
    async fn load_world(mut c: Self) -> (Self, i32) {
        let events = c.read_chunks(CHUNKS).await;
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
                | Ev::Swing(_)
                | Ev::TickingState(_)
                | Ev::Recipes(..) => c.backlog.push_back(ev),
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

fn chunk_dist(x: i32, z: i32, center: (i32, i32)) -> i32 {
    (x - center.0).pow(2) + (z - center.1).pow(2)
}

#[tokio::test]
async fn status_ping() {
    let server = TestServer::start().await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Status).await;
    c.send(&StatusRequest).await;
    let response: StatusResponse = c.expect().await;
    let json: serde_json::Value = serde_json::from_str(&response.json).unwrap();
    assert_eq!(json["version"]["name"], VERSION_NAME);
    assert_eq!(json["version"]["protocol"], PROTOCOL_VERSION);
    assert_eq!(json["players"]["max"], 7);
    assert_eq!(json["players"]["online"], 0);
    assert_eq!(
        Component::from_json(&json["description"]).plain_text(),
        "e2e test server"
    );
    c.send(&PingRequest {
        time: 0x1234_5678_9abc,
    })
    .await;
    let pong: PongResponse = c.expect().await;
    assert_eq!(pong.time, 0x1234_5678_9abc);
    c.expect_closed().await;
    server.stop().await;
}

#[tokio::test]
async fn status_of_a_mismatched_client_still_works() {
    let server = TestServer::start().await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(1, Intent::Status).await;
    c.send(&StatusRequest).await;
    let response: StatusResponse = c.expect().await;
    assert!(response.json.contains("26.3"));
    server.stop().await;
}

#[tokio::test]
async fn login_join_chunks_and_movement() {
    let server = TestServer::start().await;
    let mut c = Client::join(server.addr, "Walker").await;

    // The join packet group, in order.
    let Some(Ev::Login(login)) = c.next_event().await else {
        panic!("expected Login first")
    };
    assert_eq!(login.max_players, 7);
    assert_eq!(login.view_distance, i32::from(VIEW));
    assert_eq!(login.spawn.dimension.as_str(), "minecraft:overworld");
    assert_eq!(login.levels.len(), 3);
    assert!(!login.online_mode);
    assert_eq!(login.spawn.sea_level, -63);
    assert!(login.spawn.is_flat);
    let Some(Ev::Difficulty(difficulty)) = c.next_event().await else {
        panic!("expected initial difficulty");
    };
    assert_eq!(difficulty.difficulty, 2);
    assert!(!difficulty.locked);
    let Some(Ev::ServerData(server_data)) = c.next_event().await else {
        panic!("expected server data after the difficulty");
    };
    assert!(server_data.icon.is_none());
    let Some(Ev::Abilities(abilities)) = c.next_event().await else {
        panic!("expected PlayerAbilities")
    };
    assert!(
        !abilities.can_fly && !abilities.instabuild,
        "survival abilities"
    );
    let Some(Ev::Position(pos)) = c.next_event().await else {
        panic!("expected PlayerPosition")
    };
    assert_eq!((pos.x, pos.y, pos.z), (0.5, -60.0, 0.5));
    let Some(Ev::Radius(radius)) = c.next_event().await else {
        panic!("expected SetChunkCacheRadius")
    };
    assert_eq!(radius, i32::from(VIEW));
    let Some(Ev::SimulationDistance(sim)) = c.next_event().await else {
        panic!("expected SetSimulationDistance")
    };
    assert_eq!(sim, 10);
    let Some(Ev::Spawn(spawn)) = c.next_event().await else {
        panic!("expected SetDefaultSpawnPosition")
    };
    assert_eq!((spawn.pos.x, spawn.pos.z), (0, 0));
    let Some(Ev::Game(game)) = c.next_event().await else {
        panic!("expected GameEvent")
    };
    assert_eq!(game.event, 13);

    // Confirm the teleport like a vanilla client.
    c.send(&play_in::AcceptTeleportation {
        teleport_id: pos.teleport_id,
        x: pos.x,
        y: pos.y,
        z: pos.z,
        yaw: pos.yaw,
        pitch: pos.pitch,
    })
    .await;

    // Everything else of the join: player info, centre, and CHUNKS well-formed batches.
    let events = c.read_chunks(CHUNKS).await;
    let mut batches = 0;
    let mut in_batch: Option<usize> = None;
    let mut received: Vec<(i32, i32)> = Vec::new();
    let mut centre = None;
    let mut saw_info = false;
    for ev in &events {
        match ev {
            Ev::Center(x, z) => {
                assert!(received.is_empty(), "centre must precede the chunks");
                centre = Some((*x, *z));
            }
            Ev::PlayerInfo(list) => {
                assert!(
                    list.iter()
                        .any(|(u, n)| n == "Walker" && *u == composter_java::offline_uuid("Walker"))
                );
                saw_info = true;
            }
            Ev::BatchStart => {
                assert!(in_batch.is_none(), "nested batch");
                in_batch = Some(0);
            }
            Ev::Chunk(x, z) => {
                *in_batch.as_mut().expect("chunk outside of a batch") += 1;
                received.push((*x, *z));
            }
            Ev::BatchFinished(n) => {
                let counted = in_batch.take().expect("batch end without start");
                assert!(counted >= 1);
                assert_eq!(*n as usize, counted);
                batches += 1;
            }
            Ev::Forget(..) | Ev::Position(_) | Ev::Login(_) => panic!("unexpected {ev:?}"),
            _ => {}
        }
    }
    assert!(saw_info, "own player info entry");
    assert_eq!(centre, Some((0, 0)));
    assert!(
        batches >= 2,
        "49 chunks must not fit into one initial batch (got {batches})"
    );
    assert_eq!(received.len(), CHUNKS);
    assert_eq!(
        received.iter().copied().collect::<HashSet<_>>().len(),
        CHUNKS,
        "no chunk twice"
    );
    let r = i32::from(VIEW);
    assert!(received.iter().all(|(x, z)| x.abs() <= r && z.abs() <= r));
    let dists: Vec<i32> = received
        .iter()
        .map(|(x, z)| chunk_dist(*x, *z, (0, 0)))
        .collect();
    assert!(
        dists.windows(2).all(|w| w[0] <= w[1]),
        "nearest first: {dists:?}"
    );

    // Move one chunk column east in steps of 4 blocks (the core measures the speed from the
    // position at the start of the tick, so many packets in one tick must stay near it): the
    // window shifts.
    c.send(&play_in::PlayerLoaded).await;
    for x in [4.5, 8.5, 12.5, 16.5] {
        c.send(&play_in::MovePlayerPos {
            x,
            y: -60.0,
            z: 0.5,
            on_ground: true,
            horizontal_collision: false,
        })
        .await;
    }
    let mut forgotten = HashSet::new();
    let mut loaded = HashSet::new();
    let mut centre_seen = false;
    while forgotten.len() < 7 || loaded.len() < 7 || !centre_seen {
        match c.next_event().await.expect("closed") {
            Ev::Center(x, z) => {
                assert_eq!((x, z), (1, 0));
                assert!(forgotten.is_empty() && loaded.is_empty(), "centre first");
                centre_seen = true;
            }
            Ev::Forget(x, z) => {
                assert_eq!(x, -3, "only the far column is forgotten");
                forgotten.insert((x, z));
            }
            Ev::Chunk(x, z) => {
                assert_eq!(x, 4, "only the new column is loaded");
                loaded.insert((x, z));
            }
            _ => {}
        }
    }
    assert_eq!(forgotten, (-3..=3).map(|z| (-3, z)).collect());
    assert_eq!(loaded, (-3..=3).map(|z| (4, z)).collect());
    server.stop().await;
}

#[tokio::test]
async fn movement_is_ignored_until_the_teleport_is_confirmed() {
    let server = TestServer::start().await;
    let mut c = Client::join(server.addr, "Careful").await;
    let pos = c
        .wait_for(|e| {
            if let Ev::Position(p) = e {
                Some(*p)
            } else {
                None
            }
        })
        .await;
    c.read_chunks(CHUNKS).await;

    c.send(&play_in::PlayerLoaded).await;
    // Unconfirmed: this move to chunk x = 3 must be dropped.
    c.send(&play_in::MovePlayerPos {
        x: 48.5,
        y: -60.0,
        z: 0.5,
        on_ground: true,
        horizontal_collision: false,
    })
    .await;
    c.send(&play_in::AcceptTeleportation {
        teleport_id: pos.teleport_id + 1,
        x: 0.5,
        y: -60.0,
        z: 0.5,
        yaw: 0.0,
        pitch: 0.0,
    })
    .await;
    // A confirmation with the wrong id changes nothing either.
    c.send(&play_in::MovePlayerPos {
        x: 48.5,
        y: -60.0,
        z: 0.5,
        on_ground: true,
        horizontal_collision: false,
    })
    .await;
    c.send(&play_in::AcceptTeleportation {
        teleport_id: pos.teleport_id,
        x: 0.5,
        y: -60.0,
        z: 0.5,
        yaw: 0.0,
        pitch: 0.0,
    })
    .await;
    c.send(&play_in::MovePlayerPos {
        x: -9.0,
        y: -60.0,
        z: 0.5,
        on_ground: true,
        horizontal_collision: false,
    })
    .await;
    let centre = c
        .wait_for(|e| {
            if let Ev::Center(x, z) = e {
                Some((*x, *z))
            } else {
                None
            }
        })
        .await;
    assert_eq!(
        centre,
        (-1, 0),
        "the first accepted move decides the centre"
    );
    server.stop().await;
}

#[tokio::test]
async fn chat_and_player_list_between_two_clients() {
    let server = TestServer::start().await;
    let mut a = Client::join(server.addr, "Alice").await;
    a.read_chunks(CHUNKS).await;
    let mut b = Client::join(server.addr, "Bob").await;

    // Bob's list holds both players; Alice learns about Bob.
    let list = b
        .wait_for(|e| match e {
            Ev::PlayerInfo(list) if list.len() == 2 => Some(list.clone()),
            _ => None,
        })
        .await;
    let names: HashSet<&str> = list.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(names, HashSet::from(["Alice", "Bob"]));
    let bob = a
        .wait_for(|e| match e {
            Ev::PlayerInfo(list) if list.iter().any(|(_, n)| n == "Bob") => Some(list.clone()),
            _ => None,
        })
        .await;
    assert_eq!(bob.len(), 1);
    b.read_chunks(CHUNKS).await;

    a.send(&play_in::Chat {
        message: "hello bob".into(),
        timestamp: 0,
        salt: 0,
        signature: None,
        last_seen_offset: 0,
        last_seen_acknowledged: [0; 3],
        last_seen_checksum: 0,
    })
    .await;
    let heard = b
        .wait_for(|e| match e {
            Ev::Chat(text) if text.contains("hello") => Some(text.clone()),
            _ => None,
        })
        .await;
    assert_eq!(heard, "<Alice> hello bob");

    // Control characters in chat get the sender kicked, like in vanilla.
    a.send(&play_in::Chat {
        message: "bad \u{a7}4 text".into(),
        timestamp: 0,
        salt: 0,
        signature: None,
        last_seen_offset: 0,
        last_seen_acknowledged: [0; 3],
        last_seen_checksum: 0,
    })
    .await;
    let reason = a
        .wait_for(|e| {
            if let Ev::Disconnect(r) = e {
                Some(r.clone())
            } else {
                None
            }
        })
        .await;
    assert!(reason.contains("Illegal"));

    // Alice leaves: Bob sees the removal and the leave message.
    let removed = b
        .wait_for(|e| {
            if let Ev::PlayerRemove(u) = e {
                Some(u.clone())
            } else {
                None
            }
        })
        .await;
    assert_eq!(removed, vec![composter_java::offline_uuid("Alice")]);
    server.stop().await;
}

#[tokio::test]
async fn duplicate_login_is_refused_with_a_reason() {
    let server = TestServer::start().await;
    let mut first = Client::join(server.addr, "Twin").await;
    first
        .wait_for(|e| matches!(e, Ev::Game(_)).then_some(()))
        .await;
    let mut second = Client::join(server.addr, "Twin").await;
    let ev = second.next_event().await.expect("a disconnect");
    let Ev::Disconnect(reason) = ev else {
        panic!("expected a disconnect, got {ev:?}")
    };
    assert!(reason.contains("same identity"), "{reason}");
    second.expect_closed().await;
    server.stop().await;
}

#[tokio::test]
async fn play_ping_request_is_echoed() {
    let server = TestServer::start().await;
    let mut c = Client::join(server.addr, "Pinger").await;
    c.send(&play_in::PingRequest { time: i64::MIN }).await;
    let time = c.wait_for(|e| match e { Ev::PongResponse(time) => Some(*time), _ => None }).await;
    assert_eq!(time, i64::MIN);
    server.stop().await;
}

#[tokio::test]
async fn keep_alive_is_sent_and_answered() {
    let server =
        TestServer::start_with(|c| c.keep_alive_interval = Duration::from_millis(150)).await;
    let mut c = Client::join(server.addr, "Pinger").await;
    for _ in 0..3 {
        let id = c
            .wait_for(|e| {
                if let Ev::KeepAlive(id) = e {
                    Some(*id)
                } else {
                    None
                }
            })
            .await;
        c.send(&play_in::KeepAlive { id }).await;
    }
    server.stop().await;
}

#[tokio::test]
async fn unanswered_or_wrong_keep_alive_disconnects() {
    let server =
        TestServer::start_with(|c| c.keep_alive_interval = Duration::from_millis(150)).await;
    let mut silent = Client::join(server.addr, "Silent").await;
    let reason = silent
        .wait_for(|e| {
            if let Ev::Disconnect(r) = e {
                Some(r.clone())
            } else {
                None
            }
        })
        .await;
    assert!(reason.contains("Timed out"), "{reason}");
    silent.expect_closed().await;

    let mut wrong = Client::join(server.addr, "Wrong").await;
    let id = wrong
        .wait_for(|e| {
            if let Ev::KeepAlive(id) = e {
                Some(*id)
            } else {
                None
            }
        })
        .await;
    wrong.send(&play_in::KeepAlive { id: id ^ 1 }).await;
    let reason = wrong
        .wait_for(|e| {
            if let Ev::Disconnect(r) = e {
                Some(r.clone())
            } else {
                None
            }
        })
        .await;
    assert!(reason.contains("Timed out"), "{reason}");
    server.stop().await;
}

#[tokio::test]
async fn wrong_protocol_version_is_refused_with_a_readable_message() {
    let server = TestServer::start().await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION - 1, Intent::Login).await;
    let disconnect: LoginDisconnect = c.expect().await;
    let text = disconnect.reason.plain_text();
    assert!(text.contains("26.3") && text.contains("777"), "{text}");
    c.expect_closed().await;
    server.stop().await;
}

#[tokio::test]
async fn invalid_names_are_refused() {
    let server = TestServer::start().await;
    for name in ["bad name", "caf\u{e9}", "tab\there", ""] {
        let mut c = Client::connect(server.addr).await;
        c.handshake(PROTOCOL_VERSION, Intent::Login).await;
        c.send(&LoginHello {
            name: name.into(),
            profile_id: Uuid::nil(),
        })
        .await;
        let disconnect: LoginDisconnect = c.expect().await;
        assert!(
            disconnect
                .reason
                .plain_text()
                .contains("Invalid player name"),
            "{name:?}"
        );
        c.expect_closed().await;
    }
    // Nothing joined.
    assert_eq!(server.core.player_count(), 0);
    server.stop().await;
}

#[tokio::test]
async fn garbage_does_not_hurt_the_server() {
    let server = TestServer::start_with(|c| c.setup_timeout = Duration::from_secs(2)).await;
    let samples: Vec<Vec<u8>> = vec![
        vec![0xFF; 64],
        // Length prefix wider than 21 bits.
        vec![0xFF, 0xFF, 0xFF, 0xFF, 0x7F, 1, 2, 3],
        // Zero-length frame.
        vec![0x00],
        // Valid frame, unknown packet id.
        vec![0x03, 0x7F, 0x01, 0x02],
        // Handshake with a bad intent and a truncated body.
        vec![0x05, 0x00, 0xF9, 0x06, 0x01, 0x61],
        // Legacy server list ping.
        vec![0xFE, 0x01, 0xFA],
        // Plausible-looking noise.
        (0..200u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 24) as u8)
            .collect(),
    ];
    for bytes in samples {
        let mut stream = TcpStream::connect(server.addr).await.unwrap();
        let _ = stream.write_all(&bytes).await;
        // Whether the server answers or closes, it must stay alive; drain until it hangs up
        // or a short while passes.
        let mut sink = [0u8; 256];
        let _ = timeout(Duration::from_millis(300), async {
            while matches!(stream.read(&mut sink).await, Ok(n) if n > 0) {}
        })
        .await;
    }
    // Still serving.
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Status).await;
    c.send(&StatusRequest).await;
    let _: StatusResponse = c.expect().await;

    // A login that stalls mid-way is cut off by the deadline.
    let mut stalled = Client::connect(server.addr).await;
    stalled.handshake(PROTOCOL_VERSION, Intent::Login).await;
    stalled.expect_closed().await;

    // A malformed (but framed) login hello: oversized name length.
    let mut bad = Client::connect(server.addr).await;
    bad.handshake(PROTOCOL_VERSION, Intent::Login).await;
    let mut out = BytesMut::new();
    let mut body = Vec::new();
    composter_java_protocol::codec::WriteExt::put_varint(&mut body, 300);
    body.extend_from_slice(&[b'a'; 40]);
    bad.encoder.encode(LoginHello::ID, &body, &mut out).unwrap();
    bad.stream.write_all(&out).await.unwrap();
    bad.expect_closed().await;
    server.stop().await;
}

/// Waits until the core has `count` players (the connection task noticed a disconnect).
async fn wait_for_players(server: &TestServer, count: u32) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while server.core.player_count() != count {
        assert!(
            tokio::time::Instant::now() < deadline,
            "player count never reached {count}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn connections_per_ip_are_limited() {
    let server = TestServer::start_with(|c| c.max_connections_per_ip = 2).await;
    let first = Client::connect(server.addr).await;
    let _second = Client::connect(server.addr).await;
    // Give the accept loop time to register both before the third arrives.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut third = Client::connect(server.addr).await;
    third.handshake(PROTOCOL_VERSION, Intent::Status).await;
    third.send(&StatusRequest).await;
    third.expect_closed().await;

    // A slot frees up when a connection ends.
    drop(first);
    let mut served = false;
    for _ in 0..50 {
        let mut c = Client::connect(server.addr).await;
        c.handshake(PROTOCOL_VERSION, Intent::Status).await;
        c.send(&StatusRequest).await;
        if c.frame().await.is_some() {
            served = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(served, "a freed slot must be usable again");
    server.stop().await;
}

#[tokio::test]
async fn silent_connections_hit_the_first_packet_and_hello_deadlines() {
    let server = TestServer::start_with(|c| {
        c.first_packet_timeout = Duration::from_millis(300);
        c.login_hello_timeout = Duration::from_millis(700);
        c.setup_timeout = Duration::from_secs(30);
    })
    .await;

    let started = std::time::Instant::now();
    let mut silent = Client::connect(server.addr).await;
    silent.expect_closed().await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "first packet deadline"
    );

    // The deadline for the hello counts from the connection, not from the handshake.
    let started = std::time::Instant::now();
    let mut stalled = Client::connect(server.addr).await;
    stalled.handshake(PROTOCOL_VERSION, Intent::Login).await;
    stalled.expect_closed().await;
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(600), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    server.stop().await;
}

#[tokio::test]
async fn flooding_actions_gets_the_client_disconnected() {
    let server = TestServer::start().await;
    let mut c = Client::join(server.addr, "Flooder").await;
    c.auto_ack = false;
    c.wait_for(|e| matches!(e, Ev::Game(_)).then_some(())).await;
    wait_for_players(&server, 1).await;

    // Far more actions than the core serves per tick and the queue holds.
    let mut out = BytesMut::new();
    for _ in 0..100_000 {
        write_packet(&play_in::PlayerLoaded, &mut c.encoder, &mut out).unwrap();
    }
    let _ = c.stream.write_all(&out).await;
    wait_for_players(&server, 0).await;
    server.stop().await;
}

#[tokio::test]
async fn view_distance_changes_reach_the_client() {
    let server = TestServer::start().await;
    let mut c = Client::join(server.addr, "Shrinker").await;
    c.read_chunks(CHUNKS).await;
    let info = ClientInformation {
        view_distance: 2,
        ..ClientInformation::default()
    };
    c.send(&play_in::ClientInformationPacket(info)).await;
    let mut radius = None;
    let mut forgotten = 0;
    while forgotten < CHUNKS - 25 {
        match c.next_event().await.expect("closed") {
            Ev::Radius(r) => {
                assert_eq!(forgotten, 0, "radius precedes the forgets");
                radius = Some(r);
            }
            Ev::Forget(..) => forgotten += 1,
            _ => {}
        }
    }
    assert_eq!(radius, Some(2));
    server.stop().await;
}

#[tokio::test]
async fn busy_port_is_a_clear_error() {
    let server = TestServer::start().await;
    let config = JavaConfig {
        bind: server.addr,
        ..JavaConfig::default()
    };
    let error = JavaFrontend::start(config, server.core.clone())
        .await
        .err()
        .expect("port is taken");
    assert!(matches!(error, StartError::Bind { .. }));
    assert!(error.to_string().contains(&server.addr.to_string()));
    server.stop().await;
}

#[tokio::test]
async fn shutdown_tells_players_and_closes() {
    let server = TestServer::start().await;
    let mut c = Client::join(server.addr, "Leaver").await;
    // Acknowledging a batch after the server hung up would make the OS reset the connection and
    // drop the buffered disconnect packet; a real client reads promptly instead.
    c.auto_ack = false;
    c.wait_for(|e| matches!(e, Ev::Game(_)).then_some(())).await;
    server.stop().await;
    let reason = c
        .wait_for(|e| {
            if let Ev::Disconnect(r) = e {
                Some(r.clone())
            } else {
                None
            }
        })
        .await;
    assert!(reason.contains("closed"), "{reason}");
}

/// Keeps the `Encode`/`Decode` imports meaningful for the raw-body helper above.
#[test]
fn login_hello_wire_is_stable() {
    let body = LoginHello {
        name: "A".into(),
        profile_id: Uuid::nil(),
    }
    .encode_to_vec()
    .unwrap();
    assert_eq!(&body[..2], &[1, b'A']);
    assert_eq!(LoginHello::decode_exact(&body).unwrap().name, "A");
}

#[tokio::test]
async fn a_second_player_is_tracked_on_the_locator_bar() {
    use play_out::{WaypointData, WaypointId, WaypointOperation};
    let server = TestServer::start().await;
    let (mut a, _) = Client::enter(server.addr, "Alice").await;
    let (mut b, _) = Client::enter(server.addr, "Bob").await;
    let alice_uuid = composter_java::offline_uuid("Alice");
    let bob_uuid = composter_java::offline_uuid("Bob");

    // Alice learns about Bob (block position, default icon) and Bob about Alice.
    let tracked = a
        .wait_for(|e| match e {
            Ev::Waypoint(w) => Some(w.clone()),
            _ => None,
        })
        .await;
    assert_eq!(tracked.operation, WaypointOperation::Track);
    assert_eq!(tracked.id, WaypointId::Uuid(bob_uuid));
    assert_eq!(tracked.icon, play_out::WaypointIcon::null());
    assert!(matches!(tracked.data, WaypointData::Vec3i { .. }), "{tracked:?}");
    let seen_by_bob = b
        .wait_for(|e| match e {
            Ev::Waypoint(w) => Some(w.clone()),
            _ => None,
        })
        .await;
    assert_eq!(seen_by_bob.id, WaypointId::Uuid(alice_uuid));

    // Bob leaves: Alice untracks him.
    drop(b);
    let removed = a
        .wait_for(|e| match e {
            Ev::Waypoint(w) if w.operation == WaypointOperation::Untrack => Some(w.clone()),
            _ => None,
        })
        .await;
    assert_eq!(removed.id, WaypointId::Uuid(bob_uuid));
    assert_eq!(removed.data, WaypointData::Empty);
}

#[tokio::test]
async fn players_see_each_other_move_swing_and_leave() {
    let server = TestServer::start().await;
    let (mut a, alice_id) = Client::enter(server.addr, "Alice").await;
    let (mut b, bob_id) = Client::enter(server.addr, "Bob").await;
    assert_ne!(alice_id, bob_id);
    let alice_uuid = composter_java::offline_uuid("Alice");
    let bob_uuid = composter_java::offline_uuid("Bob");

    // Alice: Bob's profile first, then his entity, then its skin-layer data.
    a.wait_for(|e| match e {
        Ev::PlayerInfo(list) if list.iter().any(|(u, _)| *u == bob_uuid) => Some(()),
        _ => None,
    })
    .await;
    let add = a
        .wait_for(|e| match e {
            Ev::AddEntity(add) => Some(add.clone()),
            _ => None,
        })
        .await;
    assert_eq!(add.entity_id, bob_id);
    assert_eq!(add.uuid, bob_uuid);
    assert_eq!(add.entity_type, 159, "minecraft:player");
    assert_eq!((add.x, add.y, add.z), (0.5, -60.0, 0.5));
    assert_eq!((add.x_rot, add.y_rot, add.y_head_rot), (0, 0, 0));
    let data = a
        .wait_for(|e| match e {
            Ev::EntityData(d) if d.entity_id == bob_id => Some(d.clone()),
            _ => None,
        })
        .await;
    assert_eq!(data.entity_id, bob_id);
    assert_eq!(
        data.items,
        vec![(16, play_out::EntityDataValue::Byte(0x7F))]
    );

    // Bob sees Alice the same way (and never himself).
    b.wait_for(|e| match e {
        Ev::PlayerInfo(list) if list.iter().any(|(u, _)| *u == alice_uuid) => Some(()),
        _ => None,
    })
    .await;
    let add = b
        .wait_for(|e| match e {
            Ev::AddEntity(add) => Some(add.clone()),
            _ => None,
        })
        .await;
    assert_eq!((add.entity_id, add.uuid), (alice_id, alice_uuid));

    // Movement with rotation: a relative move with packed angles, then the head yaw as its own
    // packet (angles are 1/256 turns, so the pitch of 30 degrees arrives as 29.53125).
    b.send(&play_in::MovePlayerPosRot {
        x: 4.5,
        y: -60.0,
        z: 2.5,
        yaw: 90.0,
        pitch: 30.0,
        on_ground: false,
        horizontal_collision: false,
    })
    .await;
    let sync = a
        .wait_for(|e| match e {
            Ev::EntitySync(s) => Some(*s),
            Ev::AddEntity(_) | Ev::RemoveEntities(_) => panic!("unexpected {e:?}"),
            _ => None,
        })
        .await;
    assert_eq!(sync.entity_id, bob_id);
    assert_eq!((sync.x, sync.y, sync.z), (4.5, -60.0, 2.5));
    assert_eq!((sync.yaw, sync.pitch, sync.on_ground), (90.0, 29.53125, false));
    assert!(a.move_log.contains(&(bob_id, "pos_rot")), "{:?}", a.move_log);
    let head = a
        .wait_for(|e| match e {
            Ev::Head(h) => Some(*h),
            _ => None,
        })
        .await;
    assert_eq!((head.entity_id, head.y_head_rot), (bob_id, 64));

    // Rotation only.
    b.send(&play_in::MovePlayerRot {
        yaw: -90.0,
        pitch: -10.0,
        on_ground: true,
        horizontal_collision: false,
    })
    .await;
    let sync = a
        .wait_for(|e| match e {
            Ev::EntitySync(s) => Some(*s),
            _ => None,
        })
        .await;
    assert_eq!((sync.x, sync.z), (4.5, 2.5));
    assert_eq!((sync.yaw, sync.pitch, sync.on_ground), (-90.0, -10.0, true));
    assert!(a.move_log.contains(&(bob_id, "steps")));
    assert!(a.move_log.contains(&(bob_id, "full_steps")));
    let head = a
        .wait_for(|e| match e {
            Ev::Head(h) => Some(*h),
            _ => None,
        })
        .await;
    assert_eq!(head.y_head_rot, -64);

    // Arm swing.
    b.send(&play_in::Punch).await;
    let swing = a
        .wait_for(|e| match e {
            Ev::Swing(s) => Some(*s),
            _ => None,
        })
        .await;
    assert_eq!((swing.entity_id, swing.hand), (bob_id, 0));

    // Alice's own actions never come back to her: Bob's stream has no entity of his own.
    a.send(&play_in::MovePlayerPos {
        x: 1.5,
        y: -60.0,
        z: 0.5,
        on_ground: true,
        horizontal_collision: false,
    })
    .await;
    let sync = b
        .wait_for(|e| match e {
            Ev::EntitySync(s) => Some(*s),
            Ev::Swing(_) => panic!("Bob received a swing animation of his own"),
            Ev::AddEntity(add) if add.entity_id == bob_id => panic!("self spawn"),
            _ => None,
        })
        .await;
    assert_eq!((sync.entity_id, sync.x), (alice_id, 1.5));

    // Bob disconnects: his entity goes away before his list entry.
    drop(b);
    let removed = a
        .wait_for(|e| match e {
            Ev::RemoveEntities(ids) => Some(ids.clone()),
            Ev::PlayerRemove(_) => panic!("list removal before the entity removal"),
            _ => None,
        })
        .await;
    assert_eq!(removed, vec![bob_id]);
    a.wait_for(|e| match e {
        Ev::PlayerRemove(u) if *u == vec![bob_uuid] => Some(()),
        _ => None,
    })
    .await;
    server.stop().await;
}

// ---- Blocks, inventory, commands, persistence ----

const STONE: &str = "minecraft:stone";

fn stone_item() -> i32 {
    composter_data::items::id(STONE).unwrap() as i32
}

fn stone_state() -> i32 {
    composter_data::items::block_state(composter_data::items::id(STONE).unwrap())
        .unwrap()
        .0 as i32
}

impl Client {
    /// Puts `count` of `item` into the inventory-menu slot (36 = first hotbar slot), with data
    /// components in the delimited format the reference writes (`max_stack_size` 64 and a removed
    /// `damage`), which the server has to skip correctly.
    async fn creative_pick(&mut self, menu_slot: i16, item: i32, count: i32) {
        self.send(&play_in::SetCreativeModeSlot {
            slot: menu_slot,
            item: Some(UntrustedItemStack {
                item,
                count,
                components: vec![(1, vec![64])],
                removed: vec![3],
            }),
        })
        .await;
    }

    fn next_sequence(&mut self) -> i32 {
        self.sequence += 1;
        self.sequence
    }

    async fn place(&mut self, x: i32, y: i32, z: i32, face: i32) -> i32 {
        let sequence = self.next_sequence();
        self.send(&play_in::UseItemOn {
            hand: play::hand::MAIN_HAND,
            pos: composter_java_protocol::codec::BlockPos::new(x, y, z),
            face,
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

    async fn dig(&mut self, action: i32, x: i32, y: i32, z: i32) -> i32 {
        let sequence = self.next_sequence();
        self.send(&play_in::PlayerAction {
            action,
            pos: composter_java_protocol::codec::BlockPos::new(x, y, z),
            face: play::direction::UP,
            sequence,
        })
        .await;
        sequence
    }

    /// Waits until the server has run at least `ticks` game ticks after handling every packet
    /// sent so far, however slowly it ticks: an acknowledged no-op dig is the barrier, and the
    /// periodic `set_time` packets after it tell the game time.
    async fn wait_server_ticks(&mut self, ticks: i64) {
        let sequence = self
            .dig(play::player_action::ABORT_DESTROY_BLOCK, 0, -64, 0)
            .await;
        self.until_ack(sequence).await;
        let first = self
            .wait_for(|event| match event {
                Ev::Time(time) => Some(*time),
                _ => None,
            })
            .await;
        self.wait_for(|event| match event {
            Ev::Time(time) if *time >= first + ticks => Some(()),
            _ => None,
        })
        .await;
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

/// Reads the block state at `(x, y, z)` from the sections of a chunk packet.
fn block_in_sections(sections: &[u8], x: usize, y: i32, z: usize) -> u32 {
    let mut r = composter_java_protocol::codec::Reader::new(sections);
    let section = ((y + 64) / 16) as usize;
    let local = ((y + 64) % 16) as usize;
    for index in 0.. {
        r.i16().unwrap(); // non-air count
        r.i16().unwrap(); // fluid count
        let bits = r.u8().unwrap();
        let mut palette = Vec::new();
        if bits == 0 {
            palette.push(r.varint().unwrap() as u32);
        } else {
            assert!(bits <= 8, "direct palettes are not expected in these tests");
            for _ in 0..r.varint().unwrap() {
                palette.push(r.varint().unwrap() as u32);
            }
        }
        let longs = if bits == 0 {
            Vec::new()
        } else {
            let per_long = 64 / usize::from(bits);
            (0..4096usize.div_ceil(per_long))
                .map(|_| r.i64().unwrap() as u64)
                .collect()
        };
        // Biomes: single-valued in a flat world.
        assert_eq!(r.u8().unwrap(), 0, "single-valued biomes");
        r.varint().unwrap();
        if index == section {
            let i = (local << 8) | (z << 4) | x;
            return if bits == 0 {
                palette[0]
            } else {
                let per_long = 64 / usize::from(bits);
                let word = longs[i / per_long];
                let value = (word >> ((i % per_long) * usize::from(bits))) & ((1 << bits) - 1);
                palette[value as usize]
            };
        }
    }
    unreachable!()
}

#[tokio::test]
async fn creative_client_places_and_breaks_and_others_see_it() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut a, _) = Client::enter(server.addr, "Alice").await;
    let (mut b, _) = Client::enter(server.addr, "Bob").await;

    // Pick stone into the first hotbar slot (menu slot 36), select it, place it on the grass.
    a.creative_pick(36, stone_item(), 64).await;
    a.send(&play_in::SetCarriedItem { slot: 0 }).await;
    let seq = a.place(3, -61, 0, i32::from(play::direction::UP)).await;
    let events = a.until_ack(seq).await;
    let updates = blocks_in(&events);
    assert_eq!(updates, vec![(3, -60, 0, stone_state())]);
    // The acknowledgement follows the update (and the light update of the taller column).
    assert!(matches!(events.last(), Some(Ev::Ack(s)) if *s == seq));
    assert!(events.iter().any(|e| matches!(e, Ev::Light(0, 0))));
    // The creative pick echoed the slot, and no held-slot correction was needed.
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Ev::Slot(0, Some(s)) if s.item == stone_item() && s.count == 64))
    );
    assert!(!events.iter().any(|e| matches!(e, Ev::Held(_))));

    let seen = b
        .wait_for(|e| match e {
            Ev::Block(x, y, z, s) => Some((*x, *y, *z, *s)),
            _ => None,
        })
        .await;
    assert_eq!(seen, (3, -60, 0, stone_state()));

    // Breaking: in creative the start already breaks.
    let seq = a
        .dig(play::player_action::START_DESTROY_BLOCK, 3, -60, 0)
        .await;
    let events = a.until_ack(seq).await;
    assert_eq!(blocks_in(&events), vec![(3, -60, 0, 0)]);
    let seen = b
        .wait_for(|e| match e {
            Ev::Block(x, y, z, s) => Some((*x, *y, *z, *s)),
            _ => None,
        })
        .await;
    assert_eq!(seen, (3, -60, 0, 0));

    server.stop().await;
}

#[tokio::test]
async fn piston_animation_event_precedes_final_head_and_retract_corrections() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut c, _) = Client::enter(server.addr, "Builder").await;
    let piston = composter_data::items::id("minecraft:piston").unwrap() as i32;
    let power = composter_data::items::id("minecraft:redstone_block").unwrap() as i32;
    c.creative_pick(36, piston, 4).await;
    let seq = c.place(3, -61, 0, i32::from(play::direction::UP)).await;
    let placed = c.until_ack(seq).await;
    let base = composter_world::BlockState(blocks_in(&placed)[0].3 as u32);
    assert!(composter_data::blocks::properties(base).any(|p| p == ("facing", "north")));
    c.creative_pick(36, power, 4).await;
    for extending in [true, false] {
        if extending {
            c.place(2, -61, 0, i32::from(play::direction::UP)).await;
        } else {
            c.dig(play::player_action::START_DESTROY_BLOCK, 2, -60, 0)
                .await;
        }
        let mut got_event = false;
        let mut got_base = false;
        let mut got_front = false;
        while !got_base || !got_front {
            match c.next_event().await.unwrap() {
                Ev::BlockEvent(e) => {
                    assert_eq!(e.pos, composter_java_protocol::codec::BlockPos::new(3, -60, 0));
                    assert_eq!((e.b0, e.b1), (if extending { 0 } else { 1 }, 2));
                    assert_eq!(
                        e.block,
                        i32::from(composter_data::blocks::block_id(base).unwrap())
                    );
                    got_event = true;
                }
                Ev::Block(3, -60, z @ (0 | -1), id) => {
                    assert!(
                        got_event,
                        "client must start its native moving-block entities before final states"
                    );
                    let s = composter_world::BlockState(id as u32);
                    if z == 0 {
                        assert!(
                            composter_data::blocks::properties(s).any(
                                |p| p == ("extended", if extending { "true" } else { "false" })
                            )
                        );
                        got_base = true;
                    } else {
                        assert_eq!(
                            composter_data::blocks::name(s),
                            Some(if extending {
                                "minecraft:piston_head"
                            } else {
                                "minecraft:air"
                            })
                        );
                        got_front = true;
                    }
                }
                _ => {}
            }
        }
    }
    // A player destroys the base during the next animation. Its deferred final
    // states must not put either half back after the authoritative break.
    c.place(2, -61, 0, i32::from(play::direction::UP)).await;
    c.wait_for(|ev| match ev {
        Ev::BlockEvent(p) if p.b0 == 0 => Some(()),
        _ => None,
    })
    .await;
    let seq = c
        .dig(play::player_action::START_DESTROY_BLOCK, 3, -60, 0)
        .await;
    let broken = blocks_in(&c.until_ack(seq).await);
    assert!(broken.contains(&(3, -60, 0, 0)) && broken.contains(&(3, -60, -1, 0)));
    tokio::time::sleep(Duration::from_millis(230)).await;
    let seq = c
        .dig(play::player_action::START_DESTROY_BLOCK, 2, -60, 0)
        .await;
    assert!(
        blocks_in(&c.until_ack(seq).await)
            .iter()
            .all(|(x, _, _, _)| *x != 3)
    );
    server.stop().await;
}

#[tokio::test]
async fn creative_players_get_instabuild_and_flight() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let mut c = Client::join(server.addr, "Flyer").await;
    let abilities = c
        .wait_for(|e| match e {
            Ev::Abilities(a) => Some(*a),
            _ => None,
        })
        .await;
    assert!(abilities.can_fly && abilities.instabuild && abilities.invulnerable);
    assert!(!abilities.flying);
    server.stop().await;
}

#[tokio::test]
async fn rejected_placements_are_resynced_before_the_acknowledgement() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut a, _) = Client::enter(server.addr, "Alice").await;
    a.creative_pick(36, stone_item(), 10).await;
    a.send(&play_in::SetCarriedItem { slot: 0 }).await;
    let (up, down) = (i32::from(play::direction::UP), 0);

    // Occupied target: the dirt under the grass.
    let seq = a.place(3, -61, 0, down).await;
    let events = a.until_ack(seq).await;
    let grass = composter_data::blocks::default_state("minecraft:grass_block")
        .unwrap()
        .0 as i32;
    let dirt = composter_data::blocks::default_state("minecraft:dirt").unwrap().0 as i32;
    assert_eq!(
        blocks_in(&events),
        vec![(3, -61, 0, grass), (3, -62, 0, dirt)]
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Ev::Slot(0, Some(s)) if s.item == stone_item() && s.count == 10))
    );

    // Too far away (z = 40 is inside the loaded area, but 40 blocks from the player).
    let seq = a.place(3, -61, 40, up).await;
    let events = a.until_ack(seq).await;
    assert_eq!(
        blocks_in(&events),
        vec![(3, -61, 40, grass), (3, -60, 40, 0)]
    );

    // Inside the player's own body.
    let seq = a.place(0, -61, 0, up).await;
    let events = a.until_ack(seq).await;
    assert_eq!(blocks_in(&events), vec![(0, -61, 0, grass), (0, -60, 0, 0)]);

    // Invalid hotbar selection is corrected.
    a.send(&play_in::SetCarriedItem { slot: 9 }).await;
    let seq = a.place(3, -61, 0, up).await;
    let events = a.until_ack(seq).await;
    assert_eq!(blocks_in(&events), vec![(3, -60, 0, stone_state())]);
    assert!(
        events.iter().any(|e| matches!(e, Ev::Held(0))),
        "the invalid selection is corrected to the real one"
    );
    server.stop().await;
}

#[tokio::test]
async fn invalid_held_slot_is_answered_with_the_true_one() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut a, _) = Client::enter(server.addr, "Alice").await;
    a.send(&play_in::SetCarriedItem { slot: 4 }).await;
    a.send(&play_in::SetCarriedItem { slot: 12 }).await;
    let held = a
        .wait_for(|e| match e {
            Ev::Held(s) => Some(*s),
            _ => None,
        })
        .await;
    assert_eq!(held, 4);
    server.stop().await;
}

#[tokio::test]
async fn adventure_predicates_survive_java_inventory_and_ordinary_use() {
    let server = TestServer::start_world(GameMode::Adventure, None, |_| {}).await;
    let (mut client, _) = Client::enter(server.addr, "Explorer").await;
    let id = |name| i32::from(composter_data::blocks::block_id_by_name(name).unwrap());
    assert!(server.core.console_command(
        "give Explorer sculk[can_place_on=[{blocks:grass_block},{blocks:sand}]] 2".into()
    ));
    let first = client.wait_for(|e| match e {
        Ev::Slot(0, Some(item)) if item.count == 2 => Some(item.clone()),
        _ => None,
    }).await;
    assert_eq!(first.can_place_on, [id("minecraft:grass_block"), id("minecraft:sand")]);
    assert!(first.can_break.is_empty());
    let seq = client.place(3, -61, 0, i32::from(play::direction::UP)).await;
    let events = client.until_ack(seq).await;
    let sculk = composter_data::blocks::default_state("minecraft:sculk").unwrap().0 as i32;
    assert_eq!(blocks_in(&events), [(3, -60, 0, sculk)]);
    assert!(events.iter().any(|e| matches!(
        e, Ev::Slot(0, Some(s)) if s.count == 1 && s.can_place_on == first.can_place_on
    )));
    let seq = client.place(3, -60, 0, i32::from(play::direction::UP)).await;
    let events = client.until_ack(seq).await;
    assert_eq!(blocks_in(&events), [(3, -60, 0, sculk), (3, -59, 0, 0)]);
    assert!(server.core.console_command(
        "item replace entity Explorer weapon.mainhand with diamond_hoe[can_break={blocks:sculk}]".into()
    ));
    let tool = client.wait_for(|e| match e {
        Ev::Slot(0, Some(s)) if !s.can_break.is_empty() => Some(s.clone()),
        _ => None,
    }).await;
    assert_eq!(tool.can_break, [id("minecraft:sculk")]);
    assert!(tool.can_place_on.is_empty());
    let seq = client.dig(play::player_action::START_DESTROY_BLOCK, 3, -60, 0).await;
    let events = client.until_ack(seq).await;
    assert_eq!(blocks_in(&events), [(3, -60, 0, 0)]);
    assert!(events.iter().any(|e| matches!(
        e, Ev::Slot(0, Some(s)) if s.damage == 1 && s.can_break == tool.can_break
    )));
    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn lodestone_compass_splits_a_stack_and_invalidates_only_its_target() {
    let server = TestServer::start().await;
    let (mut client, _) = Client::enter(server.addr, "Finder").await;
    assert!(server.core.console_command("setblock 3 -60 0 lodestone".into()));
    assert!(server.core.console_command("give Finder compass 2".into()));
    client.wait_for(|e| match e {
        Ev::Slot(0, Some(s)) if s.count == 2 && s.lodestone_tracker.is_none() => Some(()),
        _ => None,
    }).await;
    let seq = client.place(3, -60, 0, i32::from(play::direction::UP)).await;
    let events = client.until_ack(seq).await;
    assert!(events.iter().any(|e| matches!(e, Ev::Slot(0, Some(s)) if s.count == 1 && s.lodestone_tracker.is_none())));
    let tracker = events.iter().find_map(|e| match e {
        Ev::Slot(1, Some(s)) if s.count == 1 => s.lodestone_tracker.as_ref(),
        _ => None,
    }).expect("the second compass was not bound");
    let (dim, pos) = tracker.target.as_ref().unwrap();
    assert_eq!(*dim, composter_java_protocol::codec::Identifier::parse("minecraft:overworld").unwrap());
    assert_eq!((pos.x, pos.y, pos.z, tracker.tracked), (3, -60, 0, true));
    assert!(server.core.console_command("setblock 3 -60 0 air".into()));
    client.wait_for(|e| match e {
        Ev::Slot(1, Some(s)) if s.lodestone_tracker.as_ref().is_some_and(|t| t.tracked && t.target.is_none()) => Some(()),
        _ => None,
    }).await;
    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn survival_cannot_place_without_items_and_breaks_on_stop() {
    let server = TestServer::start().await;
    let (mut a, _) = Client::enter(server.addr, "Alice").await;
    let grass = composter_data::blocks::default_state("minecraft:grass_block")
        .unwrap()
        .0 as i32;

    // Survival starts with an empty inventory (no way to get items yet): placing is refused
    // and the empty slot is resent. (Consumption is covered by the core's tests.)
    let seq = a.place(3, -61, 0, i32::from(play::direction::UP)).await;
    let events = a.until_ack(seq).await;
    assert_eq!(blocks_in(&events), vec![(3, -61, 0, grass), (3, -60, 0, 0)]);
    assert!(events.iter().any(|e| matches!(e, Ev::Slot(0, None))));

    // Breaking: the start changes nothing; stopping after the mining time breaks the block.
    let seq = a
        .dig(play::player_action::START_DESTROY_BLOCK, 3, -61, 0)
        .await;
    let events = a.until_ack(seq).await;
    assert!(blocks_in(&events).is_empty());
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let seq = a
        .dig(play::player_action::STOP_DESTROY_BLOCK, 3, -61, 0)
        .await;
    let events = a.until_ack(seq).await;
    assert_eq!(blocks_in(&events), vec![(3, -61, 0, 0)]);
    server.stop().await;
}

#[tokio::test]
async fn out_of_range_sequences_and_junk_do_not_hurt() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut a, _) = Client::enter(server.addr, "Alice").await;
    // A hit result off the block (invalid cursor) is acknowledged without forwarding.
    let seq = a.next_sequence();
    a.send(&play_in::UseItemOn {
        hand: play::hand::OFF_HAND,
        pos: composter_java_protocol::codec::BlockPos::new(0, -61, 0),
        face: 1,
        click_x: 5.0,
        click_y: 0.5,
        click_z: 0.5,
        inside: false,
        world_border_hit: false,
        sequence: seq,
    })
    .await;
    let events = a.until_ack(seq).await;
    assert!(blocks_in(&events).is_empty());
    // Faces and slots out of range are tolerated.
    a.send(&play_in::SetCreativeModeSlot {
        slot: 45,
        item: None,
    })
    .await;
    // A negative sequence disconnects.
    a.send(&play_in::PlayerAction {
        action: play::player_action::START_DESTROY_BLOCK,
        pos: composter_java_protocol::codec::BlockPos::new(0, -61, 0),
        face: 1,
        sequence: -1,
    })
    .await;
    let reason = a
        .wait_for(|e| match e {
            Ev::Disconnect(r) => Some(r.clone()),
            _ => None,
        })
        .await;
    assert!(reason.contains("sequence"), "{reason}");
    server.stop().await;
}

#[tokio::test]
async fn command_tree_and_suggestions_follow_operator_permissions() {
    use play_out::{ArgumentParser, CommandNode};

    fn root_children(tree: &play_out::Commands) -> &[i32] {
        let CommandNode::Root { children } = &tree.nodes[tree.root_index as usize] else {
            panic!("expected a command tree root");
        };
        children
    }

    fn root_has(tree: &play_out::Commands, label: &str) -> bool {
        root_children(tree).iter().any(|&i| {
            matches!(&tree.nodes[i as usize], CommandNode::Literal { name, .. } if name == label)
        })
    }

    async fn complete(client: &mut Client, id: i32, input: &str) -> play_out::CommandSuggestions {
        client
            .send(&play_in::CommandSuggestion {
                id,
                input: input.into(),
            })
            .await;
        client
            .wait_for(|event| match event {
                Ev::CommandSuggestions(response) if response.id == id => Some(response.clone()),
                _ => None,
            })
            .await
    }

    let server = TestServer::start().await;
    let (mut alice, _) = Client::enter(server.addr, "Alice").await;
    let mut bob = Client::join(server.addr, "Bob").await;
    let tree = bob
        .wait_for(|event| match event {
            Ev::Commands(tree) => Some(tree.clone()),
            _ => None,
        })
        .await;
    assert!(root_has(&tree, "tell") && root_has(&tree, "w"));
    assert!(!root_has(&tree, "give"));

    let result = complete(&mut bob, 31, "/tell Al").await;
    assert_eq!((result.start, result.length), (6, 2));
    assert_eq!(result.matches, [("Alice".into(), None)]);
    assert!(
        complete(&mut bob, 32, "/give Alice dia")
            .await
            .matches
            .is_empty()
    );
    assert!(complete(&mut bob, 33, "/help gi").await.matches.is_empty());

    assert!(server.core.console_command("op Bob".into()));
    let tree = bob
        .wait_for(|event| match event {
            Ev::Commands(tree) if root_has(tree, "give") => Some(tree.clone()),
            _ => None,
        })
        .await;
    let give = root_children(&tree)
        .iter()
        .find_map(|&i| match &tree.nodes[i as usize] {
            CommandNode::Literal {
                name,
                executable: false,
                children,
            } if name == "give" => Some(children),
            _ => None,
        })
        .expect("give requires a target and an item");
    let CommandNode::Argument {
        parser: ArgumentParser::Players { single: false },
        ask_server: true,
        children,
        ..
    } = &tree.nodes[give[0] as usize]
    else {
        panic!("give target must request server suggestions");
    };
    assert!(matches!(
        &tree.nodes[children[0] as usize],
        CommandNode::Argument {
            parser: ArgumentParser::ItemStack,
            ask_server: true,
            executable: true,
            ..
        }
    ));

    let result = complete(&mut bob, 34, "/give Alice dia").await;
    assert_eq!((result.start, result.length), (12, 3));
    assert!(result.matches.contains(&("minecraft:diamond".into(), None)));
    assert_eq!(
        complete(&mut bob, 35, "/gamemode cre").await.matches,
        [("creative".into(), None)]
    );
    assert_eq!(
        complete(&mut bob, 36, "/time set ni").await.matches,
        [("night".into(), None)]
    );
    assert!(
        complete(&mut alice, 37, "/give Bob dia")
            .await
            .matches
            .is_empty()
    );

    assert!(server.core.console_command("deop Bob".into()));
    bob.wait_for(|event| match event {
        Ev::Commands(tree) if !root_has(tree, "give") => Some(()),
        _ => None,
    })
    .await;
    assert!(
        complete(&mut bob, 38, "/give Alice dia")
            .await
            .matches
            .is_empty()
    );
    server.stop().await;
}

#[tokio::test]
async fn unknown_commands_get_a_reply() {
    let server = TestServer::start().await;
    let (mut a, _) = Client::enter(server.addr, "Alice").await;
    a.send(&play_in::ChatCommand {
        command: "something".into(),
    })
    .await;
    let reply = a
        .wait_for(|e| match e {
            Ev::Chat(t) if t.contains("command") => Some(t.clone()),
            _ => None,
        })
        .await;
    assert_eq!(reply, "Unknown command");
    // The signed variant takes the same way.
    a.send(&play_in::ChatCommandSigned {
        command: "no_such_cmd bob hi".into(),
        signature_data: vec![0; 16 + 1 + 4 + 1],
    })
    .await;
    let reply = a
        .wait_for(|e| match e {
            Ev::Chat(t) if t.contains("command") => Some(t.clone()),
            _ => None,
        })
        .await;
    assert!(reply.contains("Unknown command"), "{reply}");
    // Control characters are refused like in chat.
    a.send(&play_in::ChatCommand {
        command: "bad\u{7f}".into(),
    })
    .await;
    let reason = a
        .wait_for(|e| match e {
            Ev::Disconnect(r) => Some(r.clone()),
            _ => None,
        })
        .await;
    assert!(reason.contains("Illegal"), "{reason}");
    server.stop().await;
}

#[tokio::test]
async fn playsound_and_stopsound_preserve_each_wire_category() {
    let server = TestServer::start().await;
    let (mut client, _) = Client::enter(server.addr, "Listener").await;
    let mut previous = None;
    for (source, name) in [
        "master", "music", "record", "weather", "block", "hostile", "neutral",
        "player", "ambient", "voice", "ui",
    ].iter().enumerate() {
        assert!(server.core.console_command(format!("playsound minecraft:probe {name} @a 0 -60 0 4 0.75 1")));
        assert!(server.core.console_command(format!("stopsound @a {name} minecraft:probe")));
        timeout(WAIT, async {
            let mut played = false;
            loop {
                let (id, body) = client.frame().await.unwrap();
                if id == pb::SOUND {
                    let packet = play_out::Sound::from_body(&body).unwrap();
                    if packet.sound.to_string() != "minecraft:probe" {
                        continue;
                    }
                    assert_eq!(packet.source, source as i32);
                    assert_eq!(packet.pitch, 0.75);
                    assert_ne!(previous, Some(packet.seed));
                    previous = Some(packet.seed);
                    played = true;
                } else if id == pb::STOP_SOUND {
                    let packet = play_out::StopSound::from_body(&body).unwrap();
                    assert!(played);
                    assert_eq!(packet.source, Some(source as i32));
                    assert_eq!(packet.sound.unwrap().to_string(), "minecraft:probe");
                    break;
                }
            }
        }).await.expect("missing sound or stop packet");
    }
    server.stop().await;
}

#[tokio::test]
async fn spawner_updates_the_display_entity_before_resetting_its_delay() {
    use composter_java_protocol::packets::play::block_entity_type;
    use composter_nbt::{Compound, Tag};
    use composter_world::{BlockEntity, BlockPos, ChunkGenerator, SpawnPotential, Spawner};

    let pos = BlockPos::new(4, -60, 1);
    let state = composter_data::blocks::default_state("minecraft:spawner").unwrap();
    let spawn_data = |id: &str| {
        Compound::new().with("entity", Tag::Compound(Compound::new().with("id", id)))
    };
    let next = spawn_data("minecraft:sheep");
    let mut chunk = FlatGenerator.generate(pos.chunk());
    chunk.set_block(4, -60, 1, state);
    chunk.set_block_entity(
        pos,
        Some(BlockEntity::Spawner(Box::new(Spawner {
            delay: -1,
            min_delay: 80,
            max_delay: 80,
            spawn_count: 0,
            spawn_data: Some(spawn_data("minecraft:cow")),
            spawn_potentials: vec![SpawnPotential {
                weight: 1,
                data: next.clone(),
            }],
            ..Spawner::default()
        }))),
    );
    let dir = tempfile::tempdir().unwrap();
    let mut storage = composter_anvil::AnvilStorage::open(dir.path()).unwrap();
    storage.save(&chunk).unwrap();

    let server = TestServer::start_world(GameMode::Creative, Some(Box::new(storage)), |_| {}).await;
    assert!(server
        .core
        .console_command("gamerule spawner_blocks_work false".into()));
    let (mut client, _) = Client::enter(server.addr, "Spawners").await;
    assert!(server
        .core
        .console_command("gamerule spawner_blocks_work true".into()));

    let wire_pos = composter_java_protocol::codec::BlockPos::new(pos.x, pos.y, pos.z);
    let mut received_display_entity = false;
    timeout(WAIT, async {
        loop {
            let (id, body) = client.frame().await.unwrap();
            match id {
                pb::BLOCK_ENTITY_DATA => {
                    let update = play_out::BlockEntityData::from_body(&body).unwrap();
                    if update.pos != wire_pos {
                        continue;
                    }
                    assert_eq!(update.type_id, block_entity_type::MOB_SPAWNER);
                    let Tag::Compound(tag) = update.data else {
                        panic!("missing spawner update tag");
                    };
                    assert_eq!(tag.get("SpawnData"), Some(&Tag::Compound(next.clone())));
                    assert_eq!(tag.get("Delay"), Some(&Tag::Short(80)));
                    assert!(tag.get("SpawnPotentials").is_none());
                    received_display_entity = true;
                }
                pb::BLOCK_EVENT => {
                    let event = play_out::BlockEvent::from_body(&body).unwrap();
                    if event.pos == wire_pos {
                        assert!(received_display_entity, "delay reset preceded the display update");
                        assert_eq!((event.b0, event.b1), (1, 0));
                        assert_eq!(
                            event.block,
                            i32::from(composter_data::blocks::block_id(state).unwrap())
                        );
                        break;
                    }
                }
                _ => {}
            }
        }
    })
    .await
    .expect("missing spawner delay reset");
    server.stop().await;
}

#[tokio::test]
async fn placed_blocks_are_still_there_after_a_server_restart() {
    let dir = tempfile::tempdir().unwrap();
    let open = || -> Box<dyn ChunkStorage> {
        Box::new(composter_anvil::AnvilStorage::open(dir.path()).unwrap())
    };

    let server = TestServer::start_world(GameMode::Creative, Some(open()), |_| {}).await;
    let (mut a, _) = Client::enter(server.addr, "Alice").await;
    a.creative_pick(36, stone_item(), 1).await;
    a.send(&play_in::SetCarriedItem { slot: 0 }).await;
    let seq = a.place(3, -61, 0, i32::from(play::direction::UP)).await;
    a.until_ack(seq).await;
    drop(a);
    server.stop().await;

    // A new server on the same world folder.
    let server = TestServer::start_world(GameMode::Creative, Some(open()), |_| {}).await;
    let (b, _) = Client::enter(server.addr, "Bob").await;
    let sections = &b.sections[&(0, 0)];
    assert_eq!(block_in_sections(sections, 3, -60, 0) as i32, stone_state());
    assert_eq!(block_in_sections(sections, 4, -60, 0), 0);
    let grass = composter_data::blocks::default_state("minecraft:grass_block")
        .unwrap()
        .0;
    assert_eq!(block_in_sections(sections, 3, -61, 0), grass);
    server.stop().await;
}

// ---------------------------------------------------------------------------------------------
// Online mode
// ---------------------------------------------------------------------------------------------

/// How the fake session server answers `hasJoined`.
#[derive(Clone)]
enum SessionReply {
    /// HTTP 200 with this JSON body.
    Profile(String),
    ChatProfiles,
    /// HTTP 204: the login is unknown.
    NoContent,
    /// Some other status line, e.g. `500 Internal Server Error`.
    Status(&'static str),
}

/// A minimal HTTP server standing in for `sessionserver.mojang.com`; records every request line.
struct FakeSession {
    addr: SocketAddr,
    requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl FakeSession {
    async fn start(reply: SessionReply) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = requests.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let reply = reply.clone();
                let log = log.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&buf[..n]),
                        }
                    }
                    let text = String::from_utf8_lossy(&request).into_owned();
                    log.lock().unwrap().push(text.clone());
                    let response = match reply {
                        SessionReply::ChatProfiles => {
                            let query = query_of(text.lines().next().unwrap());
                            let (id, name) = match query["username"].to_ascii_lowercase().as_str() {
                                "alice" => ("dc1beebcc42a4b9081ea38a663b8490c", "Alice"),
                                "bob" => ("32e92beec0e6430686643b6c2ad3329d", "Bob"),
                                "late" => ("f59c750409784cc4aae8c5e1c01245af", "Late"),
                                name => panic!("unknown fixture {name}"),
                            };
                            let body = serde_json::json!({"id":id, "name":name}).to_string();
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                        }
                        SessionReply::Profile(body) => format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        ),
                        SessionReply::NoContent => {
                            "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_string()
                        }
                        SessionReply::Status(line) => format!(
                            "HTTP/1.1 {line}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        ),
                    };
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self {
            addr,
            requests,
            task,
        }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Query parameters of the recorded requests' first lines (`GET /path?query HTTP/1.1`).
    fn request_lines(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.lines().next().unwrap().to_string())
            .collect()
    }
}

impl Drop for FakeSession {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn online_server(session_url: String) -> TestServer {
    TestServer::start_with(move |c| {
        c.online_mode = true;
        c.session_server = session_url;
    })
    .await
}

/// `new BigInteger(sha1).toString(16)` written differently from the server's code: the
/// negative case negates by keeping the lowest set bit and inverting everything above it.
fn reference_hash(secret: &[u8; 16], public_key: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let mut sha = Sha1::new();
    sha.update(b"");
    sha.update(secret);
    sha.update(public_key);
    let digest: Vec<u8> = sha.finalize().to_vec();
    let negative = digest[0] & 0x80 != 0;
    let mut bytes = digest.clone();
    if negative {
        let lowest = bytes.iter().rposition(|&b| b != 0).unwrap();
        bytes[lowest] = 0u8.wrapping_sub(bytes[lowest]);
        for b in &mut bytes[..lowest] {
            *b = !*b;
        }
    }
    let mut text = String::new();
    for b in bytes {
        text.push_str(&format!("{b:02x}"));
    }
    let text = text.trim_start_matches('0');
    format!("{}{}", if negative { "-" } else { "" }, text)
}

const NOTCH_UUID: &str = "069a79f444e94726a5befca90e38aaf5";
const SECRET: [u8; 16] = *b"0123456789abcdef";

fn notch_profile_json() -> String {
    format!(
        r#"{{"id":"{NOTCH_UUID}","name":"Notch","properties":[{{"name":"textures","value":"dGV4dHVyZXM=","signature":"c2ln"}}]}}"#
    )
}

fn query_of(request_line: &str) -> HashMap<String, String> {
    let target = request_line.split_whitespace().nth(1).unwrap();
    let (path, query) = target.split_once('?').unwrap();
    assert_eq!(path, "/session/minecraft/hasJoined");
    query
        .split('&')
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap();
            (k.to_string(), v.to_string())
        })
        .collect()
}

#[tokio::test]
async fn online_login_uses_the_session_profile_and_plays_encrypted() {
    let session = FakeSession::start(SessionReply::Profile(notch_profile_json())).await;
    let server = online_server(session.url()).await;

    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    // The requested name only differs in case; the session server's spelling wins.
    c.send(&LoginHello {
        name: "notch".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    let request = c.encryption_response(SECRET, |_| {}).await;
    let finished = c.finish_login().await;
    let uuid = Uuid::parse_str(NOTCH_UUID).unwrap();
    assert_eq!(finished.profile_id, uuid);
    assert_eq!(finished.name, "Notch");
    assert_eq!(finished.properties.len(), 1);
    assert_eq!(finished.properties[0].name, "textures");
    assert_eq!(finished.properties[0].value, "dGV4dHVyZXM=");
    assert_eq!(finished.properties[0].signature.as_deref(), Some("c2ln"));

    // The session server was asked once, with the right name and the hash of the exchange,
    // and without the client's address.
    let lines = session.request_lines();
    assert_eq!(lines.len(), 1);
    let query = query_of(&lines[0]);
    assert_eq!(query["username"], "notch");
    assert_eq!(
        query["serverId"],
        reference_hash(&SECRET, &request.public_key)
    );
    assert_eq!(query.len(), 2, "no ip parameter: {query:?}");

    let c = c.configure_with_skin_parts(0x02).await;
    let (mut c, entity_id) = Client::load_world(c).await;
    // The signed property is unchanged in the local player's ADD_PLAYER entry.
    assert_eq!(c.skin_parts(entity_id).await, 0x02);
    let own = &c.seen_profiles[&uuid];
    assert_eq!(own.properties, finished.properties);
    assert!(!own.show_hat);
    assert!(server.core.player_count() >= 1);

    // Walk and chat over the encrypted, compressed stream.
    c.send(&play_in::MovePlayerPos {
        x: -9.0,
        y: -60.0,
        z: 0.5,
        on_ground: true,
        horizontal_collision: false,
    })
    .await;
    let centre = c
        .wait_for(|e| {
            if let Ev::Center(x, z) = e {
                Some((*x, *z))
            } else {
                None
            }
        })
        .await;
    assert_eq!(centre, (-1, 0));
    // A message long enough to be compressed on the way back.
    let message = "hello ".repeat(40);
    c.send(&play_in::Chat {
        message: message.clone(),
        timestamp: 0,
        salt: 0,
        signature: None,
        last_seen_offset: 0,
        last_seen_acknowledged: [0; 3],
        last_seen_checksum: 0,
    })
    .await;
    let heard = c
        .wait_for(|e| match e {
            Ev::Chat(text) if text.contains("hello") => Some(text.clone()),
            _ => None,
        })
        .await;
    assert_eq!(heard, format!("<Notch> {message}"));
    server.stop().await;
}

#[tokio::test]
async fn online_mode_second_login_works_with_a_new_secret() {
    // The key pair is created once; every connection brings its own secret and token.
    let session = FakeSession::start(SessionReply::Profile(notch_profile_json())).await;
    let server = online_server(session.url()).await;
    let (mut first, _) = Client::join_online(server.addr, "Notch", SECRET).await;
    first.read_chunks(CHUNKS).await;
    let mut other = Client::connect(server.addr).await;
    other.handshake(PROTOCOL_VERSION, Intent::Login).await;
    other
        .send(&LoginHello {
            name: "Notch".into(),
            profile_id: Uuid::nil(),
        })
        .await;
    let a: EncryptionRequest = {
        let mut probe = Client::connect(server.addr).await;
        probe.handshake(PROTOCOL_VERSION, Intent::Login).await;
        probe
            .send(&LoginHello {
                name: "Probe".into(),
                profile_id: Uuid::nil(),
            })
            .await;
        probe.expect().await
    };
    let b: EncryptionRequest = other.expect().await;
    assert_eq!(a.public_key, b.public_key, "one key pair per listener");
    assert_ne!(
        a.verify_token, b.verify_token,
        "a fresh token per connection"
    );
    server.stop().await;
}

#[tokio::test]
async fn session_server_rejecting_the_login_disconnects_like_vanilla() {
    for reply in [
        SessionReply::NoContent,
        SessionReply::Status("403 Forbidden"),
        SessionReply::Profile("not json".into()),
        // A different player than the one that asked.
        SessionReply::Profile(format!(r#"{{"id":"{NOTCH_UUID}","name":"Other"}}"#)),
    ] {
        let session = FakeSession::start(reply).await;
        let server = online_server(session.url()).await;
        let mut c = Client::connect(server.addr).await;
        c.handshake(PROTOCOL_VERSION, Intent::Login).await;
        c.send(&LoginHello {
            name: "Notch".into(),
            profile_id: Uuid::nil(),
        })
        .await;
        c.encryption_response(SECRET, |_| {}).await;
        // The disconnect already travels encrypted.
        let disconnect: LoginDisconnect = c.expect().await;
        assert_eq!(disconnect.reason.plain_text(), "Failed to verify username!");
        c.expect_closed().await;
        assert_eq!(server.core.player_count(), 0);
        server.stop().await;
    }
}

#[tokio::test]
async fn unreachable_session_server_disconnects_like_vanilla() {
    // A port nobody listens on: bind, note the port, drop the listener.
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let server = online_server(format!("http://{closed}")).await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: "Notch".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    c.encryption_response(SECRET, |_| {}).await;
    let disconnect: LoginDisconnect = c.expect().await;
    assert_eq!(
        disconnect.reason.plain_text(),
        "Authentication servers are down. Please try again later, sorry!"
    );
    c.expect_closed().await;
    server.stop().await;
}

/// Runs one login in which the client spoils its encryption response; the server must hang up
/// without telling anything and without ever asking the session server.
async fn spoiled_response_is_refused(
    secret: [u8; 16],
    tweak: impl FnOnce(&mut EncryptionResponse, &EncryptionRequest),
) {
    let session = FakeSession::start(SessionReply::Profile(notch_profile_json())).await;
    let server = online_server(session.url()).await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: "Notch".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    let request: EncryptionRequest = c.expect().await;
    let public =
        <rsa::PublicKey as rsa::pkcs8::DecodePublicKey>::from_public_key_der(&request.public_key)
            .unwrap();
    let mut response = EncryptionResponse {
        encrypted_secret: public.pkcs1v15_encrypt(&secret).unwrap(),
        encrypted_verify_token: public.pkcs1v15_encrypt(&request.verify_token).unwrap(),
    };
    tweak(&mut response, &request);
    c.send(&response).await;
    // Plaintext nor ciphertext comes back: the connection is just closed. (Reading raw, because
    // whatever arrives could not be a frame of a cipher we never started.)
    let mut sink = Vec::new();
    let read = timeout(WAIT, c.stream.read_to_end(&mut sink)).await;
    assert!(read.is_ok(), "connection must end");
    assert!(sink.is_empty(), "nothing may be sent back: {sink:?}");
    assert!(
        session.request_lines().is_empty(),
        "session server not asked"
    );
    assert_eq!(server.core.player_count(), 0);
    server.stop().await;
}

#[tokio::test]
async fn wrong_verify_token_is_refused() {
    spoiled_response_is_refused(SECRET, |response, request| {
        let public = <rsa::PublicKey as rsa::pkcs8::DecodePublicKey>::from_public_key_der(
            &request.public_key,
        )
        .unwrap();
        let wrong: Vec<u8> = request.verify_token.iter().map(|b| b ^ 0xFF).collect();
        response.encrypted_verify_token = public.pkcs1v15_encrypt(&wrong).unwrap();
    })
    .await;
}

#[tokio::test]
async fn secret_of_the_wrong_length_is_refused() {
    for len in [0usize, 15, 17, 32] {
        let secret = vec![9u8; len];
        spoiled_response_is_refused(SECRET, |response, request| {
            let public = <rsa::PublicKey as rsa::pkcs8::DecodePublicKey>::from_public_key_der(
                &request.public_key,
            )
            .unwrap();
            response.encrypted_secret = public.pkcs1v15_encrypt(&secret).unwrap();
        })
        .await;
    }
}

#[tokio::test]
async fn garbage_instead_of_ciphertext_is_refused() {
    // PKCS#1 v1.5 decryption uses implicit rejection (`rsa` 0.10): a ciphertext below the modulus
    // with broken padding yields a deterministic pseudo-random plaintext instead of an error, of
    // 16 bytes for about one key in 118. Such garbage in place of the secret is then
    // indistinguishable from a secret the client chose, so it can only be refused for sure when
    // it is not a valid RSA representative (not below the modulus) or the token is spoiled too.
    spoiled_response_is_refused(SECRET, |response, _| {
        // At least the modulus: the representative check rejects it before any decryption.
        response.encrypted_secret = vec![0xFF; 128];
    })
    .await;
    spoiled_response_is_refused(SECRET, |response, _| {
        response.encrypted_verify_token = vec![0; 128];
    })
    .await;
    spoiled_response_is_refused(SECRET, |response, _| {
        // Below the modulus (its top byte is at least 0x80) and implicitly rejected, both blobs.
        response.encrypted_secret = vec![0x40; 128];
        response.encrypted_verify_token = vec![0x41; 128];
    })
    .await;
    spoiled_response_is_refused(SECRET, |response, _| {
        // Not the length of the RSA modulus.
        response.encrypted_secret = vec![1, 2, 3];
        response.encrypted_verify_token = Vec::new();
    })
    .await;
    spoiled_response_is_refused(SECRET, |response, _| {
        // Larger than anything the server is willing to look at.
        response.encrypted_secret = vec![0xFF; 512];
    })
    .await;
}

#[tokio::test]
async fn oversized_blob_is_refused_before_decryption() {
    let session = FakeSession::start(SessionReply::NoContent).await;
    let server = online_server(session.url()).await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: "Notch".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    let _: EncryptionRequest = c.expect().await;
    // Hand-built body: a secret blob of 100000 bytes (the codec of the test client would
    // refuse to write it).
    let mut body = Vec::new();
    composter_java_protocol::codec::WriteExt::put_varint(&mut body, 100_000);
    body.extend(std::iter::repeat_n(7u8, 100_000));
    composter_java_protocol::codec::WriteExt::put_varint(&mut body, 0);
    let mut out = BytesMut::new();
    c.encoder
        .encode(
            composter_java_protocol::generated::packet_ids::login::serverbound::KEY,
            &body,
            &mut out,
        )
        .unwrap();
    let _ = c.stream.write_all(&out).await;
    c.expect_closed().await;
    assert!(session.request_lines().is_empty());
    server.stop().await;
}

#[tokio::test]
async fn encryption_cannot_be_skipped_in_online_mode() {
    let session = FakeSession::start(SessionReply::Profile(notch_profile_json())).await;
    let server = online_server(session.url()).await;
    // Each of these packets, sent where the encryption response is due, ends the connection.
    for attempt in 0..3 {
        let mut c = Client::connect(server.addr).await;
        c.handshake(PROTOCOL_VERSION, Intent::Login).await;
        c.send(&LoginHello {
            name: "Notch".into(),
            profile_id: Uuid::nil(),
        })
        .await;
        let _: EncryptionRequest = c.expect().await;
        match attempt {
            0 => c.send(&LoginAcknowledged).await,
            1 => {
                c.send(&LoginHello {
                    name: "Notch".into(),
                    profile_id: Uuid::nil(),
                })
                .await
            }
            // Something the server does not model at all (custom query answer, id 2).
            _ => {
                let mut out = BytesMut::new();
                c.encoder.encode(2, &[0, 0], &mut out).unwrap();
                c.stream.write_all(&out).await.unwrap();
            }
        }
        c.expect_closed().await;
    }
    assert!(session.request_lines().is_empty());
    assert_eq!(server.core.player_count(), 0);
    server.stop().await;
}

#[tokio::test]
async fn online_mode_still_validates_the_name_first() {
    let session = FakeSession::start(SessionReply::NoContent).await;
    let server = online_server(session.url()).await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: "bad name&x=1".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    let disconnect: LoginDisconnect = c.expect().await;
    assert!(
        disconnect
            .reason
            .plain_text()
            .contains("Invalid player name")
    );
    assert!(session.request_lines().is_empty());
    server.stop().await;
}

#[tokio::test]
async fn silent_client_in_the_encryption_exchange_times_out() {
    let session = FakeSession::start(SessionReply::NoContent).await;
    let server = TestServer::start_with(|c| {
        c.online_mode = true;
        c.session_server = session.url();
        c.setup_timeout = Duration::from_millis(800);
    })
    .await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: "Notch".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    let _: EncryptionRequest = c.expect().await;
    let started = std::time::Instant::now();
    c.expect_closed().await;
    assert!(started.elapsed() < Duration::from_secs(5));
    server.stop().await;
}

#[tokio::test]
async fn slow_session_server_is_cut_off_by_the_login_timeout() {
    // A server that accepts and never answers.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", silent.local_addr().unwrap());
    let keep = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((s, _)) = silent.accept().await {
            held.push(s);
        }
    });
    let server = TestServer::start_with(|c| {
        c.online_mode = true;
        c.session_server = url;
        c.setup_timeout = Duration::from_millis(1500);
    })
    .await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: "Notch".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    c.encryption_response(SECRET, |_| {}).await;
    let started = std::time::Instant::now();
    // Closed (possibly after a disconnect message) well before the 10 s HTTP timeout.
    while c.frame().await.is_some() {}
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "{:?}",
        started.elapsed()
    );
    keep.abort();
    server.stop().await;
}

#[tokio::test]
async fn offline_mode_does_not_encrypt_or_contact_anyone() {
    let session = FakeSession::start(SessionReply::NoContent).await;
    // `online_mode` stays false: the session URL is never used.
    let server = TestServer::start_with(|c| c.session_server = session.url()).await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: "Steve".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    // The first packet is the compression setup, not an encryption request.
    let _: SetCompression = c.expect().await;
    assert!(session.request_lines().is_empty());
    server.stop().await;
}

#[tokio::test]
async fn invalid_session_server_url_fails_at_startup() {
    let core = Server::spawn(CoreConfig::default(), Arc::new(FlatGenerator));
    let error = JavaFrontend::start(
        JavaConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            online_mode: true,
            session_server: "not a url".into(),
            ..JavaConfig::default()
        },
        core.clone(),
    )
    .await
    .err()
    .expect("must fail");
    assert!(matches!(error, StartError::Auth(_)));
    core.shutdown();
    tokio::task::spawn_blocking(move || core.wait())
        .await
        .unwrap();
}

#[tokio::test]
async fn online_mode_auth_rate_limiter_blocks_flood() {
    let session = FakeSession::start(SessionReply::NoContent).await;
    let server = online_server(session.url()).await;

    // Default per-IP limit is 8 requests per 60s window; the first 8 reach the session server.
    for i in 0..8 {
        let mut c = Client::connect(server.addr).await;
        c.handshake(PROTOCOL_VERSION, Intent::Login).await;
        c.send(&LoginHello {
            name: format!("User{i}"),
            profile_id: Uuid::nil(),
        })
        .await;
        c.encryption_response(SECRET, |_| {}).await;
        let disconnect: LoginDisconnect = c.expect().await;
        assert_eq!(disconnect.reason.plain_text(), "Failed to verify username!");
        c.expect_closed().await;
    }
    assert_eq!(session.request_lines().len(), 8);

    // The 9th attempt from the same IP is rejected before contacting the session server.
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: "User9".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    c.encryption_response(SECRET, |_| {}).await;
    let disconnect: LoginDisconnect = c.expect().await;
    assert!(
        disconnect.reason.plain_text().contains("Too many login"),
        "unexpected reason: {}",
        disconnect.reason.plain_text()
    );
    c.expect_closed().await;
    assert_eq!(
        session.request_lines().len(),
        8,
        "rate-limited login must not hit the session server"
    );
    server.stop().await;
}

#[tokio::test]
async fn recipe_command_updates_the_java_recipe_book() {
    let server = TestServer::start_world(GameMode::Survival, None, |_| {}).await;
    let (mut client, _) = Client::enter(server.addr, "RecipeBook").await;
    let db = composter_data::recipe_book::catalog();
    let update = client
        .wait_for(|event| match event {
            Ev::Recipes(pb::UPDATE_RECIPES, body) => Some(body.clone()),
            _ => None,
        })
        .await;
    assert_eq!(update.as_ref(), db.update_recipes);
    let initial = client
        .wait_for(|event| match event {
            Ev::Recipes(pb::RECIPE_BOOK_ADD, body) => Some(body.clone()),
            _ => None,
        })
        .await;
    assert_eq!(initial.as_ref(), &[0, 1]);

    assert!(
        server
            .core
            .console_command("recipe give RecipeBook stick".to_owned())
    );
    let [entry] = db.recipes["minecraft:stick"].as_slice() else {
        panic!("one stick display");
    };
    // The first tick also unlocks recipes from advancement rewards (the crafting
    // table via `recipes/root`), so skip additions that are not the stick.
    let add = client
        .wait_for(|event| match event {
            Ev::Recipes(pb::RECIPE_BOOK_ADD, body)
                if body.len() > 2 && body[1..body.len() - 2] == *entry.payload =>
            {
                Some(body.clone())
            }
            _ => None,
        })
        .await;
    assert_eq!(add[0], 1);
    assert_eq!(&add[1..add.len() - 2], entry.payload);
    assert_eq!(&add[add.len() - 2..], &[2, 0]);

    assert!(
        server
            .core
            .console_command("recipe take RecipeBook stick".to_owned())
    );
    let removed = client
        .wait_for(|event| match event {
            Ev::Recipes(pb::RECIPE_BOOK_REMOVE, body) => Some(body.clone()),
            _ => None,
        })
        .await;
    let mut expected = Vec::new();
    expected.put_varint(1);
    expected.put_varint(entry.id as i32);
    assert_eq!(removed.as_ref(), expected);
    server.stop().await;
}

#[tokio::test]
async fn weather_command_sends_rain_and_thunder_game_events_over_java() {
    let server = TestServer::start_world(GameMode::Survival, None, |_| {}).await;
    let (mut client, _) = Client::enter(server.addr, "Stormy").await;
    assert!(server.core.console_command("weather thunder".to_owned()));
    // START_RAINING (1) once the rain level passes 0.2, then the level events (7, 8).
    let start = client
        .wait_for(|event| match event {
            Ev::Game(game) if game.event == 1 => Some(game.param),
            _ => None,
        })
        .await;
    assert_eq!(start, 0.0);
    let rain = client
        .wait_for(|event| match event {
            Ev::Game(game) if game.event == 7 => Some(game.param),
            _ => None,
        })
        .await;
    assert!(rain > 0.2 && rain <= 1.0, "{rain}");
    let thunder = client
        .wait_for(|event| match event {
            Ev::Game(game) if game.event == 8 => Some(game.param),
            _ => None,
        })
        .await;
    assert!((0.0..=1.0).contains(&thunder), "{thunder}");
    assert!(server.core.console_command("weather clear".to_owned()));
    client
        .wait_for(|event| match event {
            Ev::Game(game) if game.event == 2 => Some(()),
            _ => None,
        })
        .await;
    server.stop().await;
}

#[tokio::test]
async fn throwable_projectile_spawns_moves_and_despawns_over_java() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut client, owner) = Client::enter(server.addr, "Thrower").await;
    // Give the snowball several ticks of flight. From ground level the same
    // pitch can hit before a movement update follows the spawn packet.
    client.send(&play_in::MovePlayerPosRot {
        x: 0.5, y: -56.0, z: 0.5, yaw: -90.0, pitch: 35.0,
        on_ground: false, horizontal_collision: false,
    }).await;
    client.send(&play_in::ClientTickEnd).await;
    let snowball = composter_data::items::id("minecraft:snowball").unwrap() as i32;
    client
        .send(&play_in::SetCreativeModeSlot {
            slot: 36,
            item: Some(UntrustedItemStack {
                item: snowball,
                count: 2,
                components: vec![],
                removed: vec![],
            }),
        })
        .await;
    // Wait for the slot echo and a server tick boundary: the launch must not
    // inherit the upward movement from the preceding server tick.
    client.wait_for(|event| match event {
        Ev::Slot(0, Some(item)) if item.item == snowball => Some(()),
        _ => None,
    }).await;
    assert!(server.core.rcon_command("list".into()).is_some());
    let sequence = client.next_sequence();
    client
        .send(&play_in::UseItem {
            hand: play::hand::MAIN_HAND,
            sequence,
            yaw: -90.0,
            pitch: 35.0,
        })
        .await;
    let type_id = composter_data::entities::id("minecraft:snowball").unwrap() as i32;
    let spawn = client
        .wait_for(|event| match event {
            Ev::AddEntity(add) if add.entity_type == type_id => Some(add.clone()),
            _ => None,
        })
        .await;
    assert_eq!(spawn.data, owner);
    assert!(spawn.dx > 1.0 && spawn.dy < -0.7 && spawn.dz.abs() < 0.04);
    let move_packet = client
        .wait_for(|event| match event {
            Ev::EntitySync(packet) if packet.entity_id == spawn.entity_id => Some(*packet),
            _ => None,
        })
        .await;
    assert!(move_packet.x > spawn.x && move_packet.y < spawn.y);
    client
        .wait_for(|event| match event {
            Ev::RemoveEntities(ids) if ids.contains(&spawn.entity_id) => Some(()),
            _ => None,
        })
        .await;
    server.stop().await;
}

#[tokio::test]
async fn firework_rocket_spawns_with_its_item_bursts_with_event_17_and_despawns_over_java() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
        let (mut client, owner) = Client::enter(server.addr, "Pyro").await;
        let rocket = composter_data::items::id("minecraft:firework_rocket").unwrap() as i32;
        client.creative_pick(36, rocket, 1).await;
        client
            .place(3, -61, 0, i32::from(play::direction::UP))
            .await;
        let type_id = composter_data::entities::id("minecraft:firework_rocket").unwrap() as i32;
        let spawn = client
            .wait_for(|event| match event {
                Ev::AddEntity(add) if add.entity_type == type_id => Some(add.clone()),
                _ => None,
            })
            .await;
        assert_eq!(spawn.data, owner);
        // The rocket's item travels as its synched data (the burst reads its explosions).
        let item_slot = composter_data::entity_data::find_field(
            "minecraft:firework_rocket",
            "DATA_ID_FIREWORKS_ITEM",
        )
        .expect("rocket item accessor")
        .id;
        client
            .wait_for(|event| match event {
                Ev::EntityData(data)
                    if data.entity_id == spawn.entity_id
                        && data.items.iter().any(|(slot, _)| *slot == item_slot) =>
                {
                    Some(())
                }
                _ => None,
            })
            .await;
        client
            .wait_for(|event| match event {
                Ev::EntityEvent(e)
                    if e.entity_id == spawn.entity_id
                        && e.event_id == composter_java_protocol::packets::play::entity_event::FIREWORKS_EXPLODE =>
                {
                    Some(())
                }
                _ => None,
            })
            .await;
        client
            .wait_for(|event| match event {
                Ev::RemoveEntities(ids) if ids.contains(&spawn.entity_id) => Some(()),
                _ => None,
            })
            .await;
        server.stop().await;
    })
    .await
    .expect("firework packets");
}

#[tokio::test]
async fn java_actor_variant_and_copper_state_fields_survive_the_wire() {
    use play_out::EntityDataValue::Varint;
    tokio::time::timeout(Duration::from_secs(20), async {
        let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
        let (mut client, _) = Client::enter(server.addr, "Observer").await;
        for (kind, expected) in [
            ("minecraft:frog", vec![(18, Varint(27, 1))]),
            ("minecraft:zombie_nautilus", vec![(21, Varint(32, 0))]),
            ("minecraft:copper_golem", vec![(16, Varint(38, 0)), (17, Varint(37, 0))]),
        ] {
            let ty = composter_data::entities::id(kind).unwrap() as i32;
            assert!(server.core.console_command(format!("summon {kind} 3.5 -60 0.5")));
            let id = client.wait_for(|e| match e {
                Ev::AddEntity(a) if a.entity_type == ty => Some(a.entity_id),
                _ => None,
            }).await;
            let items = client.wait_for(|e| match e {
                Ev::EntityData(d) if d.entity_id == id => Some(d.items.clone()),
                _ => None,
            }).await;
            for field in expected {
                assert!(items.contains(&field), "{kind} missing {field:?} in {items:?}");
            }
        }
        server.stop().await;
    }).await.expect("Java variant metadata");
}

#[tokio::test]
async fn command_summoned_stand_is_visible_and_speaks_as_its_own_team_member() {
    use composter_java_protocol::generated::entity_data::accessor::armor_stand::DATA_CLIENT_FLAGS;
    use play_out::{CommandNode, EntityDataValue};

    tokio::time::timeout(Duration::from_secs(25), async {
        let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
        let (mut client, _) = Client::enter(server.addr, "Witness").await;
        assert!(server.core.console_command("op Witness".into()));
        client
            .wait_for(|ev| match ev {
                Ev::Commands(tree)
                    if tree.nodes.iter().any(|n| {
                        matches!(n, CommandNode::Literal { name, .. } if name == "summon")
                    }) => Some(()),
                _ => None,
            })
            .await;
        let kind = composter_data::entities::id("minecraft:armor_stand").unwrap() as i32;
        client
            .send(&play_in::ChatCommand {
                command: "summon armor_stand 3.5 -60 0.5 {Tags:['sender'],Small:1b,ShowArms:1b}".into(),
            })
            .await;
        let id = client
            .wait_for(|ev| match ev {
                Ev::AddEntity(a) if a.entity_type == kind => Some(a.entity_id),
                _ => None,
            })
            .await;
        let fields = client
            .wait_for(|ev| match ev {
                Ev::EntityData(p) if p.entity_id == id => Some(p.items.clone()),
                _ => None,
            })
            .await;
        assert!(fields.contains(&(DATA_CLIENT_FLAGS, EntityDataValue::Byte(0x05))));
        for line in [
            "team add chatters",
            "team join chatters Witness",
            "team join chatters @e[tag=sender]",
            "execute as @e[tag=sender] run teammsg hello",
        ] {
            client.send(&play_in::ChatCommand { command: line.into() }).await;
        }
        let reply = client
            .wait_for(|ev| match ev {
                Ev::Chat(text) if text.contains("hello") => Some(text.clone()),
                _ => None,
            })
            .await;
        assert_eq!(reply, "[chatters] <Armor Stand> hello");
        client
            .send(&play_in::ChatCommand { command: "kill @e[tag=sender]".into() })
            .await;
        client
            .wait_for(|ev| match ev {
                Ev::RemoveEntities(ids) if ids.contains(&id) => Some(()),
                _ => None,
            })
            .await;
        server.stop().await;
    })
    .await
    .expect("armor stand command, metadata, team message and removal");
}

#[tokio::test]
async fn boat_driver_strokes_reach_java_observers_and_clear_on_exit() {
    async fn expect_oars(client: &mut Client, boat: i32, left: bool, right: bool) {
        client.wait_for(|ev| match ev {
            Ev::EntityData(d) if d.entity_id == boat
                && d.items.contains(&(11, play_out::EntityDataValue::Boolean(left)))
                && d.items.contains(&(12, play_out::EntityDataValue::Boolean(right))) => Some(()),
            _ => None,
        }).await;
    }
    tokio::time::timeout(Duration::from_secs(20), async {
        let server = TestServer::start_world(GameMode::Survival, None, |_| {}).await;
        let (mut pilot, _) = Client::enter(server.addr, "Pilot").await;
        let (mut observer, _) = Client::enter(server.addr, "Observer").await;
        let kind = composter_data::entities::id("minecraft:oak_boat").unwrap() as i32;
        assert!(server.core.console_command("summon oak_boat 1 -60 1".into()));
        let id = pilot.wait_for(|ev| match ev {
            Ev::AddEntity(e) if e.entity_type == kind => Some(e.entity_id),
            _ => None,
        }).await;
        pilot.send(&play_in::Interact {
            entity_id: id, hand: play::hand::MAIN_HAND,
            x: 0., y: 0.3, z: 0., secondary: false,
        }).await;
        pilot.send(&play_in::PaddleBoat { left: true, right: false }).await;
        expect_oars(&mut observer, id, true, false).await;
        pilot.send(&play_in::PaddleBoat { left: false, right: true }).await;
        expect_oars(&mut observer, id, false, true).await;
        assert!(server.core.console_command("ride Pilot dismount".into()));
        expect_oars(&mut observer, id, false, false).await;
        server.stop().await;
    }).await.expect("boat paddle replication");
}

#[tokio::test]
async fn native_cow_uses_java_spawn_interaction_age_and_death_packets() {
    // The cooldown of a netherite axe (attack speed 1) plus a margin for the reset landing a
    // tick after the swap.
    const TICKS_FOR_FULL_AXE_SWING: i64 = 25;
    tokio::time::timeout(Duration::from_secs(30), async {
        let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
        let (mut client, _) = Client::enter(server.addr, "CattleKeeper").await;
        let cow = composter_data::entities::id("minecraft:cow").unwrap() as i32;
        let egg = composter_data::items::id("minecraft:cow_spawn_egg").unwrap() as i32;
        client.creative_pick(36, egg, 1).await;
        client
            .place(3, -61, 0, i32::from(play::direction::UP))
            .await;
        let parent = client
            .wait_for(|event| match event {
                Ev::AddEntity(a) if a.entity_type == cow => Some(a.entity_id),
                _ => None,
            })
            .await;
        client
            .wait_for(|event| match event {
                Ev::EntitySync(p) if p.entity_id == parent && p.on_ground => Some(()),
                _ => None,
            })
            .await;
        client
            .send(&play_in::Interact {
                entity_id: parent,
                hand: play::hand::MAIN_HAND,
                x: 0.0,
                y: 0.8,
                z: 0.0,
                secondary: false,
            })
            .await;
        let baby = client
            .wait_for(|event| match event {
                Ev::AddEntity(a) if a.entity_type == cow && a.entity_id != parent => {
                    Some(a.entity_id)
                }
                _ => None,
            })
            .await;
        client
            .wait_for(|event| match event {
                Ev::EntityData(data)
                    if data.entity_id == baby
                        && data.items.contains(&(
                            play::entity_data::AGEABLE_BABY,
                            play_out::EntityDataValue::Boolean(true),
                        ))
                        && data.items.contains(&(18, play_out::EntityDataValue::Varint(23, 1)))
                        && data.items.contains(&(19, play_out::EntityDataValue::Varint(24, 0))) =>
                {
                    Some(())
                }
                _ => None,
            })
            .await;

        let axe = composter_data::items::id("minecraft:netherite_axe").unwrap() as i32;
        client.creative_pick(36, axe, 1).await;
        // Swapping the held item resets the attack cooldown, which recovers per server tick
        // (20 for an axe). Wall-clock time says nothing about ticks on a busy machine, and a
        // weakened hit leaves the cow alive.
        client.wait_server_ticks(TICKS_FOR_FULL_AXE_SWING).await;
        client.send(&play_in::Attack { entity_id: parent }).await;
        client
            .wait_for(|event| match event {
                Ev::EntityEvent(e)
                    if e.entity_id == parent && e.event_id == play::entity_event::DEATH =>
                {
                    Some(())
                }
                _ => None,
            })
            .await;
        client
            .wait_for(|event| match event {
                Ev::RemoveEntities(ids) if ids.contains(&parent) => Some(()),
                _ => None,
            })
            .await;
        server.stop().await;
    })
    .await
    .expect("cow spawn, baby interaction and death finish within thirty seconds");
}

#[tokio::test]
async fn native_fox_spawns_with_its_type_and_wanders() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
        let (mut client, _) = Client::enter(server.addr, "FoxKeeper").await;
        let fox = composter_data::entities::id("minecraft:fox").unwrap() as i32;
        let egg = composter_data::items::id("minecraft:fox_spawn_egg").unwrap() as i32;
        client.creative_pick(36, egg, 1).await;
        client
            .place(3, -61, 0, i32::from(play::direction::UP))
            .await;
        let spawned = client
            .wait_for(|event| match event {
                Ev::AddEntity(a) if a.entity_type == fox => Some(a.entity_id),
                _ => None,
            })
            .await;
        // `Fox.DATA_TYPE_ID`: a red fox of the flat plains.
        let type_id = composter_data::entity_data::find("minecraft:fox", "Fox", "DATA_TYPE_ID")
            .unwrap()
            .id;
        client
            .wait_for(|event| match event {
                Ev::EntityData(data)
                    if data.entity_id == spawned
                        && data
                            .items
                            .contains(&(type_id, play_out::EntityDataValue::Int(0))) =>
                {
                    Some(())
                }
                _ => None,
            })
            .await;
        // It wanders: position packets follow the spawn.
        client
            .wait_for(|event| match event {
                Ev::EntitySync(p) if p.entity_id == spawned && p.on_ground => Some(()),
                _ => None,
            })
            .await;
        server.stop().await;
    })
    .await
    .expect("fox spawn, type and movement finish within eight seconds");
}

#[tokio::test]
async fn dropped_items_spawn_and_can_be_picked_up() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut a, _) = Client::enter(server.addr, "Dropper").await;
    let (mut b, b_id) = Client::enter(server.addr, "Collector").await;

    // Collector stands at (0.5, -60, 2.5) in front of Dropper (+Z), where the thrown item lands.
    b.send(&play_in::MovePlayerPos {
        x: 0.5,
        y: -60.0,
        z: 2.5,
        on_ground: true,
        horizontal_collision: false,
    })
    .await;
    a.send(&play_in::SetCreativeModeSlot {
        slot: -1,
        item: Some(UntrustedItemStack {
            item: stone_item(),
            count: 5,
            components: vec![],
            removed: vec![],
        }),
    })
    .await;

    // Observer sees the dropped item entity spawn with its item-stack metadata.
    let item_entity_id = b
        .wait_for(|e| match e {
            Ev::AddEntity(add) if add.entity_type == play::entity_type::ITEM => Some(add.entity_id),
            _ => None,
        })
        .await;
    let saw_item_meta = b
        .wait_for(|e| match e {
            Ev::EntityData(d) if d.entity_id == item_entity_id => {
                d.items.iter().find_map(|(k, v)| {
                    if *k == play::entity_data::ITEM_STACK
                        && let play_out::EntityDataValue::ItemStack(Some(stack)) = v
                    {
                        Some((stack.item, stack.count))
                    } else {
                        None
                    }
                })
            }
            _ => None,
        })
        .await;
    assert_eq!(saw_item_meta, (stone_item(), 5));

    // Wait until the item lands, then walk Collector directly onto its landed position.
    let landed = b
        .wait_for(|e| match e {
            Ev::EntitySync(s) if s.entity_id == item_entity_id && s.on_ground => {
                Some((s.x, s.y, s.z))
            }
            _ => None,
        })
        .await;
    tokio::time::sleep(Duration::from_millis(2100)).await;
    b.send(&play_in::MovePlayerPos {
        x: landed.0,
        y: landed.1,
        z: landed.2,
        on_ground: true,
        horizontal_collision: false,
    })
    .await;
    let pickup = b
        .wait_for(|e| match e {
            Ev::TakeItem(t) if t.item_id == item_entity_id => Some(*t),
            _ => None,
        })
        .await;
    assert_eq!(pickup.player_id, b_id);
    assert_eq!(pickup.amount, 5);
    server.stop().await;
}

#[tokio::test]
async fn chest_open_click_move_and_close() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut a, _) = Client::enter(server.addr, "Builder").await;

    let chest_item = composter_data::items::id("minecraft:chest").unwrap() as i32;
    a.creative_pick(36, chest_item, 1).await;
    a.creative_pick(37, stone_item(), 12).await;
    a.send(&play_in::SetCarriedItem { slot: 0 }).await;
    let seq = a.place(2, -61, 0, i32::from(play::direction::UP)).await;
    a.until_ack(seq).await;

    // Right-click the placed chest at (2, -60, 0) to open it.
    let seq = a.place(2, -60, 0, i32::from(play::direction::UP)).await;
    let events = a.until_ack(seq).await;
    let screen = events
        .iter()
        .find_map(|e| match e {
            Ev::OpenScreen(s) => Some(s.clone()),
            _ => None,
        })
        .expect("expected OpenScreen for chest");
    assert_eq!(screen.menu_type, play::menu_type::GENERIC_9X3);
    let content = events
        .iter()
        .find_map(|e| match e {
            Ev::ContainerContent(c) if c.container_id == screen.container_id => Some(c.clone()),
            _ => None,
        })
        .expect("expected ContainerSetContent for chest");
    assert_eq!(content.items.len(), 27 + 36);

    // Shift-click hotbar slot 1 (wire slot 27 + 27 + 1 = 55) to move 12 stone into chest slot 0.
    a.send(&play_in::ContainerClick {
        container_id: screen.container_id,
        state_id: content.state_id,
        slot_num: 55,
        button_num: 0,
        mode: play::container_input::QUICK_MOVE,
        changed_slots: vec![],
        carried_item: None,
    })
    .await;
    let synced = a
        .wait_for(|e| match e {
            Ev::ContainerContent(c) if c.container_id == screen.container_id => Some(c.clone()),
            _ => None,
        })
        .await;
    assert!(
        matches!(&synced.items[0], Some(s) if s.item == stone_item() && s.count == 12),
        "stone must land in chest slot 0: {:?}",
        synced.items[0]
    );

    // Close and reopen the chest: the stone is still there.
    a.send(&play_in::ContainerClose {
        container_id: screen.container_id,
    })
    .await;
    let seq = a.place(2, -60, 0, i32::from(play::direction::UP)).await;
    let events = a.until_ack(seq).await;
    let reopened = events
        .iter()
        .find_map(|e| match e {
            Ev::ContainerContent(c) => Some(c.clone()),
            _ => None,
        })
        .expect("expected reopened ContainerSetContent");
    assert!(matches!(&reopened.items[0], Some(s) if s.item == stone_item() && s.count == 12));
    server.stop().await;
}

#[tokio::test]
async fn shulker_container_network_uses_native_menu_and_packed_item() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
        let (mut client, _) = Client::enter(server.addr, "Shulker").await;
        let id = |name| composter_data::items::id(name).unwrap() as i32;
        let shulker = id("minecraft:blue_shulker_box");
        let diamond = id("minecraft:diamond");
        client.creative_pick(36, shulker, 1).await;
        client.creative_pick(37, diamond, 4).await;
        let seq = client
            .place(2, -61, 0, i32::from(play::direction::UP))
            .await;
        client.until_ack(seq).await;
        let seq = client
            .place(2, -60, 0, i32::from(play::direction::UP))
            .await;
        let events = client.until_ack(seq).await;
        let screen = events
            .iter()
            .find_map(|event| match event {
                Ev::OpenScreen(screen) => Some(screen),
                _ => None,
            })
            .unwrap();
        assert_eq!(screen.menu_type, play::menu_type::SHULKER_BOX);
        let container_id = screen.container_id;
        let content = events
            .iter()
            .find_map(|event| match event {
                Ev::ContainerContent(content) if content.container_id == container_id => {
                    Some(content)
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(content.items.len(), 63);
        let state_id = content.state_id;
        client
            .send(&play_in::ContainerClick {
                container_id,
                state_id,
                slot_num: 55,
                button_num: 0,
                mode: play::container_input::QUICK_MOVE,
                changed_slots: vec![],
                carried_item: None,
            })
            .await;
        client
            .wait_for(|event| match event {
                Ev::ContainerContent(content)
                    if content.container_id == container_id
                        && content.items[0]
                            .as_ref()
                            .is_some_and(|stack| stack.item == diamond && stack.count == 4) =>
                {
                    Some(())
                }
                _ => None,
            })
            .await;
        client.send(&play_in::ContainerClose { container_id }).await;
        let seq = client
            .dig(play::player_action::START_DESTROY_BLOCK, 2, -60, 0)
            .await;
        let mut events = client.until_ack(seq).await;
        let packed = |event: &Ev| match event {
            Ev::EntityData(data) => data.items.iter().find_map(|(_, item)| match item {
                play_out::EntityDataValue::ItemStack(Some(stack)) if stack.item == shulker => {
                    Some(stack.clone())
                }
                _ => None,
            }),
            _ => None,
        };
        let item = if let Some(item) = events.drain(..).find_map(|event| packed(&event)) {
            item
        } else {
            client.wait_for(packed).await
        };
        assert_eq!(item.container, [Some(play::ItemStack::new(diamond, 4))]);
        server.stop().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn creative_hive_drop_carries_block_item_state_properties() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut client, _) = Client::enter(server.addr, "Keeper").await;
    let id = composter_data::items::id("minecraft:bee_nest").unwrap() as i32;
    assert!(server.core.console_command("setblock 3 -60 0 bee_nest[honey_level=4]".into()));
    client.wait_for(|event| matches!(event, Ev::Block(3, -60, 0, _)).then_some(())).await;
    client.dig(play::player_action::START_DESTROY_BLOCK, 3, -60, 0).await;
    let item = client.wait_for(|event| match event {
        Ev::EntityData(data) => data.items.iter().find_map(|(_, item)| match item {
            play_out::EntityDataValue::ItemStack(Some(stack)) if stack.item == id => Some(stack.clone()),
            _ => None,
        }),
        _ => None,
    }).await;
    assert_eq!(item.count, 1);
    assert_eq!(item.hive_honey, Some(4));
    assert!(item.bees.is_empty());
    server.stop().await;
}

#[tokio::test]
async fn furnace_smoker_network_cooks_and_shift_clicks_output() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
        let (mut client, _) = Client::enter(server.addr, "Cook").await;
        let item = |name| composter_data::items::id(name).unwrap() as i32;
        for (slot, name) in [
            (36, "minecraft:smoker"),
            (37, "minecraft:porkchop"),
            (38, "minecraft:coal"),
        ] {
            client.creative_pick(slot, item(name), 1).await;
        }
        let seq = client
            .place(2, -61, 0, i32::from(play::direction::UP))
            .await;
        client.until_ack(seq).await;
        let seq = client
            .place(2, -60, 0, i32::from(play::direction::UP))
            .await;
        let events = client.until_ack(seq).await;
        let screen = events
            .iter()
            .find_map(|e| match e {
                Ev::OpenScreen(screen) => Some(screen),
                _ => None,
            })
            .unwrap();
        assert_eq!(screen.menu_type, play::menu_type::SMOKER);
        let container_id = screen.container_id;
        let content = events
            .iter()
            .find_map(|e| match e {
                Ev::ContainerContent(content) if content.container_id == container_id => {
                    Some(content)
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(content.items.len(), 39);
        let shift = |state_id, slot_num| play_in::ContainerClick {
            container_id,
            state_id,
            slot_num,
            button_num: 0,
            mode: play::container_input::QUICK_MOVE,
            changed_slots: vec![],
            carried_item: None,
        };
        client.send(&shift(content.state_id, 31)).await;
        let input = client
            .wait_for(|e| match e {
                Ev::ContainerContent(content)
                    if content.container_id == container_id
                        && content.items[0]
                            .as_ref()
                            .is_some_and(|s| s.item == item("minecraft:porkchop")) =>
                {
                    Some(content.state_id)
                }
                _ => None,
            })
            .await;
        client.send(&shift(input, 32)).await;
        client
            .wait_for(|e| match e {
                Ev::ContainerData(data)
                    if data.container_id == container_id
                        && data.property == 3
                        && data.value == 100 =>
                {
                    Some(())
                }
                _ => None,
            })
            .await;
        let state = client
            .wait_for(|e| match e {
                Ev::ContainerSlot(slot)
                    if slot.container_id == container_id
                        && slot.slot == 2
                        && slot
                            .item
                            .as_ref()
                            .is_some_and(|s| s.item == item("minecraft:cooked_porkchop")) =>
                {
                    Some(slot.state_id)
                }
                _ => None,
            })
            .await;
        client.send(&shift(state, 2)).await;
        client
            .wait_for(|e| match e {
                Ev::ContainerContent(content)
                    if content.container_id == container_id
                        && content.items[2].is_none()
                        && content.items[3..]
                            .iter()
                            .flatten()
                            .any(|s| s.item == item("minecraft:cooked_porkchop")) =>
                {
                    Some(())
                }
                _ => None,
            })
            .await;
        server.stop().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn combat_health_death_and_respawn() {
    let server = TestServer::start().await;
    let (mut attacker, _) = Client::enter(server.addr, "Attacker").await;
    let (mut victim, victim_id) = Client::enter(server.addr, "Victim").await;

    // Move slightly apart so they are within melee reach (~2 blocks).
    victim
        .send(&play_in::MovePlayerPos {
            x: 2.0,
            y: -60.0,
            z: 0.5,
            on_ground: true,
            horizontal_collision: false,
        })
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Attack victim once -> victim receives HurtAnimation, SetHealth (< 20), and knockback Motion.
    attacker
        .send(&play_in::Attack {
            entity_id: victim_id,
        })
        .await;
    let mut saw_hurt = false;
    let mut saw_health = false;
    let mut saw_motion = false;
    while !(saw_hurt && saw_health && saw_motion) {
        match victim.next_event().await.expect("closed") {
            Ev::Hurt(h) if h.entity_id == victim_id => saw_hurt = true,
            Ev::Health(h) if h.health < 20.0 => saw_health = true,
            Ev::Motion(m) if m.entity_id == victim_id => saw_motion = true,
            _ => {}
        }
    }

    // Climb and fall 25 blocks (within per-tick movement speed limit) to die from fall damage.
    for step in 1..=7 {
        victim
            .send(&play_in::MovePlayerPos {
                x: 2.0,
                y: -60.0 + f64::from(step) * 4.0,
                z: 0.5,
                on_ground: false,
                horizontal_collision: false,
            })
            .await;
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    for step in (0..7).rev() {
        victim
            .send(&play_in::MovePlayerPos {
                x: 2.0,
                y: -60.0 + f64::from(step) * 4.0,
                z: 0.5,
                on_ground: step == 0,
                horizontal_collision: false,
            })
            .await;
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    let kill = victim
        .wait_for(|e| match e {
            Ev::Kill(k) => Some(k.clone()),
            _ => None,
        })
        .await;
    assert_eq!(kill.player_id, victim_id);
    assert!(!kill.message.plain_text().is_empty());

    victim
        .send(&play_in::ClientInformationPacket(ClientInformation {
            view_distance: VIEW as i8,
            model_customisation: 0x20,
            ..ClientInformation::default()
        }))
        .await;
    assert_eq!(victim.skin_parts(victim_id).await, 0x20);

    // Request respawn -> server sends Respawn + full health (20.0).
    victim
        .send(&play_in::ClientCommand {
            action: play::client_command::PERFORM_RESPAWN,
        })
        .await;
    let _respawn = victim
        .wait_for(|e| match e {
            Ev::Respawn(r) => Some(r.clone()),
            _ => None,
        })
        .await;
    assert_eq!(victim.skin_parts(victim_id).await, 0x20);
    let health = victim
        .wait_for(|e| match e {
            Ev::Health(h) if (h.health - 20.0).abs() < 0.01 => Some(*h),
            _ => None,
        })
        .await;
    assert_eq!(health.food, 20);
    server.stop().await;
}

#[tokio::test]
async fn sneak_sprint_and_use_item_work() {
    let server = TestServer::start().await;
    let (mut a, a_id) = Client::enter(server.addr, "Mover").await;
    let (mut b, _) = Client::enter(server.addr, "Watcher").await;

    // Sneak + sprint propagate via SetEntityData (SHARED_FLAGS + POSE).
    a.send(&play_in::PlayerInput {
        flags: play_in::PlayerInput::SHIFT,
    })
    .await;
    let saw_sneak = b
        .wait_for(|e| match e {
            Ev::EntityData(d) if d.entity_id == a_id => {
                let has_flag = d.items.iter().any(|(k, v)| {
                    *k == play::entity_data::SHARED_FLAGS
                        && matches!(v, play_out::EntityDataValue::Byte(f) if f & play::entity_data::FLAG_SNEAKING != 0)
                });
                let has_pose = d.items.iter().any(|(k, v)| {
                    *k == play::entity_data::POSE
                        && *v == play_out::EntityDataValue::Pose(play::pose::CROUCHING)
                });
                (has_flag && has_pose).then_some(())
            }
            _ => None,
        })
        .await;
    assert_eq!(saw_sneak, ());

    // UseItem acknowledges its sequence, and ReleaseItem is accepted cleanly.
    let seq = a.next_sequence();
    a.send(&play_in::UseItem {
        hand: play::hand::MAIN_HAND,
        sequence: seq,
        yaw: 0.0,
        pitch: 0.0,
    })
    .await;
    a.until_ack(seq).await;
    a.send(&play_in::PlayerAction {
        action: play::player_action::RELEASE_USE_ITEM,
        pos: composter_java_protocol::codec::BlockPos::new(0, 0, 0),
        face: 0,
        sequence: 0,
    })
    .await;
    server.stop().await;
}

fn build_velocity_payload(
    secret: &[u8],
    version: i32,
    address: &str,
    uuid: Uuid,
    name: &str,
    properties: &[GameProfileProperty],
) -> Vec<u8> {
    let mut body = Vec::new();
    body.put_varint(version);
    body.put_string(address, 256).unwrap();
    body.put_uuid(&uuid);
    body.put_string(name, 16).unwrap();
    encode_properties(properties, &mut body).unwrap();

    let mut mac = Hmac::<Sha256>::new_from_slice(secret).unwrap();
    mac.update(&body);
    let tag = mac.finalize().into_bytes();
    let mut payload = Vec::with_capacity(tag.len() + body.len());
    payload.extend_from_slice(&tag);
    payload.extend_from_slice(&body);
    payload
}

#[tokio::test]
async fn velocity_forwarding_v4_and_v1_reach_play_with_forwarded_profile() {
    let secret = b"e2e-velocity-forwarding-secret";
    let server = TestServer::start_with(|c| {
        c.velocity_secret = Some(VelocitySecret::new(secret));
    })
    .await;

    let cases = [
        (
            4,
            "203.0.113.10",
            Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888),
            "VelV4Player",
            "skin-v4-value",
            "skin-v4-sig",
            0x02,
        ),
        (
            1,
            "2001:db8::42",
            Uuid::from_u128(0xaaaa_bbbb_cccc_dddd_eeee_ffff_0000_1111),
            "VelV1Player",
            "skin-v1-value",
            "skin-v1-sig",
            0x40,
        ),
    ];

    let mut clients = Vec::new();
    for (version, forwarded_ip, forwarded_uuid, forwarded_name, tex_val, tex_sig, parts) in cases {
        let props = vec![GameProfileProperty {
            name: "textures".into(),
            value: tex_val.into(),
            signature: Some(tex_sig.into()),
        }];

        let mut c = Client::connect(server.addr).await;
        c.handshake(PROTOCOL_VERSION, Intent::Login).await;
        c.send(&LoginHello {
            name: "ClaimedName".into(),
            profile_id: Uuid::nil(),
        })
        .await;

        let query: LoginCustomQuery = c.expect().await;
        assert_eq!(query.channel.as_str(), "velocity:player_info");
        assert_eq!(query.data, vec![4]);

        let payload = build_velocity_payload(
            secret,
            version,
            forwarded_ip,
            forwarded_uuid,
            forwarded_name,
            &props,
        );
        c.send(&LoginCustomQueryAnswer {
            transaction_id: query.transaction_id,
            data: Some(payload),
        })
        .await;

        let finished = c.finish_login().await;
        assert_eq!(finished.profile_id, forwarded_uuid);
        assert_eq!(finished.name, forwarded_name);
        assert_eq!(finished.properties, props);

        let c = c.configure_with_skin_parts(parts).await;
        let (mut c, entity_id) = Client::load_world(c).await;
        assert_eq!(c.skin_parts(entity_id).await, parts);
        let own = &c.seen_profiles[&forwarded_uuid];
        assert_eq!(own.properties, props);
        assert_eq!(own.show_hat, parts & 0x40 != 0);
        clients.push((c, entity_id, forwarded_uuid, props));
    }

    let (mut second, second_id, second_uuid, second_props) = clients.pop().unwrap();
    let (mut first, first_id, first_uuid, first_props) = clients.pop().unwrap();
    assert_eq!(first.skin_parts(second_id).await, 0x40);
    assert_eq!(second.skin_parts(first_id).await, 0x02);
    assert_eq!(first.seen_profiles[&second_uuid].properties, second_props);
    assert_eq!(second.seen_profiles[&first_uuid].properties, first_props);
    assert!(first.seen_profiles[&second_uuid].show_hat);
    assert!(!second.seen_profiles[&first_uuid].show_hat);

    second
        .send(&play_in::ClientInformationPacket(ClientInformation {
            view_distance: VIEW as i8,
            model_customisation: 0x83,
            ..ClientInformation::default()
        }))
        .await;
    for client in [&mut first, &mut second] {
        client
            .wait_for(|event| match event {
                Ev::PlayerListHats(entries) if entries.as_slice() == [(second_uuid, false)] => {
                    Some(())
                }
                _ => None,
            })
            .await;
        assert_eq!(client.skin_parts(second_id).await, 0x03);
    }

    server.stop().await;
}

#[tokio::test]
async fn velocity_forwarding_rejects_direct_client_none_and_wrong_packet() {
    let server = TestServer::start_with(|c| {
        c.velocity_secret = Some(VelocitySecret::from("direct-client-test-secret"));
    })
    .await;

    // 1. Direct client replies with None (does not understand velocity:player_info).
    let mut c1 = Client::connect(server.addr).await;
    c1.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c1.send(&LoginHello {
        name: "DirectOne".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    let query: LoginCustomQuery = c1.expect().await;
    c1.send(&LoginCustomQueryAnswer {
        transaction_id: query.transaction_id,
        data: None,
    })
    .await;
    let disconnect: LoginDisconnect = c1.expect().await;
    assert_eq!(
        disconnect.reason.plain_text(),
        "This server requires you to connect with Velocity."
    );
    c1.expect_closed().await;

    // 2. Direct client sends an unexpected login packet instead of LoginCustomQueryAnswer.
    let mut c2 = Client::connect(server.addr).await;
    c2.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c2.send(&LoginHello {
        name: "DirectTwo".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    let _query: LoginCustomQuery = c2.expect().await;
    c2.send(&LoginAcknowledged).await;
    let disconnect: LoginDisconnect = c2.expect().await;
    assert_eq!(
        disconnect.reason.plain_text(),
        "This server requires you to connect with Velocity."
    );
    c2.expect_closed().await;

    server.stop().await;
}

#[tokio::test]
async fn velocity_forwarding_rejects_forged_signature() {
    let server = TestServer::start_with(|c| {
        c.velocity_secret = Some(VelocitySecret::from("real-secret"));
    })
    .await;

    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: "Forger".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    let query: LoginCustomQuery = c.expect().await;
    let forged = build_velocity_payload(
        b"wrong-secret",
        4,
        "198.51.100.1",
        Uuid::from_u128(123),
        "Forger",
        &[],
    );
    c.send(&LoginCustomQueryAnswer {
        transaction_id: query.transaction_id,
        data: Some(forged),
    })
    .await;

    let disconnect: LoginDisconnect = c.expect().await;
    let reason = disconnect.reason.plain_text();
    assert_eq!(reason, "Unable to verify Velocity forwarding data.");
    assert!(!reason.contains("real-secret"));
    c.expect_closed().await;

    server.stop().await;
}

#[tokio::test]
async fn velocity_forwarding_rejects_wrong_transaction_id() {
    let secret = b"tx-id-secret";
    let server = TestServer::start_with(|c| {
        c.velocity_secret = Some(VelocitySecret::new(secret));
    })
    .await;

    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: "WrongTx".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    let query: LoginCustomQuery = c.expect().await;
    let payload =
        build_velocity_payload(secret, 4, "192.0.2.5", Uuid::from_u128(456), "WrongTx", &[]);
    c.send(&LoginCustomQueryAnswer {
        transaction_id: query.transaction_id.wrapping_add(1),
        data: Some(payload),
    })
    .await;

    let disconnect: LoginDisconnect = c.expect().await;
    assert_eq!(
        disconnect.reason.plain_text(),
        "This server requires you to connect with Velocity."
    );
    c.expect_closed().await;

    server.stop().await;
}

#[tokio::test]
async fn velocity_forwarding_config_validation() {
    let core = Server::spawn(CoreConfig::default(), Arc::new(FlatGenerator));

    // online_mode + velocity_secret is rejected.
    let err = JavaFrontend::start(
        JavaConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            online_mode: true,
            velocity_secret: Some(VelocitySecret::from("secret")),
            ..JavaConfig::default()
        },
        core.clone(),
    )
    .await
    .err()
    .expect("must reject online_mode + velocity_secret");
    assert!(matches!(err, StartError::InvalidConfig(_)));

    // Empty velocity_secret is rejected.
    let err = JavaFrontend::start(
        JavaConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            velocity_secret: Some(VelocitySecret::new(Vec::new())),
            ..JavaConfig::default()
        },
        core.clone(),
    )
    .await
    .err()
    .expect("must reject empty velocity_secret");
    assert!(matches!(err, StartError::InvalidConfig(_)));

    // Whitespace-only velocity_secret is rejected.
    let err = JavaFrontend::start(
        JavaConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            velocity_secret: Some(VelocitySecret::from("   \t\r\n")),
            ..JavaConfig::default()
        },
        core.clone(),
    )
    .await
    .err()
    .expect("must reject whitespace-only velocity_secret");
    assert!(matches!(err, StartError::InvalidConfig(_)));

    core.shutdown();
    tokio::task::spawn_blocking(move || core.wait())
        .await
        .unwrap();
}

async fn velocity_join_play(
    addr: SocketAddr,
    secret: &[u8],
    forwarded_ip: &str,
    uuid: Uuid,
    name: &str,
) -> Client {
    let mut c = Client::connect(addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: name.into(),
        profile_id: Uuid::nil(),
    })
    .await;
    let query: LoginCustomQuery = c.expect().await;
    assert_eq!(query.channel.as_str(), "velocity:player_info");
    let payload = build_velocity_payload(secret, 4, forwarded_ip, uuid, name, &[]);
    c.send(&LoginCustomQueryAnswer {
        transaction_id: query.transaction_id,
        data: Some(payload),
    })
    .await;
    let finished = c.finish_login().await;
    assert_eq!(finished.name, name);
    let c = c.configure().await;
    let (c, _entity_id) = Client::load_world(c).await;
    c
}

#[tokio::test]
async fn velocity_forwarding_per_ip_limit_uses_forwarded_address() {
    let secret = b"per-ip-velocity-secret";
    let server = TestServer::start_with(|c| {
        c.velocity_secret = Some(VelocitySecret::new(secret));
        c.max_connections_per_ip = 2;
    })
    .await;

    // Three concurrent players from the same proxy (127.0.0.1) with distinct forwarded IPs
    // must all succeed even though max_connections_per_ip == 2.
    let _p1 = velocity_join_play(
        server.addr,
        secret,
        "203.0.113.1",
        Uuid::from_u128(1001),
        "VelIpOne",
    )
    .await;
    let _p2 = velocity_join_play(
        server.addr,
        secret,
        "203.0.113.2",
        Uuid::from_u128(1002),
        "VelIpTwo",
    )
    .await;
    let _p3 = velocity_join_play(
        server.addr,
        secret,
        "203.0.113.3",
        Uuid::from_u128(1003),
        "VelIpThree",
    )
    .await;

    // A second player from 203.0.113.1 is still within max_connections_per_ip == 2.
    let _p1_second = velocity_join_play(
        server.addr,
        secret,
        "203.0.113.1",
        Uuid::from_u128(1004),
        "VelIpOneB",
    )
    .await;

    // A third concurrent connection with forwarded IP 203.0.113.1 must be rejected.
    let mut rejected = Client::connect(server.addr).await;
    rejected.handshake(PROTOCOL_VERSION, Intent::Login).await;
    rejected
        .send(&LoginHello {
            name: "VelIpOneC".into(),
            profile_id: Uuid::nil(),
        })
        .await;
    let query: LoginCustomQuery = rejected.expect().await;
    let payload = build_velocity_payload(
        secret,
        4,
        "203.0.113.1",
        Uuid::from_u128(1005),
        "VelIpOneC",
        &[],
    );
    rejected
        .send(&LoginCustomQueryAnswer {
            transaction_id: query.transaction_id,
            data: Some(payload),
        })
        .await;
    let disconnect: LoginDisconnect = rejected.expect().await;
    assert_eq!(
        disconnect.reason.plain_text(),
        "Too many connections from your IP address."
    );
    rejected.expect_closed().await;

    server.stop().await;
}

#[tokio::test]
async fn velocity_forwarding_trusted_proxies_allowlist() {
    let secret = b"trusted-proxies-secret";

    // Untrusted peer (127.0.0.1 not in allowlist) is dropped immediately.
    let untrusted_server = TestServer::start_with(|c| {
        c.velocity_secret = Some(VelocitySecret::new(secret));
        c.trusted_proxies = vec!["198.51.100.99".parse().unwrap()];
    })
    .await;
    let mut blocked = Client::connect(untrusted_server.addr).await;
    blocked.handshake(PROTOCOL_VERSION, Intent::Login).await;
    blocked
        .send(&LoginHello {
            name: "Untrusted".into(),
            profile_id: Uuid::nil(),
        })
        .await;
    blocked.expect_closed().await;
    untrusted_server.stop().await;

    // Trusted peer (127.0.0.1 in allowlist) is accepted and reaches Play.
    let trusted_server = TestServer::start_with(|c| {
        c.velocity_secret = Some(VelocitySecret::new(secret));
        c.trusted_proxies = vec!["127.0.0.1".parse().unwrap()];
    })
    .await;
    let _player = velocity_join_play(
        trusted_server.addr,
        secret,
        "203.0.113.77",
        Uuid::from_u128(2001),
        "TrustedProxy",
    )
    .await;
    trusted_server.stop().await;
}

#[tokio::test]
async fn options_screen_requests_tag_queries_and_the_tick_manager_use_native_packets() {
    let server = TestServer::start_world(GameMode::Survival, None, |_| {}).await;
    let (mut client, _) = Client::enter(server.addr, "Admin").await;
    // Joining tells the client the tick state; a plain server is neither frozen nor slowed.
    client
        .wait_for(|e| {
            matches!(e,Ev::TickingState(s) if s.tick_rate == 20.0 && !s.frozen).then_some(())
        })
        .await;
    // Without operator rights nothing changes.
    client
        .send(&play_in::ChangeDifficulty { difficulty: 3 })
        .await;
    assert!(server.core.console_command("op Admin".into()));
    client.wait_for(|e|matches!(e,Ev::Commands(tree) if tree.nodes.iter().any(|n|matches!(n,play_out::CommandNode::Literal{name,..} if name=="fill"))).then_some(())).await;
    client
        .send(&play_in::ChangeDifficulty { difficulty: 3 })
        .await;
    client
        .wait_for(|e| matches!(e,Ev::Difficulty(d) if d.difficulty==3 && !d.locked).then_some(()))
        .await;
    client.send(&play_in::LockDifficulty { locked: true }).await;
    client
        .wait_for(|e| matches!(e,Ev::Difficulty(d) if d.difficulty==3 && d.locked).then_some(()))
        .await;
    // A locked difficulty ignores further requests, so the next packet is the tick state.
    client
        .send(&play_in::ChangeDifficulty { difficulty: 0 })
        .await;
    client
        .send(&play_in::ChatCommand {
            command: "tick freeze".into(),
        })
        .await;
    client
        .wait_for(|e| match e {
            Ev::Difficulty(d) => panic!("a locked difficulty changed to {}", d.difficulty),
            Ev::TickingState(s) => s.frozen.then_some(()),
            _ => None,
        })
        .await;
    client
        .send(&play_in::ChatCommand {
            command: "tick step 3".into(),
        })
        .await;
    client
        .wait_for(|e| matches!(e,Ev::TickingStep(s) if s.steps == 3).then_some(()))
        .await;
    client
        .send(&play_in::BlockEntityTagQuery {
            transaction_id: 11,
            pos: composter_java_protocol::codec::BlockPos::new(3, -60, 0),
        })
        .await;
    client
        .send(&play_in::ChatCommand {
            command: "setblock 3 -60 0 minecraft:chest".into(),
        })
        .await;
    client
        .send(&play_in::BlockEntityTagQuery {
            transaction_id: 12,
            pos: composter_java_protocol::codec::BlockPos::new(3, -60, 0),
        })
        .await;
    client
        .wait_for(|e| {
            matches!(e,Ev::TagQuery(q) if q.transaction_id == 12 && q.tag.is_some()).then_some(())
        })
        .await;
    // Only 0 is a valid acknowledgement: this server never sends signed chat.
    client.send(&play_in::ChatAck { offset: 4 }).await;
    let reason = client
        .wait_for(|e| {
            if let Ev::Disconnect(r) = e {
                Some(r.clone())
            } else {
                None
            }
        })
        .await;
    assert!(reason.contains("validation"), "{reason}");
    server.stop().await;
}

#[tokio::test]
async fn operator_shortcut_pick_block_and_world_commands_use_native_packets() {
    let server = TestServer::start_world(GameMode::Survival, None, |_| {}).await;
    let (mut client, _) = Client::enter(server.addr, "Picker").await;
    assert!(server.core.console_command("op Picker".into()));
    client.wait_for(|e|matches!(e,Ev::Commands(tree) if tree.nodes.iter().any(|n|matches!(n,play_out::CommandNode::Literal{name,..} if name=="fill"))).then_some(())).await;
    client
        .send(&play_in::ChangeGameMode {
            mode: play::GameMode::Creative,
        })
        .await;
    client
        .wait_for(|e| matches!(e,Ev::Abilities(a) if a.instabuild).then_some(()))
        .await;
    client
        .send(&play_in::ChatCommand {
            command: "setblock 3 -60 0 minecraft:stone".into(),
        })
        .await;
    client
        .wait_for(|e| matches!(e,Ev::Block(3,-60,0,state) if *state==stone_state()).then_some(()))
        .await;
    client
        .send(&play_in::PickItemFromBlock {
            pos: composter_java_protocol::codec::BlockPos::new(3, -60, 0),
            include_data: false,
        })
        .await;
    client
        .wait_for(|e| {
            matches!(e,Ev::Slot(0,Some(s)) if s.item==stone_item() && s.count==1).then_some(())
        })
        .await;
    client
        .send(&play_in::ChatCommand {
            command: "difficulty hard".into(),
        })
        .await;
    client
        .wait_for(|e| matches!(e,Ev::Difficulty(d) if d.difficulty==3).then_some(()))
        .await;
    client
        .send(&play_in::ChatCommand {
            command: "setworldspawn 1 65 2 90 -20".into(),
        })
        .await;
    client
        .wait_for(|e| {
            matches!(e,Ev::Spawn(s) if s.pos.x==1 && s.pos.z==2 && s.yaw==90. && s.pitch == -20.)
                .then_some(())
        })
        .await;
    server.stop().await;
}

#[path = "support/spawn_dimension.rs"]
mod spawn_dimension;

#[tokio::test]
async fn changing_dimension_sends_a_respawn_and_the_chunks_of_the_new_dimension() {
    let server = TestServer::start_world(GameMode::Survival, None, |_| {}).await;
    let (mut client, _) = Client::enter(server.addr, "Voyager").await;
    assert!(
        server
            .core
            .console_command("execute in the_nether run tp Voyager 12 40 12".to_owned())
    );
    let respawn = client
        .wait_for(|event| match event {
            Ev::Respawn(r) => Some(r.clone()),
            _ => None,
        })
        .await;
    assert_eq!(respawn.spawn.dimension, Identifier::minecraft("the_nether"));
    // Portals and commands keep the player's attributes and entity data.
    assert_eq!(respawn.data_to_keep, play::respawn_flags::KEEP_ALL_DATA);
    assert_ne!(
        respawn.spawn.dimension_type, 0,
        "the nether has its own dimension type"
    );
    // The chunks that follow are the nether's: bedrock at y = 0, air above the floor.
    client
        .wait_for(|event| match event {
            Ev::Chunk(0, 0) => Some(()),
            _ => None,
        })
        .await;
    let sections = client.sections.get(&(0, 0)).expect("chunk (0, 0)").clone();
    let bedrock = composter_world::BlockState::BEDROCK.0;
    // `block_in_sections` assumes a world that starts at y = -64.
    assert_eq!(block_in_sections(&sections, 1, -64, 1), bedrock);
    assert_ne!(block_in_sections(&sections, 1, 20 - 64, 1), 0);
    assert_eq!(block_in_sections(&sections, 1, 100 - 64, 1), 0);
    // And back.
    assert!(
        server
            .core
            .console_command("execute in overworld run tp Voyager 1 -60 1".to_owned())
    );
    let back = client
        .wait_for(|event| match event {
            Ev::Respawn(r) => Some(r.clone()),
            _ => None,
        })
        .await;
    assert_eq!(back.spawn.dimension, Identifier::minecraft("overworld"));
    server.stop().await;
}

#[tokio::test]
async fn a_created_world_is_a_level_of_its_own_with_the_type_of_its_environment() {
    let server = TestServer::start_world(GameMode::Survival, None, |_| {}).await;
    let (mut client, _) = Client::enter(server.addr, "Explorer").await;
    let dim = server
        .core
        .create_world(composter_core::worlds::WorldSpec::named(
            "e2e_caves",
            composter_world::Dimension::Nether,
            5,
        ))
        .expect("world created");
    assert_eq!(dim.key(), "minecraft:e2e_caves");
    assert!(
        server
            .core
            .console_command("execute in minecraft:e2e_caves run tp Explorer 12 40 12".to_owned())
    );
    let respawn = client
        .wait_for(|event| match event {
            Ev::Respawn(r) => Some(r.clone()),
            _ => None,
        })
        .await;
    // The level is the world's own; its dimension type is the Nether's (like CraftBukkit).
    assert_eq!(respawn.spawn.dimension, Identifier::minecraft("e2e_caves"));
    assert_eq!(
        Some(respawn.spawn.dimension_type),
        composter_java_protocol::generated::registries::entry_id(
            "minecraft:dimension_type",
            "minecraft:the_nether"
        )
    );
    // Its chunks have the Nether's height: bedrock at the bottom of the 256 blocks.
    client
        .wait_for(|event| match event {
            Ev::Chunk(0, 0) => Some(()),
            _ => None,
        })
        .await;
    let sections = client.sections.get(&(0, 0)).expect("chunk (0, 0)").clone();
    assert_eq!(
        block_in_sections(&sections, 1, -64, 1),
        composter_world::BlockState::BEDROCK.0
    );
    server.stop().await;
}

#[tokio::test]
async fn a_placed_sign_opens_its_editor_and_the_submitted_text_reaches_everybody() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut a, _) = Client::enter(server.addr, "Alice").await;
    let (mut b, _) = Client::enter(server.addr, "Bob").await;

    let sign = composter_data::items::id("minecraft:oak_sign").unwrap() as i32;
    a.creative_pick(36, sign, 1).await;
    a.send(&play_in::SetCarriedItem { slot: 0 }).await;
    let seq = a.place(3, -61, 0, i32::from(play::direction::UP)).await;
    let events = a.until_ack(seq).await;
    let front = events.iter().find_map(|e| match e {
        Ev::OpenSign(3, -60, 0, front) => Some(*front),
        _ => None,
    });
    assert_eq!(
        front,
        Some(true),
        "the editor opens on the front: {events:?}"
    );

    a.send(&play_in::SignUpdate {
        pos: composter_java_protocol::codec::BlockPos::new(3, -60, 0),
        is_front_text: true,
        lines: ["hello".into(), String::new(), "world".into(), String::new()],
    })
    .await;
    for who in [&mut a, &mut b] {
        let tag = who
            .wait_for(|e| match e {
                Ev::EntityTag(3, -60, 0, tag) if tag.contains("hello") => Some(tag.clone()),
                _ => None,
            })
            .await;
        assert!(tag.contains("world"), "{tag}");
    }
    server.stop().await;
}

#[tokio::test]
async fn skeleton_shows_its_bow_draws_it_and_shoots_a_survival_player_over_java() {
    tokio::time::timeout(Duration::from_secs(25), async {
        let server = TestServer::start_world(GameMode::Survival, None, |_| {}).await;
        let (mut client, own_id) = Client::enter(server.addr, "Target").await;
        assert!(server.core.console_command("op Target".into()));
        client
            .wait_for(|e| matches!(e, Ev::Commands(tree) if tree.nodes.iter().any(|n| matches!(n, play_out::CommandNode::Literal { name, .. } if name == "summon"))).then_some(()))
            .await;
        for command in [
            "difficulty hard",
            "time set midnight",
            "summon minecraft:skeleton 8.5 -60 0.5",
        ] {
            client
                .send(&play_in::ChatCommand {
                    command: command.into(),
                })
                .await;
        }
        let skeleton_type = composter_data::entities::id("minecraft:skeleton").unwrap() as i32;
        let arrow_type = composter_data::entities::id("minecraft:arrow").unwrap() as i32;
        let bow = composter_data::items::id("minecraft:bow").unwrap() as i32;
        let skeleton = client
            .wait_for(|event| match event {
                Ev::AddEntity(a) if a.entity_type == skeleton_type => Some(a.entity_id),
                _ => None,
            })
            .await;
        // The bow in its main hand.
        client
            .wait_for(|event| match event {
                Ev::Equipment(e)
                    if e.entity_id == skeleton
                        && e.slots.iter().any(|(slot, item)| {
                            *slot == play::equipment_slot::MAINHAND
                                && item.as_ref().is_some_and(|i| i.item == bow)
                        }) =>
                {
                    Some(())
                }
                _ => None,
            })
            .await;
        // The draw is announced as "using item" and later cleared again.
        client
            .wait_for(|event| match event {
                Ev::EntityData(d)
                    if d.entity_id == skeleton
                        && d.items.contains(&(
                            play::entity_data::LIVING_FLAGS,
                            play_out::EntityDataValue::Byte(play::entity_data::LIVING_FLAG_USING),
                        )) =>
                {
                    Some(())
                }
                _ => None,
            })
            .await;
        let arrow = client
            .wait_for(|event| match event {
                Ev::AddEntity(a) if a.entity_type == arrow_type && a.data == skeleton => {
                    Some(a.clone())
                }
                _ => None,
            })
            .await;
        assert!(arrow.dx.abs() + arrow.dz.abs() > 0.5, "the arrow flies");
        client
            .wait_for(|event| match event {
                Ev::EntityData(d)
                    if d.entity_id == skeleton
                        && d.items.contains(&(
                            play::entity_data::LIVING_FLAGS,
                            play_out::EntityDataValue::Byte(0),
                        )) =>
                {
                    Some(())
                }
                _ => None,
            })
            .await;
        let _ = own_id;
        // Sooner or later an arrow lands on the player.
        client
            .wait_for(|event| match event {
                Ev::Health(h) if h.health < 20.0 => Some(()),
                _ => None,
            })
            .await;
        server.stop().await;
    })
    .await
    .expect("the skeleton equips, draws, shoots and hurts the player");
}

#[tokio::test]
async fn an_item_frame_is_hung_and_filled_over_tcp() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut client, _) = Client::enter(server.addr, "Alice").await;
    let frame_item = composter_data::items::id("minecraft:item_frame").unwrap() as i32;

    // Stone on the grass, then the frame item on the east face of that stone.
    client.creative_pick(36, stone_item(), 64).await;
    client.creative_pick(37, frame_item, 1).await;
    client.send(&play_in::SetCarriedItem { slot: 0 }).await;
    let seq = client
        .place(3, -61, 0, i32::from(play::direction::UP))
        .await;
    client.until_ack(seq).await;
    client.send(&play_in::SetCarriedItem { slot: 1 }).await;
    client
        .place(3, -60, 0, i32::from(play::direction::EAST))
        .await;

    let frame_type = composter_data::entities::id("minecraft:item_frame").unwrap() as i32;
    let spawn = client
        .wait_for(|e| match e {
            Ev::AddEntity(add) if add.entity_type == frame_type => Some(add.clone()),
            _ => None,
        })
        .await;
    assert_eq!(spawn.data, 5, "faces east (3D data value)");
    assert_eq!(
        (spawn.x, spawn.y, spawn.z),
        (4.0, -60.0, 0.0),
        "the block cell"
    );
    let data = client
        .wait_for(|e| match e {
            Ev::EntityData(d) if d.entity_id == spawn.entity_id => Some(d.clone()),
            _ => None,
        })
        .await;
    assert!(
        data.items
            .iter()
            .any(|(i, v)| *i == 8 && matches!(v, play_out::EntityDataValue::Direction(5)))
    );
    assert!(
        data.items
            .iter()
            .any(|(i, v)| { *i == 9 && matches!(v, play_out::EntityDataValue::ItemStack(None)) })
    );

    // Putting stone in: the frame is told about the item.
    client.send(&play_in::SetCarriedItem { slot: 0 }).await;
    client
        .send(&play_in::Interact {
            entity_id: spawn.entity_id,
            hand: play::hand::MAIN_HAND,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            secondary: false,
        })
        .await;
    let filled = client
        .wait_for(|e| match e {
            Ev::EntityData(d) if d.entity_id == spawn.entity_id => Some(d.clone()),
            _ => None,
        })
        .await;
    assert!(filled.items.iter().any(|(i, v)| {
        *i == 9
            && matches!(v, play_out::EntityDataValue::ItemStack(Some(s)) if s.item == stone_item())
    }));
    server.stop().await;
}

#[tokio::test]
async fn a_beacon_opens_its_window_and_a_book_edit_reaches_the_client_as_components() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut a, _) = Client::enter(server.addr, "Alice").await;

    let beacon = composter_data::items::id("minecraft:beacon").unwrap() as i32;
    a.creative_pick(36, beacon, 1).await;
    a.send(&play_in::SetCarriedItem { slot: 0 }).await;
    let seq = a.place(3, -61, 0, i32::from(play::direction::UP)).await;
    a.until_ack(seq).await;
    // Right-clicking the placed beacon opens the beacon window.
    let seq = a.place(3, -60, 0, i32::from(play::direction::UP)).await;
    let events = a.until_ack(seq).await;
    let screen = events
        .iter()
        .find_map(|e| match e {
            Ev::OpenScreen(s) => Some(s.clone()),
            _ => None,
        })
        .expect("expected OpenScreen for the beacon");
    assert_eq!(screen.menu_type, play::menu_type::BEACON);
    // Choosing effects without payment or levels is refused, not a protocol error.
    a.send(&play_in::SetBeacon {
        primary: Some(0),
        secondary: None,
    })
    .await;

    // A writable book: the edit packet stores the pages and the client gets them back.
    let book = composter_data::items::id("minecraft:writable_book").unwrap() as i32;
    a.send(&play_in::ContainerClose {
        container_id: screen.container_id,
    })
    .await;
    a.creative_pick(37, book, 1).await;
    a.send(&play_in::EditBook {
        slot: 1,
        pages: vec!["hello".into(), "world".into()],
        title: None,
    })
    .await;
    let pages = a
        .wait_for(|e| match e {
            Ev::Slot(1, Some(s)) => s.writable_book.clone(),
            _ => None,
        })
        .await;
    assert_eq!(pages, vec!["hello".to_owned(), "world".to_owned()]);
    // Signing turns it into a written book with the player as author.
    a.send(&play_in::EditBook {
        slot: 1,
        pages: vec!["hello".into()],
        title: Some("Title".into()),
    })
    .await;
    let signed = a
        .wait_for(|e| match e {
            Ev::Slot(1, Some(s)) => s.written_book.clone(),
            _ => None,
        })
        .await;
    assert_eq!(signed.title, "Title");
    assert_eq!(signed.author, "Alice");
    server.stop().await;
}

/// What [`ConnectionPlugin`] saw.
#[derive(Default)]
struct ConnectionSeen {
    pings: Vec<(String, String)>,
    occurrences: Vec<(String, Vec<String>, Vec<f64>)>,
}

struct ConnectionPlugin(Arc<std::sync::Mutex<ConnectionSeen>>);

struct ConnectionProbeHooks(Arc<std::sync::Mutex<ConnectionSeen>>);

impl composter_core::extension::ConnectionHooks for ConnectionProbeHooks {
    fn async_pre_login(
        &self,
        attempt: &composter_core::extension::LoginAttempt,
    ) -> composter_core::extension::PreLoginDecision {
        if attempt.name == "mallory" {
            return composter_core::extension::PreLoginDecision {
                result: composter_core::extension::PreLoginResult::KickBanned,
                message: "banned by the hook".into(),
            };
        }
        Default::default()
    }

    fn server_list_ping(&self, ping: &mut composter_core::extension::ServerListPing) {
        self.0
            .lock()
            .unwrap()
            .pings
            .push((ping.hostname.clone(), ping.address.to_string()));
        ping.motd = "\u{a7}aHook MOTD".into();
        ping.max_players = 99;
        ping.online_players = 5;
        ping.players = vec![(Uuid::from_u128(77), "Sampled".into())];
    }
}

impl composter_core::extension::Extension for ConnectionPlugin {
    fn connection_hooks(&self) -> Option<Arc<dyn composter_core::extension::ConnectionHooks>> {
        Some(Arc::new(ConnectionProbeHooks(Arc::clone(&self.0))))
    }

    fn on_event(
        &mut self,
        _: &mut dyn composter_core::extension::CoreApi,
        event: &mut composter_core::extension::Event,
    ) {
        if let composter_core::extension::Event::Occurrence {
            kind, strs, nums, ..
        } = event
        {
            self.0.lock().unwrap().occurrences.push((
                (*kind).to_owned(),
                strs.clone(),
                nums.clone(),
            ));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn connection_hooks_and_client_reports_reach_the_extension() {
    let seen = Arc::new(std::sync::Mutex::new(ConnectionSeen::default()));
    let core = Server::builder(CoreConfig {
        max_players: 4,
        max_view_distance: VIEW,
        ..CoreConfig::default()
    })
    .generator(Arc::new(FlatGenerator))
    .extension(Box::new(ConnectionPlugin(Arc::clone(&seen))))
    .spawn();
    let frontend = JavaFrontend::start(
        JavaConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            setup_timeout: Duration::from_secs(10),
            ..JavaConfig::default()
        },
        core.clone(),
    )
    .await
    .expect("frontend starts");
    let addr = frontend.local_addr();

    // The server list: the hook sets the motd (legacy colours), the maximum, the count and the sample.
    let mut c = Client::connect(addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Status).await;
    c.send(&StatusRequest).await;
    let response: StatusResponse = c.expect().await;
    let json: serde_json::Value = serde_json::from_str(&response.json).unwrap();
    assert_eq!(json["players"]["max"], 99);
    assert_eq!(json["players"]["online"], 5);
    assert_eq!(json["players"]["sample"][0]["name"], "Sampled");
    assert_eq!(
        Component::from_json(&json["description"]).plain_text(),
        "Hook MOTD"
    );
    assert_eq!(
        seen.lock().unwrap().pings,
        vec![("localhost".to_owned(), "127.0.0.1".to_owned())]
    );

    // A refusal of the async pre-login hook reaches the client as its disconnect message.
    let mut refused = Client::join(addr, "mallory").await;
    let ev = refused.next_event().await.expect("a disconnect");
    let Ev::Disconnect(reason) = ev else {
        panic!("expected a disconnect, got {ev:?}")
    };
    assert!(reason.contains("banned by the hook"), "{reason}");

    // The language of the configuration state is the start value; a different one later is a change.
    let mut alice = Client::join(addr, "Alice").await;
    alice
        .wait_for(|e| matches!(e, Ev::Game(_)).then_some(()))
        .await;
    alice
        .send(&play_in::ClientInformationPacket(ClientInformation {
            language: "de_de".into(),
            view_distance: 2,
            ..ClientInformation::default()
        }))
        .await;
    let pack = Uuid::from_u128(0x5eed);
    alice
        .send(&play_in::ResourcePackResponse {
            id: pack,
            action: 3,
        })
        .await;
    let alice_id = composter_java::offline_uuid("Alice").to_string();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let found = {
            let seen = seen.lock().unwrap();
            let locale = seen.occurrences.iter().any(|(kind, strs, _)| {
                kind == "locale_change" && *strs == vec![alice_id.clone(), "de_de".to_owned()]
            });
            let pack_event = seen.occurrences.iter().any(|(kind, strs, nums)| {
                kind == "resource_pack_status"
                    && *strs == vec![alice_id.clone(), pack.to_string()]
                    && *nums == vec![3.0]
            });
            let initial_leaked = seen
                .occurrences
                .iter()
                .any(|(kind, strs, _)| kind == "locale_change" && strs[1] == "en_us");
            assert!(
                !initial_leaked,
                "the configuration language is not a change"
            );
            locale && pack_event
        };
        if found {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "events did not arrive"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    core.shutdown();
}

/// Plugin that answers every plugin message with the bytes reversed, and reports the brand.
struct EchoPlugin;

impl composter_core::extension::Extension for EchoPlugin {
    fn on_event(
        &mut self,
        api: &mut dyn composter_core::extension::CoreApi,
        event: &mut composter_core::extension::Event,
    ) {
        if let composter_core::extension::Event::PluginMessage {
            player,
            channel,
            data,
        } = event
        {
            let mut reversed = data.clone();
            reversed.reverse();
            if let Some(brand) = api.client_brand(*player) {
                reversed.extend_from_slice(brand.as_bytes());
            }
            api.send_plugin_message(*player, channel, &reversed);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plugin_messages_use_the_registered_channels_and_the_brand() {
    let core = Server::builder(CoreConfig {
        max_players: 4,
        max_view_distance: VIEW,
        ..CoreConfig::default()
    })
    .generator(Arc::new(FlatGenerator))
    .extension(Box::new(EchoPlugin))
    .spawn();
    let frontend = JavaFrontend::start(
        JavaConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            setup_timeout: Duration::from_secs(10),
            ..JavaConfig::default()
        },
        core.clone(),
    )
    .await
    .expect("frontend starts");
    let addr = frontend.local_addr();

    // Configuration state: the brand and a channel registration are kept for the player.
    let mut c = Client::connect(addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: "Plugin".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    c.finish_login().await;
    let mut c = c.configure().await;
    let (mut c, _) = {
        let events = c.read_chunks(CHUNKS).await;
        let p = events
            .iter()
            .find_map(|e| match e {
                Ev::Position(p) => Some(*p),
                _ => None,
            })
            .expect("teleport");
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
        (c, ())
    };

    let channel = Identifier::parse("mcs:echo").unwrap();
    c.send(&play_in::CustomPayload {
        channel: channel.clone(),
        data: b"abc".to_vec(),
    })
    .await;
    let answer = c
        .wait_for(|e| match e {
            Ev::Payload(p) if p.channel == channel => Some(p.clone()),
            _ => None,
        })
        .await;
    assert_eq!(
        answer.data, b"cbatest-brand",
        "reversed, then the config-state brand"
    );

    // An unregistered channel is never answered.
    c.send(&play_in::CustomPayload {
        channel: Identifier::parse("mcs:other").unwrap(),
        data: b"x".to_vec(),
    })
    .await;
    c.send(&play_in::CustomPayload {
        channel: Identifier::parse("minecraft:unregister").unwrap(),
        data: b"mcs:echo".to_vec(),
    })
    .await;
    c.send(&play_in::CustomPayload {
        channel: channel.clone(),
        data: b"zzz".to_vec(),
    })
    .await;
    c.send(&play_in::Chat {
        message: "sync".into(),
        timestamp: 0,
        salt: 0,
        signature: None,
        last_seen_offset: 0,
        last_seen_acknowledged: [0; 3],
        last_seen_checksum: 0,
    })
    .await;
    loop {
        match c.next_event().await.expect("connection stays open") {
            Ev::Payload(p) => panic!("unexpected payload {p:?}"),
            Ev::Chat(text) if text.contains("sync") => break,
            _ => {}
        }
    }
    frontend.shutdown().await;
    core.shutdown();
    tokio::task::spawn_blocking(move || core.wait())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transfers_are_refused_unless_accepted() {
    let server = TestServer::start().await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Transfer).await;
    let refusal: LoginDisconnect = c.expect().await;
    assert_eq!(
        refusal.reason.plain_text(),
        "Server is not accepting transfers"
    );
    server.stop().await;

    let server = TestServer::start_with(|c| c.accept_transfers = true).await;
    let mut c = Client::connect(server.addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Transfer).await;
    c.send(&LoginHello {
        name: "Moved".into(),
        profile_id: Uuid::nil(),
    })
    .await;
    // A transferred client is asked for the cookie the other server stored.
    let request: composter_java_protocol::packets::login::CookieRequest = c.expect().await;
    assert_eq!(request.key.as_str(), "mcs:transfer");
    c.send(&composter_java_protocol::packets::login::CookieResponse {
        key: request.key,
        payload: Some(b"mcs:26.3".to_vec()),
    })
    .await;
    let finished = c.finish_login().await;
    assert_eq!(finished.name, "Moved");
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn observers_get_relative_moves_rotations_and_teleports_like_server_entity() {
    let server = TestServer::start().await;
    let (mut a, _) = Client::enter(server.addr, "Watcher").await;
    let (mut b, bob_id) = Client::enter(server.addr, "Walker").await;
    a.wait_for(|e| match e {
        Ev::AddEntity(add) if add.entity_id == bob_id => Some(()),
        _ => None,
    })
    .await;
    let step = |x: f64, y: f64, yaw: f32| play_in::MovePlayerPosRot {
        x,
        y,
        z: 2.5,
        yaw,
        pitch: 0.0,
        on_ground: true,
        horizontal_collision: false,
    };
    let (x0, y0) = (4.5, -60.0);
    // Each step is awaited, so the core reports them in separate ticks.
    for (x, yaw) in [(x0, 0.0), (x0 + 0.25, 0.0), (x0 + 0.25, 90.0), (x0 + 0.5, 90.0)] {
        b.send(&step(x, y0, yaw)).await;
        a.wait_for(|e| match e {
            Ev::EntitySync(s) if s.entity_id == bob_id && s.x == x && s.yaw == yaw => Some(()),
            _ => None,
        })
        .await;
    }
    // Far away: more than a delta of shorts can say, so an absolute teleport.
    assert!(server.core.console_command("tp Walker 40.5 -60 2.5".into()));
    let last = a
        .wait_for(|e| match e {
            Ev::EntitySync(s) if s.entity_id == bob_id && s.x == 40.5 => Some(*s),
            _ => None,
        })
        .await;
    assert_eq!(last.x, 40.5);
    let kinds: Vec<&str> = a
        .move_log
        .iter()
        .filter(|(id, _)| *id == bob_id)
        .map(|(_, kind)| *kind)
        .collect();
    assert!(kinds.contains(&"pos") || kinds.contains(&"pos_rot"), "{kinds:?}");
    assert!(kinds.contains(&"rot"), "{kinds:?}");
    assert_eq!(kinds.last(), Some(&"teleport"), "{kinds:?}");
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn several_block_changes_of_a_section_leave_as_one_section_update() {
    let server = TestServer::start().await;
    let (mut c, _) = Client::enter(server.addr, "Builder").await;
    let stone = composter_data::blocks::default_state("minecraft:stone").unwrap().0 as i32;
    assert!(server.core.console_command("fill 2 -50 2 3 -50 3 minecraft:stone".into()));
    let mut seen = std::collections::BTreeSet::new();
    while seen.len() < 4 {
        let (x, y, z, state) = c
            .wait_for(|e| match e {
                Ev::Block(x, y, z, state) => Some((*x, *y, *z, *state)),
                _ => None,
            })
            .await;
        assert_eq!((y, state), (-50, stone));
        seen.insert((x, z));
    }
    assert_eq!(seen.len(), 4);
    assert!(c.sections_updates >= 1, "four changes of one section arrive as one packet");
    // A single change stays a plain block update.
    let before = c.sections_updates;
    assert!(server.core.console_command("setblock 5 -50 5 minecraft:stone".into()));
    c.wait_for(|e| match e {
        Ev::Block(5, -50, 5, _) => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(c.sections_updates, before);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fillbiome_sends_only_the_biomes_of_the_chunks_the_client_has() {
    let server = TestServer::start().await;
    let (mut c, _) = Client::enter(server.addr, "Painter").await;
    assert!(server.core.console_command("fillbiome 0 -60 0 3 -50 3 minecraft:desert".into()));
    c.wait_for(|e| match e {
        Ev::Other(id) if *id == pb::CHUNKS_BIOMES => Some(()),
        Ev::Chunk(0, 0) => panic!("the whole chunk was sent again"),
        _ => None,
    })
    .await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn minecarts_move_by_track_steps_when_the_improvements_are_on() {
    let server = TestServer::start_world(GameMode::Survival, None, |c| c.minecart_improvements = true).await;
    let (mut c, _) = Client::enter(server.addr, "Rider").await;
    assert!(c.features.contains(&Identifier::minecraft("minecart_improvements")));
    assert!(server.core.console_command("op Rider".into()));
    c.wait_for(|e| matches!(e, Ev::Commands(tree) if tree.nodes.iter().any(|n| matches!(n, play_out::CommandNode::Literal { name, .. } if name == "summon"))).then_some(()))
        .await;
    c.send(&play_in::ChatCommand {
        command: "summon minecraft:minecart 8.5 -58 0.5".into(),
    })
    .await;
    // The cart falls; every change of its position is a track step.
    c.wait_for(|e| match e {
        Ev::Other(id) if *id == pb::MOVE_MINECART_ALONG_TRACK => Some(()),
        _ => None,
    })
    .await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_loading_screen_end_is_followed_by_a_ping_the_client_answers() {
    let server = TestServer::start().await;
    let (mut c, _) = Client::enter(server.addr, "Pinged").await;
    c.send(&play_in::PlayerLoaded).await;
    let id = c
        .wait_for(|e| match e {
            Ev::Ping(id) => Some(*id),
            _ => None,
        })
        .await;
    c.send(&play_in::Pong { id }).await;
    // The connection stays healthy afterwards.
    c.send(&play_in::PingRequest { time: 5 }).await;
    let time = c
        .wait_for(|e| match e {
            Ev::PongResponse(time) => Some(*time),
            _ => None,
        })
        .await;
    assert_eq!(time, 5);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chat_goes_out_as_unsigned_player_chat_and_disguised_chat_when_enabled() {
    use composter_java_protocol::packets::play::clientbound::FilterMask;
    let server = TestServer::start_core(
        GameMode::Survival,
        None,
        |c| c.java_chat_packets = true,
        |_| {},
    )
    .await;
    let (mut c, _) = Client::enter(server.addr, "Talker").await;
    c.send(&play_in::Chat {
        message: "hello all".into(),
        timestamp: 0,
        salt: 0,
        signature: None,
        last_seen_offset: 0,
        last_seen_acknowledged: [0; 3],
        last_seen_checksum: 0,
    })
    .await;
    let chat = loop {
        let (id, body) = c.frame().await.expect("closed");
        if id == pb::PLAYER_CHAT {
            break play_out::PlayerChat::from_body(&body).unwrap();
        }
    };
    assert_eq!(chat.content, "hello all");
    assert_eq!(chat.signature, None);
    assert_eq!(chat.sender, composter_java::offline_uuid("Talker"));
    assert_eq!(chat.filter_mask, FilterMask::PassThrough);
    assert_eq!(chat.chat_type.chat_type, 0);
    assert_eq!(chat.chat_type.name.plain_text(), "Talker");

    assert!(server.core.console_command("say loud".into()));
    let said = loop {
        let (id, body) = c.frame().await.expect("closed");
        if id == pb::DISGUISED_CHAT {
            break play_out::DisguisedChat::from_body(&body).unwrap();
        }
    };
    assert_eq!(said.message.plain_text(), "loud");
    assert_eq!(said.chat_type.chat_type, 4);
    assert_eq!(said.chat_type.name.plain_text(), "Server");

    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn recipe_book_shows_a_ghost_only_until_the_ingredients_are_available() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut c, _) = Client::enter(server.addr, "Ghost").await;
    let (id, displays) = {
        let (_, entries) = composter_data::recipe_book::displays("minecraft:stick")
            .map(|d| ((), d))
            .unwrap();
        let (id, entry) = entries.into_iter().next().unwrap();
        (id, entry.into_owned())
    };
    let expected = composter_java_protocol::recipe_display::display_of_entry(&displays).unwrap();
    assert!(server.core.console_command("recipe give Ghost stick".into()));
    c.wait_for(|event| match event {
        Ev::Recipes(pb::RECIPE_BOOK_ADD, body)
            if body.len() > 2 && body[1..body.len() - 2] == displays => Some(()),
        _ => None,
    }).await;
    c.send(&play_in::PlaceRecipe {
        container_id: 0,
        recipe: id as i32,
        use_max_items: false,
    })
    .await;
    let (frame_id, body) = loop {
        let (frame_id, body) = c.frame().await.expect("closed");
        if frame_id == pb::PLACE_GHOST_RECIPE {
            break (frame_id, body);
        }
    };
    let ghost = play_out::PlaceGhostRecipe::from_body(&body).unwrap();
    assert_eq!(frame_id, pb::PLACE_GHOST_RECIPE);
    assert_eq!(ghost.container_id, 0);
    assert_eq!(ghost.display, expected);

    // The same recipe now has ingredients. An obsolete window id is ignored,
    // then shift-click fills the two input cells without taking the result.
    let planks = composter_data::items::id("minecraft:oak_planks").unwrap() as i32;
    let stick = composter_data::items::id("minecraft:stick").unwrap() as i32;
    c.creative_pick(36, planks, 8).await;
    for container_id in [37, 0] {
        c.send(&play_in::PlaceRecipe {
            container_id,
            recipe: id as i32,
            use_max_items: container_id == 0,
        }).await;
    }
    timeout(Duration::from_secs(8), async {
        let mut observed = [false; 3];
        while !observed.iter().all(|v| *v) {
            let (packet, body) = c.frame().await.expect("closed during recipe placement");
            assert_ne!(packet, pb::PLACE_GHOST_RECIPE, "ingredients were available");
            if packet == pb::CONTAINER_SET_SLOT {
                let slot = play_out::ContainerSetSlot::from_body(&body).unwrap();
                assert_eq!(slot.container_id, 0);
                let index = match slot.slot {
                    0 => 0,
                    1 => 1,
                    3 => 2,
                    _ => continue,
                };
                let stack = slot.item.expect("filled recipe slot");
                assert_eq!(stack.item, if index == 0 { stick } else { planks });
                assert_eq!(stack.count, 4);
                observed[index] = true;
            }
        }
    }).await.expect("missing recipe grid packets");
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reload_sends_the_tags_and_a_client_can_be_reconfigured_and_rejoin() {
    let server = TestServer::start().await;
    let (mut c, _) = Client::enter(server.addr, "Cycler").await;
    assert!(server.core.console_command("reload".into()));
    c.wait_for(|e| matches!(e, Ev::Other(id) if *id == pb::UPDATE_TAGS).then_some(()))
        .await;

    assert!(server.core.console_command("reconfigure Cycler".into()));
    c.wait_for(|e| matches!(e, Ev::Other(id) if *id == pb::START_CONFIGURATION).then_some(()))
        .await;
    c.send(&play_in::ConfigurationAcknowledged).await;
    // The configuration state again: chat reset, then the usual packets up to the finish.
    let mut seen = Vec::new();
    loop {
        let (id, body) = c.frame().await.expect("the server closed during reconfiguration");
        seen.push(id);
        if id == cfg::SELECT_KNOWN_PACKS {
            let packs = configuration::clientbound::SelectKnownPacks::from_body(&body).unwrap();
            c.send(&configuration::serverbound::SelectKnownPacks { packs: packs.packs })
                .await;
        }
        if id == cfg::FINISH_CONFIGURATION {
            break;
        }
    }
    assert!(seen.contains(&cfg::RESET_CHAT), "the chat is reset: {seen:?}");
    assert!(seen.contains(&cfg::UPDATE_TAGS));
    c.send(&configuration::serverbound::FinishConfiguration).await;
    // The player is back in the world.
    let (_, entity_id) = Client::load_world(c).await;
    assert!(entity_id > 0);
    server.stop().await;
}

/// Login up to the configuration state, then the first packets of the server's configuration.
async fn into_configuration(addr: SocketAddr, name: &str) -> Client {
    let mut c = Client::connect(addr).await;
    c.handshake(PROTOCOL_VERSION, Intent::Login).await;
    c.send(&LoginHello {
        name: name.into(),
        profile_id: Uuid::nil(),
    })
    .await;
    c.finish_login().await;
    c
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn configuration_tasks_links_code_of_conduct_pack_and_dialog_run_before_joining() {
    use configuration::{clientbound as out, serverbound as inb};
    let server = TestServer::start_with(|c| {
        c.server_links = vec![
            composter_java::ServerLinkConfig {
                kind: Some(6),
                label: String::new(),
                url: "https://example.com".into(),
            },
            composter_java::ServerLinkConfig {
                kind: None,
                label: "Rules".into(),
                url: "https://example.com/rules".into(),
            },
        ];
        c.report_details = vec![("Server brand".into(), "mcs".into())];
        c.configuration_ping = true;
        c.code_of_conduct = Some("be kind".into());
        c.resource_pack = Some(composter_java::ResourcePackConfig {
            id: Uuid::from_u128(0xabc123),
            url: "https://example.com/pack.zip".into(),
            hash: "0123456789abcdef0123456789abcdef01234567".into(),
            required: true,
            prompt: Some("please".into()),
        });
        c.welcome_dialog = Some(
            r#"{"type":"minecraft:notice","title":"Welcome","action":{"label":"OK","action":{"type":"minecraft:custom","id":"mcs:ok"}}}"#.into(),
        );
    })
    .await;
    let mut c = into_configuration(server.addr, "Tasked").await;
    let (id, _) = c.frame().await.unwrap();
    assert_eq!(id, cfg::CUSTOM_PAYLOAD);
    let details: out::CustomReportDetails = c.expect().await;
    assert_eq!(details.0.details, vec![("Server brand".to_owned(), "mcs".to_owned())]);
    let links: out::ServerLinks = c.expect().await;
    assert_eq!(links.0.links.len(), 2);
    assert_eq!(links.0.links[0].known_type, Some(6));
    assert!(links.0.links[1].label.is_some());
    let _: out::UpdateEnabledFeatures = c.expect().await;
    let packs: out::SelectKnownPacks = c.expect().await;
    let ping: out::Ping = c.expect().await;
    c.send(&inb::Pong(play_in::Pong { id: ping.0.id })).await;
    c.send(&inb::SelectKnownPacks { packs: packs.packs }).await;
    for _ in registry_data_packets() {
        let _: out::RegistryData = c.expect().await;
    }
    let (id, _) = c.frame().await.unwrap();
    assert_eq!(id, cfg::UPDATE_TAGS);
    // The code of conduct comes first and holds back everything after it.
    let conduct: out::CodeOfConduct = c.expect().await;
    assert_eq!(conduct.text, "be kind");
    c.send(&inb::AcceptCodeOfConduct).await;
    let push: out::ResourcePackPush = c.expect().await;
    assert!(push.0.required);
    assert_eq!(push.0.url, "https://example.com/pack.zip");
    // Accepted and downloaded do not end the step; loaded does.
    for action in [3, 4, 0] {
        c.send(&inb::ResourcePackResponse(play_in::ResourcePackResponse {
            id: push.0.id,
            action,
        }))
        .await;
    }
    let dialog: out::ShowDialog = c.expect().await;
    assert!(dialog.0.inline.is_some());
    c.send(&inb::CustomClickAction(play_in::CustomClickAction {
        id: Identifier::parse("mcs:ok").unwrap(),
        payload: None,
    }))
    .await;
    let _: out::ClearDialog = c.expect().await;
    let _: out::FinishConfiguration = c.expect().await;
    c.send(&inb::FinishConfiguration).await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_required_pack_that_is_declined_disconnects_in_configuration() {
    use configuration::{clientbound as out, serverbound as inb};
    let server = TestServer::start_with(|c| {
        c.resource_pack = Some(composter_java::ResourcePackConfig {
            id: Uuid::from_u128(0xabc123),
            url: "https://example.com/pack.zip".into(),
            hash: String::new(),
            required: true,
            prompt: None,
        });
    })
    .await;
    let mut c = into_configuration(server.addr, "Decliner").await;
    let (id, _) = c.frame().await.unwrap();
    assert_eq!(id, cfg::CUSTOM_PAYLOAD);
    let _: out::UpdateEnabledFeatures = c.expect().await;
    let packs: out::SelectKnownPacks = c.expect().await;
    c.send(&inb::SelectKnownPacks { packs: packs.packs }).await;
    for _ in registry_data_packets() {
        let _: out::RegistryData = c.expect().await;
    }
    let (id, _) = c.frame().await.unwrap();
    assert_eq!(id, cfg::UPDATE_TAGS);
    let push: out::ResourcePackPush = c.expect().await;
    c.send(&inb::ResourcePackResponse(play_in::ResourcePackResponse {
        id: push.0.id,
        action: 1,
    }))
    .await;
    let bye: out::Disconnect = c.expect().await;
    assert!(bye.reason.plain_text().contains("resource pack"));
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clients_are_transferred_with_a_cookie_when_a_target_is_set() {
    use configuration::{clientbound as out, serverbound as inb};
    let server = TestServer::start_with(|c| {
        c.transfer_target = Some(("other.example.com".into(), 25570));
    })
    .await;
    let mut c = into_configuration(server.addr, "Mover").await;
    let (id, _) = c.frame().await.unwrap();
    assert_eq!(id, cfg::CUSTOM_PAYLOAD);
    let _: out::UpdateEnabledFeatures = c.expect().await;
    let packs: out::SelectKnownPacks = c.expect().await;
    c.send(&inb::SelectKnownPacks { packs: packs.packs }).await;
    for _ in registry_data_packets() {
        let _: out::RegistryData = c.expect().await;
    }
    let (id, _) = c.frame().await.unwrap();
    assert_eq!(id, cfg::UPDATE_TAGS);
    let cookie: out::StoreCookie = c.expect().await;
    assert_eq!(cookie.key.as_str(), "mcs:transfer");
    let transfer: out::Transfer = c.expect().await;
    assert_eq!(transfer.0.host, "other.example.com");
    assert_eq!(transfer.0.port, 25570);
    c.expect_closed().await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn elytra_gliding_is_tracked_and_shown_to_others() {
    let server = TestServer::start().await;
    let (mut a, alice_id) = Client::enter(server.addr, "Glider").await;
    let (mut b, _) = Client::enter(server.addr, "Watcher").await;
    let elytra = composter_data::items::id("minecraft:elytra").unwrap() as i32;
    assert!(server.core.console_command("give Glider elytra 1".into()));
    a.wait_for(|e| match e {
        Ev::Slot(_, Some(s)) if s.item == elytra => Some(()),
        _ => None,
    })
    .await;
    // Using the elytra puts it on.
    let sequence = a.next_sequence();
    a.send(&play_in::UseItem {
        hand: play::hand::MAIN_HAND,
        sequence,
        yaw: 0.0,
        pitch: 0.0,
    })
    .await;
    a.until_ack(sequence).await;
    // A glide cannot start on the ground; in the air it starts.
    let start = play_in::PlayerCommand {
        entity_id: alice_id,
        action: play::player_command::START_FALL_FLYING,
        data: 0,
    };
    a.send(&start).await;
    a.send(&play_in::MovePlayerPos {
        x: 0.5,
        y: -59.0,
        z: 0.5,
        on_ground: false,
        horizontal_collision: false,
    })
    .await;
    a.send(&start).await;
    let flags = b
        .wait_for(|e| match e {
            Ev::EntityData(d) if d.entity_id == alice_id => {
                let shared = d.items.iter().find_map(|(id, v)| match v {
                    play_out::EntityDataValue::Byte(f)
                        if *id == play::entity_data::SHARED_FLAGS =>
                    {
                        Some(*f)
                    }
                    _ => None,
                });
                shared.filter(|f| f & play::entity_data::FLAG_FALL_FLYING != 0)
            }
            _ => None,
        })
        .await;
    assert_ne!(flags & play::entity_data::FLAG_FALL_FLYING, 0);
    server.stop().await;
}

#[tokio::test]
async fn swimming_is_a_shared_flag_and_pose_only_in_water() {
    let server = TestServer::start().await;
    let (mut a, id) = Client::enter(server.addr, "Minnow").await;
    let (mut b, _) = Client::enter(server.addr, "Riverbank").await;
    assert!(server.core.console_command("setblock 0 -60 0 water".into()));
    assert!(server.core.console_command("setblock 0 -59 0 water".into()));
    for (action, pose, want) in [
        (play::player_command::START_SPRINTING, play::pose::SWIMMING, true),
        (play::player_command::STOP_SPRINTING, play::pose::STANDING, false),
    ] {
        a.send(&play_in::PlayerCommand {
            entity_id: id,
            action,
            data: 0,
        })
        .await;
        b.wait_for(|e| {
            let Ev::EntityData(data) = e else { return None };
            if data.entity_id != id {
                return None;
            }
            let flags = data.items.iter().find_map(|(k, v)| match v {
                play_out::EntityDataValue::Byte(f) if *k == play::entity_data::SHARED_FLAGS => Some(*f),
                _ => None,
            })?;
            let posture = data.items.iter().any(|(k, v)| {
                *k == play::entity_data::POSE && *v == play_out::EntityDataValue::Pose(pose)
            });
            (posture && (flags & play::entity_data::FLAG_SWIMMING != 0) == want
                && (flags & play::entity_data::FLAG_SPRINTING != 0) == want).then_some(())
        }).await;
    }
    server.stop().await;
}

// ---- configuration tasks, rate limit and secure chat ----

impl Client {
    /// Handshake, login and configuration up to the tags; the server's tasks come next.
    async fn configure_until_tasks(addr: SocketAddr, name: &str) -> Self {
        let mut c = Self::connect(addr).await;
        c.handshake(PROTOCOL_VERSION, Intent::Login).await;
        c.send(&LoginHello {
            name: name.into(),
            profile_id: Uuid::nil(),
        })
        .await;
        c.finish_login().await;
        let _ = c.frame().await.unwrap();
        let _: configuration::clientbound::UpdateEnabledFeatures = c.expect().await;
        let packs: configuration::clientbound::SelectKnownPacks = c.expect().await;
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
        c
    }
}

fn test_pack(required: bool) -> composter_core::ServerResourcePack {
    composter_core::ServerResourcePack {
        id: Uuid::from_u128(0xabcdef),
        url: "https://example.invalid/pack.zip".into(),
        hash: "0123456789abcdef0123456789abcdef01234567".into(),
        required,
        prompt: Some("Use the pack".into()),
    }
}

#[tokio::test]
async fn the_server_resource_pack_is_pushed_in_the_configuration_state() {
    let server = TestServer::start_with(|c| c.resource_pack = Some(test_pack(false))).await;
    let mut c = Client::configure_until_tasks(server.addr, "Packed").await;
    let configuration::clientbound::ResourcePackPush(push) = c.expect().await;
    assert_eq!(push.id, Uuid::from_u128(0xabcdef));
    assert_eq!(push.url, "https://example.invalid/pack.zip");
    assert!(!push.required && push.prompt.is_some());
    // Accepted and downloaded do not finish the task; loaded does.
    for action in [3, 4] {
        c.send(&configuration::serverbound::ResourcePackResponse(play_in::ResourcePackResponse { id: push.id, action }))
            .await;
    }
    c.send(&configuration::serverbound::ResourcePackResponse(play_in::ResourcePackResponse { id: push.id, action: 0 }))
        .await;
    let _: configuration::clientbound::FinishConfiguration = c.expect().await;
    c.send(&configuration::serverbound::FinishConfiguration).await;
    c.wait_for(|e| matches!(e, Ev::Game(_)).then_some(())).await;
    server.stop().await;
}

#[tokio::test]
async fn a_response_for_an_unrelated_pack_does_not_finish_configuration() {
    let server = TestServer::start_with(|c| c.resource_pack = Some(test_pack(true))).await;
    let mut c = Client::configure_until_tasks(server.addr, "OtherPack").await;
    let configuration::clientbound::ResourcePackPush(push) = c.expect().await;
    assert_ne!(push.id, Uuid::nil());
    c.send(&configuration::serverbound::ResourcePackResponse(
        play_in::ResourcePackResponse { id: Uuid::nil(), action: 0 },
    )).await;
    c.send(&configuration::serverbound::FinishConfiguration).await;
    c.expect_closed().await;
    server.stop().await;
}

#[tokio::test]
async fn declining_a_required_pack_in_configuration_disconnects() {
    let server = TestServer::start_with(|c| c.resource_pack = Some(test_pack(true))).await;
    let mut c = Client::configure_until_tasks(server.addr, "Refuser").await;
    let configuration::clientbound::ResourcePackPush(push) = c.expect().await;
    assert!(push.required);
    c.send(&configuration::serverbound::ResourcePackResponse(play_in::ResourcePackResponse { id: push.id, action: 1 }))
        .await;
    let (id, _) = c.frame().await.unwrap();
    assert_eq!(id, cfg::DISCONNECT);
    c.expect_closed().await;
    server.stop().await;
}

#[tokio::test]
async fn an_optional_pack_declined_still_lets_the_player_in() {
    let server = TestServer::start_with(|c| c.resource_pack = Some(test_pack(false))).await;
    let mut c = Client::configure_until_tasks(server.addr, "Decliner").await;
    let configuration::clientbound::ResourcePackPush(push) = c.expect().await;
    c.send(&configuration::serverbound::ResourcePackResponse(play_in::ResourcePackResponse { id: push.id, action: 1 }))
        .await;
    let _: configuration::clientbound::FinishConfiguration = c.expect().await;
    server.stop().await;
}

#[tokio::test]
async fn the_code_of_conduct_has_to_be_accepted_before_the_join() {
    let server =
        TestServer::start_with(|c| c.code_of_conduct = Some("Be kind.".to_string())).await;
    let mut c = Client::configure_until_tasks(server.addr, "Polite").await;
    let conduct: configuration::clientbound::CodeOfConduct = c.expect().await;
    assert_eq!(conduct.text, "Be kind.");
    c.send(&configuration::serverbound::AcceptCodeOfConduct).await;
    let _: configuration::clientbound::FinishConfiguration = c.expect().await;
    c.send(&configuration::serverbound::FinishConfiguration).await;
    c.wait_for(|e| matches!(e, Ev::Game(_)).then_some(())).await;
    server.stop().await;
}

#[tokio::test]
async fn finishing_configuration_before_the_tasks_is_a_protocol_error() {
    let server =
        TestServer::start_with(|c| c.code_of_conduct = Some("Be kind.".to_string())).await;
    let mut c = Client::configure_until_tasks(server.addr, "Rude").await;
    let _: configuration::clientbound::CodeOfConduct = c.expect().await;
    c.send(&configuration::serverbound::FinishConfiguration).await;
    c.expect_closed().await;
    server.stop().await;
}

#[tokio::test]
async fn a_client_over_the_packet_rate_limit_is_kicked() {
    let server = TestServer::start_with(|c| c.rate_limit = 200).await;
    let mut c = Client::join(server.addr, "Spammer").await;
    c.auto_ack = false;
    c.wait_for(|e| matches!(e, Ev::Game(_)).then_some(())).await;
    wait_for_players(&server, 1).await;
    let mut out = BytesMut::new();
    for _ in 0..1000 {
        write_packet(&play_in::PlayerLoaded, &mut c.encoder, &mut out).unwrap();
    }
    let _ = c.stream.write_all(&out).await;
    wait_for_players(&server, 0).await;
    server.stop().await;
}

#[tokio::test]
async fn status_reports_whether_chat_is_enforced() {
    for enforce in [false, true] {
        let server = TestServer::start_with(|c| c.enforce_secure_profile = enforce).await;
        let mut c = Client::connect(server.addr).await;
        c.handshake(PROTOCOL_VERSION, Intent::Status).await;
        c.send(&StatusRequest).await;
        let response: StatusResponse = c.expect().await;
        let json: serde_json::Value = serde_json::from_str(&response.json).unwrap();
        assert_eq!(json["enforcesSecureChat"], enforce);
        server.stop().await;
    }
}

#[tokio::test]
async fn java_client_joins_after_server_pauses_when_empty() {
    let server = TestServer::start_core(
        GameMode::Survival,
        None,
        |c| c.pause_when_empty_seconds = 1,
        |_| {},
    )
    .await;
    // Wait long enough for the tick thread to pass the 20-tick empty threshold and pause.
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let (c, _entity_id) = tokio::time::timeout(
        Duration::from_secs(5),
        Client::enter(server.addr, "Resumer"),
    )
    .await
    .expect("Java client should not hang on Joining world after empty-server pause");
    wait_for_players(&server, 1).await;
    drop(c);
    server.stop().await;
}

#[path = "support/container_oracle.rs"]
mod container_oracle;

#[path = "support/chat_relay.rs"]
mod chat_relay;

#[path = "support/secure_chat.rs"]
mod secure_chat;

//! A minimal Bedrock client for tests and bots: offline login without encryption, online login
//! with encryption against keys the test controls ([`TestAuthority`]), typed packet access and a
//! decoder for chunk payloads. It is deliberately independent of the server code in
//! this crate (the chunk decoder follows the read path of dragonfly's `chunk/decode.go`).

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use composter_bedrock_protocol::auth::{ClientKey, MULTIPLAYER_AUDIENCE, TrustAnchors};
use composter_bedrock_protocol::batch::{BatchCodec, Compression, decode_plain, encode_plain};
use composter_bedrock_protocol::codec::{Reader, Vec3};
use composter_bedrock_protocol::encryption::client_handshake;
use composter_bedrock_protocol::forge::{RsaSigner, SigningIdentity, frame_login, unsigned_jwt};
use composter_bedrock_protocol::login::build_unsigned_request;
use composter_bedrock_protocol::packets::{
    ClientCacheStatus, ClientToServerHandshake, LevelChunk, Login, PackResponse, PlayStatus,
    PlayerAuthInput, RequestChunkRadius, RequestNetworkSettings, ResourcePackClientResponse,
    SetLocalPlayerAsInitialised, StartGame, play_status,
};
use composter_bedrock_protocol::{Packet, ProtocolError, ProtocolVersion};
use composter_raknet::client::{self, ClientConfig as RakClientConfig};
use composter_raknet::{RakConnection, RakError, Reliability};
use uuid::Uuid;

use crate::online::{AuthTrust, StaticKeySource};

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("raknet: {0}")]
    Rak(#[from] RakError),
    #[error("protocol: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("timed out")]
    Timeout,
    #[error("connection closed")]
    Closed,
    #[error("the server refused the protocol with PlayStatus {0}")]
    Refused(i32),
    #[error("unexpected packet: {0}")]
    Unexpected(String),
    /// The server sent a `Disconnect` while the client was logging in.
    #[error("disconnected: {0}")]
    Disconnected(String),
}

#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Protocol number announced to the server.
    pub protocol: u32,
    /// Display name of the login.
    pub name: String,
    /// Optional humanoid skin sent with the test login.
    pub skin: Option<composter_core::session::Skin>,
    /// Deadline of every wait.
    pub timeout: Duration,
    /// `MaxViewDistance` of the client data.
    pub max_view_distance: u32,
    /// Negotiate the optional chunk blob cache during login.
    pub client_cache: bool,
    /// Log in as a signed-in player (and expect the encryption handshake) instead of offline.
    pub online: Option<OnlineLogin>,
}

impl ClientConfig {
    pub fn new(protocol: u32, name: &str) -> Self {
        Self {
            protocol,
            skin: None,
            name: name.to_owned(),
            timeout: Duration::from_secs(15),
            max_view_distance: 8,
            client_cache: false,
            online: None,
        }
    }

    /// A client that logs in with `login` (see [`TestAuthority::login`]).
    pub fn online(protocol: u32, name: &str, login: OnlineLogin) -> Self {
        Self {
            online: Some(login),
            ..Self::new(protocol, name)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Online logins
// ---------------------------------------------------------------------------------------------

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// What a signed-in client sends in its `Login` besides the client data.
#[derive(Clone)]
pub struct OnlineLogin {
    /// `AuthenticationType` of the request (0 signed in, 2 self-signed).
    pub authentication_type: i64,
    /// The legacy certificate chain (empty when the client sends none).
    pub chain: Vec<String>,
    /// The multiplayer token (empty when the client sends none).
    pub token: String,
    /// Signs the client data JWT (the real client's key unless a test swaps it).
    pub data_signer: Arc<SigningIdentity>,
    /// The key the server encrypts to (the one the token or chain names).
    pub key: Arc<SigningIdentity>,
}

/// What is wrong with a login a [`TestAuthority`] mints. `None` is a correct login with both a
/// token and a chain, like a real client sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Defect {
    None,
    /// Correct, but only the token is sent.
    TokenOnly,
    /// Correct, but only the legacy chain is sent.
    ChainOnly,
    ExpiredToken,
    FutureToken,
    WrongIssuer,
    WrongAudience,
    /// Signed by another RSA key than the one the server trusts under that `kid`.
    TokenSignedByOtherKey,
    /// A `kid` the key source does not have.
    UnknownKeyId,
    /// `alg: none`.
    TokenAlgNone,
    /// `alg: HS256`.
    TokenAlgHs256,
    /// What a new client without an account sends: a token it signed itself (ES384).
    SelfSignedToken,
    /// What an old client without an account sends: a single self-signed chain token.
    SelfSignedChain,
    /// A token for an account without an XUID.
    TokenWithoutXuid,
    /// A chain (and no token) rooted in a key the server does not trust.
    ChainForeignRoot,
    /// A chain (and no token) whose tokens have expired.
    ChainExpired,
    /// The client data is signed by a key other than the authenticated one.
    ClientDataOtherKey,
}

impl std::fmt::Debug for OnlineLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OnlineLogin")
            .field("authentication_type", &self.authentication_type)
            .finish_non_exhaustive()
    }
}

/// A stand-in for Mojang and the Minecraft authorization service: its root key signs chains and
/// its RSA key signs tokens. The server under test trusts it through [`Self::trust`].
pub struct TestAuthority {
    root: SigningIdentity,
    middle: SigningIdentity,
    service: RsaSigner,
}

impl Default for TestAuthority {
    fn default() -> Self {
        Self::new()
    }
}

impl TestAuthority {
    /// The `kid` the service signs tokens with.
    pub const KEY_ID: &'static str = "test-key-1";
    /// The `iss` of its tokens.
    pub const ISSUER: &'static str = "https://auth.test.invalid/";

    pub fn new() -> Self {
        Self {
            root: SigningIdentity::generate(),
            middle: SigningIdentity::generate(),
            service: RsaSigner::test_key_a(),
        }
    }

    /// What to hand to `BedrockFrontend::bind_with_trust`.
    pub fn trust(&self) -> AuthTrust {
        AuthTrust::new(
            TrustAnchors::new(vec![self.root.public_key()]),
            Arc::new(StaticKeySource::new().with_key(
                Self::KEY_ID,
                self.service.verifying_key(),
                Self::ISSUER,
            )),
        )
    }

    /// A login of the account `xuid` / `gamertag`, with `defect` applied.
    pub fn login(&self, xuid: u64, gamertag: &str, defect: Defect) -> OnlineLogin {
        let client = Arc::new(SigningIdentity::generate());
        let now = unix_now();
        let (mut nbf, mut exp) = (now - 100, now + 3600);
        match defect {
            Defect::ExpiredToken => (nbf, exp) = (now - 7200, now - 3600),
            Defect::FutureToken => (nbf, exp) = (now + 3600, now + 7200),
            _ => {}
        }
        let mut claims = serde_json::json!({
            "iss": match defect {
                Defect::WrongIssuer => "https://evil.test.invalid/",
                _ => Self::ISSUER,
            },
            "aud": match defect {
                Defect::WrongAudience => "api://something-else",
                _ => MULTIPLAYER_AUDIENCE,
            },
            "nbf": nbf,
            "exp": exp,
            "xid": xuid.to_string(),
            "xname": gamertag,
            "mid": "TESTPLAYFAB",
            "tid": "20CA2",
            "cpk": client.public_key().to_base64_der(),
        });
        if defect == Defect::TokenWithoutXuid {
            claims.as_object_mut().map(|c| c.remove("xid"));
        }
        let kid = match defect {
            Defect::UnknownKeyId => "no-such-key",
            _ => Self::KEY_ID,
        };
        let rs256 = serde_json::json!({ "alg": "RS256", "kid": kid });
        let token = match defect {
            Defect::TokenSignedByOtherKey => RsaSigner::test_key_b().sign_jwt(&rs256, &claims),
            Defect::TokenAlgNone => unsigned_jwt(
                &serde_json::json!({ "alg": "none", "kid": kid }),
                &claims,
                b"x",
            ),
            Defect::TokenAlgHs256 => unsigned_jwt(
                &serde_json::json!({ "alg": "HS256", "kid": kid }),
                &claims,
                b"x",
            ),
            Defect::SelfSignedToken => client.sign_self_jwt(&claims),
            Defect::ChainOnly
            | Defect::SelfSignedChain
            | Defect::ChainForeignRoot
            | Defect::ChainExpired => String::new(),
            _ => self.service.sign_jwt(&rs256, &claims),
        };

        // The legacy chain, as the real client assembles it: its own token pointing at Mojang's
        // root, then Mojang's two tokens.
        let foreign;
        let root: &SigningIdentity = if defect == Defect::ChainForeignRoot {
            foreign = SigningIdentity::generate();
            &foreign
        } else {
            &self.root
        };
        let window = if defect == Defect::ChainExpired {
            (now - 7200, now - 3600)
        } else {
            (nbf, exp)
        };
        let chain = if defect == Defect::SelfSignedChain {
            vec![client.sign_self_jwt(&serde_json::json!({
                "nbf": nbf, "exp": exp,
                "identityPublicKey": client.public_key().to_base64_der(),
                "extraData": { "displayName": gamertag, "identity": Uuid::from_u128(77).to_string(), "XUID": "" },
            }))]
        } else if defect == Defect::TokenOnly || defect == Defect::SelfSignedToken {
            Vec::new()
        } else {
            let first = client.sign_self_jwt(&serde_json::json!({
                "nbf": window.0, "exp": window.1,
                "identityPublicKey": root.public_key().to_base64_der(),
            }));
            let second = root.sign_self_jwt(&serde_json::json!({
                "iss": "Mojang", "nbf": window.0, "exp": window.1,
                "identityPublicKey": self.middle.public_key().to_base64_der(),
            }));
            let third = self.middle.sign_self_jwt(&serde_json::json!({
                "iss": "Mojang", "nbf": window.0, "exp": window.1,
                "identityPublicKey": client.public_key().to_base64_der(),
                "extraData": {
                    "XUID": if defect == Defect::TokenWithoutXuid { String::new() } else { xuid.to_string() },
                    "displayName": gamertag,
                    "identity": Uuid::from_u128(u128::from(xuid)).to_string(),
                    "titleId": "896928775",
                },
            }));
            vec![first, second, third]
        };
        let data_signer = if defect == Defect::ClientDataOtherKey {
            Arc::new(SigningIdentity::generate())
        } else {
            Arc::clone(&client)
        };
        OnlineLogin {
            authentication_type: match defect {
                Defect::SelfSignedToken | Defect::SelfSignedChain => 2,
                _ => 0,
            },
            chain,
            token,
            data_signer,
            key: client,
        }
    }

    /// The public key trusted as the chain root (for assertions).
    pub fn root_key(&self) -> ClientKey {
        self.root.public_key()
    }
}

/// What arrived between the view distance request and the end of the spawn.
#[derive(Debug, Default)]
pub struct Spawned {
    pub chunks: Vec<LevelChunk>,
    /// Every other packet, in order.
    pub other: Vec<Packet>,
}

pub struct BedrockClient {
    rak: RakConnection,
    codec: BatchCodec,
    version: ProtocolVersion,
    inbox: VecDeque<Vec<u8>>,
    timeout: Duration,
    /// Set by [`Self::negotiate`]; lets [`Self::plain_frame`] build frames like an unencrypted peer.
    compression: Option<(Compression, u16)>,
    pub start_game: Option<StartGame>,
    /// Definitions received after StartGame and before ItemRegistry.
    pub actor_definitions: Vec<composter_nbt::Compound>,
}

fn client_data(config: &ClientConfig, server: SocketAddr) -> serde_json::Value {
    let default = vec![0x7fu8; 64 * 64 * 4];
    let (w, h, rgba, slim) = config
        .skin
        .as_ref()
        .map_or((64, 64, default.as_slice(), false), |s| {
            (s.width, s.height, s.rgba.as_slice(), s.slim)
        });
    let geometry = if slim {
        "geometry.humanoid.customSlim"
    } else {
        "geometry.humanoid.custom"
    };
    serde_json::json!({
        "DeviceOS": 7,
        "DeviceModel": "test",
        "DeviceId": "00000000-0000-0000-0000-000000000001",
        "GameVersion": ProtocolVersion::from_number(config.protocol).map_or("", |v| v.game_version()),
        "LanguageCode": "en_US",
        "ServerAddress": server.to_string(),
        "ClientRandomId": 1234567,
        "MaxViewDistance": config.max_view_distance,
        "SkinId": format!("test-skin-{}", config.name),
        "SkinImageWidth": w,
        "SkinImageHeight": h,
        "SkinData": STANDARD.encode(rgba),
        "SkinResourcePatch": STANDARD.encode(serde_json::json!({"geometry":{"default":geometry}}).to_string()),
        "SkinGeometryData": "",
        "CapeId": "",
        "CapeImageWidth": 0,
        "CapeImageHeight": 0,
        "CapeData": "",
        "ArmSize": if slim {"slim"} else {"wide"},
        "SkinColor": "#0",
    })
}

impl BedrockClient {
    pub async fn connect_rak(server: SocketAddr) -> Result<RakConnection, ClientError> {
        Ok(client::connect(server, RakClientConfig::default()).await?)
    }

    /// Wraps an established RakNet connection, for tests that send hand-made packets.
    pub fn from_rak(rak: RakConnection, version: ProtocolVersion, timeout: Duration) -> Self {
        Self {
            rak,
            codec: BatchCodec::new(),
            version,
            inbox: VecDeque::new(),
            timeout,
            compression: None,
            start_game: None,
            actor_definitions: Vec::new(),
        }
    }

    pub fn rak(&self) -> &RakConnection {
        &self.rak
    }

    pub fn version(&self) -> ProtocolVersion {
        self.version
    }

    /// Connects and logs in up to and including `StartGame` and `ItemRegistry`. The caller
    /// continues with [`Self::spawn`].
    pub async fn connect(server: SocketAddr, config: &ClientConfig) -> Result<Self, ClientError> {
        let rak = Self::connect_rak(server).await?;
        let version = ProtocolVersion::from_number(config.protocol)
            .ok_or_else(|| ClientError::Unexpected("unsupported test protocol".into()))?;
        let mut c = Self::from_rak(rak, version, config.timeout);
        c.negotiate(config).await?;
        c.login_with(config, server).await?;
        Ok(c)
    }

    /// `RequestNetworkSettings` and `NetworkSettings`; compression is on afterwards.
    pub async fn negotiate(&mut self, config: &ClientConfig) -> Result<(), ClientError> {
        self.send(RequestNetworkSettings {
            client_protocol: config.protocol as i32,
        })
        .await?;
        let Packet::NetworkSettings(settings) = self.recv().await? else {
            return Err(ClientError::Unexpected("expected NetworkSettings".into()));
        };
        let algorithm = settings
            .compression()
            .ok_or_else(|| ClientError::Unexpected("unknown compression".into()))?;
        self.codec
            .enable_compression(algorithm, settings.compression_threshold);
        self.compression = Some((algorithm, settings.compression_threshold));
        Ok(())
    }

    /// Sends the `Login` and, for an online login, completes the encryption handshake (a
    /// `Disconnect` instead is [`ClientError::Disconnected`]). Stops before `PlayStatus`.
    pub async fn start_login(
        &mut self,
        config: &ClientConfig,
        server: SocketAddr,
    ) -> Result<(), ClientError> {
        self.send_login(config, server).await?;
        if let Some(online) = &config.online {
            self.complete_encryption(online).await?;
        }
        Ok(())
    }

    /// Only the `Login` packet of [`Self::start_login`].
    pub async fn send_login(
        &mut self,
        config: &ClientConfig,
        server: SocketAddr,
    ) -> Result<(), ClientError> {
        let login = Self::login_packet(config, server);
        self.send(login).await
    }

    /// The `Login` packet of `config`.
    pub fn login_packet(config: &ClientConfig, server: SocketAddr) -> Login {
        let request = match &config.online {
            None => build_unsigned_request(
                &config.name,
                Uuid::from_u128(0x1234_5678),
                "",
                &client_data(config, server),
            ),
            Some(online) => {
                let data = online
                    .data_signer
                    .sign_self_jwt(&client_data(config, server));
                frame_login(
                    online.authentication_type,
                    &online.chain,
                    &online.token,
                    &data,
                )
            }
        };
        Login {
            client_protocol: config.protocol as i32,
            connection_request: request,
        }
    }

    /// Waits for the `ServerToClientHandshake`, switches encryption on and answers it.
    pub async fn complete_encryption(&mut self, online: &OnlineLogin) -> Result<(), ClientError> {
        match self.recv().await? {
            Packet::ServerToClientHandshake(handshake) => {
                let cipher = client_handshake(&handshake.jwt, &online.key)?;
                self.codec.set_cipher(Box::new(cipher));
                self.send(ClientToServerHandshake).await
            }
            Packet::Disconnect(d) => Err(ClientError::Disconnected(d.message)),
            other => Err(ClientError::Unexpected(format!(
                "expected the encryption handshake, got {other:?}"
            ))),
        }
    }

    /// Login, resource pack handshake and the packets up to `ItemRegistry`.
    pub async fn login_with(
        &mut self,
        config: &ClientConfig,
        server: SocketAddr,
    ) -> Result<(), ClientError> {
        self.start_login(config, server).await?;
        let _: () = self
            .recv_until(|p| match p {
                Packet::PlayStatus(PlayStatus {
                    status: play_status::LOGIN_SUCCESS,
                }) => Some(()),
                _ => None,
            })
            .await?;
        self.recv_until(|p| matches!(p, Packet::ResourcePacksInfo(_)).then_some(()))
            .await?;
        self.send(ClientCacheStatus { enabled: config.client_cache }).await?;
        self.send(ResourcePackClientResponse {
            response: PackResponse::AllPacksDownloaded,
            packs_to_download: Vec::new(),
        })
        .await?;
        self.recv_until(|p| matches!(p, Packet::ResourcePackStack(_)).then_some(()))
            .await?;
        self.send(ResourcePackClientResponse {
            response: PackResponse::Completed,
            packs_to_download: Vec::new(),
        })
        .await?;
        let start = self
            .recv_until(|p| match p {
                Packet::StartGame(s) => Some(Box::new(s.clone())),
                _ => None,
            })
            .await?;
        self.start_game = Some(*start);
        loop {
            match self.recv().await? {
                Packet::SyncActorProperty(definition) => self.actor_definitions.push(definition.properties),
                Packet::ItemRegistry(_) => break,
                _ => {}
            }
        }
        Ok(())
    }

    /// Requests a view distance and collects packets until the player spawn status arrived and
    /// `expected_chunks` chunks were received, then reports the client as initialised.
    pub async fn spawn(
        &mut self,
        radius: i32,
        expected_chunks: usize,
    ) -> Result<Spawned, ClientError> {
        self.send(RequestChunkRadius {
            radius,
            max_radius: 32,
        })
        .await?;
        let mut spawned = Spawned::default();
        let mut got_spawn = false;
        while !got_spawn || spawned.chunks.len() < expected_chunks {
            match self.recv().await? {
                Packet::LevelChunk(chunk) => spawned.chunks.push(chunk),
                Packet::PlayStatus(PlayStatus {
                    status: play_status::PLAYER_SPAWN,
                }) => {
                    got_spawn = true;
                    spawned.other.push(Packet::PlayStatus(PlayStatus {
                        status: play_status::PLAYER_SPAWN,
                    }));
                }
                other => spawned.other.push(other),
            }
        }
        let runtime = self.start_game.as_ref().map_or(0, |s| s.entity_runtime_id);
        self.send(SetLocalPlayerAsInitialised {
            entity_runtime_id: runtime,
        })
        .await?;
        Ok(spawned)
    }

    pub async fn send(&mut self, packet: impl Into<Packet>) -> Result<(), ClientError> {
        let bytes = packet.into().encode(self.version)?;
        let frame = self.codec.encode(&[bytes])?;
        self.rak
            .send(Bytes::from(frame), Reliability::ReliableOrdered)
            .map_err(|_| ClientError::Closed)
    }

    /// The frame for `packet` exactly as [`Self::send`] would put it on the wire (this advances
    /// the encryption state), without sending it. Tests tamper with it or send it twice.
    pub fn encode_frame(&mut self, packet: impl Into<Packet>) -> Result<Vec<u8>, ClientError> {
        let bytes = packet.into().encode(self.version)?;
        Ok(self.codec.encode(&[bytes])?)
    }

    /// One frame holding all of `packets`, as [`Self::send`] would put it on the wire.
    pub fn encode_batch(&mut self, packets: Vec<Packet>) -> Result<Vec<u8>, ClientError> {
        let encoded = packets
            .into_iter()
            .map(|p| p.encode(self.version))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.codec.encode(&encoded)?)
    }

    /// A frame for `packet` as a peer that does not encrypt would send it (compressed like this
    /// connection, never encrypted).
    pub fn plain_frame(&self, packet: impl Into<Packet>) -> Result<Vec<u8>, ClientError> {
        let bytes = packet.into().encode(self.version)?;
        let mut codec = BatchCodec::new();
        if let Some((algorithm, threshold)) = self.compression {
            codec.enable_compression(algorithm, threshold);
        }
        Ok(codec.encode(&[bytes])?)
    }

    /// Sends a hand-made `0xFE` frame, bypassing the codec.
    pub fn send_raw(&self, frame: Vec<u8>) -> Result<(), ClientError> {
        self.rak
            .send(Bytes::from(frame), Reliability::ReliableOrdered)
            .map_err(|_| ClientError::Closed)
    }

    /// Next known packet; unknown ones are skipped.
    pub async fn recv(&mut self) -> Result<Packet, ClientError> {
        tokio::time::timeout(self.timeout, self.recv_inner())
            .await
            .map_err(|_| ClientError::Timeout)?
    }

    async fn recv_inner(&mut self) -> Result<Packet, ClientError> {
        loop {
            while let Some(raw) = self.inbox.pop_front() {
                let (_, packet) = Packet::decode(&raw, self.version)?;
                if !matches!(packet, Packet::Unknown { .. }) {
                    return Ok(packet);
                }
            }
            let frame = self.rak.recv().await.ok_or(ClientError::Closed)?;
            self.inbox.extend(self.codec.decode(&frame)?);
        }
    }

    /// Reads packets until `pick` accepts one.
    pub async fn recv_until<T>(
        &mut self,
        mut pick: impl FnMut(&Packet) -> Option<T>,
    ) -> Result<T, ClientError> {
        loop {
            let packet = self.recv().await?;
            if let Some(found) = pick(&packet) {
                return Ok(found);
            }
        }
    }

    /// Waits until the server closes the connection (or sends a `Disconnect` first); returns
    /// the disconnect message if there was one.
    pub async fn wait_closed(&mut self) -> Result<Option<String>, ClientError> {
        let mut message = None;
        loop {
            match self.recv().await {
                Ok(Packet::Disconnect(d)) => message = Some(d.message),
                Ok(_) => {}
                Err(ClientError::Closed) => return Ok(message),
                Err(e) => return Err(e),
            }
        }
    }

    /// One `PlayerAuthInput` at the given eye position.
    pub async fn send_input(
        &mut self,
        eye: Vec3,
        pitch: f32,
        yaw: f32,
        flags: &[i32],
    ) -> Result<(), ClientError> {
        let mut input = PlayerAuthInput {
            position: eye,
            pitch,
            yaw,
            head_yaw: yaw,
            ..PlayerAuthInput::default()
        };
        for flag in flags {
            input.input_flags.insert(*flag);
        }
        self.send(input).await
    }
}

/// Sends an unconnected ping and returns the advertisement.
pub async fn ping(server: SocketAddr) -> Result<Bytes, ClientError> {
    Ok(client::ping(server, Duration::from_secs(5)).await?)
}

/// Opens a connection, announces `protocol` and returns the `PlayStatus` the server answers
/// with (a refusal), reading the plain frame by hand.
pub async fn refused_status(server: SocketAddr, protocol: i32) -> Result<i32, ClientError> {
    let rak = BedrockClient::connect_rak(server).await?;
    let request = Packet::from(RequestNetworkSettings {
        client_protocol: protocol,
    })
    .encode(ProtocolVersion::oldest())?;
    rak.send(
        Bytes::from(encode_plain(&[request])),
        Reliability::ReliableOrdered,
    )
    .map_err(|_| ClientError::Closed)?;
    let frame = tokio::time::timeout(Duration::from_secs(10), rak.recv())
        .await
        .map_err(|_| ClientError::Timeout)?
        .ok_or(ClientError::Closed)?;
    let packets = decode_plain(&frame)?;
    let first = packets
        .first()
        .ok_or_else(|| ClientError::Unexpected("empty frame".into()))?;
    match Packet::decode(first, ProtocolVersion::oldest())?.1 {
        Packet::PlayStatus(p) => Err(ClientError::Refused(p.status)),
        other => Err(ClientError::Unexpected(format!("{other:?}"))),
    }
}

// ---------------------------------------------------------------------------------------------
// Chunk payload decoder
// ---------------------------------------------------------------------------------------------

/// One decoded sub-chunk: block network ids, `x << 8 | z << 4 | y` indexed, per layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedSubChunk {
    pub index: i8,
    pub layers: Vec<Vec<u32>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedColumn {
    pub block_entities: Vec<composter_nbt::Compound>,
    pub sub_chunks: Vec<DecodedSubChunk>,
    /// Biome ids per sub-chunk row, `x << 8 | z << 4 | y` indexed.
    pub biomes: Vec<Vec<u32>>,
}

fn read_storage(r: &mut Reader<'_>) -> Result<Option<Vec<u32>>, ProtocolError> {
    let header = r.u8()?;
    let bits = u32::from(header >> 1);
    if bits == 0x7f {
        return Ok(None); // "same as the previous storage" (biomes only)
    }
    if bits == 0 {
        let value = r.var_i32()? as u32;
        return Ok(Some(vec![value; 4096]));
    }
    if !matches!(bits, 1 | 2 | 3 | 4 | 5 | 6 | 8 | 16) {
        return Err(ProtocolError::InvalidValue {
            what: "storage bits per block",
            value: i64::from(bits),
        });
    }
    let per_word = (32 / bits) as usize;
    let words = 4096usize.div_ceil(per_word);
    let mut indices = Vec::with_capacity(4096);
    for _ in 0..words {
        let word = r.u32()?;
        for slot in 0..per_word {
            if indices.len() < 4096 {
                indices.push((word >> (slot as u32 * bits)) & ((1u32 << bits) - 1));
            }
        }
    }
    let n = r.var_i32()?;
    let n = usize::try_from(n).map_err(|_| ProtocolError::InvalidValue {
        what: "palette size",
        value: i64::from(n),
    })?;
    let mut palette = Vec::with_capacity(n.min(4096));
    for _ in 0..n {
        palette.push(r.var_i32()? as u32);
    }
    indices
        .iter()
        .map(|i| {
            palette
                .get(*i as usize)
                .copied()
                .ok_or(ProtocolError::InvalidValue {
                    what: "palette index",
                    value: i64::from(*i),
                })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// Decodes the payload of a full `LevelChunk` (network encoding).
pub fn decode_level_chunk(chunk: &LevelChunk) -> Result<DecodedColumn, ProtocolError> {
    let mut r = Reader::new(&chunk.payload);
    let mut sub_chunks = Vec::new();
    for _ in 0..chunk.sub_chunk_count {
        let version = r.u8()?;
        if version != 9 {
            return Err(ProtocolError::InvalidValue {
                what: "sub-chunk version",
                value: i64::from(version),
            });
        }
        let layer_count = r.u8()?;
        let index = r.i8()?;
        let mut layers = Vec::new();
        for _ in 0..layer_count {
            let layer = read_storage(&mut r)?.ok_or(ProtocolError::InvalidValue {
                what: "block storage copies a previous one",
                value: 0,
            })?;
            layers.push(layer);
        }
        sub_chunks.push(DecodedSubChunk { index, layers });
    }
    let mut biomes: Vec<Vec<u32>> = Vec::new();
    for _ in 0..chunk.sub_chunk_count {
        match read_storage(&mut r)? {
            Some(b) => biomes.push(b),
            None => biomes.push(biomes.last().cloned().ok_or(ProtocolError::InvalidValue {
                what: "first biome storage copies a previous one",
                value: 0,
            })?),
        }
    }
    let border = r.u8()?;
    if border != 0 {
        return Err(ProtocolError::InvalidValue {
            what: "chunk payload tail",
            value: i64::from(border),
        });
    }
    let mut block_entities = Vec::new();
    while !r.is_empty() {
        block_entities.push(r.nbt_compound()?);
    }
    Ok(DecodedColumn {
        sub_chunks,
        biomes,
        block_entities,
    })
}

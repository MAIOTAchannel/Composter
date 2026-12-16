//! The connection state machine from the first packet to the spawn sequence.
//!
//! Join sequence, checked against gophertunnel (`minecraft/conn.go`, `listener.go`) and dragonfly
//! (`server/server.go` `finaliseConn`, `server/session`):
//!
//! 1. C `RequestNetworkSettings`. An unsupported protocol number gets a plain `PlayStatus`
//!    (`LoginFailedClient` for older, `LoginFailedServer` for newer clients) and is closed.
//! 2. S `NetworkSettings`; both sides compress from here on.
//! 3. C `Login`. Offline mode: nothing is verified and nothing is encrypted, the server continues
//!    directly. Online mode: the login is verified ([`crate::online`]; an unverified one is
//!    refused with `Disconnect(NotAuthenticated)`). On RakNet, S sends `ServerToClientHandshake`
//!    and requires `ClientToServerHandshake` as the first encrypted frame. On NetherNet, verified
//!    DTLS already encrypts every frame; the login must match the identity bound to DTLS.
//! 4. S `PlayStatus(LoginSuccess)`, `ResourcePacksInfo` (optional chunked download). C `ClientCacheStatus`,
//!    `ResourcePackClientResponse(AllPacksDownloaded)`.
//! 5. S `ResourcePackStack`. C `ResourcePackClientResponse(Completed)`.
//! 6. The core is asked to admit the player; its first update is `Join`.
//! 7. S `JigsawStructureData`, `VoxelShapes`, `StartGame`, `SyncActorProperty`, `ItemRegistry`. C `RequestChunkRadius`.
//! 8. S `ChunkRadiusUpdated`, `PlayStatus(PlayerSpawn)`, `CreativeContent`, `CraftingData`, `BiomeDefinitionList`,
//!    `AvailableActorIdentifiers`, `UpdateAbilities`, `UpdateAttributes`,
//!    `NetworkChunkPublisherUpdate`; the chunks follow from the play loop. C
//!    `SetLocalPlayerAsInitialised` once it has loaded the terrain; from then on it sends
//!    `PlayerAuthInput`.

use composter_bedrock_protocol::auth::AuthError;
use composter_bedrock_protocol::batch::Compression;
use composter_bedrock_protocol::codec::BlockPos;
use composter_bedrock_protocol::encryption::server_handshake;
use composter_bedrock_protocol::login::{
    ClientInfo, client_data_from_payload, parse_connection_request, split_connection_request,
};
use composter_bedrock_protocol::packets::{
    AbilityData, Attribute, ChunkRadiusUpdated, JigsawStructureData, Login,
    NetworkChunkPublisherUpdate, NetworkSettings, PackResponse, Packet, PlayStatus,
    ResourcePackDataInfo, ResourcePackChunkData, StackResourcePack, TexturePackInfo,
    ResourcePackStack, ResourcePacksInfo, ServerToClientHandshake, SetCommandsEnabled, StartGame,
    UpdateAbilities, UpdateAdventureSettings, UpdateAttributes, VoxelShapes, ability, disconnect_reason, play_status,
};
use composter_bedrock_protocol::version::LoginRefusal;
use composter_bedrock_protocol::{ProtocolVersion, data};
use composter_core::ServerHandle;
use composter_core::session::{
    ClientAction, Edition, GameMode, JoinError, JoinInfo, JoinRequest, PlayerConnection,
    PlayerProfile, ViewUpdate,
};
use composter_world::Dimension;
use std::sync::Arc;
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::config::BedrockConfig;
use crate::conn::{Conn, ConnError, PLAY_MAX_DECOMPRESSED};
use crate::convert::{to_bedrock_game_mode, to_bedrock_position, to_bedrock_rotation};
use crate::identity::{self, offline_uuid, online_uuid};
use crate::online::{self, AuthTrust, NameGuard, NameRegistry};
use crate::skin;

/// Fallback view distance when the login does not say what the client can render.
const DEFAULT_VIEW_DISTANCE: i64 = 10;

pub(crate) struct SetupContext<'a> {
    pub config: &'a BedrockConfig,
    pub core: &'a ServerHandle,
    pub connected: Instant,
    /// `Some` in online mode.
    pub trust: Option<&'a AuthTrust>,
    pub names: &'a Arc<NameRegistry>,
}

/// What the play loop needs once the spawn sequence has been sent.
pub(crate) struct Joined {
    pub name: String,
    pub own_skin: Option<composter_bedrock_protocol::packets::Skin>,
    pub info: JoinInfo,
    /// Keeps the player name taken in online mode until the session ends.
    pub name_guard: Option<NameGuard>,
    /// View distance granted to the client in `ChunkRadiusUpdated`.
    pub view_distance: u8,
    pub connection: PlayerConnection,
}

pub(crate) enum Outcome {
    /// The client was turned away (and told why); nothing more to do.
    Finished,
    Play(Box<Joined>),
}

async fn recv_before(conn: &mut Conn, deadline: Instant) -> Result<Packet, ConnError> {
    match tokio::time::timeout_at(deadline, conn.recv()).await {
        Ok(result) => result,
        Err(_) => Err(ConnError::Timeout),
    }
}

/// Runs `fut` (a wait for the core) while still reading from the client. Only the optional
/// cache negotiation is retained; every packet is received so the rate limit and the decoder's
/// size limits keep applying and the RakNet receive queue cannot back up on a session that is
/// merely waiting for the core's reply.
async fn draining<T>(
    conn: &mut Conn,
    deadline: Instant,
    fut: impl std::future::Future<Output = T>,
) -> Result<T, ConnError> {
    tokio::pin!(fut);
    let timeout = tokio::time::sleep_until(deadline);
    tokio::pin!(timeout);
    loop {
        tokio::select! {
            value = &mut fut => return Ok(value),
            received = conn.recv() => {
                // Decoded and counted; the error (flood, bad packet, closed) ends the session.
                let packet = received?;
                if let Packet::ClientCacheStatus(status) = packet {
                    conn.client_cache = status.enabled;
                } else {
                    tracing::trace!(?packet, "ignored while waiting for the core");
                }
            }
            _ = &mut timeout => return Err(ConnError::Timeout),
        }
    }
}

pub(crate) async fn run(conn: &mut Conn, cx: &SetupContext<'_>) -> Result<Outcome, ConnError> {
    // 1. RequestNetworkSettings
    let first_deadline = cx.connected + cx.config.first_packet_timeout;
    let Packet::RequestNetworkSettings(request) = recv_before(conn, first_deadline).await? else {
        return Err(ConnError::Protocol(
            "first packet is not RequestNetworkSettings".into(),
        ));
    };
    let protocol = u32::try_from(request.client_protocol)
        .map_err(|_| ConnError::Protocol("negative protocol number".into()))?;
    if let Some(refusal) = LoginRefusal::for_protocol(protocol) {
        // Compression is not negotiated yet: the refusal travels in a plain frame.
        conn.send_raw(refusal.response_bytes())?;
        return Ok(Outcome::Finished);
    }
    let version = ProtocolVersion::from_number(protocol)
        .ok_or_else(|| ConnError::Protocol("unsupported protocol".into()))?;
    conn.set_version(version);

    // 2. NetworkSettings, then compression in both directions.
    conn.queue(NetworkSettings::new(
        Compression::Flate,
        crate::conn::COMPRESSION_THRESHOLD,
    ))?;
    conn.flush()?;
    conn.enable_compression();

    // 3. Login
    let login_deadline = cx.connected + cx.config.login_timeout;
    let Packet::Login(login) = recv_before(conn, login_deadline).await? else {
        return Err(ConnError::Protocol("expected Login".into()));
    };
    if login.client_protocol != request.client_protocol {
        return Err(ConnError::Protocol(
            "Login protocol differs from RequestNetworkSettings".into(),
        ));
    }
    conn.set_max_decompressed(PLAY_MAX_DECOMPRESSED);

    #[cfg(feature = "nethernet")]
    if conn.signaling_identity().is_some() && cx.trust.is_none() {
        return Err(ConnError::Protocol("NetherNet requires online login".into()));
    }
    let who = match cx.trust {
        Some(trust) => login_online(conn, cx, trust, &login, login_deadline).await?,
        None => login_offline(conn, cx, &login)?,
    };
    let Some(LoginIdentity {
        name,
        uuid,
        own_skin,
        client,
        name_guard,
    }) = who
    else {
        return Ok(Outcome::Finished);
    };

    // 4. PlayStatus(LoginSuccess), ResourcePacksInfo and the pack handshake.
    conn.queue(PlayStatus {
        status: play_status::LOGIN_SUCCESS,
    })?;
    conn.queue(ResourcePacksInfo {
        texture_pack_required: cx.config.require_resource_packs,
        texture_packs: cx.config.resource_packs.iter().map(|pack| TexturePackInfo {
            uuid: pack.uuid,
            version: pack.version.clone(),
            size: pack.bytes.len() as u64,
            ..Default::default()
        }).collect(),
        ..Default::default()
    })?;
    conn.flush()?;
    pack_handshake(conn, Instant::now() + cx.config.pack_timeout, version, cx.config).await?;

    // 6. Ask the core to admit the player.
    let profile = PlayerProfile {
        uuid,
        name: name.clone(),
        edition: Edition::Bedrock,
        properties: Vec::new(),
        skin: skin::signable_pixels(own_skin.as_ref()),
        bedrock_skin: own_skin.as_ref().map(|s| s.to_bytes().into()),
        skin_parts: composter_core::session::ALL_SKIN_PARTS,
    };
    let start_deadline = Instant::now() + cx.config.start_timeout;
    // Only announce a real startup wait. Ordinary chunk streaming, plugin
    // tickets and later /forceload calls must not reopen the preload screen.
    if draining(conn, start_deadline, cx.core.ticking_areas_preloading()).await? {
        use composter_bedrock_protocol::packets::TickingAreasLoadStatus;
        conn.queue(TickingAreasLoadStatus { waiting_for_preload: true })?;
        conn.flush()?;
        draining(conn, start_deadline, cx.core.wait_for_ticking_areas()).await?;
        conn.queue(TickingAreasLoadStatus { waiting_for_preload: false })?;
        conn.flush()?;
    }
    let answer = draining(
        conn,
        start_deadline,
        join_core(cx.core, profile, &client, conn.peer_ip(), start_deadline),
    )
    .await??;
    let mut connection = match answer {
        Ok(connection) => connection,
        Err(error) => {
            let reason = match error {
                JoinError::ServerFull => disconnect_reason::SERVER_FULL,
                _ => disconnect_reason::NOT_ALLOWED,
            };
            conn.queue_disconnect(reason, &error.to_string());
            return Ok(Outcome::Finished);
        }
    };
    let first = draining(conn, start_deadline, connection.updates.recv()).await?;
    let info = match first {
        Some(ViewUpdate::Join(info)) => info,
        Some(_) => return Err(ConnError::Protocol("core did not start with Join".into())),
        None => {
            conn.queue_disconnect(disconnect_reason::UNKNOWN, "Server closed");
            return Ok(Outcome::Finished);
        }
    };

    // 7. StartGame and the registries, then wait for the client's view distance.
    send_start_game(conn, &info, version)?;
    conn.flush()?;
    let requested = loop {
        match recv_before(conn, start_deadline).await? {
            Packet::RequestChunkRadius(r) => break r.radius,
            // Anything else a client may send while it is loading is ignored.
            Packet::ClientCacheStatus(status) => conn.client_cache = status.enabled,
            other => tracing::trace!(?other, "ignored while waiting for RequestChunkRadius"),
        }
    };

    // 8. The spawn sequence.
    let wanted = u8::try_from(requested.clamp(1, 255)).unwrap_or(u8::MAX);
    let granted = wanted.min(info.view_distance);
    // The core clamps what it serves; if the client asked for more or less than the join radius
    // it answers with a `ViewDistance` update, which the play loop forwards to the client.
    if connection
        .actions
        .try_send(ClientAction::ViewDistance(wanted))
        .is_err()
    {
        return Err(ConnError::Protocol("core is not accepting actions".into()));
    }
    send_spawn_sequence(conn, &info, granted)?;
    conn.flush()?;

    Ok(Outcome::Play(Box::new(Joined {
        name,
        own_skin,
        info,
        name_guard,
        view_distance: granted,
        connection,
    })))
}

/// Who a login turned out to be, in either mode.
struct LoginIdentity {
    name: String,
    uuid: uuid::Uuid,
    own_skin: Option<composter_bedrock_protocol::packets::Skin>,
    client: ClientInfo,
    name_guard: Option<NameGuard>,
}

/// Offline mode: nothing in the chain is trusted (no signature check, the XUID and UUID are
/// unsigned claims). Only the display name is used, and only after validating it. `None` means
/// the client was turned away and told why.
fn login_offline(
    conn: &mut Conn,
    cx: &SetupContext<'_>,
    login: &Login,
) -> Result<Option<LoginIdentity>, ConnError> {
    let request = parse_connection_request(&login.connection_request)?;
    let name = match identity::player_name(&request.identity.display_name, &cx.config.name_prefix) {
        Ok(name) => name,
        Err(error) => {
            conn.queue_disconnect(disconnect_reason::INVALID_NAME, error.message());
            return Ok(None);
        }
    };
    Ok(Some(LoginIdentity {
        uuid: offline_uuid(&name),
        own_skin: skin::own_skin(&request.skin),
        client: request.client,
        name,
        name_guard: None,
    }))
}

/// What a refused login is told. Details stay in the log.
fn refusal_message(error: &AuthError) -> &'static str {
    match error {
        AuthError::KeysUnavailable(_) => {
            "Authentication is not available right now, please try again later"
        }
        AuthError::Expired(_) | AuthError::NotYetValid(_) => {
            "Your login is not valid right now, please restart the game and sign in again"
        }
        _ => "You must be signed in to Xbox Live to join this server",
    }
}

/// Online mode: verify the login, take the identity from it, switch encryption on. `None` means
/// the client was turned away and told why. Expensive work (signatures, key agreement) happens
/// only here, after the cheap checks, on the blocking pool.
async fn login_online(
    conn: &mut Conn,
    cx: &SetupContext<'_>,
    trust: &AuthTrust,
    login: &Login,
    deadline: Instant,
) -> Result<Option<LoginIdentity>, ConnError> {
    let raw = split_connection_request(&login.connection_request)?;
    let authenticated = match draining(conn, deadline, online::authenticate(trust, raw)).await? {
        Ok(authenticated) => authenticated,
        Err(error) => {
            tracing::info!(%error, "login refused");
            conn.queue_disconnect(
                disconnect_reason::NOT_AUTHENTICATED,
                refusal_message(&error),
            );
            return Ok(None);
        }
    };
    let identity = authenticated.identity;
    #[cfg(feature = "nethernet")]
    let verified_dtls = match conn.signaling_identity() {
        Some(bound) if crate::nethernet::same_player(bound, &identity) => true,
        Some(_) => {
            conn.queue_disconnect(disconnect_reason::NOT_AUTHENTICATED, "Login identity changed");
            return Ok(None);
        }
        None => false,
    };
    #[cfg(not(feature = "nethernet"))]
    let verified_dtls = false;
    let name = match identity::online_player_name(
        &identity.display_name,
        &cx.config.name_prefix,
        identity.xuid,
    ) {
        Ok(name) => name,
        Err(error) => {
            conn.queue_disconnect(disconnect_reason::INVALID_NAME, error.message());
            return Ok(None);
        }
    };

    // A verified DTLS binding is a proof of possession, not a configuration flag.
    // Every other connection must prove possession via Bedrock key agreement.
    if !verified_dtls {
        rak_handshake(conn, deadline, identity.client_key.clone()).await?;
    }

    let Some(name_guard) = cx.names.claim(&name) else {
        tracing::info!(%name, "login refused: the name is in use");
        conn.queue_disconnect(
            disconnect_reason::NOT_ALLOWED,
            "A player with your name is already online",
        );
        return Ok(None);
    };

    let (client, client_skin) = client_data_from_payload(&authenticated.client_data);
    Ok(Some(LoginIdentity {
        uuid: online_uuid(identity.xuid),
        own_skin: skin::own_skin(&client_skin),
        client,
        name,
        name_guard: Some(name_guard),
    }))
}

async fn rak_handshake(
    conn: &mut Conn,
    deadline: Instant,
    client_key: composter_bedrock_protocol::auth::ClientKey,
) -> Result<(), ConnError> {
    let handshake = draining(
        conn,
        deadline,
        tokio::task::spawn_blocking(move || server_handshake(&client_key)),
    )
    .await?
    .map_err(|_| ConnError::Protocol("handshake task failed".into()))??;
    conn.queue(ServerToClientHandshake {
        jwt: handshake.jwt.into_bytes(),
    })?;
    conn.flush()?;
    conn.enable_encryption(handshake.cipher)?;
    loop {
        match recv_before(conn, deadline).await? {
            Packet::ClientToServerHandshake(_) => break,
            Packet::ClientCacheStatus(status) => conn.client_cache = status.enabled,
            other => {
                tracing::debug!(?other, "unexpected packet during the encryption handshake");
                return Err(ConnError::Protocol(
                    "expected ClientToServerHandshake".into(),
                ));
            }
        }
    }
    Ok(())
}

// Pack data never comes from a path supplied by a peer. Send one bounded chunk at a
// time, in reliable-ordered request order, within the original handshake deadline.
async fn download_packs(
    conn: &mut Conn,
    deadline: Instant,
    config: &BedrockConfig,
    keys: &[String],
) -> Result<(), ConnError> {
    const CHUNK: usize = 128 * 1024;
    let mut seen = std::collections::HashSet::new();
    let mut queue = Vec::new();
    for key in keys {
        let Some(pack) = config.resource_packs.iter().find(|pack| pack.matches(key)) else {
            return Err(ConnError::Protocol("unadvertised resource pack".into()));
        };
        if !seen.insert(pack.uuid) {
            return Err(ConnError::Protocol("duplicate resource pack request".into()));
        }
        queue.push(pack);
    }
    for pack in queue {
        conn.queue(ResourcePackDataInfo {
            uuid: format!("{}_{}", pack.uuid, pack.version),
            chunk_size: CHUNK as u32,
            chunk_count: pack.bytes.len().div_ceil(CHUNK) as u32,
            size: pack.bytes.len() as u64,
            sha256: pack.sha256.to_vec(),
            premium: false,
            pack_type: 6, // resources, not behaviour packs
        })?;
        conn.flush()?;
        for (index, data) in pack.bytes.chunks(CHUNK).enumerate() {
            let request = loop {
                match recv_before(conn, deadline).await? {
                    Packet::ClientCacheStatus(status) => conn.client_cache = status.enabled,
                    Packet::ResourcePackChunkRequest(request)
                        if pack.matches(&request.uuid) && request.chunk_index == index as i32 => break request,
                    _ => return Err(ConnError::Protocol("unexpected resource pack chunk request".into())),
                }
            };
            conn.queue(ResourcePackChunkData {
                uuid: request.uuid,
                chunk_index: index as u32,
                data_offset: (index * CHUNK) as u64,
                data: data.to_vec(),
            })?;
            conn.flush()?;
        }
    }
    Ok(())
}

async fn pack_handshake(
    conn: &mut Conn,
    deadline: Instant,
    version: ProtocolVersion,
    config: &BedrockConfig,
) -> Result<(), ConnError> {
    let mut sent_data = false;
    let mut sent_stack = false;
    loop {
        match recv_before(conn, deadline).await? {
            Packet::ClientCacheStatus(status) => conn.client_cache = status.enabled,
            Packet::ResourcePackClientResponse(response) => match response.response {
                PackResponse::SendPacks if !sent_stack && !sent_data => {
                    download_packs(conn, deadline, config, &response.packs_to_download).await?;
                    sent_data = !response.packs_to_download.is_empty();
                }
                PackResponse::Refused if config.require_resource_packs => {
                    return Err(ConnError::Protocol("required resource pack declined".into()));
                }
                PackResponse::AllPacksDownloaded | PackResponse::Refused if !sent_stack => {
                    let mut stack = ResourcePackStack {
                        texture_pack_required: config.require_resource_packs,
                        base_game_version: version.game_version().to_owned(),
                        ..Default::default()
                    };
                    if response.response == PackResponse::AllPacksDownloaded {
                        stack.texture_packs = config.resource_packs.iter().map(|p| StackResourcePack {
                            uuid: p.uuid.to_string(),
                            version: p.version.clone(),
                            sub_pack_name: String::new(),
                        }).collect();
                    }
                    conn.queue(stack)?;
                    conn.flush()?;
                    sent_stack = true;
                }
                PackResponse::Completed if sent_stack || config.resource_packs.is_empty() => return Ok(()),
                _ => return Err(ConnError::Protocol("unexpected resource pack response".into())),
            },
            Packet::ResourcePackChunkRequest(_) => return Err(ConnError::Protocol("no current resource pack".into())),
            other => tracing::trace!(?other, "ignored during the resource pack handshake"),
        }
    }
}

/// Sends the join request and waits for the answer. The outer error is a timeout or a vanished
/// core; the inner one is the core's refusal.
async fn join_core(
    core: &ServerHandle,
    profile: PlayerProfile,
    client: &composter_bedrock_protocol::login::ClientInfo,
    address: std::net::IpAddr,
    deadline: Instant,
) -> Result<Result<PlayerConnection, JoinError>, ConnError> {
    let view_distance = if client.max_view_distance > 0 {
        client.max_view_distance
    } else {
        DEFAULT_VIEW_DISTANCE
    };
    let (reply, answer) = oneshot::channel();
    core.join(JoinRequest {
        profile,
        view_distance: u8::try_from(view_distance.clamp(2, 32)).unwrap_or(10),
        address: Some(address),
        reply,
    });
    match tokio::time::timeout_at(deadline, answer).await {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(_)) => Ok(Err(JoinError::ShuttingDown)),
        Err(_) => Err(ConnError::Timeout),
    }
}

fn send_start_game(
    conn: &mut Conn,
    info: &JoinInfo,
    version: ProtocolVersion,
) -> Result<(), ConnError> {
    conn.queue(JigsawStructureData::empty())?;
    conn.queue(VoxelShapes::default())?;
    let (pitch, yaw, _) = to_bedrock_rotation(info.rotation);
    let (sx, sy, sz) = info.spawn;
    let mut builder = StartGame::builder(info.entity_id as u64)
        .difficulty(info.difficulty as i32)
        .hardcore(info.hardcore)
        .game_mode(to_bedrock_game_mode(info.default_game_mode))
        .player_game_mode(to_bedrock_game_mode(info.game_mode))
        .position(to_bedrock_position(info.position))
        .rotation(pitch, yaw)
        .world_spawn(BlockPos {
            x: sx,
            y: sy,
            z: sz,
        })
        .dimension(Dimension::from_key(&info.dimension).unwrap_or_default().bedrock_id())
        .time(i64::try_from(info.world_age).unwrap_or(i64::MAX));
    if info.is_flat {
        builder = builder.flat_world();
    }
    for rule in crate::rules::bedrock_rules(&info.rules) {
        builder = builder.game_rule(rule);
    }
    let mut start = builder.build(version);
    // Keep the same frame window the input tracker uses to qualify corrections.
    start.rewind_history_size = crate::play::REWIND_HISTORY as i32;
    start.server_chunk_tick_radius = i32::from(info.simulation_distance);
    start.player_permissions = if info.op { 2 } else { 1 };
    start.rain_level = info.rain_level;
    start.lightning_level = info.thunder_level;
    conn.queue(start)?;
    for definition in crate::actor_properties::definitions(version) {
        conn.queue(definition)?;
    }
    conn.queue(data::item_registry().clone())?;
    // No custom dimensions: the three vanilla ones are built in.
    conn.queue(composter_bedrock_protocol::packets::DimensionData::default())?;
    // StartGame has one dimension (the player's), but world_spawn has none.
    // Supply the shared compass target explicitly when it is not implicit.
    if info.spawn_dimension != Dimension::Overworld || info.spawn_dimension.key() != info.dimension {
        let spawn = BlockPos { x: sx, y: sy, z: sz };
        conn.queue(composter_bedrock_protocol::packets::SetSpawnPosition {
            kind: 1,
            position: spawn,
            dimension: info.spawn_dimension.bedrock_id(),
            spawn,
        })?;
    }
    Ok(())
}

/// Abilities switched on for a game mode and operator status.
pub(crate) fn abilities_for(mode: GameMode) -> u32 {
    match mode {
        GameMode::Survival => ability::SURVIVAL,
        GameMode::Adventure => ability::DOORS_AND_SWITCHES | ability::OPEN_CONTAINERS,
        GameMode::Creative => {
            ability::SURVIVAL | ability::MAY_FLY | ability::INVULNERABLE | ability::INSTANT_BUILD
        }
        GameMode::Spectator => {
            ability::MAY_FLY | ability::FLYING | ability::INVULNERABLE | ability::NO_CLIP
        }
    }
}

/// The adventure settings of a game mode: adventure and spectator players cannot change the world.
pub(crate) fn adventure_settings_for(mode: GameMode) -> UpdateAdventureSettings {
    UpdateAdventureSettings {
        no_player_vs_mob: false,
        no_mob_vs_player: false,
        immutable_world: matches!(mode, GameMode::Adventure | GameMode::Spectator),
        show_name_tags: true,
        auto_jump: true,
    }
}

/// Builds `AbilityData` for a player with the given game mode and operator status.
pub(crate) fn ability_data_for(entity_id: i64, mode: GameMode, op: bool, flying: bool) -> AbilityData {
    let mut flags = abilities_for(mode);
    if flying {
        flags |= ability::FLYING;
    } else {
        flags &= !ability::FLYING;
    }
    if op {
        flags |= ability::OPERATOR_COMMANDS | ability::TELEPORT;
    }
    let mut data = AbilityData::base(entity_id, flags);
    if op {
        data.player_permissions = 2; // operator
        data.command_permissions = 1; // gamedirectors / op
    }
    data
}

fn send_spawn_sequence(conn: &mut Conn, info: &JoinInfo, radius: u8) -> Result<(), ConnError> {
    conn.queue(ChunkRadiusUpdated {
        radius: i32::from(radius),
    })?;
    conn.queue(PlayStatus {
        status: play_status::PLAYER_SPAWN,
    })?;
    conn.queue(data::creative_content().clone())?;
    for recipes in crate::crafting::crafting_data().iter() {
        conn.queue(recipes.clone())?;
    }
    conn.queue(data::biome_definition_list().clone())?;
    conn.queue(actor_identifiers())?;
    let id = i64::from(info.entity_id);
    conn.queue(UpdateAbilities {
        data: ability_data_for(id, info.game_mode, info.op, info.flying),
    })?;
    conn.queue(adventure_settings_for(info.game_mode))?;
    conn.queue(SetCommandsEnabled { enabled: true })?;
    conn.queue(crate::trims::trim_data())?;
    conn.queue(UpdateAttributes {
        entity_runtime_id: id as u64,
        attributes: vec![
            Attribute::new("minecraft:health", 0.0, 20.0, 20.0, 20.0),
            Attribute::new("minecraft:player.hunger", 0.0, 20.0, 20.0, 20.0),
            Attribute::new("minecraft:player.saturation", 0.0, 20.0, 5.0, 5.0),
            Attribute::new("minecraft:movement", 0.0, f32::MAX, 0.1, 0.1),
        ],
        tick: 0,
    })?;
    let center = info.position.chunk();
    conn.queue(NetworkChunkPublisherUpdate::new(
        BlockPos {
            x: center.x * 16 + 8,
            y: info.position.y.floor() as i32,
            z: center.z * 16 + 8,
        },
        u32::from(radius),
    ))?;
    Ok(())
}

/// The `AvailableActorIdentifiers` the client is sent: the non-mob actors of the generated list
/// (items, projectiles, the player and so on) and the Bedrock identifier of every Java mob, so a
/// spawned mob, `/summon` and a spawn egg all name an actor the client was told about.
pub(crate) fn actor_identifiers() -> composter_bedrock_protocol::packets::AvailableActorIdentifiers {
    use composter_nbt::Tag;
    let mut ids: Vec<String> = Vec::new();
    if let Some(Tag::List(entries)) = data::available_actor_identifiers().identifiers.get("idlist") {
        for entry in entries {
            if let Tag::Compound(c) = entry
                && let Some(id) = c.get_str("id")
            {
                ids.push(id.to_owned());
            }
        }
    }
    for id in 0..composter_data::entities::COUNT {
        if let Some(name) = composter_data::entities::bedrock_mob_name(id)
            && !ids.iter().any(|known| known == name)
        {
            ids.push(name.to_owned());
        }
    }
    for name in NON_MOB_ACTORS {
        if !ids.iter().any(|known| known == name) {
            ids.push((*name).to_owned());
        }
    }
    composter_bedrock_protocol::packets::AvailableActorIdentifiers::from_identifiers(
        ids.iter().map(String::as_str),
    )
}

/// The actors the frontend spawns that are no mob: projectiles, vehicles, hanging and block
/// entities, and the helper actors of the seats and the armour stand.
pub(crate) const NON_MOB_ACTORS: &[&str] = &[
    "minecraft:splash_potion", "minecraft:lingering_potion", "minecraft:snowball", "minecraft:egg",
    "minecraft:ender_pearl", "minecraft:xp_bottle", "minecraft:arrow", "minecraft:thrown_trident",
    "minecraft:fireball", "minecraft:small_fireball", "minecraft:dragon_fireball",
    "minecraft:wither_skull", "minecraft:wither_skull_dangerous",
    "minecraft:fireworks_rocket", "minecraft:eye_of_ender_signal",
    "minecraft:wind_charge_projectile", "minecraft:breeze_wind_charge_projectile",
    "minecraft:shulker_bullet", "minecraft:llama_spit", "minecraft:fishing_hook",
    "minecraft:boat", "minecraft:chest_boat", "minecraft:minecart", "minecraft:chest_minecart",
    "minecraft:hopper_minecart", "minecraft:tnt_minecart", "minecraft:command_block_minecart",
    "minecraft:armor_stand", "minecraft:cushion", "minecraft:parrot", "minecraft:lightning_bolt",
    "minecraft:ender_crystal", "minecraft:falling_block", "minecraft:tnt", "minecraft:xp_orb",
    "minecraft:area_effect_cloud", "minecraft:item", "minecraft:player",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ability_updates_keep_actual_flight_state() {
        let flying = ability_data_for(1, GameMode::Creative, true, true);
        assert_ne!(flying.layers[0].values & ability::FLYING, 0);
        assert_ne!(flying.layers[0].values & ability::OPERATOR_COMMANDS, 0);
        let stopped = ability_data_for(1, GameMode::Spectator, false, false);
        assert_eq!(stopped.layers[0].values & ability::FLYING, 0);
    }

    use bytes::Bytes;
    use composter_bedrock_protocol::batch::{decode_plain, encode_plain};
    use composter_bedrock_protocol::packets::RequestNetworkSettings;
    use composter_raknet::client::{self, ClientConfig};
    use composter_raknet::{RakConfig, RakListener, Reliability};
    use std::time::Duration;

    async fn pair() -> (RakListener, composter_raknet::RakConnection, Conn) {
        let listener = RakListener::bind("127.0.0.1:0", RakConfig::default())
            .await
            .unwrap();
        let addr = listener.local_addr();
        let (client, server) = tokio::join!(
            client::connect(addr, ClientConfig::default()),
            listener.accept()
        );
        (listener, client.unwrap(), Conn::new(server.unwrap()))
    }

    fn batch(packets: usize) -> Bytes {
        let one = Packet::from(RequestNetworkSettings {
            client_protocol: 2225,
        })
        .encode(ProtocolVersion::oldest())
        .unwrap();
        Bytes::from(encode_plain(&vec![one; packets]))
    }

    #[tokio::test]
    async fn waiting_for_the_core_still_enforces_the_packet_limit() {
        let (_listener, client, mut conn) = pair().await;
        let flood = tokio::spawn(async move {
            for _ in 0..8 {
                client
                    .send(batch(400), Reliability::ReliableOrdered)
                    .unwrap();
            }
            client
        });
        let never = std::future::pending::<()>();
        let result = draining(&mut conn, Instant::now() + Duration::from_secs(10), never).await;
        let error = result.unwrap_err();
        assert!(matches!(error, ConnError::Flood), "{error:?}");
        crate::queue_session_error(&mut conn, error);
        let client = flood.await.unwrap();
        conn.close().await;
        let frame = tokio::time::timeout(Duration::from_secs(5), client.recv())
            .await
            .unwrap()
            .expect("the disconnect notice arrives before RakNet closes");
        let batch = decode_plain(&frame).unwrap();
        assert_eq!(batch.len(), 1);
        let (_, packet) = Packet::decode_strict(&batch[0], ProtocolVersion::oldest()).unwrap();
        let Packet::Disconnect(notice) = packet else {
            panic!("expected a disconnect notice");
        };
        assert_eq!(notice.reason, disconnect_reason::KICKED);
        assert_eq!(notice.message, "Too many packets");
    }

    #[tokio::test]
    async fn draining_returns_the_value_and_honours_the_deadline() {
        let (_listener, _client, mut conn) = pair().await;
        let soon = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            7
        };
        let result = draining(&mut conn, Instant::now() + Duration::from_secs(5), soon).await;
        assert!(matches!(result, Ok(7)));
        let never = std::future::pending::<()>();
        let result = draining(
            &mut conn,
            Instant::now() + Duration::from_millis(100),
            never,
        )
        .await;
        assert!(matches!(result, Err(ConnError::Timeout)));
    }
}

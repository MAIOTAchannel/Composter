//! Connection phases before the world: handshake, status, login and configuration.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use composter_core::ServerHandle;
use composter_core::extension::ServerListPing;
use composter_core::session::{
    ALL_SKIN_PARTS, ClientAction, Edition, JoinError, JoinRequest, PlayerConnection, PlayerProfile,
    ProfileProperty,
};
use composter_java_protocol::cipher::SECRET_LEN;
use composter_java_protocol::codec::{Component, GameProfileProperty, Identifier};
use composter_java_protocol::packets::handshake::Intent;
use composter_java_protocol::packets::login::{
    CookieRequest, EncryptionRequest, LoginCustomQuery, LoginDisconnect, LoginFinished, SetCompression,
};
use composter_java_protocol::packets::status::{PongResponse, ServerStatus, StatusResponse};
use composter_java_protocol::packets::{KnownPack, ServerboundPacket, configuration, play};
use composter_java_protocol::sync::{known_packs_request, registry_data_packets, update_tags_packet};
use composter_java_protocol::{PROTOCOL_VERSION, State, VERSION_NAME};
use rand::TryRng;
use rand::rngs::SysRng;
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout, timeout_at};
use uuid::Uuid;

use crate::auth::{AuthFailure, VerifiedProfile, random_token, server_hash};
use crate::config::{JavaConfig, VelocitySecret};
use crate::conn::{Conn, ConnError};
use crate::identity::{is_valid_player_name, offline_uuid};
use crate::velocity;
use crate::{ConnectionSlot, IpSlot, Online, Shared};

const BRAND: &str = "mcs";
/// Vanilla sends an empty server id (`ServerLoginPacketListenerImpl.serverId`).
const SERVER_ID: &str = "";

pub(crate) struct Joined {
    pub name: String,
    pub connection: PlayerConnection,
    /// What a later reconfiguration needs to join the world again.
    pub profile: PlayerProfile,
    pub address: std::net::IpAddr,
}

pub(crate) enum Outcome {
    /// Status ping answered, or the client was rejected with a disconnect message.
    Finished,
    Play(Joined),
}

pub(crate) struct SetupContext<'a> {
    pub config: &'a JavaConfig,
    pub core: &'a ServerHandle,
    pub shared: &'a Arc<Shared>,
    pub session_id: Uuid,
    /// `Some` in online mode.
    pub online: Option<&'a Online>,
    pub peer: SocketAddr,
    /// When the TCP connection was accepted; the login hello deadline counts from here.
    pub connected: Instant,
}

pub(crate) async fn run(
    conn: &mut Conn,
    cx: &SetupContext<'_>,
    slot: &mut Option<ConnectionSlot>,
) -> Result<Outcome, ConnError> {
    conn.set_rate_limit(cx.config.rate_limit);
    let first = timeout(cx.config.first_packet_timeout, conn.recv())
        .await
        .map_err(|_| ConnError::Timeout)??;
    let ServerboundPacket::Intention(intention) = first else {
        return Err(ConnError::Protocol("expected a handshake".into()));
    };
    match intention.intent {
        Intent::Status => {
            conn.set_state(State::Status);
            status(conn, cx, &intention.server_address).await?;
            Ok(Outcome::Finished)
        }
        Intent::Login | Intent::Transfer => {
            conn.set_state(State::Login);
            if intention.protocol_version != PROTOCOL_VERSION {
                let message = format!(
                    "Unsupported client version (protocol {}). This server requires Minecraft Java Edition {VERSION_NAME} (protocol {PROTOCOL_VERSION}).",
                    intention.protocol_version
                );
                login_disconnect(conn, &message).await;
                return Ok(Outcome::Finished);
            }
            if intention.intent == Intent::Transfer && !cx.config.accept_transfers {
                login_disconnect(conn, "Server is not accepting transfers").await;
                return Ok(Outcome::Finished);
            }
            login(conn, cx, slot, intention.intent == Intent::Transfer).await
        }
    }
}

async fn login_disconnect(conn: &mut Conn, message: &str) {
    tracing::info!(reason = message, "refusing login");
    let _ = conn
        .send(&LoginDisconnect {
            reason: Component::text(message),
        })
        .await;
    conn.close().await;
}

async fn status(
    conn: &mut Conn,
    cx: &SetupContext<'_>,
    hostname: &str,
) -> Result<(), ConnError> {
    let mut answered = false;
    loop {
        match conn.recv().await? {
            // `enable-status` off: the server does not answer status requests.
            ServerboundPacket::StatusRequest(_) if !cx.config.enable_status => {
                conn.close().await;
                return Ok(());
            }
            ServerboundPacket::StatusRequest(_) if !answered => {
                answered = true;
                let mut status = ServerStatus {
                    version_name: VERSION_NAME.to_string(),
                    protocol: PROTOCOL_VERSION,
                    max_players: i32::try_from(cx.core.max_players()).unwrap_or(i32::MAX),
                    online_players: i32::try_from(cx.core.player_count()).unwrap_or(i32::MAX),
                    sample: Vec::new(),
                    description: Component::text(cx.config.motd.clone()),
                    favicon: None,
                    hide_players: cx.config.hide_online_players,
                    enforces_secure_chat: cx.config.enforce_secure_profile,
                };
                if let Some(hooks) = cx.core.connection_hooks() {
                    // The extension may run a plugin that blocks (`ServerListPingEvent` handlers).
                    let mut ping = ServerListPing {
                        address: cx.peer.ip(),
                        hostname: hostname.to_owned(),
                        motd: cx.config.motd.clone(),
                        max_players: status.max_players,
                        online_players: status.online_players,
                        players: Vec::new(),
                    };
                    let ping = tokio::task::spawn_blocking(move || {
                        hooks.server_list_ping(&mut ping);
                        ping
                    })
                    .await
                    .map_err(|_| ConnError::Protocol("server list hook failed".into()))?;
                    status.max_players = ping.max_players;
                    status.online_players = ping.online_players;
                    status.description = Component::from_legacy(&ping.motd);
                    status.sample = ping
                        .players
                        .into_iter()
                        .take(ServerListPing::SAMPLE_LIMIT)
                        .map(|(id, name)| (name, id))
                        .collect();
                }
                conn.send(&StatusResponse::from_status(&status)).await?;
            }
            ServerboundPacket::PingRequest(ping) => {
                conn.send(&PongResponse { time: ping.time }).await?;
                conn.close().await;
                return Ok(());
            }
            ServerboundPacket::Unknown { .. } => {}
            _ => {
                return Err(ConnError::Protocol(
                    "unexpected packet in status state".into(),
                ));
            }
        }
    }
}

async fn login(
    conn: &mut Conn,
    cx: &SetupContext<'_>,
    slot: &mut Option<ConnectionSlot>,
    transferred: bool,
) -> Result<Outcome, ConnError> {
    let hello = timeout_at(cx.connected + cx.config.login_hello_timeout, conn.recv())
        .await
        .map_err(|_| ConnError::Timeout)??;
    let ServerboundPacket::LoginHello(hello) = hello else {
        return Err(ConnError::Protocol("expected login hello".into()));
    };
    if !is_valid_player_name(&hello.name) {
        login_disconnect(
            conn,
            "Invalid player name: use up to 16 letters, digits or punctuation (no spaces).",
        )
        .await;
        return Ok(Outcome::Finished);
    }
    let mut client_ip = cx.peer.ip();
    let (name, uuid, properties) = if let Some(secret) = &cx.config.velocity_secret {
        match verify_velocity(conn, secret, cx.peer).await? {
            Some(forwarded) => {
                // Release the pre-auth permit and enforce per-IP limiting on the real client IP.
                *slot = None;
                let Some(ip_slot) = IpSlot::acquire(cx.shared, forwarded.address) else {
                    tracing::warn!(
                        client_ip = %forwarded.address,
                        proxy = %cx.peer,
                        "too many connections from forwarded address, refusing login"
                    );
                    login_disconnect(conn, "Too many connections from your IP address.").await;
                    return Ok(Outcome::Finished);
                };
                *slot = Some(ConnectionSlot::Ip(ip_slot));
                client_ip = forwarded.address;
                let properties = forwarded
                    .properties
                    .into_iter()
                    .map(|p| ProfileProperty {
                        name: p.name,
                        value: p.value,
                        signature: p.signature,
                    })
                    .collect();
                (forwarded.name, forwarded.uuid, properties)
            }
            None => return Ok(Outcome::Finished),
        }
    } else if let Some(online) = cx.online {
        match authenticate(conn, online, cx.peer.ip(), &hello.name).await? {
            Some(VerifiedProfile {
                uuid,
                name,
                properties,
            }) => (name, uuid, properties),
            None => return Ok(Outcome::Finished),
        }
    } else {
        (hello.name.clone(), offline_uuid(&hello.name), Vec::new())
    };

    if transferred {
        // A client another server transferred here may carry the cookie that server stored; it
        // answers while the login completes (the answer is read in the loop below).
        conn.queue(&CookieRequest {
            key: transfer_cookie_key(),
        })?;
    }
    if cx.config.compression_threshold >= 0 {
        // The set-compression packet itself is sent uncompressed.
        conn.send(&SetCompression {
            threshold: cx.config.compression_threshold,
        })
        .await?;
        conn.set_compression(cx.config.compression_threshold);
    }
    conn.send(&LoginFinished {
        profile_id: uuid,
        name: name.clone(),
        properties: properties
            .iter()
            .map(|p| GameProfileProperty {
                name: p.name.clone(),
                value: p.value.clone(),
                signature: p.signature.clone(),
            })
            .collect(),
        session_id: cx.session_id,
    })
    .await?;
    loop {
        match conn.recv().await? {
            ServerboundPacket::LoginAcknowledged(_) => break,
            ServerboundPacket::LoginCookieResponse(response) => log_cookie(&response.key, response.payload.as_deref()),
            ServerboundPacket::Unknown { .. } => {}
            _ => return Err(ConnError::Protocol("expected login acknowledgement".into())),
        }
    }
    conn.set_state(State::Configuration);

    let ConfigOutcome::Ready(result) = configuration_phase(conn, cx, transferred, false).await?
    else {
        // The client was sent on to another server.
        conn.close().await;
        return Ok(Outcome::Finished);
    };
    // The client switched to the play state when it sent its finish packet.
    conn.set_state(State::Play);

    let skin = match &cx.config.skin_bridge {
        Some(bridge) => bridge.for_bedrock(&properties).await,
        None => None,
    };
    let profile = PlayerProfile {
        uuid,
        name: name.clone(),
        edition: Edition::Java,
        properties,
        skin,
        bedrock_skin: None,
        skin_parts: conn.preferences.model_customisation & ALL_SKIN_PARTS,
    };
    join_world(conn, cx, profile, client_ip, result, false).await
}

/// Reconfigures a client that left the play state (`start_configuration`) and joins it to the
/// world again. The client's own settings are kept unless it sends new ones.
pub(crate) async fn reconfigure(
    conn: &mut Conn,
    cx: &SetupContext<'_>,
    profile: PlayerProfile,
    address: std::net::IpAddr,
) -> Result<Outcome, ConnError> {
    let ConfigOutcome::Ready(result) = configuration_phase(conn, cx, false, true).await?
    else {
        conn.close().await;
        return Ok(Outcome::Finished);
    };
    conn.set_state(State::Play);
    join_world(conn, cx, profile, address, result, true).await
}

/// Hands the configured player to the core and waits for its connection.
async fn join_world(
    conn: &mut Conn,
    cx: &SetupContext<'_>,
    mut profile: PlayerProfile,
    client_ip: std::net::IpAddr,
    config: ConfigResult,
    rejoin: bool,
) -> Result<Outcome, ConnError> {
    let settings = &conn.preferences;
    let view_distance = u8::try_from(settings.view_distance).unwrap_or(0);
    profile.skin_parts = settings.model_customisation & ALL_SKIN_PARTS;
    let name = profile.name.clone();
    let kept = profile.clone();
    // A player who comes back from the configuration state may still be in the world for a moment.
    let mut attempts = if rejoin { 40 } else { 1 };
    let answer = loop {
        let (reply, answer) = oneshot::channel();
        cx.core.join(JoinRequest {
            profile: profile.clone(),
            view_distance,
            address: Some(client_ip),
            reply,
        });
        let answer = answer.await.unwrap_or(Err(JoinError::ShuttingDown));
        attempts -= 1;
        if attempts > 0 && matches!(answer, Err(JoinError::DuplicateLogin)) {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            continue;
        }
        break answer;
    };
    match answer {
        Ok(connection) => {
            // The language of the configuration state is the player's starting locale, not a change.
            let _ = connection.actions.try_send(ClientAction::InitialLocale(settings.language.clone()));
            if settings.chat_visibility != 0 {
                let _ = connection.actions.try_send(ClientAction::ReceivePlayerChat(false));
            }
            if settings.main_hand == 0 {
                let _ = connection
                    .actions
                    .try_send(ClientAction::InitialMainHand { left: true });
            }
            for (channel, data) in config.payloads {
                let _ = connection
                    .actions
                    .try_send(ClientAction::PluginMessage { channel, data });
            }
            Ok(Outcome::Play(Joined {
                name,
                connection,
                profile: kept,
                address: client_ip,
            }))
        }
        Err(error) => {
            tracing::info!(%name, %error, "join refused");
            let _ = conn
                .send(&play::clientbound::Disconnect {
                    reason: Component::text(error.to_string()),
                })
                .await;
            conn.close().await;
            Ok(Outcome::Finished)
        }
    }
}

/// VelocityMC modern forwarding: sends `velocity:player_info` custom query, verifies the
/// HMAC-SHA256 signed response and returns the forwarded player profile. `Ok(None)` when the
/// connection was rejected with a `LoginDisconnect`.
async fn verify_velocity(
    conn: &mut Conn,
    secret: &VelocitySecret,
    peer: SocketAddr,
) -> Result<Option<velocity::ForwardedPlayer>, ConnError> {
    let mut id_bytes = [0u8; 4];
    SysRng
        .try_fill_bytes(&mut id_bytes)
        .map_err(|e| ConnError::Io(std::io::Error::other(e.to_string())))?;
    let transaction_id = i32::from_be_bytes(id_bytes);

    conn.send(&LoginCustomQuery {
        transaction_id,
        channel: velocity::channel(),
        data: velocity::query_payload(),
    })
    .await?;

    let payload = match conn.recv().await? {
        ServerboundPacket::LoginCustomQueryAnswer(answer)
            if answer.transaction_id == transaction_id =>
        {
            match answer.data {
                Some(payload) => payload,
                None => {
                    login_disconnect(conn, "This server requires you to connect with Velocity.")
                        .await;
                    return Ok(None);
                }
            }
        }
        _ => {
            login_disconnect(conn, "This server requires you to connect with Velocity.").await;
            return Ok(None);
        }
    };

    match velocity::parse_and_verify(secret.as_bytes(), &payload) {
        Ok(forwarded) => {
            tracing::info!(
                name = %forwarded.name,
                uuid = %forwarded.uuid,
                client_ip = %forwarded.address,
                proxy = %peer,
                "velocity forwarding verified"
            );
            Ok(Some(forwarded))
        }
        Err(error) => {
            tracing::warn!(%error, proxy = %peer, "velocity forwarding verification failed");
            login_disconnect(conn, "Unable to verify Velocity forwarding data.").await;
            Ok(None)
        }
    }
}

/// Online mode: encryption exchange, then the session-server check. `Ok(None)` when the client
/// was refused with a disconnect message; protocol violations (and everything the client could
/// use to probe the key) just end the connection with an error.
async fn authenticate(
    conn: &mut Conn,
    online: &Online,
    peer_ip: IpAddr,
    name: &str,
) -> Result<Option<VerifiedProfile>, ConnError> {
    let token = random_token()?;
    conn.send(&EncryptionRequest {
        server_id: SERVER_ID.to_string(),
        public_key: online.key.public_der().to_vec(),
        verify_token: token.to_vec(),
        should_authenticate: true,
    })
    .await?;
    // Nothing but the encryption response is acceptable here, so encryption cannot be skipped.
    let ServerboundPacket::LoginEncryptionResponse(response) = conn.recv().await? else {
        return Err(ConnError::Protocol("expected encryption response".into()));
    };
    // Both blobs are always decrypted (on a blocking thread), then judged together, so the
    // work done does not depend on which part was wrong.
    let key_ref = std::sync::Arc::clone(&online.key);
    let (secret, echoed) = tokio::task::spawn_blocking(move || {
        (
            key_ref.decrypt(&response.encrypted_secret),
            key_ref.decrypt(&response.encrypted_verify_token),
        )
    })
    .await
    .map_err(|_| ConnError::Protocol("decryption failed".into()))?;
    let token_ok = echoed.as_deref() == Some(&token[..]);
    let secret: Option<[u8; SECRET_LEN]> = secret.and_then(|s| s.try_into().ok());
    let (true, Some(secret)) = (token_ok, secret) else {
        return Err(ConnError::Protocol("bad encryption response".into()));
    };
    let hash = server_hash(SERVER_ID, &secret, online.key.public_der());
    // From here on the stream is encrypted in both directions, also for the disconnect messages.
    conn.enable_encryption(&secret)?;
    let Some(_permit) = online.limiter.try_acquire(peer_ip) else {
        tracing::warn!(%name, %peer_ip, "session server verification rate-limited");
        login_disconnect(conn, AuthFailure::RateLimited.message()).await;
        return Ok(None);
    };
    match online.session.has_joined(name, &hash).await {
        Ok(profile) => {
            tracing::info!(name = %profile.name, uuid = %profile.uuid, "authenticated");
            Ok(Some(profile))
        }
        Err(failure) => {
            tracing::warn!(%name, ?failure, "authentication failed");
            login_disconnect(conn, failure.message()).await;
            Ok(None)
        }
    }
}

/// Custom payloads kept from the configuration state.
const MAX_CONFIG_PAYLOADS: usize = 16;

/// The cookie a transferring server stores and the receiving server asks for.
const TRANSFER_COOKIE: &str = "mcs:transfer";
/// The id of the latency ping of the configuration state.
const CONFIG_PING_ID: i32 = 1;

fn transfer_cookie_key() -> Identifier {
    Identifier::parse(TRANSFER_COOKIE).expect("valid cookie key")
}

fn log_cookie(key: &Identifier, payload: Option<&[u8]>) {
    tracing::debug!(key = %key.as_str(), found = payload.is_some(), "cookie answered");
}

/// What the client told the server during the configuration state.
struct ConfigResult {
    /// Custom payloads in arrival order (`minecraft:brand`, `minecraft:register`).
    payloads: Vec<(String, Vec<u8>)>,
}

enum ConfigOutcome {
    Ready(ConfigResult),
    /// The client was sent to another server with a `transfer` packet.
    Transferred,
}

/// A configuration step the client answers before it may join (vanilla `ConfigurationTask`s).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigTask {
    CodeOfConduct,
    ResourcePack,
    Dialog,
}

/// Whether the resource pack answer ends the task (`ServerboundResourcePackPacket.Action.isTerminal`):
/// everything except accepted and downloaded.
fn pack_answer_is_final(action: i32) -> bool {
    !matches!(action, 3 | 4)
}

/// A required pack that was declined, failed to download, had an invalid URL or failed to reload.
fn pack_answer_refused(action: i32) -> bool {
    !matches!(action, 0 | 3 | 4)
}

/// Queues the packets that start `task`.
fn start_task(conn: &mut Conn, config: &JavaConfig, task: ConfigTask) -> Result<(), ConnError> {
    use configuration::clientbound as out;
    use composter_java_protocol::packets::play::clientbound as common;
    match task {
        ConfigTask::CodeOfConduct => {
            if let Some(text) = &config.code_of_conduct {
                conn.queue(&out::CodeOfConduct { text: text.clone() })?;
            }
        }
        ConfigTask::ResourcePack => {
            if let Some(pack) = &config.resource_pack {
                conn.queue(&out::ResourcePackPush(common::ResourcePackPush {
                    id: pack.id,
                    url: pack.url.clone(),
                    hash: pack.hash.clone(),
                    required: pack.required,
                    prompt: pack
                        .prompt
                        .as_deref()
                        .and_then(parse_resource_pack_prompt),
                }))?;
            }
        }
        ConfigTask::Dialog => {
            if let Some(json) = &config.welcome_dialog {
                let value: serde_json::Value = serde_json::from_str(json)
                    .map_err(|e| ConnError::Protocol(format!("bad welcome dialog: {e}")))?;
                conn.queue(&out::ShowDialog(common::ShowDialog {
                    registered: None,
                    inline: Some(json_to_tag(&value)),
                }))?;
            }
        }
    }
    Ok(())
}

/// Parses `resource-pack-prompt` matching Java 26.3 `DedicatedServerProperties.parseResourcePackPrompt`:
/// JSON text components (objects, arrays, quoted strings) convert to NBT tags; invalid JSON
/// components log a warning and are omitted (`None`); plain text remains `Tag::String`.
fn parse_resource_pack_prompt(prompt: &str) -> Option<composter_nbt::Tag> {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return match serde_json::from_str::<serde_json::Value>(trimmed) {
            Ok(value) => Some(json_to_tag(&value)),
            Err(err) => {
                tracing::warn!(%prompt, %err, "failed to parse resource-pack-prompt JSON component");
                None
            }
        };
    }
    if trimmed.starts_with('"')
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        return Some(json_to_tag(&value));
    }
    Some(composter_nbt::Tag::String(trimmed.to_owned()))
}

/// JSON to NBT the way data pack codecs write it (integers are ints, fractions floats).
fn json_to_tag(value: &serde_json::Value) -> composter_nbt::Tag {
    use composter_nbt::Tag;
    use serde_json::Value;
    match value {
        Value::Null => Tag::Compound(Tag::compound()),
        Value::Bool(b) => Tag::bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => i32::try_from(i).map_or(Tag::Long(i), Tag::Int),
            None => Tag::Float(n.as_f64().unwrap_or(0.0) as f32),
        },
        Value::String(s) => Tag::String(s.clone()),
        Value::Array(list) => {
            let tags: Vec<Tag> = list.iter().map(json_to_tag).collect();
            let first = tags.first().map(Tag::type_id);
            Tag::List(tags.into_iter().filter(|t| Some(t.type_id()) == first).collect())
        }
        Value::Object(o) => {
            let mut compound = Tag::compound();
            for (k, v) in o {
                compound = compound.with(k, json_to_tag(v));
            }
            Tag::Compound(compound)
        }
    }
}

/// Collect payloads; the latest client information remains attached to the connection.
/// `reconfiguration` is true when a client in the play state is configured again (`/reload`).
async fn configuration_phase(
    conn: &mut Conn,
    cx: &SetupContext<'_>,
    transferred: bool,
    reconfiguration: bool,
) -> Result<ConfigOutcome, ConnError> {
    use configuration::clientbound as out;
    use composter_java_protocol::packets::play::clientbound as common;
    let config = cx.config;
    conn.queue(&out::CustomPayload::brand(BRAND).map_err(|e| ConnError::Protocol(e.to_string()))?)?;
    if reconfiguration {
        // The client forgets its chat session, the packs of the last configuration and any
        // post-processing of the world it left.
        conn.queue(&out::ResetChat)?;
        if config.resource_pack.is_some() {
            conn.queue(&out::ResourcePackPop(common::ResourcePackPop { id: None }))?;
        }
        conn.queue(&out::PostEffects(common::PostEffects { effects: Vec::new() }))?;
    }
    if !config.report_details.is_empty() {
        conn.queue(&out::CustomReportDetails(common::CustomReportDetails {
            details: config.report_details.clone(),
        }))?;
    }
    if !config.server_links.is_empty() {
        conn.queue(&out::ServerLinks(common::ServerLinks {
            links: config
                .server_links
                .iter()
                .map(|link| match link.kind {
                    Some(kind) => common::ServerLink {
                        known_type: Some(i32::from(kind)),
                        label: None,
                        url: link.url.clone(),
                    },
                    None => common::ServerLink {
                        known_type: None,
                        label: Some(composter_nbt::Tag::String(link.label.clone())),
                        url: link.url.clone(),
                    },
                })
                .collect(),
        }))?;
    }
    let mut features = vec![Identifier::minecraft("vanilla")];
    if config.minecart_improvements {
        features.push(Identifier::minecraft("minecart_improvements"));
    }
    conn.queue(&out::UpdateEnabledFeatures { features })?;
    conn.queue(&known_packs_request())?;
    if config.configuration_ping {
        conn.queue(&out::Ping(common::Ping { id: CONFIG_PING_ID }))?;
    }
    if transferred {
        conn.queue(&out::CookieRequest {
            key: transfer_cookie_key(),
        })?;
    }
    conn.flush().await?;

    let mut registries_sent = false;
    let mut finished_queued = false;
    let mut payloads = Vec::new();
    let mut tasks: Vec<ConfigTask> = Vec::new();
    let mut current: Option<ConfigTask> = None;
    let mut keep_alive = tokio::time::interval(config.keep_alive_interval);
    keep_alive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    keep_alive.tick().await;
    let mut next_keep_alive: i64 = 1;
    loop {
        // Start the next step once the one before is answered; when nothing is left the client
        // may finish (or is sent on to another server).
        if registries_sent && current.is_none() && !finished_queued {
            if let Some(task) = tasks.pop() {
                start_task(conn, config, task)?;
                current = Some(task);
                conn.flush().await?;
            } else {
                if let (Some((host, port)), false) = (&config.transfer_target, transferred) {
                    conn.queue(&out::StoreCookie {
                        key: transfer_cookie_key(),
                        payload: format!("{BRAND}:{VERSION_NAME}").into_bytes(),
                    })?;
                    conn.queue(&out::Transfer(common::Transfer {
                        host: host.clone(),
                        port: i32::from(*port),
                    }))?;
                    conn.flush().await?;
                    return Ok(ConfigOutcome::Transferred);
                }
                conn.queue(&out::FinishConfiguration)?;
                conn.flush().await?;
                finished_queued = true;
            }
        }
        let packet = tokio::select! {
            packet = conn.recv() => packet?,
            _ = keep_alive.tick() => {
                conn.queue(&out::KeepAlive { id: next_keep_alive })?;
                next_keep_alive += 1;
                conn.flush().await?;
                continue;
            }
        };
        match packet {
            ServerboundPacket::ConfigClientInformation(info) => {
                conn.preferences = info.0;
            }
            ServerboundPacket::ConfigSelectKnownPacks(selected) => {
                if registries_sent {
                    return Err(ConnError::Protocol("known packs answered twice".into()));
                }
                if selected.packs == [KnownPack::vanilla_core()] {
                    for packet in registry_data_packets() {
                        conn.queue(&packet)?;
                    }
                } else if let Some(packets) = &cx.shared.fallback {
                    // SynchronizeRegistriesTask.handleResponse: a mismatch
                    // means there is no shared pack, not a subset of entries.
                    for packet in packets {
                        conn.queue(packet)?;
                    }
                } else {
                    // No verified inline data. Do not send an unusable ID-only response.
                    let reason = format!(
                        "This server needs the vanilla data pack minecraft:core {VERSION_NAME}; use an unmodified Minecraft Java Edition {VERSION_NAME} client."
                    );
                    let _ = conn
                        .send(&out::Disconnect {
                            reason: Component::text(reason),
                        })
                        .await;
                    conn.close().await;
                    return Err(ConnError::Protocol(
                        "client does not have the vanilla data pack".into(),
                    ));
                }
                conn.queue(&update_tags_packet())?;
                // Popped from the end: the code of conduct first, then the pack, then the dialog.
                if config.welcome_dialog.is_some() {
                    tasks.push(ConfigTask::Dialog);
                }
                if config.resource_pack.is_some() {
                    tasks.push(ConfigTask::ResourcePack);
                }
                if config.code_of_conduct.is_some() {
                    tasks.push(ConfigTask::CodeOfConduct);
                }
                registries_sent = true;
            }
            ServerboundPacket::ConfigAcceptCodeOfConduct(_) => {
                if current == Some(ConfigTask::CodeOfConduct) {
                    current = None;
                }
            }
            ServerboundPacket::ConfigResourcePack(answer) => {
                let Some(pack) = &config.resource_pack else { continue };
                if current != Some(ConfigTask::ResourcePack) || answer.0.id != pack.id {
                    continue;
                }
                let required = pack.required;
                if required && pack_answer_refused(answer.0.action) {
                    let _ = conn
                        .send(&out::Disconnect {
                            reason: Component::text(
                                "This server requires its resource pack to play.",
                            ),
                        })
                        .await;
                    conn.close().await;
                    return Err(ConnError::Protocol("required resource pack refused".into()));
                }
                if pack_answer_is_final(answer.0.action) {
                    current = None;
                }
            }
            ServerboundPacket::ConfigCustomClickAction(_) => {
                if current == Some(ConfigTask::Dialog) {
                    conn.queue(&out::ClearDialog)?;
                    conn.flush().await?;
                    current = None;
                }
            }
            ServerboundPacket::ConfigFinishConfiguration(_) => {
                if !finished_queued {
                    return Err(ConnError::Protocol(
                        "configuration finished before registry sync".into(),
                    ));
                }
                return Ok(ConfigOutcome::Ready(ConfigResult { payloads }));
            }
            // The brand and channel registrations are handed to the core once the player joins.
            ServerboundPacket::ConfigCustomPayload(payload) => {
                if payloads.len() < MAX_CONFIG_PAYLOADS {
                    payloads.push((payload.channel.as_str().to_owned(), payload.data));
                }
            }
            ServerboundPacket::ConfigCookieResponse(response) => {
                log_cookie(&response.key, response.payload.as_deref());
            }
            // Answers to the ping and the keep-alive carry nothing we need.
            ServerboundPacket::ConfigPong(_) | ServerboundPacket::ConfigKeepAlive(_) => {}
            _ => {}
        }
    }
}

#[cfg(test)]
mod resource_pack_prompt_tests {
    use super::parse_resource_pack_prompt;
    use composter_nbt::Tag;

    #[test]
    fn prompt_handles_plain_json_components_and_invalid_json() {
        assert_eq!(parse_resource_pack_prompt(""), None);
        assert_eq!(parse_resource_pack_prompt("   "), None);
        assert_eq!(
            parse_resource_pack_prompt("Install server pack"),
            Some(Tag::String("Install server pack".into()))
        );
        assert_eq!(
            parse_resource_pack_prompt(r#""Quoted component""#),
            Some(Tag::String("Quoted component".into()))
        );
        let colored = parse_resource_pack_prompt(r#"{"text":"Pack","color":"gold"}"#).unwrap();
        let Tag::Compound(c) = colored else {
            panic!("expected compound tag");
        };
        assert_eq!(c.get_str("text"), Some("Pack"));
        assert_eq!(c.get_str("color"), Some("gold"));

        let translated = parse_resource_pack_prompt(r#"{"translate":"multiplayer.requiredTexturePrompt.line1"}"#).unwrap();
        let Tag::Compound(tc) = translated else {
            panic!("expected compound tag");
        };
        assert_eq!(tc.get_str("translate"), Some("multiplayer.requiredTexturePrompt.line1"));

        assert!(matches!(
            parse_resource_pack_prompt(r#"[{"text":"A"},{"text":"B"}]"#),
            Some(Tag::List(items)) if items.len() == 2
        ));
        assert_eq!(parse_resource_pack_prompt("{invalid json"), None);
        assert_eq!(parse_resource_pack_prompt("[unclosed"), None);
    }
}

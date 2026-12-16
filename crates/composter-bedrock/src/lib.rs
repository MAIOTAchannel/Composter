//! Bedrock Edition frontend: accepts RakNet connections, runs the login and spawn sequence and
//! translates between the Bedrock protocol and the core's [`composter_core::session`] contract.
//!
//! One task per client ([`setup`] until the spawn sequence, then [`play`]); the RakNet listener
//! (`composter-raknet`) owns the UDP socket. Offline mode (the default) trusts nothing in the login;
//! online mode ([`BedrockConfig::online_mode`]) verifies the Xbox Live login and encrypts the
//! connection, see [`online`] and [`identity`]. See [`setup`] for the join sequence and
//! [`convert`] for the coordinate rules.

#![forbid(unsafe_code)]

mod advertisement;
mod blob_cache;
mod camera_assist;
mod block_entities;
mod actor_properties;
mod actor_types;
mod books;
mod chunk_encode;
mod chunk_sender;
mod commands;
mod config;
mod conn;
mod convert;
mod crafting;
mod decor;
mod dialogs;
mod gate;
mod identity;
mod inventory;
mod items;
#[cfg(feature = "nethernet")]
pub mod nethernet;
pub mod online;
mod particles;
mod piston;
mod play;
mod structure;
mod rules;
mod screens;
mod setup;
mod skin;
mod sound_map;
pub mod test_client;
mod trims;
mod volumes;
pub use volumes::BedrockVolume;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use composter_core::ServerHandle;
use composter_raknet::{RakConfig, RakError, RakListener};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

pub use advertisement::{Advertisement, MAX_MOTD_CHARS};
pub use chunk_encode::{ChunkError, MIN_SUB_CHUNK, OVERWORLD, encode_chunk, encode_chunk_in};
pub use config::{BedrockConfig, BedrockResourcePack};
pub use convert::{
    EYE_HEIGHT, from_bedrock_position, from_bedrock_rotation, to_bedrock_position,
    to_bedrock_rotation,
};
pub use identity::{
    MAX_NAME_LEN, MAX_PREFIX_LEN, NameError, is_valid_prefix, offline_uuid, online_player_name,
    online_uuid, player_name,
};
pub use online::{AuthTrust, JwksConfig, JwksKeySource, KeyError, StaticKeySource, TokenKeySource};
pub use skin::default_skin;

use conn::{Conn, ConnError};
use composter_bedrock_protocol::packets::disconnect_reason;

/// How long [`BedrockFrontend::shutdown`] waits for sessions to say goodbye.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error(
        "xbox_auth is not supported yet; set xbox_auth = false (offline mode has no authentication)"
    )]
    XboxAuthUnsupported,
    #[error("invalid Bedrock volumes: {0}")]
    InvalidVolumes(String),
    #[error(
        "invalid name_prefix {0:?}: at most {MAX_PREFIX_LEN} printable ASCII characters without spaces"
    )]
    InvalidPrefix(String),
    #[error("online mode cannot start: {0}")]
    Online(String),
    #[error("cannot listen on {addr}")]
    Bind { addr: SocketAddr, source: RakError },
    #[error("cannot set the server list entry")]
    Advertisement(#[source] RakError),
}

/// A running Bedrock Edition listener.
pub struct BedrockFrontend {
    local_addr: SocketAddr,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

struct Shared {
    config: BedrockConfig,
    core: ServerHandle,
    /// Limits connections that are past the RakNet handshake but not yet in the world.
    gate: gate::PendingGate,
    /// What online mode trusts; `None` in offline mode.
    trust: Option<AuthTrust>,
    /// Player names held by online sessions.
    names: Arc<online::NameRegistry>,
}

impl BedrockFrontend {
    /// Binds the UDP socket and starts accepting clients on the current tokio runtime. With
    /// [`BedrockConfig::online_mode`] the real Mojang root key and Minecraft services endpoint are
    /// trusted ([`AuthTrust::production`]); nothing is fetched until the first online login (or the
    /// background warm-up this starts).
    pub async fn bind(config: BedrockConfig, core: ServerHandle) -> Result<Self, StartError> {
        let trust = if config.online_mode {
            Some(AuthTrust::production().map_err(StartError::Online)?)
        } else {
            None
        };
        Self::bind_inner(config, core, trust).await
    }

    /// Like [`bind`](Self::bind) with explicit trust anchors (tests inject their own). The trust
    /// is only used when `config.online_mode` is set.
    pub async fn bind_with_trust(
        config: BedrockConfig,
        core: ServerHandle,
        trust: AuthTrust,
    ) -> Result<Self, StartError> {
        let trust = config.online_mode.then_some(trust);
        Self::bind_inner(config, core, trust).await
    }

    async fn bind_inner(
        config: BedrockConfig,
        core: ServerHandle,
        trust: Option<AuthTrust>,
    ) -> Result<Self, StartError> {
        if config.xbox_auth {
            return Err(StartError::XboxAuthUnsupported);
        }
        if !is_valid_prefix(&config.name_prefix) {
            return Err(StartError::InvalidPrefix(config.name_prefix));
        }
        volumes::validate(&config.volumes).map_err(StartError::InvalidVolumes)?;
        let listener = RakListener::bind(
            config.bind,
            RakConfig {
                max_sessions: config.max_sessions,
                max_sessions_per_ip: config.max_sessions_per_ip,
                ..RakConfig::default()
            },
        )
        .await
        .map_err(|source| StartError::Bind {
            addr: config.bind,
            source,
        })?;
        let local_addr = listener.local_addr();
        let gate = gate::PendingGate::new(config.max_pending_sessions, config.max_pending_per_ip);
        if let Some(trust) = &trust {
            // Load the signing keys now so the first player does not wait for them. A failure is
            // logged by the source and retried by the first login.
            let keys = Arc::clone(&trust.token_keys);
            tokio::spawn(async move { keys.prefetch().await });
            tracing::info!("Bedrock online mode: Xbox Live logins required, connections encrypted");
        }
        let shared = Arc::new(Shared {
            config,
            core,
            gate,
            trust,
            names: Arc::default(),
        });
        refresh_advertisement(&listener, &shared).map_err(StartError::Advertisement)?;
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(accept_loop(listener, shared, stopped));
        tracing::info!(%local_addr, "Bedrock Edition listener started");
        Ok(Self {
            local_addr,
            stop,
            task,
        })
    }

    /// The address actually bound (useful with port 0).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Stops accepting, tells connected players the server is closing and waits for the sessions
    /// (up to a few seconds).
    pub async fn shutdown(self) {
        let _ = self.stop.send(true);
        let _ = self.task.await;
    }
}

fn refresh_advertisement(listener: &RakListener, shared: &Shared) -> Result<(), RakError> {
    let max_players = shared.core.max_players();
    let ad = Advertisement {
        motd: &shared.config.motd,
        // The list shows "players/max" and clients treat more online than max as full.
        players: shared.core.player_count().min(max_players),
        max_players,
        guid: listener.guid(),
        game_mode: shared.config.game_mode,
        port: listener.local_addr().port(),
    };
    listener.set_advertisement(ad.encode())
}

async fn accept_loop(
    listener: RakListener,
    shared: Arc<Shared>,
    mut stopped: watch::Receiver<bool>,
) {
    let mut sessions = JoinSet::new();
    let mut ticker = tokio::time::interval(shared.config.advertisement_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(rak) => {
                    let shared = Arc::clone(&shared);
                    let stopped = stopped.clone();
                    sessions.spawn(session_task(Conn::new(rak), shared, stopped));
                }
                Err(RakError::Closed) => break,
                Err(error) => {
                    tracing::warn!(%error, "accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            Some(_) = sessions.join_next(), if !sessions.is_empty() => {}
            _ = ticker.tick() => {
                if let Err(error) = refresh_advertisement(&listener, &shared) {
                    tracing::warn!(%error, "cannot refresh the server list entry");
                }
            }
            _ = stopped.changed() => break,
        }
    }
    // Sessions see `stopped` and kick their players; the listener then closes what is left.
    let drain = async { while sessions.join_next().await.is_some() {} };
    if tokio::time::timeout(SHUTDOWN_GRACE, drain).await.is_err() {
        tracing::warn!("sessions did not close in time, aborting them");
        sessions.abort_all();
    }
    listener.shutdown().await;
    tracing::info!("Bedrock Edition listener stopped");
}

async fn session_task(mut conn: Conn, shared: Arc<Shared>, stopped: watch::Receiver<bool>) {
    let connected = tokio::time::Instant::now();
    let peer = conn.peer_addr();
    // Held until the player is in the world (or the session ends).
    let Some(permit) = shared.gate.try_acquire(peer.ip()) else {
        tracing::debug!(%peer, "too many connections still logging in");
        conn.close().await;
        return;
    };
    match drive(&mut conn, &shared, stopped, connected, permit).await {
        Ok(()) | Err(ConnError::Closed) => tracing::debug!(%peer, "session ended"),
        Err(error) => {
            tracing::info!(%peer, %error, "session dropped");
            queue_session_error(&mut conn, error);
        }
    }
    conn.close().await;
}

fn queue_session_error(conn: &mut Conn, error: ConnError) {
    match error {
        ConnError::Timeout => conn.queue_disconnect(disconnect_reason::TIMEOUT, "Timed out"),
        ConnError::Protocol(_) => {
            conn.queue_disconnect(disconnect_reason::BAD_PACKET, "Invalid packet")
        }
        ConnError::Flood => conn.queue_disconnect(disconnect_reason::KICKED, "Too many packets"),
        ConnError::SlowClient | ConnError::Closed => {}
    }
}

async fn drive(
    conn: &mut Conn,
    shared: &Shared,
    mut stopped: watch::Receiver<bool>,
    connected: tokio::time::Instant,
    permit: gate::PendingPermit,
) -> Result<(), ConnError> {
    let cx = setup::SetupContext {
        config: &shared.config,
        core: &shared.core,
        connected,
        trust: shared.trust.as_ref(),
        names: &shared.names,
    };
    let outcome = tokio::select! {
        outcome = setup::run(conn, &cx) => outcome?,
        _ = stopped.changed() => {
            conn.queue_disconnect(disconnect_reason::SHUTDOWN, "Server closed");
            return Ok(());
        }
    };
    match outcome {
        setup::Outcome::Finished => Ok(()),
        setup::Outcome::Play(joined) => {
            drop(permit);
            #[cfg(feature = "nethernet")]
            conn.enter_play();
            tracing::info!(name = %joined.name, "entering the world");
            play::run(
                conn,
                *joined,
                shared.config.spawn_timeout,
                shared.config.skin_bridge.clone(),
                shared.config.sub_chunk_requests,
                &shared.config.volumes,
                stopped,
            )
            .await
        }
    }
}

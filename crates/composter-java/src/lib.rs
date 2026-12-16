//! Java Edition 26.3 frontend: accepts TCP connections, runs the protocol state machine and
//! translates between the wire protocol and the core's [`composter_core::session`] contract.

mod advancements;
mod auth;
mod block_entities;
mod chunk_data;
mod chunk_sender;
mod commands;
mod config;
mod conn;
mod identity;
mod inventory;
mod play;
mod quick_move;
mod recipe_book;
mod registry_fallback;
mod secure_chat;
mod setup;
mod velocity;

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use composter_core::ServerHandle;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

pub use auth::AuthSetupError;
pub use chunk_data::{ChunkEncodeError, encode_chunk, encode_chunk_in};
pub use config::{
    DEFAULT_SESSION_SERVER, JavaConfig, ResourcePackConfig, ServerLinkConfig, VelocitySecret,
};
pub use identity::{is_valid_player_name, name_uuid_from_bytes, offline_uuid};

use conn::{Conn, ConnError};

/// Connections beyond this many are closed immediately.
const MAX_CONNECTIONS: usize = 1024;
/// Minimum concurrent pre-auth Velocity connections allowed before forwarding verification.
const VELOCITY_PREAUTH_MIN_LIMIT: usize = 64;
/// How long [`JavaFrontend::shutdown`] waits for connections to say goodbye.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("invalid configuration: {0}")]
    InvalidConfig(&'static str),
    #[error("cannot set up online mode: {0}")]
    Auth(#[from] AuthSetupError),
    #[error("cannot listen on {addr}")]
    Bind { addr: SocketAddr, source: io::Error },
}

/// A running Java Edition listener.
pub struct JavaFrontend {
    local_addr: SocketAddr,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl JavaFrontend {
    /// Binds the listener and starts accepting connections on the current tokio runtime.
    pub async fn start(config: JavaConfig, core: ServerHandle) -> Result<Self, StartError> {
        if config.online_mode && config.velocity_secret.is_some() {
            return Err(StartError::InvalidConfig(
                "online_mode and velocity_secret cannot both be enabled",
            ));
        }
        if config
            .velocity_secret
            .as_ref()
            .is_some_and(|s| s.as_bytes().iter().all(u8::is_ascii_whitespace))
        {
            return Err(StartError::InvalidConfig(
                "velocity_secret cannot be empty or whitespace-only",
            ));
        }
        let fallback = registry_fallback::load(&config).await?;
        let chat_keys = secure_chat::load_keys(&config).await?;
        // The RSA key is generated once for the listener's lifetime, off the async threads.
        let online = if config.online_mode {
            let session = auth::SessionClient::new(&config.session_server)?;
            let key = tokio::task::spawn_blocking(auth::ServerKey::generate)
                .await
                .map_err(|e| AuthSetupError::Key(e.to_string()))??;
            Some(Online {
                key: Arc::new(key),
                session,
                limiter: auth::AuthRateLimiter::default(),
            })
        } else {
            None
        };
        let listener = TcpListener::bind(config.bind)
            .await
            .map_err(|source| StartError::Bind {
                addr: config.bind,
                source,
            })?;
        let local_addr = listener.local_addr().map_err(|source| StartError::Bind {
            addr: config.bind,
            source,
        })?;
        let (stop, stopped) = watch::channel(false);
        let velocity_preauth_limit = config
            .max_connections_per_ip
            .max(VELOCITY_PREAUTH_MIN_LIMIT);
        let shared = Arc::new(Shared {
            config,
            fallback,
            core,
            session_id: session_id(),
            chat_keys,
            online,
            per_ip: Mutex::new(HashMap::new()),
            velocity_preauth: Arc::new(Semaphore::new(velocity_preauth_limit)),
        });
        let task = tokio::spawn(accept_loop(listener, shared, stopped));
        tracing::info!(%local_addr, "Java Edition listener started");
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

    /// Stops accepting, tells connected players the server is closing and waits for the
    /// connection tasks (up to a few seconds).
    pub async fn shutdown(self) {
        let _ = self.stop.send(true);
        let _ = self.task.await;
    }
}

/// Online mode state shared by all connections.
pub(crate) struct Online {
    pub key: Arc<auth::ServerKey>,
    pub session: auth::SessionClient,
    pub limiter: auth::AuthRateLimiter,
}

pub(crate) struct Shared {
    config: JavaConfig,
    core: ServerHandle,
    session_id: Uuid,
    chat_keys: Option<secure_chat::Keys>,
    fallback: Option<Vec<composter_java_protocol::packets::configuration::clientbound::RegistryData>>,
    /// Present in online mode.
    online: Option<Online>,
    per_ip: Mutex<HashMap<IpAddr, usize>>,
    velocity_preauth: Arc<Semaphore>,
}

/// Holds one slot of an address's connection allowance; released on drop (also when the task
/// is aborted).
pub(crate) struct IpSlot {
    shared: Arc<Shared>,
    pub(crate) ip: IpAddr,
}

impl IpSlot {
    /// `None` when `ip` already has its maximum number of connections.
    pub(crate) fn acquire(shared: &Arc<Shared>, ip: IpAddr) -> Option<Self> {
        let mut map = shared.per_ip.lock().unwrap_or_else(|e| e.into_inner());
        let count = map.entry(ip).or_insert(0);
        if *count >= shared.config.max_connections_per_ip {
            return None;
        }
        *count += 1;
        Some(Self {
            shared: Arc::clone(shared),
            ip,
        })
    }
}

/// Concurrency/rate-limit slot held for the lifetime of a connection.
pub(crate) enum ConnectionSlot {
    /// Per-IP slot held on the direct peer IP or, after Velocity verification, the forwarded IP.
    Ip(IpSlot),
    /// Bounded pre-auth permit held by a Velocity connection until forwarding is verified.
    VelocityPreAuth(#[allow(dead_code)] OwnedSemaphorePermit),
}

impl Drop for IpSlot {
    fn drop(&mut self) {
        let mut map = self.shared.per_ip.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = map.get_mut(&self.ip) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                map.remove(&self.ip);
            }
        }
    }
}

/// Any value works as the session id; derive one from the clock and the process id.
fn session_id() -> Uuid {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    Uuid::from_u128(nanos ^ (u128::from(std::process::id()) << 96))
}

async fn accept_loop(
    listener: TcpListener,
    shared: Arc<Shared>,
    mut stopped: watch::Receiver<bool>,
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    if connections.len() >= MAX_CONNECTIONS {
                        tracing::warn!(%peer, "too many connections, dropping");
                        continue;
                    }
                    if shared.config.velocity_secret.is_some()
                        && !shared.config.trusted_proxies.is_empty()
                        && !shared.config.trusted_proxies.contains(&peer.ip())
                    {
                        tracing::warn!(%peer, "connection from untrusted proxy address, dropping");
                        continue;
                    }
                    let slot = if shared.config.velocity_secret.is_some() {
                        let Ok(permit) = Arc::clone(&shared.velocity_preauth).try_acquire_owned()
                        else {
                            tracing::warn!(
                                %peer,
                                "too many unauthenticated velocity connections, dropping"
                            );
                            continue;
                        };
                        ConnectionSlot::VelocityPreAuth(permit)
                    } else {
                        let Some(slot) = IpSlot::acquire(&shared, peer.ip()) else {
                            tracing::warn!(%peer, "too many connections from this address, dropping");
                            continue;
                        };
                        ConnectionSlot::Ip(slot)
                    };
                    let shared = Arc::clone(&shared);
                    let stopped = stopped.clone();
                    connections.spawn(async move {
                        connection_task(stream, peer, shared, stopped, Some(slot)).await;
                    });
                }
                Err(error) => {
                    // Typically a transient resource problem (e.g. out of file descriptors).
                    tracing::warn!(%error, "accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            _ = stopped.changed() => break,
        }
    }
    drop(listener);
    let drain = async { while connections.join_next().await.is_some() {} };
    if tokio::time::timeout(SHUTDOWN_GRACE, drain).await.is_err() {
        tracing::warn!("connections did not close in time, aborting them");
        connections.abort_all();
    }
    tracing::info!("Java Edition listener stopped");
}

async fn connection_task(
    stream: TcpStream,
    peer: SocketAddr,
    shared: Arc<Shared>,
    stopped: watch::Receiver<bool>,
    mut slot: Option<ConnectionSlot>,
) {
    let connected = tokio::time::Instant::now();
    let mut conn = Conn::new(stream);
    let result = drive(&mut conn, peer, &shared, stopped, connected, &mut slot).await;
    match (&slot, shared.config.velocity_secret.is_some()) {
        (Some(ConnectionSlot::Ip(ip_slot)), true) => match result {
            Ok(()) | Err(ConnError::Closed) => {
                tracing::debug!(client_ip = %ip_slot.ip, proxy = %peer, "connection ended");
            }
            Err(error) => {
                tracing::info!(
                    client_ip = %ip_slot.ip,
                    proxy = %peer,
                    %error,
                    "connection dropped"
                );
            }
        },
        _ => match result {
            Ok(()) | Err(ConnError::Closed) => tracing::debug!(%peer, "connection ended"),
            Err(error) => tracing::info!(%peer, %error, "connection dropped"),
        },
    }
    conn.close().await;
    drop(slot);
}

async fn drive(
    conn: &mut Conn,
    peer: SocketAddr,
    shared: &Arc<Shared>,
    mut stopped: watch::Receiver<bool>,
    connected: tokio::time::Instant,
    slot: &mut Option<ConnectionSlot>,
) -> Result<(), ConnError> {
    let cx = setup::SetupContext {
        config: &shared.config,
        core: &shared.core,
        shared,
        session_id: shared.session_id,
        online: shared.online.as_ref(),
        peer,
        connected,
    };
    let outcome = tokio::select! {
        outcome = tokio::time::timeout(shared.config.setup_limit(), setup::run(conn, &cx, slot)) => {
            outcome.map_err(|_| ConnError::Timeout)??
        }
        _ = stopped.changed() => return Ok(()),
    };
    // Keep the link across temporary play/config transitions on this connection.
    let mut chat = match (&outcome, &shared.chat_keys) {
        (setup::Outcome::Play(joined), Some(keys)) => {
            let mut verifier = secure_chat::Verifier::new(joined.profile.uuid, keys.clone());
            verifier.relay = shared.config.relay_signed_chat;
            Some(verifier)
        }
        _ => None,
    };
    match outcome {
        setup::Outcome::Finished => Ok(()),
        setup::Outcome::Play(mut joined) => loop {
            tracing::info!(name = %joined.name, "entering the world");
            let end = play::run(
                conn,
                &joined.name,
                joined.connection,
                shared.config.keep_alive_interval,
                &shared.config.motd,
                shared.config.enforce_secure_profile,
                chat.as_mut(),
                shared.config.minecart_improvements,
                shared.config.report_details.clone(),
                stopped.clone(),
            )
            .await?;
            if matches!(end, play::RunEnd::Done) {
                return Ok(());
            }
            // The player left the world for the configuration state: configure, then join again.
            // The core may still be closing the old session, so a duplicate login is retried.
            let again = tokio::time::timeout(
                shared.config.setup_limit(),
                setup::reconfigure(conn, &cx, joined.profile, joined.address),
            )
            .await
            .map_err(|_| ConnError::Timeout)??;
            match again {
                setup::Outcome::Play(next) => joined = next,
                setup::Outcome::Finished => return Ok(()),
            }
        },
    }
}

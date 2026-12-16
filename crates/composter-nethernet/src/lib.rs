//! Opt-in IPv4 loopback NetherNet endpoint. No default trust, operator key,
//! anonymous fallback, automatic key discovery, public binding or game admission.
#![forbid(unsafe_code)]

mod frame;
mod identity;
mod peer;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode, body::Incoming, header, server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use composter_bedrock_protocol::auth::{RsaVerifyingKey, VerifiedIdentity};
use serde::Serialize;
use std::{
    future::Future,
    net::{Ipv4Addr, SocketAddr},
    pin::Pin,
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, mpsc, watch},
    time::timeout,
};

pub use frame::{Delivery, SendError};
pub use identity::Operator;
pub use peer::Connection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BindMode {
    LoopbackStrict,
    Standard,
}

pub type KeyLookup<'a> =
    Pin<Box<dyn Future<Output = Option<(RsaVerifyingKey, String)>> + Send + 'a>>;
/// Supply only a trusted token key source. The returned issuer, the audience
/// and the expected IDP must be independent of client-controlled metadata.
pub trait Trust: Send + Sync {
    fn idp_domain(&self) -> &str;
    fn audience(&self) -> &str;
    fn key<'a>(&'a self, kid: &'a str) -> KeyLookup<'a>;
    fn authorize(&self, identity: &VerifiedIdentity) -> bool;
    fn strict_idp_domain(&self) -> bool {
        true
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub name: String,
    pub protocol: u32,
    pub version: String,
    pub level: String,
    pub players: u32,
    pub max_players: u32,
    pub game_type: u8,
}

pub struct Config {
    pub info: Box<dyn Fn() -> ServerInfo + Send + Sync>,
    pub trust: Arc<dyn Trust>,
    pub operator: Operator,
}

pub struct StandardConfig {
    pub info: Box<dyn Fn() -> ServerInfo + Send + Sync>,
    pub trust: Option<Arc<dyn Trust>>,
    pub operator: Operator,
    pub max_peers: usize,
    pub public_ip: Option<Ipv4Addr>,
}

pub struct Listener {
    local: SocketAddr,
    accepted: mpsc::Receiver<Connection>,
    // Dropping the last sender stops the accept loop, HTTP handlers and active peers.
    _lifetime: watch::Sender<()>,
}

type Reply = Response<Full<Bytes>>;
const MAX_SDP: usize = 128 * 1024;
const CAPACITY: usize = 16;

impl Listener {
    /// Open a private test endpoint. Both signaling and ICE are confined to 127.0.0.1.
    pub async fn bind_loopback(port: u16, config: Config) -> std::io::Result<Self> {
        Self::bind_inner(
            SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            BindMode::LoopbackStrict,
            config.info,
            Some(config.trust),
            config.operator,
            CAPACITY,
            None,
        )
        .await
    }

    /// Open a standard NetherNet signaling and WebRTC listener for retail or local clients.
    pub async fn bind(addr: SocketAddr, config: StandardConfig) -> std::io::Result<Self> {
        Self::bind_inner(
            addr,
            BindMode::Standard,
            config.info,
            config.trust,
            config.operator,
            config.max_peers,
            config.public_ip,
        )
        .await
    }

    async fn bind_inner(
        addr: SocketAddr,
        mode: BindMode,
        info: Box<dyn Fn() -> ServerInfo + Send + Sync>,
        trust: Option<Arc<dyn Trust>>,
        operator: Operator,
        max_peers: usize,
        public_ip: Option<Ipv4Addr>,
    ) -> std::io::Result<Self> {
        let capacity = if mode == BindMode::LoopbackStrict {
            CAPACITY
        } else {
            max_peers.clamp(16, 1024)
        };
        let tcp = TcpListener::bind(addr).await?;
        let local = tcp.local_addr()?;
        let (tx, accepted) = mpsc::channel(capacity);
        let (lifetime, mut stop) = watch::channel(());
        let state = Arc::new(Service {
            local,
            mode,
            info,
            trust,
            operator,
            public_ip,
            tx,
            slots: Arc::new(Semaphore::new(capacity)),
            stop: stop.clone(),
        });
        tokio::spawn(async move {
            let http = Arc::new(Semaphore::new(capacity));
            loop {
                let incoming = tokio::select! {
                    _ = stop.changed() => return,
                    result = tcp.accept() => result,
                };
                let Ok((stream, addr)) = incoming else { return };
                if mode == BindMode::LoopbackStrict && addr.ip() != Ipv4Addr::LOCALHOST {
                    continue;
                }
                let stream_local = stream.local_addr().unwrap_or(local);
                let Ok(permit) = http.clone().try_acquire_owned() else {
                    continue;
                };
                let state = state.clone();
                let mut cancelled = stop.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let service = service_fn(move |req| {
                        let state = state.clone();
                        async move {
                            let response = state
                                .handle(req, addr, stream_local)
                                .await
                                .unwrap_or_else(|status| {
                                    let mut r = Response::new(Full::new(Bytes::new()));
                                    *r.status_mut() = status;
                                    r
                                });
                            Ok::<_, std::convert::Infallible>(response)
                        }
                    });
                    let request = http1::Builder::new()
                        .keep_alive(false)
                        .max_buf_size(16 * 1024)
                        .serve_connection(TokioIo::new(stream), service);
                    tokio::select! {
                        _ = cancelled.changed() => (),
                        _ = timeout(Duration::from_secs(10), request) => (),
                    }
                });
            }
        });
        Ok(Self {
            local,
            accepted,
            _lifetime: lifetime,
        })
    }
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }
    pub async fn accept(&mut self) -> Option<Connection> {
        self.accepted.recv().await
    }
}

struct Service {
    local: SocketAddr,
    mode: BindMode,
    info: Box<dyn Fn() -> ServerInfo + Send + Sync>,
    trust: Option<Arc<dyn Trust>>,
    operator: Operator,
    public_ip: Option<Ipv4Addr>,
    tx: mpsc::Sender<Connection>,
    slots: Arc<Semaphore>,
    stop: watch::Receiver<()>,
}
impl Service {
    async fn handle(
        &self,
        req: Request<Incoming>,
        addr: SocketAddr,
        stream_local: SocketAddr,
    ) -> Result<Reply, StatusCode> {
        match self.mode {
            BindMode::LoopbackStrict => {
                // Only direct loopback requests, never browser-originated or proxied.
                let mut hosts = req.headers().get_all(header::HOST).iter();
                if hosts
                    .next()
                    .and_then(|h| h.to_str().ok())
                    .and_then(|h| h.parse::<SocketAddr>().ok())
                    != Some(self.local)
                    || hosts.next().is_some()
                    || req.uri().authority().is_some()
                    || req.headers().keys().any(|h| {
                        h == header::ORIGIN
                            || h.as_str() == "forwarded"
                            || h.as_str().starts_with("x-forwarded-")
                    })
                {
                    return Err(StatusCode::FORBIDDEN);
                }
            }
            BindMode::Standard => {
                if req.uri().authority().is_some() || req.headers().contains_key(header::ORIGIN) {
                    return Err(StatusCode::FORBIDDEN);
                }
            }
        }
        let path = req.uri().path();
        if req.method() == Method::GET && path == "/v1/join" {
            let info = (self.info)();
            if info.game_type > 2 {
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
            let data = serde_json::to_vec(&info).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            return reply("application/json", Bytes::from(data));
        }
        if req.method() != Method::POST
            || !path
                .strip_prefix("/v1/join/")
                .is_some_and(|id| !id.is_empty() && !id.contains('/'))
        {
            return Err(StatusCode::NOT_FOUND);
        }
        let mut types = req.headers().get_all(header::CONTENT_TYPE).iter();
        if !types
            .next()
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.split(';').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/sdp"))
            || types.next().is_some()
        {
            return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
        }
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let body = Limited::new(req.into_body(), MAX_SDP)
            .collect()
            .await
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?
            .to_bytes();
        let raw = std::str::from_utf8(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
        let auth = identity::authenticate(raw, self.trust.as_deref(), self.mode)
            .await
            .ok_or(StatusCode::UNAUTHORIZED)?;
        let (peer, sdp) = peer::Peer::negotiate(auth, self.mode, stream_local.ip(), self.public_ip)
            .await
            .ok_or_else(|| {
                tracing::warn!(%addr, "nethernet SDP negotiation failed");
                StatusCode::BAD_REQUEST
            })?;
        let answer = self.operator.sign_answer(&sdp).ok_or_else(|| {
            tracing::warn!(%addr, "nethernet operator answer signing failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
        tracing::debug!(%addr, "nethernet SDP answer sent");
        let tx = self.tx.clone();
        let mut stop = self.stop.clone();
        let mode = self.mode;
        tokio::spawn(async move {
            let _permit = permit;
            tokio::select! {
                _ = stop.changed() => (),
                _ = peer.drive(addr, tx, mode) => (),
            }
        });
        reply("application/sdp", Bytes::from(answer))
    }
}
fn reply(content_type: &'static str, bytes: Bytes) -> Result<Reply, StatusCode> {
    Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Full::new(bytes))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

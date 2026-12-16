//! A minimal RakNet client (offline handshake + the same session machinery as the server).
//! Intended for tests, load tools and bots, not as a general-purpose client.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot};

use crate::conn::{RakConnection, new_pair};
use crate::core::{Core, CoreConfig, Role};
use crate::error::RakError;
use crate::limits::*;
use crate::session::{self, SessionIo};
use crate::wire;

#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// MTU to request (the server may lower it).
    pub mtu: u16,
    /// Client GUID; random when `None`. Vanilla clients use a negative value.
    pub guid: Option<i64>,
    /// Whole-connect deadline.
    pub timeout: Duration,
    pub idle_timeout: Duration,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            mtu: 1400,
            guid: None,
            timeout: Duration::from_secs(5),
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
        }
    }
}

/// Sends an unconnected ping and returns the advertisement from the pong.
pub async fn ping(server: SocketAddr, timeout: Duration) -> Result<bytes::Bytes, RakError> {
    let socket = bind_for(&server).await?;
    let mut p = vec![wire::id::UNCONNECTED_PING];
    p.extend_from_slice(&1234i64.to_be_bytes());
    p.extend_from_slice(&wire::MAGIC);
    p.extend_from_slice(&(-1i64).to_be_bytes());
    let mut buf = vec![0u8; 2048];
    let fut = async {
        loop {
            socket.send_to(&p, server).await?;
            if let Ok(Ok((n, src))) =
                tokio::time::timeout(Duration::from_millis(500), socket.recv_from(&mut buf)).await
                && src == server
                && n >= 35
                && buf[0] == wire::id::UNCONNECTED_PONG
            {
                let len = usize::from(u16::from_be_bytes([buf[33], buf[34]]));
                if n >= 35 + len {
                    return Ok(bytes::Bytes::copy_from_slice(&buf[35..35 + len]));
                }
            }
        }
    };
    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| RakError::Handshake("no pong"))?
}

async fn bind_for(server: &SocketAddr) -> Result<UdpSocket, RakError> {
    let local: SocketAddr = if server.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    }
    .parse()
    .expect("literal");
    Ok(UdpSocket::bind(local).await?)
}

/// Connects to a RakNet server and completes the full handshake.
pub async fn connect(server: SocketAddr, cfg: ClientConfig) -> Result<RakConnection, RakError> {
    tokio::time::timeout(cfg.timeout, connect_inner(server, cfg.clone()))
        .await
        .map_err(|_| RakError::Handshake("timed out"))?
}

async fn connect_inner(server: SocketAddr, cfg: ClientConfig) -> Result<RakConnection, RakError> {
    let socket = Arc::new(bind_for(&server).await?);
    let guid = cfg.guid.unwrap_or_else(|| {
        use std::hash::BuildHasher;
        (std::collections::hash_map::RandomState::new().hash_one(Instant::now()) | (1 << 63)) as i64
    });
    let mut buf = vec![0u8; 2048];

    // Open connection request 1 -> reply 1 (carries the cookie and the MTU).
    let req1 = wire::encode_request1(cfg.mtu);
    let (cookie, mtu) = loop {
        socket.send_to(&req1, server).await?;
        let Ok(Ok((n, src))) =
            tokio::time::timeout(Duration::from_millis(500), socket.recv_from(&mut buf)).await
        else {
            continue;
        };
        if src != server {
            continue;
        }
        if buf[..n].first() == Some(&wire::id::INCOMPATIBLE_PROTOCOL_VERSION) {
            return Err(RakError::Handshake("incompatible protocol version"));
        }
        if let Some((_, cookie, mtu)) = wire::parse_reply1(&buf[..n]) {
            break (cookie, mtu);
        }
    };
    // Open connection request 2 -> reply 2.
    let req2 = wire::encode_request2(cookie, &server, mtu, guid);
    let mtu = loop {
        socket.send_to(&req2, server).await?;
        let Ok(Ok((n, src))) =
            tokio::time::timeout(Duration::from_millis(500), socket.recv_from(&mut buf)).await
        else {
            continue;
        };
        if src != server {
            continue;
        }
        if let Some((_, mtu)) = wire::parse_reply2(&buf[..n]) {
            break mtu.clamp(MIN_MTU, MAX_MTU);
        }
    };

    let (conn, ends) = new_pair(server, mtu, 0);
    let (inbound_tx, inbound) = mpsc::channel(SESSION_INBOUND_QUEUE);
    let (done_tx, done_rx) = oneshot::channel();
    let on_connected: Box<dyn FnOnce() -> bool + Send> =
        Box::new(move || done_tx.send(conn).is_ok());

    // Reader: feeds datagrams from the server to the session; stops when the session ends.
    let reader_socket = socket.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; MAX_DATAGRAM_SIZE + 1];
        loop {
            tokio::select! {
                _ = inbound_tx.closed() => break,
                r = reader_socket.recv_from(&mut buf) => match r {
                    Ok((n, src)) if src == server && n <= MAX_DATAGRAM_SIZE => {
                        let _ = inbound_tx.try_send(buf[..n].to_vec());
                    }
                    _ => {}
                },
            }
        }
    });

    let now = Instant::now();
    let mut core = Core::new(
        CoreConfig {
            role: Role::Client,
            peer: server,
            mtu,
            guid,
            idle_timeout: cfg.idle_timeout,
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
        },
        now,
    );
    core.start_client(now);
    let io = SessionIo {
        socket,
        reply_addr: server,
        inbound,
        ends,
        shutdown: None,
        on_connected: Some(on_connected),
        _guard: Box::new(()),
    };
    tokio::spawn(session::run(core, io));
    done_rx
        .await
        .map_err(|_| RakError::Handshake("session ended during handshake"))
}

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use tokio::sync::{Mutex, mpsc, watch};

use crate::core::max_packet_len;
use crate::error::{CloseReason, SendError};
use crate::frame::Reliability;
use crate::limits::{CLOSE_FLUSH_TIMEOUT, ORDER_CHANNELS, SEND_QUEUE_BYTES, SEND_QUEUE_PACKETS};

pub(crate) struct Cmd {
    pub payload: Bytes,
    pub reliability: Reliability,
    pub channel: u8,
}

/// Channel endpoints the session task keeps.
pub(crate) struct SessionEnds {
    pub cmd_rx: mpsc::Receiver<Cmd>,
    pub queued_bytes: Arc<AtomicUsize>,
    pub recv_tx: mpsc::Sender<Bytes>,
    /// Bytes sitting in the receive queue (added by the session, removed by `recv`).
    pub recv_bytes: Arc<AtomicUsize>,
    pub close_rx: watch::Receiver<bool>,
    pub closed_tx: watch::Sender<Option<CloseReason>>,
}

/// An established RakNet connection (server side from `RakListener::accept`, or from the
/// bundled client). All methods take `&self`, so it can be shared in an `Arc` between a reader
/// task and a writer task. Dropping it closes the connection gracefully.
pub struct RakConnection {
    peer: SocketAddr,
    mtu: u16,
    guid: i64,
    cmd_tx: mpsc::Sender<Cmd>,
    queued_bytes: Arc<AtomicUsize>,
    recv_rx: Mutex<mpsc::Receiver<Bytes>>,
    recv_bytes: Arc<AtomicUsize>,
    close_tx: watch::Sender<bool>,
    closed_rx: watch::Receiver<Option<CloseReason>>,
}

impl std::fmt::Debug for RakConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RakConnection")
            .field("peer", &self.peer)
            .field("mtu", &self.mtu)
            .finish()
    }
}

pub(crate) fn new_pair(peer: SocketAddr, mtu: u16, guid: i64) -> (RakConnection, SessionEnds) {
    let (cmd_tx, cmd_rx) = mpsc::channel(SEND_QUEUE_PACKETS);
    let (recv_tx, recv_rx) = mpsc::channel(crate::limits::RECV_QUEUE_PACKETS);
    let (close_tx, close_rx) = watch::channel(false);
    let (closed_tx, closed_rx) = watch::channel(None);
    let queued_bytes = Arc::new(AtomicUsize::new(0));
    let recv_bytes = Arc::new(AtomicUsize::new(0));
    (
        RakConnection {
            peer,
            mtu,
            guid,
            cmd_tx,
            queued_bytes: queued_bytes.clone(),
            recv_rx: Mutex::new(recv_rx),
            recv_bytes: recv_bytes.clone(),
            close_tx,
            closed_rx,
        },
        SessionEnds {
            cmd_rx,
            queued_bytes,
            recv_tx,
            recv_bytes,
            close_rx,
            closed_tx,
        },
    )
}

impl RakConnection {
    /// Address of the remote peer (IPv4-mapped IPv6 addresses are shown as IPv4).
    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }

    /// Negotiated MTU (IP packet size). Packets larger than about `mtu - 60` are split.
    pub fn mtu(&self) -> u16 {
        self.mtu
    }

    /// The remote peer's GUID as announced in the offline handshake.
    pub fn peer_guid(&self) -> i64 {
        self.guid
    }

    /// Largest packet `send` accepts on this connection.
    pub fn max_packet_len(&self) -> usize {
        max_packet_len(self.mtu)
    }

    /// Next complete application packet, in order, or `None` once the connection is closed and
    /// all buffered packets were consumed. Cancel-safe.
    ///
    /// Packets are delivered exactly as the peer sent them, including the leading `0xFE` byte
    /// that Bedrock puts on every game packet; RakNet control messages never reach the caller.
    pub async fn recv(&self) -> Option<Bytes> {
        let packet = self.recv_rx.lock().await.recv().await?;
        self.recv_bytes.fetch_sub(packet.len(), Ordering::AcqRel);
        Some(packet)
    }

    /// Queues a packet on ordering channel 0 (what Bedrock uses). See [`send_on_channel`].
    ///
    /// [`send_on_channel`]: Self::send_on_channel
    pub fn send(&self, data: Bytes, reliability: Reliability) -> Result<(), SendError> {
        self.send_on_channel(data, reliability, 0)
    }

    /// Queues a packet for sending and returns immediately; it never waits.
    ///
    /// **Backpressure rule:** at most `SEND_QUEUE_PACKETS` packets / `SEND_QUEUE_BYTES` bytes may
    /// be queued between callers and the session task. When the peer cannot keep up (or the
    /// window is full) the queue fills and this returns `Err(SendError::QueueFull)` without
    /// queuing. A game server should treat that as "client too slow" and disconnect it, as with
    /// any bounded per-client queue. Large packets are split transparently.
    pub fn send_on_channel(
        &self,
        data: Bytes,
        reliability: Reliability,
        channel: u8,
    ) -> Result<(), SendError> {
        if usize::from(channel) >= ORDER_CHANNELS {
            return Err(SendError::InvalidChannel);
        }
        if data.is_empty() || data.len() > self.max_packet_len() {
            return Err(SendError::TooLarge);
        }
        let len = data.len();
        let prev = self.queued_bytes.fetch_add(len, Ordering::AcqRel);
        if prev + len > SEND_QUEUE_BYTES {
            self.queued_bytes.fetch_sub(len, Ordering::AcqRel);
            return Err(SendError::QueueFull);
        }
        match self.cmd_tx.try_send(Cmd {
            payload: data,
            reliability,
            channel,
        }) {
            Ok(()) => Ok(()),
            Err(e) => {
                self.queued_bytes.fetch_sub(len, Ordering::AcqRel);
                Err(match e {
                    mpsc::error::TrySendError::Full(_) => SendError::QueueFull,
                    mpsc::error::TrySendError::Closed(_) => SendError::Closed,
                })
            }
        }
    }

    /// Sends a disconnect notification after everything already queued, waits (at most about
    /// `CLOSE_FLUSH_TIMEOUT`) for it to be acknowledged, then ends the session.
    pub async fn close(&self) {
        let _ = self.close_tx.send(true);
        let mut rx = self.closed_rx.clone();
        let _ = tokio::time::timeout(
            CLOSE_FLUSH_TIMEOUT + std::time::Duration::from_secs(1),
            rx.wait_for(Option::is_some),
        )
        .await;
    }

    /// Why the session ended, or `None` while it is alive.
    pub fn close_reason(&self) -> Option<CloseReason> {
        *self.closed_rx.borrow()
    }

    pub fn is_closed(&self) -> bool {
        self.close_reason().is_some()
    }

    /// Resolves when the session has ended.
    pub async fn closed(&self) -> CloseReason {
        let mut rx = self.closed_rx.clone();
        match rx.wait_for(Option::is_some).await {
            Ok(r) => (*r).expect("checked by predicate"),
            Err(_) => CloseReason::Local,
        }
    }
}

impl Drop for RakConnection {
    fn drop(&mut self) {
        let _ = self.close_tx.send(true);
    }
}

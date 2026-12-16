//! One client connection: RakNet (or opt-in NetherNet) transport plus the batch codec and packet (de)serialisation.
//!
//! Receiving yields typed packets one at a time (unknown ones are skipped, malformed ones are an
//! error). Sending collects packets and puts them into as few `0xFE` frames as possible when
//! [`Conn::flush`] runs, which the session does once per loop iteration.

use std::collections::VecDeque;
use std::time::Instant;

use bytes::Bytes;
use composter_bedrock_protocol::batch::{BatchCodec, Compression, MAX_PACKETS_PER_BATCH};
use composter_bedrock_protocol::encryption::SessionCipher;
use composter_bedrock_protocol::packets::{Disconnect, Packet};
use composter_bedrock_protocol::{ProtocolError, ProtocolVersion};
use composter_raknet::{RakConnection, Reliability, SendError};

/// A frame is flushed early once its packets add up to this many bytes (before compression), so
/// a compressed frame always fits into one RakNet send (`RakConnection::max_packet_len`).
pub(crate) const FRAME_SOFT_LIMIT: usize = 256 * 1024;
/// Packets per frame; vanilla clients reject batches of more than 812.
const FRAME_MAX_PACKETS: usize = MAX_PACKETS_PER_BATCH / 2;
/// Packets the client may send per second, sustained. Vanilla sends about 20 `PlayerAuthInput`
/// per second plus the occasional chat or action packet.
pub(crate) const PACKET_RATE_PER_SECOND: f64 = 200.0;
/// Burst allowance of the packet rate limit (a lag spike delivers several seconds at once).
pub(crate) const PACKET_BURST: f64 = 600.0;
/// Decompression limit while the (large) login packet is still to come.
pub(crate) const LOGIN_MAX_DECOMPRESSED: usize = 9 * 1024 * 1024;
/// Decompression limit once logged in: game packets from a client are small.
pub(crate) const PLAY_MAX_DECOMPRESSED: usize = 1024 * 1024;
/// BDS 1.26.60.6 and 1.26.70.3 both default to compression-threshold=1, zlib.
pub(crate) const COMPRESSION_THRESHOLD: u16 = 1;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ConnError {
    /// The peer is gone (or the session ended); not an error worth logging loudly.
    #[error("connection closed")]
    Closed,
    #[error("protocol violation: {0}")]
    Protocol(String),
    #[error("timed out")]
    Timeout,
    #[error("client sends too many packets")]
    Flood,
    #[error("client is too slow, send queue is full")]
    SlowClient,
}

impl From<ProtocolError> for ConnError {
    fn from(e: ProtocolError) -> Self {
        ConnError::Protocol(e.to_string())
    }
}

/// Token bucket over received packets.
struct RateLimit {
    tokens: f64,
    last: Instant,
}

impl RateLimit {
    fn new() -> Self {
        Self {
            tokens: PACKET_BURST,
            last: Instant::now(),
        }
    }

    fn allow(&mut self, now: Instant, packets: usize) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * PACKET_RATE_PER_SECOND).min(PACKET_BURST);
        self.tokens -= packets as f64;
        self.tokens >= 0.0
    }
}

enum Transport {
    Rak(RakConnection),
    #[cfg(feature = "nethernet")]
    Nether(Box<composter_nethernet::Connection>),
}

pub(crate) struct Conn {
    transport: Transport,
    #[cfg(feature = "nethernet")]
    playing: bool,
    codec: BatchCodec,
    version: ProtocolVersion,
    pub(crate) client_cache: bool,
    inbox: VecDeque<Vec<u8>>,
    out: Vec<Vec<u8>>,
    out_bytes: usize,
    limit: RateLimit,
}

impl Conn {
    pub fn peer_addr(&self) -> std::net::SocketAddr {
        match &self.transport {
            Transport::Rak(rak) => rak.peer_addr(),
            #[cfg(feature = "nethernet")]
            Transport::Nether(conn) => conn.peer_addr(),
        }
    }

    pub fn peer_ip(&self) -> std::net::IpAddr {
        self.peer_addr().ip()
    }

    pub fn new(rak: RakConnection) -> Self {
        Self::from_transport(Transport::Rak(rak))
    }

    #[cfg(feature = "nethernet")]
    pub fn new_nethernet(conn: composter_nethernet::Connection) -> Self {
        Self::from_transport(Transport::Nether(Box::new(conn)))
    }

    #[cfg(feature = "nethernet")]
    pub fn signaling_identity(&self) -> Option<&composter_bedrock_protocol::auth::VerifiedIdentity> {
        match &self.transport {
            Transport::Rak(_) => None,
            Transport::Nether(conn) => conn.identity(),
        }
    }

    fn from_transport(transport: Transport) -> Self {
        let mut codec = BatchCodec::new();
        codec.set_max_decompressed(LOGIN_MAX_DECOMPRESSED);
        Self {
            transport,
            #[cfg(feature = "nethernet")]
            playing: false,
            codec,
            // Packets before the version is known have the same ids in every version.
            version: ProtocolVersion::oldest(),
            client_cache: false,
            inbox: VecDeque::new(),
            out: Vec::new(),
            out_bytes: 0,
            limit: RateLimit::new(),
        }
    }

    #[cfg(feature = "nethernet")]
    pub fn enter_play(&mut self) {
        self.playing = true;
    }

    pub fn version(&self) -> ProtocolVersion {
        self.version
    }

    pub fn set_version(&mut self, version: ProtocolVersion) {
        self.version = version;
    }

    pub fn enable_compression(&mut self) {
        self.codec
            .enable_compression(Compression::Flate, COMPRESSION_THRESHOLD);
    }

    /// Encrypts everything from the next frame on, in both directions. Two things must not be
    /// pending: queued packets would leave encrypted ahead of the handshake token, and received
    /// but unread packets would count as if they had arrived under the new key (a client could
    /// put its "answer" into the same plaintext frame as its `Login`).
    pub fn enable_encryption(&mut self, cipher: SessionCipher) -> Result<(), ConnError> {
        if !self.out.is_empty() {
            return Err(ConnError::Protocol(
                "encryption enabled with unsent packets".into(),
            ));
        }
        if !self.inbox.is_empty() {
            return Err(ConnError::Protocol(
                "packets arrived in the frame of the login".into(),
            ));
        }
        self.codec.set_cipher(Box::new(cipher));
        Ok(())
    }

    pub fn set_max_decompressed(&mut self, limit: usize) {
        self.codec.set_max_decompressed(limit);
    }

    /// The next known packet. Unknown packets are skipped; a frame or packet that does not parse
    /// is a protocol error.
    pub async fn recv(&mut self) -> Result<Packet, ConnError> {
        loop {
            while let Some(raw) = self.inbox.pop_front() {
                let (_, packet) = Packet::decode(&raw, self.version)?;
                if !matches!(packet, Packet::Unknown { .. }) {
                    return Ok(packet);
                }
            }
            let frame = match &mut self.transport {
                Transport::Rak(rak) => rak.recv().await.ok_or(ConnError::Closed)?,
                #[cfg(feature = "nethernet")]
                Transport::Nether(conn) => {
                    let (delivery, bytes) = conn.recv_batch().await.ok_or(ConnError::Closed)?;
                    // Login and spawn must stay ordered. In play, DTLS authenticates
                    // each datagram independently, including movement updates.
                    if !self.playing && delivery != composter_nethernet::Delivery::Reliable {
                        return Err(ConnError::Protocol("unordered Bedrock batch".into()));
                    }
                    bytes
                }
            };
            let packets = self.codec.decode(&frame)?;
            if !self.limit.allow(Instant::now(), packets.len().max(1)) {
                return Err(ConnError::Flood);
            }
            self.inbox.extend(packets);
        }
    }

    /// Queues a packet for the next [`flush`](Self::flush).
    pub fn queue(&mut self, packet: impl Into<Packet>) -> Result<(), ConnError> {
        let bytes = packet.into().encode(self.version)?;
        let limit = self.packet_budget().min(FRAME_SOFT_LIMIT);
        let framed = bytes.len() + 5; // upper bound for the per-packet varint prefix
        if !self.out.is_empty() && self.out_bytes + framed > limit {
            self.flush()?;
        }
        self.out_bytes += framed;
        self.out.push(bytes);
        if self.out_bytes >= limit || self.out.len() >= FRAME_MAX_PACKETS {
            self.flush()?;
        }
        Ok(())
    }

    /// Leave room for DEFLATE expansion on incompressible data, framing and encryption.
    pub fn packet_budget(&self) -> usize {
        let bytes = match &self.transport {
            Transport::Rak(rak) => rak.max_packet_len(),
            #[cfg(feature = "nethernet")]
            Transport::Nether(conn) => conn.max_packet_len(composter_nethernet::Delivery::Reliable),
        }
        .min(PLAY_MAX_DECOMPRESSED);
        bytes - bytes / 64 - 128
    }

    /// Sends everything queued as one frame.
    pub fn flush(&mut self) -> Result<(), ConnError> {
        if self.out.is_empty() {
            return Ok(());
        }
        let frame = self.codec.encode(&self.out)?;
        self.out.clear();
        self.out_bytes = 0;
        self.send_raw(frame)
    }

    /// Sends bytes that are already a complete frame (before compression is negotiated).
    pub fn send_raw(&self, frame: Vec<u8>) -> Result<(), ConnError> {
        #[allow(clippy::infallible_destructuring_match)]
        let rak = match &self.transport {
            Transport::Rak(rak) => rak,
            #[cfg(feature = "nethernet")]
            Transport::Nether(conn) => {
                use composter_nethernet::SendError as NetherError;
                return conn.send_batch(Bytes::from(frame)).map_err(|e| match e {
                    NetherError::Full => ConnError::SlowClient,
                    NetherError::Closed => ConnError::Closed,
                    NetherError::InvalidBatch | NetherError::TooLarge => {
                        ConnError::Protocol(format!("cannot send: {e}"))
                    }
                });
            }
        };
        rak.send(Bytes::from(frame), Reliability::ReliableOrdered)
            .map_err(|e| match e {
                SendError::QueueFull => ConnError::SlowClient,
                SendError::Closed => ConnError::Closed,
                SendError::TooLarge | SendError::InvalidChannel => {
                    ConnError::Protocol(format!("cannot send: {e}"))
                }
            })
    }

    /// Queue the reason before ending login. The session releases its login permit
    /// before flushing and waiting for the peer's reliable disconnect acknowledgement.
    pub fn queue_disconnect(&mut self, reason: i32, message: &str) {
        let _ = self.queue(Disconnect::new(reason, message));
    }

    pub async fn kick(&mut self, reason: i32, message: &str) {
        self.queue_disconnect(reason, message);
        self.close().await;
    }

    pub async fn close(&mut self) {
        let _ = self.flush();
        match &mut self.transport {
            Transport::Rak(rak) => rak.close().await,
            #[cfg(feature = "nethernet")]
            Transport::Nether(_) => {} // Dropped by session_task after flushing.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_allows_bursts_and_refills() {
        let start = Instant::now();
        let mut limit = RateLimit {
            tokens: PACKET_BURST,
            last: start,
        };
        assert!(limit.allow(start, 500));
        assert!(!limit.allow(start, 200), "burst exhausted");
        let mut limit = RateLimit {
            tokens: 0.0,
            last: start,
        };
        let later = start + std::time::Duration::from_secs(1);
        assert!(limit.allow(later, 150), "one second refills 200 packets");
        assert!(!limit.allow(later, 100));
    }
}

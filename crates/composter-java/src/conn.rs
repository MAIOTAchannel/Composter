//! Socket + framing for one connection.

use std::io;
use std::time::Duration;

use bytes::BytesMut;
use composter_java_protocol::State;
use composter_java_protocol::cipher::{Decrypter, Encrypter, SECRET_LEN};
use composter_java_protocol::codec::DecodeError;
use composter_java_protocol::frame::{FrameDecoder, FrameEncoder, FrameError};
use composter_java_protocol::packets::{
    Packet, SendError, ServerboundPacket, decode_serverbound, write_packet,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// A client that cannot take our bytes for this long is considered gone.
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a closing connection waits for the peer to hang up.
const CLOSE_DRAIN: Duration = Duration::from_millis(500);

#[derive(Debug, thiserror::Error)]
pub(crate) enum ConnError {
    #[error("i/o error: {0}")]
    Io(#[from] io::Error),
    #[error("bad frame: {0}")]
    Frame(#[from] FrameError),
    #[error("bad packet: {0}")]
    Decode(#[from] DecodeError),
    #[error("cannot encode packet: {0}")]
    Send(#[from] SendError),
    #[error("connection closed")]
    Closed,
    #[error("{0}")]
    Protocol(String),
    #[error("timed out")]
    Timeout,
    /// `rate-limit`: more packets in a second than allowed.
    #[error("exceeded the packet rate limit")]
    RateLimited,
}

/// Message of the kick for exceeding the packet rate (`disconnect.exceeded_packet_rate`).
pub(crate) const RATE_LIMIT_MESSAGE: &str = "Kicked for exceeding packet rate limit";

/// `rate-limit`: at most `limit` packets in any window of one second.
#[derive(Debug)]
struct RateLimit {
    limit: u32,
    window_start: std::time::Instant,
    count: u32,
}

pub(crate) struct Conn {
    stream: TcpStream,
    rbuf: BytesMut,
    wbuf: BytesMut,
    decoder: FrameDecoder,
    encoder: FrameEncoder,
    state: State,
    /// Like CommonListenerCookie, keep the most recent client settings across
    /// play -> configuration -> play. Zero skin flags and distance 10 are values.
    pub(crate) preferences: composter_java_protocol::packets::ClientInformation,
    /// Set once the encryption exchange of online mode is done; applies to every later byte.
    cipher: Option<(Decrypter, Encrypter)>,
    rate: Option<RateLimit>,
}

impl Conn {
    pub fn new(stream: TcpStream) -> Self {
        // Packets are batched in `wbuf` and flushed explicitly.
        let _ = stream.set_nodelay(true);
        Self {
            stream,
            rbuf: BytesMut::with_capacity(4096),
            wbuf: BytesMut::with_capacity(4096),
            decoder: FrameDecoder::new(),
            encoder: FrameEncoder::new(),
            state: State::Handshake,
            preferences: Default::default(),
            cipher: None,
            rate: None,
        }
    }

    /// Turns on `rate-limit` (packets per second); 0 or less leaves the connection unlimited.
    pub fn set_rate_limit(&mut self, limit: i32) {
        self.rate = u32::try_from(limit).ok().filter(|l| *l > 0).map(|limit| RateLimit {
            limit,
            window_start: std::time::Instant::now(),
            count: 0,
        });
    }

    fn count_packet(&mut self) -> Result<(), ConnError> {
        let Some(rate) = &mut self.rate else {
            return Ok(());
        };
        let now = std::time::Instant::now();
        if now.duration_since(rate.window_start) >= Duration::from_secs(1) {
            rate.window_start = now;
            rate.count = 0;
        }
        rate.count += 1;
        if rate.count > rate.limit {
            return Err(ConnError::RateLimited);
        }
        Ok(())
    }

    pub fn set_state(&mut self, state: State) {
        self.state = state;
    }

    /// Enables compression in both directions. Call right after queueing and flushing the
    /// set-compression packet.
    pub fn set_compression(&mut self, threshold: i32) {
        self.encoder.set_compression(threshold);
        self.decoder.set_compression(threshold);
    }

    /// Switches the connection to AES-128/CFB8 in both directions. This is the only place the
    /// cipher is applied: bytes are decrypted right after they are read from the socket and
    /// encrypted right before they are written, so framing and compression never see ciphertext.
    ///
    /// Everything read from the socket from now on must be ciphertext, so this must be called
    /// when no unprocessed input is buffered (the client may only send encrypted data after its
    /// encryption response, and the server reads no further than that response before calling).
    /// Output must have been flushed (it is plaintext), which this checks.
    pub fn enable_encryption(&mut self, secret: &[u8; SECRET_LEN]) -> Result<(), ConnError> {
        if self.cipher.is_some() || !self.wbuf.is_empty() {
            return Err(ConnError::Protocol("cannot enable encryption now".into()));
        }
        // Bytes the client already sent behind its response are ciphertext that arrived in the
        // same read; decrypt them now so the stream stays aligned.
        let mut decrypter = Decrypter::new(secret);
        decrypter.apply(&mut self.rbuf);
        self.cipher = Some((decrypter, Encrypter::new(secret)));
        Ok(())
    }

    /// Appends a packet to the output buffer; nothing is written until [`Conn::flush`].
    pub fn queue<P: Packet>(&mut self, packet: &P) -> Result<(), ConnError> {
        let start = self.wbuf.len();
        write_packet(packet, &mut self.encoder, &mut self.wbuf)?;
        // Encrypted as soon as it is queued: the buffer only ever holds bytes that are ready
        // for the socket, so a cancelled or failed flush cannot make the stream state diverge.
        if let Some((_, encrypter)) = &mut self.cipher {
            encrypter.apply(&mut self.wbuf[start..]);
        }
        Ok(())
    }

    pub async fn flush(&mut self) -> Result<(), ConnError> {
        if self.wbuf.is_empty() {
            return Ok(());
        }
        let result = tokio::time::timeout(WRITE_TIMEOUT, async {
            self.stream.write_all(&self.wbuf).await?;
            self.stream.flush().await
        })
        .await;
        self.wbuf.clear();
        match result {
            Ok(r) => Ok(r?),
            Err(_) => Err(ConnError::Timeout),
        }
    }

    pub async fn send<P: Packet>(&mut self, packet: &P) -> Result<(), ConnError> {
        self.queue(packet)?;
        self.flush().await
    }

    /// Reads the next packet. Cancel-safe: partial frames stay in the buffer.
    pub async fn recv(&mut self) -> Result<ServerboundPacket, ConnError> {
        loop {
            if let Some((id, body)) = self.decoder.decode(&mut self.rbuf)? {
                self.count_packet()?;
                return Ok(decode_serverbound(self.state, id, &body)?);
            }
            let before = self.rbuf.len();
            if self.stream.read_buf(&mut self.rbuf).await? == 0 {
                return Err(ConnError::Closed);
            }
            // No await between the read and the decryption: dropping this future (it is used
            // in `select!`) cannot leave undecrypted bytes in the buffer.
            if let Some((decrypter, _)) = &mut self.cipher {
                decrypter.apply(&mut self.rbuf[before..]);
            }
        }
    }

    /// Flushes, sends FIN and lets the peer read everything before the socket goes away.
    /// Dropping a socket with unread input makes the OS reset the connection, which can destroy
    /// the final packets (a disconnect message) still queued at the client; so the input is
    /// drained for a moment first. Errors are irrelevant at this point.
    pub async fn close(&mut self) {
        let _ = self.flush().await;
        let _ = self.stream.shutdown().await;
        let mut sink = [0u8; 1024];
        let _ = tokio::time::timeout(CLOSE_DRAIN, async {
            while matches!(self.stream.read(&mut sink).await, Ok(n) if n > 0) {}
        })
        .await;
    }
}

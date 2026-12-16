//! Every tunable and hard limit in one place. All values that bound memory, CPU or
//! per-peer state derived from the wire are named here.

use std::time::Duration;

/// RakNet protocol version spoken by Minecraft Bedrock.
pub const PROTOCOL_VERSION: u8 = 11;

/// Smallest MTU we negotiate (go-raknet uses the same floor). Offline requests that
/// imply a smaller MTU are dropped, which also guarantees that every unconnected
/// reply (at most ~60 bytes, except the capped pong) is smaller than its request.
pub const MIN_MTU: u16 = 400;
/// Largest MTU we negotiate.
pub const MAX_MTU: u16 = 1492;
/// UDP header + IPv4 header; the MTU counts the whole IP packet.
pub const IP_UDP_OVERHEAD: u16 = 28;
/// Inbound UDP datagrams larger than this are dropped unread.
pub const MAX_DATAGRAM_SIZE: usize = 1500;

/// Max fragments of one split packet (go-raknet: 512). Bounds reassembly size to
/// `512 * 1464` bytes, ~730 KB, which is also the largest packet `send` accepts at MTU 1492.
pub const MAX_SPLIT_COUNT: u32 = 512;
/// Max split packets being reassembled at once per session.
pub const MAX_CONCURRENT_SPLITS: usize = 16;
/// Max bytes buffered across all partial split packets of a session. Our own sender keeps its
/// in-progress split packets within this budget as well.
pub const MAX_SPLIT_BYTES: usize = 2 * 1024 * 1024;
/// Split packets our sender keeps in progress at once (must stay below `MAX_CONCURRENT_SPLITS`
/// so a peer with the same limits never overflows).
pub const MAX_SENDER_SPLITS: usize = 8;
/// A partial split packet older than this is discarded.
pub const SPLIT_TIMEOUT: Duration = Duration::from_secs(30);

/// Max sequence numbers an ACK/NACK may expand to (go-raknet: 8192).
pub const MAX_ACK_EXPANSION: u32 = 8192;
/// Max received-datagram numbers waiting to be acknowledged.
pub const MAX_PENDING_ACKS: usize = 4096;
/// How far ahead of the lowest missing datagram number a datagram may be.
pub const DATAGRAM_WINDOW: u32 = 2048;
/// How far ahead of the lowest missing reliable message index a frame may be.
/// Must exceed `MAX_INFLIGHT_FRAMES` plus resends.
pub const RELIABLE_WINDOW: u32 = 8192;
/// How many ordered packets may wait for a gap to be filled, per channel.
pub const ORDER_WINDOW: u32 = 2048;
/// Max payload bytes held back by ordering across all channels of a session.
pub const MAX_ORDER_HELD_BYTES: usize = 4 * 1024 * 1024;
/// Ordering channels (RakNet: 32).
pub const ORDER_CHANNELS: usize = 32;

/// Max unacknowledged datagrams in flight (a fixed congestion window).
pub const SEND_WINDOW_DATAGRAMS: usize = 256;
/// Max unacknowledged reliable frames in flight.
pub const MAX_INFLIGHT_FRAMES: usize = 4096;
/// A reliable frame resent this many times without acknowledgement kills the session.
pub const MAX_RESEND_ATTEMPTS: u8 = 24;
/// Max packets queued between `RakConnection::send` and the session task.
pub const SEND_QUEUE_PACKETS: usize = 1024;
/// Max bytes queued between `RakConnection::send` and the session task.
pub const SEND_QUEUE_BYTES: usize = 16 * 1024 * 1024;
/// The session stops pulling new packets from the send queue while this many bytes
/// of frames are already waiting for window space.
pub const PENDING_HIGH_WATER: usize = 1024 * 1024;
/// Complete packets queued towards the application; overflow closes the session.
pub const RECV_QUEUE_PACKETS: usize = 4096;
/// Bytes of complete packets queued towards the application; overflow closes the session
/// (`CloseReason::ReceiveQueueFull`). The packet-count bound alone would let a session that
/// nobody reads buffer `RECV_QUEUE_PACKETS` times the largest packet.
pub const RECV_QUEUE_BYTES: usize = 8 * 1024 * 1024;
/// Raw datagrams queued from the listener socket to one session; overflow is dropped.
pub const SESSION_INBOUND_QUEUE: usize = 512;

/// Session housekeeping period (ACK/NACK flush, resend check, timeouts).
pub const TICK: Duration = Duration::from_millis(20);
/// Delay before a gap in datagram numbers is reported with a NACK.
pub const NACK_DELAY: Duration = Duration::from_millis(40);
/// Interval of our connected pings.
pub const PING_INTERVAL: Duration = Duration::from_secs(1);
/// No datagram from the peer for this long closes the session.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
/// A session that has not completed the connection handshake within this is dropped.
pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// After `close()`, unacknowledged data is given at most this long to drain.
pub const CLOSE_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);
/// Retransmission timeout bounds; backoff doubles per attempt up to `MAX_RTO`.
pub const MIN_RTO: Duration = Duration::from_millis(150);
pub const INITIAL_RTO: Duration = Duration::from_millis(500);
pub const MAX_RTO: Duration = Duration::from_secs(3);

/// Sessions (handshaking + connected) per listener.
pub const DEFAULT_MAX_SESSIONS: usize = 1024;
/// Sessions per source IP (IPv6 addresses count per /64, see `listener`).
pub const DEFAULT_MAX_SESSIONS_PER_IP: usize = 10;
/// Sessions that have not completed the RakNet connection handshake yet, in total. Keeps
/// half-open sockets from holding every slot while real players are turned away.
pub const DEFAULT_MAX_HANDSHAKING: usize = 256;
/// Connections completed but not yet taken by `accept()`.
pub const ACCEPT_BACKLOG: usize = 64;
/// Longest advertisement (pong payload) accepted by `set_advertisement`.
/// Bounds the amplification factor of an unconnected ping (33 bytes in).
pub const MAX_ADVERTISEMENT_LEN: usize = 600;
/// Unconnected pings per source IP: bucket size and refill rate.
pub const PING_BURST: f64 = 10.0;
pub const PING_REFILL_PER_SEC: f64 = 5.0;
/// Entries in the per-IP ping limiter; when full, pings from addresses without an entry share
/// one global bucket instead.
pub const RATE_TABLE_MAX: usize = 8192;
/// Global bucket for pings that find the per-IP table full: bucket size and refill rate. At
/// most `PING_GLOBAL_REFILL_PER_SEC` pongs per second leave for such addresses, so a spoofed
/// flood cannot hide the server from the list for honest pings, and cannot amplify either.
pub const PING_GLOBAL_BURST: f64 = 50.0;
pub const PING_GLOBAL_REFILL_PER_SEC: f64 = 100.0;
/// Cookie keys rotate this often; the previous key stays valid for one more period.
pub const COOKIE_ROTATE: Duration = Duration::from_secs(5);
/// How long `shutdown()` waits for sessions to say goodbye.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

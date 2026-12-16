use thiserror::Error;

/// Errors from listener and client setup.
#[derive(Debug, Error)]
pub enum RakError {
    #[error("socket error: {0}")]
    Io(#[from] std::io::Error),
    #[error("advertisement of {0} bytes exceeds the {max} byte limit", max = crate::limits::MAX_ADVERTISEMENT_LEN)]
    AdvertisementTooLarge(usize),
    #[error("listener is shut down")]
    Closed,
    #[error("handshake with server failed: {0}")]
    Handshake(&'static str),
}

/// Why `RakConnection::send` refused a packet. The packet was not queued.
#[derive(Debug, Error, PartialEq, Eq, Clone, Copy)]
pub enum SendError {
    /// The packet would need more than `MAX_SPLIT_COUNT` fragments (or is empty).
    #[error("packet is empty or too large for this connection")]
    TooLarge,
    /// The send queue is full: the peer is not keeping up. Disconnect it.
    #[error("send queue is full")]
    QueueFull,
    /// The connection is closed or closing.
    #[error("connection is closed")]
    Closed,
    /// Ordering channel out of range (0..32).
    #[error("invalid ordering channel")]
    InvalidChannel,
}

/// Why a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// Closed locally with `close()` (or the handle was dropped).
    Local,
    /// The peer sent a disconnect notification.
    PeerDisconnected,
    /// No datagrams from the peer within the idle timeout.
    TimedOut,
    /// The connection handshake did not complete in time.
    HandshakeTimedOut,
    /// A reliable packet was never acknowledged despite many retransmissions.
    Unreachable,
    /// The peer exceeded a resource limit or broke the protocol.
    ProtocolViolation,
    /// The application did not drain received packets fast enough.
    ReceiveQueueFull,
    /// The listener shut down.
    ListenerShutdown,
    /// A newer connection from the same address replaced this one.
    Replaced,
}

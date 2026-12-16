//! Server side of RakNet (protocol 11) for Minecraft Bedrock Edition, on tokio UDP.
//!
//! # Task model
//!
//! One UDP socket is shared by every session. A single *listener task* reads it: it answers
//! offline messages itself (ping/pong, MTU negotiation, cookie handshake; all stateless apart
//! from per-IP ping buckets and rotating cookie keys) and forwards datagrams of established
//! sessions over a bounded channel to that session's task. Each session runs in its own task
//! that exclusively owns a sans-io [`core::Core`] (framing, reliability, ordering, splitting,
//! ACK/NACK, retransmission, handshake) and writes straight to the shared socket. Compared with
//! one big event loop this isolates sessions from each other and needs no locks around session
//! state; compared with a socket per session it keeps one well-known UDP port. The
//! reliability core never touches sockets or clocks, so it is tested with a simulated lossy
//! link, and the same code backs the bundled [`client`].
//!
//! # Framing handed to the application
//!
//! [`RakConnection::recv`] yields one complete, in-order application packet per call, with
//! RakNet control messages (ping/pong, handshake, disconnect) consumed internally. Packets are
//! passed through unchanged, so Bedrock game packets still start with the `0xFE` byte; the
//! frontend decides what to do with it. Sending is symmetric: `send` takes the bytes to put
//! on the wire, including `0xFE`, normally with [`Reliability::ReliableOrdered`].
//!
//! # Limits
//!
//! Every bound on peer-controlled state is a named constant in [`limits`].

#![forbid(unsafe_code)]

mod ack;
pub mod client;
mod conn;
mod core;
mod error;
mod frame;
pub mod limits;
mod listener;
mod session;
mod split;
mod window;
mod wire;

pub use conn::RakConnection;
pub use error::{CloseReason, RakError, SendError};
pub use frame::Reliability;
pub use listener::{RakConfig, RakListener, source_key};

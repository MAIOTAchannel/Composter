//! Packets of the connection handshake: network settings, login, play status, disconnect.

use super::PacketBody;
use crate::batch::Compression;
use crate::codec::{Reader, Writer};
use crate::error::Result;
use crate::version::ProtocolVersion;

/// First packet of a connection (client to server). The protocol number is *big-endian*.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestNetworkSettings {
    pub client_protocol: i32,
}

impl PacketBody for RequestNetworkSettings {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.i32_be(self.client_protocol);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            client_protocol: r.i32_be()?,
        })
    }
}

/// 2259 adds a recovery profile for the SCTP transport (NetherNet); irrelevant over RakNet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SctpRecoveryProfile {
    #[default]
    Default = 0,
    Fast = 1,
    Balanced = 2,
}

impl SctpRecoveryProfile {
    fn from_u8(v: u8) -> Result<Self> {
        match v {
            0 => Ok(Self::Default),
            1 => Ok(Self::Fast),
            2 => Ok(Self::Balanced),
            other => Err(crate::error::ProtocolError::InvalidValue {
                what: "SCTP recovery profile",
                value: i64::from(other),
            }),
        }
    }
}

/// Server answer to [`RequestNetworkSettings`]: the compression to use from now on.
#[derive(Debug, Clone, PartialEq)]
pub struct NetworkSettings {
    /// Batches smaller than this are sent with the "not compressed" marker.
    pub compression_threshold: u16,
    /// See [`Compression::network_id`].
    pub compression_algorithm: u16,
    pub client_throttle: bool,
    pub client_throttle_threshold: u8,
    pub client_throttle_scalar: f32,
    /// Only on the wire from 2259.
    pub sctp_recovery_profile: SctpRecoveryProfile,
}

impl NetworkSettings {
    /// Flate compression above 256 bytes, no client throttling.
    pub fn new(algorithm: Compression, threshold: u16) -> Self {
        Self {
            compression_threshold: threshold,
            compression_algorithm: algorithm.network_id(),
            client_throttle: false,
            client_throttle_threshold: 0,
            client_throttle_scalar: 0.0,
            sctp_recovery_profile: SctpRecoveryProfile::Default,
        }
    }

    pub fn compression(&self) -> Option<Compression> {
        Compression::from_network_id(self.compression_algorithm)
    }
}

impl PacketBody for NetworkSettings {
    fn encode(&self, w: &mut Writer, v: ProtocolVersion) -> Result<()> {
        w.u16(self.compression_threshold);
        w.u16(self.compression_algorithm);
        w.bool(self.client_throttle);
        w.u8(self.client_throttle_threshold);
        w.f32(self.client_throttle_scalar);
        if v.at_least(ProtocolVersion::V2259) {
            w.u8(self.sctp_recovery_profile as u8);
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, v: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            compression_threshold: r.u16()?,
            compression_algorithm: r.u16()?,
            client_throttle: r.bool()?,
            client_throttle_threshold: r.u8()?,
            client_throttle_scalar: r.f32()?,
            sctp_recovery_profile: if v.at_least(ProtocolVersion::V2259) {
                SctpRecoveryProfile::from_u8(r.u8()?)?
            } else {
                SctpRecoveryProfile::Default
            },
        })
    }
}

/// The login request. `connection_request` is parsed by [`crate::login`].
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub client_protocol: i32,
    pub connection_request: Vec<u8>,
}

// The request holds the client's tokens: only its size is ever printed.
impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("client_protocol", &self.client_protocol)
            .field("connection_request_len", &self.connection_request.len())
            .finish()
    }
}

impl PacketBody for Login {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.i32_be(self.client_protocol);
        w.byte_slice(&self.connection_request);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            client_protocol: r.i32_be()?,
            connection_request: r.byte_slice()?.to_vec(),
        })
    }
}

/// `PlayStatus` values.
pub mod play_status {
    pub const LOGIN_SUCCESS: i32 = 0;
    pub const LOGIN_FAILED_CLIENT: i32 = 1;
    pub const LOGIN_FAILED_SERVER: i32 = 2;
    /// "Player spawn": the client may leave the loading screen once it has the chunks around it.
    pub const PLAYER_SPAWN: i32 = 3;
    pub const LOGIN_FAILED_INVALID_TENANT: i32 = 4;
    pub const LOGIN_FAILED_VANILLA_EDU: i32 = 5;
    pub const LOGIN_FAILED_EDU_VANILLA: i32 = 6;
    pub const LOGIN_FAILED_SERVER_FULL: i32 = 7;
}

/// Big-endian status code, see [`play_status`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayStatus {
    pub status: i32,
}

impl PacketBody for PlayStatus {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.i32_be(self.status);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            status: r.i32_be()?,
        })
    }
}

/// Starts encryption; the payload is a JWT ([`crate::encryption::server_handshake`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerToClientHandshake {
    pub jwt: Vec<u8>,
}

impl PacketBody for ServerToClientHandshake {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.byte_slice(&self.jwt);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            jwt: r.byte_slice()?.to_vec(),
        })
    }
}

/// Client acknowledgement of the encryption handshake; empty body.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClientToServerHandshake;

impl PacketBody for ClientToServerHandshake {
    fn encode(&self, _: &mut Writer, _: ProtocolVersion) -> Result<()> {
        Ok(())
    }
    fn decode(_: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self)
    }
}

/// Common `Disconnect` reasons (the full enum has ~150 entries).
pub mod disconnect_reason {
    pub const UNKNOWN: i32 = 0;
    pub const NO_PERMISSIONS: i32 = 2;
    pub const SERVER_FULL: i32 = 25;
    pub const OUTDATED_SERVER: i32 = 34;
    pub const OUTDATED_CLIENT: i32 = 35;
    pub const TIMEOUT: i32 = 32;
    pub const NOT_ALLOWED: i32 = 45;
    pub const NOT_AUTHENTICATED: i32 = 46;
    pub const KICKED: i32 = 55;
    pub const SHUTDOWN: i32 = 68;
    pub const BAD_PACKET: i32 = 90;
    pub const INVALID_NAME: i32 = 143;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disconnect {
    pub reason: i32,
    /// Skip the disconnect screen entirely (the messages are then not on the wire).
    pub hide_disconnection_screen: bool,
    pub message: String,
    pub filtered_message: String,
}

impl Disconnect {
    pub fn new(reason: i32, message: impl Into<String>) -> Self {
        Self {
            reason,
            hide_disconnection_screen: false,
            message: message.into(),
            filtered_message: String::new(),
        }
    }
}

impl PacketBody for Disconnect {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.reason);
        w.var_u32(u32::from(self.hide_disconnection_screen));
        if !self.hide_disconnection_screen {
            w.string(&self.message);
            w.string(&self.filtered_message);
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let reason = r.var_i32()?;
        let hide = r.var_u32()? != 0;
        let (message, filtered_message) = if hide {
            (String::new(), String::new())
        } else {
            (r.string()?, r.string()?)
        };
        Ok(Self {
            reason,
            hide_disconnection_screen: hide,
            message,
            filtered_message,
        })
    }
}

/// Client tells whether it supports the chunk blob cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientCacheStatus {
    pub enabled: bool,
}

impl PacketBody for ClientCacheStatus {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.bool(self.enabled);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self { enabled: r.bool()? })
    }
}

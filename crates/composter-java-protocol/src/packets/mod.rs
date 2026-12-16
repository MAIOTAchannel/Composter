//! Typed packets. Every packet implements [`Encode`] + [`Decode`] and [`Packet`].

use crate::codec::{Decode, DecodeResult, Encode, EncodeResult};
use crate::frame::{FrameEncoder, FrameError};

/// Connection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Handshake,
    Status,
    Login,
    Configuration,
    Play,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Clientbound,
    Serverbound,
}

/// A packet with a fixed ID in a fixed state and direction.
pub trait Packet: Encode + Decode {
    const ID: i32;
    const STATE: State;
    const DIRECTION: Direction;

    fn to_body(&self) -> EncodeResult<Vec<u8>> {
        self.encode_to_vec()
    }

    fn from_body(body: &[u8]) -> DecodeResult<Self> {
        Self::decode_exact(body)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error(transparent)]
    Encode(#[from] crate::codec::EncodeError),
    #[error(transparent)]
    Frame(#[from] FrameError),
}

/// Encode `packet` and append its frame to `out`.
pub fn write_packet<P: Packet>(
    packet: &P,
    encoder: &mut FrameEncoder,
    out: &mut bytes::BytesMut,
) -> Result<(), SendError> {
    let body = packet.to_body()?;
    encoder.encode(P::ID, &body, out)?;
    Ok(())
}

macro_rules! packet {
    ($ty:ty, $state:ident, $dir:ident, $($id:ident)::+) => {
        impl $crate::packets::Packet for $ty {
            const ID: i32 = $crate::generated::packet_ids::$($id)::+;
            const STATE: $crate::packets::State = $crate::packets::State::$state;
            const DIRECTION: $crate::packets::Direction = $crate::packets::Direction::$dir;
        }
    };
}

/// Packet without a body.
macro_rules! unit_packet {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub struct $name;
        impl $crate::codec::Encode for $name {
            fn encode(&self, _out: &mut Vec<u8>) -> $crate::codec::EncodeResult {
                Ok(())
            }
        }
        impl $crate::codec::Decode for $name {
            fn decode(_r: &mut $crate::codec::Reader<'_>) -> $crate::codec::DecodeResult<Self> {
                Ok($name)
            }
        }
    };
}

/// `long id` keep-alive.
macro_rules! keep_alive {
    () => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct KeepAlive {
            pub id: i64,
        }
        impl $crate::codec::Encode for KeepAlive {
            fn encode(&self, out: &mut Vec<u8>) -> $crate::codec::EncodeResult {
                $crate::codec::WriteExt::put_i64(out, self.id);
                Ok(())
            }
        }
        impl $crate::codec::Decode for KeepAlive {
            fn decode(r: &mut $crate::codec::Reader<'_>) -> $crate::codec::DecodeResult<Self> {
                Ok(KeepAlive { id: r.i64()? })
            }
        }
    };
}

/// Disconnect with a component reason (NBT on the wire).
macro_rules! disconnect {
    () => {
        #[derive(Debug, Clone, PartialEq)]
        pub struct Disconnect {
            pub reason: $crate::codec::Component,
        }
        impl $crate::codec::Encode for Disconnect {
            fn encode(&self, out: &mut Vec<u8>) -> $crate::codec::EncodeResult {
                self.reason.encode(out)
            }
        }
        impl $crate::codec::Decode for Disconnect {
            fn decode(r: &mut $crate::codec::Reader<'_>) -> $crate::codec::DecodeResult<Self> {
                Ok(Disconnect {
                    reason: <$crate::codec::Component as $crate::codec::Decode>::decode(r)?,
                })
            }
        }
    };
}

/// Custom payload: channel identifier followed by the remaining bytes (no length prefix).
macro_rules! custom_payload {
    ($max:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct CustomPayload {
            pub channel: $crate::codec::Identifier,
            pub data: Vec<u8>,
        }
        impl CustomPayload {
            pub const MAX_DATA: usize = $max;
            /// The `minecraft:brand` payload (a single string).
            pub fn brand(brand: &str) -> $crate::codec::EncodeResult<Self> {
                let mut data = Vec::new();
                $crate::codec::WriteExt::put_string(&mut data, brand, $crate::codec::MAX_STRING)?;
                Ok(CustomPayload {
                    channel: $crate::codec::Identifier::minecraft("brand"),
                    data,
                })
            }
            /// Parse the payload as a brand string if the channel is `minecraft:brand`.
            pub fn as_brand(&self) -> Option<String> {
                if self.channel.as_str() != "minecraft:brand" {
                    return None;
                }
                $crate::codec::Reader::new(&self.data)
                    .string($crate::codec::MAX_STRING)
                    .ok()
            }
        }
        impl $crate::codec::Encode for CustomPayload {
            fn encode(&self, out: &mut Vec<u8>) -> $crate::codec::EncodeResult {
                if self.data.len() > Self::MAX_DATA {
                    return Err($crate::codec::EncodeError::LengthTooLarge {
                        len: self.data.len(),
                        max: Self::MAX_DATA,
                    });
                }
                self.channel.encode(out)?;
                out.extend_from_slice(&self.data);
                Ok(())
            }
        }
        impl $crate::codec::Decode for CustomPayload {
            fn decode(r: &mut $crate::codec::Reader<'_>) -> $crate::codec::DecodeResult<Self> {
                let channel = <$crate::codec::Identifier as $crate::codec::Decode>::decode(r)?;
                if r.remaining() > Self::MAX_DATA {
                    return Err($crate::codec::DecodeError::LengthTooLarge {
                        len: r.remaining(),
                        max: Self::MAX_DATA,
                    });
                }
                Ok(CustomPayload {
                    channel,
                    data: r.take_rest().to_vec(),
                })
            }
        }
    };
}

/// `cookie_request`: the key of the cookie the server wants from the client.
macro_rules! cookie_request {
    () => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct CookieRequest {
            pub key: $crate::codec::Identifier,
        }
        impl $crate::codec::Encode for CookieRequest {
            fn encode(&self, out: &mut Vec<u8>) -> $crate::codec::EncodeResult {
                self.key.encode(out)
            }
        }
        impl $crate::codec::Decode for CookieRequest {
            fn decode(r: &mut $crate::codec::Reader<'_>) -> $crate::codec::DecodeResult<Self> {
                Ok(CookieRequest {
                    key: <$crate::codec::Identifier as $crate::codec::Decode>::decode(r)?,
                })
            }
        }
    };
}

/// `store_cookie`: the client keeps `payload` (at most 5120 bytes) under `key`.
macro_rules! store_cookie {
    () => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct StoreCookie {
            pub key: $crate::codec::Identifier,
            pub payload: Vec<u8>,
        }
        impl StoreCookie {
            pub const MAX_PAYLOAD: usize = 5120;
        }
        impl $crate::codec::Encode for StoreCookie {
            fn encode(&self, out: &mut Vec<u8>) -> $crate::codec::EncodeResult {
                self.key.encode(out)?;
                $crate::codec::WriteExt::put_byte_array(out, &self.payload, Self::MAX_PAYLOAD)
            }
        }
        impl $crate::codec::Decode for StoreCookie {
            fn decode(r: &mut $crate::codec::Reader<'_>) -> $crate::codec::DecodeResult<Self> {
                Ok(StoreCookie {
                    key: <$crate::codec::Identifier as $crate::codec::Decode>::decode(r)?,
                    payload: r.byte_array(Self::MAX_PAYLOAD)?,
                })
            }
        }
    };
}

/// `cookie_response`: the client's answer to a `cookie_request`; no payload means it has no such cookie.
macro_rules! cookie_response {
    () => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct CookieResponse {
            pub key: $crate::codec::Identifier,
            pub payload: Option<Vec<u8>>,
        }
        impl CookieResponse {
            pub const MAX_PAYLOAD: usize = 5120;
        }
        impl $crate::codec::Encode for CookieResponse {
            fn encode(&self, out: &mut Vec<u8>) -> $crate::codec::EncodeResult {
                self.key.encode(out)?;
                $crate::codec::WriteExt::put_bool(out, self.payload.is_some());
                if let Some(payload) = &self.payload {
                    $crate::codec::WriteExt::put_byte_array(out, payload, Self::MAX_PAYLOAD)?;
                }
                Ok(())
            }
        }
        impl $crate::codec::Decode for CookieResponse {
            fn decode(r: &mut $crate::codec::Reader<'_>) -> $crate::codec::DecodeResult<Self> {
                let key = <$crate::codec::Identifier as $crate::codec::Decode>::decode(r)?;
                let payload = if r.bool()? {
                    Some(r.byte_array(Self::MAX_PAYLOAD)?)
                } else {
                    None
                };
                Ok(CookieResponse { key, payload })
            }
        }
    };
}

mod common;
pub mod configuration;
pub mod handshake;
pub mod login;
pub mod play;
pub mod status;

mod dispatch;

pub use common::{ClientInformation, KnownPack};
pub use dispatch::{ServerboundPacket, decode_serverbound};

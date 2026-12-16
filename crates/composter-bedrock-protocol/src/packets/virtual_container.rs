//! 2259 virtual screens. See Mojang v1.26.70 VirtualContainer{Open,Close}PacketPayload.
//! The window id routes item changes; the separate nonzero session id prevents a
//! late close from referring to a new screen that reused a window id.
use super::{ItemInstance, PacketBody};
use crate::codec::{Reader, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;

const MAX_SLOTS: usize = 54;
pub const VIRTUAL_TITLE_LIMIT: usize = 256;

fn session(id: u64) -> Result<u64> {
    if id == 0 {
        return Err(ProtocolError::InvalidValue {
            what: "virtual session",
            value: 0,
        });
    }
    Ok(id)
}

fn capacity(n: usize) -> Result<()> {
    if !(1..=MAX_SLOTS).contains(&n) {
        return Err(ProtocolError::InvalidValue {
            what: "virtual slot count",
            value: n as i64,
        });
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualContainerOpen {
    pub window_id: u8,
    pub session_id: u64,
    pub title: String,
    pub slots: Vec<ItemInstance>,
}

impl PacketBody for VirtualContainerOpen {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        capacity(self.slots.len())?;
        if self.title.len() > VIRTUAL_TITLE_LIMIT {
            return Err(ProtocolError::TooLarge {
                what: "virtual title",
                len: self.title.len(),
                max: VIRTUAL_TITLE_LIMIT,
            });
        }
        w.u8(self.window_id);
        w.var_u64(session(self.session_id)?);
        w.string(&self.title);
        w.array_with(&self.slots, |w, item| item.encode(w));
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let window_id = r.u8()?;
        let session_id = session(r.var_u64()?)?;
        let title = r.string_max(VIRTUAL_TITLE_LIMIT)?;
        let n = r.count(1)?;
        capacity(n)?;
        let slots = (0..n)
            .map(|_| ItemInstance::decode(r))
            .collect::<Result<_>>()?;
        Ok(Self {
            window_id,
            session_id,
            title,
            slots,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum VirtualCloseCause {
    Unknown = 0,
    UserClosed = 1,
    ServerRequested = 2,
    UserBusy = 3,
    ClientNotReady = 4,
    InvalidContents = 5,
    UiCreationFailed = 6,
    UiCancelled = 7,
}

impl VirtualCloseCause {
    fn read(raw: u8) -> Result<Self> {
        Ok(match raw {
            0 => Self::Unknown,
            1 => Self::UserClosed,
            2 => Self::ServerRequested,
            3 => Self::UserBusy,
            4 => Self::ClientNotReady,
            5 => Self::InvalidContents,
            6 => Self::UiCreationFailed,
            7 => Self::UiCancelled,
            _ => {
                return Err(ProtocolError::InvalidValue {
                    what: "virtual close cause",
                    value: raw.into(),
                });
            }
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualContainerClose {
    Request {
        session_id: u64,
    },
    Closed {
        session_id: u64,
        cause: VirtualCloseCause,
    },
    Confirmed {
        session_id: u64,
    },
}

impl PacketBody for VirtualContainerClose {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        let (id, kind, cause) = match *self {
            Self::Request { session_id } => (session_id, 0, VirtualCloseCause::ServerRequested),
            Self::Closed { session_id, cause } => (session_id, 1, cause),
            Self::Confirmed { session_id } => (session_id, 2, VirtualCloseCause::Unknown),
        };
        w.var_u64(session(id)?);
        w.u8(kind);
        w.u8(cause as u8);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let session_id = session(r.var_u64()?)?;
        let kind = r.u8()?;
        let cause = VirtualCloseCause::read(r.u8()?)?;
        match (kind, cause) {
            (0, VirtualCloseCause::ServerRequested) => Ok(Self::Request { session_id }),
            (1, cause) => Ok(Self::Closed { session_id, cause }),
            (2, VirtualCloseCause::Unknown) => Ok(Self::Confirmed { session_id }),
            _ => Err(ProtocolError::InvalidValue {
                what: "virtual close kind/cause",
                value: kind.into(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packets::Packet;
    const V2225: ProtocolVersion = ProtocolVersion::V2225;
    const V2259: ProtocolVersion = ProtocolVersion::V2259;

    #[test]
    fn virtual_screen_wire_order_and_limits() {
        let mut open = VirtualContainerOpen {
            session_id: 129,
            window_id: 4,
            title: "A".into(),
            slots: vec![ItemInstance::AIR],
        };
        let packet = Packet::from(open.clone());
        assert!(matches!(
            packet.encode(V2225),
            Err(ProtocolError::UnsupportedPacket(_, 2225))
        ));
        let bytes = packet.encode(V2259).unwrap();
        assert_eq!(&bytes[..8], &[0xee, 2, 4, 0x81, 1, 1, b'A', 1]);
        assert!(matches!(
            Packet::decode(&bytes, V2225).unwrap().1,
            Packet::Unknown { id: 366, .. }
        ));
        for n in [0, 55] {
            open.slots = vec![ItemInstance::AIR; n];
            assert!(Packet::from(open.clone()).encode(V2259).is_err());
        }
        open.slots = vec![ItemInstance::AIR; 54];
        open.title = "x".repeat(256);
        assert!(Packet::from(open.clone()).encode(V2259).is_ok());
        open.title.push('x');
        assert!(Packet::from(open).encode(V2259).is_err());
        for (kind, cause) in [(0, 2), (1, 1), (1, 5), (2, 0)] {
            let raw = [0xef, 2, 1, kind, cause];
            assert_eq!(
                Packet::decode(&raw, V2259)
                    .unwrap()
                    .1
                    .encode(V2259)
                    .unwrap(),
                raw
            );
        }
        for raw in [
            [0xef, 2, 0, 1, 1],
            [0xef, 2, 1, 0, 1],
            [0xef, 2, 1, 1, 8],
            [0xef, 2, 1, 2, 2],
        ] {
            assert!(Packet::decode(&raw, V2259).is_err());
        }
    }
}

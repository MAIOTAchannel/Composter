//! Byte-level codecs for RakNet offline (unconnected) messages and shared primitives.
//! All multi-byte integers are big endian except 24-bit values, which are little endian.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::limits::{IP_UDP_OVERHEAD, MIN_MTU, PROTOCOL_VERSION};

/// The 16-byte "offline message data ID" present in every unconnected message.
pub const MAGIC: [u8; 16] = [
    0x00, 0xff, 0xff, 0x00, 0xfe, 0xfe, 0xfe, 0xfe, 0xfd, 0xfd, 0xfd, 0xfd, 0x12, 0x34, 0x56, 0x78,
];

pub mod id {
    pub const CONNECTED_PING: u8 = 0x00;
    pub const UNCONNECTED_PING: u8 = 0x01;
    pub const UNCONNECTED_PING_OPEN: u8 = 0x02;
    pub const CONNECTED_PONG: u8 = 0x03;
    pub const DETECT_LOST_CONNECTIONS: u8 = 0x04;
    pub const OPEN_CONNECTION_REQUEST_1: u8 = 0x05;
    pub const OPEN_CONNECTION_REPLY_1: u8 = 0x06;
    pub const OPEN_CONNECTION_REQUEST_2: u8 = 0x07;
    pub const OPEN_CONNECTION_REPLY_2: u8 = 0x08;
    pub const CONNECTION_REQUEST: u8 = 0x09;
    pub const CONNECTION_REQUEST_ACCEPTED: u8 = 0x10;
    pub const NEW_INCOMING_CONNECTION: u8 = 0x13;
    pub const DISCONNECT_NOTIFICATION: u8 = 0x15;
    pub const INCOMPATIBLE_PROTOCOL_VERSION: u8 = 0x19;
    pub const UNCONNECTED_PONG: u8 = 0x1c;
}

pub const MASK24: u32 = 0x00ff_ffff;

pub fn read_u24(b: &[u8]) -> u32 {
    u32::from(b[0]) | (u32::from(b[1]) << 8) | (u32::from(b[2]) << 16)
}

pub fn write_u24(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&[v as u8, (v >> 8) as u8, (v >> 16) as u8]);
}

fn be_u16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
fn be_i64(b: &[u8]) -> i64 {
    i64::from_be_bytes(b[..8].try_into().expect("length checked by caller"))
}

/// Encoded size of an address: 7 bytes for IPv4, 29 for IPv6.
#[cfg(test)]
pub fn addr_len(addr: &SocketAddr) -> usize {
    if addr.is_ipv4() { 7 } else { 29 }
}

/// IPv4: `04, !a, !b, !c, !d, port`. IPv6: `06, af(u16 LE = 23), port, flowinfo(4), ip(16), scope(4)`.
pub fn put_addr(out: &mut Vec<u8>, addr: &SocketAddr) {
    match addr {
        SocketAddr::V4(a) => {
            out.push(4);
            out.extend(a.ip().octets().map(|o| !o));
            out.extend_from_slice(&a.port().to_be_bytes());
        }
        SocketAddr::V6(a) => {
            out.push(6);
            out.extend_from_slice(&23u16.to_le_bytes());
            out.extend_from_slice(&a.port().to_be_bytes());
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&a.ip().octets());
            out.extend_from_slice(&a.scope_id().to_le_bytes());
        }
    }
}

/// An unspecified placeholder address as written by RakNet in unused system-address slots.
pub fn put_placeholder_addr(out: &mut Vec<u8>) {
    out.extend_from_slice(&[4, 255, 255, 255, 255, 0, 0]);
}

/// Parses an address, returning it and its encoded length.
pub fn read_addr(b: &[u8]) -> Option<(SocketAddr, usize)> {
    match *b.first()? {
        0 | 4 => {
            if b.len() < 7 {
                return None;
            }
            let ip = Ipv4Addr::new(!b[1], !b[2], !b[3], !b[4]);
            Some((SocketAddr::new(IpAddr::V4(ip), be_u16(&b[5..])), 7))
        }
        _ => {
            if b.len() < 29 {
                return None;
            }
            let mut o = [0u8; 16];
            o.copy_from_slice(&b[9..25]);
            Some((
                SocketAddr::new(IpAddr::V6(Ipv6Addr::from(o)), be_u16(&b[3..])),
                29,
            ))
        }
    }
}

/// A parsed unconnected message addressed to the server.
#[derive(Debug, PartialEq, Eq)]
pub enum Offline {
    Ping {
        time: i64,
    },
    /// `mtu` is derived from the datagram's own length (the client pads it to probe the path).
    Request1 {
        protocol: u8,
        mtu: u16,
    },
    Request2 {
        cookie: Option<u32>,
        mtu: u16,
        guid: i64,
    },
}

/// Parses an offline message. Returns `None` for anything malformed, with a wrong magic, or
/// unknown; the caller drops those silently.
pub fn parse_offline(b: &[u8], expect_cookie: bool) -> Option<Offline> {
    let (&kind, rest) = b.split_first()?;
    match kind {
        id::UNCONNECTED_PING | id::UNCONNECTED_PING_OPEN => {
            // time(8) magic(16) guid(8)
            if rest.len() < 32 || rest[8..24] != MAGIC {
                return None;
            }
            Some(Offline::Ping { time: be_i64(rest) })
        }
        id::OPEN_CONNECTION_REQUEST_1 => {
            // magic(16) protocol(1) padding...
            if rest.len() < 17 || rest[..16] != MAGIC {
                return None;
            }
            let mtu = u16::try_from(b.len() + usize::from(IP_UDP_OVERHEAD)).unwrap_or(u16::MAX);
            Some(Offline::Request1 {
                protocol: rest[16],
                mtu,
            })
        }
        id::OPEN_CONNECTION_REQUEST_2 => {
            // magic(16) [cookie(4) security(1)] server_addr mtu(2) guid(8)
            if rest.len() < 16 || rest[..16] != MAGIC {
                return None;
            }
            let mut p = &rest[16..];
            let cookie = if expect_cookie {
                if p.len() < 5 {
                    return None;
                }
                let c = u32::from_be_bytes(p[..4].try_into().ok()?);
                p = &p[5..];
                Some(c)
            } else {
                None
            };
            let (_, n) = read_addr(p)?;
            p = &p[n..];
            if p.len() < 10 {
                return None;
            }
            Some(Offline::Request2 {
                cookie,
                mtu: be_u16(p),
                guid: be_i64(&p[2..]),
            })
        }
        _ => None,
    }
}

pub fn encode_unconnected_pong(time: i64, guid: i64, advertisement: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(35 + advertisement.len());
    v.push(id::UNCONNECTED_PONG);
    v.extend_from_slice(&time.to_be_bytes());
    v.extend_from_slice(&guid.to_be_bytes());
    v.extend_from_slice(&MAGIC);
    v.extend_from_slice(&(advertisement.len() as u16).to_be_bytes());
    v.extend_from_slice(advertisement);
    v
}

pub fn encode_reply1(guid: i64, cookie: Option<u32>, mtu: u16) -> Vec<u8> {
    let mut v = vec![id::OPEN_CONNECTION_REPLY_1];
    v.extend_from_slice(&MAGIC);
    v.extend_from_slice(&guid.to_be_bytes());
    match cookie {
        Some(c) => {
            v.push(1);
            v.extend_from_slice(&c.to_be_bytes());
        }
        None => v.push(0),
    }
    v.extend_from_slice(&mtu.to_be_bytes());
    v
}

pub fn encode_reply2(guid: i64, client: &SocketAddr, mtu: u16) -> Vec<u8> {
    let mut v = vec![id::OPEN_CONNECTION_REPLY_2];
    v.extend_from_slice(&MAGIC);
    v.extend_from_slice(&guid.to_be_bytes());
    put_addr(&mut v, client);
    v.extend_from_slice(&mtu.to_be_bytes());
    v.push(0); // encryption disabled
    v
}

pub fn encode_incompatible(guid: i64) -> Vec<u8> {
    let mut v = vec![id::INCOMPATIBLE_PROTOCOL_VERSION, PROTOCOL_VERSION];
    v.extend_from_slice(&MAGIC);
    v.extend_from_slice(&guid.to_be_bytes());
    v
}

/// Client-side encoders/decoders (used by the bundled client and tests).
pub fn encode_request1(mtu: u16) -> Vec<u8> {
    let len = usize::from(mtu.max(MIN_MTU)) - usize::from(IP_UDP_OVERHEAD);
    let mut v = vec![0u8; len];
    v[0] = id::OPEN_CONNECTION_REQUEST_1;
    v[1..17].copy_from_slice(&MAGIC);
    v[17] = PROTOCOL_VERSION;
    v
}

pub fn encode_request2(cookie: Option<u32>, server: &SocketAddr, mtu: u16, guid: i64) -> Vec<u8> {
    let mut v = vec![id::OPEN_CONNECTION_REQUEST_2];
    v.extend_from_slice(&MAGIC);
    if let Some(c) = cookie {
        v.extend_from_slice(&c.to_be_bytes());
        v.push(0);
    }
    put_addr(&mut v, server);
    v.extend_from_slice(&mtu.to_be_bytes());
    v.extend_from_slice(&guid.to_be_bytes());
    v
}

/// Parsed open connection reply 1: `(server guid, cookie, mtu)`.
pub fn parse_reply1(b: &[u8]) -> Option<(i64, Option<u32>, u16)> {
    if b.first() != Some(&id::OPEN_CONNECTION_REPLY_1) || b.len() < 28 || b[1..17] != MAGIC {
        return None;
    }
    let guid = be_i64(&b[17..]);
    if b[25] != 0 {
        if b.len() < 32 {
            return None;
        }
        Some((
            guid,
            Some(u32::from_be_bytes(b[26..30].try_into().ok()?)),
            be_u16(&b[30..]),
        ))
    } else {
        Some((guid, None, be_u16(&b[26..])))
    }
}

/// Parsed open connection reply 2: `(server guid, mtu)`.
pub fn parse_reply2(b: &[u8]) -> Option<(i64, u16)> {
    if b.first() != Some(&id::OPEN_CONNECTION_REPLY_2) || b.len() < 25 || b[1..17] != MAGIC {
        return None;
    }
    let guid = be_i64(&b[17..]);
    let (_, n) = read_addr(&b[25..])?;
    let rest = &b[25 + n..];
    if rest.len() < 3 {
        return None;
    }
    Some((guid, be_u16(rest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v4() -> SocketAddr {
        "192.168.1.20:19132".parse().unwrap()
    }

    #[test]
    fn addr_roundtrip_v4_v6() {
        for a in [v4(), "[2001:db8::1]:4000".parse().unwrap()] {
            let mut b = Vec::new();
            put_addr(&mut b, &a);
            assert_eq!(b.len(), addr_len(&a));
            assert_eq!(read_addr(&b), Some((a, b.len())));
        }
    }

    #[test]
    fn addr_v4_wire_bytes() {
        let mut b = Vec::new();
        put_addr(&mut b, &v4());
        assert_eq!(b, [4, !192, !168, !1, !20, 0x4a, 0xbc]);
    }

    #[test]
    fn addr_truncated_rejected() {
        let mut b = Vec::new();
        put_addr(&mut b, &"[::1]:1".parse().unwrap());
        for n in 0..b.len() {
            assert!(read_addr(&b[..n]).is_none());
        }
    }

    #[test]
    fn u24_roundtrip() {
        let mut b = Vec::new();
        write_u24(&mut b, 0x00ab_cdef);
        assert_eq!(b, [0xef, 0xcd, 0xab]);
        assert_eq!(read_u24(&b), 0x00ab_cdef);
    }

    #[test]
    fn ping_parse() {
        let mut b = vec![id::UNCONNECTED_PING];
        b.extend_from_slice(&42i64.to_be_bytes());
        b.extend_from_slice(&MAGIC);
        b.extend_from_slice(&7i64.to_be_bytes());
        assert_eq!(parse_offline(&b, true), Some(Offline::Ping { time: 42 }));
        b[10] ^= 1; // corrupt magic
        assert_eq!(parse_offline(&b, true), None);
        assert_eq!(parse_offline(&b[..20], true), None);
    }

    #[test]
    fn request1_mtu_from_length() {
        let r = encode_request1(1400);
        assert_eq!(r.len(), 1372);
        assert_eq!(
            parse_offline(&r, true),
            Some(Offline::Request1 {
                protocol: 11,
                mtu: 1400
            })
        );
    }

    #[test]
    fn request2_roundtrip_with_and_without_cookie() {
        for cookie in [Some(0xdead_beef), None] {
            let r = encode_request2(cookie, &v4(), 1200, -5);
            assert_eq!(
                parse_offline(&r, cookie.is_some()),
                Some(Offline::Request2 {
                    cookie,
                    mtu: 1200,
                    guid: -5
                })
            );
        }
    }

    #[test]
    fn offline_malformed_never_panics() {
        let full = encode_request2(Some(1), &v4(), 1200, -5);
        for n in 0..full.len() {
            let _ = parse_offline(&full[..n], true);
            let _ = parse_offline(&full[..n], false);
        }
        for first in 0..=255u8 {
            let mut b = full.clone();
            b[0] = first;
            let _ = parse_offline(&b, true);
        }
    }

    #[test]
    fn replies_roundtrip() {
        let r = encode_reply1(-9, Some(77), 1400);
        assert_eq!(parse_reply1(&r), Some((-9, Some(77), 1400)));
        let r = encode_reply1(-9, None, 1400);
        assert_eq!(parse_reply1(&r), Some((-9, None, 1400)));
        let r = encode_reply2(-9, &v4(), 1400);
        assert_eq!(parse_reply2(&r), Some((-9, 1400)));
        assert!(r.len() < 400);
    }

    #[test]
    fn pong_layout() {
        let p = encode_unconnected_pong(1, 2, b"MCPE;x");
        assert_eq!(p[0], 0x1c);
        assert_eq!(&p[17..33], &MAGIC);
        assert_eq!(&p[33..35], &[0, 6]);
        assert_eq!(&p[35..], b"MCPE;x");
    }
}

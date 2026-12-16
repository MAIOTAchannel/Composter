//! The reliability layer's unit: a *frame* (RakNet "encapsulated packet") inside a datagram.
//!
//! ```text
//! flags(1) = reliability<<5 | split<<4
//! bit_length(2, BE) = payload_len << 3
//! [message_index(3 LE)]                       reliable kinds
//! [sequence_index(3 LE)]                      sequenced kinds
//! [order_index(3 LE) order_channel(1)]        ordered or sequenced kinds
//! [split_count(4 BE) split_id(2 BE) split_index(4 BE)]
//! payload
//! ```

use bytes::Bytes;
use thiserror::Error;

use crate::limits::{MAX_SPLIT_COUNT, ORDER_CHANNELS};
use crate::wire::{read_u24, write_u24};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reliability {
    /// May be lost, duplicated or reordered.
    Unreliable,
    /// May be lost; older-than-newest packets are dropped.
    UnreliableSequenced,
    /// Retransmitted until acknowledged; no duplicates; may arrive out of order.
    Reliable,
    /// Reliable and delivered in send order per channel. What Bedrock game packets use.
    ReliableOrdered,
    /// Reliable delivery, but stale packets are dropped like `UnreliableSequenced`.
    ReliableSequenced,
}

impl Reliability {
    pub(crate) fn from_wire(v: u8) -> Self {
        match v & 7 {
            0 | 5 => Self::Unreliable, // 5 = with ack receipt; the receipt is never requested of us
            1 => Self::UnreliableSequenced,
            2 | 6 => Self::Reliable,
            3 | 7 => Self::ReliableOrdered,
            _ => Self::ReliableSequenced, // 4; the value is masked to 3 bits, so 0..=7
        }
    }

    pub(crate) fn to_wire(self) -> u8 {
        self as u8
    }

    pub(crate) fn is_reliable(self) -> bool {
        matches!(
            self,
            Self::Reliable | Self::ReliableOrdered | Self::ReliableSequenced
        )
    }

    pub(crate) fn is_sequenced(self) -> bool {
        matches!(self, Self::UnreliableSequenced | Self::ReliableSequenced)
    }

    pub(crate) fn has_order(self) -> bool {
        self.is_sequenced() || self == Self::ReliableOrdered
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Split {
    pub count: u32,
    pub id: u16,
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub reliability: Reliability,
    pub message_index: u32,
    pub sequence_index: u32,
    pub order_index: u32,
    pub channel: u8,
    pub split: Option<Split>,
    pub payload: Bytes,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FrameError {
    #[error("truncated frame")]
    Truncated,
    #[error("zero-length frame")]
    Empty,
    #[error("invalid split header")]
    BadSplit,
    #[error("ordering channel out of range")]
    BadChannel,
}

/// Size of the frame header (everything but the payload).
pub fn header_len(rel: Reliability, split: bool) -> usize {
    let mut n = 3;
    if rel.is_reliable() {
        n += 3;
    }
    if rel.is_sequenced() {
        n += 3;
    }
    if rel.has_order() {
        n += 4;
    }
    if split {
        n += 10;
    }
    n
}

impl Frame {
    pub fn encoded_len(&self) -> usize {
        header_len(self.reliability, self.split.is_some()) + self.payload.len()
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        let r = self.reliability;
        out.push(r.to_wire() << 5 | if self.split.is_some() { 0x10 } else { 0 });
        out.extend_from_slice(&((self.payload.len() as u16) << 3).to_be_bytes());
        if r.is_reliable() {
            write_u24(out, self.message_index);
        }
        if r.is_sequenced() {
            write_u24(out, self.sequence_index);
        }
        if r.has_order() {
            write_u24(out, self.order_index);
            out.push(self.channel);
        }
        if let Some(s) = self.split {
            out.extend_from_slice(&s.count.to_be_bytes());
            out.extend_from_slice(&s.id.to_be_bytes());
            out.extend_from_slice(&s.index.to_be_bytes());
        }
        out.extend_from_slice(&self.payload);
    }
}

/// Decodes one frame from the front of `b`, returning it and the bytes consumed. Every length
/// is checked against the remaining input and split headers are validated against
/// `MAX_SPLIT_COUNT`, so nothing derived from the wire can force a large allocation.
pub fn decode_frame(b: &[u8]) -> Result<(Frame, usize), FrameError> {
    if b.len() < 3 {
        return Err(FrameError::Truncated);
    }
    let flags = b[0];
    let rel = Reliability::from_wire(flags >> 5);
    let is_split = flags & 0x10 != 0;
    let len = usize::from(u16::from_be_bytes([b[1], b[2]]) >> 3);
    if len == 0 {
        return Err(FrameError::Empty);
    }
    let mut o = 3;
    let need = header_len(rel, is_split) + len;
    if b.len() < need {
        return Err(FrameError::Truncated);
    }
    let mut f = Frame {
        reliability: rel,
        message_index: 0,
        sequence_index: 0,
        order_index: 0,
        channel: 0,
        split: None,
        payload: Bytes::new(),
    };
    if rel.is_reliable() {
        f.message_index = read_u24(&b[o..]);
        o += 3;
    }
    if rel.is_sequenced() {
        f.sequence_index = read_u24(&b[o..]);
        o += 3;
    }
    if rel.has_order() {
        f.order_index = read_u24(&b[o..]);
        f.channel = b[o + 3];
        if usize::from(f.channel) >= ORDER_CHANNELS {
            return Err(FrameError::BadChannel);
        }
        o += 4;
    }
    if is_split {
        let count = u32::from_be_bytes(b[o..o + 4].try_into().expect("4 bytes"));
        let id = u16::from_be_bytes([b[o + 4], b[o + 5]]);
        let index = u32::from_be_bytes(b[o + 6..o + 10].try_into().expect("4 bytes"));
        if !(2..=MAX_SPLIT_COUNT).contains(&count) || index >= count {
            return Err(FrameError::BadSplit);
        }
        f.split = Some(Split { count, id, index });
        o += 10;
    }
    f.payload = Bytes::copy_from_slice(&b[o..o + len]);
    Ok((f, o + len))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(rel: Reliability, split: Option<Split>, payload: &[u8]) -> Frame {
        Frame {
            reliability: rel,
            message_index: if rel.is_reliable() { 0x010203 } else { 0 },
            sequence_index: if rel.is_sequenced() { 0x0a0b0c } else { 0 },
            order_index: if rel.has_order() { 0x111213 } else { 0 },
            channel: if rel.has_order() { 3 } else { 0 },
            split,
            payload: Bytes::copy_from_slice(payload),
        }
    }

    const ALL: [Reliability; 5] = [
        Reliability::Unreliable,
        Reliability::UnreliableSequenced,
        Reliability::Reliable,
        Reliability::ReliableOrdered,
        Reliability::ReliableSequenced,
    ];

    #[test]
    fn roundtrip_all_kinds() {
        for rel in ALL {
            for split in [
                None,
                Some(Split {
                    count: 3,
                    id: 9,
                    index: 2,
                }),
            ] {
                let f = frame(rel, split, b"hello world");
                let mut buf = Vec::new();
                f.encode(&mut buf);
                assert_eq!(buf.len(), f.encoded_len());
                assert_eq!(decode_frame(&buf), Ok((f, buf.len())));
            }
        }
    }

    #[test]
    fn two_frames_back_to_back() {
        let a = frame(Reliability::ReliableOrdered, None, b"aa");
        let b = frame(Reliability::Unreliable, None, b"bbb");
        let mut buf = Vec::new();
        a.encode(&mut buf);
        b.encode(&mut buf);
        let (fa, n) = decode_frame(&buf).unwrap();
        let (fb, m) = decode_frame(&buf[n..]).unwrap();
        assert_eq!((fa, fb, n + m), (a, b, buf.len()));
    }

    #[test]
    fn ack_receipt_variants_decode() {
        // reliability 7 (reliable ordered + ack receipt) has the ReliableOrdered layout.
        let mut buf = Vec::new();
        frame(Reliability::ReliableOrdered, None, b"x").encode(&mut buf);
        buf[0] = 7 << 5;
        assert_eq!(
            decode_frame(&buf).unwrap().0.reliability,
            Reliability::ReliableOrdered
        );
    }

    #[test]
    fn truncations_error_never_panic() {
        for rel in ALL {
            let f = frame(
                rel,
                Some(Split {
                    count: 2,
                    id: 1,
                    index: 1,
                }),
                b"payload!",
            );
            let mut buf = Vec::new();
            f.encode(&mut buf);
            for n in 0..buf.len() {
                assert!(decode_frame(&buf[..n]).is_err(), "{rel:?} {n}");
            }
        }
    }

    #[test]
    fn rejects_hostile_headers() {
        let mk = |count: u32, index: u32| {
            let f = frame(
                Reliability::ReliableOrdered,
                Some(Split {
                    count,
                    id: 1,
                    index,
                }),
                b"x",
            );
            let mut buf = Vec::new();
            f.encode(&mut buf);
            decode_frame(&buf).map(|r| r.0)
        };
        assert_eq!(mk(0, 0), Err(FrameError::BadSplit));
        assert_eq!(mk(1, 0), Err(FrameError::BadSplit));
        assert_eq!(mk(MAX_SPLIT_COUNT + 1, 0), Err(FrameError::BadSplit));
        assert_eq!(mk(u32::MAX, 0), Err(FrameError::BadSplit));
        assert_eq!(mk(4, 4), Err(FrameError::BadSplit));
        assert!(mk(MAX_SPLIT_COUNT, MAX_SPLIT_COUNT - 1).is_ok());
        // zero length, bad reliability, bad channel, length beyond input
        assert_eq!(decode_frame(&[0x00, 0, 0]), Err(FrameError::Empty));
        let mut buf = Vec::new();
        frame(Reliability::ReliableOrdered, None, b"x").encode(&mut buf);
        buf[9] = 32;
        assert_eq!(decode_frame(&buf), Err(FrameError::BadChannel));
        assert_eq!(
            decode_frame(&[0x00, 0xff, 0xf8, 1, 2]),
            Err(FrameError::Truncated)
        );
    }

    #[test]
    fn random_garbage_never_panics() {
        let mut x = 0x1234_5678_9abc_def0u64;
        for _ in 0..20_000 {
            let len = (x % 40) as usize;
            let buf: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x as u8
                })
                .collect();
            let _ = decode_frame(&buf);
        }
    }
}

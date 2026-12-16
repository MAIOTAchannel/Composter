//! Packet framing: `VarInt length | [VarInt uncompressed-length] | VarInt packet id | body`.
//!
//! Matches `Varint21FrameDecoder`, `CompressionDecoder` and `CompressionEncoder`:
//! - the length prefix is at most 3 bytes (frames up to 2^21-1 bytes);
//! - once compression is enabled (login set-compression), every frame carries a
//!   VarInt "data length": `0` means the rest is stored uncompressed (packet shorter than the
//!   threshold), otherwise it is the zlib-inflated size (must be >= threshold, <= 8 MiB).
//!
//! Encryption (AES/CFB8, see [`crate::cipher`]) wraps the *whole* byte stream outside this
//! layer: decrypt freshly received bytes in place before appending them to the buffer passed
//! to [`FrameDecoder::decode`], and encrypt the region of the output buffer written by
//! [`FrameEncoder::encode`] before sending. Compression sits inside encryption.

use std::io::{Read, Write};

use bytes::{Buf, Bytes, BytesMut};
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use thiserror::Error;

use crate::codec::{Reader, WriteExt, varint_len};

/// Largest frame body the 3-byte length prefix can describe.
pub const MAX_FRAME_LEN: usize = (1 << 21) - 1;
/// Largest uncompressed packet (`CompressionDecoder.MAXIMUM_UNCOMPRESSED_LENGTH`).
pub const MAX_UNCOMPRESSED_LEN: usize = 8 * 1024 * 1024;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FrameError {
    #[error("frame length prefix wider than 21 bits")]
    LengthTooWide,
    #[error("frame length cannot be zero")]
    ZeroLength,
    #[error("malformed packet id or compression header")]
    Malformed,
    #[error("badly compressed packet: {0}")]
    BadCompression(&'static str),
    #[error("packet too large ({0} bytes)")]
    TooLarge(usize),
}

/// Reads frames from a byte stream.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    /// `Some(threshold)` once compression is enabled.
    threshold: Option<usize>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enable (`threshold >= 0`) or disable (`< 0`) compression, as in the login
    /// set-compression packet. Applies to frames decoded after the call.
    pub fn set_compression(&mut self, threshold: i32) {
        self.threshold = usize::try_from(threshold).ok();
    }

    /// Try to take one frame from the front of `buf`. Returns `Ok(None)` when more bytes are
    /// needed (nothing is consumed then). On error the connection must be dropped.
    pub fn decode(&mut self, buf: &mut BytesMut) -> Result<Option<(i32, Bytes)>, FrameError> {
        // Peek the length prefix without consuming.
        let mut len: usize = 0;
        let mut prefix = 0;
        loop {
            if prefix == 3 {
                return Err(FrameError::LengthTooWide);
            }
            let Some(&b) = buf.get(prefix) else {
                return Ok(None);
            };
            len |= usize::from(b & 0x7F) << (7 * prefix);
            prefix += 1;
            if b & 0x80 == 0 {
                break;
            }
        }
        if len == 0 {
            return Err(FrameError::ZeroLength);
        }
        if buf.len() < prefix + len {
            return Ok(None);
        }
        buf.advance(prefix);
        let frame = buf.split_to(len).freeze();
        self.finish(frame).map(Some)
    }

    fn finish(&self, frame: Bytes) -> Result<(i32, Bytes), FrameError> {
        let content = match self.threshold {
            None => frame,
            Some(threshold) => {
                let mut r = Reader::new(&frame);
                let data_len = r.varint().map_err(|_| FrameError::Malformed)?;
                let header = frame.len() - r.remaining();
                if data_len == 0 {
                    frame.slice(header..)
                } else {
                    let data_len = usize::try_from(data_len).map_err(|_| FrameError::Malformed)?;
                    if data_len < threshold {
                        return Err(FrameError::BadCompression("below compression threshold"));
                    }
                    if data_len > MAX_UNCOMPRESSED_LEN {
                        return Err(FrameError::BadCompression("larger than protocol maximum"));
                    }
                    inflate(&frame[header..], data_len)?
                }
            }
        };
        let mut r = Reader::new(&content);
        let id = r.varint().map_err(|_| FrameError::Malformed)?;
        let header = content.len() - r.remaining();
        Ok((id, content.slice(header..)))
    }
}

fn inflate(data: &[u8], expected: usize) -> Result<Bytes, FrameError> {
    // The declared size is attacker-controlled: start small and let the buffer grow with the
    // data that actually inflates; the exact-size check below still applies.
    let mut out = Vec::with_capacity(expected.min(64 * 1024));
    // Read at most expected+1 bytes so a decompression bomb cannot exceed the declared size.
    let mut dec = ZlibDecoder::new(data).take(expected as u64 + 1);
    dec.read_to_end(&mut out)
        .map_err(|_| FrameError::BadCompression("invalid zlib stream"))?;
    if out.len() != expected {
        return Err(FrameError::BadCompression(
            "size does not match declared length",
        ));
    }
    Ok(Bytes::from(out))
}

/// Writes frames.
#[derive(Debug, Default)]
pub struct FrameEncoder {
    threshold: Option<usize>,
}

impl FrameEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enable (`threshold >= 0`) or disable (`< 0`) compression. Call it right after sending
    /// the set-compression packet (that packet itself is sent uncompressed).
    pub fn set_compression(&mut self, threshold: i32) {
        self.threshold = usize::try_from(threshold).ok();
    }

    /// Append one framed packet to `out`.
    pub fn encode(
        &mut self,
        packet_id: i32,
        body: &[u8],
        out: &mut BytesMut,
    ) -> Result<(), FrameError> {
        let content_len = varint_len(packet_id) + body.len();
        if content_len > MAX_UNCOMPRESSED_LEN {
            return Err(FrameError::TooLarge(content_len));
        }
        let mut content = Vec::with_capacity(content_len);
        content.put_varint(packet_id);
        content.extend_from_slice(body);

        let payload: Vec<u8> = match self.threshold {
            None => content,
            Some(threshold) if content_len < threshold => {
                let mut v = Vec::with_capacity(content_len + 1);
                v.put_varint(0);
                v.extend_from_slice(&content);
                v
            }
            Some(_) => {
                let mut v = Vec::new();
                v.put_varint(content_len as i32);
                let mut z = ZlibEncoder::new(v, Compression::default());
                z.write_all(&content)
                    .map_err(|_| FrameError::BadCompression("deflate failed"))?;
                z.finish()
                    .map_err(|_| FrameError::BadCompression("deflate failed"))?
            }
        };
        if payload.len() > MAX_FRAME_LEN {
            return Err(FrameError::TooLarge(payload.len()));
        }
        let mut prefix = Vec::with_capacity(3);
        prefix.put_varint(payload.len() as i32);
        out.reserve(prefix.len() + payload.len());
        out.extend_from_slice(&prefix);
        out.extend_from_slice(&payload);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(threshold: i32, id: i32, body: &[u8]) {
        let mut enc = FrameEncoder::new();
        let mut dec = FrameDecoder::new();
        enc.set_compression(threshold);
        dec.set_compression(threshold);
        let mut buf = BytesMut::new();
        enc.encode(id, body, &mut buf).unwrap();
        let (rid, rbody) = dec.decode(&mut buf).unwrap().unwrap();
        assert_eq!(rid, id);
        assert_eq!(&rbody[..], body);
        assert!(buf.is_empty());
    }

    #[test]
    fn uncompressed_roundtrip() {
        roundtrip(-1, 0, &[]);
        roundtrip(-1, 0x32, &[1, 2, 3]);
        roundtrip(-1, 300, &vec![7u8; 5000]);
    }

    #[test]
    fn compressed_roundtrip_below_and_above_threshold() {
        roundtrip(256, 5, &[1, 2, 3]);
        roundtrip(256, 5, &vec![9u8; 10_000]);
        roundtrip(0, 5, &[1, 2, 3]);
        let mut noise = Vec::new();
        for i in 0..1000u32 {
            noise.push((i.wrapping_mul(2654435761) >> 13) as u8);
        }
        roundtrip(64, 1, &noise);
    }

    #[test]
    fn below_threshold_uses_zero_data_length() {
        let mut enc = FrameEncoder::new();
        enc.set_compression(256);
        let mut buf = BytesMut::new();
        enc.encode(2, &[0xAA], &mut buf).unwrap();
        assert_eq!(&buf[..], [3, 0, 2, 0xAA]);
    }

    #[test]
    fn exactly_at_threshold_is_compressed() {
        let mut enc = FrameEncoder::new();
        enc.set_compression(4);
        let mut buf = BytesMut::new();
        // id(1) + body(3) = 4 -> compressed (vanilla: < threshold stays raw)
        enc.encode(1, &[1, 2, 3], &mut buf).unwrap();
        let mut dec = FrameDecoder::new();
        dec.set_compression(4);
        let mut r = Reader::new(&buf);
        let _len = r.varint().unwrap();
        assert_eq!(r.varint().unwrap(), 4);
        assert!(dec.decode(&mut buf).unwrap().is_some());
    }

    #[test]
    fn partial_frames_need_more_bytes() {
        let mut enc = FrameEncoder::new();
        let mut full = BytesMut::new();
        enc.encode(0x10, &[1, 2, 3, 4, 5], &mut full).unwrap();
        let mut dec = FrameDecoder::new();
        for cut in 0..full.len() {
            let mut part = BytesMut::from(&full[..cut]);
            assert_eq!(dec.decode(&mut part).unwrap(), None, "cut {cut}");
            assert_eq!(part.len(), cut, "nothing consumed");
        }
        let mut whole = full.clone();
        assert!(dec.decode(&mut whole).unwrap().is_some());
    }

    #[test]
    fn multiple_frames_in_one_buffer() {
        let mut enc = FrameEncoder::new();
        let mut buf = BytesMut::new();
        enc.encode(1, &[1], &mut buf).unwrap();
        enc.encode(2, &[2, 2], &mut buf).unwrap();
        enc.encode(3, &[], &mut buf).unwrap();
        let mut dec = FrameDecoder::new();
        assert_eq!(dec.decode(&mut buf).unwrap().unwrap().0, 1);
        assert_eq!(dec.decode(&mut buf).unwrap().unwrap().0, 2);
        assert_eq!(dec.decode(&mut buf).unwrap().unwrap().0, 3);
        assert_eq!(dec.decode(&mut buf).unwrap(), None);
    }

    #[test]
    fn malformed_frames() {
        let mut dec = FrameDecoder::new();
        // zero length
        assert_eq!(
            dec.decode(&mut BytesMut::from(&[0u8][..])),
            Err(FrameError::ZeroLength)
        );
        // 4-byte length prefix
        assert_eq!(
            dec.decode(&mut BytesMut::from(&[0x80u8, 0x80, 0x80, 0x01][..])),
            Err(FrameError::LengthTooWide)
        );
        // compressed: declared size below threshold
        let mut dec = FrameDecoder::new();
        dec.set_compression(100);
        assert!(matches!(
            dec.decode(&mut BytesMut::from(&[3u8, 10, 0, 0][..])),
            Err(FrameError::BadCompression(_))
        ));
        // compressed: garbage zlib
        let mut bad = BytesMut::from(&[6u8, 200, 1, 1, 2, 3, 4][..]);
        assert!(matches!(
            dec.decode(&mut bad),
            Err(FrameError::BadCompression(_))
        ));
    }

    #[test]
    fn declared_size_mismatch_rejected() {
        let mut enc = FrameEncoder::new();
        enc.set_compression(0);
        let mut buf = BytesMut::new();
        enc.encode(1, &[5; 50], &mut buf).unwrap();
        // corrupt the declared uncompressed length (second varint) to a smaller value
        let mut raw = buf.to_vec();
        raw[1] = 20;
        let mut dec = FrameDecoder::new();
        dec.set_compression(0);
        assert!(matches!(
            dec.decode(&mut BytesMut::from(&raw[..])),
            Err(FrameError::BadCompression(_))
        ));
    }

    #[test]
    fn small_frame_declaring_a_huge_size_is_rejected() {
        let mut dec = FrameDecoder::new();
        dec.set_compression(0);
        // data length 8 MiB (varint 0x80 0x80 0x80 0x04), then a tiny valid zlib stream.
        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
        z.write_all(&[1, 2, 3]).unwrap();
        let stream = z.finish().unwrap();
        let mut payload = vec![0x80, 0x80, 0x80, 0x04];
        payload.extend_from_slice(&stream);
        let mut framed = Vec::new();
        framed.put_varint(payload.len() as i32);
        framed.extend_from_slice(&payload);
        assert!(matches!(
            dec.decode(&mut BytesMut::from(&framed[..])),
            Err(FrameError::BadCompression(_))
        ));
    }

    #[test]
    fn oversize_encode_rejected() {
        let mut enc = FrameEncoder::new();
        let mut buf = BytesMut::new();
        assert!(matches!(
            enc.encode(1, &vec![0u8; MAX_FRAME_LEN], &mut buf),
            Err(FrameError::TooLarge(_))
        ));
    }
}

//! The game-packet wrapper carried inside RakNet datagrams.
//!
//! ```text
//! 0xFE | [compression id] | body
//! body = (varuint32 length | packet)*        packet = varuint32 header | payload
//! header = packet id (10 bits) | sender sub-client << 10 | target sub-client << 12
//! ```
//!
//! The compression id byte exists only *after* `NetworkSettings` has been sent: `0x00` flate
//! (raw deflate, no zlib header), `0x01` snappy, `0xFF` "not compressed" (used for batches below
//! the negotiated threshold). Everything here is a pure function over byte buffers.
//!
//! # Encryption seam
//!
//! Online-mode servers add encryption after login. It wraps everything after the `0xFE` byte
//! (the compression id and body): the sender appends an 8-byte checksum and AES-CTR encrypts, the
//! receiver decrypts and verifies. [`BatchCipher`] is that hook and
//! [`crate::encryption::SessionCipher`] the implementation (the scheme is described there).
//! Compression happens first on send and last on receive: the checksum covers the compressed
//! bytes including the compression marker.

use crate::codec::{Reader, Writer};
use crate::error::{ProtocolError, Result};
use std::io::{Read, Write};

/// First byte of every game-packet frame.
pub const GAME_PACKET_ID: u8 = 0xFE;
/// Vanilla rejects batches with more packets than this.
pub const MAX_PACKETS_PER_BATCH: usize = 812;
/// Default cap on the decompressed size of one batch (vanilla server: 16 MiB).
pub const DEFAULT_MAX_DECOMPRESSED: usize = 16 * 1024 * 1024;
/// Largest packet length prefix accepted.
pub const MAX_PACKET_LEN: usize = 16 * 1024 * 1024;

/// Compression algorithm as negotiated in `NetworkSettings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    /// No compression header at all is *not* this; this is the explicit "none" algorithm.
    None,
    Flate,
    Snappy,
}

impl Compression {
    /// Value of `NetworkSettings.compression_algorithm`.
    pub fn network_id(self) -> u16 {
        match self {
            Compression::Flate => 0,
            Compression::Snappy => 1,
            Compression::None => 0xFFFF,
        }
    }

    pub fn from_network_id(id: u16) -> Option<Compression> {
        match id {
            0 => Some(Compression::Flate),
            1 => Some(Compression::Snappy),
            0xFFFF => Some(Compression::None),
            _ => None,
        }
    }

    /// The marker byte in front of a compressed batch body.
    fn marker(self) -> u8 {
        match self {
            Compression::Flate => 0x00,
            Compression::Snappy => 0x01,
            Compression::None => 0xFF,
        }
    }
}

/// Batch encryption (see the module docs). `payload` is everything after the `0xFE` byte; a
/// `decrypt` error (bad checksum, wrong counter, too short) means the connection must be closed.
pub trait BatchCipher: Send {
    fn encrypt(&mut self, payload: Vec<u8>) -> Vec<u8>;
    fn decrypt(&mut self, payload: Vec<u8>) -> Result<Vec<u8>>;
}

/// Stateful batch encoder/decoder for one connection.
pub struct BatchCodec {
    compression: Option<Compression>,
    threshold: usize,
    max_decompressed: usize,
    cipher: Option<Box<dyn BatchCipher>>,
}

impl Default for BatchCodec {
    fn default() -> Self {
        Self::new()
    }
}

impl BatchCodec {
    /// Pre-negotiation state: no compression marker byte on the wire.
    pub fn new() -> Self {
        BatchCodec {
            compression: None,
            threshold: 0,
            max_decompressed: DEFAULT_MAX_DECOMPRESSED,
            cipher: None,
        }
    }

    /// Call right after sending `NetworkSettings` (server) or receiving it (client). From now on
    /// every frame carries a marker byte; encoding compresses batches of at least `threshold` bytes.
    pub fn enable_compression(&mut self, algorithm: Compression, threshold: u16) {
        self.compression = Some(algorithm);
        self.threshold = usize::from(threshold);
    }

    pub fn compression(&self) -> Option<Compression> {
        self.compression
    }

    pub fn set_max_decompressed(&mut self, limit: usize) {
        self.max_decompressed = limit;
    }

    /// Install an encryption layer (applies to both directions from the next frame on).
    pub fn set_cipher(&mut self, cipher: Box<dyn BatchCipher>) {
        self.cipher = Some(cipher);
    }

    /// Build one frame from complete packets (each `header | payload`, see
    /// [`encode_packet`](crate::packets::Packet::encode)).
    pub fn encode(&mut self, packets: &[Vec<u8>]) -> Result<Vec<u8>> {
        let body = join_packets(packets)?;
        let mut payload = Vec::with_capacity(body.len() + 1);
        match self.compression {
            None => payload = body,
            Some(algorithm) => {
                if algorithm == Compression::None || body.len() < self.threshold {
                    payload.push(Compression::None.marker());
                    payload.extend_from_slice(&body);
                } else {
                    payload.push(algorithm.marker());
                    match algorithm {
                        Compression::Flate => flate_compress(&body, &mut payload)?,
                        Compression::Snappy => snappy_compress(&body, &mut payload),
                        Compression::None => {}
                    }
                }
            }
        }
        if let Some(cipher) = &mut self.cipher {
            payload = cipher.encrypt(payload);
        }
        let mut frame = Vec::with_capacity(payload.len() + 1);
        frame.push(GAME_PACKET_ID);
        frame.extend_from_slice(&payload);
        Ok(frame)
    }

    /// Split one frame into its packets (each `header | payload`).
    pub fn decode(&mut self, frame: &[u8]) -> Result<Vec<Vec<u8>>> {
        let Some((&first, rest)) = frame.split_first() else {
            return Err(ProtocolError::Batch("empty frame"));
        };
        if first != GAME_PACKET_ID {
            return Err(ProtocolError::Batch("missing 0xFE game packet marker"));
        }
        let decrypted;
        let payload: &[u8] = match &mut self.cipher {
            Some(cipher) => {
                decrypted = cipher.decrypt(rest.to_vec())?;
                &decrypted
            }
            None => rest,
        };
        let body = match self.compression {
            None => split_packets(payload)?,
            Some(expected) => {
                let Some((&marker, data)) = payload.split_first() else {
                    return Err(ProtocolError::Batch("missing compression marker"));
                };
                match marker {
                    0xFF => split_packets(data)?,
                    0x00 | 0x01 => {
                        let algorithm = if marker == 0 {
                            Compression::Flate
                        } else {
                            Compression::Snappy
                        };
                        if algorithm != expected {
                            return Err(ProtocolError::Batch(
                                "compression algorithm differs from the negotiated one",
                            ));
                        }
                        let raw = match algorithm {
                            Compression::Flate => flate_decompress(data, self.max_decompressed)?,
                            _ => snappy_decompress(data, self.max_decompressed)?,
                        };
                        split_packets(&raw)?
                    }
                    _ => return Err(ProtocolError::Batch("unknown compression marker")),
                }
            }
        };
        Ok(body)
    }
}

/// A frame without compression marker (the state before `NetworkSettings` was sent).
pub fn encode_plain(packets: &[Vec<u8>]) -> Vec<u8> {
    let mut frame = vec![GAME_PACKET_ID];
    if let Ok(body) = join_packets(packets) {
        frame.extend_from_slice(&body);
    }
    frame
}

/// Decode a frame that has no compression marker (before `NetworkSettings`).
pub fn decode_plain(frame: &[u8]) -> Result<Vec<Vec<u8>>> {
    BatchCodec::new().decode(frame)
}

fn join_packets(packets: &[Vec<u8>]) -> Result<Vec<u8>> {
    let mut w = Writer::with_capacity(packets.iter().map(|p| p.len() + 3).sum());
    for p in packets {
        if p.is_empty() {
            return Err(ProtocolError::Batch("empty packet"));
        }
        w.byte_slice(p);
    }
    Ok(w.into_inner())
}

fn split_packets(body: &[u8]) -> Result<Vec<Vec<u8>>> {
    let mut r = Reader::new(body);
    let mut out = Vec::new();
    while !r.is_empty() {
        if out.len() >= MAX_PACKETS_PER_BATCH {
            return Err(ProtocolError::Batch("too many packets in batch"));
        }
        let p = r.byte_slice_max(MAX_PACKET_LEN)?;
        if p.is_empty() {
            return Err(ProtocolError::Batch("empty packet"));
        }
        out.push(p.to_vec());
    }
    Ok(out)
}

fn flate_compress(body: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let mut enc = flate2::write::DeflateEncoder::new(out, flate2::Compression::new(6));
    enc.write_all(body)
        .map_err(|_| ProtocolError::Decompress("deflate write failed"))?;
    enc.finish()
        .map_err(|_| ProtocolError::Decompress("deflate finish failed"))?;
    Ok(())
}

fn flate_decompress(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    // Read one byte past the limit so an oversized stream is detected without unbounded growth.
    let mut dec = flate2::read::DeflateDecoder::new(data).take(limit as u64 + 1);
    dec.read_to_end(&mut out)
        .map_err(|_| ProtocolError::Decompress("invalid deflate stream"))?;
    if out.len() > limit {
        return Err(ProtocolError::Decompress(
            "decompressed batch exceeds limit",
        ));
    }
    Ok(out)
}

/// Snappy block format, literal-only encoder: valid for every decoder, no compression gain.
/// (Servers choose the algorithm in `NetworkSettings`; clients never require snappy.)
fn snappy_compress(body: &[u8], out: &mut Vec<u8>) {
    let mut w = Writer::new();
    w.var_u32(body.len() as u32);
    out.extend_from_slice(w.as_slice());
    for chunk in body.chunks(1 << 16) {
        let n = chunk.len() - 1;
        if n < 60 {
            out.push((n as u8) << 2);
        } else {
            out.push(61 << 2);
            out.extend_from_slice(&(n as u16).to_le_bytes());
        }
        out.extend_from_slice(chunk);
    }
}

fn snappy_decompress(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    const BAD: ProtocolError = ProtocolError::Decompress("invalid snappy stream");
    let mut r = Reader::new(data);
    let declared = r.var_u32().map_err(|_| BAD)? as usize;
    if declared > limit {
        return Err(ProtocolError::Decompress(
            "decompressed batch exceeds limit",
        ));
    }
    let mut out: Vec<u8> = Vec::with_capacity(declared.min(1 << 20));
    while !r.is_empty() {
        let tag = r.u8().map_err(|_| BAD)?;
        match tag & 3 {
            0 => {
                let len = match tag >> 2 {
                    n @ 0..=59 => usize::from(n) + 1,
                    n => {
                        let extra = usize::from(n) - 59;
                        let mut v = 0usize;
                        for (i, b) in r.take(extra).map_err(|_| BAD)?.iter().enumerate() {
                            v |= usize::from(*b) << (8 * i);
                        }
                        v.checked_add(1).ok_or(BAD)?
                    }
                };
                if out.len() + len > declared {
                    return Err(BAD);
                }
                out.extend_from_slice(r.take(len).map_err(|_| BAD)?);
            }
            kind => {
                let (len, offset) = match kind {
                    1 => {
                        let b = usize::from(r.u8().map_err(|_| BAD)?);
                        (
                            usize::from((tag >> 2) & 7) + 4,
                            (usize::from(tag >> 5) << 8) | b,
                        )
                    }
                    2 => (
                        usize::from(tag >> 2) + 1,
                        usize::from(r.u16().map_err(|_| BAD)?),
                    ),
                    _ => (
                        usize::from(tag >> 2) + 1,
                        r.u32().map_err(|_| BAD)? as usize,
                    ),
                };
                if offset == 0 || offset > out.len() || out.len() + len > declared {
                    return Err(BAD);
                }
                for _ in 0..len {
                    let b = out[out.len() - offset];
                    out.push(b);
                }
            }
        }
    }
    if out.len() != declared {
        return Err(BAD);
    }
    Ok(out)
}

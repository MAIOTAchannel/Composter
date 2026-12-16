//! Wire primitives and the [`Encode`]/[`Decode`] traits.
//!
//! Decoding reads from a [`Reader`] over a byte slice and never panics; every malformed input
//! becomes a [`DecodeError`]. Encoding appends to a `Vec<u8>`.

mod text;
mod types;

pub use text::Component;
pub use types::{
    BitSet, BlockPos, ChunkPos, GameProfileProperty, Identifier, decode_properties,
    encode_properties,
};

use thiserror::Error;
use uuid::Uuid;

/// Maximum length (in UTF-16 units) of a vanilla `String` unless a packet says otherwise.
pub const MAX_STRING: usize = 32767;

#[derive(Debug, Error, PartialEq)]
pub enum DecodeError {
    #[error("unexpected end of packet data")]
    Eof,
    #[error("VarInt/VarLong is too long")]
    VarIntTooLong,
    #[error("string too long ({len} > {max})")]
    StringTooLong { len: usize, max: usize },
    #[error("invalid UTF-8 in string")]
    InvalidUtf8,
    #[error("invalid identifier {0:?}")]
    InvalidIdentifier(String),
    #[error("length {len} exceeds limit {max}")]
    LengthTooLarge { len: usize, max: usize },
    #[error("negative length")]
    NegativeLength,
    #[error("invalid value for {0}")]
    Invalid(&'static str),
    #[error("{0} trailing bytes after packet body")]
    TrailingBytes(usize),
    #[error("NBT: {0}")]
    Nbt(#[from] composter_nbt::NbtError),
}

#[derive(Debug, Error, PartialEq)]
pub enum EncodeError {
    #[error("string too long ({len} > {max})")]
    StringTooLong { len: usize, max: usize },
    #[error("length {len} exceeds limit {max}")]
    LengthTooLarge { len: usize, max: usize },
    #[error("invalid value for {0}")]
    Invalid(&'static str),
    #[error("NBT: {0}")]
    Nbt(#[from] composter_nbt::NbtError),
}

pub type DecodeResult<T> = Result<T, DecodeError>;
pub type EncodeResult<T = ()> = Result<T, EncodeError>;

pub trait Encode {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult;

    fn encode_to_vec(&self) -> EncodeResult<Vec<u8>> {
        let mut v = Vec::new();
        self.encode(&mut v)?;
        Ok(v)
    }
}

pub trait Decode: Sized {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self>;

    /// Decode a whole packet body; trailing bytes are an error (as in vanilla).
    fn decode_exact(body: &[u8]) -> DecodeResult<Self> {
        let mut r = Reader::new(body);
        let v = Self::decode(&mut r)?;
        if !r.is_empty() {
            return Err(DecodeError::TrailingBytes(r.remaining()));
        }
        Ok(v)
    }
}

/// Cursor over an input slice.
#[derive(Debug, Clone)]
pub struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Reader { buf }
    }

    pub fn remaining(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// The unread tail without consuming it.
    pub fn peek_rest(&self) -> &'a [u8] {
        self.buf
    }

    pub fn take(&mut self, n: usize) -> DecodeResult<&'a [u8]> {
        if self.buf.len() < n {
            return Err(DecodeError::Eof);
        }
        let (head, tail) = self.buf.split_at(n);
        self.buf = tail;
        Ok(head)
    }

    pub fn take_rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.buf)
    }

    fn array<const N: usize>(&mut self) -> DecodeResult<[u8; N]> {
        let mut a = [0u8; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }

    pub fn u8(&mut self) -> DecodeResult<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn i8(&mut self) -> DecodeResult<i8> {
        Ok(self.u8()? as i8)
    }
    pub fn bool(&mut self) -> DecodeResult<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            // vanilla treats any non-zero byte as true
            _ => Ok(true),
        }
    }
    pub fn u16(&mut self) -> DecodeResult<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }
    pub fn i16(&mut self) -> DecodeResult<i16> {
        Ok(i16::from_be_bytes(self.array()?))
    }
    pub fn i32(&mut self) -> DecodeResult<i32> {
        Ok(i32::from_be_bytes(self.array()?))
    }
    pub fn i64(&mut self) -> DecodeResult<i64> {
        Ok(i64::from_be_bytes(self.array()?))
    }
    pub fn f32(&mut self) -> DecodeResult<f32> {
        Ok(f32::from_be_bytes(self.array()?))
    }
    pub fn f64(&mut self) -> DecodeResult<f64> {
        Ok(f64::from_be_bytes(self.array()?))
    }

    pub fn varint(&mut self) -> DecodeResult<i32> {
        let mut value: u32 = 0;
        for i in 0..5 {
            let b = self.u8()?;
            value |= u32::from(b & 0x7F) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(value as i32);
            }
        }
        Err(DecodeError::VarIntTooLong)
    }

    pub fn varlong(&mut self) -> DecodeResult<i64> {
        let mut value: u64 = 0;
        for i in 0..10 {
            let b = self.u8()?;
            value |= u64::from(b & 0x7F) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(value as i64);
            }
        }
        Err(DecodeError::VarIntTooLong)
    }

    /// A non-negative VarInt used as an element count, bounded by `max`.
    pub fn count(&mut self, max: usize) -> DecodeResult<usize> {
        let n = self.varint()?;
        let n = usize::try_from(n).map_err(|_| DecodeError::NegativeLength)?;
        if n > max {
            return Err(DecodeError::LengthTooLarge { len: n, max });
        }
        Ok(n)
    }

    /// Vanilla `readUtf(maxLength)`: VarInt byte length, then UTF-8; `max_chars` counts UTF-16 units.
    pub fn string(&mut self, max_chars: usize) -> DecodeResult<String> {
        let max_bytes = max_chars.saturating_mul(3);
        let len = self.count(max_bytes)?;
        let bytes = self.take(len)?;
        let s = std::str::from_utf8(bytes).map_err(|_| DecodeError::InvalidUtf8)?;
        let units = s.encode_utf16().count();
        if units > max_chars {
            return Err(DecodeError::StringTooLong {
                len: units,
                max: max_chars,
            });
        }
        Ok(s.to_owned())
    }

    pub fn uuid(&mut self) -> DecodeResult<Uuid> {
        let hi = self.i64()? as u64;
        let lo = self.i64()? as u64;
        Ok(Uuid::from_u64_pair(hi, lo))
    }

    /// VarInt length-prefixed byte array bounded by `max`.
    pub fn byte_array(&mut self, max: usize) -> DecodeResult<Vec<u8>> {
        let n = self.count(max)?;
        Ok(self.take(n)?.to_vec())
    }

    pub fn nbt(&mut self) -> DecodeResult<composter_nbt::Tag> {
        let mut slice = self.buf;
        let tag = composter_nbt::read_network(&mut slice, composter_nbt::Limits::default())?;
        self.buf = slice;
        Ok(tag)
    }

    /// Network NBT where a single END byte means "absent".
    pub fn nbt_optional(&mut self) -> DecodeResult<Option<composter_nbt::Tag>> {
        let mut slice = self.buf;
        let tag = composter_nbt::read_network_optional(&mut slice, composter_nbt::Limits::default())?;
        self.buf = slice;
        Ok(tag)
    }

    /// Bool-prefixed optional.
    pub fn optional<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> DecodeResult<T>,
    ) -> DecodeResult<Option<T>> {
        if self.bool()? {
            Ok(Some(f(self)?))
        } else {
            Ok(None)
        }
    }

    /// VarInt-count-prefixed list; `max` bounds the count and the count never exceeds the
    /// remaining bytes (every element is at least one byte).
    pub fn list<T>(
        &mut self,
        max: usize,
        mut f: impl FnMut(&mut Self) -> DecodeResult<T>,
    ) -> DecodeResult<Vec<T>> {
        let n = self.count(max)?;
        if n > self.remaining() {
            return Err(DecodeError::Eof);
        }
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(f(self)?);
        }
        Ok(v)
    }
}

/// Append helpers for encoding.
pub trait WriteExt {
    fn put_u8(&mut self, v: u8);
    fn put_bool(&mut self, v: bool);
    fn put_i16(&mut self, v: i16);
    fn put_u16(&mut self, v: u16);
    fn put_i32(&mut self, v: i32);
    fn put_i64(&mut self, v: i64);
    fn put_f32(&mut self, v: f32);
    fn put_f64(&mut self, v: f64);
    fn put_varint(&mut self, v: i32);
    fn put_varlong(&mut self, v: i64);
    fn put_string(&mut self, s: &str, max_chars: usize) -> EncodeResult;
    fn put_uuid(&mut self, u: &Uuid);
    fn put_byte_array(&mut self, b: &[u8], max: usize) -> EncodeResult;
    fn put_nbt(&mut self, tag: &composter_nbt::Tag) -> EncodeResult;
    fn put_nbt_optional(&mut self, tag: Option<&composter_nbt::Tag>) -> EncodeResult;
    fn put_count(&mut self, n: usize, max: usize) -> EncodeResult;
}

impl WriteExt for Vec<u8> {
    fn put_u8(&mut self, v: u8) {
        self.push(v);
    }
    fn put_bool(&mut self, v: bool) {
        self.push(u8::from(v));
    }
    fn put_i16(&mut self, v: i16) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    fn put_u16(&mut self, v: u16) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    fn put_i32(&mut self, v: i32) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    fn put_i64(&mut self, v: i64) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    fn put_f32(&mut self, v: f32) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    fn put_f64(&mut self, v: f64) {
        self.extend_from_slice(&v.to_be_bytes());
    }
    fn put_varint(&mut self, v: i32) {
        let mut v = v as u32;
        while v & !0x7F != 0 {
            self.push((v & 0x7F) as u8 | 0x80);
            v >>= 7;
        }
        self.push(v as u8);
    }
    fn put_varlong(&mut self, v: i64) {
        let mut v = v as u64;
        while v & !0x7F != 0 {
            self.push((v & 0x7F) as u8 | 0x80);
            v >>= 7;
        }
        self.push(v as u8);
    }
    fn put_string(&mut self, s: &str, max_chars: usize) -> EncodeResult {
        let units = s.encode_utf16().count();
        if units > max_chars {
            return Err(EncodeError::StringTooLong {
                len: units,
                max: max_chars,
            });
        }
        self.put_varint(s.len() as i32);
        self.extend_from_slice(s.as_bytes());
        Ok(())
    }
    fn put_uuid(&mut self, u: &Uuid) {
        let (hi, lo) = u.as_u64_pair();
        self.put_i64(hi as i64);
        self.put_i64(lo as i64);
    }
    fn put_byte_array(&mut self, b: &[u8], max: usize) -> EncodeResult {
        self.put_count(b.len(), max)?;
        self.extend_from_slice(b);
        Ok(())
    }
    fn put_nbt(&mut self, tag: &composter_nbt::Tag) -> EncodeResult {
        Ok(composter_nbt::write_network(tag, self)?)
    }
    fn put_nbt_optional(&mut self, tag: Option<&composter_nbt::Tag>) -> EncodeResult {
        Ok(composter_nbt::write_network_optional(tag, self)?)
    }
    fn put_count(&mut self, n: usize, max: usize) -> EncodeResult {
        if n > max || n > i32::MAX as usize {
            return Err(EncodeError::LengthTooLarge { len: n, max });
        }
        self.put_varint(n as i32);
        Ok(())
    }
}

// Convenience impls so simple packets can compose from primitives.

impl Encode for Uuid {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_uuid(self);
        Ok(())
    }
}
impl Decode for Uuid {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        r.uuid()
    }
}

/// `Option<T>` as a bool-prefixed value.
impl<T: Encode> Encode for Option<T> {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        match self {
            Some(v) => {
                out.put_bool(true);
                v.encode(out)
            }
            None => {
                out.put_bool(false);
                Ok(())
            }
        }
    }
}
impl<T: Decode> Decode for Option<T> {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        r.optional(T::decode)
    }
}

/// A VarInt on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VarInt(pub i32);

impl Encode for VarInt {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_varint(self.0);
        Ok(())
    }
}
impl Decode for VarInt {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(VarInt(r.varint()?))
    }
}

/// A VarLong on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct VarLong(pub i64);

impl Encode for VarLong {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_varlong(self.0);
        Ok(())
    }
}
impl Decode for VarLong {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(VarLong(r.varlong()?))
    }
}

/// Number of bytes a VarInt of `v` occupies.
pub fn varint_len(v: i32) -> usize {
    let v = v as u32;
    match v {
        0..=0x7F => 1,
        0x80..=0x3FFF => 2,
        0x4000..=0x1F_FFFF => 3,
        0x20_0000..=0x0FFF_FFFF => 4,
        _ => 5,
    }
}

#[cfg(test)]
mod tests;

//! Primitive reader/writer for Bedrock wire types.
//!
//! Integers are little-endian unless stated; `var*` are LEB128 varints (signed ones zigzag).
//! `Reader` never panics and never allocates more than the remaining input could justify.

use crate::error::{ProtocolError, Result};
use composter_nbt::{Compound, LeFormat, Limits, Tag};
use uuid::Uuid;

/// Upper bound on a decoded string; the remaining-input check usually bites first.
pub const MAX_STRING_LEN: usize = 16 * 1024 * 1024;
/// NBT quota for NBT embedded in packets.
pub const NBT_LIMITS: Limits = Limits {
    max_depth: 64,
    max_bytes: 8 * 1024 * 1024,
};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Vec3 { x, y, z }
    }
}

/// Block position: three signed varints (`x`, `y`, `z`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

/// Chunk column position: two signed varints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

/// Most elements a decoder reserves room for up front. A count read from the wire is checked
/// against the remaining input ([`Reader::count`]) and, where the format has one, a limit; the
/// reservation itself is capped too, so a count never costs more memory than the elements that
/// really follow (a vector grows as they are decoded).
pub(crate) const MAX_PREALLOC: usize = 256;

/// An empty vector sized for a decoded array of `n` elements (see [`MAX_PREALLOC`]).
pub(crate) fn vec_for_count<T>(n: usize) -> Vec<T> {
    Vec::with_capacity(n.min(MAX_PREALLOC))
}

pub struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data }
    }

    pub fn remaining(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Everything not consumed yet; the reader is left empty.
    pub fn rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.data)
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.data.len() < n {
            return Err(ProtocolError::UnexpectedEof {
                needed: n,
                remaining: self.data.len(),
            });
        }
        let (head, tail) = self.data.split_at(n);
        self.data = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut buf = [0u8; N];
        buf.copy_from_slice(self.take(N)?);
        Ok(buf)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn i8(&mut self) -> Result<i8> {
        Ok(self.u8()? as i8)
    }
    pub fn bool(&mut self) -> Result<bool> {
        Ok(self.u8()? != 0)
    }
    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    pub fn i16(&mut self) -> Result<i16> {
        Ok(i16::from_le_bytes(self.array()?))
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    pub fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.array()?))
    }
    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }
    pub fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(self.array()?))
    }
    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.array()?))
    }
    pub fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_le_bytes(self.array()?))
    }
    /// Big-endian `i32` (used by the protocol number in Login/RequestNetworkSettings and PlayStatus).
    pub fn i32_be(&mut self) -> Result<i32> {
        Ok(i32::from_be_bytes(self.array()?))
    }

    pub fn var_u32(&mut self) -> Result<u32> {
        let mut value = 0u32;
        for i in 0..5 {
            let b = self.u8()?;
            value |= u32::from(b & 0x7F) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(ProtocolError::VarintTooLong)
    }

    pub fn var_i32(&mut self) -> Result<i32> {
        let u = self.var_u32()?;
        Ok(((u >> 1) as i32) ^ -((u & 1) as i32))
    }

    pub fn var_u64(&mut self) -> Result<u64> {
        let mut value = 0u64;
        for i in 0..10 {
            let b = self.u8()?;
            value |= u64::from(b & 0x7F) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(ProtocolError::VarintTooLong)
    }

    pub fn var_i64(&mut self) -> Result<i64> {
        let u = self.var_u64()?;
        Ok(((u >> 1) as i64) ^ -((u & 1) as i64))
    }

    /// Element count of an array whose elements are at least `min_elem` bytes each. Rejects counts
    /// the remaining input cannot possibly satisfy, so callers may `Vec::with_capacity` safely.
    pub fn count(&mut self, min_elem: usize) -> Result<usize> {
        let n = self.var_u32()? as usize;
        self.check_count(n, min_elem)
    }

    /// [`Reader::count`] with an upper bound, checked before anything is allocated.
    pub fn count_max(&mut self, min_elem: usize, max: usize, what: &'static str) -> Result<usize> {
        let n = self.var_u32()? as usize;
        if n > max {
            return Err(ProtocolError::TooLarge { what, len: n, max });
        }
        self.check_count(n, min_elem)
    }

    /// Like [`Reader::count`] for a fixed-width `u32` length prefix.
    pub fn count_u32(&mut self, min_elem: usize) -> Result<usize> {
        let n = self.u32()? as usize;
        self.check_count(n, min_elem)
    }

    fn check_count(&self, n: usize, min_elem: usize) -> Result<usize> {
        if n.checked_mul(min_elem.max(1))
            .is_none_or(|b| b > self.data.len())
        {
            return Err(ProtocolError::UnexpectedEof {
                needed: n.saturating_mul(min_elem.max(1)),
                remaining: self.data.len(),
            });
        }
        Ok(n)
    }

    /// Length-prefixed (varuint32) UTF-8 string.
    pub fn string(&mut self) -> Result<String> {
        self.string_max(MAX_STRING_LEN)
    }

    pub fn string_max(&mut self, max: usize) -> Result<String> {
        let bytes = self.byte_slice_max(max)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| ProtocolError::InvalidUtf8)
    }

    /// Length-prefixed (varuint32) byte string.
    pub fn byte_slice(&mut self) -> Result<&'a [u8]> {
        self.byte_slice_max(MAX_STRING_LEN)
    }

    pub fn byte_slice_max(&mut self, max: usize) -> Result<&'a [u8]> {
        let len = self.var_u32()? as usize;
        if len > max {
            return Err(ProtocolError::TooLarge {
                what: "byte string",
                len,
                max,
            });
        }
        self.take(len)
    }

    /// UUID as two little-endian 64-bit halves (most significant half first).
    pub fn uuid(&mut self) -> Result<Uuid> {
        let msb = self.u64()?;
        let lsb = self.u64()?;
        Ok(Uuid::from_u64_pair(msb, lsb))
    }

    pub fn vec2(&mut self) -> Result<Vec2> {
        Ok(Vec2 {
            x: self.f32()?,
            y: self.f32()?,
        })
    }

    pub fn vec3(&mut self) -> Result<Vec3> {
        Ok(Vec3 {
            x: self.f32()?,
            y: self.f32()?,
            z: self.f32()?,
        })
    }

    pub fn block_pos(&mut self) -> Result<BlockPos> {
        Ok(BlockPos {
            x: self.var_i32()?,
            y: self.var_i32()?,
            z: self.var_i32()?,
        })
    }

    pub fn chunk_pos(&mut self) -> Result<ChunkPos> {
        Ok(ChunkPos {
            x: self.var_i32()?,
            z: self.var_i32()?,
        })
    }

    /// Rotation byte: `value * 360 / 256` degrees.
    pub fn byte_angle(&mut self) -> Result<f32> {
        Ok(f32::from(self.u8()?) * (360.0 / 256.0))
    }

    /// Optional value: a bool followed by the value when set.
    pub fn optional<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<Option<T>> {
        if self.bool()? {
            Ok(Some(f(self)?))
        } else {
            Ok(None)
        }
    }

    /// Array with a varuint32 count.
    pub fn array_with<T>(
        &mut self,
        min_elem: usize,
        mut f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let n = self.count(min_elem)?;
        let mut out = vec_for_count(n);
        for _ in 0..n {
            out.push(f(self)?);
        }
        Ok(out)
    }

    /// [`Reader::array_with`] with an upper bound on the count.
    pub fn array_with_max<T>(
        &mut self,
        min_elem: usize,
        max: usize,
        what: &'static str,
        mut f: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let n = self.count_max(min_elem, max, what)?;
        let mut out = vec_for_count(n);
        for _ in 0..n {
            out.push(f(self)?);
        }
        Ok(out)
    }

    /// A compound payload with neither a type byte nor a name (LevelEventGeneric).
    pub fn compound_value(&mut self) -> Result<Compound> {
        match composter_nbt::read_le_payload(&mut self.data, 10, LeFormat::NetworkLittleEndian, NBT_LIMITS)? {
            Tag::Compound(c) => Ok(c),
            _ => unreachable!("compound requested"),
        }
    }

    /// One network-LE NBT root (name discarded).
    pub fn nbt(&mut self) -> Result<Tag> {
        let (_, tag) = composter_nbt::read_le(&mut self.data, LeFormat::NetworkLittleEndian, NBT_LIMITS)?;
        Ok(tag)
    }

    /// One network-LE NBT root that must be a compound (an END byte yields an empty compound).
    pub fn nbt_compound(&mut self) -> Result<Compound> {
        match composter_nbt::read_le_optional(&mut self.data, LeFormat::NetworkLittleEndian, NBT_LIMITS)?
        {
            None => Ok(Compound::new()),
            Some((_, Tag::Compound(c))) => Ok(c),
            Some((_, other)) => Err(ProtocolError::InvalidValue {
                what: "NBT root type",
                value: i64::from(other.type_id()),
            }),
        }
    }
}

#[derive(Default)]
pub struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(n: usize) -> Self {
        Writer {
            buf: Vec::with_capacity(n),
        }
    }

    pub fn into_inner(self) -> Vec<u8> {
        self.buf
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.buf
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn raw(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }
    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    pub fn i8(&mut self, v: i8) {
        self.buf.push(v as u8);
    }
    pub fn bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }
    pub fn u16(&mut self, v: u16) {
        self.raw(&v.to_le_bytes());
    }
    pub fn i16(&mut self, v: i16) {
        self.raw(&v.to_le_bytes());
    }
    pub fn u32(&mut self, v: u32) {
        self.raw(&v.to_le_bytes());
    }
    pub fn i32(&mut self, v: i32) {
        self.raw(&v.to_le_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.raw(&v.to_le_bytes());
    }
    pub fn i64(&mut self, v: i64) {
        self.raw(&v.to_le_bytes());
    }
    pub fn f32(&mut self, v: f32) {
        self.raw(&v.to_le_bytes());
    }
    pub fn f64(&mut self, v: f64) {
        self.raw(&v.to_le_bytes());
    }
    pub fn i32_be(&mut self, v: i32) {
        self.raw(&v.to_be_bytes());
    }

    pub fn var_u64(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.buf.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.buf.push(v as u8);
    }
    pub fn var_u32(&mut self, v: u32) {
        self.var_u64(u64::from(v));
    }
    pub fn var_i32(&mut self, v: i32) {
        self.var_u64(u64::from(((v << 1) ^ (v >> 31)) as u32));
    }
    pub fn var_i64(&mut self, v: i64) {
        self.var_u64(((v << 1) ^ (v >> 63)) as u64);
    }

    /// Varuint32 element count.
    pub fn count(&mut self, n: usize) {
        self.var_u32(n as u32);
    }

    pub fn string(&mut self, s: &str) {
        self.byte_slice(s.as_bytes());
    }

    pub fn byte_slice(&mut self, b: &[u8]) {
        self.var_u32(b.len() as u32);
        self.raw(b);
    }

    pub fn uuid(&mut self, id: &Uuid) {
        let (msb, lsb) = id.as_u64_pair();
        self.u64(msb);
        self.u64(lsb);
    }

    pub fn vec2(&mut self, v: Vec2) {
        self.f32(v.x);
        self.f32(v.y);
    }

    pub fn vec3(&mut self, v: Vec3) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
    }

    pub fn block_pos(&mut self, p: BlockPos) {
        self.var_i32(p.x);
        self.var_i32(p.y);
        self.var_i32(p.z);
    }

    pub fn chunk_pos(&mut self, p: ChunkPos) {
        self.var_i32(p.x);
        self.var_i32(p.z);
    }

    pub fn byte_angle(&mut self, degrees: f32) {
        let v = (degrees * (256.0 / 360.0)).rem_euclid(256.0);
        self.u8(v as u8);
    }

    pub fn optional<T>(&mut self, v: &Option<T>, f: impl FnOnce(&mut Self, &T)) {
        match v {
            Some(x) => {
                self.bool(true);
                f(self, x);
            }
            None => self.bool(false),
        }
    }

    pub fn array_with<T>(&mut self, items: &[T], mut f: impl FnMut(&mut Self, &T)) {
        self.count(items.len());
        for i in items {
            f(self, i);
        }
    }

    /// Network-LE NBT root with an empty name.
    pub fn nbt(&mut self, tag: &Tag) -> Result<()> {
        composter_nbt::write_le("", tag, LeFormat::NetworkLittleEndian, &mut self.buf)?;
        Ok(())
    }

    pub fn compound_value(&mut self, value: &Compound) -> Result<()> {
        composter_nbt::write_le_payload(&Tag::Compound(value.clone()), LeFormat::NetworkLittleEndian, &mut self.buf)?;
        Ok(())
    }

    pub fn nbt_compound(&mut self, c: &Compound) -> Result<()> {
        self.nbt(&Tag::Compound(c.clone()))
    }
}

//! Little-endian NBT as used by Bedrock Edition.
//!
//! Two flavours exist and both start with a type byte followed by the root *name* (unlike Java
//! network NBT, Bedrock keeps the name; it is usually empty):
//! - [`LeFormat::LittleEndian`]: files and item user data. Fixed-width little-endian integers,
//!   `u16` string lengths, `i32` list/array lengths.
//! - [`LeFormat::NetworkLittleEndian`]: packets. `Int`/`Long` are zigzag varints, string lengths
//!   are varuint32, list/array lengths are zigzag varint32. `Short` stays fixed-width.
//!
//! Strings are plain UTF-8 (not modified UTF-8). Decoding is bounded by [`Limits`].

use crate::error::{NbtError, Result};
use crate::read::Limits;
use crate::tag::{Compound, Tag};

/// Which little-endian flavour to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeFormat {
    /// Fixed-width little-endian (files, item user data).
    LittleEndian,
    /// Varint integers and string lengths (packets).
    NetworkLittleEndian,
}

struct Reader<'a> {
    data: &'a [u8],
    start_len: usize,
    limits: Limits,
    net: bool,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.data.len() < n {
            return Err(NbtError::UnexpectedEof);
        }
        let (head, tail) = self.data.split_at(n);
        self.data = tail;
        if self.start_len - self.data.len() > self.limits.max_bytes {
            return Err(NbtError::QuotaExceeded(self.limits.max_bytes));
        }
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut buf = [0u8; N];
        buf.copy_from_slice(self.take(N)?);
        Ok(buf)
    }

    fn varuint(&mut self, max_bytes: u32) -> Result<u64> {
        let mut value = 0u64;
        for i in 0..max_bytes {
            let b = self.u8()?;
            value |= u64::from(b & 0x7F) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(NbtError::InvalidVarint)
    }

    fn int(&mut self) -> Result<i32> {
        if self.net {
            let u = self.varuint(5)? as u32;
            Ok(((u >> 1) as i32) ^ -((u & 1) as i32))
        } else {
            Ok(i32::from_le_bytes(self.array()?))
        }
    }

    fn long(&mut self) -> Result<i64> {
        if self.net {
            let u = self.varuint(10)?;
            Ok(((u >> 1) as i64) ^ -((u & 1) as i64))
        } else {
            Ok(i64::from_le_bytes(self.array()?))
        }
    }

    /// Element count; never larger than what the remaining input could hold.
    fn len(&mut self, min_elem_size: usize) -> Result<usize> {
        let n = self.int()?;
        let n = usize::try_from(n).map_err(|_| NbtError::NegativeLength(n))?;
        if n.checked_mul(min_elem_size.max(1))
            .is_none_or(|bytes| bytes > self.data.len())
        {
            return Err(NbtError::UnexpectedEof);
        }
        Ok(n)
    }

    fn string(&mut self) -> Result<String> {
        let len = if self.net {
            usize::try_from(self.varuint(5)?).map_err(|_| NbtError::StringTooLong)?
        } else {
            usize::from(u16::from_le_bytes(self.array()?))
        };
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| NbtError::InvalidString)
    }

    fn payload(&mut self, type_id: u8, depth: usize) -> Result<Tag> {
        Ok(match type_id {
            1 => Tag::Byte(self.u8()? as i8),
            2 => Tag::Short(i16::from_le_bytes(self.array()?)),
            3 => Tag::Int(self.int()?),
            4 => Tag::Long(self.long()?),
            5 => Tag::Float(f32::from_le_bytes(self.array()?)),
            6 => Tag::Double(f64::from_le_bytes(self.array()?)),
            7 => {
                let n = self.len(1)?;
                Tag::ByteArray(self.take(n)?.iter().map(|b| *b as i8).collect())
            }
            8 => Tag::String(self.string()?),
            9 => {
                if depth >= self.limits.max_depth {
                    return Err(NbtError::TooDeep(self.limits.max_depth));
                }
                let elem_type = self.u8()?;
                // Every element needs at least one byte, except an empty END-typed list.
                let n = self.len(usize::from(elem_type != 0))?;
                if elem_type == 0 {
                    if n != 0 {
                        return Err(NbtError::UnknownTagType(0));
                    }
                    return Ok(Tag::List(Vec::new()));
                }
                let mut items = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    items.push(self.payload(elem_type, depth + 1)?);
                }
                Tag::List(items)
            }
            10 => {
                if depth >= self.limits.max_depth {
                    return Err(NbtError::TooDeep(self.limits.max_depth));
                }
                let mut c = Compound::new();
                loop {
                    let t = self.u8()?;
                    if t == 0 {
                        break;
                    }
                    let key = self.string()?;
                    let value = self.payload(t, depth + 1)?;
                    c.0.insert(key, value);
                }
                Tag::Compound(c)
            }
            11 => {
                let n = self.len(if self.net { 1 } else { 4 })?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(self.int()?);
                }
                Tag::IntArray(v)
            }
            12 => {
                let n = self.len(if self.net { 1 } else { 8 })?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(self.long()?);
                }
                Tag::LongArray(v)
            }
            other => return Err(NbtError::UnknownTagType(other)),
        })
    }
}

/// Decode one unnamed value whose tag type is supplied by the enclosing
/// protocol. Apply the same nesting and byte limits as a named root.
pub fn read_le_payload(
    input: &mut &[u8], type_id: u8, format: LeFormat, limits: Limits,
) -> Result<Tag> {
    let mut r = Reader {
        data: input,
        start_len: input.len(),
        limits,
        net: format == LeFormat::NetworkLittleEndian,
    };
    let value = r.payload(type_id, 0)?;
    *input = r.data;
    Ok(value)
}

/// Read one root `(name, tag)` from the front of `input`, advancing it. Returns `None` when the
/// root type byte is END (Bedrock uses a lone `0` for "no tag" in some places).
pub fn read_le_optional(
    input: &mut &[u8],
    format: LeFormat,
    limits: Limits,
) -> Result<Option<(String, Tag)>> {
    let mut r = Reader {
        data: input,
        start_len: input.len(),
        limits,
        net: format == LeFormat::NetworkLittleEndian,
    };
    let type_id = r.u8()?;
    let out = if type_id == 0 {
        None
    } else {
        let name = r.string()?;
        Some((name, r.payload(type_id, 0)?))
    };
    *input = r.data;
    Ok(out)
}

/// Read one root `(name, tag)`; an END marker is an error.
pub fn read_le(input: &mut &[u8], format: LeFormat, limits: Limits) -> Result<(String, Tag)> {
    read_le_optional(input, format, limits)?.ok_or(NbtError::BadRoot(0))
}

/// Read every root in `input` (concatenated roots, as in Bedrock palette/registry files). The
/// quota in `limits` applies to each root separately.
pub fn read_le_all(
    mut input: &[u8],
    format: LeFormat,
    limits: Limits,
) -> Result<Vec<(String, Tag)>> {
    let mut out = Vec::new();
    while !input.is_empty() {
        out.push(read_le(&mut input, format, limits)?);
    }
    Ok(out)
}

struct Writer<'a> {
    out: &'a mut Vec<u8>,
    net: bool,
}

impl Writer<'_> {
    fn varuint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.out.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.out.push(v as u8);
    }

    fn int(&mut self, v: i32) {
        if self.net {
            self.varuint(u64::from(((v << 1) ^ (v >> 31)) as u32));
        } else {
            self.out.extend_from_slice(&v.to_le_bytes());
        }
    }

    fn long(&mut self, v: i64) {
        if self.net {
            self.varuint(((v << 1) ^ (v >> 63)) as u64);
        } else {
            self.out.extend_from_slice(&v.to_le_bytes());
        }
    }

    fn len(&mut self, len: usize) -> Result<()> {
        self.int(i32::try_from(len).map_err(|_| NbtError::ListTooLong)?);
        Ok(())
    }

    fn string(&mut self, s: &str) -> Result<()> {
        if self.net {
            self.varuint(s.len() as u64);
        } else {
            let len = u16::try_from(s.len()).map_err(|_| NbtError::StringTooLong)?;
            self.out.extend_from_slice(&len.to_le_bytes());
        }
        self.out.extend_from_slice(s.as_bytes());
        Ok(())
    }

    fn payload(&mut self, tag: &Tag) -> Result<()> {
        match tag {
            Tag::Byte(v) => self.out.push(*v as u8),
            Tag::Short(v) => self.out.extend_from_slice(&v.to_le_bytes()),
            Tag::Int(v) => self.int(*v),
            Tag::Long(v) => self.long(*v),
            Tag::Float(v) => self.out.extend_from_slice(&v.to_le_bytes()),
            Tag::Double(v) => self.out.extend_from_slice(&v.to_le_bytes()),
            Tag::ByteArray(v) => {
                self.len(v.len())?;
                self.out.extend(v.iter().map(|b| *b as u8));
            }
            Tag::String(s) => self.string(s)?,
            Tag::List(items) => {
                let type_id = items.first().map_or(0, Tag::type_id);
                if items.iter().any(|t| t.type_id() != type_id) {
                    return Err(NbtError::MixedList);
                }
                self.out.push(type_id);
                self.len(items.len())?;
                for item in items {
                    self.payload(item)?;
                }
            }
            Tag::Compound(c) => {
                for (key, value) in &c.0 {
                    self.out.push(value.type_id());
                    self.string(key)?;
                    self.payload(value)?;
                }
                self.out.push(0);
            }
            Tag::IntArray(v) => {
                self.len(v.len())?;
                for x in v {
                    self.int(*x);
                }
            }
            Tag::LongArray(v) => {
                self.len(v.len())?;
                for x in v {
                    self.long(*x);
                }
            }
        }
        Ok(())
    }
}

/// Encode a value without the tag type or root name, for a typed field.
pub fn write_le_payload(tag: &Tag, format: LeFormat, out: &mut Vec<u8>) -> Result<()> {
    Writer { out, net: format == LeFormat::NetworkLittleEndian }.payload(tag)
}

/// Write a root: type byte, name, payload.
pub fn write_le(name: &str, tag: &Tag, format: LeFormat, out: &mut Vec<u8>) -> Result<()> {
    out.push(tag.type_id());
    let mut w = Writer {
        out,
        net: format == LeFormat::NetworkLittleEndian,
    };
    w.string(name)?;
    w.payload(tag)
}

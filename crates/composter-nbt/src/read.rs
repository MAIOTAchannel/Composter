use crate::error::{NbtError, Result};
use crate::mutf8;
use crate::tag::{Compound, Tag};

/// Decode limits for untrusted input.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Maximum nesting of lists/compounds (vanilla: 512).
    pub max_depth: usize,
    /// Maximum bytes of NBT data accepted (vanilla network quota: 2 MiB).
    pub max_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_depth: 512,
            max_bytes: 2 * 1024 * 1024,
        }
    }
}

struct Reader<'a> {
    data: &'a [u8],
    start_len: usize,
    limits: Limits,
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

    fn len(&mut self, elem_size: usize) -> Result<usize> {
        let n = i32::from_be_bytes(self.array()?);
        let n = usize::try_from(n).map_err(|_| NbtError::NegativeLength(n))?;
        // Never trust a length beyond what the remaining input could hold.
        if n.checked_mul(elem_size)
            .is_none_or(|bytes| bytes > self.data.len())
        {
            return Err(NbtError::UnexpectedEof);
        }
        Ok(n)
    }

    fn string(&mut self) -> Result<String> {
        let len = usize::from(u16::from_be_bytes(self.array()?));
        mutf8::decode(self.take(len)?)
    }

    fn payload(&mut self, type_id: u8, depth: usize) -> Result<Tag> {
        Ok(match type_id {
            1 => Tag::Byte(self.u8()? as i8),
            2 => Tag::Short(i16::from_be_bytes(self.array()?)),
            3 => Tag::Int(i32::from_be_bytes(self.array()?)),
            4 => Tag::Long(i64::from_be_bytes(self.array()?)),
            5 => Tag::Float(f32::from_be_bytes(self.array()?)),
            6 => Tag::Double(f64::from_be_bytes(self.array()?)),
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
                let n = self.len(1)?;
                if elem_type == 0 {
                    // Vanilla accepts only empty END-typed lists.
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
                let n = self.len(4)?;
                let raw = self.take(n * 4)?;
                Tag::IntArray(
                    raw.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| i32::from_be_bytes(*c))
                        .collect(),
                )
            }
            12 => {
                let n = self.len(8)?;
                let raw = self.take(n * 8)?;
                Tag::LongArray(
                    raw.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|c| i64::from_be_bytes(*c))
                        .collect(),
                )
            }
            other => return Err(NbtError::UnknownTagType(other)),
        })
    }
}

/// Read a network-NBT root from the front of `input`, advancing it.
/// Returns `None` for the END marker (vanilla "no tag").
pub fn read_network_optional(input: &mut &[u8], limits: Limits) -> Result<Option<Tag>> {
    let mut r = Reader {
        data: input,
        start_len: input.len(),
        limits,
    };
    let type_id = r.u8()?;
    let tag = if type_id == 0 {
        None
    } else {
        Some(r.payload(type_id, 0)?)
    };
    *input = r.data;
    Ok(tag)
}

/// Read a network-NBT root; an END marker is an error.
pub fn read_network(input: &mut &[u8], limits: Limits) -> Result<Tag> {
    read_network_optional(input, limits)?.ok_or(NbtError::BadRoot(0))
}

/// Read a named root (file form). Returns `(name, tag)`.
pub fn read_named(input: &mut &[u8], limits: Limits) -> Result<(String, Tag)> {
    let mut r = Reader {
        data: input,
        start_len: input.len(),
        limits,
    };
    let type_id = r.u8()?;
    if type_id == 0 {
        return Err(NbtError::BadRoot(0));
    }
    let name = r.string()?;
    let tag = r.payload(type_id, 0)?;
    *input = r.data;
    Ok((name, tag))
}

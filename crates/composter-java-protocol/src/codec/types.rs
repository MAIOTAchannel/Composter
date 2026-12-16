use super::*;

/// `namespace:path`. Stored in full form; a missing namespace parses as `minecraft`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Identifier(String);

impl Identifier {
    pub fn parse(s: &str) -> DecodeResult<Self> {
        let (ns, path) = match s.split_once(':') {
            Some((ns, path)) => (ns, path),
            None => ("minecraft", s),
        };
        let ns_ok = !ns.is_empty()
            && ns
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'));
        let path_ok = !path.is_empty()
            && path
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'/'));
        if !ns_ok || !path_ok {
            return Err(DecodeError::InvalidIdentifier(s.to_owned()));
        }
        Ok(Identifier(format!("{ns}:{path}")))
    }

    /// Build from a string known to be valid (e.g. generated tables) without validation.
    pub fn new_unchecked(full: impl Into<String>) -> Self {
        Identifier(full.into())
    }

    pub fn minecraft(path: &str) -> Self {
        Identifier(format!("minecraft:{path}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Identifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Encode for Identifier {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_string(&self.0, MAX_STRING)
    }
}
impl Decode for Identifier {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Identifier::parse(&r.string(MAX_STRING)?)
    }
}

/// Block position packed into one `long` (x: 26 bits, z: 26 bits, y: 12 bits, signed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub fn new(x: i32, y: i32, z: i32) -> Self {
        BlockPos { x, y, z }
    }
    pub fn pack(self) -> i64 {
        ((i64::from(self.x) & 0x3FF_FFFF) << 38)
            | ((i64::from(self.z) & 0x3FF_FFFF) << 12)
            | (i64::from(self.y) & 0xFFF)
    }
    pub fn unpack(v: i64) -> Self {
        BlockPos {
            x: (v >> 38) as i32,
            y: ((v << 52) >> 52) as i32,
            z: ((v << 26) >> 38) as i32,
        }
    }
}

impl Encode for BlockPos {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_i64(self.pack());
        Ok(())
    }
}
impl Decode for BlockPos {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(BlockPos::unpack(r.i64()?))
    }
}

/// Chunk position packed as `x` in the low 32 bits and `z` in the high 32 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

impl ChunkPos {
    pub fn new(x: i32, z: i32) -> Self {
        ChunkPos { x, z }
    }
    pub fn pack(self) -> i64 {
        i64::from(self.x as u32) | (i64::from(self.z as u32) << 32)
    }
    pub fn unpack(v: i64) -> Self {
        ChunkPos {
            x: v as i32,
            z: (v >> 32) as i32,
        }
    }
}

impl Encode for ChunkPos {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_i64(self.pack());
        Ok(())
    }
}
impl Decode for ChunkPos {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(ChunkPos::unpack(r.i64()?))
    }
}

/// Growable bit set with the byte layout of `java.util.BitSet` (little-endian bit order).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BitSet {
    words: Vec<u64>,
}

impl BitSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, index: usize) {
        let w = index / 64;
        if self.words.len() <= w {
            self.words.resize(w + 1, 0);
        }
        self.words[w] |= 1u64 << (index % 64);
    }

    pub fn get(&self, index: usize) -> bool {
        self.words
            .get(index / 64)
            .is_some_and(|w| w & (1u64 << (index % 64)) != 0)
    }

    /// Minimal little-endian bytes (`BitSet.toByteArray`): no trailing zero bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes: Vec<u8> = self.words.iter().flat_map(|w| w.to_le_bytes()).collect();
        while bytes.last() == Some(&0) {
            bytes.pop();
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Self {
        let words = bytes
            .chunks(8)
            .map(|c| {
                let mut a = [0u8; 8];
                a[..c.len()].copy_from_slice(c);
                u64::from_le_bytes(a)
            })
            .collect();
        BitSet { words }
    }

    /// Words as used by `BitSet.toLongArray` (trailing zero words trimmed).
    pub fn to_longs(&self) -> Vec<i64> {
        let mut v: Vec<i64> = self.words.iter().map(|w| *w as i64).collect();
        while v.last() == Some(&0) {
            v.pop();
        }
        v
    }

    pub fn from_longs(longs: &[i64]) -> Self {
        BitSet {
            words: longs.iter().map(|l| *l as u64).collect(),
        }
    }

    /// Indices of set bits, ascending.
    pub fn iter_ones(&self) -> impl Iterator<Item = usize> + '_ {
        self.words.iter().enumerate().flat_map(|(i, w)| {
            (0..64)
                .filter(move |b| w & (1u64 << b) != 0)
                .map(move |b| i * 64 + b)
        })
    }
}

/// Light masks etc.: VarInt byte count followed by `BitSet.toByteArray`.
impl Encode for BitSet {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_byte_array(&self.to_bytes(), i32::MAX as usize)
    }
}
impl Decode for BitSet {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(BitSet::from_bytes(&r.byte_array(4096)?))
    }
}

/// A profile property (e.g. `textures`) with optional signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameProfileProperty {
    pub name: String,
    pub value: String,
    pub signature: Option<String>,
}

impl Encode for GameProfileProperty {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_string(&self.name, 64)?;
        out.put_string(&self.value, MAX_STRING)?;
        match &self.signature {
            Some(s) => {
                out.put_bool(true);
                out.put_string(s, 1024)
            }
            None => {
                out.put_bool(false);
                Ok(())
            }
        }
    }
}
impl Decode for GameProfileProperty {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(GameProfileProperty {
            name: r.string(64)?,
            value: r.string(MAX_STRING)?,
            signature: r.optional(|r| r.string(1024))?,
        })
    }
}

/// Property list as sent in login finished / player info (max 16 entries).
pub fn encode_properties(props: &[GameProfileProperty], out: &mut Vec<u8>) -> EncodeResult {
    out.put_count(props.len(), 16)?;
    for p in props {
        p.encode(out)?;
    }
    Ok(())
}

pub fn decode_properties(r: &mut Reader<'_>) -> DecodeResult<Vec<GameProfileProperty>> {
    r.list(16, GameProfileProperty::decode)
}

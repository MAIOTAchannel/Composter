use thiserror::Error;

pub type Result<T> = std::result::Result<T, ProtocolError>;

/// Everything that can go wrong while decoding or encoding. Decoding never panics: malformed
/// input always ends up here.
#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum ProtocolError {
    #[error("unexpected end of data (needed {needed} bytes, {remaining} left)")]
    UnexpectedEof { needed: usize, remaining: usize },
    #[error("varint longer than allowed")]
    VarintTooLong,
    #[error("string is not valid UTF-8")]
    InvalidUtf8,
    #[error("{what} too large: {len} > {max}")]
    TooLarge {
        what: &'static str,
        len: usize,
        max: usize,
    },
    #[error("invalid {what}: {value}")]
    InvalidValue { what: &'static str, value: i64 },
    #[error("invalid JSON in {0}")]
    InvalidJson(&'static str),
    #[error("NBT: {0}")]
    Nbt(#[from] composter_nbt::NbtError),
    #[error("batch: {0}")]
    Batch(&'static str),
    #[error("decompression failed: {0}")]
    Decompress(&'static str),
    #[error("packet {0} does not exist in protocol {1}")]
    UnsupportedPacket(&'static str, u32),
    #[error("{0} trailing bytes after packet body")]
    TrailingBytes(usize),
    #[error("login: {0}")]
    Login(&'static str),
    #[error("encryption: {0}")]
    Encryption(&'static str),
}

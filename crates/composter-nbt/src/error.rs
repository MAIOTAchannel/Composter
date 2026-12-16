use thiserror::Error;

pub type Result<T> = std::result::Result<T, NbtError>;

#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum NbtError {
    #[error("unexpected end of NBT data")]
    UnexpectedEof,
    #[error("unknown NBT tag type {0}")]
    UnknownTagType(u8),
    #[error("NBT nesting deeper than {0}")]
    TooDeep(usize),
    #[error("NBT data exceeds the size quota of {0} bytes")]
    QuotaExceeded(usize),
    #[error("negative NBT length {0}")]
    NegativeLength(i32),
    #[error("invalid modified UTF-8 in NBT string")]
    InvalidString,
    #[error("NBT string longer than 65535 bytes")]
    StringTooLong,
    #[error("NBT list or array longer than i32::MAX")]
    ListTooLong,
    #[error("NBT list elements have mixed types")]
    MixedList,
    #[error("malformed varint in NBT data")]
    InvalidVarint,
    #[error("root tag must be a compound or end tag, got type {0}")]
    BadRoot(u8),
}

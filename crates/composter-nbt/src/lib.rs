//! NBT (Named Binary Tag) data model with big-endian (Java Edition) binary encoding.
//!
//! Two root forms are supported:
//! - *network NBT* (`read_network` / `write_network`): type byte followed directly by the
//!   payload, no root name. This is the form used on the wire since 1.20.2.
//! - *named root* (`read_named` / `write_named`): type byte, name, payload (files).
//!
//! Bedrock's little-endian and network (varint) encodings live in [`le`-functions](read_le):
//! see [`LeFormat`].
//!
//! Decoding is bounded: nesting depth and total bytes are limited and no allocation is made
//! larger than the remaining input.

mod error;
mod le;
mod mutf8;
mod read;
mod tag;
mod write;

pub use error::{NbtError, Result};
pub use le::{LeFormat, read_le, read_le_all, read_le_optional, read_le_payload, write_le, write_le_payload};
pub use read::{Limits, read_named, read_network, read_network_optional};
pub use tag::{Compound, Tag};
pub use write::{write_named, write_network, write_network_optional};

#[cfg(test)]
mod tests;

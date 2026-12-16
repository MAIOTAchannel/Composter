//! Java Edition 26.3 (protocol 777) wire protocol: primitives, framing and typed packets.
//!
//! - [`codec`]: `Encode`/`Decode`, VarInt, strings, identifiers, NBT, text components.
//! - [`cipher`]: AES-128/CFB8 stream encryption (the layer below framing and compression).
//! - [`frame`]: length-prefixed (optionally zlib-compressed) frame encoder/decoder.
//! - [`packets`]: typed packets per connection state and the serverbound dispatcher.
//! - [`generated`]: tables produced by `cargo xtask gen` (packet IDs, registries, tags).
//! - [`sync`]: builds the configuration-phase registry/tag packets from the generated tables.

pub mod cipher;
pub mod codec;
pub mod frame;
pub mod generated;
pub mod packets;
pub mod recipe_display;
pub mod sync;

pub use generated::version::{PROTOCOL_VERSION, VERSION_NAME};

pub use packets::{Direction, State};

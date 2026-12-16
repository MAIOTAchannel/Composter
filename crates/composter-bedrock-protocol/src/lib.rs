//! Bedrock Edition wire protocol: framing, packets, login parsing and static data tables.
//!
//! No networking and no game logic live here. The crate turns bytes into typed packets and back.
//! Supported protocols are listed in [`version::SUPPORTED_VERSIONS`] (2225 = 1.26.60 and
//! 2259 = 1.26.70 today).
//!
//! # Layers
//!
//! * [`codec`]: [`codec::Reader`]/[`codec::Writer`] for Bedrock primitives. Decoding is bounded and
//!   never panics.
//! * [`batch`]: the `0xFE` wrapper: compression, packet length prefixes, decompression limits and
//!   the encryption seam ([`batch::BatchCipher`]).
//! * [`packets`]: one struct per packet, the [`packets::Packet`] enum and header handling.
//! * [`login`]: parses the `Login` connection request (certificate chain or token, client JWT).
//! * [`auth`]: verifies a login against Mojang's root key or the Minecraft services token key
//!   (online mode); [`encryption`]: the handshake and the AES-CTR batch cipher; [`forge`]: builds
//!   signed logins for tests and bots.
//! * [`blocks`], [`biomes`], [`data`], [`chunk`]: generated Java-to-Bedrock tables and chunk
//!   serialisation.
//!
//! # Join sequence (server side, offline mode)
//!
//! Checked against gophertunnel (`minecraft/conn.go`, `listener.go`) and dragonfly
//! (`server/session`). Everything is inside `0xFE` batches; compression markers exist only after
//! `NetworkSettings`.
//!
//! 1. C: `RequestNetworkSettings` (protocol number, big-endian). Unsupported: S sends an
//!    uncompressed `PlayStatus` LoginFailedClient/Server ([`version::LoginRefusal`]) and closes.
//! 2. S: `NetworkSettings` (algorithm, threshold). Both sides enable compression right after
//!    this packet ([`batch::BatchCodec::enable_compression`]); the server picks the algorithm,
//!    so flate is enough (clients never require snappy).
//! 3. C: `Login` ([`login::parse_connection_request`]). Offline mode (no encryption): S continues
//!    directly. Online mode: S verifies the login ([`auth`]), sends `ServerToClientHandshake`
//!    ([`encryption::server_handshake`]), installs the cipher ([`batch::BatchCodec::set_cipher`])
//!    and waits for `ClientToServerHandshake` as the first encrypted frame.
//! 4. S: `PlayStatus(LoginSuccess)`, `ResourcePacksInfo`. C: `ClientCacheStatus`,
//!    `ResourcePackClientResponse(AllPacksDownloaded)`.
//! 5. S: `ResourcePackStack`. C: `ResourcePackClientResponse(Completed)`.
//! 6. S: `JigsawStructureData`, `VoxelShapes`, `StartGame`, `ItemRegistry`
//!    ([`packets::StartGame::builder`]). C: `RequestChunkRadius`.
//! 7. S: `ChunkRadiusUpdated`, `PlayStatus(PlayerSpawn)`, `CreativeContent`,
//!    `BiomeDefinitionList`, `AvailableActorIdentifiers`, `UpdateAbilities`, `UpdateAttributes`,
//!    `NetworkChunkPublisherUpdate` (radius in blocks), then one `LevelChunk` per chunk
//!    ([`chunk`]). C: `SetLocalPlayerAsInitialised`; from then on it sends `PlayerAuthInput`.
//! 8. Movement is client-driven with server authority: the server answers
//!    `PlayerAuthInput.position` (eye position, feet + 1.62) with `CorrectPlayerMovePrediction`
//!    or teleports with `MovePlayer` mode Teleport; the client acknowledges with the
//!    `HANDLED_TELEPORT` input flag.
//!
//! # How versions work
//!
//! There is **one** set of packet structs. Every encode/decode receives a
//! [`version::ProtocolVersion`] and differences are small conditionals next to the field:
//!
//! ```ignore
//! if version.at_least(ProtocolVersion::V2259) {
//!     w.bool(self.queue);
//! }
//! ```
//!
//! Packet IDs live in a single table ([`ids::BASE_IDS`]) with per-version deltas
//! ([`ids::VERSION_DELTAS`]).
//!
//! # Adding a protocol version
//!
//! 1. Add a row to [`version::SUPPORTED_VERSIONS`] and a `ProtocolVersion::V....` constant.
//! 2. If packet IDs changed, add a [`ids::VersionDelta`] to [`ids::VERSION_DELTAS`]
//!    (new/changed IDs in `set`, dropped packets in `removed`).
//! 3. Diff the new Cloudburst `codec/v<N>/serializer` folder (it contains only changed packets)
//!    against the implemented packets. For each change add `if version.at_least(V<N>)` at the
//!    affected field and a test named `<packet>_diff_<old>_<new>` in `tests.rs`.
//! 4. A packet that exists only from the new version becomes a new `PacketKind`, a `Packet`
//!    variant and an entry in `BASE_IDS`-less delta (see `Chat`).
//! 5. If block states changed, regenerate the tables with `cargo xtask gen-bedrock`.
//!
//! # Not covered
//!
//! Sub-chunk requests and inventory packets. See the individual modules for details.

pub mod auth;
pub mod batch;
pub mod biomes;
pub mod blocks;
pub mod chunk;
pub mod codec;
pub mod data;
pub mod encryption;
pub mod error;
pub mod forge;
pub mod ids;
pub mod login;
pub mod packets;
pub mod version;

pub use error::{ProtocolError, Result};
pub use packets::{Packet, PacketBody, PacketHeader};
pub use version::{ProtocolVersion, SUPPORTED_VERSIONS};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod online_tests;

#[cfg(test)]
mod inventory_tests;

use std::net::SocketAddr;
use std::time::Duration;

use composter_core::session::GameMode;

/// An unencrypted, operator-supplied texture pack shared by all connections.
/// Bytes and the digest are immutable for the entire lifetime of a transfer.
#[derive(Clone)]
pub struct BedrockResourcePack {
    pub(crate) uuid: uuid::Uuid,
    pub(crate) version: String,
    pub(crate) bytes: std::sync::Arc<[u8]>,
    pub(crate) sha256: [u8; 32],
}

impl std::fmt::Debug for BedrockResourcePack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BedrockResourcePack")
            .field("uuid", &self.uuid)
            .field("version", &self.version)
            .field("size", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl BedrockResourcePack {
    pub fn new(uuid: uuid::Uuid, version: [u32; 3], bytes: Vec<u8>) -> Result<Self, &'static str> {
        use sha2::{Digest, Sha256};
        if uuid.is_nil() || bytes.is_empty() || bytes.len() > 64 * 1024 * 1024 {
            return Err("expected non-nil UUID and 1 byte to 64 MiB of resource pack data");
        }
        let [major, minor, patch] = version;
        Ok(Self {
            uuid,
            version: format!("{major}.{minor}.{patch}"),
            sha256: Sha256::digest(&bytes).into(),
            bytes: bytes.into(),
        })
    }

    pub(crate) fn matches(&self, key: &str) -> bool {
        let (id, version) = key.split_once('_').map_or((key, None), |(id, v)| (id, Some(v)));
        uuid::Uuid::parse_str(id) == Ok(self.uuid)
            && version.is_none_or(|v| v == self.version)
    }
}

/// Bedrock listener settings. `Default` gives sane values for a LAN server.
#[derive(Debug, Clone)]
pub struct BedrockConfig {
    /// Shared texture converter when both editions are enabled.
    pub skin_bridge: Option<std::sync::Arc<composter_skins::SkinBridge>>,
    /// UDP address to listen on. Port 0 picks a free port (see `BedrockFrontend::local_addr`).
    pub bind: SocketAddr,
    /// Server name in the server list (`;` is removed, long names are cut).
    pub motd: String,
    /// Prepended to every Bedrock player name so it cannot collide with a Java name.
    pub name_prefix: String,
    /// Game mode shown in the server list (the core decides the real one).
    pub game_mode: GameMode,
    /// Only `false` is supported: this is the old, unused switch. Use `online_mode`.
    pub xbox_auth: bool,
    /// Online mode: only clients signed in to Xbox Live get in, their identity (XUID, gamertag)
    /// comes from the verified login, and the connection is encrypted. Off (the default) is
    /// offline mode: nothing is verified, nothing is encrypted. The trust anchors are not
    /// configurable here: `BedrockFrontend::bind` uses the real ones, tests inject their own
    /// with `BedrockFrontend::bind_with_trust`.
    pub online_mode: bool,
    /// Sessions (handshaking or playing) from one IP address; handed to the RakNet listener.
    pub max_sessions_per_ip: usize,
    /// Sessions in total; handed to the RakNet listener.
    pub max_sessions: usize,
    /// Connections that completed the RakNet handshake but have not finished login and the
    /// spawn sequence yet, in total. Such connections are unauthenticated and cost memory, so
    /// they get their own, smaller cap; excess ones are closed at once. The RakNet layer caps
    /// the stage before that (`RakConfig::max_handshaking_sessions`).
    pub max_pending_sessions: usize,
    /// The same cap per source (IPv6 per /64).
    pub max_pending_per_ip: usize,
    /// How often the advertisement (player count) is refreshed.
    pub advertisement_interval: Duration,
    /// Deliver chunks as the vanilla server does: a `LevelChunk` with the biomes only, then the
    /// sub-chunks the client asks for with `SubChunkRequest` (answered with `SubChunk`). Off
    /// (the default) sends every chunk whole in one `LevelChunk`.
    pub sub_chunk_requests: bool,
    /// Static add-on volumes. Only clients speaking protocol 2225 receive them.
    pub volumes: Vec<crate::BedrockVolume>,
    /// In stack order. A client may have all, some or none of them cached.
    pub resource_packs: Vec<BedrockResourcePack>,
    pub require_resource_packs: bool,
    /// Deadline for `RequestNetworkSettings`, counted from the RakNet connection.
    pub first_packet_timeout: Duration,
    /// Deadline for the `Login` packet, counted from the RakNet connection.
    pub login_timeout: Duration,
    /// Deadline for the resource pack handshake, counted from the login success.
    pub pack_timeout: Duration,
    /// Deadline for the core to answer the join request, and for the client to answer
    /// `StartGame` with `RequestChunkRadius`.
    pub start_timeout: Duration,
    /// Deadline for `SetLocalPlayerAsInitialised`, counted from `PlayStatus(PlayerSpawn)`.
    pub spawn_timeout: Duration,
}

impl Default for BedrockConfig {
    fn default() -> Self {
        Self {
            skin_bridge: None,
            bind: SocketAddr::from(([127, 0, 0, 1], 19132)),
            motd: "Composter".to_string(),
            name_prefix: ".".to_string(),
            game_mode: GameMode::Survival,
            xbox_auth: false,
            online_mode: false,
            max_sessions_per_ip: composter_raknet::limits::DEFAULT_MAX_SESSIONS_PER_IP,
            max_sessions: composter_raknet::limits::DEFAULT_MAX_SESSIONS,
            max_pending_sessions: 128,
            max_pending_per_ip: 4,
            advertisement_interval: Duration::from_secs(2),
            sub_chunk_requests: false,
            volumes: Vec::new(),
            resource_packs: Vec::new(),
            require_resource_packs: false,
            first_packet_timeout: Duration::from_secs(5),
            login_timeout: Duration::from_secs(10),
            pack_timeout: Duration::from_secs(15),
            start_timeout: Duration::from_secs(15),
            spawn_timeout: Duration::from_secs(60),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let c = BedrockConfig::default();
        assert_eq!(c.name_prefix, ".");
        assert!(!c.xbox_auth);
        assert!(!c.online_mode);
        assert_eq!(c.bind.port(), 19132);
    }
}

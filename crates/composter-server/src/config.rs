//! `server.toml`: loaded from the working directory, created with commented defaults if absent.

use std::fmt;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use composter_bedrock::{BedrockConfig, BedrockVolume};
use composter_core::session::GameMode;
use composter_java::{JavaConfig, VelocitySecret};
use serde::Deserialize;

pub const DEFAULT_FILE: &str = r#"# Minecraft server settings (Java Edition 26.3).

# Address to listen on. Use "0.0.0.0:25565" to allow other machines on the LAN.
bind = "127.0.0.1:25565"

# Message shown in the server list.
motd = "Composter"

# Maximum number of players at the same time.
max_players = 20

# Chunks sent around each player (2 to 32).
view_distance = 10

# Chunks around each player that are simulated (2 to 32).
simulation_distance = 10

# Natural mob spawning (vanilla `doMobSpawning`).
mob_spawning = true

# Percentage of players that must sleep to skip the night (vanilla `players_sleeping_percentage`).
# 100 means everybody; above 100 the night cannot be skipped.
players_sleeping_percentage = 100

# Radius around the world spawn in which new players are placed (vanilla `spawn_radius`).
spawn_radius = 10

# Radius of the protected square around overworld spawn; 0 disables protection.
spawn_protection = 16

# Permission level of every operator, 0 to 4 (vanilla `op-permission-level`). 4 may run every command.
op_permission_level = 4

# Permission level data pack functions run with, 1 to 4 (vanilla `function-permission-level`).
function_permission_level = 2

# Generate structures (villages, strongholds, ...) in new chunks (vanilla `generate-structures`).
generate_structures = true

# Flat world preset as JSON (vanilla `generator-settings`): {"biome": "...", "layers": [{"block": "...", "height": n}]}.
# Only used with [world] generator = "flat"; "{}" is the stock preset.
generator_settings = "{}"

# Limit of chained neighbor updates in one cascade; -1 never limits (vanilla `max-chained-neighbor-updates`).
max_chained_neighbor_updates = 1000000

# Data packs of a world that has no saved selection, comma separated (vanilla `initial-enabled-packs`
# and `initial-disabled-packs`).
initial_enabled_packs = "vanilla"
initial_disabled_packs = ""

# Show console and RCON command feedback to online operators (vanilla `broadcast-console-to-ops`,
# `broadcast-rcon-to-ops`).
broadcast_console_to_ops = true
broadcast_rcon_to_ops = true

# Packets per second a Java client may send before it is kicked; 0 never (vanilla `rate-limit`).
rate_limit = 0

# A non-operator who sends chat messages (or commands) faster than one per second for this many
# seconds is kicked; 0 turns it off (vanilla `chat-spam-threshold-seconds`,
# `command-spam-threshold-seconds`).
chat_spam_threshold_seconds = 10
command_spam_threshold_seconds = 10

# Make every Java player accept the code of conduct while joining (vanilla `enable-code-of-conduct`).
# The text is read from codeofconduct/en_us.txt (or the first .txt file there).
enable_code_of_conduct = false

# Online only: require the signature field. This alone does NOT authenticate chat.
enforce_secure_profile = true
# To also verify inbound signatures, explicitly pin a trusted local Minecraft Services
# public-keys JSON (playerCertificateKeys). Requires online_mode and enforce_secure_profile;
# startup fails on an unreadable/invalid file. Replace the pins and restart on key rotation.
# player_certificate_keys_file = "player-certificate-keys.json"

# Apply game_mode to returning players when they join.
force_game_mode = false

# Absolute world-border coordinate limit.
max_world_size = 29999984

# Difficulty: "peaceful", "easy", "normal", "hard" or their IDs 0..3 (integer or quoted).
# Java wraps signed 32-bit IDs modulo four. Omit to keep an existing world's difficulty.
# A new world defaults to "easy"; hardcore forces "hard".
# difficulty = "easy"

# Hardcore: a player who dies and respawns is a spectator (vanilla `hardcore`; the hearts are shown too).
hardcore = false

# Allow survival players to hover without being kicked for flying (vanilla `allow-flight`).
allow_flight = false

# Whitelist from the start (vanilla `white-list`). Manage it with /whitelist.
white_list = false

# Kick players who are not on the whitelist when it is turned on, reloaded or shrunk (vanilla `enforce-whitelist`).
enforce_whitelist = false

# Minutes without activity before a player is kicked; 0 never (vanilla `player-idle-timeout`).
player_idle_timeout = 0

# How far entities are tracked, in percent of the view distance, clamped to 10..1000 (vanilla
# `entity-broadcast-range-percentage`).
entity_broadcast_range_percentage = 100

# Seconds without players before the server stops ticking; 0 never (vanilla `pause-when-empty-seconds`).
pause_when_empty_seconds = 60

# Server resource pack sent to Java players (vanilla `resource-pack`, `resource-pack-id`,
# `resource-pack-sha1`, `resource-pack-prompt`, `require-resource-pack`). Leave `resource_pack` empty for none.
resource_pack = ""
resource_pack_id = ""
resource_pack_sha1 = ""
resource_pack_prompt = ""
require_resource_pack = false

# Answer server list pings (vanilla `enable-status`) and show the player counts in them
# (vanilla `hide-online-players` hides them).
enable_status = true
hide_online_players = false

# Packets of at least this many bytes are compressed. -1 turns compression off.
compression_threshold = 256

# true: Java players are checked against Mojang's session servers, Bedrock players against
# Xbox Live / Minecraft services, and the connections are encrypted (needs internet access).
# false (offline mode): no authentication at all, anyone who can reach the ports can join
# under any name, including an operator's.
online_mode = true

# Simultaneous connections allowed from one IP address (status pings included).
max_connections_per_ip = 8

# Whether Java clients that were transferred here by another server (the Transfer intent of
# the handshake) may join. Vanilla's accept-transfers; off by default.
accept_transfers = false

# Game mode of joining players: "survival", "creative", "adventure" or "spectator".
# Numeric IDs 0..3 (integer or quoted) work too. Other signed 32-bit IDs mean survival.
game_mode = "survival"

# What Java Edition clients are given while they configure, before they join.
[java]
# Links of the pause screen: `type` is one of bug_report, community_guidelines, support,
# status, feedback, community, website, forums, news, announcements; or give a `label`.
# server_links = [{ type = "website", url = "https://example.com" }]
server_links = []
# Players must accept this text before they join (the client remembers its acceptance).
code_of_conduct = ""
# A resource pack pushed before joining; the sha1 is 40 hexadecimal characters (or empty).
resource_pack_url = ""
resource_pack_sha1 = ""
resource_pack_required = false
resource_pack_prompt = ""
# A dialog as JSON of the dialog registry format, shown while configuring; joining continues
# when one of its custom actions answers.
welcome_dialog = ""
# "host:port" of another server to transfer every client to that was not transferred here.
transfer_to = ""
# Extra lines for the crash reports of clients: report_details = { "Server" = "my server" }
configuration_ping = false
# Turns on the experimental minecart improvements (clients move minecarts by track steps).
minecart_improvements = false
# Sends chat to Java clients as unsigned player_chat / disguised_chat packets instead of system messages.
player_chat = false
# With player_chat and player_certificate_keys_file, relay authenticated, unedited chat.
relay_signed_chat = false
# Optional: pre-generated from a verified on-disk 26.3 installation; see docs/parity/network.
# registry_fallback_file = "registry-777.bin"

# Bedrock Edition (Windows 10/11, consoles, phones). Bedrock players join the same world as
# Java players. Offline mode has no authentication here either.
[bedrock]
# Transport: "nethernet" (default for 1.26.60/1.26.70, TCP signaling + UDP WebRTC),
# "raknet" (legacy UDP), or "nethernet-loopback" (isolated lab profile, see NETHERNET.md).
transport = "nethernet"
# Set to false to run a Java-only server.
enabled = true

# Address to listen on (TCP signaling + UDP WebRTC for NetherNet; UDP for RakNet).
# Use "0.0.0.0:19132" to allow other machines on the LAN.
bind = "127.0.0.1:19132"

# Persistent P-384 operator key (auto-generated when missing) and domain for NetherNet TOFU.
# operator_key_file = "nethernet-operator-key.der"
# operator_domain = "mcs.local"
# Optional public IPv4 address advertised in NetherNet WebRTC ICE candidates when behind NAT.
# public_ip = ""

# Put in front of every Bedrock player name so it cannot collide with a Java name
# (at most 4 printable characters, no spaces).
name_prefix = "."

# Opt into biome-only LevelChunk followed by client-requested SubChunks.
# Keep the full-chunk path for clients that do not issue SubChunkRequest.
sub_chunk_requests = false

# Optional unencrypted texture packs in ./resource_packs (total <= 64 MiB).
# Set the UUID and version from the header of each pack's manifest.json.
# resource_packs = [{file = "textures.mcpack", uuid = "27a5225c-748e-48ce-b074-c54d17ead313", version = [1, 0, 0]}]
require_resource_packs = false

# Optional override for Bedrock Xbox Live authentication. When omitted, inherits top-level
# online_mode. Set to true here if Java uses Velocity (online_mode = false) while Bedrock
# clients connect directly to this server.
# online_mode = true

# Upload humanoid skin PNGs to MineSkin for display on Java. Off unless opted in.
sign_skins = false

# Optional volumes for Bedrock protocol 2225, up to 64 entries.
# Set components_file to a filename in ./bedrock_volumes containing one network
# little-endian NBT compound (at most 65536 bytes).
# Dimension ids are 0 (Overworld), 1 (Nether), 2 (End).
# [[bedrock.volumes]]
# identifier = "example:volume"
# instance = "example:spawn"
# dimension = 0
# min = [-8, 60, -8]
# max = [8, 80, 8]
# engine_version = "1.26.60"
# components_file = "spawn.nbt"

# VelocityMC proxy modern forwarding (HMAC-SHA256 signed `velocity:player_info`).
# When enabled, set top-level `online_mode = false` (Velocity authenticates Java players)
# and provide the shared secret matching Velocity's `forwarding.secret`.
[velocity]
enabled = false

# Inline forwarding secret (trimmed of surrounding whitespace).
secret = ""

# Optional path to Velocity's `forwarding.secret` file (used when `secret` is empty).
secret_file = ""

# Allowed proxy source IPs. Required when `bind` is not a loopback address (e.g. "0.0.0.0:25565").
trusted_proxies = []

[world]
# Folder of the world (Anvil format), relative to the working directory. Created if missing.
dir = "world"

# Terrain generator: "normal" (procedural overworld) or "flat". The minecraft: prefix is optional.
generator = "normal"

# New worlds: integer or quoted Java level-seed text. Blank text chooses a random seed.
# Existing worlds always keep the saved seed.
# seed = 0

# Remote console (RCON, the Source RCON protocol): the vanilla enable-rcon, rcon.port and rcon.password.
# The password must not be empty when enabled. The connection is not encrypted: keep it on loopback or a VPN.
[rcon]
enabled = false
bind = "127.0.0.1:25575"
password = ""

# Spigot/Bukkit plugins (API-only plugins; no NMS). They run in an embedded Java 25 JVM.
# If Java or the bridge is not available the server starts without plugins and says why once.
# Build the bridge with `cargo xtask build-bridge` (see bridge/README.md).
[plugins]
enabled = true

# A JDK/JRE 25 directory. Empty: use the JAVA_HOME environment variable.
java_home = ""

# The bridge jar and the directory with the Bukkit API jars (made by `cargo xtask build-bridge`).
bridge_jar = "bridge/composter-bridge.jar"
libs_dir = "bridge/libs"

# Plugin jars are loaded from here; created if missing.
plugins_dir = "plugins"
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameModeSetting {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

/// The `difficulty` setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DifficultySetting {
    Peaceful,
    Easy,
    Normal,
    Hard,
}

/// DedicatedServerProperties.dispatchNumberOrString accepts either enum names
/// or signed numeric IDs. Numeric fallback is specific to each property.
#[derive(Deserialize)]
#[serde(untagged)]
enum NamedOrId<T> {
    Named(T),
    Id(i32),
    Quoted(String),
}

impl<T> NamedOrId<T> {
    fn resolve<E: serde::de::Error>(
        self,
        by_id: impl FnOnce(i32) -> T,
        expected: &str,
    ) -> Result<T, E> {
        let id = match self {
            Self::Named(value) => return Ok(value),
            Self::Id(id) => id,
            Self::Quoted(text) => java_decimal_digits(&text)
                .parse::<i32>()
                .map_err(|_| E::custom(expected))?,
        };
        Ok(by_id(id))
    }
}

/// GameType.byId selects zero for unknown IDs, unlike Difficulty.byId.
fn game_mode<'de, D: serde::Deserializer<'de>>(input: D) -> Result<GameModeSetting, D::Error> {
    NamedOrId::deserialize(input)?.resolve(
        |id| match id {
            1 => GameModeSetting::Creative,
            2 => GameModeSetting::Adventure,
            3 => GameModeSetting::Spectator,
            _ => GameModeSetting::Survival,
        },
        "expected survival, creative, adventure, spectator or a signed 32-bit game mode ID",
    )
}

/// This wrapping is for the property only; do not relax network ID validation.
fn difficulty<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<DifficultySetting>, D::Error> {
    NamedOrId::deserialize(input)?
        .resolve(
            |id| match id.rem_euclid(4) {
                0 => DifficultySetting::Peaceful,
                1 => DifficultySetting::Easy,
                2 => DifficultySetting::Normal,
                _ => DifficultySetting::Hard,
            },
            "expected peaceful, easy, normal, hard or a signed 32-bit difficulty ID",
        )
        .map(Some)
}

impl From<DifficultySetting> for composter_world::Difficulty {
    fn from(d: DifficultySetting) -> Self {
        match d {
            DifficultySetting::Peaceful => Self::Peaceful,
            DifficultySetting::Easy => Self::Easy,
            DifficultySetting::Normal => Self::Normal,
            DifficultySetting::Hard => Self::Hard,
        }
    }
}

impl From<GameModeSetting> for GameMode {
    fn from(mode: GameModeSetting) -> Self {
        match mode {
            GameModeSetting::Survival => GameMode::Survival,
            GameModeSetting::Creative => GameMode::Creative,
            GameModeSetting::Adventure => GameMode::Adventure,
            GameModeSetting::Spectator => GameMode::Spectator,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BedrockTransport {
    #[cfg_attr(feature = "nethernet", default)]
    Nethernet,
    #[cfg_attr(not(feature = "nethernet"), default)]
    Raknet,
    NethernetLoopback,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NethernetSettings {
    pub operator_domain: String,
    pub operator_pkcs8_file: String,
    pub idp_domain: String,
    pub level: String,
    pub audience: String,
    pub trusted_keys: Vec<TrustedKey>,
    pub allowed_xuids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedKey {
    pub kid: String,
    pub issuer: String,
    pub rsa_spki_file: String,
}

/// The `[bedrock]` table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BedrockSettings {
    pub transport: BedrockTransport,
    pub nethernet: Option<NethernetSettings>,
    pub operator_key_file: PathBuf,
    pub operator_domain: String,
    pub public_ip: String,
    pub enabled: bool,
    pub bind: SocketAddr,
    pub name_prefix: String,
    pub sub_chunk_requests: bool,
    pub resource_packs: Vec<BedrockPackFile>,
    pub require_resource_packs: bool,
    pub volumes: Vec<BedrockVolumeFile>,
    /// Optional override for Bedrock Xbox Live authentication (`None` inherits top-level `online_mode`).
    pub online_mode: Option<bool>,
    pub sign_skins: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BedrockPackFile {
    file: String,
    uuid: String,
    version: [u32; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BedrockVolumeFile {
    identifier: String,
    instance: String,
    dimension: i32,
    min: [i32; 3],
    max: [i32; 3],
    engine_version: String,
    components_file: String,
}

impl BedrockSettings {
    pub fn load_packs(&self, root: &Path) -> Result<Vec<composter_bedrock::BedrockResourcePack>> {
        use std::io::Read;
        if !self.enabled {
            return Ok(Vec::new());
        }
        if self.resource_packs.is_empty() {
            if self.require_resource_packs {
                bail!("bedrock.require_resource_packs needs a nonempty resource_packs list");
            }
            return Ok(Vec::new());
        }
        if self.resource_packs.len() > 64 {
            bail!("at most 64 Bedrock resource packs");
        }
        let root = root.canonicalize().context("Bedrock resource_packs directory")?;
        let mut ids = std::collections::HashSet::new();
        let mut remaining = 64 * 1024 * 1024;
        let mut packs = Vec::new();
        for entry in &self.resource_packs {
            let uuid = uuid::Uuid::parse_str(&entry.uuid).context("Bedrock pack UUID")?;
            if !ids.insert(uuid) {
                bail!("duplicate Bedrock resource pack UUID: {uuid}");
            }
            let name = &entry.file;
            if name.contains(['/', '\\', ':']) || !(name.ends_with(".mcpack") || name.ends_with(".zip")) {
                bail!("expected a .mcpack or .zip filename in resource_packs");
            }
            let path = root.join(name).canonicalize().with_context(|| format!("Bedrock pack {name}"))?;
            if !path.starts_with(&root) || !path.is_file() {
                bail!("invalid Bedrock pack path: {name}");
            }
            let mut bytes = Vec::new();
            std::fs::File::open(path)?.take(remaining + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > remaining || !bytes.starts_with(b"PK\x03\x04") {
                bail!("Bedrock packs must be ZIP files totalling at most 64 MiB: {name}");
            }
            remaining -= bytes.len() as u64;
            packs.push(composter_bedrock::BedrockResourcePack::new(uuid, entry.version, bytes)
                .map_err(anyhow::Error::msg)?);
        }
        Ok(packs)
    }

    pub fn load_volumes(&self, root: &Path) -> Result<Vec<BedrockVolume>> {
        use std::io::Read;

        const MAX_COMPONENTS_SIZE: u64 = 65_536;
        if !self.enabled || self.volumes.is_empty() {
            return Ok(Vec::new());
        }
        if self.volumes.len() > 64 {
            bail!("at most 64 Bedrock volumes");
        }
        let root = root
            .canonicalize()
            .context("Bedrock volume components directory")?;
        let mut seen = std::collections::HashSet::new();
        let mut volumes = Vec::with_capacity(self.volumes.len());
        for entry in &self.volumes {
            if !seen.insert((entry.dimension, entry.instance.as_str())) {
                bail!(
                    "duplicate Bedrock volume instance {} in dimension {}",
                    entry.instance,
                    entry.dimension
                );
            }
            let name = &entry.components_file;
            if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':']) {
                bail!("expected a single filename in bedrock_volumes: {name:?}");
            }
            let path = root
                .join(name)
                .canonicalize()
                .with_context(|| format!("Bedrock volume components file {name}"))?;
            if !path.starts_with(&root) || !path.is_file() {
                bail!("invalid Bedrock volume components path: {name}");
            }
            let mut bytes = Vec::new();
            std::fs::File::open(&path)
                .with_context(|| format!("opening Bedrock volume components file {name}"))?
                .take(MAX_COMPONENTS_SIZE + 1)
                .read_to_end(&mut bytes)
                .with_context(|| format!("reading Bedrock volume components file {name}"))?;
            if bytes.len() as u64 > MAX_COMPONENTS_SIZE {
                bail!("Bedrock volume components file exceeds {MAX_COMPONENTS_SIZE} bytes: {name}");
            }
            let volume = BedrockVolume::from_network_nbt(
                entry.identifier.clone(),
                entry.instance.clone(),
                entry.dimension,
                entry.min,
                entry.max,
                entry.engine_version.clone(),
                &bytes,
            )
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("Bedrock volume {} ({name})", entry.identifier))?;
            volumes.push(volume);
        }
        Ok(volumes)
    }
}

impl Default for BedrockSettings {
    fn default() -> Self {
        let defaults = BedrockConfig::default();
        Self {
            enabled: true,
            transport: BedrockTransport::default(),
            nethernet: None,
            operator_key_file: PathBuf::from("nethernet-operator-key.der"),
            operator_domain: "mcs.local".to_owned(),
            public_ip: String::new(),
            bind: defaults.bind,
            name_prefix: defaults.name_prefix,
            sub_chunk_requests: defaults.sub_chunk_requests,
            resource_packs: Vec::new(),
            require_resource_packs: false,
            volumes: Vec::new(),
            online_mode: None,
            sign_skins: false,
        }
    }
}

/// A link of the Java pause screen: a known `type` or a custom `label`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ServerLinkSetting {
    /// One of `bug_report`, `community_guidelines`, `support`, `status`, `feedback`,
    /// `community`, `website`, `forums`, `news`, `announcements`; empty for a custom label.
    #[serde(rename = "type")]
    pub kind: String,
    pub label: String,
    pub url: String,
}

/// The `[java]` table: what Java clients are given while they configure, before they join.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct JavaSettings {
    pub server_links: Vec<ServerLinkSetting>,
    /// Players must accept this text before they join (the client remembers its acceptance).
    pub code_of_conduct: String,
    pub resource_pack_url: String,
    /// 40 hexadecimal characters; empty leaves the pack unchecked.
    pub resource_pack_sha1: String,
    pub resource_pack_required: bool,
    pub resource_pack_prompt: String,
    /// A dialog as JSON of the dialog registry format; joining continues when one of its
    /// custom actions answers.
    pub welcome_dialog: String,
    /// `host:port` of another server to send every client that was not transferred here to.
    pub transfer_to: String,
    /// Extra lines for the crash reports of clients, as `key = "value"` pairs (at most 32).
    pub report_details: std::collections::BTreeMap<String, String>,
    /// Sends a `ping` while configuring (a latency probe of the setup).
    pub configuration_ping: bool,
    /// Turns on the experimental minecart improvements (`minecraft:minecart_improvements`).
    pub minecart_improvements: bool,
    /// Sends chat to Java clients as `player_chat` / `disguised_chat` packets (unsigned) in place of
    /// system messages, so clients style and filter it as chat.
    pub player_chat: bool,
    /// Relay authenticated player chat; never enables automatic key fetches.
    pub relay_signed_chat: bool,
    /// Local 26.3 inline registries for peers that do not confirm the vanilla core pack.
    pub registry_fallback_file: Option<std::path::PathBuf>,
}

const LINK_TYPES: [&str; 10] = [
    "bug_report",
    "community_guidelines",
    "support",
    "status",
    "feedback",
    "community",
    "website",
    "forums",
    "news",
    "announcements",
];

impl JavaSettings {
    fn validate(&self) -> Result<()> {
        for link in &self.server_links {
            if !link.kind.is_empty() && !LINK_TYPES.contains(&link.kind.as_str()) {
                bail!("server.toml: [java] unknown server link type `{}`", link.kind);
            }
            if link.kind.is_empty() && link.label.is_empty() {
                bail!("server.toml: [java] a server link needs a `type` or a `label`");
            }
            if link.url.is_empty() {
                bail!("server.toml: [java] a server link needs a `url`");
            }
        }
        let sha1 = &self.resource_pack_sha1;
        if !sha1.is_empty() && !(sha1.len() == 40 && sha1.bytes().all(|b| b.is_ascii_hexdigit())) {
            bail!("server.toml: [java] resource_pack_sha1 must be 40 hexadecimal characters");
        }
        if self.resource_pack_url.is_empty()
            && (self.resource_pack_required || !self.resource_pack_prompt.is_empty())
        {
            bail!("server.toml: [java] resource_pack_required and resource_pack_prompt need resource_pack_url");
        }
        if !self.welcome_dialog.is_empty() {
            serde_json::from_str::<serde_json::Value>(&self.welcome_dialog)
                .context("server.toml: [java] welcome_dialog is not valid JSON")?;
        }
        if !self.transfer_to.is_empty() {
            self.transfer_target()?;
        }
        if self.report_details.len() > 32
            || self.report_details.iter().any(|(k, v)| k.chars().count() > 128 || v.chars().count() > 4096)
        {
            bail!("server.toml: [java] report_details allows 32 entries of up to 128 and 4096 characters");
        }
        Ok(())
    }

    fn transfer_target(&self) -> Result<(String, u16)> {
        let invalid = || anyhow::anyhow!("server.toml: [java] transfer_to must be host:port");
        let (host, port) = self.transfer_to.rsplit_once(':').ok_or_else(invalid)?;
        let port: u16 = port.parse().map_err(|_| invalid())?;
        if host.is_empty() {
            return Err(invalid());
        }
        Ok((host.to_owned(), port))
    }

    /// Copies these settings into the Java frontend's configuration.
    pub fn apply(&self, config: &mut JavaConfig) -> Result<()> {
        config.relay_signed_chat = self.relay_signed_chat;
        config.registry_fallback_file = self.registry_fallback_file.clone();
        config.server_links = self
            .server_links
            .iter()
            .map(|link| composter_java::ServerLinkConfig {
                kind: LINK_TYPES
                    .iter()
                    .position(|name| *name == link.kind)
                    .map(|i| i as u8),
                label: link.label.clone(),
                url: link.url.clone(),
            })
            .collect();
        // Defaults in [java] must not clear the top-level vanilla-compatible settings.
        if !self.code_of_conduct.is_empty() {
            config.code_of_conduct = Some(self.code_of_conduct.clone());
        }
        if !self.resource_pack_url.is_empty() {
            config.resource_pack = Some(composter_java::ResourcePackConfig {
                id: composter_java::name_uuid_from_bytes(self.resource_pack_url.as_bytes()),
                url: self.resource_pack_url.clone(),
                hash: self.resource_pack_sha1.to_ascii_lowercase(),
                required: self.resource_pack_required,
                prompt: (!self.resource_pack_prompt.is_empty()).then(|| self.resource_pack_prompt.clone()),
            });
        }
        config.welcome_dialog = (!self.welcome_dialog.is_empty()).then(|| self.welcome_dialog.clone());
        config.report_details = self.report_details.clone().into_iter().collect();
        config.configuration_ping = self.configuration_ping;
        config.minecart_improvements = self.minecart_improvements;
        config.transfer_target = if self.transfer_to.is_empty() {
            None
        } else {
            Some(self.transfer_target()?)
        };
        Ok(())
    }
}

/// The `[velocity]` table for VelocityMC modern forwarding.
#[derive(Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct VelocitySettings {
    pub enabled: bool,
    pub secret: String,
    pub secret_file: PathBuf,
    pub trusted_proxies: Vec<IpAddr>,
}

impl fmt::Debug for VelocitySettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VelocitySettings")
            .field("enabled", &self.enabled)
            .field(
                "secret",
                &if self.secret.is_empty() {
                    ""
                } else {
                    "[REDACTED]"
                },
            )
            .field("secret_file", &self.secret_file)
            .field("trusted_proxies", &self.trusted_proxies)
            .finish()
    }
}

impl VelocitySettings {
    /// Resolves the Velocity forwarding secret when enabled.
    pub fn resolve_secret(&self) -> Result<Option<VelocitySecret>> {
        if !self.enabled {
            return Ok(None);
        }
        let inline = self.secret.trim();
        let has_file = !self.secret_file.to_string_lossy().trim().is_empty();
        if !inline.is_empty() && has_file {
            bail!("server.toml: [velocity] set either `secret` or `secret_file`, not both");
        }
        if !inline.is_empty() {
            return Ok(Some(VelocitySecret::new(inline.as_bytes().to_vec())));
        }
        if !has_file {
            bail!(
                "server.toml: [velocity] requires either `secret` or `secret_file` when enabled = true"
            );
        }
        let content = std::fs::read_to_string(&self.secret_file).with_context(|| {
            format!(
                "cannot read [velocity] secret_file {}",
                self.secret_file.display()
            )
        })?;
        let trimmed = content.trim();
        if trimmed.is_empty() {
            bail!(
                "server.toml: [velocity] secret_file {} is empty",
                self.secret_file.display()
            );
        }
        Ok(Some(VelocitySecret::new(trimmed.as_bytes().to_vec())))
    }
}

/// Terrain generator choice under `[world]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorldGeneratorSetting {
    #[default]
    Normal,
    Flat,
}

impl<'de> Deserialize<'de> for WorldGeneratorSetting {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let id = String::deserialize(input)?;
        // Java normalizes level-type before resolving the registry key. Keep
        // rejecting unsupported presets rather than generating unrelated terrain.
        match id.to_ascii_lowercase().as_str() {
            "normal" | "minecraft:normal" | "default" => Ok(Self::Normal),
            "flat" | "minecraft:flat" => Ok(Self::Flat),
            _ => Err(serde::de::Error::custom(
                "world.generator must be minecraft:normal (or default) or minecraft:flat",
            )),
        }
    }
}

/// WorldOptions.parseSeed: Java trim, then signed decimal, otherwise String.hashCode.
fn world_seed<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<i64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Seed {
        Integer(i64),
        Text(String),
    }
    let text = match Seed::deserialize(input)? {
        Seed::Integer(value) => return Ok(Some(value)),
        Seed::Text(text) => text,
    };
    let value = text.trim_matches(|c| c <= '\u{20}');
    if value.is_empty() {
        return Ok(None);
    }
    let decimal = java_decimal_digits(value);
    Ok(Some(decimal.parse::<i64>().unwrap_or_else(|_| {
        i64::from(composter_worldgen::vanilla::random::java_string_hash(value))
    })))
}

fn java_decimal_digits(value: &str) -> String {
    // Integer.parseInt and Long.parseLong use Character.digit(char, 10) on UTF-16 units.
    // JDK 25 BMP decimal ranges start here; supplementary digits are surrogate pairs.
    const ZEROS: &[u32] = &[
        0x0660, 0x06f0, 0x07c0, 0x0966, 0x09e6, 0x0a66, 0x0ae6, 0x0b66, 0x0be6,
        0x0c66, 0x0ce6, 0x0d66, 0x0de6, 0x0e50, 0x0ed0, 0x0f20, 0x1040, 0x1090,
        0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90, 0x1b50, 0x1bb0, 0x1c40,
        0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10,
    ];
    value.chars().map(|c| {
        if c.is_ascii() {
            return c;
        }
        ZEROS.iter()
            .find_map(|&zero| char::from_digit((c as u32).wrapping_sub(zero), 10))
            .unwrap_or(c)
    }).collect()
}

/// The `[world]` table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WorldSettings {
    pub dir: PathBuf,
    pub generator: WorldGeneratorSetting,
    #[serde(deserialize_with = "world_seed")]
    pub seed: Option<i64>,
    /// Vanilla server jar (or extracted structures/ directory) that structure templates are read from at runtime.
    pub vanilla_jar: Option<PathBuf>,
}

impl Default for WorldSettings {
    fn default() -> Self {
        Self {
            dir: PathBuf::from("world"),
            generator: WorldGeneratorSetting::Normal,
            seed: None,
            vanilla_jar: None,
        }
    }
}

/// The `[rcon]` table.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RconSettings {
    pub enabled: bool,
    pub bind: SocketAddr,
    pub password: String,
}

impl Default for RconSettings {
    fn default() -> Self {
        Self { enabled: false, bind: SocketAddr::from(([127, 0, 0, 1], 25575)), password: String::new() }
    }
}

impl fmt::Debug for RconSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RconSettings")
            .field("enabled", &self.enabled)
            .field("bind", &self.bind)
            .field("password", &"[REDACTED]")
            .finish()
    }
}

/// The `[plugins]` table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PluginSettings {
    pub enabled: bool,
    /// Empty: fall back to the `JAVA_HOME` environment variable.
    pub java_home: String,
    pub bridge_jar: PathBuf,
    pub libs_dir: PathBuf,
    pub plugins_dir: PathBuf,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            java_home: String::new(),
            bridge_jar: PathBuf::from("bridge/composter-bridge.jar"),
            libs_dir: PathBuf::from("bridge/libs"),
            plugins_dir: PathBuf::from("plugins"),
        }
    }
}

// DedicatedServerProperties reads a signed integer before applying its limits.
fn broadcast_range<'de, D: serde::Deserializer<'de>>(input: D) -> Result<u32, D::Error> {
    Ok(i32::deserialize(input)?.clamp(10, 1000) as u32)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ServerConfig {
    pub bind: SocketAddr,
    pub motd: String,
    pub max_players: u32,
    pub view_distance: u8,
    pub simulation_distance: u8,
    pub mob_spawning: bool,
    pub players_sleeping_percentage: u32,
    pub spawn_radius: u32,
    pub spawn_protection: i32,
    pub op_permission_level: u8,
    pub function_permission_level: u8,
    pub generate_structures: bool,
    pub generator_settings: String,
    pub max_chained_neighbor_updates: i32,
    pub initial_enabled_packs: String,
    pub initial_disabled_packs: String,
    pub broadcast_console_to_ops: bool,
    pub broadcast_rcon_to_ops: bool,
    pub rate_limit: i32,
    pub chat_spam_threshold_seconds: i32,
    pub command_spam_threshold_seconds: i32,
    pub enable_code_of_conduct: bool,
    pub enforce_secure_profile: bool,
    pub player_certificate_keys_file: Option<PathBuf>,
    pub force_game_mode: bool,
    pub max_world_size: i32,
    #[serde(deserialize_with = "difficulty")]
    pub difficulty: Option<DifficultySetting>,
    pub hardcore: bool,
    pub allow_flight: bool,
    pub white_list: bool,
    pub enforce_whitelist: bool,
    pub player_idle_timeout: i32,
    #[serde(deserialize_with = "broadcast_range")]
    pub entity_broadcast_range_percentage: u32,
    pub pause_when_empty_seconds: i32,
    pub resource_pack: String,
    pub resource_pack_id: String,
    pub resource_pack_sha1: String,
    pub resource_pack_prompt: String,
    pub require_resource_pack: bool,
    pub enable_status: bool,
    pub hide_online_players: bool,
    pub compression_threshold: i32,
    pub online_mode: bool,
    pub max_connections_per_ip: usize,
    pub accept_transfers: bool,
    #[serde(deserialize_with = "game_mode")]
    pub game_mode: GameModeSetting,
    pub bedrock: BedrockSettings,
    pub velocity: VelocitySettings,
    pub java: JavaSettings,
    pub world: WorldSettings,
    pub rcon: RconSettings,
    pub plugins: PluginSettings,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], 25565)),
            motd: "Composter".to_string(),
            max_players: 20,
            view_distance: 10,
            simulation_distance: 10,
            mob_spawning: true,
            players_sleeping_percentage: 100,
            spawn_radius: 10,
            spawn_protection: 16,
            op_permission_level: 4,
            function_permission_level: 2,
            generate_structures: true,
            generator_settings: "{}".to_string(),
            max_chained_neighbor_updates: 1_000_000,
            initial_enabled_packs: "vanilla".to_string(),
            initial_disabled_packs: String::new(),
            broadcast_console_to_ops: true,
            broadcast_rcon_to_ops: true,
            rate_limit: 0,
            chat_spam_threshold_seconds: 10,
            command_spam_threshold_seconds: 10,
            enable_code_of_conduct: false,
            enforce_secure_profile: true,
            player_certificate_keys_file: None,
            force_game_mode: false,
            max_world_size: 29_999_984,
            difficulty: None,
            hardcore: false,
            allow_flight: false,
            white_list: false,
            enforce_whitelist: false,
            player_idle_timeout: 0,
            entity_broadcast_range_percentage: 100,
            pause_when_empty_seconds: 60,
            resource_pack: String::new(),
            resource_pack_id: String::new(),
            resource_pack_sha1: String::new(),
            resource_pack_prompt: String::new(),
            require_resource_pack: false,
            enable_status: true,
            hide_online_players: false,
            compression_threshold: 256,
            online_mode: true,
            max_connections_per_ip: JavaConfig::default().max_connections_per_ip,
            accept_transfers: false,
            game_mode: GameModeSetting::Survival,
            bedrock: BedrockSettings::default(),
            velocity: VelocitySettings::default(),
            java: JavaSettings::default(),
            world: WorldSettings::default(),
            rcon: RconSettings::default(),
            plugins: PluginSettings::default(),
        }
    }
}

impl ServerConfig {
    /// The server resource pack, or `None` when `resource_pack` is empty. An empty id is
    /// `UUID.nameUUIDFromBytes(url)` like vanilla.
    pub fn server_resource_pack(&self) -> Option<composter_core::ServerResourcePack> {
        let url = self.resource_pack.trim();
        if url.is_empty() {
            return None;
        }
        let pack_id = self.resource_pack_id.trim();
        let id = pack_id
            .parse()
            .unwrap_or_else(|_| composter_java::name_uuid_from_bytes(url.as_bytes()));
        let prompt = self.resource_pack_prompt.trim();
        Some(composter_core::ServerResourcePack {
            id,
            url: url.to_owned(),
            hash: self.resource_pack_sha1.trim().to_ascii_lowercase(),
            required: self.require_resource_pack,
            prompt: (!prompt.is_empty()).then(|| prompt.to_owned()),
        })
    }

    /// A comma separated pack list (`initial-enabled-packs`) as ids.
    pub fn pack_list(list: &str) -> Vec<String> {
        list.split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// The code of conduct text when `enable-code-of-conduct` is on: `codeofconduct/en_us.txt`,
    /// else the first `.txt` file of that folder (by name).
    pub fn code_of_conduct(&self, dir: &Path) -> Result<Option<String>> {
        self.code_of_conduct_for(dir, "en_us")
    }

    /// Language-aware code of conduct lookup (`ServerConfigurationPacketListenerImpl`):
    /// checks `<language>.txt` (lowercased, sanitized to `[a-z0-9_-]`), then `en_us.txt`,
    /// then the first `.txt` file in `codeofconduct/`.
    pub fn code_of_conduct_for(&self, dir: &Path, language: &str) -> Result<Option<String>> {
        if !self.enable_code_of_conduct {
            return Ok(None);
        }
        let folder = dir.join("codeofconduct");
        let lang = language.trim().to_ascii_lowercase();
        let lang_path = (!lang.is_empty()
            && lang
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'))
            .then(|| folder.join(format!("{lang}.txt")));
        let preferred = folder.join("en_us.txt");
        let path = if let Some(p) = lang_path.filter(|p| p.is_file()) {
            p
        } else if preferred.is_file() {
            preferred
        } else {
            let mut found: Vec<PathBuf> = std::fs::read_dir(&folder)
                .map(|read| {
                    read.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
                        .collect()
                })
                .unwrap_or_default();
            found.sort();
            match found.into_iter().next() {
                Some(path) => path,
                None => bail!(
                    "server.toml: enable_code_of_conduct needs a text file in {}",
                    folder.display()
                ),
            }
        };
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read the code of conduct {}", path.display()))?;
        Ok(Some(text.replace("\r\n", "\n")))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let config: Self = toml::from_str(text).context("invalid server.toml")?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        self.java.validate()?;
        if let Some(path) = &self.java.registry_fallback_file
            && (path.as_os_str().is_empty() || self.bedrock.transport == BedrockTransport::NethernetLoopback)
        {
            bail!("server.toml: registry_fallback_file requires a Java listener and non-empty file path");
        }
        if self.java.relay_signed_chat
            && (!self.java.player_chat || self.player_certificate_keys_file.is_none())
        {
            bail!("server.toml: java.relay_signed_chat requires java.player_chat and player_certificate_keys_file");
        }
        if let Some(path) = &self.player_certificate_keys_file {
            if self.bedrock.transport == BedrockTransport::NethernetLoopback {
                bail!("server.toml: player_certificate_keys_file requires a Java listener, unavailable in nethernet-loopback");
            }
            if !self.online_mode || !self.enforce_secure_profile {
                bail!("server.toml: player_certificate_keys_file requires online_mode and enforce_secure_profile");
            }
            if path.as_os_str().is_empty() {
                bail!("server.toml: player_certificate_keys_file must be a non-empty local path");
            }
        }
        let bedrock = &self.bedrock;
        match bedrock.transport {
            BedrockTransport::Nethernet => {
                if bedrock.nethernet.is_some() {
                    bail!("[bedrock.nethernet] requires transport = \"nethernet-loopback\"");
                }
                if !cfg!(feature = "nethernet") {
                    bail!("transport = \"nethernet\" requires a build with --features nethernet");
                }
                if bedrock.operator_key_file.as_os_str().is_empty() {
                    bail!("server.toml: bedrock.operator_key_file must not be empty");
                }
                if !is_valid_dns_domain(&bedrock.operator_domain) {
                    bail!(
                        "server.toml: invalid bedrock.operator_domain `{}`",
                        bedrock.operator_domain
                    );
                }
                let pub_ip = bedrock.public_ip.trim();
                if !pub_ip.is_empty() {
                    let ip: std::net::Ipv4Addr = pub_ip.parse().with_context(|| {
                        format!("server.toml: invalid bedrock.public_ip `{pub_ip}`")
                    })?;
                    if ip.is_unspecified() {
                        bail!("server.toml: bedrock.public_ip must not be 0.0.0.0");
                    }
                }
            }
            BedrockTransport::Raknet if bedrock.nethernet.is_some() => {
                bail!("[bedrock.nethernet] requires transport = \"nethernet-loopback\"");
            }
            BedrockTransport::Raknet => {}
            BedrockTransport::NethernetLoopback => {
                if !cfg!(feature = "nethernet") {
                    bail!("nethernet-loopback requires a build with --features nethernet");
                }
                if bedrock.nethernet.is_none() {
                    bail!("nethernet-loopback requires [bedrock.nethernet]");
                }
                if !bedrock.enabled || !self.online_mode || bedrock.online_mode != Some(true) {
                    bail!("nethernet-loopback requires online_mode = true, bedrock.enabled = true and explicit bedrock.online_mode = true");
                }
                if bedrock.bind.ip() != std::net::Ipv4Addr::LOCALHOST || !self.bind.ip().is_loopback() {
                    bail!("nethernet-loopback requires bedrock.bind on 127.0.0.1 and a loopback Java bind");
                }
                if bedrock.sign_skins || self.velocity.enabled || self.plugins.enabled || self.rcon.enabled {
                    bail!("nethernet-loopback requires sign_skins, velocity, plugins and rcon disabled");
                }
                if self.game_mode == GameModeSetting::Spectator {
                    bail!("nethernet-loopback cannot advertise spectator mode");
                }
            }
        }
        if self.rcon.enabled && self.rcon.password.is_empty() {
            bail!("server.toml: [rcon] enabled = true requires a non-empty password");
        }
        if !(2..=32).contains(&self.view_distance) {
            bail!("server.toml: view_distance must be between 2 and 32");
        }
        if !(2..=32).contains(&self.simulation_distance) {
            bail!("server.toml: simulation_distance must be between 2 and 32");
        }
        if self.op_permission_level > 4 {
            bail!("server.toml: op_permission_level must be between 0 and 4");
        }
        if !(1..=4).contains(&self.function_permission_level) {
            bail!("server.toml: function_permission_level must be between 1 and 4");
        }
        if self.rate_limit < 0 {
            bail!("server.toml: rate_limit must not be negative");
        }
        if !self.generator_settings.is_empty()
            && !matches!(
                serde_json::from_str(&self.generator_settings),
                Ok(serde_json::Value::Object(_))
            )
        {
            bail!("server.toml: generator_settings must be a JSON object or the empty string");
        }
        if self.player_idle_timeout < 0 {
            bail!("server.toml: player_idle_timeout must not be negative");
        }
        let pack_id = self.resource_pack_id.trim();
        if !pack_id.is_empty() && pack_id.parse::<uuid::Uuid>().is_err() {
            bail!("server.toml: resource_pack_id must be a UUID");
        }
        let sha1 = self.resource_pack_sha1.trim();
        if !sha1.is_empty() && !(sha1.len() == 40 && sha1.bytes().all(|b| b.is_ascii_hexdigit())) {
            bail!("server.toml: resource_pack_sha1 must be 40 hexadecimal characters");
        }
        if self.max_connections_per_ip == 0 {
            bail!("server.toml: max_connections_per_ip must be at least 1");
        }
        if self.world.dir.as_os_str().is_empty() {
            bail!("server.toml: [world] dir must not be empty");
        }
        if !composter_bedrock::is_valid_prefix(&self.bedrock.name_prefix) {
            bail!(
                "server.toml: [bedrock] name_prefix must be at most {} printable characters without spaces",
                composter_bedrock::MAX_PREFIX_LEN
            );
        }
        if self.velocity.enabled {
            if self.online_mode {
                bail!(
                    "server.toml: [velocity] enabled = true requires online_mode = false (Velocity handles Mojang authentication)"
                );
            }
            let has_secret = !self.velocity.secret.trim().is_empty();
            let has_file = !self
                .velocity
                .secret_file
                .to_string_lossy()
                .trim()
                .is_empty();
            if has_secret && has_file {
                bail!("server.toml: [velocity] set either `secret` or `secret_file`, not both");
            }
            if !has_secret && !has_file {
                bail!(
                    "server.toml: [velocity] requires either `secret` or `secret_file` when enabled = true"
                );
            }
            if !self.bind.ip().is_loopback() && self.velocity.trusted_proxies.is_empty() {
                bail!(
                    "server.toml: [velocity] requires non-empty `trusted_proxies` when `bind` is not a loopback address"
                );
            }
            if self.bedrock.enabled && self.bedrock.online_mode.is_none() {
                bail!(
                    "server.toml: [bedrock] online_mode must be set explicitly (true or false) when [velocity] and [bedrock] are both enabled"
                );
            }
        }
        Ok(())
    }
}

fn is_valid_dns_domain(domain: &str) -> bool {
    !domain.is_empty()
        && domain.len() <= 253
        && domain.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// Reads `path`; writes the default file first when it does not exist. The second value tells
/// whether the file was just created.
pub fn load_or_create(path: &Path) -> Result<(ServerConfig, bool)> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok((
            ServerConfig::parse(&text).with_context(|| path.display().to_string())?,
            false,
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            std::fs::write(path, DEFAULT_FILE)
                .with_context(|| format!("cannot create {}", path.display()))?;
            Ok((ServerConfig::parse(DEFAULT_FILE)?, true))
        }
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_file_matches_defaults() {
        assert_eq!(
            ServerConfig::parse(DEFAULT_FILE).unwrap(),
            ServerConfig::default()
        );
    }

    #[test]
    fn numeric_game_mode_uses_survival_for_unknown_ids_not_difficulty_wrapping() {
        use GameModeSetting::*;
        // Actual Java 26.3 DedicatedServerProperties cases in VanillaGameModeSetting.java.
        for (id, expected) in [
            (0, Survival),
            (1, Creative),
            (2, Adventure),
            (3, Spectator),
            (-1, Survival),
            (4, Survival),
            (5, Survival),
            (6, Survival),
            (7, Survival),
            (i32::MIN, Survival),
            (i32::MAX, Survival),
        ] {
            for value in [id.to_string(), format!("\"{id}\"")] {
                let c = ServerConfig::parse(&format!("game_mode = {value}")).unwrap();
                assert_eq!(c.game_mode, expected, "{value}");
            }
        }
        for (input, expected) in [
            ("survival", Survival),
            ("creative", Creative),
            ("adventure", Adventure),
            ("spectator", Spectator),
            ("+1", Creative),
            ("001", Creative),
            ("\u{0662}", Adventure),
            ("\u{ff13}", Spectator),
        ] {
            let c = ServerConfig::parse(&format!("game_mode = \"{input}\"")).unwrap();
            assert_eq!(c.game_mode, expected, "{input}");
        }
        assert_eq!(ServerConfig::parse("").unwrap().game_mode, Survival);
        for bad in ["2147483648", "\"-2147483649\"", "1.5", "true", "\"bogus\""] {
            assert!(ServerConfig::parse(&format!("game_mode = {bad}")).is_err());
        }
    }

    #[test]
    fn numeric_difficulty_uses_the_dedicated_servers_wrapping_ids() {
        use DifficultySetting::*;
        // DedicatedServerProperties over the vectors from VanillaDifficultySetting.java.
        for (id, expected) in [
            (0, Peaceful),
            (1, Easy),
            (2, Normal),
            (3, Hard),
            (4, Peaceful),
            (5, Easy),
            (6, Normal),
            (7, Hard),
            (-1, Hard),
            (-2, Normal),
            (-3, Easy),
            (-4, Peaceful),
            (i32::MIN, Peaceful),
            (i32::MAX, Hard),
        ] {
            for value in [id.to_string(), format!("\"{id}\"")] {
                let c = ServerConfig::parse(&format!("difficulty = {value}")).unwrap();
                assert_eq!(c.difficulty, Some(expected), "{value}");
            }
        }
        for (input, expected) in [
            ("peaceful", Peaceful),
            ("easy", Easy),
            ("normal", Normal),
            ("hard", Hard),
            ("+3", Hard),
            ("003", Hard),
            ("\u{ff13}", Hard),
            ("-\u{0662}", Normal),
        ] {
            let c = ServerConfig::parse(&format!("difficulty = \"{input}\"")).unwrap();
            assert_eq!(c.difficulty, Some(expected), "{input}");
        }
        assert_eq!(ServerConfig::parse("").unwrap().difficulty, None);
        for value in ["2147483648", "\"-2147483649\"", "1.5", "true", "\"bogus\""] {
            assert!(
                ServerConfig::parse(&format!("difficulty = {value}")).is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn game_settings_parse_and_validate() {
        let config = ServerConfig::parse(
            "difficulty = \"hard\"\nhardcore = true\nallow_flight = true\nwhite_list = true\nenforce_whitelist = true\nplayer_idle_timeout = 5\nentity_broadcast_range_percentage = 50\npause_when_empty_seconds = 0\nresource_pack = \"https://example.invalid/p.zip\"\nrequire_resource_pack = true\nresource_pack_sha1 = \"0123456789ABCDEF0123456789ABCDEF01234567\"\n",
        )
        .unwrap();
        assert_eq!(config.difficulty, Some(DifficultySetting::Hard));
        assert!(config.hardcore && config.allow_flight && config.white_list && config.enforce_whitelist);
        let pack = config.server_resource_pack().unwrap();
        assert!(pack.required);
        assert_eq!(pack.hash, "0123456789abcdef0123456789abcdef01234567");
        // Vanilla derives the id from the url when none is given.
        assert_eq!(pack.id, composter_java::name_uuid_from_bytes(b"https://example.invalid/p.zip"));
        assert!(ServerConfig::default().server_resource_pack().is_none());
        assert!(ServerConfig::parse("player_idle_timeout = -1").is_err());
        assert!(ServerConfig::parse("resource_pack_id = \"nope\"").is_err());
        assert!(ServerConfig::parse("resource_pack_sha1 = \"abc\"").is_err());
        assert!(ServerConfig::parse("difficulty = \"impossible\"").is_err());
    }

    #[test]
    fn rcon_is_off_by_default_and_needs_a_password() {
        let c = ServerConfig::parse("motd = \"x\"").unwrap();
        assert!(!c.rcon.enabled && c.rcon.bind.port() == 25575 && c.rcon.password.is_empty());
        assert!(ServerConfig::parse("[rcon]\nenabled = true").is_err());
        let c = ServerConfig::parse("[rcon]\nenabled = true\npassword = \"pw\"\nbind = \"0.0.0.0:25576\"").unwrap();
        assert!(c.rcon.enabled && c.rcon.bind.port() == 25576);
        assert!(!format!("{:?}", c.rcon).contains("pw"), "the password stays out of logs");
    }

    #[test]
    fn online_mode_defaults_to_true_and_can_be_switched_off() {
        assert!(ServerConfig::default().online_mode);
        assert!(ServerConfig::parse("motd = \"x\"").unwrap().online_mode);
        assert!(
            !ServerConfig::parse("online_mode = false")
                .unwrap()
                .online_mode
        );
        assert!(
            ServerConfig::parse("online_mode = true")
                .unwrap()
                .online_mode
        );
        assert!(ServerConfig::parse("online_mode = \"yes\"").is_err());
    }

    #[test]
    fn partial_files_use_defaults() {
        let c = ServerConfig::parse("motd = \"hi\"\ngame_mode = \"creative\"\n").unwrap();
        assert_eq!(c.motd, "hi");
        assert_eq!(c.game_mode, GameModeSetting::Creative);
        assert_eq!(c.max_players, 20);
        assert_eq!(
            c.max_connections_per_ip, 8,
            "a file without the key still loads"
        );
        let c = ServerConfig::parse("max_connections_per_ip = 3").unwrap();
        assert_eq!(c.max_connections_per_ip, 3);
    }

    #[test]
    fn unknown_keys_and_bad_values_are_errors() {
        let error = format!("{:#}", ServerConfig::parse("motdd = \"typo\"").unwrap_err());
        assert!(error.contains("motdd"), "{error}");
        assert!(ServerConfig::parse("bind = \"not an address\"").is_err());
        assert!(ServerConfig::parse("game_mode = \"hardcore\"").is_err());
        assert_eq!(ServerConfig::parse("max_players = 0").unwrap().max_players, 0);
        assert!(ServerConfig::parse("max_connections_per_ip = 0").is_err());
        assert!(ServerConfig::parse("view_distance = 1").is_err());
        assert!(ServerConfig::parse("view_distance = 300").is_err());
        assert!(ServerConfig::parse("simulation_distance = 40").is_err());
    }

    #[test]
    fn nethernet_never_activates_implicitly_or_falls_back() {
        let defaults = ServerConfig::parse("").unwrap();
        if cfg!(feature = "nethernet") {
            assert_eq!(defaults.bedrock.transport, BedrockTransport::Nethernet);
        } else {
            assert_eq!(defaults.bedrock.transport, BedrockTransport::Raknet);
        }
        assert!(defaults.bedrock.nethernet.is_none());
        let missing = ServerConfig::parse("[bedrock]\ntransport = \"nethernet-loopback\"")
            .unwrap_err().to_string();
        if cfg!(feature = "nethernet") {
            assert!(missing.contains("requires [bedrock.nethernet]"));
        } else {
            assert!(missing.contains("--features nethernet"));
        }
    }

    #[cfg(feature = "nethernet")]
    #[test]
    fn standard_nethernet_allows_dual_edition_and_validates_settings() {
        let cfg = ServerConfig::parse(
            r#"
bind = "0.0.0.0:25565"
online_mode = false
[plugins]
enabled = true
[rcon]
enabled = true
password = "secret"
[bedrock]
transport = "nethernet"
bind = "0.0.0.0:19132"
public_ip = "203.0.113.10"
operator_domain = "play.example.test"
"#,
        )
        .unwrap();
        assert_eq!(cfg.bedrock.transport, BedrockTransport::Nethernet);
        assert_eq!(cfg.bedrock.public_ip, "203.0.113.10");

        for bad in [
            "[bedrock]\ntransport = \"nethernet\"\npublic_ip = \"not-an-ip\"",
            "[bedrock]\ntransport = \"nethernet\"\npublic_ip = \"0.0.0.0\"",
            "[bedrock]\ntransport = \"nethernet\"\npublic_ip = \"::1\"",
            "[bedrock]\ntransport = \"nethernet\"\noperator_key_file = \"\"",
            "[bedrock]\ntransport = \"nethernet\"\noperator_domain = \".bad\"",
            "[bedrock]\ntransport = \"nethernet\"\n[bedrock.nethernet]\noperator_domain = \"a\"\noperator_pkcs8_file = \"key-op.der\"\nidp_domain = \"b\"\nlevel = \"c\"\naudience = \"d\"\nallowed_xuids = [\"1\"]\ntrusted_keys = []",
        ] {
            assert!(ServerConfig::parse(bad).is_err(), "{bad}");
        }
    }

    #[cfg(feature = "nethernet")]
    #[test]
    fn isolated_profile_rejects_incompatible_settings_before_startup() {
        // Parse only: these negative cases never bind a socket or open any files.
        let valid = r#"
bind = "127.0.0.1:0"
game_mode = "survival"
[plugins]
enabled = false
[bedrock]
transport = "nethernet-loopback"
enabled = true
bind = "127.0.0.1:19132"
online_mode = true
[bedrock.nethernet]
operator_domain = "server.invalid"
operator_pkcs8_file = "key-operator.der"
idp_domain = "id.invalid"
level = "test"
audience = "test"
allowed_xuids = ["1"]
trusted_keys = [{kid="1",issuer="test",rsa_spki_file="key-auth.der"}]
"#;
        assert!(ServerConfig::parse(valid).is_ok());
        for (field, replacement) in [
            ("127.0.0.1:0", "0.0.0.0:0"),
            ("127.0.0.1:19132", "0.0.0.0:0"),
            ("127.0.0.1:19132", "127.0.0.2:0"),
            ("127.0.0.1:19132", "[::1]:0"),
            ("enabled = true", "enabled = false"),
            ("online_mode = true", ""),
            ("survival", "spectator"),
            ("game_mode", "rcon.enabled=true\nrcon.password='test'\ngame_mode"),
            ("game_mode", "velocity.enabled=true\ngame_mode"),
        ] {
            assert!(ServerConfig::parse(&valid.replace(field, replacement)).is_err(), "{replacement}");
        }
    }

    #[test]
    fn bedrock_section_is_optional_and_checked() {
        // A file from before Bedrock support has no section: the defaults apply.
        let c = ServerConfig::parse("motd = \"old\"\n").unwrap();
        assert_eq!(c.bedrock, BedrockSettings::default());
        assert!(c.bedrock.enabled);
        assert!(!c.bedrock.sign_skins);
        assert!(!c.bedrock.sub_chunk_requests);
        assert!(
            ServerConfig::parse("[bedrock]\nsub_chunk_requests = true")
                .unwrap()
                .bedrock
                .sub_chunk_requests
        );
        assert!(
            ServerConfig::parse("[bedrock]\nsign_skins = true")
                .unwrap()
                .bedrock
                .sign_skins
        );
        assert_eq!(c.bedrock.bind.port(), 19132);
        assert_eq!(c.bedrock.name_prefix, ".");

        let c = ServerConfig::parse(
            "[bedrock]\nenabled = false\nbind = \"0.0.0.0:19133\"\nname_prefix = \"BE_\"\n",
        )
        .unwrap();
        assert!(!c.bedrock.enabled);
        assert_eq!(c.bedrock.bind, "0.0.0.0:19133".parse().unwrap());
        assert_eq!(c.bedrock.name_prefix, "BE_");
        // A partial table keeps the other defaults.
        let c = ServerConfig::parse("[bedrock]\nname_prefix = \"\"\n").unwrap();
        assert!(c.bedrock.enabled && c.bedrock.name_prefix.is_empty());

        assert!(ServerConfig::parse("[bedrock]\nname_prefix = \"a b\"").is_err());
        assert!(ServerConfig::parse("[bedrock]\nname_prefix = \"toolong\"").is_err());
        assert!(ServerConfig::parse("[bedrock]\nbind = \"nope\"").is_err());
        assert!(ServerConfig::parse("[bedrock]\nunknown = 1").is_err());
        // The key words of the table are not accepted at the top level.
        assert!(ServerConfig::parse("name_prefix = \".\"").is_err());
    }

    #[test]
    fn generator_names_match_26_3_world_preset_ids_without_silent_fallback() {
        let parse = |id: &str| {
            ServerConfig::parse(&format!("[world]\ngenerator = '{id}'")).map(|c| c.world.generator)
        };
        for id in ["normal", "NORMAL", "minecraft:normal", "MINECRAFT:NoRmAl", "default", "DEFAULT"] {
            assert_eq!(parse(id).unwrap(), WorldGeneratorSetting::Normal);
        }
        for id in ["flat", "FLAT", "minecraft:flat", "Minecraft:FlAt"] {
            assert_eq!(parse(id).unwrap(), WorldGeneratorSetting::Flat);
        }
        // Unknown and unimplemented presets must not silently change terrain.
        for id in ["", " flat", "example:flat", "minecraft:amplified", "large_biomes"] {
            assert!(parse(id).is_err());
        }
    }

    #[test]
    fn quoted_world_seeds_match_java_26_3_world_options() {
        // Probed with WorldOptions.parseSeed on JDK 25, including overflow and non-BMP input.
        for (text, expected) in [
            ("", None),
            ("   ", None),
            ("  -42  ", Some(-42)),
            ("+007", Some(7)),
            ("0", Some(0)),
            ("9223372036854775807", Some(i64::MAX)),
            ("-9223372036854775808", Some(i64::MIN)),
            ("9223372036854775808", Some(-1_773_151_197)),
            ("-9223372036854775809", Some(1_304_595_159)),
            ("Glacier", Some(1_772_835_215)),
            ("A\u{1f98a}B", Some(56_893_653)),
            ("\u{5927}\u{962a}", Some(745_955)),
            ("\u{ff11}\u{ff12}\u{ff13}", Some(123)),
            ("\u{664}\u{662}", Some(42)),
            ("\u{a0}42\u{a0}", Some(4_818_242)),
            ("\u{1d7d9}\u{1d7da}", Some(1_705_745_289)),
            ("12_34", Some(46_835_007)),
            ("-0", Some(0)),
            ("1.2", Some(48_565)),
            ("\u{3000}", Some(12_288)),
            (" plain seed ", Some(963_539_719)),
        ] {
            let config = ServerConfig::parse(&format!("[world]\nseed = '{text}'")).unwrap();
            assert_eq!(config.world.seed, expected, "{text:?}");
        }
        for invalid in ["true", "1.2", "[]", "{}"] {
            assert!(ServerConfig::parse(&format!("[world]\nseed = {invalid}")).is_err());
        }
    }

    #[test]
    fn world_and_plugin_sections_are_optional_and_checked() {
        let c = ServerConfig::parse("motd = \"old\"\n").unwrap();
        assert_eq!(c.world.dir, PathBuf::from("world"));
        assert_eq!(c.world.generator, WorldGeneratorSetting::Normal);
        assert_eq!(c.world.seed, None);
        assert!(c.plugins.enabled);
        assert_eq!(c.plugins.plugins_dir, PathBuf::from("plugins"));
        assert!(c.plugins.java_home.is_empty());

        let c = ServerConfig::parse(
            "[world]\ndir = \"saves/main\"\ngenerator = \"flat\"\nseed = 42\n[plugins]\nenabled = false\njava_home = \"/opt/jdk\"\nlibs_dir = \"x\"\n",
        )
        .unwrap();
        assert_eq!(c.world.dir, PathBuf::from("saves/main"));
        assert_eq!(c.world.generator, WorldGeneratorSetting::Flat);
        assert_eq!(c.world.seed, Some(42));
        assert!(!c.plugins.enabled);
        assert_eq!(c.plugins.java_home, "/opt/jdk");
        assert_eq!(c.plugins.libs_dir, PathBuf::from("x"));
        assert_eq!(c.plugins.bridge_jar, PathBuf::from("bridge/composter-bridge.jar"));

        assert!(ServerConfig::parse("[world]\ndir = \"\"").is_err());
        assert!(ServerConfig::parse("[plugins]\nbogus = 1").is_err());
        assert!(ServerConfig::parse("[world]\nenabled = true").is_err());
    }

    #[test]
    fn creates_the_file_when_missing() {
        let dir =
            std::env::temp_dir().join(format!("composter-server-config-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server.toml");
        let _ = std::fs::remove_file(&path);
        let (config, created) = load_or_create(&path).unwrap();
        assert!(created);
        assert_eq!(config, ServerConfig::default());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), DEFAULT_FILE);
        let (_, created) = load_or_create(&path).unwrap();
        assert!(!created);
        std::fs::write(&path, "bogus = 1").unwrap();
        assert!(load_or_create(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn velocity_section_is_optional_and_checked() {
        let c = ServerConfig::parse("motd = \"old\"\n").unwrap();
        assert!(!c.velocity.enabled);
        assert!(c.velocity.resolve_secret().unwrap().is_none());

        // Enabled with online_mode = true (default) is rejected.
        assert!(ServerConfig::parse("[velocity]\nenabled = true\nsecret = \"s3cr3t\"\n").is_err());
        // Enabled without secret or secret_file is rejected.
        assert!(
            ServerConfig::parse(
                "online_mode = false\n[bedrock]\nenabled = false\n[velocity]\nenabled = true\n"
            )
            .is_err()
        );
        // Whitespace-only secret_file is rejected.
        assert!(
            ServerConfig::parse("online_mode = false\n[bedrock]\nenabled = false\n[velocity]\nenabled = true\nsecret_file = \"   \"\n")
                .is_err()
        );
        // Setting both secret and secret_file is rejected.
        assert!(
            ServerConfig::parse("online_mode = false\n[bedrock]\nenabled = false\n[velocity]\nenabled = true\nsecret = \"a\"\nsecret_file = \"b\"\n")
                .is_err()
        );
        // Non-loopback bind without trusted_proxies is rejected.
        assert!(
            ServerConfig::parse("bind = \"0.0.0.0:25565\"\nonline_mode = false\n[bedrock]\nenabled = false\n[velocity]\nenabled = true\nsecret = \"a\"\n")
                .is_err()
        );
        // Bedrock enabled without explicit [bedrock] online_mode is rejected when Velocity is enabled.
        assert!(
            ServerConfig::parse(
                "online_mode = false\n[velocity]\nenabled = true\nsecret = \"a\"\n"
            )
            .is_err()
        );

        // Valid inline secret + Bedrock independent online_mode override + trusted_proxies.
        let c = ServerConfig::parse(
            "bind = \"0.0.0.0:25565\"\nonline_mode = false\n[bedrock]\nonline_mode = true\n[velocity]\nenabled = true\nsecret = \"  my-secret  \"\ntrusted_proxies = [\"10.0.0.2\"]\n",
        )
        .unwrap();
        assert!(c.velocity.enabled);
        assert_eq!(c.bedrock.online_mode, Some(true));
        assert_eq!(
            c.velocity.trusted_proxies,
            vec!["10.0.0.2".parse::<IpAddr>().unwrap()]
        );
        let resolved = c.velocity.resolve_secret().unwrap().unwrap();
        assert_eq!(resolved.as_bytes(), b"my-secret");
        assert!(!format!("{:?}", c.velocity).contains("my-secret"));

        // Valid secret_file resolution.
        let dir = std::env::temp_dir().join(format!("composter-server-vel-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let secret_path = dir.join("forwarding.secret");
        std::fs::write(&secret_path, "file-secret-value\n").unwrap();
        let toml = format!(
            "online_mode = false\n[bedrock]\nenabled = false\n[velocity]\nenabled = true\nsecret_file = {:?}\n",
            secret_path.to_string_lossy()
        );
        let c = ServerConfig::parse(&toml).unwrap();
        assert_eq!(
            c.velocity.resolve_secret().unwrap().unwrap().as_bytes(),
            b"file-secret-value"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn java_settings_reach_the_frontend_configuration() {
        let c = ServerConfig::parse(
            "[java]\ncode_of_conduct = \"be kind\"\nresource_pack_url = \"https://example.com/p.zip\"\nresource_pack_sha1 = \"0123456789ABCDEF0123456789ABCDEF01234567\"\nresource_pack_required = true\ntransfer_to = \"other.example.com:25570\"\nserver_links = [{ type = \"website\", url = \"https://example.com\" }, { label = \"Rules\", url = \"https://example.com/rules\" }]\n",
        )
        .unwrap();
        let mut java = JavaConfig::default();
        c.java.apply(&mut java).unwrap();
        assert_eq!(java.server_links[0].kind, Some(6));
        assert_eq!(java.server_links[1].kind, None);
        assert_eq!(java.code_of_conduct.as_deref(), Some("be kind"));
        let pack = java.resource_pack.unwrap();
        assert!(pack.required && pack.hash.starts_with("0123456789abcdef"));
        assert_eq!(java.transfer_target, Some(("other.example.com".into(), 25570)));
        assert!(!java.minecart_improvements);
        let flags = ServerConfig::parse("[java]\nminecart_improvements = true\nplayer_chat = true\n").unwrap();
        let mut java = JavaConfig::default();
        flags.java.apply(&mut java).unwrap();
        assert!(java.minecart_improvements && flags.java.player_chat);
        assert!(!ServerConfig::parse("").unwrap().java.player_chat);
        assert!(ServerConfig::parse("[java]\nresource_pack_sha1 = \"xyz\"\n").is_err());
        assert!(ServerConfig::parse("[java]\ntransfer_to = \"nohost\"\n").is_err());
        assert!(ServerConfig::parse("[java]\nwelcome_dialog = \"{\"\n").is_err());
        assert!(ServerConfig::parse("[java]\nserver_links = [{ type = \"nope\", url = \"x\" }]\n").is_err());
    }
}

#[cfg(test)]
mod operations_settings_tests {
    use super::*;

    #[test]
    fn registry_cache_is_opt_in_and_requires_a_java_listener() {
        let setting = "[java]\nregistry_fallback_file = \"registry-777.bin\"";
        let config = ServerConfig::parse(setting).unwrap();
        let mut java = JavaConfig::default();
        assert!(java.registry_fallback_file.is_none());
        assert!(ServerConfig::default().java.registry_fallback_file.is_none());
        config.java.apply(&mut java).unwrap();
        assert_eq!(java.registry_fallback_file.as_deref(), Some(Path::new("registry-777.bin")));
        assert!(ServerConfig::parse("[java]\nregistry_fallback_file = \"\"").is_err());
        let isolated = format!("{setting}\n[bedrock]\ntransport = \"nethernet-loopback\"");
        assert!(ServerConfig::parse(&isolated).unwrap_err().to_string().contains("registry_fallback_file"));
    }

    #[test]
    fn player_certificate_keys_are_explicit_and_require_authenticated_enforcement() {
        let setting = r#"player_certificate_keys_file = "keys.json""#;
        let config = ServerConfig::parse(setting).unwrap();
        assert_eq!(config.player_certificate_keys_file.as_deref(), Some(Path::new("keys.json")));
        assert!(ServerConfig::default().player_certificate_keys_file.is_none());
        assert!(!config.java.relay_signed_chat);
        let relay = "[java]\nrelay_signed_chat = true";
        assert!(ServerConfig::parse(&format!("{relay}\nplayer_chat = true")).is_err());
        assert!(ServerConfig::parse(&format!("{setting}\n{relay}")).is_err());
        assert!(ServerConfig::parse(&format!("{setting}\n{relay}\nplayer_chat = true")).is_ok());
        assert!(ServerConfig::parse(r#"player_certificate_keys_file = """#).is_err());
        for conflict in ["online_mode = false", "enforce_secure_profile = false"] {
            assert!(ServerConfig::parse(&format!("{conflict}\n{setting}")).is_err());
        }
        let isolated = format!("{setting}\n[bedrock]\ntransport = \"nethernet-loopback\"");
        let err = ServerConfig::parse(&isolated).unwrap_err();
        assert!(err.to_string().contains("requires a Java listener"));
    }

    #[test]
    fn the_template_carries_the_vanilla_defaults() {
        let c = ServerConfig::parse(DEFAULT_FILE).unwrap();
        assert_eq!(c.op_permission_level, 4);
        assert_eq!(c.function_permission_level, 2);
        assert!(c.generate_structures && c.broadcast_console_to_ops && c.broadcast_rcon_to_ops);
        assert_eq!(c.generator_settings, "{}");
        assert_eq!(c.max_chained_neighbor_updates, 1_000_000);
        assert_eq!(ServerConfig::pack_list(&c.initial_enabled_packs), ["vanilla"]);
        assert!(ServerConfig::pack_list(&c.initial_disabled_packs).is_empty());
        assert_eq!((c.rate_limit, c.chat_spam_threshold_seconds, c.command_spam_threshold_seconds), (0, 10, 10));
        assert!(!c.enable_code_of_conduct && c.enforce_secure_profile);
        assert_eq!(c, ServerConfig::default());
    }

    #[test]
    fn dedicated_properties_bound_broadcast_range_and_require_generator_objects() {
        for (input, expected) in [
            (-1, 10), (0, 10), (5, 10), (10, 10), (50, 50), (1000, 1000),
            (2000, 1000), (30_000_000, 1000),
        ] {
            let config = ServerConfig::parse(&format!("entity_broadcast_range_percentage = {input}")).unwrap();
            assert_eq!(config.entity_broadcast_range_percentage, expected);
        }
        assert!(ServerConfig::parse("entity_broadcast_range_percentage = 2147483648").is_err());
        for input in ["", "{}", r#"{"layers":[]}"#] {
            assert!(ServerConfig::parse(&format!("generator_settings = '{input}'")).is_ok());
        }
        for input in ["[]", "123", "null", "true", "foo", "[1]"] {
            assert!(ServerConfig::parse(&format!("generator_settings = '{input}'")).is_err());
        }
    }

    #[test]
    fn out_of_range_values_are_refused() {
        assert!(ServerConfig::parse("op_permission_level = 5").is_err());
        assert!(ServerConfig::parse("function_permission_level = 0").is_err());
        assert!(ServerConfig::parse("function_permission_level = 5").is_err());
        assert!(ServerConfig::parse("rate_limit = -1").is_err());
        assert!(ServerConfig::parse("generator_settings = \"{nope\"").is_err());
        assert!(ServerConfig::parse("op_permission_level = 2\nfunction_permission_level = 4").is_ok());
    }

    #[test]
    fn pack_lists_split_on_commas() {
        assert_eq!(ServerConfig::pack_list(" vanilla , file/extra,,"), ["vanilla", "file/extra"]);
    }

    #[test]
    fn the_code_of_conduct_is_read_from_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let off = ServerConfig::default();
        assert_eq!(off.code_of_conduct(dir.path()).unwrap(), None);
        let on = ServerConfig::parse("enable_code_of_conduct = true").unwrap();
        assert!(on.code_of_conduct(dir.path()).is_err(), "no file");
        let folder = dir.path().join("codeofconduct");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("de_de.txt"), "Sei nett.").unwrap();
        assert_eq!(on.code_of_conduct(dir.path()).unwrap().as_deref(), Some("Sei nett."));
        std::fs::write(folder.join("en_us.txt"), "Be kind.\r\nAlways.").unwrap();
        assert_eq!(on.code_of_conduct(dir.path()).unwrap().as_deref(), Some("Be kind.\nAlways."));
        assert_eq!(
            on.code_of_conduct_for(dir.path(), "DE_DE").unwrap().as_deref(),
            Some("Sei nett.")
        );
        assert_eq!(
            on.code_of_conduct_for(dir.path(), "ja_jp").unwrap().as_deref(),
            Some("Be kind.\nAlways.")
        );
        assert_eq!(
            on.code_of_conduct_for(dir.path(), "../de_de").unwrap().as_deref(),
            Some("Be kind.\nAlways.")
        );
    }

    #[test]
    fn resource_pack_sha1_and_legacy_level_type_match_vanilla() {
        assert_eq!(
            ServerConfig::parse("[world]\ngenerator = \"default\"")
                .unwrap()
                .world
                .generator,
            WorldGeneratorSetting::Normal
        );
        let upper = "0123456789ABCDEF0123456789ABCDEF01234567";
        let cfg = ServerConfig::parse(&format!(
            "resource_pack = \"https://example.invalid/p.zip\"\nresource_pack_sha1 = \"  {upper}  \"\n"
        ))
        .unwrap();
        let pack = cfg.server_resource_pack().unwrap();
        assert_eq!(pack.hash, upper.to_ascii_lowercase());
        assert_eq!(pack.id, composter_java::name_uuid_from_bytes(b"https://example.invalid/p.zip"));
        assert!(ServerConfig::parse("resource_pack_sha1 = \"not-sha1\"").is_err());
        assert!(ServerConfig::parse("resource_pack_sha1 = \"0123\"").is_err());
        assert!(ServerConfig::parse("resource_pack_id = \"not-a-uuid\"").is_err());
    }
}

#[cfg(test)]
#[test]
fn bedrock_resource_pack_settings_are_local_and_explicit() {
    let root = tempfile::tempdir().unwrap();
    let mut cfg = ServerConfig::parse(r#"
        [bedrock]
        require_resource_packs = true
        resource_packs = [{file = "demo.mcpack", uuid = "27a5225c-748e-48ce-b074-c54d17ead313", version = [1, 0, 0]}]
    "#).unwrap().bedrock;
    assert!(cfg.load_packs(root.path()).is_err());
    std::fs::write(root.path().join("demo.mcpack"), b"PK\x03\x04test").unwrap();
    assert_eq!(cfg.load_packs(root.path()).unwrap().len(), 1);
    cfg.resource_packs.push(cfg.resource_packs[0].clone());
    assert!(cfg.load_packs(root.path()).is_err());
    cfg.resource_packs.pop();
    cfg.resource_packs[0].file = "../demo.mcpack".into();
    assert!(cfg.load_packs(root.path()).is_err());
    cfg.resource_packs.clear();
    assert!(cfg.load_packs(root.path()).is_err());
}

#[cfg(test)]
#[test]
fn bedrock_volume_settings_load_one_bounded_local_nbt_compound() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("bedrock_volumes");
    let config = r#"
        [[bedrock.volumes]]
        identifier = "example:volume"
        instance = "example:spawn"
        dimension = 0
        min = [-8, 60, -8]
        max = [8, 80, 8]
        engine_version = "1.26.60"
        components_file = "spawn.nbt"
    "#;
    assert!(
        BedrockSettings::default()
            .load_volumes(&root)
            .unwrap()
            .is_empty()
    );
    let mut settings = ServerConfig::parse(config).unwrap().bedrock;
    assert!(settings.load_volumes(&root).is_err());
    std::fs::create_dir(&root).unwrap();
    let file = root.join("spawn.nbt");
    assert!(settings.load_volumes(&root).is_err());
    std::fs::write(&file, [10, 0, 0]).unwrap();
    assert_eq!(settings.load_volumes(&root).unwrap().len(), 1);
    settings.volumes.push(settings.volumes[0].clone());
    let duplicate_error = settings.load_volumes(&root).err().unwrap();
    assert!(
        duplicate_error
            .to_string()
            .contains("duplicate Bedrock volume instance")
    );
    settings.volumes.pop();
    let mut invalid_dimension =
        ServerConfig::parse(&config.replace("dimension = 0", "dimension = 3"))
            .unwrap()
            .bedrock;
    assert!(invalid_dimension.load_volumes(&root).is_err());
    invalid_dimension.enabled = false;
    assert!(invalid_dimension.load_volumes(&root).unwrap().is_empty());

    std::fs::write(&file, [10, 0, 0, 0]).unwrap();
    assert!(settings.load_volumes(&root).is_err());
    std::fs::write(&file, [0; 65_537]).unwrap();
    let error = settings.load_volumes(&root).err().unwrap();
    assert!(error.to_string().contains("exceeds 65536 bytes"));

    settings.volumes[0].components_file = "../spawn.nbt".into();
    std::fs::write(directory.path().join("spawn.nbt"), [10, 0, 0]).unwrap();
    assert!(settings.load_volumes(&root).is_err());
    settings.volumes.resize(65, settings.volumes[0].clone());
    let error = settings.load_volumes(&root).err().unwrap();
    assert!(error.to_string().contains("at most 64 Bedrock volumes"));
}

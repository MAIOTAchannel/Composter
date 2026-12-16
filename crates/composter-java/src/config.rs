use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

/// Mojang's session server.
pub const DEFAULT_SESSION_SERVER: &str = "https://sessionserver.mojang.com";

/// Shared secret for VelocityMC modern forwarding (`velocity:player_info`).
///
/// Its `Debug` implementation prints `[REDACTED]` so the secret cannot leak into logs.
#[derive(Clone, Eq)]
pub struct VelocitySecret(Vec<u8>);

impl VelocitySecret {
    pub fn new(secret: impl Into<Vec<u8>>) -> Self {
        Self(secret.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<Vec<u8>> for VelocitySecret {
    fn from(value: Vec<u8>) -> Self {
        Self(value)
    }
}

impl From<String> for VelocitySecret {
    fn from(value: String) -> Self {
        Self(value.into_bytes())
    }
}

impl From<&str> for VelocitySecret {
    fn from(value: &str) -> Self {
        Self(value.as_bytes().to_vec())
    }
}

impl fmt::Debug for VelocitySecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl PartialEq for VelocitySecret {
    fn eq(&self, other: &Self) -> bool {
        if self.0.len() != other.0.len() {
            return false;
        }
        let mut diff = 0u8;
        for (&a, &b) in self.0.iter().zip(other.0.iter()) {
            diff |= a ^ b;
        }
        std::hint::black_box(diff) == 0
    }
}

/// One link of the pause screen (`server_links` packet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerLinkConfig {
    /// A known link type of the protocol (0 bug report, 1 community guidelines, 2 support, 3 status,
    /// 4 feedback, 5 community, 6 website, 7 forums, 8 news, 9 announcements), or `None` for a
    /// custom `label`.
    pub kind: Option<u8>,
    pub label: String,
    pub url: String,
}

pub use composter_core::ServerResourcePack as ResourcePackConfig;

#[derive(Debug, Clone)]
pub struct JavaConfig {
    /// Shared texture converter when both editions are enabled.
    pub skin_bridge: Option<std::sync::Arc<composter_skins::SkinBridge>>,
    /// Address to listen on. Port 0 picks a free port (see `JavaFrontend::local_addr`).
    pub bind: SocketAddr,
    pub motd: String,
    /// Packets of at least this many bytes are compressed; negative disables compression.
    pub compression_threshold: i32,
    /// `true`: players are authenticated with the Mojang session server and the connection is
    /// encrypted. `false` (the default here): offline mode, anyone can join under any name.
    ///
    /// Mutually exclusive with `velocity_secret = Some(_)`.
    pub online_mode: bool,
    /// VelocityMC modern forwarding secret (`velocity:player_info`). When `Some`, players must
    /// connect through a Velocity proxy configured with the same secret.
    ///
    /// Mutually exclusive with `online_mode = true`; [`crate::JavaFrontend::start`] rejects
    /// configurations that enable both or provide an empty or whitespace-only secret.
    pub velocity_secret: Option<VelocitySecret>,
    /// Allowlist of proxy IP addresses permitted to connect when `velocity_secret` is `Some`.
    /// When empty, any peer IP may attempt Velocity forwarding (verified by the shared secret).
    pub trusted_proxies: Vec<IpAddr>,
    /// Base URL of the session server used in online mode; `/session/minecraft/hasJoined` is
    /// appended. Only tests with a local fake server need to change it.
    pub session_server: String,
    /// How often a keep-alive is sent; the client must answer before the next one is due.
    /// Vanilla uses 15 seconds.
    pub keep_alive_interval: Duration,
    /// Deadline for handshake, login and configuration together (vanilla: 30 seconds).
    pub setup_timeout: Duration,
    /// Deadline for the first packet (the handshake), counted from the connection (default 5 s).
    pub first_packet_timeout: Duration,
    /// Deadline for the login hello, counted from the connection (default 10 s).
    pub login_hello_timeout: Duration,
    /// Simultaneous connections allowed from one IP address; further ones are closed at accept.
    pub max_connections_per_ip: usize,
    /// Accept clients that another server transferred here (`Intent::Transfer`); vanilla's
    /// `accept-transfers`, off by default.
    pub accept_transfers: bool,
    /// Vanilla's `enable-status`: answer server list pings (on by default).
    pub enable_status: bool,
    /// Vanilla's `hide-online-players`: leave the player counts out of the status response.
    pub hide_online_players: bool,
    /// Maximum average packet rate per second; zero disables rate limiting.
    pub rate_limit: i32,
    /// Requires a signature in online mode. Set player_certificate_keys_file for verification.
    pub enforce_secure_profile: bool,
    /// Forward validated unedited chat in player-chat mode. Requires pinned keys.
    pub relay_signed_chat: bool,
    /// Local 26.3 inline registries for peers that do not confirm the vanilla core pack.
    pub registry_fallback_file: Option<std::path::PathBuf>,
    /// Opt-in trust store (Mojang services public keys JSON) for incoming Java chat.
    /// Only valid with authenticated, enforced profiles. No keys are fetched over the network.
    pub player_certificate_keys_file: Option<std::path::PathBuf>,
    /// Links of the pause screen, sent in the configuration state.
    pub server_links: Vec<ServerLinkConfig>,
    /// A resource pack pushed in the configuration state; joining waits for the answer.
    pub resource_pack: Option<ResourcePackConfig>,
    /// The code of conduct players must accept before joining (the client remembers acceptance).
    pub code_of_conduct: Option<String>,
    /// A dialog (JSON of the dialog registry format) shown in the configuration state; joining
    /// continues when one of its custom actions answers.
    pub welcome_dialog: Option<String>,
    /// Sends every client that was not transferred here on to this server (`host`, `port`)
    /// after configuring, with a cookie that tells the target where it came from.
    pub transfer_target: Option<(String, u16)>,
    /// Enables the experimental minecart improvements (`minecraft:minecart_improvements`): clients
    /// are told the feature is on and minecarts move with `move_minecart_along_track` steps.
    pub minecart_improvements: bool,
    /// Extra lines for the crash reports of clients (`custom_report_details`, at most 32 entries);
    /// nothing is sent when empty (vanilla servers send none).
    pub report_details: Vec<(String, String)>,
    /// Sends a `ping` while configuring and waits for no answer (a latency probe of the setup).
    pub configuration_ping: bool,
    /// How long the interactive configuration steps (code of conduct, resource pack, dialog)
    /// may take on top of `setup_timeout`.
    pub interactive_timeout: Duration,
}

impl JavaConfig {
    /// Time allowed for the handshake, login and configuration together.
    pub fn setup_limit(&self) -> Duration {
        let interactive = self.code_of_conduct.is_some()
            || self.resource_pack.is_some()
            || self.welcome_dialog.is_some();
        self.setup_timeout + if interactive { self.interactive_timeout } else { Duration::ZERO }
    }
}

impl Default for JavaConfig {
    fn default() -> Self {
        Self {
            skin_bridge: None,
            bind: SocketAddr::from(([127, 0, 0, 1], 25565)),
            motd: "Composter".to_string(),
            compression_threshold: 256,
            online_mode: false,
            velocity_secret: None,
            trusted_proxies: Vec::new(),
            session_server: DEFAULT_SESSION_SERVER.to_string(),
            keep_alive_interval: Duration::from_secs(15),
            setup_timeout: Duration::from_secs(30),
            first_packet_timeout: Duration::from_secs(5),
            login_hello_timeout: Duration::from_secs(10),
            max_connections_per_ip: 8,
            accept_transfers: false,
            enable_status: true,
            hide_online_players: false,
            rate_limit: 0,
            enforce_secure_profile: false,
            relay_signed_chat: false,
            registry_fallback_file: None,
            player_certificate_keys_file: None,
            server_links: Vec::new(),
            resource_pack: None,
            code_of_conduct: None,
            welcome_dialog: None,
            transfer_target: None,
            minecart_improvements: false,
            report_details: Vec::new(),
            configuration_ping: false,
            interactive_timeout: Duration::from_secs(120),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let c = JavaConfig::default();
        assert_eq!(c.max_connections_per_ip, 8);
        assert_eq!(c.first_packet_timeout, Duration::from_secs(5));
        assert_eq!(c.login_hello_timeout, Duration::from_secs(10));
        assert_eq!(c.setup_timeout, Duration::from_secs(30));
        assert!(c.velocity_secret.is_none());
        assert!(c.trusted_proxies.is_empty());
    }
}

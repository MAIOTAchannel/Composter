//! NetherNet frontend entry points (`bind_nethernet` for standard Java+Bedrock servers,
//! `bind_nethernet_loopback` for the isolated loopback profile). Signaling alone cannot admit
//! a player in online mode: the peer must complete the existing online login over verified DTLS.
use super::{
    AuthTrust, BedrockConfig, BedrockFrontend, Conn, SHUTDOWN_GRACE, Shared, StartError, gate,
    is_valid_prefix, session_task,
};
use composter_bedrock_protocol::{ProtocolVersion, auth::VerifiedIdentity};
use composter_core::{ServerHandle, session::GameMode};
pub use composter_nethernet::Operator;
use composter_nethernet::{KeyLookup, Listener, ServerInfo, StandardConfig, Trust};
use std::{net::Ipv4Addr, sync::Arc};
use tokio::{sync::watch, task::JoinSet};

pub struct Options {
    pub operator: Operator,
    /// Expected signaling IDP; never derived from the unverified SDP.
    pub idp_domain: String,
    pub level: String,
    /// Local admission policy applied to the verified token before ICE.
    pub authorize: Arc<dyn Fn(&VerifiedIdentity) -> bool + Send + Sync>,
}

pub struct StandardOptions {
    pub operator: Operator,
    pub level: String,
    pub public_ip: Option<Ipv4Addr>,
}

struct Policy {
    auth: AuthTrust,
    domain: String,
    strict_idp: bool,
    authorize: Arc<dyn Fn(&VerifiedIdentity) -> bool + Send + Sync>,
}
impl Trust for Policy {
    fn idp_domain(&self) -> &str {
        &self.domain
    }
    fn audience(&self) -> &str {
        &self.auth.audience
    }
    fn key<'a>(&'a self, kid: &'a str) -> KeyLookup<'a> {
        Box::pin(async move {
            let trusted = self.auth.token_keys.key(kid).await.ok()?;
            Some((trusted.key, trusted.issuer))
        })
    }
    fn authorize(&self, identity: &VerifiedIdentity) -> bool {
        (self.authorize)(identity)
    }
    fn strict_idp_domain(&self) -> bool {
        self.strict_idp
    }
}

pub(super) fn same_player(bound: &VerifiedIdentity, login: &VerifiedIdentity) -> bool {
    // Bind all authenticated service claims, not just the display name or an opaque
    // network ID. In particular, do not accept a key change or token->chain downgrade.
    bound == login
}

fn validate_common(config: &BedrockConfig) -> Result<(), StartError> {
    if config.xbox_auth {
        return Err(StartError::XboxAuthUnsupported);
    }
    if !is_valid_prefix(&config.name_prefix) {
        return Err(StartError::InvalidPrefix(config.name_prefix.clone()));
    }
    super::volumes::validate(&config.volumes).map_err(StartError::InvalidVolumes)
}

fn build_server_info(
    shared: &Arc<Shared>,
    level: String,
    game_type: u8,
) -> Box<dyn Fn() -> ServerInfo + Send + Sync> {
    let status = Arc::clone(shared);
    Box::new(move || {
        let version = ProtocolVersion::newest();
        let max_players = status.core.max_players();
        ServerInfo {
            name: status.config.motd.clone(),
            protocol: version.number(),
            version: version.game_version().into(),
            level: level.clone(),
            players: status.core.player_count().min(max_players),
            max_players,
            game_type,
        }
    })
}

fn spawn_frontend(
    mut listener: Listener,
    shared: Arc<Shared>,
    sessions: gate::PendingGate,
) -> BedrockFrontend {
    let local_addr = listener.local_addr();
    let (stop, mut stopped) = watch::channel(false);
    let task = tokio::spawn(async move {
        let mut active = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let Some(conn) = accepted else { break };
                    let Some(permit) = sessions.try_acquire(conn.peer_addr().ip()) else { continue };
                    let shared = Arc::clone(&shared);
                    let stopped = stopped.clone();
                    active.spawn(async move {
                        let _permit = permit;
                        session_task(Conn::new_nethernet(conn), shared, stopped).await;
                    });
                }
                Some(_) = active.join_next(), if !active.is_empty() => {}
                _ = stopped.changed() => break,
            }
        }
        let drain = async { while active.join_next().await.is_some() {} };
        if tokio::time::timeout(SHUTDOWN_GRACE, drain).await.is_err() {
            active.abort_all();
        }
        drop(listener);
    });
    BedrockFrontend {
        local_addr,
        stop,
        task,
    }
}

impl BedrockFrontend {
    /// Start a standard NetherNet frontend (supports online Mojang JWKS auth or offline mode,
    /// any IPv4 bind address, and running alongside the Java frontend).
    pub async fn bind_nethernet(
        config: BedrockConfig,
        core: ServerHandle,
        options: StandardOptions,
    ) -> Result<Self, StartError> {
        let trust = if config.online_mode {
            Some(AuthTrust::production().map_err(StartError::Online)?)
        } else {
            None
        };
        Self::bind_nethernet_with_trust(config, core, trust, options).await
    }

    /// Like [`bind_nethernet`](Self::bind_nethernet) with explicit trust anchors for testing.
    pub async fn bind_nethernet_with_trust(
        config: BedrockConfig,
        core: ServerHandle,
        trust: Option<AuthTrust>,
        options: StandardOptions,
    ) -> Result<Self, StartError> {
        validate_common(&config)?;
        let trust = if config.online_mode {
            Some(trust.ok_or_else(|| {
                StartError::Online("NetherNet online mode requires trust".into())
            })?)
        } else {
            None
        };
        let game_type = match config.game_mode {
            GameMode::Survival | GameMode::Spectator => 0,
            GameMode::Creative => 1,
            GameMode::Adventure => 2,
        };
        if let Some(auth) = &trust {
            let keys = Arc::clone(&auth.token_keys);
            tokio::spawn(async move { keys.prefetch().await });
            tracing::info!("Bedrock online mode (NetherNet): Xbox Live logins required");
        }
        let policy: Option<Arc<dyn Trust>> = trust.as_ref().map(|auth| {
            Arc::new(Policy {
                auth: auth.clone(),
                domain: String::new(),
                strict_idp: false,
                authorize: Arc::new(|_| true),
            }) as Arc<dyn Trust>
        });
        let sessions = gate::PendingGate::new(config.max_sessions, config.max_sessions_per_ip);
        let gate = gate::PendingGate::new(config.max_pending_sessions, config.max_pending_per_ip);
        let bind_addr = config.bind;
        let max_peers = config.max_sessions;
        let shared = Arc::new(Shared {
            config,
            core,
            gate,
            trust,
            names: Arc::default(),
        });
        let online = policy.is_some();
        let info = build_server_info(&shared, options.level, game_type);
        let listener = Listener::bind(
            bind_addr,
            StandardConfig {
                info,
                trust: policy,
                operator: options.operator,
                max_peers,
                public_ip: options.public_ip,
            },
        )
        .await
        .map_err(|err| StartError::Online(format!("NetherNet signaling: {err}")))?;
        let frontend = spawn_frontend(listener, shared, sessions);
        tracing::info!(
            local_addr = %frontend.local_addr(),
            online,
            "Bedrock Edition NetherNet listener started"
        );
        Ok(frontend)
    }

    /// Start a separate, online-only NetherNet frontend, not a RakNet listener.
    /// No automatic CLI activation. Use a supplied trust store and operator key.
    pub async fn bind_nethernet_loopback(
        config: BedrockConfig,
        core: ServerHandle,
        auth: AuthTrust,
        options: Options,
    ) -> Result<Self, StartError> {
        validate_common(&config)?;
        if !config.online_mode
            || config.bind.ip() != Ipv4Addr::LOCALHOST
            || options.idp_domain.is_empty()
            || auth.audience.is_empty()
        {
            return Err(StartError::Online(
                "NetherNet requires online mode, explicit IDP/audience and 127.0.0.1".into(),
            ));
        }
        let game_type = match config.game_mode {
            GameMode::Survival => 0,
            GameMode::Creative => 1,
            GameMode::Adventure => 2,
            GameMode::Spectator => {
                return Err(StartError::Online(
                    "NetherNet cannot advertise spectator mode".into(),
                ));
            }
        };
        let Options {
            operator,
            idp_domain,
            level,
            authorize,
        } = options;
        let policy = Policy {
            auth: auth.clone(),
            domain: idp_domain,
            strict_idp: true,
            authorize,
        };
        let sessions = gate::PendingGate::new(config.max_sessions, config.max_sessions_per_ip);
        let gate = gate::PendingGate::new(config.max_pending_sessions, config.max_pending_per_ip);
        let port = config.bind.port();
        let shared = Arc::new(Shared {
            config,
            core,
            gate,
            trust: Some(auth),
            names: Arc::default(),
        });
        let info = build_server_info(&shared, level, game_type);
        let listener = Listener::bind_loopback(
            port,
            composter_nethernet::Config {
                info,
                trust: Arc::new(policy),
                operator,
            },
        )
        .await
        .map_err(|err| StartError::Online(format!("NetherNet signaling: {err}")))?;
        Ok(spawn_frontend(listener, shared, sessions))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_bedrock_protocol::{auth::AuthMethod, forge::SigningIdentity};

    #[test]
    fn binding_rejects_changed_account_key_or_method() {
        let bound = VerifiedIdentity {
            xuid: 7331,
            display_name: "Local".into(),
            playfab_id: "fixture".into(),
            title_id: "game".into(),
            client_key: SigningIdentity::generate().public_key(),
            method: AuthMethod::Token,
        };
        assert!(same_player(&bound, &bound.clone()));
        assert!(!same_player(
            &bound,
            &VerifiedIdentity {
                xuid: 7332,
                ..bound.clone()
            }
        ));
        assert!(!same_player(
            &bound,
            &VerifiedIdentity {
                client_key: SigningIdentity::generate().public_key(),
                ..bound.clone()
            }
        ));
        assert!(!same_player(
            &bound,
            &VerifiedIdentity {
                method: AuthMethod::MojangChain,
                ..bound.clone()
            }
        ));
    }
}

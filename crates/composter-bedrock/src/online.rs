//! Online mode: proving who a client is against Minecraft services.
//!
//! The pure checks (signatures, claims, chain) live in `composter_bedrock_protocol::auth`. This module
//! adds what needs I/O: finding the key that signed a multiplayer token and running the checks
//! off the async worker threads. See that module's docs for the scheme and its sources.
//!
//! # Trust
//!
//! [`AuthTrust`] is everything the server believes: the root keys of the legacy chain, the
//! audience of the token and a [`TokenKeySource`] that yields the service's signing keys.
//! Production defaults ([`AuthTrust::production`]) are Mojang's root key and a [`JwksKeySource`]
//! that discovers the service through `client.discovery.minecraft-services.net`; tests inject
//! their own with [`BedrockFrontend::bind_with_trust`](crate::BedrockFrontend::bind_with_trust).
//! There is deliberately no `server.toml` setting for any of it.
//!
//! # Failing closed
//!
//! A key that cannot be fetched means the login is refused ([`AuthError::KeysUnavailable`]),
//! never accepted. Fetches are rate limited (a failed or unknown-key refresh is not retried
//! before [`JwksConfig::min_refresh_interval`]), so an attacker presenting made-up key ids cannot
//! make the server hammer the service, and one fetch serves every login waiting for it.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use composter_bedrock_protocol::ProtocolVersion;
use composter_bedrock_protocol::auth::{
    self, AuthError, MULTIPLAYER_AUDIENCE, RsaVerifyingKey, TrustAnchors, VerifiedIdentity,
};
use composter_bedrock_protocol::login::RawLogin;
use serde_json::{Map, Value};
use tokio::sync::watch;
use tokio::time::Instant;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A signing key of the authorization service together with the issuer it signs for.
#[derive(Debug, Clone)]
pub struct TrustedTokenKey {
    pub key: RsaVerifyingKey,
    /// The `iss` value tokens signed with this key must carry.
    pub issuer: String,
}

/// Why a [`TokenKeySource`] gave no key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyError {
    /// The source has no key with that id.
    Unknown,
    /// The source could not find out (network failure, bad answer, rate limit).
    Unavailable(String),
}

/// Where the keys that verify multiplayer tokens come from.
pub trait TokenKeySource: Send + Sync {
    /// The key named `key_id` (the `kid` header of a token).
    fn key<'a>(&'a self, key_id: &'a str) -> BoxFuture<'a, Result<TrustedTokenKey, KeyError>>;

    /// Called once at startup so the first login does not pay for the discovery. The default
    /// does nothing.
    fn prefetch(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// Everything online mode trusts. See the module docs.
#[derive(Clone)]
pub struct AuthTrust {
    /// Root keys of the legacy certificate chain.
    pub anchors: TrustAnchors,
    /// Expected `aud` of multiplayer tokens.
    pub audience: String,
    /// Source of the token signing keys.
    pub token_keys: Arc<dyn TokenKeySource>,
}

impl std::fmt::Debug for AuthTrust {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthTrust")
            .field("audience", &self.audience)
            .finish_non_exhaustive()
    }
}

impl AuthTrust {
    /// Mojang's root key and the real Minecraft services key discovery.
    pub fn production() -> Result<Self, String> {
        Ok(Self::new(
            TrustAnchors::mojang(),
            Arc::new(JwksKeySource::new(JwksConfig::production())?),
        ))
    }

    /// Custom anchors and key source with the standard audience.
    pub fn new(anchors: TrustAnchors, token_keys: Arc<dyn TokenKeySource>) -> Self {
        Self {
            anchors,
            audience: MULTIPLAYER_AUDIENCE.to_owned(),
            token_keys,
        }
    }
}

/// A fixed set of keys (tests).
#[derive(Debug, Clone, Default)]
pub struct StaticKeySource {
    keys: HashMap<String, TrustedTokenKey>,
}

impl StaticKeySource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_key(mut self, key_id: &str, key: RsaVerifyingKey, issuer: &str) -> Self {
        self.keys.insert(
            key_id.to_owned(),
            TrustedTokenKey {
                key,
                issuer: issuer.to_owned(),
            },
        );
        self
    }
}

impl TokenKeySource for StaticKeySource {
    fn key<'a>(&'a self, key_id: &'a str) -> BoxFuture<'a, Result<TrustedTokenKey, KeyError>> {
        Box::pin(async move { self.keys.get(key_id).cloned().ok_or(KeyError::Unknown) })
    }
}

// ---------------------------------------------------------------------------------------------
// Key discovery over HTTPS
// ---------------------------------------------------------------------------------------------

/// Where the production keys come from: the Minecraft services discovery document, which names
/// the authorization service (`serviceEnvironments.auth.prod.issuer`); its
/// `/.well-known/openid-configuration` names the JWKS (`jwks_uri`) and the token issuer.
/// gophertunnel: `minecraft/service/discovery.go`, `token.go` (`VerifierContext`),
/// `jwks.go`; Cloudburst: `EncryptionUtils`.
const DISCOVERY_BASE: &str =
    "https://client.discovery.minecraft-services.net/api/v1.0/discovery/MinecraftPE/builds/";
/// Largest document fetched from the service (real ones: discovery about 10 KiB, JWKS 2 KiB).
const MAX_DOCUMENT_BYTES: usize = 512 * 1024;
/// Most keys read from a JWKS.
const MAX_KEYS: usize = 32;

#[derive(Debug, Clone)]
pub struct JwksConfig {
    /// URL of the discovery document.
    pub discovery_url: String,
    /// A fetch that failed, or that did not produce the wanted key, is not repeated before this.
    pub min_refresh_interval: Duration,
    /// Timeout of one HTTP request (connect and total).
    pub request_timeout: Duration,
    /// Refuse plain `http` URLs (always true in production; tests turn it off for a loopback
    /// server).
    pub https_only: bool,
}

impl JwksConfig {
    pub fn production() -> Self {
        Self {
            discovery_url: format!(
                "{DISCOVERY_BASE}{}",
                ProtocolVersion::newest().game_version()
            ),
            min_refresh_interval: Duration::from_secs(60),
            request_timeout: Duration::from_secs(10),
            https_only: true,
        }
    }
}

#[derive(Default)]
struct KeyCache {
    /// The `iss` of tokens (from the OpenID configuration), once discovered.
    issuer: Option<String>,
    jwks_uri: Option<String>,
    keys: HashMap<String, RsaVerifyingKey>,
    last_attempt: Option<Instant>,
    /// Shared notification for a detached refresh currently in flight.
    in_flight: Option<watch::Receiver<Option<Result<(), String>>>>,
}

struct JwksInner {
    http: reqwest::Client,
    config: JwksConfig,
    /// Never held across an `.await`: refreshes run in a detached task so a cancelled caller
    /// cannot abort an in-flight key fetch or leave a stuck cooldown.
    cache: Mutex<KeyCache>,
}

/// Fetches and caches the authorization service's signing keys.
pub struct JwksKeySource {
    inner: Arc<JwksInner>,
}

impl JwksKeySource {
    pub fn new(config: JwksConfig) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(config.request_timeout)
            .connect_timeout(config.request_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .https_only(config.https_only)
            .user_agent("composter-bedrock")
            .build()
            .map_err(|e| format!("cannot create the HTTP client: {e}"))?;
        Ok(Self {
            inner: Arc::new(JwksInner {
                http,
                config,
                cache: Mutex::new(KeyCache::default()),
            }),
        })
    }

    fn lookup(cache: &KeyCache, key_id: &str) -> Option<TrustedTokenKey> {
        Some(TrustedTokenKey {
            key: cache.keys.get(key_id)?.clone(),
            issuer: cache.issuer.clone()?,
        })
    }

    async fn resolve(&self, key_id: &str) -> Result<TrustedTokenKey, KeyError> {
        let mut rx = {
            let mut cache = self
                .inner
                .cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(found) = Self::lookup(&cache, key_id) {
                return Ok(found);
            }
            if let Some(existing) = &cache.in_flight {
                existing.clone()
            } else {
                let due = cache
                    .last_attempt
                    .is_none_or(|t| t.elapsed() >= self.inner.config.min_refresh_interval);
                if !due {
                    return Err(if cache.keys.is_empty() {
                        KeyError::Unavailable("signing keys could not be fetched recently".into())
                    } else {
                        KeyError::Unknown
                    });
                }
                let (tx, rx) = watch::channel(None);
                cache.in_flight = Some(rx.clone());
                let issuer = cache.issuer.clone();
                let jwks_uri = cache.jwks_uri.clone();
                let inner = Arc::clone(&self.inner);
                tokio::spawn(async move {
                    inner.run_refresh(issuer, jwks_uri, tx).await;
                });
                rx
            }
        };

        // Wait for the detached refresh task to finish. If this future is dropped/cancelled
        // (e.g. a client disconnects mid-login), the spawned task keeps running to completion.
        let outcome = loop {
            if let Some(result) = rx.borrow_and_update().clone() {
                break result;
            }
            if rx.changed().await.is_err() {
                return Err(KeyError::Unavailable("signing key refresh aborted".into()));
            }
        };

        let cache = self
            .inner
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = Self::lookup(&cache, key_id) {
            return Ok(found);
        }
        match outcome {
            Ok(()) => Err(KeyError::Unknown),
            Err(reason) => Err(KeyError::Unavailable(reason)),
        }
    }
}

impl JwksInner {
    async fn get_json(&self, url: &str) -> Result<Value, String> {
        let mut response = self
            .http
            .get(url)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| format!("request failed: {}", e.without_url()))?;
        if !response.status().is_success() {
            return Err(format!("unexpected status {}", response.status()));
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_DOCUMENT_BYTES as u64)
        {
            return Err("document too large".into());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| format!("reading failed: {}", e.without_url()))?
        {
            if body.len() + chunk.len() > MAX_DOCUMENT_BYTES {
                return Err("document too large".into());
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map_err(|_| "document is not JSON".to_owned())
    }

    /// Discovery plus the OpenID configuration; yields `(issuer, jwks_uri)`.
    async fn discover(&self) -> Result<(String, String), String> {
        let discovery = self.get_json(&self.config.discovery_url).await?;
        let auth = discovery
            .pointer("/result/serviceEnvironments/auth/prod")
            .ok_or("discovery has no auth service")?;
        let service = auth
            .get("issuer")
            .and_then(Value::as_str)
            .or_else(|| auth.get("serviceUri").and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .ok_or("discovery names no issuer")?;
        let configuration = self
            .get_json(&format!(
                "{}/.well-known/openid-configuration",
                service.trim_end_matches('/')
            ))
            .await?;
        let issuer = configuration
            .get("issuer")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or("OpenID configuration has no issuer")?;
        // The configuration must speak for the service discovery named.
        if issuer.trim_end_matches('/') != service.trim_end_matches('/') {
            return Err("OpenID issuer differs from the discovered service".into());
        }
        let rs256 = configuration
            .get("id_token_signing_alg_values_supported")
            .and_then(Value::as_array)
            .is_none_or(|algs| algs.iter().any(|a| a.as_str() == Some("RS256")));
        if !rs256 {
            return Err("the service does not sign with RS256".into());
        }
        let jwks_uri = configuration
            .get("jwks_uri")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or("OpenID configuration has no jwks_uri")?;
        Ok((issuer.to_owned(), jwks_uri.to_owned()))
    }

    async fn fetch_keys(&self, jwks_uri: &str) -> Result<HashMap<String, RsaVerifyingKey>, String> {
        let document = self.get_json(jwks_uri).await?;
        let list = document
            .get("keys")
            .and_then(Value::as_array)
            .ok_or("JWKS has no keys")?;
        let mut keys = HashMap::new();
        for jwk in list.iter().take(MAX_KEYS) {
            let field = |name: &str| jwk.get(name).and_then(Value::as_str);
            if field("kty") != Some("RSA") {
                continue;
            }
            let (Some(kid), Some(n), Some(e)) = (field("kid"), field("n"), field("e")) else {
                continue;
            };
            match RsaVerifyingKey::from_jwk_components(n, e) {
                Ok(key) => {
                    keys.insert(kid.to_owned(), key);
                }
                Err(error) => tracing::debug!(%error, "skipping an unusable signing key"),
            }
        }
        if keys.is_empty() {
            return Err("JWKS holds no usable RSA key".into());
        }
        Ok(keys)
    }

    async fn run_refresh(
        &self,
        mut issuer: Option<String>,
        mut jwks_uri: Option<String>,
        tx: watch::Sender<Option<Result<(), String>>>,
    ) {
        let fetched = async {
            if issuer.is_none() || jwks_uri.is_none() {
                let (disc_issuer, disc_uri) = self.discover().await?;
                issuer = Some(disc_issuer);
                jwks_uri = Some(disc_uri);
            }
            let uri = jwks_uri.as_deref().ok_or("no JWKS address")?;
            let keys = self.fetch_keys(uri).await?;
            Ok::<_, String>((issuer, jwks_uri, keys))
        }
        .await;

        let outcome = {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.last_attempt = Some(Instant::now());
            cache.in_flight = None;
            match fetched {
                Ok((iss, uri, keys)) => {
                    cache.issuer = iss;
                    cache.jwks_uri = uri;
                    cache.keys = keys;
                    Ok(())
                }
                Err(reason) => {
                    tracing::warn!(%reason, "cannot fetch the Minecraft services signing keys; online logins are refused until it works");
                    Err(reason)
                }
            }
        };
        let _ = tx.send(Some(outcome));
    }
}

impl TokenKeySource for JwksKeySource {
    fn key<'a>(&'a self, key_id: &'a str) -> BoxFuture<'a, Result<TrustedTokenKey, KeyError>> {
        Box::pin(self.resolve(key_id))
    }

    fn prefetch(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {
            // An id nobody has: this only makes the cache load.
            let _ = self.resolve("").await;
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Authenticating a login
// ---------------------------------------------------------------------------------------------

/// A login whose identity and client data were verified.
pub(crate) struct Authenticated {
    pub identity: VerifiedIdentity,
    /// The decoded client-data payload (its JWT signature held).
    pub client_data: Map<String, Value>,
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Verify a login: the token (or, for clients that send none, the legacy chain) and then the
/// client data against the key it established. Cheap refusals (wrong algorithm, wrong chain
/// length, authentication type) happen before any key is fetched or signature checked, and the
/// signature work runs on the blocking pool.
pub(crate) async fn authenticate(
    trust: &AuthTrust,
    raw: RawLogin,
) -> Result<Authenticated, AuthError> {
    // 0 = signed in; 1 is refused while splitting; 2 = self-signed.
    if raw.authentication_type != 0 {
        return Err(AuthError::AuthType);
    }
    let now = unix_now();
    let work: Box<dyn FnOnce() -> Result<Authenticated, AuthError> + Send> = if raw.token.is_empty()
    {
        if raw.chain.len() != 3 {
            return Err(AuthError::NotSignedIn);
        }
        let anchors = trust.anchors.clone();
        Box::new(move || {
            let identity = auth::verify_chain(&raw.chain, &anchors, now)?;
            let client_data = auth::verify_client_data(&raw.client_jwt, &identity.client_key)?;
            Ok(Authenticated {
                identity,
                client_data,
            })
        })
    } else {
        let key_id = auth::token_key_id(&raw.token)?;
        let trusted = trust.token_keys.key(&key_id).await.map_err(|e| match e {
            KeyError::Unknown => AuthError::UnknownKey,
            KeyError::Unavailable(reason) => AuthError::KeysUnavailable(reason),
        })?;
        let audience = trust.audience.clone();
        Box::new(move || {
            let identity =
                auth::verify_token(&raw.token, &trusted.key, &trusted.issuer, &audience, now)?;
            let client_data = auth::verify_client_data(&raw.client_jwt, &identity.client_key)?;
            Ok(Authenticated {
                identity,
                client_data,
            })
        })
    };
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| AuthError::Malformed("verification did not finish"))?
}

// ---------------------------------------------------------------------------------------------
// Names in use
// ---------------------------------------------------------------------------------------------

/// The player names online-mode sessions hold right now. Different accounts can map to the same
/// Java-safe name (characters replaced, long names cut); the core only tells players apart by
/// UUID, so this keeps two of them from being in the world under one name.
#[derive(Default)]
pub(crate) struct NameRegistry {
    names: Mutex<HashSet<String>>,
}

/// Holds a name for as long as it lives.
pub(crate) struct NameGuard {
    registry: Arc<NameRegistry>,
    key: String,
}

impl NameRegistry {
    /// `None` when somebody (case-insensitively) holds the name.
    pub fn claim(self: &Arc<Self>, name: &str) -> Option<NameGuard> {
        let key = name.to_ascii_lowercase();
        let mut names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        names.insert(key.clone()).then(|| NameGuard {
            registry: Arc::clone(self),
            key,
        })
    }
}

impl Drop for NameGuard {
    fn drop(&mut self) {
        let mut names = self
            .registry
            .names
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        names.remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_held_until_dropped() {
        let registry = Arc::new(NameRegistry::default());
        let guard = registry.claim(".Steve").unwrap();
        assert!(registry.claim(".steve").is_none(), "case-insensitive");
        assert!(registry.claim(".Alex").is_some());
        drop(guard);
        assert!(registry.claim(".Steve").is_some());
    }
}

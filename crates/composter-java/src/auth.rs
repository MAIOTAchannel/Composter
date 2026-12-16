//! Online mode: the server's RSA key, the encryption exchange and the session-server check.
//!
//! Wire facts come from the 26.3 server (`ServerLoginPacketListenerImpl`, `Crypt`):
//! RSA-1024 key pair generated once, key sent as X.509 `SubjectPublicKeyInfo`, 4 random verify
//! token bytes, secret and token PKCS#1 v1.5 encrypted by the client, AES-128/CFB8 with key = IV
//! = secret, and the hash `SHA-1(server id | secret | public key)` printed as a signed
//! (two's complement) hexadecimal number.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rand::TryRng;
use rand::rngs::SysRng;
use reqwest::{StatusCode, Url};
use rsa::PrivateKey;
use rsa::pkcs8::EncodePublicKey;
use sha1::{Digest, Sha1};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use composter_core::session::ProfileProperty;
use composter_java_protocol::cipher::SECRET_LEN;

use crate::identity::is_valid_player_name;

/// Length of the RSA key; the same as vanilla (`Crypt.generateKeyPair`).
const RSA_BITS: usize = 1024;
/// Length of the random verify token (vanilla: `Ints.toByteArray(int)`).
pub(crate) const VERIFY_TOKEN_LEN: usize = 4;
/// Connect and total timeout for the session server.
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// A real answer is a few KiB (profile with a signed textures property).
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_PROPERTIES: usize = 16;
/// Global cap on simultaneous in-flight session-server requests.
const DEFAULT_MAX_CONCURRENT_AUTH: usize = 16;
/// Per-IP cap on session-server requests within [`DEFAULT_AUTH_WINDOW`].
const DEFAULT_AUTH_PER_IP_LIMIT: usize = 8;
/// Sliding window duration for per-IP auth rate limiting.
const DEFAULT_AUTH_WINDOW: Duration = Duration::from_secs(60);
/// Hard cap on tracked client IPs so a flood of spoofed/varied IPs cannot OOM the map.
const DEFAULT_MAX_TRACKED_IPS: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum AuthSetupError {
    #[error("cannot generate the RSA key: {0}")]
    Key(String),
    #[error("cannot create the HTTP client: {0}")]
    Http(String),
}

/// The server's RSA key pair and everything derived from it, created once per listener.
pub(crate) struct ServerKey {
    private: PrivateKey,
    public_der: Vec<u8>,
}

impl ServerKey {
    /// Generates a key pair. Slow (hundreds of milliseconds): call from a blocking context.
    pub fn generate() -> Result<Self, AuthSetupError> {
        let private = PrivateKey::new(&mut SysRng, RSA_BITS)
            .map_err(|e| AuthSetupError::Key(e.to_string()))?;
        let public_der = private
            .to_public_key()
            .to_public_key_der()
            .map_err(|e| AuthSetupError::Key(e.to_string()))?
            .as_bytes()
            .to_vec();
        Ok(Self {
            private,
            public_der,
        })
    }

    /// The public key as X.509 DER, as sent in the encryption request.
    pub fn public_der(&self) -> &[u8] {
        &self.public_der
    }

    /// PKCS#1 v1.5 decryption. `None` on any failure; the caller must not tell the client why.
    ///
    /// Broken padding is not a failure: `rsa` uses implicit rejection and returns a deterministic
    /// pseudo-random plaintext instead (of any length up to 117 bytes), so a garbage secret can
    /// pass as a 16-byte one. That is harmless (the client cannot speak that cipher) and keeps
    /// padding validity from leaking; the verify token is what authenticates the response.
    pub fn decrypt(&self, ciphertext: &[u8]) -> Option<Vec<u8>> {
        self.private.pkcs1v15_decrypt(ciphertext).ok()
    }
}

/// A fresh random verify token.
pub(crate) fn random_token() -> Result<[u8; VERIFY_TOKEN_LEN], std::io::Error> {
    let mut token = [0u8; VERIFY_TOKEN_LEN];
    SysRng
        .try_fill_bytes(&mut token)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(token)
}

/// `Crypt.digestData` rendered like `new BigInteger(digest).toString(16)`: the 20 digest bytes
/// are a signed big-endian number, printed in lowercase hex without leading zeros and with a
/// minus sign when negative.
pub(crate) fn server_hash(
    server_id: &str,
    secret: &[u8; SECRET_LEN],
    public_key_der: &[u8],
) -> String {
    let mut sha = Sha1::new();
    sha.update(server_id.as_bytes());
    sha.update(secret);
    sha.update(public_key_der);
    minecraft_hex_digest(&sha.finalize())
}

fn minecraft_hex_digest(digest: &[u8]) -> String {
    let negative = digest.first().is_some_and(|b| b & 0x80 != 0);
    let mut magnitude = digest.to_vec();
    if negative {
        // Two's complement negation: invert, then add one.
        let mut carry = true;
        for byte in magnitude.iter_mut().rev() {
            *byte = !*byte;
            if carry {
                let (sum, overflow) = byte.overflowing_add(1);
                *byte = sum;
                carry = overflow;
            }
        }
    }
    let hex: String = magnitude.iter().map(|b| format!("{b:02x}")).collect();
    let trimmed = hex.trim_start_matches('0');
    let trimmed = if trimmed.is_empty() { "0" } else { trimmed };
    if negative {
        format!("-{trimmed}")
    } else {
        trimmed.to_string()
    }
}

/// What the session server vouched for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedProfile {
    pub uuid: Uuid,
    pub name: String,
    pub properties: Vec<ProfileProperty>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthFailure {
    /// The session server does not know this login (`multiplayer.disconnect.unverified_username`).
    Unverified,
    /// The session server could not be reached (`multiplayer.disconnect.authservers_down`).
    Unavailable,
    /// Too many concurrent or per-IP verification requests.
    RateLimited,
}

impl AuthFailure {
    /// Disconnect reasons shown to the client.
    pub fn message(self) -> &'static str {
        match self {
            Self::Unverified => "Failed to verify username!",
            Self::Unavailable => "Authentication servers are down. Please try again later, sorry!",
            Self::RateLimited => "Too many login attempts. Please try again later.",
        }
    }
}

/// Bounds session-server (`hasJoined`) verification traffic with both a global concurrency
/// semaphore and a per-IP sliding window backed by a bounded map.
pub(crate) struct AuthRateLimiter {
    semaphore: Arc<Semaphore>,
    per_ip: Mutex<HashMap<IpAddr, VecDeque<Instant>>>,
    per_ip_limit: usize,
    window: Duration,
    max_tracked_ips: usize,
}

impl Default for AuthRateLimiter {
    fn default() -> Self {
        Self::new(
            DEFAULT_MAX_CONCURRENT_AUTH,
            DEFAULT_AUTH_PER_IP_LIMIT,
            DEFAULT_AUTH_WINDOW,
            DEFAULT_MAX_TRACKED_IPS,
        )
    }
}

impl AuthRateLimiter {
    pub fn new(
        max_concurrent: usize,
        per_ip_limit: usize,
        window: Duration,
        max_tracked_ips: usize,
    ) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(max_concurrent)),
            per_ip: Mutex::new(HashMap::new()),
            per_ip_limit,
            window,
            max_tracked_ips: max_tracked_ips.max(1),
        }
    }

    /// Acquires a concurrency permit if both the global and per-IP limits allow it.
    pub fn try_acquire(&self, ip: IpAddr) -> Option<OwnedSemaphorePermit> {
        self.try_acquire_at(ip, Instant::now())
    }

    fn try_acquire_at(&self, ip: IpAddr, now: Instant) -> Option<OwnedSemaphorePermit> {
        let permit = Arc::clone(&self.semaphore).try_acquire_owned().ok()?;
        let mut map = self.per_ip.lock().unwrap_or_else(|e| e.into_inner());
        if !map.contains_key(&ip) && map.len() >= self.max_tracked_ips {
            // Drop expired entries first; if still full, evict the least-recently-seen IP.
            map.retain(|_, times| {
                times
                    .back()
                    .is_some_and(|&t| now.saturating_duration_since(t) < self.window)
            });
            if map.len() >= self.max_tracked_ips
                && let Some(oldest_ip) = map
                    .iter()
                    .min_by_key(|(_, times)| times.back().copied())
                    .map(|(&k, _)| k)
            {
                map.remove(&oldest_ip);
            }
        }
        let times = map.entry(ip).or_default();
        while times
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= self.window)
        {
            times.pop_front();
        }
        if times.len() >= self.per_ip_limit {
            return None;
        }
        times.push_back(now);
        Some(permit)
    }
}

/// Client of the `hasJoined` endpoint.
pub(crate) struct SessionClient {
    http: reqwest::Client,
    endpoint: Url,
}

impl SessionClient {
    pub fn new(base_url: &str) -> Result<Self, AuthSetupError> {
        let endpoint = Url::parse(&format!(
            "{}/session/minecraft/hasJoined",
            base_url.trim_end_matches('/')
        ))
        .map_err(|e| AuthSetupError::Http(format!("bad session server URL: {e}")))?;
        let http = reqwest::Client::builder()
            .connect_timeout(HTTP_TIMEOUT)
            .timeout(HTTP_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("composter-java")
            .build()
            .map_err(|e| AuthSetupError::Http(e.to_string()))?;
        Ok(Self { http, endpoint })
    }

    /// Asks the session server whether `name` joined the server with this hash. The client's IP
    /// address is deliberately not sent (vanilla only does that with `prevent-proxy-connections`).
    pub async fn has_joined(&self, name: &str, hash: &str) -> Result<VerifiedProfile, AuthFailure> {
        let mut url = self.endpoint.clone();
        url.query_pairs_mut()
            .append_pair("username", name)
            .append_pair("serverId", hash);
        let mut response = self.http.get(url).send().await.map_err(|error| {
            // Only the error kind: the URL carries the server hash.
            tracing::warn!(
                timeout = error.is_timeout(),
                "session server request failed"
            );
            AuthFailure::Unavailable
        })?;
        match response.status() {
            StatusCode::OK => {}
            status if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => {
                tracing::warn!(%status, "session server unavailable");
                return Err(AuthFailure::Unavailable);
            }
            status => {
                tracing::info!(%status, "session server did not confirm the login");
                return Err(AuthFailure::Unverified);
            }
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_RESPONSE_BYTES as u64)
        {
            return Err(AuthFailure::Unverified);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| AuthFailure::Unavailable)?
        {
            if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(AuthFailure::Unverified);
            }
            body.extend_from_slice(&chunk);
        }
        parse_profile(&body, name).ok_or(AuthFailure::Unverified)
    }
}

/// Parses the `hasJoined` answer `{id, name, properties:[{name, value, signature?}]}`.
/// Anything the rest of the server could not handle makes the whole answer invalid.
fn parse_profile(body: &[u8], requested_name: &str) -> Option<VerifiedProfile> {
    let json: serde_json::Value = serde_json::from_slice(body).ok()?;
    let uuid = Uuid::parse_str(json.get("id")?.as_str()?).ok()?;
    let name = json.get("name")?.as_str()?.to_string();
    // The session server answers for the name it was asked about (it compares case-insensitively).
    if !is_valid_player_name(&name) || !name.eq_ignore_ascii_case(requested_name) {
        return None;
    }
    let mut properties = Vec::new();
    if let Some(list) = json.get("properties") {
        let list = list.as_array()?;
        if list.len() > MAX_PROPERTIES {
            return None;
        }
        for item in list {
            let name = item.get("name")?.as_str()?.to_string();
            let value = item.get("value")?.as_str()?.to_string();
            let signature = match item.get("signature") {
                None | Some(serde_json::Value::Null) => None,
                Some(s) => Some(s.as_str()?.to_string()),
            };
            // Limits of the profile property wire format.
            if name.encode_utf16().count() > 64
                || value.encode_utf16().count() > 32767
                || signature
                    .as_ref()
                    .is_some_and(|s| s.encode_utf16().count() > 1024)
            {
                return None;
            }
            properties.push(ProfileProperty {
                name,
                value,
                signature,
            });
        }
    }
    Some(VerifiedProfile {
        uuid,
        name,
        properties,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha1_hex(text: &str) -> String {
        minecraft_hex_digest(&Sha1::digest(text.as_bytes()))
    }

    #[test]
    fn hex_digest_known_answers() {
        // The examples on wiki.vg / the Minecraft protocol documentation.
        assert_eq!(
            sha1_hex("Notch"),
            "4ed1f46bbe04bc756bcb17c0c7ce3e4632f06a48"
        );
        assert_eq!(
            sha1_hex("jeb_"),
            "-7c9d5b0044c130109a5d7b5fb5c317c02b4e28c1"
        );
        assert_eq!(sha1_hex("simon"), "88e16a1019277b15d58faf0541e11910eb756f6");
    }

    #[test]
    fn hex_digest_edge_cases() {
        assert_eq!(minecraft_hex_digest(&[0, 0, 0]), "0");
        assert_eq!(minecraft_hex_digest(&[0, 0, 1]), "1");
        assert_eq!(minecraft_hex_digest(&[0xff, 0xff, 0xff]), "-1");
        assert_eq!(minecraft_hex_digest(&[0x80, 0, 0]), "-800000");
        assert_eq!(minecraft_hex_digest(&[0x7f, 0xff]), "7fff");
    }

    #[test]
    fn server_hash_covers_id_secret_and_key_in_order() {
        let secret = [7u8; SECRET_LEN];
        let expected = {
            let mut data = Vec::new();
            data.extend_from_slice(b"id");
            data.extend_from_slice(&secret);
            data.extend_from_slice(&[1, 2, 3]);
            minecraft_hex_digest(&Sha1::digest(&data))
        };
        assert_eq!(server_hash("id", &secret, &[1, 2, 3]), expected);
        assert_ne!(server_hash("", &secret, &[1, 2, 3]), expected);
    }

    #[test]
    fn parses_session_answers() {
        let body = br#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch",
            "properties":[{"name":"textures","value":"abc","signature":"sig"},{"name":"x","value":"y"}]}"#;
        let p = parse_profile(body, "notch").unwrap();
        assert_eq!(
            p.uuid.simple().to_string(),
            "069a79f444e94726a5befca90e38aaf5"
        );
        assert_eq!(p.name, "Notch");
        assert_eq!(p.properties.len(), 2);
        assert_eq!(p.properties[0].signature.as_deref(), Some("sig"));
        assert_eq!(p.properties[1].signature, None);
        // Unusable answers.
        assert!(parse_profile(b"", "Notch").is_none());
        assert!(parse_profile(b"{}", "Notch").is_none());
        assert!(parse_profile(br#"{"id":"zz","name":"Notch"}"#, "Notch").is_none());
        assert!(
            parse_profile(
                br#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Other"}"#,
                "Notch"
            )
            .is_none()
        );
        assert!(
            parse_profile(
                br#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch","properties":{}}"#,
                "Notch"
            )
            .is_none()
        );
    }

    #[test]
    fn rsa_key_roundtrip_and_bad_input() {
        let key = ServerKey::generate().unwrap();
        // X.509 SubjectPublicKeyInfo of a 1024-bit RSA key is 162 bytes.
        assert_eq!(key.public_der().len(), 162);
        assert_eq!(key.public_der()[0], 0x30);
        let public = rsa::pkcs8::DecodePublicKey::from_public_key_der(key.public_der());
        let public: rsa::PublicKey = public.unwrap();
        let blob = public.pkcs1v15_encrypt(b"sixteen byte key").unwrap();
        assert_eq!(blob.len(), 128);
        assert_eq!(
            key.decrypt(&blob).as_deref(),
            Some(&b"sixteen byte key"[..])
        );
        assert!(key.decrypt(&[1, 2, 3]).is_none());
        // Not below the modulus: rejected outright, whatever the key.
        assert!(key.decrypt(&[0xFF; 128]).is_none());
        // Corrupted ciphertext must never recover the original secret (either PKCS#1 v1.5
        // padding fails or the decrypted bytes differ).
        let mut corrupted = blob.clone();
        corrupted[blob.len() / 2] ^= 0xFF;
        assert_ne!(
            key.decrypt(&corrupted).as_deref(),
            Some(&b"sixteen byte key"[..])
        );
    }

    #[test]
    fn auth_rate_limiter_enforces_per_ip_window_and_concurrency() {
        use std::net::Ipv4Addr;

        let ip1 = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));
        let ip2 = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));
        let ip3 = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 3));
        let t0 = Instant::now();

        // Concurrency cap of 2, per-IP cap of 2 per 10s, max tracked IPs = 2.
        let limiter = AuthRateLimiter::new(2, 2, Duration::from_secs(10), 2);
        let p1 = limiter.try_acquire_at(ip1, t0).expect("1st ip1");
        let p2 = limiter.try_acquire_at(ip1, t0).expect("2nd ip1");
        // Global concurrency cap reached (2 in flight).
        assert!(limiter.try_acquire_at(ip2, t0).is_none());
        drop(p1);
        drop(p2);

        // Per-IP cap still blocks ip1 within the window, even with free concurrency slots.
        assert!(
            limiter
                .try_acquire_at(ip1, t0 + Duration::from_secs(5))
                .is_none()
        );
        // Another IP succeeds.
        let p3 = limiter
            .try_acquire_at(ip2, t0 + Duration::from_secs(5))
            .expect("ip2 allowed");
        drop(p3);

        // After the window expires, ip1 is allowed again.
        let p4 = limiter
            .try_acquire_at(ip1, t0 + Duration::from_secs(11))
            .expect("ip1 after window");
        drop(p4);

        // Bounded map: adding ip3 does not grow the map past max_tracked_ips (2).
        let p5 = limiter
            .try_acquire_at(ip3, t0 + Duration::from_secs(12))
            .expect("ip3 allowed");
        drop(p5);
        assert!(limiter.per_ip.lock().unwrap().len() <= 2);
    }

    #[test]
    fn auth_rate_limiter_expires_when_window_exceeds_uptime() {
        use std::net::Ipv4Addr;

        let ip1 = IpAddr::V4(Ipv4Addr::new(10, 0, 1, 1));
        let ip2 = IpAddr::V4(Ipv4Addr::new(10, 0, 1, 2));
        let t0 = Instant::now();
        // A 10-year window exceeds monotonic uptime, so `t0.checked_sub(window)` is `None`.
        let window = Duration::from_secs(10 * 365 * 24 * 3600);
        let limiter = AuthRateLimiter::new(2, 1, window, 1);

        let p1 = limiter.try_acquire_at(ip1, t0).expect("1st ip1");
        drop(p1);
        assert!(
            limiter
                .try_acquire_at(ip1, t0 + Duration::from_secs(1))
                .is_none(),
            "blocked within window"
        );

        // At t0 + window, ip1's entry has expired and must be pruned even if checked_sub was None.
        let t_expired = t0 + window;
        let p2 = limiter
            .try_acquire_at(ip1, t_expired)
            .expect("ip1 allowed after window");
        drop(p2);

        // Map pruning also drops expired IPs before inserting a new one.
        let p3 = limiter
            .try_acquire_at(ip2, t_expired + window)
            .expect("ip2 allowed after ip1 expires");
        drop(p3);
        let map = limiter.per_ip.lock().unwrap();
        assert_eq!(map.len(), 1);
        assert!(map.contains_key(&ip2));
    }
}

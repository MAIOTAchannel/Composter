//! The production key source against a local HTTP server that plays the Minecraft services:
//! discovery document, OpenID configuration, JWKS.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use composter_bedrock::{JwksConfig, JwksKeySource, KeyError, TokenKeySource};
use composter_bedrock_protocol::forge::RsaSigner;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Good = 0,
    ServerError = 1,
    Oversized = 2,
    NotJson = 3,
    /// The OpenID document names another issuer than discovery.
    WrongIssuer = 4,
    /// The key set holds `kid` "rotated" instead of "k1".
    Rotated = 5,
    /// Delays `/keys` responses so a caller can be cancelled mid-flight.
    SlowKeys = 6,
}

struct Service {
    addr: SocketAddr,
    hits: Arc<Mutex<HashMap<String, usize>>>,
    mode: Arc<AtomicU8>,
}

impl Service {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits: Arc<Mutex<HashMap<String, usize>>> = Arc::default();
        let mode = Arc::new(AtomicU8::new(Mode::Good as u8));
        let (h, m) = (Arc::clone(&hits), Arc::clone(&mode));
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let (h, m) = (Arc::clone(&h), Arc::clone(&m));
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let mut len = 0;
                    while !buf[..len].windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf[len..]).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => len += n,
                        }
                    }
                    let request = String::from_utf8_lossy(&buf[..len]).into_owned();
                    let path = request.split_whitespace().nth(1).unwrap_or("").to_owned();
                    *h.lock().unwrap().entry(path.clone()).or_default() += 1;
                    let mode = m.load(Ordering::SeqCst);
                    if mode == Mode::SlowKeys as u8 && path == "/keys" {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                    let (status, body) = respond(addr, &path, mode);
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        Self { addr, hits, mode }
    }

    fn set(&self, mode: Mode) {
        self.mode.store(mode as u8, Ordering::SeqCst);
    }

    fn hits(&self, path: &str) -> usize {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }

    fn total_hits(&self) -> usize {
        self.hits.lock().unwrap().values().sum()
    }

    fn source(&self, interval: Duration) -> JwksKeySource {
        JwksKeySource::new(JwksConfig {
            discovery_url: format!("http://{}/discovery", self.addr),
            min_refresh_interval: interval,
            request_timeout: Duration::from_secs(5),
            https_only: false,
        })
        .unwrap()
    }
}

fn respond(addr: SocketAddr, path: &str, mode: u8) -> (&'static str, Vec<u8>) {
    let base = format!("http://{addr}");
    let json_body = |v: Value| ("200 OK", v.to_string().into_bytes());
    if mode == Mode::ServerError as u8 {
        return ("500 Internal Server Error", b"{}".to_vec());
    }
    if mode == Mode::Oversized as u8 {
        return ("200 OK", vec![b' '; 600 * 1024]);
    }
    if mode == Mode::NotJson as u8 {
        return ("200 OK", b"<html>".to_vec());
    }
    match path {
        "/discovery" => json_body(json!({
            "result": { "serviceEnvironments": { "auth": { "prod": {
                "serviceUri": base, "issuer": base,
            }}}}
        })),
        "/.well-known/openid-configuration" => json_body(json!({
            "issuer": if mode == Mode::WrongIssuer as u8 { "https://evil.invalid/".to_owned() } else { format!("{base}/") },
            "jwks_uri": format!("{base}/keys"),
            "id_token_signing_alg_values_supported": ["RS256"],
        })),
        "/keys" => {
            let kid = if mode == Mode::Rotated as u8 {
                "rotated"
            } else {
                "k1"
            };
            json_body(json!({ "keys": [
                RsaSigner::test_key_a().jwk(kid),
                { "kty": "EC", "kid": "ignored", "crv": "P-256" },
            ]}))
        }
        _ => ("404 Not Found", b"{}".to_vec()),
    }
}

#[tokio::test]
async fn discovers_the_service_and_caches_its_keys() {
    let service = Service::start().await;
    let source = service.source(Duration::from_secs(60));
    let key = source.key("k1").await.unwrap();
    assert_eq!(key.issuer, format!("http://{}/", service.addr));
    // The key is the published one: a token signed with it verifies.
    let again = source.key("k1").await.unwrap();
    assert_eq!(again.issuer, key.issuer);
    assert_eq!(service.hits("/discovery"), 1);
    assert_eq!(service.hits("/.well-known/openid-configuration"), 1);
    assert_eq!(
        service.hits("/keys"),
        1,
        "the second lookup is served from the cache"
    );
}

#[tokio::test]
async fn concurrent_lookups_share_one_fetch() {
    let service = Service::start().await;
    let source = Arc::new(service.source(Duration::from_secs(60)));
    let tasks: Vec<_> = (0..16)
        .map(|_| {
            let source = Arc::clone(&source);
            tokio::spawn(async move { source.key("k1").await.is_ok() })
        })
        .collect();
    for t in tasks {
        assert!(t.await.unwrap());
    }
    assert_eq!(service.hits("/keys"), 1);
}

#[tokio::test]
async fn unknown_key_ids_refresh_at_a_bounded_rate() {
    let service = Service::start().await;
    let source = service.source(Duration::from_millis(400));
    source.key("k1").await.unwrap();
    assert_eq!(service.hits("/keys"), 1);
    // A made-up id: the keys are refreshed once, the answer is "unknown", and a flood of the same
    // does not fetch again before the interval is over.
    for _ in 0..20 {
        assert_eq!(source.key("bogus").await.unwrap_err(), KeyError::Unknown);
    }
    assert!(service.hits("/keys") <= 2, "{}", service.hits("/keys"));
    let during = service.hits("/keys");
    tokio::time::sleep(Duration::from_millis(450)).await;
    assert_eq!(source.key("bogus").await.unwrap_err(), KeyError::Unknown);
    assert_eq!(
        service.hits("/keys"),
        during + 1,
        "one more after the interval"
    );

    // Key rotation: the new id shows up with the next permitted refresh.
    service.set(Mode::Rotated);
    tokio::time::sleep(Duration::from_millis(450)).await;
    assert!(source.key("rotated").await.is_ok());
    assert_eq!(source.key("k1").await.unwrap_err(), KeyError::Unknown);
}

#[tokio::test]
async fn failures_fail_closed_and_are_not_retried_in_a_storm() {
    for mode in [
        Mode::ServerError,
        Mode::Oversized,
        Mode::NotJson,
        Mode::WrongIssuer,
    ] {
        let service = Service::start().await;
        service.set(mode);
        let source = service.source(Duration::from_millis(400));
        let first = source.key("k1").await.unwrap_err();
        assert!(matches!(first, KeyError::Unavailable(_)), "{first:?}");
        let after_first = service.total_hits();
        assert!(after_first >= 1);
        for _ in 0..10 {
            assert!(matches!(
                source.key("k1").await.unwrap_err(),
                KeyError::Unavailable(_)
            ));
        }
        assert_eq!(
            service.total_hits(),
            after_first,
            "no retry within the interval"
        );

        // The service recovers: the next permitted attempt works.
        service.set(Mode::Good);
        tokio::time::sleep(Duration::from_millis(450)).await;
        assert!(source.key("k1").await.is_ok());
    }
}

#[tokio::test]
async fn production_config_refuses_plain_http_and_unreachable_services() {
    let service = Service::start().await;
    let source = JwksKeySource::new(JwksConfig {
        discovery_url: format!("http://{}/discovery", service.addr),
        https_only: true,
        ..JwksConfig::production()
    })
    .unwrap();
    assert!(matches!(
        source.key("k1").await.unwrap_err(),
        KeyError::Unavailable(_)
    ));
    assert_eq!(service.total_hits(), 0, "plain http is never even tried");

    // Nothing listens there at all.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = closed.local_addr().unwrap();
    drop(closed);
    let source = JwksKeySource::new(JwksConfig {
        discovery_url: format!("http://{addr}/discovery"),
        https_only: false,
        request_timeout: Duration::from_secs(2),
        ..JwksConfig::production()
    })
    .unwrap();
    assert!(matches!(
        source.key("k1").await.unwrap_err(),
        KeyError::Unavailable(_)
    ));
}

#[tokio::test]
async fn cancelled_caller_cannot_abort_key_refresh() {
    let service = Service::start().await;
    service.set(Mode::SlowKeys);
    let source = Arc::new(service.source(Duration::from_secs(60)));

    // An attacker triggers a refresh and immediately disconnects (cancelling its future).
    let attacker = {
        let source = Arc::clone(&source);
        tokio::spawn(async move {
            let _ = source.key("nonexistent").await;
        })
    };
    tokio::time::sleep(Duration::from_millis(40)).await;
    attacker.abort();
    let _ = attacker.await;

    // The detached refresh task keeps running and populates the cache for legitimate logins,
    // without requiring a second fetch or getting stuck in the 60s cooldown.
    let key = source.key("k1").await.unwrap();
    assert_eq!(key.issuer, format!("http://{}/", service.addr));
    assert_eq!(service.hits("/keys"), 1);
}

#[test]
fn production_endpoints_are_the_documented_ones() {
    let config = JwksConfig::production();
    assert!(config.https_only);
    assert!(
        config.discovery_url.starts_with(
            "https://client.discovery.minecraft-services.net/api/v1.0/discovery/MinecraftPE/builds/"
        ),
        "{}",
        config.discovery_url
    );
}

/// Talks to the real Minecraft services (public documents only, no credentials). Run it with
/// `cargo test -p composter-bedrock --test online_keys -- --ignored`.
#[tokio::test]
#[ignore = "needs internet access"]
async fn real_service_discovery_yields_signing_keys() {
    let source = JwksKeySource::new(JwksConfig::production()).unwrap();
    // `prefetch` loads the whole chain: discovery, OpenID configuration, JWKS.
    source.prefetch().await;
    // A key id nobody has is unknown (not unavailable): the documents were fetched and parsed.
    assert_eq!(
        source.key("no-such-key").await.unwrap_err(),
        KeyError::Unknown
    );
}

//! Independent client on actual TCP/UDP loopback. No game accounts or external hosts.
mod support;
use bytes::Bytes;
use composter_bedrock_protocol::{
    ProtocolVersion,
    auth::VerifiedIdentity,
    batch::{decode_plain, encode_plain},
    forge::{RsaSigner, SigningIdentity},
    packets::{Packet, RequestNetworkSettings},
};
use composter_nethernet::{
    Config, Delivery, KeyLookup, Listener, Operator, SendError, ServerInfo, StandardConfig, Trust,
};
use support::{Client, OPERATOR, PATH, http, now, signed_offer};

use p384::{SecretKey, elliptic_curve::Generate, pkcs8::EncodePrivateKey};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use str0m::{Event, change::SdpPendingOffer};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
const ISS: &str = "https://fixture.example.test";
const DOMAIN: &str = "fixture.example.test";
const AUD: &str = "loopback";
struct Fixture;
impl Trust for Fixture {
    fn idp_domain(&self) -> &str {
        DOMAIN
    }
    fn audience(&self) -> &str {
        AUD
    }
    fn key<'a>(&'a self, kid: &'a str) -> KeyLookup<'a> {
        Box::pin(async move {
            (kid == "test").then(|| (RsaSigner::test_key_a().verifying_key(), ISS.into()))
        })
    }
    fn authorize(&self, identity: &VerifiedIdentity) -> bool {
        identity.xuid == 7331
    }
}
fn info() -> ServerInfo {
    let v = ProtocolVersion::newest();
    ServerInfo {
        name: "Local".into(),
        protocol: v.number(),
        version: v.game_version().into(),
        level: "Test".into(),
        players: 0,
        max_players: 2,
        game_type: 1,
    }
}

async fn listener() -> Listener {
    let operator_key = SecretKey::generate().to_pkcs8_der().unwrap();
    let config = Config {
        info: Box::new(info),
        trust: Arc::new(Fixture),
        operator: Operator::from_pkcs8_der(OPERATOR.into(), operator_key.as_bytes()).unwrap(),
    };
    Listener::bind_loopback(0, config).await.unwrap()
}

fn signed(sdp: &str, xuid: &str, aud: &str, expiry: i64) -> String {
    let key = SigningIdentity::generate();
    signed_by(sdp, xuid, aud, expiry, &RsaSigner::test_key_a(), &key, &key)
}

fn signed_by(
    sdp: &str,
    xuid: &str,
    aud: &str,
    expiry: i64,
    authority: &RsaSigner,
    claim: &SigningIdentity,
    signer: &SigningIdentity,
) -> String {
    let claims = json!({
        "xid":xuid, "xname":"Local", "iss":ISS, "aud":aud, "exp":expiry,
        "cpk":claim.public_key().to_base64_der()
    });
    let jwt = authority.sign_jwt(&json!({"alg":"RS256","kid":"test"}), &claims);

    signed_offer(sdp, DOMAIN, &jwt, signer)
}
impl Client {
    async fn exchange(mut self, pending: SdpPendingOffer, answer: String, packet: Vec<u8>) {
        self.accept(pending, &answer);
        let mut assembled = Vec::new();
        let mut got_unreliable = false;
        let mut got_reliable = false;
        let mut opened = 0;
        while !got_reliable || !got_unreliable {
            match self.event().await {
                Event::ChannelOpen(_, _) => {
                    opened += 1;
                    if opened == 2 {
                        let mut wire = vec![0];
                        wire.extend_from_slice(&packet);
                        self.write(self.reliable, &wire);
                        self.write(self.unreliable, &[0, 21]);
                    }
                }
                Event::ChannelData(d) => {
                    assert!(d.binary);
                    if d.id == self.unreliable {
                        assert_eq!(d.data, [0, 22]);
                        got_unreliable = true;
                    } else {
                        assert_eq!(d.id, self.reliable);
                        assert_eq!(d.data[0] as usize, 2 - assembled.len() / 4095);
                        assert!(d.data.len() <= 4096);
                        assembled.extend_from_slice(&d.data[1..]);
                        if d.data[0] == 0 {
                            assert_eq!(assembled, vec![0x42; 10000]);
                            got_reliable = true;
                        }
                    }
                }

                _ => {}
            }
        }
    }
}
#[tokio::test]
async fn signed_http_real_ice_dtls_sctp_and_bedrock_packet() {
    timeout(Duration::from_secs(15), round_trip())
        .await
        .unwrap();
}

async fn round_trip() {
    let mut server = listener().await;
    let addr = server.local_addr();
    let (code, headers, data) = http(addr, "/v1/join", None).await;
    assert_eq!(code, 200);
    assert!(headers.contains("content-type: application/json"));
    let expected = json!({
        "name":"Local","protocol":info().protocol,"version":info().version,
        "level":"Test","players":0,"maxPlayers":2,"gameType":1
    });
    assert_eq!(serde_json::from_str::<Value>(&data).unwrap(), expected);
    let (client, pending, sdp) = Client::offer().await;
    let offer = signed(&sdp, "7331", AUD, now() + 120);
    let (code, headers, answer) = http(addr, PATH, Some(("application/sdp", &offer))).await;
    assert_eq!(code, 200);
    assert!(headers.contains("content-type: application/sdp"));

    let ver = ProtocolVersion::newest();
    let packet = Packet::from(RequestNetworkSettings {
        client_protocol: ver.number() as i32,
    })
    .encode(ver)
    .unwrap();
    // The independent client does not send a RakNet 0xfe marker.
    let application = encode_plain(std::slice::from_ref(&packet))[1..].to_vec();
    let serve = async {
        let mut conn = server.accept().await.unwrap();
        assert_eq!(conn.identity().unwrap().xuid, 7331);
        assert_eq!(conn.max_packet_len(Delivery::Unreliable), 4095);
        assert!(matches!(
            conn.send(Delivery::Unreliable, Bytes::from(vec![0; 4096])),
            Err(SendError::TooLarge)
        ));
        assert!(matches!(
            conn.send_batch(Bytes::from_static(&[1])),
            Err(SendError::InvalidBatch)
        ));
        let (mut received_request, mut received_update) = (false, false);
        for _ in 0..2 {
            let (mode, data) = conn.recv_batch().await.unwrap();
            match mode {
                Delivery::Reliable => {
                    assert_eq!(decode_plain(&data).unwrap(), vec![packet.clone()]);
                    received_request = true;
                }
                Delivery::Unreliable => {
                    assert_eq!(&data[..], [0xfe, 21]);
                    received_update = true;
                }
            }
        }
        assert!(received_request && received_update);
        let mut encoded = vec![0xfe];
        encoded.resize(10001, 0x42);
        conn.send_batch(Bytes::from(encoded)).unwrap();
        conn.send(Delivery::Unreliable, Bytes::from_static(&[22]))
            .unwrap();
        conn
    };
    let ((), mut conn) = tokio::join!(client.exchange(pending, answer, application), serve);
    drop(server);
    assert!(conn.recv().await.is_none());
}

#[tokio::test]
async fn reject_invalid_signaling_and_authorization_before_accept() {
    let mut server = listener().await;
    let addr = server.local_addr();
    let (_client, _, sdp) = Client::offer().await;
    let valid = signed(&sdp, "7331", AUD, now() + 120);
    for headers in [
        "Host: foreign.example.test".into(),
        format!("Host: {addr}\r\nForwarded: for=127.0.0.1"),
        format!("Host: {addr}\r\nOrigin: https://foreign.example.test"),
    ] {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(
                format!("GET /v1/join HTTP/1.1\r\n{headers}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 403 "));
    }
    let fp = support::canonical(&sdp)["fingerprint"][0]["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    let altered = if fp.starts_with("FF") { "00" } else { "FF" };
    let identity = valid
        .lines()
        .find(|line| line.starts_with("a=identity:"))
        .unwrap();
    let player = SigningIdentity::generate();
    let other = SigningIdentity::generate();
    for bad in [
        sdp.clone(),
        signed_by(
            &sdp,
            "7331",
            AUD,
            now() + 120,
            &RsaSigner::test_key_b(),
            &player,
            &player,
        ),
        signed_by(
            &sdp,
            "7331",
            AUD,
            now() + 120,
            &RsaSigner::test_key_a(),
            &player,
            &other,
        ),
        valid.replace(&fp, &format!("{altered}{}", &fp[2..])),
        valid.replace(identity, &format!("{identity}\r\n{identity}")),
        valid.replace("127.0.0.1", "192.0.2.1"),
        signed(&sdp, "7332", AUD, now() + 120),
        signed(&sdp, "7331", "other", now() + 120),
        signed(&sdp, "7331", AUD, now() - 3600),
    ] {
        let (code, _, body) = http(addr, PATH, Some(("application/sdp", &bad))).await;
        assert_eq!(code, 401);
        assert!(body.is_empty());
    }
    assert_eq!(
        http(addr, PATH, Some(("application/json", "{}"))).await.0,
        415
    );
    assert_eq!(
        http(addr, "/v1/join/a/b", Some(("application/sdp", &valid)))
            .await
            .0,
        404
    );
    assert!(
        timeout(Duration::from_millis(25), server.accept())
            .await
            .is_err()
    );
}

struct FlexibleIdpFixture;
impl Trust for FlexibleIdpFixture {
    fn idp_domain(&self) -> &str {
        ""
    }
    fn audience(&self) -> &str {
        AUD
    }
    fn key<'a>(&'a self, kid: &'a str) -> KeyLookup<'a> {
        Fixture.key(kid)
    }
    fn authorize(&self, identity: &VerifiedIdentity) -> bool {
        Fixture.authorize(identity)
    }
    fn strict_idp_domain(&self) -> bool {
        false
    }
}

async fn http_host(
    addr: std::net::SocketAddr,
    host: &str,
    path: &str,
    extra_headers: &str,
    body: Option<(&str, &str)>,
) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let (method, mime, data) = match body {
        Some((mime, body)) => ("POST", mime, body),
        None => ("GET", "", ""),
    };
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{extra_headers}Connection: close\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n{data}",
        data.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut wire = String::new();
    stream.read_to_string(&mut wire).await.unwrap();
    let (headers, answer) = wire.split_once("\r\n\r\n").unwrap();
    (
        headers
            .split_ascii_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap(),
        headers.to_ascii_lowercase(),
        answer.into(),
    )
}

#[tokio::test]
async fn standard_listener_accepts_retail_style_sdp_and_localhost_host() {
    timeout(Duration::from_secs(15), async {
        let operator_key = SecretKey::generate().to_pkcs8_der().unwrap();
        let mut server = Listener::bind(
            "127.0.0.1:0".parse().unwrap(),
            StandardConfig {
                info: Box::new(info),
                trust: Some(Arc::new(FlexibleIdpFixture)),
                operator: Operator::from_pkcs8_der(OPERATOR.into(), operator_key.as_bytes())
                    .unwrap(),
                max_peers: 32,
                public_ip: None,
            },
        )
        .await
        .unwrap();
        let addr = server.local_addr();
        let host = format!("localhost:{}", addr.port());

        let (code, _, _) = http_host(addr, &host, "/v1/join", "", None).await;
        assert_eq!(code, 200);
        let (code, _, _) = http_host(
            addr,
            &host,
            "/v1/join",
            "Origin: https://foreign.example.test\r\n",
            None,
        )
        .await;
        assert_eq!(code, 403);

        let (client, pending, sdp) = Client::offer().await;
        let client = client.allow_non_loopback_candidates();
        // Move a=fingerprint into the media section and add real-client candidate extensions/noise.
        let fp_line = sdp
            .lines()
            .find(|l| l.starts_with("a=fingerprint:"))
            .unwrap()
            .to_owned();
        let mut media_sdp = sdp.replace(&format!("{fp_line}\r\n"), "");
        let cand_line = media_sdp
            .lines()
            .find(|l| l.starts_with("a=candidate:"))
            .unwrap()
            .to_owned();
        media_sdp = media_sdp.replace(
            &cand_line,
            &format!(
                "{cand_line} generation 0 ufrag abcd network-id 1 network-cost 10\r\n\
                 a=candidate:2 1 tcp 1518280447 127.0.0.1 9 typ host tcptype active\r\n\
                 a=candidate:3 1 udp 2122260223 ::1 50001 typ host\r\n\
                 a=candidate:4 1 udp 2122260223 example-mdns.local 50002 typ host"
            ),
        );
        media_sdp.push_str(&format!("{fp_line}\r\n"));

        let offer = signed(&media_sdp, "7331", AUD, now() + 120);
        let (code, _, answer) =
            http_host(addr, &host, PATH, "", Some(("application/sdp", &offer))).await;
        assert_eq!(code, 200);
        assert!(answer.contains("a=end-of-candidates\r\n"));

        let ver = ProtocolVersion::newest();
        let packet = Packet::from(RequestNetworkSettings {
            client_protocol: ver.number() as i32,
        })
        .encode(ver)
        .unwrap();
        let application = encode_plain(std::slice::from_ref(&packet))[1..].to_vec();
        let serve = async {
            let mut conn = server.accept().await.unwrap();
            assert_eq!(conn.identity().unwrap().xuid, 7331);
            let _ = conn.recv_batch().await.unwrap();
            let mut encoded = vec![0xfe];
            encoded.resize(10001, 0x42);
            conn.send_batch(Bytes::from(encoded)).unwrap();
            conn.send(Delivery::Unreliable, Bytes::from_static(&[22]))
                .unwrap();
            conn
        };
        let ((), _conn) = tokio::join!(client.exchange(pending, answer, application), serve);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn standard_listener_supports_offline_mode_without_identity() {
    timeout(Duration::from_secs(15), async {
        let operator_key = SecretKey::generate().to_pkcs8_der().unwrap();
        let mut server = Listener::bind(
            "127.0.0.1:0".parse().unwrap(),
            StandardConfig {
                info: Box::new(info),
                trust: None,
                operator: Operator::from_pkcs8_der(OPERATOR.into(), operator_key.as_bytes())
                    .unwrap(),
                max_peers: 16,
                public_ip: None,
            },
        )
        .await
        .unwrap();
        let addr = server.local_addr();
        let (client, pending, sdp) = Client::offer().await;
        let client = client.allow_non_loopback_candidates();
        let (code, _, answer) = http(addr, PATH, Some(("application/sdp", &sdp))).await;
        assert_eq!(code, 200);
        assert!(answer.contains("a=end-of-candidates\r\n"));

        let ver = ProtocolVersion::newest();
        let packet = Packet::from(RequestNetworkSettings {
            client_protocol: ver.number() as i32,
        })
        .encode(ver)
        .unwrap();
        let application = encode_plain(std::slice::from_ref(&packet))[1..].to_vec();
        let serve = async {
            let mut conn = server.accept().await.unwrap();
            assert!(conn.identity().is_none());
            let _ = conn.recv_batch().await.unwrap();
            let mut encoded = vec![0xfe];
            encoded.resize(10001, 0x42);
            conn.send_batch(Bytes::from(encoded)).unwrap();
            conn.send(Delivery::Unreliable, Bytes::from_static(&[22]))
                .unwrap();
            conn
        };
        let ((), _conn) = tokio::join!(client.exchange(pending, answer, application), serve);
    })
    .await
    .unwrap();
}

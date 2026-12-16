//! Independent fixture client shared by the transport and frontend integration tests.
//! No production credentials, network services or public addresses.
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as URL},
};
use composter_bedrock_protocol::forge::SigningIdentity;
use p384::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddr},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use str0m::{
    Candidate, Event, Input, Output, Rtc, RtcConfig,
    change::{SdpAnswer, SdpPendingOffer},
    channel::{ChannelConfig, ChannelId, Reliability},
    net::{Protocol, Receive},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
    time::sleep_until,
};

pub const OPERATOR: &str = "operator.example.test";
pub const PATH: &str = "/v1/join/client-7";
const REL: &str = "ReliableDataChannel";
const UNREL: &str = "UnreliableDataChannel";

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}
pub async fn http(
    addr: SocketAddr,
    path: &str,
    body: Option<(&str, &str)>,
) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let (method, mime, data) = match body {
        Some((mime, body)) => ("POST", mime, body),
        None => ("GET", "", ""),
    };
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n{data}",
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

pub fn canonical(sdp: &str) -> Value {
    let fp: Vec<_> = sdp
        .lines()
        .filter_map(|line| line.strip_prefix("a=fingerprint:"))
        .map(|value| {
            let (algorithm, digest) = value.split_once(' ').unwrap();
            // Explicit canonical order even when Cargo unifies serde_json/preserve_order.
            json!({"algorithm":algorithm,"digest":digest})
        })
        .collect();
    assert!(!fp.is_empty());
    json!({"fingerprint":fp})
}

pub fn signed_offer(sdp: &str, domain: &str, jwt: &str, signer: &SigningIdentity) -> String {
    let jws = signer.sign_jwt(&json!({"alg":"ES384"}), &canonical(sdp));
    let (h, _) = jws.split_once('.').unwrap();
    let (_, s) = jws.rsplit_once('.').unwrap();
    let assertion = json!({"token":jwt,"fingerprints":format!("{h}..{s}")});
    let attr = STANDARD.encode(
        json!({"idp":{"domain":domain,"protocol":"default"},"assertion":assertion.to_string()})
            .to_string(),
    );
    sdp.replacen("\r\nm=", &format!("\r\na=identity:{attr}\r\nm="), 1)
}

fn decode_json(base64url: &str) -> Value {
    serde_json::from_slice(&URL.decode(base64url).unwrap()).unwrap()
}

pub fn verify_answer(answer: &str) -> String {
    let (head, _) = answer.split_once("\r\nm=").unwrap();
    let identity = head
        .lines()
        .last()
        .unwrap()
        .strip_prefix("a=identity:")
        .unwrap();
    let env: Value = serde_json::from_slice(&STANDARD.decode(identity).unwrap()).unwrap();
    assert_eq!(env["idp"], json!({"domain":OPERATOR,"protocol":"default"}));
    let assertion: Value = serde_json::from_str(env["assertion"].as_str().unwrap()).unwrap();
    let jwt = assertion["token"].as_str().unwrap();
    let (input, sig) = jwt.rsplit_once('.').unwrap();
    let (header, claims) = input.split_once('.').unwrap();
    assert_eq!(decode_json(header), json!({"alg":"ES384"}));
    let claims = decode_json(claims);
    assert_eq!(claims["iss"], OPERATOR);
    assert!(claims["exp"].as_i64().unwrap() > now());
    assert!(claims["iat"].as_i64().unwrap() <= now());
    let cpk = &claims["cpk"];
    assert_eq!(cpk["crv"], "P-384");
    assert_eq!(cpk["kty"], "EC");
    let mut point = vec![4];
    for axis in ["x", "y"] {
        point.extend(URL.decode(cpk[axis].as_str().unwrap()).unwrap());
    }
    let key = VerifyingKey::from_sec1_bytes(&point).unwrap();
    key.verify(
        input.as_bytes(),
        &Signature::from_slice(&URL.decode(sig).unwrap()).unwrap(),
    )
    .unwrap();
    let (h, s) = assertion["fingerprints"]
        .as_str()
        .unwrap()
        .split_once("..")
        .unwrap();
    assert_eq!(decode_json(h), json!({"alg":"ES384"}));
    let input = format!("{h}.{}", URL.encode(canonical(answer).to_string()));
    key.verify(
        input.as_bytes(),
        &Signature::from_slice(&URL.decode(s).unwrap()).unwrap(),
    )
    .unwrap();
    answer.replace(&format!("a=identity:{identity}\r\n"), "")
}

pub struct Client {
    rtc: Rtc,
    socket: UdpSocket,
    pub reliable: ChannelId,
    pub unreliable: ChannelId,
    loopback_only: bool,
}
impl Client {
    pub async fn offer() -> (Self, SdpPendingOffer, String) {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let mut rtc = RtcConfig::new()
            .set_sctp_max_message_size(4096)
            .build(Instant::now());
        rtc.add_local_candidate(Candidate::host(socket.local_addr().unwrap(), "udp").unwrap())
            .unwrap();
        let mut change = rtc.sdp_api();
        let reliable = change.add_channel(REL.into());
        let unreliable = change.add_channel_with_config(ChannelConfig {
            label: UNREL.into(),
            ordered: false,
            reliability: Reliability::MaxRetransmits { retransmits: 0 },
            ..Default::default()
        });
        let (offer, pending) = change.apply().unwrap();
        let sdp = offer.to_sdp_string();
        let fp = sdp
            .lines()
            .find(|line| line.starts_with("a=fingerprint:"))
            .unwrap();
        let sdp =
            sdp.replace(&format!("{fp}\r\n"), "")
                .replacen("\r\nm=", &format!("\r\n{fp}\r\nm="), 1);
        (
            Self {
                rtc,
                socket,
                reliable,
                unreliable,
                loopback_only: true,
            },
            pending,
            sdp,
        )
    }

    #[allow(dead_code)]
    pub fn allow_non_loopback_candidates(mut self) -> Self {
        self.loopback_only = false;
        self
    }

    pub fn accept(&mut self, pending: SdpPendingOffer, answer: &str) {
        let verified = verify_answer(answer);
        self.rtc
            .sdp_api()
            .accept_answer(pending, SdpAnswer::from_sdp_string(&verified).unwrap())
            .unwrap();
    }
    pub fn write(&mut self, id: ChannelId, data: &[u8]) {
        assert!(self.rtc.channel(id).unwrap().write(true, data).unwrap());
    }
    pub async fn event(&mut self) -> Event {
        let mut buf = vec![0; 65536];
        let local = self.socket.local_addr().unwrap();
        loop {
            match self.rtc.poll_output().unwrap() {
                Output::Event(event) => return event,
                Output::Transmit(tx) => {
                    if self.loopback_only {
                        assert_eq!(tx.destination.ip(), Ipv4Addr::LOCALHOST);
                        self.socket
                            .send_to(&tx.contents, tx.destination)
                            .await
                            .unwrap();
                    } else if tx.destination.ip() == Ipv4Addr::LOCALHOST {
                        let _ = self.socket.send_to(&tx.contents, tx.destination).await;
                    }
                }
                Output::Timeout(wake) => tokio::select! {
                    _=sleep_until(wake.into())=>self.rtc.handle_input(Input::Timeout(Instant::now())).unwrap(),
                    incoming=self.socket.recv_from(&mut buf)=>{
                        let (n,source)=incoming.unwrap();
                        let contents=(&buf[..n]).try_into().unwrap();
                        self.rtc.handle_input(Input::Receive(Instant::now(),Receive{proto:Protocol::Udp,source,destination:local,contents})).unwrap();
                    }
                },
            }
        }
    }
}

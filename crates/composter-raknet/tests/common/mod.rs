#![allow(dead_code)]

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use composter_raknet::{RakConfig, RakListener};
use tokio::net::UdpSocket;

pub const MAGIC: [u8; 16] = [
    0x00, 0xff, 0xff, 0x00, 0xfe, 0xfe, 0xfe, 0xfe, 0xfd, 0xfd, 0xfd, 0xfd, 0x12, 0x34, 0x56, 0x78,
];

/// Generous bound for anything that should finish in well under a second.
pub async fn within<T>(secs: u64, f: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(secs), f)
        .await
        .unwrap_or_else(|_| panic!("timed out after {secs}s"))
}

pub async fn server(cfg: RakConfig) -> RakListener {
    RakListener::bind("127.0.0.1:0", cfg).await.expect("bind")
}

pub fn default_cfg(adv: &'static str) -> RakConfig {
    RakConfig {
        advertisement: Bytes::from_static(adv.as_bytes()),
        ..RakConfig::default()
    }
}

/// Deterministic pseudo-random packet content.
pub fn blob(seed: u8, len: usize) -> Bytes {
    let mut x = u32::from(seed)
        .wrapping_mul(2_654_435_761)
        .wrapping_add(12345);
    let mut v = Vec::with_capacity(len + 1);
    v.push(0xfe);
    for _ in 0..len {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        v.push((x >> 8) as u8);
    }
    Bytes::from(v)
}

#[derive(Clone, Copy)]
pub struct Lossy {
    /// Probability of dropping a connected-mode datagram, per direction.
    pub loss: f64,
    pub dup: f64,
    /// Each datagram is delayed by a random 0..=jitter_ms (this reorders).
    pub jitter_ms: u64,
    pub seed: u64,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() % 1_000_000) as f64 / 1_000_000.0 < p
    }
}

/// A UDP relay that drops, duplicates and reorders datagrams between one client and `server`.
/// Offline (handshake) messages pass untouched so that setup is fast; every connected-mode
/// datagram, in both directions, is subject to the impairments. Returns the address the client
/// should connect to.
pub async fn lossy_proxy(server: SocketAddr, imp: Lossy) -> SocketAddr {
    let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let back = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let front_addr = front.local_addr().unwrap();
    tokio::spawn(async move {
        let mut rng = Rng(imp.seed | 1);
        let mut client: Option<SocketAddr> = None;
        let (mut b1, mut b2) = (vec![0u8; 2048], vec![0u8; 2048]);
        loop {
            let (data, to_server) = tokio::select! {
                r = front.recv_from(&mut b1) => match r {
                    Ok((n, src)) => { client = Some(src); (b1[..n].to_vec(), true) }
                    Err(_) => continue,
                },
                r = back.recv_from(&mut b2) => match r {
                    Ok((n, _)) => (b2[..n].to_vec(), false),
                    Err(_) => continue,
                },
            };
            let connected = data[0] & 0x80 != 0;
            if connected && rng.chance(imp.loss) {
                continue;
            }
            let copies = if connected && rng.chance(imp.dup) {
                2
            } else {
                1
            };
            for _ in 0..copies {
                let delay = if connected && imp.jitter_ms > 0 {
                    rng.next() % (imp.jitter_ms + 1)
                } else {
                    0
                };
                let (front, back, data) = (front.clone(), back.clone(), data.clone());
                let dest = if to_server { Some(server) } else { client };
                tokio::spawn(async move {
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                    }
                    if let Some(dest) = dest {
                        let _ = if to_server {
                            back.send_to(&data, dest).await
                        } else {
                            front.send_to(&data, dest).await
                        };
                    }
                });
            }
        }
    });
    front_addr
}

// ----------------------------------------------------------------------------------------
// Hand-written wire encoders, deliberately independent of the crate's own codecs.

pub fn raw_ping() -> Vec<u8> {
    let mut v = vec![0x01];
    v.extend_from_slice(&99i64.to_be_bytes());
    v.extend_from_slice(&MAGIC);
    v.extend_from_slice(&(-7i64).to_be_bytes());
    v
}

pub fn raw_ocr1(mtu: usize, protocol: u8) -> Vec<u8> {
    let mut v = vec![0u8; mtu - 28];
    v[0] = 0x05;
    v[1..17].copy_from_slice(&MAGIC);
    v[17] = protocol;
    v
}

pub fn raw_ocr2(cookie: Option<u32>, mtu: u16, guid: i64) -> Vec<u8> {
    let mut v = vec![0x07];
    v.extend_from_slice(&MAGIC);
    if let Some(c) = cookie {
        v.extend_from_slice(&c.to_be_bytes());
        v.push(0);
    }
    v.extend_from_slice(&[4, !127, !0, !0, !1, 0x4a, 0xbc]); // 127.0.0.1:19132
    v.extend_from_slice(&mtu.to_be_bytes());
    v.extend_from_slice(&guid.to_be_bytes());
    v
}

/// A datagram with one reliable-ordered frame on channel 0.
pub fn raw_ro_datagram(seq: u32, msg_index: u32, order_index: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = vec![0x84, seq as u8, (seq >> 8) as u8, (seq >> 16) as u8];
    v.push(3 << 5);
    v.extend_from_slice(&((payload.len() as u16) << 3).to_be_bytes());
    v.extend_from_slice(&[
        msg_index as u8,
        (msg_index >> 8) as u8,
        (msg_index >> 16) as u8,
    ]);
    v.extend_from_slice(&[
        order_index as u8,
        (order_index >> 8) as u8,
        (order_index >> 16) as u8,
    ]);
    v.push(0);
    v.extend_from_slice(payload);
    v
}

pub async fn recv_timeout(s: &UdpSocket, ms: u64) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 2048];
    match tokio::time::timeout(Duration::from_millis(ms), s.recv_from(&mut buf)).await {
        Ok(Ok((n, _))) => Some(buf[..n].to_vec()),
        _ => None,
    }
}

/// A raw UDP peer that completes the offline handshake by hand and returns the cookie-checked
/// MTU. Returns `(socket, mtu)`.
pub async fn raw_offline_handshake(
    server: SocketAddr,
    mtu: usize,
    cookie_mode: bool,
) -> (UdpSocket, u16) {
    let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    s.connect(server).await.unwrap();
    s.send(&raw_ocr1(mtu, 11)).await.unwrap();
    let r1 = within(5, recv_timeout_forever(&s)).await;
    assert_eq!(r1[0], 0x06);
    assert_eq!(&r1[1..17], &MAGIC);
    let (cookie, got_mtu) = if cookie_mode {
        assert_eq!(r1[25], 1, "server announces security");
        (
            Some(u32::from_be_bytes(r1[26..30].try_into().unwrap())),
            u16::from_be_bytes([r1[30], r1[31]]),
        )
    } else {
        assert_eq!(r1[25], 0);
        (None, u16::from_be_bytes([r1[26], r1[27]]))
    };
    s.send(&raw_ocr2(cookie, got_mtu, -12345)).await.unwrap();
    let r2 = within(5, recv_timeout_forever(&s)).await;
    assert_eq!(r2[0], 0x08);
    assert_eq!(&r2[1..17], &MAGIC);
    (s, got_mtu)
}

pub async fn recv_timeout_forever(s: &UdpSocket) -> Vec<u8> {
    let mut buf = vec![0u8; 2048];
    let n = s.recv(&mut buf).await.unwrap();
    buf[..n].to_vec()
}

//! End-to-end tests over real UDP on 127.0.0.1 with the crate's own client and hand-written
//! raw wire bytes. Third-party client interop lives in `interop.rs`.

mod common;

use std::time::Duration;

use bytes::Bytes;
use common::*;
use composter_raknet::client::{self, ClientConfig};
use composter_raknet::{CloseReason, RakConfig, Reliability, SendError};

fn ccfg() -> ClientConfig {
    ClientConfig {
        timeout: Duration::from_secs(20),
        ..ClientConfig::default()
    }
}

async fn connected_pair(
    cfg: RakConfig,
) -> (
    composter_raknet::RakListener,
    composter_raknet::RakConnection,
    composter_raknet::RakConnection,
) {
    let l = server(cfg).await;
    let addr = l.local_addr();
    let (c, s) = within(20, async {
        tokio::join!(client::connect(addr, ccfg()), l.accept())
    })
    .await;
    (l, c.expect("client connect"), s.expect("accept"))
}

#[tokio::test]
async fn ping_returns_advertisement_and_it_can_change() {
    let l = server(default_cfg("MCPE;first")).await;
    let addr = l.local_addr();
    let a = within(5, client::ping(addr, Duration::from_secs(4)))
        .await
        .unwrap();
    assert_eq!(&a[..], b"MCPE;first");
    l.set_advertisement(Bytes::from_static(b"MCPE;second"))
        .unwrap();
    let a = within(5, client::ping(addr, Duration::from_secs(4)))
        .await
        .unwrap();
    assert_eq!(&a[..], b"MCPE;second");
    assert!(l.set_advertisement(Bytes::from(vec![0; 100_000])).is_err());
}

#[tokio::test]
async fn raw_wire_pong_and_handshake_bytes() {
    let l = server(default_cfg("MCPE;raw")).await;
    let s = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    s.connect(l.local_addr()).await.unwrap();
    s.send(&raw_ping()).await.unwrap();
    let p = within(5, recv_timeout_forever(&s)).await;
    assert_eq!(p[0], 0x1c);
    assert_eq!(
        i64::from_be_bytes(p[1..9].try_into().unwrap()),
        99,
        "ping time echoed"
    );
    assert_eq!(i64::from_be_bytes(p[9..17].try_into().unwrap()), l.guid());
    assert_eq!(&p[17..33], &MAGIC);
    assert_eq!(u16::from_be_bytes([p[33], p[34]]) as usize, p.len() - 35);
    assert_eq!(&p[35..], b"MCPE;raw");

    // MTU negotiation: request padded to 1200 + 28 -> reply says 1200; oversized is clamped.
    for (req, want) in [(1200usize, 1200u16), (1492, 1492)] {
        s.send(&raw_ocr1(req, 11)).await.unwrap();
        let r = within(5, recv_timeout_forever(&s)).await;
        assert_eq!(r[0], 0x06);
        assert_eq!(u16::from_be_bytes([r[30], r[31]]), want);
        assert!(
            r.len() < req / 4,
            "reply must be far smaller than the request"
        );
    }
    // Server-side cap on MTU.
    let l2 = server(RakConfig {
        max_mtu: 900,
        ..default_cfg("x")
    })
    .await;
    s.connect(l2.local_addr()).await.unwrap();
    s.send(&raw_ocr1(1400, 11)).await.unwrap();
    let r = within(5, recv_timeout_forever(&s)).await;
    assert_eq!(u16::from_be_bytes([r[30], r[31]]), 900);
}

#[tokio::test]
async fn incompatible_protocol_gets_reply_and_tiny_requests_get_none() {
    let l = server(default_cfg("x")).await;
    let s = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    s.connect(l.local_addr()).await.unwrap();
    s.send(&raw_ocr1(1200, 10)).await.unwrap();
    let r = within(5, recv_timeout_forever(&s)).await;
    assert_eq!(r[0], 0x19);
    assert_eq!(r[1], 11, "server protocol");
    assert_eq!(&r[2..18], &MAGIC);
    assert_eq!(i64::from_be_bytes(r[18..26].try_into().unwrap()), l.guid());
    // A 100-byte request 1 implies an MTU below the minimum: no reply at all (amplification).
    s.send(&raw_ocr1(128, 11)).await.unwrap();
    assert!(recv_timeout(&s, 300).await.is_none());
}

#[tokio::test]
async fn bad_or_missing_cookie_creates_no_session() {
    let l = server(default_cfg("x")).await;
    let s = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    s.connect(l.local_addr()).await.unwrap();
    s.send(&raw_ocr1(1200, 11)).await.unwrap();
    let r = within(5, recv_timeout_forever(&s)).await;
    let good = u32::from_be_bytes(r[26..30].try_into().unwrap());
    s.send(&raw_ocr2(Some(good ^ 1), 1200, -5)).await.unwrap();
    s.send(&raw_ocr2(None, 1200, -5)).await.unwrap();
    assert!(
        recv_timeout(&s, 300).await.is_none(),
        "no reply 2 for a bad cookie"
    );
    assert_eq!(l.session_count(), 0);
    // A request 2 arriving from a different address with this cookie is rejected as well.
    let other = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    other.connect(l.local_addr()).await.unwrap();
    other.send(&raw_ocr2(Some(good), 1200, -5)).await.unwrap();
    assert!(recv_timeout(&other, 300).await.is_none());
    // The correct cookie works from the original address.
    s.send(&raw_ocr2(Some(good), 1200, -5)).await.unwrap();
    assert_eq!(within(5, recv_timeout_forever(&s)).await[0], 0x08);
    assert_eq!(l.session_count(), 1);
}

#[tokio::test]
async fn raw_client_full_handshake_then_game_packets_and_ack() {
    let l = server(default_cfg("x")).await;
    let (s, mtu) = raw_offline_handshake(l.local_addr(), 1400, true).await;
    assert_eq!(mtu, 1400);
    // CONNECTION_REQUEST (0x09): guid, time, secure
    let mut cr = vec![0x09];
    cr.extend_from_slice(&(-12345i64).to_be_bytes());
    cr.extend_from_slice(&1000i64.to_be_bytes());
    cr.push(0);
    s.send(&raw_ro_datagram(0, 0, 0, &cr)).await.unwrap();
    // Expect an ACK for datagram 0 and a datagram carrying CONNECTION_REQUEST_ACCEPTED (0x10).
    let (mut got_ack, mut got_cra) = (false, false);
    while !(got_ack && got_cra) {
        let d = within(5, recv_timeout_forever(&s)).await;
        if d[0] == 0xc0 {
            assert_eq!(&d[1..], &[0, 1, 1, 0, 0, 0], "ACK of single datagram 0");
            got_ack = true;
        } else if d[0] & 0x80 != 0 {
            // header(1) seq(3) | flags(1) len(2) msg(3) order(3) chan(1) | payload
            assert_eq!(d[4] >> 5, 3, "reliable ordered");
            assert_eq!(d[14], 0x10, "CRA id");
            let bits = u16::from_be_bytes([d[5], d[6]]) >> 3;
            assert!(bits >= 1 + 7 + 2 + 20 * 7 + 16);
            assert_eq!(&d[15..20], &[4, !127, !0, !0, !1], "our address echoed");
            let our_port = s.local_addr().unwrap().port();
            assert_eq!(u16::from_be_bytes([d[20], d[21]]), our_port);
            got_cra = true;
        }
    }
    // NEW_INCOMING_CONNECTION then a game packet.
    let mut nic = vec![0x13];
    nic.extend_from_slice(&[4, !127, !0, !0, !1, 0x4a, 0xbc]);
    for _ in 0..20 {
        nic.extend_from_slice(&[4, 255, 255, 255, 255, 0, 0]);
    }
    nic.extend_from_slice(&[0; 16]);
    s.send(&raw_ro_datagram(1, 1, 1, &nic)).await.unwrap();
    s.send(&raw_ro_datagram(2, 2, 2, b"\xfehello bedrock"))
        .await
        .unwrap();
    let conn = within(5, l.accept()).await.unwrap();
    assert_eq!(conn.mtu(), 1400);
    assert_eq!(conn.peer_addr(), s.local_addr().unwrap());
    let pkt = within(5, conn.recv()).await.unwrap();
    assert_eq!(&pkt[..], b"\xfehello bedrock", "0xFE passed through");
    // server -> raw client
    conn.send(
        Bytes::from_static(b"\xfereply"),
        Reliability::ReliableOrdered,
    )
    .unwrap();
    loop {
        let d = within(5, recv_timeout_forever(&s)).await;
        if d[0] & 0xc0 == 0x80 && d.len() > 17 && d[d.len() - 6..] == *b"\xfereply" {
            break;
        }
    }
}

#[tokio::test]
async fn handshake_small_packets_both_ways() {
    let (_l, c, s) = connected_pair(default_cfg("x")).await;
    assert_eq!(c.mtu(), s.mtu());
    assert!(c.mtu() <= 1400);
    c.send(
        Bytes::from_static(b"\xfeclient says hi"),
        Reliability::ReliableOrdered,
    )
    .unwrap();
    s.send(
        Bytes::from_static(b"\xfeserver says hi"),
        Reliability::ReliableOrdered,
    )
    .unwrap();
    assert_eq!(
        &within(5, s.recv()).await.unwrap()[..],
        b"\xfeclient says hi"
    );
    assert_eq!(
        &within(5, c.recv()).await.unwrap()[..],
        b"\xfeserver says hi"
    );
    // many small packets keep their order
    for i in 0..500u32 {
        let mut p = vec![0xfe];
        p.extend_from_slice(&i.to_be_bytes());
        c.send(Bytes::from(p), Reliability::ReliableOrdered)
            .unwrap();
    }
    for i in 0..500u32 {
        let p = within(10, s.recv()).await.unwrap();
        assert_eq!(p[1..], i.to_be_bytes());
    }
    // other reliabilities arrive too
    for (i, r) in [
        Reliability::Unreliable,
        Reliability::Reliable,
        Reliability::ReliableSequenced,
        Reliability::UnreliableSequenced,
    ]
    .into_iter()
    .enumerate()
    {
        s.send(Bytes::from(vec![0xfe, i as u8]), r).unwrap();
        assert_eq!(within(5, c.recv()).await.unwrap()[1], i as u8);
    }
}

#[tokio::test]
async fn large_packets_both_ways_are_split_and_intact() {
    let (_l, c, s) = connected_pair(default_cfg("x")).await;
    let (a, b) = (blob(1, 100_000), blob(2, 300_000));
    assert!(a.len() > 64 * 1024);
    c.send(a.clone(), Reliability::ReliableOrdered).unwrap();
    s.send(b.clone(), Reliability::ReliableOrdered).unwrap();
    // smaller packets queued behind a big one still arrive after it, in order
    c.send(blob(3, 10), Reliability::ReliableOrdered).unwrap();
    assert_eq!(within(20, s.recv()).await.unwrap(), a);
    assert_eq!(within(20, s.recv()).await.unwrap(), blob(3, 10));
    assert_eq!(within(20, c.recv()).await.unwrap(), b);
    assert_eq!(
        c.send(
            Bytes::from(vec![1; c.max_packet_len() + 1]),
            Reliability::ReliableOrdered
        ),
        Err(SendError::TooLarge)
    );
    assert_eq!(
        c.send(Bytes::new(), Reliability::ReliableOrdered),
        Err(SendError::TooLarge)
    );
}

async fn lossy_transfer(imp: Lossy) {
    let l = server(default_cfg("x")).await;
    let proxy = lossy_proxy(l.local_addr(), imp).await;
    let (c, s) = within(30, async {
        tokio::join!(client::connect(proxy, ccfg()), l.accept())
    })
    .await;
    let (c, s) = (c.unwrap(), s.unwrap());
    // 150 packets per direction of mixed sizes, interleaved in time
    let sizes: Vec<usize> = (0..150)
        .map(|i| {
            if i % 7 == 0 {
                3000 + i * 400
            } else {
                20 + (i * 37) % 600
            }
        })
        .collect();
    let (cs, ss) = (sizes.clone(), sizes.clone());
    let c = std::sync::Arc::new(c);
    let s = std::sync::Arc::new(s);
    let c2 = c.clone();
    let w1 = tokio::spawn(async move {
        for (i, n) in cs.iter().enumerate() {
            c2.send(blob(i as u8, *n), Reliability::ReliableOrdered)
                .unwrap();
            if i % 10 == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    });
    let s3 = s.clone();
    let w2 = tokio::spawn(async move {
        for (i, n) in ss.iter().enumerate() {
            s3.send(blob(100 + i as u8, *n), Reliability::ReliableOrdered)
                .unwrap();
            if i % 10 == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    });
    for (i, n) in sizes.iter().enumerate() {
        assert_eq!(
            within(60, s.recv()).await.unwrap(),
            blob(i as u8, *n),
            "server got packet {i}"
        );
        assert_eq!(
            within(60, c.recv()).await.unwrap(),
            blob(100 + i as u8, *n),
            "client got packet {i}"
        );
    }
    w1.await.unwrap();
    w2.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_order_delivery_under_loss() {
    lossy_transfer(Lossy {
        loss: 0.15,
        dup: 0.0,
        jitter_ms: 0,
        seed: 1,
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_order_delivery_under_reordering() {
    lossy_transfer(Lossy {
        loss: 0.0,
        dup: 0.0,
        jitter_ms: 60,
        seed: 2,
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_order_delivery_under_duplication() {
    lossy_transfer(Lossy {
        loss: 0.0,
        dup: 0.4,
        jitter_ms: 5,
        seed: 3,
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_order_delivery_under_loss_reorder_and_duplication() {
    lossy_transfer(Lossy {
        loss: 0.12,
        dup: 0.15,
        jitter_ms: 40,
        seed: 4,
    })
    .await;
}

#[tokio::test]
async fn client_disconnect_reaches_server() {
    let (l, c, s) = connected_pair(default_cfg("x")).await;
    c.send(blob(1, 50), Reliability::ReliableOrdered).unwrap();
    c.close().await;
    // data sent before the disconnect is still delivered, then recv ends
    assert_eq!(within(5, s.recv()).await.unwrap(), blob(1, 50));
    assert_eq!(within(5, s.recv()).await, None);
    assert_eq!(s.close_reason(), Some(CloseReason::PeerDisconnected));
    assert_eq!(c.close_reason(), Some(CloseReason::Local));
    assert_eq!(
        s.send(blob(2, 5), Reliability::Reliable),
        Err(SendError::Closed)
    );
    within(5, async {
        while l.session_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[tokio::test]
async fn server_disconnect_reaches_client() {
    let (_l, c, s) = connected_pair(default_cfg("x")).await;
    s.send(blob(1, 50), Reliability::ReliableOrdered).unwrap();
    s.close().await;
    assert_eq!(within(5, c.recv()).await.unwrap(), blob(1, 50));
    assert_eq!(within(5, c.recv()).await, None);
    assert_eq!(c.close_reason(), Some(CloseReason::PeerDisconnected));
}

#[tokio::test]
async fn dropping_a_handle_disconnects_gracefully() {
    let (_l, c, s) = connected_pair(default_cfg("x")).await;
    drop(c);
    assert_eq!(within(5, s.recv()).await, None);
    assert_eq!(s.close_reason(), Some(CloseReason::PeerDisconnected));
}

#[tokio::test]
async fn silent_peer_times_out() {
    let cfg = RakConfig {
        idle_timeout: Duration::from_millis(700),
        ..default_cfg("x")
    };
    let l = server(cfg).await;
    let (s, _) = raw_offline_handshake(l.local_addr(), 1400, true).await;
    let mut cr = vec![0x09];
    cr.extend_from_slice(&[0; 17]);
    s.send(&raw_ro_datagram(0, 0, 0, &cr)).await.unwrap();
    let mut nic = vec![0x13];
    nic.extend_from_slice(&[4, 255, 255, 255, 255, 0, 0]);
    nic.extend_from_slice(&[0; 16]);
    s.send(&raw_ro_datagram(1, 1, 1, &nic)).await.unwrap();
    let conn = within(5, l.accept()).await.unwrap();
    // The peer now says nothing at all.
    assert_eq!(within(10, conn.closed()).await, CloseReason::TimedOut);
    assert_eq!(within(5, conn.recv()).await, None);
    within(5, async {
        while l.session_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[tokio::test]
async fn handshake_that_never_completes_is_dropped() {
    let cfg = RakConfig {
        handshake_timeout: Duration::from_millis(500),
        ..default_cfg("x")
    };
    let l = server(cfg).await;
    let (_s, _) = raw_offline_handshake(l.local_addr(), 1400, true).await;
    assert_eq!(l.session_count(), 1);
    within(10, async {
        while l.session_count() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn session_limits_total_and_per_ip() {
    let cfg = RakConfig {
        max_sessions_per_ip: 2,
        max_sessions: 3,
        ..default_cfg("x")
    };
    let l = server(cfg).await;
    let a = l.local_addr();
    let _h1 = raw_offline_handshake(a, 1200, true).await;
    let _h2 = raw_offline_handshake(a, 1200, true).await;
    // third from the same IP (127.0.0.1) is refused: no reply 2
    let s = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    s.connect(a).await.unwrap();
    s.send(&raw_ocr1(1200, 11)).await.unwrap();
    let r = within(5, recv_timeout_forever(&s)).await;
    let cookie = u32::from_be_bytes(r[26..30].try_into().unwrap());
    s.send(&raw_ocr2(Some(cookie), 1200, -3)).await.unwrap();
    assert!(recv_timeout(&s, 400).await.is_none());
    assert_eq!(l.session_count(), 2);
}

#[tokio::test]
async fn unread_receive_queue_is_bounded_in_bytes() {
    let (_l, c, s) = connected_pair(default_cfg("x")).await;
    // Far fewer packets than the packet-count bound (4096), but more bytes than the byte bound.
    let packet = blob(7, 16_000);
    let total = composter_raknet::limits::RECV_QUEUE_BYTES / packet.len() * 2;
    assert!(total < composter_raknet::limits::RECV_QUEUE_PACKETS);
    let sender = tokio::spawn(async move {
        for _ in 0..total {
            // The client's own send queue is bounded as well; retry until it has room.
            while c
                .send(packet.clone(), Reliability::ReliableOrdered)
                .is_err()
            {
                if c.is_closed() {
                    return c;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        c
    });
    // Nobody reads on the server side: the session must end by itself.
    let reason = within(30, s.closed()).await;
    assert_eq!(reason, CloseReason::ReceiveQueueFull);
    sender.abort();
}

#[tokio::test]
async fn read_packets_free_the_byte_budget() {
    let (_l, c, s) = connected_pair(default_cfg("x")).await;
    // Many times the byte bound in total, but read as it arrives: the session stays up.
    let packet = blob(9, 100_000);
    let rounds = composter_raknet::limits::RECV_QUEUE_BYTES / packet.len() * 2;
    for _ in 0..rounds {
        c.send(packet.clone(), Reliability::ReliableOrdered)
            .unwrap();
        assert_eq!(within(20, s.recv()).await.unwrap().len(), packet.len());
    }
    assert!(!s.is_closed());
}

#[tokio::test]
async fn unconnected_pings_are_rate_limited_per_ip() {
    let l = server(default_cfg("x")).await;
    let s = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    s.connect(l.local_addr()).await.unwrap();
    for _ in 0..200 {
        s.send(&raw_ping()).await.unwrap();
    }
    let mut pongs = 0;
    while recv_timeout(&s, 300).await.is_some() {
        pongs += 1;
    }
    assert!(pongs >= 1, "some pings are answered");
    assert!(pongs < 60, "a flood is cut off ({pongs} pongs)");
}

#[tokio::test]
async fn garbage_never_disturbs_established_sessions() {
    let (l, c, s) = connected_pair(default_cfg("x")).await;
    let g = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    g.connect(l.local_addr()).await.unwrap();
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    for i in 0..3000usize {
        let len = i % 1600; // includes oversize and empty
        let d: Vec<u8> = (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        let _ = g.send(&d).await;
    }
    c.send(blob(9, 500), Reliability::ReliableOrdered).unwrap();
    assert_eq!(within(10, s.recv()).await.unwrap(), blob(9, 500));
    assert!(!c.is_closed() && !s.is_closed());
}

#[tokio::test]
async fn shutdown_says_goodbye_and_stops_accepting() {
    let (l, c, s) = connected_pair(default_cfg("x")).await;
    let addr = l.local_addr();
    within(10, l.shutdown()).await;
    assert_eq!(within(5, c.recv()).await, None);
    assert_eq!(c.close_reason(), Some(CloseReason::PeerDisconnected));
    assert_eq!(s.close_reason(), Some(CloseReason::ListenerShutdown));
    assert!(l.accept().await.is_err());
    assert_eq!(l.session_count(), 0);
    // nobody answers pings any more
    assert!(
        client::ping(addr, Duration::from_millis(600))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn reconnect_from_same_port_replaces_stale_session() {
    let l = server(default_cfg("x")).await;
    let (s, _) = raw_offline_handshake(l.local_addr(), 1400, true).await;
    // complete handshake so the entry is "connected"
    let mut cr = vec![0x09];
    cr.extend_from_slice(&[0; 17]);
    s.send(&raw_ro_datagram(0, 0, 0, &cr)).await.unwrap();
    let mut nic = vec![0x13];
    nic.extend_from_slice(&[4, 255, 255, 255, 255, 0, 0]);
    nic.extend_from_slice(&[0; 16]);
    s.send(&raw_ro_datagram(1, 1, 1, &nic)).await.unwrap();
    let old = within(5, l.accept()).await.unwrap();
    // the same socket starts over
    s.send(&raw_ocr1(1400, 11)).await.unwrap();
    let r = loop {
        let d = within(5, recv_timeout_forever(&s)).await;
        if d[0] == 0x06 {
            break d;
        }
    };
    let cookie = u32::from_be_bytes(r[26..30].try_into().unwrap());
    s.send(&raw_ocr2(Some(cookie), 1400, -12345)).await.unwrap();
    assert_eq!(within(10, old.closed()).await, CloseReason::Replaced);
    assert_eq!(l.session_count(), 1);
}

//! Interoperability with an independent RakNet implementation (`rust-raknet`, used as a client).
//!
//! rust-raknet defaults to RakNet protocol 10, so the tests ask for 11 (what Bedrock speaks).
//! It does not implement the security cookie of open connection request 2, so the
//! listener runs with `security_cookie: false` here (the same setting go-raknet offers for hosts
//! that break cookies). Cookie handling is covered by the other test files with our own client.

mod common;

use bytes::Bytes;
use common::*;
use composter_raknet::{CloseReason, RakConfig, Reliability};
use rust_raknet::RaknetSocket;

fn cfg() -> RakConfig {
    RakConfig {
        security_cookie: false,
        advertisement: Bytes::from_static(
            b"MCPE;Interop;1;1.26.60;0;10;1;mcs;Survival;1;19132;19133;",
        ),
        ..RakConfig::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn third_party_client_ping_connect_exchange_and_disconnect() {
    let l = server(cfg()).await;
    let addr = l.local_addr();

    // ping -> pong carrying our advertisement
    let (_, motd) = within(10, RaknetSocket::ping(&addr)).await.unwrap();
    assert_eq!(
        motd,
        "MCPE;Interop;1;1.26.60;0;10;1;mcs;Survival;1;19132;19133;"
    );

    // full handshake
    let (client, conn) = within(20, async {
        let (c, s) = tokio::join!(RaknetSocket::connect_with_version(&addr, 11), l.accept());
        (c.unwrap(), s.unwrap())
    })
    .await;
    assert!(conn.mtu() >= 400 && conn.mtu() <= 1492);

    // small packets both ways (rust-raknet requires the 0xfe game-packet prefix)
    client
        .send(
            b"\xfehello from rust-raknet",
            rust_raknet::Reliability::ReliableOrdered,
        )
        .await
        .unwrap();
    assert_eq!(
        &within(10, conn.recv()).await.unwrap()[..],
        b"\xfehello from rust-raknet"
    );
    conn.send(
        Bytes::from_static(b"\xfehello from composter-raknet"),
        Reliability::ReliableOrdered,
    )
    .unwrap();
    assert_eq!(
        within(10, client.recv()).await.unwrap(),
        b"\xfehello from composter-raknet"
    );

    // large packets (> 64 KiB, forcing splits) both ways, content verified
    let up = blob(5, 150_000);
    let down = blob(6, 200_000);
    client
        .send(&up, rust_raknet::Reliability::ReliableOrdered)
        .await
        .unwrap();
    conn.send(down.clone(), Reliability::ReliableOrdered)
        .unwrap();
    assert_eq!(within(30, conn.recv()).await.unwrap(), up);
    assert_eq!(within(30, client.recv()).await.unwrap(), &down[..]);

    // ordering across mixed sizes
    for i in 0..40u8 {
        let n = if i % 5 == 0 { 5000 } else { 30 };
        client
            .send(&blob(i, n), rust_raknet::Reliability::ReliableOrdered)
            .await
            .unwrap();
    }
    for i in 0..40u8 {
        let n = if i % 5 == 0 { 5000 } else { 30 };
        assert_eq!(
            within(30, conn.recv()).await.unwrap(),
            blob(i, n),
            "packet {i}"
        );
    }

    // client disconnects. rust-raknet's `close` queues its reliable disconnect notification,
    // makes a single flush attempt and stops its sender (the raw 0x15 datagrams it adds are not
    // connected-mode traffic). While its in-flight window still holds unacknowledged frames,
    // which happens when the acknowledgements of the data above are late on a busy machine,
    // the notification can stay queued and we only learn of the departure from the idle timeout.
    // Waiting for its data to be acknowledged first makes the close the graceful one tested here.
    within(10, client.flush()).await.unwrap();
    client.close().await.unwrap();
    assert_eq!(within(10, conn.recv()).await, None);
    assert_eq!(conn.close_reason(), Some(CloseReason::PeerDisconnected));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn third_party_client_through_lossy_link_and_server_side_close() {
    let l = server(cfg()).await;
    let proxy = lossy_proxy(
        l.local_addr(),
        Lossy {
            loss: 0.08,
            dup: 0.1,
            jitter_ms: 30,
            seed: 77,
        },
    )
    .await;
    let (client, conn) = within(40, async {
        let (c, s) = tokio::join!(RaknetSocket::connect_with_version(&proxy, 11), l.accept());
        (c.unwrap(), s.unwrap())
    })
    .await;
    let big = blob(8, 120_000);
    client
        .send(&big, rust_raknet::Reliability::ReliableOrdered)
        .await
        .unwrap();
    for i in 0..30u8 {
        client
            .send(&blob(i, 200), rust_raknet::Reliability::ReliableOrdered)
            .await
            .unwrap();
    }
    assert_eq!(within(60, conn.recv()).await.unwrap(), big);
    for i in 0..30u8 {
        assert_eq!(
            within(60, conn.recv()).await.unwrap(),
            blob(i, 200),
            "packet {i}"
        );
    }
    let down = blob(9, 90_000);
    conn.send(down.clone(), Reliability::ReliableOrdered)
        .unwrap();
    assert_eq!(within(60, client.recv()).await.unwrap(), &down[..]);

    // server disconnects; the third-party client observes the end of the connection
    conn.close().await;
    let r = within(30, async {
        loop {
            match client.recv().await {
                Ok(_) => continue,
                Err(e) => break e,
            }
        }
    })
    .await;
    let _ = r; // any error means the connection ended
}

use std::time::{Duration, Instant};

use bytes::Bytes;

use super::*;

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
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
}

struct Net {
    now: Instant,
    rng: Rng,
    loss: f64,
    dup: f64,
    /// Extra random one-way delay in ms (creates reordering).
    jitter_ms: u64,
    to_server: Vec<(Instant, Vec<u8>)>,
    to_client: Vec<(Instant, Vec<u8>)>,
    client: Core,
    server: Core,
}

fn addr(p: u16) -> SocketAddr {
    format!("127.0.0.1:{p}").parse().unwrap()
}

fn cfg(role: Role, mtu: u16) -> CoreConfig {
    CoreConfig {
        role,
        peer: addr(1000),
        mtu,
        guid: -1,
        idle_timeout: DEFAULT_IDLE_TIMEOUT,
        handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
    }
}

impl Net {
    fn new(seed: u64, loss: f64, dup: f64, jitter_ms: u64, mtu: u16) -> Self {
        let now = Instant::now();
        Net {
            now,
            rng: Rng(seed),
            loss,
            dup,
            jitter_ms,
            to_server: vec![],
            to_client: vec![],
            client: Core::new(cfg(Role::Client, mtu), now),
            server: Core::new(cfg(Role::Server, mtu), now),
        }
    }

    fn step(&mut self) {
        self.now += Duration::from_millis(5);
        let now = self.now;
        for (dir, src) in [(true, 0), (false, 1)] {
            let core = if src == 0 {
                &mut self.client
            } else {
                &mut self.server
            };
            let outs: Vec<Vec<u8>> = core.out.drain(..).collect();
            for d in outs {
                if self.rng.chance(self.loss) {
                    continue;
                }
                let copies = if self.rng.chance(self.dup) { 2 } else { 1 };
                for _ in 0..copies {
                    let delay = Duration::from_millis(5 + self.rng.range(0, self.jitter_ms));
                    let q = if dir {
                        &mut self.to_server
                    } else {
                        &mut self.to_client
                    };
                    q.push((now + delay, d.clone()));
                }
            }
        }
        for (dir, queue) in [(true, &mut self.to_server), (false, &mut self.to_client)] {
            let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(queue)
                .into_iter()
                .partition(|(t, _)| *t <= now);
            *queue = rest;
            let core = if dir {
                &mut self.server
            } else {
                &mut self.client
            };
            for (_, d) in due {
                core.handle_datagram(now, &d);
            }
            core.flush_acks();
        }
        self.client.poll(now);
        self.server.poll(now);
    }

    fn run_until(&mut self, max_steps: usize, mut done: impl FnMut(&mut Net) -> bool) {
        for _ in 0..max_steps {
            if done(self) {
                return;
            }
            self.step();
        }
        panic!(
            "condition not reached after {max_steps} steps; client {:?}/{:?} unacked {} pend {}, server {:?}/{:?} unacked {} pend {}",
            self.client.state,
            self.client.closed,
            self.client.unacked_datagrams(),
            self.client.pending_bytes(),
            self.server.state,
            self.server.closed,
            self.server.unacked_datagrams(),
            self.server.pending_bytes(),
        );
    }

    fn connect(&mut self) {
        self.client.start_client(self.now);
        self.run_until(2000, |n| {
            n.client.state == State::Connected && n.server.state == State::Connected
        });
    }
}

fn payload(i: usize, len: usize) -> Bytes {
    let mut v = vec![0xfe; len.max(5)];
    v[1..5].copy_from_slice(&(i as u32).to_be_bytes());
    for (j, b) in v.iter_mut().enumerate().skip(5) {
        *b = (i + j) as u8;
    }
    Bytes::from(v)
}

#[test]
fn handshake_and_small_packets() {
    let mut n = Net::new(1, 0.0, 0.0, 0, 1400);
    n.connect();
    n.client
        .queue_send(payload(1, 10), Reliability::ReliableOrdered, 0)
        .unwrap();
    n.server
        .queue_send(payload(2, 20), Reliability::ReliableOrdered, 0)
        .unwrap();
    n.run_until(200, |n| {
        !n.client.delivered.is_empty() && !n.server.delivered.is_empty()
    });
    assert_eq!(n.server.delivered.pop_front().unwrap(), payload(1, 10));
    assert_eq!(n.client.delivered.pop_front().unwrap(), payload(2, 20));
}

#[test]
fn app_packets_before_connected_are_not_delivered() {
    let mut n = Net::new(1, 0.0, 0.0, 0, 1400);
    // Server in Handshaking: an app packet must be dropped.
    let mut c = Core::new(cfg(Role::Client, 1400), n.now);
    c.queue_send(payload(1, 10), Reliability::ReliableOrdered, 0)
        .unwrap();
    c.flush(n.now);
    while let Some(d) = c.out.pop_front() {
        n.server.handle_datagram(n.now, &d);
    }
    assert!(n.server.delivered.is_empty());
}

#[test]
fn large_packet_split_both_ways() {
    for mtu in [1492, 1200, 576, 400] {
        let mut n = Net::new(2, 0.0, 0.0, 3, mtu);
        n.connect();
        let max = max_packet_len(mtu).min(300_000);
        let big = payload(7, max);
        n.client
            .queue_send(big.clone(), Reliability::ReliableOrdered, 0)
            .unwrap();
        n.server
            .queue_send(big.clone(), Reliability::ReliableOrdered, 0)
            .unwrap();
        n.run_until(20_000, |n| {
            !n.client.delivered.is_empty() && !n.server.delivered.is_empty()
        });
        assert_eq!(n.server.delivered.pop_front().unwrap(), big, "mtu {mtu}");
        assert_eq!(n.client.delivered.pop_front().unwrap(), big);
    }
}

#[test]
fn too_large_rejected() {
    let mut n = Net::new(1, 0.0, 0.0, 0, 1400);
    let too = Bytes::from(vec![1u8; max_packet_len(1400) + 1]);
    assert_eq!(
        n.client.queue_send(too, Reliability::Reliable, 0),
        Err(SendError::TooLarge)
    );
    assert_eq!(
        n.client.queue_send(Bytes::new(), Reliability::Reliable, 0),
        Err(SendError::TooLarge)
    );
    assert_eq!(
        n.client
            .queue_send(payload(1, 4), Reliability::Reliable, 32),
        Err(SendError::InvalidChannel)
    );
}

fn lossy_ordered_run(seed: u64, loss: f64, dup: f64, jitter: u64) {
    let mut n = Net::new(seed, loss, dup, jitter, 1200);
    n.connect();
    let count = 300;
    let mut rng = Rng(seed ^ 0xabcdef);
    let mut sizes = Vec::new();
    for i in 0..count {
        // mostly small, some large enough to split
        let len = if rng.chance(0.1) {
            rng.range(2000, 20_000)
        } else {
            rng.range(5, 300)
        } as usize;
        sizes.push(len);
        let (a, b) = if i % 2 == 0 {
            (&mut n.client, 0)
        } else {
            (&mut n.server, 1)
        };
        let _ = b;
        a.queue_send(payload(i, len), Reliability::ReliableOrdered, 0)
            .unwrap();
    }
    let mut got_server = Vec::new();
    let mut got_client = Vec::new();
    n.run_until(200_000, |n| {
        got_server.extend(n.server.delivered.drain(..));
        got_client.extend(n.client.delivered.drain(..));
        got_server.len() + got_client.len() == count
    });
    // client sent even indices, server received them in order; and vice versa.
    for (k, p) in got_server.iter().enumerate() {
        let i = 2 * k;
        assert_eq!(*p, payload(i, sizes[i]), "server packet {k}");
    }
    for (k, p) in got_client.iter().enumerate() {
        let i = 2 * k + 1;
        assert_eq!(*p, payload(i, sizes[i]), "client packet {k}");
    }
    assert!(n.client.unacked_datagrams() <= SEND_WINDOW_DATAGRAMS);
}

#[test]
fn ordered_delivery_under_loss() {
    lossy_ordered_run(11, 0.15, 0.0, 0);
}

#[test]
fn ordered_delivery_under_reorder() {
    lossy_ordered_run(12, 0.0, 0.0, 60);
}

#[test]
fn ordered_delivery_under_duplication() {
    lossy_ordered_run(13, 0.0, 0.3, 10);
}

#[test]
fn ordered_delivery_under_everything() {
    for seed in 20..26 {
        lossy_ordered_run(seed, 0.2, 0.2, 80);
    }
}

#[test]
fn unreliable_is_delivered_and_sequenced_drops_stale() {
    let mut n = Net::new(3, 0.0, 0.0, 0, 1400);
    n.connect();
    n.client
        .queue_send(payload(1, 8), Reliability::Unreliable, 0)
        .unwrap();
    n.run_until(100, |n| !n.server.delivered.is_empty());
    assert_eq!(n.server.delivered.pop_front().unwrap(), payload(1, 8));

    // Hand-deliver sequenced frames out of order: seq 1 first, then the older seq 0.
    let mut c = Core::new(cfg(Role::Client, 1400), n.now);
    c.state = State::Connected;
    c.queue_send(payload(10, 8), Reliability::UnreliableSequenced, 0)
        .unwrap();
    c.queue_send(payload(11, 8), Reliability::UnreliableSequenced, 0)
        .unwrap();
    c.flush(n.now);
    let d = c.out.pop_front().unwrap();
    // Both frames are in one datagram; split them into two datagrams, newest first.
    let (f0, n0) = decode_frame(&d[4..]).unwrap();
    let (f1, _) = decode_frame(&d[4 + n0..]).unwrap();
    for (seq, f) in [(0u32, f1), (1, f0)] {
        let mut dg = vec![0x84];
        wire::write_u24(&mut dg, seq);
        f.encode(&mut dg);
        n.server.handle_datagram(n.now, &dg);
    }
    assert_eq!(n.server.delivered.len(), 1);
    assert_eq!(n.server.delivered[0], payload(11, 8));
}

#[test]
fn multiple_channels_are_independent() {
    let mut n = Net::new(4, 0.0, 0.0, 0, 1400);
    n.connect();
    n.client
        .queue_send(payload(1, 8), Reliability::ReliableOrdered, 0)
        .unwrap();
    n.client
        .queue_send(payload(2, 8), Reliability::ReliableOrdered, 5)
        .unwrap();
    n.client
        .queue_send(payload(3, 8), Reliability::ReliableOrdered, 0)
        .unwrap();
    n.run_until(100, |n| n.server.delivered.len() == 3);
    let got: Vec<_> = n.server.delivered.drain(..).collect();
    assert_eq!(got, vec![payload(1, 8), payload(2, 8), payload(3, 8)]);
}

#[test]
fn graceful_close_notifies_peer() {
    let mut n = Net::new(5, 0.0, 0.0, 0, 1400);
    n.connect();
    n.client
        .queue_send(payload(1, 8), Reliability::ReliableOrdered, 0)
        .unwrap();
    n.client.begin_close(n.now);
    assert_eq!(
        n.client
            .queue_send(payload(2, 8), Reliability::ReliableOrdered, 0),
        Err(SendError::Closed)
    );
    n.run_until(500, |n| {
        n.server.closed.is_some() && n.client.closed.is_some()
    });
    assert_eq!(n.server.closed, Some(CloseReason::PeerDisconnected));
    assert_eq!(n.client.closed, Some(CloseReason::Local));
    // data sent before the disconnect still arrived
    assert_eq!(n.server.delivered.pop_front(), Some(payload(1, 8)));
}

#[test]
fn silent_peer_times_out() {
    let mut n = Net::new(6, 0.0, 0.0, 0, 1400);
    n.connect();
    // Drop everything from now on.
    n.loss = 1.0;
    n.run_until(5000, |n| n.server.closed.is_some());
    assert_eq!(n.server.closed, Some(CloseReason::TimedOut));
}

#[test]
fn handshake_timeout() {
    let now = Instant::now();
    let mut s = Core::new(cfg(Role::Server, 1400), now);
    s.poll(now + DEFAULT_HANDSHAKE_TIMEOUT - Duration::from_millis(1));
    assert_eq!(s.closed, None);
    // activity keeps idle timeout away but not the handshake timeout
    s.handle_datagram(now + DEFAULT_HANDSHAKE_TIMEOUT, &[0xc0, 0, 0]);
    s.poll(now + DEFAULT_HANDSHAKE_TIMEOUT);
    assert_eq!(s.closed, Some(CloseReason::HandshakeTimedOut));
}

#[test]
fn send_window_bounds_inflight() {
    let mut n = Net::new(7, 0.0, 0.0, 0, 1492);
    n.connect();
    for i in 0..200 {
        n.client
            .queue_send(payload(i, 1400), Reliability::ReliableOrdered, 0)
            .unwrap();
    }
    n.client.flush(n.now);
    assert!(n.client.unacked_datagrams() <= SEND_WINDOW_DATAGRAMS);
    assert!(n.client.out.len() <= SEND_WINDOW_DATAGRAMS);
    n.run_until(5000, |n| n.server.delivered.len() == 200);
}

#[test]
fn hostile_datagrams_never_panic_and_state_stays_bounded() {
    let mut rng = Rng(0x5eed);
    let now = Instant::now();
    let mut s = Core::new(cfg(Role::Server, 1400), now);
    s.state = State::Connected;
    for i in 0..30_000u32 {
        let len = rng.range(0, 120) as usize;
        let mut d: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        if !d.is_empty() {
            d[0] = [0x84, 0xc0, 0xa0, 0x80, 0x00, 0xff][(rng.next() % 6) as usize];
        }
        s.handle_datagram(now + Duration::from_millis(u64::from(i)), &d);
        if s.closed.is_some() {
            // violations legitimately close the session; start over
            s = Core::new(cfg(Role::Server, 1400), now);
            s.state = State::Connected;
        }
        s.out.clear();
        s.delivered.clear();
    }
    assert!(s.splits.buffered_bytes() <= MAX_SPLIT_BYTES);
    assert!(s.ack_queue.len() <= MAX_PENDING_ACKS);
}

#[test]
fn hostile_split_flood_closes_session() {
    let now = Instant::now();
    let mut s = Core::new(cfg(Role::Server, 1400), now);
    s.state = State::Connected;
    // 17 distinct split ids with only the first fragment: the 17th exceeds the concurrency cap.
    for id in 0..=MAX_CONCURRENT_SPLITS as u16 {
        let f = Frame {
            reliability: Reliability::Unreliable,
            message_index: 0,
            sequence_index: 0,
            order_index: 0,
            channel: 0,
            split: Some(Split {
                count: 512,
                id,
                index: 0,
            }),
            payload: Bytes::from_static(&[1; 100]),
        };
        let mut dg = vec![0x84];
        wire::write_u24(&mut dg, u32::from(id));
        f.encode(&mut dg);
        s.handle_datagram(now, &dg);
    }
    assert_eq!(s.closed, Some(CloseReason::ProtocolViolation));
}

#[test]
fn hostile_far_ordered_index_closes_session() {
    let now = Instant::now();
    let mut s = Core::new(cfg(Role::Server, 1400), now);
    s.state = State::Connected;
    let f = Frame {
        reliability: Reliability::ReliableOrdered,
        message_index: 0,
        sequence_index: 0,
        order_index: 100_000,
        channel: 0,
        split: None,
        payload: Bytes::from_static(&[1; 10]),
    };
    let mut dg = vec![0x84, 0, 0, 0];
    f.encode(&mut dg);
    s.handle_datagram(now, &dg);
    assert_eq!(s.closed, Some(CloseReason::ProtocolViolation));
}

#[test]
fn ack_flood_is_bounded() {
    let now = Instant::now();
    let mut s = Core::new(cfg(Role::Server, 1400), now);
    // a full-range ACK is rejected outright
    s.handle_datagram(now, &[0xc0, 0, 1, 0, 0, 0, 0, 0xff, 0xff, 0xff]);
    assert!(s.closed.is_none());
}

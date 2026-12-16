//! The sans-io RakNet session state machine: framing, reliability, ordering, splitting,
//! ACK/NACK, retransmission and the connection handshake. It never touches a socket or a
//! clock; callers feed it datagrams and `Instant`s and drain `out` / `delivered`. This keeps the
//! reliability layer unit-testable with a simulated lossy link (see the tests below).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use bytes::Bytes;

use crate::ack::{self, ACK_HEADER, NACK_HEADER};
use crate::error::{CloseReason, SendError};
use crate::frame::{Frame, Reliability, Split, decode_frame, header_len};
use crate::limits::*;
use crate::split::SplitAssembler;
use crate::window::{IndexWindow, Insert, OrderChannel};
use crate::wire::{self, MASK24, id};

const DATAGRAM_FLAGS: u8 = 0x84; // valid + "needs B and AS" (as sent by go-raknet)
const DATAGRAM_HEADER_LEN: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Server,
    Client,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Server: waiting for CONNECTION_REQUEST. Client: waiting for CONNECTION_REQUEST_ACCEPTED.
    Handshaking,
    /// Server only: CONNECTION_REQUEST_ACCEPTED sent, waiting for NEW_INCOMING_CONNECTION.
    AwaitNewIncoming,
    Connected,
}

#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub role: Role,
    pub peer: SocketAddr,
    pub mtu: u16,
    pub guid: i64,
    pub idle_timeout: Duration,
    pub handshake_timeout: Duration,
}

/// Largest application packet `queue_send` accepts for a given MTU, whatever its reliability.
pub fn max_packet_len(mtu: u16) -> usize {
    let per = usize::from(mtu)
        - usize::from(IP_UDP_OVERHEAD)
        - DATAGRAM_HEADER_LEN
        - header_len(Reliability::ReliableSequenced, true);
    per * MAX_SPLIT_COUNT as usize
}

struct Queued {
    frame: Frame,
    attempts: u8,
}

/// Sender-side bookkeeping of one split packet, used to cap how many are in progress at once
/// so a well-behaved receiver never hits its reassembly limits.
struct SplitOut {
    /// Fragments not yet acknowledged (reliable) or not yet sent (unreliable).
    remaining: u32,
    bytes: usize,
    started: bool,
}

struct Sent {
    frames: Vec<Queued>,
    sent_at: Instant,
}

#[derive(Default)]
struct Rtt {
    srtt: Option<Duration>,
    var: Duration,
}

impl Rtt {
    fn sample(&mut self, r: Duration) {
        match self.srtt {
            None => {
                self.srtt = Some(r);
                self.var = r / 2;
            }
            Some(s) => {
                let err = s.abs_diff(r);
                self.var = self.var * 3 / 4 + err / 4;
                self.srtt = Some(s * 7 / 8 + r / 8);
            }
        }
    }

    fn rto(&self) -> Duration {
        match self.srtt {
            None => INITIAL_RTO,
            Some(s) => (s + (self.var * 4).max(TICK)).clamp(MIN_RTO, MAX_RTO),
        }
    }
}

pub struct Core {
    cfg: CoreConfig,
    dgram_max: usize,
    created: Instant,
    pub state: State,
    pub closed: Option<CloseReason>,
    closing_since: Option<Instant>,
    last_recv: Instant,
    last_ping: Instant,

    // ---- send side
    next_seq: u32,
    next_msg: u32,
    next_split: u16,
    order_write: [u32; ORDER_CHANNELS],
    seq_write: [u32; ORDER_CHANNELS],
    pending: VecDeque<Queued>,
    pending_bytes: usize,
    inflight: BTreeMap<u32, Sent>,
    inflight_frames: usize,
    split_out: HashMap<u16, SplitOut>,
    started_splits: usize,
    started_split_bytes: usize,
    rtt: Rtt,

    // ---- receive side
    seq_win: IndexWindow,
    ack_queue: Vec<u32>,
    gap_since: Option<Instant>,
    msg_win: IndexWindow,
    channels: Vec<OrderChannel>,
    splits: SplitAssembler,

    // ---- outputs
    /// Datagrams ready to be written to the socket.
    pub out: VecDeque<Vec<u8>>,
    /// Complete application packets in delivery order.
    pub delivered: VecDeque<Bytes>,
}

impl Core {
    pub fn new(cfg: CoreConfig, now: Instant) -> Self {
        let dgram_max = usize::from(cfg.mtu) - usize::from(IP_UDP_OVERHEAD);
        Self {
            cfg,
            dgram_max,
            created: now,
            state: State::Handshaking,
            closed: None,
            closing_since: None,
            last_recv: now,
            last_ping: now,
            next_seq: 0,
            next_msg: 0,
            next_split: 0,
            order_write: [0; ORDER_CHANNELS],
            seq_write: [0; ORDER_CHANNELS],
            pending: VecDeque::new(),
            pending_bytes: 0,
            inflight: BTreeMap::new(),
            inflight_frames: 0,
            split_out: HashMap::new(),
            started_splits: 0,
            started_split_bytes: 0,
            rtt: Rtt::default(),
            seq_win: IndexWindow::new(DATAGRAM_WINDOW),
            ack_queue: Vec::new(),
            gap_since: None,
            msg_win: IndexWindow::new(RELIABLE_WINDOW),
            channels: (0..ORDER_CHANNELS)
                .map(|_| OrderChannel::default())
                .collect(),
            splits: SplitAssembler::default(),
            out: VecDeque::new(),
            delivered: VecDeque::new(),
        }
    }

    pub fn is_closing(&self) -> bool {
        self.closing_since.is_some() || self.closed.is_some()
    }

    /// Bytes of frames waiting for window space.
    pub fn pending_bytes(&self) -> usize {
        self.pending_bytes
    }

    #[cfg(test)]
    pub fn unacked_datagrams(&self) -> usize {
        self.inflight.len()
    }

    fn millis(&self, now: Instant) -> i64 {
        now.duration_since(self.created).as_millis() as i64
    }

    fn close_with(&mut self, r: CloseReason) {
        if self.closed.is_none() {
            self.closed = Some(r);
        }
    }

    // ------------------------------------------------------------------ sending

    /// Client role: starts the connection handshake.
    pub fn start_client(&mut self, now: Instant) {
        let mut p = vec![id::CONNECTION_REQUEST];
        p.extend_from_slice(&self.cfg.guid.to_be_bytes());
        p.extend_from_slice(&self.millis(now).to_be_bytes());
        p.push(0);
        self.send_internal(Bytes::from(p), Reliability::ReliableOrdered);
        self.flush(now);
    }

    /// Queues an application packet. The caller has already checked `max_packet_len`.
    pub fn queue_send(
        &mut self,
        payload: Bytes,
        rel: Reliability,
        channel: u8,
    ) -> Result<(), SendError> {
        if self.is_closing() {
            return Err(SendError::Closed);
        }
        if usize::from(channel) >= ORDER_CHANNELS {
            return Err(SendError::InvalidChannel);
        }
        if payload.is_empty() || payload.len() > max_packet_len(self.cfg.mtu) {
            return Err(SendError::TooLarge);
        }
        self.enqueue(payload, rel, channel);
        Ok(())
    }

    fn send_internal(&mut self, payload: Bytes, rel: Reliability) {
        self.enqueue(payload, rel, 0);
    }

    fn max_content(&self, rel: Reliability, split: bool) -> usize {
        self.dgram_max - DATAGRAM_HEADER_LEN - header_len(rel, split)
    }

    fn enqueue(&mut self, payload: Bytes, rel: Reliability, channel: u8) {
        let ch = usize::from(channel);
        let (order_index, sequence_index) = if rel.has_order() {
            let o = self.order_write[ch];
            if rel.is_sequenced() {
                let s = self.seq_write[ch];
                self.seq_write[ch] = (s + 1) & MASK24;
                (o, s)
            } else {
                self.order_write[ch] = (o + 1) & MASK24;
                self.seq_write[ch] = 0;
                (o, 0)
            }
        } else {
            (0, 0)
        };
        let single = self.max_content(rel, false);
        let chunks: Vec<(Option<Split>, Bytes)> = if payload.len() <= single {
            vec![(None, payload)]
        } else {
            let frag = self.max_content(rel, true);
            let count = payload.len().div_ceil(frag) as u32;
            let id = self.next_split;
            self.next_split = self.next_split.wrapping_add(1);
            self.split_out.insert(
                id,
                SplitOut {
                    remaining: count,
                    bytes: payload.len(),
                    started: false,
                },
            );
            (0..count)
                .map(|i| {
                    let lo = i as usize * frag;
                    let hi = (lo + frag).min(payload.len());
                    (
                        Some(Split {
                            count,
                            id,
                            index: i,
                        }),
                        payload.slice(lo..hi),
                    )
                })
                .collect()
        };
        for (split, part) in chunks {
            let message_index = if rel.is_reliable() {
                let m = self.next_msg;
                self.next_msg = (m + 1) & MASK24;
                m
            } else {
                0
            };
            self.pending_bytes += part.len();
            self.pending.push_back(Queued {
                frame: Frame {
                    reliability: rel,
                    message_index,
                    sequence_index,
                    order_index,
                    channel,
                    split,
                    payload: part,
                },
                attempts: 0,
            });
        }
    }

    /// Packs pending frames into datagrams while the congestion window allows.
    pub fn flush(&mut self, now: Instant) {
        while !self.pending.is_empty()
            && self.inflight.len() < SEND_WINDOW_DATAGRAMS
            && self.inflight_frames < MAX_INFLIGHT_FRAMES
        {
            let seq = self.next_seq;
            let mut buf = Vec::with_capacity(self.dgram_max);
            buf.push(DATAGRAM_FLAGS);
            wire::write_u24(&mut buf, seq);
            let mut reliable = Vec::new();
            while let Some(q) = self.pending.front() {
                if buf.len() + q.frame.encoded_len() > self.dgram_max {
                    break;
                }
                if !self.may_send_split(q) {
                    break;
                }
                let q = self.pending.pop_front().expect("front exists");
                self.on_packed(&q);
                self.pending_bytes -= q.frame.payload.len();
                q.frame.encode(&mut buf);
                if q.frame.reliability.is_reliable() {
                    reliable.push(q);
                }
            }
            if buf.len() == DATAGRAM_HEADER_LEN {
                if self
                    .pending
                    .front()
                    .is_some_and(|q| !self.may_send_split(q))
                {
                    break; // waiting for earlier split packets to finish
                }
                // A frame that cannot fit even an empty datagram can never be sent.
                if let Some(q) = self.pending.pop_front() {
                    self.pending_bytes -= q.frame.payload.len();
                }
                continue;
            }
            self.next_seq = (seq + 1) & MASK24;
            if !reliable.is_empty() {
                self.inflight_frames += reliable.len();
                self.inflight.insert(
                    seq,
                    Sent {
                        frames: reliable,
                        sent_at: now,
                    },
                );
            }
            self.out.push_back(buf);
        }
    }

    fn may_send_split(&self, q: &Queued) -> bool {
        let Some(sp) = q.frame.split else { return true };
        match self.split_out.get(&sp.id) {
            Some(o) if !o.started => {
                self.started_splits == 0
                    || (self.started_splits < MAX_SENDER_SPLITS
                        && self.started_split_bytes + o.bytes <= MAX_SPLIT_BYTES)
            }
            _ => true,
        }
    }

    /// Called when a frame is packed into a datagram.
    fn on_packed(&mut self, q: &Queued) {
        let Some(sp) = q.frame.split else { return };
        let Some(o) = self.split_out.get_mut(&sp.id) else {
            return;
        };
        if !o.started {
            o.started = true;
            self.started_splits += 1;
            self.started_split_bytes += o.bytes;
        }
        if !q.frame.reliability.is_reliable() {
            self.split_fragment_done(sp.id);
        }
    }

    fn split_fragment_done(&mut self, id: u16) {
        let Some(o) = self.split_out.get_mut(&id) else {
            return;
        };
        o.remaining = o.remaining.saturating_sub(1);
        if o.remaining == 0 {
            let o = self.split_out.remove(&id).expect("present");
            if o.started {
                self.started_splits -= 1;
                self.started_split_bytes -= o.bytes;
            }
        }
    }

    /// Sends the pending acknowledgements.
    pub fn flush_acks(&mut self) {
        if self.ack_queue.is_empty() {
            return;
        }
        let q = std::mem::take(&mut self.ack_queue);
        self.out.extend(ack::encode(ACK_HEADER, &q, self.dgram_max));
    }

    /// Starts a graceful close: a disconnect notification goes out after everything queued so
    /// far; the session finishes once it is acknowledged or `CLOSE_FLUSH_TIMEOUT` passes.
    pub fn begin_close(&mut self, now: Instant) {
        if self.is_closing() {
            return;
        }
        self.send_internal(
            Bytes::from_static(&[id::DISCONNECT_NOTIFICATION]),
            Reliability::ReliableOrdered,
        );
        self.closing_since = Some(now);
        self.flush(now);
    }

    // ---------------------------------------------------------------- periodic

    pub fn poll(&mut self, now: Instant) {
        if self.closed.is_some() {
            return;
        }
        if let Some(since) = self.closing_since {
            if (self.pending.is_empty() && self.inflight.is_empty())
                || now.duration_since(since) >= CLOSE_FLUSH_TIMEOUT
            {
                self.close_with(CloseReason::Local);
                return;
            }
        } else if self.state != State::Connected
            && now.duration_since(self.created) >= self.cfg.handshake_timeout
        {
            self.close_with(CloseReason::HandshakeTimedOut);
            return;
        }
        if now.duration_since(self.last_recv) >= self.cfg.idle_timeout {
            self.close_with(CloseReason::TimedOut);
            return;
        }

        self.resend_expired(now);
        self.maybe_nack(now);
        self.splits.expire(now);
        if self.state == State::Connected
            && self.closing_since.is_none()
            && now.duration_since(self.last_ping) >= PING_INTERVAL
        {
            self.last_ping = now;
            self.send_ping(now);
        }
        self.flush_acks();
        self.flush(now);
    }

    fn send_ping(&mut self, now: Instant) {
        let mut p = vec![id::CONNECTED_PING];
        p.extend_from_slice(&self.millis(now).to_be_bytes());
        self.send_internal(Bytes::from(p), Reliability::Unreliable);
    }

    fn resend_expired(&mut self, now: Instant) {
        let rto = self.rtt.rto();
        let expired: Vec<u32> = self
            .inflight
            .iter()
            .filter(|(_, s)| {
                let attempts = s.frames.iter().map(|q| q.attempts).max().unwrap_or(0);
                let timeout = (rto * (1u32 << attempts.min(5))).min(MAX_RTO);
                now.duration_since(s.sent_at) >= timeout
            })
            .map(|(&seq, _)| seq)
            .collect();
        // Re-queue in reverse so the oldest datagram ends up first.
        for seq in expired.into_iter().rev() {
            self.requeue(seq);
        }
    }

    /// Moves the frames of an unacknowledged datagram back to the front of the send queue.
    fn requeue(&mut self, seq: u32) {
        let Some(sent) = self.inflight.remove(&seq) else {
            return;
        };
        self.inflight_frames -= sent.frames.len();
        for mut q in sent.frames.into_iter().rev() {
            q.attempts = q.attempts.saturating_add(1);
            if q.attempts > MAX_RESEND_ATTEMPTS {
                self.close_with(CloseReason::Unreachable);
                return;
            }
            self.pending_bytes += q.frame.payload.len();
            self.pending.push_front(q);
        }
    }

    fn maybe_nack(&mut self, now: Instant) {
        if !self.seq_win.has_gap() {
            self.gap_since = None;
            return;
        }
        let since = *self.gap_since.get_or_insert(now);
        if now.duration_since(since) >= NACK_DELAY {
            let missing = self.seq_win.missing();
            self.out
                .extend(ack::encode(NACK_HEADER, &missing, self.dgram_max));
            self.seq_win.give_up_gaps();
            self.gap_since = None;
        }
    }

    // --------------------------------------------------------------- receiving

    /// Processes one UDP datagram from the peer. Malformed input is dropped; resource-limit
    /// violations close the session.
    pub fn handle_datagram(&mut self, now: Instant, b: &[u8]) {
        if self.closed.is_some() {
            return;
        }
        let Some(&flags) = b.first() else { return };
        if flags & 0x80 == 0 {
            return; // not a connected-mode datagram
        }
        self.last_recv = now;
        if flags & 0x40 != 0 {
            self.handle_ack(now, &b[1..]);
        } else if flags & 0x20 != 0 {
            self.handle_nack(&b[1..]);
        } else {
            self.handle_data(now, b);
        }
    }

    fn handle_ack(&mut self, now: Instant, b: &[u8]) {
        let Ok(ranges) = ack::decode(b) else { return };
        for (first, last) in ranges {
            for seq in first..=last {
                if let Some(sent) = self.inflight.remove(&seq) {
                    self.inflight_frames -= sent.frames.len();
                    for q in &sent.frames {
                        if let Some(sp) = q.frame.split {
                            self.split_fragment_done(sp.id);
                        }
                    }
                    if sent.frames.iter().all(|q| q.attempts == 0) {
                        self.rtt.sample(now.duration_since(sent.sent_at));
                    }
                }
            }
        }
    }

    fn handle_nack(&mut self, b: &[u8]) {
        let Ok(ranges) = ack::decode(b) else { return };
        for (first, last) in ranges.into_iter().rev() {
            for seq in (first..=last).rev() {
                self.requeue(seq);
            }
        }
    }

    fn handle_data(&mut self, now: Instant, b: &[u8]) {
        if b.len() < DATAGRAM_HEADER_LEN {
            return;
        }
        let seq = wire::read_u24(&b[1..]);
        match self.seq_win.insert(seq) {
            Insert::TooFar => return,
            Insert::Duplicate => {
                self.queue_ack(seq);
                return;
            }
            Insert::New | Insert::Old => self.queue_ack(seq),
        }
        if self.seq_win.has_gap() {
            self.gap_since.get_or_insert(now);
        }
        let mut rest = &b[DATAGRAM_HEADER_LEN..];
        while !rest.is_empty() {
            let Ok((frame, n)) = decode_frame(rest) else {
                break;
            };
            rest = &rest[n..];
            self.handle_frame(now, frame);
            if self.closed.is_some() {
                return;
            }
        }
    }

    fn queue_ack(&mut self, seq: u32) {
        if self.ack_queue.len() < MAX_PENDING_ACKS {
            self.ack_queue.push(seq);
        }
    }

    fn handle_frame(&mut self, now: Instant, mut frame: Frame) {
        if frame.reliability.is_reliable() {
            match self.msg_win.insert(frame.message_index) {
                Insert::New => {}
                Insert::Duplicate | Insert::Old => return,
                Insert::TooFar => return self.close_with(CloseReason::ProtocolViolation),
            }
        }
        if let Some(split) = frame.split {
            let payload = std::mem::take(&mut frame.payload);
            match self.splits.add(now, split, payload) {
                Ok(Some(full)) => frame.payload = full,
                Ok(None) => return,
                Err(_) => return self.close_with(CloseReason::ProtocolViolation),
            }
        }
        let ch = usize::from(frame.channel);
        match frame.reliability {
            Reliability::Unreliable | Reliability::Reliable => {
                self.handle_payload(now, frame.payload)
            }
            Reliability::UnreliableSequenced | Reliability::ReliableSequenced => {
                if self.channels[ch].sequenced(frame.order_index, frame.sequence_index) {
                    self.handle_payload(now, frame.payload);
                }
            }
            Reliability::ReliableOrdered => {
                // The channel's own held bytes are compared against the budget by `ordered`;
                // counting them here as well would halve the allowance.
                let held_elsewhere: usize = self
                    .channels
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != ch)
                    .map(|(_, c)| c.held_bytes())
                    .sum();
                let budget = MAX_ORDER_HELD_BYTES.saturating_sub(held_elsewhere);
                let mut ready = Vec::new();
                let r =
                    self.channels[ch].ordered(frame.order_index, frame.payload, budget, &mut ready);
                for p in ready {
                    self.handle_payload(now, p);
                    if self.closed.is_some() {
                        return;
                    }
                }
                if r.is_err() {
                    self.close_with(CloseReason::ProtocolViolation);
                }
            }
        }
    }

    /// Dispatches a fully reassembled, in-order payload: RakNet control messages are handled
    /// here, everything else is an application packet.
    fn handle_payload(&mut self, now: Instant, p: Bytes) {
        let Some(&kind) = p.first() else { return };
        let body = &p[1..];
        match kind {
            id::CONNECTED_PING => {
                if body.len() >= 8 {
                    let mut pong = vec![id::CONNECTED_PONG];
                    pong.extend_from_slice(&body[..8]);
                    pong.extend_from_slice(&self.millis(now).to_be_bytes());
                    self.send_internal(Bytes::from(pong), Reliability::Unreliable);
                }
            }
            id::CONNECTED_PONG => {}
            id::DETECT_LOST_CONNECTIONS => self.send_ping(now),
            id::DISCONNECT_NOTIFICATION => self.close_with(CloseReason::PeerDisconnected),
            id::CONNECTION_REQUEST if self.cfg.role == Role::Server => {
                if body.len() < 17 {
                    return;
                }
                if self.state == State::Handshaking {
                    self.state = State::AwaitNewIncoming;
                    let request_time = &body[8..16];
                    let mut r = vec![id::CONNECTION_REQUEST_ACCEPTED];
                    wire::put_addr(&mut r, &self.cfg.peer);
                    r.extend_from_slice(&0u16.to_be_bytes());
                    for _ in 0..20 {
                        wire::put_placeholder_addr(&mut r);
                    }
                    r.extend_from_slice(request_time);
                    r.extend_from_slice(&self.millis(now).to_be_bytes());
                    self.send_internal(Bytes::from(r), Reliability::ReliableOrdered);
                }
            }
            id::NEW_INCOMING_CONNECTION if self.cfg.role == Role::Server => {
                if self.state == State::AwaitNewIncoming {
                    self.state = State::Connected;
                }
            }
            id::CONNECTION_REQUEST_ACCEPTED if self.cfg.role == Role::Client => {
                if self.state == State::Handshaking && body.len() >= 2 + 7 + 16 {
                    let pong_time = &body[body.len() - 8..];
                    let mut r = vec![id::NEW_INCOMING_CONNECTION];
                    wire::put_addr(&mut r, &self.cfg.peer);
                    for _ in 0..20 {
                        wire::put_placeholder_addr(&mut r);
                    }
                    r.extend_from_slice(pong_time);
                    r.extend_from_slice(&self.millis(now).to_be_bytes());
                    self.send_internal(Bytes::from(r), Reliability::ReliableOrdered);
                    self.state = State::Connected;
                    self.flush(now);
                }
            }
            // Any other handshake message in the wrong role/state is ignored.
            id::CONNECTION_REQUEST
            | id::CONNECTION_REQUEST_ACCEPTED
            | id::NEW_INCOMING_CONNECTION => {}
            _ => {
                if self.state == State::Connected && self.closing_since.is_none() {
                    self.delivered.push_back(p);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;

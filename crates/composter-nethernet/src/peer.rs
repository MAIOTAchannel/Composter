//! Bounded, UDP-only, one peer per socket. No STUN/TURN service or DNS lookups.
use crate::{
    BindMode, Delivery, SendError,
    frame::{self, MAX_MESSAGE, Reassembly},
    identity::Authenticated,
};
use bytes::Bytes;
use composter_bedrock_protocol::auth::VerifiedIdentity;
use std::sync::Arc;
use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::{Duration, Instant},
};
use str0m::{
    Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig,
    change::SdpOffer,
    channel::{ChannelId, Reliability},
    net::{Protocol, Receive},
};
use tokio::{
    net::UdpSocket,
    sync::{OwnedSemaphorePermit, Semaphore, mpsc},
    time::sleep_until,
};

const RELIABLE: &str = "ReliableDataChannel";
const UNRELIABLE: &str = "UnreliableDataChannel";
const INBOUND_QUEUE: usize = 64;
const OUTBOUND_QUEUE: usize = 256;
const SETUP: Duration = Duration::from_secs(15);

// Bound retained bytes as well as item count, independently for each direction.
struct Queued {
    mode: Delivery,
    data: Bytes,
    _budget: OwnedSemaphorePermit,
}
impl Queued {
    fn new(mode: Delivery, data: Bytes, budget: &Arc<Semaphore>) -> Option<Self> {
        let permit = budget
            .clone()
            .try_acquire_many_owned(data.len().try_into().ok()?)
            .ok()?;
        Some(Self {
            mode,
            data,
            _budget: permit,
        })
    }
}

pub struct Connection {
    peer: SocketAddr,
    identity: Option<VerifiedIdentity>,
    message_limit: usize,
    inbound: mpsc::Receiver<Queued>,
    outbound: mpsc::Sender<Queued>,
    budget: Arc<Semaphore>,
}
impl Connection {
    /// HTTP peer address. Do not treat the client-chosen network ID as a player ID.
    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }
    pub fn identity(&self) -> Option<&VerifiedIdentity> {
        self.identity.as_ref()
    }
    pub fn max_packet_len(&self, mode: Delivery) -> usize {
        frame::limit(mode, self.message_limit)
    }
    pub async fn recv(&mut self) -> Option<(Delivery, Bytes)> {
        let queued = self.inbound.recv().await?;
        Some((queued.mode, queued.data))
    }
    /// Adapt a datagram for the existing Bedrock batch codec. NetherNet does
    /// not carry RakNet's outer game packet marker (go-nethernet Conn.BatchHeader).
    pub async fn recv_batch(&mut self) -> Option<(Delivery, Bytes)> {
        let (mode, data) = self.recv().await?;
        let mut frame = bytes::BytesMut::with_capacity(data.len() + 1);
        frame.extend_from_slice(&[composter_bedrock_protocol::batch::GAME_PACKET_ID]);
        frame.extend_from_slice(&data);
        Some((mode, frame.freeze()))
    }

    /// Send the payload of a complete encoded Bedrock batch on the ordered stream.
    pub fn send_batch(&self, frame: Bytes) -> Result<(), SendError> {
        if frame.first() != Some(&composter_bedrock_protocol::batch::GAME_PACKET_ID) {
            return Err(SendError::InvalidBatch);
        }
        self.send(Delivery::Reliable, frame.slice(1..))
    }

    /// Unreliable packets exceeding the negotiated limit are dropped, never fragmented.
    pub fn send(&self, mode: Delivery, data: Bytes) -> Result<(), SendError> {
        if data.len() > self.max_packet_len(mode) {
            return Err(SendError::TooLarge);
        }
        let item = Queued::new(mode, data, &self.budget).ok_or(SendError::Full)?;
        self.outbound.try_send(item).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => SendError::Full,
            mpsc::error::TrySendError::Closed(_) => SendError::Closed,
        })
    }
}

#[derive(Default)]
struct Channels {
    reliable: Option<ChannelId>,
    unreliable: Option<ChannelId>,
}
impl Channels {
    fn register(
        &mut self,
        rtc: &mut Rtc,
        id: ChannelId,
        label: &str,
        bind_mode: BindMode,
    ) -> Option<()> {
        let channel = rtc.channel(id)?;
        let config = channel.config()?;
        if config.negotiated.is_some() {
            return None;
        }
        let slot = match (label, config.ordered, config.reliability) {
            (RELIABLE, true, Reliability::Reliable) => &mut self.reliable,
            (UNRELIABLE, false, Reliability::MaxRetransmits { retransmits: 0 }) => {
                &mut self.unreliable
            }
            (UNRELIABLE, false, other) if bind_mode == BindMode::Standard => {
                tracing::debug!(?other, "accepting unordered UnreliableDataChannel");
                &mut self.unreliable
            }
            (other_label, ordered, reliability) => {
                tracing::warn!(
                    label = other_label,
                    ordered,
                    ?reliability,
                    "unexpected WebRTC channel parameters"
                );
                return None;
            }
        };
        if slot.replace(id).is_some() {
            return None;
        }
        Some(())
    }
    fn mode(&self, id: ChannelId) -> Option<Delivery> {
        if self.reliable == Some(id) {
            Some(Delivery::Reliable)
        } else if self.unreliable == Some(id) {
            Some(Delivery::Unreliable)
        } else {
            None
        }
    }
}

fn primary_lan_ipv4() -> Option<Ipv4Addr> {
    let sock = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    sock.connect((Ipv4Addr::new(192, 0, 2, 1), 80)).ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

async fn recv_opt(
    sock: &mut Option<(SocketAddr, UdpSocket)>,
    buf: &mut [u8],
) -> std::io::Result<(usize, SocketAddr, SocketAddr)> {
    let (local, s) = sock.as_mut().expect("guarded by sock1.is_some()");
    let (n, source) = s.recv_from(buf).await?;
    Ok((n, source, *local))
}

fn handle_udp_packet(
    rtc: &mut Rtc,
    bind_mode: BindMode,
    n: usize,
    source: SocketAddr,
    destination: SocketAddr,
    buf: &[u8],
) -> Option<()> {
    if bind_mode == BindMode::LoopbackStrict && source.ip() != Ipv4Addr::LOCALHOST {
        return Some(());
    }
    if let Ok(contents) = (&buf[..n]).try_into() {
        rtc.handle_input(Input::Receive(
            Instant::now(),
            Receive {
                proto: Protocol::Udp,
                source,
                destination,
                contents,
            },
        ))
        .ok()?;
    }
    Some(())
}

pub(crate) struct Peer {
    rtc: Rtc,
    sockets: Vec<(SocketAddr, UdpSocket)>,
    auth: Authenticated,
}
impl Peer {
    pub(crate) async fn negotiate(
        auth: Authenticated,
        bind_mode: BindMode,
        tcp_local_ip: IpAddr,
        public_ip: Option<Ipv4Addr>,
    ) -> Option<(Self, String)> {
        let offer = match SdpOffer::from_sdp_string(&auth.sdp) {
            Ok(offer) => offer,
            Err(error) => {
                tracing::warn!(%error, "nethernet SDP offer parse failed");
                return None;
            }
        };
        // Require the backend to have parsed exactly the fingerprints we authenticated.
        let parsed_sdp = offer.to_sdp_string();
        let parsed = crate::identity::fingerprint_digest(&parsed_sdp)?;
        let raw = crate::identity::fingerprint_digest(&auth.sdp)?;
        if !parsed.eq_ignore_ascii_case(raw) {
            tracing::warn!("nethernet SDP fingerprint changed after parse");
            return None;
        }
        let mut bind_ips = Vec::new();
        match bind_mode {
            BindMode::LoopbackStrict => bind_ips.push(Ipv4Addr::LOCALHOST),
            BindMode::Standard => {
                let local_v4 = match tcp_local_ip {
                    IpAddr::V4(ip) => Some(ip),
                    IpAddr::V6(ip) => ip.to_ipv4_mapped(),
                };
                if let Some(ip) = local_v4.filter(|ip| !ip.is_unspecified()) {
                    bind_ips.push(ip);
                    if ip.is_loopback()
                        && let Some(lan) = primary_lan_ipv4()
                        && lan != ip
                    {
                        bind_ips.push(lan);
                    }
                } else {
                    bind_ips.push(Ipv4Addr::LOCALHOST);
                    if let Some(lan) = primary_lan_ipv4() {
                        bind_ips.push(lan);
                    }
                }
            }
        }
        let mut sockets = Vec::with_capacity(bind_ips.len());
        for (idx, ip) in bind_ips.iter().copied().enumerate() {
            match UdpSocket::bind((ip, 0)).await {
                Ok(socket) => {
                    if let Ok(addr) = socket.local_addr() {
                        sockets.push((addr, socket));
                    }
                }
                Err(error) if idx == 0 => {
                    tracing::warn!(%ip, %error, "cannot bind nethernet UDP socket");
                    if bind_mode == BindMode::LoopbackStrict {
                        return None;
                    }
                }
                Err(error) => {
                    tracing::debug!(%ip, %error, "skipping secondary nethernet UDP socket bind");
                }
            }
        }
        if sockets.is_empty() {
            return None;
        }
        let mut rtc = RtcConfig::new()
            .set_sctp_max_message_size(MAX_MESSAGE as u32)
            .set_fingerprint_verification(true)
            .build(Instant::now());
        for (addr, _) in &sockets {
            if let Ok(candidate) = Candidate::host(*addr, "udp") {
                rtc.add_local_candidate(candidate);
            }
        }
        if bind_mode == BindMode::Standard
            && let Some(pub_ip) = public_ip
        {
            let base = sockets
                .iter()
                .map(|(a, _)| *a)
                .find(|a| !a.ip().is_loopback())
                .unwrap_or(sockets[0].0);
            if let Ok(candidate) = Candidate::server_reflexive(
                SocketAddr::new(IpAddr::V4(pub_ip), base.port()),
                base,
                "udp",
            ) {
                rtc.add_local_candidate(candidate);
            }
        }
        let answer = rtc
            .sdp_api()
            .accept_offer(offer)
            .ok()?
            .to_sdp_string()
            .replace("a=ice-options:trickle\r\n", "");
        Some((Self { rtc, sockets, auth }, answer))
    }

    pub(crate) async fn drive(
        self,
        peer: SocketAddr,
        accepted: mpsc::Sender<Connection>,
        bind_mode: BindMode,
    ) -> Option<()> {
        let Self {
            mut rtc,
            sockets,
            auth,
        } = self;
        let mut socks = sockets.into_iter();
        let (local0, sock0) = socks.next()?;
        let mut sock1 = socks.next();
        let (inbound, rx) = mpsc::channel(INBOUND_QUEUE);
        let (tx, mut outbound) = mpsc::channel(OUTBOUND_QUEUE);
        let inbound_budget = Arc::new(Semaphore::new(frame::MAX_PACKET));
        let mut opening = Some(Connection {
            budget: Arc::new(Semaphore::new(frame::MAX_PACKET)),
            peer,
            identity: auth.identity,
            message_limit: auth.message_limit,
            inbound: rx,
            outbound: tx,
        });
        let deadline = Instant::now() + SETUP;
        let mut channels = Channels::default();
        let mut fragments = Reassembly::default();
        let mut pending: VecDeque<Bytes> = VecDeque::new();
        let mut mode = Delivery::Reliable;
        let mut buf0 = vec![0u8; 65536];
        let mut buf1 = if sock1.is_some() {
            vec![0u8; 65536]
        } else {
            Vec::new()
        };
        let mut connected = false;
        while rtc.is_alive() {
            if opening.is_some() && Instant::now() >= deadline {
                tracing::warn!(%peer, "nethernet WebRTC setup timed out");
                return None;
            }
            let wake = match rtc.poll_output().ok()? {
                Output::Transmit(tx) => {
                    if tx.proto != Protocol::Udp {
                        if bind_mode == BindMode::LoopbackStrict {
                            return None;
                        }
                        continue;
                    }
                    if bind_mode == BindMode::LoopbackStrict {
                        if tx.destination.ip() != Ipv4Addr::LOCALHOST {
                            return None;
                        }
                        sock0.send_to(&tx.contents, tx.destination).await.ok()?;
                    } else {
                        let socket = match &sock1 {
                            Some((local1, s1)) if *local1 == tx.source => s1,
                            _ => &sock0,
                        };
                        if let Err(error) = socket.send_to(&tx.contents, tx.destination).await {
                            tracing::debug!(
                                %peer,
                                dest = %tx.destination,
                                %error,
                                "nethernet UDP send failed"
                            );
                        }
                    }
                    continue;
                }
                Output::Event(event) => {
                    match event {
                        Event::Connected => connected = true,
                        Event::ChannelOpen(id, label) => {
                            if channels.register(&mut rtc, id, &label, bind_mode).is_none() {
                                tracing::warn!(%peer, %label, "nethernet rejected unexpected channel");
                                return None;
                            }
                        }
                        Event::ChannelClose(_)
                        | Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                            return None;
                        }
                        Event::ChannelData(msg) => {
                            if !msg.binary {
                                return None;
                            }
                            let mode = channels.mode(msg.id)?;
                            let Ok(packet) = fragments.push(mode, &msg.data) else {
                                tracing::warn!(%peer, "nethernet fragment reassembly failed");
                                return None;
                            };
                            if let Some(packet) = packet {
                                inbound
                                    .try_send(Queued::new(mode, packet, &inbound_budget)?)
                                    .ok()?;
                            }
                        }
                        _ => {}
                    }
                    if connected
                        && channels.reliable.is_some()
                        && channels.unreliable.is_some()
                        && let Some(conn) = opening.take()
                    {
                        accepted.try_send(conn).ok()?;
                    }
                    continue;
                }
                Output::Timeout(until) => until,
            };
            // str0m requires us to drain Output between mutations. Never remove a
            // reliable fragment until the SCTP send buffer has accepted its bytes.
            if let Some(bytes) = pending.front() {
                let id = match mode {
                    Delivery::Reliable => channels.reliable?,
                    Delivery::Unreliable => channels.unreliable?,
                };
                if rtc.channel(id)?.write(true, bytes).ok()? {
                    pending.pop_front();
                    continue;
                }
            }
            tokio::select! {
                _ = sleep_until(deadline.into()), if opening.is_some() => {
                    tracing::warn!(%peer, "nethernet WebRTC setup timed out");
                    return None;
                }
                _ = sleep_until(wake.into()) => rtc.handle_input(Input::Timeout(Instant::now())).ok()?,
                packet = outbound.recv(), if pending.is_empty() => {
                    let item = packet?;
                    mode = item.mode;
                    pending = frame::split(item.data, auth.message_limit);
                }
                received = sock0.recv_from(&mut buf0) => {
                    let (n, source) = received.ok()?;
                    handle_udp_packet(&mut rtc, bind_mode, n, source, local0, &buf0)?;
                }
                received = recv_opt(&mut sock1, &mut buf1), if sock1.is_some() => {
                    let (n, source, local1) = received.ok()?;
                    handle_udp_packet(&mut rtc, bind_mode, n, source, local1, &buf1)?;
                }
            }
        }
        Some(())
    }
}

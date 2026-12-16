use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hash, Hasher};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use tokio::net::{ToSocketAddrs, UdpSocket};
use tokio::sync::{Mutex, Notify, mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{debug, trace};

use crate::conn::{RakConnection, new_pair};
use crate::core::{Core, CoreConfig, Role};
use crate::error::RakError;
use crate::limits::*;
use crate::session::{self, SessionIo};
use crate::wire::{self, Offline};

/// Listener settings. Every field has a safe default (`RakConfig::default()`).
#[derive(Debug, Clone)]
pub struct RakConfig {
    /// Largest MTU to negotiate; clamped to `MIN_MTU..=MAX_MTU`.
    pub max_mtu: u16,
    /// Sessions (handshaking or connected) in total.
    pub max_sessions: usize,
    /// Sessions from one source IP; IPv6 sources are counted per /64 (a single host or
    /// customer usually owns a whole /64, so full addresses would not limit anything).
    pub max_sessions_per_ip: usize,
    /// Sessions that have not completed the RakNet connection handshake, in total. The frontend
    /// limits what happens after that (login) itself.
    pub max_handshaking_sessions: usize,
    /// A session silent for this long is dropped.
    pub idle_timeout: Duration,
    /// A session that has not finished the connection handshake within this is dropped.
    pub handshake_timeout: Duration,
    /// Require the security cookie in open connection request 2 (go-raknet's default). It proves
    /// the sender can receive at its claimed address, blocking spoofed-source session floods.
    /// Disable only behind providers whose DDoS filters interfere, or for peers lacking cookie
    /// support.
    pub security_cookie: bool,
    /// Initial advertisement (unconnected pong payload); see [`RakListener::set_advertisement`].
    pub advertisement: Bytes,
    /// Server GUID; random when `None`.
    pub server_guid: Option<i64>,
}

impl Default for RakConfig {
    fn default() -> Self {
        Self {
            max_mtu: MAX_MTU,
            max_sessions: DEFAULT_MAX_SESSIONS,
            max_sessions_per_ip: DEFAULT_MAX_SESSIONS_PER_IP,
            max_handshaking_sessions: DEFAULT_MAX_HANDSHAKING,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            security_cookie: true,
            advertisement: Bytes::new(),
            server_guid: None,
        }
    }
}

struct Entry {
    id: u64,
    tx: mpsc::Sender<Vec<u8>>,
    mtu: u16,
    connected: Arc<AtomicBool>,
}

#[derive(Default)]
struct Registry {
    map: HashMap<SocketAddr, Entry>,
    per_ip: HashMap<IpAddr, usize>,
    next_id: u64,
}

/// Why a new session was refused.
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    Full,
    PerIp,
    Handshaking,
}

/// The address a per-source limit is counted on: IPv4 as is, IPv6 reduced to its /64. The
/// frontend uses it for its own per-source limits so both layers agree.
pub fn source_key(ip: IpAddr) -> IpAddr {
    limit_key(ip)
}

fn limit_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let mut octets = v6.octets();
            octets[8..].fill(0);
            IpAddr::V6(octets.into())
        }
        v4 => v4,
    }
}

impl Registry {
    fn remove(&mut self, key: &SocketAddr) -> Option<Entry> {
        let e = self.map.remove(key)?;
        let ip = limit_key(key.ip());
        if let Some(n) = self.per_ip.get_mut(&ip) {
            *n -= 1;
            if *n == 0 {
                self.per_ip.remove(&ip);
            }
        }
        Some(e)
    }

    fn admit(&self, ip: IpAddr, cfg: &RakConfig) -> Result<(), Refusal> {
        if self.map.len() >= cfg.max_sessions {
            return Err(Refusal::Full);
        }
        if self.per_ip.get(&limit_key(ip)).copied().unwrap_or(0) >= cfg.max_sessions_per_ip {
            return Err(Refusal::PerIp);
        }
        let handshaking = self
            .map
            .values()
            .filter(|e| !e.connected.load(Ordering::Acquire))
            .count();
        if handshaking >= cfg.max_handshaking_sessions {
            return Err(Refusal::Handshaking);
        }
        Ok(())
    }
}

struct Inner {
    socket: Arc<UdpSocket>,
    cfg: RakConfig,
    guid: i64,
    advertisement: RwLock<Bytes>,
    registry: StdMutex<Registry>,
    empty: Notify,
    accept_tx: mpsc::Sender<RakConnection>,
    shutdown_tx: watch::Sender<bool>,
}

/// Removes a session from the registry when its task ends.
struct SessionGuard {
    inner: Arc<Inner>,
    key: SocketAddr,
    id: u64,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        let mut reg = self
            .inner
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if reg.map.get(&self.key).is_some_and(|e| e.id == self.id) {
            reg.remove(&self.key);
        }
        if reg.map.is_empty() {
            self.inner.empty.notify_waiters();
        }
    }
}

/// A RakNet server socket. One UDP socket serves every session; see the crate docs.
pub struct RakListener {
    inner: Arc<Inner>,
    accept_rx: Mutex<mpsc::Receiver<RakConnection>>,
    task: Mutex<Option<JoinHandle<()>>>,
    local_addr: SocketAddr,
}

impl RakListener {
    /// Binds a UDP socket and starts serving.
    pub async fn bind(addr: impl ToSocketAddrs, cfg: RakConfig) -> Result<Self, RakError> {
        if cfg.advertisement.len() > MAX_ADVERTISEMENT_LEN {
            return Err(RakError::AdvertisementTooLarge(cfg.advertisement.len()));
        }
        let socket = Arc::new(UdpSocket::bind(addr).await?);
        let local_addr = socket.local_addr()?;
        let (accept_tx, accept_rx) = mpsc::channel(ACCEPT_BACKLOG);
        let (shutdown_tx, _) = watch::channel(false);
        let guid = cfg.server_guid.unwrap_or_else(|| random_u64() as i64);
        let inner = Arc::new(Inner {
            socket,
            guid,
            advertisement: RwLock::new(cfg.advertisement.clone()),
            cfg,
            registry: StdMutex::new(Registry::default()),
            empty: Notify::new(),
            accept_tx,
            shutdown_tx,
        });
        let server = Server {
            inner: inner.clone(),
            cookies: CookieKeys {
                cur: RandomState::new(),
                prev: RandomState::new(),
                rotated: Instant::now(),
            },
            limiter: PingLimiter::default(),
        };
        let task = tokio::spawn(server.run());
        Ok(Self {
            inner,
            accept_rx: Mutex::new(accept_rx),
            task: Mutex::new(Some(task)),
            local_addr,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// The server GUID sent in pongs and handshake replies.
    pub fn guid(&self) -> i64 {
        self.inner.guid
    }

    /// Replaces the opaque payload of unconnected pongs (for Bedrock: the `MCPE;...` server
    /// list string). Takes effect for the next ping. Limited to `MAX_ADVERTISEMENT_LEN` bytes.
    pub fn set_advertisement(&self, data: Bytes) -> Result<(), RakError> {
        if data.len() > MAX_ADVERTISEMENT_LEN {
            return Err(RakError::AdvertisementTooLarge(data.len()));
        }
        *self
            .inner
            .advertisement
            .write()
            .unwrap_or_else(|e| e.into_inner()) = data;
        Ok(())
    }

    /// Number of live sessions (including ones still handshaking).
    pub fn session_count(&self) -> usize {
        self.inner
            .registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map
            .len()
    }

    /// Waits for the next session that completed the RakNet handshake. Returns
    /// `Err(RakError::Closed)` after `shutdown`.
    pub async fn accept(&self) -> Result<RakConnection, RakError> {
        let mut shutdown = self.inner.shutdown_tx.subscribe();
        let mut rx = self.accept_rx.lock().await;
        loop {
            if *shutdown.borrow() {
                return Err(RakError::Closed);
            }
            tokio::select! {
                c = rx.recv() => match c {
                    Some(c) => return Ok(c),
                    None => return Err(RakError::Closed),
                },
                _ = shutdown.changed() => {}
            }
        }
    }

    /// Stops accepting, tells every session goodbye (a disconnect notification each) and waits
    /// up to `SHUTDOWN_GRACE` for them to finish. Idempotent.
    pub async fn shutdown(&self) {
        let _ = self.inner.shutdown_tx.send(true);
        if let Some(t) = self.task.lock().await.take() {
            let _ = t.await;
        }
        let deadline = tokio::time::Instant::now() + SHUTDOWN_GRACE;
        loop {
            let notified = self.inner.empty.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.session_count() == 0 {
                break;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                break;
            }
        }
    }
}

impl Drop for RakListener {
    fn drop(&mut self) {
        let _ = self.inner.shutdown_tx.send(true);
    }
}

fn random_u64() -> u64 {
    RandomState::new().hash_one(Instant::now())
}

fn canonical(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

struct CookieKeys {
    cur: RandomState,
    prev: RandomState,
    rotated: Instant,
}

impl CookieKeys {
    fn cookie(rs: &RandomState, addr: &SocketAddr) -> u32 {
        let mut h = rs.build_hasher();
        addr.ip().hash(&mut h);
        addr.port().hash(&mut h);
        h.finish() as u32
    }

    fn current(&self, addr: &SocketAddr) -> u32 {
        Self::cookie(&self.cur, addr)
    }

    fn valid(&self, addr: &SocketAddr, cookie: u32) -> bool {
        cookie == Self::cookie(&self.cur, addr) || cookie == Self::cookie(&self.prev, addr)
    }

    fn maybe_rotate(&mut self, now: Instant) {
        if now.duration_since(self.rotated) >= COOKIE_ROTATE {
            self.prev = std::mem::replace(&mut self.cur, RandomState::new());
            self.rotated = now;
        }
    }
}

/// One token bucket.
struct Bucket {
    tokens: f64,
    last: Instant,
}

impl Bucket {
    fn new(burst: f64, now: Instant) -> Self {
        Self {
            tokens: burst,
            last: now,
        }
    }

    fn take(&mut self, now: Instant, burst: f64, refill: f64) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * refill).min(burst);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Token bucket per source (IPv6 per /64) for unconnected pings. The table is bounded; once it
/// is full of live entries (spoofed sources can do that), addresses without an entry share one
/// global bucket, so honest pings still get answered at a bounded total rate.
struct PingLimiter {
    buckets: HashMap<IpAddr, Bucket>,
    global: Bucket,
}

impl Default for PingLimiter {
    fn default() -> Self {
        Self {
            buckets: HashMap::new(),
            global: Bucket::new(PING_GLOBAL_BURST, Instant::now()),
        }
    }
}

impl PingLimiter {
    fn allow(&mut self, ip: IpAddr, now: Instant) -> bool {
        let ip = limit_key(ip);
        if self.buckets.len() >= RATE_TABLE_MAX && !self.buckets.contains_key(&ip) {
            self.gc(now);
            if self.buckets.len() >= RATE_TABLE_MAX {
                return self
                    .global
                    .take(now, PING_GLOBAL_BURST, PING_GLOBAL_REFILL_PER_SEC);
            }
        }
        self.buckets
            .entry(ip)
            .or_insert_with(|| Bucket::new(PING_BURST, now))
            .take(now, PING_BURST, PING_REFILL_PER_SEC)
    }

    /// Drops buckets that have been idle long enough to be full again.
    fn gc(&mut self, now: Instant) {
        let full_after = Duration::from_secs_f64(PING_BURST / PING_REFILL_PER_SEC);
        self.buckets
            .retain(|_, b| now.saturating_duration_since(b.last) < full_after);
    }
}

/// The receive loop; sole owner of cookie keys and the ping limiter.
struct Server {
    inner: Arc<Inner>,
    cookies: CookieKeys,
    limiter: PingLimiter,
}

impl Server {
    async fn run(mut self) {
        let mut shutdown = self.inner.shutdown_tx.subscribe();
        let mut buf = vec![0u8; MAX_DATAGRAM_SIZE + 1];
        let mut maintenance = tokio::time::interval(Duration::from_secs(1));
        let socket = self.inner.socket.clone();
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = maintenance.tick() => {
                    let now = Instant::now();
                    self.cookies.maybe_rotate(now);
                    self.limiter.gc(now);
                }
                r = socket.recv_from(&mut buf) => {
                    let (n, src) = match r {
                        Ok(v) => v,
                        Err(e) => {
                            // Windows reports ICMP "port unreachable" from earlier sends as a
                            // receive error; it is harmless. Back off briefly on anything else.
                            trace!("recv_from: {e}");
                            if !matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionRefused) {
                                tokio::time::sleep(Duration::from_millis(10)).await;
                            }
                            continue;
                        }
                    };
                    if n == 0 || n > MAX_DATAGRAM_SIZE {
                        continue;
                    }
                    self.on_datagram(&buf[..n], src).await;
                }
            }
        }
    }

    async fn on_datagram(&mut self, b: &[u8], src: SocketAddr) {
        let key = canonical(src);
        if b[0] & 0x80 != 0 {
            // Connected-mode traffic goes to its session; strays are ignored.
            let tx = {
                let reg = self
                    .inner
                    .registry
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                reg.map.get(&key).map(|e| e.tx.clone())
            };
            if let Some(tx) = tx {
                // A full queue drops the datagram, like a congested network would.
                let _ = tx.try_send(b.to_vec());
            }
            return;
        }
        let cookies_on = self.inner.cfg.security_cookie;
        let Some(msg) = wire::parse_offline(b, cookies_on) else {
            trace!(%src, len = b.len(), "ignored unknown or malformed offline message");
            return;
        };
        let guid = self.inner.guid;
        let reply: Option<Vec<u8>> = match msg {
            Offline::Ping { time } => {
                if self.limiter.allow(key.ip(), Instant::now()) {
                    let adv = self
                        .inner
                        .advertisement
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    Some(wire::encode_unconnected_pong(time, guid, &adv))
                } else {
                    None
                }
            }
            Offline::Request1 { protocol, mtu } => {
                // Undersized requests are dropped silently; this also guarantees every reply
                // below is smaller than the request that triggered it.
                if mtu < MIN_MTU {
                    None
                } else if protocol != PROTOCOL_VERSION {
                    Some(wire::encode_incompatible(guid))
                } else {
                    let mtu = mtu.min(self.inner.cfg.max_mtu.clamp(MIN_MTU, MAX_MTU));
                    let cookie = cookies_on.then(|| self.cookies.current(&key));
                    Some(wire::encode_reply1(guid, cookie, mtu))
                }
            }
            Offline::Request2 {
                cookie,
                mtu,
                guid: client_guid,
            } => self.on_request2(src, key, cookie, mtu, client_guid),
        };
        if let Some(r) = reply {
            let _ = self.inner.socket.send_to(&r, src).await;
        }
    }

    /// Handles open connection request 2; returns the reply to send, creating the session.
    fn on_request2(
        &mut self,
        src: SocketAddr,
        key: SocketAddr,
        cookie: Option<u32>,
        mtu: u16,
        client_guid: i64,
    ) -> Option<Vec<u8>> {
        let inner = self.inner.clone();
        if inner.cfg.security_cookie && !cookie.is_some_and(|c| self.cookies.valid(&key, c)) {
            debug!(%src, "open connection request 2 with bad cookie");
            return None;
        }
        if mtu < MIN_MTU {
            return None;
        }
        let mtu = mtu.min(inner.cfg.max_mtu.clamp(MIN_MTU, MAX_MTU));
        let mut reg = inner.registry.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = reg.map.get(&key) {
            if !e.connected.load(Ordering::Acquire) {
                // Retransmitted request 2 (our reply was lost): answer again, change nothing.
                return Some(wire::encode_reply2(inner.guid, &key, e.mtu));
            }
            // The cookie proves this address is real: a connected session for it is stale
            // (client restarted on the same port). Replace it.
            reg.remove(&key);
        }
        if let Err(refusal) = reg.admit(key.ip(), &inner.cfg) {
            debug!(%src, ?refusal, "session limit reached");
            return None;
        }
        reg.next_id += 1;
        let id = reg.next_id;
        let (tx, inbound) = mpsc::channel(SESSION_INBOUND_QUEUE);
        let connected = Arc::new(AtomicBool::new(false));
        reg.map.insert(
            key,
            Entry {
                id,
                tx,
                mtu,
                connected: connected.clone(),
            },
        );
        *reg.per_ip.entry(limit_key(key.ip())).or_insert(0) += 1;
        drop(reg);

        let (conn, ends) = new_pair(key, mtu, client_guid);
        let accept_tx = inner.accept_tx.clone();
        let on_connected: Box<dyn FnOnce() -> bool + Send> = Box::new(move || {
            connected.store(true, Ordering::Release);
            accept_tx.try_send(conn).is_ok()
        });
        let core = Core::new(
            CoreConfig {
                role: Role::Server,
                peer: key,
                mtu,
                guid: inner.guid,
                idle_timeout: inner.cfg.idle_timeout,
                handshake_timeout: inner.cfg.handshake_timeout,
            },
            Instant::now(),
        );
        let io = SessionIo {
            socket: inner.socket.clone(),
            reply_addr: src,
            inbound,
            ends,
            shutdown: Some(inner.shutdown_tx.subscribe()),
            on_connected: Some(on_connected),
            _guard: Box::new(SessionGuard {
                inner: inner.clone(),
                key,
                id,
            }),
        };
        tokio::spawn(session::run(core, io));
        Some(wire::encode_reply2(inner.guid, &key, mtu))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v4(n: u32) -> IpAddr {
        IpAddr::from(n.to_be_bytes())
    }

    #[test]
    fn full_ping_table_falls_back_to_a_global_bucket() {
        let mut limiter = PingLimiter::default();
        let t0 = Instant::now();
        for i in 0..RATE_TABLE_MAX as u32 {
            assert!(limiter.allow(v4(0x0a00_0000 + i), t0));
        }
        assert_eq!(limiter.buckets.len(), RATE_TABLE_MAX);
        // An honest newcomer is still answered, up to the global burst, then limited.
        let honest = v4(0xc0a8_0001);
        let answered = (0..1000).filter(|_| limiter.allow(honest, t0)).count();
        assert_eq!(answered, PING_GLOBAL_BURST as usize);
        assert!(!limiter.buckets.contains_key(&honest));
        // The global bucket refills at a bounded rate.
        let t1 = t0 + Duration::from_millis(100);
        let answered = (0..1000).filter(|_| limiter.allow(honest, t1)).count();
        assert_eq!(answered, (PING_GLOBAL_REFILL_PER_SEC * 0.1) as usize);
        // Entries already in the table keep their own bucket.
        assert!(limiter.allow(v4(0x0a00_0000), t1 + Duration::from_secs(1)));
    }

    #[test]
    fn idle_entries_are_reclaimed_so_the_table_recovers() {
        let mut limiter = PingLimiter::default();
        let t0 = Instant::now();
        for i in 0..RATE_TABLE_MAX as u32 {
            limiter.allow(v4(i), t0);
        }
        let later = t0 + Duration::from_secs(10);
        assert!(limiter.allow(v4(0xc0a8_0001), later));
        assert!(limiter.buckets.contains_key(&v4(0xc0a8_0001)));
    }

    #[test]
    fn ipv6_sources_are_limited_per_slash_64() {
        let a: IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:bbbb::2".parse().unwrap();
        let c: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(limit_key(a), limit_key(b));
        assert_ne!(limit_key(a), limit_key(c));
        // IPv4-mapped addresses are IPv4.
        let mapped: IpAddr = "::ffff:192.0.2.1".parse().unwrap();
        assert_eq!(limit_key(mapped), "192.0.2.1".parse::<IpAddr>().unwrap());
        let mut limiter = PingLimiter::default();
        let now = Instant::now();
        let allowed = (0..100)
            .filter(|i| {
                let ip: IpAddr = format!("2001:db8:1:2::{i:x}").parse().unwrap();
                limiter.allow(ip, now)
            })
            .count();
        assert_eq!(allowed, PING_BURST as usize, "one /64 shares one bucket");
    }

    fn entry(id: u64, connected: bool) -> Entry {
        Entry {
            id,
            tx: mpsc::channel(1).0,
            mtu: 1400,
            connected: Arc::new(AtomicBool::new(connected)),
        }
    }

    fn add(reg: &mut Registry, addr: SocketAddr, connected: bool) {
        reg.next_id += 1;
        let id = reg.next_id;
        reg.map.insert(addr, entry(id, connected));
        *reg.per_ip.entry(limit_key(addr.ip())).or_insert(0) += 1;
    }

    #[test]
    fn per_ip_cap_counts_ipv6_by_slash_64() {
        let cfg = RakConfig {
            max_sessions_per_ip: 3,
            ..RakConfig::default()
        };
        let mut reg = Registry::default();
        for port in 0..3u16 {
            let addr: SocketAddr = format!("[2001:db8:1:2:{port:x}::7]:19132").parse().unwrap();
            assert_eq!(reg.admit(addr.ip(), &cfg), Ok(()));
            add(&mut reg, addr, true);
        }
        // A fourth address of the same /64 is refused, another /64 is not.
        let same: IpAddr = "2001:db8:1:2:ffff::1".parse().unwrap();
        let other: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(reg.admit(same, &cfg), Err(Refusal::PerIp));
        assert_eq!(reg.admit(other, &cfg), Ok(()));
        // Removing a session frees its /64 slot again.
        let first: SocketAddr = "[2001:db8:1:2:0::7]:19132".parse().unwrap();
        reg.remove(&first);
        assert_eq!(reg.admit(same, &cfg), Ok(()));
    }

    #[test]
    fn half_open_sessions_cannot_take_every_slot() {
        let cfg = RakConfig {
            max_sessions: 10,
            max_sessions_per_ip: 100,
            max_handshaking_sessions: 4,
            ..RakConfig::default()
        };
        let mut reg = Registry::default();
        for i in 0..4u8 {
            let addr = SocketAddr::from(([10, 0, 0, i], 1000));
            assert_eq!(reg.admit(addr.ip(), &cfg), Ok(()));
            add(&mut reg, addr, false);
        }
        let newcomer = IpAddr::from([10, 0, 1, 1]);
        assert_eq!(reg.admit(newcomer, &cfg), Err(Refusal::Handshaking));
        // One finishes the handshake: room for another half-open one.
        reg.map[&SocketAddr::from(([10, 0, 0, 0], 1000))]
            .connected
            .store(true, Ordering::Release);
        assert_eq!(reg.admit(newcomer, &cfg), Ok(()));
    }
}

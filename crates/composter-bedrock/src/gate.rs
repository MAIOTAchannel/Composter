//! A cap on connections that have completed the RakNet handshake but are not in the world yet.
//!
//! Design: the frontend counts them itself (a permit taken when the RakNet connection is
//! accepted, released when the spawn sequence has been sent or the session ends) instead of
//! having the RakNet layer learn about Bedrock login. Sources are counted per IPv4 address or
//! IPv6 /64 ([`composter_raknet::source_key`]), like the RakNet session limits.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Counts {
    total: usize,
    per_source: HashMap<IpAddr, usize>,
}

pub(crate) struct PendingGate {
    max_total: usize,
    max_per_source: usize,
    counts: Arc<Mutex<Counts>>,
}

/// Frees its slot when dropped.
pub(crate) struct PendingPermit {
    source: IpAddr,
    counts: Arc<Mutex<Counts>>,
}

impl PendingGate {
    pub fn new(max_total: usize, max_per_source: usize) -> Self {
        Self {
            max_total,
            max_per_source,
            counts: Arc::default(),
        }
    }

    pub fn try_acquire(&self, ip: IpAddr) -> Option<PendingPermit> {
        let source = composter_raknet::source_key(ip);
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        if counts.total >= self.max_total
            || counts.per_source.get(&source).copied().unwrap_or(0) >= self.max_per_source
        {
            return None;
        }
        counts.total += 1;
        *counts.per_source.entry(source).or_insert(0) += 1;
        Some(PendingPermit {
            source,
            counts: Arc::clone(&self.counts),
        })
    }

    #[cfg(test)]
    fn pending(&self) -> usize {
        self.counts.lock().unwrap_or_else(|e| e.into_inner()).total
    }
}

impl Drop for PendingPermit {
    fn drop(&mut self) {
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        counts.total = counts.total.saturating_sub(1);
        if let Some(n) = counts.per_source.get_mut(&self.source) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                counts.per_source.remove(&self.source);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_source_cap_counts_ipv6_by_slash_64() {
        let gate = PendingGate::new(100, 2);
        let a: IpAddr = "2001:db8:1:2::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:ffff::9".parse().unwrap();
        let other: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        let p1 = gate.try_acquire(a).unwrap();
        let _p2 = gate.try_acquire(b).unwrap();
        assert!(gate.try_acquire(a).is_none(), "same /64");
        assert!(gate.try_acquire(other).is_some());
        drop(p1);
        assert!(gate.try_acquire(b).is_some(), "a slot was freed");
    }

    #[test]
    fn total_cap_and_release() {
        let gate = PendingGate::new(3, 10);
        let permits: Vec<_> = (0..3u8)
            .map(|i| gate.try_acquire(IpAddr::from([10, 0, 0, i])).unwrap())
            .collect();
        assert!(gate.try_acquire(IpAddr::from([10, 0, 1, 0])).is_none());
        assert_eq!(gate.pending(), 3);
        drop(permits);
        assert_eq!(gate.pending(), 0);
        assert!(gate.try_acquire(IpAddr::from([10, 0, 1, 0])).is_some());
    }
}

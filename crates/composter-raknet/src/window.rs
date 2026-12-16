//! Receive-side bookkeeping with bounded windows over 24-bit wrapping counters.

use std::collections::{BTreeMap, HashSet};

use bytes::Bytes;
use thiserror::Error;

use crate::limits::{MAX_ORDER_HELD_BYTES, ORDER_WINDOW};
use crate::wire::MASK24;

const HALF: u32 = 0x0080_0000;

fn diff(a: u32, b: u32) -> u32 {
    a.wrapping_sub(b) & MASK24
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Insert {
    New,
    /// Seen before and still inside the window.
    Duplicate,
    /// Behind the window base: already received (or given up on).
    Old,
    /// Further ahead than the window allows; the caller must drop it.
    TooFar,
}

/// Tracks which indices have been received. `base` is the lowest index not yet received (or
/// given up on); indices up to `base + max_window` are accepted. State is at most
/// `max_window` entries, whatever the peer sends.
#[derive(Debug)]
pub struct IndexWindow {
    base: u32,
    /// One past the highest index inserted.
    highest: u32,
    seen: HashSet<u32>,
    max_window: u32,
}

impl IndexWindow {
    pub fn new(max_window: u32) -> Self {
        Self {
            base: 0,
            highest: 0,
            seen: HashSet::new(),
            max_window,
        }
    }

    pub fn insert(&mut self, idx: u32) -> Insert {
        let idx = idx & MASK24;
        let d = diff(idx, self.base);
        if d >= HALF {
            return Insert::Old;
        }
        if d >= self.max_window {
            return Insert::TooFar;
        }
        if !self.seen.insert(idx) {
            return Insert::Duplicate;
        }
        let end = (idx + 1) & MASK24;
        if diff(end, self.base) > diff(self.highest, self.base) {
            self.highest = end;
        }
        while self.seen.remove(&self.base) {
            self.base = (self.base + 1) & MASK24;
        }
        Insert::New
    }

    pub fn has_gap(&self) -> bool {
        self.base != self.highest
    }

    /// Indices below the highest received one that are still missing.
    pub fn missing(&self) -> Vec<u32> {
        (0..diff(self.highest, self.base))
            .map(|d| (self.base + d) & MASK24)
            .filter(|i| !self.seen.contains(i))
            .collect()
    }

    /// Stops waiting for the current gaps (they were reported once); late arrivals are `Old`.
    pub fn give_up_gaps(&mut self) {
        self.base = self.highest;
        self.seen.clear();
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum OrderError {
    #[error("ordered packet too far ahead of the expected index")]
    TooFar,
    #[error("too many bytes held for ordering")]
    TooMuchHeld,
}

/// One ordering channel: releases reliable-ordered payloads in index order and filters
/// sequenced payloads.
#[derive(Debug, Default)]
pub struct OrderChannel {
    next: u32,
    held: BTreeMap<u32, Bytes>,
    held_bytes: usize,
    /// (order index, highest sequence index) of the newest sequenced packet delivered.
    last_seq: Option<(u32, u32)>,
}

impl OrderChannel {
    pub fn held_bytes(&self) -> usize {
        self.held_bytes
    }

    /// Accepts an ordered payload; releases every payload that became deliverable into `out`.
    /// `budget` is the bytes the session may still hold across channels.
    pub fn ordered(
        &mut self,
        idx: u32,
        payload: Bytes,
        budget: usize,
        out: &mut Vec<Bytes>,
    ) -> Result<(), OrderError> {
        let idx = idx & MASK24;
        let d = diff(idx, self.next);
        if d >= HALF {
            return Ok(()); // old duplicate
        }
        if d == 0 {
            out.push(payload);
            self.next = (self.next + 1) & MASK24;
            while let Some(p) = self.held.remove(&self.next) {
                self.held_bytes -= p.len();
                out.push(p);
                self.next = (self.next + 1) & MASK24;
            }
            return Ok(());
        }
        if d >= ORDER_WINDOW {
            return Err(OrderError::TooFar);
        }
        if self.held.contains_key(&idx) {
            return Ok(());
        }
        if self.held_bytes + payload.len() > budget.min(MAX_ORDER_HELD_BYTES) {
            return Err(OrderError::TooMuchHeld);
        }
        self.held_bytes += payload.len();
        self.held.insert(idx, payload);
        Ok(())
    }

    /// Sequenced packets are delivered immediately unless a newer one was already delivered.
    pub fn sequenced(&mut self, order_idx: u32, seq_idx: u32) -> bool {
        let (o, s) = (order_idx & MASK24, seq_idx & MASK24);
        let newer = match self.last_seq {
            None => true,
            Some((lo, ls)) => {
                let od = diff(o, lo);
                (od != 0 && od < HALF) || (od == 0 && diff(s, ls) != 0 && diff(s, ls) < HALF)
            }
        };
        if newer {
            self.last_seq = Some((o, s));
        }
        newer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_basic_and_dup() {
        let mut w = IndexWindow::new(100);
        assert_eq!(w.insert(0), Insert::New);
        assert_eq!(w.insert(2), Insert::New);
        assert!(w.has_gap());
        assert_eq!(w.missing(), vec![1]);
        assert_eq!(w.insert(2), Insert::Duplicate);
        assert_eq!(w.insert(1), Insert::New);
        assert!(!w.has_gap());
        assert_eq!(w.insert(1), Insert::Old);
        assert_eq!(w.insert(0), Insert::Old);
    }

    #[test]
    fn window_too_far_is_bounded() {
        let mut w = IndexWindow::new(100);
        assert_eq!(w.insert(100), Insert::TooFar);
        assert_eq!(w.insert(99), Insert::New);
        for i in 0..99 {
            w.insert(i);
        }
        assert!(!w.has_gap());
        // hostile: scatter far-away indices; state stays bounded
        let mut w = IndexWindow::new(100);
        for i in (0..0xff_ffff).step_by(9973) {
            w.insert(i);
        }
        assert!(w.seen.len() <= 100);
    }

    #[test]
    fn window_wraps_at_24_bits() {
        let mut w = IndexWindow::new(100);
        w.base = 0xff_fffe;
        w.highest = 0xff_fffe;
        assert_eq!(w.insert(0xff_fffe), Insert::New);
        assert_eq!(w.insert(1), Insert::New);
        assert_eq!(w.missing(), vec![0xff_ffff, 0]);
        assert_eq!(w.insert(0xff_ffff), Insert::New);
        assert_eq!(w.insert(0), Insert::New);
        assert!(!w.has_gap());
        assert_eq!(w.base, 2);
    }

    #[test]
    fn window_give_up() {
        let mut w = IndexWindow::new(100);
        w.insert(0);
        w.insert(5);
        w.give_up_gaps();
        assert!(!w.has_gap());
        assert_eq!(w.insert(3), Insert::Old);
        assert_eq!(w.insert(6), Insert::New);
    }

    fn b(s: &str) -> Bytes {
        Bytes::copy_from_slice(s.as_bytes())
    }

    #[test]
    fn ordering_out_of_order_and_duplicates() {
        let mut c = OrderChannel::default();
        let mut out = Vec::new();
        c.ordered(2, b("c"), usize::MAX, &mut out).unwrap();
        c.ordered(1, b("b"), usize::MAX, &mut out).unwrap();
        c.ordered(1, b("b"), usize::MAX, &mut out).unwrap(); // duplicate of held
        assert!(out.is_empty());
        c.ordered(0, b("a"), usize::MAX, &mut out).unwrap();
        assert_eq!(out, vec![b("a"), b("b"), b("c")]);
        out.clear();
        c.ordered(1, b("b"), usize::MAX, &mut out).unwrap(); // old duplicate
        assert!(out.is_empty());
        assert_eq!(c.held_bytes(), 0);
        c.ordered(3, b("d"), usize::MAX, &mut out).unwrap();
        assert_eq!(out, vec![b("d")]);
    }

    #[test]
    fn ordering_limits() {
        let mut c = OrderChannel::default();
        let mut out = Vec::new();
        assert_eq!(
            c.ordered(ORDER_WINDOW, b("x"), usize::MAX, &mut out),
            Err(OrderError::TooFar)
        );
        assert_eq!(
            c.ordered(5, b("x"), 0, &mut out),
            Err(OrderError::TooMuchHeld)
        );
        // filling the window with held packets is bounded by window size
        for i in 1..ORDER_WINDOW {
            c.ordered(i, b("y"), usize::MAX, &mut out).unwrap();
        }
        assert_eq!(c.held.len(), ORDER_WINDOW as usize - 1);
        c.ordered(0, b("z"), usize::MAX, &mut out).unwrap();
        assert_eq!(out.len(), ORDER_WINDOW as usize);
        assert_eq!(c.held_bytes(), 0);
    }

    #[test]
    fn sequenced_drops_stale() {
        let mut c = OrderChannel::default();
        assert!(c.sequenced(0, 0));
        assert!(c.sequenced(0, 2));
        assert!(!c.sequenced(0, 1));
        assert!(!c.sequenced(0, 2));
        assert!(c.sequenced(1, 0)); // newer order index resets the sequence
        assert!(!c.sequenced(0, 9));
    }
}

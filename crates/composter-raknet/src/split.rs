//! Reassembly of split (fragmented) packets with hard limits on count and memory.

use std::collections::HashMap;
use std::time::Instant;

use bytes::{Bytes, BytesMut};
use thiserror::Error;

use crate::frame::Split;
use crate::limits::{MAX_CONCURRENT_SPLITS, MAX_SPLIT_BYTES, MAX_SPLIT_COUNT, SPLIT_TIMEOUT};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SplitError {
    #[error("too many split packets in flight")]
    TooManyConcurrent,
    #[error("too many bytes buffered in split packets")]
    TooManyBytes,
    #[error("fragment disagrees with earlier fragments of the same split id")]
    Inconsistent,
}

struct Entry {
    parts: Vec<Option<Bytes>>,
    received: u32,
    bytes: usize,
    created: Instant,
}

#[derive(Default)]
pub struct SplitAssembler {
    entries: HashMap<u16, Entry>,
    bytes: usize,
}

impl SplitAssembler {
    #[cfg(test)]
    pub fn buffered_bytes(&self) -> usize {
        self.bytes
    }

    #[cfg(test)]
    pub fn in_flight(&self) -> usize {
        self.entries.len()
    }

    /// Adds a fragment. Returns the complete packet once every fragment has arrived.
    /// Duplicate fragments are ignored. `split` must already satisfy `2 <= count <=
    /// MAX_SPLIT_COUNT` and `index < count` (enforced by the frame decoder, rechecked here).
    pub fn add(
        &mut self,
        now: Instant,
        split: Split,
        payload: Bytes,
    ) -> Result<Option<Bytes>, SplitError> {
        if split.count < 2 || split.count > MAX_SPLIT_COUNT || split.index >= split.count {
            return Err(SplitError::Inconsistent);
        }
        if !self.entries.contains_key(&split.id) {
            if self.entries.len() >= MAX_CONCURRENT_SPLITS {
                return Err(SplitError::TooManyConcurrent);
            }
            self.entries.insert(
                split.id,
                Entry {
                    parts: vec![None; split.count as usize],
                    received: 0,
                    bytes: 0,
                    created: now,
                },
            );
        }
        let entry = self.entries.get_mut(&split.id).expect("inserted above");
        if entry.parts.len() != split.count as usize {
            return Err(SplitError::Inconsistent);
        }
        let slot = &mut entry.parts[split.index as usize];
        if slot.is_some() {
            return Ok(None);
        }
        if self.bytes + payload.len() > MAX_SPLIT_BYTES {
            return Err(SplitError::TooManyBytes);
        }
        self.bytes += payload.len();
        entry.bytes += payload.len();
        entry.received += 1;
        *slot = Some(payload);
        if entry.received < split.count {
            return Ok(None);
        }
        let entry = self.entries.remove(&split.id).expect("present");
        self.bytes -= entry.bytes;
        let mut out = BytesMut::with_capacity(entry.bytes);
        for p in entry.parts.into_iter().flatten() {
            out.extend_from_slice(&p);
        }
        Ok(Some(out.freeze()))
    }

    /// Discards partial packets older than `SPLIT_TIMEOUT`.
    pub fn expire(&mut self, now: Instant) {
        let before = self.bytes;
        let mut freed = 0;
        self.entries.retain(|_, e| {
            let keep = now.duration_since(e.created) < SPLIT_TIMEOUT;
            if !keep {
                freed += e.bytes;
            }
            keep
        });
        debug_assert!(before >= freed);
        self.bytes -= freed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp(count: u32, id: u16, index: u32) -> Split {
        Split { count, id, index }
    }
    fn b(s: &str) -> Bytes {
        Bytes::copy_from_slice(s.as_bytes())
    }

    #[test]
    fn in_order() {
        let mut a = SplitAssembler::default();
        let t = Instant::now();
        assert_eq!(a.add(t, sp(3, 1, 0), b("ab")), Ok(None));
        assert_eq!(a.add(t, sp(3, 1, 1), b("cd")), Ok(None));
        assert_eq!(a.add(t, sp(3, 1, 2), b("e")), Ok(Some(b("abcde"))));
        assert_eq!(a.buffered_bytes(), 0);
        assert_eq!(a.in_flight(), 0);
    }

    #[test]
    fn out_of_order_and_duplicates() {
        let mut a = SplitAssembler::default();
        let t = Instant::now();
        assert_eq!(a.add(t, sp(3, 7, 2), b("e")), Ok(None));
        assert_eq!(a.add(t, sp(3, 7, 2), b("e")), Ok(None));
        assert_eq!(a.add(t, sp(3, 7, 0), b("ab")), Ok(None));
        assert_eq!(a.add(t, sp(3, 7, 0), b("XX")), Ok(None)); // dup keeps the first
        assert_eq!(a.add(t, sp(3, 7, 1), b("cd")), Ok(Some(b("abcde"))));
        // id can be reused afterwards
        assert_eq!(a.add(t, sp(2, 7, 1), b("y")), Ok(None));
        assert_eq!(a.add(t, sp(2, 7, 0), b("x")), Ok(Some(b("xy"))));
    }

    #[test]
    fn interleaved_ids() {
        let mut a = SplitAssembler::default();
        let t = Instant::now();
        a.add(t, sp(2, 1, 0), b("1a")).unwrap();
        a.add(t, sp(2, 2, 0), b("2a")).unwrap();
        assert_eq!(a.add(t, sp(2, 2, 1), b("2b")), Ok(Some(b("2a2b"))));
        assert_eq!(a.add(t, sp(2, 1, 1), b("1b")), Ok(Some(b("1a1b"))));
    }

    #[test]
    fn hostile() {
        let mut a = SplitAssembler::default();
        let t = Instant::now();
        assert_eq!(a.add(t, sp(1, 1, 0), b("x")), Err(SplitError::Inconsistent));
        assert_eq!(
            a.add(t, sp(MAX_SPLIT_COUNT + 1, 1, 0), b("x")),
            Err(SplitError::Inconsistent)
        );
        assert_eq!(a.add(t, sp(4, 1, 4), b("x")), Err(SplitError::Inconsistent));
        a.add(t, sp(4, 1, 0), b("x")).unwrap();
        assert_eq!(a.add(t, sp(5, 1, 1), b("x")), Err(SplitError::Inconsistent));
        // too many concurrent ids
        for id in 100..(100 + MAX_CONCURRENT_SPLITS as u16 - 1) {
            a.add(t, sp(2, id, 0), b("x")).unwrap();
        }
        assert_eq!(a.in_flight(), MAX_CONCURRENT_SPLITS);
        assert_eq!(
            a.add(t, sp(2, 999, 0), b("x")),
            Err(SplitError::TooManyConcurrent)
        );
    }

    #[test]
    fn byte_budget() {
        let mut a = SplitAssembler::default();
        let t = Instant::now();
        let big = Bytes::from(vec![0u8; 1400]);
        let mut err = None;
        for i in 0..MAX_SPLIT_COUNT {
            if let Err(e) = a.add(t, sp(MAX_SPLIT_COUNT, 1, i), big.clone()) {
                err = Some(e);
                break;
            }
        }
        // 512 * 1400 = 716800 < 2 MiB: a maximal legitimate packet fits.
        assert_eq!(err, None);
        // many partial packets cannot exceed the budget
        let mut a = SplitAssembler::default();
        let mut err = None;
        'o: for id in 0..MAX_CONCURRENT_SPLITS as u16 {
            for i in 0..MAX_SPLIT_COUNT - 1 {
                if let Err(e) = a.add(t, sp(MAX_SPLIT_COUNT, id, i), big.clone()) {
                    err = Some(e);
                    break 'o;
                }
            }
        }
        assert_eq!(err, Some(SplitError::TooManyBytes));
        assert!(a.buffered_bytes() <= MAX_SPLIT_BYTES);
    }

    #[test]
    fn expiry() {
        let mut a = SplitAssembler::default();
        let t = Instant::now();
        a.add(t, sp(2, 1, 0), b("abc")).unwrap();
        a.expire(t + SPLIT_TIMEOUT / 2);
        assert_eq!(a.in_flight(), 1);
        a.expire(t + SPLIT_TIMEOUT + std::time::Duration::from_secs(1));
        assert_eq!((a.in_flight(), a.buffered_bytes()), (0, 0));
    }
}

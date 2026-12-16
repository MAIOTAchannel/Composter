//! Connection-local LastSeenMessagesValidator (26.3). Only signatures actually
//! sent to this recipient enter the queue. History entries from somebody else's
//! signed body never enter it, even when they are carried in full on the wire.
use super::{Arc, Failure, Validation};
use std::collections::VecDeque;

const WINDOW: usize = 20;
const MAX_TRACKED: usize = 4096;

struct Entry {
    signature: Arc<[u8]>,
    pending: bool,
}

pub(super) struct History {
    tracked: VecDeque<Option<Entry>>,
    last: Option<Arc<[u8]>>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            tracked: (0..WINDOW).map(|_| None).collect(),
            last: None,
        }
    }
}

impl History {
    pub(super) fn sent(&mut self, signature: Arc<[u8]>) -> Result<(), Failure> {
        if self.last.as_ref() == Some(&signature) {
            return Ok(());
        }
        if self.tracked.len() >= MAX_TRACKED {
            return Err(Validation);
        }
        self.last = Some(signature.clone());
        self.tracked.push_back(Some(Entry {
            signature,
            pending: true,
        }));
        Ok(())
    }

    pub(super) fn offset(&mut self, offset: i32) -> Result<(), Failure> {
        let shift = usize::try_from(offset).map_err(|_| Validation)?;
        if shift > self.tracked.len() - WINDOW {
            return Err(Validation);
        }
        self.tracked.drain(..shift);
        Ok(())
    }

    pub(super) fn update(
        &mut self,
        offset: i32,
        bits: &[u8],
        checksum: i8,
    ) -> Result<Vec<Arc<[u8]>>, Failure> {
        self.offset(offset)?;
        if bits.len() != 3 || bits[2] & 0xf0 != 0 {
            return Err(Validation);
        }
        let mut seen = Vec::new();
        // The low byte of the nested Java Arrays.hashCode fold is sufficient:
        // arithmetic modulo 256 also preserves signed-byte addition.
        let mut hash = 1u8;
        for (i, slot) in self.tracked.iter_mut().take(WINDOW).enumerate() {
            if bits[i / 8] & (1 << (i % 8)) != 0 {
                let entry = slot.as_mut().ok_or(Validation)?;
                entry.pending = false;
                let inner = entry
                    .signature
                    .iter()
                    .fold(1u8, |h, b| h.wrapping_mul(31).wrapping_add(*b));
                hash = hash.wrapping_mul(31).wrapping_add(inner);
                seen.push(entry.signature.clone());
            } else {
                if slot.as_ref().is_some_and(|e| !e.pending) {
                    return Err(Validation); // Acknowledged messages cannot subsequently be hidden.
                }
                *slot = None;
            }
        }
        if checksum != 0 && checksum as u8 != hash.max(1) {
            return Err(Validation);
        }
        Ok(seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmations_are_monotonic_and_local_to_the_actual_recipient() {
        let mut h = History::default();
        let first: Arc<[u8]> = vec![9; 256].into();
        h.sent(first.clone()).unwrap();
        h.sent(first.clone()).unwrap();
        assert_eq!(h.offset(2), Err(Validation)); // same signature, only one pending
        h.offset(1).unwrap();
        assert_eq!(h.update(0, &[0, 0, 8], 0).unwrap(), [first]);
        assert_eq!(h.update(0, &[0; 3], 0), Err(Validation));
        assert_eq!(History::default().update(0, &[0, 0, 8], 0), Err(Validation));
        assert_eq!(
            History::default().update(0, &[0, 0, 16], 0),
            Err(Validation)
        );
        assert_eq!(History::default().offset(-1), Err(Validation));
    }

    #[test]
    fn rolling_window_expires_old_entries_and_bounds_pending_memory() {
        let mut h = History::default();
        for n in 0..MAX_TRACKED - WINDOW {
            h.sent(vec![n as u8; 256].into()).unwrap();
        }
        assert_eq!(h.sent(vec![0; 256].into()), Err(Validation));
        let seen = h
            .update((MAX_TRACKED - WINDOW) as i32, &[255, 255, 15], 0)
            .unwrap();
        assert_eq!(seen.len(), WINDOW);
        assert_eq!(seen[0][0], (MAX_TRACKED - 2 * WINDOW) as u8);
        h.sent(vec![0; 256].into()).unwrap();
        assert_eq!(h.update(1, &[255, 255, 7], 0).unwrap().len(), WINDOW - 1);
        assert_eq!(h.update(0, &[255, 255, 15], 0), Err(Validation));
    }
}

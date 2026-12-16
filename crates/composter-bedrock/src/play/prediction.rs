//! Correlate core collision decisions to the precise PlayerAuthInput frame.
//! SyncedPlayerMovementSettings advertises this same maximum age to the
//! client, which replays the later inputs. Never infer a frame from a clock.
use std::collections::VecDeque;

pub(crate) const REWIND_HISTORY: usize = 40;

#[derive(Default)]
pub(super) struct History {
    frame: u64,
    submitted: VecDeque<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Correction {
    Replay { latest: bool },
    Reset,
    Stale,
}

impl History {
    /// A zero-only sender has no usable frame identity. Retain the ordinary
    /// MovePlayer path until the client supplies an actual advancing clock.
    pub(super) fn observe(&mut self, tick: u64) -> bool {
        if tick == 0 {
            return self.frame == 0;
        }
        if tick <= self.frame {
            return false;
        }
        self.frame = tick;
        true
    }

    pub(super) fn record(&mut self, tick: u64) {
        if self.submitted.len() == REWIND_HISTORY {
            self.submitted.pop_front();
        }
        self.submitted.push_back(tick);
    }

    pub(super) fn correction(&mut self, tick: u64) -> Correction {
        let Some(index) = self.submitted.iter().position(|t| *t == tick) else {
            return Correction::Stale;
        };
        // The core handles actions in order; older decisions cannot recur.
        self.submitted.drain(..=index);
        let latest = self.submitted.is_empty();
        if self.frame.saturating_sub(tick) < REWIND_HISTORY as u64 {
            Correction::Replay { latest }
        } else if latest {
            // No subsequent position superseded this expired prediction.
            Correction::Reset
        } else {
            Correction::Stale
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_ownership_expiry_and_reordering() {
        let mut h = History::default();
        assert!(h.observe(0));
        assert!(h.observe(0));
        assert!(h.observe(77));
        h.record(77);
        assert!(!h.observe(76));
        assert!(!h.observe(77));
        assert!(h.observe(78));
        h.record(78);
        assert!(h.observe(79)); // an idle input, not submitted to the core
        assert_eq!(h.correction(79), Correction::Stale);
        assert_eq!(h.correction(77), Correction::Replay { latest: false });
        assert_eq!(h.correction(77), Correction::Stale);
        assert_eq!(h.correction(78), Correction::Replay { latest: true });
        assert!(h.observe(80));
        h.record(80);
        assert!(h.observe(80 + REWIND_HISTORY as u64));
        assert_eq!(h.correction(80), Correction::Reset);
        assert_eq!(h.correction(80), Correction::Stale);
        for t in 200..300 {
            assert!(h.observe(t));
            h.record(t);
        }
        assert_eq!(h.submitted.len(), REWIND_HISTORY);
        assert_eq!(h.correction(200), Correction::Stale);
        assert_eq!(h.correction(299), Correction::Replay { latest: true });
    }
}

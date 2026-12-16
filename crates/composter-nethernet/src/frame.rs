//! NetherNet §6.1: fragments count down, never interleave on the ordered stream.
use bytes::{Bytes, BytesMut};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Reliable,
    Unreliable,
}

pub(crate) const MAX_MESSAGE: usize = 64 * 1024;
pub(crate) const MAX_PACKET: usize = (MAX_MESSAGE - 1) * 256;

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("expected a Bedrock batch")]
    InvalidBatch,
    #[error("packet exceeds the negotiated channel limit")]
    TooLarge,
    #[error("peer closed")]
    Closed,
    #[error("peer send queue full")]
    Full,
}

pub(crate) fn limit(mode: Delivery, message: usize) -> usize {
    (message - 1) * if mode == Delivery::Reliable { 256 } else { 1 }
}

pub(crate) fn split(data: Bytes, message: usize) -> VecDeque<Bytes> {
    let mut frames = VecDeque::new();
    let count = data.len().div_ceil(message - 1).max(1);
    for i in 0..count {
        let start = i * (message - 1);
        let end = (start + message - 1).min(data.len());
        let mut frame = BytesMut::with_capacity(end - start + 1);
        frame.extend_from_slice(&[(count - 1 - i) as u8]);
        frame.extend_from_slice(&data[start..end]);
        frames.push_back(frame.freeze());
    }
    frames
}

#[derive(Default)]
pub(crate) struct Reassembly {
    pending: Option<(u8, BytesMut)>,
}

impl Reassembly {
    pub(crate) fn push(&mut self, mode: Delivery, frame: &[u8]) -> Result<Option<Bytes>, ()> {
        if frame.len() > MAX_MESSAGE {
            return Err(());
        }
        let (&remaining, payload) = frame.split_first().ok_or(())?;
        if mode == Delivery::Unreliable {
            if remaining != 0 {
                return Err(());
            }
            return Ok(Some(Bytes::copy_from_slice(payload)));
        }
        let (expected, mut data) = self
            .pending
            .take()
            .unwrap_or_else(|| (remaining, BytesMut::new()));
        if remaining != expected || data.len() + payload.len() > MAX_PACKET {
            return Err(());
        }
        data.extend_from_slice(payload);
        if remaining == 0 {
            return Ok(Some(data.freeze()));
        }
        self.pending = Some((remaining - 1, data));
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Delivery::*;
    #[test]
    fn exact_boundaries_and_full_countdown() {
        for size in [0, 1, 4, 5, 8, 9, 1024] {
            let data = Bytes::from(vec![0x7d; size]);
            let pieces = split(data.clone(), 5);
            let mut rx = Reassembly::default();
            let count = pieces.len();
            for (i, frame) in pieces.into_iter().enumerate() {
                assert!(frame.len() <= 5);
                assert_eq!(usize::from(frame[0]), count - 1 - i);
                assert_eq!(
                    rx.push(Reliable, &frame),
                    Ok((i + 1 == count).then(|| data.clone()))
                );
            }
        }
    }

    #[test]
    fn loss_and_interleaving() {
        let mut rx = Reassembly::default();
        assert_eq!(rx.push(Reliable, &[2, 10]), Ok(None));
        assert_eq!(
            rx.push(Unreliable, &[0, 11]),
            Ok(Some(Bytes::from_static(&[11])))
        );
        assert!(rx.push(Reliable, &[0, 12]).is_err());
        assert_eq!(
            rx.push(Reliable, &[0, 13]),
            Ok(Some(Bytes::from_static(&[13])))
        );
        assert!(rx.push(Unreliable, &[1]).is_err());
        assert!(rx.push(Reliable, &[]).is_err());
        assert!(rx.push(Reliable, &vec![0; MAX_MESSAGE + 1]).is_err());
    }
}

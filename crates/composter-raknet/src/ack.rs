//! ACK / NACK records.
//!
//! ```text
//! header(1) = 0xC0 (ACK) | 0xA0 (NACK)
//! record_count(2 BE)
//! record*: 0x01 seq(3 LE)            single
//!          0x00 first(3) last(3)     inclusive range
//! ```

use thiserror::Error;

use crate::limits::MAX_ACK_EXPANSION;
use crate::wire::{MASK24, read_u24, write_u24};

pub const ACK_HEADER: u8 = 0xc0;
pub const NACK_HEADER: u8 = 0xa0;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AckError {
    #[error("truncated acknowledgement")]
    Truncated,
    #[error("range ends before it starts")]
    BadRange,
    #[error("acknowledgement expands to more than the allowed number of sequence numbers")]
    TooMany,
}

/// Decodes the body (after the header byte) into inclusive `(first, last)` ranges. The total
/// number of sequence numbers covered is limited by `MAX_ACK_EXPANSION`, so a hostile
/// `0..0xFFFFFF` range cannot cause large work downstream.
pub fn decode(b: &[u8]) -> Result<Vec<(u32, u32)>, AckError> {
    if b.len() < 2 {
        return Err(AckError::Truncated);
    }
    let count = usize::from(u16::from_be_bytes([b[0], b[1]]));
    let mut o = 2;
    let mut out = Vec::with_capacity(count.min(b.len() / 4));
    let mut total: u64 = 0;
    for _ in 0..count {
        let single = *b.get(o).ok_or(AckError::Truncated)? != 0;
        let (first, last, n) = if single {
            let s = b.get(o + 1..o + 4).ok_or(AckError::Truncated)?;
            (read_u24(s), read_u24(s), 4)
        } else {
            let s = b.get(o + 1..o + 7).ok_or(AckError::Truncated)?;
            (read_u24(s), read_u24(&s[3..]), 7)
        };
        if last < first {
            return Err(AckError::BadRange);
        }
        total += u64::from(last - first) + 1;
        if total > u64::from(MAX_ACK_EXPANSION) {
            return Err(AckError::TooMany);
        }
        out.push((first, last));
        o += n;
    }
    Ok(out)
}

/// Encodes `seqs` (any order, duplicates allowed) into one or more ACK/NACK datagrams, each at
/// most `max_len` bytes. Consecutive numbers (modulo 2^24 is not folded) become ranges.
pub fn encode(header: u8, seqs: &[u32], max_len: usize) -> Vec<Vec<u8>> {
    let mut sorted: Vec<u32> = seqs.iter().map(|s| s & MASK24).collect();
    sorted.sort_unstable();
    sorted.dedup();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for s in sorted {
        match ranges.last_mut() {
            Some((_, last)) if *last + 1 == s => *last = s,
            _ => ranges.push((s, s)),
        }
    }
    let mut out = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    let mut count: u16 = 0;
    let finish = |cur: &mut Vec<u8>, count: &mut u16, out: &mut Vec<Vec<u8>>| {
        if *count > 0 {
            cur[1..3].copy_from_slice(&count.to_be_bytes());
            out.push(std::mem::take(cur));
            *count = 0;
        }
    };
    for (first, last) in ranges {
        let rec = if first == last { 4 } else { 7 };
        if cur.is_empty() {
            cur.extend_from_slice(&[header, 0, 0]);
        } else if cur.len() + rec > max_len || count == u16::MAX {
            finish(&mut cur, &mut count, &mut out);
            cur.extend_from_slice(&[header, 0, 0]);
        }
        if first == last {
            cur.push(1);
            write_u24(&mut cur, first);
        } else {
            cur.push(0);
            write_u24(&mut cur, first);
            write_u24(&mut cur, last);
        }
        count += 1;
    }
    finish(&mut cur, &mut count, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(r: &[(u32, u32)]) -> Vec<u32> {
        r.iter().flat_map(|&(a, b)| a..=b).collect()
    }

    #[test]
    fn ranges_and_singles() {
        let d = encode(ACK_HEADER, &[5, 1, 2, 3, 9, 3, 7, 8], 1000);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0][0], ACK_HEADER);
        assert_eq!(&d[0][1..3], &[0, 3]);
        let r = decode(&d[0][1..]).unwrap();
        assert_eq!(r, vec![(1, 3), (5, 5), (7, 9)]);
        // wire check: first record is a range 1..3, second a single 5
        assert_eq!(&d[0][3..10], &[0, 1, 0, 0, 3, 0, 0]);
        assert_eq!(&d[0][10..14], &[1, 5, 0, 0]);
    }

    #[test]
    fn empty_encodes_nothing() {
        assert!(encode(ACK_HEADER, &[], 100).is_empty());
    }

    #[test]
    fn splits_across_datagrams_and_roundtrips() {
        let seqs: Vec<u32> = (0..500).map(|i| i * 2).collect(); // all singles
        let d = encode(NACK_HEADER, &seqs, 100);
        assert!(d.len() > 1);
        assert!(d.iter().all(|p| p.len() <= 100 && p[0] == NACK_HEADER));
        let mut got = Vec::new();
        for p in &d {
            got.extend(expand(&decode(&p[1..]).unwrap()));
        }
        assert_eq!(got, seqs);
    }

    #[test]
    fn hostile_input() {
        // 0..0xFFFFFF range
        let b = [0, 1, 0, 0, 0, 0, 0xff, 0xff, 0xff];
        assert_eq!(decode(&b), Err(AckError::TooMany));
        // inverted
        assert_eq!(
            decode(&[0, 1, 0, 9, 0, 0, 1, 0, 0]),
            Err(AckError::BadRange)
        );
        // count claims more than present
        assert_eq!(decode(&[0xff, 0xff, 1, 0, 0, 0]), Err(AckError::Truncated));
        assert_eq!(decode(&[0]), Err(AckError::Truncated));
        // many singles beyond the cap
        let mut big = vec![0x20, 0x01];
        big.truncate(2);
        let n = MAX_ACK_EXPANSION as usize + 1;
        big[..2].copy_from_slice(&(n as u16).to_be_bytes());
        for i in 0..n as u32 {
            big.push(1);
            write_u24(&mut big, i);
        }
        assert_eq!(decode(&big), Err(AckError::TooMany));
        // exactly at the cap is fine
        assert!(decode(&[0, 1, 0, 0, 0, 0, 0xff, 0x1f, 0]).is_ok());
    }

    #[test]
    fn max_range_boundary_is_exact() {
        // 0..=8191 is 8192 numbers: allowed; 0..=8192 is 8193: rejected.
        assert!(decode(&[0, 1, 0, 0, 0, 0, 0xff, 0x1f, 0]).is_ok());
        assert_eq!(
            decode(&[0, 1, 0, 0, 0, 0, 0x00, 0x20, 0]),
            Err(AckError::TooMany)
        );
    }
}

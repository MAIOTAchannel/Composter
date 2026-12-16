//! The 26.3 MessageSignatureCache belongs to one recipient and one play
//! listener. This is not the set of signatures that recipient may ACK.
use super::Arc;
use composter_java_protocol::packets::play::clientbound::PackedSignature;
use std::collections::VecDeque;

const CAPACITY: usize = 128;

#[derive(Default)]
pub(super) struct SignatureCache(Vec<Arc<[u8]>>);

impl SignatureCache {
    pub(super) fn pack(&self, signature: &[u8]) -> PackedSignature {
        match self.0.iter().position(|s| s.as_ref() == signature) {
            Some(id) => PackedSignature::Id(id as i32),
            None => PackedSignature::Full(signature.to_vec()),
        }
    }

    /// Pack the complete body against the OLD cache, then insert history and
    /// the new signature. Displaced slots are recycled after the new entries,
    /// except for signatures the packet itself already moves to the front.
    pub(super) fn publish(
        &mut self,
        seen: &[Arc<[u8]>],
        current: Arc<[u8]>,
    ) -> Vec<PackedSignature> {
        let packed = seen.iter().map(|s| self.pack(s)).collect();
        let mut pending: VecDeque<_> = seen.iter().cloned().collect();
        pending.push_back(current.clone());
        for index in 0..CAPACITY {
            let Some(entry) = pending.pop_back() else {
                break;
            };
            if index == self.0.len() {
                self.0.push(entry);
            } else {
                let old = std::mem::replace(&mut self.0[index], entry);
                if old != current && !seen.contains(&old) {
                    pending.push_front(old);
                }
            }
        }
        packed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn sample(id: i32) -> Arc<[u8]> {
        let mut value = [0; 256];
        value[..4].copy_from_slice(&id.to_be_bytes());
        Arc::from(value)
    }

    #[test]
    fn mixed_cache_stream_matches_the_26_3_oracle() {
        // docs/parity/network/ChatCacheProbe.java: every returned reference
        // and all 128 slots after each of 300 messages, including late joins.
        let mut cache = SignatureCache::default();
        let mut hash = Sha256::new();
        for i in 0..300 {
            let seen: Vec<_> = (0..i % 21)
                .map(|j| sample((i * 7 + j * 11) % 185))
                .collect();
            for entry in cache.publish(&seen, sample(i + 500)) {
                hash.update([match entry {
                    PackedSignature::Id(id) => id as u8,
                    PackedSignature::Full(_) => 255,
                }]);
            }
            assert!(cache.0.len() <= CAPACITY);
            for index in 0..CAPACITY {
                match cache.0.get(index) {
                    Some(sig) => hash.update(&sig[..4]),
                    None => hash.update((-1_i32).to_be_bytes()),
                }
            }
        }
        assert_eq!(
            hash.finalize()[..],
            [
                0x10, 0x08, 0x56, 0x1c, 0x78, 0x53, 0x5e, 0xcf, 0x56, 0x88, 0x4f, 0x79, 0x43, 0x74,
                0xad, 0x5a, 0xa4, 0x12, 0xbf, 0x70, 0x89, 0x79, 0xb6, 0xba, 0xcd, 0xc1, 0x12, 0x47,
                0x2d, 0x44, 0x17, 0xa3
            ]
        );
    }
}

//! Per-connection client-cache promises for request-mode columns and their sections.
//! Only data we have offered may be returned, and only once. Packet-level fallback
//! to uncached payloads keeps unacknowledged data bounded even for silent clients.
use composter_bedrock_protocol::packets::{
    ClientCacheBlobStatus, ClientCacheMissResponse, LevelChunk, SubChunk,
};
use std::collections::HashMap;

const MAX_BLOBS: usize = 256;
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct BlobCache {
    pending: HashMap<u64, Vec<u8>>,
    bytes: usize,
}

impl BlobCache {
    /// Stage the whole packet before replacing any part with a hash: if the
    /// budget is exhausted, no partial promises or unsent blobs are retained.
    fn offer<'a>(&mut self, parts: impl Iterator<Item = &'a [u8]>) -> Option<Vec<u64>> {
        let mut staged = HashMap::<u64, &'a [u8]>::new();
        let mut ids = Vec::new();
        let mut bytes = self.bytes;
        for data in parts {
            let hash = xxh64(data);
            if let Some(old) = self
                .pending
                .get(&hash)
                .map(Vec::as_slice)
                .or_else(|| staged.get(&hash).copied())
            {
                if old != data {
                    return None;
                }
            } else {
                bytes += data.len();
                if bytes > MAX_BYTES || staged.len() + self.pending.len() >= MAX_BLOBS {
                    return None;
                }
                staged.insert(hash, data);
            }
            ids.push(hash);
        }
        self.pending
            .extend(staged.into_iter().map(|(id, data)| (id, data.to_vec())));
        self.bytes = bytes;
        Some(ids)
    }

    pub(crate) fn column(&mut self, packet: &mut LevelChunk) {
        // Request-mode columns have just a biome blob and an inline border count.
        if !matches!(packet.payload.last(), Some(0)) || packet.sub_chunk_limit.is_none() {
            return;
        }
        let biomes = &packet.payload[..packet.payload.len() - 1];
        if let Some(ids) = self.offer(std::iter::once(biomes)) {
            packet.cache_enabled = true;
            packet.blob_hashes = ids;
            packet.payload = vec![0];
        }
    }

    pub(crate) fn sections(&mut self, packet: &mut SubChunk, lengths: &[usize]) {
        // Block actors are NOT part of the terrain hash. Send them inline, even
        // when the client already has this section's terrain.
        let parts = packet
            .entries
            .iter()
            .zip(lengths)
            .filter(|(_, length)| **length != 0)
            .map(|(entry, &length)| &entry.data.as_deref().unwrap()[..length]);
        if let Some(ids) = self.offer(parts) {
            packet.cache_enabled = true;
            let mut ids = ids.into_iter();
            for (entry, &length) in packet.entries.iter_mut().zip(lengths) {
                if length != 0 {
                    entry.blob_id = ids.next();
                    entry.data = Some(entry.data.as_mut().unwrap().split_off(length));
                }
            }
        }
    }

    fn take(&mut self, hash: u64) -> Option<Vec<u8>> {
        let data = self.pending.remove(&hash)?;
        self.bytes -= data.len();
        Some(data)
    }

    pub(crate) fn resolve(
        &mut self,
        status: &ClientCacheBlobStatus,
    ) -> Option<ClientCacheMissResponse> {
        let mut blobs = Vec::new();
        for &id in &status.missing {
            if let Some(data) = self.take(id) {
                blobs.push((id, data));
            }
        }
        for &id in &status.found {
            self.take(id);
        }
        (!blobs.is_empty()).then_some(ClientCacheMissResponse { blobs })
    }
}

// Seed-zero XXH64, as specified in Cyan4973/xxHash/doc/xxhash_spec.md.
// Bedrock's client re-hashes every returned blob before accepting it.
fn xxh64(bytes: &[u8]) -> u64 {
    const P1: u64 = 0x9e3779b185ebca87;
    const P2: u64 = 0xc2b2ae3d27d4eb4f;
    const P3: u64 = 0x165667b19e3779f9;
    const P4: u64 = 0x85ebca77c2b2ae63;
    const P5: u64 = 0x27d4eb2f165667c5;
    let round = |a: u64, word: u64| {
        a.wrapping_add(word.wrapping_mul(P2))
            .rotate_left(31)
            .wrapping_mul(P1)
    };
    let word = |part: &[u8]| u64::from_le_bytes(part.try_into().unwrap());
    let (stripes, stripes_rem) = bytes.as_chunks::<32>();
    let mut h = P5;
    if bytes.len() >= 32 {
        let mut lanes = [P1.wrapping_add(P2), P2, 0, P1.wrapping_neg()];
        for stripe in stripes {
            for (lane, part) in lanes.iter_mut().zip(stripe.as_chunks::<8>().0.iter()) {
                *lane = round(*lane, word(part));
            }
        }
        h = lanes
            .iter()
            .zip([1, 7, 12, 18])
            .fold(0u64, |sum, (x, n)| sum.wrapping_add(x.rotate_left(n)));
        for lane in lanes {
            h = (h ^ round(0, lane)).wrapping_mul(P1).wrapping_add(P4);
        }
    }
    h = h.wrapping_add(bytes.len() as u64);
    let (tail, mut rest) = stripes_rem.as_chunks::<8>();
    for part in tail {
        h = (h ^ round(0, word(part)))
            .rotate_left(27)
            .wrapping_mul(P1)
            .wrapping_add(P4);
    }
    if rest.len() >= 4 {
        h ^= u64::from(u32::from_le_bytes(rest[..4].try_into().unwrap())).wrapping_mul(P1);
        h = h.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        rest = &rest[4..];
    }
    for byte in rest {
        h = (h ^ u64::from(*byte).wrapping_mul(P5))
            .rotate_left(11)
            .wrapping_mul(P1);
    }
    h = (h ^ (h >> 33)).wrapping_mul(P2);
    h = (h ^ (h >> 29)).wrapping_mul(P3);
    h ^ (h >> 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_client_cache_hash_and_tail_vectors() {
        // Mojang/bedrock-protocol-docs additional_docs/ClientCacheMissResponsePacketValidation.md
        assert_eq!(
            xxh64(b"Hello_World_This_Is_A_Data_Blob!"),
            13304731967790798388
        );
        assert_eq!(xxh64(b""), 0xef46db3751d8e999);
        assert_eq!(xxh64(b"abc"), 0x44bc2cf5ad770999);
        assert_eq!(xxh64(b"hello"), 0x26c7827d889f6da3);
        assert_eq!(xxh64(b"123456789"), 0x8cb841db40e6ae83);
    }

    #[test]
    fn cache_unacknowledged_budget_and_acknowledgements_are_atomic() {
        let mut cache = BlobCache::default();
        let ids = cache
            .offer([b"a".as_slice(), b"b", b"a"].into_iter())
            .unwrap();
        assert_eq!(cache.bytes, 2);
        assert!(
            cache
                .offer([b"c".as_slice(), &vec![0; MAX_BYTES]].into_iter())
                .is_none()
        );
        assert_eq!(cache.bytes, 2);
        let status = ClientCacheBlobStatus {
            missing: vec![ids[0], ids[0], xxh64(b"c")],
            found: vec![ids[1]],
        };
        assert_eq!(
            cache.resolve(&status).unwrap().blobs,
            vec![(ids[0], vec![b'a'])]
        );
        assert!(cache.resolve(&status).is_none());
        assert_eq!(cache.bytes, 0);
    }
}

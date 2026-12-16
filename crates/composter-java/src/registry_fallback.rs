//! Administrator-supplied 26.3 registry data, used only when the client cannot
//! use the known core pack. The server does not fetch or ship a vanilla cache.
use composter_java_protocol::packets::{Packet, configuration::clientbound::RegistryData};
use composter_java_protocol::sync::registry_data_packets;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

fn decode(p: &Path) -> Option<(Vec<RegistryData>, [u8; 32])> {
    // The local cache has only registry_data bodies. Never accept packet IDs or
    // queue opaque bytes. Validate framing, canonical digest, key set and order.
    let mut file = std::fs::File::open(p).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut header = [0; 9];
    file.read_exact(&mut header).ok()?;
    if &header != b"MCSREG777" {
        return None;
    }
    fn number(f: &mut std::fs::File) -> Option<usize> {
        let mut buf = [0; 4];
        f.read_exact(&mut buf).ok()?;
        Some(u32::from_be_bytes(buf) as usize)
    }
    let layout = registry_data_packets();
    if number(&mut file)? != layout.len() {
        return None;
    }
    let mut remaining = 1024usize * 1024;
    let mut by_name = BTreeMap::new();
    for _ in 0..layout.len() {
        let len = number(&mut file)?;
        remaining = remaining.checked_sub(len)?;
        let mut bytes = vec![0; len];
        file.read_exact(&mut bytes).ok()?;
        let packet = RegistryData::from_body(&bytes).ok()?;
        if by_name
            .insert(packet.registry.as_str().to_owned(), packet)
            .is_some()
        {
            return None;
        }
    }
    if file.read(&mut [0]).ok()? != 0 {
        return None;
    }
    let mut digest = Sha256::new();
    let mut packets = Vec::with_capacity(layout.len());
    for expected in layout {
        let packet = by_name.remove(expected.registry.as_str())?;
        if packet.entries.len() != expected.entries.len()
            || packet
                .entries
                .iter()
                .zip(expected.entries.iter())
                .any(|(a, b)| a.id != b.id || a.data.is_none())
        {
            return None;
        }
        let body = packet.to_body().ok()?;
        digest.update((body.len() as u32).to_be_bytes());
        digest.update(body);
        packets.push(packet);
    }
    Some((packets, digest.finalize().into()))
}

// SHA-256 of length-prefixed bodies re-encoded in network registry order.
// composter-nbt uses sorted compound keys. The vanilla JVM's iteration order differs
// between runs (biomes, dimension types and timelines), but these data do not.
const V777: [u8; 32] = [
    198, 91, 143, 86, 123, 47, 182, 62, 8, 178, 248, 148, 80, 68, 184, 247, 176, 49, 254, 212, 10,
    241, 225, 44, 255, 143, 28, 154, 182, 22, 168, 179,
];

pub(crate) async fn load(
    config: &crate::JavaConfig,
) -> Result<Option<Vec<RegistryData>>, crate::StartError> {
    let Some(path) = config.registry_fallback_file.clone() else {
        return Ok(None);
    };
    let verified = tokio::task::spawn_blocking(move || {
        let (packets, digest) = decode(&path)?;
        (digest == V777).then_some(packets)
    })
    .await
    .ok()
    .flatten();
    verified.map(Some).ok_or(crate::StartError::InvalidConfig(
        "java.registry_fallback_file must be a complete verified 26.3 registry cache",
    ))
}

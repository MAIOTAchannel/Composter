//! Builds the configuration-phase synchronization packets from the generated tables.
//!
//! We negotiate the vanilla known pack (`minecraft:core`, version [`crate::VERSION_NAME`]).
//! If the client answers with exactly that pack, registry entries are sent *without* data
//! (`RegistryData` entries with `data: None`); the client loads them from its own copy.
//! Otherwise the frontend must provide complete inline data from an opt-in, verified
//! local registry cache or refuse the connection. Never use ID-only entries on mismatch.

use crate::codec::Identifier;
use crate::generated::{registries, tags};
use crate::packets::KnownPack;
use crate::packets::configuration::clientbound::{
    RegistryData, RegistryEntry, RegistryTags, SelectKnownPacks, TagList, UpdateTags,
};

/// The `select_known_packs` request to send first.
pub fn known_packs_request() -> SelectKnownPacks {
    SelectKnownPacks {
        packs: vec![KnownPack::vanilla_core()],
    }
}

/// One `registry_data` packet per synchronized registry, in vanilla order, entries without
/// inline data. Entry order = network id.
pub fn registry_data_packets() -> Vec<RegistryData> {
    registries::SYNCHRONIZED_REGISTRIES
        .iter()
        .map(|r| RegistryData {
            registry: Identifier::new_unchecked(r.id),
            entries: r
                .entries
                .iter()
                .map(|e| RegistryEntry {
                    id: Identifier::new_unchecked(*e),
                    data: None,
                })
                .collect(),
        })
        .collect()
}

/// The `update_tags` packet with every tag vanilla sends (static registries and the
/// synchronized registries' tags).
pub fn update_tags_packet() -> UpdateTags {
    UpdateTags {
        registries: tags::TAGS
            .iter()
            .map(|r| RegistryTags {
                registry: Identifier::new_unchecked(r.registry),
                tags: r
                    .tags
                    .iter()
                    .map(|t| TagList {
                        name: Identifier::new_unchecked(t.name),
                        ids: t.ids.iter().map(|id| i32::from(*id)).collect(),
                    })
                    .collect(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{Decode, Encode};
    use crate::packets::Packet;

    #[test]
    fn registry_packets_roundtrip_and_are_complete() {
        let packets = registry_data_packets();
        assert_eq!(packets.len(), registries::SYNCHRONIZED_REGISTRIES.len());
        for p in &packets {
            let body = p.to_body().unwrap();
            assert_eq!(&RegistryData::from_body(&body).unwrap(), p);
            assert!(p.entries.iter().all(|e| e.data.is_none()));
        }
        let dim = packets
            .iter()
            .find(|p| p.registry.as_str() == "minecraft:dimension_type")
            .unwrap();
        assert_eq!(
            dim.entries[registries::dimension_type::OVERWORLD as usize]
                .id
                .as_str(),
            "minecraft:overworld"
        );
        assert!(
            packets
                .iter()
                .any(|p| p.registry.as_str() == "minecraft:worldgen/biome")
        );
    }

    #[test]
    fn tags_packet_roundtrip_and_resolves() {
        let p = update_tags_packet();
        let body = p.encode_to_vec().unwrap();
        assert_eq!(UpdateTags::decode_exact(&body).unwrap(), p);
        assert!(
            p.registries
                .iter()
                .any(|r| r.registry.as_str() == "minecraft:block")
        );
        // every id is a valid index into its registry's entry list for synchronized registries
        for r in &p.registries {
            if let Some(sync) = registries::SYNCHRONIZED_REGISTRIES
                .iter()
                .find(|s| s.id == r.registry.as_str())
            {
                for t in &r.tags {
                    assert!(t.ids.iter().all(|i| (*i as usize) < sync.entries.len()));
                }
            }
        }
    }

    #[test]
    fn known_pack_wire() {
        assert!(known_packs_request().packs[0] == KnownPack::vanilla_core());
        assert_eq!(known_packs_request().packs[0].version, "26.3");
    }
}

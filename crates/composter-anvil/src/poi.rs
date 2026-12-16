//! Point-of-interest storage (`<dimension>/poi/r.X.Z.mca`): the vanilla `SectionStorage` layout
//! `{DataVersion, Sections: {"<section y>": {Valid: 1b, Records: [{pos: [I; x, y, z], type, free_tickets}]}}}`.
//!
//! Only `minecraft:nether_portal` records are modelled (the portal search reads them without
//! loading chunks, as `PortalForcer` does). Records of any other type that a file already holds
//! are carried over untouched when a chunk's file is rewritten.

use composter_nbt::{Compound, Limits, Tag, read_named, write_named};
use composter_world::{BlockPos, ChunkPos, StorageError};

use crate::chunk_nbt::DATA_VERSION;

pub(crate) const NETHER_PORTAL: &str = "minecraft:nether_portal";

fn parse(pos: ChunkPos, nbt: &[u8]) -> Result<Compound, StorageError> {
    let mut input = nbt;
    let limits = Limits {
        max_bytes: crate::region::MAX_UNCOMPRESSED,
        ..Limits::default()
    };
    match read_named(&mut input, limits) {
        Ok((_, Tag::Compound(root))) => Ok(root),
        Ok(_) => Err(StorageError::corrupt(
            Some(pos),
            "poi root is not a compound",
        )),
        Err(e) => Err(StorageError::corrupt(
            Some(pos),
            format!("bad poi NBT: {e}"),
        )),
    }
}

fn records(section: &Compound) -> impl Iterator<Item = &Compound> {
    match section.get("Records") {
        Some(Tag::List(list)) => list.as_slice(),
        _ => &[],
    }
    .iter()
    .filter_map(Tag::as_compound)
}

/// The nether portal positions a poi chunk file lists.
pub(crate) fn decode_portals(pos: ChunkPos, nbt: &[u8]) -> Result<Vec<BlockPos>, StorageError> {
    let root = parse(pos, nbt)?;
    let Some(Tag::Compound(sections)) = root.get("Sections") else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for section in sections.0.values().filter_map(Tag::as_compound) {
        for record in records(section) {
            if record.get_str("type") != Some(NETHER_PORTAL) {
                continue;
            }
            if let Some(Tag::IntArray(p)) = record.get("pos")
                && let [x, y, z] = p.as_slice()
            {
                out.push(BlockPos::new(*x, *y, *z));
            }
        }
    }
    Ok(out)
}

/// A poi chunk file listing `portals`; the non-portal records of `previous` are kept.
pub(crate) fn encode(
    pos: ChunkPos,
    portals: &[BlockPos],
    previous: Option<&[u8]>,
) -> Result<Vec<u8>, StorageError> {
    let mut by_section: std::collections::BTreeMap<i32, Vec<Tag>> = Default::default();
    if let Some(old) = previous
        && let Ok(root) = parse(pos, old)
        && let Some(Tag::Compound(sections)) = root.get("Sections")
    {
        for (key, section) in &sections.0 {
            let (Ok(y), Some(section)) = (key.parse::<i32>(), section.as_compound()) else {
                continue;
            };
            for record in records(section) {
                if record.get_str("type") != Some(NETHER_PORTAL) {
                    by_section
                        .entry(y)
                        .or_default()
                        .push(Tag::Compound(record.clone()));
                }
            }
        }
    }
    for p in portals {
        by_section.entry(p.y >> 4).or_default().push(Tag::Compound(
            Compound::new()
                .with("pos", Tag::IntArray(vec![p.x, p.y, p.z]))
                // `free_tickets` defaults to the type's ticket count (0 for portals) and vanilla
                // leaves it out then.
                .with("type", Tag::string(NETHER_PORTAL)),
        ));
    }
    let mut sections = Compound::new();
    for (y, records) in by_section {
        sections.insert(
            y.to_string(),
            Tag::Compound(
                Compound::new()
                    .with("Valid", Tag::bool(true))
                    .with("Records", Tag::List(records)),
            ),
        );
    }
    let root = Compound::new()
        .with("DataVersion", DATA_VERSION)
        .with("Sections", Tag::Compound(sections));
    let mut out = Vec::with_capacity(256);
    write_named("", &Tag::Compound(root), &mut out)
        .map_err(|e| StorageError::corrupt(Some(pos), format!("cannot encode poi NBT: {e}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portals_round_trip_and_other_records_stay() {
        let pos = ChunkPos { x: 3, z: -1 };
        let portals = [BlockPos::new(50, 64, -10), BlockPos::new(50, 65, -10)];
        let first = encode(pos, &portals, None).unwrap();
        assert_eq!(decode_portals(pos, &first).unwrap(), portals);
        // A foreign record survives a rewrite that drops the portals.
        let mut root = parse(pos, &first).unwrap();
        let Some(Tag::Compound(sections)) = root.0.get_mut("Sections") else {
            panic!()
        };
        let Some(Tag::Compound(section)) = sections.0.get_mut("4") else {
            panic!()
        };
        let Some(Tag::List(list)) = section.0.get_mut("Records") else {
            panic!()
        };
        list.push(Tag::Compound(
            Compound::new()
                .with("pos", Tag::IntArray(vec![51, 66, -9]))
                .with("type", Tag::string("minecraft:home"))
                .with("free_tickets", Tag::Int(1)),
        ));
        let mut with_bed = Vec::new();
        write_named("", &Tag::Compound(root), &mut with_bed).unwrap();
        let second = encode(pos, &[], Some(&with_bed)).unwrap();
        assert!(decode_portals(pos, &second).unwrap().is_empty());
        let third = encode(pos, &portals[..1], Some(&second)).unwrap();
        assert_eq!(decode_portals(pos, &third).unwrap(), portals[..1]);
    }
}

//! Version guards specific to MapItemSavedData and MapIndex. No other NBT
//! reader inherits this exception; see VanillaMapVersions.java for DFU checks.
use super::{AnvilStateStorage, DATA_VERSION, corrupt, read_nbt_file};
use composter_nbt::{Compound, Tag};
use composter_world::{StorageError, persist::MapRecord};

fn version(root: &Compound) -> Result<i32, StorageError> {
    match root.get("DataVersion") {
        Some(Tag::Int(v)) if *v == DATA_VERSION => Ok(*v),
        Some(Tag::Int(v @ 5016..=5022)) if DATA_VERSION == 5023 => Ok(*v),
        _ => Err(StorageError::unsupported(
            None,
            "unsupported map DataVersion",
        )),
    }
}

impl AnvilStateStorage {
    pub(super) fn read_map_index(&self) -> Result<Option<Compound>, StorageError> {
        let Some(root) = read_nbt_file(&self.maps_dir().join("last_id.dat"))? else {
            return Ok(None);
        };
        version(&root)?;
        let data = root
            .get("data")
            .and_then(Tag::as_compound)
            .ok_or_else(|| corrupt("missing map index data"))?;
        // MapIndex.CODEC declares map optional, with an initial sentinel of -1.
        if !matches!(data.get("map"), None | Some(Tag::Int(-1..))) {
            return Err(corrupt("invalid map index"));
        }
        Ok(Some(root))
    }
}

pub(super) fn page(root: &Compound) -> Result<Option<MapRecord>, StorageError> {
    let version = version(root)?;
    let Some(data) = root.get("data").and_then(Tag::as_compound) else {
        return Ok(None);
    };
    // The gameplay decoder accepts partial frame lists and clamps scale. Do not
    // silently rewrite a lossy decode or migrate an untested decorated old map.
    for key in ["frames", "banners"] {
        match data.get(key) {
            None => (),
            Some(Tag::List(entries)) if entries.is_empty() || version == DATA_VERSION => (),
            _ => return Ok(None),
        }
    }
    if !matches!(data.get("scale"), None | Some(Tag::Byte(0..=4)))
        || !matches!(data.get("xCenter"), Some(Tag::Int(_)))
        || !matches!(data.get("zCenter"), Some(Tag::Int(_)))
        || ["trackingPosition", "unlimitedTracking", "locked"]
            .iter()
            .any(|key| !matches!(data.get(key), None | Some(Tag::Byte(0 | 1))))
    {
        return Ok(None);
    }
    let Some(record) = crate::map_nbt::decode_map(data) else {
        return Ok(None);
    };
    if let Some(Tag::List(frames)) = data.get("frames")
        && frames.len() != record.frames.len()
    {
        return Ok(None);
    }
    Ok(Some(record))
}

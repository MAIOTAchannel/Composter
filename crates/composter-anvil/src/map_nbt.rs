//! Maps <-> `data/minecraft/maps/<id>.dat` and `data/minecraft/maps/last_id.dat`.
//!
//! 26.3 stores every map as its own saved-data file (`MapItemSavedData.type`, the data id
//! `maps/<id>`) and the highest id handed out in `maps/last_id` (`MapIndex`, key `map`). Both
//! files are `{data: {...}, DataVersion}` compounds like the other saved data.

use composter_nbt::{Compound, Tag};
use composter_world::persist::{MapFrameRecord, MapRecord};

use crate::item_nbt::int_of;

pub(crate) const COLORS: usize = 128 * 128;

fn flag(c: &Compound, key: &str, default: bool) -> bool {
    c.get(key).and_then(int_of).map_or(default, |v| v != 0)
}

/// The `data` compound of `maps/<id>.dat`; `None` when it has no usable colours or centre (the
/// file is then left alone and the map is not loaded).
pub(crate) fn decode_map(data: &Compound) -> Option<MapRecord> {
    let colors = match data.get("colors")? {
        Tag::ByteArray(bytes) if bytes.len() == COLORS => bytes.iter().map(|b| *b as u8).collect(),
        _ => return None,
    };
    let frames = match data.get("frames") {
        Some(Tag::List(list)) => list
            .iter()
            .filter_map(|entry| {
                let entry = entry.as_compound()?;
                let Some(Tag::IntArray(pos)) = entry.get("pos") else {
                    return None;
                };
                let [x, y, z] = pos[..] else {
                    return None;
                };
                Some(MapFrameRecord {
                    pos: [x, y, z],
                    rotation: entry.get("rotation").and_then(int_of)? as i32,
                    entity_id: entry.get("entity_id").and_then(int_of)? as i32,
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    let banners = match data.get("banners") {
        Some(Tag::List(list)) => list.clone(),
        _ => Vec::new(),
    };
    Some(MapRecord {
        dimension: data.get_str("dimension")?.to_string(),
        x_center: data.get("xCenter").and_then(int_of)? as i32,
        z_center: data.get("zCenter").and_then(int_of)? as i32,
        scale: (data.get("scale").and_then(int_of).unwrap_or(0) as i32).clamp(0, 4) as i8,
        colors,
        tracking_position: flag(data, "trackingPosition", true),
        unlimited_tracking: flag(data, "unlimitedTracking", false),
        locked: flag(data, "locked", false),
        banners,
        frames,
    })
}

/// Writes `record` into the `data` compound (keys of `MapItemSavedData.CODEC`).
pub(crate) fn encode_map(data: &mut Compound, record: &MapRecord) {
    data.insert("dimension", record.dimension.as_str());
    data.insert("xCenter", record.x_center);
    data.insert("zCenter", record.z_center);
    data.insert("scale", record.scale);
    data.insert(
        "colors",
        Tag::ByteArray(record.colors.iter().map(|b| *b as i8).collect()),
    );
    data.insert("trackingPosition", record.tracking_position);
    data.insert("unlimitedTracking", record.unlimited_tracking);
    data.insert("locked", record.locked);
    data.insert("banners", Tag::List(record.banners.clone()));
    data.insert(
        "frames",
        Tag::List(
            record
                .frames
                .iter()
                .map(|frame| {
                    Tag::Compound(
                        Compound::new()
                            .with("entity_id", frame.entity_id)
                            .with("pos", Tag::IntArray(frame.pos.to_vec()))
                            .with("rotation", frame.rotation),
                    )
                })
                .collect(),
        ),
    );
}

/// The `map` field of `maps/last_id.dat`.
pub(crate) fn decode_last_id(data: &Compound) -> Option<i32> {
    let id = data.get("map").and_then(int_of)? as i32;
    (id >= 0).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> MapRecord {
        let mut colors = vec![0u8; COLORS];
        colors[0] = 4;
        colors[COLORS - 1] = 255;
        MapRecord {
            dimension: "minecraft:overworld".into(),
            x_center: 64,
            z_center: -192,
            scale: 2,
            colors,
            tracking_position: true,
            unlimited_tracking: false,
            locked: true,
            banners: Vec::new(),
            frames: vec![MapFrameRecord {
                pos: [3, 70, -4],
                rotation: 180,
                entity_id: 12,
            }],
        }
    }

    #[test]
    fn a_map_survives_encoding() {
        let mut data = Compound::new();
        encode_map(&mut data, &record());
        assert_eq!(decode_map(&data), Some(record()));
    }

    #[test]
    fn a_map_without_exactly_one_page_of_colours_is_rejected() {
        let mut data = Compound::new();
        encode_map(&mut data, &record());
        data.insert("colors", Tag::ByteArray(vec![0; 10]));
        assert_eq!(decode_map(&data), None);
    }

    #[test]
    fn last_id_needs_a_non_negative_number() {
        assert_eq!(decode_last_id(&Compound::new().with("map", 5)), Some(5));
        assert_eq!(decode_last_id(&Compound::new().with("map", -1)), None);
        assert_eq!(decode_last_id(&Compound::new()), None);
    }
}

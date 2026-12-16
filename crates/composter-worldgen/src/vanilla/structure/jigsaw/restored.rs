//! The height reserved by a jigsaw expansion belongs to layout time only.
//! PoolElementStructurePiece deserialization instead gets its bounding box
//! from the saved pool element, position and rotation.

use super::{
    BoundingBox, Element, HashMap, OnceLock, Rotation, Tags, Value, WorldgenData, json_to_nbt,
    parse_element, template,
};
use composter_nbt::{Compound, Tag};

struct PoolRow {
    source: &'static Value,
    parsed: OnceLock<(Tag, Element)>,
}

/// Match the complete element to the embedded vanilla pool rather than
/// passing names or paths supplied by an arbitrary save to the template reader.
fn known_element(saved: &Tag) -> Option<&'static Element> {
    type PoolIndex = HashMap<&'static str, Vec<PoolRow>>;
    static KNOWN: OnceLock<PoolIndex> = OnceLock::new();
    let location = saved.as_compound()?.get_str("location").unwrap_or("");
    let index = KNOWN.get_or_init(|| {
        let data = WorldgenData::embedded();
        let mut index = PoolIndex::new();
        for id in data.ids("template_pool") {
            let Some(pool) = data.get("template_pool", &id) else {
                continue;
            };
            for row in pool["elements"].as_array().into_iter().flatten() {
                let Some(element) = row.get("element") else {
                    continue;
                };
                index
                    .entry(element["location"].as_str().unwrap_or(""))
                    .or_default()
                    .push(PoolRow { source: element, parsed: OnceLock::new() });
            }
        }
        index
    });
    index.get(location)?.iter().find_map(|row| {
        let (canonical, element) = row.parsed.get_or_init(|| {
            let tags = Tags::new(WorldgenData::embedded());
            (json_to_nbt(row.source), parse_element(row.source, None, &tags))
        });
        (canonical == saved).then_some(element)
    })
}

fn restored_box(piece: &Compound) -> Option<BoundingBox> {
    if piece.get_str("id")? != "minecraft:jigsaw" {
        return None;
    }
    let at = (
        piece.get_i32("PosX")?,
        piece.get_i32("PosY")?,
        piece.get_i32("PosZ")?,
    );
    if at.0.unsigned_abs() > 30_001_024
        || at.1.unsigned_abs() > 4096
        || at.2.unsigned_abs() > 30_001_024
    {
        return None;
    }
    let name = piece.get_str("rotation")?;
    let rotation = Rotation::ALL.into_iter().find(|r| r.name() == name)?;
    let element = known_element(piece.get("pool_element")?)?;
    element.bounding_box(at, rotation)
}

/// Reconstruct only known padding in a loaded in-memory copy; do not
/// normalize fresh starts or replace unrecognized/foreign piece metadata.
/// Returns the number of boxes whose upper Y was restored.
pub fn restore_loaded_bounds(structures: &mut Compound) -> usize {
    if !template::available() {
        return 0;
    }
    let Some(Tag::Compound(starts)) = structures.0.get_mut("starts") else {
        return 0;
    };
    let mut changed = 0;
    for (id, start) in &mut starts.0 {
        let Tag::Compound(start) = start else {
            continue;
        };
        if start.get_str("id") != Some(id.as_str()) || !id.starts_with("minecraft:") {
            continue;
        }
        let Some(def) = WorldgenData::embedded().get("structure", id) else {
            continue;
        };
        if def["type"] != "minecraft:jigsaw" || def["use_expansion_hack"] != true {
            continue;
        }
        let Some(Tag::List(pieces)) = start.0.get_mut("Children") else {
            continue;
        };
        for piece in pieces {
            let Tag::Compound(piece) = piece else {
                continue;
            };
            let Some(bb) = restored_box(piece) else {
                continue;
            };
            let Some(Tag::IntArray(saved)) = piece.0.get_mut("BB") else {
                continue;
            };
            if saved.len() == 6
                && saved[4] > bb.max_y
                && saved[..4] == [bb.min_x, bb.min_y, bb.min_z, bb.max_x]
                && saved[5] == bb.max_z
            {
                saved[4] = bb.max_y;
                changed += 1;
            }
        }
    }
    changed
}

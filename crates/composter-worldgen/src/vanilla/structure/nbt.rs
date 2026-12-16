//! The Java `structures` compound of a chunk (`starts` + `References`).

use composter_nbt::{Compound, Tag};

use super::bbox::BoundingBox;
use super::start::{Piece, PieceData, StructureStart, TKind};

fn bb_tag(bb: &BoundingBox) -> Tag {
    Tag::IntArray(vec![bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z])
}

fn piece_tag(p: &Piece, clip: Option<&BoundingBox>) -> Compound {
    let mut c = Compound::new().with("id", Tag::string(p.ty)).with("GD", p.depth).with("BB", bb_tag(&p.bb));
    match &p.data {
        PieceData::Jigsaw(j) => {
            // `StructurePiece.addAdditionalSaveData`: a jigsaw piece has no orientation.
            c.insert("O", -1i32);
            super::jigsaw::piece_nbt(j, &mut c)
        }
        PieceData::Legacy(l) => {
            c.insert("O", l.frame().orientation.map_or(-1, |d| d.data2d()));
            if let Some(writable) = clip {
                l.save_placed(&mut c, writable);
            } else {
                l.save(&mut c);
            }
        }
        PieceData::Template(t) => {
            c.insert("O", 2i32);
            c.insert("TPX", t.pos.0);
            c.insert("TPY", t.pos.1);
            c.insert("TPZ", t.pos.2);
            c.insert("Template", Tag::string(t.template.clone()));
            match &t.kind {
                TKind::Igloo => {
                    c.insert("Rot", Tag::string(t.rot.name()));
                }
                TKind::Shipwreck { beached, height_adjusted } => {
                    c.insert("Rot", Tag::string(t.rot.name()));
                    c.insert("isBeached", Tag::bool(*beached));
                    c.insert("height_adjusted", Tag::bool(*height_adjusted));
                }
                TKind::OceanRuin { cold, large, integrity } => {
                    c.insert("Rot", Tag::string(t.rot.name()));
                    c.insert("Integrity", *integrity);
                    c.insert("BiomeType", Tag::string(if *cold { "COLD" } else { "WARM" }));
                    c.insert("IsLarge", Tag::bool(*large));
                }
                TKind::EndCity { overwrite } => {
                    // EndCityPiece.makeLocation restores the folder on load.
                    let name = t.template.strip_prefix(super::end_city::PREFIX).unwrap_or(&t.template);
                    c.insert("Template", Tag::string(name.to_owned()));
                    c.insert("Rot", Tag::string(t.rot.name()));
                    c.insert("OW", Tag::bool(*overwrite));
                }
                TKind::NetherFossil => {
                    c.insert("Rot", Tag::string(t.rot.name()));
                }
                TKind::Mansion => {
                    // The mansion saves the bare template name (`makeLocation` adds the prefix).
                    let name = t.template.strip_prefix(super::mansion::PREFIX).unwrap_or(&t.template);
                    c.insert("Template", Tag::string(name));
                    c.insert("Rot", Tag::string(t.rot.name()));
                    c.insert("Mi", Tag::string(t.mirror.name()));
                }
                TKind::RuinedPortal { placement, props } => {
                    c.insert("Rotation", Tag::string(t.rot.name()));
                    c.insert("Mirror", Tag::string(t.mirror.name()));
                    c.insert("VerticalPlacement", Tag::string(placement.name()));
                    c.insert(
                        "Properties",
                        Compound::new()
                            .with("cold", Tag::bool(props.cold))
                            .with("mossiness", props.mossiness)
                            .with("air_pocket", Tag::bool(props.air_pocket))
                            .with("overgrown", Tag::bool(props.overgrown))
                            .with("vines", Tag::bool(props.vines))
                            .with("replace_with_blackstone", Tag::bool(props.replace_with_blackstone)),
                    );
                }
            }
        }
    }
    c
}

pub fn start_tag(s: &StructureStart, references: i32) -> Compound {
    start_in_clip(s, references, None)
}

fn start_in_clip(s: &StructureStart, references: i32, clip: Option<&BoundingBox>) -> Compound {
    Compound::new()
        .with("id", Tag::string(s.id.clone()))
        .with("ChunkX", s.chunk.0)
        .with("ChunkZ", s.chunk.1)
        .with("references", references)
        .with("Children", Tag::List(s.pieces.iter().map(|p| Tag::Compound(piece_tag(p, clip))).collect()))
}

fn chunk_long(x: i32, z: i32) -> i64 {
    i64::from(x as u32) | (i64::from(z as u32) << 32)
}

/// The `structures` compound of chunk `(cx, cz)` given every start that touches it.
pub fn structures_tag(cx: i32, cz: i32, starts: &[std::sync::Arc<StructureStart>]) -> Compound {
    structures_with_references(cx, cz, starts, starts, None)
}

pub(super) fn structures_with_references(
    cx: i32,
    cz: i32,
    starts: &[std::sync::Arc<StructureStart>],
    referenced: &[std::sync::Arc<StructureStart>],
    clip: Option<&BoundingBox>,
) -> Compound {
    let mut start_tags = Compound::new();
    for s in starts {
        if !s.pieces.is_empty() && s.chunk == (cx, cz) {
            start_tags.insert(s.id.clone(), Tag::Compound(start_in_clip(s, 0, clip)));
        }
    }
    let mut refs: std::collections::BTreeMap<String, Vec<i64>> = Default::default();
    for s in referenced {
        if !s.pieces.is_empty() {
            refs.entry(s.id.clone()).or_default().push(chunk_long(s.chunk.0, s.chunk.1));
        }
    }
    let mut references = Compound::new();
    for (id, v) in refs {
        references.insert(id, Tag::LongArray(v));
    }
    Compound::new().with("starts", start_tags).with("References", references)
}

/// Read the exact starts referenced by the resident chunk. No implicit
/// loads, scans or generator calls. An incomplete view requests fallback.
pub fn loaded_starts<'a>(
    cx: i32,
    cz: i32,
    read: impl Fn(i32, i32) -> Option<&'a Compound>,
) -> Option<Vec<composter_world::StructureStartInfo>> {
    let references = read(cx, cz)?.get("References")?.as_compound()?;
    let mut starts = Vec::new();
    for (id, refs) in &references.0 {
        let Tag::LongArray(owners) = refs else {
            return None;
        };
        if owners.len() > 17 * 17
            || !id.starts_with("minecraft:")
            || crate::vanilla::data::WorldgenData::embedded().get("structure", id).is_none()
        {
            return None;
        }
        for &owner in owners {
            let (sx, sz) = (owner as i32, (owner >> 32) as i32);
            if cx.abs_diff(sx) > 8 || cz.abs_diff(sz) > 8 {
                return None;
            }
            let start = read(sx, sz)?
                .get("starts")?
                .as_compound()?
                .get(id)?
                .as_compound()?;
            if start.get_str("id") != Some(id.as_str())
                || start.get_i32("ChunkX") != Some(sx)
                || start.get_i32("ChunkZ") != Some(sz)
            {
                return None;
            }
            let Tag::List(children) = start.get("Children")? else {
                return None;
            };
            let mut pieces = Vec::with_capacity(children.len());
            for child in children {
                let Tag::IntArray(bb) = child.as_compound()?.get("BB")? else {
                    return None;
                };
                let b: [i32; 6] = bb.as_slice().try_into().ok()?;
                if (0..3).any(|i| b[i] > b[i + 3]) {
                    return None;
                }
                pieces.push(b);
            }
            let mut bounds = *pieces.first()?;
            for b in &pieces[1..] {
                for i in 0..3 {
                    bounds[i] = bounds[i].min(b[i]);
                    bounds[i + 3] = bounds[i + 3].max(b[i + 3]);
                }
            }
            starts.push(composter_world::StructureStartInfo {
                id: id.clone(),
                bounds,
                pieces,
            });
        }
    }
    Some(starts)
}

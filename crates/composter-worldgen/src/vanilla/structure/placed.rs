//! Complete a pending flag only when an actual generated tile is available.
//! A FULL start does not imply every distant part of it has been processed.

use composter_nbt::{Compound, Tag};

use super::{bbox::BoundingBox, fortress, legacy::{Dir, Frame}, stronghold};

pub(crate) fn chest_marker(tag: &Compound) -> Option<&'static str> {
    if tag.get_str("id")? != "minecraft:chest" {
        return None;
    }
    match tag.get_str("LootTable")? {
        fortress::LOOT => Some(fortress::LOOT),
        stronghold::CORRIDOR_LOOT => Some(stronghold::CORRIDOR_LOOT),
        _ => None,
    }
}

fn frame(piece: &Compound) -> Option<Frame> {
    let Tag::IntArray(bounds) = piece.get("BB")? else { return None };
    let [x, y, z, u, v, w]: [i32; 6] = bounds.as_slice().try_into().ok()?;
    if x > u || y > v || z > w || bounds.iter().any(|c| c.unsigned_abs() > 30_001_024) {
        return None;
    }
    let o = piece.get_i32("O")?;
    if !(0..=3).contains(&o) {
        return None;
    }
    Some(Frame::new(BoundingBox::new(x, y, z, u, v, w), Some(Dir::from_data2d(o)), 0))
}

fn observed<'a>(
    id: &str,
    piece: &Compound,
    read: &impl Fn(i32, i32) -> Option<&'a [Compound]>,
    adjacent: &impl Fn(composter_world::BlockPos, &str) -> bool,
) -> Option<(&'static str, bool)> {
    let ty = piece.get_str("id")?;
    let (key, done, local, expected) = match (id, ty) {
        ("minecraft:fortress", "minecraft:nesclt") => ("Chest", false, fortress::LEFT_CHEST, fortress::LOOT),
        ("minecraft:fortress", "minecraft:nescrt") => ("Chest", false, fortress::RIGHT_CHEST, fortress::LOOT),
        ("minecraft:fortress", "minecraft:nemt") => ("Mob", true, fortress::BLAZE_SPAWNER, "minecraft:blaze"),
        ("minecraft:stronghold", "minecraft:shcc") =>
            ("Chest", true, stronghold::CORRIDOR_CHEST, stronghold::CORRIDOR_LOOT),
        ("minecraft:stronghold", "minecraft:shpr") =>
            ("Mob", true, stronghold::SILVERFISH_SPAWNER, "minecraft:silverfish"),
        ("minecraft:mineshaft" | "minecraft:mineshaft_mesa", "minecraft:mscorridor")
            if piece.get("sc") == Some(&Tag::Byte(1)) =>
            ("hps", true, (1, 0, 0), "minecraft:cave_spider"),
        _ => return None,
    };
    if piece.get(key)? != &Tag::bool(!done) {
        return None;
    }
    let f = frame(piece)?;
    let present = |(x, y, z)| {
        let (a, b, c) = f.world_pos(x, y, z);
        if !f.bb.contains(a, b, c) {
            return false;
        }
        let Some(tags) = read(a >> 4, c >> 4) else {
            return key == "Chest" && adjacent(composter_world::BlockPos::new(a, b, c), expected);
        };
        tags.iter().any(|t| {
            if t.get_i32("x") != Some(a) || t.get_i32("y") != Some(b) || t.get_i32("z") != Some(c) {
                return false;
            }
            if key == "Chest" {
                t.get_str("id") == Some("minecraft:chest") && t.get_str("LootTable") == Some(expected)
            } else {
                t.get_str("id") == Some("minecraft:mob_spawner")
                    && t.get("SpawnData").and_then(Tag::as_compound)
                        .and_then(|s| s.get("entity")).and_then(Tag::as_compound)
                        .and_then(|e| e.get_str("id")) == Some(expected)
            }
        })
    };
    let placed = if key == "hps" {
        let n = piece.get_i32("Num")?;
        // Corridor supports are five blocks apart. The spider can be placed
        // at the support or one block on either side of it.
        (1..=4).contains(&n) && (0..n).any(|i| (1..=3).any(|d| present((1, 0, i * 5 + d))))
    } else {
        present(local)
    };
    placed.then_some((key, done))
}

/// Return an updated copy only if some pending field changed. The caller
/// supplies *generation records* from resident chunks, never live entities or
/// blocks loaded from another save. Missing records leave pending flags alone.
pub fn complete_generated<'a>(
    source: &Compound,
    read: impl Fn(i32, i32) -> Option<&'a [Compound]>,
) -> Option<Compound> {
    complete_observed(source, read, |_, _| false)
}

/// A connected FULL chunk also carries real chest markers from its
/// neighbouring feature passes. Never speculate from proximity alone.
pub fn complete_resident<'a>(
    source: &Compound,
    read: impl Fn(i32, i32) -> Option<&'a composter_world::Chunk>,
) -> Option<Compound> {
    complete_observed(source, |x, z| Some(read(x, z)?.generated_block_entities.as_slice()), |pos, table| {
        let centre = pos.chunk();
        (-1..=1).any(|dx| (-1..=1).any(|dz| {
            (dx, dz) != (0, 0) && read(centre.x + dx, centre.z + dz).is_some_and(|chunk| {
                chunk.generated_structure_chests.contains(&(pos, table))
            })
        }))
    })
}

fn complete_observed<'a>(
    source: &Compound,
    read: impl Fn(i32, i32) -> Option<&'a [Compound]>,
    adjacent: impl Fn(composter_world::BlockPos, &str) -> bool,
) -> Option<Compound> {
    let starts = source.get("starts")?.as_compound()?;
    let mut result: Option<Compound> = None;
    for (id, start) in &starts.0 {
        if !matches!(id.as_str(), "minecraft:fortress" | "minecraft:stronghold" |
            "minecraft:mineshaft" | "minecraft:mineshaft_mesa") {
            continue;
        }
        let Some(start) = start.as_compound() else { continue };
        if start.get_str("id") != Some(id.as_str()) {
            continue;
        }
        let Some(Tag::List(children)) = start.get("Children") else { continue };
        for (index, child) in children.iter().enumerate() {
            let Some(piece) = child.as_compound() else { continue };
            let Some((key, done)) = observed(id, piece, &read, &adjacent) else { continue };
            let output = result.get_or_insert_with(|| source.clone());
            let Tag::Compound(by_id) = output.0.get_mut("starts")? else { return None };
            let Tag::Compound(start) = by_id.0.get_mut(id)? else { return None };
            let Tag::List(list) = start.0.get_mut("Children")? else { return None };
            let Tag::Compound(piece) = &mut list[index] else { return None };
            piece.insert(key, Tag::bool(done));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(id: &str, ty: &str, key: &str, flag: bool, orientation: i32) -> Compound {
        let child = Compound::new().with("id", ty).with("O", orientation)
            .with("BB", Tag::IntArray(vec![-30, 1, -89, -19, 12, -75]))
            .with("Num", 3i32).with("sc", Tag::bool(true)).with(key, Tag::bool(flag));
        let start = Compound::new().with("id", id)
            .with("Children", Tag::List(vec![Tag::Compound(child)]));
        Compound::new().with("starts", Compound::new().with(id, start))
    }

    fn spawner((x, y, z): (i32, i32, i32), entity: &str) -> Compound {
        Compound::new().with("id", "minecraft:mob_spawner")
            .with("x", x).with("y", y).with("z", z)
            .with("SpawnData", Compound::new().with("entity", Compound::new().with("id", entity)))
    }

    #[test]
    fn spawner_requires_both_kind_and_actual_piece_position() {
        for (id, ty, key, o, pos, entity) in [
            ("minecraft:fortress", "minecraft:nemt", "Mob", 0, (-27, 6, -84), "minecraft:blaze"),
            ("minecraft:stronghold", "minecraft:shpr", "Mob", 2, (-25, 4, -81), "minecraft:silverfish"),
            ("minecraft:mineshaft", "minecraft:mscorridor", "hps", 1, (-26, 1, -88), "minecraft:cave_spider"),
            ("minecraft:mineshaft_mesa", "minecraft:mscorridor", "hps", 3, (-23, 1, -88), "minecraft:cave_spider"),
        ] {
            let old = saved(id, ty, key, false, o);
            let expected = saved(id, ty, key, true, o);
            let tags = [spawner(pos, entity)];
            let read = |x, z| ((x, z) == (pos.0 >> 4, pos.2 >> 4)).then_some(tags.as_slice());
            assert_eq!(complete_generated(&old, read), Some(expected.clone()));
            assert_eq!(complete_generated(&expected, read), None);
            assert_eq!(complete_generated(&old, |_, _| None), None);
            let unrelated = [spawner(pos, "minecraft:zombie"), spawner((pos.0, pos.1 + 1, pos.2), entity)];
            assert_eq!(complete_generated(&old, |_, _| Some(&unrelated)), None);
        }
    }

    #[test]
    fn adjacent_column_alone_does_not_complete_a_missing_chest() {
        use composter_world::{BlockPos, ChunkGenerator, ChunkPos, FlatGenerator};
        let old = saved("minecraft:fortress", "minecraft:nesclt", "Chest", true, 0);
        let new = saved("minecraft:fortress", "minecraft:nesclt", "Chest", false, 0);
        let pos = BlockPos::new(-27, 3, -86);
        let here = pos.chunk();
        let side = ChunkPos { x: here.x - 1, z: here.z };
        let mut adjacent = FlatGenerator.generate(side);
        let mut check = |entries: Box<[(BlockPos, &'static str)]>, target_resident: bool| {
            adjacent.generated_structure_chests = entries;
            let empty = FlatGenerator.generate(here);
            complete_resident(&old, |x, z| {
                let p = ChunkPos { x, z };
                if p == side { Some(&adjacent) } else if p == here && target_resident { Some(&empty) } else { None }
            })
        };
        assert_eq!(check(Box::default(), false), None);
        assert_eq!(check(Box::new([(pos, stronghold::CORRIDOR_LOOT)]), false), None);
        assert_eq!(check(Box::new([(pos, fortress::LOOT)]), true), None);
        assert_eq!(check(Box::new([(pos, fortress::LOOT)]), false), Some(new));
    }

    #[test]
    fn chest_flags_have_opposite_polarity_and_require_the_correct_loot_table() {
        for (id, ty, x, table, expected) in [
            ("minecraft:fortress", "minecraft:nesclt", -27, "minecraft:chests/nether_bridge", false),
            ("minecraft:fortress", "minecraft:nescrt", -29, "minecraft:chests/nether_bridge", false),
            ("minecraft:stronghold", "minecraft:shcc", -27, "minecraft:chests/stronghold_corridor", true),
        ] {
            let source = saved(id, ty, "Chest", !expected, 0);
            let mut tags = [Compound::new().with("id", "minecraft:chest")
                .with("x", x).with("y", 3i32).with("z", -86i32).with("LootTable", table)];
            let actual = complete_generated(&source, |_, _| Some(&tags));
            assert_eq!(actual, Some(saved(id, ty, "Chest", expected, 0)));
            tags[0].insert("LootTable", "minecraft:chests/abandoned_mineshaft");
            assert_eq!(complete_generated(&source, |_, _| Some(&tags)), None);
        }
    }
}

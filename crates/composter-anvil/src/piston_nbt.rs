//! A native moving piston stores its carried state and previous half-step in a block entity.
use composter_data::{blocks, piston};
use composter_nbt::{Compound, Tag};
use composter_world::{BlockPos, BlockState, Face, PistonMotion, WORLD_HEIGHT, WORLD_MIN_Y};

const FACES: [(Face, &str); 6] = [
    (Face::Down, "down"),
    (Face::Up, "up"),
    (Face::North, "north"),
    (Face::South, "south"),
    (Face::West, "west"),
    (Face::East, "east"),
];

pub(crate) fn encode(motion: &PistonMotion) -> Tag {
    let mut entry = piston::update_tag(motion)
        .with("id", "minecraft:piston")
        .with("x", motion.pos.x)
        .with("y", motion.pos.y)
        .with("z", motion.pos.z)
        .with("keepPacked", false)
        .with("components", Compound::new())
        .with("mcs:order", motion.order as i64);
    if let Some(base) = motion.base {
        entry.insert("mcs:base", Tag::IntArray(vec![base.x, base.y, base.z]));
    }
    Tag::Compound(entry)
}

pub(crate) fn decode(
    entry: &Compound,
    pos: BlockPos,
    disk_state: BlockState,
    disk_order: u64,
) -> Option<(PistonMotion, BlockState)> {
    // Leave extra payloads packed so a mod can still reopen the original block entity.
    if entry.0.iter().any(|(key, value)| match key.as_str() {
        "id" | "x" | "y" | "z" | "blockState" | "facing" | "progress" | "extending" | "source"
        | "mcs:order" | "mcs:base" => false,
        "keepPacked" => !matches!(value, Tag::Byte(0 | 1)),
        "components" => !matches!(value, Tag::Compound(c) if c.is_empty()),
        _ => true,
    }) {
        return None;
    }
    let tag = entry.get("blockState")?;
    if let Tag::Compound(c) = tag {
        let (id_key, props_key) = if c.get("Name").is_some() {
            ("Name", "Properties")
        } else {
            ("id", "properties")
        };
        if c.get_str(id_key).is_none()
            || c.0.iter().any(|(key, value)| {
                key != id_key && (key != props_key || !matches!(value, Tag::Compound(_)))
            })
        {
            return None;
        }
    }
    let mut issue = None;
    let state = crate::chunk_nbt::block_state_from_tag(tag, &mut issue).ok()?;
    if issue.is_some() || blocks::block_entity_type(state).is_some() {
        return None;
    }
    let boolean = |key| match entry.get(key) {
        Some(Tag::Byte(0)) => Some(false),
        Some(Tag::Byte(1)) => Some(true),
        _ => None,
    };
    let Tag::Byte(direction) = entry.get("facing")? else {
        return None;
    };
    let &(facing, face_name) = FACES.get(usize::try_from(*direction).ok()?)?;
    let step = match entry.get("progress") {
        Some(Tag::Float(0.0)) => 0,
        Some(Tag::Float(0.5)) => 1,
        Some(Tag::Float(1.0)) => 2,
        _ => return None,
    };
    let extending = boolean("extending")?;
    let source = boolean("source")?;
    let source_base = source.then(|| {
        if extending {
            // The legacy IDs form consecutive opposite pairs.
            FACES[(*direction as usize) ^ 1].0.offset(pos)
        } else {
            pos
        }
    });
    let base = match entry.get("mcs:base") {
        None => source_base,
        Some(Tag::IntArray(coords)) => {
            let &[x, y, z] = coords.as_slice() else {
                return None;
            };
            let base = BlockPos::new(x, y, z);
            let distance = i64::from(x.abs_diff(pos.x))
                + i64::from(y.abs_diff(pos.y))
                + i64::from(z.abs_diff(pos.z));
            // A stroke can displace at most twelve connected blocks by one block.
            if distance > 13
                || !(WORLD_MIN_Y..WORLD_MIN_Y + WORLD_HEIGHT).contains(&y)
                || source_base.is_some_and(|p| p != base)
            {
                return None;
            }
            Some(base)
        }
        _ => return None,
    };
    let motion = PistonMotion {
        pos,
        state,
        facing,
        step,
        current_step: step,
        base,
        source,
        extending,
        order: match entry.get("mcs:order") {
            Some(Tag::Long(order)) => *order as u64,
            None => disk_order,
            _ => return None,
        },
    };
    if piston::placeholder(&motion) != disk_state {
        return None;
    }
    if motion.source {
        let valid_source = if motion.extending {
            blocks::name(state) == Some("minecraft:piston_head")
        } else {
            matches!(
                blocks::name(state),
                Some("minecraft:piston" | "minecraft:sticky_piston")
            ) && blocks::properties(state).any(|p| p == ("extended", "false"))
        };
        if !valid_source || !blocks::properties(state).any(|p| p == ("facing", face_name)) {
            return None;
        }
    }
    let settled = if blocks::properties(state).any(|p| p == ("waterlogged", "true")) {
        let props: Vec<_> = blocks::properties(state)
            .map(|(k, v)| (k, if k == "waterlogged" { "false" } else { v }))
            .collect();
        blocks::state_from_properties(blocks::name(state)?, &props)?
    } else {
        state
    };
    Some((motion, settled))
}

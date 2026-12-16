//! Vanilla scheduled block ticks. Only ticks implemented by the core are claimed.
use composter_nbt::{Compound, Tag};
use composter_world::{BlockPos, BlockTick, Chunk, ChunkPos, StorageError};

fn read(tag: &Tag, column: ChunkPos, min_y: i32, height: i32, index: usize) -> Option<BlockTick> {
    let c = tag.as_compound()?;
    let id = c.get_str("i")?;
    let block = match id.strip_prefix("minecraft:").unwrap_or(id) {
        "repeater" => "minecraft:repeater",
        "comparator" => "minecraft:comparator",
        "redstone_lamp" => "minecraft:redstone_lamp",
        "observer" => "minecraft:observer",
        "sticky_piston" => "minecraft:sticky_piston",
        "redstone_torch" => "minecraft:redstone_torch",
        "redstone_wall_torch" => "minecraft:redstone_wall_torch",
        "water" => "minecraft:water",
        "flowing_water" => "minecraft:flowing_water",
        "lava" => "minecraft:lava",
        "flowing_lava" => "minecraft:flowing_lava",
        _ => return None,
    };
    let pos = BlockPos::new(c.get_i32("x")?, c.get_i32("y")?, c.get_i32("z")?);
    if pos.chunk() != column || !(min_y..min_y + height).contains(&pos.y) {
        return None;
    }
    Some(BlockTick {
        pos,
        block,
        delay: c.get_i32("t")?,
        priority: c.get_i32("p")?,
        // Vanilla's FIFO order is implicit in the list. Our additional field keeps
        // simultaneous ticks in distinct chunks ordered across arbitrary load order.
        order: match c.get("mcs:order") {
            Some(Tag::Long(n)) => *n as u64,
            _ => index as u64,
        },
    })
}

/// Fluid ticks share the chunk's tick list with block ticks; the id tells them apart and
/// they are stored in `fluid_ticks`.
fn is_fluid(block: &str) -> bool {
    matches!(
        block,
        "minecraft:water" | "minecraft:flowing_water" | "minecraft:lava" | "minecraft:flowing_lava"
    )
}

pub(crate) fn load(chunk: &mut Chunk, root: &Compound) {
    let mut ticks = Vec::new();
    for key in ["block_ticks", "fluid_ticks"] {
        let Some(Tag::List(list)) = root.get(key) else {
            continue;
        };
        ticks.extend(
            list.iter()
                .enumerate()
                .filter_map(|(i, tag)| read(tag, chunk.pos, chunk.min_y(), chunk.height_blocks(), i))
                .filter(|tick| is_fluid(tick.block) == (key == "fluid_ticks"))
                .filter(|tick| {
                    let p = tick.pos;
                    let state = chunk.get_block((p.x & 15) as usize, p.y, (p.z & 15) as usize);
                    if is_fluid(tick.block) {
                        composter_data::blocks::fluid_type_name(state) == Some(tick.block)
                    } else {
                        composter_data::blocks::name(state) == Some(tick.block)
                    }
                }),
        );
    }
    if root.get("block_ticks").is_some() || root.get("fluid_ticks").is_some() {
        chunk.block_ticks = ticks;
    }
}

pub(crate) fn save(
    chunk: &Chunk,
    old: Option<&Tag>,
    fluid: bool,
) -> Result<Tag, StorageError> {
    let mine = || chunk.block_ticks.iter().filter(|t| is_fluid(t.block) == fluid);
    let mut list = match old {
        Some(Tag::List(tags)) if tags.iter().all(|t| matches!(t, Tag::Compound(_))) => tags
            .iter()
            .enumerate()
            .filter(|(i, tag)| read(tag, chunk.pos, chunk.min_y(), chunk.height_blocks(), *i).is_none())
            .map(|(_, tag)| tag.clone())
            .collect(),
        None => Vec::new(),
        Some(tag) if mine().next().is_none() => return Ok(tag.clone()),
        Some(_) => {
            return Err(StorageError::unsupported(
                Some(chunk.pos),
                "cannot merge malformed block_ticks",
            ));
        }
    };
    list.extend(mine().map(|tick| {
        Tag::Compound(
            Compound::new()
                .with("i", tick.block)
                .with("x", tick.pos.x)
                .with("y", tick.pos.y)
                .with("z", tick.pos.z)
                .with("t", tick.delay)
                .with("p", tick.priority)
                .with("mcs:order", tick.order as i64),
        )
    }));
    Ok(Tag::List(list))
}

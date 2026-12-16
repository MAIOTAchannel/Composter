//! Full chunk columns in the Bedrock network format.
//!
//! A `composter_world::Chunk` has 24 sections from y = -64. Bedrock numbers sub-chunks by `y >> 4`
//! (-4 first), stores blocks as `x << 8 | z << 4 | y` (Java: `y << 8 | z << 4 | x`) and biomes per
//! block rather than per 4x4x4 cell. Every section is sent (the world height is fixed), so
//! `sub_chunk_count` is always 24 and no sub-chunk requests are needed.

use composter_bedrock_protocol::biomes::{PLAINS, java_biome_to_bedrock};
use composter_bedrock_protocol::blocks::{
    air_block, java_state_has_water, java_state_to_bedrock, water_layer_block,
};
use composter_bedrock_protocol::chunk::{
    BiomeSection, STORAGE_LEN, SUB_CHUNK_SIZE, assemble_payload, encode_biomes, encode_sub_chunk,
    storage_index, uniform_sub_chunk,
};
use composter_bedrock_protocol::codec::ChunkPos as WireChunkPos;
use composter_bedrock_protocol::packets::{LevelChunk, SubChunkEntry};
use composter_world::{Chunk, Dimension, Section};

/// Sub-chunk row of the lowest section.
pub const MIN_SUB_CHUNK: i8 = (composter_world::WORLD_MIN_Y >> 4) as i8;
/// The overworld dimension id on the wire.
pub const OVERWORLD: i32 = 0;

#[derive(Debug, thiserror::Error)]
pub enum ChunkError {
    #[error("chunk has {0} sections, expected between 1 and 64")]
    SectionCount(usize),
    #[error(transparent)]
    Protocol(#[from] composter_bedrock_protocol::ProtocolError),
}

fn block_values(section: &Section) -> Vec<u32> {
    let mut values = vec![0u32; STORAGE_LEN];
    for (i, state) in section.blocks.iter().enumerate() {
        let (x, z, y) = (i & 15, (i >> 4) & 15, i >> 8);
        values[storage_index(x, y, z)] = java_state_to_bedrock(state.0);
    }
    values
}

/// The liquid layer of a section: source water where the Java state is waterlogged (or inherently
/// submerged, see `blocks::java_state_has_water`), air elsewhere. `None` when no state of the
/// section has water, so such sections keep a single layer.
fn water_values(section: &Section) -> Option<Vec<u32>> {
    if !section
        .blocks
        .palette()
        .iter()
        .any(|state| java_state_has_water(state.0))
    {
        return None;
    }
    let (water, air) = (water_layer_block(), air_block());
    let mut values = vec![air; STORAGE_LEN];
    for (i, state) in section.blocks.iter().enumerate() {
        if java_state_has_water(state.0) {
            let (x, z, y) = (i & 15, (i >> 4) & 15, i >> 8);
            values[storage_index(x, y, z)] = water;
        }
    }
    Some(values)
}

fn biome_id(name: &str) -> u32 {
    java_biome_to_bedrock(name).unwrap_or(PLAINS)
}

fn biome_section(section: &Section) -> BiomeSection {
    let biomes = &section.biomes;
    if biomes.is_single_value() {
        return BiomeSection::Uniform(biome_id(&biomes.palette()[0]));
    }
    let cells: Vec<u32> = biomes.iter().map(|b| biome_id(b)).collect();
    let mut values = vec![0u32; STORAGE_LEN];
    for x in 0..SUB_CHUNK_SIZE {
        for z in 0..SUB_CHUNK_SIZE {
            for y in 0..SUB_CHUNK_SIZE {
                values[storage_index(x, y, z)] =
                    cells[Section::biome_index(x >> 2, y >> 2, z >> 2)];
            }
        }
    }
    BiomeSection::Full(values)
}


/// One section as a Bedrock sub-chunk (block layer, and the liquid layer when there is water).
fn encode_section(section: &Section, index: i8) -> Result<Vec<u8>, ChunkError> {
    let water = water_values(section);
    Ok(if section.blocks.is_single_value() && water.is_none() {
        let block = java_state_to_bedrock(section.blocks.palette()[0].0);
        uniform_sub_chunk(index, block)
    } else if let Some(water) = &water {
        encode_sub_chunk(index, &[&block_values(section), water])?
    } else {
        encode_sub_chunk(index, &[&block_values(section)])?
    })
}

/// The static piston arms of the pistons in a section (they are block entities on Bedrock).
fn section_arms(chunk: &Chunk, row: usize, section: &Section) -> Vec<composter_nbt::Compound> {
    let mut actors = Vec::new();
    if section.blocks.palette().iter().any(|s| {
        matches!(
            composter_data::blocks::name(*s),
            Some("minecraft:piston" | "minecraft:sticky_piston")
        )
    }) {
        for (i, s) in section.blocks.iter().enumerate() {
            let p = composter_world::BlockPos::new(
                chunk.pos.x * 16 + (i & 15) as i32,
                chunk.min_y() + (row * 16 + (i >> 8)) as i32,
                chunk.pos.z * 16 + ((i >> 4) & 15) as i32,
            );
            if let Some(tag) = crate::piston::static_arm(p, *s) {
                actors.push(tag);
            }
        }
    }
    actors
}

/// Builds the `LevelChunk` packet for a chunk of the overworld.
pub fn encode_chunk(chunk: &Chunk) -> Result<LevelChunk, ChunkError> {
    encode_chunk_in(chunk, Dimension::Overworld)
}

/// Builds the `LevelChunk` packet for a chunk of `dim`: only the sub-chunks inside the
/// Bedrock height of the dimension are sent (the Nether is 128 blocks high on Bedrock).
pub fn encode_chunk_in(chunk: &Chunk, dim: Dimension) -> Result<LevelChunk, ChunkError> {
    let count = chunk.sections.len();
    if count == 0 || count > 64 {
        return Err(ChunkError::SectionCount(count));
    }
    let first_i32 = (dim.min_y() - chunk.min_y()) / 16;
    let taken = (dim.bedrock_height() / 16) as usize;
    if first_i32 < 0 || (first_i32 as usize) + taken > count {
        return Err(ChunkError::SectionCount(count));
    }
    let first = first_i32 as usize;
    let mut sub_chunks = Vec::with_capacity(taken);
    let mut biomes = Vec::with_capacity(taken);
    let mut actors = Vec::new();
    let chunk_min_sub = (chunk.min_y() >> 4) as i8;
    for (row, section) in chunk.sections.iter().enumerate().skip(first).take(taken) {
        let index = chunk_min_sub.wrapping_add(row as i8);
        sub_chunks.push(encode_section(section, index)?);
        biomes.push(biome_section(section));
        actors.extend(section_arms(chunk, row, section));
    }
    for (p, entity) in chunk.block_entities() {
        if !(dim.min_y()..dim.min_y() + dim.bedrock_height()).contains(&p.y) {
            continue;
        }
        let state = chunk.get_block((p.x & 15) as usize, p.y, (p.z & 15) as usize);
        if let Some(tag) = crate::block_entities::actor_tag(p, state, entity) {
            actors.push(tag);
        }
    }
    let sub_chunks_len = sub_chunks.len();
    let payload = assemble_payload(&sub_chunks, &encode_biomes(&biomes)?, &actors)?;
    Ok(LevelChunk::full(
        WireChunkPos {
            x: chunk.pos.x,
            z: chunk.pos.z,
        },
        dim.bedrock_id(),
        sub_chunks_len as u32,
        payload,
    ))
}

/// A section without any block (all air, no water).
fn section_is_empty(section: &Section) -> bool {
    section.blocks.is_single_value()
        && section.blocks.palette()[0] == composter_world::BlockState::AIR
}

/// The `LevelChunk` that starts the client-requested delivery of a column: only the biomes come
/// with it, the client then asks for the sub-chunks up to `sub_chunk_limit` with
/// `SubChunkRequest` (see [`encode_sub_chunk_entry`]).
pub fn encode_request_chunk(chunk: &Chunk, dim: Dimension) -> Result<LevelChunk, ChunkError> {
    let count = chunk.sections.len();
    if count == 0 || count > 64 {
        return Err(ChunkError::SectionCount(count));
    }
    let first_i32 = (dim.min_y() - chunk.min_y()) / 16;
    let taken = (dim.bedrock_height() / 16) as usize;
    if first_i32 < 0 || (first_i32 as usize) + taken > count {
        return Err(ChunkError::SectionCount(count));
    }
    let first = first_i32 as usize;
    let rows = || chunk.sections.iter().skip(first).take(taken);
    let biomes: Vec<BiomeSection> = rows().map(biome_section).collect();
    // The index (from the bottom of the dimension) of the highest sub-chunk with blocks.
    let highest = rows()
        .enumerate()
        .filter(|(_, section)| !section_is_empty(section))
        .map(|(i, _)| i)
        .max()
        .unwrap_or(0);
    let mut payload = encode_biomes(&biomes)?;
    payload.push(0); // border block count
    let mut packet = LevelChunk::full(
        WireChunkPos {
            x: chunk.pos.x,
            z: chunk.pos.z,
        },
        dim.bedrock_id(),
        0,
        payload,
    );
    packet.sub_chunk_limit = Some(highest as i32);
    Ok(packet)
}

/// The y of the highest block of every column, row-major by z then x (`i32::MIN` for none).
fn column_tops(chunk: &Chunk, dim: Dimension) -> Vec<i32> {
    let (low, high) = (dim.min_y(), dim.min_y() + dim.bedrock_height());
    let mut tops = Vec::with_capacity(256);
    for z in 0..16usize {
        for x in 0..16usize {
            let top = (low..high)
                .rev()
                .find(|&y| chunk.get_block(x, y, z) != composter_world::BlockState::AIR)
                .unwrap_or(i32::MIN);
            tops.push(top);
        }
    }
    tops
}

/// The height map of sub-chunk `index` for the column tops: per column 16 above the sub-chunk,
/// -1 below it, else the height inside it; all columns on one side give a type without data.
fn height_map(tops: &[i32], index: i32) -> (u8, Option<Vec<i8>>) {
    use composter_bedrock_protocol::packets::height_map_type::{HAS_DATA, TOO_HIGH, TOO_LOW};
    let (mut higher, mut lower) = (true, true);
    let map: Vec<i8> = tops
        .iter()
        .map(|&top| {
            let column = if top == i32::MIN { i32::MIN } else { top >> 4 };
            if column > index {
                lower = false;
                16
            } else if column < index {
                higher = false;
                -1
            } else {
                higher = false;
                lower = false;
                (top - index * 16) as i8
            }
        })
        .collect();
    if higher {
        (TOO_HIGH, None)
    } else if lower {
        (TOO_LOW, None)
    } else {
        (HAS_DATA, Some(map))
    }
}

/// The answer for one requested sub-chunk (`SubChunk`), `index` being `y >> 4`: the serialised
/// sub-chunk followed by the block entities inside it, and the height maps.
pub fn encode_sub_chunk_entry(
    chunk: &Chunk,
    dim: Dimension,
    offset: [i8; 3],
    index: i32,
    terrain_len: &mut usize,
) -> Result<SubChunkEntry, ChunkError> {
    *terrain_len = 0;
    use composter_bedrock_protocol::packets::sub_chunk_result;
    let first = dim.min_y() >> 4;
    let last = first + dim.bedrock_height() / 16;
    if !(first..last).contains(&index) {
        return Ok(SubChunkEntry {
            offset,
            result: sub_chunk_result::INDEX_OUT_OF_BOUNDS,
            ..SubChunkEntry::default()
        });
    }
    let Some(row) = usize::try_from(index - (chunk.min_y() >> 4)).ok() else {
        return Ok(SubChunkEntry {
            offset,
            result: sub_chunk_result::INDEX_OUT_OF_BOUNDS,
            ..SubChunkEntry::default()
        });
    };
    let Some(section) = chunk.sections.get(row) else {
        return Ok(SubChunkEntry {
            offset,
            result: sub_chunk_result::INDEX_OUT_OF_BOUNDS,
            ..SubChunkEntry::default()
        });
    };
    let (kind, map) = height_map(&column_tops(chunk, dim), index);
    let mut entry = SubChunkEntry {
        offset,
        result: sub_chunk_result::SUCCESS_ALL_AIR,
        data: None,
        height_map_type: kind,
        height_map: map.clone(),
        render_height_map_type: kind,
        render_height_map: map,
        blob_id: None,
    };
    if section_is_empty(section) {
        return Ok(entry);
    }
    let mut data = encode_section(section, index as i8)?;
    *terrain_len = data.len();
    let mut actors = section_arms(chunk, row, section);
    for (p, entity) in chunk.block_entities() {
        if p.y >> 4 != index {
            continue;
        }
        let state = chunk.get_block((p.x & 15) as usize, p.y, (p.z & 15) as usize);
        if let Some(tag) = crate::block_entities::actor_tag(p, state, entity) {
            actors.push(tag);
        }
    }
    let mut w = composter_bedrock_protocol::codec::Writer::new();
    for tag in &actors {
        w.nbt_compound(tag)?;
    }
    data.extend_from_slice(w.as_slice());
    entry.result = sub_chunk_result::SUCCESS;
    entry.data = Some(data);
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_client::decode_level_chunk;
    use composter_bedrock_protocol::blocks::JAVA_STATE_COUNT;
    use composter_world::{BlockState, ChunkPos};

    /// Deterministic pseudo random numbers (no dependency needed for a test).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }
    }

    fn busy_chunk() -> Chunk {
        let mut chunk = Chunk::new(ChunkPos { x: -7, z: 12 }, "minecraft:plains");
        let mut rng = Lcg(42);
        // Section 3 (y -16..0): many different states, so the palette is wide.
        for _ in 0..3000 {
            let (x, z) = (rng.next() as usize % 16, rng.next() as usize % 16);
            let y = -16 + (rng.next() % 16) as i32;
            let state = BlockState(1 + rng.next() % (JAVA_STATE_COUNT - 1));
            chunk.set_block(x, y, z, state);
        }
        // Section 0: a handful of blocks. Section 5: a full layer of one block.
        chunk.set_block(0, -64, 0, BlockState::BEDROCK);
        chunk.set_block(15, -50, 15, BlockState::DIRT);
        chunk.fill_layer(20, BlockState::GRASS_BLOCK);
        // Section 10: a uniform section of something that is not air.
        for x in 0..16 {
            for z in 0..16 {
                for y in 96..112 {
                    chunk.set_block(x, y, z, BlockState::DIRT);
                }
            }
        }
        // Biomes: mixed in section 1, uniform elsewhere.
        let s = &mut chunk.sections[1];
        for i in 0..64 {
            let name = ["minecraft:desert", "minecraft:plains", "minecraft:ocean"][i % 3];
            s.biomes.set(i, name.to_string());
        }
        chunk.sections[2].biomes = composter_world::PalettedStorage::new(64, "minecraft:desert".into());
        chunk.sections[3].biomes = composter_world::PalettedStorage::new(64, "minecraft:desert".into());
        chunk
    }

    #[test]
    fn every_block_and_biome_survives_the_round_trip() {
        let chunk = busy_chunk();
        let packet = encode_chunk(&chunk).unwrap();
        assert_eq!(packet.position.x, -7);
        assert_eq!(packet.position.z, 12);
        assert_eq!(packet.sub_chunk_count, 24);
        let decoded = decode_level_chunk(&packet).unwrap();
        assert_eq!(decoded.sub_chunks.len(), 24);
        assert_eq!(decoded.biomes.len(), 24);

        let mut checked = 0;
        for (row, sub) in decoded.sub_chunks.iter().enumerate() {
            assert_eq!(i32::from(sub.index), -4 + row as i32);
            assert!(matches!(sub.layers.len(), 1 | 2));
            for x in 0..16usize {
                for z in 0..16usize {
                    for y in 0..16usize {
                        let world_y = -64 + 16 * row as i32 + y as i32;
                        let java = chunk.get_block(x, world_y, z);
                        let expected = java_state_to_bedrock(java.0);
                        let got = sub.layers[0][(x << 8) | (z << 4) | y];
                        assert_eq!(got, expected, "block at {x},{world_y},{z}");
                        if let Some(liquid) = sub.layers.get(1) {
                            let wet = java_state_has_water(java.0);
                            let want = if wet {
                                water_layer_block()
                            } else {
                                air_block()
                            };
                            assert_eq!(liquid[(x << 8) | (z << 4) | y], want);
                        }
                        checked += 1;
                    }
                }
            }
        }
        assert_eq!(checked, 24 * 4096);

        let id = |name| java_biome_to_bedrock(name).unwrap();
        let (desert, plains, ocean) = (
            id("minecraft:desert"),
            id("minecraft:plains"),
            id("minecraft:ocean"),
        );
        for (row, section) in chunk.sections.iter().enumerate() {
            for x in 0..16usize {
                for z in 0..16usize {
                    for y in 0..16usize {
                        let cell = Section::biome_index(x >> 2, y >> 2, z >> 2);
                        let expected = id(section.biomes.get(cell).as_str());
                        assert_eq!(decoded.biomes[row][(x << 8) | (z << 4) | y], expected);
                    }
                }
            }
        }
        assert!(desert != plains && plains != ocean);
        assert_eq!(decoded.biomes[1][0], desert);
    }

    fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
        let s = composter_data::blocks::state_from_properties(name, props)
            .unwrap_or_else(|| panic!("no state {name} {props:?}"));
        BlockState(s.0)
    }

    #[test]
    fn waterlogged_blocks_get_a_water_layer() {
        let stairs = |wl: &str| {
            state(
                "minecraft:oak_stairs",
                &[
                    ("facing", "north"),
                    ("half", "top"),
                    ("shape", "straight"),
                    ("waterlogged", wl),
                ],
            )
        };
        let mut chunk = Chunk::new(ChunkPos { x: 0, z: 0 }, "minecraft:plains");
        // Section row 8 (y 64..80): wet stairs, dry stairs, kelp, seagrass, source water, stone.
        let cases: [(usize, BlockState, bool); 6] = [
            (1, stairs("true"), true),
            (2, stairs("false"), false),
            (3, state("minecraft:kelp", &[]), true),
            (4, state("minecraft:seagrass", &[]), true),
            (5, state("minecraft:water", &[]), false),
            (6, BlockState::DIRT, false),
        ];
        for (x, block, _) in cases {
            chunk.set_block(x, 70, 1, block);
        }
        // A section that is uniformly waterlogged stairs must still get its liquid layer.
        for x in 0..16 {
            for z in 0..16 {
                for y in 96..112 {
                    chunk.set_block(x, y, z, stairs("true"));
                }
            }
        }
        let decoded = decode_level_chunk(&encode_chunk(&chunk).unwrap()).unwrap();
        let (water, air) = (water_layer_block(), air_block());
        let row = (70 + 64) / 16;
        let sub = &decoded.sub_chunks[row];
        assert_eq!(sub.layers.len(), 2);
        let at = |x: usize, y: usize| (x << 8) | (1 << 4) | y;
        for (x, block, wet) in cases {
            let y = (70 + 64) % 16;
            assert_eq!(sub.layers[0][at(x, y)], java_state_to_bedrock(block.0));
            assert_eq!(
                sub.layers[1][at(x, y)],
                if wet { water } else { air },
                "liquid layer of {:?}",
                composter_data::blocks::name(block)
            );
        }
        // Plain water keeps being a layer-0 block only.
        assert_eq!(sub.layers[1][at(0, y_of(70))], air);
        let uniform = &decoded.sub_chunks[(96 + 64) / 16];
        assert_eq!(uniform.layers.len(), 2);
        assert!(uniform.layers[1].iter().all(|v| *v == water));
        // A section without any such state stays at one layer.
        assert_eq!(decoded.sub_chunks[0].layers.len(), 1);
    }

    fn y_of(world_y: i32) -> usize {
        ((world_y + 64) % 16) as usize
    }

    #[test]
    fn flat_chunks_are_small() {
        let mut chunk = Chunk::new(ChunkPos { x: 0, z: 0 }, "minecraft:plains");
        chunk.fill_layer(-64, BlockState::BEDROCK);
        chunk.fill_layer(-61, BlockState::GRASS_BLOCK);
        let packet = encode_chunk(&chunk).unwrap();
        assert!(
            packet.payload.len() < 2000,
            "{} bytes",
            packet.payload.len()
        );
        let decoded = decode_level_chunk(&packet).unwrap();
        let grass = java_state_to_bedrock(BlockState::GRASS_BLOCK.0);
        // y = -61 is row 0, y index 3.
        assert_eq!(
            decoded.sub_chunks[0].layers[0][(5 << 8) | (9 << 4) | 3],
            grass
        );
    }

    #[test]
    fn rejects_odd_section_counts() {
        let mut chunk = Chunk::new(ChunkPos { x: 0, z: 0 }, "minecraft:plains");
        chunk.sections.clear();
        assert!(matches!(
            encode_chunk(&chunk),
            Err(ChunkError::SectionCount(0))
        ));
    }
}

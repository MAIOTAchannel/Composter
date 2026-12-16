//! `composter_world::Chunk` -> `LevelChunkWithLight`.
//!
//! Wire facts (verified in the 26.3 reference: `LevelChunkSection.write`,
//! `PalettedContainer.Data.write`, `Strategy`, `SimpleBitStorage`, `Heightmap`,
//! `ClientboundLightUpdatePacketData`):
//!
//! - Section: `i16 non-empty block count`, `i16 fluid count`, block container, biome container.
//! - Container: `u8 bits`, palette (depends on `bits`), then the packed longs *without* a length
//!   prefix (the reader derives the count from the entry count and the in-memory bit width).
//! - Blocks (4096 entries): bits 0 = single value (`VarInt` id, no longs); 1..=4 are all read as
//!   a 4-bit linear palette, so 4 is written; 5..=8 = hash-map palette of that width; anything
//!   larger = global palette: no palette on the wire and the width must equal
//!   `ceillog2(number of block states)`.
//! - Biomes (64 entries): bits 0 = single value; 1..=3 = linear palette of that width; larger =
//!   global palette of `ceillog2(number of biomes)` bits.
//! - Packed longs: `64 / bits` entries per long, never spanning two longs (`SimpleBitStorage`).
//! - Heightmaps: `VarInt count`, then per map `VarInt type` + `VarInt long count` + longs; value =
//!   height above the world minimum, `ceillog2(height + 1)` = 9 bits, index `z * 16 + x`.
//! - Light: four `BitSet`s (byte-array encoded) indexed by light section (one below the world,
//!   one above), then the arrays of the set bits of the sky mask and of the block mask.

use composter_java_protocol::codec::{BitSet, WriteExt};
use composter_java_protocol::generated::registries;
use composter_java_protocol::packets::play::clientbound::{
    ChunkBlockEntity, LevelChunkWithLight, LightData,
};
use composter_java_protocol::packets::play::heightmap;
use composter_world::{BlockState, Chunk, Dimension, HeightmapKind, LightArray, PalettedStorage};

/// Number of block states of 26.3 (`reports/blocks.json`); the global block palette width
/// is derived from it.
pub const BLOCK_STATE_COUNT: u32 = 35723;
const BIOME_REGISTRY: &str = "minecraft:worldgen/biome";
/// `ceillog2(world height + 1)` for the 384 block high overworld.
const HEIGHTMAP_BITS: u8 = 9;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChunkEncodeError {
    #[error("unknown biome {0:?}")]
    UnknownBiome(String),
    #[error("block state {0} does not exist")]
    InvalidBlockState(u32),
    #[error("chunk has {0} sections, expected a 384 block high column")]
    BadSectionCount(usize),
}

fn ceil_log2(n: u32) -> u8 {
    if n <= 1 {
        0
    } else {
        (u32::BITS - (n - 1).leading_zeros()) as u8
    }
}

fn global_block_bits() -> u8 {
    ceil_log2(BLOCK_STATE_COUNT)
}

fn global_biome_bits() -> u8 {
    let count = registries::SYNCHRONIZED_REGISTRIES
        .iter()
        .find(|r| r.id == BIOME_REGISTRY)
        .map_or(0, |r| r.entries.len());
    ceil_log2(count as u32)
}

/// Packs `values` like `SimpleBitStorage`: `64 / bits` per long, low bits first.
fn pack(values: impl ExactSizeIterator<Item = u32>, bits: u8) -> Vec<u64> {
    let per_long = 64 / usize::from(bits);
    let mut out = vec![0u64; values.len().div_ceil(per_long)];
    for (i, v) in values.enumerate() {
        out[i / per_long] |= u64::from(v) << ((i % per_long) * usize::from(bits));
    }
    out
}

fn put_longs(out: &mut Vec<u8>, longs: &[u64]) {
    out.reserve(longs.len() * 8);
    for l in longs {
        out.put_i64(*l as i64);
    }
}

fn block_id(state: BlockState) -> Result<u32, ChunkEncodeError> {
    if state.0 < BLOCK_STATE_COUNT {
        Ok(state.0)
    } else {
        Err(ChunkEncodeError::InvalidBlockState(state.0))
    }
}

fn write_blocks(
    out: &mut Vec<u8>,
    blocks: &PalettedStorage<BlockState>,
) -> Result<(), ChunkEncodeError> {
    let bits = blocks.bits_per_entry();
    match bits {
        0 => {
            out.put_u8(0);
            out.put_varint(block_id(blocks.palette()[0])? as i32);
        }
        1..=8 => {
            let wire_bits = bits.max(4);
            out.put_u8(wire_bits);
            out.put_varint(blocks.palette().len() as i32);
            for state in blocks.palette() {
                out.put_varint(block_id(*state)? as i32);
            }
            put_longs(out, &blocks.repacked(wire_bits));
        }
        _ => {
            let global = global_block_bits();
            out.put_u8(global);
            let ids = blocks
                .iter()
                .map(|s| block_id(*s))
                .collect::<Result<Vec<_>, _>>()?;
            put_longs(out, &pack(ids.into_iter(), global));
        }
    }
    Ok(())
}

/// Matches LevelChunkSection.recalcBlockCounts: count occupied fluid cells, including
/// waterlogged blocks. Dry and entirely fluid palettes need no packed-index scan.
fn fluid_count(blocks: &PalettedStorage<BlockState>) -> i16 {
    let is_fluid = |state| composter_data::blocks::fluid_type_name(state).is_some();
    if !blocks.palette().iter().copied().any(is_fluid) {
        return 0;
    }
    if blocks.palette().iter().copied().all(is_fluid) {
        return blocks.len() as i16;
    }
    let contains_fluid: Vec<_> = blocks.palette().iter().copied().map(is_fluid).collect();
    blocks.palette_indices().filter(|&i| contains_fluid[i]).count() as i16
}

fn biome_id(name: &str) -> Result<u32, ChunkEncodeError> {
    registries::entry_id(BIOME_REGISTRY, name)
        .map(|id| id as u32)
        .ok_or_else(|| ChunkEncodeError::UnknownBiome(name.to_string()))
}

fn write_biomes(
    out: &mut Vec<u8>,
    biomes: &PalettedStorage<String>,
) -> Result<(), ChunkEncodeError> {
    let bits = biomes.bits_per_entry();
    match bits {
        0 => {
            out.put_u8(0);
            out.put_varint(biome_id(&biomes.palette()[0])? as i32);
        }
        1..=3 => {
            out.put_u8(bits);
            out.put_varint(biomes.palette().len() as i32);
            for name in biomes.palette() {
                out.put_varint(biome_id(name)? as i32);
            }
            put_longs(out, biomes.data());
        }
        _ => {
            let global = global_biome_bits();
            out.put_u8(global);
            let ids = biomes
                .iter()
                .map(|n| biome_id(n))
                .collect::<Result<Vec<_>, _>>()?;
            put_longs(out, &pack(ids.into_iter(), global));
        }
    }
    Ok(())
}

/// The biome containers of a chunk's sections, as `ClientboundChunksBiomesPacket` carries them.
pub fn encode_chunk_biomes(chunk: &Chunk, dim: Dimension) -> Result<Vec<u8>, ChunkEncodeError> {
    let first_i32 = (dim.min_y() - chunk.min_y()) / 16;
    let section_count = (dim.height() / 16) as usize;
    if first_i32 < 0 || (first_i32 as usize) + section_count > chunk.sections.len() {
        return Err(ChunkEncodeError::BadSectionCount(chunk.sections.len()));
    }
    let first_section = first_i32 as usize;
    let mut out = Vec::new();
    for section in chunk.sections.iter().skip(first_section).take(section_count) {
        write_biomes(&mut out, &section.biomes)?;
    }
    Ok(out)
}

fn heightmap_longs(chunk: &Chunk, kind: HeightmapKind, dim: Dimension) -> Vec<i64> {
    // Heights are stored relative to `chunk.min_y()`.
    let shift = (dim.min_y() - chunk.min_y()).max(0) as u16;
    let top = dim.height() as u16;
    let values = chunk.heightmap(kind);
    pack(
        values.iter().map(|v| u32::from(v.saturating_sub(shift).min(top))),
        HEIGHTMAP_BITS,
    )
    .into_iter()
    .map(|l| l as i64)
    .collect()
}

fn light_data<'a>(
    sky: impl Iterator<Item = &'a LightArray>,
    block: impl Iterator<Item = &'a LightArray>,
) -> LightData {
    fn fill<'a>(layers: impl Iterator<Item = &'a LightArray>) -> (BitSet, BitSet, Vec<Vec<u8>>) {
        let (mut mask, mut empty, mut arrays) = (BitSet::new(), BitSet::new(), Vec::new());
        for (i, layer) in layers.enumerate() {
            if layer.iter().all(|b| *b == 0) {
                empty.set(i);
            } else {
                mask.set(i);
                arrays.push(layer.to_vec());
            }
        }
        (mask, empty, arrays)
    }
    let (sky_mask, empty_sky_mask, sky_updates) = fill(sky);
    let (block_mask, empty_block_mask, block_updates) = fill(block);
    LightData {
        sky_mask,
        block_mask,
        empty_sky_mask,
        empty_block_mask,
        sky_updates,
        block_updates,
    }
}

/// The light data of `chunk` alone, as sent in a `light_update`, for the light sections of `dim`
/// (a section below and one above its height; no sky light in a dimension without sky).
pub fn encode_light_in(chunk: &Chunk, dim: Dimension) -> LightData {
    let start = ((dim.min_y() - chunk.min_y()).max(0) / 16) as usize;
    let count = (dim.height() / 16 + 2) as usize;
    let sky = chunk
        .sky_light_layers()
        .skip(start)
        .take(if dim.has_skylight() { count } else { 0 });
    light_data(sky, chunk.block_light_layers().skip(start).take(count))
}

/// Builds the full chunk packet for `chunk` of the overworld.
pub fn encode_chunk(chunk: &Chunk) -> Result<LevelChunkWithLight, ChunkEncodeError> {
    encode_chunk_in(chunk, Dimension::Overworld)
}

/// Builds the full chunk packet for `chunk` of dimension `dim`: only the sections inside the
/// dimension's height are sent.
pub fn encode_chunk_in(
    chunk: &Chunk,
    dim: Dimension,
) -> Result<LevelChunkWithLight, ChunkEncodeError> {
    let first_i32 = (dim.min_y() - chunk.min_y()) / 16;
    let section_count = (dim.height() / 16) as usize;
    if first_i32 < 0 || (first_i32 as usize) + section_count > chunk.sections.len() {
        return Err(ChunkEncodeError::BadSectionCount(chunk.sections.len()));
    }
    let first_section = first_i32 as usize;
    let mut placeholders = std::collections::HashMap::new();
    let mut block_entities = Vec::new();
    for (p, entity) in chunk.block_entities() {
        if matches!(entity, composter_world::BlockEntity::Container { .. })
            && composter_data::blocks::block_entity_type(chunk.get_block(
                (p.x & 15) as usize,
                p.y,
                (p.z & 15) as usize,
            )) == Some("minecraft:shulker_box")
        {
            block_entities.push(ChunkBlockEntity {
                packed_xz: (((p.x & 15) << 4) | (p.z & 15)) as u8,
                y: p.y as i16,
                type_id: 24,
                data: None,
            });
        }
    }
    for (p, entity) in chunk.block_entities() {
        let state = chunk.get_block((p.x & 15) as usize, p.y, (p.z & 15) as usize);
        if let Some((type_id, data)) = crate::block_entities::update_tag(state, entity)
            && (dim.min_y()..dim.min_y() + dim.height()).contains(&p.y)
        {
            block_entities.push(ChunkBlockEntity {
                packed_xz: (((p.x & 15) << 4) | (p.z & 15)) as u8,
                y: p.y as i16,
                type_id,
                data: Some(data),
            });
        }
    }
    for motion in &chunk.moving_pistons {
        let p = motion.pos;
        if p.chunk() != chunk.pos
            || !(dim.min_y()..dim.min_y() + dim.height()).contains(&p.y)
        {
            continue;
        }
        let index = ((p.y - chunk.min_y()) / 16) as usize;
        let section = placeholders
            .entry(index)
            .or_insert_with(|| chunk.sections[index].clone());
        section.set_block(
            (p.x & 15) as usize,
            (p.y & 15) as usize,
            (p.z & 15) as usize,
            composter_data::piston::placeholder(motion),
        );
        // minecraft:block_entity_type / minecraft:piston, protocol 777.
        block_entities.push(ChunkBlockEntity {
            packed_xz: (((p.x & 15) << 4) | (p.z & 15)) as u8,
            y: p.y as i16,
            type_id: 11,
            data: Some(composter_nbt::Tag::Compound(composter_data::piston::update_tag(motion))),
        });
    }
    let mut sections = Vec::new();
    for (i, original) in chunk
        .sections
        .iter()
        .enumerate()
        .skip(first_section)
        .take(section_count)
    {
        let section = placeholders.get(&i).unwrap_or(original);
        sections.put_i16(section.non_air_count() as i16);
        // Java 26.3 skips fluid interaction for sections whose count is zero.
        sections.put_i16(fluid_count(&section.blocks));
        write_blocks(&mut sections, &section.blocks)?;
        write_biomes(&mut sections, &section.biomes)?;
    }
    // The three client-side maps are identical for now (see `Chunk::height`).
    let map = heightmap_longs(chunk, HeightmapKind::MotionBlocking, dim);
    let heightmaps = vec![
        (
            heightmap::WORLD_SURFACE,
            heightmap_longs(chunk, HeightmapKind::WorldSurface, dim),
        ),
        (heightmap::MOTION_BLOCKING, map.clone()),
        (heightmap::MOTION_BLOCKING_NO_LEAVES, map),
    ];
    Ok(LevelChunkWithLight {
        x: chunk.pos.x,
        z: chunk.pos.z,
        heightmaps,
        sections,
        block_entities,
        light: encode_light_in(chunk, dim),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_java_protocol::codec::{Decode, Encode};
    use composter_world::{ChunkGenerator, ChunkPos, FlatGenerator};

    /// Reader written from the reference's read path (`LevelChunkSection.read`,
    /// `PalettedContainer.read`, `Strategy`, `*Palette.read`, `SimpleBitStorage.get`).
    struct Rd<'a> {
        b: &'a [u8],
        p: usize,
    }

    impl Rd<'_> {
        fn u8(&mut self) -> u8 {
            self.p += 1;
            self.b[self.p - 1]
        }
        fn i16(&mut self) -> i16 {
            let v = i16::from_be_bytes([self.b[self.p], self.b[self.p + 1]]);
            self.p += 2;
            v
        }
        fn varint(&mut self) -> u32 {
            let (mut v, mut shift) = (0u32, 0);
            loop {
                let byte = self.u8();
                v |= u32::from(byte & 0x7f) << shift;
                if byte & 0x80 == 0 {
                    return v;
                }
                shift += 7;
            }
        }
        fn long(&mut self) -> u64 {
            let v = u64::from_be_bytes(self.b[self.p..self.p + 8].try_into().unwrap());
            self.p += 8;
            v
        }

        /// `PalettedContainer.read` for a container of `entries` values.
        fn container(&mut self, entries: usize, blocks: bool) -> Vec<u32> {
            let wire_bits = self.u8();
            let (palette, storage_bits): (Option<Vec<u32>>, u8) = match (blocks, wire_bits) {
                (_, 0) => (Some(vec![self.varint()]), 0),
                (true, 1..=4) => (Some(self.palette()), 4),
                (true, 5..=8) => (Some(self.palette()), wire_bits),
                (false, 1..=3) => (Some(self.palette()), wire_bits),
                (true, _) => {
                    assert_eq!(wire_bits, global_block_bits(), "global palette width");
                    (None, global_block_bits())
                }
                (false, _) => {
                    assert_eq!(wire_bits, global_biome_bits(), "global palette width");
                    (None, global_biome_bits())
                }
            };
            if storage_bits == 0 {
                return vec![palette.unwrap()[0]; entries];
            }
            let per_long = 64 / usize::from(storage_bits);
            let longs: Vec<u64> = (0..entries.div_ceil(per_long))
                .map(|_| self.long())
                .collect();
            let mask = (1u64 << storage_bits) - 1;
            (0..entries)
                .map(|i| {
                    let raw = ((longs[i / per_long]
                        >> ((i % per_long) * usize::from(storage_bits)))
                        & mask) as u32;
                    match &palette {
                        Some(p) => p[raw as usize],
                        None => raw,
                    }
                })
                .collect()
        }

        fn palette(&mut self) -> Vec<u32> {
            let n = self.varint();
            (0..n).map(|_| self.varint()).collect()
        }
    }

    fn biome(name: &str) -> u32 {
        biome_id(name).unwrap()
    }

    /// A column with several block types, one section with > 16 states (5 bit), one with more
    /// than 256 (global palette), one with biomes beyond 3 bits, and empty sections.
    fn sample_chunk() -> Chunk {
        let mut chunk = FlatGenerator.generate(ChunkPos { x: -3, z: 7 });
        // Section 4 (y 0..16): 20 distinct states -> 5 bit hash-map palette.
        for i in 0..20u32 {
            chunk.set_block((i % 16) as usize, (i / 16) as i32, 3, BlockState(1 + i));
        }
        // Section 6 (y 32..48): 300 distinct states -> global palette.
        for i in 0..300u32 {
            chunk.set_block(
                (i % 16) as usize,
                32 + (i / 16 % 16) as i32,
                (i / 256) as usize,
                BlockState(100 + i * 7),
            );
        }
        // Section 8 (y 64..80): few states, 2 bit palette repacked to 4.
        chunk.set_block(5, 70, 5, BlockState::DIRT);
        chunk.set_block(6, 71, 5, BlockState::BEDROCK);
        chunk.set_block(15, 79, 15, BlockState::GRASS_BLOCK);
        // Section 10: biomes beyond 3 bits (9 different biomes).
        let names = [
            "minecraft:plains",
            "minecraft:desert",
            "minecraft:badlands",
            "minecraft:beach",
            "minecraft:jungle",
            "minecraft:river",
            "minecraft:taiga",
            "minecraft:swamp",
            "minecraft:savanna",
        ];
        for (i, n) in names.iter().enumerate() {
            chunk.sections[10].biomes.set(i * 5, n.to_string());
        }
        // Section 12: a handful of biomes (2 bit palette).
        chunk.sections[12]
            .biomes
            .set(1, "minecraft:desert".to_string());
        chunk.sections[12]
            .biomes
            .set(2, "minecraft:river".to_string());
        // Top section: a block at the very top.
        chunk.set_block(0, 319, 0, BlockState::DIRT);
        chunk
    }

    #[test]
    fn piston_snapshot_wire_section_contains_the_facing_sticky_placeholder() {
        use composter_world::{BlockPos, Face, PistonMotion};
        let mut chunk = Chunk::new(ChunkPos { x: -1, z: 0 }, "minecraft:plains");
        let pos = BlockPos::new(-4, -61, 9);
        let state = composter_data::blocks::state_from_properties(
            "minecraft:sticky_piston",
            &[("facing", "east")],
        )
        .unwrap();
        chunk.set_block(12, -61, 9, state);
        chunk.moving_pistons.push(PistonMotion {
            pos,
            state,
            facing: Face::East,
            extending: false,
            source: true,
            base: Some(pos),
            order: 0,
            step: 0,
            current_step: 1,
        });
        let packet = encode_chunk(&chunk).unwrap();
        let mut rd = Rd {
            b: &packet.sections,
            p: 0,
        };
        assert_eq!(rd.i16(), 1);
        assert_eq!(rd.i16(), 0);
        let blocks = rd.container(4096, true);
        let expected = composter_data::blocks::state_from_properties(
            "minecraft:moving_piston",
            &[("facing", "east"), ("type", "sticky")],
        )
        .unwrap();
        assert_eq!(blocks[3 * 256 + 9 * 16 + 12], expected.0);
        assert_eq!(chunk.get_block(12, -61, 9), state);
    }

    #[test]
    fn chunk_sections_advertise_preexisting_fluids_to_java_clients() {
        use composter_data::blocks::{default_state, state_from_properties};

        let mut chunk = Chunk::new(ChunkPos { x: 0, z: 0 }, "minecraft:plains");
        let water = default_state("minecraft:water").unwrap();
        let flowing = state_from_properties("minecraft:water", &[("level", "5")]).unwrap();
        let lava = default_state("minecraft:lava").unwrap();
        let wet_slab =
            state_from_properties("minecraft:oak_slab", &[("waterlogged", "true")]).unwrap();
        let dry_slab = default_state("minecraft:oak_slab").unwrap();

        // Fully flooded section: the client must scan it for fluid interaction even before
        // any block updates. Include a mixed section below a completely dry one as well.
        for y in -64..-48 {
            for z in 0..16 {
                for x in 0..16 {
                    chunk.set_block(x, y, z, water);
                }
            }
        }
        for (x, state) in [water, water, flowing, lava, wet_slab, dry_slab]
            .into_iter()
            .enumerate()
        {
            chunk.set_block(x, -48, 0, state);
        }
        // A residual palette entry is not an occupied fluid cell.
        chunk.set_block(0, -32, 0, water);
        chunk.set_block(0, -32, 0, BlockState::DIRT);

        let packet = encode_chunk(&chunk).unwrap();
        let mut rd = Rd { b: &packet.sections, p: 0 };
        for (non_empty, fluid) in [(4096, 4096), (6, 5), (1, 0)] {
            assert_eq!(rd.i16(), non_empty);
            assert_eq!(rd.i16(), fluid);
            rd.container(4096, true);
            rd.container(64, false);
        }
    }

    fn decode_and_compare(chunk: &Chunk) {
        let packet = encode_chunk(chunk).unwrap();
        // Whole packet survives the protocol crate's own codec.
        let bytes = packet.encode_to_vec().unwrap();
        let packet = LevelChunkWithLight::decode_exact(&bytes).unwrap();
        assert_eq!((packet.x, packet.z), (chunk.pos.x, chunk.pos.z));

        let mut rd = Rd {
            b: &packet.sections,
            p: 0,
        };
        for (si, section) in chunk.sections.iter().enumerate() {
            let non_empty = rd.i16();
            let _fluid = rd.i16();
            assert_eq!(
                non_empty as u16,
                section.non_air_count(),
                "section {si} block count"
            );
            let blocks = rd.container(4096, true);
            for (i, id) in blocks.iter().enumerate() {
                assert_eq!(*id, section.blocks.get(i).0, "section {si} block {i}");
            }
            let biomes = rd.container(64, false);
            for (i, id) in biomes.iter().enumerate() {
                assert_eq!(*id, biome(section.biomes.get(i)), "section {si} biome {i}");
            }
        }
        assert_eq!(rd.p, packet.sections.len(), "section data fully consumed");

        // Heightmaps: 9 bits, 7 per long, 37 longs.
        assert_eq!(packet.heightmaps.len(), 3);
        for (kind, longs) in &packet.heightmaps {
            assert!([1, 4, 5].contains(kind));
            assert_eq!(longs.len(), 37);
            for i in 0..256usize {
                let v = (longs[i / 7] as u64 >> ((i % 7) * 9)) & 0x1ff;
                assert_eq!(
                    v as u16,
                    chunk.heightmap(HeightmapKind::MotionBlocking)[i],
                    "height {i}"
                );
            }
        }

        // Light: 26 light sections, arrays only for set mask bits, in ascending order.
        let check =
            |layers: Vec<&LightArray>, mask: &BitSet, empty: &BitSet, arrays: &[Vec<u8>]| {
                assert_eq!(layers.len(), 26);
                let mut next = arrays.iter();
                for (i, layer) in layers.iter().enumerate() {
                    let zero = layer.iter().all(|b| *b == 0);
                    assert_eq!(empty.get(i), zero, "empty bit {i}");
                    assert_eq!(mask.get(i), !zero, "mask bit {i}");
                    if !zero {
                        assert_eq!(
                            next.next().unwrap().as_slice(),
                            layer.as_slice(),
                            "light layer {i}"
                        );
                    }
                }
                assert!(next.next().is_none());
                assert!(mask.iter_ones().all(|i| i < 26) && empty.iter_ones().all(|i| i < 26));
            };
        let l = &packet.light;
        check(
            chunk.sky_light_layers().collect(),
            &l.sky_mask,
            &l.empty_sky_mask,
            &l.sky_updates,
        );
        check(
            chunk.block_light_layers().collect(),
            &l.block_mask,
            &l.empty_block_mask,
            &l.block_updates,
        );
    }

    #[test]
    fn round_trips_every_block_of_a_mixed_chunk() {
        let chunk = sample_chunk();
        // The sample really covers the interesting widths.
        assert_eq!(chunk.sections[4].blocks.bits_per_entry(), 5);
        assert!(chunk.sections[6].blocks.bits_per_entry() >= 9);
        assert_eq!(chunk.sections[8].blocks.bits_per_entry(), 2);
        assert_eq!(chunk.sections[1].blocks.bits_per_entry(), 0);
        assert!(chunk.sections[10].biomes.bits_per_entry() >= 4);
        assert_eq!(chunk.sections[12].biomes.bits_per_entry(), 2);
        decode_and_compare(&chunk);
    }

    #[test]
    fn flat_chunk_and_empty_chunk() {
        decode_and_compare(&FlatGenerator.generate(ChunkPos { x: 0, z: 0 }));
        decode_and_compare(&Chunk::new(ChunkPos { x: 1, z: 1 }, "minecraft:plains"));
    }

    #[test]
    fn flat_chunk_layout_details() {
        let packet = encode_chunk(&FlatGenerator.generate(ChunkPos { x: 0, z: 0 })).unwrap();
        // First section: 1024 non-air blocks, no fluids, 4-bit palette of 4 states.
        assert_eq!(&packet.sections[..5], &[0x04, 0x00, 0x00, 0x00, 4]);
        // An air-only section is: count 0, fluid 0, bits 0, id 0, biome bits 0, biome id.
        let single = [0, 0, 0, 0, 0, 0, 0, biome("minecraft:plains") as u8];
        assert!(packet.sections.windows(single.len()).any(|w| w == single));
        // Below-world sky light is empty, the layer above the world is full.
        assert!(packet.light.empty_sky_mask.get(0));
        assert!(packet.light.sky_mask.get(25));
        assert!(packet.light.block_mask.iter_ones().next().is_none());
        assert_eq!(packet.light.empty_block_mask.iter_ones().count(), 26);
    }

    #[test]
    fn rejects_unknown_ids() {
        let mut chunk = Chunk::new(ChunkPos { x: 0, z: 0 }, "minecraft:not_a_biome");
        assert_eq!(
            encode_chunk(&chunk).unwrap_err(),
            ChunkEncodeError::UnknownBiome("minecraft:not_a_biome".into())
        );
        chunk = Chunk::new(ChunkPos { x: 0, z: 0 }, "minecraft:plains");
        chunk.set_block(0, 0, 0, BlockState(BLOCK_STATE_COUNT));
        assert_eq!(
            encode_chunk(&chunk).unwrap_err(),
            ChunkEncodeError::InvalidBlockState(BLOCK_STATE_COUNT)
        );
        chunk.sections.pop();
        assert_eq!(
            encode_chunk(&chunk).unwrap_err(),
            ChunkEncodeError::BadSectionCount(23)
        );
    }

    #[test]
    fn widths_are_derived_from_registry_sizes() {
        assert_eq!(global_block_bits(), 16);
        assert_eq!(ceil_log2(1), 0);
        assert_eq!(ceil_log2(2), 1);
        assert_eq!(ceil_log2(385), 9);
        assert!(global_biome_bits() >= 4);
    }

    /// Checks the hard-coded state count against the reference report; skipped without it.
    #[test]
    fn block_state_count_matches_reference_report() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.reference/java-26.3/reports/blocks.json");
        let Ok(text) = std::fs::read_to_string(&path) else {
            eprintln!("skipped: {} not found", path.display());
            return;
        };
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        let (mut count, mut max) = (0u32, 0u32);
        for block in json.as_object().unwrap().values() {
            for state in block["states"].as_array().unwrap() {
                count += 1;
                max = max.max(state["id"].as_u64().unwrap() as u32);
            }
        }
        assert_eq!(count, BLOCK_STATE_COUNT);
        assert_eq!(max, BLOCK_STATE_COUNT - 1);
    }
}

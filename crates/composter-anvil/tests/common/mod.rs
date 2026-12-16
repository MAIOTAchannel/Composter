#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use composter_data::blocks;
use composter_world::{BlockState, Chunk, ChunkPos, HeightmapKind, Section};

pub struct TempWorld(pub PathBuf);

impl TempWorld {
    pub fn new(tag: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "composter-anvil-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub fn region_dir(&self) -> PathBuf {
        self.0.join("dimensions/minecraft/overworld/region")
    }

    pub fn region_file(&self, rx: i32, rz: i32) -> PathBuf {
        self.region_dir().join(format!("r.{rx}.{rz}.mca"))
    }
}

impl Drop for TempWorld {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn at(x: i32, z: i32) -> ChunkPos {
    ChunkPos { x, z }
}

pub const BIOMES: [&str; 12] = [
    "minecraft:plains",
    "minecraft:desert",
    "minecraft:forest",
    "minecraft:taiga",
    "minecraft:swamp",
    "minecraft:river",
    "minecraft:ocean",
    "minecraft:jungle",
    "minecraft:badlands",
    "minecraft:savanna",
    "minecraft:beach",
    "minecraft:cherry_grove",
];

/// A chunk exercising every palette regime: >256 distinct states in one section,
/// states with properties, a uniform section, empty sections and varied biomes.
pub fn rich_chunk(pos: ChunkPos) -> Chunk {
    let mut chunk = Chunk::new(pos, "minecraft:plains");
    // Section 0 (y -64..-48): 300 distinct states, so the palette needs 9 bits.
    for i in 0..300usize {
        let (x, z, y) = (i % 16, (i / 16) % 16, -64 + (i / 256) as i32);
        chunk.set_block(x, y, z, BlockState(1 + i as u32));
    }
    // Section 5: states with properties.
    let samples = [
        (
            "minecraft:oak_stairs",
            vec![("facing", "south"), ("half", "top")],
        ),
        (
            "minecraft:oak_stairs",
            vec![("shape", "outer_left"), ("waterlogged", "true")],
        ),
        (
            "minecraft:redstone_wire",
            vec![("power", "13"), ("north", "side")],
        ),
        ("minecraft:water", vec![("level", "5")]),
        ("minecraft:grass_block", vec![("snowy", "true")]),
        ("minecraft:oak_log", vec![("axis", "z")]),
        (
            "minecraft:lever",
            vec![("face", "wall"), ("powered", "true")],
        ),
    ];
    for (i, (name, props)) in samples.iter().enumerate() {
        let state = blocks::state_from_properties(name, props).unwrap();
        chunk.set_block(i, 20, 3, state);
        // Default states are written as plain names; mix both forms.
        chunk.set_block(i, 21, 3, blocks::default_state(name).unwrap());
    }
    // Section 10 (y 96..112): one block type everywhere, no data array on disk.
    for y in 96..112 {
        chunk.fill_layer(y, BlockState::BEDROCK);
    }
    // A column reaching the top of the world.
    chunk.set_block(15, 319, 15, BlockState::DIRT);
    // Biomes: 12 distinct (needs the wide palette), 3, 5, and the rest uniform.
    for i in 0..64 {
        chunk.sections[0].biomes.set(i, BIOMES[i % 12].to_string());
        chunk.sections[1].biomes.set(i, BIOMES[i % 3].to_string());
        chunk.sections[2].biomes.set(i, BIOMES[i % 5].to_string());
    }
    chunk.sections[7]
        .biomes
        .set(10, "minecraft:river".to_string());
    // Block light on two sections.
    let mut light = Box::new([0u8; 2048]);
    for (i, b) in light.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    chunk.sections[5].block_light = Some(light);
    chunk
}

/// A cheap, varied chunk for bulk tests: the seed picks the surface height.
pub fn simple_chunk(pos: ChunkPos, seed: i32) -> Chunk {
    let mut chunk = Chunk::new(pos, "minecraft:plains");
    chunk.fill_layer(-64, BlockState::BEDROCK);
    chunk.fill_layer(-63 + seed.rem_euclid(40), BlockState::GRASS_BLOCK);
    chunk.set_block(
        (pos.x & 15) as usize,
        100,
        (pos.z & 15) as usize,
        BlockState(100 + seed.rem_euclid(1000) as u32),
    );
    chunk
}

pub fn assert_same_content(a: &Chunk, b: &Chunk, compare_light: bool) {
    assert_eq!(a.pos, b.pos);
    assert_eq!(a.sections.len(), b.sections.len());
    for (i, (sa, sb)) in a.sections.iter().zip(&b.sections).enumerate() {
        for idx in 0..4096 {
            assert_eq!(
                sa.blocks.get(idx),
                sb.blocks.get(idx),
                "section {i} block {idx}"
            );
        }
        for idx in 0..64 {
            assert_eq!(
                sa.biomes.get(idx),
                sb.biomes.get(idx),
                "section {i} biome {idx}"
            );
        }
        assert_eq!(sa.non_air_count(), sb.non_air_count(), "section {i}");
    }
    assert_eq!(
        a.heightmap(HeightmapKind::WorldSurface),
        b.heightmap(HeightmapKind::WorldSurface)
    );
    if compare_light {
        let sky = |c: &Chunk| c.sky_light_layers().map(|l| l.to_vec()).collect::<Vec<_>>();
        let blk = |c: &Chunk| {
            c.block_light_layers()
                .map(|l| l.to_vec())
                .collect::<Vec<_>>()
        };
        assert_eq!(sky(a), sky(b));
        assert_eq!(blk(a), blk(b));
    }
}

pub fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).unwrap().len()
}

pub fn section_of(chunk: &Chunk, i: usize) -> &Section {
    &chunk.sections[i]
}

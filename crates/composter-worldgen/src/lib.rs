//! Procedural overworld generator for the Java Edition 26.3 data model.
//!
//! [`NoiseGenerator`] is a pure function from `(seed, chunk position)` to a [`Chunk`]:
//! it holds no mutable state, is `Send + Sync`, and generating chunks in any order or
//! from several threads gives identical results. Features that cross chunk borders
//! (trees, ore veins) are derived from positions alone and replayed by every chunk
//! they touch.
//!
//! The terrain does not reproduce vanilla's for a seed. It has continents and oceans,
//! beaches, plains, hills, mountains, rivers, 22 biomes, cheese/spaghetti caves, ores,
//! trees and ground plants. Water is only ever placed above terrain at or below sea
//! level (`y <= 62`) and caves never reach it, so the static world has no unsupported
//! fluid.

mod blocks;
mod buf;
mod caves;
mod decor;
mod noise;
mod ores;
mod terrain;
pub mod vanilla;

use std::sync::Arc;

use composter_world::{
    BlockPos, BlockState, Chunk, ChunkGenerator, ChunkPos, PalettedStorage, Section, SpawnColumn,
};

use crate::blocks::Blocks;
use crate::buf::{Buf, MIN_Y, id};
use crate::caves::CaveNoise;
use crate::noise::{hash, unit};
use crate::terrain::{Column, Sample, Surface, Terrain, WATER_TOP};

pub use crate::terrain::{Biome, SEA_LEVEL};

/// Overworld generator driven by gradient noise. See the crate documentation.
pub struct NoiseGenerator {
    seed: i64,
    terrain: Terrain,
    blocks: Blocks,
    caves: CaveNoise,
}

impl NoiseGenerator {
    pub fn new(seed: i64) -> Self {
        let s = seed as u64;
        Self {
            seed,
            terrain: Terrain::new(s),
            blocks: Blocks::new(),
            caves: CaveNoise::new(s),
        }
    }

    pub fn seed(&self) -> i64 {
        self.seed
    }

    /// Y of the highest natural terrain block (stone, dirt, sand, ...) of a column,
    /// before water, trees and plants.
    pub fn terrain_height(&self, x: i32, z: i32) -> i32 {
        self.terrain.sample(x, z).h
    }

    /// Biome of the column (the same value the chunk generator stores for it).
    pub fn biome_at(&self, x: i32, z: i32) -> Biome {
        self.terrain.biome_of(&self.terrain.sample(x, z))
    }

    /// Generates one chunk. Pure: depends only on the seed and `pos`.
    pub fn generate_chunk(&self, pos: ChunkPos) -> Chunk {
        let (x0, z0) = (pos.x * 16, pos.z * 16);
        let samples: Vec<Sample> = (0..18 * 18)
            .map(|i| self.terrain.sample(x0 - 1 + i % 18, z0 - 1 + i / 18))
            .collect();
        let get = |x: i32, z: i32| samples[((z - z0 + 1) * 18 + (x - x0 + 1)) as usize];
        let cols: Vec<Column> = (0..256)
            .map(|i| self.terrain.column(x0 + i % 16, z0 + i / 16, &get))
            .collect();

        let mut buf = Buf::new(pos.x, pos.z);
        self.fill_terrain(&mut buf, &cols);
        self.carve_caves(&mut buf, &cols);
        self.place_ores(pos.x, pos.z, &mut buf, &cols);
        self.decorate_ground(&mut buf, &cols, &get);
        self.place_trees(&mut buf);
        self.assemble(pos, &buf, &cols)
    }

    fn base_block(&self, wx: i32, y: i32, wz: i32) -> BlockState {
        // Deepslate below y=0, fading into stone over the next 8 layers.
        let deep = y < 0
            || (y < 8
                && unit(hash(
                    self.seed as u64,
                    i64::from(wx),
                    i64::from(y),
                    i64::from(wz),
                    5,
                )) < f64::from(8 - y) / 8.0);
        if deep {
            self.blocks.deepslate
        } else {
            self.blocks.stone
        }
    }

    fn fill_terrain(&self, buf: &mut Buf, cols: &[Column]) {
        let b = &self.blocks;
        let seed = self.seed as u64;
        for lz in 0..16usize {
            for lx in 0..16usize {
                let col = &cols[lz * 16 + lx];
                let (wx, wz) = (buf.x0 + lx as i32, buf.z0 + lz as i32);
                let h = col.h;
                for y in MIN_Y..=h {
                    buf.set(lx, y, lz, self.base_block(wx, y, wz));
                }
                let soil_depth = 3 + (hash(seed, i64::from(wx), i64::from(wz), 6, 0) & 1) as i32;
                let layers: &[(BlockState, i32)] = match col.surface {
                    Surface::Grass => &[(b.grass, 1), (b.dirt, soil_depth)],
                    Surface::SnowyGrass => &[(b.grass_snowy, 1), (b.dirt, soil_depth)],
                    Surface::Podzol => &[(b.podzol, 1), (b.dirt, soil_depth)],
                    Surface::DesertSand => &[(b.sand, 4), (b.sandstone, 4)],
                    Surface::BeachSand => &[(b.sand, 3), (b.sandstone, 2)],
                    Surface::SeaSand => &[(b.sand, 3)],
                    Surface::Gravel => &[(b.gravel, 3)],
                    Surface::Clay => &[(b.clay, 2)],
                    Surface::Stone => &[],
                    Surface::Snowcap => &[(
                        if col.patch > 0.5 {
                            b.packed_ice
                        } else {
                            b.snow_block
                        },
                        2,
                    )],
                };
                let mut y = h;
                for &(state, depth) in layers {
                    for _ in 0..depth {
                        if y >= MIN_Y + 5 {
                            buf.set(lx, y, lz, state);
                        }
                        y -= 1;
                    }
                }
                // Bedrock floor, thinning out over four layers.
                buf.set(lx, MIN_Y, lz, b.bedrock);
                for y in MIN_Y + 1..MIN_Y + 5 {
                    let keep = f64::from(MIN_Y + 5 - y) / 5.0;
                    if unit(hash(seed, i64::from(wx), i64::from(y), i64::from(wz), 7)) < keep {
                        buf.set(lx, y, lz, b.bedrock);
                    }
                }
                // Water above the terrain, up to sea level.
                for y in h + 1..=WATER_TOP {
                    buf.set(lx, y, lz, b.water);
                }
                if h < WATER_TOP && col.biome.is_frozen_water() && col.patch > -0.4 {
                    buf.set(lx, WATER_TOP, lz, b.ice);
                }
                if col.surface == Surface::SnowyGrass && !col.entrance {
                    buf.set(lx, h + 1, lz, b.snow_layer);
                }
            }
        }
    }

    fn assemble(&self, pos: ChunkPos, buf: &Buf, cols: &[Column]) -> Chunk {
        // Biomes: one value per 4x4 column cell, the same for the whole height.
        let mut names: Vec<String> = Vec::new();
        let mut cell_idx = [0usize; 16];
        for qz in 0..4 {
            for qx in 0..4 {
                let name = cols[(qz * 4 + 1) * 16 + qx * 4 + 1].biome.name();
                let at = names.iter().position(|n| n == name).unwrap_or_else(|| {
                    names.push(name.to_string());
                    names.len() - 1
                });
                cell_idx[qz * 4 + qx] = at;
            }
        }
        let biome_indices: Vec<usize> =
            (0..64).map(|i| cell_idx[(i / 4) % 4 * 4 + i % 4]).collect();
        let biomes = PalettedStorage::from_palette_indices(names, &biome_indices)
            .expect("biome palette is never empty");

        let mut sections = Vec::with_capacity(24);
        let mut indices = vec![0usize; 4096];
        for s in 0..24 {
            let slice = &buf.data[s * 4096..(s + 1) * 4096];
            let mut palette: Vec<BlockState> = Vec::new();
            let (mut last, mut last_at) = (u16::MAX, 0usize);
            for (i, &v) in slice.iter().enumerate() {
                if v != last {
                    last = v;
                    last_at = palette.iter().position(|p| id(*p) == v).unwrap_or_else(|| {
                        palette.push(BlockState(u32::from(v)));
                        palette.len() - 1
                    });
                }
                indices[i] = last_at;
            }
            let storage = PalettedStorage::from_palette_indices(palette, &indices)
                .expect("section palette is never empty");
            sections.push(
                Section::from_storage(storage, biomes.clone())
                    .expect("section storages have the right sizes"),
            );
        }
        Chunk::from_sections(pos, sections, true).expect("24 sections")
    }

    /// Finds a dry-land column near the origin: a natural top block of grass, sand,
    /// dirt, stone, gravel or snow at `y >= 64` with two air blocks above it.
    pub fn find_spawn(&self) -> Option<SpawnColumn> {
        let ground = [
            self.blocks.grass,
            self.blocks.grass_snowy,
            self.blocks.podzol,
            self.blocks.sand,
            self.blocks.dirt,
            self.blocks.gravel,
            self.blocks.stone,
            self.blocks.snow_block,
            self.blocks.snow_layer,
            self.blocks.sandstone,
        ];
        let mut cached: Option<Chunk> = None;
        for r in 0..=1024i32 {
            let step = if r < 16 { 1 } else { 4 };
            let mut ring = Vec::new();
            if r == 0 {
                ring.push((0, 0));
            } else {
                let mut i = -r;
                while i <= r {
                    ring.extend([(i, -r), (i, r), (-r, i), (r, i)]);
                    i += step;
                }
            }
            for (x, z) in ring {
                let s = self.terrain.sample(x, z);
                let biome = self.terrain.biome_of(&s);
                if s.h < 64
                    || biome.is_ocean()
                    || matches!(biome, Biome::River | Biome::FrozenRiver)
                {
                    continue;
                }
                let pos = BlockPos::new(x, 0, z).chunk();
                if cached.as_ref().is_none_or(|c| c.pos != pos) {
                    cached = Some(self.generate_chunk(pos));
                }
                let chunk = cached.as_ref()?;
                let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
                let top = i32::from(chunk.height(composter_world::HeightmapKind::WorldSurface, lx, lz))
                    + MIN_Y
                    - 1;
                if top >= 64
                    && ground.contains(&chunk.get_block(lx, top, lz))
                    && chunk.get_block(lx, top + 1, lz).is_air()
                    && chunk.get_block(lx, top + 2, lz).is_air()
                {
                    return Some(SpawnColumn {
                        x,
                        z,
                        surface_y: top,
                    });
                }
            }
        }
        None
    }
}

impl ChunkGenerator for NoiseGenerator {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        self.generate_chunk(pos)
    }

    fn sea_level(&self) -> i32 {
        SEA_LEVEL
    }

    fn is_flat(&self) -> bool {
        false
    }

    fn spawn_column(&self) -> Option<SpawnColumn> {
        self.find_spawn()
    }
}

/// A cloneable handle to one [`NoiseGenerator`], so several chunk-generation threads can
/// share it (`generate_chunk` takes `&self`).
#[derive(Clone)]
pub struct SharedGenerator(pub Arc<NoiseGenerator>);

impl SharedGenerator {
    pub fn new(seed: i64) -> Self {
        Self(Arc::new(NoiseGenerator::new(seed)))
    }
}

impl ChunkGenerator for SharedGenerator {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        self.0.generate_chunk(pos)
    }

    fn sea_level(&self) -> i32 {
        SEA_LEVEL
    }

    fn is_flat(&self) -> bool {
        false
    }

    fn spawn_column(&self) -> Option<SpawnColumn> {
        self.0.find_spawn()
    }
}

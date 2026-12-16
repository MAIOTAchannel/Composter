//! Proto chunks and the noise based terrain fill (`NoiseChunk` / `doFill`).

use std::sync::Arc;


use super::aquifer::Aquifer;
use super::density::{BeardifierSource, SamplerContext, Volume};
use super::settings::Compiled;

/// A chunk under construction: block state ids plus the worldgen heightmaps.
#[derive(Clone)]
pub struct ProtoChunk {
    pub x: i32,
    pub z: i32,
    pub min_y: i32,
    pub height: i32,
    /// Index `((y - min_y) * 16 + z) * 16 + x`.
    pub blocks: Vec<u16>,
    /// `getFirstAvailable` of `WORLD_SURFACE_WG`: highest non-air y + 1 (absolute).
    pub world_surface_wg: [i32; 256],
    /// Same for `OCEAN_FLOOR_WG` (blocks that block motion).
    pub ocean_floor_wg: [i32; 256],
    /// Scheduled aquifer water directly above lava, in noise fill order.
    /// Store only these contacts, not every water block in the chunk.
    pub(crate) aquifer_contacts: Vec<(i32, i32, i32)>,
    air: u16,
}

impl ProtoChunk {
    pub fn new(x: i32, z: i32, min_y: i32, height: i32, air: u16) -> Self {
        Self {
            x,
            z,
            min_y,
            height,
            blocks: vec![air; (height * 256) as usize],
            world_surface_wg: [min_y; 256],
            ocean_floor_wg: [min_y; 256],
            aquifer_contacts: Vec::new(),
            air,
        }
    }

    #[inline]
    pub fn index(&self, lx: usize, y: i32, lz: usize) -> usize {
        (((y - self.min_y) as usize) * 16 + lz) * 16 + lx
    }

    #[inline]
    pub fn get(&self, lx: usize, y: i32, lz: usize) -> u16 {
        if y < self.min_y || y >= self.min_y + self.height {
            return self.air;
        }
        self.blocks[self.index(lx, y, lz)]
    }

    /// Sets a block, maintaining the worldgen heightmaps like `ProtoChunk.setBlockState`.
    pub fn set(&mut self, lx: usize, y: i32, lz: usize, state: u16) {
        if y < self.min_y || y >= self.min_y + self.height {
            return;
        }
        let i = self.index(lx, y, lz);
        self.blocks[i] = state;
        let hm = lz * 16 + lx;
        let min_y = self.min_y;
        update_heightmap(&mut self.world_surface_wg[hm], &self.blocks, lx, y, lz, min_y, |st| {
            !composter_data::blocks::is_air(composter_world::BlockState(st as u32))
        });
        update_heightmap(&mut self.ocean_floor_wg[hm], &self.blocks, lx, y, lz, min_y, |st| {
            super::feature::heightmap_blocks_motion(st, true)
        });
    }

    /// Grows the chunk to `height` blocks (air on top): the noise of the nether and the end
    /// fills only the lower 128 blocks of their 256 block tall dimensions.
    pub fn extend_height(&mut self, height: i32) {
        if height > self.height {
            self.blocks.resize((height * 256) as usize, self.air);
            self.height = height;
        }
    }

    /// `getHeight(WORLD_SURFACE_WG)`: y of the highest non-air block.
    pub fn surface_height(&self, lx: usize, lz: usize) -> i32 {
        self.world_surface_wg[lz * 16 + lx] - 1
    }

    pub fn ocean_floor_height(&self, lx: usize, lz: usize) -> i32 {
        self.ocean_floor_wg[lz * 16 + lx] - 1
    }

    /// Highest section index containing a non-air block (`getHighestFilledSectionIndex`),
    /// as the highest block y of that section.
    pub fn highest_filled_block_y(&self) -> i32 {
        let mut max_y = self.min_y - 1;
        for z in 0..16 {
            for x in 0..16 {
                max_y = max_y.max(self.surface_height(x, z));
            }
        }
        // sections are 16 tall
        let section = (max_y - self.min_y).div_euclid(16);
        self.min_y + section * 16 + 15
    }
}

#[allow(clippy::too_many_arguments)]
fn update_heightmap(
    first: &mut i32,
    blocks: &[u16],
    lx: usize,
    y: i32,
    lz: usize,
    min_y: i32,
    opaque: impl Fn(u16) -> bool,
) {
    if y <= *first - 2 {
        return;
    }
    if opaque(blocks[(((y - min_y) as usize) * 16 + lz) * 16 + lx]) {
        if y >= *first {
            *first = y + 1;
        }
    } else if *first - 1 == y {
        // The highest block was removed: scan down for the next one.
        let mut yy = y - 1;
        while yy >= min_y {
            if opaque(blocks[(((yy - min_y) as usize) * 16 + lz) * 16 + lx]) {
                *first = yy + 1;
                return;
            }
            yy -= 1;
        }
        *first = min_y;
    }
}

/// State of one chunk (or column) of terrain generation: the sampler context with its
/// caches and the aquifer.
pub struct NoiseChunk<'a> {
    pub compiled: &'a Compiled,
    pub ctx: SamplerContext,
    pub volume: Volume,
    pub aquifer: Option<Aquifer<'a>>,
}

impl<'a> NoiseChunk<'a> {
    pub fn new(compiled: &'a Compiled, volume: Volume) -> Self {
        Self::with_beardifier(compiled, volume, None)
    }

    /// A noise chunk whose `beardifier` density comes from `beardifier` (structure terrain adaptation).
    pub fn with_beardifier(compiled: &'a Compiled, volume: Volume, beardifier: Option<Arc<dyn BeardifierSource>>) -> Self {
        let mut ctx = SamplerContext::new(true);
        ctx.beardifier = beardifier;
        let aquifer = compiled.aquifer.as_ref().map(|samplers| {
            Aquifer::new(
                &mut ctx,
                samplers,
                &compiled.picker,
                compiled.aquifer_blocks,
                compiled.state.random_factory("minecraft:aquifer"),
                &volume,
            )
        });
        Self {
            compiled,
            ctx,
            volume,
            aquifer,
        }
    }

    /// `aquifer.computeSubstance` with the disabled-aquifer fallback.
    pub fn substance(&mut self, x: i32, y: i32, z: i32, density: f32) -> Option<u16> {
        match &mut self.aquifer {
            Some(a) => a.compute_substance(&mut self.ctx, x, y, z, density as f64),
            None => {
                if density as f64 > 0.0 {
                    None
                } else {
                    let st = self.compiled.picker.compute(x, y, z);
                    Some(st.at(y, self.compiled.settings.air))
                }
            }
        }
    }

    /// `NoiseBasedChunkGenerator.doFill`.
    pub fn fill(&mut self, chunk: &mut ProtoChunk) {
        let vol = self.volume;
        let mut buf = vec![0.0f32; vol.len()];
        self.compiled
            .final_density
            .sample_volume(&mut self.ctx, &vol, &mut buf);
        let air = self.compiled.settings.air;
        let default_block = self.compiled.settings.default_block;
        for z in 0..vol.size[2] {
            let bz = vol.block(2, z);
            for x in 0..vol.size[0] {
                let bx = vol.block(0, x);
                let mut scheduled_water_above = false;
                for y in (0..vol.size[1]).rev() {
                    let by = vol.block(1, y);
                    let density = buf[vol.index(x, y, z)];
                    let state = self.substance(bx, by, bz, density).unwrap_or(default_block);
                    // NoiseBasedChunkGenerator.doFill marks fluids only when the
                    // aquifer requested a tick. Y descends within each column.
                    if scheduled_water_above && state == self.compiled.aquifer_blocks.lava {
                        chunk.aquifer_contacts.push((bx, by, bz));
                    }
                    scheduled_water_above = state == self.compiled.aquifer_blocks.water
                        && self.aquifer.as_ref().is_some_and(|a| a.schedule_fluid_update);
                    if state != air {
                        chunk.set(x as usize, by, z as usize, state);
                    }
                }
            }
        }
    }
}

/// The base column (stone / fluid / air) at `x, z` as vanilla's `getBaseColumn` yields it,
/// bottom to top.
pub fn base_column(compiled: &Compiled, x: i32, z: i32) -> Vec<u16> {
    let s = &compiled.settings;
    let vol = Volume::new([1, s.height, 1], [x, s.min_y, z]);
    let mut nc = NoiseChunk::new(compiled, vol);
    let mut buf = vec![0.0f32; vol.len()];
    compiled
        .final_density
        .sample_volume(&mut nc.ctx, &vol, &mut buf);
    let mut out = vec![s.default_block; s.height as usize];
    for y in (0..s.height).rev() {
        let by = s.min_y + y;
        let density = buf[vol.index(0, y, 0)];
        out[y as usize] = nc.substance(x, by, z, density).unwrap_or(s.default_block);
    }
    out
}

/// Generates the noise-only terrain of a chunk.
pub fn fill_chunk(
    compiled: &Compiled,
    cx: i32,
    cz: i32,
    beardifier: Option<Arc<dyn BeardifierSource>>,
) -> (ProtoChunk, NoiseChunk<'_>) {
    let s = &compiled.settings;
    let vol = Volume::new([16, s.height, 16], [cx * 16, s.min_y, cz * 16]);
    let mut nc = NoiseChunk::with_beardifier(compiled, vol, beardifier);
    let mut chunk = ProtoChunk::new(cx, cz, s.min_y, s.height, s.air);
    nc.fill(&mut chunk);
    (chunk, nc)
}

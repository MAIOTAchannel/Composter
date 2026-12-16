//! `/place`: runs a feature, jigsaw, structure or template placement against a snapshot of the live
//! world and returns the writes, instead of writing into a chunk that is being generated.
//!
//! A [`Region`] sees the 3x3 chunks around its centre, so a placement that spans several chunks
//! runs once per chunk (the way structure pieces are placed during generation), each clipped to its
//! chunk and seeing the writes of the chunks done before it.

use std::collections::{BTreeMap, HashMap};

use composter_world::{BlockState, PlaceError, PlaceOutput, PlaceRequest, PlaceWorld};

use super::bbox::BoundingBox;
use super::pieces::{self, Post};
use super::place::{self, Liquid, PlaceSettings, Proc};
use super::template::{self, Mirror, Pos, Rotation};
use crate::vanilla::chunk::ProtoChunk;
use crate::vanilla::data::WorldgenData;
use crate::vanilla::feature::{DecoRandom, Region, Tags};
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{LegacyRandom, WorldgenRandom};

/// The live blocks of the chunks a placement touches, as `ProtoChunk`s.
struct Snapshot<'w> {
    world: &'w dyn PlaceWorld,
    chunks: HashMap<(i32, i32), ProtoChunk>,
}

impl Snapshot<'_> {
    fn ensure(&mut self, g: &VanillaGenerator, cx: i32, cz: i32) {
        if self.chunks.contains_key(&(cx, cz)) {
            return;
        }
        let (min_y, height) = (g.min_y(), g.build_height());
        let mut proto = ProtoChunk::new(cx, cz, min_y, height, 0);
        if self.world.is_loaded(cx, cz) {
            for lz in 0..16 {
                for lx in 0..16 {
                    let (x, z) = (cx * 16 + lx as i32, cz * 16 + lz as i32);
                    let (mut surface, mut floor) = (min_y, min_y);
                    for y in min_y..min_y + height {
                        let Some(state) = self.world.block(x, y, z) else { continue };
                        let at = proto.index(lx, y, lz);
                        proto.blocks[at] = state as u16;
                        let state = BlockState(state);
                        if !state.is_air() {
                            surface = y + 1;
                        }
                        if crate::vanilla::feature::heightmap_blocks_motion(state.0 as u16, true) {
                            floor = y + 1;
                        }
                    }
                    proto.world_surface_wg[lz * 16 + lx] = surface;
                    proto.ocean_floor_wg[lz * 16 + lx] = floor;
                }
            }
        }
        self.chunks.insert((cx, cz), proto);
    }

    fn around(&mut self, g: &VanillaGenerator, cx: i32, cz: i32) {
        for dz in -1..=1 {
            for dx in -1..=1 {
                self.ensure(g, cx + dx, cz + dz);
            }
        }
    }

    fn refs(&self, cx: i32, cz: i32) -> Vec<&ProtoChunk> {
        let mut out = Vec::with_capacity(9);
        for dz in -1..=1 {
            for dx in -1..=1 {
                out.push(&self.chunks[&(cx + dx, cz + dz)]);
            }
        }
        out
    }

    fn set(&mut self, (x, y, z): Pos, state: u16) {
        if let Some(proto) = self.chunks.get_mut(&(x >> 4, z >> 4)) {
            proto.set((x & 15) as usize, y, (z & 15) as usize, state);
        }
    }
}

fn chunk_range(a: Pos, b: Pos) -> ((i32, i32), (i32, i32)) {
    ((a.0.min(b.0) >> 4, a.2.min(b.2) >> 4), (a.0.max(b.0) >> 4, a.2.max(b.2) >> 4))
}

impl VanillaGenerator {
    /// Runs `place` for every chunk of the inclusive chunk range against a snapshot of `world`;
    /// chunks that are not loaded are skipped when `skip_unloaded` and fail the placement
    /// otherwise.
    fn place_over(
        &self,
        world: &dyn PlaceWorld,
        range: ((i32, i32), (i32, i32)),
        skip_unloaded: bool,
        mut place: impl FnMut(&mut Region, BoundingBox),
    ) -> Result<PlaceOutput, PlaceError> {
        let ((x0, z0), (x1, z1)) = range;
        let mut snap = Snapshot { world, chunks: HashMap::new() };
        let mut blocks: BTreeMap<Pos, u16> = BTreeMap::new();
        let mut entities = BTreeMap::new();
        let mut biomes = Vec::new();
        let mut template_mobs = Vec::new();
        let (min_y, height) = (self.min_y(), self.build_height());
        for cz in z0..=z1 {
            for cx in x0..=x1 {
                if !world.is_loaded(cx, cz) {
                    if skip_unloaded {
                        continue;
                    }
                    return Err(PlaceError::NotLoaded);
                }
                snap.around(self, cx, cz);
                let lookup = self.lookup_for(cx, cz);
                let (writes, made) = {
                    let mut region = Region::new(snap.refs(cx, cz), cx, cz, &lookup);
                    region.sea_level = self.compiled.settings.sea_level;
                    region.gen_height = self.height();
                    region.seed = self.compiled.state.seed;
                    place(&mut region, BoundingBox::of_chunk(cx, cz, min_y, min_y + height - 1));
                    template_mobs.extend(region.command_mobs);
                    for (i, id) in region.biome_edits {
                        let at = super::world::quart_origin(cx, cz, min_y, i);
                        biomes.push((at, crate::vanilla::biome::biome_name(id).to_owned()));
                    }
                    (region.writes, region.block_entities)
                };
                for (at, _, state) in writes {
                    blocks.insert(at, state);
                    snap.set(at, state);
                }
                entities.extend(made);
            }
        }
        Ok(PlaceOutput {
            blocks: blocks.into_iter().map(|(at, state)| (at, u32::from(state))).collect(),
            block_entities: entities.into_iter().collect(),
            biomes,
            template_mobs,
        })
    }

    /// Places the pieces of `start` chunk by chunk (`StructureStart.placeInChunk`).
    fn place_start(
        &self,
        world: &dyn PlaceWorld,
        start: &super::start::StructureStart,
        reference: Pos,
        seed: i64,
        skip_unloaded: bool,
        keep_jigsaws: bool,
    ) -> Result<PlaceOutput, PlaceError> {
        let bb = start.bounding_box().ok_or(PlaceError::Failed)?;
        let mut shipwreck_heights = HashMap::new();
        let range = chunk_range((bb.min_x, 0, bb.min_z), (bb.max_x, 0, bb.max_z));
        let tags = Tags::new(WorldgenData::embedded());
        let world_seed = self.compiled.state.seed;
        let kind = self.structures.as_ref().and_then(|m| m.structures.get(start.structure)).map(|d| d.ty.clone());
        let mut random = DecoRandom::new();
        random.set_feature_seed(seed, 0, 0);
        self.place_over(world, range, skip_unloaded, |region, chunk| {
            let first_write = (region.writes.len(), region.entities.len());
            for (index, piece) in start.pieces.iter().enumerate() {
                if !piece.bb.intersects(&chunk) {
                    continue;
                }
                let key = super::legacy::PieceKey { structure: start.structure, start: start.chunk, index };
                let shipwreck_y = shipwreck_heights.get(&key).copied();
                let mut ctx = Post { region, tags: &tags, seed: world_seed, chunk, g: self, key, shipwreck_y, keep_jigsaws };
                pieces::post_process(piece, &mut ctx, &mut random, reference);
            }
            shipwreck_heights.extend(region.template_heights.iter().copied());
            match kind.as_deref() {
                Some("woodland_mansion") => super::mansion::after_place(region, chunk, start, region.min_y),
                Some("desert_pyramid") => super::scattered::desert_after_place(self, region, chunk, start, world_seed),
                _ => {}
            }
            if let Some(gate) = self.structure_gate.get() {
                gate.transform(start, region, first_write, Some(world));
            }
        })
    }

    /// `/place feature|jigsaw|structure|template`.
    pub fn place_request(
        &self,
        request: &PlaceRequest,
        pos: Pos,
        seed: i64,
        world: &dyn PlaceWorld,
    ) -> Result<PlaceOutput, PlaceError> {
        let (cx, cz) = (pos.0 >> 4, pos.2 >> 4);
        match request {
            PlaceRequest::Feature { id } => {
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        if !world.is_loaded(cx + dx, cz + dz) {
                            return Err(PlaceError::NotLoaded);
                        }
                    }
                }
                let mut random = DecoRandom::new();
                random.set_feature_seed(seed, 0, 0);
                let mut found = Some(false);
                let out = self.place_over(world, ((cx, cz), (cx, cz)), false, |region, _| {
                    found = self.features.place_configured(id, region, &mut random, pos);
                })?;
                match found {
                    None => Err(PlaceError::Unknown(id.clone())),
                    Some(false) => Err(PlaceError::Failed),
                    Some(true) => Ok(out),
                }
            }
            PlaceRequest::Jigsaw { pool, target, max_depth, keep_jigsaws } => {
                if !world.is_loaded(cx, cz) {
                    return Err(PlaceError::NotLoaded);
                }
                if super::jigsaw::pool(&template::normalize_id(pool)).is_none() {
                    return Err(PlaceError::Unknown(pool.clone()));
                }
                let mut random = WorldgenRandom::new(seed);
                let start = super::jigsaw::command_start(self, pool, target, *max_depth, pos, &mut random)
                    .ok_or(PlaceError::Failed)?;
                self.place_start(world, &start, pos, seed, true, *keep_jigsaws)
            }
            PlaceRequest::Structure { id } => {
                let mgr = self.structures.as_ref().ok_or_else(|| PlaceError::Unknown(id.clone()))?;
                let def = mgr.structure_index(id).ok_or_else(|| PlaceError::Unknown(id.clone()))?;
                let start = self.generate_start(def, cx, cz).ok_or(PlaceError::Failed)?;
                let first = start.pieces.first().ok_or(PlaceError::Failed)?;
                let c = first.bb.center();
                let reference = (c.0, first.bb.min_y, c.2);
                self.place_start(world, &start, reference, seed, false, false)
            }
            PlaceRequest::Template { name, rotation, mirror, integrity, seed: tseed, strict } => {
                let tpl = template::template(name).ok_or_else(|| PlaceError::Unknown(name.clone()))?;
                let far = (pos.0 + tpl.size.0, pos.1 + tpl.size.1, pos.2 + tpl.size.2);
                let range = chunk_range(pos, far);
                let processors = if *integrity < 1.0 {
                    vec![Proc::BlockRot { integrity: *integrity, rottable: None }]
                } else {
                    Vec::new()
                };
                let tags = Tags::new(WorldgenData::embedded());
                let world_seed = self.compiled.state.seed;
                let random_seed = if *tseed == 0 { seed } else { i64::from(*tseed) };
                let mut random = LegacyRandom::new(random_seed);
                let mut placed = false;
                let out = self.place_over(world, range, false, |region, chunk| {
                    let settings = PlaceSettings {
                        rotation: Rotation::from_name(rotation),
                        mirror: Mirror::from_name(mirror),
                        pivot: (0, 0, 0),
                        processors: &processors,
                        clip: chunk,
                        liquid: Liquid::ApplyWaterlogging,
                        known_shape: *strict,
                    };
                    placed |= place::place_template(region, &tags, world_seed, &tpl, pos, pos, &settings, &mut random);
                })?;
                if placed { Ok(out) } else { Err(PlaceError::Failed) }
            }
        }
    }
}

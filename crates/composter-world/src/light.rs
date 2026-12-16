//! Voxel light engine: sky light and block light with propagation across chunk borders.
//!
//! # Rules (vanilla-like, scalar opacity)
//!
//! Levels are 0..=15. The caller describes block states through [`LightProps`]:
//! `emission` (0..=15) and `opacity` (0 = fully transparent, 15 = opaque; larger values
//! are clamped to 15).
//!
//! * **Block light.** A block holds at least its own emission. Light moves to each of the
//!   six neighbours and loses `max(1, opacity(neighbour))` per step.
//! * **Sky light.** The layer above the world is 15. Light of level 15 moves straight down
//!   without loss into blocks of opacity 0; every other step (sideways, up, downwards
//!   from a level below 15, into blocks of opacity > 0) loses `max(1, opacity(neighbour))`
//!   like block light. The top layer of the world is therefore fed from above through the
//!   same rule.
//! * An opaque block (opacity 15) holds 0 unless it emits.
//!
//! The result is the unique least fixpoint of these rules, which is what the tests compare
//! against (an independent slow relaxation).
//!
//! Out of scope: shape-dependent occlusion (stairs, slabs, ...), which vanilla evaluates
//! per face; here only the scalar opacity counts. Chunks that are absent act as a boundary
//! that neither emits nor absorbs light; stitching fixes both sides when they appear.
//!
//! # Storage conventions
//!
//! Light lives in [`Section::sky_light`] / [`Section::block_light`] as packed nibbles
//! (see [`LightArray`]). The engine always writes `Some` sky light for every section of a
//! chunk it lights, and `None` block light for sections without any block light, which
//! matches what `composter-anvil` persists and reads back. `None` always reads as 0. The `+2`
//! boundary layers of [`Chunk::sky_light_layers`] / [`Chunk::block_light_layers`] are
//! unchanged: below the world 0, above the world 15 (sky) and 0 (block).
//!
//! # Usage
//!
//! Create one [`LightEngine`] per thread (it owns reusable scratch memory; it is `Send`).
//!
//! * After generating a chunk, or loading one without light: [`LightEngine::light_chunk`]
//!   (works on the chunk alone, no world needed).
//! * When a lit chunk is inserted into the loaded world: [`LightEngine::stitch_chunk`].
//! * After removing a chunk: [`LightEngine::unstitch_chunk`] with its last lit snapshot.
//! * On a block change: [`LightEngine::set_block`] (writes the block, heightmaps and
//!   light), or [`LightEngine::block_changed`] if the block was already written with
//!   [`Chunk::set_block_keep_light`].
//!
//! The functions that touch the world return the chunks whose light arrays were written;
//! the list can be a superset of the chunks that really changed (a cell that is cleared and
//! re-lit to the same value still counts) but never misses one.

use crate::chunk::{nibble, set_nibble};
use crate::section::{LIGHT_BYTES, LightArray};
use crate::{BlockPos, BlockState, Chunk, ChunkPos};

/// Per-state light properties, supplied by the caller (this crate knows no block data).
pub trait LightProps {
    /// Light emitted by the state, 0..=15.
    fn emission(&self, state: BlockState) -> u8;
    /// How much the state dims light passing through, 0 (transparent) ..= 15 (opaque).
    fn opacity(&self, state: BlockState) -> u8;
}

/// Access to the currently loaded chunks, by position.
pub trait LightWorld {
    /// The chunk at `pos` if it is loaded.
    fn chunk(&self, pos: ChunkPos) -> Option<&Chunk>;
    /// Mutable access to the chunk at `pos` if it is loaded. Only called when light is
    /// actually written, so a copy-on-write cache clones only chunks that change.
    fn chunk_mut(&mut self, pos: ChunkPos) -> Option<&mut Chunk>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sky,
    Block,
}

const PLANE: usize = 256;
const DOWN: usize = 5;
/// Neighbour offsets; index [`DOWN`] is straight down.
const DIRS: [(i32, i32, i32); 6] = [
    (1, 0, 0),
    (-1, 0, 0),
    (0, 0, 1),
    (0, 0, -1),
    (0, 1, 0),
    (0, -1, 0),
];

#[derive(Clone, Copy)]
struct Cell {
    x: i32,
    y: i32,
    z: i32,
    level: u8,
}

fn opacity<P: LightProps>(props: &P, state: BlockState) -> u8 {
    props.opacity(state).min(15)
}

/// Level a cell gets without any neighbour: its own emission, or for the top layer of the
/// world the light entering from the sky.
fn base_level<P: LightProps>(
    props: &P,
    kind: Kind,
    state: BlockState,
    y: i32,
    top_y: i32,
) -> u8 {
    match kind {
        Kind::Block => props.emission(state).min(15),
        // Light enters the top layer from the sky above (level 15, no extra loss for
        // opacity 0, otherwise `15 - opacity`).
        Kind::Sky if y == top_y - 1 => 15 - opacity(props, state),
        Kind::Sky => 0,
    }
}

/// Light delivered into a cell of opacity `o` by a neighbour of level `level`.
fn step(kind: Kind, level: u8, down: bool, o: u8) -> u8 {
    if kind == Kind::Sky && down && level == 15 && o == 0 {
        15
    } else {
        level.saturating_sub(o.max(1))
    }
}

/// Reusable scratch memory for lighting one chunk in isolation.
#[derive(Default)]
struct Dense {
    opac: Vec<u8>,
    lvl: Vec<u8>,
    blocker: Vec<i16>,
    palette: Vec<u8>,
    buckets: [Vec<u32>; 16],
}

/// Reusable queues for operations on the loaded world.
#[derive(Default)]
struct Work {
    inc: Vec<Cell>,
    rem: Vec<Cell>,
    seeds: Vec<Cell>,
    changed: Vec<ChunkPos>,
}

/// The light engine. Holds only scratch memory, so create one per thread and reuse it.
#[derive(Default)]
pub struct LightEngine {
    dense: Dense,
    work: Work,
}

impl LightEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lights `chunk` from scratch (sky and block light), treating all horizontal
    /// neighbours as absent. Overwrites existing light. Suitable for a worker thread
    /// right after generation, and for chunks loaded without light.
    pub fn light_chunk<P: LightProps>(&mut self, chunk: &mut Chunk, props: &P) {
        self.dense.light_chunk(chunk, props);
    }

    /// Connects the freshly inserted, already lit (see [`LightEngine::light_chunk`])
    /// chunk at `pos` with whichever of its four horizontal neighbours are loaded; light
    /// flows across the shared borders in both directions until stable. Returns the
    /// chunks whose light changed (possibly including `pos` itself). Does nothing when
    /// `pos` is not loaded.
    ///
    /// Also correct when `pos` was loaded earlier and a neighbour appeared later: call it
    /// for the newcomer.
    pub fn stitch_chunk<W: LightWorld, P: LightProps>(
        &mut self,
        world: &mut W,
        props: &P,
        pos: ChunkPos,
    ) -> &[ChunkPos] {
        let work = &mut self.work;
        work.reset();
        for kind in [Kind::Sky, Kind::Block] {
            let Some(chunk) = world.chunk(pos) else {
                return &work.changed;
            };
            collect_border_seeds(work, world, props, kind, chunk, false);
            for i in 0..work.seeds.len() {
                let s = work.seeds[i];
                if let Some((_, cur, _)) = probe(world, kind, s.x, s.y, s.z)
                    && s.level > cur
                {
                    write_light(world, &mut work.changed, kind, s.x, s.y, s.z, s.level);
                    work.inc.push(s);
                }
            }
            work.seeds.clear();
            propagate(work, world, props, kind);
        }
        &work.changed
    }

    /// Withdraw light that crossed the border from a removed column. The column
    /// must already be absent, so the removal flood cannot refill from its old
    /// sources. Surviving emitters and skylight refill any shared paths.
    pub fn unstitch_chunk<W: LightWorld, P: LightProps>(
        &mut self,
        world: &mut W,
        props: &P,
        removed: &Chunk,
    ) -> &[ChunkPos] {
        let work = &mut self.work;
        work.reset();
        if world.chunk(removed.pos).is_some() {
            return &work.changed;
        }
        for kind in [Kind::Sky, Kind::Block] {
            collect_border_seeds(work, world, props, kind, removed, true);
            remove(work, world, props, kind);
            propagate(work, world, props, kind);
        }
        &work.changed
    }

    /// Replaces the block at `pos` with `state` (keeping heightmaps in sync) and updates
    /// both kinds of light, also in loaded neighbouring chunks. Returns the chunks whose
    /// light changed; the chunk containing `pos` changed its block regardless and is only
    /// listed if its light changed too. Does nothing (empty result) when the chunk is not
    /// loaded or `pos.y` is outside the world.
    pub fn set_block<W: LightWorld, P: LightProps>(
        &mut self,
        world: &mut W,
        props: &P,
        pos: BlockPos,
        state: BlockState,
    ) -> &[ChunkPos] {
        self.work.reset();
        if let Some(chunk) = world.chunk_mut(pos.chunk())
            && (chunk.min_y()..chunk.min_y() + chunk.height_blocks()).contains(&pos.y)
        {
            let (lx, lz) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
            let old = chunk.get_block(lx, pos.y, lz);
            if old != state {
                chunk.set_block_keep_light(lx, pos.y, lz, state);
                self.update(world, props, pos, old, state);
            }
        }
        &self.work.changed
    }

    /// Updates light after the caller already changed the block at `pos` from `old` to
    /// its current state with [`Chunk::set_block_keep_light`]. Same result as
    /// [`LightEngine::set_block`].
    pub fn block_changed<W: LightWorld, P: LightProps>(
        &mut self,
        world: &mut W,
        props: &P,
        pos: BlockPos,
        old: BlockState,
    ) -> &[ChunkPos] {
        self.work.reset();
        if let Some(chunk) = world.chunk(pos.chunk())
            && (chunk.min_y()..chunk.min_y() + chunk.height_blocks()).contains(&pos.y)
        {
            let new = chunk.get_block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize);
            if old != new {
                self.update(world, props, pos, old, new);
            }
        }
        &self.work.changed
    }

    fn update<W: LightWorld, P: LightProps>(
        &mut self,
        world: &mut W,
        props: &P,
        pos: BlockPos,
        old: BlockState,
        new: BlockState,
    ) {
        for kind in [Kind::Sky, Kind::Block] {
            update_kind(&mut self.work, world, props, kind, pos, old, new);
        }
    }
}

impl Work {
    fn reset(&mut self) {
        self.inc.clear();
        self.rem.clear();
        self.seeds.clear();
        self.changed.clear();
    }
}

/// Block state and light level (of `kind`) at a world position; `None` when the chunk is
/// not loaded or `y` is outside the world.
fn probe<W: LightWorld>(
    world: &W,
    kind: Kind,
    x: i32,
    y: i32,
    z: i32,
) -> Option<(BlockState, u8, i32)> {
    let chunk = world.chunk(ChunkPos {
        x: x >> 4,
        z: z >> 4,
    })?;
    let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
    let (s, ly) = chunk.locate(lx, y, lz)?;
    let section = &chunk.sections[s];
    let state = section.get_block(lx, ly, lz);
    let slot = match kind {
        Kind::Sky => &section.sky_light,
        Kind::Block => &section.block_light,
    };
    let level = slot
        .as_deref()
        .map_or(0, |l| nibble(l, crate::Section::block_index(lx, ly, lz)));
    Some((state, level, chunk.min_y() + chunk.height_blocks()))
}

fn write_light<W: LightWorld>(
    world: &mut W,
    changed: &mut Vec<ChunkPos>,
    kind: Kind,
    x: i32,
    y: i32,
    z: i32,
    level: u8,
) {
    let pos = ChunkPos {
        x: x >> 4,
        z: z >> 4,
    };
    let Some(chunk) = world.chunk_mut(pos) else {
        return;
    };
    let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
    let Some((s, ly)) = chunk.locate(lx, y, lz) else {
        return;
    };
    let section = &mut chunk.sections[s];
    let slot = match kind {
        Kind::Sky => &mut section.sky_light,
        Kind::Block => &mut section.block_light,
    };
    let index = crate::Section::block_index(lx, ly, lz);
    let array = match slot {
        Some(a) => a,
        None if level == 0 => return,
        None => slot.insert(Box::new([0; LIGHT_BYTES])),
    };
    if nibble(array, index) == level {
        return;
    }
    set_nibble(array, index, level);
    if !changed.contains(&pos) {
        changed.push(pos);
    }
}

/// Floods increases: every queued cell pushes its level into its neighbours.
fn propagate<W: LightWorld, P: LightProps>(work: &mut Work, world: &mut W, props: &P, kind: Kind) {
    let mut head = 0;
    while head < work.inc.len() {
        let mut c = work.inc[head];
        head += 1;
        // The cell may have been cleared (or raised) after it was queued; use what it
        // holds now, never a stale level.
        match probe(world, kind, c.x, c.y, c.z) {
            Some((_, now, _)) if now > 0 => c.level = now,
            _ => continue,
        }
        for (i, &(dx, dy, dz)) in DIRS.iter().enumerate() {
            let (nx, ny, nz) = (c.x + dx, c.y + dy, c.z + dz);
            let Some((state, cur, _)) = probe(world, kind, nx, ny, nz) else {
                continue;
            };
            let new = step(kind, c.level, i == DOWN, opacity(props, state));
            if new > cur {
                write_light(world, &mut work.changed, kind, nx, ny, nz, new);
                work.inc.push(Cell {
                    x: nx,
                    y: ny,
                    z: nz,
                    level: new,
                });
            }
        }
    }
    work.inc.clear();
}

/// Floods removals queued in `work.rem` (cells already cleared, with their old level):
/// every neighbour that may have depended on the cleared light is cleared too; the others
/// (and re-seeded sources) are queued in `work.inc` to refill the hole.
fn remove<W: LightWorld, P: LightProps>(work: &mut Work, world: &mut W, props: &P, kind: Kind) {
    let mut head = 0;
    while head < work.rem.len() {
        let c = work.rem[head];
        head += 1;
        for (i, &(dx, dy, dz)) in DIRS.iter().enumerate() {
            let (nx, ny, nz) = (c.x + dx, c.y + dy, c.z + dz);
            let Some((state, ln, top_y)) = probe(world, kind, nx, ny, nz) else {
                continue;
            };
            if ln == 0 {
                continue;
            }
            let dependent =
                ln < c.level || (kind == Kind::Sky && i == DOWN && c.level == 15 && ln == 15);
            let cell = Cell {
                x: nx,
                y: ny,
                z: nz,
                level: ln,
            };
            if dependent {
                let base = base_level(props, kind, state, ny, top_y);
                write_light(world, &mut work.changed, kind, nx, ny, nz, base);
                work.rem.push(cell);
                if base > 0 {
                    work.inc.push(Cell {
                        level: base,
                        ..cell
                    });
                }
            } else {
                work.inc.push(cell);
            }
        }
    }
    work.rem.clear();
}

fn update_kind<W: LightWorld, P: LightProps>(
    work: &mut Work,
    world: &mut W,
    props: &P,
    kind: Kind,
    pos: BlockPos,
    old: BlockState,
    new: BlockState,
) {
    let BlockPos { x, y, z } = pos;
    let Some((_, l0, top_y)) = probe(world, kind, x, y, z) else {
        return;
    };
    let o_old = opacity(props, old);
    let o_new = opacity(props, new);
    let b_old = base_level(props, kind, old, y, top_y);
    let b_new = base_level(props, kind, new, y, top_y);
    // If nothing became more restrictive, existing light is still a valid lower bound.
    let mut cur = l0;
    if l0 > 0 && (o_new > o_old || b_new < b_old) {
        write_light(world, &mut work.changed, kind, x, y, z, 0);
        work.rem.push(Cell { x, y, z, level: l0 });
        remove(work, world, props, kind);
        cur = 0;
    }
    if b_new > cur {
        write_light(world, &mut work.changed, kind, x, y, z, b_new);
        cur = b_new;
    }
    if cur > 0 {
        work.inc.push(Cell {
            x,
            y,
            z,
            level: cur,
        });
    }
    for &(dx, dy, dz) in &DIRS {
        let (nx, ny, nz) = (x + dx, y + dy, z + dz);
        if let Some((_, ln, _)) = probe(world, kind, nx, ny, nz)
            && ln > 0
        {
            work.inc.push(Cell {
                x: nx,
                y: ny,
                z: nz,
                level: ln,
            });
        }
    }
    propagate(work, world, props, kind);
}

/// Collect border contributions for insertion or withdrawal of a column.
fn collect_border_seeds<W: LightWorld, P: LightProps>(
    work: &mut Work,
    world: &W,
    props: &P,
    kind: Kind,
    me: &Chunk,
    withdrawing: bool,
) {
    let pos = me.pos;
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let npos = ChunkPos {
            x: pos.x + dx,
            z: pos.z + dz,
        };
        let Some(nb) = world.chunk(npos) else {
            continue;
        };
        for i in 0..16usize {
            // Local columns on each side of the shared border.
            let (mx, mz, nx, nz) = match (dx, dz) {
                (1, 0) => (15, i, 0, i),
                (-1, 0) => (0, i, 15, i),
                (0, 1) => (i, 15, i, 0),
                _ => (i, 0, i, 15),
            };
            let min_y = me.min_y().max(nb.min_y());
            let top_y = (me.min_y() + me.height_blocks()).min(nb.min_y() + nb.height_blocks());
            let nb_top = nb.min_y() + nb.height_blocks();
            for y in min_y..top_y {
                let (la, lb) = match kind {
                    Kind::Sky => (me.sky_light(mx, y, mz), nb.sky_light(nx, y, nz)),
                    Kind::Block => (me.block_light(mx, y, mz), nb.block_light(nx, y, nz)),
                };
                if withdrawing {
                    // Light crossing a horizontal edge always loses at least one.
                    // Queue the missing source, not the destination: remove() will
                    // keep alternative emitters and propagate() restores equal paths.
                    if la > lb && lb != 0 {
                        let state = nb.get_block(nx, y, nz);
                        if lb == step(kind, la, false, opacity(props, state))
                            && lb > base_level(props, kind, state, y, nb_top)
                        {
                            work.rem.push(Cell {
                                x: pos.x * 16 + mx as i32,
                                y,
                                z: pos.z * 16 + mz as i32,
                                level: la,
                            });
                        }
                    }
                    continue;
                }
                if la.saturating_sub(1) > lb {
                    let o = opacity(props, nb.get_block(nx, y, nz));
                    let level = la.saturating_sub(o.max(1));
                    if level > lb {
                        work.seeds.push(Cell {
                            x: npos.x * 16 + nx as i32,
                            y,
                            z: npos.z * 16 + nz as i32,
                            level,
                        });
                    }
                }
                if lb.saturating_sub(1) > la {
                    let o = opacity(props, me.get_block(mx, y, mz));
                    let level = lb.saturating_sub(o.max(1));
                    if level > la {
                        work.seeds.push(Cell {
                            x: pos.x * 16 + mx as i32,
                            y,
                            z: pos.z * 16 + mz as i32,
                            level,
                        });
                    }
                }
            }
        }
    }
}

impl Dense {
    fn light_chunk<P: LightProps>(&mut self, chunk: &mut Chunk, props: &P) {
        let h = chunk.height_blocks() as usize;
        let cells = h * PLANE;
        self.opac.resize(cells, 0);
        self.lvl.resize(cells, 0);
        self.blocker.resize(PLANE, 0);
        self.fill_opacity(chunk, props);
        self.light_sky(h);
        pack(&self.lvl, chunk, Kind::Sky);
        self.light_block(chunk, props, h);
        pack(&self.lvl, chunk, Kind::Block);
    }

    /// Index `rel_y * 256 + z * 16 + x` equals block index within section plus section
    /// base, so sections copy straight in.
    fn fill_opacity<P: LightProps>(&mut self, chunk: &Chunk, props: &P) {
        for (s, section) in chunk.sections.iter().enumerate() {
            let out = &mut self.opac[s * 4096..(s + 1) * 4096];
            let blocks = &section.blocks;
            if blocks.is_single_value() {
                out.fill(opacity(props, blocks.palette()[0]));
                continue;
            }
            self.palette.clear();
            self.palette
                .extend(blocks.palette().iter().map(|&b| opacity(props, b)));
            for (o, pi) in out.iter_mut().zip(blocks.palette_indices()) {
                *o = self.palette[pi];
            }
        }
    }

    fn light_sky(&mut self, h: usize) {
        let Self {
            opac,
            lvl,
            blocker,
            buckets,
            ..
        } = self;
        lvl.fill(0);
        // Highest blocking cell per column (-1: none); everything above it is 15.
        blocker.fill(-2);
        let mut open = PLANE;
        for y in (0..h).rev() {
            let row = y * PLANE;
            for col in 0..PLANE {
                if blocker[col] == -2 {
                    if opac[row + col] == 0 {
                        lvl[row + col] = 15;
                    } else {
                        blocker[col] = y as i16;
                        open -= 1;
                    }
                }
            }
            if open == 0 {
                break;
            }
        }
        for b in blocker.iter_mut().filter(|b| **b == -2) {
            *b = -1;
        }
        for col in 0..PLANE {
            let (x, z) = (col & 15, col >> 4);
            let b = i32::from(blocker[col]);
            let mut hi = b + 1;
            if x > 0 {
                hi = hi.max(i32::from(blocker[col - 1]));
            }
            if x < 15 {
                hi = hi.max(i32::from(blocker[col + 1]));
            }
            if z > 0 {
                hi = hi.max(i32::from(blocker[col - 16]));
            }
            if z < 15 {
                hi = hi.max(i32::from(blocker[col + 16]));
            }
            let hi = hi.min(h as i32 - 1);
            for y in (b + 1)..=hi {
                buckets[15].push((y as usize * PLANE + col) as u32);
            }
            if b == h as i32 - 1 {
                // Blocking cell in the top layer: light enters it from the sky.
                let idx = b as usize * PLANE + col;
                let level = 15u8.saturating_sub(opac[idx]);
                if level > 0 {
                    lvl[idx] = level;
                    buckets[usize::from(level)].push(idx as u32);
                }
            }
        }
        flood(opac, lvl, buckets, true, h);
    }

    fn light_block<P: LightProps>(&mut self, chunk: &Chunk, props: &P, h: usize) {
        let Self {
            opac,
            lvl,
            palette,
            buckets,
            ..
        } = self;
        lvl.fill(0);
        for (s, section) in chunk.sections.iter().enumerate() {
            if section.is_empty() && section.blocks.is_single_value() {
                continue;
            }
            let blocks = &section.blocks;
            palette.clear();
            palette.extend(blocks.palette().iter().map(|&b| props.emission(b).min(15)));
            if palette.iter().all(|&e| e == 0) {
                continue;
            }
            for (i, pi) in blocks.palette_indices().enumerate() {
                let e = palette[pi];
                if e > 0 {
                    let idx = s * 4096 + i;
                    lvl[idx] = e;
                    buckets[usize::from(e)].push(idx as u32);
                }
            }
        }
        flood(opac, lvl, buckets, false, h);
    }
}

/// Spreads levels from the seeded cells (already stored in `lvl` and queued in the bucket
/// of their level) through the chunk, highest level first so every cell settles once.
fn flood(opac: &[u8], lvl: &mut [u8], buckets: &mut [Vec<u32>; 16], sky: bool, h: usize) {
    for l in (1..=15usize).rev() {
        while let Some(idx) = buckets[l].pop() {
            let idx = idx as usize;
            if usize::from(lvl[idx]) != l {
                continue;
            }
            let (x, z, y) = (idx & 15, (idx >> 4) & 15, idx >> 8);
            let mut visit = |n: usize, down: bool| {
                let o = opac[n];
                let new = if sky && down && l == 15 && o == 0 {
                    15
                } else {
                    l.saturating_sub(usize::from(o.max(1)))
                };
                if new > usize::from(lvl[n]) {
                    lvl[n] = new as u8;
                    buckets[new].push(n as u32);
                }
            };
            if x > 0 {
                visit(idx - 1, false);
            }
            if x < 15 {
                visit(idx + 1, false);
            }
            if z > 0 {
                visit(idx - 16, false);
            }
            if z < 15 {
                visit(idx + 16, false);
            }
            if y > 0 {
                visit(idx - PLANE, true);
            }
            if y < h - 1 {
                visit(idx + PLANE, false);
            }
        }
    }
}

/// Packs the dense levels into the chunk's section light arrays.
fn pack(lvl: &[u8], chunk: &mut Chunk, kind: Kind) {
    for s in 0..chunk.sections.len() {
        let src = &lvl[s * 4096..(s + 1) * 4096];
        let section = &mut chunk.sections[s];
        let slot = match kind {
            Kind::Sky => &mut section.sky_light,
            Kind::Block => &mut section.block_light,
        };
        if kind == Kind::Block && src.iter().all(|&l| l == 0) {
            *slot = None;
            continue;
        }
        let array: &mut LightArray = slot.get_or_insert_with(|| Box::new([0; LIGHT_BYTES]));
        for (out, pair) in array.iter_mut().zip(src.as_chunks::<2>().0) {
            *out = pair[0] | (pair[1] << 4);
        }
    }
}

#[cfg(test)]
mod tests;

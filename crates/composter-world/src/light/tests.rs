use super::*;
use crate::{HeightmapKind, MAX_SKY_LIGHT, WORLD_HEIGHT, WORLD_MIN_Y};
use std::collections::HashMap;

// ---- test block table -------------------------------------------------------------

const STONE: BlockState = BlockState(1);
const GLASS: BlockState = BlockState(100); // opacity 0, not air
const WATER: BlockState = BlockState(101); // opacity 1
const LEAVES: BlockState = BlockState(102); // opacity 1
const TORCH: BlockState = BlockState(103); // emission 14, opacity 0
const LAMP: BlockState = BlockState(104); // emission 15, opacity 15
const GLOW_SLAB: BlockState = BlockState(105); // emission 8, opacity 2
const MURK: BlockState = BlockState(106); // opacity 3
const DIM: BlockState = BlockState(107); // emission 3, opacity 0

struct Table;

impl LightProps for Table {
    fn emission(&self, s: BlockState) -> u8 {
        match s {
            TORCH => 14,
            LAMP => 15,
            GLOW_SLAB => 8,
            DIM => 3,
            _ => 0,
        }
    }
    fn opacity(&self, s: BlockState) -> u8 {
        match s {
            BlockState::AIR | BlockState::CAVE_AIR | BlockState::VOID_AIR => 0,
            GLASS | TORCH | DIM => 0,
            WATER | LEAVES => 1,
            GLOW_SLAB => 2,
            MURK => 3,
            _ => 15,
        }
    }
}

const PALETTE: [BlockState; 11] = [
    STONE,
    GLASS,
    WATER,
    LEAVES,
    TORCH,
    LAMP,
    GLOW_SLAB,
    MURK,
    DIM,
    BlockState::DIRT,
    BlockState::AIR,
];

#[derive(Default)]
struct TestWorld {
    chunks: HashMap<ChunkPos, Chunk>,
}

impl LightWorld for TestWorld {
    fn chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.chunks.get(&pos)
    }
    fn chunk_mut(&mut self, pos: ChunkPos) -> Option<&mut Chunk> {
        self.chunks.get_mut(&pos)
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + self.below((hi - lo) as u64) as i32
    }
}

fn new_chunk(x: i32, z: i32) -> Chunk {
    Chunk::new(ChunkPos { x, z }, "minecraft:plains")
}

// ---- terrain ----------------------------------------------------------------------

/// All content stays below `WIN_TOP`, so the reference may treat that plane as "sky".
const WIN_TOP: i32 = WORLD_MIN_Y + 64;

/// Terrain-like chunk: rolling surface, caves, overhangs, water, leaves and emitters.
fn terrain_chunk(rng: &mut Rng, cx: i32, cz: i32, top: i32) -> Chunk {
    let mut c = new_chunk(cx, cz);
    let base = rng.range(WORLD_MIN_Y + 12, top - 14);
    let (ax, az) = (rng.range(0, 6), rng.range(0, 6));
    for z in 0..16usize {
        for x in 0..16usize {
            let h = base + ((x as i32 * ax + z as i32 * az) % 7) + rng.range(0, 3);
            let h = h.min(top - 1);
            c.set_block_keep_light(x, WORLD_MIN_Y, z, BlockState::BEDROCK);
            for y in WORLD_MIN_Y + 1..h {
                c.set_block_keep_light(x, y, z, STONE);
            }
            c.set_block_keep_light(x, h, z, BlockState::GRASS_BLOCK);
            // Water / leaves canopy.
            if rng.below(8) == 0 {
                let fill = if rng.below(2) == 0 { WATER } else { LEAVES };
                for y in h + 1..(h + 1 + rng.range(1, 4)).min(top) {
                    c.set_block_keep_light(x, y, z, fill);
                }
            }
        }
    }
    // Caves: air blobs, some opening to the surface.
    for _ in 0..rng.range(2, 6) {
        let (cx0, cz0) = (rng.range(0, 16), rng.range(0, 16));
        let cy = rng.range(WORLD_MIN_Y + 4, top - 8);
        let r = rng.range(2, 6);
        for dz in -r..=r {
            for dx in -r..=r {
                for dy in -2..=2 {
                    let (x, y, z) = (cx0 + dx, cy + dy, cz0 + dz);
                    if (0..16).contains(&x) && (0..16).contains(&z) && y > WORLD_MIN_Y {
                        c.set_block_keep_light(x as usize, y, z as usize, BlockState::CAVE_AIR);
                    }
                }
            }
        }
    }
    // Floating overhangs and scattered random blocks, including emitters.
    for _ in 0..rng.range(10, 40) {
        let s = PALETTE[rng.below(PALETTE.len() as u64) as usize];
        c.set_block_keep_light(
            rng.below(16) as usize,
            rng.range(WORLD_MIN_Y + 1, top),
            rng.below(16) as usize,
            s,
        );
    }
    c
}

// ---- reference implementation -----------------------------------------------------

/// Slow, obviously correct lighting of a rectangle of chunks. Cells outside the present
/// chunks are boundary (no light). Everything at or above `top` is air with sky light 15.
struct Reference {
    x0: i32,
    z0: i32,
    nx: i32,
    nz: i32,
    present: Vec<bool>,
    top: i32,
    blocks: Vec<BlockState>,
}

impl Reference {
    fn new(world: &TestWorld, top: i32) -> Self {
        let xs: Vec<_> = world.chunks.keys().map(|p| p.x).collect();
        let zs: Vec<_> = world.chunks.keys().map(|p| p.z).collect();
        let (x0, z0) = (*xs.iter().min().unwrap(), *zs.iter().min().unwrap());
        let (nx, nz) = (
            xs.iter().max().unwrap() - x0 + 1,
            zs.iter().max().unwrap() - z0 + 1,
        );
        let height = (top - WORLD_MIN_Y) as usize;
        let mut r = Self {
            x0,
            z0,
            nx,
            nz,
            present: vec![false; (nx * nz) as usize],
            top,
            blocks: vec![BlockState::AIR; (nx * nz) as usize * 256 * height],
        };
        for (pos, chunk) in &world.chunks {
            r.present[((pos.z - z0) * nx + pos.x - x0) as usize] = true;
            for y in WORLD_MIN_Y..top {
                for z in 0..16 {
                    for x in 0..16 {
                        let b = chunk.get_block(x, y, z);
                        let i = r.index(pos.x * 16 + x as i32, y, pos.z * 16 + z as i32);
                        r.blocks[i.unwrap()] = b;
                    }
                }
            }
            for y in top..WORLD_MIN_Y + WORLD_HEIGHT {
                for z in 0..16 {
                    for x in 0..16 {
                        assert!(chunk.get_block(x, y, z).is_air(), "content above window");
                    }
                }
            }
        }
        r
    }

    fn index(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        let (cx, cz) = ((x >> 4) - self.x0, (z >> 4) - self.z0);
        if cx < 0 || cz < 0 || cx >= self.nx || cz >= self.nz || y < WORLD_MIN_Y || y >= self.top {
            return None;
        }
        if !self.present[(cz * self.nx + cx) as usize] {
            return None;
        }
        let (w, d) = (self.nx * 16, self.nz * 16);
        let (lx, lz) = (x - self.x0 * 16, z - self.z0 * 16);
        Some((((y - WORLD_MIN_Y) * d + lz) * w + lx) as usize)
    }

    fn compute(&self, sky: bool, props: &Table) -> Vec<u8> {
        let mut lvl = vec![0u8; self.blocks.len()];
        let (w, d) = (self.nx * 16, self.nz * 16);
        let cells = lvl.len();
        let mut forward = true;
        loop {
            let mut changed = false;
            for k in 0..cells {
                let i = if forward { k } else { cells - 1 - k };
                let (lx, lz, ly) = (i as i32 % w, (i as i32 / w) % d, i as i32 / (w * d));
                let (x, y, z) = (lx + self.x0 * 16, ly + WORLD_MIN_Y, lz + self.z0 * 16);
                if self.index(x, y, z).is_none() {
                    continue;
                }
                let me = self.blocks[i];
                let cost = props.opacity(me).max(1);
                let mut best = if sky { 0 } else { props.emission(me) };
                for (dx, dy, dz) in [
                    (1, 0, 0),
                    (-1, 0, 0),
                    (0, 1, 0),
                    (0, -1, 0),
                    (0, 0, 1),
                    (0, 0, -1),
                ] {
                    let n = match self.index(x + dx, y + dy, z + dz) {
                        Some(j) => lvl[j],
                        None if sky && y + dy >= self.top && dy == 1 => 15,
                        None => continue,
                    };
                    let v = if sky && dy == 1 && n == 15 && props.opacity(me) == 0 {
                        15
                    } else {
                        n.saturating_sub(cost)
                    };
                    best = best.max(v);
                }
                if best != lvl[i] {
                    lvl[i] = best;
                    changed = true;
                }
            }
            if !changed {
                return lvl;
            }
            forward = !forward;
        }
    }

    /// Panics unless every present chunk of `world` carries exactly the reference light.
    fn check(&self, world: &TestWorld, props: &Table, what: &str) {
        let sky = self.compute(true, props);
        let block = self.compute(false, props);
        for (pos, chunk) in &world.chunks {
            for y in WORLD_MIN_Y..self.top {
                for z in 0..16 {
                    for x in 0..16 {
                        let i = self
                            .index(pos.x * 16 + x as i32, y, pos.z * 16 + z as i32)
                            .unwrap();
                        let got = (chunk.sky_light(x, y, z), chunk.block_light(x, y, z));
                        assert_eq!(
                            got,
                            (sky[i], block[i]),
                            "{what}: chunk {pos:?} local ({x},{y},{z}) (sky, block)"
                        );
                    }
                }
            }
            for y in self.top..WORLD_MIN_Y + WORLD_HEIGHT {
                assert_eq!(chunk.sky_light(0, y, 0), 15, "{what}: above window");
                if y >= self.top + 15 {
                    assert_eq!(chunk.block_light(0, y, 0), 0, "{what}: above window");
                }
            }
        }
    }
}

type Snapshot = HashMap<ChunkPos, Vec<(Option<Box<LightArray>>, Option<Box<LightArray>>)>>;

fn snapshot(world: &TestWorld) -> Snapshot {
    world
        .chunks
        .iter()
        .map(|(p, c)| {
            (
                *p,
                c.sections
                    .iter()
                    .map(|s| (s.sky_light.clone(), s.block_light.clone()))
                    .collect(),
            )
        })
        .collect()
}

fn assert_changed_superset(before: &Snapshot, world: &TestWorld, changed: &[ChunkPos], what: &str) {
    let after = snapshot(world);
    for (pos, old) in before {
        // `None` and an all-zero array are the same light.
        let norm = |a: &Option<Box<LightArray>>| a.as_deref().copied().unwrap_or([0; LIGHT_BYTES]);
        let same = old
            .iter()
            .zip(&after[pos])
            .all(|(o, n)| norm(&o.0) == norm(&n.0) && norm(&o.1) == norm(&n.1));
        assert!(
            same || changed.contains(pos),
            "{what}: chunk {pos:?} changed but was not reported ({changed:?})"
        );
    }
}

fn lit_world(rng: &mut Rng, radius: i32, top: i32, engine: &mut LightEngine) -> TestWorld {
    let mut w = TestWorld::default();
    for cz in 0..radius {
        for cx in 0..radius {
            let mut c = terrain_chunk(rng, cx, cz, top);
            engine.light_chunk(&mut c, &Table);
            w.chunks.insert(c.pos, c);
        }
    }
    w
}

// ---- tests ------------------------------------------------------------------------

#[test]
fn isolated_chunks_match_reference() {
    let mut engine = LightEngine::new();
    for seed in 0..60 {
        let mut rng = Rng(seed);
        let mut chunk = terrain_chunk(&mut rng, 0, 0, WIN_TOP);
        engine.light_chunk(&mut chunk, &Table);
        let mut w = TestWorld::default();
        w.chunks.insert(chunk.pos, chunk);
        Reference::new(&w, WIN_TOP).check(&w, &Table, &format!("seed {seed}"));
    }
}

#[test]
fn isolated_lighting_is_idempotent_and_overwrites() {
    let mut engine = LightEngine::new();
    let mut rng = Rng(7);
    let mut chunk = terrain_chunk(&mut rng, 0, 0, WIN_TOP);
    // Start from the old per-column light of `Chunk::set_block`.
    chunk.set_block(3, 0, 3, STONE);
    engine.light_chunk(&mut chunk, &Table);
    let first = snapshot(&TestWorld {
        chunks: HashMap::from([(chunk.pos, chunk.clone())]),
    });
    engine.light_chunk(&mut chunk, &Table);
    let second = snapshot(&TestWorld {
        chunks: HashMap::from([(chunk.pos, chunk)]),
    });
    assert_eq!(first, second);
}

#[test]
fn stitching_3x3_in_random_orders_matches_reference() {
    let mut engine = LightEngine::new();
    for seed in 0..6u64 {
        let mut rng = Rng(100 + seed);
        let mut chunks: Vec<Chunk> = (0..9)
            .map(|i| {
                let mut c = terrain_chunk(&mut rng, i % 3, i / 3, WIN_TOP);
                engine.light_chunk(&mut c, &Table);
                c
            })
            .collect();
        // Shuffle insertion order.
        for i in (1..chunks.len()).rev() {
            let j = rng.below(i as u64 + 1) as usize;
            chunks.swap(i, j);
        }
        let mut w = TestWorld::default();
        for c in chunks {
            let pos = c.pos;
            w.chunks.insert(pos, c);
            let before = snapshot(&w);
            let changed = engine.stitch_chunk(&mut w, &Table, pos).to_vec();
            assert_changed_superset(&before, &w, &changed, "stitch");
            // After every insertion the loaded set must equal the reference.
            Reference::new(&w, WIN_TOP).check(&w, &Table, &format!("seed {seed} after {pos:?}"));
        }
    }
}

#[test]
fn random_block_changes_match_reference() {
    let mut engine = LightEngine::new();
    for seed in 0..4u64 {
        let mut rng = Rng(1000 + seed);
        let mut w = lit_world(&mut rng, 2, WIN_TOP - 10, &mut engine);
        for pos in w.chunks.keys().copied().collect::<Vec<_>>() {
            engine.stitch_chunk(&mut w, &Table, pos);
        }
        Reference::new(&w, WIN_TOP).check(&w, &Table, "initial");
        for step in 0..40 {
            // Bias towards chunk borders and corners.
            let coord = |rng: &mut Rng| match rng.below(4) {
                0 => [0, 15, 16, 31][rng.below(4) as usize],
                1 => [1, 14, 17, 30][rng.below(4) as usize],
                _ => rng.range(0, 32),
            };
            let y = match rng.below(6) {
                0 => WORLD_MIN_Y,
                1 => WIN_TOP - 1,
                _ => rng.range(WORLD_MIN_Y, WIN_TOP),
            };
            let pos = BlockPos::new(coord(&mut rng), y, coord(&mut rng));
            let state = PALETTE[rng.below(PALETTE.len() as u64) as usize];
            let before = snapshot(&w);
            let changed = engine.set_block(&mut w, &Table, pos, state).to_vec();
            assert_changed_superset(&before, &w, &changed, "set_block");
            let what = format!("seed {seed} step {step} {pos:?} -> {state:?}");
            Reference::new(&w, WIN_TOP).check(&w, &Table, &what);
            // Heightmap stayed in sync with the blocks.
            let chunk = &w.chunks[&pos.chunk()];
            let (lx, lz) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
            let expect = (WORLD_MIN_Y..WIN_TOP)
                .rev()
                .find(|&y| !chunk.get_block(lx, y, lz).is_air())
                .map_or(0, |y| (y - WORLD_MIN_Y + 1) as u16);
            assert_eq!(chunk.height(HeightmapKind::WorldSurface, lx, lz), expect);
        }
    }
}

#[test]
fn block_changes_at_world_top_and_bottom_match_reference() {
    let mut engine = LightEngine::new();
    let top = WORLD_MIN_Y + WORLD_HEIGHT;
    for seed in 0..3u64 {
        let mut rng = Rng(5000 + seed);
        let mut w = TestWorld::default();
        for cx in 0..2 {
            let mut c = new_chunk(cx, 0);
            // A floor near the bottom and a few things near the top.
            for z in 0..16 {
                for x in 0..16 {
                    c.set_block_keep_light(x, WORLD_MIN_Y, z, STONE);
                    if rng.below(5) == 0 {
                        c.set_block_keep_light(x, top - 1, z, WATER);
                    }
                }
            }
            engine.light_chunk(&mut c, &Table);
            w.chunks.insert(c.pos, c);
        }
        engine.stitch_chunk(&mut w, &Table, ChunkPos { x: 1, z: 0 });
        Reference::new(&w, top).check(&w, &Table, "initial");
        for step in 0..20 {
            let y = [top - 1, top - 2, top - 3, WORLD_MIN_Y, WORLD_MIN_Y + 1, 100]
                [rng.below(6) as usize];
            let pos = BlockPos::new(
                [0, 15, 16, 31, 7][rng.below(5) as usize],
                y,
                [0, 15, 5][rng.below(3) as usize],
            );
            let state = PALETTE[rng.below(PALETTE.len() as u64) as usize];
            let before = snapshot(&w);
            let changed = engine.set_block(&mut w, &Table, pos, state).to_vec();
            assert_changed_superset(&before, &w, &changed, "set_block");
            Reference::new(&w, top).check(
                &w,
                &Table,
                &format!("seed {seed} step {step} {pos:?} -> {state:?}"),
            );
        }
    }
}

#[test]
fn torch_in_closed_cave_and_removal() {
    let mut engine = LightEngine::new();
    let mut c = new_chunk(0, 0);
    // Solid stone from -64 to 40, with a hollow 15x15x15 cave around (8, 0, 8).
    for y in -64..40 {
        for z in 0..16 {
            for x in 0..16 {
                c.set_block_keep_light(x, y, z, STONE);
            }
        }
    }
    for y in -5..10 {
        for z in 1..15 {
            for x in 1..15 {
                c.set_block_keep_light(x, y, z, BlockState::CAVE_AIR);
            }
        }
    }
    engine.light_chunk(&mut c, &Table);
    let mut w = TestWorld::default();
    w.chunks.insert(c.pos, c);
    let at = |w: &TestWorld, x, y, z| w.chunks[&ChunkPos { x: 0, z: 0 }].block_light(x, y, z);
    assert_eq!(at(&w, 8, 0, 8), 0);
    assert_eq!(w.chunks[&ChunkPos { x: 0, z: 0 }].sky_light(8, 0, 8), 0);

    let changed = engine
        .set_block(&mut w, &Table, BlockPos::new(8, 0, 8), TORCH)
        .to_vec();
    assert_eq!(changed, [ChunkPos { x: 0, z: 0 }]);
    for d in 0..=5 {
        assert_eq!(at(&w, 8 + d, 0, 8), 14 - d as u8, "x offset {d}");
    }
    assert_eq!(at(&w, 8, 0, 8), 14);
    assert_eq!(at(&w, 9, 0, 8), 13);
    assert_eq!(at(&w, 10, 0, 8), 12);
    assert_eq!(at(&w, 9, 1, 9), 11); // Manhattan distance 3
    assert_eq!(at(&w, 14, 0, 8), 14 - 6);
    // Walls hold no light.
    assert_eq!(at(&w, 0, 0, 8), 0);

    engine.set_block(&mut w, &Table, BlockPos::new(8, 0, 8), BlockState::CAVE_AIR);
    for y in -5..10 {
        for z in 1..15 {
            for x in 1..15 {
                assert_eq!(at(&w, x, y, z), 0);
            }
        }
    }
    assert!(w.chunks[&ChunkPos { x: 0, z: 0 }].sections.iter().all(|s| {
        s.block_light
            .as_deref()
            .is_none_or(|l| l.iter().all(|&b| b == 0))
    }));
}

#[test]
fn roof_darkens_below_with_side_light_leaking_in() {
    let mut engine = LightEngine::new();
    let mut c = new_chunk(0, 0);
    for z in 0..16 {
        for x in 0..16 {
            c.set_block_keep_light(x, 0, z, STONE);
        }
    }
    engine.light_chunk(&mut c, &Table);
    let mut w = TestWorld::default();
    w.chunks.insert(c.pos, c);
    let sky = |w: &TestWorld, x, y, z| w.chunks[&ChunkPos { x: 0, z: 0 }].sky_light(x, y, z);
    // A 5x5 roof at y=10 over open ground at y=1.
    for z in 4..9 {
        for x in 4..9 {
            engine.set_block(&mut w, &Table, BlockPos::new(x, 10, z), STONE);
        }
    }
    Reference::new(&w, 30).check(&w, &Table, "roof");
    assert_eq!(sky(&w, 6, 11, 6), 15);
    assert_eq!(sky(&w, 6, 9, 6), 15 - 3); // 3 steps in from the nearest side
    assert_eq!(sky(&w, 4, 9, 4), 14);
    assert_eq!(sky(&w, 3, 9, 4), 15);
    assert_eq!(sky(&w, 6, 1, 6), 15 - 3); // from the open column at x=3
    // Remove the roof again: back to 15 everywhere.
    for z in 4..9 {
        for x in 4..9 {
            engine.set_block(&mut w, &Table, BlockPos::new(x, 10, z), BlockState::AIR);
        }
    }
    for y in 1..30 {
        assert_eq!(sky(&w, 6, y, 6), 15);
    }
}

#[test]
fn shaft_lets_fifteen_straight_down() {
    let mut engine = LightEngine::new();
    let mut c = new_chunk(0, 0);
    for y in -64..64 {
        for z in 0..16 {
            for x in 0..16 {
                c.set_block_keep_light(x, y, z, STONE);
            }
        }
    }
    // A hollow room under the surface.
    for y in -30..-20 {
        for z in 2..14 {
            for x in 2..14 {
                c.set_block_keep_light(x, y, z, BlockState::AIR);
            }
        }
    }
    engine.light_chunk(&mut c, &Table);
    let mut w = TestWorld::default();
    w.chunks.insert(c.pos, c);
    let sky = |w: &TestWorld, x, y, z| w.chunks[&ChunkPos { x: 0, z: 0 }].sky_light(x, y, z);
    assert_eq!(sky(&w, 8, -25, 8), 0);
    // Dig down from the top, one block at a time.
    for y in (-20..64).rev() {
        engine.set_block(&mut w, &Table, BlockPos::new(8, y, 8), BlockState::AIR);
    }
    for y in -30..64 {
        assert_eq!(sky(&w, 8, y, 8), 15, "y={y}");
    }
    // Light leaks sideways from the shaft bottom into the room.
    assert_eq!(sky(&w, 9, -25, 8), 14);
    assert_eq!(sky(&w, 11, -25, 8), 12);
    // Refilling the top block darkens the room again.
    engine.set_block(&mut w, &Table, BlockPos::new(8, 63, 8), STONE);
    assert_eq!(sky(&w, 8, -25, 8), 0);
    assert_eq!(sky(&w, 8, 62, 8), 0);
}

#[test]
fn light_crosses_chunk_borders_in_both_directions() {
    let mut engine = LightEngine::new();
    let mut w = TestWorld::default();
    for cx in 0..2 {
        let mut c = new_chunk(cx, 0);
        for y in -64..40 {
            for z in 0..16 {
                for x in 0..16 {
                    c.set_block_keep_light(x, y, z, STONE);
                }
            }
        }
        for y in 0..5 {
            for z in 0..16 {
                for x in 0..16 {
                    c.set_block_keep_light(x, y, z, BlockState::AIR);
                }
            }
        }
        engine.light_chunk(&mut c, &Table);
        w.chunks.insert(c.pos, c);
    }
    engine.stitch_chunk(&mut w, &Table, ChunkPos { x: 1, z: 0 });
    let bl = |w: &TestWorld, x: i32, y, z| {
        w.chunks[&ChunkPos { x: x >> 4, z: 0 }].block_light((x & 15) as usize, y, z)
    };
    // Torch in chunk 0 next to the border: reaches into chunk 1.
    let changed = engine
        .set_block(&mut w, &Table, BlockPos::new(14, 2, 8), TORCH)
        .to_vec();
    assert!(changed.contains(&ChunkPos { x: 0, z: 0 }));
    assert!(changed.contains(&ChunkPos { x: 1, z: 0 }));
    assert_eq!(bl(&w, 14, 2, 8), 14);
    assert_eq!(bl(&w, 15, 2, 8), 13);
    assert_eq!(bl(&w, 16, 2, 8), 12);
    assert_eq!(bl(&w, 20, 2, 8), 8);
    // Torch in chunk 1 next to the border: reaches back into chunk 0.
    let changed = engine
        .set_block(&mut w, &Table, BlockPos::new(17, 2, 3), TORCH)
        .to_vec();
    assert!(changed.contains(&ChunkPos { x: 0, z: 0 }));
    assert_eq!(bl(&w, 15, 2, 3), 12);
    assert_eq!(bl(&w, 12, 2, 3), 9);
    // Removing the first torch clears both sides.
    engine.set_block(&mut w, &Table, BlockPos::new(14, 2, 8), BlockState::AIR);
    // Only the second torch remains: Manhattan distances 6 and 8.
    assert_eq!(bl(&w, 16, 2, 8), 8);
    assert_eq!(bl(&w, 14, 2, 8), 6);
    Reference::new(&w, 40).check(&w, &Table, "after removal");
}

#[test]
fn absent_neighbour_loaded_later_is_stitched() {
    let mut engine = LightEngine::new();
    let mut rng = Rng(42);
    let mut a = terrain_chunk(&mut rng, 0, 0, WIN_TOP);
    a.set_block_keep_light(15, -30, 8, TORCH);
    a.set_block_keep_light(15, -29, 8, BlockState::AIR);
    let mut b = terrain_chunk(&mut rng, 1, 0, WIN_TOP);
    b.set_block_keep_light(0, -29, 8, BlockState::AIR);
    b.set_block_keep_light(0, -30, 8, BlockState::AIR);
    engine.light_chunk(&mut a, &Table);
    engine.light_chunk(&mut b, &Table);

    let mut w = TestWorld::default();
    w.chunks.insert(a.pos, a);
    // Alone: a single-chunk world equals the reference with the neighbour absent.
    assert!(
        engine
            .stitch_chunk(&mut w, &Table, ChunkPos { x: 0, z: 0 })
            .is_empty()
    );
    Reference::new(&w, WIN_TOP).check(&w, &Table, "a alone");
    assert_eq!(
        w.chunks[&ChunkPos { x: 0, z: 0 }].block_light(15, -30, 8),
        14
    );

    w.chunks.insert(b.pos, b);
    let changed = engine
        .stitch_chunk(&mut w, &Table, ChunkPos { x: 1, z: 0 })
        .to_vec();
    assert!(changed.contains(&ChunkPos { x: 1, z: 0 }));
    assert_eq!(
        w.chunks[&ChunkPos { x: 1, z: 0 }].block_light(0, -30, 8),
        13
    );
    Reference::new(&w, WIN_TOP).check(&w, &Table, "a+b");
    // Absent chunk position: nothing to do.
    assert!(
        engine
            .stitch_chunk(&mut w, &Table, ChunkPos { x: 9, z: 9 })
            .is_empty()
    );
}

#[test]
fn block_changed_after_manual_write_matches_set_block() {
    let mut engine = LightEngine::new();
    let mut rng = Rng(77);
    let mut w1 = lit_world(&mut rng, 2, WIN_TOP - 10, &mut engine);
    let mut w2 = TestWorld {
        chunks: w1.chunks.clone(),
    };
    for p in w1.chunks.keys().copied().collect::<Vec<_>>() {
        engine.stitch_chunk(&mut w1, &Table, p);
    }
    w2.chunks = w1.chunks.clone();
    for _ in 0..20 {
        let pos = BlockPos::new(
            rng.range(0, 32),
            rng.range(WORLD_MIN_Y, WIN_TOP),
            rng.range(0, 32),
        );
        let state = PALETTE[rng.below(PALETTE.len() as u64) as usize];
        engine.set_block(&mut w1, &Table, pos, state);
        let c = w2.chunks.get_mut(&pos.chunk()).unwrap();
        let (lx, lz) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
        let old = c.get_block(lx, pos.y, lz);
        c.set_block_keep_light(lx, pos.y, lz, state);
        engine.block_changed(&mut w2, &Table, pos, old);
    }
    assert_eq!(snapshot(&w1), snapshot(&w2));
    Reference::new(&w2, WIN_TOP).check(&w2, &Table, "block_changed");
}

#[test]
fn unloaded_chunk_or_out_of_world_is_ignored() {
    let mut engine = LightEngine::new();
    let mut w = TestWorld::default();
    assert!(
        engine
            .set_block(&mut w, &Table, BlockPos::new(0, 0, 0), STONE)
            .is_empty()
    );
    w.chunks.insert(ChunkPos { x: 0, z: 0 }, new_chunk(0, 0));
    assert!(
        engine
            .set_block(&mut w, &Table, BlockPos::new(0, 320, 0), STONE)
            .is_empty()
    );
    assert!(
        engine
            .set_block(&mut w, &Table, BlockPos::new(0, -65, 0), STONE)
            .is_empty()
    );
    assert_eq!(
        w.chunks[&ChunkPos { x: 0, z: 0 }].get_block(0, 0, 0),
        BlockState::AIR
    );
}

#[test]
fn old_column_model_still_works_and_engine_overrides_it() {
    let mut c = new_chunk(0, 0);
    c.set_block(1, 0, 1, BlockState::DIRT);
    assert_eq!(c.sky_light(1, 0, 1), 0);
    assert_eq!(c.sky_light(1, 1, 1), MAX_SKY_LIGHT);
    // `set_block_keep_light` leaves light alone but moves the heightmap.
    c.set_block_keep_light(2, 5, 2, BlockState::DIRT);
    assert_eq!(c.sky_light(2, 5, 2), 15);
    assert_eq!(c.height(HeightmapKind::WorldSurface, 2, 2), 70);
}

#[test]
fn anvil_style_conventions() {
    let mut engine = LightEngine::new();
    let mut rng = Rng(3);
    let mut c = terrain_chunk(&mut rng, 0, 0, WIN_TOP);
    engine.light_chunk(&mut c, &Table);
    // Sky light is always present; block light only where non-zero.
    assert!(c.sections.iter().all(|s| s.sky_light.is_some()));
    for s in &c.sections {
        if let Some(b) = &s.block_light {
            assert!(b.iter().any(|&x| x != 0));
        }
    }
    assert_eq!(c.sky_light_layers().count(), 26);
    assert_eq!(c.block_light_layers().count(), 26);
    assert!(
        c.sky_light_layers()
            .last()
            .unwrap()
            .iter()
            .all(|&b| b == 0xFF)
    );
}

#[test]
#[ignore = "benchmark: cargo test -p composter-world --release -- --ignored --nocapture"]
fn bench() {
    use std::time::Instant;
    let mut engine = LightEngine::new();
    let mut rng = Rng(9);
    // Terrain-like chunk on the full height: surface around y=64, caves, a few torches.
    let mut chunks = Vec::new();
    for i in 0..9 {
        let mut c = new_chunk(i % 3, i / 3);
        for z in 0..16usize {
            for x in 0..16usize {
                let h = 64 + ((x as i32 * 3 + z as i32 * 2 + i * 5) % 9);
                for y in WORLD_MIN_Y..h {
                    c.set_block_keep_light(x, y, z, STONE);
                }
            }
        }
        for _ in 0..8 {
            let (cx, cy, cz) = (rng.range(2, 14), rng.range(-50, 55), rng.range(2, 14));
            for dz in -3..=3 {
                for dx in -3..=3 {
                    for dy in -2..=2 {
                        c.set_block_keep_light(
                            (cx + dx) as usize,
                            cy + dy,
                            (cz + dz) as usize,
                            BlockState::CAVE_AIR,
                        );
                    }
                }
            }
            c.set_block_keep_light(cx as usize, cy - 2, cz as usize, TORCH);
        }
        for _ in 0..3 {
            c.set_block_keep_light(
                rng.range(0, 16) as usize,
                80,
                rng.range(0, 16) as usize,
                TORCH,
            );
        }
        chunks.push(c);
    }
    let n = 200;
    let t = Instant::now();
    for k in 0..n {
        let mut c = chunks[k % 9].clone();
        engine.light_chunk(&mut c, &Table);
        std::hint::black_box(&c);
    }
    println!(
        "light_chunk: {:?} per chunk (includes clone)",
        t.elapsed() / n as u32
    );
    let t = Instant::now();
    for k in 0..n {
        let mut c = chunks[k % 9].clone();
        std::hint::black_box(&mut c);
    }
    println!("clone only: {:?}", t.elapsed() / n as u32);

    let mut w = TestWorld::default();
    for mut c in chunks {
        engine.light_chunk(&mut c, &Table);
        w.chunks.insert(c.pos, c);
    }
    let t = Instant::now();
    for k in 0..9 {
        engine.stitch_chunk(&mut w, &Table, ChunkPos { x: k % 3, z: k / 3 });
    }
    println!(
        "stitch (9 chunks, full 3x3): {:?} per chunk",
        t.elapsed() / 9
    );
    let t = Instant::now();
    for k in 0..9 {
        engine.stitch_chunk(&mut w, &Table, ChunkPos { x: k % 3, z: k / 3 });
    }
    println!(
        "stitch again (nothing to do): {:?} per chunk",
        t.elapsed() / 9
    );

    let mut time = |label: &str, f: &mut dyn FnMut(&mut LightEngine, &mut TestWorld, i32)| {
        let t = Instant::now();
        let n = 2000;
        for i in 0..n {
            f(&mut engine, &mut w, i);
        }
        println!("{label}: {:?}", t.elapsed() / n as u32);
    };
    time("place+break stone on surface", &mut |e, w, i| {
        let p = BlockPos::new(16 + (i % 16), 73, 16 + (i / 16) % 16);
        let h = w.chunks[&p.chunk()].get_block((p.x & 15) as usize, 73, (p.z & 15) as usize);
        let s = if h == STONE { BlockState::AIR } else { STONE };
        e.set_block(w, &Table, p, s);
    });
    time("place+break torch on surface", &mut |e, w, i| {
        let p = BlockPos::new(16 + (i % 16), 75, 16 + (i / 16) % 16);
        let h = w.chunks[&p.chunk()].get_block((p.x & 15) as usize, 75, (p.z & 15) as usize);
        let s = if h == TORCH { BlockState::AIR } else { TORCH };
        e.set_block(w, &Table, p, s);
    });
    time("dig/fill underground stone", &mut |e, w, i| {
        let p = BlockPos::new(16 + (i % 16), 20 + (i % 7), 16 + (i / 16) % 16);
        let h = w.chunks[&p.chunk()].get_block((p.x & 15) as usize, p.y, (p.z & 15) as usize);
        let s = if h == STONE { BlockState::AIR } else { STONE };
        e.set_block(w, &Table, p, s);
    });
}

#[test]
fn unstitch_withdraws_block_and_sky_light_and_refills_from_surviving_sources() {
    let mut engine = LightEngine::new();
    let mut world = TestWorld::default();
    // The western sky shines under the eastern roof. A lamp in the west
    // outshines a dimmer emitter that must survive the withdrawal.
    for x in [-1, 0] {
        let mut c = new_chunk(x, 0);
        if x < 0 {
            c.set_block_keep_light(15, -52, 4, LAMP);
        } else {
            for lx in 0..16 {
                for lz in 0..16 {
                    c.set_block_keep_light(lx, -42, lz, STONE);
                }
            }
            c.set_block_keep_light(3, -52, 4, TORCH);
        }
        engine.light_chunk(&mut c, &Table);
        let pos = c.pos;
        world.chunks.insert(pos, c);
        engine.stitch_chunk(&mut world, &Table, pos);
    }
    let west = ChunkPos { x: -1, z: 0 };
    let east = ChunkPos { x: 0, z: 0 };
    assert_eq!(world.chunks[&east].block_light(0, -52, 4), 14);
    assert_eq!(world.chunks[&east].sky_light(0, -52, 8), 14);
    let mut removed = world.chunks.remove(&west).unwrap();
    assert_eq!(engine.unstitch_chunk(&mut world, &Table, &removed), &[east]);
    assert_eq!(world.chunks[&east].block_light(0, -52, 4), 11);
    assert_eq!(world.chunks[&east].sky_light(0, -52, 8), 0);
    Reference::new(&world, WIN_TOP).check(&world, &Table, "isolated under roof");
    removed.set_block_keep_light(15, -52, 4, BlockState::AIR);
    engine.light_chunk(&mut removed, &Table);
    world.chunks.insert(west, removed);
    engine.stitch_chunk(&mut world, &Table, west);
    Reference::new(&world, WIN_TOP).check(&world, &Table, "reinserted without lamp");
}

#[test]
fn unstitch_matches_relaxation_across_batched_eviction_and_reload() {
    let mut engine = LightEngine::new();
    for seed in 0..3 {
        let mut rng = Rng(seed);
        let mut world = lit_world(&mut rng, 3, WIN_TOP, &mut engine);
        let centre = ChunkPos { x: 1, z: 1 };
        let edge = ChunkPos { x: 2, z: 1 };
        let mut positions = world.chunks.keys().copied().collect::<Vec<_>>();
        positions.sort_unstable_by_key(|p| (p.x, p.z));
        for pos in positions {
            engine.stitch_chunk(&mut world, &Table, pos);
        }
        // One source crosses the corner diagonally; the second is in the
        // adjacent evicted column. Test both orders on different terrain.
        for x in [31, 32] {
            engine.set_block(&mut world, &Table, BlockPos::new(x, -6, 31), LAMP);
        }
        let mut batch = [
            world.chunks.remove(&centre).unwrap(),
            world.chunks.remove(&edge).unwrap(),
        ];
        if seed == 1 {
            batch.reverse();
        }
        let before = snapshot(&world);
        let mut changed = Vec::new();
        for chunk in &batch {
            changed.extend_from_slice(engine.unstitch_chunk(&mut world, &Table, chunk));
        }
        assert_changed_superset(&before, &world, &changed, "after batch");
        Reference::new(&world, WIN_TOP).check(&world, &Table, "after batch");
        for mut chunk in batch {
            let pos = chunk.pos;
            let x = if pos == centre { 15 } else { 0 };
            chunk.set_block_keep_light(x, -6, 15, BlockState::AIR);
            engine.light_chunk(&mut chunk, &Table);
            world.chunks.insert(pos, chunk);
            engine.stitch_chunk(&mut world, &Table, pos);
        }
        Reference::new(&world, WIN_TOP).check(&world, &Table, "after reload");
    }
}

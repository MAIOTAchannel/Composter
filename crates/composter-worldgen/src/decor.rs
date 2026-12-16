//! Surface decoration: ground plants, cacti, sugar cane and trees.
//!
//! Every decision is a pure function of world coordinates (hashes and terrain), never
//! of blocks already placed. Trees live on a jittered 6x6 grid; a chunk replays all
//! trees whose canopy can reach it in absolute cell order, so a tree crossing a chunk
//! border is complete whichever side is generated first.

use composter_world::BlockState;

use crate::NoiseGenerator;
use crate::blocks::TreeBlocks;
use crate::buf::{Buf, MAX_Y};
use crate::noise::{hash, unit};
use crate::terrain::{Biome, Column, Sample, Surface, WATER_TOP};

const TREE_CELL: i32 = 6;
/// Largest horizontal distance of a tree block from its trunk.
const TREE_REACH: i32 = 3;

const SALT_PLANT: i64 = 31;
const SALT_CACTUS: i64 = 32;
const SALT_CANE: i64 = 33;
const SALT_TREE: i64 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TreeKind {
    Oak,
    Birch,
    Spruce,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Tree {
    pub kind: TreeKind,
    pub x: i32,
    pub z: i32,
    /// Y of the ground block; the trunk starts one above.
    pub ground: i32,
    pub trunk: i32,
}

fn tree_density(biome: Biome) -> f64 {
    match biome {
        Biome::Plains => 0.03,
        Biome::Forest | Biome::BirchForest => 0.72,
        Biome::Taiga => 0.66,
        Biome::SnowyTaiga => 0.5,
        _ => 0.0,
    }
}

impl NoiseGenerator {
    fn col_hash(&self, wx: i32, wz: i32, salt: i64) -> u64 {
        self.terrain.column_hash(wx, wz, salt)
    }

    fn cactus_candidate(&self, wx: i32, wz: i32) -> bool {
        unit(self.col_hash(wx, wz, SALT_CACTUS)) < 0.012
    }

    /// Single-block plants, cacti and sugar cane for the 16x16 columns of `buf`.
    pub(crate) fn decorate_ground(
        &self,
        buf: &mut Buf,
        cols: &[Column],
        get: &dyn Fn(i32, i32) -> Sample,
    ) {
        let b = &self.blocks;
        for lz in 0..16usize {
            for lx in 0..16usize {
                let col = &cols[lz * 16 + lx];
                let (wx, wz) = (buf.x0 + lx as i32, buf.z0 + lz as i32);
                if col.entrance || col.steep || col.h < WATER_TOP || col.h + 4 > MAX_Y {
                    continue;
                }
                let y = col.h + 1;
                let hsh = self.col_hash(wx, wz, SALT_PLANT);
                let r = unit(hsh);
                let pick = (hsh >> 40) as usize;

                // Sugar cane: ground level with the sea next to it.
                if col.h == WATER_TOP
                    && matches!(
                        col.surface,
                        Surface::Grass
                            | Surface::BeachSand
                            | Surface::SeaSand
                            | Surface::DesertSand
                    )
                    && unit(self.col_hash(wx, wz, SALT_CANE)) < 0.2
                    && [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(dx, dz)| {
                        let n = get(wx + dx, wz + dz);
                        n.h < WATER_TOP && !self.terrain.biome_of(&n).is_frozen_water()
                    })
                {
                    let height = 1 + (self.col_hash(wx, wz, SALT_CANE + 100) % 3) as i32;
                    for dy in 0..height {
                        buf.set(lx, y + dy, lz, b.sugar_cane);
                    }
                    continue;
                }
                if col.h < WATER_TOP + 1 {
                    continue;
                }

                let plant: Option<BlockState> = match (col.surface, col.biome) {
                    (Surface::Grass, Biome::Plains) => {
                        if r < 0.24 {
                            Some(b.short_grass)
                        } else if r < 0.28 {
                            Some(b.flowers[pick % 5])
                        } else if r < 0.2815 {
                            Some(b.pumpkin)
                        } else {
                            None
                        }
                    }
                    (Surface::Grass, Biome::Forest) => {
                        if r < 0.12 {
                            Some(b.short_grass)
                        } else if r < 0.14 {
                            Some(b.fern)
                        } else if r < 0.16 {
                            Some(b.flowers[pick % 5])
                        } else {
                            None
                        }
                    }
                    (Surface::Grass, Biome::BirchForest) => {
                        if r < 0.14 {
                            Some(b.short_grass)
                        } else if r < 0.17 {
                            Some(b.flowers[pick % 5])
                        } else {
                            None
                        }
                    }
                    (Surface::Grass | Surface::Podzol, Biome::Taiga) => {
                        if r < 0.1 {
                            Some(b.fern)
                        } else if r < 0.2 {
                            Some(b.short_grass)
                        } else {
                            None
                        }
                    }
                    (Surface::DesertSand, Biome::Desert) if col.h >= 64 => {
                        if self.cactus_candidate(wx, wz) {
                            let ok = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().all(|&(dx, dz)| {
                                get(wx + dx, wz + dz).h <= col.h
                                    && !self.cactus_candidate(wx + dx, wz + dz)
                            });
                            if ok {
                                let height = 1 + ((hsh >> 20) % 3) as i32;
                                for dy in 0..height {
                                    buf.set(lx, y + dy, lz, b.cactus);
                                }
                            }
                            None
                        } else if r < 0.02 {
                            Some(b.dead_bush)
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if let Some(p) = plant {
                    // A snow layer or something else may already sit there; only fill air.
                    if buf.get(lx, y, lz) == 0 {
                        buf.set(lx, y, lz, p);
                    }
                }
            }
        }
    }

    /// The tree rooted in grid cell (`cx`, `cz`), if any.
    fn tree_in_cell(&self, cx: i32, cz: i32) -> Option<Tree> {
        let seed = self.seed as u64;
        let h0 = hash(seed, i64::from(cx), i64::from(cz), SALT_TREE, 0);
        let x = cx * TREE_CELL + (h0 % TREE_CELL as u64) as i32;
        let z = cz * TREE_CELL + ((h0 >> 20) % TREE_CELL as u64) as i32;
        let roll = unit(hash(seed, i64::from(cx), i64::from(cz), SALT_TREE, 1));
        if roll >= 0.72 {
            return None;
        }
        let s = self.terrain.sample(x, z);
        let biome = self.terrain.biome_of(&s);
        if roll >= tree_density(biome) {
            return None;
        }
        let col = self.terrain.column(x, z, &|a, b| self.terrain.sample(a, b));
        if !col.surface.is_soil() || col.entrance || col.steep || col.h < WATER_TOP + 1 {
            return None;
        }
        let r2 = unit(hash(seed, i64::from(cx), i64::from(cz), SALT_TREE, 2));
        let r3 = ((hash(seed, i64::from(cx), i64::from(cz), SALT_TREE, 3) >> 8) % 8) as i32;
        let (kind, trunk) = match col.biome {
            Biome::Forest => {
                if r2 < 0.1 {
                    (TreeKind::Birch, 5 + r3 % 3)
                } else {
                    (TreeKind::Oak, 4 + r3 % 3)
                }
            }
            Biome::BirchForest => (TreeKind::Birch, 5 + r3 % 3),
            Biome::Taiga | Biome::SnowyTaiga => (TreeKind::Spruce, 6 + r3 % 4),
            _ => {
                if r2 < 0.2 {
                    (TreeKind::Birch, 5 + r3 % 3)
                } else {
                    (TreeKind::Oak, 4 + r3 % 3)
                }
            }
        };
        if col.h + trunk + 3 > MAX_Y {
            return None;
        }
        Some(Tree {
            kind,
            x,
            z,
            ground: col.h,
            trunk,
        })
    }

    /// Every tree whose blocks can reach `buf`, in the global placement order.
    pub(crate) fn place_trees(&self, buf: &mut Buf) {
        let reach = TREE_REACH;
        let c0x = (buf.x0 - reach).div_euclid(TREE_CELL);
        let c1x = (buf.x0 + 15 + reach).div_euclid(TREE_CELL);
        let c0z = (buf.z0 - reach).div_euclid(TREE_CELL);
        let c1z = (buf.z0 + 15 + reach).div_euclid(TREE_CELL);
        for cz in c0z..=c1z {
            for cx in c0x..=c1x {
                if let Some(t) = self.tree_in_cell(cx, cz) {
                    self.place_tree(buf, &t);
                }
            }
        }
    }

    fn tree_blocks(&self, kind: TreeKind) -> &TreeBlocks {
        match kind {
            TreeKind::Oak => &self.blocks.oak,
            TreeKind::Birch => &self.blocks.birch,
            TreeKind::Spruce => &self.blocks.spruce,
        }
    }

    /// Calls `leaf(dx, dy, dz)` for every leaf of the tree (`dy` above the ground block).
    pub(crate) fn tree_leaves(&self, t: &Tree, mut leaf: impl FnMut(i32, i32, i32)) {
        let top = t.trunk;
        let seed = self.seed as u64;
        let coin = |dx: i32, dy: i32, dz: i32| {
            hash(
                seed,
                i64::from(t.x + dx),
                i64::from(t.z + dz),
                SALT_TREE + 5,
                i64::from(dy),
            ) & 1
                == 0
        };
        match t.kind {
            TreeKind::Oak | TreeKind::Birch => {
                for dy in top - 2..=top + 1 {
                    let r: i32 = if dy >= top { 1 } else { 2 };
                    for dz in -r..=r {
                        for dx in -r..=r {
                            if dx == 0 && dz == 0 && dy <= top {
                                continue;
                            }
                            let corner = dx.abs() == r && dz.abs() == r;
                            if corner && (dy == top + 1 || coin(dx, dy, dz)) {
                                continue;
                            }
                            leaf(dx, dy, dz);
                        }
                    }
                }
            }
            TreeKind::Spruce => {
                const RADII: [i32; 10] = [0, 1, 2, 1, 2, 3, 2, 3, 3, 3];
                for dy in (3..=top + 1).rev() {
                    let r = RADII[((top + 1 - dy) as usize).min(RADII.len() - 1)];
                    for dz in -r..=r {
                        for dx in -r..=r {
                            if dx == 0 && dz == 0 && dy <= top {
                                continue;
                            }
                            if r >= 2 && dx.abs() == r && dz.abs() == r {
                                continue;
                            }
                            leaf(dx, dy, dz);
                        }
                    }
                }
            }
        }
    }

    fn place_tree(&self, buf: &mut Buf, t: &Tree) {
        let tb = self.tree_blocks(t.kind);
        for dy in 1..=t.trunk {
            if let Some(i) = buf.locate(t.x, t.ground + dy, t.z)
                && self
                    .blocks
                    .is_tree_replaceable(BlockState(u32::from(buf.data[i])))
            {
                buf.data[i] = crate::buf::id(tb.log);
            }
        }
        self.tree_leaves(t, |dx, dy, dz| {
            let Some(i) = buf.locate(t.x + dx, t.ground + dy, t.z + dz) else {
                return;
            };
            if buf.data[i] != 0 {
                return;
            }
            let vertical = if dy > t.trunk {
                dy - t.trunk
            } else if dy < 1 {
                1 - dy
            } else {
                0
            };
            let dist = (dx.abs() + dz.abs() + vertical).clamp(1, 7) as usize;
            buf.data[i] = crate::buf::id(tb.leaves[dist]);
        });
    }
}

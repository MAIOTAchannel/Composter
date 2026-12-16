//! Scattered feature pieces: desert pyramid (`DesertPyramidPiece` + `DesertPyramidStructure.afterPlace`),
//! jungle temple (`JungleTemplePiece`) and swamp hut (`SwampHutPiece`), on top of the
//! `ScatteredFeaturePiece` base (random orientation, ground height adjustment).
//!
//! Ported from the 26.3 bytecode. Differences from vanilla:
//! - `ScatteredFeaturePiece.heightPosition` is stored once on the piece (`ground`, saved as `HPos`)
//!   by the first chunk that places it, like vanilla. The first chunk is the one holding the piece's
//!   minimum corner (generation order x, then z ascending); the value is read from the columns of
//!   that chunk (jungle temple, swamp hut) or the whole footprint (desert pyramid) of the terrain
//!   stage heightmap (structures are placed before the surface features), so it does not depend on
//!   which chunk happens to run first here. The desert pyramid's `-nextInt(3)` offset is replayed
//!   from the decoration random of that first chunk.
//! - `WorldGenRegion.getRandom()` (`placeCollapsedRoofPiece`, the cellar stairs) is a fresh
//!   `worldgen_region_random` at the chunk origin for every piece placement.

use std::sync::{Arc, OnceLock};

use composter_nbt::{Compound, Tag};

use super::bbox::BoundingBox;
use super::legacy::{Dir, Frame, LegacyPiece, Writer, into_piece, st};
use super::start::{Piece, StructureStart};
use super::template::Pos;
use crate::vanilla::data::WorldgenData;
use crate::vanilla::feature::{DecoRandom, Region};
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{LegacyRandom, RandomSource};

pub const DESERT_PYRAMID_ID: &str = "minecraft:tedp";
pub const JUNGLE_TEMPLE_ID: &str = "minecraft:tejp";
pub const SWAMP_HUT_ID: &str = "minecraft:tesh";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Desert,
    Jungle,
    Swamp,
}

/// A `ScatteredFeaturePiece`. Only the copy saved by the start chunk carries placement results;
/// the generation stub is shared across decoration passes and must remain reusable.
#[derive(Debug, Clone)]
pub struct Scattered {
    kind: Kind,
    frame: Frame,
    width: i32,
    height: i32,
    depth: i32,
    placed: [bool; 4],
    /// `heightPosition` and the shift it applied to the bounding box, set once by the first chunk
    /// that places the piece (`updateAverageGroundHeight` / `updateHeightPositionToLowestGroundHeight`).
    ground: Arc<OnceLock<(i32, i32)>>,
}

impl Scattered {
    fn new(kind: Kind, random: &mut dyn RandomSource, x: i32, z: i32, w: i32, h: i32, d: i32) -> Scattered {
        let dir = Dir::random(random);
        let bb = Frame::make_bb(x, 64, z, dir, w, h, d);
        Scattered { kind, frame: Frame::new(bb, Some(dir), 0), width: w, height: h, depth: d, placed: [false; 4], ground: Arc::default() }
    }

    fn type_id(&self) -> &'static str {
        match self.kind {
            Kind::Desert => DESERT_PYRAMID_ID,
            Kind::Jungle => JUNGLE_TEMPLE_ID,
            Kind::Swamp => SWAMP_HUT_ID,
        }
    }
}

/// `new DesertPyramidPiece(random, minBlockX, minBlockZ)`.
pub fn desert_pyramid_piece(random: &mut dyn RandomSource, x: i32, z: i32) -> Piece {
    let p = Scattered::new(Kind::Desert, random, x, z, 21, 15, 21);
    into_piece(p.type_id(), Box::new(p))
}

/// `new JungleTemplePiece(random, minBlockX, minBlockZ)`.
pub fn jungle_temple_piece(random: &mut dyn RandomSource, x: i32, z: i32) -> Piece {
    let p = Scattered::new(Kind::Jungle, random, x, z, 12, 10, 15);
    into_piece(p.type_id(), Box::new(p))
}

/// `new SwampHutPiece(random, minBlockX, minBlockZ)`.
pub fn swamp_hut_piece(random: &mut dyn RandomSource, x: i32, z: i32) -> Piece {
    let p = Scattered::new(Kind::Swamp, random, x, z, 7, 7, 9);
    into_piece(p.type_id(), Box::new(p))
}

// ------------------------------------------------------------------ height adjustment

/// `getHeightmapPos(MOTION_BLOCKING_NO_LEAVES, pos).getY()` at the terrain stage.
fn column_height(g: &VanillaGenerator, x: i32, z: i32) -> i32 {
    g.terrain_height(false, x, z)
}

/// `updateAverageGroundHeight(level, chunkBB, 0)` as the first chunk to place the piece runs it
/// (the chunk holding the minimum corner): the average height of the footprint columns inside that
/// chunk, i.e. the `heightPosition`.
fn average_ground_height(g: &VanillaGenerator, bb: BoundingBox) -> i32 {
    let (cx, cz) = (bb.min_x >> 4, bb.min_z >> 4);
    let chunk = BoundingBox::of_chunk(cx, cz, 64, 64);
    let (mut sum, mut count) = (0, 0);
    for z in bb.min_z..=bb.max_z {
        for x in bb.min_x..=bb.max_x {
            if chunk.contains(x, 64, z) {
                sum += column_height(g, x, z);
                count += 1;
            }
        }
    }
    if count == 0 { bb.min_y } else { sum / count }
}

/// `(index among the structures of its step, step)` as `place_structures` numbers them.
fn structure_slot(name: &str) -> (i32, i32) {
    let data = WorldgenData::embedded();
    let step_of = |j: &serde_json::Value| {
        let n = j["step"].as_str().unwrap_or("surface_structures");
        super::placement::STEPS.iter().position(|s| *s == n).unwrap_or(4) as i32
    };
    let mut index = 0;
    let mut step = 4;
    let mut found = None;
    for id in data.ids("structure") {
        let Some(j) = data.get("structure", &id) else { continue };
        let s = step_of(j);
        if id.strip_prefix("minecraft:").unwrap_or(&id) == name {
            found = Some(s);
            step = s;
            break;
        }
    }
    if found.is_some() {
        for id in data.ids("structure") {
            if id.strip_prefix("minecraft:").unwrap_or(&id) == name {
                break;
            }
            if data.get("structure", &id).is_some_and(|j| step_of(j) == step) {
                index += 1;
            }
        }
    }
    (index, step)
}

/// `-random.nextInt(3)` drawn by the first chunk that places the desert pyramid (its start chunk).
fn desert_first_offset(seed: i64, bb: BoundingBox) -> i32 {
    static SLOT: std::sync::OnceLock<(i32, i32)> = std::sync::OnceLock::new();
    let (index, step) = *SLOT.get_or_init(|| structure_slot("desert_pyramid"));
    let mut r = DecoRandom::new();
    let dseed = r.set_decoration_seed(seed, (bb.min_x >> 4) * 16, (bb.min_z >> 4) * 16);
    r.set_feature_seed(dseed, index, step);
    -r.next_int_bound(3)
}

/// `updateHeightPositionToLowestGroundHeight`: the lowest ground height of the footprint, the
/// `heightPosition`.
fn lowest_ground_height(g: &VanillaGenerator, bb: BoundingBox) -> i32 {
    let mut lowest = g.compiled.settings.min_y + g.compiled.settings.height;
    for z in bb.min_z..=bb.max_z {
        for x in bb.min_x..=bb.max_x {
            lowest = lowest.min(column_height(g, x, z));
        }
    }
    lowest
}

/// The bounding box of a piece after its `heightPosition` was applied. The first call stores the
/// `heightPosition` (and the shift it applied) on the piece like vanilla; every later chunk reuses it.
fn shifted_bb(g: &VanillaGenerator, seed: i64, p: &Scattered) -> BoundingBox {
    let bb = p.frame.bb;
    let (_, dy) = *p.ground.get_or_init(|| match p.kind {
        Kind::Desert => {
            let height_position = lowest_ground_height(g, bb);
            (height_position, height_position - bb.min_y + desert_first_offset(seed, bb))
        }
        Kind::Jungle | Kind::Swamp => {
            let height_position = average_ground_height(g, bb);
            (height_position, height_position - bb.min_y)
        }
    });
    bb.moved(0, dy, 0)
}

// ------------------------------------------------------------------ LegacyPiece

impl LegacyPiece for Scattered {
    fn clone_box(&self) -> Box<dyn LegacyPiece> {
        Box::new(self.clone())
    }

    fn frame(&self) -> &Frame {
        &self.frame
    }

    fn frame_mut(&mut self) -> &mut Frame {
        &mut self.frame
    }

    fn save(&self, tag: &mut Compound) {
        tag.insert("Width", self.width);
        tag.insert("Height", self.height);
        tag.insert("Depth", self.depth);
        tag.insert("HPos", self.ground.get().map_or(-1, |g| g.0));
        match self.kind {
            Kind::Desert => {
                for (i, &placed) in self.placed.iter().enumerate() {
                    tag.insert(format!("hasPlacedChest{i}"), Tag::bool(placed));
                }
            }
            Kind::Jungle => {
                let keys = ["placedMainChest", "placedHiddenChest", "placedTrap1", "placedTrap2"];
                for (key, placed) in keys.into_iter().zip(self.placed) {
                    tag.insert(key, Tag::bool(placed));
                }
            }
            Kind::Swamp => {
                tag.insert("Witch", Tag::bool(self.placed[0]));
                tag.insert("Cat", Tag::bool(self.placed[1]));
            }
        }
    }

    fn post_process(&self, w: &mut Writer, random: &mut dyn RandomSource, _reference: Pos) {
        let placed = match self.kind {
            Kind::Desert => {
                // `updateHeightPositionToLowestGroundHeight(level, -random.nextInt(3))` draws every time.
                let _ = random.next_int_bound(3);
                w.frame.bb = shifted_bb(w.g, w.seed, self);
                let mut level = level_random(w);
                desert_pyramid(w, random, &mut level, self.width, self.depth)
            }
            Kind::Jungle => {
                w.frame.bb = shifted_bb(w.g, w.seed, self);
                jungle_temple(w, random)
            }
            Kind::Swamp => {
                w.frame.bb = shifted_bb(w.g, w.seed, self);
                let spawned = swamp_hut(w);
                [spawned, spawned, false, false]
            }
        };
        // All four desert chests are at offsets 8..=12 in every orientation. Both
        // smaller structures fit the start chunk, so a clipped neighbouring pass
        // must never replace this chunk's flags or its adjusted bounding box.
        if let Some(key) = w.key
            && key.start == (w.region.cx, w.region.cz)
        {
            let mut saved = self.clone();
            saved.frame.bb = w.frame.bb;
            saved.placed = placed;
            w.region.scattered_pieces.push((key, into_piece(self.type_id(), Box::new(saved))));
        }
    }
}

/// `WorldGenRegion.getRandom()`: `worldgen_region_random` positional at the chunk origin.
fn level_random(w: &Writer) -> crate::vanilla::random::AnyRandom {
    let f = w.g.compiled.state.random_factory("minecraft:worldgen_region_random");
    f.at(w.region.cx * 16, 0, w.region.cz * 16)
}

// ------------------------------------------------------------------ desert pyramid

#[allow(clippy::too_many_lines)]
fn desert_pyramid(
    w: &mut Writer,
    random: &mut dyn RandomSource,
    level: &mut dyn RandomSource,
    wd: i32,
    dp: i32,
) -> [bool; 4] {
    let ss = st("minecraft:sandstone");
    let cut = st("minecraft:cut_sandstone");
    let chis = st("minecraft:chiseled_sandstone");
    let orange = st("minecraft:orange_terracotta");
    let blue = st("minecraft:blue_terracotta");
    let air = 0u16;

    w.generate_box(0, -4, 0, wd - 1, 0, dp - 1, ss, ss, false);
    for i in 1..=9 {
        w.generate_box(i, i, i, wd - 1 - i, i, dp - 1 - i, ss, ss, false);
        w.generate_box(i + 1, i, i + 1, wd - 2 - i, i, dp - 2 - i, air, air, false);
    }
    for x in 0..wd {
        for z in 0..dp {
            w.fill_column_down(ss, x, -5, z);
        }
    }
    let sn = st("minecraft:sandstone_stairs[facing=north]");
    let ssouth = st("minecraft:sandstone_stairs[facing=south]");
    let se = st("minecraft:sandstone_stairs[facing=east]");
    let sw = st("minecraft:sandstone_stairs[facing=west]");

    w.generate_box(0, 0, 0, 4, 9, 4, ss, air, false);
    w.generate_box(1, 10, 1, 3, 10, 3, ss, ss, false);
    w.place_block(sn, 2, 10, 0);
    w.place_block(ssouth, 2, 10, 4);
    w.place_block(se, 0, 10, 2);
    w.place_block(sw, 4, 10, 2);
    w.generate_box(wd - 5, 0, 0, wd - 1, 9, 4, ss, air, false);
    w.generate_box(wd - 4, 10, 1, wd - 2, 10, 3, ss, ss, false);
    w.place_block(sn, wd - 3, 10, 0);
    w.place_block(ssouth, wd - 3, 10, 4);
    w.place_block(se, wd - 5, 10, 2);
    w.place_block(sw, wd - 1, 10, 2);
    w.generate_box(8, 0, 0, 12, 4, 4, ss, air, false);
    w.generate_box(9, 1, 0, 11, 3, 4, air, air, false);
    for (x, y) in [(9, 1), (9, 2), (9, 3), (10, 3), (11, 3), (11, 2), (11, 1)] {
        w.place_block(cut, x, y, 1);
    }
    w.generate_box(4, 1, 1, 8, 3, 3, ss, air, false);
    w.generate_box(4, 1, 2, 8, 2, 2, air, air, false);
    w.generate_box(12, 1, 1, 16, 3, 3, ss, air, false);
    w.generate_box(12, 1, 2, 16, 2, 2, air, air, false);
    w.generate_box(5, 4, 5, wd - 6, 4, dp - 6, ss, ss, false);
    w.generate_box(9, 4, 9, 11, 4, 11, air, air, false);
    w.generate_box(8, 1, 8, 8, 3, 8, cut, cut, false);
    w.generate_box(12, 1, 8, 12, 3, 8, cut, cut, false);
    w.generate_box(8, 1, 12, 8, 3, 12, cut, cut, false);
    w.generate_box(12, 1, 12, 12, 3, 12, cut, cut, false);
    w.generate_box(1, 1, 5, 4, 4, 11, ss, ss, false);
    w.generate_box(wd - 5, 1, 5, wd - 2, 4, 11, ss, ss, false);
    w.generate_box(6, 7, 9, 6, 7, 11, ss, ss, false);
    w.generate_box(wd - 7, 7, 9, wd - 7, 7, 11, ss, ss, false);
    w.generate_box(5, 5, 9, 5, 7, 11, cut, cut, false);
    w.generate_box(wd - 6, 5, 9, wd - 6, 7, 11, cut, cut, false);
    for (x, y) in [(5, 5), (5, 6), (6, 6), (wd - 6, 5), (wd - 6, 6), (wd - 7, 6)] {
        w.place_block(air, x, y, 10);
    }
    w.generate_box(2, 4, 4, 2, 6, 4, air, air, false);
    w.generate_box(wd - 3, 4, 4, wd - 3, 6, 4, air, air, false);
    w.place_block(sn, 2, 4, 5);
    w.place_block(sn, 2, 3, 4);
    w.place_block(sn, wd - 3, 4, 5);
    w.place_block(sn, wd - 3, 3, 4);
    w.generate_box(1, 1, 3, 2, 2, 3, ss, ss, false);
    w.generate_box(wd - 3, 1, 3, wd - 2, 2, 3, ss, ss, false);
    w.place_block(ss, 1, 1, 2);
    w.place_block(ss, wd - 2, 1, 2);
    let slab = st("minecraft:sandstone_slab");
    w.place_block(slab, 1, 2, 2);
    w.place_block(slab, wd - 2, 2, 2);
    w.place_block(sw, 2, 1, 2);
    w.place_block(se, wd - 3, 1, 2);
    w.generate_box(4, 3, 5, 4, 3, 17, ss, ss, false);
    w.generate_box(wd - 5, 3, 5, wd - 5, 3, 17, ss, ss, false);
    w.generate_box(3, 1, 5, 4, 2, 16, air, air, false);
    w.generate_box(wd - 6, 1, 5, wd - 5, 2, 16, air, air, false);
    for z in (5..=17).step_by(2) {
        w.place_block(cut, 4, 1, z);
        w.place_block(chis, 4, 2, z);
        w.place_block(cut, wd - 5, 1, z);
        w.place_block(chis, wd - 5, 2, z);
    }
    for (x, z) in [(10, 7), (10, 8), (9, 9), (11, 9), (8, 10), (12, 10), (7, 10), (13, 10), (9, 11), (11, 11), (10, 12), (10, 13)] {
        w.place_block(orange, x, 0, z);
    }
    w.place_block(blue, 10, 0, 10);

    // The side walls (x = 0 and x = width - 1).
    let wall: [(i32, u16, u16, u16); 7] = [
        (2, cut, orange, cut),
        (3, cut, orange, cut),
        (4, orange, chis, orange),
        (5, cut, orange, cut),
        (6, orange, chis, orange),
        (7, orange, orange, orange),
        (8, cut, cut, cut),
    ];
    for x in [0, wd - 1] {
        for (y, a, b, c) in wall {
            w.place_block(a, x, y, 1);
            w.place_block(b, x, y, 2);
            w.place_block(c, x, y, 3);
        }
    }
    // The front and back walls (z = 0 is the front).
    for x in [2, wd - 3] {
        for (y, a, b, c) in wall {
            w.place_block(a, x - 1, y, 0);
            w.place_block(b, x, y, 0);
            w.place_block(c, x + 1, y, 0);
        }
    }
    w.generate_box(8, 4, 0, 12, 6, 0, cut, cut, false);
    w.place_block(air, 8, 6, 0);
    w.place_block(air, 12, 6, 0);
    w.place_block(orange, 9, 5, 0);
    w.place_block(chis, 10, 5, 0);
    w.place_block(orange, 11, 5, 0);

    // The trap chamber.
    w.generate_box(8, -14, 8, 12, -11, 12, cut, cut, false);
    w.generate_box(8, -10, 8, 12, -10, 12, chis, chis, false);
    w.generate_box(8, -9, 8, 12, -9, 12, cut, cut, false);
    w.generate_box(8, -8, 8, 12, -1, 12, ss, ss, false);
    w.generate_box(9, -11, 9, 11, -1, 11, air, air, false);
    w.place_block(st("minecraft:stone_pressure_plate"), 10, -11, 10);
    w.generate_box(9, -13, 9, 11, -13, 11, st("minecraft:tnt"), air, false);
    for (x, y, z, s) in [
        (8, -11, 10, air),
        (8, -10, 10, air),
        (7, -10, 10, chis),
        (7, -11, 10, cut),
        (12, -11, 10, air),
        (12, -10, 10, air),
        (13, -10, 10, chis),
        (13, -11, 10, cut),
        (10, -11, 8, air),
        (10, -10, 8, air),
        (10, -10, 7, chis),
        (10, -11, 7, cut),
        (10, -11, 12, air),
        (10, -10, 12, air),
        (10, -10, 13, chis),
        (10, -11, 13, cut),
    ] {
        w.place_block(s, x, y, z);
    }
    let mut placed = [false; 4];
    for d in Dir::HORIZONTAL {
        let i = d.data2d() as usize;
        if !placed[i] {
            placed[i] = w.create_chest(random, 10 + d.step_x() * 2, -11, 10 + d.step_z() * 2, "minecraft:chests/desert_pyramid");
        }
    }
    add_cellar(w, level);
    placed
}

fn add_cellar(w: &mut Writer, level: &mut dyn RandomSource) {
    let (x, y, z) = (16, -4, 13);
    cellar_stairs(w, level, x, y, z);
    cellar_room(w, level, x, y, z);
}

fn cellar_stairs(w: &mut Writer, level: &mut dyn RandomSource, x: i32, y: i32, z: i32) {
    let stairs = st("minecraft:sandstone_stairs[facing=west]");
    w.place_block(stairs, 13, -1, 17);
    w.place_block(stairs, 14, -2, 17);
    w.place_block(stairs, 15, -3, 17);
    let sand = st("minecraft:sand");
    let ss = st("minecraft:sandstone");
    let flag = level.next_boolean();
    w.place_block(sand, x - 4, y + 4, z + 4);
    w.place_block(sand, x - 3, y + 4, z + 4);
    w.place_block(sand, x - 2, y + 4, z + 4);
    w.place_block(sand, x - 1, y + 4, z + 4);
    w.place_block(sand, x, y + 4, z + 4);
    w.place_block(sand, x - 2, y + 3, z + 4);
    w.place_block(if flag { sand } else { ss }, x - 1, y + 3, z + 4);
    w.place_block(if flag { ss } else { sand }, x, y + 3, z + 4);
    w.place_block(sand, x - 1, y + 2, z + 4);
    w.place_block(ss, x, y + 2, z + 4);
    w.place_block(sand, x, y + 1, z + 4);
}

/// The `placeSand` positions of the cellar room in vanilla order (`getWorldPos` is applied by the caller).
fn cellar_sand_local(x: i32, y: i32, z: i32) -> Vec<Pos> {
    let mut v = Vec::new();
    for yy in y + 1..=y + 3 {
        for xx in x - 2..=x + 2 {
            for zz in z - 2..=z + 2 {
                v.push((xx, yy, zz));
            }
        }
    }
    for (dx, dz) in [(3, 0), (-3, 0), (0, 3), (0, -3)] {
        v.push((x + dx, y + 1, z + dz));
        v.push((x + dx, y + 2, z + dz));
    }
    v
}

fn cellar_room(w: &mut Writer, level: &mut dyn RandomSource, x: i32, y: i32, z: i32) {
    let cut = st("minecraft:cut_sandstone");
    let chis = st("minecraft:chiseled_sandstone");
    w.generate_box(x - 3, y + 1, z - 3, x - 3, y + 1, z + 2, cut, cut, true);
    w.generate_box(x + 3, y + 1, z - 3, x + 3, y + 1, z + 2, cut, cut, true);
    w.generate_box(x - 3, y + 1, z - 3, x + 3, y + 1, z - 2, cut, cut, true);
    w.generate_box(x - 3, y + 1, z + 3, x + 3, y + 1, z + 3, cut, cut, true);
    w.generate_box(x - 3, y + 2, z - 3, x - 3, y + 2, z + 2, chis, chis, true);
    w.generate_box(x + 3, y + 2, z - 3, x + 3, y + 2, z + 2, chis, chis, true);
    w.generate_box(x - 3, y + 2, z - 3, x + 3, y + 2, z - 2, chis, chis, true);
    w.generate_box(x - 3, y + 2, z + 3, x + 3, y + 2, z + 3, chis, chis, true);
    w.generate_box(x - 3, -1, z - 3, x - 3, -1, z + 2, cut, cut, true);
    w.generate_box(x + 3, -1, z - 3, x + 3, -1, z + 2, cut, cut, true);
    w.generate_box(x - 3, -1, z - 3, x + 3, -1, z - 2, cut, cut, true);
    w.generate_box(x - 3, -1, z + 3, x + 3, -1, z + 3, cut, cut, true);
    // placeSandBox only records positions (see `cellar_sand_local`).
    place_collapsed_roof(w, level, x - 2, y + 4, z - 2, x + 2, z + 2);
    let orange = st("minecraft:orange_terracotta");
    let blue = st("minecraft:blue_terracotta");
    w.place_block(blue, x, y, z);
    for (dx, dz) in [(1, -1), (1, 1), (-1, -1), (-1, 1), (2, 0), (-2, 0), (0, 2), (0, -2), (3, 0)] {
        w.place_block(orange, x + dx, y, z + dz);
    }
    w.place_block(cut, x + 4, y + 1, z);
    w.place_block(chis, x + 4, y + 2, z);
    w.place_block(orange, x - 3, y, z);
    w.place_block(cut, x - 4, y + 1, z);
    w.place_block(chis, x - 4, y + 2, z);
    w.place_block(orange, x, y, z + 3);
    w.place_block(orange, x, y, z - 3);
    w.place_block(cut, x, y + 1, z - 4);
    w.place_block(chis, x, -2, z - 4);
}

fn place_collapsed_roof(w: &mut Writer, level: &mut dyn RandomSource, x0: i32, y: i32, z0: i32, x1: i32, z1: i32) {
    let ss = st("minecraft:sandstone");
    let sand = st("minecraft:sand");
    for x in x0..=x1 {
        for z in z0..=z1 {
            let s = if level.next_float() < 0.33 { ss } else { sand };
            w.place_block(s, x, y, z);
        }
    }
}

/// `placeCollapsedRoof`'s `randomCollapsedRoofPos`: positional at `getWorldPos(x0, y, z0)` of a
/// thread local random seeded with the world seed.
fn collapsed_roof_pos(frame: &Frame, seed: i64, x0: i32, y: i32, z0: i32, x1: i32, z1: i32) -> Pos {
    let p = frame.world_pos(x0, y, z0);
    let mut r = LegacyRandom::new(seed).fork_positional().at(p.0, p.1, p.2);
    let x = r.next_int_bound(x1 - x0 + 1) + x0;
    let z = r.next_int_bound(z1 - z0 + 1) + z0;
    (frame.world_x(x, z), frame.world_y(y), frame.world_z(x, z))
}

/// `BlockPos.asLong`.
fn pos_as_long(p: Pos) -> i64 {
    ((i64::from(p.0) & 0x3FF_FFFF) << 38) | (i64::from(p.1) & 0xFFF) | ((i64::from(p.2) & 0x3FF_FFFF) << 12)
}

fn place_suspicious_sand(region: &mut Region, chunk: BoundingBox, p: Pos) {
    if !chunk.contains(p.0, p.1, p.2) {
        return;
    }
    region.set(p.0, p.1, p.2, st("minecraft:suspicious_sand"));
    let c = Compound::new()
        .with("id", Tag::string("minecraft:brushable_block"))
        .with("x", p.0)
        .with("y", p.1)
        .with("z", p.2)
        .with("LootTable", Tag::string("minecraft:archaeology/desert_pyramid"))
        .with("LootTableSeed", pos_as_long(p));
    region.block_entities.insert(p, c);
}

/// `DesertPyramidStructure.afterPlace`: scatters suspicious sand over the cellar's sand blocks.
pub fn desert_after_place(g: &VanillaGenerator, region: &mut Region, chunk: BoundingBox, start: &StructureStart, seed: i64) {
    let mut sand: Vec<Pos> = Vec::new();
    let mut union: Option<BoundingBox> = None;
    for piece in &start.pieces {
        let super::start::PieceData::Legacy(l) = &piece.data else { continue };
        let frame = l.frame();
        if piece.ty != DESERT_PYRAMID_ID {
            continue;
        }
        let mut f = frame.clone();
        let probe = Scattered { kind: Kind::Desert, frame: frame.clone(), width: 21, height: 15, depth: 21, placed: [false; 4], ground: Arc::default() };
        f.bb = shifted_bb(g, seed, &probe);
        union = Some(union.map_or(f.bb, |u| u.encapsulate(&f.bb)));
        sand.extend(cellar_sand_local(16, -4, 13).into_iter().map(|(x, y, z)| f.world_pos(x, y, z)));
        place_suspicious_sand(region, chunk, collapsed_roof_pos(&f, seed, 16 - 2, -4 + 4, 13 - 2, 16 + 2, 13 + 2));
    }
    let Some(union) = union else { return };
    // SortedArraySet<BlockPos> with `Vec3i.compareTo` (y, then z, then x).
    sand.sort_by_key(|p| (p.1, p.2, p.0));
    sand.dedup();
    let c = union.center();
    let mut r = LegacyRandom::new(seed).fork_positional().at(c.0, c.1, c.2);
    // Util.shuffle
    let mut i = sand.len();
    while i > 1 {
        let j = r.next_int_bound(i as i32) as usize;
        sand.swap(j, i - 1);
        i -= 1;
    }
    let mut n = (sand.len() as i32).min(5 + r.next_int_bound(3));
    for p in sand {
        if n > 0 {
            n -= 1;
            place_suspicious_sand(region, chunk, p);
        } else if chunk.contains(p.0, p.1, p.2) {
            region.set(p.0, p.1, p.2, st("minecraft:sand"));
        }
    }
}

// ------------------------------------------------------------------ jungle temple

#[allow(clippy::too_many_lines)]
fn jungle_temple(w: &mut Writer, random: &mut dyn RandomSource) -> [bool; 4] {
    let cobble = st("minecraft:cobblestone");
    let mossy = st("minecraft:mossy_cobblestone");
    // MossStoneSelector
    let mut sel = |r: &mut dyn RandomSource, _x: i32, _y: i32, _z: i32, _e: bool| if r.next_float() < 0.4 { cobble } else { mossy };
    let air = 0u16;
    macro_rules! sb {
        ($x0:expr, $y0:expr, $z0:expr, $x1:expr, $y1:expr, $z1:expr) => {
            w.generate_box_selector($x0, $y0, $z0, $x1, $y1, $z1, false, random, &mut sel)
        };
    }
    let (wd, dp) = (12, 15);
    sb!(0, -4, 0, wd - 1, 0, dp - 1);
    sb!(2, 1, 2, 9, 2, 2);
    sb!(2, 1, 12, 9, 2, 12);
    sb!(2, 1, 3, 2, 2, 11);
    sb!(9, 1, 3, 9, 2, 11);
    sb!(1, 3, 1, 10, 6, 1);
    sb!(1, 3, 13, 10, 6, 13);
    sb!(1, 3, 2, 1, 6, 12);
    sb!(10, 3, 2, 10, 6, 12);
    sb!(2, 3, 2, 9, 3, 12);
    sb!(2, 6, 2, 9, 6, 12);
    sb!(3, 7, 3, 8, 7, 11);
    sb!(4, 8, 4, 7, 8, 10);
    w.generate_air_box(3, 1, 3, 8, 2, 11);
    w.generate_air_box(4, 3, 6, 7, 3, 9);
    w.generate_air_box(2, 4, 2, 9, 5, 12);
    w.generate_air_box(4, 6, 5, 7, 6, 9);
    w.generate_air_box(5, 7, 6, 6, 7, 8);
    w.generate_air_box(5, 1, 2, 6, 2, 2);
    w.generate_air_box(5, 2, 12, 6, 2, 12);
    w.generate_air_box(5, 5, 1, 6, 5, 1);
    w.generate_air_box(5, 5, 13, 6, 5, 13);
    w.place_block(air, 1, 5, 5);
    w.place_block(air, 10, 5, 5);
    w.place_block(air, 1, 5, 9);
    w.place_block(air, 10, 5, 9);
    for z in [0, 14] {
        sb!(2, 4, z, 2, 5, z);
        sb!(4, 4, z, 4, 5, z);
        sb!(7, 4, z, 7, 5, z);
        sb!(9, 4, z, 9, 5, z);
    }
    sb!(5, 6, 0, 6, 6, 0);
    for x in [0, 11] {
        for z in (2..=12).step_by(2) {
            sb!(x, 4, z, x, 5, z);
        }
        sb!(x, 6, 5, x, 6, 5);
        sb!(x, 6, 9, x, 6, 9);
    }
    sb!(2, 7, 2, 2, 9, 2);
    sb!(9, 7, 2, 9, 9, 2);
    sb!(2, 7, 12, 2, 9, 12);
    sb!(9, 7, 12, 9, 9, 12);
    sb!(4, 9, 4, 4, 9, 4);
    sb!(7, 9, 4, 7, 9, 4);
    sb!(4, 9, 10, 4, 9, 10);
    sb!(7, 9, 10, 7, 9, 10);
    sb!(5, 9, 7, 6, 9, 7);
    let east = st("minecraft:cobblestone_stairs[facing=east]");
    let west = st("minecraft:cobblestone_stairs[facing=west]");
    let south = st("minecraft:cobblestone_stairs[facing=south]");
    let north = st("minecraft:cobblestone_stairs[facing=north]");
    w.place_block(north, 5, 9, 6);
    w.place_block(north, 6, 9, 6);
    w.place_block(south, 5, 9, 8);
    w.place_block(south, 6, 9, 8);
    for (x, y, z) in [(4, 0, 0), (5, 0, 0), (6, 0, 0), (7, 0, 0), (4, 1, 8), (4, 2, 9), (4, 3, 10), (7, 1, 8), (7, 2, 9), (7, 3, 10)] {
        w.place_block(north, x, y, z);
    }
    sb!(4, 1, 9, 4, 1, 9);
    sb!(7, 1, 9, 7, 1, 9);
    sb!(4, 1, 10, 7, 2, 10);
    sb!(5, 4, 5, 6, 4, 5);
    w.place_block(east, 4, 4, 5);
    w.place_block(west, 7, 4, 5);
    for i in 0..4 {
        w.place_block(south, 5, -i, 6 + i);
        w.place_block(south, 6, -i, 6 + i);
        w.generate_air_box(5, -i, 7 + i, 6, -i, 9 + i);
    }
    w.generate_air_box(1, -3, 12, 10, -1, 13);
    w.generate_air_box(1, -3, 1, 3, -1, 13);
    w.generate_air_box(1, -3, 1, 9, -1, 5);
    for z in (1..=13).step_by(2) {
        sb!(1, -3, z, 1, -2, z);
    }
    for z in (2..=12).step_by(2) {
        sb!(1, -1, z, 3, -1, z);
    }
    sb!(2, -2, 1, 5, -2, 1);
    sb!(7, -2, 1, 9, -2, 1);
    sb!(6, -3, 1, 6, -3, 1);
    sb!(6, -1, 1, 6, -1, 1);
    w.place_block(st("minecraft:tripwire_hook[facing=east,attached=true]"), 1, -3, 8);
    w.place_block(st("minecraft:tripwire_hook[facing=west,attached=true]"), 4, -3, 8);
    let wire_ew = st("minecraft:tripwire[east=true,west=true,attached=true]");
    w.place_block(wire_ew, 2, -3, 8);
    w.place_block(wire_ew, 3, -3, 8);
    let redstone_ns = st("minecraft:redstone_wire[north=side,south=side]");
    for z in (2..=7).rev() {
        w.place_block(redstone_ns, 5, -3, z);
    }
    w.place_block(st("minecraft:redstone_wire[north=side,west=side]"), 5, -3, 1);
    w.place_block(st("minecraft:redstone_wire[east=side,west=side]"), 4, -3, 1);
    w.place_block(mossy, 3, -3, 1);
    let trap1 = w.create_dispenser(random, 3, -2, 1, Dir::North, "minecraft:chests/jungle_temple_dispenser");
    w.place_block(st("minecraft:vine[south=true]"), 3, -2, 2);
    w.place_block(st("minecraft:tripwire_hook[facing=north,attached=true]"), 7, -3, 1);
    w.place_block(st("minecraft:tripwire_hook[facing=south,attached=true]"), 7, -3, 5);
    let wire_ns = st("minecraft:tripwire[north=true,south=true,attached=true]");
    w.place_block(wire_ns, 7, -3, 2);
    w.place_block(wire_ns, 7, -3, 3);
    w.place_block(wire_ns, 7, -3, 4);
    w.place_block(st("minecraft:redstone_wire[east=side,west=side]"), 8, -3, 6);
    w.place_block(st("minecraft:redstone_wire[west=side,south=side]"), 9, -3, 6);
    w.place_block(st("minecraft:redstone_wire[north=side,south=up]"), 9, -3, 5);
    w.place_block(mossy, 9, -3, 4);
    w.place_block(redstone_ns, 9, -2, 4);
    let trap2 = w.create_dispenser(random, 9, -2, 3, Dir::West, "minecraft:chests/jungle_temple_dispenser");
    w.place_block(st("minecraft:vine[east=true]"), 8, -1, 3);
    w.place_block(st("minecraft:vine[east=true]"), 8, -2, 3);
    let main = w.create_chest(random, 8, -3, 3, "minecraft:chests/jungle_temple");
    for (x, y, z) in [(9, -3, 2), (8, -3, 1), (4, -3, 5), (5, -2, 5), (5, -1, 5), (6, -3, 5), (7, -2, 5), (7, -1, 5), (8, -3, 5)] {
        w.place_block(mossy, x, y, z);
    }
    sb!(9, -1, 1, 9, -1, 5);
    w.generate_air_box(8, -3, 8, 10, -1, 10);
    let chis = st("minecraft:chiseled_stone_bricks");
    w.place_block(chis, 8, -2, 11);
    w.place_block(chis, 9, -2, 11);
    w.place_block(chis, 10, -2, 11);
    let lever = st("minecraft:lever[facing=north,face=wall]");
    w.place_block(lever, 8, -2, 12);
    w.place_block(lever, 9, -2, 12);
    w.place_block(lever, 10, -2, 12);
    sb!(8, -3, 8, 8, -3, 10);
    sb!(10, -3, 8, 10, -3, 10);
    w.place_block(mossy, 10, -2, 9);
    w.place_block(redstone_ns, 8, -2, 9);
    w.place_block(redstone_ns, 8, -2, 10);
    w.place_block(st("minecraft:redstone_wire[north=side,south=side,east=side,west=side]"), 10, -1, 9);
    w.place_block(st("minecraft:sticky_piston[facing=up]"), 9, -2, 8);
    w.place_block(st("minecraft:sticky_piston[facing=west]"), 10, -2, 8);
    w.place_block(st("minecraft:sticky_piston[facing=west]"), 10, -1, 8);
    w.place_block(st("minecraft:repeater[facing=north]"), 10, -2, 10);
    let hidden = w.create_chest(random, 9, -3, 10, "minecraft:chests/jungle_temple");
    [main, hidden, trap1, trap2]
}

// ------------------------------------------------------------------ swamp hut

fn swamp_hut(w: &mut Writer) -> bool {
    let planks = st("minecraft:spruce_planks");
    let log = st("minecraft:oak_log");
    let fence = st("minecraft:oak_fence");
    let air = 0u16;
    w.generate_box(1, 1, 1, 5, 1, 7, planks, planks, false);
    w.generate_box(1, 4, 2, 5, 4, 7, planks, planks, false);
    w.generate_box(2, 1, 0, 4, 1, 0, planks, planks, false);
    w.generate_box(2, 2, 2, 3, 3, 2, planks, planks, false);
    w.generate_box(1, 2, 3, 1, 3, 6, planks, planks, false);
    w.generate_box(5, 2, 3, 5, 3, 6, planks, planks, false);
    w.generate_box(2, 2, 7, 4, 3, 7, planks, planks, false);
    w.generate_box(1, 0, 2, 1, 3, 2, log, log, false);
    w.generate_box(5, 0, 2, 5, 3, 2, log, log, false);
    w.generate_box(1, 0, 7, 1, 3, 7, log, log, false);
    w.generate_box(5, 0, 7, 5, 3, 7, log, log, false);
    w.place_block(fence, 2, 3, 2);
    w.place_block(fence, 3, 3, 7);
    w.place_block(air, 1, 3, 4);
    w.place_block(air, 5, 3, 4);
    w.place_block(air, 5, 3, 5);
    w.place_block(st("minecraft:potted_red_mushroom"), 1, 3, 5);
    w.place_block(st("minecraft:crafting_table"), 3, 2, 6);
    w.place_block(st("minecraft:cauldron"), 4, 2, 6);
    w.place_block(fence, 1, 2, 1);
    w.place_block(fence, 5, 2, 1);
    let sn = st("minecraft:spruce_stairs[facing=north]");
    let se = st("minecraft:spruce_stairs[facing=east]");
    let sw = st("minecraft:spruce_stairs[facing=west]");
    let ss = st("minecraft:spruce_stairs[facing=south]");
    w.generate_box(0, 4, 1, 6, 4, 1, sn, sn, false);
    w.generate_box(0, 4, 2, 0, 4, 7, se, se, false);
    w.generate_box(6, 4, 2, 6, 4, 7, sw, sw, false);
    w.generate_box(0, 4, 8, 6, 4, 8, ss, ss, false);
    w.place_block(st("minecraft:spruce_stairs[facing=north,shape=outer_right]"), 0, 4, 1);
    w.place_block(st("minecraft:spruce_stairs[facing=north,shape=outer_left]"), 6, 4, 1);
    w.place_block(st("minecraft:spruce_stairs[facing=south,shape=outer_left]"), 0, 4, 8);
    w.place_block(st("minecraft:spruce_stairs[facing=south,shape=outer_right]"), 6, 4, 8);
    for z in (2..=7).step_by(5) {
        for x in (1..=5).step_by(4) {
            w.fill_column_down(log, x, -1, z);
        }
    }
    // The witch and the cat (`spawnedWitch` / `spawnedCat`) stand at (2, 2, 5) of the chunk holding that block.
    let p = w.world_pos(2, 2, 5);
    if w.chunk.contains(p.0, p.1, p.2) {
        let at = (f64::from(p.0) + 0.5, f64::from(p.1), f64::from(p.2) + 0.5);
        let witch = super::entities::mob(w.region, "minecraft:witch", at, 0.0, 26.0, true);
        super::entities::add_fresh(w.region, witch);
        // `Cat.finalizeSpawn` picks the variant of the structure under it: swamp huts are `cats_spawn_as_black`.
        let cat = super::entities::mob(w.region, "minecraft:cat", at, 0.0, 10.0, true)
            .with("variant", Tag::string("minecraft:all_black"))
            .with("CollarColor", Tag::Byte(14));
        super::entities::add_fresh(w.region, cat);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_data::blocks as bd;
    use composter_world::BlockState;
    use crate::vanilla::feature::Tags;
    use crate::vanilla::surface::BiomeLookup;
    use crate::vanilla::chunk::ProtoChunk;
    use crate::vanilla::random::WorldgenRandom;

    struct NoBiomes;
    impl BiomeLookup for NoBiomes {
        fn biome_at(&self, _: i32, _: i32, _: i32) -> u16 {
            0
        }
        fn id_of(&self, _: &str) -> Option<u16> {
            None
        }
        fn noise_biome(&self, _: i32, _: i32, _: i32) -> u16 {
            0
        }
    }

    const SEED: i64 = 1234567890123;

    fn is_named(region: &Region, p: Pos, name: &str) -> bool {
        bd::name(BlockState(u32::from(region.get(p.0, p.1, p.2)))) == Some(name)
    }

    /// Runs `f` against a blank 3x3 region, centred on chunk (0, 0), and returns the region.
    fn with_region<R>(f: impl FnOnce(&mut Region, &VanillaGenerator) -> R) -> (R, Vec<((i32, i32, i32), u16, u16)>) {
        let g = VanillaGenerator::new("overworld", SEED);
        let protos: Vec<ProtoChunk> = (-1..=1).flat_map(|dz| (-1..=1).map(move |dx| ProtoChunk::new(dx, dz, -64, 384, 0))).collect();
        let refs: Vec<&ProtoChunk> = protos.iter().collect();
        let biomes = NoBiomes;
        let mut region = Region::new(refs, 0, 0, &biomes);
        let r = f(&mut region, &g);
        (r, region.writes.clone())
    }

    fn piece_at(kind: Kind, dir: Dir, x: i32, y: i32, z: i32) -> Scattered {
        let (w, h, d) = match kind {
            Kind::Desert => (21, 15, 21),
            Kind::Jungle => (12, 10, 15),
            Kind::Swamp => (7, 7, 9),
        };
        Scattered { kind, frame: Frame::new(Frame::make_bb(x, y, z, dir, w, h, d), Some(dir), 0), width: w, height: h, depth: d, placed: [false; 4], ground: Arc::default() }
    }

    #[test]
    fn constructors_follow_vanilla_random_order_and_boxes() {
        let mut r = WorldgenRandom::new(0);
        r.set_large_feature_seed(SEED, 3, -2);
        let mut r2 = WorldgenRandom::new(0);
        r2.set_large_feature_seed(SEED, 3, -2);
        let dir = Dir::HORIZONTAL[r2.next_int_bound(4) as usize];
        let p = desert_pyramid_piece(&mut r, 48, -32);
        let bb = p.bb;
        assert_eq!(p.ty, "minecraft:tedp");
        assert_eq!(bb.min_y, 64);
        assert_eq!(bb.max_y, 78);
        assert_eq!((bb.x_span(), bb.z_span()), (21, 21));
        assert_eq!((bb.min_x, bb.min_z), (48, -32));
        // One nextInt(4) (the orientation) is the only draw.
        assert_eq!(r.next_int(), r2.next_int());
        let _ = dir;
        let j = jungle_temple_piece(&mut r, 0, 0);
        assert_eq!(j.ty, "minecraft:tejp");
        let s = swamp_hut_piece(&mut r, 0, 0);
        assert_eq!(s.ty, "minecraft:tesh");
        assert_eq!(s.bb.max_y - s.bb.min_y + 1, 7);
    }

    #[test]
    fn bounding_boxes_swap_width_and_depth_for_east_west() {
        let ns = piece_at(Kind::Jungle, Dir::North, 0, 64, 0);
        assert_eq!((ns.frame.bb.x_span(), ns.frame.bb.z_span()), (12, 15));
        let ew = piece_at(Kind::Jungle, Dir::East, 0, 64, 0);
        assert_eq!((ew.frame.bb.x_span(), ew.frame.bb.z_span()), (15, 12));
    }

    #[test]
    fn save_data_matches_vanilla_fields() {
        let mut c = Compound::new();
        piece_at(Kind::Desert, Dir::South, 0, 64, 0).save(&mut c);
        assert_eq!(c.get_i32("Width"), Some(21));
        assert_eq!(c.get_i32("HPos"), Some(-1));
        assert!(c.get("hasPlacedChest3").is_some());
        let mut c = Compound::new();
        piece_at(Kind::Swamp, Dir::South, 0, 64, 0).save(&mut c);
        assert!(c.get("Witch").is_some() && c.get("Cat").is_some());
    }

    #[test]
    fn saved_scattered_piece_uses_actual_clipped_placement_not_the_shared_stub() {
        let piece = piece_at(Kind::Jungle, Dir::South, 0, 64, 0);
        piece.ground.set((75, 11)).unwrap();
        with_region(|region, g| {
            let tags = Tags::new(WorldgenData::embedded());
            // Clip away the hidden chest (9,10) and trap 1 (3,1) only.
            let clip = BoundingBox::new(6, -64, 2, 9, 319, 9);
            let mut w = Writer::new(region, &tags, g, SEED, clip, piece.frame.clone());
            let key = super::super::legacy::PieceKey { structure: 0, start: (0, 0), index: 0 };
            w.key = Some(key);
            piece.post_process(&mut w, &mut WorldgenRandom::new(SEED), (0, 64, 0));
            let [(k, saved)] = w.region.scattered_pieces.as_slice() else { panic!("missing placed piece") };
            assert_eq!(*k, key);
            assert_eq!(saved.bb.min_y, 75);
            let super::super::start::PieceData::Legacy(p) = &saved.data else { unreachable!() };
            let mut c = Compound::new();
            p.save(&mut c);
            assert_eq!(c.get("placedMainChest"), Some(&Tag::bool(true)));
            assert_eq!(c.get("placedHiddenChest"), Some(&Tag::bool(false)));
            assert_eq!(c.get("placedTrap1"), Some(&Tag::bool(false)));
            assert_eq!(c.get("placedTrap2"), Some(&Tag::bool(true)));
        });
        assert_eq!(piece.frame.bb.min_y, 64);
        assert_eq!(piece.placed, [false; 4]);
    }

    #[test]
    fn desert_pyramid_places_four_chests_and_the_cellar() {
        // Orientation south (identity placement) with the footprint inside the 3x3 region.
        let piece = piece_at(Kind::Desert, Dir::South, -8, 64, -8);
        let ((count_tnt, chests, plate), _) = with_region(|region, g| {
            let tags = Tags::new(WorldgenData::embedded());
            let chunk = BoundingBox::of_chunk(0, 0, -64, 319);
            let mut frame = piece.frame.clone();
            frame.bb = frame.bb.moved(0, 20, 0);
            let mut w = Writer::new(region, &tags, g, SEED, BoundingBox::new(-24, -64, -24, 23, 319, 23), frame);
            let _ = chunk;
            let mut random = WorldgenRandom::new(0);
            random.set_large_feature_seed(SEED, 0, 0);
            let mut level = LegacyRandom::new(7);
            desert_pyramid(&mut w, &mut random, &mut level, 21, 21);
            let mut tnt = 0;
            let mut plate = 0;
            for x in -8..13 {
                for z in -8..13 {
                    for y in -20..90 {
                        if is_named(w.region, (x, y, z), "minecraft:tnt") {
                            tnt += 1;
                        }
                        if is_named(w.region, (x, y, z), "minecraft:stone_pressure_plate") {
                            plate += 1;
                        }
                    }
                }
            }
            let chests = w
                .region
                .block_entities
                .values()
                .filter(|c| c.get_str("LootTable") == Some("minecraft:chests/desert_pyramid"))
                .count();
            (tnt, chests, plate)
        });
        assert_eq!(chests, 4);
        assert_eq!(count_tnt, 9);
        assert_eq!(plate, 1);
    }

    #[test]
    fn jungle_temple_has_two_dispensers_two_chests_and_levers() {
        let piece = piece_at(Kind::Jungle, Dir::South, -6, 64, -7);
        let ((disp, chests, levers, pistons), _) = with_region(|region, g| {
            let tags = Tags::new(WorldgenData::embedded());
            let frame = piece.frame.clone();
            let mut w = Writer::new(region, &tags, g, SEED, BoundingBox::new(-24, -64, -24, 23, 319, 23), frame);
            let mut random = WorldgenRandom::new(0);
            random.set_large_feature_seed(SEED, 0, 0);
            jungle_temple(&mut w, &mut random);
            let (mut d, mut l, mut p) = (0, 0, 0);
            for x in -8..8 {
                for z in -9..9 {
                    for y in 55..80 {
                        match bd::name(BlockState(u32::from(w.region.get(x, y, z)))) {
                            Some("minecraft:lever") => l += 1,
                            Some("minecraft:sticky_piston") => p += 1,
                            _ => {}
                        }
                    }
                }
            }
            let mut c = 0;
            for be in w.region.block_entities.values() {
                match be.get_str("LootTable") {
                    Some("minecraft:chests/jungle_temple_dispenser") => d += 1,
                    Some("minecraft:chests/jungle_temple") => c += 1,
                    _ => {}
                }
            }
            (d, c, l, p)
        });
        assert_eq!((disp, chests, levers, pistons), (2, 2, 3, 3));
    }

    #[test]
    fn swamp_hut_blocks() {
        let piece = piece_at(Kind::Swamp, Dir::South, 0, 64, 0);
        let (_, writes) = with_region(|region, g| {
            let tags = Tags::new(WorldgenData::embedded());
            let frame = piece.frame.clone();
            let mut w = Writer::new(region, &tags, g, SEED, BoundingBox::new(-24, -64, -24, 23, 319, 23), frame);
            swamp_hut(&mut w);
            assert!(is_named(w.region, (3, 64 + 2, 6), "minecraft:crafting_table"));
            assert!(is_named(w.region, (4, 64 + 2, 6), "minecraft:cauldron"));
            assert!(is_named(w.region, (1, 64 + 3, 5), "minecraft:potted_red_mushroom"));
            // The witch and the cat stand at (2, 2, 5): world (2, 66, 5) for south orientation.
            let ids: Vec<&str> = w.region.entities.iter().filter_map(|e| e.get_str("id")).collect();
            assert_eq!(ids, ["minecraft:witch", "minecraft:cat"]);
            let cat = &w.region.entities[1];
            assert_eq!(cat.get_str("variant"), Some("minecraft:all_black"));
            assert_ne!(w.region.entities[0].get("UUID"), cat.get("UUID"));
            let Some(Tag::List(pos)) = cat.get("Pos") else { panic!("no Pos") };
            assert_eq!(pos, &vec![Tag::Double(2.5), Tag::Double(66.0), Tag::Double(5.5)]);
        });
        assert!(!writes.is_empty());
    }

    #[test]
    fn height_position_is_stored_once_on_the_piece() {
        let g = VanillaGenerator::new("overworld", SEED);
        let piece = piece_at(Kind::Jungle, Dir::South, 0, 64, 0);
        assert!(piece.ground.get().is_none());
        let first = shifted_bb(&g, SEED, &piece);
        let (hpos, dy) = *piece.ground.get().expect("stored by the first placement");
        assert_eq!(first, piece.frame.bb.moved(0, hpos - piece.frame.bb.min_y, 0));
        assert_eq!(dy, hpos - piece.frame.bb.min_y);
        // Later chunks reuse the stored value; the saved piece carries it as `HPos`.
        assert_eq!(shifted_bb(&g, SEED, &piece), first);
        let mut tag = Compound::new();
        piece.save(&mut tag);
        assert_eq!(tag.get_i32("HPos"), Some(hpos));
    }

    #[test]
    fn suspicious_sand_selection_is_deterministic_and_bounded() {
        let mut sand = cellar_sand_local(16, -4, 13);
        assert_eq!(sand.len(), 75 + 8);
        sand.sort_by_key(|p| (p.1, p.2, p.0));
        sand.dedup();
        assert_eq!(sand.len(), 83);
        // Util.shuffle of a 83 element list consumes 82 draws.
        let mut r = LegacyRandom::new(SEED).fork_positional().at(1, 2, 3);
        let mut i = sand.len();
        while i > 1 {
            let j = r.next_int_bound(i as i32) as usize;
            sand.swap(j, i - 1);
            i -= 1;
        }
        let n = 5 + r.next_int_bound(3);
        assert!((5..8).contains(&n));
    }
}

//! Mineshaft pieces: a port of `MineshaftPieces` (room, corridor, crossing, stairs) and
//! `MineshaftStructure.generatePieces` for the normal (oak) and mesa (dark oak) types.
//!
//! The chest minecart of a corridor is output as an entity (`structure::entities`); the cave
//! spider spawner is a plain block entity.

use std::collections::HashSet;
use std::sync::OnceLock;

use composter_data::blocks as bd;
use composter_nbt::{Compound, Tag};
use composter_world::BlockState;

use super::bbox::BoundingBox;
use super::legacy::{Dir, Frame, LegacyPiece, Writer, into_piece, st};
use super::placement::StructureDef;
use super::start::Piece;
use super::template::Pos;
use crate::vanilla::feature::bu;
use crate::vanilla::feature::{Hm, Region};
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{RandomSource, WorldgenRandom};

const MAX_DEPTH: i32 = 8;
/// `MineshaftPieces.MAGIC_START_Y`.
pub const MAGIC_START_Y: i32 = 50;

/// `MineshaftStructure.Type` block states.
struct Blocks {
    wood: u16,
    planks: u16,
    fence: u16,
    fence_west: u16,
    fence_east: u16,
    cave_air: u16,
    cobweb: u16,
    rail_ns: u16,
    rail_ew: u16,
    torch_south: u16,
    torch_north: u16,
    chain: u16,
    spawner: u16,
}

fn blocks(mesa: bool) -> &'static Blocks {
    static B: OnceLock<[Blocks; 2]> = OnceLock::new();
    let both = B.get_or_init(|| {
        let make = |wood: &str, planks: &str, fence: &str| Blocks {
            wood: st(wood),
            planks: st(planks),
            fence: st(fence),
            fence_west: st(&format!("{fence}[west=true]")),
            fence_east: st(&format!("{fence}[east=true]")),
            cave_air: st("minecraft:cave_air"),
            cobweb: st("minecraft:cobweb"),
            rail_ns: st("minecraft:rail[shape=north_south]"),
            rail_ew: st("minecraft:rail[shape=east_west]"),
            torch_south: st("minecraft:wall_torch[facing=south]"),
            torch_north: st("minecraft:wall_torch[facing=north]"),
            chain: st("minecraft:iron_chain"),
            spawner: st("minecraft:spawner"),
        };
        [
            make("minecraft:oak_log", "minecraft:oak_planks", "minecraft:oak_fence"),
            make("minecraft:dark_oak_log", "minecraft:dark_oak_planks", "minecraft:dark_oak_fence"),
        ]
    });
    &both[usize::from(mesa)]
}

fn block_of(s: u16) -> Option<u16> {
    bd::block_id(BlockState(u32::from(s)))
}

fn can_replace_for(r: &Region, p: Pos, b: &Blocks) -> bool {
    let id = block_of(r.get(p.0, p.1, p.2));
    id != block_of(b.planks) && id != block_of(b.wood) && id != block_of(b.fence) && id != block_of(b.chain)
}

/// `MineShaftPiece.canBeReplaced`: never overwrites the mineshaft's own wood.
fn can_replace_normal(r: &Region, p: Pos) -> bool {
    can_replace_for(r, p, blocks(false))
}

fn can_replace_mesa(r: &Region, p: Pos) -> bool {
    can_replace_for(r, p, blocks(true))
}

#[derive(Debug, Clone)]
enum Kind {
    Room { entrances: Vec<BoundingBox> },
    Corridor { has_rails: bool, spider: bool, placed_spider: bool, sections: i32 },
    Crossing { dir: Dir, two_floored: bool },
    Stairs,
}

#[derive(Debug, Clone)]
struct MsPiece {
    frame: Frame,
    mesa: bool,
    kind: Kind,
}

impl MsPiece {
    fn type_id(&self) -> &'static str {
        match self.kind {
            Kind::Room { .. } => "minecraft:msroom",
            Kind::Corridor { .. } => "minecraft:mscorridor",
            Kind::Crossing { .. } => "minecraft:mscrossing",
            Kind::Stairs => "minecraft:msstairs",
        }
    }

    fn bb(&self) -> BoundingBox {
        self.frame.bb
    }

    /// `StructurePiece.move` (the room also moves its entrance boxes).
    fn shift(&mut self, dy: i32) {
        self.frame.bb = self.frame.bb.moved(0, dy, 0);
        if let Kind::Room { entrances } = &mut self.kind {
            for e in entrances {
                *e = e.moved(0, dy, 0);
            }
        }
    }
}

// ------------------------------------------------------------------ layout

struct Gen<'a> {
    random: &'a mut dyn RandomSource,
    mesa: bool,
    pieces: Vec<MsPiece>,
}

impl Gen<'_> {
    fn collides(&self, bb: &BoundingBox) -> bool {
        self.pieces.iter().any(|p| p.bb().intersects(bb))
    }

    fn find_crossing(&mut self, x: i32, y: i32, z: i32, dir: Dir) -> Option<BoundingBox> {
        let height = if self.random.next_int_bound(4) == 0 { 6 } else { 2 };
        let bb = match dir {
            Dir::South => BoundingBox::new(-1, 0, 0, 3, height, 4),
            Dir::West => BoundingBox::new(-4, 0, -1, 0, height, 3),
            Dir::East => BoundingBox::new(0, 0, -1, 4, height, 3),
            _ => BoundingBox::new(-1, 0, -4, 3, height, 0),
        }
        .moved(x, y, z);
        if self.collides(&bb) { None } else { Some(bb) }
    }

    fn find_stairs(&mut self, x: i32, y: i32, z: i32, dir: Dir) -> Option<BoundingBox> {
        let bb = match dir {
            Dir::South => BoundingBox::new(0, -5, 0, 2, 2, 8),
            Dir::West => BoundingBox::new(-8, -5, 0, 0, 2, 2),
            Dir::East => BoundingBox::new(0, -5, 0, 8, 2, 2),
            _ => BoundingBox::new(0, -5, -8, 2, 2, 0),
        }
        .moved(x, y, z);
        if self.collides(&bb) { None } else { Some(bb) }
    }

    fn find_corridor(&mut self, x: i32, y: i32, z: i32, dir: Dir) -> Option<BoundingBox> {
        let mut sections = self.random.next_int_bound(3) + 2;
        while sections > 0 {
            let len = sections * 5;
            let bb = match dir {
                Dir::South => BoundingBox::new(0, 0, 0, 2, 2, len - 1),
                Dir::West => BoundingBox::new(-(len - 1), 0, 0, 0, 2, 2),
                Dir::East => BoundingBox::new(0, 0, 0, len - 1, 2, 2),
                _ => BoundingBox::new(0, 0, -(len - 1), 2, 2, 0),
            }
            .moved(x, y, z);
            if self.collides(&bb) {
                sections -= 1;
            } else {
                return Some(bb);
            }
        }
        None
    }

    /// `createRandomShaftPiece`.
    fn create_random(&mut self, x: i32, y: i32, z: i32, dir: Dir, depth: i32) -> Option<MsPiece> {
        let t = self.random.next_int_bound(100);
        let mesa = self.mesa;
        if t >= 80 {
            let bb = self.find_crossing(x, y, z, dir)?;
            let two_floored = bb.y_span() > 3;
            Some(MsPiece { frame: Frame::new(bb, None, depth), mesa, kind: Kind::Crossing { dir, two_floored } })
        } else if t >= 70 {
            let bb = self.find_stairs(x, y, z, dir)?;
            Some(MsPiece { frame: Frame::new(bb, Some(dir), depth), mesa, kind: Kind::Stairs })
        } else {
            let bb = self.find_corridor(x, y, z, dir)?;
            let has_rails = self.random.next_int_bound(3) == 0;
            let spider = !has_rails && self.random.next_int_bound(23) == 0;
            let sections = if dir.is_z_axis() { bb.z_span() / 5 } else { bb.x_span() / 5 };
            Some(MsPiece {
                frame: Frame::new(bb, Some(dir), depth),
                mesa,
                kind: Kind::Corridor { has_rails, spider, placed_spider: false, sections },
            })
        }
    }

    /// `generateAndAddPiece`: the distance limit and the type come from the start room.
    fn generate_and_add(&mut self, x: i32, y: i32, z: i32, dir: Dir, depth: i32) -> Option<usize> {
        if depth > MAX_DEPTH {
            return None;
        }
        let start = self.pieces[0].bb();
        if (x - start.min_x).abs() > 80 || (z - start.min_z).abs() > 80 {
            return None;
        }
        let piece = self.create_random(x, y, z, dir, depth + 1)?;
        self.pieces.push(piece);
        let idx = self.pieces.len() - 1;
        self.add_children(idx);
        Some(idx)
    }

    fn add_children(&mut self, idx: usize) {
        let p = &self.pieces[idx];
        let bb = p.bb();
        let depth = p.frame.gen_depth;
        let orientation = p.frame.orientation;
        match p.kind.clone() {
            Kind::Room { .. } => self.room_children(idx, bb, depth),
            Kind::Corridor { .. } => self.corridor_children(bb, depth, orientation),
            Kind::Crossing { dir, two_floored } => self.crossing_children(bb, depth, dir, two_floored),
            Kind::Stairs => self.stairs_children(bb, depth, orientation),
        }
    }

    fn room_children(&mut self, idx: usize, bb: BoundingBox, depth: i32) {
        let mut height_space = bb.y_span() - 3 - 1;
        if height_space <= 0 {
            height_space = 1;
        }
        let add = |g: &mut Gen, e: BoundingBox| {
            if let Kind::Room { entrances } = &mut g.pieces[idx].kind {
                entrances.push(e);
            }
        };
        let mut pos = 0;
        while pos < bb.x_span() {
            pos += self.random.next_int_bound(bb.x_span());
            if pos + 3 > bb.x_span() {
                break;
            }
            let y = bb.min_y + self.random.next_int_bound(height_space) + 1;
            if let Some(c) = self.generate_and_add(bb.min_x + pos, y, bb.min_z - 1, Dir::North, depth) {
                let cb = self.pieces[c].bb();
                add(self, BoundingBox::new(cb.min_x, cb.min_y, bb.min_z, cb.max_x, cb.max_y, bb.min_z + 1));
            }
            pos += 4;
        }
        pos = 0;
        while pos < bb.x_span() {
            pos += self.random.next_int_bound(bb.x_span());
            if pos + 3 > bb.x_span() {
                break;
            }
            let y = bb.min_y + self.random.next_int_bound(height_space) + 1;
            if let Some(c) = self.generate_and_add(bb.min_x + pos, y, bb.max_z + 1, Dir::South, depth) {
                let cb = self.pieces[c].bb();
                add(self, BoundingBox::new(cb.min_x, cb.min_y, bb.max_z - 1, cb.max_x, cb.max_y, bb.max_z));
            }
            pos += 4;
        }
        pos = 0;
        while pos < bb.z_span() {
            pos += self.random.next_int_bound(bb.z_span());
            if pos + 3 > bb.z_span() {
                break;
            }
            let y = bb.min_y + self.random.next_int_bound(height_space) + 1;
            if let Some(c) = self.generate_and_add(bb.min_x - 1, y, bb.min_z + pos, Dir::West, depth) {
                let cb = self.pieces[c].bb();
                add(self, BoundingBox::new(bb.min_x, cb.min_y, cb.min_z, bb.min_x + 1, cb.max_y, cb.max_z));
            }
            pos += 4;
        }
        pos = 0;
        while pos < bb.z_span() {
            pos += self.random.next_int_bound(bb.z_span());
            if pos + 3 > bb.z_span() {
                break;
            }
            let y = bb.min_y + self.random.next_int_bound(height_space) + 1;
            if let Some(c) = self.generate_and_add(bb.max_x + 1, y, bb.min_z + pos, Dir::East, depth) {
                let cb = self.pieces[c].bb();
                add(self, BoundingBox::new(bb.max_x - 1, cb.min_y, cb.min_z, bb.max_x, cb.max_y, cb.max_z));
            }
            pos += 4;
        }
    }

    fn corridor_children(&mut self, bb: BoundingBox, depth: i32, orientation: Option<Dir>) {
        let sel = self.random.next_int_bound(4);
        if let Some(dir) = orientation {
            // The y of the three side branches: minY - 1 + nextInt(3).
            match dir {
                Dir::North => {
                    if sel <= 1 {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.min_x, y, bb.min_z - 1, dir, depth);
                    } else if sel == 2 {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.min_x - 1, y, bb.min_z, Dir::West, depth);
                    } else {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.max_x + 1, y, bb.min_z, Dir::East, depth);
                    }
                }
                Dir::South => {
                    if sel <= 1 {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.min_x, y, bb.max_z + 1, dir, depth);
                    } else if sel == 2 {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.min_x - 1, y, bb.max_z - 3, Dir::West, depth);
                    } else {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.max_x + 1, y, bb.max_z - 3, Dir::East, depth);
                    }
                }
                Dir::West => {
                    if sel <= 1 {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.min_x - 1, y, bb.min_z, dir, depth);
                    } else if sel == 2 {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.min_x, y, bb.min_z - 1, Dir::North, depth);
                    } else {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.min_x, y, bb.max_z + 1, Dir::South, depth);
                    }
                }
                Dir::East => {
                    if sel <= 1 {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.max_x + 1, y, bb.min_z, dir, depth);
                    } else if sel == 2 {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.max_x - 3, y, bb.min_z - 1, Dir::North, depth);
                    } else {
                        let y = bb.min_y - 1 + self.random.next_int_bound(3);
                        self.generate_and_add(bb.max_x - 3, y, bb.max_z + 1, Dir::South, depth);
                    }
                }
            }
        }
        if depth < MAX_DEPTH {
            if matches!(orientation, Some(Dir::North | Dir::South)) {
                let mut z = bb.min_z + 3;
                while z + 3 <= bb.max_z {
                    let r = self.random.next_int_bound(5);
                    if r == 0 {
                        self.generate_and_add(bb.min_x - 1, bb.min_y, z, Dir::West, depth + 1);
                    } else if r == 1 {
                        self.generate_and_add(bb.max_x + 1, bb.min_y, z, Dir::East, depth + 1);
                    }
                    z += 5;
                }
            } else {
                let mut x = bb.min_x + 3;
                while x + 3 <= bb.max_x {
                    let r = self.random.next_int_bound(5);
                    if r == 0 {
                        self.generate_and_add(x, bb.min_y, bb.min_z - 1, Dir::North, depth + 1);
                    } else if r == 1 {
                        self.generate_and_add(x, bb.min_y, bb.max_z + 1, Dir::South, depth + 1);
                    }
                    x += 5;
                }
            }
        }
    }

    fn crossing_children(&mut self, bb: BoundingBox, depth: i32, dir: Dir, two_floored: bool) {
        let (n, s, w, e) = (Dir::North, Dir::South, Dir::West, Dir::East);
        let north = |g: &mut Gen| g.generate_and_add(bb.min_x + 1, bb.min_y, bb.min_z - 1, n, depth);
        let south = |g: &mut Gen| g.generate_and_add(bb.min_x + 1, bb.min_y, bb.max_z + 1, s, depth);
        let west = |g: &mut Gen| g.generate_and_add(bb.min_x - 1, bb.min_y, bb.min_z + 1, w, depth);
        let east = |g: &mut Gen| g.generate_and_add(bb.max_x + 1, bb.min_y, bb.min_z + 1, e, depth);
        match dir {
            Dir::South => {
                south(self);
                west(self);
                east(self);
            }
            Dir::West => {
                north(self);
                south(self);
                west(self);
            }
            Dir::East => {
                north(self);
                south(self);
                east(self);
            }
            Dir::North => {
                north(self);
                west(self);
                east(self);
            }
        }
        if two_floored {
            let y = bb.min_y + 3 + 1;
            if self.random.next_boolean() {
                self.generate_and_add(bb.min_x + 1, y, bb.min_z - 1, n, depth);
            }
            if self.random.next_boolean() {
                self.generate_and_add(bb.min_x - 1, y, bb.min_z + 1, w, depth);
            }
            if self.random.next_boolean() {
                self.generate_and_add(bb.max_x + 1, y, bb.min_z + 1, e, depth);
            }
            if self.random.next_boolean() {
                self.generate_and_add(bb.min_x + 1, y, bb.max_z + 1, s, depth);
            }
        }
    }

    fn stairs_children(&mut self, bb: BoundingBox, depth: i32, orientation: Option<Dir>) {
        match orientation {
            Some(Dir::South) => {
                self.generate_and_add(bb.min_x, bb.min_y, bb.max_z + 1, Dir::South, depth);
            }
            Some(Dir::West) => {
                self.generate_and_add(bb.min_x - 1, bb.min_y, bb.min_z, Dir::West, depth);
            }
            Some(Dir::East) => {
                self.generate_and_add(bb.max_x + 1, bb.min_y, bb.min_z, Dir::East, depth);
            }
            Some(Dir::North) | None => {
                self.generate_and_add(bb.min_x, bb.min_y, bb.min_z - 1, Dir::North, depth);
            }
        }
    }
}

/// `MineshaftStructure.findGenerationPoint`: returns the vertical offset applied to the
/// generation point (`MAGIC_START_Y` + offset is the y of the stub) and the pieces.
pub fn pieces(
    g: &VanillaGenerator,
    def: &StructureDef,
    cx: i32,
    cz: i32,
    random: &mut WorldgenRandom,
) -> Option<(i32, Vec<Piece>)> {
    let mesa = def.json["mineshaft_type"].as_str() == Some("mesa");
    // The (unused) old probability draw of `findGenerationPoint`.
    random.next_double();
    let layout = layout(g, mesa, cx, cz, random);
    layout.map(|(dy, ps)| (dy, ps.into_iter().map(|p| into_piece(p.type_id(), Box::new(p))).collect()))
}

fn layout(
    g: &VanillaGenerator,
    mesa: bool,
    cx: i32,
    cz: i32,
    random: &mut WorldgenRandom,
) -> Option<(i32, Vec<MsPiece>)> {
    let sea = g.compiled.settings.sea_level;
    let min_y = g.compiled.settings.min_y;
    let base_height = |x: i32, z: i32| g.base_height(x, z, super::start::Heights::WorldSurfaceWg);
    layout_with(mesa, cx, cz, random, sea, min_y, &base_height)
}

fn layout_with(
    mesa: bool,
    cx: i32,
    cz: i32,
    random: &mut dyn RandomSource,
    sea: i32,
    min_y: i32,
    base_height: &dyn Fn(i32, i32) -> i32,
) -> Option<(i32, Vec<MsPiece>)> {
    // MineShaftRoom constructor: the three nextInt(6) are drawn in the order maxX, maxY, maxZ.
    let (x0, z0) = (cx * 16 + 2, cz * 16 + 2);
    let max_x = x0 + 7 + random.next_int_bound(6);
    let max_y = 54 + random.next_int_bound(6);
    let max_z = z0 + 7 + random.next_int_bound(6);
    let room = MsPiece {
        frame: Frame::new(BoundingBox::new(x0, MAGIC_START_Y, z0, max_x, max_y, max_z), None, 0),
        mesa,
        kind: Kind::Room { entrances: Vec::new() },
    };
    let mut gen_ = Gen { random, mesa, pieces: vec![room] };
    gen_.add_children(0);
    let mut pieces = gen_.pieces;
    let total = pieces.iter().skip(1).fold(pieces[0].bb(), |a, p| a.encapsulate(&p.bb()));
    let dy = if mesa {
        let center = total.center();
        let surface = base_height(center.0, center.2);
        let y = if surface <= sea { sea } else { random.next_int_bound(surface - sea + 1) + sea };
        y - center.1
    } else {
        // StructurePiecesBuilder.moveBelowSeaLevel(seaLevel, minY, random, 10).
        let max_allowed = sea - 10;
        let mut y1 = total.y_span() + min_y + 1;
        if y1 < max_allowed {
            y1 += random.next_int_bound(max_allowed - y1);
        }
        y1 - total.max_y
    };
    for p in &mut pieces {
        p.shift(dy);
    }
    Some((dy, pieces))
}

// ------------------------------------------------------------------ post processing

/// `StructurePiece.isInterior` (reads the frozen `OCEAN_FLOOR_WG` heightmap).
fn interior(w: &Writer, x: i32, y: i32, z: i32) -> bool {
    let p = w.world_pos(x, y + 1, z);
    w.chunk.contains(p.0, p.1, p.2) && p.1 < w.region.height(Hm::OceanFloorWg, p.0, p.2)
}

/// `generateMaybeBox` with the `OCEAN_FLOOR_WG` interior test.
#[allow(clippy::too_many_arguments)]
fn maybe_box(
    w: &mut Writer,
    r: &mut dyn RandomSource,
    prob: f32,
    (x0, y0, z0): Pos,
    (x1, y1, z1): Pos,
    edge: u16,
    fill: u16,
    skip_air: bool,
    inside: bool,
) {
    for y in y0..=y1 {
        for x in x0..=x1 {
            for z in z0..=z1 {
                if !(r.next_float() > prob)
                    && (!skip_air || !w.is_air_at(x, y, z))
                    && (!inside || interior(w, x, y, z))
                {
                    let edge_block = y == y0 || y == y1 || x == x0 || x == x1 || z == z0 || z == z1;
                    w.place_block(if edge_block { edge } else { fill }, x, y, z);
                }
            }
        }
    }
}

fn air_box(w: &mut Writer, mesa: bool, (x0, y0, z0): Pos, (x1, y1, z1): Pos) {
    let air = blocks(mesa).cave_air;
    w.generate_box(x0, y0, z0, x1, y1, z1, air, air, false);
}

/// `isInInvalidLocation`: a blocking biome in the middle or liquid on the faces of the box
/// (grown by one block and clipped to the chunk).
fn invalid_location(w: &Writer, bb: BoundingBox) -> bool {
    let c = w.chunk;
    let (x0, x1) = ((bb.min_x - 1).max(c.min_x), (bb.max_x + 1).min(c.max_x));
    let (y0, y1) = ((bb.min_y - 1).max(c.min_y), (bb.max_y + 1).min(c.max_y));
    let (z0, z1) = ((bb.min_z - 1).max(c.min_z), (bb.max_z + 1).min(c.max_z));
    let biome = w.region.biomes.biome_at((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2);
    if blocking_biomes().contains(&biome) {
        return true;
    }
    let liquid = |x: i32, y: i32, z: i32| {
        matches!(
            bd::name(BlockState(u32::from(w.region.get(x, y, z)))),
            Some("minecraft:water" | "minecraft:lava")
        )
    };
    for x in x0..=x1 {
        for z in z0..=z1 {
            if liquid(x, y0, z) || liquid(x, y1, z) {
                return true;
            }
        }
    }
    for x in x0..=x1 {
        for y in y0..=y1 {
            if liquid(x, y, z0) || liquid(x, y, z1) {
                return true;
            }
        }
    }
    for z in z0..=z1 {
        for y in y0..=y1 {
            if liquid(x0, y, z) || liquid(x1, y, z) {
                return true;
            }
        }
    }
    false
}

/// The `#minecraft:mineshaft_blocking` biome tag (deep dark).
fn blocking_biomes() -> &'static HashSet<u16> {
    static S: OnceLock<HashSet<u16>> = OnceLock::new();
    S.get_or_init(|| {
        let mut set = super::placement::biome_holder_set(
            crate::vanilla::data::WorldgenData::embedded(),
            &serde_json::json!("#minecraft:mineshaft_blocking"),
        );
        if set.is_empty()
            && let Some(b) = crate::vanilla::biome::biome_id("minecraft:deep_dark")
        {
            set.insert(b);
        }
        set
    })
}

/// `setPlanksBlock`: planks below the floor where the block cannot carry anything.
fn set_planks(w: &mut Writer, planks: u16, x: i32, y: i32, z: i32) {
    if !interior(w, x, y, z) {
        return;
    }
    let p = w.world_pos(x, y, z);
    let cur = w.region.get(p.0, p.1, p.2);
    if !bu::face_sturdy(cur, bu::Dir::Up) {
        w.region.set(p.0, p.1, p.2, planks);
    }
}

fn is_block(s: u16, other: u16) -> bool {
    block_of(s) == block_of(other)
}

/// `Block.canSupportCenter(level, pos, DOWN)` and not a falling block.
fn can_hang_chain_below(s: u16) -> bool {
    let falling = matches!(
        bd::name(BlockState(u32::from(s))),
        Some(n) if n == "minecraft:sand" || n == "minecraft:red_sand" || n == "minecraft:gravel"
            || n == "minecraft:suspicious_sand" || n == "minecraft:suspicious_gravel"
            || n.ends_with("_concrete_powder") || n.ends_with("anvil")
            || n == "minecraft:dragon_egg" || n == "minecraft:scaffolding"
    );
    // Center support, not a full face: the corridor's own fence post right above the floor counts,
    // so a floor plank over a void gets neither a pillar nor a chain.
    !falling && bu::center_sturdy(s, bu::Dir::Down)
}

/// `isSupportingBox`: every block above `(x0..=x1, y + 1, z)` must be non-air.
fn supporting_box(w: &Writer, x0: i32, x1: i32, y: i32, z: i32) -> bool {
    (x0..=x1).all(|x| !w.is_air_at(x, y + 1, z))
}

fn fill_column_between(w: &mut Writer, s: u16, x: i32, z: i32, from: i32, to: i32) {
    for y in from..to {
        w.region.set(x, y, z, s);
    }
}

/// `fillPillarDownOrChainUp`.
fn fill_pillar_down_or_chain_up(w: &mut Writer, b: &Blocks, state: u16, x: i32, y: i32, z: i32) {
    let p = w.world_pos(x, y, z);
    if !w.chunk.contains(p.0, p.1, p.2) {
        return;
    }
    let (px, y0, pz) = p;
    let min_y = w.region.min_y;
    let max_y = w.region.min_y + w.region.height - 1;
    let (mut can_pillar, mut can_chain) = (true, true);
    let mut dist = 1;
    while can_pillar || can_chain {
        if can_pillar {
            let cur = w.region.get(px, y0 - dist, pz);
            let replaceable = Writer::replaceable_by_structures(cur)
                && block_of(cur) != bd::block_id_by_name("minecraft:lava");
            if !replaceable && bu::face_sturdy(cur, bu::Dir::Up) {
                fill_column_between(w, state, px, pz, y0 - dist + 1, y0);
                return;
            }
            can_pillar = dist <= 20 && replaceable && y0 - dist > min_y + 1;
        }
        if can_chain {
            let cur = w.region.get(px, y0 + dist, pz);
            let replaceable = Writer::replaceable_by_structures(cur);
            if !replaceable && can_hang_chain_below(cur) {
                w.region.set(px, y0 + 1, pz, b.fence);
                fill_column_between(w, b.chain, px, pz, y0 + 2, y0 + dist);
                return;
            }
            can_chain = dist <= 50 && replaceable && y0 + dist < max_y;
        }
        dist += 1;
    }
}

/// `placeDoubleLowerOrUpperSupport`.
fn double_support(w: &mut Writer, b: &Blocks, x: i32, y: i32, z: i32) {
    if is_block(w.get_block(x, y, z), b.planks) {
        fill_pillar_down_or_chain_up(w, b, b.wood, x, y, z);
    }
    if is_block(w.get_block(x + 2, y, z), b.planks) {
        fill_pillar_down_or_chain_up(w, b, b.wood, x + 2, y, z);
    }
}

/// `placeSupport` (a pair of fence posts with a beam; `y1` is the beam height).
#[allow(clippy::too_many_arguments)]
fn place_support(w: &mut Writer, b: &Blocks, r: &mut dyn RandomSource, x0: i32, y0: i32, z: i32, y1: i32, x1: i32) {
    if !supporting_box(w, x0, x1, y1, z) {
        return;
    }
    w.generate_box(x0, y0, z, x0, y1 - 1, z, b.fence_west, b.cave_air, false);
    w.generate_box(x1, y0, z, x1, y1 - 1, z, b.fence_east, b.cave_air, false);
    if r.next_int_bound(4) == 0 {
        w.generate_box(x0, y1, z, x0, y1, z, b.planks, b.cave_air, false);
        w.generate_box(x1, y1, z, x1, y1, z, b.planks, b.cave_air, false);
    } else {
        w.generate_box(x0, y1, z, x1, y1, z, b.planks, b.cave_air, false);
        w.maybe_generate_block(r, 0.05, x0 + 1, y1, z - 1, b.torch_south);
        w.maybe_generate_block(r, 0.05, x0 + 1, y1, z + 1, b.torch_north);
    }
}

/// `hasSturdyNeighbours`.
fn has_sturdy_neighbours(w: &Writer, x: i32, y: i32, z: i32, count: i32) -> bool {
    let (px, py, pz) = w.world_pos(x, y, z);
    let mut n = 0;
    for d in bu::Dir::ALL {
        let s = d.step();
        let (nx, ny, nz) = (px + s.0, py + s.1, pz + s.2);
        if w.chunk.contains(nx, ny, nz) && bu::face_sturdy(w.region.get(nx, ny, nz), d.opposite()) {
            n += 1;
            if n >= count {
                return true;
            }
        }
    }
    false
}

/// `maybePlaceCobWeb`.
fn maybe_cobweb(w: &mut Writer, b: &Blocks, r: &mut dyn RandomSource, prob: f32, x: i32, y: i32, z: i32) {
    if interior(w, x, y, z) && r.next_float() < prob && has_sturdy_neighbours(w, x, y, z, 2) {
        w.place_block(b.cobweb, x, y, z);
    }
}

/// Corridor `createChest`: a rail with a chest minecart holding `chests/abandoned_mineshaft` loot.
fn corridor_chest(w: &mut Writer, b: &Blocks, r: &mut dyn RandomSource, x: i32, y: i32, z: i32) {
    let p = w.world_pos(x, y, z);
    if w.chunk.contains(p.0, p.1, p.2)
        && w.is_air_at(x, y, z)
        && !BlockState(u32::from(w.region.get(p.0, p.1 - 1, p.2))).is_air()
    {
        let rail = if r.next_boolean() { b.rail_ns } else { b.rail_ew };
        w.place_block(rail, x, y, z);
        let seed = r.next_long();
        let at = (f64::from(p.0) + 0.5, f64::from(p.1) + 0.5, f64::from(p.2) + 0.5);
        let cart = super::entities::base(w.region, "minecraft:chest_minecart", at, 0.0, 0.0)
            .with("LootTable", Tag::string("minecraft:chests/abandoned_mineshaft"))
            .with("LootTableSeed", seed);
        super::entities::add_fresh(w.region, cart);
    }
}

impl LegacyPiece for MsPiece {
    fn clone_box(&self) -> Box<dyn LegacyPiece> {
        Box::new(self.clone())
    }

    fn frame(&self) -> &Frame {
        &self.frame
    }

    fn frame_mut(&mut self) -> &mut Frame {
        &mut self.frame
    }

    fn placed_copy(&self, g: &VanillaGenerator, key: super::legacy::PieceKey) -> Option<Box<dyn LegacyPiece>> {
        if !matches!(self.kind, Kind::Corridor { spider: true, placed_spider: false, .. }) {
            return None;
        }
        // Unlike a throne, a spider corridor can be blocked by liquid or fail
        // its interior test. Only a recorded placement sets hasPlacedSpider.
        if !g.spider_placed_for_save(key, &self.frame.bb) {
            return None;
        }
        let mut placed = self.clone();
        if let Kind::Corridor { placed_spider, .. } = &mut placed.kind {
            *placed_spider = true;
        }
        Some(Box::new(placed))
    }

    fn save(&self, tag: &mut Compound) {
        tag.insert("MST", i32::from(self.mesa));
        match &self.kind {
            Kind::Room { entrances } => {
                tag.insert(
                    "Entrances",
                    Tag::List(
                        entrances
                            .iter()
                            .map(|e| Tag::IntArray(vec![e.min_x, e.min_y, e.min_z, e.max_x, e.max_y, e.max_z]))
                            .collect(),
                    ),
                );
            }
            Kind::Corridor { has_rails, spider, placed_spider, sections } => {
                tag.insert("hr", Tag::bool(*has_rails));
                tag.insert("sc", Tag::bool(*spider));
                tag.insert("hps", Tag::bool(*placed_spider));
                tag.insert("Num", *sections);
            }
            Kind::Crossing { dir, two_floored } => {
                tag.insert("tf", Tag::bool(*two_floored));
                tag.insert("D", Tag::Byte(dir.data2d() as i8));
            }
            Kind::Stairs => {}
        }
    }

    fn post_process(&self, w: &mut Writer, random: &mut dyn RandomSource, _reference: Pos) {
        w.replace_filter = Some(if self.mesa { can_replace_mesa } else { can_replace_normal });
        if invalid_location(w, self.bb()) {
            return;
        }
        let b = blocks(self.mesa);
        let bb = self.bb();
        match &self.kind {
            Kind::Room { entrances } => {
                air_box(w, self.mesa, (bb.min_x, bb.min_y + 1, bb.min_z), (bb.max_x, (bb.min_y + 3).min(bb.max_y), bb.max_z));
                for e in entrances {
                    air_box(w, self.mesa, (e.min_x, e.max_y - 2, e.min_z), (e.max_x, e.max_y, e.max_z));
                }
                w.generate_upper_half_sphere(
                    bb.min_x,
                    bb.min_y + 4,
                    bb.min_z,
                    bb.max_x,
                    bb.max_y,
                    bb.max_z,
                    b.cave_air,
                    false,
                );
            }
            Kind::Corridor { has_rails, spider, placed_spider, sections } => {
                corridor_post(w, b, random, *has_rails, *spider, *placed_spider, *sections);
            }
            Kind::Crossing { two_floored, .. } => crossing_post(w, b, self.mesa, bb, *two_floored),
            Kind::Stairs => {
                air_box(w, self.mesa, (0, 5, 0), (2, 7, 1));
                air_box(w, self.mesa, (0, 0, 7), (2, 2, 8));
                for i in 0..5 {
                    air_box(w, self.mesa, (0, 5 - i - i32::from(i < 4), 2 + i), (2, 7 - i, 2 + i));
                }
            }
        }
    }
}

fn crossing_post(w: &mut Writer, b: &Blocks, mesa: bool, bb: BoundingBox, two_floored: bool) {
    if two_floored {
        air_box(w, mesa, (bb.min_x + 1, bb.min_y, bb.min_z), (bb.max_x - 1, bb.min_y + 3 - 1, bb.max_z));
        air_box(w, mesa, (bb.min_x, bb.min_y, bb.min_z + 1), (bb.max_x, bb.min_y + 3 - 1, bb.max_z - 1));
        air_box(w, mesa, (bb.min_x + 1, bb.max_y - 2, bb.min_z), (bb.max_x - 1, bb.max_y, bb.max_z));
        air_box(w, mesa, (bb.min_x, bb.max_y - 2, bb.min_z + 1), (bb.max_x, bb.max_y, bb.max_z - 1));
        air_box(w, mesa, (bb.min_x + 1, bb.min_y + 3, bb.min_z + 1), (bb.max_x - 1, bb.min_y + 3, bb.max_z - 1));
    } else {
        air_box(w, mesa, (bb.min_x + 1, bb.min_y, bb.min_z), (bb.max_x - 1, bb.max_y, bb.max_z));
        air_box(w, mesa, (bb.min_x, bb.min_y, bb.min_z + 1), (bb.max_x, bb.max_y, bb.max_z - 1));
    }
    let pillar = |w: &mut Writer, x: i32, z: i32| {
        if !w.is_air_at(x, bb.max_y + 1, z) {
            w.generate_box(x, bb.min_y, z, x, bb.max_y, z, b.planks, b.cave_air, false);
        }
    };
    pillar(w, bb.min_x + 1, bb.min_z + 1);
    pillar(w, bb.min_x + 1, bb.max_z - 1);
    pillar(w, bb.max_x - 1, bb.min_z + 1);
    pillar(w, bb.max_x - 1, bb.max_z - 1);
    let y = bb.min_y - 1;
    for x in bb.min_x..=bb.max_x {
        for z in bb.min_z..=bb.max_z {
            set_planks(w, b.planks, x, y, z);
        }
    }
}

fn corridor_post(
    w: &mut Writer,
    b: &Blocks,
    r: &mut dyn RandomSource,
    has_rails: bool,
    spider: bool,
    placed_spider: bool,
    sections: i32,
) {
    let z1 = sections * 5 - 1;
    w.generate_box(0, 0, 0, 2, 1, z1, b.cave_air, b.cave_air, false);
    maybe_box(w, r, 0.8, (0, 2, 0), (2, 2, z1), b.cave_air, b.cave_air, false, false);
    if spider {
        maybe_box(w, r, 0.6, (0, 0, 0), (2, 1, z1), b.cobweb, b.cave_air, false, true);
    }
    // `hasPlacedSpider` is piece state that outlives the chunk: it is already set when a chunk the
    // corridor touches that was generated earlier placed the spawner.
    let mut placed = placed_spider
        || (spider && w.key.is_some_and(|k| w.g.spider_placed_before(k, &w.frame.bb, w.region.cx, w.region.cz)));
    for i in 0..sections {
        let z = 2 + i * 5;
        place_support(w, b, r, 0, 0, z, 2, 2);
        maybe_cobweb(w, b, r, 0.1, 0, 2, z - 1);
        maybe_cobweb(w, b, r, 0.1, 2, 2, z - 1);
        maybe_cobweb(w, b, r, 0.1, 0, 2, z + 1);
        maybe_cobweb(w, b, r, 0.1, 2, 2, z + 1);
        maybe_cobweb(w, b, r, 0.05, 0, 2, z - 2);
        maybe_cobweb(w, b, r, 0.05, 2, 2, z - 2);
        maybe_cobweb(w, b, r, 0.05, 0, 2, z + 2);
        maybe_cobweb(w, b, r, 0.05, 2, 2, z + 2);
        if r.next_int_bound(100) == 0 {
            corridor_chest(w, b, r, 2, 0, z - 1);
        }
        if r.next_int_bound(100) == 0 {
            corridor_chest(w, b, r, 0, 0, z + 1);
        }
        if spider && !placed {
            let z2 = z - 1 + r.next_int_bound(3);
            let p = w.world_pos(1, 0, z2);
            if w.chunk.contains(p.0, p.1, p.2) && interior(w, 1, 0, z2) {
                placed = true;
                if let Some(k) = w.key {
                    w.region.placed_spiders.push(k);
                }
                w.region.set(p.0, p.1, p.2, b.spawner);
                w.set_spawner(p, "minecraft:cave_spider");
            }
        }
    }
    for x in 0..=2 {
        for z in 0..=z1 {
            set_planks(w, b.planks, x, -1, z);
        }
    }
    double_support(w, b, 0, -1, 2);
    if sections > 1 {
        double_support(w, b, 0, -1, z1 - 2);
    }
    if has_rails {
        for z in 0..=z1 {
            let below = w.get_block(1, -1, z);
            if !BlockState(u32::from(below)).is_air() && bd::is_solid_render(BlockState(u32::from(below))) {
                let prob = if interior(w, 1, 0, z) { 0.7 } else { 0.9 };
                w.maybe_generate_block(r, prob, 1, 0, z, b.rail_ns);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vanilla::random::LegacyRandom;

    fn lay(mesa: bool, cx: i32, cz: i32, seed: i64) -> (i32, Vec<MsPiece>) {
        let mut r = LegacyRandom::new(seed);
        layout_with(mesa, cx, cz, &mut r, 63, -64, &|_, _| 80).unwrap()
    }

    #[test]
    fn layout_is_deterministic_and_well_formed() {
        for seed in 0..30 {
            let (dy, a) = lay(false, 3, -5, seed);
            let (dy2, b) = lay(false, 3, -5, seed);
            assert_eq!(dy, dy2);
            assert_eq!(a.len(), b.len());
            assert!(matches!(a[0].kind, Kind::Room { .. }));
            for (p, q) in a.iter().zip(&b) {
                assert_eq!(p.bb(), q.bb());
                assert_eq!(p.type_id(), q.type_id());
            }
            // The piece boxes never collide with an earlier piece except the parent they hang off,
            // and children stay within 80 blocks of the start room (the room itself is up to 12 wide).
            let start = a[0].bb();
            for p in &a {
                assert!((p.bb().min_x - start.min_x).abs() <= 80 + 30);
                assert!((p.bb().min_z - start.min_z).abs() <= 80 + 30);
                assert!(p.frame.gen_depth <= MAX_DEPTH + 1);
            }
        }
    }

    #[test]
    fn below_sea_level_and_above_min_y() {
        for seed in 0..50 {
            let (_, ps) = lay(false, 0, 0, seed);
            let lo = ps.iter().map(|p| p.bb().min_y).min().unwrap();
            let hi = ps.iter().map(|p| p.bb().max_y).max().unwrap();
            // moveBelowSeaLevel(63, -64, random, 10): the lowest block is at least minY + 2 and
            // the top stays below sea level - 10 unless the shaft is too tall for that.
            assert!(lo >= -64 + 2, "min {lo}");
            assert!(hi < 63 - 10 || lo == -64 + 2, "max {hi}");
        }
    }

    #[test]
    fn mesa_sits_between_sea_level_and_surface() {
        let (dy, ps) = lay(true, 4, 4, 7);
        let total = ps.iter().skip(1).fold(ps[0].bb(), |a, p| a.encapsulate(&p.bb()));
        let center_y = total.center().1;
        assert!((63..=80).contains(&center_y), "center {center_y} dy {dy}");
    }

    #[test]
    fn corridor_sections_match_box() {
        let (_, ps) = lay(false, 1, 1, 11);
        for p in &ps {
            if let Kind::Corridor { sections, .. } = p.kind {
                let len = if p.frame.orientation.unwrap().is_z_axis() { p.bb().z_span() } else { p.bb().x_span() };
                assert_eq!(len, sections * 5);
                assert_eq!(p.bb().y_span(), 3);
            }
        }
    }

    #[test]
    fn crossing_direction_is_a_byte_in_both_mineshaft_variants() {
        for mesa in [false, true] {
            for dir in Dir::HORIZONTAL {
                let crossing = MsPiece {
                    frame: Frame::new(BoundingBox::new(-4, 12, 9, 0, 14, 13), None, 1),
                    mesa,
                    kind: Kind::Crossing { dir, two_floored: false },
                };
                let mut tag = Compound::new();
                crossing.save(&mut tag);
                assert_eq!(tag.get("D"), Some(&Tag::Byte(dir.data2d() as i8)));
                assert_eq!(tag.get("MST"), Some(&Tag::Int(i32::from(mesa))));
            }
        }
    }

    #[test]
    fn save_tags_use_vanilla_keys() {
        let (_, ps) = lay(false, 0, 0, 5);
        let mut t = Compound::new();
        ps[0].save(&mut t);
        assert!(matches!(t.get("MST"), Some(Tag::Int(0))));
        assert!(t.get("Entrances").is_some());
        assert_eq!(ps[0].type_id(), "minecraft:msroom");
    }

    /// The layout of the official 26.3 server for seed 1234567890123, start chunk (-1, -32)
    /// (a normal mineshaft; 47 pieces, the other starts checked were identical as well).
    #[test]
    fn layout_matches_vanilla() {
        let mut r = WorldgenRandom::new(0);
        r.set_large_feature_seed(1234567890123, -1, -32);
        r.next_double();
        let (dy, ps) = layout_with(false, -1, -32, &mut r, 63, -64, &|_, _| 0).unwrap();
        assert_eq!(ps.len(), 47);
        assert_eq!(dy, -98);
        let line = |p: &MsPiece| {
            let b = p.bb();
            format!(
                "{} {} {} {} {} {} {} {} {}",
                p.type_id(),
                b.min_x,
                b.min_y,
                b.min_z,
                b.max_x,
                b.max_y,
                b.max_z,
                p.frame.gen_depth,
                p.frame.orientation.map_or(-1, |d| d.data2d())
            )
        };
        assert_eq!(line(&ps[0]), "minecraft:msroom -14 -48 -510 -6 -40 -499 0 -1");
        assert_eq!(line(&ps[2]), "minecraft:mscorridor -9 -46 -525 -7 -44 -516 2 2");
        assert_eq!(line(&ps[10]), "minecraft:msstairs -26 -51 -473 -24 -44 -465 9 0");
        assert_eq!(line(&ps[46]), "minecraft:mscorridor 14 -41 -547 16 -39 -538 9 2");
        let Kind::Room { entrances } = &ps[0].kind else { panic!() };
        assert_eq!(
            entrances,
            &vec![BoundingBox::new(-10, -46, -510, -6, -44, -509), BoundingBox::new(-12, -45, -500, -8, -43, -499)]
        );
        let Kind::Corridor { sections, spider, .. } = ps[4].kind else { panic!() };
        assert_eq!((sections, spider), (3, true));
    }
}

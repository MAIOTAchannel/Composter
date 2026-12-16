//! Stronghold pieces: a port of `StrongholdPieces` and `StrongholdStructure.generatePieces`.
//! The piece weight table, the imposed piece and the previous piece are per start state instead
//! of the global statics of vanilla.

use std::sync::OnceLock;

use composter_nbt::{Compound, Tag};

use super::bbox::BoundingBox;
use super::legacy::{Dir, Frame, LegacyPiece, Writer, into_piece, st};
use super::placement::StructureDef;
use super::start::Piece;
use super::template::Pos;
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{RandomSource, WorldgenRandom};

/// `StrongholdPiece.SmallDoorType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Door {
    Opening,
    Wood,
    Grates,
    Iron,
}

impl Door {
    fn name(self) -> &'static str {
        match self {
            Door::Opening => "OPENING",
            Door::Wood => "WOOD_DOOR",
            Door::Grates => "GRATES",
            Door::Iron => "IRON_DOOR",
        }
    }

    /// `randomSmallDoor`.
    fn random(r: &mut dyn RandomSource) -> Door {
        match r.next_int_bound(5) {
            2 => Door::Wood,
            3 => Door::Grates,
            4 => Door::Iron,
            _ => Door::Opening,
        }
    }
}

/// The piece classes of the weight table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Straight,
    PrisonHall,
    LeftTurn,
    RightTurn,
    RoomCrossing,
    StraightStairsDown,
    StairsDown,
    FiveCrossing,
    ChestCorridor,
    Library,
    PortalRoom,
}

#[derive(Debug, Clone)]
enum Shape {
    ChestCorridor,
    Filler {
        steps: i32,
    },
    FiveCrossing {
        left_low: bool,
        left_high: bool,
        right_low: bool,
        right_high: bool,
    },
    LeftTurn,
    RightTurn,
    Library {
        tall: bool,
    },
    PortalRoom,
    PrisonHall,
    RoomCrossing {
        ty: i32,
    },
    /// `source` is the `StartPiece` (type `SHStart`).
    StairsDown {
        source: bool,
    },
    Straight {
        left: bool,
        right: bool,
    },
    StraightStairsDown,
}

#[derive(Debug, Clone)]
struct ShPiece {
    frame: Frame,
    door: Door,
    shape: Shape,
}

impl ShPiece {
    fn new(bb: BoundingBox, dir: Dir, depth: i32, door: Door, shape: Shape) -> ShPiece {
        ShPiece {
            frame: Frame::new(bb, Some(dir), depth),
            door,
            shape,
        }
    }

    fn type_id(&self) -> &'static str {
        match self.shape {
            Shape::ChestCorridor => "minecraft:shcc",
            Shape::Filler { .. } => "minecraft:shfc",
            Shape::FiveCrossing { .. } => "minecraft:sh5c",
            Shape::LeftTurn => "minecraft:shlt",
            Shape::RightTurn => "minecraft:shrt",
            Shape::Library { .. } => "minecraft:shli",
            Shape::PortalRoom => "minecraft:shpr",
            Shape::PrisonHall => "minecraft:shph",
            Shape::RoomCrossing { .. } => "minecraft:shrc",
            Shape::StairsDown { source: true } => "minecraft:shstart",
            Shape::StairsDown { source: false } => "minecraft:shsd",
            Shape::Straight { .. } => "minecraft:shs",
            Shape::StraightStairsDown => "minecraft:shssd",
        }
    }
}

struct Weight {
    kind: Kind,
    weight: i32,
    max: i32,
    count: i32,
}

impl Weight {
    fn do_place(&self, depth: i32) -> bool {
        let base = self.max == 0 || self.count < self.max;
        match self.kind {
            Kind::Library => base && depth > 4,
            Kind::PortalRoom => base && depth > 5,
            _ => base,
        }
    }

    fn is_valid(&self) -> bool {
        self.max == 0 || self.count < self.max
    }
}

const WEIGHTS: [(Kind, i32, i32); 11] = [
    (Kind::Straight, 40, 0),
    (Kind::PrisonHall, 5, 5),
    (Kind::LeftTurn, 20, 0),
    (Kind::RightTurn, 20, 0),
    (Kind::RoomCrossing, 10, 6),
    (Kind::StraightStairsDown, 5, 5),
    (Kind::StairsDown, 5, 5),
    (Kind::FiveCrossing, 5, 4),
    (Kind::ChestCorridor, 5, 4),
    (Kind::Library, 10, 2),
    (Kind::PortalRoom, 20, 1),
];

/// `BoundingBox.orientBox`.
#[allow(clippy::too_many_arguments)]
fn orient_box(
    fx: i32,
    fy: i32,
    fz: i32,
    ox: i32,
    oy: i32,
    oz: i32,
    w: i32,
    h: i32,
    d: i32,
    dir: Dir,
) -> BoundingBox {
    match dir {
        Dir::South => BoundingBox::new(
            fx + ox,
            fy + oy,
            fz + oz,
            fx + w - 1 + ox,
            fy + h - 1 + oy,
            fz + d - 1 + oz,
        ),
        Dir::North => BoundingBox::new(
            fx + ox,
            fy + oy,
            fz - d + 1 + oz,
            fx + w - 1 + ox,
            fy + h - 1 + oy,
            fz + oz,
        ),
        Dir::West => BoundingBox::new(
            fx - d + 1 + oz,
            fy + oy,
            fz + ox,
            fx + oz,
            fy + h - 1 + oy,
            fz + w - 1 + ox,
        ),
        Dir::East => BoundingBox::new(
            fx + oz,
            fy + oy,
            fz + ox,
            fx + d - 1 + oz,
            fy + h - 1 + oy,
            fz + w - 1 + ox,
        ),
    }
}

fn is_ok_box(bb: &BoundingBox) -> bool {
    bb.min_y > 10
}

/// Per start generation state (`StrongholdPieces` statics, the `StartPiece` fields and the builder).
struct Gen {
    pieces: Vec<ShPiece>,
    pending: Vec<usize>,
    current: Vec<Weight>,
    imposed: Option<Kind>,
    total_weight: i32,
    previous: Option<Kind>,
    portal_room: bool,
}

impl Gen {
    fn new() -> Gen {
        Gen {
            pieces: Vec::new(),
            pending: Vec::new(),
            current: WEIGHTS
                .iter()
                .map(|&(kind, weight, max)| Weight {
                    kind,
                    weight,
                    max,
                    count: 0,
                })
                .collect(),
            imposed: None,
            total_weight: 0,
            previous: None,
            portal_room: false,
        }
    }

    fn collides(&self, bb: &BoundingBox) -> Option<usize> {
        self.pieces.iter().position(|p| p.frame.bb.intersects(bb))
    }

    fn free(&self, bb: &BoundingBox) -> bool {
        is_ok_box(bb) && self.collides(bb).is_none()
    }

    fn update_piece_weight(&mut self) -> bool {
        let mut any = false;
        self.total_weight = 0;
        for p in &self.current {
            if p.max > 0 && p.count < p.max {
                any = true;
            }
            self.total_weight += p.weight;
        }
        any
    }

    /// `findAndCreatePieceFactory` (the `createPiece` of each class).
    #[allow(clippy::too_many_arguments)]
    fn create(
        &self,
        kind: Kind,
        r: &mut dyn RandomSource,
        x: i32,
        y: i32,
        z: i32,
        dir: Dir,
        depth: i32,
    ) -> Option<ShPiece> {
        let simple = |bb: BoundingBox,
                      r: &mut dyn RandomSource,
                      shape: fn(&mut dyn RandomSource) -> Shape|
         -> Option<ShPiece> {
            if !self.free(&bb) {
                return None;
            }
            let door = Door::random(r);
            let shape = shape(r);
            Some(ShPiece::new(bb, dir, depth, door, shape))
        };
        match kind {
            Kind::Straight => simple(orient_box(x, y, z, -1, -1, 0, 5, 5, 7, dir), r, |r| {
                let left = r.next_int_bound(2) == 0;
                let right = r.next_int_bound(2) == 0;
                Shape::Straight { left, right }
            }),
            Kind::PrisonHall => simple(orient_box(x, y, z, -1, -1, 0, 9, 5, 11, dir), r, |_| {
                Shape::PrisonHall
            }),
            Kind::LeftTurn => simple(orient_box(x, y, z, -1, -1, 0, 5, 5, 5, dir), r, |_| {
                Shape::LeftTurn
            }),
            Kind::RightTurn => simple(orient_box(x, y, z, -1, -1, 0, 5, 5, 5, dir), r, |_| {
                Shape::RightTurn
            }),
            Kind::RoomCrossing => simple(orient_box(x, y, z, -4, -1, 0, 11, 7, 11, dir), r, |r| {
                Shape::RoomCrossing {
                    ty: r.next_int_bound(5),
                }
            }),
            Kind::StraightStairsDown => {
                simple(orient_box(x, y, z, -1, -7, 0, 5, 11, 8, dir), r, |_| {
                    Shape::StraightStairsDown
                })
            }
            Kind::StairsDown => simple(orient_box(x, y, z, -1, -7, 0, 5, 11, 5, dir), r, |_| {
                Shape::StairsDown { source: false }
            }),
            Kind::FiveCrossing => simple(orient_box(x, y, z, -4, -3, 0, 10, 9, 11, dir), r, |r| {
                let left_low = r.next_boolean();
                let left_high = r.next_boolean();
                let right_low = r.next_boolean();
                let right_high = r.next_int_bound(3) > 0;
                Shape::FiveCrossing {
                    left_low,
                    left_high,
                    right_low,
                    right_high,
                }
            }),
            Kind::ChestCorridor => simple(orient_box(x, y, z, -1, -1, 0, 5, 5, 7, dir), r, |_| {
                Shape::ChestCorridor
            }),
            Kind::Library => {
                let mut bb = orient_box(x, y, z, -4, -1, 0, 14, 11, 15, dir);
                if !self.free(&bb) {
                    bb = orient_box(x, y, z, -4, -1, 0, 14, 6, 15, dir);
                    if !self.free(&bb) {
                        return None;
                    }
                }
                let door = Door::random(r);
                Some(ShPiece::new(
                    bb,
                    dir,
                    depth,
                    door,
                    Shape::Library {
                        tall: bb.y_span() > 6,
                    },
                ))
            }
            Kind::PortalRoom => {
                let bb = orient_box(x, y, z, -4, -1, 0, 11, 8, 16, dir);
                self.free(&bb)
                    .then(|| ShPiece::new(bb, dir, depth, Door::Opening, Shape::PortalRoom))
            }
        }
    }

    /// `FillerCorridor.findPieceBox`.
    fn filler_box(&self, x: i32, y: i32, z: i32, dir: Dir) -> Option<BoundingBox> {
        let bb = orient_box(x, y, z, -1, -1, 0, 5, 5, 4, dir);
        let hit = self.pieces[self.collides(&bb)?].frame.bb;
        if hit.min_y == bb.min_y {
            for d in (1..=2).rev() {
                let b = orient_box(x, y, z, -1, -1, 0, 5, 5, d, dir);
                if !hit.intersects(&b) {
                    return Some(orient_box(x, y, z, -1, -1, 0, 5, 5, d + 1, dir));
                }
            }
        }
        None
    }

    /// `generatePieceFromSmallDoor`.
    #[allow(clippy::too_many_arguments)]
    fn piece_from_small_door(
        &mut self,
        r: &mut dyn RandomSource,
        x: i32,
        y: i32,
        z: i32,
        dir: Dir,
        depth: i32,
    ) -> Option<ShPiece> {
        if !self.update_piece_weight() {
            return None;
        }
        if let Some(kind) = self.imposed.take()
            && let Some(p) = self.create(kind, r, x, y, z, dir, depth)
        {
            return Some(p);
        }
        for _ in 0..5 {
            let mut sel = r.next_int_bound(self.total_weight);
            for i in 0..self.current.len() {
                sel -= self.current[i].weight;
                if sel < 0 {
                    let w = &self.current[i];
                    if !w.do_place(depth) || Some(w.kind) == self.previous {
                        break;
                    }
                    let kind = w.kind;
                    if let Some(p) = self.create(kind, r, x, y, z, dir, depth) {
                        self.current[i].count += 1;
                        self.previous = Some(kind);
                        if !self.current[i].is_valid() {
                            self.current.remove(i);
                        }
                        return Some(p);
                    }
                }
            }
        }
        let bb = self.filler_box(x, y, z, dir)?;
        if bb.min_y > 1 {
            let steps = if dir.is_z_axis() {
                bb.z_span()
            } else {
                bb.x_span()
            };
            Some(ShPiece::new(
                bb,
                dir,
                depth,
                Door::Opening,
                Shape::Filler { steps },
            ))
        } else {
            None
        }
    }

    /// `generateAndAddPiece`.
    #[allow(clippy::too_many_arguments)]
    fn add(&mut self, r: &mut dyn RandomSource, x: i32, y: i32, z: i32, dir: Dir, depth: i32) {
        if depth > 50 {
            return;
        }
        let start = self.pieces[0].frame.bb;
        if (x - start.min_x).abs() <= 112
            && (z - start.min_z).abs() <= 112
            && let Some(p) = self.piece_from_small_door(r, x, y, z, dir, depth + 1)
        {
            self.pieces.push(p);
            self.pending.push(self.pieces.len() - 1);
        }
    }

    fn forward(&mut self, r: &mut dyn RandomSource, i: usize, x_off: i32, y_off: i32) {
        let f = &self.pieces[i].frame;
        let (bb, d) = (f.bb, f.gen_depth);
        match f.orientation {
            Some(Dir::North) => self.add(
                r,
                bb.min_x + x_off,
                bb.min_y + y_off,
                bb.min_z - 1,
                Dir::North,
                d,
            ),
            Some(Dir::South) => self.add(
                r,
                bb.min_x + x_off,
                bb.min_y + y_off,
                bb.max_z + 1,
                Dir::South,
                d,
            ),
            Some(Dir::West) => self.add(
                r,
                bb.min_x - 1,
                bb.min_y + y_off,
                bb.min_z + x_off,
                Dir::West,
                d,
            ),
            Some(Dir::East) => self.add(
                r,
                bb.max_x + 1,
                bb.min_y + y_off,
                bb.min_z + x_off,
                Dir::East,
                d,
            ),
            None => {}
        }
    }

    fn left(&mut self, r: &mut dyn RandomSource, i: usize, y_off: i32, z_off: i32) {
        let f = &self.pieces[i].frame;
        let (bb, d) = (f.bb, f.gen_depth);
        match f.orientation {
            Some(Dir::North | Dir::South) => self.add(
                r,
                bb.min_x - 1,
                bb.min_y + y_off,
                bb.min_z + z_off,
                Dir::West,
                d,
            ),
            Some(Dir::West | Dir::East) => self.add(
                r,
                bb.min_x + z_off,
                bb.min_y + y_off,
                bb.min_z - 1,
                Dir::North,
                d,
            ),
            None => {}
        }
    }

    fn right(&mut self, r: &mut dyn RandomSource, i: usize, y_off: i32, z_off: i32) {
        let f = &self.pieces[i].frame;
        let (bb, d) = (f.bb, f.gen_depth);
        match f.orientation {
            Some(Dir::North | Dir::South) => self.add(
                r,
                bb.max_x + 1,
                bb.min_y + y_off,
                bb.min_z + z_off,
                Dir::East,
                d,
            ),
            Some(Dir::West | Dir::East) => self.add(
                r,
                bb.min_x + z_off,
                bb.min_y + y_off,
                bb.max_z + 1,
                Dir::South,
                d,
            ),
            None => {}
        }
    }

    /// `addChildren` of piece `i`.
    fn add_children(&mut self, r: &mut dyn RandomSource, i: usize) {
        let o = self.pieces[i].frame.orientation;
        let north_or_east = matches!(o, Some(Dir::North | Dir::East));
        match self.pieces[i].shape.clone() {
            Shape::ChestCorridor | Shape::PrisonHall | Shape::StraightStairsDown => {
                self.forward(r, i, 1, 1)
            }
            Shape::Filler { .. } => {}
            Shape::FiveCrossing {
                left_low,
                left_high,
                right_low,
                right_high,
            } => {
                let (mut a, mut b) = (3, 5);
                if matches!(o, Some(Dir::West | Dir::North)) {
                    a = 8 - a;
                    b = 8 - b;
                }
                self.forward(r, i, 5, 1);
                if left_low {
                    self.left(r, i, a, 1);
                }
                if left_high {
                    self.left(r, i, b, 7);
                }
                if right_low {
                    self.right(r, i, a, 1);
                }
                if right_high {
                    self.right(r, i, b, 7);
                }
            }
            Shape::LeftTurn => {
                if north_or_east {
                    self.left(r, i, 1, 1)
                } else {
                    self.right(r, i, 1, 1)
                }
            }
            Shape::RightTurn => {
                if north_or_east {
                    self.right(r, i, 1, 1)
                } else {
                    self.left(r, i, 1, 1)
                }
            }
            Shape::Library { .. } => {}
            Shape::PortalRoom => self.portal_room = true,
            Shape::RoomCrossing { .. } => {
                self.forward(r, i, 4, 1);
                self.left(r, i, 1, 4);
                self.right(r, i, 1, 4);
            }
            Shape::StairsDown { source } => {
                if source {
                    self.imposed = Some(Kind::FiveCrossing);
                }
                self.forward(r, i, 1, 1);
            }
            Shape::Straight { left, right } => {
                self.forward(r, i, 1, 1);
                if left {
                    self.left(r, i, 1, 2);
                }
                if right {
                    self.right(r, i, 1, 2);
                }
            }
        }
    }
}

/// `StrongholdStructure.generatePieces` (pieces are only generated when the stub passes the biome
/// check; the stub is the chunk origin at y 0).
pub fn pieces(
    g: &VanillaGenerator,
    _def: &StructureDef,
    _stub: Pos,
    cx: i32,
    cz: i32,
    random: &mut WorldgenRandom,
) -> Option<Vec<Piece>> {
    let s = &g.compiled.settings;
    let pieces = layout(g.compiled.state.seed, s.sea_level, s.min_y, cx, cz, random);
    Some(
        pieces
            .into_iter()
            .map(|p| into_piece(p.type_id(), Box::new(p)))
            .collect(),
    )
}

/// The piece layout, retried with the large feature seed `seed + tries` until a portal room
/// exists, then moved below sea level (`moveBelowSeaLevel(seaLevel, minY, random, 10)`).
fn layout(
    seed: i64,
    sea_level: i32,
    min_y: i32,
    cx: i32,
    cz: i32,
    random: &mut WorldgenRandom,
) -> Vec<ShPiece> {
    let mut tries: i64 = 0;
    loop {
        random.set_large_feature_seed(seed.wrapping_add(tries), cx, cz);
        tries += 1;
        let mut state = Gen::new();
        let dir = Dir::random(random);
        let bb = Frame::make_bb(cx * 16 + 2, 64, cz * 16 + 2, dir, 5, 11, 5);
        let start = Shape::StairsDown { source: true };
        state
            .pieces
            .push(ShPiece::new(bb, dir, 0, Door::Opening, start));
        state.add_children(random, 0);
        while !state.pending.is_empty() {
            let pos = random.next_int_bound(state.pending.len() as i32) as usize;
            let i = state.pending.remove(pos);
            state.add_children(random, i);
        }
        let total = state
            .pieces
            .iter()
            .skip(1)
            .fold(state.pieces[0].frame.bb, |a, p| a.encapsulate(&p.frame.bb));
        let max_y = sea_level - 10;
        let mut y1 = total.y_span() + min_y + 1;
        if y1 < max_y {
            y1 += random.next_int_bound(max_y - y1);
        }
        let dy = y1 - total.max_y;
        for p in &mut state.pieces {
            p.frame.bb = p.frame.bb.moved(0, dy, 0);
        }
        if state.portal_room {
            return state.pieces;
        }
    }
}

// ------------------------------------------------------------------ post processing

struct Blocks {
    air: u16,
    stone_bricks: u16,
    cracked: u16,
    mossy: u16,
    infested: u16,
    slab: u16,
    smooth_slab: u16,
    smooth_double: u16,
    planks: u16,
    bookshelf: u16,
    cobweb: u16,
    cobblestone: u16,
    lava: u16,
}

fn blocks() -> &'static Blocks {
    static B: OnceLock<Blocks> = OnceLock::new();
    B.get_or_init(|| Blocks {
        air: st("minecraft:cave_air"),
        stone_bricks: st("minecraft:stone_bricks"),
        cracked: st("minecraft:cracked_stone_bricks"),
        mossy: st("minecraft:mossy_stone_bricks"),
        infested: st("minecraft:infested_stone_bricks"),
        slab: st("minecraft:stone_brick_slab"),
        smooth_slab: st("minecraft:smooth_stone_slab"),
        smooth_double: st("minecraft:smooth_stone_slab[type=double]"),
        planks: st("minecraft:oak_planks"),
        bookshelf: st("minecraft:bookshelf"),
        cobweb: st("minecraft:cobweb"),
        cobblestone: st("minecraft:cobblestone"),
        lava: st("minecraft:lava"),
    })
}

/// `SmoothStoneSelector`.
fn smooth_stone(r: &mut dyn RandomSource, _x: i32, _y: i32, _z: i32, edge: bool) -> u16 {
    let b = blocks();
    if edge {
        let s = r.next_float();
        if s < 0.2 {
            b.cracked
        } else if s < 0.5 {
            b.mossy
        } else if s < 0.55 {
            b.infested
        } else {
            b.stone_bricks
        }
    } else {
        b.air
    }
}

#[allow(clippy::too_many_arguments)]
fn sel_box(
    w: &mut Writer,
    r: &mut dyn RandomSource,
    x0: i32,
    y0: i32,
    z0: i32,
    x1: i32,
    y1: i32,
    z1: i32,
    skip_air: bool,
) {
    w.generate_box_selector(x0, y0, z0, x1, y1, z1, skip_air, r, &mut smooth_stone);
}

#[allow(clippy::too_many_arguments)]
fn fill(w: &mut Writer, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, s: u16) {
    w.generate_box(x0, y0, z0, x1, y1, z1, s, s, false);
}

/// `generateSmallDoor`.
fn small_door(w: &mut Writer, door: Door, x: i32, y: i32, z: i32) {
    let b = blocks();
    match door {
        Door::Opening => fill(w, x, y, z, x + 2, y + 2, z, b.air),
        Door::Wood | Door::Iron => {
            let s = b.stone_bricks;
            w.place_block(s, x, y, z);
            w.place_block(s, x, y + 1, z);
            w.place_block(s, x, y + 2, z);
            w.place_block(s, x + 1, y + 2, z);
            w.place_block(s, x + 2, y + 2, z);
            w.place_block(s, x + 2, y + 1, z);
            w.place_block(s, x + 2, y, z);
            let name = if door == Door::Wood {
                "minecraft:oak_door"
            } else {
                "minecraft:iron_door"
            };
            w.place_block(st(name), x + 1, y, z);
            w.place_block(st(&format!("{name}[half=upper]")), x + 1, y + 1, z);
            if door == Door::Iron {
                w.place_block(
                    st("minecraft:stone_button[facing=north]"),
                    x + 2,
                    y + 1,
                    z + 1,
                );
                w.place_block(
                    st("minecraft:stone_button[facing=south]"),
                    x + 2,
                    y + 1,
                    z - 1,
                );
            }
        }
        Door::Grates => {
            let west = st("minecraft:iron_bars[west=true]");
            let east = st("minecraft:iron_bars[east=true]");
            let both = st("minecraft:iron_bars[east=true,west=true]");
            w.place_block(b.air, x + 1, y, z);
            w.place_block(b.air, x + 1, y + 1, z);
            w.place_block(west, x, y, z);
            w.place_block(west, x, y + 1, z);
            w.place_block(both, x, y + 2, z);
            w.place_block(both, x + 1, y + 2, z);
            w.place_block(both, x + 2, y + 2, z);
            w.place_block(east, x + 2, y + 1, z);
            w.place_block(east, x + 2, y, z);
        }
    }
}

pub(super) const CORRIDOR_CHEST: Pos = (3, 2, 3);
pub(super) const CORRIDOR_LOOT: &str = "minecraft:chests/stronghold_corridor";
pub(super) const SILVERFISH_SPAWNER: Pos = (5, 3, 6);

impl LegacyPiece for ShPiece {
    fn clone_box(&self) -> Box<dyn LegacyPiece> {
        Box::new(self.clone())
    }

    fn frame(&self) -> &Frame {
        &self.frame
    }

    fn frame_mut(&mut self) -> &mut Frame {
        &mut self.frame
    }

    fn save_placed(&self, tag: &mut Compound, writable: &BoundingBox) {
        self.save(tag);
        let (key, target) = match self.shape {
            Shape::ChestCorridor => ("Chest", CORRIDOR_CHEST),
            Shape::PortalRoom => ("Mob", SILVERFISH_SPAWNER),
            _ => return,
        };
        // Both flags represent completed attempts, not whether the block survives later edits.
        if self.frame.target_in(writable, target).is_some() {
            tag.insert(key, Tag::bool(true));
        }
    }

    fn save(&self, tag: &mut Compound) {
        tag.insert("EntryDoor", Tag::string(self.door.name()));
        match self.shape {
            Shape::ChestCorridor => {
                tag.insert("Chest", Tag::bool(false));
            }
            Shape::Filler { steps } => {
                tag.insert("Steps", steps);
            }
            Shape::FiveCrossing {
                left_low,
                left_high,
                right_low,
                right_high,
            } => {
                tag.insert("leftLow", Tag::bool(left_low));
                tag.insert("leftHigh", Tag::bool(left_high));
                tag.insert("rightLow", Tag::bool(right_low));
                tag.insert("rightHigh", Tag::bool(right_high));
            }
            Shape::Library { tall } => {
                tag.insert("Tall", Tag::bool(tall));
            }
            Shape::PortalRoom => {
                tag.insert("Mob", Tag::bool(false));
            }
            Shape::RoomCrossing { ty } => {
                tag.insert("Type", ty);
            }
            Shape::StairsDown { source } => {
                tag.insert("Source", Tag::bool(source));
            }
            Shape::Straight { left, right } => {
                tag.insert("Left", Tag::bool(left));
                tag.insert("Right", Tag::bool(right));
            }
            Shape::LeftTurn | Shape::RightTurn | Shape::PrisonHall | Shape::StraightStairsDown => {}
        }
    }

    fn post_process(&self, w: &mut Writer, r: &mut dyn RandomSource, _reference: Pos) {
        let b = blocks();
        let air = b.air;
        let north_or_east = matches!(self.frame.orientation, Some(Dir::North | Dir::East));
        match self.shape {
            Shape::ChestCorridor => {
                sel_box(w, r, 0, 0, 0, 4, 4, 6, true);
                small_door(w, self.door, 1, 1, 0);
                small_door(w, Door::Opening, 1, 1, 6);
                fill(w, 3, 1, 2, 3, 1, 4, b.stone_bricks);
                w.place_block(b.slab, 3, 1, 1);
                w.place_block(b.slab, 3, 1, 5);
                w.place_block(b.slab, 3, 2, 2);
                w.place_block(b.slab, 3, 2, 4);
                for z in 2..=4 {
                    w.place_block(b.slab, 2, 1, z);
                }
                if w.frame.target_in(&w.chunk, CORRIDOR_CHEST).is_some() {
                    let (x, y, z) = CORRIDOR_CHEST;
                    w.create_chest(r, x, y, z, CORRIDOR_LOOT);
                }
            }
            Shape::Filler { steps } => {
                for i in 0..steps {
                    for x in 0..=4 {
                        w.place_block(b.stone_bricks, x, 0, i);
                    }
                    for y in 1..=3 {
                        w.place_block(b.stone_bricks, 0, y, i);
                        w.place_block(air, 1, y, i);
                        w.place_block(air, 2, y, i);
                        w.place_block(air, 3, y, i);
                        w.place_block(b.stone_bricks, 4, y, i);
                    }
                    for x in 0..=4 {
                        w.place_block(b.stone_bricks, x, 4, i);
                    }
                }
            }
            Shape::FiveCrossing {
                left_low,
                left_high,
                right_low,
                right_high,
            } => {
                sel_box(w, r, 0, 0, 0, 9, 8, 10, true);
                small_door(w, self.door, 4, 3, 0);
                if left_low {
                    fill(w, 0, 3, 1, 0, 5, 3, air);
                }
                if right_low {
                    fill(w, 9, 3, 1, 9, 5, 3, air);
                }
                if left_high {
                    fill(w, 0, 5, 7, 0, 7, 9, air);
                }
                if right_high {
                    fill(w, 9, 5, 7, 9, 7, 9, air);
                }
                fill(w, 5, 1, 10, 7, 3, 10, air);
                sel_box(w, r, 1, 2, 1, 8, 2, 6, false);
                sel_box(w, r, 4, 1, 5, 4, 4, 9, false);
                sel_box(w, r, 8, 1, 5, 8, 4, 9, false);
                sel_box(w, r, 1, 4, 7, 3, 4, 9, false);
                sel_box(w, r, 1, 3, 5, 3, 3, 6, false);
                fill(w, 1, 3, 4, 3, 3, 4, b.smooth_slab);
                fill(w, 1, 4, 6, 3, 4, 6, b.smooth_slab);
                sel_box(w, r, 5, 1, 7, 7, 1, 8, false);
                fill(w, 5, 1, 9, 7, 1, 9, b.smooth_slab);
                fill(w, 5, 2, 7, 7, 2, 7, b.smooth_slab);
                fill(w, 4, 5, 7, 4, 5, 9, b.smooth_slab);
                fill(w, 8, 5, 7, 8, 5, 9, b.smooth_slab);
                fill(w, 5, 5, 7, 7, 5, 9, b.smooth_double);
                w.place_block(st("minecraft:wall_torch[facing=south]"), 6, 5, 6);
            }
            Shape::LeftTurn | Shape::RightTurn => {
                sel_box(w, r, 0, 0, 0, 4, 4, 4, true);
                small_door(w, self.door, 1, 1, 0);
                let left = matches!(self.shape, Shape::LeftTurn) == north_or_east;
                if left {
                    fill(w, 0, 1, 1, 0, 3, 3, air);
                } else {
                    fill(w, 4, 1, 1, 4, 3, 3, air);
                }
            }
            Shape::Library { tall } => self.library(w, r, tall),
            Shape::PortalRoom => self.portal_room(w, r),
            Shape::PrisonHall => {
                sel_box(w, r, 0, 0, 0, 8, 4, 10, true);
                small_door(w, self.door, 1, 1, 0);
                fill(w, 1, 1, 10, 3, 3, 10, air);
                sel_box(w, r, 4, 1, 1, 4, 3, 1, false);
                sel_box(w, r, 4, 1, 3, 4, 3, 3, false);
                sel_box(w, r, 4, 1, 7, 4, 3, 7, false);
                sel_box(w, r, 4, 1, 9, 4, 3, 9, false);
                let ns = st("minecraft:iron_bars[north=true,south=true]");
                let nse = st("minecraft:iron_bars[north=true,south=true,east=true]");
                let we = st("minecraft:iron_bars[west=true,east=true]");
                for y in 1..=3 {
                    w.place_block(ns, 4, y, 4);
                    w.place_block(nse, 4, y, 5);
                    w.place_block(ns, 4, y, 6);
                    w.place_block(we, 5, y, 5);
                    w.place_block(we, 6, y, 5);
                    w.place_block(we, 7, y, 5);
                }
                w.place_block(ns, 4, 3, 2);
                w.place_block(ns, 4, 3, 8);
                let bottom = st("minecraft:iron_door[facing=west]");
                let top = st("minecraft:iron_door[facing=west,half=upper]");
                w.place_block(bottom, 4, 1, 2);
                w.place_block(top, 4, 2, 2);
                w.place_block(bottom, 4, 1, 8);
                w.place_block(top, 4, 2, 8);
            }
            Shape::RoomCrossing { ty } => self.room_crossing(w, r, ty),
            Shape::StairsDown { .. } => {
                sel_box(w, r, 0, 0, 0, 4, 10, 4, true);
                small_door(w, self.door, 1, 7, 0);
                small_door(w, Door::Opening, 1, 1, 4);
                let (sb, sl) = (b.stone_bricks, b.smooth_slab);
                w.place_block(sb, 2, 6, 1);
                w.place_block(sb, 1, 5, 1);
                w.place_block(sl, 1, 6, 1);
                w.place_block(sb, 1, 5, 2);
                w.place_block(sb, 1, 4, 3);
                w.place_block(sl, 1, 5, 3);
                w.place_block(sb, 2, 4, 3);
                w.place_block(sb, 3, 3, 3);
                w.place_block(sl, 3, 4, 3);
                w.place_block(sb, 3, 3, 2);
                w.place_block(sb, 3, 2, 1);
                w.place_block(sl, 3, 3, 1);
                w.place_block(sb, 2, 2, 1);
                w.place_block(sb, 1, 1, 1);
                w.place_block(sl, 1, 2, 1);
                w.place_block(sb, 1, 1, 2);
                w.place_block(sl, 1, 1, 3);
            }
            Shape::Straight { left, right } => {
                sel_box(w, r, 0, 0, 0, 4, 4, 6, true);
                small_door(w, self.door, 1, 1, 0);
                small_door(w, Door::Opening, 1, 1, 6);
                let east = st("minecraft:wall_torch[facing=east]");
                let west = st("minecraft:wall_torch[facing=west]");
                w.maybe_generate_block(r, 0.1, 1, 2, 1, east);
                w.maybe_generate_block(r, 0.1, 3, 2, 1, west);
                w.maybe_generate_block(r, 0.1, 1, 2, 5, east);
                w.maybe_generate_block(r, 0.1, 3, 2, 5, west);
                if left {
                    fill(w, 0, 1, 2, 0, 3, 4, air);
                }
                if right {
                    fill(w, 4, 1, 2, 4, 3, 4, air);
                }
            }
            Shape::StraightStairsDown => {
                sel_box(w, r, 0, 0, 0, 4, 10, 7, true);
                small_door(w, self.door, 1, 7, 0);
                small_door(w, Door::Opening, 1, 1, 7);
                let stairs = st("minecraft:cobblestone_stairs[facing=south]");
                for i in 0..6 {
                    w.place_block(stairs, 1, 6 - i, 1 + i);
                    w.place_block(stairs, 2, 6 - i, 1 + i);
                    w.place_block(stairs, 3, 6 - i, 1 + i);
                    if i < 5 {
                        w.place_block(b.stone_bricks, 1, 5 - i, 1 + i);
                        w.place_block(b.stone_bricks, 2, 5 - i, 1 + i);
                        w.place_block(b.stone_bricks, 3, 5 - i, 1 + i);
                    }
                }
            }
        }
    }
}

impl ShPiece {
    fn library(&self, w: &mut Writer, r: &mut dyn RandomSource, tall: bool) {
        let b = blocks();
        let height = if tall { 11 } else { 6 };
        sel_box(w, r, 0, 0, 0, 13, height - 1, 14, true);
        small_door(w, self.door, 4, 1, 0);
        w.generate_maybe_box(
            r, 0.07, 2, 1, 1, 11, 4, 13, b.cobweb, b.cobweb, false, false,
        );
        let torch_e = st("minecraft:wall_torch[facing=east]");
        let torch_w = st("minecraft:wall_torch[facing=west]");
        for d in 1..=13 {
            let s = if (d - 1) % 4 == 0 {
                b.planks
            } else {
                b.bookshelf
            };
            fill(w, 1, 1, d, 1, 4, d, s);
            fill(w, 12, 1, d, 12, 4, d, s);
            if s == b.planks {
                w.place_block(torch_e, 2, 3, d);
                w.place_block(torch_w, 11, 3, d);
            }
            if tall {
                fill(w, 1, 6, d, 1, 9, d, s);
                fill(w, 12, 6, d, 12, 9, d, s);
            }
        }
        let mut d = 3;
        while d < 12 {
            fill(w, 3, 1, d, 4, 3, d, b.bookshelf);
            fill(w, 6, 1, d, 7, 3, d, b.bookshelf);
            fill(w, 9, 1, d, 10, 3, d, b.bookshelf);
            d += 2;
        }
        if tall {
            fill(w, 1, 5, 1, 3, 5, 13, b.planks);
            fill(w, 10, 5, 1, 12, 5, 13, b.planks);
            fill(w, 4, 5, 1, 9, 5, 2, b.planks);
            fill(w, 4, 5, 12, 9, 5, 13, b.planks);
            w.place_block(b.planks, 9, 5, 11);
            w.place_block(b.planks, 8, 5, 11);
            w.place_block(b.planks, 9, 5, 10);
            let fence = |p: &str| st(&format!("minecraft:oak_fence[{p}]"));
            let we = fence("west=true,east=true");
            let ns = fence("north=true,south=true");
            fill(w, 3, 6, 3, 3, 6, 11, ns);
            fill(w, 10, 6, 3, 10, 6, 9, ns);
            fill(w, 4, 6, 2, 9, 6, 2, we);
            fill(w, 4, 6, 12, 7, 6, 12, we);
            w.place_block(fence("north=true,east=true"), 3, 6, 2);
            w.place_block(fence("south=true,east=true"), 3, 6, 12);
            w.place_block(fence("north=true,west=true"), 10, 6, 2);
            for i in 0..=2 {
                w.place_block(fence("south=true,west=true"), 8 + i, 6, 12 - i);
                if i != 2 {
                    w.place_block(fence("north=true,east=true"), 8 + i, 6, 11 - i);
                }
            }
            let ladder = st("minecraft:ladder[facing=south]");
            for y in 1..=7 {
                w.place_block(ladder, 10, y, 13);
            }
            let e = fence("east=true");
            let wf = fence("west=true");
            w.place_block(e, 6, 9, 7);
            w.place_block(wf, 7, 9, 7);
            w.place_block(e, 6, 8, 7);
            w.place_block(wf, 7, 8, 7);
            let nswe = fence("north=true,south=true,west=true,east=true");
            w.place_block(nswe, 6, 7, 7);
            w.place_block(nswe, 7, 7, 7);
            w.place_block(e, 5, 7, 7);
            w.place_block(wf, 8, 7, 7);
            w.place_block(fence("east=true,north=true"), 6, 7, 6);
            w.place_block(fence("east=true,south=true"), 6, 7, 8);
            w.place_block(fence("west=true,north=true"), 7, 7, 6);
            w.place_block(fence("west=true,south=true"), 7, 7, 8);
            let torch = st("minecraft:torch");
            w.place_block(torch, 5, 8, 7);
            w.place_block(torch, 8, 8, 7);
            w.place_block(torch, 6, 8, 6);
            w.place_block(torch, 6, 8, 8);
            w.place_block(torch, 7, 8, 6);
            w.place_block(torch, 7, 8, 8);
        }
        w.create_chest(r, 3, 3, 5, "minecraft:chests/stronghold_library");
        if tall {
            w.place_block(b.air, 12, 9, 1);
            w.create_chest(r, 12, 8, 1, "minecraft:chests/stronghold_library");
        }
    }

    fn portal_room(&self, w: &mut Writer, r: &mut dyn RandomSource) {
        let b = blocks();
        sel_box(w, r, 0, 0, 0, 10, 7, 15, false);
        small_door(w, Door::Grates, 4, 1, 0);
        sel_box(w, r, 1, 6, 1, 1, 6, 14, false);
        sel_box(w, r, 9, 6, 1, 9, 6, 14, false);
        sel_box(w, r, 2, 6, 1, 8, 6, 2, false);
        sel_box(w, r, 2, 6, 14, 8, 6, 14, false);
        sel_box(w, r, 1, 1, 1, 2, 1, 4, false);
        sel_box(w, r, 8, 1, 1, 9, 1, 4, false);
        fill(w, 1, 1, 1, 1, 1, 3, b.lava);
        fill(w, 9, 1, 1, 9, 1, 3, b.lava);
        sel_box(w, r, 3, 1, 8, 7, 1, 12, false);
        fill(w, 4, 1, 9, 6, 1, 11, b.lava);
        let ns = st("minecraft:iron_bars[north=true,south=true]");
        let we = st("minecraft:iron_bars[west=true,east=true]");
        let mut z = 3;
        while z < 14 {
            fill(w, 0, 3, z, 0, 4, z, ns);
            fill(w, 10, 3, z, 10, 4, z, ns);
            z += 2;
        }
        let mut x = 2;
        while x < 9 {
            fill(w, x, 3, 15, x, 4, 15, we);
            x += 2;
        }
        let stairs = st("minecraft:stone_brick_stairs[facing=north]");
        sel_box(w, r, 4, 1, 5, 6, 1, 7, false);
        sel_box(w, r, 4, 2, 6, 6, 2, 7, false);
        sel_box(w, r, 4, 3, 7, 6, 3, 7, false);
        for x in 4..=6 {
            w.place_block(stairs, x, 1, 4);
            w.place_block(stairs, x, 2, 5);
            w.place_block(stairs, x, 3, 6);
        }
        let mut eyes = [false; 12];
        let mut all = true;
        for e in &mut eyes {
            *e = r.next_float() > 0.9;
            all &= *e;
        }
        let frame = |facing: &str, eye: bool| {
            st(&format!(
                "minecraft:end_portal_frame[facing={facing},eye={eye}]"
            ))
        };
        const SPOTS: [(&str, i32, i32); 12] = [
            ("north", 4, 8),
            ("north", 5, 8),
            ("north", 6, 8),
            ("south", 4, 12),
            ("south", 5, 12),
            ("south", 6, 12),
            ("east", 3, 9),
            ("east", 3, 10),
            ("east", 3, 11),
            ("west", 7, 9),
            ("west", 7, 10),
            ("west", 7, 11),
        ];
        for (i, &(facing, x, z)) in SPOTS.iter().enumerate() {
            w.place_block(frame(facing, eyes[i]), x, 3, z);
        }
        if all {
            let portal = st("minecraft:end_portal");
            for z in 9..=11 {
                for x in 4..=6 {
                    w.place_block(portal, x, 3, z);
                }
            }
        }
        if let Some(p) = w.frame.target_in(&w.chunk, SILVERFISH_SPAWNER) {
            w.region.set(p.0, p.1, p.2, st("minecraft:spawner"));
            w.set_spawner(p, "minecraft:silverfish");
        }
    }

    fn room_crossing(&self, w: &mut Writer, r: &mut dyn RandomSource, ty: i32) {
        let b = blocks();
        let air = b.air;
        sel_box(w, r, 0, 0, 0, 10, 6, 10, true);
        small_door(w, self.door, 4, 1, 0);
        fill(w, 4, 1, 10, 6, 3, 10, air);
        fill(w, 0, 1, 4, 0, 3, 6, air);
        fill(w, 10, 1, 4, 10, 3, 6, air);
        let sb = b.stone_bricks;
        match ty {
            0 => {
                w.place_block(sb, 5, 1, 5);
                w.place_block(sb, 5, 2, 5);
                w.place_block(sb, 5, 3, 5);
                w.place_block(st("minecraft:wall_torch[facing=west]"), 4, 3, 5);
                w.place_block(st("minecraft:wall_torch[facing=east]"), 6, 3, 5);
                w.place_block(st("minecraft:wall_torch[facing=south]"), 5, 3, 4);
                w.place_block(st("minecraft:wall_torch[facing=north]"), 5, 3, 6);
                for (x, z) in [
                    (4, 4),
                    (4, 5),
                    (4, 6),
                    (6, 4),
                    (6, 5),
                    (6, 6),
                    (5, 4),
                    (5, 6),
                ] {
                    w.place_block(b.smooth_slab, x, 1, z);
                }
            }
            1 => {
                for i in 0..5 {
                    w.place_block(sb, 3, 1, 3 + i);
                    w.place_block(sb, 7, 1, 3 + i);
                    w.place_block(sb, 3 + i, 1, 3);
                    w.place_block(sb, 3 + i, 1, 7);
                }
                w.place_block(sb, 5, 1, 5);
                w.place_block(sb, 5, 2, 5);
                w.place_block(sb, 5, 3, 5);
                w.place_block(st("minecraft:water"), 5, 4, 5);
            }
            2 => {
                let c = b.cobblestone;
                for z in 1..=9 {
                    w.place_block(c, 1, 3, z);
                    w.place_block(c, 9, 3, z);
                }
                for x in 1..=9 {
                    w.place_block(c, x, 3, 1);
                    w.place_block(c, x, 3, 9);
                }
                for (x, y, z) in [
                    (5, 1, 4),
                    (5, 1, 6),
                    (5, 3, 4),
                    (5, 3, 6),
                    (4, 1, 5),
                    (6, 1, 5),
                    (4, 3, 5),
                    (6, 3, 5),
                ] {
                    w.place_block(c, x, y, z);
                }
                for y in 1..=3 {
                    w.place_block(c, 4, y, 4);
                    w.place_block(c, 6, y, 4);
                    w.place_block(c, 4, y, 6);
                    w.place_block(c, 6, y, 6);
                }
                w.place_block(st("minecraft:wall_torch"), 5, 3, 5);
                for z in 2..=8 {
                    w.place_block(b.planks, 2, 3, z);
                    w.place_block(b.planks, 3, 3, z);
                    if z <= 3 || z >= 7 {
                        w.place_block(b.planks, 4, 3, z);
                        w.place_block(b.planks, 5, 3, z);
                        w.place_block(b.planks, 6, 3, z);
                    }
                    w.place_block(b.planks, 7, 3, z);
                    w.place_block(b.planks, 8, 3, z);
                }
                let ladder = st("minecraft:ladder[facing=west]");
                w.place_block(ladder, 9, 1, 3);
                w.place_block(ladder, 9, 2, 3);
                w.place_block(ladder, 9, 3, 3);
                w.create_chest(r, 3, 4, 8, "minecraft:chests/stronghold_crossing");
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(p: &ShPiece) -> String {
        let b = p.frame.bb;
        let o = p.frame.orientation.map_or(-1, |d| d.data2d());
        let mut t = Compound::new();
        p.save(&mut t);
        let door = t.get_str("EntryDoor").unwrap_or("").to_string();
        format!(
            "{} {} {} {} {} {} {} {o} {} {door}",
            p.type_id(),
            b.min_x,
            b.min_y,
            b.min_z,
            b.max_x,
            b.max_y,
            b.max_z,
            p.frame.gen_depth
        )
    }

    /// The layout of the official 26.3 server for seed 1234567890123, start chunk (-76, -132).
    #[test]
    fn layout_matches_vanilla() {
        let mut r = WorldgenRandom::new(0);
        let pieces = layout(1234567890123, 63, -64, -76, -132, &mut r);
        assert_eq!(pieces.len(), 126);
        let lines: Vec<String> = pieces.iter().map(line).collect();
        assert_eq!(
            lines[0],
            "minecraft:shstart -1214 -19 -2110 -1210 -9 -2106 3 0 OPENING"
        );
        assert_eq!(
            lines[2],
            "minecraft:shs -1198 -21 -2109 -1192 -17 -2105 3 2 IRON_DOOR"
        );
        assert_eq!(
            lines[20],
            "minecraft:shpr -1212 -17 -2159 -1202 -10 -2144 2 7 OPENING"
        );
        assert_eq!(
            lines[125],
            "minecraft:sh5c -1225 -27 -2194 -1216 -19 -2184 2 19 IRON_DOOR"
        );
        if std::env::var("SH_DUMP").is_ok() {
            for l in &lines {
                println!("{l}");
            }
        }
    }
}

//! Nether fortress: `NetherFortressStructure.generatePieces` and every piece of
//! `NetherFortressPieces` (bridge pieces, castle pieces, the weighted piece tables and
//! `generateAndAddPiece`).

use composter_nbt::{Compound, Tag};

use super::bbox::BoundingBox;
use super::legacy::{Dir, Frame, LegacyPiece, Writer, into_piece, st};
use super::placement::StructureDef;
use super::start::Piece;
use super::template::Pos;
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{LegacyRandom, RandomSource, WorldgenRandom};

/// `NetherFortressStructure.FORTRESS_ENEMIES`: the `spawn_overrides` monster list of the
/// fortress structure (entity, weight, min group size, max group size).
pub const FORTRESS_ENEMIES: [(&str, i32, i32, i32); 5] = [
    ("minecraft:blaze", 10, 2, 3),
    ("minecraft:zombified_piglin", 5, 4, 4),
    ("minecraft:wither_skeleton", 8, 5, 5),
    ("minecraft:skeleton", 2, 5, 5),
    ("minecraft:magma_cube", 3, 4, 4),
];

const MAX_DEPTH: i32 = 30;
const LOWEST_Y_POSITION: i32 = 10;
pub(super) const LOOT: &str = "minecraft:chests/nether_bridge";
const AIR: u16 = 0;
pub(super) const LEFT_CHEST: Pos = (3, 2, 3);
pub(super) const RIGHT_CHEST: Pos = (1, 2, 3);
pub(super) const BLAZE_SPAWNER: Pos = (3, 5, 5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Start,
    BridgeStraight,
    BridgeCrossing,
    RoomCrossing,
    StairsRoom,
    MonsterThrone,
    CastleEntrance,
    CastleSmallCorridor,
    CastleSmallCorridorCrossing,
    CastleSmallCorridorRightTurn,
    CastleSmallCorridorLeftTurn,
    CastleCorridorStairs,
    CastleCorridorTBalcony,
    CastleStalkRoom,
    BridgeEndFiller,
}

impl Kind {
    /// `StructurePieceType` id.
    pub fn id(self) -> &'static str {
        match self {
            // `StartPiece` extends `BridgeCrossing` and keeps its piece type.
            Kind::Start => "minecraft:nebcr",
            Kind::BridgeStraight => "minecraft:nebs",
            Kind::BridgeCrossing => "minecraft:nebcr",
            Kind::RoomCrossing => "minecraft:nerc",
            Kind::StairsRoom => "minecraft:nesr",
            Kind::MonsterThrone => "minecraft:nemt",
            Kind::CastleEntrance => "minecraft:nece",
            Kind::CastleSmallCorridor => "minecraft:nesc",
            Kind::CastleSmallCorridorCrossing => "minecraft:nescsc",
            Kind::CastleSmallCorridorRightTurn => "minecraft:nescrt",
            Kind::CastleSmallCorridorLeftTurn => "minecraft:nesclt",
            Kind::CastleCorridorStairs => "minecraft:neccs",
            Kind::CastleCorridorTBalcony => "minecraft:nectb",
            Kind::CastleStalkRoom => "minecraft:necsr",
            Kind::BridgeEndFiller => "minecraft:nebef",
        }
    }
}

/// `PieceWeight`: kind, weight, max place count, allow in row.
struct Weight {
    kind: Kind,
    weight: i32,
    max: i32,
    allow_in_row: bool,
}

const fn pw(kind: Kind, weight: i32, max: i32, allow_in_row: bool) -> Weight {
    Weight {
        kind,
        weight,
        max,
        allow_in_row,
    }
}

/// `BRIDGE_PIECE_WEIGHTS` (indices 0..6) followed by `CASTLE_PIECE_WEIGHTS` (6..13).
const WEIGHTS: [Weight; 13] = [
    pw(Kind::BridgeStraight, 30, 0, true),
    pw(Kind::BridgeCrossing, 10, 4, false),
    pw(Kind::RoomCrossing, 10, 4, false),
    pw(Kind::StairsRoom, 10, 3, false),
    pw(Kind::MonsterThrone, 5, 2, false),
    pw(Kind::CastleEntrance, 5, 1, false),
    pw(Kind::CastleSmallCorridor, 25, 0, true),
    pw(Kind::CastleSmallCorridorCrossing, 15, 5, false),
    pw(Kind::CastleSmallCorridorRightTurn, 5, 10, false),
    pw(Kind::CastleSmallCorridorLeftTurn, 5, 10, false),
    pw(Kind::CastleCorridorStairs, 10, 3, true),
    pw(Kind::CastleCorridorTBalcony, 7, 2, false),
    pw(Kind::CastleStalkRoom, 5, 2, false),
];

#[derive(Debug, Clone)]
pub struct FortressPiece {
    pub kind: Kind,
    pub frame: Frame,
    /// `BridgeEndFiller.selfSeed`.
    pub seed: i32,
    /// `isNeedingChest` of the small corridor turns.
    pub chest: bool,
}

impl FortressPiece {
    fn new(kind: Kind, depth: i32, bb: BoundingBox, dir: Dir) -> FortressPiece {
        FortressPiece {
            kind,
            frame: Frame::new(bb, Some(dir), depth),
            seed: 0,
            chest: false,
        }
    }
}

/// `BoundingBox.orientBox`.
#[allow(clippy::too_many_arguments)]
fn orient_box(
    fx: i32,
    fy: i32,
    fz: i32,
    ox: i32,
    oy: i32,
    oz: i32,
    width: i32,
    height: i32,
    depth: i32,
    dir: Dir,
) -> BoundingBox {
    match dir {
        Dir::North => BoundingBox::new(
            fx + ox,
            fy + oy,
            fz - depth + 1 + oz,
            fx + width - 1 + ox,
            fy + height - 1 + oy,
            fz + oz,
        ),
        Dir::West => BoundingBox::new(
            fx - depth + 1 + oz,
            fy + oy,
            fz + ox,
            fx + oz,
            fy + height - 1 + oy,
            fz + width - 1 + ox,
        ),
        Dir::East => BoundingBox::new(
            fx + oz,
            fy + oy,
            fz + ox,
            fx + depth - 1 + oz,
            fy + height - 1 + oy,
            fz + width - 1 + ox,
        ),
        Dir::South => BoundingBox::new(
            fx + ox,
            fy + oy,
            fz + oz,
            fx + width - 1 + ox,
            fy + height - 1 + oy,
            fz + depth - 1 + oz,
        ),
    }
}

/// The builder plus the `StartPiece` bookkeeping (`availableBridgePieces`, `availableCastlePieces`,
/// `previousPiece`, `pendingChildren`).
struct Gen<'r> {
    random: &'r mut WorldgenRandom,
    pieces: Vec<FortressPiece>,
    pending: Vec<usize>,
    bridge: Vec<usize>,
    castle: Vec<usize>,
    counts: [i32; 13],
    previous: Option<usize>,
}

impl Gen<'_> {
    fn collides(&self, bb: &BoundingBox) -> bool {
        self.pieces.iter().any(|p| p.frame.bb.intersects(bb))
    }

    /// The `createPiece` factories (`findAndCreateBridgePieceFactory`) and `BridgeEndFiller.createPiece`.
    fn create(
        &mut self,
        kind: Kind,
        f: (i32, i32, i32),
        dir: Dir,
        depth: i32,
    ) -> Option<FortressPiece> {
        let (ox, oy, w, h, d) = match kind {
            Kind::BridgeStraight => (-1, -3, 5, 10, 19),
            Kind::BridgeCrossing | Kind::Start => (-8, -3, 19, 10, 19),
            Kind::RoomCrossing => (-2, 0, 7, 9, 7),
            Kind::StairsRoom => (-2, 0, 7, 11, 7),
            Kind::MonsterThrone => (-2, 0, 7, 8, 9),
            Kind::CastleEntrance | Kind::CastleStalkRoom => (-5, -3, 13, 14, 13),
            Kind::CastleSmallCorridor
            | Kind::CastleSmallCorridorCrossing
            | Kind::CastleSmallCorridorRightTurn
            | Kind::CastleSmallCorridorLeftTurn => (-1, 0, 5, 7, 5),
            Kind::CastleCorridorStairs => (-1, -7, 5, 14, 10),
            Kind::CastleCorridorTBalcony => (-3, 0, 9, 7, 9),
            Kind::BridgeEndFiller => (-1, -3, 5, 10, 8),
        };
        let bb = orient_box(f.0, f.1, f.2, ox, oy, 0, w, h, d, dir);
        if bb.min_y <= LOWEST_Y_POSITION || self.collides(&bb) {
            return None;
        }
        let mut p = FortressPiece::new(kind, depth, bb, dir);
        match kind {
            Kind::BridgeEndFiller => p.seed = self.random.next_int(),
            Kind::CastleSmallCorridorRightTurn | Kind::CastleSmallCorridorLeftTurn => {
                p.chest = self.random.next_int_bound(3) == 0
            }
            _ => {}
        }
        Some(p)
    }

    /// `NetherBridgePiece.generatePiece`.
    fn generate_piece(
        &mut self,
        castle: bool,
        f: (i32, i32, i32),
        dir: Dir,
        depth: i32,
    ) -> Option<FortressPiece> {
        let total = {
            let list = if castle { &self.castle } else { &self.bridge };
            let mut any = false;
            let mut total = 0;
            for &i in list {
                if WEIGHTS[i].max > 0 && self.counts[i] < WEIGHTS[i].max {
                    any = true;
                }
                total += WEIGHTS[i].weight;
            }
            if any { total } else { -1 }
        };
        let go = total > 0 && depth <= MAX_DEPTH;
        let mut attempts = 0;
        while attempts < 5 && go {
            attempts += 1;
            let mut sel = self.random.next_int_bound(total);
            let len = if castle {
                self.castle.len()
            } else {
                self.bridge.len()
            };
            for li in 0..len {
                let i = if castle {
                    self.castle[li]
                } else {
                    self.bridge[li]
                };
                let wt = &WEIGHTS[i];
                sel -= wt.weight;
                if sel < 0 {
                    let do_place = wt.max == 0 || self.counts[i] < wt.max;
                    if !do_place || (self.previous == Some(i) && !wt.allow_in_row) {
                        break;
                    }
                    if let Some(p) = self.create(wt.kind, f, dir, depth) {
                        self.counts[i] += 1;
                        self.previous = Some(i);
                        if !(wt.max == 0 || self.counts[i] < wt.max) {
                            if castle {
                                self.castle.remove(li);
                            } else {
                                self.bridge.remove(li);
                            }
                        }
                        return Some(p);
                    }
                }
            }
        }
        self.create(Kind::BridgeEndFiller, f, dir, depth)
    }

    /// `NetherBridgePiece.generateAndAddPiece`.
    fn generate_and_add(&mut self, f: (i32, i32, i32), dir: Dir, depth: i32, castle: bool) {
        let start = &self.pieces[0].frame.bb;
        if (f.0 - start.min_x).abs() <= 112 && (f.2 - start.min_z).abs() <= 112 {
            if let Some(p) = self.generate_piece(castle, f, dir, depth + 1) {
                self.pieces.push(p);
                self.pending.push(self.pieces.len() - 1);
            }
        } else {
            // The end filler is created (consuming the random) but never added.
            let _ = self.create(Kind::BridgeEndFiller, f, dir, depth);
        }
    }

    /// `generateChildForward`.
    fn forward(&mut self, idx: usize, x_off: i32, y_off: i32, castle: bool) {
        let fr = &self.pieces[idx].frame;
        let (bb, depth) = (fr.bb, fr.gen_depth);
        let Some(o) = fr.orientation else { return };
        let f = match o {
            Dir::North => (bb.min_x + x_off, bb.min_y + y_off, bb.min_z - 1),
            Dir::South => (bb.min_x + x_off, bb.min_y + y_off, bb.max_z + 1),
            Dir::West => (bb.min_x - 1, bb.min_y + y_off, bb.min_z + x_off),
            Dir::East => (bb.max_x + 1, bb.min_y + y_off, bb.min_z + x_off),
        };
        self.generate_and_add(f, o, depth, castle);
    }

    /// `generateChildLeft`.
    fn left(&mut self, idx: usize, y_off: i32, z_off: i32, castle: bool) {
        let fr = &self.pieces[idx].frame;
        let (bb, depth) = (fr.bb, fr.gen_depth);
        let Some(o) = fr.orientation else { return };
        let (f, d) = match o {
            Dir::North | Dir::South => (
                (bb.min_x - 1, bb.min_y + y_off, bb.min_z + z_off),
                Dir::West,
            ),
            Dir::West | Dir::East => (
                (bb.min_x + z_off, bb.min_y + y_off, bb.min_z - 1),
                Dir::North,
            ),
        };
        self.generate_and_add(f, d, depth, castle);
    }

    /// `generateChildRight`.
    fn right(&mut self, idx: usize, y_off: i32, z_off: i32, castle: bool) {
        let fr = &self.pieces[idx].frame;
        let (bb, depth) = (fr.bb, fr.gen_depth);
        let Some(o) = fr.orientation else { return };
        let (f, d) = match o {
            Dir::North | Dir::South => (
                (bb.max_x + 1, bb.min_y + y_off, bb.min_z + z_off),
                Dir::East,
            ),
            Dir::West | Dir::East => (
                (bb.min_x + z_off, bb.min_y + y_off, bb.max_z + 1),
                Dir::South,
            ),
        };
        self.generate_and_add(f, d, depth, castle);
    }

    /// `addChildren` of each piece.
    fn add_children(&mut self, idx: usize) {
        match self.pieces[idx].kind {
            Kind::Start | Kind::BridgeCrossing => {
                self.forward(idx, 8, 3, false);
                self.left(idx, 3, 8, false);
                self.right(idx, 3, 8, false);
            }
            Kind::BridgeStraight => self.forward(idx, 1, 3, false),
            Kind::CastleCorridorStairs | Kind::CastleSmallCorridor => self.forward(idx, 1, 0, true),
            Kind::CastleCorridorTBalcony => {
                let z_off = match self.pieces[idx].frame.orientation {
                    Some(Dir::West | Dir::North) => 5,
                    _ => 1,
                };
                let castle = self.random.next_int_bound(8) > 0;
                self.left(idx, 0, z_off, castle);
                let castle = self.random.next_int_bound(8) > 0;
                self.right(idx, 0, z_off, castle);
            }
            Kind::CastleEntrance => self.forward(idx, 5, 3, true),
            Kind::CastleSmallCorridorCrossing => {
                self.forward(idx, 1, 0, true);
                self.left(idx, 0, 1, true);
                self.right(idx, 0, 1, true);
            }
            Kind::CastleSmallCorridorLeftTurn => self.left(idx, 0, 1, true),
            Kind::CastleSmallCorridorRightTurn => self.right(idx, 0, 1, true),
            Kind::CastleStalkRoom => {
                self.forward(idx, 5, 3, true);
                self.forward(idx, 5, 11, true);
            }
            Kind::RoomCrossing => {
                self.forward(idx, 2, 0, false);
                self.left(idx, 0, 2, false);
                self.right(idx, 0, 2, false);
            }
            Kind::StairsRoom => self.right(idx, 6, 2, false),
            Kind::MonsterThrone | Kind::BridgeEndFiller => {}
        }
    }
}

/// `NetherFortressStructure.generatePieces`.
#[allow(unused_variables)]
pub fn pieces(
    g: &VanillaGenerator,
    def: &StructureDef,
    stub: Pos,
    cx: i32,
    cz: i32,
    random: &mut WorldgenRandom,
) -> Option<Vec<Piece>> {
    let dir = Dir::random(random);
    let bb = Frame::make_bb(cx * 16 + 2, 64, cz * 16 + 2, dir, 19, 10, 19);
    let mut b = Gen {
        random,
        pieces: vec![FortressPiece::new(Kind::Start, 0, bb, dir)],
        pending: Vec::new(),
        bridge: (0..6).collect(),
        castle: (6..13).collect(),
        counts: [0; 13],
        previous: None,
    };
    b.add_children(0);
    while !b.pending.is_empty() {
        let pos = b.random.next_int_bound(b.pending.len() as i32) as usize;
        let idx = b.pending.remove(pos);
        b.add_children(idx);
    }
    // StructurePiecesBuilder.moveInsideHeights(random, 48, 70).
    let total = b
        .pieces
        .iter()
        .skip(1)
        .fold(b.pieces[0].frame.bb, |a, p| a.encapsulate(&p.frame.bb));
    let span = 70 - 48 + 1 - total.y_span();
    let y0 = if span > 1 {
        48 + b.random.next_int_bound(span)
    } else {
        48
    };
    let dy = y0 - total.min_y;
    Some(
        b.pieces
            .into_iter()
            .map(|mut p| {
                p.frame.bb = p.frame.bb.moved(0, dy, 0);
                into_piece(p.kind.id(), Box::new(p))
            })
            .collect(),
    )
}

impl LegacyPiece for FortressPiece {
    fn clone_box(&self) -> Box<dyn LegacyPiece> {
        Box::new(self.clone())
    }

    fn frame(&self) -> &Frame {
        &self.frame
    }

    fn frame_mut(&mut self) -> &mut Frame {
        &mut self.frame
    }

    fn post_process(&self, w: &mut Writer, random: &mut dyn RandomSource, _reference: Pos) {
        match self.kind {
            Kind::Start | Kind::BridgeCrossing => pp_bridge_crossing(w),
            Kind::BridgeEndFiller => pp_bridge_end_filler(w, self.seed),
            Kind::BridgeStraight => pp_bridge_straight(w),
            Kind::CastleCorridorStairs => pp_castle_corridor_stairs(w),
            Kind::CastleCorridorTBalcony => pp_castle_corridor_t_balcony(w),
            Kind::CastleEntrance => pp_castle_entrance(w),
            Kind::CastleSmallCorridorCrossing => pp_castle_small_corridor_crossing(w),
            Kind::CastleSmallCorridorLeftTurn => {
                pp_castle_small_corridor_left_turn(w, self.chest, random)
            }
            Kind::CastleSmallCorridor => pp_castle_small_corridor(w),
            Kind::CastleSmallCorridorRightTurn => {
                pp_castle_small_corridor_right_turn(w, self.chest, random)
            }
            Kind::CastleStalkRoom => pp_castle_stalk_room(w),
            Kind::MonsterThrone => pp_monster_throne(w),
            Kind::RoomCrossing => pp_room_crossing(w),
            Kind::StairsRoom => pp_stairs_room(w),
        }
    }

    fn save_placed(&self, tag: &mut Compound, writable: &BoundingBox) {
        self.save(tag);
        let target = match self.kind {
            Kind::CastleSmallCorridorLeftTurn if self.chest => LEFT_CHEST,
            Kind::CastleSmallCorridorRightTurn if self.chest => RIGHT_CHEST,
            Kind::MonsterThrone => BLAZE_SPAWNER,
            _ => return,
        };
        if self.frame.target_in(writable, target).is_some() {
            // The corridor saves isNeedingChest, the throne saves hasPlacedSpawner.
            if self.kind == Kind::MonsterThrone {
                tag.insert("Mob", Tag::bool(true));
            } else {
                tag.insert("Chest", Tag::bool(false));
            }
        }
    }

    fn save(&self, tag: &mut Compound) {
        match self.kind {
            Kind::BridgeEndFiller => {
                tag.insert("Seed", self.seed);
            }
            Kind::CastleSmallCorridorLeftTurn | Kind::CastleSmallCorridorRightTurn => {
                tag.insert("Chest", Tag::bool(self.chest));
            }
            Kind::MonsterThrone => {
                tag.insert("Mob", Tag::bool(false));
            }
            _ => {}
        }
    }
}

fn pp_bridge_crossing(w: &mut Writer) {
    let nb = st("minecraft:nether_bricks");
    w.generate_box(7, 3, 0, 11, 4, 18, nb, nb, false);
    w.generate_box(0, 3, 7, 18, 4, 11, nb, nb, false);
    w.generate_box(8, 5, 0, 10, 7, 18, AIR, AIR, false);
    w.generate_box(0, 5, 8, 18, 7, 10, AIR, AIR, false);
    w.generate_box(7, 5, 0, 7, 5, 7, nb, nb, false);
    w.generate_box(7, 5, 11, 7, 5, 18, nb, nb, false);
    w.generate_box(11, 5, 0, 11, 5, 7, nb, nb, false);
    w.generate_box(11, 5, 11, 11, 5, 18, nb, nb, false);
    w.generate_box(0, 5, 7, 7, 5, 7, nb, nb, false);
    w.generate_box(11, 5, 7, 18, 5, 7, nb, nb, false);
    w.generate_box(0, 5, 11, 7, 5, 11, nb, nb, false);
    w.generate_box(11, 5, 11, 18, 5, 11, nb, nb, false);
    w.generate_box(7, 2, 0, 11, 2, 5, nb, nb, false);
    w.generate_box(7, 2, 13, 11, 2, 18, nb, nb, false);
    w.generate_box(7, 0, 0, 11, 1, 3, nb, nb, false);
    w.generate_box(7, 0, 15, 11, 1, 18, nb, nb, false);

    for x in 7..=11 {
        for z in 0..=2 {
            w.fill_column_down(nb, x, -1, z);
            w.fill_column_down(nb, x, -1, 18 - z);
        }
    }

    w.generate_box(0, 2, 7, 5, 2, 11, nb, nb, false);
    w.generate_box(13, 2, 7, 18, 2, 11, nb, nb, false);
    w.generate_box(0, 0, 7, 3, 1, 11, nb, nb, false);
    w.generate_box(15, 0, 7, 18, 1, 11, nb, nb, false);

    for x in 0..=2 {
        for z in 7..=11 {
            w.fill_column_down(nb, x, -1, z);
            w.fill_column_down(nb, 18 - x, -1, z);
        }
    }
}

fn pp_bridge_end_filler(w: &mut Writer, seed: i32) {
    let nb = st("minecraft:nether_bricks");
    let mut self_random = LegacyRandom::new(i64::from(seed));

    for x in 0..=4 {
        for y in 3..=4 {
            let z = self_random.next_int_bound(8);
            w.generate_box(x, y, 0, x, y, z, nb, nb, false);
        }
    }

    let mut z = self_random.next_int_bound(8);
    w.generate_box(0, 5, 0, 0, 5, z, nb, nb, false);
    z = self_random.next_int_bound(8);
    w.generate_box(4, 5, 0, 4, 5, z, nb, nb, false);

    for x in 0..=4 {
        let zx = self_random.next_int_bound(5);
        w.generate_box(x, 2, 0, x, 2, zx, nb, nb, false);
    }

    for x in 0..=4 {
        for y in 0..=1 {
            let zx = self_random.next_int_bound(3);
            w.generate_box(x, y, 0, x, y, zx, nb, nb, false);
        }
    }
}

fn pp_bridge_straight(w: &mut Writer) {
    let nb = st("minecraft:nether_bricks");
    w.generate_box(0, 3, 0, 4, 4, 18, nb, nb, false);
    w.generate_box(1, 5, 0, 3, 7, 18, AIR, AIR, false);
    w.generate_box(0, 5, 0, 0, 5, 18, nb, nb, false);
    w.generate_box(4, 5, 0, 4, 5, 18, nb, nb, false);
    w.generate_box(0, 2, 0, 4, 2, 5, nb, nb, false);
    w.generate_box(0, 2, 13, 4, 2, 18, nb, nb, false);
    w.generate_box(0, 0, 0, 4, 1, 3, nb, nb, false);
    w.generate_box(0, 0, 15, 4, 1, 18, nb, nb, false);

    for x in 0..=4 {
        for z in 0..=2 {
            w.fill_column_down(nb, x, -1, z);
            w.fill_column_down(nb, x, -1, 18 - z);
        }
    }

    let nse_fence = st("minecraft:nether_brick_fence[north=true,south=true,east=true]");
    let nsw_fence = st("minecraft:nether_brick_fence[north=true,south=true,west=true]");
    w.generate_box(0, 1, 1, 0, 4, 1, nse_fence, nse_fence, false);
    w.generate_box(0, 3, 4, 0, 4, 4, nse_fence, nse_fence, false);
    w.generate_box(0, 3, 14, 0, 4, 14, nse_fence, nse_fence, false);
    w.generate_box(0, 1, 17, 0, 4, 17, nse_fence, nse_fence, false);
    w.generate_box(4, 1, 1, 4, 4, 1, nsw_fence, nsw_fence, false);
    w.generate_box(4, 3, 4, 4, 4, 4, nsw_fence, nsw_fence, false);
    w.generate_box(4, 3, 14, 4, 4, 14, nsw_fence, nsw_fence, false);
    w.generate_box(4, 1, 17, 4, 4, 17, nsw_fence, nsw_fence, false);
}

fn pp_castle_corridor_stairs(w: &mut Writer) {
    let nb = st("minecraft:nether_bricks");
    let stairs = st("minecraft:nether_brick_stairs[facing=south]");
    let ns_fence = st("minecraft:nether_brick_fence[north=true,south=true]");

    for step in 0..=9 {
        let floor = (7 - step).max(1);
        let roof = (floor + 5).max(14 - step).min(13);
        let z = step;
        w.generate_box(0, 0, z, 4, floor, z, nb, nb, false);
        w.generate_box(1, floor + 1, z, 3, roof - 1, z, AIR, AIR, false);
        if step <= 6 {
            w.place_block(stairs, 1, floor + 1, z);
            w.place_block(stairs, 2, floor + 1, z);
            w.place_block(stairs, 3, floor + 1, z);
        }

        w.generate_box(0, roof, z, 4, roof, z, nb, nb, false);
        w.generate_box(0, floor + 1, z, 0, roof - 1, z, nb, nb, false);
        w.generate_box(4, floor + 1, z, 4, roof - 1, z, nb, nb, false);
        if (step & 1) == 0 {
            w.generate_box(0, floor + 2, z, 0, floor + 3, z, ns_fence, ns_fence, false);
            w.generate_box(4, floor + 2, z, 4, floor + 3, z, ns_fence, ns_fence, false);
        }

        for x in 0..=4 {
            w.fill_column_down(nb, x, -1, z);
        }
    }
}

fn pp_castle_corridor_t_balcony(w: &mut Writer) {
    let nb = st("minecraft:nether_bricks");
    let ns_fence = st("minecraft:nether_brick_fence[north=true,south=true]");
    let we_fence = st("minecraft:nether_brick_fence[west=true,east=true]");
    w.generate_box(0, 0, 0, 8, 1, 8, nb, nb, false);
    w.generate_box(0, 2, 0, 8, 5, 8, AIR, AIR, false);
    w.generate_box(0, 6, 0, 8, 6, 5, nb, nb, false);
    w.generate_box(0, 2, 0, 2, 5, 0, nb, nb, false);
    w.generate_box(6, 2, 0, 8, 5, 0, nb, nb, false);
    w.generate_box(1, 3, 0, 1, 4, 0, we_fence, we_fence, false);
    w.generate_box(7, 3, 0, 7, 4, 0, we_fence, we_fence, false);
    w.generate_box(0, 2, 4, 8, 2, 8, nb, nb, false);
    w.generate_box(1, 1, 4, 2, 2, 4, AIR, AIR, false);
    w.generate_box(6, 1, 4, 7, 2, 4, AIR, AIR, false);
    w.generate_box(1, 3, 8, 7, 3, 8, we_fence, we_fence, false);
    w.place_block(
        st("minecraft:nether_brick_fence[east=true,south=true]"),
        0,
        3,
        8,
    );
    w.place_block(
        st("minecraft:nether_brick_fence[west=true,south=true]"),
        8,
        3,
        8,
    );
    w.generate_box(0, 3, 6, 0, 3, 7, ns_fence, ns_fence, false);
    w.generate_box(8, 3, 6, 8, 3, 7, ns_fence, ns_fence, false);
    w.generate_box(0, 3, 4, 0, 5, 5, nb, nb, false);
    w.generate_box(8, 3, 4, 8, 5, 5, nb, nb, false);
    w.generate_box(1, 3, 5, 2, 5, 5, nb, nb, false);
    w.generate_box(6, 3, 5, 7, 5, 5, nb, nb, false);
    w.generate_box(1, 4, 5, 1, 5, 5, we_fence, we_fence, false);
    w.generate_box(7, 4, 5, 7, 5, 5, we_fence, we_fence, false);

    for z in 0..=5 {
        for x in 0..=8 {
            w.fill_column_down(nb, x, -1, z);
        }
    }
}

fn pp_castle_entrance(w: &mut Writer) {
    let nb = st("minecraft:nether_bricks");
    w.generate_box(0, 3, 0, 12, 4, 12, nb, nb, false);
    w.generate_box(0, 5, 0, 12, 13, 12, AIR, AIR, false);
    w.generate_box(0, 5, 0, 1, 12, 12, nb, nb, false);
    w.generate_box(11, 5, 0, 12, 12, 12, nb, nb, false);
    w.generate_box(2, 5, 11, 4, 12, 12, nb, nb, false);
    w.generate_box(8, 5, 11, 10, 12, 12, nb, nb, false);
    w.generate_box(5, 9, 11, 7, 12, 12, nb, nb, false);
    w.generate_box(2, 5, 0, 4, 12, 1, nb, nb, false);
    w.generate_box(8, 5, 0, 10, 12, 1, nb, nb, false);
    w.generate_box(5, 9, 0, 7, 12, 1, nb, nb, false);
    w.generate_box(2, 11, 2, 10, 12, 10, nb, nb, false);
    w.generate_box(
        5,
        8,
        0,
        7,
        8,
        0,
        st("minecraft:nether_brick_fence"),
        st("minecraft:nether_brick_fence"),
        false,
    );
    let we_fence = st("minecraft:nether_brick_fence[west=true,east=true]");
    let ns_fence = st("minecraft:nether_brick_fence[north=true,south=true]");

    for i in (1..=11).step_by(2) {
        w.generate_box(i, 10, 0, i, 11, 0, we_fence, we_fence, false);
        w.generate_box(i, 10, 12, i, 11, 12, we_fence, we_fence, false);
        w.generate_box(0, 10, i, 0, 11, i, ns_fence, ns_fence, false);
        w.generate_box(12, 10, i, 12, 11, i, ns_fence, ns_fence, false);
        w.place_block(nb, i, 13, 0);
        w.place_block(nb, i, 13, 12);
        w.place_block(nb, 0, 13, i);
        w.place_block(nb, 12, 13, i);
        if i != 11 {
            w.place_block(we_fence, i + 1, 13, 0);
            w.place_block(we_fence, i + 1, 13, 12);
            w.place_block(ns_fence, 0, 13, i + 1);
            w.place_block(ns_fence, 12, 13, i + 1);
        }
    }

    w.place_block(
        st("minecraft:nether_brick_fence[north=true,east=true]"),
        0,
        13,
        0,
    );
    w.place_block(
        st("minecraft:nether_brick_fence[south=true,east=true]"),
        0,
        13,
        12,
    );
    w.place_block(
        st("minecraft:nether_brick_fence[south=true,west=true]"),
        12,
        13,
        12,
    );
    w.place_block(
        st("minecraft:nether_brick_fence[north=true,west=true]"),
        12,
        13,
        0,
    );

    for z in (3..=9).step_by(2) {
        w.generate_box(
            1,
            7,
            z,
            1,
            8,
            z,
            st("minecraft:nether_brick_fence[north=true,south=true,west=true]"),
            st("minecraft:nether_brick_fence[north=true,south=true,west=true]"),
            false,
        );
        w.generate_box(
            11,
            7,
            z,
            11,
            8,
            z,
            st("minecraft:nether_brick_fence[north=true,south=true,east=true]"),
            st("minecraft:nether_brick_fence[north=true,south=true,east=true]"),
            false,
        );
    }

    w.generate_box(4, 2, 0, 8, 2, 12, nb, nb, false);
    w.generate_box(0, 2, 4, 12, 2, 8, nb, nb, false);
    w.generate_box(4, 0, 0, 8, 1, 3, nb, nb, false);
    w.generate_box(4, 0, 9, 8, 1, 12, nb, nb, false);
    w.generate_box(0, 0, 4, 3, 1, 8, nb, nb, false);
    w.generate_box(9, 0, 4, 12, 1, 8, nb, nb, false);

    for x in 4..=8 {
        for z in 0..=2 {
            w.fill_column_down(nb, x, -1, z);
            w.fill_column_down(nb, x, -1, 12 - z);
        }
    }

    for x in 0..=2 {
        for z in 4..=8 {
            w.fill_column_down(nb, x, -1, z);
            w.fill_column_down(nb, 12 - x, -1, z);
        }
    }

    w.generate_box(5, 5, 5, 7, 5, 7, nb, nb, false);
    w.generate_box(6, 1, 6, 6, 4, 6, AIR, AIR, false);
    w.place_block(nb, 6, 0, 6);
    w.place_block(st("minecraft:lava"), 6, 5, 6);
    // `level.scheduleTick(getWorldPos(6, 5, 6), Fluids.LAVA, 0)`: fluid ticks are not recorded by the region.
}

fn pp_castle_small_corridor_crossing(w: &mut Writer) {
    let nb = st("minecraft:nether_bricks");
    w.generate_box(0, 0, 0, 4, 1, 4, nb, nb, false);
    w.generate_box(0, 2, 0, 4, 5, 4, AIR, AIR, false);
    w.generate_box(0, 2, 0, 0, 5, 0, nb, nb, false);
    w.generate_box(4, 2, 0, 4, 5, 0, nb, nb, false);
    w.generate_box(0, 2, 4, 0, 5, 4, nb, nb, false);
    w.generate_box(4, 2, 4, 4, 5, 4, nb, nb, false);
    w.generate_box(0, 6, 0, 4, 6, 4, nb, nb, false);

    for x in 0..=4 {
        for z in 0..=4 {
            w.fill_column_down(nb, x, -1, z);
        }
    }
}

fn pp_castle_small_corridor_left_turn(w: &mut Writer, chest: bool, random: &mut dyn RandomSource) {
    let nb = st("minecraft:nether_bricks");
    w.generate_box(0, 0, 0, 4, 1, 4, nb, nb, false);
    w.generate_box(0, 2, 0, 4, 5, 4, AIR, AIR, false);
    let we_fence = st("minecraft:nether_brick_fence[west=true,east=true]");
    let ns_fence = st("minecraft:nether_brick_fence[north=true,south=true]");
    w.generate_box(4, 2, 0, 4, 5, 4, nb, nb, false);
    w.generate_box(4, 3, 1, 4, 4, 1, ns_fence, ns_fence, false);
    w.generate_box(4, 3, 3, 4, 4, 3, ns_fence, ns_fence, false);
    w.generate_box(0, 2, 0, 0, 5, 0, nb, nb, false);
    w.generate_box(0, 2, 4, 3, 5, 4, nb, nb, false);
    w.generate_box(1, 3, 4, 1, 4, 4, we_fence, we_fence, false);
    w.generate_box(3, 3, 4, 3, 4, 4, we_fence, we_fence, false);
    if chest && w.frame.target_in(&w.chunk, LEFT_CHEST).is_some() {
        let (x, y, z) = LEFT_CHEST;
        w.create_chest(random, x, y, z, LOOT);
    }

    w.generate_box(0, 6, 0, 4, 6, 4, nb, nb, false);

    for x in 0..=4 {
        for z in 0..=4 {
            w.fill_column_down(nb, x, -1, z);
        }
    }
}

fn pp_castle_small_corridor(w: &mut Writer) {
    let nb = st("minecraft:nether_bricks");
    w.generate_box(0, 0, 0, 4, 1, 4, nb, nb, false);
    w.generate_box(0, 2, 0, 4, 5, 4, AIR, AIR, false);
    let ns_fence = st("minecraft:nether_brick_fence[north=true,south=true]");
    w.generate_box(0, 2, 0, 0, 5, 4, nb, nb, false);
    w.generate_box(4, 2, 0, 4, 5, 4, nb, nb, false);
    w.generate_box(0, 3, 1, 0, 4, 1, ns_fence, ns_fence, false);
    w.generate_box(0, 3, 3, 0, 4, 3, ns_fence, ns_fence, false);
    w.generate_box(4, 3, 1, 4, 4, 1, ns_fence, ns_fence, false);
    w.generate_box(4, 3, 3, 4, 4, 3, ns_fence, ns_fence, false);
    w.generate_box(0, 6, 0, 4, 6, 4, nb, nb, false);

    for x in 0..=4 {
        for z in 0..=4 {
            w.fill_column_down(nb, x, -1, z);
        }
    }
}

fn pp_castle_small_corridor_right_turn(w: &mut Writer, chest: bool, random: &mut dyn RandomSource) {
    let nb = st("minecraft:nether_bricks");
    w.generate_box(0, 0, 0, 4, 1, 4, nb, nb, false);
    w.generate_box(0, 2, 0, 4, 5, 4, AIR, AIR, false);
    let we_fence = st("minecraft:nether_brick_fence[west=true,east=true]");
    let ns_fence = st("minecraft:nether_brick_fence[north=true,south=true]");
    w.generate_box(0, 2, 0, 0, 5, 4, nb, nb, false);
    w.generate_box(0, 3, 1, 0, 4, 1, ns_fence, ns_fence, false);
    w.generate_box(0, 3, 3, 0, 4, 3, ns_fence, ns_fence, false);
    w.generate_box(4, 2, 0, 4, 5, 0, nb, nb, false);
    w.generate_box(1, 2, 4, 4, 5, 4, nb, nb, false);
    w.generate_box(1, 3, 4, 1, 4, 4, we_fence, we_fence, false);
    w.generate_box(3, 3, 4, 3, 4, 4, we_fence, we_fence, false);
    if chest && w.frame.target_in(&w.chunk, RIGHT_CHEST).is_some() {
        let (x, y, z) = RIGHT_CHEST;
        w.create_chest(random, x, y, z, LOOT);
    }

    w.generate_box(0, 6, 0, 4, 6, 4, nb, nb, false);

    for x in 0..=4 {
        for z in 0..=4 {
            w.fill_column_down(nb, x, -1, z);
        }
    }
}

fn pp_castle_stalk_room(w: &mut Writer) {
    let nb = st("minecraft:nether_bricks");
    w.generate_box(0, 3, 0, 12, 4, 12, nb, nb, false);
    w.generate_box(0, 5, 0, 12, 13, 12, AIR, AIR, false);
    w.generate_box(0, 5, 0, 1, 12, 12, nb, nb, false);
    w.generate_box(11, 5, 0, 12, 12, 12, nb, nb, false);
    w.generate_box(2, 5, 11, 4, 12, 12, nb, nb, false);
    w.generate_box(8, 5, 11, 10, 12, 12, nb, nb, false);
    w.generate_box(5, 9, 11, 7, 12, 12, nb, nb, false);
    w.generate_box(2, 5, 0, 4, 12, 1, nb, nb, false);
    w.generate_box(8, 5, 0, 10, 12, 1, nb, nb, false);
    w.generate_box(5, 9, 0, 7, 12, 1, nb, nb, false);
    w.generate_box(2, 11, 2, 10, 12, 10, nb, nb, false);
    let we_fence = st("minecraft:nether_brick_fence[west=true,east=true]");
    let ns_fence = st("minecraft:nether_brick_fence[north=true,south=true]");
    let nsw_fence = st("minecraft:nether_brick_fence[north=true,south=true,west=true]");
    let nse_fence = st("minecraft:nether_brick_fence[north=true,south=true,east=true]");

    for i in (1..=11).step_by(2) {
        w.generate_box(i, 10, 0, i, 11, 0, we_fence, we_fence, false);
        w.generate_box(i, 10, 12, i, 11, 12, we_fence, we_fence, false);
        w.generate_box(0, 10, i, 0, 11, i, ns_fence, ns_fence, false);
        w.generate_box(12, 10, i, 12, 11, i, ns_fence, ns_fence, false);
        w.place_block(nb, i, 13, 0);
        w.place_block(nb, i, 13, 12);
        w.place_block(nb, 0, 13, i);
        w.place_block(nb, 12, 13, i);
        if i != 11 {
            w.place_block(we_fence, i + 1, 13, 0);
            w.place_block(we_fence, i + 1, 13, 12);
            w.place_block(ns_fence, 0, 13, i + 1);
            w.place_block(ns_fence, 12, 13, i + 1);
        }
    }

    w.place_block(
        st("minecraft:nether_brick_fence[north=true,east=true]"),
        0,
        13,
        0,
    );
    w.place_block(
        st("minecraft:nether_brick_fence[south=true,east=true]"),
        0,
        13,
        12,
    );
    w.place_block(
        st("minecraft:nether_brick_fence[south=true,west=true]"),
        12,
        13,
        12,
    );
    w.place_block(
        st("minecraft:nether_brick_fence[north=true,west=true]"),
        12,
        13,
        0,
    );

    for z in (3..=9).step_by(2) {
        w.generate_box(1, 7, z, 1, 8, z, nsw_fence, nsw_fence, false);
        w.generate_box(11, 7, z, 11, 8, z, nse_fence, nse_fence, false);
    }

    let stairs = st("minecraft:nether_brick_stairs[facing=north]");

    for i in 0..=6 {
        let z = i + 4;

        for x in 5..=7 {
            w.place_block(stairs, x, 5 + i, z);
        }

        if (5..=8).contains(&z) {
            w.generate_box(5, 5, z, 7, i + 4, z, nb, nb, false);
        } else if (9..=10).contains(&z) {
            w.generate_box(5, 8, z, 7, i + 4, z, nb, nb, false);
        }

        if i >= 1 {
            w.generate_box(5, 6 + i, z, 7, 9 + i, z, AIR, AIR, false);
        }
    }

    for x in 5..=7 {
        w.place_block(stairs, x, 12, 11);
    }

    w.generate_box(5, 6, 7, 5, 7, 7, nse_fence, nse_fence, false);
    w.generate_box(7, 6, 7, 7, 7, 7, nsw_fence, nsw_fence, false);
    w.generate_box(5, 13, 12, 7, 13, 12, AIR, AIR, false);
    w.generate_box(2, 5, 2, 3, 5, 3, nb, nb, false);
    w.generate_box(2, 5, 9, 3, 5, 10, nb, nb, false);
    w.generate_box(2, 5, 4, 2, 5, 8, nb, nb, false);
    w.generate_box(9, 5, 2, 10, 5, 3, nb, nb, false);
    w.generate_box(9, 5, 9, 10, 5, 10, nb, nb, false);
    w.generate_box(10, 5, 4, 10, 5, 8, nb, nb, false);
    let east_stairs = st("minecraft:nether_brick_stairs[facing=east]");
    let west_stairs = st("minecraft:nether_brick_stairs[facing=west]");
    w.place_block(west_stairs, 4, 5, 2);
    w.place_block(west_stairs, 4, 5, 3);
    w.place_block(west_stairs, 4, 5, 9);
    w.place_block(west_stairs, 4, 5, 10);
    w.place_block(east_stairs, 8, 5, 2);
    w.place_block(east_stairs, 8, 5, 3);
    w.place_block(east_stairs, 8, 5, 9);
    w.place_block(east_stairs, 8, 5, 10);
    w.generate_box(
        3,
        4,
        4,
        4,
        4,
        8,
        st("minecraft:soul_sand"),
        st("minecraft:soul_sand"),
        false,
    );
    w.generate_box(
        8,
        4,
        4,
        9,
        4,
        8,
        st("minecraft:soul_sand"),
        st("minecraft:soul_sand"),
        false,
    );
    w.generate_box(
        3,
        5,
        4,
        4,
        5,
        8,
        st("minecraft:nether_wart"),
        st("minecraft:nether_wart"),
        false,
    );
    w.generate_box(
        8,
        5,
        4,
        9,
        5,
        8,
        st("minecraft:nether_wart"),
        st("minecraft:nether_wart"),
        false,
    );
    w.generate_box(4, 2, 0, 8, 2, 12, nb, nb, false);
    w.generate_box(0, 2, 4, 12, 2, 8, nb, nb, false);
    w.generate_box(4, 0, 0, 8, 1, 3, nb, nb, false);
    w.generate_box(4, 0, 9, 8, 1, 12, nb, nb, false);
    w.generate_box(0, 0, 4, 3, 1, 8, nb, nb, false);
    w.generate_box(9, 0, 4, 12, 1, 8, nb, nb, false);

    for x in 4..=8 {
        for z in 0..=2 {
            w.fill_column_down(nb, x, -1, z);
            w.fill_column_down(nb, x, -1, 12 - z);
        }
    }

    for x in 0..=2 {
        for z in 4..=8 {
            w.fill_column_down(nb, x, -1, z);
            w.fill_column_down(nb, 12 - x, -1, z);
        }
    }
}

fn pp_monster_throne(w: &mut Writer) {
    let nb = st("minecraft:nether_bricks");
    w.generate_box(0, 2, 0, 6, 7, 7, AIR, AIR, false);
    w.generate_box(1, 0, 0, 5, 1, 7, nb, nb, false);
    w.generate_box(1, 2, 1, 5, 2, 7, nb, nb, false);
    w.generate_box(1, 3, 2, 5, 3, 7, nb, nb, false);
    w.generate_box(1, 4, 3, 5, 4, 7, nb, nb, false);
    w.generate_box(1, 2, 0, 1, 4, 2, nb, nb, false);
    w.generate_box(5, 2, 0, 5, 4, 2, nb, nb, false);
    w.generate_box(1, 5, 2, 1, 5, 3, nb, nb, false);
    w.generate_box(5, 5, 2, 5, 5, 3, nb, nb, false);
    w.generate_box(0, 5, 3, 0, 5, 8, nb, nb, false);
    w.generate_box(6, 5, 3, 6, 5, 8, nb, nb, false);
    w.generate_box(1, 5, 8, 5, 5, 8, nb, nb, false);
    let we_fence = st("minecraft:nether_brick_fence[west=true,east=true]");
    let ns_fence = st("minecraft:nether_brick_fence[north=true,south=true]");
    w.place_block(st("minecraft:nether_brick_fence[west=true]"), 1, 6, 3);
    w.place_block(st("minecraft:nether_brick_fence[east=true]"), 5, 6, 3);
    w.place_block(
        st("minecraft:nether_brick_fence[east=true,north=true]"),
        0,
        6,
        3,
    );
    w.place_block(
        st("minecraft:nether_brick_fence[west=true,north=true]"),
        6,
        6,
        3,
    );
    w.generate_box(0, 6, 4, 0, 6, 7, ns_fence, ns_fence, false);
    w.generate_box(6, 6, 4, 6, 6, 7, ns_fence, ns_fence, false);
    w.place_block(
        st("minecraft:nether_brick_fence[east=true,south=true]"),
        0,
        6,
        8,
    );
    w.place_block(
        st("minecraft:nether_brick_fence[west=true,south=true]"),
        6,
        6,
        8,
    );
    w.generate_box(1, 6, 8, 5, 6, 8, we_fence, we_fence, false);
    w.place_block(st("minecraft:nether_brick_fence[east=true]"), 1, 7, 8);
    w.generate_box(2, 7, 8, 4, 7, 8, we_fence, we_fence, false);
    w.place_block(st("minecraft:nether_brick_fence[west=true]"), 5, 7, 8);
    w.place_block(st("minecraft:nether_brick_fence[east=true]"), 2, 8, 8);
    w.place_block(we_fence, 3, 8, 8);
    w.place_block(st("minecraft:nether_brick_fence[west=true]"), 4, 8, 8);
    // `hasPlacedSpawner` is false until the one chunk holding the spawner is processed.
    if let Some(pos) = w.frame.target_in(&w.chunk, BLAZE_SPAWNER) {
        w.region.set(pos.0, pos.1, pos.2, st("minecraft:spawner"));
        w.set_spawner(pos, "minecraft:blaze");
    }

    for x in 0..=6 {
        for z in 0..=6 {
            w.fill_column_down(nb, x, -1, z);
        }
    }
}

fn pp_room_crossing(w: &mut Writer) {
    let nb = st("minecraft:nether_bricks");
    w.generate_box(0, 0, 0, 6, 1, 6, nb, nb, false);
    w.generate_box(0, 2, 0, 6, 7, 6, AIR, AIR, false);
    w.generate_box(0, 2, 0, 1, 6, 0, nb, nb, false);
    w.generate_box(0, 2, 6, 1, 6, 6, nb, nb, false);
    w.generate_box(5, 2, 0, 6, 6, 0, nb, nb, false);
    w.generate_box(5, 2, 6, 6, 6, 6, nb, nb, false);
    w.generate_box(0, 2, 0, 0, 6, 1, nb, nb, false);
    w.generate_box(0, 2, 5, 0, 6, 6, nb, nb, false);
    w.generate_box(6, 2, 0, 6, 6, 1, nb, nb, false);
    w.generate_box(6, 2, 5, 6, 6, 6, nb, nb, false);
    let we_fence = st("minecraft:nether_brick_fence[west=true,east=true]");
    let ns_fence = st("minecraft:nether_brick_fence[north=true,south=true]");
    w.generate_box(2, 6, 0, 4, 6, 0, nb, nb, false);
    w.generate_box(2, 5, 0, 4, 5, 0, we_fence, we_fence, false);
    w.generate_box(2, 6, 6, 4, 6, 6, nb, nb, false);
    w.generate_box(2, 5, 6, 4, 5, 6, we_fence, we_fence, false);
    w.generate_box(0, 6, 2, 0, 6, 4, nb, nb, false);
    w.generate_box(0, 5, 2, 0, 5, 4, ns_fence, ns_fence, false);
    w.generate_box(6, 6, 2, 6, 6, 4, nb, nb, false);
    w.generate_box(6, 5, 2, 6, 5, 4, ns_fence, ns_fence, false);

    for x in 0..=6 {
        for z in 0..=6 {
            w.fill_column_down(nb, x, -1, z);
        }
    }
}

fn pp_stairs_room(w: &mut Writer) {
    let nb = st("minecraft:nether_bricks");
    w.generate_box(0, 0, 0, 6, 1, 6, nb, nb, false);
    w.generate_box(0, 2, 0, 6, 10, 6, AIR, AIR, false);
    w.generate_box(0, 2, 0, 1, 8, 0, nb, nb, false);
    w.generate_box(5, 2, 0, 6, 8, 0, nb, nb, false);
    w.generate_box(0, 2, 1, 0, 8, 6, nb, nb, false);
    w.generate_box(6, 2, 1, 6, 8, 6, nb, nb, false);
    w.generate_box(1, 2, 6, 5, 8, 6, nb, nb, false);
    let we_fence = st("minecraft:nether_brick_fence[west=true,east=true]");
    let ns_fence = st("minecraft:nether_brick_fence[north=true,south=true]");
    w.generate_box(0, 3, 2, 0, 5, 4, ns_fence, ns_fence, false);
    w.generate_box(6, 3, 2, 6, 5, 2, ns_fence, ns_fence, false);
    w.generate_box(6, 3, 4, 6, 5, 4, ns_fence, ns_fence, false);
    w.place_block(nb, 5, 2, 5);
    w.generate_box(4, 2, 5, 4, 3, 5, nb, nb, false);
    w.generate_box(3, 2, 5, 3, 4, 5, nb, nb, false);
    w.generate_box(2, 2, 5, 2, 5, 5, nb, nb, false);
    w.generate_box(1, 2, 5, 1, 6, 5, nb, nb, false);
    w.generate_box(1, 7, 1, 5, 7, 4, nb, nb, false);
    w.generate_box(6, 8, 2, 6, 8, 4, AIR, AIR, false);
    w.generate_box(2, 6, 0, 4, 8, 0, nb, nb, false);
    w.generate_box(2, 5, 0, 4, 5, 0, we_fence, we_fence, false);

    for x in 0..=6 {
        for z in 0..=6 {
            w.fill_column_down(nb, x, -1, z);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fortress_flags_transition_only_in_the_target_section() {
        for dir in Dir::HORIZONTAL {
            for (kind, target, key, pending) in [
                (Kind::CastleSmallCorridorLeftTurn, LEFT_CHEST, "Chest", true),
                (Kind::CastleSmallCorridorRightTurn, RIGHT_CHEST, "Chest", true),
                (Kind::MonsterThrone, BLAZE_SPAWNER, "Mob", false),
            ] {
                let mut p = FortressPiece::new(kind, 0, BoundingBox::new(-20, 48, -4, -12, 56, 4), dir);
                p.chest = pending;
                let (x, y, z) = p.frame.world_pos(target.0, target.1, target.2);
                let clip = BoundingBox::new(x, y, z, x, y, z);
                let mut tag = Compound::new();
                p.save_placed(&mut tag, &clip.moved(0, 1, 0));
                assert_eq!(tag.get(key), Some(&Tag::bool(pending)));
                p.save_placed(&mut tag, &clip);
                assert_eq!(tag.get(key), Some(&Tag::bool(!pending)));
                p.save(&mut tag);
                assert_eq!(tag.get(key), Some(&Tag::bool(pending)), "layout must remain reusable");
            }
        }
    }
}

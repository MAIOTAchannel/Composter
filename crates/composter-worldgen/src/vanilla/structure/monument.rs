//! Ocean monument: `OceanMonumentStructure` and `OceanMonumentPieces`.
//!
//! The start holds a single `minecraft:omb` (`MonumentBuilding`) piece; the rooms (entry, core,
//! simple, double rooms, wings and penthouse) are child pieces kept inside the building, exactly
//! like vanilla where they are not part of the `PiecesContainer` (and are rebuilt from the start
//! random on load). Elder guardians (`spawnElder`) are output as entities (`structure::entities`).

use std::sync::OnceLock;

use composter_data::blocks as bd;
use composter_world::BlockState;

use super::bbox::BoundingBox;
use super::legacy::{Dir, Frame, LegacyPiece, Writer, into_piece, st};
use super::placement::StructureDef;
use super::start::Piece;
use super::template::Pos;
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{RandomSource, WorldgenRandom};

/// `Direction.get3DDataValue` order.
const DOWN: usize = 0;
const UP: usize = 1;
const NORTH: usize = 2;
const SOUTH: usize = 3;
const WEST: usize = 4;
const EAST: usize = 5;
/// `Direction.values()` steps (x, y, z) in 3D data order.
const STEPS: [(i32, i32, i32); 6] = [
    (0, -1, 0),
    (0, 1, 0),
    (0, 0, -1),
    (0, 0, 1),
    (-1, 0, 0),
    (1, 0, 0),
];

fn opposite(d: usize) -> usize {
    d ^ 1
}

struct Palette {
    gray: u16,
    light: u16,
    black: u16,
    lamp: u16,
    water: u16,
}

fn palette() -> &'static Palette {
    static P: OnceLock<Palette> = OnceLock::new();
    P.get_or_init(|| Palette {
        gray: st("minecraft:prismarine"),
        light: st("minecraft:prismarine_bricks"),
        black: st("minecraft:dark_prismarine"),
        lamp: st("minecraft:sea_lantern"),
        water: st("minecraft:water"),
    })
}

/// `BASE_GRAY`.
fn gray() -> u16 {
    palette().gray
}

/// `BASE_LIGHT` (also `DOT_DECO_DATA`).
fn light() -> u16 {
    palette().light
}

/// `BASE_BLACK`.
fn black() -> u16 {
    palette().black
}

/// `LAMP_BLOCK`.
fn lamp() -> u16 {
    palette().lamp
}

fn room_index(x: i32, y: i32, z: i32) -> i32 {
    y * 25 + z * 5 + x
}

const SOURCE_INDEX: i32 = 2; // getRoomIndex(2, 0, 0)
const TOP_CONNECT_INDEX: i32 = 52; // getRoomIndex(2, 2, 0)
const LEFTWING_CONNECT_INDEX: i32 = 25; // getRoomIndex(0, 1, 0)
const RIGHTWING_CONNECT_INDEX: i32 = 29; // getRoomIndex(4, 1, 0)

/// `RoomDefinition`, stored in an arena (`connections` are arena indices).
#[derive(Debug, Clone)]
struct Room {
    index: i32,
    conn: [Option<usize>; 6],
    open: [bool; 6],
    claimed: bool,
    source: bool,
    scan: i32,
}

impl Room {
    fn new(index: i32) -> Room {
        Room {
            index,
            conn: [None; 6],
            open: [false; 6],
            claimed: false,
            source: false,
            scan: 0,
        }
    }
}

fn set_connection(rooms: &mut [Room], a: usize, d: usize, b: usize) {
    rooms[a].conn[d] = Some(b);
    rooms[b].conn[opposite(d)] = Some(a);
}

fn update_openings(r: &mut Room) {
    for i in 0..6 {
        r.open[i] = r.conn[i].is_some();
    }
}

/// `RoomDefinition.findSource`.
fn find_source(rooms: &mut [Room], i: usize, scan: i32) -> bool {
    if rooms[i].source {
        return true;
    }
    rooms[i].scan = scan;
    for d in 0..6 {
        if let Some(n) = rooms[i].conn[d]
            && rooms[i].open[d]
            && rooms[n].scan != scan
            && find_source(rooms, n, scan)
        {
            return true;
        }
    }
    false
}

/// Read-only view of a room during post processing.
#[derive(Clone, Copy)]
struct RoomRef<'a> {
    rooms: &'a [Room],
    i: usize,
}

impl<'a> RoomRef<'a> {
    fn r(&self) -> &'a Room {
        &self.rooms[self.i]
    }

    fn index(&self) -> i32 {
        self.r().index
    }

    fn conn(&self, d: usize) -> Option<RoomRef<'a>> {
        self.r().conn[d].map(|i| RoomRef {
            rooms: self.rooms,
            i,
        })
    }

    fn c(&self, d: usize) -> RoomRef<'a> {
        self.conn(d).expect("monument room connection")
    }

    fn open(&self, d: usize) -> bool {
        self.r().open[d]
    }

    fn count_openings(&self) -> i32 {
        self.r().open.iter().filter(|o| **o).count() as i32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Entry,
    Core,
    Simple,
    SimpleTop,
    DoubleX,
    DoubleXY,
    DoubleY,
    DoubleYZ,
    DoubleZ,
    Wing,
    Penthouse,
}

impl Kind {
    /// `StructurePieceType` id.
    #[allow(dead_code)]
    fn id(self) -> &'static str {
        match self {
            Kind::Entry => "minecraft:omentry",
            Kind::Core => "minecraft:omcr",
            Kind::Simple => "minecraft:omsimple",
            Kind::SimpleTop => "minecraft:omsimplet",
            Kind::DoubleX => "minecraft:omdxr",
            Kind::DoubleXY => "minecraft:omdxyr",
            Kind::DoubleY => "minecraft:omdyr",
            Kind::DoubleYZ => "minecraft:omdyzr",
            Kind::DoubleZ => "minecraft:omdzr",
            Kind::Wing => "minecraft:omwr",
            Kind::Penthouse => "minecraft:ompenthouse",
        }
    }
}

/// A room piece inside the building (`OceanMonumentPiece` subclasses).
#[derive(Debug, Clone)]
struct Child {
    kind: Kind,
    frame: Frame,
    /// Arena index of `roomDefinition` (unused by wings and the penthouse).
    room: usize,
    /// `mainDesign` of simple and wing rooms.
    design: i32,
}

/// `OceanMonumentPiece.makeBoundingBox(orientation, definition, w, h, d)`.
fn room_bb(dir: Dir, index: i32, w: i32, h: i32, d: i32) -> BoundingBox {
    let (rx, rz, ry) = (index % 5, index / 5 % 5, index / 25);
    let bb = Frame::make_bb(0, 0, 0, dir, w * 8, h * 4, d * 8);
    match dir {
        Dir::North => bb.moved(rx * 8, ry * 4, -(rz + d) * 8 + 1),
        Dir::South => bb.moved(rx * 8, ry * 4, rz * 8),
        Dir::West => bb.moved(-(rz + d) * 8 + 1, ry * 4, rx * 8),
        Dir::East => bb.moved(rz * 8, ry * 4, rx * 8),
    }
}

fn room_child(
    kind: Kind,
    dir: Dir,
    rooms: &[Room],
    room: usize,
    size: (i32, i32, i32),
    design: i32,
) -> Child {
    let bb = room_bb(dir, rooms[room].index, size.0, size.1, size.2);
    Child {
        kind,
        frame: Frame::new(bb, Some(dir), 1),
        room,
        design,
    }
}

#[derive(Debug, Clone, Copy)]
enum Fitter {
    DoubleXY,
    DoubleYZ,
    DoubleZ,
    DoubleX,
    DoubleY,
    SimpleTop,
    Simple,
}

const FITTERS: [Fitter; 7] = [
    Fitter::DoubleXY,
    Fitter::DoubleYZ,
    Fitter::DoubleZ,
    Fitter::DoubleX,
    Fitter::DoubleY,
    Fitter::SimpleTop,
    Fitter::Simple,
];

impl Fitter {
    fn fits(self, rooms: &[Room], i: usize) -> bool {
        let r = &rooms[i];
        let open_unclaimed = |r: &Room, d: usize| r.open[d] && !rooms[r.conn[d].unwrap()].claimed;
        match self {
            Fitter::DoubleX => open_unclaimed(r, EAST),
            Fitter::DoubleXY => {
                open_unclaimed(r, EAST)
                    && open_unclaimed(r, UP)
                    && open_unclaimed(&rooms[r.conn[EAST].unwrap()], UP)
            }
            Fitter::DoubleY => open_unclaimed(r, UP),
            Fitter::DoubleYZ => {
                open_unclaimed(r, NORTH)
                    && open_unclaimed(r, UP)
                    && open_unclaimed(&rooms[r.conn[NORTH].unwrap()], UP)
            }
            Fitter::DoubleZ => open_unclaimed(r, NORTH),
            Fitter::Simple => true,
            Fitter::SimpleTop => {
                !r.open[WEST] && !r.open[EAST] && !r.open[NORTH] && !r.open[SOUTH] && !r.open[UP]
            }
        }
    }

    fn create(
        self,
        dir: Dir,
        rooms: &mut [Room],
        i: usize,
        random: &mut dyn RandomSource,
    ) -> Child {
        let conn = |rooms: &[Room], i: usize, d: usize| rooms[i].conn[d].unwrap();
        match self {
            Fitter::DoubleX => {
                rooms[i].claimed = true;
                let e = conn(rooms, i, EAST);
                rooms[e].claimed = true;
                room_child(Kind::DoubleX, dir, rooms, i, (2, 1, 1), 0)
            }
            Fitter::DoubleXY => {
                rooms[i].claimed = true;
                let e = conn(rooms, i, EAST);
                let u = conn(rooms, i, UP);
                let eu = conn(rooms, e, UP);
                rooms[e].claimed = true;
                rooms[u].claimed = true;
                rooms[eu].claimed = true;
                room_child(Kind::DoubleXY, dir, rooms, i, (2, 2, 1), 0)
            }
            Fitter::DoubleY => {
                rooms[i].claimed = true;
                let u = conn(rooms, i, UP);
                rooms[u].claimed = true;
                room_child(Kind::DoubleY, dir, rooms, i, (1, 2, 1), 0)
            }
            Fitter::DoubleYZ => {
                rooms[i].claimed = true;
                let n = conn(rooms, i, NORTH);
                let u = conn(rooms, i, UP);
                let nu = conn(rooms, n, UP);
                rooms[n].claimed = true;
                rooms[u].claimed = true;
                rooms[nu].claimed = true;
                room_child(Kind::DoubleYZ, dir, rooms, i, (1, 2, 2), 0)
            }
            Fitter::DoubleZ => {
                let mut source = i;
                if !rooms[i].open[NORTH] || rooms[conn(rooms, i, NORTH)].claimed {
                    source = conn(rooms, i, SOUTH);
                }
                rooms[source].claimed = true;
                let n = conn(rooms, source, NORTH);
                rooms[n].claimed = true;
                room_child(Kind::DoubleZ, dir, rooms, source, (1, 1, 2), 0)
            }
            Fitter::Simple => {
                rooms[i].claimed = true;
                let design = random.next_int_bound(3);
                room_child(Kind::Simple, dir, rooms, i, (1, 1, 1), design)
            }
            Fitter::SimpleTop => {
                rooms[i].claimed = true;
                room_child(Kind::SimpleTop, dir, rooms, i, (1, 1, 1), 0)
            }
        }
    }
}

/// `MonumentBuilding`.
#[derive(Debug, Clone)]
struct Building {
    frame: Frame,
    rooms: Vec<Room>,
    children: Vec<Child>,
}

impl Building {
    fn new(random: &mut dyn RandomSource, west: i32, north: i32, dir: Dir) -> Building {
        let frame = Frame::new(
            Frame::make_bb(west, 39, north, dir, 58, 23, 58),
            Some(dir),
            0,
        );
        let mut rooms = Vec::new();
        let (order, source, core) = generate_room_graph(&mut rooms, random);
        rooms[source].claimed = true;
        let mut children = vec![
            room_child(Kind::Entry, dir, &rooms, source, (1, 1, 1), 0),
            room_child(Kind::Core, dir, &rooms, core, (2, 2, 2), 0),
        ];
        for &i in &order {
            if !rooms[i].claimed && rooms[i].index < 75 {
                for f in FITTERS {
                    if f.fits(&rooms, i) {
                        children.push(f.create(dir, &mut rooms, i, random));
                        break;
                    }
                }
            }
        }
        let offset = frame.world_pos(9, 0, 22);
        for c in &mut children {
            c.frame.bb = c.frame.bb.moved(offset.0, offset.1, offset.2);
        }
        let left = BoundingBox::from_corners(frame.world_pos(1, 1, 1), frame.world_pos(23, 8, 21));
        let right =
            BoundingBox::from_corners(frame.world_pos(34, 1, 1), frame.world_pos(56, 8, 21));
        let penthouse =
            BoundingBox::from_corners(frame.world_pos(22, 13, 22), frame.world_pos(35, 17, 35));
        let wing_random = random.next_int();
        children.push(Child {
            kind: Kind::Wing,
            frame: Frame::new(left, Some(dir), 1),
            room: 0,
            design: wing_random & 1,
        });
        children.push(Child {
            kind: Kind::Wing,
            frame: Frame::new(right, Some(dir), 1),
            room: 0,
            design: wing_random.wrapping_add(1) & 1,
        });
        children.push(Child {
            kind: Kind::Penthouse,
            frame: Frame::new(penthouse, Some(dir), 1),
            room: 0,
            design: 0,
        });
        Building {
            frame,
            rooms,
            children,
        }
    }
}

/// `MonumentBuilding.generateRoomGraph`: fills the arena and returns the room list order (shuffled
/// grid rooms, then roof, left wing and right wing), the source room and the core room.
fn generate_room_graph(
    rooms: &mut Vec<Room>,
    random: &mut dyn RandomSource,
) -> (Vec<usize>, usize, usize) {
    let mut grid: [Option<usize>; 75] = [None; 75];
    let add = |rooms: &mut Vec<Room>, grid: &mut [Option<usize>; 75], x: i32, y: i32, z: i32| {
        let pos = room_index(x, y, z);
        rooms.push(Room::new(pos));
        grid[pos as usize] = Some(rooms.len() - 1);
    };
    for x in 0..5 {
        for z in 0..4 {
            add(rooms, &mut grid, x, 0, z);
        }
    }
    for x in 0..5 {
        for z in 0..4 {
            add(rooms, &mut grid, x, 1, z);
        }
    }
    for x in 1..4 {
        for z in 0..2 {
            add(rooms, &mut grid, x, 2, z);
        }
    }
    let source = grid[SOURCE_INDEX as usize].unwrap();
    for x in 0..5 {
        for z in 0..5 {
            for y in 0..3 {
                let Some(a) = grid[room_index(x, y, z) as usize] else {
                    continue;
                };
                for (d, (sx, sy, sz)) in STEPS.iter().enumerate() {
                    let (nx, ny, nz) = (x + sx, y + sy, z + sz);
                    if (0..5).contains(&nx)
                        && (0..5).contains(&nz)
                        && (0..3).contains(&ny)
                        && let Some(b) = grid[room_index(nx, ny, nz) as usize]
                    {
                        if nz == z {
                            set_connection(rooms, a, d, b);
                        } else {
                            set_connection(rooms, a, opposite(d), b);
                        }
                    }
                }
            }
        }
    }
    rooms.push(Room::new(1003));
    let roof = rooms.len() - 1;
    rooms.push(Room::new(1001));
    let left = rooms.len() - 1;
    rooms.push(Room::new(1002));
    let right = rooms.len() - 1;
    set_connection(rooms, grid[TOP_CONNECT_INDEX as usize].unwrap(), UP, roof);
    set_connection(
        rooms,
        grid[LEFTWING_CONNECT_INDEX as usize].unwrap(),
        SOUTH,
        left,
    );
    set_connection(
        rooms,
        grid[RIGHTWING_CONNECT_INDEX as usize].unwrap(),
        SOUTH,
        right,
    );
    rooms[roof].claimed = true;
    rooms[left].claimed = true;
    rooms[right].claimed = true;
    rooms[source].source = true;
    let core = grid[room_index(random.next_int_bound(4), 0, 2) as usize].unwrap();
    let c = |rooms: &[Room], i: usize, d: usize| rooms[i].conn[d].unwrap();
    let e = c(rooms, core, EAST);
    let n = c(rooms, core, NORTH);
    let en = c(rooms, e, NORTH);
    let u = c(rooms, core, UP);
    let eu = c(rooms, e, UP);
    let nu = c(rooms, n, UP);
    let enu = c(rooms, en, UP);
    for i in [core, e, n, en, u, eu, nu, enu] {
        rooms[i].claimed = true;
    }
    let mut defs: Vec<usize> = Vec::new();
    for i in grid.iter().flatten() {
        update_openings(&mut rooms[*i]);
        defs.push(*i);
    }
    update_openings(&mut rooms[roof]);
    // Util.shuffle
    let mut k = defs.len();
    while k > 1 {
        let j = random.next_int_bound(k as i32) as usize;
        defs.swap(k - 1, j);
        k -= 1;
    }
    let mut scan_index = 1;
    for &i in &defs {
        let mut close = 0;
        let mut attempts = 0;
        while close < 2 && attempts < 5 {
            attempts += 1;
            let f = random.next_int_bound(6) as usize;
            if rooms[i].open[f] {
                let of = opposite(f);
                let n = rooms[i].conn[f].unwrap();
                rooms[i].open[f] = false;
                rooms[n].open[of] = false;
                let a = find_source(rooms, i, scan_index);
                scan_index += 1;
                let ok = a && {
                    let b = find_source(rooms, n, scan_index);
                    scan_index += 1;
                    b
                };
                if ok {
                    close += 1;
                } else {
                    rooms[i].open[f] = true;
                    rooms[n].open[of] = true;
                }
            }
        }
    }
    defs.push(roof);
    defs.push(left);
    defs.push(right);
    (defs, source, core)
}

impl LegacyPiece for Building {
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
        post_building(w);
        let saved = w.frame.clone();
        for c in &self.children {
            if !c.frame.bb.intersects(&w.chunk) {
                continue;
            }
            w.frame = c.frame.clone();
            let rd = RoomRef {
                rooms: &self.rooms,
                i: c.room,
            };
            match c.kind {
                Kind::Entry => post_entry(w, random, rd, c.design),
                Kind::Core => post_core(w, random, rd, c.design),
                Kind::Simple => post_simple(w, random, rd, c.design),
                Kind::SimpleTop => post_simpletop(w, random, rd, c.design),
                Kind::DoubleX => post_dx(w, random, rd, c.design),
                Kind::DoubleXY => post_dxy(w, random, rd, c.design),
                Kind::DoubleY => post_dy(w, random, rd, c.design),
                Kind::DoubleYZ => post_dyz(w, random, rd, c.design),
                Kind::DoubleZ => post_dz(w, random, rd, c.design),
                Kind::Wing => post_wing(w, random, rd, c.design),
                Kind::Penthouse => post_pent(w, random, rd, c.design),
            }
        }
        w.frame = saved;
    }
}

/// `OceanMonumentStructure.generatePieces`: the start random picks the orientation, then the
/// building consumes it for the room graph, the room designs and the wing designs. The building
/// does not depend on the generation stub (it always sits at y 39).
pub fn pieces(
    _g: &VanillaGenerator,
    _def: &StructureDef,
    _stub: Pos,
    cx: i32,
    cz: i32,
    random: &mut WorldgenRandom,
) -> Option<Vec<Piece>> {
    let (west, north) = ((cx << 4) - 29, (cz << 4) - 29);
    let dir = Dir::random(random);
    let b = Building::new(random, west, north, dir);
    Some(vec![into_piece("minecraft:omb", Box::new(b))])
}

fn sea_level(w: &Writer) -> i32 {
    w.region.sea_level
}

/// `FILL_KEEP`: ice, packed ice, blue ice and water (any state).
fn fill_keep(s: u16) -> bool {
    matches!(
        bd::name(BlockState(u32::from(s))),
        Some("minecraft:ice" | "minecraft:packed_ice" | "minecraft:blue_ice" | "minecraft:water")
    )
}

/// `generateWaterBox`: water below sea level, air at or above it (an existing water source is
/// kept as is; ice and water are never touched).
fn water_box(w: &mut Writer, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32) {
    let water = palette().water;
    let sea = sea_level(w);
    for y in y0..=y1 {
        for x in x0..=x1 {
            for z in z0..=z1 {
                let b = w.get_block(x, y, z);
                if !fill_keep(b) {
                    if w.frame.world_y(y) >= sea && b != water {
                        w.place_block(0, x, y, z);
                    } else {
                        w.place_block(water, x, y, z);
                    }
                }
            }
        }
    }
}

/// `generateBoxOnFillOnly`: replaces only the default water state.
#[allow(clippy::too_many_arguments)]
fn fill_only(w: &mut Writer, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, target: u16) {
    let water = palette().water;
    for y in y0..=y1 {
        for x in x0..=x1 {
            for z in z0..=z1 {
                if w.get_block(x, y, z) == water {
                    w.place_block(target, x, y, z);
                }
            }
        }
    }
}

/// `generateDefaultFloor`.
fn default_floor(w: &mut Writer, xo: i32, zo: i32, down_opening: bool) {
    let (g, l) = (gray(), light());
    if down_opening {
        w.generate_box(xo, 0, zo, xo + 2, 0, zo + 7, g, g, false);
        w.generate_box(xo + 5, 0, zo, xo + 7, 0, zo + 7, g, g, false);
        w.generate_box(xo + 3, 0, zo, xo + 4, 0, zo + 2, g, g, false);
        w.generate_box(xo + 3, 0, zo + 5, xo + 4, 0, zo + 7, g, g, false);
        w.generate_box(xo + 3, 0, zo + 2, xo + 4, 0, zo + 2, l, l, false);
        w.generate_box(xo + 3, 0, zo + 5, xo + 4, 0, zo + 5, l, l, false);
        w.generate_box(xo + 2, 0, zo + 3, xo + 2, 0, zo + 4, l, l, false);
        w.generate_box(xo + 5, 0, zo + 3, xo + 5, 0, zo + 4, l, l, false);
    } else {
        w.generate_box(xo, 0, zo, xo + 7, 0, zo + 7, g, g, false);
    }
}

/// `chunkIntersects`.
fn chunk_intersects(w: &Writer, x0: i32, z0: i32, x1: i32, z1: i32) -> bool {
    let f = &w.frame;
    let (wx0, wz0, wx1, wz1) = (
        f.world_x(x0, z0),
        f.world_z(x0, z0),
        f.world_x(x1, z1),
        f.world_z(x1, z1),
    );
    w.chunk
        .intersects_xz(wx0.min(wx1), wz0.min(wz1), wx0.max(wx1), wz0.max(wz1))
}

/// `spawnElder`: adds a persistent elder guardian at the centre of this block when it is inside
/// the chunk box.
fn spawn_elder(w: &mut Writer, x: i32, y: i32, z: i32) {
    let p = w.world_pos(x, y, z);
    if !w.chunk.contains(p.0, p.1, p.2) {
        return;
    }
    let at = (f64::from(p.0) + 0.5, f64::from(p.1), f64::from(p.2) + 0.5);
    let guardian = super::entities::mob(w.region, "minecraft:elder_guardian", at, 0.0, 80.0, true);
    super::entities::add_fresh(w.region, guardian);
}

// ------------------------------------------------------------------ piece bodies (postProcess)

fn post_building(w: &mut Writer) {
    let water_height = sea_level(w).max(64) - w.frame.bb.min_y;
    water_box(w, 0, 0, 0, 58, water_height, 58);
    generate_wing(w, false, 0);
    generate_wing(w, true, 33);
    generate_entrance_archs(w);
    generate_entrance_wall(w);
    generate_roof_piece(w);
    generate_lower_wall(w);
    generate_middle_wall(w);
    generate_upper_wall(w);

    for pillar_x in 0..7 {
        let mut pillar_z = 0;

        while pillar_z < 7 {
            if pillar_z == 0 && pillar_x == 3 {
                pillar_z = 6;
            }

            let bx = pillar_x * 9;
            let bz = pillar_z * 9;

            for dx in 0..4 {
                for d in 0..4 {
                    w.place_block(light(), bx + dx, 0, bz + d);
                    w.fill_column_down(light(), bx + dx, -1, bz + d);
                }
            }

            if pillar_x != 0 && pillar_x != 6 {
                pillar_z += 6;
            } else {
                pillar_z += 1;
            }
        }
    }

    for i in 0..5 {
        water_box(w, -1 - i, i * 2, -1 - i, -1 - i, 23, 58 + i);
        water_box(w, 58 + i, i * 2, -1 - i, 58 + i, 23, 58 + i);
        water_box(w, -i, i * 2, -1 - i, 57 + i, 23, -1 - i);
        water_box(w, -i, i * 2, 58 + i, 57 + i, 23, 58 + i);
    }
}

fn generate_wing(w: &mut Writer, is_flipped: bool, xoff: i32) {
    if chunk_intersects(w, xoff, 0, xoff + 23, 20) {
        w.generate_box(xoff, 0, 0, xoff + 24, 0, 20, gray(), gray(), false);
        water_box(w, xoff, 1, 0, xoff + 24, 10, 20);

        for i in 0..4 {
            w.generate_box(
                xoff + i,
                i + 1,
                i,
                xoff + i,
                i + 1,
                20,
                light(),
                light(),
                false,
            );
            w.generate_box(
                xoff + i + 7,
                i + 5,
                i + 7,
                xoff + i + 7,
                i + 5,
                20,
                light(),
                light(),
                false,
            );
            w.generate_box(
                xoff + 17 - i,
                i + 5,
                i + 7,
                xoff + 17 - i,
                i + 5,
                20,
                light(),
                light(),
                false,
            );
            w.generate_box(
                xoff + 24 - i,
                i + 1,
                i,
                xoff + 24 - i,
                i + 1,
                20,
                light(),
                light(),
                false,
            );
            w.generate_box(
                xoff + i + 1,
                i + 1,
                i,
                xoff + 23 - i,
                i + 1,
                i,
                light(),
                light(),
                false,
            );
            w.generate_box(
                xoff + i + 8,
                i + 5,
                i + 7,
                xoff + 16 - i,
                i + 5,
                i + 7,
                light(),
                light(),
                false,
            );
        }

        w.generate_box(xoff + 4, 4, 4, xoff + 6, 4, 20, gray(), gray(), false);
        w.generate_box(xoff + 7, 4, 4, xoff + 17, 4, 6, gray(), gray(), false);
        w.generate_box(xoff + 18, 4, 4, xoff + 20, 4, 20, gray(), gray(), false);
        w.generate_box(xoff + 11, 8, 11, xoff + 13, 8, 20, gray(), gray(), false);
        w.place_block(light(), xoff + 12, 9, 12);
        w.place_block(light(), xoff + 12, 9, 15);
        w.place_block(light(), xoff + 12, 9, 18);
        let left_pos = xoff + if is_flipped { 19 } else { 5 };
        let right_pos = xoff + if is_flipped { 5 } else { 19 };

        for z in (5..=20).rev().step_by(3) {
            w.place_block(light(), left_pos, 5, z);
        }

        for z in (7..=19).rev().step_by(3) {
            w.place_block(light(), right_pos, 5, z);
        }

        for i in 0..4 {
            let pos = if is_flipped {
                xoff + 24 - (17 - i * 3)
            } else {
                xoff + 17 - i * 3
            };
            w.place_block(light(), pos, 5, 5);
        }

        w.place_block(light(), right_pos, 5, 5);
        w.generate_box(xoff + 11, 1, 12, xoff + 13, 7, 12, gray(), gray(), false);
        w.generate_box(xoff + 12, 1, 11, xoff + 12, 7, 13, gray(), gray(), false);
    }
}

fn generate_entrance_archs(w: &mut Writer) {
    if chunk_intersects(w, 22, 5, 35, 17) {
        water_box(w, 25, 0, 0, 32, 8, 20);

        for i in 0..4 {
            w.generate_box(24, 2, 5 + i * 4, 24, 4, 5 + i * 4, light(), light(), false);
            w.generate_box(22, 4, 5 + i * 4, 23, 4, 5 + i * 4, light(), light(), false);
            w.place_block(light(), 25, 5, 5 + i * 4);
            w.place_block(light(), 26, 6, 5 + i * 4);
            w.place_block(lamp(), 26, 5, 5 + i * 4);
            w.generate_box(33, 2, 5 + i * 4, 33, 4, 5 + i * 4, light(), light(), false);
            w.generate_box(34, 4, 5 + i * 4, 35, 4, 5 + i * 4, light(), light(), false);
            w.place_block(light(), 32, 5, 5 + i * 4);
            w.place_block(light(), 31, 6, 5 + i * 4);
            w.place_block(lamp(), 31, 5, 5 + i * 4);
            w.generate_box(27, 6, 5 + i * 4, 30, 6, 5 + i * 4, gray(), gray(), false);
        }
    }
}

fn generate_entrance_wall(w: &mut Writer) {
    if chunk_intersects(w, 15, 20, 42, 21) {
        w.generate_box(15, 0, 21, 42, 0, 21, gray(), gray(), false);
        water_box(w, 26, 1, 21, 31, 3, 21);
        w.generate_box(21, 12, 21, 36, 12, 21, gray(), gray(), false);
        w.generate_box(17, 11, 21, 40, 11, 21, gray(), gray(), false);
        w.generate_box(16, 10, 21, 41, 10, 21, gray(), gray(), false);
        w.generate_box(15, 7, 21, 42, 9, 21, gray(), gray(), false);
        w.generate_box(16, 6, 21, 41, 6, 21, gray(), gray(), false);
        w.generate_box(17, 5, 21, 40, 5, 21, gray(), gray(), false);
        w.generate_box(21, 4, 21, 36, 4, 21, gray(), gray(), false);
        w.generate_box(22, 3, 21, 26, 3, 21, gray(), gray(), false);
        w.generate_box(31, 3, 21, 35, 3, 21, gray(), gray(), false);
        w.generate_box(23, 2, 21, 25, 2, 21, gray(), gray(), false);
        w.generate_box(32, 2, 21, 34, 2, 21, gray(), gray(), false);
        w.generate_box(28, 4, 20, 29, 4, 21, light(), light(), false);
        w.place_block(light(), 27, 3, 21);
        w.place_block(light(), 30, 3, 21);
        w.place_block(light(), 26, 2, 21);
        w.place_block(light(), 31, 2, 21);
        w.place_block(light(), 25, 1, 21);
        w.place_block(light(), 32, 1, 21);

        for i in 0..7 {
            w.place_block(black(), 28 - i, 6 + i, 21);
            w.place_block(black(), 29 + i, 6 + i, 21);
        }

        for i in 0..4 {
            w.place_block(black(), 28 - i, 9 + i, 21);
            w.place_block(black(), 29 + i, 9 + i, 21);
        }

        w.place_block(black(), 28, 12, 21);
        w.place_block(black(), 29, 12, 21);

        for i in 0..3 {
            w.place_block(black(), 22 - i * 2, 8, 21);
            w.place_block(black(), 22 - i * 2, 9, 21);
            w.place_block(black(), 35 + i * 2, 8, 21);
            w.place_block(black(), 35 + i * 2, 9, 21);
        }

        water_box(w, 15, 13, 21, 42, 15, 21);
        water_box(w, 15, 1, 21, 15, 6, 21);
        water_box(w, 16, 1, 21, 16, 5, 21);
        water_box(w, 17, 1, 21, 20, 4, 21);
        water_box(w, 21, 1, 21, 21, 3, 21);
        water_box(w, 22, 1, 21, 22, 2, 21);
        water_box(w, 23, 1, 21, 24, 1, 21);
        water_box(w, 42, 1, 21, 42, 6, 21);
        water_box(w, 41, 1, 21, 41, 5, 21);
        water_box(w, 37, 1, 21, 40, 4, 21);
        water_box(w, 36, 1, 21, 36, 3, 21);
        water_box(w, 33, 1, 21, 34, 1, 21);
        water_box(w, 35, 1, 21, 35, 2, 21);
    }
}

fn generate_roof_piece(w: &mut Writer) {
    if chunk_intersects(w, 21, 21, 36, 36) {
        w.generate_box(21, 0, 22, 36, 0, 36, gray(), gray(), false);
        water_box(w, 21, 1, 22, 36, 23, 36);

        for i in 0..4 {
            w.generate_box(
                21 + i,
                13 + i,
                21 + i,
                36 - i,
                13 + i,
                21 + i,
                light(),
                light(),
                false,
            );
            w.generate_box(
                21 + i,
                13 + i,
                36 - i,
                36 - i,
                13 + i,
                36 - i,
                light(),
                light(),
                false,
            );
            w.generate_box(
                21 + i,
                13 + i,
                22 + i,
                21 + i,
                13 + i,
                35 - i,
                light(),
                light(),
                false,
            );
            w.generate_box(
                36 - i,
                13 + i,
                22 + i,
                36 - i,
                13 + i,
                35 - i,
                light(),
                light(),
                false,
            );
        }

        w.generate_box(25, 16, 25, 32, 16, 32, gray(), gray(), false);
        w.generate_box(25, 17, 25, 25, 19, 25, light(), light(), false);
        w.generate_box(32, 17, 25, 32, 19, 25, light(), light(), false);
        w.generate_box(25, 17, 32, 25, 19, 32, light(), light(), false);
        w.generate_box(32, 17, 32, 32, 19, 32, light(), light(), false);
        w.place_block(light(), 26, 20, 26);
        w.place_block(light(), 27, 21, 27);
        w.place_block(lamp(), 27, 20, 27);
        w.place_block(light(), 26, 20, 31);
        w.place_block(light(), 27, 21, 30);
        w.place_block(lamp(), 27, 20, 30);
        w.place_block(light(), 31, 20, 31);
        w.place_block(light(), 30, 21, 30);
        w.place_block(lamp(), 30, 20, 30);
        w.place_block(light(), 31, 20, 26);
        w.place_block(light(), 30, 21, 27);
        w.place_block(lamp(), 30, 20, 27);
        w.generate_box(28, 21, 27, 29, 21, 27, gray(), gray(), false);
        w.generate_box(27, 21, 28, 27, 21, 29, gray(), gray(), false);
        w.generate_box(28, 21, 30, 29, 21, 30, gray(), gray(), false);
        w.generate_box(30, 21, 28, 30, 21, 29, gray(), gray(), false);
    }
}

fn generate_lower_wall(w: &mut Writer) {
    if chunk_intersects(w, 0, 21, 6, 58) {
        w.generate_box(0, 0, 21, 6, 0, 57, gray(), gray(), false);
        water_box(w, 0, 1, 21, 6, 7, 57);
        w.generate_box(4, 4, 21, 6, 4, 53, gray(), gray(), false);

        for i in 0..4 {
            w.generate_box(i, i + 1, 21, i, i + 1, 57 - i, light(), light(), false);
        }

        for z in (23..53).step_by(3) {
            w.place_block(light(), 5, 5, z);
        }

        w.place_block(light(), 5, 5, 52);

        for i in 0..4 {
            w.generate_box(i, i + 1, 21, i, i + 1, 57 - i, light(), light(), false);
        }

        w.generate_box(4, 1, 52, 6, 3, 52, gray(), gray(), false);
        w.generate_box(5, 1, 51, 5, 3, 53, gray(), gray(), false);
    }

    if chunk_intersects(w, 51, 21, 58, 58) {
        w.generate_box(51, 0, 21, 57, 0, 57, gray(), gray(), false);
        water_box(w, 51, 1, 21, 57, 7, 57);
        w.generate_box(51, 4, 21, 53, 4, 53, gray(), gray(), false);

        for i in 0..4 {
            w.generate_box(
                57 - i,
                i + 1,
                21,
                57 - i,
                i + 1,
                57 - i,
                light(),
                light(),
                false,
            );
        }

        for z in (23..53).step_by(3) {
            w.place_block(light(), 52, 5, z);
        }

        w.place_block(light(), 52, 5, 52);
        w.generate_box(51, 1, 52, 53, 3, 52, gray(), gray(), false);
        w.generate_box(52, 1, 51, 52, 3, 53, gray(), gray(), false);
    }

    if chunk_intersects(w, 0, 51, 57, 57) {
        w.generate_box(7, 0, 51, 50, 0, 57, gray(), gray(), false);
        water_box(w, 7, 1, 51, 50, 10, 57);

        for i in 0..4 {
            w.generate_box(
                i + 1,
                i + 1,
                57 - i,
                56 - i,
                i + 1,
                57 - i,
                light(),
                light(),
                false,
            );
        }
    }
}

fn generate_middle_wall(w: &mut Writer) {
    if chunk_intersects(w, 7, 21, 13, 50) {
        w.generate_box(7, 0, 21, 13, 0, 50, gray(), gray(), false);
        water_box(w, 7, 1, 21, 13, 10, 50);
        w.generate_box(11, 8, 21, 13, 8, 53, gray(), gray(), false);

        for i in 0..4 {
            w.generate_box(i + 7, i + 5, 21, i + 7, i + 5, 54, light(), light(), false);
        }

        for z in (21..=45).step_by(3) {
            w.place_block(light(), 12, 9, z);
        }
    }

    if chunk_intersects(w, 44, 21, 50, 54) {
        w.generate_box(44, 0, 21, 50, 0, 50, gray(), gray(), false);
        water_box(w, 44, 1, 21, 50, 10, 50);
        w.generate_box(44, 8, 21, 46, 8, 53, gray(), gray(), false);

        for i in 0..4 {
            w.generate_box(
                50 - i,
                i + 5,
                21,
                50 - i,
                i + 5,
                54,
                light(),
                light(),
                false,
            );
        }

        for z in (21..=45).step_by(3) {
            w.place_block(light(), 45, 9, z);
        }
    }

    if chunk_intersects(w, 8, 44, 49, 54) {
        w.generate_box(14, 0, 44, 43, 0, 50, gray(), gray(), false);
        water_box(w, 14, 1, 44, 43, 10, 50);

        for x in (12..=45).step_by(3) {
            w.place_block(light(), x, 9, 45);
            w.place_block(light(), x, 9, 52);
            if x == 12 || x == 18 || x == 24 || x == 33 || x == 39 || x == 45 {
                w.place_block(light(), x, 9, 47);
                w.place_block(light(), x, 9, 50);
                w.place_block(light(), x, 10, 45);
                w.place_block(light(), x, 10, 46);
                w.place_block(light(), x, 10, 51);
                w.place_block(light(), x, 10, 52);
                w.place_block(light(), x, 11, 47);
                w.place_block(light(), x, 11, 50);
                w.place_block(light(), x, 12, 48);
                w.place_block(light(), x, 12, 49);
            }
        }

        for i in 0..3 {
            w.generate_box(8 + i, 5 + i, 54, 49 - i, 5 + i, 54, gray(), gray(), false);
        }

        w.generate_box(11, 8, 54, 46, 8, 54, light(), light(), false);
        w.generate_box(14, 8, 44, 43, 8, 53, gray(), gray(), false);
    }
}

fn generate_upper_wall(w: &mut Writer) {
    if chunk_intersects(w, 14, 21, 20, 43) {
        w.generate_box(14, 0, 21, 20, 0, 43, gray(), gray(), false);
        water_box(w, 14, 1, 22, 20, 14, 43);
        w.generate_box(18, 12, 22, 20, 12, 39, gray(), gray(), false);
        w.generate_box(18, 12, 21, 20, 12, 21, light(), light(), false);

        for i in 0..4 {
            w.generate_box(
                i + 14,
                i + 9,
                21,
                i + 14,
                i + 9,
                43 - i,
                light(),
                light(),
                false,
            );
        }

        for z in (23..=39).step_by(3) {
            w.place_block(light(), 19, 13, z);
        }
    }

    if chunk_intersects(w, 37, 21, 43, 43) {
        w.generate_box(37, 0, 21, 43, 0, 43, gray(), gray(), false);
        water_box(w, 37, 1, 22, 43, 14, 43);
        w.generate_box(37, 12, 22, 39, 12, 39, gray(), gray(), false);
        w.generate_box(37, 12, 21, 39, 12, 21, light(), light(), false);

        for i in 0..4 {
            w.generate_box(
                43 - i,
                i + 9,
                21,
                43 - i,
                i + 9,
                43 - i,
                light(),
                light(),
                false,
            );
        }

        for z in (23..=39).step_by(3) {
            w.place_block(light(), 38, 13, z);
        }
    }

    if chunk_intersects(w, 15, 37, 42, 43) {
        w.generate_box(21, 0, 37, 36, 0, 43, gray(), gray(), false);
        water_box(w, 21, 1, 37, 36, 14, 43);
        w.generate_box(21, 12, 37, 36, 12, 39, gray(), gray(), false);

        for i in 0..4 {
            w.generate_box(
                15 + i,
                i + 9,
                43 - i,
                42 - i,
                i + 9,
                43 - i,
                light(),
                light(),
                false,
            );
        }

        for x in (21..=36).step_by(3) {
            w.place_block(light(), x, 13, 38);
        }
    }
}

fn post_core(w: &mut Writer, _random: &mut dyn RandomSource, _rd: RoomRef, _design: i32) {
    fill_only(w, 1, 8, 0, 14, 8, 14, gray());
    let mut block = light();
    w.generate_box(0, 7, 0, 0, 7, 15, block, block, false);
    w.generate_box(15, 7, 0, 15, 7, 15, block, block, false);
    w.generate_box(1, 7, 0, 15, 7, 0, block, block, false);
    w.generate_box(1, 7, 15, 14, 7, 15, block, block, false);

    for yx in 1..=6 {
        block = light();
        if yx == 2 || yx == 6 {
            block = gray();
        }

        for x in (0..=15).step_by(15) {
            w.generate_box(x, yx, 0, x, yx, 1, block, block, false);
            w.generate_box(x, yx, 6, x, yx, 9, block, block, false);
            w.generate_box(x, yx, 14, x, yx, 15, block, block, false);
        }

        w.generate_box(1, yx, 0, 1, yx, 0, block, block, false);
        w.generate_box(6, yx, 0, 9, yx, 0, block, block, false);
        w.generate_box(14, yx, 0, 14, yx, 0, block, block, false);
        w.generate_box(1, yx, 15, 14, yx, 15, block, block, false);
    }

    w.generate_box(6, 3, 6, 9, 6, 9, black(), black(), false);
    w.generate_box(
        7,
        4,
        7,
        8,
        5,
        8,
        st("minecraft:gold_block"),
        st("minecraft:gold_block"),
        false,
    );

    for yx in (3..=6).step_by(3) {
        for x in (6..=9).step_by(3) {
            w.place_block(lamp(), x, yx, 6);
            w.place_block(lamp(), x, yx, 9);
        }
    }

    w.generate_box(5, 1, 6, 5, 2, 6, light(), light(), false);
    w.generate_box(5, 1, 9, 5, 2, 9, light(), light(), false);
    w.generate_box(10, 1, 6, 10, 2, 6, light(), light(), false);
    w.generate_box(10, 1, 9, 10, 2, 9, light(), light(), false);
    w.generate_box(6, 1, 5, 6, 2, 5, light(), light(), false);
    w.generate_box(9, 1, 5, 9, 2, 5, light(), light(), false);
    w.generate_box(6, 1, 10, 6, 2, 10, light(), light(), false);
    w.generate_box(9, 1, 10, 9, 2, 10, light(), light(), false);
    w.generate_box(5, 2, 5, 5, 6, 5, light(), light(), false);
    w.generate_box(5, 2, 10, 5, 6, 10, light(), light(), false);
    w.generate_box(10, 2, 5, 10, 6, 5, light(), light(), false);
    w.generate_box(10, 2, 10, 10, 6, 10, light(), light(), false);
    w.generate_box(5, 7, 1, 5, 7, 6, light(), light(), false);
    w.generate_box(10, 7, 1, 10, 7, 6, light(), light(), false);
    w.generate_box(5, 7, 9, 5, 7, 14, light(), light(), false);
    w.generate_box(10, 7, 9, 10, 7, 14, light(), light(), false);
    w.generate_box(1, 7, 5, 6, 7, 5, light(), light(), false);
    w.generate_box(1, 7, 10, 6, 7, 10, light(), light(), false);
    w.generate_box(9, 7, 5, 14, 7, 5, light(), light(), false);
    w.generate_box(9, 7, 10, 14, 7, 10, light(), light(), false);
    w.generate_box(2, 1, 2, 2, 1, 3, light(), light(), false);
    w.generate_box(3, 1, 2, 3, 1, 2, light(), light(), false);
    w.generate_box(13, 1, 2, 13, 1, 3, light(), light(), false);
    w.generate_box(12, 1, 2, 12, 1, 2, light(), light(), false);
    w.generate_box(2, 1, 12, 2, 1, 13, light(), light(), false);
    w.generate_box(3, 1, 13, 3, 1, 13, light(), light(), false);
    w.generate_box(13, 1, 12, 13, 1, 13, light(), light(), false);
    w.generate_box(12, 1, 13, 12, 1, 13, light(), light(), false);
}

fn post_dx(w: &mut Writer, _random: &mut dyn RandomSource, rd: RoomRef, _design: i32) {
    let east = rd.c(EAST);
    let west = rd;
    if rd.index() / 25 > 0 {
        default_floor(w, 8, 0, east.open(DOWN));
        default_floor(w, 0, 0, west.open(DOWN));
    }

    if west.conn(UP).is_none() {
        fill_only(w, 1, 4, 1, 7, 4, 6, gray());
    }

    if east.conn(UP).is_none() {
        fill_only(w, 8, 4, 1, 14, 4, 6, gray());
    }

    w.generate_box(0, 3, 0, 0, 3, 7, light(), light(), false);
    w.generate_box(15, 3, 0, 15, 3, 7, light(), light(), false);
    w.generate_box(1, 3, 0, 15, 3, 0, light(), light(), false);
    w.generate_box(1, 3, 7, 14, 3, 7, light(), light(), false);
    w.generate_box(0, 2, 0, 0, 2, 7, gray(), gray(), false);
    w.generate_box(15, 2, 0, 15, 2, 7, gray(), gray(), false);
    w.generate_box(1, 2, 0, 15, 2, 0, gray(), gray(), false);
    w.generate_box(1, 2, 7, 14, 2, 7, gray(), gray(), false);
    w.generate_box(0, 1, 0, 0, 1, 7, light(), light(), false);
    w.generate_box(15, 1, 0, 15, 1, 7, light(), light(), false);
    w.generate_box(1, 1, 0, 15, 1, 0, light(), light(), false);
    w.generate_box(1, 1, 7, 14, 1, 7, light(), light(), false);
    w.generate_box(5, 1, 0, 10, 1, 4, light(), light(), false);
    w.generate_box(6, 2, 0, 9, 2, 3, gray(), gray(), false);
    w.generate_box(5, 3, 0, 10, 3, 4, light(), light(), false);
    w.place_block(lamp(), 6, 2, 3);
    w.place_block(lamp(), 9, 2, 3);
    if west.open(SOUTH) {
        water_box(w, 3, 1, 0, 4, 2, 0);
    }

    if west.open(NORTH) {
        water_box(w, 3, 1, 7, 4, 2, 7);
    }

    if west.open(WEST) {
        water_box(w, 0, 1, 3, 0, 2, 4);
    }

    if east.open(SOUTH) {
        water_box(w, 11, 1, 0, 12, 2, 0);
    }

    if east.open(NORTH) {
        water_box(w, 11, 1, 7, 12, 2, 7);
    }

    if east.open(EAST) {
        water_box(w, 15, 1, 3, 15, 2, 4);
    }
}

fn post_dxy(w: &mut Writer, _random: &mut dyn RandomSource, rd: RoomRef, _design: i32) {
    let east = rd.c(EAST);
    let west = rd;
    let west_up = west.c(UP);
    let east_up = east.c(UP);
    if rd.index() / 25 > 0 {
        default_floor(w, 8, 0, east.open(DOWN));
        default_floor(w, 0, 0, west.open(DOWN));
    }

    if west_up.conn(UP).is_none() {
        fill_only(w, 1, 8, 1, 7, 8, 6, gray());
    }

    if east_up.conn(UP).is_none() {
        fill_only(w, 8, 8, 1, 14, 8, 6, gray());
    }

    for y in 1..=7 {
        let mut block = light();
        if y == 2 || y == 6 {
            block = gray();
        }

        w.generate_box(0, y, 0, 0, y, 7, block, block, false);
        w.generate_box(15, y, 0, 15, y, 7, block, block, false);
        w.generate_box(1, y, 0, 15, y, 0, block, block, false);
        w.generate_box(1, y, 7, 14, y, 7, block, block, false);
    }

    w.generate_box(2, 1, 3, 2, 7, 4, light(), light(), false);
    w.generate_box(3, 1, 2, 4, 7, 2, light(), light(), false);
    w.generate_box(3, 1, 5, 4, 7, 5, light(), light(), false);
    w.generate_box(13, 1, 3, 13, 7, 4, light(), light(), false);
    w.generate_box(11, 1, 2, 12, 7, 2, light(), light(), false);
    w.generate_box(11, 1, 5, 12, 7, 5, light(), light(), false);
    w.generate_box(5, 1, 3, 5, 3, 4, light(), light(), false);
    w.generate_box(10, 1, 3, 10, 3, 4, light(), light(), false);
    w.generate_box(5, 7, 2, 10, 7, 5, light(), light(), false);
    w.generate_box(5, 5, 2, 5, 7, 2, light(), light(), false);
    w.generate_box(10, 5, 2, 10, 7, 2, light(), light(), false);
    w.generate_box(5, 5, 5, 5, 7, 5, light(), light(), false);
    w.generate_box(10, 5, 5, 10, 7, 5, light(), light(), false);
    w.place_block(light(), 6, 6, 2);
    w.place_block(light(), 9, 6, 2);
    w.place_block(light(), 6, 6, 5);
    w.place_block(light(), 9, 6, 5);
    w.generate_box(5, 4, 3, 6, 4, 4, light(), light(), false);
    w.generate_box(9, 4, 3, 10, 4, 4, light(), light(), false);
    w.place_block(lamp(), 5, 4, 2);
    w.place_block(lamp(), 5, 4, 5);
    w.place_block(lamp(), 10, 4, 2);
    w.place_block(lamp(), 10, 4, 5);
    if west.open(SOUTH) {
        water_box(w, 3, 1, 0, 4, 2, 0);
    }

    if west.open(NORTH) {
        water_box(w, 3, 1, 7, 4, 2, 7);
    }

    if west.open(WEST) {
        water_box(w, 0, 1, 3, 0, 2, 4);
    }

    if east.open(SOUTH) {
        water_box(w, 11, 1, 0, 12, 2, 0);
    }

    if east.open(NORTH) {
        water_box(w, 11, 1, 7, 12, 2, 7);
    }

    if east.open(EAST) {
        water_box(w, 15, 1, 3, 15, 2, 4);
    }

    if west_up.open(SOUTH) {
        water_box(w, 3, 5, 0, 4, 6, 0);
    }

    if west_up.open(NORTH) {
        water_box(w, 3, 5, 7, 4, 6, 7);
    }

    if west_up.open(WEST) {
        water_box(w, 0, 5, 3, 0, 6, 4);
    }

    if east_up.open(SOUTH) {
        water_box(w, 11, 5, 0, 12, 6, 0);
    }

    if east_up.open(NORTH) {
        water_box(w, 11, 5, 7, 12, 6, 7);
    }

    if east_up.open(EAST) {
        water_box(w, 15, 5, 3, 15, 6, 4);
    }
}

fn post_dy(w: &mut Writer, _random: &mut dyn RandomSource, rd: RoomRef, _design: i32) {
    if rd.index() / 25 > 0 {
        default_floor(w, 0, 0, rd.open(DOWN));
    }

    let above = rd.c(UP);
    if above.conn(UP).is_none() {
        fill_only(w, 1, 8, 1, 6, 8, 6, gray());
    }

    w.generate_box(0, 4, 0, 0, 4, 7, light(), light(), false);
    w.generate_box(7, 4, 0, 7, 4, 7, light(), light(), false);
    w.generate_box(1, 4, 0, 6, 4, 0, light(), light(), false);
    w.generate_box(1, 4, 7, 6, 4, 7, light(), light(), false);
    w.generate_box(2, 4, 1, 2, 4, 2, light(), light(), false);
    w.generate_box(1, 4, 2, 1, 4, 2, light(), light(), false);
    w.generate_box(5, 4, 1, 5, 4, 2, light(), light(), false);
    w.generate_box(6, 4, 2, 6, 4, 2, light(), light(), false);
    w.generate_box(2, 4, 5, 2, 4, 6, light(), light(), false);
    w.generate_box(1, 4, 5, 1, 4, 5, light(), light(), false);
    w.generate_box(5, 4, 5, 5, 4, 6, light(), light(), false);
    w.generate_box(6, 4, 5, 6, 4, 5, light(), light(), false);
    let mut definition = rd;

    for y in (1..=5).step_by(4) {
        let z = 0;
        if definition.open(SOUTH) {
            w.generate_box(2, y, z, 2, y + 2, z, light(), light(), false);
            w.generate_box(5, y, z, 5, y + 2, z, light(), light(), false);
            w.generate_box(3, y + 2, z, 4, y + 2, z, light(), light(), false);
        } else {
            w.generate_box(0, y, z, 7, y + 2, z, light(), light(), false);
            w.generate_box(0, y + 1, z, 7, y + 1, z, gray(), gray(), false);
        }

        let z1 = 7;
        if definition.open(NORTH) {
            w.generate_box(2, y, z1, 2, y + 2, z1, light(), light(), false);
            w.generate_box(5, y, z1, 5, y + 2, z1, light(), light(), false);
            w.generate_box(3, y + 2, z1, 4, y + 2, z1, light(), light(), false);
        } else {
            w.generate_box(0, y, z1, 7, y + 2, z1, light(), light(), false);
            w.generate_box(0, y + 1, z1, 7, y + 1, z1, gray(), gray(), false);
        }

        let x = 0;
        if definition.open(WEST) {
            w.generate_box(x, y, 2, x, y + 2, 2, light(), light(), false);
            w.generate_box(x, y, 5, x, y + 2, 5, light(), light(), false);
            w.generate_box(x, y + 2, 3, x, y + 2, 4, light(), light(), false);
        } else {
            w.generate_box(x, y, 0, x, y + 2, 7, light(), light(), false);
            w.generate_box(x, y + 1, 0, x, y + 1, 7, gray(), gray(), false);
        }

        let x1 = 7;
        if definition.open(EAST) {
            w.generate_box(x1, y, 2, x1, y + 2, 2, light(), light(), false);
            w.generate_box(x1, y, 5, x1, y + 2, 5, light(), light(), false);
            w.generate_box(x1, y + 2, 3, x1, y + 2, 4, light(), light(), false);
        } else {
            w.generate_box(x1, y, 0, x1, y + 2, 7, light(), light(), false);
            w.generate_box(x1, y + 1, 0, x1, y + 1, 7, gray(), gray(), false);
        }

        definition = above;
    }
}

fn post_dyz(w: &mut Writer, _random: &mut dyn RandomSource, rd: RoomRef, _design: i32) {
    let north = rd.c(NORTH);
    let south = rd;
    let north_up = north.c(UP);
    let south_up = south.c(UP);
    if rd.index() / 25 > 0 {
        default_floor(w, 0, 8, north.open(DOWN));
        default_floor(w, 0, 0, south.open(DOWN));
    }

    if south_up.conn(UP).is_none() {
        fill_only(w, 1, 8, 1, 6, 8, 7, gray());
    }

    if north_up.conn(UP).is_none() {
        fill_only(w, 1, 8, 8, 6, 8, 14, gray());
    }

    for y in 1..=7 {
        let mut block = light();
        if y == 2 || y == 6 {
            block = gray();
        }

        w.generate_box(0, y, 0, 0, y, 15, block, block, false);
        w.generate_box(7, y, 0, 7, y, 15, block, block, false);
        w.generate_box(1, y, 0, 6, y, 0, block, block, false);
        w.generate_box(1, y, 15, 6, y, 15, block, block, false);
    }

    for y in 1..=7 {
        let mut block = black();
        if y == 2 || y == 6 {
            block = lamp();
        }

        w.generate_box(3, y, 7, 4, y, 8, block, block, false);
    }

    if south.open(SOUTH) {
        water_box(w, 3, 1, 0, 4, 2, 0);
    }

    if south.open(EAST) {
        water_box(w, 7, 1, 3, 7, 2, 4);
    }

    if south.open(WEST) {
        water_box(w, 0, 1, 3, 0, 2, 4);
    }

    if north.open(NORTH) {
        water_box(w, 3, 1, 15, 4, 2, 15);
    }

    if north.open(WEST) {
        water_box(w, 0, 1, 11, 0, 2, 12);
    }

    if north.open(EAST) {
        water_box(w, 7, 1, 11, 7, 2, 12);
    }

    if south_up.open(SOUTH) {
        water_box(w, 3, 5, 0, 4, 6, 0);
    }

    if south_up.open(EAST) {
        water_box(w, 7, 5, 3, 7, 6, 4);
        w.generate_box(5, 4, 2, 6, 4, 5, light(), light(), false);
        w.generate_box(6, 1, 2, 6, 3, 2, light(), light(), false);
        w.generate_box(6, 1, 5, 6, 3, 5, light(), light(), false);
    }

    if south_up.open(WEST) {
        water_box(w, 0, 5, 3, 0, 6, 4);
        w.generate_box(1, 4, 2, 2, 4, 5, light(), light(), false);
        w.generate_box(1, 1, 2, 1, 3, 2, light(), light(), false);
        w.generate_box(1, 1, 5, 1, 3, 5, light(), light(), false);
    }

    if north_up.open(NORTH) {
        water_box(w, 3, 5, 15, 4, 6, 15);
    }

    if north_up.open(WEST) {
        water_box(w, 0, 5, 11, 0, 6, 12);
        w.generate_box(1, 4, 10, 2, 4, 13, light(), light(), false);
        w.generate_box(1, 1, 10, 1, 3, 10, light(), light(), false);
        w.generate_box(1, 1, 13, 1, 3, 13, light(), light(), false);
    }

    if north_up.open(EAST) {
        water_box(w, 7, 5, 11, 7, 6, 12);
        w.generate_box(5, 4, 10, 6, 4, 13, light(), light(), false);
        w.generate_box(6, 1, 10, 6, 3, 10, light(), light(), false);
        w.generate_box(6, 1, 13, 6, 3, 13, light(), light(), false);
    }
}

fn post_dz(w: &mut Writer, _random: &mut dyn RandomSource, rd: RoomRef, _design: i32) {
    let north = rd.c(NORTH);
    let south = rd;
    if rd.index() / 25 > 0 {
        default_floor(w, 0, 8, north.open(DOWN));
        default_floor(w, 0, 0, south.open(DOWN));
    }

    if south.conn(UP).is_none() {
        fill_only(w, 1, 4, 1, 6, 4, 7, gray());
    }

    if north.conn(UP).is_none() {
        fill_only(w, 1, 4, 8, 6, 4, 14, gray());
    }

    w.generate_box(0, 3, 0, 0, 3, 15, light(), light(), false);
    w.generate_box(7, 3, 0, 7, 3, 15, light(), light(), false);
    w.generate_box(1, 3, 0, 7, 3, 0, light(), light(), false);
    w.generate_box(1, 3, 15, 6, 3, 15, light(), light(), false);
    w.generate_box(0, 2, 0, 0, 2, 15, gray(), gray(), false);
    w.generate_box(7, 2, 0, 7, 2, 15, gray(), gray(), false);
    w.generate_box(1, 2, 0, 7, 2, 0, gray(), gray(), false);
    w.generate_box(1, 2, 15, 6, 2, 15, gray(), gray(), false);
    w.generate_box(0, 1, 0, 0, 1, 15, light(), light(), false);
    w.generate_box(7, 1, 0, 7, 1, 15, light(), light(), false);
    w.generate_box(1, 1, 0, 7, 1, 0, light(), light(), false);
    w.generate_box(1, 1, 15, 6, 1, 15, light(), light(), false);
    w.generate_box(1, 1, 1, 1, 1, 2, light(), light(), false);
    w.generate_box(6, 1, 1, 6, 1, 2, light(), light(), false);
    w.generate_box(1, 3, 1, 1, 3, 2, light(), light(), false);
    w.generate_box(6, 3, 1, 6, 3, 2, light(), light(), false);
    w.generate_box(1, 1, 13, 1, 1, 14, light(), light(), false);
    w.generate_box(6, 1, 13, 6, 1, 14, light(), light(), false);
    w.generate_box(1, 3, 13, 1, 3, 14, light(), light(), false);
    w.generate_box(6, 3, 13, 6, 3, 14, light(), light(), false);
    w.generate_box(2, 1, 6, 2, 3, 6, light(), light(), false);
    w.generate_box(5, 1, 6, 5, 3, 6, light(), light(), false);
    w.generate_box(2, 1, 9, 2, 3, 9, light(), light(), false);
    w.generate_box(5, 1, 9, 5, 3, 9, light(), light(), false);
    w.generate_box(3, 2, 6, 4, 2, 6, light(), light(), false);
    w.generate_box(3, 2, 9, 4, 2, 9, light(), light(), false);
    w.generate_box(2, 2, 7, 2, 2, 8, light(), light(), false);
    w.generate_box(5, 2, 7, 5, 2, 8, light(), light(), false);
    w.place_block(lamp(), 2, 2, 5);
    w.place_block(lamp(), 5, 2, 5);
    w.place_block(lamp(), 2, 2, 10);
    w.place_block(lamp(), 5, 2, 10);
    w.place_block(light(), 2, 3, 5);
    w.place_block(light(), 5, 3, 5);
    w.place_block(light(), 2, 3, 10);
    w.place_block(light(), 5, 3, 10);
    if south.open(SOUTH) {
        water_box(w, 3, 1, 0, 4, 2, 0);
    }

    if south.open(EAST) {
        water_box(w, 7, 1, 3, 7, 2, 4);
    }

    if south.open(WEST) {
        water_box(w, 0, 1, 3, 0, 2, 4);
    }

    if north.open(NORTH) {
        water_box(w, 3, 1, 15, 4, 2, 15);
    }

    if north.open(WEST) {
        water_box(w, 0, 1, 11, 0, 2, 12);
    }

    if north.open(EAST) {
        water_box(w, 7, 1, 11, 7, 2, 12);
    }
}

fn post_entry(w: &mut Writer, _random: &mut dyn RandomSource, rd: RoomRef, _design: i32) {
    w.generate_box(0, 3, 0, 2, 3, 7, light(), light(), false);
    w.generate_box(5, 3, 0, 7, 3, 7, light(), light(), false);
    w.generate_box(0, 2, 0, 1, 2, 7, light(), light(), false);
    w.generate_box(6, 2, 0, 7, 2, 7, light(), light(), false);
    w.generate_box(0, 1, 0, 0, 1, 7, light(), light(), false);
    w.generate_box(7, 1, 0, 7, 1, 7, light(), light(), false);
    w.generate_box(0, 1, 7, 7, 3, 7, light(), light(), false);
    w.generate_box(1, 1, 0, 2, 3, 0, light(), light(), false);
    w.generate_box(5, 1, 0, 6, 3, 0, light(), light(), false);
    if rd.open(NORTH) {
        water_box(w, 3, 1, 7, 4, 2, 7);
    }

    if rd.open(WEST) {
        water_box(w, 0, 1, 3, 1, 2, 4);
    }

    if rd.open(EAST) {
        water_box(w, 6, 1, 3, 7, 2, 4);
    }
}

fn post_pent(w: &mut Writer, _random: &mut dyn RandomSource, _rd: RoomRef, _design: i32) {
    w.generate_box(2, -1, 2, 11, -1, 11, light(), light(), false);
    w.generate_box(0, -1, 0, 1, -1, 11, gray(), gray(), false);
    w.generate_box(12, -1, 0, 13, -1, 11, gray(), gray(), false);
    w.generate_box(2, -1, 0, 11, -1, 1, gray(), gray(), false);
    w.generate_box(2, -1, 12, 11, -1, 13, gray(), gray(), false);
    w.generate_box(0, 0, 0, 0, 0, 13, light(), light(), false);
    w.generate_box(13, 0, 0, 13, 0, 13, light(), light(), false);
    w.generate_box(1, 0, 0, 12, 0, 0, light(), light(), false);
    w.generate_box(1, 0, 13, 12, 0, 13, light(), light(), false);

    for i in (2..=11).step_by(3) {
        w.place_block(lamp(), 0, 0, i);
        w.place_block(lamp(), 13, 0, i);
        w.place_block(lamp(), i, 0, 0);
    }

    w.generate_box(2, 0, 3, 4, 0, 9, light(), light(), false);
    w.generate_box(9, 0, 3, 11, 0, 9, light(), light(), false);
    w.generate_box(4, 0, 9, 9, 0, 11, light(), light(), false);
    w.place_block(light(), 5, 0, 8);
    w.place_block(light(), 8, 0, 8);
    w.place_block(light(), 10, 0, 10);
    w.place_block(light(), 3, 0, 10);
    w.generate_box(3, 0, 3, 3, 0, 7, black(), black(), false);
    w.generate_box(10, 0, 3, 10, 0, 7, black(), black(), false);
    w.generate_box(6, 0, 10, 7, 0, 10, black(), black(), false);
    let mut x = 3;

    for _i in 0..2 {
        for z in (2..=8).step_by(3) {
            w.generate_box(x, 0, z, x, 2, z, light(), light(), false);
        }

        x = 10;
    }

    w.generate_box(5, 0, 10, 5, 2, 10, light(), light(), false);
    w.generate_box(8, 0, 10, 8, 2, 10, light(), light(), false);
    w.generate_box(6, -1, 7, 7, -1, 8, black(), black(), false);
    water_box(w, 6, -1, 3, 7, -1, 4);
    spawn_elder(w, 6, 1, 6);
}

fn post_simple(w: &mut Writer, random: &mut dyn RandomSource, rd: RoomRef, design: i32) {
    if rd.index() / 25 > 0 {
        default_floor(w, 0, 0, rd.open(DOWN));
    }

    if rd.conn(UP).is_none() {
        fill_only(w, 1, 4, 1, 6, 4, 6, gray());
    }

    let center_pillar = design != 0
        && random.next_boolean()
        && !rd.open(DOWN)
        && !rd.open(UP)
        && rd.count_openings() > 1;
    if design == 0 {
        w.generate_box(0, 1, 0, 2, 1, 2, light(), light(), false);
        w.generate_box(0, 3, 0, 2, 3, 2, light(), light(), false);
        w.generate_box(0, 2, 0, 0, 2, 2, gray(), gray(), false);
        w.generate_box(1, 2, 0, 2, 2, 0, gray(), gray(), false);
        w.place_block(lamp(), 1, 2, 1);
        w.generate_box(5, 1, 0, 7, 1, 2, light(), light(), false);
        w.generate_box(5, 3, 0, 7, 3, 2, light(), light(), false);
        w.generate_box(7, 2, 0, 7, 2, 2, gray(), gray(), false);
        w.generate_box(5, 2, 0, 6, 2, 0, gray(), gray(), false);
        w.place_block(lamp(), 6, 2, 1);
        w.generate_box(0, 1, 5, 2, 1, 7, light(), light(), false);
        w.generate_box(0, 3, 5, 2, 3, 7, light(), light(), false);
        w.generate_box(0, 2, 5, 0, 2, 7, gray(), gray(), false);
        w.generate_box(1, 2, 7, 2, 2, 7, gray(), gray(), false);
        w.place_block(lamp(), 1, 2, 6);
        w.generate_box(5, 1, 5, 7, 1, 7, light(), light(), false);
        w.generate_box(5, 3, 5, 7, 3, 7, light(), light(), false);
        w.generate_box(7, 2, 5, 7, 2, 7, gray(), gray(), false);
        w.generate_box(5, 2, 7, 6, 2, 7, gray(), gray(), false);
        w.place_block(lamp(), 6, 2, 6);
        if rd.open(SOUTH) {
            w.generate_box(3, 3, 0, 4, 3, 0, light(), light(), false);
        } else {
            w.generate_box(3, 3, 0, 4, 3, 1, light(), light(), false);
            w.generate_box(3, 2, 0, 4, 2, 0, gray(), gray(), false);
            w.generate_box(3, 1, 0, 4, 1, 1, light(), light(), false);
        }

        if rd.open(NORTH) {
            w.generate_box(3, 3, 7, 4, 3, 7, light(), light(), false);
        } else {
            w.generate_box(3, 3, 6, 4, 3, 7, light(), light(), false);
            w.generate_box(3, 2, 7, 4, 2, 7, gray(), gray(), false);
            w.generate_box(3, 1, 6, 4, 1, 7, light(), light(), false);
        }

        if rd.open(WEST) {
            w.generate_box(0, 3, 3, 0, 3, 4, light(), light(), false);
        } else {
            w.generate_box(0, 3, 3, 1, 3, 4, light(), light(), false);
            w.generate_box(0, 2, 3, 0, 2, 4, gray(), gray(), false);
            w.generate_box(0, 1, 3, 1, 1, 4, light(), light(), false);
        }

        if rd.open(EAST) {
            w.generate_box(7, 3, 3, 7, 3, 4, light(), light(), false);
        } else {
            w.generate_box(6, 3, 3, 7, 3, 4, light(), light(), false);
            w.generate_box(7, 2, 3, 7, 2, 4, gray(), gray(), false);
            w.generate_box(6, 1, 3, 7, 1, 4, light(), light(), false);
        }
    } else if design == 1 {
        w.generate_box(2, 1, 2, 2, 3, 2, light(), light(), false);
        w.generate_box(2, 1, 5, 2, 3, 5, light(), light(), false);
        w.generate_box(5, 1, 5, 5, 3, 5, light(), light(), false);
        w.generate_box(5, 1, 2, 5, 3, 2, light(), light(), false);
        w.place_block(lamp(), 2, 2, 2);
        w.place_block(lamp(), 2, 2, 5);
        w.place_block(lamp(), 5, 2, 5);
        w.place_block(lamp(), 5, 2, 2);
        w.generate_box(0, 1, 0, 1, 3, 0, light(), light(), false);
        w.generate_box(0, 1, 1, 0, 3, 1, light(), light(), false);
        w.generate_box(0, 1, 7, 1, 3, 7, light(), light(), false);
        w.generate_box(0, 1, 6, 0, 3, 6, light(), light(), false);
        w.generate_box(6, 1, 7, 7, 3, 7, light(), light(), false);
        w.generate_box(7, 1, 6, 7, 3, 6, light(), light(), false);
        w.generate_box(6, 1, 0, 7, 3, 0, light(), light(), false);
        w.generate_box(7, 1, 1, 7, 3, 1, light(), light(), false);
        w.place_block(gray(), 1, 2, 0);
        w.place_block(gray(), 0, 2, 1);
        w.place_block(gray(), 1, 2, 7);
        w.place_block(gray(), 0, 2, 6);
        w.place_block(gray(), 6, 2, 7);
        w.place_block(gray(), 7, 2, 6);
        w.place_block(gray(), 6, 2, 0);
        w.place_block(gray(), 7, 2, 1);
        if !rd.open(SOUTH) {
            w.generate_box(1, 3, 0, 6, 3, 0, light(), light(), false);
            w.generate_box(1, 2, 0, 6, 2, 0, gray(), gray(), false);
            w.generate_box(1, 1, 0, 6, 1, 0, light(), light(), false);
        }

        if !rd.open(NORTH) {
            w.generate_box(1, 3, 7, 6, 3, 7, light(), light(), false);
            w.generate_box(1, 2, 7, 6, 2, 7, gray(), gray(), false);
            w.generate_box(1, 1, 7, 6, 1, 7, light(), light(), false);
        }

        if !rd.open(WEST) {
            w.generate_box(0, 3, 1, 0, 3, 6, light(), light(), false);
            w.generate_box(0, 2, 1, 0, 2, 6, gray(), gray(), false);
            w.generate_box(0, 1, 1, 0, 1, 6, light(), light(), false);
        }

        if !rd.open(EAST) {
            w.generate_box(7, 3, 1, 7, 3, 6, light(), light(), false);
            w.generate_box(7, 2, 1, 7, 2, 6, gray(), gray(), false);
            w.generate_box(7, 1, 1, 7, 1, 6, light(), light(), false);
        }
    } else if design == 2 {
        w.generate_box(0, 1, 0, 0, 1, 7, light(), light(), false);
        w.generate_box(7, 1, 0, 7, 1, 7, light(), light(), false);
        w.generate_box(1, 1, 0, 6, 1, 0, light(), light(), false);
        w.generate_box(1, 1, 7, 6, 1, 7, light(), light(), false);
        w.generate_box(0, 2, 0, 0, 2, 7, black(), black(), false);
        w.generate_box(7, 2, 0, 7, 2, 7, black(), black(), false);
        w.generate_box(1, 2, 0, 6, 2, 0, black(), black(), false);
        w.generate_box(1, 2, 7, 6, 2, 7, black(), black(), false);
        w.generate_box(0, 3, 0, 0, 3, 7, light(), light(), false);
        w.generate_box(7, 3, 0, 7, 3, 7, light(), light(), false);
        w.generate_box(1, 3, 0, 6, 3, 0, light(), light(), false);
        w.generate_box(1, 3, 7, 6, 3, 7, light(), light(), false);
        w.generate_box(0, 1, 3, 0, 2, 4, black(), black(), false);
        w.generate_box(7, 1, 3, 7, 2, 4, black(), black(), false);
        w.generate_box(3, 1, 0, 4, 2, 0, black(), black(), false);
        w.generate_box(3, 1, 7, 4, 2, 7, black(), black(), false);
        if rd.open(SOUTH) {
            water_box(w, 3, 1, 0, 4, 2, 0);
        }

        if rd.open(NORTH) {
            water_box(w, 3, 1, 7, 4, 2, 7);
        }

        if rd.open(WEST) {
            water_box(w, 0, 1, 3, 0, 2, 4);
        }

        if rd.open(EAST) {
            water_box(w, 7, 1, 3, 7, 2, 4);
        }
    }

    if center_pillar {
        w.generate_box(3, 1, 3, 4, 1, 4, light(), light(), false);
        w.generate_box(3, 2, 3, 4, 2, 4, gray(), gray(), false);
        w.generate_box(3, 3, 3, 4, 3, 4, light(), light(), false);
    }
}

fn post_simpletop(w: &mut Writer, random: &mut dyn RandomSource, rd: RoomRef, _design: i32) {
    if rd.index() / 25 > 0 {
        default_floor(w, 0, 0, rd.open(DOWN));
    }

    if rd.conn(UP).is_none() {
        fill_only(w, 1, 4, 1, 6, 4, 6, gray());
    }

    for x in 1..=6 {
        for z in 1..=6 {
            if random.next_int_bound(3) != 0 {
                let y0 = 2 + if random.next_int_bound(4) == 0 { 0 } else { 1 };
                let wet_sponge = st("minecraft:wet_sponge");
                w.generate_box(x, y0, z, x, 3, z, wet_sponge, wet_sponge, false);
            }
        }
    }

    w.generate_box(0, 1, 0, 0, 1, 7, light(), light(), false);
    w.generate_box(7, 1, 0, 7, 1, 7, light(), light(), false);
    w.generate_box(1, 1, 0, 6, 1, 0, light(), light(), false);
    w.generate_box(1, 1, 7, 6, 1, 7, light(), light(), false);
    w.generate_box(0, 2, 0, 0, 2, 7, black(), black(), false);
    w.generate_box(7, 2, 0, 7, 2, 7, black(), black(), false);
    w.generate_box(1, 2, 0, 6, 2, 0, black(), black(), false);
    w.generate_box(1, 2, 7, 6, 2, 7, black(), black(), false);
    w.generate_box(0, 3, 0, 0, 3, 7, light(), light(), false);
    w.generate_box(7, 3, 0, 7, 3, 7, light(), light(), false);
    w.generate_box(1, 3, 0, 6, 3, 0, light(), light(), false);
    w.generate_box(1, 3, 7, 6, 3, 7, light(), light(), false);
    w.generate_box(0, 1, 3, 0, 2, 4, black(), black(), false);
    w.generate_box(7, 1, 3, 7, 2, 4, black(), black(), false);
    w.generate_box(3, 1, 0, 4, 2, 0, black(), black(), false);
    w.generate_box(3, 1, 7, 4, 2, 7, black(), black(), false);
    if rd.open(SOUTH) {
        water_box(w, 3, 1, 0, 4, 2, 0);
    }
}

fn post_wing(w: &mut Writer, _random: &mut dyn RandomSource, _rd: RoomRef, design: i32) {
    if design == 0 {
        for i in 0..4 {
            w.generate_box(
                10 - i,
                3 - i,
                20 - i,
                12 + i,
                3 - i,
                20,
                light(),
                light(),
                false,
            );
        }

        w.generate_box(7, 0, 6, 15, 0, 16, light(), light(), false);
        w.generate_box(6, 0, 6, 6, 3, 20, light(), light(), false);
        w.generate_box(16, 0, 6, 16, 3, 20, light(), light(), false);
        w.generate_box(7, 1, 7, 7, 1, 20, light(), light(), false);
        w.generate_box(15, 1, 7, 15, 1, 20, light(), light(), false);
        w.generate_box(7, 1, 6, 9, 3, 6, light(), light(), false);
        w.generate_box(13, 1, 6, 15, 3, 6, light(), light(), false);
        w.generate_box(8, 1, 7, 9, 1, 7, light(), light(), false);
        w.generate_box(13, 1, 7, 14, 1, 7, light(), light(), false);
        w.generate_box(9, 0, 5, 13, 0, 5, light(), light(), false);
        w.generate_box(10, 0, 7, 12, 0, 7, black(), black(), false);
        w.generate_box(8, 0, 10, 8, 0, 12, black(), black(), false);
        w.generate_box(14, 0, 10, 14, 0, 12, black(), black(), false);

        for z in (7..=18).rev().step_by(3) {
            w.place_block(lamp(), 6, 3, z);
            w.place_block(lamp(), 16, 3, z);
        }

        w.place_block(lamp(), 10, 0, 10);
        w.place_block(lamp(), 12, 0, 10);
        w.place_block(lamp(), 10, 0, 12);
        w.place_block(lamp(), 12, 0, 12);
        w.place_block(lamp(), 8, 3, 6);
        w.place_block(lamp(), 14, 3, 6);
        w.place_block(light(), 4, 2, 4);
        w.place_block(lamp(), 4, 1, 4);
        w.place_block(light(), 4, 0, 4);
        w.place_block(light(), 18, 2, 4);
        w.place_block(lamp(), 18, 1, 4);
        w.place_block(light(), 18, 0, 4);
        w.place_block(light(), 4, 2, 18);
        w.place_block(lamp(), 4, 1, 18);
        w.place_block(light(), 4, 0, 18);
        w.place_block(light(), 18, 2, 18);
        w.place_block(lamp(), 18, 1, 18);
        w.place_block(light(), 18, 0, 18);
        w.place_block(light(), 9, 7, 20);
        w.place_block(light(), 13, 7, 20);
        w.generate_box(6, 0, 21, 7, 4, 21, light(), light(), false);
        w.generate_box(15, 0, 21, 16, 4, 21, light(), light(), false);
        spawn_elder(w, 11, 2, 16);
    } else if design == 1 {
        w.generate_box(9, 3, 18, 13, 3, 20, light(), light(), false);
        w.generate_box(9, 0, 18, 9, 2, 18, light(), light(), false);
        w.generate_box(13, 0, 18, 13, 2, 18, light(), light(), false);
        let mut x = 9;

        for _i in 0..2 {
            w.place_block(light(), x, 6, 20);
            w.place_block(lamp(), x, 5, 20);
            w.place_block(light(), x, 4, 20);
            x = 13;
        }

        w.generate_box(7, 3, 7, 15, 3, 14, light(), light(), false);
        let mut x1 = 10;

        for _i in 0..2 {
            w.generate_box(x1, 0, 10, x1, 6, 10, light(), light(), false);
            w.generate_box(x1, 0, 12, x1, 6, 12, light(), light(), false);
            w.place_block(lamp(), x1, 0, 10);
            w.place_block(lamp(), x1, 0, 12);
            w.place_block(lamp(), x1, 4, 10);
            w.place_block(lamp(), x1, 4, 12);
            x1 = 12;
        }

        x1 = 8;

        for _i in 0..2 {
            w.generate_box(x1, 0, 7, x1, 2, 7, light(), light(), false);
            w.generate_box(x1, 0, 14, x1, 2, 14, light(), light(), false);
            x1 = 14;
        }

        w.generate_box(8, 3, 8, 8, 3, 13, black(), black(), false);
        w.generate_box(14, 3, 8, 14, 3, 13, black(), black(), false);
        spawn_elder(w, 11, 5, 13);
    }
}

//! Woodland mansion: `WoodlandMansionPieces` (the room grid, the piece placer and the template
//! pieces) and `WoodlandMansionStructure.afterPlace` (the cobblestone foundation).

use composter_data::blocks as bd;
use composter_world::BlockState;

use super::bbox::BoundingBox;
use super::legacy::Dir;
use super::placement::StructureDef;
use super::start::{Piece, PieceData, StructureStart, TKind, TemplatePiece};
use super::template::{self, Mirror, Pos, Rotation};
use crate::vanilla::feature::Region;
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{RandomSource, WorldgenRandom};

/// Template location prefix of the mansion pieces.
pub const PREFIX: &str = "minecraft:woodland_mansion/";

const CLEAR: i32 = 0;
const CORRIDOR: i32 = 1;
const ROOM: i32 = 2;
const START_ROOM: i32 = 3;
const BLOCKED: i32 = 5;
const ROOM_1X1: i32 = 65536;
const ROOM_1X2: i32 = 131072;
const ROOM_2X2: i32 = 262144;
const ROOM_ORIGIN_FLAG: i32 = 1048576;
const ROOM_DOOR_FLAG: i32 = 2097152;
const ROOM_STAIRS_FLAG: i32 = 4194304;
const ROOM_CORRIDOR_FLAG: i32 = 8388608;
const ROOM_TYPE_MASK: i32 = 983040;
const ROOM_ID_MASK: i32 = 65535;

/// `Rotation.rotate(Direction)` for horizontal directions.
fn rot_dir(rot: Rotation, d: Dir) -> Dir {
    let i = Dir::HORIZONTAL.iter().position(|&h| h == d).unwrap_or(0) as i32;
    Dir::HORIZONTAL[(i + rot.steps()).rem_euclid(4) as usize]
}

fn rel(p: Pos, d: Dir, n: i32) -> Pos {
    (p.0 + d.step_x() * n, p.1, p.2 + d.step_z() * n)
}

fn above(p: Pos, n: i32) -> Pos {
    (p.0, p.1 + n, p.2)
}

/// `BlockPos.rotate(rotation)`.
fn rotate_pos(p: Pos, rot: Rotation) -> Pos {
    match rot {
        Rotation::None => p,
        Rotation::Cw90 => (-p.2, p.1, p.0),
        Rotation::Cw180 => (-p.0, p.1, -p.2),
        Rotation::Ccw90 => (p.2, p.1, -p.0),
    }
}

#[derive(Clone)]
struct SimpleGrid {
    grid: Vec<i32>,
    width: i32,
    height: i32,
    outside: i32,
}

impl SimpleGrid {
    fn new(width: i32, height: i32, outside: i32) -> Self {
        SimpleGrid {
            grid: vec![0; (width * height) as usize],
            width,
            height,
            outside,
        }
    }

    fn set(&mut self, x: i32, y: i32, v: i32) {
        if x >= 0 && x < self.width && y >= 0 && y < self.height {
            self.grid[(x * self.height + y) as usize] = v;
        }
    }

    fn set_box(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, v: i32) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.set(x, y, v);
            }
        }
    }

    fn get(&self, x: i32, y: i32) -> i32 {
        if x >= 0 && x < self.width && y >= 0 && y < self.height {
            self.grid[(x * self.height + y) as usize]
        } else {
            self.outside
        }
    }

    fn setif(&mut self, x: i32, y: i32, if_value: i32, v: i32) {
        if self.get(x, y) == if_value {
            self.set(x, y, v);
        }
    }

    fn edges_to(&self, x: i32, y: i32, v: i32) -> bool {
        self.get(x - 1, y) == v
            || self.get(x + 1, y) == v
            || self.get(x, y + 1) == v
            || self.get(x, y - 1) == v
    }
}

fn is_house(grid: &SimpleGrid, x: i32, y: i32) -> bool {
    matches!(grid.get(x, y), 1..=4)
}

struct MansionGrid {
    base: SimpleGrid,
    third: SimpleGrid,
    floor_rooms: [SimpleGrid; 3],
    entrance_x: i32,
    entrance_y: i32,
}

/// `Util.shuffle`.
fn shuffle<T>(list: &mut [T], r: &mut dyn RandomSource) {
    let mut i = list.len();
    while i > 1 {
        let j = r.next_int_bound(i as i32) as usize;
        list.swap(i - 1, j);
        i -= 1;
    }
}

impl MansionGrid {
    fn new(r: &mut dyn RandomSource) -> Self {
        let (ex, ey) = (7, 4);
        let mut base = SimpleGrid::new(11, 11, BLOCKED);
        base.set_box(ex, ey, ex + 1, ey + 1, START_ROOM);
        base.set_box(ex - 1, ey, ex - 1, ey + 1, ROOM);
        base.set_box(ex + 2, ey - 2, ex + 3, ey + 3, BLOCKED);
        base.set_box(ex + 1, ey - 2, ex + 1, ey - 1, CORRIDOR);
        base.set_box(ex + 1, ey + 2, ex + 1, ey + 3, CORRIDOR);
        base.set(ex - 1, ey - 1, CORRIDOR);
        base.set(ex - 1, ey + 2, CORRIDOR);
        base.set_box(0, 0, 11, 1, BLOCKED);
        base.set_box(0, 9, 11, 11, BLOCKED);
        recursive_corridor(r, &mut base, ex, ey - 2, Dir::West, 6);
        recursive_corridor(r, &mut base, ex, ey + 3, Dir::West, 6);
        recursive_corridor(r, &mut base, ex - 2, ey - 1, Dir::West, 3);
        recursive_corridor(r, &mut base, ex - 2, ey + 2, Dir::West, 3);
        while clean_edges(&mut base) {}
        let mut floor_rooms = [
            SimpleGrid::new(11, 11, BLOCKED),
            SimpleGrid::new(11, 11, BLOCKED),
            SimpleGrid::new(11, 11, BLOCKED),
        ];
        identify_rooms(r, &base, &mut floor_rooms[0]);
        identify_rooms(r, &base, &mut floor_rooms[1]);
        floor_rooms[0].set_box(ex + 1, ey, ex + 1, ey + 1, ROOM_CORRIDOR_FLAG);
        floor_rooms[1].set_box(ex + 1, ey, ex + 1, ey + 1, ROOM_CORRIDOR_FLAG);
        let third = SimpleGrid::new(base.width, base.height, BLOCKED);
        let mut m = MansionGrid {
            base,
            third,
            floor_rooms,
            entrance_x: ex,
            entrance_y: ey,
        };
        m.setup_third_floor(r);
        let third = m.third.clone();
        identify_rooms(r, &third, &mut m.floor_rooms[2]);
        m
    }

    fn is_room_id(&self, x: i32, y: i32, floor: usize, room_id: i32) -> bool {
        (self.floor_rooms[floor].get(x, y) & ROOM_ID_MASK) == room_id
    }

    fn get_1x2_room_direction(&self, x: i32, y: i32, floor: usize, room_id: i32) -> Option<Dir> {
        Dir::HORIZONTAL
            .into_iter()
            .find(|d| self.is_room_id(x + d.step_x(), y + d.step_z(), floor, room_id))
    }

    fn setup_third_floor(&mut self, r: &mut dyn RandomSource) {
        let mut potential = Vec::new();
        for y in 0..self.third.height {
            for x in 0..self.third.width {
                let data = self.floor_rooms[1].get(x, y);
                if data & ROOM_TYPE_MASK == ROOM_1X2 && data & ROOM_DOOR_FLAG == ROOM_DOOR_FLAG {
                    potential.push((x, y));
                }
            }
        }
        let (w, h) = (self.third.width, self.third.height);
        if potential.is_empty() {
            self.third.set_box(0, 0, w, h, BLOCKED);
            return;
        }
        let (rx, ry) = potential[r.next_int_bound(potential.len() as i32) as usize];
        let data = self.floor_rooms[1].get(rx, ry);
        self.floor_rooms[1].set(rx, ry, data | ROOM_STAIRS_FLAG);
        // Never null: the picked cell is part of a 1x2 room.
        let dir = self
            .get_1x2_room_direction(rx, ry, 1, data & ROOM_ID_MASK)
            .unwrap_or(Dir::North);
        let (ex, ey) = (rx + dir.step_x(), ry + dir.step_z());
        for y in 0..h {
            for x in 0..w {
                if !is_house(&self.base, x, y) {
                    self.third.set(x, y, BLOCKED);
                } else if x == rx && y == ry {
                    self.third.set(x, y, START_ROOM);
                } else if x == ex && y == ey {
                    self.third.set(x, y, START_ROOM);
                    self.floor_rooms[2].set(x, y, ROOM_CORRIDOR_FLAG);
                }
            }
        }
        let corridors: Vec<Dir> = Dir::HORIZONTAL
            .into_iter()
            .filter(|d| self.third.get(ex + d.step_x(), ey + d.step_z()) == CLEAR)
            .collect();
        if corridors.is_empty() {
            self.third.set_box(0, 0, w, h, BLOCKED);
            self.floor_rooms[1].set(rx, ry, data);
        } else {
            let d = corridors[r.next_int_bound(corridors.len() as i32) as usize];
            recursive_corridor(r, &mut self.third, ex + d.step_x(), ey + d.step_z(), d, 4);
            while clean_edges(&mut self.third) {}
        }
    }
}

fn recursive_corridor(
    r: &mut dyn RandomSource,
    grid: &mut SimpleGrid,
    x: i32,
    y: i32,
    heading: Dir,
    depth: i32,
) {
    if depth <= 0 {
        return;
    }
    grid.set(x, y, CORRIDOR);
    grid.setif(x + heading.step_x(), y + heading.step_z(), CLEAR, CORRIDOR);
    for _ in 0..8 {
        let next = Dir::from_data2d(r.next_int_bound(4));
        if next != heading.opposite() && (next != Dir::East || !r.next_boolean()) {
            let nx = x + heading.step_x();
            let ny = y + heading.step_z();
            if grid.get(nx + next.step_x(), ny + next.step_z()) == CLEAR
                && grid.get(nx + next.step_x() * 2, ny + next.step_z() * 2) == CLEAR
            {
                recursive_corridor(
                    r,
                    grid,
                    nx + next.step_x(),
                    ny + next.step_z(),
                    next,
                    depth - 1,
                );
                break;
            }
        }
    }
    let cw = heading.clockwise();
    let ccw = heading.counter_clockwise();
    grid.setif(x + cw.step_x(), y + cw.step_z(), CLEAR, ROOM);
    grid.setif(x + ccw.step_x(), y + ccw.step_z(), CLEAR, ROOM);
    grid.setif(
        x + heading.step_x() + cw.step_x(),
        y + heading.step_z() + cw.step_z(),
        CLEAR,
        ROOM,
    );
    grid.setif(
        x + heading.step_x() + ccw.step_x(),
        y + heading.step_z() + ccw.step_z(),
        CLEAR,
        ROOM,
    );
    grid.setif(
        x + heading.step_x() * 2,
        y + heading.step_z() * 2,
        CLEAR,
        ROOM,
    );
    grid.setif(x + cw.step_x() * 2, y + cw.step_z() * 2, CLEAR, ROOM);
    grid.setif(x + ccw.step_x() * 2, y + ccw.step_z() * 2, CLEAR, ROOM);
}

fn clean_edges(grid: &mut SimpleGrid) -> bool {
    let mut touched = false;
    for y in 0..grid.height {
        for x in 0..grid.width {
            if grid.get(x, y) != CLEAR {
                continue;
            }
            let h = |dx: i32, dy: i32| i32::from(is_house(grid, x + dx, y + dy));
            let direct = h(1, 0) + h(-1, 0) + h(0, 1) + h(0, -1);
            if direct >= 3 {
                grid.set(x, y, ROOM);
                touched = true;
            } else if direct == 2 {
                let diagonal = h(1, 1) + h(-1, 1) + h(1, -1) + h(-1, -1);
                if diagonal <= 1 {
                    grid.set(x, y, ROOM);
                    touched = true;
                }
            }
        }
    }
    touched
}

fn identify_rooms(r: &mut dyn RandomSource, from: &SimpleGrid, rooms: &mut SimpleGrid) {
    let mut positions = Vec::new();
    for y in 0..from.height {
        for x in 0..from.width {
            if from.get(x, y) == ROOM {
                positions.push((x, y));
            }
        }
    }
    shuffle(&mut positions, r);
    let mut room_id = 10;
    for (x, y) in positions {
        if rooms.get(x, y) != CLEAR {
            continue;
        }
        let (mut x0, mut x1, mut y0, mut y1) = (x, x, y, y);
        let mut ty = ROOM_1X1;
        let free = |rooms: &SimpleGrid, dx: i32, dy: i32| {
            rooms.get(x + dx, y + dy) == CLEAR && from.get(x + dx, y + dy) == ROOM
        };
        if rooms.get(x + 1, y) == CLEAR
            && rooms.get(x, y + 1) == CLEAR
            && rooms.get(x + 1, y + 1) == CLEAR
            && from.get(x + 1, y) == ROOM
            && from.get(x, y + 1) == ROOM
            && from.get(x + 1, y + 1) == ROOM
        {
            x1 += 1;
            y1 += 1;
            ty = ROOM_2X2;
        } else if rooms.get(x - 1, y) == CLEAR
            && rooms.get(x, y + 1) == CLEAR
            && rooms.get(x - 1, y + 1) == CLEAR
            && from.get(x - 1, y) == ROOM
            && from.get(x, y + 1) == ROOM
            && from.get(x - 1, y + 1) == ROOM
        {
            x0 -= 1;
            y1 += 1;
            ty = ROOM_2X2;
        } else if rooms.get(x - 1, y) == CLEAR
            && rooms.get(x, y - 1) == CLEAR
            && rooms.get(x - 1, y - 1) == CLEAR
            && from.get(x - 1, y) == ROOM
            && from.get(x, y - 1) == ROOM
            && from.get(x - 1, y - 1) == ROOM
        {
            x0 -= 1;
            y0 -= 1;
            ty = ROOM_2X2;
        } else if free(rooms, 1, 0) {
            x1 += 1;
            ty = ROOM_1X2;
        } else if free(rooms, 0, 1) {
            y1 += 1;
            ty = ROOM_1X2;
        } else if free(rooms, -1, 0) {
            x0 -= 1;
            ty = ROOM_1X2;
        } else if free(rooms, 0, -1) {
            y0 -= 1;
            ty = ROOM_1X2;
        }
        let mut door_x = if r.next_boolean() { x0 } else { x1 };
        let mut door_y = if r.next_boolean() { y0 } else { y1 };
        let mut door_flag = ROOM_DOOR_FLAG;
        if !from.edges_to(door_x, door_y, CORRIDOR) {
            door_x = if door_x == x0 { x1 } else { x0 };
            door_y = if door_y == y0 { y1 } else { y0 };
            if !from.edges_to(door_x, door_y, CORRIDOR) {
                door_y = if door_y == y0 { y1 } else { y0 };
                if !from.edges_to(door_x, door_y, CORRIDOR) {
                    door_x = if door_x == x0 { x1 } else { x0 };
                    door_y = if door_y == y0 { y1 } else { y0 };
                    if !from.edges_to(door_x, door_y, CORRIDOR) {
                        door_flag = 0;
                        door_x = x0;
                        door_y = y0;
                    }
                }
            }
        }
        for ry in y0..=y1 {
            for rx in x0..=x1 {
                if rx == door_x && ry == door_y {
                    rooms.set(rx, ry, ROOM_ORIGIN_FLAG | door_flag | ty | room_id);
                } else {
                    rooms.set(rx, ry, ty | room_id);
                }
            }
        }
        room_id += 1;
    }
}

// ------------------------------------------------------------------ room collections

#[derive(Clone, Copy, PartialEq, Eq)]
enum Floor {
    First,
    Upper,
}

impl Floor {
    fn get_1x1(self, r: &mut dyn RandomSource) -> String {
        match self {
            Floor::First => format!("1x1_a{}", r.next_int_bound(5) + 1),
            Floor::Upper => format!("1x1_b{}", r.next_int_bound(5) + 1),
        }
    }

    fn get_1x1_secret(self, r: &mut dyn RandomSource) -> String {
        format!("1x1_as{}", r.next_int_bound(4) + 1)
    }

    fn get_1x2_side_entrance(self, r: &mut dyn RandomSource, stairs: bool) -> String {
        match self {
            Floor::First => format!("1x2_a{}", r.next_int_bound(9) + 1),
            Floor::Upper if stairs => "1x2_c_stairs".to_string(),
            Floor::Upper => format!("1x2_c{}", r.next_int_bound(4) + 1),
        }
    }

    fn get_1x2_front_entrance(self, r: &mut dyn RandomSource, stairs: bool) -> String {
        match self {
            Floor::First => format!("1x2_b{}", r.next_int_bound(5) + 1),
            Floor::Upper if stairs => "1x2_d_stairs".to_string(),
            Floor::Upper => format!("1x2_d{}", r.next_int_bound(5) + 1),
        }
    }

    fn get_1x2_secret(self, r: &mut dyn RandomSource) -> String {
        match self {
            Floor::First => format!("1x2_s{}", r.next_int_bound(2) + 1),
            Floor::Upper => format!("1x2_se{}", r.next_int_bound(1) + 1),
        }
    }

    fn get_2x2(self, r: &mut dyn RandomSource) -> String {
        match self {
            Floor::First => format!("2x2_a{}", r.next_int_bound(4) + 1),
            Floor::Upper => format!("2x2_b{}", r.next_int_bound(5) + 1),
        }
    }
}

/// A door direction: a horizontal side or `Direction.UP` (secret rooms).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Door {
    H(Dir),
    Up,
}

// ------------------------------------------------------------------ piece placer

struct PlacementData {
    rotation: Rotation,
    position: Pos,
    wall_type: &'static str,
}

struct Placer<'r> {
    random: &'r mut dyn RandomSource,
    start_x: i32,
    start_y: i32,
    out: Vec<Piece>,
    missing: bool,
}

impl Placer<'_> {
    fn add(&mut self, name: &str, pos: Pos, rot: Rotation) {
        self.add_m(name, pos, rot, Mirror::None);
    }

    fn add_m(&mut self, name: &str, pos: Pos, rot: Rotation, mirror: Mirror) {
        let location = format!("{PREFIX}{name}");
        let Some(tpl) = template::template(&location) else {
            self.missing = true;
            return;
        };
        let bb = tpl.bounding_box(pos, rot, (0, 0, 0), mirror);
        self.out.push(Piece {
            ty: "minecraft:wmp",
            bb,
            depth: 0,
            data: PieceData::Template(TemplatePiece {
                kind: TKind::Mansion,
                template: location,
                pos,
                rot,
                mirror,
                pivot: (0, 0, 0),
            }),
        });
    }

    fn grid_pos(&self, origin: Pos, rot: Rotation, x: i32, y: i32, east_extra: i32) -> Pos {
        let p = rel(origin, rot_dir(rot, Dir::South), 8 + (y - self.start_y) * 8);
        rel(
            p,
            rot_dir(rot, Dir::East),
            east_extra + (x - self.start_x) * 8,
        )
    }

    fn create_mansion(&mut self, origin: Pos, rotation: Rotation, m: &mut MansionGrid) {
        let mut data = PlacementData {
            rotation,
            position: origin,
            wall_type: "wall_flat",
        };
        self.entrance(&mut data);
        let mut second = PlacementData {
            rotation: data.rotation,
            position: above(data.position, 8),
            wall_type: "wall_window",
        };
        let base = m.base.clone();
        let third = m.third.clone();
        self.start_x = m.entrance_x + 1;
        self.start_y = m.entrance_y + 1;
        let (end_x, end_y) = (m.entrance_x + 1, m.entrance_y);
        let (sx, sy) = (self.start_x, self.start_y);
        self.traverse_outer_walls(&mut data, &base, Dir::South, sx, sy, end_x, end_y);
        self.traverse_outer_walls(&mut second, &base, Dir::South, sx, sy, end_x, end_y);
        let mut third_data = PlacementData {
            rotation: data.rotation,
            position: above(data.position, 19),
            wall_type: "wall_window",
        };
        'outer: for y in 0..third.height {
            for x in (0..third.width).rev() {
                if is_house(&third, x, y) {
                    third_data.position = rel(
                        third_data.position,
                        rot_dir(rotation, Dir::South),
                        8 + (y - self.start_y) * 8,
                    );
                    third_data.position = rel(
                        third_data.position,
                        rot_dir(rotation, Dir::East),
                        (x - self.start_x) * 8,
                    );
                    self.traverse_wall_piece(&mut third_data);
                    self.traverse_outer_walls(&mut third_data, &third, Dir::South, x, y, x, y);
                    break 'outer;
                }
            }
        }
        self.create_roof(above(origin, 16), rotation, &base, Some(&third));
        self.create_roof(above(origin, 27), rotation, &third, None);

        let floors = [Floor::First, Floor::Upper, Floor::Upper];
        for floor_num in 0..3usize {
            let floor_origin = above(
                origin,
                8 * floor_num as i32 + if floor_num == 2 { 3 } else { 0 },
            );
            let rooms = m.floor_rooms[floor_num].clone();
            let grid = if floor_num == 2 { &third } else { &base };
            let south_piece = if floor_num == 0 {
                "carpet_south_1"
            } else {
                "carpet_south_2"
            };
            let west_piece = if floor_num == 0 {
                "carpet_west_1"
            } else {
                "carpet_west_2"
            };
            let (e, s, w, n) = (
                rot_dir(rotation, Dir::East),
                rot_dir(rotation, Dir::South),
                rot_dir(rotation, Dir::West),
                rot_dir(rotation, Dir::North),
            );
            let corridor_like = |x: i32, y: i32| {
                grid.get(x, y) == CORRIDOR
                    || rooms.get(x, y) & ROOM_CORRIDOR_FLAG == ROOM_CORRIDOR_FLAG
            };
            for y in 0..grid.height {
                for x in 0..grid.width {
                    if grid.get(x, y) != CORRIDOR {
                        continue;
                    }
                    let pos = self.grid_pos(floor_origin, rotation, x, y, 0);
                    self.add("corridor_floor", pos, rotation);
                    if corridor_like(x, y - 1) {
                        self.add("carpet_north", above(rel(pos, e, 1), 1), rotation);
                    }
                    if corridor_like(x + 1, y) {
                        self.add("carpet_east", above(rel(rel(pos, s, 1), e, 5), 1), rotation);
                    }
                    if corridor_like(x, y + 1) {
                        self.add(south_piece, rel(rel(pos, s, 5), w, 1), rotation);
                    }
                    if corridor_like(x - 1, y) {
                        self.add(west_piece, rel(rel(pos, w, 1), n, 1), rotation);
                    }
                }
            }
            let wall_piece = if floor_num == 0 {
                "indoors_wall_1"
            } else {
                "indoors_wall_2"
            };
            let door_piece = if floor_num == 0 {
                "indoors_door_1"
            } else {
                "indoors_door_2"
            };
            for y in 0..grid.height {
                for x in 0..grid.width {
                    let mut third_start = floor_num == 2 && grid.get(x, y) == START_ROOM;
                    if grid.get(x, y) != ROOM && !third_start {
                        continue;
                    }
                    let room_data = rooms.get(x, y);
                    let room_type = room_data & ROOM_TYPE_MASK;
                    let room_id = room_data & ROOM_ID_MASK;
                    third_start =
                        third_start && room_data & ROOM_CORRIDOR_FLAG == ROOM_CORRIDOR_FLAG;
                    let mut door_dirs = Vec::new();
                    if room_data & ROOM_DOOR_FLAG == ROOM_DOOR_FLAG {
                        for d in Dir::HORIZONTAL {
                            if grid.get(x + d.step_x(), y + d.step_z()) == CORRIDOR {
                                door_dirs.push(d);
                            }
                        }
                    }
                    let door = if !door_dirs.is_empty() {
                        Some(Door::H(
                            door_dirs[self.random.next_int_bound(door_dirs.len() as i32) as usize],
                        ))
                    } else if room_data & ROOM_ORIGIN_FLAG == ROOM_ORIGIN_FLAG {
                        Some(Door::Up)
                    } else {
                        None
                    };
                    let room_pos = self.grid_pos(floor_origin, rotation, x, y, -1);
                    let pick = |d: Dir| {
                        if door == Some(Door::H(d)) {
                            door_piece
                        } else {
                            wall_piece
                        }
                    };
                    if is_house(grid, x - 1, y) && !m.is_room_id(x - 1, y, floor_num, room_id) {
                        self.add(pick(Dir::West), room_pos, rotation);
                    }
                    if grid.get(x + 1, y) == CORRIDOR && !third_start {
                        self.add(pick(Dir::East), rel(room_pos, e, 8), rotation);
                    }
                    if is_house(grid, x, y + 1) && !m.is_room_id(x, y + 1, floor_num, room_id) {
                        self.add(
                            pick(Dir::South),
                            rel(rel(room_pos, s, 7), e, 7),
                            rotation.plus(Rotation::Cw90),
                        );
                    }
                    if grid.get(x, y - 1) == CORRIDOR && !third_start {
                        self.add(
                            pick(Dir::North),
                            rel(rel(room_pos, n, 1), e, 7),
                            rotation.plus(Rotation::Cw90),
                        );
                    }
                    let fl = floors[floor_num];
                    if room_type == ROOM_1X1 {
                        self.add_room_1x1(room_pos, rotation, door, fl);
                    } else if room_type == ROOM_1X2
                        && let Some(door) = door
                    {
                        let room_dir = m.get_1x2_room_direction(x, y, floor_num, room_id);
                        let stairs = room_data & ROOM_STAIRS_FLAG == ROOM_STAIRS_FLAG;
                        self.add_room_1x2(room_pos, rotation, room_dir, door, fl, stairs);
                    } else if room_type == ROOM_2X2
                        && let Some(Door::H(d)) = door
                    {
                        let mut room_dir = d.clockwise();
                        if !m.is_room_id(
                            x + room_dir.step_x(),
                            y + room_dir.step_z(),
                            floor_num,
                            room_id,
                        ) {
                            room_dir = room_dir.opposite();
                        }
                        self.add_room_2x2(room_pos, rotation, room_dir, d, fl);
                    } else if room_type == ROOM_2X2 && door == Some(Door::Up) {
                        self.add_m("2x2_s1", rel(room_pos, e, 1), rotation, Mirror::None);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn traverse_outer_walls(
        &mut self,
        data: &mut PlacementData,
        grid: &SimpleGrid,
        mut dir: Dir,
        start_x: i32,
        start_y: i32,
        end_x: i32,
        end_y: i32,
    ) {
        let (mut gx, mut gy) = (start_x, start_y);
        let start_dir = dir;
        loop {
            if !is_house(grid, gx + dir.step_x(), gy + dir.step_z()) {
                self.traverse_turn(data);
                dir = dir.clockwise();
                if gx != end_x || gy != end_y || start_dir != dir {
                    self.traverse_wall_piece(data);
                }
            } else if is_house(
                grid,
                gx + dir.step_x() + dir.counter_clockwise().step_x(),
                gy + dir.step_z() + dir.counter_clockwise().step_z(),
            ) {
                self.traverse_inner_turn(data);
                gx += dir.step_x();
                gy += dir.step_z();
                dir = dir.counter_clockwise();
            } else {
                gx += dir.step_x();
                gy += dir.step_z();
                if gx != end_x || gy != end_y || start_dir != dir {
                    self.traverse_wall_piece(data);
                }
            }
            if gx == end_x && gy == end_y && start_dir == dir {
                break;
            }
        }
    }

    fn create_roof(
        &mut self,
        roof_origin: Pos,
        rotation: Rotation,
        grid: &SimpleGrid,
        above_grid: Option<&SimpleGrid>,
    ) {
        let (e, s, w, n) = (
            rot_dir(rotation, Dir::East),
            rot_dir(rotation, Dir::South),
            rot_dir(rotation, Dir::West),
            rot_dir(rotation, Dir::North),
        );
        let h = |x: i32, y: i32| is_house(grid, x, y);
        let is_above = |x: i32, y: i32| above_grid.is_some_and(|a| is_house(a, x, y));
        for y in 0..grid.height {
            for x in 0..grid.width {
                let position = self.grid_pos(roof_origin, rotation, x, y, 0);
                if h(x, y) && !is_above(x, y) {
                    self.add("roof", above(position, 3), rotation);
                    if !h(x + 1, y) {
                        self.add("roof_front", rel(position, e, 6), rotation);
                    }
                    if !h(x - 1, y) {
                        self.add(
                            "roof_front",
                            rel(rel(position, e, 0), s, 7),
                            rotation.plus(Rotation::Cw180),
                        );
                    }
                    if !h(x, y - 1) {
                        self.add(
                            "roof_front",
                            rel(position, w, 1),
                            rotation.plus(Rotation::Ccw90),
                        );
                    }
                    if !h(x, y + 1) {
                        self.add(
                            "roof_front",
                            rel(rel(position, e, 6), s, 6),
                            rotation.plus(Rotation::Cw90),
                        );
                    }
                }
            }
        }
        if above_grid.is_some() {
            for y in 0..grid.height {
                for x in 0..grid.width {
                    let position = self.grid_pos(roof_origin, rotation, x, y, 0);
                    if h(x, y) && is_above(x, y) {
                        if !h(x + 1, y) {
                            self.add("small_wall", rel(position, e, 7), rotation);
                        }
                        if !h(x - 1, y) {
                            self.add(
                                "small_wall",
                                rel(rel(position, w, 1), s, 6),
                                rotation.plus(Rotation::Cw180),
                            );
                        }
                        if !h(x, y - 1) {
                            self.add(
                                "small_wall",
                                rel(rel(position, w, 0), n, 1),
                                rotation.plus(Rotation::Ccw90),
                            );
                        }
                        if !h(x, y + 1) {
                            self.add(
                                "small_wall",
                                rel(rel(position, e, 6), s, 7),
                                rotation.plus(Rotation::Cw90),
                            );
                        }
                        if !h(x + 1, y) {
                            if !h(x, y - 1) {
                                self.add(
                                    "small_wall_corner",
                                    rel(rel(position, e, 7), n, 2),
                                    rotation,
                                );
                            }
                            if !h(x, y + 1) {
                                self.add(
                                    "small_wall_corner",
                                    rel(rel(position, e, 8), s, 7),
                                    rotation.plus(Rotation::Cw90),
                                );
                            }
                        }
                        if !h(x - 1, y) {
                            if !h(x, y - 1) {
                                self.add(
                                    "small_wall_corner",
                                    rel(rel(position, w, 2), n, 1),
                                    rotation.plus(Rotation::Ccw90),
                                );
                            }
                            if !h(x, y + 1) {
                                self.add(
                                    "small_wall_corner",
                                    rel(rel(position, w, 1), s, 8),
                                    rotation.plus(Rotation::Cw180),
                                );
                            }
                        }
                    }
                }
            }
        }
        for y in 0..grid.height {
            for x in 0..grid.width {
                let position = self.grid_pos(roof_origin, rotation, x, y, 0);
                if !(h(x, y) && !is_above(x, y)) {
                    continue;
                }
                if !h(x + 1, y) {
                    let p2 = rel(position, e, 6);
                    if !h(x, y + 1) {
                        self.add("roof_corner", rel(p2, s, 6), rotation);
                    } else if h(x + 1, y + 1) {
                        self.add("roof_inner_corner", rel(p2, s, 5), rotation);
                    }
                    if !h(x, y - 1) {
                        self.add("roof_corner", p2, rotation.plus(Rotation::Ccw90));
                    } else if h(x + 1, y - 1) {
                        self.add(
                            "roof_inner_corner",
                            rel(rel(position, e, 9), n, 2),
                            rotation.plus(Rotation::Cw90),
                        );
                    }
                }
                if !h(x - 1, y) {
                    let p2 = rel(rel(position, e, 0), s, 0);
                    if !h(x, y + 1) {
                        self.add("roof_corner", rel(p2, s, 6), rotation.plus(Rotation::Cw90));
                    } else if h(x - 1, y + 1) {
                        self.add(
                            "roof_inner_corner",
                            rel(rel(p2, s, 8), w, 3),
                            rotation.plus(Rotation::Ccw90),
                        );
                    }
                    if !h(x, y - 1) {
                        self.add("roof_corner", p2, rotation.plus(Rotation::Cw180));
                    } else if h(x - 1, y - 1) {
                        self.add(
                            "roof_inner_corner",
                            rel(p2, s, 1),
                            rotation.plus(Rotation::Cw180),
                        );
                    }
                }
            }
        }
    }

    fn entrance(&mut self, data: &mut PlacementData) {
        let west = rot_dir(data.rotation, Dir::West);
        self.add("entrance", rel(data.position, west, 9), data.rotation);
        data.position = rel(data.position, rot_dir(data.rotation, Dir::South), 16);
    }

    fn traverse_wall_piece(&mut self, data: &mut PlacementData) {
        self.add(
            data.wall_type,
            rel(data.position, rot_dir(data.rotation, Dir::East), 7),
            data.rotation,
        );
        data.position = rel(data.position, rot_dir(data.rotation, Dir::South), 8);
    }

    fn traverse_turn(&mut self, data: &mut PlacementData) {
        data.position = rel(data.position, rot_dir(data.rotation, Dir::South), -1);
        self.add("wall_corner", data.position, data.rotation);
        data.position = rel(data.position, rot_dir(data.rotation, Dir::South), -7);
        data.position = rel(data.position, rot_dir(data.rotation, Dir::West), -6);
        data.rotation = data.rotation.plus(Rotation::Cw90);
    }

    fn traverse_inner_turn(&mut self, data: &mut PlacementData) {
        data.position = rel(data.position, rot_dir(data.rotation, Dir::South), 6);
        data.position = rel(data.position, rot_dir(data.rotation, Dir::East), 8);
        data.rotation = data.rotation.plus(Rotation::Ccw90);
    }

    fn add_room_1x1(&mut self, room_pos: Pos, rotation: Rotation, door: Option<Door>, fl: Floor) {
        let mut piece_rot = Rotation::None;
        let mut name = fl.get_1x1(self.random);
        if door != Some(Door::H(Dir::East)) {
            match door {
                Some(Door::H(Dir::North)) => piece_rot = piece_rot.plus(Rotation::Ccw90),
                Some(Door::H(Dir::West)) => piece_rot = piece_rot.plus(Rotation::Cw180),
                Some(Door::H(Dir::South)) => piece_rot = piece_rot.plus(Rotation::Cw90),
                _ => name = fl.get_1x1_secret(self.random),
            }
        }
        let orientation =
            template::zero_position_with_transform((1, 0, 0), Mirror::None, piece_rot, 7, 7);
        let piece_rot = piece_rot.plus(rotation);
        let orientation = rotate_pos(orientation, rotation);
        let pos = (
            room_pos.0 + orientation.0,
            room_pos.1,
            room_pos.2 + orientation.2,
        );
        self.add(&name, pos, piece_rot);
    }

    fn add_room_1x2(
        &mut self,
        room_pos: Pos,
        rotation: Rotation,
        room_dir: Option<Dir>,
        door: Door,
        fl: Floor,
        stairs: bool,
    ) {
        use Dir::{East as E, North as N, South as S, West as W};
        let (e, s, w, n) = (
            rot_dir(rotation, E),
            rot_dir(rotation, S),
            rot_dir(rotation, W),
            rot_dir(rotation, N),
        );
        let Some(rd) = room_dir else { return };
        match (door, rd) {
            (Door::H(E), S) => {
                let name = fl.get_1x2_side_entrance(self.random, stairs);
                self.add(&name, rel(room_pos, e, 1), rotation);
            }
            (Door::H(E), N) => {
                let name = fl.get_1x2_side_entrance(self.random, stairs);
                self.add_m(
                    &name,
                    rel(rel(room_pos, e, 1), s, 6),
                    rotation,
                    Mirror::LeftRight,
                );
            }
            (Door::H(W), N) => {
                let name = fl.get_1x2_side_entrance(self.random, stairs);
                self.add(
                    &name,
                    rel(rel(room_pos, e, 7), s, 6),
                    rotation.plus(Rotation::Cw180),
                );
            }
            (Door::H(W), S) => {
                let name = fl.get_1x2_side_entrance(self.random, stairs);
                self.add_m(&name, rel(room_pos, e, 7), rotation, Mirror::FrontBack);
            }
            (Door::H(S), E) => {
                let name = fl.get_1x2_side_entrance(self.random, stairs);
                self.add_m(
                    &name,
                    rel(room_pos, e, 1),
                    rotation.plus(Rotation::Cw90),
                    Mirror::LeftRight,
                );
            }
            (Door::H(S), W) => {
                let name = fl.get_1x2_side_entrance(self.random, stairs);
                self.add(&name, rel(room_pos, e, 7), rotation.plus(Rotation::Cw90));
            }
            (Door::H(N), W) => {
                let name = fl.get_1x2_side_entrance(self.random, stairs);
                self.add_m(
                    &name,
                    rel(rel(room_pos, e, 7), s, 6),
                    rotation.plus(Rotation::Cw90),
                    Mirror::FrontBack,
                );
            }
            (Door::H(N), E) => {
                let name = fl.get_1x2_side_entrance(self.random, stairs);
                self.add(
                    &name,
                    rel(rel(room_pos, e, 1), s, 6),
                    rotation.plus(Rotation::Ccw90),
                );
            }
            (Door::H(S), N) => {
                let name = fl.get_1x2_front_entrance(self.random, stairs);
                self.add(&name, rel(rel(room_pos, e, 1), n, 8), rotation);
            }
            (Door::H(N), S) => {
                let name = fl.get_1x2_front_entrance(self.random, stairs);
                self.add(
                    &name,
                    rel(rel(room_pos, e, 7), s, 14),
                    rotation.plus(Rotation::Cw180),
                );
            }
            (Door::H(W), E) => {
                let name = fl.get_1x2_front_entrance(self.random, stairs);
                self.add(&name, rel(room_pos, e, 15), rotation.plus(Rotation::Cw90));
            }
            (Door::H(E), W) => {
                let name = fl.get_1x2_front_entrance(self.random, stairs);
                self.add(
                    &name,
                    rel(rel(room_pos, w, 7), s, 6),
                    rotation.plus(Rotation::Ccw90),
                );
            }
            (Door::Up, E) => {
                let name = fl.get_1x2_secret(self.random);
                self.add(&name, rel(room_pos, e, 15), rotation.plus(Rotation::Cw90));
            }
            (Door::Up, S) => {
                let name = fl.get_1x2_secret(self.random);
                self.add(&name, rel(rel(room_pos, e, 1), n, 0), rotation);
            }
            _ => {}
        }
    }

    fn add_room_2x2(
        &mut self,
        room_pos: Pos,
        rotation: Rotation,
        room_dir: Dir,
        door_dir: Dir,
        fl: Floor,
    ) {
        use Dir::{East as E, North as N, South as S, West as W};
        let (east, south, rot, mirror) = match (door_dir, room_dir) {
            (E, S) => (-7, 0, rotation, Mirror::None),
            (E, N) => (-7, 6, rotation, Mirror::LeftRight),
            (N, E) => (1, 14, rotation.plus(Rotation::Ccw90), Mirror::None),
            (N, W) => (7, 14, rotation.plus(Rotation::Ccw90), Mirror::LeftRight),
            (S, W) => (7, -8, rotation.plus(Rotation::Cw90), Mirror::None),
            (S, E) => (1, -8, rotation.plus(Rotation::Cw90), Mirror::LeftRight),
            (W, N) => (15, 6, rotation.plus(Rotation::Cw180), Mirror::None),
            (W, S) => (15, 0, rotation, Mirror::FrontBack),
            _ => (0, 0, rotation, Mirror::None),
        };
        let pos = rel(
            rel(room_pos, rot_dir(rotation, E), east),
            rot_dir(rotation, S),
            south,
        );
        let name = fl.get_2x2(self.random);
        self.add_m(&name, pos, rot, mirror);
    }
}

/// `WoodlandMansionStructure.generatePieces` (`WoodlandMansionPieces.generateMansion`).
#[allow(unused_variables)]
pub fn pieces(
    g: &VanillaGenerator,
    def: &StructureDef,
    stub: Pos,
    rot: Rotation,
    cx: i32,
    cz: i32,
    random: &mut WorldgenRandom,
) -> Option<Vec<Piece>> {
    let mut grid = MansionGrid::new(random);
    let mut placer = Placer {
        random,
        start_x: 0,
        start_y: 0,
        out: Vec::new(),
        missing: false,
    };
    placer.create_mansion(stub, rot, &mut grid);
    if placer.missing {
        return None;
    }
    Some(placer.out)
}

// ------------------------------------------------------------------ post processing

/// `WoodlandMansionPiece.handleDataMarker`. Mob markers (`Mage` evoker, `Warrior` vindicator,
/// `Group of Allays`) spawn persistent mobs at the marker and clear it.
pub fn handle_data_marker(
    region: &mut Region,
    g: &VanillaGenerator,
    chunk: BoundingBox,
    marker: &str,
    p: Pos,
    rot: Rotation,
    random: &mut dyn RandomSource,
) {
    if let Some(rest) = marker.strip_prefix("Chest") {
        let facing = match rest {
            "West" => rot_dir(rot, Dir::West),
            "East" => rot_dir(rot, Dir::East),
            "South" => rot_dir(rot, Dir::South),
            "North" => rot_dir(rot, Dir::North),
            _ => Dir::North,
        };
        // createChest with an explicit state: no reorientation.
        let at = BlockState(u32::from(region.get(p.0, p.1, p.2)));
        if chunk.contains(p.0, p.1, p.2) && bd::name(at) != Some("minecraft:chest") {
            let chest = bd::state_from_properties(
                "minecraft:chest",
                &[
                    ("facing", facing.name()),
                    ("type", "single"),
                    ("waterlogged", "false"),
                ],
            )
            .map_or(0, |s| s.0 as u16);
            region.set(p.0, p.1, p.2, chest);
            super::pieces::set_loot(region, p, "minecraft:chests/woodland_mansion", random);
        }
    } else {
        let mobs: Vec<(&str, f32)> = match marker {
            "Mage" => vec![("minecraft:evoker", 24.0)],
            "Warrior" => vec![("minecraft:vindicator", 24.0)],
            // `level.getRandom().nextInt(3) + 1` allays.
            "Group of Allays" => {
                let count = super::entities::level_random(region, g).next_int_bound(3) + 1;
                vec![("minecraft:allay", 20.0); count as usize]
            }
            _ => return,
        };
        for (id, health) in mobs {
            let at = (f64::from(p.0) + 0.5, f64::from(p.1), f64::from(p.2) + 0.5);
            let mob = super::entities::mob(region, id, at, 0.0, health, true);
            super::entities::add_fresh(region, mob);
            region.set(p.0, p.1, p.2, 0);
        }
    }
}

/// `WoodlandMansionStructure.afterPlace`: fills the air / fluid below the bottom layer of the
/// mansion with cobblestone.
pub fn after_place(
    region: &mut Region,
    chunk: BoundingBox,
    start: &StructureStart,
    world_min_y: i32,
) {
    let Some(bb) = start.bounding_box() else {
        return;
    };
    let y_start = bb.min_y;
    let cobble = bd::state_from_properties("minecraft:cobblestone", &[]).map_or(0, |s| s.0 as u16);
    let liquid = |s: u16| {
        matches!(
            bd::name(BlockState(u32::from(s))),
            Some("minecraft:water" | "minecraft:lava")
        )
    };
    for x in chunk.min_x..=chunk.max_x {
        for z in chunk.min_z..=chunk.max_z {
            if BlockState(u32::from(region.get(x, y_start, z))).is_air()
                || !bb.contains(x, y_start, z)
                || !start.pieces.iter().any(|p| p.bb.contains(x, y_start, z))
            {
                continue;
            }
            let mut y = y_start - 1;
            while y > world_min_y {
                let s = region.get(x, y, z);
                if !BlockState(u32::from(s)).is_air() && !liquid(s) {
                    break;
                }
                region.set(x, y, z, cobble);
                y -= 1;
            }
        }
    }
}

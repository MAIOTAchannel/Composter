//! The hand written (non template) `StructurePiece` base shared by the nether fortress,
//! stronghold, ocean monument, woodland mansion and end city: orientation, local to world
//! coordinates, the clipped `placeBlock` and the box helpers of `StructurePiece`.

use std::fmt::Debug;

use composter_data::blocks as bd;
use composter_nbt::{Compound, Tag};
use composter_world::BlockState;

use super::bbox::BoundingBox;
use super::place::parse_block_state;
use super::start::{Piece, PieceData};
use super::template::{self, Mirror, Pos, Rotation};
use crate::vanilla::feature::{Region, Tags};
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::RandomSource;

/// Horizontal `Direction`. The discriminant is `Direction.Plane.HORIZONTAL` order (NORTH, EAST,
/// SOUTH, WEST); [`Dir::data2d`] is `Direction.get2DDataValue` (SOUTH 0, WEST 1, NORTH 2, EAST 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    North,
    East,
    South,
    West,
}

impl Dir {
    pub const HORIZONTAL: [Dir; 4] = [Dir::North, Dir::East, Dir::South, Dir::West];

    /// `Direction.Plane.HORIZONTAL.getRandomDirection(random)`.
    pub fn random(r: &mut dyn RandomSource) -> Dir {
        Dir::HORIZONTAL[r.next_int_bound(4) as usize]
    }

    pub fn data2d(self) -> i32 {
        match self {
            Dir::South => 0,
            Dir::West => 1,
            Dir::North => 2,
            Dir::East => 3,
        }
    }

    pub fn from_data2d(v: i32) -> Dir {
        match v.rem_euclid(4) {
            0 => Dir::South,
            1 => Dir::West,
            2 => Dir::North,
            _ => Dir::East,
        }
    }

    pub fn step_x(self) -> i32 {
        match self {
            Dir::East => 1,
            Dir::West => -1,
            _ => 0,
        }
    }

    pub fn step_z(self) -> i32 {
        match self {
            Dir::South => 1,
            Dir::North => -1,
            _ => 0,
        }
    }

    pub fn opposite(self) -> Dir {
        match self {
            Dir::North => Dir::South,
            Dir::South => Dir::North,
            Dir::East => Dir::West,
            Dir::West => Dir::East,
        }
    }

    pub fn clockwise(self) -> Dir {
        match self {
            Dir::North => Dir::East,
            Dir::East => Dir::South,
            Dir::South => Dir::West,
            Dir::West => Dir::North,
        }
    }

    pub fn counter_clockwise(self) -> Dir {
        self.clockwise().opposite()
    }

    pub fn is_z_axis(self) -> bool {
        matches!(self, Dir::North | Dir::South)
    }

    /// Lower case name as used in block state properties.
    pub fn name(self) -> &'static str {
        match self {
            Dir::North => "north",
            Dir::East => "east",
            Dir::South => "south",
            Dir::West => "west",
        }
    }
}

/// The geometry part of a `StructurePiece`: bounding box plus orientation (with the derived
/// rotation and mirror applied by `placeBlock`).
#[derive(Debug, Clone)]
pub struct Frame {
    pub bb: BoundingBox,
    pub orientation: Option<Dir>,
    pub mirror: Mirror,
    pub rotation: Rotation,
    pub gen_depth: i32,
}

impl Frame {
    pub fn new(bb: BoundingBox, orientation: Option<Dir>, gen_depth: i32) -> Frame {
        let mut f = Frame {
            bb,
            orientation: None,
            mirror: Mirror::None,
            rotation: Rotation::None,
            gen_depth,
        };
        f.set_orientation(orientation);
        f
    }

    /// `StructurePiece.setOrientation`.
    pub fn set_orientation(&mut self, o: Option<Dir>) {
        self.orientation = o;
        let (mirror, rotation) = match o {
            Some(Dir::South) => (Mirror::LeftRight, Rotation::None),
            Some(Dir::West) => (Mirror::LeftRight, Rotation::Cw90),
            Some(Dir::East) => (Mirror::None, Rotation::Cw90),
            _ => (Mirror::None, Rotation::None),
        };
        self.mirror = mirror;
        self.rotation = rotation;
    }

    /// `StructurePiece.makeBoundingBox`.
    pub fn make_bb(
        x: i32,
        y: i32,
        z: i32,
        dir: Dir,
        width: i32,
        height: i32,
        depth: i32,
    ) -> BoundingBox {
        if dir.is_z_axis() {
            BoundingBox::new(x, y, z, x + width - 1, y + height - 1, z + depth - 1)
        } else {
            BoundingBox::new(x, y, z, x + depth - 1, y + height - 1, z + width - 1)
        }
    }

    pub fn world_x(&self, x: i32, z: i32) -> i32 {
        match self.orientation {
            Some(Dir::North | Dir::South) => self.bb.min_x + x,
            Some(Dir::West) => self.bb.max_x - z,
            Some(Dir::East) => self.bb.min_x + z,
            None => x,
        }
    }

    pub fn world_y(&self, y: i32) -> i32 {
        if self.orientation.is_none() {
            y
        } else {
            y + self.bb.min_y
        }
    }

    pub fn world_z(&self, x: i32, z: i32) -> i32 {
        match self.orientation {
            Some(Dir::North) => self.bb.max_z - z,
            Some(Dir::South) => self.bb.min_z + z,
            Some(Dir::West | Dir::East) => self.bb.min_z + x,
            None => z,
        }
    }

    pub fn world_pos(&self, x: i32, y: i32, z: i32) -> Pos {
        (self.world_x(x, z), self.world_y(y), self.world_z(x, z))
    }

    pub(super) fn target_in(&self, clip: &BoundingBox, (x, y, z): Pos) -> Option<Pos> {
        let p = self.world_pos(x, y, z);
        clip.contains(p.0, p.1, p.2).then_some(p)
    }
}

/// A hand written structure piece stored inside a [`Piece`].
pub trait LegacyPiece: Debug + Send + Sync {
    fn clone_box(&self) -> Box<dyn LegacyPiece>;
    fn frame(&self) -> &Frame;
    fn frame_mut(&mut self) -> &mut Frame;
    /// `StructurePiece.postProcess`. `random` is the decoration random of the structure step.
    fn post_process(&self, w: &mut Writer, random: &mut dyn RandomSource, reference: Pos);
    /// `addAdditionalSaveData` (id, BB, O and GD are written by the caller).
    fn save(&self, _tag: &mut Compound) {}
    /// A save-only copy for state that depends on actual decoration writes.
    fn placed_copy(&self, _g: &VanillaGenerator, _key: PieceKey) -> Option<Box<dyn LegacyPiece>> {
        None
    }
    /// Serialize a completed placement, leaving the cached start reusable. Some pieces
    /// change their one-shot flag solely when the target falls in the writable box.
    /// These transitions need no neighbouring decoration, RNG draws or plugin callbacks.
    fn save_placed(&self, tag: &mut Compound, _writable: &BoundingBox) {
        self.save(tag);
    }
}

impl Clone for Box<dyn LegacyPiece> {
    fn clone(&self) -> Self {
        self.clone_box()
    }
}

/// Wraps a legacy piece as a [`Piece`] (`ty` is the `StructurePieceType` id such as `minecraft:nefos`).
pub fn into_piece(ty: &'static str, p: Box<dyn LegacyPiece>) -> Piece {
    let f = p.frame();
    Piece {
        ty,
        bb: f.bb,
        depth: f.gen_depth,
        data: PieceData::Legacy(p),
    }
}

/// Parses `name[prop=value,...]` to a block state id (default state when no properties).
pub fn st(s: &str) -> u16 {
    parse_block_state(s)
}

/// Identifies a piece of a structure start: the structure, the chunk of its start and the index
/// among the pieces. Piece state that vanilla keeps across chunks (`hasPlacedSpider`) is keyed by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PieceKey {
    pub structure: usize,
    pub start: (i32, i32),
    pub index: usize,
}

/// Where a legacy piece writes: the decoration region clipped to the chunk box (`chunkBB`).
pub struct Writer<'a, 'b> {
    pub region: &'a mut Region<'b>,
    pub tags: &'a Tags,
    pub g: &'a VanillaGenerator,
    pub seed: i64,
    pub chunk: BoundingBox,
    pub frame: Frame,
    /// `canBeReplaced` override (default: always true).
    pub replace_filter: Option<fn(&Region, Pos) -> bool>,
    /// The piece being placed, when it is part of a structure start.
    pub key: Option<PieceKey>,
}

/// `StructurePiece.BlockSelector`: called per block with `(random, x, y, z, is_edge)`, returns the state.
pub type Selector<'s> = &'s mut dyn FnMut(&mut dyn RandomSource, i32, i32, i32, bool) -> u16;

impl<'a, 'b> Writer<'a, 'b> {
    pub fn new(
        region: &'a mut Region<'b>,
        tags: &'a Tags,
        g: &'a VanillaGenerator,
        seed: i64,
        chunk: BoundingBox,
        frame: Frame,
    ) -> Self {
        Writer {
            region,
            tags,
            g,
            seed,
            chunk,
            frame,
            replace_filter: None,
            key: None,
        }
    }

    pub fn world_pos(&self, x: i32, y: i32, z: i32) -> Pos {
        self.frame.world_pos(x, y, z)
    }

    /// `placeBlock` (clipped to the chunk box, rotated and mirrored by the piece orientation).
    pub fn place_block(&mut self, state: u16, x: i32, y: i32, z: i32) {
        let p = self.frame.world_pos(x, y, z);
        if !self.chunk.contains(p.0, p.1, p.2) {
            return;
        }
        if let Some(f) = self.replace_filter
            && !f(self.region, p)
        {
            return;
        }
        let mut s = state;
        if self.frame.mirror != Mirror::None {
            s = template::mirror_state(s, self.frame.mirror);
        }
        if self.frame.rotation != Rotation::None {
            s = template::rotate_state(s, self.frame.rotation);
        }
        self.region.set(p.0, p.1, p.2, s);
        if shape_check_block(s) {
            self.region.shape_marks.push(p);
        }
    }

    /// `getBlock`: air outside the chunk box.
    pub fn get_block(&self, x: i32, y: i32, z: i32) -> u16 {
        let p = self.frame.world_pos(x, y, z);
        if !self.chunk.contains(p.0, p.1, p.2) {
            0
        } else {
            self.region.get(p.0, p.1, p.2)
        }
    }

    pub fn is_air_at(&self, x: i32, y: i32, z: i32) -> bool {
        BlockState(u32::from(self.get_block(x, y, z))).is_air()
    }

    /// `isInterior`.
    pub fn is_interior(&self, x: i32, y: i32, z: i32) -> bool {
        let p = self.frame.world_pos(x, y + 1, z);
        self.chunk.contains(p.0, p.1, p.2)
            && p.1
                < self
                    .region
                    .height(crate::vanilla::feature::Hm::OceanFloorWg, p.0, p.2)
    }

    pub fn generate_air_box(&mut self, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    self.place_block(0, x, y, z);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn generate_box(
        &mut self,
        x0: i32,
        y0: i32,
        z0: i32,
        x1: i32,
        y1: i32,
        z1: i32,
        edge: u16,
        fill: u16,
        skip_air: bool,
    ) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    if !skip_air || !self.is_air_at(x, y, z) {
                        if y != y0 && y != y1 && x != x0 && x != x1 && z != z0 && z != z1 {
                            self.place_block(fill, x, y, z);
                        } else {
                            self.place_block(edge, x, y, z);
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn generate_box_selector(
        &mut self,
        x0: i32,
        y0: i32,
        z0: i32,
        x1: i32,
        y1: i32,
        z1: i32,
        skip_air: bool,
        random: &mut dyn RandomSource,
        selector: Selector,
    ) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    if !skip_air || !self.is_air_at(x, y, z) {
                        let edge = y == y0 || y == y1 || x == x0 || x == x1 || z == z0 || z == z1;
                        let s = selector(random, x, y, z, edge);
                        self.place_block(s, x, y, z);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn generate_maybe_box(
        &mut self,
        random: &mut dyn RandomSource,
        probability: f32,
        x0: i32,
        y0: i32,
        z0: i32,
        x1: i32,
        y1: i32,
        z1: i32,
        edge: u16,
        fill: u16,
        skip_air: bool,
        has_to_be_inside: bool,
    ) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    if !(random.next_float() > probability)
                        && (!skip_air || !self.is_air_at(x, y, z))
                        && (!has_to_be_inside || self.is_interior(x, y, z))
                    {
                        if y != y0 && y != y1 && x != x0 && x != x1 && z != z0 && z != z1 {
                            self.place_block(fill, x, y, z);
                        } else {
                            self.place_block(edge, x, y, z);
                        }
                    }
                }
            }
        }
    }

    pub fn maybe_generate_block(
        &mut self,
        random: &mut dyn RandomSource,
        probability: f32,
        x: i32,
        y: i32,
        z: i32,
        state: u16,
    ) {
        if random.next_float() < probability {
            self.place_block(state, x, y, z);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn generate_upper_half_sphere(
        &mut self,
        x0: i32,
        y0: i32,
        z0: i32,
        x1: i32,
        y1: i32,
        z1: i32,
        fill: u16,
        skip_air: bool,
    ) {
        let diag_x = (x1 - x0 + 1) as f32;
        let diag_y = (y1 - y0 + 1) as f32;
        let diag_z = (z1 - z0 + 1) as f32;
        let cx = x0 as f32 + diag_x / 2.0;
        let cz = z0 as f32 + diag_z / 2.0;
        for y in y0..=y1 {
            let ny = (y - y0) as f32 / diag_y;
            for x in x0..=x1 {
                let nx = (x as f32 - cx) / (diag_x * 0.5);
                for z in z0..=z1 {
                    let nz = (z as f32 - cz) / (diag_z * 0.5);
                    if !skip_air || !self.is_air_at(x, y, z) {
                        let dist = nx * nx + ny * ny + nz * nz;
                        if dist <= 1.05 {
                            self.place_block(fill, x, y, z);
                        }
                    }
                }
            }
        }
    }

    /// `isReplaceableByStructures`.
    pub fn replaceable_by_structures(state: u16) -> bool {
        let s = BlockState(u32::from(state));
        if s.is_air() {
            return true;
        }
        matches!(
            bd::name(s),
            Some(
                "minecraft:water"
                    | "minecraft:lava"
                    | "minecraft:glow_lichen"
                    | "minecraft:seagrass"
                    | "minecraft:tall_seagrass"
            )
        )
    }

    /// `fillColumnDown` (writes straight to the region, not rotated).
    pub fn fill_column_down(&mut self, state: u16, x: i32, start_y: i32, z: i32) {
        let (wx, mut wy, wz) = self.frame.world_pos(x, start_y, z);
        if self.chunk.contains(wx, wy, wz) {
            while Self::replaceable_by_structures(self.region.get(wx, wy, wz))
                && wy > self.region.min_y + 1
            {
                self.region.set(wx, wy, wz, state);
                wy -= 1;
            }
        }
    }

    /// Records the loot table of the chest-like block entity at world `p` (`setLootTable(table, random.nextLong())`).
    pub fn set_loot(&mut self, p: Pos, table: &str, random: &mut dyn RandomSource) {
        let seed = random.next_long();
        let id = bd::name(BlockState(u32::from(self.region.get(p.0, p.1, p.2))))
            .unwrap_or("minecraft:chest")
            .to_string();
        let mut c = self.region.block_entities.remove(&p).unwrap_or_default();
        c.insert("id", Tag::string(id));
        c.insert("x", p.0);
        c.insert("y", p.1);
        c.insert("z", p.2);
        c.insert("LootTable", Tag::string(table));
        c.insert("LootTableSeed", seed);
        self.region.block_entities.insert(p, c);
    }

    /// `StructurePiece.reorient`.
    pub fn reorient_chest(&self, p: Pos) -> u16 {
        let solid = |x: i32, z: i32| -> bool {
            let s = BlockState(u32::from(self.region.get(x, p.1, z)));
            bd::is_solid_render(s)
        };
        let is_chest = |x: i32, z: i32| {
            bd::name(BlockState(u32::from(self.region.get(x, p.1, z)))) == Some("minecraft:chest")
        };
        let mut solid_neighbor: Option<Dir> = None;
        for d in Dir::HORIZONTAL {
            let (nx, nz) = (p.0 + d.step_x(), p.2 + d.step_z());
            if is_chest(nx, nz) {
                return st("minecraft:chest[facing=north]");
            }
            if solid(nx, nz) {
                if solid_neighbor.is_some() {
                    solid_neighbor = None;
                    break;
                }
                solid_neighbor = Some(d);
            }
        }
        let facing = if let Some(d) = solid_neighbor {
            d.opposite()
        } else {
            let mut lock = Dir::North;
            if solid(p.0 + lock.step_x(), p.2 + lock.step_z()) {
                lock = lock.opposite();
            }
            if solid(p.0 + lock.step_x(), p.2 + lock.step_z()) {
                lock = lock.clockwise();
            }
            if solid(p.0 + lock.step_x(), p.2 + lock.step_z()) {
                lock = lock.opposite();
            }
            lock
        };
        st(&format!("minecraft:chest[facing={}]", facing.name()))
    }

    /// `createChest`: returns false when outside the chunk box or already a chest. Note that for the
    /// early `return blockState` branch of `reorient` the default state (facing north) is used.
    pub fn create_chest(
        &mut self,
        random: &mut dyn RandomSource,
        x: i32,
        y: i32,
        z: i32,
        table: &str,
    ) -> bool {
        let p = self.frame.world_pos(x, y, z);
        self.create_chest_at(random, p, table, None)
    }

    pub fn create_chest_at(
        &mut self,
        random: &mut dyn RandomSource,
        p: Pos,
        table: &str,
        state: Option<u16>,
    ) -> bool {
        if !self.chunk.contains(p.0, p.1, p.2)
            || bd::name(BlockState(u32::from(self.region.get(p.0, p.1, p.2))))
                == Some("minecraft:chest")
        {
            return false;
        }
        let s = state.unwrap_or_else(|| self.reorient_chest(p));
        self.region.set(p.0, p.1, p.2, s);
        self.set_loot(p, table, random);
        true
    }

    /// `createDispenser`.
    #[allow(clippy::too_many_arguments)]
    pub fn create_dispenser(
        &mut self,
        random: &mut dyn RandomSource,
        x: i32,
        y: i32,
        z: i32,
        facing: Dir,
        table: &str,
    ) -> bool {
        let p = self.frame.world_pos(x, y, z);
        if self.chunk.contains(p.0, p.1, p.2)
            && bd::name(BlockState(u32::from(self.region.get(p.0, p.1, p.2))))
                != Some("minecraft:dispenser")
        {
            self.place_block(
                st(&format!("minecraft:dispenser[facing={}]", facing.name())),
                x,
                y,
                z,
            );
            self.set_loot(p, table, random);
            true
        } else {
            false
        }
    }

    /// Places a `minecraft:mob_spawner` block entity for `entity` (e.g. `minecraft:blaze`) at world `p`.
    pub fn set_spawner(&mut self, p: Pos, entity: &str) {
        let mut c = Compound::new();
        c.insert("id", Tag::string("minecraft:mob_spawner"));
        c.insert("x", p.0);
        c.insert("y", p.1);
        c.insert("z", p.2);
        c.insert(
            "SpawnData",
            Compound::new().with("entity", Compound::new().with("id", Tag::string(entity))),
        );
        self.region.block_entities.insert(p, c);
    }
}

/// `StructurePiece.findCollisionPiece` over the frames of a piece list.
pub fn find_collision(pieces: &[Box<dyn LegacyPiece>], bb: &BoundingBox) -> Option<usize> {
    pieces.iter().position(|p| p.frame().bb.intersects(bb))
}

/// `StructurePiece.SHAPE_CHECK_BLOCKS`: blocks `placeBlock` marks for post processing.
pub fn shape_check_block(state: u16) -> bool {
    matches!(
        bd::name(BlockState(u32::from(state))),
        Some(
            "minecraft:nether_brick_fence"
                | "minecraft:torch"
                | "minecraft:wall_torch"
                | "minecraft:oak_fence"
                | "minecraft:spruce_fence"
                | "minecraft:dark_oak_fence"
                | "minecraft:pale_oak_fence"
                | "minecraft:acacia_fence"
                | "minecraft:birch_fence"
                | "minecraft:jungle_fence"
                | "minecraft:ladder"
                | "minecraft:iron_bars"
        )
    )
}

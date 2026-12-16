//! Rails: shapes, placement shape selection, curves and powered-rail propagation
//! (`BaseRailBlock`, `RailState`, `PoweredRailBlock`, `DetectorRailBlock`).
//!
//! Everything here is pure: the world is reached through [`RailWorld`], so the shape rules and
//! the 8-block power chain are tested without a running game. The `Game` implementation of the
//! trait and the block-change hooks are in `vehicles/track.rs`.

use composter_world::{BlockPos, BlockState};

/// `RailShape` in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum Shape {
    NorthSouth,
    EastWest,
    AscendingEast,
    AscendingWest,
    AscendingNorth,
    AscendingSouth,
    SouthEast,
    SouthWest,
    NorthWest,
    NorthEast,
}

impl Shape {
    pub fn parse(name: &str) -> Option<Shape> {
        Some(match name {
            "north_south" => Shape::NorthSouth,
            "east_west" => Shape::EastWest,
            "ascending_east" => Shape::AscendingEast,
            "ascending_west" => Shape::AscendingWest,
            "ascending_north" => Shape::AscendingNorth,
            "ascending_south" => Shape::AscendingSouth,
            "south_east" => Shape::SouthEast,
            "south_west" => Shape::SouthWest,
            "north_west" => Shape::NorthWest,
            "north_east" => Shape::NorthEast,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Shape::NorthSouth => "north_south",
            Shape::EastWest => "east_west",
            Shape::AscendingEast => "ascending_east",
            Shape::AscendingWest => "ascending_west",
            Shape::AscendingNorth => "ascending_north",
            Shape::AscendingSouth => "ascending_south",
            Shape::SouthEast => "south_east",
            Shape::SouthWest => "south_west",
            Shape::NorthWest => "north_west",
            Shape::NorthEast => "north_east",
        }
    }

    #[cfg(test)]
    pub fn is_curve(self) -> bool {
        matches!(
            self,
            Shape::SouthEast | Shape::SouthWest | Shape::NorthWest | Shape::NorthEast
        )
    }

    pub fn is_ascending(self) -> bool {
        matches!(
            self,
            Shape::AscendingEast
                | Shape::AscendingWest
                | Shape::AscendingNorth
                | Shape::AscendingSouth
        )
    }

/// `MinecartBehavior.EXITS`: the two ends of the track in block-local half steps
    /// (`[x, y, z]` each; an ascending end is one block lower).
    pub fn exits(self) -> [[i32; 3]; 2] {
        match self {
            Shape::NorthSouth => [[0, 0, -1], [0, 0, 1]],
            Shape::EastWest => [[-1, 0, 0], [1, 0, 0]],
            Shape::AscendingEast => [[-1, -1, 0], [1, 0, 0]],
            Shape::AscendingWest => [[-1, 0, 0], [1, -1, 0]],
            Shape::AscendingNorth => [[0, 0, -1], [0, -1, 1]],
            Shape::AscendingSouth => [[0, -1, -1], [0, 0, 1]],
            Shape::SouthEast => [[0, 0, 1], [1, 0, 0]],
            Shape::SouthWest => [[0, 0, 1], [-1, 0, 0]],
            Shape::NorthWest => [[0, 0, -1], [-1, 0, 0]],
            Shape::NorthEast => [[0, 0, -1], [1, 0, 0]],
        }
    }

    /// The horizontal neighbours this shape connects to (an ascending shape lists its flat end
    /// and the raised end; the raised end's rail is one block up).
    fn connections(self, pos: BlockPos) -> [BlockPos; 2] {
        let n = BlockPos::new(pos.x, pos.y, pos.z - 1);
        let s = BlockPos::new(pos.x, pos.y, pos.z + 1);
        let w = BlockPos::new(pos.x - 1, pos.y, pos.z);
        let e = BlockPos::new(pos.x + 1, pos.y, pos.z);
        let up = |p: BlockPos| BlockPos::new(p.x, p.y + 1, p.z);
        match self {
            Shape::NorthSouth => [n, s],
            Shape::EastWest => [w, e],
            Shape::AscendingEast => [w, up(e)],
            Shape::AscendingWest => [up(w), e],
            Shape::AscendingNorth => [up(n), s],
            Shape::AscendingSouth => [n, up(s)],
            Shape::SouthEast => [s, e],
            Shape::SouthWest => [s, w],
            Shape::NorthWest => [n, w],
            Shape::NorthEast => [n, e],
        }
    }
}

/// The four rail blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum RailKind {
    Normal,
    Powered,
    Detector,
    Activator,
}

impl RailKind {
    pub fn from_block(name: &str) -> Option<RailKind> {
        Some(match name {
            "minecraft:rail" => RailKind::Normal,
            "minecraft:powered_rail" => RailKind::Powered,
            "minecraft:detector_rail" => RailKind::Detector,
            "minecraft:activator_rail" => RailKind::Activator,
            _ => return None,
        })
    }

    pub fn block(self) -> &'static str {
        match self {
            RailKind::Normal => "minecraft:rail",
            RailKind::Powered => "minecraft:powered_rail",
            RailKind::Detector => "minecraft:detector_rail",
            RailKind::Activator => "minecraft:activator_rail",
        }
    }

    /// `isStraight`: every rail except the plain one stays straight (no curves).
    pub fn straight_only(self) -> bool {
        self != RailKind::Normal
    }

    /// Powered and activator rails carry the power chain.
    pub fn is_booster(self) -> bool {
        matches!(self, RailKind::Powered | RailKind::Activator)
    }
}

/// One rail block as the shape logic sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) struct Rail {
    pub kind: RailKind,
    pub shape: Shape,
    pub powered: bool,
    pub waterlogged: bool,
}

impl Rail {
    pub fn parse(state: BlockState) -> Option<Rail> {
        let kind = RailKind::from_block(composter_data::blocks::name(state)?)?;
        let mut rail = Rail {
            kind,
            shape: Shape::NorthSouth,
            powered: false,
            waterlogged: false,
        };
        for (name, value) in composter_data::blocks::properties(state) {
            match name {
                "shape" => rail.shape = Shape::parse(value)?,
                "powered" => rail.powered = value == "true",
                "waterlogged" => rail.waterlogged = value == "true",
                _ => {}
            }
        }
        Some(rail)
    }

    pub fn state(&self) -> Option<BlockState> {
        let shape = self.shape.name();
        let bool_text = |b: bool| if b { "true" } else { "false" };
        let powered = bool_text(self.powered);
        let wet = bool_text(self.waterlogged);
        match self.kind {
            RailKind::Normal => composter_data::blocks::state_from_properties(
                self.kind.block(),
                &[("shape", shape), ("waterlogged", wet)],
            ),
            _ => composter_data::blocks::state_from_properties(
                self.kind.block(),
                &[("shape", shape), ("powered", powered), ("waterlogged", wet)],
            ),
        }
    }
}

/// What the rail logic asks of the world.
pub(in crate::game) trait RailWorld {
    fn rail(&self, pos: BlockPos) -> Option<Rail>;
    /// `Level.hasNeighborSignal`: redstone power reaches the block from any side.
    fn has_signal(&self, pos: BlockPos) -> bool;
}

fn above(p: BlockPos) -> BlockPos {
    BlockPos::new(p.x, p.y + 1, p.z)
}

fn below(p: BlockPos) -> BlockPos {
    BlockPos::new(p.x, p.y - 1, p.z)
}

/// `RailState.getRail`: the rail at `pos`, or on the block above or below it.
fn neighbour_rail(world: &dyn RailWorld, pos: BlockPos) -> Option<(BlockPos, Rail)> {
    [pos, above(pos), below(pos)]
        .into_iter()
        .find_map(|p| world.rail(p).map(|r| (p, r)))
}

/// Whether the rail at `at` (a neighbour of `me`) has a free end pointing at `me`.
fn connects_to(at: BlockPos, rail: Rail, me: BlockPos) -> bool {
    rail.shape
        .connections(at)
        .iter()
        .any(|c| c.x == me.x && c.z == me.z && (c.y - me.y).abs() <= 1)
}

/// Number of rails `at` currently connects to (`RailState.countPotentialConnections`).
fn connection_count(world: &dyn RailWorld, at: BlockPos, rail: Rail) -> usize {
    rail.shape
        .connections(at)
        .iter()
        .filter(|c| neighbour_rail(world, **c).is_some_and(|(p, r)| connects_to(p, r, at)))
        .count()
}

/// `RailState.place`: the shape a rail placed at `pos` takes, given the rails around it.
#[cfg(test)]
pub(in crate::game) fn select_shape(
    world: &dyn RailWorld,
    pos: BlockPos,
    kind: RailKind,
    powered: bool,
) -> Shape {
    select_shape_from(world, pos, kind, powered, Shape::NorthSouth)
}

/// `RailState.place`: `current` is kept when the neighbours do not decide a shape (a lone
/// rail, or a straight rail with neighbours on both axes).
pub(in crate::game) fn select_shape_from(
    world: &dyn RailWorld,
    pos: BlockPos,
    kind: RailKind,
    powered: bool,
    current: Shape,
) -> Shape {
    let has = |dx: i32, dz: i32| {
        let p = BlockPos::new(pos.x + dx, pos.y, pos.z + dz);
        neighbour_rail(world, p)
            .is_some_and(|(at, r)| accepts(world, at, r, pos))
    };
    let (n, s, w, e) = (has(0, -1), has(0, 1), has(-1, 0), has(1, 0));
    let straight = kind.straight_only();
    let mut shape: Option<Shape> = None;
    if (n || s) && !w && !e {
        shape = Some(Shape::NorthSouth);
    }
    if (w || e) && !n && !s {
        shape = Some(Shape::EastWest);
    }
    if !straight {
        if s && e && !n && !w {
            shape = Some(Shape::SouthEast);
        }
        if s && w && !n && !e {
            shape = Some(Shape::SouthWest);
        }
        if n && w && !s && !e {
            shape = Some(Shape::NorthWest);
        }
        if n && e && !s && !w {
            shape = Some(Shape::NorthEast);
        }
    }
    if shape.is_none() {
        if (n || s) && (w || e) {
            shape = Some(current);
        } else if n || s {
            shape = Some(Shape::NorthSouth);
        } else if w || e {
            shape = Some(Shape::EastWest);
        }
        if !straight {
            if powered {
                if s && e {
                    shape = Some(Shape::SouthEast);
                }
                if w && s {
                    shape = Some(Shape::SouthWest);
                }
                if e && n {
                    shape = Some(Shape::NorthEast);
                }
                if n && w {
                    shape = Some(Shape::NorthWest);
                }
            } else {
                if n && w {
                    shape = Some(Shape::NorthWest);
                }
                if e && n {
                    shape = Some(Shape::NorthEast);
                }
                if w && s {
                    shape = Some(Shape::SouthWest);
                }
                if s && e {
                    shape = Some(Shape::SouthEast);
                }
            }
        }
    }
    let rail_above = |dx: i32, dz: i32| world.rail(BlockPos::new(pos.x + dx, pos.y + 1, pos.z + dz)).is_some();
    if shape == Some(Shape::NorthSouth) {
        if rail_above(0, -1) {
            shape = Some(Shape::AscendingNorth);
        }
        if rail_above(0, 1) {
            shape = Some(Shape::AscendingSouth);
        }
    }
    if shape == Some(Shape::EastWest) {
        if rail_above(1, 0) {
            shape = Some(Shape::AscendingEast);
        }
        if rail_above(-1, 0) {
            shape = Some(Shape::AscendingWest);
        }
    }
    shape.unwrap_or(current)
}

/// `RailState.canConnectTo`: the neighbour has a free connection (fewer than two) or already
/// points at `me`.
fn accepts(world: &dyn RailWorld, at: BlockPos, rail: Rail, me: BlockPos) -> bool {
    connects_to(at, rail, me) || connection_count(world, at, rail) < 2
}

/// The block changes after a rail was placed or a neighbour changed: the rail's own shape (and
/// its power) and the neighbours that now bend towards it. `pos` must hold a rail.
pub(in crate::game) fn update_after_change(
    world: &dyn RailWorld,
    pos: BlockPos,
) -> Vec<(BlockPos, Rail)> {
    let mut out = Vec::new();
    let Some(me) = world.rail(pos) else {
        return out;
    };
    let powered_now = if me.kind.is_booster() {
        powered_state(world, pos, me)
    } else {
        me.powered
    };
    let shape = select_shape_from(world, pos, me.kind, powered_now, me.shape);
    let mine = Rail {
        shape,
        powered: powered_now,
        ..me
    };
    if mine != me {
        out.push((pos, mine));
    }
    // Neighbours that this rail now connects to and that have a free end re-evaluate.
    for c in shape.connections(pos) {
        if let Some((at, r)) = neighbour_rail(world, c)
            && !r.shape.connections(at).iter().any(|x| x.x == pos.x && x.z == pos.z)
            && connection_count(world, at, r) < 2
        {
            let s = select_shape_from(world, at, r.kind, r.powered, r.shape);
            if s != r.shape {
                out.push((at, Rail { shape: s, ..r }));
            }
        }
    }
    out
}

/// `PoweredRailBlock.updateState`: whether the rail should be powered.
pub(in crate::game) fn powered_state(world: &dyn RailWorld, pos: BlockPos, rail: Rail) -> bool {
    if !rail.kind.is_booster() {
        return rail.powered;
    }
    world.has_signal(pos)
        || find_powered_rail_signal(world, pos, rail, true, 0)
        || find_powered_rail_signal(world, pos, rail, false, 0)
}

/// Longest chain of rails that carries the power.
pub const MAX_POWER_CHAIN: u32 = 8;

fn find_powered_rail_signal(
    world: &dyn RailWorld,
    pos: BlockPos,
    rail: Rail,
    forward: bool,
    depth: u32,
) -> bool {
    if depth >= MAX_POWER_CHAIN {
        return false;
    }
    let (mut x, mut y, mut z) = (pos.x, pos.y, pos.z);
    let mut check_below = true;
    let mut shape = rail.shape;
    match rail.shape {
        Shape::NorthSouth => {
            if forward {
                z += 1;
            } else {
                z -= 1;
            }
        }
        Shape::EastWest => {
            if forward {
                x -= 1;
            } else {
                x += 1;
            }
        }
        Shape::AscendingEast => {
            if forward {
                x -= 1;
            } else {
                x += 1;
                y += 1;
                check_below = false;
            }
            shape = Shape::EastWest;
        }
        Shape::AscendingWest => {
            if forward {
                x -= 1;
                y += 1;
                check_below = false;
            } else {
                x += 1;
            }
            shape = Shape::EastWest;
        }
        Shape::AscendingNorth => {
            if forward {
                z += 1;
            } else {
                z -= 1;
                y += 1;
                check_below = false;
            }
            shape = Shape::NorthSouth;
        }
        Shape::AscendingSouth => {
            if forward {
                z += 1;
                y += 1;
                check_below = false;
            } else {
                z -= 1;
            }
            shape = Shape::NorthSouth;
        }
        _ => return false,
    }
    same_rail_with_power(world, BlockPos::new(x, y, z), rail.kind, forward, depth, shape)
        || (check_below
            && same_rail_with_power(
                world,
                BlockPos::new(x, y - 1, z),
                rail.kind,
                forward,
                depth,
                shape,
            ))
}

fn same_rail_with_power(
    world: &dyn RailWorld,
    pos: BlockPos,
    kind: RailKind,
    forward: bool,
    depth: u32,
    dir: Shape,
) -> bool {
    let Some(rail) = world.rail(pos).filter(|r| r.kind == kind) else {
        return false;
    };
    let ns = matches!(
        rail.shape,
        Shape::NorthSouth | Shape::AscendingNorth | Shape::AscendingSouth
    );
    let ew = matches!(
        rail.shape,
        Shape::EastWest | Shape::AscendingEast | Shape::AscendingWest
    );
    if (dir == Shape::EastWest && ns) || (dir == Shape::NorthSouth && ew) {
        return false;
    }
    rail.powered
        && (world.has_signal(pos)
            || find_powered_rail_signal(world, pos, rail, forward, depth + 1))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[derive(Default)]
    pub(in crate::game) struct Grid {
        pub rails: HashMap<(i32, i32, i32), Rail>,
        pub signals: Vec<(i32, i32, i32)>,
    }

    impl Grid {
        pub fn put(&mut self, x: i32, y: i32, z: i32, kind: RailKind, shape: Shape, powered: bool) {
            self.rails.insert(
                (x, y, z),
                Rail {
                    kind,
                    shape,
                    powered,
                    waterlogged: false,
                },
            );
        }
    }

    impl RailWorld for Grid {
        fn rail(&self, pos: BlockPos) -> Option<Rail> {
            self.rails.get(&(pos.x, pos.y, pos.z)).copied()
        }
        fn has_signal(&self, pos: BlockPos) -> bool {
            self.signals.contains(&(pos.x, pos.y, pos.z))
        }
    }

    fn p(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z)
    }

    #[test]
    fn every_shape_name_round_trips_and_exits_are_opposed() {
        for name in [
            "north_south",
            "east_west",
            "ascending_east",
            "ascending_west",
            "ascending_north",
            "ascending_south",
            "south_east",
            "south_west",
            "north_west",
            "north_east",
        ] {
            let shape = Shape::parse(name).unwrap();
            assert_eq!(shape.name(), name);
            let [a, b] = shape.exits();
            assert_ne!(a, b);
        }
    }

    #[test]
    fn rail_block_states_round_trip() {
        for kind in [
            RailKind::Normal,
            RailKind::Powered,
            RailKind::Detector,
            RailKind::Activator,
        ] {
            let rail = Rail {
                kind,
                shape: Shape::AscendingWest,
                powered: kind != RailKind::Normal,
                waterlogged: false,
            };
            let state = rail.state().expect("block state");
            assert_eq!(Rail::parse(state), Some(rail));
        }
    }

    #[test]
    fn lone_rail_runs_north_south_and_follows_a_neighbour() {
        let mut g = Grid::default();
        assert_eq!(
            select_shape(&g, p(0, 64, 0), RailKind::Normal, false),
            Shape::NorthSouth
        );
        g.put(1, 64, 0, RailKind::Normal, Shape::EastWest, false);
        assert_eq!(
            select_shape(&g, p(0, 64, 0), RailKind::Normal, false),
            Shape::EastWest
        );
    }

    #[test]
    fn a_plain_rail_curves_but_a_powered_rail_stays_straight() {
        let mut g = Grid::default();
        g.put(0, 64, 1, RailKind::Normal, Shape::NorthSouth, false);
        g.put(1, 64, 0, RailKind::Normal, Shape::EastWest, false);
        assert_eq!(
            select_shape(&g, p(0, 64, 0), RailKind::Normal, false),
            Shape::SouthEast
        );
        assert!(
            !select_shape(&g, p(0, 64, 0), RailKind::Powered, false).is_curve(),
            "powered rails never curve"
        );
    }

    #[test]
    fn a_rail_next_to_a_raised_rail_ascends() {
        let mut g = Grid::default();
        g.put(0, 64, -1, RailKind::Normal, Shape::NorthSouth, false);
        g.put(0, 65, -2, RailKind::Normal, Shape::NorthSouth, false);
        assert_eq!(
            select_shape(&g, p(0, 64, -1), RailKind::Normal, false),
            Shape::AscendingNorth
        );
    }

    #[test]
    fn power_travels_at_most_eight_rails() {
        // A source beside rail 0, rails 0..=9 along the x axis.
        // The rail beside the source plus eight more.
        for (len, expect_last) in [(9usize, true), (10usize, false)] {
            let mut g = Grid::default();
            for i in 0..len as i32 {
                g.put(i, 64, 0, RailKind::Powered, Shape::EastWest, false);
            }
            g.signals.push((0, 64, 0));
            let last = *g.rails.get(&(len as i32 - 1, 64, 0)).unwrap();
            // Rails between the source and the last one are lit (a lit chain carries power).
            for i in 0..len as i32 - 1 {
                g.rails.get_mut(&(i, 64, 0)).unwrap().powered = true;
            }
            assert_eq!(
                powered_state(&g, p(len as i32 - 1, 64, 0), last),
                expect_last,
                "chain of {len}"
            );
        }
    }

    #[test]
    fn an_unpowered_gap_stops_the_chain() {
        let mut g = Grid::default();
        for i in 0..4 {
            g.put(i, 64, 0, RailKind::Powered, Shape::EastWest, i != 2);
        }
        g.signals.push((0, 64, 0));
        let end = g.rail(p(3, 64, 0)).unwrap();
        assert!(!powered_state(&g, p(3, 64, 0), end));
    }

    #[test]
    fn activator_rails_do_not_take_power_from_powered_rails() {
        let mut g = Grid::default();
        g.put(0, 64, 0, RailKind::Powered, Shape::EastWest, true);
        g.put(1, 64, 0, RailKind::Activator, Shape::EastWest, false);
        g.signals.push((0, 64, 0));
        let a = g.rail(p(1, 64, 0)).unwrap();
        assert!(!powered_state(&g, p(1, 64, 0), a));
    }
}

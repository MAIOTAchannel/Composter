//! Table-driven checks of known vanilla outcomes on a small in-memory world.

use std::collections::HashMap;

use composter_data::{blocks, items};
use composter_world::{BlockPos, BlockState, Face, Position, Rotation};

use crate::*;

#[derive(Default, Clone)]
struct World {
    map: HashMap<BlockPos, BlockState>,
}

impl BlockView for World {
    fn block(&self, pos: BlockPos) -> Option<BlockState> {
        Some(self.map.get(&pos).copied().unwrap_or(BlockState::AIR))
    }
}

impl BlockWorld for World {
    fn set_block(&mut self, pos: BlockPos, state: BlockState) {
        self.map.insert(pos, state);
    }
}

impl World {
    fn set(&mut self, x: i32, y: i32, z: i32, spec: &str) -> &mut Self {
        self.map.insert(BlockPos::new(x, y, z), st(spec));
        self
    }

    fn get(&self, x: i32, y: i32, z: i32) -> BlockState {
        self.block(BlockPos::new(x, y, z)).unwrap()
    }

    /// A stone floor at y = 0 covering -8..=8.
    fn floor() -> World {
        let mut w = World::default();
        for x in -8..=8 {
            for z in -8..=8 {
                w.set(x, 0, z, "stone");
            }
        }
        w
    }
}

struct NoWorld;

impl BlockView for NoWorld {
    fn block(&self, _: BlockPos) -> Option<BlockState> {
        None
    }
}

/// `"oak_stairs[facing=north,half=top]"` to a state.
fn st(spec: &str) -> BlockState {
    let (name, props) = match spec.split_once('[') {
        Some((n, p)) => (n, p.trim_end_matches(']')),
        None => (spec, ""),
    };
    let props: Vec<(&str, &str)> = props
        .split(',')
        .filter(|p| !p.is_empty())
        .map(|p| p.split_once('=').unwrap())
        .collect();
    blocks::state_from_properties(&format!("minecraft:{name}"), &props)
        .unwrap_or_else(|| panic!("bad state {spec}"))
}

/// Describes a state as `name[k=v,...]`.
fn show(s: BlockState) -> String {
    let props: Vec<String> = blocks::properties(s)
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    format!(
        "{}[{}]",
        blocks::name(s).unwrap().trim_start_matches("minecraft:"),
        props.join(",")
    )
}

fn p(s: BlockState, key: &str) -> &'static str {
    blocks::properties(s)
        .find(|(k, _)| *k == key)
        .unwrap_or_else(|| panic!("{} has no {key}", show(s)))
        .1
}

/// Yaw of a player looking in `dir` (Java: 0 = south, 90 = west).
fn yaw(dir: &str) -> f32 {
    match dir {
        "south" => 0.0,
        "west" => 90.0,
        "north" => 180.0,
        "east" => 270.0,
        _ => panic!(),
    }
}

fn face(f: &str) -> Face {
    match f {
        "up" => Face::Up,
        "down" => Face::Down,
        "north" => Face::North,
        "south" => Face::South,
        "west" => Face::West,
        "east" => Face::East,
        _ => panic!(),
    }
}

fn ctx(
    at: (i32, i32, i32),
    f: &str,
    cursor_y: f32,
    look: &str,
    pitch: f32,
    sneak: bool,
) -> UseContext {
    UseContext {
        clicked: BlockPos::new(at.0, at.1, at.2),
        face: face(f),
        cursor: [0.5, cursor_y, 0.5],
        player_feet: Position {
            x: 0.5,
            y: 1.0,
            z: 0.5,
        },
        player_rotation: Rotation {
            yaw: yaw(look),
            pitch,
        },
        sneaking: sneak,
    }
}

fn item(name: &str) -> u32 {
    items::id(&format!("minecraft:{name}")).unwrap_or_else(|| panic!("no item {name}"))
}

type Changes = Option<Vec<(BlockPos, BlockState)>>;

/// Places `item_name` on the clicked face at `at` looking `look`.
fn place(
    w: &World,
    item_name: &str,
    at: (i32, i32, i32),
    f: &str,
    cursor_y: f32,
    look: &str,
) -> Changes {
    placement(w, item(item_name), &ctx(at, f, cursor_y, look, 0.0, false))
}

fn first(r: Changes) -> String {
    show(r.expect("placement failed")[0].1)
}

fn prop_of(r: Changes, key: &str) -> &'static str {
    p(r.expect("placement failed")[0].1, key)
}

fn pos(x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(x, y, z)
}

#[test]
fn stairs_follow_player_and_half() {
    let w = World::floor();
    assert_eq!(
        first(place(&w, "oak_stairs", (0, 0, 0), "up", 1.0, "north")),
        "oak_stairs[facing=north,half=bottom,shape=straight,waterlogged=false]"
    );
    let mut w = World::floor();
    w.set(0, 1, 0, "stone");
    // The upper half of a side face gives an upside-down stair in the next block over.
    let r = place(&w, "oak_stairs", (0, 1, 0), "east", 0.8, "south").unwrap();
    assert_eq!(r[0].0, pos(1, 1, 0));
    assert_eq!((p(r[0].1, "half"), p(r[0].1, "facing")), ("top", "south"));
    let r = place(&w, "oak_stairs", (0, 1, 0), "east", 0.2, "south");
    assert_eq!(prop_of(r, "half"), "bottom");
    // The bottom face gives top stairs below the clicked block.
    w.set(4, 3, 4, "stone");
    let r = place(&w, "oak_stairs", (4, 3, 4), "down", 0.0, "south").unwrap();
    assert_eq!((r[0].0, p(r[0].1, "half")), (pos(4, 2, 4), "top"));
}

#[test]
fn stairs_corners() {
    let mut w = World::floor();
    w.set(0, 1, 0, "oak_stairs[facing=north,half=bottom]");
    // A stair facing east whose back is the north-facing stair: outer corner.
    let r = place(&w, "oak_stairs", (-1, 0, 0), "up", 1.0, "east").unwrap();
    assert_eq!(r[0].0, pos(-1, 1, 0));
    assert_eq!(
        (p(r[0].1, "facing"), p(r[0].1, "shape")),
        ("east", "outer_left")
    );
    // A stair facing east with the north-facing stair in front: inner corner.
    let r = place(&w, "oak_stairs", (1, 0, 0), "up", 1.0, "east").unwrap();
    assert_eq!(
        (p(r[0].1, "facing"), p(r[0].1, "shape")),
        ("east", "inner_left")
    );
    // Mirror images.
    let r = place(&w, "oak_stairs", (1, 0, 0), "up", 1.0, "west");
    assert_eq!(prop_of(r, "shape"), "outer_right");
    let r = place(&w, "oak_stairs", (-1, 0, 0), "up", 1.0, "west");
    assert_eq!(prop_of(r, "shape"), "inner_right");
    // The neighbour reshapes when the new stair appears.
    let mut w = World::floor();
    w.set(0, 1, 0, "oak_stairs[facing=east,half=bottom]");
    w.set(1, 1, 0, "oak_stairs[facing=north,half=bottom]");
    assert_eq!(
        neighbor_changed(&w, pos(0, 1, 0), Face::East),
        NeighborUpdate::Changed(st("oak_stairs[facing=east,half=bottom,shape=outer_left]"))
    );
}

#[test]
fn pillars_use_the_clicked_axis() {
    let mut w = World::floor();
    w.set(0, 1, 0, "stone");
    for (f, axis) in [("up", "y"), ("east", "x"), ("north", "z")] {
        let r = place(&w, "oak_log", (0, 1, 0), f, 0.5, "south");
        assert_eq!(prop_of(r, "axis"), axis, "face {f}");
    }
    let r = place(&w, "iron_chain", (0, 1, 0), "west", 0.5, "south");
    assert_eq!(prop_of(r, "axis"), "x");
}

#[test]
fn torches_stand_or_hang_on_walls() {
    let mut w = World::floor();
    assert_eq!(
        first(place(&w, "torch", (0, 0, 0), "up", 1.0, "south")),
        "torch[]"
    );
    // On the east side of a stone block: wall torch pointing east (away from the wall).
    w.set(0, 1, 0, "stone");
    let r = place(&w, "torch", (0, 1, 0), "east", 0.5, "west").unwrap();
    assert_eq!(r[0].0, pos(1, 1, 0));
    assert_eq!(show(r[0].1), "wall_torch[facing=east]");
    // Glass is a full block, so a torch sticks to it; leaves and fences refuse.
    // (Up in the air, so the torch cannot fall back to standing on the floor.)
    w.set(0, 4, 2, "glass");
    assert!(place(&w, "torch", (0, 4, 2), "east", 0.5, "west").is_some());
    w.set(0, 4, 4, "oak_leaves");
    assert!(place(&w, "torch", (0, 4, 4), "east", 0.5, "west").is_none());
    w.set(0, 4, 6, "oak_fence");
    assert!(place(&w, "torch", (0, 4, 6), "east", 0.5, "west").is_none());
    // The top of a fence post can hold a torch.
    assert_eq!(
        first(place(&w, "torch", (0, 4, 6), "up", 1.0, "west")),
        "torch[]"
    );
    // Not on the underside of a block.
    assert!(place(&w, "torch", (0, 1, 0), "down", 0.0, "south").is_none());
    // Signs, soul torches.
    let r = place(&w, "oak_sign", (3, 0, 3), "up", 1.0, "north");
    assert_eq!(prop_of(r, "rotation"), "0");
    let r = place(&w, "oak_sign", (3, 0, 3), "up", 1.0, "south");
    assert_eq!(prop_of(r, "rotation"), "8");
    assert_eq!(
        first(place(&w, "oak_sign", (0, 1, 0), "east", 0.5, "west")),
        "oak_wall_sign[facing=east,waterlogged=false]"
    );
    assert_eq!(
        first(place(&w, "soul_torch", (0, 1, 0), "east", 0.5, "west")),
        "soul_wall_torch[facing=east]"
    );
}

#[test]
fn torch_pops_when_support_goes() {
    let mut w = World::floor();
    w.set(0, 1, 0, "torch");
    w.set(3, 1, 0, "wall_torch[facing=east]");
    w.set(2, 1, 0, "stone");
    assert_eq!(
        neighbor_changed(&w, pos(0, 1, 0), Face::Down),
        NeighborUpdate::Unchanged
    );
    w.set(0, 0, 0, "air");
    assert_eq!(
        neighbor_changed(&w, pos(0, 1, 0), Face::Down),
        NeighborUpdate::Break
    );
    assert_eq!(
        neighbor_changed(&w, pos(3, 1, 0), Face::West),
        NeighborUpdate::Unchanged
    );
    w.set(2, 1, 0, "air");
    assert_eq!(
        neighbor_changed(&w, pos(3, 1, 0), Face::West),
        NeighborUpdate::Break
    );
    // Other directions do not matter to a wall torch.
    assert_eq!(
        neighbor_changed(&w, pos(3, 1, 0), Face::Up),
        NeighborUpdate::Unchanged
    );
}

#[test]
fn fences_connect_both_ways() {
    let mut w = World::floor();
    w.set(0, 1, 0, "oak_fence");
    let r = place(&w, "oak_fence", (1, 0, 0), "up", 1.0, "south").unwrap();
    assert_eq!(r[0].0, pos(1, 1, 0));
    assert_eq!(p(r[0].1, "west"), "true");
    assert_eq!(p(r[0].1, "east"), "false");
    let applied = apply_changes(&mut w, &r, CASCADE_LIMIT);
    assert_eq!(p(w.get(0, 1, 0), "east"), "true");
    assert!(applied.iter().any(|a| a.pos == pos(0, 1, 0)));
    // A nether brick fence does not join a wooden one.
    let r = place(&w, "nether_brick_fence", (-1, 0, 0), "up", 1.0, "south");
    assert_eq!(prop_of(r, "east"), "false");
    // A solid block next to a fence connects.
    w.set(0, 1, 3, "stone");
    let r = place(&w, "oak_fence", (0, 0, 2), "up", 1.0, "south");
    assert_eq!(prop_of(r, "south"), "true");
}

#[test]
fn panes_walls_and_gates() {
    let mut w = World::floor();
    w.set(0, 1, 0, "stone");
    let r = place(&w, "glass_pane", (1, 0, 0), "up", 1.0, "south").unwrap();
    assert_eq!(p(r[0].1, "west"), "true");
    assert_eq!(p(r[0].1, "north"), "false");
    // Walls: a low wall next to stone; a post when it ends.
    let r = place(&w, "cobblestone_wall", (1, 0, 0), "up", 1.0, "south").unwrap();
    assert_eq!((p(r[0].1, "west"), p(r[0].1, "up")), ("low", "true"));
    // A wall below a block that covers the arm turns tall.
    let mut w = World::floor();
    w.set(0, 1, 0, "cobblestone_wall[east=low]");
    w.set(1, 1, 0, "cobblestone_wall[west=low]");
    w.set(0, 2, 0, "stone");
    w.set(1, 2, 0, "stone");
    let n = neighbor_changed(&w, pos(0, 1, 0), Face::Up);
    let NeighborUpdate::Changed(s) = n else {
        panic!("{n:?}")
    };
    assert_eq!((p(s, "east"), p(s, "up")), ("tall", "true"));
    // Fence gate: in_wall next to walls, facing the player.
    let mut w = World::floor();
    w.set(1, 1, 0, "cobblestone_wall");
    assert_eq!(
        first(place(&w, "oak_fence_gate", (0, 0, 0), "up", 1.0, "south")),
        "oak_fence_gate[facing=south,in_wall=true,open=false,powered=false]"
    );
    let r = place(&w, "oak_fence_gate", (0, 0, 2), "up", 1.0, "east");
    assert_eq!(prop_of(r, "in_wall"), "false");
    // A fence connects to a gate only along the gate's opening axis.
    w.set(5, 1, 0, "oak_fence_gate[facing=south]");
    let r = place(&w, "oak_fence", (4, 0, 0), "up", 1.0, "south");
    assert_eq!(prop_of(r, "east"), "true");
    let r = place(&w, "oak_fence", (5, 0, 1), "up", 1.0, "south");
    assert_eq!(prop_of(r, "north"), "false");
}

#[test]
fn doors_have_two_halves_and_a_hinge() {
    let w = World::floor();
    let r = place(&w, "oak_door", (0, 0, 0), "up", 1.0, "south").unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!((r[0].0, r[1].0), (pos(0, 1, 0), pos(0, 2, 0)));
    assert_eq!((p(r[0].1, "half"), p(r[1].1, "half")), ("lower", "upper"));
    assert_eq!(p(r[0].1, "facing"), "south");
    assert_eq!(p(r[0].1, "hinge"), "left");
    // Next to a door on its left (east of a player facing south): the hinge goes right.
    let mut w = World::floor();
    w.set(1, 1, 0, "oak_door[half=lower,facing=south]");
    w.set(1, 2, 0, "oak_door[half=upper,facing=south]");
    let r = place(&w, "oak_door", (0, 0, 0), "up", 1.0, "south");
    assert_eq!(prop_of(r, "hinge"), "right");
    // No room above: no door.
    let mut w = World::floor();
    w.set(0, 2, 0, "stone");
    assert!(place(&w, "oak_door", (0, 0, 0), "up", 1.0, "south").is_none());
    // Not on air.
    assert!(place(&World::default(), "oak_door", (0, 0, 0), "up", 1.0, "south").is_none());
}

#[test]
fn door_breaks_with_its_support_and_other_half() {
    let mut w = World::floor();
    let r = place(&w, "oak_door", (0, 0, 0), "up", 1.0, "south").unwrap();
    apply_changes(&mut w, &r, CASCADE_LIMIT);
    // Removing the floor pops the door and its upper half; only one of them drops.
    let applied = apply_changes(&mut w, &[(pos(0, 0, 0), BlockState::AIR)], CASCADE_LIMIT);
    assert_eq!(w.get(0, 1, 0), BlockState::AIR);
    assert_eq!(w.get(0, 2, 0), BlockState::AIR);
    assert_eq!(
        applied.iter().filter(|a| a.popped).count(),
        1,
        "{applied:?}"
    );
    // Breaking one half removes the other.
    w.set(0, 0, 0, "stone");
    let r = place(&w, "oak_door", (0, 0, 0), "up", 1.0, "south").unwrap();
    apply_changes(&mut w, &r, CASCADE_LIMIT);
    let extra = on_removed(&w, pos(0, 2, 0), w.get(0, 2, 0));
    assert_eq!(extra, vec![(pos(0, 1, 0), BlockState::AIR)]);
    let extra = on_removed(&w, pos(0, 1, 0), w.get(0, 1, 0));
    assert_eq!(extra, vec![(pos(0, 2, 0), BlockState::AIR)]);
}

#[test]
fn plants_need_ground() {
    let mut w = World::floor();
    w.set(0, 0, 0, "grass_block");
    assert!(place(&w, "poppy", (0, 0, 0), "up", 1.0, "south").is_some());
    assert!(
        place(&w, "poppy", (2, 0, 2), "up", 1.0, "south").is_none(),
        "stone is no ground"
    );
    assert!(place(&w, "oak_sapling", (0, 0, 0), "up", 1.0, "south").is_some());
    // Tall plants: two halves.
    let r = place(&w, "sunflower", (0, 0, 0), "up", 1.0, "south").unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(p(r[1].1, "half"), "upper");
    // Crops need farmland.
    w.set(3, 0, 3, "farmland");
    assert!(place(&w, "wheat_seeds", (3, 0, 3), "up", 1.0, "south").is_some());
    assert!(place(&w, "wheat_seeds", (0, 0, 0), "up", 1.0, "south").is_none());
    // Sugar cane needs water next to the sand.
    w.set(5, 0, 5, "sand");
    assert!(place(&w, "sugar_cane", (5, 0, 5), "up", 1.0, "south").is_none());
    w.set(6, 0, 5, "water");
    assert!(place(&w, "sugar_cane", (5, 0, 5), "up", 1.0, "south").is_some());
    // Removing the ground pops a flower.
    let mut w = World::floor();
    w.set(0, 0, 0, "grass_block");
    w.set(0, 1, 0, "poppy");
    assert_eq!(
        neighbor_changed(&w, pos(0, 1, 0), Face::Down),
        NeighborUpdate::Unchanged
    );
    w.set(0, 0, 0, "air");
    assert_eq!(
        neighbor_changed(&w, pos(0, 1, 0), Face::Down),
        NeighborUpdate::Break
    );
    // ... and both halves of a tall plant.
    let mut w = World::floor();
    w.set(0, 0, 0, "grass_block");
    let r = place(&w, "sunflower", (0, 0, 0), "up", 1.0, "south").unwrap();
    apply_changes(&mut w, &r, CASCADE_LIMIT);
    apply_changes(&mut w, &[(pos(0, 0, 0), BlockState::AIR)], CASCADE_LIMIT);
    assert_eq!(w.get(0, 1, 0), BlockState::AIR);
    assert_eq!(w.get(0, 2, 0), BlockState::AIR);
}

#[test]
fn slabs_stack_and_waterlog() {
    let mut w = World::floor();
    assert_eq!(
        first(place(&w, "oak_slab", (0, 0, 0), "up", 1.0, "south")),
        "oak_slab[type=bottom,waterlogged=false]"
    );
    // Upper half of a side face: top slab.
    w.set(0, 1, 0, "stone");
    let r = place(&w, "oak_slab", (0, 1, 0), "east", 0.9, "south").unwrap();
    assert_eq!((r[0].0, p(r[0].1, "type")), (pos(1, 1, 0), "top"));
    // Slab on a bottom slab (top face): double, at the slab's own position.
    w.set(3, 1, 3, "oak_slab[type=bottom]");
    let r = place(&w, "oak_slab", (3, 1, 3), "up", 1.0, "south").unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!((r[0].0, p(r[0].1, "type")), (pos(3, 1, 3), "double"));
    // Another kind of slab does not merge: it goes on top instead.
    let r = place(&w, "stone_slab", (3, 1, 3), "up", 1.0, "south").unwrap();
    assert_eq!(r[0].0, pos(3, 2, 3));
    // Side face above the middle of a bottom slab merges too; below the middle it does not.
    let r = place(&w, "oak_slab", (3, 1, 3), "east", 0.8, "south").unwrap();
    assert_eq!(r[0].0, pos(3, 1, 3));
    let r = place(&w, "oak_slab", (3, 1, 3), "east", 0.2, "south").unwrap();
    assert_eq!(r[0].0, pos(4, 1, 3));
    // A double slab cannot be extended.
    w.set(6, 1, 6, "oak_slab[type=double]");
    let r = place(&w, "oak_slab", (6, 1, 6), "up", 1.0, "south").unwrap();
    assert_eq!(r[0].0, pos(6, 2, 6));
    // Replacing a water source waterlogs; flowing water does not.
    w.set(8, 1, 0, "water");
    let r = place(&w, "oak_slab", (8, 0, 0), "up", 1.0, "south");
    assert_eq!(prop_of(r, "waterlogged"), "true");
    let r = place(&w, "oak_stairs", (8, 0, 0), "up", 1.0, "south");
    assert_eq!(prop_of(r, "waterlogged"), "true");
    w.set(8, 1, 2, "water[level=3]");
    let r = place(&w, "oak_slab", (8, 0, 2), "up", 1.0, "south");
    assert_eq!(prop_of(r, "waterlogged"), "false");
}

#[test]
fn stacking_blocks() {
    let mut w = World::floor();
    w.set(0, 1, 0, "snow[layers=2]");
    let r = place(&w, "snow", (0, 1, 0), "up", 1.0, "south").unwrap();
    assert_eq!((r[0].0, p(r[0].1, "layers")), (pos(0, 1, 0), "3"));
    w.set(2, 1, 0, "candle[candles=3]");
    let r = place(&w, "candle", (2, 1, 0), "up", 0.5, "south").unwrap();
    assert_eq!((r[0].0, p(r[0].1, "candles")), (pos(2, 1, 0), "4"));
    // Sneaking places a new candle above instead (which a candle cannot support).
    let c = ctx((2, 1, 0), "up", 0.5, "south", 0.0, true);
    assert!(placement(&w, item("candle"), &c).is_none());
    // A full set cannot take another.
    w.set(2, 1, 0, "candle[candles=4]");
    assert!(place(&w, "candle", (2, 1, 0), "up", 0.5, "south").is_none());
    w.set(4, 1, 0, "sea_pickle[pickles=2]");
    let r = place(&w, "sea_pickle", (4, 1, 0), "up", 0.5, "south").unwrap();
    assert_eq!((r[0].0, p(r[0].1, "pickles")), (pos(4, 1, 0), "3"));
    w.set(6, 1, 0, "turtle_egg[eggs=1]");
    let r = place(&w, "turtle_egg", (6, 1, 0), "up", 0.5, "south").unwrap();
    assert_eq!(p(r[0].1, "eggs"), "2");
}

#[test]
fn facing_conventions() {
    let w = World::floor();
    // Furnace-like blocks and glazed terracotta face the player.
    assert_eq!(
        prop_of(
            place(&w, "furnace", (0, 0, 0), "up", 1.0, "north"),
            "facing"
        ),
        "south"
    );
    assert_eq!(
        prop_of(
            place(
                &w,
                "magenta_glazed_terracotta",
                (0, 0, 0),
                "up",
                1.0,
                "east"
            ),
            "facing"
        ),
        "west"
    );
    assert_eq!(
        prop_of(
            place(&w, "carved_pumpkin", (0, 0, 0), "up", 1.0, "west"),
            "facing"
        ),
        "east"
    );
    // Chests are single and face the player.
    assert_eq!(
        first(place(&w, "chest", (0, 0, 0), "up", 1.0, "south")),
        "chest[facing=north,type=single,waterlogged=false]"
    );
    // Anvils turn clockwise from the player's direction.
    assert_eq!(
        prop_of(place(&w, "anvil", (0, 0, 0), "up", 1.0, "south"), "facing"),
        "west"
    );
    // Barrel, dispenser, observer: from the nearest looking direction.
    let flat = ctx((0, 0, 0), "up", 1.0, "south", 0.0, false);
    assert_eq!(
        prop_of(placement(&w, item("barrel"), &flat), "facing"),
        "north"
    );
    let down = ctx((0, 0, 0), "up", 1.0, "south", 90.0, false);
    assert_eq!(
        prop_of(placement(&w, item("barrel"), &down), "facing"),
        "up"
    );
    assert_eq!(
        prop_of(placement(&w, item("dispenser"), &down), "facing"),
        "up"
    );
    assert_eq!(
        prop_of(placement(&w, item("observer"), &down), "facing"),
        "down"
    );
    // Hoppers point down on top faces and away from the clicked side otherwise; end rods
    // and amethyst clusters use the clicked face.
    assert_eq!(
        prop_of(place(&w, "hopper", (0, 0, 0), "up", 1.0, "south"), "facing"),
        "down"
    );
    assert_eq!(
        prop_of(
            place(&w, "end_rod", (0, 0, 0), "up", 1.0, "south"),
            "facing"
        ),
        "up"
    );
    let mut w2 = World::floor();
    w2.set(0, 1, 0, "stone");
    assert_eq!(
        prop_of(
            place(&w2, "amethyst_cluster", (0, 1, 0), "east", 0.5, "south"),
            "facing"
        ),
        "east"
    );
    assert_eq!(
        prop_of(
            place(&w2, "hopper", (0, 1, 0), "east", 0.5, "south"),
            "facing"
        ),
        "west"
    );
    // Trapdoors on a side face: facing the clicked face, half from the cursor.
    let r = place(&w2, "oak_trapdoor", (0, 1, 0), "east", 0.8, "west").unwrap();
    assert_eq!((p(r[0].1, "facing"), p(r[0].1, "half")), ("east", "top"));
    let r = place(&w, "oak_trapdoor", (0, 0, 0), "up", 1.0, "north").unwrap();
    assert_eq!(
        (p(r[0].1, "facing"), p(r[0].1, "half")),
        ("south", "bottom")
    );
    // Ladders face away from the wall they hang on.
    assert_eq!(
        prop_of(
            place(&w2, "ladder", (0, 1, 0), "east", 0.5, "west"),
            "facing"
        ),
        "east"
    );
    assert!(place(&w, "ladder", (0, 0, 0), "up", 1.0, "west").is_none());
    // Lanterns stand on floors and hang from ceilings.
    assert_eq!(
        prop_of(
            place(&w, "lantern", (0, 0, 0), "up", 1.0, "south"),
            "hanging"
        ),
        "false"
    );
    let mut w3 = World::floor();
    w3.set(0, 3, 0, "stone");
    let up = ctx((0, 3, 0), "down", 0.0, "south", -90.0, false);
    assert_eq!(
        prop_of(placement(&w3, item("lantern"), &up), "hanging"),
        "true"
    );
    // Signs: wall hanging signs and skulls.
    assert_eq!(
        prop_of(
            place(&w, "player_head", (3, 0, 3), "up", 1.0, "north"),
            "rotation"
        ),
        "8"
    );
    assert_eq!(
        first(place(&w2, "zombie_head", (0, 1, 0), "east", 0.5, "west")),
        "zombie_wall_head[facing=east,powered=false]"
    );
}

#[test]
fn buttons_and_levers_attach() {
    let mut w = World::floor();
    w.set(0, 1, 0, "stone");
    // Floor.
    let r = place(&w, "stone_button", (3, 0, 3), "up", 1.0, "north").unwrap();
    assert_eq!((p(r[0].1, "face"), p(r[0].1, "facing")), ("floor", "north"));
    // Ceiling: clicked from below, looking up.
    let mut w3 = World::floor();
    w3.set(0, 3, 0, "stone");
    let c = ctx((0, 3, 0), "down", 0.0, "north", -90.0, false);
    let r = placement(&w3, item("lever"), &c).unwrap();
    assert_eq!(
        (p(r[0].1, "face"), p(r[0].1, "facing")),
        ("ceiling", "north")
    );
    // Wall: the face looks away from the wall.
    let c = ctx((0, 1, 0), "east", 0.5, "west", 0.0, false);
    let r = placement(&w, item("stone_button"), &c).unwrap();
    assert_eq!((p(r[0].1, "face"), p(r[0].1, "facing")), ("wall", "east"));
    // A button on air has nothing to hold on to.
    assert!(
        place(
            &World::default(),
            "stone_button",
            (0, 0, 0),
            "up",
            1.0,
            "north"
        )
        .is_none()
    );
}

#[test]
fn interactions() {
    let mut w = World::floor();
    let r = place(&w, "oak_door", (0, 0, 0), "up", 1.0, "south").unwrap();
    apply_changes(&mut w, &r, CASCADE_LIMIT);
    let c = ctx((0, 1, 0), "north", 0.5, "south", 0.0, false);
    let Some(Interaction::Changes { changes, sound }) = interaction(&w, pos(0, 1, 0), &c) else {
        panic!()
    };
    assert_eq!(sound, Some("block.wooden_door.open"));
    assert_eq!(changes.len(), 2);
    assert!(changes.iter().all(|(_, s)| p(*s, "open") == "true"));
    apply_changes(&mut w, &changes, CASCADE_LIMIT);
    // Clicking the upper half closes both again.
    let Some(Interaction::Changes { changes, sound }) = interaction(&w, pos(0, 2, 0), &c) else {
        panic!()
    };
    assert_eq!(sound, Some("block.wooden_door.close"));
    apply_changes(&mut w, &changes, CASCADE_LIMIT);
    assert_eq!(p(w.get(0, 1, 0), "open"), "false");
    assert_eq!(p(w.get(0, 2, 0), "open"), "false");
    // Iron doors and trapdoors do not open by hand.
    w.set(3, 1, 0, "iron_door[half=lower]");
    w.set(4, 1, 0, "iron_trapdoor");
    assert!(interaction(&w, pos(3, 1, 0), &c).is_none());
    assert!(interaction(&w, pos(4, 1, 0), &c).is_none());
    assert!(!is_interactive(w.get(3, 1, 0)));
    // Trapdoor, lever.
    w.set(5, 1, 0, "oak_trapdoor");
    let Some(Interaction::Changes { changes, .. }) = interaction(&w, pos(5, 1, 0), &c) else {
        panic!()
    };
    assert_eq!(p(changes[0].1, "open"), "true");
    w.set(6, 1, 0, "lever[face=wall,facing=north]");
    let Some(Interaction::Changes { changes, sound }) = interaction(&w, pos(6, 1, 0), &c) else {
        panic!()
    };
    assert_eq!(
        (p(changes[0].1, "powered"), sound),
        ("true", Some("block.lever.click"))
    );
    // Fence gate: a gate facing the player turns around and opens away from them.
    w.set(7, 1, 0, "oak_fence_gate[facing=north]");
    let from_north = ctx((7, 1, 0), "north", 0.5, "south", 0.0, false);
    let Some(Interaction::Changes { changes, sound }) = interaction(&w, pos(7, 1, 0), &from_north)
    else {
        panic!()
    };
    assert_eq!(
        (p(changes[0].1, "facing"), p(changes[0].1, "open")),
        ("south", "true")
    );
    assert_eq!(sound, Some("block.fence_gate.open"));
    // Containers and the crafting table.
    w.set(8, 1, 0, "chest[facing=north]");
    w.set(8, 1, 2, "barrel");
    w.set(8, 1, 4, "crafting_table");
    w.set(8, 1, 6, "furnace");
    assert_eq!(
        interaction(&w, pos(8, 1, 0), &c),
        Some(Interaction::OpenContainer)
    );
    assert_eq!(
        interaction(&w, pos(8, 1, 2), &c),
        Some(Interaction::OpenContainer)
    );
    assert_eq!(
        interaction(&w, pos(8, 1, 4), &c),
        Some(Interaction::OpenCraftingTable)
    );
    assert_eq!(
        interaction(&w, pos(8, 1, 6), &c),
        Some(Interaction::OpenContainer)
    );
    assert!(is_interactive(w.get(8, 1, 6)));
    assert!(!is_interactive(w.get(0, 0, 0)));
    // A solid block above a chest keeps it shut; a slab does not.
    w.set(8, 2, 0, "stone");
    assert_eq!(
        interaction(&w, pos(8, 1, 0), &c),
        Some(Interaction::Nothing)
    );
    w.set(8, 2, 0, "oak_slab");
    assert_eq!(
        interaction(&w, pos(8, 1, 0), &c),
        Some(Interaction::OpenContainer)
    );
}

#[test]
fn beds_and_misc() {
    let mut w = World::floor();
    let r = place(&w, "red_bed", (0, 0, 0), "up", 1.0, "south").unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!((p(r[0].1, "part"), p(r[0].1, "facing")), ("foot", "south"));
    assert_eq!((r[1].0, p(r[1].1, "part")), (pos(0, 1, 1), "head"));
    apply_changes(&mut w, &r, CASCADE_LIMIT);
    assert_eq!(
        on_removed(&w, pos(0, 1, 0), w.get(0, 1, 0)),
        vec![(pos(0, 1, 1), BlockState::AIR)]
    );
    w.set(0, 1, 0, "air");
    w.set(0, 1, 1, "air");
    // No room for the head: no bed.
    w.set(5, 1, 6, "stone");
    assert!(place(&w, "red_bed", (5, 0, 5), "up", 1.0, "south").is_none());
    // Leaves placed by a player persist; grass becomes snowy under snow.
    assert_eq!(
        prop_of(
            place(&w, "oak_leaves", (3, 0, 3), "up", 1.0, "south"),
            "persistent"
        ),
        "true"
    );
    w.set(9, 0, 9, "grass_block");
    w.set(9, 1, 9, "snow");
    assert_eq!(
        neighbor_changed(&w, pos(9, 0, 9), Face::Up),
        NeighborUpdate::Changed(st("grass_block[snowy=true]"))
    );
    // Rails run along the player's axis.
    assert_eq!(
        prop_of(place(&w, "rail", (0, 0, 0), "up", 1.0, "east"), "shape"),
        "east_west"
    );
    assert_eq!(
        prop_of(place(&w, "rail", (0, 0, 0), "up", 1.0, "north"), "shape"),
        "north_south"
    );
    // Carpet needs something below.
    assert!(
        place(
            &World::default(),
            "white_carpet",
            (0, 0, 0),
            "up",
            1.0,
            "north"
        )
        .is_none()
    );
    assert!(place(&w, "white_carpet", (0, 0, 0), "up", 1.0, "north").is_some());
    assert!(place(&w, "stone_pressure_plate", (0, 0, 0), "up", 1.0, "north").is_some());
    // A cactus next to a solid block is refused.
    w.set(12, 0, 0, "sand");
    assert!(place(&w, "cactus", (12, 0, 0), "up", 1.0, "north").is_some());
    w.set(13, 1, 0, "stone");
    assert!(place(&w, "cactus", (12, 0, 0), "up", 1.0, "north").is_none());
    // Plain blocks replace short grass instead of going next to it.
    w.set(0, 1, 0, "short_grass");
    let r = place(&w, "stone", (0, 1, 0), "up", 0.5, "north").unwrap();
    assert_eq!(r[0].0, pos(0, 1, 0));
    // The clicked block must be loaded.
    let c = ctx((0, 0, 0), "up", 1.0, "north", 0.0, false);
    assert!(placement(&NoWorld, item("stone"), &c).is_none());
    // Items that are not block items place nothing.
    assert!(place(&w, "stick", (0, 0, 0), "up", 1.0, "north").is_none());
}

#[test]
fn cascade_is_bounded() {
    let mut w = World::floor();
    for x in 0..8 {
        w.set(x, 1, 0, "oak_fence");
    }
    let applied = apply_changes(&mut w, &[(pos(0, 0, 0), BlockState::AIR)], 3);
    assert_eq!(applied.len(), 1);
}

// ---- safety over everything ----

fn all_block_items() -> Vec<u32> {
    (0..items::ITEM_COUNT)
        .filter(|i| items::block_item(*i).is_some())
        .collect()
}

#[test]
fn placement_never_panics_and_yields_valid_states() {
    let mut w = World::floor();
    w.set(0, 1, 0, "stone");
    w.set(1, 1, 0, "oak_stairs[facing=north]");
    w.set(0, 2, 0, "oak_fence");
    w.set(-1, 1, 0, "water");
    w.set(0, 1, 1, "oak_slab[type=bottom]");
    w.set(0, 1, -1, "grass_block");
    let rotations = [
        (0.0, 0.0),
        (90.0, 45.0),
        (180.0, -90.0),
        (-45.0, 90.0),
        (270.0, -30.0),
        (359.9, 10.0),
        (-720.5, 0.0),
        (45.0, 89.9),
    ];
    let cursors = [0.0f32, 0.5, 1.0];
    let faces = [
        Face::Down,
        Face::Up,
        Face::North,
        Face::South,
        Face::West,
        Face::East,
    ];
    let clicks = [
        pos(0, 1, 0),
        pos(0, 0, 0),
        pos(1, 1, 0),
        pos(5, 5, 5),
        pos(-1, 1, 0),
        pos(0, 1, 1),
    ];
    let mut placed = 0;
    for it in all_block_items() {
        for clicked in clicks {
            for f in faces {
                for (yaw, pitch) in rotations {
                    for cy in cursors {
                        let c = UseContext {
                            clicked,
                            face: f,
                            cursor: [0.5, cy, 1.0 - cy],
                            player_feet: Position {
                                x: 0.5,
                                y: 1.0,
                                z: 0.5,
                            },
                            player_rotation: Rotation { yaw, pitch },
                            sneaking: cy > 0.9,
                        };
                        if let Some(changes) = placement(&w, it, &c) {
                            placed += 1;
                            assert!(!changes.is_empty());
                            for (_, s) in changes {
                                assert!(s.0 < blocks::STATE_COUNT);
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(placed > 1000, "only {placed} placements succeeded");
}

#[test]
fn plain_full_blocks_place_their_default_state() {
    let w = World::floor();
    let mut checked = 0;
    for it in all_block_items() {
        let info = items::block_item(it).unwrap();
        let Some(def) = blocks::block_default_state(info.block) else {
            continue;
        };
        let falling = blocks::name(def)
            .is_some_and(|n| n.contains("sand") || n.contains("gravel") || n.contains("powder"));
        if info.wall_block.is_some()
            || blocks::properties(def).next().is_some()
            || !blocks::is_solid_full_cube(def)
            || falling
        {
            continue;
        }
        let c = ctx((2, 0, 2), "up", 1.0, "north", 0.0, false);
        let r =
            placement(&w, it, &c).unwrap_or_else(|| panic!("{} failed", items::name(it).unwrap()));
        assert_eq!(r, vec![(pos(2, 1, 2), def)], "{}", items::name(it).unwrap());
        checked += 1;
    }
    assert!(checked > 100, "{checked}");
}

#[test]
fn updates_and_interactions_never_panic() {
    let floor = World::floor();
    let faces = [
        Face::Down,
        Face::Up,
        Face::North,
        Face::South,
        Face::West,
        Face::East,
    ];
    let c = ctx((0, 1, 0), "up", 0.5, "south", 0.0, false);
    let at = pos(0, 1, 0);
    let fills = [st("air"), st("stone"), st("water"), st("oak_fence")];
    for id in 0..blocks::STATE_COUNT {
        let s = BlockState(id);
        for (i, fill) in fills.iter().enumerate() {
            let mut w = floor.clone();
            for f in faces {
                w.map.insert(f.offset(at), *fill);
            }
            w.map.insert(at, s);
            for f in faces {
                if let NeighborUpdate::Changed(n) = neighbor_changed(&w, at, f) {
                    assert!(n.0 < blocks::STATE_COUNT);
                }
            }
            if i == 0 {
                let _ = interaction(&w, at, &c);
                for (_, n) in on_removed(&w, at, s) {
                    assert!(n.0 < blocks::STATE_COUNT);
                }
                let _ = is_interactive(s);
                let _ = apply_changes(&mut w, &[(at, s)], 64);
            }
        }
    }
}

/// A deterministic `nextInt` that walks through every residue (reaches all branches over runs).
fn counter(start: u32) -> impl FnMut(u32) -> u32 {
    let mut n = start;
    move |bound| {
        n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (n >> 8) % bound
    }
}

#[test]
fn bone_meal_spreads_glow_lichen_to_a_supported_neighbouring_face() {
    for seed in 0..32 {
        let mut w = World::floor();
        w.set(0, 1, 0, "glow_lichen[down=true]");
        let changes =
            bonemeal(&w, BlockPos::new(0, 1, 0), &mut counter(seed)).expect("valid target");
        assert_eq!(changes.len(), 1, "exactly one face is added");
        let (pos, state) = changes[0];
        assert_eq!(blocks::name(state).unwrap(), "minecraft:glow_lichen");
        // Only the floor offers support: same plane next to the lichen, or the face itself.
        assert_eq!((pos.y, p(state, "down")), (1, "true"));
        assert_eq!(
            (pos.x.abs() + pos.z.abs()),
            1,
            "spread to a horizontal neighbour: {pos:?}"
        );
    }
}

#[test]
fn bone_meal_adds_a_second_face_at_the_same_position() {
    // A wall beside the lichen: the lichen can also grow the wall face of its own block, and
    // wrap around the corner onto the wall block's face.
    let mut w = World::floor();
    w.set(0, 1, 0, "glow_lichen[down=true]");
    w.set(1, 1, 0, "stone");
    let mut seen_same_position = false;
    for seed in 0..64 {
        let changes = bonemeal(&w, BlockPos::new(0, 1, 0), &mut counter(seed)).unwrap();
        let (pos, state) = changes[0];
        if pos == BlockPos::new(0, 1, 0) {
            assert_eq!(p(state, "down"), "true");
            assert_eq!(p(state, "east"), "true");
            seen_same_position = true;
        }
    }
    assert!(seen_same_position);
}

#[test]
fn bone_meal_needs_room_for_glow_lichen_to_spread() {
    let mut w = World::default();
    w.set(
        0,
        1,
        0,
        "glow_lichen[down=true,up=true,north=true,south=true,west=true,east=true]",
    );
    assert_eq!(bonemeal(&w, BlockPos::new(0, 1, 0), &mut counter(1)), None);
    // Not a bone meal target at all.
    w.set(0, 0, 0, "stone");
    assert_eq!(bonemeal(&w, BlockPos::new(0, 0, 0), &mut counter(1)), None);
}

#[test]
fn bone_meal_spreads_glow_lichen_into_water_waterlogged() {
    let mut w = World::floor();
    w.set(0, 1, 0, "glow_lichen[down=true]");
    w.set(1, 1, 0, "water");
    let mut into_water = false;
    for seed in 0..64 {
        let changes = bonemeal(&w, BlockPos::new(0, 1, 0), &mut counter(seed)).unwrap();
        let (pos, state) = changes[0];
        if pos == BlockPos::new(1, 1, 0) {
            assert_eq!(p(state, "waterlogged"), "true");
            assert_eq!(p(state, "down"), "true");
            into_water = true;
        }
    }
    assert!(into_water);
}

#[test]
fn bone_meal_grows_a_pale_moss_carpet_topper_against_a_wall() {
    let mut w = World::floor();
    w.set(0, 1, 0, "pale_moss_carpet[east=low,south=low]");
    // Nothing beside the carpet at the topper's height: no topper, nothing is used.
    assert_eq!(bonemeal(&w, BlockPos::new(0, 1, 0), &mut counter(0)), None);
    for (x, y, z) in [(1, 1, 0), (0, 1, 1), (1, 2, 0), (0, 2, 1)] {
        w.set(x, y, z, "stone");
    }
    let changes = bonemeal(&w, BlockPos::new(0, 1, 0), &mut counter(0)).unwrap();
    assert_eq!(changes.len(), 1);
    let (pos, topper) = changes[0];
    assert_eq!(pos, BlockPos::new(0, 2, 0));
    assert_eq!(blocks::name(topper).unwrap(), "minecraft:pale_moss_carpet");
    assert_eq!(p(topper, "bottom"), "false");
    assert_eq!(p(topper, "east"), "low");
    assert_eq!(p(topper, "south"), "low");
    assert_eq!(p(topper, "north"), "none");
    assert_eq!(p(topper, "west"), "none");
}

#[test]
fn bone_meal_does_nothing_for_a_topper_that_already_exists_or_a_sideways_carpet() {
    let mut w = World::floor();
    w.set(0, 1, 0, "pale_moss_carpet[east=low]");
    w.set(1, 1, 0, "stone");
    w.set(1, 2, 0, "stone");
    let changes = bonemeal(&w, BlockPos::new(0, 1, 0), &mut counter(0)).unwrap();
    w.set(0, 2, 0, "stone");
    assert_eq!(bonemeal(&w, BlockPos::new(0, 1, 0), &mut counter(0)), None);
    // The topper itself (bottom=false) is no target; the plain moss carpet never is.
    let mut w = World::floor();
    w.map.insert(changes[0].0, changes[0].1);
    assert_eq!(bonemeal(&w, changes[0].0, &mut counter(0)), None);
    w.set(0, 1, 0, "moss_carpet");
    assert_eq!(bonemeal(&w, BlockPos::new(0, 1, 0), &mut counter(0)), None);
}

#[test]
fn pale_moss_carpet_takes_its_sides_when_placed_and_when_neighbours_change() {
    let mut w = World::floor();
    w.set(1, 1, 0, "stone");
    let item = item("pale_moss_carpet");
    let r = place_item_at(&w, item, (0, 0, 0));
    assert_eq!(p(r, "east"), "low");
    assert_eq!(p(r, "west"), "none");
    // Removing the wall block removes the side again.
    w.map.insert(BlockPos::new(0, 1, 0), r);
    w.set(1, 1, 0, "air");
    assert_eq!(
        neighbor_changed(&w, BlockPos::new(0, 1, 0), Face::East),
        NeighborUpdate::Changed(st("pale_moss_carpet"))
    );
    // Without a floor the carpet breaks.
    w.set(0, 0, 0, "air");
    assert_eq!(
        neighbor_changed(&w, BlockPos::new(0, 1, 0), Face::Down),
        NeighborUpdate::Break
    );
}

fn place_item_at(w: &World, item: u32, below: (i32, i32, i32)) -> BlockState {
    let c = ctx(below, "up", 0.0, "north", 0.0, false);
    placement(w, item, &c).unwrap()[0].1
}

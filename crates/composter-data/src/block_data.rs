//! Per-block and per-state gameplay facts (`data/block_data.bin`, magic `MCSD`).
//!
//! Layout (little endian, after the 8 byte header): block entity type name table
//! (`u8` count + strings), block count `u32` and per block `destroy f32`, `blast f32`,
//! `flags u8` (bit 0: requires the correct tool, bits 1–3: push reaction), `block entity u8` (0 none, else index + 1
//! into the name table), `item u16` (`0xFFFF` none); shape count `u32` and per shape
//! `box count u8` + 6 `f32` per box (`min xyz, max xyz`); state count `u32` and per state
//! `shape u16`, `flags u8`, `light u8` (emission << 4 | opacity), `fluid u8` (kind << 4 |
//! amount). State flags: bit 0 legacy solid, 1 full collision cube, 2 replaceable,
//! 3 propagates skylight down, 4 fluid is a source, 5 redstone conductor, 6 signal source.
//!
//! Facts come from running the real game code (`xtask/java/Dump.java`): hardness is
//! `BlockBehaviour.destroySpeed`, collision boxes are `getCollisionShape(..).toAabbs()`
//! with empty-world context, and so on. Shapes that depend on the world (none for
//! collision of ordinary blocks) are taken in the empty-world context.

use std::sync::OnceLock;

use composter_world::BlockState;

use crate::Reader;

static BLOB: &[u8] = include_bytes!("../data/block_data.bin");

/// Axis aligned box in block space (`0..1` is the block itself; fences are `1.5` high).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min_x: f64,
    pub min_y: f64,
    pub min_z: f64,
    pub max_x: f64,
    pub max_y: f64,
    pub max_z: f64,
}

/// Kind of fluid in a block state (flowing and still variants are not distinguished).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FluidKind {
    Water,
    Lava,
}

/// Fluid content of a block state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FluidState {
    pub kind: FluidKind,
    /// `1..=8` (vanilla `FluidState.getAmount`): 8 is a source or a falling fluid.
    pub amount: u8,
    /// True for source blocks (including waterlogged blocks).
    pub is_source: bool,
}

struct BlockRec {
    destroy: f32,
    blast: f32,
    requires_tool: bool,
    push_reaction: PushReaction,
    entity: Option<&'static str>,
    item: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PushReaction {
    PushPull,
    PushOnly,
    Popped,
    Immovable,
    IgnoreEntity,
}

#[derive(Clone, Copy)]
struct StateRec {
    shape: u16,
    flags: u8,
    light: u8,
    fluid: u8,
}

#[derive(Default)]
struct Tables {
    blocks: Vec<BlockRec>,
    shapes: Vec<Vec<Aabb>>,
    states: Vec<StateRec>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| parse().unwrap_or_default())
}

fn parse() -> Option<Tables> {
    let mut r = Reader { data: BLOB, at: 0 };
    r.header(b"MCSD")?;
    let be_count = r.u8()?;
    let be_names = (0..be_count).map(|_| r.str()).collect::<Option<Vec<_>>>()?;
    let n = r.u32()? as usize;
    let mut blocks = Vec::with_capacity(n);
    for _ in 0..n {
        let destroy = r.f32()?;
        let blast = r.f32()?;
        let flags = r.u8()?;
        let requires_tool = flags & 1 != 0;
        let push_reaction = match flags >> 1 {
            0 => PushReaction::PushPull,
            1 => PushReaction::PushOnly,
            2 => PushReaction::Popped,
            3 => PushReaction::Immovable,
            4 => PushReaction::IgnoreEntity,
            _ => return None,
        };
        let entity = match r.u8()? {
            0 => None,
            i => Some(*be_names.get(usize::from(i) - 1)?),
        };
        let item = match r.u16()? {
            0xFFFF => None,
            i => Some(u32::from(i)),
        };
        blocks.push(BlockRec {
            destroy,
            blast,
            requires_tool,
            push_reaction,
            entity,
            item,
        });
    }
    let n = r.u32()? as usize;
    let mut shapes = Vec::with_capacity(n);
    for _ in 0..n {
        let boxes = usize::from(r.u8()?);
        let mut shape = Vec::with_capacity(boxes);
        for _ in 0..boxes {
            let mut v = [0.0f64; 6];
            for x in &mut v {
                *x = f64::from(r.f32()?);
            }
            shape.push(Aabb {
                min_x: v[0],
                min_y: v[1],
                min_z: v[2],
                max_x: v[3],
                max_y: v[4],
                max_z: v[5],
            });
        }
        shapes.push(shape);
    }
    let n = r.u32()? as usize;
    let mut states = Vec::with_capacity(n);
    for _ in 0..n {
        let shape = r.u16()?;
        if usize::from(shape) >= shapes.len() {
            return None;
        }
        states.push(StateRec {
            shape,
            flags: r.u8()?,
            light: r.u8()?,
            fluid: r.u8()?,
        });
    }
    Some(Tables {
        blocks,
        shapes,
        states,
    })
}

fn state(s: BlockState) -> Option<StateRec> {
    tables().states.get(s.0 as usize).copied()
}

fn block(s: BlockState) -> Option<&'static BlockRec> {
    let id = crate::blocks::block_id(s)?;
    tables().blocks.get(usize::from(id))
}

fn flag(s: BlockState, bit: u8) -> bool {
    state(s).is_some_and(|r| r.flags >> bit & 1 != 0)
}

/// Hardness ("destroy time"). Negative (`-1.0`) means unbreakable; `0.0` is instant.
/// Invalid states report `-1.0`.
pub fn destroy_time(s: BlockState) -> f32 {
    block(s).map_or(-1.0, |b| b.destroy)
}

pub fn push_reaction(s: BlockState) -> PushReaction {
    block(s).map_or(PushReaction::Immovable, |b| b.push_reaction)
}

/// Blast resistance (`BlockBehaviour.explosionResistance`); `0.0` for invalid states.
pub fn explosion_resistance(s: BlockState) -> f32 {
    block(s).map_or(0.0, |b| b.blast)
}

/// True if the block only drops its items when mined with the correct tool.
pub fn requires_correct_tool(s: BlockState) -> bool {
    block(s).is_some_and(|b| b.requires_tool)
}

/// Collision boxes of the state in block space; empty for blocks without collision.
pub fn collision_boxes(s: BlockState) -> &'static [Aabb] {
    state(s).map_or(&[][..], |r| &tables().shapes[usize::from(r.shape)])
}

/// True if the state has any collision box (entities cannot move through it).
pub fn blocks_motion(s: BlockState) -> bool {
    !collision_boxes(s).is_empty()
}

/// Vanilla's `BlockState.isSolid()` ("legacy solid", used by e.g. fluid replacement):
/// the collision shape is large enough or at least one block high.
pub fn is_solid(s: BlockState) -> bool {
    flag(s, 0)
}

/// True if the collision shape is exactly the full `1x1x1` cube.
pub fn is_solid_full_cube(s: BlockState) -> bool {
    flag(s, 1)
}

/// Vanilla's `BlockState.isSolidRender()`: the state occludes and its occlusion shape is the full
/// cube. Differs from [is_solid_full_cube] for the full-collision blocks that do not occlude
/// (leaves, glass, ice, shulker boxes, ...) and the full-shape blocks with a smaller collision
/// box (soul sand, mud, 8 snow layers). Checked against the 26.3 server's `isSolidRender`.
pub fn is_solid_render(s: BlockState) -> bool {
    let Some(n) = crate::blocks::name(s) else { return false };
    let n = n.strip_prefix("minecraft:").unwrap_or(n);
    if matches!(n, "soul_sand" | "mud") {
        return true;
    }
    if n == "snow" {
        return crate::blocks::properties(s).any(|(k, v)| k == "layers" && v == "8");
    }
    if !is_solid_full_cube(s) {
        return false;
    }
    !(n.ends_with("_leaves")
        || n.ends_with("glass")
        || n.ends_with("shulker_box")
        || n.ends_with("copper_grate")
        || matches!(
            n,
            "mangrove_roots"
                | "chorus_flower"
                | "ice"
                | "frosted_ice"
                | "trial_spawner"
                | "vault"
                | "test_instance_block"
                | "beacon"
                | "spawner"
                | "slime_block"
                | "barrier"
        ))
}

/// Whether this state carries direct redstone power to adjacent blocks.
pub fn is_redstone_conductor(s: BlockState) -> bool {
    flag(s, 5)
}

/// Whether this state can emit redstone power (including unpowered controls).
pub fn is_signal_source(s: BlockState) -> bool {
    flag(s, 6)
}

/// True if placing another block replaces this one (air, fluids, short grass, snow layer 1...).
/// This is vanilla's `BlockState.canBeReplaced()` without item or fluid context.
pub fn is_replaceable(s: BlockState) -> bool {
    flag(s, 2)
}

/// True if skylight passes through the state unobstructed.
pub fn propagates_skylight_down(s: BlockState) -> bool {
    flag(s, 3)
}

/// Light emitted by the state, `0..=15`.
pub fn light_emission(s: BlockState) -> u8 {
    state(s).map_or(0, |r| r.light >> 4)
}

/// Light absorbed when passing through the state (`getLightDampening`), `0..=15`
/// (15 for opaque blocks, 1 for water and leaves, 0 for air).
pub fn light_opacity(s: BlockState) -> u8 {
    state(s).map_or(0, |r| r.light & 15)
}

/// Fluid content of the state, if any (including waterlogging).
pub fn fluid(s: BlockState) -> Option<FluidState> {
    let r = state(s)?;
    let kind = match r.fluid >> 4 {
        1 => FluidKind::Water,
        2 => FluidKind::Lava,
        _ => return None,
    };
    Some(FluidState {
        kind,
        amount: r.fluid & 15,
        is_source: r.flags >> 4 & 1 != 0,
    })
}

/// Registry name of the block entity type the block has (e.g. `"minecraft:chest"`),
/// or `None` for blocks without a block entity.
pub fn block_entity_type(s: BlockState) -> Option<&'static str> {
    block(s)?.entity
}

/// Item that represents the block (pick block, default self drop), `None` if the block
/// has no item (water, fire, air...).
pub fn item(s: BlockState) -> Option<u32> {
    block(s)?.item
}

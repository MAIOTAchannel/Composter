//! Resolve a Java piston stroke against one snapshot before writing any blocks.
use composter_data::blocks::{self, PushReaction};
use composter_world::{BlockPos, BlockState, Face, WORLD_HEIGHT, WORLD_MIN_Y};

use crate::BlockView;
use crate::redstone::{SignalView, piston_power};
use crate::util::*;

type Cell = (BlockPos, BlockState);

pub struct Stroke {
    pub changes: Vec<Cell>,
    pub popped: Vec<Cell>,
    /// Final positions and states of moving collision shapes, including an extending head.
    pub moving: Vec<Cell>,
    pub direction: Face,
    pub facing: Face,
    pub extending: bool,
}

#[derive(PartialEq)]
enum Stop {
    Blocked,
    Unloaded,
}

struct Resolver<'a> {
    world: &'a dyn SignalView,
    base: BlockPos,
    vacant_head: Option<BlockPos>,
    direction: Face,
    moved: Vec<Cell>,
    popped: Vec<Cell>,
}

fn sticky(s: BlockState) -> bool {
    matches!(name(s), "minecraft:honey_block" | "minecraft:slime_block")
}

fn pushable(s: BlockState) -> bool {
    if is_a(s, "PistonBaseBlock") {
        return !flag(s, "extended");
    }
    blocks::destroy_time(s) >= 0.0
        && blocks::push_reaction(s) != PushReaction::Immovable
        && blocks::block_entity_type(s).is_none()
}

impl Resolver<'_> {
    fn read(&self, p: BlockPos) -> Result<BlockState, Stop> {
        if !(WORLD_MIN_Y..WORLD_MIN_Y + WORLD_HEIGHT).contains(&p.y) {
            return Err(Stop::Blocked);
        }
        if self.vacant_head == Some(p) {
            return Ok(BlockState::AIR);
        }
        self.world.block(p).ok_or(Stop::Unloaded)
    }

    /// Mandatory destinations block the whole stroke. Optional sticky attachments
    /// detach from immovables, but once attached need their own free destination.
    fn visit(
        &mut self,
        p: BlockPos,
        attachment: Option<BlockState>,
        allow_pop: bool,
    ) -> Result<(), Stop> {
        if self.moved.iter().any(|cell| cell.0 == p) {
            return Ok(());
        }
        let s = match self.read(p) {
            Err(Stop::Blocked) if attachment.is_some() => return Ok(()),
            other => other?,
        };
        if blocks::is_air(s) {
            return Ok(());
        }
        let reaction = blocks::push_reaction(s);
        let past_height = self.direction == Face::Up && p.y == WORLD_MIN_Y + WORLD_HEIGHT - 1
            || self.direction == Face::Down && p.y == WORLD_MIN_Y;
        if let Some(parent) = attachment
            && (p == self.base
                || past_height
                || !pushable(s)
                || matches!(reaction, PushReaction::PushOnly | PushReaction::Popped)
                || sticky(s) && name(s) != name(parent))
        {
            return Ok(());
        }
        if p == self.base {
            return Err(Stop::Blocked);
        }
        if allow_pop && reaction == PushReaction::Popped {
            if self.world.has_opaque_block_entity(p)
                || past_height && p != self.direction.offset(self.base)
            {
                return Err(Stop::Blocked);
            }
            if !self.popped.iter().any(|cell| cell.0 == p) {
                self.popped.push((p, s));
            }
            return Ok(());
        }
        if past_height || !pushable(s) || reaction == PushReaction::Popped || self.moved.len() == 12
        {
            return Err(Stop::Blocked);
        }
        self.moved.push((p, s));
        self.visit(self.direction.offset(p), None, true)?;
        if sticky(s) {
            for d in ALL_FACES {
                if d != self.direction {
                    self.visit(d.offset(p), Some(s), false)?;
                }
            }
        }
        Ok(())
    }
}

/// The stored outward direction of a piston base.
pub fn facing(state: BlockState) -> Option<Face> {
    face_prop(state, "facing")
}

/// `drop_on_retract` is the short-pulse sticky-piston event: retract the head but
/// leave the still-extending block where it landed.
pub fn stroke(
    view: &dyn SignalView,
    base: BlockPos,
    state: BlockState,
    drop_on_retract: bool,
) -> Option<Stroke> {
    let face = facing(state)?;
    let extending = piston_power(view, base, face)?;
    if extending == flag(state, "extended") {
        return None;
    }
    let head = face.offset(base);
    let head_state = view.block(head)?;
    let sticky_base = name(state) == "minecraft:sticky_piston";
    let direction = if extending { face } else { opposite(face) };
    let mut r = Resolver {
        world: view,
        base,
        direction,
        vacant_head: (!extending && name(head_state) == "minecraft:piston_head").then_some(head),
        moved: Vec::new(),
        popped: Vec::new(),
    };
    if extending {
        r.visit(head, None, true).ok()?;
    } else if sticky_base && !drop_on_retract && r.vacant_head.is_some() {
        let target = face.offset(head);
        match r.read(target) {
            Err(Stop::Unloaded) => return None,
            Ok(s)
                if blocks::push_reaction(s) == PushReaction::PushPull
                    || is_a(s, "PistonBaseBlock") =>
            {
                match r.visit(target, None, false) {
                    Err(Stop::Unloaded) => return None,
                    Err(Stop::Blocked) => {
                        r.moved.clear();
                        r.popped.clear();
                    }
                    Ok(()) => {}
                }
            }
            _ => {}
        }
    }

    // Only final states are committed. Cells shared by two adjacent moving blocks
    // must never momentarily become air (or drop their contents).
    let mut changes: Vec<Cell> = Vec::new();
    let mut set = |pos, state| {
        if let Some(cell) = changes.iter_mut().find(|cell| cell.0 == pos) {
            cell.1 = state;
        } else {
            changes.push((pos, state));
        }
    };
    let mut moving = Vec::new();
    for &(p, _) in r.popped.iter().chain(&r.moved) {
        set(p, BlockState::AIR);
    }
    if r.vacant_head.is_some() {
        set(head, BlockState::AIR);
    }
    for (p, mut s) in r.moved {
        let dest = direction.offset(p);
        if flag(s, "waterlogged") {
            s = with_bool(s, "waterlogged", false);
        }
        if name(s) == "minecraft:observer" {
            s = with_bool(s, "powered", false);
        }
        moving.push((dest, s));
        set(dest, s);
    }
    if extending {
        let piston_head = with(
            blocks::default_state("minecraft:piston_head")?,
            &[
                ("type", if sticky_base { "sticky" } else { "normal" }),
                ("facing", face_name(face)),
            ],
        );
        moving.push((head, piston_head));
        set(head, piston_head);
    }
    set(base, with_bool(state, "extended", extending));
    Some(Stroke {
        changes,
        moving,
        popped: r.popped,
        direction,
        facing: face,
        extending,
    })
}

/// Vanilla's `PistonBaseBlock.isPushable`.
fn vanilla_pushable(s: BlockState, pos: BlockPos, direction: Face, allow_destroy: bool, piston_facing: Face) -> bool {
    if !(WORLD_MIN_Y..WORLD_MIN_Y + WORLD_HEIGHT).contains(&pos.y) {
        return false;
    }
    if blocks::is_air(s) {
        return true;
    }
    if direction == Face::Down && pos.y == WORLD_MIN_Y
        || direction == Face::Up && pos.y == WORLD_MIN_Y + WORLD_HEIGHT - 1
    {
        return false;
    }
    if is_a(s, "PistonBaseBlock") {
        return !flag(s, "extended");
    }
    if blocks::destroy_time(s) < 0.0 {
        return false;
    }
    match blocks::push_reaction(s) {
        PushReaction::Immovable => return false,
        PushReaction::Popped if !allow_destroy => return false,
        PushReaction::PushOnly if direction != piston_facing => return false,
        _ => {}
    }
    blocks::block_entity_type(s).is_none()
}

/// A port of `PistonStructureResolver`, kept apart from [`Resolver`] only for its *order*:
/// CraftBukkit hands `BlockPistonEvent.getBlocks()` the `toPush` list (a line outwards, sticky
/// blocks pulling the blocks behind them in first, a collision moving the tail forward) followed by
/// `toDestroy`. [`Resolver`] finds the same set depth first.
struct Vanilla<'a> {
    world: &'a dyn SignalView,
    base: BlockPos,
    vacant_head: Option<BlockPos>,
    push: Face,
    to_push: Vec<BlockPos>,
    to_destroy: Vec<BlockPos>,
}

impl Vanilla<'_> {
    fn state(&self, p: BlockPos) -> BlockState {
        if self.vacant_head == Some(p) {
            return BlockState::AIR;
        }
        self.world.block(p).unwrap_or(BlockState::AIR)
    }

    fn can_stick(a: BlockState, b: BlockState) -> bool {
        let honey = |s| name(s) == "minecraft:honey_block";
        let slime = |s| name(s) == "minecraft:slime_block";
        if honey(a) && slime(b) || slime(a) && honey(b) {
            return false;
        }
        sticky(a) || sticky(b)
    }

    fn resolve(&mut self, extending: bool, facing: Face) -> bool {
        let start = if extending {
            self.push.offset(self.base)
        } else {
            facing.offset(facing.offset(self.base))
        };
        let state = self.state(start);
        if !vanilla_pushable(state, start, self.push, false, facing) {
            if extending && blocks::push_reaction(state) == PushReaction::Popped {
                self.to_destroy.push(start);
                return true;
            }
            return false;
        }
        if !self.add_line(start, self.push, facing) {
            return false;
        }
        let mut i = 0;
        while i < self.to_push.len() {
            let at = self.to_push[i];
            if sticky(self.state(at)) && !self.add_branches(at, facing) {
                return false;
            }
            i += 1;
        }
        true
    }

    fn add_line(&mut self, origin: BlockPos, direction: Face, facing: Face) -> bool {
        let mut state = self.state(origin);
        if blocks::is_air(state) {
            return true;
        }
        if !vanilla_pushable(state, origin, self.push, false, direction)
            || origin == self.base
            || self.to_push.contains(&origin)
        {
            return true;
        }
        let back = opposite(self.push);
        let mut i = 1usize;
        if i + self.to_push.len() > 12 {
            return false;
        }
        while sticky(state) {
            let mut at = origin;
            for _ in 0..i {
                at = back.offset(at);
            }
            let previous = state;
            state = self.state(at);
            if blocks::is_air(state)
                || !Self::can_stick(previous, state)
                || !vanilla_pushable(state, at, self.push, false, back)
                || at == self.base
            {
                break;
            }
            i += 1;
            if i + self.to_push.len() > 12 {
                return false;
            }
        }
        let mut offsets = 0;
        for j in (0..i).rev() {
            let mut at = origin;
            for _ in 0..j {
                at = back.offset(at);
            }
            self.to_push.push(at);
            offsets += 1;
        }
        let mut ahead = 1;
        loop {
            let mut at = origin;
            for _ in 0..ahead {
                at = self.push.offset(at);
            }
            if let Some(k) = self.to_push.iter().position(|&p| p == at) {
                self.reorder(offsets, k);
                for l in 0..=(k + offsets) {
                    let member = self.to_push[l];
                    if sticky(self.state(member)) && !self.add_branches(member, facing) {
                        return false;
                    }
                }
                return true;
            }
            state = self.state(at);
            if blocks::is_air(state) {
                return true;
            }
            if !vanilla_pushable(state, at, self.push, true, self.push) || at == self.base {
                return false;
            }
            if blocks::push_reaction(state) == PushReaction::Popped {
                self.to_destroy.push(at);
                return true;
            }
            if self.to_push.len() >= 12 {
                return false;
            }
            self.to_push.push(at);
            offsets += 1;
            ahead += 1;
        }
    }

    fn reorder(&mut self, offsets: usize, index: usize) {
        let len = self.to_push.len();
        let mut out = Vec::with_capacity(len);
        out.extend_from_slice(&self.to_push[..index]);
        out.extend_from_slice(&self.to_push[len - offsets..]);
        out.extend_from_slice(&self.to_push[index..len - offsets]);
        self.to_push = out;
    }

    fn add_branches(&mut self, from: BlockPos, facing: Face) -> bool {
        let state = self.state(from);
        for d in ALL_FACES {
            if axis_index(d) != axis_index(self.push) {
                let at = d.offset(from);
                let neighbour = self.state(at);
                if Self::can_stick(neighbour, state) && !self.add_line(at, d, facing) {
                    return false;
                }
            }
        }
        true
    }
}

/// The blocks a plugin sees in `BlockPistonExtendEvent` / `BlockPistonRetractEvent#getBlocks()`:
/// the blocks to push in vanilla's resolver order, then the ones to destroy. `facing` is the
/// piston's facing; `vacant_head` is the head cell of a retracting piston (already removed when
/// vanilla resolves).
pub fn event_blocks(
    view: &dyn SignalView,
    base: BlockPos,
    facing: Face,
    extending: bool,
    vacant_head: Option<BlockPos>,
) -> Vec<BlockPos> {
    let mut resolver = Vanilla {
        world: view,
        base,
        vacant_head,
        push: if extending { facing } else { opposite(facing) },
        to_push: Vec::new(),
        to_destroy: Vec::new(),
    };
    if !resolver.resolve(extending, facing) {
        return Vec::new();
    }
    let mut blocks = resolver.to_push;
    blocks.extend(resolver.to_destroy);
    blocks
}
pub(crate) fn partner(view: &dyn BlockView, pos: BlockPos, state: BlockState) -> Option<BlockPos> {
    let facing = face_prop(state, "facing")?;
    let (base_pos, head_pos) = if name(state) == "minecraft:piston_head" {
        (opposite(facing).offset(pos), pos)
    } else {
        (pos, facing.offset(pos))
    };
    let base = view.block(base_pos)?;
    let head = view.block(head_pos)?;
    (flag(base, "extended")
        && face_prop(base, "facing") == face_prop(head, "facing")
        && name(head) == "minecraft:piston_head"
        && matches!(
            (name(base), prop(head, "type")),
            ("minecraft:piston", Some("normal")) | ("minecraft:sticky_piston", Some("sticky"))
        ))
    .then_some(if pos == base_pos { head_pos } else { base_pos })
}

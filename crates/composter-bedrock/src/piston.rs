//! Bedrock renders the head from PistonArm progress and the payload from a
//! MovingBlock actor at each destination (Geyser's PistonBlockEntity).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use composter_bedrock_protocol::blocks::{carried_block, network_block_hash_simple};
use composter_bedrock_protocol::codec::BlockPos as WirePos;
use composter_bedrock_protocol::packets::{BlockActorData, Packet, UpdateBlock, block_update_flags};
use composter_data::blocks;
use composter_nbt::{Compound, Tag};
use composter_world::{BlockPos, BlockState, Chunk, ChunkPos, Face, PistonMotion};
use tokio::time::Instant;

use crate::play::block_updates;

fn wire(p: BlockPos) -> WirePos {
    WirePos {
        x: p.x,
        y: p.y,
        z: p.z,
    }
}
fn actor(p: BlockPos, id: &str) -> Compound {
    Compound::new()
        .with("id", id)
        .with("x", p.x)
        .with("y", p.y)
        .with("z", p.z)
}
fn arm(p: BlockPos, sticky: bool, state: i8, progress: f32, previous: f32) -> Compound {
    actor(p, "PistonArm")
        .with("Sticky", sticky)
        .with("isMovable", false)
        .with("Progress", progress)
        .with("LastProgress", previous)
        .with("NewState", state)
        .with("State", state)
}

pub(super) fn static_arm(p: BlockPos, state: BlockState) -> Option<Compound> {
    let sticky = match blocks::name(state)? {
        "minecraft:sticky_piston" => true,
        "minecraft:piston" => false,
        _ => return None,
    };
    let extended = blocks::properties(state).any(|pair| pair == ("extended", "true"));
    let progress = if extended { 1. } else { 0. };
    Some(arm(
        p,
        sticky,
        if extended { 2 } else { 0 },
        progress,
        progress,
    ))
}

fn actor_packet(p: BlockPos, data: Compound) -> Packet {
    BlockActorData {
        position: wire(p),
        data,
    }
    .into()
}

fn final_packets(p: BlockPos, state: BlockState, out: &mut Vec<Packet>) {
    out.extend(block_updates(p, state).map(Packet::from));
    if let Some(data) = static_arm(p, state) {
        out.push(actor_packet(p, data));
    }
}

fn previous_position(dest: BlockPos, facing: Face, extending: bool) -> BlockPos {
    let delta = facing.offset(BlockPos::new(0, 0, 0));
    let sign = if extending { 1 } else { -1 };
    BlockPos::new(
        dest.x.saturating_sub(sign * delta.x),
        dest.y.saturating_sub(sign * delta.y),
        dest.z.saturating_sub(sign * delta.z),
    )
}

fn moving_block(
    out: &mut Vec<Packet>,
    dest: BlockPos,
    state: BlockState,
    base: BlockPos,
    extending: bool,
) -> bool {
    let Some(carried) = carried_block(state.0) else {
        return false;
    };
    out.push(
        UpdateBlock {
            position: wire(dest),
            block_runtime_id: network_block_hash_simple("minecraft:moving_block"),
            flags: block_update_flags::DEFAULT,
            layer: 0,
        }
        .into(),
    );
    let mut data = actor(dest, "MovingBlock")
        .with("expanding", extending)
        .with("movingBlock", carried)
        .with("isMovable", true)
        .with("pistonPosX", base.x)
        .with("pistonPosY", base.y)
        .with("pistonPosZ", base.z);
    if let Some(nested) = static_arm(dest, state) {
        data.insert("movingEntity", nested);
    }
    out.push(actor_packet(dest, data));
    true
}

fn owner(m: PistonMotion) -> Option<BlockPos> {
    m.base.or_else(|| {
        m.source.then(|| {
            if m.extending {
                previous_position(m.pos, m.facing, true)
            } else {
                m.pos
            }
        })
    })
}

fn sticky_source(m: PistonMotion) -> bool {
    blocks::name(m.state) == Some("minecraft:sticky_piston")
        || blocks::properties(m.state).any(|p| p == ("type", "sticky"))
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Motion {
    Extend,
    Retract,
    Drop,
}

impl Motion {
    pub(super) fn from_event(extending: bool, leave_block: bool) -> Self {
        if extending {
            Self::Extend
        } else if leave_block {
            Self::Drop
        } else {
            Self::Retract
        }
    }

    fn frame_packet(
        self,
        base: BlockPos,
        sticky: bool,
        frame: u8,
        previous: u8,
        attached: Vec<i32>,
    ) -> Packet {
        let progress = |frame: u8| {
            let p = f32::from(frame.min(2)) * 0.5;
            if self == Self::Extend { p } else { 1. - p }
        };
        let state = match self {
            Self::Extend => 1,
            Self::Retract => 3,
            Self::Drop => 2,
        };
        actor_packet(
            base,
            arm(base, sticky, state, progress(frame), progress(previous))
                .with("AttachedBlocks", Tag::IntArray(attached)),
        )
    }
}

struct Animation {
    base: BlockPos,
    motion: Motion,
    sticky: bool,
    attached: Vec<i32>,
    started: Instant,
    frame: u8,
    settled: Arc<[(BlockPos, BlockState)]>,
}

impl Animation {
    fn frame_packet(&self) -> Packet {
        self.motion.frame_packet(
            self.base,
            self.sticky,
            self.frame,
            self.frame.saturating_sub(1),
            self.attached.clone(),
        )
    }
}

#[derive(Default)]
pub(super) struct Pistons {
    active: BTreeMap<BlockPos, Animation>,
    // A later authoritative write can interrupt a stroke before its final frame.
    cells: BTreeMap<BlockPos, (BlockPos, BlockState)>,
    /// Only cells first seen after the block event. Their frames come from the core.
    snapshots: BTreeMap<BlockPos, PistonMotion>,
}

impl Pistons {
    fn finish(&mut self, base: BlockPos, out: &mut Vec<Packet>, unloaded: Option<ChunkPos>) {
        let Some(a) = self.active.remove(&base) else {
            return;
        };
        for &(p, state) in a.settled.iter() {
            self.cells.remove(&p);
            if Some(p.chunk()) != unloaded {
                final_packets(p, state, out);
            }
        }
    }

    pub(super) fn interrupt(&mut self, settled: &[(BlockPos, BlockState)]) -> Vec<Packet> {
        let mut out = Vec::new();
        let overlaps: BTreeSet<_> = settled
            .iter()
            .filter_map(|(p, _)| self.cells.get(p).map(|(owner, _)| *owner))
            .collect();
        for owner in overlaps {
            self.finish(owner, &mut out, None);
        }
        out
    }

    pub(super) fn start(
        &mut self,
        base: BlockPos,
        piston: BlockState,
        facing: Face,
        motion: Motion,
        moved: &[(BlockPos, BlockState)],
        settled: Arc<[(BlockPos, BlockState)]>,
    ) -> Vec<Packet> {
        let mut out = self.interrupt(&settled);
        let extending = motion == Motion::Extend;
        let mut animation = Animation {
            base,
            motion,
            sticky: blocks::name(piston) == Some("minecraft:sticky_piston"),
            attached: Vec::new(),
            started: Instant::now(),
            frame: 0,
            settled,
        };
        for &(p, state) in animation.settled.iter() {
            self.cells.insert(p, (base, state));
            if p != base {
                out.extend(block_updates(p, BlockState::AIR).map(Packet::from));
            }
        }
        for &(dest, state) in moved {
            if blocks::name(state) == Some("minecraft:piston_head") {
                continue;
            }
            if !moving_block(&mut out, dest, state, base, extending) {
                continue;
            }
            let src = previous_position(dest, facing, extending);
            animation.attached.extend([src.x, src.y, src.z]);
        }
        out.push(animation.frame_packet());
        self.active.insert(base, animation);
        out
    }

    /// Materialize an already-moving piston for a client that missed its block event.
    /// A later chunk frame refreshes a neighbouring arm's attachment list as well.
    pub(super) fn snapshot(
        &mut self,
        chunk: &Chunk,
        first: bool,
        sent: impl Fn(ChunkPos) -> bool,
    ) -> Vec<Packet> {
        if chunk.moving_pistons.is_empty() && self.snapshots.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut bases = BTreeSet::new();
        if first {
            bases.extend(
                self.snapshots
                    .values()
                    .filter_map(|m| owner(*m))
                    .filter(|p| p.chunk() == chunk.pos),
            );
        }
        self.snapshots.retain(|&p, old| {
            if p.chunk() != chunk.pos {
                return true;
            }
            if self.cells.contains_key(&p) {
                return false;
            }
            if chunk
                .moving_pistons
                .iter()
                .any(|m| m.pos == p && m.order == old.order)
            {
                return true;
            }
            let state = chunk.get_block((p.x & 15) as usize, p.y, (p.z & 15) as usize);
            final_packets(p, state, &mut out);
            if let Some(base) = owner(*old) {
                bases.insert(base);
                if old.source
                    && old.extending
                    && sent(base.chunk())
                    && !self.active.contains_key(&base)
                {
                    if base.chunk() == chunk.pos {
                        if let Some(data) = static_arm(
                            base,
                            chunk.get_block((base.x & 15) as usize, base.y, (base.z & 15) as usize),
                        ) {
                            out.push(actor_packet(base, data));
                        }
                    } else {
                        out.push(actor_packet(
                            base,
                            arm(base, sticky_source(*old), 2, 1., 1.),
                        ));
                    }
                }
            }
            false
        });
        for &m in &chunk.moving_pistons {
            let Some(base) = owner(m) else { continue };
            if self.cells.contains_key(&m.pos) || self.active.contains_key(&base) {
                continue;
            }
            let prev = self.snapshots.insert(m.pos, m);
            if !first && prev == Some(m) {
                continue;
            }
            bases.insert(base);
            if !first && prev.is_some_and(|p| p.order == m.order) {
                continue;
            }
            if m.source {
                if m.extending {
                    out.extend(block_updates(m.pos, BlockState::AIR).map(Packet::from));
                }
            } else {
                moving_block(&mut out, m.pos, m.state, base, m.extending);
            }
        }
        for base in bases {
            if !sent(base.chunk()) {
                continue;
            }
            let Some(source) = self
                .snapshots
                .values()
                .find(|m| m.source && owner(**m) == Some(base))
            else {
                continue;
            };
            let attached = self
                .snapshots
                .values()
                .filter(|m| !m.source && owner(**m) == Some(base))
                .flat_map(|m| {
                    let p = previous_position(m.pos, m.facing, m.extending);
                    [p.x, p.y, p.z]
                })
                .collect();
            out.push(Motion::from_event(source.extending, false).frame_packet(
                base,
                sticky_source(*source),
                source.current_step,
                source.step,
                attached,
            ));
        }
        out
    }

    pub(super) fn advance(&mut self, now: Instant) -> Vec<Packet> {
        let mut out = Vec::new();
        let mut done = Vec::new();
        for (&base, a) in &mut self.active {
            while now.duration_since(a.started)
                >= Duration::from_millis(50 * u64::from(a.frame + 1))
            {
                a.frame += 1;
                if a.frame == 3 {
                    done.push(base);
                    break;
                }
                out.push(a.frame_packet());
            }
        }
        for base in done {
            self.finish(base, &mut out, None);
        }
        out
    }

    pub(super) fn change(&mut self, p: BlockPos, state: BlockState) -> Vec<Packet> {
        let mut out = Vec::new();
        if let Some(&(base, expected)) = self.cells.get(&p) {
            if state == expected {
                return out;
            }
            self.finish(base, &mut out, None);
        }
        final_packets(p, state, &mut out);
        out
    }

    pub(super) fn unload(&mut self, column: ChunkPos) -> Vec<Packet> {
        self.snapshots.retain(|p, _| p.chunk() != column);
        let bases: BTreeSet<_> = self
            .cells
            .iter()
            .filter(|(p, _)| p.chunk() == column)
            .map(|(_, (b, _))| *b)
            .collect();
        let mut out = Vec::new();
        for base in bases {
            self.finish(base, &mut out, Some(column));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_chunk_during_stroke_restores_the_visible_arm_and_settles_the_payload() {
        let base = BlockPos::new(15, 2, 4);
        let head = Face::East.offset(base);
        let dest = Face::East.offset(head);
        let mut left = Chunk::new(base.chunk(), "minecraft:plains");
        let mut right = Chunk::new(head.chunk(), "minecraft:plains");
        let extended = blocks::state_from_properties(
            "minecraft:sticky_piston",
            &[("facing", "east"), ("extended", "true")],
        )
        .unwrap();
        let head_state = blocks::state_from_properties(
            "minecraft:piston_head",
            &[("facing", "east"), ("type", "sticky")],
        )
        .unwrap();
        let stone = blocks::default_state("minecraft:stone").unwrap();
        left.set_block(15, 2, 4, extended);
        right.set_block(0, 2, 4, head_state);
        right.set_block(1, 2, 4, stone);
        let source = PistonMotion {
            pos: head,
            state: head_state,
            facing: Face::East,
            extending: true,
            source: true,
            step: 0,
            current_step: 1,
            base: Some(base),
            order: 2,
        };
        right.moving_pistons.extend([
            source,
            PistonMotion {
                pos: dest,
                state: stone,
                source: false,
                order: 1,
                ..source
            },
        ]);
        let mut pistons = Pistons::default();
        let packets = pistons.snapshot(&right, true, |p| p == right.pos);
        assert!(packets.iter().any(|p|matches!(p,Packet::BlockActorData(d) if d.position==wire(dest)
            && d.data.get_str("id")==Some("MovingBlock") && d.data.get("pistonPosX")==Some(&Tag::Int(base.x)))));
        assert!(
            packets
                .iter()
                .all(|p| !matches!(p,Packet::BlockActorData(d) if d.position==wire(base)))
        );
        let packets = pistons.snapshot(&left, true, |_| true);
        assert!(
            matches!(packets.last(),Some(Packet::BlockActorData(d)) if d.position==wire(base)
            && d.data.get("Progress")==Some(&Tag::Float(0.5)) && d.data.get("Sticky")==Some(&Tag::Byte(1))
            && d.data.get("AttachedBlocks")==Some(&Tag::IntArray(vec![head.x,head.y,head.z])))
        );
        for m in &mut right.moving_pistons {
            m.step = 1;
            m.current_step = 2;
        }
        let packets = pistons.snapshot(&right, false, |_| true);
        assert_eq!(packets.len(), 1);
        assert!(
            matches!(&packets[0],Packet::BlockActorData(d) if d.data.get("Progress")==Some(&Tag::Float(1.))
            && d.data.get("LastProgress")==Some(&Tag::Float(0.5)))
        );
        right.moving_pistons.clear();
        let packets = pistons.snapshot(&right, false, |_| true);
        assert!(packets.iter().any(
            |p| matches!(p,Packet::UpdateBlock(b) if b.position==wire(dest)
            && b.block_runtime_id==composter_bedrock_protocol::blocks::java_state_to_bedrock(stone.0))
        ));
        assert!(pistons.snapshots.is_empty());
        assert!(pistons.snapshot(&right, false, |_| true).is_empty());
    }

    #[test]
    fn interrupted_strokes_never_overwrite_newer_blocks_or_unloaded_columns() {
        let mut animations = Pistons::default();
        let base = BlockPos::new(15, 1, 0);
        let head = Face::East.offset(base);
        let dest = Face::East.offset(head);
        let retracted = blocks::default_state("minecraft:sticky_piston").unwrap();
        let extended =
            blocks::state_from_properties("minecraft:sticky_piston", &[("extended", "true")])
                .unwrap();
        let stone = blocks::default_state("minecraft:stone").unwrap();
        let settled: Arc<[_]> = [
            (base, extended),
            (
                head,
                blocks::default_state("minecraft:piston_head").unwrap(),
            ),
            (dest, stone),
        ]
        .into();
        animations.start(
            base,
            retracted,
            Face::East,
            Motion::Extend,
            &[(dest, stone)],
            Arc::clone(&settled),
        );
        assert!(animations.change(dest, stone).is_empty());
        let packets = animations.change(dest, BlockState::AIR);
        assert!(matches!(packets.last(), Some(Packet::UpdateBlock(update))
            if update.position == wire(dest) && update.block_runtime_id == composter_bedrock_protocol::blocks::air_block()));
        assert!(
            animations
                .advance(Instant::now() + Duration::from_secs(1))
                .is_empty()
        );

        animations.start(
            base,
            retracted,
            Face::East,
            Motion::Extend,
            &[(dest, stone)],
            settled,
        );
        let corrections = animations.unload(head.chunk());
        assert!(corrections.iter().all(|p| match p {
            Packet::UpdateBlock(b) => b.position == wire(base),
            Packet::BlockActorData(b) => b.position == wire(base),
            _ => false,
        }));
        assert!(!corrections.is_empty() && animations.cells.is_empty());

        let packets = animations.start(
            base,
            extended,
            Face::East,
            Motion::Drop,
            &[],
            [(base, retracted), (head, BlockState::AIR)].into(),
        );
        assert!(
            matches!(packets.last(),Some(Packet::BlockActorData(a)) if a.data.get("State")==Some(&Tag::Byte(2))
            && a.data.get("AttachedBlocks")==Some(&Tag::IntArray(Vec::new())))
        );
    }
}

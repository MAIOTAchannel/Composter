//! Flow control for chunk packets, mirroring vanilla's `PlayerChunkSender`: the client reports
//! how many chunks per tick it can take (`chunk_batch_received`), a per-tick quota accumulates
//! from that rate, and up to [`MAX_UNACKNOWLEDGED_BATCHES`] batches may be in flight. Chunks go
//! out in the order the core queued them (nearest first).

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use composter_world::{BlockPos, BlockState, Chunk, ChunkPos};

/// Vanilla's starting rate, in chunks per tick.
const START_CHUNKS_PER_TICK: f32 = 9.0;
const MIN_CHUNKS_PER_TICK: f32 = 0.01;
const MAX_CHUNKS_PER_TICK: f32 = 64.0;
/// Batches in flight once the client has acknowledged one; until then only one.
const MAX_UNACKNOWLEDGED_BATCHES: u32 = 10;

/// Where a chunk is in the client's pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChunkState {
    /// Waiting for a batch; the snapshot here is the one that will be written.
    Queued,
    /// Written (or in a batch being written): later changes go out as packets.
    Sent,
    Absent,
}

#[derive(Debug)]
pub(crate) struct ChunkSender {
    queue: VecDeque<Arc<Chunk>>,
    queued: HashSet<ChunkPos>,
    /// Chunks the client has (or will have once the in-flight batches arrive).
    sent: HashSet<ChunkPos>,
    desired_per_tick: f32,
    quota: f32,
    unacknowledged: u32,
    max_unacknowledged: u32,
}

impl ChunkSender {
    pub fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            queued: HashSet::new(),
            sent: HashSet::new(),
            desired_per_tick: START_CHUNKS_PER_TICK,
            quota: 0.0,
            unacknowledged: 0,
            max_unacknowledged: 1,
        }
    }

    /// Queues a chunk. A chunk already queued is replaced by the newer snapshot in place.
    pub fn load(&mut self, chunk: Arc<Chunk>) {
        if self.queued.insert(chunk.pos) {
            self.queue.push_back(chunk);
        } else if let Some(slot) = self.queue.iter_mut().find(|c| c.pos == chunk.pos) {
            *slot = chunk;
        }
    }

    pub fn state(&self, pos: ChunkPos) -> ChunkState {
        if self.queued.contains(&pos) {
            ChunkState::Queued
        } else if self.sent.contains(&pos) {
            ChunkState::Sent
        } else {
            ChunkState::Absent
        }
    }

    /// Applies a block change to the snapshot of a chunk that is still queued, so the client
    /// never receives the chunk without it. Returns the chunk's state; for `Sent` the caller
    /// must send the change as a packet.
    pub fn apply_block(&mut self, pos: BlockPos, state: BlockState) -> ChunkState {
        let chunk_pos = pos.chunk();
        let where_is = self.state(chunk_pos);
        if where_is == ChunkState::Queued
            && let Some(chunk) = self.queue.iter_mut().find(|c| c.pos == chunk_pos)
        {
            let chunk = Arc::make_mut(chunk);
            chunk.moving_pistons.retain(|m| m.pos != pos);
            chunk.set_block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize, state);
        }
        where_is
    }

    /// Applies a changed block entity to the snapshot of a chunk that is still queued. Returns
    /// the chunk's state; for `Sent` the caller must send the update as a packet.
    pub fn apply_block_entity(
        &mut self,
        pos: BlockPos,
        entity: &composter_world::BlockEntity,
    ) -> ChunkState {
        let chunk_pos = pos.chunk();
        let where_is = self.state(chunk_pos);
        if where_is == ChunkState::Queued
            && let Some(chunk) = self.queue.iter_mut().find(|c| c.pos == chunk_pos)
        {
            Arc::make_mut(chunk).set_block_entity(pos, Some(entity.clone()));
        }
        where_is
    }

    /// Returns true when the client has the chunk and must be told to forget it.
    pub fn unload(&mut self, pos: ChunkPos) -> bool {
        if self.queued.remove(&pos) {
            self.queue.retain(|c| c.pos != pos);
            return false;
        }
        self.sent.remove(&pos)
    }

    /// Handles `chunk_batch_received`. An acknowledgement with no batch in flight is ignored.
    pub fn batch_received(&mut self, desired_per_tick: f32) {
        if self.unacknowledged == 0 {
            return;
        }
        self.unacknowledged -= 1;
        self.desired_per_tick = if desired_per_tick.is_nan() {
            MIN_CHUNKS_PER_TICK
        } else {
            desired_per_tick.clamp(MIN_CHUNKS_PER_TICK, MAX_CHUNKS_PER_TICK)
        };
        if self.unacknowledged == 0 {
            self.quota = 1.0;
        }
        self.max_unacknowledged = MAX_UNACKNOWLEDGED_BATCHES;
    }

    /// Call once per 50 ms tick. Returns the next batch if the quota and the in-flight limit allow.
    pub fn next_batch(&mut self) -> Option<Vec<Arc<Chunk>>> {
        if self.unacknowledged >= self.max_unacknowledged {
            return None;
        }
        let max_batch = self.desired_per_tick.max(1.0);
        self.quota = (self.quota + self.desired_per_tick).min(max_batch);
        if self.quota < 1.0 || self.queue.is_empty() {
            return None;
        }
        let size = (self.quota.floor() as usize).min(self.queue.len());
        let batch: Vec<Arc<Chunk>> = self.queue.drain(..size).collect();
        for chunk in &batch {
            self.queued.remove(&chunk.pos);
            self.sent.insert(chunk.pos);
        }
        self.unacknowledged += 1;
        self.quota -= size as f32;
        Some(batch)
    }

    /// Call when a batch could not be written at all, so it no longer counts as in flight.
    pub fn batch_aborted(&mut self) {
        self.unacknowledged = self.unacknowledged.saturating_sub(1);
    }

    /// Clears all chunk tracking state after a client level reset (e.g. `Respawn`).
    pub fn reset(&mut self) {
        self.queue.clear();
        self.queued.clear();
        self.sent.clear();
        self.quota = 0.0;
        self.unacknowledged = 0;
    }

    #[cfg(test)]
    fn pending(&self) -> usize {
        self.queue.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(x: i32, z: i32) -> Arc<Chunk> {
        Arc::new(Chunk::new(ChunkPos { x, z }, "minecraft:plains"))
    }

    fn pos(c: &Arc<Chunk>) -> (i32, i32) {
        (c.pos.x, c.pos.z)
    }

    fn filled(n: i32) -> ChunkSender {
        let mut s = ChunkSender::new();
        for i in 0..n {
            s.load(chunk(i, 0));
        }
        s
    }

    #[test]
    fn starts_with_nine_chunks_and_one_batch_in_flight() {
        let mut s = filled(30);
        let first = s.next_batch().unwrap();
        assert_eq!(
            first.iter().map(pos).collect::<Vec<_>>(),
            (0..9).map(|i| (i, 0)).collect::<Vec<_>>()
        );
        for _ in 0..5 {
            assert!(s.next_batch().is_none(), "needs an acknowledgement first");
        }
    }

    #[test]
    fn rate_and_several_batches_after_the_first_acknowledgement() {
        let mut s = filled(40);
        s.next_batch().unwrap();
        s.batch_received(2.5);
        // Quota restarts at 1, plus 2.5 per tick, capped at the rate: 2 chunks (0.5 left).
        assert_eq!(s.next_batch().unwrap().len(), 2);
        // The previous batch is still unacknowledged, yet the next may go out.
        assert_eq!(s.next_batch().unwrap().len(), 2);
        assert_eq!(s.next_batch().unwrap().len(), 2);
        // 10 batches in flight at most: 1 acknowledged already, so 9 more fit.
        let mut sent = 3;
        while s.next_batch().is_some() {
            sent += 1;
        }
        assert_eq!(sent, 10);
        s.batch_received(2.5);
        assert!(s.next_batch().is_some());
    }

    #[test]
    fn rate_is_clamped() {
        let mut s = filled(400);
        s.next_batch().unwrap();
        s.batch_received(1000.0);
        assert_eq!(s.next_batch().unwrap().len(), 64);
        s.batch_received(f32::NAN);
        // The acknowledgement restarts the quota at 1: one chunk now, then 0.01 per tick.
        assert_eq!(s.next_batch().unwrap().len(), 1);
        let mut ticks = 0;
        while s.next_batch().is_none() {
            ticks += 1;
            assert!(ticks < 200);
        }
        assert!(ticks >= 90, "ticks {ticks}");
        s.batch_received(-3.0);
        s.batch_received(-3.0);
        assert_eq!(
            s.next_batch().unwrap().len(),
            1,
            "negative rate clamps to 0.01"
        );
        s.batch_received(f32::INFINITY);
        assert_eq!(s.next_batch().unwrap().len(), 64);
    }

    #[test]
    fn unsolicited_ack_is_ignored() {
        let mut s = ChunkSender::new();
        s.batch_received(1.0);
        s.load(chunk(0, 0));
        s.load(chunk(1, 0));
        // The ignored ack must not have changed the initial rate or the in-flight limit.
        assert_eq!(s.next_batch().unwrap().len(), 2);
        s.load(chunk(2, 0));
        assert!(s.next_batch().is_none());
    }

    #[test]
    fn unload_dequeues_or_forgets() {
        let mut s = filled(12);
        let batch = s.next_batch().unwrap();
        assert_eq!(batch.len(), 9);
        // Queued: removed silently. Sent: the client must forget it. Unknown: nothing.
        assert!(!s.unload(ChunkPos { x: 10, z: 0 }));
        assert_eq!(s.pending(), 2);
        assert!(s.unload(ChunkPos { x: 3, z: 0 }));
        assert!(!s.unload(ChunkPos { x: 3, z: 0 }));
        assert!(!s.unload(ChunkPos { x: 99, z: 0 }));
        s.batch_received(9.0);
        assert_eq!(
            s.next_batch().unwrap().iter().map(pos).collect::<Vec<_>>(),
            vec![(9, 0), (11, 0)]
        );
    }

    #[test]
    fn reload_replaces_queued_snapshot() {
        let mut s = ChunkSender::new();
        s.load(chunk(0, 0));
        let newer = chunk(0, 0);
        s.load(Arc::clone(&newer));
        let batch = s.next_batch().unwrap();
        assert_eq!(batch.len(), 1);
        assert!(Arc::ptr_eq(&batch[0], &newer));
    }

    #[test]
    fn aborted_batch_unblocks() {
        let mut s = filled(2);
        s.next_batch().unwrap();
        s.load(chunk(2, 0));
        assert!(s.next_batch().is_none());
        s.batch_aborted();
        assert_eq!(s.next_batch().unwrap().len(), 1);
    }

    #[test]
    fn block_changes_reach_queued_snapshots_and_sent_chunks_need_packets() {
        let mut s = filled(2);
        let pos = BlockPos::new(3, 5, 2);
        let original = chunk(0, 0);
        assert_eq!(original.get_block(3, 5, 2), BlockState::AIR);
        assert_eq!(s.apply_block(pos, BlockState::DIRT), ChunkState::Queued);
        // Not in the pipeline at all.
        assert_eq!(
            s.apply_block(BlockPos::new(-100, 5, 0), BlockState::DIRT),
            ChunkState::Absent
        );
        let batch = s.next_batch().unwrap();
        assert_eq!(
            batch[0].get_block(3, 5, 2),
            BlockState::DIRT,
            "written with the change"
        );
        assert_eq!(batch[1].get_block(3, 5, 2), BlockState::AIR);
        assert_eq!(s.apply_block(pos, BlockState::AIR), ChunkState::Sent);
    }

    #[test]
    fn reset_clears_pipeline_and_allows_resending_chunks() {
        let mut s = filled(12);
        let first = s.next_batch().unwrap();
        assert_eq!(first.len(), 9);
        assert_eq!(s.state(ChunkPos { x: 0, z: 0 }), ChunkState::Sent);
        assert_eq!(s.state(ChunkPos { x: 10, z: 0 }), ChunkState::Queued);
        assert!(s.next_batch().is_none(), "in-flight limit reached");

        s.reset();
        assert_eq!(s.state(ChunkPos { x: 0, z: 0 }), ChunkState::Absent);
        assert_eq!(s.state(ChunkPos { x: 10, z: 0 }), ChunkState::Absent);
        assert_eq!(s.pending(), 0);

        s.load(chunk(0, 0));
        let resent = s.next_batch().expect("unacknowledged count was cleared");
        assert_eq!(resent.iter().map(pos).collect::<Vec<_>>(), vec![(0, 0)]);
        assert_eq!(s.state(ChunkPos { x: 0, z: 0 }), ChunkState::Sent);
    }
}

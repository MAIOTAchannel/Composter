//! Pacing of chunk packets. Bedrock has no acknowledgement for chunks, so the sender simply hands
//! out a fixed number per tick (the client decodes sub-chunks on its own thread and a burst of
//! hundreds of chunks makes frames huge). Chunks go out in the order the core queued them
//! (nearest first).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use composter_world::{BlockPos, BlockState, Chunk, ChunkPos};

/// Chunks sent per 50 ms tick: a view distance of 10 (441 chunks) arrives within three seconds.
pub(crate) const CHUNKS_PER_TICK: usize = 8;
/// Chunks waiting to be sent. The core never has more in view than a radius-32 square (4225);
/// more than this means the core and this frontend disagree, so the session ends.
pub(crate) const MAX_QUEUED_CHUNKS: usize = 8192;

#[derive(Debug, Default)]
pub(crate) struct ChunkSender {
    queue: VecDeque<Arc<Chunk>>,
    queued: HashSet<ChunkPos>,
    /// Chunks the client has (or will have once the queued packets are processed).
    sent: HashSet<ChunkPos>,
    /// With client-requested sub-chunks: the snapshot of every sent chunk, kept current with the
    /// block changes, so that a `SubChunkRequest` is answered with what the client should see.
    retained: Option<HashMap<ChunkPos, Arc<Chunk>>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct QueueOverflow;

impl ChunkSender {
    pub fn sent(&self, pos: ChunkPos) -> bool {
        self.sent.contains(&pos) && !self.queued.contains(&pos)
    }

    pub fn refresh_pending(&mut self, chunk: &Arc<Chunk>) -> bool {
        if self.queued.contains(&chunk.pos)
            && let Some(slot) = self.queue.iter_mut().find(|c| c.pos == chunk.pos)
        {
            *slot = Arc::clone(chunk);
            return true;
        }
        false
    }

    /// Changes may arrive while the original chunk snapshot waits for its turn.
    pub fn update_pending(&mut self, pos: BlockPos, state: BlockState) -> bool {
        if self.queued.contains(&pos.chunk())
            && let Some(chunk) = self.queue.iter_mut().find(|c| c.pos == pos.chunk())
        {
            Arc::make_mut(chunk).set_block_keep_light(
                (pos.x & 15) as usize,
                pos.y,
                (pos.z & 15) as usize,
                state,
            );
            return true;
        }
        false
    }
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    /// A sender that keeps the sent chunks for sub-chunk requests.
    pub fn with_requests(requests: bool) -> Self {
        Self {
            retained: requests.then(HashMap::new),
            ..Self::default()
        }
    }

    /// A block changed in a chunk the client has: the retained snapshot follows.
    pub fn apply_change(&mut self, pos: BlockPos, state: BlockState) {
        if let Some(chunk) = self.retained.as_mut().and_then(|r| r.get_mut(&pos.chunk())) {
            Arc::make_mut(chunk).set_block_keep_light(
                (pos.x & 15) as usize,
                pos.y,
                (pos.z & 15) as usize,
                state,
            );
        }
    }

    /// A newer snapshot of a chunk the client has (a piston moved).
    pub fn refresh_retained(&mut self, chunk: &Arc<Chunk>) {
        if let Some(slot) = self.retained.as_mut().and_then(|r| r.get_mut(&chunk.pos)) {
            *slot = Arc::clone(chunk);
        }
    }

    /// The chunk to answer a sub-chunk request from (only with requests enabled).
    pub fn retained(&self, pos: ChunkPos) -> Option<&Arc<Chunk>> {
        self.retained.as_ref()?.get(&pos)
    }

    pub fn requests(&self) -> bool {
        self.retained.is_some()
    }

    /// Queues a chunk; a chunk already queued is replaced by the newer snapshot in place.
    pub fn load(&mut self, chunk: Arc<Chunk>) -> Result<(), QueueOverflow> {
        if self.refresh_pending(&chunk) {
            return Ok(());
        }
        if self.queue.len() >= MAX_QUEUED_CHUNKS {
            return Err(QueueOverflow);
        }
        self.queued.insert(chunk.pos);
        self.queue.push_back(chunk);
        Ok(())
    }

    /// Forgets a chunk. Bedrock has no "forget chunk" packet: the client drops chunks outside
    /// the area of the next `NetworkChunkPublisherUpdate` by itself, so this only keeps the
    /// bookkeeping right and cancels chunks that were not sent yet.
    pub fn unload(&mut self, pos: ChunkPos) {
        if self.queued.remove(&pos) {
            self.queue.retain(|c| c.pos != pos);
        }
        self.sent.remove(&pos);
        if let Some(retained) = &mut self.retained {
            retained.remove(&pos);
        }
    }

    /// The chunks to send in this tick.
    pub fn next_batch(&mut self) -> Vec<Arc<Chunk>> {
        let n = self.queue.len().min(CHUNKS_PER_TICK);
        let batch: Vec<Arc<Chunk>> = self.queue.drain(..n).collect();
        for chunk in &batch {
            self.queued.remove(&chunk.pos);
            self.sent.insert(chunk.pos);
            if let Some(retained) = &mut self.retained {
                retained.insert(chunk.pos, Arc::clone(chunk));
            }
        }
        batch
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

    #[test]
    fn paces_and_keeps_order() {
        let mut s = ChunkSender::new();
        for x in 0..20 {
            s.load(chunk(x, 0)).unwrap();
        }
        let first = s.next_batch();
        assert_eq!(first.len(), CHUNKS_PER_TICK);
        assert_eq!(first[0].pos.x, 0);
        assert_eq!(first[7].pos.x, 7);
        assert_eq!(s.next_batch()[0].pos.x, 8);
        assert_eq!(s.next_batch().len(), 4);
        assert!(s.next_batch().is_empty());
    }

    #[test]
    fn unload_cancels_queued_chunks() {
        let mut s = ChunkSender::new();
        s.load(chunk(1, 1)).unwrap();
        s.load(chunk(2, 2)).unwrap();
        s.unload(ChunkPos { x: 1, z: 1 });
        assert_eq!(s.pending(), 1);
        let sent = s.next_batch();
        assert_eq!(sent.len(), 1);
        s.unload(ChunkPos { x: 2, z: 2 });
        // Reloading a chunk that was unloaded after being sent is queued again.
        s.load(chunk(2, 2)).unwrap();
        assert_eq!(s.pending(), 1);
    }

    #[test]
    fn pending_block_change_is_part_of_the_first_chunk_snapshot() {
        let mut sender = ChunkSender::new();
        let queued = chunk(1, -1);
        sender.load(queued.clone()).unwrap();
        let pos = BlockPos::new(17, 20, -2);
        assert!(sender.update_pending(pos, BlockState::DIRT));
        assert_eq!(queued.get_block(1, 20, 14), BlockState::AIR);
        assert_eq!(
            sender.next_batch()[0].get_block(1, 20, 14),
            BlockState::DIRT
        );
        assert!(sender.sent(pos.chunk()));
        assert!(!sender.update_pending(pos, BlockState::AIR));
    }

    #[test]
    fn replaces_and_bounds_the_queue() {
        let mut s = ChunkSender::new();
        s.load(chunk(0, 0)).unwrap();
        s.load(chunk(0, 0)).unwrap();
        assert_eq!(s.pending(), 1);
        for i in 1..MAX_QUEUED_CHUNKS as i32 {
            s.load(chunk(i, 5)).unwrap();
        }
        assert_eq!(s.load(chunk(-1, -1)), Err(QueueOverflow));
    }
}

//! The chunk cache: which chunks are in memory, who views them, and how they get there and
//! back to storage.
//!
//! Lifecycle of one position:
//!
//! * `acquire` registers a viewer (a player's view) and, if the chunk is not cached, asks the
//!   [`Pipeline`] for it: the I/O thread reads it (or finds nothing), a worker generates it if
//!   needed and always lights it. The entry is `Pending` until the result is applied at the
//!   start of a tick; then it is inserted and stitched to its loaded neighbours.
//! * `release` drops a viewer. A chunk without viewers is evicted at the end of the tick by
//!   [`ChunkCache::sweep`], but only when it is clean: a changed chunk stays cached (and keeps
//!   serving reads) until a write of its *current* version is confirmed by the I/O thread. That
//!   is what makes a transient storage failure harmless (the change stays, the write is retried)
//!   and what makes a load of a position with an unsaved change impossible (the entry is still
//!   there, so the storage is never asked).
//! * A chunk whose stored data could not be read is regenerated and marked `read_only`: it is
//!   never written back, so the unreadable data stays on disk for recovery. A write answered
//!   with [`StorageError::Unsupported`] marks the chunk `read_only` too and is not retried.
//!
//! Everything here runs on the tick thread, except that the extension API may block the tick
//! thread for one chunk ([`ChunkCache::ensure`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::Bound::{Excluded, Unbounded};
use std::sync::Arc;
use std::time::{Duration, Instant};

use composter_world::persist::StateStorage;
use composter_world::{
    BlockEntity, BlockPos, BlockState, Chunk, ChunkGenerator, ChunkPos, ChunkStorage, Furnace,
    ItemStack, LightEngine, LightWorld, StorageError, WORLD_HEIGHT, WORLD_MIN_Y,
};

use super::furnaces::furnace_kind;
use super::pipeline::{DataProps, Done, Pipeline};
use super::random_ticks::{RandomTickSection, randomly_ticks};
mod timers;
use timers::ActiveTick;

/// Slots of a chest-like block's container (3 rows of 9).
pub(super) const CONTAINER_SLOTS: usize = 27;
/// Slots of a hopper.
pub(super) const HOPPER_SLOTS: usize = 5;
/// Slots of a dropper or dispenser (3 rows of 3).
pub(super) const DISPENSER_SLOTS: usize = 9;

/// The block entity id of a supported shared inventory.
pub(super) fn container_kind(state: BlockState) -> Option<&'static str> {
    composter_data::blocks::block_entity_type(state).filter(|t| {
        matches!(
            *t,
            "minecraft:chest"
                | "minecraft:trapped_chest"
                | "minecraft:barrel"
                | "minecraft:shulker_box"
                | "minecraft:hopper"
                | "minecraft:dropper"
                | "minecraft:dispenser"
                | "minecraft:crafter"
                | "minecraft:brewing_stand"
        ) || furnace_kind(t).is_some()
    })
}

/// Slots of the container of block entity type `id`.
pub(super) fn slots_of(id: &str) -> usize {
    match id {
        "minecraft:hopper" => HOPPER_SLOTS,
        "minecraft:dropper" | "minecraft:dispenser" | "minecraft:crafter" => DISPENSER_SLOTS,
        "minecraft:brewing_stand" => 5,
        _ if furnace_kind(id).is_some() => 3,
        _ => CONTAINER_SLOTS,
    }
}

/// The empty block entity of the kinds that hold their own data rather than a shared container
/// (signs, jukeboxes, campfires, bells, chiseled bookshelves, lecterns, decorated pots).
pub(super) fn data_entity(id: &str) -> Option<BlockEntity> {
    use composter_world::{Beacon, Campfire, ChiseledBookshelf, Conduit, DecoratedPot, Jukebox, Lectern};
    Some(match id {
        "minecraft:banner" | "minecraft:skull" => BlockEntity::Decoration(
            composter_world::Decoration::capture(id, &composter_nbt::Compound::new())?,
        ),
        "minecraft:sign" | "minecraft:hanging_sign" => BlockEntity::Sign(Box::default()),
        "minecraft:jukebox" => BlockEntity::Jukebox(Jukebox::default()),
        "minecraft:campfire" => BlockEntity::Campfire(Campfire::default()),
        "minecraft:bell" => BlockEntity::Bell,
        "minecraft:chiseled_bookshelf" => {
            BlockEntity::ChiseledBookshelf(ChiseledBookshelf::default())
        }
        "minecraft:lectern" => BlockEntity::Lectern(Lectern::default()),
        "minecraft:decorated_pot" => BlockEntity::DecoratedPot(DecoratedPot::default()),
        "minecraft:beacon" => BlockEntity::Beacon(Beacon::default()),
        "minecraft:conduit" => BlockEntity::Conduit(Conduit::default()),
        "minecraft:beehive" => BlockEntity::Beehive(composter_world::Beehive::default()),
        "minecraft:creaking_heart" => BlockEntity::CreakingHeart(composter_world::CreakingHeart::default()),
        "minecraft:brushable_block" => BlockEntity::Brushable(composter_world::Brushable::default()),
        "minecraft:command_block" => BlockEntity::CommandBlock(Box::default()),
        "minecraft:structure_block" => BlockEntity::Structure(Box::new(
            composter_world::StructureBlock::new(composter_world::StructureMode::Load),
        )),
        "minecraft:jigsaw" => BlockEntity::Jigsaw(Box::default()),
        "minecraft:mob_spawner" => BlockEntity::Spawner(Box::default()),
        "minecraft:trial_spawner" => BlockEntity::TrialSpawner(Box::default()),
        "minecraft:vault" => BlockEntity::Vault(Box::new(composter_world::Vault::new(
            composter_data::items::id("minecraft:trial_key").map(|key| ItemStack::new(key, 1)),
        ))),
        _ => return None,
    })
}

/// [`data_entity`] for the block `state`: the repeating and chain command blocks are created
/// "Always Active" (`CommandBlock.newBlockEntity`: `setAutomatic(automatic)`).
pub(super) fn data_entity_for(state: BlockState, id: &str) -> Option<BlockEntity> {
    let mut entity = data_entity(id)?;
    if let BlockEntity::Jigsaw(jigsaw) = &mut entity {
        // `JigsawBlockEntity.loadAdditional`: a missing joint is aligned for a horizontal front.
        let horizontal = composter_data::blocks::properties(state)
            .find(|p| p.0 == "orientation")
            .is_some_and(|(_, v)| !(v.starts_with("up_") || v.starts_with("down_")));
        jigsaw.joint = if horizontal {
            composter_world::JigsawJoint::Aligned
        } else {
            composter_world::JigsawJoint::Rollable
        };
    }
    if let BlockEntity::Structure(structure) = &mut entity {
        // `StructureBlockEntity`: the mode comes from the block state.
        structure.mode = match composter_data::blocks::properties(state).find(|p| p.0 == "mode") {
            Some((_, "save")) => composter_world::StructureMode::Save,
            Some((_, "corner")) => composter_world::StructureMode::Corner,
            Some((_, "data")) => composter_world::StructureMode::Data,
            _ => composter_world::StructureMode::Load,
        };
    }
    if let BlockEntity::CommandBlock(block) = &mut entity
        && composter_data::blocks::name(state) != Some("minecraft:command_block")
    {
        block.auto = true;
    }
    Some(entity)
}

/// Whether the block entity needs a tick every game tick (a playing jukebox, a campfire with
/// food on it, a ringing bell).
pub(super) fn ticks(entity: &BlockEntity) -> bool {
    match entity {
        BlockEntity::Jukebox(j) => j.ticks_since_started.is_some(),
        BlockEntity::Campfire(c) => {
            c.items.iter().any(Option::is_some) || c.progress.iter().any(|p| *p > 0)
        }
        BlockEntity::Beehive(h) => !h.bees.is_empty(),
        BlockEntity::CreakingHeart(_) => true,
        BlockEntity::Beacon(_) | BlockEntity::Conduit(_) | BlockEntity::Spawner(_) => true,
        BlockEntity::TrialSpawner(_) | BlockEntity::Vault(_) => true,
        BlockEntity::Crafter(c) => c.crafting_ticks > 0,
        _ => false,
    }
}

fn empty_container(id: &str) -> BlockEntity {
    if furnace_kind(id).is_some() {
        BlockEntity::Furnace(Furnace::default())
    } else if id == "minecraft:brewing_stand" {
        BlockEntity::BrewingStand(composter_world::BrewingStand::default())
    } else if id == "minecraft:crafter" {
        BlockEntity::Crafter(composter_world::Crafter::new())
    } else if id == "minecraft:hopper" {
        BlockEntity::Hopper {
            items: vec![None; HOPPER_SLOTS],
            custom_name: None,
            cooldown: -1,
        }
    } else {
        BlockEntity::Container {
            items: vec![None; slots_of(id)],
            custom_name: None,
            loot_table: None,
            metadata: Default::default(),
        }
    }
}

/// Ticks to wait before a chunk whose write failed is written again by the sweep.
const SAVE_RETRY_TICKS: u64 = 100;
/// Longest the tick thread waits for the storage threads in one blocking call.
const WAIT_LIMIT: Duration = Duration::from_secs(120);
/// Rounds of `save_all_blocking` before it gives up on chunks that keep failing.
const SAVE_ROUNDS: usize = 3;

struct Entry {
    viewers: u32,
    state: State,
}

enum State {
    /// Requested; the result with this request id is awaited. `keep`: somebody waits for it
    /// without being a viewer (an extension call), so it is inserted even with no viewer.
    Pending {
        req: u64,
        keep: bool,
    },
    Loaded(Loaded),
}

struct ReadyChunk {
    pos: ChunkPos,
    req: u64,
    chunk: Chunk,
    read_only: bool,
}

struct Loaded {
    chunk: Arc<Chunk>,
    random_tick_counts: Vec<u16>,
    active_ticks: HashMap<BlockPos, ActiveTick>,
    ticks_paused: bool,
    /// Counts edits; a write is confirmed for the version it carried.
    version: u64,
    /// Generated in memory and not yet written to storage.
    unsaved_generation: bool,
    /// Changed since the last confirmed write.
    dirty: bool,
    read_only: bool,
    /// Version of the write the I/O thread has not answered yet.
    in_flight: Option<u64>,
    retry_after: u64,
    /// Entities of this chunk may be live in the game (restored from `chunk.entities` or
    /// snapshotted into it); a stash takes them out again.
    live: bool,
}

/// The loaded chunks as the light engine sees them. Light writes do not mark a chunk dirty:
/// every chunk is relit when it is loaded, so stored light is only a courtesy.
struct Lw<'a>(&'a mut HashMap<ChunkPos, Entry>);

impl LightWorld for Lw<'_> {
    fn chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        match &self.0.get(&pos)?.state {
            State::Loaded(l) => Some(&l.chunk),
            State::Pending { .. } => None,
        }
    }

    fn chunk_mut(&mut self, pos: ChunkPos) -> Option<&mut Chunk> {
        match &mut self.0.get_mut(&pos)?.state {
            State::Loaded(l) => Some(Arc::make_mut(&mut l.chunk)),
            State::Pending { .. } => None,
        }
    }
}

pub(super) struct ChunkCache {
    pub(super) io: Pipeline,
    entries: HashMap<ChunkPos, Entry>,
    pub(super) pistons: super::piston::MovingPistons,
    engine: LightEngine,
    next_req: u64,
    next_token: u64,
    /// Jobs sent to the pipeline whose result was not applied yet.
    outstanding: usize,
    /// Chunks whose light changed since the game last drained this.
    pub(super) light_dirty: HashSet<ChunkPos>,
    pub(super) circuit_loads: VecDeque<ChunkPos>,
    /// Chunks the generator just produced; the game runs the generation-time animal spawn.
    pub(super) fresh_chunks: VecDeque<ChunkPos>,
    /// Viewed chunks whose stored entities are waiting to be made live.
    restore_queue: VecDeque<ChunkPos>,
    pub(super) furnaces: BTreeSet<BlockPos>,
    /// Jukeboxes and campfires that may have work to do on the next tick.
    pub(super) tickers: BTreeSet<BlockPos>,
    /// Spawner delay resets waiting for the world's next block event phase.
    pub(super) pending_spawner_events: BTreeSet<BlockPos>,
    /// The sherds of decorated pots that just went away with their block, until their loot
    /// is dropped.
    pub(super) pot_sherds: HashMap<BlockPos, composter_world::Component>,
    /// The bees of a hive that was removed, until its silk-touched drop carries them.
    pub(super) hive_bees: HashMap<BlockPos, Vec<composter_world::HiveBee>>,
    /// Conduits: whether they are active and the game tick after which the short ambient
    /// sound may play next.
    pub(super) conduits: HashMap<BlockPos, (bool, u64)>,
    /// Brewing stands with work to do.
    pub(super) brewing_stands: BTreeSet<BlockPos>,
    /// Loaded hoppers with the game tick of their last block entity tick
    /// (`HopperBlockEntity.tickedGameTime`).
    pub(super) hoppers: BTreeMap<BlockPos, u64>,
    /// When each loaded hopper joined the block entity tickers; vanilla ticks them in that order.
    pub(super) hopper_order: HashMap<BlockPos, u64>,
    next_hopper_order: u64,
    pub(super) daylight_detectors: HashMap<ChunkPos, BTreeSet<BlockPos>>,
    /// Sculk sensors, shriekers and catalysts by chunk (the vibration listeners).
    pub(super) sculk_blocks: HashMap<ChunkPos, BTreeSet<BlockPos>>,
    /// The vibration and spreader state of the sculk blocks.
    pub(super) sculk: super::sculk::SculkState,
    /// The portal point-of-interest index: `nether_portal` blocks by chunk, for every chunk that was
    /// loaded since the server started, kept after the chunk unloads (the portal search looks here).
    pub(super) portal_blocks: HashMap<ChunkPos, BTreeSet<BlockPos>>,
    random_tick_sections: BTreeSet<RandomTickSection>,
    circuit_due: std::collections::BTreeSet<ActiveTick>,
    /// `LevelTicks.toRunThisTick`: the due ticks collected at the start of the tick's run.
    /// They no longer count as scheduled, so the blocks may schedule themselves again.
    running: VecDeque<ActiveTick>,
    /// The tick whose due ticks were collected into `running`.
    collected_at: Option<u64>,
    pub(super) next_tick_order: u64,
    /// Loaded chunks without viewers, to be looked at by the sweep.
    unviewed: HashSet<ChunkPos>,
    pub(super) pending_loads: HashMap<ChunkPos, bool>,
    pub(super) unload_save: HashMap<ChunkPos, bool>,
    pub(super) forced: BTreeSet<(i32, i32)>,
    tickets_dirty: bool,
    tickets_read_only: bool,
    bukkit_pins: HashSet<ChunkPos>,
    explicit_loads: HashSet<ChunkPos>,
    /// Results for the game (player data, world data, operators) met while waiting.
    deferred: Vec<Done>,
    /// Finished non-priority chunks waiting to be inserted and stitched (FIFO, bounded per tick).
    ready_chunks: VecDeque<ReadyChunk>,
    /// Maximum non-priority chunks inserted and stitched per tick.
    pub(super) apply_cap: usize,
    pub(super) tick: u64,
    /// Chunks that could not be written in the last blocking save.
    pub(super) unsaved_after_save_all: usize,
    /// `[min, max)` block Y range of the dimension (chunks always hold the full overworld height).
    pub(super) y_range: (i32, i32),
}

impl super::Game {
    pub(super) fn preloading_tickets(&self) -> bool {
        self.chunks.pending_ticket() || self.slots.iter().flatten().any(|s| s.chunks.pending_ticket())
    }
}

impl ChunkCache {
    pub(super) fn new(
        generator: Arc<dyn ChunkGenerator>,
        mut storage: Box<dyn ChunkStorage>,
        state: Box<dyn StateStorage>,
        workers: usize,
    ) -> Self {
        let portal_blocks = storage
            .portal_index()
            .into_iter()
            .map(|(chunk, set)| (chunk, set.into_iter().collect()))
            .collect();
        let (restored, tickets_read_only) = match storage.forced_chunks() {
            Ok(rows) => (rows, false),
            Err(error) => {
                tracing::error!(%error, "cannot restore forced chunks; leaving tickets untouched");
                (Vec::new(), true)
            }
        };
        let mut cache = Self {
            forced: BTreeSet::new(),
            tickets_dirty: false,
            tickets_read_only,
            io: Pipeline::new(generator, storage, state, workers),
            entries: HashMap::new(),
            pistons: Default::default(),
            engine: LightEngine::new(),
            next_req: 1,
            next_token: 1,
            outstanding: 0,
            light_dirty: HashSet::new(),
            circuit_loads: VecDeque::new(),
            fresh_chunks: VecDeque::new(),
            restore_queue: VecDeque::new(),
            furnaces: BTreeSet::new(),
            tickers: BTreeSet::new(),
            pending_spawner_events: BTreeSet::new(),
            pot_sherds: HashMap::new(),
            hive_bees: HashMap::new(),
            conduits: HashMap::new(),
            brewing_stands: BTreeSet::new(),
            hoppers: BTreeMap::new(),
            hopper_order: HashMap::new(),
            next_hopper_order: 0,
            daylight_detectors: HashMap::new(),
            sculk_blocks: HashMap::new(),
            sculk: super::sculk::SculkState::default(),
            portal_blocks,
            random_tick_sections: BTreeSet::new(),
            circuit_due: Default::default(),
            running: VecDeque::new(),
            collected_at: None,
            next_tick_order: 0,
            unviewed: HashSet::new(),
            pending_loads: HashMap::new(),
            unload_save: HashMap::new(),
            bukkit_pins: HashSet::new(),
            explicit_loads: HashSet::new(),
            deferred: Vec::new(),
            ready_chunks: VecDeque::new(),
            apply_cap: super::MAX_CHUNK_APPLIES_PER_TICK,
            tick: 0,
            unsaved_after_save_all: 0,
            y_range: (WORLD_MIN_Y, WORLD_MIN_Y + WORLD_HEIGHT),
        };
        for pos in restored {
            if cache.forced.insert((pos.x, pos.z)) {
                cache.acquire(pos);
            }
        }
        cache
    }

    /// The command and Bukkit share this persistent reference. Plugin tickets are independent.
    pub(super) fn set_forced(&mut self, pos: ChunkPos, force: bool) -> bool {
        if self.tickets_read_only {
            return false;
        }
        let key = (pos.x, pos.z);
        if self.forced.contains(&key) == force {
            return true;
        }
        if force {
            if !self.ensure(pos) {
                return false;
            }
            self.acquire(pos);
            self.forced.insert(key);
        } else {
            self.forced.remove(&key);
            self.release(pos);
        }
        self.tickets_dirty = true;
        true
    }

    pub(super) fn token(&mut self) -> u64 {
        let t = self.next_token;
        self.next_token += 1;
        t
    }

    /// Records a job whose [`Done`] will come back.
    pub(super) fn expect_result(&mut self) {
        self.outstanding += 1;
    }

    fn request(&mut self, pos: ChunkPos, priority: bool) -> u64 {
        let req = self.next_req;
        self.next_req += 1;
        self.outstanding += 1;
        self.io.load_chunk(pos, req, priority);
        req
    }

    /// One temporary viewer per column shared by all plugin tickets.
    pub(super) fn bukkit_pin(&mut self, pos: ChunkPos, pin: bool) -> bool {
        if pin {
            if !self.ensure(pos) {
                return false;
            }
            if self.bukkit_pins.insert(pos) {
                self.acquire(pos);
            }
        } else if self.bukkit_pins.remove(&pos) {
            self.release(pos);
        }
        true
    }

    /// Registers one more viewer; requests the chunk if it is not cached.
    pub(super) fn acquire(&mut self, pos: ChunkPos) {
        if let Some(entry) = self.entries.get_mut(&pos) {
            entry.viewers += 1;
            self.unload_save.remove(&pos);
            self.unviewed.remove(&pos);
            self.resume_ticks(pos);
            self.queue_restore(pos);
            return;
        }
        let req = self.request(pos, false);
        self.entries.insert(
            pos,
            Entry {
                viewers: 1,
                state: State::Pending { req, keep: false },
            },
        );
    }

    /// Unregisters a viewer.
    pub(super) fn release(&mut self, pos: ChunkPos) {
        let Some(entry) = self.entries.get_mut(&pos) else {
            return;
        };
        entry.viewers = entry.viewers.saturating_sub(1);
        if entry.viewers == 0 && matches!(entry.state, State::Loaded(_)) {
            self.unviewed.insert(pos);
        }
    }

    pub(super) fn get(&self, pos: ChunkPos) -> Option<&Arc<Chunk>> {
        match &self.entries.get(&pos)?.state {
            State::Loaded(l) => Some(&l.chunk),
            State::Pending { .. } => None,
        }
    }

    fn pending_ticket(&self) -> bool {
        self.forced.iter().any(|&(x, z)| {
            matches!(self.entries.get(&ChunkPos { x, z }).map(|e| &e.state), Some(State::Pending { .. }))
        })
    }

    pub(super) fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.get(pos).is_some()
    }

    /// Every loaded chunk, in coordinate order.
    pub(super) fn loaded_positions(&self) -> Vec<ChunkPos> {
        let mut out: Vec<ChunkPos> = self
            .entries
            .iter()
            .filter(|(_, e)| matches!(e.state, State::Loaded(_)))
            .map(|(&p, _)| p)
            .collect();
        out.sort_by_key(|p| (p.x, p.z));
        out
    }

    /// Candidate sections in rotating coordinate order, bounded even if there are many
    /// loaded farms outside every participant's simulation distance.
    pub(super) fn random_tick_section_batch(
        &self,
        after: Option<RandomTickSection>,
        limit: usize,
    ) -> Vec<RandomTickSection> {
        let start = after.map_or(Unbounded, Excluded);
        let mut batch: Vec<_> = self
            .random_tick_sections
            .range((start, Unbounded))
            .take(limit)
            .copied()
            .collect();
        if let Some(after) = after {
            batch.extend(
                self.random_tick_sections
                    .range(..=after)
                    .take(limit - batch.len())
                    .copied(),
            );
        }
        batch
    }

    pub(super) fn has_random_tick_sections(&self) -> bool {
        !self.random_tick_sections.is_empty()
    }

    #[cfg(test)]
    pub(super) fn outstanding_jobs(&self) -> usize {
        self.outstanding + self.ready_chunks.len()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn viewers(&self, pos: ChunkPos) -> Option<u32> {
        self.entries.get(&pos).map(|e| e.viewers)
    }

    #[cfg(test)]
    pub(super) fn total_viewers(&self) -> u64 {
        self.entries.values().map(|e| u64::from(e.viewers)).sum()
    }

    #[cfg(test)]
    pub(super) fn is_dirty(&self, pos: ChunkPos) -> bool {
        match self.entries.get(&pos).map(|e| &e.state) {
            Some(State::Loaded(l)) => l.dirty,
            _ => false,
        }
    }

    #[cfg(test)]
    pub(super) fn is_read_only(&self, pos: ChunkPos) -> bool {
        match self.entries.get(&pos).map(|e| &e.state) {
            Some(State::Loaded(l)) => l.read_only,
            _ => false,
        }
    }

    /// Drains ready pipeline results and inserts at most [`Self::apply_cap`] non-priority
    /// chunks this tick. Priority chunks and non-chunk results are never delayed by the cap.
    pub(super) fn poll(&mut self) -> Vec<Done> {
        while let Some(done) = self.io.try_recv() {
            self.recv_one(done);
        }
        let mut applied = 0;
        while applied < self.apply_cap {
            let Some(ready) = self.ready_chunks.pop_front() else {
                break;
            };
            if self.insert_loaded(ready.pos, ready.req, ready.chunk, ready.read_only) {
                applied += 1;
            }
        }
        std::mem::take(&mut self.deferred)
    }

    /// Blocks until `done_when` holds or [`WAIT_LIMIT`] passes. Results of other kinds met on the
    /// way are kept for the next [`ChunkCache::poll`].
    fn wait_until(&mut self, done_when: impl Fn(&Self) -> bool) -> bool {
        let deadline = Instant::now() + WAIT_LIMIT;
        while !done_when(self) {
            let now = Instant::now();
            if now >= deadline {
                tracing::error!("timed out waiting for the storage threads");
                return false;
            }
            match self.io.recv_timeout(deadline - now) {
                Some(done) => self.recv_one(done),
                None => {
                    tracing::error!("the storage threads stopped answering");
                    return false;
                }
            }
        }
        true
    }

    /// Waits until every job sent to the pipeline so far has been answered.
    pub(super) fn wait_idle(&mut self) -> bool {
        self.wait_until(|c| c.outstanding == 0)
    }

    fn recv_one(&mut self, done: Done) {
        self.outstanding = self.outstanding.saturating_sub(1);
        match done {
            Done::Chunk {
                pos,
                req,
                chunk,
                read_only,
                priority,
            } => {
                let disposition = match self.entries.get(&pos) {
                    Some(entry) => match entry.state {
                        State::Pending { req: want, keep } if want == req => {
                            if entry.viewers == 0 && !keep {
                                0 // abandoned: remove entry and drop
                            } else if priority || keep {
                                1 // priority: insert immediately
                            } else {
                                2 // normal: queue for bounded per-tick insertion
                            }
                        }
                        _ => 3, // superseded or already loaded
                    },
                    None => 3,
                };
                match disposition {
                    0 => {
                        self.entries.remove(&pos);
                    }
                    1 => {
                        self.insert_loaded(pos, req, chunk, read_only);
                    }
                    2 => {
                        self.ready_chunks.push_back(ReadyChunk {
                            pos,
                            req,
                            chunk,
                            read_only,
                        });
                    }
                    _ => {}
                }
            }
            Done::Saved {
                pos,
                version,
                result,
            } => self.saved(pos, version, result),
            Done::Flushed { result, wrote_tickets } => {
                if let Err(error) = result {
                    self.tickets_dirty |= wrote_tickets;
                    tracing::error!(%error, "cannot flush the world to disk");
                }
            }
            other => self.deferred.push(other),
        }
    }

    fn insert_loaded(
        &mut self,
        pos: ChunkPos,
        req: u64,
        mut chunk: Chunk,
        read_only: bool,
    ) -> bool {
        let Some(entry) = self.entries.get_mut(&pos) else {
            return false;
        };
        let State::Pending { req: want, keep } = entry.state else {
            return false;
        };
        if want != req {
            return false; // An older request that was superseded by a priority request.
        }
        if entry.viewers == 0 && !keep {
            self.entries.remove(&pos); // Everybody lost interest while it was on its way.
            return false;
        }
        let viewed = entry.viewers > 0;
        if entry.viewers == 0 {
            self.unviewed.insert(pos);
        }
        let unsaved_generation = std::mem::take(&mut chunk.fresh);
        self.pending_loads.insert(pos, unsaved_generation);
        if unsaved_generation {
            self.fresh_chunks.push_back(pos);
        }
        let has_stored = chunk.entities.iter().any(|e| !e.is_unknown());
        for m in &mut chunk.moving_pistons {
            m.current_step = m.step;
        }
        self.pistons
            .restore_chunk(&chunk, &mut self.next_tick_order);
        self.furnaces.extend(
            chunk.block_entities().filter_map(|(pos, entity)| {
                matches!(entity, BlockEntity::Furnace(_)).then_some(pos)
            }),
        );
        self.brewing_stands
            .extend(chunk.block_entities().filter_map(|(pos, entity)| {
                matches!(entity, BlockEntity::BrewingStand(_)).then_some(pos)
            }));
        self.tickers.extend(
            chunk
                .block_entities()
                .filter_map(|(pos, entity)| ticks(entity).then_some(pos)),
        );
        for (at, entity) in chunk.block_entities() {
            if matches!(entity, BlockEntity::Hopper { .. }) {
                self.hoppers.insert(at, 0);
                self.hopper_order.insert(at, self.next_hopper_order);
                self.next_hopper_order += 1;
            }
        }
        // The chunk's own content replaces what the index remembered of it.
        self.portal_blocks.remove(&pos);
        let mut random_tick_counts = vec![0; chunk.sections.len()];
        for (section, data) in chunk.sections.iter().enumerate() {
            if data
                .blocks
                .palette()
                .iter()
                .copied()
                .any(super::daylight::is_detector)
            {
                let positions = self.daylight_detectors.entry(pos).or_default();
                for (n, _) in data
                    .blocks
                    .iter()
                    .enumerate()
                    .filter(|(_, state)| super::daylight::is_detector(**state))
                {
                    positions.insert(BlockPos::new(
                        pos.x * 16 + (n % 16) as i32,
                        chunk.min_y() + (section * 16 + n / 256) as i32,
                        pos.z * 16 + (n / 16 % 16) as i32,
                    ));
                }
            }
            if data
                .blocks
                .palette()
                .iter()
                .copied()
                .any(super::sculk::is_listener_block)
            {
                let positions = self.sculk_blocks.entry(pos).or_default();
                for (n, _) in data
                    .blocks
                    .iter()
                    .enumerate()
                    .filter(|(_, state)| super::sculk::is_listener_block(**state))
                {
                    positions.insert(BlockPos::new(
                        pos.x * 16 + (n % 16) as i32,
                        chunk.min_y() + (section * 16 + n / 256) as i32,
                        pos.z * 16 + (n / 16 % 16) as i32,
                    ));
                }
            }
            if data
                .blocks
                .palette()
                .iter()
                .copied()
                .any(super::portals::is_nether_portal)
            {
                let positions = self.portal_blocks.entry(pos).or_default();
                for (n, _) in data
                    .blocks
                    .iter()
                    .enumerate()
                    .filter(|(_, state)| super::portals::is_nether_portal(**state))
                {
                    positions.insert(BlockPos::new(
                        pos.x * 16 + (n % 16) as i32,
                        chunk.min_y() + (section * 16 + n / 256) as i32,
                        pos.z * 16 + (n / 16 % 16) as i32,
                    ));
                }
            }
            if data.blocks.palette().iter().copied().any(randomly_ticks) {
                let count = data
                    .blocks
                    .iter()
                    .filter(|&&state| randomly_ticks(state))
                    .count();
                if count > 0 {
                    random_tick_counts[section] = count as u16;
                    self.random_tick_sections.insert((pos.x, pos.z, section));
                }
            }
        }
        entry.state = State::Loaded(Loaded {
            chunk: Arc::new(chunk),
            random_tick_counts,
            active_ticks: HashMap::new(),
            ticks_paused: true,
            version: 0,
            unsaved_generation,
            dirty: false,
            read_only,
            in_flight: None,
            retry_after: 0,
            live: false,
        });
        if viewed && has_stored {
            self.restore_queue.push_back(pos);
        }
        let changed = self
            .engine
            .stitch_chunk(&mut Lw(&mut self.entries), &DataProps, pos)
            .to_vec();
        self.light_dirty.extend(changed);
        self.circuit_loads.push_back(pos);
        self.resume_ticks(pos);
        true
    }

    fn saved(&mut self, pos: ChunkPos, version: u64, result: Result<(), StorageError>) {
        let Some(entry) = self.entries.get_mut(&pos) else {
            return;
        };
        let State::Loaded(l) = &mut entry.state else {
            return;
        };
        l.in_flight = None;
        match result {
            Ok(()) => {
                l.unsaved_generation = false;
                if l.version == version {
                    l.dirty = false;
                }
            }
            Err(error @ StorageError::Unsupported { .. }) => {
                // Never retried: the data on disk must stay as it is. The changes stay in
                // memory while the chunk is viewed and are lost when it is unloaded.
                tracing::warn!(x = pos.x, z = pos.z, %error,
                    "chunk cannot be saved; its changes are kept in memory only");
                l.read_only = true;
            }
            Err(error) => {
                tracing::error!(x = pos.x, z = pos.z, %error,
                    "cannot save chunk; keeping it cached and trying again later");
                l.retry_after = self.tick + SAVE_RETRY_TICKS;
            }
        }
        if entry.viewers == 0 {
            self.unviewed.insert(pos);
        }
    }

    /// Makes sure the chunk is loaded, blocking the tick thread for it (the request jumps the
    /// queue). Returns false if it could not be had in time. A chunk loaded only for this call
    /// stays until the end of the tick.
    pub(super) fn ensure(&mut self, pos: ChunkPos) -> bool {
        if self.is_loaded(pos) {
            self.resume_ticks(pos);
            return true;
        }
        if let Some(at) = self.ready_chunks.iter().position(|c| c.pos == pos) {
            let ready = self.ready_chunks.remove(at).unwrap();
            if let Some(entry) = self.entries.get_mut(&pos)
                && let State::Pending { req, keep } = &mut entry.state
                && *req == ready.req
            {
                *keep = true;
            }
            self.insert_loaded(ready.pos, ready.req, ready.chunk, ready.read_only);
            if self.is_loaded(pos) {
                return true;
            }
        }
        let req = self.request(pos, true);
        self.wait_for_column(pos, req)
    }

    pub(super) fn generated(&self, pos: ChunkPos) -> bool {
        self.is_loaded(pos) || self.io.read_existing(pos, WAIT_LIMIT).is_some()
    }

    pub(super) fn explicit_load(&mut self, pos: ChunkPos, generate: bool) -> bool {
        if generate || self.is_loaded(pos) {
            if !self.ensure(pos) {
                return false;
            }
        } else {
            let Some(chunk) = self.io.read_existing(pos, WAIT_LIMIT) else {
                return false;
            };
            let req = self.next_req;
            self.next_req += 1;
            self.outstanding += 1;
            self.io.prepare_existing(pos, req, chunk);
            if !self.wait_for_column(pos, req) {
                return false;
            }
        }
        // An explicit request to generate must survive a normal unload even without block edits.
        if let Some(l) = self.loaded_mut(pos) {
            if l.read_only && l.unsaved_generation {
                return false;
            }
            l.dirty |= l.unsaved_generation;
        }
        if self.explicit_loads.insert(pos) {
            self.acquire(pos);
        }
        true
    }

    /// Release the manual load only. Player, forced and plugin references remain independent.
    pub(super) fn request_unload(&mut self, pos: ChunkPos) -> bool {
        if self.explicit_loads.remove(&pos) {
            self.release(pos);
        }
        self.can_unload(pos)
    }

    pub(super) fn can_unload(&self, pos: ChunkPos) -> bool {
        self.is_loaded(pos) && self.entries.get(&pos).is_some_and(|entry| entry.viewers == 0)
    }

    fn wait_for_column(&mut self, pos: ChunkPos, req: u64) -> bool {
        match self.entries.get_mut(&pos) {
            Some(entry) => entry.state = State::Pending { req, keep: true },
            None => {
                self.entries.insert(
                    pos,
                    Entry {
                        viewers: 0,
                        state: State::Pending { req, keep: true },
                    },
                );
            }
        }
        self.wait_until(|c| c.is_loaded(pos))
    }

    // ---- blocks ----

    pub(super) fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        if !(self.y_range.0..self.y_range.1).contains(&pos.y) {
            return None;
        }
        let chunk = self.get(pos.chunk())?;
        Some(chunk.get_block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize))
    }

    fn loaded_mut(&mut self, pos: ChunkPos) -> Option<&mut Loaded> {
        match &mut self.entries.get_mut(&pos)?.state {
            State::Loaded(l) => Some(l),
            State::Pending { .. } => None,
        }
    }

    /// Mutable access to a cached chunk for a change that has to be stored. Clones the chunk
    /// when a frontend or a running write still holds the earlier snapshot, so snapshots never
    /// change under their holders.
    pub(super) fn edit(&mut self, pos: ChunkPos) -> Option<&mut Chunk> {
        let l = self.loaded_mut(pos)?;
        l.dirty = true;
        l.version += 1;
        Some(Arc::make_mut(&mut l.chunk))
    }

    pub(super) fn pistons_paused(&self, pos: ChunkPos) -> bool {
        !matches!(self.entries.get(&pos).map(|entry| &entry.state),Some(State::Loaded(l)) if !l.ticks_paused)
    }

    pub(super) fn cancel_piston(&mut self, pos: BlockPos) {
        if self.pistons.remove(pos)
            && let Some(chunk) = self.edit(pos.chunk())
        {
            chunk.moving_pistons.retain(|m| m.pos != pos);
        }
    }

    /// Sets a block through the light engine and keeps the chunk's block entities consistent
    /// with it: chest-like blocks carry inventories and comparators carry their output.
    /// A change of kind replaces the old entity with the new kind's empty state. Returns `None` when nothing
    /// changed (chunk not cached, outside the world's height, or already that state), else the
    /// container that was removed, if any. The chunks whose light changed are added to
    /// [`ChunkCache::light_dirty`].
    pub(super) fn set_block(
        &mut self,
        pos: BlockPos,
        state: BlockState,
    ) -> Option<Option<BlockEntity>> {
        let old = self.block_at(pos)?;
        if old == state {
            return None;
        }
        self.cancel_piston(pos);
        let chunk_pos = pos.chunk();
        let l = self.loaded_mut(chunk_pos)?;
        l.dirty = true;
        l.version += 1;
        let count_change = i32::from(randomly_ticks(state)) - i32::from(randomly_ticks(old));
        if count_change != 0 {
            let section = ((pos.y - l.chunk.min_y()) / 16) as usize;
            let count = &mut l.random_tick_counts[section];
            *count = (i32::from(*count) + count_change) as u16;
            if *count == 0 {
                self.random_tick_sections
                    .remove(&(chunk_pos.x, chunk_pos.z, section));
            } else if *count == 1 && count_change > 0 {
                self.random_tick_sections
                    .insert((chunk_pos.x, chunk_pos.z, section));
            }
        }
        let changed = self
            .engine
            .set_block(&mut Lw(&mut self.entries), &DataProps, pos, state)
            .to_vec();
        self.light_dirty.extend(changed);
        if super::daylight::is_detector(old)
            && !super::daylight::is_detector(state)
            && let Some(set) = self.daylight_detectors.get_mut(&chunk_pos)
        {
            set.remove(&pos);
            if set.is_empty() {
                self.daylight_detectors.remove(&chunk_pos);
            }
        } else if super::daylight::is_detector(state) {
            self.daylight_detectors
                .entry(chunk_pos)
                .or_default()
                .insert(pos);
        }
        let was_listener = super::sculk::is_listener_block(old);
        let is_listener = super::sculk::is_listener_block(state);
        if was_listener && !is_listener {
            if let Some(set) = self.sculk_blocks.get_mut(&chunk_pos) {
                set.remove(&pos);
                if set.is_empty() {
                    self.sculk_blocks.remove(&chunk_pos);
                }
            }
            self.sculk.nodes.remove(&pos);
            self.sculk.spreaders.remove(&pos);
        } else if is_listener {
            self.sculk_blocks.entry(chunk_pos).or_default().insert(pos);
        }
        if super::portals::is_nether_portal(old) && !super::portals::is_nether_portal(state) {
            if let Some(set) = self.portal_blocks.get_mut(&chunk_pos) {
                set.remove(&pos);
                if set.is_empty() {
                    self.portal_blocks.remove(&chunk_pos);
                }
            }
        } else if super::portals::is_nether_portal(state) {
            self.portal_blocks.entry(chunk_pos).or_default().insert(pos);
        }
        let kind = |state| {
            composter_data::blocks::block_entity_type(state).filter(|id| {
                *id == "minecraft:comparator"
                    || container_kind(state).is_some()
                    || data_entity(id).is_some()
            })
        };
        let new_kind = kind(state);
        let has = self
            .get(chunk_pos)
            .is_some_and(|c| c.block_entity(pos).is_some());
        let mut removed = None;
        if has
            && composter_data::blocks::block_id(old) != composter_data::blocks::block_id(state)
            && (new_kind.is_none() || kind(old) != new_kind)
        {
            removed = self.edit(chunk_pos)?.set_block_entity(pos, None);
            self.furnaces.remove(&pos);
            self.tickers.remove(&pos);
            self.brewing_stands.remove(&pos);
            self.hoppers.remove(&pos);
            self.hopper_order.remove(&pos);
        }
        if let Some(id) = new_kind
            && (removed.is_some() || !has)
        {
            let new = if id == "minecraft:comparator" {
                BlockEntity::Comparator { output: 0 }
            } else if let Some(entity) = data_entity_for(state, id) {
                entity
            } else {
                empty_container(id)
            };
            if id == "minecraft:hopper" {
                self.hoppers.insert(pos, self.tick);
                self.hopper_order.insert(pos, self.next_hopper_order);
                self.next_hopper_order += 1;
            }
            if ticks(&new) {
                self.tickers.insert(pos);
            }
            self.edit(chunk_pos)?.set_block_entity(pos, Some(new));
        }
        Some(removed)
    }

    /// Makes sure the container block at `pos` has a well-formed container (created empty if
    /// it is missing, resized to [`CONTAINER_SLOTS`] if the stored one has another size).
    /// False when `pos` is not a loaded container block.
    pub(super) fn ensure_container(&mut self, pos: BlockPos) -> bool {
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        let Some(id) = container_kind(state) else {
            return false;
        };
        let chunk_pos = pos.chunk();
        let well_formed = match self.get(chunk_pos).and_then(|c| c.block_entity(pos)) {
            Some(BlockEntity::Container { items, .. }) => items.len() == slots_of(id),
            Some(BlockEntity::Hopper { items, .. }) => items.len() == HOPPER_SLOTS,
            Some(BlockEntity::Crafter(crafter)) => crafter.items.len() == DISPENSER_SLOTS,
            Some(BlockEntity::Furnace(furnace)) => furnace.items.len() == 3,
            Some(BlockEntity::BrewingStand(stand)) => stand.items.len() == 5,
            Some(BlockEntity::Opaque) if id == super::shulker::BLOCK_ENTITY => return false,
            _ => false,
        };
        if well_formed {
            return true;
        }
        let Some(chunk) = self.edit(chunk_pos) else {
            return false;
        };
        match chunk.block_entity_mut(pos) {
            Some(BlockEntity::Container { items, .. }) => items.resize(slots_of(id), None),
            Some(BlockEntity::Hopper { items, .. }) => items.resize(HOPPER_SLOTS, None),
            Some(BlockEntity::Crafter(crafter)) => crafter.items.resize(DISPENSER_SLOTS, None),
            Some(BlockEntity::Furnace(furnace)) => furnace.items.resize(3, None),
            Some(BlockEntity::BrewingStand(stand)) => stand.items.resize(5, None),
            _ => {
                chunk.set_block_entity(pos, Some(empty_container(id)));
            }
        }
        true
    }

    /// The block entity at `pos`, if its chunk is loaded.
    pub(super) fn entity(&self, pos: BlockPos) -> Option<&BlockEntity> {
        self.get(pos.chunk())?.block_entity(pos)
    }

    /// Mutable access to the block entity at `pos`; the chunk becomes dirty.
    pub(super) fn entity_mut(&mut self, pos: BlockPos) -> Option<&mut BlockEntity> {
        self.get(pos.chunk())?.block_entity(pos)?;
        self.edit(pos.chunk())?.block_entity_mut(pos)
    }

    /// Makes sure the block at `pos`, if it is of a kind with its own data (sign, jukebox,
    /// campfire ...), has its block entity, creating an empty one for a block that was loaded
    /// without one. False when `pos` holds no such block.
    pub(super) fn ensure_data_entity(&mut self, pos: BlockPos) -> bool {
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        let Some(entity) = composter_data::blocks::block_entity_type(state)
            .and_then(|id| data_entity_for(state, id))
        else {
            return false;
        };
        if let Some(existing) = self.entity(pos) {
            return *existing != BlockEntity::Opaque;
        }
        if ticks(&entity) {
            self.tickers.insert(pos);
        }
        let Some(chunk) = self.edit(pos.chunk()) else {
            return false;
        };
        chunk.set_block_entity(pos, Some(entity));
        true
    }

    /// The container at `pos`, if its chunk is loaded and it has one.
    pub(super) fn container(&self, pos: BlockPos) -> Option<(&[Option<ItemStack>], Option<&str>)> {
        match self.get(pos.chunk())?.block_entity(pos)? {
            BlockEntity::Container {
                items, custom_name, ..
            } => Some((items.as_slice(), custom_name.as_deref())),
            BlockEntity::Furnace(furnace) => Some((&furnace.items, furnace.custom_name.as_deref())),
            BlockEntity::BrewingStand(stand) => Some((&stand.items, stand.custom_name.as_deref())),
            BlockEntity::Hopper {
                items, custom_name, ..
            } => Some((items.as_slice(), custom_name.as_deref())),
            BlockEntity::Crafter(crafter) => {
                Some((crafter.items.as_slice(), crafter.custom_name.as_deref()))
            }
            BlockEntity::ChiseledBookshelf(shelf) => Some((shelf.items.as_slice(), None)),
            BlockEntity::DecoratedPot(pot) => Some((std::slice::from_ref(&pot.item), None)),
            _ => None,
        }
    }

    /// Mutable access to the container at `pos` for a change that has to be stored (the chunk
    /// becomes dirty).
    pub(super) fn container_mut(
        &mut self,
        pos: BlockPos,
    ) -> Option<(&mut Vec<Option<ItemStack>>, &mut Option<String>)> {
        self.container(pos)?;
        match self.edit(pos.chunk())?.block_entity_mut(pos)? {
            BlockEntity::Container { items, custom_name, .. } => Some((items, custom_name)),
            BlockEntity::Furnace(furnace) => Some((&mut furnace.items, &mut furnace.custom_name)),
            BlockEntity::BrewingStand(stand) => Some((&mut stand.items, &mut stand.custom_name)),
            BlockEntity::Hopper {
                items, custom_name, ..
            } => Some((items, custom_name)),
            BlockEntity::Crafter(crafter) => Some((&mut crafter.items, &mut crafter.custom_name)),
            _ => None,
        }
    }

    // ---- entities ----

    /// Queues the chunk's stored entities for restoring when it is viewed and loaded and
    /// they are not already live.
    fn queue_restore(&mut self, pos: ChunkPos) {
        if let Some(entry) = self.entries.get(&pos)
            && entry.viewers > 0
            && let State::Loaded(l) = &entry.state
            && !l.live
            && l.chunk.entities.iter().any(|e| !e.is_unknown())
            && !self.restore_queue.contains(&pos)
        {
            self.restore_queue.push_back(pos);
        }
    }

    /// The next chunk whose stored entities should be made live, if it is still viewed.
    pub(super) fn pop_restore(&mut self) -> Option<ChunkPos> {
        while let Some(pos) = self.restore_queue.pop_front() {
            if let Some(entry) = self.entries.get(&pos)
                && entry.viewers > 0
                && matches!(&entry.state, State::Loaded(l) if !l.live)
            {
                return Some(pos);
            }
        }
        None
    }

    /// The stored entities the game can simulate. They count as live from now on; the stored
    /// copy stays as it is until the next snapshot or stash.
    pub(super) fn take_restorable(&mut self, pos: ChunkPos) -> Vec<composter_world::EntityRecord> {
        let Some(l) = self.loaded_mut(pos) else {
            return Vec::new();
        };
        l.live = true;
        l.chunk
            .entities
            .iter()
            .filter(|e| !e.is_unknown())
            .cloned()
            .collect()
    }

    /// Loaded chunks nobody views (their live entities are to be stashed).
    pub(super) fn unviewed_loaded(&self) -> Vec<ChunkPos> {
        self.unviewed
            .iter()
            .copied()
            .filter(|pos| {
                matches!(
                    self.entries.get(pos),
                    Some(Entry {
                        state: State::Loaded(_),
                        ..
                    })
                )
            })
            .collect()
    }

    pub(super) fn is_live(&self, pos: ChunkPos) -> bool {
        matches!(self.entries.get(&pos), Some(Entry { state: State::Loaded(l), .. }) if l.live)
    }

    /// Loaded chunks whose entities may be live.
    pub(super) fn live_entity_chunks(&self) -> Vec<ChunkPos> {
        self.entries
            .iter()
            .filter_map(|(pos, e)| matches!(&e.state, State::Loaded(l) if l.live).then_some(*pos))
            .collect()
    }

    /// Makes `records` (the current live entities of the chunk) the chunk's stored entities,
    /// next to the ones the game cannot simulate. `live`: they keep running in the game
    /// (a save snapshot); otherwise they were taken out (a stash). A change marks the chunk
    /// dirty. Does nothing for a chunk that is not loaded.
    pub(super) fn store_entities(
        &mut self,
        pos: ChunkPos,
        records: Vec<composter_world::EntityRecord>,
        live: bool,
    ) {
        let Some(l) = self.loaded_mut(pos) else {
            return;
        };
        let mut all: Vec<composter_world::EntityRecord> = l
            .chunk
            .entities
            .iter()
            .filter(|e| e.is_unknown())
            .cloned()
            .collect();
        all.extend(records);
        l.live = live && all.iter().any(|e| !e.is_unknown());
        if l.chunk.entities != all {
            Arc::make_mut(&mut l.chunk).entities = all;
            l.version += 1;
            l.dirty = true;
        }
    }

    // ---- storage ----

    fn issue_save(&mut self, pos: ChunkPos) -> bool {
        let Some(l) = self.loaded_mut(pos) else {
            return false;
        };
        if !l.dirty || l.read_only || l.in_flight.is_some() {
            return false;
        }
        l.in_flight = Some(l.version);
        let (chunk, version) = (Arc::clone(&l.chunk), l.version);
        self.outstanding += 1;
        self.io.save_chunk(chunk, version);
        true
    }

    /// Starts a write of every changed chunk (and a flush after them). Does not wait.
    pub(super) fn save_dirty(&mut self) {
        let mut positions: Vec<ChunkPos> = self
            .entries
            .iter()
            .filter(|(_, e)| matches!(&e.state, State::Loaded(l) if (l.dirty || !l.active_ticks.is_empty()) && !l.read_only))
            .map(|(p, _)| *p)
            .collect();
        positions.sort_unstable_by_key(|p| (p.x, p.z));
        for pos in positions {
            self.snapshot_ticks(pos, false);
            self.issue_save(pos);
        }
        self.outstanding += 1;
        let tickets = std::mem::take(&mut self.tickets_dirty).then(|| {
            self.forced.iter().map(|&(x, z)| ChunkPos { x, z }).collect()
        });
        self.io.flush(tickets);
    }

    /// Writes every changed chunk and flushes the storage, waiting until it is done. Chunks
    /// that fail are tried again for a few rounds; what still fails is reported and stays
    /// dirty. A chunk the storage cannot write at all is not retried.
    pub(super) fn save_all_blocking(&mut self) {
        for round in 0..SAVE_ROUNDS {
            self.save_dirty();
            if !self.wait_idle() {
                break;
            }
            let remaining = self.dirty_count() + usize::from(self.tickets_dirty);
            self.unsaved_after_save_all = remaining;
            if remaining == 0 {
                break;
            }
            tracing::warn!(remaining, round, "some chunks could not be written yet");
        }
        if self.unsaved_after_save_all > 0 {
            tracing::error!(
                count = self.unsaved_after_save_all,
                "chunks could not be saved"
            );
        }
    }

    fn dirty_count(&self) -> usize {
        self.entries
            .values()
            .filter(|e| matches!(&e.state, State::Loaded(l) if l.dirty && !l.read_only))
            .count()
    }

    /// Evicts chunks nobody views once they are clean; starts the write of changed ones.
    /// Returns the evicted positions.
    pub(super) fn sweep(&mut self, events: bool) -> Vec<ChunkPos> {
        let mut candidates: Vec<ChunkPos> = self.unviewed.iter().copied()
            .filter(|p| !events || self.unload_save.contains_key(p))
            .collect();
        candidates.sort_unstable_by_key(|p| (p.x, p.z));
        self.evict_candidates(candidates)
    }

    /// Wait only for the selected column's writes, never evict other unviewed columns here.
    pub(super) fn unload_now(&mut self, pos: ChunkPos, save: bool) -> bool {
        let idle = |cache: &Self| {
            matches!(cache.entries.get(&pos).map(|e| &e.state), Some(State::Loaded(l)) if l.in_flight.is_none())
        };
        self.snapshot_ticks(pos, true);
        if !self.wait_until(idle) {
            return false;
        }
        if save {
            if let Some(l) = self.loaded_mut(pos) {
                l.dirty |= l.unsaved_generation;
            }
            if self.issue_save(pos) && !self.wait_until(idle) {
                return false;
            }
            if self.loaded_mut(pos).is_none_or(|l| l.dirty) {
                return false;
            }
        } else if let Some(l) = self.loaded_mut(pos) {
            l.dirty = false;
        }
        !self.evict_candidates([pos]).is_empty()
    }

    fn evict_candidates(&mut self, candidates: impl IntoIterator<Item = ChunkPos>) -> Vec<ChunkPos> {
        let mut evicted = Vec::new();
        let mut removed = Vec::new();
        for pos in candidates {
            let Some(entry) = self.entries.get(&pos) else {
                self.unviewed.remove(&pos);
                continue;
            };
            let State::Loaded(_) = &entry.state else {
                self.unviewed.remove(&pos);
                continue;
            };
            if entry.viewers > 0 {
                self.unviewed.remove(&pos);
                continue;
            }
            self.snapshot_ticks(pos, true);
            let now = self.tick;
            let discard = self.unload_save.get(&pos) == Some(&false);
            let l = self.loaded_mut(pos).expect("loaded candidate");
            if l.in_flight.is_some() {
                continue; // The answer will put it back into the candidates.
            }
            if discard {
                l.dirty = false;
            }
            if l.dirty && !l.read_only {
                if now >= l.retry_after {
                    self.issue_save(pos);
                }
                continue;
            }
            if l.dirty {
                tracing::warn!(
                    x = pos.x,
                    z = pos.z,
                    "unloading a chunk that cannot be saved; its changes are lost"
                );
            }
            if let Some(entry) = self.entries.remove(&pos)
                && let State::Loaded(loaded) = entry.state
            {
                for (at, _) in loaded.chunk.block_entities() {
                    self.furnaces.remove(&at);
                    self.tickers.remove(&at);
                    self.brewing_stands.remove(&at);
                    self.hoppers.remove(&at);
                    self.hopper_order.remove(&at);
                }
                self.light_dirty.remove(&pos);
                removed.push(loaded.chunk);
            }
            let clear_sections = removed
                .last()
                .map_or((self.y_range.1 - self.y_range.0) as usize / 16, |c| {
                    c.sections.len().max((self.y_range.1 - self.y_range.0) as usize / 16)
                });
            for section in 0..clear_sections {
                self.random_tick_sections.remove(&(pos.x, pos.z, section));
            }
            self.daylight_detectors.remove(&pos);
            self.sculk_blocks.remove(&pos);
            self.sculk.unload(pos);
            // `portal_blocks` stays: it is the portal point-of-interest index, which outlives
            // the chunk (an unloaded chunk cannot change, so the entry stays right).
            self.unviewed.remove(&pos);
            self.pending_loads.remove(&pos);
            self.unload_save.remove(&pos);
            evicted.push(pos);
        }
        // Remove the whole batch before withdrawing border light. Neighbours
        // leaving together must not re-light each other or acquire dirty flags.
        for chunk in removed {
            let changed = self
                .engine
                .unstitch_chunk(&mut Lw(&mut self.entries), &DataProps, &chunk);
            self.light_dirty.extend(changed);
        }
        if !evicted.is_empty() {
            self.pistons.unload(&evicted);
        }
        evicted
    }
}

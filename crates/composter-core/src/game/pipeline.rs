//! The threads behind the tick thread.
//!
//! * One **I/O thread** owns the [`ChunkStorage`] and the [`StateStorage`]. Everything it
//!   does is a job from a queue with three lanes: state jobs (players, world data, operators)
//!   first, then chunk loads the tick thread is waiting for, then everything else in order.
//! * A small **worker pool** generates chunks that storage does not have and lights every
//!   chunk (generated or loaded) with [`LightEngine::light_chunk`]. Workers are the only
//!   threads that call the generator.
//!
//! Results travel back to the tick thread through one channel ([`Done`]); only the tick thread
//! reads it, so a chunk is never inserted anywhere but on the tick thread.
//!
//! A panic inside a storage call is caught on the I/O thread and reported as an I/O error, and
//! a panic inside the generator on a worker yields an empty, never-saved chunk, so neither can
//! leave the tick thread waiting forever.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use composter_world::persist::{BorderData, OpEntry, PlayerData, StateStorage, WorldData};
use composter_world::{
    BlockState, Chunk, ChunkGenerator, ChunkPos, ChunkStorage, Dimension, GameMode, LightEngine, LightProps,
    StorageError,
};
use uuid::Uuid;

/// Light properties from the block data tables.
pub(crate) struct DataProps;

impl LightProps for DataProps {
    fn emission(&self, state: BlockState) -> u8 {
        composter_data::blocks::light_emission(state)
    }

    fn opacity(&self, state: BlockState) -> u8 {
        composter_data::blocks::light_opacity(state)
    }
}

/// A queue with a fixed number of priority lanes; a lower lane is always served first.
struct Lanes<T, const N: usize> {
    inner: Mutex<LanesInner<T, N>>,
    ready: Condvar,
}

struct LanesInner<T, const N: usize> {
    lanes: [VecDeque<T>; N],
    closed: bool,
}

impl<T, const N: usize> Lanes<T, N> {
    fn new() -> Self {
        Self {
            inner: Mutex::new(LanesInner {
                lanes: std::array::from_fn(|_| VecDeque::new()),
                closed: false,
            }),
            ready: Condvar::new(),
        }
    }

    fn push(&self, lane: usize, item: T) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.lanes[lane].push_back(item);
        drop(inner);
        self.ready.notify_one();
    }

    /// Blocks for the next job. `None` once the queue is closed: workers stop at once
    /// (`drain == false`), the I/O thread first finishes what is queued (`drain == true`).
    fn pop(&self, drain: bool) -> Option<T> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if !inner.closed || drain {
                for lane in &mut inner.lanes {
                    if let Some(job) = lane.pop_front() {
                        return Some(job);
                    }
                }
            }
            if inner.closed {
                return None;
            }
            inner = self.ready.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn close(&self) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.ready.notify_all();
    }
}

#[allow(clippy::large_enum_variant)]
enum IoJob {
    ReadExisting(ChunkPos, Sender<Option<Chunk>>),
    LoadChunk {
        pos: ChunkPos,
        req: u64,
        priority: bool,
    },
    SaveChunk {
        chunk: Arc<Chunk>,
        version: u64,
    },
    Flush(Option<Vec<ChunkPos>>),
    LoadPlayer {
        uuid: Uuid,
        token: u64,
    },
    SavePlayer {
        uuid: Uuid,
        data: PlayerData,
    },
    LoadWorld,
    SaveWorld(WorldData, GameMode),
    LoadOps,
    SaveOps(Vec<OpEntry>),
    LoadBorders,
    SaveBorder(composter_world::Dimension, composter_world::persist::BorderData),
    LoadAccess(composter_world::persist::AccessList),
    SaveAccess(
        composter_world::persist::AccessList,
        Vec<composter_world::persist::AccessEntry>,
    ),
}

struct Work {
    pos: ChunkPos,
    req: u64,
    /// The chunk the storage had, if any.
    loaded: Option<Chunk>,
    /// The storage failed to read the chunk: the result must never be written back.
    read_only: bool,
    priority: bool,
}

/// Sidecar progress may exist without a player NBT record. It must not turn
/// a first spawn into a returning player with invented inventory or position.
#[derive(Default)]
pub(crate) struct PlayerLoad {
    pub data: Option<PlayerData>,
    pub advancements: composter_world::persist::AdvancementRecords,
    pub stats: composter_world::persist::Statistics,
}

/// A result for the tick thread.
#[allow(clippy::large_enum_variant)] // short-lived, moved once through a channel
pub(crate) enum Done {
    Chunk {
        pos: ChunkPos,
        req: u64,
        chunk: Chunk,
        read_only: bool,
        priority: bool,
    },
    Saved {
        pos: ChunkPos,
        version: u64,
        result: Result<(), StorageError>,
    },
    Flushed {
        wrote_tickets: bool,
        result: Result<(), StorageError>,
    },
    Player {
        uuid: Uuid,
        token: u64,
        result: Result<PlayerLoad, StorageError>,
    },
    World(Result<Option<WorldData>, StorageError>),
    Ops(Result<Vec<OpEntry>, StorageError>),
    /// The stored world border of every dimension.
    Borders(Vec<(Dimension, Result<Option<BorderData>, StorageError>)>),
    Access(
        composter_world::persist::AccessList,
        Result<Vec<composter_world::persist::AccessEntry>, StorageError>,
    ),
}

pub(crate) struct Pipeline {
    io: Arc<Lanes<IoJob, 3>>,
    work: Arc<Lanes<Work, 2>>,
    results: Receiver<Done>,
    threads: Vec<JoinHandle<()>>,
}

fn panic_error(what: &str, payload: &(dyn std::any::Any + Send)) -> StorageError {
    let text = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(no message)");
    StorageError::io(
        format!("{what} panicked"),
        std::io::Error::other(text.to_string()),
    )
}

fn guarded<T>(
    what: &str,
    call: impl FnOnce() -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    match catch_unwind(AssertUnwindSafe(call)) {
        Ok(result) => result,
        Err(payload) => {
            let error = panic_error(what, payload.as_ref());
            tracing::error!(%error, "storage call panicked");
            Err(error)
        }
    }
}

impl Pipeline {
    pub fn new(
        generator: Arc<dyn ChunkGenerator>,
        storage: Box<dyn ChunkStorage>,
        state: Box<dyn StateStorage>,
        workers: usize,
    ) -> Self {
        let io = Arc::new(Lanes::new());
        let work = Arc::new(Lanes::new());
        let (done_tx, results) = mpsc::channel();
        let mut threads = Vec::new();
        {
            let (io, work, done) = (Arc::clone(&io), Arc::clone(&work), done_tx.clone());
            threads.push(
                thread::Builder::new()
                    .name("composter-io".to_string())
                    .spawn(move || io_loop(&io, &work, storage, state, &done))
                    .expect("failed to spawn the I/O thread"),
            );
        }
        for n in 0..workers.max(1) {
            let (work, generator, done) =
                (Arc::clone(&work), Arc::clone(&generator), done_tx.clone());
            threads.push(
                thread::Builder::new()
                    .name(format!("composter-worker-{n}"))
                    .spawn(move || worker_loop(&work, generator.as_ref(), &done))
                    .expect("failed to spawn a worker thread"),
            );
        }
        Self {
            io,
            work,
            results,
            threads,
        }
    }

    /// Read through the storage owner without falling back to generation on a miss or error.
    pub fn read_existing(&self, pos: ChunkPos, timeout: Duration) -> Option<Chunk> {
        let (tx, rx) = mpsc::channel();
        self.io.push(1, IoJob::ReadExisting(pos, tx));
        rx.recv_timeout(timeout).ok().flatten()
    }

    pub fn prepare_existing(&self, pos: ChunkPos, req: u64, chunk: Chunk) {
        self.work.push(
            0,
            Work {
                pos,
                req,
                loaded: Some(chunk),
                read_only: false,
                priority: true,
            },
        );
    }

    pub fn load_chunk(&self, pos: ChunkPos, req: u64, priority: bool) {
        self.io.push(
            if priority { 1 } else { 2 },
            IoJob::LoadChunk { pos, req, priority },
        );
    }

    pub fn save_chunk(&self, chunk: Arc<Chunk>, version: u64) {
        self.io.push(2, IoJob::SaveChunk { chunk, version });
    }

    pub fn flush(&self, tickets: Option<Vec<ChunkPos>>) {
        self.io.push(2, IoJob::Flush(tickets));
    }

    pub fn load_player(&self, uuid: Uuid, token: u64) {
        self.io.push(0, IoJob::LoadPlayer { uuid, token });
    }

    pub fn save_player(&self, uuid: Uuid, data: PlayerData) {
        self.io.push(0, IoJob::SavePlayer { uuid, data });
    }

    pub fn load_world(&self) {
        self.io.push(0, IoJob::LoadWorld);
    }

    pub fn save_world(&self, data: WorldData, mode: GameMode) {
        self.io.push(0, IoJob::SaveWorld(data, mode));
    }

    pub fn load_ops(&self) {
        self.io.push(0, IoJob::LoadOps);
    }

    pub fn load_access(&self, list: composter_world::persist::AccessList) {
        self.io.push(0, IoJob::LoadAccess(list));
    }

    pub fn save_access(
        &self,
        list: composter_world::persist::AccessList,
        entries: Vec<composter_world::persist::AccessEntry>,
    ) {
        self.io.push(0, IoJob::SaveAccess(list, entries));
    }

    pub fn save_ops(&self, ops: Vec<OpEntry>) {
        self.io.push(0, IoJob::SaveOps(ops));
    }

    pub fn load_borders(&self) {
        self.io.push(0, IoJob::LoadBorders);
    }

    pub fn save_border(&self, dim: Dimension, data: BorderData) {
        self.io.push(0, IoJob::SaveBorder(dim, data));
    }

    pub fn try_recv(&self) -> Option<Done> {
        self.results.try_recv().ok()
    }

    /// Waits for the next result. `None` on timeout (or when every thread is gone).
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Done> {
        self.results.recv_timeout(timeout).ok()
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        // The I/O thread finishes the queued jobs (saves), the workers stop at once.
        self.io.close();
        self.work.close();
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

fn io_loop(
    io: &Lanes<IoJob, 3>,
    work: &Lanes<Work, 2>,
    mut storage: Box<dyn ChunkStorage>,
    mut state: Box<dyn StateStorage>,
    done: &Sender<Done>,
) {
    while let Some(job) = io.pop(true) {
        match job {
            IoJob::ReadExisting(pos, reply) => {
                let chunk = guarded("read existing chunk", || storage.load(pos)).unwrap_or_else(|error| {
                    tracing::error!(x = pos.x, z = pos.z, %error, "cannot read existing chunk");
                    None
                });
                let _ = reply.send(chunk);
            }
            IoJob::LoadChunk { pos, req, priority } => {
                let (loaded, read_only) = match guarded("chunk load", || storage.load(pos)) {
                    Ok(chunk) => (chunk, false),
                    Err(error) => {
                        tracing::error!(x = pos.x, z = pos.z, %error,
                            "cannot load chunk from storage; regenerating it without saving it");
                        (None, true)
                    }
                };
                work.push(
                    usize::from(!priority),
                    Work {
                        pos,
                        req,
                        loaded,
                        read_only,
                        priority,
                    },
                );
            }
            IoJob::SaveChunk { chunk, version } => {
                let result = guarded("chunk save", || storage.save(&chunk));
                let _ = done.send(Done::Saved {
                    pos: chunk.pos,
                    version,
                    result,
                });
            }
            IoJob::Flush(tickets) => {
                let wrote_tickets = tickets.is_some();
                let saved = match tickets {
                    Some(rows) => guarded("save forced chunks", || storage.save_forced_chunks(&rows)),
                    None => Ok(()),
                };
                let result = saved.and(guarded("storage flush", || storage.flush()));
                let _ = done.send(Done::Flushed { wrote_tickets, result });
            }
            IoJob::LoadPlayer { uuid, token } => {
                let result = guarded("player load", || {
                    let mut loaded = PlayerLoad {
                        data: state.load_player(uuid)?,
                        ..Default::default()
                    };
                    if loaded.data.is_none() {
                        loaded.advancements = state.standalone_advancements(uuid);
                        loaded.stats = state.standalone_statistics(uuid);
                    }
                    Ok(loaded)
                });
                let _ = done.send(Done::Player {
                    uuid,
                    token,
                    result,
                });
            }
            IoJob::SavePlayer { uuid, data } => {
                if let Err(error) = guarded("player save", || state.save_player(uuid, &data)) {
                    tracing::error!(%uuid, %error, "cannot save player data");
                }
            }
            IoJob::LoadWorld => {
                let _ = done.send(Done::World(guarded("world load", || state.load_world())));
            }
            IoJob::SaveWorld(data, mode) => {
                if let Err(error) = guarded("world save", || {
                    state.save_world_with_mode(&data, Some(mode))
                }) {
                    tracing::error!(%error, "cannot save world data");
                }
            }
            IoJob::LoadOps => {
                let _ = done.send(Done::Ops(guarded("operator load", || state.load_ops())));
            }
            IoJob::LoadAccess(list) => {
                let _ = done.send(Done::Access(
                    list,
                    guarded("access list load", || state.load_access(list)),
                ));
            }
            IoJob::SaveAccess(list, entries) => {
                if let Err(error) =
                    guarded("access list save", || state.save_access(list, &entries))
                {
                    tracing::error!(%error, "cannot save a ban or whitelist file");
                }
            }
            IoJob::SaveOps(ops) => {
                if let Err(error) = guarded("operator save", || state.save_ops(&ops)) {
                    tracing::error!(%error, "cannot save the operator list");
                }
            }
            IoJob::LoadBorders => {
                let all = Dimension::ALL
                    .into_iter()
                    .map(|dim| (dim, guarded("border load", || state.load_border(dim))))
                    .collect();
                let _ = done.send(Done::Borders(all));
            }
            IoJob::SaveBorder(dim, data) => {
                if let Err(error) = guarded("border save", || state.save_border(dim, &data)) {
                    tracing::error!(%error, "cannot save the world border");
                }
            }
        }
    }
}

fn worker_loop(work: &Lanes<Work, 2>, generator: &dyn ChunkGenerator, done: &Sender<Done>) {
    let mut engine = LightEngine::new();
    while let Some(job) = work.pop(false) {
        let Work {
            pos,
            req,
            loaded,
            read_only,
            priority,
        } = job;
        let built = catch_unwind(AssertUnwindSafe(|| {
            let generated = loaded.is_none();
            let mut chunk = loaded.unwrap_or_else(|| generator.generate(pos));
            chunk.fresh = generated;
            // A fresh jigsaw retains the room reserved for its children. Only
            // deserializing a start reconstructs the actual template bounds.
            if !generated && let Some(tag) = chunk.structures.as_mut() {
                composter_worldgen::vanilla::structure::jigsaw::restore_loaded_bounds(tag);
            }
            // Entities the generator spawned (structure guardians, witches, ...) are stored
            // entities of the new chunk: the game restores them and the entity file keeps them.
            for raw in std::mem::take(&mut chunk.generated_entities) {
                chunk.entities.push(composter_anvil::entity_from_nbt(&raw));
            }
            // Always relight: older saves carry only per-column light.
            engine.light_chunk(&mut chunk, &DataProps);
            chunk
        }));
        let (chunk, read_only) = match built {
            Ok(chunk) => (chunk, read_only),
            Err(_) => {
                tracing::error!(
                    x = pos.x,
                    z = pos.z,
                    "chunk generation panicked; using an empty chunk that is never saved"
                );
                engine = LightEngine::new();
                (Chunk::new(pos, "minecraft:plains"), true)
            }
        };
        let _ = done.send(Done::Chunk {
            pos,
            req,
            chunk,
            read_only,
            priority,
        });
    }
}

//! Chunk durability: failed, unsupported and unreadable chunks, ordering, shutdown.

use std::time::{Duration, Instant};

use super::*;

/// A spot next to the spawn that no player overlaps (chunk 0, 0).
const GROUND: BlockPos = BlockPos::new(3, -61, 0);
const ABOVE_GROUND: BlockPos = BlockPos::new(3, -60, 0);
const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };
/// `chunks::SAVE_RETRY_TICKS` (private there).
const SAVE_RETRY_TICKS: u64 = 100;

fn stone_state() -> BlockState {
    composter_data::items::block_state(item_id("minecraft:stone")).unwrap()
}

fn creative_config(autosave_ticks: u32) -> CoreConfig {
    CoreConfig {
        default_game_mode: GameMode::Creative,
        autosave_ticks,
        ..config(4, 4)
    }
}

fn build(storage: impl ChunkStorage + 'static, autosave_ticks: u32) -> Game {
    game_with(
        creative_config(autosave_ticks),
        Arc::new(FlatGenerator),
        Box::new(storage),
        Box::new(NullStateStorage),
    )
}

fn build_with_state(storage: impl ChunkStorage + 'static, state: MemState) -> Game {
    game_with(
        creative_config(0),
        Arc::new(FlatGenerator),
        Box::new(storage),
        Box::new(state),
    )
}

fn place(c: &Client, pos: BlockPos, face: Face) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos,
        face,
        cursor: [0.5, 1.0, 0.5],
    });
}

fn loads_of(storage: &MemStorage, x: i32, z: i32) -> usize {
    let inner = storage.inner.lock().unwrap();
    inner.loads.iter().filter(|l| **l == (x, z)).count()
}

fn flushes(storage: &MemStorage) -> usize {
    storage.inner.lock().unwrap().flushes
}

fn saves(storage: &MemStorage) -> Vec<(i32, i32)> {
    storage.inner.lock().unwrap().saves.clone()
}

/// The chunk snapshots a client received for `pos`, in order.
fn chunk_snapshots(updates: &[ViewUpdate], pos: ChunkPos) -> Vec<Arc<Chunk>> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::ChunkLoad(c) if c.pos == pos => Some(Arc::clone(c)),
            _ => None,
        })
        .collect()
}

fn local(chunk: &Chunk, pos: BlockPos) -> BlockState {
    chunk.get_block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
}

/// Opens the gate from another thread after a short delay; the returned flag is set right
/// before the gate opens.
fn open_later(gate: &Gate, delay: Duration) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let gate = gate.clone();
    let opened = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&opened);
    let handle = std::thread::spawn(move || {
        std::thread::sleep(delay);
        flag.store(true, Ordering::SeqCst);
        gate.open();
    });
    (opened, handle)
}

/// Opens the gate when dropped, so a failing test does not leave the I/O thread blocked (the
/// game's drop waits for the I/O thread). Bind it after the game: it is dropped first.
struct OpenOnDrop(Gate);

impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

fn close(gate: &Gate) -> OpenOnDrop {
    gate.close();
    OpenOnDrop(gate.clone())
}

/// Wraps a [`MemStorage`]: counts every save attempt (successful or not) and can make the
/// next saves panic without poisoning the inner storage's lock.
#[derive(Clone, Default)]
struct Counted {
    mem: MemStorage,
    attempts: Arc<Mutex<Vec<(i32, i32)>>>,
    /// The next this-many saves panic.
    panics: Arc<Mutex<u32>>,
    /// Every save panics.
    always_panic: Arc<AtomicBool>,
}

impl Counted {
    fn attempts_of(&self, x: i32, z: i32) -> usize {
        self.attempts
            .lock()
            .unwrap()
            .iter()
            .filter(|a| **a == (x, z))
            .count()
    }
}

impl ChunkStorage for Counted {
    fn load(&mut self, pos: ChunkPos) -> Result<Option<Chunk>, StorageError> {
        self.mem.load(pos)
    }

    fn save(&mut self, chunk: &Chunk) -> Result<(), StorageError> {
        self.attempts
            .lock()
            .unwrap()
            .push((chunk.pos.x, chunk.pos.z));
        if self.always_panic.load(Ordering::SeqCst) {
            panic!("injected storage panic");
        }
        let panic_now = {
            let mut left = self.panics.lock().unwrap();
            let now = *left > 0;
            *left = left.saturating_sub(1);
            now
        };
        if panic_now {
            panic!("injected storage panic");
        }
        self.mem.save(chunk)
    }

    fn flush(&mut self) -> Result<(), StorageError> {
        self.mem.flush()
    }
}

// ---- ported: persistence through storage ----

#[test]
fn changes_survive_leaving_and_rejoining_through_storage() {
    let storage = MemStorage::default();
    let mut g = build(storage.clone(), 0);
    let mut a = loaded(&mut g, "alice", 2);
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 1),
    );
    place(&a, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(
        block_changes(&a.drain()),
        vec![(ABOVE_GROUND, stone_state())]
    );
    assert_eq!(storage.save_count(), 0, "saved only when the chunk is left");
    a.send(ClientAction::Disconnected);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.chunks.len(), 0, "everything evicted once written");
    assert_eq!(
        saves(&storage),
        vec![(0, 0)],
        "only the changed chunk is written"
    );
    assert_eq!(storage.block(ABOVE_GROUND), Some(stone_state()));

    let mut b = loaded(&mut g, "bob", 2);
    assert_eq!(g.block_at(ABOVE_GROUND), Some(stone_state()));
    assert_eq!(loads_of(&storage, 0, 0), 2, "read back from storage");
    drop(b.drain());
}

#[test]
fn a_restarted_game_loads_the_saved_world() {
    let storage = MemStorage::default();
    {
        let mut g = build(storage.clone(), 0);
        let a = loaded(&mut g, "alice", 2);
        give(
            &mut g,
            &a,
            Slot::Inventory(0),
            some_stack("minecraft:stone", 1),
        );
        place(&a, GROUND, Face::Up);
        step(&mut g);
        g.shutdown("bye");
    }
    assert_eq!(storage.block(ABOVE_GROUND), Some(stone_state()));
    assert!(flushes(&storage) >= 1);

    let mut g = build(storage, 0);
    let mut c = join(&mut g, "carol", 2);
    c.send(ClientAction::Loaded);
    settle(&mut g);
    let loads = chunk_snapshots(&c.drain(), ORIGIN);
    assert_eq!(loads.len(), 1);
    assert_eq!(local(&loads[0], ABOVE_GROUND), stone_state());
    // Neighbouring chunks were never saved and are generated.
    assert_eq!(
        g.block_at(BlockPos::new(-20, -61, 0)),
        Some(BlockState::GRASS_BLOCK)
    );
}

#[test]
fn unreadable_chunks_are_regenerated_but_never_saved_over() {
    let storage = MemStorage::default();
    // What is on disk: a recognisable chunk the storage cannot read.
    let mut stored = FlatGenerator.generate(ORIGIN);
    stored.set_block(3, -61, 0, BlockState::BEDROCK);
    {
        let mut inner = storage.inner.lock().unwrap();
        inner.chunks.insert((0, 0), stored);
        inner.fail_load.insert((0, 0));
    }
    let mut g = build(storage.clone(), 3);
    let mut a = loaded(&mut g, "alice", 2);
    assert_eq!(
        g.block_at(GROUND),
        Some(BlockState::GRASS_BLOCK),
        "regenerated"
    );
    assert!(g.chunks.is_read_only(ORIGIN));
    // The player edits the regenerated chunk and a neighbour.
    assert!(g.set_block(GROUND, BlockState::AIR));
    assert!(g.set_block(BlockPos::new(-3, -61, 0), BlockState::AIR));
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(g.chunks.wait_idle());
    assert_eq!(saves(&storage), vec![(-1, 0)], "autosave skips it");
    // The edit is still visible to the player.
    assert_eq!(g.block_at(GROUND), Some(BlockState::AIR));
    CoreApi::save_all(&mut g);
    assert_eq!(saves(&storage), vec![(-1, 0)], "save_all skips it");

    a.send(ClientAction::Disconnected);
    step(&mut g);
    step(&mut g);
    assert!(
        !g.chunks.is_loaded(ORIGIN),
        "dropped on eviction, not pinned"
    );
    // Rejoining reads (and fails) again and regenerates.
    let _b = loaded(&mut g, "bob", 2);
    assert_eq!(loads_of(&storage, 0, 0), 2);
    assert_eq!(g.block_at(GROUND), Some(BlockState::GRASS_BLOCK));
    assert!(g.set_block(GROUND, BlockState::AIR));
    g.shutdown("bye");
    drop(a.drain());

    assert!(
        saves(&storage).iter().all(|p| *p != (0, 0)),
        "never written back"
    );
    assert_eq!(
        storage.block(GROUND),
        Some(BlockState::BEDROCK),
        "the unreadable data is untouched"
    );
    assert_eq!(
        storage.block(BlockPos::new(-3, -61, 0)),
        Some(BlockState::AIR)
    );
}

#[test]
fn autosave_writes_changed_chunks_while_players_are_online() {
    let storage = MemStorage::default();
    let mut g = build(storage.clone(), 0);
    let _a = loaded(&mut g, "alice", 2);
    g.config.autosave_ticks = 5;
    assert!(g.set_block(GROUND, BlockState::AIR));
    let before = flushes(&storage);
    let mut ran = 0;
    loop {
        step(&mut g);
        assert!(g.chunks.wait_idle());
        ran += 1;
        if g.ticks.is_multiple_of(5) {
            assert_eq!(storage.save_count(), 1, "the autosave wrote the chunk");
            break;
        }
        assert_eq!(storage.save_count(), 0, "nothing before the autosave");
        assert!(ran <= 5);
    }
    assert_eq!(storage.block(GROUND), Some(BlockState::AIR));
    assert!(flushes(&storage) > before);
    assert!(!g.chunks.is_dirty(ORIGIN));
    // Not dirty any more: the next period writes nothing.
    for _ in 0..6 {
        step(&mut g);
    }
    assert!(g.chunks.wait_idle());
    assert_eq!(storage.save_count(), 1);
}

#[test]
fn shutdown_saves_chunks_that_are_still_in_use() {
    let storage = MemStorage::default();
    let mut g = build(storage.clone(), 0);
    let _a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    assert_eq!(storage.save_count(), 0);
    g.shutdown("bye");
    assert_eq!(storage.block(GROUND), Some(BlockState::AIR));
    assert!(flushes(&storage) >= 1);
}

#[test]
fn a_failed_save_keeps_the_chunk_until_a_later_save_works() {
    let storage = MemStorage::default();
    storage.inner.lock().unwrap().fail_saves = 1;
    let mut g = build(storage.clone(), 0);
    let a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    a.send(ClientAction::Disconnected);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.chunks.len(), 1, "the unsaved change is not thrown away");
    assert!(g.chunks.is_dirty(ORIGIN));
    assert_eq!(storage.block(GROUND), None);
    // The sweep tries again later and the chunk goes once it is written.
    for _ in 0..120 {
        step(&mut g);
    }
    assert_eq!(storage.block(GROUND), Some(BlockState::AIR));
    assert_eq!(g.chunks.len(), 0);
}

// ---- unreadable chunks ----

#[test]
fn an_unreadable_chunk_is_never_written_by_eviction_save_all_or_shutdown_but_its_neighbours_are() {
    let storage = MemStorage::default();
    let mut stored = FlatGenerator.generate(ORIGIN);
    stored.set_block(3, -61, 0, BlockState::BEDROCK);
    {
        let mut inner = storage.inner.lock().unwrap();
        inner.chunks.insert((0, 0), stored);
        inner.fail_load.insert((0, 0));
    }
    let mut g = build(storage.clone(), 0);
    let mut a = loaded(&mut g, "alice", 2);
    // Edits in the unreadable chunk and in each of its four neighbours.
    let edits = [
        GROUND,
        BlockPos::new(17, -61, 0),
        BlockPos::new(-3, -61, 0),
        BlockPos::new(3, -61, 17),
        BlockPos::new(3, -61, -3),
    ];
    for pos in edits {
        assert!(g.set_block(pos, BlockState::AIR));
    }
    CoreApi::save_all(&mut g);
    let mut written = saves(&storage);
    written.sort_unstable();
    assert_eq!(written, vec![(-1, 0), (0, -1), (0, 1), (1, 0)]);
    assert!(g.chunks.is_dirty(ORIGIN), "the change stays in memory");
    // More edits, then everybody leaves: the unreadable chunk is dropped, not written.
    assert!(g.set_block(GROUND, stone_state()));
    a.send(ClientAction::Disconnected);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.chunks.len(), 0);
    g.shutdown("bye");
    drop(a.drain());
    assert_eq!(saves(&storage).len(), 4);
    assert_eq!(storage.block(GROUND), Some(BlockState::BEDROCK));
}

// ---- transient save failures ----

#[test]
fn a_transient_save_failure_is_retried_by_the_sweep_only_after_the_retry_delay() {
    let storage = Counted::default();
    storage.mem.inner.lock().unwrap().fail_saves = 1;
    let mut g = build(storage.clone(), 0);
    let a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    a.send(ClientAction::Disconnected);
    step(&mut g); // released; the sweep starts the write
    assert!(g.chunks.wait_idle()); // the failure is applied
    assert_eq!(storage.attempts_of(0, 0), 1);
    let failed_at = g.ticks - 1;
    assert_eq!(g.chunks.len(), 1, "kept cached after its viewers left");
    let mut retried_at = None;
    for _ in 0..(SAVE_RETRY_TICKS + 10) {
        step(&mut g);
        assert!(g.chunks.wait_idle());
        if storage.attempts_of(0, 0) == 2 {
            retried_at = Some(g.ticks - 1);
            break;
        }
        assert!(g.chunks.is_loaded(ORIGIN));
    }
    let retried_at = retried_at.expect("retried");
    assert!(
        retried_at >= failed_at + SAVE_RETRY_TICKS,
        "not retried before the delay ({failed_at} -> {retried_at})"
    );
    assert!(
        retried_at <= failed_at + SAVE_RETRY_TICKS + 1,
        "but retried then"
    );
    step(&mut g);
    assert_eq!(storage.mem.block(GROUND), Some(BlockState::AIR));
    assert_eq!(g.chunks.len(), 0, "evicted once written");
    assert_eq!(storage.attempts_of(0, 0), 2);
}

#[test]
fn save_all_retries_a_failed_write_at_once() {
    let storage = Counted::default();
    storage.mem.inner.lock().unwrap().fail_saves = 1;
    let mut g = build(storage.clone(), 0);
    let _a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    CoreApi::save_all(&mut g);
    assert_eq!(storage.attempts_of(0, 0), 2, "failed once, retried at once");
    assert_eq!(storage.mem.block(GROUND), Some(BlockState::AIR));
    assert!(!g.chunks.is_dirty(ORIGIN));
    assert_eq!(g.chunks.unsaved_after_save_all, 0);
}

#[test]
fn save_all_keeps_a_chunk_that_keeps_failing_dirty_and_cached() {
    let storage = Counted::default();
    storage.mem.inner.lock().unwrap().fail_saves = 1000;
    let mut g = build(storage.clone(), 0);
    let a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    CoreApi::save_all(&mut g);
    assert!(g.chunks.is_dirty(ORIGIN));
    assert_eq!(g.chunks.unsaved_after_save_all, 1);
    assert!(storage.attempts_of(0, 0) >= 2);
    a.send(ClientAction::Disconnected);
    for _ in 0..5 {
        step(&mut g);
    }
    assert!(g.chunks.is_loaded(ORIGIN), "never evicted while unsaved");
    assert_eq!(g.block_at(GROUND), Some(BlockState::AIR));
}

#[test]
fn viewing_a_chunk_whose_save_failed_shows_the_unsaved_version_without_reading_storage() {
    let storage = MemStorage::default();
    storage.inner.lock().unwrap().fail_saves = 1;
    let mut g = build(storage.clone(), 0);
    let a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    a.send(ClientAction::Disconnected);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.chunks.len(), 1, "only the unsaved chunk is left");
    assert_eq!(loads_of(&storage, 0, 0), 1);

    let mut b = join(&mut g, "bob", 2);
    b.send(ClientAction::Loaded);
    settle(&mut g);
    let sent = chunk_snapshots(&b.drain(), ORIGIN);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        local(&sent[0], GROUND),
        BlockState::AIR,
        "the unsaved version"
    );
    assert_eq!(loads_of(&storage, 0, 0), 1, "storage not asked for it");
    assert_eq!(loads_of(&storage, 1, 0), 2, "the others are read again");
    assert_eq!(g.chunks.viewers(ORIGIN), Some(1));
    // It is written by the next save.
    CoreApi::save_all(&mut g);
    assert_eq!(storage.block(GROUND), Some(BlockState::AIR));
}

// ---- unsupported chunks ----

#[test]
fn an_unsupported_chunk_is_not_retried_not_pinned_and_does_not_block_the_others() {
    let storage = Counted::default();
    storage
        .mem
        .inner
        .lock()
        .unwrap()
        .unsupported_save
        .insert((0, 0));
    let mut g = build(storage.clone(), 0);
    let c = loaded(&mut g, "alice", 2);
    g.config.autosave_ticks = 1;
    // One edit in the refused chunk, one in another chunk.
    assert!(g.set_block(BlockPos::new(3, -60, 0), BlockState::BEDROCK));
    assert!(g.set_block(BlockPos::new(20, -60, 0), BlockState::BEDROCK));
    for _ in 0..5 {
        step(&mut g);
    }
    assert!(g.chunks.wait_idle());
    assert_eq!(
        storage.attempts_of(0, 0),
        1,
        "refused once, then left alone"
    );
    assert_eq!(saves(&storage.mem), vec![(1, 0)]);
    assert!(g.chunks.is_read_only(ORIGIN));
    // The edit stays visible while the chunk is viewed.
    assert_eq!(
        g.block_at(BlockPos::new(3, -60, 0)),
        Some(BlockState::BEDROCK)
    );
    CoreApi::save_all(&mut g);
    assert_eq!(storage.attempts_of(0, 0), 1, "save_all does not retry it");

    // Leaving: the refused chunk is dropped (its edit is lost), nothing stays pinned.
    c.send(ClientAction::Disconnected);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.chunks.len(), 0);
    assert_eq!(storage.attempts_of(0, 0), 1);
    g.shutdown("end");
    assert_eq!(storage.attempts_of(0, 0), 1);
    assert_eq!(
        storage.mem.block(BlockPos::new(3, -60, 0)),
        None,
        "never written"
    );
}

#[test]
fn an_unsupported_chunk_is_dropped_on_eviction_without_pinning() {
    let storage = Counted::default();
    storage
        .mem
        .inner
        .lock()
        .unwrap()
        .unsupported_save
        .insert((0, 0));
    let mut g = build(storage.clone(), 0);
    let c = loaded(&mut g, "alice", 2);
    assert!(g.set_block(BlockPos::new(3, -60, 0), BlockState::BEDROCK));
    c.send(ClientAction::Disconnected);
    step(&mut g); // released; the write is refused
    step(&mut g);
    step(&mut g);
    assert_eq!(g.chunks.len(), 0, "not kept cached for endless retries");
    assert_eq!(storage.attempts_of(0, 0), 1);
}

#[test]
fn an_unsupported_chunk_never_overwrites_what_is_stored() {
    let storage = Counted::default();
    let mut stored = FlatGenerator.generate(ORIGIN);
    stored.set_block(3, -61, 0, BlockState::BEDROCK);
    {
        let mut inner = storage.mem.inner.lock().unwrap();
        inner.chunks.insert((0, 0), stored);
        inner.unsupported_save.insert((0, 0));
    }
    let mut g = build(storage.clone(), 0);
    let _c = loaded(&mut g, "alice", 2);
    assert_eq!(g.block_at(GROUND), Some(BlockState::BEDROCK), "loaded fine");
    assert!(g.set_block(GROUND, BlockState::AIR));
    CoreApi::save_all(&mut g);
    // A later edit does not make it writable again.
    assert!(g.set_block(GROUND, stone_state()));
    g.shutdown("bye");
    assert_eq!(storage.attempts_of(0, 0), 1);
    assert_eq!(storage.mem.block(GROUND), Some(BlockState::BEDROCK));
}

// ---- blocking saves ----

#[test]
fn save_all_returns_only_after_everything_is_written_and_flushed() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let mut g = build_with_state(storage.clone(), state.clone());
    let a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    assert!(g.set_block(BlockPos::new(20, -61, 0), BlockState::AIR));
    let _open = close(&storage.gate);
    let (opened, opener) = open_later(&storage.gate, Duration::from_millis(100));
    CoreApi::save_all(&mut g);
    assert!(
        opened.load(Ordering::SeqCst),
        "save_all waited for the storage"
    );
    assert_eq!(storage.saved(0, 0), 1);
    assert_eq!(storage.saved(1, 0), 1);
    assert!(flushes(&storage) >= 1, "flushed after the saves");
    assert_eq!(state.inner.lock().unwrap().player_saves, vec![a.uuid]);
    assert!(state.inner.lock().unwrap().world_saves >= 1);
    assert!(!g.chunks.is_dirty(ORIGIN));
    opener.join().unwrap();
}

#[test]
fn shutdown_returns_only_after_everything_is_written_and_flushed() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let mut g = build_with_state(storage.clone(), state.clone());
    let a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    let _open = close(&storage.gate);
    let (opened, opener) = open_later(&storage.gate, Duration::from_millis(100));
    g.shutdown("bye");
    assert!(
        opened.load(Ordering::SeqCst),
        "shutdown waited for the storage"
    );
    assert_eq!(storage.saved(0, 0), 1);
    assert!(flushes(&storage) >= 1);
    assert_eq!(state.inner.lock().unwrap().player_saves, vec![a.uuid]);
    opener.join().unwrap();
}

#[test]
fn shutdown_writes_a_chunk_whose_eviction_write_is_still_queued() {
    // The last viewer left and the sweep queued the write; the storage is slow.
    let storage = MemStorage::default();
    let mut g = build(storage.clone(), 0);
    let a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    let _open = close(&storage.gate);
    a.send(ClientAction::Disconnected);
    g.tick();
    assert_eq!(g.chunks.outstanding_jobs(), 1, "the write is in flight");
    let (opened, opener) = open_later(&storage.gate, Duration::from_millis(50));
    g.shutdown("bye");
    assert!(opened.load(Ordering::SeqCst));
    assert_eq!(storage.block(GROUND), Some(BlockState::AIR));
    assert_eq!(storage.saved(0, 0), 1, "written once, not twice");
    assert!(flushes(&storage) >= 1);
    opener.join().unwrap();
}

// ---- emergency save ----

#[test]
fn emergency_save_writes_dirty_chunks_players_and_world_data() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let mut g = build_with_state(storage.clone(), state.clone());
    let a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    g.emergency_save();
    assert_eq!(storage.block(GROUND), Some(BlockState::AIR));
    assert!(flushes(&storage) >= 1);
    let inner = state.inner.lock().unwrap();
    assert_eq!(inner.player_saves, vec![a.uuid]);
    assert!(inner.world_saves >= 1);
}

/// Edits a block once a player is online.
struct Editor(bool);

impl Extension for Editor {
    fn on_tick(&mut self, api: &mut dyn CoreApi) {
        if !self.0 && !api.online_players().is_empty() {
            self.0 = api.set_block(ABOVE_GROUND, BlockState::BEDROCK);
        }
    }
}

/// Runs a server whose tick loop panics at tick 20 (autosave off) after an edit; returns
/// once the tick thread ended.
fn panicking_server(storage: Box<dyn ChunkStorage>, state: MemState) -> crate::ServerHandle {
    let config = CoreConfig {
        autosave_ticks: 0,
        worker_threads: 2,
        ..CoreConfig::default()
    };
    let handle = crate::Server::builder(config)
        .storage(storage)
        .state_storage(Box::new(state))
        .extension(Box::new(Editor(false)))
        .panic_at_tick(20)
        .spawn();
    let (reply, rx) = oneshot::channel();
    handle.join(JoinRequest {
        address: None,
        profile: profile("pat", Uuid::from_u128(0xE5)),
        view_distance: 2,
        reply,
    });
    let _connection = rx.blocking_recv().unwrap().unwrap();
    handle.wait();
    handle
}

#[test]
fn a_tick_thread_panic_is_followed_by_an_emergency_save_of_chunks_players_and_world() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let handle = panicking_server(Box::new(storage.clone()), state.clone());
    assert!(handle.is_finished());
    assert!(handle.has_panicked());
    assert_eq!(storage.block(ABOVE_GROUND), Some(BlockState::BEDROCK));
    assert!(flushes(&storage) >= 1);
    let inner = state.inner.lock().unwrap();
    assert_eq!(inner.player_saves, vec![Uuid::from_u128(0xE5)]);
    assert!(inner.world_saves >= 1);
}

#[test]
fn a_panicking_storage_during_the_emergency_save_is_contained() {
    let storage = Counted::default();
    storage.always_panic.store(true, Ordering::SeqCst);
    let state = MemState::default();
    let handle = panicking_server(Box::new(storage.clone()), state.clone());
    assert!(handle.is_finished());
    assert!(handle.has_panicked());
    assert!(storage.attempts_of(0, 0) >= 1, "the save was tried");
    // The players and the world data were still written.
    let inner = state.inner.lock().unwrap();
    assert_eq!(inner.player_saves, vec![Uuid::from_u128(0xE5)]);
}

#[test]
fn the_io_thread_survives_a_panicking_storage_call() {
    let storage = Counted::default();
    let mut g = build(storage.clone(), 0);
    let a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    *storage.panics.lock().unwrap() = 1;
    CoreApi::save_all(&mut g);
    assert_eq!(
        storage.attempts_of(0, 0),
        2,
        "the panic counted as a failed write"
    );
    assert_eq!(storage.mem.block(GROUND), Some(BlockState::AIR));
    // Later saves and loads still work.
    *storage.panics.lock().unwrap() = 1;
    assert!(g.set_block(GROUND, stone_state()));
    a.send(ClientAction::Disconnected);
    step(&mut g); // write panics
    assert!(g.chunks.wait_idle());
    assert!(
        g.chunks.is_dirty(ORIGIN),
        "a panic is a failed write: the change is kept"
    );
    CoreApi::save_all(&mut g);
    assert_eq!(storage.mem.block(GROUND), Some(stone_state()));
    let _b = loaded(&mut g, "bob", 2);
    assert_eq!(g.block_at(GROUND), Some(stone_state()));
}

#[test]
fn the_harness_panic_on_save_during_the_emergency_save_is_contained() {
    let storage = MemStorage::default();
    storage.inner.lock().unwrap().panic_on_save = true;
    let state = MemState::default();
    let handle = panicking_server(Box::new(storage.clone()), state.clone());
    assert!(handle.is_finished());
    assert!(handle.has_panicked());
    // The injected panic poisons the storage's lock; read it anyway.
    let inner = storage.inner.lock().unwrap_or_else(|e| e.into_inner());
    assert!(inner.saves.is_empty());
    assert_eq!(
        state.inner.lock().unwrap().player_saves,
        vec![Uuid::from_u128(0xE5)]
    );
}

// ---- ordering ----

#[test]
fn an_edit_made_while_a_write_is_queued_is_neither_lost_nor_mixed_into_that_write() {
    let storage = MemStorage::default();
    let mut g = build(storage.clone(), 0);
    let a = loaded(&mut g, "alice", 2);
    let second = BlockPos::new(5, -61, 5);
    assert!(g.set_block(GROUND, BlockState::AIR));
    let open = close(&storage.gate);
    a.walk_to(0.5, 500.5);
    g.tick(); // the write of the first version is queued
    let mut x = 500.5;
    while x > 0.5 {
        x = (x - 8.0f64).max(0.5);
        a.mv(x);
    }
    g.tick();
    assert_eq!(g.chunks.viewers(ORIGIN), Some(1));
    assert!(g.set_block(second, BlockState::AIR));
    drop(open);
    settle(&mut g);
    assert_eq!(storage.saved(0, 0), 1);
    assert_eq!(
        storage.block(GROUND),
        Some(BlockState::AIR),
        "the first version"
    );
    assert_eq!(
        storage.block(second),
        Some(BlockState::GRASS_BLOCK),
        "the write carried the snapshot taken when it was queued"
    );
    assert!(
        g.chunks.is_dirty(ORIGIN),
        "the second edit is not confirmed by it"
    );
    // Leaving writes the second version, then the chunk goes.
    a.send(ClientAction::Disconnected);
    step(&mut g);
    step(&mut g);
    assert_eq!(storage.saved(0, 0), 2);
    assert_eq!(storage.block(second), Some(BlockState::AIR));
    assert_eq!(g.chunks.len(), 0);
}

#[test]
fn rerequesting_a_chunk_whose_write_is_queued_shows_the_edit_and_reads_nothing_stale() {
    let storage = MemStorage::default();
    let mut g = build(storage.clone(), 0);
    let mut a = loaded(&mut g, "alice", 2);
    assert!(g.set_block(GROUND, BlockState::AIR));
    let _open = close(&storage.gate);
    // Walk far away: every old chunk is released, the edited one is written (held at the
    // gate behind the loads of the new view).
    a.walk_to(0.5, 500.5);
    g.tick();
    assert!(
        g.chunks.is_loaded(ORIGIN),
        "kept while its write is pending"
    );
    assert_eq!(g.chunks.viewers(ORIGIN), Some(0));
    // Walk back: the edited chunk is served from memory at once.
    let mut x = 500.5;
    while x > 0.5 {
        x = (x - 8.0f64).max(0.5);
        a.mv(x);
    }
    a.drain();
    g.tick();
    let ups = a.drain();
    let sent = chunk_snapshots(&ups, ORIGIN);
    assert_eq!(sent.len(), 1, "sent without waiting for the storage");
    assert_eq!(local(&sent[0], GROUND), BlockState::AIR);
    storage.gate.open();
    settle(&mut g);
    let updates = a.drain();
    assert!(
        chunk_snapshots(&updates, ORIGIN).is_empty(),
        "no second copy"
    );
    assert_eq!(g.block_at(GROUND), Some(BlockState::AIR));
    assert_eq!(loads_of(&storage, 0, 0), 1, "never read back");
    assert_eq!(storage.saved(0, 0), 1);
    assert_eq!(storage.block(GROUND), Some(BlockState::AIR));
    assert!(!g.chunks.is_dirty(ORIGIN));
    assert_eq!(g.chunks.viewers(ORIGIN), Some(1));
    assert_eq!(g.chunks.total_viewers(), 25);
    assert_eq!(
        g.chunks.len(),
        25,
        "the far chunks were dropped when they arrived"
    );
    assert_eq!(g.chunks.outstanding_jobs(), 0);
}

#[test]
fn a_load_that_arrives_after_its_viewer_left_is_dropped() {
    let storage = MemStorage::default();
    let mut g = build(storage.clone(), 0);
    let mut a = loaded(&mut g, "alice", 2);
    let _open = close(&storage.gate);
    a.walk_to(0.5, 500.5);
    g.tick();
    let far = BlockPos::new(500, -61, 0).chunk();
    assert_eq!(g.chunks.viewers(far), Some(1));
    assert!(!g.chunks.is_loaded(far));
    // Back home before anything arrived.
    let mut x = 500.5;
    while x > 0.5 {
        x = (x - 8.0f64).max(0.5);
        a.mv(x);
    }
    g.tick();
    assert_eq!(g.chunks.viewers(far), Some(0));
    storage.gate.open();
    settle(&mut g);
    let updates = a.drain();
    assert!(
        chunk_loads(&updates).iter().all(|p| p.x < 10),
        "nothing far was sent"
    );
    assert!(g.chunks.viewers(far).is_none(), "dropped on arrival");
    assert_eq!(g.chunks.len(), 25);
    assert_eq!(g.chunks.total_viewers(), 25);
    assert_eq!(g.chunks.outstanding_jobs(), 0);
}

#[test]
fn a_load_that_arrives_after_its_player_quit_is_dropped() {
    let storage = MemStorage::default();
    let mut g = build(storage.clone(), 0);
    let a = loaded(&mut g, "alice", 2);
    let _open = close(&storage.gate);
    a.walk_to(0.5, 500.5);
    g.tick();
    a.send(ClientAction::Disconnected);
    g.tick();
    assert_eq!(g.chunks.total_viewers(), 0);
    storage.gate.open();
    step(&mut g);
    step(&mut g);
    assert_eq!(g.chunks.len(), 0);
    assert_eq!(g.chunks.outstanding_jobs(), 0);
}

#[test]
fn a_blocking_block_lookup_jumps_the_queue_of_normal_loads() {
    let storage = MemStorage::default();
    let mut g = build(storage.clone(), 0);
    let a = loaded(&mut g, "alice", 2);
    let _open = close(&storage.gate);
    a.walk_to(0.5, 1000.5);
    g.tick(); // 25 loads queued, the first one held at the gate
    let mark = storage.inner.lock().unwrap().loads.len();
    let target = BlockPos::new(-5000, -61, 0);
    let (_, opener) = open_later(&storage.gate, Duration::from_millis(50));
    let started = Instant::now();
    assert_eq!(CoreApi::block(&mut g, target), BlockState::GRASS_BLOCK);
    assert!(started.elapsed() < Duration::from_secs(10));
    let loads = storage.inner.lock().unwrap().loads[mark..].to_vec();
    let at = loads
        .iter()
        .position(|l| *l == (target.chunk().x, target.chunk().z))
        .expect("loaded");
    assert!(
        at <= 1,
        "served right after the load in progress: {loads:?}"
    );
    opener.join().unwrap();
    settle(&mut g);
    step(&mut g);
    assert!(
        !g.chunks.is_loaded(target.chunk()),
        "nobody views it: evicted"
    );
}

#[test]
fn a_blocking_lookup_of_a_chunk_already_requested_ignores_the_superseded_result() {
    let storage = MemStorage::default();
    let mut g = build(storage.clone(), 0);
    let mut a = loaded(&mut g, "alice", 2);
    let _open = close(&storage.gate);
    a.walk_to(0.5, 1000.5);
    g.tick();
    // A corner of the new view: its normal request is near the end of the queue.
    let pos = BlockPos::new(1000 + 2 * 16, -61, 2 * 16);
    let chunk = pos.chunk();
    assert_eq!(g.chunks.viewers(chunk), Some(1));
    assert!(!g.chunks.is_loaded(chunk));
    let (_, opener) = open_later(&storage.gate, Duration::from_millis(50));
    assert_eq!(CoreApi::block(&mut g, pos), BlockState::GRASS_BLOCK);
    // Change it before the stale result of the first request can come back.
    assert!(CoreApi::set_block(&mut g, pos, stone_state()));
    opener.join().unwrap();
    settle(&mut g);
    assert_eq!(
        g.block_at(pos),
        Some(stone_state()),
        "the stale load was ignored"
    );
    assert_eq!(loads_of(&storage, chunk.x, chunk.z), 2);
    assert_eq!(g.chunks.viewers(chunk), Some(1), "no viewer count leak");
    assert_eq!(g.chunks.outstanding_jobs(), 0);
    let sent = chunk_snapshots(&a.drain(), chunk);
    assert_eq!(sent.len(), 1, "sent once");
    assert_eq!(local(&sent[0], pos), stone_state());
}

// ---- generator panics ----

/// The flat generator, except that one position panics.
struct PanicAt(ChunkPos);

impl ChunkGenerator for PanicAt {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        assert_ne!(pos, self.0, "injected generator panic");
        FlatGenerator.generate(pos)
    }
    fn sea_level(&self) -> i32 {
        FlatGenerator.sea_level()
    }
    fn is_flat(&self) -> bool {
        true
    }
}

#[test]
fn a_panicking_generator_yields_an_empty_chunk_that_is_never_saved() {
    let storage = MemStorage::default();
    let bad = ChunkPos { x: 1, z: 0 };
    let mut g = game_with(
        creative_config(0),
        Arc::new(PanicAt(bad)),
        Box::new(storage.clone()),
        Box::new(NullStateStorage),
    );
    let mut a = join(&mut g, "alice", 2);
    a.send(ClientAction::Loaded);
    settle(&mut g); // nobody waits forever
    let updates = a.drain();
    let sent = chunk_snapshots(&updates, bad);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].get_block(0, -64, 0), BlockState::AIR, "empty");
    assert_eq!(chunk_loads(&updates).len(), 25, "the others are fine");
    assert_eq!(g.block_at(GROUND), Some(BlockState::GRASS_BLOCK));
    assert!(g.chunks.is_read_only(bad));
    let in_bad = BlockPos::new(20, -61, 0);
    assert!(g.set_block(in_bad, stone_state()));
    assert!(g.set_block(GROUND, BlockState::AIR));
    CoreApi::save_all(&mut g);
    assert_eq!(
        saves(&storage),
        vec![(0, 0)],
        "the empty chunk is never written"
    );
    // A blocking lookup of another panicking load returns too.
    a.send(ClientAction::Disconnected);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.chunks.len(), 0);
    assert_eq!(CoreApi::block(&mut g, in_bad), BlockState::AIR);
    g.shutdown("bye");
    assert_eq!(saves(&storage), vec![(0, 0)]);
}

// ---- entities live in loaded chunks ----

#[test]
fn an_item_whose_chunk_is_evicted_is_removed_and_observers_lose_it() {
    let mut g = build(MemStorage::default(), 0);
    let mut a = loaded(&mut g, "alice", 2);
    let id = CoreApi::spawn_item(
        &mut g,
        Position {
            x: 20.5,
            y: -60.0,
            z: 0.5,
        },
        stack("minecraft:stick", 1),
        Velocity {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
    )
    .expect("spawned");
    step(&mut g);
    assert!(spawn_ids(&a.drain()).contains(&id));
    a.walk_to(0.5, 500.5);
    step(&mut g);
    step(&mut g);
    assert!(!g.chunks.is_loaded(ChunkPos { x: 1, z: 0 }));
    assert!(!g.items.contains_key(&id), "removed with its chunk");
    assert!(CoreApi::entity(&g, id).is_none());
    assert!(despawned(&a.drain()).contains(&id));
}

#[test]
fn an_item_in_a_chunk_that_is_not_loaded_does_not_tick() {
    let mut g = build(MemStorage::default(), 0);
    let _a = loaded(&mut g, "alice", 2);
    let id = CoreApi::spawn_item(
        &mut g,
        Position {
            x: 20.5,
            y: -50.0,
            z: 0.5,
        },
        stack("minecraft:stick", 1),
        Velocity {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
    )
    .expect("spawned");
    let away = Position {
        x: 10_000.5,
        y: -50.0,
        z: 0.5,
    };
    {
        let item = g.items.get_mut(&id).unwrap();
        item.position = away;
    }
    let ticks = g.items[&id].ticks;
    for _ in 0..5 {
        step(&mut g);
    }
    let item = &g.items[&id];
    assert_eq!(item.position, away, "no gravity outside loaded chunks");
    assert_eq!(item.ticks, ticks);
}

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use composter_world::persist::{NullStateStorage, StateStorage};
use composter_world::{ChunkGenerator, ChunkStorage, Dimension, FlatGenerator, NullStorage};

use crate::config::CoreConfig;
use crate::extension::{ConnectionHooks, Extension, LoginAttempt, PreLoginDecision};
use crate::game::Game;
use crate::session::{JoinError, JoinRequest};

/// Console lines that may wait for the tick thread; further lines are dropped.
const CONSOLE_QUEUE: usize = 64;

enum Command {
    Join(JoinRequest, Option<PreLoginDecision>),
    CreateWorld(
        crate::worlds::WorldSpec,
        mpsc::Sender<Result<Dimension, String>>,
    ),
    /// A remote console command; the output of the command goes back through the sender.
    Rcon(String, mpsc::Sender<String>),
    Shutdown,
}

pub(crate) struct Shared {
    pub player_count: AtomicU32,
    // None while persisted forced-chunk tickets are being read, Some(true) only
    // while one or more startup tickets are waiting for their chunks.
    pub preload: tokio::sync::watch::Sender<Option<bool>>,
    pub max_players: u32,
    pub finished: AtomicBool,
    pub panicked: AtomicBool,
}

struct Inner {
    commands: Sender<Command>,
    console: SyncSender<String>,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    hooks: Option<Arc<dyn ConnectionHooks>>,
}

/// Cheap, thread-safe handle to the running core.
#[derive(Clone)]
pub struct ServerHandle {
    inner: Arc<Inner>,
}

pub struct Server;

impl Server {
    /// Starts the tick thread. All world and player state is touched only on that thread.
    pub fn spawn(config: CoreConfig, generator: Arc<dyn ChunkGenerator>) -> ServerHandle {
        Self::builder(config).generator(generator).spawn()
    }

    /// Like [`Server::spawn`], with chunks persisted in `storage`. A chunk is taken from the
    /// cache, else from the storage, else generated; changed chunks are saved when they leave
    /// the cache, every [`CoreConfig::autosave_ticks`] ticks and at shutdown.
    pub fn spawn_with_storage(
        config: CoreConfig,
        generator: Arc<dyn ChunkGenerator>,
        storage: Box<dyn ChunkStorage>,
    ) -> ServerHandle {
        Self::builder(config)
            .generator(generator)
            .storage(storage)
            .spawn()
    }

    /// A builder for everything optional: generator (default flat), storage (default none) and
    /// an [`Extension`].
    pub fn builder(config: CoreConfig) -> ServerBuilder {
        ServerBuilder {
            config,
            generator: Arc::new(FlatGenerator),
            storage: Box::new(NullStorage),
            state: Box::new(NullStateStorage),
            extension: None,
            hooks: None,
            dimensions: Vec::new(),
            world_factory: None,
            tick_samples: None,
            #[cfg(test)]
            panic_at_tick: None,
        }
    }
}

/// See [`Server::builder`].
pub struct ServerBuilder {
    config: CoreConfig,
    generator: Arc<dyn ChunkGenerator>,
    storage: Box<dyn ChunkStorage>,
    state: Box<dyn StateStorage>,
    extension: Option<Box<dyn Extension>>,
    hooks: Option<Arc<dyn ConnectionHooks>>,
    dimensions: Vec<DimensionBackend>,
    world_factory: Option<Box<dyn crate::worlds::WorldFactory>>,
    tick_samples: Option<SyncSender<(u64, Duration)>>,
    #[cfg(test)]
    panic_at_tick: Option<u64>,
}

/// Generator and storage of one dimension other than the overworld; see
/// [`ServerBuilder::dimension`].
pub struct DimensionBackend {
    pub dimension: Dimension,
    pub generator: Arc<dyn ChunkGenerator>,
    pub storage: Box<dyn ChunkStorage>,
}

impl ServerBuilder {
    /// Sets the generator and the storage of the Nether or the End. Without this call a
    /// dimension gets a plain platform generator and keeps nothing on disk. The overworld
    /// is set with [`ServerBuilder::generator`] and [`ServerBuilder::storage`].
    pub fn dimension(
        mut self,
        dimension: Dimension,
        generator: Arc<dyn ChunkGenerator>,
        storage: Box<dyn ChunkStorage>,
    ) -> Self {
        self.dimensions.retain(|d| d.dimension != dimension);
        if dimension != Dimension::Overworld {
            self.dimensions.push(DimensionBackend {
                dimension,
                generator,
                storage,
            });
        }
        self
    }

    /// The generator is shared with the worker threads that generate chunks.
    pub fn generator(mut self, generator: Arc<dyn ChunkGenerator>) -> Self {
        self.generator = generator;
        self
    }

    pub fn storage(mut self, storage: Box<dyn ChunkStorage>) -> Self {
        self.storage = storage;
        self
    }

    /// Storage of players, world data (seed, spawn, time) and operators. The default keeps
    /// nothing.
    pub fn state_storage(mut self, state: Box<dyn StateStorage>) -> Self {
        self.state = state;
        self
    }

    /// The extension is moved to the tick thread; `on_start` runs there before the first tick.
    pub fn extension(mut self, extension: Box<dyn Extension>) -> Self {
        self.hooks = extension.connection_hooks();
        self.extension = Some(extension);
        self
    }

    /// Opens the worlds plugins create (Server.createWorld). Without one, created worlds
    /// keep nothing on disk ([crate::worlds::MemoryWorldFactory]).
    pub fn world_factory(mut self, factory: Box<dyn crate::worlds::WorldFactory>) -> Self {
        self.world_factory = Some(factory);
        self
    }

    /// Test hook: the tick with this number panics.
    #[cfg(test)]
    pub(crate) fn panic_at_tick(mut self, tick: u64) -> Self {
        self.panic_at_tick = Some(tick);
        self
    }

    /// Optional, non-blocking tick measurements for load tests. Includes command
    /// processing and game work but not sleeping; sequence gaps mean lost samples.
    pub fn tick_samples(mut self, tx: SyncSender<(u64, Duration)>) -> Self {
        self.tick_samples = Some(tx);
        self
    }

    pub fn spawn(self) -> ServerHandle {
        let (tx, rx) = mpsc::channel();
        let (console_tx, console_rx) = mpsc::sync_channel(CONSOLE_QUEUE);
        let shared = Arc::new(Shared {
            player_count: AtomicU32::new(0),
            preload: tokio::sync::watch::channel(None).0,
            max_players: self.config.max_players,
            finished: AtomicBool::new(false),
            panicked: AtomicBool::new(false),
        });
        let thread_shared = Arc::clone(&shared);
        let ServerBuilder {
            config,
            generator,
            storage,
            state,
            extension,
            hooks,
            dimensions,
            world_factory,
            tick_samples,
            #[cfg(test)]
            panic_at_tick,
        } = self;
        let thread = thread::Builder::new()
            .name("composter-tick".to_string())
            .spawn(move || {
                // Release preloading waiters even if startup fails before the tick loop.
                let _guard = FinishGuard(Arc::clone(&thread_shared));
                let mut game = Game::with_dimensions(
                    config,
                    generator,
                    storage,
                    state,
                    Arc::clone(&thread_shared),
                    dimensions,
                );
                if let Some(factory) = world_factory {
                    game.set_world_factory(factory);
                }
                game.set_extension(extension);
                #[cfg(test)]
                {
                    game.panic_at_tick = panic_at_tick;
                }
                run(game, rx, console_rx, tick_samples)
            })
            .expect("failed to spawn the tick thread");
        ServerHandle {
            inner: Arc::new(Inner {
                commands: tx,
                console: console_tx,
                shared,
                thread: Mutex::new(Some(thread)),
                hooks,
            }),
        }
    }
}

struct FinishGuard(Arc<Shared>);

impl Drop for FinishGuard {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.panicked.store(true, Ordering::Release);
        }
        self.0.finished.store(true, Ordering::Release);
        self.0.preload.send_replace(Some(false));
    }
}

impl ServerHandle {
    /// Queues a join request for the next tick. Never blocks. If the core has
    /// already stopped, the request is answered with [`JoinError::ShuttingDown`].
    pub fn join(&self, request: JoinRequest) {
        let Some(hooks) = self.inner.hooks.clone() else {
            self.queue_join(request, None);
            return;
        };
        // The async pre-login hook runs on its own thread: it may block (a plugin asking a
        // database) and must not hold up the tick thread or the caller.
        let handle = self.clone();
        let attempt = LoginAttempt {
            name: request.profile.name.clone(),
            uuid: request.profile.uuid,
            address: request.address,
            edition: request.profile.edition,
        };
        let spawned = thread::Builder::new()
            .name("composter-prelogin".to_owned())
            .spawn(move || {
                let decision = catch_unwind(AssertUnwindSafe(|| hooks.async_pre_login(&attempt)))
                    .unwrap_or_else(|_| {
                        tracing::error!("the async pre-login hook panicked; the login goes on");
                        PreLoginDecision::default()
                    });
                handle.queue_join(request, Some(decision));
            });
        if let Err(error) = spawned {
            tracing::error!(%error, "cannot start the pre-login thread");
        }
    }

    /// The hooks of the extension for connection threads, if it has any.
    pub fn connection_hooks(&self) -> Option<Arc<dyn ConnectionHooks>> {
        self.inner.hooks.clone()
    }

    fn queue_join(&self, request: JoinRequest, pre_login: Option<PreLoginDecision>) {
        if let Err(mpsc::SendError(Command::Join(request, _))) = self
            .inner
            .commands
            .send(Command::Join(request, pre_login))
        {
            let _ = request.reply.send(Err(JoinError::ShuttingDown));
        }
    }

    /// Queues a console command line (with or without a leading slash) for the next tick.
    /// Never blocks; returns false when the queue is full or the core has stopped.
    pub fn console_command(&self, line: String) -> bool {
        match self.inner.console.try_send(line) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                tracing::warn!("console queue full, dropping command");
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Wait for the initial ticket scan, not for the chunks themselves. A true
    /// result means the frontend should show the ticking-area loading status.
    pub async fn ticking_areas_preloading(&self) -> bool {
        let mut rx = self.inner.shared.preload.subscribe();
        let value = rx.wait_for(Option::is_some).await;
        matches!(value.as_deref(), Ok(Some(true)))
    }

    /// Resolves after the tick thread has applied the restored ticket chunks.
    /// This does not wait on ordinary player views or plugin references.
    pub async fn wait_for_ticking_areas(&self) {
        let mut rx = self.inner.shared.preload.subscribe();
        let _ = rx.wait_for(|v| *v == Some(false)).await;
    }

    pub fn player_count(&self) -> u32 {
        self.inner.shared.player_count.load(Ordering::Relaxed)
    }

    pub fn max_players(&self) -> u32 {
        self.inner.shared.max_players
    }

    /// True once the tick thread has finished.
    pub fn is_finished(&self) -> bool {
        self.inner.shared.finished.load(Ordering::Acquire)
    }

    /// True if the tick thread ended by panicking (a bug), as opposed to a normal stop.
    pub fn has_panicked(&self) -> bool {
        self.inner.shared.panicked.load(Ordering::Acquire)
    }

    /// Creates (or opens) a world like `Server.createWorld` and waits for the tick thread to
    /// answer. Fails when the core has stopped or the world cannot be opened.
    pub fn create_world(&self, spec: crate::worlds::WorldSpec) -> Result<Dimension, String> {
        let (tx, rx) = mpsc::channel();
        self.inner
            .commands
            .send(Command::CreateWorld(spec, tx))
            .map_err(|_| "the server has stopped".to_owned())?;
        rx.recv().map_err(|_| "the server has stopped".to_owned())?
    }

    /// Runs a command for a remote console (RCON) connection on the tick thread and returns what it printed.
    /// `None` when the core has stopped or does not answer within ten seconds.
    pub fn rcon_command(&self, line: String) -> Option<String> {
        let (tx, rx) = mpsc::channel();
        self.inner.commands.send(Command::Rcon(line, tx)).ok()?;
        rx.recv_timeout(Duration::from_secs(10)).ok()
    }

    /// Asks the core to disconnect everyone and stop. Does not wait; see [`Self::wait`].
    pub fn shutdown(&self) {
        let _ = self.inner.commands.send(Command::Shutdown);
    }

    /// Blocks until the tick thread has ended. Only the first caller joins the
    /// thread; later callers return immediately.
    pub fn wait(&self) {
        let handle = self
            .inner
            .thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = handle
            && handle.join().is_err()
        {
            tracing::error!("tick thread panicked");
        }
    }
}

fn run(
    mut game: Game,
    commands: Receiver<Command>,
    console: Receiver<String>,
    tick_samples: Option<SyncSender<(u64, Duration)>>,
) {
    tracing::info!("tick thread started");
    game.start_extension();
    // A panic of the tick loop itself (extension panics are caught at their call boundary)
    // would lose every change since the last autosave: try to save before the thread ends.
    let looped = catch_unwind(AssertUnwindSafe(|| {
        tick_loop(&mut game, &commands, &console, tick_samples.as_ref())
    }));
    if let Err(payload) = looped {
        tracing::error!("the tick loop panicked; trying to save the world before the thread ends");
        // The state may be inconsistent, so this attempt may panic as well.
        match catch_unwind(AssertUnwindSafe(|| game.emergency_save())) {
            Ok(()) => tracing::error!("emergency save finished"),
            Err(_) => {
                tracing::error!("emergency save panicked; changes since the last save are lost")
            }
        }
        resume_unwind(payload);
    }
    game.shutdown("Server closed");
    // Reject joins that raced with the shutdown.
    while let Ok(command) = commands.try_recv() {
        if let Command::Join(request, _) = command {
            let _ = request.reply.send(Err(JoinError::ShuttingDown));
        }
    }
    game.mark_finished();
    tracing::info!("tick thread stopped");
}

fn tick_loop(
    game: &mut Game,
    commands: &Receiver<Command>,
    console: &Receiver<String>,
    tick_samples: Option<&SyncSender<(u64, Duration)>>,
) {
    let mut next = Instant::now();
    let mut sequence = 0;
    'main: loop {
        let started = tick_samples.map(|_| Instant::now());
        loop {
            match commands.try_recv() {
                Ok(Command::Join(request, pre_login)) => game.join_with(request, pre_login),
                Ok(Command::CreateWorld(spec, reply)) => {
                    let _ = reply.send(game.create_world(spec));
                }
                Ok(Command::Rcon(line, reply)) => {
                    let _ = reply.send(game.rcon_command(&line));
                }
                Ok(Command::Shutdown) => break 'main,
                Err(mpsc::TryRecvError::Empty) => break,
                // Every handle is gone: nobody can join or stop us any more.
                Err(mpsc::TryRecvError::Disconnected) => break 'main,
            }
        }
        while let Ok(line) = console.try_recv() {
            game.console_command(&line);
        }
        game.tick();
        if let (Some(tx), Some(at)) = (tick_samples, started) {
            sequence += 1;
            let _ = tx.try_send((sequence, at.elapsed()));
        }
        if game.shutdown_requested() {
            break;
        }

        next += game.tick_interval();
        let now = Instant::now();
        if game.sprinting() {
            next = now;
        } else if next > now {
            thread::sleep(next - now);
        } else if now - next > Duration::from_secs(1) {
            // Far behind (for example after a suspend): do not try to catch up.
            next = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use composter_world::{BlockPos, BlockState, Chunk, StorageError};
    use uuid::Uuid;

    use super::*;
    use crate::extension::CoreApi;
    use crate::session::{Edition, PlayerProfile};

    #[derive(Clone, Default)]
    struct Recorder {
        saved: Arc<Mutex<Vec<(i32, i32)>>>,
        flushes: Arc<AtomicUsize>,
        panic_on_save: bool,
    }

    impl ChunkStorage for Recorder {
        fn load(&mut self, _: composter_world::ChunkPos) -> Result<Option<Chunk>, StorageError> {
            Ok(None)
        }

        fn save(&mut self, chunk: &Chunk) -> Result<(), StorageError> {
            assert!(!self.panic_on_save, "injected storage panic");
            self.saved.lock().unwrap().push((chunk.pos.x, chunk.pos.z));
            Ok(())
        }

        fn flush(&mut self) -> Result<(), StorageError> {
            self.flushes.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    /// Edits a block in view of the first player that is online, once.
    struct Editor(bool);

    impl Extension for Editor {
        fn on_tick(&mut self, api: &mut dyn CoreApi) {
            if !self.0 && !api.online_players().is_empty() {
                self.0 = api.set_block(BlockPos::new(3, -60, 0), BlockState::BEDROCK);
            }
        }
    }

    /// Runs a server whose tick loop panics at tick 20 (autosave off) after a player edited
    /// a block; returns the handle once the thread ended.
    fn panicking_server(storage: Recorder) -> ServerHandle {
        let config = CoreConfig {
            autosave_ticks: 0,
            ..CoreConfig::default()
        };
        let handle = Server::builder(config)
            .storage(Box::new(storage))
            .extension(Box::new(Editor(false)))
            .panic_at_tick(20)
            .spawn();
        let (reply, rx) = tokio::sync::oneshot::channel();
        handle.join(JoinRequest {
            address: None,
            profile: PlayerProfile {
                uuid: Uuid::from_u128(9),
                name: "pat".into(),
                edition: Edition::Java,
                properties: vec![],
                skin: None,
                bedrock_skin: None,
                skin_parts: crate::session::ALL_SKIN_PARTS,
            },
            view_distance: 2,
            reply,
        });
        let _connection = rx.blocking_recv().unwrap().unwrap();
        handle.wait();
        handle
    }

    /// Refuses the name "mallory" in the async hook and records where hooks and events run.
    struct Gatekeeper {
        threads: Arc<Mutex<Vec<(String, String)>>>,
    }

    struct GatekeeperHooks {
        threads: Arc<Mutex<Vec<(String, String)>>>,
    }

    fn thread_name() -> String {
        thread::current().name().unwrap_or("?").to_owned()
    }

    impl crate::extension::ConnectionHooks for GatekeeperHooks {
        fn async_pre_login(&self, attempt: &LoginAttempt) -> PreLoginDecision {
            self.threads.lock().unwrap().push(("hook".into(), thread_name()));
            if attempt.name == "mallory" {
                return PreLoginDecision {
                    result: crate::extension::PreLoginResult::KickBanned,
                    message: "no mallory".into(),
                };
            }
            PreLoginDecision::default()
        }
    }

    impl Extension for Gatekeeper {
        fn connection_hooks(&self) -> Option<Arc<dyn ConnectionHooks>> {
            Some(Arc::new(GatekeeperHooks { threads: Arc::clone(&self.threads) }))
        }

        fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut crate::extension::Event) {
            if let crate::extension::Event::PlayerPreLogin { decision, .. } = event {
                let tag = format!("{:?}", decision.result);
                self.threads.lock().unwrap().push((tag, thread_name()));
            }
        }
    }

    fn join_request(name: &str, n: u128) -> (JoinRequest, tokio::sync::oneshot::Receiver<Result<crate::session::PlayerConnection, JoinError>>) {
        let (reply, rx) = tokio::sync::oneshot::channel();
        (
            JoinRequest {
                address: None,
                profile: PlayerProfile {
                    uuid: Uuid::from_u128(n),
                    name: name.into(),
                    edition: Edition::Java,
                    properties: vec![],
                    skin: None,
                    bedrock_skin: None,
                    skin_parts: crate::session::ALL_SKIN_PARTS,
                },
                view_distance: 2,
                reply,
            },
            rx,
        )
    }

    #[test]
    fn the_async_pre_login_hook_runs_off_the_tick_thread_before_the_pre_login_event() {
        let threads = Arc::new(Mutex::new(Vec::new()));
        let handle = Server::builder(CoreConfig::default())
            .extension(Box::new(Gatekeeper { threads: Arc::clone(&threads) }))
            .spawn();
        assert!(handle.connection_hooks().is_some());

        let (request, rx) = join_request("alice", 1);
        handle.join(request);
        let _connection = rx.blocking_recv().unwrap().expect("alice may join");
        let (request, rx) = join_request("mallory", 2);
        handle.join(request);
        match rx.blocking_recv().unwrap() {
            Err(JoinError::Refused(message)) => assert_eq!(message, "no mallory"),
            other => panic!("expected a refusal, got {:?}", other.map(|_| ())),
        }
        handle.shutdown();
        handle.wait();
        let seen = threads.lock().unwrap().clone();
        let hooks: Vec<_> = seen.iter().filter(|(what, _)| what == "hook").collect();
        assert_eq!(hooks.len(), 2);
        assert!(hooks.iter().all(|(_, thread)| thread == "composter-prelogin"), "{seen:?}");
        // The event follows on the tick thread and carries the hook's verdict.
        assert!(seen.contains(&("Allowed".to_owned(), "composter-tick".to_owned())), "{seen:?}");
        assert!(seen.contains(&("KickBanned".to_owned(), "composter-tick".to_owned())), "{seen:?}");
    }

    #[test]
    fn a_panicking_tick_loop_still_saves_and_flushes() {
        let storage = Recorder::default();
        let handle = panicking_server(storage.clone());
        assert!(handle.is_finished());
        assert!(handle.has_panicked());
        assert!(
            storage.saved.lock().unwrap().contains(&(0, 0)),
            "the edited chunk was written by the emergency save"
        );
        assert!(storage.flushes.load(Ordering::Relaxed) >= 1);
    }

    #[test]
    fn a_second_panic_during_the_emergency_save_is_contained() {
        let storage = Recorder {
            panic_on_save: true,
            ..Recorder::default()
        };
        let handle = panicking_server(storage);
        assert!(handle.is_finished());
        assert!(handle.has_panicked());
    }
}

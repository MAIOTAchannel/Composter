//! The extension contract against the real core, with scripted extensions (no JVM).
//!
//! Every test goes through an [`Extension`] and the real game: events fired, what the core does
//! with the extension's answers, what it re-validates after an event, the [`CoreApi`] methods,
//! panics and shutdown.

use super::*;
use crate::extension::{ContainerId, InteractAction, InventoryOp};
use crate::session::{CommandInfo, EquipmentSlot, Sidebar};

// ---- helpers local to this module ----

fn api(g: &mut Game) -> &mut dyn CoreApi {
    g
}

fn at(x: f64) -> Position {
    Position {
        x,
        y: -60.0,
        z: 0.5,
    }
}

fn pos3(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

fn look() -> Rotation {
    Rotation {
        yaw: 0.0,
        pitch: 0.0,
    }
}

fn thread_name() -> String {
    std::thread::current().name().unwrap_or("?").to_string()
}

fn stone() -> BlockState {
    composter_data::items::block_state(item_id("minecraft:stone")).unwrap()
}

fn survival(g: &mut Game, name: &str) -> Client {
    loaded(g, name, 2)
}

fn creative(g: &mut Game, name: &str) -> Client {
    let c = loaded(g, name, 2);
    set_mode(g, &c, GameMode::Creative);
    c
}

/// The log without the `tick` and `start@..` lines.
fn events(log: &Log) -> Vec<String> {
    entries(log)
        .into_iter()
        .filter(|e| e != "tick" && !e.starts_with("start@"))
        .collect()
}

/// Chunk streaming may continue during the player action being checked.
fn action_events(log: &Log) -> Vec<String> {
    events(log)
        .into_iter()
        .filter(|e| !matches!(e.as_str(), "chunk_load" | "chunk_unload" | "game_event"))
        .collect()
}

fn clicks(c: &Client, pos: BlockPos, face: Face) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos,
        face,
        cursor: [0.5, 1.0, 0.5],
    });
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        g.tick();
    }
}

/// Survival dig of a block with the held item: start, wait, finish.
fn dig_survival(g: &mut Game, c: &Client, pos: BlockPos, wait: usize) {
    c.send(ClientAction::DigStart {
        pos,
        face: Face::Up,
    });
    run(g, wait);
    c.send(ClientAction::DigFinish {
        pos,
        face: Face::Up,
    });
    g.tick();
}

fn inv(g: &Game, c: &Client) -> Vec<Option<ItemStack>> {
    player(g, c).inventory.to_vec()
}

/// Items of one kind a player carries (inventory, cursor, grid) plus those lying in the world.
fn total_of(g: &Game, c: &Client, name: &str) -> u32 {
    let id = item_id(name);
    let p = player(g, c);
    let held: u32 = p
        .inventory
        .iter()
        .chain(p.craft.iter())
        .chain(std::iter::once(&p.cursor))
        .flatten()
        .filter(|s| s.item == id)
        .map(|s| u32::from(s.count))
        .sum();
    let world: u32 = g
        .items
        .values()
        .filter(|i| i.stack.item == id)
        .map(|i| u32::from(i.stack.count))
        .sum();
    held + world
}

fn sounds(updates: &[ViewUpdate]) -> Vec<(String, Position)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Sound {
                sound, position, ..
            } => Some((sound.clone(), *position)),
            _ => None,
        })
        .collect()
}

fn held_slots(updates: &[ViewUpdate]) -> Vec<u8> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::HeldSlot(s) => Some(*s),
            _ => None,
        })
        .collect()
}

fn swings(updates: &[ViewUpdate]) -> usize {
    updates
        .iter()
        .filter(|u| matches!(u, ViewUpdate::EntitySwing { .. }))
        .count()
}

type Call = Box<dyn FnMut(&mut dyn CoreApi) + Send>;

/// An extension made of closures, for tests that need hooks besides `on_event`.
#[derive(Default)]
struct Hooks {
    start: Option<Call>,
    tick: Option<Call>,
    shutdown: Option<Call>,
    event: Option<Handler>,
    log: Log,
}

impl Extension for Hooks {
    fn on_start(&mut self, api: &mut dyn CoreApi) {
        if let Some(f) = &mut self.start {
            f(api);
        }
    }
    fn on_tick(&mut self, api: &mut dyn CoreApi) {
        self.log.lock().unwrap().push("tick".into());
        if let Some(f) = &mut self.tick {
            f(api);
        }
    }
    fn on_event(&mut self, api: &mut dyn CoreApi, event: &mut Event) {
        self.log.lock().unwrap().push(label(event));
        if let Some(f) = &mut self.event {
            f(api, event);
        }
    }
    fn on_shutdown(&mut self, api: &mut dyn CoreApi) {
        let players = api.online_players().len();
        self.log.lock().unwrap().push(format!("shutdown:{players}"));
        if let Some(f) = &mut self.shutdown {
            f(api);
        }
    }
}

fn install(g: &mut Game, hooks: Hooks) -> Log {
    let log = Arc::clone(&hooks.log);
    g.set_extension(Some(Box::new(hooks)));
    g.start_extension();
    log
}

/// A game with persistence in memory.
fn persistent(storage: &MemStorage, state: &MemState, generator: Arc<dyn ChunkGenerator>) -> Game {
    game_with(
        config(4, 4),
        generator,
        Box::new(storage.clone()),
        Box::new(state.clone()),
    )
}

/// A generator whose chunks are empty (no block at all).
struct EmptyGenerator;

impl ChunkGenerator for EmptyGenerator {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        Chunk::new(pos, "minecraft:plains")
    }
    fn sea_level(&self) -> i32 {
        0
    }
    fn is_flat(&self) -> bool {
        false
    }
}

// =====================================================================================
// Ported: lifecycle, quit paths, chat, movement, commands, panic, API reads, the builder
// =====================================================================================

#[test]
fn lifecycle_order_and_thread_bound_start() {
    let (mut g, log) = scripted(|_, _| {});
    assert_eq!(entries(&log), vec!["start@".to_string() + &thread_name()]);
    let mut c = join(&mut g, "alice", 2);
    c.send(ClientAction::Loaded);
    c.send(ClientAction::Chat("hi".into()));
    g.tick();
    // The login precedes the join; the tick call comes before the player's actions of that tick.
    // Background chunk streaming may complete during `g.tick()` and fire `chunk_load`.
    let lifecycle = || -> Vec<String> {
        entries(&log)
            .into_iter()
            .skip(1)
            .filter(|e| !matches!(e.as_str(), "chunk_load" | "chunk_unload"))
            .collect()
    };
    assert_eq!(
        lifecycle(),
        ["login", "command_send", "join", "tick", "chat"].map(String::from)
    );
    let before_shutdown = lifecycle().len();
    g.shutdown("bye");
    assert_eq!(
        &lifecycle()[before_shutdown..],
        ["shutdown:1"].map(String::from),
        "on_shutdown with the players still listed, and no quit events afterwards"
    );
    assert_eq!(disconnects(&c.drain()), vec!["bye".to_string()]);
    assert!(g.players.is_empty());
}

#[test]
fn join_message_can_be_changed_or_suppressed() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = Arc::clone(&seen);
    let mut suppress = false;
    let (mut g, _log) = scripted(move |api, e| {
        if let Event::PlayerJoin { player, message } = e {
            // Fully added: queryable, counted, and not yet announced.
            seen2
                .lock()
                .unwrap()
                .push((api.player(*player).is_some(), api.online_players().len()));
            if suppress {
                *message = None;
            } else {
                *message = Some("custom hello".into());
            }
            suppress = !suppress;
        }
    });
    let mut a = join(&mut g, "alice", 2);
    assert!(messages(&a.drain()).contains(&"custom hello".to_string()));
    let mut b = join(&mut g, "bob", 2);
    let a_msgs = messages(&a.drain());
    assert!(!a_msgs.iter().any(|m| m.contains("joined")), "{a_msgs:?}");
    assert!(!messages(&b.drain()).iter().any(|m| m.contains("joined")));
    assert_eq!(*seen.lock().unwrap(), vec![(true, 1), (true, 2)]);
}

#[test]
fn default_join_and_quit_messages_reach_everyone() {
    let (mut g, _log) = scripted(|_, _| {});
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = join(&mut g, "bob", 2);
    assert_eq!(
        messages(&a.drain()),
        vec!["bob joined the game".to_string()]
    );
    assert!(messages(&b.drain()).contains(&"bob joined the game".to_string()));
    b.send(ClientAction::Disconnected);
    g.tick();
    assert_eq!(messages(&a.drain()), vec!["bob left the game".to_string()]);
}

#[test]
fn quit_message_can_be_suppressed() {
    let (mut g, log) = scripted(|_, e| {
        if let Event::PlayerQuit { message, .. } = e {
            *message = None;
        }
    });
    let mut a = loaded(&mut g, "alice", 2);
    let b = loaded(&mut g, "bob", 2);
    a.drain();
    b.send(ClientAction::Disconnected);
    g.tick();
    assert_eq!(count(&log, "quit"), 1);
    assert!(messages(&a.drain()).is_empty());
    assert_eq!(g.players.len(), 1);
}

#[test]
fn quit_fires_exactly_once_on_every_removal_path() {
    let queryable = Arc::new(Mutex::new(Vec::new()));
    let q = Arc::clone(&queryable);
    let (mut g, log) = scripted(move |api, e| {
        if let Event::PlayerQuit { player, message } = e {
            q.lock().unwrap().push(api.player(*player).is_some());
            if message.as_deref() == Some("bob left the game") {
                *message = Some("bob went away".into());
            }
        }
    });
    let mut watcher = loaded(&mut g, "watcher", 2);
    watcher.drain();

    // 1. explicit disconnect, with a changed message
    let bob = loaded(&mut g, "bob", 2);
    watcher.drain();
    bob.send(ClientAction::Disconnected);
    g.tick();
    assert_eq!(count(&log, "quit"), 1);
    assert!(messages(&watcher.drain()).contains(&"bob went away".to_string()));

    // 2. the connection's action sender was dropped
    let carol = loaded(&mut g, "carol", 2);
    drop(carol.actions);
    g.tick();
    assert_eq!(count(&log, "quit"), 2);

    // 3. the update receiver is gone
    let dave = loaded(&mut g, "dave", 2);
    drop(dave.updates);
    g.broadcast_message("anyone there?");
    g.tick();
    assert_eq!(count(&log, "quit"), 3);

    // 4. spam kick (the 11th message within one tick)
    let mut erin = loaded(&mut g, "erin", 2);
    for _ in 0..11 {
        erin.send(ClientAction::Chat("x".into()));
    }
    g.tick();
    assert_eq!(disconnects(&erin.drain()), vec!["Kicked for spamming"]);
    assert_eq!(count(&log, "quit"), 4);
    assert_eq!(count(&log, "chat"), 10);

    // 5. update queue overflow
    let frank = loaded(&mut g, "frank", 2);
    let frank_index = g
        .players
        .iter()
        .position(|p| p.profile.name == "frank")
        .unwrap();
    for _ in 0..crate::session::UPDATES_CAPACITY + 10 {
        g.players[frank_index].send(ViewUpdate::SystemMessage("flood".into()));
    }
    g.tick();
    assert_eq!(count(&log, "quit"), 5);
    drop(frank);

    // 6. kicked through the API
    let mut gina = loaded(&mut g, "gina", 2);
    let uuid = gina.uuid;
    assert!(api(&mut g).kick(uuid, "go away"));
    // Kicked but not removed yet: still online until the quit event has fired.
    assert!(api(&mut g).player(uuid).is_some());
    assert!(api(&mut g).kick(uuid, "twice"));
    assert!(api(&mut g).send_message(uuid, "dropped"));
    g.tick();
    assert_eq!(disconnects(&gina.drain()), vec!["go away"]);
    assert_eq!(count(&log, "quit"), 6);
    assert!(api(&mut g).player(uuid).is_none());

    // 7. shutdown: only the one remaining player, and no quit event for it
    g.shutdown("stop");
    assert_eq!(count(&log, "quit"), 6);
    assert_eq!(count(&log, "shutdown:1"), 1);
    assert!(
        queryable.lock().unwrap().iter().all(|q| *q),
        "the player is still queryable while its quit event runs"
    );
    assert_eq!(g.players.len(), 0);
}

#[test]
fn verified_chat_only_keeps_the_proof_on_unchanged_uncancelled_text() {
    let (mut g, _) = scripted(|_, e| {
        if let Event::PlayerChat { message, cancelled, .. } = e {
            match message.as_str() {
                "cancel" => *cancelled = true,
                "original" => *message = "edited".into(),
                _ => {}
            }
        }
    });
    g.config.java_chat_packets = true;
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    let proof = crate::session::ChatProof(std::sync::Arc::new(123));
    for line in ["cancel", "original", "hello"] {
        a.send(ClientAction::VerifiedChat(line.into(), proof.clone()));
    }
    g.tick();
    for output in [a.drain(), b.drain()] {
        assert_eq!(messages(&output), vec!["<alice> edited"]);
        let signed: Vec<_> = output.iter().filter_map(|u| match u {
            ViewUpdate::PlayerChat { proof, message, .. } => Some((message.as_str(), proof.as_ref())),
            _ => None,
        }).collect();
        assert_eq!(signed, vec![("hello", Some(&proof))]);
    }
}

#[test]
fn chat_can_be_changed_cancelled_and_kicked_from() {
    let (mut g, log) = scripted(|api, e| {
        if let Event::PlayerChat {
            player,
            message,
            cancelled,
        } = e
        {
            match message.as_str() {
                "secret" => *cancelled = true,
                "rude" => {
                    assert!(api.kick(*player, "Language!"));
                }
                _ => *message = format!("[x] {message}"),
            }
        }
    });
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    a.send(ClientAction::Chat("hello".into()));
    a.send(ClientAction::Chat("secret".into()));
    g.tick();
    assert_eq!(messages(&b.drain()), vec!["<alice> [x] hello"]);
    assert_eq!(messages(&a.drain()), vec!["<alice> [x] hello"]);

    a.send(ClientAction::Chat("rude".into()));
    g.tick();
    assert_eq!(disconnects(&a.drain()), vec!["Language!"]);
    assert!(!messages(&b.drain()).iter().any(|m| m.contains("rude")));
    assert_eq!(count(&log, "quit"), 1);
}

#[test]
fn move_events_cancel_modify_and_skip_server_teleports() {
    let (mut g, log) = scripted(|api, e| {
        if let Event::PlayerMove {
            player,
            to,
            cancelled,
            ..
        } = e
        {
            if to.0.x > 13.0 {
                *cancelled = true;
            } else if to.0.x > 11.0 {
                to.0.x = 8.0;
            } else if to.0.x > 9.5 {
                // The extension moves the player itself during the event.
                assert!(api.teleport(*player, at(-5.0), to.1));
            }
        }
    });
    let spawn = g.config.spawn;
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    let ai = index_of(&g, &a);
    player_mut(&mut g, &b).position = Position { z: spawn.z + 2.0, ..spawn };
    g.players[ai].position = spawn;

    // Not fired when nothing changes, or only `on_ground` does.
    let before = count(&log, "move");
    a.send(ClientAction::Move {
        position: Some(spawn),
        rotation: None,
        on_ground: true,
    });
    a.send(ClientAction::Move {
        position: None,
        rotation: None,
        on_ground: false,
    });
    g.tick();
    assert_eq!(count(&log, "move"), before);
    assert!(
        !g.players[ai].on_ground,
        "the flag is not an event but is not lost either"
    );

    // Accepted unchanged: position applies, event fired once.
    a.mv(5.0);
    g.tick();
    assert_eq!(count(&log, "move"), before + 1);
    assert_eq!(g.players[ai].position.x, 5.0);
    assert!(teleports(&a.drain()).is_empty());

    // A rotation-only change counts.
    a.send(ClientAction::Move {
        position: None,
        rotation: Some(Rotation {
            yaw: 30.0,
            pitch: 0.0,
        }),
        on_ground: true,
    });
    g.tick();
    assert_eq!(count(&log, "move"), before + 2);
    assert_eq!(g.players[ai].rotation.yaw, 30.0);
    a.drain();
    b.drain();

    // Cancelled: stays, told to go back (once per tick), observers see nothing.
    a.mv(14.0);
    a.mv(14.5);
    g.tick();
    assert_eq!(g.players[ai].position.x, 5.0);
    assert_eq!(teleports(&a.drain()), vec![at(5.0)]);
    assert!(
        !b.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::EntityMove { .. }))
    );

    // Modified target: the player is moved there and told.
    g.players[ai].position = at(6.0);
    g.players[ai].synced.position = at(6.0);
    a.drain();
    let before = count(&log, "move");
    a.mv(12.0);
    g.tick();
    assert_eq!(count(&log, "move"), before + 1);
    assert_eq!(g.players[ai].position.x, 8.0);
    assert_eq!(teleports(&a.drain()), vec![at(8.0)]);
    g.tick();
    assert!(
        b.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::EntityMove { position, .. } if position.x == 8.0)),
        "observers see the corrected position"
    );

    // The extension teleports during the event: that wins, one event, no recursion.
    g.players[ai].position = at(7.0);
    a.mv(10.0);
    let before = count(&log, "move");
    g.tick();
    assert_eq!(count(&log, "move"), before + 1);
    assert_eq!(g.players[ai].position.x, -5.0);
    assert_eq!(teleports(&a.drain()), vec![at(-5.0)]);
}

#[test]
fn api_teleport_reaches_the_client_and_observers_without_an_event() {
    let (mut g, log) = scripted(|_, _| {});
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    let uuid = a.uuid;
    let before = count(&log, "move");
    assert!(api(&mut g).teleport(
        uuid,
        at(4.5),
        Rotation {
            yaw: 90.0,
            pitch: 0.0
        }
    ));
    assert!(!api(&mut g).teleport(Uuid::from_u128(999), at(1.0), look()));
    assert!(!api(&mut g).teleport(uuid, at(f64::NAN), look()));
    g.tick();
    assert_eq!(teleports(&a.drain()), vec![at(4.5)]);
    assert!(b.drain().iter().any(
        |u| matches!(u, ViewUpdate::EntityMove { position, rotation, .. }
            if position.x == 4.5 && rotation.yaw == 90.0)
    ));
    assert_eq!(count(&log, "move"), before);
    // Teleporting far away updates the chunk view on the next tick.
    assert!(api(&mut g).teleport(uuid, at(200.5), look()));
    g.tick();
    assert!(
        a.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::CenterChunk(_)))
    );
}

#[test]
fn block_break_can_be_cancelled_and_may_use_the_api() {
    let target = BlockPos::new(2, -61, 2);
    let other = BlockPos::new(5, -61, 5);
    let mut cancel = true;
    let (mut g, log) = scripted(move |api, e| {
        if let Event::BlockBreak { cancelled, pos, .. } = e {
            if cancel {
                *cancelled = true;
            } else {
                // During an event the core's changes fire no events.
                assert!(api.set_block(BlockPos::new(5, -61, 5), BlockState::AIR));
                assert_eq!(api.block(*pos), BlockState::GRASS_BLOCK);
            }
            cancel = !cancel;
        }
    });
    let mut c = creative(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 1),
    );
    c.drain();

    c.send(ClientAction::DigStart {
        pos: target,
        face: Face::Up,
    });
    g.tick();
    assert_eq!(
        g.block_at(target),
        Some(BlockState::GRASS_BLOCK),
        "cancelled: still there"
    );
    assert_eq!(
        block_changes(&c.drain()),
        vec![(target, BlockState::GRASS_BLOCK)],
        "resynced"
    );

    c.send(ClientAction::DigStart {
        pos: target,
        face: Face::Up,
    });
    g.tick();
    assert_eq!(g.block_at(target), Some(BlockState::AIR));
    assert_eq!(g.block_at(other), Some(BlockState::AIR));
    let changes = block_changes(&c.drain());
    assert!(changes.contains(&(target, BlockState::AIR)));
    assert!(changes.contains(&(other, BlockState::AIR)));
    assert_eq!(
        count(&log, "break"),
        2,
        "no event for the extension's own change"
    );
}

#[test]
fn block_place_can_be_cancelled_and_reports_the_target() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let e2 = Arc::clone(&events);
    let mut cancel = true;
    let (mut g, _log) = scripted(move |_, e| {
        if let Event::BlockPlace { cancelled, .. } = e {
            *cancelled = cancel;
            cancel = !cancel;
            e2.lock().unwrap().push(e.clone());
        }
    });
    let mut c = creative(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 1),
    );
    c.drain();
    let clicked = BlockPos::new(2, -61, 2);
    let target = BlockPos::new(2, -60, 2);

    clicks(&c, clicked, Face::Up);
    g.tick();
    assert_eq!(g.block_at(target), Some(BlockState::AIR));
    let updates = c.drain();
    assert!(block_changes(&updates).contains(&(target, BlockState::AIR)));
    assert!(
        set_slots(&updates)
            .iter()
            .any(|(slot, _)| *slot == Slot::Inventory(0)),
        "the held slot is corrected too"
    );

    clicks(&c, clicked, Face::Up);
    g.tick();
    assert_eq!(g.block_at(target), Some(stone()));
    assert!(block_changes(&c.drain()).contains(&(target, stone())));
    let seen = events.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(matches!(
        &seen[1],
        Event::BlockPlace { pos, state, replaced, hand: Hand::Main, .. }
            if *pos == target && *state == stone() && *replaced == BlockState::AIR
    ));
}

#[test]
fn commands_are_offered_to_the_extension_first() {
    let (mut g, log) = scripted(|api, e| {
        if let Event::Command {
            source,
            line,
            handled,
        } = e
            && line == "hi"
        {
            if let CommandSource::Player(p) = source {
                assert!(api.send_message(*p, "hello back"));
            }
            *handled = true;
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    c.send(ClientAction::Command("hi".into()));
    c.send(ClientAction::Command("nope".into()));
    c.send(ClientAction::Command("stop".into()));
    g.tick();
    assert_eq!(
        messages(&c.drain()),
        vec![
            "hello back",
            "Unknown command",
            "You do not have permission to use this command",
        ]
    );
    assert!(!g.shutdown_requested(), "non-op cannot run `stop`");
    assert_eq!(count(&log, "command:stop"), 1);

    g.console_command("hi");
    g.console_command("/whatever");
    assert!(!g.shutdown_requested());
    assert_eq!(count(&log, "command:hi"), 2);
    assert_eq!(count(&log, "command:whatever"), 1, "leading slash removed");
    g.console_command("   ");
    let commands = entries(&log)
        .iter()
        .filter(|e| e.starts_with("command:"))
        .count();
    assert_eq!(commands, 5, "a blank line is not a command");
}

#[test]
fn console_stop_shuts_down_unless_the_extension_handles_it() {
    let (mut g, _log) = scripted(|_, _| {});
    g.console_command("stop");
    assert!(g.shutdown_requested());

    let (mut g, log) = scripted(|_, e| {
        if let Event::Command { handled, .. } = e {
            *handled = true;
        }
    });
    g.console_command("stop");
    assert!(!g.shutdown_requested());
    assert_eq!(count(&log, "command:stop"), 1);

    // Without any extension the built-in still works, and unknown input is harmless.
    let mut g = game(2, 4);
    g.console_command("what?");
    assert!(!g.shutdown_requested());
    g.console_command("stop now");
    assert!(!g.shutdown_requested());
    g.console_command("stop");
    assert!(g.shutdown_requested());
}

#[test]
fn extension_can_request_shutdown() {
    let (mut g, _log) = scripted(|api, e| {
        if matches!(e, Event::Command { .. }) {
            api.request_shutdown();
        }
    });
    assert!(!g.shutdown_requested());
    g.console_command("anything");
    assert!(g.shutdown_requested());
}

#[test]
fn a_panicking_extension_is_disabled_and_the_game_goes_on() {
    let (mut g, log) = scripted(|_, e| {
        if let Event::PlayerChat { message, .. } = e
            && message == "boom"
        {
            panic!("scripted failure");
        }
    });
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    let ticks_before = count(&log, "tick");
    a.send(ClientAction::Chat("boom".into()));
    a.send(ClientAction::Chat("after".into()));
    g.tick();
    assert!(g.extension.is_none(), "disabled after the panic");
    // The event the extension died in is not cancelled; later events never reach it.
    assert_eq!(messages(&b.drain()), vec!["<alice> boom", "<alice> after"]);
    assert_eq!(count(&log, "chat"), 1);
    g.tick();
    assert_eq!(
        count(&log, "tick"),
        ticks_before + 1,
        "no tick call after the panic"
    );
    g.shutdown("end");
    assert_eq!(count(&log, "quit"), 0);
}

#[test]
fn api_reads_and_chunk_hygiene() {
    let (mut g, _log) = scripted(|_, _| {});
    let mut a = loaded(&mut g, "alice", 2);
    a.drain();
    let uuid = a.uuid;
    let ai = index_of(&g, &a);
    assert_eq!(api(&mut g).max_players(), 4);
    assert_eq!(api(&mut g).world_name(), "minecraft:overworld");
    assert_eq!(api(&mut g).world_spawn(), g.config.spawn);
    assert_eq!(api(&mut g).current_tick(), g.ticks);
    let snap = api(&mut g).player(uuid).unwrap();
    assert_eq!(snap.entity_id, g.players[ai].entity_id);
    assert_eq!(api(&mut g).online_players().len(), 1);
    assert!(api(&mut g).send_message(uuid, "psst"));
    assert!(!api(&mut g).send_message(Uuid::from_u128(u128::MAX), "psst"));
    api(&mut g).broadcast_message("all");
    assert_eq!(messages(&a.drain()), vec!["psst", "all"]);

    // Far chunk: loaded for the read, dropped at the end of the tick; edits are kept until
    // saved and are not shown to anybody.
    let far = BlockPos::new(1600, -61, 1600);
    let before = g.chunks.len();
    assert_ne!(api(&mut g).block(far), BlockState::AIR);
    assert_eq!(
        api(&mut g).block(BlockPos::new(0, 10_000, 0)),
        BlockState::AIR
    );
    assert!(!api(&mut g).set_block(BlockPos::new(0, 10_000, 0), BlockState::BEDROCK));
    assert!(api(&mut g).set_block(far, BlockState::AIR));
    assert_eq!(api(&mut g).block(far), BlockState::AIR);
    assert_eq!(g.chunks.len(), before + 1);
    // The changed chunk is written first, then dropped once clean.
    for _ in 0..6 {
        step(&mut g);
        if g.chunks.len() == before {
            break;
        }
    }
    assert_eq!(g.chunks.len(), before, "unviewed chunk dropped");
    assert!(block_changes(&a.drain()).is_empty());

    // In view: the viewer is told, light too when the column height changes.
    let near = BlockPos::new(3, -60, 3);
    assert!(api(&mut g).set_block(near, BlockState::BEDROCK));
    g.tick();
    let updates = a.drain();
    assert!(block_changes(&updates).contains(&(near, BlockState::BEDROCK)));
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::LightUpdate(_)))
    );
    assert_eq!(g.block_at(near), Some(BlockState::BEDROCK));
}

#[test]
fn the_builder_runs_the_extension_on_the_tick_thread() {
    use crate::Server;
    let threads = Arc::new(Mutex::new(Vec::new()));
    let t2 = Arc::clone(&threads);
    let (script, log) = script(move |api, e| {
        t2.lock().unwrap().push(thread_name());
        if let Event::Command { line, handled, .. } = e
            && line == "bye"
        {
            *handled = true;
            api.request_shutdown();
        }
    });
    let handle = Server::builder(CoreConfig::default())
        .extension(Box::new(script))
        .spawn();
    let (reply, rx) = oneshot::channel();
    handle.join(JoinRequest {
        address: None,
        profile: profile("zed", Uuid::from_u128(5)),
        view_distance: 2,
        reply,
    });
    let mut connection = rx.blocking_recv().unwrap().unwrap();
    // The first update is sent when the player has been added, just before `PlayerJoin`.
    assert!(matches!(
        connection.updates.blocking_recv(),
        Some(ViewUpdate::Join(_))
    ));
    assert!(handle.console_command("bye".into()));
    handle.wait();
    assert!(handle.is_finished());
    assert!(!handle.has_panicked());
    let log = entries(&log);
    assert_eq!(log[0], "start@composter-tick");
    let index = |what: &str| log.iter().position(|e| e == what).unwrap();
    assert!(index("login") < index("join"));
    assert!(index("join") < index("command:bye"));
    assert!(index("command:bye") < index("shutdown:1"));
    assert!(
        !log.iter().any(|e| e == "quit"),
        "no quit events at shutdown"
    );
    assert_eq!(index("shutdown:1"), log.len() - 1);
    assert!(
        threads.lock().unwrap().iter().all(|t| t == "composter-tick"),
        "every event ran on the tick thread"
    );
    let mut disconnected = false;
    while let Ok(update) = connection.updates.try_recv() {
        disconnected |= matches!(update, ViewUpdate::Disconnect { .. });
    }
    assert!(disconnected);
    assert!(!handle.console_command("late".into()) || handle.is_finished());
}

#[test]
fn console_stop_through_the_handle_stops_the_core() {
    use crate::Server;
    let handle = Server::builder(CoreConfig::default()).spawn();
    assert!(handle.console_command("/stop".into()));
    handle.wait();
    assert!(handle.is_finished());
}

#[test]
fn shutdown_without_the_extension_still_works() {
    let mut g = game(2, 4);
    let mut a = loaded(&mut g, "alice", 2);
    g.shutdown("bye");
    assert_eq!(disconnects(&a.drain()), vec!["bye"]);
    assert!(g.players.is_empty());
}

// =====================================================================================
// 1. Event firing
// =====================================================================================

#[test]
fn login_fires_inside_join_before_the_player_exists() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let (mut g, log) = scripted(move |api, e| {
        if let Event::PlayerLogin { profile, refuse } = e {
            assert!(refuse.is_none(), "starts as not refused");
            s2.lock().unwrap().push((
                profile.name.clone(),
                api.player(profile.uuid).is_some(),
                api.online_players().len(),
            ));
        }
    });
    let (reply, mut rx) = oneshot::channel();
    g.join(JoinRequest {
        address: None,
        profile: profile("alice", Uuid::from_u128(0x7000_0000_0000_0077)),
        view_distance: 2,
        reply,
    });
    // `join` itself fired the event, and the player does not exist yet.
    assert_eq!(*seen.lock().unwrap(), vec![("alice".to_string(), false, 0)]);
    assert_eq!(entries(&log)[1..], ["login"].map(String::from));
    assert!(g.players.is_empty());
    let _connection = rx.try_recv().unwrap().expect("accepted");
    assert!(g.chunks.wait_idle());
    g.apply_results();
    assert_eq!(
        entries(&log)[1..],
        ["login", "command_send", "join"].map(String::from)
    );

    // The second login sees the first player.
    let _b = join(&mut g, "bob", 2);
    assert_eq!(seen.lock().unwrap()[1], ("bob".to_string(), false, 1));
}

#[test]
fn a_refused_login_answers_refused_and_nothing_else_follows() {
    let (mut g, log) = scripted(|_, e| {
        if let Event::PlayerLogin { profile, refuse } = e
            && profile.name == "mallory"
        {
            *refuse = Some("You are banned".into());
        }
    });
    let mut watcher = loaded(&mut g, "watcher", 2);
    watcher.drain();
    let uuid = Uuid::from_u128(0x7000_0000_0000_0666);
    let result = try_join_as(&mut g, "mallory", uuid, 2);
    assert!(
        matches!(&result, Err(JoinError::Refused(m)) if m == "You are banned"),
        "{:?}",
        result.err()
    );
    assert_eq!(g.players.len(), 1);
    assert!(g.pending_joins.is_empty());
    settle(&mut g);
    assert!(messages(&watcher.drain()).is_empty());
    assert_eq!(count(&log, "login"), 2);
    assert_eq!(count(&log, "join"), 1);
    assert_eq!(count(&log, "quit"), 0);
    assert!(api(&mut g).player(uuid).is_none());

    // The identity is not stuck: the same uuid may log in under another name.
    let ok = try_join_as(&mut g, "mallory2", uuid, 2);
    assert!(ok.is_ok());
    assert_eq!(count(&log, "join"), 2);
}

#[test]
fn a_refused_login_does_not_take_a_slot() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::PlayerLogin { refuse, .. } = e {
            *refuse = Some("no".into());
        }
    });
    for n in 0..10u128 {
        assert!(matches!(
            try_join_as(&mut g, "x", Uuid::from_u128(n + 1), 2),
            Err(JoinError::Refused(_))
        ));
    }
    assert!(g.pending_joins.is_empty());
    assert_eq!(g.shared.player_count.load(Ordering::Relaxed), 0);
}

#[test]
fn interact_left_click_block_carries_pos_and_face_and_can_be_cancelled() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let cancel = Arc::new(AtomicBool::new(true));
    let c2 = Arc::clone(&cancel);
    let (mut g, log) = scripted(move |_, e| {
        let snap = e.clone();
        if let Event::PlayerInteract { cancelled, .. } = e {
            s2.lock().unwrap().push(snap);
            *cancelled = c2.load(Ordering::Relaxed);
        }
    });
    let mut c = creative(&mut g, "alice");
    c.drain();
    let target = BlockPos::new(2, -61, 3);
    c.send(ClientAction::DigStart {
        pos: target,
        face: Face::North,
    });
    g.tick();
    assert!(matches!(
        &seen.lock().unwrap()[0],
        Event::PlayerInteract {
            action: InteractAction::LeftClickBlock,
            hand: Hand::Main,
            pos: Some(p),
            face: Some(Face::North),
            ..
        } if *p == target
    ));
    assert_eq!(count(&log, "break"), 0, "cancelled click: no break event");
    assert_eq!(g.block_at(target), Some(BlockState::GRASS_BLOCK));
    assert_eq!(
        block_changes(&c.drain()),
        vec![(target, BlockState::GRASS_BLOCK)],
        "the client gets the true block back"
    );

    // Not cancelled: it breaks.
    cancel.store(false, Ordering::Relaxed);
    c.send(ClientAction::DigStart {
        pos: target,
        face: Face::North,
    });
    g.tick();
    assert_eq!(count(&log, "break"), 1);
    assert_eq!(g.block_at(target), Some(BlockState::AIR));
}

#[test]
fn interact_left_click_block_not_cancelled_breaks_after_the_interact_event() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = creative(&mut g, "alice");
    c.drain();
    let before = action_events(&log).len();
    let target = BlockPos::new(2, -61, 3);
    c.send(ClientAction::DigStart {
        pos: target,
        face: Face::Up,
    });
    g.tick();
    assert_eq!(g.block_at(target), Some(BlockState::AIR));
    assert_eq!(
        action_events(&log)[before..],
        ["interact:LeftClickBlock", "block_damage", "break"].map(String::from)
    );
}

#[test]
fn cancelled_dig_start_in_survival_starts_no_dig() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::PlayerInteract { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    let mut c = survival(&mut g, "alice");
    c.drain();
    let target = BlockPos::new(1, -61, 0);
    c.send(ClientAction::DigStart {
        pos: target,
        face: Face::Up,
    });
    run(&mut g, 60);
    c.send(ClientAction::DigFinish {
        pos: target,
        face: Face::Up,
    });
    g.tick();
    assert!(player(&g, &c).dig.is_none());
    assert_eq!(g.block_at(target), Some(BlockState::GRASS_BLOCK));
    assert!(g.items.is_empty());
}

#[test]
fn interact_swing_is_left_click_air_and_cancelling_hides_it_from_observers() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let mut cancel = true;
    let (mut g, _log) = scripted(move |_, e| {
        let snap = e.clone();
        if let Event::PlayerInteract {
            cancelled, action, ..
        } = e
        {
            s2.lock().unwrap().push(snap);
            assert_eq!(*action, InteractAction::LeftClickAir);
            *cancelled = cancel;
            cancel = !cancel;
        }
    });
    let a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    b.drain();
    a.send(ClientAction::SwingArm);
    g.tick();
    assert_eq!(swings(&b.drain()), 0, "cancelled swing is not shown");
    a.send(ClientAction::SwingArm);
    g.tick();
    assert_eq!(
        swings(&b.drain()),
        1,
        "a swing that is not cancelled is shown"
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(matches!(
        &seen[0],
        Event::PlayerInteract {
            action: InteractAction::LeftClickAir,
            hand: Hand::Main,
            pos: None,
            face: None,
            ..
        }
    ));
}

#[test]
fn interact_right_click_block_carries_hand_pos_face_and_cancel_suppresses_placement() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let (mut g, log) = scripted(move |_, e| {
        let snap = e.clone();
        if let Event::PlayerInteract {
            cancelled, action, ..
        } = e
            && *action == InteractAction::RightClickBlock
        {
            s2.lock().unwrap().push(snap);
            *cancelled = true;
        }
    });
    let mut c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(40),
        some_stack("minecraft:stone", 3),
    );
    c.drain();
    let clicked = BlockPos::new(2, -61, 2);
    let target = BlockPos::new(2, -60, 2);
    clicks(&c, clicked, Face::Up);
    c.send(ClientAction::UseItemOn {
        hand: Hand::Off,
        pos: clicked,
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    g.tick();
    let seen = seen.lock().unwrap();
    assert!(matches!(
        &seen[0],
        Event::PlayerInteract { hand: Hand::Main, pos: Some(p), face: Some(Face::Up), .. } if *p == clicked
    ));
    assert!(matches!(
        &seen[1],
        Event::PlayerInteract {
            hand: Hand::Off,
            ..
        }
    ));
    assert_eq!(count(&log, "place"), 0, "no placement was even attempted");
    assert_eq!(g.block_at(target), Some(BlockState::AIR));
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 5)
    );
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(40)),
        some_stack("minecraft:stone", 3)
    );
    let updates = c.drain();
    let changes = block_changes(&updates);
    assert!(changes.contains(&(clicked, BlockState::GRASS_BLOCK)));
    assert!(changes.contains(&(target, BlockState::AIR)));
    let slots = set_slots(&updates);
    assert!(slots.contains(&(Slot::Inventory(0), some_stack("minecraft:stone", 5))));
}

#[test]
fn interact_right_click_air_fires_with_hand_and_no_target() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let (mut g, _log) = scripted(move |_, e| {
        let snap = e.clone();
        if let Event::PlayerInteract { cancelled, .. } = e {
            s2.lock().unwrap().push(snap);
            *cancelled = true;
        }
    });
    let mut c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:bread", 2),
    );
    c.drain();
    c.send(ClientAction::UseItem { hand: Hand::Main });
    c.send(ClientAction::UseItem { hand: Hand::Off });
    g.tick();
    let seen = seen.lock().unwrap();
    assert!(matches!(
        &seen[0],
        Event::PlayerInteract {
            action: InteractAction::RightClickAir,
            hand: Hand::Main,
            pos: None,
            face: None,
            ..
        }
    ));
    assert!(matches!(
        &seen[1],
        Event::PlayerInteract {
            action: InteractAction::RightClickAir,
            hand: Hand::Off,
            ..
        }
    ));
    // Nothing is consumed or changed whatever the extension answers.
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:bread", 2)
    );
    assert!(set_slots(&c.drain()).is_empty());
}

#[test]
fn no_interact_events_for_a_client_that_has_not_loaded() {
    let (mut g, log) = scripted(|_, _| {});
    let c = join(&mut g, "alice", 2);
    c.send(ClientAction::SwingArm);
    c.send(ClientAction::UseItem { hand: Hand::Main });
    c.send(ClientAction::DigStart {
        pos: BlockPos::new(1, -61, 0),
        face: Face::Up,
    });
    clicks(&c, BlockPos::new(2, -61, 2), Face::Up);
    g.tick();
    assert_eq!(
        events(&log)
            .iter()
            .filter(|e| e.starts_with("interact"))
            .count(),
        1,
        "only the swing (it has no load check) reaches the extension"
    );
}

#[test]
fn block_break_drop_items_defaults_follow_the_game_mode_and_the_tool() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let (mut g, _log) = scripted(move |_, e| {
        if let Event::BlockBreak {
            drop_items,
            pos,
            state,
            player,
            ..
        } = e
        {
            s2.lock()
                .unwrap()
                .push((*pos, *state, *drop_items, *player));
        }
    });
    let c = survival(&mut g, "alice");
    // Survival, grass by hand: nothing special is needed to get the drop.
    let grass_pos = BlockPos::new(1, -61, 0);
    dig_survival(&mut g, &c, grass_pos, 40);
    assert_eq!(g.block_at(grass_pos), Some(BlockState::AIR));
    // Survival, stone by hand: broken but no drop by default.
    let stone_pos = BlockPos::new(1, -61, 1);
    g.set_block(stone_pos, stone());
    dig_survival(&mut g, &c, stone_pos, 400);
    assert_eq!(g.block_at(stone_pos), Some(BlockState::AIR));
    // Survival, stone with an iron pickaxe: drops.
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:iron_pickaxe", 1),
    );
    let stone2 = BlockPos::new(1, -61, 2);
    g.set_block(stone2, stone());
    dig_survival(&mut g, &c, stone2, 40);
    assert_eq!(g.block_at(stone2), Some(BlockState::AIR));
    // Creative: never by default.
    set_mode(&mut g, &c, GameMode::Creative);
    let creative_pos = BlockPos::new(2, -61, 0);
    c.send(ClientAction::DigStart {
        pos: creative_pos,
        face: Face::Up,
    });
    g.tick();
    assert_eq!(g.block_at(creative_pos), Some(BlockState::AIR));

    let seen = seen.lock().unwrap();
    let flags: Vec<(BlockPos, bool)> = seen.iter().map(|s| (s.0, s.2)).collect();
    assert_eq!(
        flags,
        vec![
            (grass_pos, true),
            (stone_pos, false),
            (stone2, true),
            (creative_pos, false)
        ]
    );
    assert_eq!(seen[0].1, BlockState::GRASS_BLOCK);
    assert_eq!(seen[1].1, stone());
    assert!(seen.iter().all(|s| s.3 == c.uuid));
}

#[test]
fn block_break_drop_items_set_by_the_extension_decides_the_drops() {
    let want = Arc::new(AtomicU32::new(0)); // 0: leave, 1: force true, 2: force false
    let w2 = Arc::clone(&want);
    let (mut g, _log) = scripted(move |_, e| {
        if let Event::BlockBreak { drop_items, .. } = e {
            match w2.load(Ordering::Relaxed) {
                1 => *drop_items = true,
                2 => *drop_items = false,
                _ => {}
            }
        }
    });
    let c = survival(&mut g, "alice");
    // Survival grass, drops turned off: broken, no item.
    want.store(2, Ordering::Relaxed);
    let a = BlockPos::new(1, -61, 0);
    dig_survival(&mut g, &c, a, 40);
    assert_eq!(g.block_at(a), Some(BlockState::AIR));
    assert!(g.items.is_empty(), "drops were switched off");

    // Creative, drops turned on: an item appears.
    set_mode(&mut g, &c, GameMode::Creative);
    want.store(1, Ordering::Relaxed);
    let b = BlockPos::new(2, -61, 0);
    c.send(ClientAction::DigStart {
        pos: b,
        face: Face::Up,
    });
    g.tick();
    assert_eq!(g.block_at(b), Some(BlockState::AIR));
    assert_eq!(g.items.len(), 1);
    let item = g.items.values().next().unwrap();
    assert_eq!(item.stack.item, item_id("minecraft:dirt"));
    assert_eq!(item.stack.count, 1);

    // Survival stone by hand, forced on: it drops although the tool is wrong.
    set_mode(&mut g, &c, GameMode::Survival);
    let s = BlockPos::new(1, -61, 1);
    g.set_block(s, stone());
    dig_survival(&mut g, &c, s, 400);
    assert_eq!(g.block_at(s), Some(BlockState::AIR));
    assert_eq!(g.items.len(), 2);
    assert!(
        g.items
            .values()
            .any(|i| i.stack.item == item_id("minecraft:cobblestone"))
    );
}

#[test]
fn block_break_cancel_resyncs_and_keeps_block_and_drops() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::BlockBreak { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    let mut c = survival(&mut g, "alice");
    c.drain();
    let pos = BlockPos::new(1, -61, 0);
    dig_survival(&mut g, &c, pos, 40);
    assert_eq!(g.block_at(pos), Some(BlockState::GRASS_BLOCK));
    assert!(g.items.is_empty());
    assert!(
        block_changes(&c.drain()).contains(&(pos, BlockState::GRASS_BLOCK)),
        "the client is told the block is still there"
    );
}

#[test]
fn block_place_event_carries_the_real_replaced_state_and_the_hand() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let (mut g, _log) = scripted(move |_, e| {
        if matches!(e, Event::BlockPlace { .. }) {
            s2.lock().unwrap().push(e.clone());
        }
    });
    let c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(40),
        some_stack("minecraft:stone", 3),
    );
    let clicked = BlockPos::new(2, -61, 2);
    let target = BlockPos::new(2, -60, 2);
    // A replaceable block lies where the stone goes.
    let plant = composter_data::blocks::default_state("minecraft:short_grass").unwrap();
    assert!(composter_data::blocks::is_replaceable(plant));
    g.set_block(target, plant);

    clicks(&c, clicked, Face::Up);
    g.tick();
    assert_eq!(g.block_at(target), Some(stone()));
    // The off hand places next to the first block.
    let clicked2 = BlockPos::new(4, -61, 2);
    c.send(ClientAction::UseItemOn {
        hand: Hand::Off,
        pos: clicked2,
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    g.tick();
    assert_eq!(g.block_at(BlockPos::new(4, -60, 2)), Some(stone()));
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 4)
    );
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(40)),
        some_stack("minecraft:stone", 2)
    );

    let seen = seen.lock().unwrap();
    assert!(matches!(
        &seen[0],
        Event::BlockPlace { pos, state, replaced, hand: Hand::Main, player, .. }
            if *pos == target && *state == stone() && *replaced == plant && *player == c.uuid
    ));
    assert!(matches!(
        &seen[1],
        Event::BlockPlace { pos, replaced, hand: Hand::Off, .. }
            if *pos == BlockPos::new(4, -60, 2) && *replaced == BlockState::AIR
    ));
}

#[test]
fn block_place_state_changed_by_the_extension_is_what_gets_placed() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::BlockPlace { state, .. } = e {
            *state = BlockState::BEDROCK;
        }
    });
    let mut c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.drain();
    let target = BlockPos::new(2, -60, 2);
    clicks(&c, BlockPos::new(2, -61, 2), Face::Up);
    g.tick();
    assert_eq!(g.block_at(target), Some(BlockState::BEDROCK));
    assert!(block_changes(&c.drain()).contains(&(target, BlockState::BEDROCK)));
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 4),
        "the held item is consumed all the same"
    );
}

#[test]
fn block_place_with_an_invalid_state_from_the_extension_is_refused_and_resynced() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::BlockPlace { state, .. } = e {
            *state = BlockState(composter_data::blocks::STATE_COUNT);
        }
    });
    let mut c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.drain();
    let target = BlockPos::new(2, -60, 2);
    clicks(&c, BlockPos::new(2, -61, 2), Face::Up);
    g.tick();
    assert_eq!(g.block_at(target), Some(BlockState::AIR));
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 5)
    );
    assert!(block_changes(&c.drain()).contains(&(target, BlockState::AIR)));
}

#[test]
fn block_place_cancel_keeps_the_item_in_survival() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::BlockPlace { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    let mut c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.drain();
    clicks(&c, BlockPos::new(2, -61, 2), Face::Up);
    g.tick();
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 5)
    );
    assert_eq!(g.block_at(BlockPos::new(2, -60, 2)), Some(BlockState::AIR));
    let updates = c.drain();
    assert!(set_slots(&updates).contains(&(Slot::Inventory(0), some_stack("minecraft:stone", 5))));
}

#[test]
fn item_spawn_can_be_cancelled_for_a_block_drop() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let (mut g, _log) = scripted(move |_, e| {
        if let Event::ItemSpawn {
            stack,
            position,
            cancelled,
        } = e
        {
            s2.lock().unwrap().push((stack.clone(), *position));
            *cancelled = true;
        }
    });
    let c = survival(&mut g, "alice");
    let pos = BlockPos::new(1, -61, 0);
    dig_survival(&mut g, &c, pos, 40);
    assert_eq!(
        g.block_at(pos),
        Some(BlockState::AIR),
        "the block still breaks"
    );
    assert!(g.items.is_empty(), "no entity");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, stack("minecraft:dirt", 1));
    // The drop appears near the broken block.
    assert!((seen[0].1.x - 1.5).abs() <= 0.3 && (seen[0].1.z - 0.5).abs() <= 0.3);
}

#[test]
fn item_spawn_position_can_be_moved() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::ItemSpawn { position, .. } = e {
            *position = pos3(7.5, -59.0, 7.5);
        }
    });
    let c = survival(&mut g, "alice");
    dig_survival(&mut g, &c, BlockPos::new(1, -61, 0), 40);
    assert_eq!(g.items.len(), 1);
    let item = g.items.values().next().unwrap();
    // Spawned there; it has moved a little by the end of the tick (it falls).
    assert!((item.position.x - 7.5).abs() < 0.3 && (item.position.z - 7.5).abs() < 0.3);
    assert!((item.position.y + 59.0).abs() < 0.5);
}

#[test]
fn item_spawn_with_a_non_finite_position_keeps_the_original_one() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::ItemSpawn { position, .. } = e {
            position.x = f64::NAN;
        }
    });
    let c = survival(&mut g, "alice");
    dig_survival(&mut g, &c, BlockPos::new(1, -61, 0), 40);
    assert_eq!(g.items.len(), 1);
    let item = g.items.values().next().unwrap();
    assert!(item.position.x.is_finite());
}

#[test]
fn player_drop_item_event_has_the_thrown_part_and_cancel_keeps_the_items() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let mut cancel = true;
    let (mut g, log) = scripted(move |_, e| {
        if let Event::PlayerDropItem {
            stack, cancelled, ..
        } = e
        {
            s2.lock().unwrap().push(stack.clone());
            *cancelled = cancel;
        }
        if matches!(e, Event::InventoryAction { .. }) {
            // Cancel only the first throw.
        }
        if matches!(e, Event::PlayerDropItem { .. }) {
            cancel = false;
        }
    });
    let mut c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.drain();
    let before = action_events(&log).len();
    c.send(ClientAction::DropItems {
        from: Slot::Inventory(0),
        count: 2,
    });
    g.tick();
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 5)
    );
    assert!(g.items.is_empty());
    assert!(
        set_slots(&c.drain()).contains(&(Slot::Inventory(0), some_stack("minecraft:stone", 5))),
        "the slot is resynced"
    );
    // Second attempt goes through.
    c.send(ClientAction::DropItems {
        from: Slot::Inventory(0),
        count: 2,
    });
    g.tick();
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 3)
    );
    assert_eq!(g.items.len(), 1);
    assert_eq!(
        g.items.values().next().unwrap().stack,
        stack("minecraft:stone", 2)
    );
    assert_eq!(
        *seen.lock().unwrap(),
        vec![stack("minecraft:stone", 2), stack("minecraft:stone", 2)]
    );
    // The inventory event came first, then the drop event.
    assert_eq!(
        action_events(&log)[before..],
        [
            "inventory",
            "drop",
            "inventory",
            "drop",
            "stat_increment",
            "stat_increment"
        ]
        .map(String::from)
    );
}

#[test]
fn creative_drop_fires_player_drop_item_and_cancel_throws_nothing() {
    let (mut g, log) = scripted(|_, e| {
        if let Event::PlayerDropItem { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    let c = creative(&mut g, "alice");
    c.send(ClientAction::CreativeDrop(stack("minecraft:diamond", 3)));
    g.tick();
    assert_eq!(count(&log, "drop"), 1);
    assert!(g.items.is_empty());
}

#[test]
fn player_pickup_item_event_carries_the_part_that_fits_and_cancel_leaves_the_entity() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let (mut g, _log) = scripted(move |_, e| {
        if let Event::PlayerPickupItem {
            entity_id,
            stack,
            cancelled,
            ..
        } = e
        {
            s2.lock().unwrap().push((*entity_id, stack.clone()));
            *cancelled = true;
        }
    });
    let mut c = survival(&mut g, "alice");
    // Only 3 stone fit: 35 slots of dirt, one slot with 61 stone.
    for s in 0..35u8 {
        give(
            &mut g,
            &c,
            Slot::Inventory(s),
            some_stack("minecraft:dirt", 64),
        );
    }
    give(
        &mut g,
        &c,
        Slot::Inventory(35),
        some_stack("minecraft:stone", 61),
    );
    c.drain();
    let id = api(&mut g)
        .spawn_item(at(0.5), stack("minecraft:stone", 5), Velocity::default())
        .unwrap();
    run(&mut g, 20);
    {
        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty());
        assert_eq!(seen[0], (id, stack("minecraft:stone", 3)));
    }
    assert!(g.items.contains_key(&id), "cancelled: the entity stays");
    assert_eq!(g.items[&id].stack.count, 5);
    assert_eq!(total_of(&g, &c, "minecraft:stone"), 66);
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::ItemPickup { .. })),
        "no pickup animation"
    );
}

#[test]
fn player_pickup_item_not_cancelled_picks_up_the_announced_part() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = survival(&mut g, "alice");
    for s in 0..35u8 {
        give(
            &mut g,
            &c,
            Slot::Inventory(s),
            some_stack("minecraft:dirt", 64),
        );
    }
    give(
        &mut g,
        &c,
        Slot::Inventory(35),
        some_stack("minecraft:stone", 61),
    );
    c.drain();
    let id = api(&mut g)
        .spawn_item(at(0.5), stack("minecraft:stone", 5), Velocity::default())
        .unwrap();
    run(&mut g, 20);
    assert!(count(&log, "pickup") >= 1);
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(35)),
        some_stack("minecraft:stone", 64)
    );
    assert_eq!(g.items[&id].stack.count, 2, "the rest stays in the world");
    assert_eq!(total_of(&g, &c, "minecraft:stone"), 66);
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::ItemPickup { count: 3, .. }))
    );
}

#[test]
fn held_slot_event_cancel_resyncs_the_truth() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let (mut g, _log) = scripted(move |_, e| {
        if let Event::PlayerHeldSlot {
            from,
            to,
            cancelled,
            ..
        } = e
        {
            s2.lock().unwrap().push((*from, *to));
            *cancelled = *to == 3;
        }
    });
    let mut c = survival(&mut g, "alice");
    c.drain();
    c.send(ClientAction::SetHeldSlot(3));
    g.tick();
    assert_eq!(player(&g, &c).held, 0);
    assert_eq!(held_slots(&c.drain()), vec![0], "told the real selection");
    c.send(ClientAction::SetHeldSlot(4));
    g.tick();
    assert_eq!(player(&g, &c).held, 4);
    assert!(held_slots(&c.drain()).is_empty(), "accepted silently");
    assert_eq!(*seen.lock().unwrap(), vec![(0, 3), (4 - 4, 4)]);
}

#[test]
fn held_slot_set_by_the_extension_during_the_event_wins() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::PlayerHeldSlot { player, .. } = e {
            assert!(api.set_held_slot(*player, 7));
        }
    });
    let mut c = survival(&mut g, "alice");
    c.drain();
    c.send(ClientAction::SetHeldSlot(2));
    g.tick();
    assert_eq!(player(&g, &c).held, 7);
    let slots = held_slots(&c.drain());
    assert!(
        !slots.is_empty() && slots.iter().all(|s| *s == 7),
        "{slots:?}"
    );
}

#[test]
fn invalid_or_unchanged_held_slot_requests_fire_no_event() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = survival(&mut g, "alice");
    c.drain();
    c.send(ClientAction::SetHeldSlot(0));
    c.send(ClientAction::SetHeldSlot(9));
    c.send(ClientAction::SetHeldSlot(255));
    g.tick();
    assert_eq!(count(&log, "held"), 0);
    assert_eq!(
        held_slots(&c.drain()),
        vec![0, 0],
        "invalid requests are corrected"
    );
}

#[test]
fn inventory_action_cancel_resyncs_the_named_slots_and_fires_before_any_change() {
    let at_event = Arc::new(Mutex::new(Vec::new()));
    let a2 = Arc::clone(&at_event);
    let (mut g, _log) = scripted(move |api, e| {
        if let Event::InventoryAction {
            player,
            op,
            cancelled,
        } = e
        {
            a2.lock()
                .unwrap()
                .push((op.clone(), api.inventory(*player).unwrap()));
            *cancelled = true;
        }
    });
    let mut c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(2),
        some_stack("minecraft:dirt", 2),
    );
    c.drain();
    let before = inv(&g, &c);

    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Inventory(1),
        count: 2,
    });
    g.tick();
    assert_eq!(inv(&g, &c), before);
    let slots = set_slots(&c.drain());
    assert!(slots.contains(&(Slot::Inventory(0), some_stack("minecraft:stone", 5))));
    assert!(slots.contains(&(Slot::Inventory(1), None)));

    c.send(ClientAction::SwapItems {
        a: Slot::Inventory(0),
        b: Slot::Inventory(2),
    });
    g.tick();
    assert_eq!(inv(&g, &c), before);
    let slots = set_slots(&c.drain());
    assert!(slots.contains(&(Slot::Inventory(0), some_stack("minecraft:stone", 5))));
    assert!(slots.contains(&(Slot::Inventory(2), some_stack("minecraft:dirt", 2))));

    c.send(ClientAction::DropItems {
        from: Slot::Inventory(0),
        count: 1,
    });
    g.tick();
    assert_eq!(inv(&g, &c), before);
    assert!(g.items.is_empty());
    assert!(
        set_slots(&c.drain()).contains(&(Slot::Inventory(0), some_stack("minecraft:stone", 5)))
    );

    let seen = at_event.lock().unwrap();
    assert_eq!(seen.len(), 3);
    for (_, snapshot) in seen.iter() {
        assert_eq!(*snapshot, before, "the event comes before anything changed");
    }
    assert_eq!(
        seen[0].0,
        InventoryOp::Move {
            from: Slot::Inventory(0),
            to: Slot::Inventory(1),
            count: 2
        }
    );
    assert_eq!(
        seen[1].0,
        InventoryOp::Swap {
            a: Slot::Inventory(0),
            b: Slot::Inventory(2)
        }
    );
    assert_eq!(
        seen[2].0,
        InventoryOp::Drop {
            from: Slot::Inventory(0),
            count: 1
        }
    );
}

#[test]
fn inventory_action_creative_set_and_craft_can_be_cancelled() {
    let ops = Arc::new(Mutex::new(Vec::new()));
    let o2 = Arc::clone(&ops);
    let (mut g, _log) = scripted(move |_, e| {
        if let Event::InventoryAction { op, cancelled, .. } = e {
            o2.lock().unwrap().push(op.clone());
            *cancelled = true;
        }
    });
    let mut c = creative(&mut g, "alice");
    c.drain();
    c.send(ClientAction::CreativeSetSlot {
        slot: Slot::Inventory(2),
        item: some_stack("minecraft:diamond", 3),
    });
    g.tick();
    assert_eq!(slot_of(&g, &c, Slot::Inventory(2)), None);
    assert!(set_slots(&c.drain()).contains(&(Slot::Inventory(2), None)));

    give(
        &mut g,
        &c,
        Slot::Craft(0),
        some_stack("minecraft:oak_log", 1),
    );
    c.drain();
    c.send(ClientAction::Craft { times: 1, to: None });
    g.tick();
    assert_eq!(
        slot_of(&g, &c, Slot::Craft(0)),
        some_stack("minecraft:oak_log", 1)
    );
    assert_eq!(total_of(&g, &c, "minecraft:oak_planks"), 0);
    let ops = ops.lock().unwrap();
    assert_eq!(
        ops[0],
        InventoryOp::CreativeSet {
            slot: Slot::Inventory(2),
            item: some_stack("minecraft:diamond", 3)
        }
    );
    assert!(matches!(
        &ops[1],
        InventoryOp::Craft { times: 1, to: None, result } if result.item == item_id("minecraft:oak_planks") && result.count == 4
    ));
}

#[test]
fn inventory_action_not_cancelled_is_applied_after_the_event() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.drain();
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Inventory(1),
        count: 2,
    });
    g.tick();
    assert_eq!(count(&log, "inventory"), 1);
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 3)
    );
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(1)),
        some_stack("minecraft:stone", 2)
    );
}

#[test]
fn inventory_action_is_not_fired_for_actions_the_core_rejects_anyway() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = survival(&mut g, "alice");
    c.drain();
    // Empty source, same slot, count 0, a slot that does not exist.
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Inventory(1),
        count: 1,
    });
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Inventory(0),
        count: 1,
    });
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Inventory(60),
        count: 1,
    });
    c.send(ClientAction::DropItems {
        from: Slot::Inventory(0),
        count: 0,
    });
    g.tick();
    assert_eq!(count(&log, "inventory"), 0);
}

#[test]
fn sneak_and_sprint_events_fire_before_the_change_and_only_on_a_real_change() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let (mut g, log) = scripted(move |api, e| match e {
        Event::PlayerToggleSneak { player, sneaking } => {
            let p = api.player(*player).unwrap();
            s2.lock()
                .unwrap()
                .push(format!("sneak {sneaking} was {}", p.sneaking));
        }
        Event::PlayerToggleSprint { player, sprinting } => {
            let p = api.player(*player).unwrap();
            s2.lock()
                .unwrap()
                .push(format!("sprint {sprinting} was {}", p.sprinting));
        }
        _ => {}
    });
    let c = survival(&mut g, "alice");
    c.send(ClientAction::SetSneaking(true));
    c.send(ClientAction::SetSneaking(true));
    c.send(ClientAction::SetSprinting(true));
    c.send(ClientAction::SetSneaking(false));
    c.send(ClientAction::SetSprinting(false));
    c.send(ClientAction::SetSprinting(false));
    g.tick();
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            "sneak true was false",
            "sprint true was false",
            "sneak false was true",
            "sprint false was true"
        ]
    );
    assert_eq!(count(&log, "sneak:true"), 1);
    assert!(!player(&g, &c).sneaking && !player(&g, &c).sprinting);
}

#[test]
fn a_kicked_player_toggles_nothing() {
    let (mut g, log) = scripted(|api, e| {
        if let Event::PlayerChat { player, .. } = e {
            api.kick(*player, "bye");
        }
    });
    let c = survival(&mut g, "alice");
    c.send(ClientAction::Chat("x".into()));
    c.send(ClientAction::SetSneaking(true));
    c.send(ClientAction::SetSprinting(true));
    g.tick();
    assert_eq!(count(&log, "sneak:true"), 0);
    assert_eq!(count(&log, "sprint:true"), 0);
}

// ---- no recursion ----

#[test]
fn the_extensions_own_changes_inside_a_handler_fire_no_events() {
    let results = Arc::new(Mutex::new(Vec::new()));
    let r2 = Arc::clone(&results);
    let (mut g, log) = scripted(move |api, e| {
        if let Event::BlockBreak { player, pos, .. } = e {
            let mut r = r2.lock().unwrap();
            r.push(api.set_slot(
                *player,
                Slot::Inventory(5),
                Some(stack("minecraft:diamond", 2)),
            ));
            r.push(api.give_item(*player, stack("minecraft:stone", 3)) == Some(0));
            r.push(api.set_block(BlockPos::new(pos.x, pos.y + 3, pos.z), stone()));
            r.push(
                api.spawn_item(
                    pos3(4.5, -59.0, 4.5),
                    stack("minecraft:dirt", 1),
                    Velocity::default(),
                )
                .is_some(),
            );
            r.push(api.teleport(*player, at(1.5), look()));
        }
    });
    let c = survival(&mut g, "alice");
    // The held item stays the same kind, or the break itself would be refused.
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 1),
    );
    let pos = BlockPos::new(1, -61, 0);
    dig_survival(&mut g, &c, pos, 40);
    assert!(
        results.lock().unwrap().iter().all(|r| *r),
        "{:?}",
        results.lock().unwrap()
    );
    // The only events are the click, the break and the drop of the break.
    let evs = events(&log);
    for forbidden in ["inventory", "place", "held", "move", "pickup", "game_mode"] {
        assert!(
            !evs.iter().any(|e| e == forbidden),
            "{forbidden} fired: {evs:?}"
        );
    }
    assert_eq!(count(&log, "break"), 1);
    assert_eq!(
        count(&log, "item_spawn"),
        1,
        "only the block's own drop, not the extension's spawn_item"
    );
}

#[test]
fn core_api_calls_outside_a_handler_fire_no_events_either() {
    let (mut g, log) = scripted(|_, _| {});
    let c = survival(&mut g, "alice");
    let before = entries(&log).len();
    let u = c.uuid;
    assert!(api(&mut g).set_slot(u, Slot::Inventory(0), some_stack("minecraft:stone", 1)));
    assert_eq!(
        api(&mut g).give_item(u, stack("minecraft:dirt", 1)),
        Some(0)
    );
    assert!(api(&mut g).set_held_slot(u, 1));
    assert!(api(&mut g).set_block(BlockPos::new(2, -60, 2), stone()));
    assert!(
        api(&mut g)
            .spawn_item(
                pos3(6.5, -59.0, 6.5),
                stack("minecraft:dirt", 1),
                Velocity::default()
            )
            .is_some()
    );
    assert!(api(&mut g).teleport(u, at(2.5), look()));
    assert!(api(&mut g).set_game_mode(u, GameMode::Creative));
    assert!(api(&mut g).kick(u, "bye"));
    assert_eq!(
        entries(&log).len(),
        before,
        "nothing reached the extension: {:?}",
        &entries(&log)[before..]
    );
}

// =====================================================================================
// 2. Re-validation after an event
// =====================================================================================

#[test]
fn break_is_not_applied_when_the_extension_replaced_the_block() {
    let target = BlockPos::new(2, -61, 2);
    let (mut g, _log) = scripted(move |api, e| {
        if matches!(e, Event::BlockBreak { .. }) {
            assert!(api.set_block(target, BlockState::BEDROCK));
        }
    });
    let mut c = creative(&mut g, "alice");
    c.drain();
    c.send(ClientAction::DigStart {
        pos: target,
        face: Face::Up,
    });
    g.tick();
    assert_eq!(
        g.block_at(target),
        Some(BlockState::BEDROCK),
        "the extension's block stays"
    );
    assert!(g.items.is_empty());
    let changes = block_changes(&c.drain());
    assert_eq!(
        changes.last(),
        Some(&(target, BlockState::BEDROCK)),
        "the client ends up with the true state"
    );
}

#[test]
fn break_by_a_player_the_extension_kicked_is_not_applied() {
    let target = BlockPos::new(2, -61, 2);
    let (mut g, log) = scripted(|api, e| {
        if let Event::BlockBreak { player, .. } = e {
            api.kick(*player, "no digging");
        }
    });
    let mut c = creative(&mut g, "alice");
    c.drain();
    c.send(ClientAction::DigStart {
        pos: target,
        face: Face::Up,
    });
    g.tick();
    assert_eq!(api(&mut g).block(target), BlockState::GRASS_BLOCK);
    assert!(g.items.is_empty());
    assert_eq!(disconnects(&c.drain()), vec!["no digging"]);
    assert_eq!(count(&log, "quit"), 1);
    assert!(g.players.is_empty());
}

#[test]
fn break_follows_the_extension_changing_the_game_mode_the_tool_or_the_position() {
    let target = BlockPos::new(2, -61, 2);
    let phase = Arc::new(AtomicU32::new(0));
    let p2 = Arc::clone(&phase);
    let (mut g, _log) = scripted(move |api, e| {
        if let Event::BlockBreak { player, .. } = e {
            match p2.load(Ordering::Relaxed) {
                0 => {
                    assert!(api.set_game_mode(*player, GameMode::Adventure));
                }
                1 => {
                    assert!(api.set_slot(*player, Slot::Inventory(0), None));
                }
                _ => {
                    assert!(api.teleport(*player, at(60.5), look()));
                }
            }
        }
    });
    let mut c = creative(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:iron_pickaxe", 1),
    );
    c.drain();
    for n in 0..3 {
        phase.store(n, Ordering::Relaxed);
        assert!(api(&mut g).set_block(target, BlockState::GRASS_BLOCK));
        set_mode(&mut g, &c, GameMode::Creative);
        give(
            &mut g,
            &c,
            Slot::Inventory(0),
            some_stack("minecraft:iron_pickaxe", 1),
        );
        let i = index_of(&g, &c);
        g.players[i].position = at(0.5);
        g.players[i].synced.position = at(0.5);
        c.drain();
        c.send(ClientAction::DigStart {
            pos: target,
            face: Face::Up,
        });
        g.tick();
        if n == 1 {
            // Changing the held item inside the event does not cancel the break.
            assert_eq!(
                api(&mut g).block(target),
                BlockState::AIR,
                "phase {n}: a changed tool does not stop the break"
            );
            continue;
        }
        assert_eq!(
            api(&mut g).block(target),
            BlockState::GRASS_BLOCK,
            "phase {n}: the original break is not applied"
        );
        assert!(g.items.is_empty(), "phase {n}");
        assert!(
            block_changes(&c.drain()).contains(&(target, BlockState::GRASS_BLOCK)),
            "phase {n}: client resynced"
        );
    }
}

#[test]
fn place_is_not_applied_when_the_extension_emptied_the_held_stack() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::BlockPlace { player, .. } = e {
            assert!(api.set_slot(*player, Slot::Inventory(0), None));
        }
    });
    let mut c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.drain();
    let target = BlockPos::new(2, -60, 2);
    clicks(&c, BlockPos::new(2, -61, 2), Face::Up);
    g.tick();
    assert_eq!(
        g.block_at(target),
        Some(BlockState::AIR),
        "no block from nothing"
    );
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), None);
    assert_eq!(total_of(&g, &c, "minecraft:stone"), 0, "nothing duplicated");
    let updates = c.drain();
    assert!(block_changes(&updates).contains(&(target, BlockState::AIR)));
    assert!(set_slots(&updates).contains(&(Slot::Inventory(0), None)));
}

#[test]
fn place_is_not_applied_when_the_extension_swapped_the_held_item() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::BlockPlace { player, .. } = e {
            assert!(api.set_slot(
                *player,
                Slot::Inventory(0),
                Some(stack("minecraft:dirt", 7))
            ));
        }
    });
    let c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    clicks(&c, BlockPos::new(2, -61, 2), Face::Up);
    g.tick();
    assert_eq!(g.block_at(BlockPos::new(2, -60, 2)), Some(BlockState::AIR));
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:dirt", 7)
    );
}

#[test]
fn place_uses_the_stack_the_extension_left_when_only_the_count_changed() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::BlockPlace { player, .. } = e {
            assert!(api.set_slot(
                *player,
                Slot::Inventory(0),
                Some(stack("minecraft:stone", 20))
            ));
        }
    });
    let c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    clicks(&c, BlockPos::new(2, -61, 2), Face::Up);
    g.tick();
    assert_eq!(g.block_at(BlockPos::new(2, -60, 2)), Some(stone()));
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 19)
    );
}

#[test]
fn place_is_not_applied_when_the_extension_filled_the_target() {
    let target = BlockPos::new(2, -60, 2);
    let (mut g, _log) = scripted(move |api, e| {
        if matches!(e, Event::BlockPlace { .. }) {
            assert!(api.set_block(target, BlockState::DIRT));
        }
    });
    let mut c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.drain();
    clicks(&c, BlockPos::new(2, -61, 2), Face::Up);
    g.tick();
    assert_eq!(
        g.block_at(target),
        Some(BlockState::DIRT),
        "the extension's block survives"
    );
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 5),
        "nothing consumed"
    );
    assert!(block_changes(&c.drain()).contains(&(target, BlockState::DIRT)));
}

#[test]
fn place_is_not_applied_when_the_extension_moved_the_player_or_changed_its_mode() {
    let target = BlockPos::new(2, -60, 2);
    let phase = Arc::new(AtomicU32::new(0));
    let p2 = Arc::clone(&phase);
    let (mut g, _log) = scripted(move |api, e| {
        if let Event::BlockPlace { player, .. } = e {
            if p2.load(Ordering::Relaxed) == 0 {
                // Into the target block: the placed block would overlap the body.
                assert!(api.teleport(*player, pos3(2.5, -60.0, 2.5), look()));
            } else {
                assert!(api.set_game_mode(*player, GameMode::Adventure));
            }
        }
    });
    let c = survival(&mut g, "alice");
    for n in 0..2 {
        phase.store(n, Ordering::Relaxed);
        set_mode(&mut g, &c, GameMode::Survival);
        let i = index_of(&g, &c);
        g.players[i].position = at(0.5);
        g.players[i].synced.position = at(0.5);
        give(
            &mut g,
            &c,
            Slot::Inventory(0),
            some_stack("minecraft:stone", 5),
        );
        clicks(&c, BlockPos::new(2, -61, 2), Face::Up);
        g.tick();
        assert_eq!(g.block_at(target), Some(BlockState::AIR), "phase {n}");
        assert_eq!(
            slot_of(&g, &c, Slot::Inventory(0)),
            some_stack("minecraft:stone", 5),
            "phase {n}"
        );
    }
}

#[test]
fn place_is_not_applied_when_the_extension_kicked_the_player() {
    let target = BlockPos::new(2, -60, 2);
    let (mut g, _log) = scripted(|api, e| {
        if let Event::BlockPlace { player, .. } = e {
            assert!(api.kick(*player, "x"));
        }
    });
    let c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    let other = survival(&mut g, "bob");
    clicks(&c, BlockPos::new(2, -61, 2), Face::Up);
    g.tick();
    assert_eq!(g.block_at(target), Some(BlockState::AIR));
    assert_eq!(g.players.len(), 1);
    drop(other);
}

#[test]
fn moving_items_is_not_applied_when_the_extension_emptied_the_source() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::InventoryAction { player, .. } = e {
            assert!(api.set_slot(*player, Slot::Inventory(0), None));
        }
    });
    let mut c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.drain();
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Inventory(1),
        count: 2,
    });
    g.tick();
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), None);
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(1)),
        None,
        "nothing appeared from nothing"
    );
    let slots = set_slots(&c.drain());
    assert!(slots.contains(&(Slot::Inventory(0), None)));
    assert!(slots.contains(&(Slot::Inventory(1), None)));
}

#[test]
fn moving_items_is_not_applied_when_the_extension_filled_the_destination_or_shrank_the_source() {
    let phase = Arc::new(AtomicU32::new(0));
    let p2 = Arc::clone(&phase);
    let (mut g, _log) = scripted(move |api, e| {
        if let Event::InventoryAction { player, .. } = e {
            if p2.load(Ordering::Relaxed) == 0 {
                assert!(api.set_slot(
                    *player,
                    Slot::Inventory(1),
                    Some(stack("minecraft:dirt", 1))
                ));
            } else {
                assert!(api.set_slot(
                    *player,
                    Slot::Inventory(0),
                    Some(stack("minecraft:stone", 1))
                ));
            }
        }
    });
    let c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Inventory(1),
        count: 2,
    });
    g.tick();
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 5)
    );
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(1)),
        some_stack("minecraft:dirt", 1)
    );

    phase.store(1, Ordering::Relaxed);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    give(&mut g, &c, Slot::Inventory(1), None);
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Inventory(1),
        count: 2,
    });
    g.tick();
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 1)
    );
    assert_eq!(slot_of(&g, &c, Slot::Inventory(1)), None);
}

#[test]
fn swapping_items_after_the_extension_emptied_one_side_loses_and_duplicates_nothing() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::InventoryAction { player, .. } = e {
            assert!(api.set_slot(*player, Slot::Inventory(0), None));
        }
    });
    let c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(1),
        some_stack("minecraft:dirt", 2),
    );
    c.send(ClientAction::SwapItems {
        a: Slot::Inventory(0),
        b: Slot::Inventory(1),
    });
    g.tick();
    // Whatever the outcome, the stone the extension removed is gone and the dirt exists once.
    assert_eq!(total_of(&g, &c, "minecraft:stone"), 0);
    assert_eq!(total_of(&g, &c, "minecraft:dirt"), 2);
}

#[test]
fn dropping_items_is_not_applied_when_the_extension_emptied_the_slot() {
    let phase = Arc::new(AtomicU32::new(0));
    let p2 = Arc::clone(&phase);
    let (mut g, _log) = scripted(move |api, e| {
        let empty = match (e, p2.load(Ordering::Relaxed)) {
            (Event::InventoryAction { player, .. }, 0) => Some(*player),
            (Event::PlayerDropItem { player, .. }, 1) => Some(*player),
            _ => None,
        };
        if let Some(player) = empty {
            assert!(api.set_slot(player, Slot::Inventory(0), None));
        }
    });
    let mut c = survival(&mut g, "alice");
    for n in 0..2 {
        phase.store(n, Ordering::Relaxed);
        give(
            &mut g,
            &c,
            Slot::Inventory(0),
            some_stack("minecraft:stone", 5),
        );
        c.drain();
        c.send(ClientAction::DropItems {
            from: Slot::Inventory(0),
            count: 3,
        });
        g.tick();
        assert!(
            g.items.is_empty(),
            "phase {n}: nothing is thrown from an empty slot"
        );
        assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), None, "phase {n}");
        assert_eq!(total_of(&g, &c, "minecraft:stone"), 0, "phase {n}");
        assert!(
            set_slots(&c.drain()).contains(&(Slot::Inventory(0), None)),
            "phase {n}"
        );
    }
}

#[test]
fn dropping_items_is_not_applied_when_the_extension_shrank_the_stack_below_the_count() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::PlayerDropItem { player, .. } = e {
            assert!(api.set_slot(
                *player,
                Slot::Inventory(0),
                Some(stack("minecraft:stone", 1))
            ));
        }
    });
    let c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.send(ClientAction::DropItems {
        from: Slot::Inventory(0),
        count: 3,
    });
    g.tick();
    assert!(g.items.is_empty());
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 1)
    );
}

#[test]
fn a_creative_drop_is_not_applied_when_the_extension_changed_the_game_mode() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::PlayerDropItem { player, .. } = e {
            assert!(api.set_game_mode(*player, GameMode::Survival));
        }
    });
    let c = creative(&mut g, "alice");
    c.send(ClientAction::CreativeDrop(stack("minecraft:diamond", 1)));
    g.tick();
    assert!(g.items.is_empty(), "no item out of thin air in survival");
}

#[test]
fn crafting_is_not_applied_when_the_extension_changed_the_grid() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::InventoryAction { player, .. } = e {
            assert!(api.set_slot(*player, Slot::Craft(0), None));
        }
    });
    let c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Craft(0),
        some_stack("minecraft:oak_log", 1),
    );
    c.send(ClientAction::Craft { times: 1, to: None });
    g.tick();
    assert_eq!(total_of(&g, &c, "minecraft:oak_planks"), 0);
    assert_eq!(slot_of(&g, &c, Slot::Craft(0)), None);
    assert_eq!(total_of(&g, &c, "minecraft:oak_log"), 0);
}

#[test]
fn creative_set_slot_is_not_applied_when_the_extension_changed_the_game_mode() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::InventoryAction { player, .. } = e {
            assert!(api.set_game_mode(*player, GameMode::Survival));
        }
    });
    let mut c = creative(&mut g, "alice");
    c.drain();
    c.send(ClientAction::CreativeSetSlot {
        slot: Slot::Inventory(3),
        item: some_stack("minecraft:diamond", 1),
    });
    g.tick();
    assert_eq!(slot_of(&g, &c, Slot::Inventory(3)), None);
    assert!(set_slots(&c.drain()).contains(&(Slot::Inventory(3), None)));
}

#[test]
fn an_inventory_action_by_a_player_kicked_in_the_event_changes_nothing() {
    let (mut g, log) = scripted(|api, e| {
        if let Event::InventoryAction { player, .. } = e {
            api.kick(*player, "no");
        }
    });
    let c = survival(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Inventory(1),
        count: 2,
    });
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Inventory(2),
        count: 2,
    });
    g.tick();
    assert_eq!(
        count(&log, "inventory"),
        1,
        "later actions of a closing player are not handled"
    );
    assert_eq!(count(&log, "quit"), 1);
    assert!(g.players.is_empty());
}

#[test]
fn pickup_is_not_applied_when_the_extension_filled_the_inventory() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::PlayerPickupItem { player, .. } = e {
            for s in 0..36u8 {
                assert!(api.set_slot(
                    *player,
                    Slot::Inventory(s),
                    Some(stack("minecraft:dirt", 64))
                ));
            }
        }
    });
    let c = survival(&mut g, "alice");
    let id = api(&mut g)
        .spawn_item(at(0.5), stack("minecraft:stone", 5), Velocity::default())
        .unwrap();
    run(&mut g, 20);
    assert!(g.items.contains_key(&id), "the entity is still there");
    assert_eq!(g.items[&id].stack.count, 5);
    assert_eq!(
        total_of(&g, &c, "minecraft:stone"),
        5,
        "nothing lost, nothing duplicated"
    );
}

#[test]
fn pickup_is_not_applied_when_the_extension_removed_the_entity() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::PlayerPickupItem { entity_id, .. } = e {
            assert!(api.remove_entity(*entity_id));
        }
    });
    let mut c = survival(&mut g, "alice");
    c.drain();
    let id = api(&mut g)
        .spawn_item(at(0.5), stack("minecraft:stone", 5), Velocity::default())
        .unwrap();
    run(&mut g, 20);
    assert!(!g.items.contains_key(&id));
    assert_eq!(
        total_of(&g, &c, "minecraft:stone"),
        0,
        "removed means gone, not picked up"
    );
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::ItemPickup { .. }))
    );
}

#[test]
fn pickup_takes_the_item_the_extension_put_into_the_entity() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::PlayerPickupItem { entity_id, .. } = e {
            assert!(api.set_entity_item(*entity_id, stack("minecraft:diamond", 2)));
        }
    });
    let c = survival(&mut g, "alice");
    api(&mut g)
        .spawn_item(at(0.5), stack("minecraft:stone", 5), Velocity::default())
        .unwrap();
    run(&mut g, 20);
    assert_eq!(
        total_of(&g, &c, "minecraft:stone"),
        0,
        "the stone no longer exists"
    );
    assert_eq!(
        total_of(&g, &c, "minecraft:diamond"),
        2,
        "the diamonds exist once"
    );
    assert!(g.items.is_empty());
}

#[test]
fn pickup_by_a_player_the_extension_kicked_is_not_applied() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::PlayerPickupItem { player, .. } = e {
            api.kick(*player, "no loot");
        }
    });
    let c = survival(&mut g, "alice");
    let u = c.uuid;
    // Somebody else keeps the chunk (and the items) alive, out of reach of the items.
    let bob = survival(&mut g, "bob");
    assert!(api(&mut g).teleport(bob.uuid, at(20.5), look()));
    settle(&mut g);
    api(&mut g)
        .spawn_item(at(0.5), stack("minecraft:stone", 5), Velocity::default())
        .unwrap();
    api(&mut g)
        .spawn_item(at(0.6), stack("minecraft:dirt", 5), Velocity::default())
        .unwrap();
    run(&mut g, 20);
    assert!(
        api(&mut g).player(u).is_none(),
        "removed at the end of the tick"
    );
    assert_eq!(
        g.items
            .values()
            .map(|i| u32::from(i.stack.count))
            .sum::<u32>(),
        10
    );
    drop(bob);
}

#[test]
fn pickup_is_not_applied_when_the_extension_moved_the_player_away() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::PlayerPickupItem { player, .. } = e {
            assert!(api.teleport(*player, at(40.5), look()));
        }
    });
    let c = survival(&mut g, "alice");
    let id = api(&mut g)
        .spawn_item(at(0.5), stack("minecraft:stone", 5), Velocity::default())
        .unwrap();
    run(&mut g, 14);
    assert!(
        g.items.contains_key(&id),
        "the item is out of reach of the moved player"
    );
    assert_eq!(total_of(&g, &c, "minecraft:stone"), 5);
}

#[test]
fn held_slot_change_is_dropped_for_a_kicked_player() {
    let (mut g, _log) = scripted(|api, e| {
        if let Event::PlayerHeldSlot { player, .. } = e {
            api.kick(*player, "x");
        }
    });
    let c = survival(&mut g, "alice");
    c.send(ClientAction::SetHeldSlot(5));
    g.tick();
    assert!(g.players.is_empty());
}

#[test]
fn clicks_by_a_player_kicked_in_the_interact_event_do_nothing() {
    let (mut g, log) = scripted(|api, e| {
        if let Event::PlayerInteract { player, .. } = e {
            api.kick(*player, "x");
        }
    });
    let c = creative(&mut g, "alice");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    c.send(ClientAction::DigStart {
        pos: BlockPos::new(2, -61, 2),
        face: Face::Up,
    });
    g.tick();
    assert_eq!(
        api(&mut g).block(BlockPos::new(2, -61, 2)),
        BlockState::GRASS_BLOCK
    );
    assert_eq!(count(&log, "break"), 0);
    assert!(g.players.is_empty());

    let c = creative(&mut g, "bob");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 5),
    );
    clicks(&c, BlockPos::new(2, -61, 2), Face::Up);
    g.tick();
    assert_eq!(api(&mut g).block(BlockPos::new(2, -60, 2)), BlockState::AIR);
    assert_eq!(count(&log, "place"), 0);
}

#[test]
fn a_block_changed_by_the_extension_in_the_click_event_is_what_the_break_event_reports() {
    let target = BlockPos::new(2, -61, 2);
    let state_seen = Arc::new(Mutex::new(None));
    let s2 = Arc::clone(&state_seen);
    let (mut g, _log) = scripted(move |api, e| match e {
        Event::PlayerInteract { .. } => {
            assert!(api.set_block(target, stone()));
        }
        Event::BlockBreak { state, .. } => {
            *s2.lock().unwrap() = Some(*state);
        }
        _ => {}
    });
    let c = creative(&mut g, "alice");
    c.send(ClientAction::DigStart {
        pos: target,
        face: Face::Up,
    });
    g.tick();
    assert_eq!(*state_seen.lock().unwrap(), Some(stone()));
    assert_eq!(g.block_at(target), Some(BlockState::AIR));
}

// =====================================================================================
// 3. CoreApi methods
// =====================================================================================

#[test]
fn action_bar_and_title_reach_only_that_player() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    let u = a.uuid;
    assert!(api(&mut g).send_action_bar(u, "hp 20"));
    assert!(api(&mut g).send_title(u, "Big", "small", 5, 40, 10));
    assert!(!api(&mut g).send_action_bar(Uuid::from_u128(12345), "x"));
    assert!(!api(&mut g).send_title(Uuid::from_u128(12345), "x", "y", 0, 0, 0));
    let updates = a.drain();
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::ActionBar(t) if t == "hp 20"))
    );
    assert!(updates.iter().any(
        |u| matches!(u, ViewUpdate::Title { title, subtitle, fade_in: 5, stay: 40, fade_out: 10 }
        if title == "Big" && subtitle == "small")
    ));
    assert!(b.drain().is_empty(), "nobody else is bothered");
}

#[test]
fn play_sound_reaches_only_players_in_range_and_scales_with_the_volume() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    assert!(api(&mut g).teleport(b.uuid, at(40.5), look()));
    a.drain();
    b.drain();
    let source = at(0.5);
    api(&mut g).play_sound(source, "minecraft:block.note_block.pling", 1.0, 1.0);
    assert_eq!(
        sounds(&a.drain()),
        vec![("minecraft:block.note_block.pling".to_string(), source)]
    );
    assert!(sounds(&b.drain()).is_empty(), "40 blocks away at volume 1");
    api(&mut g).play_sound(source, "minecraft:block.note_block.pling", 3.0, 1.0);
    assert_eq!(sounds(&a.drain()).len(), 1);
    assert_eq!(
        sounds(&b.drain()).len(),
        1,
        "a loud sound carries 48 blocks"
    );
    // Non-finite input plays nothing at all.
    api(&mut g).play_sound(at(f64::NAN), "x", 1.0, 1.0);
    api(&mut g).play_sound(source, "x", f32::NAN, 1.0);
    api(&mut g).play_sound(source, "x", 1.0, f32::INFINITY);
    assert!(sounds(&a.drain()).is_empty());
    assert!(sounds(&b.drain()).is_empty());
}

#[test]
fn play_sound_to_reaches_one_player_whatever_the_distance() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    let far = pos3(5000.0, 0.0, 5000.0);
    assert!(api(&mut g).play_sound_to(a.uuid, far, "minecraft:ui.toast.in", 1.0, 1.2));
    let heard = a.drain();
    assert!(heard.iter().any(|u| matches!(u, ViewUpdate::Sound { sound, position, volume, pitch, .. }
        if sound == "minecraft:ui.toast.in" && *position == far && *volume == 1.0 && (*pitch - 1.2).abs() < 1e-6)));
    assert!(sounds(&b.drain()).is_empty());
    assert!(!api(&mut g).play_sound_to(Uuid::from_u128(4242), far, "x", 1.0, 1.0));
    assert!(!api(&mut g).play_sound_to(a.uuid, pos3(f64::NAN, 0.0, 0.0), "x", 1.0, 1.0));
    assert!(!api(&mut g).play_sound_to(a.uuid, far, "x", f32::NAN, 1.0));
    assert!(!api(&mut g).play_sound_to(a.uuid, far, "x", 1.0, f32::NEG_INFINITY));
    assert!(sounds(&a.drain()).is_empty());
}

#[test]
fn player_list_name_is_broadcast_and_later_joiners_see_it() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    let au = a.uuid;
    a.drain();
    b.drain();
    assert!(api(&mut g).set_player_list_name(au, Some("[VIP] alice")));
    assert!(!api(&mut g).set_player_list_name(Uuid::from_u128(999), Some("x")));
    for client in [&mut a, &mut b] {
        let updates = client.drain();
        assert!(
            updates.iter().any(
                |u| matches!(u, ViewUpdate::PlayerListUpdate { uuid, display_name: Some(n), .. }
                if *uuid == au && n == "[VIP] alice")
            ),
            "{updates:?}"
        );
    }
    let mut c = join(&mut g, "carol", 2);
    let first = c
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::PlayerListAdd(entries) => Some(entries),
            _ => None,
        })
        .unwrap();
    let alice = first.iter().find(|e| e.profile.uuid == au).unwrap();
    assert_eq!(alice.display_name.as_deref(), Some("[VIP] alice"));
    // Reset.
    assert!(api(&mut g).set_player_list_name(au, None));
    assert!(b.drain().iter().any(|u| matches!(u, ViewUpdate::PlayerListUpdate { uuid, display_name: None, .. } if *uuid == au)));
}

#[test]
fn player_list_header_and_footer_go_to_one_player() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    assert!(api(&mut g).set_player_list_header_footer(a.uuid, "Header", "Footer"));
    assert!(!api(&mut g).set_player_list_header_footer(Uuid::from_u128(1), "h", "f"));
    assert!(a.drain().iter().any(
        |u| matches!(u, ViewUpdate::PlayerListHeaderFooter { header, footer }
        if header == "Header" && footer == "Footer")
    ));
    assert!(b.drain().is_empty());
    // Empty strings clear it.
    assert!(api(&mut g).set_player_list_header_footer(a.uuid, "", ""));
    assert!(a.drain().iter().any(
        |u| matches!(u, ViewUpdate::PlayerListHeaderFooter { header, footer }
        if header.is_empty() && footer.is_empty())
    ));
}

#[test]
fn sidebar_is_cut_to_fifteen_lines_and_can_be_hidden() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    let lines: Vec<(String, i32)> = (0..20).map(|n| (format!("line {n}"), n)).collect();
    assert!(api(&mut g).set_sidebar(
        a.uuid,
        Some(Sidebar {
            title: "Score".into(),
            lines: lines.clone(),
        })
    ));
    let got = a
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Sidebar(Some(s)) => Some(s),
            _ => None,
        })
        .unwrap();
    assert_eq!(got.title, "Score");
    assert_eq!(got.lines, lines[..15].to_vec());
    // Fifteen exactly and fewer are kept whole.
    assert!(api(&mut g).set_sidebar(
        a.uuid,
        Some(Sidebar {
            title: "t".into(),
            lines: lines[..15].to_vec(),
        })
    ));
    assert!(matches!(a.drain().pop(), Some(ViewUpdate::Sidebar(Some(s))) if s.lines.len() == 15));
    assert!(api(&mut g).set_sidebar(a.uuid, None));
    assert!(matches!(a.drain().pop(), Some(ViewUpdate::Sidebar(None))));
    assert!(!api(&mut g).set_sidebar(Uuid::from_u128(5), None));
    assert!(b.drain().is_empty());
}

#[test]
fn set_commands_reaches_everyone_online_and_later_joiners() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    let list = vec![
        CommandInfo {
            name: "home".into(),
            description: "go home".into(),
            is_extension: true,
            requires_permission: false,
        },
        CommandInfo {
            name: "warp".into(),
            description: "go elsewhere".into(),
            is_extension: true,
            requires_permission: false,
        },
    ];
    api(&mut g).set_commands(list.clone());
    let expected = g.commands_for(false);
    assert!(list.iter().all(|cmd| expected.contains(cmd)));
    for client in [&mut a, &mut b] {
        let got: Vec<Vec<CommandInfo>> = client
            .drain()
            .into_iter()
            .filter_map(|u| match u {
                ViewUpdate::Commands(c) => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(got, vec![expected.clone()]);
    }
    // A later joiner has them in its initial state, right after `Join`.
    let mut c = join(&mut g, "carol", 2);
    let updates = c.drain();
    assert!(matches!(updates[0], ViewUpdate::Join(_)));
    let got = updates
        .iter()
        .find_map(|u| match u {
            ViewUpdate::Commands(c) => Some(c.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(got, expected);
    // Replaced, not appended: extension commands are gone, core commands remain.
    api(&mut g).set_commands(vec![]);
    let core_only = g.commands_for(false);
    assert!(
        !core_only
            .iter()
            .any(|c| c.name == "home" || c.name == "warp")
    );
    assert!(
        a.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Commands(c) if *c == core_only))
    );
}

#[test]
fn set_velocity_is_sent_to_the_player_and_rejects_non_finite_values() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    let v = Velocity {
        x: 0.5,
        y: 1.0,
        z: -0.25,
    };
    assert!(api(&mut g).set_velocity(a.uuid, v));
    assert!(
        a.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Velocity(w) if *w == v))
    );
    assert!(b.drain().is_empty());
    for bad in [
        Velocity { x: f64::NAN, ..v },
        Velocity {
            y: f64::INFINITY,
            ..v
        },
        Velocity {
            z: f64::NEG_INFINITY,
            ..v
        },
    ] {
        assert!(!api(&mut g).set_velocity(a.uuid, bad));
    }
    assert!(!api(&mut g).set_velocity(Uuid::from_u128(0x7000_0000_0000_0077), v));
    assert!(a.drain().is_empty());
}

#[test]
fn set_game_mode_updates_the_player_and_the_player_list() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.drain();
    b.drain();
    assert!(api(&mut g).set_game_mode(a.uuid, GameMode::Creative));
    assert_eq!(player(&g, &a).game_mode, GameMode::Creative);
    assert_eq!(
        api(&mut g).player(a.uuid).unwrap().game_mode,
        GameMode::Creative
    );
    assert!(
        a.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::GameMode(GameMode::Creative, _)))
    );
    assert!(b.drain().iter().any(|u| matches!(u, ViewUpdate::PlayerListUpdate { uuid, game_mode: GameMode::Creative, .. } if *uuid == a.uuid)));
    assert!(!api(&mut g).set_game_mode(Uuid::from_u128(5), GameMode::Survival));
}

#[test]
fn leaving_survival_ends_a_dig_in_progress() {
    let mut g = game(4, 4);
    let a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    a.send(ClientAction::DigStart {
        pos: BlockPos::new(1, -61, 0),
        face: Face::Up,
    });
    run(&mut g, 3);
    assert!(player(&g, &a).dig.is_some());
    b.drain();
    assert!(api(&mut g).set_game_mode(a.uuid, GameMode::Creative));
    assert!(player(&g, &a).dig.is_none());
    assert!(
        b.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::BlockBreakProgress { stage: None, .. }))
    );
}

#[test]
fn save_all_writes_changed_chunks_players_and_the_world() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
    let c = loaded(&mut g, "alice", 2);
    give(
        &mut g,
        &c,
        Slot::Inventory(3),
        some_stack("minecraft:diamond", 4),
    );
    let edit = BlockPos::new(3, -60, 3);
    assert!(api(&mut g).set_block(edit, stone()));
    api(&mut g).save_all();
    assert_eq!(
        storage.block(edit),
        Some(stone()),
        "the changed chunk is written"
    );
    assert!(storage.inner.lock().unwrap().flushes >= 1);
    let inner = state.inner.lock().unwrap();
    let data = inner.players.get(&c.uuid).expect("the player is saved");
    assert!(data.inventory.contains(&(3, stack("minecraft:diamond", 4))));
    assert!(inner.world.is_some(), "the world data is saved");
}

#[test]
fn world_spawn_ignores_nan_and_is_used_by_new_players() {
    let mut g = game(4, 4);
    let old = api(&mut g).world_spawn();
    assert_eq!(old, pos3(0.5, -60.0, 0.5));
    api(&mut g).set_world_spawn(pos3(f64::NAN, -60.0, 0.5));
    api(&mut g).set_world_spawn(pos3(0.5, f64::INFINITY, 0.5));
    api(&mut g).set_world_spawn(pos3(0.5, -60.0, f64::NEG_INFINITY));
    assert_eq!(
        api(&mut g).world_spawn(),
        old,
        "non-finite spawn is ignored"
    );

    let mut first = loaded(&mut g, "alice", 2);
    first.drain();
    let spawn = pos3(100.5, -60.0, 100.5);
    api(&mut g).set_world_spawn(spawn);
    assert_eq!(api(&mut g).world_spawn(), spawn);
    // The player who is already there stays where it is.
    assert_eq!(player(&g, &first).position, old);

    let mut second = join(&mut g, "bob", 2);
    let info = second
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Join(i) => Some(i),
            _ => None,
        })
        .unwrap();
    assert_eq!(info.position, spawn);
    assert_eq!(info.spawn, (100, -60, 100));
    assert_eq!(player(&g, &second).position, spawn);
}

#[test]
fn world_spawn_is_clamped_and_saved_with_the_world() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
    api(&mut g).set_world_spawn(pos3(1.0e12, -60.0, -1.0e12));
    let s = api(&mut g).world_spawn();
    assert_eq!(s.x, 3.0e7);
    assert_eq!(s.z, -3.0e7);
    api(&mut g).set_world_spawn(pos3(8.5, -60.0, 9.5));
    api(&mut g).save_all();
    assert_eq!(
        state.inner.lock().unwrap().world.as_ref().unwrap().spawn,
        pos3(8.5, -60.0, 9.5)
    );
}

#[test]
fn world_seed_comes_from_the_configuration_and_the_join_info() {
    let mut cfg = config(2, 4);
    cfg.seed = 123_456_789;
    let mut g = game_with(
        cfg,
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    assert_eq!(api(&mut g).world_seed(), 123_456_789);
    let mut c = join(&mut g, "alice", 2);
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Join(i) if i.seed == 123_456_789))
    );
}

#[test]
fn world_seed_stored_with_the_world_wins() {
    let state = MemState::default();
    state.inner.lock().unwrap().world = Some(WorldData {
        seed: -42,
        spawn: pos3(3.5, -60.0, 3.5),
        world_age: 100,
        next_tick_order: 0,
        time_of_day: 5000,
        clock: Default::default(),
        spawn_dimension: "minecraft:overworld".into(),
        spawn_rotation: Default::default(),
        difficulty: Default::default(),
        difficulty_locked: false,
        hardcore: None,
        weather: Default::default(),
        end_fight: Default::default(),
        game_rules: Default::default(),
        scoreboard: Default::default(),
        bossbars: Default::default(),
        maps: Vec::new(),
        map_last_id: None,
        wandering_trader: None,
        raids: None,
        scheduled_events: None,
        datapacks: None,
    });
    let mut g = game_with(
        config(2, 4),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state),
    );
    assert_eq!(api(&mut g).world_seed(), -42);
    assert_eq!(api(&mut g).world_spawn(), pos3(3.5, -60.0, 3.5));
    assert_eq!(api(&mut g).time(), (100, 5000));
}

#[test]
fn highest_block_y_of_the_flat_world_is_the_grass_layer_everywhere() {
    let mut g = game(2, 4);
    assert_eq!(api(&mut g).highest_block_y(0, 0), Some(-61));
    assert_eq!(api(&mut g).highest_block_y(-1, -1), Some(-61));
    assert_eq!(api(&mut g).highest_block_y(15, 16), Some(-61));
    // A far column loads its chunk for the call.
    let before = g.chunks.len();
    assert_eq!(api(&mut g).highest_block_y(5000, -5000), Some(-61));
    assert!(g.chunks.len() > before);
    // Follows the edits.
    assert!(api(&mut g).set_block(BlockPos::new(2, 5, 2), stone()));
    assert_eq!(api(&mut g).highest_block_y(2, 2), Some(5));
    assert!(api(&mut g).set_block(BlockPos::new(2, 5, 2), BlockState::AIR));
    assert_eq!(api(&mut g).highest_block_y(2, 2), Some(-61));
}

#[test]
fn highest_block_y_of_an_empty_column_is_none() {
    let mut g = game_with(
        config(2, 4),
        Arc::new(EmptyGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    assert_eq!(api(&mut g).highest_block_y(3, 3), None);
    assert_eq!(api(&mut g).highest_block_y(-20, 40), None);
    assert!(api(&mut g).set_block(BlockPos::new(3, 10, 3), stone()));
    assert_eq!(api(&mut g).highest_block_y(3, 3), Some(10));
    assert_eq!(
        api(&mut g).highest_block_y(4, 3),
        None,
        "the neighbouring column is still empty"
    );
}

#[test]
fn time_advances_and_set_time_of_day_is_announced_at_once() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    a.drain();
    let (age0, tod0) = api(&mut g).time();
    run(&mut g, 3);
    let (age1, tod1) = api(&mut g).time();
    assert_eq!(age1, age0 + 3);
    assert_eq!(tod1, tod0 + 3);
    api(&mut g).set_time_of_day(18_000);
    assert_eq!(api(&mut g).time(), (age1, 18_000));
    assert!(a.drain().iter().any(
        |u| matches!(u, ViewUpdate::Time { world_age, time_of_day: 18_000, .. } if *world_age == age1)
    ));
    g.tick();
    assert_eq!(api(&mut g).time(), (age1 + 1, 18_001));
}

#[test]
fn block_access_rejects_out_of_range_and_invalid_states() {
    let mut g = game(2, 4);
    let top = composter_world::WORLD_MIN_Y + composter_world::WORLD_HEIGHT;
    for y in [top, top + 1, composter_world::WORLD_MIN_Y - 1, i32::MAX, i32::MIN] {
        let p = BlockPos::new(1, y, 1);
        assert_eq!(api(&mut g).block(p), BlockState::AIR, "y={y}");
        assert!(!api(&mut g).set_block(p, stone()), "y={y}");
    }
    // The last valid layers work.
    assert!(api(&mut g).set_block(BlockPos::new(1, top - 1, 1), stone()));
    assert_eq!(api(&mut g).block(BlockPos::new(1, top - 1, 1)), stone());
    assert!(api(&mut g).set_block(
        BlockPos::new(1, composter_world::WORLD_MIN_Y, 1),
        BlockState::DIRT
    ));
    assert_eq!(
        api(&mut g).block(BlockPos::new(1, composter_world::WORLD_MIN_Y, 1)),
        BlockState::DIRT
    );

    let p = BlockPos::new(2, -60, 2);
    assert!(!api(&mut g).set_block(p, BlockState(composter_data::blocks::STATE_COUNT)));
    assert!(!api(&mut g).set_block(p, BlockState(u32::MAX)));
    assert_eq!(api(&mut g).block(p), BlockState::AIR, "nothing changed");
    let last = BlockState(composter_data::blocks::STATE_COUNT - 1);
    assert!(api(&mut g).set_block(p, last));
    assert_eq!(api(&mut g).block(p), last);
    // Setting the state it already has is a success.
    assert!(api(&mut g).set_block(p, last));
    assert!(api(&mut g).set_block(BlockPos::new(2, -61, 2), BlockState::GRASS_BLOCK));
}

#[test]
fn set_block_is_shown_to_viewers_of_that_chunk_only() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    assert!(api(&mut g).teleport(b.uuid, at(500.5), look()));
    settle(&mut g);
    a.drain();
    b.drain();
    let near = BlockPos::new(3, -60, 3);
    assert!(api(&mut g).set_block(near, stone()));
    g.tick();
    assert!(block_changes(&a.drain()).contains(&(near, stone())));
    assert!(block_changes(&b.drain()).is_empty());
}

#[test]
fn persistent_force_and_temporary_plugin_tickets_survive_different_lifetimes() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let pos = BlockPos::new(-3200, 80, 1600).chunk();
    let args = ["-200".into(), "100".into(), "1".into()];
    {
        let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
        assert!(api(&mut g).ext_op("chunk_force", &args).is_some());
        assert!(api(&mut g).ext_op("chunk_pin", &args).is_some());
        assert_eq!(g.chunks.viewers(pos), Some(2));
        storage.inner.lock().unwrap().fail_ticket_save = true;
        g.chunks.save_all_blocking();
        assert!(!storage.inner.lock().unwrap().fail_ticket_save);
    }
    {
        let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
        assert_eq!(g.chunks.viewers(pos), Some(1));
        assert!(g.chunks.ensure(pos));
        assert_eq!(
            api(&mut g).ext_op("chunk_forced_list", &[]).unwrap(),
            ["-200,100"]
        );
        assert!(api(&mut g).ext_op("chunk_forced", &args).is_some());
        assert!(g.chunks.set_forced(pos, false));
        assert_eq!(g.chunks.viewers(pos), Some(0));
        g.chunks.save_all_blocking();
    }
    let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
    assert!(api(&mut g).ext_op("chunk_forced", &args).is_none());
    assert!(!g.chunks.is_loaded(pos));
}

#[test]
fn chunk_events_precede_eviction_and_can_discard_or_retain_a_column() {
    struct Observer(Arc<std::sync::Mutex<Vec<String>>>);
    impl Extension for Observer {
        fn on_event(&mut self, api: &mut dyn CoreApi, event: &mut Event) {
            let Event::Occurrence { kind, nums, .. } = event else {
                return;
            };
            if !matches!(*kind, "chunk_load" | "chunk_unload") || nums[1] != 100.0 {
                return;
            }
            let mut seen = self.0.lock().unwrap();
            assert!(api.loaded_chunks().contains(&(100, 100)));
            seen.push(format!("{}:{}", kind, nums[3]));
            if *kind == "chunk_unload" {
                if seen.len() == 2 {
                    api.ext_op("chunk_pin", &["100".into(), "100".into(), "1".into()])
                        .unwrap();
                } else {
                    nums[3] = 0.0;
                }
            }
        }
    }
    let storage = MemStorage::default();
    let mut g = persistent(&storage, &MemState::default(), Arc::new(FlatGenerator));
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    g.set_extension(Some(Box::new(Observer(seen.clone()))));
    let far = BlockPos::new(1600, -61, 1600);
    assert!(api(&mut g).set_block(far, BlockState::BEDROCK));
    step(&mut g);
    assert!(g.chunks.is_loaded(far.chunk()));
    assert!(g.chunks.bukkit_pin(far.chunk(), false));
    step(&mut g);
    assert!(!g.chunks.is_loaded(far.chunk()));
    assert_eq!(storage.saved(100, 100), 0);
    assert_eq!(
        *seen.lock().unwrap(),
        ["chunk_load:1", "chunk_unload:1", "chunk_unload:1"]
    );
}

#[test]
fn bukkit_unload_keeps_an_unedited_generated_chunk_on_failed_save_and_retry() {
    let storage = MemStorage::default();
    let mut g = persistent(&storage, &MemState::default(), Arc::new(FlatGenerator));
    let pos = BlockPos::new(1600, -61, 1600).chunk();
    let args = ["100".into(), "100".into(), "1".into()];
    assert!(api(&mut g).ext_op("chunk_load", &args).is_some());
    storage.inner.lock().unwrap().fail_saves = 1;
    assert!(api(&mut g).ext_op("chunk_unload", &args).is_none());
    assert!(g.chunks.is_loaded(pos));
    assert!(g.chunks.is_dirty(pos));
    assert!(api(&mut g).ext_op("chunk_unload", &args).is_some());
    assert!(!g.chunks.is_loaded(pos));
    assert_eq!(storage.saved(100, 100), 1);
    assert!(g.chunks.explicit_load(pos, false));
}

#[test]
fn bukkit_unload_saves_or_discards_only_the_requested_column() {
    let storage = MemStorage::default();
    let mut g = persistent(&storage, &MemState::default(), Arc::new(FlatGenerator));
    let far = BlockPos::new(1600, -61, 1600);
    let other = BlockPos::new(1800, -61, 1600);
    let unload = |g: &mut Game, save: &str| {
        api(g)
            .ext_op("chunk_unload", &["100".into(), "100".into(), save.into()])
            .is_some()
    };
    assert!(api(&mut g).set_block(other, BlockState::BEDROCK));
    assert!(api(&mut g).set_block(far, BlockState::BEDROCK));
    assert!(g.chunks.bukkit_pin(far.chunk(), true));
    assert!(!unload(&mut g, "0"));
    assert!(g.chunks.bukkit_pin(far.chunk(), false));
    assert!(unload(&mut g, "1"));
    assert!(!g.chunks.is_loaded(far.chunk()));
    assert!(g.chunks.is_loaded(other.chunk()));
    assert_eq!(storage.block(far), Some(BlockState::BEDROCK));
    assert!(api(&mut g).set_block(far, BlockState::AIR));
    assert!(unload(&mut g, "0"));
    assert!(!g.chunks.is_loaded(far.chunk()));
    assert_eq!(api(&mut g).block(far), BlockState::BEDROCK);
}

#[test]
fn bukkit_manual_load_checks_storage_and_keeps_independent_references() {
    let storage = MemStorage::default();
    let mut g = persistent(&storage, &MemState::default(), Arc::new(FlatGenerator));
    let far = BlockPos::new(1600, -61, 1600);
    let pos = far.chunk();
    let call = |g: &mut Game, op: &str, flag: &str| {
        api(g)
            .ext_op(op, &["100".into(), "100".into(), flag.into()])
            .is_some()
    };
    assert!(!call(&mut g, "chunk_generated", ""));
    assert!(!call(&mut g, "chunk_load", "0"));
    assert!(!g.chunks.is_loaded(pos));
    assert!(call(&mut g, "chunk_load", "1"));
    assert!(call(&mut g, "chunk_load", "0"));
    assert!(call(&mut g, "chunk_generated", ""));
    assert!(api(&mut g).set_block(far, BlockState::BEDROCK));
    step(&mut g);
    assert_eq!(g.chunks.viewers(pos), Some(1));
    assert!(call(&mut g, "chunk_pin", "1"));
    assert!(!call(&mut g, "chunk_unload_request", ""));
    assert_eq!(g.chunks.viewers(pos), Some(1));
    assert!(call(&mut g, "chunk_pin", "0"));
    assert!(call(&mut g, "chunk_unload_request", ""));
    for _ in 0..8 {
        step(&mut g);
        if !g.chunks.is_loaded(pos) {
            break;
        }
    }
    assert!(!g.chunks.is_loaded(pos));
    assert!(call(&mut g, "chunk_generated", ""));
    assert!(!g.chunks.is_loaded(pos));
    assert!(call(&mut g, "chunk_load", "0"));
    assert_eq!(g.chunks.block_at(far), Some(BlockState::BEDROCK));
}

#[test]
fn bukkit_pin_survives_sweeps_and_releases_only_its_own_viewer() {
    let mut g = game(2, 4);
    let _client = loaded(&mut g, "alice", 2);
    let pos = BlockPos::new(1600, -61, -1600).chunk();
    let pin = |g: &mut Game, flag: &str| {
        api(g).ext_op("chunk_pin", &["100".into(), "-100".into(), flag.into()])
    };
    assert!(pin(&mut g, "invalid").is_none());
    assert!(!g.chunks.is_loaded(pos));
    assert!(pin(&mut g, "1").is_some());
    assert!(pin(&mut g, "1").is_some());
    step(&mut g);
    assert!(g.chunks.is_loaded(pos));
    assert_eq!(g.chunks.viewers(pos), Some(1));
    g.chunks.acquire(pos);
    assert!(pin(&mut g, "0").is_some());
    assert!(pin(&mut g, "0").is_some());
    step(&mut g);
    assert_eq!(g.chunks.viewers(pos), Some(1));
    g.chunks.release(pos);
    step(&mut g);
    assert!(!g.chunks.is_loaded(pos));
}

#[test]
fn a_chunk_loaded_only_for_a_read_is_dropped_at_the_end_of_the_tick() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "alice", 2);
    let before = g.chunks.len();
    let far = BlockPos::new(1600, -61, 1600);
    assert_eq!(api(&mut g).block(far), BlockState::GRASS_BLOCK);
    assert_eq!(g.chunks.len(), before + 1, "loaded on demand");
    assert!(g.chunks.is_loaded(far.chunk()));
    step(&mut g);
    assert_eq!(g.chunks.len(), before, "a clean unviewed chunk is dropped");
    assert!(!g.chunks.is_loaded(far.chunk()));
    drop(c);
}

#[test]
fn an_edited_far_chunk_is_written_before_it_is_dropped() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
    let far = BlockPos::new(1600, -61, 1600);
    assert!(api(&mut g).set_block(far, BlockState::BEDROCK));
    let key = (far.chunk().x, far.chunk().z);
    for _ in 0..8 {
        step(&mut g);
        if !g.chunks.is_loaded(far.chunk()) {
            break;
        }
    }
    assert!(!g.chunks.is_loaded(far.chunk()));
    assert!(storage.saved(key.0, key.1) >= 1);
    assert_eq!(storage.block(far), Some(BlockState::BEDROCK));
    // Reading it again brings the edit back.
    assert_eq!(api(&mut g).block(far), BlockState::BEDROCK);
}

#[test]
fn spawn_item_creates_a_visible_entity_that_can_be_inspected_and_changed() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    a.drain();
    assert!(
        api(&mut g).entities().is_empty(),
        "players are not entities of this list"
    );
    let v = Velocity {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    let spot = pos3(8.5, -59.0, 8.5);
    let id = api(&mut g)
        .spawn_item(spot, stack("minecraft:stone", 7), v)
        .unwrap();
    let snap = api(&mut g).entity(id).unwrap();
    assert_eq!(snap.entity_id, id);
    assert_eq!(snap.position, spot);
    assert_eq!(
        snap.kind,
        EntityKind::Item {
            stack: stack("minecraft:stone", 7)
        }
    );
    assert_eq!(snap.age, 0);
    assert_eq!(api(&mut g).entities().len(), 1);
    assert!(api(&mut g).entity(id + 1000).is_none());
    g.tick();
    let updates = a.drain();
    assert!(spawn_ids(&updates).contains(&id), "observers see it");
    assert_eq!(api(&mut g).entity(id).unwrap().age, 1);
}

#[test]
fn spawn_item_rejects_invalid_stacks_and_positions() {
    let mut g = game(2, 4);
    let spot = pos3(8.5, -59.0, 8.5);
    let v = Velocity::default();
    let stone_id = item_id("minecraft:stone");
    assert!(
        api(&mut g)
            .spawn_item(spot, ItemStack::new(stone_id, 0), v)
            .is_none()
    );
    assert!(
        api(&mut g)
            .spawn_item(spot, ItemStack::new(stone_id, 65), v)
            .is_none()
    );
    assert!(
        api(&mut g)
            .spawn_item(spot, ItemStack::new(u32::MAX, 1), v)
            .is_none()
    );
    // Damage on an item that cannot be damaged.
    let mut damaged = ItemStack::new(stone_id, 1);
    damaged.damage = 5;
    assert!(api(&mut g).spawn_item(spot, damaged, v).is_none());
    assert!(
        api(&mut g)
            .spawn_item(pos3(f64::NAN, 0.0, 0.0), stack("minecraft:stone", 1), v)
            .is_none()
    );
    assert!(
        api(&mut g)
            .spawn_item(
                spot,
                stack("minecraft:stone", 1),
                Velocity { x: f64::NAN, ..v }
            )
            .is_none()
    );
    assert!(api(&mut g).entities().is_empty());
}

#[test]
fn spawn_item_in_an_unloaded_chunk_loads_it_and_the_item_goes_with_the_chunk() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "alice", 2);
    let far = pos3(1600.5, -60.0, 1600.5);
    let before = g.chunks.len();
    let id = api(&mut g)
        .spawn_item(far, stack("minecraft:stone", 1), Velocity::default())
        .expect("the chunk is loaded for the call");
    assert_eq!(g.chunks.len(), before + 1);
    assert!(api(&mut g).entity(id).is_some());
    for _ in 0..6 {
        step(&mut g);
        if api(&mut g).entity(id).is_none() {
            break;
        }
    }
    assert!(api(&mut g).entity(id).is_none(), "nobody views that chunk");
    // The entity went into the chunk's stored form; the chunk is written and then evicted.
    for _ in 0..6 {
        if g.chunks.len() == before {
            break;
        }
        step(&mut g);
    }
    assert_eq!(g.chunks.len(), before);
    drop(c);
}

#[test]
fn remove_entity_despawns_it_for_observers() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let id = api(&mut g)
        .spawn_item(
            pos3(8.5, -59.0, 8.5),
            stack("minecraft:stone", 1),
            Velocity::default(),
        )
        .unwrap();
    g.tick();
    a.drain();
    assert!(api(&mut g).remove_entity(id));
    assert!(!api(&mut g).remove_entity(id), "already gone");
    assert!(!api(&mut g).remove_entity(987_654));
    assert!(api(&mut g).entity(id).is_none());
    g.tick();
    assert!(despawned(&a.drain()).contains(&id));
}

#[test]
fn teleport_entity_moves_it_and_rejects_bad_input() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let id = api(&mut g)
        .spawn_item(
            pos3(8.5, -59.0, 8.5),
            stack("minecraft:stone", 1),
            Velocity::default(),
        )
        .unwrap();
    g.tick();
    a.drain();
    let to = pos3(9.5, -59.0, 9.5);
    assert!(api(&mut g).teleport_entity(id, to));
    assert_eq!(api(&mut g).entity(id).unwrap().position, to);
    assert!(!api(&mut g).teleport_entity(id, pos3(f64::NAN, 0.0, 0.0)));
    assert!(!api(&mut g).teleport_entity(id, pos3(0.0, f64::INFINITY, 0.0)));
    assert!(!api(&mut g).teleport_entity(123_456, to));
    assert_eq!(api(&mut g).entity(id).unwrap().position, to);
    g.tick();
    let moved = a
        .drain()
        .iter()
        .any(|u| matches!(u, ViewUpdate::EntityMove { entity_id, .. } if *entity_id == id));
    assert!(moved, "observers are told where it went");
}

#[test]
fn set_entity_velocity_is_clamped_announced_and_rejects_non_finite() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let id = api(&mut g)
        .spawn_item(
            pos3(8.5, -59.0, 8.5),
            stack("minecraft:stone", 1),
            Velocity::default(),
        )
        .unwrap();
    g.tick();
    a.drain();
    assert!(api(&mut g).set_entity_velocity(
        id,
        Velocity {
            x: 100.0,
            y: 0.5,
            z: -100.0
        }
    ));
    let v = api(&mut g).entity(id).unwrap().velocity;
    assert_eq!((v.x, v.y, v.z), (10.0, 0.5, -10.0));
    assert!(!api(&mut g).set_entity_velocity(
        id,
        Velocity {
            x: f64::NAN,
            y: 0.0,
            z: 0.0
        }
    ));
    assert!(!api(&mut g).set_entity_velocity(id + 5000, Velocity::default()));
    g.tick();
    assert!(
        a.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::EntityVelocity { entity_id, .. } if *entity_id == id))
    );
}

#[test]
fn set_entity_item_is_announced_and_rejects_invalid_stacks() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let id = api(&mut g)
        .spawn_item(
            pos3(8.5, -59.0, 8.5),
            stack("minecraft:stone", 1),
            Velocity::default(),
        )
        .unwrap();
    g.tick();
    a.drain();
    assert!(api(&mut g).set_entity_item(id, stack("minecraft:diamond", 3)));
    assert_eq!(
        api(&mut g).entity(id).unwrap().kind,
        EntityKind::Item {
            stack: stack("minecraft:diamond", 3)
        }
    );
    g.tick();
    assert!(a.drain().iter().any(
        |u| matches!(u, ViewUpdate::EntityItem { entity_id, stack: s }
        if *entity_id == id && *s == stack("minecraft:diamond", 3))
    ));
    for bad in [
        ItemStack::new(item_id("minecraft:diamond"), 0),
        ItemStack::new(item_id("minecraft:diamond"), 65),
        ItemStack::new(u32::MAX, 1),
    ] {
        assert!(!api(&mut g).set_entity_item(id, bad));
    }
    assert!(!api(&mut g).set_entity_item(id + 77, stack("minecraft:diamond", 1)));
    assert_eq!(
        api(&mut g).entity(id).unwrap().kind,
        EntityKind::Item {
            stack: stack("minecraft:diamond", 3)
        },
        "unchanged by the rejected calls"
    );
}

#[test]
fn inventory_and_slot_reads() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    give(
        &mut g,
        &c,
        Slot::Inventory(4),
        some_stack("minecraft:stone", 9),
    );
    let u = c.uuid;
    let items = api(&mut g).inventory(u).unwrap();
    assert_eq!(items.len(), usize::from(crate::session::INVENTORY_SLOTS));
    assert_eq!(items[4], some_stack("minecraft:stone", 9));
    assert!(api(&mut g).inventory(Uuid::from_u128(3)).is_none());
    assert_eq!(
        api(&mut g).slot(u, Slot::Inventory(4)),
        Some(some_stack("minecraft:stone", 9))
    );
    assert_eq!(api(&mut g).slot(u, Slot::Inventory(0)), Some(None));
    assert_eq!(api(&mut g).slot(u, Slot::Cursor), Some(None));
    assert_eq!(api(&mut g).slot(u, Slot::Craft(3)), Some(None));
    assert_eq!(api(&mut g).slot(u, Slot::CraftResult), Some(None));
    // Slots that do not exist right now.
    assert_eq!(api(&mut g).slot(u, Slot::Inventory(41)), None);
    assert_eq!(api(&mut g).slot(u, Slot::Inventory(255)), None);
    assert_eq!(
        api(&mut g).slot(u, Slot::Craft(4)),
        None,
        "no crafting table is open"
    );
    assert_eq!(
        api(&mut g).slot(u, Slot::Container(0)),
        None,
        "no container is open"
    );
    assert_eq!(api(&mut g).slot(Uuid::from_u128(3), Slot::Cursor), None);
}

#[test]
fn set_slot_success_and_every_failure() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    let u = c.uuid;
    assert!(api(&mut g).set_slot(u, Slot::Inventory(2), some_stack("minecraft:stone", 64)));
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(2)),
        some_stack("minecraft:stone", 64)
    );
    assert_eq!(
        set_slots(&c.drain()),
        vec![(Slot::Inventory(2), some_stack("minecraft:stone", 64))],
        "the client is told right away"
    );
    assert!(api(&mut g).set_slot(u, Slot::Cursor, some_stack("minecraft:dirt", 3)));
    assert_eq!(
        slot_of(&g, &c, Slot::Cursor),
        some_stack("minecraft:dirt", 3)
    );
    assert!(api(&mut g).set_slot(u, Slot::Craft(1), some_stack("minecraft:oak_log", 1)));
    assert!(api(&mut g).set_slot(u, Slot::Inventory(2), None));
    assert_eq!(slot_of(&g, &c, Slot::Inventory(2)), None);
    // The result follows the grid.
    assert_eq!(
        slot_of(&g, &c, Slot::CraftResult),
        some_stack("minecraft:oak_planks", 4)
    );
    c.drain();

    let st = |n: u8| some_stack("minecraft:stone", n);
    assert!(!api(&mut g).set_slot(u, Slot::Inventory(41), st(1)));
    assert!(!api(&mut g).set_slot(u, Slot::Craft(4), st(1)));
    assert!(!api(&mut g).set_slot(u, Slot::CraftResult, st(1)));
    assert!(!api(&mut g).set_slot(u, Slot::CraftResult, None));
    assert!(!api(&mut g).set_slot(u, Slot::Container(0), st(1)));
    assert!(!api(&mut g).set_slot(u, Slot::Inventory(0), st(0)));
    assert!(!api(&mut g).set_slot(u, Slot::Inventory(0), st(65)));
    assert!(!api(&mut g).set_slot(u, Slot::Inventory(0), st(255)));
    assert!(!api(&mut g).set_slot(u, Slot::Inventory(0), Some(ItemStack::new(u32::MAX, 1))));
    assert!(!api(&mut g).set_slot(
        u,
        Slot::Inventory(0),
        Some(ItemStack::new(item_id("minecraft:iron_sword"), 2))
    ));
    assert!(!api(&mut g).set_slot(Uuid::from_u128(8), Slot::Inventory(0), st(1)));
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), None);
    assert!(
        set_slots(&c.drain()).is_empty(),
        "rejected calls send nothing"
    );
}

#[test]
fn give_item_merges_fills_and_reports_the_leftover() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    let u = c.uuid;
    // Empty inventory: the hotbar first.
    assert_eq!(
        api(&mut g).give_item(u, stack("minecraft:stone", 3)),
        Some(0)
    );
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 3)
    );
    // Merges into the existing stack before using an empty slot.
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 60),
    );
    assert_eq!(
        api(&mut g).give_item(u, stack("minecraft:stone", 10)),
        Some(0)
    );
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 64)
    );
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(1)),
        some_stack("minecraft:stone", 6)
    );
    let slots = set_slots(&c.drain());
    assert!(slots.contains(&(Slot::Inventory(0), some_stack("minecraft:stone", 64))));
    assert!(slots.contains(&(Slot::Inventory(1), some_stack("minecraft:stone", 6))));

    // A full inventory takes nothing; one slot with room takes part of it.
    for s in 0..36u8 {
        give(
            &mut g,
            &c,
            Slot::Inventory(s),
            some_stack("minecraft:dirt", 64),
        );
    }
    assert_eq!(
        api(&mut g).give_item(u, stack("minecraft:stone", 5)),
        Some(5)
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(35),
        some_stack("minecraft:stone", 62),
    );
    assert_eq!(
        api(&mut g).give_item(u, stack("minecraft:stone", 5)),
        Some(3)
    );
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(35)),
        some_stack("minecraft:stone", 64)
    );
    // Armor and off-hand slots are not part of the main inventory.
    assert_eq!(slot_of(&g, &c, Slot::Inventory(40)), None);
}

#[test]
fn give_item_rejects_invalid_stacks_and_unknown_players() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    let u = c.uuid;
    assert_eq!(
        api(&mut g).give_item(u, ItemStack::new(item_id("minecraft:stone"), 0)),
        None
    );
    assert_eq!(
        api(&mut g).give_item(u, ItemStack::new(item_id("minecraft:stone"), 65)),
        None
    );
    assert_eq!(api(&mut g).give_item(u, ItemStack::new(u32::MAX, 1)), None);
    assert_eq!(
        api(&mut g).give_item(Uuid::from_u128(9), stack("minecraft:stone", 1)),
        None
    );
    assert!(inv(&g, &c).iter().all(Option::is_none));
    assert!(set_slots(&c.drain()).is_empty());
    // Items with a smaller stack size.
    assert_eq!(
        api(&mut g).give_item(u, ItemStack::new(item_id("minecraft:ender_pearl"), 17)),
        None
    );
    assert_eq!(
        api(&mut g).give_item(u, stack("minecraft:ender_pearl", 16)),
        Some(0)
    );
}

#[test]
fn set_held_slot_validates_and_tells_the_client() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    let u = c.uuid;
    assert!(api(&mut g).set_held_slot(u, 6));
    assert_eq!(held_slots(&c.drain()), vec![6]);
    assert_eq!(api(&mut g).player(u).unwrap().held_slot, 6);
    assert!(!api(&mut g).set_held_slot(u, 9));
    assert!(!api(&mut g).set_held_slot(u, 255));
    assert!(!api(&mut g).set_held_slot(Uuid::from_u128(5), 1));
    assert!(held_slots(&c.drain()).is_empty());
    assert_eq!(player(&g, &c).held, 6);
}

#[test]
fn operators_are_persisted_and_the_player_is_told() {
    let state = MemState::default();
    let storage = MemStorage::default();
    let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
    let mut a = loaded(&mut g, "alice", 2);
    let u = a.uuid;
    assert!(!api(&mut g).is_op(u));
    api(&mut g).set_op(u, "alice", true);
    assert!(api(&mut g).is_op(u));
    assert!(api(&mut g).player(u).unwrap().op);
    assert!(a.drain().iter().any(|x| matches!(x, ViewUpdate::Op(true))));
    // A second identical call changes nothing and tells nobody.
    api(&mut g).set_op(u, "alice", true);
    assert!(a.drain().is_empty());
    api(&mut g).save_all();
    assert_eq!(
        state.inner.lock().unwrap().ops,
        vec![OpEntry {
            uuid: u,
            name: "alice".into()
        }]
    );
    let saves = state.inner.lock().unwrap().ops_saves;
    api(&mut g).set_op(u, "alice", true);
    api(&mut g).save_all();
    assert_eq!(
        state.inner.lock().unwrap().ops_saves,
        saves,
        "no write for no change"
    );

    // A restart reads the list back, and the player joins as an operator.
    g.shutdown("restart");
    let mut g2 = persistent(&storage, &state, Arc::new(FlatGenerator));
    assert!(api(&mut g2).is_op(u));
    let mut again = join_as(&mut g2, "alice", u, 2);
    assert!(
        again
            .drain()
            .iter()
            .any(|x| matches!(x, ViewUpdate::Join(i) if i.op))
    );

    api(&mut g2).set_op(u, "alice", false);
    assert!(!api(&mut g2).is_op(u));
    assert!(
        again
            .drain()
            .iter()
            .any(|x| matches!(x, ViewUpdate::Op(false)))
    );
    api(&mut g2).save_all();
    assert!(state.inner.lock().unwrap().ops.is_empty());
}

#[test]
fn operators_can_be_set_for_players_who_are_not_online() {
    let state = MemState::default();
    let storage = MemStorage::default();
    let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
    let ghost = Uuid::from_u128(0xdead);
    assert!(!api(&mut g).is_op(ghost));
    api(&mut g).set_op(ghost, "ghost", true);
    assert!(api(&mut g).is_op(ghost));
    api(&mut g).save_all();
    assert_eq!(state.inner.lock().unwrap().ops.len(), 1);
    // When the player shows up it is an operator.
    let mut c = join_as(&mut g, "ghost", ghost, 2);
    assert!(
        c.drain()
            .iter()
            .any(|x| matches!(x, ViewUpdate::Join(i) if i.op))
    );
    // Removing an operator who is not one is a no-op.
    api(&mut g).set_op(Uuid::from_u128(1), "nobody", false);
    api(&mut g).save_all();
    assert_eq!(state.inner.lock().unwrap().ops.len(), 1);
}

#[test]
fn a_kicked_player_is_still_online_for_the_rest_of_the_tick() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let u = a.uuid;
    a.drain();
    assert!(api(&mut g).kick(u, "first"));
    // Everything is accepted and reported as done; what cannot reach the player is dropped.
    assert!(api(&mut g).player(u).is_some());
    assert_eq!(api(&mut g).online_players().len(), 1);
    assert!(api(&mut g).kick(u, "second"));
    assert!(api(&mut g).teleport(u, at(3.5), look()));
    assert!(api(&mut g).send_message(u, "hello?"));
    assert!(api(&mut g).send_action_bar(u, "hello?"));
    assert!(api(&mut g).send_title(u, "a", "b", 1, 1, 1));
    assert!(api(&mut g).play_sound_to(u, at(0.5), "x", 1.0, 1.0));
    assert!(api(&mut g).set_velocity(u, Velocity::default()));
    assert!(api(&mut g).set_game_mode(u, GameMode::Creative));
    assert!(api(&mut g).set_slot(u, Slot::Inventory(0), some_stack("minecraft:stone", 1)));
    assert_eq!(
        api(&mut g).give_item(u, stack("minecraft:dirt", 1)),
        Some(0)
    );
    assert!(api(&mut g).set_held_slot(u, 2));
    assert!(api(&mut g).set_player_list_name(u, Some("x")));
    assert!(api(&mut g).set_sidebar(u, None));
    assert!(api(&mut g).set_player_list_header_footer(u, "h", "f"));
    g.tick();
    let updates = a.drain();
    assert_eq!(
        disconnects(&updates),
        vec!["first"],
        "exactly one disconnect, the first reason"
    );
    assert!(teleports(&updates).is_empty());
    assert!(messages(&updates).is_empty());
    assert!(api(&mut g).player(u).is_none());
    // Now it is really gone.
    assert!(!api(&mut g).kick(u, "late"));
    assert!(!api(&mut g).teleport(u, at(1.5), look()));
    assert!(!api(&mut g).send_message(u, "late"));
}

#[test]
fn a_player_whose_connection_dropped_is_online_until_the_tick_ends() {
    let (mut g, log) = scripted(|_, _| {});
    let a = loaded(&mut g, "alice", 2);
    let u = a.uuid;
    drop(a.actions);
    drop(a.updates);
    // The tick notices the closed connection after the extension's tick call.
    assert!(
        api(&mut g).send_message(u, "psst"),
        "the failed send closes the player"
    );
    assert!(api(&mut g).player(u).is_some());
    assert!(api(&mut g).kick(u, "x"));
    g.tick();
    assert!(api(&mut g).player(u).is_none());
    assert_eq!(count(&log, "quit"), 1);
}

// =====================================================================================
// 4. Invalid container and health/food API calls answer "not available"
// =====================================================================================

#[test]
fn stage_two_methods_answer_not_available_and_do_not_panic() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    let known = c.uuid;
    let unknown = Uuid::from_u128(31337);
    let before = (inv(&g, &c), player(&g, &c).health, player(&g, &c).food);
    for rows in [0u8, 7, 255] {
        assert_eq!(
            api(&mut g).create_container(rows, "title"),
            None,
            "rows {rows}"
        );
    }
    for id in [ContainerId(0), ContainerId(1), ContainerId(u64::MAX)] {
        assert!(!api(&mut g).remove_container(id));
        assert_eq!(api(&mut g).container_items(id), None);
        assert!(!api(&mut g).set_container_slot(id, 0, some_stack("minecraft:stone", 1)));
        assert!(!api(&mut g).set_container_slot(id, 200, None));
        assert!(api(&mut g).container_viewers(id).is_empty());
        for who in [known, unknown] {
            assert!(!api(&mut g).open_container(who, id));
        }
    }
    assert_eq!(api(&mut g).block_container(BlockPos::new(0, -61, 0)), None);
    assert_eq!(
        api(&mut g).block_container(BlockPos::new(0, 10_000, 0)),
        None
    );
    assert!(!api(&mut g).open_crafting_table(unknown));
    assert!(!api(&mut g).close_container(unknown));
    for who in [known, unknown] {
        assert_eq!(api(&mut g).open_container_of(who), None);
        assert!(!api(&mut g).set_health(who, f32::NAN));
        assert!(!api(&mut g).damage(who, -1.0));
        assert!(!api(&mut g).set_food(who, 255, f32::NAN));
    }
    assert!(!api(&mut g).set_health(unknown, 10.0));
    assert!(!api(&mut g).damage(unknown, 4.0));
    assert!(!api(&mut g).set_food(unknown, 5, 1.0));
    g.tick();
    assert_eq!(
        (inv(&g, &c), player(&g, &c).health, player(&g, &c).food),
        before
    );
    let updates = c.drain();
    assert!(
        !updates.iter().any(|u| matches!(
            u,
            ViewUpdate::OpenContainer { .. }
                | ViewUpdate::CloseContainer
                | ViewUpdate::Health { .. }
        )),
        "nothing was shown: {updates:?}"
    );
    assert_eq!(api(&mut g).player(known).unwrap().health, 20.0);
}

#[test]
fn stage_two_methods_are_safe_inside_a_handler_too() {
    let results = Arc::new(Mutex::new(Vec::new()));
    let r2 = Arc::clone(&results);
    let (mut g, _log) = scripted(move |api, e| {
        if let Event::PlayerChat { player, .. } = e {
            r2.lock().unwrap().push((
                api.create_container(7, "x").is_none(),
                api.open_crafting_table(Uuid::from_u128(31337)),
                api.set_health(*player, 1.0),
                api.damage(*player, 1.0),
                api.set_food(*player, 1, 1.0),
                api.close_container(Uuid::from_u128(31337)),
            ));
        }
    });
    let c = loaded(&mut g, "alice", 2);
    c.send(ClientAction::Chat("x".into()));
    g.tick();
    assert_eq!(
        *results.lock().unwrap(),
        vec![(true, false, true, true, true, false)]
    );
}

// =====================================================================================
// 5. Panics
// =====================================================================================

#[test]
fn a_panic_in_on_start_disables_the_extension_and_the_game_goes_on() {
    let mut g = game(4, 4);
    let log = install(
        &mut g,
        Hooks {
            start: Some(Box::new(|_| panic!("start failure"))),
            ..Hooks::default()
        },
    );
    assert!(g.extension.is_none());
    let mut c = loaded(&mut g, "alice", 2);
    c.send(ClientAction::Chat("hi".into()));
    g.tick();
    assert!(messages(&c.drain()).contains(&"<alice> hi".to_string()));
    assert!(entries(&log).is_empty());
}

#[test]
fn a_panic_in_on_tick_disables_the_extension_and_the_game_goes_on() {
    let mut g = game(4, 4);
    let n = Arc::new(AtomicU32::new(0));
    let n2 = Arc::clone(&n);
    let log = install(
        &mut g,
        Hooks {
            tick: Some(Box::new(move |_| {
                if n2.fetch_add(1, Ordering::Relaxed) == 2 {
                    panic!("tick failure");
                }
            })),
            ..Hooks::default()
        },
    );
    let mut c = join(&mut g, "alice", 2);
    c.send(ClientAction::Loaded);
    c.send(ClientAction::Chat("hi".into()));
    run(&mut g, 6);
    assert!(g.extension.is_none());
    assert_eq!(count(&log, "tick"), 3);
    assert!(messages(&c.drain()).contains(&"<alice> hi".to_string()));
    assert_eq!(g.players.len(), 1);
}

#[test]
fn a_panic_in_on_event_for_pickup_leaves_the_world_consistent() {
    let mut g = game(4, 4);
    let log = install(
        &mut g,
        Hooks {
            event: Some(Box::new(|api, e| {
                if matches!(e, Event::PlayerPickupItem { .. }) {
                    // Half way through: a change, then the failure.
                    assert!(api.set_block(BlockPos::new(6, -60, 6), BlockState::DIRT));
                    panic!("pickup failure");
                }
            })),
            ..Hooks::default()
        },
    );
    let c = survival(&mut g, "alice");
    let id = api(&mut g)
        .spawn_item(at(0.5), stack("minecraft:stone", 5), Velocity::default())
        .unwrap();
    run(&mut g, 20);
    assert!(g.extension.is_none(), "disabled");
    assert_eq!(count(&log, "pickup"), 1, "no further calls");
    // The change made before the panic stays; the pickup went on as if not cancelled; the stone
    // exists exactly once.
    assert_eq!(g.block_at(BlockPos::new(6, -60, 6)), Some(BlockState::DIRT));
    assert_eq!(total_of(&g, &c, "minecraft:stone"), 5);
    assert!(!g.items.contains_key(&id));
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:stone", 5)
    );
    assert_eq!(g.players.len(), 1);
}

#[test]
fn a_panic_in_a_break_event_does_not_cancel_the_break() {
    let mut g = game(4, 4);
    install(
        &mut g,
        Hooks {
            event: Some(Box::new(|_, e| {
                if matches!(e, Event::BlockBreak { .. }) {
                    panic!("break failure");
                }
            })),
            ..Hooks::default()
        },
    );
    let mut c = creative(&mut g, "alice");
    c.drain();
    let pos = BlockPos::new(2, -61, 2);
    c.send(ClientAction::DigStart {
        pos,
        face: Face::Up,
    });
    g.tick();
    assert!(g.extension.is_none());
    assert_eq!(g.block_at(pos), Some(BlockState::AIR));
    assert!(block_changes(&c.drain()).contains(&(pos, BlockState::AIR)));
}

#[test]
fn a_panic_in_the_login_event_lets_the_login_through() {
    let mut g = game(4, 4);
    install(
        &mut g,
        Hooks {
            event: Some(Box::new(|_, e| {
                if matches!(e, Event::PlayerLogin { .. }) {
                    panic!("login failure");
                }
            })),
            ..Hooks::default()
        },
    );
    let result = try_join_as(&mut g, "alice", Uuid::from_u128(3), 2);
    assert!(result.is_ok());
    assert_eq!(g.players.len(), 1);
    assert!(g.extension.is_none());
}

#[test]
fn a_panic_in_on_shutdown_still_saves_and_disconnects_everyone() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
    install(
        &mut g,
        Hooks {
            shutdown: Some(Box::new(|_| panic!("shutdown failure"))),
            ..Hooks::default()
        },
    );
    let mut c = loaded(&mut g, "alice", 2);
    assert!(api(&mut g).set_block(BlockPos::new(3, -60, 3), stone()));
    c.drain();
    g.shutdown("bye");
    assert_eq!(disconnects(&c.drain()), vec!["bye"]);
    assert!(g.players.is_empty());
    assert!(state.inner.lock().unwrap().players.contains_key(&c.uuid));
    assert_eq!(storage.block(BlockPos::new(3, -60, 3)), Some(stone()));
}

/// An extension that panics in `Drop` as well.
struct Bomb;

impl Extension for Bomb {
    fn on_event(&mut self, _: &mut dyn CoreApi, _: &mut Event) {
        panic!("event failure");
    }
}

impl Drop for Bomb {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            panic!("drop failure");
        }
    }
}

#[test]
fn an_extension_that_panics_again_when_dropped_does_not_take_the_game_down() {
    let mut g = game(4, 4);
    g.set_extension(Some(Box::new(Bomb)));
    g.start_extension();
    let mut c = loaded(&mut g, "alice", 2);
    c.send(ClientAction::Chat("x".into()));
    g.tick();
    assert!(g.extension.is_none());
    assert!(messages(&c.drain()).contains(&"<alice> x".to_string()));
}

// =====================================================================================
// 6. Shutdown
// =====================================================================================

#[test]
fn on_shutdown_sees_everybody_then_players_are_saved_and_disconnected_without_quit() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let edit = BlockPos::new(3, -60, 3);
    let log = install(
        &mut g,
        Hooks {
            shutdown: Some(Box::new(move |api| {
                let players = api.online_players();
                s2.lock().unwrap().push(players.len());
                for p in &players {
                    assert!(api.send_message(p.profile.uuid, "server is closing"));
                    // Per-player data saved here still makes it to the storage.
                    assert_eq!(
                        api.give_item(p.profile.uuid, stack("minecraft:diamond", 2)),
                        Some(0)
                    );
                }
                assert!(api.set_block(edit, stone()));
            })),
            ..Hooks::default()
        },
    );
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    give(
        &mut g,
        &a,
        Slot::Inventory(1),
        some_stack("minecraft:stone", 7),
    );
    {
        let i = index_of(&g, &a);
        g.players[i].position = at(5.5);
    }
    a.drain();
    b.drain();
    g.shutdown("closing time");

    assert_eq!(*seen.lock().unwrap(), vec![2]);
    assert_eq!(count(&log, "quit"), 0, "no quit events at shutdown");
    assert_eq!(count(&log, "shutdown:2"), 1);
    assert!(g.players.is_empty());
    assert_eq!(g.shared.player_count.load(Ordering::Relaxed), 0);
    for client in [&mut a, &mut b] {
        let updates = client.drain();
        let msg = updates
            .iter()
            .position(|u| is_message(u, "server is closing"))
            .expect("the message reaches the player");
        let bye = updates
            .iter()
            .position(
                |u| matches!(u, ViewUpdate::Disconnect { reason } if reason == "closing time"),
            )
            .expect("disconnected");
        assert!(
            msg < bye,
            "messages sent in on_shutdown come before the disconnect"
        );
        assert_eq!(disconnects(&updates).len(), 1);
    }

    let inner = state.inner.lock().unwrap();
    for (uuid, name) in [(a.uuid, "alice"), (b.uuid, "bob")] {
        let data = inner
            .players
            .get(&uuid)
            .unwrap_or_else(|| panic!("{name} saved"));
        assert!(
            data.inventory
                .iter()
                .any(|(_, s)| *s == stack("minecraft:diamond", 2)),
            "{name}: what on_shutdown gave is saved"
        );
    }
    let alice = &inner.players[&a.uuid];
    assert_eq!(alice.position, at(5.5));
    assert!(alice.inventory.contains(&(1, stack("minecraft:stone", 7))));
    assert!(inner.world.is_some());
    assert!(inner.world_saves >= 1);
    drop(inner);
    // The final chunk save: the edit of on_shutdown is on disk and the storage was flushed.
    assert_eq!(storage.block(edit), Some(stone()));
    assert!(storage.inner.lock().unwrap().flushes >= 1);
}

#[test]
fn shutdown_writes_every_changed_chunk_including_unviewed_ones() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
    let c = loaded(&mut g, "alice", 2);
    let near = BlockPos::new(3, -60, 3);
    // Held in the cache by the viewer, and one loaded only for the call.
    assert!(api(&mut g).set_block(near, stone()));
    let far = BlockPos::new(2000, -60, 2000);
    assert!(api(&mut g).set_block(far, BlockState::BEDROCK));
    g.shutdown("bye");
    assert_eq!(storage.block(near), Some(stone()));
    assert_eq!(storage.block(far), Some(BlockState::BEDROCK));
    assert!(storage.inner.lock().unwrap().flushes >= 1);
    drop(c);
}

#[test]
fn shutdown_returns_the_cursor_and_grid_to_the_saved_inventory() {
    let storage = MemStorage::default();
    let state = MemState::default();
    let mut g = persistent(&storage, &state, Arc::new(FlatGenerator));
    let c = loaded(&mut g, "alice", 2);
    give(&mut g, &c, Slot::Cursor, some_stack("minecraft:stone", 5));
    give(&mut g, &c, Slot::Craft(0), some_stack("minecraft:dirt", 2));
    g.shutdown("bye");
    let inner = state.inner.lock().unwrap();
    let data = &inner.players[&c.uuid];
    let sum = |name: &str| -> u32 {
        data.inventory
            .iter()
            .filter(|(_, s)| s.item == item_id(name))
            .map(|(_, s)| u32::from(s.count))
            .sum()
    };
    assert_eq!(sum("minecraft:stone"), 5, "the cursor stack is not lost");
    assert_eq!(sum("minecraft:dirt"), 2, "the grid is not lost");
}

#[test]
fn the_server_builder_saves_players_and_chunks_on_a_console_stop() {
    use crate::Server;
    let storage = MemStorage::default();
    let state = MemState::default();
    let threads = Arc::new(Mutex::new(Vec::new()));
    let t2 = Arc::clone(&threads);
    let edit = BlockPos::new(3, -60, 3);
    let (script, log) = script(move |api, e| {
        t2.lock().unwrap().push(thread_name());
        if let Event::PlayerJoin { player, .. } = e {
            assert_eq!(
                api.give_item(*player, stack("minecraft:diamond", 1)),
                Some(0)
            );
            assert!(api.set_block(edit, stone()));
        }
    });
    let config = CoreConfig {
        autosave_ticks: 0,
        worker_threads: 2,
        ..CoreConfig::default()
    };
    let handle = Server::builder(config)
        .storage(Box::new(storage.clone()))
        .state_storage(Box::new(state.clone()))
        .extension(Box::new(script))
        .spawn();
    let uuid = Uuid::from_u128(0xabc);
    let (reply, rx) = oneshot::channel();
    handle.join(JoinRequest {
        address: None,
        profile: profile("zed", uuid),
        view_distance: 2,
        reply,
    });
    let mut connection = rx.blocking_recv().unwrap().unwrap();
    assert!(matches!(
        connection.updates.blocking_recv(),
        Some(ViewUpdate::Join(_))
    ));
    assert!(handle.console_command("stop".into()));
    handle.wait();
    assert!(handle.is_finished());
    assert!(!handle.has_panicked());
    let log = entries(&log);
    assert_eq!(log[0], "start@composter-tick");
    assert_eq!(log.last().unwrap(), "shutdown:1");
    assert!(!log.iter().any(|e| e == "quit"));
    assert!(threads.lock().unwrap().iter().all(|t| t == "composter-tick"));
    let mut disconnected = false;
    while let Ok(update) = connection.updates.try_recv() {
        disconnected |= matches!(update, ViewUpdate::Disconnect { .. });
    }
    assert!(disconnected);
    let inner = state.inner.lock().unwrap();
    assert!(
        inner.players[&uuid]
            .inventory
            .iter()
            .any(|(_, s)| *s == stack("minecraft:diamond", 1))
    );
    drop(inner);
    assert_eq!(storage.block(edit), Some(stone()));
    assert!(storage.inner.lock().unwrap().flushes >= 1);
    assert_eq!(handle.player_count(), 0);
}

#[test]
fn a_shutdown_command_to_the_handle_runs_on_shutdown_too() {
    use crate::Server;
    let (script, log) = script(|_, _| {});
    let handle = Server::builder(CoreConfig::default())
        .extension(Box::new(script))
        .spawn();
    handle.shutdown();
    handle.wait();
    let log = entries(&log);
    assert_eq!(log[0], "start@composter-tick");
    assert_eq!(log.last().unwrap(), "shutdown:0");
}

#[test]
fn equipment_slots_are_unaffected_by_event_cancellation_for_observers() {
    // A cancelled held-slot change must not change what observers see in the player's hand.
    let (mut g, _log) = scripted(|_, e| {
        if let Event::PlayerHeldSlot { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    let a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 1),
    );
    give(
        &mut g,
        &a,
        Slot::Inventory(1),
        some_stack("minecraft:dirt", 1),
    );
    g.tick();
    b.drain();
    a.send(ClientAction::SetHeldSlot(1));
    g.tick();
    assert!(!b.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::EntityEquipment {
            slot: EquipmentSlot::MainHand,
            ..
        }
    )));
}

#[test]
fn item_state_round_trips_and_owner_limits_pickup() {
    let (mut g, _log) = scripted(|_, _| {});
    let c = survival(&mut g, "alice");
    let id = api(&mut g)
        .spawn_item(at(0.5), stack("minecraft:stone", 5), Velocity::default())
        .unwrap();
    let mut state = api(&mut g).item_state(id).unwrap();
    assert!(state.gravity && state.owner.is_none() && state.thrower.is_none());
    assert!(!state.unlimited_lifetime);
    let someone_else = uuid::Uuid::from_u128(7);
    state.owner = Some(someone_else);
    state.thrower = Some(someone_else);
    state.pickup_delay = 0;
    state.unlimited_lifetime = true;
    state.gravity = false;
    assert!(api(&mut g).set_item_state(id, state));
    assert_eq!(api(&mut g).item_state(id), Some(state));
    assert_eq!(api(&mut g).item_state(id + 1000), None);

    run(&mut g, 20);
    assert!(g.items.contains_key(&id), "reserved for another player");

    state.owner = None;
    assert!(api(&mut g).set_item_state(id, state));
    run(&mut g, 20);
    assert!(!g.items.contains_key(&id), "anybody may take it now");
    assert_eq!(total_of(&g, &c, "minecraft:stone"), 5);
}

#[test]
fn item_despawn_fires_an_event_that_can_veto_and_unlimited_items_stay() {
    let despawns = Arc::new(Mutex::new(0usize));
    let d2 = Arc::clone(&despawns);
    let (mut g, _log) = scripted(move |_, e| {
        if let Event::ItemDespawn { cancelled, .. } = e {
            let mut n = d2.lock().unwrap();
            *n += 1;
            *cancelled = *n == 1;
        }
    });
    // A player keeps the chunk loaded; the long pickup delay keeps the items out of the inventory.
    let _c = survival(&mut g, "alice");
    let kept = api(&mut g)
        .spawn_item(at(0.5), stack("minecraft:stone", 1), Velocity::default())
        .unwrap();
    let mut state = api(&mut g).item_state(kept).unwrap();
    state.unlimited_lifetime = true;
    state.pickup_delay = 100_000;
    state.age = 5990;
    assert!(api(&mut g).set_item_state(kept, state));
    let doomed = api(&mut g)
        .spawn_item(at(2.5), stack("minecraft:dirt", 1), Velocity::default())
        .unwrap();
    let mut state = api(&mut g).item_state(doomed).unwrap();
    state.pickup_delay = 100_000;
    state.age = 5990;
    assert!(api(&mut g).set_item_state(doomed, state));

    run(&mut g, 20);
    assert!(
        g.items.contains_key(&kept),
        "unlimited lifetime never despawns"
    );
    assert!(
        g.items.contains_key(&doomed),
        "the first despawn was vetoed"
    );
    assert_eq!(*despawns.lock().unwrap(), 1);
    assert!(
        api(&mut g).item_state(doomed).unwrap().age < 20,
        "a veto restarts the clock"
    );

    let mut state = api(&mut g).item_state(doomed).unwrap();
    state.age = 5990;
    assert!(api(&mut g).set_item_state(doomed, state));
    run(&mut g, 20);
    assert!(!g.items.contains_key(&doomed), "not vetoed the second time");
    assert_eq!(*despawns.lock().unwrap(), 2);
}

#[test]
fn send_view_reaches_only_the_named_player_and_entity_views_reach_observers() {
    use crate::session::{EntityStatus, Hand};
    let (mut g, _log) = scripted(|_, _| {});
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    g.tick();
    a.drain();
    b.drain();
    let a_id = api(&mut g).player(a.uuid).unwrap().entity_id;

    assert!(api(&mut g).send_view(
        a.uuid,
        ViewUpdate::Transfer {
            host: "example.org".into(),
            port: 25570
        }
    ));
    assert!(!api(&mut g).send_view(
        Uuid::from_u128(77),
        ViewUpdate::OpenBook { hand: Hand::Main }
    ));
    g.tick();
    assert!(
        a.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Transfer { port: 25570, .. }))
    );
    assert!(
        !b.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Transfer { .. })),
        "a view update is private to its player"
    );

    // An animation of alice is seen by alice herself and by bob, who sees her.
    assert!(api(&mut g).broadcast_entity_view(
        a_id,
        ViewUpdate::EntityStatus {
            entity_id: a_id,
            status: EntityStatus::Hurt
        }
    ));
    assert!(!api(&mut g).broadcast_entity_view(
        999_999,
        ViewUpdate::EntitySwing {
            entity_id: 999_999,
            hand: Hand::Main
        }
    ));
    g.tick();
    let hurt = |u: &ViewUpdate| {
        matches!(
            u,
            ViewUpdate::EntityStatus {
                status: EntityStatus::Hurt,
                ..
            }
        )
    };
    assert!(a.drain().iter().any(hurt));
    assert!(b.drain().iter().any(hurt));
}

#[test]
fn recipe_book_api_unlocks_only_vanilla_recipes() {
    let (mut g, _log) = scripted(|_, _| {});
    let mut a = loaded(&mut g, "alice", 2);
    a.drain();
    let before = api(&mut g).recipe_book(a.uuid).unwrap();
    assert!(!before.iter().any(|r| r == "minecraft:oak_planks"));
    let names = vec![
        "minecraft:oak_planks".to_owned(),
        "someplugin:thing".to_owned(),
    ];
    assert_eq!(api(&mut g).unlock_recipes(a.uuid, &names, true), Some(1));
    assert_eq!(
        api(&mut g).unlock_recipes(a.uuid, &names, true),
        Some(0),
        "already known"
    );
    assert!(
        api(&mut g)
            .recipe_book(a.uuid)
            .unwrap()
            .iter()
            .any(|r| r == "minecraft:oak_planks")
    );
    g.tick();
    assert!(a.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::RecipeBookAdd { recipes, .. }
            if recipes.iter().any(|(n, _)| n == "minecraft:oak_planks")
    )));
    assert_eq!(api(&mut g).unlock_recipes(a.uuid, &names, false), Some(1));
    assert_eq!(
        api(&mut g).unlock_recipes(Uuid::from_u128(5), &names, true),
        None
    );
    assert!(api(&mut g).recipe_book(Uuid::from_u128(5)).is_none());
}

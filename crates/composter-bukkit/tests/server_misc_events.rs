//! A real plugin JVM on the native core: the chat, custom click, server link, map, sculk game event, remote
//! console (RCON command path) and hide/show behaviour (`PlayerChatEvent`, `PlayerCustomClickEvent`,
//! `PlayerLinksSendEvent`, `MapInitializeEvent`, `BlockReceiveGameEvent`, `RemoteServerCommandEvent`,
//! `Player.hidePlayer`/`showPlayer`).

mod support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::session::{ClientAction, Edition, JoinRequest, PlayerConnection, PlayerProfile, ViewUpdate};
use composter_world::Position;
use composter_core::{CoreConfig, Server};
use support::{LogCapture, repo_root};
use uuid::Uuid;

fn wait_for(logs: &LogCapture, server: &composter_core::ServerHandle, needle: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline
        && !server.is_finished()
        && logs.count_containing(needle) == 0
        && logs.count_containing("FAILED") == 0
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    logs.count_containing(needle) > 0
}

/// Runs `/smprobe <step>` and waits for its report line.
fn step(logs: &LogCapture, server: &composter_core::ServerHandle, step: &str, report: &str) {
    assert!(server.console_command(format!("smprobe {step}")));
    assert!(wait_for(logs, server, report), "smprobe {step}: {:#?}", logs.snapshot());
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn connect(server: &composter_core::ServerHandle, name: &str, id: u128) -> PlayerConnection {
    let (reply, rx) = tokio::sync::oneshot::channel();
    server.join(JoinRequest {
        address: None,
        profile: PlayerProfile {
            uuid: Uuid::from_u128(id),
            name: name.into(),
            edition: Edition::Java,
            properties: vec![],
            skin: None,
            bedrock_skin: None,
            skin_parts: composter_core::session::ALL_SKIN_PARTS,
        },
        view_distance: 2,
        reply,
    });
    let connection = rx.blocking_recv().unwrap().unwrap();
    connection.actions.blocking_send(ClientAction::Loaded).unwrap();
    connection
}

fn drain(connection: &mut PlayerConnection, into: &mut Vec<ViewUpdate>) {
    while let Ok(update) = connection.updates.try_recv() {
        into.push(update);
    }
}

#[test]
fn plugins_see_chat_clicks_links_maps_sculk_remote_commands_and_hiding_on_the_native_core() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("server-misc-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit server misc events: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit server misc events: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    let logs = LogCapture::install();
    let server = Server::builder(CoreConfig::default())
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    // The probe listens from here on, so it sees the joins below.
    step(&logs, &server, "register", "smprobe registered");

    let mut walker = connect(&server, "walker", 88);
    let mut seen = Vec::new();
    pause(500);
    step(&logs, &server, "links-check", "smprobe links verified");
    drain(&mut walker, &mut seen);
    assert!(
        seen.iter().any(|u| matches!(u, ViewUpdate::ServerLinks(links)
            if links.iter().any(|(_, label, url)| label == "Probe" && url == "https://example.org/probe"))),
        "the link the plugin added was sent to the joining player: {seen:#?}"
    );

    // Legacy chat: after the async event, and its format and message reach the players.
    seen.clear();
    step(&logs, &server, "chat", "smprobe chat verified");
    pause(200);
    drain(&mut walker, &mut seen);
    assert!(
        seen.iter().any(|u| matches!(u, ViewUpdate::SystemMessage(m) if m == "[legacy] walker: [T] hello!")),
        "the legacy event's format and message were used: {seen:#?}"
    );

    // A custom click action of a dialog button.
    for (id, payload) in [("mcs:probe", Some(composter_nbt::Tag::Compound(composter_nbt::Compound::new().with("n", 4i32)))), ("mcs:bare", None)] {
        walker.actions.blocking_send(ClientAction::CustomClick { id: id.into(), payload }).unwrap();
    }
    pause(300);
    step(&logs, &server, "click-check", "smprobe click verified");

    // A map made through the API.
    step(&logs, &server, "map", "smprobe map verified");

    // A sculk sensor in range of the player's steps is offered the vibrations.
    step(&logs, &server, "sensor-setup", "smprobe sensor-setup done");
    for x in [1.5, 2.5, 3.5, 2.5, 1.5, 2.5, 3.5] {
        walker
            .actions
            .blocking_send(ClientAction::Move {
                position: Some(Position { x, y: -60.0, z: 0.5 }),
                rotation: None,
                on_ground: true,
            })
            .unwrap();
        pause(120);
    }
    pause(300);
    step(&logs, &server, "sensor-check", "smprobe sensor verified");

    // A remote console runs a plugin command as the `Rcon` sender and gets what it was sent.
    let answer = server.rcon_command("smprobe rcon".to_owned()).expect("the core answers");
    assert!(answer.contains("rcon says hi to Rcon"), "{answer:?}");
    assert!(!answer.contains("FAILED"), "{answer:?}");
    let plain = server.rcon_command("list".to_owned()).expect("the core answers");
    assert!(plain.contains("players online") || plain.contains("max of"), "a core command still answers: {plain:?}");

    // Hiding a player removes it from the viewer's world and tab list; showing brings it back.
    let mut peer = connect(&server, "peer", 89);
    pause(600);
    seen.clear();
    drain(&mut walker, &mut seen);
    let peer_id = seen
        .iter()
        .find_map(|u| match u {
            ViewUpdate::EntitySpawn(s) if s.kind == composter_core::session::EntityKind::Player => Some(s.entity_id),
            _ => None,
        })
        .expect("walker sees peer first");
    seen.clear();
    step(&logs, &server, "hide", "smprobe hide done true");
    pause(300);
    drain(&mut walker, &mut seen);
    assert!(seen.iter().any(|u| matches!(u, ViewUpdate::EntityDespawn(ids) if ids == &[peer_id])), "{seen:#?}");
    assert!(
        seen.iter().any(|u| matches!(u, ViewUpdate::PlayerListRemove(ids) if ids == &[Uuid::from_u128(89)])),
        "the peer left the viewer's tab list: {seen:#?}"
    );
    pause(500);
    seen.clear();
    drain(&mut walker, &mut seen);
    assert!(
        !seen.iter().any(|u| matches!(u, ViewUpdate::EntitySpawn(s) if s.entity_id == peer_id)),
        "a hidden player is not tracked again: {seen:#?}"
    );
    let mut peer_seen = Vec::new();
    drain(&mut peer, &mut peer_seen);
    assert!(
        !peer_seen.iter().any(|u| matches!(u, ViewUpdate::EntityDespawn(_))),
        "the peer still sees the walker: hiding is per viewer"
    );
    step(&logs, &server, "show", "smprobe show done true");
    pause(600);
    drain(&mut walker, &mut seen);
    assert!(
        seen.iter().any(|u| matches!(u, ViewUpdate::PlayerListAdd(e) if e.iter().any(|x| x.profile.uuid == Uuid::from_u128(89)))),
        "back in the tab list: {seen:#?}"
    );
    assert!(
        seen.iter().any(|u| matches!(u, ViewUpdate::EntitySpawn(s) if s.entity_id == peer_id)),
        "and spawned again: {seen:#?}"
    );

    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
}

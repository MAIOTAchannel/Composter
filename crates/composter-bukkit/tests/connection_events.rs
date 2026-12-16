//! The connection events on a real JVM and the native core: the async and legacy pre-login events (refusals
//! reach the join reply), the server list ping, the command list, tab completion, locale changes and resource
//! pack answers. The probe in the test plugin logs what it sees (`conn ...`).

mod support;

use std::net::IpAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use composter_bukkit::{BukkitConfig, BukkitExtension};
use composter_core::extension::ServerListPing;
use composter_core::session::{
    ALL_SKIN_PARTS, ClientAction, Edition, JoinError, JoinRequest, PlayerConnection, PlayerProfile,
    ResourcePackStatus, ViewUpdate,
};
use composter_core::{CoreConfig, Server, ServerHandle};
use support::{LogCapture, repo_root};
use uuid::Uuid;

fn wait_for(logs: &LogCapture, server: &ServerHandle, needle: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline && !server.is_finished() && logs.count_containing(needle) == 0 {
        std::thread::sleep(Duration::from_millis(20));
    }
    logs.count_containing(needle) > 0
}

fn try_join(server: &ServerHandle, name: &str, n: u128) -> Result<PlayerConnection, JoinError> {
    let (reply, rx) = tokio::sync::oneshot::channel();
    server.join(JoinRequest {
        profile: PlayerProfile {
            uuid: Uuid::from_u128(n),
            name: name.to_owned(),
            edition: Edition::Java,
            properties: Vec::new(),
            skin: None,
            bedrock_skin: None,
            skin_parts: ALL_SKIN_PARTS,
        },
        view_distance: 2,
        address: Some("203.0.113.7".parse::<IpAddr>().unwrap()),
        reply,
    });
    rx.blocking_recv().expect("the core answers")
}

/// Waits for an update `pick` accepts; the core and the plugins answer within a few ticks.
fn wait_update<T>(
    connection: &mut PlayerConnection,
    mut pick: impl FnMut(&ViewUpdate) -> Option<T>,
) -> Option<T> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        match connection.updates.try_recv() {
            Ok(update) => {
                if let Some(found) = pick(&update) {
                    return Some(found);
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    None
}

#[test]
fn connection_events_reach_plugins_and_their_changes_take_effect() {
    let root = repo_root();
    let plugins = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("connection-events-plugins-{}", std::process::id()));
    let plugin = root.join("bridge/test-plugin/target/composter-test-plugin.jar");
    let config = BukkitConfig::new(
        root.join(".tools/jdk-25"),
        root.join("bridge/target/composter-bridge.jar"),
        root.join("bridge/target/libs"),
        plugins.clone(),
    );
    if let Err(error) = config.validate() {
        eprintln!("SKIPPED Bukkit connection events: {error}");
        return;
    }
    if !plugin.is_file() {
        eprintln!("SKIPPED Bukkit connection events: plugin jar is not built");
        return;
    }
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::copy(plugin, plugins.join("composter-test-plugin.jar")).unwrap();

    let logs = LogCapture::install();
    let server = Server::builder(CoreConfig::default())
        .extension(Box::new(BukkitExtension::new(config)))
        .spawn();
    // Before the probe is on the plugin changes nothing: this player sees the plugin's command.
    let mut base = try_join(&server, "Base", 0x0f).expect("base joins");
    let names = wait_update(&mut base, |u| match u {
        // The plugin's commands arrive with the permission sync that follows the join.
        ViewUpdate::Commands(list) if list.iter().any(|c| c.name == "status") => {
            Some(list.iter().map(|c| c.name.clone()).collect::<Vec<_>>())
        }
        _ => None,
    })
    .expect("a command list");
    assert!(names.iter().any(|n| n == "hello"), "{names:?}");
    assert!(server.console_command("connprobe on".to_owned()));
    assert!(wait_for(&logs, &server, "conn probe on"), "{:#?}", logs.snapshot());

    // The async event refuses with its message, off the primary thread, with the client's address.
    match try_join(&server, "Mallory", 0x10) {
        Err(JoinError::Refused(message)) => assert_eq!(message, "Mallory is not welcome"),
        other => panic!("expected a refusal, got {:?}", other.map(|_| ())),
    }
    assert!(
        logs.count_containing("conn async-prelogin Mallory async=true primary=false address=203.0.113.7") > 0,
        "{:#?}",
        logs.snapshot()
    );
    // It also reached the legacy event (a listener exists), which saw the refused result.
    assert!(logs.count_containing("conn legacy-prelogin Mallory primary=true result=KICK_BANNED") > 0);

    // The legacy event runs on the primary thread and can refuse a login the async one allowed.
    match try_join(&server, "Trudy", 0x11) {
        Err(JoinError::Refused(message)) => assert_eq!(message, "legacy says no"),
        other => panic!("expected a refusal, got {:?}", other.map(|_| ())),
    }
    assert!(logs.count_containing("conn async-prelogin Trudy async=true primary=false") > 0);

    // A normal login goes through and receives the command list the plugin trimmed.
    let mut alice = try_join(&server, "Alice", 0x12).expect("alice joins");
    let _hidden = try_join(&server, "Hidden", 0x13).expect("hidden joins");
    let names = wait_update(&mut alice, |u| match u {
        ViewUpdate::Commands(list) if list.iter().any(|c| c.name == "status") => {
            Some(list.iter().map(|c| c.name.clone()).collect::<Vec<_>>())
        }
        _ => None,
    })
    .expect("a command list with the plugin's commands");
    assert!(!names.iter().any(|n| n == "hello"), "{names:?}");
    assert!(names.iter().any(|n| n == "help"), "{names:?}");
    assert!(logs.count_containing("conn command-send Alice") > 0);

    // Tab completion: replaced by the plugin; a cancelled request is not answered.
    alice.actions.try_send(ClientAction::CommandSuggestions { id: 5, input: "/zz".into() }).unwrap();
    let matches = wait_update(&mut alice, |u| match u {
        ViewUpdate::CommandSuggestions { id: 5, matches, .. } => Some(matches.clone()),
        _ => None,
    })
    .expect("suggestions");
    assert_eq!(matches, vec!["probe-a".to_string(), "probe-b".to_string()]);
    alice.actions.try_send(ClientAction::CommandSuggestions { id: 6, input: "/cancel".into() }).unwrap();
    assert!(wait_for(&logs, &server, "conn tab /cancel"));
    alice.actions.try_send(ClientAction::CommandSuggestions { id: 7, input: "/zz".into() }).unwrap();
    // Answers arrive in order: id 7 is the next one, so id 6 was never answered.
    let next = wait_update(&mut alice, |u| match u {
        ViewUpdate::CommandSuggestions { id, .. } => Some(*id),
        _ => None,
    });
    assert_eq!(next, Some(7));

    // Locale: the first value of the play state differs from the default, so it is a change.
    alice.actions.try_send(ClientAction::InitialLocale("ja_jp".into())).unwrap();
    alice.actions.try_send(ClientAction::Locale("ja_jp".into())).unwrap();
    alice.actions.try_send(ClientAction::Locale("fr_fr".into())).unwrap();
    assert!(wait_for(&logs, &server, "conn locale Alice fr_fr"), "{:#?}", logs.snapshot());
    assert_eq!(logs.count_containing("conn locale Alice ja_jp"), 0);

    // Resource pack answers carry the pack and the status.
    let pack = Uuid::from_u128(0xabc);
    alice
        .actions
        .try_send(ClientAction::ResourcePackStatus { pack, status: ResourcePackStatus::FailedDownload })
        .unwrap();
    assert!(
        wait_for(&logs, &server, &format!("conn pack Alice FAILED_DOWNLOAD {pack}")),
        "{:#?}",
        logs.snapshot()
    );

    // The server list ping, from a thread that is not the tick thread: motd, maximum and sample.
    std::thread::sleep(Duration::from_millis(200)); // the plugin host's online snapshot catches up
    let hooks = server.connection_hooks().expect("hooks");
    let mut ping = ServerListPing {
        address: "198.51.100.2".parse().unwrap(),
        hostname: "play.example.org".into(),
        motd: "A Rust Minecraft server".into(),
        max_players: 20,
        online_players: 3,
        players: Vec::new(),
    };
    hooks.server_list_ping(&mut ping);
    assert_eq!(ping.motd, "Probe MOTD");
    assert_eq!(ping.max_players, 42);
    assert_eq!(ping.online_players, 2, "the hidden player is not counted");
    assert_eq!(
        ping.players,
        vec![
            (Uuid::from_u128(0x0f), "Base".to_owned()),
            (Uuid::from_u128(0x12), "Alice".to_owned())
        ]
    );
    assert!(logs.count_containing("conn ping primary=false host=play.example.org") > 0);

    server.shutdown();
    server.wait();
    assert!(!server.has_panicked());
}
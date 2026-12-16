//! Connection-related extension events: the pre-login events, `PlayerCommandSend`, `TabComplete`, locale
//! changes and resource pack answers.

use std::sync::{Arc, Mutex};

use super::*;
use crate::extension::{CoreApi, Event, PreLoginDecision, PreLoginResult};
use crate::session::{CommandInfo, PlayerConnection, ResourcePackStatus};

fn api(g: &mut Game) -> &mut dyn CoreApi {
    g
}

fn request(name: &str, uuid: Uuid) -> (JoinRequest, oneshot::Receiver<Result<PlayerConnection, JoinError>>) {
    let (reply, rx) = oneshot::channel();
    (
        JoinRequest { address: None, profile: profile(name, uuid), view_distance: 2, reply },
        rx,
    )
}

fn command_names(updates: &[ViewUpdate]) -> Vec<Vec<String>> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Commands(list) => Some(list.iter().map(|c| c.name.clone()).collect()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_pre_login_event_fires_first_and_a_refusing_verdict_ends_the_login() {
    let (mut g, log) = scripted(|_, e| {
        if let Event::PlayerPreLogin { name, decision, .. } = e
            && name == "mallory"
        {
            decision.result = PreLoginResult::KickBanned;
            decision.message = "banned by a plugin".into();
        }
    });
    // A login without a verdict (no async hook) does not fire the event.
    let _alice = join(&mut g, "alice", 2);
    assert_eq!(count(&log, "pre_login"), 0);

    let (req, mut rx) = request("mallory", Uuid::from_u128(0x61));
    g.join_with(req, Some(PreLoginDecision::default()));
    assert!(matches!(rx.try_recv().unwrap(), Err(JoinError::Refused(m)) if m == "banned by a plugin"));
    // Before the login event and without taking a slot.
    assert_eq!(count(&log, "pre_login"), 1);
    assert_eq!(count(&log, "login"), 1, "only alice reached the login event");
    assert!(g.pending_joins.is_empty());

    // The verdict of the async hook is carried along and the event may overrule it.
    let (req, mut rx) = request("bob", Uuid::from_u128(0x62));
    g.join_with(
        req,
        Some(PreLoginDecision { result: PreLoginResult::KickWhitelist, message: "not on the list".into() }),
    );
    assert!(matches!(rx.try_recv().unwrap(), Err(JoinError::Refused(m)) if m == "not on the list"));
}

#[test]
fn a_legacy_listener_can_allow_what_the_async_hook_refused() {
    let (mut g, _log) = scripted(|_, e| {
        if let Event::PlayerPreLogin { decision, .. } = e {
            *decision = PreLoginDecision::default();
        }
    });
    let (req, mut rx) = request("carol", Uuid::from_u128(0x63));
    g.join_with(
        req,
        Some(PreLoginDecision { result: PreLoginResult::KickOther, message: "async no".into() }),
    );
    assert!(rx.try_recv().unwrap().is_ok());
}

#[test]
fn command_send_removes_names_from_the_tree_at_join_and_on_every_resend() {
    let (mut g, log) = scripted(|_, e| {
        if let Event::PlayerCommandSend { commands, .. } = e {
            commands.retain(|c| c != "give" && c != "home");
        }
    });
    let mut a = join(&mut g, "alice", 2);
    assert_eq!(count(&log, "command_send"), 1);
    let first = command_names(&a.drain());
    assert_eq!(first.len(), 1);
    assert!(!first[0].iter().any(|c| c == "give"));
    assert!(first[0].iter().any(|c| c == "help"), "other commands stay: {:?}", first[0]);

    // Granting op re-sends the tree through the event.
    api(&mut g).set_op(a.uuid, "alice", true);
    let again = command_names(&a.drain());
    assert_eq!(again.len(), 1);
    assert!(again[0].iter().any(|c| c == "kill"), "op commands are offered: {:?}", again[0]);
    assert!(!again[0].iter().any(|c| c == "give"), "give stays hidden: {:?}", again[0]);
    assert_eq!(count(&log, "command_send"), 2);
}

#[test]
fn command_changes_made_inside_an_extension_call_go_through_the_event_afterwards() {
    let (mut g, log) = scripted(|api, e| {
        match e {
            Event::PlayerChat { message, cancelled, .. } if message == "sync" => {
                api.set_commands(vec![CommandInfo {
                    name: "home".into(),
                    description: "go home".into(),
                    is_extension: true,
                    requires_permission: false,
                }]);
                *cancelled = true;
            }
            Event::PlayerCommandSend { commands, .. } => commands.retain(|c| c != "home"),
            _ => {}
        }
    });
    let mut a = loaded(&mut g, "alice", 2);
    a.drain();
    let before = count(&log, "command_send");
    a.send(ClientAction::Chat("sync".into()));
    step(&mut g);
    assert_eq!(count(&log, "command_send"), before + 1, "fired once the call returned");
    let lists = command_names(&a.drain());
    assert_eq!(lists.len(), 1, "one tree, not an unfiltered one before the event");
    assert!(!lists[0].iter().any(|c| c == "home"));
}

#[test]
fn tab_complete_can_replace_completions_and_cancelling_sends_nothing() {
    let cancel = Arc::new(Mutex::new(false));
    let cancel2 = Arc::clone(&cancel);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = Arc::clone(&seen);
    let (mut g, _log) = scripted(move |_, e| {
        if let Event::TabComplete { player, buffer, completions, cancelled } = e {
            seen2.lock().unwrap().push((*player, buffer.clone(), completions.clone()));
            if *cancel2.lock().unwrap() {
                *cancelled = true;
            } else {
                *completions = vec!["zeta".into(), "alpha".into()];
            }
        }
    });
    let mut a = loaded(&mut g, "alice", 2);
    a.drain();
    a.send(ClientAction::CommandSuggestions { id: 7, input: "/he".into() });
    step(&mut g);
    let got: Vec<_> = a
        .drain()
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::CommandSuggestions { id, start, length, matches } => Some((id, start, length, matches)),
            _ => None,
        })
        .collect();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].0, got[0].1, got[0].2), (7, 1, 2), "the replaced range is the typed word");
    assert_eq!(got[0].3, vec!["alpha".to_string(), "zeta".to_string()]);
    let seen_now = seen.lock().unwrap().clone();
    assert_eq!(seen_now[0].0, a.uuid);
    assert_eq!(seen_now[0].1, "/he", "the buffer keeps its slash");
    assert!(seen_now[0].2.iter().any(|c| c == "help"), "the core's own completions come first");

    *cancel.lock().unwrap() = true;
    a.send(ClientAction::CommandSuggestions { id: 8, input: "/he".into() });
    step(&mut g);
    assert!(
        !a.drain().iter().any(|u| matches!(u, ViewUpdate::CommandSuggestions { .. })),
        "a cancelled completion is not answered"
    );
}

type Seen = Arc<Mutex<Vec<(String, Vec<String>, Vec<f64>)>>>;

fn occurrences(g: &mut Game, kinds: &'static [&'static str]) -> Seen {
    let seen: Seen = Arc::default();
    let seen2 = Arc::clone(&seen);
    let (script, _log) = script(move |_, e| {
        if let Event::Occurrence { kind, strs, nums, .. } = e
            && kinds.contains(kind)
        {
            seen2.lock().unwrap().push(((*kind).to_owned(), strs.clone(), nums.clone()));
        }
    });
    g.set_extension(Some(Box::new(script)));
    g.start_extension();
    seen
}

#[test]
fn only_a_changed_locale_fires_an_event_and_the_initial_one_is_silent() {
    let mut g = game(4, 4);
    let seen = occurrences(&mut g, &["locale_change"]);
    let a = loaded(&mut g, "alice", 2);
    a.send(ClientAction::InitialLocale("ja_jp".into()));
    a.send(ClientAction::Locale("ja_jp".into()));
    step(&mut g);
    assert!(seen.lock().unwrap().is_empty(), "the join-time language is not a change");
    a.send(ClientAction::Locale("de_de".into()));
    a.send(ClientAction::Locale("de_de".into()));
    step(&mut g);
    assert_eq!(
        *seen.lock().unwrap(),
        vec![("locale_change".to_string(), vec![a.uuid.to_string(), "de_de".to_string()], vec![])]
    );
    let i = index_of(&g, &a);
    assert_eq!(g.players[i].locale, "de_de");
}

#[test]
fn the_default_locale_is_en_us_so_an_unchanged_play_value_is_silent() {
    let mut g = game(4, 4);
    let seen = occurrences(&mut g, &["locale_change"]);
    let a = loaded(&mut g, "alice", 2);
    a.send(ClientAction::Locale("en_us".into()));
    step(&mut g);
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn resource_pack_answers_reach_the_extension_with_the_pack_and_status() {
    let mut g = game(4, 4);
    let seen = occurrences(&mut g, &["resource_pack_status"]);
    let a = loaded(&mut g, "alice", 2);
    let pack = Uuid::from_u128(0xfeed);
    for status in [ResourcePackStatus::Accepted, ResourcePackStatus::Downloaded, ResourcePackStatus::SuccessfullyLoaded] {
        a.send(ClientAction::ResourcePackStatus { pack, status });
    }
    step(&mut g);
    let got = seen.lock().unwrap().clone();
    assert_eq!(got.len(), 3);
    assert_eq!(got[0].1, vec![a.uuid.to_string(), pack.to_string()]);
    assert_eq!(got.iter().map(|g| g.2[0] as i32).collect::<Vec<_>>(), vec![3, 4, 0]);
    assert_eq!(ResourcePackStatus::from_id(7), Some(ResourcePackStatus::Discarded));
    assert_eq!(ResourcePackStatus::from_id(8), None);
}
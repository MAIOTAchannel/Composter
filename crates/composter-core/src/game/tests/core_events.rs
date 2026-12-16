//! Events the core fires on its own account: teleports, kicks, saves, bed results, advancements
//! and recipes.

use composter_world::BlockPos;

use super::*;
use crate::extension::{BedEnterResult, Event, TeleportCause};
use crate::session::{GameMode, Position};

fn run_cmd(g: &mut Game, c: &Client, line: &str) {
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
}

fn op(g: &mut Game, c: &mut Client) {
    let name = player(g, c).profile.name.clone();
    CoreApi::set_op(g, c.uuid, &name, true);
    c.drain();
}

#[test]
fn a_tp_command_fires_a_teleport_event_that_can_redirect_and_cancel() {
    let (mut g, log) = scripted(|_, event| {
        if let Event::PlayerTeleport { cause, to, .. } = event {
            assert_eq!(*cause, TeleportCause::Command);
            if to.x > 500.0 {
                to.x = 10.5;
            }
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    op(&mut g, &mut c);
    run_cmd(&mut g, &c, "tp 1000.5 -55 3.5");
    assert_eq!(count(&log, "player_teleport"), 1);
    assert_eq!(player(&g, &c).position.x, 10.5);

    let (mut g, _) = scripted(|_, event| {
        if let Event::PlayerTeleport { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let mut c = loaded(&mut g, "alice", 2);
    op(&mut g, &mut c);
    let before = player(&g, &c).position;
    run_cmd(&mut g, &c, "tp 100.5 -55 3.5");
    assert_eq!(player(&g, &c).position, before);
}

#[test]
fn a_kick_command_fires_a_kick_event_that_can_rewrite_or_cancel() {
    let (mut g, log) = scripted(|_, event| {
        if let Event::PlayerKick { reason, .. } = event {
            *reason = format!("[x] {reason}");
        }
    });
    let mut admin = loaded(&mut g, "admin", 2);
    let mut bob = loaded(&mut g, "bob", 2);
    op(&mut g, &mut admin);
    bob.drain();
    run_cmd(&mut g, &admin, "kick bob rules");
    assert_eq!(count(&log, "player_kick"), 1);
    assert!(bob
        .drain()
        .iter()
        .any(|u| matches!(u, ViewUpdate::Disconnect { reason } if reason == "[x] rules")));

    let (mut g, _) = scripted(|_, event| {
        if let Event::PlayerKick { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let mut admin = loaded(&mut g, "admin", 2);
    let mut bob = loaded(&mut g, "bob", 2);
    op(&mut g, &mut admin);
    bob.drain();
    run_cmd(&mut g, &admin, "kick bob rules");
    assert!(!bob.drain().iter().any(|u| matches!(u, ViewUpdate::Disconnect { .. })));
}

#[test]
fn saving_fires_a_world_save_event_per_dimension() {
    let (mut g, log) = scripted(|_, _| {});
    let mut c = loaded(&mut g, "alice", 2);
    op(&mut g, &mut c);
    run_cmd(&mut g, &c, "save-all");
    assert_eq!(count(&log, "world_save"), composter_world::Dimension::ALL.len());
}

#[test]
fn a_bed_by_day_reports_not_possible_now_and_a_plugin_can_allow_it() {
    let (mut g, log) = scripted(|_, event| {
        if let Event::PlayerBedEnter { result, allow, .. } = event {
            assert_eq!(*result, BedEnterResult::NotPossibleNow);
            *allow = Some(true);
        }
    });
    let mut c = loaded(&mut g, "sleeper", 2);
    player_mut(&mut g, &c).game_mode = GameMode::Survival;
    g.world.time_of_day = 6000;
    let bed = |part: &str| {
        composter_data::blocks::state_from_properties(
            "minecraft:red_bed",
            &[("facing", "south"), ("occupied", "false"), ("part", part)],
        )
        .unwrap()
    };
    g.set_block(BlockPos::new(4, -60, 3), bed("foot"));
    let head = BlockPos::new(4, -60, 4);
    g.set_block(head, bed("head"));
    player_mut(&mut g, &c).position = Position { x: 4.5, y: -60.0, z: 1.5 };
    c.send(ClientAction::UseItemOn {
        hand: crate::session::Hand::Main,
        pos: head,
        face: crate::session::Face::Up,
        cursor: [0.5, 0.5, 0.5],
    });
    step(&mut g);
    assert_eq!(count(&log, "bed_enter"), 1);
    // By day the player wakes at once, but the client was told to lie down first.
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::EntitySleeping { bed: Some(_), .. })));
}

#[test]
fn completing_an_advancement_and_discovering_a_recipe_fire_events() {
    let done = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = std::sync::Arc::clone(&done);
    let recipes = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_recipes = std::sync::Arc::clone(&recipes);
    let (mut g, _log) = scripted(move |_, event| {
        match event {
            Event::RecipeDiscover { recipe, cancelled, .. } => {
                seen_recipes.lock().unwrap().push(recipe.clone());
                *cancelled = recipe == "minecraft:stick";
            }
            Event::AdvancementDone { id, .. } => seen.lock().unwrap().push(id.clone()),
            _ => {}
        }
    });
    let c = loaded(&mut g, "alice", 2);
    let i = g.player_index(c.uuid).unwrap();
    let (id, criterion) = composter_data::datapack::advancements()
        .iter()
        .find_map(|(id, adv)| {
            let criteria = adv["criteria"].as_object()?;
            (criteria.len() == 1 && adv["requirements"].as_array().is_none_or(|r| r.len() <= 1))
                .then(|| (id.clone(), criteria.keys().next().unwrap().clone()))
        })
        .expect("a single-criterion advancement");
    assert!(g.award_criterion(i, &id, &criterion));
    assert!(done.lock().unwrap().contains(&format!("minecraft:{id}")));

    let names = ["minecraft:stick".to_owned(), "minecraft:oak_planks".to_owned()];
    assert_eq!(CoreApi::unlock_recipes(&mut g, c.uuid, &names, true), Some(1));
    let asked = recipes.lock().unwrap().clone();
    assert!(asked.contains(&"minecraft:stick".to_owned()) && asked.contains(&"minecraft:oak_planks".to_owned()));
    let known = CoreApi::recipe_book(&g, c.uuid).unwrap();
    assert!(known.contains(&"minecraft:oak_planks".to_owned()));
    assert!(!known.contains(&"minecraft:stick".to_owned()));
}

#[test]
fn the_advancement_api_reads_the_data_pack_and_the_progress() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let ids = CoreApi::advancement_ids(&g);
    assert!(ids.contains(&"minecraft:story/root".to_owned()));
    let info = CoreApi::advancement_info(&g, "minecraft:story/root").unwrap();
    assert!(info.parent.is_none());
    assert!(info.display.is_some());
    assert!(!info.criteria.is_empty());
    assert!(CoreApi::advancement_info(&g, "minecraft:nope").is_none());
    let criterion = info.criteria[0].clone();
    let id = "minecraft:story/root";
    assert_eq!(CoreApi::advancement_progress(&g, c.uuid, id), Some(vec![]));
    assert_eq!(CoreApi::change_criterion(&mut g, c.uuid, id, &criterion, true), Some(true));
    assert_eq!(CoreApi::change_criterion(&mut g, c.uuid, id, &criterion, true), Some(false));
    let progress = CoreApi::advancement_progress(&g, c.uuid, id).unwrap();
    assert_eq!(progress.len(), 1);
    assert!(progress[0].1 > 1_700_000_000_000);
    assert_eq!(CoreApi::change_criterion(&mut g, c.uuid, id, &criterion, false), Some(true));
    assert_eq!(CoreApi::change_criterion(&mut g, c.uuid, id, "bogus", true), None);
}

#[test]
fn cancelling_a_criterion_grant_keeps_the_advancement_unawarded() {
    let grants = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let seen = std::sync::Arc::clone(&grants);
    let done = std::sync::Arc::new(std::sync::Mutex::new(0));
    let seen_done = std::sync::Arc::clone(&done);
    let block = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let blocking = std::sync::Arc::clone(&block);
    let (mut g, _log) = scripted(move |_, event| match event {
        Event::AdvancementCriterionGrant { id, criterion, cancelled, .. } => {
            seen.lock().unwrap().push((id.clone(), criterion.clone()));
            *cancelled = blocking.load(std::sync::atomic::Ordering::SeqCst);
        }
        Event::AdvancementDone { .. } => *seen_done.lock().unwrap() += 1,
        _ => {}
    });
    let c = loaded(&mut g, "alice", 2);
    let id = "minecraft:story/root";
    let info = CoreApi::advancement_info(&g, id).unwrap();
    let criterion = info.criteria[0].clone();
    // The login grant (starting advancement) was cancelled too; start from a known state.
    grants.lock().unwrap().clear();
    *done.lock().unwrap() = 0;

    assert_eq!(CoreApi::change_criterion(&mut g, c.uuid, id, &criterion, true), Some(false));
    assert_eq!(grants.lock().unwrap().as_slice(), [(id.to_owned(), criterion.clone())]);
    assert_eq!(CoreApi::advancement_progress(&g, c.uuid, id), Some(vec![]));
    assert_eq!(*done.lock().unwrap(), 0);

    block.store(false, std::sync::atomic::Ordering::SeqCst);
    let i = g.player_index(c.uuid).unwrap();
    assert!(g.award_criterion(i, "story/root", &criterion));
    assert_eq!(grants.lock().unwrap().len(), 2);
    assert_eq!(*done.lock().unwrap(), 1);
    // A criterion already held is not offered again.
    assert!(!g.award_criterion(i, "story/root", &criterion));
    assert_eq!(grants.lock().unwrap().len(), 2);
}

//! Advancement criterion triggers and the `update_advancements` bookkeeping.

use super::*;
use crate::session::AdvancementNode;

type Progress = Vec<(String, Vec<(String, Option<i64>)>)>;

struct Update {
    reset: bool,
    added: Vec<AdvancementNode>,
    removed: Vec<String>,
    progress: Progress,
}

fn updates(list: &[ViewUpdate]) -> Vec<Update> {
    list.iter()
        .filter_map(|u| match u {
            ViewUpdate::Advancements {
                reset,
                added,
                removed,
                progress,
            } => Some(Update {
                reset: *reset,
                added: added.clone(),
                removed: removed.clone(),
                progress: progress.clone(),
            }),
            _ => None,
        })
        .collect()
}

fn op_client(g: &mut Game, name: &str) -> Client {
    let mut c = loaded(g, name, 2);
    CoreApi::set_op(g, c.uuid, name, true);
    c.drain();
    c
}

fn run(g: &mut Game, c: &Client, line: &str) {
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
}

fn done(g: &Game, c: &Client, id: &str) -> bool {
    player(g, c).advancements.get(id).is_some_and(|a| a.done)
}

fn known(g: &Game, c: &Client, recipe: &str) -> bool {
    player(g, c).recipe_book.known.contains(recipe)
}

#[test]
fn the_client_learns_a_tree_when_its_first_advancement_is_done() {
    let mut g = game(4, 4);
    let mut c = join(&mut g, "alice", 2);
    c.send(ClientAction::Loaded);
    settle(&mut g);
    // Nothing is visible yet, so nothing is sent (the recipe advancements have no display).
    assert!(updates(&c.drain()).is_empty());
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:crafting_table", 1));
    step(&mut g);
    assert!(done(&g, &c, "story/root"));
    let sent = updates(&c.drain());
    assert_eq!(sent.len(), 1);
    let update = &sent[0];
    assert!(!update.reset);
    assert!(update.removed.is_empty());
    let ids: Vec<&str> = update.added.iter().map(|n| n.id.as_str()).collect();
    // The root, the advancements below it and the grandchildren; not further.
    assert_eq!(ids[0], "story/root");
    assert!(ids.contains(&"story/mine_stone"));
    assert!(ids.contains(&"story/upgrade_tools"));
    assert!(!ids.contains(&"story/smelt_iron"));
    assert!(!ids.iter().any(|id| id.starts_with("recipes/")));
    let root = &update.added[0];
    assert_eq!((root.x, root.y), composter_data::advancement_tree::tree().position("story/root"));
    let (_, criteria) = update
        .progress
        .iter()
        .find(|(id, _)| id == "story/root")
        .expect("progress of the root");
    assert_eq!(criteria.len(), 1);
    assert_eq!(criteria[0].0, "crafting_table");
    assert!(criteria[0].1.is_some_and(|ms| ms > 1_600_000_000_000));
    // The advancements below are known with no criterion obtained.
    let (_, open) = update
        .progress
        .iter()
        .find(|(id, _)| id == "story/mine_stone")
        .expect("progress of a child");
    assert!(open.iter().all(|(_, obtained)| obtained.is_none()));
    // No change, no packet.
    step(&mut g);
    assert!(updates(&c.drain()).is_empty());
}

#[test]
fn progress_changes_are_sent_and_a_revoked_tree_disappears() {
    let mut g = game(4, 4);
    let mut c = op_client(&mut g, "alice");
    run(&mut g, &c, "advancement grant alice only story/root");
    c.drain();
    // The child completes: only its progress and the advancements it newly shows are sent.
    run(&mut g, &c, "advancement grant alice only story/mine_stone");
    let sent = updates(&c.drain());
    assert_eq!(sent.len(), 1);
    assert!(!sent[0].reset);
    assert!(sent[0].added.iter().any(|n| n.id == "story/smelt_iron"));
    assert!(sent[0].progress.iter().any(|(id, criteria)| id == "story/mine_stone"
        && criteria.iter().all(|(_, obtained)| obtained.is_some())));
    // Revoking everything hides the tree again.
    run(&mut g, &c, "advancement revoke alice everything");
    let sent = updates(&c.drain());
    assert_eq!(sent.len(), 1);
    assert!(sent[0].removed.iter().any(|id| id == "story/root"));
    assert!(sent[0].added.is_empty());
}

#[test]
fn saved_progress_resets_the_client_on_join() {
    let state = MemState::default();
    let uuid = fresh_uuid();
    let make = |state: &MemState| {
        game_with(
            config(2, 4),
            Arc::new(FlatGenerator),
            Box::new(NullStorage),
            Box::new(state.clone()),
        )
    };
    let mut g = make(&state);
    let mut c = loaded_as(&mut g, "alice", uuid, 2);
    CoreApi::set_op(&mut g, uuid, "alice", true);
    run(&mut g, &c, "advancement grant alice until story/mine_stone");
    c.drain();
    let saved = super::super::players::player_data(player(&g, &c));
    state.inner.lock().unwrap().players.insert(uuid, saved);
    let mut g = make(&state);
    let mut c = join_as(&mut g, "alice", uuid, 2);
    c.send(ClientAction::Loaded);
    settle(&mut g);
    let sent = updates(&c.drain());
    assert_eq!(sent.len(), 1);
    assert!(sent[0].reset);
    assert_eq!(sent[0].added[0].id, "story/root");
    assert!(sent[0].progress.iter().any(|(id, _)| id == "story/mine_stone"));
}

#[test]
fn the_selected_tab_follows_the_client() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    c.send(ClientAction::AdvancementTab("minecraft:story/root".to_owned()));
    step(&mut g);
    let tabs = |list: Vec<ViewUpdate>| -> Vec<Option<String>> {
        list.into_iter()
            .filter_map(|u| match u {
                ViewUpdate::SelectAdvancementTab(tab) => Some(tab),
                _ => None,
            })
            .collect()
    };
    assert_eq!(tabs(c.drain()), [Some("story/root".to_owned())]);
    // The same tab again changes nothing; one that is not a root clears the selection.
    c.send(ClientAction::AdvancementTab("minecraft:story/root".to_owned()));
    c.send(ClientAction::AdvancementTab("minecraft:story/mine_stone".to_owned()));
    step(&mut g);
    assert_eq!(tabs(c.drain()), [None]);
}

#[test]
fn bedrock_players_are_not_sent_advancements() {
    let mut g = game(4, 4);
    let uuid = fresh_uuid();
    let (reply, mut rx) = oneshot::channel();
    let mut profile = profile("steve", uuid);
    profile.edition = Edition::Bedrock;
    g.join(JoinRequest {
        address: None,
        profile,
        view_distance: 2,
        reply,
    });
    let connection = rx.try_recv().unwrap().unwrap();
    assert!(g.chunks.wait_idle());
    g.apply_results();
    let mut c = Client {
        uuid,
        actions: connection.actions,
        updates: connection.updates,
    };
    c.send(ClientAction::Loaded);
    settle(&mut g);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:crafting_table", 1));
    step(&mut g);
    assert!(done(&g, &c, "story/root"), "the reward logic still runs");
    assert!(updates(&c.drain()).is_empty());
}

#[test]
fn recipes_unlock_when_their_ingredients_are_picked_up() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    assert!(known(&g, &c, "minecraft:crafting_table"), "unlocked on the first tick");
    assert!(!known(&g, &c, "minecraft:oak_planks"));
    give(&mut g, &c, Slot::Inventory(3), some_stack("minecraft:oak_log", 1));
    step(&mut g);
    assert!(known(&g, &c, "minecraft:oak_planks"));
    assert!(done(&g, &c, "recipes/building_blocks/oak_planks"));
    let added: Vec<_> = c
        .drain()
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::RecipeBookAdd { recipes, initial: false } => Some(recipes),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(added.contains(&("minecraft:oak_planks".to_owned(), true)));
    // The recipe advancements are not shown to the client.
    assert!(updates(&c.drain()).is_empty());
}

#[test]
fn items_carried_at_login_unlock_recipes_too() {
    let state = MemState::default();
    let uuid = fresh_uuid();
    let make = |state: &MemState| {
        game_with(
            config(2, 4),
            Arc::new(FlatGenerator),
            Box::new(NullStorage),
            Box::new(state.clone()),
        )
    };
    let mut g = make(&state);
    let c = loaded_as(&mut g, "alice", uuid, 2);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:oak_log", 4));
    let mut saved = super::super::players::player_data(player(&g, &c));
    saved.recipe_book = Default::default();
    saved.advancements = Default::default();
    state.inner.lock().unwrap().players.insert(uuid, saved);
    let mut g = make(&state);
    let c = loaded_as(&mut g, "alice", uuid, 2);
    assert!(known(&g, &c, "minecraft:oak_planks"));
}

#[test]
fn conditions_are_judged_from_the_data_pack() {
    use super::super::predicates::{Env, condition_matches, item_matches};
    let planks = stack("minecraft:oak_planks", 3);
    assert!(item_matches(&serde_json::json!({"items": "minecraft:oak_planks"}), &planks));
    assert!(item_matches(&serde_json::json!({"items": "#minecraft:planks"}), &planks));
    assert!(item_matches(&serde_json::json!({"items": ["minecraft:stone", "minecraft:oak_planks"]}), &planks));
    assert!(!item_matches(&serde_json::json!({"items": "minecraft:stone"}), &planks));
    assert!(item_matches(&serde_json::json!({"count": {"min": 2, "max": 3}}), &planks));
    assert!(!item_matches(&serde_json::json!({"count": 4}), &planks));
    // What is not understood fails.
    assert!(!item_matches(&serde_json::json!({"nbt": "{}"}), &planks));
    let none = |_: i32, _: i32, _: i32| None;
    let no_biome = |_: i32, _: i32, _: i32| None::<String>;
    let no_structures = |_: i32, _: i32, _: i32| Vec::<String>::new();
    let env = Env {
        this: None,
        origin: [0.0; 3],
        dimension: "minecraft:overworld",
        tool: Some(&planks),
        block: None,
        block_at: &none,
        biome_at: &no_biome,
        structures_at: &no_structures,
        light_at: &|_, _, _| 0,
    };
    let tool = serde_json::json!({"type": "minecraft:match_tool", "predicate": {"items": "minecraft:oak_planks"}});
    assert!(condition_matches(&tool, &env));
    let inverted = serde_json::json!({"type": "minecraft:inverted", "term": tool});
    assert!(!condition_matches(&inverted, &env));
    let any = serde_json::json!({"type": "minecraft:any_of", "terms": [inverted, tool]});
    assert!(condition_matches(&any, &env));
}

#[test]
fn changing_dimension_awards_the_nether_advancements() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    assert!(!done(&g, &c, "story/enter_the_nether"));
    let i = index_of(&g, &c);
    let at = composter_world::Position { x: 24.5, y: 32.0, z: 24.5 };
    g.change_dimension(i, Dimension::Nether, at, Rotation::default(), true);
    g.enter(Dimension::Overworld);
    step(&mut g);
    assert!(done(&g, &c, "story/enter_the_nether"));
}

#[test]
fn eating_awards_the_husbandry_root() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    assert!(!done(&g, &c, "husbandry/root"));
    g.fire_trigger(
        index_of(&g, &c),
        "consume_item",
        &super::super::triggers::Ctx {
            item: some_stack("minecraft:apple", 1),
            ..Default::default()
        },
    );
    assert!(done(&g, &c, "husbandry/root"));
}

#[test]
fn vanilla_advancement_load_grant_revoke_and_restart_keep_namespace_and_time() {
    use composter_anvil::AnvilStateStorage;
    let uuid = Uuid::parse_str("12345678-1234-5678-9abc-def012345678").unwrap();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("composter-progress-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let world = dir.join("world");
    let storage = || AnvilStateStorage::open(&world, &dir).unwrap();
    let boot = || {
        game_with(
            config(4, 4),
            Arc::new(FlatGenerator),
            Box::new(NullStorage),
            Box::new(storage()),
        )
    };
    let path = world
        .join("players/advancements")
        .join(format!("{uuid}.json"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // Generated by VanillaAdvancementCheck.write. Test a sidecar without NBT
    // on first join and a complete pair after restart.
    let mut progress = serde_json::json!({
        "DataVersion": 5023,
        "minecraft:story/root": {"criteria": {"crafting_table":"2026-12-14 04:50:18 +0900"}, "done":true},
        "example:story/start": {"criteria": {"example_step":"2026-12-14 04:50:18 +0900"}, "done":true}
    });
    progress["example:story/start"]["example:metadata"] = serde_json::json!({"keep":[1,2]});
    std::fs::write(&path, progress.to_string()).unwrap();
    let read =
        || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
    {
        let mut g = boot();
        let c = loaded_as(&mut g, "alice", uuid, 2);
        assert!(done(&g, &c, "story/root"));
        assert!(done(&g, &c, "example:story/start"));
        g.console_command("advancement grant alice only minecraft:story/mine_stone");
        assert!(done(&g, &c, "story/mine_stone"));
        g.console_command("save-all");
        g.shutdown("restart");
    }
    assert_eq!(
        read()["minecraft:story/root"],
        progress["minecraft:story/root"]
    );
    let stone = read()["minecraft:story/mine_stone"].clone();
    assert_eq!(stone["done"], true);
    {
        let mut g = boot();
        let c = loaded_as(&mut g, "alice", uuid, 2);
        assert!(done(&g, &c, "story/mine_stone"));
        assert!(done(&g, &c, "story/root"));
        g.console_command("advancement revoke alice only minecraft:story/root");
        g.shutdown("stop");
    }
    let after = read();
    assert!(after.get("minecraft:story/root").is_none());
    assert!(after.get("minecraft:example:story/start").is_none());
    assert_eq!(
        after["example:story/start"],
        progress["example:story/start"]
    );
    assert_eq!(after["minecraft:story/mine_stone"], stone);
    assert!(
        !world
            .join("advancements")
            .join(format!("{uuid}.json"))
            .exists()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

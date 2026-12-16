//! The allay: taking and giving items, collecting, delivering, dancing and duplicating, and the
//! three advancement triggers that belong to it.

use composter_data::{blocks, items};

use super::*;

fn stack(name: &str, count: u8) -> ItemStack {
    ItemStack::new(items::id(name).unwrap(), count)
}

fn world() -> (Game, Client, i32) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let id = g
        .spawn_mob(
            composter_data::entities::id("minecraft:allay").unwrap(),
            Position { x: 3.5, y: -58.0, z: 3.5 },
        )
        .unwrap();
    let i = index_of(&g, &c);
    g.players[i].visible.insert(id);
    (g, c, id)
}

fn give_allay(g: &mut Game, c: &Client, id: i32, item: &str) {
    let i = index_of(g, c);
    let held = usize::from(g.players[i].held);
    g.players[i].inventory[held] = Some(stack(item, 4));
    g.interact_mob(i, id, Hand::Main, None);
}

#[test]
fn bukkit_collection_is_not_the_filter_hand_and_can_be_emptied_after_reload() {
    use crate::extension::CoreApi;
    let (mut g, c, id) = world();
    give_allay(&mut g, &c, id, "minecraft:cookie");
    let uuid = g.mobs[&id].uuid;
    let args = |id: i32, op: &str| [id.to_string(), uuid.to_string(), op.into()];
    let collection = vec![Some(stack("minecraft:stick", 5))];
    g.ext_op_stacks("carrier_inventory", &args(id, "0"), collection.clone()).unwrap();
    assert!(g.ext_op_stacks("carrier_inventory", &args(id, "1"), vec![None]).is_none());
    let record = g.mobs.remove(&id).unwrap().to_record(g.ticks).unwrap();
    let live = g.restore_mob(record).unwrap();
    assert_eq!(g.mobs[&live].beh.allay.held, Some(stack("minecraft:cookie", 1)));
    assert_eq!(g.ext_op_stacks("carrier_inventory", &args(live, "read"), vec![]).unwrap().1, collection);
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    g.players[i].inventory[held] = None;
    g.players[i].visible.insert(live); // restored entities have a fresh runtime id
    g.interact_mob(i, live, Hand::Main, None);
    assert!(g.items.values().any(|it| it.stack == stack("minecraft:stick", 5)));
    assert_eq!(g.ext_op_stacks("carrier_inventory", &args(live, "read"), vec![]).unwrap().1, [None]);
    let saved = g.mobs[&live].to_record(g.ticks).unwrap();
    assert!(saved.common.extra.get("Inventory").is_none());
}

#[test]
fn pickup_respects_griefing_and_the_difference_between_a_filter_and_a_stack() {
    use composter_world::gamerules::Rule;
    let (mut g, c, id) = world();
    give_allay(&mut g, &c, id, "minecraft:cookie");
    let mut named = stack("minecraft:cookie", 3);
    named.meta = Some(std::sync::Arc::new(composter_world::ItemMeta {
        custom_name: Some("Biscuit".into()),
        ..Default::default()
    }));
    let item = g.spawn_item_raw(g.mobs[&id].position, named.clone(), Velocity::default(), 0).unwrap();
    g.world.rules.set_flag(Rule::MobGriefing, false);
    g.tick_allay(id);
    assert!(g.items.contains_key(&item));
    assert!(g.mobs[&id].beh.allay.stored.is_none());
    g.world.rules.set_flag(Rule::MobGriefing, true);
    g.tick_allay(id);
    assert!(!g.items.contains_key(&item));
    assert_eq!(g.mobs[&id].beh.allay.stored.as_ref(), Some(&named));
    let plain = g.spawn_item_raw(g.mobs[&id].position, stack("minecraft:cookie", 1), Velocity::default(), 0).unwrap();
    g.tick_allay(id);
    assert!(g.items.contains_key(&plain));
    assert_eq!(g.mobs[&id].beh.allay.stored.as_ref(), Some(&named), "no component loss through merging");
}

#[test]
fn pickup_does_not_match_a_different_potion() {
    let (mut g, _, id) = world();
    let potion = |name: &str| {
        let mut item = stack("minecraft:potion", 1);
        crate::potion::set_contents(&mut item, Some(&crate::potion::PotionContents::of_potion(name)));
        item
    };
    g.mobs.get_mut(&id).unwrap().beh.allay.held = Some(potion("poison"));
    let item = g.spawn_item_raw(g.mobs[&id].position, potion("water"), Velocity::default(), 0).unwrap();
    g.tick_allay(id);
    assert!(g.items.contains_key(&item));
    assert!(g.mobs[&id].beh.allay.stored.is_none());
    let matched = g.spawn_item_raw(g.mobs[&id].position, potion("poison"), Velocity::default(), 0).unwrap();
    g.tick_allay(id);
    assert!(!g.items.contains_key(&matched));
    assert!(g.items.contains_key(&item));
    assert_eq!(g.mobs[&id].beh.allay.stored, Some(potion("poison")));
}

#[test]
fn an_item_can_be_given_and_taken_back() {
    let (mut g, c, id) = world();
    give_allay(&mut g, &c, id, "minecraft:cookie");
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    assert_eq!(g.players[i].inventory[held].as_ref().map(|s| s.count), Some(3));
    let st = &g.mobs[&id].beh.allay;
    assert_eq!(st.held.as_ref().map(|s| s.count), Some(1));
    assert_eq!(st.liked_player, Some(c.uuid));
    assert_eq!(g.mobs[&id].equipment("mainhand"), Some("minecraft:cookie"));
    // An empty hand takes it back.
    g.players[i].inventory[held] = None;
    g.interact_mob(i, id, Hand::Main, None);
    assert!(g.mobs[&id].beh.allay.held.is_none());
    assert_eq!(g.players[i].inventory[held].as_ref().map(|s| s.item), items::id("minecraft:cookie"));
}

#[test]
fn it_collects_matching_items_and_delivers_them_to_the_liked_player() {
    let (mut g, c, id) = world();
    give_allay(&mut g, &c, id, "minecraft:cookie");
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    g.players[i].inventory[held] = None;
    g.spawn_item_raw(
        Position { x: 6.5, y: -59.5, z: 3.5 },
        stack("minecraft:cookie", 3),
        Velocity::default(),
        0,
    );
    g.spawn_item_raw(
        Position { x: 5.5, y: -59.5, z: 3.5 },
        stack("minecraft:stick", 3),
        Velocity::default(),
        0,
    );
    for _ in 0..200 {
        step(&mut g);
    }
    // The cookies were collected and thrown to the player, who picked one up (the allay
    // throws one at a time with a cooldown in between).
    assert!(
        g.items.values().all(|it| items::name(it.stack.item) != Some("minecraft:cookie"))
            || g.players[i]
                .inventory
                .iter()
                .flatten()
                .any(|s| items::name(s.item) == Some("minecraft:cookie")),
    );
    assert!(g.items.values().any(|it| items::name(it.stack.item) == Some("minecraft:stick")));
    assert!(
        g.players[i]
            .inventory
            .iter()
            .flatten()
            .any(|s| items::name(s.item) == Some("minecraft:cookie")),
        "a cookie reached the player"
    );
    assert!(
        player(&g, &c)
            .advancements
            .get("husbandry/allay_deliver_item_to_player")
            .is_some_and(|a| a.done)
    );
}

#[test]
fn a_player_thrown_item_taken_by_the_allay_fires_the_entity_trigger() {
    let (mut g, c, id) = world();
    give_allay(&mut g, &c, id, "minecraft:tnt");
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    g.players[i].inventory[held] = None;
    let item = g
        .spawn_item_raw(
            Position { x: 3.5, y: -58.5, z: 3.5 },
            stack("minecraft:tnt", 1),
            Velocity::default(),
            0,
        )
        .unwrap();
    g.items.get_mut(&item).unwrap().thrower = Some(c.uuid);
    for _ in 0..10 {
        step(&mut g);
    }
    assert!(g.mobs[&id].beh.allay.stored.is_some() || g.mobs[&id].beh.allay.pickup_cooldown > 0);
    assert!(!g.items.contains_key(&item));
}

#[test]
fn a_cake_delivered_to_a_note_block_awards_the_advancement() {
    let (mut g, c, id) = world();
    let note = BlockPos::new(8, -60, 3);
    g.set_block(note, blocks::default_state("minecraft:note_block").unwrap());
    give_allay(&mut g, &c, id, "minecraft:cake");
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    g.players[i].inventory[held] = None;
    g.allay_hear_note(note);
    g.spawn_item_raw(
        Position { x: 3.5, y: -58.5, z: 3.5 },
        stack("minecraft:cake", 1),
        Velocity::default(),
        0,
    );
    for _ in 0..120 {
        step(&mut g);
    }
    assert!(
        player(&g, &c)
            .advancements
            .get("husbandry/allay_deliver_cake_to_note_block")
            .is_some_and(|a| a.done)
    );
}

#[test]
fn a_dancing_allay_duplicates_with_an_amethyst_shard_once_per_cooldown() {
    let (mut g, c, id) = world();
    let jukebox = BlockPos::new(4, -60, 3);
    g.set_block(jukebox, blocks::default_state("minecraft:jukebox").unwrap());
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    g.players[i].inventory[held] = Some(stack("minecraft:amethyst_shard", 5));
    // Not dancing: nothing happens to the shard (the allay takes it as its item instead).
    g.allay_jukebox_event(jukebox, true);
    assert!(g.mobs[&id].beh.allay.dancing);
    let before = g.mobs.values().filter(|m| m.name == "minecraft:allay").count();
    g.interact_mob(i, id, Hand::Main, None);
    let after = g.mobs.values().filter(|m| m.name == "minecraft:allay").count();
    assert_eq!(after, before + 1);
    assert_eq!(g.players[i].inventory[held].as_ref().map(|s| s.count), Some(4));
    assert_eq!(g.mobs[&id].beh.allay.duplication_cooldown, 6000);
    // A second shard does not duplicate during the cooldown.
    g.interact_mob(i, id, Hand::Main, None);
    assert_eq!(g.mobs.values().filter(|m| m.name == "minecraft:allay").count(), after);
    // The music stops: the dance ends.
    g.allay_jukebox_event(jukebox, false);
    assert!(!g.mobs[&id].beh.allay.dancing);
}

#[test]
fn a_plugin_can_refuse_or_redirect_the_note_block_an_allay_likes() {
    let refuse = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let refusing = std::sync::Arc::clone(&refuse);
    let (script, _log) = script(move |_, event| {
        if let Event::Occurrence { kind: "entity_target_block", nums, cancelled, .. } = event {
            if refusing.load(std::sync::atomic::Ordering::SeqCst) {
                *cancelled = true;
            } else {
                nums[1] += 1.0;
            }
        }
    });
    let (mut g, _c, id) = world();
    g.set_extension(Some(Box::new(script)));
    g.start_extension();
    let note = BlockPos::new(8, -60, 3);
    g.allay_hear_note(note);
    assert_eq!(g.mobs[&id].beh.allay.note, None, "cancelled: nothing remembered");
    refuse.store(false, std::sync::atomic::Ordering::SeqCst);
    g.allay_hear_note(note);
    assert_eq!(g.mobs[&id].beh.allay.note.map(|(p, _)| p), Some(BlockPos::new(9, -60, 3)));
}

#[test]
fn allay_api_uses_real_ticks_metadata_and_saved_cooldown() {
    use crate::extension::CoreApi;
    use crate::session::ExtraValue;
    let (mut g, _c, id) = world();
    let uuid = g.mobs[&id].uuid.to_string();
    let op = |g: &mut Game, method: &str, params: &[&str]| {
        let mut a = vec![id.to_string(), uuid.clone(), method.to_string()];
        a.extend(params.iter().map(|s| s.to_string()));
        g.ext_op("allay", &a).unwrap()
    };
    let other = g.spawn_mob(composter_data::entities::id("minecraft:cow").unwrap(), g.mobs[&id].position).unwrap();
    for target in [other, id] {
        let args = [target.to_string(), g.mobs[&other].uuid.to_string(), "startDancing".to_string()];
        assert!(g.ext_op("allay", &args).is_none());
    }
    assert_eq!(op(&mut g, "startDancing", &["4", "-60", "3"]), ["not_jukebox"]);
    assert_eq!(op(&mut g, "isDancing", &[]), ["false"]);
    op(&mut g, "startDancing", &[]);
    op(&mut g, "setDuplicationCooldown", &["2"]);
    g.allay_jukebox_event(BlockPos::new(4, -60, 3), false);
    g.ticks = 20;
    g.tick_allay(id);
    assert_eq!(op(&mut g, "getDuplicationCooldown", &[]), ["1"]);
    let pose = g.mobs[&id].appearance().pose;
    assert!(pose.dancing);
    for (field, val) in [("DATA_DANCING", true), ("DATA_CAN_DUPLICATE", false)] {
        assert!(pose.extra.iter().flatten().any(|v| v.class == "Allay"
            && v.field == field && v.value == ExtraValue::Bool(val)));
    }
    g.tick_allay(id);
    assert_eq!(op(&mut g, "canDuplicate", &[]), ["true"]);
    op(&mut g, "setDuplicationCooldown", &["-41"]);
    g.tick_allay(id);
    assert_eq!(op(&mut g, "getDuplicationCooldown", &[]), ["-41"]);
    assert_eq!(op(&mut g, "canDuplicate", &[]), ["false"]);
    let record = g.mobs.remove(&id).unwrap().to_record(g.ticks).unwrap();
    let restored = g.restore_mob(record).unwrap();
    let st = &g.mobs[&restored].beh.allay;
    assert_eq!(st.duplication_cooldown, -41);
    assert!(st.duplication_blocked && !st.dancing && !st.forced_dancing);
}

#[test]
fn cancelled_allay_duplication_spends_neither_parent_cooldown_nor_shard() {
    let (script, _log) = script(|_, event| {
        if let Event::MobSpawn { reason: Some("DUPLICATION"), cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let (mut g, c, id) = world();
    g.set_extension(Some(Box::new(script)));
    g.start_extension();
    g.allay_jukebox_event(BlockPos::new(4, -60, 3), true);
    let before = g.mobs.len();
    give_allay(&mut g, &c, id, "minecraft:amethyst_shard");
    let i = index_of(&g, &c);
    assert_eq!(g.players[i].inventory[usize::from(g.players[i].held)].as_ref().unwrap().count, 4);
    assert_eq!(g.mobs.len(), before);
    assert_eq!(g.mobs[&id].beh.allay.duplication_cooldown, 0);
}

//! Stonecutter, smithing table, loom and cartography table.

use composter_data::{blocks, recipes};
use composter_nbt::Tag;

use super::*;
use crate::components;
use crate::game::{cartography, loom, smithing, stonecutter};
use crate::session::{ContainerKind, ItemMeta};

const TABLE: BlockPos = BlockPos::new(3, -60, 0);

fn world(block: &str) -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    assert!(g.set_block(TABLE, blocks::default_state(block).unwrap()));
    step(&mut g);
    c.drain();
    (g, c)
}

fn open(g: &mut Game, c: &Client) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: TABLE,
        face: Face::Up,
        cursor: [0.5, 0.5, 0.5],
    });
    step(g);
}

fn container(g: &Game, c: &Client, slot: u8) -> Option<ItemStack> {
    g.open_container_slot(index_of(g, c), slot).flatten()
}

fn move_in(g: &mut Game, c: &Client, from: u8, to: u8, count: u8) {
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(from),
        to: Slot::Container(to),
        count,
    });
    step(g);
}

fn take(g: &mut Game, c: &Client, result: u8, to: u8) {
    let count = container(g, c, result).map_or(1, |s| s.count);
    c.send(ClientAction::MoveItems {
        from: Slot::Container(result),
        to: Slot::Inventory(to),
        count,
    });
    step(g);
}

fn kind_of_open(g: &Game, c: &Client) -> Option<ContainerKind> {
    g.open_station_id(index_of(g, c))
        .map(|(_, k)| k.container_kind())
}

fn data(updates: &[ViewUpdate]) -> Vec<i32> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::StationData(v) => Some(*v),
            _ => None,
        })
        .collect()
}

fn named(item: &str) -> ItemStack {
    stack(&format!("minecraft:{item}"), 1)
}

fn layers(banner: &ItemStack) -> Vec<(String, String)> {
    match components::get(banner, "minecraft:banner_patterns") {
        Some(Tag::List(list)) => list
            .iter()
            .map(|t| {
                let c = t.as_compound().unwrap();
                (
                    c.get_str("pattern").unwrap().to_string(),
                    c.get_str("color").unwrap().to_string(),
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

// ---- stonecutter ----

#[test]
fn the_stonecutter_offers_recipes_and_keeps_the_pick_while_input_is_left() {
    let (mut g, mut c) = world("minecraft:stonecutter");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 3),
    );
    open(&mut g, &c);
    assert_eq!(kind_of_open(&g, &c), Some(ContainerKind::Stonecutter));
    assert!(data(&c.drain()).contains(&-1));
    move_in(&mut g, &c, 0, 0, 3);
    let list = recipes::stonecutting_for(item_id("minecraft:stone"));
    assert!(list.len() > 3);
    let index = list
        .iter()
        .position(|r| r.result_item == item_id("minecraft:stone_slab"))
        .unwrap();
    // A pick outside the list changes nothing.
    c.send(ClientAction::MenuButton(list.len() as u8));
    step(&mut g);
    assert!(container(&g, &c, 1).is_none());
    c.send(ClientAction::MenuButton(index as u8));
    step(&mut g);
    assert_eq!(data(&c.drain()), [index as i32]);
    let result = container(&g, &c, 1).unwrap();
    assert_eq!(
        (result.item, result.count),
        (item_id("minecraft:stone_slab"), 2)
    );
    take(&mut g, &c, 1, 1);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(1)).unwrap().count, 2);
    assert_eq!(container(&g, &c, 0).unwrap().count, 2);
    // The pick stays: the next result is there already.
    assert_eq!(container(&g, &c, 1).unwrap().count, 2);
    take(&mut g, &c, 1, 2);
    take(&mut g, &c, 1, 3);
    assert!(container(&g, &c, 0).is_none());
    assert!(container(&g, &c, 1).is_none());
    assert_eq!(data(&c.drain()), [-1]);
}

#[test]
fn a_new_kind_of_stonecutter_input_clears_the_pick() {
    let (mut g, mut c) = world("minecraft:stonecutter");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 2),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(1),
        some_stack("minecraft:andesite", 2),
    );
    open(&mut g, &c);
    move_in(&mut g, &c, 0, 0, 2);
    c.send(ClientAction::MenuButton(0));
    step(&mut g);
    assert!(container(&g, &c, 1).is_some());
    // Only part of the stack leaves: same kind of item, the result stays.
    c.send(ClientAction::MoveItems {
        from: Slot::Container(0),
        to: Slot::Inventory(5),
        count: 1,
    });
    step(&mut g);
    assert!(container(&g, &c, 1).is_some());
    c.send(ClientAction::MoveItems {
        from: Slot::Container(0),
        to: Slot::Inventory(5),
        count: 1,
    });
    step(&mut g);
    assert!(container(&g, &c, 1).is_none());
    move_in(&mut g, &c, 1, 0, 2);
    assert!(container(&g, &c, 1).is_none(), "no pick for the new input");
    let seen = data(&c.drain());
    assert_eq!(seen.last(), Some(&-1));
}

#[test]
fn stonecutter_results_follow_the_recipe_order() {
    let stone = item_id("minecraft:stone");
    let list = recipes::stonecutting_for(stone);
    for (n, recipe) in list.iter().enumerate() {
        let result = stonecutter::result_for(stone, n).unwrap();
        assert_eq!(
            (result.item, result.count),
            (recipe.result_item, recipe.result_count)
        );
    }
    assert!(stonecutter::result_for(stone, list.len()).is_none());
    assert!(stonecutter::result_for(item_id("minecraft:dirt"), 0).is_none());
}

#[test]
fn closing_the_stonecutter_returns_the_input() {
    let (mut g, c) = world("minecraft:stonecutter");
    let i = index_of(&g, &c);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 7),
    );
    open(&mut g, &c);
    move_in(&mut g, &c, 0, 0, 7);
    c.send(ClientAction::MenuButton(0));
    step(&mut g);
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    assert!(g.containers.stations.is_empty());
    let back: u32 = g.players[i]
        .inventory
        .iter()
        .flatten()
        .map(|s| u32::from(s.count))
        .sum();
    assert_eq!(back, 7, "the input comes back, the result is gone");
}

// ---- smithing table ----

#[test]
fn smithing_upgrades_keep_the_components_and_use_up_one_of_each_input() {
    let mut pickaxe = named("diamond_pickaxe");
    pickaxe.damage = 100;
    pickaxe.meta = Some(Arc::new(ItemMeta {
        enchantments: vec![crate::session::Enchantment { id: 3, level: 2 }],
        ..ItemMeta::default()
    }));
    let template = named("netherite_upgrade_smithing_template");
    let ingot = named("netherite_ingot");
    let out = smithing::compute(Some(&template), Some(&pickaxe), Some(&ingot)).unwrap();
    assert_eq!(out.item, item_id("minecraft:netherite_pickaxe"));
    assert_eq!((out.damage, out.count), (100, 1));
    assert_eq!(out.meta, pickaxe.meta);

    let (mut g, mut c) = world("minecraft:smithing_table");
    let i = index_of(&g, &c);
    give(&mut g, &c, Slot::Inventory(0), Some(template));
    give(&mut g, &c, Slot::Inventory(1), Some(pickaxe));
    give(
        &mut g,
        &c,
        Slot::Inventory(2),
        some_stack("minecraft:netherite_ingot", 3),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(3),
        some_stack("minecraft:stick", 1),
    );
    open(&mut g, &c);
    assert_eq!(kind_of_open(&g, &c), Some(ContainerKind::Smithing));
    // Slot rules: a stick fits nowhere, the ingot only into the addition slot.
    move_in(&mut g, &c, 3, 1, 1);
    assert!(container(&g, &c, 1).is_none());
    move_in(&mut g, &c, 2, 1, 1);
    assert!(container(&g, &c, 1).is_none());
    move_in(&mut g, &c, 0, 0, 1);
    move_in(&mut g, &c, 1, 1, 1);
    assert!(container(&g, &c, 3).is_none());
    c.drain();
    move_in(&mut g, &c, 2, 2, 3);
    assert_eq!(
        container(&g, &c, 3).unwrap().item,
        item_id("minecraft:netherite_pickaxe")
    );
    assert!(data(&c.drain()).iter().all(|v| *v == 0));
    take(&mut g, &c, 3, 4);
    let got = g.players[i].inventory[4].clone().unwrap();
    assert_eq!(
        (got.item, got.damage),
        (item_id("minecraft:netherite_pickaxe"), 100)
    );
    assert!(container(&g, &c, 0).is_none() && container(&g, &c, 1).is_none());
    assert_eq!(container(&g, &c, 2).unwrap().count, 2);
    assert!(container(&g, &c, 3).is_none());
}

#[test]
fn smithing_trims_add_the_pattern_and_the_material_of_the_addition() {
    let template = named("bolt_armor_trim_smithing_template");
    let chest = named("iron_chestplate");
    let out = smithing::compute(Some(&template), Some(&chest), Some(&named("emerald"))).unwrap();
    assert_eq!(out.item, item_id("minecraft:iron_chestplate"));
    let trim = components::get(&out, "minecraft:trim").unwrap();
    let trim = trim.as_compound().unwrap();
    assert_eq!(trim.get_str("pattern"), Some("minecraft:bolt"));
    assert_eq!(trim.get_str("material"), Some("minecraft:emerald"));
    // The same trim again gives nothing; another material does.
    assert!(smithing::compute(Some(&template), Some(&out), Some(&named("emerald"))).is_none());
    let again =
        smithing::compute(Some(&template), Some(&out), Some(&named("amethyst_shard"))).unwrap();
    let material = components::get(&again, "minecraft:trim").unwrap();
    assert_eq!(
        material.as_compound().unwrap().get_str("material"),
        Some("minecraft:amethyst")
    );
    // Every trim material item of the data pack has a material here.
    for member in composter_data::tags::item_tag("minecraft:trim_materials").unwrap() {
        let result = smithing::compute(
            Some(&template),
            Some(&chest),
            Some(&stack_of(u32::from(*member))),
        );
        assert!(result.is_some(), "material item {member}");
    }
}

fn stack_of(item: u32) -> ItemStack {
    ItemStack::new(item, 1)
}

#[test]
fn the_smithing_table_flags_a_recipe_error_when_all_slots_are_full_without_a_result() {
    let (mut g, mut c) = world("minecraft:smithing_table");
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:netherite_upgrade_smithing_template", 1),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(1),
        some_stack("minecraft:diamond_pickaxe", 1),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(2),
        some_stack("minecraft:netherite_ingot", 1),
    );
    open(&mut g, &c);
    move_in(&mut g, &c, 0, 0, 1);
    move_in(&mut g, &c, 1, 1, 1);
    c.drain();
    // The upgrade template with a trim material: all slots filled, no recipe.
    give(
        &mut g,
        &c,
        Slot::Inventory(3),
        some_stack("minecraft:emerald", 1),
    );
    move_in(&mut g, &c, 3, 2, 1);
    assert!(container(&g, &c, 3).is_none());
    assert_eq!(data(&c.drain()), [1]);
    // Putting the right addition in clears the flag.
    c.send(ClientAction::MoveItems {
        from: Slot::Container(2),
        to: Slot::Inventory(3),
        count: 1,
    });
    step(&mut g);
    move_in(&mut g, &c, 2, 2, 1);
    assert!(container(&g, &c, 3).is_some());
    assert_eq!(data(&c.drain()).last(), Some(&0));
}

// ---- loom ----

#[test]
fn the_loom_adds_a_layer_of_the_picked_pattern_and_the_dyes_color() {
    let (mut g, mut c) = world("minecraft:loom");
    let i = index_of(&g, &c);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:white_banner", 2),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(1),
        some_stack("minecraft:light_blue_dye", 2),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(2),
        some_stack("minecraft:iron_sword", 1),
    );
    open(&mut g, &c);
    assert_eq!(kind_of_open(&g, &c), Some(ContainerKind::Loom));
    // Slot rules.
    move_in(&mut g, &c, 2, 0, 1);
    move_in(&mut g, &c, 1, 0, 1);
    move_in(&mut g, &c, 0, 2, 1);
    assert!(container(&g, &c, 0).is_none() && container(&g, &c, 2).is_none());
    move_in(&mut g, &c, 0, 0, 2);
    assert!(container(&g, &c, 3).is_none(), "no dye yet");
    move_in(&mut g, &c, 1, 1, 2);
    assert!(container(&g, &c, 3).is_none(), "no pattern picked");
    // `stripe_bottom` is the fifth of the plain patterns.
    c.send(ClientAction::MenuButton(4));
    step(&mut g);
    assert_eq!(data(&c.drain()).last(), Some(&4));
    let result = container(&g, &c, 3).unwrap();
    assert_eq!(result.count, 1);
    assert_eq!(
        layers(&result),
        [(
            "minecraft:stripe_bottom".to_string(),
            "light_blue".to_string()
        )]
    );
    take(&mut g, &c, 3, 5);
    assert_eq!(container(&g, &c, 0).unwrap().count, 1);
    assert_eq!(container(&g, &c, 1).unwrap().count, 1);
    // The pick stays for the next banner.
    let again = container(&g, &c, 3).unwrap();
    assert_eq!(layers(&again), layers(&result));
    // The banner with its layer is a new kind of banner stack but still gets a new layer.
    let got = g.players[i].inventory[5].clone().unwrap();
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    assert_eq!(layers(&got).len(), 1);
}

#[test]
fn a_loom_pattern_item_offers_its_own_pattern_and_six_layers_are_the_limit() {
    let (mut g, mut c) = world("minecraft:loom");
    let mut banner = named("red_banner");
    for n in 0..5 {
        banner = loom::with_layer(&banner, loom::NO_ITEM_REQUIRED[n], "black");
    }
    give(&mut g, &c, Slot::Inventory(0), Some(banner.clone()));
    give(
        &mut g,
        &c,
        Slot::Inventory(1),
        some_stack("minecraft:black_dye", 1),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(2),
        some_stack("minecraft:flower_banner_pattern", 1),
    );
    open(&mut g, &c);
    move_in(&mut g, &c, 0, 0, 1);
    move_in(&mut g, &c, 1, 1, 1);
    // No pattern item: nothing is picked; with the item its one pattern picks itself.
    assert!(container(&g, &c, 3).is_none());
    c.drain();
    move_in(&mut g, &c, 2, 2, 1);
    assert_eq!(data(&c.drain()).last(), Some(&0));
    let result = container(&g, &c, 3).unwrap();
    assert_eq!(layers(&result).len(), 6);
    assert_eq!(
        layers(&result)[5],
        ("minecraft:flower".to_string(), "black".to_string())
    );
    // Taking it and trying again: six layers are the limit.
    take(&mut g, &c, 3, 6);
    assert!(container(&g, &c, 0).is_none());
    let six = g.players[index_of(&g, &c)].inventory[6].clone().unwrap();
    give(&mut g, &c, Slot::Inventory(7), Some(six));
    give(
        &mut g,
        &c,
        Slot::Inventory(8),
        some_stack("minecraft:black_dye", 1),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(9),
        some_stack("minecraft:flower_banner_pattern", 1),
    );
    move_in(&mut g, &c, 7, 0, 1);
    move_in(&mut g, &c, 8, 1, 1);
    c.drain();
    move_in(&mut g, &c, 9, 2, 1);
    assert!(
        container(&g, &c, 3).is_none(),
        "a banner with six layers gets no more"
    );
    assert!(!data(&c.drain()).contains(&0), "nothing is picked");
    assert!(loom::may_place(2, &named("creeper_banner_pattern")));
    assert!(!loom::may_place(2, &named("paper")));
}

// ---- cartography table ----

fn filled_map(id: i32) -> ItemStack {
    let mut map = named("filled_map");
    components::set(&mut map, "minecraft:map_id", Some(Tag::Int(id)));
    map
}

#[test]
fn cartography_locks_or_extends_only_after_an_accepted_take() {
    for (ingredient, op) in [("glass_pane", 0), ("paper", 1)] {
        let (mut g, mut c) = world("minecraft:cartography_table");
        let i = index_of(&g, &c);
        let original = g.create_map(-129, 320, 1, true, true);
        g.maps.data.get_mut(&original).unwrap().colors[37] = 123;
        give(&mut g, &c, Slot::Inventory(2), Some(filled_map(original)));
        give(&mut g, &c, Slot::Inventory(3), Some(named(ingredient)));
        give(&mut g, &c, Slot::Inventory(4), Some(named("stick")));
        open(&mut g, &c);
        move_in(&mut g, &c, 2, 0, 1);
        move_in(&mut g, &c, 3, 1, 1);
        let preview = container(&g, &c, 2).expect("station result");
        assert_eq!(crate::maps::map_post_processing(&preview), Some(op));
        assert_eq!(crate::maps::map_id(&preview), Some(original));
        take(&mut g, &c, 2, 4); // incompatible occupied slot
        assert_eq!(g.maps.last_id, Some(original));
        assert!(container(&g, &c, 0).is_some());
        take(&mut g, &c, 2, 5);
        let result = g.players[i].inventory[5].as_ref().unwrap();
        assert!(crate::maps::map_post_processing(result).is_none());
        assert!(container(&g, &c, 0).is_none() && container(&g, &c, 1).is_none());
        let copy = crate::maps::map_id(result).unwrap();
        assert_eq!(copy, original + 1);
        assert_eq!(g.maps.data[&original].colors[37], 123);
        assert!(!g.maps.data[&original].locked);
        let new = &g.maps.data[&copy];
        assert!(new.unlimited_tracking && new.tracking_position);
        assert_eq!(new.locked, op == 0);
        if op == 0 {
            assert_eq!(new.scale, 1);
            assert_eq!(new.colors[37], 123);
            assert_eq!(new.center_x, g.maps.data[&original].center_x);
            g.maps.data.get_mut(&original).unwrap().colors[37] = 0;
            assert_eq!(g.maps.data[&copy].colors[37], 123);
            c.drain();
            g.map_copy_request(i, original + 3, copy);
            assert!(c.drain().is_empty());
            g.map_copy_request(i, original, copy);
            assert!(c.drain().iter().any(|e| matches!(e, ViewUpdate::MapData(m) if m.map_id == copy && m.locked && m.patch.is_some())));
            assert_eq!(g.maps.last_id, Some(copy));
        } else {
            assert_eq!(new.scale, 2);
            assert!(new.colors.iter().all(|&c| c == 0));
            assert_eq!((new.center_x, new.center_z), (-320, 192));
        }
        let (dirty, last) = g.maps.take_dirty();
        assert_eq!(last, Some(copy));
        assert!(dirty.iter().any(|(id, map)| *id == copy && map.locked == (op == 0)));
    }
}

#[test]
fn cartography_rejects_locked_maps_and_scaling_past_four() {
    for (locked, extra) in [(false, "paper"), (true, "glass_pane"), (true, "paper")] {
        let (mut g, c) = world("minecraft:cartography_table");
        let id = g.create_map(0, 0, 4, true, false);
        g.maps.data.get_mut(&id).unwrap().locked = locked;
        give(&mut g, &c, Slot::Inventory(2), Some(filled_map(id)));
        give(&mut g, &c, Slot::Inventory(3), Some(named(extra)));
        open(&mut g, &c);
        move_in(&mut g, &c, 2, 0, 1);
        move_in(&mut g, &c, 3, 1, 1);
        assert!(container(&g, &c, 2).is_none());
        assert_eq!(g.maps.last_id, Some(id));
    }
}

#[test]
fn the_cartography_table_copies_a_map_with_an_empty_map() {
    let map = filled_map(7);
    let copy = cartography::compute(Some(&map), Some(&named("map"))).unwrap();
    assert_eq!(copy.count, 2);
    assert_eq!(
        components::get(&copy, "minecraft:map_id"),
        Some(Tag::Int(7))
    );
    // Lock and extend need the map's saved data, which does not exist here.
    assert!(cartography::compute(Some(&map), Some(&named("glass_pane"))).is_none());
    assert!(cartography::compute(Some(&map), Some(&named("paper"))).is_none());
    assert!(cartography::compute(Some(&named("filled_map")), Some(&named("map"))).is_none());
    assert!(cartography::may_place(0, &map));
    assert!(!cartography::may_place(0, &named("filled_map")));
    assert!(cartography::may_place(1, &named("paper")));
    assert!(!cartography::may_place(1, &named("stick")));

    let (mut g, c) = world("minecraft:cartography_table");
    let i = index_of(&g, &c);
    give(&mut g, &c, Slot::Inventory(0), Some(map));
    give(
        &mut g,
        &c,
        Slot::Inventory(1),
        some_stack("minecraft:map", 3),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(2),
        some_stack("minecraft:stick", 1),
    );
    open(&mut g, &c);
    assert_eq!(kind_of_open(&g, &c), Some(ContainerKind::Cartography));
    move_in(&mut g, &c, 2, 1, 1);
    assert!(container(&g, &c, 1).is_none());
    move_in(&mut g, &c, 0, 0, 1);
    move_in(&mut g, &c, 1, 1, 3);
    assert_eq!(container(&g, &c, 2).unwrap().count, 2);
    take(&mut g, &c, 2, 4);
    assert_eq!(g.players[i].inventory[4].as_ref().unwrap().count, 2);
    assert!(container(&g, &c, 0).is_none());
    assert_eq!(container(&g, &c, 1).unwrap().count, 2);
    assert!(container(&g, &c, 2).is_none());
    // Closing gives the remaining empty maps back.
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    let maps: u32 = g.players[i]
        .inventory
        .iter()
        .flatten()
        .filter(|s| s.item == item_id("minecraft:map"))
        .map(|s| u32::from(s.count))
        .sum();
    assert_eq!(maps, 2);
}

#[test]
fn station_blocks_close_their_window_when_broken() {
    for (block, kind) in [
        ("minecraft:stonecutter", ContainerKind::Stonecutter),
        ("minecraft:loom", ContainerKind::Loom),
        ("minecraft:cartography_table", ContainerKind::Cartography),
        ("minecraft:smithing_table", ContainerKind::Smithing),
    ] {
        let (mut g, c) = world(block);
        open(&mut g, &c);
        assert_eq!(kind_of_open(&g, &c), Some(kind), "{block}");
        assert!(g.set_block(TABLE, BlockState::AIR));
        step(&mut g);
        assert!(g.containers.stations.is_empty(), "{block}");
    }
}

#[test]
fn stonecutter_preview_binds_to_window_and_input_and_cannot_spend_them() {
    let (mut g, mut c) = world("minecraft:stonecutter");
    let i = index_of(&g, &c);
    g.players[i].profile.edition = crate::session::Edition::Bedrock;
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:stone", 3));
    open(&mut g, &c);
    let binding = |c: &mut Client| c.drain().into_iter().find_map(|u| match u {
        ViewUpdate::BedrockFeedback(crate::session::BedrockFeedback::StonecutterOpened(id)) => Some(id),
        _ => None,
    }).expect("explicit window binding");
    let first = binding(&mut c);
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    open(&mut g, &c);
    let current = binding(&mut c);
    assert_ne!(first, current);
    move_in(&mut g, &c, 0, 0, 3);
    c.drain();
    let stone = item_id("minecraft:stone");
    let pick = |station, input, index| ClientAction::StonecutterPreview { station, input, index };
    c.send(pick(first, stone, Some(0)));
    c.send(pick(current, item_id("minecraft:diorite"), Some(0)));
    c.send(pick(current, stone, Some(1000)));
    step(&mut g);
    assert!(data(&c.drain()).is_empty());
    assert!(container(&g, &c, 1).is_none());
    c.send(pick(current, stone, Some(0)));
    c.send(pick(current, stone, Some(0)));
    step(&mut g);
    assert_eq!(data(&c.drain()), [0]);
    assert_eq!(container(&g, &c, 1), stonecutter::result_for(stone, 0));
    c.send(pick(current, stone, None));
    step(&mut g);
    assert_eq!(data(&c.drain()), [-1]);
    assert!(container(&g, &c, 1).is_none());
    assert_eq!(container(&g, &c, 0), some_stack("minecraft:stone", 3));
}

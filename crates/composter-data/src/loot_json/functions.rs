//! Tests of the item functions, conditions and entry kinds.

use serde_json::json;

use super::*;
use crate::loot::SplitMix64;

fn run(table: serde_json::Value, ctx: &JsonContext, seed: u64) -> Vec<LootStack> {
    roll_value(&table, ctx, &mut NoWorld, &mut SplitMix64(seed))
}

fn one_item(item: &str, modifier: serde_json::Value) -> serde_json::Value {
    json!({"pools": [{"rolls": 1, "entries": [{"type": "minecraft:item", "name": item, "modifier": modifier}]}]})
}

fn stack_item(stack: &LootStack) -> u32 {
    crate::items::id(&stack.name).unwrap()
}

#[test]
fn set_count_providers_and_limits() {
    let table = one_item(
        "minecraft:arrow",
        json!([
            {"type": "minecraft:set_count", "count": {"type": "minecraft:uniform", "min": 3, "max": 5}},
            {"type": "minecraft:set_count", "count": 2, "add": true},
            {"type": "minecraft:limit_count", "limit": {"max": 6}}
        ]),
    );
    let mut seen = std::collections::BTreeSet::new();
    for seed in 0..60 {
        let stacks = run(table.clone(), &JsonContext::default(), seed);
        assert_eq!(stacks.len(), 1);
        seen.insert(stacks[0].count);
    }
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), vec![5, 6]);
}

#[test]
fn discard_and_zero_counts_leave_nothing() {
    let table = one_item("minecraft:stick", json!({"type": "minecraft:discard"}));
    assert!(run(table, &JsonContext::default(), 1).is_empty());
    let table = one_item("minecraft:stick", json!({"type": "minecraft:set_count", "count": 0}));
    assert!(run(table, &JsonContext::default(), 1).is_empty());
}

#[test]
fn counts_over_the_stack_size_are_split() {
    let table = one_item("minecraft:ender_pearl", json!({"type": "minecraft:set_count", "count": 40}));
    let counts: Vec<i32> = run(table, &JsonContext::default(), 1).iter().map(|s| s.count).collect();
    assert_eq!(counts, vec![16, 16, 8]);
}

#[test]
fn enchant_randomly_picks_a_compatible_enchantment() {
    let table = one_item(
        "minecraft:diamond_sword",
        json!({"type": "minecraft:enchant_randomly", "options": "#minecraft:on_random_loot"}),
    );
    let mut names = std::collections::BTreeSet::new();
    for seed in 0..80 {
        let stack = &run(table.clone(), &JsonContext::default(), seed)[0];
        let map = stack.components["minecraft:enchantments"].as_object().unwrap();
        assert_eq!(map.len(), 1);
        for (name, level) in map {
            let id = crate::enchantments::id(name).unwrap();
            assert!(crate::enchantments::rules(id).unwrap().supports(stack_item(stack)), "{name}");
            assert!(level.as_i64().unwrap() <= i64::from(crate::enchantments::max_level(id).unwrap()));
            names.insert(name.clone());
        }
    }
    assert!(names.contains("minecraft:sharpness") && names.len() > 3, "{names:?}");
}

#[test]
fn a_book_becomes_an_enchanted_book() {
    let table = one_item("minecraft:book", json!({"type": "minecraft:enchant_randomly", "options": "minecraft:mending"}));
    let stack = &run(table, &JsonContext::default(), 3)[0];
    assert_eq!(stack.name, "minecraft:enchanted_book");
    assert_eq!(stack.components["minecraft:stored_enchantments"], json!({"minecraft:mending": 1}));
    assert!(!stack.components.contains_key("minecraft:enchantments"));
}

#[test]
fn enchant_with_levels_follows_the_enchanting_table_rules() {
    let table = one_item(
        "minecraft:diamond_pickaxe",
        json!({"type": "minecraft:enchant_with_levels", "levels": 30, "options": "#minecraft:on_random_loot"}),
    );
    let mut enchanted = 0;
    for seed in 0..40 {
        let stack = &run(table.clone(), &JsonContext::default(), seed)[0];
        if let Some(map) = stack.components.get("minecraft:enchantments").and_then(|v| v.as_object()) {
            enchanted += 1;
            let ids: Vec<u32> = map.keys().map(|n| crate::enchantments::id(n).unwrap()).collect();
            for a in &ids {
                for b in &ids {
                    assert!(a == b || crate::enchantments::compatible(*a, *b));
                }
            }
        }
    }
    assert!(enchanted > 35);
}

#[test]
fn set_enchantments_adds_and_replaces() {
    let table = one_item(
        "minecraft:iron_sword",
        json!([
            {"type": "minecraft:set_enchantments", "enchantments": {"minecraft:sharpness": 2}},
            {"type": "minecraft:set_enchantments", "enchantments": {"minecraft:sharpness": 3, "minecraft:unbreaking": 1}, "add": true}
        ]),
    );
    let stack = &run(table, &JsonContext::default(), 1)[0];
    assert_eq!(stack.components["minecraft:enchantments"], json!({"minecraft:sharpness": 5, "minecraft:unbreaking": 1}));
    assert_eq!(stack.enchantment_level("minecraft:sharpness"), 5);
}

#[test]
fn name_lore_potion_and_component_functions() {
    let table = one_item(
        "minecraft:potion",
        json!([
            {"type": "minecraft:set_potion", "id": "minecraft:healing"},
            {"type": "minecraft:set_name", "name": {"text": "Elixir"}},
            {"type": "minecraft:set_name", "name": "Base", "target": "item_name"},
            {"type": "minecraft:set_lore", "lore": ["a", "b"]},
            {"type": "minecraft:set_lore", "lore": ["z"], "mode": "insert", "offset": 1},
            {"type": "minecraft:set_components", "components": {"minecraft:max_stack_size": 16, "minecraft:rarity": "epic"}},
            {"type": "minecraft:set_components", "components": {"!minecraft:rarity": {}}},
            {"type": "minecraft:set_ominous_bottle_amplifier", "amplifier": 9}
        ]),
    );
    let c = &run(table, &JsonContext::default(), 1)[0].components;
    assert_eq!(c["minecraft:potion_contents"], json!({"potion": "minecraft:healing"}));
    assert_eq!(c["minecraft:custom_name"], json!({"text": "Elixir"}));
    assert_eq!(c["minecraft:item_name"], json!("Base"));
    assert_eq!(c["minecraft:lore"], json!(["a", "z", "b"]));
    assert_eq!(c["minecraft:max_stack_size"], json!(16));
    assert!(!c.contains_key("minecraft:rarity"));
    assert_eq!(c["minecraft:ominous_bottle_amplifier"], json!(4));
}

#[test]
fn stew_effect_duration_is_in_ticks_except_instant_effects() {
    let table = one_item(
        "minecraft:suspicious_stew",
        json!({"type": "minecraft:set_stew_effect", "effects": [
            {"type": "minecraft:night_vision", "duration": {"type": "minecraft:uniform", "min": 7, "max": 10}}]}),
    );
    for seed in 0..10 {
        let stack = &run(table.clone(), &JsonContext::default(), seed)[0];
        let list = stack.components["minecraft:suspicious_stew_effects"].as_array().unwrap();
        let d = list[0]["duration"].as_i64().unwrap();
        assert!((140..=200).contains(&d) && d % 20 == 0, "{d}");
        assert_eq!(list[0]["id"], "minecraft:night_vision");
    }
}

#[test]
fn damage_is_a_fraction_of_the_durability() {
    let table = one_item(
        "minecraft:iron_pickaxe",
        json!({"type": "minecraft:set_damage", "damage": {"type": "minecraft:uniform", "min": 0.5, "max": 0.75}}),
    );
    let max = i64::from(crate::item_data::max_damage(crate::items::id("minecraft:iron_pickaxe").unwrap()));
    for seed in 0..20 {
        let d = run(table.clone(), &JsonContext::default(), seed)[0].components["minecraft:damage"]
            .as_i64()
            .unwrap();
        assert!(d >= max / 4 - 1 && d <= max / 2 + 1, "{d} of {max}");
    }
    // Not damageable: nothing is set.
    let stick = one_item("minecraft:stick", json!({"type": "minecraft:set_damage", "damage": 0.5}));
    assert!(run(stick, &JsonContext::default(), 1)[0].components.is_empty());
}

#[test]
fn smelting_turns_raw_food_into_cooked_food() {
    let table = one_item(
        "minecraft:beef",
        json!([{"type": "minecraft:set_count", "count": 3}, {"type": "minecraft:furnace_smelt"}]),
    );
    let stack = &run(table, &JsonContext::default(), 1)[0];
    assert_eq!((stack.name.as_str(), stack.count), ("minecraft:cooked_beef", 3));
}

#[test]
fn filtered_runs_the_matching_branch() {
    let table = one_item(
        "minecraft:map",
        json!({"type": "minecraft:filtered", "item_filter": {"items": "minecraft:map"},
               "on_pass": {"type": "minecraft:set_count", "count": 5}, "on_fail": {"type": "minecraft:discard"}}),
    );
    assert_eq!(run(table, &JsonContext::default(), 1)[0].count, 5);
    let table = one_item(
        "minecraft:map",
        json!({"type": "minecraft:filtered", "item_filter": {"predicates": {"minecraft:map_id": {}}},
               "on_fail": {"type": "minecraft:discard"}}),
    );
    assert!(run(table, &JsonContext::default(), 1).is_empty());
}

#[test]
fn toggle_tooltips_hides_and_shows_components() {
    let table = one_item(
        "minecraft:diamond_sword",
        json!([
            {"type": "minecraft:toggle_tooltips", "toggles": {"minecraft:enchantments": false, "minecraft:attribute_modifiers": false}},
            {"type": "minecraft:toggle_tooltips", "toggles": {"minecraft:attribute_modifiers": true}}
        ]),
    );
    let stack = &run(table, &JsonContext::default(), 1)[0];
    assert_eq!(
        stack.components["minecraft:tooltip_display"],
        json!({"hidden_components": ["minecraft:enchantments"]})
    );
}

#[test]
fn conditions_on_the_killer_and_the_tool() {
    let table = json!({"pools": [
        {"rolls": 1, "condition": {"type": "minecraft:killed_by_player"}, "entries": [{"type": "minecraft:item", "name": "minecraft:bone"}]},
        {"rolls": 1, "condition": {"type": "minecraft:match_tool", "predicate": {"items": "#minecraft:pickaxes"}},
         "entries": [{"type": "minecraft:item", "name": "minecraft:flint"}]},
        {"rolls": 1, "condition": {"type": "minecraft:entity_properties", "entity": "this",
                                    "predicate": {"minecraft:entity_type": "#minecraft:skeletons", "minecraft:flags": {"is_on_fire": true}}},
         "entries": [{"type": "minecraft:item", "name": "minecraft:coal"}]},
        {"rolls": 1, "condition": {"type": "minecraft:random_chance_with_enchanted_bonus",
                                    "unenchanted_chance": 0.0, "enchantment": "minecraft:looting",
                                    "enchanted_chance": {"type": "minecraft:linear", "base": 1.0, "per_level_above_first": 0.0}},
         "entries": [{"type": "minecraft:item", "name": "minecraft:feather"}]}
    ]});
    let names = |ctx: &JsonContext| -> Vec<String> { run(table.clone(), ctx, 4).into_iter().map(|s| s.name).collect() };
    assert!(names(&JsonContext::default()).is_empty());
    let mut ctx = JsonContext {
        killed_by_player: true,
        looting: 1,
        tool: Some(LootStack::new("minecraft:iron_pickaxe", 1)),
        this_entity: Some(EntityInfo {
            kind: "minecraft:stray".into(),
            flags: vec!["is_on_fire".into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(names(&ctx), ["minecraft:bone", "minecraft:flint", "minecraft:coal", "minecraft:feather"]);
    ctx.this_entity.as_mut().unwrap().flags.clear();
    assert_eq!(names(&ctx), ["minecraft:bone", "minecraft:flint", "minecraft:feather"]);
}

#[test]
fn table_bonus_and_apply_bonus_read_the_tool() {
    let table = json!({"pools": [{"rolls": 1,
        "condition": {"type": "minecraft:table_bonus", "enchantment": "minecraft:fortune", "chances": [0.0, 1.0]},
        "entries": [{"type": "minecraft:item", "name": "minecraft:wheat_seeds", "modifier":
            {"type": "minecraft:apply_bonus", "enchantment": "minecraft:fortune", "formula": "minecraft:ore_drops"}}]}]});
    assert!(run(table.clone(), &JsonContext::default(), 1).is_empty());
    let mut tool = LootStack::new("minecraft:diamond_pickaxe", 1);
    tool.components.insert("minecraft:enchantments".into(), json!({"minecraft:fortune": 1}));
    let ctx = JsonContext {
        tool: Some(tool),
        ..Default::default()
    };
    let counts: std::collections::BTreeSet<i32> = (0..40).map(|s| run(table.clone(), &ctx, s)[0].count).collect();
    assert!(counts.iter().all(|c| (1..=2).contains(c)) && counts.contains(&2), "{counts:?}");
}

#[test]
fn weights_follow_luck_and_quality() {
    let table = json!({"pools": [{"rolls": 1, "entries": [
        {"type": "minecraft:item", "name": "minecraft:cod", "weight": 1, "quality": -1},
        {"type": "minecraft:item", "name": "minecraft:salmon", "weight": 1, "quality": 3}]}]});
    let tally = |luck: f32| {
        let ctx = JsonContext { luck, ..Default::default() };
        (0..300).filter(|s| run(table.clone(), &ctx, *s)[0].name == "minecraft:salmon").count()
    };
    assert!(tally(0.0) > 100 && tally(0.0) < 200);
    assert_eq!(tally(1.0), 300);
}

#[test]
fn nested_modifiers_apply_from_the_inside_out() {
    let table = json!({
        "modifier": {"type": "minecraft:set_count", "count": 9, "add": true},
        "pools": [{"rolls": 1, "modifier": {"type": "minecraft:set_count", "count": 2, "add": true},
            "entries": [{"type": "minecraft:alternatives", "modifier": {"type": "minecraft:set_count", "count": 3, "add": true},
                "children": [{"type": "minecraft:item", "name": "minecraft:stick",
                              "condition": {"type": "minecraft:killed_by_player"}},
                             {"type": "minecraft:item", "name": "minecraft:apple",
                              "modifier": {"type": "minecraft:set_count", "count": 4}}]}]}]});
    let stack = &run(table, &JsonContext::default(), 1)[0];
    assert_eq!((stack.name.as_str(), stack.count), ("minecraft:apple", 4 + 3 + 2 + 9));
}

#[test]
fn tag_entries_and_nested_tables() {
    let table = json!({"pools": [
        {"rolls": 1, "entries": [{"type": "minecraft:tag", "items": "#minecraft:creeper_drop_music_discs", "expand": true}]},
        {"rolls": 1, "entries": [{"type": "minecraft:loot_table", "value": "minecraft:entities/zombie"}]}]});
    let stacks = run(table, &JsonContext::default(), 2);
    assert!(stacks[0].name.starts_with("minecraft:music_disc_"), "{}", stacks[0].name);
}

#[test]
fn a_single_choice_does_not_draw_a_number() {
    // `LootPool.addRandomItem` skips `nextInt` when only one entry is valid.
    let one = json!({"pools": [{"rolls": 1, "entries": [{"type": "minecraft:item", "name": "minecraft:stick", "modifier":
        {"type": "minecraft:set_count", "count": {"type": "minecraft:uniform", "min": 1, "max": 60}}}]}]});
    let mut rng = SplitMix64(7);
    let first = roll_value(&one, &JsonContext::default(), &mut NoWorld, &mut rng)[0].count;
    let mut check = SplitMix64(7);
    assert_eq!(first, 1 + check.next_int(60) as i32);
}

#[test]
fn filling_a_container_shuffles_and_splits_in_vanilla_order() {
    let table = json!({"pools": [{"rolls": 1, "entries": [{"type": "minecraft:item", "name": "minecraft:arrow", "modifier":
        {"type": "minecraft:set_count", "count": 8}}]}]});
    let free: Vec<usize> = (0..27).collect();
    let filled = fill_container(&table, &JsonContext::default(), &mut NoWorld, &mut SplitMix64(5), &free);
    // With room to spare the stack of 8 is split into several smaller ones.
    assert!(filled.len() > 1);
    assert_eq!(filled.iter().map(|(_, s)| s.count).sum::<i32>(), 8);
    let mut slots: Vec<usize> = filled.iter().map(|(s, _)| *s).collect();
    slots.sort_unstable();
    slots.dedup();
    assert_eq!(slots.len(), filled.len());
}

#[test]
fn modifiers_apply_to_an_existing_stack() {
    let modifier = json!([{"type": "minecraft:set_count", "count": 2, "add": true}, {"type": "minecraft:set_name", "name": "x"}]);
    let stack = apply_modifier(
        &modifier,
        &JsonContext::default(),
        &mut NoWorld,
        &mut SplitMix64(1),
        LootStack::new("minecraft:apple", 3),
    );
    assert_eq!(stack.count, 5);
    assert_eq!(stack.components["minecraft:custom_name"], "x");
}

#[test]
fn every_table_rolls_without_panicking() {
    let ctx = JsonContext {
        killed_by_player: true,
        luck: 1.0,
        ..Default::default()
    };
    for (id, _) in crate::datapack::loot_tables() {
        for seed in 0..3 {
            let stacks = roll_table(id, &ctx, &mut NoWorld, &mut SplitMix64(seed)).unwrap();
            for stack in stacks {
                assert!(stack.count > 0, "{id}");
                assert!(crate::items::id(&stack.name).is_some(), "{id}: {}", stack.name);
            }
        }
    }
}

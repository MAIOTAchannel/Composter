//! The remaining advancement triggers and the predicates they need: entity `components`, `nbt`,
//! `type_specific` and type tags, item components, structure and smoke locations, the weapon and
//! the kills of an arrow, and the `loot` reward.

use composter_world::{BlockState, Dimension, Rotation};
use serde_json::json;

use super::*;
use crate::game::predicates::{
    EntityFacts, Env, LightningFacts, PlayerFacts, RaiderFacts, condition_matches, entity_matches,
    item_matches,
};
use crate::game::triggers::AdvAttack;
use crate::session::{Face, GameMode};

fn done(g: &Game, c: &Client, id: &str) -> bool {
    player(g, c).advancements.get(id).is_some_and(|a| a.done)
}

fn facts(kind: &str) -> EntityFacts {
    EntityFacts::at(
        kind,
        Position {
            x: 0.5,
            y: -60.0,
            z: 0.5,
        },
        "minecraft:overworld",
    )
}

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

/// Runs `check` with an environment whose world answers `structures` at every block.
fn with_env<R>(
    structures: &[&str],
    block_at: &dyn Fn(i32, i32, i32) -> Option<BlockState>,
    check: impl FnOnce(&Env) -> R,
) -> R {
    let no_biome = |_: i32, _: i32, _: i32| None::<String>;
    let ids: Vec<String> = structures.iter().map(|s| (*s).to_owned()).collect();
    let structures_at = move |_: i32, _: i32, _: i32| ids.clone();
    let env = Env {
        this: None,
        origin: [0.0; 3],
        dimension: "minecraft:overworld",
        tool: None,
        block: None,
        block_at,
        biome_at: &no_biome,
        structures_at: &structures_at,
        light_at: &|_, _, _| 0,
    };
    check(&env)
}

#[test]
fn entity_predicates_read_tags_components_nbt_and_type_specific_data() {
    use composter_nbt::{Compound, Tag};
    let none = |_: i32, _: i32, _: i32| None;
    with_env(&[], &none, |env| {
        // Entity type tags beyond `#minecraft:boat`.
        let skeleton = facts("minecraft:skeleton");
        assert!(entity_matches(&json!({"minecraft:entity_type": "#minecraft:skeletons"}), env, &skeleton));
        assert!(!entity_matches(&json!({"minecraft:entity_type": "#minecraft:raiders"}), env, &skeleton));
        let pillager = facts("minecraft:pillager");
        assert!(entity_matches(&json!({"minecraft:entity_type": "#minecraft:raiders"}), env, &pillager));

        // Components and nbt.
        let mut cat = facts("minecraft:cat");
        cat.components
            .push(("minecraft:cat/variant".into(), json!("minecraft:all_black")));
        cat.nbt = Some(Tag::Compound(
            Compound::new()
                .with("variant", Tag::string("minecraft:all_black"))
                .with("Age", 0),
        ));
        assert!(entity_matches(&json!({"minecraft:components": {"minecraft:cat/variant": "minecraft:all_black"}}), env, &cat));
        assert!(!entity_matches(&json!({"minecraft:components": {"minecraft:cat/variant": "minecraft:tabby"}}), env, &cat));
        assert!(!entity_matches(&json!({"minecraft:components": {"minecraft:wolf/variant": "minecraft:pale"}}), env, &cat));
        assert!(entity_matches(&json!({"minecraft:nbt": "{variant:\"minecraft:all_black\"}"}), env, &cat));
        assert!(!entity_matches(&json!({"minecraft:nbt": "{variant:\"minecraft:tabby\"}"}), env, &cat));

        // Type specific data.
        let mut bolt = facts("minecraft:lightning_bolt");
        bolt.lightning = Some(LightningFacts {
            blocks_set_on_fire: 0,
            entity_struck: None,
        });
        assert!(entity_matches(&json!({"minecraft:type_specific/lightning": {"blocks_set_on_fire": 0}}), env, &bolt));
        assert!(!entity_matches(&json!({"minecraft:type_specific/lightning": {"blocks_set_on_fire": {"min": 1}}}), env, &bolt));
        let mut slime = facts("minecraft:slime");
        slime.cube_size = Some(2);
        assert!(entity_matches(&json!({"minecraft:type_specific/cube_mob": {"size": {"min": 2}}}), env, &slime));
        assert!(!entity_matches(&json!({"minecraft:type_specific/cube_mob": {"size": 4}}), env, &slime));
        let mut captain = facts("minecraft:pillager");
        captain.raider = Some(RaiderFacts {
            has_raid: false,
            is_captain: true,
        });
        assert!(entity_matches(&json!({"minecraft:type_specific/raider": {"is_captain": true}}), env, &captain));
        assert!(!entity_matches(&json!({"minecraft:type_specific/raider": {"has_raid": true}}), env, &captain));
        let mut player = facts("minecraft:player");
        player.player = Some(Box::new(PlayerFacts {
            gamemode: "survival",
            level: 7,
            food: 20,
            saturation: 5.0,
            advancements: vec![("minecraft:story/root".into(), true, vec!["crafting_table".into()])],
            looking_at: Some(Box::new(facts("minecraft:ender_dragon"))),
            recipes: vec!["minecraft:stick".into()],
            stats: vec![("minecraft:custom".into(), "minecraft:jump".into(), 12)],
            input: vec!["sneak"],
        }));
        let spec = |v: serde_json::Value| json!({"minecraft:type_specific/player": v});
        assert!(entity_matches(&spec(json!({"gamemode": ["survival"], "level": {"min": 5}})), env, &player));
        assert!(!entity_matches(&spec(json!({"gamemode": ["creative"]})), env, &player));
        assert!(entity_matches(&spec(json!({"advancements": {"minecraft:story/root": true}})), env, &player));
        assert!(entity_matches(&spec(json!({"advancements": {"minecraft:story/root": {"crafting_table": true}}})), env, &player));
        assert!(!entity_matches(&spec(json!({"advancements": {"minecraft:story/root": {"other": true}}})), env, &player));
        assert!(entity_matches(&spec(json!({"looking_at": {"minecraft:entity_type": "minecraft:ender_dragon"}})), env, &player));
        assert!(entity_matches(&spec(json!({"recipes": {"minecraft:stick": true, "minecraft:bow": false}})), env, &player));
        assert!(entity_matches(
            &spec(json!({"stats": [{"type": "minecraft:custom", "stat": "minecraft:jump", "value": {"min": 10}}]})),
            env,
            &player
        ));
        assert!(entity_matches(&spec(json!({"input": {"sneak": true, "jump": false}})), env, &player));
        assert!(!entity_matches(&spec(json!({"input": {"sprint": true}})), env, &player));
        // What is not judged fails.
        assert!(!entity_matches(&spec(json!({"unknown": 1})), env, &player));
    });
}

#[test]
fn entity_predicates_judge_slots_team_movement_and_periodic_ticks() {
    let none = |_: i32, _: i32, _: i32| None;
    with_env(&[], &none, |env| {
        let mut e = facts("minecraft:player");
        e.slots = vec![("hotbar.3".into(), stack("minecraft:diamond", 4))];
        e.team = Some("red".into());
        e.velocity = Some([0.3, -0.5, 0.4]);
        e.fall_distance = 6.0;
        e.age = Some(40);
        assert!(entity_matches(&json!({"slots": {"hotbar.3": {"items": "minecraft:diamond"}}}), env, &e));
        assert!(!entity_matches(&json!({"slots": {"hotbar.4": {"items": "minecraft:diamond"}}}), env, &e));
        assert!(entity_matches(&json!({"team": "red"}), env, &e));
        assert!(!entity_matches(&json!({"team": "blue"}), env, &e));
        assert!(entity_matches(
            &json!({"movement": {"horizontal_speed": {"min": 0.49, "max": 0.51}, "vertical_speed": {"min": 0.4}, "fall_distance": {"min": 5}}}),
            env,
            &e
        ));
        assert!(entity_matches(&json!({"periodic_tick": 20}), env, &e));
        assert!(!entity_matches(&json!({"periodic_tick": 30}), env, &e));
        assert!(!entity_matches(&json!({"targeted_entity": {"minecraft:entity_type": "minecraft:cow"}}), env, &e));
        e.targeted = Some(Box::new(facts("minecraft:cow")));
        assert!(entity_matches(&json!({"targeted_entity": {"minecraft:entity_type": "minecraft:cow"}}), env, &e));
    });
}

#[test]
fn location_predicates_judge_light_and_fluids() {
    let water = composter_data::blocks::default_state("minecraft:water").unwrap();
    let block_at = move |_: i32, y: i32, _: i32| (y == -60).then_some(water);
    let no_biome = |_: i32, _: i32, _: i32| None::<String>;
    let no_structures = |_: i32, _: i32, _: i32| Vec::<String>::new();
    let light = |_: i32, y: i32, _: i32| if y == -60 { 9 } else { 0 };
    let env = Env {
        this: None,
        origin: [0.0; 3],
        dimension: "minecraft:overworld",
        tool: None,
        block: None,
        block_at: &block_at,
        biome_at: &no_biome,
        structures_at: &no_structures,
        light_at: &light,
    };
    let here = facts("minecraft:player");
    let loc = |v: serde_json::Value| json!({"minecraft:location": v});
    assert!(entity_matches(&loc(json!({"light": {"light": {"min": 8, "max": 10}}})), &env, &here));
    assert!(!entity_matches(&loc(json!({"light": {"light": {"min": 10}}})), &env, &here));
    assert!(entity_matches(&loc(json!({"fluid": {"fluids": "minecraft:water"}})), &env, &here));
    assert!(entity_matches(&loc(json!({"fluid": {"fluids": "#water"}})), &env, &here));
    assert!(!entity_matches(&loc(json!({"fluid": {"fluids": "minecraft:lava"}})), &env, &here));
}

#[test]
fn item_predicates_judge_custom_data_potions_and_trims() {
    let mut s = stack("minecraft:potion", 1);
    crate::components::set(
        &mut s,
        "minecraft:potion_contents",
        Some(composter_nbt::Tag::Compound(composter_nbt::Compound::new().with("potion", "minecraft:swiftness"))),
    );
    crate::components::set(
        &mut s,
        "minecraft:custom_data",
        Some(composter_nbt::Tag::Compound(composter_nbt::Compound::new().with("tag", "x").with("n", 3))),
    );
    crate::components::set(
        &mut s,
        "minecraft:trim",
        Some(composter_nbt::Tag::Compound(
            composter_nbt::Compound::new().with("material", "minecraft:gold").with("pattern", "minecraft:coast"),
        )),
    );
    let pred = |v: serde_json::Value| json!({"predicates": v});
    assert!(item_matches(&pred(json!({"minecraft:potion_contents": "minecraft:swiftness"})), &s));
    assert!(!item_matches(&pred(json!({"minecraft:potion_contents": "minecraft:healing"})), &s));
    assert!(item_matches(&pred(json!({"minecraft:custom_data": "{tag:\"x\"}"})), &s));
    assert!(!item_matches(&pred(json!({"minecraft:custom_data": "{tag:\"y\"}"})), &s));
    assert!(item_matches(&pred(json!({"minecraft:trim": {"material": "minecraft:gold"}})), &s));
    assert!(!item_matches(&pred(json!({"minecraft:trim": {"pattern": "minecraft:vex"}})), &s));
}

#[test]
fn item_predicates_judge_components_and_the_jukebox_and_damage_sub_predicates() {
    let mut sword = stack("minecraft:iron_sword", 1);
    assert!(item_matches(&json!({"items": "minecraft:iron_sword", "components": {"minecraft:damage": 0}}), &sword));
    // The name every item has by default.
    assert!(item_matches(&json!({"components": {"minecraft:item_name": {"translate": "item.minecraft.iron_sword"}}}), &sword));
    assert!(item_matches(
        &json!({"components": {"minecraft:item_name": {"translate": "block.minecraft.oak_planks"}}}),
        &stack("minecraft:oak_planks", 1)
    ));
    sword.damage = 5;
    assert!(!item_matches(&json!({"components": {"minecraft:damage": 0}}), &sword));
    assert!(item_matches(&json!({"predicates": {"minecraft:damage": {"damage": {"min": 5}}}}), &sword));
    assert!(item_matches(&json!({"predicates": {"minecraft:damage": {"durability": {"max": 245}}}}), &sword));
    assert!(!item_matches(&json!({"predicates": {"minecraft:damage": {"damage": {"max": 4}}}}), &sword));
    let jukebox = json!({"predicates": {"minecraft:jukebox_playable": {}}});
    assert!(item_matches(&jukebox, &stack("minecraft:music_disc_cat", 1)));
    assert!(!item_matches(&jukebox, &sword));
    // A component the stack does not carry.
    assert!(!item_matches(&json!({"components": {"minecraft:banner_patterns": []}}), &sword));
    assert!(!item_matches(&json!({"predicates": {"minecraft:trim": {}}}), &sword));
}

#[test]
fn location_predicates_find_structures_and_smoke_over_campfires() {
    let structure = json!({"type": "minecraft:location_check", "predicate": {"structures": "minecraft:trial_chambers"}});
    let none = |_: i32, _: i32, _: i32| None;
    assert!(with_env(&["minecraft:trial_chambers"], &none, |env| condition_matches(&structure, env)));
    assert!(with_env(&["trial_chambers", "minecraft:village_plains"], &none, |env| condition_matches(&structure, env)));
    assert!(!with_env(&["minecraft:village_plains"], &none, |env| condition_matches(&structure, env)));
    assert!(!with_env(&[], &none, |env| condition_matches(&structure, env)));

    let campfire = composter_data::blocks::state_from_properties("minecraft:campfire", &[("lit", "true")]).unwrap();
    let smokey = json!({"type": "minecraft:location_check", "offsetY": 5, "predicate": {"smokey": true}});
    let over = move |_: i32, y: i32, _: i32| Some(if y == 2 { campfire } else { BlockState::AIR });
    assert!(with_env(&[], &over, |env| condition_matches(&smokey, env)));
    let far = move |_: i32, y: i32, _: i32| Some(if y == -3 { campfire } else { BlockState::AIR });
    assert!(!with_env(&[], &far, |env| condition_matches(&smokey, env)));
}

#[test]
fn falling_from_world_height_completes_the_fall_advancement_when_the_fall_ends() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    {
        let p = player_mut(&mut g, &c);
        p.position.y = -60.0;
        p.fall_distance = 390.0;
        p.adv_sync.fall_start = Some(Position { x: 0.5, y: 330.0, z: 0.5 });
    }
    g.reset_fall_distance(i);
    assert!(done(&g, &c, "adventure/fall_from_world_height"));
    assert!(player(&g, &c).adv_sync.fall_start.is_none());
    assert_eq!(player(&g, &c).fall_distance, 0.0);

    // A short fall does not count.
    let mut g = game(4, 4);
    let c = loaded(&mut g, "bob", 2);
    let i = index_of(&g, &c);
    {
        let p = player_mut(&mut g, &c);
        p.position.y = -60.0;
        p.adv_sync.fall_start = Some(Position { x: 0.5, y: 100.0, z: 0.5 });
    }
    g.reset_fall_distance(i);
    assert!(!done(&g, &c, "adventure/fall_from_world_height"));
}

#[test]
fn the_tick_notes_where_a_fall_began() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    step(&mut g);
    assert!(player(&g, &c).adv_sync.fall_start.is_none());
    {
        let p = player_mut(&mut g, &c);
        p.position.y = 200.0;
        p.fall_distance = 1.0;
    }
    step(&mut g);
    let start = player(&g, &c).adv_sync.fall_start.expect("the fall started");
    assert_eq!(start.y, 200.0);
}

#[test]
fn levitating_fifty_blocks_completes_levitate() {
    use crate::game::effects::{Target, ids};
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    step(&mut g);
    assert!(g.add_effect(Target::Player(i), composter_world::EffectInstance::new(ids::LEVITATION, 400, 0)));
    let start = player(&g, &c).position;
    assert_eq!(player(&g, &c).adv_sync.levitation.map(|(at, _)| at.y), Some(start.y));
    player_mut(&mut g, &c).position.y = start.y + 20.0;
    step(&mut g);
    assert!(!done(&g, &c, "end/levitate"));
    player_mut(&mut g, &c).position.y = start.y + 51.0;
    step(&mut g);
    assert!(done(&g, &c, "end/levitate"));
}

fn click_block(g: &mut Game, c: &Client, spot: BlockPos) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: spot,
        face: Face::Up,
        cursor: [0.5, 0.5, 0.5],
    });
    step(g);
}

#[test]
fn using_spyglass_advances_only_when_looking_at_the_matching_entity() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    g.players[i].position = at(0.5, 0.5);
    g.spawn_mob(kind("minecraft:parrot"), Position { x: 0.5, y: -59.0, z: 4.5 }).unwrap();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:spyglass", 1));
    assert!(!done(&g, &c, "adventure/spyglass_at_parrot"));
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    g.tick_using(i);
    assert!(done(&g, &c, "adventure/spyglass_at_parrot"));
    assert!(!done(&g, &c, "adventure/spyglass_at_ghast"));
}

#[test]
fn using_an_item_on_a_block_fires_with_the_block_as_the_tool_found_it() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let spot = BlockPos::new(3, -60, 0);
    g.set_block(spot, composter_data::blocks::default_state("minecraft:copper_block").unwrap());
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:honeycomb", 1));
    click_block(&mut g, &c, spot);
    assert!(done(&g, &c, "husbandry/wax_on"));
    assert!(!done(&g, &c, "husbandry/wax_off"));
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:iron_axe", 1));
    click_block(&mut g, &c, spot);
    assert!(done(&g, &c, "husbandry/wax_off"));
}

#[test]
fn a_refused_block_use_does_not_count_as_using_the_item() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let spot = BlockPos::new(3, -60, 0);
    // An axe on unwaxed, unweathered copper has nothing to do.
    g.set_block(spot, composter_data::blocks::default_state("minecraft:copper_block").unwrap());
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:iron_axe", 1));
    click_block(&mut g, &c, spot);
    assert!(!done(&g, &c, "husbandry/wax_off"));
    assert!(!done(&g, &c, "husbandry/wax_on"));
}

#[test]
fn taking_a_potion_out_of_a_brewing_stand_completes_brew_a_potion() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    let pos = BlockPos::new(3, -60, 5);
    let stand = composter_data::blocks::default_state("minecraft:brewing_stand").unwrap();
    g.apply_block_changes(&[(pos, stand)], crate::game::blocks::ContainerFate::Drop);
    assert!(g.chunks.ensure_container(pos));
    assert!(g.set_block_slot(pos, 0, crate::potion::potion_stack("potion", "awkward", 1)));
    let id = g.block_container_id(pos).unwrap();
    assert!(g.open_generic(i, id, false));
    assert!(!done(&g, &c, "nether/brew_potion"));
    g.slot_put(i, Slot::Container(0), None);
    assert!(done(&g, &c, "nether/brew_potion"));
}

#[test]
fn a_player_riding_a_boat_with_a_goat_completes_the_goat_boat_advancement() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let me = player(&g, &c).entity_id;
    let boat = g
        .spawn_vehicle("minecraft:oak_boat", at(2.5, 0.5), 0.0)
        .unwrap();
    let goat = g.spawn_mob(kind("minecraft:goat"), at(2.5, 0.5)).unwrap();
    assert!(g.mount_entity(me, boat));
    assert!(!done(&g, &c, "husbandry/ride_a_boat_with_a_goat"), "alone in the boat");
    g.rides.unlink(me);
    assert!(g.mount_entity(goat, boat));
    assert!(g.mount_entity(me, boat));
    assert!(done(&g, &c, "husbandry/ride_a_boat_with_a_goat"));
}

#[test]
fn a_lightning_bolt_with_a_villager_nearby_and_no_fire_completes_the_rod_advancement() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    g.world.difficulty = composter_world::Difficulty::Easy;
    let villager = g.spawn_mob(kind("minecraft:villager"), at(8.5, 0.5)).unwrap();
    assert!(g.mobs.contains_key(&villager));
    g.spawn_lightning(at(0.5, 0.5));
    for _ in 0..60 {
        step(&mut g);
    }
    assert!(g.lightning.is_empty());
    assert!(done(&g, &c, "adventure/lightning_rod_with_villager_no_fire"));
}

#[test]
fn a_lightning_bolt_that_sets_fire_does_not_count_as_fire_free() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    g.world.difficulty = composter_world::Difficulty::Hard;
    g.spawn_mob(kind("minecraft:villager"), at(8.5, 0.5));
    g.spawn_lightning(at(0.5, 0.5));
    for _ in 0..60 {
        step(&mut g);
    }
    assert!(!done(&g, &c, "adventure/lightning_rod_with_villager_no_fire"));
}

#[test]
fn winning_a_raid_makes_a_hero_of_the_village() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    g.trigger_hero_of_the_village(index_of(&g, &c));
    assert!(done(&g, &c, "adventure/hero_of_the_village"));
}

#[test]
fn feeding_two_animals_and_waiting_for_the_baby_completes_breed_an_animal() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let cow = kind("minecraft:cow");
    let a = g.spawn_mob(cow, at(1.5, 2.5)).unwrap();
    let b = g.spawn_mob(cow, at(2.5, 2.5)).unwrap();
    step(&mut g);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:wheat", 8));
    for id in [a, b] {
        c.send(ClientAction::InteractMob {
            target: id,
            hand: Hand::Main,
        });
        step(&mut g);
    }
    assert!(g.mobs[&a].love_cause.is_some() && g.mobs[&b].love_cause.is_some());
    for _ in 0..600 {
        step(&mut g);
        if done(&g, &c, "husbandry/breed_an_animal") {
            break;
        }
    }
    assert!(g.mobs.values().any(|m| m.kind == cow && m.baby_ticks > 0), "a calf was born");
    assert!(done(&g, &c, "husbandry/breed_an_animal"));
}

#[test]
fn offering_gold_to_a_piglin_is_an_interaction_with_the_entity() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let piglin = g.spawn_mob(kind("minecraft:piglin"), at(2.5, 0.5)).unwrap();
    step(&mut g);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:gold_ingot", 2));
    c.send(ClientAction::InteractMob {
        target: piglin,
        hand: Hand::Main,
    });
    step(&mut g);
    assert!(done(&g, &c, "nether/distract_piglin"));
}

#[test]
fn killing_a_raid_captain_completes_voluntary_exile() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let pillager = g.spawn_mob(kind("minecraft:pillager"), at(2.5, 0.5)).unwrap();
    g.adv_attacker = Some(AdvAttack {
        player: player(&g, &c).profile.uuid,
        arrow: false,
        weapon: None,
        kills: Vec::new(),
    });
    // A plain pillager is not a captain.
    g.trigger_player_killed_entity(pillager);
    assert!(!done(&g, &c, "adventure/voluntary_exile"));
    {
        let m = g.mobs.get_mut(&pillager).unwrap();
        m.beh.patrol_leader = true;
        m.set_equipment("head", "minecraft:white_banner");
    }
    g.trigger_player_killed_entity(pillager);
    g.adv_attacker = None;
    assert!(done(&g, &c, "adventure/voluntary_exile"));
}

#[test]
fn arrows_remember_their_weapon_and_everything_a_piercing_shot_killed() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let uuid = player(&g, &c).profile.uuid;
    let crossbow = some_stack("minecraft:crossbow", 1);
    let kinds = [
        "minecraft:zombie",
        "minecraft:skeleton",
        "minecraft:creeper",
        "minecraft:spider",
        "minecraft:pig",
    ];
    let mut kills = Vec::new();
    for (n, name) in kinds.iter().enumerate() {
        let id = g.spawn_mob(kind(name), at(2.5 + n as f64, 0.5)).unwrap();
        g.adv_attacker = Some(AdvAttack {
            player: uuid,
            arrow: true,
            weapon: crossbow.clone(),
            kills: kills.clone(),
        });
        g.trigger_player_killed_entity(id);
        kills = g.adv_attacker.take().unwrap().kills;
        assert_eq!(kills.len(), n + 1);
        assert_eq!(done(&g, &c, "adventure/arbalistic"), n == 4, "after {} kills", n + 1);
    }
}

#[test]
fn the_loot_reward_rolls_the_table_into_the_inventory() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    assert!(player(&g, &c).inventory.iter().all(Option::is_none));
    g.reward_loot(i, "minecraft:chests/spawn_bonus_chest");
    let stacks = player(&g, &c).inventory.iter().flatten().count();
    assert!(stacks >= 3, "{stacks} stacks");
}

/// Whether the conditions of a (data pack) criterion of trigger `kind` hold for `ctx`.
fn holds(g: &Game, c: &Client, kind: &str, conditions: serde_json::Value, ctx: &crate::game::triggers::Ctx) -> bool {
    g.conditions_hold(index_of(g, c), kind, Some(&conditions), ctx, &std::cell::OnceCell::new())
}

#[test]
fn a_block_use_fires_default_block_use_and_an_item_use_fires_item_used_on_block() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let table = BlockPos::new(3, -60, 0);
    g.set_block(table, composter_data::blocks::default_state("minecraft:crafting_table").unwrap());
    g.fired_triggers.clear();
    click_block(&mut g, &c, table);
    assert!(g.fired_triggers.iter().any(|t| t == "default_block_use"));
    assert!(g.fired_triggers.iter().any(|t| t == "any_block_use"));
    assert!(!g.fired_triggers.iter().any(|t| t == "item_used_on_block"));

    let copper = BlockPos::new(3, -60, 2);
    g.set_block(copper, composter_data::blocks::default_state("minecraft:copper_block").unwrap());
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:honeycomb", 1));
    g.fired_triggers.clear();
    click_block(&mut g, &c, copper);
    assert!(g.fired_triggers.iter().any(|t| t == "item_used_on_block"));
    assert!(g.fired_triggers.iter().any(|t| t == "any_block_use"));
    assert!(!g.fired_triggers.iter().any(|t| t == "default_block_use"));
}

#[test]
fn block_use_conditions_judge_the_location_and_the_tool() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    g.set_block(BlockPos::new(3, -60, 0), composter_data::blocks::default_state("minecraft:crafting_table").unwrap());
    let ctx = crate::game::triggers::Ctx {
        block: composter_data::blocks::default_state("minecraft:crafting_table"),
        origin: Some([3.5, -59.5, 0.5]),
        tool: some_stack("minecraft:iron_axe", 1),
        ..Default::default()
    };
    let at_block = |name: &str| json!({"location": {"type": "minecraft:location_check", "predicate": {"block": {"blocks": name}}}});
    let with_tool = |name: &str| json!({"location": {"type": "minecraft:match_tool", "predicate": {"items": name}}});
    let table = at_block("minecraft:crafting_table");
    let chest = at_block("minecraft:chest");
    let axe = with_tool("minecraft:iron_axe");
    let pick = with_tool("minecraft:iron_pickaxe");
    for kind in ["any_block_use", "default_block_use"] {
        assert!(holds(&g, &c, kind, table.clone(), &ctx));
        assert!(!holds(&g, &c, kind, chest.clone(), &ctx));
    }
    assert!(holds(&g, &c, "any_block_use", axe, &ctx));
    assert!(!holds(&g, &c, "any_block_use", pick, &ctx));
}

fn fired(g: &Game, kind: &str) -> bool {
    g.fired_triggers.iter().any(|t| t == kind)
}

#[test]
fn wearing_a_tool_fires_item_durability_changed_with_the_remaining_durability() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    set_mode(&mut g, &c, GameMode::Survival);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:shears", 1));
    g.fired_triggers.clear();
    g.wear_hand_tool(i, Hand::Main);
    assert!(fired(&g, "item_durability_changed"));

    let max = i32::from(composter_data::items::max_damage(kind_item("minecraft:shears")));
    let mut stack = some_stack("minecraft:shears", 1).unwrap();
    stack.damage = 10;
    let ctx = crate::game::triggers::Ctx {
        item: Some(stack),
        durability: Some(max - 11),
        delta: Some(-1),
        ..Default::default()
    };
    let item = json!({"item": {"items": "minecraft:shears"}, "durability": {"min": max - 11}, "delta": {"max": -1}});
    assert!(holds(&g, &c, "item_durability_changed", item, &ctx));
    let too_worn = json!({"durability": {"min": max - 10}});
    assert!(!holds(&g, &c, "item_durability_changed", too_worn, &ctx));
    let other = json!({"item": {"items": "minecraft:shield"}});
    assert!(!holds(&g, &c, "item_durability_changed", other, &ctx));
}

fn kind_item(name: &str) -> u32 {
    composter_data::items::id(name).unwrap()
}

#[test]
fn coming_back_from_the_nether_fires_nether_travel_from_the_entry_position() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    let start = player(&g, &c).position;
    g.change_dimension(i, Dimension::Nether, Position { x: 24.5, y: 32.0, z: 24.5 }, Rotation::default(), true);
    assert_eq!(player(&g, &c).adv_sync.nether_entry.map(|p| p.x), Some(start.x));
    assert!(!fired(&g, "nether_travel"));
    g.change_dimension(i, Dimension::Overworld, Position { x: 3000.5, y: 64.0, z: 0.5 }, Rotation::default(), true);
    g.enter(Dimension::Overworld);
    assert!(fired(&g, "nether_travel"));
    assert!(player(&g, &c).adv_sync.nether_entry.is_none());
    // The advancement itself wants 7000 blocks.
    assert!(!done(&g, &c, "nether/fast_travel"));
    let ctx = crate::game::triggers::Ctx { start: Some([-4000.0, 64.0, 0.5]), ..Default::default() };
    let far = json!({"distance": {"horizontal": {"min": 7000.0}}});
    assert!(holds(&g, &c, "nether_travel", far, &ctx));
    let ctx = crate::game::triggers::Ctx { start: Some([0.5, 64.0, 0.5]), ..Default::default() };
    let far = json!({"distance": {"horizontal": {"min": 7000.0}}});
    assert!(!holds(&g, &c, "nether_travel", far, &ctx));
}

#[test]
fn a_fall_that_begins_above_an_explosion_fires_fall_after_explosion_with_its_cause() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    step(&mut g);
    let impact = Position { x: 0.5, y: 100.0, z: 0.5 };
    {
        let p = player_mut(&mut g, &c);
        p.adv_sync.explosion = Some((impact, Some("minecraft:wind_charge")));
        p.position.y = 108.0;
        p.fall_distance = 1.0;
    }
    g.fired_triggers.clear();
    step(&mut g);
    assert!(fired(&g, "fall_after_explosion"));
    assert!(player(&g, &c).adv_sync.explosion.is_none());
    // An explosion below the start of the fall is forgotten without firing.
    let mut g = game(4, 4);
    let c = loaded(&mut g, "bob", 2);
    step(&mut g);
    {
        let p = player_mut(&mut g, &c);
        p.adv_sync.explosion = Some((Position { x: 0.5, y: 150.0, z: 0.5 }, None));
        p.position.y = 108.0;
        p.fall_distance = 1.0;
    }
    g.fired_triggers.clear();
    step(&mut g);
    assert!(!fired(&g, "fall_after_explosion"));
    assert!(player(&g, &c).adv_sync.explosion.is_none());
}

#[test]
fn fall_after_explosion_conditions_check_the_cause_and_the_distance() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    step(&mut g);
    let ctx = crate::game::triggers::Ctx {
        start: Some([0.5, 90.0, 0.5]),
        cause: Some(EntityFacts::at("minecraft:wind_charge", Position { x: 0.5, y: 90.0, z: 0.5 }, "minecraft:overworld")),
        ..Default::default()
    };
    player_mut(&mut g, &c).position.y = 100.0;
    let wind = json!({"cause": {"type": "minecraft:entity_properties", "entity": "this", "predicate": {"minecraft:entity_type": "minecraft:wind_charge"}}, "distance": {"y": {"min": 7.0}}});
    assert!(holds(&g, &c, "fall_after_explosion", wind, &ctx));
    let tnt = json!({"cause": {"type": "minecraft:entity_properties", "entity": "this", "predicate": {"minecraft:entity_type": "minecraft:tnt"}}});
    assert!(!holds(&g, &c, "fall_after_explosion", tnt, &ctx));
    let near = json!({"distance": {"y": {"min": 20.0}}});
    assert!(!holds(&g, &c, "fall_after_explosion", near, &ctx));
}

#[test]
fn sliding_down_the_side_of_a_honey_block_fires_slide_down_block_once_a_second() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    step(&mut g);
    let honey = composter_data::blocks::default_state("minecraft:honey_block").unwrap();
    let pos = BlockPos::new(3, -55, 0);
    g.set_block(pos, honey);
    {
        let p = player_mut(&mut g, &c);
        // Beside the block (touching it), falling.
        p.position = Position { x: 2.7, y: -55.5, z: 0.5 };
        p.move_origin = Position { x: 2.7, y: -55.2, z: 0.5 };
        p.on_ground = false;
    }
    g.ticks = 40;
    g.fired_triggers.clear();
    g.track_movement_triggers_for_test(i);
    assert!(fired(&g, "slide_down_block"));
    // Not at a full second: nothing.
    g.ticks = 41;
    g.fired_triggers.clear();
    g.track_movement_triggers_for_test(i);
    assert!(!fired(&g, "slide_down_block"));
    // Standing on the ground: nothing.
    g.ticks = 60;
    player_mut(&mut g, &c).on_ground = true;
    g.track_movement_triggers_for_test(i);
    assert!(!fired(&g, "slide_down_block"));
}

#[test]
fn shearing_the_armor_off_a_wolf_fires_player_sheared_equipment_and_drops_it() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    set_mode(&mut g, &c, GameMode::Survival);
    g.players[i].position = at(0.5, 0.5);
    let wolf = g.spawn_mob(kind("minecraft:wolf"), Position { x: 0.5, y: -60.0, z: 2.5 }).unwrap();
    let uuid = g.players[i].profile.uuid;
    g.tame(wolf, uuid, crate::game::mobs::pets::Pet::Wolf);
    g.mobs.get_mut(&wolf).unwrap().equip("body", "minecraft:wolf_armor");
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:shears", 1));
    assert!(!done(&g, &c, "husbandry/remove_wolf_armor"));
    assert!(g.interact_ride_mob(i, wolf, Hand::Main));
    assert!(done(&g, &c, "husbandry/remove_wolf_armor"));
    assert!(!g.mobs[&wolf].has_equip("body"));
    assert!(g.items.values().any(|e| e.stack.item == kind_item("minecraft:wolf_armor")));
}

fn start_spear() -> (Game, Client, usize) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    set_mode(&mut g, &c, GameMode::Survival);
    g.players[i].position = at(0.5, 0.5);
    g.players[i].rotation = Rotation { yaw: 0.0, pitch: 0.0 };
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:iron_spear", 1));
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..12 {
        step(&mut g);
    }
    assert_eq!(g.players[i].using.as_ref().unwrap().ticks, 12);
    assert!(!fired(&g, "spear_mobs"));
    (g, c, i)
}

#[test]
fn spear_mobs_advancement_uses_real_movement_and_five_distinct_contacts() {
    let (mut g, c, i) = start_spear();
    for z in [3.0, 3.4, 3.8, 4.2, 4.6] {
        g.spawn_mob(kind("minecraft:zombie"), at(0.5, z)).unwrap();
    }
    c.send(ClientAction::Move {
        position: Some(at(0.5, 0.8)),
        rotation: None,
        on_ground: true,
    });
    step(&mut g);
    assert_eq!(g.players[i].using.as_ref().unwrap().contacts.len(), 5);
    assert!(fired(&g, "spear_mobs"));
    assert!(done(&g, &c, "adventure/spear_many_mobs"));
    assert_eq!(g.players[i].inventory[0].as_ref().unwrap().damage, 5);
}

#[test]
fn spear_mobs_remembers_contacts_but_requires_an_effect_and_resets_on_release() {
    let (mut g, c, i) = start_spear();
    for z in [3.0, 3.4, 3.8, 4.2] {
        g.spawn_mob(kind("minecraft:zombie"), at(0.5, z)).unwrap();
    }
    g.players[i].using.as_mut().unwrap().ticks = 11;
    g.tick_using(i);
    assert!(g.players[i].using.as_ref().unwrap().contacts.is_empty());
    g.tick_using(i);
    assert_eq!(g.players[i].using.as_ref().unwrap().contacts.len(), 4);
    assert!(!fired(&g, "spear_mobs"));
    g.players[i].known_movement = [0.0, 0.0, 0.3];
    g.ticks += 9;
    g.tick_using(i);
    assert!(!fired(&g, "spear_mobs"));
    g.ticks += 1;
    g.tick_using(i);
    assert!(fired(&g, "spear_mobs"));
    assert_eq!(g.players[i].using.as_ref().unwrap().contacts.len(), 4);
    assert!(!done(&g, &c, "adventure/spear_many_mobs"));
    g.spawn_mob(kind("minecraft:zombie"), at(0.5, 4.6)).unwrap();
    g.tick_using(i);
    assert!(done(&g, &c, "adventure/spear_many_mobs"));
    g.release_using(i);
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    assert!(g.players[i].using.as_ref().unwrap().contacts.is_empty());
}

#[test]
fn spear_mobs_excludes_targets_behind_blocks_out_of_reach_or_before_the_minimum() {
    let (mut g, _client, i) = start_spear();
    g.players[i].known_movement = [0.0, 0.0, 0.3];
    for z in [1.2, 3.5, 7.5] {
        g.spawn_mob(kind("minecraft:zombie"), at(0.5, z)).unwrap();
    }
    let wall = BlockPos::new(0, -59, 2);
    assert!(g.set_block(wall, composter_data::blocks::default_state("minecraft:stone").unwrap()));
    g.tick_using(i);
    assert!(!fired(&g, "spear_mobs"));
    assert!(g.players[i].using.as_ref().unwrap().contacts.is_empty());
    assert!(g.set_block(wall, BlockState::AIR));
    g.tick_using(i);
    assert_eq!(g.players[i].using.as_ref().unwrap().contacts.len(), 1);
}

#[test]
fn spear_mobs_predicates_check_count_bounds_and_player_conditions() {
    use crate::game::triggers::Ctx;
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    set_mode(&mut g, &c, GameMode::Survival);
    g.players[i].position = at(0.5, 0.5);
    g.players[i].sprinting = true;
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:iron_spear", 1));

    let player_cell = std::cell::OnceCell::new();
    let ctx_one = Ctx {
        count: Some(1),
        ..Default::default()
    };
    let ctx_three = Ctx {
        count: Some(3),
        ..Default::default()
    };

    // Optional count: omitted count matches any hit (>= 1).
    let no_count = json!({});
    assert!(g.conditions_hold(i, "spear_mobs", Some(&no_count), &ctx_one, &player_cell));

    // Positive integer count: matches when actual >= required, rejects <= 0 in predicate.
    let need_three = json!({ "count": 3 });
    assert!(!g.conditions_hold(i, "spear_mobs", Some(&need_three), &ctx_one, &player_cell));
    assert!(g.conditions_hold(i, "spear_mobs", Some(&need_three), &ctx_three, &player_cell));
    let invalid_zero = json!({ "count": 0 });
    assert!(!g.conditions_hold(i, "spear_mobs", Some(&invalid_zero), &ctx_three, &player_cell));

    // Player predicate: equipment/slots/flags/location.
    let spear_and_sprint = json!({
        "count": 1,
        "player": {
            "condition": "minecraft:entity_properties",
            "entity": "this",
            "predicate": {
                "flags": { "is_sprinting": true },
                "equipment": { "mainhand": { "items": "#minecraft:spears" } },
                "slots": { "weapon.mainhand": { "items": "minecraft:iron_spear" } },
                "location": { "dimension": "minecraft:overworld" }
            }
        }
    });
    assert!(g.conditions_hold(i, "spear_mobs", Some(&spear_and_sprint), &ctx_one, &player_cell));

    // Player predicate: riding a mount (vehicle check).
    let mounted = json!({
        "count": 1,
        "player": {
            "condition": "minecraft:entity_properties",
            "entity": "this",
            "predicate": {
                "vehicle": { "type": "minecraft:horse" }
            }
        }
    });
    assert!(!g.conditions_hold(i, "spear_mobs", Some(&mounted), &ctx_one, &player_cell));

    let horse = g.spawn_mob(kind("minecraft:horse"), at(0.5, 0.5)).unwrap();
    let rider_id = g.players[i].entity_id;
    g.mount_entity(rider_id, horse);
    let mounted_cell = std::cell::OnceCell::new();
    assert!(g.conditions_hold(i, "spear_mobs", Some(&mounted), &ctx_one, &mounted_cell));

    // Player predicate: composite LootItemCondition (all_of + inverted).
    let wrong_mount = json!({
        "player": {
            "condition": "minecraft:all_of",
            "terms": [
                {
                    "condition": "minecraft:entity_properties",
                    "entity": "this",
                    "predicate": { "vehicle": { "type": "minecraft:horse" } }
                },
                {
                    "condition": "minecraft:inverted",
                    "term": {
                        "condition": "minecraft:entity_properties",
                        "entity": "this",
                        "predicate": { "flags": { "is_sneaking": true } }
                    }
                }
            ]
        }
    });
    assert!(g.conditions_hold(i, "spear_mobs", Some(&wrong_mount), &ctx_one, &mounted_cell));
}

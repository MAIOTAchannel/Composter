//! Occurrences about blocks and stations: bell rings, furnace, campfire and brewing stand starts, cooking,
//! crafters, priming TNT, cauldron levels, sponges, fluid levels, entity forms, sculk blooms, hopper
//! searches, placement checks and armor dispensers. Flat world: y = -60 is the first air layer.

use std::sync::{Arc, Mutex};

use composter_data::blocks;

use super::*;
use crate::extension::{CoreApi, Event, Extension, interest};
use crate::game::blocks::ContainerFate;
use crate::game::tnt::Prime;
use crate::session::GameMode;

type Seen = Arc<Mutex<Vec<(String, Vec<String>, Vec<f64>)>>>;
type Decide =
    Box<dyn FnMut(&str, &mut Vec<String>, &mut Vec<f64>, &mut Vec<Option<ItemStack>>) -> bool + Send>;

/// Records every occurrence and lets `decide` change it or cancel (by returning true).
struct Script {
    seen: Seen,
    mask: u32,
    decide: Decide,
}

impl Extension for Script {
    fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
        if let Event::Occurrence { kind, strs, nums, stacks, cancelled } = event {
            self.seen.lock().unwrap().push(((*kind).to_owned(), strs.clone(), nums.clone()));
            if (self.decide)(kind, strs, nums, stacks) {
                *cancelled = true;
            }
        }
    }

    fn interest(&self) -> u32 {
        self.mask
    }
}

fn script_with(
    g: &mut Game,
    mask: u32,
    decide: impl FnMut(&str, &mut Vec<String>, &mut Vec<f64>, &mut Vec<Option<ItemStack>>) -> bool + Send + 'static,
) -> Seen {
    let seen: Seen = Arc::default();
    g.set_extension(Some(Box::new(Script { seen: seen.clone(), mask, decide: Box::new(decide) })));
    g.start_extension();
    seen
}

fn script(
    g: &mut Game,
    decide: impl FnMut(&str, &mut Vec<String>, &mut Vec<f64>, &mut Vec<Option<ItemStack>>) -> bool + Send + 'static,
) -> Seen {
    script_with(g, interest::ALL, decide)
}

fn watching(g: &mut Game) -> Seen {
    script(g, |_, _, _, _| false)
}

fn count(seen: &Seen, kind: &str) -> usize {
    seen.lock().unwrap().iter().filter(|e| e.0 == kind).count()
}

fn first(seen: &Seen, kind: &str) -> (Vec<String>, Vec<f64>) {
    let seen = seen.lock().unwrap();
    let e = seen.iter().find(|e| e.0 == kind).unwrap_or_else(|| panic!("no {kind} occurrence"));
    (e.1.clone(), e.2.clone())
}

fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn put(g: &mut Game, pos: BlockPos, name: &str, props: &[(&str, &str)]) {
    assert!(g.set_block(pos, state(name, props)), "{pos:?} changes");
}

fn name_at(g: &Game, pos: BlockPos) -> &'static str {
    blocks::name(g.block_at(pos).expect("loaded")).unwrap_or("?")
}

fn prop_at(g: &Game, pos: BlockPos, key: &str) -> Option<String> {
    blocks::properties(g.block_at(pos)?).find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
}

fn steps(g: &mut Game, n: usize) {
    for _ in 0..n {
        step(g);
    }
}

fn fill(g: &mut Game, pos: BlockPos, slot: u8, item: Option<ItemStack>) {
    assert!(g.chunks.ensure_container(pos));
    assert!(g.set_block_slot(pos, slot, item), "slot {slot}");
}

fn slot(g: &Game, pos: BlockPos, slot: usize) -> Option<ItemStack> {
    g.chunks.container(pos).expect("a container").0[slot].clone()
}

fn stack(name: &str, count: u8) -> ItemStack {
    ItemStack::new(item_id(name), count)
}

/// A flat world with one survival player standing out of the way.
fn world() -> (Game, Client, usize) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = Position { x: 40.5, y: -60.0, z: 40.5 };
    (g, c, i)
}

// ---- bells ----------------------------------------------------------------------------------

#[test]
fn a_bell_ring_names_the_direction_and_a_veto_keeps_it_silent() {
    let (mut g, mut c, i) = world();
    let pos = BlockPos::new(3, -60, 0);
    put(&mut g, pos, "minecraft:bell", &[("attachment", "floor"), ("facing", "north"), ("powered", "false")]);
    c.drain();
    let seen = script(&mut g, |k, _, _, _| k == "bell_ring");
    assert!(!g.ring_bell(pos, Face::East, Some(i)), "vetoed");
    let (strs, nums) = first(&seen, "bell_ring");
    assert_eq!(strs, vec![g.players[i].profile.uuid.to_string()]);
    assert_eq!(nums, vec![0.0, 3.0, -60.0, 0.0, 5.0], "dimension, block and the face (east)");
    assert!(!c.drain().iter().any(|u| matches!(u, ViewUpdate::BlockEvent { kind: 1, .. })));

    let seen = watching(&mut g);
    assert!(g.ring_bell(pos, Face::East, None));
    assert_eq!(first(&seen, "bell_ring").0, vec![String::new()], "no player rang it");
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::BlockEvent { kind: 1, data: 5, .. })));
}

// ---- furnaces, campfires and brewing stands ----------------------------------------------------

#[test]
fn a_furnace_start_smelt_event_changes_the_total_cooking_time() {
    let (mut g, _c, _i) = world();
    let pos = BlockPos::new(10, -60, 10);
    put(&mut g, pos, "minecraft:furnace", &[("facing", "north"), ("lit", "false")]);
    let seen = script(&mut g, |k, _, nums, _| {
        if k == "furnace_start_smelt" {
            nums[4] = 100.0;
        }
        false
    });
    fill(&mut g, pos, 0, Some(stack("minecraft:raw_iron", 1)));
    let (strs, nums) = first(&seen, "furnace_start_smelt");
    assert_eq!(strs, vec!["minecraft:iron_ingot_from_smelting_raw_iron".to_owned()]);
    assert_eq!(nums, vec![0.0, 10.0, -60.0, 10.0, 200.0]);
    assert_eq!(g.furnace(pos).unwrap().cook_total, 100);
}

#[test]
fn a_campfire_start_changes_the_cooking_time_and_a_cook_event_replaces_or_stops_the_result() {
    let (mut g, c, i) = world();
    g.players[i].position = Position { x: 3.5, y: -60.0, z: 2.5 };
    let pos = BlockPos::new(3, -60, 0);
    put(&mut g, pos, "minecraft:campfire", &[("facing", "north"), ("lit", "true"), ("signal_fire", "false"), ("waterlogged", "false")]);
    let seen = script(&mut g, |k, _, nums, _| {
        if k == "campfire_start" {
            nums[4] = 3.0;
        }
        false
    });
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:beef", 1));
    c.send(ClientAction::UseItemOn { hand: Hand::Main, pos, face: Face::Up, cursor: [0.5, 0.5, 0.5] });
    step(&mut g);
    let (strs, nums) = first(&seen, "campfire_start");
    assert_eq!(strs, vec!["minecraft:cooked_beef_from_campfire_cooking".to_owned()]);
    assert_eq!(nums[4], 600.0, "the recipe's time goes in");
    let campfire = |g: &Game| match g.chunks.entity(pos) {
        Some(composter_world::BlockEntity::Campfire(c)) => c.clone(),
        other => panic!("no campfire: {other:?}"),
    };
    assert_eq!(campfire(&g).total[0], 3);

    // A veto keeps the food on the fire; the tick is retried.
    let seen = script(&mut g, |k, _, _, _| k == "block_cook");
    steps(&mut g, 6);
    assert!(count(&seen, "block_cook") >= 2, "retried every tick");
    assert!(campfire(&g).items[0].is_some());
    assert!(g.items.is_empty());

    // Another result replaces the cooked food.
    let coal = stack("minecraft:coal", 2);
    let seen = script(&mut g, move |k, _, _, stacks| {
        if k == "block_cook" {
            stacks[1] = Some(coal.clone());
        }
        false
    });
    step(&mut g);
    assert_eq!(count(&seen, "block_cook"), 1);
    assert!(campfire(&g).items[0].is_none());
    assert_eq!(g.items.values().next().unwrap().stack, stack("minecraft:coal", 2));
}

#[test]
fn brewing_fuel_and_start_events_change_the_power_and_the_time() {
    let (mut g, _c, _i) = world();
    let pos = BlockPos::new(10, -60, 10);
    let water = crate::potion::potion_stack("minecraft:potion", "minecraft:water", 1).unwrap();
    put(&mut g, pos, "minecraft:brewing_stand", &[]);
    let seen = script(&mut g, |k, _, nums, _| {
        match k {
            "brewing_fuel" => {
                nums[4] = 5.0;
                nums[5] = 0.0;
            }
            "brewing_start" => nums[4] = 100.0,
            _ => {}
        }
        false
    });
    fill(&mut g, pos, 0, Some(water));
    fill(&mut g, pos, 3, some_stack("minecraft:nether_wart", 1));
    fill(&mut g, pos, 4, some_stack("minecraft:blaze_powder", 1));
    steps(&mut g, 2);
    assert_eq!(first(&seen, "brewing_fuel").1, vec![0.0, 10.0, -60.0, 10.0, 20.0, 1.0]);
    assert_eq!(first(&seen, "brewing_start").1[4], 400.0);
    let stand = g.brewing_stand(pos).unwrap();
    assert_eq!(stand.fuel, 4, "the power a plugin set, minus the brew that started");
    assert_eq!(stand.total_brew_time, 100);
    assert_eq!(slot(&g, pos, 4), some_stack("minecraft:blaze_powder", 1), "the powder was not consumed");

    // A vetoed refuel ends the tick: nothing starts.
    let (mut g, _c, _i) = world();
    put(&mut g, pos, "minecraft:brewing_stand", &[]);
    let seen = script(&mut g, |k, _, _, _| k == "brewing_fuel");
    let water = crate::potion::potion_stack("minecraft:potion", "minecraft:water", 1).unwrap();
    fill(&mut g, pos, 0, Some(water));
    fill(&mut g, pos, 3, some_stack("minecraft:nether_wart", 1));
    fill(&mut g, pos, 4, some_stack("minecraft:blaze_powder", 1));
    steps(&mut g, 3);
    assert!(count(&seen, "brewing_fuel") >= 1);
    assert_eq!(count(&seen, "brewing_start"), 0);
    assert_eq!(g.brewing_stand(pos).unwrap().brew_time, 0);
}

#[test]
fn a_crafter_craft_event_replaces_the_result_or_stops_the_craft() {
    let (mut g, _c, _i) = world();
    let pos = BlockPos::new(3, -60, 5);
    put(&mut g, pos, "minecraft:crafter", &[("orientation", "east_up")]);
    assert!(g.chunks.ensure_container(pos));
    for s in [0, 1, 3, 4] {
        fill(&mut g, pos, s, some_stack("minecraft:oak_planks", 2));
    }
    let diamond = stack("minecraft:diamond", 3);
    let seen = script(&mut g, move |k, _, _, stacks| {
        if k == "crafter_craft" {
            stacks[0] = Some(diamond.clone());
        }
        false
    });
    g.set_block(BlockPos::new(3, -60, 6), state("minecraft:redstone_block", &[]));
    steps(&mut g, 6);
    let (strs, nums) = first(&seen, "crafter_craft");
    assert_eq!(strs, vec!["minecraft:crafting_table".to_owned()]);
    assert_eq!(nums, vec![0.0, 3.0, -60.0, 5.0]);
    assert_eq!(g.items.values().next().unwrap().stack, stack("minecraft:diamond", 3));

    let (mut g, _c, _i) = world();
    put(&mut g, pos, "minecraft:crafter", &[("orientation", "east_up")]);
    assert!(g.chunks.ensure_container(pos));
    for s in [0, 1, 3, 4] {
        fill(&mut g, pos, s, some_stack("minecraft:oak_planks", 2));
    }
    let seen = script(&mut g, |k, _, _, _| k == "crafter_craft");
    g.set_block(BlockPos::new(3, -60, 6), state("minecraft:redstone_block", &[]));
    steps(&mut g, 6);
    assert_eq!(count(&seen, "crafter_craft"), 1);
    assert!(g.items.is_empty());
    assert_eq!(slot(&g, pos, 0), some_stack("minecraft:oak_planks", 2), "nothing used");
}

// ---- TNT, cauldrons, sponges --------------------------------------------------------------------

#[test]
fn priming_tnt_names_its_cause_and_a_veto_leaves_the_block() {
    let (mut g, _c, i) = world();
    let pos = BlockPos::new(10, -60, 10);
    put(&mut g, pos, "minecraft:tnt", &[("unstable", "false")]);
    let seen = script(&mut g, |k, _, _, _| k == "tnt_prime");
    assert_eq!(name_at(&g, pos), "minecraft:tnt");
    assert!(g.rule(composter_world::gamerules::Rule::TntExplodes));
    assert!(!g.ignite_tnt_block(pos, Prime::Player(i)));
    let (strs, nums) = first(&seen, "tnt_prime");
    assert_eq!(strs, vec!["PLAYER".to_owned(), g.players[i].profile.uuid.to_string()]);
    assert_eq!(nums[..4], [0.0, 10.0, -60.0, 10.0]);
    assert_eq!(name_at(&g, pos), "minecraft:tnt");
    assert!(g.tnts.is_empty());

    let seen = watching(&mut g);
    // A redstone block next to it primes it.
    g.apply_block_changes(&[(BlockPos::new(11, -60, 10), state("minecraft:redstone_block", &[]))], ContainerFate::Drop);
    steps(&mut g, 2);
    assert_eq!(first(&seen, "tnt_prime").0[0], "REDSTONE");
    assert_eq!(name_at(&g, pos), "minecraft:air");
    assert_eq!(g.tnts.len(), 1);

    let seen = watching(&mut g);
    let pos = BlockPos::new(20, -60, 20);
    put(&mut g, pos, "minecraft:tnt", &[("unstable", "false")]);
    assert!(g.ignite_tnt_block(pos, Prime::Dispenser(BlockPos::new(20, -60, 21))));
    let (strs, nums) = first(&seen, "tnt_prime");
    assert_eq!(strs[0], "DISPENSER");
    assert_eq!(nums[4..], [20.0, -60.0, 21.0, 1.0], "the dispenser is the priming block");
}

#[test]
fn a_cauldron_level_change_names_the_reason_and_honours_a_veto_or_a_new_level() {
    let (mut g, c, i) = world();
    g.players[i].position = Position { x: 3.5, y: -60.0, z: 2.5 };
    let pos = BlockPos::new(3, -60, 0);
    put(&mut g, pos, "minecraft:cauldron", &[]);
    let bottle = crate::potion::potion_stack("minecraft:potion", "minecraft:water", 1).unwrap();
    let click = |g: &mut Game| {
        c.send(ClientAction::UseItemOn { hand: Hand::Main, pos, face: Face::Up, cursor: [0.5, 0.5, 0.5] });
        step(g);
    };
    give(&mut g, &c, Slot::Inventory(0), Some(bottle.clone()));
    let seen = script(&mut g, |k, _, _, _| k == "cauldron_level");
    click(&mut g);
    let (strs, nums) = first(&seen, "cauldron_level");
    assert_eq!(strs, vec!["BOTTLE_EMPTY".to_owned(), g.players[i].profile.uuid.to_string()]);
    assert_eq!(nums[4] as u32, g.block_at(pos).unwrap().0, "the old state");
    assert_eq!(name_at(&g, pos), "minecraft:cauldron", "vetoed");
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), Some(bottle.clone()), "the bottle stays full");

    // The plugin makes it a full cauldron.
    let full = state("minecraft:water_cauldron", &[("level", "3")]);
    let seen = script(&mut g, move |k, _, nums, _| {
        if k == "cauldron_level" {
            nums[5] = f64::from(full.0);
        }
        false
    });
    click(&mut g);
    assert_eq!(count(&seen, "cauldron_level"), 1);
    assert_eq!(prop_at(&g, pos, "level").as_deref(), Some("3"));
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)).map(|s| s.item), Some(item_id("minecraft:glass_bottle")));

    // A bucket fills the bottle's cauldron level: BUCKET_FILL takes the water.
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:bucket", 1));
    let seen = watching(&mut g);
    click(&mut g);
    assert_eq!(first(&seen, "cauldron_level").0[0], "BUCKET_FILL");
    assert_eq!(name_at(&g, pos), "minecraft:cauldron");
}

#[test]
fn a_sponge_absorb_event_lists_the_water_and_may_keep_it_or_veto_the_absorption() {
    let (mut g, _c, _i) = world();
    let water = state("minecraft:water", &[("level", "0")]);
    let sponge = state("minecraft:sponge", &[]);
    for x in 10..13 {
        g.apply_block_changes(&[(BlockPos::new(x, -60, 10), water)], ContainerFate::Drop);
    }
    let seen = script(&mut g, |k, _, _, _| k == "sponge_absorb");
    g.apply_block_changes(&[(BlockPos::new(13, -60, 10), sponge)], ContainerFate::Drop);
    let (_, nums) = first(&seen, "sponge_absorb");
    assert_eq!(nums[..5], [0.0, 13.0, -60.0, 10.0, 3.0], "three water cells found");
    assert_eq!(name_at(&g, BlockPos::new(12, -60, 10)), "minecraft:water", "vetoed: nothing absorbed");
    assert_eq!(name_at(&g, BlockPos::new(13, -60, 10)), "minecraft:sponge", "and the sponge stays dry");

    // A plugin keeps only the first cell it was told about.
    let seen = script(&mut g, |k, _, nums, _| {
        if k == "sponge_absorb" {
            nums[4] = 1.0;
        }
        false
    });
    g.apply_block_changes(&[(BlockPos::new(13, -60, 10), BlockState::AIR)], ContainerFate::Drop);
    g.apply_block_changes(&[(BlockPos::new(13, -60, 10), sponge)], ContainerFate::Drop);
    let (_, nums) = first(&seen, "sponge_absorb");
    let kept = BlockPos::new(nums[5] as i32, nums[6] as i32, nums[7] as i32);
    assert_eq!(name_at(&g, kept), "minecraft:air", "the kept cell was absorbed");
    let water_left = (10..13).filter(|x| name_at(&g, BlockPos::new(*x, -60, 10)) == "minecraft:water").count();
    assert_eq!(water_left, 2);
    assert_eq!(name_at(&g, BlockPos::new(13, -60, 10)), "minecraft:wet_sponge");
}

// ---- hot events --------------------------------------------------------------------------------

#[test]
fn fluid_level_events_are_built_only_while_a_plugin_listens_and_a_veto_stops_the_change() {
    let drain = |g: &mut Game| {
        let water = state("minecraft:water", &[("level", "0")]);
        let source = BlockPos::new(10, -60, 10);
        g.apply_block_changes(&[(source, water)], ContainerFate::Drop);
        steps(g, 40);
        g.apply_block_changes(&[(source, BlockState::AIR)], ContainerFate::Drop);
        steps(g, 40);
    };
    let (mut g, _c, _i) = world();
    let seen = script_with(&mut g, interest::ALL & !interest::FLUID_LEVEL, |_, _, _, _| false);
    drain(&mut g);
    assert_eq!(count(&seen, "fluid_level"), 0, "not asked for: not built");
    assert_eq!(name_at(&g, BlockPos::new(11, -60, 10)), "minecraft:air", "the water drained as always");

    let (mut g, _c, _i) = world();
    let seen = watching(&mut g);
    drain(&mut g);
    assert!(count(&seen, "fluid_level") >= 1);
    let (_, nums) = first(&seen, "fluid_level");
    assert_eq!((nums[0], nums[2]), (0.0, -60.0), "a cell of the pool");

    let (mut g, _c, _i) = world();
    let seen = script(&mut g, |k, _, _, _| k == "fluid_level");
    drain(&mut g);
    assert!(count(&seen, "fluid_level") >= 1);
    assert_eq!(name_at(&g, BlockPos::new(11, -60, 10)), "minecraft:water", "the flowing water could not dry up");
}

#[test]
fn a_hopper_search_names_the_container_and_a_plugin_may_pick_another() {
    let (mut g, _c, _i) = world();
    let hopper = BlockPos::new(10, -60, 10);
    let empty = BlockPos::new(10, -59, 10);
    let other = BlockPos::new(14, -60, 10);
    put(&mut g, hopper, "minecraft:hopper", &[("facing", "down"), ("enabled", "true")]);
    put(&mut g, empty, "minecraft:chest", &[("facing", "north"), ("type", "single"), ("waterlogged", "false")]);
    put(&mut g, other, "minecraft:chest", &[("facing", "north"), ("type", "single"), ("waterlogged", "false")]);
    fill(&mut g, other, 0, some_stack("minecraft:cobblestone", 5));
    let seen = script_with(&mut g, interest::HOPPER_SEARCH, move |k, _, nums, _| {
        if k == "hopper_search" && nums[7] == 0.0 {
            nums[8] = 1.0;
            nums[9] = f64::from(other.x);
            nums[10] = f64::from(other.y);
            nums[11] = f64::from(other.z);
        }
        false
    });
    steps(&mut g, 20);
    let (_, nums) = first(&seen, "hopper_search");
    assert_eq!(nums[..8], [0.0, 10.0, -60.0, 10.0, 10.0, -59.0, 10.0, 0.0], "the source search above the hopper");
    let taken = slot(&g, hopper, 0).expect("the hopper took something").count;
    assert!(taken >= 1, "taken from the container the plugin chose");
    assert_eq!(slot(&g, other, 0).map_or(0, |s| s.count) + taken, 5);

    // Not asked for: no event.
    let (mut g, _c, _i) = world();
    put(&mut g, hopper, "minecraft:hopper", &[("facing", "down"), ("enabled", "true")]);
    let seen = script_with(&mut g, 0, |_, _, _, _| false);
    steps(&mut g, 20);
    assert_eq!(count(&seen, "hopper_search"), 0);
}

// ---- mobs, sculk, placement and dispensers ----------------------------------------------------

#[test]
fn a_snow_golem_trail_is_an_entity_block_form_a_plugin_can_veto() {
    let (mut g, _c, _i) = world();
    let golem = g
        .spawn_mob(composter_data::entities::id("minecraft:snow_golem").unwrap(), Position { x: 20.5, y: -60.0, z: 20.5 })
        .unwrap();
    let seen = script(&mut g, |k, _, _, _| k == "entity_block_form");
    steps(&mut g, 5);
    assert!(count(&seen, "entity_block_form") >= 1);
    let (strs, nums) = first(&seen, "entity_block_form");
    assert_eq!(strs, vec![String::new()]);
    assert_eq!(nums[5] as i32, golem, "the golem's id");
    assert_eq!(nums[4] as u32, state("minecraft:snow", &[("layers", "1")]).0);
    for x in 18..24 {
        for z in 18..24 {
            assert_ne!(name_at(&g, BlockPos::new(x, -60, z)), "minecraft:snow", "vetoed");
        }
    }
}

#[test]
fn a_sculk_bloom_event_changes_the_charge_or_stops_the_spreading() {
    let (mut g, _c, _i) = world();
    let catalyst = BlockPos::new(8, -61, 8);
    g.set_block(catalyst, state("minecraft:sculk_catalyst", &[]));
    let seen = script(&mut g, |k, _, _, _| k == "sculk_bloom");
    let zombie = g
        .spawn_mob(composter_data::entities::id("minecraft:zombie").unwrap(), Position { x: 10.5, y: -60.0, z: 8.5 })
        .unwrap();
    assert!(g.kill_mob(zombie, true));
    let (_, nums) = first(&seen, "sculk_bloom");
    assert_eq!(nums[..4], [0.0, 8.0, -61.0, 8.0]);
    assert!(nums[4] > 0.0, "the charge a zombie pays");
    assert_eq!(prop_at(&g, catalyst, "bloom").as_deref(), Some("true"), "the catalyst still blooms");
    steps(&mut g, 120);
    let sculk = (0..24)
        .flat_map(|x| (0..24).map(move |z| (x, z)))
        .filter(|(x, z)| name_at(&g, BlockPos::new(*x, -61, *z)).contains("sculk") && (*x, *z) != (8, 8))
        .count();
    assert_eq!(sculk, 0, "vetoed: no sculk spread");
}

#[test]
fn placing_asks_whether_the_block_can_be_built_and_a_door_is_a_multi_placement() {
    let ground = BlockPos::new(10, -61, 10);
    let placed: Arc<Mutex<Vec<(usize, BlockState)>>> = Arc::default();
    let sink = placed.clone();
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = Position { x: 10.5, y: -60.0, z: 12.5 };
    let click = |g: &mut Game, face: Face, pos: BlockPos| {
        c.send(ClientAction::UseItemOn { hand: Hand::Main, pos, face, cursor: [0.5, 1.0, 0.5] });
        step(g);
    };
    // A plugin watching BlockPlace sees the other blocks of a placement.
    struct Both(Arc<Mutex<Vec<(usize, BlockState)>>>, Script);
    impl Extension for Both {
        fn on_event(&mut self, api: &mut dyn CoreApi, event: &mut Event) {
            if let Event::BlockPlace { others, state, .. } = event {
                self.0.lock().unwrap().push((others.len(), *state));
            }
            self.1.on_event(api, event);
        }
    }
    let seen: Seen = Arc::default();
    let inner = Script {
        seen: seen.clone(),
        mask: interest::ALL,
        decide: Box::new(|k, _, nums, _| {
            // The plugin calls the doorway unbuildable for stone only.
            k == "block_can_build" && nums[4] as u32 == BlockState::AIR.0 + 1 && false
        }),
    };
    g.set_extension(Some(Box::new(Both(sink, inner))));
    g.start_extension();

    g.players[i].put_slot(Slot::Inventory(0), some_stack("minecraft:oak_door", 4));
    click(&mut g, Face::Up, ground);
    assert_eq!(placed.lock().unwrap().iter().map(|p| p.0).collect::<Vec<_>>(), vec![1], "the top half is another block of it");
    assert!(name_at(&g, BlockPos::new(10, -60, 10)).ends_with("door"));
    let (strs, nums) = first(&seen, "block_can_build");
    assert_eq!(strs, vec![g.players[i].profile.uuid.to_string()]);
    assert_eq!(nums[..4], [0.0, 10.0, -60.0, 10.0]);
    assert_eq!(nums[5], 1.0, "buildable");

    // An entity in the way makes it unbuildable, and a plugin can overrule that.
    g.players[i].position = Position { x: 12.5, y: -60.0, z: 12.5 };
    let target = BlockPos::new(12, -61, 12);
    g.players[i].put_slot(Slot::Inventory(0), some_stack("minecraft:stone", 4));
    g.players[i].position = Position { x: 12.5, y: -60.0, z: 12.5 };
    let seen = script(&mut g, |k, _, nums, _| {
        if k == "block_can_build" {
            assert_eq!(nums[5], 0.0, "the placer stands in the cell");
        }
        false
    });
    click(&mut g, Face::Up, target);
    assert_eq!(count(&seen, "block_can_build"), 1);
    assert_eq!(name_at(&g, BlockPos::new(12, -60, 12)), "minecraft:air");

    let seen = script(&mut g, |k, _, nums, _| {
        if k == "block_can_build" {
            nums[5] = 1.0;
        }
        false
    });
    click(&mut g, Face::Up, target);
    assert_eq!(count(&seen, "block_can_build"), 1);
    assert_eq!(name_at(&g, BlockPos::new(12, -60, 12)), "minecraft:stone", "built over the player");

    // Unbuildable by decree.
    g.players[i].position = Position { x: 14.5, y: -60.0, z: 16.5 };
    g.players[i].put_slot(Slot::Inventory(0), some_stack("minecraft:stone", 4));
    let seen = script(&mut g, |k, _, nums, _| {
        if k == "block_can_build" {
            nums[5] = 0.0;
        }
        false
    });
    click(&mut g, Face::Up, BlockPos::new(14, -61, 14));
    assert_eq!(count(&seen, "block_can_build"), 1);
    assert_eq!(name_at(&g, BlockPos::new(14, -60, 14)), "minecraft:air");
}

#[test]
fn a_dispenser_asks_before_it_dresses_a_player_in_armor() {
    let (mut g, _c, i) = world();
    let dispenser = BlockPos::new(10, -60, 10);
    put(&mut g, dispenser, "minecraft:dispenser", &[("facing", "east"), ("triggered", "false")]);
    fill(&mut g, dispenser, 0, some_stack("minecraft:iron_helmet", 1));
    g.players[i].position = Position { x: 11.5, y: -60.0, z: 10.5 };
    let seen = script(&mut g, |k, _, _, _| k == "dispense_armor");
    g.set_block(BlockPos::new(10, -60, 9), state("minecraft:redstone_block", &[]));
    steps(&mut g, 8);
    let (strs, nums) = first(&seen, "dispense_armor");
    assert_eq!(strs, vec![g.players[i].profile.uuid.to_string()]);
    assert_eq!(nums, vec![0.0, 10.0, -60.0, 10.0, 5.0]);
    assert!(g.players[i].inventory[usize::from(crate::session::HEAD_SLOT)].is_none(), "not worn: vetoed");
    let helmet = item_id("minecraft:iron_helmet");
    let picked_up = g.players[i].inventory.iter().flatten().any(|s| s.item == helmet);
    assert!(picked_up || g.items.values().any(|e| e.stack.item == helmet), "thrown out like any item");

    let (mut g, _c, i) = world();
    put(&mut g, dispenser, "minecraft:dispenser", &[("facing", "east"), ("triggered", "false")]);
    fill(&mut g, dispenser, 0, some_stack("minecraft:iron_helmet", 1));
    g.players[i].position = Position { x: 11.5, y: -60.0, z: 10.5 };
    let seen = watching(&mut g);
    g.set_block(BlockPos::new(10, -60, 9), state("minecraft:redstone_block", &[]));
    steps(&mut g, 8);
    assert_eq!(count(&seen, "dispense_armor"), 1);
    assert!(g.players[i].inventory[usize::from(crate::session::HEAD_SLOT)].is_some(), "worn");
}

// SnowTrailProbe.java drives the actual 26.3 SnowGolem.aiStep once per
// row. Order of the four recorded cells is NW, NE, SW, SE.
#[test]
fn snow_trail_matches_the_official_no_ai_corner_and_support_matrix() {
    let stone = state("minecraft:stone", &[]);
    let air = BlockState::AIR;
    let snow = |n| state("minecraft:snow", &[("layers", n)]);
    for (label, support, current, grief, grounded, offset, expected) in [
        ("stone", stone, air, true, true, 0.5, "0001"),
        ("disabled", stone, air, false, true, 0.5, "0000"),
        ("airborne", stone, air, true, false, 0.5, "0001"),
        ("no_floor", air, air, true, false, 0.5, "0000"),
        ("ice", state("minecraft:ice", &[]), air, true, false, 0.5, "0000"),
        ("packed_ice", state("minecraft:packed_ice", &[]), air, true, false, 0.5, "0000"),
        ("blue_ice", state("minecraft:blue_ice", &[]), air, true, false, 0.5, "0001"),
        ("honey_block", state("minecraft:honey_block", &[]), air, true, false, 0.5, "0001"),
        ("soul_sand", state("minecraft:soul_sand", &[]), air, true, false, 0.5, "0001"),
        ("top_slab", state("minecraft:stone_slab", &[("type", "top")]), air, true, false, 0.5, "0001"),
        ("bottom_slab", state("minecraft:stone_slab", &[]), air, true, false, 0.5, "0000"),
        ("snow8", snow("8"), air, true, false, 0.5, "0001"),
        ("snow7", snow("7"), air, true, false, 0.5, "0000"),
        ("occupied", stone, snow("3"), true, false, 0.5, "3333"),
        ("four_cells", stone, air, true, false, 0.0, "1111"),
    ] {
        let (mut g, _c, _) = world();
        g.console_command(&format!("gamerule minecraft:mob_griefing {grief}"));
        let cells = [(7,7), (8,7), (7,8), (8,8)];
        for (x, z) in cells {
            g.set_block(BlockPos::new(x, -61, z), support);
            g.set_block(BlockPos::new(x, -60, z), current);
        }
        let pos = Position {
            x: 8.0 + offset,
            y: if grounded { -60.0 } else { -59.75 },
            z: 8.0 + offset,
        };
        let id = g.spawn_mob(composter_data::entities::id("minecraft:snow_golem").unwrap(), pos).unwrap();
        let m = g.mobs.get_mut(&id).unwrap();
        m.common.extra.insert("NoAI", composter_nbt::Tag::Byte(1));
        m.on_ground = grounded;
        let uuid = m.uuid.to_string();
        let seen = watching(&mut g);
        step(&mut g);
        let mut layers = String::new();
        for (x,z) in cells {
            let at = BlockPos::new(x, -60, z);
            let n = match name_at(&g, at) {
                "minecraft:snow" => prop_at(&g, at, "layers").unwrap(),
                "minecraft:air" => "0".into(),
                other => panic!("{label}: unexpected {other}"),
            };
            layers.push_str(&n);
        }
        assert_eq!(layers, expected, "{label}");
        let placements = expected.matches('1').count();
        assert_eq!(count(&seen, "entity_block_form"), placements, "{label}");
        let seen = seen.lock().unwrap();
        let block_places = seen.iter().filter(|(kind, strs, _)|
            kind == "game_event" && strs[0] == "block_place" && strs[1] == uuid
        ).count();
        assert_eq!(block_places, placements, "block_place: {label}");
    }
}

#[test]
fn snow_trail_honours_rule_changes_and_a_single_veto_per_cell_each_tick() {
    let (mut g, _c, _) = world();
    let pos = Position { x: 8.5, y: -60.0, z: 8.5 };
    let id = g.spawn_mob(composter_data::entities::id("minecraft:snow_golem").unwrap(), pos).unwrap();
    g.mobs.get_mut(&id).unwrap().common.extra.insert("NoAI", composter_nbt::Tag::Byte(1));
    g.console_command("gamerule minecraft:mob_griefing false");
    let seen = script(&mut g, |k, _, _, _| k == "entity_block_form");
    step(&mut g);
    assert_eq!(count(&seen, "entity_block_form"), 0);
    g.console_command("gamerule minecraft:mob_griefing true");
    step(&mut g);
    assert_eq!(count(&seen, "entity_block_form"), 1);
    assert_eq!(name_at(&g, BlockPos::new(8, -60, 8)), "minecraft:air");
    assert!(!seen.lock().unwrap().iter().any(|(kind, strs, _)|
        kind == "game_event" && strs[0] == "block_place"
    ));
    let accepted = watching(&mut g);
    steps(&mut g, 2);
    assert_eq!(count(&accepted, "entity_block_form"), 1);
    assert_eq!(name_at(&g, BlockPos::new(8, -60, 8)), "minecraft:snow");
}

#[test]
fn snow_trail_from_a_summoned_golem_reaches_a_real_sculk_sensor_only_when_enabled() {
    let (mut g, _c, _) = world();
    let snow = BlockPos::new(8, -60, 8);
    let sensor = BlockPos::new(8, -60, 14);
    g.console_command("gamerule minecraft:mob_griefing false");
    g.console_command("summon minecraft:snow_golem 8.5 -59.75 8.5 {NoAI:1b}");
    step(&mut g);
    assert!(g.mobs.values().any(|m| m.name() == "minecraft:snow_golem" && m.no_ai()));
    g.set_block(sensor, state("minecraft:sculk_sensor", &[]));
    steps(&mut g, 9);
    assert_eq!(name_at(&g, snow), "minecraft:air");
    assert_eq!(prop_at(&g, sensor, "sculk_sensor_phase").as_deref(), Some("inactive"));
    g.console_command("gamerule minecraft:mob_griefing true");
    step(&mut g);
    assert_eq!(name_at(&g, snow), "minecraft:snow");
    steps(&mut g, 7);
    assert_eq!(prop_at(&g, sensor, "sculk_sensor_phase").as_deref(), Some("active"));
    assert_eq!(g.sculk_analog_output(sensor), Some(13), "BLOCK_PLACE frequency");
}

#[test]
fn snow_trail_game_rule_does_not_disable_melting_in_the_nether() {
    use composter_world::{Dimension, Rotation};
    for grief in [false, true] {
        let (mut g, _c, i) = world();
        g.console_command(&format!("gamerule minecraft:mob_griefing {grief}"));
        let here = Position { x: 8.5, y: 32.0, z: 8.5 };
        g.change_dimension(i, Dimension::Nether, here, Rotation::default(), true);
        settle(&mut g);
        g.enter(Dimension::Nether);
        let id = g.spawn_mob(composter_data::entities::id("minecraft:snow_golem").unwrap(),
            Position { y: 32.25, ..here }).unwrap();
        let mob = g.mobs.get_mut(&id).unwrap();
        mob.common.extra.insert("NoAI", composter_nbt::Tag::Byte(1));
        let before = mob.health;
        g.enter(Dimension::Overworld);
        step(&mut g);
        g.enter(Dimension::Nether);
        let snow = name_at(&g, BlockPos::new(8, 32, 8)) == "minecraft:snow";
        assert_eq!((before - g.mobs[&id].health, snow), (1.0, grief));
    }
}

#[test]
fn rabbit_raids_in_the_ai_tick_and_food_timer_survives_save_and_reload() {
    let (mut g, _c, _) = world();
    let pos = BlockPos::new(8, -60, 8);
    put(&mut g, BlockPos::new(8, -61, 8), "minecraft:farmland", &[("moisture", "7")]);
    put(&mut g, pos, "minecraft:carrots", &[("age", "7")]);
    g.console_command("gamerule minecraft:mob_griefing false");
    g.console_command("summon minecraft:rabbit 8.5 -60 8.5");
    let id = *g.mobs.keys().find(|id| g.mobs[id].name() == "minecraft:rabbit").unwrap();
    step(&mut g);
    assert_eq!(prop_at(&g, pos, "age").as_deref(), Some("7"));
    g.console_command("gamerule minecraft:mob_griefing true");
    let seen = watching(&mut g);
    steps(&mut g, 2); // full goal selector passes occur every other tick
    assert_eq!(prop_at(&g, pos, "age").as_deref(), Some("6"));
    let m = &g.mobs[&id];
    let uuid = m.uuid.to_string();
    assert_eq!(seen.lock().unwrap().iter().filter(|(kind, strs, _)|
        kind == "game_event" && strs[0] == "block_change" && strs[1] == uuid
    ).count(), 1);
    let saved = m.to_record(g.ticks).unwrap();
    let ticks = saved.common.extra.get_i32("MoreCarrotTicks").unwrap();
    assert!((38..=40).contains(&ticks));
    g.mobs.remove(&id);
    let restored = g.restore_mob(saved).unwrap();
    assert_eq!(g.mobs[&restored].common.extra.get_i32("MoreCarrotTicks"), Some(ticks));
    put(&mut g, pos, "minecraft:carrots", &[("age", "7")]);
    step(&mut g);
    assert_eq!(prop_at(&g, pos, "age").as_deref(), Some("7"));
}

#[test]
fn rabbit_garden_goal_matches_26_3_single_step_samples() {
    // RabbitRaidProbe.java. Hunger is observed before customServerAiStep's random decrement.
    for (name, age, food, grief, dx, dy, floor, baby, can, bites) in [
        ("adult", 7, 0, true, 0., 0., true, false, true, true),
        ("baby", 7, 0, true, 0., 0., true, true, true, true),
        ("disabled", 7, 0, false, 0., 0., true, false, false, false),
        ("immature", 6, 0, true, 0., 0., true, false, false, false),
        ("fed", 7, 4, true, 0., 0., true, false, false, false),
        ("bare", 7, 0, true, 0., 0., false, false, false, false),
        ("near", 7, 0, true, 0.86, 0., true, false, true, true),
        ("far", 7, 0, true, 0.87, 0., true, false, true, false),
        ("above", 7, 0, true, 0., 1., true, false, true, true),
        ("below", 7, 0, true, 0., -1., true, false, true, false),
        ("vertical2", 7, 0, true, 0., 2., true, false, false, false),
        ("range15", 7, 0, true, 15., 0., true, false, true, false),
        ("range16", 7, 0, true, 16., 0., true, false, false, false),
    ] {
        let (mut g, _c, _) = world();
        let pos = BlockPos::new(8, -60, 8);
        let base = if floor { "minecraft:farmland" } else { "minecraft:stone" };
        put(&mut g, BlockPos::new(8, -61, 8), base, &[]);
        g.put_block(pos, state("minecraft:carrots", &[("age", &age.to_string())])).unwrap();
        g.console_command(&format!("gamerule minecraft:mob_griefing {grief}"));
        let at = Position { x: 8.5 + dx, y: -60. + dy, z: 8.5 };
        let id = g.spawn_mob(composter_data::entities::id("minecraft:rabbit").unwrap(), at).unwrap();
        let m = g.mobs.get_mut(&id).unwrap();
        m.common.extra.insert("MoreCarrotTicks", food);
        if baby {
            m.baby_ticks = 200;
        }
        let selected = g.rabbit_raid(id);
        let crop = prop_at(&g, pos, "age").unwrap();
        let hunger = g.mobs[&id].rabbit_food();
        let delay = g.mobs[&id].rabbit_search_delay();
        let next = if (100..=200).contains(&delay) { "search".to_owned() } else { delay.to_string() };
        eprintln!("raid\t{name}\t{selected}\t{crop}\t{hunger}\t{next}");
        assert_eq!(selected, can, "{name}");
        assert_eq!(crop, (age - i32::from(bites)).to_string(), "{name}");
        assert_eq!(hunger, if bites { 40 } else { food }, "{name}");
        assert_eq!(next, if bites { "10" } else if grief { "search" } else { "0" }, "{name}");
    }
}

#[test]
fn rabbit_food_mutations_are_typed_species_specific_and_respect_no_ai() {
    let (mut g, _c, _) = world();
    g.console_command("summon minecraft:cow 8 -60 8 {MoreCarrotTicks:32}");
    g.console_command("summon minecraft:rabbit 8 -60 8 {MoreCarrotTicks:32b}");
    assert!(g.mobs.is_empty());
    g.console_command("summon minecraft:rabbit 8 -60 8 {MoreCarrotTicks:32,NoAI:1b}");
    let id = *g.mobs.keys().next().unwrap();
    steps(&mut g, 5);
    assert_eq!(g.mobs[&id].rabbit_food(), 32);
    g.console_command("data merge entity @e[type=rabbit,limit=1] {MoreCarrotTicks:7}");
    assert_eq!(g.mobs[&id].rabbit_food(), 7);
    g.console_command("data remove entity @e[type=rabbit,limit=1] MoreCarrotTicks");
    assert_eq!(g.mobs[&id].rabbit_food(), 0);
}

#[test]
fn rabbit_bite_veto_prevents_both_crop_change_and_eating() {
    struct Veto;
    impl Extension for Veto {
        fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
            if let Event::EntityChangeBlock { cancelled, .. } = event {
                *cancelled = true;
            }
        }
    }
    let (mut g, _c, _) = world();
    let pos = BlockPos::new(8, -60, 8);
    put(&mut g, BlockPos::new(8, -61, 8), "minecraft:farmland", &[]);
    put(&mut g, pos, "minecraft:carrots", &[("age", "7")]);
    let at = Position { x: 8.5, y: -60.0, z: 8.5 };
    let id = g.spawn_mob(composter_data::entities::id("minecraft:rabbit").unwrap(), at).unwrap();
    g.set_extension(Some(Box::new(Veto)));
    g.start_extension();
    assert!(g.rabbit_raid(id));
    assert_eq!(prop_at(&g, pos, "age").as_deref(), Some("7"));
    assert_eq!(g.mobs[&id].rabbit_food(), 0);
}

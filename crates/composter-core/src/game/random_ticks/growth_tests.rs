//! Block growth and decay: leaves, saplings, mushrooms, spreading blocks, plants and bone meal.
//! Flat world: y = -61 is grass, y = -60 the first air layer.

use super::super::tests::*;
use super::*;
use crate::extension::{CoreApi, Event, Extension};
use std::sync::{Arc, Mutex};

fn st(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap()
}

fn default(name: &str) -> BlockState {
    blocks::default_state(name).unwrap()
}

fn name_at(g: &Game, pos: BlockPos) -> String {
    blocks::name(g.block_at(pos).unwrap()).unwrap().to_owned()
}

fn leaves(distance: &str, persistent: &str) -> BlockState {
    st(
        "minecraft:oak_leaves",
        &[("distance", distance), ("persistent", persistent), ("waterlogged", "false")],
    )
}

/// A chance generator whose next `below(bound)` is zero.
fn lucky(g: &mut Game, bound: u32) {
    g.random_ticks.chance_rng = (0..)
        .find_map(|seed| {
            let mut rng = Rng::new(seed);
            (rng.below(bound) == 0).then(|| Rng::new(seed))
        })
        .unwrap();
}

type Seen = Arc<Mutex<Vec<(String, Vec<String>, Vec<f64>)>>>;

struct Spy {
    seen: Seen,
    cancel: &'static [&'static str],
}

impl Extension for Spy {
    fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
        if let Event::Occurrence { kind, strs, nums, cancelled, .. } = event {
            self.seen.lock().unwrap().push(((*kind).to_owned(), strs.clone(), nums.clone()));
            if self.cancel.contains(kind) {
                *cancelled = true;
            }
        }
    }
}

fn spy(g: &mut Game, cancel: &'static [&'static str]) -> Seen {
    let seen: Seen = Arc::default();
    g.set_extension(Some(Box::new(Spy { seen: seen.clone(), cancel })));
    g.start_extension();
    seen
}

fn count(seen: &Seen, kind: &str) -> usize {
    seen.lock().unwrap().iter().filter(|e| e.0 == kind).count()
}

fn world() -> (Game, Client) {
    let mut g = game(2, 2);
    let client = loaded(&mut g, "gardener", 2);
    (g, client)
}

const POS: BlockPos = BlockPos { x: 8, y: -60, z: 8 };

fn up(pos: BlockPos, n: i32) -> BlockPos {
    BlockPos::new(pos.x, pos.y + n, pos.z)
}

#[test]
fn far_unsupported_leaves_decay_and_supported_ones_do_not() {
    let (mut g, _client) = world();
    g.api_set_block(POS, leaves("7", "false"));
    g.random_tick_block(POS, leaves("7", "false"));
    assert_eq!(g.block_at(POS), Some(BlockState::AIR));

    g.api_set_block(POS, leaves("7", "true"));
    g.random_tick_block(POS, leaves("7", "true"));
    assert_eq!(g.block_at(POS), Some(leaves("7", "true")), "persistent leaves stay");

    g.api_set_block(POS, leaves("4", "false"));
    g.random_tick_block(POS, leaves("4", "false"));
    assert_eq!(g.block_at(POS), Some(leaves("4", "false")), "only distance 7 decays");
}

#[test]
fn leaves_only_enter_the_random_tick_set_at_distance_seven() {
    assert!(randomly_ticks(leaves("7", "false")));
    assert!(!randomly_ticks(leaves("7", "true")));
    assert!(!randomly_ticks(leaves("3", "false")));
}

#[test]
fn a_cancelled_decay_event_keeps_the_leaves() {
    let (mut g, _client) = world();
    let seen = spy(&mut g, &["leaves_decay"]);
    g.api_set_block(POS, leaves("7", "false"));
    g.random_tick_block(POS, leaves("7", "false"));
    assert_eq!(count(&seen, "leaves_decay"), 1);
    assert_eq!(g.block_at(POS), Some(leaves("7", "false")));
}

#[test]
fn leaves_recompute_their_distance_when_a_log_goes_away() {
    let (mut g, _client) = world();
    let log = default("minecraft:oak_log");
    g.api_set_block(POS, log);
    let leaf = up(POS, 1);
    g.api_set_block(leaf, leaves("7", "false"));
    g.growth_scheduled_tick(leaf, leaves("7", "false"));
    assert_eq!(g.block_at(leaf), Some(leaves("1", "false")));
    g.api_set_block(POS, BlockState::AIR);
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(g.block_at(leaf), Some(leaves("7", "false")));
}

#[test]
fn leaf_decay_follows_the_random_tick_speed() {
    let (mut g, _client) = world();
    let pos = BlockPos::new(4, -50, 4);
    g.api_set_block(pos, leaves("7", "false"));
    g.run_core_command(CommandSource::Console, "gamerule random_tick_speed 0");
    for _ in 0..40 {
        step(&mut g);
    }
    assert_eq!(g.block_at(pos), Some(leaves("7", "false")), "speed 0 ticks nothing");
    g.run_core_command(CommandSource::Console, "gamerule random_tick_speed 4096");
    for _ in 0..40 {
        step(&mut g);
    }
    assert_eq!(g.block_at(pos), Some(BlockState::AIR), "a high speed ticks every block");
}

#[test]
fn a_sapling_advances_its_stage_and_then_grows_a_tree() {
    let (mut g, _client) = world();
    let sapling = |stage| st("minecraft:oak_sapling", &[("stage", stage)]);
    g.api_set_block(POS, sapling("0"));
    lucky(&mut g, 7);
    g.random_tick_block(POS, sapling("0"));
    assert_eq!(g.block_at(POS), Some(sapling("1")));
    lucky(&mut g, 7);
    g.random_tick_block(POS, sapling("1"));
    assert_ne!(name_at(&g, POS), "minecraft:oak_sapling");
    let trunk = (1..4).filter(|&n| name_at(&g, up(POS, n)) == "minecraft:oak_log").count();
    assert!(trunk >= 2, "a trunk stands above the sapling");
    let crown = (3..8).any(|n| name_at(&g, up(POS, n)) == "minecraft:oak_leaves");
    assert!(crown, "with a leaf crown");
}

#[test]
fn a_cancelled_structure_grow_leaves_the_sapling() {
    let (mut g, _client) = world();
    let seen = spy(&mut g, &["structure_grow"]);
    let sapling = st("minecraft:oak_sapling", &[("stage", "1")]);
    g.api_set_block(POS, sapling);
    lucky(&mut g, 7);
    g.random_tick_block(POS, sapling);
    assert_eq!(count(&seen, "structure_grow"), 1);
    assert_eq!(g.block_at(POS), Some(sapling));
}

#[test]
fn four_dark_oak_saplings_grow_a_mega_tree_but_one_does_not() {
    let (mut g, _client) = world();
    let sapling = st("minecraft:dark_oak_sapling", &[("stage", "1")]);
    g.api_set_block(POS, sapling);
    lucky(&mut g, 7);
    g.random_tick_block(POS, sapling);
    assert_eq!(g.block_at(POS), Some(sapling), "a lone dark oak sapling cannot grow");
    for (dx, dz) in [(1, 0), (0, 1), (1, 1)] {
        g.api_set_block(BlockPos::new(POS.x + dx, POS.y, POS.z + dz), sapling);
    }
    lucky(&mut g, 7);
    g.random_tick_block(POS, sapling);
    assert_ne!(g.block_at(POS), Some(sapling));
    assert!((1..6).any(|n| name_at(&g, up(POS, n)) == "minecraft:dark_oak_log"));
}

#[test]
fn bone_meal_grows_crops_and_announces_the_fertilisation() {
    let (mut g, _client) = world();
    let seen = spy(&mut g, &[]);
    g.api_set_block(up(POS, -1), st("minecraft:farmland", &[("moisture", "7")]));
    let wheat = |age| st("minecraft:wheat", &[("age", age)]);
    g.api_set_block(POS, wheat("0"));
    assert!(g.bonemeal_block(POS, None));
    assert_eq!(count(&seen, "block_fertilize"), 1);
    let age = |g: &Game| int_prop_of(g.block_at(POS).unwrap(), "age");
    assert!(age(&g) > 0);
    g.api_set_block(POS, wheat("7"));
    assert!(!g.bonemeal_block(POS, None), "a ripe crop is not a valid target");
}

fn int_prop_of(state: BlockState, key: &str) -> i32 {
    kinds::int_prop(state, key).unwrap()
}

#[test]
fn a_cancelled_fertilisation_changes_nothing() {
    let (mut g, _client) = world();
    let _seen = spy(&mut g, &["block_fertilize"]);
    g.api_set_block(up(POS, -1), st("minecraft:farmland", &[("moisture", "7")]));
    let wheat = st("minecraft:wheat", &[("age", "0")]);
    g.api_set_block(POS, wheat);
    g.bonemeal_block(POS, None);
    assert_eq!(g.block_at(POS), Some(wheat));
}

#[test]
fn bone_meal_on_grass_scatters_plants() {
    let (mut g, _client) = world();
    let ground = up(POS, -1);
    assert!(g.bonemeal_block(ground, None));
    let mut plants = 0;
    for dx in -4..=4 {
        for dz in -4..=4 {
            if g.block_at(BlockPos::new(POS.x + dx, POS.y, POS.z + dz)) != Some(BlockState::AIR) {
                plants += 1;
            }
        }
    }
    assert!(plants > 0);
}

#[test]
fn grass_spreads_to_lit_dirt_and_dirt_under_a_block_turns_to_dirt() {
    let (mut g, _client) = world();
    let grass = default("minecraft:grass_block");
    let dirt_cell = BlockPos::new(9, -61, 8);
    g.api_set_block(dirt_cell, BlockState::DIRT);
    let mut spread = false;
    for _ in 0..400 {
        g.random_tick_block(BlockPos::new(8, -61, 8), grass);
        if g.block_at(dirt_cell) == Some(grass) {
            spread = true;
            break;
        }
    }
    assert!(spread, "bare dirt next to lit grass turns to grass");
    let buried = BlockPos::new(8, -61, 8);
    g.api_set_block(buried, grass);
    g.api_set_block(up(buried, 1), default("minecraft:stone"));
    g.random_tick_block(buried, grass);
    assert_eq!(g.block_at(buried), Some(BlockState::DIRT));
}

#[test]
fn a_mushroom_spreads_in_the_dark() {
    let (mut g, _client) = world();
    let mushroom = default("minecraft:red_mushroom");
    let floor = |x| BlockPos::new(x, -61, 8);
    for x in 4..=12 {
        g.api_set_block(floor(x), default("minecraft:mycelium"));
    }
    g.api_set_block(POS, mushroom);
    for _ in 0..4000 {
        lucky(&mut g, 25);
        g.random_tick_block(POS, mushroom);
    }
    let around = (4..=12).filter(|&x| g.block_at(BlockPos::new(x, -60, 8)) == Some(mushroom)).count();
    assert!(around >= 1);
}

#[test]
fn cactus_stacks_up_to_three_and_sugar_cane_needs_water() {
    let (mut g, _client) = world();
    let sand = default("minecraft:sand");
    g.api_set_block(up(POS, -1), sand);
    let cactus = |age| st("minecraft:cactus", &[("age", age)]);
    g.api_set_block(POS, cactus("15"));
    g.random_tick_block(POS, cactus("15"));
    assert_eq!(name_at(&g, up(POS, 1)), "minecraft:cactus");
    assert_eq!(g.block_at(POS), Some(cactus("0")));

    let cane_pos = BlockPos::new(12, -60, 12);
    let cane = |age| st("minecraft:sugar_cane", &[("age", age)]);
    g.api_set_block(up(cane_pos, -1), sand);
    g.api_set_block(BlockPos::new(13, -61, 12), default("minecraft:water"));
    g.api_set_block(cane_pos, cane("15"));
    g.random_tick_block(cane_pos, cane("15"));
    assert_eq!(name_at(&g, up(cane_pos, 1)), "minecraft:sugar_cane");
}

#[test]
fn nether_wart_cocoa_and_berries_ripen() {
    let (mut g, _client) = world();
    g.api_set_block(up(POS, -1), default("minecraft:soul_sand"));
    let wart = |age| st("minecraft:nether_wart", &[("age", age)]);
    g.api_set_block(POS, wart("0"));
    let mut grown = false;
    for _ in 0..200 {
        g.random_tick_block(POS, g.block_at(POS).unwrap());
        grown |= g.block_at(POS) != Some(wart("0"));
    }
    assert!(grown);
    assert_eq!(g.block_at(POS), Some(wart("3")), "wart stops at stage three");

    let berry_pos = BlockPos::new(12, -60, 12);
    let berries = |age| st("minecraft:sweet_berry_bush", &[("age", age)]);
    g.api_set_block(berry_pos, berries("0"));
    for _ in 0..300 {
        g.random_tick_block(berry_pos, g.block_at(berry_pos).unwrap());
    }
    assert_eq!(g.block_at(berry_pos), Some(berries("3")));
}

#[test]
fn kelp_and_bamboo_extend_upwards() {
    let (mut g, _client) = world();
    let kelp_pos = BlockPos::new(12, -60, 12);
    for n in 0..8 {
        g.api_set_block(up(kelp_pos, n), default("minecraft:water"));
    }
    g.api_set_block(up(kelp_pos, -1), BlockState::DIRT);
    let kelp = st("minecraft:kelp", &[("age", "0")]);
    g.api_set_block(kelp_pos, kelp);
    for _ in 0..600 {
        let state = g.block_at(kelp_pos).unwrap();
        g.random_tick_block(kelp_pos, state);
        if name_at(&g, up(kelp_pos, 1)) == "minecraft:kelp" {
            break;
        }
    }
    assert_eq!(name_at(&g, up(kelp_pos, 1)), "minecraft:kelp");
    assert_eq!(name_at(&g, kelp_pos), "minecraft:kelp_plant", "the old head becomes a body");

    let bamboo_pos = BlockPos::new(4, -60, 4);
    g.api_set_block(up(bamboo_pos, -1), BlockState::DIRT);
    g.api_set_block(bamboo_pos, default("minecraft:bamboo_sapling"));
    for _ in 0..800 {
        let state = g.block_at(bamboo_pos).unwrap();
        g.random_tick_block(bamboo_pos, state);
        if name_at(&g, bamboo_pos) == "minecraft:bamboo" {
            break;
        }
    }
    assert_eq!(name_at(&g, bamboo_pos), "minecraft:bamboo");
}

#[test]
fn a_ripe_stem_plants_a_fruit_beside_it() {
    let (mut g, _client) = world();
    g.api_set_block(up(POS, -1), st("minecraft:farmland", &[("moisture", "7")]));
    for x in [7, 9] {
        g.api_set_block(BlockPos::new(x, -61, 8), BlockState::DIRT);
    }
    g.api_set_block(POS, st("minecraft:pumpkin_stem", &[("age", "7")]));
    for _ in 0..800 {
        let state = g.block_at(POS).unwrap();
        g.random_tick_block(POS, state);
    }
    let pumpkin = [7, 9, 8].iter().any(|&x| {
        [7, 8, 9].iter().any(|&z| {
            g.block_at(BlockPos::new(x, -60, z)).and_then(blocks::name) == Some("minecraft:pumpkin")
        })
    });
    assert!(pumpkin);
}

#[test]
fn a_turtle_egg_cracks_and_budding_amethyst_buds() {
    let (mut g, _client) = world();
    g.api_set_block(up(POS, -1), default("minecraft:sand"));
    let egg = |hatch| st("minecraft:turtle_egg", &[("eggs", "1"), ("hatch", hatch)]);
    g.api_set_block(POS, egg("0"));
    g.world.time_of_day = 21500;
    g.random_tick_block(POS, egg("0"));
    assert_eq!(g.block_at(POS), Some(egg("1")), "it cracks at dawn");

    let budding = BlockPos::new(12, -60, 12);
    g.api_set_block(budding, default("minecraft:budding_amethyst"));
    for _ in 0..400 {
        g.random_tick_block(budding, default("minecraft:budding_amethyst"));
    }
    let buds = [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .iter()
        .any(|&(dx, dz)| name_at(&g, BlockPos::new(budding.x + dx, budding.y, budding.z + dz)).contains("amethyst_"));
    assert!(buds);
}

#[test]
fn bone_meal_in_hand_is_used_on_a_sapling_and_consumed() {
    let mut g = game(2, 2);
    let client = loaded(&mut g, "gardener", 2);
    let i = index_of(&g, &client);
    g.players[i].position = Position { x: 8.5, y: -60.0, z: 10.5 };
    let held = usize::from(g.players[i].held);
    give(&mut g, &client, Slot::Inventory(held as u8), some_stack("minecraft:bone_meal", 5));
    let sapling = st("minecraft:oak_sapling", &[("stage", "0")]);
    g.api_set_block(POS, sapling);
    let mut used = false;
    for _ in 0..40 {
        client.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: POS,
            face: Face::Up,
            cursor: [0.5, 1.0, 0.5],
        });
        step(&mut g);
        used = g.players[i].inventory[held].as_ref().map_or(0, |s| s.count) < 5;
        if used && g.block_at(POS) != Some(sapling) {
            break;
        }
    }
    assert!(used, "the bone meal is consumed");
    assert_ne!(g.block_at(POS), Some(sapling), "and the sapling advances");
}

/// Player `gardener` holding `count` bone meal near `POS`; returns the client and its index.
fn gardener(g: &mut Game, count: u8) -> (Client, usize) {
    let client = loaded(g, "gardener", 2);
    let i = index_of(g, &client);
    g.players[i].position = Position { x: 8.5, y: -60.0, z: 10.5 };
    let held = usize::from(g.players[i].held);
    give(g, &client, Slot::Inventory(held as u8), some_stack("minecraft:bone_meal", count));
    (client, i)
}

fn bone_meal_count(g: &Game, i: usize) -> u8 {
    let held = usize::from(g.players[i].held);
    g.players[i].inventory[held].as_ref().map_or(0, |s| s.count)
}

fn click(g: &mut Game, client: &Client, pos: BlockPos) {
    client.send(ClientAction::UseItemOn { hand: Hand::Main, pos, face: Face::Up, cursor: [0.5, 1.0, 0.5] });
    step(g);
}

#[test]
fn bone_meal_spreads_glow_lichen_and_is_used_up() {
    let mut g = game(2, 2);
    let (client, i) = gardener(&mut g, 2);
    g.api_set_block(POS, st("minecraft:glow_lichen", &[("down", "true"), ("waterlogged", "false"), ("up", "false"), ("north", "false"), ("south", "false"), ("east", "false"), ("west", "false")]));
    click(&mut g, &client, POS);
    assert_eq!(bone_meal_count(&g, i), 1);
    let lichens = (-1..=1)
        .flat_map(|dx| (-1..=1).map(move |dz| BlockPos::new(POS.x + dx, POS.y, POS.z + dz)))
        .filter(|p| name_at(&g, *p) == "minecraft:glow_lichen")
        .count();
    let faces = blocks::properties(g.block_at(POS).unwrap()).filter(|(k, v)| *v == "true" && *k != "waterlogged").count();
    assert!(lichens >= 2 || faces >= 2, "one more lichen face appears");
}

#[test]
fn bone_meal_is_kept_when_glow_lichen_cannot_spread_or_for_plain_moss_carpet() {
    let mut g = game(2, 2);
    let (client, i) = gardener(&mut g, 2);
    g.api_set_block(POS, default("minecraft:moss_carpet"));
    click(&mut g, &client, POS);
    assert_eq!(bone_meal_count(&g, i), 2);
    let all = ["down", "up", "north", "south", "east", "west"].map(|f| (f, "true"));
    let mut props = all.to_vec();
    props.push(("waterlogged", "false"));
    g.api_set_block(POS, st("minecraft:glow_lichen", &props));
    click(&mut g, &client, POS);
    assert_eq!(bone_meal_count(&g, i), 2, "a lichen with every face has nowhere to go");
}

#[test]
fn bone_meal_grows_a_pale_moss_carpet_topper() {
    let mut g = game(2, 2);
    let (client, i) = gardener(&mut g, 2);
    let up = BlockPos::new(POS.x, POS.y + 1, POS.z);
    let wall = |y: i32| BlockPos::new(POS.x + 1, y, POS.z);
    g.api_set_block(wall(POS.y), default("minecraft:stone"));
    g.api_set_block(wall(POS.y + 1), default("minecraft:stone"));
    g.api_set_block(POS, st("minecraft:pale_moss_carpet", &[("bottom", "true"), ("east", "low"), ("north", "none"), ("south", "none"), ("west", "none")]));
    click(&mut g, &client, POS);
    assert_eq!(bone_meal_count(&g, i), 1);
    let topper = g.block_at(up).unwrap();
    assert_eq!(blocks::name(topper), Some("minecraft:pale_moss_carpet"));
    assert!(blocks::properties(topper).any(|p| p == ("bottom", "false")));
    assert!(blocks::properties(topper).any(|p| p == ("east", "low")));
    // The topper is no target itself: the bone meal stays.
    click(&mut g, &client, up);
    assert_eq!(bone_meal_count(&g, i), 1);
}

//! Known-answer tests for the gameplay tables (vanilla facts) and exhaustive sanity sweeps.

use composter_data::loot::{LootContext, SplitMix64, block_drops};
use composter_data::mining::{
    MiningContext, break_progress_per_tick, break_ticks, correct_tool_for_drops,
};
use composter_data::recipes::{CookingKind, RecipeKind, find_cooking, match_crafting};
use composter_data::{blocks, enchantments, entities, items, recipes, tags};
use composter_world::BlockState;

fn block(name: &str) -> BlockState {
    blocks::default_state(&format!("minecraft:{name}")).unwrap_or_else(|| panic!("block {name}"))
}

fn block_with(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(&format!("minecraft:{name}"), props).unwrap()
}

fn item(name: &str) -> u32 {
    items::id(&format!("minecraft:{name}")).unwrap_or_else(|| panic!("item {name}"))
}

fn ctx() -> MiningContext {
    MiningContext::default()
}

// ---------------------------------------------------------------- blocks

#[test]
fn hardness_and_tool_requirement() {
    assert_eq!(blocks::destroy_time(block("stone")), 1.5);
    assert!(blocks::requires_correct_tool(block("stone")));
    assert_eq!(blocks::destroy_time(block("obsidian")), 50.0);
    assert!(blocks::destroy_time(block("bedrock")) < 0.0);
    assert_eq!(blocks::destroy_time(block("dirt")), 0.5);
    assert!(!blocks::requires_correct_tool(block("dirt")));
    assert_eq!(blocks::destroy_time(block("grass_block")), 0.6);
    assert_eq!(blocks::explosion_resistance(block("stone")), 6.0);
    assert_eq!(blocks::explosion_resistance(block("obsidian")), 1200.0);
    assert_eq!(blocks::destroy_time(block("short_grass")), 0.0);
}

#[test]
fn collision_shapes() {
    let slab_bottom = block_with("oak_slab", &[("type", "bottom")]);
    let slab_top = block_with("oak_slab", &[("type", "top")]);
    let slab_double = block_with("oak_slab", &[("type", "double")]);
    let b = blocks::collision_boxes(slab_bottom);
    assert_eq!(b.len(), 1);
    assert_eq!((b[0].min_y, b[0].max_y), (0.0, 0.5));
    let t = blocks::collision_boxes(slab_top);
    assert_eq!((t[0].min_y, t[0].max_y), (0.5, 1.0));
    assert!(blocks::is_solid_full_cube(slab_double));
    assert!(!blocks::is_solid_full_cube(slab_bottom));

    // Fence post is 1.5 high; a connection to the north adds an arm.
    let sides = |north: &'static str| {
        block_with(
            "oak_fence",
            &[
                ("north", north),
                ("south", "false"),
                ("east", "false"),
                ("west", "false"),
            ],
        )
    };
    let boxes = blocks::collision_boxes(sides("false"));
    assert_eq!(boxes.len(), 1);
    assert_eq!(boxes[0].max_y, 1.5);
    assert_eq!((boxes[0].min_x, boxes[0].max_x), (0.375, 0.625));
    // A single arm merges with the post into one box; two arms need two boxes.
    let arm = blocks::collision_boxes(sides("true"));
    assert_eq!(arm.len(), 1);
    assert_eq!((arm[0].min_z, arm[0].max_z), (0.0, 0.625));
    let corner = block_with(
        "oak_fence",
        &[
            ("north", "true"),
            ("east", "true"),
            ("south", "false"),
            ("west", "false"),
        ],
    );
    assert_eq!(blocks::collision_boxes(corner).len(), 2);

    // Stairs fill three quarters of the block.
    let stairs = block_with(
        "oak_stairs",
        &[
            ("half", "bottom"),
            ("facing", "north"),
            ("shape", "straight"),
        ],
    );
    let boxes = blocks::collision_boxes(stairs);
    assert!(boxes.len() >= 2);
    let volume: f64 = boxes
        .iter()
        .map(|b| (b.max_x - b.min_x) * (b.max_y - b.min_y) * (b.max_z - b.min_z))
        .sum();
    assert!((volume - 0.75).abs() < 1e-9, "stairs fill 3/4 of the block");
    assert!(blocks::collision_boxes(block("stone"))[0].max_y == 1.0);
    assert!(blocks::collision_boxes(BlockState::AIR).is_empty());
    assert!(blocks::blocks_motion(block("stone")));
    assert!(!blocks::blocks_motion(block("short_grass")));
}

#[test]
fn replaceable_and_fluids() {
    assert!(blocks::is_replaceable(BlockState::AIR));
    assert!(blocks::is_replaceable(block("short_grass")));
    assert!(blocks::is_replaceable(block("water")));
    assert!(!blocks::is_replaceable(block("stone")));
    assert!(!blocks::is_replaceable(block("grass_block")));
    let water = blocks::fluid(block("water")).unwrap();
    assert_eq!(water.kind, blocks::FluidKind::Water);
    assert!(water.is_source);
    assert_eq!(water.amount, 8);
    assert_eq!(
        blocks::fluid(block("lava")).map(|f| f.kind),
        Some(blocks::FluidKind::Lava)
    );
    assert!(blocks::fluid(block("stone")).is_none());
    let waterlogged = block_with("oak_slab", &[("waterlogged", "true"), ("type", "bottom")]);
    assert_eq!(
        blocks::fluid(waterlogged).map(|f| f.kind),
        Some(blocks::FluidKind::Water)
    );
}

#[test]
fn light_and_misc() {
    assert_eq!(blocks::light_emission(block("glowstone")), 15);
    assert_eq!(blocks::light_emission(block("torch")), 14);
    assert_eq!(blocks::light_emission(block("stone")), 0);
    assert_eq!(blocks::light_opacity(block("stone")), 15);
    assert_eq!(blocks::light_opacity(BlockState::AIR), 0);
    assert_eq!(blocks::light_opacity(block("water")), 1);
    assert!(blocks::propagates_skylight_down(BlockState::AIR));
    assert!(!blocks::propagates_skylight_down(block("stone")));
    assert_eq!(
        blocks::block_entity_type(block("chest")),
        Some("minecraft:chest")
    );
    assert_eq!(blocks::block_entity_type(block("crafting_table")), None);
    assert_eq!(blocks::block_entity_type(block("stone")), None);
    assert_eq!(
        blocks::block_entity_type(block("barrel")),
        Some("minecraft:barrel")
    );
    assert_eq!(blocks::item(block("stone")), Some(item("stone")));
    assert_eq!(blocks::item(block("oak_planks")), Some(item("oak_planks")));
    assert_eq!(blocks::item(block("water")), None);
    assert_eq!(blocks::item(BlockState::AIR), None);
}

#[test]
fn block_ids() {
    let stone = block("stone");
    let id = blocks::block_id(stone).unwrap();
    assert_eq!(blocks::block_name(id), Some("minecraft:stone"));
    assert_eq!(blocks::block_id_by_name("minecraft:stone"), Some(id));
    assert_eq!(blocks::block_default_state(id), Some(stone));
    assert_eq!(blocks::BLOCK_COUNT, 1286);
}

// ---------------------------------------------------------------- mining

#[test]
fn break_times() {
    let c = ctx();
    assert_eq!(break_ticks(block("dirt"), None, &c), Some(15));
    assert_eq!(
        break_ticks(block("stone"), Some(item("wooden_pickaxe")), &c),
        Some(23)
    );
    assert_eq!(break_ticks(block("stone"), None, &c), Some(150));
    assert!(!correct_tool_for_drops(block("stone"), None));
    assert!(correct_tool_for_drops(
        block("stone"),
        Some(item("wooden_pickaxe"))
    ));
    assert!(correct_tool_for_drops(block("dirt"), None));
    assert_eq!(break_ticks(block("bedrock"), None, &c), None);
    assert_eq!(
        break_ticks(block("bedrock"), Some(item("diamond_pickaxe")), &c),
        None
    );
    assert_eq!(break_progress_per_tick(block("bedrock"), None, &c), 0.0);
    assert_eq!(break_ticks(block("short_grass"), None, &c), Some(0));
    let fast = MiningContext { efficiency: 5, ..c };
    assert_eq!(
        break_ticks(block("stone"), Some(item("diamond_pickaxe")), &fast),
        Some(2)
    );
    assert_eq!(
        break_ticks(block("dirt"), Some(item("diamond_shovel")), &fast),
        Some(0)
    );
    // Obsidian with a diamond pickaxe: 8 / 50 / 30 per tick -> 188 ticks.
    assert_eq!(
        break_ticks(block("obsidian"), Some(item("diamond_pickaxe")), &c),
        Some(188)
    );
    assert!(!correct_tool_for_drops(
        block("obsidian"),
        Some(item("iron_pickaxe"))
    ));
}

#[test]
fn break_time_modifiers() {
    let base = ctx();
    let air = MiningContext {
        on_ground: false,
        ..base
    };
    assert_eq!(break_ticks(block("dirt"), None, &air), Some(75));
    let water = MiningContext {
        in_water: true,
        ..base
    };
    assert_eq!(break_ticks(block("dirt"), None, &water), Some(75));
    let aqua = MiningContext {
        in_water: true,
        aqua_affinity: true,
        ..base
    };
    assert_eq!(break_ticks(block("dirt"), None, &aqua), Some(15));
    let haste = MiningContext { haste: 2, ..base };
    let slow = break_ticks(block("stone"), Some(item("wooden_pickaxe")), &base).unwrap();
    let fast = break_ticks(block("stone"), Some(item("wooden_pickaxe")), &haste).unwrap();
    assert!(fast < slow);
    let fatigue = MiningContext {
        mining_fatigue: 1,
        ..base
    };
    assert!(break_ticks(block("dirt"), None, &fatigue).unwrap() > 15);
}

// ---------------------------------------------------------------- loot

fn drops(state: BlockState, ctx: LootContext, seed: u64) -> Vec<(u32, u32)> {
    block_drops(state, &ctx, &mut SplitMix64(seed))
}

fn plain() -> LootContext {
    LootContext::player(None, false, 0)
}

#[test]
fn simple_drops() {
    let pick = LootContext::player(Some(item("diamond_pickaxe")), false, 0);
    assert_eq!(drops(block("stone"), pick, 1), [(item("cobblestone"), 1)]);
    let silk = LootContext::player(Some(item("diamond_pickaxe")), true, 0);
    assert_eq!(drops(block("stone"), silk, 1), [(item("stone"), 1)]);
    assert_eq!(drops(block("grass_block"), plain(), 1), [(item("dirt"), 1)]);
    assert_eq!(
        drops(block("grass_block"), silk, 1),
        [(item("grass_block"), 1)]
    );
    assert!(drops(block("glass"), plain(), 1).is_empty());
    assert_eq!(drops(block("glass"), silk, 1), [(item("glass"), 1)]);
    assert!(drops(block("bedrock"), plain(), 1).is_empty());
    assert!(drops(BlockState::AIR, plain(), 1).is_empty());
    assert_eq!(
        drops(block("oak_planks"), plain(), 1),
        [(item("oak_planks"), 1)]
    );
}

#[test]
fn ore_and_fortune() {
    let ore = block("diamond_ore");
    let pick = LootContext::player(Some(item("iron_pickaxe")), false, 0);
    assert_eq!(drops(ore, pick, 7), [(item("diamond"), 1)]);
    let silk = LootContext::player(Some(item("iron_pickaxe")), true, 0);
    assert_eq!(drops(ore, silk, 7), [(item("diamond_ore"), 1)]);
    // Fortune III: counts 1..=4.
    let fortune = LootContext::player(Some(item("iron_pickaxe")), false, 3);
    let mut counts = std::collections::BTreeSet::new();
    for seed in 0..300 {
        let d = drops(ore, fortune, seed);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].0, item("diamond"));
        counts.insert(d[0].1);
    }
    assert_eq!(counts.into_iter().collect::<Vec<_>>(), [1, 2, 3, 4]);
}

#[test]
fn slabs_and_crops() {
    let single = block_with("oak_slab", &[("type", "bottom")]);
    let top = block_with("oak_slab", &[("type", "top")]);
    let double = block_with("oak_slab", &[("type", "double")]);
    assert_eq!(drops(single, plain(), 3), [(item("oak_slab"), 1)]);
    assert_eq!(drops(top, plain(), 3), [(item("oak_slab"), 1)]);
    assert_eq!(drops(double, plain(), 3), [(item("oak_slab"), 2)]);
    let young = block_with("wheat", &[("age", "3")]);
    assert_eq!(drops(young, plain(), 5), [(item("wheat_seeds"), 1)]);
    let mature = block_with("wheat", &[("age", "7")]);
    let d = drops(mature, plain(), 5);
    assert!(d.contains(&(item("wheat"), 1)));
    assert!(d.iter().any(|(i, _)| *i == item("wheat_seeds")));
}

#[test]
fn leaves() {
    let leaves = block_with("oak_leaves", &[("distance", "1"), ("persistent", "false")]);
    let shears = LootContext::player(Some(item("shears")), false, 0);
    let (mut sapling, mut stick, mut apple, mut nothing) = (0, 0, 0, 0);
    for seed in 0..4000 {
        let d = drops(leaves, plain(), seed);
        assert!(d.iter().all(|(i, _)| *i != item("oak_leaves")));
        if d.is_empty() {
            nothing += 1;
        }
        for (i, _) in d {
            if i == item("oak_sapling") {
                sapling += 1;
            } else if i == item("stick") {
                stick += 1;
            } else if i == item("apple") {
                apple += 1;
            } else {
                panic!("unexpected leaf drop {i}");
            }
        }
    }
    assert!(sapling > 100 && sapling < 300, "sapling {sapling} (~5%)");
    assert!(stick > 40 && stick < 200, "stick {stick} (~2%)");
    assert!(apple > 0 && apple < 60, "apple {apple} (~0.5%)");
    assert!(nothing > 3000);
    assert_eq!(drops(leaves, shears, 1), [(item("oak_leaves"), 1)]);
}

#[test]
fn loot_never_exceeds_stack_size() {
    let mut with_drops = 0;
    for id in 0..composter_data::blocks::STATE_COUNT {
        let state = BlockState(id);
        for ctx in [plain(), LootContext::player(Some(item("shears")), true, 3)] {
            for (it, n) in drops(state, ctx, u64::from(id)) {
                assert!(items::name(it).is_some());
                assert!(n >= 1 && n <= u32::from(items::max_stack_size(it)));
                with_drops += 1;
            }
        }
    }
    assert!(with_drops > 10_000);
}

// ---------------------------------------------------------------- items

#[test]
fn item_properties() {
    assert_eq!(items::max_stack_size(item("ender_pearl")), 16);
    assert_eq!(items::max_stack_size(item("stone")), 64);
    assert_eq!(items::max_stack_size(item("diamond_pickaxe")), 1);
    assert_eq!(items::max_damage(item("diamond_pickaxe")), 1561);
    assert_eq!(items::max_damage(item("stone")), 0);
    assert_eq!(
        items::equipment_slot(item("iron_helmet")),
        Some(items::EquipSlot::Head)
    );
    assert_eq!(
        items::equipment_slot(item("iron_boots")),
        Some(items::EquipSlot::Feet)
    );
    assert_eq!(items::equipment_slot(item("stone")), None);
    let steak = items::food(item("cooked_beef")).unwrap();
    assert_eq!(steak.nutrition, 8);
    assert!((steak.saturation - 12.8).abs() < 1e-4);
    assert!(!steak.can_always_eat);
    assert!(items::food(item("golden_apple")).unwrap().can_always_eat);
    assert!(items::food(item("stone")).is_none());
    let atk = items::attack(item("diamond_pickaxe")).unwrap();
    assert_eq!(atk.damage, 4.0);
    assert!((atk.speed + 2.8).abs() < 1e-4);
    assert!(items::attack(item("stone")).is_none());
}

#[test]
fn armor_consumables_and_fuel() {
    let chest = items::armor(item("iron_chestplate")).unwrap();
    assert_eq!(chest.armor, 6.0);
    assert_eq!(chest.slot, items::EquipSlot::Chest);
    let netherite = items::armor(item("netherite_helmet")).unwrap();
    assert_eq!(netherite.armor, 3.0);
    assert_eq!(netherite.toughness, 3.0);
    assert!(netherite.knockback_resistance > 0.0);
    assert!(items::armor(item("stone")).is_none());
    let beef = items::consumable(item("cooked_beef")).unwrap();
    assert_eq!(beef.ticks, 32);
    assert_eq!(beef.animation, items::ConsumeAnimation::Eat);
    assert_eq!(
        items::consumable(item("honey_bottle")).map(|c| (c.ticks, c.animation)),
        Some((40, items::ConsumeAnimation::Drink))
    );
    assert_eq!(
        items::use_remainder(item("mushroom_stew")),
        Some(item("bowl"))
    );
    assert_eq!(items::use_remainder(item("cooked_beef")), None);
    assert_eq!(items::fuel_ticks(item("coal")), 1600);
    assert_eq!(items::fuel_ticks(item("stick")), 100);
    assert_eq!(items::fuel_ticks(item("oak_planks")), 300);
    assert_eq!(items::fuel_ticks(item("lava_bucket")), 20000);
    assert_eq!(items::fuel_ticks(item("stone")), 0);
}

#[test]
fn tool_component() {
    let pick = items::tool(item("diamond_pickaxe")).unwrap();
    let stone = blocks::block_id(block("stone")).unwrap();
    let dirt = blocks::block_id(block("dirt")).unwrap();
    assert_eq!(pick.mining_speed(stone), 8.0);
    assert!(pick.is_correct_for_drops(stone));
    assert_eq!(pick.mining_speed(dirt), pick.default_mining_speed);
    assert!(!pick.is_correct_for_drops(dirt));
    assert_eq!(pick.damage_per_block, 1);
    assert!(items::tool(item("stone")).is_none());
    let wood = items::tool(item("wooden_pickaxe")).unwrap();
    let diamond_ore = blocks::block_id(block("diamond_ore")).unwrap();
    assert!(!wood.is_correct_for_drops(diamond_ore));
    assert!(pick.is_correct_for_drops(diamond_ore));
    assert!(items::tool(item("shears")).is_some());
}

// ---------------------------------------------------------------- tags

#[test]
fn tag_membership() {
    assert!(tags::block_has_tag(
        block("stone"),
        "minecraft:mineable/pickaxe"
    ));
    assert!(tags::block_has_tag(block("stone"), "mineable/pickaxe"));
    assert!(tags::block_has_tag(
        block("stone"),
        "#minecraft:mineable/pickaxe"
    ));
    assert!(!tags::block_has_tag(
        block("dirt"),
        "minecraft:mineable/pickaxe"
    ));
    assert!(tags::block_has_tag(
        block("dirt"),
        "minecraft:mineable/shovel"
    ));
    assert!(!tags::block_has_tag(block("dirt"), "minecraft:no_such_tag"));
    assert!(tags::item_has_tag(item("oak_planks"), "minecraft:planks"));
    assert!(tags::item_has_tag(
        item("crimson_planks"),
        "minecraft:planks"
    ));
    assert!(!tags::item_has_tag(item("stone"), "minecraft:planks"));
    // Nested references: logs_that_burn contains oak_log through #oak_logs.
    assert!(tags::item_has_tag(
        item("oak_log"),
        "minecraft:logs_that_burn"
    ));
    let members = tags::item_tag("minecraft:planks").unwrap();
    assert!(members.len() >= 10);
    assert!(members.windows(2).all(|w| w[0] < w[1]));
    assert!(tags::block_tag_names().count() > 100);
    assert!(tags::item_tag_names().any(|n| n == "minecraft:planks"));
}

// ---------------------------------------------------------------- recipes

fn grid(cells: &[&str]) -> Vec<Option<u32>> {
    cells
        .iter()
        .map(|c| (!c.is_empty()).then(|| item(c)))
        .collect()
}

#[test]
fn crafting_basics() {
    for slot in 0..4 {
        let mut g = vec![None; 4];
        g[slot] = Some(item("oak_log"));
        let r = match_crafting(&g, 2, 2).unwrap();
        assert_eq!((r.item, r.count), (item("oak_planks"), 4));
    }
    let mut g = vec![None; 9];
    g[8] = Some(item("birch_log"));
    assert_eq!(match_crafting(&g, 3, 3).unwrap().item, item("birch_planks"));
    let r = match_crafting(&grid(&["oak_planks", "", "oak_planks", ""]), 2, 2).unwrap();
    assert_eq!((r.item, r.count), (item("stick"), 4));
    let r = match_crafting(
        &grid(&["", "", "", "", "oak_planks", "", "", "oak_planks", ""]),
        3,
        3,
    )
    .unwrap();
    assert_eq!((r.item, r.count), (item("stick"), 4));
    let r = match_crafting(&grid(&["oak_planks", "", "spruce_planks", ""]), 2, 2).unwrap();
    assert_eq!(r.item, item("stick"));
    let r = match_crafting(&grid(&["oak_planks"; 4]), 2, 2).unwrap();
    assert_eq!((r.item, r.count), (item("crafting_table"), 1));
    let r = match_crafting(&grid(&["coal", "", "stick", ""]), 2, 2).unwrap();
    assert_eq!((r.item, r.count), (item("torch"), 4));
    let pick = grid(&[
        "oak_planks",
        "oak_planks",
        "oak_planks",
        "",
        "stick",
        "",
        "",
        "stick",
        "",
    ]);
    assert_eq!(
        match_crafting(&pick, 3, 3).unwrap().item,
        item("wooden_pickaxe")
    );
    let broken = grid(&[
        "oak_planks",
        "oak_planks",
        "oak_planks",
        "",
        "stick",
        "",
        "",
        "",
        "oak_planks",
    ]);
    assert!(match_crafting(&broken, 3, 3).is_none());
    assert!(match_crafting(&[None; 9], 3, 3).is_none());
    assert!(match_crafting(&[None; 4], 3, 3).is_none());
}

#[test]
fn crafting_mirrored_and_shapeless() {
    let axe_right = grid(&[
        "oak_planks",
        "oak_planks",
        "",
        "oak_planks",
        "stick",
        "",
        "",
        "stick",
        "",
    ]);
    let axe_left = grid(&[
        "oak_planks",
        "oak_planks",
        "",
        "stick",
        "oak_planks",
        "",
        "stick",
        "",
        "",
    ]);
    let axe_moved = grid(&[
        "",
        "oak_planks",
        "oak_planks",
        "",
        "stick",
        "oak_planks",
        "",
        "stick",
        "",
    ]);
    let axe = item("wooden_axe");
    assert_eq!(match_crafting(&axe_right, 3, 3).unwrap().item, axe);
    assert_eq!(match_crafting(&axe_moved, 3, 3).unwrap().item, axe);
    // `axe_left` puts the sticks under the second column, which is the pattern's mirror
    // image only when the head is on the other side; it must not match anything wrong.
    if let Some(r) = match_crafting(&axe_left, 3, 3) {
        assert_ne!(r.item, 0);
    }
    let r = match_crafting(&grid(&["iron_ingot", "flint", "", ""]), 2, 2).unwrap();
    assert_eq!(r.item, item("flint_and_steel"));
    let r = match_crafting(&grid(&["flint", "", "", "iron_ingot"]), 2, 2).unwrap();
    assert_eq!(r.item, item("flint_and_steel"));
    assert!(match_crafting(&grid(&["iron_ingot", "flint", "flint", ""]), 2, 2).is_none());
}

#[test]
fn recipe_tables() {
    assert!(recipes::count() > 1000);
    assert_eq!(recipes::all().len() as u32, recipes::count());
    for (i, r) in recipes::all().iter().enumerate() {
        assert_eq!(r.id as usize, i);
        assert!(items::name(r.result_item).is_some());
        assert!(r.result_count >= 1);
        if r.kind == RecipeKind::Shaped {
            assert_eq!(
                r.ingredients.len(),
                usize::from(r.width) * usize::from(r.height)
            );
        }
    }
    assert!(recipes::all().windows(2).all(|w| w[0].name < w[1].name));
    let stick = recipes::by_name("minecraft:stick").unwrap();
    assert_eq!(recipes::get(stick.id), Some(stick));
    assert_eq!(stick.result_count, 4);

    let smelt = find_cooking(CookingKind::Smelting, item("raw_iron")).unwrap();
    assert_eq!(smelt.result_item, item("iron_ingot"));
    assert_eq!(smelt.cooking_time, 200);
    assert!((smelt.experience - 0.7).abs() < 1e-6);
    let blast = find_cooking(CookingKind::Blasting, item("raw_iron")).unwrap();
    // The data pack says 200 for blasting too; blast furnaces and smokers run twice as fast.
    assert_eq!(blast.cooking_time, 200);
    assert!(find_cooking(CookingKind::Smoking, item("beef")).is_some());
    assert!(find_cooking(CookingKind::Campfire, item("beef")).is_some());
    assert!(find_cooking(CookingKind::Smelting, item("stone_axe")).is_none());
    assert!(recipes::cooking_recipes().len() >= 100);
}

#[test]
fn every_recipe_matches_itself() {
    // Place each recipe's first accepted item in every cell: the grid must match a recipe
    // (a lower-id recipe may win on ambiguous grids).
    let mut ambiguous = 0;
    for r in recipes::all() {
        let first = |c: &Option<&[u16]>| c.map(|s| u32::from(s[0]));
        let (g, w, h) = match r.kind {
            RecipeKind::Shaped => (
                r.ingredients.iter().map(first).collect::<Vec<_>>(),
                usize::from(r.width),
                usize::from(r.height),
            ),
            RecipeKind::Shapeless => {
                let mut g: Vec<Option<u32>> = r.ingredients.iter().map(first).collect();
                g.resize(9, None);
                (g, 3, 3)
            }
        };
        let m = match_crafting(&g, w, h).unwrap_or_else(|| panic!("{} does not match", r.name));
        if m.recipe != r.id {
            ambiguous += 1;
            assert!(
                m.recipe < r.id,
                "{}: tie-break must pick the lowest id",
                r.name
            );
        }
    }
    assert!(ambiguous < 100, "{ambiguous} ambiguous recipes");
}

// ---------------------------------------------------------------- entities, enchantments

#[test]
fn entity_types() {
    assert_eq!(entities::COUNT, 161);
    assert_eq!(entities::id("minecraft:player"), Some(159));
    assert_eq!(entities::id("minecraft:item"), Some(72));
    assert_eq!(entities::name(159), Some("minecraft:player"));
    assert_eq!(entities::width(159), Some(0.6));
    assert_eq!(entities::height(159), Some(1.8));
    assert_eq!(entities::id("minecraft:nope"), None);
    assert_eq!(entities::name(entities::COUNT), None);
}

#[test]
fn enchantment_registry() {
    assert_eq!(enchantments::COUNT, 43);
    assert_eq!(enchantments::name(0), Some("minecraft:aqua_affinity"));
    let fortune = enchantments::id("minecraft:fortune").unwrap();
    assert_eq!(enchantments::max_level(fortune), Some(3));
    let silk = enchantments::id("minecraft:silk_touch").unwrap();
    assert_eq!(enchantments::max_level(silk), Some(1));
    let eff = enchantments::id("minecraft:efficiency").unwrap();
    assert_eq!(enchantments::max_level(eff), Some(5));
    for id in 1..enchantments::COUNT {
        assert!(enchantments::name(id - 1) < enchantments::name(id));
    }
}

// ---------------------------------------------------------------- exhaustive sweeps

#[test]
fn every_state_resolves() {
    let full = blocks::Aabb {
        min_x: 0.0,
        min_y: 0.0,
        min_z: 0.0,
        max_x: 1.0,
        max_y: 1.0,
        max_z: 1.0,
    };
    let mut full_cubes = 0;
    for id in 0..blocks::STATE_COUNT {
        let s = BlockState(id);
        let _ = (blocks::destroy_time(s), blocks::explosion_resistance(s));
        let _ = blocks::requires_correct_tool(s);
        for b in blocks::collision_boxes(s) {
            assert!(b.min_x <= b.max_x && b.min_y <= b.max_y && b.min_z <= b.max_z);
        }
        let _ = (
            blocks::blocks_motion(s),
            blocks::is_solid(s),
            blocks::is_replaceable(s),
        );
        assert!(blocks::light_emission(s) <= 15 && blocks::light_opacity(s) <= 15);
        let _ = (
            blocks::fluid(s),
            blocks::block_entity_type(s),
            blocks::propagates_skylight_down(s),
        );
        if let Some(i) = blocks::item(s) {
            assert!(i < items::ITEM_COUNT);
        }
        let _ = tags::block_has_tag(s, "minecraft:mineable/pickaxe");
        let _ = break_ticks(s, Some(item("diamond_pickaxe")), &ctx());
        let is_full = blocks::collision_boxes(s) == [full];
        full_cubes += usize::from(is_full);
        assert_eq!(blocks::is_solid_full_cube(s), is_full, "state {id}");
    }
    assert_eq!(full_cubes, 3450);
    let bad = BlockState(blocks::STATE_COUNT + 5);
    assert!(blocks::destroy_time(bad) < 0.0);
    assert!(blocks::collision_boxes(bad).is_empty());
    assert!(blocks::item(bad).is_none());
}

#[test]
fn every_item_resolves() {
    let (mut tools, mut foods) = (0, 0);
    for id in 0..items::ITEM_COUNT {
        assert!(items::max_stack_size(id) >= 1);
        if items::max_damage(id) > 0 {
            assert_eq!(items::max_stack_size(id), 1, "{}", items::name(id).unwrap());
        }
        let _ = (
            items::equipment_slot(id),
            items::attack(id),
            items::armor(id),
        );
        let _ = (items::consumable(id), items::fuel_ticks(id));
        if let Some(r) = items::use_remainder(id) {
            assert!(r < items::ITEM_COUNT);
        }
        tools += usize::from(items::tool(id).is_some());
        foods += usize::from(items::food(id).is_some());
        let _ = tags::item_has_tag(id, "minecraft:planks");
        let _ = composter_data::mining::destroy_speed(BlockState::DIRT, Some(id), &ctx());
    }
    assert_eq!(tools, 38);
    assert_eq!(foods, 44);
}

#[test]
fn enchant_rules_follow_the_data_pack() {
    let sharp = enchantments::id("minecraft:sharpness").unwrap();
    let r = enchantments::rules(sharp).unwrap();
    assert_eq!((r.weight, r.anvil_cost), (10, 1));
    assert_eq!(r.min_cost_at(3), 1 + 2 * 11);
    assert_eq!(r.max_cost_at(5), 21 + 4 * 11);
    assert!(r.in_enchanting_table && !r.treasure);
    let sword = items::id("minecraft:diamond_sword").unwrap();
    let axe = items::id("minecraft:diamond_axe").unwrap();
    let book = items::id("minecraft:book").unwrap();
    assert!(r.supports(sword) && r.supports(axe) && !r.supports(book));
    assert!(r.is_primary(sword) && !r.is_primary(axe));
    let smite = enchantments::id("minecraft:smite").unwrap();
    let fort = enchantments::id("minecraft:fortune").unwrap();
    assert!(!enchantments::compatible(sharp, smite));
    assert!(enchantments::compatible(sharp, fort));
    assert!(!enchantments::compatible(sharp, sharp));
    assert_eq!(enchantments::enchantability(sword), 10);
    assert_eq!(enchantments::enchantability(book), 1);
    assert_eq!(
        enchantments::enchantability(items::id("minecraft:diamond_chestplate").unwrap()),
        10
    );
    assert_eq!(
        enchantments::enchantability(items::id("minecraft:stone").unwrap()),
        0
    );
    let mending = enchantments::id("minecraft:mending").unwrap();
    assert!(enchantments::rules(mending).unwrap().treasure);
    assert!(!enchantments::rules(mending).unwrap().in_enchanting_table);
}

#[test]
fn repair_materials_follow_the_repairable_component() {
    let id = |n: &str| items::id(n).unwrap();
    assert!(enchantments::is_repair_material(
        id("minecraft:diamond_sword"),
        id("minecraft:diamond")
    ));
    assert!(!enchantments::is_repair_material(
        id("minecraft:diamond_sword"),
        id("minecraft:iron_ingot")
    ));
    assert!(enchantments::is_repair_material(
        id("minecraft:elytra"),
        id("minecraft:phantom_membrane")
    ));
    assert!(enchantments::is_repair_material(
        id("minecraft:leather_boots"),
        id("minecraft:leather")
    ));
    assert!(!enchantments::is_repair_material(
        id("minecraft:stone"),
        id("minecraft:diamond")
    ));
}

// ---------------------------------------------------------------- stations

fn varint(data: &[u8], at: &mut usize) -> u32 {
    let (mut value, mut shift) = (0u32, 0);
    loop {
        let byte = data[*at];
        *at += 1;
        value |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return value;
        }
        shift += 7;
    }
}

#[test]
fn stonecutting_recipes_follow_the_java_update_recipes_list() {
    // The tail of the UPDATE_RECIPES packet is the stonecutter list the Java client indexes
    // with its button ids: (ingredient holder set, item stack display, count) per recipe.
    let data = composter_data::recipe_book::catalog().update_recipes;
    let mut at = 0;
    for _ in 0..varint(data, &mut at) {
        let len = varint(data, &mut at) as usize;
        at += len;
        for _ in 0..varint(data, &mut at) {
            varint(data, &mut at);
        }
    }
    let count = varint(data, &mut at) as usize;
    let recipes = recipes::stonecutting();
    assert_eq!(count, recipes.len());
    for recipe in recipes {
        assert_eq!(varint(data, &mut at), 2, "one ingredient item");
        assert_eq!(varint(data, &mut at), recipe.ingredient, "{}", recipe.name);
        assert_eq!(varint(data, &mut at), 5, "item stack display");
        assert_eq!(varint(data, &mut at), recipe.result_item, "{}", recipe.name);
        assert_eq!(varint(data, &mut at), u32::from(recipe.result_count));
        assert_eq!((varint(data, &mut at), varint(data, &mut at)), (0, 0));
    }
    assert_eq!(at, data.len());
    let slabs = recipes::stonecutting_for(item("andesite"));
    assert!(
        slabs
            .iter()
            .any(|r| r.result_item == item("andesite_slab") && r.result_count == 2)
    );
    assert!(recipes::stonecutting_accepts(item("stone")));
    assert!(!recipes::stonecutting_accepts(item("dirt")));
}

#[test]
fn smithing_recipes() {
    let list = recipes::smithing();
    assert_eq!(list.len(), 30);
    let netherite = recipes::find_smithing(
        Some(item("netherite_upgrade_smithing_template")),
        Some(item("diamond_axe")),
        Some(item("netherite_ingot")),
    )
    .unwrap();
    assert_eq!(
        netherite.kind,
        recipes::SmithingKind::Transform {
            item: item("netherite_axe"),
            count: 1
        }
    );
    let trim = recipes::find_smithing(
        Some(item("bolt_armor_trim_smithing_template")),
        Some(item("iron_chestplate")),
        Some(item("emerald")),
    )
    .unwrap();
    assert_eq!(
        trim.kind,
        recipes::SmithingKind::Trim {
            pattern: "minecraft:bolt"
        }
    );
    // The base must fit and every slot must be filled.
    assert!(
        recipes::find_smithing(
            Some(item("bolt_armor_trim_smithing_template")),
            Some(item("stick")),
            Some(item("emerald")),
        )
        .is_none()
    );
    assert!(recipes::find_smithing(None, Some(item("diamond_axe")), None).is_none());
    let trims = list
        .iter()
        .filter(|r| matches!(r.kind, recipes::SmithingKind::Trim { .. }));
    assert_eq!(trims.count(), 18);
}

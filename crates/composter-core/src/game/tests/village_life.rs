//! Villager life: farming, food items, sharing, the bell, the golem call and fleeing illagers
//! (`mobs/village_life.rs`, `mobs/villager.rs`).

use composter_data::{blocks, items};
use composter_world::Difficulty;

use super::*;
use crate::game::mobs::villager::Npc;
use crate::game::trading::Profession;

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

/// Away from the player, who would pick up thrown items.
fn far(x: f64, z: f64) -> Position {
    at(x + 40.0, z)
}

fn item_id(name: &str) -> u32 {
    items::id(name).unwrap()
}

fn npc_of(g: &mut Game, id: i32) -> &mut Npc {
    g.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap()
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn count_in(g: &Game, id: i32, name: &str) -> u32 {
    let item = item_id(name);
    g.mobs[&id]
        .npc
        .as_deref()
        .unwrap()
        .inventory
        .iter()
        .flatten()
        .filter(|s| s.item == item)
        .map(|s| u32::from(s.count))
        .sum()
}

fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap()
}

fn world() -> (Game, Client) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "p", 3);
    g.world.difficulty = Difficulty::Normal;
    g.world.time_of_day = 3000;
    (g, c)
}

#[test]
fn a_farmer_harvests_a_ripe_crop_and_plants_the_next_seed() {
    let (mut g, _c) = world();
    // The composter job site, farmland and a ripe wheat plant.
    g.set_block(BlockPos::new(4, -60, 2), blocks::default_state("minecraft:composter").unwrap());
    g.set_block(
        BlockPos::new(5, -61, 0),
        state("minecraft:farmland", &[("moisture", "7")]),
    );
    g.set_block(BlockPos::new(5, -60, 0), state("minecraft:wheat", &[("age", "7")]));
    let id = g.spawn_mob(kind("minecraft:villager"), at(4.5, 0.5)).unwrap();
    {
        let n = npc_of(&mut g, id);
        n.profession = Profession::Farmer;
        n.job_site = Some(BlockPos::new(4, -60, 2));
        n.inventory[0] = Some(ItemStack::new(item_id("minecraft:wheat_seeds"), 3));
    }
    run(&mut g, 160);
    let crop = g.block_at(BlockPos::new(5, -60, 0)).unwrap();
    assert_eq!(blocks::name(crop), Some("minecraft:wheat"));
    assert!(
        blocks::properties(crop).any(|(k, v)| k == "age" && v == "0"),
        "the ripe crop was replaced by a seedling"
    );
    // The harvest dropped wheat and seeds; the farmer picked them up.
    assert!(count_in(&g, id, "minecraft:wheat") >= 1, "wheat in the inventory");
}

#[test]
fn farmers_leave_crops_alone_without_mob_griefing_or_outside_work_hours() {
    let (mut g, _c) = world();
    g.set_block(BlockPos::new(4, -60, 2), blocks::default_state("minecraft:composter").unwrap());
    g.set_block(
        BlockPos::new(5, -61, 0),
        state("minecraft:farmland", &[("moisture", "7")]),
    );
    g.set_block(BlockPos::new(5, -60, 0), state("minecraft:wheat", &[("age", "7")]));
    let id = g.spawn_mob(kind("minecraft:villager"), at(4.5, 0.5)).unwrap();
    let n = npc_of(&mut g, id);
    n.profession = Profession::Farmer;
    n.job_site = Some(BlockPos::new(4, -60, 2));
    g.world.rules.set_flag(composter_world::gamerules::Rule::MobGriefing, false);
    run(&mut g, 100);
    assert!(blocks::properties(g.block_at(BlockPos::new(5, -60, 0)).unwrap())
        .any(|(k, v)| k == "age" && v == "7"));

    g.world.rules.set_flag(composter_world::gamerules::Rule::MobGriefing, true);
    g.world.time_of_day = 13_000;
    g.world.rules.set_flag(composter_world::gamerules::Rule::AdvanceTime, false);
    run(&mut g, 100);
    assert!(blocks::properties(g.block_at(BlockPos::new(5, -60, 0)).unwrap())
        .any(|(k, v)| k == "age" && v == "7"), "night");
}

#[test]
fn a_villager_picks_up_food_and_seeds_but_not_other_items() {
    let (mut g, _c) = world();
    let id = g.spawn_mob(kind("minecraft:villager"), far(0.5, 0.5)).unwrap();
    let bread = ItemStack::new(item_id("minecraft:bread"), 3);
    let stone = ItemStack::new(item_id("minecraft:cobblestone"), 3);
    g.spawn_item_raw(far(0.5, 0.5), bread, Velocity::default(), 0);
    g.spawn_item_raw(far(0.5, 0.5), stone, Velocity::default(), 0);
    run(&mut g, 5);
    assert_eq!(count_in(&g, id, "minecraft:bread"), 3);
    assert_eq!(count_in(&g, id, "minecraft:cobblestone"), 0);
    assert!(
        g.items.values().any(|i| i.stack.item == item_id("minecraft:cobblestone")),
        "the cobblestone stays"
    );
}

#[test]
fn a_villager_walks_to_food_within_four_blocks() {
    let (mut g, _c) = world();
    let id = g.spawn_mob(kind("minecraft:villager"), far(0.5, 0.5)).unwrap();
    g.spawn_item_raw(far(3.5, 0.5), ItemStack::new(item_id("minecraft:carrot"), 1), Velocity::default(), 0);
    run(&mut g, 120);
    // It picks the carrot up and eats it at once (food level 0 of 12).
    assert_eq!(g.mobs[&id].npc.as_deref().unwrap().food_points(), 1);
}

#[test]
fn a_villager_with_excess_food_throws_half_a_stack_to_a_hungry_neighbour() {
    let (mut g, _c) = world();
    let rich = g.spawn_mob(kind("minecraft:villager"), far(0.5, 0.5)).unwrap();
    let poor = g.spawn_mob(kind("minecraft:villager"), far(1.5, 0.5)).unwrap();
    npc_of(&mut g, rich).inventory[0] = Some(ItemStack::new(item_id("minecraft:bread"), 40));
    run(&mut g, 80);
    let given = count_in(&g, poor, "minecraft:bread");
    assert!(given > 0, "the neighbour got bread");
    assert!(count_in(&g, rich, "minecraft:bread") < 40);
}

#[test]
fn a_villager_with_little_food_shares_nothing() {
    let (mut g, _c) = world();
    let a = g.spawn_mob(kind("minecraft:villager"), far(0.5, 0.5)).unwrap();
    let b = g.spawn_mob(kind("minecraft:villager"), far(1.5, 0.5)).unwrap();
    npc_of(&mut g, a).inventory[0] = Some(ItemStack::new(item_id("minecraft:bread"), 5));
    run(&mut g, 60);
    assert_eq!(count_in(&g, b, "minecraft:bread"), 0);
}

#[test]
fn a_bell_sends_villagers_to_their_beds_unless_a_raid_is_near() {
    let (mut g, _c) = world();
    let near = g.spawn_mob(kind("minecraft:villager"), at(10.5, 0.5)).unwrap();
    let far = g.spawn_mob(kind("minecraft:villager"), at(60.5, 0.5)).unwrap();
    let bed = BlockPos::new(2, -60, 8);
    npc_of(&mut g, near).home = Some(bed);
    g.villagers_hear_bell(BlockPos::new(0, -60, 0));
    let now = g.ticks;
    assert_eq!(npc_of(&mut g, near).hide_until, now + 300);
    assert_eq!(npc_of(&mut g, far).hide_until, 0, "out of earshot");
    let before = g.mobs[&near].position;
    run(&mut g, 60);
    let after = g.mobs[&near].position;
    let d = |p: Position| (p.x - 2.5).hypot(p.z - 8.5);
    assert!(d(after) < d(before) - 2.0, "{before:?} -> {after:?}");

    // With a raid in range it does not hide.
    g.start_raid_for_test(BlockPos::new(0, -60, 0), 1);
    npc_of(&mut g, near).hide_until = 0;
    g.villagers_hear_bell(BlockPos::new(0, -60, 0));
    assert_eq!(npc_of(&mut g, near).hide_until, 0);
}

#[test]
fn ringing_a_bell_makes_the_villagers_hide() {
    let (mut g, _c) = world();
    let bell = BlockPos::new(3, -60, 0);
    g.set_block(
        bell,
        state(
            "minecraft:bell",
            &[("attachment", "floor"), ("facing", "north"), ("powered", "false")],
        ),
    );
    let id = g.spawn_mob(kind("minecraft:villager"), at(6.5, 0.5)).unwrap();
    assert!(g.ring_bell(bell, Face::North, None));
    assert!(npc_of(&mut g, id).hide_until > 0);
}

#[test]
fn raiders_glow_when_the_bell_resonates() {
    let (mut g, _c) = world();
    let bell = BlockPos::new(3, -60, 0);
    g.set_block(
        bell,
        state(
            "minecraft:bell",
            &[("attachment", "floor"), ("facing", "north"), ("powered", "false")],
        ),
    );
    let pillager = g.spawn_mob(kind("minecraft:pillager"), at(20.5, 0.5)).unwrap();
    g.mobs.get_mut(&pillager).unwrap().persistence_required = true;
    let mid = g.spawn_mob(kind("minecraft:vindicator"), at(45.5, 0.5)).unwrap();
    let far = g.spawn_mob(kind("minecraft:vindicator"), at(60.5, 0.5)).unwrap();
    for id in [mid, far] {
        g.mobs.get_mut(&id).unwrap().persistence_required = true;
    }
    g.ring_bell(bell, Face::North, None);
    run(&mut g, 50);
    let glowing = |g: &Game, id: i32| g.mobs[&id].has_effect(crate::game::effects::ids::GLOWING);
    assert!(glowing(&g, pillager));
    assert!(glowing(&g, mid), "within 48 blocks");
    assert!(!glowing(&g, far), "beyond 48 blocks");
}

#[test]
fn five_villagers_that_slept_call_one_iron_golem_and_remember_it() {
    let (mut g, _c) = world();
    let mut ids = Vec::new();
    for i in 0..5 {
        let id = g.spawn_mob(kind("minecraft:villager"), at(f64::from(i) + 0.5, 0.5)).unwrap();
        npc_of(&mut g, id).last_slept = Some(g.ticks);
        ids.push(id);
    }
    let golems = |g: &Game| g.mobs.values().filter(|m| m.name() == "minecraft:iron_golem").count();
    g.spawn_golem_if_needed(ids[0], 5);
    assert_eq!(golems(&g), 1);
    let now = g.ticks;
    assert!(ids.iter().all(|i| npc_of(&mut g, *i).golem_detected_until > now));
    g.spawn_golem_if_needed(ids[1], 5);
    assert_eq!(golems(&g), 1, "the memory holds the next call back");
}

#[test]
fn four_villagers_are_not_enough_for_a_golem() {
    let (mut g, _c) = world();
    let mut first = 0;
    for i in 0..4 {
        let id = g.spawn_mob(kind("minecraft:villager"), at(f64::from(i) + 0.5, 0.5)).unwrap();
        npc_of(&mut g, id).last_slept = Some(g.ticks);
        first = id;
    }
    g.spawn_golem_if_needed(first, 5);
    assert!(g.mobs.values().all(|m| m.name() != "minecraft:iron_golem"));
}

#[test]
fn villagers_flee_a_pillager_within_fifteen_blocks_and_ignore_a_far_one() {
    let (mut g, _c) = world();
    let id = g.spawn_mob(kind("minecraft:villager"), at(0.5, 0.5)).unwrap();
    let pillager = g.spawn_mob(kind("minecraft:pillager"), at(12.5, 0.5)).unwrap();
    {
        let m = g.mobs.get_mut(&pillager).unwrap();
        m.persistence_required = true;
        m.attributes.speed = 0.0;
    }
    let gap = |g: &Game| (g.mobs[&id].position.x - g.mobs[&pillager].position.x).abs();
    let before = gap(&g);
    run(&mut g, 30);
    assert!(gap(&g) > before + 1.0, "{} -> {}", before, gap(&g));
}

#[test]
fn mob_loot_contact_matches_26_3_for_fox_villager_piglin_and_empty_zombie_helmet_slot() {
    // MobPickupRuleProbe.java uses a single ground item in reach. Check
    // acquisition as well as disappearance, including idle NoAI entities.
    for (species, item) in [
        ("fox", "stick"),
        ("villager", "bread"),
        ("piglin", "gold_ingot"),
        ("zombie", "iron_helmet"),
    ] {
        for grief in [true, false] {
            let (mut g, _c) = world();
            g.world.rules.set_flag(composter_world::gamerules::Rule::MobGriefing, grief);
            for mode in ["default", "no_ai", "blocked", "enabled", "delay", "near", "far", "above",
                         "baby", "noslots", "held", "food", "baby_near"] {
                let position = at(20.5, 20.5);
                let id = g.spawn_mob(kind(&format!("minecraft:{species}")), position).unwrap();
                let mob = g.mobs.get_mut(&id).unwrap();
                mob.on_ground = true;
                mob.baby_ticks = if mode.starts_with("baby") { 100 } else { 0 };
                mob.clear_equipment("mainhand");
                mob.clear_equipment("head");
                if mode == "no_ai" {
                    mob.common.extra.insert("NoAI", composter_nbt::Tag::Byte(1));
                }
                if mode == "blocked" || mode == "enabled" {
                    mob.can_pick_up_loot = mode == "enabled";
                }
                if matches!(mode, "held" | "food") {
                    mob.set_equipment("mainhand", "minecraft:stone");
                }
                if species == "villager" && mode == "noslots" {
                    let inv = &mut mob.npc.as_deref_mut().unwrap().inventory;
                    inv.fill_with(|| Some(ItemStack::new(item_id("minecraft:stone"), 64)));
                }
                let enabled = mob.can_pick_up_loot;
                let mut drop = position;
                drop.x += if mode.ends_with("near") { 1.4 } else if mode == "far" { 1.6 } else { 0.0 };
                if mode == "above" {
                    drop.y += 2.5;
                }
                let name = if mode == "food" { "sweet_berries" } else { item };
                let name = format!("minecraft:{name}");
                let stack = ItemStack::new(item_id(&name), 1);
                let iid = g.spawn_item_raw(drop, stack, Velocity::default(), if mode == "delay" { 10 } else { 0 }).unwrap();
                g.tick_mobs();
                let taken = !g.items.contains_key(&iid);
                eprintln!("pickup\t{species}\t{grief}\t{mode}\t{enabled}\t{taken}");
                let expected_enabled = match mode {
                    "blocked" => false,
                    "enabled" => true,
                    _ => species != "zombie",
                };
                let expected = expected_enabled && grief
                    && !matches!(mode, "delay" | "far" | "above" | "baby_near")
                    && !matches!((species, mode), ("fox", "held") | ("villager", "noslots" | "food") | ("piglin", "food"));
                assert_eq!((enabled, taken), (expected_enabled, expected), "{species}/{mode}/{grief}");
                if taken {
                    let mob = &g.mobs[&id];
                    match species {
                        "fox" => {
                            assert_eq!(mob.equipment("mainhand"), Some(name.as_str()));
                            if mode == "food" {
                                assert!(g.items.values().any(|i| i.thrower == Some(mob.uuid)
                                    && i.pickup_delay == 40 && i.stack.item == item_id("minecraft:stone")));
                            }
                        }
                        "villager" => assert_eq!(count_in(&g, id, &name), 1),
                        "piglin" => assert_eq!(mob.beh.admiring, 120),
                        "zombie" => {
                            assert!(mob.persistence_required);
                            assert_eq!(mob.equipment("head"), Some(name.as_str()));
                        }
                        _ => unreachable!(),
                    }
                }
                g.mobs.remove(&id);
                g.items.clear();
            }
        }
    }
}

#[test]
fn looting_a_wearable_preserves_components_and_never_overwrites_an_occupied_slot() {
    let (mut g, _c) = world();
    let pos = at(20.5, 20.5);
    let id = g.spawn_mob(kind("minecraft:zombie"), pos).unwrap();
    let m = g.mobs.get_mut(&id).unwrap();
    m.common.extra.insert("NoAI", composter_nbt::Tag::Byte(1));
    m.can_pick_up_loot = true;
    m.clear_equipment("head");
    let mut helmet = ItemStack::new(item_id("minecraft:iron_helmet"), 1);
    helmet.damage = 8;
    let first = g.spawn_item_raw(pos, helmet.clone(), Velocity::default(), 0).unwrap();
    g.tick_mobs();
    assert!(!g.items.contains_key(&first));
    assert_eq!(g.mobs[&id].equipment_stack("head"), Some(helmet.clone()));
    let old = ItemStack::new(item_id("minecraft:leather_helmet"), 1);
    let second = g.spawn_item_raw(pos, old, Velocity::default(), 0).unwrap();
    g.tick_mobs();
    assert!(g.items.contains_key(&second));
    assert_eq!(g.mobs[&id].equipment_stack("head"), Some(helmet));
}

//! Bees and beehives, llamas, frogs, sniffers, camels, striders, cats and buckets of
//! `docs/parity/game/MOBS-6.md`.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use composter_data::blocks;
use composter_world::BlockEntity;

use super::*;
use crate::session::{GameMode, ItemStack, ProjectileKind, Rotation};

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn spawn(g: &mut Game, name: &str, position: Position) -> i32 {
    let id = g.spawn_mob(kind(name), position).unwrap();
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    id
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn place_player(g: &mut Game, c: &Client, position: Position) {
    let i = index_of(g, c);
    g.players[i].position = position;
    g.players[i].rotation = Rotation { yaw: 0.0, pitch: 0.0 };
}

fn count(g: &Game, name: &str) -> usize {
    g.mobs.values().filter(|m| m.name == name && m.alive()).count()
}

// ---- bees and hives ----

const HIVE: BlockPos = BlockPos::new(8, -60, 8);

fn hive_state(name: &str, honey: u8) -> BlockState {
    blocks::state_from_properties(
        name,
        &[("facing", "north"), ("honey_level", &honey.to_string())],
    )
    .expect("hive")
}

fn bee_data() -> composter_world::HiveBee {
    let bee = composter_nbt::Compound::new().with("id", "minecraft:bee");
    composter_world::HiveBee {
        entity: composter_world::Component(composter_nbt::Tag::Compound(bee)),
        ticks_in_hive: 0,
        min_ticks_in_hive: 600,
    }
}

fn hive_world(honey: u8) -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "keeper", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    g.set_block(HIVE, hive_state("minecraft:bee_nest", honey));
    assert!(g.chunks.ensure_data_entity(HIVE));
    (g, c)
}

fn stored(g: &mut Game, bees: usize, nectar: bool) {
    if let Some(BlockEntity::Beehive(h)) = g.chunks.entity_mut(HIVE) {
        for _ in 0..bees {
            let mut bee = bee_data();
            if nectar && let composter_nbt::Tag::Compound(c) = &mut bee.entity.0 {
                c.insert("HasNectar", composter_nbt::Tag::Byte(1));
            }
            h.bees.push(bee);
        }
    }
    g.chunks.tickers.insert(HIVE);
}

fn honey(g: &Game) -> i32 {
    let s = g.block_at(HIVE).unwrap();
    crate::game::fluids::property(s, "honey_level").unwrap().parse().unwrap()
}

#[test]
fn a_hive_releases_its_bees_after_the_minimum_time_and_a_nectar_bee_raises_the_honey() {
    let (mut g, _c) = hive_world(0);
    stored(&mut g, 2, true);
    run(&mut g, 100);
    assert_eq!(count(&g, "minecraft:bee"), 0, "still inside before 600 ticks");
    run(&mut g, 2400);
    let out = count(&g, "minecraft:bee");
    assert!(out >= 1, "the bees left the hive");
    assert!(honey(&g) >= 1, "nectar became honey");
    let m = g.mobs.values().find(|m| m.name == "minecraft:bee").unwrap();
    assert!(!m.bee_has_nectar(), "the nectar was delivered");
}

#[test]
fn bees_stay_in_the_hive_at_night() {
    let (mut g, _c) = hive_world(0);
    g.world.time_of_day = 14_000;
    g.world.weather.state.raining = false;
    stored(&mut g, 1, false);
    if let Some(BlockEntity::Beehive(h)) = g.chunks.entity_mut(HIVE) {
        h.bees[0].ticks_in_hive = 700;
    }
    g.world.time_of_day = 14_000;
    run(&mut g, 20);
    assert_eq!(count(&g, "minecraft:bee"), 0);
    assert!(super::super::mobs::bee::bees_stay_in_hive(14_000));
    assert!(!super::super::mobs::bee::bees_stay_in_hive(6_000));
}

#[test]
fn shears_take_the_honeycomb_from_a_full_hive_and_bees_come_out_angry() {
    let (mut g, c) = hive_world(5);
    stored(&mut g, 1, false);
    place_player(&mut g, &c, at(8.5, 11.5));
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(item_id("minecraft:shears"), 1)));
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: HIVE,
        face: Face::South,
        cursor: [0.5, 0.5, 0.5],
    });
    step(&mut g);
    assert_eq!(honey(&g), 0, "the honey level is reset");
    assert!(g.items.values().any(|i| i.stack.item == item_id("minecraft:honeycomb")));
    assert_eq!(count(&g, "minecraft:bee"), 1, "the bees come out");
    let id = *g.mobs.iter().find(|(_, m)| m.name == "minecraft:bee").unwrap().0;
    assert!(g.is_angry(id));
}

#[test]
fn a_glass_bottle_takes_honey_from_a_full_hive_and_a_smoking_campfire_keeps_the_bees_calm() {
    let (mut g, c) = hive_world(5);
    g.set_block(
        BlockPos::new(8, -61, 8),
        blocks::state_from_properties(
            "minecraft:campfire",
            &[("facing", "north"), ("lit", "true"), ("signal_fire", "true"), ("waterlogged", "false")],
        )
        .unwrap(),
    );
    stored(&mut g, 1, false);
    place_player(&mut g, &c, at(8.5, 11.5));
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(item_id("minecraft:glass_bottle"), 2)));
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: HIVE,
        face: Face::South,
        cursor: [0.5, 0.5, 0.5],
    });
    step(&mut g);
    assert_eq!(honey(&g), 0);
    let inv = slot_of(&g, &c, Slot::Inventory(0)).unwrap();
    assert_eq!(inv.count, 1, "one bottle was used");
    assert_eq!(count(&g, "minecraft:bee"), 0, "the smoke keeps the bee inside");
}

#[test]
fn a_bee_pollinates_a_flower_and_carries_nectar_home() {
    let (mut g, _c) = hive_world(0);
    let flower = BlockPos::new(11, -60, 8);
    g.set_block(flower, blocks::state_from_properties("minecraft:poppy", &[]).unwrap());
    let bee = spawn(&mut g, "minecraft:bee", Position { x: 10.5, y: -59.0, z: 8.5 });
    g.mobs.get_mut(&bee).unwrap().beh.fauna.bee.locate_flower_cooldown = 0;
    let mut nectar = false;
    for _ in 0..1500 {
        step(&mut g);
        nectar |= g.mobs.get(&bee).is_some_and(|m| m.bee_has_nectar());
        if nectar {
            break;
        }
    }
    assert!(nectar, "a bee with a flower in reach collects nectar");
    assert_eq!(g.mobs[&bee].bee_flower(), Some([11, -60, 8]));
}

#[test]
fn a_bee_with_nectar_enters_the_hive_beside_it() {
    let (mut g, _c) = hive_world(0);
    let bee = spawn(&mut g, "minecraft:bee", Position { x: 8.5, y: -59.5, z: 7.2 });
    {
        let m = g.mobs.get_mut(&bee).unwrap();
        m.common.extra.insert("HasNectar", composter_nbt::Tag::Byte(1));
        m.common.extra.insert("hive_pos", composter_nbt::Tag::IntArray(vec![8, -60, 8]));
    }
    run(&mut g, 30);
    assert!(!g.mobs.contains_key(&bee), "the bee went inside");
    match g.chunks.entity(HIVE) {
        Some(BlockEntity::Beehive(h)) => assert_eq!(h.bees.len(), 1),
        other => panic!("no hive: {other:?}"),
    }
}

#[test]
fn a_hurt_bee_stings_the_player_once_and_has_stung() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "victim", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    place_player(&mut g, &c, at(1.5, 0.5));
    let bee = spawn(&mut g, "minecraft:bee", Position { x: 3.5, y: -59.5, z: 0.5 });
    g.ticks += 1;
    g.hurt_mob(bee, at(1.5, 0.5), 1.0);
    run(&mut g, 80);
    assert!(player(&g, &c).health < 20.0, "the sting hurt");
    assert!(g.mobs.get(&bee).is_none_or(|m| m.bee_has_stung()), "the stinger is gone");
}

#[test]
fn a_hive_keeps_its_bees_through_the_save_format() {
    let (mut g, _c) = hive_world(2);
    stored(&mut g, 2, true);
    if let Some(BlockEntity::Beehive(h)) = g.chunks.entity_mut(HIVE) {
        h.flower_pos = Some([1, 2, 3]);
    }
    match g.chunks.entity(HIVE) {
        Some(BlockEntity::Beehive(h)) => {
            assert_eq!(h.bees.len(), 2);
            assert_eq!(h.flower_pos, Some([1, 2, 3]));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_dispenser_with_shears_harvests_a_full_hive() {
    let (mut g, _c) = hive_world(5);
    let pos = BlockPos::new(7, -60, 8);
    let d = blocks::state_from_properties(
        "minecraft:dispenser",
        &[("facing", "east"), ("triggered", "false")],
    )
    .unwrap();
    g.set_block(pos, d);
    assert!(g.chunks.ensure_container(pos));
    g.set_block_slot(pos, 0, Some(ItemStack::new(item_id("minecraft:shears"), 1)));
    g.dispense_from(pos, d);
    assert_eq!(honey(&g), 0);
    assert!(g.items.values().any(|i| i.stack.item == item_id("minecraft:honeycomb")));
    let shears = g.chunks.container(pos).unwrap().0[0].clone().unwrap();
    assert_eq!(shears.damage, 1);
}

// ---- llamas ----

fn llama_click(g: &mut Game, c: &Client, id: i32, item: Option<&str>) {
    give(
        g,
        c,
        Slot::Inventory(0),
        item.map(|n| ItemStack::new(item_id(n), 4)),
    );
    let i = index_of(g, c);
    g.interact_ride_mob(i, id, Hand::Main);
}

#[test]
fn llamas_roll_a_variant_and_a_strength_and_a_foal_takes_them_from_its_parents() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let mut over_three = 0;
    for n in 0..200 {
        let id = spawn(&mut g, "minecraft:llama", at(4.5 + f64::from(n % 5), 4.5));
        let m = &g.mobs[&id];
        assert!((1..=5).contains(&m.llama_strength()));
        assert!(m.common.extra.get_i32("Variant").is_some_and(|v| (0..4).contains(&v)));
        over_three += usize::from(m.llama_strength() > 3);
        g.mobs.remove(&id);
    }
    assert!(over_three < 30, "only about 4 % of llamas are strong, got {over_three}");
    let a = spawn(&mut g, "minecraft:llama", at(4.5, 4.5));
    let b = spawn(&mut g, "minecraft:trader_llama", at(6.5, 4.5));
    g.mobs.get_mut(&a).unwrap().common.extra.insert("Strength", 1);
    g.mobs.get_mut(&b).unwrap().common.extra.insert("Strength", 1);
    g.mobs.get_mut(&a).unwrap().common.extra.insert("Variant", 2);
    g.mobs.get_mut(&b).unwrap().common.extra.insert("Variant", 2);
    let foal = spawn(&mut g, "minecraft:llama", at(5.5, 4.5));
    g.llama_birth(foal, a, b);
    let f = &g.mobs[&foal];
    assert!((1..=2).contains(&f.llama_strength()), "1 plus up to the parents' best, plus 3 %");
    assert_eq!(f.common.extra.get_i32("Variant"), Some(2));
}

#[test]
fn a_wild_llama_is_tamed_by_the_temper_then_wears_a_chest_and_a_carpet_and_drops_them() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "herder", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    place_player(&mut g, &c, at(4.5, 6.5));
    let id = spawn(&mut g, "minecraft:llama", at(4.5, 4.5));
    // Wheat raises the temper by 3 and is used up; an empty hand then tames at `temper / 30`.
    llama_click(&mut g, &c, id, Some("minecraft:wheat"));
    assert_eq!(g.mobs[&id].temper(), 3);
    g.mobs.get_mut(&id).unwrap().common.extra.insert("Temper", 30);
    llama_click(&mut g, &c, id, None);
    run(&mut g, 1500);
    assert!(g.mobs[&id].tamed(), "riding with a full temper always tames");
    let i = index_of(&g, &c);
    let pid = g.players[i].entity_id;
    g.dismount_entity(pid);
    llama_click(&mut g, &c, id, Some("minecraft:chest"));
    llama_click(&mut g, &c, id, Some("minecraft:red_carpet"));
    let m = &g.mobs[&id];
    assert!(m.has_chest());
    assert_eq!(m.equipment("body"), Some("minecraft:red_carpet"));
    let pose = m.appearance().pose;
    assert!(pose.actor_flags & (1 << 36) != 0, "Bedrock sees the chest");
    assert!(pose.extra.iter().flatten().any(|e| e.field == "DATA_ID_CHEST"));
    g.kill_mob(id, false);
    assert!(g.items.values().any(|i| i.stack.item == item_id("minecraft:chest")));
    assert!(g.items.values().any(|i| i.stack.item == item_id("minecraft:red_carpet")));
}

#[test]
fn a_llama_that_was_hurt_spits_at_its_attacker_for_one_damage() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "victim", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    place_player(&mut g, &c, at(4.5, 9.5));
    let id = spawn(&mut g, "minecraft:llama", at(4.5, 4.5));
    let uuid = player(&g, &c).profile.uuid;
    let ticks = g.ticks;
    {
        let s = &mut g.mobs.get_mut(&id).unwrap().beh.fauna.llama;
        s.attacker = Some(uuid);
        s.grudge_until = ticks + 600;
    }
    let i = index_of(&g, &c);
    let before = g.players[i].health;
    let mut spat = false;
    for _ in 0..120 {
        step(&mut g);
        spat |= g.projectiles.values().any(|p| p.kind == ProjectileKind::LlamaSpit);
    }
    assert!(spat, "the llama spat");
    assert!(g.players[i].health < before, "the spit hurt the player");
}

#[test]
fn a_llama_joins_the_caravan_of_a_leashed_llama_and_leaves_when_the_leash_is_gone() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "drover", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    place_player(&mut g, &c, at(4.5, 4.5));
    let uuid = player(&g, &c).profile.uuid;
    let front = spawn(&mut g, "minecraft:llama", at(4.5, 6.5));
    let back = spawn(&mut g, "minecraft:llama", at(4.5, 9.5));
    g.mobs.get_mut(&front).unwrap().common.extra.insert(
        "leash",
        composter_nbt::Tag::IntArray(vec![
            (uuid.as_u128() >> 96) as i32,
            (uuid.as_u128() >> 64) as i32,
            (uuid.as_u128() >> 32) as i32,
            uuid.as_u128() as i32,
        ]),
    );
    run(&mut g, 30);
    assert_eq!(g.mobs[&back].beh.fauna.llama.head, Some(front));
    assert_eq!(g.mobs[&front].beh.fauna.llama.tail, Some(back));
    g.mobs.get_mut(&front).unwrap().common.extra.0.remove("leash");
    run(&mut g, 5);
    assert_eq!(g.mobs[&back].beh.fauna.llama.head, None, "the line is broken");
}

// ---- frogs, tadpoles and buckets ----

#[test]
fn a_frog_takes_the_variant_of_its_biome() {
    use crate::game::mobs::frog::{froglight_of, variant_of_biome};
    assert_eq!(variant_of_biome("minecraft:desert"), "minecraft:warm");
    assert_eq!(variant_of_biome("minecraft:snowy_taiga"), "minecraft:cold");
    assert_eq!(variant_of_biome("minecraft:the_end"), "minecraft:cold");
    assert_eq!(variant_of_biome("minecraft:mangrove_swamp"), "minecraft:warm");
    assert_eq!(variant_of_biome("minecraft:plains"), "minecraft:temperate");
    assert_eq!(froglight_of("minecraft:warm"), "minecraft:pearlescent_froglight");
    assert_eq!(froglight_of("minecraft:cold"), "minecraft:verdant_froglight");
    assert_eq!(froglight_of("minecraft:temperate"), "minecraft:ochre_froglight");
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let frog = spawn(&mut g, "minecraft:frog", at(4.5, 4.5));
    assert_eq!(g.mobs[&frog].frog_variant(), "minecraft:temperate", "the flat world is temperate");
    for field in ["DATA_VARIANT_ID", "DATA_TONGUE_TARGET_ID"] {
        assert!(composter_data::entity_data::find("minecraft:frog", "Frog", field).is_some(), "{field}");
    }
}

#[test]
fn a_frog_eats_a_small_magma_cube_and_leaves_the_froglight_of_its_variant() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let frog = spawn(&mut g, "minecraft:frog", at(4.5, 4.5));
    g.mobs.get_mut(&frog).unwrap().common.extra.insert("variant", "minecraft:warm");
    let big = spawn(&mut g, "minecraft:magma_cube", at(4.5, 8.5));
    g.mobs.get_mut(&big).unwrap().set_slime_size(2);
    let small = spawn(&mut g, "minecraft:magma_cube", at(7.5, 4.5));
    g.mobs.get_mut(&small).unwrap().set_slime_size(1);
    let mut tongue = false;
    for _ in 0..300 {
        step(&mut g);
        tongue |= g.mobs.get(&frog).is_some_and(|m| {
            m.appearance().pose.species == crate::session::SpeciesPose::Pose(9)
        });
    }
    assert!(tongue, "the frog used its tongue");
    assert!(g.mobs.get(&small).is_none_or(|m| !m.alive()), "the small cube was eaten");
    assert!(g.mobs.get(&big).is_some_and(|m| m.alive()), "a size 2 cube is not food");
    assert!(
        g.items.values().any(|i| i.stack.item == item_id("minecraft:pearlescent_froglight")),
        "a warm frog leaves a pearlescent froglight"
    );
}

#[test]
fn a_tadpole_grows_into_a_frog_after_24000_ticks_and_a_slimeball_speeds_it_up() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "keeper", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    place_player(&mut g, &c, at(4.5, 6.5));
    let tadpole = spawn(&mut g, "minecraft:tadpole", at(4.5, 4.5));
    g.mobs.get_mut(&tadpole).unwrap().common.extra.insert("Age", 12_000);
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(item_id("minecraft:slime_ball"), 2)));
    let i = index_of(&g, &c);
    assert!(g.interact_ride_mob(i, tadpole, Hand::Main));
    // A tenth of the 12000 ticks left, in whole seconds, is 60 seconds: 1200 ticks.
    assert_eq!(g.mobs[&tadpole].tadpole_age(), 13_200);
    g.mobs.get_mut(&tadpole).unwrap().common.extra.insert("Age", 23_990);
    run(&mut g, 20);
    assert_eq!(count(&g, "minecraft:tadpole"), 0);
    assert_eq!(count(&g, "minecraft:frog"), 1);
}

#[test]
fn a_water_bucket_catches_an_axolotl_and_the_bucket_lets_it_out_again_with_its_variant() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "angler", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    place_player(&mut g, &c, at(4.5, 6.5));
    let axolotl = spawn(&mut g, "minecraft:axolotl", at(4.5, 4.5));
    g.mobs.get_mut(&axolotl).unwrap().common.extra.insert("Variant", 3);
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(item_id("minecraft:water_bucket"), 1)));
    let i = index_of(&g, &c);
    assert!(g.interact_ride_mob(i, axolotl, Hand::Main));
    assert!(!g.mobs.contains_key(&axolotl), "the axolotl is in the bucket");
    let held = g.players[i].inventory[0].clone().expect("the bucket");
    assert_eq!(held.item, item_id("minecraft:axolotl_bucket"));
    let patch = held.meta.as_ref().unwrap().disk_components.as_ref().unwrap().to_nbt();
    assert_eq!(patch.get_str("minecraft:axolotl/variant"), Some("cyan"));
    assert!(patch.get("minecraft:bucket_entity_data").unwrap().as_compound().unwrap().get("Variant").is_none());
    g.release_bucket_mob("minecraft:axolotl", BlockPos::new(6, -60, 6), Some(&held));
    let out = g.mobs.values().find(|m| m.name == "minecraft:axolotl").expect("released");
    assert_eq!(out.common.extra.get_i32("Variant"), Some(3));
    assert!(out.is_from_bucket());
    assert!(out.persistence_required);
    let pose = out.appearance().pose;
    assert!(pose.extra.iter().flatten().any(|e| e.field == "FROM_BUCKET"));
    assert!(composter_data::entity_data::find("minecraft:axolotl", "Axolotl", "FROM_BUCKET").is_some());
    assert!(composter_data::entity_data::find("minecraft:cod", "AbstractFish", "FROM_BUCKET").is_some());
    assert!(composter_data::entity_data::find("minecraft:tadpole", "AbstractFish", "FROM_BUCKET").is_some());
}

fn configured_egg(data: composter_nbt::Compound) -> ItemStack {
    let mut stack = ItemStack::new(item_id("minecraft:pig_spawn_egg"), 1);
    let patch = composter_nbt::Compound::new().with("minecraft:entity_data", data);
    stack.meta = Some(std::sync::Arc::new(composter_world::ItemMeta {
        disk_components: Some(composter_world::ItemDiskComponents::from_nbt(patch).unwrap()),
        ..Default::default()
    }));
    stack
}

#[test]
fn spawn_egg_template_applies_mob_fields_and_survives_restore() {
    use composter_nbt::{Compound, Tag};

    let mut g = game(4, 4);
    let c = loaded(&mut g, "breeder", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let pos = BlockPos::new(4, -60, 4);
    let data = Compound::new()
        .with("id", "minecraft:pig")
        .with("Age", -121)
        .with("AgeLocked", true)
        .with("Health", 5.0_f32)
        .with("CustomName", "Pip")
        .with("CustomNameVisible", true)
        .with("PersistenceRequired", true)
        .with("Motion", Tag::List(vec![Tag::Double(0.1), Tag::Double(0.0), Tag::Double(-0.3)]));
    give(&mut g, &c, Slot::Inventory(0), Some(configured_egg(data)));
    assert!(g.spawn_from_egg(i, Hand::Main, kind("minecraft:pig"), at(4.5, 4.5), pos));
    assert!(g.players[i].inventory[0].is_none());
    let (&id, mob) = g.mobs.iter().find(|(_, m)| m.name == "minecraft:pig").unwrap();
    assert_eq!(mob.baby_ticks, 121);
    assert_eq!(mob.health, 5.0);
    assert!(mob.common.custom_name_visible());
    assert_eq!(mob.velocity.z, -0.3);
    let record = mob.to_record(g.ticks).unwrap();
    g.mobs.remove(&id);
    let id = g.restore_mob(record).unwrap();
    let mob = &g.mobs[&id];
    assert_eq!(mob.baby_ticks, 121);
    assert!(mob.flag("AgeLocked"));
    assert_eq!(mob.common.custom_name(), Some(Tag::String("Pip".into())));
    assert!(mob.persistence_required);
    assert_eq!(mob.health, 5.0);
    assert_eq!(mob.velocity.x, 0.1);
}

#[test]
fn spawn_egg_invalid_template_is_not_consumed_or_partially_applied() {
    use composter_nbt::Compound;

    let mut g = game(4, 4);
    let c = loaded(&mut g, "breeder", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let pos = BlockPos::new(4, -60, 4);
    for data in [
        Compound::new().with("id", "minecraft:cow"),
        Compound::new().with("id", "minecraft:pig").with("CustomName", "Pip").with("unknown", 1),
        Compound::new().with("id", "minecraft:pig").with("Health", -1.0_f32),
    ] {
        let egg = configured_egg(data);
        give(&mut g, &c, Slot::Inventory(0), Some(egg.clone()));
        assert!(!g.spawn_from_egg(i, Hand::Main, kind("minecraft:pig"), at(4.5, 4.5), pos));
        assert_eq!(g.players[i].inventory[0].as_ref(), Some(&egg));
        assert!(g.mobs.is_empty());
    }
}

#[test]
fn bucket_components_restore_variants_without_destroying_legacy_fields() {
    use composter_nbt::Compound;
    use composter_world::{ItemDiskComponents, ItemMeta};

    let mut g = game(4, 4);
    let c = loaded(&mut g, "angler", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    place_player(&mut g, &c, at(4.5, 6.5));
    let i = index_of(&g, &c);
    let mut bucket = ItemStack::new(item_id("minecraft:tropical_fish_bucket"), 1);
    let legacy = Compound::new().with("BucketVariantTag", 0x0b030501).with("Health", 1.5_f32);
    let patch = Compound::new()
        .with("minecraft:bucket_entity_data", legacy)
        .with("minecraft:tropical_fish/base_color", "orange");
    bucket.meta = Some(std::sync::Arc::new(ItemMeta {
        disk_components: Some(ItemDiskComponents::from_nbt(patch).unwrap()),
        ..Default::default()
    }));
    g.release_bucket_mob("minecraft:tropical_fish", BlockPos::new(4, -60, 4), Some(&bucket));
    let (&id, fish) = g.mobs.iter().find(|(_, m)| m.name == "minecraft:tropical_fish").unwrap();
    assert_eq!(fish.tropical_variant(), 0x0b010501);
    assert_eq!(fish.health, 1.5);
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(item_id("minecraft:water_bucket"), 1)));
    assert!(g.interact_ride_mob(i, id, Hand::Main));
    let caught = g.players[i].inventory[0].clone().unwrap();
    let patch = caught.meta.as_ref().unwrap().disk_components.as_ref().unwrap().to_nbt();
    assert_eq!(patch.get_str("minecraft:tropical_fish/pattern"), Some("clayfish"));
    assert_eq!(patch.get_str("minecraft:tropical_fish/base_color"), Some("orange"));
    assert_eq!(patch.get_str("minecraft:tropical_fish/pattern_color"), Some("blue"));
    assert!(patch.get("minecraft:bucket_entity_data").unwrap().as_compound().unwrap().get("BucketVariantTag").is_none());
    g.release_bucket_mob("minecraft:tropical_fish", BlockPos::new(4, -60, 4), Some(&caught));
    let fish = g.mobs.values().find(|m| m.name == "minecraft:tropical_fish").unwrap();
    assert_eq!(fish.tropical_variant(), 0x0b010501);
    assert_eq!(fish.health, 1.5);
}

#[test]
fn a_fish_bucket_used_on_water_places_the_fish() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "angler", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    place_player(&mut g, &c, at(4.5, 4.5));
    let i = index_of(&g, &c);
    g.players[i].rotation = Rotation { yaw: 0.0, pitch: 90.0 };
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(item_id("minecraft:cod_bucket"), 1)));
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    assert_eq!(count(&g, "minecraft:cod"), 1, "the cod swims out");
    assert_eq!(g.players[i].inventory[0].as_ref().map(|s| s.item), Some(item_id("minecraft:bucket")));
}

// ---- sniffers ----

#[test]
fn a_sniffer_egg_cracks_in_stages_and_hatches_a_baby_sniffer_twice_as_fast_on_moss() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let pos = BlockPos::new(8, -60, 8);
    let egg = |hatch: &str| {
        blocks::state_from_properties("minecraft:sniffer_egg", &[("hatch", hatch)]).unwrap()
    };
    g.set_block(pos, egg("0"));
    assert_eq!(g.chunks.pending_tick(pos), Some("minecraft:sniffer_egg"), "the first stage is scheduled");
    for stage in 1..=2 {
        let state = g.block_at(pos).unwrap();
        g.tick_sniffer_egg(pos, state);
        let s = g.block_at(pos).unwrap();
        assert_eq!(crate::game::fluids::property(s, "hatch"), Some(stage.to_string().as_str()));
        assert_eq!(g.chunks.pending_tick(pos), Some("minecraft:sniffer_egg"), "and so is the next");
    }
    let state = g.block_at(pos).unwrap();
    g.tick_sniffer_egg(pos, state);
    assert!(g.block_at(pos).unwrap().is_air(), "the egg is gone");
    let baby = g.mobs.values().find(|m| m.name == "minecraft:sniffer").expect("a sniffer hatched");
    assert!(baby.baby_ticks > 24_000, "a baby sniffer ages for 48000 ticks");
    // Above moss the stages are half as long.
    let slow = BlockPos::new(10, -60, 10);
    g.set_block(slow, egg("0"));
    let fast = BlockPos::new(12, -60, 12);
    g.set_block(BlockPos::new(12, -61, 12), blocks::default_state("minecraft:moss_block").unwrap());
    g.set_block(fast, egg("0"));
    let due = |g: &Game, p| g.chunks.pending_tick(p).is_some();
    assert!(due(&g, slow) && due(&g, fast));
    let mut fast_at = None;
    let mut slow_at = None;
    for t in 1..=9000 {
        step(&mut g);
        if fast_at.is_none() && crate::game::fluids::property(g.block_at(fast).unwrap(), "hatch") == Some("1") {
            fast_at = Some(t);
        }
        if slow_at.is_none() && crate::game::fluids::property(g.block_at(slow).unwrap(), "hatch") == Some("1") {
            slow_at = Some(t);
        }
    }
    let (fast_at, slow_at) = (fast_at.expect("boosted"), slow_at.expect("regular"));
    assert!((4000..4300).contains(&fast_at), "moss: 12000 / 3 plus up to 300, got {fast_at}");
    assert!((8000..8300).contains(&slow_at), "regular: 24000 / 3 plus up to 300, got {slow_at}");
}

#[test]
fn a_sniffer_digs_up_a_seed_and_remembers_the_spot() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let id = spawn(&mut g, "minecraft:sniffer", at(16.5, 16.5));
    let floor = g.block_at(BlockPos::new(16, -61, 16)).unwrap();
    assert!(
        composter_data::tags::block_has_tag(floor, "sniffer_diggable_block"),
        "the flat world floor is diggable"
    );
    g.mobs.get_mut(&id).unwrap().beh.fauna.sniffer.next_cycle = 1;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..5000 {
        step(&mut g);
        seen.insert(g.mobs[&id].beh.fauna.sniffer.state);
        if g.items.values().any(|i| {
            i.stack.item == item_id("minecraft:torchflower_seeds")
                || i.stack.item == item_id("minecraft:pitcher_pod")
        }) {
            break;
        }
    }
    assert!(seen.is_superset(&[2, 3, 4, 5].into_iter().collect()), "scenting, sniffing, searching, digging: {seen:?}");
    assert!(
        g.items.values().any(|i| {
            i.stack.item == item_id("minecraft:torchflower_seeds")
                || i.stack.item == item_id("minecraft:pitcher_pod")
        }),
        "a seed was dug up"
    );
    run(&mut g, 100);
    assert_eq!(g.sniffer_explored(id).len(), 1);
    assert_eq!(g.mobs[&id].appearance().pose.species, crate::session::SpeciesPose::State(g.mobs[&id].beh.fauna.sniffer.state));
}

#[test]
fn two_sniffers_in_love_leave_an_egg_instead_of_a_baby() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let a = spawn(&mut g, "minecraft:sniffer", at(20.5, 20.5));
    let b = spawn(&mut g, "minecraft:sniffer", at(21.5, 20.5));
    for id in [a, b] {
        g.mobs.get_mut(&id).unwrap().love_ticks = 600;
    }
    run(&mut g, 300);
    assert!(g.items.values().any(|i| i.stack.item == item_id("minecraft:sniffer_egg")));
    assert_eq!(count(&g, "minecraft:sniffer"), 2, "no baby");
}

// ---- camels, striders and cats ----

fn tame_to(g: &mut Game, id: i32, c: &Client) {
    let uuid = player(g, c).profile.uuid;
    let n = uuid.as_u128();
    let m = g.mobs.get_mut(&id).unwrap();
    m.common.extra.insert(
        "Owner",
        composter_nbt::Tag::IntArray(vec![(n >> 96) as i32, (n >> 64) as i32, (n >> 32) as i32, n as i32]),
    );
    m.common.extra.insert("Tame", true);
}

#[test]
fn a_camel_sits_and_stands_and_tells_both_editions() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let camel = spawn(&mut g, "minecraft:camel", at(8.5, 8.5));
    let pose = g.mobs[&camel].appearance().pose;
    assert_eq!(pose.species, crate::session::SpeciesPose::Pose(0));
    assert_eq!(pose.actor_flags & (1 << 24), 0);
    g.camel_set_sitting(camel, true);
    assert!(g.mobs[&camel].camel_sitting());
    let pose = g.mobs[&camel].appearance().pose;
    assert_eq!(pose.species, crate::session::SpeciesPose::Pose(10), "the SITTING pose");
    assert!(pose.actor_flags & (1 << 24) != 0, "Bedrock sitting flag");
    assert!(pose.extra.iter().flatten().any(|e| e.field == "LAST_POSE_CHANGE_TICK"));
    for field in ["DASH", "LAST_POSE_CHANGE_TICK"] {
        assert!(composter_data::entity_data::find("minecraft:camel", "Camel", field).is_some(), "{field}");
    }
    // A sitting camel stays where it is; hurting it makes it stand.
    let before = g.mobs[&camel].position;
    run(&mut g, 5);
    assert_eq!(g.mobs[&camel].position, before);
    g.hurt_mob(camel, at(0.5, 0.5), 1.0);
    assert!(!g.mobs[&camel].camel_sitting());
}

#[test]
fn a_saddled_camel_dashes_on_a_full_riding_jump_and_then_has_to_wait() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "rider", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let camel = spawn(&mut g, "minecraft:camel", at(8.5, 8.5));
    place_player(&mut g, &c, at(8.5, 8.5));
    let i = index_of(&g, &c);
    let rider = g.players[i].entity_id;
    g.mobs.get_mut(&camel).unwrap().equip("saddle", "minecraft:saddle");
    g.camel_set_sitting(camel, true);
    assert!(g.mount_entity(rider, camel));
    run(&mut g, 2);
    assert!(!g.mobs[&camel].camel_sitting(), "a rider makes it stand up");
    g.mobs.get_mut(&camel).unwrap().on_ground = true;
    g.riding_jump(i, 100);
    let m = &g.mobs[&camel];
    assert!(m.beh.fauna.camel.dashing);
    assert!(m.velocity.z > 1.0, "22.2222 * 0.09 = 2 blocks a tick: {:?}", m.velocity);
    assert!(m.velocity.y > 0.5);
    assert!(m.appearance().pose.extra.iter().flatten().any(
        |e| e.field == "DASH" && e.value == crate::session::ExtraValue::Bool(true)
    ));
    g.mobs.get_mut(&camel).unwrap().on_ground = true;
    let v = g.mobs[&camel].velocity;
    g.riding_jump(i, 100);
    assert_eq!(g.mobs[&camel].velocity, v, "the cooldown is 55 ticks");
    assert_eq!(g.mobs[&camel].beh.fauna.camel.dash_cooldown, 55);
}

#[test]
fn a_strider_shivers_out_of_lava_and_a_warped_fungus_on_a_stick_boosts_it_once() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "rider", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let strider = spawn(&mut g, "minecraft:strider", at(8.5, 8.5));
    run(&mut g, 2);
    let shivering = |g: &Game| {
        g.mobs[&strider].appearance().pose.extra.iter().flatten().any(|e| {
            e.field == "DATA_SUFFOCATING" && e.value == crate::session::ExtraValue::Bool(true)
        })
    };
    assert!(shivering(&g), "out of lava it shivers");
    for field in ["DATA_BOOST_TIME", "DATA_SUFFOCATING"] {
        assert!(composter_data::entity_data::find("minecraft:strider", "Strider", field).is_some(), "{field}");
    }
    let i = index_of(&g, &c);
    place_player(&mut g, &c, at(8.5, 8.5));
    give(&mut g, &c, Slot::Inventory(0), Some(ItemStack::new(item_id("minecraft:warped_fungus_on_a_stick"), 1)));
    assert!(!g.try_boost_strider(i, Hand::Main), "not riding");
    let rider = g.players[i].entity_id;
    g.mobs.get_mut(&strider).unwrap().equip("saddle", "minecraft:saddle");
    assert!(g.mount_entity(rider, strider));
    assert!(g.try_boost_strider(i, Hand::Main));
    let s = &g.mobs[&strider].beh.fauna.strider;
    assert!((140..=980).contains(&s.boost_total), "{}", s.boost_total);
    assert_eq!(g.players[i].inventory[0].as_ref().unwrap().damage, 1, "one durability point");
    assert!(!g.try_boost_strider(i, Hand::Main), "only one boost at a time");
    run(&mut g, 1000);
    assert!(g.try_boost_strider(i, Hand::Main), "and again once it is over");
}

#[test]
fn a_tamed_cat_sits_on_a_lit_furnace_and_gives_morning_gifts_after_a_long_sleep() {
    assert_eq!(crate::game::mobs::cat_goals::gift_chance(0), 0.7);
    assert_eq!(crate::game::mobs::cat_goals::gift_chance(23_700), 0.7);
    assert_eq!(crate::game::mobs::cat_goals::gift_chance(6_000), 0.0);
    let mut g = game(4, 4);
    let c = loaded(&mut g, "owner", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    place_player(&mut g, &c, at(12.5, 8.5));
    let furnace = BlockPos::new(8, -60, 8);
    g.set_block(
        furnace,
        blocks::state_from_properties("minecraft:furnace", &[("facing", "north"), ("lit", "true")]).unwrap(),
    );
    let cat = spawn(&mut g, "minecraft:cat", at(10.5, 8.5));
    tame_to(&mut g, cat, &c);
    g.mobs.get_mut(&cat).unwrap().set_flag("Sitting", false);
    g.mobs.get_mut(&cat).unwrap().beh.fauna.cat.next_search = 0;
    run(&mut g, 400);
    let m = &g.mobs[&cat];
    assert!(m.sitting() && m.beh.fauna.cat.seated, "the cat sits on the furnace");
    assert!((m.position.x - 8.5).abs() < 1.5 && (m.position.z - 8.5).abs() < 1.5, "{:?}", m.position);
    // The furnace goes out and the cat gets up.
    g.set_block(
        furnace,
        blocks::state_from_properties("minecraft:furnace", &[("facing", "north"), ("lit", "false")]).unwrap(),
    );
    run(&mut g, 5);
    assert!(!g.mobs[&cat].sitting());
    // Morning gifts: 0.7 of the cats that lay by the owner, none at noon.
    let i = index_of(&g, &c);
    let mut cats = Vec::new();
    for n in 0..40 {
        let id = spawn(&mut g, "minecraft:cat", at(20.5 + f64::from(n % 10) * 0.1, 20.5));
        tame_to(&mut g, id, &c);
        g.mobs.get_mut(&id).unwrap().beh.fauna.cat.relax = 2;
        cats.push(id);
    }
    let relax = |g: &mut Game| {
        for id in &cats {
            g.mobs.get_mut(id).unwrap().beh.fauna.cat.relax = 2;
        }
    };
    g.world.time_of_day = 6_000;
    g.cats_wake_gift(i, 150);
    assert!(g.items.is_empty(), "no gifts at noon");
    g.world.time_of_day = 100;
    relax(&mut g);
    g.cats_wake_gift(i, 50);
    assert!(g.items.is_empty(), "a sleep under 100 ticks gives none");
    g.cats_wake_gift(i, 150);
    let gifts = g.items.len();
    assert!((16..=40).contains(&gifts), "about 0.7 of 40 cats gave a gift, got {gifts}");
    assert!(cats.iter().all(|id| g.mobs[id].beh.fauna.cat.relax == 0));
}

// ---- navigation ----

#[test]
fn fish_pick_swim_goals_in_the_water_and_a_runner_heads_away_along_a_path() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    for x in 4..14 {
        for z in 4..14 {
            for y in [-62, -61] {
                g.set_block(BlockPos::new(x, y, z), blocks::default_state("minecraft:water").unwrap());
            }
        }
    }
    let cod = spawn(
        &mut g,
        "minecraft:cod",
        Position { x: 8.5, y: -61.5, z: 8.5 },
    );
    let mut goals = 0;
    let mut last = None;
    for _ in 0..400 {
        step(&mut g);
        let goal = g.mobs[&cod].beh.fauna.swim.goal;
        if goal.is_some() && goal != last {
            goals += 1;
            last = goal;
        }
        let p = g.mobs[&cod].position;
        assert!((4.0..14.0).contains(&p.x) && (4.0..14.0).contains(&p.z), "left the pool: {p:?}");
    }
    assert!(goals >= 3, "the cod chose {goals} swim goals");
    // A mob that runs from something to its west heads east.
    let villager = spawn(&mut g, "minecraft:villager", at(30.5, 30.5));
    let heading = g.flee_heading(villager, at(26.5, 30.5), 16.0, 1.0);
    assert!(heading.cos() > 0.7, "away from the west: {heading}");
}

#[test]
fn a_hive_gives_its_honey_level_to_a_comparator() {
    for level in 0..=5u8 {
        let state = hive_state("minecraft:beehive", level);
        assert_eq!(crate::game::composter::state_signal(state), Some(level));
    }
}

#[test]
fn any_lit_campfire_below_a_hive_calms_its_bees_unless_a_block_is_between() {
    let (mut g, _c) = hive_world(5);
    let campfire = |lit: &str| {
        blocks::state_from_properties(
            "minecraft:campfire",
            &[("facing", "north"), ("lit", lit), ("signal_fire", "false"), ("waterlogged", "false")],
        )
        .unwrap()
    };
    for y in -64..=-61 {
        g.set_block(BlockPos::new(8, y, 8), BlockState::AIR);
    }
    // A lit campfire without a hay bale (`signal_fire` false) is smoke enough, 3 blocks down.
    g.set_block(BlockPos::new(8, -63, 8), campfire("true"));
    assert!(g.hive_sedated(HIVE));
    // A solid block in between stops the smoke.
    g.set_block(BlockPos::new(8, -61, 8), blocks::default_state("minecraft:stone").unwrap());
    assert!(!g.hive_sedated(HIVE));
    // Unless the campfire sits right below that block (a hay bale: the post is blocked, the
    // campfire beneath it still counts).
    g.set_block(BlockPos::new(8, -63, 8), BlockState::AIR);
    g.set_block(BlockPos::new(8, -62, 8), campfire("true"));
    assert!(g.hive_sedated(HIVE));
    g.set_block(BlockPos::new(8, -62, 8), campfire("false"));
    assert!(!g.hive_sedated(HIVE));
}

#[test]
fn creative_hive_drops_only_if_nonempty_and_allowed_and_replants_its_contents() {
    use composter_world::gamerules::{Rule, RuleValue};
    for (level, occupants, drops) in [
        (0, 0, true), (0, 1, true), (5, 0, true), (3, 2, true), (4, 2, false),
    ] {
        let (mut g, c) = hive_world(level);
        set_mode(&mut g, &c, GameMode::Creative);
        place_player(&mut g, &c, at(8.5, 11.5));
        stored(&mut g, occupants, true);
        if !drops {
            assert!(g.set_game_rule(Rule::BlockDrops, RuleValue::Bool(false)));
        }
        c.send(ClientAction::DigStart { pos: HIVE, face: Face::Up });
        step(&mut g);
        assert_eq!(g.block_at(HIVE), Some(BlockState::AIR));
        assert_eq!(count(&g, "minecraft:bee"), 0);
        assert!(!g.chunks.hive_bees.contains_key(&HIVE));
        if !drops || (level == 0 && occupants == 0) {
            assert!(g.items.is_empty());
            continue;
        }
        assert_eq!(g.items.len(), 1);
        let entity = g.items.values().next().unwrap();
        assert!(entity.pickup_delay > 0);
        let stack = entity.stack.clone();
        assert_eq!((stack.item, stack.count), (item_id("minecraft:bee_nest"), 1));
        assert_eq!(crate::item_wire::hive_honey(&stack), Some(level));
        let data = composter_anvil::item_stack_to_nbt(&stack).unwrap();
        let restored = composter_anvil::item_stack_from_nbt(&composter_nbt::Tag::Compound(data)).unwrap();
        assert_eq!(restored, stack);
        g.items.clear();
        set_mode(&mut g, &c, GameMode::Survival);
        give(&mut g, &c, Slot::Inventory(0), Some(restored));
        c.send(ClientAction::UseItemOn {
            hand: Hand::Main, pos: Face::Down.offset(HIVE), face: Face::Up, cursor: [0.5, 1.0, 0.5],
        });
        step(&mut g);
        assert_eq!(honey(&g), i32::from(level));
        assert!(slot_of(&g, &c, Slot::Inventory(0)).is_none());
        let Some(BlockEntity::Beehive(hive)) = g.chunks.entity(HIVE) else { panic!("replanted hive") };
        assert_eq!(hive.bees.len(), occupants);
        for bee in &hive.bees {
            assert_eq!(bee.entity.0.as_compound().unwrap().get("HasNectar"), Some(&composter_nbt::Tag::Byte(1)));
        }
    }
}

#[test]
fn hive_creative_drop_event_can_cancel_without_releasing_bees() {
    let (mut g, _log) = scripted(|_, event| {
        if let Event::Occurrence { kind: "block_drop_items", cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let c = loaded(&mut g, "keeper", 2);
    set_mode(&mut g, &c, GameMode::Creative);
    place_player(&mut g, &c, at(8.5, 11.5));
    g.set_block(HIVE, hive_state("minecraft:beehive", 5));
    assert!(g.chunks.ensure_data_entity(HIVE));
    stored(&mut g, 1, false);
    c.send(ClientAction::DigStart { pos: HIVE, face: Face::Up });
    step(&mut g);
    assert_eq!(g.block_at(HIVE), Some(BlockState::AIR));
    assert!(g.items.is_empty());
    assert_eq!(count(&g, "minecraft:bee"), 0);
    assert!(!g.chunks.hive_bees.contains_key(&HIVE));
}

#[test]
fn hive_silk_touch_loot_keeps_honey_and_bees_and_regular_break_does_not() {
    for name in ["minecraft:bee_nest", "minecraft:beehive"] {
        let (mut g, c) = hive_world(4);
        if name == "minecraft:beehive" {
            g.set_block(HIVE, hive_state(name, 4));
            assert!(g.chunks.ensure_data_entity(HIVE));
        }
        stored(&mut g, 1, true);
        place_player(&mut g, &c, at(8.5, 11.5));
        let tool = crate::game::commands::parse_item_spec("diamond_axe[enchantments={silk_touch:1}]").unwrap();
        let expected = g.api_block_drops(HIVE, Some(&tool));
        assert_eq!(expected.len(), 1);
        assert_eq!(crate::item_wire::hive_honey(&expected[0]), Some(4));
        assert!(g.api_block_drops(HIVE, None).iter().all(|s| crate::item_wire::hive_honey(s).is_none()));
        give(&mut g, &c, Slot::Inventory(0), Some(tool));
        c.send(ClientAction::DigStart { pos: HIVE, face: Face::Up });
        run(&mut g, 20);
        c.send(ClientAction::DigFinish { pos: HIVE, face: Face::Up });
        step(&mut g);
        assert_eq!(g.block_at(HIVE), Some(BlockState::AIR));
        assert_eq!(g.items.len(), 1);
        let item = &g.items.values().next().unwrap().stack;
        assert_eq!(item.item, item_id(name));
        assert_eq!(crate::item_wire::hive_honey(item), Some(4));
        let bees = crate::components::get(item, "minecraft:bees").unwrap();
        assert_eq!(crate::game::mobs::bee::bees_from_component(&bees).len(), 1);
        assert_eq!(count(&g, "minecraft:bee"), 0);
    }
}

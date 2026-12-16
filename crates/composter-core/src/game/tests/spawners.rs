//! Spawner blocks: the delay, the spawn count, the nearby limit, the player range, the
//! `spawner_blocks_work` rule, spawn eggs and the potentials.

use composter_data::blocks;
use composter_nbt::{Compound, Tag};
use composter_world::{BlockEntity, SpawnPotential, Spawner};

use super::*;
use crate::session::GameMode;

const AT: BlockPos = BlockPos::new(4, -60, 1);

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    c.drain();
    g.set_block(AT, blocks::default_state("minecraft:spawner").unwrap());
    g.chunks.ensure_data_entity(AT);
    (g, c)
}

fn spawner(g: &mut Game) -> &mut Spawner {
    match g.chunks.entity_mut(AT) {
        Some(BlockEntity::Spawner(s)) => s,
        other => panic!("no spawner: {other:?}"),
    }
}

fn data_for(id: &str) -> Compound {
    let mut entity = Compound::new();
    entity.insert("id", Tag::String(id.to_owned()));
    let mut data = Compound::new();
    data.insert("entity", Tag::Compound(entity));
    data
}

fn set_up(g: &mut Game, id: &str, count: i32) {
    let s = spawner(g);
    s.spawn_data = Some(data_for(id));
    s.spawn_count = count;
    s.delay = 0;
    s.min_delay = 5;
    s.max_delay = 5;
}

fn cows(g: &Game) -> usize {
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    g.mobs.values().filter(|m| m.kind == cow).count()
}

#[test]
fn a_spawner_spawns_after_its_delay_and_restarts_it() {
    let (mut g, _c) = world();
    set_up(&mut g, "minecraft:cow", 2);
    spawner(&mut g).delay = 3;
    step(&mut g);
    step(&mut g);
    assert_eq!(cows(&g), 0, "still counting down");
    for _ in 0..3 {
        step(&mut g);
    }
    assert!(cows(&g) >= 1, "spawned: {}", cows(&g));
    assert!(cows(&g) <= 2);
    assert!(spawner(&mut g).delay > 0, "the delay restarted");
}

#[test]
fn the_nearby_limit_stops_spawning() {
    let (mut g, _c) = world();
    set_up(&mut g, "minecraft:cow", 4);
    spawner(&mut g).max_nearby_entities = 1;
    for _ in 0..40 {
        step(&mut g);
    }
    assert_eq!(cows(&g), 1);
}

#[test]
fn a_spawner_needs_a_player_in_range() {
    let (mut g, _c) = world();
    set_up(&mut g, "minecraft:cow", 1);
    spawner(&mut g).required_player_range = 2;
    for _ in 0..10 {
        step(&mut g);
    }
    assert_eq!(cows(&g), 0, "the player is farther than 2 blocks");
    assert_eq!(spawner(&mut g).delay, 0, "the delay did not move");
    spawner(&mut g).required_player_range = 64;
    for _ in 0..3 {
        step(&mut g);
    }
    assert!(cows(&g) >= 1);
}

#[test]
fn the_spawner_blocks_work_rule_pauses_spawners() {
    let (mut g, mut c) = world();
    set_up(&mut g, "minecraft:cow", 1);
    g.run_core_command(CommandSource::Console, "gamerule spawner_blocks_work false");
    for _ in 0..10 {
        step(&mut g);
    }
    assert_eq!(cows(&g), 0);
    assert!(!c.drain().iter().any(is_delay_reset));
    g.run_core_command(CommandSource::Console, "gamerule spawner_blocks_work true");
    for _ in 0..3 {
        step(&mut g);
    }
    assert!(cows(&g) >= 1);
    assert!(c.drain().iter().any(is_delay_reset));
}

fn is_delay_reset(update: &ViewUpdate) -> bool {
    matches!(update, ViewUpdate::BlockEvent { pos, kind: 1, data: 0, .. } if *pos == AT)
}

#[test]
fn an_unconfigured_spawner_stays_empty() {
    let (mut g, mut c) = world();
    spawner(&mut g).delay = 0;
    step(&mut g);
    assert_eq!(spawner(&mut g).entity_id(), None);
    assert!(c.drain().iter().any(|update| matches!(update,
        ViewUpdate::BlockEntity { pos, entity, .. }
            if *pos == AT && matches!(entity.as_ref(), BlockEntity::Spawner(s) if s.entity_id().is_none())
    )));
}

#[test]
fn spawner_delay_events_only_reach_nearby_java_players() {
    let (mut g, mut nearby) = world();
    let mut distant = loaded(&mut g, "bob", 2);
    let mut bedrock = loaded(&mut g, "carol", 2);
    player_mut(&mut g, &bedrock).profile.edition = crate::session::Edition::Bedrock;
    player_mut(&mut g, &distant).position = Position {
        x: f64::from(AT.x) + 64.0,
        y: f64::from(AT.y),
        z: f64::from(AT.z),
    };
    set_up(&mut g, "minecraft:cow", 0);
    spawner(&mut g).delay = -1;
    step(&mut g);
    assert!(!nearby.drain().iter().any(is_delay_reset));
    step(&mut g);
    assert_eq!(
        nearby.drain().iter().filter(|update| is_delay_reset(update)).count(),
        1
    );
    assert!(!distant.drain().iter().any(is_delay_reset));
    assert!(!bedrock.drain().iter().any(is_delay_reset));
}

#[test]
fn potentials_pick_the_next_spawn_data() {
    let (mut g, _c) = world();
    set_up(&mut g, "minecraft:cow", 1);
    spawner(&mut g).spawn_potentials = vec![SpawnPotential {
        weight: 1,
        data: data_for("minecraft:sheep"),
    }];
    spawner(&mut g).spawn_data = None;
    spawner(&mut g).delay = -1;
    for _ in 0..30 {
        step(&mut g);
    }
    assert_eq!(spawner(&mut g).entity_id(), Some("minecraft:sheep"));
    let sheep = composter_data::entities::id("minecraft:sheep").unwrap();
    assert!(g.mobs.values().any(|m| m.kind == sheep));
}

fn use_egg(g: &mut Game, c: &mut Client, count: u8) {
    let name = player(g, c).profile.name.clone();
    CoreApi::set_op(g, c.uuid, &name, true);
    give(
        g,
        c,
        Slot::Inventory(0),
        Some(stack("minecraft:cow_spawn_egg", count)),
    );
    c.drain();
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: AT,
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    step(g);
}

#[test]
fn a_spawn_egg_sets_the_spawner_and_is_used_up_even_in_creative() {
    let (mut g, mut c) = world();
    set_mode(&mut g, &c, GameMode::Creative);
    use_egg(&mut g, &mut c, 2);
    assert_eq!(spawner(&mut g).entity_id(), Some("minecraft:cow"));
    assert_eq!(
        player(&g, &c).inventory[0],
        Some(stack("minecraft:cow_spawn_egg", 1))
    );
}

#[test]
fn a_spawn_egg_does_nothing_while_spawner_blocks_are_off() {
    let (mut g, mut c) = world();
    g.run_core_command(CommandSource::Console, "gamerule spawner_blocks_work false");
    use_egg(&mut g, &mut c, 1);
    assert_ne!(spawner(&mut g).entity_id(), Some("minecraft:cow"));
    assert_eq!(
        player(&g, &c).inventory[0],
        Some(stack("minecraft:cow_spawn_egg", 1))
    );
}

#[test]
fn a_spawner_event_can_remove_the_spawned_mob() {
    use crate::extension::Event;
    let (mut g, _c) = world();
    set_up(&mut g, "minecraft:cow", 1);
    let (ext, log) = script(|_, event| {
        if let Event::SpawnerSpawn { spawner, cancelled, .. } = event {
            assert_eq!(*spawner, AT);
            *cancelled = true;
        }
    });
    g.set_extension(Some(Box::new(ext)));
    g.start_extension();
    for _ in 0..10 {
        step(&mut g);
    }
    assert!(count(&log, "spawner_spawn") >= 1);
    assert_eq!(cows(&g), 0);
}

fn configured_entity(name: &str) -> Compound {
    Compound::new()
        .with("id", Tag::string(name))
        .with("Pos", Tag::List(vec![Tag::Float(6.5), Tag::Float(-60.0), Tag::Float(1.5)]))
        .with("NoAI", Tag::Byte(1))
}

#[test]
fn a_spawner_loads_entity_fields_before_publishing_and_preserves_them_on_save() {
    let (mut g, mut c) = world();
    set_up(&mut g, "minecraft:cow", 1);
    let hat = Compound::new().with("id", Tag::string("minecraft:iron_helmet")).with("count", 1);
    let entity = configured_entity("cow")
        .with("Age", -1200)
        .with("PersistenceRequired", Tag::Byte(1))
        .with("CanPickUpLoot", Tag::Byte(1))
        .with("CustomName", Tag::string("Sprout"))
        .with("CustomNameVisible", Tag::Byte(1))
        .with("Health", Tag::Float(4.5))
        .with("equipment", Tag::Compound(Compound::new().with("head", Tag::Compound(hat))));
    spawner(&mut g).spawn_data = Some(Compound::new().with("entity", Tag::Compound(entity)));
    c.drain();
    g.tick_spawners();
    let mob = g.mobs.values().find(|m| m.name() == "minecraft:cow").unwrap();
    assert_eq!(mob.position, Position { x: 6.5, y: -60.0, z: 1.5 });
    assert_eq!(mob.health, 4.5);
    assert!(mob.no_ai() && mob.persistence_required && mob.can_pick_up_loot);
    assert_eq!(mob.baby_ticks, 1200);
    assert_eq!(mob.equipment("head"), Some("minecraft:iron_helmet"));
    assert_eq!(mob.appearance().custom_name, Some(Tag::string("Sprout")));
    assert!(mob.appearance().name_visible);
    let raw = composter_anvil::entity_to_nbt(&mob.to_record(g.ticks).unwrap());
    assert_eq!(raw.get_i32("Age"), Some(-1200));
    assert!(matches!(raw.get("NoAI"), Some(Tag::Byte(1))));
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::LevelEvent { kind: 2004, pos: AT, data: 0 })));
}

#[test]
fn a_cart_spawner_rolls_equipment_and_uses_full_health_when_unspecified() {
    let (mut g, _c) = world();
    let cart = g.spawn_vehicle("minecraft:spawner_minecart", Position { x: 3.5, y: -60.0, z: 3.5 }, 0.0).unwrap();
    let entity = configured_entity("minecraft:zombie").with("IsBaby", Tag::Byte(1));
    let gear = Compound::new().with("loot_table", Tag::string("minecraft:equipment/trial_chamber_melee"));
    // A regular zombie cannot spawn in open daylight without an override.
    let data = Compound::new()
        .with("entity", Tag::Compound(entity))
        .with("equipment", Tag::Compound(gear))
        .with("custom_spawn_rules", Tag::Compound(Compound::new()));
    let s = g.vehicles.get_mut(&cart).unwrap().spawner.as_mut().unwrap();
    s.spawn_data = Some(data);
    s.spawn_count = 1;
    s.delay = 0;
    g.tick_spawner_cart(cart);
    let mob = g.mobs.values().find(|m| m.name() == "minecraft:zombie").unwrap();
    assert!(mob.baby_ticks > 0 && mob.no_ai());
    assert_eq!(mob.health, mob.attributes.health);
    assert!(!mob.persistence_required);
    assert!(mob.equipment("mainhand").is_some());
}

#[test]
fn a_cancelled_configured_spawn_emits_no_success_effects() {
    use crate::extension::Event;
    let (mut g, mut c) = world();
    set_up(&mut g, "minecraft:cow", 1);
    let entity = configured_entity("minecraft:cow").with("Health", Tag::Float(3.25));
    spawner(&mut g).spawn_data = Some(Compound::new().with("entity", Tag::Compound(entity)));
    let (ext, log) = script(|api, event| {
        if let Event::MobSpawn { entity_id, reason, cancelled, .. } = event {
            assert_eq!(*reason, Some("SPAWNER"));
            let snapshot = api.world_entities().into_iter().find(|e| e.entity_id == *entity_id).unwrap();
            assert_eq!(snapshot.health.unwrap().0, 3.25);
            *cancelled = true;
        }
    });
    g.set_extension(Some(Box::new(ext)));
    g.start_extension();
    c.drain();
    g.tick_spawners();
    assert_eq!(count(&log, "spawner_spawn"), 0);
    assert_eq!(cows(&g), 0);
    assert!(spawner(&mut g).delay > 0);
    assert!(!c.drain().iter().any(|u| matches!(u, ViewUpdate::LevelEvent { kind: 2004, .. })));
}

#[test]
fn a_repeat_of_a_configured_uuid_does_not_duplicate_the_mob() {
    let (mut g, _c) = world();
    set_up(&mut g, "minecraft:cow", 2);
    let entity = configured_entity("minecraft:cow").with("UUID", Tag::IntArray(vec![1, 2, 3, 4]));
    spawner(&mut g).spawn_data = Some(Compound::new().with("entity", Tag::Compound(entity)));
    g.tick_spawners();
    assert_eq!(cows(&g), 1);
    assert_eq!(spawner(&mut g).delay, 5);
}

#[test]
fn spawner_equipment_chances_are_slot_specific_and_obey_mob_drops() {
    use composter_world::gamerules::Rule;
    for (setting, by_player, drops, expect_drop) in [
        (Tag::Float(0.0), true, true, false),
        (Tag::Float(1.0), false, true, false),
        (Tag::Float(1.0), true, true, true),
        (Tag::Float(2.0), false, false, false),
        (Tag::Compound(Compound::new().with("mainhand", Tag::Float(2.0))), false, true, true),
    ] {
        let (mut g, _c) = world();
        g.world.rules.set_flag(Rule::MobDrops, drops);
        set_up(&mut g, "minecraft:cow", 1);
        let gear = Compound::new()
            .with("loot_table", Tag::string("minecraft:equipment/trial_chamber_melee"))
            .with("slot_drop_chances", setting);
        let data = Compound::new()
            .with("entity", Tag::Compound(configured_entity("minecraft:cow")))
            .with("equipment", Tag::Compound(gear));
        spawner(&mut g).spawn_data = Some(data);
        g.tick_spawners();
        let id = *g.mobs.iter().find(|(_, m)| m.name() == "minecraft:cow").unwrap().0;
        let before = g.mobs[&id].equipment_stack("mainhand").unwrap();
        assert!(g.kill_mob_looting(id, by_player, 3));
        let dropped = g.items.values().find(|item| item.stack.item == before.item);
        assert_eq!(dropped.is_some(), expect_drop);
        if let Some(item) = dropped {
            if by_player {
                assert!(item.stack.damage > 0);
            } else {
                assert_eq!(item.stack, before, "preserved gear retains its original damage and components");
            }
        }
    }
}

#[test]
fn a_configured_spawner_obeys_light_limits_before_applying_its_data() {
    let (mut g, _c) = world();
    set_up(&mut g, "minecraft:cow", 1);
    let rules = Compound::new().with("block_light_limit", Tag::Int(15));
    let data = Compound::new()
        .with("entity", Tag::Compound(configured_entity("minecraft:cow")))
        .with("custom_spawn_rules", Tag::Compound(rules));
    spawner(&mut g).spawn_data = Some(data);
    g.tick_spawners();
    assert_eq!(cows(&g), 0);
    assert_eq!(spawner(&mut g).delay, 0);
}

#[test]
fn a_daylight_cart_needs_a_custom_rule_to_spawn_a_zombie() {
    let (mut g, _c) = world();
    let cart = g.spawn_vehicle("minecraft:spawner_minecart", Position { x: 3.5, y: -60.0, z: 3.5 }, 0.0).unwrap();
    let mut data = Compound::new().with("entity", Tag::Compound(configured_entity("minecraft:zombie")));
    let s = g.vehicles.get_mut(&cart).unwrap().spawner.as_mut().unwrap();
    s.spawn_data = Some(data.clone());
    s.spawn_count = 1;
    s.delay = 0;
    for _ in 0..25 {
        g.tick_spawner_cart(cart);
    }
    let zombies = |g: &Game| g.mobs.values().filter(|m| m.name() == "minecraft:zombie").count();
    assert_eq!(zombies(&g), 0);
    assert_eq!(g.vehicles[&cart].spawner.as_ref().unwrap().delay, 0);
    data.insert("custom_spawn_rules", Tag::Compound(Compound::new()));
    g.vehicles.get_mut(&cart).unwrap().spawner.as_mut().unwrap().spawn_data = Some(data);
    g.world.difficulty = composter_world::Difficulty::Peaceful;
    g.tick_spawner_cart(cart);
    assert_eq!(zombies(&g), 0);
    g.world.difficulty = composter_world::Difficulty::Normal;
    g.tick_spawner_cart(cart);
    assert_eq!(zombies(&g), 1);
}

#[test]
fn a_spawner_checks_animal_floor_tags_and_custom_rules_do_not_bypass_obstruction() {
    let (mut g, _c) = world();
    let cell = BlockPos::new(6, -60, 1);
    let floor = BlockPos::new(6, -61, 1);
    assert!(g.spawner_placement("minecraft:cow", cell));
    assert!(g.set_block(floor, blocks::default_state("minecraft:sand").unwrap()));
    assert!(!g.spawner_placement("minecraft:cow", cell));
    assert!(g.spawner_placement("minecraft:rabbit", cell));
    set_up(&mut g, "minecraft:cow", 1);
    let mut data = Compound::new().with("entity", Tag::Compound(configured_entity("minecraft:cow")));
    spawner(&mut g).spawn_data = Some(data.clone());
    g.tick_spawners();
    assert_eq!(cows(&g), 0);
    data.insert("custom_spawn_rules", Tag::Compound(Compound::new()));
    spawner(&mut g).spawn_data = Some(data);
    assert!(g.set_block(cell, blocks::default_state("minecraft:water").unwrap()));
    g.tick_spawners();
    assert_eq!(cows(&g), 0);
    assert!(g.set_block(cell, blocks::default_state("minecraft:stone").unwrap()));
    g.tick_spawners();
    assert_eq!(cows(&g), 0);
    assert!(g.set_block(cell, BlockState::AIR));
    g.tick_spawners();
    assert_eq!(cows(&g), 1);
}

#[test]
fn spawner_darkness_uses_block_light_and_omits_natural_sky_and_slime_chunk_checks() {
    let (mut g, _c) = world();
    let cell = BlockPos::new(8, -63, 8);
    assert!(g.set_block(cell, BlockState::AIR));
    assert_eq!(g.light_levels(cell), Some((0, 0)));
    for kind in ["zombie", "skeleton", "husk", "stray", "drowned", "slime"] {
        assert!(g.spawner_placement(kind, cell), "{kind} in a dark pocket");
    }
    assert!(!g.spawner_placement("cow", cell));
    assert!(g.set_block(BlockPos::new(9, -63, 8), blocks::default_state("minecraft:glowstone").unwrap()));
    for kind in ["zombie", "skeleton", "husk", "stray", "drowned", "pillager"] {
        assert!(!g.spawner_placement(kind, cell), "{kind} next to glowstone");
    }
    assert!(g.spawner_placement("slime", cell));
    g.world.difficulty = composter_world::Difficulty::Peaceful;
    assert!(!g.spawner_placement("slime", cell));
}

#[test]
fn spawner_surface_fish_and_nautilus_obey_sea_level_depth_and_neighboring_water() {
    // The default flat fixture has its sea level one block above the world minimum.
    struct SeaWorld;
    impl composter_world::ChunkGenerator for SeaWorld {
        fn generate(&self, pos: composter_world::ChunkPos) -> composter_world::Chunk {
            composter_world::FlatGenerator.generate(pos)
        }

        fn is_flat(&self) -> bool {
            true
        }

        fn sea_level(&self) -> i32 {
            63
        }
    }
    let mut g = game_with(
        config(4, 4),
        Arc::new(SeaWorld),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let _c = loaded(&mut g, "fish", 2);
    let sea = g.generator.sea_level();
    let water = blocks::default_state("minecraft:water").unwrap();
    for dy in -27..=1 {
        let cell = BlockPos::new(8, sea + dy, 8);
        if g.block_at(cell) != Some(water) {
            assert!(g.set_block(cell, water));
        }
    }
    for depth in [0, 4, 5, 13, 14, 25, 26] {
        let cell = BlockPos::new(8, sea - depth, 8);
        assert_eq!(g.spawner_placement("cod", cell), depth <= 13);
        assert_eq!(g.spawner_placement("nautilus", cell), (5..=25).contains(&depth));
    }
    let candidate = BlockPos::new(8, sea - 6, 8);
    assert!(g.set_block(BlockPos::new(8, sea - 5, 8), BlockState::AIR));
    assert!(!g.spawner_placement("cod", candidate));
    assert!(!g.spawner_placement("nautilus", candidate));
}

#[test]
fn a_spawner_checks_the_population_cap_before_the_mobs_walk_target() {
    let (mut g, _c) = world();
    set_up(&mut g, "minecraft:blaze", 1);
    let data = Compound::new().with("entity", Tag::Compound(configured_entity("minecraft:blaze")));
    spawner(&mut g).spawn_data = Some(data);
    // Blaze has no placement darkness requirement, but its walk target rejects full daylight.
    g.tick_spawners();
    assert!(g.mobs.values().all(|m| m.name() != "minecraft:blaze"));
    assert_eq!(spawner(&mut g).delay, 0);
    spawner(&mut g).max_nearby_entities = 0;
    g.tick_spawners();
    assert_eq!(spawner(&mut g).delay, 5);
}

fn with_riders(mut entity: Compound, children: Vec<Compound>) -> Compound {
    entity.insert("Passengers", Tag::List(children.into_iter().map(Tag::Compound).collect()));
    entity
}

fn passenger_tree() -> Compound {
    let mut top = configured_entity("pig").with("Health", Tag::Float(3.0));
    top.insert("Pos", Tag::List(vec![Tag::Double(1.0e9); 3]));
    let branch = with_riders(configured_entity("chicken"), vec![top]);
    let leaf = Compound::new().with("id", Tag::string("minecraft:sheep"));
    with_riders(configured_entity("cow"), vec![branch, leaf])
}

fn install_tree(g: &mut Game, root: Compound) {
    set_up(g, "minecraft:cow", 1);
    spawner(g).spawn_data = Some(Compound::new().with("entity", Tag::Compound(root)));
}

fn no_spawn_group(g: &Game, c: &mut Client, start: i32) {
    for id in start..g.next_entity_id {
        assert!(!g.mobs.contains_key(&id), "orphan {id}");
        assert!(g.rides.vehicle(id).is_none() && g.rides.riders(id).is_empty());
    }
    assert!(!c.drain().iter().any(|u| matches!(u, ViewUpdate::LevelEvent { kind: 2004, .. })));
}

#[test]
fn a_spawner_publishes_a_mounted_tree_once_and_round_trips_it_through_anvil() {
    use crate::extension::Event;
    let (mut g, mut c) = world();
    let (ext, log) = script(|_, event| {
        if let Event::MobSpawn { reason, .. } = event {
            assert_eq!(*reason, Some("SPAWNER"));
        }
    });
    g.set_extension(Some(Box::new(ext)));
    g.start_extension();
    install_tree(&mut g, passenger_tree());
    c.drain();
    g.tick_spawners();
    assert_eq!(count(&log, "mob_spawn"), 4);
    assert_eq!(count(&log, "spawner_spawn"), 1);
    assert_eq!(c.drain().iter().filter(|u| matches!(u, ViewUpdate::LevelEvent { kind: 2004, .. })).count(), 1);
    let root = *g.mobs.iter().find(|(_, m)| m.name() == "minecraft:cow").unwrap().0;
    let check = |g: &Game, root| {
        let [a, b] = *g.rides.riders(root) else { panic!("expected two siblings") };
        let [top] = *g.rides.riders(a) else { panic!("expected a grandchild") };
        assert_eq!(g.mobs[&a].name(), "minecraft:chicken");
        assert_eq!(g.mobs[&b].name(), "minecraft:sheep");
        assert_eq!(g.mobs[&top].name(), "minecraft:pig");
        assert_eq!(g.mobs[&top].health, 3.0);
        assert!(g.mobs[&top].position.x.abs() < 12.0, "stale passenger Pos leaked");
        assert_eq!(g.rides.vehicle(top), Some(a));
        assert_eq!(g.rides.vehicle(a), Some(root));
        [root, a, b, top].map(|id| g.mobs[&id].uuid)
    };
    let uuids = check(&g, root);
    let raw = composter_anvil::entity_to_nbt(&g.record_with_riders(root).unwrap());
    g.remove_with_riders(root);
    assert!(g.mobs.values().all(|m| !uuids.contains(&m.uuid)));
    let restored = g.restore_mob(composter_anvil::entity_from_nbt(&raw)).unwrap();
    assert_eq!(check(&g, restored), uuids);
    assert_eq!(count(&log, "mob_spawn"), 4, "restore does not republish the spawn");
}

#[test]
fn a_spawner_rejects_duplicate_or_live_passenger_uuids_before_any_hooks() {
    let (mut g, mut c) = world();
    let (ext, log) = script(|_, _| {});
    g.set_extension(Some(Box::new(ext)));
    g.start_extension();
    let duplicate = Tag::IntArray(vec![1, 2, 3, 4]);
    let player = Tag::IntArray(crate::game::mobs::pets::uuid_to_ints(c.uuid));
    let pig = configured_entity("pig").with("UUID", duplicate.clone());
    for tree in [
        with_riders(configured_entity("cow").with("UUID", duplicate), vec![pig.clone()]),
        with_riders(configured_entity("cow"), vec![pig.clone(), pig]),
        with_riders(configured_entity("cow"), vec![configured_entity("sheep").with("UUID", player)]),
    ] {
        install_tree(&mut g, tree);
        let start = g.next_entity_id;
        g.tick_spawners();
        no_spawn_group(&g, &mut c, start);
        assert_eq!(count(&log, "mob_spawn") + count(&log, "spawner_spawn"), 0);
        assert_eq!(spawner(&mut g).delay, 5);
    }
}

#[test]
fn cancelling_the_root_a_rider_or_the_spawner_discards_the_entire_group() {
    use crate::extension::Event;
    for veto in [1, 2, 3, 5] {
        let (mut g, mut c) = world();
        let mut calls = 0;
        let (ext, log) = script(move |_, event| {
            if let Event::MobSpawn { cancelled, .. } | Event::SpawnerSpawn { cancelled, .. } = event {
                calls += 1;
                *cancelled = calls == veto;
            }
        });
        g.set_extension(Some(Box::new(ext)));
        g.start_extension();
        install_tree(&mut g, passenger_tree());
        let start = g.next_entity_id;
        c.drain();
        g.tick_spawners();
        assert_eq!(count(&log, "mob_spawn"), veto.min(4));
        assert_eq!(count(&log, "spawner_spawn"), usize::from(veto == 5));
        no_spawn_group(&g, &mut c, start);
    }
}

#[test]
fn a_spawner_limits_passenger_trees_and_rejects_non_mob_branches_as_a_unit() {
    let (mut g, mut c) = world();
    let (ext, log) = script(|_, _| {});
    g.set_extension(Some(Box::new(ext)));
    g.start_extension();
    let mut chain = configured_entity("pig");
    for _ in 1..16 {
        chain = with_riders(configured_entity("cow"), vec![chain]);
    }
    let leaf = Compound::new().with("id", Tag::string("pig"));
    for bad in [
        with_riders(configured_entity("cow"), vec![chain.clone()]),
        with_riders(configured_entity("cow"), vec![leaf; 256]),
        with_riders(configured_entity("cow"), vec![configured_entity("minecart")]),
        configured_entity("cow").with("Passengers", Tag::List(vec![Tag::Int(1)])),
    ] {
        install_tree(&mut g, bad);
        let start = g.next_entity_id;
        g.tick_spawners();
        no_spawn_group(&g, &mut c, start);
        assert_eq!(count(&log, "mob_spawn") + count(&log, "spawner_spawn"), 0);
        assert_eq!(g.next_entity_id, start, "invalid shape must fail before staging");
    }
    // Exactly sixteen levels fit the existing ride registry's ancestor walk.
    install_tree(&mut g, chain);
    g.tick_spawners();
    assert_eq!(count(&log, "mob_spawn"), 16);
    assert_eq!(count(&log, "spawner_spawn"), 1);
}

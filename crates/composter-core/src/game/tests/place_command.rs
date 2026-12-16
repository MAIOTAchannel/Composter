//! `/place feature|jigsaw|structure|template`: parsing, the vanilla feedback and how the
//! generator's writes reach the live world.

use std::sync::Mutex;

use composter_world::{
    BlockPos, BlockState, Chunk, ChunkGenerator, ChunkPos, FlatGenerator, PlaceError, PlaceOutput,
    PlaceRequest, PlaceWorld,
};

use super::*;

/// A generator whose placements are scripted: it records what it was asked and answers with
/// `answer`.
type Asked = (PlaceRequest, (i32, i32, i32));

struct State {
    asked: Mutex<Vec<Asked>>,
    answer: Mutex<Result<PlaceOutput, PlaceError>>,
}

struct Scripted(Arc<State>);

impl State {
    fn new(answer: Result<PlaceOutput, PlaceError>) -> Arc<Self> {
        Arc::new(Self { asked: Mutex::new(Vec::new()), answer: Mutex::new(answer) })
    }

    fn last(&self) -> Asked {
        self.asked.lock().unwrap().last().cloned().expect("a placement was asked for")
    }
}

impl ChunkGenerator for Scripted {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        FlatGenerator.generate(pos)
    }

    fn sea_level(&self) -> i32 {
        -63
    }

    fn is_flat(&self) -> bool {
        true
    }

    fn place(
        &self,
        request: &PlaceRequest,
        pos: (i32, i32, i32),
        _seed: i64,
        world: &dyn PlaceWorld,
    ) -> Result<PlaceOutput, PlaceError> {
        // The generator sees the live blocks: the flat world's surface is stone at y = -61.
        assert!(world.is_loaded(pos.0 >> 4, pos.2 >> 4));
        assert!(world.block(pos.0, -64, pos.2).is_some());
        assert!(world.biome(pos.0, -64, pos.2).is_some());
        self.0.asked.lock().unwrap().push((request.clone(), pos));
        self.0.answer.lock().unwrap().clone()
    }
}

fn world(answer: Result<PlaceOutput, PlaceError>) -> (Game, Arc<State>) {
    let script = State::new(answer);
    let g = game_with(
        config(4, 4),
        Arc::new(Scripted(script.clone())),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    (g, script)
}

fn op_client(g: &mut Game, name: &str) -> Client {
    let mut c = loaded(g, name, 2);
    CoreApi::set_op(g, c.uuid, name, true);
    c.drain();
    c
}

fn said(g: &mut Game, c: &mut Client, line: &str) -> Vec<String> {
    c.drain();
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
    messages(&c.drain())
}

fn stone() -> u32 {
    composter_data::blocks::default_state("minecraft:stone").unwrap().0
}

fn output(blocks: &[((i32, i32, i32), u32)]) -> PlaceOutput {
    PlaceOutput { blocks: blocks.to_vec(), ..Default::default() }
}

#[test]
fn a_feature_is_placed_at_the_given_position_and_the_blocks_are_written() {
    let (mut g, script) = world(Ok(output(&[((3, 70, 3), stone()), ((3, 71, 3), stone())])));
    let mut a = op_client(&mut g, "admin");
    let said = said(&mut g, &mut a, "place feature oak 3 70 3");
    assert_eq!(said, ["Placed \"minecraft:oak\" at 3, 70, 3"]);
    assert_eq!(script.last(), (PlaceRequest::Feature { id: "minecraft:oak".into() }, (3, 70, 3)));
    assert_eq!(g.block_at(BlockPos::new(3, 70, 3)), Some(BlockState(stone())));
    assert_eq!(g.block_at(BlockPos::new(3, 71, 3)), Some(BlockState(stone())));
}

#[test]
fn command_template_mobs_get_fresh_uuids_and_require_loaded_targets() {
    use composter_nbt::{Compound, Tag};
    let bird = |cx| composter_world::TemplateMob::new(Compound::new().with("id", "minecraft:chicken")
        .with("Pos", Tag::List(vec![Tag::Double(f64::from(cx * 16) + 2.25), Tag::Double(72.0), Tag::Double(1.5)]))
        .with("variant", "minecraft:warm").with("CustomName", "Garden").with("NoAI", Tag::Byte(1)),
        ChunkPos { x: cx, z: 0 }, -64, 384).unwrap();
    let mut answer = output(&[((1, 70, 2), stone())]);
    answer.template_mobs = vec![bird(0), bird(2000)];
    let (mut g, script) = world(Ok(answer.clone()));
    let mut a = op_client(&mut g, "admin");
    let cmd = "place structure igloo 2 70 2";
    assert_eq!(said(&mut g, &mut a, cmd), ["That position is not loaded"]);
    assert!(g.block_at(BlockPos::new(1, 70, 2)).unwrap().is_air());
    assert!(!g.chunks.is_loaded(ChunkPos { x: 2000, z: 0 }));
    answer.template_mobs.pop();
    *script.answer.lock().unwrap() = Ok(answer);
    for _ in 0..2 {
        said(&mut g, &mut a, cmd);
    }
    let birds: Vec<_> = g.mobs.values().filter_map(|m| m.to_record(g.ticks))
        .filter(|r| r.common.extra.get_str("CustomName") == Some("Garden")).collect();
    assert_eq!(birds.len(), 2);
    assert_ne!(birds[0].uuid, birds[1].uuid);
    for bird in birds {
        let nbt = composter_anvil::entity_to_nbt(&bird);
        assert_eq!(nbt.get_str("variant"), Some("minecraft:warm"));
        assert_eq!(nbt.get("NoAI"), Some(&Tag::Byte(1)));
        assert_eq!(nbt.get("Health"), Some(&Tag::Float(4.0)));
    }
}

#[test]
fn structure_biomes_edit_loaded_quarts_and_send_one_update() {
    let mut answer = output(&[]);
    answer.biomes = vec![
        ((0, 68, 0), "minecraft:desert".into()),
        ((4, 68, 0), "minecraft:badlands".into()),
        ((8, 68, 0), "minecraft:missing".into()),
        ((9, 68, 0), "minecraft:forest".into()),
        ((0, 320, 0), "minecraft:desert".into()),
        ((32000, 68, 0), "minecraft:desert".into()),
    ];
    let (mut g, _) = world(Ok(answer));
    let mut a = op_client(&mut g, "admin");
    let untouched = CoreApi::biome_at(&mut g, BlockPos::new(8, 68, 0));
    a.drain();
    a.send(ClientAction::Command("place structure igloo 2 70 2".into()));
    step(&mut g);
    let updates = a.drain();
    assert_eq!(updates.iter().filter(|u| matches!(u, ViewUpdate::ChunkBiomes(_))).count(), 1);
    assert_eq!(CoreApi::biome_at(&mut g, BlockPos::new(3, 71, 3)).as_deref(), Some("minecraft:desert"));
    assert_eq!(CoreApi::biome_at(&mut g, BlockPos::new(4, 68, 0)).as_deref(), Some("minecraft:badlands"));
    assert_eq!(CoreApi::biome_at(&mut g, BlockPos::new(8, 68, 0)), untouched);
    assert!(!g.chunks.is_loaded(ChunkPos { x: 2000, z: 0 }));
}

#[test]
fn without_a_position_the_executor_is_used() {
    let (mut g, script) = world(Ok(output(&[])));
    let mut a = op_client(&mut g, "admin");
    let at = player(&g, &a).position;
    let (x, y, z) = (at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32);
    let said = said(&mut g, &mut a, "place structure minecraft:igloo");
    assert_eq!(said, [format!("Generated structure \"minecraft:igloo\" at {x}, {y}, {z}")]);
    assert_eq!(script.last().1, (x, y, z));
}

#[test]
fn feedback_follows_the_kind_of_placement() {
    let (mut g, script) = world(Ok(output(&[])));
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "place jigsaw minecraft:village/plains/town_centers minecraft:bottom 4 1 70 2"),
        ["Generated jigsaw at 1, 70, 2"]
    );
    assert_eq!(
        script.last(),
        (
            PlaceRequest::Jigsaw {
                pool: "minecraft:village/plains/town_centers".into(),
                target: "minecraft:bottom".into(),
                max_depth: 4,
                keep_jigsaws: false,
            },
            (1, 70, 2)
        )
    );
    assert_eq!(
        said(&mut g, &mut a, "place template igloo/top 0 70 0"),
        ["Loaded template \"minecraft:igloo/top\" at 0, 70, 0"]
    );
}

#[test]
fn template_arguments_reach_the_generator() {
    let (mut g, script) = world(Ok(output(&[])));
    let mut a = op_client(&mut g, "admin");
    said(&mut g, &mut a, "place template minecraft:igloo/top 0 70 0 clockwise_90 left_right 0.5 12 strict");
    assert_eq!(
        script.last().0,
        PlaceRequest::Template {
            name: "minecraft:igloo/top".into(),
            rotation: "CLOCKWISE_90".into(),
            mirror: "LEFT_RIGHT".into(),
            integrity: 0.5,
            seed: 12,
            strict: true,
        }
    );
    said(&mut g, &mut a, "place template minecraft:igloo/top 0 70 0");
    assert_eq!(
        script.last().0,
        PlaceRequest::Template {
            name: "minecraft:igloo/top".into(),
            rotation: "NONE".into(),
            mirror: "NONE".into(),
            integrity: 1.0,
            seed: 0,
            strict: false,
        }
    );
}

#[test]
fn bad_arguments_and_unloaded_positions_are_refused_before_placing() {
    let (mut g, script) = world(Ok(output(&[])));
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "place feature oak 20000 70 0"),
        ["That position is not loaded"]
    );
    assert_eq!(
        said(&mut g, &mut a, "place jigsaw minecraft:p minecraft:t 21"),
        ["Integer must not be more than 20, found 21"]
    );
    assert_eq!(
        said(&mut g, &mut a, "place template igloo/top 0 70 0 sideways"),
        ["Invalid rotation"]
    );
    assert_eq!(
        said(&mut g, &mut a, "place template igloo/top 0 70 0 none none 1.5"),
        ["Float must not be more than 1.0: found 1.5", "...none none 1.5<--[HERE]"]
    );
    assert!(said(&mut g, &mut a, "place feature").first().is_some_and(|m| m.contains("incomplete")));
    assert!(script.asked.lock().unwrap().is_empty());
}

#[test]
fn generator_failures_use_the_vanilla_messages() {
    let (mut g, script) = world(Err(PlaceError::Failed));
    let mut a = op_client(&mut g, "admin");
    assert_eq!(said(&mut g, &mut a, "place feature oak 0 70 0"), ["Failed to place feature"]);
    assert_eq!(said(&mut g, &mut a, "place structure igloo 0 70 0"), ["Failed to place structure"]);
    assert_eq!(
        said(&mut g, &mut a, "place jigsaw minecraft:p minecraft:t 3 0 70 0"),
        ["Failed to generate jigsaw"]
    );
    assert_eq!(said(&mut g, &mut a, "place template igloo/top 0 70 0"), ["Failed to place template"]);
    *script.answer.lock().unwrap() = Err(PlaceError::Unknown("minecraft:nope".into()));
    assert_eq!(
        said(&mut g, &mut a, "place template nope 0 70 0"),
        ["There is no template with ID \"minecraft:nope\""]
    );
    *script.answer.lock().unwrap() = Err(PlaceError::NotLoaded);
    assert_eq!(said(&mut g, &mut a, "place feature oak 0 70 0"), ["That position is not loaded"]);
}

#[test]
fn a_generator_that_cannot_place_fails_like_a_failed_placement() {
    let mut g = game_with(
        config(4, 4),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let mut a = op_client(&mut g, "admin");
    assert_eq!(said(&mut g, &mut a, "place feature oak 0 70 0"), ["Failed to place feature"]);
}

fn container_entry(id: &str, slot: i8) -> composter_nbt::Compound {
    use composter_nbt::{Compound, Tag};
    Compound::new()
        .with("id", id)
        .with("components", Compound::new())
        .with("CustomName", "Treasure")
        .with("PublicBukkitValues", Compound::new().with("probe:level", 8i32))
        .with("lock", Compound::new().with("items", "minecraft:stick"))
        .with("Items", Tag::List(vec![Tag::Compound(
            Compound::new().with("Slot", Tag::Byte(slot)).with("id", "minecraft:book").with("count", 3i32)
        )]))
}

#[test]
fn vanilla_mansion_templates_keep_their_fixed_items_and_enchantment() {
    use composter_worldgen::vanilla::{generator::VanillaGenerator, structure::template};
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the mansion templates");
        return;
    }
    let (mut g, _) = world(Ok(output(&[])));
    let mut a = op_client(&mut g, "admin");
    // Keep the already-loaded flat chunks as a controlled placement surface.
    g.generator = Arc::new(VanillaGenerator::new("overworld", 19));
    for (room, pos, slot, id) in [
        ("1x1_b5", BlockPos::new(6, 71, 6), 8, "minecraft:allium"),
        ("1x2_a6", BlockPos::new(2, 71, 8), 10, "minecraft:iron_axe"),
    ] {
        let result = said(&mut g, &mut a, &format!("place template woodland_mansion/{room} 0 70 0"));
        assert!(result.iter().any(|s| s.contains("Loaded template")), "{result:?}");
        let (items, _) = g.chunks.container(pos).expect("vanilla template chest");
        let stack = items[slot].as_ref().expect("fixed vanilla slot");
        assert_eq!(composter_data::items::name(stack.item), Some(id));
        if id == "minecraft:iron_axe" {
            let nbt = composter_anvil::item_stack_to_nbt(stack).unwrap();
            let components = nbt.get("components").unwrap().as_compound().unwrap();
            let enchants = components.get("minecraft:enchantments").unwrap().as_compound().unwrap();
            assert_eq!(enchants.get_i32("minecraft:efficiency"), Some(1));
        }
    }
}

#[test]
fn placed_containers_keep_items_name_and_plugin_metadata_on_disk() {
    use composter_world::{BlockEntity, ChunkStorage};
    let mut answer = output(&[]);
    for (x, id) in [(1, "minecraft:chest"), (3, "minecraft:trapped_chest"), (5, "minecraft:barrel")] {
        let at = (x, 70, 2);
        answer.blocks.push((at, composter_data::blocks::default_state(id).unwrap().0));
        answer.block_entities.push((at, container_entry(id, 26)));
    }
    let (mut g, _) = world(Ok(answer));
    let mut a = op_client(&mut g, "admin");
    said(&mut g, &mut a, "place structure minecraft:igloo 2 70 2");
    let chunk_pos = ChunkPos { x: 0, z: 0 };
    let dir = std::env::temp_dir().join(format!("composter-place-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&dir).unwrap();
    {
        let mut disk = composter_anvil::AnvilStorage::open(&dir).unwrap();
        disk.save(g.chunks.get(chunk_pos).unwrap()).unwrap();
        disk.flush().unwrap();
    }
    let loaded = composter_anvil::AnvilStorage::open(&dir).unwrap().load(chunk_pos).unwrap().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    for x in [1, 3, 5] {
        let at = BlockPos::new(x, 70, 2);
        let entity = g.chunks.entity(at).expect("container");
        assert_eq!(loaded.block_entity(at), Some(entity));
        let BlockEntity::Container { items, custom_name, metadata, loot_table } = entity else { panic!() };
        assert_eq!(custom_name.as_deref(), Some("Treasure"));
        assert!(loot_table.is_none());
        assert_eq!(items[26].as_ref().unwrap().count, 3);
        assert_eq!(composter_data::items::name(items[26].as_ref().unwrap().item), Some("minecraft:book"));
        let raw = metadata.tags();
        assert_eq!(raw.get("PublicBukkitValues").unwrap().as_compound().unwrap().get_i32("probe:level"), Some(8));
        assert_eq!(raw.get("lock").unwrap().as_compound().unwrap().get_str("items"), Some("minecraft:stick"));
    }
}

#[test]
fn an_invalid_late_container_never_commits_earlier_blocks_or_metadata() {
    let id = "minecraft:barrel";
    let barrel = composter_data::blocks::default_state(id).unwrap();
    let at = BlockPos::new(1, 70, 2);
    let (mut g, script) = world(Ok(output(&[])));
    let mut a = op_client(&mut g, "admin");
    g.set_block(at, barrel);
    assert!(g.chunks.ensure_container(at));
    let book = composter_world::ItemStack::new(composter_data::items::id("minecraft:book").unwrap(), 9);
    g.chunks.container_mut(at).unwrap().0[4] = Some(book);
    let original = g.chunks.entity(at).cloned();
    for bad in [
        container_entry("minecraft:furnace", 2),
        container_entry(id, 27),
        container_entry(id, 1).with("x", 123i32),
        container_entry(id, 1).with("PublicBukkitValues", "not a compound"),
        container_entry(id, 1).with("Unsupported", 1i32),
        container_entry(id, 1).with("LootTable", "not valid"),
        container_entry(id, 1).with("Items", composter_nbt::Tag::List(vec![composter_nbt::Tag::Compound(
            composter_nbt::Compound::new().with("Slot", composter_nbt::Tag::Byte(0)).with("id", "minecraft:book").with("count", 65i32)
        )])),
    ] {
        let mut answer = output(&[((1, 70, 2), barrel.0), ((2, 70, 2), stone()), ((3, 70, 2), barrel.0)]);
        answer.block_entities = vec![((1, 70, 2), container_entry(id, 0)), ((3, 70, 2), bad)];
        *script.answer.lock().unwrap() = Ok(answer);
        assert_eq!(said(&mut g, &mut a, "place template igloo/top 1 70 2"), ["Invalid structure container data"]);
        assert_eq!(g.chunks.entity(at), original.as_ref());
        assert!(g.block_at(BlockPos::new(2, 70, 2)).unwrap().is_air());
        assert!(g.block_at(BlockPos::new(3, 70, 2)).unwrap().is_air());
    }
    // Without tile NBT, no barrier is placed and an unchanged block keeps its inventory.
    let mut answer = output(&[((1, 70, 2), barrel.0)]);
    *script.answer.lock().unwrap() = Ok(answer.clone());
    said(&mut g, &mut a, "place template igloo/top 1 70 2");
    assert_eq!(g.chunks.entity(at), original.as_ref());
    // Explicit NBT initializes a new inventory even for a same-state replacement.
    let old_id = g.block_container_id(at).unwrap();
    answer.block_entities.push(((1, 70, 2), container_entry(id, 0)));
    *script.answer.lock().unwrap() = Ok(answer);
    said(&mut g, &mut a, "place template igloo/top 1 70 2");
    assert_ne!(g.block_container_id(at), Some(old_id));
    let (slots, name) = g.chunks.container(at).unwrap();
    assert_eq!(name, Some("Treasure"));
    assert!(slots[4].is_none());
    assert_eq!(slots[0].as_ref().unwrap().count, 3);
}

#[test]
fn placed_containers_get_their_loot_table() {
    let chest = composter_data::blocks::default_state("minecraft:chest").unwrap().0;
    let mut nbt = container_entry("minecraft:chest", 1);
    nbt.insert("LootTable", "minecraft:chests/simple_dungeon");
    nbt.insert("LootTableSeed", 99i64);
    let (mut g, _) = world(Ok(PlaceOutput {
        blocks: vec![((2, 70, 2), chest)],
        block_entities: vec![((2, 70, 2), nbt)],
        ..Default::default()
    }));
    let mut a = op_client(&mut g, "admin");
    said(&mut g, &mut a, "place structure minecraft:igloo 2 70 2");
    assert_eq!(g.block_at(BlockPos::new(2, 70, 2)), Some(BlockState(chest)));
    match g.chunks.entity(BlockPos::new(2, 70, 2)) {
        Some(composter_world::BlockEntity::Container { items, custom_name, loot_table, .. }) => {
            assert_eq!(custom_name.as_deref(), Some("Treasure"));
            assert!(items.iter().all(Option::is_none), "loot table must suppress fixed items");
            assert_eq!(loot_table.as_ref(), Some(&("minecraft:chests/simple_dungeon".to_owned(), 99)));
        }
        other => panic!("expected a container, found {other:?}"),
    }
}

#[test]
fn only_operators_may_place() {
    let (mut g, script) = world(Ok(output(&[])));
    let mut c = loaded(&mut g, "visitor", 2);
    c.drain();
    let said = said(&mut g, &mut c, "place feature oak 0 70 0");
    assert!(!said.is_empty());
    assert!(script.asked.lock().unwrap().is_empty());
}

#[test]
fn the_api_places_a_feature_like_the_command() {
    let (mut g, script) = world(Ok(output(&[((3, 70, 3), stone()), ((3, 71, 3), stone())])));
    let _client = op_client(&mut g, "admin");
    assert!(CoreApi::place_feature(&mut g, BlockPos::new(3, 70, 3), "oak", 7));
    assert_eq!(script.last(), (PlaceRequest::Feature { id: "minecraft:oak".into() }, (3, 70, 3)));
    assert_eq!(g.block_at(BlockPos::new(3, 71, 3)), Some(BlockState(stone())));
    // An unknown feature or an unloaded area places nothing.
    *script.answer.lock().unwrap() = Err(PlaceError::Unknown("minecraft:nope".into()));
    assert!(!CoreApi::place_feature(&mut g, BlockPos::new(3, 70, 3), "nope", 0));
    assert!(!CoreApi::place_feature(&mut g, BlockPos::new(9999, 70, 9999), "oak", 0));
}
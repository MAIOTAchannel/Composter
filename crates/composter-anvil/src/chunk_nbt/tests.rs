//! Saving over chunks that were written by a vanilla server.

use composter_nbt::{Compound, Limits, Tag, read_named, write_named};
use composter_world::{BlockState, ChunkPos, ChunkStorage, StorageError};

use super::{DATA_VERSION, pack};
use crate::AnvilStorage;

const MIN_SECTION_Y: i32 = composter_world::WORLD_MIN_Y / 16;

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("composter-anvil-vanilla-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const POS: ChunkPos = ChunkPos { x: 2, z: -3 };
/// Local coordinates (x, y, z) of the chest, of the barrel and of a plain stone block.
const CHEST: (i32, i32, i32) = (1, 2, 3);
const BARREL: (i32, i32, i32) = (4, 2, 4);

fn state(name: &str) -> Tag {
    Tag::string(name)
}

fn block_entity(id: &str, at: (i32, i32, i32)) -> Tag {
    Tag::Compound(
        Compound::new()
            .with("id", id)
            .with("x", POS.x * 16 + at.0)
            .with("y", at.1)
            .with("z", POS.z * 16 + at.2)
            .with("keepPacked", false),
    )
}

/// A chunk as a vanilla server would store it: a chest and a barrel (with block entities) in
/// section Y=0, plus ticks, structure data and fields this crate does not model.
/// `extra`: an additional palette entry placed at local (7, 2, 7).
fn vanilla_root(extra: Option<Tag>) -> Compound {
    let mut palette = vec![
        state("minecraft:air"),
        state("minecraft:chest"),
        state("minecraft:barrel"),
    ];
    let mut ids = vec![0usize; 4096];
    let index = |(x, y, z): (i32, i32, i32)| ((y * 16 + z) * 16 + x) as usize;
    ids[index(CHEST)] = 1;
    ids[index(BARREL)] = 2;
    if let Some(extra) = extra {
        palette.push(extra);
        ids[index((7, 2, 7))] = 3;
    }
    let bits = 4;
    let mut sections = Vec::new();
    for y in MIN_SECTION_Y..MIN_SECTION_Y + 24 {
        let mut section = Compound::new().with("Y", y as i8).with(
            "biomes",
            Compound::new().with("palette", Tag::List(vec![state("minecraft:plains")])),
        );
        if y == 0 {
            section.insert(
                "block_states",
                Compound::new()
                    .with("palette", super::list_tag(palette.clone()))
                    .with("data", Tag::LongArray(pack(&ids, bits))),
            );
            section.insert("modded_light_hint", 99i32);
        } else {
            section.insert(
                "block_states",
                Compound::new().with("palette", Tag::List(vec![state("minecraft:air")])),
            );
        }
        sections.push(Tag::Compound(section));
    }
    let mut post = vec![Tag::List(Vec::new()); 24];
    post[4] = Tag::List(vec![Tag::Short(0x1234)]);
    Compound::new()
        .with("DataVersion", DATA_VERSION)
        .with("xPos", POS.x)
        .with("yPos", MIN_SECTION_Y)
        .with("zPos", POS.z)
        .with("LastUpdate", 777i64)
        .with("InhabitedTime", 12_345i64)
        .with("Status", "minecraft:full")
        .with("sections", Tag::List(sections))
        .with(
            "block_entities",
            Tag::List(vec![
                block_entity("minecraft:chest", CHEST),
                block_entity("minecraft:barrel", BARREL),
            ]),
        )
        .with(
            "block_ticks",
            Tag::List(vec![Tag::Compound(
                Compound::new()
                    .with("i", "minecraft:chest")
                    .with("p", 0i32)
                    .with("t", 5i32)
                    .with("x", POS.x * 16 + CHEST.0)
                    .with("y", CHEST.1)
                    .with("z", POS.z * 16 + CHEST.2),
            )]),
        )
        .with(
            "fluid_ticks",
            Tag::List(vec![Tag::Compound(
                Compound::new().with("i", "minecraft:water").with("t", 1i32),
            )]),
        )
        .with("PostProcessing", Tag::List(post))
        .with(
            "structures",
            Compound::new()
                .with(
                    "starts",
                    Compound::new().with(
                        "minecraft:village_plains",
                        Compound::new().with("id", "minecraft:village_plains"),
                    ),
                )
                .with("References", Compound::new()),
        )
        .with("blending_data", Compound::new().with("min_section", -4i32))
}

fn put_root(storage: &mut AnvilStorage, root: &Compound) {
    let mut bytes = Vec::new();
    write_named("", &Tag::Compound(root.clone()), &mut bytes).unwrap();
    storage
        .region(POS, true)
        .unwrap()
        .unwrap()
        .write(POS, &bytes, false)
        .unwrap();
}

fn raw(storage: &mut AnvilStorage) -> (Vec<u8>, Compound) {
    let bytes = storage
        .region(POS, true)
        .unwrap()
        .unwrap()
        .read(POS)
        .unwrap()
        .unwrap();
    let mut input = bytes.as_slice();
    let (_, Tag::Compound(root)) = read_named(&mut input, Limits::default()).unwrap() else {
        panic!("not a compound");
    };
    (bytes, root)
}

fn list<'a>(root: &'a Compound, key: &str) -> &'a [Tag] {
    match root.get(key) {
        Some(Tag::List(l)) => l,
        other => panic!("{key} is {other:?}"),
    }
}

fn entity_ids(root: &Compound) -> Vec<String> {
    list(root, "block_entities")
        .iter()
        .map(|t| t.as_compound().unwrap().get_str("id").unwrap().to_string())
        .collect()
}

#[test]
fn vanilla_circuit_ticks_keep_priority_delay_and_unrelated_ticks_when_rewritten() {
    let dir = TempDir::new("circuit-ticks");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut root = vanilla_root(Some(state("minecraft:observer")));
    let unrelated = list(&root, "block_ticks")[0].clone();
    let observer = Compound::new()
        .with("i", "minecraft:observer")
        .with("x", POS.x * 16 + 7)
        .with("y", 2i32)
        .with("z", POS.z * 16 + 7)
        .with("t", -2i32)
        .with("p", -1i32);
    root.insert(
        "block_ticks",
        Tag::List(vec![unrelated.clone(), Tag::Compound(observer)]),
    );
    put_root(&mut storage, &root);
    let mut chunk = storage.load(POS).unwrap().unwrap();
    assert_eq!(chunk.block_ticks.len(), 1);
    let tick = &mut chunk.block_ticks[0];
    assert_eq!((tick.delay, tick.priority, tick.order), (-2, -1, 1));
    tick.delay = 117;
    tick.order = 923;
    storage.save(&chunk).unwrap();
    let (_, saved) = raw(&mut storage);
    let ticks = list(&saved, "block_ticks");
    assert_eq!(ticks[0], unrelated);
    let updated = ticks[1].as_compound().unwrap();
    assert_eq!(updated.get_i32("t"), Some(117));
    assert_eq!(updated.get_i32("p"), Some(-1));
    assert_eq!(updated.get("mcs:order"), Some(&Tag::Long(923)));
    assert_eq!(
        storage.load(POS).unwrap().unwrap().block_ticks,
        chunk.block_ticks
    );
    chunk.block_ticks.clear();
    storage.save(&chunk).unwrap();
    assert_eq!(list(&raw(&mut storage).1, "block_ticks"), [unrelated]);
}

#[test]
fn unmodelled_data_is_carried_over_and_stale_block_entities_dropped() {
    let dir = TempDir::new("carry");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    put_root(&mut storage, &vanilla_root(None));

    let mut chunk = storage.load(POS).unwrap().unwrap();
    assert_eq!(
        chunk.get_block(CHEST.0 as usize, CHEST.1, CHEST.2 as usize),
        composter_data::blocks::default_state("minecraft:chest").unwrap()
    );
    // Break the barrel; leave the chest alone.
    assert!(chunk.set_block(
        BARREL.0 as usize,
        BARREL.1,
        BARREL.2 as usize,
        BlockState::AIR
    ));
    storage.save(&chunk).unwrap();

    let (_, root) = raw(&mut storage);
    assert_eq!(root.get("InhabitedTime"), Some(&Tag::Long(12_345)));
    assert_eq!(list(&root, "block_ticks").len(), 1);
    assert_eq!(list(&root, "fluid_ticks").len(), 1);
    assert_eq!(
        list(&root, "PostProcessing")[4],
        Tag::List(vec![Tag::Short(0x1234)])
    );
    let structures = root.get("structures").unwrap().as_compound().unwrap();
    let starts = structures.get("starts").unwrap().as_compound().unwrap();
    assert!(starts.get("minecraft:village_plains").is_some());
    assert!(root.get("blending_data").is_some());
    assert_eq!(root.get_i32("DataVersion"), Some(DATA_VERSION));
    // Per-section field of an unchanged section survives.
    let section0 = list(&root, "sections")
        .iter()
        .filter_map(Tag::as_compound)
        .find(|c| c.get("Y") == Some(&Tag::Byte(0)))
        .unwrap();
    assert_eq!(section0.get_i32("modded_light_hint"), Some(99));
    // The chest block is unchanged, the barrel was broken.
    assert_eq!(entity_ids(&root), ["minecraft:chest"]);

    // The saved chunk reads back with the edit and the chest.
    let again = storage.load(POS).unwrap().unwrap();
    assert!(
        again
            .get_block(BARREL.0 as usize, BARREL.1, BARREL.2 as usize)
            .is_air()
    );
    assert!(
        !again
            .get_block(CHEST.0 as usize, CHEST.1, CHEST.2 as usize)
            .is_air()
    );
}

#[test]
fn unchanged_chunk_keeps_every_block_entity() {
    let dir = TempDir::new("keep");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    put_root(&mut storage, &vanilla_root(None));
    let chunk = storage.load(POS).unwrap().unwrap();
    storage.save(&chunk).unwrap();
    let (_, root) = raw(&mut storage);
    assert_eq!(entity_ids(&root), ["minecraft:chest", "minecraft:barrel"]);
    // Replacing a block by another state also drops the entity.
    let mut chunk = chunk;
    chunk.set_block(
        CHEST.0 as usize,
        CHEST.1,
        CHEST.2 as usize,
        composter_data::blocks::default_state("minecraft:stone").unwrap(),
    );
    storage.save(&chunk).unwrap();
    let (_, root) = raw(&mut storage);
    assert_eq!(entity_ids(&root), ["minecraft:barrel"]);
}

#[test]
fn chunks_with_unrepresentable_blocks_load_but_are_never_saved() {
    let unknown_block = state("minecraft:not_a_real_block");
    let unknown_property = Tag::Compound(
        Compound::new()
            .with("id", "minecraft:chest")
            .with("properties", Compound::new().with("facing", "sideways")),
    );
    for (tag, extra) in [("block", unknown_block), ("property", unknown_property)] {
        let dir = TempDir::new(&format!("unsupported-{tag}"));
        let mut storage = AnvilStorage::open(&dir.0).unwrap();
        put_root(&mut storage, &vanilla_root(Some(extra)));
        let (before, _) = raw(&mut storage);

        let mut chunk = storage.load(POS).unwrap().expect("viewable");
        assert!(
            chunk
                .get_block(CHEST.0 as usize, CHEST.1, CHEST.2 as usize)
                .0
                != 0
        );
        chunk.set_block(
            0,
            0,
            0,
            composter_data::blocks::default_state("minecraft:stone").unwrap(),
        );
        assert!(
            matches!(storage.save(&chunk), Err(StorageError::Unsupported { .. })),
            "{tag}"
        );
        // A second attempt fails the same way, and the bytes on disk are untouched.
        assert!(matches!(
            storage.save(&chunk),
            Err(StorageError::Unsupported { .. })
        ));
        let (after, _) = raw(&mut storage);
        assert_eq!(before, after, "{tag}");
        // One warning per chunk: reloading does not add the chunk twice.
        storage.load(POS).unwrap();
        assert_eq!(storage.warned_unsupported.len(), 1);
    }
}

#[test]
fn a_chunk_from_a_newer_version_is_not_overwritten() {
    let dir = TempDir::new("newer");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut root = vanilla_root(None);
    root.insert("DataVersion", DATA_VERSION + 1);
    put_root(&mut storage, &root);
    let chunk = composter_world::Chunk::new(POS, "minecraft:plains");
    assert!(matches!(
        storage.save(&chunk),
        Err(StorageError::Unsupported { .. })
    ));
}

// ---- container block entities ---------------------------------------------------------

use composter_world::{BlockEntity, BlockPos, ItemStack};

fn chest_pos() -> BlockPos {
    BlockPos::new(POS.x * 16 + CHEST.0, CHEST.1, POS.z * 16 + CHEST.2)
}

fn barrel_pos() -> BlockPos {
    BlockPos::new(POS.x * 16 + BARREL.0, BARREL.1, POS.z * 16 + BARREL.2)
}

fn stack(name: &str, count: u8) -> ItemStack {
    ItemStack::new(composter_data::items::id(name).unwrap(), count)
}

fn slot_item(slot: i8, id: &str, count: i32) -> Tag {
    Tag::Compound(
        Compound::new()
            .with("Slot", slot)
            .with("id", id)
            .with("count", count),
    )
}

/// `vanilla_root` with the given block entities instead of the default pair.
fn root_with(entities: Vec<Compound>) -> Compound {
    let mut root = vanilla_root(None);
    root.insert(
        "block_entities",
        Tag::List(entities.into_iter().map(Tag::Compound).collect()),
    );
    root
}

fn chest_entity() -> Compound {
    block_entity("minecraft:chest", CHEST)
        .as_compound()
        .unwrap()
        .clone()
}

fn entity_at<'a>(root: &'a Compound, id: &str) -> Option<&'a Compound> {
    list(root, "block_entities")
        .iter()
        .filter_map(Tag::as_compound)
        .find(|c| c.get_str("id") == Some(id))
}

#[test]
fn vanilla_moving_piston_resumes_saved_progress_and_preserves_unknown_payloads() {
    let dir = TempDir::new("moving-piston");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let name = |c: &composter_world::Chunk| composter_data::blocks::name(c.get_block(7, 2, 7)).unwrap();
    for (carried, progress, extra) in [
        ("minecraft:oak_stairs", 0.5, None),
        ("mod:unknown", 0.5, None),
        ("minecraft:oak_stairs", 0.25, None),
        (
            "minecraft:oak_stairs",
            0.5,
            Some(("mod:payload", Tag::Long(123))),
        ),
        (
            "minecraft:oak_stairs",
            0.5,
            Some(("mcs:base", Tag::IntArray(vec![42, 2]))),
        ),
        (
            "minecraft:oak_stairs",
            0.5,
            Some(("mcs:base", Tag::IntArray(vec![i32::MIN, 2, i32::MAX]))),
        ),
    ] {
        let mut root = vanilla_root(Some(state("minecraft:moving_piston")));
        let mut moving = block_entity("minecraft:piston", (7, 2, 7))
            .as_compound()
            .unwrap()
            .clone();
        let wet = Compound::new()
            .with("facing", "west")
            .with("waterlogged", "true");
        moving.insert(
            "blockState",
            Compound::new().with("id", carried).with("properties", wet),
        );
        moving.insert("progress", progress as f32);
        moving.insert("facing", 2i8);
        moving.insert("extending", true);
        moving.insert("source", false);
        if let Some((key, tag)) = &extra {
            moving.insert(*key, tag.clone());
        }
        root.insert(
            "block_entities",
            Tag::List(vec![Tag::Compound(moving.clone())]),
        );
        put_root(&mut storage, &root);
        let chunk = storage.load(POS).unwrap().unwrap();
        storage.save(&chunk).unwrap();
        let (_, saved) = raw(&mut storage);
        let reloaded = storage.load(POS).unwrap().unwrap();
        if carried == "minecraft:oak_stairs" && progress == 0.5 && extra.is_none() {
            assert_eq!(reloaded.moving_pistons, chunk.moving_pistons);
            let motion = &reloaded.moving_pistons[0];
            assert_eq!(motion.step, 1);
            assert_eq!(motion.base, None);
            assert_eq!(motion.facing, composter_world::Face::North);
            assert!(motion.extending && !motion.source);
            assert!(
                composter_data::blocks::properties(motion.state).any(|p| p == ("waterlogged", "true"))
            );
            let be = entity_at(&saved, "minecraft:piston").unwrap();
            assert_eq!(be.get("progress"), Some(&Tag::Float(0.5)));
            assert_eq!(be.get("facing"), Some(&Tag::Byte(2)));
            assert_eq!(name(&reloaded), carried);
            let props: Vec<_> = composter_data::blocks::properties(reloaded.get_block(7, 2, 7)).collect();
            assert!(
                props.contains(&("facing", "west")) && props.contains(&("waterlogged", "false"))
            );
        } else {
            assert!(reloaded.moving_pistons.is_empty());
            assert_eq!(name(&reloaded), "minecraft:moving_piston");
            assert_eq!(entity_at(&saved, "minecraft:piston"), Some(&moving));
        }
    }
}

#[test]
fn piston_source_states_order_and_retirement_survive_anvil_saves() {
    use composter_world::{BlockPos, Chunk, Face, PistonMotion};
    let dir = TempDir::new("piston-sources");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut chunk = Chunk::new(POS, "minecraft:plains");
    for (x, name, extending, source, step, order) in [
        (7, "minecraft:piston_head", true, true, 0, 42),
        (8, "minecraft:sticky_piston", false, true, 1, 31),
        (9, "minecraft:stone", false, false, 2, 27),
    ] {
        let props = match name {
            "minecraft:piston_head" => vec![("type", "sticky"), ("facing", "east")],
            "minecraft:sticky_piston" => vec![("facing", "east")],
            _ => vec![],
        };
        let state = composter_data::blocks::state_from_properties(name, &props).unwrap();
        chunk.set_block(x, 2, 7, state);
        chunk.moving_pistons.push(PistonMotion {
            pos: BlockPos::new(POS.x * 16 + x as i32, 2, POS.z * 16 + 7),
            facing: Face::East,
            base: Some(BlockPos::new(
                POS.x * 16 + if extending { 6 } else { 8 },
                2,
                POS.z * 16 + 7,
            )),
            state,
            extending,
            source,
            step,
            current_step: (step + 1).min(2),
            order,
        });
    }
    storage.save(&chunk).unwrap();
    let (_, mut disk) = raw(&mut storage);
    assert_eq!(list(&disk, "block_entities").len(), 3);
    let mut loaded = storage.load(POS).unwrap().unwrap();
    chunk.moving_pistons.sort_by_key(|motion| motion.order);
    for motion in &mut chunk.moving_pistons {
        motion.current_step = motion.step;
    }
    assert_eq!(loaded.moving_pistons, chunk.moving_pistons);
    // Inspect the stored section independently, with the BE decoding path disabled.
    disk.insert("block_entities", Tag::List(vec![]));
    put_root(&mut storage, &disk);
    let raw_blocks = storage.load(POS).unwrap().unwrap();
    for x in [7, 8, 9] {
        let state = raw_blocks.get_block(x, 2, 7);
        assert_eq!(
            composter_data::blocks::name(state),
            Some("minecraft:moving_piston")
        );
        assert!(composter_data::blocks::properties(state).any(|p| p == ("facing", "east")));
        assert!(
            composter_data::blocks::properties(state)
                .any(|p| p == ("type", if x == 9 { "normal" } else { "sticky" }))
        );
    }
    storage.save(&loaded).unwrap();
    loaded.moving_pistons.clear();
    storage.save(&loaded).unwrap();
    assert!(list(&raw(&mut storage).1, "block_entities").is_empty());
    assert_eq!(
        storage.load(POS).unwrap().unwrap().get_block(8, 2, 7),
        chunk.get_block(8, 2, 7)
    );
}

#[test]
fn filled_and_empty_shulker_box_entities_round_trip_in_place() {
    let dir = TempDir::new("piston-shulker");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let pos = composter_world::BlockPos::new(POS.x * 16 + 7, 2, POS.z * 16 + 7);
    for filled in [true, false] {
        let mut root = vanilla_root(Some(state("minecraft:shulker_box")));
        let mut shulker = block_entity("minecraft:shulker_box", (7, 2, 7))
            .as_compound()
            .unwrap()
            .clone();
        let items = if filled {
            vec![slot_item(0, "minecraft:diamond", 12)]
        } else {
            Vec::new()
        };
        shulker.insert("Items", Tag::List(items));
        root.insert(
            "block_entities",
            Tag::List(vec![Tag::Compound(shulker.clone())]),
        );
        put_root(&mut storage, &root);
        let chunk = storage.load(POS).unwrap().unwrap();
        let (slots, _) = container(&chunk, pos);
        assert_eq!(slots.len(), 27);
        assert_eq!(slots[0], filled.then(|| stack("minecraft:diamond", 12)));
        storage.save(&chunk).unwrap();
        assert_eq!(
            entity_at(&raw(&mut storage).1, "minecraft:shulker_box"),
            Some(&shulker)
        );
    }
}

#[test]
fn unreadable_shulker_box_entities_keep_their_raw_nbt() {
    let dir = TempDir::new("opaque-shulker");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let pos = BlockPos::new(POS.x * 16 + 7, 2, POS.z * 16 + 7);
    for (key, payload) in [
        (
            "LootTable",
            Tag::String("minecraft:chests/end_city_treasure".into()),
        ),
        (
            "Items",
            Tag::List(vec![slot_item(4, "minecraft:not_an_item", 1)]),
        ),
    ] {
        let mut root = vanilla_root(Some(state("minecraft:shulker_box")));
        let mut shulker = block_entity("minecraft:shulker_box", (7, 2, 7))
            .as_compound()
            .unwrap()
            .clone();
        shulker.insert(key, payload);
        root.insert(
            "block_entities",
            Tag::List(vec![Tag::Compound(shulker.clone())]),
        );
        put_root(&mut storage, &root);
        let chunk = storage.load(POS).unwrap().unwrap();
        assert_eq!(chunk.block_entity(pos), Some(&BlockEntity::Opaque));
        storage.save(&chunk).unwrap();
        assert_eq!(
            entity_at(&raw(&mut storage).1, "minecraft:shulker_box"),
            Some(&shulker)
        );
    }
}

fn container(chunk: &composter_world::Chunk, pos: BlockPos) -> (Vec<Option<ItemStack>>, Option<String>) {
    match chunk.block_entity(pos) {
        Some(BlockEntity::Container { items, custom_name, .. }) => (items.clone(), custom_name.clone()),
        _ => panic!("expected container at {pos:?}"),
    }
}

#[test]
fn vanilla_containers_are_loaded_from_items_and_custom_name() {
    let dir = TempDir::new("be-load");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut chest = chest_entity();
    chest.insert(
        "Items",
        Tag::List(vec![
            slot_item(0, "minecraft:stick", 5),
            slot_item(26, "minecraft:apple", 64),
            slot_item(27, "minecraft:apple", 1),
            slot_item(-1, "minecraft:apple", 1),
            slot_item(3, "minecraft:not_an_item", 1),
            slot_item(4, "minecraft:stick", 100_000),
        ]),
    );
    chest.insert("CustomName", "Loot");
    put_root(
        &mut storage,
        &root_with(vec![
            chest,
            block_entity("minecraft:barrel", BARREL)
                .as_compound()
                .unwrap()
                .clone(),
        ]),
    );
    let chunk = storage.load(POS).unwrap().unwrap();
    let (items, name) = container(&chunk, chest_pos());
    assert_eq!(items.len(), 27);
    assert_eq!(items[0], Some(stack("minecraft:stick", 5)));
    assert_eq!(items[26], Some(stack("minecraft:apple", 64)));
    assert_eq!(items.iter().flatten().count(), 2);
    assert_eq!(name.as_deref(), Some("Loot"));
    let (items, name) = container(&chunk, barrel_pos());
    assert!(items.iter().all(Option::is_none));
    assert_eq!(name, None);
    assert_eq!(chunk.block_entities().count(), 2);
}

#[test]
fn an_entity_without_its_block_is_not_loaded() {
    let dir = TempDir::new("be-nomatch");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    // A barrel entity where the chest is, a chest entity in the air.
    let mut wrong = block_entity("minecraft:barrel", CHEST)
        .as_compound()
        .unwrap()
        .clone();
    wrong.insert("Items", Tag::List(vec![slot_item(0, "minecraft:stick", 1)]));
    let in_air = block_entity("minecraft:chest", (9, 9, 9))
        .as_compound()
        .unwrap()
        .clone();
    put_root(&mut storage, &root_with(vec![wrong, in_air]));
    let chunk = storage.load(POS).unwrap().unwrap();
    assert_eq!(chunk.block_entities().count(), 0);
    // Saving drops both stale entries.
    storage.save(&chunk).unwrap();
    let (_, root) = raw(&mut storage);
    assert!(list(&root, "block_entities").is_empty());
}

#[test]
fn changed_containers_are_written_in_vanilla_form_and_merged() {
    let dir = TempDir::new("be-merge");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut chest = chest_entity();
    chest.insert("lock", "secret");
    chest.insert("some_mod_key", 7i32);
    chest.insert("LootTable", "minecraft:chests/simple_dungeon");
    chest.insert("LootTableSeed", 99i64);
    chest.insert("keepPacked", true);
    put_root(&mut storage, &root_with(vec![chest]));

    // Unchanged: byte for byte what vanilla wrote (the loot table is kept).
    let chunk = storage.load(POS).unwrap().unwrap();
    assert!(container(&chunk, chest_pos()).0.iter().all(Option::is_none));
    storage.save(&chunk).unwrap();
    let (_, root) = raw(&mut storage);
    let kept = entity_at(&root, "minecraft:chest").unwrap();
    assert_eq!(
        kept.get_str("LootTable"),
        Some("minecraft:chests/simple_dungeon")
    );
    assert_eq!(kept.get("keepPacked"), Some(&Tag::Byte(1)));

    // Changed: Items replaced, loot table dropped, unmodelled keys survive.
    let mut chunk = chunk;
    let Some(BlockEntity::Container { items, custom_name, loot_table, .. }) =
        chunk.block_entity_mut(chest_pos())
    else {
        panic!()
    };
    items[3] = Some(stack("minecraft:diamond", 7));
    *custom_name = Some("Treasure".to_string());
    // Opening the chest unpacks the table, which clears it.
    *loot_table = None;
    storage.save(&chunk).unwrap();
    let (_, root) = raw(&mut storage);
    let saved = entity_at(&root, "minecraft:chest").unwrap();
    assert_eq!(saved.get_str("lock"), Some("secret"));
    assert_eq!(saved.get_i32("some_mod_key"), Some(7));
    assert!(saved.get("LootTable").is_none() && saved.get("LootTableSeed").is_none());
    assert_eq!(saved.get("keepPacked"), Some(&Tag::Byte(0)));
    assert_eq!(saved.get_str("CustomName"), Some("Treasure"));
    assert_eq!(saved.get_i32("x"), Some(chest_pos().x));
    assert_eq!(saved.get_i32("y"), Some(chest_pos().y));
    assert_eq!(saved.get_i32("z"), Some(chest_pos().z));
    let Some(Tag::List(items)) = saved.get("Items") else {
        panic!()
    };
    assert_eq!(items.len(), 1);
    let item = items[0].as_compound().unwrap();
    assert_eq!(item.get("Slot"), Some(&Tag::Byte(3)));
    assert_eq!(item.get_str("id"), Some("minecraft:diamond"));
    assert_eq!(item.get("count"), Some(&Tag::Int(7)));
    // And it reads back.
    let again = storage.load(POS).unwrap().unwrap();
    let (items, name) = container(&again, chest_pos());
    assert_eq!(items[3], Some(stack("minecraft:diamond", 7)));
    assert_eq!(name.as_deref(), Some("Treasure"));

    // Emptying it and removing the name writes an empty Items list and no CustomName.
    let mut again = again;
    again.set_block_entity(
        chest_pos(),
        Some(BlockEntity::Container {
            items: vec![None; 27],
            custom_name: None,
            loot_table: None,
            metadata: Default::default(),
        }),
    );
    storage.save(&again).unwrap();
    let (_, root) = raw(&mut storage);
    let saved = entity_at(&root, "minecraft:chest").unwrap();
    assert_eq!(saved.get("Items"), Some(&Tag::List(Vec::new())));
    assert!(saved.get("CustomName").is_none());
}

#[test]
fn unchanged_stacks_keep_components_this_crate_does_not_model() {
    let dir = TempDir::new("be-components");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut chest = chest_entity();
    let mut tagged = slot_item(1, "minecraft:stick", 2);
    if let Tag::Compound(c) = &mut tagged {
        c.insert(
            "components",
            Compound::new().with("minecraft:custom_data", Compound::new().with("k", 1i32)),
        );
    }
    chest.insert(
        "Items",
        Tag::List(vec![tagged, slot_item(2, "minecraft:apple", 1)]),
    );
    put_root(&mut storage, &root_with(vec![chest]));
    let mut chunk = storage.load(POS).unwrap().unwrap();
    // Change only slot 2.
    let Some(BlockEntity::Container { items, .. }) = chunk.block_entity_mut(chest_pos()) else {
        panic!()
    };
    items[2] = Some(stack("minecraft:apple", 9));
    storage.save(&chunk).unwrap();
    let (_, root) = raw(&mut storage);
    let Some(Tag::List(items)) = entity_at(&root, "minecraft:chest").unwrap().get("Items") else {
        panic!()
    };
    let by_slot = |slot: i8| {
        items
            .iter()
            .filter_map(Tag::as_compound)
            .find(|c| c.get("Slot") == Some(&Tag::Byte(slot)))
            .unwrap()
    };
    assert!(by_slot(1).get("components").is_some());
    assert_eq!(by_slot(2).get("count"), Some(&Tag::Int(9)));
}

#[test]
fn new_and_removed_containers_and_stale_entities() {
    let dir = TempDir::new("be-lifecycle");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    // A furnace at (7, 2, 7), plus a stale one in the air.
    let mut furnace_entity = block_entity("minecraft:furnace", (7, 2, 7))
        .as_compound()
        .unwrap()
        .clone();
    furnace_entity.insert("BurnTime", 5i16);
    let stale = block_entity("minecraft:furnace", (9, 9, 9))
        .as_compound()
        .unwrap()
        .clone();
    let mut root = vanilla_root(Some(state("minecraft:furnace")));
    root.insert(
        "block_entities",
        Tag::List(
            [
                chest_entity(),
                block_entity("minecraft:barrel", BARREL)
                    .as_compound()
                    .unwrap()
                    .clone(),
                furnace_entity,
                stale,
            ]
            .into_iter()
            .map(Tag::Compound)
            .collect(),
        ),
    );
    put_root(&mut storage, &root);
    let mut chunk = storage.load(POS).unwrap().unwrap();
    assert_eq!(chunk.block_entities().count(), 3);
    assert!(matches!(
        chunk.block_entity(BlockPos::new(POS.x * 16 + 7, 2, POS.z * 16 + 7)),
        Some(BlockEntity::Furnace(furnace)) if furnace.items.len() == 3
    ));
    storage.save(&chunk).unwrap();
    let (_, saved) = raw(&mut storage);
    // The furnace entity is untouched, the stale one is gone.
    assert_eq!(
        entity_at(&saved, "minecraft:furnace")
            .unwrap()
            .get("BurnTime"),
        Some(&Tag::Short(5))
    );
    assert_eq!(list(&saved, "block_entities").len(), 3);

    // Remove the barrel entity from the chunk (block stays): it disappears from disk.
    chunk.set_block_entity(barrel_pos(), None);
    // Add a container for a new chest block.
    let chest = composter_data::blocks::default_state("minecraft:chest").unwrap();
    chunk.set_block(5, 10, 5, chest);
    let new_pos = BlockPos::new(POS.x * 16 + 5, 10, POS.z * 16 + 5);
    let mut items = vec![None; 27];
    items[13] = Some(stack("minecraft:stone", 3));
    chunk.set_block_entity(
        new_pos,
        Some(BlockEntity::Container {
            items,
            custom_name: None,
            loot_table: None,
            metadata: Default::default(),
        }),
    );
    // A container on a block that is no container is not written.
    chunk.set_block_entity(
        BlockPos::new(POS.x * 16, 30, POS.z * 16),
        Some(BlockEntity::Container {
            items: vec![None; 27],
            custom_name: None,
            loot_table: None,
            metadata: Default::default(),
        }),
    );
    storage.save(&chunk).unwrap();
    let (_, saved) = raw(&mut storage);
    let ids = entity_ids(&saved);
    assert_eq!(ids.iter().filter(|i| *i == "minecraft:chest").count(), 2);
    assert!(!ids.contains(&"minecraft:barrel".to_string()));
    assert_eq!(list(&saved, "block_entities").len(), 3);

    // Breaking the furnace drops its entity; breaking the new chest drops that one even
    // though the Chunk still holds a container for it.
    chunk.set_block(7, 2, 7, BlockState::AIR);
    chunk.set_block(5, 10, 5, BlockState::AIR);
    storage.save(&chunk).unwrap();
    let (_, saved) = raw(&mut storage);
    assert_eq!(entity_ids(&saved), ["minecraft:chest"]);
}

#[test]
fn a_chest_replaced_by_a_barrel_does_not_inherit_the_old_entity() {
    let dir = TempDir::new("be-replace");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut chest = chest_entity();
    chest.insert("lock", "x");
    put_root(&mut storage, &root_with(vec![chest]));
    let mut chunk = storage.load(POS).unwrap().unwrap();
    let barrel = composter_data::blocks::default_state("minecraft:barrel").unwrap();
    chunk.set_block(CHEST.0 as usize, CHEST.1, CHEST.2 as usize, barrel);
    chunk.set_block_entity(
        chest_pos(),
        Some(BlockEntity::Container {
            items: vec![None; 27],
            custom_name: None,
            loot_table: None,
            metadata: Default::default(),
        }),
    );
    storage.save(&chunk).unwrap();
    let (_, saved) = raw(&mut storage);
    assert_eq!(entity_ids(&saved), ["minecraft:barrel"]);
    assert!(
        entity_at(&saved, "minecraft:barrel")
            .unwrap()
            .get("lock")
            .is_none()
    );
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn block_entities_written_by_vanilla_read_correctly() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/vanilla/vanilla_block_entities.dat");
    let fixture = crate::state::read_nbt_file(&path).unwrap().unwrap();
    let get = |k: &str| fixture.get(k).and_then(Tag::as_compound).unwrap().clone();
    let mut report = crate::item_nbt::LoadReport::default();
    let decode = |c: &Compound, report: &mut crate::item_nbt::LoadReport| {
        match crate::block_entities::decode_container(c, report) {
            BlockEntity::Container { items, custom_name, .. } => (items, custom_name),
            _ => panic!("expected container"),
        }
    };
    let (items, name) = decode(&get("chest"), &mut report);
    assert_eq!(name.as_deref(), Some("Treasure"));
    let filled: Vec<usize> = (0..27).filter(|i| items[*i].is_some()).collect();
    assert_eq!(filled, [0, 2, 4]);
    assert_eq!(items[0], Some(stack("minecraft:apple", 5)));
    assert_eq!(
        items[2].as_ref().unwrap().item,
        composter_data::items::id("minecraft:diamond_sword").unwrap()
    );
    assert_eq!(
        items[4].as_ref().unwrap().meta.as_ref().unwrap().lore.len(),
        2
    );
    let (items, name) = decode(&get("trapped_chest"), &mut report);
    assert_eq!((items.iter().flatten().count(), name), (1, None));
    let (items, name) = decode(&get("barrel"), &mut report);
    assert_eq!(items.iter().flatten().count(), 2);
    assert_eq!(name.as_deref(), Some("Box"));
    // A vanilla chest with an unrolled loot table loads empty and keeps its table untouched.
    let loot = get("loot_chest");
    assert!(loot.get("LootTable").is_some());
    let (items, _) = decode(&loot, &mut report);
    assert!(items.iter().all(Option::is_none));
    assert_eq!(report.skipped_stacks, 0);

    // Through the whole chunk path: the chest and the barrel placed where the harness has blocks.
    let dir = TempDir::new("be-vanilla-fixture");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut chest = get("chest");
    let mut barrel = get("barrel");
    for (c, at) in [(&mut chest, CHEST), (&mut barrel, BARREL)] {
        c.insert("x", POS.x * 16 + at.0);
        c.insert("y", at.1);
        c.insert("z", POS.z * 16 + at.2);
    }
    put_root(&mut storage, &root_with(vec![chest, barrel]));
    let chunk = storage.load(POS).unwrap().unwrap();
    assert_eq!(
        container(&chunk, chest_pos()).0[0],
        Some(stack("minecraft:apple", 5))
    );
    assert_eq!(container(&chunk, barrel_pos()).1.as_deref(), Some("Box"));
    // Saving unchanged leaves vanilla's compounds exactly as they were.
    storage.save(&chunk).unwrap();
    let (_, root) = raw(&mut storage);
    let saved = entity_at(&root, "minecraft:chest").unwrap();
    assert_eq!(saved.get("Items"), get("chest").get("Items"));
}

#[test]
fn hostile_items_lists_neither_panic_nor_grow_without_bound() {
    let dir = TempDir::new("be-hostile");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut chest = chest_entity();
    let entries: Vec<Tag> = (0..60_000)
        .map(|i| {
            slot_item(
                match i % 4 {
                    0 => -128,
                    1 => 127,
                    2 => (i % 27) as i8,
                    _ => 26,
                },
                if i % 5 == 0 {
                    "minecraft:bogus"
                } else {
                    "minecraft:stick"
                },
                match i % 3 {
                    0 => i32::MIN,
                    1 => 1,
                    _ => i32::MAX,
                },
            )
        })
        .collect();
    chest.insert("Items", Tag::List(entries));
    chest.insert("CustomName", "n".repeat(60_000));
    put_root(&mut storage, &root_with(vec![chest]));
    let mut chunk = storage.load(POS).unwrap().unwrap();
    let (items, name) = container(&chunk, chest_pos());
    assert_eq!(items.len(), 27);
    assert!(name.unwrap().chars().count() <= 8192);
    // A container whose name is far too long, or whose Vec is the wrong size, still saves.
    chunk.set_block_entity(
        chest_pos(),
        Some(BlockEntity::Container {
            items: vec![Some(stack("minecraft:stick", 1)); 300],
            custom_name: Some("é".repeat(100_000)),
            loot_table: None,
            metadata: Default::default(),
        }),
    );
    storage.save(&chunk).unwrap();
    let (_, root) = raw(&mut storage);
    let saved = entity_at(&root, "minecraft:chest").unwrap();
    let Some(Tag::List(items)) = saved.get("Items") else {
        panic!()
    };
    // 27 written stacks plus a bounded number of unreadable entries carried over untouched.
    assert!((27..=27 + 512).contains(&items.len()), "{}", items.len());
}

#[test]
fn redstone_comparator_output_round_trips_as_vanilla_nbt() {
    let dir = TempDir::new("comparator-output");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut chunk = composter_world::Chunk::new(POS, "minecraft:plains");
    let at = BlockPos::new(POS.x * 16 + 3, 10, POS.z * 16 + 5);
    let state =
        composter_data::blocks::state_from_properties("minecraft:comparator", &[("powered", "true")])
            .unwrap();
    chunk.set_block(3, 10, 5, state);
    chunk.set_block_entity(at, Some(BlockEntity::Comparator { output: 9 }));
    storage.save(&chunk).unwrap();
    let (_, root) = raw(&mut storage);
    assert_eq!(
        entity_at(&root, "minecraft:comparator")
            .unwrap()
            .get_i32("OutputSignal"),
        Some(9)
    );
    let mut loaded = storage.load(POS).unwrap().unwrap();
    assert_eq!(
        loaded.block_entity(at),
        Some(&BlockEntity::Comparator { output: 9 })
    );
    loaded.set_block(3, 10, 5, BlockState::AIR);
    storage.save(&loaded).unwrap();
    assert!(entity_at(&raw(&mut storage).1, "minecraft:comparator").is_none());
}

/// Captured from Java 26.3 SerializableChunkData.copyOf(...).write() between piston ticks.
#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn official_moving_piston_chunk_round_trips_all_seven_live_cells() {
    use composter_world::{BlockPos, Face};
    let pos = ChunkPos { x: 0, z: 0 };
    let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/vanilla/vanilla_moving_pistons.nbt")).expect("supply the local reference fixture");
    let old = super::parse_previous(pos, &bytes).unwrap().unwrap();
    let decoded = super::decode(pos, &bytes, Default::default()).unwrap().unwrap();
    assert!(decoded.unsupported.is_none());
    let motions = &decoded.chunk.moving_pistons;
    assert_eq!(motions.len(), 7);
    for (x, facing, extending) in [(4, Face::East, true), (8, Face::West, false)] {
        let m = motions
            .iter()
            .find(|m| m.pos == BlockPos::new(x, 252, 4))
            .unwrap();
        assert_eq!(
            (m.facing, m.extending, m.source, m.step),
            (facing, extending, false, 1)
        );
        assert_eq!(m.base, None);
        assert_eq!(composter_data::blocks::name(m.state), Some("minecraft:stone"));
    }
    let saved = super::encode(&decoded.chunk, super::LightMode::Recompute, 0, Some(&old), Default::default()).unwrap();
    let reloaded = super::decode(pos, &saved, Default::default()).unwrap().unwrap();
    assert_eq!(&reloaded.chunk.moving_pistons, motions);
    // An actual 26.3 chunk, not heights computed by this implementation.
    let after = super::parse_previous(pos, &saved).unwrap().unwrap();
    let original = old.get("Heightmaps").and_then(Tag::as_compound).unwrap();
    let written = after.get("Heightmaps").and_then(Tag::as_compound).unwrap();
    for key in ["WORLD_SURFACE", "OCEAN_FLOOR", "MOTION_BLOCKING", "MOTION_BLOCKING_NO_LEAVES"] {
        assert_eq!(written.get(key), Some(original.get(key).unwrap()), "{key}");
    }
    if let Some(target) = std::env::var_os("COMPOSTER_PISTON_ORACLE_EXPORT_NBT") {
        std::fs::write(target, saved).unwrap();
    }
}

#[test]
fn lock_and_plugin_data_survive_reopen_and_can_be_removed() {
    let dir = TempDir::new("container-metadata");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut chest = chest_entity();
    chest.insert("other_mod", 42i32);
    put_root(&mut storage, &root_with(vec![chest]));
    let mut chunk = storage.load(POS).unwrap().unwrap();
    let tags = Compound::new()
        .with("lock", Tag::Compound(Compound::new().with("items", "minecraft:diamond")))
        .with("PublicBukkitValues", Tag::Compound(Compound::new().with("test:name", "saved")));
    let Some(BlockEntity::Container { metadata, .. }) = chunk.block_entity_mut(chest_pos()) else { panic!() };
    *metadata = composter_world::ContainerMetadata::capture(&tags);
    storage.save(&chunk).unwrap();
    drop(storage);
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let mut chunk = storage.load(POS).unwrap().unwrap();
    let Some(BlockEntity::Container { metadata, .. }) = chunk.block_entity_mut(chest_pos()) else { panic!() };
    assert_eq!(metadata.tags(), tags);
    *metadata = Default::default();
    storage.save(&chunk).unwrap();
    let (_, root) = raw(&mut storage);
    let entry = entity_at(&root, "minecraft:chest").unwrap();
    assert!(entry.get("lock").is_none() && entry.get("PublicBukkitValues").is_none());
    assert_eq!(entry.get_i32("other_mod"), Some(42));
}

#[test]
fn generated_structure_block_entities_are_written_even_when_kept_opaque() {
    // A pot still waiting for its loot table decodes as `Opaque`; the generator's entry is what reaches the disk.
    let dir = TempDir::new("generated-pot");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let pos = composter_world::BlockPos::new(POS.x * 16 + 7, 2, POS.z * 16 + 7);
    let mut chunk = composter_world::Chunk::new(POS, "minecraft:plains");
    chunk.set_block(7, 2, 7, composter_data::blocks::default_state("minecraft:decorated_pot").unwrap());
    let mut pot = block_entity("minecraft:decorated_pot", (7, 2, 7)).as_compound().unwrap().clone();
    pot.insert("LootTable", "minecraft:pots/trial_chambers/corridor");
    pot.insert("LootTableSeed", Tag::Long(42));
    chunk.generated_block_entities.push(pot.clone());
    chunk.set_block_entity(pos, Some(BlockEntity::Opaque));
    storage.save(&chunk).unwrap();
    let saved = entity_at(&raw(&mut storage).1, "minecraft:decorated_pot").cloned().expect("the pot is saved");
    assert_eq!(saved.get_str("LootTable"), Some("minecraft:pots/trial_chambers/corridor"));
    assert_eq!(saved.get("LootTableSeed"), Some(&Tag::Long(42)));
}

#[test]
fn trial_spawner_and_vault_entities_round_trip_through_an_anvil_chunk() {
    let dir = TempDir::new("trial-vault");
    let mut storage = AnvilStorage::open(&dir.0).unwrap();
    let pos = composter_world::BlockPos::new(POS.x * 16 + 7, 2, POS.z * 16 + 7);
    let uuid = |n: i32| Tag::IntArray(vec![n, n + 1, n + 2, n + 3]);
    let mut spawner = block_entity("minecraft:trial_spawner", (7, 2, 7)).as_compound().unwrap().clone();
    spawner.insert("normal_config", "minecraft:trial_chamber/melee/zombie/normal");
    spawner.insert("ominous_config", "minecraft:trial_chamber/melee/zombie/ominous");
    spawner.insert("target_cooldown_length", 1200);
    spawner.insert("registered_players", Tag::List(vec![uuid(1)]));
    spawner.insert("current_mobs", Tag::List(vec![uuid(5), uuid(9)]));
    spawner.insert("cooldown_ends_at", Tag::Long(123456));
    spawner.insert("next_mob_spawns_at", Tag::Long(120000));
    spawner.insert("total_mobs_spawned", 4);
    spawner.insert(
        "spawn_data",
        Compound::new().with("entity", Compound::new().with("id", "minecraft:zombie")),
    );
    spawner.insert("ejecting_loot_table", "minecraft:spawners/trial_chamber/key");
    let mut root = vanilla_root(Some(state("minecraft:trial_spawner")));
    root.insert("block_entities", Tag::List(vec![Tag::Compound(spawner.clone())]));
    put_root(&mut storage, &root);
    let mut chunk = storage.load(POS).unwrap().unwrap();
    let Some(BlockEntity::TrialSpawner(loaded)) = chunk.block_entity(pos).cloned() else {
        panic!("not a trial spawner: {:?}", chunk.block_entity(pos));
    };
    assert_eq!(loaded.target_cooldown_length, 1200);
    assert_eq!(loaded.current_mobs.len(), 2);
    assert_eq!(loaded.total_mobs_spawned, 4);
    assert_eq!(loaded.cooldown_ends_at, 123456);
    assert_eq!(loaded.ejecting_loot_table.as_deref(), Some("minecraft:spawners/trial_chamber/key"));
    // Untouched, the entry stays byte for byte what it was.
    storage.save(&chunk).unwrap();
    assert_eq!(entity_at(&raw(&mut storage).1, "minecraft:trial_spawner"), Some(&spawner));
    // A change reaches the disk, the rest stays.
    let mut changed = (*loaded).clone();
    changed.total_mobs_spawned = 5;
    changed.current_mobs.pop();
    changed.detected_players.clear();
    chunk.set_block_entity(pos, Some(BlockEntity::TrialSpawner(Box::new(changed))));
    storage.save(&chunk).unwrap();
    let disk = raw(&mut storage).1;
    let entry = entity_at(&disk, "minecraft:trial_spawner").expect("saved");
    assert_eq!(entry.get_i32("total_mobs_spawned"), Some(5));
    assert!(entry.get("registered_players").is_none());
    assert!(matches!(entry.get("current_mobs"), Some(Tag::List(l)) if l.len() == 1));
    assert_eq!(entry.get_str("normal_config"), Some("minecraft:trial_chamber/melee/zombie/normal"));
    assert_eq!(entry.get("cooldown_ends_at"), Some(&Tag::Long(123456)));
    let again = storage.load(POS).unwrap().unwrap();
    assert!(matches!(again.block_entity(pos), Some(BlockEntity::TrialSpawner(s)) if s.total_mobs_spawned == 5));

    // The vault.
    let mut vault = block_entity("minecraft:vault", (7, 2, 7)).as_compound().unwrap().clone();
    vault.insert(
        "config",
        Compound::new()
            .with("loot_table", "minecraft:chests/trial_chambers/reward_ominous")
            .with("activation_range", Tag::Double(4.0))
            .with("deactivation_range", Tag::Double(4.5))
            .with("key_item", Compound::new().with("id", "minecraft:ominous_trial_key").with("count", 1)),
    );
    vault.insert(
        "server_data",
        Compound::new()
            .with("rewarded_players", Tag::List(vec![uuid(1), uuid(7)]))
            .with("state_updating_resumes_at", Tag::Long(900))
            .with(
                "items_to_eject",
                Tag::List(vec![Compound::new().with("id", "minecraft:emerald").with("count", 3).into()]),
            ),
    );
    vault.insert(
        "shared_data",
        Compound::new().with("display_item", Compound::new().with("id", "minecraft:emerald").with("count", 3)),
    );
    let mut root = vanilla_root(Some(state("minecraft:vault")));
    root.insert("block_entities", Tag::List(vec![Tag::Compound(vault.clone())]));
    put_root(&mut storage, &root);
    let mut chunk = storage.load(POS).unwrap().unwrap();
    let Some(BlockEntity::Vault(loaded)) = chunk.block_entity(pos).cloned() else {
        panic!("not a vault: {:?}", chunk.block_entity(pos));
    };
    assert_eq!(loaded.loot_table, "minecraft:chests/trial_chambers/reward_ominous");
    assert_eq!(loaded.rewarded_players.len(), 2);
    assert_eq!(loaded.items_to_eject.len(), 1);
    assert_eq!(loaded.key_item.as_ref().map(|k| k.item), composter_data::items::id("minecraft:ominous_trial_key"));
    storage.save(&chunk).unwrap();
    assert_eq!(entity_at(&raw(&mut storage).1, "minecraft:vault"), Some(&vault));
    let mut changed = (*loaded).clone();
    changed.items_to_eject.clear();
    changed.add_rewarded([100, 101, 102, 103]);
    chunk.set_block_entity(pos, Some(BlockEntity::Vault(Box::new(changed))));
    storage.save(&chunk).unwrap();
    let again = storage.load(POS).unwrap().unwrap();
    let Some(BlockEntity::Vault(again)) = again.block_entity(pos) else {
        panic!("vault");
    };
    assert_eq!(again.rewarded_players.len(), 3);
    assert!(again.items_to_eject.is_empty());
}

#[test]
fn saved_heightmaps_track_actual_columns_across_edits_and_reopens() {
    use composter_data::blocks::{default_state, state_from_properties};
    let dir = TempDir::new("heightmaps");
    let water = default_state("minecraft:water").unwrap();
    let leaves = default_state("minecraft:oak_leaves").unwrap();
    let wet = state_from_properties("minecraft:oak_leaves", &[("waterlogged", "true")]).unwrap();
    let fern = default_state("minecraft:fern").unwrap();
    for (dimension, min_y, top) in [
        ("minecraft:overworld", -64, 319),
        ("minecraft:the_nether", 0, 255),
        ("minecraft:the_end", 0, 255),
    ] {
        let open = || AnvilStorage::open_dimension(&dir.0, dimension).unwrap();
        let mut chunk = composter_world::Chunk::new(POS, "minecraft:plains");
        chunk.fill_layer(min_y, BlockState::BEDROCK);
        chunk.set_block(5, 6, 11, water);
        chunk.set_block(5, 9, 11, leaves);
        chunk.set_block(5, 12, 11, fern);
        chunk.set_block(6, 15, 11, wet);
        chunk.set_block(6, 16, 11, BlockState::CAVE_AIR);
        chunk.set_block(7, top, 11, BlockState::DIRT);
        if min_y == 0 {
            // A block omitted from this dimension must not leave a phantom roof.
            chunk.set_block(4, 300, 11, BlockState::DIRT);
        }
        let heights = |root: &Compound, x: usize| {
            let maps = root.get("Heightmaps").and_then(Tag::as_compound).unwrap();
            assert_eq!(maps.len(), 4);
            ["WORLD_SURFACE", "OCEAN_FLOOR", "MOTION_BLOCKING", "MOTION_BLOCKING_NO_LEAVES"].map(|key| {
                let Some(Tag::LongArray(longs)) = maps.get(key) else { panic!("{key}") };
                assert_eq!(longs.len(), 37);
                let index = 11 * 16 + x;
                let value = (longs[index / 7] >> ((index % 7) * 9)) & 511;
                value as i32 + min_y - 1
            })
        };
        open().save(&chunk).unwrap();
        let root = raw(&mut open()).1;
        assert_eq!(heights(&root, 4), [min_y; 4]);
        assert_eq!(heights(&root, 5), [12, 9, 9, 6]);
        assert_eq!(heights(&root, 6), [15; 4]);
        assert_eq!(heights(&root, 7), [top; 4]);

        let mut back = open().load(POS).unwrap().unwrap();
        back.set_block(5, 9, 11, BlockState::AIR);
        back.set_block(7, top, 11, BlockState::AIR);
        back.set_block(7, min_y, 11, BlockState::AIR);
        open().save(&back).unwrap();
        let edited = raw(&mut open()).1;
        assert_eq!(heights(&edited, 5), [12, min_y, 6, 6]);
        assert_eq!(heights(&edited, 7), [min_y - 1; 4]);
        let reopened = open().load(POS).unwrap().unwrap();
        assert_eq!(reopened.get_block(5, 9, 11), BlockState::AIR);
        assert_eq!(reopened.get_block(5, 6, 11), water);
    }
}

mod height_range {
    use composter_nbt::{Compound, Limits, Tag, read_named};
    use composter_world::{BlockState, Chunk, ChunkPos, Dimension, HeightmapKind};

    use super::super::{HeightRange, LightMode, decode, encode};

    const NETHER: HeightRange = HeightRange {
        min_y: 0,
        height: 256,
    };
    const POS: ChunkPos = ChunkPos { x: 1, z: -2 };

    fn root(bytes: &[u8]) -> Compound {
        let mut input = bytes;
        match read_named(&mut input, Limits::default()).unwrap().1 {
            Tag::Compound(c) => c,
            other => panic!("{other:?}"),
        }
    }

    fn section_ys(root: &Compound) -> Vec<i32> {
        let Some(Tag::List(list)) = root.get("sections") else {
            panic!("no sections");
        };
        list.iter()
            .map(|t| match t {
                Tag::Compound(c) => match c.get("Y") {
                    Some(Tag::Byte(y)) => i32::from(*y),
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            })
            .collect()
    }

    fn chunk() -> Chunk {
        let mut c = Chunk::new(POS, "minecraft:nether_wastes");
        c.set_block(3, 0, 4, BlockState::BEDROCK);
        c.set_block(5, 127, 6, BlockState::BEDROCK);
        c.set_block(7, 255, 8, BlockState::DIRT);
        c
    }

    #[test]
    fn vanilla_dimension_types_set_the_stored_range() {
        for (d, min_y, height) in [
            (Dimension::Overworld, -64, 384),
            (Dimension::Nether, 0, 256),
            (Dimension::End, 0, 256),
        ] {
            assert_eq!((d.min_y(), d.height()), (min_y, height));
        }
        let dir = std::env::temp_dir().join(format!("composter-anvil-range-{}", std::process::id()));
        let nether = crate::AnvilStorage::open_dimension(&dir, "minecraft:the_nether").unwrap();
        assert_eq!(nether.height_range(), NETHER);
        let end = crate::AnvilStorage::open_dimension(&dir, "minecraft:the_end").unwrap();
        assert_eq!(end.height_range(), NETHER);
        let overworld = crate::AnvilStorage::open(&dir).unwrap();
        assert_eq!(overworld.height_range(), HeightRange::OVERWORLD);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nether_saves_with_vanilla_ypos_and_sections() {
        let bytes = encode(&chunk(), LightMode::Recompute, 0, None, NETHER).unwrap();
        let root = root(&bytes);
        assert_eq!(root.get_i32("yPos"), Some(0));
        assert_eq!(section_ys(&root), (0..16).collect::<Vec<_>>());
        let Some(Tag::List(post)) = root.get("PostProcessing") else {
            panic!("no PostProcessing");
        };
        assert_eq!(post.len(), 16);
        let back = decode(POS, &bytes, NETHER).unwrap().unwrap().chunk;
        assert_eq!(back.min_y(), 0);
        assert_eq!(back.sections.len(), 16);
        assert_eq!(back.get_block(3, 0, 4), BlockState::BEDROCK);
        assert_eq!(back.get_block(5, 127, 6), BlockState::BEDROCK);
        assert_eq!(back.get_block(7, 255, 8), BlockState::DIRT);
        assert_eq!(back.height(HeightmapKind::WorldSurface, 3, 4), 1);
        assert_eq!(back.height(HeightmapKind::WorldSurface, 5, 6), 128);
        assert_eq!(back.height(HeightmapKind::WorldSurface, 7, 8), 256);
    }

    #[test]
    fn overworld_layout_is_unchanged() {
        let bytes = encode(&chunk(), LightMode::Recompute, 0, None, HeightRange::OVERWORLD)
            .unwrap();
        let root = root(&bytes);
        assert_eq!(root.get_i32("yPos"), Some(-4));
        assert_eq!(section_ys(&root), (-4..20).collect::<Vec<_>>());
    }

    #[test]
    fn heightmap_is_relative_to_the_dimension_minimum() {
        let bytes = encode(&chunk(), LightMode::Recompute, 0, None, NETHER).unwrap();
        let root = root(&bytes);
        let Some(Tag::Compound(maps)) = root.get("Heightmaps") else {
            panic!("no heightmaps");
        };
        let Some(Tag::LongArray(longs)) = maps.get("WORLD_SURFACE") else {
            panic!("no WORLD_SURFACE");
        };
        // 256 entries of 9 bits, 7 per long.
        assert_eq!(longs.len(), 37);
        // Column z * 16 + x = 8 * 16 + 7 holds the block at y 255, so height 256.
        let index = 8 * 16 + 7;
        let value = (longs[index / 7] >> ((index % 7) * 9)) & 0x1ff;
        assert_eq!(value, 256);
    }

    #[test]
    fn legacy_saves_with_the_overworld_layout_still_load() {
        // What older versions wrote for the nether: -64..320 with sections -4..20.
        let old = encode(&chunk(), LightMode::Recompute, 0, None, HeightRange::OVERWORLD).unwrap();
        let loaded = decode(POS, &old, NETHER).unwrap().unwrap().chunk;
        assert_eq!(loaded.min_y(), 0);
        assert_eq!(loaded.sections.len(), 16);
        assert_eq!(loaded.get_block(3, 0, 4), BlockState::BEDROCK);
        assert_eq!(loaded.get_block(7, 255, 8), BlockState::DIRT);
        // Saving it again keeps the dimension's 0..16 range.
        let saved = encode(&loaded, LightMode::Recompute, 0, None, NETHER).unwrap();
        let root = root(&saved);
        assert_eq!(root.get_i32("yPos"), Some(0));
        assert_eq!(section_ys(&root), (0..16).collect::<Vec<_>>());
    }

    #[test]
    fn is_light_on_clears_on_recompute_and_sets_on_persist() {
        let c = chunk();
        let persisted = encode(&c, LightMode::Persist, 0, None, HeightRange::OVERWORLD).unwrap();
        let persisted_root = root(&persisted);
        assert_eq!(persisted_root.get("isLightOn"), Some(&Tag::Byte(1)));

        // Re-saving over a previously lit chunk in Recompute mode must NOT carry over stale isLightOn.
        let recomputed = encode(
            &c,
            LightMode::Recompute,
            10,
            Some(&persisted_root),
            HeightRange::OVERWORLD,
        )
        .unwrap();
        let recomputed_root = root(&recomputed);
        assert_eq!(recomputed_root.get("isLightOn"), None);
    }

    #[test]
    fn block_and_fluid_ticks_preserve_relative_delay_priority_and_order() {
        let mut c = composter_world::Chunk::new_for_dimension(POS, Dimension::Overworld, "minecraft:plains");
        let bx = POS.x * 16 + 2;
        let bz = POS.z * 16 + 3;
        let repeater = composter_data::blocks::default_state("minecraft:repeater").unwrap();
        let water = composter_data::blocks::default_state("minecraft:water").unwrap();
        c.set_block(2, 64, 3, repeater);
        c.set_block(2, 65, 3, water);
        c.block_ticks = vec![
            composter_world::BlockTick {
                pos: composter_world::BlockPos::new(bx, 64, bz),
                block: "minecraft:repeater",
                delay: 4,
                priority: -2,
                order: 10,
            },
            composter_world::BlockTick {
                pos: composter_world::BlockPos::new(bx, 65, bz),
                block: "minecraft:water",
                delay: 5,
                priority: 0,
                order: 11,
            },
        ];
        let bytes = encode(&c, LightMode::Recompute, 100, None, HeightRange::OVERWORLD).unwrap();
        let back = decode(POS, &bytes, HeightRange::OVERWORLD).unwrap().unwrap().chunk;
        assert_eq!(back.block_ticks.len(), 2);
        assert!(back.block_ticks.iter().any(|t| t.block == "minecraft:repeater" && t.delay == 4 && t.priority == -2 && t.order == 10));
        assert!(back.block_ticks.iter().any(|t| t.block == "minecraft:water" && t.delay == 5 && t.priority == 0 && t.order == 11));
    }
}

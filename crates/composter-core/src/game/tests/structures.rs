//! The structure and data pack operations behind the Bukkit `StructureManager` and `DataPackManager`
//! (`structure_fill`, `structure_place`, `structure_resource`, `datapacks`, `adv_load`, `adv_remove`).

use std::io::{Read, Write};

use composter_nbt::{Compound, Limits, Tag, read_named};
use composter_world::{BlockEntity, BlockPos, BlockState, ItemStack};

use super::*;

fn s(text: &str) -> String {
    text.to_owned()
}

fn op(g: &mut Game, name: &str, args: &[&str]) -> Option<Vec<String>> {
    let args: Vec<String> = args.iter().map(|a| s(a)).collect();
    CoreApi::ext_op(g, name, &args)
}

fn state(name: &str) -> BlockState {
    composter_data::blocks::default_state(name).unwrap_or_else(|| panic!("block {name}"))
}

fn with(name: &str, props: &[(&str, &str)]) -> BlockState {
    composter_data::blocks::state_from_properties(name, props).unwrap_or_else(|| panic!("state {name}"))
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap()).collect()
}

fn root(hex: &str) -> Compound {
    let bytes = unhex(hex);
    let mut input = &bytes[..];
    match read_named(&mut input, Limits::default()).unwrap().1 {
        Tag::Compound(c) => c,
        other => panic!("not a compound: {other:?}"),
    }
}

fn list<'a>(c: &'a Compound, key: &str) -> &'a [Tag] {
    match c.get(key) {
        Some(Tag::List(l)) => l,
        other => panic!("{key} is {other:?}"),
    }
}

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "builder", 2);
    (g, c)
}

fn chest_with(g: &mut Game, at: BlockPos) {
    g.set_block(at, with("minecraft:chest", &[("facing", "north")]));
    let mut items = vec![None; 27];
    items[3] = Some(ItemStack::new(composter_data::items::id("minecraft:stone").unwrap(), 5));
    g.chunks
        .edit(at.chunk())
        .unwrap()
        .set_block_entity(at, Some(BlockEntity::Container { items, custom_name: None, loot_table: None, metadata: Default::default() }));
}

#[test]
fn container_copy_leaves_unopened_loot_intact() {
    let (mut g, _c) = world();
    let at = BlockPos::new(2, 70, 2);
    g.set_block(at, state("minecraft:chest"));
    let loot = Some((s("minecraft:chests/simple_dungeon"), 17));
    g.chunks.edit(at.chunk()).unwrap().set_block_entity(
        at,
        Some(BlockEntity::Container {
            items: vec![None; 27],
            custom_name: Some(s("Treasure")),
            loot_table: loot.clone(),
            metadata: Default::default(),
        }),
    );
    let (names, slots) = g.api_op_stacks("container_copy", &[s("2"), s("70"), s("2")], vec![]).unwrap();
    assert_eq!(names, ["Treasure"]);
    assert_eq!(slots.len(), 27);
    assert!(slots.iter().all(Option::is_none));
    let Some(BlockEntity::Container { loot_table, .. }) = g.chunks.entity(at) else {
        panic!("missing chest");
    };
    assert_eq!(loot_table, &loot);
}

#[test]
fn invalid_late_slot_does_not_partially_apply_a_snapshot() {
    let (mut g, _c) = world();
    let at = BlockPos::new(2, 70, 2);
    chest_with(&mut g, at);
    let mut slots = vec![None; 27];
    slots[26] = Some(ItemStack::new(composter_data::items::id("minecraft:stone").unwrap(), 65));
    assert!(g.apply_container_snapshot(at, slots, Some(s("wrong")), Default::default()).is_none());
    let Some(BlockEntity::Container { items, custom_name, .. }) = g.chunks.entity(at) else {
        panic!("missing chest");
    };
    assert_eq!(items[3].as_ref().unwrap().count, 5);
    assert!(custom_name.is_none());
}

#[test]
fn structure_container_rejects_malformed_or_trailing_nbt() {
    let id = state("minecraft:chest").0.to_string();
    for invalid in ["xyz", "0a00", "0a000000ff"] {
        assert!(Game::structure_container(&[id.clone(), s(invalid)]).is_none());
    }
}

/// A 2 x 2 x 1 build at (2, 70, 2): stone, stairs, a chest with a stack in slot 3 and a structure void.
fn build(g: &mut Game) {
    g.set_block(BlockPos::new(2, 70, 2), state("minecraft:stone"));
    g.set_block(BlockPos::new(3, 70, 2), state("minecraft:structure_void"));
    g.set_block(BlockPos::new(2, 71, 2), with("minecraft:oak_stairs", &[("facing", "east")]));
    chest_with(g, BlockPos::new(3, 71, 2));
}

fn fill(g: &mut Game, entities: bool) -> String {
    let flag = if entities { "1" } else { "0" };
    op(g, "structure_fill", &["2", "70", "2", "2", "2", "1", flag]).expect("filled").remove(0)
}

fn place(g: &mut Game, hex: &str, at: [i32; 3], rotation: &str, mirror: &str, integrity: &str, entities: &str) -> bool {
    let [x, y, z] = at.map(|v| v.to_string());
    op(g, "structure_place", &[hex, &x, &y, &z, rotation, mirror, "-1", integrity, "7", entities]).is_some()
}

#[test]
fn filling_writes_the_vanilla_template_format() {
    let (mut g, _c) = world();
    build(&mut g);
    let data = root(&fill(&mut g, false));
    assert_eq!(list(&data, "size").to_vec(), vec![Tag::Int(2), Tag::Int(2), Tag::Int(1)]);
    assert_eq!(data.get_i32("DataVersion"), Some(composter_anvil::DATA_VERSION));
    // The structure void is left out; the block with a block entity comes last.
    let blocks = list(&data, "blocks");
    assert_eq!(blocks.len(), 3);
    let last = blocks[2].as_compound().unwrap();
    assert_eq!(last.get("pos"), Some(&Tag::List(vec![Tag::Int(1), Tag::Int(1), Tag::Int(0)])));
    let nbt = last.get("nbt").and_then(Tag::as_compound).expect("block entity data");
    assert_eq!(nbt.get_str("id"), Some("minecraft:chest"));
    assert!(nbt.get("x").is_none());
    let palette = list(&data, "palette");
    assert_eq!(palette.len(), 3);
    assert_eq!(palette[0].as_compound().unwrap().get_str("id"), Some("minecraft:stone"));
    let stairs = palette[1].as_compound().unwrap();
    assert_eq!(stairs.get_str("id"), Some("minecraft:oak_stairs"));
    assert_eq!(stairs.get("properties").and_then(Tag::as_compound).unwrap().get_str("facing"), Some("east"));
    assert!(list(&data, "entities").is_empty());
}

#[test]
fn an_area_that_is_empty_or_not_loaded_cannot_be_filled() {
    let (mut g, _c) = world();
    assert!(op(&mut g, "structure_fill", &["0", "70", "0", "0", "1", "1", "0"]).is_none());
    assert!(op(&mut g, "structure_fill", &["100000", "70", "0", "1", "1", "1", "0"]).is_none());
}

#[test]
fn placing_rotates_blocks_and_restores_block_entities() {
    let (mut g, _c) = world();
    build(&mut g);
    let hex = fill(&mut g, false);
    assert!(place(&mut g, &hex, [8, 70, 8], "CLOCKWISE_90", "NONE", "1.0", "0"));
    // (x, y, z) of the template turns into (-z, y, x) around the origin.
    assert_eq!(g.block_at(BlockPos::new(8, 70, 8)), Some(state("minecraft:stone")));
    assert_eq!(
        g.block_at(BlockPos::new(8, 71, 8)),
        Some(with("minecraft:oak_stairs", &[("facing", "south")]))
    );
    let at = BlockPos::new(8, 71, 9);
    assert_eq!(g.block_at(at), Some(with("minecraft:chest", &[("facing", "east")])));
    let Some(BlockEntity::Container { items, .. }) = g.chunks.entity(at) else {
        panic!("the chest has its container back");
    };
    assert_eq!(items[3].as_ref().map(|i| i.count), Some(5));
    // The structure void was never part of the template.
    assert_eq!(g.block_at(BlockPos::new(8, 70, 9)), Some(BlockState::AIR));
}

#[test]
fn mirroring_and_the_palette_checks() {
    let (mut g, _c) = world();
    build(&mut g);
    let hex = fill(&mut g, false);
    assert!(place(&mut g, &hex, [8, 70, 8], "NONE", "FRONT_BACK", "1.0", "0"));
    assert_eq!(g.block_at(BlockPos::new(7, 71, 8)), Some(with("minecraft:chest", &[("facing", "north")])));
    assert_eq!(
        g.block_at(BlockPos::new(8, 71, 8)),
        Some(with("minecraft:oak_stairs", &[("facing", "west")]))
    );
    // Only palette 0 exists.
    let args = [hex.as_str(), "0", "70", "0", "NONE", "NONE", "1", "1.0", "0", "0"];
    assert!(op(&mut g, "structure_place", &args).is_none());
    assert!(op(&mut g, "structure_place", &["zz", "0", "70", "0", "NONE", "NONE", "-1", "1.0", "0", "0"]).is_none());
    assert!(op(&mut g, "structure_place", &["", "0", "70", "0", "NONE", "NONE", "-1", "1.0", "0", "0"]).is_none());
}

#[test]
fn integrity_removes_blocks_with_the_random_of_the_seed() {
    let (mut g, _c) = world();
    build(&mut g);
    let hex = fill(&mut g, false);
    assert!(place(&mut g, &hex, [8, 70, 8], "NONE", "NONE", "0.0", "0"));
    // A roll of exactly 0 would survive, none of the three rolls of this seed is.
    for at in [BlockPos::new(8, 70, 8), BlockPos::new(8, 71, 8), BlockPos::new(9, 71, 8)] {
        assert_eq!(g.block_at(at), Some(BlockState::AIR), "{at:?}");
    }
    assert!(place(&mut g, &hex, [8, 70, 8], "NONE", "NONE", "1.0", "0"));
    assert_eq!(g.block_at(BlockPos::new(8, 70, 8)), Some(state("minecraft:stone")));
}

#[test]
fn entities_are_filled_and_placed_with_new_identities() {
    let (mut g, _c) = world();
    build(&mut g);
    let cow = CoreApi::spawn_mob(&mut g, "minecraft:cow", composter_world::Position { x: 2.5, y: 70.0, z: 2.5 })
        .expect("a cow");
    let before = g.mobs.len();
    let hex = fill(&mut g, true);
    let data = root(&hex);
    let entities = list(&data, "entities");
    assert_eq!(entities.len(), 1);
    let entry = entities[0].as_compound().unwrap();
    assert_eq!(entry.get("blockPos"), Some(&Tag::List(vec![Tag::Int(0), Tag::Int(0), Tag::Int(0)])));
    assert_eq!(entry.get("nbt").and_then(Tag::as_compound).unwrap().get_str("id"), Some("minecraft:cow"));
    // Without entities nothing is spawned, with them a second cow appears.
    assert!(place(&mut g, &hex, [8, 70, 8], "NONE", "NONE", "1.0", "0"));
    assert_eq!(g.mobs.len(), before);
    assert!(place(&mut g, &hex, [8, 70, 8], "NONE", "NONE", "1.0", "1"));
    assert_eq!(g.mobs.len(), before + 1);
    let placed = g.mobs.iter().find(|(id, _)| **id != cow).map(|(_, m)| m).unwrap();
    assert_eq!((placed.position.x, placed.position.z), (8.5, 8.5));
    assert_ne!(placed.uuid, g.mobs[&cow].uuid);
    // The answer names the placed entities, so the Bukkit entity transformers can run over them.
    let [x, y, z] = [8, 70, 8].map(|v: i32| v.to_string());
    let ids = op(&mut g, "structure_place", &[hex.as_str(), &x, &y, &z, "NONE", "NONE", "-1", "1.0", "7", "1"]).unwrap();
    assert_eq!(ids.len(), 1);
    let id: i32 = ids[0].parse().unwrap();
    assert!(g.mobs.contains_key(&id) && id != cow);
    assert!(op(&mut g, "structure_place", &[hex.as_str(), &x, &y, &z, "NONE", "NONE", "-1", "1.0", "7", "0"]).unwrap().is_empty());
}

#[test]
fn resources_come_from_enabled_world_data_packs() {
    let dir = std::env::temp_dir().join(format!("composter-structure-packs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut g, _c) = {
        let mut cfg = config(4, 4);
        cfg.datapack_dir = Some(dir.join("datapacks"));
        let mut g = game_with(cfg, Arc::new(FlatGenerator), Box::new(NullStorage), Box::new(NullStateStorage));
        let c = loaded(&mut g, "builder", 2);
        (g, c)
    };
    build(&mut g);
    let hex = fill(&mut g, false);
    let pack = dir.join("datapacks/demo");
    let file = pack.join("data/demo/structure/rooms/small.nbt");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(pack.join("pack.mcmeta"), r#"{"pack":{"description":"d"}}"#).unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&unhex(&hex)).unwrap();
    std::fs::write(&file, gz.finish().unwrap()).unwrap();
    assert!(op(&mut g, "structure_resource", &["demo:rooms/small"]).is_none(), "the pack is not loaded yet");
    g.reload_datapacks();
    assert_eq!(op(&mut g, "structure_resource", &["demo:rooms/small"]), Some(vec![hex.clone()]));
    assert!(op(&mut g, "structure_resource", &["demo:rooms/../small"]).is_none());
    assert!(op(&mut g, "structure_resource", &["demo:nothing"]).is_none());
    // A disabled pack does not provide its templates.
    let name = g.funcs.packs.iter().position(|p| p.id == "file/demo").unwrap();
    g.funcs.packs[name].enabled = false;
    assert!(op(&mut g, "structure_resource", &["demo:rooms/small"]).is_none());
    assert_eq!(op(&mut g, "world_dir", &[]), Some(vec![dir.to_string_lossy().into_owned()]));
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(&std::fs::read(&file).unwrap()[..]).read_to_end(&mut raw).unwrap();
    assert_eq!(raw, unhex(&hex));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_pack_list_reports_the_state_of_the_core() {
    let dir = std::env::temp_dir().join(format!("composter-pack-list-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let pack = dir.join("demo");
    std::fs::create_dir_all(pack.join("data")).unwrap();
    std::fs::write(
        pack.join("pack.mcmeta"),
        r#"{"pack":{"description":{"text":"Rooms"},"min_format":121,"max_format":121},"features":{"enabled":["minecraft:bundle"]}}"#,
    )
    .unwrap();
    let mut cfg = config(4, 4);
    cfg.datapack_dir = Some(dir.clone());
    let mut g = game_with(cfg, Arc::new(FlatGenerator), Box::new(NullStorage), Box::new(NullStateStorage));
    let lines = op(&mut g, "datapacks", &[]).unwrap();
    let fields: Vec<Vec<&str>> = lines.iter().map(|l| l.split('\u{1f}').collect()).collect();
    assert_eq!(fields[0][..5], ["vanilla", "1", "1", "built_in", "Default"]);
    assert_eq!(fields[1], ["file/demo", "1", "0", "world", "demo", "Rooms", "121", "0", "121", "0", "compatible", "bundle"]);
    g.funcs.packs[1].enabled = false;
    assert_eq!(op(&mut g, "datapacks", &[]).unwrap()[1].split('\u{1f}').nth(1), Some("0"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn plugin_advancements_are_registered_saved_awarded_and_removed() {
    let dir = std::env::temp_dir().join(format!("composter-plugin-adv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = config(4, 4);
    cfg.datapack_dir = Some(dir.clone());
    let mut g = game_with(cfg, Arc::new(FlatGenerator), Box::new(NullStorage), Box::new(NullStateStorage));
    let c = loaded(&mut g, "winner", 2);
    let json = r#"{"criteria":{"go":{"trigger":"minecraft:impossible"}},"rewards":{"experience":3}}"#;
    assert!(op(&mut g, "adv_load", &["bukkit:plugin/first", "{}"]).is_none(), "criteria are required");
    assert!(op(&mut g, "adv_load", &["Bad Id", json]).is_none());
    assert!(op(&mut g, "adv_load", &["minecraft:story/root", json]).is_none(), "vanilla ids are taken");
    assert!(op(&mut g, "adv_load", &["bukkit:plugin/first", json]).is_some());
    assert!(op(&mut g, "adv_load", &["bukkit:plugin/first", json]).is_none(), "already exists");
    let file = dir.join("bukkit/data/bukkit/advancement/plugin/first.json");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), json);
    assert!(std::fs::read_to_string(dir.join("bukkit/pack.mcmeta")).unwrap().contains("Bukkit"));
    assert!(CoreApi::advancement_ids(&g).contains(&s("bukkit:plugin/first")));
    let info = CoreApi::advancement_info(&g, "bukkit:plugin/first").expect("known");
    assert_eq!(info.criteria, vec![s("go")]);
    assert!(g.funcs.packs.iter().any(|p| p.id == "file/bukkit"));
    // Awarding the only criterion completes it and pays the reward.
    let player = c.uuid;
    assert_eq!(CoreApi::change_criterion(&mut g, player, "bukkit:plugin/first", "go", true), Some(true));
    assert_eq!(CoreApi::advancement_progress(&g, player, "bukkit:plugin/first").map(|p| p.len()), Some(1));
    assert_eq!(CoreApi::change_criterion(&mut g, player, "bukkit:plugin/first", "go", true), Some(false));
    assert_eq!(CoreApi::change_criterion(&mut g, player, "bukkit:plugin/first", "nope", true), None);
    // A reload finds it again in the data pack.
    g.reload_datapacks();
    assert!(CoreApi::advancement_ids(&g).contains(&s("bukkit:plugin/first")));
    assert!(op(&mut g, "adv_remove", &["bukkit:plugin/first"]).is_some());
    assert!(op(&mut g, "adv_remove", &["bukkit:plugin/first"]).is_none());
    assert!(!file.exists());
    assert!(!CoreApi::advancement_ids(&g).contains(&s("bukkit:plugin/first")));
    assert_eq!(CoreApi::advancement_progress(&g, player, "bukkit:plugin/first"), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn item_and_potion_data_follow_the_vanilla_components() {
    let (mut g, _c) = world();
    let sword = op(&mut g, "item_modifiers", &["minecraft:diamond_sword"]).unwrap();
    let fields: Vec<Vec<&str>> = sword.iter().map(|l| l.split('\u{1f}').collect()).collect();
    assert_eq!(fields[0], ["minecraft:attack_damage", "6", "add_value", "mainhand", "minecraft:base_attack_damage"]);
    assert_eq!(fields[1][0..2], ["minecraft:attack_speed", "-2.4000000953674316"]);
    let boots = op(&mut g, "item_modifiers", &["netherite_boots"]).unwrap();
    assert_eq!(boots.len(), 3, "armor, toughness and knockback resistance");
    assert!(boots[0].starts_with("minecraft:armor\u{1f}3\u{1f}add_value\u{1f}feet\u{1f}minecraft:armor.boots"));
    assert_eq!(op(&mut g, "item_modifiers", &["minecraft:stick"]), Some(vec![]));
    assert!(op(&mut g, "item_modifiers", &["minecraft:nothing"]).is_none());

    assert_eq!(op(&mut g, "potion_data", &["swiftness"]).unwrap()[..2], ["1,1,0", "speed,3600,0"]);
    assert_eq!(op(&mut g, "potion_data", &["long_swiftness"]).unwrap()[0], "0,0,0");
    assert_eq!(op(&mut g, "potion_data", &["minecraft:healing"]).unwrap()[0], "1,0,1");
    assert_eq!(op(&mut g, "potion_data", &["water"]).unwrap(), ["0,0,0"]);
    assert!(op(&mut g, "potion_data", &["nothing"]).is_none());
}

#[test]
fn a_component_patch_changes_only_what_it_names() {
    let (mut g, _c) = world();
    let sword = composter_data::items::id("minecraft:diamond_sword").unwrap();
    let stack = ItemStack::new(sword, 1);
    let args = [s("[custom_name='Hello',lore=['a','b'],enchantments={'minecraft:sharpness':3},damage=7]")];
    let (_, out) = CoreApi::ext_op_stacks(&mut g, "item_modify", &args, vec![Some(stack.clone())]).expect("applied");
    let patched = out[0].clone().unwrap();
    assert_eq!(patched.damage, 7);
    let meta = patched.meta.clone().unwrap();
    assert_eq!(meta.custom_name.as_deref(), Some("Hello"));
    assert_eq!(meta.lore, ["a", "b"]);
    assert_eq!(meta.enchantments.len(), 1);
    // A second patch keeps the first one's components.
    let (_, out) = CoreApi::ext_op_stacks(&mut g, "item_modify", &[s("[unbreakable={}]")], vec![Some(patched)]).unwrap();
    let meta = out[0].clone().unwrap().meta.unwrap();
    assert!(meta.unbreakable && meta.custom_name.is_some());
    assert!(CoreApi::ext_op_stacks(&mut g, "item_modify", &[s("[nonsense=1]")], vec![Some(stack)]).is_none());
}

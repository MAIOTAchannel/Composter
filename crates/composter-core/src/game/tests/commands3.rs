//! `/data`, NBT paths and the other commands added to match the vanilla command tree.

use super::*;

fn op_client(g: &mut Game, name: &str) -> Client {
    let mut c = loaded(g, name, 2);
    CoreApi::set_op(g, c.uuid, name, true);
    c.drain();
    c
}

fn run(g: &mut Game, c: &Client, line: &str) {
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
}

fn messages(updates: &[ViewUpdate]) -> Vec<String> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::SystemMessage(m) => Some(m.clone()),
            _ => None,
        })
        .collect()
}

fn said(g: &mut Game, c: &mut Client, line: &str) -> Vec<String> {
    c.drain();
    run(g, c, line);
    messages(&c.drain())
}

#[test]
fn data_storage_get_merge_modify_remove() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "data merge storage test:x {a:1,b:[1,2],c:{d:\"hi\"}}"
        ),
        ["Modified storage test:x"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data merge storage test:x {a:1}"),
        ["Nothing changed. The specified properties already have these values"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:x a"),
        ["Storage test:x has the following contents: 1"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:x c.d"),
        ["Storage test:x has the following contents: \"hi\""]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:x a 2.5"),
        ["a in storage test:x after scale factor of 2.50 is 2"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:x missing"),
        ["Found no elements matching missing"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "data modify storage test:x b append value 3"
        ),
        ["Modified storage test:x"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:x b"),
        ["Storage test:x has the following contents: [1, 2, 3]"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "data modify storage test:x b insert 0 value 0"
        ),
        ["Modified storage test:x"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "data modify storage test:x b append value \"s\""
        ),
        ["Can't insert TAG_String into list of TAG_Int"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "data modify storage test:x c.e set value 1.5f"
        ),
        ["Modified storage test:x"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:x c"),
        ["Storage test:x has the following contents: {d:\"hi\",e:1.5f}"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "data modify storage test:y copy set from storage test:x c.d"
        ),
        ["Modified storage test:y"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:y"),
        ["Storage test:y has the following contents: {copy:\"hi\"}"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data modify storage test:x b[] set value 7"),
        ["Modified storage test:x"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data remove storage test:x b[0]"),
        ["Modified storage test:x"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:x b"),
        ["Storage test:x has the following contents: [7, 7, 7]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data remove storage test:x nothing"),
        ["Nothing changed. The specified properties already have these values"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "data modify storage test:x c.d set string storage test:y copy 1"
        ),
        ["Modified storage test:x"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:x c.d"),
        ["Storage test:x has the following contents: \"i\""]
    );
}

#[test]
fn data_entity_reads_players_and_refuses_to_modify_them() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let text = said(&mut g, &mut a, "data get entity @s Health");
    assert_eq!(text, ["admin has the following entity data: 20.0f"]);
    assert_eq!(
        said(&mut g, &mut a, "data merge entity @s {Health:5f}"),
        ["Unable to modify player data"]
    );
    assert_eq!(said(&mut g, &mut a, "data get entity @s Pos[1]").len(), 1);
}

#[test]
fn data_block_reads_and_writes_container_items() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let pos = composter_world::BlockPos::new(0, 10, 0);
    g.api_set_block(
        pos,
        composter_data::blocks::state_from_properties("minecraft:chest", &[]).unwrap(),
    );
    g.chunks.ensure_container(pos);
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "data merge block 0 10 0 {Items:[{Slot:0b,id:\"minecraft:stone\",count:3}]}"
        ),
        ["Modified block data of 0, 10, 0"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get block 0 10 0 Items[0].count"),
        ["0, 10, 0 has the following block data: 3"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get block 0 11 0"),
        ["The target block is not a block entity"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "execute if data block 0 10 0 Items[0] run say yes"
        ),
        ["[admin] yes"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "execute if data block 0 10 0 Items[1] run say yes"
        ),
        Vec::<String>::new()
    );
}

#[test]
fn execute_store_into_storage_and_if_data() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    said(
        &mut g,
        &mut a,
        "execute store result storage test:s n int 2 run time query gametime",
    );
    let value = said(&mut g, &mut a, "data get storage test:s n");
    assert_eq!(value.len(), 1);
    assert!(value[0].starts_with("Storage test:s has the following contents: "));
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "execute if data storage test:s n run say present"
        ),
        ["[admin] present"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "execute unless data storage test:s q run say absent"
        ),
        ["[admin] absent"]
    );
}

#[test]
fn return_sets_the_command_result() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    said(&mut g, &mut a, "scoreboard objectives add r dummy");
    said(
        &mut g,
        &mut a,
        "execute store result score x r run return 7",
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard players get x r"),
        ["x has 7 [r§r]"]
    );
    said(
        &mut g,
        &mut a,
        "execute store success score x r run return fail",
    );
    assert_eq!(
        said(&mut g, &mut a, "scoreboard players get x r"),
        ["x has 0 [r§r]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "return nope"),
        ["Incorrect argument for command", "return nope<--[HERE]"]
    );
}

#[test]
fn forceload_and_bukkit_share_anvil_tickets_across_restarts() {
    let dir = std::env::temp_dir().join(format!(
        "composter-force-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let open = || game_with(
        config(4, 4),
        Arc::new(FlatGenerator),
        Box::new(composter_anvil::AnvilStorage::open(&dir).unwrap()),
        Box::new(composter_anvil::AnvilStateStorage::open(&dir, &dir).unwrap()),
    );
    let pos = ChunkPos { x: -17, z: 23 };
    let args = ["-17".into(), "23".into(), "0".into()];
    {
        let mut g = open();
        let mut a = op_client(&mut g, "admin");
        assert_eq!(said(&mut g, &mut a, "forceload add -272 368"),
            ["Marked chunk [-17, 23] in minecraft:overworld to be force loaded"]);
        assert!(CoreApi::ext_op(&mut g, "chunk_forced", &args).is_some());
        assert!(g.chunks.bukkit_pin(pos, true));
        assert_eq!(g.chunks.viewers(pos), Some(2));
        g.shutdown("restart");
    }
    {
        let mut g = open();
        assert_eq!(g.chunks.viewers(pos), Some(1));
        let mut a = op_client(&mut g, "admin");
        assert!(g.chunks.is_loaded(pos));
        assert!(CoreApi::ext_op(&mut g, "chunk_force", &args).is_some());
        assert_eq!(said(&mut g, &mut a, "forceload query"),
            ["No force loaded chunks were found in minecraft:overworld"]);
        assert!(CoreApi::ext_op(&mut g, "chunk_force", &["25".into(), "-40".into(), "1".into()]).is_some());
        g.shutdown("restart");
    }
    {
        let mut g = open();
        assert_eq!(CoreApi::ext_op(&mut g, "chunk_forced_list", &[]).unwrap(), ["25,-40"]);
        let mut a = op_client(&mut g, "admin");
        assert_eq!(said(&mut g, &mut a, "forceload remove all"),
            ["Unmarked all force loaded chunks in minecraft:overworld"]);
        g.shutdown("restart");
    }
    {
        let mut g = open();
        assert!(CoreApi::ext_op(&mut g, "chunk_forced_list", &[]).unwrap().is_empty());
        g.shutdown("done");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn forceload_marks_queries_and_unmarks_chunks() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "forceload query"),
        ["No force loaded chunks were found in minecraft:overworld"]
    );
    assert_eq!(
        said(&mut g, &mut a, "forceload add 160 160"),
        ["Marked chunk [10, 10] in minecraft:overworld to be force loaded"]
    );
    assert_eq!(
        said(&mut g, &mut a, "forceload add 160 160"),
        ["No chunks were marked for force loading"]
    );
    assert_eq!(
        said(&mut g, &mut a, "forceload query 165 170"),
        ["Chunk at [10, 10] in minecraft:overworld is marked for force loading"]
    );
    assert_eq!(
        said(&mut g, &mut a, "forceload query 0 0"),
        ["Chunk at [0, 0] in minecraft:overworld is not marked for force loading"]
    );
    assert_eq!(
        said(&mut g, &mut a, "forceload add 0 0 40 40"),
        ["Marked 9 chunks in minecraft:overworld from [0, 0] to [2, 2] to be force loaded"]
    );
    assert_eq!(
        said(&mut g, &mut a, "forceload add 0 0 5000 5000"),
        ["Too many chunks in the specified area (maximum 256, but specified 97969)"]
    );
    assert!(g.chunks.is_loaded(composter_world::ChunkPos { x: 10, z: 10 }));
    assert_eq!(
        said(&mut g, &mut a, "forceload remove 160 160"),
        ["Unmarked chunk [10, 10] in minecraft:overworld for force loading"]
    );
    assert_eq!(
        said(&mut g, &mut a, "forceload remove all"),
        ["Unmarked all force loaded chunks in minecraft:overworld"]
    );
}

#[test]
fn enchant_applies_checks_and_reports_like_vanilla() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "enchant @s sharpness"),
        ["admin is not holding any item"]
    );
    said(&mut g, &mut a, "give @s minecraft:diamond_sword");
    assert_eq!(
        said(&mut g, &mut a, "enchant @s minecraft:sharpness 3"),
        ["Applied enchantment Sharpness III to admin's item"]
    );
    assert_eq!(
        said(&mut g, &mut a, "enchant @s sharpness 1"),
        ["Diamond Sword cannot support that enchantment"]
    );
    assert_eq!(
        said(&mut g, &mut a, "enchant @s sharpness 6"),
        ["6 is higher than the maximum level of 5 supported by that enchantment"]
    );
    assert_eq!(
        said(&mut g, &mut a, "enchant @s nonsense"),
        ["Unknown enchantment 'nonsense'"]
    );
    let held = player_mut(&mut g, &a).held as usize;
    let stack = player_mut(&mut g, &a).inventory[held].clone().unwrap();
    assert_eq!(stack.meta.unwrap().enchantments.len(), 1);
}

#[test]
fn attribute_reads_players_and_edits_mobs() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "attribute @s minecraft:max_health get"),
        ["The value of attribute Max Health for entity admin is 20.0"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "attribute @s minecraft:movement_speed base get 100"
        ),
        ["The base value of attribute Movement Speed for entity admin is 10.0"]
    );
    assert_eq!(
        said(&mut g, &mut a, "attribute @s minecraft:follow_range get"),
        ["Entity admin has no attribute Follow Range"]
    );
    assert_eq!(
        said(&mut g, &mut a, "attribute @s minecraft:nonsense get"),
        ["Unknown attribute 'minecraft:nonsense'"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "attribute @s max_health modifier remove foo:bar"
        ),
        ["Attribute Max Health for entity admin has no modifier foo:bar"]
    );
    said(&mut g, &mut a, "summon minecraft:pig 0 -60 0");
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "attribute @e[type=minecraft:pig,limit=1] minecraft:max_health base set 30"
        ),
        ["The base value for attribute Max Health for entity Pig set to 30.0"]
    );
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "attribute @e[type=minecraft:pig,limit=1] minecraft:max_health get"
        ),
        ["The value of attribute Max Health for entity Pig is 30.0"]
    );
}

#[test]
fn stopwatch_swing_transfer_and_profilers() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "stopwatch create foo:t"),
        ["Created stopwatch 'foo:t'"]
    );
    assert_eq!(
        said(&mut g, &mut a, "stopwatch create foo:t"),
        ["Stopwatch 'foo:t' already exists"]
    );
    assert_eq!(
        said(&mut g, &mut a, "stopwatch query foo:u"),
        ["Stopwatch 'foo:u' does not exist"]
    );
    assert_eq!(
        said(&mut g, &mut a, "stopwatch restart foo:t"),
        ["Restarted stopwatch 'foo:t'"]
    );
    assert_eq!(
        said(&mut g, &mut a, "stopwatch remove foo:t"),
        ["Removed stopwatch 'foo:t'"]
    );
    assert_eq!(
        said(&mut g, &mut a, "swing @s"),
        ["Made admin swing an arm"]
    );
    assert_eq!(
        said(&mut g, &mut a, "swing @e[type=minecraft:pig]"),
        ["No entity was found"]
    );
    a.drain();
    run(&mut g, &a, "transfer example.org 25570 @s");
    let updates = a.drain();
    assert!(updates.iter().any(|u| matches!(
        u,
        ViewUpdate::Transfer { host, port } if host == "example.org" && *port == 25570
    )));
    assert_eq!(
        said(&mut g, &mut a, "transfer example.org 70000"),
        ["Integer must not be more than 65535, found 70000"]
    );
    assert_eq!(
        said(&mut g, &mut a, "perf stop"),
        ["The performance profiler hasn't started"]
    );
    assert_eq!(
        said(&mut g, &mut a, "perf start"),
        ["Started a 10-second performance profiling run (use '/perf stop' to stop early)"]
    );
    assert_eq!(
        said(&mut g, &mut a, "perf start"),
        ["The performance profiler is already started"]
    );
    assert_eq!(
        said(&mut g, &mut a, "jfr start"),
        ["JFR profiling started"]
    );
    assert_eq!(
        said(&mut g, &mut a, "jfr start"),
        ["Failed to start JFR profiling"]
    );
    assert_eq!(
        said(&mut g, &mut a, "jfr stop"),
        ["JFR profiling stopped and dumped to debug/mcs.jfr"]
    );
}

#[test]
fn locate_and_fillbiome_report_what_the_world_can_answer() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "locate structure minecraft:village_plains"),
        ["Could not find a structure of type \"minecraft:village_plains\" nearby"]
    );
    assert_eq!(
        said(&mut g, &mut a, "locate poi minecraft:armorer"),
        [
            "Could not find a point of interest of type \"minecraft:armorer\" within a reasonable distance"
        ]
    );
    a.drain();
    run(&mut g, &a, "fillbiome 0 -60 0 7 -50 7 minecraft:desert");
    // A Java client that has the chunk takes only its biomes.
    let sent = a.drain();
    assert!(sent.iter().any(|u| matches!(u, ViewUpdate::ChunkBiomes(c) if c.pos == ChunkPos { x: 0, z: 0 })));
    assert!(!sent.iter().any(|u| matches!(u, ViewUpdate::ChunkLoad(_))));
    assert_eq!(
        messages(&sent),
        ["12 biome entry/entries set between 0, -60, 0 and 4, -52, 4"]
    );
    assert_eq!(
        said(&mut g, &mut a, "fillbiome 0 -60 0 7 -50 7 minecraft:desert"),
        ["No biome entries were changed"]
    );
    // The flat generator does not list its biomes, but unknown names are still rejected.
    assert_eq!(
        said(&mut g, &mut a, "fillbiome 0 -60 0 0 -60 0 minecraft:plains replace minecraft:foo"),
        ["Can't find element 'minecraft:foo' of type 'minecraft:worldgen/biome'", "...ecraft:foo<--[HERE]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "fillbiome 0 -60 0 0 -60 0 minecraft:foo"),
        ["Can't find element 'minecraft:foo' of type 'minecraft:worldgen/biome'", "...ecraft:foo<--[HERE]"]
    );
}

#[test]
fn item_replace_fill_override_and_errors() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let r = said(
        &mut g,
        &mut a,
        "item replace entity @s hotbar.1 with stone 5",
    );
    assert_eq!(r, ["Replaced 1 slot(s) on admin with [Stone]"]);
    assert_eq!(
        player_mut(&mut g, &a).inventory[1].as_ref().unwrap().count,
        5
    );
    let r = said(
        &mut g,
        &mut a,
        "item replace entity @s hotbar.1 with stone 5",
    );
    assert_eq!(r, ["Replaced 1 slot(s) on admin with [Stone]"]);
    let r = said(&mut g, &mut a, "item replace entity @s hotbar.* with dirt");
    assert_eq!(r.len(), 1, "{r:?}");
    let r = said(&mut g, &mut a, "item replace entity @s foo.1 with dirt");
    assert_eq!(r, ["Can't find element 'minecraft:foo.1' in registry 'minecraft:slot_source'", "...y @s foo.1 with dirt<--[HERE]"]);
    let r = said(&mut g, &mut a, "item modify entity @s hotbar.0 nothing");
    assert_eq!(r, ["Can't find element 'minecraft:nothing' in registry 'minecraft:item_modifier'", "....0 nothing<--[HERE]"]);
    let r = said(
        &mut g,
        &mut a,
        "item replace entity @s hotbar.2 from entity @s hotbar.1",
    );
    assert_eq!(r.len(), 1, "{r:?}");
    let r = said(
        &mut g,
        &mut a,
        "item replace entity @s armor.head with stone 99",
    );
    assert_eq!(r, ["minecraft:stone can only stack up to 64"]);
}

#[test]
fn tick_command_reports_and_controls_rate() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let r = said(&mut g, &mut a, "tick query");
    assert!(r.iter().any(|m| m.contains("running normally")), "{r:?}");
    let r = said(&mut g, &mut a, "tick rate 40");
    assert_eq!(r, ["Set the target tick rate to 40.0 per second"]);
    let r = said(&mut g, &mut a, "tick freeze");
    assert_eq!(r.len(), 1, "{r:?}");
    let r = said(&mut g, &mut a, "tick query");
    assert!(r.iter().any(|m| m.contains("frozen")), "{r:?}");
    let r = said(&mut g, &mut a, "tick unfreeze");
    assert_eq!(r.len(), 1, "{r:?}");
}

#[test]
fn clone_strict_and_overlap() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    run(&mut g, &a, "setblock 1 60 1 stone");
    a.drain();
    let r = said(&mut g, &mut a, "clone 1 60 1 1 60 1 3 60 3");
    assert_eq!(r, ["Successfully cloned 1 block(s)"]);
    let r = said(&mut g, &mut a, "clone 1 60 1 1 60 1 1 60 1");
    assert_eq!(r.len(), 1, "{r:?}");
    let r = said(&mut g, &mut a, "clone 1 60 1 1 60 1 5 60 5 strict");
    assert_eq!(r.len(), 1, "{r:?}");
}

#[test]
fn locate_poi_ranks_in_three_dimensions_but_reports_horizontal_distance_and_tracks_removal() {
    let mut g = game(4, 4);
    let _a = op_client(&mut g, "admin");
    let bell = composter_data::blocks::default_state("minecraft:bell").unwrap();
    let high = BlockPos::new(0, 110, 0);
    let near = BlockPos::new(3, 100, -4);
    assert!(g.set_block(high, bell));
    assert!(g.set_block(near, bell));
    let command = "execute positioned 0 100 0 run locate poi meeting";
    assert_eq!(g.rcon_command(command), "The nearest minecraft:meeting is at [3, ~, -4] (5 blocks away)");
    assert!(g.set_block(near, BlockState::AIR));
    assert_eq!(g.rcon_command(command), "The nearest minecraft:meeting is at [0, ~, 0] (0 blocks away)");
    assert!(g.set_block(high, BlockState::AIR));
    assert!(g.rcon_command(command).contains("Could not find a point of interest"));
}

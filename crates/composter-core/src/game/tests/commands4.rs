//! `/advancement`, `/loot`, `/ride`, `/spectate`, `/particle` and the other commands that complete
//! the vanilla command set.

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

fn said(g: &mut Game, c: &mut Client, line: &str) -> Vec<String> {
    c.drain();
    run(g, c, line);
    messages(&c.drain())
}

#[test]
fn advancements_are_granted_revoked_and_announced() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "advancement grant admin only story/mine_stone"),
        [
            "admin has made the advancement [Stone Age]",
            "Granted the advancement [Stone Age] to admin"
        ]
    );
    assert_eq!(
        said(&mut g, &mut a, "advancement grant admin only story/mine_stone"),
        ["Couldn't grant advancement [Stone Age] to admin as they already have it"]
    );
    assert_eq!(
        said(&mut g, &mut a, "advancement revoke admin only story/mine_stone get_stone"),
        ["Revoked criterion 'get_stone' of advancement [Stone Age] from admin"]
    );
    assert_eq!(
        said(&mut g, &mut a, "advancement revoke admin only story/mine_stone"),
        ["Couldn't revoke advancement [Stone Age] from admin as they don't have it"]
    );
    assert_eq!(
        said(&mut g, &mut a, "advancement grant admin only story/mine_stone nope"),
        ["The advancement [Stone Age] does not contain the criterion 'nope'"]
    );
    assert_eq!(
        said(&mut g, &mut a, "advancement grant admin only story/nothing"),
        ["Unknown advancement: minecraft:story/nothing"]
    );
    // `until` grants the advancement and its parents (here the root, which is not announced).
    let text = said(&mut g, &mut a, "advancement grant admin until story/mine_stone");
    assert_eq!(text.last().unwrap(), "Granted 2 advancements to admin");
    // (The recipe advancements of the tick trigger are in the map as well.)
    let story = |g: &mut Game, c: &Client| {
        player_mut(g, c).advancements.keys().filter(|id| id.starts_with("story/")).count()
    };
    assert_eq!(story(&mut g, &a), 2);
    assert_eq!(
        said(&mut g, &mut a, "advancement revoke admin from story/root").last().unwrap(),
        "Revoked 16 advancements from admin"
    );
    assert_eq!(story(&mut g, &a), 0);
}

#[test]
fn loot_gives_mines_and_reports() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "loot give admin mine ~ ~ ~"),
        ["Block Air has no loot table"]
    );
    said(&mut g, &mut a, "setblock ~ ~-1 ~ minecraft:stone");
    // Picking up the cobblestone completes `story/mine_stone`, as in vanilla.
    assert_eq!(
        said(&mut g, &mut a, "loot give admin mine ~ ~-1 ~"),
        [
            "admin has made the advancement [Stone Age]",
            "Dropped 1 [Cobblestone] from loot table minecraft:blocks/stone"
        ]
    );
    assert_eq!(
        said(&mut g, &mut a, "loot give admin loot minecraft:nothing/here"),
        ["Can't find element 'minecraft:nothing/here' in registry 'minecraft:loot_table'", "...thing/here<--[HERE]"]
    );
    let text = said(&mut g, &mut a, "loot give admin loot minecraft:chests/simple_dungeon");
    assert!(text[0].starts_with("Dropped "), "{text:?}");
    assert_eq!(
        said(&mut g, &mut a, "loot give admin kill admin"),
        ["Entity admin has no loot table"]
    );
    said(&mut g, &mut a, "summon minecraft:zombie ~ ~ ~");
    let text = said(&mut g, &mut a, "loot spawn ~ ~ ~ kill @e[type=minecraft:zombie,limit=1]");
    assert!(
        text.is_empty() || text[0].starts_with("Dropped ") && text[0].ends_with("from loot table minecraft:entities/zombie"),
        "{text:?}"
    );
}

#[test]
fn particles_rides_and_spectating() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "particle minecraft:nope"),
        ["Unknown particle: minecraft:nope"]
    );
    a.drain();
    run(&mut g, &a, "particle flame ~ ~ ~ 0 0 0 0 5 force");
    let sent = a.drain();
    assert!(sent.iter().any(|u| matches!(
        u,
        ViewUpdate::Particle { name: "flame", count: 5, force: true, .. }
    )));
    assert_eq!(
        said(&mut g, &mut a, "particle flame 1000 64 1000"),
        ["The particle was not visible for anybody"]
    );
    said(&mut g, &mut a, "summon minecraft:pig ~ ~ ~");
    assert_eq!(
        said(&mut g, &mut a, "ride admin dismount"),
        ["admin is not riding any vehicle"]
    );
    assert_eq!(
        said(&mut g, &mut a, "ride admin mount @e[type=minecraft:pig,limit=1]"),
        ["admin started riding Pig"]
    );
    assert_eq!(
        said(&mut g, &mut a, "ride admin mount @e[type=minecraft:pig,limit=1]"),
        ["admin is already riding Pig"]
    );
    assert_eq!(
        said(&mut g, &mut a, "ride admin dismount"),
        ["admin stopped riding Pig"]
    );
    assert_eq!(
        said(&mut g, &mut a, "spectate"),
        ["admin is not in spectator mode"]
    );
    said(&mut g, &mut a, "gamemode spectator");
    assert_eq!(said(&mut g, &mut a, "spectate admin"), ["Cannot spectate yourself"]);
    assert_eq!(
        said(&mut g, &mut a, "spectate @e[type=minecraft:pig,limit=1]"),
        ["Now spectating Pig"]
    );
    assert_eq!(
        said(&mut g, &mut a, "spectate"),
        ["No longer spectating an entity"]
    );
}

#[test]
fn waypoints_list_and_modify() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let listed = said(&mut g, &mut a, "waypoint list");
    assert_eq!(listed, ["1 waypoint(s) in minecraft:overworld: admin"]);
    assert_eq!(
        said(&mut g, &mut a, "waypoint modify admin color red"),
        ["Waypoint color is now red"]
    );
    assert_eq!(
        said(&mut g, &mut a, "waypoint modify admin color hex f0a"),
        ["Waypoint color is now FF00AA"]
    );

    assert_eq!(
        said(&mut g, &mut a, "waypoint modify admin color reset"),
        ["Reset waypoint color"]
    );
    assert_eq!(
        said(&mut g, &mut a, "waypoint modify admin style set minecraft:bowtie"),
        ["Waypoint style changed"]
    );
    assert_eq!(
        said(&mut g, &mut a, "waypoint modify admin style reset"),
        ["Waypoint style changed"]
    );
}

#[test]
fn post_effects_are_tracked_and_sent() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "posteffect list admin"),
        ["Player admin does not have any post effects"]
    );
    a.drain();
    run(&mut g, &a, "posteffect add admin minecraft:creeper");
    let sent = a.drain();
    assert!(sent.iter().any(|u| matches!(u, ViewUpdate::PostEffects(list) if list == &["minecraft:creeper"])));
    assert_eq!(
        said(&mut g, &mut a, "posteffect add admin creeper"),
        ["Player already has the specified post effect"]
    );
    assert_eq!(
        said(&mut g, &mut a, "posteffect list admin"),
        ["Player admin has 1 post effects: minecraft:creeper"]
    );
    assert_eq!(
        said(&mut g, &mut a, "posteffect remove admin minecraft:creeper"),
        ["Removed post effect minecraft:creeper from admin"]
    );
    assert_eq!(
        said(&mut g, &mut a, "posteffect clear admin"),
        ["Player does not have any post effects to remove"]
    );
}

#[test]
fn dialogs_are_cleared_and_shown() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    a.drain();
    run(&mut g, &a, "dialog clear admin");
    assert!(a.drain().iter().any(|u| matches!(u, ViewUpdate::ClearDialog)));
    assert_eq!(
        said(&mut g, &mut a, "dialog show admin minecraft:server_links"),
        ["Displayed dialog to admin"]
    );
    run(&mut g, &a, "dialog show admin minecraft:server_links");
    assert!(a.drain().iter().any(|u| matches!(u, ViewUpdate::ShowDialog { registered: Some(2), inline: None })));
    run(&mut g, &a, "dialog show admin {type:\"minecraft:notice\",title:\"Hi\"}");
    assert!(a.drain().iter().any(|u| matches!(u, ViewUpdate::ShowDialog { registered: None, inline: Some(_) })));
    assert_eq!(
        said(&mut g, &mut a, "dialog show admin foo:bar"),
        ["Can't find element 'foo:bar' in registry 'minecraft:dialog'", "...in foo:bar<--[HERE]"]
    );
}

#[test]
fn providers_are_resolved_before_target_selection_or_storage_writes() {
    use crate::game::commands::syntax;
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let mut lines = Vec::new();
    for context in ["block 0 64 0", "default", "entity @s"] {
        for provider in ["float 1", "float 1 1.0", "integer 1"] {
            lines.push(format!("compute {context} {provider}"));
        }
    }
    for target in ["block 0 64 0", "storage foo:bar"] {
        for action in ["append", "insert 1", "merge", "prepend", "set"] {
            for provider in ["float 1", "integer 1"] {
                lines.push(format!("data modify {target} Health {action} compute default {provider}"));
            }
        }
    }
    assert_eq!(lines.len(), 29);
    for line in lines {
        assert!(syntax::check_validation(&line).is_ok(), "{line}");
        let failure = syntax::check(&line).unwrap_err();
        let kind = if line.contains("float") { "float" } else { "int" };
        let message = format!("Can't find element 'minecraft:1' in registry 'minecraft:context_{kind}_provider'");
        assert_eq!(failure.message, message);
        let cursor = line.strip_suffix(" 1.0").unwrap_or(&line).len();
        assert_eq!(failure.cursor, cursor);
        let shown = said(&mut g, &mut a, &line);
        eprintln!("provider29\t{line}\t{}", shown.join(" | "));
        assert_eq!(shown, [message, format!("...{}<--[HERE]", &line[cursor-10..])]);
    }
    for (kind,id) in [("float","brewing/speed_default"), ("integer","brewing/uses_default")] {
        let known = format!("compute default {kind} {id}");
        assert!(syntax::check(&known).is_ok());
        assert!(syntax::check_validation(&known).is_ok());
        let nested = format!("execute as @a run data modify storage foo:bar n set compute default {kind} unknown:entry");
        assert!(syntax::check_validation(&nested).is_ok());
        assert_eq!(syntax::check(&nested).unwrap_err().cursor, nested.len());
    }
}

#[test]
fn selector_filters_read_typed_nbt_and_resolve_predicates_after_parsing() {
    let mut g = game(4, 4);
    let mut client = op_client(&mut g, "admin");
    let cow = g.spawn_mob(composter_data::entities::id("minecraft:cow").unwrap(),
        Position { x:8.5, y:-60., z:8.5 }).unwrap();
    g.mobs.get_mut(&cow).unwrap().health = 10.;
    said(&mut g, &mut client, "tag @e[type=cow] add herd");
    player_mut(&mut g,&client).inventory[0] = Some(crate::session::ItemStack::new(composter_data::items::id("minecraft:stone").unwrap(),3));
    for (filter, pass) in [
        ("nbt={Health:10f}",true),("nbt={Health:1f}",false),("nbt=!{Health:1f}",true),
        ("nbt={Health:10}",false),("nbt={Tags:[herd]}",true),("nbt={Tags:[]}",false),
        ("nbt={Tags:[herd]},nbt=!{Health:1f}",true),("nbt={id:'minecraft:cow'}",false),("nbt={}",true),
        ("predicate=foo:bar",false),("predicate=!foo:bar",false),("predicate=tool/can_shear",false),
        ("predicate=!tool/can_shear",true),("predicate=!block/fast_cooking",true),
        ("nbt={SelectedItem:{id:'minecraft:stone',count:3}}",true),
        ("nbt={SelectedItem:{id:'minecraft:dirt'}}",false),
    ] {
        let sel = if filter.contains("SelectedItem") {format!("@a[{filter}]")} else {format!("@e[type=cow,{filter}]")};
        let result = said(&mut g,&mut client,&format!("execute if entity {sel}"));
        eprintln!("selector\t{sel}\t{}", result.join(" | "));
        assert_eq!(result,[if pass { "Test passed. Count: 1" } else { "Test failed" }],"{sel}");
    }
}

#[test]
fn compute_evaluates_number_providers() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(said(&mut g, &mut a, "compute default float {type:'minecraft:constant',value:2.0f}"), ["Number provider returned value 2"]);
    assert_eq!(
        said(&mut g, &mut a, "compute default float {type:'minecraft:constant',value:1.5f} 3"),
        ["Number provider returned value 1.5 (rounded to 4)"]
    );
    assert_eq!(
        said(&mut g, &mut a, "compute default integer minecraft:brewing/uses_default"),
        ["minecraft:brewing/uses_default returned value 20"]
    );
    assert_eq!(
        said(&mut g, &mut a, "compute default float foo:bar"),
        ["Can't find element 'foo:bar' in registry 'minecraft:context_float_provider'", "...at foo:bar<--[HERE]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "compute default float 1"),
        ["Can't find element 'minecraft:1' in registry 'minecraft:context_float_provider'", "...lt float 1<--[HERE]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data modify entity @s Health set compute block 0 64 0 float 1"),
        ["Can't find element 'minecraft:1' in registry 'minecraft:context_float_provider'", "... 0 float 1<--[HERE]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "execute if predicate foo:bar run list"),
        ["Can't find element 'foo:bar' in registry 'minecraft:predicate'", "...te foo:bar run list<--[HERE]"]
    );
    // The conditional provider follows the block it is computed at.
    said(&mut g, &mut a, "setblock ~ ~-1 ~ minecraft:smoker");
    assert_eq!(
        said(&mut g, &mut a, "compute block ~ ~-1 ~ integer minecraft:cooking/time_coal"),
        ["minecraft:cooking/time_coal returned value 800"]
    );
    assert_eq!(
        said(&mut g, &mut a, "compute default integer minecraft:cooking/time_coal"),
        ["minecraft:cooking/time_coal returned value 1600"]
    );
    said(&mut g, &mut a, "data modify storage test:compute n set compute default integer minecraft:brewing/uses_default");
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:compute n"),
        ["Storage test:compute has the following contents: 20"]
    );
}

#[test]
fn test_command_has_no_test_instances() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(said(&mut g, &mut a, "test clearall"), ["Could not find any tests to clear"]);
    assert_eq!(said(&mut g, &mut a, "test resetthese"), ["Could not find any tests to clear"]);
    assert_eq!(said(&mut g, &mut a, "test runthese"), ["No tests to run"]);
    assert_eq!(
        said(&mut g, &mut a, "test create foo:bar 99"),
        ["The structure size must be less than 48 blocks along each axis"]
    );
}

#[test]
fn fetchprofile_reads_online_profiles() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let text = said(&mut g, &mut a, "fetchprofile entity admin");
    assert!(text[0].starts_with("Resolved profile for entity admin: [Copy Component]"), "{text:?}");
    assert_eq!(
        said(&mut g, &mut a, "fetchprofile name nobody"),
        ["Failed to resolve profile for name nobody"]
    );
}

#[test]
fn random_value_of_a_single_number_is_a_runtime_error() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "random value 5"),
        ["The range of the random value must be at least 1"]
    );
}

#[test]
fn particles_take_typed_options() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "particle minecraft:dust ~ ~ ~ 0 0 0 0 1"),
        ["Can't parse particle options: No key color in MapLike[{}]"]
    );
    a.drain();
    run(&mut g, &a, "particle minecraft:dust{color:[1.0,0.0,0.0],scale:2.0} ~ ~ ~ 0 0 0 0 3 force");
    let sent = a.drain();
    let options = sent.iter().find_map(|u| match u {
        ViewUpdate::Particle { name: "dust", count: 3, options, .. } => Some(options.clone()),
        _ => None,
    });
    let mut expected = 0xFFFF0000u32.to_be_bytes().to_vec();
    expected.extend_from_slice(&2.0f32.to_be_bytes());
    assert_eq!(options, Some(expected));
    a.drain();
    run(&mut g, &a, "particle block{block_state:\"minecraft:stone\"} ~ ~ ~ 0 0 0 0 1");
    assert!(a.drain().iter().any(|u| matches!(u, ViewUpdate::Particle { name: "block", options, .. } if !options.is_empty())));
    assert_eq!(
        said(&mut g, &mut a, "particle item{item:{id:\"minecraft:diamond\",count:100}}"),
        ["Can't parse particle options: Value 100 outside of range [1:99]"]
    );
}

#[test]
fn rotate_faces_positions_and_entities() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(said(&mut g, &mut a, "rotate admin facing ~ ~1.62 ~10"), ["Rotated admin"]);
    let rotation = player_mut(&mut g, &a).rotation;
    assert!(rotation.yaw.abs() < 0.01 && rotation.pitch.abs() < 0.01, "{rotation:?}");
    assert_eq!(said(&mut g, &mut a, "rotate admin facing entity admin eyes"), ["Rotated admin"]);
}

#[test]
fn rotate_turns_the_client_without_moving_it_and_tp_facing_sends_the_look_at() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    a.drain();
    run(&mut g, &a, "rotate admin 90 10");
    let sent = a.drain();
    assert!(sent.iter().any(|u| matches!(u, ViewUpdate::PlayerRotation { yaw, pitch } if (*yaw - 90.0).abs() < 0.01 && (*pitch - 10.0).abs() < 0.01)));
    assert!(!sent.iter().any(|u| matches!(u, ViewUpdate::Teleport { .. })));
    run(&mut g, &a, "tp admin 1 80 1 facing 5 80 1");
    let sent = a.drain();
    assert!(sent.iter().any(|u| matches!(u, ViewUpdate::LookAt { x, z, .. } if *x == 5.5 && *z == 1.5)), "{sent:?}");
}

#[test]
fn execute_counts_stopwatches_slots_and_item_totals() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    said(&mut g, &mut a, "give admin minecraft:stone 5");
    said(&mut g, &mut a, "execute store result storage test:n items int 1 if items entity admin container.* minecraft:stone");
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:n items"),
        ["Storage test:n has the following contents: 5"]
    );
    said(&mut g, &mut a, "execute store result storage test:n slots int 1 if slots entity admin hotbar.*");
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:n slots"),
        ["Storage test:n has the following contents: 9"]
    );
    said(&mut g, &mut a, "setblock 0 10 0 minecraft:chest");
    said(&mut g, &mut a, "give admin minecraft:stone 7");
    said(&mut g, &mut a, "item replace block 0 10 0 container.3 from entity admin container.0");
    said(&mut g, &mut a, "execute store result storage test:n slots int 1 if slots block 0 10 0 container.*");
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:n slots"),
        ["Storage test:n has the following contents: 27"]
    );
    said(&mut g, &mut a, "execute store result storage test:n slots int 1 if items block 0 10 0 container.* minecraft:stone");
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:n slots"),
        ["Storage test:n has the following contents: 12"]
    );
    assert_eq!(
        said(&mut g, &mut a, "execute if slots block 0 11 0 container.0"),
        ["Source position 0, 11, 0 is not a container"]
    );
    assert_eq!(said(&mut g, &mut a, "execute if slots entity admin container.0"), ["Test passed. Count: 1"]);
    assert_eq!(said(&mut g, &mut a, "execute unless slots entity admin container.0"), ["Test failed. Count: 1"]);
    assert_eq!(
        said(&mut g, &mut a, "execute if stopwatch test:missing 0..1 run say hi"),
        ["Stopwatch 'test:missing' does not exist"]
    );
    said(&mut g, &mut a, "stopwatch create test:watch");
    said(&mut g, &mut a, "execute store success storage test:n watch byte 1 if stopwatch test:watch 0..100");
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:n watch"),
        ["Storage test:n has the following contents: 1b"]
    );
}

#[test]
fn summon_damage_and_time_use_vanilla_messages() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "summon minecraft:pig ~ ~ ~ {CustomName:'\"Bob\"',Tags:[\"x\"]}"),
        ["Summoned new Pig"]
    );
    assert_eq!(
        said(&mut g, &mut a, "summon minecraft:pig ~ ~ ~ {Brain:{}}"),
        ["The entity tag 'Brain' cannot be set on this server"]
    );
    assert_eq!(
        said(&mut g, &mut a, "damage admin 1 minecraft:foo"),
        ["Can't find element 'minecraft:foo' of type 'minecraft:damage_type'", "...ecraft:foo<--[HERE]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "time of minecraft:foo query time"),
        ["Can't find element 'minecraft:foo' of type 'minecraft:world_clock'", "...ecraft:foo query time<--[HERE]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "time query minecraft:foo"),
        ["Can't find element 'minecraft:foo' of type 'minecraft:timeline'", "...ecraft:foo<--[HERE]"]
    );
    assert_eq!(
        said(&mut g, &mut a, "playsound minecraft:block.note_block.bell"),
        ["Played sound minecraft:block.note_block.bell to admin"]
    );
}
#[test]
fn datapack_create_writes_an_empty_pack() {
    let dir = std::env::temp_dir().join(format!("composter-dp-create-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = config(4, 4);
    cfg.datapack_dir = Some(dir.clone());
    let mut g = game_with(cfg, Arc::new(FlatGenerator), Box::new(NullStorage), Box::new(NullStateStorage));
    let mut a = op_client(&mut g, "admin");
    assert_eq!(
        said(&mut g, &mut a, "datapack create mine \"hello\""),
        ["Created new empty pack with name 'mine'"]
    );
    assert!(dir.join("mine/pack.mcmeta").is_file());
    assert!(dir.join("mine/data").is_dir());
    assert_eq!(
        said(&mut g, &mut a, "datapack create mine \"hello\""),
        ["Pack with name 'mine' already exists"]
    );
    assert_eq!(
        said(&mut g, &mut a, "datapack create \"a:b\" \"x\""),
        ["Invalid new pack name 'a:b'"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compute_mixed_operands_produce_typed_scalars_without_relaxing_saved_nbt() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let expression = "{type:'minecraft:mul',inputs:[2,{type:'minecraft:add',inputs:[3,4]},-6]}";
    let command = format!("data modify storage test:typed n set compute default integer {expression}");
    assert_eq!(said(&mut g, &mut a, &command), ["Modified storage test:typed"]);
    assert_eq!(said(&mut g, &mut a, "data get storage test:typed n"), ["Storage test:typed has the following contents: -84"]);
    assert!(crate::game::commands::nbt::parse_snbt(expression).is_err());
    assert!(crate::game::commands::nbt::parse_snbt("[I;2,{}]").is_err());
}

#[test]
fn team_messages_use_executor_membership_and_sender_specific_prefixes() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "ann");
    let mut b = loaded(&mut g, "bob", 2);
    let mut outsider = loaded(&mut g, "carol", 2);
    assert_eq!(said(&mut g, &mut a, "teammsg test"), ["You must be on a team to message your team"]);
    run(&mut g, &a, "team add red");
    run(&mut g, &a, "team join red ann");
    run(&mut g, &a, "team join red bob");
    b.drain();
    outsider.drain();
    assert_eq!(said(&mut g, &mut a, "execute as bob run tm hello"), ["[red] <bob> hello"]);
    assert_eq!(messages(&b.drain()), ["-> [red] <bob> hello"]);
    assert!(messages(&outsider.drain()).is_empty());
}

#[test]
fn summoned_native_stand_is_a_team_sender_and_survives_a_save() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "ann");
    let cmd = "summon minecraft:armor_stand ~ ~ ~ {Tags:['sender'],Small:1b,ShowArms:1b,DisabledSlots:7}";
    assert_eq!(said(&mut g, &mut a, cmd), ["Summoned new Armor Stand"]);
    let (&id, h) = g.hangings.iter().find(|(_, h)| h.stand().is_some()).unwrap();
    let uuid = h.uuid;
    let stand = h.stand().unwrap();
    assert!(stand.small && stand.show_arms);
    assert_eq!(stand.disabled_slots, 7);
    run(&mut g, &a, "team add red");
    run(&mut g, &a, "team join red ann");
    run(&mut g, &a, "team join red @e[tag=sender]");
    assert_eq!(g.world.scoreboard.team_of(&uuid.to_string()).unwrap().name, "red");
    assert_eq!(
        said(&mut g, &mut a, "execute as @e[tag=sender] run tm hello"),
        ["[red] <Armor Stand> hello"]
    );
    run(&mut g, &a, "tag @e[tag=sender] add saved");
    run(&mut g, &a, "tag @e[tag=sender] remove sender");
    let record = g.hangings.remove(&id).unwrap().to_record();
    g.cmd.tags.remove(&uuid);
    let restored = g.restore_hanging(record).unwrap();
    assert_eq!(g.hangings[&restored].uuid, uuid);
    assert!(g.cmd.tags[&uuid].contains("saved"));
    assert!(!g.cmd.tags[&uuid].contains("sender"));
    assert_eq!(
        said(&mut g, &mut a, "execute as @e[tag=saved] run tm again"),
        ["[red] <Armor Stand> again"]
    );
    assert_eq!(said(&mut g, &mut a, "kill @e[tag=saved]"), ["Killed Armor Stand"]);
    assert!(!g.hangings.contains_key(&restored));
    assert!(!g.cmd.tags.contains_key(&uuid));
    assert!(g.world.scoreboard.team_of(&uuid.to_string()).is_none());
}

#[test]
fn stand_summon_validation_is_atomic_and_execute_summon_binds_at_s() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "ann");
    for data in ["{Tags:[1]}", "{Tags:['bad'],Small:'oops'}", "{Tags:['bad'],Bogus:1b}"] {
        run(&mut g, &a, &format!("summon armor_stand ~ ~ ~ {data}"));
        assert!(g.hangings.values().all(|h| h.stand().is_none()));
        assert!(g.cmd.tags.values().all(|t| !t.contains("bad")));
    }
    run(&mut g, &a, "execute summon minecraft:armor_stand run tag @s add fresh");
    let h = g.hangings.values().find(|h| h.stand().is_some()).unwrap();
    assert!(g.cmd.tags[&h.uuid].contains("fresh"));
    assert_eq!(
        said(&mut g, &mut a, "kill @e[type=minecraft:armor_stand]"),
        ["Killed Armor Stand"]
    );
    assert!(g.hangings.values().all(|h| h.stand().is_none()));
}

#[test]
fn spread_groups_scoreboard_teams_and_snaps_destinations_to_block_centers() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "ann");
    let b = loaded(&mut g, "bob", 2);
    run(&mut g, &a, "team add blue");
    run(&mut g, &a, "team join blue @a");
    run(&mut g, &a, "fill 1 10 1 5 10 5 stone");
    assert_eq!(
        said(&mut g, &mut a, "spreadplayers 3 3 50 1 under 12 true @a"),
        ["Spread 1 team(s) around 3.5, 3.5 with an average distance of Infinity block(s) apart"]
    );
    let pos = player(&g, &a).position;
    assert_eq!(pos, player(&g, &b).position);
    assert_eq!(pos.y, 11.0);
    assert_eq!((pos.x.fract(), pos.z.fract()), (0.5, 0.5));
    // A successful team teleport assigns one destination. Contact can
    // separate the team on later ticks; let it finish before testing failure.
    for _ in 0..4 { step(&mut g); }
    let before = (player(&g, &a).position, player(&g, &b).position);
    let response = said(&mut g, &mut a, "spreadplayers 20 20 50 1 under 12 false @a");
    assert!(response[0].starts_with("Could not spread 2 entity/entities"));
    assert_eq!((player(&g, &a).position, player(&g, &b).position), before);
}

#[test]
fn spread_requires_headroom_and_the_vanilla_teleportable_surface_tag() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    run(&mut g, &a, "fill 1 10 1 5 10 5 cobweb");
    let before = player(&g, &a).position;
    let response = said(&mut g, &mut a, "spreadplayers 3 3 0 1 under 12 false admin");
    assert!(response[0].starts_with("Could not spread 1 entity/entities"));
    assert_eq!(player(&g, &a).position, before);
    run(&mut g, &a, "setblock 3 10 3 stone");
    run(&mut g, &a, "fill 1 13 1 5 13 5 stone");
    run(&mut g, &a, "fill 1 15 1 5 15 5 stone");
    run(&mut g, &a, "spreadplayers 3 3 0 1 under 14 false admin");
    let p = player(&g, &a).position;
    assert_eq!((p.x, p.y, p.z), (3.5, 11.0, 3.5));
}

#[test]
fn tick_step_returns_one_and_freeze_interrupts_pending_steps() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    run(&mut g, &a, "scoreboard objectives add r dummy");
    run(&mut g, &a, "tick freeze");
    run(&mut g, &a, "execute store result score admin r run tick step 12t");
    assert_eq!(g.world.scoreboard.score("admin", "r").unwrap().value, 1);
    run(&mut g, &a, "tick freeze");
    assert_eq!(said(&mut g, &mut a, "tick step stop"), ["No tick step in progress"]);
    run(&mut g, &a, "execute store result score admin r run tick unfreeze");
    assert_eq!(g.world.scoreboard.score("admin", "r").unwrap().value, 0);
    run(&mut g, &a, "execute store success score admin r run tick unfreeze");
    assert_eq!(g.world.scoreboard.score("admin", "r").unwrap().value, 1);
}

#[test]
fn command_branches_parity_regressions() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    run(&mut g, &a, "scoreboard objectives add rc dummy");

    // Player attribute modifiers add / value get / get / duplicate / remove.
    assert_eq!(
        said(&mut g, &mut a, "attribute admin minecraft:max_health modifier add minecraft:m1 4 add_value"),
        ["Added modifier minecraft:m1 to attribute Max Health for entity admin"]
    );
    assert_eq!(
        said(&mut g, &mut a, "attribute admin minecraft:max_health modifier add minecraft:m1 4 add_value"),
        ["Modifier minecraft:m1 is already present on attribute Max Health for entity admin"]
    );
    assert_eq!(
        said(&mut g, &mut a, "attribute admin minecraft:max_health modifier value get minecraft:m1"),
        ["The value of modifier minecraft:m1 on attribute Max Health for entity admin is 4.0"]
    );
    assert_eq!(
        said(&mut g, &mut a, "attribute admin minecraft:max_health get"),
        ["The value of attribute Max Health for entity admin is 24.0"]
    );
    assert_eq!(
        said(&mut g, &mut a, "attribute admin minecraft:max_health modifier remove minecraft:m1"),
        ["Removed modifier minecraft:m1 from attribute Max Health for entity admin"]
    );

    // debug function error includes namespaced id; tick sprint uses vanilla text.
    assert_eq!(
        said(&mut g, &mut a, "debug function nonexistent"),
        ["Unknown function minecraft:nonexistent"]
    );
    assert_eq!(said(&mut g, &mut a, "tick sprint 5"), ["The game is sprinting"]);
    run(&mut g, &a, "tick sprint stop");

    // datapack disable vanilla returns 1 and reports reload failure.
    run(&mut g, &a, "execute store success score admin rc run datapack disable vanilla");
    assert_eq!(g.world.scoreboard.score("admin", "rc").unwrap().value, 1);

    // fill checks unloaded chunks before volume limit.
    assert_eq!(
        said(&mut g, &mut a, "fill 0 0 0 500 100 500 stone"),
        ["That position is not loaded"]
    );

    // team visibility/collision display names and bossbar/stopsound/data wording.
    run(&mut g, &a, "team add t1 \"Team 1\"");
    assert_eq!(
        said(&mut g, &mut a, "team modify t1 nametagVisibility never"),
        ["Nametag visibility for team [Team 1] is now \"Never\""]
    );
    assert_eq!(
        said(&mut g, &mut a, "team modify t1 collisionRule pushOwnTeam"),
        ["Collision rule for team [Team 1] is now \"Push own team\""]
    );
    run(&mut g, &a, "bossbar add minecraft:b1 \"Bar One\"");
    assert_eq!(
        said(&mut g, &mut a, "bossbar set minecraft:b1 max 200"),
        ["Custom bossbar [Bar One] has changed maximum to 200"]
    );
    assert_eq!(
        said(&mut g, &mut a, "stopsound admin master"),
        ["Stopped all 'master' sounds"]
    );
    assert_eq!(
        said(&mut g, &mut a, "data get storage test:d missing"),
        ["Found no elements matching missing"]
    );
}

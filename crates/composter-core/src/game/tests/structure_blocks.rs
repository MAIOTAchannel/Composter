//! Structure blocks and jigsaw blocks: the edit packets, the permission, the size scan, the
//! redstone-triggered save and load.

use composter_data::blocks;
use composter_world::{BlockEntity, BlockRotation, Jigsaw, StructureBlock, StructureMode};

use super::*;
use crate::game::blocks::ContainerFate;
use crate::session::{GameMode, JigsawBlockEdit, StructureAction, StructureBlockEdit};

const AT: BlockPos = BlockPos::new(3, -60, 0);

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Creative);
    c.drain();
    (g, c)
}

fn op_player(g: &mut Game, c: &Client) {
    let name = player(g, c).profile.name.clone();
    CoreApi::set_op(g, c.uuid, &name, true);
}

fn put(g: &mut Game, pos: BlockPos, name: &str) {
    g.set_block(pos, blocks::default_state(name).unwrap());
    g.chunks.ensure_data_entity(pos);
}

fn structure(g: &Game, pos: BlockPos) -> StructureBlock {
    match g.chunks.entity(pos) {
        Some(BlockEntity::Structure(s)) => (**s).clone(),
        other => panic!("no structure block at {pos:?}: {other:?}"),
    }
}

fn edit(pos: BlockPos, action: StructureAction, mode: StructureMode, name: &str) -> StructureBlockEdit {
    StructureBlockEdit {
        pos,
        action,
        mode,
        name: name.to_owned(),
        offset: [0, 1, 0],
        size: [0, 0, 0],
        mirror: composter_world::BlockMirror::None,
        rotation: BlockRotation::None,
        metadata: String::new(),
        integrity: 1.0,
        seed: 0,
        ignore_entities: true,
        show_air: false,
        show_bounding_box: true,
        strict: false,
    }
}

fn power(g: &mut Game, pos: BlockPos, on: bool) {
    let state = if on {
        blocks::default_state("minecraft:redstone_block").unwrap()
    } else {
        BlockState::AIR
    };
    g.apply_block_changes(&[(pos, state)], ContainerFate::Drop);
}

#[test]
fn only_a_creative_operator_edits_a_structure_block() {
    let (mut g, c) = world();
    put(&mut g, AT, "minecraft:structure_block");
    c.send(ClientAction::SetStructureBlock(Box::new(edit(
        AT,
        StructureAction::UpdateData,
        StructureMode::Corner,
        "a",
    ))));
    step(&mut g);
    assert_eq!(structure(&g, AT).name, "", "not an operator");
    op_player(&mut g, &c);
    c.send(ClientAction::SetStructureBlock(Box::new(edit(
        AT,
        StructureAction::UpdateData,
        StructureMode::Corner,
        "a",
    ))));
    step(&mut g);
    let s = structure(&g, AT);
    assert_eq!(s.name, "minecraft:a");
    assert_eq!(s.mode, StructureMode::Corner);
    let state = g.block_at(AT).unwrap();
    assert!(blocks::properties(state).any(|p| p == ("mode", "corner")));
}

#[test]
fn scanning_detects_the_size_from_the_corner_blocks() {
    let (mut g, mut c) = world();
    op_player(&mut g, &c);
    put(&mut g, AT, "minecraft:structure_block");
    let far = BlockPos::new(AT.x + 5, AT.y + 4, AT.z + 6);
    put(&mut g, far, "minecraft:structure_block");
    c.send(ClientAction::SetStructureBlock(Box::new(edit(
        far,
        StructureAction::UpdateData,
        StructureMode::Corner,
        "box",
    ))));
    c.send(ClientAction::SetStructureBlock(Box::new(edit(
        AT,
        StructureAction::ScanArea,
        StructureMode::Save,
        "box",
    ))));
    step(&mut g);
    let s = structure(&g, AT);
    assert_eq!(s.size, [4, 3, 5]);
    assert_eq!(s.offset, [1, 1, 1]);
    assert!(
        messages(&c.drain())
            .iter()
            .any(|m| m == "Size successfully detected for 'minecraft:box'")
    );
}

#[test]
fn an_invalid_name_is_reported() {
    let (mut g, mut c) = world();
    op_player(&mut g, &c);
    put(&mut g, AT, "minecraft:structure_block");
    c.send(ClientAction::SetStructureBlock(Box::new(edit(
        AT,
        StructureAction::SaveArea,
        StructureMode::Save,
        "Bad Name",
    ))));
    step(&mut g);
    assert!(
        messages(&c.drain())
            .iter()
            .any(|m| m == "Invalid structure name 'Bad Name'")
    );
}

#[test]
fn a_redstone_edge_saves_and_loads_a_structure() {
    let (mut g, _c) = world();
    let gold = blocks::default_state("minecraft:gold_block").unwrap();
    g.set_block(BlockPos::new(4, -59, 0), gold);
    // SAVE block at AT with the area one above it.
    put(&mut g, AT, "minecraft:structure_block");
    if let Some(BlockEntity::Structure(s)) = g.chunks.entity_mut(AT) {
        s.mode = StructureMode::Save;
        s.name = "copy".to_owned();
        s.offset = [1, 1, 0];
        s.size = [1, 1, 1];
    }
    let src_power = BlockPos::new(3, -60, 1);
    power(&mut g, src_power, true);
    step(&mut g);
    assert!(g.structure_templates.contains_key("minecraft:copy"));
    // LOAD block elsewhere places it at its offset.
    let load = BlockPos::new(8, -60, 8);
    g.set_block(load, blocks::state_from_properties("minecraft:structure_block", &[("mode", "load")]).unwrap());
    g.chunks.ensure_data_entity(load);
    if let Some(BlockEntity::Structure(s)) = g.chunks.entity_mut(load) {
        s.mode = StructureMode::Load;
        s.name = "copy".to_owned();
        s.offset = [0, 1, 0];
        s.size = [1, 1, 1];
    }
    power(&mut g, BlockPos::new(8, -60, 9), true);
    step(&mut g);
    assert_eq!(g.block_at(BlockPos::new(8, -59, 8)), Some(gold));
}

#[test]
fn a_jigsaw_block_stores_its_fields() {
    let (mut g, c) = world();
    op_player(&mut g, &c);
    put(&mut g, AT, "minecraft:jigsaw");
    c.send(ClientAction::SetJigsawBlock(Box::new(JigsawBlockEdit {
        pos: AT,
        name: "minecraft:a".into(),
        target: "minecraft:b".into(),
        pool: "minecraft:c".into(),
        final_state: "minecraft:stone".into(),
        joint: composter_world::JigsawJoint::Aligned,
        selection_priority: 3,
        placement_priority: 4,
    })));
    step(&mut g);
    let Some(BlockEntity::Jigsaw(j)) = g.chunks.entity(AT) else {
        panic!("no jigsaw");
    };
    let j: &Jigsaw = j;
    assert_eq!((j.name.as_str(), j.pool.as_str()), ("minecraft:a", "minecraft:c"));
    assert_eq!((j.selection_priority, j.placement_priority), (3, 4));
    assert_eq!(j.joint, composter_world::JigsawJoint::Aligned);
}

#[test]
fn combat_starts_on_living_damage_and_ends_after_the_timeout() {
    use crate::extension::DamageCause;
    let (mut g, mut c) = world();
    set_mode(&mut g, &c, GameMode::Survival);
    c.drain();
    let i = g.player_index(c.uuid).unwrap();
    let attacker = uuid::Uuid::from_u128(7);
    assert!(g.damage_player(i, DamageCause::Attack { attacker }, 1.0));
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::CombatEnter)));
    for _ in 0..330 {
        step(&mut g);
    }
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::CombatEnd { duration } if *duration >= 300))
    );
}

#[test]
fn an_empty_area_saves_the_existing_template_again() {
    let (mut g, _c) = world();
    g.structure_templates.insert("minecraft:keep".to_owned(), vec![1, 2, 3]);
    put(&mut g, AT, "minecraft:structure_block");
    if let Some(BlockEntity::Structure(s)) = g.chunks.entity_mut(AT) {
        s.mode = StructureMode::Save;
        s.name = "keep".to_owned();
        s.size = [0, 0, 0];
    }
    power(&mut g, BlockPos::new(3, -60, 1), true);
    step(&mut g);
    assert_eq!(g.structure_templates["minecraft:keep"], vec![1, 2, 3]);
}

#[test]
fn non_portable_path_parts_are_rejected() {
    use super::super::structure_blocks::{parse_structure_name, portable_part};
    for bad in ["con", "CON.txt", "nul", "Aux.x", "com1", "LPT9.nbt", "clock$", "a.", ".", ".."] {
        assert!(!portable_part(bad), "{bad}");
    }
    for good in ["house", "com10", "lpt0", "a.b", "console"] {
        assert!(portable_part(good), "{good}");
    }
    assert_eq!(parse_structure_name("foo").as_deref(), Some("minecraft:foo"));
    assert_eq!(parse_structure_name("Foo"), None);
}

#[test]
fn a_lethal_hit_ends_combat_after_the_death_screen_and_absorbed_hits_do_not_start_it() {
    use crate::extension::DamageCause;
    let (mut g, mut c) = world();
    set_mode(&mut g, &c, GameMode::Survival);
    c.drain();
    let i = g.player_index(c.uuid).unwrap();
    let attacker = uuid::Uuid::from_u128(7);
    g.players[i].absorption = 10.0;
    assert!(g.damage_player(i, DamageCause::Attack { attacker }, 1.0));
    assert!(!c.drain().iter().any(|u| matches!(u, ViewUpdate::CombatEnter)));
    g.players[i].absorption = 0.0;
    g.players[i].invuln_ticks = 0;
    assert!(g.damage_player(i, DamageCause::Attack { attacker }, 1.0));
    g.players[i].invuln_ticks = 0;
    assert!(g.damage_player(i, DamageCause::Attack { attacker }, 100.0));
    let updates = c.drain();
    let at = |f: fn(&ViewUpdate) -> bool| updates.iter().position(f);
    let died = at(|u| matches!(u, ViewUpdate::Died { .. })).expect("died");
    let end = at(|u| matches!(u, ViewUpdate::CombatEnd { .. })).expect("combat end");
    assert!(end > died);
}

#[test]
fn the_plugin_api_reads_and_writes_the_structure_block_entity() {
    let (mut g, mut c) = world();
    put(&mut g, AT, "minecraft:structure_block");
    let args = |rest: &[&str]| {
        let mut a: Vec<String> = vec!["3".into(), "-60".into(), "0".into()];
        a.extend(rest.iter().map(|s| (*s).to_owned()));
        a
    };
    let got = g.ext_op("structblock_get", &args(&[])).unwrap();
    assert_eq!(got[..3], ["", "", ""]);
    assert_eq!(got[3..6], ["0", "1", "0"], "the default offset");
    c.drain();
    for (key, value) in [
        ("name", "mine:house"),
        ("author", "bob"),
        ("metadata", "chest"),
        ("offset", "2"),
        ("size", "5"),
        ("rotation", "2"),
        ("mirror", "1"),
        ("ignore_entities", "0"),
        ("show_air", "1"),
        ("integrity", "0.25"),
        ("seed", "99"),
        ("mode", "1"),
    ] {
        let mut a = args(&[key]);
        match key {
            "offset" => a.extend(["2".to_owned(), "3".to_owned(), "-4".to_owned()]),
            "size" => a.extend(["5".to_owned(), "6".to_owned(), "7".to_owned()]),
            _ => a.push(value.to_owned()),
        }
        assert!(g.ext_op("structblock_set", &a).is_some(), "{key}");
    }
    let s = structure(&g, AT);
    assert_eq!((s.name.as_str(), s.author.as_str(), s.metadata.as_str()), ("mine:house", "bob", "chest"));
    assert_eq!((s.offset, s.size), ([2, 3, -4], [5, 6, 7]));
    assert_eq!((s.rotation, s.mirror, s.mode), (BlockRotation::Clockwise180, composter_world::BlockMirror::LeftRight, StructureMode::Load));
    assert!(!s.ignore_entities && s.show_air);
    assert_eq!((s.integrity(), s.seed), (0.25, 99));
    // The block state follows the mode, like the screen does.
    let state = g.block_at(AT).unwrap();
    assert!(blocks::properties(state).any(|p| p == ("mode", "load")));
    let got = g.ext_op("structblock_get", &args(&[])).unwrap();
    assert_eq!(got[0], "mine:house");
    assert_eq!(got[9..12], ["2", "1", "1"]);
    // Out of range values and other blocks are refused.
    let mut far = args(&["size"]);
    far.extend(["49".to_owned(), "1".to_owned(), "1".to_owned()]);
    assert!(g.ext_op("structblock_set", &far).is_none());
    assert!(g.ext_op("structblock_set", &args(&["mode", "9"])).is_none());
    assert!(g.ext_op("structblock_get", &["0".into(), "0".into(), "0".into()]).is_none());
    // The clients are told about every change.
    assert!(!c.drain().is_empty());
}

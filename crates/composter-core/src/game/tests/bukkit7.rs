//! The string-protocol operations of the sixth API round (`Game::api_op`) and the player attributes
//! that now survive a rejoin.

use super::*;
use crate::extension::CoreApi;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

fn spawn(g: &mut Game, name: &str) -> i32 {
    if g.players.is_empty() {
        let _ = loaded(g, "anchor", 2);
    }
    let kind = composter_data::entities::id(name).unwrap();
    g.spawn_mob(kind, Position { x: 20.5, y: -60.0, z: 20.5 }).unwrap()
}

#[test]
fn sheep_and_snow_golem_flags_are_read_and_written() {
    let mut g = game(2, 4);
    let sheep = spawn(&mut g, "minecraft:sheep");
    let id = sheep.to_string();
    assert_eq!(g.ext_op("mob_flag", &args(&[&id, "sheared"])), Some(vec!["0".to_owned()]));
    assert!(g.ext_op("set_mob_flag", &args(&[&id, "sheared", "1"])).is_some());
    assert!(g.mobs[&sheep].is_sheared());
    assert_eq!(g.ext_op("mob_flag", &args(&[&id, "sheared"])), Some(vec!["1".to_owned()]));
    assert!(g.ext_op("set_mob_flag", &args(&[&id, "color", "14"])).is_some());
    assert_eq!(g.ext_op("mob_flag", &args(&[&id, "color"])), Some(vec!["14".to_owned()]));
    // A flag the species does not have is refused.
    assert_eq!(g.ext_op("mob_flag", &args(&[&id, "pumpkin"])), None);
    let golem = spawn(&mut g, "minecraft:snow_golem").to_string();
    assert!(g.ext_op("set_mob_flag", &args(&[&golem, "pumpkin", "0"])).is_some());
    assert_eq!(g.ext_op("mob_flag", &args(&[&golem, "pumpkin"])), Some(vec!["0".to_owned()]));
}

#[test]
fn a_mob_target_is_set_read_and_cleared() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "target", 2);
    let zombie = spawn(&mut g, "minecraft:zombie").to_string();
    assert_eq!(g.ext_op("mob_target", &args(&[&zombie])), Some(Vec::new()));
    let uuid = c.uuid.to_string();
    assert!(g.ext_op("set_mob_target", &args(&[&zombie, &uuid])).is_some());
    assert_eq!(g.ext_op("mob_target", &args(&[&zombie])), Some(vec![uuid]));
    assert!(g.ext_op("set_mob_target", &args(&[&zombie, ""])).is_some());
    assert_eq!(g.ext_op("mob_target", &args(&[&zombie])), Some(Vec::new()));
    // A target that does not exist and a mob that does not exist are refused.
    assert_eq!(g.ext_op("set_mob_target", &args(&[&zombie, "5d1f3a52-77c4-4b0e-9a1d-0c2e4f6a8b10"])), None);
    assert_eq!(g.ext_op("mob_target", &args(&["99999"])), None);
}

#[test]
fn spawner_settings_are_read_and_written() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "builder", 2);
    let pos = BlockPos::new(3, -60, 3);
    g.set_block(pos, composter_data::blocks::default_state("minecraft:spawner").unwrap());
    g.chunks.ensure_data_entity(pos);
    let at = args(&["3", "-60", "3"]);
    let got = g.ext_op("spawner_get", &at).expect("a spawner block entity");
    assert_eq!(got.len(), 8);
    assert_eq!(got[7], "minecraft:pig");
    let set = |g: &mut Game, key: &str, value: &str| {
        let mut a = at.clone();
        a.push(key.to_owned());
        a.push(value.to_owned());
        g.ext_op("spawner_set", &a)
    };
    assert!(set(&mut g, "count", "7").is_some());
    assert!(set(&mut g, "player_range", "30").is_some());
    assert!(set(&mut g, "entity", "minecraft:zombie").is_some());
    assert!(set(&mut g, "entity", "minecraft:nothing").is_none());
    assert!(set(&mut g, "bogus", "1").is_none());
    let got = g.ext_op("spawner_get", &at).unwrap();
    assert_eq!(got[3], "7");
    assert_eq!(got[5], "30");
    assert_eq!(got[7], "minecraft:zombie");
    // Not a spawner.
    assert_eq!(g.ext_op("spawner_get", &args(&["9", "-60", "9"])), None);
}

#[test]
fn a_missing_raid_is_refused() {
    let mut g = game(2, 4);
    assert_eq!(g.ext_op("raid_set", &args(&["42", "omen", "3"])), None);
    assert_eq!(g.ext_op("not_an_op", &args(&[])), None);
}

#[test]
fn customized_player_attributes_survive_a_rejoin() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "keeper", 2);
    assert!(g.set_player_attribute_base(c.uuid, "attack_damage", 4.0));
    assert!(g.add_player_attribute_modifier(c.uuid, "attack_damage", "test:flat", 2.0, 0));
    assert!(g.add_player_attribute_modifier(c.uuid, "movement_speed", "test:fast", 0.5, 1));
    let i = index_of(&g, &c);
    let data = super::super::players::player_data(&g.players[i]);
    assert_eq!(data.attributes.len(), 2);
    let back = super::super::attributes::PlayerAttrs::from_records(&data.attributes);
    assert_eq!(back.value("attack_damage"), Some(6.0));
    assert_eq!(back.value("movement_speed"), Some(0.1 * 1.5));
    assert!(!back.customized("max_health"));
}
fn prop(g: &mut Game, id: &str, key: &str) -> Option<String> {
    g.ext_op("mob_prop", &args(&[id, key])).and_then(|v| v.into_iter().next())
}

fn set_prop(g: &mut Game, id: &str, key: &str, value: &str) -> bool {
    g.ext_op("set_mob_prop", &args(&[id, key, value])).is_some()
}

#[test]
fn age_love_and_pet_state_of_animals_are_read_and_written() {
    let mut g = game(2, 4);
    let wolf = spawn(&mut g, "minecraft:wolf").to_string();
    assert_eq!(prop(&mut g, &wolf, "age").as_deref(), Some("0"));
    assert!(set_prop(&mut g, &wolf, "age", "-1200"));
    assert_eq!(prop(&mut g, &wolf, "age").as_deref(), Some("-1200"));
    assert!(set_prop(&mut g, &wolf, "age", "300"));
    assert_eq!((prop(&mut g, &wolf, "age").as_deref(), g.mobs[&wolf.parse::<i32>().unwrap()].baby_ticks), (Some("300"), 0));
    assert!(set_prop(&mut g, &wolf, "baby", "1"));
    assert_eq!(prop(&mut g, &wolf, "age").as_deref(), Some("-24000"));
    assert!(set_prop(&mut g, &wolf, "age_lock", "1"));
    assert_eq!(prop(&mut g, &wolf, "age_lock").as_deref(), Some("1"));
    assert!(set_prop(&mut g, &wolf, "love", "600"));
    assert_eq!(prop(&mut g, &wolf, "love").as_deref(), Some("600"));
    // Taming: an owner implies tame, un-taming forgets the owner.
    let owner = "5d1f3a52-77c4-4b0e-9a1d-0c2e4f6a8b10";
    assert_eq!(prop(&mut g, &wolf, "tamed").as_deref(), Some("0"));
    assert!(set_prop(&mut g, &wolf, "owner", owner));
    assert_eq!((prop(&mut g, &wolf, "tamed").as_deref(), prop(&mut g, &wolf, "owner").as_deref()), (Some("1"), Some(owner)));
    assert!(set_prop(&mut g, &wolf, "sitting", "1"));
    assert_eq!(prop(&mut g, &wolf, "sitting").as_deref(), Some("1"));
    assert!(set_prop(&mut g, &wolf, "collar", "3"));
    assert_eq!(prop(&mut g, &wolf, "collar").as_deref(), Some("3"));
    assert!(set_prop(&mut g, &wolf, "tamed", "0"));
    assert_eq!((prop(&mut g, &wolf, "tamed").as_deref(), prop(&mut g, &wolf, "owner")), (Some("0"), None));
    // A pig takes a saddle and gives it back.
    let pig = spawn(&mut g, "minecraft:pig").to_string();
    assert_eq!(prop(&mut g, &pig, "saddle").as_deref(), Some("0"));
    assert!(set_prop(&mut g, &pig, "saddle", "1"));
    assert_eq!(prop(&mut g, &pig, "saddle").as_deref(), Some("1"));
    assert!(set_prop(&mut g, &pig, "saddle", "0"));
    assert_eq!(prop(&mut g, &pig, "saddle").as_deref(), Some("0"));
    // A species without the state refuses it.
    assert_eq!(prop(&mut g, &pig, "powered"), None);
    assert!(!set_prop(&mut g, &pig, "profession", "farmer"));
    assert!(!set_prop(&mut g, "99999", "age", "1"));
}

#[test]
fn creeper_villager_slime_and_bee_state_are_read_and_written() {
    let mut g = game(2, 4);
    let creeper = spawn(&mut g, "minecraft:creeper").to_string();
    assert_eq!(prop(&mut g, &creeper, "max_fuse").as_deref(), Some("30"));
    assert!(set_prop(&mut g, &creeper, "powered", "1"));
    assert!(set_prop(&mut g, &creeper, "max_fuse", "50"));
    assert!(set_prop(&mut g, &creeper, "radius", "6"));
    assert!(set_prop(&mut g, &creeper, "ignited", "1"));
    assert_eq!(
        [("powered", "1"), ("max_fuse", "50"), ("radius", "6"), ("ignited", "1")].map(|(k, _)| prop(&mut g, &creeper, k).unwrap()),
        ["1", "50", "6", "1"].map(String::from)
    );
    let villager = spawn(&mut g, "minecraft:villager").to_string();
    assert!(set_prop(&mut g, &villager, "profession", "farmer"));
    assert!(set_prop(&mut g, &villager, "villager_level", "3"));
    assert!(set_prop(&mut g, &villager, "villager_xp", "80"));
    assert!(set_prop(&mut g, &villager, "villager_type", "minecraft:desert"));
    assert_eq!(prop(&mut g, &villager, "profession").as_deref(), Some("farmer"));
    assert_eq!(prop(&mut g, &villager, "villager_level").as_deref(), Some("3"));
    assert_eq!(prop(&mut g, &villager, "villager_xp").as_deref(), Some("80"));
    assert_eq!(prop(&mut g, &villager, "villager_type").as_deref(), Some("desert"));
    assert!(!set_prop(&mut g, &villager, "villager_level", "6"));
    assert!(!set_prop(&mut g, &villager, "villager_xp", "-1"));
    assert!(!set_prop(&mut g, &villager, "profession", "wizard"));
    let slime = spawn(&mut g, "minecraft:slime").to_string();
    assert!(set_prop(&mut g, &slime, "slime_size", "3"));
    assert_eq!(prop(&mut g, &slime, "slime_size").as_deref(), Some("3"));
    let bee = spawn(&mut g, "minecraft:bee").to_string();
    assert!(set_prop(&mut g, &bee, "nectar", "1"));
    assert_eq!((prop(&mut g, &bee, "nectar").as_deref(), prop(&mut g, &bee, "stung").as_deref()), (Some("1"), Some("0")));
}

#[test]
fn sign_text_colour_glow_and_wax_are_read_and_written() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "reader", 2);
    let at = BlockPos::new(2, -60, 2);
    g.set_block(at, composter_data::blocks::default_state("minecraft:oak_sign").unwrap());
    let xyz = ["2".to_owned(), "-60".to_owned(), "2".to_owned()];
    let got = g.ext_op("sign_get", &xyz).expect("a sign");
    assert_eq!(got.len(), 13);
    assert!(got[..8].iter().all(String::is_empty) && got[12] == "0");
    c.drain();
    let mut set = xyz.to_vec();
    set.extend(["a", "b", "", "d", "w", "x", "y", "z", "3", "1", "5", "0", "1"].map(String::from));
    assert!(g.ext_op("sign_set", &set).is_some());
    let got = g.ext_op("sign_get", &xyz).unwrap();
    assert_eq!(got, ["a", "b", "", "d", "w", "x", "y", "z", "3", "1", "5", "0", "1"].map(String::from));
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::BlockEntity { pos, .. } if *pos == at)));
    // Not a sign, and too few arguments.
    assert!(g.ext_op("sign_get", &["3".into(), "-60".into(), "3".into()]).is_none());
    assert!(g.ext_op("sign_set", &xyz).is_none());
}

#[test]
fn particles_reach_the_named_player_or_everyone_in_range() {
    let mut g = game(4, 4);
    let mut near = loaded(&mut g, "near", 2);
    let mut other = loaded(&mut g, "other", 2);
    let uuid = g.players[1].profile.uuid.to_string();
    g.players[0].position = Position { x: 0.0, y: -60.0, z: 0.0 };
    g.players[1].position = Position { x: 400.0, y: -60.0, z: 0.0 };
    near.drain();
    other.drain();
    let all: Vec<String> = ["*", "minecraft:flame", "", "0", "-60", "0", "0.5", "0.5", "0.5", "1", "7", "0"]
        .map(String::from)
        .to_vec();
    let mut all = all;
    assert_eq!(g.ext_op("spawn_particle", &all), Some(vec!["1".to_owned()]));
    assert!(near.drain().iter().any(|u| matches!(u, ViewUpdate::Particle { name: "flame", count: 7, .. })));
    assert!(other.drain().is_empty());
    // A named player gets it whatever the distance; a block particle takes its options.
    let mut one = all.clone();
    one[0] = uuid;
    assert_eq!(g.ext_op("spawn_particle", &one), Some(vec!["1".to_owned()]));
    assert!(other.drain().iter().any(|u| matches!(u, ViewUpdate::Particle { name: "flame", .. })));
    let mut block = all.clone();
    block[1] = "block".into();
    block[2] = "{block_state:{Name:\"minecraft:stone\"}}".into();
    assert!(g.ext_op("spawn_particle", &block).is_some());
    block[1] = "dust".into();
    block[2] = "{color:16711680,scale:1.5f}".into();
    assert!(g.ext_op("spawn_particle", &block).is_some());
    block[2] = "{color:1}".into();
    assert!(g.ext_op("spawn_particle", &block).is_none(), "dust needs its scale");
    all[1] = "nope".into();
    assert!(g.ext_op("spawn_particle", &all).is_none());
}

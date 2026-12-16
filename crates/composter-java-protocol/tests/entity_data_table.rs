//! The generated entity data module must agree with `crates/composter-data/data/entity_data.tsv`
//! (facts dumped from the real game classes), and the named constants used by the frontend
//! must agree with both.

use std::collections::{BTreeMap, BTreeSet};

use composter_java_protocol::generated::entity_data as generated;
use composter_java_protocol::packets::play::{entity_data, entity_data_serializer, entity_type, pose};

const TSV: &str = include_str!("../../composter-data/data/entity_data.tsv");

fn rows(kind: &str) -> Vec<Vec<&'static str>> {
    TSV.lines()
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .filter(|c| c[0] == kind)
        .collect()
}

#[test]
fn generated_accessors_equal_the_table() {
    let from_table: BTreeSet<(String, String, u8, i32)> = rows("data")
        .iter()
        .map(|c| {
            (
                c[2].to_string(),
                c[3].to_string(),
                c[4].parse().unwrap(),
                c[5].parse().unwrap(),
            )
        })
        .collect();
    let generated: BTreeSet<(String, String, u8, i32)> = generated::ALL
        .iter()
        .map(|&(c, f, i, s)| (c.to_string(), f.to_string(), i, s))
        .collect();
    assert_eq!(
        generated, from_table,
        "generated/entity_data.rs is stale: run `cargo xtask gen-entity-data`"
    );
}

#[test]
fn enums_and_ids_equal_the_table() {
    let get = |kind: &str, name: &str| -> i32 {
        rows(kind)
            .iter()
            .find(|c| c[1] == name)
            .unwrap_or_else(|| panic!("{kind} {name} missing"))[2]
            .parse()
            .unwrap()
    };
    assert_eq!(entity_type::PLAYER, get("entity_type", "player"));
    assert_eq!(entity_type::ITEM, get("entity_type", "item"));
    assert_eq!(entity_type::TNT, get("entity_type", "tnt"));
    assert_eq!(
        entity_type::EXPERIENCE_ORB,
        get("entity_type", "experience_orb")
    );
    assert_eq!(pose::CROUCHING, get("pose", "CROUCHING"));
    assert_eq!(pose::STANDING, get("pose", "STANDING"));
    let serializers: BTreeMap<&str, i32> = rows("serializer")
        .iter()
        .map(|c| (c[1], c[2].parse().unwrap()))
        .collect();
    assert_eq!(entity_data_serializer::BYTE, serializers["BYTE"]);
    assert_eq!(entity_data_serializer::INT, serializers["INT"]);
    assert_eq!(entity_data_serializer::FLOAT, serializers["FLOAT"]);
    assert_eq!(entity_data_serializer::BOOLEAN, serializers["BOOLEAN"]);
    assert_eq!(
        entity_data_serializer::ITEM_STACK,
        serializers["ITEM_STACK"]
    );
    assert_eq!(entity_data_serializer::POSE, serializers["POSE"]);
    assert_eq!(
        entity_data_serializer::VILLAGER_DATA,
        serializers["VILLAGER_DATA"]
    );
    assert_eq!(
        entity_data_serializer::CHICKEN_VARIANT,
        serializers["CHICKEN_VARIANT"]
    );
}

/// `(entity type, index, serializer, field)` expectations written down from the vanilla class
/// hierarchy, independent of the generated constants.
#[test]
fn representative_entities_match_the_table() {
    let cases: &[(&str, u8, i32, &str)] = &[
        ("chicken", 16, 8, "DATA_BABY_ID"),
        ("chicken", 17, 8, "AGE_LOCKED"),
        ("chicken", 18, 30, "DATA_VARIANT_ID"),
        ("villager", 18, 1, "DATA_UNHAPPY_COUNTER"),
        ("villager", 19, 18, "DATA_VILLAGER_DATA"),
        ("villager", 20, 8, "DATA_VILLAGER_DATA_FINALIZED"),
        ("creeper", 16, 1, "DATA_SWELL_DIR"),
        ("creeper", 17, 8, "DATA_IS_POWERED"),
        ("creeper", 18, 8, "DATA_IS_IGNITED"),
        ("slime", 18, 1, "ID_SIZE"),
        ("spider", 16, 0, "DATA_FLAGS_ID"),
        ("player", 15, 42, "DATA_PLAYER_MAIN_HAND"),
        ("player", 16, 0, "DATA_PLAYER_MODE_CUSTOMISATION"),
        ("player", 17, 3, "DATA_PLAYER_ABSORPTION_ID"),
        ("player", 18, 1, "DATA_SCORE_ID"),
        ("arrow", 8, 0, "ID_FLAGS"),
        ("arrow", 11, 1, "ID_EFFECT_COLOR"),
        ("trident", 11, 0, "ID_LOYALTY"),
        ("trident", 12, 8, "ID_FOIL"),
        ("item", 8, 7, "DATA_ITEM"),
        ("experience_orb", 8, 1, "DATA_VALUE"),
        ("tnt", 8, 1, "DATA_FUSE_ID"),
        ("area_effect_cloud", 8, 3, "DATA_RADIUS"),
        ("skeleton", 16, 8, "DATA_STRAY_CONVERSION_ID"),
        ("piglin", 16, 8, "DATA_IMMUNE_TO_ZOMBIFICATION"),
        ("piglin", 17, 8, "DATA_BABY_ID"),
        ("iron_golem", 16, 0, "DATA_FLAGS_ID"),
        ("ghast", 16, 8, "DATA_IS_CHARGING"),
        ("blaze", 16, 0, "DATA_FLAGS_ID"),
        ("guardian", 16, 8, "DATA_ID_MOVING"),
        ("phantom", 16, 1, "ID_SIZE"),
    ];
    let data = rows("data");
    for &(entity, index, serializer, field) in cases {
        let row = data
            .iter()
            .find(|c| c[1] == entity && c[4] == index.to_string())
            .unwrap_or_else(|| panic!("{entity} has no index {index}"));
        assert_eq!(row[3], field, "{entity} index {index}");
        assert_eq!(
            row[5],
            serializer.to_string(),
            "{entity} {field} serializer"
        );
    }
}

#[test]
fn hand_named_constants_come_from_the_table() {
    use generated::accessor as a;
    assert_eq!(entity_data::CHICKEN_VARIANT, a::chicken::DATA_VARIANT_ID);
    assert_eq!(entity_data::SLIME_SIZE, 18);
    assert_eq!(entity_data::PLAYER_SKIN_PARTS, 16);
    assert_eq!(entity_data::VILLAGER_DATA, 19);
    assert_eq!(entity_data::TRIDENT_LOYALTY, 11);
}

use super::*;
use serde_json::Value;

fn reference(file: &str) -> Option<Value> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.reference/java-26.3/reports")
        .join(file);
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("skipped: {} not found", path.display());
        return None;
    };
    Some(serde_json::from_str(&text).unwrap())
}

#[test]
fn embedded_table_parses() {
    assert_eq!(STATE_COUNT, 35723);
    assert!(!table().blocks.is_empty());
    assert_eq!(table().block_of_state.len(), STATE_COUNT as usize);
}

#[test]
fn known_values() {
    assert_eq!(name(BlockState::AIR), Some("minecraft:air"));
    assert_eq!(name(BlockState::GRASS_BLOCK), Some("minecraft:grass_block"));
    assert_eq!(
        default_state("minecraft:bedrock"),
        Some(BlockState::BEDROCK)
    );
    assert_eq!(
        properties(BlockState::GRASS_BLOCK).collect::<Vec<_>>(),
        [("snowy", "false")]
    );
    assert_eq!(properties(BlockState::DIRT).count(), 0);
    assert!(is_air(BlockState::CAVE_AIR) && is_air(BlockState::VOID_AIR));
    assert!(!is_air(BlockState::DIRT));
}

#[test]
fn unknown_inputs_are_none() {
    assert_eq!(name(BlockState(STATE_COUNT)), None);
    assert_eq!(name(BlockState(u32::MAX)), None);
    assert_eq!(properties(BlockState(u32::MAX)).count(), 0);
    assert_eq!(default_state("minecraft:nope"), None);
    assert_eq!(default_state("stone"), None);
    assert_eq!(state_from_properties("minecraft:nope", &[]), None);
    assert_eq!(
        state_from_properties("minecraft:grass_block", &[("nope", "true")]),
        None
    );
    assert_eq!(
        state_from_properties("minecraft:grass_block", &[("snowy", "maybe")]),
        None
    );
}

#[test]
fn missing_properties_take_defaults() {
    let stairs = state_from_properties("minecraft:oak_stairs", &[("facing", "south")]).unwrap();
    let props: Vec<_> = properties(stairs).collect();
    assert!(props.contains(&("facing", "south")));
    let default: Vec<_> = properties(default_state("minecraft:oak_stairs").unwrap()).collect();
    for (k, v) in &default {
        if *k != "facing" {
            assert!(props.contains(&(*k, *v)), "{k}");
        }
    }
    // Repeated keys: the last one wins.
    let twice = state_from_properties(
        "minecraft:oak_stairs",
        &[("facing", "south"), ("facing", "west")],
    )
    .unwrap();
    assert!(properties(twice).any(|p| p == ("facing", "west")));
}

#[test]
fn every_state_round_trips() {
    for id in 0..STATE_COUNT {
        let state = BlockState(id);
        let n = name(state).unwrap();
        let props: Vec<_> = properties(state).collect();
        assert!(props.windows(2).all(|w| w[0].0 < w[1].0), "{n}: unsorted");
        assert_eq!(
            state_from_properties(n, &props),
            Some(state),
            "{n} {props:?}"
        );
    }
}

#[test]
fn matches_blocks_report() {
    let Some(json) = reference("blocks.json") else {
        return;
    };
    let blocks = json.as_object().unwrap();
    let mut states = 0;
    for (block, entry) in blocks {
        for s in entry["states"].as_array().unwrap() {
            let id = BlockState(s["id"].as_u64().unwrap() as u32);
            states += 1;
            assert_eq!(name(id), Some(block.as_str()));
            // Compared as sorted lists: the order of the report's JSON object depends on
            // whether another crate of the same build enables serde_json's `preserve_order`.
            let mut want: Vec<(String, String)> = s["properties"]
                .as_object()
                .map(|o| {
                    o.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
                        .collect()
                })
                .unwrap_or_default();
            want.sort();
            let mut got: Vec<(String, String)> = properties(id)
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            got.sort();
            assert_eq!(got, want, "{block} {}", id.0);
            if s["default"].as_bool() == Some(true) {
                assert_eq!(default_state(block), Some(id));
            }
        }
    }
    assert_eq!(states, STATE_COUNT);
}

#[test]
fn block_classes_and_block_items() {
    let stairs = block_id_by_name("minecraft:oak_stairs").unwrap();
    assert!(block_is_a(stairs, "StairBlock"));
    assert!(!block_is_a(stairs, "SlabBlock"));
    assert_eq!(classes_of_block(stairs).last(), Some("BlockBehaviour"));
    let torch = crate::items::id("minecraft:torch").unwrap();
    let info = crate::items::block_item(torch).unwrap();
    assert_eq!(block_name(info.block), Some("minecraft:torch"));
    assert_eq!(
        block_name(info.wall_block.unwrap()),
        Some("minecraft:wall_torch")
    );
    assert_eq!(info.attachment, Some(composter_world::Face::Down));
    let wheat = crate::items::id("minecraft:wheat_seeds").unwrap();
    assert_eq!(
        block_name(crate::items::block_item(wheat).unwrap().block),
        Some("minecraft:wheat")
    );
    let stick = crate::items::id("minecraft:stick").unwrap();
    assert!(crate::items::block_item(stick).is_none());
}

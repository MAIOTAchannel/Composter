use super::*;

#[test]
fn lookups() {
    assert_eq!(ITEM_COUNT, 1658);
    assert_eq!(id("minecraft:nope"), None);
    assert_eq!(name(ITEM_COUNT), None);
    assert_eq!(name(u32::MAX), None);
    let stone = id("minecraft:stone").unwrap();
    assert_eq!(name(stone), Some("minecraft:stone"));
    assert_eq!(
        block_state(stone),
        crate::blocks::default_state("minecraft:stone")
    );
    assert!(block_state(stone).is_some());
    let apple = id("minecraft:apple").unwrap();
    assert_eq!(block_state(apple), None);
}

#[test]
fn every_item_round_trips() {
    for i in 0..ITEM_COUNT {
        assert_eq!(id(name(i).unwrap()), Some(i));
    }
}

#[test]
fn matches_registry_report() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.reference/java-26.3/reports/registries.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("skipped: {} not found", path.display());
        return;
    };
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    let entries = json["minecraft:item"]["entries"].as_object().unwrap();
    assert_eq!(entries.len() as u32, ITEM_COUNT);
    for (n, e) in entries {
        assert_eq!(
            id(n),
            Some(e["protocol_id"].as_u64().unwrap() as u32),
            "{n}"
        );
    }
}

//! Item entities must keep every component of their stack through a save.

use super::*;

fn rich_item(id: &str) -> Compound {
    Compound::new().with("id", id).with("count", 3).with(
        "components",
        Compound::new()
            .with(
                "minecraft:custom_name",
                Compound::new().with("text", "N").with("bold", Tag::Byte(1)),
            )
            .with(
                "minecraft:bundle_contents",
                Tag::List(vec![Tag::Compound(
                    Compound::new().with("id", "mod:alien").with("count", 1),
                )]),
            )
            .with("mod:thing", Compound::new().with("a", 1)),
    )
}

fn item_entity(item: Compound) -> Compound {
    Compound::new()
        .with("id", "minecraft:item")
        .with("Pos", Tag::List(vec![Tag::Double(1.0); 3]))
        .with("Motion", Tag::List(vec![Tag::Double(0.0); 3]))
        .with("Rotation", Tag::List(vec![Tag::Float(0.0); 2]))
        .with("UUID", Tag::IntArray(vec![1, 2, 3, 4]))
        .with("Age", 10i16)
        .with("PickupDelay", 0i16)
        .with("Health", 5i16)
        .with("Owner", Tag::IntArray(vec![9, 9, 9, 9]))
        .with("mod:extra", Compound::new().with("k", 1))
        .with("Item", item)
}

fn round_trip(raw: &Compound, edit: impl FnOnce(&mut EntityRecord)) -> Compound {
    let record = decode_entity(raw, 0);
    let mut records = vec![record];
    edit(&mut records[0]);
    let pos = ChunkPos { x: 0, z: 0 };
    let again = decode(pos, &encode(pos, &records).unwrap()).unwrap();
    encode_entity(&again[0])
}

/// The keys that carry user data (vanilla defaults such as `Air` may be added on save).
fn payload(c: &Compound) -> Vec<(&str, Option<&Tag>)> {
    ["Item", "Owner", "mod:extra", "Age", "PickupDelay"]
        .into_iter()
        .map(|k| (k, c.get(k)))
        .collect()
}

#[test]
fn item_entities_keep_every_component_through_a_save() {
    let raw = item_entity(rich_item("minecraft:bundle"));
    assert_eq!(payload(&round_trip(&raw, |_| {})), payload(&raw));
    let saved = round_trip(&raw, |e| {
        let EntityData::Item { stack, .. } = &mut e.data else {
            panic!("not an item entity");
        };
        stack.count = 1;
    });
    let mut expected = raw.clone();
    let mut item = rich_item("minecraft:bundle");
    item.insert("count", 1);
    expected.insert("Item", item);
    assert_eq!(payload(&saved), payload(&expected));
}

#[test]
fn item_entities_of_unknown_items_are_kept_verbatim() {
    let raw = item_entity(rich_item("mod:alien_item"));
    assert_eq!(round_trip(&raw, |_| {}), raw);
    assert_eq!(payload(&round_trip(&raw, |_| {})), payload(&raw));
}

/// `Entity.saveWithoutId` writes `CustomName` (any component form) and, only when true,
/// `CustomNameVisible` for every entity type, and `readAdditionalSaveData` restores both.
#[test]
fn custom_names_round_trip_for_items_stands_paintings_and_mobs() {
    let styled = Tag::Compound(Compound::new().with("translate", "entity.minecraft.killer_bunny"));
    for (id, extra) in [
        ("minecraft:item", Compound::new()),
        ("minecraft:armor_stand", Compound::new()),
        ("minecraft:painting", Compound::new().with("facing", Tag::Byte(2)).with("variant", "minecraft:kebab")),
        ("minecraft:item_frame", Compound::new().with("Facing", Tag::Byte(2))),
        ("minecraft:cow", Compound::new().with("Health", 10.0f32)),
        ("minecraft:oak_boat", Compound::new()),
        ("minecraft:creeper", Compound::new().with("Health", 20.0f32)),
    ] {
        for name in [Tag::String("Dinnerbone".into()), styled.clone()] {
            let mut raw = Compound::new()
                .with("id", id)
                .with("Pos", Tag::List(vec![Tag::Double(1.0); 3]))
                .with("Motion", Tag::List(vec![Tag::Double(0.0); 3]))
                .with("Rotation", Tag::List(vec![Tag::Float(0.0); 2]))
                .with("UUID", Tag::IntArray(vec![1, 2, 3, 4]))
                .with("CustomName", name.clone())
                .with("CustomNameVisible", Tag::Byte(1));
            for (k, v) in extra.0.iter() {
                raw.insert(k.clone(), v.clone());
            }
            if id == "minecraft:item" {
                raw.insert("Item", rich_item("minecraft:stone"));
            }
            let saved = round_trip(&raw, |e| {
                assert_eq!(e.common.custom_name(), Some(name.clone()), "{id}");
                assert!(e.common.custom_name_visible(), "{id}");
            });
            assert_eq!(saved.get("CustomName"), Some(&name), "{id}");
            assert_eq!(saved.get("CustomNameVisible"), Some(&Tag::Byte(1)), "{id}");
            // Clearing the name and the flag removes both keys (`storeNullable`, visible only when true).
            let cleared = round_trip(&raw, |e| {
                e.common.set_custom_name(None);
                e.common.set_custom_name_visible(false);
            });
            assert!(cleared.get("CustomName").is_none(), "{id}");
            assert!(cleared.get("CustomNameVisible").is_none(), "{id}");
        }
    }
}
